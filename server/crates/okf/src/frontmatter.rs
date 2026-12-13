// SPDX-License-Identifier: AGPL-3.0-or-later
//! Strict YAML 1.2 frontmatter parser and deterministic canonical OKF v0.3
//! YAML emitter.
//!
//! Adapted from `StrictValueVisitor` in `myoxus-contracts`:
//! - Rejects duplicate keys at any nesting depth (`E007`) with 1-based line numbers.
//! - Rejects custom YAML tags, non-finite floats (`.nan`, `.inf`), multiple
//!   YAML documents, and payloads exceeding byte or nesting-depth caps.
//! - Emits canonical YAML 1.2 that double-quotes `okf_version`, timestamps,
//!   actors, and every YAML 1.1/1.2 ambiguous scalar (`yes`, `no`, `on`, `off`,
//!   `y`, `n`, `true`, `false`, `null`, numbers, sexagesimals, legacy octals,
//!   dates) so both YAML 1.2 and YAML 1.1 parsers decode identical values.

use std::collections::{BTreeSet, HashSet};
use std::fmt;

use serde::de::{self, DeserializeSeed};
use serde_json::{Map, Value};

/// Maximum accepted YAML frontmatter block size in bytes (256 KiB).
pub const MAX_FRONTMATTER_BYTES: usize = 256 * 1024;

/// Maximum accepted YAML nesting depth for frontmatter values.
pub const MAX_YAML_DEPTH: usize = 64;

/// Canonical ordering of standard OKF v0.3 top-level keys.
const STANDARD_KEY_ORDER: &[&str] = &[
  "okf_version",
  "type",
  "title",
  "description",
  "status",
  "tags",
  "license",
  "repository",
  "maintainer",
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

/// Canonical ordering of Myoxus OKF v0.3 vendor keys (`x-myoxus-*`, OKF §4.1).
const MYOXUS_VENDOR_KEY_ORDER: &[&str] = &[
  "x-myoxus-doc-id",
  "x-myoxus-workspace-id",
  "x-myoxus-scope",
  "x-myoxus-exported-at",
  "x-myoxus-document-number",
  "x-myoxus-classification",
  "x-myoxus-retention-policy",
  "x-myoxus-language",
  "x-myoxus-audience",
  "x-myoxus-version",
  "x-myoxus-native-status",
  "x-myoxus-journal-date",
];

/// Keys whose string values must always be double-quoted for YAML 1.1/1.2 safety.
const ALWAYS_QUOTED_KEYS: &[&str] = &[
  "okf_version",
  "at",
  "stale_after",
  "by",
  "maintainer",
  "x-myoxus-journal-date",
  "x-myoxus-exported-at",
  "x-myoxus-version",
  "x-myoxus-document-number",
];

/// Return `true` when `key` is an OKF v0.3 vendor extension key (`x-*`, §4.1).
pub fn is_vendor_key(key: &str) -> bool {
  key.starts_with("x-") && key.len() > 2
}

/// Return `true` when `key` is a Myoxus vendor extension key (`x-myoxus-*`).
pub fn is_myoxus_vendor_key(key: &str) -> bool {
  key.starts_with("x-myoxus-") && key.len() > "x-myoxus-".len()
}

/// Errors produced while splitting, parsing, or emitting OKF YAML frontmatter.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FrontmatterError {
  #[error("frontmatter exceeds the {limit}-byte limit")]
  TooLarge { limit: usize },

  #[error("frontmatter opening `---` is not closed by a matching delimiter")]
  UnclosedDelimiter,

  #[error("duplicate YAML key `{key}` at line {line}")]
  DuplicateKey { key: String, line: usize },

  #[error("frontmatter nesting exceeds maximum depth {max_depth}")]
  DepthExceeded { max_depth: usize },

  #[error("frontmatter root must be a YAML mapping")]
  RootMustBeMapping,

  #[error("frontmatter must contain a single YAML document")]
  MultipleDocuments,

  #[error("invalid YAML frontmatter{}: {message}", line.map(|l| format!(" at line {l}")).unwrap_or_default())]
  InvalidYaml { line: Option<usize>, message: String },
}

impl FrontmatterError {
  /// 1-based line number associated with the error, when known.
  pub fn line(&self) -> Option<usize> {
    match self {
      Self::DuplicateKey { line, .. } => Some(*line),
      Self::InvalidYaml { line, .. } => *line,
      Self::UnclosedDelimiter => Some(1),
      _ => None,
    }
  }
}

/// Result of splitting a Markdown document into optional raw YAML frontmatter
/// and body text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SplitDocument<'a> {
  /// Raw YAML content between opening `---` and closing `---`/`...` lines.
  pub frontmatter_raw: Option<&'a str>,
  /// 1-based line number in the source Markdown where `frontmatter_raw` starts
  /// (typically `2`, immediately after line 1's opening `---`).
  pub frontmatter_start_line: usize,
  /// Markdown body following the closing frontmatter delimiter (or full input
  /// when no frontmatter block is present).
  pub body: &'a str,
}

