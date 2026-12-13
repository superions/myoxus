// SPDX-License-Identifier: AGPL-3.0-or-later
//! OKF v0.3 conformance checker aligned to `SPEC.md` §11.1 diagnostic codes.
//!
//! Covers:
//! - Errors: `E002`, `E004`, `E005`, `E006`, `E007`
//! - Warnings: `W101`–`W126`
//! - Info: `I201`, `I203`–`I205`
//!
//! Explicitly accepts both `DATE_RE` (`YYYY-MM-DD`) and `DATETIME_RE`
//! (RFC 3339), validates `ACTOR_RE`, gates `superseded_by` on
//! `status == "deprecated"`, rejects `sources` entries without `resource`, and
//! emits **zero findings** on `x-myoxus-*` (and any `x-*` vendor extension key).

use std::collections::{BTreeMap, HashSet};

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::frontmatter::{FrontmatterError, is_vendor_key, parse_frontmatter_yaml, split_frontmatter};
use crate::index::OKF_VERSION;
use crate::paths::{
  build_bundle_path_index, collect_okf_path_fields, is_external_uri, normalize_bundle_path, resolve_relative_path,
};

/// Known standard OKF v0.3 frontmatter keys for root `index.md`.
const ROOT_INDEX_KEYS: &[&str] = &[
  "okf_version",
  "title",
  "description",
  "license",
  "repository",
  "maintainer",
  "tags",
  "generated",
  "verified",
];

/// Known standard OKF v0.3 frontmatter keys for concept Markdown documents.
const CONCEPT_KEYS: &[&str] = &[
  "type",
  "title",
  "description",
  "status",
  "tags",
  "resource",
  "stale_after",
  "superseded_by",
  "generated",
  "verified",
  "sources",
  "computation",
  "runtime",
  "parameters",
  "executor",
  "attester",
];

/// Valid OKF v0.3 actor prefixes (`ACTOR_RE`).
const ACTOR_PREFIXES: &[&str] = &["human", "agent", "system", "org", "tool"];

/// Diagnostic severity level matching OKF v0.3 `SPEC.md` §11.1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
  Error,
  Warning,
  Info,
}

/// One conformance diagnostic emitted by [`validate_bundle`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OkfFinding {
  pub code: String,
  pub severity: Severity,
  pub path: String,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub line: Option<usize>,
  pub message: String,
}

/// Aggregated OKF v0.3 conformance report.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OkfValidationReport {
  pub findings: Vec<OkfFinding>,
  pub error_count: usize,
  pub warning_count: usize,
  pub info_count: usize,
}

impl OkfValidationReport {
  fn push(
    &mut self,
    code: &'static str,
    severity: Severity,
    path: impl Into<String>,
    line: Option<usize>,
    message: impl Into<String>,
  ) {
    match severity {
      Severity::Error => self.error_count += 1,
      Severity::Warning => self.warning_count += 1,
      Severity::Info => self.info_count += 1,
    }
    self.findings.push(OkfFinding {
      code: code.to_string(),
      severity,
      path: path.into(),
      line,
      message: message.into(),
    });
  }

  /// Return `true` when zero `Error` findings were recorded.
  pub fn is_valid(&self) -> bool {
    self.error_count == 0
  }

  /// Return `true` when zero `Error` and zero `Warning` findings were recorded.
  pub fn is_clean(&self) -> bool {
    self.error_count == 0 && self.warning_count == 0
  }
}

/// One Markdown file in an in-memory OKF bundle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OkfBundleFile {
  pub path: String,
  pub content: String,
}

/// Pure in-memory representation of an OKF bundle for validation.
#[derive(Debug, Clone, Default)]
pub struct OkfBundleInput {
  /// UTF-8 Markdown files (root `index.md`, subfolder `index.md`, `log.md`,
  /// and concept `.md` documents).
  pub markdown_files: Vec<OkfBundleFile>,
  /// Non-Markdown bundle paths (e.g. `assets/diagram.png`, scripts, data files)
  /// used to verify relative links and OKF resource path fields.
  pub asset_paths: Vec<String>,
}

/// Validate an OKF v0.3 date string (`DATE_RE`: `YYYY-MM-DD`).
pub fn is_valid_okf_date(value: &str) -> bool {
  if value.len() != 10 {
    return false;
  }
  let bytes = value.as_bytes();
  if !(bytes[0..4].iter().all(u8::is_ascii_digit)
    && bytes[4] == b'-'
    && bytes[5..7].iter().all(u8::is_ascii_digit)
    && bytes[7] == b'-'
    && bytes[8..10].iter().all(u8::is_ascii_digit))
  {
    return false;
  }
  NaiveDate::parse_from_str(value, "%Y-%m-%d").is_ok()
}

