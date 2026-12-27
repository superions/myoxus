// SPDX-License-Identifier: AGPL-3.0-or-later

//! Thin MCP adapters for Myoxus GridCraft Workbooks/Spreadsheets and embedded
//! Calc Tables (`MCP-FC-10` through `MCP-FC-13`).
//!
//! All business logic, formula evaluation, XML rewriting, ACL enforcement, and
//! transactional receipts live in `myoxus-application::xlsx` and `yjs`. This
//! module strictly translates MCP arguments, enforces two-layer authorization
//! (key scope + live workspace/document ACL), coordinates durable idempotency
//! and live WebSocket broadcast wakeups, and formats bounded projections.

use std::collections::{BTreeMap, HashMap};

use base64::Engine;
use bytes::Bytes;
use myoxus_application::{
  auth::AuthError,
  doc::{DocumentFragment, DocumentFragmentBlock, DocumentMutation, PageLifecycleCommit, PageLifecycleResult},
  ports::blob::BlobKey,
  ports::blob_service::AttachmentBlobError,
  xlsx::{
    AddressError, AutoFilterCommand, Block, BorderPreset, CalcLink, CalcRange, CellCommand, CellInput,
    CfColorScalePreset, CfHighlightOp, CfHighlightPreset, ConditionalFormatCommand, CsvExportOptions, CsvImportOptions,
    DecimalStep, ImportSource, Language, MAX_BATCH_COMMANDS, MAX_CSV_BYTES, MAX_XLSX_BYTES, MergeMode, NumberPreset,
    ReplaceCommand, SheetCommand, SheetVisibility, SortKey, StructureCommand, StructureImpact, StyleChange,
    WorkbookEdit, WorkbookImport, WorkbookImportError, WorkbookMutation, WorkbookOutcome, WorkbookSelection,
    WorkbookService, XLSX_MIME, column_to_letters, format_cell, format_range, format_sheet_range, letters_to_column,
    parse_a1_range, parse_csv_matrix, resolve_cell_target, resolve_range_target, resolve_visible_sheet, sheet_to_csv,
    validate_sheet_name,
    view::{
      CalculationSummary, Cell, CellStyle, CellValue, FindQuery, FindingKind, Horizontal, ResultOrigin, SheetInfo,
      Vertical, ViewRevision, WorkbookAction, WorkbookInfo,
    },
    workbook_from_csv, workbook_functions_catalog,
  },
};
use myoxus_domain::{
  entities::{DocEditorKind, DocListFilter},
  permission::{DocAction, WorkspaceAction},
  workbook::{AnchorKind, CellRange, LineAction, LineAxis, LineEdit},
};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::auth::McpAuthContext;
use crate::idempotency::Guard as McpIdempotencyGuard;

use super::McpToolState;
use super::shared::{
  ResolvedExternalDocument, assert_doc_permission, assert_workspace_permission, begin_mcp_idempotency_with_payload,
  check_workspace_membership, finish_or_abort_mcp_write, mcp_json_response, parse_optional_i64, parse_optional_string,
  parse_optional_uuid, parse_uuid, require_mcp_scope, required_string, resolve_doc_in_workspace,
  resolve_external_document_for_mcp, with_internal_document_identity,
};

type HandlerError = (i32, String);

const MAX_READ_CELLS: u32 = 4_096;
const TILE_MAX_ROWS: u32 = 256;
const TILE_MAX_COLS: u32 = 128;
const MAX_INLINE_XLSX_BASE64_BYTES: usize = 2_097_152;
const MAX_SEED_SHEETS: usize = 16;

fn workbook_service(state: &McpToolState) -> WorkbookService<'_> {
  WorkbookService {
    documents: &state.doc_service,
    permission: state.permission_service.as_ref(),
  }
}

fn deterministic_op_id(auth: &McpAuthContext, tool: &str, idempotency_key: &str, suffix: &str) -> Uuid {
  Uuid::new_v5(
    &auth.key_id,
    format!("myoxus:mcp:{tool}:{idempotency_key}:{suffix}").as_bytes(),
  )
}

fn map_workbook_auth_error(error: AuthError) -> HandlerError {
  match error {
    AuthError::ActionForbidden
    | AuthError::AuthenticationRequired
    | AuthError::InvalidToken
    | AuthError::ExpiredToken => (-32003, error.to_string()),
    AuthError::NotFound(msg) => (-32004, msg),
    AuthError::InvalidInput(code) => (-32602, code),
    other => (-32002, format!("Workbook operation failed: {other}")),
  }
}

fn map_address_error(error: AddressError) -> HandlerError {
  match error {
    // Never disclose whether a hidden or very-hidden sheet exists.
    AddressError::SheetNotFound | AddressError::HiddenSheet => {
      (-32004, "MIX_WORKBOOK_SHEET_NOT_FOUND: worksheet not found".to_string())
    }
    other => (-32602, format!("MIX_WORKBOOK_INVALID_RANGE: {other}")),
  }
}

fn map_import_error(error: WorkbookImportError) -> HandlerError {
  match error {
    WorkbookImportError::Access(err) => map_workbook_auth_error(err),
    WorkbookImportError::Package(err) => (-32602, format!("MIX_WORKBOOK_INVALID_PACKAGE: {err}")),
  }
}

fn validate_allowed_keys(params: &Value, allowed: &[&str]) -> Result<(), HandlerError> {
  let Some(object) = params.as_object() else {
    return Err((-32602, "Tool arguments must be a JSON object".to_string()));
  };
  for key in object.keys() {
    if !allowed.contains(&key.as_str()) {
      return Err((-32602, format!("Unknown parameter: {key}")));
    }
  }
  Ok(())
}

fn parse_optional_bool(params: &Value, key: &str, default: bool) -> Result<bool, HandlerError> {
  match params.get(key) {
    None | Some(Value::Null) => Ok(default),
    Some(Value::Bool(flag)) => Ok(*flag),
    Some(_) => Err((-32602, format!("{key} must be a boolean"))),
  }
}

fn parse_optional_u32(params: &Value, key: &str) -> Result<Option<u32>, HandlerError> {
  match params.get(key) {
    None | Some(Value::Null) => Ok(None),
    Some(value) => value
      .as_u64()
      .and_then(|v| u32::try_from(v).ok())
      .map(Some)
      .ok_or_else(|| (-32602, format!("{key} must be a non-negative 32-bit integer"))),
  }
}

fn parse_column_selector(value: &Value, field: &str) -> Result<u32, HandlerError> {
  if let Some(idx) = value.as_u64().and_then(|v| u32::try_from(v).ok()) {
    if idx >= CellRange::MAX_COLUMNS {
      return Err((-32602, format!("{field} exceeds maximum Excel column")));
    }
    return Ok(idx);
  }
  if let Some(letters) = value.as_str() {
    return letters_to_column(letters.trim()).map_err(map_address_error);
  }
  Err((
    -32602,
    format!("{field} must be a 0-based column integer or Excel column letters"),
  ))
}

fn parse_language(params: &Value) -> Result<Language, HandlerError> {
  match parse_optional_string(params, "locale")? {
    None => Ok(Language::En),
    Some(tag) => Ok(Language::from_tag(Some(&tag))),
  }
}

fn language_code(language: Language) -> &'static str {
  match language {
    Language::En => "en",
    Language::De => "de",
    Language::Fr => "fr",
    Language::Es => "es",
  }
}

fn parse_delimiter_param(params: &Value, default: Option<u8>) -> Result<Option<u8>, HandlerError> {
  match parse_optional_string(params, "delimiter")? {
    None => Ok(default),
    Some(raw) => match raw.as_str() {
      "," => Ok(Some(b',')),
      ";" => Ok(Some(b';')),
      "\t" | "tab" | "\\t" => Ok(Some(b'\t')),
      "|" => Ok(Some(b'|')),
      _ => Err((-32602, "delimiter must be one of: ',', ';', '\\t', '|'".to_string())),
    },
  }
}

fn parse_hex_color(value: &Value, field: &str) -> Result<Option<u32>, HandlerError> {
  match value {
    Value::Null => Ok(None),
    Value::String(raw) => {
      let hex = raw.trim().strip_prefix('#').unwrap_or(raw.trim());
      if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err((
          -32602,
          format!("{field} must be a 6-digit hex color like #1E3A8A or null"),
        ));
      }
      u32::from_str_radix(hex, 16)
        .map(Some)
        .map_err(|_| (-32602, format!("{field} must be a valid hex color")))
    }
    _ => Err((-32602, format!("{field} must be a hex color string or null"))),
  }
}

fn parse_required_idempotency_key(params: &Value) -> Result<String, HandlerError> {
  let key = required_string(params, "idempotency_key")?;
  if key.len() > 160 {
    return Err((-32602, "idempotency_key exceeds 160 characters".to_string()));
  }
  Ok(key)
}

async fn resolve_workbook_doc(
  state: &McpToolState,
  user_id: Uuid,
  workspace_id: Uuid,
  external_id: &str,
  action: DocAction,
) -> Result<
  (
    ResolvedExternalDocument,
    myoxus_domain::entities::Doc,
    myoxus_application::permission::DocResource,
  ),
  HandlerError,
> {
  check_workspace_membership(&state.workspace_service, user_id, workspace_id).await?;
  let resolved = resolve_external_document_for_mcp(&state.doc_service, workspace_id, external_id).await?;
  let meta = resolve_doc_in_workspace(&state.doc_service, workspace_id, resolved.internal_id).await?;
  if meta.editor_kind != DocEditorKind::Workbook {
    return Err((
      -32602,
      "MIX_WORKBOOK_NOT_A_WORKBOOK: target document is not a workbook".to_string(),
    ));
  }
  assert_doc_permission(state, user_id, workspace_id, resolved.internal_id, action).await?;
  let resource = myoxus_application::permission::DocResource {
    user_id,
    workspace_id,
    doc_id: resolved.internal_id,
  };
  Ok((resolved, meta, resource))
}

async fn publish_lifecycle(state: &McpToolState, workspace_id: Uuid, actor_id: Uuid, commit: &PageLifecycleCommit) {
  if let Some(publisher) = &state.workbook_publisher {
    publisher.publish_lifecycle_commit(workspace_id, actor_id, commit).await;
  }
}

async fn publish_signal(state: &McpToolState, workspace_id: Uuid, doc_id: Uuid, external_id: &str, actor_id: Uuid) {
  if let Some(publisher) = &state.workbook_publisher {
    publisher
      .publish_workbook_signal(workspace_id, doc_id, external_id, actor_id)
      .await;
  }
}

async fn abort_pending_guard(guard: McpIdempotencyGuard, state: &McpToolState) {
  if let McpIdempotencyGuard::Pending { row_id, .. } = guard {
    let _ = state.idempotency.abort(row_id).await;
  }
}

fn mark_replay_flag(mut response: Value) -> Value {
  if let Some(text) = response
    .get("content")
    .and_then(Value::as_array)
    .and_then(|arr| arr.first())
    .and_then(|item| item.get("text"))
    .and_then(Value::as_str)
    && let Ok(mut payload) = serde_json::from_str::<Value>(text)
    && let Some(obj) = payload.as_object_mut()
  {
    obj.insert("replayed".to_string(), Value::Bool(true));
    if let Ok(updated) = serde_json::to_string_pretty(&payload)
      && let Some(content) = response.get_mut("content").and_then(Value::as_array_mut)
      && let Some(first) = content.first_mut().and_then(Value::as_object_mut)
    {
      first.insert("text".to_string(), Value::String(updated));
    }
  }
  response
}

fn visible_sheets(info: &WorkbookInfo) -> Vec<&SheetInfo> {
  info
    .sheets
    .iter()
    .filter(|sheet| sheet.visibility == SheetVisibility::Visible)
    .collect()
}

fn cell_value_json(value: &CellValue) -> Value {
  match value {
    CellValue::Empty => Value::Null,
    CellValue::Number(n) => serde_json::Number::from_f64(*n).map_or(Value::Null, Value::Number),
    CellValue::Text(t) | CellValue::Error(t) => Value::String(t.clone()),
    CellValue::Boolean(b) => Value::Bool(*b),
  }
}

fn result_origin_str(origin: &ResultOrigin) -> &'static str {
  match origin {
    ResultOrigin::Current => "current",
    ResultOrigin::Pending => "pending",
    ResultOrigin::RequiresExcel => "requires_excel",
    ResultOrigin::Literal => "literal",
    ResultOrigin::Imported => "imported",
    ResultOrigin::Missing => "missing",
  }
}

fn calculation_summary_str(summary: &CalculationSummary) -> &'static str {
  match summary {
    CalculationSummary::Imported => "imported",
    CalculationSummary::Updated => "updated",
    CalculationSummary::Pending => "pending",
    CalculationSummary::RequiresExcel => "requires_excel",
  }
}

fn workbook_action_str(action: &WorkbookAction) -> &'static str {
  match action {
    WorkbookAction::Inspect => "inspect",
    WorkbookAction::Download => "download",
    WorkbookAction::InspectFormula => "inspect_formula",
    WorkbookAction::Edit => "edit",
    WorkbookAction::Undo => "undo",
    WorkbookAction::Redo => "redo",
  }
}

fn finding_kind_str(kind: FindingKind) -> &'static str {
  match kind {
    FindingKind::PreservedMissing => "preserved_missing",
    FindingKind::Missing => "missing",
    FindingKind::PreservedCached => "preserved_cached",
    FindingKind::Drawing => "drawing",
    FindingKind::Cached => "cached",
  }
}

fn block_reason_str(reason: Block) -> &'static str {
  match reason {
    Block::Shared => "shared_formula",
    Block::Merged => "merged_cell",
    Block::Array => "legacy_array",
    Block::Spill => "spill_range",
    Block::Protected => "protected",
    Block::RichValue => "rich_value",
    Block::Metadata => "opaque_metadata",
    Block::Formula => "formula_conflict",
    Block::Unsupported => "unsupported",
  }
}

fn sheet_info_json(sheet: &SheetInfo) -> Value {
  let auto_filter = sheet.auto_filter.as_ref().map(|af| {
    let range_a1 = format_range(af.range.row, af.range.column, af.range.rows, af.range.columns).unwrap_or_default();
    json!({
      "rangeA1": range_a1,
      "filteredColumns": af.filtered_columns,
    })
  });
  let findings: Vec<Value> = sheet
    .findings
    .iter()
    .map(|f| {
      json!({
        "kind": finding_kind_str(f.kind),
        "count": f.count,
        "address": f.address,
      })
    })
    .collect();
  json!({
    "id": sheet.id.to_string(),
    "name": sheet.name,
    "active": sheet.active,
    "rowCount": sheet.row_count,
    "columnCount": sheet.column_count,
    "defaultRowHeight": sheet.default_row_height,
    "defaultColumnWidth": sheet.default_column_width,
    "frozenRows": sheet.frozen_rows,
    "frozenColumns": sheet.frozen_columns,
    "gridlines": sheet.gridlines,
    "protected": sheet.protected,
    "formatCells": sheet.format_cells,
    "resizeRows": sheet.resize_rows,
    "resizeColumns": sheet.resize_columns,
    "objectCount": sheet.object_count,
    "conditionalFormatCount": sheet.conditional_format_count,
    "autoFilter": auto_filter,
    "findings": findings,
  })
}

fn style_json(style: &CellStyle) -> Value {
  let horizontal = match style.horizontal {
    Horizontal::General => "general",
    Horizontal::Left => "left",
    Horizontal::Center => "center",
    Horizontal::Right => "right",
    Horizontal::Fill => "fill",
    Horizontal::Justify => "justify",
    Horizontal::CenterAcross => "center_across",
    Horizontal::Distributed => "distributed",
  };
  let vertical = match style.vertical {
    Vertical::Top => "top",
    Vertical::Center => "center",
    Vertical::Bottom => "bottom",
    Vertical::Justify => "justify",
    Vertical::Distributed => "distributed",
  };
  let borders: Vec<Value> = style
    .borders
    .iter()
    .map(|b| {
      json!({
        "edge": b.edge,
        "color": b.color,
        "width": b.width,
        "pattern": b.pattern,
      })
    })
    .collect();
  json!({
    "id": style.id,
    "font": style.font,
    "fontSize": style.font_size,
    "foreground": style.foreground,
    "background": style.background,
    "bold": style.bold,
    "italic": style.italic,
    "underline": style.underline,
    "strike": style.strike,
    "wrap": style.wrap,
    "horizontal": horizontal,
    "vertical": vertical,
    "format": style.format,
    "borders": borders,
  })
}

fn format_markdown_table(rows: &[Vec<String>], start_col: u32, start_row: u32) -> String {
  if rows.is_empty() {
    return String::new();
  }
  let col_count = rows.first().map_or(0, Vec::len);
  if col_count == 0 {
    return String::new();
  }
  let escape_md = |s: &str| s.replace('|', "\\|").replace('\r', "").replace('\n', "<br>");
  let mut out = String::new();
  out.push_str("| Row |");
  for c in 0..col_count {
    let col_label = column_to_letters(start_col + c as u32).unwrap_or_else(|_| (start_col + c as u32).to_string());
    out.push_str(&format!(" {col_label} |"));
  }
  out.push('\n');
  out.push_str("| --- |");
  for _ in 0..col_count {
    out.push_str(" --- |");
  }
  out.push('\n');
  for (r, row) in rows.iter().enumerate() {
    out.push_str(&format!("| {} |", start_row + r as u32 + 1));
    for cell in row {
      out.push_str(&format!(" {} |", escape_md(cell)));
    }
    out.push('\n');
  }
  out
}

