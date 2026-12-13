// SPDX-License-Identifier: AGPL-3.0-or-later
//! Root `index.md` (`okf_version: "0.3"` + `x-myoxus-*` frontmatter) and
//! subfolder `index.md` (strictly no frontmatter, `E004`) renderer and parser.
//!
//! Myoxus-generated child indexes are bracketed by
//! [`GENERATED_INDEX_START`] and [`GENERATED_INDEX_END`] so round-trip imports
//! extract only author-owned overview prose. For external OKF bundles lacking
//! those delimiters, [`parse_index_md`] conservatively strips a leading H1 and
//! trailing child-link list while keeping narrative prose intact.

use serde_json::{Map, Value};

use crate::frontmatter::{FrontmatterError, compose_markdown, parse_markdown_frontmatter};
use crate::paths::encode_markdown_link_path;

/// OKF specification version emitted in root `index.md` frontmatter.
pub const OKF_VERSION: &str = "0.3";

/// Opening delimiter for Myoxus-generated index sections inside `index.md`.
pub const GENERATED_INDEX_START: &str = "<!-- myoxus:generated-index:start -->";

/// Closing delimiter for Myoxus-generated index sections inside `index.md`.
pub const GENERATED_INDEX_END: &str = "<!-- myoxus:generated-index:end -->";

/// One child entry (subfolder or concept document) listed inside `index.md`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexEntry {
  pub title: String,
  /// Relative POSIX path from this `index.md` to the target (e.g.
  /// `runbooks/index.md` or `architecture.md`).
  pub rel_path: String,
  /// Optional one-line summary rendered after an em-dash.
  pub description: Option<String>,
  /// `true` for child folders (`<folder>/index.md`), `false` for concept docs.
  pub is_folder: bool,
}

/// Input for rendering the bundle root `index.md`.
#[derive(Debug, Clone, Default)]
pub struct RootIndexInput {
  pub title: String,
  pub description: Option<String>,
  /// Optional SPDX license identifier (e.g. `"CC-BY-4.0"`).
  pub license: Option<String>,
  /// Optional author-owned overview prose (from `doc_kind = 'overview'`).
  pub overview_prose: Option<String>,
  /// Optional extra `x-myoxus-*` (or standard OKF) frontmatter entries.
  pub extra_frontmatter: Map<String, Value>,
  /// Child folders and documents directly inside the root directory.
  pub entries: Vec<IndexEntry>,
}

/// Input for rendering a subfolder `index.md` (strictly no YAML frontmatter).
#[derive(Debug, Clone, Default)]
pub struct SubfolderIndexInput {
  pub title: String,
  /// Optional author-owned folder overview prose (from `doc_kind = 'overview'`).
  pub overview_prose: Option<String>,
  /// Child folders and documents directly inside this subfolder.
  pub entries: Vec<IndexEntry>,
}

/// Parsed representation of a root or subfolder `index.md`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedIndex {
  /// Parsed YAML frontmatter (root `index.md` only; always `None` for valid
  /// subfolder `index.md`).
  pub frontmatter: Option<Map<String, Value>>,
  /// Title extracted from frontmatter `title` or leading `# Heading`.
  pub title: Option<String>,
  /// Author-owned overview prose remaining after stripping the generated index
  /// block (or conservative leading H1 + trailing child list for external
  /// bundles). `None` when no meaningful prose remains.
  pub overview_prose: Option<String>,
  /// `true` when Myoxus generated-index delimiters were detected and stripped.
  pub had_myoxus_delimiters: bool,
}

/// Errors produced while parsing an `index.md` file.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum IndexParseError {
  #[error("subfolder index.md must not contain YAML frontmatter (OKF E004)")]
  SubfolderFrontmatterForbidden,

  #[error(transparent)]
  Frontmatter(#[from] FrontmatterError),
}