/// Split a Markdown document into optional YAML frontmatter and body without
/// misinterpreting `---` horizontal rules in the body or indented block-scalar
/// lines inside YAML frontmatter.
pub fn split_frontmatter(input: &str) -> Result<SplitDocument<'_>, FrontmatterError> {
  let text = input.strip_prefix('\u{feff}').unwrap_or(input);
  let first_line_end = match text.find('\n') {
    Some(pos) => pos,
    None => {
      return if is_open_delimiter(text) {
        Err(FrontmatterError::UnclosedDelimiter)
      } else {
        Ok(SplitDocument {
          frontmatter_raw: None,
          frontmatter_start_line: 1,
          body: text,
        })
      };
    }
  };
  let first_line = &text[..first_line_end];
  if !is_open_delimiter(first_line) {
    return Ok(SplitDocument {
      frontmatter_raw: None,
      frontmatter_start_line: 1,
      body: text,
    });
  }

  let yaml_start = first_line_end + 1;
  let mut offset = yaml_start;
  let bytes = text.as_bytes();
  while offset <= bytes.len() {
    let line_start = offset;
    let (line, next_offset) = match text[offset..].find('\n') {
      Some(rel) => (&text[offset..offset + rel], offset + rel + 1),
      None => (&text[offset..], bytes.len() + 1),
    };
    if is_close_delimiter(line) {
      let raw = &text[yaml_start..line_start];
      if raw.len() > MAX_FRONTMATTER_BYTES {
        return Err(FrontmatterError::TooLarge {
          limit: MAX_FRONTMATTER_BYTES,
        });
      }
      let body = if next_offset <= bytes.len() {
        &text[next_offset..]
      } else {
        ""
      };
      return Ok(SplitDocument {
        frontmatter_raw: Some(raw),
        frontmatter_start_line: 2,
        body,
      });
    }
    if next_offset > bytes.len() {
      break;
    }
    offset = next_offset;
  }

  Err(FrontmatterError::UnclosedDelimiter)
}

fn is_open_delimiter(line: &str) -> bool {
  let trimmed = line.trim_end_matches('\r').trim_end_matches([' ', '\t']);
  trimmed == "---"
}

fn is_close_delimiter(line: &str) -> bool {
  // Closing delimiters must begin at column 0 (`---` or `...`), so indented
  // YAML block-scalar lines (which always begin with leading whitespace) can
  // never prematurely terminate frontmatter.
  let trimmed = line.trim_end_matches('\r').trim_end_matches([' ', '\t']);
  trimmed == "---" || trimmed == "..."
}

/// Strictly parse a YAML 1.2 frontmatter block into a JSON object mapping.
///
/// `line_offset` is added to 1-based YAML line numbers (pass `0` for raw YAML,
/// or `split.frontmatter_start_line - 1` for Markdown file line numbers).
pub fn parse_frontmatter_yaml(yaml: &str, line_offset: usize) -> Result<Map<String, Value>, FrontmatterError> {
  if yaml.len() > MAX_FRONTMATTER_BYTES {
    return Err(FrontmatterError::TooLarge {
      limit: MAX_FRONTMATTER_BYTES,
    });
  }
  if yaml.trim().is_empty() {
    return Ok(Map::new());
  }

  // Reject explicit custom YAML tags (e.g. `!custom`, `!<tag:...>`) before
  // deserialization so custom tags can never be silently ignored or unwrapped.
  if let Some((line, tag)) = find_custom_yaml_tag(yaml) {
    return Err(FrontmatterError::InvalidYaml {
      line: Some(line + line_offset),
      message: format!("custom YAML tag `{tag}` is not allowed"),
    });
  }

  let mut documents = yaml_serde::Deserializer::from_str(yaml);
  let first = documents.next().ok_or(FrontmatterError::RootMustBeMapping)?;
  let seed = StrictSeed { depth: 0 };
  let value = seed
    .deserialize(first)
    .map_err(|err| map_yaml_error(yaml, line_offset, &err))?;
  if documents.next().is_some() {
    return Err(FrontmatterError::MultipleDocuments);
  }
  match value {
    Value::Object(map) => Ok(map),
    Value::Null => Ok(Map::new()),
    _ => Err(FrontmatterError::RootMustBeMapping),
  }
}

/// Parsed optional frontmatter mapping paired with the remaining Markdown body.
pub type ParsedMarkdownFrontmatter<'a> = (Option<Map<String, Value>>, &'a str);

/// Parse frontmatter directly from a full Markdown document, returning the
/// optional mapping and body slice.
pub fn parse_markdown_frontmatter(input: &str) -> Result<ParsedMarkdownFrontmatter<'_>, FrontmatterError> {
  let split = split_frontmatter(input)?;
  let map = match split.frontmatter_raw {
    Some(raw) => Some(parse_frontmatter_yaml(
      raw,
      split.frontmatter_start_line.saturating_sub(1),
    )?),
    None => None,
  };
  Ok((map, split.body))
}

fn map_yaml_error(yaml: &str, line_offset: usize, error: &yaml_serde::Error) -> FrontmatterError {
  let raw_msg = error.to_string();
  let loc_line = error.location().map(|loc| loc.line());

  if let Some(key) = extract_duplicate_key(&raw_msg) {
    let line = loc_line.or_else(|| find_duplicate_key_line(yaml, &key)).unwrap_or(1) + line_offset;
    return FrontmatterError::DuplicateKey { key, line };
  }
  if raw_msg.contains("FRONTMATTER_DEPTH_EXCEEDED") {
    return FrontmatterError::DepthExceeded {
      max_depth: MAX_YAML_DEPTH,
    };
  }
  if raw_msg.contains("FRONTMATTER_NONFINITE_FLOAT") {
    return FrontmatterError::InvalidYaml {
      line: loc_line.map(|l| l + line_offset),
      message: "non-finite floating point value is not allowed".to_string(),
    };
  }
  FrontmatterError::InvalidYaml {
    line: loc_line.map(|l| l + line_offset),
    message: sanitize_yaml_error_message(&raw_msg),
  }
}

