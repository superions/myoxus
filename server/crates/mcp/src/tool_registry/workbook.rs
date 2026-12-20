// SPDX-License-Identifier: AGPL-3.0-or-later

//! MCP Workbook/Spreadsheet & Calc Table tool definitions and strict output schemas
//! (`MCP-FC-10` through `MCP-FC-13`).

use serde_json::{Value, json};

fn column_selector_schema(description: &str) -> Value {
  json!({
    "description": description,
    "oneOf": [
      { "type": "integer", "minimum": 0, "maximum": 16383 },
      { "type": "string", "minLength": 1, "maxLength": 3 }
    ]
  })
}

fn cell_input_schema() -> Value {
  json!({
    "description": "Scalar cell value (null clears, number, boolean, string — strings starting with '=' are formulas) or explicit typed object {type: clear|text|number|boolean|date|formula, value?}.",
    "oneOf": [
      { "type": "null" },
      { "type": "number" },
      { "type": "boolean" },
      { "type": "string" },
      {
        "type": "object",
        "additionalProperties": false,
        "required": ["type"],
        "properties": {
          "type": { "enum": ["clear", "text", "number", "boolean", "date", "formula"] },
          "value": { "type": ["string", "number", "boolean", "null"] }
        }
      }
    ]
  })
}

fn edit_command_schema() -> Value {
  json!({
    "type": "object",
    "required": ["action"],
    "properties": {
      "action": {
        "enum": [
          "set_cell",
          "set_range",
          "clear_range",
          "fill_range",
          "find_replace",
          "add_sheet",
          "rename_sheet",
          "move_sheet",
          "delete_sheet",
          "insert_rows",
          "delete_rows",
          "insert_columns",
          "delete_columns",
          "format_range",
          "paint_format",
          "merge_cells",
          "resize_rows",
          "resize_columns",
          "freeze_panes",
          "sort_range",
          "auto_filter",
          "conditional_format",
          "recalculate",
          "undo",
          "redo"
        ]
      },
      "sheet": { "type": ["string", "null"], "minLength": 1, "description": "Visible sheet UUID or exact name." },
      "cell": { "type": ["string", "null"], "minLength": 2, "description": "A1 cell address, optionally sheet-qualified." },
      "start_cell": { "type": ["string", "null"], "minLength": 2, "description": "Top-left A1 anchor for set_range." },
      "range": { "type": ["string", "null"], "minLength": 2, "description": "A1 range, optionally sheet-qualified." },
      "source_range": { "type": ["string", "null"], "minLength": 2 },
      "target_range": { "type": ["string", "null"], "minLength": 2 },
      "source_sheet": { "type": ["string", "null"], "minLength": 1 },
      "target_sheet": { "type": ["string", "null"], "minLength": 1 },
      "row": { "type": ["integer", "null"], "minimum": 0, "maximum": 1048575 },
      "column": {
        "oneOf": [
          { "type": "null" },
          { "type": "integer", "minimum": 0, "maximum": 16383 },
          { "type": "string", "minLength": 1, "maxLength": 3 }
        ]
      },
      "rows": {
        "oneOf": [
          { "type": "null" },
          { "type": "integer", "minimum": 0, "maximum": 1048576 },
          { "type": "array", "minItems": 1, "maxItems": 64, "items": { "type": "integer", "minimum": 0, "maximum": 1048575 } }
        ]
      },
      "columns": {
        "oneOf": [
          { "type": "null" },
          { "type": "integer", "minimum": 0, "maximum": 16384 },
          { "type": "array", "minItems": 1, "maxItems": 64, "items": column_selector_schema("0-based column index or letters") }
        ]
      },
      "value": cell_input_schema(),
      "values": {
        "oneOf": [
          {
            "type": "array",
            "minItems": 1,
            "items": { "type": "array", "items": cell_input_schema() }
          },
          {
            "type": "array",
            "maxItems": 2000,
            "items": { "type": "string" }
          }
        ]
      },
      "find": { "type": ["string", "null"], "minLength": 1, "maxLength": 256 },
      "replace": { "type": ["string", "null"], "maxLength": 1024 },
      "match_case": { "type": ["boolean", "null"] },
      "whole_cell": { "type": ["boolean", "null"] },
      "replace_all": { "type": ["boolean", "null"] },
      "name": { "type": ["string", "null"], "minLength": 1, "maxLength": 31 },
      "after_sheet": { "type": ["string", "null"], "minLength": 1 },
      "to_sheet": { "type": ["string", "null"], "minLength": 1 },
      "at": {
        "oneOf": [
          { "type": "null" },
          { "type": "integer", "minimum": 0, "maximum": 1048575 },
          { "type": "string", "minLength": 1, "maxLength": 3 }
        ]
      },
      "count": { "type": ["integer", "null"], "minimum": 1, "maximum": 1000 },
      "confirmation": { "type": ["string", "null"], "minLength": 1 },
      "bold": { "type": ["boolean", "null"] },
      "italic": { "type": ["boolean", "null"] },
      "underline": { "type": ["boolean", "null"] },
      "strike": { "type": ["boolean", "null"] },
      "wrap": { "type": ["boolean", "null"] },
      "horizontal": { "type": ["string", "null"], "enum": ["general", "left", "center", "right", "fill", "justify", "center_across", "distributed", null] },
      "vertical": { "type": ["string", "null"], "enum": ["top", "center", "bottom", "justify", "distributed", null] },
      "number_format": { "type": ["string", "null"], "enum": ["general", "number", "comma", "date", "percentage", "euro", "dollar", "currency", "pound", null] },
      "decimals": { "type": ["string", "null"], "enum": ["increase", "decrease", null] },
      "font_family": { "type": ["string", "null"], "maxLength": 64 },
      "font_size": { "type": ["integer", "null"], "minimum": 6, "maximum": 72 },
      "foreground": { "type": ["string", "null"] },
      "background": { "type": ["string", "null"] },
      "border": { "type": ["string", "null"], "enum": ["none", "all", "outside", "top", "bottom", "bottom_double", "top_and_bottom_double", "left", "right", null] },
      "mode": { "type": ["string", "null"] },
      "pixels": { "type": ["integer", "null"], "minimum": 1, "maximum": 1785 },
      "keys": {
        "type": ["array", "null"],
        "minItems": 1,
        "maxItems": 8,
        "items": {
          "type": "object",
          "additionalProperties": false,
          "required": ["column"],
          "properties": {
            "column": column_selector_schema("Sort key column (0-based integer or letters)"),
            "descending": { "type": ["boolean", "null"], "default": false }
          }
        }
      },
      "has_header": { "type": ["boolean", "null"] },
      "auto_expand": { "type": ["boolean", "null"] },
      "include_blanks": { "type": ["boolean", "null"] },
      "op": { "type": ["string", "null"], "enum": ["greater", "less", "equal", "not_equal", "between", "contains_text", "duplicate", null] },
      "value_a": { "type": ["string", "null"] },
      "value_b": { "type": ["string", "null"] },
      "preset": { "type": ["string", "null"] },
      "color": { "type": ["string", "null"] }
    }
  })
}

