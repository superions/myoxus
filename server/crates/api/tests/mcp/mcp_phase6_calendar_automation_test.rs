// SPDX-License-Identifier: AGPL-3.0-or-later
//! Bearer-authenticated HTTP MCP integration tests for Phase 6 (`MCP-FC-21`):
//! Calendar & Workspace Automation completeness.
//!
//! Covers:
//! - Calendar:
//!   - `calendar_event_create` with native `recurrence` + idempotent replay
//!   - `calendar_event_get` (with and without `include_instances`)
//!   - `calendar_free_busy` (workspace + per-user projection, bounded window)
//!   - `calendar_event_rsvp_update` (participant updates, non-participant denial,
//!     external read-only `CALENDAR_EVENT_READ_ONLY`, cross-workspace `NOT_FOUND`,
//!     idempotent replay)
//!   - `calendar_series_list` & `calendar_recurrence_control` (`pause`, `resume`,
//!     `end`, optimistic revision `CONFLICT`, external read-only
//!     `CALENDAR_EVENT_READ_ONLY`, idempotent replay)
//!   - `calendar_event_tags_list` & `calendar_event_tag_manage` (`create`,
//!     `update`, `delete`, replay surviving delete, `SettingsUpdate` ACL)
//!   - `calendar_ics_export` & `calendar_ics_import` roundtrip + replay + ACL
//!   - `calendar_accounts_list` strictly metadata-only with ZERO secrets/tokens/
//!     passwords/sync cursors/webhook channels and caller-only isolation
//! - Workspace Automation:
//!   - `automation_create` with `create_row` + `notify_webhook` (signing secret +
//!     credential-bearing URL), strict redaction & idempotent replay
//!   - `automation_get` with webhook signing secrets & URL credentials strictly
//!     redacted (`hasSecret: true`, `secretRef: "[REDACTED]"`), cross-workspace
//!     `NOT_FOUND`, Workspace Read ACL
//!   - `automation_disable`, idempotent replay, Workspace Manager ACL, and live
//!     pre-replay ACL revocation after role demotion
//! - Scope enforcement: zero new scopes (`read:calendar`, `write:calendar`,
//!   `read:automations`, `write:automations`); legacy `admin` scope never bypasses.

use axum::{
  body::Body,
  http::{Request, StatusCode},
};
use chrono::{TimeZone, Utc};
use futures_util::FutureExt;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

use crate::helpers;

#[path = "../../../mcp/src/output_schema_test_support.rs"]
mod output_schema_test_support;

async fn mcp(app: &axum::Router, token: &str, id: i64, method: &str, params: Value) -> Value {
  let response = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/mcp")
        .header("host", "localhost")
        .header("accept", "application/json, text/event-stream")
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {token}"))
        .body(Body::from(
          json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string(),
        ))
        .expect("MCP request"),
    )
    .await
    .expect("MCP response");
  let status = response.status();
  let bytes = response.into_body().collect().await.expect("MCP body").to_bytes();
  assert_eq!(
    status,
    StatusCode::OK,
    "MCP {method} response: {}",
    String::from_utf8_lossy(&bytes)
  );
  serde_json::from_slice(&bytes).expect("MCP JSON response")
}

async fn list_all_tools(app: &axum::Router, token: &str) -> Vec<Value> {
  let mut all = Vec::new();
  let mut cursor: Option<String> = None;
  let mut req_id = 1000i64;
  loop {
    let params = match &cursor {
      Some(c) => json!({ "cursor": c }),
      None => json!({}),
    };
    let resp = mcp(app, token, req_id, "tools/list", params).await;
    req_id += 1;
    assert!(resp.get("error").is_none(), "tools/list failed: {resp}");
    let page = resp["result"]["tools"].as_array().expect("tools/list tools array");
    all.extend(page.iter().cloned());
    match resp["result"]["nextCursor"].as_str() {
      Some(next) if !next.is_empty() => cursor = Some(next.to_string()),
      _ => break,
    }
  }
  all
}

async fn call(app: &axum::Router, token: &str, id: i64, name: &str, arguments: Value) -> Value {
  let response = mcp(
    app,
    token,
    id,
    "tools/call",
    json!({ "name": name, "arguments": arguments }),
  )
  .await;
  assert!(response.get("error").is_none(), "{name} failed: {response}");
  assert_ne!(response["result"]["isError"], true, "{name} failed: {response}");
  let text = response["result"]["content"][0]["text"]
    .as_str()
    .expect("tool response text");
  let value: Value = serde_json::from_str(text).expect("tool response JSON");
  assert_eq!(response["result"]["structuredContent"], value, "{name}: projections");
  let schema = &myoxus_mcp::tool_registry::find_tool(name)
    .unwrap_or_else(|| panic!("tool descriptor missing for {name}"))
    .output_schema;
  output_schema_test_support::assert_required_output(schema, &value);
  value
}

async fn call_failure(app: &axum::Router, token: &str, id: i64, name: &str, arguments: Value) -> Value {
  let response = mcp(
    app,
    token,
    id,
    "tools/call",
    json!({ "name": name, "arguments": arguments }),
  )
  .await;
  assert!(
    response.get("error").is_none(),
    "{name} returned a protocol error: {response}"
  );
  assert_eq!(
    response["result"]["isError"], true,
    "{name} unexpectedly succeeded: {response}"
  );
  response["result"]["structuredContent"].clone()
}

async fn issue_key(app: &axum::Router, session_id: Uuid, name: &str, scopes: &[&str]) -> String {
  let response = helpers::gql(
    app,
    session_id,
    json!({
      "query": "mutation($name:String!,$scopes:[String!]!){apiKeys{createApiKey(name:$name,scopes:$scopes){key}}}",
      "variables": { "name": name, "scopes": scopes }
    }),
  )
  .await;
  assert!(response.get("errors").is_none(), "API-key creation failed: {response}");
  response["data"]["apiKeys"]["createApiKey"]["key"]
    .as_str()
    .expect("one-time MCP key")
    .to_string()
}

