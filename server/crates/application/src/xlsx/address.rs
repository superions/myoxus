// SPDX-License-Identifier: AGPL-3.0-or-later

//! Strict A1 coordinate/range parsing, visible-sheet resolution, and bounded
//! UTF-8 CSV/TSV <-> XLSX conversion helpers.

use std::borrow::Cow;

use bytes::Bytes;
use myoxus_domain::workbook::CellRange;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::{
  CellInput, Language, MAX_XLSX_BYTES, SheetVisibility, WorkbookError, WorkbookRevision, XLSX_MIME, adapter,
  prepare_xlsx, view::SheetInfo,
};

pub const MAX_CSV_BYTES: usize = 8 << 20;
pub const MAX_CSV_CELLS: usize = 200_000;
pub const MAX_CSV_ROWS: usize = 100_000;
pub const MAX_CSV_COLUMNS: usize = 1_024;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum AddressError {
  #[error("invalid A1 coordinate or range")]
  InvalidAddress,
  #[error("coordinate exceeds Excel worksheet bounds")]
  OutOfBounds,
  #[error("sheet selector is empty")]
  EmptySheetSelector,
  #[error("worksheet not found")]
  SheetNotFound,
  #[error("hidden or unsupported worksheet cannot be addressed")]
  HiddenSheet,
  #[error("sheet selector is ambiguous")]
  AmbiguousSheet,
  #[error("conflicting sheet selectors between range and sheet parameter")]
  ConflictingSheet,
  #[error("invalid sheet name")]
  InvalidSheetName,
  #[error("invalid CSV input: {0}")]
  InvalidCsv(&'static str),
  #[error("CSV payload exceeds processing limits")]
  LimitExceeded,
  #[error("invalid workbook package")]
  InvalidPackage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellAddress {
  pub row: u32,
  pub column: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct A1Range {
  pub sheet: Option<String>,
  pub start_row: u32,
  pub start_column: u32,
  pub rows: u32,
  pub columns: u32,
}

impl A1Range {
  pub fn into_cell_range(self, sheet_id: Uuid) -> Result<CellRange, AddressError> {
    let range = CellRange {
      sheet_id,
      row: self.start_row,
      column: self.start_column,
      rows: self.rows,
      columns: self.columns,
    };
    validate_cell_range(range)?;
    Ok(range)
  }
}

pub fn validate_cell_range(range: CellRange) -> Result<(), AddressError> {
  if range.rows == 0 || range.columns == 0 {
    return Err(AddressError::InvalidAddress);
  }
  let end_row = range.row.checked_add(range.rows).ok_or(AddressError::OutOfBounds)?;
  let end_col = range
    .column
    .checked_add(range.columns)
    .ok_or(AddressError::OutOfBounds)?;
  if end_row > CellRange::MAX_ROWS || end_col > CellRange::MAX_COLUMNS {
    return Err(AddressError::OutOfBounds);
  }
  Ok(())
}

/// Convert a 0-based column index (`0..16_384`) into uppercase Excel letters (`A..=XFD`).
pub fn column_to_letters(column: u32) -> Result<String, AddressError> {
  if column >= CellRange::MAX_COLUMNS {
    return Err(AddressError::OutOfBounds);
  }
  let mut n = column + 1;
  let mut buf = Vec::with_capacity(3);
  while n > 0 {
    n -= 1;
    buf.push(b'A' + (n % 26) as u8);
    n /= 26;
  }
  buf.reverse();
  String::from_utf8(buf).map_err(|_| AddressError::InvalidAddress)
}

/// Convert Excel column letters (`A..=XFD`, case-insensitive) into a 0-based column index.
pub fn letters_to_column(letters: &str) -> Result<u32, AddressError> {
  if letters.is_empty() || letters.len() > 3 || !letters.bytes().all(|b| b.is_ascii_alphabetic()) {
    return Err(AddressError::InvalidAddress);
  }
  let mut col: u32 = 0;
  for byte in letters.bytes() {
    let digit = (byte.to_ascii_uppercase() - b'A') as u32 + 1;
    col = col
      .checked_mul(26)
      .and_then(|v| v.checked_add(digit))
      .ok_or(AddressError::OutOfBounds)?;
  }
  let zero_based = col.checked_sub(1).ok_or(AddressError::InvalidAddress)?;
  if zero_based >= CellRange::MAX_COLUMNS {
    return Err(AddressError::OutOfBounds);
  }
  Ok(zero_based)
}

/// Format a 0-based cell coordinate as A1 (e.g., `(0, 0)` -> `"A1"`).
pub fn format_cell(row: u32, column: u32) -> Result<String, AddressError> {
  if row >= CellRange::MAX_ROWS {
    return Err(AddressError::OutOfBounds);
  }
  let col = column_to_letters(column)?;
  Ok(format!("{col}{}", row + 1))
}

/// Format a 0-based rectangular range as A1 (e.g., `B2:F20` or `A1` for 1x1).
pub fn format_range(row: u32, column: u32, rows: u32, columns: u32) -> Result<String, AddressError> {
  if rows == 0 || columns == 0 {
    return Err(AddressError::InvalidAddress);
  }
  let end_row = row
    .checked_add(rows - 1)
    .filter(|&r| r < CellRange::MAX_ROWS)
    .ok_or(AddressError::OutOfBounds)?;
  let end_col = column
    .checked_add(columns - 1)
    .filter(|&c| c < CellRange::MAX_COLUMNS)
    .ok_or(AddressError::OutOfBounds)?;
  let start = format_cell(row, column)?;
  if rows == 1 && columns == 1 {
    return Ok(start);
  }
  let end = format_cell(end_row, end_col)?;
  Ok(format!("{start}:{end}"))
}

/// Format a sheet-qualified A1 range (e.g., `Sheet1!A1:D10` or `'Q1 Plan'!A1:D10`).
pub fn format_sheet_range(
  sheet_name: &str,
  row: u32,
  column: u32,
  rows: u32,
  columns: u32,
) -> Result<String, AddressError> {
  let range = format_range(row, column, rows, columns)?;
  Ok(format!("{}!{range}", quote_sheet_name(sheet_name)))
}

/// Quote a worksheet name for A1 references whenever Excel syntax requires it.
pub fn quote_sheet_name(name: &str) -> String {
  if !needs_quoting(name) {
    return name.to_string();
  }
  format!("'{}'", name.replace('\'', "''"))
}

fn needs_quoting(name: &str) -> bool {
  if name.is_empty() {
    return true;
  }
  let bytes = name.as_bytes();
  if !(bytes[0].is_ascii_alphabetic() || bytes[0] == b'_') {
    return true;
  }
  if !bytes
    .iter()
    .all(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'.')
  {
    return true;
  }
  if name.eq_ignore_ascii_case("true")
    || name.eq_ignore_ascii_case("false")
    || name.eq_ignore_ascii_case("r")
    || name.eq_ignore_ascii_case("c")
  {
    return true;
  }
  // Any unquoted name that looks like an A1 cell or R1C1 coordinate must be quoted.
  parse_bare_cell(name).is_ok() || looks_like_r1c1(name)
}

fn looks_like_r1c1(name: &str) -> bool {
  let upper = name.to_ascii_uppercase();
  let Some(rest) = upper.strip_prefix('R') else {
    return false;
  };
  let Some((r_digits, c_digits)) = rest.split_once('C') else {
    return false;
  };
  !r_digits.is_empty()
    && r_digits.bytes().all(|b| b.is_ascii_digit())
    && !c_digits.is_empty()
    && c_digits.bytes().all(|b| b.is_ascii_digit())
}

/// Unquote a worksheet prefix from an A1 reference, unescaping `''` -> `'`.
pub fn unquote_sheet_name(raw: &str) -> Result<String, AddressError> {
  if raw.is_empty() {
    return Err(AddressError::InvalidAddress);
  }
  if let Some(inner) = raw.strip_prefix('\'') {
    let Some(body) = inner.strip_suffix('\'') else {
      return Err(AddressError::InvalidAddress);
    };
    if body.is_empty() {
      return Err(AddressError::InvalidAddress);
    }
    let mut out = String::with_capacity(body.len());
    let mut chars = body.chars().peekable();
    while let Some(ch) = chars.next() {
      if ch == '\'' {
        if chars.next() != Some('\'') {
          return Err(AddressError::InvalidAddress);
        }
        out.push('\'');
      } else {
        out.push(ch);
      }
    }
    Ok(out)
  } else {
    if raw.contains('\'') || raw.contains('!') || raw.chars().any(char::is_whitespace) {
      return Err(AddressError::InvalidAddress);
    }
    Ok(raw.to_string())
  }
}

fn split_sheet_prefix(input: &str) -> Result<(Option<String>, &str), AddressError> {
  let trimmed = input.trim();
  if trimmed.is_empty() {
    return Err(AddressError::InvalidAddress);
  }
  if let Some(after_open) = trimmed.strip_prefix('\'') {
    let bytes = after_open.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
      if bytes[i] == b'\'' {
        if i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
          i += 2;
          continue;
        }
        if i + 1 < bytes.len() && bytes[i + 1] == b'!' {
          let sheet_raw = &trimmed[..=i + 1];
          let rest = &trimmed[i + 3..];
          if rest.is_empty() {
            return Err(AddressError::InvalidAddress);
          }
          let name = unquote_sheet_name(sheet_raw)?;
          return Ok((Some(name), rest));
        }
        return Err(AddressError::InvalidAddress);
      }
      i += 1;
    }
    return Err(AddressError::InvalidAddress);
  }
  if let Some((sheet_raw, rest)) = trimmed.split_once('!') {
    if rest.is_empty() {
      return Err(AddressError::InvalidAddress);
    }
    let name = unquote_sheet_name(sheet_raw)?;
    return Ok((Some(name), rest));
  }
  Ok((None, trimmed))
}

fn parse_bare_cell(token: &str) -> Result<CellAddress, AddressError> {
  if token.is_empty() || token.contains('!') || token.contains(':') {
    return Err(AddressError::InvalidAddress);
  }
  let mut rest = token;
  if let Some(stripped) = rest.strip_prefix('$') {
    rest = stripped;
  }
  let col_end = rest.bytes().take_while(|b| b.is_ascii_alphabetic()).count();
  if col_end == 0 || col_end > 3 {
    return Err(AddressError::InvalidAddress);
  }
  let col_str = &rest[..col_end];
  rest = &rest[col_end..];
  if let Some(stripped) = rest.strip_prefix('$') {
    rest = stripped;
  }
  if rest.is_empty() || rest.len() > 7 || !rest.bytes().all(|b| b.is_ascii_digit()) || rest.starts_with('0') {
    return Err(AddressError::InvalidAddress);
  }
  let column = letters_to_column(col_str)?;
  let row_1based: u32 = rest.parse().map_err(|_| AddressError::OutOfBounds)?;
  if row_1based == 0 || row_1based > CellRange::MAX_ROWS {
    return Err(AddressError::OutOfBounds);
  }
  Ok(CellAddress {
    row: row_1based - 1,
    column,
  })
}

/// Parse a strict single A1 cell address, optionally prefixed by a worksheet name
/// (`A1`, `$B$5`, `Sheet1!C10`, `'Q1 ''26'' Plan'!D4`). Rejects ranges (`A1:B2`).
pub fn parse_a1_cell(input: &str) -> Result<(Option<String>, CellAddress), AddressError> {
  let (sheet, body) = split_sheet_prefix(input)?;
  if body.contains(':') {
    return Err(AddressError::InvalidAddress);
  }
  let cell = parse_bare_cell(body)?;
  Ok((sheet, cell))
}

/// Parse a strict A1 coordinate or rectangular range, optionally sheet-qualified
/// (`A1`, `B2:F20`, `'Sheet Name'!A1:D10`). Normalizes reversed corners (e.g., `D4:B2` -> `B2:D4`).
pub fn parse_a1_range(input: &str) -> Result<A1Range, AddressError> {
  let (sheet, body) = split_sheet_prefix(input)?;
  if let Some((left, right)) = body.split_once(':') {
    if right.contains(':') {
      return Err(AddressError::InvalidAddress);
    }
    let start = parse_bare_cell(left)?;
    let (right_sheet, right_body) = split_sheet_prefix(right)?;
    if let Some(rs) = right_sheet {
      if sheet.as_deref() != Some(rs.as_str()) {
        return Err(AddressError::ConflictingSheet);
      }
    }
    let end = parse_bare_cell(right_body)?;
    let min_row = start.row.min(end.row);
    let max_row = start.row.max(end.row);
    let min_col = start.column.min(end.column);
    let max_col = start.column.max(end.column);
    Ok(A1Range {
      sheet,
      start_row: min_row,
      start_column: min_col,
      rows: max_row - min_row + 1,
      columns: max_col - min_col + 1,
    })
  } else {
    let cell = parse_bare_cell(body)?;
    Ok(A1Range {
      sheet,
      start_row: cell.row,
      start_column: cell.column,
      rows: 1,
      columns: 1,
    })
  }
}

/// Resolve a sheet selector by UUID or exact visible worksheet name.
/// Hidden and very-hidden worksheets are always rejected fail-closed.
pub fn resolve_visible_sheet<'a>(sheets: &'a [SheetInfo], selector: &str) -> Result<&'a SheetInfo, AddressError> {
  if selector.is_empty() {
    return Err(AddressError::EmptySheetSelector);
  }
  let by_id = Uuid::parse_str(selector)
    .ok()
    .and_then(|uuid| sheets.iter().find(|s| s.id == uuid));
  let mut by_name = sheets.iter().filter(|s| s.name == selector);
  let first_name = by_name.next();
  if by_name.next().is_some() {
    return Err(AddressError::AmbiguousSheet);
  }
  let matched = match (by_id, first_name) {
    (Some(id_match), Some(name_match)) if id_match.id != name_match.id => {
      return Err(AddressError::AmbiguousSheet);
    }
    (Some(id_match), _) => id_match,
    (None, Some(name_match)) => name_match,
    (None, None) => return Err(AddressError::SheetNotFound),
  };
  if matched.visibility != SheetVisibility::Visible {
    return Err(AddressError::HiddenSheet);
  }
  Ok(matched)
}

