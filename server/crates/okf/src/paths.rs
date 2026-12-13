// SPDX-License-Identifier: AGPL-3.0-or-later
//! Deterministic OKF v0.3 path planning, slugification, reserved filenames,
//! bundle-relative path resolution, and rewriting of all 6 OKF path fields.

use std::collections::{BTreeMap, HashMap, HashSet};

use percent_encoding::{AsciiSet, CONTROLS, percent_decode_str, utf8_percent_encode};
use serde_json::{Map, Value};

/// Maximum slug length (in bytes) before any `--<short-id>` collision suffix.
pub const MAX_SLUG_BYTES: usize = 80;

/// Reserved OKF structural Markdown filenames at **every** directory depth.
pub const RESERVED_MARKDOWN_FILENAMES: &[&str] = &["index.md", "log.md"];

/// Reserved root directory for binary/media assets.
pub const ASSETS_ROOT_DIR: &str = "assets";

/// All 6 OKF v0.3 frontmatter fields that hold resource/document paths or URIs.
pub const OKF_PATH_FIELDS: &[&str] = &[
  "resource",
  "sources[].resource",
  "superseded_by",
  "computation",
  "executor.resource",
  "attester.resource",
];

/// Characters percent-encoded when formatting relative Markdown link paths.
const LINK_PATH_ENCODE_SET: &AsciiSet = &CONTROLS
  .add(b' ')
  .add(b'"')
  .add(b'#')
  .add(b'%')
  .add(b'<')
  .add(b'>')
  .add(b'?')
  .add(b'(')
  .add(b')')
  .add(b'\\')
  .add(b'^')
  .add(b'`')
  .add(b'{')
  .add(b'|')
  .add(b'}');

/// Errors returned while validating or planning OKF bundle paths.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PathPlanError {
  #[error("invalid OKF bundle path `{path}`: {reason}")]
  InvalidPath { path: String, reason: &'static str },
}

/// Return `true` when `filename` (last path segment) is reserved by OKF v0.3
/// (`index.md` or `log.md`, case-insensitively) at any directory depth.
pub fn is_reserved_markdown_filename(filename: &str) -> bool {
  let lower = filename.to_ascii_lowercase();
  RESERVED_MARKDOWN_FILENAMES.contains(&lower.as_str())
}

/// Deterministic OKF lowercase ASCII kebab-case slugifier.
///
/// Common Latin diacritics are transliterated (`ä→ae`, `ö→oe`, `ü→ue`, `ß→ss`,
/// accented Latin letters → ASCII base), non-alphanumeric runs collapse to a
/// single `-`, leading/trailing `-` are trimmed, and empty inputs fall back to
/// `"untitled"`. Collapsing consecutive `-` guarantees base slugs never contain
/// the `--` collision separator used by `--<short-id>`.
pub fn slugify(input: &str) -> String {
  let mut slug = String::with_capacity(input.len().min(MAX_SLUG_BYTES));
  let mut last_was_dash = true;

  for ch in input.chars() {
    let replacement: Option<&str> = match ch {
      'ä' | 'Ä' => Some("ae"),
      'ö' | 'Ö' => Some("oe"),
      'ü' | 'Ü' => Some("ue"),
      'ß' | 'ẞ' => Some("ss"),
      'á' | 'à' | 'â' | 'ã' | 'å' | 'ā' | 'Á' | 'À' | 'Â' | 'Ã' | 'Å' | 'Ā' => Some("a"),
      'æ' | 'Æ' => Some("ae"),
      'ç' | 'ć' | 'č' | 'Ç' | 'Ć' | 'Č' => Some("c"),
      'é' | 'è' | 'ê' | 'ë' | 'ē' | 'É' | 'È' | 'Ê' | 'Ë' | 'Ē' => Some("e"),
      'í' | 'ì' | 'î' | 'ï' | 'ī' | 'Í' | 'Ì' | 'Î' | 'Ï' | 'Ī' => Some("i"),
      'ñ' | 'ń' | 'Ñ' | 'Ń' => Some("n"),
      'ó' | 'ò' | 'ô' | 'õ' | 'ø' | 'ō' | 'Ó' | 'Ò' | 'Ô' | 'Õ' | 'Ø' | 'Ō' => Some("o"),
      'œ' | 'Œ' => Some("oe"),
      'š' | 'ś' | 'Š' | 'Ś' => Some("s"),
      'ú' | 'ù' | 'û' | 'ū' | 'Ú' | 'Ù' | 'Û' | 'Ū' => Some("u"),
      'ý' | 'ÿ' | 'Ý' | 'Ÿ' => Some("y"),
      'ž' | 'ź' | 'ż' | 'Ž' | 'Ź' | 'Ż' => Some("z"),
      c if c.is_ascii_alphanumeric() => {
        if slug.len() < MAX_SLUG_BYTES {
          slug.push(c.to_ascii_lowercase());
          last_was_dash = false;
        }
        None
      }
      _ => {
        if !last_was_dash && slug.len() < MAX_SLUG_BYTES {
          slug.push('-');
          last_was_dash = true;
        }
        None
      }
    };
    if let Some(rep) = replacement
      && slug.len() + rep.len() <= MAX_SLUG_BYTES
    {
      slug.push_str(rep);
      last_was_dash = false;
    }
  }

  let trimmed = slug.trim_matches('-');
  if trimmed.is_empty() {
    "untitled".to_string()
  } else {
    trimmed.to_string()
  }
}