fn parse_cell_input(value: &Value, language: Language) -> Result<CellInput, HandlerError> {
  match value {
    Value::Null => Ok(CellInput::Clear),
    Value::Bool(b) => Ok(CellInput::Boolean(*b)),
    Value::Number(n) => {
      let f = n
        .as_f64()
        .filter(|v| v.is_finite())
        .ok_or_else(|| (-32602, "Cell numeric value must be finite".to_string()))?;
      Ok(CellInput::Number(f))
    }
    Value::String(s) => {
      if s.starts_with('=') {
        if language == Language::En {
          Ok(CellInput::Formula(s.clone()))
        } else {
          Ok(CellInput::LocalizedFormula(s.clone(), language))
        }
      } else {
        Ok(CellInput::Text(s.clone()))
      }
    }
    Value::Object(map) => {
      let kind = map
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| (-32602, "Typed cell object requires a 'type' field".to_string()))?;
      match kind {
        "clear" => Ok(CellInput::Clear),
        "text" => {
          let v = map
            .get("value")
            .and_then(Value::as_str)
            .ok_or_else(|| (-32602, "Typed 'text' cell requires string 'value'".to_string()))?;
          Ok(CellInput::Text(v.to_string()))
        }
        "number" => {
          let f = map
            .get("value")
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite())
            .ok_or_else(|| {
              (
                -32602,
                "Typed 'number' cell requires finite numeric 'value'".to_string(),
              )
            })?;
          Ok(CellInput::Number(f))
        }
        "boolean" => {
          let b = map
            .get("value")
            .and_then(Value::as_bool)
            .ok_or_else(|| (-32602, "Typed 'boolean' cell requires boolean 'value'".to_string()))?;
          Ok(CellInput::Boolean(b))
        }
        "date" => {
          let s = map
            .get("value")
            .and_then(Value::as_str)
            .ok_or_else(|| (-32602, "Typed 'date' cell requires ISO date string 'value'".to_string()))?;
          Ok(CellInput::Calendar(s.to_string()))
        }
        "formula" => {
          let s = map
            .get("value")
            .and_then(Value::as_str)
            .ok_or_else(|| (-32602, "Typed 'formula' cell requires string 'value'".to_string()))?;
          let normalized = if s.starts_with('=') {
            s.to_string()
          } else {
            format!("={s}")
          };
          if language == Language::En {
            Ok(CellInput::Formula(normalized))
          } else {
            Ok(CellInput::LocalizedFormula(normalized, language))
          }
        }
        other => Err((
          -32602,
          format!("Unsupported typed cell kind '{other}'; expected clear|text|number|boolean|date|formula"),
        )),
      }
    }
    Value::Array(_) => Err((-32602, "Cell value cannot be a JSON array".to_string())),
  }
}

fn parse_2d_values(values: &Value, language: Language) -> Result<(u32, u32, Vec<CellInput>), HandlerError> {
  let rows = values
    .as_array()
    .ok_or_else(|| (-32602, "values must be a 2D array of rows".to_string()))?;
  if rows.is_empty() {
    return Err((-32602, "values must contain at least one row".to_string()));
  }
  let row_count = u32::try_from(rows.len()).map_err(|_| (-32602, "Too many rows in values".to_string()))?;
  let mut col_count: usize = 0;
  for row in rows {
    let arr = row.as_array().ok_or_else(|| {
      (
        -32602,
        "Each element of values must be an array of cell values".to_string(),
      )
    })?;
    col_count = col_count.max(arr.len());
  }
  if col_count == 0 {
    return Err((-32602, "values must contain at least one column".to_string()));
  }
  let col_count_u32 = u32::try_from(col_count).map_err(|_| (-32602, "Too many columns in values".to_string()))?;
  let total = row_count.saturating_mul(col_count_u32);
  if total > 16_384 {
    return Err((
      -32602,
      "values matrix exceeds the 16,384-cell per-command paste limit".to_string(),
    ));
  }
  let mut cells = Vec::with_capacity(total as usize);
  for row in rows {
    let arr = row.as_array().ok_or_else(|| (-32602, "Invalid row".to_string()))?;
    for item in arr {
      cells.push(parse_cell_input(item, language)?);
    }
    for _ in arr.len()..col_count {
      cells.push(CellInput::Clear);
    }
  }
  Ok((row_count, col_count_u32, cells))
}

async fn read_tiled_cells(
  service: &WorkbookService<'_>,
  doc_res: &myoxus_application::permission::DocResource,
  rev: ViewRevision,
  range: CellRange,
) -> Result<(Vec<Cell>, Vec<CellStyle>, Vec<CellRange>), HandlerError> {
  let mut all_cells = Vec::new();
  let mut styles_by_id: BTreeMap<u32, CellStyle> = BTreeMap::new();
  let mut merges: Vec<CellRange> = Vec::new();

  let mut r = range.row;
  let end_row = range.row + range.rows;
  let end_col = range.column + range.columns;
  while r < end_row {
    let chunk_rows = (end_row - r).min(TILE_MAX_ROWS);
    let mut c = range.column;
    while c < end_col {
      let chunk_cols = (end_col - c).min(TILE_MAX_COLS);
      let chunk = CellRange {
        sheet_id: range.sheet_id,
        row: r,
        column: c,
        rows: chunk_rows,
        columns: chunk_cols,
      };
      let tile = service
        .tile(doc_res, rev, chunk)
        .await
        .map_err(map_workbook_auth_error)?;
      all_cells.extend(tile.cells);
      for style in tile.styles {
        styles_by_id.entry(style.id).or_insert(style);
      }
      for merge in tile.merges {
        if !merges.contains(&merge) {
          merges.push(merge);
        }
      }
      c += chunk_cols;
    }
    r += chunk_rows;
  }
  Ok((all_cells, styles_by_id.into_values().collect(), merges))
}

fn format_formula_text(raw: Option<String>) -> Option<String> {
  raw.map(|text| {
    if text.starts_with('=') {
      text
    } else {
      format!("={text}")
    }
  })
}

type RangeProjectionOutput = (Option<Vec<Vec<Value>>>, Vec<Value>, Vec<Value>, Option<String>);

fn format_range_projection(
  range: CellRange,
  format: &str,
  all_cells: &[Cell],
  formula_map: &HashMap<(u32, u32), Option<String>>,
) -> RangeProjectionOutput {
  let cell_lookup: HashMap<(u32, u32), &Cell> = all_cells.iter().map(|c| ((c.row, c.column), c)).collect();
  let mut formula_cells = Vec::new();
  for c in all_cells {
    if c.has_formula {
      let formula = format_formula_text(formula_map.get(&(c.row, c.column)).cloned().flatten());
      formula_cells.push(json!({
        "address": format_cell(c.row, c.column).unwrap_or_default(),
        "row": c.row,
        "column": c.column,
        "formula": formula,
        "resultOrigin": result_origin_str(&c.result),
      }));
    }
  }

  let mut grid_out: Option<Vec<Vec<Value>>> = None;
  let mut cells_out: Vec<Value> = Vec::new();
  let mut markdown_out: Option<String> = None;

  match format {
    "cells" => {
      for c in all_cells {
        let formula = if c.has_formula {
          format_formula_text(formula_map.get(&(c.row, c.column)).cloned().flatten())
        } else {
          None
        };
        cells_out.push(json!({
          "address": format_cell(c.row, c.column).unwrap_or_default(),
          "row": c.row,
          "column": c.column,
          "value": cell_value_json(&c.value),
          "display": c.display,
          "hasFormula": c.has_formula,
          "formula": formula,
          "resultOrigin": result_origin_str(&c.result),
          "styleId": c.style_id,
          "spill": c.spill,
        }));
      }
    }
    "markdown" => {
      let mut display_rows = Vec::with_capacity(range.rows as usize);
      for r in range.row..range.row + range.rows {
        let mut row = Vec::with_capacity(range.columns as usize);
        for c in range.column..range.column + range.columns {
          let display = cell_lookup
            .get(&(r, c))
            .map(|cell| cell.display.clone())
            .unwrap_or_default();
          row.push(display);
        }
        display_rows.push(row);
      }
      markdown_out = Some(format_markdown_table(&display_rows, range.column, range.row));
    }
    _ => {
      let mut rows = Vec::with_capacity(range.rows as usize);
      for r in range.row..range.row + range.rows {
        let mut row = Vec::with_capacity(range.columns as usize);
        for c in range.column..range.column + range.columns {
          let val = cell_lookup
            .get(&(r, c))
            .map(|cell| cell_value_json(&cell.value))
            .unwrap_or(Value::Null);
          row.push(val);
        }
        rows.push(row);
      }
      grid_out = Some(rows);
    }
  }

  (grid_out, cells_out, formula_cells, markdown_out)
}

// ─── Dual-projection summary ─────────────────────────────────────────────────

pub(super) fn summary(tool_name: &str, value: &Value) -> String {
  if tool_name != "workbook_read_range" {
    return serde_json::to_string_pretty(value).unwrap_or_default();
  }
  let ext = value.get("externalId").and_then(Value::as_str).unwrap_or("workbook");
  let range_a1 = value.get("rangeA1").and_then(Value::as_str).unwrap_or("A1");
  let rows = value.get("rows").and_then(Value::as_u64).unwrap_or(0);
  let cols = value.get("columns").and_then(Value::as_u64).unwrap_or(0);
  let rev = value.get("revisionId").and_then(Value::as_str).unwrap_or("");
  let truncated = value.get("truncated").and_then(Value::as_bool).unwrap_or(false);
  let formula_count = value.get("formulaCells").and_then(Value::as_array).map_or(0, Vec::len);

  let mut out = format!("Workbook {ext} — {range_a1} ({rows}x{cols}, rev {rev}");
  if formula_count > 0 {
    out.push_str(&format!(", {formula_count} formula(s)"));
  }
  if truncated {
    out.push_str(", truncated");
  }
  out.push_str(")\n");

  if let Some(md) = value.get("markdown").and_then(Value::as_str) {
    out.push_str(md);
  } else if let Some(grid) = value.get("grid").and_then(Value::as_array) {
    let start_row = value.get("row").and_then(Value::as_u64).unwrap_or(0) as u32;
    let start_col = value.get("column").and_then(Value::as_u64).unwrap_or(0) as u32;
    let preview_rows: Vec<Vec<String>> = grid
      .iter()
      .take(40)
      .filter_map(Value::as_array)
      .map(|row| {
        row
          .iter()
          .map(|cell| match cell {
            Value::Null => String::new(),
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            Value::Bool(b) => if *b { "TRUE" } else { "FALSE" }.to_string(),
            other => other.to_string(),
          })
          .collect()
      })
      .collect();
    out.push_str(&format_markdown_table(&preview_rows, start_col, start_row));
    if grid.len() > 40 {
      out.push_str(&format!("… ({} more rows in structuredContent)\n", grid.len() - 40));
    }
  }
  out
}

// ─── 1. workbook_list ────────────────────────────────────────────────────────

#[tracing::instrument(skip_all)]
pub(super) async fn list(params: &Value, auth: &McpAuthContext, state: &McpToolState) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "read:docs")?;
  validate_allowed_keys(params, &["workspace_id", "limit", "cursor"])?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let limit = parse_optional_i64(params, "limit")?.unwrap_or(50).clamp(1, 100) as usize;
  let offset = match parse_optional_string(params, "cursor")? {
    Some(cursor) => {
      let decoded = base64::engine::general_purpose::STANDARD
        .decode(cursor)
        .map_err(|_| (-32602, "Invalid cursor".to_string()))?;
      let raw = String::from_utf8(decoded).map_err(|_| (-32602, "Invalid cursor".to_string()))?;
      let parsed = raw.parse::<i64>().map_err(|_| (-32602, "Invalid cursor".to_string()))?;
      if parsed < 0 {
        return Err((-32602, "Invalid cursor".to_string()));
      }
      parsed
    }
    None => 0,
  };

  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::Read).await?;
  let filter = DocListFilter {
    doc_kind: None,
    editor_kind: Some(DocEditorKind::Workbook),
    primary_mode: None,
  };
  let (docs, next_offset) =
    super::pages::readable_document_page_filtered(state, auth, workspace_id, &filter, offset, limit, "").await?;

  let service = workbook_service(state);
  let mut workbooks = Vec::with_capacity(docs.len());
  for doc in docs {
    let doc_res = myoxus_application::permission::DocResource {
      user_id: auth.user_id,
      workspace_id,
      doc_id: doc.id,
    };
    let (head_id, revision_id, sheet_count) = match service.info(&doc_res, None).await {
      Ok(info) => (
        Some(info.pointer.head_id.to_string()),
        Some(info.pointer.revision_id.to_string()),
        visible_sheets(&info).len(),
      ),
      Err(_) => (None, None, 0),
    };
    workbooks.push(json!({
      "externalId": doc.external_id,
      "title": doc.title,
      "headId": head_id,
      "revisionId": revision_id,
      "sheetCount": sheet_count,
      "updatedAt": doc.updated_at.to_rfc3339(),
    }));
  }

  let next_cursor = next_offset.map(|n| base64::engine::general_purpose::STANDARD.encode(n.to_string()));
  let has_more = next_cursor.is_some();
  Ok(mcp_json_response(json!({
    "workspaceId": workspace_id.to_string(),
    "workbooks": workbooks,
    "nextCursor": next_cursor,
    "hasMore": has_more,
  })))
}

// ─── 2. workbook_get (+ Copilot native_read) ─────────────────────────────────

#[tracing::instrument(skip_all)]
pub(super) async fn get(params: &Value, auth: &McpAuthContext, state: &McpToolState) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "read:docs")?;
  get_for_user(params, auth.user_id, state).await
}

#[tracing::instrument(skip_all)]
pub(super) async fn get_for_user(params: &Value, user_id: Uuid, state: &McpToolState) -> Result<Value, HandlerError> {
  validate_allowed_keys(params, &["workspace_id", "external_id", "history_id"])?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let external_id = required_string(params, "external_id")?;
  let history_id = parse_optional_i64(params, "history_id")?;
  if history_id.is_some_and(|id| id <= 0) {
    return Err((-32602, "history_id must be a positive integer".to_string()));
  }

  let (resolved, meta, doc_res) =
    resolve_workbook_doc(state, user_id, workspace_id, &external_id, DocAction::Read).await?;
  let service = workbook_service(state);
  let info = service
    .info(&doc_res, history_id)
    .await
    .map_err(map_workbook_auth_error)?;

  let visible = visible_sheets(&info);
  let visible_map: HashMap<Uuid, &str> = visible.iter().map(|s| (s.id, s.name.as_str())).collect();
  let sheets_json: Vec<Value> = visible.iter().map(|s| sheet_info_json(s)).collect();

  let calc_ranges_raw = if history_id.is_none() {
    service
      .calc_ranges(&doc_res, info.pointer.revision_id)
      .await
      .unwrap_or_default()
  } else {
    Vec::new()
  };
  let calc_ranges: Vec<Value> = calc_ranges_raw
    .into_iter()
    .filter_map(|cr| {
      let sheet_name = *visible_map.get(&cr.area.sheet_id)?;
      let (kind, name) = match cr.kind {
        AnchorKind::Name { name, .. } => ("named_range", name),
        AnchorKind::Table { name, .. } => ("excel_table", name),
        AnchorKind::Rectangle => return None,
      };
      let range_a1 = format_sheet_range(sheet_name, cr.area.row, cr.area.column, cr.area.rows, cr.area.columns).ok()?;
      Some(json!({
        "kind": kind,
        "name": name,
        "sheetId": cr.area.sheet_id.to_string(),
        "sheetName": sheet_name,
        "rangeA1": range_a1,
        "row": cr.area.row,
        "column": cr.area.column,
        "rows": cr.area.rows,
        "columns": cr.area.columns,
      }))
    })
    .collect();

  let actions: Vec<&'static str> = info.actions.iter().map(workbook_action_str).collect();
  Ok(mcp_json_response(json!({
    "workspaceId": workspace_id.to_string(),
    "externalId": resolved.external_id,
    "title": meta.title,
    "headId": info.pointer.head_id.to_string(),
    "revisionId": info.pointer.revision_id.to_string(),
    "signed": info.signed,
    "structureProtected": info.structure_protected,
    "uses1904Dates": info.uses_1904_dates,
    "calculation": calculation_summary_str(&info.calculation),
    "unsupportedFeatures": info.unsupported_features,
    "actions": actions,
    "sheets": sheets_json,
    "calcRanges": calc_ranges,
  })))
}

// ─── 3. workbook_read_range (+ Copilot native_read) ──────────────────────────

