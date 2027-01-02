// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Private bounded preview cache and revision-key derivation for `TextDocument`
//! layout metadata and rendered PNG page previews.
//!
//! Security & isolation invariants:
//! - Every cache key binds `(workspace_id, doc_id, content_revision_sha256,
//!   head_package_sha256_if_unedited, markup_mode, show_comments,
//!   comments_revision_if_shown, font_catalog_epoch, dpi_tenths, page_index)`.
//! - Callers MUST verify document ACLs (`DocAction::Read` or active public
//!   publication policy) BEFORE reading from and BEFORE releasing cached bytes.
//! - Cache capacity is strictly bounded by entry count (metadata) and byte
//!   weight (PNG surfaces) plus TTL eviction.

use std::sync::Arc;
use std::time::Duration;

use moka::sync::Cache;
use myoxus_domain::text_doc::TextDocMarkupViewMode;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::layout::{TextDocLayoutMetrics, TextDocOutlineTarget, TextDocPageMetrics};

/// Maximum cached preview metadata entries per server instance.
pub const DEFAULT_PREVIEW_META_CAPACITY: u64 = 1_024;
/// Maximum cumulative PNG preview bytes cached in RAM (`64 MiB`).
pub const DEFAULT_PREVIEW_PNG_MAX_BYTES: u64 = 64 * 1024 * 1024;
/// Idle/write eviction TTL for preview entries (`15 minutes`).
pub const DEFAULT_PREVIEW_CACHE_TTL: Duration = Duration::from_secs(15 * 60);

/// Exact isolation key for private `TextDocument` preview metadata and page PNGs.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TextDocPreviewCacheKey {
  pub workspace_id: Uuid,
  pub doc_id: Uuid,
  /// Hex-encoded SHA-256 of canonical `docs.title` (invalidates both meta
  /// title and laid-out `{ TITLE }` fields when `renameTextDoc` runs without
  /// touching Yjs or head package bytes).
  pub title_sha256: String,
  /// Hex-encoded SHA-256 of the authoritative merged Yjs document bytes.
  pub content_revision_sha256: String,
  /// Hex-encoded SHA-256 of the active head package when `edited = false`;
  /// `None` once the document has Yjs edits.
  pub head_package_sha256_if_unedited: Option<String>,
  pub markup_mode: TextDocMarkupViewMode,
  pub show_comments: bool,
  /// Opaque revision tag for the comments overlay when `show_comments = true`;
  /// `None` when `show_comments = false`.
  pub comments_revision_if_shown: Option<String>,
  /// Deterministic digest of the approved central server font catalog.
  pub font_catalog_epoch: String,
  /// Render DPI multiplied by 10 (rounded), `None` for metadata-only entries.
  pub dpi_tenths: Option<u32>,
  /// Zero-based page index, `None` for metadata-only entries.
  pub page_index: Option<usize>,
}

impl TextDocPreviewCacheKey {
  /// Build a cache key for `text-preview/meta`.
  #[allow(clippy::too_many_arguments)]
  pub fn for_meta(
    workspace_id: Uuid,
    doc_id: Uuid,
    title: &str,
    content_revision_sha256: String,
    head_package_sha256_if_unedited: Option<String>,
    markup_mode: TextDocMarkupViewMode,
    show_comments: bool,
    comments_revision_if_shown: Option<String>,
    font_catalog_epoch: String,
  ) -> Self {
    Self {
      workspace_id,
      doc_id,
      title_sha256: sha256_hex(title.as_bytes()),
      content_revision_sha256,
      head_package_sha256_if_unedited,
      markup_mode,
      show_comments,
      comments_revision_if_shown: if show_comments {
        comments_revision_if_shown
      } else {
        None
      },
      font_catalog_epoch,
      dpi_tenths: None,
      page_index: None,
    }
  }

  /// Derive a page-specific PNG cache key from this metadata key.
  pub fn for_page(&self, page_index: usize, dpi: f32) -> Self {
    let dpi_tenths = (dpi * 10.0).round().clamp(0.0, u32::MAX as f32) as u32;
    Self {
      dpi_tenths: Some(dpi_tenths),
      page_index: Some(page_index),
      ..self.clone()
    }
  }

