// SPDX-FileCopyrightText: 2026 Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Bounded, zero-mutation structured Office attachment preview projection.
//!
//! Decodes `.docx`, `.doc`, `.odt`, `.fodt`, or `.rtf` bytes in memory through
//! the shared `craft-wordmodel` -> Yjs -> `PublicDocIr` pipeline without
//! persisting any document or workspace blob, returning theme-agnostic JSON
//! with sanitized inline `data:image/svg+xml;base64,...` vectors and strict
//! block/media/link budgets.

use std::collections::BTreeMap;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use myoxus_public_render::ir::{Block, InlineText, PublicListKind};
use serde::Serialize;
use uuid::Uuid;

use super::{
  Asset, ConversionWarning, ImportError, OfficeDocumentLimits, OfficeImportFormat, PreviewVisuals,
  prepare_office_with_limits,
};

/// Maximum structured blocks (including list items and table rows) emitted in one read-only preview.
pub const MAX_PREVIEW_BLOCKS: usize = 200;
/// Maximum cumulative inline `data:` URI bytes across all images in one preview.
pub const MAX_PREVIEW_MEDIA_BYTES: usize = 4 * 1024 * 1024;
/// Maximum raw normalized bytes for any single preview image.
pub const MAX_SINGLE_PREVIEW_IMAGE_BYTES: usize = 1024 * 1024;
/// Maximum cumulative UTF-8 text bytes emitted across all preview blocks and cells.
pub const MAX_PREVIEW_TEXT_BYTES: usize = 512 * 1024;
/// Maximum columns emitted per table row in preview output.
pub const MAX_PREVIEW_TABLE_COLUMNS: usize = 32;

