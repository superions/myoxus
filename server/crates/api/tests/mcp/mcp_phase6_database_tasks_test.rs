// SPDX-License-Identifier: AGPL-3.0-or-later
//! End-to-end PostgreSQL + HTTP MCP integration tests for Phase 6 Database
//! operational parity, Workspace Tasks, Recurrence, Reminders, Full 6
//! Assistants, and Copilot `native_read` (`MCP-FC-20`).
//!
//! Covers:
//! - Upgraded `database_query`: ad-hoc `filter`, `filter_tree`, `sort`, and
//!   `schedule_window`
//! - Read projections: `database_row_groups_list`, `database_progress_get`,
//!   `database_activity_list`
//! - Bulk operations & reorder: `database_rows_bulk_update`,
//!   `database_rows_bulk_delete`, `database_rows_bulk_restore`,
//!   `database_row_reorder` (single + batch)
//! - Row content doc lifecycle (`write:databases` + `write:docs` dual scope):
//!   `database_row_content_doc_manage` (`create`, `promote`, `detach`, `attach`)
//! - CSV import preview & apply: `database_csv_import_preview`,
//!   `database_csv_import`
//! - Starter & row templates: `database_starter_templates_list` (`read:templates`),
//!   `database_create_from_template`, `database_row_template_{create,update,delete}`
//! - Workspace Tasks, Projects, Recurrence & Row Reminders:
//!   `project_create`, `workspace_task_create_from_source`, `workspace_tasks_list`,
//!   `workspace_task_move` (dry-run preview + commit),
//!   `task_recurrence_{configure,list,control}`,
//!   `database_row_reminder_{set,list,delete}`
//! - Full 6 Assistants (`database_assistants_list`, `database_assistant_prepare`,
//!   `database_assistant_execute`, `database_assistant_status`,
//!   `database_assistant_stop`) including `task_maintenance` & `document_review`
//! - Copilot `native_read` (`CopilotReadTools` + `call_user_read_tool`) for
//!   `database_list`, `database_get`, `database_query` with workspace isolation
//! - Scope enforcement, live ACL enforcement, and idempotency replay

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use chrono::{Duration, Utc};
use http_body_util::BodyExt;
use myoxus_application::api_key::ApiKeyService;
use myoxus_application::audit::AuditRecorder;
use myoxus_application::document_metadata::DocumentMetadataService;
use myoxus_application::template_registry::TemplateRegistryService;
use myoxus_infrastructure::api_key::SqlxApiKeyStore;
use myoxus_infrastructure::audit::PgAuditLogStore;
use myoxus_infrastructure::auth::SqlxAuthStore;
use myoxus_infrastructure::document_metadata::PgDocumentMetadataRepository;
use myoxus_infrastructure::document_metadata_policy::PgDocumentMetadataPolicyRepository;
use myoxus_infrastructure::document_version::PgDocumentVersionRepository;
use myoxus_infrastructure::template_registry::SqlxTemplateRegistryStore;
use myoxus_mcp::copilot::CopilotReadTools;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

use crate::helpers;

const TEST_ORIGIN: &str = "https://phase6-db-test.myoxus.example";
const TEST_HOST: &str = "phase6-db-test.myoxus.example";

async fn setup_phase6_db_mcp_app() -> (Router, PgPool, Arc<SqlxAuthStore>, myoxus_api::state::ApiState) {
  let (_, pool, auth_store, state) = helpers::setup_app_with_config_override_and_state(|cfg| {
    cfg.server.origin = TEST_ORIGIN.to_string();
    cfg.mcp.enabled = true;
    cfg.template_registry.enabled = true;
    cfg.workspace_automation.enabled = true;
  })
  .await;

  sqlx::query("DELETE FROM app_configs WHERE id = 'template_registry.enabled'")
    .execute(&pool)
    .await
    .ok();

  let template_service = TemplateRegistryService::new(Arc::new(SqlxTemplateRegistryStore::new(pool.clone())))
    .with_materialization(state.doc().clone(), state.storage().clone());
  let doc_metadata_service = DocumentMetadataService::new(Arc::new(PgDocumentMetadataRepository::new(pool.clone())));

  let state = state
    .with_audit_recorder(AuditRecorder::new(Arc::new(PgAuditLogStore::new(pool.clone()))))
    .with_api_key_service(ApiKeyService::new(Arc::new(SqlxApiKeyStore::new(pool.clone()))))
    .with_document_metadata_service(doc_metadata_service)
    .with_document_metadata_policy_repo(Arc::new(PgDocumentMetadataPolicyRepository::new(pool.clone())))
    .with_document_version_repo(Arc::new(PgDocumentVersionRepository::new(pool.clone())))
    .with_template_registry_service(template_service);

  let app = myoxus_api::build_router_for_mcp_integration_tests(state.clone());
  (app, pool, auth_store, state)
}

async fn body_json(resp: axum::response::Response) -> Value {
  let bytes = resp
    .into_body()
    .collect()
    .await
    .expect("collect response body")
    .to_bytes();
  let text = String::from_utf8(bytes.to_vec()).expect("utf8 JSON body");
  serde_json::from_str(&text).unwrap_or_else(|err| panic!("invalid JSON ({err}): {text}"))
}

async fn mcp_tool_call(app: &Router, token: &str, name: &str, arguments: Value) -> Value {
  let resp = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/mcp")
        .header(header::HOST, TEST_HOST)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json, text/event-stream")
        .header("mcp-protocol-version", "2025-11-25")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::from(
          json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": name, "arguments": arguments }
          })
          .to_string(),
        ))
        .expect("build MCP request"),
    )
    .await
    .expect("send MCP request");
  assert_eq!(resp.status(), StatusCode::OK, "HTTP status for MCP tool {name}");
  body_json(resp).await
}

fn structured_ok(envelope: &Value, tool_name: &str) -> Value {
  assert!(
    envelope.get("error").is_none(),
    "{tool_name} returned JSON-RPC protocol error: {envelope}"
  );
  let result = &envelope["result"];
  assert_ne!(
    result.get("isError").and_then(Value::as_bool),
    Some(true),
    "{tool_name} returned tool error: {result}"
  );
  result["structuredContent"].clone()
}

fn assert_is_tool_error(envelope: &Value, tool_name: &str) -> Value {
  let result = &envelope["result"];
  assert_eq!(
    result.get("isError").and_then(Value::as_bool),
    Some(true),
    "expected tool error for {tool_name}, got: {envelope}"
  );
  result["structuredContent"].clone()
}

async fn create_mcp_key(state: &myoxus_api::state::ApiState, user_id: Uuid, scopes: &[&str]) -> (Uuid, String) {
  let (record, plaintext) = state
    .api_key_service()
    .generate(
      user_id,
      format!("phase6-db-test-{}", Uuid::new_v4().simple()),
      scopes.iter().map(|s| s.to_string()).collect(),
      None,
    )
    .await
    .expect("generate test MCP API key");
  (record.id, plaintext)
}

async fn add_member_with_role(pool: &PgPool, workspace_id: Uuid, user_id: Uuid, role: &str) {
  sqlx::query(
    r#"INSERT INTO workspace_memberships (workspace_id, user_id, role, status, joined_at)
       VALUES ($1, $2, $3, 'Accepted', now())
       ON CONFLICT (workspace_id, user_id) DO UPDATE SET role = EXCLUDED.role, status = 'Accepted'"#,
  )
  .bind(workspace_id)
  .bind(user_id)
  .bind(role)
  .execute(pool)
  .await
  .expect("insert workspace member role");
}

