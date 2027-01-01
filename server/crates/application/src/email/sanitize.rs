// SPDX-FileCopyrightText: 2027 Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Hardened server-side HTML, plaintext, RTF, and inline-image sanitization for
//! imported `.eml` and `.msg` e-mails.
//!
//! Security invariants:
//! - Untrusted e-mail HTML is parsed via `scraper` into structured [`EmailBlock`]
//!   values; raw HTML is never forwarded to browser clients.
//! - Active/dangerous elements (`<script>`, `<style>`, `<iframe>`, `<object>`,
//!   `<embed>`, `<form>`, `<svg>`, `<meta>`, `<link>`, etc.) and event handlers
//!   are completely discarded.
//! - Links are allowlisted strictly to `http:`, `https:`, and `mailto:` via
//!   [`sanitize_email_link`], additionally rejecting credential-bearing
//!   `http(s)://user:pass@host` phishing URLs.
//! - All remote external image references (`<img src>`, `<img srcset>`,
//!   `<source srcset>`, `background`, and CSS `url(...)` tracking pixels in
//!   inline `style` or `<style>` blocks) are blocked by default
//!   (`remote_images_blocked = true`).
//! - Only local `cid:` inline images are resolved, and every inline image payload
//!   is validated/sanitized through [`crate::svg_sanitizer::sanitize_svg`] or
//!   [`myoxus_public_render::preview::validate_embedded_raster_data`] before
//!   inclusion.

use std::collections::{BTreeSet, VecDeque};

use scraper::{ElementRef, Html, Node};

use crate::docx::preview::{MAX_PREVIEW_TABLE_COLUMNS, MAX_PREVIEW_TEXT_BYTES, sanitize_preview_link};
use crate::mime_policy::detect_mime;
use crate::svg_sanitizer::sanitize_svg;

use super::blocks::{EmailBlock, EmailInline, EmailListItem};

/// Maximum decoded HTML/text body bytes processed by the sanitizer.
pub const MAX_SANITIZED_BODY_BYTES: usize = 4 * 1024 * 1024;
/// Maximum DOM traversal depth to defend against deeply nested hostile HTML.
const MAX_HTML_TREE_DEPTH: usize = 64;
/// Maximum nodes visited by iterative descendant inspection (`contains_descendant_tag`).
const MAX_DESCENDANT_SCAN_NODES: usize = 4_096;
/// Maximum single inline image byte size (4 MiB).
pub const MAX_INLINE_IMAGE_BYTES: usize = 4 * 1024 * 1024;
/// Maximum decoded raster dimensions (16 megapixels = 4096x4096).
const MAX_INLINE_IMAGE_PIXELS: u64 = 16_777_216;
/// Maximum `alt` text length retained for an inline image.
const MAX_INLINE_IMAGE_ALT_CHARS: usize = 512;

/// Output of HTML/plaintext/RTF body sanitization.
#[derive(Debug, Default)]
pub(crate) struct SanitizedBody {
  pub blocks: Vec<EmailBlock>,
  pub emitted_blocks: usize,
  pub referenced_cids: BTreeSet<String>,
  pub remote_images_blocked_count: usize,
  pub truncated: bool,
}

/// Normalize a `Content-ID` header or `cid:` URI (RFC 2392, including ASCII
/// case-insensitive `cid:` prefix and `%XX` percent-encoding) into a canonical
/// lowercase lookup key.
pub(crate) fn normalize_content_id(raw: &str) -> Option<String> {
  let trimmed = raw.trim();
  let without_scheme = if trimmed
    .as_bytes()
    .get(..4)
    .is_some_and(|p| p.eq_ignore_ascii_case(b"cid:"))
  {
    &trimmed[4..]
  } else {
    trimmed
  };
  let decoded = urlencoding::decode(without_scheme.trim())
    .map(std::borrow::Cow::into_owned)
    .unwrap_or_else(|_| without_scheme.trim().to_string());
  let stripped = decoded.trim().trim_start_matches('<').trim_end_matches('>').trim();
  if stripped.is_empty() || stripped.len() > 512 || stripped.chars().any(char::is_control) {
    return None;
  }
  Some(stripped.to_ascii_lowercase())
}

/// Allow only `http:`, `https:`, and `mailto:` links, additionally blocking
/// credential-bearing `http(s)://user:pass@host` phishing destinations.
pub(crate) fn sanitize_email_link(raw: &str) -> Option<String> {
  let sanitized = sanitize_preview_link(raw)?;
  let parsed = url::Url::parse(&sanitized).ok()?;
  if matches!(parsed.scheme(), "http" | "https") && (!parsed.username().is_empty() || parsed.password().is_some()) {
    return None;
  }
  Some(sanitized)
}