#[tracing::instrument(skip_all)]
pub(super) async fn read_range(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "read:docs")?;
  read_range_for_user(params, auth.user_id, state).await
}

#[tracing::instrument(skip_all)]
pub(super) async fn read_range_for_user(
  params: &Value,
  user_id: Uuid,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  validate_allowed_keys(
    params,
    &[
      "workspace_id",
      "external_id",
      "sheet",
      "range",
      "row",
      "column",
      "rows",
      "columns",
      "format",
      "include_formulas",
      "include_styles",
      "history_id",
      "locale",
    ],
  )?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let external_id = required_string(params, "external_id")?;
  let sheet_selector = parse_optional_string(params, "sheet")?;
  let range_a1_param = parse_optional_string(params, "range")?;
  let row_opt = parse_optional_u32(params, "row")?;
  let col_opt = parse_optional_u32(params, "column")?;
  let rows_opt = parse_optional_u32(params, "rows")?;
  let cols_opt = parse_optional_u32(params, "columns")?;
  let format = parse_optional_string(params, "format")?.unwrap_or_else(|| "grid".to_string());
  if !matches!(format.as_str(), "grid" | "cells" | "markdown") {
    return Err((-32602, "format must be one of: grid, cells, markdown".to_string()));
  }
  let include_formulas = parse_optional_bool(params, "include_formulas", true)?;
  let include_styles = parse_optional_bool(params, "include_styles", false)?;
  let history_id = parse_optional_i64(params, "history_id")?;
  if history_id.is_some_and(|id| id <= 0) {
    return Err((-32602, "history_id must be a positive integer".to_string()));
  }
  let language = parse_language(params)?;

  let zero_based = match (row_opt, col_opt, rows_opt, cols_opt) {
    (None, None, None, None) => None,
    (Some(r), Some(c), Some(rs), Some(cs)) => Some((r, c, rs, cs)),
    _ => {
      return Err((
        -32602,
        "row, column, rows, and columns must all be provided together when using 0-based coordinates".to_string(),
      ));
    }
  };

  let (resolved, _meta, doc_res) =
    resolve_workbook_doc(state, user_id, workspace_id, &external_id, DocAction::Read).await?;
  let service = workbook_service(state);
  let info = service
    .info(&doc_res, history_id)
    .await
    .map_err(map_workbook_auth_error)?;

  let (sheet, cell_range, default_truncated) = if range_a1_param.is_none() && zero_based.is_none() {
    let sheet = match sheet_selector.as_deref() {
      Some(sel) => resolve_visible_sheet(&info.sheets, sel).map_err(map_address_error)?,
      None => myoxus_application::xlsx::address::default_visible_sheet(&info.sheets).map_err(map_address_error)?,
    };
    let used_rows = sheet.row_count.max(1);
    let used_cols = sheet.column_count.max(1);
    let capped_cols = used_cols.min(26);
    let capped_rows = used_rows.min(MAX_READ_CELLS / capped_cols.max(1)).min(128);
    let truncated = used_rows > capped_rows || used_cols > capped_cols;
    (
      sheet,
      CellRange {
        sheet_id: sheet.id,
        row: 0,
        column: 0,
        rows: capped_rows,
        columns: capped_cols,
      },
      truncated,
    )
  } else {
    let (sheet, range) = resolve_range_target(
      &info.sheets,
      sheet_selector.as_deref(),
      range_a1_param.as_deref(),
      zero_based,
    )
    .map_err(map_address_error)?;
    let cell_count = range.rows.saturating_mul(range.columns);
    if cell_count > MAX_READ_CELLS {
      return Err((
        -32602,
        format!(
          "MIX_WORKBOOK_VIEW_LIMIT: requested range has {cell_count} cells, exceeding the {MAX_READ_CELLS}-cell limit; paginate using smaller ranges"
        ),
      ));
    }
    (sheet, range, false)
  };

  let rev = ViewRevision {
    language,
    history_id,
    revision_id: info.pointer.revision_id,
  };
  let (all_cells, styles, merges) = read_tiled_cells(&service, &doc_res, rev, cell_range).await?;

  let mut formula_map: HashMap<(u32, u32), Option<String>> = HashMap::new();
  if include_formulas {
    for cell in &all_cells {
      if cell.has_formula {
        let detail = service
          .formula(&doc_res, rev, cell_range.sheet_id, cell.row, cell.column)
          .await
          .map_err(map_workbook_auth_error)?;
        let visible_formula = (!detail.hidden).then_some(detail.formula).flatten();
        formula_map.insert((cell.row, cell.column), visible_formula);
      }
    }
  }

  let (grid, cells, formula_cells, markdown) = format_range_projection(cell_range, &format, &all_cells, &formula_map);
  let range_a1 = format_sheet_range(
    &sheet.name,
    cell_range.row,
    cell_range.column,
    cell_range.rows,
    cell_range.columns,
  )
  .map_err(map_address_error)?;

  let end_row = cell_range.row + cell_range.rows;
  let end_col = cell_range.column + cell_range.columns;
  let next_row_range_a1 = if end_row < sheet.row_count {
    let rem_rows = (sheet.row_count - end_row).min(cell_range.rows);
    format_sheet_range(&sheet.name, end_row, cell_range.column, rem_rows, cell_range.columns).ok()
  } else {
    None
  };
  let next_col_range_a1 = if end_col < sheet.column_count {
    let rem_cols = (sheet.column_count - end_col).min(cell_range.columns);
    format_sheet_range(&sheet.name, cell_range.row, end_col, cell_range.rows, rem_cols).ok()
  } else {
    None
  };
  let truncated = default_truncated || next_row_range_a1.is_some() || next_col_range_a1.is_some();

  let merges_json: Vec<String> = merges
    .into_iter()
    .filter_map(|m| format_range(m.row, m.column, m.rows, m.columns).ok())
    .collect();
  let styles_json: Vec<Value> = if include_styles {
    styles.iter().map(style_json).collect()
  } else {
    Vec::new()
  };

  Ok(mcp_json_response(json!({
    "workspaceId": workspace_id.to_string(),
    "externalId": resolved.external_id,
    "headId": info.pointer.head_id.to_string(),
    "revisionId": info.pointer.revision_id.to_string(),
    "sheetId": sheet.id.to_string(),
    "sheetName": sheet.name,
    "rangeA1": range_a1,
    "row": cell_range.row,
    "column": cell_range.column,
    "rows": cell_range.rows,
    "columns": cell_range.columns,
    "format": format,
    "totalSheetRows": sheet.row_count,
    "totalSheetColumns": sheet.column_count,
    "truncated": truncated,
    "nextRowRangeA1": next_row_range_a1,
    "nextColumnRangeA1": next_col_range_a1,
    "grid": grid,
    "cells": cells,
    "formulaCells": formula_cells,
    "markdown": markdown,
    "merges": merges_json,
    "styles": styles_json,
  })))
}

// ─── 4. workbook_formula_get ─────────────────────────────────────────────────

#[tracing::instrument(skip_all)]
pub(super) async fn formula_get(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "read:docs")?;
  validate_allowed_keys(
    params,
    &[
      "workspace_id",
      "external_id",
      "sheet",
      "cell",
      "row",
      "column",
      "history_id",
      "locale",
    ],
  )?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let external_id = required_string(params, "external_id")?;
  let sheet_selector = parse_optional_string(params, "sheet")?;
  let cell_a1 = parse_optional_string(params, "cell")?;
  let row_opt = parse_optional_u32(params, "row")?;
  let col_opt = parse_optional_u32(params, "column")?;
  let history_id = parse_optional_i64(params, "history_id")?;
  if history_id.is_some_and(|id| id <= 0) {
    return Err((-32602, "history_id must be a positive integer".to_string()));
  }
  let language = parse_language(params)?;
  let zero_based = match (row_opt, col_opt) {
    (None, None) => None,
    (Some(r), Some(c)) => Some((r, c)),
    _ => return Err((-32602, "row and column must both be provided together".to_string())),
  };

  let (resolved, _meta, doc_res) =
    resolve_workbook_doc(state, auth.user_id, workspace_id, &external_id, DocAction::Read).await?;
  let service = workbook_service(state);
  let info = service
    .info(&doc_res, history_id)
    .await
    .map_err(map_workbook_auth_error)?;
  let (sheet, addr) = resolve_cell_target(&info.sheets, sheet_selector.as_deref(), cell_a1.as_deref(), zero_based)
    .map_err(map_address_error)?;

  let rev = ViewRevision {
    language,
    history_id,
    revision_id: info.pointer.revision_id,
  };
  let detail = service
    .formula(&doc_res, rev, sheet.id, addr.row, addr.column)
    .await
    .map_err(map_workbook_auth_error)?;

  let visible_map: HashMap<Uuid, &str> = visible_sheets(&info)
    .into_iter()
    .map(|s| (s.id, s.name.as_str()))
    .collect();
  let mut references = Vec::new();
  if !detail.hidden
    && let Some(ref formula_text) = detail.formula
    && history_id.is_none()
  {
    let target = CellRange {
      sheet_id: sheet.id,
      row: addr.row,
      column: addr.column,
      rows: 1,
      columns: 1,
    };
    if let Ok(assist) = service
      .assist(
        &doc_res,
        rev,
        target,
        formula_text.clone(),
        formula_text.encode_utf16().count() as u32,
      )
      .await
    {
      for reference in assist.references {
        if let Some(&ref_sheet_name) = visible_map.get(&reference.area.sheet_id) {
          let range_a1 = format_sheet_range(
            ref_sheet_name,
            reference.area.row,
            reference.area.column,
            reference.area.rows,
            reference.area.columns,
          )
          .unwrap_or_else(|_| reference.label.clone());
          references.push(json!({
            "label": reference.label,
            "rangeA1": range_a1,
            "sheetId": reference.area.sheet_id.to_string(),
            "sheetName": ref_sheet_name,
            "row": reference.area.row,
            "column": reference.area.column,
            "rows": reference.area.rows,
            "columns": reference.area.columns,
          }));
        }
      }
    }
  }

  let address = format_cell(addr.row, addr.column).map_err(map_address_error)?;
  Ok(mcp_json_response(json!({
    "workspaceId": workspace_id.to_string(),
    "externalId": resolved.external_id,
    "revisionId": detail.revision_id.to_string(),
    "sheetId": sheet.id.to_string(),
    "sheetName": sheet.name,
    "address": address,
    "row": addr.row,
    "column": addr.column,
    "formula": if detail.hidden { None } else { format_formula_text(detail.formula) },
    "hidden": detail.hidden,
    "display": detail.cell.display,
    "value": cell_value_json(&detail.cell.value),
    "resultOrigin": result_origin_str(&detail.cell.result),
    "preservedOnly": detail.cell.preserved_only,
    "spill": detail.cell.spill,
    "spillAnchor": detail.anchor,
    "references": references,
  })))
}

// ─── 5. workbook_find (+ Copilot native_read) ────────────────────────────────

#[tracing::instrument(skip_all)]
pub(super) async fn find(params: &Value, auth: &McpAuthContext, state: &McpToolState) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "read:docs")?;
  find_for_user(params, auth.user_id, state).await
}

#[tracing::instrument(skip_all)]
pub(super) async fn find_for_user(params: &Value, user_id: Uuid, state: &McpToolState) -> Result<Value, HandlerError> {
  validate_allowed_keys(
    params,
    &[
      "workspace_id",
      "external_id",
      "query",
      "sheet",
      "match_case",
      "whole_cell",
      "search_formulas",
      "limit",
      "history_id",
      "locale",
    ],
  )?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let external_id = required_string(params, "external_id")?;
  let query = required_string(params, "query")?;
  if query.chars().count() > 256 {
    return Err((-32602, "query must be at most 256 characters".to_string()));
  }
  let sheet_selector = parse_optional_string(params, "sheet")?;
  let match_case = parse_optional_bool(params, "match_case", false)?;
  let whole_cell = parse_optional_bool(params, "whole_cell", false)?;
  let look_in_formulas = parse_optional_bool(params, "search_formulas", false)?;
  let limit = parse_optional_i64(params, "limit")?.unwrap_or(500).clamp(1, 500) as usize;
  let history_id = parse_optional_i64(params, "history_id")?;
  if history_id.is_some_and(|id| id <= 0) {
    return Err((-32602, "history_id must be a positive integer".to_string()));
  }
  let language = parse_language(params)?;

  let (resolved, _meta, doc_res) =
    resolve_workbook_doc(state, user_id, workspace_id, &external_id, DocAction::Read).await?;
  let service = workbook_service(state);
  let info = service
    .info(&doc_res, history_id)
    .await
    .map_err(map_workbook_auth_error)?;
  let sheet_id = match sheet_selector.as_deref() {
    Some(sel) => Some(resolve_visible_sheet(&info.sheets, sel).map_err(map_address_error)?.id),
    None => None,
  };

  let rev = ViewRevision {
    language,
    history_id,
    revision_id: info.pointer.revision_id,
  };
  let found = service
    .find(
      &doc_res,
      rev,
      FindQuery {
        sheet_id,
        query: query.clone(),
        match_case,
        whole_cell,
        look_in_formulas,
        limit,
      },
    )
    .await
    .map_err(map_workbook_auth_error)?;

  let truncated = found.total_count > found.matches.len();
  let matches: Vec<Value> = found
    .matches
    .into_iter()
    .map(|m| {
      json!({
        "sheetId": m.sheet_id.to_string(),
        "sheetName": m.sheet_name,
        "address": m.address,
        "row": m.row,
        "column": m.column,
        "display": m.display,
        "preview": m.preview,
      })
    })
    .collect();

  Ok(mcp_json_response(json!({
    "workspaceId": workspace_id.to_string(),
    "externalId": resolved.external_id,
    "revisionId": info.pointer.revision_id.to_string(),
    "query": query,
    "totalCount": found.total_count,
    "matchCount": matches.len(),
    "truncated": truncated,
    "matches": matches,
  })))
}

// ─── 6. workbook_filter_choices ──────────────────────────────────────────────

#[tracing::instrument(skip_all)]
pub(super) async fn filter_choices(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "read:docs")?;
  validate_allowed_keys(
    params,
    &["workspace_id", "external_id", "sheet", "column", "history_id"],
  )?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let external_id = required_string(params, "external_id")?;
  let sheet_selector = parse_optional_string(params, "sheet")?;
  let column_val = params
    .get("column")
    .ok_or_else(|| (-32602, "Missing required parameter: column".to_string()))?;
  let column = parse_column_selector(column_val, "column")?;
  let history_id = parse_optional_i64(params, "history_id")?;
  if history_id.is_some_and(|id| id <= 0) {
    return Err((-32602, "history_id must be a positive integer".to_string()));
  }

  let (resolved, _meta, doc_res) =
    resolve_workbook_doc(state, auth.user_id, workspace_id, &external_id, DocAction::Read).await?;
  let service = workbook_service(state);
  let info = service
    .info(&doc_res, history_id)
    .await
    .map_err(map_workbook_auth_error)?;
  let sheet = match sheet_selector.as_deref() {
    Some(sel) => resolve_visible_sheet(&info.sheets, sel).map_err(map_address_error)?,
    None => myoxus_application::xlsx::address::default_visible_sheet(&info.sheets).map_err(map_address_error)?,
  };
  let rev = ViewRevision {
    language: Language::En,
    history_id,
    revision_id: info.pointer.revision_id,
  };
  let choices = service
    .filter_choices(&doc_res, rev, sheet.id, column)
    .await
    .map_err(map_workbook_auth_error)?;

  let column_letter = column_to_letters(choices.column).map_err(map_address_error)?;
  let items: Vec<Value> = choices
    .items
    .into_iter()
    .map(|item| {
      json!({
        "value": item.value,
        "count": item.count,
        "checked": item.checked,
      })
    })
    .collect();

  Ok(mcp_json_response(json!({
    "workspaceId": workspace_id.to_string(),
    "externalId": resolved.external_id,
    "revisionId": info.pointer.revision_id.to_string(),
    "sheetId": sheet.id.to_string(),
    "sheetName": sheet.name,
    "column": choices.column,
    "columnLetter": column_letter,
    "active": choices.active,
    "hasBlanks": choices.has_blanks,
    "blanksChecked": choices.blanks_checked,
    "truncated": choices.truncated,
    "choices": items,
  })))
}

// ─── 7. workbook_functions_list ──────────────────────────────────────────────

#[tracing::instrument(skip_all)]
pub(super) async fn functions_list(
  params: &Value,
  auth: &McpAuthContext,
  _state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "read:docs")?;
  validate_allowed_keys(params, &["locale", "category", "query", "limit", "offset"])?;
  let language = parse_language(params)?;
  let category = parse_optional_string(params, "category")?;
  let query = parse_optional_string(params, "query")?;
  let limit = parse_optional_i64(params, "limit")?.unwrap_or(100).clamp(1, 600) as usize;
  let offset = parse_optional_i64(params, "offset")?.unwrap_or(0).max(0) as usize;

  let all = workbook_functions_catalog(language, category.as_deref(), query.as_deref());
  let total_count = all.len();
  let page: Vec<Value> = all
    .into_iter()
    .skip(offset)
    .take(limit)
    .map(|entry| {
      json!({
        "canonical": entry.canonical,
        "name": entry.name,
        "category": entry.category,
        "signature": entry.signature,
        "description": entry.description,
      })
    })
    .collect();
  let has_more = offset.saturating_add(page.len()) < total_count;

  Ok(mcp_json_response(json!({
    "locale": language_code(language),
    "separator": language.separator().to_string(),
    "totalCount": total_count,
    "returnedCount": page.len(),
    "hasMore": has_more,
    "functions": page,
  })))
}