/// Render the bundle root `index.md` with canonical OKF v0.3 frontmatter
/// (`okf_version: "0.3"`).
pub fn render_root_index(input: &RootIndexInput) -> Result<String, FrontmatterError> {
  let mut fm = input.extra_frontmatter.clone();
  fm.insert("okf_version".to_string(), Value::String(OKF_VERSION.to_string()));
  fm.insert("title".to_string(), Value::String(input.title.clone()));
  if let Some(desc) = input.description.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
    fm.insert("description".to_string(), Value::String(desc.to_string()));
  }
  if let Some(license) = input.license.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
    fm.insert("license".to_string(), Value::String(license.to_string()));
  }

  let body = render_index_body(&input.title, input.overview_prose.as_deref(), &input.entries);
  compose_markdown(&fm, &body)
}

/// Render a subfolder `index.md` strictly **without** YAML frontmatter (`E004`).
pub fn render_subfolder_index(input: &SubfolderIndexInput) -> String {
  render_index_body(&input.title, input.overview_prose.as_deref(), &input.entries)
}

fn render_index_body(title: &str, overview_prose: Option<&str>, entries: &[IndexEntry]) -> String {
  let mut body = String::new();
  let clean_title = title.replace(['\r', '\n'], " ");
  let clean_title = clean_title.trim();
  if !clean_title.is_empty() {
    body.push_str("# ");
    body.push_str(clean_title);
    body.push('\n');
  }

  if let Some(prose) = overview_prose.map(str::trim).filter(|s| !s.is_empty()) {
    if !body.is_empty() {
      body.push('\n');
    }
    body.push_str(prose);
    body.push('\n');
  }

  if !entries.is_empty() {
    if !body.is_empty() {
      body.push('\n');
    }
    body.push_str(GENERATED_INDEX_START);
    body.push('\n');
    let folders: Vec<&IndexEntry> = entries.iter().filter(|e| e.is_folder).collect();
    let docs: Vec<&IndexEntry> = entries.iter().filter(|e| !e.is_folder).collect();

    if !folders.is_empty() {
      body.push_str("## Folders\n\n");
      for entry in folders {
        push_index_bullet(&mut body, entry);
      }
      if !docs.is_empty() {
        body.push('\n');
      }
    }
    if !docs.is_empty() {
      body.push_str("## Documents\n\n");
      for entry in docs {
        push_index_bullet(&mut body, entry);
      }
    }
    body.push_str(GENERATED_INDEX_END);
    body.push('\n');
  }

  body
}

fn push_index_bullet(out: &mut String, entry: &IndexEntry) {
  let label = escape_markdown_link_label(&entry.title);
  let target = encode_markdown_link_path(&entry.rel_path);
  out.push_str("- [");
  out.push_str(&label);
  out.push_str("](");
  out.push_str(&target);
  out.push(')');
  if let Some(desc) = entry.description.as_deref().map(|s| s.replace(['\r', '\n'], " ")) {
    let desc = desc.trim();
    if !desc.is_empty() {
      out.push_str(" — ");
      out.push_str(desc);
    }
  }
  out.push('\n');
}

fn escape_markdown_link_label(label: &str) -> String {
  label
    .replace(['\r', '\n'], " ")
    .trim()
    .replace('\\', "\\\\")
    .replace('[', "\\[")
    .replace(']', "\\]")
}

/// Parse a root or subfolder `index.md` and extract author-owned overview prose.
///
/// - Rejects YAML frontmatter on subfolder `index.md` (`E004`).
/// - When `<!-- myoxus:generated-index:start -->` .. `<!-- myoxus:generated-index:end -->`
///   delimiters are present, strips all delimited generated sections cleanly.
/// - Otherwise (external OKF bundles), conservatively strips an optional
///   leading `# Heading` and trailing bullet list of relative child links.
pub fn parse_index_md(markdown: &str, is_root: bool) -> Result<ParsedIndex, IndexParseError> {
  let (frontmatter, body) = parse_markdown_frontmatter(markdown)?;
  if !is_root && frontmatter.is_some() {
    return Err(IndexParseError::SubfolderFrontmatterForbidden);
  }

  let fm_title = frontmatter
    .as_ref()
    .and_then(|fm| fm.get("title"))
    .and_then(Value::as_str)
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .map(str::to_owned);

  let (without_generated, had_delimiters) = strip_generated_blocks(body);
  let (heading_title, after_h1) = strip_leading_h1(&without_generated);

  let remaining = if had_delimiters {
    after_h1.trim().to_string()
  } else {
    strip_trailing_child_lists(after_h1).trim().to_string()
  };

  let overview_prose = (!remaining.is_empty()).then_some(remaining);
  let title = fm_title.or(heading_title);

  Ok(ParsedIndex {
    frontmatter,
    title,
    overview_prose,
    had_myoxus_delimiters: had_delimiters,
  })
}

