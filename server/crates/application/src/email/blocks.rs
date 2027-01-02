// SPDX-FileCopyrightText: 2027 Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Shared structured e-mail IR and deterministic projections to:
//! 1. Bounded read-only [`EmailPreviewDocument`] JSON (reusing [`OfficePreviewBlock`]),
//! 2. Canonical server-side Virgultum Yjs pages via [`yjs::YjsDocumentBuilder`],
//! 3. Bounded plain-text [`build_email_search_text`] for `blobs.extracted_search_text`.

use std::collections::BTreeMap;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::Serialize;
use yjs::{YjsDocumentBuilder, YjsTextSegment};

use crate::docx::ConversionWarning;
use crate::docx::preview::{
  MAX_PREVIEW_BLOCKS, MAX_PREVIEW_MEDIA_BYTES, MAX_PREVIEW_TABLE_COLUMNS, MAX_PREVIEW_TEXT_BYTES,
  MAX_SINGLE_PREVIEW_IMAGE_BYTES, OfficePreviewBlock, OfficePreviewInline, OfficePreviewListItem,
};

use super::{EmailAddress, MAX_EMAIL_SEARCH_TEXT_BYTES, ParsedEmail};

/// One inline text run inside a parsed e-mail block.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EmailInline {
  pub text: String,
  pub bold: bool,
  pub italic: bool,
  pub strike: bool,
  pub code: bool,
  pub link: Option<String>,
}

impl EmailInline {
  pub fn plain(text: impl Into<String>) -> Self {
    Self {
      text: text.into(),
      ..Self::default()
    }
  }

  fn to_preview(&self) -> OfficePreviewInline {
    OfficePreviewInline {
      text: self.text.clone(),
      bold: self.bold,
      italic: self.italic,
      strike: self.strike,
      code: self.code,
      link: self.link.clone(),
      footnote_label: None,
    }
  }

  fn to_yjs(&self) -> YjsTextSegment {
    let mut seg = YjsTextSegment::plain(self.text.clone());
    seg.bold = self.bold;
    seg.italic = self.italic;
    seg.strike = self.strike;
    seg.code = self.code;
    seg.link = self.link.clone();
    seg
  }
}

/// One list item inside [`EmailBlock::List`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmailListItem {
  pub text: Vec<EmailInline>,
  pub children: Vec<EmailBlock>,
}

/// Shared structured body block produced by HTML, RTF, and plaintext parsers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EmailBlock {
  Heading {
    level: u8,
    text: Vec<EmailInline>,
  },
  Paragraph {
    text: Vec<EmailInline>,
  },
  List {
    ordered: bool,
    items: Vec<EmailListItem>,
  },
  Quote {
    text: Vec<EmailInline>,
  },
  Code {
    language: Option<String>,
    text: String,
  },
  Table {
    rows: Vec<Vec<Vec<EmailInline>>>,
    header_rows: usize,
  },
  /// Local `cid:` inline image referencing [`ParsedEmail::inline_images`].
  InlineImage {
    content_id: String,
    alt: String,
  },
  Divider,
}

/// Attachment metadata item returned by `/docs/email-preview`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EmailPreviewAttachment {
  pub filename: String,
  pub mime: String,
  pub size: usize,
}

/// Bounded read-only e-mail preview JSON payload consumed by
/// `EmailAttachmentPreview` and `EmailAttachmentEmbedded`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EmailPreviewDocument {
  pub subject: String,
  pub format: &'static str,
  pub from: Vec<EmailAddress>,
  pub to: Vec<EmailAddress>,
  pub cc: Vec<EmailAddress>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub date: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub message_id: Option<String>,
  pub blocks: Vec<OfficePreviewBlock>,
  pub attachments: Vec<EmailPreviewAttachment>,
  pub remote_images_blocked: bool,
  pub remote_images_blocked_count: usize,
  pub warnings: Vec<ConversionWarning>,
  pub truncated: bool,
}

/// Uploaded attachment descriptor passed into [`build_email_page_yjs`].
#[derive(Debug, Clone)]
pub struct EmailUploadedAttachment {
  pub blob_key: String,
  pub filename: String,
  pub mime: String,
  pub size: i64,
}

/// Skipped attachment diagnostic passed into [`build_email_page_yjs`] and
/// returned to REST import callers.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EmailSkippedAttachment {
  pub filename: String,
  pub mime: String,
  pub reason: String,
}

