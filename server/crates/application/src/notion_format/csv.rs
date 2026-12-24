// SPDX-License-Identifier: AGPL-3.0-or-later
//! Pure Notion CSV database table parser (`NotionDocument` producer).
//!
//! Converts Notion's official "Markdown & CSV" database tables into the exact
//! same neutral [`NotionDocument`] model produced by [`super::parser`] for HTML
//! exports, with typed column inference (Title, Checkbox, Number, Date,
//! DateTime, Status, Select, MultiSelect, URL, Email, Phone, Relation links,
//! Files, RichText) and unambiguous per-row `.md`/`.html` body attachment.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, NaiveDate, NaiveDateTime};

use super::parser::{is_hyphenated_uuid, is_notion_page_path};
use super::{
  NotionDiagnostic, NotionDiagnosticCode, NotionDiagnosticSeverity, NotionDocument, NotionPageBody, NotionProperty,
  NotionPropertyKind, NotionRichTextInline, NotionRow, derive_page_id_from_path, is_safe_external_href,
  is_safe_link_href,
};

const MAX_MALFORMED_ROW_DIAGNOSTICS: usize = 50;

/// Bounded limits for parsing a single Notion CSV database table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotionCsvParseLimits {
  pub max_bytes: usize,
  pub max_columns: usize,
  pub max_rows: usize,
}

impl Default for NotionCsvParseLimits {
  fn default() -> Self {
    Self {
      max_bytes: 16 * 1024 * 1024,
      max_columns: 200,
      max_rows: 50_000,
    }
  }
}

/// Companion row body candidate discovered in a Notion database's subfolder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotionCsvRowBody {
  pub entry_path: String,
  pub page_id: String,
  pub display_title: String,
  pub body: NotionPageBody,
}

/// Result of parsing one Notion CSV database table.
#[derive(Debug, Clone, PartialEq)]
pub struct NotionCsvParseOutcome {
  pub document: Option<NotionDocument>,
  pub diagnostics: Vec<NotionDiagnostic>,
  /// Archive paths of companion row bodies attached to rows of this database
  /// (so workspace importers do not duplicate them as standalone pages).
  pub matched_body_paths: BTreeSet<String>,
}

/// Parse a standalone Notion CSV database table without companion row bodies.
pub fn parse_notion_csv(database_id: &str, title: &str, csv_bytes: &[u8]) -> NotionCsvParseOutcome {
  parse_notion_csv_with_bodies(database_id, title, csv_bytes, &[], NotionCsvParseLimits::default())
}