fn extract_duplicate_key(message: &str) -> Option<String> {
  const PREFIX: &str = "FRONTMATTER_DUPLICATE_KEY:";
  let idx = message.find(PREFIX)?;
  let rest = &message[idx + PREFIX.len()..];
  let end = rest.find(" at line ").unwrap_or(rest.len());
  Some(rest[..end].to_string())
}

fn sanitize_yaml_error_message(message: &str) -> String {
  // Strip noisy trailing location if already represented in `line`.
  let base = message.split(" at line ").next().unwrap_or(message).trim();
  if base.is_empty() {
    "malformed YAML syntax".to_string()
  } else {
    base.to_string()
  }
}

/// Fallback scanner to find the 1-based line of the second occurrence of `key:`
/// in raw YAML when the deserializer error does not attach a location.
fn find_duplicate_key_line(yaml: &str, key: &str) -> Option<usize> {
  let mut seen = 0usize;
  for (idx, line) in yaml.lines().enumerate() {
    let trimmed = line.trim_start();
    if trimmed.starts_with('#') {
      continue;
    }
    let candidate = trimmed.strip_prefix("- ").map_or(trimmed, str::trim_start);
    let matches_key = candidate
      .strip_prefix(key)
      .is_some_and(|rest| rest.trim_start().starts_with(':'))
      || candidate
        .strip_prefix(&format!("\"{key}\""))
        .is_some_and(|rest| rest.trim_start().starts_with(':'))
      || candidate
        .strip_prefix(&format!("'{key}'"))
        .is_some_and(|rest| rest.trim_start().starts_with(':'));
    if matches_key {
      seen += 1;
      if seen >= 2 {
        return Some(idx + 1);
      }
    }
  }
  None
}

/// Reject explicit YAML custom tags (`!foo`, `!<...>`, `!!python/...`, etc.)
/// while allowing standard YAML 1.2 JSON-core tags (`!!str`, `!!int`,
/// Scan YAML text for custom/local YAML tags (`!foo`, `!<uri>`, `!!custom`),
/// permitting only standard YAML 1.2 Core Schema tags (`!!str`, `!!int`,
/// `!!float`, `!!bool`, `!!null`, `!!map`, `!!seq`) and ignoring quoted strings
/// (including multiline quoted scalars), comments, plain-scalar `!` characters
/// not at node-start position, and indented block-scalar bodies.
fn find_custom_yaml_tag(yaml: &str) -> Option<(usize, String)> {
  let mut block_scalar_indent: Option<usize> = None;
  let mut in_single = false;
  let mut in_double = false;
  let mut flow_depth = 0usize;
  let mut at_value_start = true;
  let mut after_json_key = false;

  for (idx, raw_line) in yaml.lines().enumerate() {
    let line = raw_line.trim_end_matches('\r');
    let indent = line.bytes().take_while(|&b| b == b' ').count();
    let trimmed = &line[indent..];

    if !in_single && !in_double {
      if let Some(min_indent) = block_scalar_indent {
        if trimmed.is_empty() || indent > min_indent {
          continue;
        }
        block_scalar_indent = None;
      }

      if trimmed.is_empty() || trimmed.starts_with('#') {
        continue;
      }
      if flow_depth == 0 {
        at_value_start = true;
        after_json_key = false;
      }
    }

    // Scan tokens outside single/double quotes and comments, tracking whether
    // the scanner is at a YAML node-start position where `!` denotes a tag.
    let bytes = line.as_bytes();
    let mut i = if in_single || in_double { 0 } else { indent };
    while i < bytes.len() {
      let b = bytes[i];
      if in_single {
        if b == b'\'' {
          if i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
            i += 2;
            continue;
          }
          in_single = false;
          after_json_key = true;
        }
        i += 1;
        continue;
      }
      if in_double {
        if b == b'\\' {
          i = (i + 2).min(bytes.len());
          continue;
        }
        if b == b'"' {
          in_double = false;
          after_json_key = true;
        }
        i += 1;
        continue;
      }
      match b {
        b' ' | b'\t' => i += 1,
        b'\'' if at_value_start => {
          in_single = true;
          at_value_start = false;
          after_json_key = false;
          i += 1;
        }
        b'"' if at_value_start => {
          in_double = true;
          at_value_start = false;
          after_json_key = false;
          i += 1;
        }
        b'#' if i == 0 || bytes[i - 1].is_ascii_whitespace() => break,
        b'[' | b'{' if at_value_start || flow_depth > 0 => {
          flow_depth += 1;
          at_value_start = true;
          after_json_key = false;
          i += 1;
        }
        b']' | b'}' if flow_depth > 0 => {
          flow_depth -= 1;
          at_value_start = false;
          after_json_key = true;
          i += 1;
        }
        b',' if flow_depth > 0 => {
          at_value_start = true;
          after_json_key = false;
          i += 1;
        }
        b':'
          if after_json_key
            || i + 1 == bytes.len()
            || matches!(bytes[i + 1], b' ' | b'\t')
            || (flow_depth > 0 && matches!(bytes[i + 1], b',' | b']' | b'}')) =>
        {
          at_value_start = true;
          after_json_key = false;
          i += 1;
        }
        b'-' | b'?' if at_value_start && (i + 1 == bytes.len() || matches!(bytes[i + 1], b' ' | b'\t')) => {
          at_value_start = true;
          after_json_key = false;
          i += 1;
        }
        b'&' if at_value_start => {
          // Consume `&anchor` token while keeping node-start active so `&a !tag` is caught.
          i += 1;
          while i < bytes.len() && !matches!(bytes[i], b' ' | b'\t' | b',' | b'[' | b']' | b'{' | b'}') {
            i += 1;
          }
          at_value_start = true;
          after_json_key = false;
        }
        b'!' if at_value_start => {
          let start = i;
          while i < bytes.len() && !matches!(bytes[i], b' ' | b'\t' | b',' | b']' | b'}') {
            i += 1;
          }
          let tag = &line[start..i];
          if !is_allowed_core_yaml_tag(tag) {
            return Some((idx + 1, tag.to_string()));
          }
          // A tag may precede another node property (anchor) or the value itself.
          at_value_start = true;
          after_json_key = false;
        }
        _ => {
          at_value_start = false;
          after_json_key = false;
          i += 1;
        }
      }
    }

    // Detect start of a block scalar (`|` or `>` optionally with chomping/indent indicator).
    if !in_single && !in_double && flow_depth == 0 && line_opens_block_scalar(trimmed) {
      block_scalar_indent = Some(indent);
    }
  }
  None
}