fn strip_generated_blocks(body: &str) -> (String, bool) {
  let mut out = String::with_capacity(body.len());
  let mut cursor = body;
  let mut found = false;

  while let Some(start_idx) = cursor.find(GENERATED_INDEX_START) {
    out.push_str(&cursor[..start_idx]);
    let after_start = &cursor[start_idx + GENERATED_INDEX_START.len()..];
    if let Some(end_idx) = after_start.find(GENERATED_INDEX_END) {
      found = true;
      cursor = &after_start[end_idx + GENERATED_INDEX_END.len()..];
    } else {
      // Unterminated delimiter — do not silently discard the rest of the file.
      out.push_str(&cursor[start_idx..]);
      return (out, found);
    }
  }
  out.push_str(cursor);
  (out, found)
}

fn strip_leading_h1(body: &str) -> (Option<String>, &str) {
  let mut offset = 0usize;
  for line in body.split_inclusive('\n') {
    let trimmed = line.trim();
    if trimmed.is_empty() {
      offset += line.len();
      continue;
    }
    if let Some(rest) = trimmed.strip_prefix("# ") {
      let heading = rest.trim().trim_end_matches('#').trim();
      let title = (!heading.is_empty()).then(|| heading.to_string());
      return (title, &body[offset + line.len()..]);
    }
    return (None, body);
  }
  (None, body)
}

/// Conservatively strip trailing generated child-link lists (and optional
/// generic section headings immediately above them) from external OKF `index.md`
/// files without touching narrative prose.
fn strip_trailing_child_lists(body: &str) -> String {
  let mut lines: Vec<&str> = body.lines().collect();

  // Trim trailing blank lines.
  while lines.last().is_some_and(|line| line.trim().is_empty()) {
    lines.pop();
  }

  let mut stripped_any_list = true;
  while stripped_any_list && !lines.is_empty() {
    stripped_any_list = false;
    let mut end = lines.len();
    let mut list_count = 0usize;

    while end > 0 {
      let trimmed = lines[end - 1].trim();
      if trimmed.is_empty() {
        if list_count > 0 {
          end -= 1;
          continue;
        }
        break;
      }
      if is_child_link_bullet(trimmed) {
        list_count += 1;
        end -= 1;
      } else {
        break;
      }
    }

    if list_count > 0 {
      // Optionally also strip an immediately preceding generic index heading
      // (e.g. `## Contents`, `## Documents`, `## Folders`, `## Index`, `## Pages`).
      let mut probe = end;
      while probe > 0 && lines[probe - 1].trim().is_empty() {
        probe -= 1;
      }
      if probe > 0 && is_generic_index_heading(lines[probe - 1].trim()) {
        end = probe - 1;
      }
      while end > 0 && lines[end - 1].trim().is_empty() {
        end -= 1;
      }
      lines.truncate(end);
      stripped_any_list = true;
    }
  }

  lines.join("\n")
}

fn is_child_link_bullet(trimmed: &str) -> bool {
  let Some(rest) = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* ")) else {
    return false;
  };
  let rest = rest.trim_start();
  if !rest.starts_with('[') {
    return false;
  }
  let Some(close_bracket) = rest.find("](") else {
    return false;
  };
  let after_open_paren = &rest[close_bracket + 2..];
  let Some(close_paren) = after_open_paren.find(')') else {
    return false;
  };
  let target = after_open_paren[..close_paren].trim();
  // Conservative: only treat relative Markdown links (not arbitrary external URLs) as child index rows.
  !target.is_empty() && !crate::paths::is_external_uri(target) && target.ends_with(".md")
}