/// Resolve a worksheet + rectangular range from either A1 notation or explicit
/// 0-based coordinates `(row, column, rows, columns)`.
pub fn resolve_range_target<'a>(
  sheets: &'a [SheetInfo],
  sheet_selector: Option<&str>,
  a1: Option<&str>,
  zero_based: Option<(u32, u32, u32, u32)>,
) -> Result<(&'a SheetInfo, CellRange), AddressError> {
  match (a1, zero_based) {
    (Some(_), Some(_)) | (None, None) => Err(AddressError::InvalidAddress),
    (Some(range_text), None) => {
      let parsed = parse_a1_range(range_text)?;
      let sheet = match (sheet_selector, parsed.sheet.as_deref()) {
        (Some(explicit), Some(inline)) => {
          let s1 = resolve_visible_sheet(sheets, explicit)?;
          let s2 = resolve_visible_sheet(sheets, inline)?;
          if s1.id != s2.id {
            return Err(AddressError::ConflictingSheet);
          }
          s1
        }
        (Some(explicit), None) => resolve_visible_sheet(sheets, explicit)?,
        (None, Some(inline)) => resolve_visible_sheet(sheets, inline)?,
        (None, None) => default_visible_sheet(sheets)?,
      };
      let cell_range = parsed.into_cell_range(sheet.id)?;
      Ok((sheet, cell_range))
    }
    (None, Some((row, column, rows, columns))) => {
      let sheet = match sheet_selector {
        Some(explicit) => resolve_visible_sheet(sheets, explicit)?,
        None => default_visible_sheet(sheets)?,
      };
      let cell_range = CellRange {
        sheet_id: sheet.id,
        row,
        column,
        rows,
        columns,
      };
      validate_cell_range(cell_range)?;
      Ok((sheet, cell_range))
    }
  }
}

