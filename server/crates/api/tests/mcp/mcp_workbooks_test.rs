// SPDX-License-Identifier: AGPL-3.0-or-later

//! End-to-end PostgreSQL + HTTP `/mcp` integration tests for Phase 3:
//! Workbooks/Spreadsheets & Calc Tables (`MCP-FC-10` through `MCP-FC-13`).

use axum::{
  body::Body,
  http::{Request, StatusCode},
};
use base64::Engine as _;
use futures_util::FutureExt;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tower::ServiceExt;
use uuid::Uuid;

use crate::helpers;

#[path = "../../../mcp/src/output_schema_test_support.rs"]
mod output_schema_test_support;

/// Call an MCP tool over real HTTP `/mcp` and assert the structured output
/// conforms strictly to the registered `outputSchema`.
async fn invoke_checked(app: &axum::Router, token: &str, name: &str, arguments: Value) -> Value {
  let body = helpers::mcp::invoke(app, token, name, arguments, true).await;
  let schema = &myoxus_mcp::tool_registry::find_tool(name)
    .unwrap_or_else(|| panic!("tool {name} missing from registry"))
    .output_schema;
  output_schema_test_support::assert_required_output(schema, &body);
  body
}

async fn invoke_expect_error(app: &axum::Router, token: &str, name: &str, arguments: Value) -> String {
  let (status, response) = helpers::mcp::request(
    app,
    token,
    "tools/call",
    json!({ "name": name, "arguments": arguments }),
  )
  .await;
  assert_eq!(status, StatusCode::OK, "MCP transport status for {name}");
  if let Some(err) = response.get("error") {
    return err.to_string();
  }
  assert_eq!(
    response["result"]["isError"], true,
    "expected error outcome for {name}, got: {response}"
  );
  response["result"]["content"][0]["text"]
    .as_str()
    .unwrap_or_default()
    .to_string()
}