  /// Deterministic hex revision key covering all document, markup, comment,
  /// and font-catalog inputs (excludes `page_index` and `dpi_tenths` so a
  /// single revision token spans every page of the same render configuration).
  pub fn revision_key(&self) -> String {
    let mut hasher = Sha256::new();
    hasher.update(self.workspace_id.as_bytes());
    hasher.update(b"|");
    hasher.update(self.doc_id.as_bytes());
    hasher.update(b"|");
    hasher.update(self.title_sha256.as_bytes());
    hasher.update(b"|");
    hasher.update(self.content_revision_sha256.as_bytes());
    hasher.update(b"|");
    if let Some(pkg_sha) = &self.head_package_sha256_if_unedited {
      hasher.update(pkg_sha.as_bytes());
    }
    hasher.update(b"|");
    hasher.update(self.markup_mode.as_str().as_bytes());
    hasher.update(b"|");
    hasher.update([u8::from(self.show_comments)]);
    hasher.update(b"|");
    if self.show_comments
      && let Some(rev) = &self.comments_revision_if_shown
    {
      hasher.update(rev.as_bytes());
    }
    hasher.update(b"|");
    hasher.update(self.font_catalog_epoch.as_bytes());
    hex::encode(hasher.finalize())
  }
}

/// JSON payload returned by `GET /api/workspaces/{ws}/docs/{guid}/text-preview/meta`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextDocPreviewMeta {
  pub title: String,
  pub page_count: usize,
  pub pages: Vec<TextDocPageMetrics>,
  pub outline: Vec<TextDocOutlineTarget>,
  pub revision_key: String,
  pub markup_mode: TextDocMarkupViewMode,
  pub show_comments: bool,
}

impl TextDocPreviewMeta {
  pub fn from_layout(title: String, metrics: TextDocLayoutMetrics, key: &TextDocPreviewCacheKey) -> Self {
    Self {
      title,
      page_count: metrics.page_count,
      pages: metrics.pages,
      outline: metrics.outline,
      revision_key: key.revision_key(),
      markup_mode: key.markup_mode,
      show_comments: key.show_comments,
    }
  }
}

/// Cached PNG preview payload for a single laid-out page.
#[derive(Debug, Clone)]
pub struct TextDocRenderedPagePng {
  pub png_bytes: Arc<Vec<u8>>,
  pub width_px: u32,
  pub height_px: u32,
  pub page_index: usize,
  pub revision_key: String,
}

/// Bounded in-memory cache for private `TextDocument` preview metadata and page PNGs.
#[derive(Clone)]
pub struct TextDocPreviewCache {
  meta: Cache<TextDocPreviewCacheKey, Arc<TextDocPreviewMeta>>,
  pages: Cache<TextDocPreviewCacheKey, Arc<TextDocRenderedPagePng>>,
}

impl Default for TextDocPreviewCache {
  fn default() -> Self {
    Self::new(
      DEFAULT_PREVIEW_META_CAPACITY,
      DEFAULT_PREVIEW_PNG_MAX_BYTES,
      DEFAULT_PREVIEW_CACHE_TTL,
    )
  }
}

impl TextDocPreviewCache {
  /// Build a preview cache with explicit metadata entry count, PNG byte weight,
  /// and TTL limits.
  pub fn new(max_meta_entries: u64, max_png_bytes: u64, ttl: Duration) -> Self {
    let meta = Cache::builder()
      .max_capacity(max_meta_entries)
      .time_to_live(ttl)
      .build();
    let pages = Cache::builder()
      .max_capacity(max_png_bytes)
      .weigher(|_k: &TextDocPreviewCacheKey, v: &Arc<TextDocRenderedPagePng>| {
        v.png_bytes.len().min(u32::MAX as usize).max(1) as u32
      })
      .time_to_live(ttl)
      .build();
    Self { meta, pages }
  }

  pub fn get_meta(&self, key: &TextDocPreviewCacheKey) -> Option<Arc<TextDocPreviewMeta>> {
    self.meta.get(key)
  }

  pub fn insert_meta(&self, key: TextDocPreviewCacheKey, value: Arc<TextDocPreviewMeta>) {
    self.meta.insert(key, value);
  }

  pub fn get_page(&self, key: &TextDocPreviewCacheKey) -> Option<Arc<TextDocRenderedPagePng>> {
    self.pages.get(key)
  }

  pub fn insert_page(&self, key: TextDocPreviewCacheKey, value: Arc<TextDocRenderedPagePng>) {
    self.pages.insert(key, value);
  }
}