fn is_allowed_core_yaml_tag(tag: &str) -> bool {
  matches!(
    tag,
    "!!str" | "!!int" | "!!float" | "!!bool" | "!!null" | "!!map" | "!!seq"
  )
}

fn line_opens_block_scalar(trimmed: &str) -> bool {
  // Look for `: |` or `: >` (or list item `- |` / `- >`) outside quotes.
  let without_comment = strip_unquoted_comment(trimmed).trim_end();
  let tail = if let Some((_, after)) = without_comment.rsplit_once(':') {
    after.trim()
  } else if let Some(after) = without_comment.strip_prefix('-') {
    after.trim()
  } else {
    return false;
  };
  let mut chars = tail.chars();
  let Some(first) = chars.next() else {
    return false;
  };
  if first != '|' && first != '>' {
    return false;
  }
  chars.all(|c| matches!(c, '+' | '-' | '1'..='9'))
}

fn strip_unquoted_comment(line: &str) -> &str {
  let bytes = line.as_bytes();
  let mut in_single = false;
  let mut in_double = false;
  let mut i = 0;
  while i < bytes.len() {
    match bytes[i] {
      b'\'' if !in_double => in_single = !in_single,
      b'"' if !in_single => in_double = !in_double,
      b'\\' if in_double => {
        i += 2;
        continue;
      }
      b'#' if !in_single && !in_double && (i == 0 || bytes[i - 1].is_ascii_whitespace()) => {
        return &line[..i];
      }
      _ => {}
    }
    i += 1;
  }
  line
}

struct StrictSeed {
  depth: usize,
}

impl<'de> DeserializeSeed<'de> for StrictSeed {
  type Value = Value;

  fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
  where
    D: de::Deserializer<'de>,
  {
    if self.depth > MAX_YAML_DEPTH {
      return Err(de::Error::custom("FRONTMATTER_DEPTH_EXCEEDED"));
    }
    deserializer.deserialize_any(StrictValueVisitor { depth: self.depth })
  }
}

struct StrictValueVisitor {
  depth: usize,
}

impl<'de> de::Visitor<'de> for StrictValueVisitor {
  type Value = Value;

  fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    formatter.write_str("a YAML 1.2 frontmatter value")
  }

  fn visit_bool<E>(self, value: bool) -> Result<Self::Value, E> {
    Ok(Value::Bool(value))
  }

  fn visit_i64<E>(self, value: i64) -> Result<Self::Value, E> {
    Ok(Value::Number(value.into()))
  }

  fn visit_u64<E>(self, value: u64) -> Result<Self::Value, E> {
    Ok(Value::Number(value.into()))
  }

  fn visit_f64<E>(self, value: f64) -> Result<Self::Value, E>
  where
    E: de::Error,
  {
    serde_json::Number::from_f64(value)
      .map(Value::Number)
      .ok_or_else(|| E::custom("FRONTMATTER_NONFINITE_FLOAT"))
  }

  fn visit_str<E>(self, value: &str) -> Result<Self::Value, E> {
    Ok(Value::String(value.to_string()))
  }

  fn visit_string<E>(self, value: String) -> Result<Self::Value, E> {
    Ok(Value::String(value))
  }

  fn visit_none<E>(self) -> Result<Self::Value, E> {
    Ok(Value::Null)
  }

  fn visit_unit<E>(self) -> Result<Self::Value, E> {
    Ok(Value::Null)
  }

  fn visit_some<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
  where
    D: de::Deserializer<'de>,
  {
    StrictSeed { depth: self.depth }.deserialize(deserializer)
  }

  fn visit_seq<A>(self, mut sequence: A) -> Result<Self::Value, A::Error>
  where
    A: de::SeqAccess<'de>,
  {
    let next_depth = self.depth + 1;
    if next_depth > MAX_YAML_DEPTH {
      return Err(de::Error::custom("FRONTMATTER_DEPTH_EXCEEDED"));
    }
    let mut values = Vec::new();
    while let Some(value) = sequence.next_element_seed(StrictSeed { depth: next_depth })? {
      values.push(value);
    }
    Ok(Value::Array(values))
  }

  fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
  where
    A: de::MapAccess<'de>,
  {
    let next_depth = self.depth + 1;
    if next_depth > MAX_YAML_DEPTH {
      return Err(de::Error::custom("FRONTMATTER_DEPTH_EXCEEDED"));
    }
    let mut keys = HashSet::new();
    let mut values = Map::new();
    while let Some(key) = map.next_key::<String>()? {
      if !keys.insert(key.clone()) {
        return Err(de::Error::custom(format!("FRONTMATTER_DUPLICATE_KEY:{key}")));
      }
      let value = map.next_value_seed(StrictSeed { depth: next_depth })?;
      values.insert(key, value);
    }
    Ok(Value::Object(values))
  }
}