/// Sanitize a candidate local `cid:` inline image payload.
///
/// Allows only `png`, `jpeg`, `gif`, `webp` rasters validated through
/// [`myoxus_public_render::preview::validate_embedded_raster_data`] (including
/// multi-frame GIF and WebP `VP8X`/`ANMF` bomb checks) or `usvg`-sanitized SVGs
/// (`image/svg+xml`). Matches frontend `SAFE_PREVIEW_IMAGE_URI` allowlist.
pub(crate) fn sanitize_inline_image(bytes: &[u8], declared_mime: &str, filename: &str) -> Option<(String, Vec<u8>)> {
  if bytes.is_empty() || bytes.len() > MAX_INLINE_IMAGE_BYTES {
    return None;
  }
  let declared_base = declared_mime.split(';').next().unwrap_or_default().trim();
  let detected = detect_mime(bytes, filename, declared_base);
  let mime = detected.effective_mime.to_ascii_lowercase();

  // Accept SVG either when content detection identifies `image/svg+xml` or when
  // declared as `image/svg+xml` (fail-closed through `sanitize_svg`).
  if mime == "image/svg+xml" || declared_base.eq_ignore_ascii_case("image/svg+xml") {
    let cleaned = sanitize_svg(bytes).ok()?;
    if cleaned.bytes.len() > MAX_INLINE_IMAGE_BYTES {
      return None;
    }
    return Some(("image/svg+xml".to_string(), cleaned.bytes));
  }

  let canonical_mime = match mime.as_str() {
    "image/png" => "image/png",
    "image/jpeg" | "image/jpg" => "image/jpeg",
    "image/gif" => "image/gif",
    "image/webp" => "image/webp",
    _ => return None,
  };
  myoxus_public_render::preview::validate_embedded_raster_data(
    canonical_mime,
    bytes,
    MAX_INLINE_IMAGE_BYTES,
    MAX_INLINE_IMAGE_PIXELS,
  )?;
  Some((canonical_mime.to_string(), bytes.to_vec()))
}

/// Sanitize untrusted e-mail HTML into structured [`EmailBlock`] values within
/// `max_blocks`.
///
/// Only `cid:` image references present in `available_cids` are resolved; all
/// remote `http:`/`https:`/`//` image URLs (including `<style>`, inline
/// `style`, `background`, and `srcset` tracking pixels) are stripped and
/// counted in `remote_images_blocked_count`.
pub(crate) fn sanitize_html_to_blocks(
  html: &str,
  available_cids: &BTreeSet<String>,
  max_blocks: usize,
) -> SanitizedBody {
  let mut truncated = false;
  let bounded = if html.len() > MAX_SANITIZED_BODY_BYTES {
    truncated = true;
    let mut cut = MAX_SANITIZED_BODY_BYTES;
    while cut > 0 && !html.is_char_boundary(cut) {
      cut -= 1;
    }
    &html[..cut]
  } else {
    html
  };

  let document = Html::parse_document(bounded);
  let mut ctx = HtmlWalkCtx {
    available_cids,
    referenced_cids: BTreeSet::new(),
    remote_images_blocked_count: 0,
    emitted_blocks: 0,
    max_blocks,
    truncated,
  };

  let root = document.root_element();
  // Scan `<style>` elements anywhere in the document (including `<head>`) for
  // remote CSS `url(...)` tracking pixels before walking `<body>`.
  ctx.scan_document_styles_for_remote_urls(root);

  let body_node = root
    .child_elements()
    .find(|el| el.value().name().eq_ignore_ascii_case("body"))
    .unwrap_or(root);
  ctx.detect_remote_css_image(body_node.value().attr("style"), body_node.value().attr("background"));

  let mut blocks = Vec::new();
  ctx.walk_block_children(body_node, &mut blocks, 0);

  SanitizedBody {
    blocks,
    emitted_blocks: ctx.emitted_blocks,
    referenced_cids: ctx.referenced_cids,
    remote_images_blocked_count: ctx.remote_images_blocked_count,
    truncated: ctx.truncated,
  }
}

#[derive(Debug, Clone, Default)]
struct InlineStyle {
  bold: bool,
  italic: bool,
  strike: bool,
  code: bool,
  link: Option<String>,
}

struct HtmlWalkCtx<'a> {
  available_cids: &'a BTreeSet<String>,
  referenced_cids: BTreeSet<String>,
  remote_images_blocked_count: usize,
  emitted_blocks: usize,
  max_blocks: usize,
  truncated: bool,
}

