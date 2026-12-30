// SPDX-License-Identifier: AGPL-3.0-or-later
//! Pure Confluence XHTML Storage & HTML Space Export -> Native Virgultum Yjs
//! converter.
//!
//! Parses Confluence XHTML storage format (`ac:*` / `ri:*` namespaces,
//! `<![CDATA[...]]>` macro bodies) and Confluence HTML Space exports with
//! `quick-xml` (preserving CDATA verbatim and refusing DTD/XXE expansion) into
//! a bounded DOM tree, then projects canonical Virgultum blocks through
//! [`YjsDocumentBuilder`].
//!
//! Security & fidelity invariants:
//! - Literal `code` and `mermaid` macro bodies stay byte-for-byte untouched.
//! - Internal `LinkedPage` references emit Virgultum's mandatory single-space
//!   atomic embed placeholder (`" "`) with the label solely in `reference.title`
//!   and never inherit inline `code`.
//! - Non-ordinary children inside callouts/panels/expand (`table`, `image`,
//!   `attachment`, `bookmark`, `divider`, `table-of-contents`, `mermaid`) are
//!   hoisted cleanly as ordered following siblings after exiting the outermost
//!   callout container.
//! - Inline attachment/image references emit real companion `myoxus:attachment`
//!   / `myoxus:image` blocks so every key in `referenced_asset_keys` is backed
//!   by an authoritative Yjs blob reference (`document_blob_keys`).
//! - Unsafe URL schemes (`javascript:`, `vbscript:`, `data:`, `file:`,
//!   protocol-relative `//`, control-obfuscated schemes) and forged
//!   `myoxus-snapshot-*` URIs are stripped or neutralized with redacted
//!   diagnostics.
//! - Diagnostics never leak raw page titles, macro bodies, URLs, or file paths.

use std::collections::{BTreeSet, HashMap, HashSet};

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use yjs::{MarkdownDocumentReference, YjsDocumentBuilder, YjsTextSegment};

use super::percent_decode_safe;
use crate::notion_format::{is_reserved_snapshot_uri, is_safe_external_href, is_safe_link_href};
use myoxus_workspace_import::{WorkspaceImportDiagnostic, WorkspaceImportDiagnosticCode};

/// Hard cap on DOM tree nesting depth (prevents stack overflow on adversarial input).
const MAX_CONFLUENCE_NESTING_DEPTH: usize = 100;
/// Hard cap on total DOM nodes built for one Confluence document.
const MAX_CONFLUENCE_DOM_NODES: usize = 250_000;
/// Canonical Virgultum table dimensions (matching `yjs::builder`).
const MAX_YJS_TABLE_ROWS: usize = 1_000;
const MAX_YJS_TABLE_COLS: usize = 100;
const MAX_YJS_TABLE_CELLS: usize = 100_000;

/// Source markup flavor for one Confluence document body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfluenceBodyFormat {
  /// Confluence XML export storage format (`<ac:*>`, `<ri:*>`, CDATA).
  XhtmlStorage,
  /// Confluence HTML space export page (`<div id="main-content">`, `.confluence-information-macro`, etc.).
  HtmlExport,
}

/// Target metadata for one imported Confluence page in the same space.
#[derive(Debug, Clone)]
pub struct ConfluencePageTarget {
  pub source_id: String,
  pub target_doc_id: String,
  pub title: String,
  pub parent_source_id: Option<String>,
}

/// Target metadata for one imported Confluence archive attachment (zero bytes in RAM).
#[derive(Debug, Clone)]
pub struct ConfluenceAssetTarget {
  pub source_key: String,
  pub target_blob_key: String,
  pub alias_keys: Vec<String>,
  pub size_bytes: u64,
}

/// Pure, metadata-only conversion context for one Confluence page.
pub struct ConfluenceBodyContext<'a> {
  pub source_id: &'a str,
  pub title: &'a str,
  pub parent_source_id: Option<&'a str>,
  pub local_space_key: Option<&'a str>,
  pub format: ConfluenceBodyFormat,
  pub pages: &'a [ConfluencePageTarget],
  pub assets: &'a [ConfluenceAssetTarget],
}

/// Conversion output for one Confluence document body.
#[derive(Debug)]
pub struct ConfluenceBodyConversion {
  pub update: Vec<u8>,
  pub block_count: usize,
  pub rewritten_internal_links: usize,
  pub referenced_asset_keys: Vec<String>,
  pub diagnostics: Vec<WorkspaceImportDiagnostic>,
}

/// Prebuilt O(P + A) lookup index over a Confluence space's pages and assets
/// so multi-page conversion runs in O(P + A) instead of O(P * (P + A)).
pub struct ConfluenceConversionIndex {
  pages: Vec<ConfluencePageTarget>,
  assets: Vec<ConfluenceAssetTarget>,
  pages_by_title_lower: HashMap<String, Vec<usize>>,
  pages_by_source_lower: HashMap<String, usize>,
  assets_by_key_lower: HashMap<String, usize>,
  assets_by_leaf_lower: HashMap<String, Vec<usize>>,
}

impl ConfluenceConversionIndex {
  pub fn new(pages: Vec<ConfluencePageTarget>, assets: Vec<ConfluenceAssetTarget>) -> Self {
    let mut pages_by_title_lower: HashMap<String, Vec<usize>> = HashMap::with_capacity(pages.len());
    let mut pages_by_source_lower: HashMap<String, usize> = HashMap::with_capacity(pages.len());
    for (idx, page) in pages.iter().enumerate() {
      let title_key = normalize_title_key(&page.title);
      if !title_key.is_empty() {
        pages_by_title_lower.entry(title_key).or_default().push(idx);
      }
      pages_by_source_lower.insert(page.source_id.to_ascii_lowercase(), idx);
    }

    let mut assets_by_key_lower: HashMap<String, usize> = HashMap::with_capacity(assets.len());
    let mut assets_by_leaf_lower: HashMap<String, Vec<usize>> = HashMap::with_capacity(assets.len());
    let mut leaf_seen: HashSet<(String, usize)> = HashSet::with_capacity(assets.len());
    for (idx, asset) in assets.iter().enumerate() {
      assets_by_key_lower.insert(asset.source_key.to_ascii_lowercase(), idx);
      if let Some(leaf) = asset.source_key.rsplit('/').next()
        && !leaf.is_empty()
      {
        let leaf_lower = leaf.to_ascii_lowercase();
        if leaf_seen.insert((leaf_lower.clone(), idx)) {
          assets_by_leaf_lower.entry(leaf_lower).or_default().push(idx);
        }
      }
      for alias in &asset.alias_keys {
        assets_by_key_lower.insert(alias.to_ascii_lowercase(), idx);
        if let Some(leaf) = alias.rsplit('/').next()
          && !leaf.is_empty()
        {
          let leaf_lower = leaf.to_ascii_lowercase();
          if leaf_seen.insert((leaf_lower.clone(), idx)) {
            assets_by_leaf_lower.entry(leaf_lower).or_default().push(idx);
          }
        }
      }
    }

    Self {
      pages,
      assets,
      pages_by_title_lower,
      pages_by_source_lower,
      assets_by_key_lower,
      assets_by_leaf_lower,
    }
  }
}

/// Metadata for a single Confluence page converted against a shared
/// [`ConfluenceConversionIndex`].
pub struct ConfluencePageBodyMeta<'a> {
  pub source_id: &'a str,
  pub title: &'a str,
  pub parent_source_id: Option<&'a str>,
  pub local_space_key: Option<&'a str>,
  pub format: ConfluenceBodyFormat,
}

/// Convert one Confluence XHTML storage or HTML export document into a canonical
/// Virgultum Yjs update using a prebuilt O(P + A) space index.
pub fn convert_confluence_body_with_index(
  source: &str,
  meta: &ConfluencePageBodyMeta<'_>,
  index: &ConfluenceConversionIndex,
) -> ConfluenceBodyConversion {
  let mut diagnostics = Vec::new();
  let root = parse_confluence_dom(source, meta.source_id, meta.format, &mut diagnostics);

  let effective_root = if meta.format == ConfluenceBodyFormat::HtmlExport {
    find_html_main_content(&root).unwrap_or(&root)
  } else {
    &root
  };

  let mut state = ConverterState::new(meta, index, diagnostics);
  emit_children(effective_root, &mut state, 0, 0);
  state.drain_deferred_list_blocks();
  state.drain_hoisted();
  state.drain_companion_blocks();

  let block_count = state.builder.block_count();
  let update = state.builder.encode();

  ConfluenceBodyConversion {
    update,
    block_count,
    rewritten_internal_links: state.rewritten_internal_links,
    referenced_asset_keys: state.referenced_asset_keys.into_iter().collect(),
    diagnostics: state.diagnostics,
  }
}

/// Convert one Confluence XHTML storage or HTML export document into a canonical
/// Virgultum Yjs update.
pub fn convert_confluence_body(source: &str, context: &ConfluenceBodyContext<'_>) -> ConfluenceBodyConversion {
  let index = ConfluenceConversionIndex::new(context.pages.to_vec(), context.assets.to_vec());
  convert_confluence_body_with_index(
    source,
    &ConfluencePageBodyMeta {
      source_id: context.source_id,
      title: context.title,
      parent_source_id: context.parent_source_id,
      local_space_key: context.local_space_key,
      format: context.format,
    },
    &index,
  )
}

// ============================================================================
// Bounded `quick-xml` DOM Tree (Preserves CDATA & Namespaces Without XXE/DTD)
// ============================================================================

#[derive(Debug)]
enum ConfluenceNode {
  Element(ConfluenceElement),
  Text(String),
}

#[derive(Debug)]
struct ConfluenceElement {
  /// Lowercased qualified tag name (e.g. `"ac:structured-macro"`, `"ri:page"`, `"div"`).
  tag: String,
  /// Lowercased qualified attribute names -> decoded values.
  attrs: Vec<(String, String)>,
  children: Vec<ConfluenceNode>,
}

impl ConfluenceElement {
  fn new(tag: String, attrs: Vec<(String, String)>) -> Self {
    Self {
      tag,
      attrs,
      children: Vec::new(),
    }
  }

  fn attr(&self, name: &str) -> Option<&str> {
    self.attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
  }

  /// Match either qualified (`ac:name`) or unprefixed (`name`) attribute names.
  fn attr_local(&self, local: &str) -> Option<&str> {
    self
      .attrs
      .iter()
      .find(|(k, _)| k == local || k.rsplit_once(':').is_some_and(|(_, tail)| tail == local))
      .map(|(_, v)| v.as_str())
  }

  fn has_class(&self, expected: &str) -> bool {
    self.attr("class").is_some_and(|classes| {
      classes
        .split_ascii_whitespace()
        .any(|token| token.eq_ignore_ascii_case(expected))
    })
  }

  fn child_elements(&self) -> impl Iterator<Item = &ConfluenceElement> {
    self.children.iter().filter_map(|node| match node {
      ConfluenceNode::Element(el) => Some(el),
      ConfluenceNode::Text(_) => None,
    })
  }

  fn find_first_descendant<'a>(
    &'a self,
    predicate: &dyn Fn(&ConfluenceElement) -> bool,
  ) -> Option<&'a ConfluenceElement> {
    for child in self.child_elements() {
      if predicate(child) {
        return Some(child);
      }
      if let Some(found) = child.find_first_descendant(predicate) {
        return Some(found);
      }
    }
    None
  }

  /// Collect exact raw text without whitespace collapsing (used for literal code/Mermaid).
  fn raw_text(&self) -> String {
    let mut out = String::new();
    self.append_raw_text(&mut out);
    out
  }

  fn append_raw_text(&self, out: &mut String) {
    for child in &self.children {
      match child {
        ConfluenceNode::Text(text) => out.push_str(text),
        ConfluenceNode::Element(el) => {
          if el.tag == "br" {
            out.push('\n');
          } else {
            el.append_raw_text(out);
          }
        }
      }
    }
  }

  fn normalized_text(&self) -> String {
    collapse_whitespace(&self.raw_text())
  }
}

fn is_html_void_element(tag: &str) -> bool {
  matches!(
    tag,
    "area"
      | "base"
      | "br"
      | "col"
      | "embed"
      | "hr"
      | "img"
      | "input"
      | "link"
      | "meta"
      | "param"
      | "source"
      | "track"
      | "wbr"
  )
}

fn parse_confluence_dom(
  source: &str,
  source_id: &str,
  format: ConfluenceBodyFormat,
  diagnostics: &mut Vec<WorkspaceImportDiagnostic>,
) -> ConfluenceElement {
  let mut reader = Reader::from_str(source);
  let cfg = reader.config_mut();
  cfg.check_end_names = false;
  cfg.allow_dangling_amp = true;
  cfg.allow_unmatched_ends = true;
  cfg.expand_empty_elements = false;

  let mut stack: Vec<ConfluenceElement> = vec![ConfluenceElement::new("__root__".to_string(), Vec::new())];
  let mut node_count = 0_usize;
  let mut reported_depth_cap = false;
  let mut truncated_by_node_cap = false;
  let mut ignored_raw_tag: Option<&'static str> = None;
  let mut in_head = false;
  let mut elided_depth = 0_usize;

  let report_node_cap = |truncated: &mut bool, diags: &mut Vec<WorkspaceImportDiagnostic>| {
    if !*truncated {
      *truncated = true;
      diags.push(
        WorkspaceImportDiagnostic::informational(
          WorkspaceImportDiagnosticCode::MixWorkspaceImportVaultContentNormalized,
          "Confluence document exceeded maximum DOM node budget and trailing content was truncated",
        )
        .with_source_context(source_id, "dom"),
      );
    }
  };

  loop {
    match reader.read_event() {
      Ok(Event::Eof) => break,
      Err(_) => {
        diagnostics.push(
          WorkspaceImportDiagnostic::informational(
            WorkspaceImportDiagnosticCode::MixWorkspaceImportVaultContentNormalized,
            "Confluence markup ended with a recoverable syntax error; partial content was preserved",
          )
          .with_source_context(source_id, "dom"),
        );
        break;
      }
      Ok(Event::DocType(ref dt)) => {
        if ignored_raw_tag.is_some() || truncated_by_node_cap {
          continue;
        }
        let is_clean_html5 = format == ConfluenceBodyFormat::HtmlExport
          && String::from_utf8_lossy(dt.as_ref()).trim().eq_ignore_ascii_case("html");
        if !is_clean_html5 {
          diagnostics.push(
            WorkspaceImportDiagnostic::informational(
              WorkspaceImportDiagnosticCode::MixWorkspaceImportVaultContentNormalized,
              "Confluence document DOCTYPE declaration was stripped during conversion",
            )
            .with_source_context(source_id, "doctype"),
          );
        }
      }
      Ok(Event::Start(ref start)) => {
        if truncated_by_node_cap {
          continue;
        }
        let tag = String::from_utf8_lossy(start.name().as_ref()).to_ascii_lowercase();
        if ignored_raw_tag.is_some() {
          continue;
        }
        if in_head {
          if tag == "body" {
            in_head = false;
          } else {
            if let Some(raw_tag) = match_raw_ignored_tag(&tag) {
              ignored_raw_tag = Some(raw_tag);
            }
            continue;
          }
        }
        if let Some(raw_tag) = match_raw_ignored_tag(&tag) {
          ignored_raw_tag = Some(raw_tag);
          continue;
        }
        if tag == "head" {
          in_head = true;
          continue;
        }

        let is_void = !tag.contains(':') && is_html_void_element(&tag);

        if elided_depth > 0 {
          if !is_void {
            elided_depth = elided_depth.saturating_add(1);
          }
          continue;
        }

        if node_count >= MAX_CONFLUENCE_DOM_NODES {
          report_node_cap(&mut truncated_by_node_cap, diagnostics);
          continue;
        }

        let attrs = parse_element_attrs(start);

        // Auto-close standard HTML optional end tags for non-namespaced tags.
        if !tag.contains(':') && !is_void {
          while stack.len() > 1 {
            let top_tag = stack.last().expect("stack non-empty").tag.as_str();
            let auto_close = matches!(
              (top_tag, tag.as_str()),
              (
                "p",
                "p"
                  | "div"
                  | "h1"
                  | "h2"
                  | "h3"
                  | "h4"
                  | "h5"
                  | "h6"
                  | "ul"
                  | "ol"
                  | "table"
                  | "hr"
                  | "blockquote"
                  | "pre"
                  | "section"
                  | "article"
              ) | ("li", "li")
                | ("dt", "dt" | "dd")
                | ("dd", "dt" | "dd")
                | ("td" | "th", "td" | "th" | "tr")
                | ("tr", "tr")
                | ("option", "option")
            );
            if auto_close {
              let closed = stack.pop().expect("stack len > 1");
              stack
                .last_mut()
                .expect("root present")
                .children
                .push(ConfluenceNode::Element(closed));
            } else {
              break;
            }
          }
        }

        if is_void {
          node_count += 1;
          stack
            .last_mut()
            .expect("root present")
            .children
            .push(ConfluenceNode::Element(ConfluenceElement::new(tag, attrs)));
          continue;
        }

        if stack.len() > MAX_CONFLUENCE_NESTING_DEPTH {
          if !reported_depth_cap {
            reported_depth_cap = true;
            diagnostics.push(
              WorkspaceImportDiagnostic::informational(
                WorkspaceImportDiagnosticCode::MixWorkspaceImportVaultContentNormalized,
                "Deeply nested Confluence markup exceeded recursion limit and was flattened",
              )
              .with_source_context(source_id, "dom"),
            );
          }
          elided_depth = 1;
          continue;
        }

        node_count += 1;
        stack.push(ConfluenceElement::new(tag, attrs));
      }
      Ok(Event::Empty(ref empty)) => {
        if truncated_by_node_cap || ignored_raw_tag.is_some() || in_head || elided_depth > 0 {
          continue;
        }
        let tag = String::from_utf8_lossy(empty.name().as_ref()).to_ascii_lowercase();
        if match_raw_ignored_tag(&tag).is_some() || tag == "head" {
          continue;
        }
        if node_count >= MAX_CONFLUENCE_DOM_NODES {
          report_node_cap(&mut truncated_by_node_cap, diagnostics);
          continue;
        }
        let attrs = parse_element_attrs(empty);
        node_count += 1;
        stack
          .last_mut()
          .expect("root present")
          .children
          .push(ConfluenceNode::Element(ConfluenceElement::new(tag, attrs)));
      }
      Ok(Event::Text(ref text)) => {
        if truncated_by_node_cap || ignored_raw_tag.is_some() || in_head {
          continue;
        }
        let chunk = String::from_utf8_lossy(text.as_ref());
        push_dom_text(stack.last_mut().expect("root present"), &chunk);
      }
      Ok(Event::CData(ref cdata)) => {
        if truncated_by_node_cap || ignored_raw_tag.is_some() || in_head {
          continue;
        }
        let chunk = String::from_utf8_lossy(cdata.as_ref());
        push_dom_text(stack.last_mut().expect("root present"), &chunk);
      }
      Ok(Event::GeneralRef(ref r)) => {
        if truncated_by_node_cap || ignored_raw_tag.is_some() || in_head {
          continue;
        }
        let resolved = resolve_safe_entity(r);
        push_dom_text(stack.last_mut().expect("root present"), &resolved);
      }
      Ok(Event::End(ref end)) => {
        if truncated_by_node_cap {
          continue;
        }
        let tag = String::from_utf8_lossy(end.name().as_ref()).to_ascii_lowercase();
        if let Some(raw_tag) = ignored_raw_tag {
          if tag == raw_tag {
            ignored_raw_tag = None;
          }
          continue;
        }
        if in_head {
          if tag == "head" {
            in_head = false;
          }
          continue;
        }
        let is_void = !tag.contains(':') && is_html_void_element(&tag);
        if is_void {
          continue;
        }
        if elided_depth > 0 {
          elided_depth = elided_depth.saturating_sub(1);
          continue;
        }
        if let Some(pos) = stack.iter().rposition(|el| el.tag == tag)
          && pos > 0
        {
          while stack.len() > pos {
            let closed = stack.pop().expect("pos > 0");
            stack
              .last_mut()
              .expect("root present")
              .children
              .push(ConfluenceNode::Element(closed));
          }
        }
      }
      Ok(Event::Decl(_)) | Ok(Event::Comment(_)) | Ok(Event::PI(_)) => {}
    }
  }

  while stack.len() > 1 {
    let closed = stack.pop().expect("stack len > 1");
    stack
      .last_mut()
      .expect("root present")
      .children
      .push(ConfluenceNode::Element(closed));
  }
  stack.pop().expect("root element")
}

