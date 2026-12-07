// SPDX-License-Identifier: AGPL-3.0-or-later
//! Structured search query operator parser and bounded context-snippet builder.
//!
//! Parses Obsidian-familiar filter operators (`tag:`, `folder:`, `status:`,
//! `type:`, `alias:`) alongside free-text keywords, and extracts clean
//! keyword-centered excerpts so GraphQL search results never ship unbounded
//! full-document `plain_text` payloads as `highlight`.

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedSearchQuery {
  pub free_text: String,
  pub tags: Vec<String>,
  pub folders: Vec<String>,
  pub statuses: Vec<String>,
  pub doc_types: Vec<String>,
  pub aliases: Vec<String>,
}

impl ParsedSearchQuery {
  pub fn has_operators(&self) -> bool {
    !self.tags.is_empty()
      || !self.folders.is_empty()
      || !self.statuses.is_empty()
      || !self.doc_types.is_empty()
      || !self.aliases.is_empty()
  }

  pub fn has_free_text(&self) -> bool {
    !self.free_text.trim().is_empty()
  }
}

/// Parse structured operators (`tag:`, `folder:`, `status:`, `type:`, `alias:`)
/// with optional double-quoted values (e.g. `folder:"Project Alpha"`) while
/// preserving all remaining tokens as `free_text`.
pub fn parse_structured_search_query(raw: &str) -> ParsedSearchQuery {
  let mut parsed = ParsedSearchQuery::default();
  let mut free_tokens = Vec::<String>::new();
  let chars: Vec<char> = raw.chars().collect();
  let mut i = 0usize;

  while i < chars.len() {
    while i < chars.len() && chars[i].is_whitespace() {
      i += 1;
    }
    if i >= chars.len() {
      break;
    }

    // Preserve standalone quoted free-text phrases untouched.
    if chars[i] == '"' {
      let start = i;
      i += 1;
      while i < chars.len() && chars[i] != '"' {
        i += 1;
      }
      if i < chars.len() {
        i += 1;
      }
      free_tokens.push(chars[start..i].iter().collect());
      continue;
    }

    let token_start = i;
    while i < chars.len() && !chars[i].is_whitespace() && chars[i] != ':' {
      i += 1;
    }

    if i < chars.len() && chars[i] == ':' && i > token_start {
      let key: String = chars[token_start..i].iter().collect();
      let lower_key = key.to_ascii_lowercase();
      if matches!(lower_key.as_str(), "tag" | "folder" | "status" | "type" | "alias") {
        let val_start = i + 1;
        let value = if val_start < chars.len() && chars[val_start] == '"' {
          i = val_start + 1;
          let content_start = i;
          while i < chars.len() && chars[i] != '"' {
            i += 1;
          }
          let extracted: String = chars[content_start..i].iter().collect();
          if i < chars.len() && chars[i] == '"' {
            i += 1;
          }
          extracted
        } else {
          i = val_start;
          while i < chars.len() && !chars[i].is_whitespace() {
            i += 1;
          }
          chars[val_start..i].iter().collect()
        };
        let cleaned = value.trim().trim_start_matches('#').to_string();
        if !cleaned.is_empty() {
          match lower_key.as_str() {
            "tag" => parsed.tags.push(cleaned),
            "folder" => parsed.folders.push(cleaned),
            "status" => parsed.statuses.push(cleaned),
            "type" => parsed.doc_types.push(cleaned),
            "alias" => parsed.aliases.push(cleaned),
            _ => {}
          }
        }
        continue;
      }
    }

    // Consume the rest of an ordinary non-operator token (including URLs or colons).
    while i < chars.len() && !chars[i].is_whitespace() {
      i += 1;
    }
    free_tokens.push(chars[token_start..i].iter().collect());
  }

  parsed.free_text = free_tokens.join(" ");
  parsed
}