#[tokio::test]
async fn mcp_fc_10_workbook_create_list_get_read_formula_find_filter_and_functions() {
  let (app, pool, auth_store) = helpers::setup_app_with_mcp_and_audit().await;
  let (owner_id, session_id) = helpers::seed_user(&pool, &auth_store, "mcp-wb-fc10").await;
  let workspace_id = helpers::create_workspace(&pool, owner_id).await;
  helpers::create_workspace_root_doc(&pool, workspace_id, owner_id).await;
  let ws_str = workspace_id.to_string();

  let outcome = std::panic::AssertUnwindSafe(async {
    let rw_token = helpers::mcp::key(&app, session_id, &["read:docs", "write:docs"]).await;
    let read_only_token = helpers::mcp::key(&app, session_id, &["read:docs"]).await;

    // Scope guard: read-only key cannot create workbooks.
    let scope_err = invoke_expect_error(
      &app,
      &read_only_token,
      "workbook_create",
      json!({
        "workspace_id": ws_str,
        "title": "Blocked",
        "idempotency_key": "wb-create-denied"
      }),
    )
    .await;
    assert!(
      scope_err.contains("write:docs"),
      "expected write:docs scope denial, got: {scope_err}"
    );

    // 1. Blank workbook creation + replay idempotency.
    let blank = invoke_checked(
      &app,
      &rw_token,
      "workbook_create",
      json!({
        "workspace_id": ws_str,
        "title": "Blank Model",
        "idempotency_key": "wb-fc10-blank-1"
      }),
    )
    .await;
    let blank_ext = blank["externalId"].as_str().expect("blank externalId").to_string();
    assert_eq!(blank["sheets"].as_array().unwrap().len(), 1);
    assert_eq!(blank["sheets"][0]["name"], "Sheet1");

    let blank_replay = invoke_checked(
      &app,
      &rw_token,
      "workbook_create",
      json!({
        "workspace_id": ws_str,
        "title": "Blank Model",
        "idempotency_key": "wb-fc10-blank-1"
      }),
    )
    .await;
    assert_eq!(blank_replay["externalId"], blank_ext);

    // 2. Seeded multi-sheet workbook with XLOOKUP + SUM formulas, bold headers, freeze, widths, AutoFilter.
    let seeded = invoke_checked(
      &app,
      &rw_token,
      "workbook_create",
      json!({
        "workspace_id": ws_str,
        "title": "Q1 Revenue Model",
        "idempotency_key": "wb-fc10-seeded-1",
        "sheets": [
          {
            "name": "Revenue",
            "bold_header_row": true,
            "freeze_rows": 1,
            "column_widths": [{ "column": "A", "pixels": 160 }],
            "auto_filter": "A1:D3",
            "rows": [
              ["SKU", "Units", "UnitPrice", "Total"],
              ["PRO", 3, "=XLOOKUP(A2,Rates!$A$2:$A$3,Rates!$B$2:$B$3)", "=B2*C2"],
              ["ENT", 2, "=XLOOKUP(A3,Rates!$A$2:$A$3,Rates!$B$2:$B$3)", "=B3*C3"],
              ["Grand Total", "=SUM(B2:B3)", null, "=SUM(D2:D3)"]
            ]
          },
          {
            "name": "Summary",
            "rows": [
              ["Metric", "Value"],
              ["Total Revenue", "=Revenue!D4"]
            ]
          },
          {
            "name": "Rates",
            "rows": [
              ["SKU", "Price"],
              ["PRO", 100],
              ["ENT", 250]
            ]
          }
        ]
      }),
    )
    .await;
    let wb_ext = seeded["externalId"].as_str().expect("seeded externalId").to_string();
    assert_eq!(seeded["sheets"].as_array().unwrap().len(), 3);

    // 3. workbook_list returns both workbooks.
    let listed = invoke_checked(
      &app,
      &read_only_token,
      "workbook_list",
      json!({ "workspace_id": ws_str, "limit": 20 }),
    )
    .await;
    let list_items = listed["workbooks"].as_array().expect("workbooks array");
    assert!(list_items.iter().any(|w| w["externalId"] == blank_ext));
    let seeded_entry = list_items
      .iter()
      .find(|w| w["externalId"] == wb_ext)
      .expect("seeded workbook listed");
    assert_eq!(seeded_entry["sheetCount"], 3);

    // 4. workbook_get exposes metadata, freeze, AutoFilter, visible sheets.
    let got = invoke_checked(
      &app,
      &read_only_token,
      "workbook_get",
      json!({ "workspace_id": ws_str, "external_id": wb_ext }),
    )
    .await;
    assert_eq!(got["sheets"].as_array().unwrap().len(), 3);
    assert_eq!(got["sheets"][0]["name"], "Revenue");
    assert_eq!(got["sheets"][0]["frozenRows"], 1);
    assert!(got["sheets"][0]["autoFilter"].is_object());

    // 5. workbook_read_range: A1 grid + include_formulas, 0-based cells, and markdown.
    let grid = invoke_checked(
      &app,
      &read_only_token,
      "workbook_read_range",
      json!({
        "workspace_id": ws_str,
        "external_id": wb_ext,
        "range": "Revenue!A1:D4",
        "format": "grid",
        "include_formulas": true
      }),
    )
    .await;
    assert_eq!(grid["grid"][1][2], 100.0);
    assert_eq!(grid["grid"][1][3], 300.0);
    assert_eq!(grid["grid"][2][2], 250.0);
    assert_eq!(grid["grid"][2][3], 500.0);
    assert_eq!(grid["grid"][3][1], 5.0);
    assert_eq!(grid["grid"][3][3], 800.0);
    assert!(
      grid["formulaCells"]
        .as_array()
        .unwrap()
        .iter()
        .any(|f| f["address"] == "D4" && f["formula"] == "=SUM(D2:D3)")
    );

    let cells_view = invoke_checked(
      &app,
      &read_only_token,
      "workbook_read_range",
      json!({
        "workspace_id": ws_str,
        "external_id": wb_ext,
        "sheet": "Summary",
        "row": 0,
        "column": 0,
        "rows": 2,
        "columns": 2,
        "format": "cells"
      }),
    )
    .await;
    assert!(
      cells_view["cells"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["address"] == "B2" && c["value"] == 800.0 && c["formula"] == "=Revenue!D4")
    );

    let md_view = invoke_checked(
      &app,
      &read_only_token,
      "workbook_read_range",
      json!({
        "workspace_id": ws_str,
        "external_id": wb_ext,
        "range": "Summary!A1:B2",
        "format": "markdown"
      }),
    )
    .await;
    let md_text = md_view["markdown"].as_str().expect("markdown table");
    assert!(md_text.contains("Total Revenue"));
    assert!(md_text.contains("800"));

    // 6. workbook_formula_get returns formula, references, and current result origin.
    let formula = invoke_checked(
      &app,
      &read_only_token,
      "workbook_formula_get",
      json!({
        "workspace_id": ws_str,
        "external_id": wb_ext,
        "cell": "Revenue!D4"
      }),
    )
    .await;
    assert_eq!(formula["formula"], "=SUM(D2:D3)");
    assert_eq!(formula["value"], 800.0);
    assert_eq!(formula["resultOrigin"], "current");
    assert_eq!(formula["hidden"], false);
    assert!(!formula["references"].as_array().unwrap().is_empty());

    // 7. workbook_find searches display values and formulas.
    let found_val = invoke_checked(
      &app,
      &read_only_token,
      "workbook_find",
      json!({
        "workspace_id": ws_str,
        "external_id": wb_ext,
        "query": "Grand Total"
      }),
    )
    .await;
    assert_eq!(found_val["matchCount"], 1);
    assert_eq!(found_val["matches"][0]["address"], "A4");

    let found_formula = invoke_checked(
      &app,
      &read_only_token,
      "workbook_find",
      json!({
        "workspace_id": ws_str,
        "external_id": wb_ext,
        "query": "XLOOKUP",
        "search_formulas": true
      }),
    )
    .await;
    assert_eq!(found_formula["matchCount"], 2);

    // 8. workbook_filter_choices inspects AutoFilter column values.
    let choices = invoke_checked(
      &app,
      &read_only_token,
      "workbook_filter_choices",
      json!({
        "workspace_id": ws_str,
        "external_id": wb_ext,
        "sheet": "Revenue",
        "column": "A"
      }),
    )
    .await;
    assert_eq!(choices["columnLetter"], "A");
    assert_eq!(choices["choices"].as_array().unwrap().len(), 2);

    // 9. workbook_functions_list supports locale localization and filtering.
    let funcs_de = invoke_checked(
      &app,
      &read_only_token,
      "workbook_functions_list",
      json!({ "locale": "de", "query": "SUMME" }),
    )
    .await;
    assert_eq!(funcs_de["locale"], "de");
    assert_eq!(funcs_de["separator"], ";");
    assert!(
      funcs_de["functions"]
        .as_array()
        .unwrap()
        .iter()
        .any(|f| f["canonical"] == "SUM" && f["name"] == "SUMME")
    );
    let funcs_all = invoke_checked(
      &app,
      &read_only_token,
      "workbook_functions_list",
      json!({ "limit": 10 }),
    )
    .await;
    assert!(funcs_all["totalCount"].as_u64().unwrap() >= 300);
  })
  .catch_unwind()
  .await;

  helpers::cleanup_workspaces(&pool, &[workspace_id]).await;
  helpers::cleanup_users(&pool, &[owner_id]).await;
  if let Err(payload) = outcome {
    std::panic::resume_unwind(payload);
  }
}