/// Parse a Notion CSV database table with optional companion row `.md`/`.html`
/// bodies and explicit safety limits.
pub fn parse_notion_csv_with_bodies(
  database_id: &str,
  title: &str,
  csv_bytes: &[u8],
  row_bodies: &[NotionCsvRowBody],
  limits: NotionCsvParseLimits,
) -> NotionCsvParseOutcome {
  let mut diagnostics = Vec::new();
  let mut matched_body_paths = BTreeSet::new();

  if csv_bytes.len() > limits.max_bytes {
    diagnostics.push(NotionDiagnostic::new(
      NotionDiagnosticCode::Unsupported,
      NotionDiagnosticSeverity::Error,
      format!("$.database[{database_id}]"),
      format!("Notion CSV exceeds {} bytes; import aborted", limits.max_bytes),
    ));
    return NotionCsvParseOutcome {
      document: None,
      diagnostics,
      matched_body_paths,
    };
  }

  // Strip optional UTF-8 BOM from Notion CSV exports.
  let clean_bytes = csv_bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(csv_bytes);
  let mut reader = csv::ReaderBuilder::new()
    .has_headers(true)
    .flexible(true)
    .from_reader(clean_bytes);

  let raw_headers = match reader.headers() {
    Ok(headers) => headers.iter().map(|h| h.trim().to_string()).collect::<Vec<_>>(),
    Err(error) => {
      diagnostics.push(NotionDiagnostic::new(
        NotionDiagnosticCode::HtmlInvalid,
        NotionDiagnosticSeverity::Error,
        format!("$.database[{database_id}]"),
        format!("Could not parse Notion CSV header row: {error}"),
      ));
      return NotionCsvParseOutcome {
        document: None,
        diagnostics,
        matched_body_paths,
      };
    }
  };

  if raw_headers.is_empty() || raw_headers.iter().all(|h| h.is_empty()) {
    diagnostics.push(NotionDiagnostic::new(
      NotionDiagnosticCode::HtmlInvalid,
      NotionDiagnosticSeverity::Error,
      format!("$.database[{database_id}]"),
      "Notion CSV had no columns",
    ));
    return NotionCsvParseOutcome {
      document: None,
      diagnostics,
      matched_body_paths,
    };
  }

  if raw_headers.len() > limits.max_columns {
    diagnostics.push(NotionDiagnostic::new(
      NotionDiagnosticCode::Unsupported,
      NotionDiagnosticSeverity::Error,
      format!("$.database[{database_id}]"),
      format!(
        "Notion CSV contains {} columns, exceeding limit {}",
        raw_headers.len(),
        limits.max_columns
      ),
    ));
    return NotionCsvParseOutcome {
      document: None,
      diagnostics,
      matched_body_paths,
    };
  }

  let headers = raw_headers
    .into_iter()
    .enumerate()
    .map(|(index, name)| {
      if name.is_empty() {
        format!("Column {index}")
      } else {
        name
      }
    })
    .collect::<Vec<_>>();
  let column_count = headers.len();

  let mut raw_rows: Vec<Vec<String>> = Vec::new();
  let mut truncated = false;
  let mut malformed_rows = 0usize;
  let mut records_seen = 0usize;
  let max_records_budget = limits.max_rows.saturating_mul(2).max(1_000);

  for (record_index, record) in reader.records().enumerate() {
    records_seen += 1;
    if records_seen > max_records_budget {
      truncated = true;
      break;
    }
    let record = match record {
      Ok(record) => record,
      Err(error) => {
        malformed_rows += 1;
        if malformed_rows <= MAX_MALFORMED_ROW_DIAGNOSTICS {
          diagnostics.push(NotionDiagnostic::new(
            NotionDiagnosticCode::HtmlInvalid,
            NotionDiagnosticSeverity::Warning,
            format!("$.database[{database_id}].rows[{record_index}]"),
            format!("Skipped malformed Notion CSV row: {error}"),
          ));
        }
        continue;
      }
    };
    let mut cells = Vec::with_capacity(column_count);
    for col in 0..column_count {
      cells.push(record.get(col).unwrap_or_default().to_string());
    }
    if cells.iter().all(|cell| cell.trim().is_empty()) {
      continue;
    }
    if raw_rows.len() >= limits.max_rows {
      truncated = true;
      break;
    }
    raw_rows.push(cells);
  }

  if malformed_rows > MAX_MALFORMED_ROW_DIAGNOSTICS {
    diagnostics.push(NotionDiagnostic::new(
      NotionDiagnosticCode::HtmlInvalid,
      NotionDiagnosticSeverity::Warning,
      format!("$.database[{database_id}]"),
      format!(
        "Skipped {} additional malformed Notion CSV rows (diagnostic cap reached)",
        malformed_rows - MAX_MALFORMED_ROW_DIAGNOSTICS
      ),
    ));
  }
  if truncated {
    diagnostics.push(NotionDiagnostic::new(
      NotionDiagnosticCode::Unsupported,
      NotionDiagnosticSeverity::Warning,
      format!("$.database[{database_id}]"),
      format!(
        "Notion CSV exceeded {} rows; remaining rows were truncated",
        limits.max_rows
      ),
    ));
  }

  // Infer Notion property kinds column-by-column. Column 0 is always Title.
  let mut column_kinds = Vec::with_capacity(column_count);
  for (col_idx, header) in headers.iter().enumerate() {
    if col_idx == 0 {
      column_kinds.push(NotionPropertyKind::Title);
      continue;
    }
    let samples = raw_rows
      .iter()
      .filter_map(|row| row.get(col_idx).map(|value| value.trim()).filter(|v| !v.is_empty()))
      .collect::<Vec<_>>();
    column_kinds.push(infer_column_kind(header, &samples));
  }

  let properties = headers
    .iter()
    .zip(column_kinds.iter().copied())
    .map(|(name, kind)| blank_csv_property(name, kind))
    .collect::<Vec<_>>();

  // Index companion row bodies by normalized title so unambiguous row bodies
  // attach their exact Notion page_id (preserving cross-DB relation links).
  let mut bodies_by_title: BTreeMap<String, Vec<&NotionCsvRowBody>> = BTreeMap::new();
  for candidate in row_bodies {
    let key = normalize_title_match_key(&candidate.display_title);
    if !key.is_empty() {
      bodies_by_title.entry(key).or_default().push(candidate);
    }
  }
  let mut row_title_counts: BTreeMap<String, usize> = BTreeMap::new();
  for raw_row in &raw_rows {
    let key = normalize_title_match_key(raw_row.first().map(String::as_str).unwrap_or_default());
    if !key.is_empty() {
      *row_title_counts.entry(key).or_default() += 1;
    }
  }

  let mut rows = Vec::with_capacity(raw_rows.len());
  for (row_index, raw_row) in raw_rows.iter().enumerate() {
    let row_title = raw_row
      .first()
      .map(|value| value.trim().to_string())
      .unwrap_or_default();
    let title_key = normalize_title_match_key(&row_title);

    let (page_id, page_body) = if !row_bodies.is_empty() {
      if title_key.is_empty() {
        diagnostics.push(NotionDiagnostic::new(
          NotionDiagnosticCode::PageBodyMissing,
          NotionDiagnosticSeverity::Info,
          format!("$.database[{database_id}].rows[{row_index}].pageBody"),
          "CSV row title is empty; no companion row page was attached",
        ));
        (format!("{database_id}_row_{row_index}"), None)
      } else {
        let row_count = row_title_counts.get(&title_key).copied().unwrap_or(0);
        match bodies_by_title.get(&title_key).map(Vec::as_slice) {
          Some([candidate]) if row_count == 1 => {
            matched_body_paths.insert(candidate.entry_path.clone());
            (candidate.page_id.clone(), Some(candidate.body.clone()))
          }
          Some(candidates) if candidates.len() > 1 || row_count > 1 => {
            diagnostics.push(NotionDiagnostic::new(
              NotionDiagnosticCode::PageBodyAmbiguous,
              NotionDiagnosticSeverity::Warning,
              format!("$.database[{database_id}].rows[{row_index}].pageBody"),
              format!(
                "Row title '{}' matches multiple companion files or duplicate CSV rows; no body was attached",
                row_title
              ),
            ));
            (format!("{database_id}_row_{row_index}"), None)
          }
          _ => {
            diagnostics.push(NotionDiagnostic::new(
              NotionDiagnosticCode::PageBodyMissing,
              NotionDiagnosticSeverity::Info,
              format!("$.database[{database_id}].rows[{row_index}].pageBody"),
              format!("No companion row page matched CSV row '{row_title}'"),
            ));
            (format!("{database_id}_row_{row_index}"), None)
          }
        }
      }
    } else {
      (format!("{database_id}_row_{row_index}"), None)
    };

    let row_properties = headers
      .iter()
      .zip(column_kinds.iter().copied())
      .enumerate()
      .map(|(col_idx, (name, kind))| {
        let raw = raw_row.get(col_idx).map(String::as_str).unwrap_or_default();
        parse_csv_cell(name, kind, raw, database_id, row_index, &mut diagnostics)
      })
      .collect::<Vec<_>>();

    rows.push(NotionRow {
      page_id,
      title: row_title,
      icon: None,
      cover_url: None,
      page_body,
      properties: row_properties,
    });
  }

  let clean_title = if title.trim().is_empty() {
    "Untitled Notion database".to_string()
  } else {
    title.trim().to_string()
  };

  NotionCsvParseOutcome {
    document: Some(NotionDocument {
      database_id: database_id.to_string(),
      title: clean_title,
      description: None,
      properties,
      rows,
    }),
    diagnostics,
    matched_body_paths,
  }
}