/// Extract a deterministic lowercase alphanumeric short-ID (up to 8 chars) from
/// a stable document or folder identifier for `--<short-id>` collision suffixes.
pub fn short_id(stable_id: &str) -> String {
  let cleaned: String = stable_id
    .chars()
    .filter(char::is_ascii_alphanumeric)
    .take(8)
    .map(|c| c.to_ascii_lowercase())
    .collect();
  if cleaned.is_empty() { "id".to_string() } else { cleaned }
}

/// Input describing one concept document for deterministic OKF path allocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OkfPathPlanInput {
  /// Stable opaque identifier (UUID or external key) used for deterministic
  /// sorting and `--<short-id>` disambiguation.
  pub stable_id: String,
  /// Document title used to derive the filename slug.
  pub title: String,
  /// Already-planned normalized directory segments (from bundle root to parent
  /// folder). Empty for bundle root.
  pub directory_segments: Vec<String>,
}

/// Deterministic OKF bundle path planner reserving `<dir>/index.md` and
/// `<dir>/log.md` at every directory depth, plus `assets/` at root.
#[derive(Debug, Default)]
pub struct OkfPathPlanner {
  occupied_lower: HashSet<String>,
  occupied_dirs_lower: HashSet<String>,
}

impl OkfPathPlanner {
  pub fn new() -> Self {
    let mut planner = Self::default();
    planner.occupied_dirs_lower.insert(ASSETS_ROOT_DIR.to_string());
    planner
  }

  /// Allocate a deterministic folder directory path inside `parent_dir`
  /// (empty slice for bundle root).
  pub fn allocate_folder_dir(&mut self, parent_dir: &[String], folder_name: &str, stable_id: &str) -> Vec<String> {
    let base = slugify(folder_name);
    let sid = short_id(stable_id);
    let mut candidate_slug = base.clone();
    let mut attempt = 0usize;

    loop {
      let mut segments = parent_dir.to_vec();
      segments.push(candidate_slug.clone());
      let joined_lower = segments.join("/").to_ascii_lowercase();
      let collides_root_assets = segments.len() == 1 && joined_lower == ASSETS_ROOT_DIR;
      if !collides_root_assets
        && !self.occupied_dirs_lower.contains(&joined_lower)
        && !self.occupied_lower.contains(&joined_lower)
      {
        self.occupied_dirs_lower.insert(joined_lower);
        return segments;
      }
      attempt += 1;
      candidate_slug = if attempt == 1 {
        format!("{base}--{sid}")
      } else {
        format!("{base}--{sid}-{attempt}")
      };
    }
  }