#[tokio::test]
async fn mcp_fc_11_batched_workbook_edit_confirm_block_conflict_undo_redo_and_replay() {
  let (app, pool, auth_store) = helpers::setup_app_with_mcp_and_audit().await;
  let (owner_id, session_id) = helpers::seed_user(&pool, &auth_store, "mcp-wb-fc11").await;
  let workspace_id = helpers::create_workspace(&pool, owner_id).await;
  helpers::create_workspace_root_doc(&pool, workspace_id, owner_id).await;
  let ws_str = workspace_id.to_string();

  let outcome = std::panic::AssertUnwindSafe(async {
    let rw_token = helpers::mcp::key(&app, session_id, &["read:docs", "write:docs"]).await;

    let created = invoke_checked(
      &app,
      &rw_token,
      "workbook_create",
      json!({
        "workspace_id": ws_str,
        "title": "Batch Ops",
        "idempotency_key": "wb-fc11-create"
      }),
    )
    .await;
    let wb_ext = created["externalId"].as_str().unwrap().to_string();
    let head0 = created["headId"].as_str().unwrap().to_string();

    // 1. Multi-command atomic batch: rename Sheet1, add Sheet2, populate data,
    //    multi-property format_range, resize, freeze, sort, AutoFilter, CF, merge.
    let batch_args = json!({
      "workspace_id": ws_str,
      "external_id": wb_ext,
      "base_revision": head0,
      "idempotency_key": "wb-fc11-batch-1",
      "commands": [
        { "action": "rename_sheet", "sheet": "Sheet1", "name": "Data" },
        { "action": "add_sheet", "name": "Notes" },
        {
          "action": "set_range",
          "sheet": "Data",
          "range": "A1:C4",
          "values": [
            ["Region", "Status", "Amount"],
            ["West", "Open", 300],
            ["East", "Closed", 100],
            ["North", "Open", 200]
          ]
        },
        {
          "action": "set_cell",
          "sheet": "Notes",
          "cell": "A1",
          "value": "=SUM(Data!C2:C4)"
        },
        {
          "action": "format_range",
          "sheet": "Data",
          "range": "A1:C1",
          "bold": true,
          "foreground": "#FFFFFF",
          "background": "#1E3A8A",
          "border": "all"
        },
        {
          "action": "format_range",
          "sheet": "Data",
          "range": "C2:C4",
          "number_format": "dollar"
        },
        { "action": "resize_columns", "sheet": "Data", "column": "A", "pixels": 150 },
        { "action": "freeze_panes", "sheet": "Data", "rows": 1, "columns": 0 },
        {
          "action": "sort_range",
          "sheet": "Data",
          "range": "A1:C4",
          "has_header": true,
          "keys": [{ "column": "C", "descending": true }]
        },
        { "action": "auto_filter", "sheet": "Data", "mode": "toggle", "range": "A1:C4" },
        {
          "action": "conditional_format",
          "sheet": "Data",
          "mode": "highlight",
          "range": "C2:C4",
          "op": "greater",
          "value_a": "150",
          "preset": "green"
        },
        { "action": "merge_cells", "sheet": "Notes", "range": "B1:C1", "mode": "merge" }
      ]
    });
    let edited = invoke_checked(&app, &rw_token, "workbook_edit", batch_args.clone()).await;
    assert_eq!(edited["status"], "committed");
    assert_eq!(edited["changed"], true);
    assert_eq!(edited["replayed"], false);
    let head1 = edited["headId"].as_str().unwrap().to_string();
    let rev1 = edited["revisionId"].as_str().unwrap().to_string();
    assert_ne!(head1, head0);

    // Replay same key + same payload returns replayed: true with same revisionId.
    let replayed = invoke_checked(&app, &rw_token, "workbook_edit", batch_args).await;
    assert_eq!(replayed["status"], "committed");
    assert_eq!(replayed["revisionId"], rev1);
    assert_eq!(replayed["replayed"], true);

    // Verify sorted order (300, 200, 100) and cross-sheet SUM = 600.
    let sorted = invoke_checked(
      &app,
      &rw_token,
      "workbook_read_range",
      json!({ "workspace_id": ws_str, "external_id": wb_ext, "range": "Data!A1:C4" }),
    )
    .await;
    assert_eq!(sorted["grid"][1][0], "West");
    assert_eq!(sorted["grid"][1][2], 300.0);
    assert_eq!(sorted["grid"][2][0], "North");
    assert_eq!(sorted["grid"][2][2], 200.0);
    assert_eq!(sorted["grid"][3][0], "East");
    assert_eq!(sorted["grid"][3][2], 100.0);

    let notes_sum = invoke_checked(
      &app,
      &rw_token,
      "workbook_read_range",
      json!({ "workspace_id": ws_str, "external_id": wb_ext, "range": "Notes!A1:A1" }),
    )
    .await;
    assert_eq!(notes_sum["grid"][0][0], 600.0);

    // 2. Optimistic concurrency: stale base_revision returns MIX_WORKBOOK_HEAD_CHANGED.
    let stale_err = invoke_expect_error(
      &app,
      &rw_token,
      "workbook_edit",
      json!({
        "workspace_id": ws_str,
        "external_id": wb_ext,
        "base_revision": head0,
        "idempotency_key": "wb-fc11-stale",
        "command": { "action": "set_cell", "sheet": "Data", "cell": "A2", "value": "Stale" }
      }),
    )
    .await;
    assert!(
      stale_err.contains("MIX_WORKBOOK_HEAD_CHANGED"),
      "expected MIX_WORKBOOK_HEAD_CHANGED, got: {stale_err}"
    );

    // 3. Block refusal: editing a covered merged cell returns status: "blocked" with zero commit.
    let blocked = invoke_checked(
      &app,
      &rw_token,
      "workbook_edit",
      json!({
        "workspace_id": ws_str,
        "external_id": wb_ext,
        "base_revision": head1,
        "idempotency_key": "wb-fc11-blocked",
        "command": { "action": "set_cell", "sheet": "Notes", "cell": "C1", "value": "Blocked" }
      }),
    )
    .await;
    assert_eq!(blocked["status"], "blocked");
    assert_eq!(blocked["blockedReason"], "merged_cell");
    assert_eq!(blocked["changed"], false);

    // 4. Destructive 2-step confirmation for delete_rows.
    let confirm_req = invoke_checked(
      &app,
      &rw_token,
      "workbook_edit",
      json!({
        "workspace_id": ws_str,
        "external_id": wb_ext,
        "base_revision": head1,
        "idempotency_key": "wb-fc11-delete-step1",
        "command": { "action": "delete_rows", "sheet": "Data", "at": 3, "count": 1 }
      }),
    )
    .await;
    assert_eq!(confirm_req["status"], "confirm_structure");
    let token = confirm_req["confirmStructure"]["confirmation"]
      .as_str()
      .expect("confirmation token")
      .to_string();
    assert!(!token.is_empty());

    let deleted = invoke_checked(
      &app,
      &rw_token,
      "workbook_edit",
      json!({
        "workspace_id": ws_str,
        "external_id": wb_ext,
        "base_revision": head1,
        "idempotency_key": "wb-fc11-delete-step2",
        "command": {
          "action": "delete_rows",
          "sheet": "Data",
          "at": 3,
          "count": 1,
          "confirmation": token
        }
      }),
    )
    .await;
    assert_eq!(deleted["status"], "committed");
    let head2 = deleted["headId"].as_str().unwrap().to_string();
    assert_ne!(head2, head1);

    // 5. Reject undo inside multi-command batch, then verify single undo & redo.
    let bad_batch = invoke_expect_error(
      &app,
      &rw_token,
      "workbook_edit",
      json!({
        "workspace_id": ws_str,
        "external_id": wb_ext,
        "base_revision": head2,
        "idempotency_key": "wb-fc11-bad-undo",
        "commands": [
          { "action": "set_cell", "sheet": "Notes", "cell": "A2", "value": "x" },
          { "action": "undo" }
        ]
      }),
    )
    .await;
    assert!(bad_batch.contains("MIX_WORKBOOK_INVALID_COMMAND"));

    let undone = invoke_checked(
      &app,
      &rw_token,
      "workbook_edit",
      json!({
        "workspace_id": ws_str,
        "external_id": wb_ext,
        "base_revision": head2,
        "idempotency_key": "wb-fc11-undo",
        "command": { "action": "undo" }
      }),
    )
    .await;
    assert_eq!(undone["status"], "committed");
    let head3 = undone["headId"].as_str().unwrap().to_string();

    let redone = invoke_checked(
      &app,
      &rw_token,
      "workbook_edit",
      json!({
        "workspace_id": ws_str,
        "external_id": wb_ext,
        "base_revision": head3,
        "idempotency_key": "wb-fc11-redo",
        "command": { "action": "redo" }
      }),
    )
    .await;
    assert_eq!(redone["status"], "committed");
  })
  .catch_unwind()
  .await;

  helpers::cleanup_workspaces(&pool, &[workspace_id]).await;
  helpers::cleanup_users(&pool, &[owner_id]).await;
  if let Err(payload) = outcome {
    std::panic::resume_unwind(payload);
  }
}