// ─── Deterministic Canonical OKF YAML Emitter ────────────────────────────────

/// Emit a deterministic canonical OKF v0.3 YAML mapping (without surrounding
/// `---` delimiters).
///
/// Key ordering is canonical: standard OKF keys first, other non-vendor keys
/// alphabetically, and `x-myoxus-*` / `x-*` vendor keys last in deterministic
/// order. Nested objects sort keys deterministically (`id`/`resource`/`by`/`at`
/// first, then alphabetically).
pub fn emit_frontmatter_yaml(map: &Map<String, Value>) -> Result<String, FrontmatterError> {
  let mut out = String::new();
  emit_mapping(&mut out, map, 0, true)?;
  Ok(out)
}

/// Compose a complete Markdown file with canonical OKF YAML frontmatter and
/// normalized body separation.
pub fn compose_markdown(map: &Map<String, Value>, body: &str) -> Result<String, FrontmatterError> {
  let yaml = emit_frontmatter_yaml(map)?;
  let body = body.trim_start_matches('\n');
  if body.is_empty() {
    Ok(format!("---\n{yaml}---\n"))
  } else if body.ends_with('\n') {
    Ok(format!("---\n{yaml}---\n\n{body}"))
  } else {
    Ok(format!("---\n{yaml}---\n\n{body}\n"))
  }
}

fn ordered_keys(map: &Map<String, Value>, top_level: bool) -> Vec<&str> {
  let mut result = Vec::with_capacity(map.len());
  let mut emitted = BTreeSet::new();

  if top_level {
    for &key in STANDARD_KEY_ORDER {
      if map.contains_key(key) && emitted.insert(key) {
        result.push(key);
      }
    }
    // Non-vendor custom keys sorted lexicographically.
    let mut other: Vec<&str> = map
      .keys()
      .map(String::as_str)
      .filter(|key| !emitted.contains(*key) && !is_vendor_key(key))
      .collect();
    other.sort_unstable();
    for key in other {
      if emitted.insert(key) {
        result.push(key);
      }
    }
    // Canonical Myoxus vendor keys in defined order.
    for &key in MYOXUS_VENDOR_KEY_ORDER {
      if map.contains_key(key) && emitted.insert(key) {
        result.push(key);
      }
    }
    // Remaining `x-*` vendor keys sorted lexicographically.
    let mut vendor_rest: Vec<&str> = map
      .keys()
      .map(String::as_str)
      .filter(|key| !emitted.contains(*key))
      .collect();
    vendor_rest.sort_unstable();
    for key in vendor_rest {
      result.push(key);
    }
  } else {
    // Nested OKF objects (`sources[]`, `generated`, `verified[]`, `executor`, `attester`).
    for &key in &["id", "resource", "title", "type", "by", "at", "scope", "note", "notes"] {
      if map.contains_key(key) && emitted.insert(key) {
        result.push(key);
      }
    }
    let mut rest: Vec<&str> = map
      .keys()
      .map(String::as_str)
      .filter(|key| !emitted.contains(*key))
      .collect();
    rest.sort_unstable();
    for key in rest {
      result.push(key);
    }
  }
  result
}

fn emit_mapping(
  out: &mut String,
  map: &Map<String, Value>,
  indent: usize,
  top_level: bool,
) -> Result<(), FrontmatterError> {
  if indent / 2 > MAX_YAML_DEPTH {
    return Err(FrontmatterError::DepthExceeded {
      max_depth: MAX_YAML_DEPTH,
    });
  }
  for key in ordered_keys(map, top_level) {
    let value = &map[key];
    push_indent(out, indent);
    emit_key(out, key);
    out.push(':');
    emit_value_after_colon(out, Some(key), value, indent)?;
  }
  Ok(())
}

fn emit_value_after_colon(
  out: &mut String,
  key: Option<&str>,
  value: &Value,
  indent: usize,
) -> Result<(), FrontmatterError> {
  match value {
    Value::Null => out.push_str(" null\n"),
    Value::Bool(b) => {
      out.push(' ');
      out.push_str(if *b { "true" } else { "false" });
      out.push('\n');
    }
    Value::Number(n) => {
      out.push(' ');
      out.push_str(&n.to_string());
      out.push('\n');
    }
    Value::String(s) => {
      out.push(' ');
      emit_string_scalar(out, key, s);
      out.push('\n');
    }
    Value::Array(items) => {
      if items.is_empty() {
        out.push_str(" []\n");
      } else {
        out.push('\n');
        emit_sequence(out, items, indent + 2)?;
      }
    }
    Value::Object(obj) => {
      if obj.is_empty() {
        out.push_str(" {}\n");
      } else {
        out.push('\n');
        emit_mapping(out, obj, indent + 2, false)?;
      }
    }
  }
  Ok(())
}