/// Resolve a single visible worksheet + 0-based cell coordinate from A1 or `(row, column)`.
pub fn resolve_cell_target<'a>(
  sheets: &'a [SheetInfo],
  sheet_selector: Option<&str>,
  a1: Option<&str>,
  zero_based: Option<(u32, u32)>,
) -> Result<(&'a SheetInfo, CellAddress), AddressError> {
  match (a1, zero_based) {
    (Some(_), Some(_)) | (None, None) => Err(AddressError::InvalidAddress),
    (Some(cell_text), None) => {
      let (inline_sheet, address) = parse_a1_cell(cell_text)?;
      let sheet = match (sheet_selector, inline_sheet.as_deref()) {
        (Some(explicit), Some(inline)) => {
          let s1 = resolve_visible_sheet(sheets, explicit)?;
          let s2 = resolve_visible_sheet(sheets, inline)?;
          if s1.id != s2.id {
            return Err(AddressError::ConflictingSheet);
          }
          s1
        }
        (Some(explicit), None) => resolve_visible_sheet(sheets, explicit)?,
        (None, Some(inline)) => resolve_visible_sheet(sheets, inline)?,
        (None, None) => default_visible_sheet(sheets)?,
      };
      Ok((sheet, address))
    }
    (None, Some((row, column))) => {
      if row >= CellRange::MAX_ROWS || column >= CellRange::MAX_COLUMNS {
        return Err(AddressError::OutOfBounds);
      }
      let sheet = match sheet_selector {
        Some(explicit) => resolve_visible_sheet(sheets, explicit)?,
        None => default_visible_sheet(sheets)?,
      };
      Ok((sheet, CellAddress { row, column }))
    }
  }
}