// ─── 8. workbook_create ──────────────────────────────────────────────────────

#[tracing::instrument(skip_all)]
pub(super) async fn create(params: &Value, auth: &McpAuthContext, state: &McpToolState) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "write:docs")?;
  validate_allowed_keys(
    params,
    &[
      "workspace_id",
      "title",
      "idempotency_key",
      "folder_id",
      "locale",
      "sheets",
    ],
  )?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let title = required_string(params, "title")?;
  if title.chars().count() > 255 || title.contains(['/', '\\']) || title.chars().any(char::is_control) {
    return Err((
      -32602,
      "title must be 1..=255 safe characters without path separators or control chars".to_string(),
    ));
  }
  let idempotency_key = parse_required_idempotency_key(params)?;
  let folder_id = parse_optional_string(params, "folder_id")?;
  let language = parse_language(params)?;

  // Pre-validate optional seeded sheets before touching any durable state.
  let seed_sheets = params.get("sheets").and_then(Value::as_array);
  if let Some(raw_sheets) = params.get("sheets")
    && !raw_sheets.is_null()
    && seed_sheets.is_none()
  {
    return Err((-32602, "sheets must be an array of sheet seed objects".to_string()));
  }
  if let Some(list) = seed_sheets {
    if list.is_empty() || list.len() > MAX_SEED_SHEETS {
      return Err((
        -32602,
        format!("sheets must contain between 1 and {MAX_SEED_SHEETS} sheet definitions"),
      ));
    }
    for sheet_spec in list {
      let name = required_string(sheet_spec, "name")?;
      validate_sheet_name(&name).map_err(map_address_error)?;
    }
  }

  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::CreateDoc).await?;
  if folder_id.is_some() {
    assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::OrganizeUpdate).await?;
  }
  let blobs = state
    .blob_service
    .as_deref()
    .ok_or_else(|| (-32002, "Blob service is not configured on this MCP server".to_string()))?;

  let mut semantic = params.clone();
  if let Some(obj) = semantic.as_object_mut() {
    obj.remove("idempotency_key");
  }
  let guard = match begin_mcp_idempotency_with_payload("workbook_create", params, Some(&semantic), auth, state).await? {
    Ok(guard) => guard,
    Err(replay) => return Ok(replay),
  };

  let result: Result<Value, HandlerError> = async {
    let service = workbook_service(state);
    let scope = myoxus_application::permission::WorkspaceResource {
      workspace_id,
      user_id: auth.user_id,
    };
    let blank_op_id = deterministic_op_id(auth, "workbook_create", &idempotency_key, "blank");
    let filename = format!("{title}.xlsx");
    let created = service
      .import(
        &scope,
        blobs,
        myoxus_application::xlsx::WorkbookImport {
          operation_id: blank_op_id,
          filename,
          folder_id: folder_id.clone(),
          source: ImportSource::Blank,
        },
      )
      .await
      .map_err(map_import_error)?;
    let doc = match created {
      PageLifecycleResult::Committed(commit) => {
        publish_lifecycle(state, workspace_id, auth.user_id, &commit).await;
        commit.document
      }
      PageLifecycleResult::Replay(doc) => doc,
    };
    let doc_res = myoxus_application::permission::DocResource {
      workspace_id,
      user_id: auth.user_id,
      doc_id: doc.id,
    };

    if let Some(specs) = seed_sheets {
      let initial_info = service.info(&doc_res, None).await.map_err(map_workbook_auth_error)?;
      let initial_sheet_id = initial_info
        .sheets
        .first()
        .ok_or_else(|| (-32002, "Blank workbook has no initial sheet".to_string()))?
        .id;
      let mut mutations: Vec<WorkbookMutation> = Vec::new();
      let mut prev_sheet_id = initial_sheet_id;
      let mut resolved_sheets: Vec<(Uuid, &Value)> = Vec::with_capacity(specs.len());
      // Pass 1: create/rename all sheets first so cross-sheet formulas (e.g. sheet 0 referencing sheet 2)
      // resolve against every sheet in the workbook before any cells or filters are applied.
      for (idx, spec) in specs.iter().enumerate() {
        validate_allowed_keys(
          spec,
          &[
            "name",
            "rows",
            "freeze_rows",
            "freeze_columns",
            "column_widths",
            "auto_filter",
            "bold_header_row",
          ],
        )?;
        let name = required_string(spec, "name")?;
        let sheet_id = if idx == 0 {
          if name != "Sheet1" {
            mutations.push(WorkbookMutation::Structure {
              change: StructureCommand::Sheet(SheetCommand::Rename {
                sheet_id: initial_sheet_id,
                name: name.clone(),
              }),
              confirmation: None,
            });
          }
          initial_sheet_id
        } else {
          let new_id = deterministic_op_id(
            auth,
            "workbook_create:sheet",
            &idempotency_key,
            &format!("{idx}:{name}"),
          );
          mutations.push(WorkbookMutation::AddSheetWithId {
            after: prev_sheet_id,
            id: new_id,
            name: name.clone(),
          });
          prev_sheet_id = new_id;
          new_id
        };
        resolved_sheets.push((sheet_id, spec));
      }
      // Pass 2: populate cells/formulas, formatting, freeze panes, widths, and AutoFilters.
      for (sheet_id, spec) in resolved_sheets {
        let mut seeded_cols = 0u32;
        if let Some(rows_val) = spec.get("rows")
          && !rows_val.is_null()
        {
          let (r_count, c_count, cells) = parse_2d_values(rows_val, language)?;
          seeded_cols = c_count;
          mutations.push(WorkbookMutation::Edit(WorkbookEdit {
            target: CellRange {
              sheet_id,
              row: 0,
              column: 0,
              rows: r_count,
              columns: c_count,
            },
            command: CellCommand::Paste { cells, origin: None },
          }));
        }
        if parse_optional_bool(spec, "bold_header_row", false)? && seeded_cols > 0 {
          mutations.push(WorkbookMutation::Format {
            target: CellRange {
              sheet_id,
              row: 0,
              column: 0,
              rows: 1,
              columns: seeded_cols,
            },
            change: StyleChange::Bold(true),
          });
        }
        let freeze_rows = parse_optional_u32(spec, "freeze_rows")?.unwrap_or(0);
        let freeze_cols = parse_optional_u32(spec, "freeze_columns")?.unwrap_or(0);
        if freeze_rows > 0 || freeze_cols > 0 {
          mutations.push(WorkbookMutation::Freeze {
            sheet_id,
            rows: freeze_rows,
            columns: freeze_cols,
          });
        }
        if let Some(widths) = spec.get("column_widths").and_then(Value::as_array) {
          for w in widths {
            let col = parse_column_selector(
              w.get("column")
                .ok_or_else(|| (-32602, "column_widths entry requires 'column'".to_string()))?,
              "column",
            )?;
            let pixels = parse_optional_u32(w, "pixels")?
              .filter(|&p| (1..=1785).contains(&p))
              .ok_or_else(|| (-32602, "column_widths pixels must be 1..=1785".to_string()))?;
            mutations.push(WorkbookMutation::Resize {
              sheet_id,
              axis: LineAxis::Columns,
              at: col,
              pixels,
            });
          }
        }
        if let Some(af_a1) = parse_optional_string(spec, "auto_filter")? {
          let parsed = parse_a1_range(&af_a1).map_err(map_address_error)?;
          let target = parsed.into_cell_range(sheet_id).map_err(map_address_error)?;
          mutations.push(WorkbookMutation::AutoFilter(AutoFilterCommand::Toggle { target }));
        }
      }
      if mutations.len() > MAX_BATCH_COMMANDS {
        return Err((
          -32602,
          format!(
            "Seeded workbook expands to {} mutations, exceeding the {MAX_BATCH_COMMANDS}-command batch limit",
            mutations.len()
          ),
        ));
      }
      if !mutations.is_empty() {
        let seed_op_id = deterministic_op_id(auth, "workbook_create", &idempotency_key, "seed");
        let outcome = service
          .execute_batch(&doc_res, seed_op_id, initial_info.pointer.head_id, mutations, false)
          .await
          .map_err(map_workbook_auth_error)?;
        match outcome {
          WorkbookOutcome::Committed(commit) => {
            if commit.changed && !commit.replayed {
              publish_signal(state, workspace_id, doc.id, &doc.external_id, auth.user_id).await;
            }
          }
          WorkbookOutcome::Blocked(reason) => {
            return Err((
              -32602,
              format!("MIX_WORKBOOK_SEED_BLOCKED: {}", block_reason_str(reason)),
            ));
          }
          WorkbookOutcome::ConfirmExcel(count) => {
            return Err((
              -32602,
              format!("MIX_WORKBOOK_SEED_REQUIRES_EXCEL: {count} formula(s) require Excel calculation"),
            ));
          }
          WorkbookOutcome::ConfirmStructure(_) => {
            return Err((
              -32602,
              "MIX_WORKBOOK_SEED_CONFIRM_STRUCTURE: unexpected destructive structure command".to_string(),
            ));
          }
        }
      }
    }

    let final_info = service.info(&doc_res, None).await.map_err(map_workbook_auth_error)?;
    let sheets_out: Vec<Value> = visible_sheets(&final_info)
      .into_iter()
      .map(|s| {
        json!({
          "id": s.id.to_string(),
          "name": s.name,
          "rowCount": s.row_count,
          "columnCount": s.column_count,
        })
      })
      .collect();
    Ok(with_internal_document_identity(
      mcp_json_response(json!({
        "workspaceId": workspace_id.to_string(),
        "externalId": doc.external_id,
        "title": doc.title,
        "headId": final_info.pointer.head_id.to_string(),
        "revisionId": final_info.pointer.revision_id.to_string(),
        "sheets": sheets_out,
      })),
      doc.id,
    ))
  }
  .await;

  finish_or_abort_mcp_write(guard, state, auth, result).await
}

// ─── 9. workbook_edit ────────────────────────────────────────────────────────

/// Virtual sheet directory tracked while compiling a multi-command MCP batch so
/// `add_sheet` and `rename_sheet` immediately make the new sheet name addressable
/// by subsequent commands in the SAME atomic batch.
struct BatchSheetTracker {
  sheets: Vec<SheetInfo>,
}

impl BatchSheetTracker {
  fn new(sheets: &[SheetInfo]) -> Self {
    Self {
      sheets: sheets
        .iter()
        .map(|s| SheetInfo {
          findings: Vec::new(),
          id: s.id,
          name: s.name.clone(),
          visibility: s.visibility,
          active: s.active,
          row_count: s.row_count,
          column_count: s.column_count,
          default_row_height: s.default_row_height,
          default_column_width: s.default_column_width,
          frozen_rows: s.frozen_rows,
          frozen_columns: s.frozen_columns,
          gridlines: s.gridlines,
          protected: s.protected,
          format_cells: s.format_cells,
          resize_rows: s.resize_rows,
          resize_columns: s.resize_columns,
          object_count: s.object_count,
          auto_filter: None,
          conditional_format_count: s.conditional_format_count,
        })
        .collect(),
    }
  }

  fn resolve_sheet(&self, selector: Option<&str>) -> Result<Uuid, HandlerError> {
    let sheet = match selector {
      Some(sel) => resolve_visible_sheet(&self.sheets, sel).map_err(map_address_error)?,
      None => myoxus_application::xlsx::address::default_visible_sheet(&self.sheets).map_err(map_address_error)?,
    };
    Ok(sheet.id)
  }

  fn resolve_range(&self, cmd: &Value, range_key: &str, sheet_key: &str) -> Result<CellRange, HandlerError> {
    let sheet_sel = parse_optional_string(cmd, sheet_key)?;
    let a1 = parse_optional_string(cmd, range_key)?;
    let zero_based = if range_key == "range" {
      match (
        parse_optional_u32(cmd, "row")?,
        parse_optional_u32(cmd, "column")?,
        parse_optional_u32(cmd, "rows")?,
        parse_optional_u32(cmd, "columns")?,
      ) {
        (None, None, None, None) => None,
        (Some(r), Some(c), Some(rs), Some(cs)) => Some((r, c, rs, cs)),
        _ => {
          return Err((
            -32602,
            "row, column, rows, and columns must all be provided together".to_string(),
          ));
        }
      }
    } else {
      None
    };
    let (_, range) =
      resolve_range_target(&self.sheets, sheet_sel.as_deref(), a1.as_deref(), zero_based).map_err(map_address_error)?;
    Ok(range)
  }

  fn add_virtual(&mut self, after: Uuid, id: Uuid, name: String) {
    let pos = self
      .sheets
      .iter()
      .position(|s| s.id == after)
      .map_or(self.sheets.len(), |idx| idx + 1);
    self.sheets.insert(
      pos,
      SheetInfo {
        findings: Vec::new(),
        id,
        name,
        visibility: SheetVisibility::Visible,
        active: false,
        row_count: 0,
        column_count: 0,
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
      },
    );
  }

  fn rename_virtual(&mut self, id: Uuid, name: String) {
    if let Some(sheet) = self.sheets.iter_mut().find(|s| s.id == id) {
      sheet.name = name;
    }
  }

  fn delete_virtual(&mut self, id: Uuid) {
    self.sheets.retain(|s| s.id != id);
  }
}