/// Resolved workspace blob keys required to materialize an imported e-mail page.
#[derive(Debug, Clone)]
pub struct EmailYjsBuildInput {
  /// Normalized page title (subject or filename stem fallback).
  pub title: String,
  /// Mapping from normalized lowercase `cid:` ID to uploaded workspace blob key.
  pub inline_image_blobs: BTreeMap<String, String>,
  /// Permitted extracted attachments uploaded as workspace blobs.
  pub uploaded_attachments: Vec<EmailUploadedAttachment>,
  /// Extracted attachments skipped by the effective workspace MIME policy.
  pub skipped_attachments: Vec<EmailSkippedAttachment>,
  /// Lossless original `.eml` or `.msg` blob descriptor.
  pub original_blob_key: String,
  pub original_filename: String,
  pub original_mime: String,
  pub original_size: i64,
}

/// Project a [`ParsedEmail`] into a bounded, theme-agnostic [`EmailPreviewDocument`]
/// reusing [`OfficePreviewBlock`] and the shared Office preview budgets.
pub fn build_email_preview_document(parsed: &ParsedEmail, fallback_title: &str) -> EmailPreviewDocument {
  let subject = if parsed.subject.trim().is_empty() {
    fallback_title.trim().to_string()
  } else {
    parsed.subject.clone()
  };

  let mut inline_map = BTreeMap::new();
  for img in &parsed.inline_images {
    inline_map.insert(img.content_id.as_str(), img);
  }

  let mut state = PreviewState {
    inline_map,
    emitted_blocks: 0,
    used_media_bytes: 0,
    used_text_bytes: 0,
    truncated: parsed.truncated,
    warnings: BTreeMap::new(),
  };
  for w in &parsed.warnings {
    *state.warnings.entry(w.code).or_default() += w.count;
  }

  let blocks = state.project_blocks(&parsed.body_blocks, 0);
  let attachments = parsed
    .attachments
    .iter()
    .map(|att| EmailPreviewAttachment {
      filename: att.filename.clone(),
      mime: att.detected_mime.clone(),
      size: att.bytes.len(),
    })
    .collect();

  let warnings = state
    .warnings
    .into_iter()
    .map(|(code, count)| ConversionWarning { code, count })
    .collect();

  EmailPreviewDocument {
    subject,
    format: parsed.format.as_str(),
    from: parsed.from.clone(),
    to: parsed.to.clone(),
    cc: parsed.cc.clone(),
    date: parsed.date_iso.clone().or_else(|| parsed.date_raw.clone()),
    message_id: parsed.message_id.clone(),
    blocks,
    attachments,
    remote_images_blocked: parsed.remote_images_blocked,
    remote_images_blocked_count: parsed.remote_images_blocked_count,
    warnings,
    truncated: state.truncated,
  }
}

struct PreviewState<'a> {
  inline_map: BTreeMap<&'a str, &'a super::EmailInlineImage>,
  emitted_blocks: usize,
  used_media_bytes: usize,
  used_text_bytes: usize,
  truncated: bool,
  warnings: BTreeMap<&'static str, usize>,
}

const MAX_PREVIEW_RECURSION_DEPTH: usize = 8;

