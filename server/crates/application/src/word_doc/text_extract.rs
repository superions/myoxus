// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Pure-Yjs text, heading, link, and excerpt extraction for `WordDocument`
//! (pre-wired Wave 2 stub; full implementation owned by `WD-04c`).

use super::materialize::WordDocMaterializeError;

/// Extracted plain-text projection derived strictly from `myoxus:word-doc` Yjs state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WordDocExtractedText {
  pub plain_text: String,
  pub headings: Vec<String>,
  pub excerpt: String,
  pub word_count: usize,
}

/// Extract searchable plain text and headings from a `myoxus:word-doc` Yjs snapshot.
pub fn extract_word_doc_text_from_yjs(_yjs_bytes: &[u8]) -> Result<WordDocExtractedText, WordDocMaterializeError> {
  Ok(WordDocExtractedText::default())
}

/// Extract a bounded plain-text preview excerpt from a `myoxus:word-doc` Yjs snapshot.
pub fn extract_word_doc_excerpt_from_yjs(
  _yjs_bytes: &[u8],
  _max_chars: usize,
) -> Result<String, WordDocMaterializeError> {
  Ok(String::new())
}