async fn insert_legacy_admin_key(pool: &sqlx::PgPool, user_id: Uuid, name: &str) -> String {
  use myoxus_application::api_key::{ApiKeyStore, MANUAL_API_KEY_PREFIX, NewApiKey, generate_key_material};
  let store = myoxus_infrastructure::api_key::SqlxApiKeyStore::new(pool.clone());
  let mat = generate_key_material(MANUAL_API_KEY_PREFIX);
  store
    .create(NewApiKey {
      user_id,
      name: name.to_string(),
      key_hash: mat.key_hash,
      scopes: vec!["admin".to_string()],
      expires_at: None,
    })
    .await
    .expect("insert legacy admin MCP key");
  mat.plaintext
}

#[tokio::test]
async fn inv_mcp_phase6_calendar_completeness_e2e_recurrence_rsvp_tags_ics_accounts_and_acl() {
  let (app, pool, auth_store) = helpers::setup_app_with_config_override(|config| {
    config.mcp.enabled = true;
    config.workspace_automation.enabled = true;
  })
  .await;
  let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "mcp-p6-cal-owner").await;
  let (collab_id, collab_session) = helpers::seed_user(&pool, &auth_store, "mcp-p6-cal-collab").await;
  let (outsider_id, outsider_session) = helpers::seed_user(&pool, &auth_store, "mcp-p6-cal-outsider").await;

  let outcome = std::panic::AssertUnwindSafe(async {
    let ws_a = helpers::create_workspace(&pool, owner_id).await;
    let ws_b = helpers::create_workspace(&pool, owner_id).await;
    sqlx::query(
      "INSERT INTO workspace_memberships (workspace_id, user_id, role, status, joined_at) VALUES ($1, $2, 'Collaborator', 'Accepted', now())",
    )
    .bind(ws_a)
    .bind(collab_id)
    .execute(&pool)
    .await
    .expect("add collaborator to ws_a");

    let owner_rw = issue_key(
      &app,
      owner_session,
      "mcp:p6-cal-owner-rw",
      &["read:calendar", "write:calendar"],
    )
    .await;
    let owner_ro = issue_key(&app, owner_session, "mcp:p6-cal-owner-ro", &["read:calendar"]).await;
    let owner_wo = issue_key(&app, owner_session, "mcp:p6-cal-owner-wo", &["write:calendar"]).await;
    let owner_legacy_admin = insert_legacy_admin_key(&pool, owner_id, "mcp:p6-cal-legacy-admin").await;
    let collab_rw = issue_key(
      &app,
      collab_session,
      "mcp:p6-cal-collab-rw",
      &["read:calendar", "write:calendar"],
    )
    .await;
    let outsider_rw = issue_key(
      &app,
      outsider_session,
      "mcp:p6-cal-outsider-rw",
      &["read:calendar", "write:calendar"],
    )
    .await;

    // 1. Discovery: all 10 new calendar tools + recurrence on calendar_event_create
    let listed = list_all_tools(&app, &owner_rw).await;
    let names: Vec<&str> = listed.iter().filter_map(|t| t["name"].as_str()).collect();
    for expected in [
      "calendar_event_create",
      "calendar_event_get",
      "calendar_free_busy",
      "calendar_event_rsvp_update",
      "calendar_series_list",
      "calendar_recurrence_control",
      "calendar_event_tags_list",
      "calendar_event_tag_manage",
      "calendar_ics_export",
      "calendar_ics_import",
      "calendar_accounts_list",
    ] {
      assert!(names.contains(&expected), "missing MCP calendar tool: {expected}");
    }
    let create_tool = listed
      .iter()
      .find(|t| t["name"] == "calendar_event_create")
      .expect("calendar_event_create descriptor");
    assert!(
      create_tool["inputSchema"]["properties"].get("recurrence").is_some(),
      "calendar_event_create must advertise recurrence inputSchema"
    );

    // 2. Calendar Event Tags: create, replay, list, update, delete, delete replay, ACL
    let tag_create_args = json!({
      "workspace_id": ws_a,
      "action": "create",
      "name": "Sprint",
      "color": "#2563EB",
      "idempotency_key": format!("tag-create-{ws_a}")
    });
    let created_tag = call(&app, &owner_rw, 10, "calendar_event_tag_manage", tag_create_args.clone()).await;
    assert_eq!(created_tag["action"], "create");
    assert_eq!(created_tag["deleted"], false);
    assert_eq!(created_tag["tag"]["name"], "Sprint");
    assert_eq!(created_tag["tag"]["color"], "#2563EB");
    let tag_id = Uuid::parse_str(created_tag["tagId"].as_str().expect("tagId")).expect("tag UUID");
    let created_tag_replay = call(&app, &owner_rw, 11, "calendar_event_tag_manage", tag_create_args).await;
    assert_eq!(created_tag_replay, created_tag, "tag create replay must match");

    let updated_tag = call(
      &app,
      &owner_rw,
      12,
      "calendar_event_tag_manage",
      json!({
        "workspace_id": ws_a,
        "action": "update",
        "tag_id": tag_id,
        "name": "Release Sprint",
        "idempotency_key": format!("tag-update-{tag_id}")
      }),
    )
    .await;
    assert_eq!(updated_tag["action"], "update");
    assert_eq!(updated_tag["tag"]["name"], "Release Sprint");
    assert_eq!(updated_tag["tag"]["color"], "#2563EB");

    let tags_list = call(
      &app,
      &owner_ro,
      13,
      "calendar_event_tags_list",
      json!({ "workspace_id": ws_a }),
    )
    .await;
    assert_eq!(tags_list["tags"].as_array().map(Vec::len), Some(1));
    assert_eq!(tags_list["tags"][0]["id"], tag_id.to_string());

    // Collaborator lacks SettingsUpdate -> denied on tag manage
    let collab_tag_denied = call_failure(
      &app,
      &collab_rw,
      14,
      "calendar_event_tag_manage",
      json!({
        "workspace_id": ws_a,
        "action": "create",
        "name": "Unauthorized Tag",
        "color": "#000000",
        "idempotency_key": format!("tag-denied-{ws_a}")
      }),
    )
    .await;
    assert_eq!(collab_tag_denied["code"], "PERMISSION_DENIED");

    // Create + delete disposable tag + replay surviving delete
    let disposable_tag = call(
      &app,
      &owner_rw,
      15,
      "calendar_event_tag_manage",
      json!({
        "workspace_id": ws_a,
        "action": "create",
        "name": "Temp Tag",
        "color": "#999999",
        "idempotency_key": format!("tag-temp-create-{ws_a}")
      }),
    )
    .await;
    let temp_tag_id = disposable_tag["tagId"].as_str().expect("temp tagId").to_string();
    let tag_delete_args = json!({
      "workspace_id": ws_a,
      "action": "delete",
      "tag_id": temp_tag_id,
      "idempotency_key": format!("tag-temp-delete-{temp_tag_id}")
    });
    let deleted_tag = call(&app, &owner_rw, 16, "calendar_event_tag_manage", tag_delete_args.clone()).await;
    assert_eq!(deleted_tag["deleted"], true);
    assert_eq!(deleted_tag["tag"], Value::Null);
    let deleted_tag_replay = call(&app, &owner_rw, 17, "calendar_event_tag_manage", tag_delete_args).await;
    assert_eq!(
      deleted_tag_replay, deleted_tag,
      "tag delete replay must survive deletion"
    );

    // 3. Recurring event creation via calendar_event_create + get + series_list + free_busy + recurrence_control
    // 2026-07-22 is a Wednesday.
    let recurring_create_args = json!({
      "workspace_id": ws_a,
      "title": "Weekly Engineering Standup",
      "starts_at": "2026-07-22T09:00:00Z",
      "ends_at": "2026-07-22T09:30:00Z",
      "tag_id": tag_id,
      "recurrence": {
        "frequency": "weekly",
        "interval": 1,
        "zone": "Europe/Berlin",
        "weekdays": ["wednesday", "friday"]
      },
      "idempotency_key": format!("recurring-create-{ws_a}")
    });
    let created_series = call(
      &app,
      &owner_rw,
      20,
      "calendar_event_create",
      recurring_create_args.clone(),
    )
    .await;
    let series_id = Uuid::parse_str(created_series["id"].as_str().expect("series id")).expect("series UUID");
    let series_replay = call(&app, &owner_rw, 21, "calendar_event_create", recurring_create_args).await;
    assert_eq!(series_replay, created_series);

    let detail_no_inst = call(
      &app,
      &owner_ro,
      22,
      "calendar_event_get",
      json!({ "workspace_id": ws_a, "event_id": series_id }),
    )
    .await;
    assert_eq!(detail_no_inst["id"], series_id.to_string());
    assert_eq!(detail_no_inst["tagId"], tag_id.to_string());
    assert_eq!(detail_no_inst["instances"], json!([]));
    assert_eq!(detail_no_inst["recurrence"]["lifecycle"], "active");
    assert_eq!(detail_no_inst["recurrence"]["revision"], 1);
    assert_eq!(detail_no_inst["recurrence"]["zone"], "Europe/Berlin");
    assert_eq!(detail_no_inst["recurrence"]["readOnly"], false);
    assert_eq!(detail_no_inst["recurrence"]["rule"]["frequency"], "weekly");
    assert_eq!(
      detail_no_inst["recurrence"]["rule"]["weekdays"],
      json!(["wednesday", "friday"])
    );

    let detail_with_inst = call(
      &app,
      &owner_ro,
      23,
      "calendar_event_get",
      json!({
        "workspace_id": ws_a,
        "event_id": series_id,
        "include_instances": true,
        "instances_from": "2026-07-20T00:00:00Z",
        "instances_to": "2026-08-03T00:00:00Z"
      }),
    )
    .await;
    let instance_count = detail_with_inst["instances"]
      .as_array()
      .map(Vec::len)
      .unwrap_or_default();
    assert!(
      instance_count >= 3,
      "expected >= 3 expanded weekly occurrences over 14 days, got {instance_count}"
    );

    let series_list = call(
      &app,
      &owner_ro,
      24,
      "calendar_series_list",
      json!({ "workspace_id": ws_a }),
    )
    .await;
    assert_eq!(series_list["series"].as_array().map(Vec::len), Some(1));
    assert_eq!(series_list["series"][0]["id"], series_id.to_string());
    assert_eq!(series_list["series"][0]["recurrence"]["lifecycle"], "active");

    let fb = call(
      &app,
      &owner_ro,
      25,
      "calendar_free_busy",
      json!({
        "workspace_id": ws_a,
        "from": "2026-07-20T00:00:00Z",
        "to": "2026-08-03T00:00:00Z",
        "user_ids": [owner_id, collab_id]
      }),
    )
    .await;
    let busy_len = fb["busyPeriods"].as_array().map(Vec::len).unwrap_or_default();
    assert!(busy_len >= 3, "expected >= 3 busy periods, got {busy_len}");
    assert_eq!(fb["users"].as_array().map(Vec::len), Some(2));
    assert_eq!(fb["users"][0]["userId"], owner_id.to_string());
    assert_eq!(fb["users"][1]["userId"], collab_id.to_string());

    // Pause -> replay -> stale revision conflict -> resume -> end
    let pause_args = json!({
      "workspace_id": ws_a,
      "event_id": series_id,
      "expected_revision": 1,
      "action": "pause",
      "idempotency_key": format!("recur-pause-{series_id}")
    });
    let paused = call(&app, &owner_rw, 26, "calendar_recurrence_control", pause_args.clone()).await;
    assert_eq!(paused["action"], "pause");
    assert_eq!(paused["recurrence"]["lifecycle"], "paused");
    assert_eq!(paused["recurrence"]["revision"], 2);
    assert!(paused["recurrence"]["pausedAt"].is_string());

    let pause_replay = call(&app, &owner_rw, 27, "calendar_recurrence_control", pause_args).await;
    assert_eq!(
      pause_replay, paused,
      "pause replay with original expected_revision must return cached result"
    );

    let stale_conflict = call_failure(
      &app,
      &owner_rw,
      28,
      "calendar_recurrence_control",
      json!({
        "workspace_id": ws_a,
        "event_id": series_id,
        "expected_revision": 1,
        "action": "resume",
        "idempotency_key": format!("recur-stale-{series_id}")
      }),
    )
    .await;
    assert_eq!(stale_conflict["code"], "CONFLICT");

    let resumed = call(
      &app,
      &owner_rw,
      29,
      "calendar_recurrence_control",
      json!({
        "workspace_id": ws_a,
        "event_id": series_id,
        "expected_revision": 2,
        "action": "resume",
        "idempotency_key": format!("recur-resume-{series_id}")
      }),
    )
    .await;
    assert_eq!(resumed["recurrence"]["lifecycle"], "active");
    assert_eq!(resumed["recurrence"]["revision"], 3);
    assert_eq!(resumed["recurrence"]["pausedAt"], Value::Null);

    let ended = call(
      &app,
      &owner_rw,
      30,
      "calendar_recurrence_control",
      json!({
        "workspace_id": ws_a,
        "event_id": series_id,
        "expected_revision": 3,
        "action": "end",
        "idempotency_key": format!("recur-end-{series_id}")
      }),
    )
    .await;
    assert_eq!(ended["recurrence"]["lifecycle"], "ended");
    assert_eq!(ended["recurrence"]["revision"], 4);
    assert!(ended["recurrence"]["endsBefore"].is_string());

    let resume_ended = call_failure(
      &app,
      &owner_rw,
      31,
      "calendar_recurrence_control",
      json!({
        "workspace_id": ws_a,
        "event_id": series_id,
        "expected_revision": 4,
        "action": "resume",
        "idempotency_key": format!("recur-resume-ended-{series_id}")
      }),
    )
    .await;
    assert_eq!(resume_ended["code"], "INVALID_ARGUMENT");

    // 4. RSVP update on native event + non-participant denial + external read-only enforcement
    let single_event = call(
      &app,
      &owner_rw,
      40,
      "calendar_event_create",
      json!({
        "workspace_id": ws_a,
        "title": "Design Review",
        "starts_at": "2026-07-25T14:00:00Z",
        "ends_at": "2026-07-25T15:00:00Z",
        "idempotency_key": format!("rsvp-event-{ws_a}")
      }),
    )
    .await;
    let rsvp_event_id = Uuid::parse_str(single_event["id"].as_str().expect("rsvp event id")).expect("UUID");
    sqlx::query(
      "INSERT INTO calendar_event_participants (id, event_id, user_id, email, display_name, response_status, is_organizer) VALUES ($1, $2, $3, $4, $5, 'NEEDS-ACTION', false)",
    )
    .bind(Uuid::new_v4())
    .bind(rsvp_event_id)
    .bind(collab_id)
    .bind("collab@example.test")
    .bind("Collab User")
    .execute(&pool)
    .await
    .expect("seed event participant");

    // Non-participant denied
    let non_participant = call_failure(
      &app,
      &owner_rw,
      41,
      "calendar_event_rsvp_update",
      json!({
        "workspace_id": ws_a,
        "event_id": rsvp_event_id,
        "status": "accepted",
        "idempotency_key": format!("rsvp-owner-denied-{rsvp_event_id}")
      }),
    )
    .await;
    assert_eq!(non_participant["code"], "PERMISSION_DENIED");

    // Participant updates RSVP + replay
    let rsvp_args = json!({
      "workspace_id": ws_a,
      "event_id": rsvp_event_id,
      "status": "accepted",
      "idempotency_key": format!("rsvp-collab-accept-{rsvp_event_id}")
    });
    let rsvp_ok = call(&app, &collab_rw, 42, "calendar_event_rsvp_update", rsvp_args.clone()).await;
    assert_eq!(rsvp_ok["status"], "accepted");
    assert_eq!(rsvp_ok["responseStatus"], "ACCEPTED");
    assert_eq!(rsvp_ok["userId"], collab_id.to_string());
    let rsvp_replay = call(&app, &collab_rw, 43, "calendar_event_rsvp_update", rsvp_args).await;
    assert_eq!(rsvp_replay, rsvp_ok);

    let rsvp_tentative = call(
      &app,
      &collab_rw,
      44,
      "calendar_event_rsvp_update",
      json!({
        "workspace_id": ws_a,
        "event_id": rsvp_event_id,
        "status": "tentative",
        "idempotency_key": format!("rsvp-collab-tentative-{rsvp_event_id}")
      }),
    )
    .await;
    assert_eq!(rsvp_tentative["responseStatus"], "TENTATIVE");

    // Cross-workspace lookup returns NOT_FOUND
    let cross_ws_rsvp = call_failure(
      &app,
      &owner_rw,
      45,
      "calendar_event_rsvp_update",
      json!({
        "workspace_id": ws_b,
        "event_id": rsvp_event_id,
        "status": "accepted",
        "idempotency_key": format!("rsvp-cross-ws-{rsvp_event_id}")
      }),
    )
    .await;
    assert_eq!(cross_ws_rsvp["code"], "NOT_FOUND");

    // 5. External calendar account (with secrets!) + external event read-only checks + accounts_list redaction
    let owner_account_id = Uuid::new_v4();
    let owner_sub_id = Uuid::new_v4();
    sqlx::query(
      r#"INSERT INTO calendar_accounts
           (id, user_id, provider, remote_account_id, access_token_ciphertext, refresh_token_ciphertext, expires_at, config)
         VALUES ($1, $2, 'caldav', $3, $4, $5, $6, $7)"#,
    )
    .bind(owner_account_id)
    .bind(owner_id)
    .bind(format!("owner-caldav-{owner_account_id}"))
    .bind("ENC_ACCESS_SECRET_TOKEN_XYZ")
    .bind("ENC_REFRESH_SECRET_TOKEN_ABC")
    .bind(Utc.with_ymd_and_hms(2027, 1, 1, 0, 0, 0).single().expect("expires"))
    .bind(json!({
      "displayName": "Owner CalDAV",
      "email": "owner@example.test",
      "status": "connected",
      "refreshIntervalMinutes": 20,
      "password": "PLAIN_CALDAV_PASSWORD_999",
      "authorization": "Basic c2VjcmV0OnBhc3M=",
      "lastError": "401 from https://owner:PLAIN_CALDAV_PASSWORD_999@dav.example.test"
    }))
    .execute(&pool)
    .await
    .expect("seed owner calendar account");

    sqlx::query(
      r#"INSERT INTO calendar_subscriptions
           (id, account_id, remote_calendar_id, webhook_channel, sync_token, webhook_channel_json)
         VALUES ($1, $2, 'work-primary', 'SECRET_WEBHOOK_CHAN_555', 'SECRET_SYNC_CURSOR_777', $3)"#,
    )
    .bind(owner_sub_id)
    .bind(owner_account_id)
    .bind(json!({
      "channel_id": "SECRET_CHAN_JSON",
      "resource_id": "SECRET_RES_JSON",
      "expiry": "2027-01-01T00:00:00Z"
    }))
    .execute(&pool)
    .await
    .expect("seed owner calendar subscription");

    // Another user's private calendar account must NEVER appear in owner's calendar_accounts_list
    let collab_account_id = Uuid::new_v4();
    sqlx::query(
      "INSERT INTO calendar_accounts (id, user_id, provider, remote_account_id, config) VALUES ($1, $2, 'google', $3, '{}'::jsonb)",
    )
    .bind(collab_account_id)
    .bind(collab_id)
    .bind(format!("COLLAB_PRIVATE_ACCOUNT_ID-{collab_account_id}"))
    .execute(&pool)
    .await
    .expect("seed collab calendar account");

    // Seed an external event + participant row for owner_id
    let external_event_id = Uuid::new_v4();
    sqlx::query(
      "INSERT INTO calendar_events (id, origin, account_id, workspace_id, remote_event_id, starts_at, ends_at, title, payload) VALUES ($1, 'external', $2, $3, $4, $5, $6, 'External Provider Sync', '{}'::jsonb)",
    )
    .bind(external_event_id)
    .bind(owner_account_id)
    .bind(ws_a)
    .bind(format!("remote-{external_event_id}"))
    .bind(Utc.with_ymd_and_hms(2026, 7, 25, 16, 0, 0).single().expect("ext start"))
    .bind(Utc.with_ymd_and_hms(2026, 7, 25, 17, 0, 0).single().expect("ext end"))
    .execute(&pool)
    .await
    .expect("seed external calendar event");
    sqlx::query(
      "INSERT INTO calendar_event_participants (id, event_id, user_id, email, response_status, is_organizer) VALUES ($1, $2, $3, 'owner@example.test', 'NEEDS-ACTION', false)",
    )
    .bind(Uuid::new_v4())
    .bind(external_event_id)
    .bind(owner_id)
    .execute(&pool)
    .await
    .expect("seed external participant");

    let ext_rsvp = call_failure(
      &app,
      &owner_rw,
      50,
      "calendar_event_rsvp_update",
      json!({
        "workspace_id": ws_a,
        "event_id": external_event_id,
        "status": "accepted",
        "idempotency_key": format!("ext-rsvp-{external_event_id}")
      }),
    )
    .await;
    assert_eq!(ext_rsvp["code"], "CALENDAR_EVENT_READ_ONLY");

    let ext_recur = call_failure(
      &app,
      &owner_rw,
      51,
      "calendar_recurrence_control",
      json!({
        "workspace_id": ws_a,
        "event_id": external_event_id,
        "expected_revision": 1,
        "action": "pause",
        "idempotency_key": format!("ext-recur-{external_event_id}")
      }),
    )
    .await;
    assert_eq!(ext_recur["code"], "CALENDAR_EVENT_READ_ONLY");

    // Verify calendar_accounts_list returns metadata-only with ZERO secrets and caller-only scope
    let accounts_resp = call(&app, &owner_ro, 52, "calendar_accounts_list", json!({})).await;
    let accounts_raw = accounts_resp.to_string();
    for forbidden in [
      "ENC_ACCESS_SECRET_TOKEN_XYZ",
      "ENC_REFRESH_SECRET_TOKEN_ABC",
      "PLAIN_CALDAV_PASSWORD_999",
      "c2VjcmV0OnBhc3M",
      "SECRET_SYNC_CURSOR_777",
      "SECRET_WEBHOOK_CHAN_555",
      "SECRET_CHAN_JSON",
      "SECRET_RES_JSON",
      "COLLAB_PRIVATE_ACCOUNT_ID",
    ] {
      assert!(
        !accounts_raw.contains(forbidden),
        "calendar_accounts_list leaked sensitive marker '{forbidden}': {accounts_raw}"
      );
    }
    let accounts = accounts_resp["accounts"].as_array().expect("accounts array");
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0]["id"], owner_account_id.to_string());
    assert_eq!(accounts[0]["provider"], "caldav");
    assert_eq!(accounts[0]["displayName"], "Owner CalDAV");
    assert_eq!(accounts[0]["email"], "owner@example.test");
    assert_eq!(accounts[0]["status"], "connected");
    assert_eq!(accounts[0]["enabled"], true);
    assert_eq!(accounts[0]["hasError"], true);
    assert_eq!(accounts[0]["refreshIntervalMinutes"], 20);
    assert_eq!(accounts[0]["calendarsCount"], 1);
    assert_eq!(accounts[0]["calendars"][0]["externalCalendarId"], "work-primary");

    // 6. ICS Export & ICS Import roundtrip + replay + ACL
    let exported = call(
      &app,
      &owner_ro,
      60,
      "calendar_ics_export",
      json!({
        "workspace_id": ws_a,
        "from": "2026-07-24T00:00:00Z",
        "to": "2026-07-26T00:00:00Z"
      }),
    )
    .await;
    let exported_ics = exported["ics"].as_str().expect("exported ICS string");
    assert!(exported["eventCount"].as_u64().unwrap_or(0) >= 1);
    assert!(exported["byteSize"].as_u64().unwrap_or(0) > 0);
    assert!(exported_ics.contains("BEGIN:VCALENDAR"));
    assert!(exported_ics.contains("BEGIN:VEVENT"));
    assert!(exported_ics.contains("Design Review"));
    assert!(exported_ics.contains("END:VCALENDAR"));

    let import_args = json!({
      "workspace_id": ws_b,
      "ics_body": exported_ics,
      "idempotency_key": format!("ics-import-{ws_b}")
    });
    let imported = call(&app, &owner_rw, 61, "calendar_ics_import", import_args.clone()).await;
    let imported_count = imported["importedCount"].as_u64().expect("importedCount");
    assert!(imported_count >= 1, "expected >= 1 imported event");
    assert_eq!(imported["skippedCount"], 0);
    assert_eq!(
      imported["importedEventIds"].as_array().map(|v| v.len() as u64),
      Some(imported_count)
    );
    assert_eq!(imported["errors"], json!([]));

    let imported_replay = call(&app, &owner_rw, 62, "calendar_ics_import", import_args).await;
    assert_eq!(imported_replay, imported, "ICS import replay must be idempotent");
    let ws_b_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM calendar_events WHERE workspace_id = $1")
      .bind(ws_b)
      .fetch_one(&pool)
      .await
      .expect("ws_b imported event count");
    assert_eq!(ws_b_count as u64, imported_count, "ICS replay must not duplicate events");

    // Collaborator without SettingsUpdate denied on calendar_ics_import; outsider denied on export
    let collab_ics_denied = call_failure(
      &app,
      &collab_rw,
      63,
      "calendar_ics_import",
      json!({
        "workspace_id": ws_a,
        "ics_body": exported_ics,
        "idempotency_key": format!("ics-collab-denied-{ws_a}")
      }),
    )
    .await;
    assert_eq!(collab_ics_denied["code"], "PERMISSION_DENIED");

    let outsider_ics_denied = call_failure(
      &app,
      &outsider_rw,
      64,
      "calendar_ics_export",
      json!({
        "workspace_id": ws_a,
        "from": "2026-07-24T00:00:00Z",
        "to": "2026-07-26T00:00:00Z"
      }),
    )
    .await;
    assert_eq!(outsider_ics_denied["code"], "PERMISSION_DENIED");

    // 7. Scope enforcement: write-only denied reads, read-only denied writes, legacy `admin` denied both
    for (req_id, tool_name, args) in [
      (
        70,
        "calendar_event_get",
        json!({ "workspace_id": ws_a, "event_id": rsvp_event_id }),
      ),
      (
        71,
        "calendar_free_busy",
        json!({ "workspace_id": ws_a, "from": "2026-07-24T00:00:00Z", "to": "2026-07-26T00:00:00Z" }),
      ),
      (72, "calendar_series_list", json!({ "workspace_id": ws_a })),
      (73, "calendar_event_tags_list", json!({ "workspace_id": ws_a })),
      (
        74,
        "calendar_ics_export",
        json!({ "workspace_id": ws_a, "from": "2026-07-24T00:00:00Z", "to": "2026-07-26T00:00:00Z" }),
      ),
      (75, "calendar_accounts_list", json!({})),
    ] {
      assert_eq!(
        call_failure(&app, &owner_wo, req_id, tool_name, args.clone()).await["code"],
        "SCOPE_DENIED",
        "write:calendar must not authorize {tool_name}"
      );
      assert_eq!(
        call_failure(&app, &owner_legacy_admin, req_id + 100, tool_name, args).await["code"],
        "SCOPE_DENIED",
        "legacy admin scope must not authorize {tool_name}"
      );
    }

    for (req_id, tool_name, args) in [
      (
        80,
        "calendar_event_rsvp_update",
        json!({ "workspace_id": ws_a, "event_id": rsvp_event_id, "status": "accepted", "idempotency_key": "scope-rsvp" }),
      ),
      (
        81,
        "calendar_recurrence_control",
        json!({ "workspace_id": ws_a, "event_id": series_id, "expected_revision": 4, "action": "end", "idempotency_key": "scope-recur" }),
      ),
      (
        82,
        "calendar_event_tag_manage",
        json!({ "workspace_id": ws_a, "action": "create", "name": "NoScope", "color": "#111111", "idempotency_key": "scope-tag" }),
      ),
      (
        83,
        "calendar_ics_import",
        json!({ "workspace_id": ws_a, "ics_body": exported_ics, "idempotency_key": "scope-ics" }),
      ),
    ] {
      assert_eq!(
        call_failure(&app, &owner_ro, req_id, tool_name, args.clone()).await["code"],
        "SCOPE_DENIED",
        "read:calendar must not authorize {tool_name}"
      );
      assert_eq!(
        call_failure(&app, &owner_legacy_admin, req_id + 100, tool_name, args).await["code"],
        "SCOPE_DENIED",
        "legacy admin scope must not authorize {tool_name}"
      );
    }
  })
  .catch_unwind()
  .await;

  helpers::cleanup_users(&pool, &[owner_id, collab_id, outsider_id]).await;
  if let Err(panic) = outcome {
    std::panic::resume_unwind(panic);
  }
}