fn match_raw_ignored_tag(tag: &str) -> Option<&'static str> {
  match tag {
    "script" => Some("script"),
    "style" => Some("style"),
    "noscript" => Some("noscript"),
    _ => None,
  }
}

fn push_dom_text(parent: &mut ConfluenceElement, chunk: &str) {
  if chunk.is_empty() {
    return;
  }
  if let Some(ConfluenceNode::Text(last)) = parent.children.last_mut() {
    last.push_str(chunk);
  } else {
    parent.children.push(ConfluenceNode::Text(chunk.to_string()));
  }
}

fn parse_element_attrs(start: &BytesStart<'_>) -> Vec<(String, String)> {
  let mut attrs = Vec::new();
  for attr in start.attributes().flatten() {
    let key = String::from_utf8_lossy(attr.key.as_ref()).to_ascii_lowercase();
    let raw = String::from_utf8_lossy(&attr.value);
    let decoded = unescape_attr_value(&raw);
    attrs.push((key, decoded));
  }
  attrs
}

/// Bounded XML+HTML attribute entity unescaper with zero DTD expansion:
/// resolves numeric char refs (excluding `\0`), XML predefined entities, and
/// safe HTML named entities (`&nbsp;`, `&ndash;`, `&mdash;`, etc.).
fn unescape_attr_value(raw: &str) -> String {
  if !raw.as_bytes().contains(&b'&') {
    return raw.to_string();
  }
  let mut out = String::with_capacity(raw.len());
  let bytes = raw.as_bytes();
  let mut i = 0_usize;
  while i < bytes.len() {
    if bytes[i] == b'&'
      && let Some(semi_rel) = bytes[i + 1..].iter().take(32).position(|&b| b == b';')
    {
      let entity = &raw[i + 1..i + 1 + semi_rel];
      if let Some(resolved) = resolve_entity_name(entity) {
        out.push_str(&resolved);
        i += semi_rel + 2;
        continue;
      }
    }
    let ch = raw[i..].chars().next().expect("valid UTF-8 char");
    if ch != '\0' {
      out.push(ch);
    }
    i += ch.len_utf8();
  }
  out
}

fn resolve_safe_entity(reference: &quick_xml::events::BytesRef<'_>) -> String {
  if let Ok(Some(ch)) = reference.resolve_char_ref() {
    if ch != '\0' {
      return ch.to_string();
    }
    return String::new();
  }
  let raw: &[u8] = reference.as_ref();
  let name = String::from_utf8_lossy(raw);
  resolve_entity_name(&name).unwrap_or_else(|| format!("&{name};"))
}

fn resolve_entity_name(name: &str) -> Option<String> {
  if let Some(rest) = name.strip_prefix('#') {
    let code = if let Some(hex) = rest.strip_prefix('x').or_else(|| rest.strip_prefix('X')) {
      u32::from_str_radix(hex, 16).ok()?
    } else {
      rest.parse::<u32>().ok()?
    };
    let ch = char::from_u32(code)?;
    return (ch != '\0').then(|| ch.to_string());
  }
  if let Some(predefined) = quick_xml::escape::resolve_predefined_entity(name) {
    return Some(predefined.to_string());
  }
  let resolved = match name {
    "nbsp" => "\u{00a0}",
    "ndash" => "\u{2013}",
    "mdash" => "\u{2014}",
    "lsquo" => "\u{2018}",
    "rsquo" => "\u{2019}",
    "ldquo" => "\u{201c}",
    "rdquo" => "\u{201d}",
    "hellip" => "\u{2026}",
    "bull" => "\u{2022}",
    "middot" => "\u{00b7}",
    "copy" => "\u{00a9}",
    "reg" => "\u{00ae}",
    "trade" => "\u{2122}",
    "laquo" => "\u{00ab}",
    "raquo" => "\u{00bb}",
    "larr" => "\u{2190}",
    "rarr" => "\u{2192}",
    "uarr" => "\u{2191}",
    "darr" => "\u{2193}",
    "times" => "\u{00d7}",
    "divide" => "\u{00f7}",
    "plusmn" => "\u{00b1}",
    "deg" => "\u{00b0}",
    "euro" => "\u{20ac}",
    "pound" => "\u{00a3}",
    "yen" => "\u{00a5}",
    "cent" => "\u{00a2}",
    "sect" => "\u{00a7}",
    "para" => "\u{00b6}",
    _ => return None,
  };
  Some(resolved.to_string())
}

fn find_html_main_content(root: &ConfluenceElement) -> Option<&ConfluenceElement> {
  root
    .find_first_descendant(&|el| el.attr("id").is_some_and(|id| id.eq_ignore_ascii_case("main-content")))
    .or_else(|| root.find_first_descendant(&|el| el.has_class("wiki-content")))
    .or_else(|| root.find_first_descendant(&|el| el.tag == "body"))
}

// ============================================================================
// Conversion Engine & Resolution Indexes
// ============================================================================

#[derive(Clone, Default)]
struct InlineStyle {
  bold: bool,
  italic: bool,
  strike: bool,
  underline: bool,
  code: bool,
  link: Option<String>,
}

/// Companion native media block queued when an attachment or archive image
/// appears inline inside prose/table/list so every `referenced_asset_keys`
/// entry is backed by a real Yjs block (`document_blob_keys`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum PendingCompanionBlock {
  Attachment {
    target_blob_key: String,
    name: String,
    mime: String,
    size_bytes: i64,
  },
  Image {
    target_blob_key: String,
    caption: String,
  },
}

struct ConverterState<'a, 'dom> {
  builder: YjsDocumentBuilder,
  context: &'a ConfluencePageBodyMeta<'a>,
  index: &'a ConfluenceConversionIndex,
  rewritten_internal_links: usize,
  referenced_asset_keys: BTreeSet<String>,
  diagnostics: Vec<WorkspaceImportDiagnostic>,
  callout_depth: usize,
  list_nesting_depth: usize,
  hoisted_after_callout: Vec<&'dom ConfluenceElement>,
  deferred_after_list: Vec<&'dom ConfluenceElement>,
  pending_companion_blocks: Vec<PendingCompanionBlock>,
  pending_companion_seen: HashSet<PendingCompanionBlock>,
}

impl<'a, 'dom> ConverterState<'a, 'dom> {
  fn new(
    context: &'a ConfluencePageBodyMeta<'a>,
    index: &'a ConfluenceConversionIndex,
    diagnostics: Vec<WorkspaceImportDiagnostic>,
  ) -> Self {
    Self {
      builder: YjsDocumentBuilder::new(context.title),
      context,
      index,
      rewritten_internal_links: 0,
      referenced_asset_keys: BTreeSet::new(),
      diagnostics,
      callout_depth: 0,
      list_nesting_depth: 0,
      hoisted_after_callout: Vec::new(),
      deferred_after_list: Vec::new(),
      pending_companion_blocks: Vec::new(),
      pending_companion_seen: HashSet::new(),
    }
  }

  fn push_info_diag(&mut self, block_hint: &str, message: impl Into<String>) {
    self.diagnostics.push(
      WorkspaceImportDiagnostic::informational(
        WorkspaceImportDiagnosticCode::MixWorkspaceImportVaultContentNormalized,
        message,
      )
      .with_source_context(self.context.source_id, block_hint),
    );
  }

  fn push_missing_asset_diag(&mut self, block_hint: &str) {
    self.diagnostics.push(
      WorkspaceImportDiagnostic::informational(
        WorkspaceImportDiagnosticCode::MixWorkspaceImportAssetMissing,
        "Referenced Confluence attachment is not present in the imported space archive",
      )
      .with_source_context(self.context.source_id, block_hint),
    );
  }

  fn queue_companion_block(&mut self, block: PendingCompanionBlock) {
    if self.pending_companion_seen.insert(block.clone()) {
      self.pending_companion_blocks.push(block);
    }
  }

  /// Emit queued companion attachment/image blocks once we are back at root
  /// (outside callouts and outside nested list items so `list_parent_ids` and
  /// callout child invariants stay strictly intact).
  fn drain_companion_blocks(&mut self) {
    if self.callout_depth != 0 || self.list_nesting_depth != 0 || self.pending_companion_blocks.is_empty() {
      return;
    }
    self.pending_companion_seen.clear();
    let pending = std::mem::take(&mut self.pending_companion_blocks);
    for item in pending {
      match item {
        PendingCompanionBlock::Attachment {
          target_blob_key,
          name,
          mime,
          size_bytes,
        } => {
          self.builder.push_file(&target_blob_key, &name, &mime, size_bytes);
        }
        PendingCompanionBlock::Image {
          target_blob_key,
          caption,
        } => {
          self.builder.push_image(&target_blob_key, &caption);
        }
      }
    }
  }

  fn drain_hoisted(&mut self) {
    if self.callout_depth != 0 {
      return;
    }
    if !self.hoisted_after_callout.is_empty() {
      let pending = std::mem::take(&mut self.hoisted_after_callout);
      for el in pending {
        emit_block(el, self, 0, 0);
      }
    }
    self.drain_companion_blocks();
  }

  fn drain_deferred_list_blocks(&mut self) {
    if self.list_nesting_depth != 0 {
      return;
    }
    if !self.deferred_after_list.is_empty() {
      let pending = std::mem::take(&mut self.deferred_after_list);
      for el in pending {
        emit_block(el, self, 0, 0);
      }
    }
    self.drain_companion_blocks();
  }

  fn resolve_asset_by_filename(&self, filename: &str) -> Option<&'a ConfluenceAssetTarget> {
    let trimmed = filename.trim();
    if trimmed.is_empty() {
      return None;
    }
    let decoded = percent_decode_safe(trimmed);
    let page_scoped = format!("attachments/{}/{trimmed}", self.context.source_id).to_ascii_lowercase();
    if let Some(&idx) = self.index.assets_by_key_lower.get(&page_scoped) {
      return Some(&self.index.assets[idx]);
    }
    let page_scoped_decoded = format!("attachments/{}/{decoded}", self.context.source_id).to_ascii_lowercase();
    if let Some(&idx) = self.index.assets_by_key_lower.get(&page_scoped_decoded) {
      return Some(&self.index.assets[idx]);
    }
    if let Some(numeric_id) = extract_numeric_page_id_from_source_id(self.context.source_id) {
      let by_num = format!("attachments/{numeric_id}/{trimmed}").to_ascii_lowercase();
      if let Some(&idx) = self.index.assets_by_key_lower.get(&by_num) {
        return Some(&self.index.assets[idx]);
      }
      let by_num_decoded = format!("attachments/{numeric_id}/{decoded}").to_ascii_lowercase();
      if let Some(&idx) = self.index.assets_by_key_lower.get(&by_num_decoded) {
        return Some(&self.index.assets[idx]);
      }
    }
    if let Some(&idx) = self.index.assets_by_key_lower.get(&trimmed.to_ascii_lowercase()) {
      return Some(&self.index.assets[idx]);
    }
    if let Some(&idx) = self.index.assets_by_key_lower.get(&decoded.to_ascii_lowercase()) {
      return Some(&self.index.assets[idx]);
    }
    let leaf = decoded.rsplit('/').next().unwrap_or(&decoded).to_ascii_lowercase();
    if let Some(candidates) = self.index.assets_by_leaf_lower.get(&leaf)
      && candidates.len() == 1
    {
      return Some(&self.index.assets[candidates[0]]);
    }
    None
  }

  fn resolve_asset_by_href(&self, href: &str) -> Option<&'a ConfluenceAssetTarget> {
    let clean = strip_fragment_and_query(href).trim().trim_start_matches("./");
    if clean.is_empty() {
      return None;
    }
    if let Some(&idx) = self.index.assets_by_key_lower.get(&clean.to_ascii_lowercase()) {
      return Some(&self.index.assets[idx]);
    }
    let decoded = percent_decode_safe(clean);
    let clean_decoded = decoded.trim_start_matches("./");
    if let Some(&idx) = self.index.assets_by_key_lower.get(&clean_decoded.to_ascii_lowercase()) {
      return Some(&self.index.assets[idx]);
    }
    self.resolve_asset_by_filename(clean_decoded)
  }

  fn resolve_page_by_title(&mut self, title: &str, space_key: Option<&str>) -> PageLookupOutcome<'a> {
    if let Some(sk) = space_key.map(str::trim).filter(|s| !s.is_empty()) {
      match self.context.local_space_key.map(str::trim).filter(|s| !s.is_empty()) {
        Some(local) if sk.eq_ignore_ascii_case(local) => {}
        _ => {
          self.push_info_diag(
            "link",
            "Cross-space Confluence link cannot be resolved within a single-space import",
          );
          return PageLookupOutcome::CrossSpace;
        }
      }
    }

    let key = normalize_title_key(title);
    let Some(candidates) = self.index.pages_by_title_lower.get(&key) else {
      self.push_info_diag(
        "link",
        "Unresolved internal Confluence page link was preserved as plain text",
      );
      return PageLookupOutcome::Unresolved;
    };

    if candidates.len() == 1 {
      return PageLookupOutcome::Resolved(&self.index.pages[candidates[0]]);
    }

    let mut ranked: Vec<&'a ConfluencePageTarget> = candidates.iter().map(|&idx| &self.index.pages[idx]).collect();
    ranked.sort_by(|left, right| {
      let rank = |candidate: &ConfluencePageTarget| -> u8 {
        if candidate.parent_source_id.as_deref() == Some(self.context.source_id) {
          0
        } else if self.context.parent_source_id.is_some()
          && candidate.parent_source_id.as_deref() == self.context.parent_source_id
        {
          1
        } else {
          2
        }
      };
      rank(left)
        .cmp(&rank(right))
        .then_with(|| left.source_id.cmp(&right.source_id))
    });
    self.push_info_diag(
      "link",
      "Ambiguous Confluence page title link was disambiguated deterministically",
    );
    PageLookupOutcome::Resolved(ranked[0])
  }

  fn resolve_page_by_href(&self, href: &str) -> Option<&'a ConfluencePageTarget> {
    let clean = strip_fragment_and_query(href).trim().trim_start_matches("./");
    if clean.is_empty() {
      return None;
    }
    if let Some(&idx) = self.index.pages_by_source_lower.get(&clean.to_ascii_lowercase()) {
      return Some(&self.index.pages[idx]);
    }
    let decoded = percent_decode_safe(clean);
    let clean_decoded = decoded.trim_start_matches("./");
    self
      .index
      .pages_by_source_lower
      .get(&clean_decoded.to_ascii_lowercase())
      .map(|&idx| &self.index.pages[idx])
  }
}