fn blank_csv_property(name: &str, kind: NotionPropertyKind) -> NotionProperty {
  NotionProperty {
    name: name.to_string(),
    kind,
    raw_text: None,
    rich_text: Vec::new(),
    rich_text_lossy: false,
    select_options: Vec::new(),
    date_start: None,
    date_end: None,
    number: None,
    checkbox: None,
    relation_targets: Vec::new(),
    rollup_aggregate: None,
    file_paths: Vec::new(),
    url: None,
    email: None,
    phone: None,
    people: Vec::new(),
    tags: Vec::new(),
  }
}

fn infer_column_kind(header: &str, samples: &[&str]) -> NotionPropertyKind {
  let lower_header = header.trim().to_ascii_lowercase();
  if samples.is_empty() {
    return match lower_header.as_str() {
      "status" | "state" | "stage" | "workflow status" => NotionPropertyKind::Status,
      "done" | "active" | "completed" | "checked" => NotionPropertyKind::Checkbox,
      "email" | "e-mail" => NotionPropertyKind::Email,
      "url" | "website" | "link" => NotionPropertyKind::Url,
      "phone" | "phone number" | "telephone" | "mobile" | "tel" => NotionPropertyKind::Phone,
      "date" | "due" | "due date" | "deadline" => NotionPropertyKind::Date,
      "tag" | "tags" | "label" | "labels" => NotionPropertyKind::MultiSelect,
      "file" | "files" | "files & media" | "attachment" | "attachments" => NotionPropertyKind::Files,
      _ => NotionPropertyKind::RichText,
    };
  }

  // 1. Relation links: `Title (path/to/Row%20<32hex>.md)` or `.html`
  if samples.iter().all(|cell| !parse_csv_relation_targets(cell).is_empty()) {
    return NotionPropertyKind::Relation;
  }

  // 2. Checkbox: Yes/No, True/False, ☑/☐
  if samples.iter().all(|cell| parse_csv_checkbox(cell).is_some()) {
    return NotionPropertyKind::Checkbox;
  }

  // 3. Phone (header-guided before Number so digit-only phone numbers do not
  //    lose leading zeroes by being coerced to floats).
  let is_phone_header = matches!(
    lower_header.as_str(),
    "phone" | "phone number" | "telephone" | "mobile" | "tel"
  );
  if is_phone_header && samples.iter().all(|cell| looks_like_phone(cell)) {
    return NotionPropertyKind::Phone;
  }

  // 4. Number: finite plain numeric values (rejecting leading-zero identifiers/phones)
  if samples.iter().all(|cell| parse_csv_number(cell).is_some()) {
    return NotionPropertyKind::Number;
  }

  // 5. Date vs DateTime
  let parsed_dates = samples
    .iter()
    .map(|cell| parse_csv_date_range(cell))
    .collect::<Option<Vec<_>>>();
  if let Some(dates) = parsed_dates {
    if dates.iter().any(|range| range.has_time) {
      return NotionPropertyKind::DateTime;
    }
    return NotionPropertyKind::Date;
  }

  // 6. Email
  if samples.iter().all(|cell| looks_like_email(cell)) {
    return NotionPropertyKind::Email;
  }

  // 7. URL
  if samples.iter().all(|cell| {
    let lower = cell.to_ascii_lowercase();
    (lower.starts_with("https://") || lower.starts_with("http://"))
      && !cell.chars().any(char::is_whitespace)
      && is_safe_external_href(cell)
  }) {
    return NotionPropertyKind::Url;
  }

  // 8. Files
  let is_file_header = matches!(
    lower_header.as_str(),
    "file"
      | "files"
      | "files & media"
      | "attachment"
      | "attachments"
      | "photo"
      | "photos"
      | "media"
      | "image"
      | "images"
  );
  if (is_file_header && samples.iter().all(|cell| !cell.contains('\n')))
    || samples.iter().all(|cell| looks_like_file_list(cell))
  {
    return NotionPropertyKind::Files;
  }

  // 9. Status (header-guided lifecycle field)
  if matches!(lower_header.as_str(), "status" | "state" | "stage" | "workflow status")
    && samples.iter().all(|cell| !cell.contains('\n') && !cell.contains(','))
  {
    return NotionPropertyKind::Status;
  }

  // 10. MultiSelect (explicit header OR repeated short categorical tokens — never
  //     formatted numbers like "1,200" or unique "Last, First" / prose strings).
  let is_multi_header = matches!(
    lower_header.as_str(),
    "tag" | "tags" | "label" | "labels" | "categories" | "channels" | "topics" | "skills" | "keywords"
  );
  if is_multi_header && samples.iter().all(|cell| !cell.contains('\n')) {
    return NotionPropertyKind::MultiSelect;
  }
  if samples.len() >= 2
    && samples.iter().any(|cell| cell.contains(','))
    && samples
      .iter()
      .all(|cell| !cell.contains('\n') && !looks_like_thousands_number(cell))
  {
    let tokens = samples
      .iter()
      .flat_map(|cell| cell.split(',').map(str::trim))
      .filter(|token| !token.is_empty())
      .collect::<Vec<_>>();
    let distinct = tokens.iter().copied().collect::<BTreeSet<_>>();
    let has_repeated_token = distinct.len() < tokens.len();
    if has_repeated_token
      && distinct.len() <= 32
      && tokens.iter().all(|token| {
        token.chars().count() <= 32
          && !token.ends_with('.')
          && !token.contains(';')
          && !token.contains('!')
          && !token.contains('?')
          && token.split_whitespace().count() <= 3
      })
    {
      return NotionPropertyKind::MultiSelect;
    }
  }

  // 11. Select (single-token categorical columns)
  let is_select_header = matches!(
    lower_header.as_str(),
    "priority"
      | "category"
      | "type"
      | "region"
      | "team"
      | "phase"
      | "owner"
      | "department"
      | "severity"
      | "size"
      | "tier"
      | "level"
  );
  let single_short_tokens = samples
    .iter()
    .all(|cell| !cell.contains('\n') && !cell.contains(',') && cell.chars().count() <= 48 && !cell.ends_with('.'));
  if single_short_tokens {
    let distinct = samples.iter().copied().collect::<BTreeSet<_>>();
    if is_select_header || (samples.len() >= 2 && distinct.len() < samples.len() && distinct.len() <= 25) {
      return NotionPropertyKind::Select;
    }
  }

  NotionPropertyKind::RichText
}

