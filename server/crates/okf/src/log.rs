// SPDX-License-Identifier: AGPL-3.0-or-later
//! Deterministic OKF v0.3 `log.md` renderer and heading/date scanner.
//!
//! Enforces all OKF v0.3 `log.md` constraints:
//! - Strictly **no YAML frontmatter** (`E006`).
//! - Every `## ` section heading matches `## YYYY-MM-DD` (`E005`).
//! - Date sections appear **newest date first** (descending, `W118`).
//! - Line breaks and leading `#` characters are sanitized on all interpolated
//!   values so user-supplied titles, summaries, or actor names can never inject
//!   a `## ` heading (`E005`) or frontmatter delimiter (`E006`).

use std::collections::BTreeMap;

use chrono::{DateTime, NaiveDate, Utc};

use crate::paths::encode_markdown_link_path;

/// One chronological entry rendered into an OKF v0.3 `log.md`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OkfLogEntry {
  /// Calendar date (UTC) under which this entry is grouped (`## YYYY-MM-DD`).
  pub date: NaiveDate,
  /// Optional exact timestamp used solely for deterministic intra-day ordering
  /// (newest first).
  pub timestamp: Option<DateTime<Utc>>,
  /// Action label (e.g. `"published"`, `"updated"`, `"created"`, `"version"`).
  pub kind: String,
  /// Human-readable document title.
  pub title: String,
  /// Bundle-relative POSIX path to the affected document.
  pub rel_path: String,
  /// Optional short description or version note.
  pub summary: Option<String>,
  /// Optional display actor name (sanitized single-line; never an email).
  pub actor: Option<String>,
}

/// Sanitize an arbitrary string segment for single-line `log.md` emission,
/// preventing `E005` heading injection and `E006` frontmatter injection.
///
/// - Collapses CR/LF, Unicode line/paragraph separators, and control characters
///   into single spaces.
/// - Escapes any leading `#` characters and strips leading `---` sequences so
///   even if placed at line start, the text cannot be parsed as a Markdown
///   heading or YAML delimiter.
pub fn sanitize_log_segment(input: &str) -> String {
  let mut collapsed = String::with_capacity(input.len());
  let mut pending_space = false;

  for ch in input.chars() {
    if ch.is_control() || matches!(ch, '\n' | '\r' | '\t' | '\u{0085}' | '\u{2028}' | '\u{2029}') {
      if !collapsed.is_empty() {
        pending_space = true;
      }
      continue;
    }
    if ch == ' ' {
      if !collapsed.is_empty() {
        pending_space = true;
      }
      continue;
    }
    if pending_space {
      collapsed.push(' ');
      pending_space = false;
    }
    collapsed.push(ch);
  }

  let trimmed = collapsed.trim();
  if trimmed.is_empty() {
    return String::new();
  }

  // Neutralize leading `#` sequences (ATX heading syntax) and `---` delimiter
  // syntax even within sanitized inline segments.
  let without_leading_hashes = trimmed.trim_start_matches('#').trim_start();
  let safe = if without_leading_hashes.is_empty() {
    "\\#".to_string()
  } else if trimmed.starts_with('#') {
    format!("\\# {without_leading_hashes}")
  } else if trimmed.starts_with("---") {
    format!("\\{trimmed}")
  } else {
    trimmed.to_string()
  };

  safe.replace("\n", " ").replace('\r', " ")
}

/// Render a deterministic OKF v0.3 `log.md` strictly without YAML frontmatter,
/// grouping entries under `## YYYY-MM-DD` headings ordered newest date first.
pub fn render_log_md(entries: &[OkfLogEntry]) -> String {
  let mut out = String::from("# Change Log\n");
  if entries.is_empty() {
    return out;
  }

  let mut by_date: BTreeMap<NaiveDate, Vec<&OkfLogEntry>> = BTreeMap::new();
  for entry in entries {
    by_date.entry(entry.date).or_default().push(entry);
  }

  // Newest date first (descending) per OKF v0.3 W118.
  for (date, mut day_entries) in by_date.into_iter().rev() {
    day_entries.sort_by(|a, b| {
      b.timestamp
        .cmp(&a.timestamp)
        .then_with(|| a.rel_path.cmp(&b.rel_path))
        .then_with(|| a.kind.cmp(&b.kind))
        .then_with(|| a.title.cmp(&b.title))
        .then_with(|| a.summary.cmp(&b.summary))
    });

    out.push('\n');
    out.push_str("## ");
    out.push_str(&date.format("%Y-%m-%d").to_string());
    out.push_str("\n\n");

    for entry in day_entries {
      let kind = sanitize_log_segment(&entry.kind);
      let kind = if kind.is_empty() { "updated" } else { kind.as_str() };
      let title = sanitize_log_segment(&entry.title)
        .replace('[', "\\[")
        .replace(']', "\\]");
      let title = if title.is_empty() {
        entry.rel_path.clone()
      } else {
        title
      };
      let target = encode_markdown_link_path(&sanitize_log_segment(&entry.rel_path));

      out.push_str("- **");
      out.push_str(kind);
      out.push_str("** [");
      out.push_str(&title);
      out.push_str("](");
      out.push_str(&target);
      out.push(')');

      if let Some(summary) = entry
        .summary
        .as_deref()
        .map(sanitize_log_segment)
        .filter(|s| !s.is_empty())
      {
        out.push_str(" — ");
        out.push_str(&summary);
      }

      if let Some(actor) = entry
        .actor
        .as_deref()
        .map(sanitize_log_segment)
        .filter(|s| !s.is_empty())
      {
        out.push_str(" (");
        out.push_str(&actor);
        out.push(')');
      }

      out.push('\n');
    }
  }

  out
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn renders_newest_date_first_without_frontmatter_and_blocks_heading_injection() {
    let entries = vec![
      OkfLogEntry {
        date: NaiveDate::from_ymd_opt(2026, 6, 1).unwrap(),
        timestamp: None,
        kind: "created".into(),
        title: "Old Entry".into(),
        rel_path: "old.md".into(),
        summary: Some("Line 1\n## 2020-01-01 injected heading\nLine 3".into()),
        actor: Some("## Evil Actor".into()),
      },
      OkfLogEntry {
        date: NaiveDate::from_ymd_opt(2026, 6, 15).unwrap(),
        timestamp: None,
        kind: "published".into(),
        title: "## Heading Title\nSecond line".into(),
        rel_path: "new.md".into(),
        summary: Some("Released v2".into()),
        actor: Some("Alice".into()),
      },
    ];

    let rendered = render_log_md(&entries);
    assert!(!rendered.starts_with("---"), "log.md must have no frontmatter");

    let h2_lines: Vec<&str> = rendered.lines().filter(|l| l.starts_with("## ")).collect();
    assert_eq!(
      h2_lines,
      vec!["## 2026-06-15", "## 2026-06-01"],
      "only valid newest-first YYYY-MM-DD headings may exist; got:\n{rendered}"
    );
    assert!(
      !rendered.contains("\n## 2020-01-01"),
      "injected heading must be flattened to single line:\n{rendered}"
    );
    assert!(rendered.contains("(\\# Evil Actor)"), "rendered={rendered}");
  }
}
