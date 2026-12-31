// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Server media streaming and preserved Word `Graphic` / `Image.ole` / `Group`
//! PNG preview rendering (`WD-08b-1`).
//!
//! Security guarantees:
//! - Rejects path traversal, slashes, control chars, and oversized media/graphic keys.
//! - Sniffs actual bytes (with minimum header lengths, never trusting file extensions)
//!   and rejects active/HTML/unknown formats fail-closed.
//! - Passes every SVG payload through the central `usvg`-AST sanitizer
//!   (`crate::svg_sanitizer::sanitize_svg`) so callers can stream it strictly
//!   with `Content-Security-Policy: sandbox` and `X-Content-Type-Options: nosniff`.
//! - Reuses `crate::word_doc::layout::render_page_png` with central approved
//!   fonts and pixel/DPI caps to render preserved `Graphic` / `Image.ole` / `Group`
//!   (including WMF/EMF OLE metafiles).

use std::sync::Arc;

use craft_wordmodel::para::{Float, InlineObject, OBJ};
use craft_wordmodel::section::SectionProps;
use craft_wordmodel::{Block, Document, Paragraph, Run, Settings, para_block};
use myoxus_domain::word_doc::WordDocMarkupViewMode;
use thiserror::Error;

use super::layout::{DEFAULT_PREVIEW_DPI, WordDocPreviewOptions, render_page_png};
use super::yjs_schema::{compute_embedded_ole_ref, compute_graphic_opaque_ref};
use crate::docx::shared::{SharedOfficeLimits, read_shared_ooxml_bounded};
use crate::svg_sanitizer::sanitize_svg;

const MAX_MEDIA_KEY_LEN: usize = 256;
const MAX_MEDIA_PAYLOAD_BYTES: usize = 32 * 1024 * 1024;
const MAX_GROUP_SCAN_DEPTH: usize = 16;
const MIN_PREVIEW_PT: f32 = 72.0;
const MAX_PREVIEW_PT: f32 = 1_584.0;
const SVG_SNIFF_PREFIX_BYTES: usize = 4_096;

/// Resolved media payload ready for authenticated HTTP delivery.
#[derive(Debug, Clone)]
pub struct WordDocMediaPayload {
  pub content_type: String,
  pub bytes: Vec<u8>,
  pub is_svg: bool,
}

/// Typed error returned by `WordDocument` media resolution and preview rendering.
#[derive(Debug, Error)]
pub enum WordDocMediaError {
  #[error("word document media item was not found")]
  NotFound,
  #[error("word document media item is invalid: {0}")]
  Invalid(String),
  #[error("word document media rendering failed: {0}")]
  Render(String),
}

/// Validate a safe single-segment package media key (rejecting empty keys,
/// traversal, separators, NUL, and control characters).
pub fn validate_media_key(media_key: &str) -> Result<(), WordDocMediaError> {
  if media_key.is_empty()
    || media_key.len() > MAX_MEDIA_KEY_LEN
    || media_key == "."
    || media_key == ".."
    || media_key.contains(['/', '\\', '\0'])
    || media_key.chars().any(char::is_control)
  {
    return Err(WordDocMediaError::Invalid("invalid media key".into()));
  }
  Ok(())
}

/// Validate a graphic preview identifier before acquiring render permits.
pub fn validate_graphic_id(graphic_id: &str) -> Result<(), WordDocMediaError> {
  let trimmed = graphic_id.trim();
  if trimmed.is_empty() || trimmed.len() > MAX_MEDIA_KEY_LEN || trimmed.chars().any(char::is_control) {
    return Err(WordDocMediaError::Invalid("invalid graphic identifier".into()));
  }
  Ok(())
}

/// Resolve an active-package media entry, sniffing real bytes and sanitizing
/// any SVG payload through the central `usvg` AST sanitizer.
pub fn resolve_package_media(package_bytes: &[u8], media_key: &str) -> Result<WordDocMediaPayload, WordDocMediaError> {
  validate_media_key(media_key)?;
  let doc = read_shared_ooxml_bounded(package_bytes, None, SharedOfficeLimits::IMPORT)
    .map_err(|err| WordDocMediaError::Invalid(format!("failed to read word package: {err:?}")))?;
  let raw = doc.media.get(media_key).ok_or(WordDocMediaError::NotFound)?;
  classify_and_sanitize_media(raw.as_slice())
}