/// Validate an OKF v0.3 RFC 3339 datetime string (`DATETIME_RE`).
pub fn is_valid_okf_datetime(value: &str) -> bool {
  (value.contains('T') || value.contains('t')) && DateTime::parse_from_rfc3339(value).is_ok()
}

/// Validate either `DATE_RE` (`YYYY-MM-DD`) or `DATETIME_RE` (RFC 3339).
pub fn is_valid_okf_date_or_datetime(value: &str) -> bool {
  is_valid_okf_date(value) || is_valid_okf_datetime(value)
}

/// Validate an OKF v0.3 actor identifier (`ACTOR_RE`), e.g. `human:alice`,
/// `agent:claude-opus`, `system:myoxus`, `org:acme`, `tool:linter`.
pub fn is_valid_actor(value: &str) -> bool {
  let Some((prefix, id)) = value.split_once(':') else {
    return false;
  };
  if !ACTOR_PREFIXES.contains(&prefix) || id.is_empty() {
    return false;
  }
  id.bytes()
    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b':' | b'@' | b'/'))
}

/// Validate an OKF v0.3 bundle without reference clock (omits time-relative
/// staleness `I203`).
pub fn validate_bundle(bundle: &OkfBundleInput) -> OkfValidationReport {
  validate_bundle_at(bundle, None)
}

/// Validate an OKF v0.3 bundle, optionally evaluating `I203` staleness against
/// `reference_date`.
pub fn validate_bundle_at(bundle: &OkfBundleInput, reference_date: Option<NaiveDate>) -> OkfValidationReport {
  let mut report = OkfValidationReport::default();

  // Build normalized path inventory (case-insensitive membership check).
  let mut normalized_md: BTreeMap<String, &str> = BTreeMap::new();
  let mut all_paths: Vec<String> = Vec::with_capacity(bundle.markdown_files.len() + bundle.asset_paths.len());

  for asset in &bundle.asset_paths {
    match normalize_bundle_path(asset) {
      Ok(norm) => all_paths.push(norm),
      Err(err) => report.push("W123", Severity::Warning, asset, None, err.to_string()),
    }
  }

  for file in &bundle.markdown_files {
    match normalize_bundle_path(&file.path) {
      Ok(norm) => {
        if norm != file.path {
          report.push(
            "W123",
            Severity::Warning,
            &file.path,
            None,
            format!("non-normalized bundle path `{}` (normalized: `{norm}`)", file.path),
          );
        }
        all_paths.push(norm.clone());
        normalized_md.insert(norm, file.content.as_str());
      }
      Err(err) => {
        report.push("W123", Severity::Warning, &file.path, None, err.to_string());
      }
    }
  }

  let path_index = build_bundle_path_index(all_paths.iter().map(String::as_str));

  // E002: Root `index.md` is required and must declare `okf_version: "0.3"`.
  if let Some(&root_content) = normalized_md.get("index.md") {
    validate_root_index(root_content, &path_index, &mut report);
  } else {
    report.push(
      "E002",
      Severity::Error,
      "index.md",
      None,
      "bundle root index.md is missing",
    );
  }

  let mut has_any_log = false;
  for (path, &content) in &normalized_md {
    if path == "index.md" {
      continue;
    }
    let filename = path.rsplit('/').next().unwrap_or(path.as_str());
    let filename_lower = filename.to_ascii_lowercase();

    if filename_lower == "index.md" {
      validate_subfolder_index(path, content, &path_index, &mut report);
    } else if filename_lower == "log.md" {
      has_any_log = true;
      validate_log_md(path, content, &path_index, &mut report);
    } else {
      validate_concept_doc(path, content, &path_index, reference_date, &mut report);
    }
  }

  if !has_any_log {
    report.push(
      "I205",
      Severity::Info,
      "log.md",
      None,
      "bundle does not include an optional log.md change log",
    );
  }

  report
}