fn compile_edit_commands(
  raw_commands: &[Value],
  initial_sheets: &[SheetInfo],
  language: Language,
  auth: &McpAuthContext,
  idempotency_key: &str,
) -> Result<Vec<WorkbookMutation>, HandlerError> {
  let mut tracker = BatchSheetTracker::new(initial_sheets);
  let mut out: Vec<WorkbookMutation> = Vec::new();
  let multi_input = raw_commands.len() > 1;

  for (idx, cmd) in raw_commands.iter().enumerate() {
    let action = required_string(cmd, "action")?;
    match action.as_str() {
      "undo" => {
        if multi_input {
          return Err((
            -32602,
            "MIX_WORKBOOK_INVALID_COMMAND: undo cannot be combined with other commands in a batch".to_string(),
          ));
        }
        out.push(WorkbookMutation::Undo);
      }
      "redo" => {
        if multi_input {
          return Err((
            -32602,
            "MIX_WORKBOOK_INVALID_COMMAND: redo cannot be combined with other commands in a batch".to_string(),
          ));
        }
        out.push(WorkbookMutation::Redo);
      }
      "recalculate" => {
        out.push(WorkbookMutation::Recalculate);
      }
      "set_cell" => {
        let sheet_sel = parse_optional_string(cmd, "sheet")?;
        let cell_a1 = parse_optional_string(cmd, "cell")?;
        let zero_based = match (parse_optional_u32(cmd, "row")?, parse_optional_u32(cmd, "column")?) {
          (None, None) => None,
          (Some(r), Some(c)) => Some((r, c)),
          _ => return Err((-32602, "row and column must both be provided together".to_string())),
        };
        let (sheet, addr) = resolve_cell_target(&tracker.sheets, sheet_sel.as_deref(), cell_a1.as_deref(), zero_based)
          .map_err(map_address_error)?;
        let val = cmd
          .get("value")
          .ok_or_else(|| (-32602, "set_cell requires a 'value' field".to_string()))?;
        let input = parse_cell_input(val, language)?;
        out.push(WorkbookMutation::Edit(WorkbookEdit {
          target: CellRange {
            sheet_id: sheet.id,
            row: addr.row,
            column: addr.column,
            rows: 1,
            columns: 1,
          },
          command: CellCommand::Set(input),
        }));
      }
      "set_range" => {
        let values_val = cmd
          .get("values")
          .ok_or_else(|| (-32602, "set_range requires a 2D 'values' array".to_string()))?;
        let (v_rows, v_cols, cells) = parse_2d_values(values_val, language)?;
        let sheet_sel = parse_optional_string(cmd, "sheet")?;
        let range_a1 = parse_optional_string(cmd, "range")?;
        let cell_a1 = parse_optional_string(cmd, "start_cell")?;
        let target = if let Some(a1) = range_a1 {
          let parsed = parse_a1_range(&a1).map_err(map_address_error)?;
          let sheet = match (sheet_sel.as_deref(), parsed.sheet.as_deref()) {
            (Some(s1), Some(s2)) => {
              let r1 = resolve_visible_sheet(&tracker.sheets, s1).map_err(map_address_error)?;
              let r2 = resolve_visible_sheet(&tracker.sheets, s2).map_err(map_address_error)?;
              if r1.id != r2.id {
                return Err(map_address_error(AddressError::ConflictingSheet));
              }
              r1
            }
            (Some(s), None) | (None, Some(s)) => {
              resolve_visible_sheet(&tracker.sheets, s).map_err(map_address_error)?
            }
            (None, None) => {
              myoxus_application::xlsx::address::default_visible_sheet(&tracker.sheets).map_err(map_address_error)?
            }
          };
          // If caller passed a single top-left anchor (e.g., "A1"), size from `values`.
          let (rows, cols) = if parsed.rows == 1 && parsed.columns == 1 {
            (v_rows, v_cols)
          } else {
            if parsed.rows != v_rows || parsed.columns != v_cols {
              return Err((
                -32602,
                format!(
                  "set_range dimensions ({}x{}) do not match values matrix ({}x{})",
                  parsed.rows, parsed.columns, v_rows, v_cols
                ),
              ));
            }
            (parsed.rows, parsed.columns)
          };
          CellRange {
            sheet_id: sheet.id,
            row: parsed.start_row,
            column: parsed.start_column,
            rows,
            columns: cols,
          }
        } else if let Some(start) = cell_a1 {
          let (sheet, addr) = resolve_cell_target(&tracker.sheets, sheet_sel.as_deref(), Some(&start), None)
            .map_err(map_address_error)?;
          CellRange {
            sheet_id: sheet.id,
            row: addr.row,
            column: addr.column,
            rows: v_rows,
            columns: v_cols,
          }
        } else {
          let row = parse_optional_u32(cmd, "row")?.unwrap_or(0);
          let column = parse_optional_u32(cmd, "column")?.unwrap_or(0);
          let sheet_id = tracker.resolve_sheet(sheet_sel.as_deref())?;
          CellRange {
            sheet_id,
            row,
            column,
            rows: v_rows,
            columns: v_cols,
          }
        };
        if !target.is_valid() {
          return Err((
            -32602,
            "MIX_WORKBOOK_INVALID_RANGE: target exceeds sheet bounds".to_string(),
          ));
        }
        out.push(WorkbookMutation::Edit(WorkbookEdit {
          target,
          command: CellCommand::Paste { cells, origin: None },
        }));
      }
      "clear_range" => {
        let target = tracker.resolve_range(cmd, "range", "sheet")?;
        out.push(WorkbookMutation::Edit(WorkbookEdit {
          target,
          command: CellCommand::Clear,
        }));
      }
      "fill_range" => {
        let source = tracker.resolve_range(cmd, "source_range", "sheet")?;
        let target = tracker.resolve_range(cmd, "target_range", "sheet")?;
        if source.sheet_id != target.sheet_id {
          return Err((
            -32602,
            "fill_range source_range and target_range must be on the same sheet".to_string(),
          ));
        }
        out.push(WorkbookMutation::Edit(WorkbookEdit {
          target,
          command: CellCommand::Fill { source },
        }));
      }
      "find_replace" => {
        let find = required_string(cmd, "find")?;
        let replace = cmd
          .get("replace")
          .and_then(Value::as_str)
          .ok_or_else(|| (-32602, "find_replace requires a string 'replace' field".to_string()))?
          .to_string();
        let sheet_sel = parse_optional_string(cmd, "sheet")?;
        let range_sel = parse_optional_string(cmd, "range")?;
        let (sheet_id, target) = if range_sel.is_some() {
          let r = tracker.resolve_range(cmd, "range", "sheet")?;
          (Some(r.sheet_id), Some(r))
        } else if let Some(sel) = sheet_sel.as_deref() {
          (Some(tracker.resolve_sheet(Some(sel))?), None)
        } else {
          (None, None)
        };
        out.push(WorkbookMutation::Replace(ReplaceCommand {
          sheet_id,
          target,
          find,
          replace,
          match_case: parse_optional_bool(cmd, "match_case", false)?,
          whole_cell: parse_optional_bool(cmd, "whole_cell", false)?,
          replace_all: parse_optional_bool(cmd, "replace_all", true)?,
          language,
        }));
      }
      "add_sheet" => {
        let name = required_string(cmd, "name")?;
        validate_sheet_name(&name).map_err(map_address_error)?;
        let after = match parse_optional_string(cmd, "after_sheet")? {
          Some(sel) => tracker.resolve_sheet(Some(&sel))?,
          None => tracker
            .sheets
            .last()
            .map(|s| s.id)
            .ok_or_else(|| (-32602, "Workbook has no existing sheet".to_string()))?,
        };
        let new_id = deterministic_op_id(auth, "workbook_edit:sheet", idempotency_key, &format!("{idx}:{name}"));
        tracker.add_virtual(after, new_id, name.clone());
        out.push(WorkbookMutation::AddSheetWithId {
          after,
          id: new_id,
          name,
        });
      }
      "rename_sheet" => {
        let sheet_sel = required_string(cmd, "sheet")?;
        let sheet_id = tracker.resolve_sheet(Some(&sheet_sel))?;
        let name = required_string(cmd, "name")?;
        validate_sheet_name(&name).map_err(map_address_error)?;
        tracker.rename_virtual(sheet_id, name.clone());
        out.push(WorkbookMutation::Structure {
          change: StructureCommand::Sheet(SheetCommand::Rename { sheet_id, name }),
          confirmation: None,
        });
      }
      "move_sheet" => {
        let sheet_sel = required_string(cmd, "sheet")?;
        let to_sel = required_string(cmd, "to_sheet")?;
        let sheet_id = tracker.resolve_sheet(Some(&sheet_sel))?;
        let to = tracker.resolve_sheet(Some(&to_sel))?;
        out.push(WorkbookMutation::Structure {
          change: StructureCommand::Sheet(SheetCommand::Move { sheet_id, to }),
          confirmation: None,
        });
      }
      "delete_sheet" => {
        let sheet_sel = required_string(cmd, "sheet")?;
        let sheet_id = tracker.resolve_sheet(Some(&sheet_sel))?;
        let confirmation = parse_optional_string(cmd, "confirmation")?;
        tracker.delete_virtual(sheet_id);
        out.push(WorkbookMutation::Structure {
          change: StructureCommand::Sheet(SheetCommand::Delete { sheet_id }),
          confirmation,
        });
      }
      "insert_rows" | "delete_rows" | "insert_columns" | "delete_columns" => {
        let sheet_sel = parse_optional_string(cmd, "sheet")?;
        let sheet_id = tracker.resolve_sheet(sheet_sel.as_deref())?;
        let is_row = matches!(action.as_str(), "insert_rows" | "delete_rows");
        let is_insert = matches!(action.as_str(), "insert_rows" | "insert_columns");
        let at_val = cmd
          .get("at")
          .ok_or_else(|| (-32602, format!("{action} requires 'at'")))?;
        let at = if is_row {
          at_val
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .filter(|&r| r < CellRange::MAX_ROWS)
            .ok_or_else(|| (-32602, "at must be a 0-based row index".to_string()))?
        } else {
          parse_column_selector(at_val, "at")?
        };
        let count = parse_optional_u32(cmd, "count")?
          .filter(|&c| c > 0 && c <= if is_row { 1_000 } else { 256 })
          .ok_or_else(|| (-32602, format!("{action} count out of range")))?;
        let confirmation = if is_insert {
          None
        } else {
          parse_optional_string(cmd, "confirmation")?
        };
        out.push(WorkbookMutation::Structure {
          change: StructureCommand::Lines(LineEdit {
            sheet_id,
            axis: if is_row { LineAxis::Rows } else { LineAxis::Columns },
            action: if is_insert {
              LineAction::Insert
            } else {
              LineAction::Delete
            },
            at,
            count,
          }),
          confirmation,
        });
      }
      "format_range" => {
        let target = tracker.resolve_range(cmd, "range", "sheet")?;
        let mut expanded = Vec::new();
        if let Some(v) = cmd.get("bold").and_then(Value::as_bool) {
          expanded.push(StyleChange::Bold(v));
        }
        if let Some(v) = cmd.get("italic").and_then(Value::as_bool) {
          expanded.push(StyleChange::Italic(v));
        }
        if let Some(v) = cmd.get("underline").and_then(Value::as_bool) {
          expanded.push(StyleChange::Underline(v));
        }
        if let Some(v) = cmd.get("strike").and_then(Value::as_bool) {
          expanded.push(StyleChange::Strike(v));
        }
        if let Some(v) = cmd.get("wrap").and_then(Value::as_bool) {
          expanded.push(StyleChange::Wrap(v));
        }
        if let Some(raw) = parse_optional_string(cmd, "horizontal")? {
          let h = match raw.as_str() {
            "general" => Horizontal::General,
            "left" => Horizontal::Left,
            "center" => Horizontal::Center,
            "right" => Horizontal::Right,
            "fill" => Horizontal::Fill,
            "justify" => Horizontal::Justify,
            "center_across" => Horizontal::CenterAcross,
            "distributed" => Horizontal::Distributed,
            _ => return Err((-32602, format!("Unsupported horizontal alignment: {raw}"))),
          };
          expanded.push(StyleChange::Horizontal(h));
        }
        if let Some(raw) = parse_optional_string(cmd, "vertical")? {
          let v = match raw.as_str() {
            "top" => Vertical::Top,
            "center" => Vertical::Center,
            "bottom" => Vertical::Bottom,
            "justify" => Vertical::Justify,
            "distributed" => Vertical::Distributed,
            _ => return Err((-32602, format!("Unsupported vertical alignment: {raw}"))),
          };
          expanded.push(StyleChange::Vertical(v));
        }
        if let Some(raw) = parse_optional_string(cmd, "number_format")? {
          let preset = match raw.as_str() {
            "general" => NumberPreset::General,
            "number" => NumberPreset::Number,
            "comma" => NumberPreset::Comma,
            "date" => NumberPreset::Date,
            "percentage" => NumberPreset::Percentage,
            "euro" => NumberPreset::Euro,
            "dollar" | "currency" => NumberPreset::Dollar,
            "pound" => NumberPreset::Pound,
            _ => return Err((-32602, format!("Unsupported number_format preset: {raw}"))),
          };
          expanded.push(StyleChange::Number(preset));
        }
        if let Some(raw) = parse_optional_string(cmd, "decimals")? {
          let step = match raw.as_str() {
            "increase" => DecimalStep::Increase,
            "decrease" => DecimalStep::Decrease,
            _ => return Err((-32602, "decimals must be 'increase' or 'decrease'".to_string())),
          };
          expanded.push(StyleChange::Decimals(step));
        }
        if let Some(ff) = cmd.get("font_family") {
          match ff {
            Value::Null => expanded.push(StyleChange::FontFamily(None)),
            Value::String(s) if !s.trim().is_empty() && s.len() <= 64 => {
              expanded.push(StyleChange::FontFamily(Some(s.trim().to_string())));
            }
            _ => {
              return Err((
                -32602,
                "font_family must be a non-empty string (<=64 chars) or null".to_string(),
              ));
            }
          }
        }
        if let Some(fs) = cmd.get("font_size") {
          let size = fs
            .as_u64()
            .and_then(|v| u16::try_from(v).ok())
            .filter(|&s| (6..=72).contains(&s))
            .ok_or_else(|| (-32602, "font_size must be an integer between 6 and 72".to_string()))?;
          expanded.push(StyleChange::FontSize(size));
        }
        if let Some(fg) = cmd.get("foreground") {
          expanded.push(StyleChange::Foreground(parse_hex_color(fg, "foreground")?));
        }
        if let Some(bg) = cmd.get("background") {
          expanded.push(StyleChange::Background(parse_hex_color(bg, "background")?));
        }
        if let Some(raw) = parse_optional_string(cmd, "border")? {
          let preset = match raw.as_str() {
            "none" => BorderPreset::None,
            "all" => BorderPreset::All,
            "outside" => BorderPreset::Outside,
            "top" => BorderPreset::Top,
            "bottom" => BorderPreset::Bottom,
            "bottom_double" => BorderPreset::BottomDouble,
            "top_and_bottom_double" => BorderPreset::TopAndBottomDouble,
            "left" => BorderPreset::Left,
            "right" => BorderPreset::Right,
            _ => return Err((-32602, format!("Unsupported border preset: {raw}"))),
          };
          expanded.push(StyleChange::Border(preset));
        }
        if expanded.is_empty() {
          return Err((
            -32602,
            "format_range requires at least one formatting property".to_string(),
          ));
        }
        for change in expanded {
          out.push(WorkbookMutation::Format { target, change });
        }
      }
      "paint_format" => {
        let src_sheet = parse_optional_string(cmd, "source_sheet")?.or(parse_optional_string(cmd, "sheet")?);
        let dst_sheet = parse_optional_string(cmd, "target_sheet")?.or(parse_optional_string(cmd, "sheet")?);
        let src_a1 = required_string(cmd, "source_range")?;
        let dst_a1 = required_string(cmd, "target_range")?;
        let (_, source) = resolve_range_target(&tracker.sheets, src_sheet.as_deref(), Some(&src_a1), None)
          .map_err(map_address_error)?;
        let (_, target) = resolve_range_target(&tracker.sheets, dst_sheet.as_deref(), Some(&dst_a1), None)
          .map_err(map_address_error)?;
        out.push(WorkbookMutation::PaintFormat { source, target });
      }
      "merge_cells" => {
        let target = tracker.resolve_range(cmd, "range", "sheet")?;
        let mode = match parse_optional_string(cmd, "mode")?.as_deref().unwrap_or("merge") {
          "merge_center" => MergeMode::MergeCenter,
          "merge" => MergeMode::Merge,
          "unmerge" => MergeMode::Unmerge,
          other => return Err((-32602, format!("Unsupported merge mode: {other}"))),
        };
        out.push(WorkbookMutation::Merge { target, mode });
      }
      "resize_rows" => {
        let sheet_id = tracker.resolve_sheet(parse_optional_string(cmd, "sheet")?.as_deref())?;
        let pixels = parse_optional_u32(cmd, "pixels")?
          .filter(|&p| (1..=546).contains(&p))
          .ok_or_else(|| (-32602, "resize_rows pixels must be 1..=546".to_string()))?;
        if let Some(rows_arr) = cmd.get("rows").and_then(Value::as_array) {
          if rows_arr.is_empty() {
            return Err((-32602, "resize_rows rows array must not be empty".to_string()));
          }
          for r_val in rows_arr {
            let r = r_val
              .as_u64()
              .and_then(|v| u32::try_from(v).ok())
              .filter(|&v| v < CellRange::MAX_ROWS)
              .ok_or_else(|| (-32602, "resize_rows entry must be a 0-based row index".to_string()))?;
            out.push(WorkbookMutation::Resize {
              sheet_id,
              axis: LineAxis::Rows,
              at: r,
              pixels,
            });
          }
        } else {
          let r = parse_optional_u32(cmd, "row")?
            .filter(|&v| v < CellRange::MAX_ROWS)
            .ok_or_else(|| (-32602, "resize_rows requires 'row' or 'rows'".to_string()))?;
          out.push(WorkbookMutation::Resize {
            sheet_id,
            axis: LineAxis::Rows,
            at: r,
            pixels,
          });
        }
      }
      "resize_columns" => {
        let sheet_id = tracker.resolve_sheet(parse_optional_string(cmd, "sheet")?.as_deref())?;
        let pixels = parse_optional_u32(cmd, "pixels")?
          .filter(|&p| (1..=1785).contains(&p))
          .ok_or_else(|| (-32602, "resize_columns pixels must be 1..=1785".to_string()))?;
        if let Some(cols_arr) = cmd.get("columns").and_then(Value::as_array) {
          if cols_arr.is_empty() {
            return Err((-32602, "resize_columns columns array must not be empty".to_string()));
          }
          for c_val in cols_arr {
            let col = parse_column_selector(c_val, "columns")?;
            out.push(WorkbookMutation::Resize {
              sheet_id,
              axis: LineAxis::Columns,
              at: col,
              pixels,
            });
          }
        } else {
          let col_val = cmd
            .get("column")
            .ok_or_else(|| (-32602, "resize_columns requires 'column' or 'columns'".to_string()))?;
          let col = parse_column_selector(col_val, "column")?;
          out.push(WorkbookMutation::Resize {
            sheet_id,
            axis: LineAxis::Columns,
            at: col,
            pixels,
          });
        }
      }
      "freeze_panes" => {
        let sheet_id = tracker.resolve_sheet(parse_optional_string(cmd, "sheet")?.as_deref())?;
        let rows = parse_optional_u32(cmd, "rows")?.unwrap_or(0);
        let columns = parse_optional_u32(cmd, "columns")?.unwrap_or(0);
        out.push(WorkbookMutation::Freeze {
          sheet_id,
          rows,
          columns,
        });
      }
      "sort_range" => {
        let target = tracker.resolve_range(cmd, "range", "sheet")?;
        let keys_arr = cmd
          .get("keys")
          .and_then(Value::as_array)
          .filter(|a| !a.is_empty() && a.len() <= 8)
          .ok_or_else(|| (-32602, "sort_range requires 1..=8 keys".to_string()))?;
        let mut keys = Vec::with_capacity(keys_arr.len());
        for key in keys_arr {
          let col_val = key
            .get("column")
            .ok_or_else(|| (-32602, "sort key requires 'column'".to_string()))?;
          let column = parse_column_selector(col_val, "column")?;
          let descending = parse_optional_bool(key, "descending", false)?;
          keys.push(SortKey { column, descending });
        }
        let has_header = match cmd.get("has_header") {
          None | Some(Value::Null) => None,
          Some(Value::Bool(b)) => Some(*b),
          Some(_) => return Err((-32602, "has_header must be a boolean or null".to_string())),
        };
        let match_case = parse_optional_bool(cmd, "match_case", false)?;
        let auto_expand = parse_optional_bool(cmd, "auto_expand", false)?;
        out.push(WorkbookMutation::Sort {
          target,
          keys,
          has_header,
          match_case,
          auto_expand,
        });
      }
      "auto_filter" => {
        let mode = required_string(cmd, "mode")?;
        let af_cmd = match mode.as_str() {
          "toggle" => AutoFilterCommand::Toggle {
            target: tracker.resolve_range(cmd, "range", "sheet")?,
          },
          "filter_values" => {
            let sheet_id = tracker.resolve_sheet(parse_optional_string(cmd, "sheet")?.as_deref())?;
            let col_val = cmd
              .get("column")
              .ok_or_else(|| (-32602, "auto_filter filter_values requires 'column'".to_string()))?;
            let column = parse_column_selector(col_val, "column")?;
            let values_arr = cmd.get("values").and_then(Value::as_array).ok_or_else(|| {
              (
                -32602,
                "auto_filter filter_values requires string 'values' array".to_string(),
              )
            })?;
            if values_arr.len() > 2_000 {
              return Err((-32602, "auto_filter values exceeds 2,000 items".to_string()));
            }
            let mut values = Vec::with_capacity(values_arr.len());
            for item in values_arr {
              values.push(
                item
                  .as_str()
                  .ok_or_else(|| (-32602, "auto_filter values must be strings".to_string()))?
                  .to_string(),
              );
            }
            let include_blanks = parse_optional_bool(cmd, "include_blanks", false)?;
            AutoFilterCommand::FilterValues {
              sheet_id,
              column,
              values,
              include_blanks,
            }
          }
          "clear_column" => {
            let sheet_id = tracker.resolve_sheet(parse_optional_string(cmd, "sheet")?.as_deref())?;
            let col_val = cmd
              .get("column")
              .ok_or_else(|| (-32602, "auto_filter clear_column requires 'column'".to_string()))?;
            let column = parse_column_selector(col_val, "column")?;
            AutoFilterCommand::ClearColumn { sheet_id, column }
          }
          "clear_all" => {
            let sheet_id = tracker.resolve_sheet(parse_optional_string(cmd, "sheet")?.as_deref())?;
            AutoFilterCommand::ClearAll { sheet_id }
          }
          other => return Err((-32602, format!("Unsupported auto_filter mode: {other}"))),
        };
        out.push(WorkbookMutation::AutoFilter(af_cmd));
      }
      "conditional_format" => {
        let mode = required_string(cmd, "mode")?;
        let cf_cmd = match mode.as_str() {
          "highlight" => {
            let target = tracker.resolve_range(cmd, "range", "sheet")?;
            let op = match required_string(cmd, "op")?.as_str() {
              "greater" => CfHighlightOp::Greater,
              "less" => CfHighlightOp::Less,
              "equal" => CfHighlightOp::Equal,
              "not_equal" => CfHighlightOp::NotEqual,
              "between" => CfHighlightOp::Between,
              "contains_text" => CfHighlightOp::ContainsText,
              "duplicate" => CfHighlightOp::Duplicate,
              other => return Err((-32602, format!("Unsupported conditional_format op: {other}"))),
            };
            let preset = match parse_optional_string(cmd, "preset")?.as_deref().unwrap_or("green") {
              "red" => CfHighlightPreset::Red,
              "yellow" => CfHighlightPreset::Yellow,
              "green" => CfHighlightPreset::Green,
              "blue" => CfHighlightPreset::Blue,
              other => return Err((-32602, format!("Unsupported highlight preset: {other}"))),
            };
            let value_a = parse_optional_string(cmd, "value_a")?;
            let value_b = parse_optional_string(cmd, "value_b")?;
            ConditionalFormatCommand::Highlight {
              target,
              op,
              value_a,
              value_b,
              preset,
            }
          }
          "color_scale" => {
            let target = tracker.resolve_range(cmd, "range", "sheet")?;
            let preset = match parse_optional_string(cmd, "preset")?
              .as_deref()
              .unwrap_or("green_yellow_red")
            {
              "green_yellow_red" => CfColorScalePreset::GreenYellowRed,
              "red_yellow_green" => CfColorScalePreset::RedYellowGreen,
              "blue_white_red" => CfColorScalePreset::BlueWhiteRed,
              other => return Err((-32602, format!("Unsupported color_scale preset: {other}"))),
            };
            ConditionalFormatCommand::ColorScale { target, preset }
          }
          "data_bar" => {
            let target = tracker.resolve_range(cmd, "range", "sheet")?;
            let color = match cmd.get("color") {
              Some(v) => parse_hex_color(v, "color")?.unwrap_or(0x3B_82_F6),
              None => 0x3B_82_F6,
            };
            ConditionalFormatCommand::DataBar { target, color }
          }
          "clear_range" => ConditionalFormatCommand::ClearRange {
            target: tracker.resolve_range(cmd, "range", "sheet")?,
          },
          "clear_sheet" => ConditionalFormatCommand::ClearSheet {
            sheet_id: tracker.resolve_sheet(parse_optional_string(cmd, "sheet")?.as_deref())?,
          },
          other => return Err((-32602, format!("Unsupported conditional_format mode: {other}"))),
        };
        out.push(WorkbookMutation::ConditionalFormat(cf_cmd));
      }
      other => return Err((-32602, format!("Unsupported workbook_edit action: {other}"))),
    }
    if out.len() > MAX_BATCH_COMMANDS {
      return Err((
        -32602,
        format!("Expanded workbook_edit batch exceeds the {MAX_BATCH_COMMANDS}-command atomic limit"),
      ));
    }
  }
  if out.is_empty() {
    return Err((-32602, "workbook_edit requires at least one command".to_string()));
  }
  Ok(out)
}