fn parse_csv_cell(
  name: &str,
  kind: NotionPropertyKind,
  raw: &str,
  database_id: &str,
  row_index: usize,
  diagnostics: &mut Vec<NotionDiagnostic>,
) -> NotionProperty {
  let mut property = blank_csv_property(name, kind);
  let trimmed = raw.trim();
  if trimmed.is_empty() {
    return property;
  }
  property.raw_text = Some(trimmed.to_string());
  match kind {
    NotionPropertyKind::Title => {}
    NotionPropertyKind::RichText => {
      property.rich_text.push(NotionRichTextInline::Text {
        text: trimmed.to_string(),
        marks: Vec::new(),
      });
    }
    NotionPropertyKind::Checkbox => {
      property.checkbox = parse_csv_checkbox(trimmed);
    }
    NotionPropertyKind::Number => {
      property.number = parse_csv_number(trimmed);
    }
    NotionPropertyKind::Date | NotionPropertyKind::DateTime => {
      if let Some(range) = parse_csv_date_range(trimmed) {
        property.date_start = Some(range.start);
        property.date_end = range.end;
      } else {
        property.date_start = Some(trimmed.to_string());
      }
    }
    NotionPropertyKind::Select | NotionPropertyKind::Status => {
      property.select_options.push(trimmed.to_string());
    }
    NotionPropertyKind::MultiSelect => {
      let mut seen = std::collections::HashSet::new();
      for part in trimmed.split(',') {
        let token = part.trim();
        if !token.is_empty() && seen.insert(token) {
          property.select_options.push(token.to_string());
        }
      }
    }
    NotionPropertyKind::Url => {
      property.url = Some(trimmed.to_string());
    }
    NotionPropertyKind::Email => {
      property.email = Some(trimmed.to_string());
    }
    NotionPropertyKind::Phone => {
      property.phone = Some(trimmed.to_string());
    }
    NotionPropertyKind::Relation => {
      property.relation_targets = parse_csv_relation_targets(trimmed);
    }
    NotionPropertyKind::Files => {
      let mut seen = std::collections::HashSet::new();
      for part in trimmed.split(',') {
        let token = part.trim();
        if token.is_empty() {
          continue;
        }
        if is_safe_external_href(token) {
          // Preserve external file URLs verbatim without percent-decoding query params.
          if seen.insert(token.to_string()) {
            property.file_paths.push(token.to_string());
          }
          continue;
        }
        match normalize_csv_relative_file_path(token) {
          Some(clean) => {
            if seen.insert(clean.clone()) {
              property.file_paths.push(clean);
            }
          }
          None => {
            diagnostics.push(NotionDiagnostic::new(
              NotionDiagnosticCode::AssetRejected,
              NotionDiagnosticSeverity::Warning,
              format!("$.database[{database_id}].rows[{row_index}].files"),
              "Unsafe file path or disallowed URL scheme in Notion CSV Files cell was skipped",
            ));
          }
        }
      }
    }
    _ => {}
  }
  property
}