fn validate_root_index(
  content: &str,
  path_index: &std::collections::HashMap<String, &str>,
  report: &mut OkfValidationReport,
) {
  let path = "index.md";
  let split = match split_frontmatter(content) {
    Ok(split) => split,
    Err(err) => {
      report.push("E007", Severity::Error, path, err.line(), err.to_string());
      return;
    }
  };
  let Some(raw) = split.frontmatter_raw else {
    report.push(
      "E002",
      Severity::Error,
      path,
      Some(1),
      "root index.md must include YAML frontmatter declaring okf_version: \"0.3\"",
    );
    return;
  };
  let fm = match parse_frontmatter_yaml(raw, split.frontmatter_start_line.saturating_sub(1)) {
    Ok(map) => map,
    Err(err) => {
      report.push("E007", Severity::Error, path, err.line(), err.to_string());
      return;
    }
  };

  match fm.get("okf_version") {
    Some(Value::String(v)) if v == OKF_VERSION => {}
    Some(Value::String(v)) => {
      report.push(
        "E002",
        Severity::Error,
        path,
        Some(2),
        format!("unsupported okf_version `{v}`; expected \"{OKF_VERSION}\""),
      );
    }
    Some(_) => {
      report.push(
        "E002",
        Severity::Error,
        path,
        Some(2),
        "okf_version must be a string (expected \"0.3\")",
      );
    }
    None => {
      report.push(
        "E002",
        Severity::Error,
        path,
        Some(2),
        "root index.md frontmatter is missing required `okf_version`",
      );
    }
  }

  if !nonempty_str(fm.get("title")) {
    report.push(
      "W101",
      Severity::Warning,
      path,
      None,
      "root index.md frontmatter is missing non-empty `title`",
    );
  }

  if let Some(license) = fm.get("license") {
    if !nonempty_str(Some(license)) {
      report.push(
        "W125",
        Severity::Warning,
        path,
        None,
        "`license` must be a non-empty SPDX string",
      );
    }
  } else {
    report.push(
      "I205",
      Severity::Info,
      path,
      None,
      "root index.md omits optional `license` field",
    );
  }

  if let Some(repo) = fm.get("repository")
    && !nonempty_str(Some(repo))
  {
    report.push(
      "W126",
      Severity::Warning,
      path,
      None,
      "`repository` must be a non-empty string",
    );
  }

  if let Some(maintainer) = fm.get("maintainer") {
    validate_actor_value(path, "maintainer", maintainer, "W120", report);
  }

  if let Some(generated) = fm.get("generated") {
    validate_generated(path, generated, report);
  }
  if let Some(verified) = fm.get("verified") {
    validate_verified(path, verified, report);
  }
  if let Some(tags) = fm.get("tags") {
    validate_tags(path, tags, report);
  }

  check_unknown_keys(path, &fm, ROOT_INDEX_KEYS, report);
  validate_markdown_body_links(path, split.body, path_index, report);
}

fn validate_subfolder_index(
  path: &str,
  content: &str,
  path_index: &std::collections::HashMap<String, &str>,
  report: &mut OkfValidationReport,
) {
  match split_frontmatter(content) {
    Ok(split) => {
      if split.frontmatter_raw.is_some() {
        report.push(
          "E004",
          Severity::Error,
          path,
          Some(1),
          "subfolder index.md must not contain YAML frontmatter",
        );
      }
      validate_markdown_body_links(path, split.body, path_index, report);
    }
    Err(FrontmatterError::UnclosedDelimiter) => {
      report.push(
        "E004",
        Severity::Error,
        path,
        Some(1),
        "subfolder index.md must not begin with a YAML frontmatter delimiter",
      );
    }
    Err(err) => {
      report.push("E007", Severity::Error, path, err.line(), err.to_string());
    }
  }
}

fn validate_log_md(
  path: &str,
  content: &str,
  path_index: &std::collections::HashMap<String, &str>,
  report: &mut OkfValidationReport,
) {
  let body = match split_frontmatter(content) {
    Ok(split) => {
      if split.frontmatter_raw.is_some() {
        report.push(
          "E006",
          Severity::Error,
          path,
          Some(1),
          "log.md must not contain YAML frontmatter",
        );
      }
      split.body
    }
    Err(FrontmatterError::UnclosedDelimiter) => {
      report.push(
        "E006",
        Severity::Error,
        path,
        Some(1),
        "log.md must not begin with a YAML frontmatter delimiter",
      );
      content
    }
    Err(err) => {
      report.push("E007", Severity::Error, path, err.line(), err.to_string());
      return;
    }
  };

  let mut previous_date: Option<NaiveDate> = None;
  let mut seen_dates: HashSet<NaiveDate> = HashSet::new();
  let mut in_code_fence = false;

  for (idx, raw_line) in body.lines().enumerate() {
    let line_num = idx + 1;
    let trimmed = raw_line.trim_end_matches('\r');
    if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
      in_code_fence = !in_code_fence;
      continue;
    }
    if in_code_fence {
      continue;
    }
    if let Some(rest) = trimmed.strip_prefix("## ") {
      let heading = rest.trim();
      if is_valid_okf_date(heading) {
        if let Ok(date) = NaiveDate::parse_from_str(heading, "%Y-%m-%d") {
          if !seen_dates.insert(date) {
            report.push(
              "W119",
              Severity::Warning,
              path,
              Some(line_num),
              format!("duplicate log.md date section `## {heading}`"),
            );
          }
          if let Some(prev) = previous_date
            && date > prev
          {
            report.push(
              "W118",
              Severity::Warning,
              path,
              Some(line_num),
              format!("log.md date `## {heading}` appears after older date `## {prev}`; newest date must come first"),
            );
          }
          previous_date = Some(date);
        }
      } else {
        report.push(
          "E005",
          Severity::Error,
          path,
          Some(line_num),
          format!("invalid log.md section heading `## {heading}`; expected `## YYYY-MM-DD`"),
        );
      }
    }
  }

  validate_markdown_body_links(path, body, path_index, report);
}