enum PageLookupOutcome<'a> {
  Resolved(&'a ConfluencePageTarget),
  CrossSpace,
  Unresolved,
}

// ============================================================================
// Block & Macro Projection
// ============================================================================

fn emit_children<'dom>(
  container: &'dom ConfluenceElement,
  state: &mut ConverterState<'_, 'dom>,
  list_depth: usize,
  depth: usize,
) {
  emit_children_filtered(container, state, list_depth, depth, &|_| false);
}

fn emit_children_filtered<'dom>(
  container: &'dom ConfluenceElement,
  state: &mut ConverterState<'_, 'dom>,
  list_depth: usize,
  depth: usize,
  skip_child: &dyn Fn(&ConfluenceElement) -> bool,
) {
  if depth > MAX_CONFLUENCE_NESTING_DEPTH {
    let fallback = container.normalized_text();
    if !fallback.is_empty() {
      state
        .builder
        .push_paragraph(&[YjsTextSegment::plain(sanitize_untrusted_prop(&fallback))]);
    }
    return;
  }

  let has_inline_context = container_has_inline_siblings(container, skip_child);
  let mut pending_inline: Vec<YjsTextSegment> = Vec::new();

  for child in &container.children {
    match child {
      ConfluenceNode::Text(raw) => {
        let normalized = normalize_inline_text(raw);
        if !normalized.trim().is_empty() || (!pending_inline.is_empty() && normalized == " ") {
          pending_inline.push(YjsTextSegment::plain(normalized));
        }
      }
      ConfluenceNode::Element(el) => {
        if is_html_chrome_to_skip(el) || skip_child(el) {
          continue;
        }
        if is_inline_element(el, has_inline_context || !pending_inline.is_empty()) {
          collect_inline_element(el, &InlineStyle::default(), state, &mut pending_inline, depth + 1);
          continue;
        }
        flush_pending_inline(&mut pending_inline, state);
        emit_block(el, state, list_depth, depth + 1);
      }
    }
  }
  flush_pending_inline(&mut pending_inline, state);
}

fn container_has_inline_siblings(
  container: &ConfluenceElement,
  skip_child: &dyn Fn(&ConfluenceElement) -> bool,
) -> bool {
  for child in &container.children {
    match child {
      ConfluenceNode::Text(text) if !text.trim().is_empty() => return true,
      ConfluenceNode::Element(el) if !skip_child(el) && is_always_inline_element(el) => return true,
      _ => {}
    }
  }
  false
}

fn normalized_macro_name(el: &ConfluenceElement) -> String {
  el.attr_local("name").unwrap_or("").trim().to_ascii_lowercase()
}

fn is_mermaid_language(raw: &str) -> bool {
  sanitize_untrusted_prop(raw).trim().eq_ignore_ascii_case("mermaid")
}

fn is_html_container_tag(tag: &str) -> bool {
  matches!(
    tag,
    "div"
      | "section"
      | "article"
      | "main"
      | "body"
      | "html"
      | "figure"
      | "ac:layout"
      | "ac:layout-section"
      | "ac:layout-cell"
  )
}

/// Unwrap Confluence HTML's standard `<span class="confluence-embedded-file-wrapper"><img .../></span>`
/// (or `<a class="confluence-embedded-file"><img .../></a>`) image wrapper.
fn unwrap_embedded_image_wrapper(el: &ConfluenceElement) -> Option<&ConfluenceElement> {
  if matches!(el.tag.as_str(), "span" | "a")
    && (el.has_class("confluence-embedded-file-wrapper") || el.has_class("confluence-embedded-file"))
  {
    return el.find_first_descendant(&|c| matches!(c.tag.as_str(), "img" | "ac:image"));
  }
  None
}

fn is_always_inline_element(el: &ConfluenceElement) -> bool {
  if unwrap_embedded_image_wrapper(el).is_some() {
    return false;
  }
  if matches!(el.tag.as_str(), "ac:structured-macro" | "ac:macro") {
    let name = normalized_macro_name(el);
    return matches!(name.as_str(), "status" | "anchor");
  }
  if el.tag == "span" && (el.has_class("status-macro") || el.has_class("aui-lozenge")) {
    return true;
  }
  matches!(
    el.tag.as_str(),
    "span"
      | "strong"
      | "b"
      | "em"
      | "i"
      | "u"
      | "ins"
      | "del"
      | "s"
      | "strike"
      | "code"
      | "tt"
      | "kbd"
      | "mark"
      | "sub"
      | "sup"
      | "small"
      | "abbr"
      | "time"
      | "br"
  )
}

fn is_inline_element(el: &ConfluenceElement, in_inline_flow: bool) -> bool {
  if is_always_inline_element(el) {
    return true;
  }
  if in_inline_flow && matches!(el.tag.as_str(), "a" | "ac:link") && unwrap_embedded_image_wrapper(el).is_none() {
    return true;
  }
  false
}

fn is_html_chrome_to_skip(el: &ConfluenceElement) -> bool {
  if matches!(
    el.tag.as_str(),
    "script" | "style" | "noscript" | "head" | "meta" | "link"
  ) {
    return true;
  }
  if let Some(id) = el.attr("id")
    && matches!(
      id.to_ascii_lowercase().as_str(),
      "main-header" | "breadcrumb-section" | "comments-section" | "labels-section" | "footer" | "title-heading"
    )
  {
    return true;
  }
  if el.has_class("page-metadata") || el.has_class("label-list") || el.has_class("breadcrumbs") {
    return true;
  }
  if el.has_class("pageSection")
    && el
      .find_first_descendant(&|child| child.has_class("label-list") || child.has_class("comment"))
      .is_some()
  {
    return true;
  }
  false
}

fn flush_pending_inline(pending: &mut Vec<YjsTextSegment>, state: &mut ConverterState<'_, '_>) {
  if pending.is_empty() {
    return;
  }
  let segments = coalesce_segments(std::mem::take(pending));
  if segments_have_visible_content(&segments) {
    state.builder.push_paragraph(&segments);
  }
  state.drain_companion_blocks();
}

fn emit_block<'dom>(
  el: &'dom ConfluenceElement,
  state: &mut ConverterState<'_, 'dom>,
  list_depth: usize,
  depth: usize,
) {
  if depth > MAX_CONFLUENCE_NESTING_DEPTH || is_html_chrome_to_skip(el) {
    return;
  }

  // Hoist non-ordinary children inside `myoxus:callout` cleanly so they emit
  // in exact document order immediately after exiting the outermost callout.
  if state.callout_depth > 0 && is_non_ordinary_callout_block(el, state) {
    state.push_info_diag(
      "callout",
      "Non-ordinary Confluence block inside a callout or expand panel was hoisted after the container",
    );
    state.hoisted_after_callout.push(el);
    return;
  }

  // Defer root-clearing blocks while inside nested `<li>` items so
  // `YjsDocumentBuilder.list_parent_ids` is never wiped mid-list.
  if state.list_nesting_depth > 0 && is_non_ordinary_callout_block(el, state) {
    state.deferred_after_list.push(el);
    return;
  }

  if let Some(wrapped_img) = unwrap_embedded_image_wrapper(el) {
    emit_block(wrapped_img, state, list_depth, depth + 1);
    return;
  }

  match el.tag.as_str() {
    "ac:structured-macro" | "ac:macro" => emit_structured_macro(el, state, depth),
    "ac:task-list" => emit_ac_task_list(el, state, list_depth, depth),
    "ac:image" => emit_ac_image(el, state),
    "ac:link" => emit_standalone_ac_link(el, state, depth),
    "p" => emit_paragraph_element(el, state, depth),
    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
      let level = el.tag.trim_start_matches('h').parse::<u8>().unwrap_or(1);
      let mut segments = Vec::new();
      collect_inline_children(el, &InlineStyle::default(), state, &mut segments, depth + 1);
      let segments = coalesce_segments(segments);
      if segments_have_visible_content(&segments) {
        state.builder.push_heading(level, &segments);
      }
      state.drain_companion_blocks();
    }
    "blockquote" => emit_blockquote(el, state, depth),
    "ul" => {
      let is_task_list = el.has_class("inline-task-list");
      emit_html_list(el, state, false, is_task_list, list_depth, depth);
    }
    "ol" => emit_html_list(el, state, true, false, list_depth, depth),
    "pre" => emit_html_code_block(el, None, state),
    "hr" => state.builder.push_divider(),
    "table" => emit_table(el, state, depth),
    "img" => emit_html_image(el, state),
    "a" => emit_standalone_html_link(el, state, depth),
    "details" => emit_html_details_expand(el, state, depth),
    "iframe" | "object" | "embed" => {
      state.push_info_diag(
        "embed",
        "Unsafe or unsupported embedded Confluence frame was stripped during conversion",
      );
    }
    tag if is_html_container_tag(tag) => {
      if is_html_toc_div(el) {
        emit_html_toc(el, state);
      } else if let Some(kind) = detect_html_callout_kind(el) {
        emit_html_callout(el, kind, state, depth);
      } else if el.has_class("expand-container") {
        emit_html_expand_div(el, state, depth);
      } else if el.has_class("code") && el.has_class("panel") {
        emit_html_code_panel(el, state);
      } else {
        emit_children(el, state, list_depth, depth + 1);
      }
    }
    _ => {
      if is_always_inline_element(el) {
        let mut segments = Vec::new();
        collect_inline_element(el, &InlineStyle::default(), state, &mut segments, depth + 1);
        flush_pending_inline(&mut segments, state);
      } else {
        emit_children(el, state, list_depth, depth + 1);
      }
    }
  }
}

/// True when `el` would emit a block type NOT permitted as a child of
/// `myoxus:callout` (`table`, `image`, `attachment`, `bookmark`, `divider`,
/// `table-of-contents`, `mermaid`).
fn is_non_ordinary_callout_block(el: &ConfluenceElement, state: &ConverterState<'_, '_>) -> bool {
  if unwrap_embedded_image_wrapper(el).is_some() {
    return true;
  }
  match el.tag.as_str() {
    "table" | "img" | "hr" | "ac:image" => true,
    "ac:structured-macro" | "ac:macro" => {
      let name = normalized_macro_name(el);
      match name.as_str() {
        "toc" | "mermaid" | "view-file" | "viewpdf" | "viewdoc" | "viewxls" | "viewppt" | "multimedia" => true,
        "code" => macro_param(el, "language").is_some_and(|l| is_mermaid_language(&l)),
        _ => false,
      }
    }
    "pre" => is_mermaid_language(&html_code_language(el)),
    tag if is_html_container_tag(tag) => {
      is_html_toc_div(el)
        || (el.has_class("code")
          && el.has_class("panel")
          && find_html_code_panel_target(el).is_some_and(|code_el| is_mermaid_language(&html_code_language(code_el))))
    }
    "p" => sole_non_ordinary_paragraph_child(el, state).is_some(),
    "ac:link" => el.find_first_descendant(&|c| c.tag == "ri:attachment").is_some(),
    "a" => el.attr("href").is_some_and(|href| {
      is_safe_link_href(href)
        && (state.resolve_asset_by_href(href).is_some()
          || (is_safe_external_href(href) && !href.trim().to_ascii_lowercase().starts_with("mailto:")))
    }),
    _ => false,
  }
}

/// If `<p>` wraps ONLY one standalone media/attachment/bookmark/TOC element
/// (common in Confluence XHTML and HTML exports: `<p><ac:image>...</ac:image></p>`,
/// `<p><span class="confluence-embedded-file-wrapper"><img .../></span></p>`,
/// `<p><ac:link><ri:attachment .../></ac:link></p>`), return that sole child.
fn sole_non_ordinary_paragraph_child<'dom>(
  p: &'dom ConfluenceElement,
  state: &ConverterState<'_, '_>,
) -> Option<&'dom ConfluenceElement> {
  let mut sole: Option<&'dom ConfluenceElement> = None;
  for child in &p.children {
    match child {
      ConfluenceNode::Text(t) if t.trim().is_empty() => continue,
      ConfluenceNode::Text(_) => return None,
      ConfluenceNode::Element(el) => {
        if sole.is_some() {
          return None;
        }
        sole = Some(el);
      }
    }
  }
  let el = sole?;
  if is_non_ordinary_callout_block(el, state) {
    Some(el)
  } else {
    None
  }
}

fn emit_paragraph_element<'dom>(el: &'dom ConfluenceElement, state: &mut ConverterState<'_, 'dom>, depth: usize) {
  if let Some(sole) = sole_non_ordinary_paragraph_child(el, state) {
    emit_block(sole, state, 0, depth + 1);
    return;
  }
  // Split `<p>` cleanly around block children, embedded images, frames, or non-inline macros.
  if el.child_elements().any(|child| {
    matches!(
      child.tag.as_str(),
      "table"
        | "pre"
        | "ul"
        | "ol"
        | "blockquote"
        | "hr"
        | "div"
        | "details"
        | "iframe"
        | "object"
        | "embed"
        | "ac:task-list"
        | "ac:image"
        | "img"
    ) || unwrap_embedded_image_wrapper(child).is_some()
      || (matches!(child.tag.as_str(), "ac:structured-macro" | "ac:macro") && !is_always_inline_element(child))
  }) {
    emit_children(el, state, 0, depth + 1);
    return;
  }
  let mut segments = Vec::new();
  collect_inline_children(el, &InlineStyle::default(), state, &mut segments, depth + 1);
  flush_pending_inline(&mut segments, state);
}

fn emit_blockquote<'dom>(el: &'dom ConfluenceElement, state: &mut ConverterState<'_, 'dom>, depth: usize) {
  let has_nested_blocks = el.child_elements().any(|child| {
    matches!(
      child.tag.as_str(),
      "table"
        | "pre"
        | "ul"
        | "ol"
        | "ac:structured-macro"
        | "ac:macro"
        | "ac:task-list"
        | "ac:image"
        | "img"
        | "hr"
        | "details"
    ) || unwrap_embedded_image_wrapper(child).is_some()
  });
  if has_nested_blocks {
    emit_children(el, state, 0, depth + 1);
    return;
  }
  let mut emitted = false;
  for child in el.child_elements() {
    if child.tag == "p" {
      let mut segments = Vec::new();
      collect_inline_children(child, &InlineStyle::default(), state, &mut segments, depth + 1);
      let segments = coalesce_segments(segments);
      if segments_have_visible_content(&segments) {
        state.builder.push_quote(&segments);
        emitted = true;
      }
    }
  }
  if !emitted {
    let mut segments = Vec::new();
    collect_inline_children(el, &InlineStyle::default(), state, &mut segments, depth + 1);
    let segments = coalesce_segments(segments);
    if segments_have_visible_content(&segments) {
      state.builder.push_quote(&segments);
    }
  }
  state.drain_companion_blocks();
}