fn structure_impact_json(impact: &StructureImpact) -> Value {
  json!({
    "confirmation": impact.confirmation,
    "sheets": impact.sheets,
    "references": impact.references,
    "formulas": impact.formulas,
    "affectedResults": impact.affected_results,
    "names": impact.names,
    "broken": impact.broken,
    "deletedCells": impact.deleted_cells,
    "deletedAnchors": impact.deleted_anchors,
  })
}

#[tracing::instrument(skip_all)]
pub(super) async fn edit(params: &Value, auth: &McpAuthContext, state: &McpToolState) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "write:docs")?;
  validate_allowed_keys(
    params,
    &[
      "workspace_id",
      "external_id",
      "base_revision",
      "idempotency_key",
      "locale",
      "accept_excel_calculation",
      "calc_table",
      "command",
      "commands",
    ],
  )?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let external_id = required_string(params, "external_id")?;
  let base_revision = parse_uuid(params, "base_revision")?;
  let idempotency_key = parse_required_idempotency_key(params)?;
  let language = parse_language(params)?;
  let accept_excel_calculation = parse_optional_bool(params, "accept_excel_calculation", false)?;

  let raw_commands: Vec<Value> = match (params.get("command"), params.get("commands")) {
    (Some(_), Some(_)) | (None, None) => {
      return Err((
        -32602,
        "Exactly one of 'command' or 'commands' must be provided".to_string(),
      ));
    }
    (Some(single), None) => {
      if !single.is_object() {
        return Err((-32602, "command must be an object".to_string()));
      }
      vec![single.clone()]
    }
    (None, Some(many)) => {
      let arr = many
        .as_array()
        .ok_or_else(|| (-32602, "commands must be a non-empty array".to_string()))?;
      if arr.is_empty() || arr.len() > MAX_BATCH_COMMANDS {
        return Err((
          -32602,
          format!("commands must contain between 1 and {MAX_BATCH_COMMANDS} items"),
        ));
      }
      arr.clone()
    }
  };

  let (resolved, _meta, doc_res) =
    resolve_workbook_doc(state, auth.user_id, workspace_id, &external_id, DocAction::Update).await?;

  // Optional Calc Table scope check before idempotency admission.
  let calc_scope = if let Some(ct) = params.get("calc_table").filter(|v| !v.is_null()) {
    validate_allowed_keys(ct, &["page_external_id", "block_id", "anchor_id"])?;
    let page_ext = required_string(ct, "page_external_id")?;
    let block_id = required_string(ct, "block_id")?;
    let page_resolved = resolve_external_document_for_mcp(&state.doc_service, workspace_id, &page_ext).await?;
    resolve_doc_in_workspace(&state.doc_service, workspace_id, page_resolved.internal_id).await?;
    assert_doc_permission(
      state,
      auth.user_id,
      workspace_id,
      page_resolved.internal_id,
      DocAction::Update,
    )
    .await?;
    let anchor_id = match parse_optional_uuid(ct, "anchor_id")? {
      Some(id) => id,
      None => {
        let snapshot = state
          .doc_service
          .load
          .load_full_doc(workspace_id, page_resolved.internal_id)
          .await
          .map_err(map_workbook_auth_error)?;
        yjs::document_embed::calc_tables_in_snapshot(&snapshot)
          .into_iter()
          .find(|(bid, wb_ext, _)| bid == &block_id && wb_ext == &resolved.external_id)
          .map(|(_, _, aid)| aid)
          .ok_or_else(|| {
            (
              -32004,
              "MIX_CALC_TABLE_UNAVAILABLE: calc table block not found".to_string(),
            )
          })?
      }
    };
    Some((
      myoxus_application::permission::DocResource {
        workspace_id,
        user_id: auth.user_id,
        doc_id: page_resolved.internal_id,
      },
      CalcLink {
        block_id,
        workbook_id: resolved.external_id.clone(),
        anchor_id,
      },
    ))
  } else {
    None
  };

  let mut semantic = params.clone();
  if let Some(obj) = semantic.as_object_mut() {
    obj.remove("idempotency_key");
    obj.insert("external_id".to_string(), json!(resolved.internal_id));
  }
  let guard = match begin_mcp_idempotency_with_payload("workbook_edit", params, Some(&semantic), auth, state).await? {
    Ok(guard) => guard,
    Err(replay) => return Ok(mark_replay_flag(replay)),
  };

  let service = workbook_service(state);
  let op_id = deterministic_op_id(auth, "workbook_edit", &idempotency_key, "op");
  let outcome_res: Result<WorkbookOutcome, HandlerError> = async {
    let info = service.info(&doc_res, None).await.map_err(map_workbook_auth_error)?;
    if info.pointer.head_id != base_revision {
      return Err((-32602, "MIX_WORKBOOK_HEAD_CHANGED".to_string()));
    }
    let mutations = compile_edit_commands(&raw_commands, &info.sheets, language, auth, &idempotency_key)?;
    if let Some((page_res, link)) = calc_scope {
      service
        .execute_batch_in_calc_table(
          &page_res,
          &doc_res,
          link,
          op_id,
          base_revision,
          mutations,
          accept_excel_calculation,
        )
        .await
        .map_err(map_workbook_auth_error)
    } else {
      service
        .execute_batch(&doc_res, op_id, base_revision, mutations, accept_excel_calculation)
        .await
        .map_err(map_workbook_auth_error)
    }
  }
  .await;

  let outcome = match outcome_res {
    Ok(outcome) => outcome,
    Err(err) => {
      abort_pending_guard(guard, state).await;
      return Err(err);
    }
  };

  match outcome {
    WorkbookOutcome::Committed(commit) => {
      if commit.changed && !commit.replayed {
        publish_signal(
          state,
          workspace_id,
          resolved.internal_id,
          &resolved.external_id,
          auth.user_id,
        )
        .await;
      }
      let after_info = service.info(&doc_res, None).await.ok();
      let head_id = after_info
        .as_ref()
        .map(|i| i.pointer.head_id.to_string())
        .or_else(|| Some(commit.revision_id.to_string()));
      let sheets_out: Vec<Value> = after_info
        .as_ref()
        .map(|i| {
          visible_sheets(i)
            .into_iter()
            .map(|s| json!({ "id": s.id.to_string(), "name": s.name }))
            .collect()
        })
        .unwrap_or_default();
      let response = with_internal_document_identity(
        mcp_json_response(json!({
          "workspaceId": workspace_id.to_string(),
          "externalId": resolved.external_id,
          "status": "committed",
          "revisionId": commit.revision_id.to_string(),
          "headId": head_id,
          "changed": commit.changed,
          "replayed": commit.replayed,
          "blockedReason": null,
          "confirmExcelCount": 0,
          "confirmStructure": null,
          "sheets": sheets_out,
        })),
        resolved.internal_id,
      );
      finish_or_abort_mcp_write(guard, state, auth, Ok(response)).await
    }
    WorkbookOutcome::ConfirmStructure(impact) => {
      // Zero mutation committed: release the idempotency row cleanly so the caller
      // can submit the confirmation token without poisoning the key ledger.
      abort_pending_guard(guard, state).await;
      Ok(mcp_json_response(json!({
        "workspaceId": workspace_id.to_string(),
        "externalId": resolved.external_id,
        "status": "confirm_structure",
        "revisionId": null,
        "headId": base_revision.to_string(),
        "changed": false,
        "replayed": false,
        "blockedReason": null,
        "confirmExcelCount": 0,
        "confirmStructure": structure_impact_json(&impact),
        "sheets": [],
      })))
    }
    WorkbookOutcome::ConfirmExcel(count) => {
      abort_pending_guard(guard, state).await;
      Ok(mcp_json_response(json!({
        "workspaceId": workspace_id.to_string(),
        "externalId": resolved.external_id,
        "status": "confirm_excel",
        "revisionId": null,
        "headId": base_revision.to_string(),
        "changed": false,
        "replayed": false,
        "blockedReason": null,
        "confirmExcelCount": count,
        "confirmStructure": null,
        "sheets": [],
      })))
    }
    WorkbookOutcome::Blocked(reason) => {
      abort_pending_guard(guard, state).await;
      Ok(mcp_json_response(json!({
        "workspaceId": workspace_id.to_string(),
        "externalId": resolved.external_id,
        "status": "blocked",
        "revisionId": null,
        "headId": base_revision.to_string(),
        "changed": false,
        "replayed": false,
        "blockedReason": block_reason_str(reason),
        "confirmExcelCount": 0,
        "confirmStructure": null,
        "sheets": [],
      })))
    }
  }
}

// ─── 10. workbook_import ─────────────────────────────────────────────────────