fn validate_concept_doc(
  path: &str,
  content: &str,
  path_index: &std::collections::HashMap<String, &str>,
  reference_date: Option<NaiveDate>,
  report: &mut OkfValidationReport,
) {
  // W122: Check canonical lowercase slug filename (without spaces/uppercase).
  if let Some(filename) = path.rsplit('/').next()
    && (filename.chars().any(|c| c.is_ascii_uppercase() || c.is_whitespace()))
  {
    report.push(
      "W122",
      Severity::Warning,
      path,
      None,
      format!("concept filename `{filename}` is not lowercase kebab-case"),
    );
  }

  let split = match split_frontmatter(content) {
    Ok(split) => split,
    Err(err) => {
      report.push("E007", Severity::Error, path, err.line(), err.to_string());
      return;
    }
  };
  let Some(raw) = split.frontmatter_raw else {
    report.push(
      "W101",
      Severity::Warning,
      path,
      Some(1),
      "concept document is missing YAML frontmatter",
    );
    validate_markdown_body_links(path, split.body, path_index, report);
    return;
  };
  let fm = match parse_frontmatter_yaml(raw, split.frontmatter_start_line.saturating_sub(1)) {
    Ok(map) => map,
    Err(err) => {
      report.push("E007", Severity::Error, path, err.line(), err.to_string());
      return;
    }
  };

  if !nonempty_str(fm.get("type")) {
    report.push(
      "W101",
      Severity::Warning,
      path,
      None,
      "concept frontmatter is missing non-empty `type`",
    );
  }
  if !nonempty_str(fm.get("title")) {
    report.push(
      "W101",
      Severity::Warning,
      path,
      None,
      "concept frontmatter is missing non-empty `title`",
    );
  }

  match fm.get("description") {
    None => {
      report.push(
        "I201",
        Severity::Info,
        path,
        None,
        "concept frontmatter omits optional `description`",
      );
    }
    Some(val) if !nonempty_str(Some(val)) => {
      report.push(
        "W116",
        Severity::Warning,
        path,
        None,
        "`description` must be a non-empty string when present",
      );
    }
    Some(_) => {}
  }

  let status = fm.get("status").and_then(Value::as_str);
  if let Some(raw_status) = fm.get("status") {
    match raw_status.as_str() {
      Some("draft" | "stable" | "deprecated") => {}
      _ => {
        report.push(
          "W102",
          Severity::Warning,
          path,
          None,
          "`status` must be one of `draft`, `stable`, or `deprecated`",
        );
      }
    }
  }

  // Gate `superseded_by` strictly on `status == "deprecated"`.
  if let Some(superseded) = fm.get("superseded_by") {
    if status != Some("deprecated") {
      report.push(
        "W111",
        Severity::Warning,
        path,
        None,
        "`superseded_by` is only valid when `status` is `deprecated`",
      );
    } else if !nonempty_str(Some(superseded)) {
      report.push(
        "W111",
        Severity::Warning,
        path,
        None,
        "`superseded_by` must be a non-empty path or URI string",
      );
    }
  } else if status == Some("deprecated") {
    report.push(
      "I204",
      Severity::Info,
      path,
      None,
      "deprecated concept omits `superseded_by`",
    );
  }

  if let Some(stale) = fm.get("stale_after") {
    match stale.as_str() {
      Some(s) if is_valid_okf_date_or_datetime(s) => {
        if let Some(today) = reference_date
          && let Some(stale_date) = parse_okf_date_portion(s)
          && stale_date < today
        {
          report.push(
            "I203",
            Severity::Info,
            path,
            None,
            format!("document `stale_after` ({s}) is in the past"),
          );
        }
      }
      _ => {
        report.push(
          "W103",
          Severity::Warning,
          path,
          None,
          "`stale_after` must be a valid YYYY-MM-DD date or RFC 3339 datetime",
        );
      }
    }
  }

  if let Some(resource) = fm.get("resource")
    && !nonempty_str(Some(resource))
  {
    report.push(
      "W117",
      Severity::Warning,
      path,
      None,
      "`resource` must be a non-empty path or URI string",
    );
  }

  if let Some(computation) = fm.get("computation")
    && !nonempty_str(Some(computation))
  {
    report.push(
      "W115",
      Severity::Warning,
      path,
      None,
      "`computation` must be a non-empty path or URI string",
    );
  }

  if let Some(tags) = fm.get("tags") {
    validate_tags(path, tags, report);
  }
  if let Some(generated) = fm.get("generated") {
    validate_generated(path, generated, report);
  }
  if let Some(verified) = fm.get("verified") {
    validate_verified(path, verified, report);
  }

  let declared_source_ids = validate_sources(path, fm.get("sources"), report);

  for (field_name, value) in [("executor", fm.get("executor")), ("attester", fm.get("attester"))] {
    if let Some(v) = value {
      validate_agent_ref(path, field_name, v, report);
    }
  }

  // W110: Verify all 6 OKF resource path fields that are bundle-relative paths.
  for (field, target) in collect_okf_path_fields(&fm) {
    if target.trim().is_empty() || is_external_uri(&target) {
      continue;
    }
    match resolve_relative_path(path, &target) {
      Some(resolved) if path_index.contains_key(&resolved.to_ascii_lowercase()) => {}
      _ => {
        report.push(
          "W110",
          Severity::Warning,
          path,
          None,
          format!("OKF path field `{field}` references missing bundle path `{target}`"),
        );
      }
    }
  }

  check_unknown_keys(path, &fm, CONCEPT_KEYS, report);
  validate_markdown_body_links(path, split.body, path_index, report);
  validate_footnotes(path, split.body, &declared_source_ids, report);
}