fn normalize_csv_relative_file_path(token: &str) -> Option<String> {
  if !is_safe_link_href(token) || token.starts_with('#') {
    return None;
  }
  let path_only = token.split(['?', '#']).next().unwrap_or_default();
  let decoded = urlencoding::decode(path_only).ok()?.into_owned();
  if decoded.contains('\\') || decoded.chars().any(char::is_control) {
    return None;
  }
  let clean = decoded.trim().trim_start_matches("./");
  if clean.is_empty() || clean.starts_with('/') || clean.split('/').any(|segment| segment == "..") {
    return None;
  }
  Some(clean.to_string())
}

fn parse_csv_checkbox(value: &str) -> Option<bool> {
  match value.trim().to_ascii_lowercase().as_str() {
    "yes" | "true" | "☑" | "✓" => Some(true),
    "no" | "false" | "☐" | "✗" => Some(false),
    _ => None,
  }
}

fn parse_csv_number(value: &str) -> Option<f64> {
  let trimmed = value.trim();
  if trimmed.is_empty() || trimmed.starts_with('+') {
    return None;
  }
  // Reject leading-zero multi-digit integers (`01511234`, `0049`) so postal
  // codes and phone numbers are never coerced into floating-point numbers.
  let unsigned = trimmed.strip_prefix('-').unwrap_or(trimmed);
  if unsigned.len() > 1 && unsigned.starts_with('0') && !unsigned.starts_with("0.") {
    return None;
  }
  let parsed = trimmed.parse::<f64>().ok()?;
  parsed.is_finite().then_some(parsed)
}

fn looks_like_phone(value: &str) -> bool {
  let trimmed = value.trim();
  if trimmed.is_empty() || trimmed.len() > 32 || trimmed.contains('\n') {
    return false;
  }
  let mut digits = 0usize;
  for ch in trimmed.chars() {
    if ch.is_ascii_digit() {
      digits += 1;
    } else if !matches!(ch, '+' | '-' | ' ' | '(' | ')' | '.' | '/') {
      return false;
    }
  }
  digits >= 5
}

fn looks_like_thousands_number(value: &str) -> bool {
  let trimmed = value.trim();
  let without_sign = trimmed.strip_prefix('-').unwrap_or(trimmed).trim();
  let without_currency = without_sign
    .trim_start_matches(['$', '€', '£', '¥'])
    .trim_end_matches(['$', '€', '£', '¥'])
    .trim();
  let unsigned = without_currency.strip_prefix('-').unwrap_or(without_currency);
  let mut parts = unsigned.split(',');
  let Some(first) = parts.next() else {
    return false;
  };
  if first.is_empty() || first.len() > 3 || !first.bytes().all(|b| b.is_ascii_digit()) {
    return false;
  }
  let rest = parts.collect::<Vec<_>>();
  if rest.is_empty() {
    return false;
  }
  rest.iter().enumerate().all(|(idx, part)| {
    if idx + 1 == rest.len() {
      let int_part = part.split('.').next().unwrap_or(part);
      let frac_ok = part
        .split_once('.')
        .is_none_or(|(_, frac)| !frac.is_empty() && frac.bytes().all(|b| b.is_ascii_digit()));
      int_part.len() == 3 && int_part.bytes().all(|b| b.is_ascii_digit()) && frac_ok
    } else {
      part.len() == 3 && part.bytes().all(|b| b.is_ascii_digit())
    }
  })
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedCsvDateRange {
  start: String,
  end: Option<String>,
  has_time: bool,
}

fn parse_csv_date_range(value: &str) -> Option<ParsedCsvDateRange> {
  let trimmed = value.trim();
  if trimmed.is_empty() {
    return None;
  }
  let (start_raw, end_raw) = if let Some((left, right)) = trimmed.split_once('→') {
    (left.trim(), Some(right.trim()))
  } else if let Some((left, right)) = trimmed.split_once("->") {
    (left.trim(), Some(right.trim()))
  } else {
    (trimmed, None)
  };
  let (start, start_has_time) = parse_single_notion_date(start_raw)?;
  let (end, end_has_time) = match end_raw.filter(|raw| !raw.is_empty()) {
    Some(raw) => {
      let (parsed, has_time) = parse_single_notion_date(raw)?;
      (Some(parsed), has_time)
    }
    None => (None, false),
  };
  Some(ParsedCsvDateRange {
    start,
    end,
    has_time: start_has_time || end_has_time,
  })
}

fn parse_single_notion_date(raw: &str) -> Option<(String, bool)> {
  let trimmed = raw.trim();
  if trimmed.is_empty() {
    return None;
  }
  // ISO date: YYYY-MM-DD
  if let Ok(date) = NaiveDate::parse_from_str(trimmed, "%Y-%m-%d") {
    return Some((date.format("%Y-%m-%d").to_string(), false));
  }
  // Notion English export date: "December 30, 2026" or "Dec 30, 2026"
  for fmt in ["%B %d, %Y", "%b %d, %Y", "%B %-d, %Y", "%b %-d, %Y"] {
    if let Ok(date) = NaiveDate::parse_from_str(trimmed, fmt) {
      return Some((date.format("%Y-%m-%d").to_string(), false));
    }
  }
  // RFC3339 / ISO-8601 datetime with offset — normalize via `.to_rfc3339()`
  // so lowercase `t`/`z` or space separators always match downstream parsers.
  if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
    return Some((dt.to_rfc3339(), true));
  }
  // Naive ISO datetime: "2026-12-30T09:30:00" or "2026-12-30 09:30"
  for fmt in [
    "%Y-%m-%dT%H:%M:%S",
    "%Y-%m-%dT%H:%M",
    "%Y-%m-%d %H:%M:%S",
    "%Y-%m-%d %H:%M",
  ] {
    if let Ok(dt) = NaiveDateTime::parse_from_str(trimmed, fmt) {
      return Some((dt.format("%Y-%m-%dT%H:%M:%S").to_string(), true));
    }
  }
  // Notion English datetime: "December 30, 2026 9:30 AM" / "Dec 30, 2026 14:15"
  for fmt in [
    "%B %d, %Y %I:%M %p",
    "%b %d, %Y %I:%M %p",
    "%B %d, %Y %H:%M",
    "%b %d, %Y %H:%M",
  ] {
    if let Ok(dt) = NaiveDateTime::parse_from_str(trimmed, fmt) {
      return Some((dt.format("%Y-%m-%dT%H:%M:%S").to_string(), true));
    }
  }
  None
}