// ============================================================================
// Confluence Macros (`ac:structured-macro` + HTML Equivalents)
// ============================================================================

fn macro_param(macro_el: &ConfluenceElement, param_name: &str) -> Option<String> {
  macro_el
    .child_elements()
    .find(|child| {
      child.tag == "ac:parameter"
        && child
          .attr_local("name")
          .is_some_and(|n| n.trim().eq_ignore_ascii_case(param_name))
    })
    .map(ConfluenceElement::normalized_text)
    .filter(|v| !v.is_empty())
}

fn macro_body<'a>(macro_el: &'a ConfluenceElement, tag: &str) -> Option<&'a ConfluenceElement> {
  macro_el.child_elements().find(|child| child.tag == tag)
}

fn emit_structured_macro<'dom>(el: &'dom ConfluenceElement, state: &mut ConverterState<'_, 'dom>, depth: usize) {
  let name = normalized_macro_name(el);
  match name.as_str() {
    "code" => {
      let raw_lang = macro_param(el, "language").unwrap_or_default();
      let language = sanitize_untrusted_prop(&raw_lang);
      let raw_code = macro_body(el, "ac:plain-text-body")
        .or_else(|| macro_body(el, "ac:rich-text-body"))
        .map(ConfluenceElement::raw_text)
        .unwrap_or_default();
      if is_mermaid_language(&raw_lang) {
        let title = sanitize_untrusted_prop(&macro_param(el, "title").unwrap_or_default());
        state.builder.push_mermaid_under(&raw_code, &title, "", None);
      } else {
        state.builder.push_code_under(&language, &raw_code, None);
      }
    }
    "mermaid" => {
      let title = sanitize_untrusted_prop(&macro_param(el, "title").unwrap_or_default());
      let raw_source = macro_body(el, "ac:plain-text-body")
        .or_else(|| macro_body(el, "ac:rich-text-body"))
        .map(ConfluenceElement::raw_text)
        .unwrap_or_default();
      state.builder.push_mermaid_under(&raw_source, &title, "", None);
    }
    "info" | "note" | "tip" | "warning" | "panel" => {
      let title = sanitize_untrusted_prop(&macro_param(el, "title").unwrap_or_default());
      let callout_id = state.builder.push_callout_under(&name, &title, false, true, None);
      let outer = state.builder.enter_content_parent(callout_id);
      state.callout_depth += 1;
      if let Some(body) = macro_body(el, "ac:rich-text-body") {
        emit_children(body, state, 0, depth + 1);
      } else if let Some(plain) = macro_body(el, "ac:plain-text-body") {
        let text = plain.normalized_text();
        if !text.is_empty() {
          state
            .builder
            .push_paragraph(&[YjsTextSegment::plain(sanitize_untrusted_prop(&text))]);
        }
      }
      state.callout_depth = state.callout_depth.saturating_sub(1);
      state.builder.restore_content_parent(outer);
      state.drain_hoisted();
    }
    "expand" => {
      let title = sanitize_untrusted_prop(&macro_param(el, "title").unwrap_or_else(|| "Details".to_string()));
      let callout_id = state.builder.push_callout_under("info", &title, true, false, None);
      let outer = state.builder.enter_content_parent(callout_id);
      state.callout_depth += 1;
      if let Some(body) = macro_body(el, "ac:rich-text-body") {
        emit_children(body, state, 0, depth + 1);
      } else if let Some(plain) = macro_body(el, "ac:plain-text-body") {
        let text = plain.normalized_text();
        if !text.is_empty() {
          state
            .builder
            .push_paragraph(&[YjsTextSegment::plain(sanitize_untrusted_prop(&text))]);
        }
      }
      state.callout_depth = state.callout_depth.saturating_sub(1);
      state.builder.restore_content_parent(outer);
      state.drain_hoisted();
    }
    "toc" => {
      let mut min_level: Option<u8> = None;
      let mut max_level: Option<u8> = None;
      let mut has_unsupported_params = false;
      for param in el.child_elements().filter(|c| c.tag == "ac:parameter") {
        let pname = param.attr_local("name").unwrap_or("").trim().to_ascii_lowercase();
        let val = param.normalized_text();
        match pname.as_str() {
          "minlevel" => {
            if let Ok(parsed) = val.parse::<u8>() {
              min_level = Some(parsed);
            } else if !val.is_empty() {
              has_unsupported_params = true;
            }
          }
          "maxlevel" => {
            if let Ok(parsed) = val.parse::<u8>() {
              max_level = Some(parsed);
            } else if !val.is_empty() {
              has_unsupported_params = true;
            }
          }
          _ => {
            has_unsupported_params = true;
          }
        }
      }
      if has_unsupported_params {
        state.push_info_diag(
          "toc",
          "Confluence table-of-contents macro contained unsupported extra parameters that were omitted",
        );
      }
      state.builder.push_table_of_contents(min_level, max_level, None);
    }
    "status" => {
      if let Some(seg) = build_status_segment_from_macro(el) {
        state.builder.push_paragraph(&[seg]);
      }
    }
    "view-file" | "viewpdf" | "viewdoc" | "viewxls" | "viewppt" | "multimedia" => {
      let filename = el
        .find_first_descendant(&|c| c.tag == "ri:attachment")
        .and_then(|att| att.attr_local("filename"))
        .map(ToOwned::to_owned)
        .or_else(|| macro_param(el, "name"));
      if let Some(filename) = filename {
        emit_attachment_by_filename(&filename, None, state);
      } else {
        state.push_missing_asset_diag("attachment");
      }
    }
    "anchor" => {}
    _ => {
      state.push_info_diag(
        "macro",
        "Unsupported Confluence macro was normalized; readable inner body content was preserved when available",
      );
      if let Some(body) = macro_body(el, "ac:rich-text-body") {
        emit_children(body, state, 0, depth + 1);
      } else if let Some(plain) = macro_body(el, "ac:plain-text-body") {
        let text = plain.normalized_text();
        if !text.is_empty() {
          state
            .builder
            .push_paragraph(&[YjsTextSegment::plain(sanitize_untrusted_prop(&text))]);
        }
      }
    }
  }
}

fn build_status_segment_from_macro(el: &ConfluenceElement) -> Option<YjsTextSegment> {
  let title = sanitize_untrusted_prop(&macro_param(el, "title").unwrap_or_default());
  if title.trim().is_empty() {
    return None;
  }
  let colour = macro_param(el, "colour")
    .or_else(|| macro_param(el, "color"))
    .unwrap_or_default();
  let mut seg = YjsTextSegment::plain(format!("[{}]", title.trim()));
  seg.bold = true;
  seg.label_tone = Some(map_confluence_status_tone(&colour).to_string());
  Some(seg)
}

fn build_status_segment_from_html(el: &ConfluenceElement) -> Option<YjsTextSegment> {
  let title = sanitize_untrusted_prop(&el.normalized_text());
  if title.trim().is_empty() {
    return None;
  }
  let tone = if el.has_class("aui-lozenge-success") {
    "positive"
  } else if el.has_class("aui-lozenge-error") {
    "danger"
  } else if el.has_class("aui-lozenge-moved") || el.has_class("aui-lozenge-warning") {
    "warning"
  } else if el.has_class("aui-lozenge-current") {
    "info"
  } else if el.has_class("aui-lozenge-complete") {
    "accent"
  } else {
    "neutral"
  };
  let mut seg = YjsTextSegment::plain(format!("[{}]", title.trim()));
  seg.bold = true;
  seg.label_tone = Some(tone.to_string());
  Some(seg)
}

fn map_confluence_status_tone(colour: &str) -> &'static str {
  match colour.trim().to_ascii_lowercase().as_str() {
    "green" => "positive",
    "red" => "danger",
    "yellow" => "warning",
    "blue" => "info",
    "purple" => "accent",
    _ => "neutral",
  }
}

fn is_html_toc_div(el: &ConfluenceElement) -> bool {
  el.has_class("toc-macro") || el.has_class("client-side-toc-macro")
}

fn emit_html_toc(el: &ConfluenceElement, state: &mut ConverterState<'_, '_>) {
  let mut min_level: Option<u8> = None;
  let mut max_level: Option<u8> = None;
  let mut has_unsupported_params = false;

  if let Some(raw_min) = el.attr("data-min-level").map(str::trim).filter(|s| !s.is_empty()) {
    if let Ok(parsed) = raw_min.parse::<u8>() {
      min_level = Some(parsed);
    } else {
      has_unsupported_params = true;
    }
  }
  if let Some(raw_max) = el.attr("data-max-level").map(str::trim).filter(|s| !s.is_empty()) {
    if let Ok(parsed) = raw_max.parse::<u8>() {
      max_level = Some(parsed);
    } else {
      has_unsupported_params = true;
    }
  }
  if min_level.is_none()
    && max_level.is_none()
    && let Some(headers) = el.attr("data-headerelements")
  {
    let mut parsed_levels = Vec::new();
    for part in headers.split(',') {
      let clean = part.trim().to_ascii_lowercase();
      if let Some(num) = clean.strip_prefix('h').and_then(|s| s.parse::<u8>().ok())
        && (1..=6).contains(&num)
      {
        parsed_levels.push(num);
      }
    }
    if let (Some(&lo), Some(&hi)) = (parsed_levels.iter().min(), parsed_levels.iter().max()) {
      min_level = Some(lo);
      max_level = Some(hi);
    }
  }

  for (attr_name, _) in &el.attrs {
    if matches!(
      attr_name.as_str(),
      "data-exclude"
        | "data-include"
        | "data-numberedoutline"
        | "data-style"
        | "data-type"
        | "data-outline"
        | "data-separator"
        | "data-printable"
        | "data-absoluteurl"
    ) {
      has_unsupported_params = true;
    }
  }
  if has_unsupported_params {
    state.push_info_diag(
      "toc",
      "Confluence table-of-contents macro contained unsupported extra parameters that were omitted",
    );
  }
  state.builder.push_table_of_contents(min_level, max_level, None);
}

fn detect_html_callout_kind(el: &ConfluenceElement) -> Option<&'static str> {
  if el.has_class("confluence-information-macro-information") {
    Some("info")
  } else if el.has_class("confluence-information-macro-warning") {
    Some("warning")
  } else if el.has_class("confluence-information-macro-tip") {
    Some("tip")
  } else if el.has_class("confluence-information-macro-note") {
    Some("note")
  } else if el.has_class("confluence-information-macro") {
    Some("info")
  } else if el.has_class("panel") && !el.has_class("code") {
    Some("panel")
  } else {
    None
  }
}

fn emit_html_callout<'dom>(
  el: &'dom ConfluenceElement,
  kind: &str,
  state: &mut ConverterState<'_, 'dom>,
  depth: usize,
) {
  let title = el
    .child_elements()
    .find(|c| c.has_class("title") || c.has_class("panelHeader"))
    .map(ConfluenceElement::normalized_text)
    .unwrap_or_default();
  let safe_title = sanitize_untrusted_prop(&title);
  let callout_id = state.builder.push_callout_under(kind, &safe_title, false, true, None);
  let outer = state.builder.enter_content_parent(callout_id);
  state.callout_depth += 1;

  if let Some(body) = el
    .child_elements()
    .find(|c| c.has_class("confluence-information-macro-body") || c.has_class("panelContent"))
  {
    emit_children(body, state, 0, depth + 1);
  } else {
    emit_children_filtered(el, state, 0, depth + 1, &|child| {
      child.has_class("title") || child.has_class("panelHeader") || child.has_class("aui-icon")
    });
  }

  state.callout_depth = state.callout_depth.saturating_sub(1);
  state.builder.restore_content_parent(outer);
  state.drain_hoisted();
}

fn emit_html_expand_div<'dom>(el: &'dom ConfluenceElement, state: &mut ConverterState<'_, 'dom>, depth: usize) {
  let title = el
    .find_first_descendant(&|c| c.has_class("expand-control-text"))
    .map(ConfluenceElement::normalized_text)
    .filter(|t| !t.is_empty())
    .unwrap_or_else(|| "Details".to_string());
  let safe_title = sanitize_untrusted_prop(&title);
  let callout_id = state.builder.push_callout_under("info", &safe_title, true, false, None);
  let outer = state.builder.enter_content_parent(callout_id);
  state.callout_depth += 1;
  if let Some(content) = el.find_first_descendant(&|c| c.has_class("expand-content")) {
    emit_children(content, state, 0, depth + 1);
  } else {
    emit_children_filtered(el, state, 0, depth + 1, &|child| child.has_class("expand-control"));
  }
  state.callout_depth = state.callout_depth.saturating_sub(1);
  state.builder.restore_content_parent(outer);
  state.drain_hoisted();
}

fn emit_html_details_expand<'dom>(el: &'dom ConfluenceElement, state: &mut ConverterState<'_, 'dom>, depth: usize) {
  let title = el
    .child_elements()
    .find(|c| c.tag == "summary")
    .map(ConfluenceElement::normalized_text)
    .filter(|t| !t.is_empty())
    .unwrap_or_else(|| "Details".to_string());
  let safe_title = sanitize_untrusted_prop(&title);
  let callout_id = state.builder.push_callout_under("info", &safe_title, true, false, None);
  let outer = state.builder.enter_content_parent(callout_id);
  state.callout_depth += 1;
  emit_children_filtered(el, state, 0, depth + 1, &|child| child.tag == "summary");
  state.callout_depth = state.callout_depth.saturating_sub(1);
  state.builder.restore_content_parent(outer);
  state.drain_hoisted();
}

fn find_html_code_panel_target(el: &ConfluenceElement) -> Option<&ConfluenceElement> {
  el.find_first_descendant(&|c| c.tag == "pre")
    .or_else(|| el.find_first_descendant(&|c| c.tag == "code"))
}

fn emit_html_code_panel(el: &ConfluenceElement, state: &mut ConverterState<'_, '_>) {
  let title = el
    .find_first_descendant(&|c| c.has_class("codeHeader"))
    .map(ConfluenceElement::normalized_text);
  if let Some(pre_or_code) = find_html_code_panel_target(el) {
    emit_html_code_block(pre_or_code, title.as_deref(), state);
  }
}

fn emit_html_code_block(pre: &ConfluenceElement, title: Option<&str>, state: &mut ConverterState<'_, '_>) {
  let raw_lang = html_code_language(pre);
  let language = sanitize_untrusted_prop(&raw_lang);
  let raw_code = pre.raw_text();
  if is_mermaid_language(&raw_lang) {
    let safe_title = sanitize_untrusted_prop(title.unwrap_or(""));
    state.builder.push_mermaid_under(&raw_code, &safe_title, "", None);
  } else {
    state.builder.push_code_under(&language, &raw_code, None);
  }
}

fn html_code_language(pre: &ConfluenceElement) -> String {
  if let Some(params) = pre.attr("data-syntaxhighlighter-params") {
    for part in params.split(';') {
      if let Some((k, v)) = part.split_once(':')
        && k.trim().eq_ignore_ascii_case("brush")
      {
        let lang = v.trim();
        if !lang.is_empty() {
          return lang.to_string();
        }
      }
    }
  }
  for target in std::iter::once(pre).chain(pre.child_elements().filter(|c| c.tag == "code")) {
    if let Some(classes) = target.attr("class") {
      for token in classes.split_ascii_whitespace() {
        if let Some(lang) = token.strip_prefix("language-").or_else(|| token.strip_prefix("lang-"))
          && !lang.is_empty()
        {
          return lang.to_string();
        }
      }
    }
  }
  String::new()
}

// ============================================================================
// Lists & Task Lists
// ============================================================================

fn emit_ac_task_list<'dom>(
  el: &'dom ConfluenceElement,
  state: &mut ConverterState<'_, 'dom>,
  list_depth: usize,
  depth: usize,
) {
  if depth > MAX_CONFLUENCE_NESTING_DEPTH {
    return;
  }
  state.list_nesting_depth += 1;
  for child in el.child_elements() {
    match child.tag.as_str() {
      "ac:task" => {
        let checked = child
          .child_elements()
          .find(|c| c.tag == "ac:task-status")
          .is_some_and(|s| s.normalized_text().eq_ignore_ascii_case("complete"));
        let mut segments = Vec::new();
        let mut nested_lists: Vec<&ConfluenceElement> = Vec::new();
        let mut nested_blocks: Vec<&ConfluenceElement> = Vec::new();
        if let Some(body) = child.child_elements().find(|c| c.tag == "ac:task-body") {
          partition_list_item_children(
            body,
            state,
            &mut segments,
            &mut nested_lists,
            &mut nested_blocks,
            depth + 1,
          );
        }
        let segments = coalesce_segments(segments);
        state
          .builder
          .push_list_item(&segments, false, list_depth, Some(checked));
        emit_nested_lists(&nested_lists, state, list_depth + 1, depth + 1);
        for block in nested_blocks {
          defer_list_nested_block(block, state);
        }
      }
      "ac:task-list" => emit_ac_task_list(child, state, list_depth + 1, depth + 1),
      _ => {}
    }
  }
  state.list_nesting_depth = state.list_nesting_depth.saturating_sub(1);
  state.drain_deferred_list_blocks();
}