pub fn default_visible_sheet(sheets: &[SheetInfo]) -> Result<&SheetInfo, AddressError> {
  sheets
    .iter()
    .find(|s| s.active && s.visibility == SheetVisibility::Visible)
    .or_else(|| sheets.iter().find(|s| s.visibility == SheetVisibility::Visible))
    .ok_or(AddressError::SheetNotFound)
}

/// Validate an Excel worksheet name (non-empty, trimmed, <= 31 UTF-16 code units,
/// no forbidden characters `: \ / ? * [ ]`, no leading/trailing apostrophe).
pub fn validate_sheet_name(name: &str) -> Result<(), AddressError> {
  if name.is_empty()
    || name.trim() != name
    || name.encode_utf16().count() > 31
    || name.starts_with('\'')
    || name.ends_with('\'')
    || name
      .chars()
      .any(|c| c.is_control() || matches!(c, ':' | '\\' | '/' | '?' | '*' | '[' | ']'))
  {
    return Err(AddressError::InvalidSheetName);
  }
  Ok(())
}

#[derive(Debug, Clone)]
pub struct CsvImportOptions {
  pub sheet_name: Option<String>,
  pub delimiter: Option<u8>,
  pub parse_types: bool,
}

impl Default for CsvImportOptions {
  fn default() -> Self {
    Self {
      sheet_name: None,
      delimiter: None,
      parse_types: true,
    }
  }
}

#[derive(Debug, Clone)]
pub struct CsvMatrix {
  pub sheet_name: String,
  pub rows: Vec<Vec<CellInput>>,
  pub row_count: u32,
  pub column_count: u32,
  pub delimiter: u8,
}

#[derive(Debug, Clone, Copy)]
pub struct CsvExportOptions {
  pub delimiter: u8,
  pub escape_formulas: bool,
  pub language: Language,
}

impl Default for CsvExportOptions {
  fn default() -> Self {
    Self {
      delimiter: b',',
      escape_formulas: false,
      language: Language::En,
    }
  }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CsvExport {
  pub sheet_id: Uuid,
  pub sheet_name: String,
  pub row_count: u32,
  pub column_count: u32,
  pub csv: String,
  pub sha256: String,
}

/// Neutralize leading spreadsheet formula triggers (`=`, `+`, `-`, `@`, `\t`, `\r`)
/// for CSV export when `escape_formulas` is enabled.
pub fn escape_csv_formula(value: &str) -> Cow<'_, str> {
  if value
    .as_bytes()
    .first()
    .is_some_and(|b| matches!(b, b'=' | b'+' | b'-' | b'@' | b'\t' | b'\r'))
  {
    Cow::Owned(format!("'{value}"))
  } else {
    Cow::Borrowed(value)
  }
}