#[tokio::test]
async fn inv_mcp_phase6_automation_create_get_disable_redacts_secrets_and_enforces_manager_acl() {
  let (app, pool, auth_store) = helpers::setup_app_with_config_override(|config| {
    config.mcp.enabled = true;
    config.workspace_automation.enabled = true;
  })
  .await;
  let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "mcp-p6-auto-owner").await;
  let (manager_id, manager_session) = helpers::seed_user(&pool, &auth_store, "mcp-p6-auto-mgr").await;
  let (collab_id, collab_session) = helpers::seed_user(&pool, &auth_store, "mcp-p6-auto-collab").await;
  let (outsider_id, outsider_session) = helpers::seed_user(&pool, &auth_store, "mcp-p6-auto-out").await;

  let outcome = std::panic::AssertUnwindSafe(async {
    let ws_a = helpers::create_workspace(&pool, owner_id).await;
    let ws_b = helpers::create_workspace(&pool, owner_id).await;
    sqlx::query(
      "INSERT INTO workspace_memberships (workspace_id, user_id, role, status, joined_at) VALUES ($1, $2, 'Manager', 'Accepted', now()), ($1, $3, 'Collaborator', 'Accepted', now())",
    )
    .bind(ws_a)
    .bind(manager_id)
    .bind(collab_id)
    .execute(&pool)
    .await
    .expect("add manager and collaborator to ws_a");

    // Create a real Database in ws_a via GraphQL to act as automation trigger/action target
    let created_db = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: CreateDatabaseInput!) { createDatabase(input: $input) { database { id } } }",
        "variables": {
          "input": {
            "workspaceId": ws_a.to_string(),
            "title": "Automation Target DB",
            "initialViewKind": "Table"
          }
        }
      }),
    )
    .await;
    assert!(
      created_db.get("errors").is_none(),
      "createDatabase failed: {created_db}"
    );
    let db_id = Uuid::parse_str(
      created_db["data"]["createDatabase"]["database"]["id"]
        .as_str()
        .expect("database id"),
    )
    .expect("database UUID");

    let owner_rw = issue_key(
      &app,
      owner_session,
      "mcp:p6-auto-owner-rw",
      &["read:automations", "write:automations"],
    )
    .await;
    let owner_ro = issue_key(&app, owner_session, "mcp:p6-auto-owner-ro", &["read:automations"]).await;
    let owner_wo = issue_key(&app, owner_session, "mcp:p6-auto-owner-wo", &["write:automations"]).await;
    let owner_legacy_admin = insert_legacy_admin_key(&pool, owner_id, "mcp:p6-auto-legacy-admin").await;
    let manager_rw = issue_key(
      &app,
      manager_session,
      "mcp:p6-auto-manager-rw",
      &["read:automations", "write:automations"],
    )
    .await;
    let collab_rw = issue_key(
      &app,
      collab_session,
      "mcp:p6-auto-collab-rw",
      &["read:automations", "write:automations"],
    )
    .await;
    let outsider_rw = issue_key(
      &app,
      outsider_session,
      "mcp:p6-auto-outsider-rw",
      &["read:automations", "write:automations"],
    )
    .await;

    // 1. Discovery
    let listed = list_all_tools(&app, &owner_rw).await;
    let names: Vec<&str> = listed.iter().filter_map(|t| t["name"].as_str()).collect();
    for expected in ["automation_get", "automation_create", "automation_disable"] {
      assert!(names.contains(&expected), "missing MCP automation tool: {expected}");
    }

    // 2. automation_create rejects embedded URL credentials and redacts query secrets + signing secret
    let secret_markers = [
      "whsec_TOP_SECRET_SIGNING_KEY_12345",
      "TOPSECRET_URL_PASS",
      "sk_live_SECRET999",
      "tok_SECRET888",
    ];
    let bad_cred_url_err = call_failure(
      &app,
      &manager_rw,
      9,
      "automation_create",
      json!({
        "workspace_id": ws_a,
        "name": "Rejected Credential URL Rule",
        "trigger": {
          "trigger_type": "row_created",
          "database_id": db_id
        },
        "actions": [
          {
            "position": 0,
            "config": {
              "kind": "notify_webhook",
              "url": "https://hookuser:TOPSECRET_URL_PASS@hooks.example.test/events"
            }
          }
        ],
        "idempotency_key": format!("auto-create-bad-cred-{ws_a}")
      }),
    )
    .await;
    assert_eq!(bad_cred_url_err["code"], "INVALID_ARGUMENT");
    assert!(
      !bad_cred_url_err.to_string().contains("TOPSECRET_URL_PASS"),
      "rejection error must not leak URL password: {bad_cred_url_err}"
    );

    let create_args = json!({
      "workspace_id": ws_a,
      "name": "Ops Escalation Rule",
      "description": "Creates follow-up row and notifies ops webhook",
      "trigger": {
        "trigger_type": "row_created",
        "database_id": db_id
      },
      "actions": [
        {
          "position": 0,
          "config": {
            "kind": "create_row",
            "database_id": db_id,
            "title_template": "Follow-up {{row.title}}",
            "cells": []
          }
        },
        {
          "position": 1,
          "config": {
            "kind": "notify_webhook",
            "url": "https://hooks.example.test/events?api_key=sk_live_SECRET999&mode=async&token=tok_SECRET888",
            "secret_ref": "whsec_TOP_SECRET_SIGNING_KEY_12345"
          }
        }
      ],
      "idempotency_key": format!("auto-create-{ws_a}")
    });

    let created = call(&app, &manager_rw, 10, "automation_create", create_args.clone()).await;
    let created_raw = created.to_string();
    for secret in secret_markers {
      assert!(
        !created_raw.contains(secret),
        "automation_create leaked secret '{secret}': {created_raw}"
      );
    }
    let automation_id = Uuid::parse_str(created["automation"]["id"].as_str().expect("automation id")).expect("UUID");
    assert_eq!(created["automation"]["workspaceId"], ws_a.to_string());
    assert_eq!(created["automation"]["status"], "enabled");
    assert_eq!(created["automation"]["trigger"]["triggerType"], "row_created");
    assert_eq!(created["automation"]["actions"].as_array().map(Vec::len), Some(2));
    let webhook_cfg = &created["automation"]["actions"][1]["config"];
    assert_eq!(webhook_cfg["kind"], "notifyWebhook");
    assert_eq!(webhook_cfg["hasSecret"], true);
    assert_eq!(webhook_cfg["secretRef"], "[REDACTED]");
    let sanitized_url = webhook_cfg["url"].as_str().expect("sanitized webhook url");
    assert!(sanitized_url.contains("hooks.example.test/events"));
    assert!(sanitized_url.contains("mode=async"));
    assert!(sanitized_url.contains("api_key=[REDACTED]"));
    assert!(sanitized_url.contains("token=[REDACTED]"));

    // Idempotent replay of automation_create must return identical redacted payload without duplicating rows
    let created_replay = call(&app, &manager_rw, 11, "automation_create", create_args.clone()).await;
    assert_eq!(created_replay, created);
    let persisted_count: i64 =
      sqlx::query_scalar("SELECT COUNT(*) FROM workspace_automations WHERE workspace_id = $1")
        .bind(ws_a)
        .fetch_one(&pool)
        .await
        .expect("persisted automation count");
    assert_eq!(persisted_count, 1, "automation_create replay must not create duplicate rows");

    // 3. automation_get redaction, Collaborator Read ACL, cross-workspace guard, outsider denial
    let fetched = call(
      &app,
      &collab_rw,
      20,
      "automation_get",
      json!({ "automation_id": automation_id }),
    )
    .await;
    let fetched_raw = fetched.to_string();
    for secret in secret_markers {
      assert!(
        !fetched_raw.contains(secret),
        "automation_get leaked secret '{secret}': {fetched_raw}"
      );
    }
    assert_eq!(fetched["automation"]["id"], automation_id.to_string());
    assert_eq!(fetched["automation"]["actions"][1]["config"]["hasSecret"], true);
    assert_eq!(fetched["automation"]["actions"][1]["config"]["secretRef"], "[REDACTED]");

    let fetched_with_ws = call(
      &app,
      &owner_ro,
      21,
      "automation_get",
      json!({ "automation_id": automation_id, "workspace_id": ws_a }),
    )
    .await;
    assert_eq!(fetched_with_ws["automation"]["id"], automation_id.to_string());

    let cross_ws_get = call_failure(
      &app,
      &owner_ro,
      22,
      "automation_get",
      json!({ "automation_id": automation_id, "workspace_id": ws_b }),
    )
    .await;
    assert_eq!(cross_ws_get["code"], "NOT_FOUND");

    let outsider_get = call_failure(
      &app,
      &outsider_rw,
      23,
      "automation_get",
      json!({ "automation_id": automation_id }),
    )
    .await;
    assert_eq!(outsider_get["code"], "PERMISSION_DENIED");

    // 4. Collaborator (non-Manager) denied automation_create and automation_disable
    let collab_create_denied = call_failure(
      &app,
      &collab_rw,
      30,
      "automation_create",
      json!({
        "workspace_id": ws_a,
        "name": "Unauthorized Rule",
        "trigger": { "trigger_type": "row_created", "database_id": db_id },
        "actions": [{ "position": 0, "config": { "kind": "create_row", "database_id": db_id } }],
        "idempotency_key": format!("collab-create-denied-{ws_a}")
      }),
    )
    .await;
    assert_eq!(collab_create_denied["code"], "PERMISSION_DENIED");

    let collab_disable_denied = call_failure(
      &app,
      &collab_rw,
      31,
      "automation_disable",
      json!({
        "automation_id": automation_id,
        "idempotency_key": format!("collab-disable-denied-{automation_id}")
      }),
    )
    .await;
    assert_eq!(collab_disable_denied["code"], "PERMISSION_DENIED");

    // 5. Scope enforcement (read-only / write-only / legacy admin)
    assert_eq!(
      call_failure(
        &app,
        &owner_wo,
        40,
        "automation_get",
        json!({ "automation_id": automation_id })
      )
      .await["code"],
      "SCOPE_DENIED"
    );
    assert_eq!(
      call_failure(
        &app,
        &owner_ro,
        41,
        "automation_create",
        create_args.clone()
      )
      .await["code"],
      "SCOPE_DENIED"
    );
    assert_eq!(
      call_failure(
        &app,
        &owner_ro,
        42,
        "automation_disable",
        json!({ "automation_id": automation_id, "idempotency_key": "scope-disable" })
      )
      .await["code"],
      "SCOPE_DENIED"
    );
    for (req_id, tool_name, args) in [
      (43, "automation_get", json!({ "automation_id": automation_id })),
      (44, "automation_create", create_args.clone()),
      (
        45,
        "automation_disable",
        json!({ "automation_id": automation_id, "idempotency_key": "admin-disable" }),
      ),
    ] {
      assert_eq!(
        call_failure(&app, &owner_legacy_admin, req_id, tool_name, args).await["code"],
        "SCOPE_DENIED",
        "legacy admin scope must not authorize {tool_name}"
      );
    }

    // 6. automation_disable + replay + live pre-replay ACL revocation after Manager demotion
    let disable_args = json!({
      "automation_id": automation_id,
      "workspace_id": ws_a,
      "idempotency_key": format!("auto-disable-{automation_id}")
    });
    let disabled = call(&app, &manager_rw, 50, "automation_disable", disable_args.clone()).await;
    let disabled_raw = disabled.to_string();
    for secret in secret_markers {
      assert!(
        !disabled_raw.contains(secret),
        "automation_disable leaked secret '{secret}': {disabled_raw}"
      );
    }
    assert_eq!(disabled["automation"]["status"], "disabled");

    let disabled_replay = call(&app, &manager_rw, 51, "automation_disable", disable_args.clone()).await;
    assert_eq!(disabled_replay, disabled, "automation_disable replay must match");

    // Demote manager to Collaborator and verify live ACL blocks EVEN idempotent replays
    sqlx::query("UPDATE workspace_memberships SET role = 'Collaborator' WHERE workspace_id = $1 AND user_id = $2")
      .bind(ws_a)
      .bind(manager_id)
      .execute(&pool)
      .await
      .expect("demote manager to Collaborator");

    let demoted_disable_replay = call_failure(&app, &manager_rw, 52, "automation_disable", disable_args).await;
    assert_eq!(
      demoted_disable_replay["code"], "PERMISSION_DENIED",
      "demoted manager must be denied even on idempotent disable replay"
    );

    let demoted_create_replay = call_failure(&app, &manager_rw, 53, "automation_create", create_args).await;
    assert_eq!(
      demoted_create_replay["code"], "PERMISSION_DENIED",
      "demoted manager must be denied even on idempotent create replay"
    );
  })
  .catch_unwind()
  .await;

  helpers::cleanup_users(&pool, &[owner_id, manager_id, collab_id, outsider_id]).await;
  if let Err(panic) = outcome {
    std::panic::resume_unwind(panic);
  }
}