fn defer_list_nested_block<'dom>(block: &'dom ConfluenceElement, state: &mut ConverterState<'_, 'dom>) {
  if state.callout_depth > 0 && is_non_ordinary_callout_block(block, state) {
    state.push_info_diag(
      "callout",
      "Non-ordinary Confluence block inside a callout or expand panel was hoisted after the container",
    );
    state.hoisted_after_callout.push(block);
  } else {
    state.deferred_after_list.push(block);
  }
}

fn emit_html_list<'dom>(
  list_el: &'dom ConfluenceElement,
  state: &mut ConverterState<'_, 'dom>,
  ordered: bool,
  is_task_list: bool,
  list_depth: usize,
  depth: usize,
) {
  if depth > MAX_CONFLUENCE_NESTING_DEPTH {
    return;
  }
  state.list_nesting_depth += 1;
  for li in list_el.child_elements().filter(|c| c.tag == "li") {
    let checked = if is_task_list {
      Some(li.has_class("checked") || li.attr("data-inline-task-checked").is_some_and(|v| v == "true"))
    } else {
      li.child_elements()
        .find(|c| c.tag == "input" && c.attr("type").is_some_and(|t| t.eq_ignore_ascii_case("checkbox")))
        .map(|input| input.attr("checked").is_some())
    };

    let mut segments = Vec::new();
    let mut nested_lists: Vec<&ConfluenceElement> = Vec::new();
    let mut nested_blocks: Vec<&ConfluenceElement> = Vec::new();
    partition_list_item_children(
      li,
      state,
      &mut segments,
      &mut nested_lists,
      &mut nested_blocks,
      depth + 1,
    );

    let segments = coalesce_segments(segments);
    if segments_have_visible_content(&segments) || checked.is_some() || !nested_lists.is_empty() {
      state.builder.push_list_item(&segments, ordered, list_depth, checked);
    }

    emit_nested_lists(&nested_lists, state, list_depth + 1, depth + 1);
    for block in nested_blocks {
      defer_list_nested_block(block, state);
    }
  }
  state.list_nesting_depth = state.list_nesting_depth.saturating_sub(1);
  state.drain_deferred_list_blocks();
}

fn partition_list_item_children<'dom>(
  container: &'dom ConfluenceElement,
  state: &mut ConverterState<'_, 'dom>,
  segments: &mut Vec<YjsTextSegment>,
  nested_lists: &mut Vec<&'dom ConfluenceElement>,
  nested_blocks: &mut Vec<&'dom ConfluenceElement>,
  depth: usize,
) {
  for child in &container.children {
    match child {
      ConfluenceNode::Text(raw) => {
        let norm = normalize_inline_text(raw);
        if !norm.trim().is_empty() || (!segments.is_empty() && norm == " ") {
          segments.push(YjsTextSegment::plain(norm));
        }
      }
      ConfluenceNode::Element(el) => {
        if is_html_chrome_to_skip(el) {
          continue;
        }
        if unwrap_embedded_image_wrapper(el).is_some() {
          nested_blocks.push(el);
          continue;
        }
        match el.tag.as_str() {
          "ul" | "ol" | "ac:task-list" => nested_lists.push(el),
          "input" if el.attr("type").is_some_and(|t| t.eq_ignore_ascii_case("checkbox")) => {}
          "p" => {
            if let Some(sole) = sole_non_ordinary_paragraph_child(el, state) {
              nested_blocks.push(sole);
            } else {
              if !segments.is_empty() {
                segments.push(YjsTextSegment::plain(" "));
              }
              collect_inline_children(el, &InlineStyle::default(), state, segments, depth + 1);
            }
          }
          "table"
          | "pre"
          | "ac:structured-macro"
          | "ac:macro"
          | "ac:image"
          | "img"
          | "blockquote"
          | "details"
          | "hr"
          | "iframe"
          | "object"
          | "embed" => {
            if is_always_inline_element(el) {
              collect_inline_element(el, &InlineStyle::default(), state, segments, depth + 1);
            } else {
              nested_blocks.push(el);
            }
          }
          tag
            if is_html_container_tag(tag)
              && (is_html_toc_div(el)
                || detect_html_callout_kind(el).is_some()
                || el.has_class("expand-container")
                || (el.has_class("code") && el.has_class("panel"))) =>
          {
            nested_blocks.push(el);
          }
          _ => collect_inline_element(el, &InlineStyle::default(), state, segments, depth + 1),
        }
      }
    }
  }
}

fn emit_nested_lists<'dom>(
  nested_lists: &[&'dom ConfluenceElement],
  state: &mut ConverterState<'_, 'dom>,
  list_depth: usize,
  depth: usize,
) {
  for nested in nested_lists {
    match nested.tag.as_str() {
      "ul" => emit_html_list(
        nested,
        state,
        false,
        nested.has_class("inline-task-list"),
        list_depth,
        depth,
      ),
      "ol" => emit_html_list(nested, state, true, false, list_depth, depth),
      "ac:task-list" => emit_ac_task_list(nested, state, list_depth, depth),
      _ => {}
    }
  }
}

// ============================================================================
// Tables (`colspan`/`rowspan` Deterministic Flattening + Bounds Enforcement)
// ============================================================================

fn emit_table<'dom>(table: &'dom ConfluenceElement, state: &mut ConverterState<'_, 'dom>, depth: usize) {
  let mut thead_rows: Vec<(bool, &'dom ConfluenceElement)> = Vec::new();
  let mut body_rows: Vec<(bool, &'dom ConfluenceElement)> = Vec::new();
  let mut tfoot_rows: Vec<(bool, &'dom ConfluenceElement)> = Vec::new();

  for child in table.child_elements() {
    match child.tag.as_str() {
      "thead" => {
        for tr in child.child_elements().filter(|c| c.tag == "tr") {
          thead_rows.push((true, tr));
        }
      }
      "tbody" => {
        for tr in child.child_elements().filter(|c| c.tag == "tr") {
          body_rows.push((false, tr));
        }
      }
      "tfoot" => {
        for tr in child.child_elements().filter(|c| c.tag == "tr") {
          tfoot_rows.push((false, tr));
        }
      }
      "tr" => body_rows.push((false, child)),
      _ => {}
    }
  }

  let mut raw_rows = thead_rows;
  raw_rows.extend(body_rows);
  raw_rows.extend(tfoot_rows);

  if raw_rows.is_empty() {
    return;
  }

  let truncated_rows = raw_rows.len() > MAX_YJS_TABLE_ROWS;
  let effective_rows = raw_rows.len().min(MAX_YJS_TABLE_ROWS);
  let mut occupied: Vec<Vec<bool>> = vec![Vec::new(); effective_rows];
  let mut grid: Vec<Vec<Vec<YjsTextSegment>>> = Vec::with_capacity(effective_rows);
  let mut max_cols = 0_usize;
  let mut raw_spans: Vec<yjs::TableCellSpan> = Vec::new();
  let mut truncated = truncated_rows;
  let mut header_rows = 0_usize;
  let mut still_leading_header = true;

  for (row_idx, (in_thead, tr)) in raw_rows.into_iter().take(effective_rows).enumerate() {
    let cells: Vec<&ConfluenceElement> = tr
      .child_elements()
      .filter(|c| matches!(c.tag.as_str(), "td" | "th"))
      .collect();
    let row_is_header = in_thead || (!cells.is_empty() && cells.iter().all(|c| c.tag == "th"));
    if still_leading_header && row_is_header {
      header_rows += 1;
    } else {
      still_leading_header = false;
    }

    let mut row_vec: Vec<Vec<YjsTextSegment>> = Vec::new();
    let mut col_idx = 0_usize;

    for cell in cells {
      while col_idx < MAX_YJS_TABLE_COLS && occupied[row_idx].get(col_idx).copied().unwrap_or(false) {
        row_vec.push(Vec::new());
        col_idx += 1;
      }
      if col_idx >= MAX_YJS_TABLE_COLS {
        truncated = true;
        break;
      }

      let raw_colspan = cell
        .attr("colspan")
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(1)
        .max(1);
      let raw_rowspan = cell
        .attr("rowspan")
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(1)
        .max(1);
      // Strictly clamp `rowspan` to actual remaining rows so a 1-row table with
      // `rowspan="1000"` cannot amplify CPU or memory.
      let colspan = raw_colspan.min(MAX_YJS_TABLE_COLS - col_idx);
      let rowspan = raw_rowspan.min(effective_rows - row_idx);
      if raw_colspan > colspan || raw_rowspan > rowspan {
        truncated = true;
      }
      if colspan > 1 || rowspan > 1 {
        raw_spans.push(yjs::TableCellSpan {
          row: row_idx,
          column: col_idx,
          colspan,
          rowspan,
        });
      }

      let mut segments = Vec::new();
      collect_inline_children(cell, &InlineStyle::default(), state, &mut segments, depth + 1);
      let segments = coalesce_segments(segments);
      row_vec.push(segments);

      for r_off in 0..rowspan {
        let target_row = &mut occupied[row_idx + r_off];
        let needed_len = col_idx + colspan;
        if target_row.len() < needed_len {
          target_row.resize(needed_len, false);
        }
        for c_off in 0..colspan {
          if r_off == 0 && c_off == 0 {
            continue;
          }
          target_row[col_idx + c_off] = true;
        }
      }
      for _ in 1..colspan {
        row_vec.push(Vec::new());
      }
      col_idx += colspan;
    }

    while col_idx < MAX_YJS_TABLE_COLS && occupied[row_idx].get(col_idx).copied().unwrap_or(false) {
      row_vec.push(Vec::new());
      col_idx += 1;
    }

    max_cols = max_cols.max(row_vec.len()).min(MAX_YJS_TABLE_COLS);
    grid.push(row_vec);
  }

  if grid.is_empty() || max_cols == 0 {
    return;
  }

  let max_rows_for_cells = MAX_YJS_TABLE_CELLS / max_cols.max(1);
  if grid.len() > max_rows_for_cells {
    grid.truncate(max_rows_for_cells);
    truncated = true;
  }

  for row in &mut grid {
    row.truncate(max_cols);
    while row.len() < max_cols {
      row.push(Vec::new());
    }
  }

  if truncated {
    state.push_info_diag(
      "table",
      "Confluence table exceeded canonical Virgultum dimensions and was truncated deterministically",
    );
  }

  let effective_header_rows = (header_rows > 0).then_some(header_rows.min(grid.len()));
  if let Some(table_id) = state.builder.push_table_under(&grid, &[], None, effective_header_rows) {
    let header_bound = effective_header_rows.unwrap_or(0);
    let bounded_spans: Vec<yjs::TableCellSpan> = raw_spans
      .into_iter()
      .filter_map(|mut s| {
        if s.row >= grid.len() || s.column >= max_cols {
          return None;
        }
        s.colspan = s.colspan.min(max_cols - s.column);
        s.rowspan = s.rowspan.min(grid.len() - s.row);
        if header_bound > 0 && s.row < header_bound && s.row + s.rowspan > header_bound {
          s.rowspan = header_bound - s.row;
        }
        (s.colspan > 1 || s.rowspan > 1).then_some(s)
      })
      .collect();
    state.builder.set_table_cell_spans(&table_id, &bounded_spans);
  }
  state.drain_companion_blocks();
}

// ============================================================================
// Images, Attachments, Bookmarks, and Internal Links
// ============================================================================

fn emit_ac_image(el: &ConfluenceElement, state: &mut ConverterState<'_, '_>) {
  let caption = sanitize_untrusted_prop(el.attr_local("alt").or_else(|| el.attr_local("title")).unwrap_or(""));

  if let Some(att) = el.find_first_descendant(&|c| c.tag == "ri:attachment")
    && let Some(filename) = att.attr_local("filename")
  {
    if let Some(asset) = state.resolve_asset_by_filename(filename) {
      state.referenced_asset_keys.insert(asset.source_key.clone());
      state.builder.push_image(&asset.target_blob_key, &caption);
    } else {
      state.push_missing_asset_diag("image");
      let fallback = if caption.trim().is_empty() {
        "Missing image".to_string()
      } else {
        format!("Missing image: {}", caption.trim())
      };
      state.builder.push_paragraph(&[YjsTextSegment::plain(fallback)]);
    }
    return;
  }

  if let Some(url_el) = el.find_first_descendant(&|c| c.tag == "ri:url")
    && let Some(url) = url_el.attr_local("value")
  {
    emit_external_image_url(url, &caption, state);
    return;
  }

  state.push_missing_asset_diag("image");
}

fn emit_html_image(el: &ConfluenceElement, state: &mut ConverterState<'_, '_>) {
  let caption = sanitize_untrusted_prop(el.attr("alt").or_else(|| el.attr("title")).unwrap_or(""));
  let Some(src) = el.attr("src").map(str::trim).filter(|s| !s.is_empty()) else {
    state.push_missing_asset_diag("image");
    return;
  };

  if !is_safe_link_href(src) || is_reserved_snapshot_uri(src) {
    state.push_info_diag(
      "image",
      "Disallowed image URL scheme was stripped from Confluence content",
    );
    return;
  }

  if is_safe_external_href(src) {
    emit_external_image_url(src, &caption, state);
    return;
  }

  if let Some(asset) = state.resolve_asset_by_href(src) {
    state.referenced_asset_keys.insert(asset.source_key.clone());
    state.builder.push_image(&asset.target_blob_key, &caption);
  } else {
    state.push_missing_asset_diag("image");
    let fallback = if caption.trim().is_empty() {
      "Missing image".to_string()
    } else {
      format!("Missing image: {}", caption.trim())
    };
    state.builder.push_paragraph(&[YjsTextSegment::plain(fallback)]);
  }
}

fn emit_external_image_url(url: &str, caption: &str, state: &mut ConverterState<'_, '_>) {
  let trimmed = url.trim();
  let lower = trimmed.to_ascii_lowercase();
  if (lower.starts_with("http://") || lower.starts_with("https://"))
    && is_safe_external_href(trimmed)
    && !is_reserved_snapshot_uri(trimmed)
  {
    state.builder.push_image(trimmed, caption);
  } else {
    state.push_info_diag(
      "image",
      "Disallowed image URL scheme was stripped from Confluence content",
    );
  }
}

fn emit_attachment_by_filename(filename: &str, explicit_label: Option<&str>, state: &mut ConverterState<'_, '_>) {
  if let Some(asset) = state.resolve_asset_by_filename(filename) {
    state.referenced_asset_keys.insert(asset.source_key.clone());
    let raw_name = explicit_label
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .unwrap_or_else(|| filename.rsplit('/').next().unwrap_or(filename).trim());
    let safe_name = sanitize_untrusted_prop(raw_name);
    let final_name = if safe_name.is_empty() {
      "attachment".to_string()
    } else {
      safe_name
    };
    let mime = mime_guess::from_path(filename).first_or_octet_stream().to_string();
    state.builder.push_file(
      &asset.target_blob_key,
      &final_name,
      &mime,
      i64::try_from(asset.size_bytes).unwrap_or(i64::MAX),
    );
  } else {
    state.push_missing_asset_diag("attachment");
    let label = explicit_label.map(sanitize_untrusted_prop).unwrap_or_default();
    let text = if label.trim().is_empty() {
      "Missing attachment".to_string()
    } else {
      format!("Missing attachment: {}", label.trim())
    };
    state.builder.push_paragraph(&[YjsTextSegment::plain(text)]);
  }
}

fn emit_standalone_ac_link<'dom>(el: &'dom ConfluenceElement, state: &mut ConverterState<'_, 'dom>, depth: usize) {
  if let Some(att) = el.find_first_descendant(&|c| c.tag == "ri:attachment")
    && let Some(filename) = att.attr_local("filename")
  {
    let label = extract_ac_link_label(el);
    emit_attachment_by_filename(filename, label.as_deref(), state);
    return;
  }
  let mut segments = Vec::new();
  collect_inline_ac_link(el, &InlineStyle::default(), state, &mut segments, depth + 1);
  flush_pending_inline(&mut segments, state);
}

fn emit_standalone_html_link<'dom>(el: &'dom ConfluenceElement, state: &mut ConverterState<'_, 'dom>, depth: usize) {
  let Some(href) = el.attr("href").map(str::trim).filter(|s| !s.is_empty()) else {
    let mut segments = Vec::new();
    collect_inline_children(el, &InlineStyle::default(), state, &mut segments, depth + 1);
    flush_pending_inline(&mut segments, state);
    return;
  };

  if !is_safe_link_href(href) || is_reserved_snapshot_uri(href) {
    state.push_info_diag("link", "Disallowed URL scheme was stripped from Confluence link");
    let label = sanitize_untrusted_prop(&el.normalized_text());
    if !label.is_empty() {
      state.builder.push_paragraph(&[YjsTextSegment::plain(label)]);
    }
    return;
  }

  if let Some(asset) = state.resolve_asset_by_href(href) {
    let label = el.normalized_text();
    let filename = asset
      .alias_keys
      .first()
      .map(String::as_str)
      .unwrap_or(&asset.source_key);
    let safe_name = sanitize_untrusted_prop(if label.is_empty() {
      filename.rsplit('/').next().unwrap_or("attachment")
    } else {
      label.as_str()
    });
    let final_name = if safe_name.is_empty() {
      "attachment".to_string()
    } else {
      safe_name
    };
    state.referenced_asset_keys.insert(asset.source_key.clone());
    let mime = mime_guess::from_path(filename).first_or_octet_stream().to_string();
    state.builder.push_file(
      &asset.target_blob_key,
      &final_name,
      &mime,
      i64::try_from(asset.size_bytes).unwrap_or(i64::MAX),
    );
    return;
  }

  if is_safe_external_href(href) && !href.to_ascii_lowercase().starts_with("mailto:") {
    let title = sanitize_untrusted_prop(&el.normalized_text());
    let final_title = if title.is_empty() { href.to_string() } else { title };
    state.builder.push_bookmark(href, &final_title);
    return;
  }

  let mut segments = Vec::new();
  collect_inline_html_link(el, &InlineStyle::default(), state, &mut segments, depth + 1);
  flush_pending_inline(&mut segments, state);
}

// ============================================================================
// Inline Flow Collection
// ============================================================================

fn collect_inline_children<'dom>(
  container: &'dom ConfluenceElement,
  style: &InlineStyle,
  state: &mut ConverterState<'_, 'dom>,
  out: &mut Vec<YjsTextSegment>,
  depth: usize,
) {
  if depth > MAX_CONFLUENCE_NESTING_DEPTH {
    let fallback = container.normalized_text();
    if !fallback.is_empty() {
      out.push(styled_segment(fallback, style));
    }
    return;
  }
  for child in &container.children {
    match child {
      ConfluenceNode::Text(raw) => {
        let text = if style.code {
          raw.clone()
        } else {
          normalize_inline_text(raw)
        };
        if !text.is_empty() {
          out.push(styled_segment(text, style));
        }
      }
      ConfluenceNode::Element(el) => {
        if !is_html_chrome_to_skip(el) {
          collect_inline_element(el, style, state, out, depth + 1);
        }
      }
    }
  }
}