  /// Allocate a single concept `.md` file path, reserving `index.md` and
  /// `log.md` at every directory depth.
  pub fn allocate_document_path(&mut self, input: &OkfPathPlanInput) -> Result<String, PathPlanError> {
    for seg in &input.directory_segments {
      validate_segment(seg)?;
    }
    let base = slugify(&input.title);
    let sid = short_id(&input.stable_id);
    let mut stem = base.clone();
    let mut attempt = 0usize;

    loop {
      let filename = format!("{stem}.md");
      let reserved = is_reserved_markdown_filename(&filename);
      let full_path = if input.directory_segments.is_empty() {
        filename
      } else {
        format!("{}/{filename}", input.directory_segments.join("/"))
      };
      let lower = full_path.to_ascii_lowercase();
      if !reserved && !self.occupied_lower.contains(&lower) && !self.occupied_dirs_lower.contains(&lower) {
        self.occupied_lower.insert(lower);
        return Ok(full_path);
      }
      attempt += 1;
      stem = if attempt == 1 {
        format!("{base}--{sid}")
      } else {
        format!("{base}--{sid}-{attempt}")
      };
    }
  }

  /// Deterministically plan paths for an arbitrary batch of documents in
  /// order-independent fashion (sorted by directory, slug, then `stable_id`).
  pub fn plan_batch(&mut self, inputs: &[OkfPathPlanInput]) -> Result<BTreeMap<String, String>, PathPlanError> {
    let mut ordered: Vec<&OkfPathPlanInput> = inputs.iter().collect();
    ordered.sort_by(|a, b| {
      a.directory_segments
        .cmp(&b.directory_segments)
        .then_with(|| slugify(&a.title).cmp(&slugify(&b.title)))
        .then_with(|| a.stable_id.cmp(&b.stable_id))
    });
    let mut planned = BTreeMap::new();
    for item in ordered {
      let path = self.allocate_document_path(item)?;
      planned.insert(item.stable_id.clone(), path);
    }
    Ok(planned)
  }

  /// Reserve an explicit path (e.g. a materialized asset under `assets/...`).
  pub fn reserve_path(&mut self, path: &str) -> Result<String, PathPlanError> {
    let normalized = normalize_bundle_path(path)?;
    self.occupied_lower.insert(normalized.to_ascii_lowercase());
    Ok(normalized)
  }
}

fn validate_segment(segment: &str) -> Result<(), PathPlanError> {
  if segment.is_empty()
    || segment == "."
    || segment == ".."
    || segment.contains('/')
    || segment.contains('\\')
    || segment.contains('\0')
  {
    return Err(PathPlanError::InvalidPath {
      path: segment.to_string(),
      reason: "invalid directory segment",
    });
  }
  Ok(())
}

/// Normalize a bundle-relative POSIX path, rejecting absolute paths, traversal
/// (`..`), backslashes, and NUL bytes.
pub fn normalize_bundle_path(raw: &str) -> Result<String, PathPlanError> {
  if raw.is_empty() {
    return Err(PathPlanError::InvalidPath {
      path: raw.to_string(),
      reason: "path must not be empty",
    });
  }
  if raw.contains('\0') || raw.contains('\\') {
    return Err(PathPlanError::InvalidPath {
      path: raw.to_string(),
      reason: "path contains prohibited characters",
    });
  }
  if raw.starts_with('/') {
    return Err(PathPlanError::InvalidPath {
      path: raw.to_string(),
      reason: "bundle path must be relative",
    });
  }
  let mut parts: Vec<&str> = Vec::new();
  for segment in raw.split('/') {
    match segment {
      "" | "." => continue,
      ".." => {
        if parts.pop().is_none() {
          return Err(PathPlanError::InvalidPath {
            path: raw.to_string(),
            reason: "path escapes bundle root",
          });
        }
      }
      seg => parts.push(seg),
    }
  }
  if parts.is_empty() {
    return Err(PathPlanError::InvalidPath {
      path: raw.to_string(),
      reason: "path resolves to empty root",
    });
  }
  Ok(parts.join("/"))
}

