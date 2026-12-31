// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Server media streaming and preserved Word Graphic/OLE/Group PNG preview
//! rendering (pre-wired Wave 2 stub; full implementation owned by `WD-08b-1`).

use thiserror::Error;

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
  #[error("word document media endpoint is not implemented yet")]
  NotImplemented,
  #[error("word document media item was not found")]
  NotFound,
  #[error("word document media item is invalid: {0}")]
  Invalid(String),
  #[error("word document media rendering failed: {0}")]
  Render(String),
}

/// Resolve an original-package media entry or sanitized SVG (stub until `WD-08b-1`).
pub fn resolve_package_media(
  _package_bytes: &[u8],
  _media_key: &str,
) -> Result<WordDocMediaPayload, WordDocMediaError> {
  Err(WordDocMediaError::NotImplemented)
}

/// Render a PNG preview for a preserved `Graphic` / `Image.ole` / `Group` (stub until `WD-08b-1`).
pub fn render_preserved_graphic_preview(
  _doc: &craft_wordmodel::Document,
  _graphic_id: &str,
) -> Result<WordDocMediaPayload, WordDocMediaError> {
  Err(WordDocMediaError::NotImplemented)
}