impl HtmlWalkCtx<'_> {
  fn can_emit(&mut self) -> bool {
    if self.emitted_blocks >= self.max_blocks {
      self.truncated = true;
      return false;
    }
    true
  }

  fn claim_slot(&mut self) -> bool {
    if self.emitted_blocks >= self.max_blocks {
      self.truncated = true;
      return false;
    }
    self.emitted_blocks += 1;
    true
  }

  fn push_block(&mut self, out: &mut Vec<EmailBlock>, block: EmailBlock) {
    if !self.claim_slot() {
      return;
    }
    out.push(block);
  }

  fn scan_document_styles_for_remote_urls(&mut self, root: ElementRef<'_>) {
    // BFS guarantees `<head><style>` at shallow depth is inspected before large `<body>` trees.
    let mut queue: VecDeque<(ElementRef<'_>, usize)> = VecDeque::from([(root, 0)]);
    let mut visited = 0usize;
    while let Some((el, depth)) = queue.pop_front() {
      if visited >= MAX_DESCENDANT_SCAN_NODES {
        break;
      }
      visited += 1;
      if depth > MAX_HTML_TREE_DEPTH {
        continue;
      }
      if el.value().name().eq_ignore_ascii_case("style") {
        let css = collect_raw_text(el);
        if css_contains_remote_url(&css) {
          self.remote_images_blocked_count += 1;
        }
        continue;
      }
      for child in el.child_elements() {
        if visited + queue.len() >= MAX_DESCENDANT_SCAN_NODES {
          break;
        }
        queue.push_back((child, depth + 1));
      }
    }
  }

  fn detect_remote_css_image(&mut self, style_attr: Option<&str>, bg_attr: Option<&str>) {
    if let Some(bg) = bg_attr
      && is_remote_image_url(bg)
    {
      self.remote_images_blocked_count += 1;
    }
    if let Some(style) = style_attr
      && css_contains_remote_url(style)
    {
      self.remote_images_blocked_count += 1;
    }
  }

  fn detect_remote_srcset(&mut self, srcset: Option<&str>) {
    let Some(raw) = srcset else {
      return;
    };
    if raw
      .split(',')
      .filter_map(|candidate| candidate.split_whitespace().next())
      .any(is_remote_image_url)
    {
      self.remote_images_blocked_count += 1;
    }
  }

  fn walk_block_children(&mut self, parent: ElementRef<'_>, out: &mut Vec<EmailBlock>, depth: usize) {
    if depth >= MAX_HTML_TREE_DEPTH || !self.can_emit() {
      if depth >= MAX_HTML_TREE_DEPTH {
        self.truncated = true;
      }
      return;
    }

    let mut pending_inlines: Vec<EmailInline> = Vec::new();
    let flush_pending = |ctx: &mut Self, pending: &mut Vec<EmailInline>, target: &mut Vec<EmailBlock>| {
      let cleaned = compact_inlines(std::mem::take(pending));
      if !cleaned.is_empty() {
        ctx.push_block(target, EmailBlock::Paragraph { text: cleaned });
      }
    };

    for child in parent.children() {
      if !self.can_emit() {
        break;
      }
      match child.value() {
        Node::Text(text) => {
          push_inline_text(&mut pending_inlines, text.as_ref(), &InlineStyle::default());
        }
        Node::Element(el) => {
          let Some(child_el) = ElementRef::wrap(child) else {
            continue;
          };
          let tag = el.name().to_ascii_lowercase();
          if tag == "source" {
            self.detect_remote_srcset(el.attr("srcset"));
            continue;
          }
          if is_dropped_tag(&tag) {
            continue;
          }
          self.detect_remote_css_image(el.attr("style"), el.attr("background"));

          match tag.as_str() {
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
              flush_pending(self, &mut pending_inlines, out);
              let level = tag.as_bytes()[1].saturating_sub(b'0').clamp(1, 6);
              let mut heading_blocks = Vec::new();
              let inlines =
                self.collect_inlines_with_images(child_el, &InlineStyle::default(), &mut heading_blocks, depth + 1);
              let cleaned = compact_inlines(inlines);
              if !cleaned.is_empty() {
                self.push_block(out, EmailBlock::Heading { level, text: cleaned });
              }
              out.extend(heading_blocks);
            }
            "p" => {
              flush_pending(self, &mut pending_inlines, out);
              let mut img_blocks = Vec::new();
              let inlines =
                self.collect_inlines_with_images(child_el, &InlineStyle::default(), &mut img_blocks, depth + 1);
              let cleaned = compact_inlines(inlines);
              if !cleaned.is_empty() {
                self.push_block(out, EmailBlock::Paragraph { text: cleaned });
              }
              out.extend(img_blocks);
            }
            "blockquote" => {
              flush_pending(self, &mut pending_inlines, out);
              // Inner blocks are already charged against `emitted_blocks` by
              // `walk_block_children`; transform paragraphs in-place to quotes
              // without double-charging `emitted_blocks`.
              let mut inner_blocks = Vec::new();
              self.walk_block_children(child_el, &mut inner_blocks, depth + 1);
              for b in inner_blocks {
                match b {
                  EmailBlock::Paragraph { text } => out.push(EmailBlock::Quote { text }),
                  other => out.push(other),
                }
              }
            }
            "ul" | "ol" => {
              flush_pending(self, &mut pending_inlines, out);
              let ordered = tag == "ol";
              let items = self.collect_list_items(child_el, depth + 1);
              if !items.is_empty() {
                // Individual `<li>` items already claimed slots in `collect_list_items`.
                out.push(EmailBlock::List { ordered, items });
              }
            }
            "pre" => {
              flush_pending(self, &mut pending_inlines, out);
              let raw = collect_raw_text(child_el);
              let trimmed = raw.trim_matches('\n');
              if !trimmed.is_empty() {
                self.push_block(
                  out,
                  EmailBlock::Code {
                    language: None,
                    text: trimmed.to_string(),
                  },
                );
              }
            }
            "hr" => {
              flush_pending(self, &mut pending_inlines, out);
              self.push_block(out, EmailBlock::Divider);
            }
            "table" => {
              flush_pending(self, &mut pending_inlines, out);
              self.handle_table(child_el, out, depth + 1);
            }
            "img" => {
              flush_pending(self, &mut pending_inlines, out);
              self.push_img(out, el.attr("src"), el.attr("srcset"), el.attr("alt"));
            }
            "div" | "section" | "article" | "main" | "header" | "footer" | "aside" | "nav" | "figure"
            | "figcaption" | "center" | "address" | "dl" | "dt" | "dd" | "picture" => {
              flush_pending(self, &mut pending_inlines, out);
              self.walk_block_children(child_el, out, depth + 1);
            }
            _ => {
              let mut img_blocks = Vec::new();
              self.collect_inline_element(
                child_el,
                &InlineStyle::default(),
                &mut pending_inlines,
                &mut img_blocks,
                depth + 1,
              );
              if !img_blocks.is_empty() {
                flush_pending(self, &mut pending_inlines, out);
                out.extend(img_blocks);
              }
            }
          }
        }
        _ => {}
      }
    }

    flush_pending(self, &mut pending_inlines, out);
  }

  fn collect_list_items(&mut self, list_node: ElementRef<'_>, depth: usize) -> Vec<EmailListItem> {
    if depth >= MAX_HTML_TREE_DEPTH {
      self.truncated = true;
      return Vec::new();
    }
    let mut items = Vec::new();
    for li_el in list_node.child_elements() {
      if !li_el.value().name().eq_ignore_ascii_case("li") {
        continue;
      }
      if !self.claim_slot() {
        break;
      }
      self.detect_remote_css_image(li_el.value().attr("style"), li_el.value().attr("background"));
      let mut text_runs = Vec::new();
      let mut sub_blocks = Vec::new();
      for li_child in li_el.children() {
        match li_child.value() {
          Node::Text(t) => push_inline_text(&mut text_runs, t.as_ref(), &InlineStyle::default()),
          Node::Element(sub_el) => {
            let Some(sub_ref) = ElementRef::wrap(li_child) else {
              continue;
            };
            let sub_tag = sub_el.name().to_ascii_lowercase();
            if sub_tag == "source" {
              self.detect_remote_srcset(sub_el.attr("srcset"));
              continue;
            }
            if is_dropped_tag(&sub_tag) {
              continue;
            }
            if sub_tag == "ul" || sub_tag == "ol" {
              let nested_items = self.collect_list_items(sub_ref, depth + 1);
              if !nested_items.is_empty() {
                sub_blocks.push(EmailBlock::List {
                  ordered: sub_tag == "ol",
                  items: nested_items,
                });
              }
            } else if matches!(sub_tag.as_str(), "p" | "div" | "blockquote") {
              if text_runs.is_empty() {
                let runs =
                  self.collect_inlines_with_images(sub_ref, &InlineStyle::default(), &mut sub_blocks, depth + 1);
                text_runs.extend(runs);
              } else {
                self.walk_block_children(sub_ref, &mut sub_blocks, depth + 1);
              }
            } else {
              self.collect_inline_element(
                sub_ref,
                &InlineStyle::default(),
                &mut text_runs,
                &mut sub_blocks,
                depth + 1,
              );
            }
          }
          _ => {}
        }
      }
      let cleaned = compact_inlines(text_runs);
      if !cleaned.is_empty() || !sub_blocks.is_empty() {
        items.push(EmailListItem {
          text: cleaned,
          children: sub_blocks,
        });
      }
    }
    items
  }

  fn handle_table(&mut self, table_node: ElementRef<'_>, out: &mut Vec<EmailBlock>, depth: usize) {
    if depth >= MAX_HTML_TREE_DEPTH {
      self.truncated = true;
      return;
    }

    let mut tr_nodes: Vec<(ElementRef<'_>, bool)> = Vec::new();
    collect_direct_table_rows(table_node, &mut tr_nodes, false);
    if tr_nodes.is_empty() {
      return;
    }

    // Detect single-column / layout wrapper tables (ubiquitous in HTML e-mails)
    // and unwrap them into readable block flow instead of cramping prose into
    // a 1-column grid.
    let max_cols = tr_nodes
      .iter()
      .map(|(tr, _)| direct_table_cells(*tr).len())
      .max()
      .unwrap_or(0);
    let has_nested_table = tr_nodes.iter().any(|(tr, _)| {
      direct_table_cells(*tr)
        .into_iter()
        .any(|cell| contains_descendant_tag_bounded(cell, "table"))
    });
    let role_is_presentation = table_node
      .value()
      .attr("role")
      .is_some_and(|r| r.eq_ignore_ascii_case("presentation") || r.eq_ignore_ascii_case("none"));

    if max_cols <= 1 || has_nested_table || role_is_presentation {
      for (tr, _) in tr_nodes {
        self.detect_remote_css_image(tr.value().attr("style"), tr.value().attr("background"));
        for cell in direct_table_cells(tr) {
          self.detect_remote_css_image(cell.value().attr("style"), cell.value().attr("background"));
          self.walk_block_children(cell, out, depth + 1);
        }
      }
      return;
    }

    let mut rows: Vec<Vec<Vec<EmailInline>>> = Vec::new();
    let mut header_rows = 0usize;
    let mut all_prev_headers = true;
    let mut deferred_images = Vec::new();

    for (tr, in_thead) in tr_nodes {
      if !self.claim_slot() {
        break;
      }
      self.detect_remote_css_image(tr.value().attr("style"), tr.value().attr("background"));
      let cells = direct_table_cells(tr);
      if cells.is_empty() {
        continue;
      }
      if cells.len() > MAX_PREVIEW_TABLE_COLUMNS {
        self.truncated = true;
      }
      let row_is_header = in_thead || cells.iter().all(|c| c.value().name().eq_ignore_ascii_case("th"));
      if row_is_header && all_prev_headers {
        header_rows += 1;
      } else {
        all_prev_headers = false;
      }

      let mut row_cells = Vec::new();
      for cell in cells.into_iter().take(MAX_PREVIEW_TABLE_COLUMNS) {
        self.detect_remote_css_image(cell.value().attr("style"), cell.value().attr("background"));
        let inlines = self.collect_inlines_with_images(cell, &InlineStyle::default(), &mut deferred_images, depth + 1);
        row_cells.push(compact_inlines(inlines));
      }
      rows.push(row_cells);
    }

    if !rows.is_empty() {
      // Rows were already charged against `emitted_blocks` above.
      out.push(EmailBlock::Table { rows, header_rows });
    }
    // Deferred images already claimed their slots inside `collect_inline_element`.
    out.extend(deferred_images);
  }

  fn collect_inlines_with_images(
    &mut self,
    parent: ElementRef<'_>,
    style: &InlineStyle,
    deferred_blocks: &mut Vec<EmailBlock>,
    depth: usize,
  ) -> Vec<EmailInline> {
    let mut runs = Vec::new();
    if depth >= MAX_HTML_TREE_DEPTH {
      self.truncated = true;
      return runs;
    }
    for child in parent.children() {
      match child.value() {
        Node::Text(t) => push_inline_text(&mut runs, t.as_ref(), style),
        Node::Element(_) => {
          if let Some(child_el) = ElementRef::wrap(child) {
            self.collect_inline_element(child_el, style, &mut runs, deferred_blocks, depth + 1);
          }
        }
        _ => {}
      }
    }
    runs
  }

  fn collect_inline_element(
    &mut self,
    el_ref: ElementRef<'_>,
    style: &InlineStyle,
    runs: &mut Vec<EmailInline>,
    deferred_blocks: &mut Vec<EmailBlock>,
    depth: usize,
  ) {
    if depth >= MAX_HTML_TREE_DEPTH {
      self.truncated = true;
      return;
    }
    let el = el_ref.value();
    let tag = el.name().to_ascii_lowercase();
    if tag == "source" {
      self.detect_remote_srcset(el.attr("srcset"));
      return;
    }
    if is_dropped_tag(&tag) {
      return;
    }
    self.detect_remote_css_image(el.attr("style"), el.attr("background"));
    match tag.as_str() {
      "br" => push_literal_inline(runs, "\n", style),
      "img" => {
        self.push_img(deferred_blocks, el.attr("src"), el.attr("srcset"), el.attr("alt"));
      }
      _ => {
        let mut next = style.clone();
        match tag.as_str() {
          "b" | "strong" => next.bold = true,
          "i" | "em" => next.italic = true,
          "s" | "del" | "strike" => next.strike = true,
          "code" | "kbd" | "samp" | "tt" => next.code = true,
          "a" => {
            if let Some(href) = el.attr("href").and_then(sanitize_email_link) {
              next.link = Some(href);
            }
          }
          _ => {}
        }
        for child in el_ref.children() {
          match child.value() {
            Node::Text(t) => push_inline_text(runs, t.as_ref(), &next),
            Node::Element(_) => {
              if let Some(child_el) = ElementRef::wrap(child) {
                self.collect_inline_element(child_el, &next, runs, deferred_blocks, depth + 1);
              }
            }
            _ => {}
          }
        }
      }
    }
  }

  fn push_img(&mut self, out: &mut Vec<EmailBlock>, src: Option<&str>, srcset: Option<&str>, alt: Option<&str>) {
    let raw_src = src.map(str::trim).unwrap_or_default();
    if raw_src
      .as_bytes()
      .get(..4)
      .is_some_and(|p| p.eq_ignore_ascii_case(b"cid:"))
    {
      // Still note if a hostile `srcset` carried a remote tracking URL.
      self.detect_remote_srcset(srcset);
      let Some(cid) = normalize_content_id(raw_src) else {
        return;
      };
      if self.available_cids.contains(&cid) {
        if !self.claim_slot() {
          return;
        }
        self.referenced_cids.insert(cid.clone());
        let clean_alt: String = alt
          .unwrap_or_default()
          .chars()
          .map(|c| if c == '\r' || c == '\n' || c == '\t' { ' ' } else { c })
          .filter(|c| !c.is_control())
          .take(MAX_INLINE_IMAGE_ALT_CHARS)
          .collect::<String>()
          .trim()
          .to_string();
        out.push(EmailBlock::InlineImage {
          content_id: cid,
          alt: clean_alt,
        });
      }
      return;
    }
    if is_remote_image_url(raw_src) {
      self.remote_images_blocked_count += 1;
    } else {
      self.detect_remote_srcset(srcset);
    }
    // Non-`cid:` external or `data:` `<img src>` values are never emitted.
  }
}

