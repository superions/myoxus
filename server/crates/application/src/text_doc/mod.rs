// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Server application module for native collaborative Text documents (`TextDocument`).
//!
//! Coordinates headless `craft-docx`, `craft-proof`, `craft-pdf`, and
//! `wordcraft-{fonts,layout,render,pdf}` capabilities across document lifecycle,
//! Yjs materialization, layout previews, and audited PDF export.

pub use {craft_docx, craft_pdf, craft_proof, wordcraft_fonts, wordcraft_layout, wordcraft_pdf, wordcraft_render};

pub mod comments;
pub mod comments_overlay;
pub mod edit;
pub mod fields;
pub mod import;
pub mod layout;
pub mod materialize;
pub mod media;
pub mod preview;
pub mod revisions_write;
pub mod service;
pub mod text_extract;
pub mod yjs_schema;
pub mod yjs_seed;

/// Error returned by [`TextDocLivePublisher::export_audited_pdf`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TextDocPdfExportError {
  #[error("permission denied")]
  Forbidden,
  #[error("document not found")]
  NotFound,
  #[error("word document exceeds PDF export limit")]
  TooLarge,
  #[error("{0}")]
  InvalidOrBlocked(String),
  #[error("{0}")]
  Unavailable(String),
  #[error("{0}")]
  Internal(String),
}

/// Optional live-broadcast wakeup and audited PDF-export adapter used by MCP
/// and transport mutations.
#[async_trait::async_trait]
pub trait TextDocLivePublisher: Send + Sync {
  async fn publish_lifecycle_commit(
    &self,
    workspace_id: uuid::Uuid,
    actor_id: uuid::Uuid,
    commit: &crate::doc::PageLifecycleCommit,
  );

  async fn wake_workspace_doc(&self, workspace_id: uuid::Uuid, doc_id: uuid::Uuid);

  /// Render an audited PDF reusing the API layer's metadata-validation gate,
  /// approved server fonts, and export semaphore.
  async fn export_audited_pdf(
    &self,
    _workspace_id: uuid::Uuid,
    _actor_id: uuid::Uuid,
    _doc_id: uuid::Uuid,
    _markup_mode: myoxus_domain::text_doc::TextDocMarkupViewMode,
    _show_comments: bool,
  ) -> Result<(Vec<u8>, String), TextDocPdfExportError> {
    Err(TextDocPdfExportError::Unavailable(
      "Word document PDF export adapter is not configured".to_string(),
    ))
  }
}

pub use import::{
  PreparedTextDocImport, TextDocImportDiagnostics, TextDocImportError, TextDocImportFormat, build_blank_text_document,
  clear_yjs_protection_settings, prepare_text_doc_import, reset_core_props_for_instantiation, strip_all_protection,
  strip_digital_signatures, strip_document_comments,
};
pub use layout::{
  DEFAULT_PREVIEW_DPI, MAX_LAYOUT_PAGES, MAX_PREVIEW_DPI, MAX_PREVIEW_PIXELS, MIN_PREVIEW_DPI, TextDocLayoutError,
  TextDocLayoutMetrics, TextDocOrientation, TextDocOutlineTarget, TextDocPageMetrics, TextDocPdfOptions,
  TextDocPreviewOptions, TextDocRenderedPage, export_pdf_bytes, inspect_layout_metrics, register_approved_server_fonts,
  render_page_png,
};
pub use materialize::{
  MaterializeTextDocOptions, MaterializedTextDoc, TextDocCommentsOverlay, TextDocMaterializeError,
  materialize_text_doc_bytes, materialize_text_doc_to_model,
};
pub use preview::{
  DEFAULT_PREVIEW_CACHE_TTL, DEFAULT_PREVIEW_META_CAPACITY, DEFAULT_PREVIEW_PNG_MAX_BYTES, TextDocPreviewCache,
  TextDocPreviewCacheKey, TextDocPreviewMeta, TextDocRenderedPagePng, sha256_hex,
};
pub use revisions_write::RevisionRegistry;
pub use service::{
  BlankTextDocOptions, CreatedTextDoc, TextDocPackageSelection, TextDocProtectionUnlockCommit,
  TextDocProtectionUnlockWrite, TextDocService, TextDocServiceError, TextDocStoredRecord, UploadTextDocRequest,
};
pub use yjs_seed::{
  SeededTextDocYjs, TextDocSeed, TextDocSeedError, TextDocYjsSeedOptions, seed_text_doc_yjs,
  seed_text_doc_yjs_with_options,
};
