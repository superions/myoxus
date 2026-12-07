// SPDX-License-Identifier: AGPL-3.0-or-later
//! Unlinked mention discovery over workspace document text.
//!
//! Matches a target document's title and aliases against plain-text content of
//! other readable workspace documents that do not yet have an explicit graph
//! edge to the target.

use std::collections::HashSet;

use chrono::{DateTime, Utc};
use uuid::Uuid;

pub const MIN_UNLINKED_MENTION_TERM_CHARS: usize = 3;
pub const MAX_UNLINKED_MENTION_TERMS: usize = 16;
pub const UNLINKED_MENTION_SNIPPET_CHARS: usize = 180;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentUnlinkedMention {
  pub source_doc_id: Uuid,
  pub source_external_id: String,
  pub source_title: String,
  pub matched_term: String,
  pub snippet: String,
  pub match_count: i32,
  pub updated_at: DateTime<Utc>,
}

/// Collect candidate search terms from a document title and its aliases.
///
/// Filters out short strings (`< 3` chars) to avoid noisy matches, deduplicates
/// case-insensitively, and orders longest-first so multi-word titles take
/// precedence over shorter substrings.
pub fn collect_mention_terms(title: &str, aliases: &[String]) -> Vec<String> {
  let mut seen = HashSet::<String>::new();
  let mut terms = Vec::new();
  for candidate in std::iter::once(title).chain(aliases.iter().map(String::as_str)) {
    let trimmed = candidate.trim();
    if trimmed.chars().count() < MIN_UNLINKED_MENTION_TERM_CHARS {
      continue;
    }
    if seen.insert(trimmed.to_lowercase()) {
      terms.push(trimmed.to_string());
    }
  }
  terms.sort_by(|a, b| b.chars().count().cmp(&a.chars().count()).then_with(|| a.cmp(b)));
  terms.truncate(MAX_UNLINKED_MENTION_TERMS);
  terms
}

fn is_word_boundary_char(ch: Option<char>) -> bool {
  match ch {
    None => true,
    Some(c) => !c.is_alphanumeric() && c != '_',
  }
}

fn collapse_whitespace(input: &str) -> String {
  input.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Find Unicode-safe, case-insensitive, word-boundary mentions of `terms` in
/// `plain_text`, returning `(first_matched_term, bounded_snippet, total_matches)`.
pub fn find_unlinked_mention_in_text(plain_text: &str, terms: &[String]) -> Option<(String, String, usize)> {
  if plain_text.trim().is_empty() || terms.is_empty() {
    return None;
  }
  let normalized = collapse_whitespace(plain_text);
  if normalized.is_empty() {
    return None;
  }

  let chars: Vec<char> = normalized.chars().collect();
  let lower_chars: Vec<char> = chars.iter().map(|ch| ch.to_lowercase().next().unwrap_or(*ch)).collect();

  let mut best_hit: Option<(usize, String)> = None;
  let mut total_matches: usize = 0;

  for term in terms {
    let term_lower: Vec<char> = term.chars().map(|ch| ch.to_lowercase().next().unwrap_or(ch)).collect();
    if term_lower.len() < MIN_UNLINKED_MENTION_TERM_CHARS || term_lower.len() > lower_chars.len() {
      continue;
    }
    let mut idx = 0usize;
    let max_start = lower_chars.len() - term_lower.len();
    while idx <= max_start {
      if lower_chars[idx..idx + term_lower.len()] == term_lower[..] {
        let before = if idx == 0 { None } else { Some(chars[idx - 1]) };
        let after = chars.get(idx + term_lower.len()).copied();
        if is_word_boundary_char(before) && is_word_boundary_char(after) {
          total_matches += 1;
          match &best_hit {
            None => best_hit = Some((idx, term.clone())),
            Some((best_idx, _)) if idx < *best_idx => best_hit = Some((idx, term.clone())),
            _ => {}
          }
          idx += term_lower.len();
          continue;
        }
      }
      idx += 1;
    }
  }

  let (match_char_idx, matched_term) = best_hit?;
  let snippet = extract_bounded_snippet(&chars, match_char_idx, UNLINKED_MENTION_SNIPPET_CHARS);
  Some((matched_term, snippet, total_matches))
}

fn extract_bounded_snippet(chars: &[char], match_idx: usize, max_chars: usize) -> String {
  if chars.len() <= max_chars {
    return chars.iter().collect();
  }
  let lead = max_chars / 3;
  let mut start = match_idx.saturating_sub(lead);
  if start > 0 {
    while start < match_idx && !chars[start - 1].is_whitespace() {
      start += 1;
    }
  }
  let mut end = (start + max_chars).min(chars.len());
  if end < chars.len() {
    let floor = match_idx.min(end);
    let mut snapped = end;
    while snapped > floor && !chars[snapped].is_whitespace() {
      snapped -= 1;
    }
    if snapped > floor {
      end = snapped;
    }
  }
  let body: String = chars[start..end].iter().collect();
  let trimmed = body.trim();
  format!(
    "{}{}{}",
    if start > 0 { "…" } else { "" },
    trimmed,
    if end < chars.len() { "…" } else { "" }
  )
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn filters_short_terms_and_prefers_longest_unique_terms() {
    let terms = collect_mention_terms(
      "Architecture Guide",
      &[
        "AI".into(),
        "Arch".into(),
        "architecture guide".into(),
        "System Overview".into(),
      ],
    );
    assert_eq!(terms, vec!["Architecture Guide", "System Overview", "Arch"]);
  }

  #[test]
  fn enforces_word_boundaries_and_matches_unicode_case_insensitively() {
    let terms = collect_mention_terms("Überblick", &["Art".into()]);
    // "Article" must NOT match "Art" because of word boundaries.
    assert!(find_unlinked_mention_in_text("Read this Article carefully.", &terms).is_none());

    let hit = find_unlinked_mention_in_text(
      "Hier geben wir einen kurzen überblick über das System und noch einen Überblick am Ende.",
      &terms,
    )
    .expect("should match Unicode umlaut");
    assert_eq!(hit.0, "Überblick");
    assert_eq!(hit.2, 2);
    assert!(hit.1.contains("überblick"));
  }
}
