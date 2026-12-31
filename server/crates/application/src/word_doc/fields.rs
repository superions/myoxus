// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Server-side dynamic Field and Table of Contents (`TOC` / `PAGEREF`) refresh
//! computed from `wordcraft-layout` (pre-wired Wave 2 stub; full implementation
//! owned by `WD-09b-1`).

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// One heading/bookmark entry computed from laid-out `wordcraft-layout` pages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WordDocTocEntry {
  pub level: u8,
  pub title: String,
  pub page_index: usize,
  pub page_number: usize,
  pub bookmark: Option<String>,
}

/// Result returned by dynamic Field / TOC refresh.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WordDocFieldRefreshResult {
  pub toc_entries: Vec<WordDocTocEntry>,
  pub page_count: usize,
}

/// Typed error returned by `WordDocument` dynamic field refresh.
#[derive(Debug, Error)]
pub enum WordDocFieldRefreshError {
  #[error("word document field refresh is not implemented yet")]
  NotImplemented,
  #[error("word document field refresh failed: {0}")]
  Layout(String),
}

/// Compute refreshed TOC and `PAGEREF` field values (stub until `WD-09b-1`).
pub fn refresh_word_doc_fields(
  _doc: &craft_wordmodel::Document,
) -> Result<WordDocFieldRefreshResult, WordDocFieldRefreshError> {
  Err(WordDocFieldRefreshError::NotImplemented)
}
