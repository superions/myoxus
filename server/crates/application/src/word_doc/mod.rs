// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Server application module for native collaborative Text documents (`WordDocument`).
//!
//! Coordinates headless `craft-docx`, `craft-proof`, `craft-pdf`, and
//! `wordcraft-{fonts,layout,render,pdf}` capabilities across document lifecycle,
//! Yjs materialization, layout previews, and audited PDF export.

pub use {craft_docx, craft_pdf, craft_proof, wordcraft_fonts, wordcraft_layout, wordcraft_pdf, wordcraft_render};

pub mod comments;
pub mod comments_overlay;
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

/// Optional live-broadcast wakeup adapter used by MCP and transport mutations
/// to push committed `WordDocument` Yjs/lifecycle deltas to connected peers.
#[async_trait::async_trait]
pub trait WordDocLivePublisher: Send + Sync {
  async fn publish_lifecycle_commit(
    &self,
    workspace_id: uuid::Uuid,
    actor_id: uuid::Uuid,
    commit: &crate::doc::PageLifecycleCommit,
  );

  async fn wake_workspace_doc(&self, workspace_id: uuid::Uuid, doc_id: uuid::Uuid);
}

pub use import::{
  PreparedWordDocImport, WordDocImportDiagnostics, WordDocImportError, WordDocImportFormat, build_blank_word_document,
  clear_yjs_protection_settings, prepare_word_doc_import, reset_core_props_for_instantiation, strip_all_protection,
  strip_digital_signatures, strip_document_comments,
};
pub use layout::{
  DEFAULT_PREVIEW_DPI, MAX_LAYOUT_PAGES, MAX_PREVIEW_DPI, MAX_PREVIEW_PIXELS, MIN_PREVIEW_DPI, WordDocLayoutError,
  WordDocLayoutMetrics, WordDocOrientation, WordDocOutlineTarget, WordDocPageMetrics, WordDocPdfOptions,
  WordDocPreviewOptions, WordDocRenderedPage, export_pdf_bytes, inspect_layout_metrics, register_approved_server_fonts,
  render_page_png,
};
pub use materialize::{
  MaterializeWordDocOptions, MaterializedWordDoc, WordDocCommentsOverlay, WordDocMaterializeError,
  materialize_word_doc_bytes, materialize_word_doc_to_model,
};
pub use preview::{
  DEFAULT_PREVIEW_CACHE_TTL, DEFAULT_PREVIEW_META_CAPACITY, DEFAULT_PREVIEW_PNG_MAX_BYTES, WordDocPreviewCache,
  WordDocPreviewCacheKey, WordDocPreviewMeta, WordDocRenderedPagePng, sha256_hex,
};
pub use revisions_write::RevisionRegistry;
pub use service::{
  BlankWordDocOptions, CreatedWordDoc, UploadWordDocRequest, WordDocPackageSelection, WordDocProtectionUnlockCommit,
  WordDocProtectionUnlockWrite, WordDocService, WordDocServiceError, WordDocStoredRecord,
};
pub use yjs_seed::{
  SeededWordYjs, WordDocSeed, WordDocSeedError, WordYjsSeedOptions, seed_word_doc_yjs, seed_word_doc_yjs_with_options,
};
