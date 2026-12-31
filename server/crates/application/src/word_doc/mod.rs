// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Server application module for native collaborative Text documents (`WordDocument`).
//!
//! Coordinates headless `craft-docx`, `craft-proof`, `craft-pdf`, and
//! `wordcraft-{fonts,layout,render,pdf}` capabilities across document lifecycle,
//! Yjs materialization, layout previews, and audited PDF export.

pub use {craft_docx, craft_pdf, craft_proof, wordcraft_fonts, wordcraft_layout, wordcraft_pdf, wordcraft_render};

pub mod layout;
pub mod materialize;
pub mod revisions_write;
pub mod yjs_schema;
pub mod yjs_seed;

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
pub use revisions_write::RevisionRegistry;
pub use yjs_seed::{
  SeededWordYjs, WordDocSeed, WordDocSeedError, WordYjsSeedOptions, seed_word_doc_yjs, seed_word_doc_yjs_with_options,
};
