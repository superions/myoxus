// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Server application module for native collaborative Text documents (`WordDocument`).
//!
//! Coordinates headless `craft-docx`, `craft-proof`, `craft-pdf`, and
//! `wordcraft-{fonts,layout,render,pdf}` capabilities across document lifecycle,
//! Yjs materialization, layout previews, and audited PDF export.

pub use {craft_docx, craft_pdf, craft_proof, wordcraft_fonts, wordcraft_layout, wordcraft_pdf, wordcraft_render};

pub mod yjs_schema;
pub mod yjs_seed;

pub use yjs_seed::{
  SeededWordYjs, WordDocSeedError, WordYjsSeedOptions, seed_word_doc_yjs, seed_word_doc_yjs_with_options,
};