impl PreviewState<'_> {
  fn warn(&mut self, code: &'static str) {
    *self.warnings.entry(code).or_default() += 1;
  }

  fn claim_block(&mut self) -> bool {
    if self.used_text_bytes >= MAX_PREVIEW_TEXT_BYTES {
      self.truncated = true;
      self.warn("preview_text_limit_reached");
      return false;
    }
    if self.emitted_blocks >= MAX_PREVIEW_BLOCKS {
      self.truncated = true;
      self.warn("preview_block_limit_reached");
      return false;
    }
    self.emitted_blocks += 1;
    true
  }

  fn charge_text(&mut self, text: &str) -> Option<String> {
    if self.used_text_bytes >= MAX_PREVIEW_TEXT_BYTES {
      self.truncated = true;
      self.warn("preview_text_limit_reached");
      return None;
    }
    let remaining = MAX_PREVIEW_TEXT_BYTES - self.used_text_bytes;
    if text.len() <= remaining {
      self.used_text_bytes += text.len();
      return Some(text.to_string());
    }
    let mut cut = remaining;
    while cut > 0 && !text.is_char_boundary(cut) {
      cut -= 1;
    }
    self.used_text_bytes = MAX_PREVIEW_TEXT_BYTES;
    self.truncated = true;
    self.warn("preview_text_limit_reached");
    Some(text[..cut].to_string())
  }

  fn project_inlines(&mut self, inlines: &[EmailInline]) -> Vec<OfficePreviewInline> {
    let mut out = Vec::with_capacity(inlines.len());
    for inline in inlines {
      let Some(bounded_text) = self.charge_text(&inline.text) else {
        break;
      };
      let mut item = inline.to_preview();
      item.text = bounded_text;
      // Charge link URL bytes against the same preview text budget.
      if let Some(link) = item.link.as_deref() {
        if self.used_text_bytes.saturating_add(link.len()) > MAX_PREVIEW_TEXT_BYTES {
          item.link = None;
          self.truncated = true;
          self.warn("preview_text_limit_reached");
        } else {
          self.used_text_bytes += link.len();
        }
      }
      if !item.text.is_empty() {
        out.push(item);
      }
    }
    out
  }

  fn project_blocks(&mut self, blocks: &[EmailBlock], depth: usize) -> Vec<OfficePreviewBlock> {
    if depth >= MAX_PREVIEW_RECURSION_DEPTH {
      self.truncated = true;
      return Vec::new();
    }
    let mut out = Vec::new();
    for block in blocks {
      if self.emitted_blocks >= MAX_PREVIEW_BLOCKS || self.used_text_bytes >= MAX_PREVIEW_TEXT_BYTES {
        self.truncated = true;
        break;
      }
      match block {
        EmailBlock::Heading { level, text } => {
          if !self.claim_block() {
            break;
          }
          let projected = self.project_inlines(text);
          if !projected.is_empty() {
            out.push(OfficePreviewBlock::Heading {
              level: (*level).clamp(1, 6),
              text: projected,
            });
          }
        }
        EmailBlock::Paragraph { text } => {
          if !self.claim_block() {
            break;
          }
          let projected = self.project_inlines(text);
          if !projected.is_empty() {
            out.push(OfficePreviewBlock::Paragraph { text: projected });
          }
        }
        EmailBlock::Quote { text } => {
          if !self.claim_block() {
            break;
          }
          let projected = self.project_inlines(text);
          if !projected.is_empty() {
            out.push(OfficePreviewBlock::Quote { text: projected });
          }
        }
        EmailBlock::List { ordered, items } => {
          let mut projected_items = Vec::new();
          for item in items {
            if !self.claim_block() {
              break;
            }
            let text = self.project_inlines(&item.text);
            let children = if item.children.is_empty() {
              Vec::new()
            } else {
              self.project_blocks(&item.children, depth + 1)
            };
            if !text.is_empty() || !children.is_empty() {
              projected_items.push(OfficePreviewListItem {
                text,
                checked: None,
                children,
              });
            }
          }
          if !projected_items.is_empty() {
            out.push(OfficePreviewBlock::List {
              list_kind: if *ordered { "numbered" } else { "bulleted" },
              items: projected_items,
            });
          }
        }
        EmailBlock::Code { language, text } => {
          if !self.claim_block() {
            break;
          }
          let Some(content) = self.charge_text(text) else {
            break;
          };
          out.push(OfficePreviewBlock::Code {
            language: language.clone(),
            text: content,
          });
        }
        EmailBlock::Table { rows, header_rows } => {
          let mut projected_rows = Vec::new();
          for row in rows {
            if !self.claim_block() {
              break;
            }
            if row.len() > MAX_PREVIEW_TABLE_COLUMNS {
              self.truncated = true;
            }
            let mut cells = Vec::new();
            for cell in row.iter().take(MAX_PREVIEW_TABLE_COLUMNS) {
              cells.push(self.project_inlines(cell));
            }
            projected_rows.push(cells);
          }
          if !projected_rows.is_empty() {
            out.push(OfficePreviewBlock::Table {
              header_rows: (*header_rows).min(projected_rows.len()),
              rows: projected_rows,
            });
          }
        }
        EmailBlock::InlineImage { content_id, alt } => {
          let Some(img) = self.inline_map.get(content_id.as_str()).copied() else {
            continue;
          };
          if img.bytes.len() > MAX_SINGLE_PREVIEW_IMAGE_BYTES {
            self.warn("preview_image_skipped_oversized");
            continue;
          }
          let encoded = STANDARD.encode(&img.bytes);
          let data_uri = format!("data:{};base64,{encoded}", img.mime);
          if self.used_media_bytes.saturating_add(data_uri.len()) > MAX_PREVIEW_MEDIA_BYTES {
            self.truncated = true;
            self.warn("preview_media_budget_reached");
            continue;
          }
          if !self.claim_block() {
            break;
          }
          let bounded_alt = self.charge_text(alt).unwrap_or_default();
          self.used_media_bytes += data_uri.len();
          out.push(OfficePreviewBlock::Image {
            data_uri,
            mime: img.mime.clone(),
            alt: bounded_alt,
          });
        }
        EmailBlock::Divider => {
          if !self.claim_block() {
            break;
          }
          out.push(OfficePreviewBlock::Divider);
        }
      }
    }
    out
  }
}