fn find_field_id_by_role(db_record: &Value, role_key: &str) -> Uuid {
  let role = db_record["field_roles"]
    .as_array()
    .expect("field_roles array")
    .iter()
    .find(|r| r["roleKey"].as_str() == Some(role_key) || r["role_key"].as_str() == Some(role_key))
    .unwrap_or_else(|| panic!("missing role {role_key} in {db_record}"));
  let id_str = role["fieldId"]
    .as_str()
    .or_else(|| role["field_id"].as_str())
    .expect("fieldId");
  Uuid::parse_str(id_str).expect("valid role field UUID")
}

fn find_field_by_type<'a>(db_record: &'a Value, field_type: &str) -> &'a Value {
  db_record["fields"]
    .as_array()
    .expect("fields array")
    .iter()
    .find(|f| f["field_type"].as_str() == Some(field_type))
    .unwrap_or_else(|| panic!("missing field type {field_type} in {db_record}"))
}

fn find_view_id_by_kind(db_record: &Value, view_kind: &str) -> Uuid {
  let view = db_record["views"]
    .as_array()
    .expect("views array")
    .iter()
    .find(|v| v["view_kind"].as_str() == Some(view_kind))
    .unwrap_or_else(|| panic!("missing view kind {view_kind} in {db_record}"));
  Uuid::parse_str(view["id"].as_str().expect("view id")).expect("valid view UUID")
}

// ─── Test 1: Ad-hoc query, row groups, progress, activity, bulk & reorder ────