fn validate_tags(path: &str, value: &Value, report: &mut OkfValidationReport) {
  let Some(arr) = value.as_array() else {
    report.push(
      "W107",
      Severity::Warning,
      path,
      None,
      "`tags` must be an array of non-empty strings",
    );
    return;
  };
  if arr.is_empty() {
    report.push(
      "W121",
      Severity::Warning,
      path,
      None,
      "empty `tags: []` should be omitted from frontmatter",
    );
    return;
  }
  if arr.iter().any(|item| !nonempty_str(Some(item))) {
    report.push(
      "W107",
      Severity::Warning,
      path,
      None,
      "every item in `tags` must be a non-empty string",
    );
  }
}

fn validate_generated(path: &str, value: &Value, report: &mut OkfValidationReport) {
  let Some(obj) = value.as_object() else {
    report.push(
      "W104",
      Severity::Warning,
      path,
      None,
      "`generated` must be a mapping with `by`",
    );
    return;
  };
  match obj.get("by") {
    Some(by) => validate_actor_value(path, "generated.by", by, "W104", report),
    None => report.push(
      "W104",
      Severity::Warning,
      path,
      None,
      "`generated` is missing required `by` actor",
    ),
  }
  if let Some(at) = obj.get("at")
    && at.as_str().is_none_or(|s| !is_valid_okf_date_or_datetime(s))
  {
    report.push(
      "W104",
      Severity::Warning,
      path,
      None,
      "`generated.at` must be a valid YYYY-MM-DD date or RFC 3339 datetime",
    );
  }
}

fn validate_verified(path: &str, value: &Value, report: &mut OkfValidationReport) {
  let events: Vec<&Value> = match value {
    Value::Array(arr) => arr.iter().collect(),
    Value::Object(_) => vec![value],
    _ => {
      report.push(
        "W105",
        Severity::Warning,
        path,
        None,
        "`verified` must be a verification object or array of verification objects",
      );
      return;
    }
  };
  for event in events {
    let Some(obj) = event.as_object() else {
      report.push(
        "W105",
        Severity::Warning,
        path,
        None,
        "each `verified` entry must be a mapping",
      );
      continue;
    };
    match obj.get("by") {
      Some(by) => validate_actor_value(path, "verified[].by", by, "W105", report),
      None => report.push(
        "W105",
        Severity::Warning,
        path,
        None,
        "`verified` entry is missing required `by` actor",
      ),
    }
    match obj.get("at").and_then(Value::as_str) {
      Some(at) if is_valid_okf_date_or_datetime(at) => {}
      _ => report.push(
        "W105",
        Severity::Warning,
        path,
        None,
        "`verified` entry requires valid `at` date or RFC 3339 datetime",
      ),
    }
  }
}