#[tokio::test]
async fn mcp_fc_12_import_export_bearer_download_csv_and_duplicate() {
  let (app, pool, auth_store) = helpers::setup_app_with_mcp_and_audit().await;
  let (owner_id, session_id) = helpers::seed_user(&pool, &auth_store, "mcp-wb-fc12").await;
  let workspace_id = helpers::create_workspace(&pool, owner_id).await;
  helpers::create_workspace_root_doc(&pool, workspace_id, owner_id).await;
  let ws_str = workspace_id.to_string();

  let outcome = std::panic::AssertUnwindSafe(async {
    let rw_token = helpers::mcp::key(&app, session_id, &["read:docs", "write:docs"]).await;
    let read_token = helpers::mcp::key(&app, session_id, &["read:docs"]).await;
    let wrong_scope_token = helpers::mcp::key(&app, session_id, &["read:workspaces"]).await;

    // 1. Upload an XLSX workbook as a workspace blob and import via workbook_import(format: "xlsx").
    let sample_xlsx = myoxus_application::xlsx::workbook_from_csv(
      b"Product,Price\nAlpha,25\nBeta,75\n",
      myoxus_application::xlsx::CsvImportOptions {
        sheet_name: Some("Catalog".to_string()),
        delimiter: None,
        parse_types: true,
      },
    )
    .await
    .expect("sample xlsx");
    let uploaded_key = helpers::upload_blob(
      &app,
      session_id,
      workspace_id,
      "catalog.xlsx",
      myoxus_application::xlsx::XLSX_MIME,
      &sample_xlsx,
    )
    .await;

    let imported_xlsx = invoke_checked(
      &app,
      &rw_token,
      "workbook_import",
      json!({
        "workspace_id": ws_str,
        "format": "xlsx",
        "filename": "Catalog.xlsx",
        "blob_key": uploaded_key,
        "idempotency_key": "wb-fc12-import-xlsx"
      }),
    )
    .await;
    let wb_ext = imported_xlsx["externalId"].as_str().unwrap().to_string();
    let head0 = imported_xlsx["headId"].as_str().unwrap().to_string();
    assert_eq!(imported_xlsx["sheetName"], "Catalog");

    // Edit imported workbook with a SUM formula.
    let edited = invoke_checked(
      &app,
      &rw_token,
      "workbook_edit",
      json!({
        "workspace_id": ws_str,
        "external_id": wb_ext,
        "base_revision": head0,
        "idempotency_key": "wb-fc12-add-sum",
        "command": { "action": "set_cell", "sheet": "Catalog", "cell": "B4", "value": "=SUM(B2:B3)" }
      }),
    )
    .await;
    assert_eq!(edited["status"], "committed");
    let head1 = edited["headId"].as_str().unwrap().to_string();

    // 2. Export XLSX with inline_base64 and verify Bearer-authenticated HTTP download.
    let exported_xlsx = invoke_checked(
      &app,
      &read_token,
      "workbook_export",
      json!({
        "workspace_id": ws_str,
        "external_id": wb_ext,
        "format": "xlsx",
        "inline_base64": true
      }),
    )
    .await;
    let expected_sha = exported_xlsx["sha256"].as_str().unwrap().to_string();
    let download_path = exported_xlsx["downloadPath"].as_str().unwrap().to_string();
    let inline_bytes = base64::engine::general_purpose::STANDARD
      .decode(exported_xlsx["dataBase64"].as_str().unwrap())
      .expect("valid base64");
    assert_eq!(hex::encode(Sha256::digest(&inline_bytes)), expected_sha);

    // Valid MCP Bearer key with read:docs -> 200 OK with exact byte SHA-256 match.
    let dl_ok = app
      .clone()
      .oneshot(
        Request::builder()
          .method("POST")
          .uri(&download_path)
          .header("authorization", format!("Bearer {read_token}"))
          .header("content-type", "application/json")
          .body(Body::from("{}"))
          .unwrap(),
      )
      .await
      .unwrap();
    assert_eq!(dl_ok.status(), StatusCode::OK);
    let dl_bytes = dl_ok.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(hex::encode(Sha256::digest(&dl_bytes)), expected_sha);

    // Bearer key missing read:docs -> 403 Forbidden.
    let dl_forbidden = app
      .clone()
      .oneshot(
        Request::builder()
          .method("POST")
          .uri(&download_path)
          .header("authorization", format!("Bearer {wrong_scope_token}"))
          .header("content-type", "application/json")
          .body(Body::from("{}"))
          .unwrap(),
      )
      .await
      .unwrap();
    assert_eq!(dl_forbidden.status(), StatusCode::FORBIDDEN);

    // Invalid Bearer token with valid session cookie present -> 401 Unauthorized (never falls back to cookie).
    let dl_invalid = app
      .clone()
      .oneshot(
        Request::builder()
          .method("POST")
          .uri(&download_path)
          .header("authorization", "Bearer myoxus_invalid_token_value")
          .header("cookie", format!("affine_session={session_id}"))
          .header("content-type", "application/json")
          .body(Body::from("{}"))
          .unwrap(),
      )
      .await
      .unwrap();
    assert_eq!(dl_invalid.status(), StatusCode::UNAUTHORIZED);

    // 3. CSV import (append sheet to existing workbook) + formula neutralization on export.
    let appended = invoke_checked(
      &app,
      &rw_token,
      "workbook_import",
      json!({
        "workspace_id": ws_str,
        "format": "csv",
        "csv_text": "Label,Raw\nDangerous,=cmd|' /C calc'!A0\nPlus,+1+1\n",
        "sheet_name": "RawCsv",
        "target_external_id": wb_ext,
        "base_revision": head1,
        "idempotency_key": "wb-fc12-csv-append"
      }),
    )
    .await;
    assert_eq!(appended["sheetName"], "RawCsv");
    assert_eq!(appended["rowCount"], 3);

    // Leading '=' in CSV must stay literal text (not an executable formula).
    let csv_formula_check = invoke_checked(
      &app,
      &read_token,
      "workbook_formula_get",
      json!({
        "workspace_id": ws_str,
        "external_id": wb_ext,
        "cell": "RawCsv!B2"
      }),
    )
    .await;
    assert!(csv_formula_check["formula"].is_null());
    assert_eq!(csv_formula_check["value"], "=cmd|' /C calc'!A0");

    let exported_csv = invoke_checked(
      &app,
      &read_token,
      "workbook_export",
      json!({
        "workspace_id": ws_str,
        "external_id": wb_ext,
        "format": "csv",
        "sheet": "RawCsv",
        "escape_formulas": true
      }),
    )
    .await;
    let csv_body = exported_csv["csv"].as_str().unwrap();
    assert!(csv_body.contains("'=cmd|' /C calc'!A0"));
    assert!(csv_body.contains("'+1+1"));

    // 4. workbook_duplicate produces an independent workbook with distinct sheet UUIDs.
    let orig_info = invoke_checked(
      &app,
      &read_token,
      "workbook_get",
      json!({ "workspace_id": ws_str, "external_id": wb_ext }),
    )
    .await;
    let orig_sheet_ids: Vec<&str> = orig_info["sheets"]
      .as_array()
      .unwrap()
      .iter()
      .map(|s| s["id"].as_str().unwrap())
      .collect();

    let dup = invoke_checked(
      &app,
      &rw_token,
      "workbook_duplicate",
      json!({
        "workspace_id": ws_str,
        "external_id": wb_ext,
        "title": "Catalog Copy",
        "idempotency_key": "wb-fc12-dup"
      }),
    )
    .await;
    assert_ne!(dup["externalId"], wb_ext);
    let dup_sheet_ids: Vec<&str> = dup["sheets"]
      .as_array()
      .unwrap()
      .iter()
      .map(|s| s["id"].as_str().unwrap())
      .collect();
    assert_eq!(dup_sheet_ids.len(), orig_sheet_ids.len());
    for id in &dup_sheet_ids {
      assert!(
        !orig_sheet_ids.contains(id),
        "duplicated sheet UUID must be independent"
      );
    }
  })
  .catch_unwind()
  .await;

  helpers::cleanup_workspaces(&pool, &[workspace_id]).await;
  helpers::cleanup_users(&pool, &[owner_id]).await;
  if let Err(payload) = outcome {
    std::panic::resume_unwind(payload);
  }
}