/// Resolve and sanitize a raw image or SVG payload from package or workspace storage.
pub fn classify_and_sanitize_media(raw: &[u8]) -> Result<WordDocMediaPayload, WordDocMediaError> {
  if raw.is_empty() {
    return Err(WordDocMediaError::Invalid("media payload is empty".into()));
  }
  if raw.len() > MAX_MEDIA_PAYLOAD_BYTES {
    return Err(WordDocMediaError::Invalid("media payload exceeds byte limit".into()));
  }
  if let Some(mime) = sniff_safe_raster_mime(raw) {
    return Ok(WordDocMediaPayload {
      content_type: mime.to_string(),
      bytes: raw.to_vec(),
      is_svg: false,
    });
  }
  if looks_like_svg(raw) {
    let sanitized =
      sanitize_svg(raw).map_err(|err| WordDocMediaError::Invalid(format!("svg sanitization failed: {err}")))?;
    return Ok(WordDocMediaPayload {
      content_type: "image/svg+xml".to_string(),
      bytes: sanitized.bytes,
      is_svg: true,
    });
  }
  Err(WordDocMediaError::Invalid("unsupported or unsafe media format".into()))
}

fn sniff_safe_raster_mime(bytes: &[u8]) -> Option<&'static str> {
  if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
    Some("image/png")
  } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
    Some("image/jpeg")
  } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
    Some("image/gif")
  } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
    Some("image/webp")
  } else if bytes.len() >= 14 && bytes.starts_with(b"BM") {
    Some("image/bmp")
  } else if bytes.len() >= 8 && (bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*")) {
    Some("image/tiff")
  } else {
    None
  }
}

fn looks_like_svg(bytes: &[u8]) -> bool {
  let Ok(text) = std::str::from_utf8(bytes) else {
    return false;
  };
  let trimmed = text.trim_start_matches('\u{feff}').trim_start();
  let prefix_len = trimmed.len().min(SVG_SNIFF_PREFIX_BYTES);
  let head = trimmed[..trimmed.floor_char_boundary(prefix_len)].to_ascii_lowercase();
  head.contains("<svg")
    && (head.starts_with("<svg")
      || head.starts_with("<?xml")
      || head.starts_with("<!--")
      || head.starts_with("<!doctype"))
}

/// Render a PNG preview for a preserved `Graphic` (Charts, SmartArt, InkML),
/// `Image.ole`, or `Group` / Drawing Canvas matched by opaque SHA-256 reference
/// (`"sha256:<hex>"`) or direct `media` key.
pub fn render_preserved_graphic_preview(
  doc: &Document,
  graphic_id: &str,
) -> Result<WordDocMediaPayload, WordDocMediaError> {
  validate_graphic_id(graphic_id)?;
  let trimmed = graphic_id.trim();

  let Some(found) = find_preserved_object(doc, trimmed) else {
    return Err(WordDocMediaError::NotFound);
  };

  // For OLE preview images carrying a direct safe raster/SVG preview payload,
  // stream the verified image directly for crisp native fidelity. WMF/EMF
  // metafiles fall through to `render_page_png` which renders them natively.
  if let InlineObject::Image { media, .. } = &found
    && let Some(raw) = doc.media.get(media)
    && let Ok(direct) = classify_and_sanitize_media(raw.as_slice())
  {
    return Ok(direct);
  }

  let (raw_w, raw_h) = found.frame().map_or((360.0_f32, 240.0_f32), |(w, h, _)| (w, h));
  let width_pt = clamp_preview_pt(raw_w, 360.0);
  let height_pt = clamp_preview_pt(raw_h, 240.0);

  let mut inline = found;
  if let Some(float) = inline.float_mut() {
    *float = Float::default();
  }
  inline.set_size(width_pt, height_pt);

  let mut para = Paragraph::new();
  para.text.push(OBJ);
  para.runs.push(Run {
    len: OBJ.len_utf8(),
    props: Default::default(),
  });
  para.objects.push(inline);

  let mut preview_settings = Settings::default();
  preview_settings.major_font = doc.settings.major_font.clone();
  preview_settings.minor_font = doc.settings.minor_font.clone();

  let mut preview_doc = Document::default();
  preview_doc.media = doc.media.clone();
  preview_doc.styles = doc.styles.clone();
  preview_doc.numbering = doc.numbering.clone();
  preview_doc.parts = doc.parts.clone();
  preview_doc.settings = preview_settings;
  preview_doc.last_section = SectionProps {
    page_w: width_pt,
    page_h: height_pt,
    margin_left: 0.0,
    margin_right: 0.0,
    margin_top: 0.0,
    margin_bottom: 0.0,
    header: 0.0,
    footer: 0.0,
    ..SectionProps::default()
  };
  preview_doc.body = vec![para_block(para)];

  let rendered = render_page_png(
    &preview_doc,
    0,
    &WordDocPreviewOptions {
      markup_mode: WordDocMarkupViewMode::NoMarkup,
      show_comments: false,
      dpi: DEFAULT_PREVIEW_DPI,
      dark_mode: false,
    },
  )
  .map_err(|err| WordDocMediaError::Render(err.to_string()))?;

  Ok(WordDocMediaPayload {
    content_type: "image/png".to_string(),
    bytes: rendered.png_bytes,
    is_svg: false,
  })
}