fn is_generic_index_heading(trimmed: &str) -> bool {
  let Some(rest) = trimmed.strip_prefix("## ").or_else(|| trimmed.strip_prefix("### ")) else {
    return false;
  };
  let lower = rest.trim().to_ascii_lowercase();
  matches!(
    lower.as_str(),
    "contents" | "documents" | "folders" | "index" | "pages" | "concepts" | "topics" | "sections" | "children"
  )
}

#[cfg(test)]
mod tests {
  use serde_json::json;

  use super::*;

  #[test]
  fn root_and_subfolder_index_round_trip_preserves_prose_and_strips_generated_block() {
    let mut extra = Map::new();
    extra.insert("x-myoxus-workspace-id".into(), json!("ws-123"));
    let rendered_root = render_root_index(&RootIndexInput {
      title: "Engineering Knowledge".into(),
      description: Some("Team architecture and runbooks".into()),
      license: Some("CC-BY-4.0".into()),
      overview_prose: Some("Welcome to the engineering handbook.\n\nKeep runbooks current.".into()),
      extra_frontmatter: extra,
      entries: vec![
        IndexEntry {
          title: "Runbooks".into(),
          rel_path: "runbooks/index.md".into(),
          description: None,
          is_folder: true,
        },
        IndexEntry {
          title: "Architecture".into(),
          rel_path: "architecture.md".into(),
          description: Some("System design".into()),
          is_folder: false,
        },
      ],
    })
    .expect("render root index");

    assert!(rendered_root.contains("okf_version: \"0.3\"\n"));
    assert!(rendered_root.contains("x-myoxus-workspace-id: ws-123\n"));
    assert!(rendered_root.contains(GENERATED_INDEX_START));
    assert!(rendered_root.contains(GENERATED_INDEX_END));

    let parsed_root = parse_index_md(&rendered_root, true).expect("parse root index");
    assert!(parsed_root.had_myoxus_delimiters);
    assert_eq!(parsed_root.title.as_deref(), Some("Engineering Knowledge"));
    assert_eq!(
      parsed_root.overview_prose.as_deref(),
      Some("Welcome to the engineering handbook.\n\nKeep runbooks current.")
    );
    assert_eq!(parsed_root.frontmatter.as_ref().unwrap()["okf_version"], "0.3");

    let rendered_sub = render_subfolder_index(&SubfolderIndexInput {
      title: "Runbooks".into(),
      overview_prose: None,
      entries: vec![IndexEntry {
        title: "Deploy".into(),
        rel_path: "deploy.md".into(),
        description: None,
        is_folder: false,
      }],
    });
    assert!(
      !rendered_sub.starts_with("---"),
      "subfolder index must have no frontmatter"
    );
    let parsed_sub = parse_index_md(&rendered_sub, false).expect("parse subfolder index");
    assert_eq!(parsed_sub.title.as_deref(), Some("Runbooks"));
    assert_eq!(parsed_sub.overview_prose, None);
    assert!(parsed_sub.frontmatter.is_none());
  }

  #[test]
  fn subfolder_index_rejects_frontmatter_and_external_index_strips_trailing_list() {
    let invalid_sub = "---\ntitle: Bad\n---\n\n# Bad\n";
    assert_eq!(
      parse_index_md(invalid_sub, false).unwrap_err(),
      IndexParseError::SubfolderFrontmatterForbidden
    );

    let external = "# Operations\n\nCritical incident procedures live here.\n\n## Contents\n\n- [Pager](pager.md)\n- [Postmortem](postmortem.md) — Review guide\n";
    let parsed = parse_index_md(external, false).expect("parse external index");
    assert!(!parsed.had_myoxus_delimiters);
    assert_eq!(parsed.title.as_deref(), Some("Operations"));
    assert_eq!(
      parsed.overview_prose.as_deref(),
      Some("Critical incident procedures live here.")
    );

    let external_list_only = "# Operations\n\n- [Pager](pager.md)\n- [Postmortem](postmortem.md)\n";
    let parsed_empty = parse_index_md(external_list_only, false).expect("parse list-only index");
    assert_eq!(parsed_empty.overview_prose, None);
  }
}