#[tracing::instrument(skip_all)]
pub(super) async fn import(params: &Value, auth: &McpAuthContext, state: &McpToolState) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "write:docs")?;
  validate_allowed_keys(
    params,
    &[
      "workspace_id",
      "format",
      "idempotency_key",
      "title",
      "filename",
      "blob_key",
      "csv_text",
      "delimiter",
      "sheet_name",
      "parse_types",
      "folder_id",
      "target_external_id",
      "base_revision",
    ],
  )?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let format = required_string(params, "format")?;
  if !matches!(format.as_str(), "xlsx" | "csv") {
    return Err((-32602, "format must be 'xlsx' or 'csv'".to_string()));
  }
  let idempotency_key = parse_required_idempotency_key(params)?;
  let title = parse_optional_string(params, "title")?;
  let filename = parse_optional_string(params, "filename")?;
  let blob_key_raw = parse_optional_string(params, "blob_key")?;
  let csv_text = match params.get("csv_text") {
    None | Some(Value::Null) => None,
    Some(Value::String(s)) => Some(s.clone()),
    Some(_) => return Err((-32602, "csv_text must be a string".to_string())),
  };
  let delimiter = parse_delimiter_param(params, None)?;
  let sheet_name = parse_optional_string(params, "sheet_name")?;
  let parse_types = parse_optional_bool(params, "parse_types", true)?;
  let folder_id = parse_optional_string(params, "folder_id")?;
  let target_external_id = parse_optional_string(params, "target_external_id")?;
  let base_revision = parse_optional_uuid(params, "base_revision")?;

  if let Some(ref sn) = sheet_name {
    validate_sheet_name(sn).map_err(map_address_error)?;
  }
  if format == "xlsx" && (target_external_id.is_some() || csv_text.is_some()) {
    return Err((
      -32602,
      "xlsx import requires blob_key and creates a new workbook (target_external_id and csv_text are CSV-only)"
        .to_string(),
    ));
  }
  if format == "csv" && blob_key_raw.is_some() == csv_text.is_some() {
    return Err((
      -32602,
      "csv import requires exactly one of blob_key or csv_text".to_string(),
    ));
  }
  if target_external_id.is_some() && base_revision.is_none() {
    return Err((
      -32602,
      "base_revision is required when appending a CSV sheet to target_external_id".to_string(),
    ));
  }

  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  if blob_key_raw.is_some() {
    assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::BlobsRead).await?;
  }
  let target_doc = if let Some(ref target_ext) = target_external_id {
    Some(resolve_workbook_doc(state, auth.user_id, workspace_id, target_ext, DocAction::Update).await?)
  } else {
    assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::CreateDoc).await?;
    if folder_id.is_some() {
      assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::OrganizeUpdate).await?;
    }
    None
  };

  let mut semantic = params.clone();
  if let Some(obj) = semantic.as_object_mut() {
    obj.remove("idempotency_key");
  }
  let guard = match begin_mcp_idempotency_with_payload("workbook_import", params, Some(&semantic), auth, state).await? {
    Ok(guard) => guard,
    Err(replay) => return Ok(mark_replay_flag(replay)),
  };

  let result: Result<Value, HandlerError> = async {
    let service = workbook_service(state);
    let scope = myoxus_application::permission::WorkspaceResource {
      workspace_id,
      user_id: auth.user_id,
    };

    if format == "xlsx" {
      let blobs = state
        .blob_service
        .as_deref()
        .ok_or_else(|| (-32002, "Blob service is not configured on this MCP server".to_string()))?;
      let raw_key = blob_key_raw.ok_or_else(|| (-32602, "xlsx import requires blob_key".to_string()))?;
      let blob_key = BlobKey::parse(&raw_key).map_err(|_| (-32602, "Invalid blob_key".to_string()))?;
      let import_filename = match (filename, title) {
        (Some(f), _) => f,
        (None, Some(t)) => format!("{t}.xlsx"),
        (None, None) => return Err((-32602, "xlsx import requires filename or title".to_string())),
      };
      let op_id = deterministic_op_id(auth, "workbook_import", &idempotency_key, "xlsx");
      let imported = service
        .import(
          &scope,
          blobs,
          WorkbookImport {
            operation_id: op_id,
            filename: import_filename,
            folder_id: folder_id.clone(),
            source: ImportSource::Attachment(blob_key),
          },
        )
        .await
        .map_err(map_import_error)?;
      let (doc, replayed) = match imported {
        PageLifecycleResult::Committed(commit) => {
          publish_lifecycle(state, workspace_id, auth.user_id, &commit).await;
          (commit.document, false)
        }
        PageLifecycleResult::Replay(doc) => (doc, true),
      };
      let doc_res = myoxus_application::permission::DocResource {
        workspace_id,
        user_id: auth.user_id,
        doc_id: doc.id,
      };
      let info = service.info(&doc_res, None).await.map_err(map_workbook_auth_error)?;
      let first_visible = visible_sheets(&info).into_iter().next();
      return Ok(with_internal_document_identity(
        mcp_json_response(json!({
          "workspaceId": workspace_id.to_string(),
          "externalId": doc.external_id,
          "title": doc.title,
          "format": "xlsx",
          "headId": info.pointer.head_id.to_string(),
          "revisionId": info.pointer.revision_id.to_string(),
          "sheetId": first_visible.map(|s| s.id.to_string()),
          "sheetName": first_visible.map(|s| s.name.clone()),
          "rowCount": first_visible.map_or(0, |s| s.row_count),
          "columnCount": first_visible.map_or(0, |s| s.column_count),
          "replayed": replayed,
        })),
        doc.id,
      ));
    }

    // CSV import path (inline text or workspace blob).
    let csv_bytes: Vec<u8> = if let Some(text) = csv_text {
      if text.len() > MAX_CSV_BYTES {
        return Err((-32602, "MIX_WORKBOOK_INVALID_PACKAGE: CSV input exceeds size limit".to_string()));
      }
      text.into_bytes()
    } else {
      let blobs = state
        .blob_service
        .as_deref()
        .ok_or_else(|| (-32002, "Blob service is not configured on this MCP server".to_string()))?;
      let raw_key = blob_key_raw.ok_or_else(|| (-32602, "Missing blob_key".to_string()))?;
      let key = BlobKey::parse(&raw_key).map_err(|_| (-32602, "Invalid blob_key".to_string()))?;
      let blob = blobs
        .read_attachment_blob_bounded(workspace_id, &key, MAX_CSV_BYTES as u64)
        .await
        .map_err(|err| match err {
          AttachmentBlobError::NotFound => (-32004, "Blob not found".to_string()),
          AttachmentBlobError::DisallowedKey => (-32602, "Invalid blob key".to_string()),
          AttachmentBlobError::Empty => (-32602, "CSV blob is empty".to_string()),
          AttachmentBlobError::TooLarge => (-32602, "CSV blob exceeds maximum size limit".to_string()),
          AttachmentBlobError::Storage(e) => map_workbook_auth_error(e),
        })?;
      blob.data.to_vec()
    };

    let csv_options = CsvImportOptions {
      sheet_name: sheet_name.clone(),
      delimiter,
      parse_types,
    };

    if let Some((resolved, meta, doc_res)) = target_doc {
      // Append CSV as a new worksheet in an existing workbook via atomic execute_batch.
      let matrix = parse_csv_matrix(&csv_bytes, &csv_options).map_err(map_address_error)?;
      let total_cells = matrix.row_count.saturating_mul(matrix.column_count);
      if total_cells > 16_384 {
        return Err((
          -32602,
          "Appending a CSV sheet into an existing workbook supports up to 16,384 cells; import as a new workbook for larger CSVs".to_string(),
        ));
      }
      let info = service.info(&doc_res, None).await.map_err(map_workbook_auth_error)?;
      let after = info
        .sheets
        .last()
        .map(|s| s.id)
        .ok_or_else(|| (-32002, "Target workbook has no sheets".to_string()))?;
      let new_sheet_name = sheet_name.unwrap_or_else(|| {
        let mut candidate = "CSV Import".to_string();
        let mut n = 2usize;
        while info.sheets.iter().any(|s| s.name.eq_ignore_ascii_case(&candidate)) {
          candidate = format!("CSV Import {n}");
          n += 1;
        }
        candidate
      });
      validate_sheet_name(&new_sheet_name).map_err(map_address_error)?;
      let new_sheet_id = deterministic_op_id(auth, "workbook_import:sheet", &idempotency_key, &new_sheet_name);
      let mut mutations = vec![WorkbookMutation::AddSheetWithId {
        after,
        id: new_sheet_id,
        name: new_sheet_name.clone(),
      }];
      if matrix.row_count > 0 && matrix.column_count > 0 {
        let flat: Vec<CellInput> = matrix.rows.into_iter().flatten().collect();
        mutations.push(WorkbookMutation::Edit(WorkbookEdit {
          target: CellRange {
            sheet_id: new_sheet_id,
            row: 0,
            column: 0,
            rows: matrix.row_count,
            columns: matrix.column_count,
          },
          command: CellCommand::Paste {
            cells: flat,
            origin: None,
          },
        }));
      }
      let op_id = deterministic_op_id(auth, "workbook_import", &idempotency_key, "csv_append");
      let base_rev = base_revision.ok_or_else(|| (-32602, "Missing base_revision".to_string()))?;
      let outcome = service
        .execute_batch(&doc_res, op_id, base_rev, mutations, false)
        .await
        .map_err(map_workbook_auth_error)?;
      let commit = match outcome {
        WorkbookOutcome::Committed(commit) => commit,
        WorkbookOutcome::Blocked(reason) => {
          return Err((
            -32602,
            format!("MIX_WORKBOOK_IMPORT_BLOCKED: {}", block_reason_str(reason)),
          ));
        }
        _ => return Err((-32602, "MIX_WORKBOOK_IMPORT_REJECTED".to_string())),
      };
      if commit.changed && !commit.replayed {
        publish_signal(
          state,
          workspace_id,
          resolved.internal_id,
          &resolved.external_id,
          auth.user_id,
        )
        .await;
      }
      let after_info = service.info(&doc_res, None).await.map_err(map_workbook_auth_error)?;
      return Ok(with_internal_document_identity(
        mcp_json_response(json!({
          "workspaceId": workspace_id.to_string(),
          "externalId": resolved.external_id,
          "title": meta.title,
          "format": "csv",
          "headId": after_info.pointer.head_id.to_string(),
          "revisionId": commit.revision_id.to_string(),
          "sheetId": new_sheet_id.to_string(),
          "sheetName": new_sheet_name,
          "rowCount": matrix.row_count,
          "columnCount": matrix.column_count,
          "replayed": commit.replayed,
        })),
        resolved.internal_id,
      ));
    }

    // Create a brand-new workbook from CSV.
    let blobs = state
      .blob_service
      .as_deref()
      .ok_or_else(|| (-32002, "Blob service is not configured on this MCP server".to_string()))?;
    let matrix_meta = parse_csv_matrix(&csv_bytes, &csv_options).map_err(map_address_error)?;
    let xlsx_bytes = workbook_from_csv(&csv_bytes, csv_options)
      .await
      .map_err(|err| (-32602, format!("MIX_WORKBOOK_INVALID_PACKAGE: {err}")))?;
    let stem = title
      .or_else(|| filename.as_deref().and_then(|f| f.rsplit_once('.').map(|(s, _)| s.to_string())))
      .unwrap_or_else(|| matrix_meta.sheet_name.clone());
    let op_id = deterministic_op_id(auth, "workbook_import", &idempotency_key, "csv_new");
    let imported = service
      .import(
        &scope,
        blobs,
        WorkbookImport {
          operation_id: op_id,
          filename: format!("{stem}.xlsx"),
          folder_id: folder_id.clone(),
          source: ImportSource::Upload {
            data: Bytes::from(xlsx_bytes),
            mime: Some(XLSX_MIME.to_string()),
          },
        },
      )
      .await
      .map_err(map_import_error)?;
    let (doc, replayed) = match imported {
      PageLifecycleResult::Committed(commit) => {
        publish_lifecycle(state, workspace_id, auth.user_id, &commit).await;
        (commit.document, false)
      }
      PageLifecycleResult::Replay(doc) => (doc, true),
    };
    let doc_res = myoxus_application::permission::DocResource {
      workspace_id,
      user_id: auth.user_id,
      doc_id: doc.id,
    };
    let info = service.info(&doc_res, None).await.map_err(map_workbook_auth_error)?;
    let first_visible = visible_sheets(&info).into_iter().next();
    Ok(with_internal_document_identity(
      mcp_json_response(json!({
        "workspaceId": workspace_id.to_string(),
        "externalId": doc.external_id,
        "title": doc.title,
        "format": "csv",
        "headId": info.pointer.head_id.to_string(),
        "revisionId": info.pointer.revision_id.to_string(),
        "sheetId": first_visible.map(|s| s.id.to_string()),
        "sheetName": first_visible.map(|s| s.name.clone()),
        "rowCount": matrix_meta.row_count,
        "columnCount": matrix_meta.column_count,
        "replayed": replayed,
      })),
      doc.id,
    ))
  }
  .await;

  finish_or_abort_mcp_write(guard, state, auth, result).await
}

// ─── 11. workbook_export ─────────────────────────────────────────────────────

#[tracing::instrument(skip_all)]
pub(super) async fn export(params: &Value, auth: &McpAuthContext, state: &McpToolState) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "read:docs")?;
  validate_allowed_keys(
    params,
    &[
      "workspace_id",
      "external_id",
      "format",
      "selection",
      "history_id",
      "expected_head",
      "inline_base64",
      "sheet",
      "delimiter",
      "escape_formulas",
      "locale",
    ],
  )?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let external_id = required_string(params, "external_id")?;
  let format = required_string(params, "format")?;
  if !matches!(format.as_str(), "xlsx" | "csv") {
    return Err((-32602, "format must be 'xlsx' or 'csv'".to_string()));
  }
  let selection_name = parse_optional_string(params, "selection")?.unwrap_or_else(|| "current".to_string());
  let history_id = parse_optional_i64(params, "history_id")?;
  let selection = match (selection_name.as_str(), history_id) {
    ("current", None) => WorkbookSelection::Current,
    ("original", None) => WorkbookSelection::Original,
    ("history", Some(h)) if h > 0 => WorkbookSelection::History(h),
    _ => {
      return Err((
        -32602,
        "selection must be 'current', 'original', or 'history' (with positive history_id)".to_string(),
      ));
    }
  };
  let expected_head = parse_optional_uuid(params, "expected_head")?;
  let inline_base64 = parse_optional_bool(params, "inline_base64", false)?;
  let sheet_selector = parse_optional_string(params, "sheet")?;
  let delimiter = parse_delimiter_param(params, Some(b','))?.unwrap_or(b',');
  let escape_formulas = parse_optional_bool(params, "escape_formulas", false)?;
  let language = parse_language(params)?;

  let (resolved, _meta, doc_res) =
    resolve_workbook_doc(state, auth.user_id, workspace_id, &external_id, DocAction::Read).await?;
  let service = workbook_service(state);
  let revision = service
    .read(&doc_res, selection, expected_head)
    .await
    .map_err(map_workbook_auth_error)?;

  let safe_stem: String = revision
    .title
    .chars()
    .map(|c| {
      if c.is_control() || matches!(c, '/' | '\\' | '"' | ':' | '*' | '?' | '<' | '>' | '|') {
        '_'
      } else {
        c
      }
    })
    .collect();
  let safe_stem = if safe_stem.trim().is_empty() {
    "workbook".to_string()
  } else {
    safe_stem.trim().to_string()
  };

  if format == "xlsx" {
    let size_bytes = revision.package.len();
    if size_bytes > MAX_XLSX_BYTES {
      return Err((-32602, "Workbook package exceeds export limit".to_string()));
    }
    let data_base64 = if inline_base64 {
      let max_inline = MAX_INLINE_XLSX_BASE64_BYTES.min(state.document_export_max_bytes);
      if size_bytes > max_inline {
        return Err((
          -32602,
          format!(
            "Workbook is {size_bytes} bytes, exceeding inline_base64 limit ({max_inline} bytes); download via downloadPath using Bearer authentication"
          ),
        ));
      }
      Some(base64::engine::general_purpose::STANDARD.encode(&revision.package))
    } else {
      None
    };
    let download_path = format!(
      "/api/workspaces/{workspace_id}/docs/{}/export/xlsx",
      resolved.external_id
    );
    let download_url = format!("{}{download_path}", state.server_origin.trim_end_matches('/'));
    return Ok(mcp_json_response(json!({
      "workspaceId": workspace_id.to_string(),
      "externalId": resolved.external_id,
      "format": "xlsx",
      "filename": format!("{safe_stem}.xlsx"),
      "mimeType": XLSX_MIME,
      "headId": revision.head_id.to_string(),
      "revisionId": revision.revision_id.to_string(),
      "sizeBytes": size_bytes,
      "sha256": hex::encode(revision.sha256),
      "downloadPath": download_path,
      "downloadUrl": download_url,
      "authentication": "session_or_api_key",
      "apiKeyScope": "read:docs",
      "dataBase64": data_base64,
      "csv": null,
      "sheetId": null,
      "sheetName": null,
      "rowCount": null,
      "columnCount": null,
    })));
  }

  let exported = sheet_to_csv(
    &revision,
    sheet_selector.as_deref(),
    CsvExportOptions {
      delimiter,
      escape_formulas,
      language,
    },
  )
  .map_err(map_address_error)?;
  if exported.csv.len() > state.document_export_max_bytes {
    return Err((
      -32602,
      format!(
        "Exported CSV ({} bytes) exceeds document_export_max_bytes ({})",
        exported.csv.len(),
        state.document_export_max_bytes
      ),
    ));
  }
  Ok(mcp_json_response(json!({
    "workspaceId": workspace_id.to_string(),
    "externalId": resolved.external_id,
    "format": "csv",
    "filename": format!("{safe_stem}-{}.csv", exported.sheet_name),
    "mimeType": "text/csv; charset=utf-8",
    "headId": revision.head_id.to_string(),
    "revisionId": revision.revision_id.to_string(),
    "sizeBytes": exported.csv.len(),
    "sha256": exported.sha256,
    "downloadPath": null,
    "downloadUrl": null,
    "authentication": "session_or_api_key",
    "apiKeyScope": "read:docs",
    "dataBase64": null,
    "csv": exported.csv,
    "sheetId": exported.sheet_id.to_string(),
    "sheetName": exported.sheet_name,
    "rowCount": exported.row_count,
    "columnCount": exported.column_count,
  })))
}

// ─── 12. workbook_duplicate ──────────────────────────────────────────────────