/// Compute lowercase hex SHA-256 of arbitrary content bytes (e.g. merged Yjs state).
pub fn sha256_hex(bytes: &[u8]) -> String {
  hex::encode(Sha256::digest(bytes))
}

#[cfg(test)]
mod tests {
  use super::*;

  fn base_key() -> TextDocPreviewCacheKey {
    TextDocPreviewCacheKey::for_meta(
      Uuid::from_u128(1),
      Uuid::from_u128(2),
      "Doc",
      "rev-a".into(),
      Some("pkg-a".into()),
      TextDocMarkupViewMode::AllMarkup,
      false,
      None,
      "fonts-v1".into(),
    )
  }

  #[test]
  fn preview_cache_isolates_every_security_and_rendering_dimension() {
    let cache = TextDocPreviewCache::default();
    let key = base_key();
    let meta = Arc::new(TextDocPreviewMeta {
      title: "Doc".into(),
      page_count: 1,
      pages: vec![],
      outline: vec![],
      revision_key: key.revision_key(),
      markup_mode: key.markup_mode,
      show_comments: key.show_comments,
    });
    cache.insert_meta(key.clone(), meta.clone());
    assert!(cache.get_meta(&key).is_some());

    // Changing workspace, doc, content revision, head package sha (unedited),
    // markup mode, show_comments, comments revision, or font catalog epoch must miss.
    let mut diff_ws = key.clone();
    diff_ws.workspace_id = Uuid::from_u128(99);
    assert!(cache.get_meta(&diff_ws).is_none());

    let mut diff_doc = key.clone();
    diff_doc.doc_id = Uuid::from_u128(99);
    assert!(cache.get_meta(&diff_doc).is_none());

    let mut diff_title = key.clone();
    diff_title.title_sha256 = sha256_hex(b"Renamed Doc");
    assert!(cache.get_meta(&diff_title).is_none());
    assert_ne!(diff_title.revision_key(), key.revision_key());

    let mut diff_rev = key.clone();
    diff_rev.content_revision_sha256 = "rev-b".into();
    assert!(cache.get_meta(&diff_rev).is_none());

    let mut edited_key = key.clone();
    edited_key.head_package_sha256_if_unedited = None;
    assert!(cache.get_meta(&edited_key).is_none());

    let mut diff_markup = key.clone();
    diff_markup.markup_mode = TextDocMarkupViewMode::NoMarkup;
    assert!(cache.get_meta(&diff_markup).is_none());

    let mut diff_fonts = key.clone();
    diff_fonts.font_catalog_epoch = "fonts-v2".into();
    assert!(cache.get_meta(&diff_fonts).is_none());
    assert_ne!(diff_fonts.revision_key(), key.revision_key());

    // Comments revision is normalized to None when show_comments=false and isolates when true.
    let with_comments_a = TextDocPreviewCacheKey::for_meta(
      key.workspace_id,
      key.doc_id,
      "Doc",
      key.content_revision_sha256.clone(),
      key.head_package_sha256_if_unedited.clone(),
      key.markup_mode,
      true,
      Some("c1".into()),
      key.font_catalog_epoch.clone(),
    );
    let with_comments_b = TextDocPreviewCacheKey::for_meta(
      key.workspace_id,
      key.doc_id,
      "Doc",
      key.content_revision_sha256.clone(),
      key.head_package_sha256_if_unedited.clone(),
      key.markup_mode,
      true,
      Some("c2".into()),
      key.font_catalog_epoch.clone(),
    );
    assert_ne!(with_comments_a.revision_key(), with_comments_b.revision_key());

    // Page keys isolate both page_index and dpi.
    let p0_144 = key.for_page(0, 144.0);
    let p0_200 = key.for_page(0, 200.0);
    let p1_144 = key.for_page(1, 144.0);
    let png = Arc::new(TextDocRenderedPagePng {
      png_bytes: Arc::new(vec![0x89, b'P', b'N', b'G']),
      width_px: 100,
      height_px: 200,
      page_index: 0,
      revision_key: p0_144.revision_key(),
    });
    cache.insert_page(p0_144.clone(), png);
    assert!(cache.get_page(&p0_144).is_some());
    assert!(cache.get_page(&p0_200).is_none());
    assert!(cache.get_page(&p1_144).is_none());
  }
}