/// Build the canonical Virgultum Yjs document snapshot for `"page"` mode import.
///
/// Layout:
/// 1. Structured header summary (From, To, CC, Date, Subject, optional Message-ID)
/// 2. Divider + sanitized body blocks (including uploaded `cid:` inline images)
/// 3. Attachments section with native `myoxus:attachment` blocks (plus skipped-MIME notes)
/// 4. Original message section with the lossless `.eml`/`.msg` `myoxus:attachment` block
pub fn build_email_page_yjs(parsed: &ParsedEmail, input: &EmailYjsBuildInput) -> Vec<u8> {
  let mut builder = YjsDocumentBuilder::new(&input.title);

  // 1. Structured header metadata block.
  let mut header_rows: Vec<(&str, String)> = Vec::new();
  if !parsed.from.is_empty() {
    header_rows.push(("From", format_address_list(&parsed.from)));
  }
  if !parsed.to.is_empty() {
    header_rows.push(("To", format_address_list(&parsed.to)));
  }
  if !parsed.cc.is_empty() {
    header_rows.push(("CC", format_address_list(&parsed.cc)));
  }
  if let Some(date) = parsed.date_iso.as_deref().or(parsed.date_raw.as_deref())
    && !date.trim().is_empty()
  {
    header_rows.push(("Date", date.trim().to_string()));
  }
  if !parsed.subject.trim().is_empty() {
    header_rows.push(("Subject", parsed.subject.trim().to_string()));
  }
  if let Some(mid) = parsed.message_id.as_deref()
    && !mid.trim().is_empty()
  {
    header_rows.push(("Message-ID", mid.trim().to_string()));
  }

  if !header_rows.is_empty() {
    let rows: Vec<Vec<Vec<YjsTextSegment>>> = header_rows
      .into_iter()
      .map(|(label, value)| {
        let mut label_seg = YjsTextSegment::plain(label);
        label_seg.bold = true;
        vec![vec![label_seg], vec![YjsTextSegment::plain(value)]]
      })
      .collect();
    builder.push_table_with_header_rows(&rows, 0);
  }

  if parsed.remote_images_blocked {
    builder.push_quote(&[YjsTextSegment::plain(format!(
      "External remote images blocked ({}) for privacy.",
      parsed.remote_images_blocked_count.max(1)
    ))]);
  }

  builder.push_divider();

  // 2. Sanitized body blocks (bounded to MAX_EMAIL_TOTAL_BLOCKS).
  let mut emitted = 0usize;
  if parsed.body_blocks.is_empty() {
    builder.push_paragraph(&[YjsTextSegment::plain("")]);
  } else {
    push_email_blocks_to_yjs(
      &mut builder,
      &parsed.body_blocks,
      &input.inline_image_blobs,
      0,
      &mut emitted,
    );
  }

  // 3. Extracted attachments section.
  if !input.uploaded_attachments.is_empty() || !input.skipped_attachments.is_empty() {
    builder.push_divider();
    builder.push_heading(2, &[YjsTextSegment::plain("Attachments")]);
    for att in &input.uploaded_attachments {
      builder.push_file(&att.blob_key, &att.filename, &att.mime, att.size);
    }
    for skipped in &input.skipped_attachments {
      builder.push_quote(&[YjsTextSegment::plain(format!(
        "Skipped attachment \"{}\" ({}): {}",
        skipped.filename, skipped.mime, skipped.reason
      ))]);
    }
  }

  // 4. Lossless original `.eml`/`.msg` archive section.
  builder.push_divider();
  builder.push_heading(2, &[YjsTextSegment::plain("Original message")]);
  builder.push_file_with_embed(
    &input.original_blob_key,
    &input.original_filename,
    &input.original_mime,
    input.original_size,
    false,
    Some("email"),
  );

  builder.encode()
}