fn validate_sources(path: &str, value: Option<&Value>, report: &mut OkfValidationReport) -> HashSet<String> {
  let mut declared_ids = HashSet::new();
  let Some(value) = value else {
    return declared_ids;
  };
  let Some(arr) = value.as_array() else {
    report.push(
      "W106",
      Severity::Warning,
      path,
      None,
      "`sources` must be an array of source objects",
    );
    return declared_ids;
  };
  for (idx, item) in arr.iter().enumerate() {
    let Some(obj) = item.as_object() else {
      report.push(
        "W106",
        Severity::Warning,
        path,
        None,
        format!("`sources[{idx}]` must be a mapping"),
      );
      continue;
    };
    if !nonempty_str(obj.get("resource")) {
      report.push(
        "W106",
        Severity::Warning,
        path,
        None,
        format!("`sources[{idx}]` is missing required non-empty `resource`"),
      );
    }
    if let Some(id_val) = obj.get("id") {
      match id_val.as_str() {
        Some(id) if !id.is_empty() && !id.chars().any(|c| c.is_whitespace() || matches!(c, '[' | ']')) => {
          if !declared_ids.insert(id.to_string()) {
            report.push(
              "W106",
              Severity::Warning,
              path,
              None,
              format!("duplicate source id `{id}` in `sources`"),
            );
          }
        }
        _ => {
          report.push(
            "W124",
            Severity::Warning,
            path,
            None,
            format!("`sources[{idx}].id` must be a non-empty identifier without whitespace or brackets"),
          );
        }
      }
    }
  }
  declared_ids
}

fn validate_agent_ref(path: &str, field: &str, value: &Value, report: &mut OkfValidationReport) {
  let Some(obj) = value.as_object() else {
    report.push(
      "W114",
      Severity::Warning,
      path,
      None,
      format!("`{field}` must be a mapping"),
    );
    return;
  };
  let has_resource = obj.contains_key("resource");
  let has_by = obj.contains_key("by");
  if !has_resource && !has_by {
    report.push(
      "W114",
      Severity::Warning,
      path,
      None,
      format!("`{field}` must specify `resource` or `by`"),
    );
    return;
  }
  if has_resource && !nonempty_str(obj.get("resource")) {
    report.push(
      "W114",
      Severity::Warning,
      path,
      None,
      format!("`{field}.resource` must be a non-empty string"),
    );
  }
  if let Some(by) = obj.get("by") {
    validate_actor_value(path, &format!("{field}.by"), by, "W114", report);
  }
}

fn validate_actor_value(path: &str, field: &str, value: &Value, code: &'static str, report: &mut OkfValidationReport) {
  match value.as_str() {
    Some(s) if is_valid_actor(s) => {}
    _ => report.push(
      code,
      Severity::Warning,
      path,
      None,
      format!("`{field}` must match OKF actor format `<human|agent|system|org|tool>:<id>`"),
    ),
  }
}

fn check_unknown_keys(
  path: &str,
  fm: &Map<String, Value>,
  allowed_standard_keys: &[&str],
  report: &mut OkfValidationReport,
) {
  for key in fm.keys() {
    // OKF v0.3 §4.1: Vendor extension keys (`x-*`, including `x-myoxus-*`)
    // produce zero findings.
    if is_vendor_key(key) || allowed_standard_keys.contains(&key.as_str()) {
      continue;
    }
    report.push(
      "W113",
      Severity::Warning,
      path,
      None,
      format!("unknown frontmatter key `{key}`; vendor extensions must use an `x-` prefix"),
    );
  }
}

/// Scan Markdown body (outside fenced code blocks and inline code spans) for
/// relative links/images `[label](target)` / `![alt](target)` and flag broken
/// local targets (`W109`).
fn validate_markdown_body_links(
  path: &str,
  body: &str,
  path_index: &std::collections::HashMap<String, &str>,
  report: &mut OkfValidationReport,
) {
  let mut in_fence = false;
  for (idx, raw_line) in body.lines().enumerate() {
    let line_num = idx + 1;
    let trimmed = raw_line.trim_start();
    if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
      in_fence = !in_fence;
      continue;
    }
    if in_fence {
      continue;
    }
    let clean = strip_inline_code_spans(raw_line);
    let bytes = clean.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
      if bytes[i] == b']' && i + 1 < bytes.len() && bytes[i + 1] == b'(' {
        let start = i + 2;
        if let Some(end_rel) = find_closing_paren(&clean[start..]) {
          let raw_target = clean[start..start + end_rel].trim();
          let target = raw_target
            .strip_prefix('<')
            .and_then(|s| s.strip_suffix('>'))
            .unwrap_or_else(|| raw_target.split_whitespace().next().unwrap_or(""));
          if !target.is_empty() && !target.starts_with('#') && !target.starts_with('/') && !is_external_uri(target) {
            match resolve_relative_path(path, target) {
              Some(resolved) if path_index.contains_key(&resolved.to_ascii_lowercase()) => {}
              _ => {
                report.push(
                  "W109",
                  Severity::Warning,
                  path,
                  Some(line_num),
                  format!("broken relative link target `{target}`"),
                );
              }
            }
          }
          i = start + end_rel + 1;
          continue;
        }
      }
      i += 1;
    }
  }
}