fn emit_sequence(out: &mut String, items: &[Value], indent: usize) -> Result<(), FrontmatterError> {
  if indent / 2 > MAX_YAML_DEPTH {
    return Err(FrontmatterError::DepthExceeded {
      max_depth: MAX_YAML_DEPTH,
    });
  }
  for item in items {
    match item {
      Value::Object(obj) if !obj.is_empty() => {
        let keys = ordered_keys(obj, false);
        for (i, key) in keys.into_iter().enumerate() {
          push_indent(out, indent);
          if i == 0 {
            out.push_str("- ");
          } else {
            out.push_str("  ");
          }
          emit_key(out, key);
          out.push(':');
          emit_value_after_colon(out, Some(key), &obj[key], indent + 2)?;
        }
      }
      Value::Array(nested) if !nested.is_empty() => {
        push_indent(out, indent);
        out.push_str("-\n");
        emit_sequence(out, nested, indent + 2)?;
      }
      Value::Object(_) => {
        push_indent(out, indent);
        out.push_str("- {}\n");
      }
      Value::Array(_) => {
        push_indent(out, indent);
        out.push_str("- []\n");
      }
      Value::Null => {
        push_indent(out, indent);
        out.push_str("- null\n");
      }
      Value::Bool(b) => {
        push_indent(out, indent);
        out.push_str(if *b { "- true\n" } else { "- false\n" });
      }
      Value::Number(n) => {
        push_indent(out, indent);
        out.push_str("- ");
        out.push_str(&n.to_string());
        out.push('\n');
      }
      Value::String(s) => {
        push_indent(out, indent);
        out.push_str("- ");
        emit_string_scalar(out, None, s);
        out.push('\n');
      }
    }
  }
  Ok(())
}

fn push_indent(out: &mut String, indent: usize) {
  for _ in 0..indent {
    out.push(' ');
  }
}

fn emit_key(out: &mut String, key: &str) {
  if !key.is_empty()
    && key
      .bytes()
      .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    && !is_yaml_ambiguous_scalar(key)
  {
    out.push_str(key);
  } else {
    emit_double_quoted(out, key);
  }
}

fn emit_string_scalar(out: &mut String, key: Option<&str>, value: &str) {
  let force_quote = key.is_some_and(|k| ALWAYS_QUOTED_KEYS.contains(&k));
  if force_quote || needs_quoting(value) {
    emit_double_quoted(out, value);
  } else {
    out.push_str(value);
  }
}

fn emit_double_quoted(out: &mut String, value: &str) {
  out.push('"');
  for ch in value.chars() {
    match ch {
      '"' => out.push_str("\\\""),
      '\\' => out.push_str("\\\\"),
      '\n' => out.push_str("\\n"),
      '\r' => out.push_str("\\r"),
      '\t' => out.push_str("\\t"),
      '\u{0008}' => out.push_str("\\b"),
      '\u{000C}' => out.push_str("\\f"),
      c if c.is_control() => {
        let code = c as u32;
        if code <= 0xFFFF {
          out.push_str(&format!("\\u{code:04X}"));
        } else {
          out.push_str(&format!("\\U{code:08X}"));
        }
      }
      c => out.push(c),
    }
  }
  out.push('"');
}

/// Return `true` when `value` must be double-quoted in canonical OKF YAML so
/// neither YAML 1.1 nor YAML 1.2 parsers misinterpret it as a non-string scalar
/// or syntax indicator.
pub fn needs_quoting(value: &str) -> bool {
  if value.is_empty() {
    return true;
  }
  if value.trim() != value {
    return true;
  }
  if is_yaml_ambiguous_scalar(value) {
    return true;
  }
  let bytes = value.as_bytes();
  // Leading syntax indicators in YAML.
  if matches!(
    bytes[0],
    b'-'
      | b'?'
      | b':'
      | b','
      | b'['
      | b']'
      | b'{'
      | b'}'
      | b'#'
      | b'&'
      | b'*'
      | b'!'
      | b'|'
      | b'>'
      | b'\''
      | b'"'
      | b'%'
      | b'@'
      | b'`'
  ) {
    return true;
  }
  for (i, ch) in value.char_indices() {
    if ch.is_control() || matches!(ch, '\n' | '\r' | '\t' | '\u{0085}' | '\u{2028}' | '\u{2029}') {
      return true;
    }
    if matches!(
      ch,
      ':' | '#' | '"' | '\'' | '\\' | '[' | ']' | '{' | '}' | ',' | '&' | '*' | '!' | '|' | '>' | '%'
    ) {
      // Quoting any colon/hash/bracket/quote guarantees actors (`human:alice`),
      // URIs (`https://...`, `myoxus://...`), sexagesimals, and inline comments
      // are always unambiguously double-quoted.
      let _ = i;
      return true;
    }
  }
  false
}