fn push_email_blocks_to_yjs(
  builder: &mut YjsDocumentBuilder,
  blocks: &[EmailBlock],
  inline_image_blobs: &BTreeMap<String, String>,
  list_depth: usize,
  emitted: &mut usize,
) {
  let mut deferred_non_list = Vec::new();
  push_email_blocks_to_yjs_inner(
    builder,
    blocks,
    inline_image_blobs,
    list_depth,
    emitted,
    &mut deferred_non_list,
  );
  // Safety net if a caller invoked at non-zero `list_depth` directly.
  for child in deferred_non_list {
    let mut nested_deferred = Vec::new();
    push_email_blocks_to_yjs_inner(
      builder,
      std::slice::from_ref(child),
      inline_image_blobs,
      0,
      emitted,
      &mut nested_deferred,
    );
  }
}

fn push_email_blocks_to_yjs_inner<'a>(
  builder: &mut YjsDocumentBuilder,
  blocks: &'a [EmailBlock],
  inline_image_blobs: &BTreeMap<String, String>,
  list_depth: usize,
  emitted: &mut usize,
  deferred_non_list: &mut Vec<&'a EmailBlock>,
) {
  for block in blocks {
    if *emitted >= super::MAX_EMAIL_TOTAL_BLOCKS {
      break;
    }
    match block {
      EmailBlock::Heading { level, text } => {
        let segs = inlines_to_yjs(text);
        if !segs.is_empty() {
          *emitted += 1;
          builder.push_heading((*level).clamp(1, 6), &segs);
        }
      }
      EmailBlock::Paragraph { text } => {
        let segs = inlines_to_yjs(text);
        if !segs.is_empty() {
          *emitted += 1;
          builder.push_paragraph(&segs);
        }
      }
      EmailBlock::Quote { text } => {
        let segs = inlines_to_yjs(text);
        if !segs.is_empty() {
          *emitted += 1;
          builder.push_quote(&segs);
        }
      }
      EmailBlock::List { ordered, items } => {
        for item in items {
          if *emitted >= super::MAX_EMAIL_TOTAL_BLOCKS {
            break;
          }
          let segs = inlines_to_yjs(&item.text);
          let has_nested_list = item.children.iter().any(|c| matches!(c, EmailBlock::List { .. }));
          if !segs.is_empty() || has_nested_list {
            *emitted += 1;
            let label = if segs.is_empty() {
              vec![YjsTextSegment::plain("")]
            } else {
              segs
            };
            builder.push_list_item(&label, *ordered, list_depth.min(6), None);
          }
          // Emit nested lists first and defer non-list blocks until the
          // top-level list closes (`list_depth == 0`) so `builder.list_parent_ids`
          // stays intact for sibling items at every depth.
          for child in &item.children {
            if matches!(child, EmailBlock::List { .. }) {
              push_email_blocks_to_yjs_inner(
                builder,
                std::slice::from_ref(child),
                inline_image_blobs,
                list_depth + 1,
                emitted,
                deferred_non_list,
              );
            } else {
              deferred_non_list.push(child);
            }
          }
        }
        if list_depth == 0 && !deferred_non_list.is_empty() {
          let pending = std::mem::take(deferred_non_list);
          for child in pending {
            push_email_blocks_to_yjs_inner(
              builder,
              std::slice::from_ref(child),
              inline_image_blobs,
              0,
              emitted,
              deferred_non_list,
            );
          }
        }
      }
      EmailBlock::Code { language, text } => {
        *emitted += 1;
        builder.push_code(language.as_deref().unwrap_or(""), text);
      }
      EmailBlock::Table { rows, header_rows } => {
        let remaining = super::MAX_EMAIL_TOTAL_BLOCKS.saturating_sub(*emitted);
        let yjs_rows: Vec<Vec<Vec<YjsTextSegment>>> = rows
          .iter()
          .take(remaining)
          .map(|row| {
            row
              .iter()
              .take(MAX_PREVIEW_TABLE_COLUMNS)
              .map(|cell| inlines_to_yjs(cell))
              .collect()
          })
          .collect();
        if !yjs_rows.is_empty() {
          *emitted += yjs_rows.len();
          builder.push_table_with_header_rows(&yjs_rows, (*header_rows).min(yjs_rows.len()));
        }
      }
      EmailBlock::InlineImage { content_id, alt } => {
        if let Some(blob_key) = inline_image_blobs.get(content_id) {
          *emitted += 1;
          builder.push_image(blob_key, alt);
        }
      }
      EmailBlock::Divider => {
        *emitted += 1;
        builder.push_divider();
      }
    }
  }
}

