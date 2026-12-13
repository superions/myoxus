// SPDX-FileCopyrightText: 2026 Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Bounded, zero-mutation read-only preview for PowerPoint attachment blobs
//! (`.pptx`, `.potx`, `.ppsx`, `.ppt`, `.pot`, `.pps`).

use base64::Engine as _;
use deckcraft_model::{Presentation, Shape, ShapeKind, Slide};
use serde::Serialize;
use tracing::instrument;

use crate::docx::ConversionWarning;
use crate::pptx::import::{PptxImportError, derive_presentation_title, parse_presentation_bytes};
use crate::pptx::raster::{register_approved_fonts, render_slide_fit_webp};

const MAX_PREVIEW_SLIDES: usize = 24;
const PREVIEW_THUMBNAIL_WIDTH: u32 = 800;
const MAX_PREVIEW_IMAGE_BYTES: usize = 4 * 1024 * 1024;
const MAX_EXCERPT_LINES_PER_SLIDE: usize = 8;
const MAX_EXCERPT_LINE_CHARS: usize = 240;
const MAX_NOTES_CHARS: usize = 1200;
const MAX_GROUP_WALK_DEPTH: usize = 16;

/// One rendered slide card inside a bounded presentation attachment preview.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PptxPreviewSlide {
  pub index: usize,
  pub title: String,
  pub hidden: bool,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub thumbnail_data_uri: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub notes: Option<String>,
  pub text_excerpt: Vec<String>,
}

/// Bounded read-only presentation preview payload returned by `POST .../docs/pptx-preview`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PptxPreview {
  pub title: String,
  pub format: &'static str,
  pub slide_count: usize,
  pub slides: Vec<PptxPreviewSlide>,
  pub warnings: Vec<ConversionWarning>,
  pub truncated: bool,
  pub best_effort: bool,
}

/// Short uppercase format label for a PowerPoint filename.
pub fn presentation_format_label(filename: &str) -> &'static str {
  let lower = filename.trim().to_ascii_lowercase();
  if lower.ends_with(".potx") {
    "POTX"
  } else if lower.ends_with(".ppsx") {
    "PPSX"
  } else if lower.ends_with(".ppt") {
    "PPT"
  } else if lower.ends_with(".pot") {
    "POT"
  } else if lower.ends_with(".pps") {
    "PPS"
  } else {
    "PPTX"
  }
}

fn clean_excerpt_text(raw: &str, max_chars: usize) -> String {
  let collapsed = raw
    .chars()
    .map(|c| if c.is_control() { ' ' } else { c })
    .collect::<String>();
  let trimmed = collapsed.split_whitespace().collect::<Vec<_>>().join(" ");
  let mut out: String = trimmed.chars().take(max_chars).collect();
  if trimmed.chars().count() > max_chars {
    out.push('…');
  }
  out
}

fn collect_shape_excerpt_lines(shapes: &[Shape], out: &mut Vec<String>, depth: usize) {
  if depth > MAX_GROUP_WALK_DEPTH || out.len() >= MAX_EXCERPT_LINES_PER_SLIDE {
    return;
  }
  for shape in shapes {
    if out.len() >= MAX_EXCERPT_LINES_PER_SLIDE {
      break;
    }
    if shape.hidden {
      continue;
    }
    if let Some(body) = &shape.text {
      for para in &body.paragraphs {
        if out.len() >= MAX_EXCERPT_LINES_PER_SLIDE {
          break;
        }
        let line = clean_excerpt_text(&para.text(), MAX_EXCERPT_LINE_CHARS);
        if !line.is_empty() && !out.iter().any(|existing| existing == &line) {
          out.push(line);
        }
      }
    }
    match &shape.kind {
      ShapeKind::Group { children, .. } => {
        collect_shape_excerpt_lines(children, out, depth + 1);
      }
      ShapeKind::Table(table) => {
        for row in &table.rows {
          if out.len() >= MAX_EXCERPT_LINES_PER_SLIDE {
            break;
          }
          let row_text = row
            .cells
            .iter()
            .map(|c| clean_excerpt_text(&c.text.text(), 80))
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
          let line = clean_excerpt_text(&row_text, MAX_EXCERPT_LINE_CHARS);
          if !line.is_empty() && !out.iter().any(|existing| existing == &line) {
            out.push(line);
          }
        }
      }
      _ => {}
    }
  }
}

fn build_slide_preview(
  pres: &Presentation,
  slide: &Slide,
  slide_idx: usize,
  remaining_image_bytes: &mut usize,
  truncated: &mut bool,
) -> PptxPreviewSlide {
  let title = clean_excerpt_text(&slide.title(), 160);
  let notes_clean = clean_excerpt_text(&slide.notes.text(), MAX_NOTES_CHARS);
  let notes = (!notes_clean.is_empty()).then_some(notes_clean);
  let mut text_excerpt = Vec::new();
  collect_shape_excerpt_lines(&slide.shapes, &mut text_excerpt, 0);
  // Drop duplicate slide title from excerpt body when it is already shown as the card heading.
  if !title.is_empty() {
    text_excerpt.retain(|line| line != &title);
  }

  let thumbnail_data_uri = if *remaining_image_bytes > 0 {
    match render_slide_fit_webp(pres, slide_idx, PREVIEW_THUMBNAIL_WIDTH) {
      Ok(rendered) if rendered.bytes.len() <= *remaining_image_bytes => {
        *remaining_image_bytes = remaining_image_bytes.saturating_sub(rendered.bytes.len());
        let encoded = base64::engine::general_purpose::STANDARD.encode(&rendered.bytes);
        Some(format!("data:image/webp;base64,{encoded}"))
      }
      Ok(_) => {
        *remaining_image_bytes = 0;
        *truncated = true;
        None
      }
      Err(_) => None,
    }
  } else {
    *truncated = true;
    None
  };

  PptxPreviewSlide {
    index: slide_idx + 1,
    title,
    hidden: slide.hidden,
    thumbnail_data_uri,
    notes,
    text_excerpt,
  }
}

/// Builds a bounded, zero-mutation read-only preview of a PowerPoint attachment blob.
#[instrument(skip(bytes, approved_fonts), fields(filename, byte_len = bytes.len()))]
pub fn prepare_pptx_preview(
  bytes: &[u8],
  filename: &str,
  approved_fonts: &[Vec<u8>],
) -> Result<PptxPreview, PptxImportError> {
  let pres = parse_presentation_bytes(bytes)?;
  if !approved_fonts.is_empty() {
    register_approved_fonts(approved_fonts);
  }

  let slide_count = pres.slides.len();
  let mut truncated = slide_count > MAX_PREVIEW_SLIDES;
  let visible_count = slide_count.min(MAX_PREVIEW_SLIDES);
  let mut remaining_image_bytes = MAX_PREVIEW_IMAGE_BYTES;
  let mut slides = Vec::with_capacity(visible_count);

  for (idx, slide) in pres.slides.iter().take(visible_count).enumerate() {
    slides.push(build_slide_preview(
      &pres,
      slide,
      idx,
      &mut remaining_image_bytes,
      &mut truncated,
    ));
  }

  Ok(PptxPreview {
    title: derive_presentation_title(&pres, filename),
    format: presentation_format_label(filename),
    slide_count,
    slides,
    warnings: Vec::new(),
    truncated,
    best_effort: true,
  })
}