/// Return `true` when `value` would be parsed as a non-string scalar (boolean,
/// null, number, legacy octal, sexagesimal, or ISO date/timestamp) in YAML 1.1
/// or YAML 1.2.
pub fn is_yaml_ambiguous_scalar(value: &str) -> bool {
  let lower = value.to_ascii_lowercase();
  if matches!(
    lower.as_str(),
    "y" | "n" | "yes" | "no" | "on" | "off" | "true" | "false" | "null" | "~" | ".nan" | ".inf" | "+.inf" | "-.inf"
  ) {
    return true;
  }
  if looks_like_yaml_number(&lower) || looks_like_sexagesimal(&lower) || looks_like_iso_date(&lower) {
    return true;
  }
  false
}

fn looks_like_yaml_number(lower: &str) -> bool {
  let stripped = lower
    .strip_prefix('+')
    .or_else(|| lower.strip_prefix('-'))
    .unwrap_or(lower);
  if stripped.is_empty() {
    return false;
  }
  // Hex (`0x...`), YAML 1.2 octal (`0o...`), binary (`0b...`), YAML 1.1 legacy octal (`010`).
  if let Some(hex) = stripped.strip_prefix("0x") {
    return !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit() || b == b'_');
  }
  if let Some(oct) = stripped.strip_prefix("0o") {
    return !oct.is_empty() && oct.bytes().all(|b| matches!(b, b'0'..=b'7' | b'_'));
  }
  if let Some(bin) = stripped.strip_prefix("0b") {
    return !bin.is_empty() && bin.bytes().all(|b| matches!(b, b'0' | b'1' | b'_'));
  }
  // Plain decimal integer / float / scientific notation (including `_` digit separators in YAML 1.1).
  let compact: String = stripped.chars().filter(|&c| c != '_').collect();
  if compact.is_empty() {
    return false;
  }
  if compact.bytes().all(|b| b.is_ascii_digit()) {
    return true;
  }
  // Floating point like `0.3`, `.5`, `1e10`, `1.2e-3`.
  let has_digit = compact.bytes().any(|b| b.is_ascii_digit());
  has_digit && compact.parse::<f64>().is_ok()
}

fn looks_like_sexagesimal(lower: &str) -> bool {
  // YAML 1.1 base-60 integers/floats like `12:30`, `1:20:30.5`, `-12:30`.
  let stripped = lower
    .strip_prefix('+')
    .or_else(|| lower.strip_prefix('-'))
    .unwrap_or(lower);
  let mut parts = stripped.split(':');
  let Some(first) = parts.next() else {
    return false;
  };
  let rest: Vec<&str> = parts.collect();
  if rest.is_empty() || first.is_empty() || !first.bytes().all(|b| b.is_ascii_digit()) {
    return false;
  }
  rest.iter().enumerate().all(|(idx, part)| {
    if part.is_empty() {
      return false;
    }
    if idx + 1 == rest.len() {
      // Final segment may have a fractional `.ddd`.
      let mut segs = part.split('.');
      let whole = segs.next().unwrap_or("");
      let frac = segs.next();
      segs.next().is_none()
        && !whole.is_empty()
        && whole.bytes().all(|b| b.is_ascii_digit())
        && frac.is_none_or(|f| !f.is_empty() && f.bytes().all(|b| b.is_ascii_digit()))
    } else {
      part.bytes().all(|b| b.is_ascii_digit())
    }
  })
}

fn looks_like_iso_date(lower: &str) -> bool {
  // `YYYY-MM-DD` (and `YYYY-MM-DD...` timestamps).
  let bytes = lower.as_bytes();
  if bytes.len() < 10 {
    return false;
  }
  bytes[0..4].iter().all(u8::is_ascii_digit)
    && bytes[4] == b'-'
    && bytes[5..7].iter().all(u8::is_ascii_digit)
    && bytes[7] == b'-'
    && bytes[8..10].iter().all(u8::is_ascii_digit)
}

#[cfg(test)]
mod tests {
  use serde_json::json;

  use super::*;

  #[test]
  fn emits_double_quoted_yaml11_ambiguous_scalars_and_roundtrips() {
    let mut map = Map::new();
    map.insert("okf_version".into(), json!("0.3"));
    map.insert("title".into(), json!("yes"));
    map.insert("description".into(), json!("no"));
    map.insert("stale_after".into(), json!("2026-06-30"));
    map.insert(
      "generated".into(),
      json!({ "by": "agent:myoxus", "at": "2026-06-30T12:30:00Z" }),
    );
    map.insert(
      "tags".into(),
      json!([
        "yes",
        "no",
        "on",
        "off",
        "y",
        "n",
        "true",
        "false",
        "null",
        "0.3",
        "010",
        "12:30",
        "2026-06-30",
        "safe-tag"
      ]),
    );
    map.insert("x-myoxus-doc-id".into(), json!("doc-123"));
    map.insert("x-myoxus-version".into(), json!("1.0"));

    let yaml = emit_frontmatter_yaml(&map).expect("emit yaml");
    assert!(yaml.contains("okf_version: \"0.3\"\n"), "yaml={yaml}");
    assert!(yaml.contains("title: \"yes\"\n"), "yaml={yaml}");
    assert!(yaml.contains("description: \"no\"\n"), "yaml={yaml}");
    assert!(yaml.contains("stale_after: \"2026-06-30\"\n"), "yaml={yaml}");
    assert!(yaml.contains("by: \"agent:myoxus\"\n"), "yaml={yaml}");
    assert!(yaml.contains("at: \"2026-06-30T12:30:00Z\"\n"), "yaml={yaml}");
    for quoted in [
      "- \"yes\"\n",
      "- \"no\"\n",
      "- \"on\"\n",
      "- \"off\"\n",
      "- \"y\"\n",
      "- \"n\"\n",
      "- \"true\"\n",
      "- \"false\"\n",
      "- \"null\"\n",
      "- \"0.3\"\n",
      "- \"010\"\n",
      "- \"12:30\"\n",
      "- \"2026-06-30\"\n",
      "- safe-tag\n",
    ] {
      assert!(yaml.contains(quoted), "missing {quoted:?} in:\n{yaml}");
    }
    assert!(yaml.contains("x-myoxus-doc-id: doc-123\n"), "yaml={yaml}");
    assert!(yaml.contains("x-myoxus-version: \"1.0\"\n"), "yaml={yaml}");

    let parsed = parse_frontmatter_yaml(&yaml, 0).expect("round-trip parse");
    assert_eq!(parsed, map);
  }