/// Return `true` when `value` starts with an RFC 3986 URI scheme (such as
/// `https://`, `http://`, `myoxus://`, `mailto:`, `urn:`, `doi:`), distinguishing
/// external references from bundle-relative file paths.
pub fn is_external_uri(value: &str) -> bool {
  let Some((scheme, rest)) = value.split_once(':') else {
    return false;
  };
  if scheme.is_empty() || rest.is_empty() {
    return false;
  }
  let mut bytes = scheme.bytes();
  let Some(first) = bytes.next() else {
    return false;
  };
  first.is_ascii_alphabetic() && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
}

/// Compute a clean POSIX relative path from `from_file` (a file path inside the
/// bundle, e.g. `engineering/runbook.md`) to `to_file` (e.g. `assets/diagram.png`
/// → `../assets/diagram.png`).
pub fn relative_path(from_file: &str, to_file: &str) -> String {
  let from_dir: Vec<&str> = from_file
    .rsplit_once('/')
    .map(|(dir, _)| dir.split('/').filter(|s| !s.is_empty()).collect())
    .unwrap_or_default();
  let to_parts: Vec<&str> = to_file.split('/').filter(|s| !s.is_empty()).collect();

  let mut common = 0usize;
  while common < from_dir.len() && common < to_parts.len() && from_dir[common] == to_parts[common] {
    common += 1;
  }

  let mut out: Vec<&str> = vec![".."; from_dir.len() - common];
  out.extend_from_slice(&to_parts[common..]);
  if out.is_empty() {
    to_parts.last().copied().unwrap_or("").to_string()
  } else {
    out.join("/")
  }
}

/// Percent-encode a bundle-relative path for safe embedding inside Markdown
/// link targets `[label](...)`.
pub fn encode_markdown_link_path(path: &str) -> String {
  path
    .split('/')
    .map(|seg| utf8_percent_encode(seg, LINK_PATH_ENCODE_SET).to_string())
    .collect::<Vec<_>>()
    .join("/")
}

/// Resolve a relative href/path referenced from `from_file` into a normalized
/// bundle-relative POSIX path, stripping any `#fragment` or `?query` suffix and
/// percent-decoding segments. Returns `None` if `href` is an external URI,
/// pure anchor (`#...`), absolute path, or escapes the bundle root.
pub fn resolve_relative_path(from_file: &str, href: &str) -> Option<String> {
  let trimmed = href.trim();
  if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('?') || is_external_uri(trimmed) {
    return None;
  }
  let without_fragment = trimmed.split('#').next().unwrap_or(trimmed);
  let without_query = without_fragment.split('?').next().unwrap_or(without_fragment);
  if without_query.is_empty() || without_query.starts_with('/') {
    return None;
  }
  let decoded = percent_decode_str(without_query).decode_utf8().ok()?;
  if decoded.contains('\\') || decoded.contains('\0') {
    return None;
  }

  let mut parts: Vec<String> = from_file
    .rsplit_once('/')
    .map(|(dir, _)| dir.split('/').filter(|s| !s.is_empty()).map(str::to_owned).collect())
    .unwrap_or_default();

  for seg in decoded.split('/') {
    match seg {
      "" | "." => continue,
      ".." => {
        parts.pop()?;
      }
      other => parts.push(other.to_string()),
    }
  }
  if parts.is_empty() {
    return None;
  }
  Some(parts.join("/"))
}