fn is_false(value: &bool) -> bool {
  !*value
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficePreviewDocument {
  pub title: String,
  pub format: &'static str,
  pub blocks: Vec<OfficePreviewBlock>,
  pub footnotes: Vec<OfficePreviewFootnote>,
  pub warnings: Vec<ConversionWarning>,
  pub truncated: bool,
  pub best_effort: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficePreviewInline {
  pub text: String,
  #[serde(skip_serializing_if = "is_false")]
  pub bold: bool,
  #[serde(skip_serializing_if = "is_false")]
  pub italic: bool,
  #[serde(skip_serializing_if = "is_false")]
  pub strike: bool,
  #[serde(skip_serializing_if = "is_false")]
  pub code: bool,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub link: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub footnote_label: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficePreviewListItem {
  pub text: Vec<OfficePreviewInline>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub checked: Option<bool>,
  #[serde(skip_serializing_if = "Vec::is_empty")]
  pub children: Vec<OfficePreviewBlock>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficePreviewFootnote {
  pub label: String,
  pub blocks: Vec<OfficePreviewBlock>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum OfficePreviewBlock {
  Heading {
    level: u8,
    text: Vec<OfficePreviewInline>,
  },
  Paragraph {
    text: Vec<OfficePreviewInline>,
  },
  List {
    list_kind: &'static str,
    items: Vec<OfficePreviewListItem>,
  },
  Quote {
    text: Vec<OfficePreviewInline>,
  },
  Callout {
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    text: Vec<OfficePreviewInline>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    children: Vec<OfficePreviewBlock>,
  },
  Code {
    #[serde(skip_serializing_if = "Option::is_none")]
    language: Option<String>,
    text: String,
  },
  Table {
    rows: Vec<Vec<Vec<OfficePreviewInline>>>,
    header_rows: usize,
  },
  Image {
    data_uri: String,
    mime: String,
    alt: String,
  },
  Divider,
  Bookmark {
    url: String,
    title: String,
  },
}

struct PreviewProjector {
  assets: BTreeMap<String, Asset>,
  warnings: BTreeMap<&'static str, usize>,
  emitted_blocks: usize,
  used_media_bytes: usize,
  used_text_bytes: usize,
  truncated: bool,
}

impl PreviewProjector {
  fn new(assets: Vec<Asset>, initial_warnings: Vec<ConversionWarning>) -> Self {
    let assets_map = assets.into_iter().map(|asset| (asset.key.clone(), asset)).collect();
    let mut warnings = BTreeMap::new();
    for warning in initial_warnings {
      *warnings.entry(warning.code).or_default() += warning.count;
    }
    Self {
      assets: assets_map,
      warnings,
      emitted_blocks: 0,
      used_media_bytes: 0,
      used_text_bytes: 0,
      truncated: false,
    }
  }

  fn warn(&mut self, code: &'static str) {
    *self.warnings.entry(code).or_default() += 1;
  }

  fn take_block_slot(&mut self) -> bool {
    if self.emitted_blocks >= MAX_PREVIEW_BLOCKS || self.used_text_bytes >= MAX_PREVIEW_TEXT_BYTES {
      self.truncated = true;
      return false;
    }
    self.emitted_blocks += 1;
    true
  }

  fn take_text_slice(&mut self, raw: &str) -> String {
    if raw.is_empty() {
      return String::new();
    }
    let remaining = MAX_PREVIEW_TEXT_BYTES.saturating_sub(self.used_text_bytes);
    if remaining == 0 {
      self.truncated = true;
      return String::new();
    }
    if raw.len() <= remaining {
      self.used_text_bytes += raw.len();
      return raw.to_string();
    }
    self.truncated = true;
    let mut end = remaining;
    while end > 0 && !raw.is_char_boundary(end) {
      end -= 1;
    }
    // Saturate the budget on truncation so subsequent runs/blocks stop cleanly
    // instead of stitching trailing ASCII fragments after a skipped multibyte char.
    self.used_text_bytes = MAX_PREVIEW_TEXT_BYTES;
    raw[..end].to_string()
  }

  fn charge_metadata_bytes(&mut self, len: usize) -> bool {
    if len == 0 {
      return true;
    }
    let remaining = MAX_PREVIEW_TEXT_BYTES.saturating_sub(self.used_text_bytes);
    if len > remaining {
      self.truncated = true;
      self.used_text_bytes = MAX_PREVIEW_TEXT_BYTES;
      return false;
    }
    self.used_text_bytes += len;
    true
  }

  fn resolve_note_label(
    number: Option<u32>,
    placement: Option<yjs::footnote::FootnotePlacement>,
    number_style: yjs::footnote::EndnoteNumberStyle,
    raw_label: &str,
  ) -> Option<String> {
    if let Some(n) = number {
      return Some(match placement {
        Some(p) => yjs::footnote::format_inline_marker(p, n, number_style),
        None => n.to_string(),
      });
    }
    let trimmed = raw_label.trim();
    if trimmed.is_empty() || trimmed.starts_with("word-note-") {
      None
    } else {
      Some(trimmed.to_string())
    }
  }

  fn project_inlines(&mut self, inlines: &[InlineText]) -> Vec<OfficePreviewInline> {
    let mut out = Vec::with_capacity(inlines.len());
    for inline in inlines {
      if self.used_text_bytes >= MAX_PREVIEW_TEXT_BYTES {
        self.truncated = true;
        break;
      }
      let link = match inline.link.as_deref() {
        Some(raw) if raw.trim().starts_with("?blockIds=") || raw.trim().starts_with('#') => None,
        Some(raw) => match sanitize_preview_link(raw) {
          Some(safe) if self.charge_metadata_bytes(safe.len()) => Some(safe),
          Some(_) => None,
          None => {
            self.warn("unsafe_link_stripped");
            None
          }
        },
        None => None,
      };
      let footnote_label = inline
        .local_footnote
        .as_ref()
        .and_then(|marker| {
          Self::resolve_note_label(marker.number, marker.placement, marker.number_style, &marker.label)
        })
        .filter(|label| self.charge_metadata_bytes(label.len()));
      // When a footnote marker is present, `inline.text` carries the rendered "[1]"
      // placeholder; clear it so the client renders a single superscript marker.
      let text = if footnote_label.is_some() {
        String::new()
      } else {
        self.take_text_slice(&inline.text)
      };
      if text.is_empty() && footnote_label.is_none() {
        continue;
      }
      out.push(OfficePreviewInline {
        text,
        bold: inline.bold,
        italic: inline.italic,
        strike: inline.strike,
        code: inline.code,
        link,
        footnote_label,
      });
    }
    out
  }

  fn project_blocks(
    &mut self,
    blocks: &[Block],
    footnotes: Option<&mut Vec<OfficePreviewFootnote>>,
  ) -> Vec<OfficePreviewBlock> {
    let mut footnotes = footnotes;
    let mut out = Vec::new();
    for block in blocks {
      match block {
        Block::FootnoteDefinition {
          label,
          number,
          placement,
          number_style,
          children,
          ..
        } => {
          if let Some(fn_out) = footnotes.as_deref_mut() {
            if self.emitted_blocks >= MAX_PREVIEW_BLOCKS || self.used_text_bytes >= MAX_PREVIEW_TEXT_BYTES {
              self.truncated = true;
              break;
            }
            let fn_blocks = self.project_blocks(children, None);
            if !fn_blocks.is_empty() {
              let resolved_label = Self::resolve_note_label(*number, *placement, *number_style, label)
                .unwrap_or_else(|| (fn_out.len() + 1).to_string());
              fn_out.push(OfficePreviewFootnote {
                label: resolved_label,
                blocks: fn_blocks,
              });
            }
          }
        }
        other => {
          if !self.take_block_slot() {
            break;
          }
          if let Some(projected) = self.project_single_block(other) {
            out.push(projected);
          } else {
            // Refund slot for empty/skipped blocks so leading blank paragraphs never exhaust the cap.
            self.emitted_blocks = self.emitted_blocks.saturating_sub(1);
          }
        }
      }
    }
    out
  }

  fn project_single_block(&mut self, block: &Block) -> Option<OfficePreviewBlock> {
    match block {
      Block::Heading { level, text, .. } => {
        let projected = self.project_inlines(text);
        if projected.is_empty() {
          None
        } else {
          Some(OfficePreviewBlock::Heading {
            level: (*level).clamp(1, 6),
            text: projected,
          })
        }
      }
      Block::Paragraph { text, .. } => {
        let projected = self.project_inlines(text);
        if projected.is_empty() {
          None
        } else {
          Some(OfficePreviewBlock::Paragraph { text: projected })
        }
      }
      Block::Quote { text, .. } => {
        let projected = self.project_inlines(text);
        if projected.is_empty() {
          None
        } else {
          Some(OfficePreviewBlock::Quote { text: projected })
        }
      }
      Block::List { list, .. } => {
        let list_kind = match list.kind {
          PublicListKind::Bulleted => "bulleted",
          PublicListKind::Numbered => "numbered",
          PublicListKind::Todo => "todo",
        };
        let mut items = Vec::with_capacity(list.items.len().min(MAX_PREVIEW_BLOCKS));
        for (idx, item) in list.items.iter().enumerate() {
          // The list container already took 1 slot; charge each additional item against MAX_PREVIEW_BLOCKS.
          if idx > 0 && !self.take_block_slot() {
            break;
          }
          let text = self.project_inlines(&item.text);
          let children = self.project_blocks(&item.children, None);
          if text.is_empty() && children.is_empty() && self.used_text_bytes >= MAX_PREVIEW_TEXT_BYTES {
            break;
          }
          items.push(OfficePreviewListItem {
            text,
            checked: item.todo_checked,
            children,
          });
        }
        if items.is_empty() {
          None
        } else {
          Some(OfficePreviewBlock::List { list_kind, items })
        }
      }
      Block::Callout {
        title, text, children, ..
      } => {
        let title = title
          .as_deref()
          .filter(|t| !t.trim().is_empty())
          .map(|t| self.take_text_slice(t))
          .filter(|t| !t.is_empty());
        let text = self.project_inlines(text);
        let children = self.project_blocks(children, None);
        if title.is_none() && text.is_empty() && children.is_empty() {
          None
        } else {
          Some(OfficePreviewBlock::Callout { title, text, children })
        }
      }
      Block::Code { language, text, .. } => {
        let text = self.take_text_slice(text);
        if text.is_empty() {
          None
        } else {
          Some(OfficePreviewBlock::Code {
            language: language.clone().filter(|lang| !lang.trim().is_empty()),
            text,
          })
        }
      }
      Block::Mermaid { source, .. } => {
        let text = self.take_text_slice(source);
        if text.is_empty() {
          None
        } else {
          Some(OfficePreviewBlock::Code {
            language: Some("mermaid".into()),
            text,
          })
        }
      }
      Block::Table { rows, header_rows, .. } => {
        let mut projected_rows: Vec<Vec<Vec<OfficePreviewInline>>> = Vec::new();
        for (idx, row) in rows.iter().enumerate() {
          // The table container already took 1 slot; charge each additional row against MAX_PREVIEW_BLOCKS.
          if idx > 0 && !self.take_block_slot() {
            break;
          }
          if row.len() > MAX_PREVIEW_TABLE_COLUMNS {
            self.truncated = true;
          }
          let cells = row
            .iter()
            .take(MAX_PREVIEW_TABLE_COLUMNS)
            .map(|cell| self.project_inlines(cell))
            .collect();
          projected_rows.push(cells);
        }
        if projected_rows.is_empty() {
          None
        } else {
          Some(OfficePreviewBlock::Table {
            rows: projected_rows,
            header_rows: header_rows.unwrap_or(1),
          })
        }
      }
      Block::Image { asset, .. } => self.project_image(&asset.source, &asset.alt),
      Block::Divider { .. } => Some(OfficePreviewBlock::Divider),
      Block::BookmarkCard { url, title, .. } => match sanitize_preview_link(url) {
        Some(safe_url) => {
          if !self.charge_metadata_bytes(safe_url.len()) {
            return None;
          }
          let display = if title.trim().is_empty() {
            safe_url.clone()
          } else {
            self.take_text_slice(title)
          };
          Some(OfficePreviewBlock::Bookmark {
            url: safe_url,
            title: display,
          })
        }
        None => {
          self.warn("unsafe_link_stripped");
          None
        }
      },
      Block::FootnoteDefinition { .. }
      | Block::Bpmn { .. }
      | Block::Attachment { .. }
      | Block::EmbedSyncedDoc { .. }
      | Block::DocumentIndex { .. }
      | Block::Event { .. }
      | Block::TableOfContents { .. }
      | Block::TablePlaceholder { .. }
      | Block::OpaqueReference { .. }
      | Block::UnsupportedBlock { .. } => None,
    }
  }

  fn project_image(&mut self, source_key: &str, alt: &str) -> Option<OfficePreviewBlock> {
    let asset = self.assets.get(source_key)?;
    if !matches!(
      asset.mime,
      "image/svg+xml" | "image/png" | "image/jpeg" | "image/webp" | "image/gif"
    ) {
      return None;
    }
    if asset.bytes.len() > MAX_SINGLE_PREVIEW_IMAGE_BYTES {
      self.truncated = true;
      self.warn("preview_media_truncated");
      return None;
    }
    let data_uri = format!("data:{};base64,{}", asset.mime, STANDARD.encode(&asset.bytes));
    if self.used_media_bytes.saturating_add(data_uri.len()) > MAX_PREVIEW_MEDIA_BYTES {
      self.truncated = true;
      self.warn("preview_media_truncated");
      return None;
    }
    self.used_media_bytes += data_uri.len();
    let mime = asset.mime.to_string();
    let alt = self.take_text_slice(alt);
    Some(OfficePreviewBlock::Image { data_uri, mime, alt })
  }
}

/// Upper byte length bound for a single preview hyperlink destination.
const MAX_PREVIEW_LINK_BYTES: usize = 4096;

/// Allow only `http:`, `https:`, and `mailto:` destinations in preview links.
pub fn sanitize_preview_link(raw: &str) -> Option<String> {
  let trimmed = raw.trim();
  if trimmed.is_empty() || trimmed.len() > MAX_PREVIEW_LINK_BYTES || trimmed.chars().any(|c| c.is_control()) {
    return None;
  }
  let parsed = url::Url::parse(trimmed).ok()?;
  match parsed.scheme() {
    "http" | "https" | "mailto" => Some(parsed.to_string()),
    _ => None,
  }
}

fn format_label(format: OfficeImportFormat) -> &'static str {
  match format {
    OfficeImportFormat::Docx => "docx",
    OfficeImportFormat::Doc => "doc",
    OfficeImportFormat::Odt => "odt",
    OfficeImportFormat::Fodt => "fodt",
    OfficeImportFormat::Rtf => "rtf",
  }
}

/// Project an Office attachment into a bounded, zero-mutation
/// [`OfficePreviewDocument`] strictly in memory.
pub fn prepare_office_preview(
  bytes: &[u8],
  filename: &str,
  password: Option<&str>,
  visuals: Option<&PreviewVisuals>,
) -> Result<OfficePreviewDocument, ImportError> {
  let prepared = prepare_office_with_limits(bytes, filename, password, visuals, OfficeDocumentLimits::PREVIEW)?;
  let format = prepared.format;
  let ir = crate::doc::content_projection::project_snapshot_for_export(
    Uuid::nil(),
    Uuid::nil(),
    &prepared.title,
    &prepared.snapshot,
  )
  .map_err(|_| ImportError::Conversion)?;

  let mut projector = PreviewProjector::new(prepared.assets, prepared.warnings);
  let mut footnotes = Vec::new();
  let blocks = projector.project_blocks(&ir.document.blocks, Some(&mut footnotes));
  let warnings = projector
    .warnings
    .into_iter()
    .map(|(code, count)| ConversionWarning { code, count })
    .collect();

  if blocks.is_empty() && footnotes.is_empty() {
    return Err(ImportError::Empty);
  }

  Ok(OfficePreviewDocument {
    title: prepared.title,
    format: format_label(format),
    blocks,
    footnotes,
    warnings,
    truncated: projector.truncated,
    best_effort: true,
  })
}

#[cfg(test)]
mod tests {
  use std::sync::Arc;

  use wordcraft_doc::{CharProps, Document, InlineObject, Paragraph, para_block};

  use super::*;

  #[test]
  fn preview_preserves_sanitized_svg_vectors_and_strips_unsafe_links() {
    let mut doc = Document::new();
    doc.core.title = "Preview Fixture".into();

    let mut p = Paragraph::with_text("Visit safe and unsafe ", CharProps::default());
    p.runs = vec![
      wordcraft_doc::Run {
        len: 10,
        props: CharProps {
          link: Some("https://example.org/docs".into()),
          bold: Some(true),
          ..Default::default()
        },
      },
      wordcraft_doc::Run {
        len: p.text.len() - 10,
        props: CharProps {
          link: Some("javascript:alert(1)".into()),
          ..Default::default()
        },
      },
    ];

    let mut img_para = Paragraph::new();
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="80" height="40" viewBox="0 0 80 40"><script>alert(1)</script><rect x="2" y="2" width="76" height="36" fill="#16a34a"/></svg>"##;
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(4, 4, image::Rgb([1, 2, 3]))
      .write_to(&mut png, image::ImageFormat::Png)
      .unwrap();
    let png_key = "media/image1.png".to_string();
    let svg_key = "media/image1.svg".to_string();
    doc.media.insert(png_key.clone(), Arc::new(png.into_inner()));
    doc.media.insert(svg_key.clone(), Arc::new(svg.to_vec()));
    doc.svg_images.insert(png_key.clone(), svg_key);
    img_para
      .insert_object(
        0,
        InlineObject::Image {
          media: png_key,
          w: 80.0,
          h: 40.0,
          alt: "Vector chart".into(),
          crop: [0.0; 4],
          float: Default::default(),
          fx: Default::default(),
          ole: None,
        },
        &CharProps::default(),
      )
      .unwrap();

    doc.body = vec![para_block(p), para_block(img_para)];
    let bytes = wordcraft_docx::write(&doc).unwrap();
    let preview = prepare_office_preview(&bytes, "preview.docx", None, None).expect("preview docx");

    assert_eq!(preview.format, "docx");
    assert_eq!(preview.title, "Preview Fixture");
    assert!(!preview.truncated);

    // Safe link kept, javascript: link stripped.
    let links: Vec<Option<&str>> = preview
      .blocks
      .iter()
      .filter_map(|b| match b {
        OfficePreviewBlock::Paragraph { text } => Some(text),
        _ => None,
      })
      .flatten()
      .map(|i| i.link.as_deref())
      .collect();
    assert!(links.contains(&Some("https://example.org/docs")));
    assert!(!links.iter().any(|l| l.is_some_and(|u| u.starts_with("javascript:"))));

    // Vector SVG preserved as sanitized data:image/svg+xml;base64,...
    let image_block = preview.blocks.iter().find_map(|b| match b {
      OfficePreviewBlock::Image { data_uri, mime, alt } => Some((data_uri, mime, alt)),
      _ => None,
    });
    let (data_uri, mime, alt) = image_block.expect("SVG image block");
    assert_eq!(mime, "image/svg+xml");
    assert_eq!(alt, "Vector chart");
    assert!(data_uri.starts_with("data:image/svg+xml;base64,"));
    let decoded = STANDARD
      .decode(data_uri.trim_start_matches("data:image/svg+xml;base64,"))
      .unwrap();
    let decoded_str = std::str::from_utf8(&decoded).unwrap();
    assert!(decoded_str.contains("<svg"));
    assert!(!decoded_str.contains("<script"));
  }

  #[test]
  fn preview_caps_oversized_block_count_and_sets_truncated_true() {
    let mut doc = Document::new();
    doc.core.title = "Large Report".into();
    doc.body = (0..260)
      .map(|i| {
        para_block(Paragraph::with_text(
          &format!("Paragraph line {i}"),
          CharProps::default(),
        ))
      })
      .collect();
    let bytes = wordcraft_docx::write(&doc).unwrap();
    let preview = prepare_office_preview(&bytes, "large.docx", None, None).expect("preview large");

    assert!(
      preview.truncated,
      "documents above MAX_PREVIEW_BLOCKS must set truncated=true"
    );
    assert_eq!(preview.blocks.len(), MAX_PREVIEW_BLOCKS);
  }

  #[test]
  fn sanitize_preview_link_allows_only_http_https_mailto() {
    assert_eq!(
      sanitize_preview_link("https://example.invalid/docs"),
      Some("https://example.invalid/docs".into())
    );
    assert_eq!(
      sanitize_preview_link("mailto:hello@example.invalid"),
      Some("mailto:hello@example.invalid".into())
    );
    assert_eq!(sanitize_preview_link("javascript:alert(1)"), None);
    assert_eq!(sanitize_preview_link("data:text/html,<script>"), None);
    assert_eq!(sanitize_preview_link("file:///etc/passwd"), None);
  }

  #[test]
  fn preview_uses_numeric_footnote_labels_and_does_not_waste_slots_on_empty_paragraphs() {
    let mut doc = Document::new();
    doc.core.title = "Notes Preview".into();

    // 250 empty paragraphs followed by one real paragraph with a footnote.
    let mut body: Vec<_> = (0..250).map(|_| para_block(Paragraph::new())).collect();
    let mut noted = Paragraph::with_text("Body with note", CharProps::default());
    noted
      .insert_object(
        noted.text.len(),
        InlineObject::NoteRef {
          id: 1,
          kind: wordcraft_doc::para::NoteKind::Footnote,
          custom: String::new(),
        },
        &CharProps::default(),
      )
      .unwrap();
    body.push(para_block(noted));
    doc.body = body;
    doc.parts.insert(
      1,
      wordcraft_doc::Part {
        kind: wordcraft_doc::PartKind::Footnote,
        blocks: vec![para_block(Paragraph::with_text(
          "Clean note body.",
          CharProps::default(),
        ))],
        body: Default::default(),
      },
    );

    let bytes = wordcraft_docx::write(&doc).unwrap();
    let preview = prepare_office_preview(&bytes, "notes.docx", None, None).expect("preview notes");
    assert!(!preview.truncated, "empty paragraphs must not trigger truncation");
    assert_eq!(preview.footnotes.len(), 1);
    assert_eq!(preview.footnotes[0].label, "1");

    let note_run = preview
      .blocks
      .iter()
      .find_map(|b| match b {
        OfficePreviewBlock::Paragraph { text } => text.iter().find(|r| r.footnote_label.is_some()),
        _ => None,
      })
      .expect("footnote inline marker");
    assert_eq!(note_run.footnote_label.as_deref(), Some("1"));
    assert!(
      note_run.text.is_empty(),
      "footnote marker run text must be empty so superscript is not duplicated: {:?}",
      note_run.text
    );
  }

  #[test]
  fn preview_bounds_links_preserves_unknown_note_marker_and_stops_after_multibyte_truncation() {
    use myoxus_public_render::ir::{CalloutAppearance, LocalFootnoteMarker, NativeCalloutProperties};

    let huge_link = format!("https://example.org/{}", "a".repeat(5000));
    assert_eq!(sanitize_preview_link(&huge_link), None);

    let mut projector = PreviewProjector::new(Vec::new(), Vec::new());
    let mut unresolved_note = InlineText::plain("[?]");
    unresolved_note.local_footnote = Some(LocalFootnoteMarker {
      definition_id: "word-note-1".into(),
      label: "word-note-1".into(),
      reference_id: "ref-1".into(),
      resolved: false,
      placement: None,
      number_style: yjs::footnote::EndnoteNumberStyle::Decimal,
      number: None,
    });
    let runs = projector.project_inlines(&[unresolved_note]);
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].text, "[?]");
    assert_eq!(runs[0].footnote_label, None);

    // Multibyte UTF-8 truncation must saturate the text budget so subsequent ASCII runs stop.
    projector.used_text_bytes = MAX_PREVIEW_TEXT_BYTES - 2;
    let first = projector.take_text_slice("€€");
    assert!(first.is_empty());
    assert!(projector.truncated);
    assert_eq!(projector.take_text_slice("tail"), "");

    // Empty Callout must not consume a block slot.
    let mut empty_projector = PreviewProjector::new(Vec::new(), Vec::new());
    let projected = empty_projector.project_blocks(
      &[Block::Callout {
        block_id: "c1".into(),
        native_callout: NativeCalloutProperties::default(),
        title: None,
        text: Vec::new(),
        appearance: CalloutAppearance::Soft,
        children: Vec::new(),
      }],
      None,
    );
    assert!(projected.is_empty());
    assert_eq!(empty_projector.emitted_blocks, 0);
  }
}