/// Validate OKF footnotes (`W108`): every inline footnote reference `[^id]`
/// must match a declared `sources[].id` entry in frontmatter (OKF v0.3 §11.1),
/// and footnote definitions must not contain raw serialized Virgultum JSON
/// citation payloads.
fn validate_footnotes(path: &str, body: &str, declared_source_ids: &HashSet<String>, report: &mut OkfValidationReport) {
  let mut referenced_ids: Vec<(usize, String)> = Vec::new();
  let mut in_fence = false;

  for (idx, raw_line) in body.lines().enumerate() {
    let line_num = idx + 1;
    let trimmed = raw_line.trim_start();
    if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
      in_fence = !in_fence;
      continue;
    }
    if in_fence {
      continue;
    }
    if let Some(rest) = trimmed.strip_prefix("[^")
      && let Some((id, def_body)) = rest.split_once("]:")
      && !id.is_empty()
      && !id.chars().any(char::is_whitespace)
    {
      let def_trimmed = def_body.trim();
      if def_trimmed.starts_with('{') && def_trimmed.contains("\"type\"") {
        report.push(
          "W108",
          Severity::Warning,
          path,
          Some(line_num),
          format!("footnote `[^{id}]` contains raw serialized JSON citation metadata"),
        );
      }
      continue;
    }

    let clean = strip_inline_code_spans(raw_line);
    let mut scan = clean.as_str();
    while let Some(pos) = scan.find("[^") {
      let after = &scan[pos + 2..];
      if let Some(end) = after.find(']') {
        let id = &after[..end];
        let is_definition = after[end + 1..].starts_with(':');
        if !is_definition && !id.is_empty() && !id.chars().any(char::is_whitespace) {
          referenced_ids.push((line_num, id.to_string()));
        }
        scan = &after[end + 1..];
      } else {
        break;
      }
    }
  }

  let mut warned = HashSet::new();
  for (line_num, id) in referenced_ids {
    if !declared_source_ids.contains(&id) && warned.insert(id.clone()) {
      report.push(
        "W108",
        Severity::Warning,
        path,
        Some(line_num),
        format!("footnote reference `[^{id}]` has no matching `sources[].id`"),
      );
    }
  }
}

fn strip_inline_code_spans(line: &str) -> String {
  let mut out = String::with_capacity(line.len());
  let mut in_code = false;
  for ch in line.chars() {
    if ch == '`' {
      in_code = !in_code;
      out.push(' ');
    } else if !in_code {
      out.push(ch);
    }
  }
  out
}

fn find_closing_paren(s: &str) -> Option<usize> {
  let mut depth = 0usize;
  for (idx, ch) in s.char_indices() {
    match ch {
      '(' => depth += 1,
      ')' => {
        if depth == 0 {
          return Some(idx);
        }
        depth -= 1;
      }
      _ => {}
    }
  }
  None
}

fn nonempty_str(value: Option<&Value>) -> bool {
  value.and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty())
}