pub(super) fn tools() -> Vec<Value> {
  vec![
    // 1. workbook_list
    json!({
      "name": "workbook_list",
      "description": "Lists readable workbooks (spreadsheets) in a workspace using cursor pagination and live ACL filtering. Returns external IDs, titles, current head/revision IDs, visible sheet counts, and updated timestamps.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 50 },
          "cursor": { "type": ["string", "null"] }
        }
      }
    }),
    // 2. workbook_create
    json!({
      "name": "workbook_create",
      "description": "Creates a new native XLSX workbook in a workspace. Optionally seeds 1..=16 named sheets with initial 2D cell matrices (including Excel formulas), bold header rows, frozen panes, column widths, and AutoFilter atomically in one verified revision. Requires idempotency_key.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "title", "idempotency_key"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "title": { "type": "string", "minLength": 1, "maxLength": 255 },
          "idempotency_key": { "type": "string", "minLength": 1, "maxLength": 160 },
          "folder_id": { "type": ["string", "null"], "minLength": 1, "maxLength": 256 },
          "locale": { "type": ["string", "null"], "enum": ["en", "de", "fr", "es", null] },
          "sheets": {
            "type": ["array", "null"],
            "minItems": 1,
            "maxItems": 16,
            "items": {
              "type": "object",
              "additionalProperties": false,
              "required": ["name"],
              "properties": {
                "name": { "type": "string", "minLength": 1, "maxLength": 31 },
                "rows": {
                  "type": ["array", "null"],
                  "items": { "type": "array", "items": cell_input_schema() }
                },
                "bold_header_row": { "type": ["boolean", "null"], "default": false },
                "freeze_rows": { "type": ["integer", "null"], "minimum": 0, "maximum": 1000 },
                "freeze_columns": { "type": ["integer", "null"], "minimum": 0, "maximum": 256 },
                "column_widths": {
                  "type": ["array", "null"],
                  "maxItems": 32,
                  "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["column", "pixels"],
                    "properties": {
                      "column": column_selector_schema("0-based column index or letters"),
                      "pixels": { "type": "integer", "minimum": 1, "maximum": 1785 }
                    }
                  }
                },
                "auto_filter": { "type": ["string", "null"], "minLength": 2 }
              }
            }
          }
        }
      }
    }),
    // 3. workbook_get
    json!({
      "name": "workbook_get",
      "description": "Reads authoritative workbook metadata: current head/revision IDs, visible worksheets (dimensions, freeze panes, protection, AutoFilter, conditional formats, findings), calculation state, permitted actions, and discoverable Named Ranges and Excel Tables. Never discloses hidden or very-hidden sheets.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "external_id"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "external_id": { "type": "string", "minLength": 1 },
          "history_id": { "type": ["integer", "null"], "minimum": 1 }
        }
      }
    }),
    // 4. workbook_read_range
    json!({
      "name": "workbook_read_range",
      "description": "Reads a bounded cell range (up to 4,096 cells) from a visible worksheet using A1 notation (e.g. 'B2:F20' or \"'Q1 Plan'!A1:D10\") or 0-based coordinates. Supports grid, cells, and markdown formats with formula strings, pagination hints, merged ranges, optional styles, and historical snapshots.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "external_id"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "external_id": { "type": "string", "minLength": 1 },
          "sheet": { "type": ["string", "null"], "minLength": 1, "description": "Visible sheet UUID or exact name." },
          "range": { "type": ["string", "null"], "minLength": 2, "description": "A1 range, optionally sheet-qualified." },
          "row": { "type": ["integer", "null"], "minimum": 0, "maximum": 1048575 },
          "column": { "type": ["integer", "null"], "minimum": 0, "maximum": 16383 },
          "rows": { "type": ["integer", "null"], "minimum": 1, "maximum": 4096 },
          "columns": { "type": ["integer", "null"], "minimum": 1, "maximum": 4096 },
          "format": { "type": ["string", "null"], "enum": ["grid", "cells", "markdown", null], "default": "grid" },
          "include_formulas": { "type": ["boolean", "null"], "default": true },
          "include_styles": { "type": ["boolean", "null"], "default": false },
          "history_id": { "type": ["integer", "null"], "minimum": 1 },
          "locale": { "type": ["string", "null"], "enum": ["en", "de", "fr", "es", null] }
        }
      }
    }),
    // 5. workbook_formula_get
    json!({
      "name": "workbook_formula_get",
      "description": "Inspects one cell's formula text (respecting protected/hidden formula guards), display value, typed value, result origin, dynamic-array spill anchor, and parsed precedent references.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "external_id"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "external_id": { "type": "string", "minLength": 1 },
          "sheet": { "type": ["string", "null"], "minLength": 1 },
          "cell": { "type": ["string", "null"], "minLength": 2, "description": "A1 cell address, optionally sheet-qualified." },
          "row": { "type": ["integer", "null"], "minimum": 0, "maximum": 1048575 },
          "column": { "type": ["integer", "null"], "minimum": 0, "maximum": 16383 },
          "history_id": { "type": ["integer", "null"], "minimum": 1 },
          "locale": { "type": ["string", "null"], "enum": ["en", "de", "fr", "es", null] }
        }
      }
    }),
    // 6. workbook_find
    json!({
      "name": "workbook_find",
      "description": "Searches formatted display values or formula strings across one visible sheet or the entire workbook (capped at 500 matches). Never searches hidden or very-hidden sheets.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "external_id", "query"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "external_id": { "type": "string", "minLength": 1 },
          "query": { "type": "string", "minLength": 1, "maxLength": 256 },
          "sheet": { "type": ["string", "null"], "minLength": 1 },
          "match_case": { "type": ["boolean", "null"], "default": false },
          "whole_cell": { "type": ["boolean", "null"], "default": false },
          "search_formulas": { "type": ["boolean", "null"], "default": false },
          "limit": { "type": ["integer", "null"], "minimum": 1, "maximum": 500, "default": 500 },
          "history_id": { "type": ["integer", "null"], "minimum": 1 },
          "locale": { "type": ["string", "null"], "enum": ["en", "de", "fr", "es", null] }
        }
      }
    }),
    // 7. workbook_filter_choices
    json!({
      "name": "workbook_filter_choices",
      "description": "Lists distinct AutoFilter values, row counts, blank availability, and checked state for a column on a visible worksheet.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "external_id", "column"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "external_id": { "type": "string", "minLength": 1 },
          "sheet": { "type": ["string", "null"], "minLength": 1 },
          "column": column_selector_schema("0-based column index or Excel column letters (e.g. 'A')."),
          "history_id": { "type": ["integer", "null"], "minimum": 1 }
        }
      }
    }),
    // 8. workbook_functions_list
    json!({
      "name": "workbook_functions_list",
      "description": "Lists supported GridCraft spreadsheet functions (490+ Excel-compatible functions) with canonical names, localized names, argument separators, categories, signatures, and descriptions.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "properties": {
          "locale": { "type": ["string", "null"], "enum": ["en", "de", "fr", "es", null], "default": "en" },
          "category": { "type": ["string", "null"], "maxLength": 64 },
          "query": { "type": ["string", "null"], "maxLength": 128 },
          "limit": { "type": ["integer", "null"], "minimum": 1, "maximum": 600, "default": 100 },
          "offset": { "type": ["integer", "null"], "minimum": 0, "default": 0 }
        }
      }
    }),
    // 9. workbook_edit
    json!({
      "name": "workbook_edit",
      "description": "Applies one command or an atomic batch of 1..=64 ordered workbook commands (cells, ranges, formulas, sheet management, row/column insert/delete, multi-property formatting, paint format, merge, resize, freeze, sort, AutoFilter, conditional formatting, find/replace, recalculate, or single undo/redo) inside one verified revision with optimistic concurrency (base_revision), 2-step confirmation for destructive structural edits or Excel-only formulas, and live WebSocket broadcast. Requires idempotency_key.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "external_id", "base_revision", "idempotency_key"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "external_id": { "type": "string", "minLength": 1 },
          "base_revision": { "type": "string", "format": "uuid", "description": "Expected current workbook headId." },
          "idempotency_key": { "type": "string", "minLength": 1, "maxLength": 160 },
          "locale": { "type": ["string", "null"], "enum": ["en", "de", "fr", "es", null] },
          "accept_excel_calculation": { "type": ["boolean", "null"], "default": false },
          "calc_table": {
            "type": ["object", "null"],
            "additionalProperties": false,
            "required": ["page_external_id", "block_id"],
            "properties": {
              "page_external_id": { "type": "string", "minLength": 1 },
              "block_id": { "type": "string", "minLength": 1 },
              "anchor_id": { "type": ["string", "null"], "format": "uuid" }
            }
          },
          "command": edit_command_schema(),
          "commands": {
            "type": "array",
            "minItems": 1,
            "maxItems": 64,
            "items": edit_command_schema()
          }
        }
      }
    }),
    // 10. workbook_import
    json!({
      "name": "workbook_import",
      "description": "Imports an existing .xlsx blob as a new workbook, or imports bounded UTF-8 CSV/TSV (inline csv_text or workspace blob_key; leading '=' stays literal text) as a new workbook or an appended sheet in an existing workbook (target_external_id + base_revision). Requires idempotency_key.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "format", "idempotency_key"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "format": { "enum": ["xlsx", "csv"] },
          "idempotency_key": { "type": "string", "minLength": 1, "maxLength": 160 },
          "title": { "type": ["string", "null"], "minLength": 1, "maxLength": 255 },
          "filename": { "type": ["string", "null"], "minLength": 1, "maxLength": 255 },
          "blob_key": { "type": ["string", "null"], "minLength": 1 },
          "csv_text": { "type": ["string", "null"] },
          "delimiter": { "type": ["string", "null"], "enum": [",", ";", "\t", "tab", "|", null] },
          "sheet_name": { "type": ["string", "null"], "minLength": 1, "maxLength": 31 },
          "parse_types": { "type": ["boolean", "null"], "default": true },
          "folder_id": { "type": ["string", "null"], "minLength": 1, "maxLength": 256 },
          "target_external_id": { "type": ["string", "null"], "minLength": 1 },
          "base_revision": { "type": ["string", "null"], "format": "uuid" }
        }
      }
    }),
    // 11. workbook_export
    json!({
      "name": "workbook_export",
      "description": "Exports a workbook as XLSX (returning metadata, SHA-256, Bearer-authenticated downloadPath/downloadUrl using read:docs, and optional inline dataBase64 when <= 2 MiB) or exports one visible worksheet as UTF-8 CSV with optional spreadsheet formula neutralization (escape_formulas).",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "external_id", "format"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "external_id": { "type": "string", "minLength": 1 },
          "format": { "enum": ["xlsx", "csv"] },
          "selection": { "type": ["string", "null"], "enum": ["current", "original", "history", null], "default": "current" },
          "history_id": { "type": ["integer", "null"], "minimum": 1 },
          "expected_head": { "type": ["string", "null"], "format": "uuid" },
          "inline_base64": { "type": ["boolean", "null"], "default": false },
          "sheet": { "type": ["string", "null"], "minLength": 1 },
          "delimiter": { "type": ["string", "null"], "enum": [",", ";", "\t", "tab", "|", null], "default": "," },
          "escape_formulas": { "type": ["boolean", "null"], "default": false },
          "locale": { "type": ["string", "null"], "enum": ["en", "de", "fr", "es", null] }
        }
      }
    }),
    // 12. workbook_duplicate
    json!({
      "name": "workbook_duplicate",
      "description": "Duplicates a workbook (current, original, or historical revision) within the same workspace with independent sheet UUIDs and publishes the new workbook live. Requires DocAction::Duplicate, WorkspaceAction::CreateDoc, and idempotency_key.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "external_id", "title", "idempotency_key"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "external_id": { "type": "string", "minLength": 1 },
          "title": { "type": "string", "minLength": 1, "maxLength": 255 },
          "idempotency_key": { "type": "string", "minLength": 1, "maxLength": 160 },
          "selection": { "type": ["string", "null"], "enum": ["current", "original", "history", null], "default": "current" },
          "history_id": { "type": ["integer", "null"], "minimum": 1 },
          "expected_head": { "type": ["string", "null"], "format": "uuid" },
          "folder_id": { "type": ["string", "null"], "minLength": 1, "maxLength": 256 }
        }
      }
    }),
    // 13. workbook_calc_table_insert
    json!({
      "name": "workbook_calc_table_insert",
      "description": "Binds a live workbook range (A1 range, Named Range, or Excel Table) via RangeAnchor and inserts a canonical myoxus:calc-table block into a Virgultum Page. Requires DocAction::Read on the source workbook, DocAction::Update on the target Page, and idempotency_key.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "page_external_id", "workbook_external_id", "idempotency_key"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "page_external_id": { "type": "string", "minLength": 1 },
          "workbook_external_id": { "type": "string", "minLength": 1 },
          "idempotency_key": { "type": "string", "minLength": 1, "maxLength": 160 },
          "sheet": { "type": ["string", "null"], "minLength": 1 },
          "range": { "type": ["string", "null"], "minLength": 2 },
          "named_range": { "type": ["string", "null"], "minLength": 1 },
          "table_name": { "type": ["string", "null"], "minLength": 1 },
          "after_block_id": { "type": ["string", "null"], "minLength": 1 },
          "expected_sequence": { "type": ["integer", "null"], "minimum": 0 },
          "height": { "type": ["number", "null"], "minimum": 1, "maximum": 4096 },
          "include_public_values": { "type": ["boolean", "null"], "default": false },
          "show_gridlines": { "type": ["boolean", "null"] },
          "show_headers": { "type": ["boolean", "null"] }
        }
      }
    }),
    // 14. workbook_calc_table_read
    json!({
      "name": "workbook_calc_table_read",
      "description": "Reads a live or historical embedded Calc Table on a Virgultum Page. Atomically enforces DocAction::Read on BOTH the owning Page and the source workbook and reflects live source workbook updates.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "page_external_id", "block_id"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "page_external_id": { "type": "string", "minLength": 1 },
          "block_id": { "type": "string", "minLength": 1 },
          "workbook_external_id": { "type": ["string", "null"], "minLength": 1 },
          "anchor_id": { "type": ["string", "null"], "format": "uuid" },
          "format": { "type": ["string", "null"], "enum": ["grid", "cells", "markdown", null], "default": "grid" },
          "include_formulas": { "type": ["boolean", "null"], "default": true },
          "history_id": { "type": ["integer", "null"], "minimum": 1 },
          "locale": { "type": ["string", "null"], "enum": ["en", "de", "fr", "es", null] }
        }
      }
    }),
  ]
}

