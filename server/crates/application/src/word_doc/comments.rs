// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Ingestion of imported `.docx` comments into Myoxus Postgres `comments` /
//! `replies` tables (pre-wired Wave 2 stub; full implementation owned by `WD-10b`).

/// Extracted external `.docx` comment metadata ready for Postgres ingestion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedWordDocComment {
  pub word_durable_id: String,
  pub parent_word_durable_id: Option<String>,
  pub external_author: String,
  pub author_initials: Option<String>,
  pub date_utc: Option<String>,
  pub resolved: bool,
  pub body_text: String,
}

/// Extract imported `.docx` comments for Postgres ingestion (stub until `WD-10b`).
pub fn extract_imported_word_doc_comments(_doc: &craft_wordmodel::Document) -> Vec<ImportedWordDocComment> {
  Vec::new()
}