fn is_dropped_tag(tag: &str) -> bool {
  matches!(
    tag,
    "script"
      | "style"
      | "noscript"
      | "iframe"
      | "frame"
      | "frameset"
      | "object"
      | "embed"
      | "applet"
      | "form"
      | "input"
      | "button"
      | "select"
      | "option"
      | "textarea"
      | "head"
      | "title"
      | "meta"
      | "link"
      | "base"
      | "svg"
      | "math"
      | "template"
      | "canvas"
      | "audio"
      | "video"
      | "source"
  )
}

fn is_remote_image_url(raw: &str) -> bool {
  let trimmed = raw.trim();
  let lower = trimmed.to_ascii_lowercase();
  lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("//")
}

/// Detect remote `url(http://...)`, `url(https://...)`, or `url(//...)` CSS
/// image loads with optional quotes and whitespace inside `url(...)`.
fn css_contains_remote_url(css: &str) -> bool {
  let lower = css.to_ascii_lowercase();
  let mut rest = lower.as_str();
  while let Some(pos) = rest.find("url(") {
    let after = rest[pos + 4..].trim_start();
    let unquoted = after.trim_start_matches(['\'', '"']).trim_start();
    if unquoted.starts_with("http://") || unquoted.starts_with("https://") || unquoted.starts_with("//") {
      return true;
    }
    rest = &rest[pos + 4..];
  }
  false
}