fn looks_like_email(value: &str) -> bool {
  let trimmed = value.trim();
  if trimmed.contains("://") || trimmed.chars().any(char::is_whitespace) {
    return false;
  }
  let Some((local, domain)) = trimmed.split_once('@') else {
    return false;
  };
  !local.is_empty()
    && !domain.is_empty()
    && !domain.contains('@')
    && domain.contains('.')
    && !domain.starts_with('.')
    && !domain.ends_with('.')
}

fn looks_like_file_list(value: &str) -> bool {
  const FILE_EXTENSIONS: &[&str] = &[
    ".png", ".jpg", ".jpeg", ".gif", ".webp", ".svg", ".pdf", ".docx", ".xlsx", ".pptx", ".zip", ".txt", ".mp3",
    ".mp4", ".wav",
  ];
  let parts = value
    .split(',')
    .map(str::trim)
    .filter(|part| !part.is_empty())
    .collect::<Vec<_>>();
  if parts.is_empty() {
    return false;
  }
  parts.iter().all(|part| {
    let lower = part.to_ascii_lowercase();
    !lower.starts_with("http://")
      && !lower.starts_with("https://")
      && !lower.contains('\n')
      && FILE_EXTENSIONS.iter().any(|ext| lower.ends_with(ext))
  })
}

/// Extract normalized Notion page IDs from Notion's CSV relation syntax:
/// `Display Title (Relative%20Path/Target%20<32hex>.md)` (single or multiple
/// comma-separated items, supporting arbitrary parentheticals inside display
/// titles and balanced parentheses inside target paths).
///
/// Requires a non-empty display title, safe relative page path (no external or
/// disallowed URL schemes, no `..`, `\`, or control chars), and either a Notion
/// 32-hex/36-UUID identifier or a folder-relative path separator so ordinary
/// prose containing `(notes.md)` is never misclassified as a Relation.
pub(crate) fn parse_csv_relation_targets(cell: &str) -> Vec<String> {
  let trimmed = cell.trim();
  if trimmed.is_empty() {
    return Vec::new();
  }
  let mut targets = Vec::new();
  let mut seen = std::collections::HashSet::new();
  let mut cursor = trimmed;

  while !cursor.is_empty() {
    let Some((page_id, consumed_end)) = match_next_csv_relation_item(cursor) else {
      return Vec::new();
    };
    if seen.insert(page_id.clone()) {
      targets.push(page_id);
    }
    let rest = cursor[consumed_end..].trim_start();
    if rest.is_empty() {
      break;
    }
    let Some(after_comma) = rest.strip_prefix(',') else {
      return Vec::new();
    };
    let next = after_comma.trim_start();
    if next.is_empty() {
      return Vec::new();
    }
    cursor = next;
  }

  targets
}

fn match_next_csv_relation_item(cursor: &str) -> Option<(String, usize)> {
  // Single O(N) forward stack matching balanced `(` / `)` so repeated `"),"`
  // sequences without opening parens cannot trigger quadratic backtracking.
  let mut open_stack: Vec<usize> = Vec::new();
  for (idx, b) in cursor.as_bytes().iter().copied().enumerate() {
    match b {
      b'(' => open_stack.push(idx),
      b')' => {
        let Some(open_idx) = open_stack.pop() else {
          continue;
        };
        let after = cursor[idx + 1..].trim_start();
        if !after.is_empty() && !after.starts_with(',') {
          continue;
        }
        let display_title = cursor[..open_idx].trim();
        if display_title.is_empty() {
          continue;
        }
        let raw_path = cursor[open_idx + 1..idx].trim();
        if let Some(page_id) = parse_valid_csv_relation_path(raw_path) {
          return Some((page_id, idx + 1));
        }
      }
      _ => {}
    }
  }
  None
}