/// Collect all present string values across the 6 OKF v0.3 resource/path fields:
/// `resource`, `sources[].resource`, `superseded_by`, `computation`,
/// `executor.resource`, and `attester.resource`.
pub fn collect_okf_path_fields(frontmatter: &Map<String, Value>) -> Vec<(&'static str, String)> {
  let mut found = Vec::new();
  if let Some(val) = frontmatter.get("resource").and_then(Value::as_str) {
    found.push(("resource", val.to_string()));
  }
  if let Some(sources) = frontmatter.get("sources").and_then(Value::as_array) {
    for src in sources {
      if let Some(val) = src.get("resource").and_then(Value::as_str) {
        found.push(("sources[].resource", val.to_string()));
      }
    }
  }
  if let Some(val) = frontmatter.get("superseded_by").and_then(Value::as_str) {
    found.push(("superseded_by", val.to_string()));
  }
  if let Some(val) = frontmatter.get("computation").and_then(Value::as_str) {
    found.push(("computation", val.to_string()));
  }
  if let Some(val) = frontmatter
    .get("executor")
    .and_then(Value::as_object)
    .and_then(|obj| obj.get("resource"))
    .and_then(Value::as_str)
  {
    found.push(("executor.resource", val.to_string()));
  }
  if let Some(val) = frontmatter
    .get("attester")
    .and_then(Value::as_object)
    .and_then(|obj| obj.get("resource"))
    .and_then(Value::as_str)
  {
    found.push(("attester.resource", val.to_string()));
  }
  found
}

/// Rewrite all 6 OKF v0.3 resource/path fields (`resource`, `sources[].resource`,
/// `superseded_by`, `computation`, `executor.resource`, `attester.resource`)
/// in place using `rewriter`. Whenever `rewriter(field_name, current_value)`
/// returns `Some(new_value)`, the field is updated. Returns the count of
/// rewritten fields.
pub fn rewrite_okf_path_fields<F>(frontmatter: &mut Map<String, Value>, mut rewriter: F) -> usize
where
  F: FnMut(&'static str, &str) -> Option<String>,
{
  let mut count = 0usize;

  for field in ["resource", "superseded_by", "computation"] {
    if let Some(Value::String(current)) = frontmatter.get(field)
      && let Some(replacement) = rewriter(field, current)
    {
      frontmatter.insert(field.to_string(), Value::String(replacement));
      count += 1;
    }
  }

  if let Some(Value::Array(sources)) = frontmatter.get_mut("sources") {
    for src in sources {
      if let Some(obj) = src.as_object_mut()
        && let Some(Value::String(current)) = obj.get("resource")
        && let Some(replacement) = rewriter("sources[].resource", current)
      {
        obj.insert("resource".to_string(), Value::String(replacement));
        count += 1;
      }
    }
  }

  for (parent, field_label) in [("executor", "executor.resource"), ("attester", "attester.resource")] {
    if let Some(Value::Object(obj)) = frontmatter.get_mut(parent)
      && let Some(Value::String(current)) = obj.get("resource")
      && let Some(replacement) = rewriter(field_label, current)
    {
      obj.insert("resource".to_string(), Value::String(replacement));
      count += 1;
    }
  }

  count
}

/// Build a case-insensitive path lookup map for quick bundle membership checks.
pub fn build_bundle_path_index<'a>(paths: impl IntoIterator<Item = &'a str>) -> HashMap<String, &'a str> {
  paths.into_iter().map(|p| (p.to_ascii_lowercase(), p)).collect()
}

#[cfg(test)]
mod tests {
  use serde_json::json;

  use super::*;