#[tracing::instrument(skip_all)]
pub(super) async fn duplicate(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "write:docs")?;
  validate_allowed_keys(
    params,
    &[
      "workspace_id",
      "external_id",
      "title",
      "idempotency_key",
      "selection",
      "history_id",
      "expected_head",
      "folder_id",
    ],
  )?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let external_id = required_string(params, "external_id")?;
  let title = required_string(params, "title")?;
  if title.chars().count() > 255 || title.chars().any(char::is_control) {
    return Err((-32602, "title must be 1..=255 printable characters".to_string()));
  }
  let _idempotency_key = parse_required_idempotency_key(params)?;
  let selection_name = parse_optional_string(params, "selection")?.unwrap_or_else(|| "current".to_string());
  let history_id = parse_optional_i64(params, "history_id")?;
  let selection = match (selection_name.as_str(), history_id) {
    ("current", None) => WorkbookSelection::Current,
    ("original", None) => WorkbookSelection::Original,
    ("history", Some(h)) if h > 0 => WorkbookSelection::History(h),
    _ => {
      return Err((
        -32602,
        "selection must be 'current', 'original', or 'history' (with positive history_id)".to_string(),
      ));
    }
  };
  let expected_head_opt = parse_optional_uuid(params, "expected_head")?;
  let folder_id = parse_optional_string(params, "folder_id")?;

  let (resolved, _meta, source_res) =
    resolve_workbook_doc(state, auth.user_id, workspace_id, &external_id, DocAction::Duplicate).await?;
  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::CreateDoc).await?;
  if folder_id.is_some() {
    assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::OrganizeUpdate).await?;
  }

  let mut semantic = params.clone();
  if let Some(obj) = semantic.as_object_mut() {
    obj.remove("idempotency_key");
    obj.insert("external_id".to_string(), json!(resolved.internal_id));
  }
  let guard =
    match begin_mcp_idempotency_with_payload("workbook_duplicate", params, Some(&semantic), auth, state).await? {
      Ok(guard) => guard,
      Err(replay) => return Ok(replay),
    };

  let result: Result<Value, HandlerError> = async {
    let service = workbook_service(state);
    let expected_head = match expected_head_opt {
      Some(head) => head,
      None => {
        service
          .pointer(&source_res, None)
          .await
          .map_err(map_workbook_auth_error)?
          .ok_or_else(|| (-32004, "Workbook not found".to_string()))?
          .head_id
      }
    };
    let commit = service
      .duplicate(&source_res, selection, expected_head, &title, folder_id.clone())
      .await
      .map_err(map_workbook_auth_error)?;
    publish_lifecycle(state, workspace_id, auth.user_id, &commit).await;

    let new_doc = commit.document;
    let new_res = myoxus_application::permission::DocResource {
      workspace_id,
      user_id: auth.user_id,
      doc_id: new_doc.id,
    };
    let info = service.info(&new_res, None).await.map_err(map_workbook_auth_error)?;
    let sheets_out: Vec<Value> = visible_sheets(&info)
      .into_iter()
      .map(|s| json!({ "id": s.id.to_string(), "name": s.name }))
      .collect();
    Ok(with_internal_document_identity(
      mcp_json_response(json!({
        "workspaceId": workspace_id.to_string(),
        "sourceExternalId": resolved.external_id,
        "externalId": new_doc.external_id,
        "title": new_doc.title,
        "headId": info.pointer.head_id.to_string(),
        "revisionId": info.pointer.revision_id.to_string(),
        "sheets": sheets_out,
      })),
      new_doc.id,
    ))
  }
  .await;

  finish_or_abort_mcp_write(guard, state, auth, result).await
}

// ─── 13. workbook_calc_table_insert ──────────────────────────────────────────

#[tracing::instrument(skip_all)]
pub(super) async fn calc_table_insert(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "write:docs")?;
  validate_allowed_keys(
    params,
    &[
      "workspace_id",
      "page_external_id",
      "workbook_external_id",
      "idempotency_key",
      "sheet",
      "range",
      "named_range",
      "table_name",
      "after_block_id",
      "expected_sequence",
      "height",
      "include_public_values",
      "show_gridlines",
      "show_headers",
    ],
  )?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let page_external_id = required_string(params, "page_external_id")?;
  let workbook_external_id = required_string(params, "workbook_external_id")?;
  let _idempotency_key = parse_required_idempotency_key(params)?;
  let sheet_selector = parse_optional_string(params, "sheet")?;
  let range_a1 = parse_optional_string(params, "range")?;
  let named_range = parse_optional_string(params, "named_range")?;
  let table_name = parse_optional_string(params, "table_name")?;
  let after_block_id = parse_optional_string(params, "after_block_id")?;
  let expected_sequence = parse_optional_i64(params, "expected_sequence")?;
  let height = match params.get("height") {
    None | Some(Value::Null) => None,
    Some(v) => {
      let h = v
        .as_f64()
        .filter(|h| h.is_finite() && *h > 0.0 && *h <= 4096.0)
        .ok_or_else(|| (-32602, "height must be a finite number in (0, 4096]".to_string()))?;
      Some(h)
    }
  };
  let include_public_values = parse_optional_bool(params, "include_public_values", false)?;
  let show_gridlines = match params.get("show_gridlines") {
    None | Some(Value::Null) => None,
    Some(Value::Bool(b)) => Some(*b),
    Some(_) => return Err((-32602, "show_gridlines must be a boolean or null".to_string())),
  };
  let show_headers = match params.get("show_headers") {
    None | Some(Value::Null) => None,
    Some(Value::Bool(b)) => Some(*b),
    Some(_) => return Err((-32602, "show_headers must be a boolean or null".to_string())),
  };

  let selector_count =
    usize::from(range_a1.is_some()) + usize::from(named_range.is_some()) + usize::from(table_name.is_some());
  if selector_count != 1 {
    return Err((
      -32602,
      "Exactly one of 'range', 'named_range', or 'table_name' must be specified".to_string(),
    ));
  }

  // Two-document ACL check BEFORE idempotency admission/replay:
  // DocAction::Update on target Page AND DocAction::Read on source Workbook.
  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  let page_resolved = resolve_external_document_for_mcp(&state.doc_service, workspace_id, &page_external_id).await?;
  let page_meta = resolve_doc_in_workspace(&state.doc_service, workspace_id, page_resolved.internal_id).await?;
  if page_meta.editor_kind != DocEditorKind::Standard {
    return Err((
      -32602,
      "Target page_external_id must be a standard Virgultum Page, not a workbook".to_string(),
    ));
  }
  assert_doc_permission(
    state,
    auth.user_id,
    workspace_id,
    page_resolved.internal_id,
    DocAction::Update,
  )
  .await?;

  let (wb_resolved, _wb_meta, wb_res) = resolve_workbook_doc(
    state,
    auth.user_id,
    workspace_id,
    &workbook_external_id,
    DocAction::Read,
  )
  .await?;
  let page_res = myoxus_application::permission::DocResource {
    workspace_id,
    user_id: auth.user_id,
    doc_id: page_resolved.internal_id,
  };

  let mut semantic = params.clone();
  if let Some(obj) = semantic.as_object_mut() {
    obj.remove("idempotency_key");
    obj.insert("page_external_id".to_string(), json!(page_resolved.internal_id));
    obj.insert("workbook_external_id".to_string(), json!(wb_resolved.internal_id));
  }
  let guard =
    match begin_mcp_idempotency_with_payload("workbook_calc_table_insert", params, Some(&semantic), auth, state).await?
    {
      Ok(guard) => guard,
      Err(replay) => return Ok(replay),
    };

  let result: Result<Value, HandlerError> = async {
    let service = workbook_service(state);
    let wb_info = service.info(&wb_res, None).await.map_err(map_workbook_auth_error)?;
    let visible = visible_sheets(&wb_info);
    let visible_names: HashMap<Uuid, String> = visible.iter().map(|s| (s.id, s.name.clone())).collect();

    let (selection, sheet_name) = if let Some(a1) = range_a1 {
      let (sheet, area) =
        resolve_range_target(&wb_info.sheets, sheet_selector.as_deref(), Some(&a1), None).map_err(map_address_error)?;
      (
        CalcRange {
          area,
          kind: AnchorKind::Rectangle,
        },
        sheet.name.clone(),
      )
    } else {
      let choices = service
        .calc_ranges(&wb_res, wb_info.pointer.revision_id)
        .await
        .map_err(map_workbook_auth_error)?;
      let matched = if let Some(wanted_name) = named_range {
        choices.into_iter().find(|c| {
          matches!(&c.kind, AnchorKind::Name { name, .. } if name.eq_ignore_ascii_case(&wanted_name))
            && visible_names.contains_key(&c.area.sheet_id)
        })
      } else if let Some(wanted_table) = table_name {
        choices.into_iter().find(|c| {
          matches!(&c.kind, AnchorKind::Table { name, .. } if name.eq_ignore_ascii_case(&wanted_table))
            && visible_names.contains_key(&c.area.sheet_id)
        })
      } else {
        None
      };
      let range = matched.ok_or_else(|| {
        (
          -32004,
          "MIX_WORKBOOK_RANGE_NOT_FOUND: matching named range or Excel table not found".to_string(),
        )
      })?;
      let sname = visible_names
        .get(&range.area.sheet_id)
        .cloned()
        .ok_or_else(|| (-32004, "MIX_WORKBOOK_SHEET_NOT_FOUND".to_string()))?;
      (range, sname)
    };

    let area = selection.area;
    let anchor_id = service
      .bind_calc_range(
        &page_res,
        wb_resolved.internal_id,
        wb_info.pointer.revision_id,
        selection,
      )
      .await
      .map_err(map_workbook_auth_error)?;

    let fragment = DocumentFragment {
      schema_version: yjs::DOCUMENT_FRAGMENT_SCHEMA.to_string(),
      blocks: vec![DocumentFragmentBlock::CalcTable {
        workbook_id: wb_resolved.external_id.clone(),
        anchor_id: anchor_id.to_string(),
        height,
        include_public_values: Some(include_public_values),
        show_gridlines,
        show_headers,
      }],
    };
    let mutation = match after_block_id {
      Some(block_id) => DocumentMutation::InsertAfterBlock { block_id, fragment },
      None => DocumentMutation::AppendBlocks { fragment },
    };

    let committed = state
      .doc_service
      .mutate_content(
        workspace_id,
        page_resolved.internal_id,
        Some(auth.user_id),
        mutation,
        false,
        expected_sequence,
      )
      .await
      .map_err(|err| (-32602, format!("Failed to insert Calc Table block: {err}")))?;

    let block_id = committed
      .inserted_block_ids
      .first()
      .cloned()
      .ok_or_else(|| (-32002, "Calc Table insertion produced no block ID".to_string()))?;
    let range_a1_str =
      format_sheet_range(&sheet_name, area.row, area.column, area.rows, area.columns).map_err(map_address_error)?;

    Ok(with_internal_document_identity(
      mcp_json_response(json!({
        "workspaceId": workspace_id.to_string(),
        "pageExternalId": page_resolved.external_id,
        "workbookExternalId": wb_resolved.external_id,
        "blockId": block_id,
        "anchorId": anchor_id.to_string(),
        "sheetId": area.sheet_id.to_string(),
        "sheetName": sheet_name,
        "rangeA1": range_a1_str,
        "workbookRevisionId": wb_info.pointer.revision_id.to_string(),
        "pageSequence": committed.sequence,
      })),
      page_resolved.internal_id,
    ))
  }
  .await;

  finish_or_abort_mcp_write(guard, state, auth, result).await
}

// ─── 14. workbook_calc_table_read ────────────────────────────────────────────

#[tracing::instrument(skip_all)]
pub(super) async fn calc_table_read(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "read:docs")?;
  validate_allowed_keys(
    params,
    &[
      "workspace_id",
      "page_external_id",
      "block_id",
      "workbook_external_id",
      "anchor_id",
      "format",
      "include_formulas",
      "history_id",
      "locale",
    ],
  )?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let page_external_id = required_string(params, "page_external_id")?;
  let block_id = required_string(params, "block_id")?;
  let explicit_wb_ext = parse_optional_string(params, "workbook_external_id")?;
  let explicit_anchor_id = parse_optional_uuid(params, "anchor_id")?;
  let format = parse_optional_string(params, "format")?.unwrap_or_else(|| "grid".to_string());
  if !matches!(format.as_str(), "grid" | "cells" | "markdown") {
    return Err((-32602, "format must be one of: grid, cells, markdown".to_string()));
  }
  let include_formulas = parse_optional_bool(params, "include_formulas", true)?;
  let history_id = parse_optional_i64(params, "history_id")?;
  if history_id.is_some_and(|id| id <= 0) {
    return Err((-32602, "history_id must be a positive integer".to_string()));
  }
  let language = parse_language(params)?;

  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  let page_resolved = resolve_external_document_for_mcp(&state.doc_service, workspace_id, &page_external_id).await?;
  resolve_doc_in_workspace(&state.doc_service, workspace_id, page_resolved.internal_id).await?;
  assert_doc_permission(
    state,
    auth.user_id,
    workspace_id,
    page_resolved.internal_id,
    DocAction::Read,
  )
  .await?;

  let (wb_external_id, anchor_id) = match (explicit_wb_ext, explicit_anchor_id) {
    (Some(wb), Some(aid)) => (wb, aid),
    (opt_wb, opt_aid) => {
      let snapshot = state
        .doc_service
        .load
        .load_full_doc(workspace_id, page_resolved.internal_id)
        .await
        .map_err(map_workbook_auth_error)?;
      let discovered = yjs::document_embed::calc_tables_in_snapshot(&snapshot)
        .into_iter()
        .find(|(bid, _, _)| bid == &block_id)
        .ok_or_else(|| {
          (
            -32004,
            "MIX_CALC_TABLE_UNAVAILABLE: calc table block not found on page".to_string(),
          )
        })?;
      let wb = opt_wb.unwrap_or(discovered.1);
      let aid = opt_aid.unwrap_or(discovered.2);
      (wb, aid)
    }
  };

  let page_res = myoxus_application::permission::DocResource {
    workspace_id,
    user_id: auth.user_id,
    doc_id: page_resolved.internal_id,
  };
  let link = CalcLink {
    block_id: block_id.clone(),
    workbook_id: wb_external_id.clone(),
    anchor_id,
  };

  // Both `calc_table` and `historical_calc_table` enforce DocAction::Read on BOTH
  // the owning Page AND the source Workbook atomically.
  let service = workbook_service(state);
  let table = match history_id {
    Some(hid) => service
      .historical_calc_table(&page_res, hid, link)
      .await
      .map_err(map_workbook_auth_error)?,
    None => service
      .calc_table(&page_res, link)
      .await
      .map_err(map_workbook_auth_error)?,
  };
  let (binding, info) = table.info().await.map_err(map_workbook_auth_error)?;
  let area = binding.selection.area;
  let sheet = info.sheets.first().ok_or_else(|| {
    (
      -32004,
      "MIX_CALC_TABLE_UNAVAILABLE: bound sheet unavailable".to_string(),
    )
  })?;

  // Cap read window to 4,096 cells while reporting `truncated` truthfully.
  let capped_cols = area.columns.min(TILE_MAX_COLS);
  let capped_rows = area.rows.min(MAX_READ_CELLS / capped_cols.max(1));
  let truncated = area.rows > capped_rows || area.columns > capped_cols;
  let read_area = CellRange {
    sheet_id: area.sheet_id,
    row: area.row,
    column: area.column,
    rows: capped_rows,
    columns: capped_cols,
  };

  let rev = ViewRevision {
    language,
    history_id,
    revision_id: binding.revision_id,
  };

  let mut all_cells = Vec::new();
  let mut r = read_area.row;
  let end_row = read_area.row + read_area.rows;
  let end_col = read_area.column + read_area.columns;
  while r < end_row {
    let chunk_rows = (end_row - r).min(TILE_MAX_ROWS);
    let mut c = read_area.column;
    while c < end_col {
      let chunk_cols = (end_col - c).min(TILE_MAX_COLS);
      let tile = table
        .tile(
          rev,
          CellRange {
            sheet_id: read_area.sheet_id,
            row: r,
            column: c,
            rows: chunk_rows,
            columns: chunk_cols,
          },
        )
        .await
        .map_err(map_workbook_auth_error)?;
      all_cells.extend(tile.cells);
      c += chunk_cols;
    }
    r += chunk_rows;
  }

  let mut formula_map: HashMap<(u32, u32), Option<String>> = HashMap::new();
  if include_formulas {
    for cell in &all_cells {
      if cell.has_formula {
        let detail = table
          .formula(
            rev,
            CellRange {
              sheet_id: read_area.sheet_id,
              row: cell.row,
              column: cell.column,
              rows: 1,
              columns: 1,
            },
          )
          .await
          .map_err(map_workbook_auth_error)?;
        let visible_formula = (!detail.hidden).then_some(detail.formula).flatten();
        formula_map.insert((cell.row, cell.column), visible_formula);
      }
    }
  }

  let (grid, cells, formula_cells, markdown) = format_range_projection(read_area, &format, &all_cells, &formula_map);
  let range_a1 =
    format_sheet_range(&sheet.name, area.row, area.column, area.rows, area.columns).map_err(map_address_error)?;

  Ok(mcp_json_response(json!({
    "workspaceId": workspace_id.to_string(),
    "pageExternalId": page_resolved.external_id,
    "workbookExternalId": wb_external_id,
    "blockId": block_id,
    "anchorId": anchor_id.to_string(),
    "revisionId": binding.revision_id.to_string(),
    "historyId": history_id,
    "sheetId": sheet.id.to_string(),
    "sheetName": sheet.name,
    "rangeA1": range_a1,
    "row": read_area.row,
    "column": read_area.column,
    "rows": read_area.rows,
    "columns": read_area.columns,
    "format": format,
    "truncated": truncated,
    "grid": grid,
    "cells": cells,
    "formulaCells": formula_cells,
    "markdown": markdown,
  })))
}