fn parse_valid_csv_relation_path(raw_path: &str) -> Option<String> {
  // Bound candidate slice length so nested balanced parentheses cannot trigger
  // O(N^2) scanning on large text cells.
  if raw_path.len() > 4096
    || !is_safe_link_href(raw_path)
    || is_safe_external_href(raw_path)
    || raw_path.starts_with('#')
  {
    return None;
  }
  let path_only = raw_path.split(['?', '#']).next().unwrap_or_default();
  if !is_notion_page_path(path_only) {
    return None;
  }
  let decoded = urlencoding::decode(path_only).ok()?;
  if decoded.contains('\\')
    || decoded.chars().any(char::is_control)
    || decoded.starts_with('/')
    || decoded.split('/').any(|seg| seg == "..")
  {
    return None;
  }
  let has_notion_id = has_trailing_notion_id(&decoded);
  if !has_notion_id && !decoded.contains('/') {
    return None;
  }
  Some(derive_page_id_from_path(&decoded))
}

fn has_trailing_notion_id(path: &str) -> bool {
  let leaf = path.rsplit('/').next().unwrap_or(path);
  let lower = leaf.to_ascii_lowercase();
  let without_ext = [".markdown", ".html", ".htm", ".md"]
    .into_iter()
    .find_map(|ext| lower.ends_with(ext).then(|| &leaf[..leaf.len() - ext.len()]))
    .unwrap_or(leaf);
  without_ext
    .split_whitespace()
    .rev()
    .any(|token| (token.len() == 32 && token.bytes().all(|b| b.is_ascii_hexdigit())) || is_hyphenated_uuid(token))
}