fn collect_inline_element<'dom>(
  el: &'dom ConfluenceElement,
  style: &InlineStyle,
  state: &mut ConverterState<'_, 'dom>,
  out: &mut Vec<YjsTextSegment>,
  depth: usize,
) {
  if depth > MAX_CONFLUENCE_NESTING_DEPTH {
    return;
  }
  if let Some(wrapped_img) = unwrap_embedded_image_wrapper(el) {
    collect_inline_image(wrapped_img, style, state, out);
    return;
  }
  match el.tag.as_str() {
    "br" => out.push(styled_segment("\n".to_string(), style)),
    "strong" | "b" => {
      let mut next = style.clone();
      next.bold = true;
      collect_inline_children(el, &next, state, out, depth + 1);
    }
    "em" | "i" => {
      let mut next = style.clone();
      next.italic = true;
      collect_inline_children(el, &next, state, out, depth + 1);
    }
    "del" | "s" | "strike" => {
      let mut next = style.clone();
      next.strike = true;
      collect_inline_children(el, &next, state, out, depth + 1);
    }
    "u" | "ins" => {
      let mut next = style.clone();
      next.underline = true;
      collect_inline_children(el, &next, state, out, depth + 1);
    }
    "code" | "tt" | "kbd" => {
      let mut next = style.clone();
      next.code = true;
      collect_inline_children(el, &next, state, out, depth + 1);
    }
    "a" => collect_inline_html_link(el, style, state, out, depth + 1),
    "ac:link" => collect_inline_ac_link(el, style, state, out, depth + 1),
    "img" | "ac:image" => collect_inline_image(el, style, state, out),
    "iframe" | "object" | "embed" => {
      state.push_info_diag(
        "embed",
        "Unsafe or unsupported embedded Confluence frame was stripped during conversion",
      );
    }
    "ac:task-id" | "ac:task-status" => {}
    "ac:task" => {
      if !out.is_empty() && !out.last().is_some_and(|s| s.text.ends_with('\n')) {
        out.push(YjsTextSegment::plain("\n"));
      }
      let checked = el
        .child_elements()
        .find(|c| c.tag == "ac:task-status")
        .is_some_and(|s| s.normalized_text().eq_ignore_ascii_case("complete"));
      out.push(styled_segment(if checked { "[x] " } else { "[ ] " }.to_string(), style));
      if let Some(body) = el.child_elements().find(|c| c.tag == "ac:task-body") {
        collect_inline_children(body, style, state, out, depth + 1);
      }
    }
    "li" => {
      if !out.is_empty() && !out.last().is_some_and(|s| s.text.ends_with('\n')) {
        out.push(YjsTextSegment::plain("\n"));
      }
      collect_inline_children(el, style, state, out, depth + 1);
    }
    "ac:structured-macro" | "ac:macro" => {
      let name = normalized_macro_name(el);
      if name == "status" {
        if let Some(seg) = build_status_segment_from_macro(el) {
          out.push(seg);
        }
      } else if name == "code" {
        let raw_code = macro_body(el, "ac:plain-text-body")
          .or_else(|| macro_body(el, "ac:rich-text-body"))
          .map(ConfluenceElement::raw_text)
          .unwrap_or_default();
        if !raw_code.is_empty() {
          let mut next = style.clone();
          next.code = true;
          out.push(styled_segment(raw_code, &next));
        }
      } else if name != "anchor" {
        state.push_info_diag(
          "macro",
          "Unsupported inline Confluence macro was normalized; readable text was preserved when available",
        );
        if let Some(body) = macro_body(el, "ac:rich-text-body").or_else(|| macro_body(el, "ac:plain-text-body")) {
          collect_inline_children(body, style, state, out, depth + 1);
        }
      }
    }
    "span" if el.has_class("status-macro") || el.has_class("aui-lozenge") => {
      if let Some(seg) = build_status_segment_from_html(el) {
        out.push(seg);
      }
    }
    "p" | "div" => {
      if !out.is_empty()
        && !out
          .last()
          .is_some_and(|s| s.text.ends_with('\n') || s.text.ends_with(' '))
      {
        out.push(YjsTextSegment::plain(" "));
      }
      collect_inline_children(el, style, state, out, depth + 1);
    }
    _ => collect_inline_children(el, style, state, out, depth + 1),
  }
}

fn collect_inline_image(
  el: &ConfluenceElement,
  style: &InlineStyle,
  state: &mut ConverterState<'_, '_>,
  out: &mut Vec<YjsTextSegment>,
) {
  let caption = sanitize_untrusted_prop(el.attr_local("alt").or_else(|| el.attr_local("title")).unwrap_or(""));

  if el.tag == "ac:image" {
    if let Some(att) = el.find_first_descendant(&|c| c.tag == "ri:attachment")
      && let Some(filename) = att.attr_local("filename")
    {
      if let Some(asset) = state.resolve_asset_by_filename(filename) {
        state.referenced_asset_keys.insert(asset.source_key.clone());
        state.queue_companion_block(PendingCompanionBlock::Image {
          target_blob_key: asset.target_blob_key.clone(),
          caption: caption.clone(),
        });
        let label = if caption.trim().is_empty() {
          sanitize_untrusted_prop(filename)
        } else {
          caption
        };
        if !label.is_empty() {
          out.push(styled_segment(format!("[{label}]"), style));
        }
      } else {
        state.push_missing_asset_diag("image");
        if !caption.trim().is_empty() {
          out.push(styled_segment(format!("[Missing image: {}]", caption.trim()), style));
        }
      }
      return;
    }
    if let Some(url_el) = el.find_first_descendant(&|c| c.tag == "ri:url")
      && let Some(url) = url_el.attr_local("value")
    {
      let trimmed = url.trim();
      let lower = trimmed.to_ascii_lowercase();
      if !((lower.starts_with("http://") || lower.starts_with("https://"))
        && is_safe_external_href(trimmed)
        && !is_reserved_snapshot_uri(trimmed))
      {
        state.push_info_diag(
          "image",
          "Disallowed image URL scheme was stripped from Confluence content",
        );
      } else if !caption.trim().is_empty() {
        out.push(styled_segment(format!("[{}]", caption.trim()), style));
      }
      return;
    }
    state.push_missing_asset_diag("image");
    return;
  }

  // HTML `<img src="..."/>` inside inline-only container (table cell, heading, etc.).
  let Some(src) = el.attr("src").map(str::trim).filter(|s| !s.is_empty()) else {
    state.push_missing_asset_diag("image");
    return;
  };
  if !is_safe_link_href(src) || is_reserved_snapshot_uri(src) {
    state.push_info_diag(
      "image",
      "Disallowed image URL scheme was stripped from Confluence content",
    );
    return;
  }
  if is_safe_external_href(src) {
    let lower = src.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
      state.push_info_diag(
        "image",
        "Disallowed image URL scheme was stripped from Confluence content",
      );
    } else if !caption.trim().is_empty() {
      out.push(styled_segment(format!("[{}]", caption.trim()), style));
    }
    return;
  }
  if let Some(asset) = state.resolve_asset_by_href(src) {
    state.referenced_asset_keys.insert(asset.source_key.clone());
    state.queue_companion_block(PendingCompanionBlock::Image {
      target_blob_key: asset.target_blob_key.clone(),
      caption: caption.clone(),
    });
    if !caption.trim().is_empty() {
      out.push(styled_segment(format!("[{}]", caption.trim()), style));
    }
  } else {
    state.push_missing_asset_diag("image");
    if !caption.trim().is_empty() {
      out.push(styled_segment(format!("[Missing image: {}]", caption.trim()), style));
    }
  }
}

fn build_linked_page_segment(
  target_doc_id: String,
  label: String,
  anchor: Option<&str>,
  style: &InlineStyle,
) -> YjsTextSegment {
  let safe_anchor = anchor.map(sanitize_untrusted_prop).filter(|s| !s.is_empty());
  let params = safe_anchor.map(|a| serde_json::json!({ "anchor": a }));
  // Virgultum's `ReferenceNode` requires the exact single-space atomic embed
  // placeholder `" "` and must never inherit `code` or `link`.
  let mut seg = YjsTextSegment::plain(" ");
  seg.bold = style.bold;
  seg.italic = style.italic;
  seg.strike = style.strike;
  seg.underline = style.underline;
  seg.reference = Some(MarkdownDocumentReference {
    page_id: target_doc_id,
    title: (!label.is_empty()).then_some(label),
    description: None,
    params,
  });
  seg
}

fn collect_inline_ac_link<'dom>(
  el: &'dom ConfluenceElement,
  style: &InlineStyle,
  state: &mut ConverterState<'_, 'dom>,
  out: &mut Vec<YjsTextSegment>,
  depth: usize,
) {
  let explicit_label = extract_ac_link_label(el);

  if let Some(page_ref) = el.find_first_descendant(&|c| c.tag == "ri:page") {
    let target_title = page_ref.attr_local("content-title").unwrap_or("").trim();
    let space_key = page_ref.attr_local("space-key");
    let display_label = sanitize_untrusted_prop(
      explicit_label
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or(target_title),
    );
    let anchor = el.attr_local("anchor").map(str::trim).filter(|a| !a.is_empty());

    match state.resolve_page_by_title(target_title, space_key) {
      PageLookupOutcome::Resolved(target) => {
        state.rewritten_internal_links += 1;
        let label = if display_label.is_empty() {
          sanitize_untrusted_prop(&target.title)
        } else {
          display_label
        };
        out.push(build_linked_page_segment(
          target.target_doc_id.clone(),
          label,
          anchor,
          style,
        ));
      }
      PageLookupOutcome::CrossSpace | PageLookupOutcome::Unresolved => {
        if !display_label.is_empty() {
          out.push(styled_segment(display_label, style));
        }
      }
    }
    return;
  }

  if let Some(att_ref) = el.find_first_descendant(&|c| c.tag == "ri:attachment")
    && let Some(filename) = att_ref.attr_local("filename")
  {
    let label = sanitize_untrusted_prop(explicit_label.as_deref().unwrap_or(filename));
    if let Some(asset) = state.resolve_asset_by_filename(filename) {
      state.referenced_asset_keys.insert(asset.source_key.clone());
      let final_name = if label.is_empty() {
        "attachment".to_string()
      } else {
        label.clone()
      };
      let mime = mime_guess::from_path(filename).first_or_octet_stream().to_string();
      state.queue_companion_block(PendingCompanionBlock::Attachment {
        target_blob_key: asset.target_blob_key.clone(),
        name: final_name.clone(),
        mime,
        size_bytes: i64::try_from(asset.size_bytes).unwrap_or(i64::MAX),
      });
      let mut next = style.clone();
      next.link = None;
      out.push(styled_segment(final_name, &next));
    } else {
      state.push_missing_asset_diag("attachment");
      if !label.is_empty() {
        out.push(styled_segment(label, style));
      }
    }
    return;
  }

  // Same-page anchor `<ac:link ac:anchor="section">` preserves `#section` link.
  let mut anchor_style = style.clone();
  if let Some(raw_anchor) = el.attr_local("anchor").map(str::trim).filter(|a| !a.is_empty()) {
    let safe_anchor = sanitize_untrusted_prop(raw_anchor);
    if !safe_anchor.is_empty() {
      let hash = format!("#{safe_anchor}");
      if is_safe_link_href(&hash) {
        anchor_style.link = Some(hash);
      }
    }
  }
  if let Some(body) = el.find_first_descendant(&|c| c.tag == "ac:link-body") {
    collect_inline_children(body, &anchor_style, state, out, depth + 1);
  } else if let Some(label) = explicit_label
    && !label.is_empty()
  {
    out.push(styled_segment(sanitize_untrusted_prop(&label), &anchor_style));
  }
}

fn collect_inline_html_link<'dom>(
  el: &'dom ConfluenceElement,
  style: &InlineStyle,
  state: &mut ConverterState<'_, 'dom>,
  out: &mut Vec<YjsTextSegment>,
  depth: usize,
) {
  let Some(href) = el.attr("href").map(str::trim).filter(|s| !s.is_empty()) else {
    collect_inline_children(el, style, state, out, depth + 1);
    return;
  };

  if !is_safe_link_href(href) || is_reserved_snapshot_uri(href) {
    state.push_info_diag("link", "Disallowed URL scheme was stripped from Confluence link");
    let mut stripped_style = style.clone();
    stripped_style.link = None;
    collect_inline_children(el, &stripped_style, state, out, depth + 1);
    return;
  }

  if href.starts_with('#') {
    let mut next = style.clone();
    next.link = Some(href.to_string());
    collect_inline_children(el, &next, state, out, depth + 1);
    return;
  }

  if is_safe_external_href(href) {
    let mut next = style.clone();
    next.link = Some(href.to_string());
    collect_inline_children(el, &next, state, out, depth + 1);
    return;
  }

  if let Some(target) = state.resolve_page_by_href(href) {
    state.rewritten_internal_links += 1;
    let label = sanitize_untrusted_prop(&el.normalized_text());
    let final_label = if label.is_empty() {
      sanitize_untrusted_prop(&target.title)
    } else {
      label
    };
    let anchor = href
      .split_once('#')
      .map(|(_, frag)| frag.trim())
      .filter(|frag| !frag.is_empty());
    out.push(build_linked_page_segment(
      target.target_doc_id.clone(),
      final_label,
      anchor,
      style,
    ));
    return;
  }

  if let Some(asset) = state.resolve_asset_by_href(href) {
    state.referenced_asset_keys.insert(asset.source_key.clone());
    let label = sanitize_untrusted_prop(&el.normalized_text());
    let filename = asset
      .alias_keys
      .first()
      .map(String::as_str)
      .unwrap_or(&asset.source_key);
    let final_name = if label.is_empty() {
      let leaf = sanitize_untrusted_prop(filename.rsplit('/').next().unwrap_or("attachment"));
      if leaf.is_empty() {
        "attachment".to_string()
      } else {
        leaf
      }
    } else {
      label
    };
    let mime = mime_guess::from_path(filename).first_or_octet_stream().to_string();
    state.queue_companion_block(PendingCompanionBlock::Attachment {
      target_blob_key: asset.target_blob_key.clone(),
      name: final_name,
      mime,
      size_bytes: i64::try_from(asset.size_bytes).unwrap_or(i64::MAX),
    });
    let mut next = style.clone();
    next.link = None;
    collect_inline_children(el, &next, state, out, depth + 1);
    return;
  }

  // Classify unresolved relative links accurately: Confluence attachment paths
  // report `AssetMissing`; HTML pages & `/display/`/`/pages/` paths report
  // unresolved internal link.
  let clean_path = strip_fragment_and_query(href).to_ascii_lowercase();
  if clean_path.starts_with("attachments/")
    || clean_path.starts_with("./attachments/")
    || clean_path.starts_with("/download/attachments/")
  {
    state.push_missing_asset_diag("attachment");
  } else {
    state.push_info_diag(
      "link",
      "Unresolved internal Confluence page link was preserved as plain text",
    );
  }
  let mut stripped_style = style.clone();
  stripped_style.link = None;
  collect_inline_children(el, &stripped_style, state, out, depth + 1);
}