fn scalar_cell_value_output_schema() -> Value {
  json!({ "type": ["null", "number", "string", "boolean"] })
}

fn formula_cell_output_schema() -> Value {
  json!({
    "type": "object",
    "additionalProperties": false,
    "required": ["address", "row", "column", "formula", "resultOrigin"],
    "properties": {
      "address": { "type": "string" },
      "row": { "type": "integer", "minimum": 0 },
      "column": { "type": "integer", "minimum": 0 },
      "formula": { "type": ["string", "null"] },
      "resultOrigin": { "enum": ["current", "pending", "requires_excel", "literal", "imported", "missing"] }
    }
  })
}

fn cell_detail_output_schema() -> Value {
  json!({
    "type": "object",
    "additionalProperties": false,
    "required": ["address", "row", "column", "value", "display", "hasFormula", "formula", "resultOrigin", "styleId", "spill"],
    "properties": {
      "address": { "type": "string" },
      "row": { "type": "integer", "minimum": 0 },
      "column": { "type": "integer", "minimum": 0 },
      "value": scalar_cell_value_output_schema(),
      "display": { "type": "string" },
      "hasFormula": { "type": "boolean" },
      "formula": { "type": ["string", "null"] },
      "resultOrigin": { "enum": ["current", "pending", "requires_excel", "literal", "imported", "missing"] },
      "styleId": { "type": "integer", "minimum": 0 },
      "spill": { "type": "boolean" }
    }
  })
}