pub fn validate_csv_delimiter(delimiter: u8) -> Result<u8, AddressError> {
  match delimiter {
    b',' | b';' | b'\t' | b'|' => Ok(delimiter),
    _ => Err(AddressError::InvalidCsv("unsupported delimiter")),
  }
}

/// Auto-detect `,`, `;`, or `\t` from up to the first 10 non-empty lines outside quoted fields.
pub fn detect_csv_delimiter(text: &str) -> u8 {
  let candidates = [b',', b';', b'\t'];
  let mut scores = [0usize; 3];
  for line in text.lines().filter(|l| !l.trim().is_empty()).take(10) {
    let mut in_quotes = false;
    for byte in line.bytes() {
      if byte == b'"' {
        in_quotes = !in_quotes;
      } else if !in_quotes {
        for (idx, &cand) in candidates.iter().enumerate() {
          if byte == cand {
            scores[idx] += 1;
          }
        }
      }
    }
  }
  let (best_idx, &best_score) = scores
    .iter()
    .enumerate()
    .max_by_key(|&(_, count)| count)
    .unwrap_or((0, &0));
  if best_score == 0 { b',' } else { candidates[best_idx] }
}

/// Parse bounded UTF-8 CSV/TSV bytes into a rectangular cell matrix.
/// Security: values starting with `=` are NEVER parsed as formulas; they are
/// stored strictly as literal text (`CellInput::Text`).
pub fn parse_csv_matrix(input: &[u8], options: &CsvImportOptions) -> Result<CsvMatrix, AddressError> {
  if input.len() > MAX_CSV_BYTES {
    return Err(AddressError::LimitExceeded);
  }
  let raw = std::str::from_utf8(input).map_err(|_| AddressError::InvalidCsv("input must be valid UTF-8"))?;
  let text = raw.strip_prefix('\u{FEFF}').unwrap_or(raw);
  let sheet_name = match &options.sheet_name {
    Some(name) => {
      validate_sheet_name(name)?;
      name.clone()
    }
    None => "Sheet1".to_string(),
  };
  let delimiter = match options.delimiter {
    Some(delim) => validate_csv_delimiter(delim)?,
    None => detect_csv_delimiter(text),
  };
  let mut reader = csv::ReaderBuilder::new()
    .has_headers(false)
    .flexible(true)
    .delimiter(delimiter)
    .from_reader(text.as_bytes());
  let mut rows: Vec<Vec<CellInput>> = Vec::new();
  let mut max_cols: usize = 0;
  let mut total_cells: usize = 0;
  for record in reader.records() {
    let record = record.map_err(|_| AddressError::InvalidCsv("malformed CSV record"))?;
    if rows.len() >= MAX_CSV_ROWS {
      return Err(AddressError::LimitExceeded);
    }
    if record.len() > MAX_CSV_COLUMNS {
      return Err(AddressError::LimitExceeded);
    }
    max_cols = max_cols.max(record.len());
    let mut row = Vec::with_capacity(record.len());
    for field in record.iter() {
      total_cells = total_cells.saturating_add(1);
      if total_cells > MAX_CSV_CELLS {
        return Err(AddressError::LimitExceeded);
      }
      row.push(csv_field_to_cell_input(field, options.parse_types));
    }
    rows.push(row);
  }
  // Normalize ragged rows to a clean rectangular matrix.
  for row in &mut rows {
    if row.len() < max_cols {
      let pad = max_cols - row.len();
      total_cells = total_cells.saturating_add(pad);
      if total_cells > MAX_CSV_CELLS {
        return Err(AddressError::LimitExceeded);
      }
      row.resize(max_cols, CellInput::Clear);
    }
  }
  Ok(CsvMatrix {
    sheet_name,
    row_count: rows.len() as u32,
    column_count: max_cols as u32,
    rows,
    delimiter,
  })
}

fn csv_field_to_cell_input(field: &str, parse_types: bool) -> CellInput {
  if field.is_empty() {
    return CellInput::Clear;
  }
  if !parse_types || field.starts_with('=') {
    return CellInput::Text(field.to_string());
  }
  let trimmed = field.trim();
  if trimmed.eq_ignore_ascii_case("true") {
    return CellInput::Boolean(true);
  }
  if trimmed.eq_ignore_ascii_case("false") {
    return CellInput::Boolean(false);
  }
  if let Some(number) = parse_plain_csv_number(trimmed) {
    return CellInput::Number(number);
  }
  CellInput::Text(field.to_string())
}