#[tokio::test]
async fn inv_mcp_phase6_database_query_filters_groups_progress_activity_and_bulk() {
  let (app, pool, _auth_store, state) = setup_phase6_db_mcp_app().await;

  let owner = helpers::create_user(&pool, &format!("p6-db-own-{}", Uuid::new_v4().simple()), true).await;
  let reader = helpers::create_user(&pool, &format!("p6-db-rdr-{}", Uuid::new_v4().simple()), false).await;
  let outsider = helpers::create_user(&pool, &format!("p6-db-out-{}", Uuid::new_v4().simple()), false).await;
  let workspace_id = helpers::create_workspace(&pool, owner).await;
  helpers::create_workspace_root_doc(&pool, workspace_id, owner).await;
  add_member_with_role(&pool, workspace_id, reader, "Reader").await;

  let (_, owner_token) = create_mcp_key(&state, owner, &["read:databases", "write:databases"]).await;
  let (_, read_only_token) = create_mcp_key(&state, owner, &["read:databases"]).await;
  let (_, reader_write_token) = create_mcp_key(&state, reader, &["read:databases", "write:databases"]).await;
  let (_, outsider_token) = create_mcp_key(&state, outsider, &["read:databases"]).await;

  // 1. Create a Project Database via project_create + test idempotency replay.
  let proj_key = format!("p6-proj-{}", Uuid::new_v4().simple());
  let proj_args = json!({
    "workspace_id": workspace_id,
    "title": "Phase 6 Delivery Project",
    "description": "Operational parity verification",
    "structure_preset": "tasks_only",
    "priority_preset": "threeStep",
    "complexity_preset": "threeStep",
    "default_currency": "EUR",
    "idempotency_key": proj_key,
  });
  let created = structured_ok(
    &mcp_tool_call(&app, &owner_token, "project_create", proj_args.clone()).await,
    "project_create",
  );
  let db_record = &created["database"];
  let db_id = Uuid::parse_str(db_record["database"]["id"].as_str().expect("db id")).expect("uuid");
  assert_eq!(db_record["database"]["profile_kind"], "project");

  let replayed = structured_ok(
    &mcp_tool_call(&app, &owner_token, "project_create", proj_args).await,
    "project_create(replay)",
  );
  assert_eq!(replayed["database"]["database"]["id"], db_record["database"]["id"]);

  // Identify title, status, due, and progress fields from the Project schema.
  let title_field_id = Uuid::parse_str(
    find_field_by_type(db_record, "title")["id"]
      .as_str()
      .expect("title field id"),
  )
  .expect("title uuid");
  let status_field_id = find_field_id_by_role(db_record, "task.status");
  let due_field_id = find_field_id_by_role(db_record, "task.dueDate");
  let status_field = db_record["fields"]
    .as_array()
    .unwrap()
    .iter()
    .find(|f| f["id"].as_str() == Some(&status_field_id.to_string()))
    .expect("status field");
  let status_options = status_field["config"]["options"].as_array().expect("status options");
  let open_opt_id = status_options
    .iter()
    .find(|o| o["group"] == "notStarted" || o["group"] == "active")
    .expect("open option")["id"]
    .as_str()
    .unwrap()
    .to_string();
  let done_opt_id = status_options
    .iter()
    .find(|o| o["group"] == "complete")
    .expect("done option")["id"]
    .as_str()
    .unwrap()
    .to_string();

  let now = Utc::now();
  let t1 = (now + Duration::days(2)).to_rfc3339();
  let t2 = (now + Duration::days(10)).to_rfc3339();
  let t3 = (now + Duration::days(20)).to_rfc3339();

  let mut row_ids = Vec::new();
  for (idx, (title, status, due)) in [
    ("Bravo Task", open_opt_id.as_str(), t1.as_str()),
    ("Alpha Task", done_opt_id.as_str(), t2.as_str()),
    ("Charlie Task", open_opt_id.as_str(), t3.as_str()),
  ]
  .into_iter()
  .enumerate()
  {
    let row = structured_ok(
      &mcp_tool_call(
        &app,
        &owner_token,
        "database_row_create",
        json!({
          "database_id": db_id,
          "title": title,
          "initial_cells": [
            { "field_id": status_field_id, "value": { "kind": "status", "value": status } },
            { "field_id": due_field_id, "value": { "kind": "date_time", "value": { "start": due, "end": null, "allDay": false, "timeZone": "UTC" } } }
          ],
          "idempotency_key": format!("p6-row-create-{idx}-{}", Uuid::new_v4().simple()),
        }),
      )
      .await,
      "database_row_create",
    );
    row_ids.push(Uuid::parse_str(row["row"]["row"]["id"].as_str().unwrap()).unwrap());
  }

  // 2. Upgraded database_query: ad-hoc filter, filter_tree, sort, schedule_window.
  let filtered = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "database_query",
      json!({
        "database_id": db_id,
        "filter": [{
          "fieldId": status_field_id,
          "operator": "is",
          "value": { "kind": "option_id", "value": done_opt_id }
        }]
      }),
    )
    .await,
    "database_query(filter)",
  );
  assert_eq!(filtered["rows"].as_array().unwrap().len(), 1);
  assert_eq!(filtered["rows"][0]["row"]["title"], "Alpha Task");

  let tree_filtered = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "database_query",
      json!({
        "database_id": db_id,
        "filter_tree": {
          "conjunction": "or",
          "rules": [
            { "fieldId": title_field_id, "operator": "contains", "value": { "kind": "text", "value": "Alpha" } },
            { "fieldId": title_field_id, "operator": "contains", "value": { "kind": "text", "value": "Charlie" } }
          ],
          "groups": []
        },
        "sort": [{ "fieldId": title_field_id, "direction": "desc" }]
      }),
    )
    .await,
    "database_query(filter_tree+sort)",
  );
  let tree_rows = tree_filtered["rows"].as_array().unwrap();
  assert_eq!(tree_rows.len(), 2);
  assert_eq!(tree_rows[0]["row"]["title"], "Charlie Task");
  assert_eq!(tree_rows[1]["row"]["title"], "Alpha Task");

  // Mutual exclusion of filter and filter_tree.
  assert_is_tool_error(
    &mcp_tool_call(
      &app,
      &owner_token,
      "database_query",
      json!({
        "database_id": db_id,
        "filter": [{ "fieldId": title_field_id, "operator": "contains", "value": { "kind": "text", "value": "Alpha" } }],
        "filter_tree": { "conjunction": "and", "rules": [], "groups": [] }
      }),
    )
    .await,
    "database_query(filter+filter_tree conflict)",
  );

  // Schedule window narrows to only the row due in ~2 days.
  let windowed = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "database_query",
      json!({
        "database_id": db_id,
        "schedule_window": {
          "fieldId": due_field_id,
          "start": (now + Duration::days(1)).to_rfc3339(),
          "end": (now + Duration::days(5)).to_rfc3339()
        }
      }),
    )
    .await,
    "database_query(schedule_window)",
  );
  assert_eq!(windowed["rows"].as_array().unwrap().len(), 1);
  assert_eq!(windowed["rows"][0]["row"]["title"], "Bravo Task");

  // 3. database_row_groups_list (Kanban view) and database_progress_get (Progress view).
  let kanban_view_id = find_view_id_by_kind(db_record, "kanban");
  let groups = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "database_row_groups_list",
      json!({ "database_id": db_id, "view_id": kanban_view_id }),
    )
    .await,
    "database_row_groups_list",
  );
  assert!(!groups["groups"].as_array().unwrap().is_empty());

  let progress_view_id = find_view_id_by_kind(db_record, "progress");
  let progress = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "database_progress_get",
      json!({ "database_id": db_id, "view_id": progress_view_id }),
    )
    .await,
    "database_progress_get",
  );
  assert_eq!(progress["progress"]["totalCount"], 3);
  assert_eq!(progress["progress"]["completedCount"], 1);
  assert_eq!(progress["progress"]["incompleteCount"], 2);

  // 4. Bulk update + idempotency replay.
  let bulk_upd_key = format!("p6-bulk-upd-{}", Uuid::new_v4().simple());
  let bulk_upd_args = json!({
    "database_id": db_id,
    "patches": [
      { "row_id": row_ids[0], "cells": [{ "field_id": status_field_id, "value": { "kind": "status", "value": done_opt_id } }] },
      { "row_id": row_ids[2], "cells": [{ "field_id": status_field_id, "value": { "kind": "status", "value": done_opt_id } }] }
    ],
    "idempotency_key": bulk_upd_key,
  });
  let bulk_upd = structured_ok(
    &mcp_tool_call(&app, &owner_token, "database_rows_bulk_update", bulk_upd_args.clone()).await,
    "database_rows_bulk_update",
  );
  assert_eq!(bulk_upd["result"]["successCount"], 2);
  assert_eq!(bulk_upd["result"]["transactionCommitted"], true);

  let bulk_upd_replay = structured_ok(
    &mcp_tool_call(&app, &owner_token, "database_rows_bulk_update", bulk_upd_args).await,
    "database_rows_bulk_update(replay)",
  );
  assert_eq!(bulk_upd_replay["result"]["successCount"], 2);

  // 5. Row reorder (single + batch).
  let single_reorder = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "database_row_reorder",
      json!({
        "database_id": db_id,
        "row_id": row_ids[2],
        "position": 0,
        "idempotency_key": format!("p6-reorder-single-{}", Uuid::new_v4().simple()),
      }),
    )
    .await,
    "database_row_reorder(single)",
  );
  assert_eq!(single_reorder["row"]["row"]["position"], 0);

  let batch_reorder = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "database_row_reorder",
      json!({
        "database_id": db_id,
        "positions": [
          { "row_id": row_ids[0], "position": 0 },
          { "row_id": row_ids[1], "position": 1 },
          { "row_id": row_ids[2], "position": 2 }
        ],
        "idempotency_key": format!("p6-reorder-batch-{}", Uuid::new_v4().simple()),
      }),
    )
    .await,
    "database_row_reorder(batch)",
  );
  assert_eq!(batch_reorder["result"]["successCount"], 3);

  // 6. Bulk delete + idempotency replay + bulk restore.
  let del_key = format!("p6-bulk-del-{}", Uuid::new_v4().simple());
  let del_args = json!({
    "database_id": db_id,
    "row_ids": [row_ids[0], row_ids[1]],
    "idempotency_key": del_key,
  });
  let deleted = structured_ok(
    &mcp_tool_call(&app, &owner_token, "database_rows_bulk_delete", del_args.clone()).await,
    "database_rows_bulk_delete",
  );
  assert_eq!(deleted["deleted"], true);
  assert_eq!(deleted["result"]["successCount"], 2);

  // Replay after deletion succeeds cleanly.
  let deleted_replay = structured_ok(
    &mcp_tool_call(&app, &owner_token, "database_rows_bulk_delete", del_args).await,
    "database_rows_bulk_delete(replay)",
  );
  assert_eq!(deleted_replay["deleted"], true);

  let after_del = structured_ok(
    &mcp_tool_call(&app, &owner_token, "database_query", json!({ "database_id": db_id })).await,
    "database_query(after delete)",
  );
  assert_eq!(after_del["rows"].as_array().unwrap().len(), 1);

  let restored = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "database_rows_bulk_restore",
      json!({
        "database_id": db_id,
        "row_ids": [row_ids[0], row_ids[1]],
        "idempotency_key": format!("p6-bulk-restore-{}", Uuid::new_v4().simple()),
      }),
    )
    .await,
    "database_rows_bulk_restore",
  );
  assert_eq!(restored["restored"], true);
  assert_eq!(restored["result"]["successCount"], 2);

  // 7. database_activity_list reflects bulk mutations.
  let activity = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "database_activity_list",
      json!({
        "workspace_id": workspace_id,
        "database_id": db_id,
        "limit": 20
      }),
    )
    .await,
    "database_activity_list",
  );
  assert!(activity["totalCount"].as_i64().unwrap() >= 1);
  assert!(!activity["entries"].as_array().unwrap().is_empty());

  // 8. Scope & live ACL denials.
  assert_is_tool_error(
    &mcp_tool_call(
      &app,
      &read_only_token,
      "database_rows_bulk_delete",
      json!({
        "database_id": db_id,
        "row_ids": [row_ids[0]],
        "idempotency_key": format!("p6-denied-scope-{}", Uuid::new_v4().simple()),
      }),
    )
    .await,
    "database_rows_bulk_delete(read-only scope denied)",
  );
  assert_is_tool_error(
    &mcp_tool_call(
      &app,
      &reader_write_token,
      "database_rows_bulk_delete",
      json!({
        "database_id": db_id,
        "row_ids": [row_ids[0]],
        "idempotency_key": format!("p6-denied-acl-{}", Uuid::new_v4().simple()),
      }),
    )
    .await,
    "database_rows_bulk_delete(reader ACL denied)",
  );
  assert_is_tool_error(
    &mcp_tool_call(
      &app,
      &outsider_token,
      "database_activity_list",
      json!({ "workspace_id": workspace_id }),
    )
    .await,
    "database_activity_list(outsider denied)",
  );

  helpers::cleanup_users(&pool, &[owner, reader, outsider]).await;
}

// ─── Test 2: Row content doc, CSV import, starter templates & row templates ──