fn collect_direct_table_rows<'a>(node: ElementRef<'a>, out: &mut Vec<(ElementRef<'a>, bool)>, in_thead: bool) {
  for child in node.child_elements() {
    let name = child.value().name().to_ascii_lowercase();
    match name.as_str() {
      "tr" => out.push((child, in_thead)),
      "thead" => collect_direct_table_rows(child, out, true),
      "tbody" | "tfoot" => collect_direct_table_rows(child, out, false),
      _ => {}
    }
  }
}

fn direct_table_cells<'a>(tr: ElementRef<'a>) -> Vec<ElementRef<'a>> {
  tr.child_elements()
    .filter(|c| {
      let name = c.value().name();
      name.eq_ignore_ascii_case("td") || name.eq_ignore_ascii_case("th")
    })
    .collect()
}

/// Iterative, depth- and node-bounded descendant tag check (defends against
/// stack overflow on deeply nested hostile HTML inside `<table>`).
/// Returns `true` fail-safe when bounds are hit so the table unwraps safely.
fn contains_descendant_tag_bounded(node: ElementRef<'_>, needle: &str) -> bool {
  let mut stack: Vec<(ElementRef<'_>, usize)> = Vec::new();
  for child in node.child_elements() {
    if stack.len() >= MAX_DESCENDANT_SCAN_NODES {
      return true;
    }
    stack.push((child, 1));
  }
  let mut visited = 0usize;
  while let Some((cur, depth)) = stack.pop() {
    visited += 1;
    if visited > MAX_DESCENDANT_SCAN_NODES || depth > MAX_HTML_TREE_DEPTH {
      return true;
    }
    if cur.value().name().eq_ignore_ascii_case(needle) {
      return true;
    }
    for child in cur.child_elements() {
      if visited + stack.len() >= MAX_DESCENDANT_SCAN_NODES {
        return true;
      }
      stack.push((child, depth + 1));
    }
  }
  false
}

fn collect_raw_text(node: ElementRef<'_>) -> String {
  let limit = MAX_PREVIEW_TEXT_BYTES.saturating_add(1);
  let mut out = String::new();
  for desc in node.descendants() {
    if out.len() >= limit {
      break;
    }
    if let Node::Text(t) = desc.value() {
      for ch in t.chars() {
        if !ch.is_control() || ch == '\n' || ch == '\t' {
          out.push(ch);
          if out.len() >= limit {
            break;
          }
        }
      }
    }
  }
  out
}

fn push_inline_text(runs: &mut Vec<EmailInline>, raw: &str, style: &InlineStyle) {
  let mut normalized = String::with_capacity(raw.len());
  let mut prev_space = false;
  for ch in raw.chars() {
    if ch == '\r' || ch == '\n' || ch == '\t' || ch == ' ' {
      if !prev_space {
        normalized.push(' ');
        prev_space = true;
      }
    } else if !ch.is_control() {
      normalized.push(ch);
      prev_space = false;
    }
  }
  if normalized.is_empty() {
    return;
  }
  push_literal_inline(runs, &normalized, style);
}

fn push_literal_inline(runs: &mut Vec<EmailInline>, text: &str, style: &InlineStyle) {
  if text.is_empty() {
    return;
  }
  if let Some(last) = runs.last_mut()
    && last.bold == style.bold
    && last.italic == style.italic
    && last.strike == style.strike
    && last.code == style.code
    && last.link == style.link
  {
    last.text.push_str(text);
    return;
  }
  runs.push(EmailInline {
    text: text.to_string(),
    bold: style.bold,
    italic: style.italic,
    strike: style.strike,
    code: style.code,
    link: style.link.clone(),
  });
}

/// Linear-time O(N) leading/trailing whitespace compaction on inline runs.
fn compact_inlines(mut runs: Vec<EmailInline>) -> Vec<EmailInline> {
  let mut start = 0usize;
  while start < runs.len() {
    let trimmed = runs[start].text.trim_start_matches([' ', '\n']);
    if trimmed.is_empty() {
      start += 1;
    } else {
      if trimmed.len() != runs[start].text.len() {
        runs[start].text = trimmed.to_string();
      }
      break;
    }
  }
  if start > 0 {
    runs.drain(..start);
  }
  while let Some(last) = runs.last_mut() {
    let trimmed = last.text.trim_end_matches([' ', '\n']);
    if trimmed.is_empty() {
      runs.pop();
    } else {
      if trimmed.len() != last.text.len() {
        last.text = trimmed.to_string();
      }
      break;
    }
  }
  runs
}

/// Convert a plain-text e-mail body into structured [`EmailBlock`] values,
/// recognizing quoted reply lines (`> ...`) and blank-line paragraph breaks.
pub(crate) fn sanitize_plain_text_to_blocks(text: &str, max_blocks: usize) -> SanitizedBody {
  let mut truncated = false;
  let bounded = if text.len() > MAX_SANITIZED_BODY_BYTES {
    truncated = true;
    let mut cut = MAX_SANITIZED_BODY_BYTES;
    while cut > 0 && !text.is_char_boundary(cut) {
      cut -= 1;
    }
    &text[..cut]
  } else {
    text
  };

  let mut blocks = Vec::new();
  let mut current_lines: Vec<String> = Vec::new();
  let mut current_quote = false;

  let flush = |lines: &mut Vec<String>, is_quote: bool, out: &mut Vec<EmailBlock>, trunc: &mut bool| {
    if lines.is_empty() {
      return;
    }
    if out.len() >= max_blocks {
      *trunc = true;
      lines.clear();
      return;
    }
    let joined = lines.join("\n");
    lines.clear();
    let trimmed = joined.trim();
    if trimmed.is_empty() {
      return;
    }
    let segs = vec![EmailInline::plain(trimmed)];
    if is_quote {
      out.push(EmailBlock::Quote { text: segs });
    } else {
      out.push(EmailBlock::Paragraph { text: segs });
    }
  };

  for raw_line in bounded.lines() {
    let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
    if line.trim().is_empty() {
      flush(&mut current_lines, current_quote, &mut blocks, &mut truncated);
      continue;
    }
    if blocks.len() >= max_blocks {
      truncated = true;
      break;
    }
    let (is_quote, content) = if let Some(rest) = line.trim_start().strip_prefix('>') {
      (true, rest.strip_prefix(' ').unwrap_or(rest))
    } else {
      (false, line)
    };
    if !current_lines.is_empty() && is_quote != current_quote {
      flush(&mut current_lines, current_quote, &mut blocks, &mut truncated);
      if blocks.len() >= max_blocks {
        truncated = true;
        break;
      }
    }
    current_quote = is_quote;
    let clean: String = content.chars().filter(|c| !c.is_control() || *c == '\t').collect();
    current_lines.push(clean);
  }
  flush(&mut current_lines, current_quote, &mut blocks, &mut truncated);

  let emitted_blocks = blocks.len();
  SanitizedBody {
    blocks,
    emitted_blocks,
    referenced_cids: BTreeSet::new(),
    remote_images_blocked_count: 0,
    truncated,
  }
}

/// Convert a `craft_rtf::Document` (from an Outlook `.msg` RTF body) into
/// structured [`EmailBlock`] values within `max_blocks`.
pub(crate) fn convert_rtf_document_to_blocks(doc: &craft_rtf::Document, max_blocks: usize) -> SanitizedBody {
  let mut blocks = Vec::new();
  let mut emitted_blocks = 0usize;
  let mut truncated = false;

  for blk in &doc.blocks {
    if emitted_blocks >= max_blocks {
      truncated = true;
      break;
    }
    match blk {
      craft_rtf::Block::Para(para) => {
        let inlines = rtf_para_to_inlines(para);
        if inlines.is_empty() {
          continue;
        }
        emitted_blocks += 1;
        if let Some(level) = para.outline_level {
          blocks.push(EmailBlock::Heading {
            level: level.saturating_add(1).clamp(1, 6),
            text: inlines,
          });
        } else {
          blocks.push(EmailBlock::Paragraph { text: inlines });
        }
      }
      craft_rtf::Block::Table(table) => {
        let mut rows = Vec::new();
        for row in &table.rows {
          if emitted_blocks >= max_blocks {
            truncated = true;
            break;
          }
          emitted_blocks += 1;
          if row.len() > MAX_PREVIEW_TABLE_COLUMNS {
            truncated = true;
          }
          let mut cells = Vec::new();
          for cell in row.iter().take(MAX_PREVIEW_TABLE_COLUMNS) {
            let mut cell_inlines = Vec::new();
            for (idx, p) in cell.paras.iter().enumerate() {
              let runs = rtf_para_to_inlines(p);
              if !runs.is_empty() {
                if idx > 0 && !cell_inlines.is_empty() {
                  cell_inlines.push(EmailInline::plain("\n"));
                }
                cell_inlines.extend(runs);
              }
            }
            cells.push(cell_inlines);
          }
          if !cells.is_empty() {
            rows.push(cells);
          }
        }
        if !rows.is_empty() {
          blocks.push(EmailBlock::Table { rows, header_rows: 0 });
        }
      }
    }
  }

  SanitizedBody {
    blocks,
    emitted_blocks,
    referenced_cids: BTreeSet::new(),
    remote_images_blocked_count: 0,
    truncated,
  }
}

fn rtf_para_to_inlines(para: &craft_rtf::Para) -> Vec<EmailInline> {
  let mut runs = Vec::new();
  for run in &para.runs {
    let text: String = run
      .text
      .chars()
      .map(|c| match c {
        craft_rtf::PAGE_BREAK | craft_rtf::COLUMN_BREAK => '\n',
        other => other,
      })
      .filter(|c| !c.is_control() || *c == '\n' || *c == '\t')
      .collect();
    if text.is_empty() {
      continue;
    }
    let style = InlineStyle {
      bold: run.fmt.bold,
      italic: run.fmt.italic,
      strike: run.fmt.strike,
      code: false,
      link: None,
    };
    push_literal_inline(&mut runs, &text, &style);
  }
  compact_inlines(runs)
}