fn parse_plain_csv_number(text: &str) -> Option<f64> {
  if text.is_empty() {
    return None;
  }
  let body = text.strip_prefix(['+', '-']).unwrap_or(text);
  if body.is_empty() {
    return None;
  }
  // Preserve leading-zero identifiers (ZIP codes, IDs) and huge integers (>15 digits) as text.
  if body.len() > 1 && body.starts_with('0') && body.as_bytes()[1].is_ascii_digit() {
    return None;
  }
  if !body
    .bytes()
    .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'e' | b'E' | b'+' | b'-'))
  {
    return None;
  }
  let significant_digits = body
    .split(['e', 'E'])
    .next()
    .unwrap_or(body)
    .bytes()
    .filter(|b| b.is_ascii_digit())
    .count();
  if significant_digits == 0 || significant_digits > 15 {
    return None;
  }
  let parsed: f64 = text.parse().ok()?;
  parsed.is_finite().then_some(parsed)
}

/// Build a valid, verified XLSX workbook package from bounded UTF-8 CSV/TSV input.
/// Verifies package bounds (`MAX_XLSX_BYTES`) and passes the result through `prepare_xlsx`.
#[tracing::instrument(skip_all)]
pub async fn workbook_from_csv(input: &[u8], options: CsvImportOptions) -> Result<Vec<u8>, WorkbookError> {
  let matrix = parse_csv_matrix(input, &options).map_err(|err| match err {
    AddressError::LimitExceeded => WorkbookError::LimitExceeded,
    _ => WorkbookError::InvalidPackage,
  })?;
  let bytes = adapter::build_xlsx_from_matrix(&matrix.sheet_name, &matrix.rows)?;
  if bytes.len() > MAX_XLSX_BYTES {
    return Err(WorkbookError::LimitExceeded);
  }
  let prepared = prepare_xlsx(Bytes::from(bytes), "import.xlsx", Some(XLSX_MIME)).await?;
  Ok(prepared.original.to_vec())
}