/// Build a clean, bounded context snippet from `plain_text` centered on the
/// earliest matching query phrase, free-text token, or extra matched term.
pub fn build_search_highlight_snippet(
  plain_text: &str,
  free_text: &str,
  extra_terms: &[String],
  max_chars: usize,
) -> String {
  let normalized = plain_text.split_whitespace().collect::<Vec<_>>().join(" ");
  if normalized.is_empty() {
    return String::new();
  }
  let max_chars = max_chars.max(40);
  let chars: Vec<char> = normalized.chars().collect();
  if chars.len() <= max_chars {
    return normalized;
  }

  let lower_chars: Vec<char> = chars.iter().map(|ch| ch.to_lowercase().next().unwrap_or(*ch)).collect();

  let mut needles: Vec<String> = Vec::new();
  let trimmed_free = free_text.trim().trim_matches('"');
  if !trimmed_free.is_empty() {
    needles.push(trimmed_free.to_string());
    for token in trimmed_free.split_whitespace() {
      let cleaned = token.trim_matches('"');
      if cleaned.chars().count() >= 2 && !cleaned.eq_ignore_ascii_case("or") && !cleaned.starts_with('-') {
        needles.push(cleaned.to_string());
      }
    }
  }
  for term in extra_terms {
    let cleaned = term.trim();
    if cleaned.chars().count() >= 2 {
      needles.push(cleaned.to_string());
    }
  }

  let mut match_pos: Option<usize> = None;
  for needle in &needles {
    let needle_lower: Vec<char> = needle
      .chars()
      .map(|ch| ch.to_lowercase().next().unwrap_or(ch))
      .collect();
    if needle_lower.is_empty() || needle_lower.len() > lower_chars.len() {
      continue;
    }
    if let Some(pos) = lower_chars
      .windows(needle_lower.len())
      .position(|window| window == needle_lower.as_slice())
    {
      match_pos = Some(pos);
      break;
    }
  }

  let anchor = match_pos.unwrap_or(0);
  let lead = (max_chars / 4).min(48);
  let mut start = if match_pos.is_some() {
    anchor.saturating_sub(lead)
  } else {
    0
  };
  if start > 0 {
    while start < anchor && !chars[start - 1].is_whitespace() {
      start += 1;
    }
  }
  let mut end = (start + max_chars).min(chars.len());
  if end < chars.len() {
    let floor = anchor.min(end);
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
  fn parses_all_supported_operators_and_quoted_values() {
    let parsed = parse_structured_search_query(
      r#"tag:#project/alpha folder:"Product Design" status:draft type:spec alias:PKM "graph search" notes"#,
    );
    assert!(parsed.has_operators());
    assert!(parsed.has_free_text());
    assert_eq!(parsed.tags, vec!["project/alpha"]);
    assert_eq!(parsed.folders, vec!["Product Design"]);
    assert_eq!(parsed.statuses, vec!["draft"]);
    assert_eq!(parsed.doc_types, vec!["spec"]);
    assert_eq!(parsed.aliases, vec!["PKM"]);
    assert_eq!(parsed.free_text, r#""graph search" notes"#);
  }

  #[test]
  fn leaves_ordinary_queries_and_urls_intact() {
    let parsed = parse_structured_search_query("obsidian https://example.com foo:bar");
    assert!(!parsed.has_operators());
    assert_eq!(parsed.free_text, "obsidian https://example.com foo:bar");
  }

  #[test]
  fn extracts_bounded_keyword_centered_snippet() {
    let long_prefix = "alpha ".repeat(80);
    let long_suffix = "omega ".repeat(80);
    let text = format!("{long_prefix}Myoxus Obsidian Workflow Integration {long_suffix}");
    let snippet = build_search_highlight_snippet(&text, "Obsidian", &[], 120);
    assert!(snippet.starts_with('…'));
    assert!(snippet.ends_with('…'));
    assert!(snippet.contains("Obsidian"));
    assert!(snippet.chars().count() <= 130);
  }
}