fn parse_okf_date_portion(value: &str) -> Option<NaiveDate> {
  if is_valid_okf_date(value) {
    NaiveDate::parse_from_str(value, "%Y-%m-%d").ok()
  } else {
    DateTime::parse_from_rfc3339(value)
      .ok()
      .map(|dt| dt.with_timezone(&Utc).date_naive())
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::index::{IndexEntry, RootIndexInput, SubfolderIndexInput, render_root_index, render_subfolder_index};
  use crate::log::{OkfLogEntry, render_log_md};

  #[test]
  fn valid_okf_bundle_with_myoxus_vendor_keys_has_zero_errors_and_zero_warnings() {
    let mut root_extra = Map::new();
    root_extra.insert("x-myoxus-workspace-id".into(), Value::String("ws-1".into()));
    let root = render_root_index(&RootIndexInput {
      title: "Knowledge Base".into(),
      description: Some("Core docs".into()),
      license: Some("CC-BY-4.0".into()),
      overview_prose: Some("Overview prose.".into()),
      extra_frontmatter: root_extra,
      entries: vec![
        IndexEntry {
          title: "Guides".into(),
          rel_path: "guides/index.md".into(),
          description: None,
          is_folder: true,
        },
        IndexEntry {
          title: "Overview".into(),
          rel_path: "architecture.md".into(),
          description: None,
          is_folder: false,
        },
      ],
    })
    .unwrap();

    let sub = render_subfolder_index(&SubfolderIndexInput {
      title: "Guides".into(),
      overview_prose: None,
      entries: vec![IndexEntry {
        title: "Deploy".into(),
        rel_path: "deploy.md".into(),
        description: None,
        is_folder: false,
      }],
    });

    let concept = "---\ntype: Architecture\ntitle: System Architecture\ndescription: High-level design\nstatus: stable\ntags:\n  - core\nstale_after: \"2026-12-31\"\ngenerated:\n  by: \"system:myoxus\"\n  at: \"2026-06-01T10:00:00Z\"\nverified:\n  - by: \"human:alice\"\n    at: \"2026-06-02\"\nsources:\n  - id: s1\n    resource: guides/deploy.md\nx-myoxus-doc-id: doc-1\nx-myoxus-workspace-id: ws-1\nx-myoxus-classification: internal\nx-myoxus-journal-date: \"2026-06-01\"\n---\n\nSee [Deploy](guides/deploy.md)[^s1] and ![Diagram](assets/arch.png).\n\n[^s1]: Deploy guide\n";
    let deploy = "---\ntype: Runbook\ntitle: Deploy\ndescription: Release steps\nstatus: deprecated\nsuperseded_by: ../architecture.md\n---\n\nUse [Architecture](../architecture.md).\n";
    let log = render_log_md(&[OkfLogEntry {
      date: NaiveDate::from_ymd_opt(2026, 6, 2).unwrap(),
      timestamp: None,
      kind: "published".into(),
      title: "System Architecture".into(),
      rel_path: "architecture.md".into(),
      summary: Some("Initial release".into()),
      actor: Some("Alice".into()),
    }]);

    let report = validate_bundle(&OkfBundleInput {
      markdown_files: vec![
        OkfBundleFile {
          path: "index.md".into(),
          content: root,
        },
        OkfBundleFile {
          path: "guides/index.md".into(),
          content: sub,
        },
        OkfBundleFile {
          path: "architecture.md".into(),
          content: concept.into(),
        },
        OkfBundleFile {
          path: "guides/deploy.md".into(),
          content: deploy.into(),
        },
        OkfBundleFile {
          path: "log.md".into(),
          content: log,
        },
      ],
      asset_paths: vec!["assets/arch.png".into()],
    });

    assert!(
      report.is_clean(),
      "expected zero errors and warnings, got: {:?}",
      report.findings
    );
    assert!(
      !report.findings.iter().any(|f| f.message.contains("x-myoxus-")),
      "x-myoxus-* keys must produce zero findings"
    );

    // Attested Computation standard keys (`runtime`, `parameters`) must produce zero W113 warnings.
    let attested = validate_bundle(&OkfBundleInput {
      markdown_files: vec![
        OkfBundleFile {
          path: "index.md".into(),
          content: "---\nokf_version: \"0.3\"\ntitle: Root\nlicense: MIT\n---\n\n- [Compute](compute.md)\n".into(),
        },
        OkfBundleFile {
          path: "compute.md".into(),
          content: concat!(
            "---\n",
            "type: Attested Computation\n",
            "title: Compute\n",
            "description: Deterministic pipeline.\n",
            "status: stable\n",
            "runtime: \"python:3.12\"\n",
            "parameters:\n  threshold: 0.95\n",
            "---\n\n# Compute\n"
          )
          .into(),
        },
        OkfBundleFile {
          path: "log.md".into(),
          content: "# Change Log\n".into(),
        },
      ],
      asset_paths: vec![],
    });
    assert!(
      attested.is_clean(),
      "Attested Computation standard keys runtime/parameters must emit zero findings: {:?}",
      attested.findings
    );
  }

  #[test]
  fn detects_e002_e004_e005_e006_e007_and_key_warnings() {
    let report = validate_bundle(&OkfBundleInput {
      markdown_files: vec![
        OkfBundleFile {
          path: "index.md".into(),
          content: "---\nokf_version: \"0.1\"\ntitle: Root\n---\n".into(),
        },
        OkfBundleFile {
          path: "sub/index.md".into(),
          content: "---\ntitle: Forbidden\n---\n".into(),
        },
        OkfBundleFile {
          path: "log.md".into(),
          content: "---\ntitle: Bad Log\n---\n\n## 2026-01-01\n\n## 2026-06-01\n\n## Not A Date\n".into(),
        },
        OkfBundleFile {
          path: "dup.md".into(),
          content: "---\ntitle: A\ntitle: B\n---\n".into(),
        },
        OkfBundleFile {
          path: "rules.md".into(),
          content: "---\ntype: Note\ntitle: Rules\nstatus: stable\nsuperseded_by: index.md\ngenerated:\n  by: invalid-actor\nsources:\n  - id: missing-res\nunknown_custom: 1\n---\n\nMissing ref [^nope].\n".into(),
        },
      ],
      asset_paths: vec![],
    });

    let codes: HashSet<&str> = report.findings.iter().map(|f| f.code.as_str()).collect();
    for expected in [
      "E002", "E004", "E005", "E006", "E007", "W104", "W106", "W108", "W111", "W113", "W118",
    ] {
      assert!(
        codes.contains(expected),
        "missing expected code {expected}; got {codes:?}"
      );
    }
  }
}