fn inlines_to_yjs(inlines: &[EmailInline]) -> Vec<YjsTextSegment> {
  inlines
    .iter()
    .filter(|i| !i.text.is_empty())
    .map(EmailInline::to_yjs)
    .collect()
}

pub(crate) fn format_address_list(addrs: &[EmailAddress]) -> String {
  addrs.iter().map(EmailAddress::display).collect::<Vec<_>>().join(", ")
}

/// Assemble deterministic bounded full-text search content for `blobs.extracted_search_text`
/// (capped at PostgreSQL's 64 KiB `chk_blobs_extracted_search_text_size` limit
/// and NUL-free), prioritizing headers and attachment filenames before body prose.
pub(crate) fn build_email_search_text(parsed: &ParsedEmail) -> String {
  let mut out = String::new();
  if !parsed.subject.trim().is_empty() {
    append_bounded(&mut out, &parsed.subject);
  }
  if !parsed.from.is_empty() {
    append_bounded(&mut out, &format!("From: {}", format_address_list(&parsed.from)));
  }
  if !parsed.to.is_empty() {
    append_bounded(&mut out, &format!("To: {}", format_address_list(&parsed.to)));
  }
  if !parsed.cc.is_empty() {
    append_bounded(&mut out, &format!("CC: {}", format_address_list(&parsed.cc)));
  }
  if let Some(date) = parsed.date_iso.as_deref().or(parsed.date_raw.as_deref()) {
    append_bounded(&mut out, date);
  }
  // Index attachment filenames before body prose so long messages never evict
  // attachment names from the 64 KiB search budget.
  for att in &parsed.attachments {
    append_bounded(&mut out, &att.filename);
  }
  collect_blocks_text(&parsed.body_blocks, &mut out, 0);
  out
}

fn collect_blocks_text(blocks: &[EmailBlock], out: &mut String, depth: usize) {
  if depth >= MAX_PREVIEW_RECURSION_DEPTH || out.len() >= MAX_EMAIL_SEARCH_TEXT_BYTES {
    return;
  }
  for block in blocks {
    if out.len() >= MAX_EMAIL_SEARCH_TEXT_BYTES {
      break;
    }
    match block {
      EmailBlock::Heading { text, .. } | EmailBlock::Paragraph { text } | EmailBlock::Quote { text } => {
        push_inlines_text(text, out);
      }
      EmailBlock::List { items, .. } => {
        for item in items {
          push_inlines_text(&item.text, out);
          collect_blocks_text(&item.children, out, depth + 1);
        }
      }
      EmailBlock::Code { text, .. } => {
        append_bounded(out, text);
      }
      EmailBlock::Table { rows, .. } => {
        for row in rows {
          for cell in row {
            push_inlines_text(cell, out);
          }
        }
      }
      EmailBlock::InlineImage { alt, .. } => {
        append_bounded(out, alt);
      }
      EmailBlock::Divider => {}
    }
  }
}

fn push_inlines_text(inlines: &[EmailInline], out: &mut String) {
  let mut line = String::new();
  for seg in inlines {
    line.push_str(&seg.text);
  }
  append_bounded(out, &line);
}

fn append_bounded(out: &mut String, text: &str) {
  let clean: String = text.chars().filter(|&c| c != '\0').collect();
  let trimmed = clean.trim();
  if trimmed.is_empty() || out.len() >= MAX_EMAIL_SEARCH_TEXT_BYTES {
    return;
  }
  if !out.is_empty() {
    if out.len() + 1 >= MAX_EMAIL_SEARCH_TEXT_BYTES {
      return;
    }
    out.push('\n');
  }
  let remaining = MAX_EMAIL_SEARCH_TEXT_BYTES.saturating_sub(out.len());
  if trimmed.len() <= remaining {
    out.push_str(trimmed);
  } else {
    let mut cut = remaining;
    while cut > 0 && !trimmed.is_char_boundary(cut) {
      cut -= 1;
    }
    out.push_str(&trimmed[..cut]);
  }
}