#[tokio::test]
async fn inv_mcp_phase6_row_content_doc_csv_starter_and_row_templates() {
  let (app, pool, _auth_store, state) = setup_phase6_db_mcp_app().await;

  let owner = helpers::create_user(&pool, &format!("p6-tpl-own-{}", Uuid::new_v4().simple()), true).await;
  let workspace_id = helpers::create_workspace(&pool, owner).await;
  helpers::create_workspace_root_doc(&pool, workspace_id, owner).await;

  let (_, full_token) = create_mcp_key(
    &state,
    owner,
    &[
      "read:databases",
      "write:databases",
      "read:templates",
      "read:docs",
      "write:docs",
    ],
  )
  .await;
  let (_, db_only_token) = create_mcp_key(&state, owner, &["read:databases", "write:databases"]).await;
  let (_, doc_only_token) = create_mcp_key(&state, owner, &["read:docs", "write:docs"]).await;

  // 1. Starter templates require read:templates.
  assert_is_tool_error(
    &mcp_tool_call(&app, &db_only_token, "database_starter_templates_list", json!({})).await,
    "database_starter_templates_list(missing read:templates)",
  );
  let starters = structured_ok(
    &mcp_tool_call(
      &app,
      &full_token,
      "database_starter_templates_list",
      json!({ "workspace_id": workspace_id }),
    )
    .await,
    "database_starter_templates_list",
  );
  let template_list = starters["templates"].as_array().expect("templates array");
  assert!(!template_list.is_empty(), "shipped starter templates must be present");
  let chosen_template_id = template_list
    .iter()
    .find(|t| t["category"] == "database")
    .unwrap_or(&template_list[0])["id"]
    .as_str()
    .expect("starter template id")
    .to_string();

  // 2. database_create_from_template + replay.
  let from_tpl_key = format!("p6-from-tpl-{}", Uuid::new_v4().simple());
  let from_tpl_args = json!({
    "workspace_id": workspace_id,
    "template_id": chosen_template_id,
    "title": "Template Materialized DB",
    "include_sample_rows": false,
    "idempotency_key": from_tpl_key,
  });
  let created_tpl_db = structured_ok(
    &mcp_tool_call(
      &app,
      &full_token,
      "database_create_from_template",
      from_tpl_args.clone(),
    )
    .await,
    "database_create_from_template",
  );
  let tpl_db_id = Uuid::parse_str(created_tpl_db["database"]["database"]["id"].as_str().unwrap()).unwrap();
  let created_tpl_db_replay = structured_ok(
    &mcp_tool_call(&app, &full_token, "database_create_from_template", from_tpl_args).await,
    "database_create_from_template(replay)",
  );
  assert_eq!(
    created_tpl_db_replay["database"]["database"]["id"],
    created_tpl_db["database"]["database"]["id"]
  );

  // 3. CSV import preview & apply.
  let csv_payload = "Title,Points\nFirst Item,10\nSecond Item,25\n";
  let csv_preview = structured_ok(
    &mcp_tool_call(
      &app,
      &full_token,
      "database_csv_import_preview",
      json!({
        "workspace_id": workspace_id,
        "database_title": "Imported CSV DB",
        "content_text": csv_payload,
      }),
    )
    .await,
    "database_csv_import_preview",
  );
  assert_eq!(csv_preview["preview"]["rowCount"], 2);
  assert_eq!(csv_preview["preview"]["errors"].as_array().unwrap().len(), 0);

  let csv_imp_key = format!("p6-csv-imp-{}", Uuid::new_v4().simple());
  let csv_imp_args = json!({
    "workspace_id": workspace_id,
    "database_title": "Imported CSV DB",
    "content_text": csv_payload,
    "idempotency_key": csv_imp_key,
  });
  let csv_imp = structured_ok(
    &mcp_tool_call(&app, &full_token, "database_csv_import", csv_imp_args.clone()).await,
    "database_csv_import",
  );
  assert_eq!(csv_imp["result"]["createdRowCount"], 2);
  let csv_imp_replay = structured_ok(
    &mcp_tool_call(&app, &full_token, "database_csv_import", csv_imp_args).await,
    "database_csv_import(replay)",
  );
  assert_eq!(
    csv_imp_replay["result"]["database"]["database"]["id"],
    csv_imp["result"]["database"]["database"]["id"]
  );

  // 4. Row content doc manage: dual scope + create -> promote -> detach -> attach.
  let row_res = structured_ok(
    &mcp_tool_call(
      &app,
      &full_token,
      "database_row_create",
      json!({
        "database_id": tpl_db_id,
        "title": "Row With Body Doc",
        "idempotency_key": format!("p6-body-row-{}", Uuid::new_v4().simple()),
      }),
    )
    .await,
    "database_row_create",
  );
  let row_id = Uuid::parse_str(row_res["row"]["row"]["id"].as_str().unwrap()).unwrap();
  let mut rev = row_res["row"]["row"]["edit_revision"].as_i64().unwrap();

  // Dual scope denials: missing write:docs or missing write:databases.
  assert_is_tool_error(
    &mcp_tool_call(
      &app,
      &db_only_token,
      "database_row_content_doc_manage",
      json!({
        "database_id": tpl_db_id,
        "row_id": row_id,
        "action": "create",
        "expected_edit_revision": rev,
        "idempotency_key": format!("p6-doc-noscope1-{}", Uuid::new_v4().simple()),
      }),
    )
    .await,
    "database_row_content_doc_manage(missing write:docs)",
  );
  assert_is_tool_error(
    &mcp_tool_call(
      &app,
      &doc_only_token,
      "database_row_content_doc_manage",
      json!({
        "database_id": tpl_db_id,
        "row_id": row_id,
        "action": "create",
        "expected_edit_revision": rev,
        "idempotency_key": format!("p6-doc-noscope2-{}", Uuid::new_v4().simple()),
      }),
    )
    .await,
    "database_row_content_doc_manage(missing write:databases)",
  );

  let create_body_key = format!("p6-body-create-{}", Uuid::new_v4().simple());
  let create_body_args = json!({
    "database_id": tpl_db_id,
    "row_id": row_id,
    "action": "create",
    "expected_edit_revision": rev,
    "idempotency_key": create_body_key,
  });
  let created_body = structured_ok(
    &mcp_tool_call(
      &app,
      &full_token,
      "database_row_content_doc_manage",
      create_body_args.clone(),
    )
    .await,
    "database_row_content_doc_manage(create)",
  );
  assert_eq!(created_body["ownsContentDoc"], true);
  assert!(created_body["contentExternalId"].as_str().is_some());
  rev = created_body["row"]["row"]["edit_revision"].as_i64().unwrap();

  let created_body_replay = structured_ok(
    &mcp_tool_call(&app, &full_token, "database_row_content_doc_manage", create_body_args).await,
    "database_row_content_doc_manage(create replay)",
  );
  assert_eq!(
    created_body_replay["contentExternalId"],
    created_body["contentExternalId"]
  );

  let promoted = structured_ok(
    &mcp_tool_call(
      &app,
      &full_token,
      "database_row_content_doc_manage",
      json!({
        "database_id": tpl_db_id,
        "row_id": row_id,
        "action": "promote",
        "expected_edit_revision": rev,
        "idempotency_key": format!("p6-body-promote-{}", Uuid::new_v4().simple()),
      }),
    )
    .await,
    "database_row_content_doc_manage(promote)",
  );
  assert_eq!(promoted["ownsContentDoc"], false);
  assert_eq!(promoted["contentExternalId"], created_body["contentExternalId"]);
  rev = promoted["row"]["row"]["edit_revision"].as_i64().unwrap();

  let detached = structured_ok(
    &mcp_tool_call(
      &app,
      &full_token,
      "database_row_content_doc_manage",
      json!({
        "database_id": tpl_db_id,
        "row_id": row_id,
        "action": "detach",
        "expected_edit_revision": rev,
        "idempotency_key": format!("p6-body-detach-{}", Uuid::new_v4().simple()),
      }),
    )
    .await,
    "database_row_content_doc_manage(detach)",
  );
  assert!(detached["contentExternalId"].is_null());
  rev = detached["row"]["row"]["edit_revision"].as_i64().unwrap();

  let standalone_page = structured_ok(
    &mcp_tool_call(
      &app,
      &full_token,
      "create_page",
      json!({
        "workspace_id": workspace_id,
        "title": "Attachable Page",
        "content_markdown": "# Attachable\n\nBody text.",
      }),
    )
    .await,
    "create_page(attachable)",
  );
  let page_ext_id = standalone_page["externalId"].as_str().unwrap().to_string();

  let attached = structured_ok(
    &mcp_tool_call(
      &app,
      &full_token,
      "database_row_content_doc_manage",
      json!({
        "database_id": tpl_db_id,
        "row_id": row_id,
        "action": "attach",
        "external_id": page_ext_id,
        "expected_edit_revision": rev,
        "idempotency_key": format!("p6-body-attach-{}", Uuid::new_v4().simple()),
      }),
    )
    .await,
    "database_row_content_doc_manage(attach)",
  );
  assert_eq!(attached["ownsContentDoc"], false);
  assert_eq!(attached["contentExternalId"], page_ext_id);

  // 5. Row templates create / update / delete + replay.
  let catalog_entry_id = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO template_catalog_entries(id,slug,title,source,builder_version,category) VALUES($1,$2,'Phase 6 Cell-Only Row Template','builtin',1,'database-row-template')",
  )
  .bind(catalog_entry_id)
  .bind(format!("p6-cell-only-{}", catalog_entry_id.simple()))
  .execute(&pool)
  .await
  .expect("seed cell-only catalog entry");

  let rt_created = structured_ok(
    &mcp_tool_call(
      &app,
      &full_token,
      "database_row_template_create",
      json!({
        "database_id": tpl_db_id,
        "template_id": catalog_entry_id,
        "name": "Standard Entry",
        "description": "Initial description",
        "enabled": true,
        "is_default": false,
        "idempotency_key": format!("p6-rt-create-{}", Uuid::new_v4().simple()),
      }),
    )
    .await,
    "database_row_template_create",
  );
  let rt_id = Uuid::parse_str(rt_created["binding"]["rowTemplate"]["id"].as_str().unwrap()).unwrap();
  let rt_rev = rt_created["binding"]["rowTemplate"]["editRevision"].as_i64().unwrap();

  let rt_updated = structured_ok(
    &mcp_tool_call(
      &app,
      &full_token,
      "database_row_template_update",
      json!({
        "database_id": tpl_db_id,
        "row_template_id": rt_id,
        "expected_edit_revision": rt_rev,
        "name": "Updated Entry",
        "description": null,
        "is_default": true,
        "idempotency_key": format!("p6-rt-update-{}", Uuid::new_v4().simple()),
      }),
    )
    .await,
    "database_row_template_update",
  );
  assert_eq!(rt_updated["binding"]["rowTemplate"]["name"], "Updated Entry");
  assert!(rt_updated["binding"]["rowTemplate"]["description"].is_null());
  assert_eq!(rt_updated["binding"]["rowTemplate"]["isDefault"], true);
  let rt_rev2 = rt_updated["binding"]["rowTemplate"]["editRevision"].as_i64().unwrap();

  let rt_del_key = format!("p6-rt-del-{}", Uuid::new_v4().simple());
  let rt_del_args = json!({
    "database_id": tpl_db_id,
    "row_template_id": rt_id,
    "expected_edit_revision": rt_rev2,
    "idempotency_key": rt_del_key,
  });
  let rt_deleted = structured_ok(
    &mcp_tool_call(&app, &full_token, "database_row_template_delete", rt_del_args.clone()).await,
    "database_row_template_delete",
  );
  assert_eq!(rt_deleted["deleted"], true);
  // Idempotent replay succeeds even after deletion.
  let rt_deleted_replay = structured_ok(
    &mcp_tool_call(&app, &full_token, "database_row_template_delete", rt_del_args).await,
    "database_row_template_delete(replay)",
  );
  assert_eq!(rt_deleted_replay["deleted"], true);

  sqlx::query("DELETE FROM template_catalog_entries WHERE id = $1")
    .bind(catalog_entry_id)
    .execute(&pool)
    .await
    .ok();
  helpers::cleanup_users(&pool, &[owner]).await;
}