#[tokio::test]
async fn mcp_fc_13_calc_table_insert_live_refresh_and_dual_acl_revocation() {
  let (app, pool, auth_store) = helpers::setup_app_with_mcp_and_audit().await;
  let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "mcp-wb-fc13-owner").await;
  let (outsider_id, outsider_session) = helpers::seed_user(&pool, &auth_store, "mcp-wb-fc13-outsider").await;
  let workspace_id = helpers::create_workspace(&pool, owner_id).await;
  helpers::create_workspace_root_doc(&pool, workspace_id, owner_id).await;
  let ws_str = workspace_id.to_string();

  let outcome = std::panic::AssertUnwindSafe(async {
    let owner_token = helpers::mcp::key(&app, owner_session, &["read:docs", "write:docs"]).await;
    let outsider_token = helpers::mcp::key(&app, outsider_session, &["read:docs"]).await;

    // Create Page and seeded Workbook.
    let page = helpers::mcp::invoke(
      &app,
      &owner_token,
      "create_page",
      json!({
        "workspace_id": ws_str,
        "title": "Board Report",
        "content_markdown": "# Executive Summary\n\nLive revenue numbers below."
      }),
      true,
    )
    .await;
    let page_ext = page["externalId"].as_str().unwrap().to_string();

    let wb = invoke_checked(
      &app,
      &owner_token,
      "workbook_create",
      json!({
        "workspace_id": ws_str,
        "title": "Board Model",
        "idempotency_key": "wb-fc13-model",
        "sheets": [{
          "name": "KPIs",
          "rows": [
            ["Item", "Qty", "Price", "Total"],
            ["Seats", 3, 100, "=B2*C2"],
            ["Addons", 2, 250, "=B3*C3"],
            ["Total", "=SUM(B2:B3)", null, "=SUM(D2:D3)"]
          ]
        }]
      }),
    )
    .await;
    let wb_ext = wb["externalId"].as_str().unwrap().to_string();
    let head0 = wb["headId"].as_str().unwrap().to_string();

    // 1. Insert live Calc Table into Board Report Page.
    let inserted = invoke_checked(
      &app,
      &owner_token,
      "workbook_calc_table_insert",
      json!({
        "workspace_id": ws_str,
        "page_external_id": page_ext,
        "workbook_external_id": wb_ext,
        "range": "KPIs!A1:D4",
        "height": 280,
        "show_gridlines": true,
        "show_headers": false,
        "idempotency_key": "wb-fc13-insert-ct"
      }),
    )
    .await;
    let block_id = inserted["blockId"].as_str().unwrap().to_string();
    let anchor_id = inserted["anchorId"].as_str().unwrap().to_string();
    assert_eq!(inserted["rangeA1"], "KPIs!A1:D4");

    // 2. Read live Calc Table -> initial total is 800.
    let read1 = invoke_checked(
      &app,
      &owner_token,
      "workbook_calc_table_read",
      json!({
        "workspace_id": ws_str,
        "page_external_id": page_ext,
        "block_id": block_id,
        "format": "grid",
        "include_formulas": true
      }),
    )
    .await;
    assert_eq!(read1["anchorId"], anchor_id);
    assert_eq!(read1["grid"][3][3], 800.0);

    // 3. Edit source workbook Seats Qty 3 -> 5 => Total jumps 800 -> 1000.
    let updated = invoke_checked(
      &app,
      &owner_token,
      "workbook_edit",
      json!({
        "workspace_id": ws_str,
        "external_id": wb_ext,
        "base_revision": head0,
        "idempotency_key": "wb-fc13-bump-seats",
        "command": { "action": "set_cell", "sheet": "KPIs", "cell": "B2", "value": 5 }
      }),
    )
    .await;
    assert_eq!(updated["status"], "committed");

    // 4. Re-read Calc Table -> immediately reflects live updated total 1000.
    let read2 = invoke_checked(
      &app,
      &owner_token,
      "workbook_calc_table_read",
      json!({
        "workspace_id": ws_str,
        "page_external_id": page_ext,
        "block_id": block_id,
        "format": "grid"
      }),
    )
    .await;
    assert_eq!(read2["grid"][3][3], 1000.0);

    // 5. Dual-document ACL check: non-member fails closed; member with Page read
    //    but revoked source workbook access ALSO fails closed.
    let denied_outsider = invoke_expect_error(
      &app,
      &outsider_token,
      "workbook_calc_table_read",
      json!({
        "workspace_id": ws_str,
        "page_external_id": page_ext,
        "block_id": block_id
      }),
    )
    .await;
    assert!(
      denied_outsider.contains("Permission denied") || denied_outsider.contains("not a member"),
      "expected permission denial for outsider, got: {denied_outsider}"
    );

    // Grant outsider External workspace membership with explicit Reader grants on BOTH
    // the Page and source Workbook, then revoke ONLY the source Workbook grant while
    // keeping Page Read intact — dual-ACL enforcement must deny workbook_calc_table_read.
    sqlx::query(
      "INSERT INTO workspace_memberships (workspace_id, user_id, role, status, joined_at)
       VALUES ($1, $2, 'External', 'Accepted', now())
       ON CONFLICT (workspace_id, user_id) DO UPDATE SET role = 'External', status = 'Accepted'",
    )
    .bind(workspace_id)
    .bind(outsider_id)
    .execute(&pool)
    .await
    .expect("add External workspace member");
    let page_doc_id: Uuid = sqlx::query_scalar("SELECT id FROM docs WHERE workspace_id = $1 AND external_id = $2")
      .bind(workspace_id)
      .bind(&page_ext)
      .fetch_one(&pool)
      .await
      .expect("resolve page doc id");
    let wb_doc_id: Uuid = sqlx::query_scalar("SELECT id FROM docs WHERE workspace_id = $1 AND external_id = $2")
      .bind(workspace_id)
      .bind(&wb_ext)
      .fetch_one(&pool)
      .await
      .expect("resolve workbook doc id");
    for doc_id in [page_doc_id, wb_doc_id] {
      sqlx::query("INSERT INTO doc_user_permissions (user_id, doc_id, role) VALUES ($1, $2, 'Reader')")
        .bind(outsider_id)
        .bind(doc_id)
        .execute(&pool)
        .await
        .expect("grant explicit Reader permission");
    }
    let member_can_read = invoke_checked(
      &app,
      &outsider_token,
      "workbook_calc_table_read",
      json!({
        "workspace_id": ws_str,
        "page_external_id": page_ext,
        "block_id": block_id
      }),
    )
    .await;
    assert_eq!(member_can_read["grid"][3][3], 1000.0);

    // Revoke ONLY the source workbook Reader grant; Page Read remains intact.
    sqlx::query("DELETE FROM doc_user_permissions WHERE user_id = $1 AND doc_id = $2")
      .bind(outsider_id)
      .bind(wb_doc_id)
      .execute(&pool)
      .await
      .expect("revoke source workbook Reader grant");

    let denied_after_revoke = invoke_expect_error(
      &app,
      &outsider_token,
      "workbook_calc_table_read",
      json!({
        "workspace_id": ws_str,
        "page_external_id": page_ext,
        "block_id": block_id
      }),
    )
    .await;
    assert!(
      denied_after_revoke.contains("PERMISSION_DENIED")
        || denied_after_revoke.contains("Permission")
        || denied_after_revoke.contains("forbidden")
        || denied_after_revoke.contains("Forbidden")
        || denied_after_revoke.contains("Access")
        || denied_after_revoke.contains("denied")
        || denied_after_revoke.contains("MIX_CALC_TABLE_UNAVAILABLE"),
      "expected dual-ACL denial after source workbook revocation, got: {denied_after_revoke}"
    );
  })
  .catch_unwind()
  .await;

  helpers::cleanup_workspaces(&pool, &[workspace_id]).await;
  helpers::cleanup_users(&pool, &[owner_id, outsider_id]).await;
  if let Err(payload) = outcome {
    std::panic::resume_unwind(payload);
  }
}