  #[test]
  fn reserves_index_and_log_at_every_directory_depth() {
    let mut planner = OkfPathPlanner::new();
    let inputs = vec![
      OkfPathPlanInput {
        stable_id: "aaaa1111-0000-0000-0000-000000000001".into(),
        title: "Index".into(),
        directory_segments: vec![],
      },
      OkfPathPlanInput {
        stable_id: "bbbb2222-0000-0000-0000-000000000002".into(),
        title: "Log".into(),
        directory_segments: vec![],
      },
      OkfPathPlanInput {
        stable_id: "cccc3333-0000-0000-0000-000000000003".into(),
        title: "Index".into(),
        directory_segments: vec!["ops".into(), "runbooks".into()],
      },
      OkfPathPlanInput {
        stable_id: "dddd4444-0000-0000-0000-000000000004".into(),
        title: "LOG".into(),
        directory_segments: vec!["ops".into(), "runbooks".into()],
      },
      OkfPathPlanInput {
        stable_id: "eeee5555-0000-0000-0000-000000000005".into(),
        title: "Überblick & Planung".into(),
        directory_segments: vec!["ops".into()],
      },
    ];
    let plan = planner.plan_batch(&inputs).expect("plan batch");
    assert_eq!(plan["aaaa1111-0000-0000-0000-000000000001"], "index--aaaa1111.md");
    assert_eq!(plan["bbbb2222-0000-0000-0000-000000000002"], "log--bbbb2222.md");
    assert_eq!(
      plan["cccc3333-0000-0000-0000-000000000003"],
      "ops/runbooks/index--cccc3333.md"
    );
    assert_eq!(
      plan["dddd4444-0000-0000-0000-000000000004"],
      "ops/runbooks/log--dddd4444.md"
    );
    assert_eq!(
      plan["eeee5555-0000-0000-0000-000000000005"],
      "ops/ueberblick-planung.md"
    );
  }

  #[test]
  fn rewrites_all_six_okf_path_fields() {
    let mut fm: Map<String, Value> = serde_json::from_value(json!({
      "resource": "./spec.md",
      "sources": [
        { "id": "s1", "resource": "../ref/a.md" },
        { "id": "s2", "resource": "https://example.org/ext" }
      ],
      "superseded_by": "new-version.md",
      "computation": "scripts/calc.py",
      "executor": { "resource": "agents/runner.md", "by": "agent:bot" },
      "attester": { "resource": "certs/audit.md", "by": "human:alice" }
    }))
    .unwrap();

    let collected = collect_okf_path_fields(&fm);
    assert_eq!(collected.len(), 7);

    let rewritten = rewrite_okf_path_fields(&mut fm, |_field, val| {
      if is_external_uri(val) {
        None
      } else {
        Some(format!("myoxus://ws/{val}"))
      }
    });
    assert_eq!(rewritten, 6);
    assert_eq!(fm["resource"], "myoxus://ws/./spec.md");
    assert_eq!(fm["sources"][0]["resource"], "myoxus://ws/../ref/a.md");
    assert_eq!(fm["sources"][1]["resource"], "https://example.org/ext");
    assert_eq!(fm["superseded_by"], "myoxus://ws/new-version.md");
    assert_eq!(fm["computation"], "myoxus://ws/scripts/calc.py");
    assert_eq!(fm["executor"]["resource"], "myoxus://ws/agents/runner.md");
    assert_eq!(fm["attester"]["resource"], "myoxus://ws/certs/audit.md");
  }

  #[test]
  fn relative_and_resolve_path_handle_nesting_and_escape_rejection() {
    assert_eq!(relative_path("a/b/doc.md", "assets/img.png"), "../../assets/img.png");
    assert_eq!(relative_path("a/b/doc.md", "a/b/other.md"), "other.md");
    assert_eq!(
      resolve_relative_path("a/b/doc.md", "../../assets/img.png#top"),
      Some("assets/img.png".to_string())
    );
    assert_eq!(resolve_relative_path("a/doc.md", "../../escape.md"), None);
    assert_eq!(resolve_relative_path("a/doc.md", "myoxus://ws/doc"), None);
  }
}