fn clamp_preview_pt(val: f32, fallback: f32) -> f32 {
  if val.is_finite() && val > 0.0 {
    val.clamp(MIN_PREVIEW_PT, MAX_PREVIEW_PT)
  } else {
    fallback
  }
}

fn find_preserved_object(doc: &Document, target_id: &str) -> Option<InlineObject> {
  if let Some(obj) = scan_blocks_for_object(&doc.body, target_id, 0) {
    return Some(obj);
  }
  for part in doc.parts.values() {
    if let Some(obj) = scan_blocks_for_object(&part.blocks, target_id, 0) {
      return Some(obj);
    }
  }
  None
}

fn scan_blocks_for_object(blocks: &[Arc<Block>], target_id: &str, depth: usize) -> Option<InlineObject> {
  if depth > MAX_GROUP_SCAN_DEPTH {
    return None;
  }
  for block in blocks {
    match &**block {
      Block::Para(p) => {
        for obj in &p.objects {
          if let Some(found) = match_object(obj, target_id, 0) {
            return Some(found);
          }
        }
      }
      Block::Table(t) => {
        for row in &t.rows {
          for cell in &row.cells {
            if let Some(found) = scan_blocks_for_object(&cell.blocks, target_id, depth + 1) {
              return Some(found);
            }
          }
        }
      }
    }
  }
  None
}

fn match_object(obj: &InlineObject, target_id: &str, depth: usize) -> Option<InlineObject> {
  if depth > MAX_GROUP_SCAN_DEPTH {
    return None;
  }
  match obj {
    InlineObject::Graphic { graphic, .. } => {
      if compute_graphic_opaque_ref(graphic).ok().as_deref() == Some(target_id) {
        return Some(obj.clone());
      }
      None
    }
    InlineObject::Image {
      media, ole: Some(ole), ..
    } => {
      if compute_embedded_ole_ref(ole).ok().as_deref() == Some(target_id) || media == target_id {
        return Some(obj.clone());
      }
      None
    }
    InlineObject::Group { children, .. } => {
      let group_digest = compute_group_ref(obj);
      if group_digest.as_deref() == Some(target_id) {
        return Some(obj.clone());
      }
      for child in children {
        if let Some(found) = match_object(&child.obj, target_id, depth + 1) {
          return Some(found);
        }
      }
      None
    }
    _ => None,
  }
}

fn compute_group_ref(obj: &InlineObject) -> Option<String> {
  use sha2::{Digest, Sha256};
  let bytes = serde_json::to_vec(obj).ok()?;
  Some(format!("sha256:{}", hex::encode(Sha256::digest(&bytes))))
}

#[cfg(test)]
mod tests {
  use super::*;
  use craft_wordmodel::graphic::{Graphic, GraphicKind};

  #[test]
  fn validates_media_key_sanitizes_svg_and_renders_small_graphic() {
    assert!(validate_media_key("word-img-1.png").is_ok());
    assert!(validate_media_key("../secret").is_err());
    assert!(validate_media_key("a/b.png").is_err());
    assert!(validate_media_key("").is_err());
    assert!(validate_graphic_id(" ").is_err());

    let html = b"<html><script>alert(1)</script></html>";
    assert!(matches!(
      classify_and_sanitize_media(html),
      Err(WordDocMediaError::Invalid(_))
    ));
    assert!(matches!(
      classify_and_sanitize_media(b"BM"),
      Err(WordDocMediaError::Invalid(_))
    ));

    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><script>alert(1)</script><rect width="10" height="10" fill="red"/></svg>"#;
    let payload = classify_and_sanitize_media(svg).expect("sanitize svg");
    assert!(payload.is_svg);
    assert_eq!(payload.content_type, "image/svg+xml");
    assert!(!String::from_utf8_lossy(&payload.bytes).contains("<script"));

    let png = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR";
    let raster = classify_and_sanitize_media(png).expect("png");
    assert!(!raster.is_svg);
    assert_eq!(raster.content_type, "image/png");

    // Small 10x10 Graphic clamps cleanly to >= 72pt so layout never fails with PageSizeOutOfBounds.
    let graphic = Arc::new(Graphic {
      kind: GraphicKind::Chart,
      items: Vec::new(),
      w: 10.0,
      h: 10.0,
      source: None,
      smart_art: None,
      chart: None,
    });
    let gid = compute_graphic_opaque_ref(&graphic).expect("opaque ref");
    let mut para = Paragraph::new();
    para.text.push(OBJ);
    para.runs.push(Run {
      len: OBJ.len_utf8(),
      props: Default::default(),
    });
    para.objects.push(InlineObject::Graphic {
      w: 10.0,
      h: 10.0,
      alt: String::new(),
      float: Float::default(),
      graphic,
    });
    let mut doc = Document::default();
    doc.body = vec![para_block(para)];
    let rendered = render_preserved_graphic_preview(&doc, &gid).expect("render small graphic");
    assert_eq!(rendered.content_type, "image/png");
    assert!(rendered.bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
  }
}