pub(super) fn output_schema(name: &str) -> Option<Value> {
  Some(match name {
    "workbook_list" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["workspaceId", "workbooks", "nextCursor", "hasMore"],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "workbooks": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["externalId", "title", "headId", "revisionId", "sheetCount", "updatedAt"],
            "properties": {
              "externalId": { "type": "string" },
              "title": { "type": "string" },
              "headId": { "type": ["string", "null"], "format": "uuid" },
              "revisionId": { "type": ["string", "null"], "format": "uuid" },
              "sheetCount": { "type": "integer", "minimum": 0 },
              "updatedAt": { "type": "string" }
            }
          }
        },
        "nextCursor": { "type": ["string", "null"] },
        "hasMore": { "type": "boolean" }
      }
    }),
    "workbook_create" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["workspaceId", "externalId", "title", "headId", "revisionId", "sheets"],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "externalId": { "type": "string" },
        "title": { "type": "string" },
        "headId": { "type": "string", "format": "uuid" },
        "revisionId": { "type": "string", "format": "uuid" },
        "sheets": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["id", "name", "rowCount", "columnCount"],
            "properties": {
              "id": { "type": "string", "format": "uuid" },
              "name": { "type": "string" },
              "rowCount": { "type": "integer", "minimum": 0 },
              "columnCount": { "type": "integer", "minimum": 0 }
            }
          }
        }
      }
    }),
    "workbook_get" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": [
        "workspaceId", "externalId", "title", "headId", "revisionId", "signed",
        "structureProtected", "uses1904Dates", "calculation", "unsupportedFeatures",
        "actions", "sheets", "calcRanges"
      ],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "externalId": { "type": "string" },
        "title": { "type": "string" },
        "headId": { "type": "string", "format": "uuid" },
        "revisionId": { "type": "string", "format": "uuid" },
        "signed": { "type": "boolean" },
        "structureProtected": { "type": "boolean" },
        "uses1904Dates": { "type": "boolean" },
        "calculation": { "enum": ["imported", "updated", "pending", "requires_excel"] },
        "unsupportedFeatures": { "type": "boolean" },
        "actions": {
          "type": "array",
          "items": { "enum": ["inspect", "download", "inspect_formula", "edit", "undo", "redo"] }
        },
        "sheets": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": [
              "id", "name", "active", "rowCount", "columnCount", "defaultRowHeight",
              "defaultColumnWidth", "frozenRows", "frozenColumns", "gridlines", "protected",
              "formatCells", "resizeRows", "resizeColumns", "objectCount",
              "conditionalFormatCount", "autoFilter", "findings"
            ],
            "properties": {
              "id": { "type": "string", "format": "uuid" },
              "name": { "type": "string" },
              "active": { "type": "boolean" },
              "rowCount": { "type": "integer", "minimum": 0 },
              "columnCount": { "type": "integer", "minimum": 0 },
              "defaultRowHeight": { "type": "number" },
              "defaultColumnWidth": { "type": "number" },
              "frozenRows": { "type": "integer", "minimum": 0 },
              "frozenColumns": { "type": "integer", "minimum": 0 },
              "gridlines": { "type": "boolean" },
              "protected": { "type": "boolean" },
              "formatCells": { "type": "boolean" },
              "resizeRows": { "type": "boolean" },
              "resizeColumns": { "type": "boolean" },
              "objectCount": { "type": "integer", "minimum": 0 },
              "conditionalFormatCount": { "type": "integer", "minimum": 0 },
              "autoFilter": {
                "type": ["object", "null"],
                "additionalProperties": false,
                "required": ["rangeA1", "filteredColumns"],
                "properties": {
                  "rangeA1": { "type": "string" },
                  "filteredColumns": { "type": "array", "items": { "type": "integer", "minimum": 0 } }
                }
              },
              "findings": {
                "type": "array",
                "items": {
                  "type": "object",
                  "additionalProperties": false,
                  "required": ["kind", "count", "address"],
                  "properties": {
                    "kind": { "enum": ["preserved_missing", "missing", "preserved_cached", "drawing", "cached"] },
                    "count": { "type": "integer", "minimum": 0 },
                    "address": { "type": "string" }
                  }
                }
              }
            }
          }
        },
        "calcRanges": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["kind", "name", "sheetId", "sheetName", "rangeA1", "row", "column", "rows", "columns"],
            "properties": {
              "kind": { "enum": ["named_range", "excel_table"] },
              "name": { "type": "string" },
              "sheetId": { "type": "string", "format": "uuid" },
              "sheetName": { "type": "string" },
              "rangeA1": { "type": "string" },
              "row": { "type": "integer", "minimum": 0 },
              "column": { "type": "integer", "minimum": 0 },
              "rows": { "type": "integer", "minimum": 1 },
              "columns": { "type": "integer", "minimum": 1 }
            }
          }
        }
      }
    }),
    "workbook_read_range" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": [
        "workspaceId", "externalId", "headId", "revisionId", "sheetId", "sheetName",
        "rangeA1", "row", "column", "rows", "columns", "format", "totalSheetRows",
        "totalSheetColumns", "truncated", "nextRowRangeA1", "nextColumnRangeA1",
        "grid", "cells", "formulaCells", "markdown", "merges", "styles"
      ],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "externalId": { "type": "string" },
        "headId": { "type": "string", "format": "uuid" },
        "revisionId": { "type": "string", "format": "uuid" },
        "sheetId": { "type": "string", "format": "uuid" },
        "sheetName": { "type": "string" },
        "rangeA1": { "type": "string" },
        "row": { "type": "integer", "minimum": 0 },
        "column": { "type": "integer", "minimum": 0 },
        "rows": { "type": "integer", "minimum": 1 },
        "columns": { "type": "integer", "minimum": 1 },
        "format": { "enum": ["grid", "cells", "markdown"] },
        "totalSheetRows": { "type": "integer", "minimum": 0 },
        "totalSheetColumns": { "type": "integer", "minimum": 0 },
        "truncated": { "type": "boolean" },
        "nextRowRangeA1": { "type": ["string", "null"] },
        "nextColumnRangeA1": { "type": ["string", "null"] },
        "grid": {
          "type": ["array", "null"],
          "items": { "type": "array", "items": scalar_cell_value_output_schema() }
        },
        "cells": { "type": "array", "items": cell_detail_output_schema() },
        "formulaCells": { "type": "array", "items": formula_cell_output_schema() },
        "markdown": { "type": ["string", "null"] },
        "merges": { "type": "array", "items": { "type": "string" } },
        "styles": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": [
              "id", "font", "fontSize", "foreground", "background", "bold", "italic",
              "underline", "strike", "wrap", "horizontal", "vertical", "format", "borders"
            ],
            "properties": {
              "id": { "type": "integer", "minimum": 0 },
              "font": { "type": ["string", "null"] },
              "fontSize": { "type": ["number", "null"] },
              "foreground": { "type": ["string", "null"] },
              "background": { "type": ["string", "null"] },
              "bold": { "type": "boolean" },
              "italic": { "type": "boolean" },
              "underline": { "type": "boolean" },
              "strike": { "type": "boolean" },
              "wrap": { "type": "boolean" },
              "horizontal": { "type": "string" },
              "vertical": { "type": "string" },
              "format": { "type": "string" },
              "borders": {
                "type": "array",
                "items": {
                  "type": "object",
                  "additionalProperties": false,
                  "required": ["edge", "color", "width", "pattern"],
                  "properties": {
                    "edge": { "type": "string" },
                    "color": { "type": ["string", "null"] },
                    "width": { "type": "integer", "minimum": 0 },
                    "pattern": { "type": "string" }
                  }
                }
              }
            }
          }
        }
      }
    }),
    "workbook_formula_get" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": [
        "workspaceId", "externalId", "revisionId", "sheetId", "sheetName", "address",
        "row", "column", "formula", "hidden", "display", "value", "resultOrigin",
        "preservedOnly", "spill", "spillAnchor", "references"
      ],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "externalId": { "type": "string" },
        "revisionId": { "type": "string", "format": "uuid" },
        "sheetId": { "type": "string", "format": "uuid" },
        "sheetName": { "type": "string" },
        "address": { "type": "string" },
        "row": { "type": "integer", "minimum": 0 },
        "column": { "type": "integer", "minimum": 0 },
        "formula": { "type": ["string", "null"] },
        "hidden": { "type": "boolean" },
        "display": { "type": "string" },
        "value": scalar_cell_value_output_schema(),
        "resultOrigin": { "enum": ["current", "pending", "requires_excel", "literal", "imported", "missing"] },
        "preservedOnly": { "type": "boolean" },
        "spill": { "type": "boolean" },
        "spillAnchor": { "type": ["string", "null"] },
        "references": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["label", "rangeA1", "sheetId", "sheetName", "row", "column", "rows", "columns"],
            "properties": {
              "label": { "type": "string" },
              "rangeA1": { "type": "string" },
              "sheetId": { "type": "string", "format": "uuid" },
              "sheetName": { "type": "string" },
              "row": { "type": "integer", "minimum": 0 },
              "column": { "type": "integer", "minimum": 0 },
              "rows": { "type": "integer", "minimum": 1 },
              "columns": { "type": "integer", "minimum": 1 }
            }
          }
        }
      }
    }),
    "workbook_find" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["workspaceId", "externalId", "revisionId", "query", "totalCount", "matchCount", "truncated", "matches"],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "externalId": { "type": "string" },
        "revisionId": { "type": "string", "format": "uuid" },
        "query": { "type": "string" },
        "totalCount": { "type": "integer", "minimum": 0 },
        "matchCount": { "type": "integer", "minimum": 0 },
        "truncated": { "type": "boolean" },
        "matches": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["sheetId", "sheetName", "address", "row", "column", "display", "preview"],
            "properties": {
              "sheetId": { "type": "string", "format": "uuid" },
              "sheetName": { "type": "string" },
              "address": { "type": "string" },
              "row": { "type": "integer", "minimum": 0 },
              "column": { "type": "integer", "minimum": 0 },
              "display": { "type": "string" },
              "preview": { "type": "string" }
            }
          }
        }
      }
    }),
    "workbook_filter_choices" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": [
        "workspaceId", "externalId", "revisionId", "sheetId", "sheetName", "column",
        "columnLetter", "active", "hasBlanks", "blanksChecked", "truncated", "choices"
      ],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "externalId": { "type": "string" },
        "revisionId": { "type": "string", "format": "uuid" },
        "sheetId": { "type": "string", "format": "uuid" },
        "sheetName": { "type": "string" },
        "column": { "type": "integer", "minimum": 0 },
        "columnLetter": { "type": "string" },
        "active": { "type": "boolean" },
        "hasBlanks": { "type": "boolean" },
        "blanksChecked": { "type": "boolean" },
        "truncated": { "type": "boolean" },
        "choices": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["value", "count", "checked"],
            "properties": {
              "value": { "type": "string" },
              "count": { "type": "integer", "minimum": 0 },
              "checked": { "type": "boolean" }
            }
          }
        }
      }
    }),
    "workbook_functions_list" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["locale", "separator", "totalCount", "returnedCount", "hasMore", "functions"],
      "properties": {
        "locale": { "enum": ["en", "de", "fr", "es"] },
        "separator": { "type": "string" },
        "totalCount": { "type": "integer", "minimum": 0 },
        "returnedCount": { "type": "integer", "minimum": 0 },
        "hasMore": { "type": "boolean" },
        "functions": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["canonical", "name", "category", "signature", "description"],
            "properties": {
              "canonical": { "type": "string" },
              "name": { "type": "string" },
              "category": { "type": "string" },
              "signature": { "type": "string" },
              "description": { "type": "string" }
            }
          }
        }
      }
    }),
    "workbook_edit" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": [
        "workspaceId", "externalId", "status", "revisionId", "headId", "changed",
        "replayed", "blockedReason", "confirmExcelCount", "confirmStructure", "sheets"
      ],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "externalId": { "type": "string" },
        "status": { "enum": ["committed", "confirm_structure", "confirm_excel", "blocked"] },
        "revisionId": { "type": ["string", "null"], "format": "uuid" },
        "headId": { "type": ["string", "null"], "format": "uuid" },
        "changed": { "type": "boolean" },
        "replayed": { "type": "boolean" },
        "blockedReason": { "type": ["string", "null"] },
        "confirmExcelCount": { "type": "integer", "minimum": 0 },
        "confirmStructure": {
          "type": ["object", "null"],
          "additionalProperties": false,
          "required": [
            "confirmation", "sheets", "references", "formulas", "affectedResults",
            "names", "broken", "deletedCells", "deletedAnchors"
          ],
          "properties": {
            "confirmation": { "type": "string" },
            "sheets": { "type": "array", "items": { "type": "string" } },
            "references": { "type": "array", "items": { "type": "string" } },
            "formulas": { "type": "integer", "minimum": 0 },
            "affectedResults": { "type": "integer", "minimum": 0 },
            "names": { "type": "integer", "minimum": 0 },
            "broken": { "type": "integer", "minimum": 0 },
            "deletedCells": { "type": "integer", "minimum": 0 },
            "deletedAnchors": { "type": "integer", "minimum": 0 }
          }
        },
        "sheets": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["id", "name"],
            "properties": {
              "id": { "type": "string", "format": "uuid" },
              "name": { "type": "string" }
            }
          }
        }
      }
    }),
    "workbook_import" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": [
        "workspaceId", "externalId", "title", "format", "headId", "revisionId",
        "sheetId", "sheetName", "rowCount", "columnCount", "replayed"
      ],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "externalId": { "type": "string" },
        "title": { "type": "string" },
        "format": { "enum": ["xlsx", "csv"] },
        "headId": { "type": "string", "format": "uuid" },
        "revisionId": { "type": "string", "format": "uuid" },
        "sheetId": { "type": ["string", "null"], "format": "uuid" },
        "sheetName": { "type": ["string", "null"] },
        "rowCount": { "type": "integer", "minimum": 0 },
        "columnCount": { "type": "integer", "minimum": 0 },
        "replayed": { "type": "boolean" }
      }
    }),
    "workbook_export" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": [
        "workspaceId", "externalId", "format", "filename", "mimeType", "headId",
        "revisionId", "sizeBytes", "sha256", "downloadPath", "downloadUrl",
        "authentication", "apiKeyScope", "dataBase64", "csv", "sheetId",
        "sheetName", "rowCount", "columnCount"
      ],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "externalId": { "type": "string" },
        "format": { "enum": ["xlsx", "csv"] },
        "filename": { "type": "string" },
        "mimeType": { "type": "string" },
        "headId": { "type": "string", "format": "uuid" },
        "revisionId": { "type": "string", "format": "uuid" },
        "sizeBytes": { "type": "integer", "minimum": 0 },
        "sha256": { "type": "string", "pattern": "^[a-f0-9]{64}$" },
        "downloadPath": { "type": ["string", "null"] },
        "downloadUrl": { "type": ["string", "null"] },
        "authentication": { "const": "session_or_api_key" },
        "apiKeyScope": { "const": "read:docs" },
        "dataBase64": { "type": ["string", "null"] },
        "csv": { "type": ["string", "null"] },
        "sheetId": { "type": ["string", "null"], "format": "uuid" },
        "sheetName": { "type": ["string", "null"] },
        "rowCount": { "type": ["integer", "null"], "minimum": 0 },
        "columnCount": { "type": ["integer", "null"], "minimum": 0 }
      }
    }),
    "workbook_duplicate" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["workspaceId", "sourceExternalId", "externalId", "title", "headId", "revisionId", "sheets"],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "sourceExternalId": { "type": "string" },
        "externalId": { "type": "string" },
        "title": { "type": "string" },
        "headId": { "type": "string", "format": "uuid" },
        "revisionId": { "type": "string", "format": "uuid" },
        "sheets": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["id", "name"],
            "properties": {
              "id": { "type": "string", "format": "uuid" },
              "name": { "type": "string" }
            }
          }
        }
      }
    }),
    "workbook_calc_table_insert" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": [
        "workspaceId", "pageExternalId", "workbookExternalId", "blockId",
        "anchorId", "sheetId", "sheetName", "rangeA1", "workbookRevisionId", "pageSequence"
      ],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "pageExternalId": { "type": "string" },
        "workbookExternalId": { "type": "string" },
        "blockId": { "type": "string" },
        "anchorId": { "type": "string", "format": "uuid" },
        "sheetId": { "type": "string", "format": "uuid" },
        "sheetName": { "type": "string" },
        "rangeA1": { "type": "string" },
        "workbookRevisionId": { "type": "string", "format": "uuid" },
        "pageSequence": { "type": "integer", "minimum": 0 }
      }
    }),
    "workbook_calc_table_read" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": [
        "workspaceId", "pageExternalId", "workbookExternalId", "blockId", "anchorId",
        "revisionId", "historyId", "sheetId", "sheetName", "rangeA1", "row", "column",
        "rows", "columns", "format", "truncated", "grid", "cells", "formulaCells", "markdown"
      ],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "pageExternalId": { "type": "string" },
        "workbookExternalId": { "type": "string" },
        "blockId": { "type": "string" },
        "anchorId": { "type": "string", "format": "uuid" },
        "revisionId": { "type": "string", "format": "uuid" },
        "historyId": { "type": ["integer", "null"], "minimum": 1 },
        "sheetId": { "type": "string", "format": "uuid" },
        "sheetName": { "type": "string" },
        "rangeA1": { "type": "string" },
        "row": { "type": "integer", "minimum": 0 },
        "column": { "type": "integer", "minimum": 0 },
        "rows": { "type": "integer", "minimum": 1 },
        "columns": { "type": "integer", "minimum": 1 },
        "format": { "enum": ["grid", "cells", "markdown"] },
        "truncated": { "type": "boolean" },
        "grid": {
          "type": ["array", "null"],
          "items": { "type": "array", "items": scalar_cell_value_output_schema() }
        },
        "cells": { "type": "array", "items": cell_detail_output_schema() },
        "formulaCells": { "type": "array", "items": formula_cell_output_schema() },
        "markdown": { "type": ["string", "null"] }
      }
    }),
    _ => return None,
  })
}