  #[test]
  fn rejects_duplicate_keys_with_line_numbers_custom_tags_nonfinite_and_depth() {
    let md = "---\ntitle: First\ntags:\n  - a\ntitle: Second\n---\n\nBody\n";
    let err = parse_markdown_frontmatter(md).expect_err("duplicate key must fail");
    match err {
      FrontmatterError::DuplicateKey { key, line } => {
        assert_eq!(key, "title");
        assert!(line >= 2, "expected positive 1-based line number, got {line}");
      }
      other => panic!("expected DuplicateKey, got {other:?}"),
    }

    let nested_dup = "generated:\n  by: human:a\n  by: human:b\n";
    let nested_err = parse_frontmatter_yaml(nested_dup, 0).expect_err("nested duplicate must fail");
    assert!(matches!(nested_err, FrontmatterError::DuplicateKey { ref key, .. } if key == "by"));

    let custom_tag = "title: !custom secret\n";
    assert!(matches!(
      parse_frontmatter_yaml(custom_tag, 0),
      Err(FrontmatterError::InvalidYaml { line: Some(1), .. })
    ));
    assert!(parse_frontmatter_yaml("items:\n  - !evil value\n", 0).is_err());
    assert!(parse_frontmatter_yaml("tags: [alpha, !evil beta]\n", 0).is_err());
    assert!(parse_frontmatter_yaml("tags: [\n  alpha,\n  !evil beta\n]\n", 0).is_err());
    assert!(parse_frontmatter_yaml("title: User's guide\ntype: !evil concept\n", 0).is_err());
    assert!(parse_frontmatter_yaml("title: &anchor !evil value\n", 0).is_err());
    assert!(parse_frontmatter_yaml("meta: {\"a\":!evil 1}\n", 0).is_err());
    assert!(parse_frontmatter_yaml("meta: {\"a\":\"[\"}\nitems:\n  - !evil boom\n", 0).is_err());

    // Valid YAML 1.2 plain scalars (including apostrophes and brackets),
    // JSON-adjacent flow mappings, and multiline quoted strings containing `!`
    // must NOT be rejected as custom tags.
    let valid_bangs = concat!(
      "title: Notice ! Please read\n",
      "description: Fix [!important] CSS rule - !breaking, !ok\n",
      "owner: Alice's guide\n",
      "remark: \"Bob's note: !important\"\n",
      "meta: {\"a\":\"hello, !important\"}\n",
      "notes: \"First line\n",
      "  !important second line\"\n",
      "single: 'Line 1\n",
      "  !not-a-tag line 2'\n",
    );
    let parsed_bangs = parse_frontmatter_yaml(valid_bangs, 0).expect("valid ! text must parse");
    assert_eq!(parsed_bangs["title"], "Notice ! Please read");
    assert_eq!(
      parsed_bangs["description"],
      "Fix [!important] CSS rule - !breaking, !ok"
    );
    assert_eq!(parsed_bangs["owner"], "Alice's guide");
    assert_eq!(parsed_bangs["remark"], "Bob's note: !important");

    assert!(parse_frontmatter_yaml("score: .nan\n", 0).is_err());
    assert!(parse_frontmatter_yaml("score: .inf\n", 0).is_err());

    let too_deep = format!(
      "a: {}1{}",
      "[".repeat(MAX_YAML_DEPTH + 2),
      "]".repeat(MAX_YAML_DEPTH + 2)
    );
    assert!(parse_frontmatter_yaml(&too_deep, 0).is_err());

    let oversized = format!("title: \"{}\"\n", "x".repeat(MAX_FRONTMATTER_BYTES + 16));
    assert!(matches!(
      parse_frontmatter_yaml(&oversized, 0),
      Err(FrontmatterError::TooLarge { .. })
    ));
  }

  #[test]
  fn split_frontmatter_preserves_block_scalars_with_indented_dashes_and_body_hr() {
    let md = "---\ntitle: Example\ndescription: |\n  line one\n  ---\n  line two\n---\n\nBody\n\n---\n\nAfter HR\n";
    let (fm, body) = parse_markdown_frontmatter(md).expect("parse block scalar");
    let fm = fm.expect("frontmatter present");
    assert_eq!(fm["title"], "Example");
    assert_eq!(fm["description"], "line one\n---\nline two\n");
    assert!(body.contains("Body"));
    assert!(body.contains("After HR"));
  }
}