fn extract_ac_link_label(el: &ConfluenceElement) -> Option<String> {
  el.find_first_descendant(&|c| matches!(c.tag.as_str(), "ac:plain-text-link-body" | "ac:link-body"))
    .map(ConfluenceElement::normalized_text)
    .filter(|t| !t.is_empty())
}

// ============================================================================
// Text, Prop Sanitization, and Lookup Helpers
// ============================================================================

fn styled_segment(text: String, style: &InlineStyle) -> YjsTextSegment {
  let mut seg = YjsTextSegment::plain(text);
  seg.bold = style.bold;
  seg.italic = style.italic;
  seg.strike = style.strike;
  seg.underline = style.underline;
  seg.code = style.code;
  seg.link = style.link.clone();
  seg
}

fn coalesce_segments(raw: Vec<YjsTextSegment>) -> Vec<YjsTextSegment> {
  let mut merged: Vec<YjsTextSegment> = Vec::with_capacity(raw.len());
  for seg in raw {
    if seg.text.is_empty() && seg.reference.is_none() {
      continue;
    }
    if let Some(last) = merged.last_mut()
      && last.bold == seg.bold
      && last.italic == seg.italic
      && last.strike == seg.strike
      && last.underline == seg.underline
      && last.code == seg.code
      && last.link == seg.link
      && last.label_tone == seg.label_tone
      && last.reference.is_none()
      && seg.reference.is_none()
    {
      last.text.push_str(&seg.text);
      continue;
    }
    merged.push(seg);
  }
  if let Some(first) = merged.first_mut()
    && first.reference.is_none()
  {
    let trimmed = first.text.trim_start().to_string();
    first.text = trimmed;
  }
  if let Some(last) = merged.last_mut()
    && last.reference.is_none()
  {
    let trimmed = last.text.trim_end().to_string();
    last.text = trimmed;
  }
  merged.retain(|s| !s.text.is_empty() || s.reference.is_some());
  merged
}

fn segments_have_visible_content(segments: &[YjsTextSegment]) -> bool {
  segments
    .iter()
    .any(|s| s.reference.is_some() || s.latex.is_some() || !s.text.trim().is_empty())
}

fn normalize_inline_text(raw: &str) -> String {
  let mut out = String::with_capacity(raw.len());
  let mut prev_space = false;
  for ch in raw.chars() {
    if ch == '\0' {
      continue;
    }
    if ch.is_whitespace() && ch != '\u{00a0}' {
      if !prev_space {
        out.push(' ');
        prev_space = true;
      }
    } else {
      out.push(ch);
      prev_space = false;
    }
  }
  out
}

fn collapse_whitespace(raw: &str) -> String {
  raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn normalize_title_key(title: &str) -> String {
  collapse_whitespace(title).to_ascii_lowercase()
}

/// Neutralize forged reserved snapshot URIs and NUL bytes inside untrusted
/// non-code text properties (`caption`, `title`, `name`, `language`,
/// `reference.title`). Never applied to literal `myoxus:code` `prop:text` or
/// `myoxus:mermaid` `prop:source`.
fn sanitize_untrusted_prop(raw: &str) -> String {
  let cleaned: String = raw.chars().filter(|&ch| ch != '\0').collect();
  if is_reserved_snapshot_uri(&cleaned) {
    String::new()
  } else {
    cleaned
  }
}

fn strip_fragment_and_query(href: &str) -> &str {
  let no_frag = href.split('#').next().unwrap_or(href);
  no_frag.split('?').next().unwrap_or(no_frag)
}

fn extract_numeric_page_id_from_source_id(source_id: &str) -> Option<&str> {
  let leaf = source_id.rsplit('/').next().unwrap_or(source_id);
  let lower = leaf.to_ascii_lowercase();
  let stem = if lower.ends_with(".html") {
    &leaf[..leaf.len() - 5]
  } else if lower.ends_with(".htm") {
    &leaf[..leaf.len() - 4]
  } else {
    leaf
  };
  let (_, suffix) = stem.rsplit_once('_')?;
  (!suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit())).then_some(suffix)
}

// ============================================================================
// Unit Tests
// ============================================================================

#[cfg(test)]
mod tests {
  use std::path::Path;

  use myoxus_workspace_import::{
    DecodedDocumentContent, WorkspaceDecoder, WorkspaceImportFormat, WorkspaceImportLimits,
  };
  use yrs::types::text::YChange;
  use yrs::{Any, Array, Doc, Map, ReadTxn, Text, Transact, Update, updates::decoder::Decode};

  use super::*;

  type InspectedBlocks = (
    Vec<(String, String, Vec<String>)>,
    HashMap<String, HashMap<String, String>>,
  );

  fn inspect_blocks(update: &[u8]) -> InspectedBlocks {
    let doc = Doc::new();
    {
      let mut txn = doc.transact_mut();
      txn
        .apply_update(Update::decode_v1(update).expect("valid Yjs v1 update"))
        .expect("apply update");
    }
    let txn = doc.transact();
    let blocks = txn.get_map("blocks").expect("blocks map");
    let mut note_children_order = Vec::new();
    let mut ordered_blocks = Vec::new();
    let mut props_by_id: HashMap<String, HashMap<String, String>> = HashMap::new();

    for (id, value) in blocks.iter(&txn) {
      if let yrs::Out::YMap(block) = value {
        let flavour = match block.get(&txn, "sys:flavour") {
          Some(yrs::Out::Any(Any::String(f))) => f.to_string(),
          _ => String::new(),
        };
        let mut children = Vec::new();
        if let Some(yrs::Out::YArray(arr)) = block.get(&txn, "sys:children") {
          for item in arr.iter(&txn) {
            if let yrs::Out::Any(Any::String(cid)) = item {
              children.push(cid.to_string());
            }
          }
        }
        if flavour == "myoxus:note" {
          note_children_order = children.clone();
        }
        let mut pmap = HashMap::new();
        for (k, v) in block.iter(&txn) {
          let rendered = match v {
            yrs::Out::Any(Any::String(s)) => s.to_string(),
            yrs::Out::Any(Any::Bool(b)) => b.to_string(),
            yrs::Out::Any(Any::Number(f)) => f.to_string(),
            yrs::Out::Any(Any::BigInt(i)) => format!("BIGINT:{i}"),
            yrs::Out::YText(t) => {
              use yrs::GetString;
              t.get_string(&txn)
            }
            _ => continue,
          };
          pmap.insert(k.to_string(), rendered);
        }
        ordered_blocks.push((id.to_string(), flavour, children));
        props_by_id.insert(id.to_string(), pmap);
      }
    }

    let mut sorted = Vec::new();
    for cid in &note_children_order {
      if let Some(found) = ordered_blocks.iter().find(|(id, _, _)| id == cid) {
        sorted.push(found.clone());
      }
    }
    for item in ordered_blocks {
      if !sorted.iter().any(|(id, _, _)| id == &item.0) {
        sorted.push(item);
      }
    }
    (sorted, props_by_id)
  }

  /// Assert every `reference` delta in `update` uses Virgultum's mandatory
  /// single-space `" "` placeholder and never carries `code = true`.
  fn assert_all_reference_deltas_are_atomic_single_space(update: &[u8]) -> usize {
    let doc = Doc::new();
    {
      let mut txn = doc.transact_mut();
      txn
        .apply_update(Update::decode_v1(update).expect("valid update"))
        .expect("apply update");
    }
    let txn = doc.transact();
    let blocks = txn.get_map("blocks").expect("blocks");
    let mut ref_count = 0_usize;
    for (_, val) in blocks.iter(&txn) {
      let yrs::Out::YMap(block) = val else { continue };
      for (_, pval) in block.iter(&txn) {
        let yrs::Out::YText(text) = pval else { continue };
        for chunk in text.diff(&txn, YChange::identity) {
          if let Some(attrs) = chunk.attributes.as_deref()
            && attrs.contains_key("reference")
          {
            ref_count += 1;
            assert_eq!(
              chunk.insert,
              yrs::Out::Any(Any::String(" ".into())),
              "Virgultum LinkedPage reference delta MUST be a single space"
            );
            assert!(
              !attrs.contains_key("code"),
              "LinkedPage reference delta must never inherit inline code"
            );
          }
        }
      }
    }
    ref_count
  }

  fn sample_pages() -> Vec<ConfluencePageTarget> {
    vec![
      ConfluencePageTarget {
        source_id: "2001".to_string(),
        target_doc_id: "doc-home".to_string(),
        title: "Operations Home".to_string(),
        parent_source_id: None,
      },
      ConfluencePageTarget {
        source_id: "2002".to_string(),
        target_doc_id: "doc-runbook".to_string(),
        title: "Incident Runbook".to_string(),
        parent_source_id: Some("2001".to_string()),
      },
      ConfluencePageTarget {
        source_id: "2010".to_string(),
        target_doc_id: "doc-dup-child".to_string(),
        title: "Release Notes".to_string(),
        parent_source_id: Some("2001".to_string()),
      },
      ConfluencePageTarget {
        source_id: "2020".to_string(),
        target_doc_id: "doc-dup-other".to_string(),
        title: "Release Notes".to_string(),
        parent_source_id: Some("2002".to_string()),
      },
    ]
  }

  fn sample_assets() -> Vec<ConfluenceAssetTarget> {
    vec![
      ConfluenceAssetTarget {
        source_key: "attachments/2001/4001/2".to_string(),
        target_blob_key: "blob-topology".to_string(),
        alias_keys: vec!["attachments/2001/topology.png".to_string()],
        size_bytes: 2048,
      },
      ConfluenceAssetTarget {
        source_key: "attachments/2001/4002".to_string(),
        target_blob_key: "blob-checklist".to_string(),
        alias_keys: vec!["attachments/2001/checklist.txt".to_string()],
        size_bytes: 512,
      },
    ]
  }

  #[test]
  fn converts_all_standard_confluence_xhtml_macros_toc_tasks_tables_media_and_links() {
    let pages = sample_pages();
    let assets = sample_assets();
    let xhtml = r#"
      <ac:structured-macro ac:name="toc">
        <ac:parameter ac:name="minLevel">2</ac:parameter>
        <ac:parameter ac:name="maxLevel">4</ac:parameter>
        <ac:parameter ac:name="exclude">Appendix.*</ac:parameter>
      </ac:structured-macro>
      <h1>Main Title</h1>
      <p><strong>Bold</strong>, <em>italic</em>, <del>strike</del>, <u>under</u>, <code>inline()</code>, <ac:macro ac:name=" status "><ac:parameter ac:name="title">READY</ac:parameter><ac:parameter ac:name="colour">Green</ac:parameter></ac:macro>, and <ac:link ac:anchor="sec-1"><ac:link-body>Local jump</ac:link-body></ac:link>.</p>
      <p>Open <code><ac:link ac:anchor="sec-1"><ri:page ri:content-title="Incident&nbsp;Runbook"/><ac:plain-text-link-body><![CDATA[Incident Runbook]]></ac:plain-text-link-body></ac:link></code>, ambiguous <ac:link><ri:page ri:content-title="Release Notes"/></ac:link>, and cross-space <ac:link><ri:page ri:space-key="EXT" ri:content-title="External Policy"/></ac:link>.</p>
      <ac:structured-macro ac:name="info"><ac:parameter ac:name="title">Heads Up</ac:parameter><ac:rich-text-body><p>Info note text.</p></ac:rich-text-body></ac:structured-macro>
      <ac:structured-macro ac:name="warning"><ac:rich-text-body><p>Watch out.</p></ac:rich-text-body></ac:structured-macro>
      <ac:structured-macro ac:name="tip"><ac:rich-text-body><p>Helpful tip.</p></ac:rich-text-body></ac:structured-macro>
      <ac:structured-macro ac:name="note"><ac:rich-text-body><p>Side note.</p></ac:rich-text-body></ac:structured-macro>
      <ac:structured-macro ac:name="panel"><ac:parameter ac:name="title">Panel Title</ac:parameter><ac:rich-text-body><p>Panel body.</p></ac:rich-text-body></ac:structured-macro>
      <ac:structured-macro ac:name="expand"><ac:parameter ac:name="title">More Details</ac:parameter><ac:rich-text-body><p>Hidden details.</p></ac:rich-text-body></ac:structured-macro>
      <ac:structured-macro ac:name="code"><ac:parameter ac:name="language">rust</ac:parameter><ac:plain-text-body><![CDATA[fn main() {
  let x = "myoxus-snapshot-asset:literal-preserved";
  println!("{x} <tag> &amp;");
}]]></ac:plain-text-body></ac:structured-macro>
      <ac:structured-macro ac:name="code"><ac:parameter ac:name="language">mermaid</ac:parameter><ac:plain-text-body><![CDATA[graph LR
  A --> B]]></ac:plain-text-body></ac:structured-macro>
      <ac:task-list>
        <ac:task><ac:task-id>1</ac:task-id><ac:task-status>complete</ac:task-status><ac:task-body>Done task<ac:task-list><ac:task><ac:task-id>11</ac:task-id><ac:task-status>incomplete</ac:task-status><ac:task-body>Nested subtask</ac:task-body></ac:task></ac:task-list></ac:task-body></ac:task>
        <ac:task><ac:task-id>2</ac:task-id><ac:task-status>incomplete</ac:task-status><ac:task-body>Pending task</ac:task-body></ac:task>
      </ac:task-list>
      <table>
        <thead><tr><th>Col A</th><th colspan="2">Span B+C</th></tr></thead>
        <tfoot><tr><td>Foot</td><td>F2</td><td>F3</td></tr></tfoot>
        <tbody>
          <tr><td rowspan="2">Tall</td><td><ul><li>Alpha</li><li>Beta</li></ul></td><td><ac:task-list><ac:task><ac:task-id>9</ac:task-id><ac:task-status>complete</ac:task-status><ac:task-body>Cell task</ac:task-body></ac:task></ac:task-list></td></tr>
          <tr><td>R2C2</td><td><ac:structured-macro ac:name="code"><ac:plain-text-body><![CDATA[a  b]]></ac:plain-text-body></ac:structured-macro></td></tr>
        </tbody>
      </table>
      <p><ac:image ac:alt="Diagram"><ri:attachment ri:filename="topology.png"/></ac:image></p>
      <p><ac:link><ri:attachment ri:filename="checklist.txt"/></ac:link></p>
      <ac:structured-macro ac:name="view-file"><ac:parameter ac:name="name"><ri:attachment ri:filename="missing.pdf"/></ac:parameter></ac:structured-macro>
      <ac:structured-macro ac:name="jira-issues"><ac:rich-text-body><p>Preserved third-party body.</p></ac:rich-text-body></ac:structured-macro>
    "#;

    let ctx = ConfluenceBodyContext {
      source_id: "2001",
      title: "Operations Home",
      parent_source_id: None,
      local_space_key: Some("OPS"),
      format: ConfluenceBodyFormat::XhtmlStorage,
      pages: &pages,
      assets: &assets,
    };

    let converted = convert_confluence_body(xhtml, &ctx);
    assert!(converted.block_count >= 15);
    assert_eq!(converted.rewritten_internal_links, 2);
    assert_eq!(
      converted.referenced_asset_keys,
      vec!["attachments/2001/4001/2", "attachments/2001/4002"]
    );

    // Every LinkedPage reference MUST use single-space `" "` placeholder and never inherit `code`.
    assert_eq!(
      assert_all_reference_deltas_are_atomic_single_space(&converted.update),
      2
    );
    yjs::table_of_contents::validate_snapshot(&converted.update).expect("valid TOC block");

    let (blocks, props) = inspect_blocks(&converted.update);
    let toc_id = blocks
      .iter()
      .find(|(_, fl, _)| fl == "myoxus:table-of-contents")
      .map(|(id, _, _)| id.clone())
      .expect("native TOC block");
    assert_eq!(props[&toc_id].get("prop:minLevel").map(String::as_str), Some("2"));
    assert_eq!(props[&toc_id].get("prop:maxLevel").map(String::as_str), Some("4"));

    // Expand macro projects as foldable collapsed callout.
    let expand_id = blocks
      .iter()
      .find(|(id, fl, _)| {
        fl == "myoxus:callout" && props[id].get("prop:title").map(String::as_str) == Some("More Details")
      })
      .map(|(id, _, _)| id.clone())
      .expect("expand callout");
    assert_eq!(props[&expand_id].get("prop:foldable").map(String::as_str), Some("true"));
    assert_eq!(
      props[&expand_id].get("prop:defaultOpen").map(String::as_str),
      Some("false")
    );

    // Literal code macro stays byte-for-byte untouched!
    let code_id = blocks
      .iter()
      .find(|(_, fl, _)| fl == "myoxus:code")
      .map(|(id, _, _)| id.clone())
      .expect("code block");
    assert_eq!(props[&code_id].get("prop:language").map(String::as_str), Some("rust"));
    assert_eq!(
      props[&code_id].get("prop:text").map(String::as_str),
      Some("fn main() {\n  let x = \"myoxus-snapshot-asset:literal-preserved\";\n  println!(\"{x} <tag> &amp;\");\n}")
    );

    // Nested task list emitted 3 todo items with `Nested subtask` properly nested under
    // `Done task` in `sys:children` (and zero `<ac:task-id>` metadata leaked).
    let done_task = blocks
      .iter()
      .find(|(id, fl, _)| fl == "myoxus:list" && props[id].get("prop:text").map(String::as_str) == Some("Done task"))
      .expect("Done task");
    assert_eq!(done_task.2.len(), 1, "Done task must own Nested subtask child");
    assert_eq!(
      props[&done_task.2[0]].get("prop:text").map(String::as_str),
      Some("Nested subtask")
    );
    assert!(
      blocks.iter().any(
        |(id, fl, _)| fl == "myoxus:list" && props[id].get("prop:text").map(String::as_str) == Some("Pending task")
      )
    );

    // Missing view-file attachment does not duplicate `"Missing attachment: Missing attachment"`.
    let extracted = yjs::extract_text_from_yjs(&converted.update).expect("extract_text_from_yjs");
    assert!(!extracted.markdown.contains("Missing attachment: Missing attachment"));
    assert!(extracted.markdown.contains("Alpha"));
    assert!(extracted.markdown.contains("Beta"));
    assert!(
      extracted.markdown.contains("[x] Cell task") || extracted.markdown.contains("\\[x\\] Cell task"),
      "table cell task should appear in extracted Markdown: {}",
      extracted.markdown
    );
    assert!(!extracted.markdown.contains("9complete"));

    // Real Document Graph references extracted for both Incident Runbook (with `&nbsp;` in attr!)
    // and disambiguated child Release Notes!
    let refs = yjs::extract_document_references_from_yjs(&converted.update).expect("extract document refs");
    let target_ids: Vec<&str> = refs.occurrences.iter().map(|o| o.raw_target_doc_id.as_str()).collect();
    assert_eq!(target_ids, vec!["doc-runbook", "doc-dup-child"]);

    let messages: Vec<&str> = converted.diagnostics.iter().map(|d| d.message.as_str()).collect();
    assert!(messages.iter().any(|m| m.contains("table-of-contents")));
    assert!(messages.iter().any(|m| m.contains("Cross-space")));
    assert!(messages.iter().any(|m| m.contains("Ambiguous")));
    // Merged cells are now preserved natively as `prop:cells.*.colspan` / `.rowspan`
    // rather than emitting a flattening diagnostic.
    assert!(!messages.iter().any(|m| m.contains("flattened")));
    assert!(messages.iter().any(|m| m.contains("Unsupported Confluence macro")));
    assert!(
      messages
        .iter()
        .all(|m| !m.contains("External Policy") && !m.contains("jira-issues"))
    );
  }