// ─── Test 3: Workspace Tasks, Recurrence, Reminders, 6 Assistants & Copilot ─

#[tokio::test]
async fn inv_mcp_phase6_workspace_tasks_recurrence_reminders_assistants_and_copilot() {
  let (app, pool, _auth_store, state) = setup_phase6_db_mcp_app().await;

  let owner = helpers::create_user(&pool, &format!("p6-tsk-own-{}", Uuid::new_v4().simple()), true).await;
  let outsider = helpers::create_user(&pool, &format!("p6-tsk-out-{}", Uuid::new_v4().simple()), false).await;
  let workspace_id = helpers::create_workspace(&pool, owner).await;
  helpers::create_workspace_root_doc(&pool, workspace_id, owner).await;
  let other_workspace_id = helpers::create_workspace(&pool, owner).await;
  helpers::create_workspace_root_doc(&pool, other_workspace_id, owner).await;

  let (_, token) = create_mcp_key(
    &state,
    owner,
    &["read:databases", "write:databases", "read:docs", "write:docs"],
  )
  .await;

  // Discover the canonical Workspace Tasks system database via workspace_tasks_list
  // (defaultDestination) and create a managed Project Database (target) + a source page.
  let initial_tasks = structured_ok(
    &mcp_tool_call(
      &app,
      &token,
      "workspace_tasks_list",
      json!({ "workspace_id": workspace_id, "scope": "all", "lifecycle": "open" }),
    )
    .await,
    "workspace_tasks_list(discover defaultDestination)",
  );
  let default_dest = initial_tasks["defaultDestination"]
    .as_object()
    .expect("canonical workspace_tasks defaultDestination");
  let db_a_id = Uuid::parse_str(default_dest["databaseId"].as_str().unwrap()).unwrap();
  let db_a_schema_rev = default_dest["schemaRevision"].as_i64().unwrap();
  let proj_b = structured_ok(
    &mcp_tool_call(
      &app,
      &token,
      "project_create",
      json!({
        "workspace_id": workspace_id,
        "title": "Project Beta",
        "structure_preset": "tasks_only",
        "idempotency_key": format!("p6-pb-{}", Uuid::new_v4().simple()),
      }),
    )
    .await,
    "project_create(B)",
  );
  let db_b_id = Uuid::parse_str(proj_b["database"]["database"]["id"].as_str().unwrap()).unwrap();
  let db_b_rev = proj_b["database"]["database"]["edit_revision"].as_i64().unwrap();
  let db_b_schema_rev = proj_b["database"]["database"]["managed_installation"]["schemaRevision"]
    .as_i64()
    .unwrap_or(1);

  let source_page = structured_ok(
    &mcp_tool_call(
      &app,
      &token,
      "create_page",
      json!({
        "workspace_id": workspace_id,
        "title": "Spec For Capture & Review",
        "content_markdown": "# Spec\n\nFollow-up action item.",
      }),
    )
    .await,
    "create_page(source)",
  );
  let source_ext_id = source_page["externalId"].as_str().unwrap().to_string();

  // 1. workspace_task_create_from_source + replay.
  let capture_req_id = Uuid::new_v4();
  let capture_key = format!("p6-capture-{}", Uuid::new_v4().simple());
  let capture_args = json!({
    "workspace_id": workspace_id,
    "database_id": db_a_id,
    "request_id": capture_req_id,
    "source_external_id": source_ext_id,
    "block_id": "blk-1",
    "title": "Captured Follow-Up Task",
    "idempotency_key": capture_key,
  });
  let captured = structured_ok(
    &mcp_tool_call(&app, &token, "workspace_task_create_from_source", capture_args.clone()).await,
    "workspace_task_create_from_source",
  );
  let captured_row_id = Uuid::parse_str(captured["rowId"].as_str().unwrap()).unwrap();
  let captured_rev = captured["editRevision"].as_i64().unwrap();
  assert_eq!(captured["source"]["externalId"], source_ext_id);

  let captured_replay = structured_ok(
    &mcp_tool_call(&app, &token, "workspace_task_create_from_source", capture_args).await,
    "workspace_task_create_from_source(replay)",
  );
  assert_eq!(captured_replay["rowId"], captured["rowId"]);

  // 2. workspace_tasks_list includes captured task.
  let tasks_list = structured_ok(
    &mcp_tool_call(
      &app,
      &token,
      "workspace_tasks_list",
      json!({
        "workspace_id": workspace_id,
        "scope": "all",
        "lifecycle": "open",
        "sort": "due"
      }),
    )
    .await,
    "workspace_tasks_list",
  );
  assert!(
    tasks_list["tasks"]
      .as_array()
      .unwrap()
      .iter()
      .any(|t| t["rowId"].as_str() == Some(&captured_row_id.to_string())),
    "captured task should appear in workspace_tasks_list"
  );

  // 3. workspace_task_move (dry_run preview, then commit).
  // `workspace_tasks_list` already returns the fresh `defaultDestination.editRevision`.
  let db_a_rev = tasks_list["defaultDestination"]["editRevision"].as_i64().unwrap();
  let captured_cell_revs: serde_json::Map<String, Value> = captured["row"]["cell_revisions"]
    .as_array()
    .expect("captured row cell_revisions")
    .iter()
    .map(|cr| {
      (
        cr["fieldId"].as_str().expect("fieldId").to_string(),
        json!(cr["editRevision"].as_i64().expect("editRevision")),
      )
    })
    .collect();
  let move_preview = structured_ok(
    &mcp_tool_call(
      &app,
      &token,
      "workspace_task_move",
      json!({
        "workspace_id": workspace_id,
        "source_database_id": db_a_id,
        "target_database_id": db_b_id,
        "source_edit_revision": db_a_rev,
        "target_edit_revision": db_b_rev,
        "source_schema_revision": db_a_schema_rev,
        "target_schema_revision": db_b_schema_rev,
        "selection": [{
          "row_id": captured_row_id,
          "expected_edit_revision": captured_rev,
          "cell_revisions": captured_cell_revs,
        }],
        "dry_run": true,
        "idempotency_key": format!("p6-move-preview-{}", Uuid::new_v4().simple()),
      }),
    )
    .await,
    "workspace_task_move(dry_run)",
  );
  assert_eq!(move_preview["dryRun"], true);
  assert_eq!(
    move_preview["preview"]["eligible"], true,
    "unexpected move preview ineligibility: {move_preview}"
  );

  let moved = structured_ok(
    &mcp_tool_call(
      &app,
      &token,
      "workspace_task_move",
      json!({
        "workspace_id": workspace_id,
        "source_database_id": db_a_id,
        "target_database_id": db_b_id,
        "source_edit_revision": db_a_rev,
        "target_edit_revision": db_b_rev,
        "source_schema_revision": db_a_schema_rev,
        "target_schema_revision": db_b_schema_rev,
        "selection": [{
          "row_id": captured_row_id,
          "expected_edit_revision": captured_rev,
          "cell_revisions": captured_cell_revs,
        }],
        "dry_run": false,
        "idempotency_key": format!("p6-move-commit-{}", Uuid::new_v4().simple()),
      }),
    )
    .await,
    "workspace_task_move(commit)",
  );
  assert_eq!(moved["dryRun"], false);
  assert_eq!(moved["result"]["targetDatabaseId"], db_b_id.to_string());
  let moved_row_rev = moved["result"]["rows"][0]["row"]["edit_revision"].as_i64().unwrap();

  // 4. Task Recurrence: configure -> list -> pause -> resume -> end.
  let future_date = (Utc::now() + Duration::days(3)).format("%Y-%m-%d").to_string();
  let rec_cfg_key = format!("p6-rec-cfg-{}", Uuid::new_v4().simple());
  let rec_cfg_args = json!({
    "workspace_id": workspace_id,
    "database_id": db_b_id,
    "row_id": captured_row_id,
    "expected_row_revision": moved_row_rev,
    "expected_due_revision": 0,
    "rule": {
      "mode": "fixed",
      "zone": "UTC",
      "interval": 1,
      "frequency": "daily",
      "start": { "date": future_date }
    },
    "recipe": {
      "database_id": db_b_id,
      "title": "Daily Standup Follow-Up",
      "description_plain_text": "Check progress notes",
      "assignees": [owner]
    },
    "idempotency_key": rec_cfg_key,
  });
  let configured = structured_ok(
    &mcp_tool_call(&app, &token, "task_recurrence_configure", rec_cfg_args.clone()).await,
    "task_recurrence_configure",
  );
  let series_id = Uuid::parse_str(configured["series"]["id"].as_str().unwrap()).unwrap();
  let mut series_rev = configured["series"]["revision"].as_i64().unwrap();
  assert_eq!(configured["series"]["lifecycle"], "active");

  let configured_replay = structured_ok(
    &mcp_tool_call(&app, &token, "task_recurrence_configure", rec_cfg_args).await,
    "task_recurrence_configure(replay)",
  );
  assert_eq!(configured_replay["series"]["id"], configured["series"]["id"]);

  let rec_list = structured_ok(
    &mcp_tool_call(
      &app,
      &token,
      "task_recurrence_list",
      json!({ "workspace_id": workspace_id, "row_id": captured_row_id }),
    )
    .await,
    "task_recurrence_list(by row_id)",
  );
  assert_eq!(rec_list["series"].as_array().unwrap().len(), 1);
  assert_eq!(rec_list["series"][0]["id"], series_id.to_string());

  let paused = structured_ok(
    &mcp_tool_call(
      &app,
      &token,
      "task_recurrence_control",
      json!({
        "workspace_id": workspace_id,
        "series_id": series_id,
        "expected_revision": series_rev,
        "action": "pause",
        "idempotency_key": format!("p6-rec-pause-{}", Uuid::new_v4().simple()),
      }),
    )
    .await,
    "task_recurrence_control(pause)",
  );
  assert_eq!(paused["series"]["lifecycle"], "paused");
  series_rev = paused["series"]["revision"].as_i64().unwrap();

  let resumed = structured_ok(
    &mcp_tool_call(
      &app,
      &token,
      "task_recurrence_control",
      json!({
        "workspace_id": workspace_id,
        "series_id": series_id,
        "expected_revision": series_rev,
        "action": "resume",
        "idempotency_key": format!("p6-rec-resume-{}", Uuid::new_v4().simple()),
      }),
    )
    .await,
    "task_recurrence_control(resume)",
  );
  assert_eq!(resumed["series"]["lifecycle"], "active");
  series_rev = resumed["series"]["revision"].as_i64().unwrap();

  let ended = structured_ok(
    &mcp_tool_call(
      &app,
      &token,
      "task_recurrence_control",
      json!({
        "workspace_id": workspace_id,
        "series_id": series_id,
        "expected_revision": series_rev,
        "action": "end",
        "idempotency_key": format!("p6-rec-end-{}", Uuid::new_v4().simple()),
      }),
    )
    .await,
    "task_recurrence_control(end)",
  );
  assert_eq!(ended["series"]["lifecycle"], "ended");

  // 5. Row Reminders on Project Beta's native `task.dueDate` DateTime field (allowReminders=true).
  let reminder_field_id = find_field_id_by_role(&proj_b["database"], "task.dueDate");
  let future_ts = (Utc::now() + Duration::days(5)).to_rfc3339();
  structured_ok(
    &mcp_tool_call(
      &app,
      &token,
      "database_cell_update",
      json!({
        "database_id": db_b_id,
        "row_id": captured_row_id,
        "field_id": reminder_field_id,
        "value": { "kind": "date_time", "value": { "start": future_ts, "end": null, "allDay": false, "timeZone": "UTC" } },
        "idempotency_key": format!("p6-rem-cell-{}", Uuid::new_v4().simple()),
      }),
    )
    .await,
    "database_cell_update(future reminder date)",
  );

  let rem_set_key = format!("p6-rem-set-{}", Uuid::new_v4().simple());
  let rem_set_args = json!({
    "database_id": db_b_id,
    "row_id": captured_row_id,
    "field_id": reminder_field_id,
    "offset_minutes": 30,
    "idempotency_key": rem_set_key,
  });
  let rem_set = structured_ok(
    &mcp_tool_call(&app, &token, "database_row_reminder_set", rem_set_args.clone()).await,
    "database_row_reminder_set",
  );
  let reminder_id = Uuid::parse_str(rem_set["reminder"]["id"].as_str().unwrap()).unwrap();
  assert_eq!(rem_set["reminder"]["offsetMinutes"], 30);

  let rem_set_replay = structured_ok(
    &mcp_tool_call(&app, &token, "database_row_reminder_set", rem_set_args).await,
    "database_row_reminder_set(replay)",
  );
  assert_eq!(rem_set_replay["reminder"]["id"], rem_set["reminder"]["id"]);

  let rem_list = structured_ok(
    &mcp_tool_call(
      &app,
      &token,
      "database_row_reminder_list",
      json!({
        "database_id": db_b_id,
        "row_id": captured_row_id,
        "field_id": reminder_field_id,
      }),
    )
    .await,
    "database_row_reminder_list",
  );
  assert_eq!(rem_list["reminders"].as_array().unwrap().len(), 1);

  let rem_del_key = format!("p6-rem-del-{}", Uuid::new_v4().simple());
  let rem_del_args = json!({
    "database_id": db_b_id,
    "reminder_id": reminder_id,
    "idempotency_key": rem_del_key,
  });
  let rem_del = structured_ok(
    &mcp_tool_call(&app, &token, "database_row_reminder_delete", rem_del_args.clone()).await,
    "database_row_reminder_delete",
  );
  assert_eq!(rem_del["deleted"], true);
  let rem_del_replay = structured_ok(
    &mcp_tool_call(&app, &token, "database_row_reminder_delete", rem_del_args).await,
    "database_row_reminder_delete(replay)",
  );
  assert_eq!(rem_del_replay["deleted"], true);

  let rem_list_after = structured_ok(
    &mcp_tool_call(
      &app,
      &token,
      "database_row_reminder_list",
      json!({
        "database_id": db_b_id,
        "row_id": captured_row_id,
        "field_id": reminder_field_id,
      }),
    )
    .await,
    "database_row_reminder_list(after delete)",
  );
  assert_eq!(rem_list_after["reminders"].as_array().unwrap().len(), 0);

  // 6. Full 6 Assistants: list all -> prepare & status on non-ProjectCreation assistant.
  let all_assistants = structured_ok(
    &mcp_tool_call(
      &app,
      &token,
      "database_assistants_list",
      json!({ "workspace_id": workspace_id, "assistant_kind": "all" }),
    )
    .await,
    "database_assistants_list(all)",
  );
  let pkgs = all_assistants["packages"].as_array().expect("packages array");
  let present_kinds: std::collections::BTreeSet<&str> =
    pkgs.iter().filter_map(|p| p["assistantKind"].as_str()).collect();
  assert!(
    present_kinds.contains("project_creation"),
    "project_creation assistant should be listed; got {present_kinds:?}"
  );
  assert!(
    present_kinds.contains("task_maintenance") || present_kinds.contains("document_review"),
    "non-ProjectCreation assistants should be listed; got {present_kinds:?}"
  );

  if let Some(maint_pkg) = pkgs.iter().find(|p| p["assistantKind"] == "task_maintenance") {
    let maint_prepared = structured_ok(
      &mcp_tool_call(
        &app,
        &token,
        "database_assistant_prepare",
        json!({
          "workspace_id": workspace_id,
          "assistant_kind": "task_maintenance",
          "target": { "database_id": db_b_id },
          "identity": maint_pkg["identity"],
          "answers": {
            "tasks": {
              "kind": "taskReferences",
              "value": [{ "databaseId": db_b_id, "rowId": captured_row_id }]
            }
          },
          "locale": "en",
          "client_version": 1
        }),
      )
      .await,
      "database_assistant_prepare(task_maintenance)",
    );
    assert_eq!(maint_prepared["assistantKind"], "task_maintenance");
    let plan_digest = maint_prepared["planDigest"].as_str().expect("planDigest").to_string();

    if maint_prepared["plan"]["executionAvailable"].as_bool() == Some(true) {
      let maint_req_id = Uuid::new_v4();
      let started = structured_ok(
        &mcp_tool_call(
          &app,
          &token,
          "database_assistant_execute",
          json!({
            "workspace_id": workspace_id,
            "assistant_kind": "task_maintenance",
            "action": "start",
            "target": { "database_id": db_b_id },
            "request_id": maint_req_id,
            "identity": maint_pkg["identity"],
            "answers": {
              "tasks": {
                "kind": "taskReferences",
                "value": [{ "databaseId": db_b_id, "rowId": captured_row_id }]
              }
            },
            "locale": "en",
            "client_version": 1,
            "plan_digest": plan_digest,
            "idempotency_key": format!("p6-maint-start-{}", Uuid::new_v4().simple()),
          }),
        )
        .await,
        "database_assistant_execute(task_maintenance start)",
      );
      assert_eq!(started["assistantKind"], "task_maintenance");

      let status = structured_ok(
        &mcp_tool_call(
          &app,
          &token,
          "database_assistant_status",
          json!({
            "workspace_id": workspace_id,
            "assistant_kind": "task_maintenance",
            "request_id": maint_req_id,
          }),
        )
        .await,
        "database_assistant_status(task_maintenance)",
      );
      assert_eq!(status["setup"]["assistantKind"], "task_maintenance");
      assert_eq!(status["setup"]["requestId"], maint_req_id.to_string());
    }
  }

  // Also test document_review preflight, prepare, start, and list (DRV10-03).
  if let Some(review_pkg) = pkgs.iter().find(|p| p["assistantKind"] == "document_review") {
    let doc_id = helpers::create_doc(&pool, workspace_id, owner).await;
    let doc_external_id: String = sqlx::query_scalar("SELECT external_id FROM docs WHERE id = $1")
      .bind(doc_id)
      .fetch_one(&pool)
      .await
      .expect("doc external_id");
    let preflight = structured_ok(
      &mcp_tool_call(
        &app,
        &token,
        "document_review_preflight",
        json!({
          "workspace_id": workspace_id,
          "external_id": doc_external_id,
          "reviewer_id": owner
        }),
      )
      .await,
      "document_review_preflight",
    );
    assert_eq!(preflight["reviewerCanRead"], true);
    assert_eq!(preflight["reviewerCanDecide"], true);
    assert!(preflight["activeReviewRunId"].is_null());

    // Scope & ACL enforcement on document_review_preflight.
    let (_, db_only_token) = create_mcp_key(&state, owner, &["read:databases"]).await;
    assert_is_tool_error(
      &mcp_tool_call(
        &app,
        &db_only_token,
        "document_review_preflight",
        json!({ "workspace_id": workspace_id, "external_id": doc_external_id }),
      )
      .await,
      "document_review_preflight(missing read:docs scope)",
    );
    let (_, outsider_docs_token) = create_mcp_key(&state, outsider, &["read:docs", "read:databases"]).await;
    assert_is_tool_error(
      &mcp_tool_call(
        &app,
        &outsider_docs_token,
        "document_review_preflight",
        json!({ "workspace_id": workspace_id, "external_id": doc_external_id }),
      )
      .await,
      "document_review_preflight(outsider)",
    );

    let deadline = (Utc::now() + Duration::days(7)).to_rfc3339();
    let review_answers = json!({
      "document": { "kind": "document", "value": doc_id },
      "reviewer": { "kind": "members", "value": [owner] },
      "destination": { "kind": "databaseDestination", "value": db_b_id },
      "title": { "kind": "text", "value": "Review Spec Document" },
      "deadline": { "kind": "dateTime", "value": { "start": deadline, "end": null, "allDay": false, "timeZone": "UTC" } },
      "note": { "kind": "text", "value": "Check section 3" },
      "createHandoverTask": { "kind": "boolean", "value": false }
    });
    let review_prepared = structured_ok(
      &mcp_tool_call(
        &app,
        &token,
        "database_assistant_prepare",
        json!({
          "workspace_id": workspace_id,
          "assistant_kind": "document_review",
          "target": { "database_id": db_b_id },
          "identity": review_pkg["identity"],
          "answers": review_answers,
          "locale": "en",
          "client_version": 1
        }),
      )
      .await,
      "database_assistant_prepare(document_review)",
    );
    assert_eq!(review_prepared["assistantKind"], "document_review");
    assert_eq!(review_prepared["plan"]["title"], "Review Spec Document");
    assert_eq!(review_prepared["plan"]["note"], "Check section 3");
    assert_eq!(review_prepared["plan"]["createHandoverTask"], false);

    let review_req_id = Uuid::new_v4();
    let started = structured_ok(
      &mcp_tool_call(
        &app,
        &token,
        "database_assistant_execute",
        json!({
          "workspace_id": workspace_id,
          "assistant_kind": "document_review",
          "action": "start",
          "target": { "database_id": db_b_id },
          "request_id": review_req_id,
          "identity": review_pkg["identity"],
          "answers": review_answers,
          "locale": "en",
          "client_version": 1,
          "plan_digest": review_prepared["planDigest"],
          "idempotency_key": format!("p6-doc-rev-start-{}", Uuid::new_v4().simple())
        }),
      )
      .await,
      "database_assistant_execute(document_review/start)",
    );
    assert_eq!(started["assistantKind"], "document_review");
    let run_id = started["result"]["run"]["id"].as_str().expect("review run id");
    assert_eq!(started["result"]["reviewState"], "pending");
    assert_eq!(started["result"]["note"], "Check section 3");
    assert_eq!(started["result"]["createHandoverTask"], false);

    // document_review_list: single-document via external_id and workspace-wide role=all.
    let by_doc = structured_ok(
      &mcp_tool_call(
        &app,
        &token,
        "document_review_list",
        json!({
          "workspace_id": workspace_id,
          "external_id": doc_external_id,
          "limit": 10,
          "offset": 0
        }),
      )
      .await,
      "document_review_list(by external_id)",
    );
    assert_eq!(by_doc["totalCount"], 1);
    assert_eq!(by_doc["activeReview"]["run"]["id"], run_id);
    assert_eq!(by_doc["items"][0]["reviewState"], "pending");

    let by_ws = structured_ok(
      &mcp_tool_call(
        &app,
        &token,
        "document_review_list",
        json!({
          "workspace_id": workspace_id,
          "role": "all",
          "states": ["pending"],
          "limit": 10,
          "offset": 0
        }),
      )
      .await,
      "document_review_list(role=all)",
    );
    assert_eq!(by_ws["totalCount"], 1);
    assert_eq!(by_ws["items"][0]["run"]["id"], run_id);

    // document_review_list with external_id enforces dual read:docs scope & rejects conflicting filters.
    assert_is_tool_error(
      &mcp_tool_call(
        &app,
        &db_only_token,
        "document_review_list",
        json!({ "workspace_id": workspace_id, "external_id": doc_external_id }),
      )
      .await,
      "document_review_list(external_id missing read:docs)",
    );
    assert_is_tool_error(
      &mcp_tool_call(
        &app,
        &token,
        "document_review_list",
        json!({ "workspace_id": workspace_id, "external_id": doc_external_id, "role": "all" }),
      )
      .await,
      "document_review_list(external_id with role filter)",
    );

    // Non-member cannot list document reviews.
    assert_is_tool_error(
      &mcp_tool_call(
        &app,
        &outsider_docs_token,
        "document_review_list",
        json!({ "workspace_id": workspace_id, "role": "assigned_to_me" }),
      )
      .await,
      "document_review_list(outsider)",
    );

    sqlx::query("DELETE FROM sayiir_workflow_snapshots WHERE instance_id = $1")
      .bind(run_id)
      .execute(&pool)
      .await
      .ok();
  }

  // 7. Copilot native_read: database_list, database_get, database_query + isolation.
  let tool_state = myoxus_api::build_mcp_tool_state_for_integration_tests(state.clone());
  let copilot = CopilotReadTools::new(tool_state.clone(), owner, workspace_id);
  let copilot_tool_names: std::collections::BTreeSet<String> =
    copilot.definitions().into_iter().map(|d| d.name).collect();
  for required_native in ["database_list", "database_get", "database_query"] {
    assert!(
      copilot_tool_names.contains(required_native),
      "CopilotReadTools must expose {required_native}; got {copilot_tool_names:?}"
    );
  }

  let copilot_list = myoxus_mcp::tools::call_user_read_tool(
    "database_list",
    &json!({ "workspace_id": workspace_id }),
    owner,
    &tool_state,
  )
  .await
  .expect("copilot database_list");
  assert!(
    copilot_list["databases"]
      .as_array()
      .unwrap()
      .iter()
      .any(|d| d["id"].as_str() == Some(&db_b_id.to_string()))
  );

  let copilot_get = myoxus_mcp::tools::call_user_read_tool(
    "database_get",
    &json!({ "workspace_id": workspace_id, "database_id": db_b_id }),
    owner,
    &tool_state,
  )
  .await
  .expect("copilot database_get");
  assert_eq!(copilot_get["database"]["database"]["id"], db_b_id.to_string());

  let db_b_table_view_id = find_view_id_by_kind(&proj_b["database"], "table");
  let copilot_query = myoxus_mcp::tools::call_user_read_tool(
    "database_query",
    &json!({
      "workspace_id": workspace_id,
      "database_id": db_b_id,
      "view_id": db_b_table_view_id,
      "search": "Captured"
    }),
    owner,
    &tool_state,
  )
  .await
  .expect("copilot database_query");
  assert_eq!(copilot_query["rows"].as_array().unwrap().len(), 1);

  // Cross-workspace isolation in Copilot native_read.
  let cross_ws_get = myoxus_mcp::tools::call_user_read_tool(
    "database_get",
    &json!({ "workspace_id": other_workspace_id, "database_id": db_b_id }),
    owner,
    &tool_state,
  )
  .await;
  assert!(
    cross_ws_get.is_err(),
    "Copilot database_get must reject cross-workspace database_id"
  );

  let cross_ws_query = myoxus_mcp::tools::call_user_read_tool(
    "database_query",
    &json!({ "workspace_id": other_workspace_id, "database_id": db_b_id }),
    owner,
    &tool_state,
  )
  .await;
  assert!(
    cross_ws_query.is_err(),
    "Copilot database_query must reject cross-workspace database_id"
  );

  // Non-member user denial on Copilot native_read.
  let outsider_list = myoxus_mcp::tools::call_user_read_tool(
    "database_list",
    &json!({ "workspace_id": workspace_id }),
    outsider,
    &tool_state,
  )
  .await;
  assert!(outsider_list.is_err(), "Copilot database_list must reject non-member");

  helpers::cleanup_users(&pool, &[owner, outsider]).await;
}