fn normalize_title_match_key(title: &str) -> String {
  title.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn infers_all_notion_csv_column_types_and_strips_bom() {
    let csv = "\u{feff}Name,Status,Points,Done,Team,Due Date,Email,Website,Phone,Tags,Attachments,Notes\n\
      Migrate Docs,In Progress,5,No,Core Team (Teams%2088888888888888888888888888888888/Core%20Team%208888888888888888888888888888888a.md),2026-12-30,alice@example.test,https://example.test/docs,015112345678,\"backend, urgent\",diagram.png,\"Initial migration, step one\"\n\
      Audit Security,Done,3.5,Yes,Core Team (Teams%2088888888888888888888888888888888/Core%20Team%208888888888888888888888888888888a.md),\"December 20, 2026\",bob@example.test,https://example.test/sec,+49 30 123456,security,spec.pdf,\"Berlin, Germany\"\n";

    let outcome = parse_notion_csv("77777777777777777777777777777777", "Sprint Tracker", csv.as_bytes());
    let doc = outcome.document.expect("csv document");
    assert_eq!(doc.title, "Sprint Tracker");
    assert_eq!(doc.rows.len(), 2);

    let kinds = doc.properties.iter().map(|p| p.kind).collect::<Vec<_>>();
    assert_eq!(
      kinds,
      vec![
        NotionPropertyKind::Title,
        NotionPropertyKind::Status,
        NotionPropertyKind::Number,
        NotionPropertyKind::Checkbox,
        NotionPropertyKind::Relation,
        NotionPropertyKind::Date,
        NotionPropertyKind::Email,
        NotionPropertyKind::Url,
        NotionPropertyKind::Phone,
        NotionPropertyKind::MultiSelect,
        NotionPropertyKind::Files,
        NotionPropertyKind::RichText,
      ]
    );

    let row0 = &doc.rows[0];
    assert_eq!(row0.title, "Migrate Docs");
    assert_eq!(row0.properties[1].select_options, vec!["In Progress".to_string()]);
    assert_eq!(row0.properties[2].number, Some(5.0));
    assert_eq!(row0.properties[3].checkbox, Some(false));
    assert_eq!(
      row0.properties[4].relation_targets,
      vec!["8888888888888888888888888888888a".to_string()]
    );
    assert_eq!(row0.properties[5].date_start.as_deref(), Some("2026-12-30"));
    assert_eq!(row0.properties[6].email.as_deref(), Some("alice@example.test"));
    assert_eq!(row0.properties[7].url.as_deref(), Some("https://example.test/docs"));
    assert_eq!(row0.properties[8].phone.as_deref(), Some("015112345678"));
    assert_eq!(
      row0.properties[9].select_options,
      vec!["backend".to_string(), "urgent".to_string()]
    );
    assert_eq!(row0.properties[10].file_paths, vec!["diagram.png".to_string()]);
    assert_eq!(doc.rows[1].properties[5].date_start.as_deref(), Some("2026-12-20"));
  }

  #[test]
  fn normalizes_rfc3339_datetimes_and_does_not_misclassify_formatted_numbers() {
    let csv = "Name,Scheduled,Budget\n\
      Launch,2026-12-30 09:30:00z,\"$1,200\"\n\
      Review,2026-12-31t10:00:00+02:00,\"$1,200\"\n";
    let outcome = parse_notion_csv("db-dt", "Schedule", csv.as_bytes());
    let doc = outcome.document.expect("csv doc");
    assert_eq!(doc.properties[1].kind, NotionPropertyKind::DateTime);
    assert!(
      doc.rows[0].properties[1]
        .date_start
        .as_deref()
        .is_some_and(|s| s.contains('T')),
      "DateTime must normalize lowercase/space separator to canonical RFC3339: {:?}",
      doc.rows[0].properties[1].date_start
    );
    assert_ne!(
      doc.properties[2].kind,
      NotionPropertyKind::MultiSelect,
      "thousands-formatted currency values must not be split into MultiSelect tokens"
    );
    // Repeated unmatched `),` tokens must finish in linear time (no O(N²) DoS).
    let hostile_parens = "),".repeat(50_000);
    assert!(parse_csv_relation_targets(&hostile_parens).is_empty());
  }

  #[test]
  fn attaches_unique_markdown_row_bodies_and_rejects_ambiguous_titles() {
    let csv = "Name,Active\nCore Team,Yes\nDocs Team,No\n";
    let bodies = vec![NotionCsvRowBody {
      entry_path: "Teams 88888888888888888888888888888888/Core Team 8888888888888888888888888888888a.md".to_string(),
      page_id: "8888888888888888888888888888888a".to_string(),
      display_title: "Core Team".to_string(),
      body: NotionPageBody::markdown(
        "Teams 88888888888888888888888888888888/Core Team 8888888888888888888888888888888a.md",
        "# Core Team\n\nMaintains server storage.\n",
      ),
    }];

    let outcome = parse_notion_csv_with_bodies(
      "88888888888888888888888888888888",
      "Teams",
      csv.as_bytes(),
      &bodies,
      NotionCsvParseLimits::default(),
    );
    let doc = outcome.document.expect("csv document");
    assert_eq!(doc.rows[0].page_id, "8888888888888888888888888888888a");
    assert!(doc.rows[0].page_body.is_some());
    assert!(doc.rows[1].page_body.is_none());
    assert_eq!(outcome.matched_body_paths.len(), 1);
    assert!(
      outcome
        .diagnostics
        .iter()
        .any(|d| d.code == NotionDiagnosticCode::PageBodyMissing.as_str())
    );

    let dup_bodies = vec![bodies[0].clone(), bodies[0].clone()];
    let ambig = parse_notion_csv_with_bodies(
      "88888888888888888888888888888888",
      "Teams",
      csv.as_bytes(),
      &dup_bodies,
      NotionCsvParseLimits::default(),
    );
    let ambig_doc = ambig.document.expect("csv document");
    assert!(ambig_doc.rows[0].page_body.is_none());
    assert!(ambig.matched_body_paths.is_empty());
    assert!(
      ambig
        .diagnostics
        .iter()
        .any(|d| d.code == NotionDiagnosticCode::PageBodyAmbiguous.as_str())
    );
  }

  #[test]
  fn parses_nested_parenthetical_relations_and_rejects_unsafe_or_prose_items() {
    let cell = "Team (EU) (Q4) (Teams/Team%20(1)%2011111111111111111111111111111111.md), Platform (Teams/Platform%2022222222222222222222222222222222.md)";
    assert_eq!(
      parse_csv_relation_targets(cell),
      vec![
        "11111111111111111111111111111111".to_string(),
        "22222222222222222222222222222222".to_string(),
      ]
    );
    assert!(parse_csv_relation_targets("Click (javascript:alert('x.md'))").is_empty());
    assert!(parse_csv_relation_targets("Escape (../../etc/passwd.md)").is_empty());
    assert!(parse_csv_relation_targets("(Teams/NoTitle%2011111111111111111111111111111111.md)").is_empty());
    assert!(parse_csv_relation_targets("See summary (notes.md)").is_empty());
    assert!(parse_csv_relation_targets("Team (Teams/T%2011111111111111111111111111111111.md) trailing").is_empty());
  }

  #[test]
  fn csv_files_cell_rejects_unsafe_paths_and_preserves_signed_urls() {
    let csv = "Name,Files\nItem,\"https://cdn.example.test/doc.pdf?sig=a%2Fb, ../../secret.png, javascript:alert(1), assets/ok.png\"\n";
    let outcome = parse_notion_csv("db-files", "Assets", csv.as_bytes());
    let doc = outcome.document.expect("csv doc");
    assert_eq!(
      doc.rows[0].properties[1].file_paths,
      vec![
        "https://cdn.example.test/doc.pdf?sig=a%2Fb".to_string(),
        "assets/ok.png".to_string()
      ]
    );
    assert_eq!(
      outcome
        .diagnostics
        .iter()
        .filter(|d| d.code == NotionDiagnosticCode::AssetRejected.as_str())
        .count(),
      2
    );
  }

  #[test]
  fn enforces_csv_byte_and_column_limits() {
    let outcome = parse_notion_csv_with_bodies(
      "db-oversize",
      "Oversize",
      b"Name,Value\nA,1\n",
      &[],
      NotionCsvParseLimits {
        max_bytes: 5,
        ..Default::default()
      },
    );
    assert!(outcome.document.is_none());
    assert!(
      outcome
        .diagnostics
        .iter()
        .any(|d| d.code == NotionDiagnosticCode::Unsupported.as_str())
    );
  }
}