  #[test]
  fn hoists_all_non_ordinary_callout_children_including_trimmed_macros_containers_and_wrapped_images() {
    let pages = sample_pages();
    let assets = sample_assets();
    let xhtml = r#"
      <ac:structured-macro ac:name="info">
        <ac:parameter ac:name="title">Container</ac:parameter>
        <ac:rich-text-body>
          <p>Inside paragraph</p>
          <ac:structured-macro ac:name="code"><ac:parameter ac:name="language">txt</ac:parameter><ac:plain-text-body><![CDATA[stays inside]]></ac:plain-text-body></ac:structured-macro>
          <ac:structured-macro ac:name=" toc "/>
          <article class="toc-macro" data-headerelements="H2,H3" data-exclude="Notes"></article>
          <table><tr><td>Hoisted table</td></tr></table>
          <p><span class="confluence-embedded-file-wrapper"><img src="attachments/2001/topology.png" alt="Wrapped"/></span></p>
          <ac:structured-macro ac:name="view-file"><ac:parameter ac:name="name"><ri:attachment ri:filename="checklist.txt"/></ac:parameter></ac:structured-macro>
          <hr/>
          <ac:structured-macro ac:name="code"><ac:parameter ac:name="language">mermaid</ac:parameter><ac:plain-text-body><![CDATA[graph TD; A-->B;]]></ac:plain-text-body></ac:structured-macro>
          <div class="code panel"><div class="codeHeader">Diagram <code>v1</code></div><pre class="language-mermaid">graph LR; X-->Y;</pre></div>
        </ac:rich-text-body>
      </ac:structured-macro>
      <ul>
        <li>Outer
          <ul>
            <li>Inner 1<blockquote><p>Nested quote</p></blockquote></li>
            <li>Inner 2</li>
          </ul>
        </li>
      </ul>
    "#;

    let ctx = ConfluenceBodyContext {
      source_id: "2001",
      title: "Hoist Test",
      parent_source_id: None,
      local_space_key: Some("OPS"),
      format: ConfluenceBodyFormat::XhtmlStorage,
      pages: &pages,
      assets: &assets,
    };
    let converted = convert_confluence_body(xhtml, &ctx);
    let (blocks, props) = inspect_blocks(&converted.update);

    let note = blocks
      .iter()
      .find(|(_, fl, _)| fl == "myoxus:note")
      .expect("note block");
    let top_flavours: Vec<&str> = note
      .2
      .iter()
      .filter_map(|cid| blocks.iter().find(|(id, _, _)| id == cid).map(|(_, fl, _)| fl.as_str()))
      .collect();
    assert_eq!(
      top_flavours,
      vec![
        "myoxus:callout",
        "myoxus:table-of-contents",
        "myoxus:table-of-contents",
        "myoxus:table",
        "myoxus:image",
        "myoxus:attachment",
        "myoxus:divider",
        "myoxus:mermaid",
        "myoxus:mermaid",
        "myoxus:list",
        "myoxus:paragraph",
      ]
    );

    let callout = blocks
      .iter()
      .find(|(_, fl, _)| fl == "myoxus:callout")
      .expect("callout");
    let callout_child_flavours: Vec<&str> = callout
      .2
      .iter()
      .filter_map(|cid| blocks.iter().find(|(id, _, _)| id == cid).map(|(_, fl, _)| fl.as_str()))
      .collect();
    assert_eq!(callout_child_flavours, vec!["myoxus:paragraph", "myoxus:code"]);

    // Both `Inner 1` and `Inner 2` remain nested under `Outer` even when `Inner 1` contains a blockquote!
    let outer_li = blocks
      .iter()
      .find(|(id, fl, _)| fl == "myoxus:list" && props[id].get("prop:text").map(String::as_str) == Some("Outer"))
      .expect("Outer list item");
    let inner_texts: Vec<&str> = outer_li
      .2
      .iter()
      .filter_map(|cid| props[cid].get("prop:text").map(String::as_str))
      .collect();
    assert_eq!(inner_texts, vec!["Inner 1", "Inner 2"]);
  }

  #[test]
  fn strips_malicious_urls_scripts_with_tags_forged_props_table_dos_and_preserves_content_after_deep_nesting() {
    let pages = sample_pages();
    let assets = sample_assets();
    let mut deep = String::new();
    for _ in 0..130 {
      deep.push_str("<div>");
    }
    deep.push_str("Deep text");
    for _ in 0..130 {
      deep.push_str("</div>");
    }
    let html = format!(
      r#"<!DOCTYPE html>
      <html>
      <head><title>Sec</title><script>let a = "</div>"; alert("xss")</script></head>
      <body>
        <div id="main-content">
          <script>let b = "<div>"; document.cookie="x";</script>
          <p>Click <a href="javascript:alert(1)">Bad JS</a> and <a href="java&#x09;script:alert(2)">Tab JS</a> and <a href="data:text/html,boom">Data Link</a> and <a href="myoxus-snapshot-document:forged">Forged Link</a>.</p>
          <p><a href="https://example.org/safe">Safe Bookmark</a></p>
          <p><a href="mailto:team@example.org">Email Us</a></p>
          <p><img src="javascript:alert(3)" alt="myoxus-snapshot-asset:forged"/></p>
          <p>Mixed <img src="attachments/2001/topology.png" alt="Inline Img"/> prose.</p>
          <details><summary>Toggle</summary>Read <strong>bold</strong> and <a href="https://example.org/in-details">Details Link</a>.</details>
          <div class="panel"><div class="panelHeader">HTML Panel</div><div class="panelContent"><p>Panel content</p></div></div>
          <table><tr><td colspan="100" rowspan="1000">Bounded</td></tr></table>
          <iframe src="https://evil.example/frame"></iframe>
          {deep}
          <p>Trailing after deep nesting stays inside main-content</p>
        </div>
      </body>
      </html>"#
    );

    let ctx = ConfluenceBodyContext {
      source_id: "2001",
      title: "Sec",
      parent_source_id: None,
      local_space_key: Some("SEC"),
      format: ConfluenceBodyFormat::HtmlExport,
      pages: &pages,
      assets: &assets,
    };
    let converted = convert_confluence_body(&html, &ctx);
    let (blocks, props) = inspect_blocks(&converted.update);

    // Mixed `<p>` image was emitted cleanly (not dropped), while `javascript:` image was stripped.
    let images: Vec<&HashMap<String, String>> = blocks
      .iter()
      .filter(|(_, fl, _)| fl == "myoxus:image")
      .map(|(id, _, _)| &props[id])
      .collect();
    assert_eq!(images.len(), 1);
    assert_eq!(
      images[0].get("prop:sourceId").map(String::as_str),
      Some("blob-topology")
    );

    // Only the standalone `https://` link became a bookmark; `mailto:` stayed a paragraph,
    // and inline link inside `<details>` stayed inline inside the callout (NOT hoisted as bookmark).
    let bookmarks: Vec<&HashMap<String, String>> = blocks
      .iter()
      .filter(|(_, fl, _)| fl == "myoxus:bookmark")
      .map(|(id, _, _)| &props[id])
      .collect();
    assert_eq!(bookmarks.len(), 1);
    assert_eq!(
      bookmarks[0].get("prop:url").map(String::as_str),
      Some("https://example.org/safe")
    );

    // Trailing content after >100 nested divs survived inside `#main-content`!
    let extracted = yjs::extract_text_from_yjs(&converted.update).expect("extract text");
    assert!(
      extracted
        .markdown
        .contains("Trailing after deep nesting stays inside main-content")
    );
    assert!(extracted.markdown.contains("Panel content"));
    assert!(extracted.markdown.contains("Email Us"));

    // Zero script leakage or forged snapshot URIs.
    for pmap in props.values() {
      for val in pmap.values() {
        assert!(!val.contains("alert("));
        assert!(!val.contains("document.cookie"));
        assert!(!val.contains("myoxus-snapshot-document:"));
        assert!(!val.contains("myoxus-snapshot-asset:"));
      }
    }
    assert!(converted.diagnostics.iter().any(|d| d.message.contains("Disallowed")));
    assert!(
      converted
        .diagnostics
        .iter()
        .any(|d| d.message.contains("recursion limit"))
    );
    // Clean HTML5 `<!DOCTYPE html>` must NOT emit a spurious DOCTYPE diagnostic!
    assert!(!converted.diagnostics.iter().any(|d| d.message.contains("DOCTYPE")));
  }

  #[test]
  fn converts_committed_confluence_html_and_xml_fixtures_cleanly_with_parity_and_real_blob_refs() {
    let fixtures_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../workspace_import/tests/fixtures");
    let decoder = WorkspaceDecoder::new(WorkspaceImportLimits::default());

    for (fixture_name, format) in [
      ("confluence-space-html-valid.zip", ConfluenceBodyFormat::HtmlExport),
      ("confluence-space-xml-valid.zip", ConfluenceBodyFormat::XhtmlStorage),
    ] {
      let decoded = decoder
        .decode_path_as(
          fixtures_dir.join(fixture_name),
          Some(WorkspaceImportFormat::ConfluenceZip),
        )
        .expect("decode committed Confluence fixture");

      let pages: Vec<ConfluencePageTarget> = decoded
        .documents
        .iter()
        .enumerate()
        .map(|(idx, d)| ConfluencePageTarget {
          source_id: d.source_id.clone(),
          target_doc_id: format!("target-doc-{idx}"),
          title: d.title.clone(),
          parent_source_id: d.parent_source_id.clone(),
        })
        .collect();
      let assets: Vec<ConfluenceAssetTarget> = decoded
        .assets
        .iter()
        .enumerate()
        .map(|(idx, a)| ConfluenceAssetTarget {
          source_key: a.source_key.clone(),
          target_blob_key: format!("blob-{idx}"),
          alias_keys: a.alias_keys.clone(),
          size_bytes: a.size_bytes,
        })
        .collect();

      let mut total_blocks = 0_usize;
      let mut total_internal_links = 0_usize;
      let mut total_assets: BTreeSet<String> = BTreeSet::new();
      let mut total_yjs_blobs: BTreeSet<String> = BTreeSet::new();

      for doc in &decoded.documents {
        let raw_bytes = match &doc.content {
          DecodedDocumentContent::HtmlUtf8(b) | DecodedDocumentContent::ConfluenceXhtmlUtf8(b) => b,
          other => panic!("unexpected content variant: {other:?}"),
        };
        let source = std::str::from_utf8(raw_bytes).expect("utf-8 body");
        let ctx = ConfluenceBodyContext {
          source_id: &doc.source_id,
          title: &doc.title,
          parent_source_id: doc.parent_source_id.as_deref(),
          local_space_key: decoded.space_key.as_deref(),
          format,
          pages: &pages,
          assets: &assets,
        };
        let converted = convert_confluence_body(source, &ctx);
        yjs::table_of_contents::validate_snapshot(&converted.update).expect("valid TOC snapshot");
        assert_all_reference_deltas_are_atomic_single_space(&converted.update);
        // Clean HTML5 fixture must not emit spurious DOCTYPE diagnostics.
        assert!(
          !converted.diagnostics.iter().any(|d| d.message.contains("DOCTYPE")),
          "{fixture_name}: unexpected DOCTYPE diagnostic"
        );
        // Collect actual Yjs blob sourceIds (`myoxus:image` + `myoxus:attachment`).
        let (blocks, props) = inspect_blocks(&converted.update);
        for (id, fl, _) in &blocks {
          if matches!(fl.as_str(), "myoxus:image" | "myoxus:attachment")
            && let Some(src) = props[id].get("prop:sourceId")
          {
            total_yjs_blobs.insert(src.clone());
          }
        }
        total_blocks += converted.block_count;
        total_internal_links += converted.rewritten_internal_links;
        total_assets.extend(converted.referenced_asset_keys);
      }

      assert!(total_blocks >= 10, "{fixture_name} should produce rich native blocks");
      assert!(
        total_internal_links >= 1,
        "{fixture_name} should resolve internal Confluence links"
      );
      assert_eq!(
        total_assets.len(),
        decoded.assets.len(),
        "{fixture_name} should reference all fixture assets"
      );
      assert_eq!(
        total_yjs_blobs.len(),
        decoded.assets.len(),
        "{fixture_name} must materialize every referenced asset (including inline spec.txt) as a real Yjs media/attachment block"
      );
    }
  }
}