/// Export one visible worksheet from an immutable workbook revision to bounded UTF-8 CSV.
/// Rejects hidden, very-hidden, and unsupported (`omit_previews`) sheets fail-closed.
/// Skips hidden rows and columns and optionally neutralizes formula triggers.
pub fn sheet_to_csv(
  revision: &WorkbookRevision,
  sheet_selector: Option<&str>,
  options: CsvExportOptions,
) -> Result<CsvExport, AddressError> {
  let delimiter = validate_csv_delimiter(options.delimiter)?;
  let (sheet_id, sheet_name, rows) = adapter::export_sheet_rows(revision, sheet_selector, options.language)?;
  let row_count = rows.len() as u32;
  let column_count = rows.first().map_or(0, |r| r.len() as u32);
  let mut writer = csv::WriterBuilder::new().delimiter(delimiter).from_writer(Vec::new());
  for row in &rows {
    if options.escape_formulas {
      let escaped: Vec<String> = row.iter().map(|cell| escape_csv_formula(cell).into_owned()).collect();
      writer
        .write_record(&escaped)
        .map_err(|_| AddressError::InvalidCsv("failed to serialize CSV row"))?;
    } else {
      writer
        .write_record(row.iter().map(String::as_str))
        .map_err(|_| AddressError::InvalidCsv("failed to serialize CSV row"))?;
    }
    if writer.get_ref().len() > MAX_CSV_BYTES {
      return Err(AddressError::LimitExceeded);
    }
  }
  let bytes = writer
    .into_inner()
    .map_err(|_| AddressError::InvalidCsv("failed to finalize CSV output"))?;
  if bytes.len() > MAX_CSV_BYTES {
    return Err(AddressError::LimitExceeded);
  }
  let sha256 = hex::encode(Sha256::digest(&bytes));
  let csv = String::from_utf8(bytes).map_err(|_| AddressError::InvalidCsv("non-UTF8 CSV output"))?;
  Ok(CsvExport {
    sheet_id,
    sheet_name,
    row_count,
    column_count,
    csv,
    sha256,
  })
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::xlsx::view::SheetInfo;

  fn dummy_sheet(id: Uuid, name: &str, visibility: SheetVisibility, active: bool) -> SheetInfo {
    SheetInfo {
      findings: Vec::new(),
      id,
      name: name.to_string(),
      visibility,
      active,
      row_count: 10,
      column_count: 5,
      default_row_height: 24.0,
      default_column_width: 112.0,
      frozen_rows: 0,
      frozen_columns: 0,
      gridlines: true,
      protected: false,
      format_cells: true,
      resize_rows: true,
      resize_columns: true,
      object_count: 0,
      auto_filter: None,
      conditional_format_count: 0,
    }
  }

  #[test]
  fn column_letter_roundtrips_and_bounds() {
    assert_eq!(column_to_letters(0).unwrap(), "A");
    assert_eq!(column_to_letters(25).unwrap(), "Z");
    assert_eq!(column_to_letters(26).unwrap(), "AA");
    assert_eq!(column_to_letters(701).unwrap(), "ZZ");
    assert_eq!(column_to_letters(702).unwrap(), "AAA");
    assert_eq!(column_to_letters(16_383).unwrap(), "XFD");
    assert_eq!(column_to_letters(16_384), Err(AddressError::OutOfBounds));

    for idx in [0, 1, 25, 26, 51, 52, 701, 702, 16_383] {
      let letters = column_to_letters(idx).unwrap();
      assert_eq!(letters_to_column(&letters).unwrap(), idx);
      assert_eq!(letters_to_column(&letters.to_ascii_lowercase()).unwrap(), idx);
    }
    assert_eq!(letters_to_column("XFE"), Err(AddressError::OutOfBounds));
    assert_eq!(letters_to_column(""), Err(AddressError::InvalidAddress));
    assert_eq!(letters_to_column("A1"), Err(AddressError::InvalidAddress));
  }

  #[test]
  fn a1_cell_and_range_roundtrips_and_sheet_quoting() {
    assert_eq!(parse_a1_cell("A1").unwrap(), (None, CellAddress { row: 0, column: 0 }));
    assert_eq!(
      parse_a1_cell("$XFD$1048576").unwrap(),
      (
        None,
        CellAddress {
          row: 1_048_575,
          column: 16_383
        }
      )
    );
    assert_eq!(
      parse_a1_cell("'O''Brien Q1'!B12").unwrap(),
      (Some("O'Brien Q1".to_string()), CellAddress { row: 11, column: 1 })
    );
    assert_eq!(parse_a1_cell("A0"), Err(AddressError::InvalidAddress));
    assert_eq!(parse_a1_cell("A1048577"), Err(AddressError::OutOfBounds));
    assert_eq!(parse_a1_cell("XFE1"), Err(AddressError::OutOfBounds));
    assert_eq!(parse_a1_cell("A1:B2"), Err(AddressError::InvalidAddress));

    let range = parse_a1_range("'Sheet Name'!F20:B2").unwrap();
    assert_eq!(
      range,
      A1Range {
        sheet: Some("Sheet Name".to_string()),
        start_row: 1,
        start_column: 1,
        rows: 19,
        columns: 5,
      }
    );
    assert_eq!(
      format_sheet_range(
        "Sheet Name",
        range.start_row,
        range.start_column,
        range.rows,
        range.columns
      )
      .unwrap(),
      "'Sheet Name'!B2:F20"
    );
    assert_eq!(format_sheet_range("Sheet1", 0, 0, 1, 1).unwrap(), "Sheet1!A1");
    assert_eq!(quote_sheet_name("Q1'26"), "'Q1''26'");
    assert_eq!(quote_sheet_name("A1"), "'A1'");
    assert_eq!(quote_sheet_name("R1C1"), "'R1C1'");
    assert_eq!(quote_sheet_name("Summary"), "Summary");
    assert_eq!(unquote_sheet_name("'Q1''26'").unwrap(), "Q1'26");
    assert_eq!(unquote_sheet_name("'bad'quote'"), Err(AddressError::InvalidAddress));
  }

  #[test]
  fn visible_sheet_resolution_rejects_hidden_and_ambiguous() {
    let vis_id = Uuid::new_v4();
    let hidden_id = Uuid::new_v4();
    let very_hidden_id = Uuid::new_v4();
    let sheets = vec![
      dummy_sheet(vis_id, "Revenue", SheetVisibility::Visible, true),
      dummy_sheet(hidden_id, "Secret", SheetVisibility::Hidden, false),
      dummy_sheet(very_hidden_id, "Internal", SheetVisibility::VeryHidden, false),
    ];

    assert_eq!(resolve_visible_sheet(&sheets, "Revenue").unwrap().id, vis_id);
    assert_eq!(resolve_visible_sheet(&sheets, &vis_id.to_string()).unwrap().id, vis_id);
    assert_eq!(
      resolve_visible_sheet(&sheets, "Secret").err(),
      Some(AddressError::HiddenSheet)
    );
    assert_eq!(
      resolve_visible_sheet(&sheets, &hidden_id.to_string()).err(),
      Some(AddressError::HiddenSheet)
    );
    assert_eq!(
      resolve_visible_sheet(&sheets, "Internal").err(),
      Some(AddressError::HiddenSheet)
    );
    assert_eq!(
      resolve_visible_sheet(&sheets, "Missing").err(),
      Some(AddressError::SheetNotFound)
    );

    // Ambiguous UUID/name collision is rejected fail-closed.
    let colliding_id = Uuid::new_v4();
    let other_id = Uuid::new_v4();
    let ambiguous = vec![
      dummy_sheet(colliding_id, "First", SheetVisibility::Visible, true),
      dummy_sheet(other_id, &colliding_id.to_string(), SheetVisibility::Visible, false),
    ];
    assert_eq!(
      resolve_visible_sheet(&ambiguous, &colliding_id.to_string()).err(),
      Some(AddressError::AmbiguousSheet)
    );

    // Conflicting sheet selector vs inline A1 sheet prefix is rejected.
    let vis2 = Uuid::new_v4();
    let two_sheets = vec![
      dummy_sheet(vis_id, "Revenue", SheetVisibility::Visible, true),
      dummy_sheet(vis2, "Costs", SheetVisibility::Visible, false),
    ];
    assert_eq!(
      resolve_range_target(&two_sheets, Some("Revenue"), Some("Costs!A1:B2"), None).err(),
      Some(AddressError::ConflictingSheet)
    );
  }

  #[test]
  fn csv_parsing_type_coercion_and_formula_neutralization() {
    // Semicolon-delimited CSV with UTF-8 BOM, leading-zero ID, and formula-like text.
    let csv_bytes =
      "\u{FEFF}Name;Zip;Amount;Active;Formula\nAlice;01234;42.5;TRUE;=SUM(A1:A2)\nBob;007;-10;false;+1+1\n".as_bytes();
    let matrix = parse_csv_matrix(csv_bytes, &CsvImportOptions::default()).unwrap();
    assert_eq!(matrix.delimiter, b';');
    assert_eq!(matrix.row_count, 3);
    assert_eq!(matrix.column_count, 5);
    assert!(matches!(&matrix.rows[1][0], CellInput::Text(v) if v == "Alice"));
    assert!(matches!(&matrix.rows[1][1], CellInput::Text(v) if v == "01234"));
    assert!(matches!(matrix.rows[1][2], CellInput::Number(v) if (v - 42.5).abs() < f64::EPSILON));
    assert!(matches!(matrix.rows[1][3], CellInput::Boolean(true)));
    // Security: leading `=` in CSV is NEVER treated as an executable formula.
    assert!(matches!(&matrix.rows[1][4], CellInput::Text(v) if v == "=SUM(A1:A2)"));
    assert!(matches!(matrix.rows[2][2], CellInput::Number(v) if (v - (-10.0)).abs() < f64::EPSILON));
    assert!(matches!(matrix.rows[2][3], CellInput::Boolean(false)));
    assert!(matches!(&matrix.rows[2][4], CellInput::Text(v) if v == "+1+1"));

    // TSV detection.
    let tsv = b"Col1\tCol2\nhello\t123\n";
    let tsv_matrix = parse_csv_matrix(tsv, &CsvImportOptions::default()).unwrap();
    assert_eq!(tsv_matrix.delimiter, b'\t');
    assert!(matches!(tsv_matrix.rows[1][1], CellInput::Number(v) if (v - 123.0).abs() < f64::EPSILON));

    // CSV formula neutralization on export.
    assert_eq!(escape_csv_formula("=cmd|' /C calc'!A0"), "'=cmd|' /C calc'!A0");
    assert_eq!(escape_csv_formula("+SUM(A1:A2)"), "'+SUM(A1:A2)");
    assert_eq!(escape_csv_formula("-100"), "'-100");
    assert_eq!(escape_csv_formula("@SUM(1,2)"), "'@SUM(1,2)");
    assert_eq!(escape_csv_formula("\tindented"), "'\tindented");
    assert_eq!(escape_csv_formula("\rlead"), "'\rlead");
    assert_eq!(escape_csv_formula("Normal text"), "Normal text");
  }

  #[tokio::test]
  async fn workbook_from_csv_and_sheet_to_csv_roundtrip() {
    let csv = b"Item,Qty,Price,Note\nWidget,3,19.5,\"=IMPORTXML(\"\"x\"\",\"\"y\"\")\"\nGadget,2,40,Safe\n";
    let xlsx = workbook_from_csv(
      csv,
      CsvImportOptions {
        sheet_name: Some("Inventory".to_string()),
        delimiter: None,
        parse_types: true,
      },
    )
    .await
    .expect("build verified xlsx from csv");

    let prepared = prepare_xlsx(Bytes::from(xlsx.clone()), "inventory.xlsx", Some(XLSX_MIME))
      .await
      .expect("valid xlsx");
    assert_eq!(prepared.inventory.sheets.len(), 1);
    assert_eq!(prepared.inventory.sheets[0].name, "Inventory");
    // Formula-like text in CSV must NOT become a workbook formula.
    assert_eq!(prepared.inventory.sheets[0].formulas, 0);

    let sheet_id = Uuid::new_v4();
    let revision = WorkbookRevision {
      anchor_epoch: 0,
      head_id: Uuid::new_v4(),
      revision_id: Uuid::new_v4(),
      sequence: 1,
      title: "Inventory".to_string(),
      package: Bytes::from(xlsx),
      sha256: [0u8; 32],
      sheets: vec![myoxus_domain::workbook::SheetIdentity {
        id: sheet_id,
        name: "Inventory".to_string(),
        file_id: prepared.inventory.sheets[0].file_id,
        anchors: Vec::new(),
      }],
      calculation: myoxus_domain::workbook::CalculationState::Imported,
      signed: false,
    };

    let exported = sheet_to_csv(
      &revision,
      Some("Inventory"),
      CsvExportOptions {
        delimiter: b',',
        escape_formulas: true,
        language: Language::En,
      },
    )
    .expect("export sheet to csv");
    assert_eq!(exported.sheet_id, sheet_id);
    assert_eq!(exported.sheet_name, "Inventory");
    assert_eq!(exported.row_count, 3);
    assert_eq!(exported.column_count, 4);
    assert!(exported.csv.contains("Item,Qty,Price,Note"));
    assert!(
      exported
        .csv
        .contains("Widget,3,19.5,\"'=IMPORTXML(\"\"x\"\",\"\"y\"\")\"")
    );
  }
}
