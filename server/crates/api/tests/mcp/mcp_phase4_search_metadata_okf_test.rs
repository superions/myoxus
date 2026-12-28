// SPDX-FileCopyrightText: 2026 Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! End-to-end PostgreSQL + HTTP `/mcp` integration tests for Phase 4:
//! - `MCP-FC-14`: upgraded `search_docs` (operators, structured metadata/tag/folder/kind filters,
//!   hybrid semantic graceful fallback, preserved default contract), `document_metadata_index_query`,
//!   `database_search`, `rag_context_match`, `document_unlinked_mentions`, and expanded
//!   `document_graph_read` with strict live per-document ACL redaction.
//! - `MCP-FC-15`: `document_metadata_catalog_get` -> `doc_metadata_update` ->
//!   `doc_metadata_transition`, `doc_custom_properties_get` / `doc_custom_properties_update`
//!   (aliases, typed custom properties, `docs.meta.okf`, actor-aware field locks, `DocKind::Overview`
//!   rejection, idempotent replay), and `doc_review_planning_get` / `doc_review_planning_configure`.
//! - `MCP-FC-16`: `okf_verification_record` reflected cleanly in
//!   `read_doc(representation="markdown", include_okf_frontmatter=true)`, `okf_bundle_validate`,
//!   `okf_bundle_export` + Bearer-authenticated `POST /api/workspaces/{ws}/export/okf-bundle`
//!   download (with invalid-Bearer no-cookie-fallback rejection), `okf_bundle_import` dry-run and
//!   apply, and `okf_log_read` (no frontmatter, no leaked emails, ACL redaction).

use std::io::{Cursor, Read};
use std::panic::AssertUnwindSafe;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use bytes::Bytes;
use chrono::{Duration, Utc};
use futures_util::FutureExt;
use http_body_util::BodyExt;
use myoxus_application::audit::AuditRecorder;
use myoxus_application::database::InitialDatabaseViewKind;
use myoxus_application::document_metadata::review::ReviewPlanningCapabilities;
use myoxus_application::workspace_export::OkfBundleExportService;
use myoxus_domain::entities::SearchDocument;
use myoxus_domain::repositories::SearchRepository;
use myoxus_domain::workspace_tags::{WorkspaceTagColorRole, WorkspaceTagSearchProjection};
use myoxus_infrastructure::audit::PgAuditLogStore;
use myoxus_infrastructure::auth::SqlxAuthStore;
use myoxus_infrastructure::document_metadata::PgDocumentMetadataRepository;
use myoxus_infrastructure::search::SqlxSearchRepository;
use myoxus_infrastructure::workspace::SqlxWorkspaceStore;
use myoxus_infrastructure::workspace_overview::SqlxWorkspaceOverviewStore;
use myoxus_infrastructure::workspace_tags::PgWorkspaceTagRepository;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

use crate::helpers;

#[path = "../../../mcp/src/output_schema_test_support.rs"]
mod output_schema_test_support;

const TEST_ORIGIN: &str = "https://phase4-mcp-test.myoxus.example";
const TEST_HOST: &str = "phase4-mcp-test.myoxus.example";

async fn setup_phase4_mcp_app() -> (
  Router,
  PgPool,
  Arc<SqlxAuthStore>,
  myoxus_api::state::ApiState,
  Arc<SqlxSearchRepository>,
) {
  let (_, pool, auth_store, state) = helpers::setup_app_with_config_override_and_state(|cfg| {
    cfg.server.origin = TEST_ORIGIN.to_string();
    cfg.mcp.enabled = true;
  })
  .await;

  if let Some(graph) = state.document_graph_service() {
    state.doc().set_document_graph_index_hook(graph).await;
  }

  let metadata = state
    .document_metadata_service()
    .expect("metadata service")
    .with_review_planning(ReviewPlanningCapabilities {
      repo: Arc::new(PgDocumentMetadataRepository::new(pool.clone())),
      packages: state.assistant_packages().expect("assistant packages"),
      automations: state
        .workspace_automation_service()
        .expect("workspace automation service"),
      auth: Arc::new(state.auth().clone()),
      defaults: state.user_preference_defaults().await,
    });

  let workspace_store = Arc::new(SqlxWorkspaceStore::new(
    pool.clone(),
    helpers::database_starter_catalog(),
  ));
  let workspace_tag_repo: Arc<dyn myoxus_domain::workspace_tags::WorkspaceTagRepository> = Arc::new(
    PgWorkspaceTagRepository::new(pool.clone(), helpers::database_starter_catalog()),
  );
  let okf_bundle_export_service = Arc::new(
    OkfBundleExportService::new(
      state.permission_service(),
      workspace_store,
      state.doc().clone(),
      Arc::new(metadata.clone()),
      workspace_tag_repo,
      state.blob_service(),
      Arc::new(SqlxWorkspaceOverviewStore::new(pool.clone())),
    )
    .with_version_repo(state.document_version_repo().expect("version repo"))
    .with_auth_store(auth_store.clone()),
  );

  let search_repo = Arc::new(SqlxSearchRepository::new(pool.clone()));

  let state = state
    .with_audit_recorder(AuditRecorder::new(Arc::new(PgAuditLogStore::new(pool.clone()))))
    .with_search_repository(search_repo.clone())
    .with_document_metadata_service(metadata)
    .with_okf_bundle_export_service(okf_bundle_export_service);

  let app = myoxus_api::build_router_for_mcp_integration_tests(state.clone());
  (app, pool, auth_store, state, search_repo)
}

async fn body_bytes(resp: axum::response::Response) -> Vec<u8> {
  resp
    .into_body()
    .collect()
    .await
    .expect("collect response body")
    .to_bytes()
    .to_vec()
}

async fn body_json(resp: axum::response::Response) -> Value {
  let bytes = body_bytes(resp).await;
  let text = String::from_utf8(bytes).expect("utf8 JSON body");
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

fn structured_ok_checked(envelope: &Value, tool_name: &str) -> Value {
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
  let structured = result["structuredContent"].clone();
  let schema = &myoxus_mcp::tool_registry::find_tool(tool_name)
    .unwrap_or_else(|| panic!("tool {tool_name} missing from registry"))
    .output_schema;
  output_schema_test_support::assert_required_output(schema, &structured);
  structured
}

fn assert_mcp_error(envelope: &Value, tool_name: &str) -> String {
  if let Some(err) = envelope.get("error") {
    return err.to_string();
  }
  let result = &envelope["result"];
  assert_eq!(
    result.get("isError").and_then(Value::as_bool),
    Some(true),
    "expected error outcome for {tool_name}, got: {envelope}"
  );
  result["content"][0]["text"]
    .as_str()
    .map(str::to_string)
    .unwrap_or_else(|| result.to_string())
}

async fn create_mcp_key(state: &myoxus_api::state::ApiState, user_id: Uuid, scopes: &[&str]) -> (Uuid, String) {
  let (record, plaintext) = state
    .api_key_service()
    .generate(
      user_id,
      format!("phase4-test-{}", Uuid::new_v4().simple()),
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

async fn grant_doc_role(pool: &PgPool, doc_id: Uuid, user_id: Uuid, role: &str) {
  sqlx::query(
    r#"INSERT INTO doc_user_permissions (user_id, doc_id, role)
       VALUES ($1, $2, $3)
       ON CONFLICT (doc_id, user_id) DO UPDATE SET role = EXCLUDED.role"#,
  )
  .bind(user_id)
  .bind(doc_id)
  .bind(role)
  .execute(pool)
  .await
  .expect("grant doc role");
}

async fn doc_internal_id(pool: &PgPool, workspace_id: Uuid, external_id: &str) -> Uuid {
  sqlx::query_scalar("SELECT id FROM docs WHERE workspace_id = $1 AND external_id = $2")
    .bind(workspace_id)
    .bind(external_id)
    .fetch_one(pool)
    .await
    .expect("resolve internal doc id")
}

async fn place_doc_in_folder(app: &Router, token: &str, workspace_id: Uuid, folder_id: &str, external_id: &str) {
  structured_ok_checked(
    &mcp_tool_call(
      app,
      token,
      "folder_entry_place",
      json!({
        "workspace_id": workspace_id,
        "folder_id": folder_id,
        "external_id": external_id,
        "idempotency_key": format!("p4-place-{}", Uuid::new_v4().simple())
      }),
    )
    .await,
    "folder_entry_place",
  );
}

// ─── MCP-FC-14: Search, Metadata Index, Database Search, RAG, Unlinked Mentions & Graph ───

#[test]
fn mcp_phase4_search_metadata_index_database_rag_unlinked_mentions_and_graph() {
  helpers::block_on_large_stack("mcp-phase4-fc14", || async {
    let (app, pool, _auth_store, state, search_repo) = setup_phase4_mcp_app().await;
    let owner = helpers::create_user(&pool, &format!("p4-s-own-{}", Uuid::new_v4().simple()), true).await;
    let external = helpers::create_user(&pool, &format!("p4-s-ext-{}", Uuid::new_v4().simple()), false).await;
    let outsider = helpers::create_user(&pool, &format!("p4-s-out-{}", Uuid::new_v4().simple()), false).await;
    let workspace_id = helpers::create_workspace(&pool, owner).await;

    let result = AssertUnwindSafe(async {
      helpers::create_workspace_root_doc(&pool, workspace_id, owner).await;
      add_member_with_role(&pool, workspace_id, external, "External").await;

      let (_, owner_token) = create_mcp_key(
        &state,
        owner,
        &[
          "read:workspaces",
          "read:docs",
          "write:docs",
          "read:document_graph",
          "read:databases",
          "write:databases",
        ],
      )
      .await;
      let (_, ext_token) = create_mcp_key(
        &state,
        external,
        &["read:workspaces", "read:docs", "read:document_graph", "read:databases"],
      )
      .await;
      let (_, docs_only_token) = create_mcp_key(&state, owner, &["read:docs"]).await;
      let (_, graph_only_token) = create_mcp_key(&state, owner, &["read:document_graph"]).await;
      let (_, outsider_token) = create_mcp_key(&state, outsider, &["read:docs", "read:databases"]).await;

      // Seed folder + tag + catalog metadata types/statuses.
      let folder = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "folder_create",
          json!({
            "workspace_id": workspace_id,
            "name": "Engineering",
            "idempotency_key": format!("p4-folder-{}", Uuid::new_v4().simple())
          }),
        )
        .await,
        "folder_create",
      );
      let folder_id = folder["folder"]["id"].as_str().expect("folder id").to_string();

      let tag = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "workspace_tag_create",
          json!({
            "workspace_id": workspace_id,
            "name": "PlatformCore",
            "color_role": "tag.blue",
            "idempotency_key": format!("p4-tag-{}", Uuid::new_v4().simple())
          }),
        )
        .await,
        "workspace_tag_create",
      );
      let tag_id = tag["id"].as_str().expect("tag id").to_string();

      let catalog = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "document_metadata_catalog_get",
          json!({ "workspace_id": workspace_id }),
        )
        .await,
        "document_metadata_catalog_get",
      );
      let doc_type = catalog["documentTypes"]
        .as_array()
        .and_then(|arr| arr.first())
        .expect("seeded workspace document type");
      let doc_type_id = doc_type["id"].as_str().expect("document type id").to_string();
      let doc_type_key = doc_type["key"].as_str().expect("document type key").to_string();
      let doc_type_label = doc_type["label"].as_str().expect("document type label").to_string();
      let catalog_status_values = catalog["statusValues"]
        .as_array()
        .expect("seeded workspace status values");

      // Create 5 pages:
      // - doc_target (placed in Engineering folder, tagged PlatformCore, alias "Project Orion", has doc_type + status)
      // - doc_mention (unlinked mention of "Project Orion", granted to External)
      // - doc_hop (hop-2 target linked from doc_linked)
      // - doc_linked (explicitly links to doc_target -> excluded from unlinked mentions; links to doc_hop)
      // - doc_private (mentions "Project Orion" & placed in Engineering folder, NOT granted to External -> ACL-redacted!)
      let doc_target = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "create_page",
          json!({
            "workspace_id": workspace_id,
            "title": "Orion Architecture Spec",
            "content_markdown": "Orion telemetry pipeline specification for core search."
          }),
        )
        .await,
        "create_page",
      );
      let target_ext = doc_target["externalId"].as_str().unwrap().to_string();
      let target_id = doc_internal_id(&pool, workspace_id, &target_ext).await;
      place_doc_in_folder(&app, &owner_token, workspace_id, &folder_id, &target_ext).await;

      let doc_mention = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "create_page",
          json!({
            "workspace_id": workspace_id,
            "title": "Quarterly Ops Notes",
            "content_markdown": "We reviewed Project Orion readiness and telemetry pipeline checks today."
          }),
        )
        .await,
        "create_page",
      );
      let mention_ext = doc_mention["externalId"].as_str().unwrap().to_string();
      let mention_id = doc_internal_id(&pool, workspace_id, &mention_ext).await;

      let doc_hop = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "create_page",
          json!({
            "workspace_id": workspace_id,
            "title": "Telemetry Storage Runbook",
            "content_markdown": "Deep storage runbook linked at hop 2."
          }),
        )
        .await,
        "create_page",
      );
      let hop_ext = doc_hop["externalId"].as_str().unwrap().to_string();
      let hop_id = doc_internal_id(&pool, workspace_id, &hop_ext).await;

      let doc_linked = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "create_page",
          json!({
            "workspace_id": workspace_id,
            "title": "Linked Release Checklist",
            "content_markdown": "Checklist referencing Orion and hop 2 runbook."
          }),
        )
        .await,
        "create_page",
      );
      let linked_ext = doc_linked["externalId"].as_str().unwrap().to_string();
      let linked_id = doc_internal_id(&pool, workspace_id, &linked_ext).await;

      // Insert real native links: doc_linked -> doc_target and doc_linked -> doc_hop (hop is depth 2 from target).
      structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "document_reference_insert",
          json!({
            "workspace_id": workspace_id,
            "external_id": linked_ext,
            "target_external_id": target_ext,
            "label": "Project Orion",
            "idempotency_key": format!("p4-ref-1-{}", Uuid::new_v4().simple())
          }),
        )
        .await,
        "document_reference_insert",
      );
      structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "document_reference_insert",
          json!({
            "workspace_id": workspace_id,
            "external_id": linked_ext,
            "target_external_id": hop_ext,
            "label": "Telemetry Storage Runbook",
            "idempotency_key": format!("p4-ref-2-{}", Uuid::new_v4().simple())
          }),
        )
        .await,
        "document_reference_insert",
      );

      let doc_private = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "create_page",
          json!({
            "workspace_id": workspace_id,
            "title": "Confidential Orion Audit",
            "content_markdown": "Confidential audit mentioning Project Orion and telemetry pipeline."
          }),
        )
        .await,
        "create_page",
      );
      let private_ext = doc_private["externalId"].as_str().unwrap().to_string();
      let private_id = doc_internal_id(&pool, workspace_id, &private_ext).await;
      place_doc_in_folder(&app, &owner_token, workspace_id, &folder_id, &private_ext).await;

      // Tag target + private, assign metadata + alias on target, set due date on target.
      for ext in [&target_ext, &private_ext] {
        structured_ok_checked(
          &mcp_tool_call(
            &app,
            &owner_token,
            "document_tags_set",
            json!({
              "workspace_id": workspace_id,
              "external_id": ext,
              "tag_ids": [tag_id],
              "idempotency_key": format!("p4-tagset-{ext}")
            }),
          )
          .await,
          "document_tags_set",
        );
      }

      let target_meta = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "doc_metadata_get",
          json!({ "workspace_id": workspace_id, "external_id": target_ext }),
        )
        .await,
        "doc_metadata_get",
      );
      let review_due = (Utc::now() + Duration::days(3)).to_rfc3339();
      let updated_target_meta = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "doc_metadata_update",
          json!({
            "workspace_id": workspace_id,
            "external_id": target_ext,
            "idempotency_key": format!("p4-meta-{}", Uuid::new_v4().simple()),
            "patch": {
              "expectedMetadataRevision": target_meta["documentMetadata"]["metadata_revision"],
              "documentTypeId": doc_type_id,
              "reviewDueAt": review_due,
              "responsibleUserId": owner
            }
          }),
        )
        .await,
        "doc_metadata_update",
      );
      let effective_status_id = updated_target_meta["documentMetadata"]["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["key"] == "status")
        .and_then(|f| f["reference"]["id"].as_str())
        .expect("effective status reference id");
      let effective_status = catalog_status_values
        .iter()
        .find(|s| s["id"].as_str() == Some(effective_status_id))
        .expect("effective status in catalog");
      let next_active_status = catalog_status_values
        .iter()
        .find(|s| {
          s["schemaId"] == effective_status["schemaId"]
            && s["id"] != effective_status["id"]
            && s["isActive"] == true
        })
        .unwrap_or(effective_status);
      if next_active_status["id"] != effective_status["id"] {
        structured_ok_checked(
          &mcp_tool_call(
            &app,
            &owner_token,
            "doc_metadata_transition",
            json!({
              "workspace_id": workspace_id,
              "external_id": target_ext,
              "to": next_active_status["key"].as_str().unwrap(),
              "idempotency_key": format!("p4-meta-tr-{}", Uuid::new_v4().simple())
            }),
          )
          .await,
          "doc_metadata_transition",
        );
      }
      let status_id = next_active_status["id"].as_str().expect("status id").to_string();
      let status_key = next_active_status["key"].as_str().expect("status key").to_string();
      let status_label = next_active_status["label"].as_str().expect("status label").to_string();
      structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "doc_custom_properties_update",
          json!({
            "workspace_id": workspace_id,
            "external_id": target_ext,
            "idempotency_key": format!("p4-alias-{}", Uuid::new_v4().simple()),
            "aliases": ["Project Orion"]
          }),
        )
        .await,
        "doc_custom_properties_update",
      );

      // Grant External Reader ONLY on doc_target and doc_mention (NOT doc_private, NOT doc_hop).
      grant_doc_role(&pool, target_id, external, "Reader").await;
      grant_doc_role(&pool, mention_id, external, "Reader").await;

      // Populate search index and document graph deterministically (no background worker in test).
      let now = Utc::now();
      let platform_core_tag = WorkspaceTagSearchProjection {
        id: Uuid::parse_str(&tag_id).expect("tag uuid"),
        name: "PlatformCore".to_string(),
        slug: "platformcore".to_string(),
        color_role: WorkspaceTagColorRole::Blue,
      };
      for (id, title, body, tags) in [
        (
          target_id,
          "Orion Architecture Spec",
          "Orion telemetry pipeline specification for core search.",
          vec![platform_core_tag.clone()],
        ),
        (
          mention_id,
          "Quarterly Ops Notes",
          "We reviewed Project Orion readiness and telemetry pipeline checks today.",
          Vec::new(),
        ),
        (
          linked_id,
          "Linked Release Checklist",
          "Checklist referencing Project Orion and hop 2 runbook.",
          Vec::new(),
        ),
        (
          hop_id,
          "Telemetry Storage Runbook",
          "Deep storage runbook linked at hop 2.",
          Vec::new(),
        ),
        (
          private_id,
          "Confidential Orion Audit",
          "Confidential audit mentioning Project Orion and telemetry pipeline.",
          vec![platform_core_tag],
        ),
      ] {
        search_repo
          .upsert_search_doc(&SearchDocument {
            workspace_id,
            doc_id: id,
            title: title.to_string(),
            plain_text: body.to_string(),
            workspace_tags: tags,
            search_vector: None,
            updated_at: now,
          })
          .await
          .expect("upsert search_doc");
      }
      let graph = state.document_graph_service().expect("graph service");
      for id in [target_id, mention_id, linked_id, hop_id, private_id] {
        graph.reindex_document_now(workspace_id, id).await.expect("reindex graph doc");
      }

      // 1a. Default search_docs keeps untouched contract (no extra hybrid keys when default args used).
      let default_search = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "search_docs",
          json!({ "workspace_id": workspace_id, "query": "telemetry" }),
        )
        .await,
        "search_docs",
      );
      assert!(default_search.get("search_mode").is_none());
      assert!(default_search["results"].as_array().unwrap().len() >= 2);

      // 1b. Operator search (`tag:` + `folder:` + `alias:` + `status:` + `type:`) & structured filters + pagination.
      let op_search = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "search_docs",
          json!({
            "workspace_id": workspace_id,
            "query": format!("tag:PlatformCore folder:Engineering alias:\"Project Orion\" status:{status_key} type:{doc_type_key}"),
            "sort_by": "updated_at",
            "sort_direction": "asc"
          }),
        )
        .await,
        "search_docs",
      );
      let op_ids: Vec<&str> = op_search["results"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["externalId"].as_str())
        .collect();
      assert_eq!(op_ids, vec![target_ext.as_str()]);

      let filtered_page1 = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "search_docs",
          json!({
            "workspace_id": workspace_id,
            "query": "",
            "folder_id": folder_id,
            "tags": ["PlatformCore"],
            "doc_kinds": ["content"],
            "sort_by": "updated_at",
            "sort_direction": "asc",
            "limit": 1
          }),
        )
        .await,
        "search_docs",
      );
      assert_eq!(filtered_page1["results"].as_array().unwrap().len(), 1);
      assert_eq!(filtered_page1["total_count"], 1);
      assert_eq!(filtered_page1["exhausted"], false);
      let next_cursor = filtered_page1["next_cursor"].as_str().expect("next_cursor");
      let filtered_page2 = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "search_docs",
          json!({
            "workspace_id": workspace_id,
            "query": "",
            "folder_id": folder_id,
            "tags": ["PlatformCore"],
            "doc_kinds": ["content"],
            "sort_by": "updated_at",
            "sort_direction": "asc",
            "limit": 1,
            "cursor": next_cursor
          }),
        )
        .await,
        "search_docs",
      );
      assert_eq!(filtered_page2["results"].as_array().unwrap().len(), 1);
      assert_eq!(filtered_page2["exhausted"], true);
      assert_ne!(
        filtered_page1["results"][0]["externalId"],
        filtered_page2["results"][0]["externalId"]
      );

      // 1c. Hybrid semantic search graceful fallback when embedding provider is unavailable.
      let hybrid = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "search_docs",
          json!({
            "workspace_id": workspace_id,
            "query": "telemetry",
            "use_semantic_search": true
          }),
        )
        .await,
        "search_docs",
      );
      assert_eq!(hybrid["semantic_applied"], false);
      assert!(hybrid["semantic_fallback_reason"].as_str().is_some_and(|s| !s.is_empty()));
      assert!(!hybrid["results"].as_array().unwrap().is_empty());

      // 1d. Strict ACL redaction on search_docs for External member.
      let ext_search = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &ext_token,
          "search_docs",
          json!({
            "workspace_id": workspace_id,
            "query": "",
            "folder_id": folder_id,
            "tags": ["PlatformCore"]
          }),
        )
        .await,
        "search_docs",
      );
      let ext_ids: Vec<&str> = ext_search["results"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["externalId"].as_str())
        .collect();
      assert_eq!(ext_ids, vec![target_ext.as_str()]);
      assert_eq!(ext_search["total_count"], 1);

      // 1e. Filter-only MCP search_docs (no free text) must admit searchable `guide` docs
      // both with explicit `doc_kinds: ["guide"]` and with default SearchableContent scope.
      let guide_ext = format!("guide-{}", Uuid::new_v4().simple());
      let guide_id = Uuid::new_v4();
      sqlx::query(
        "INSERT INTO docs (id, workspace_id, external_id, title, doc_kind, created_at, updated_at)
         VALUES ($1, $2, $3, 'Workspace Guide Runbook', 'guide', now(), now())",
      )
      .bind(guide_id)
      .bind(workspace_id)
      .bind(&guide_ext)
      .execute(&pool)
      .await
      .expect("seed guide doc for filter-only MCP search_docs");
      sqlx::query(
        "INSERT INTO doc_snapshots (doc_id, workspace_id, payload, last_sequence)
         VALUES ($1, $2, '\\x00'::bytea, 1)",
      )
      .bind(guide_id)
      .bind(workspace_id)
      .execute(&pool)
      .await
      .expect("materialize guide doc snapshot");
      let guide_only = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "search_docs",
          json!({
            "workspace_id": workspace_id,
            "query": "",
            "doc_kinds": ["guide"]
          }),
        )
        .await,
        "search_docs",
      );
      let guide_only_ids: Vec<&str> = guide_only["results"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["externalId"].as_str())
        .collect();
      assert_eq!(guide_only_ids, vec![guide_ext.as_str()]);
      let default_filter_only = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "search_docs",
          json!({
            "workspace_id": workspace_id,
            "query": "",
            "editor_kind": "standard",
            "limit": 50
          }),
        )
        .await,
        "search_docs",
      );
      let default_filter_ids: Vec<&str> = default_filter_only["results"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["externalId"].as_str())
        .collect();
      assert!(
        default_filter_ids.contains(&guide_ext.as_str()),
        "default filter-only search_docs must include guide docs: {default_filter_ids:?}"
      );
      sqlx::query("DELETE FROM docs WHERE id = $1")
        .bind(guide_id)
        .execute(&pool)
        .await
        .expect("cleanup temporary guide doc");

      // 2. document_metadata_index_query: filters, dual-projection summary, cursor pagination, ACL.
      let meta_idx_envelope = mcp_tool_call(
        &app,
        &owner_token,
        "document_metadata_index_query",
        json!({
          "workspace_id": workspace_id,
          "doc_kinds": ["content"],
          "document_type_ids": [doc_type_id],
          "status_ids": [status_id],
          "tag_ids": [tag_id],
          "review_due_before": (Utc::now() + Duration::days(7)).to_rfc3339()
        }),
      )
      .await;
      let meta_idx = structured_ok_checked(&meta_idx_envelope, "document_metadata_index_query");
      assert_eq!(meta_idx["totalMatched"], 1);
      assert_eq!(meta_idx["items"][0]["externalId"], target_ext);
      let summary_text = meta_idx_envelope["result"]["content"][0]["text"]
        .as_str()
        .expect("dual-projection summary text");
      assert!(
        summary_text.contains("Metadata index"),
        "expected compact summary: {summary_text}"
      );

      let ext_meta_idx = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &ext_token,
          "document_metadata_index_query",
          json!({ "workspace_id": workspace_id, "doc_kinds": ["content"], "limit": 1 }),
        )
        .await,
        "document_metadata_index_query",
      );
      assert_eq!(ext_meta_idx["totalMatched"], 2);
      assert_eq!(ext_meta_idx["exhausted"], false);
      let ext_meta_page2 = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &ext_token,
          "document_metadata_index_query",
          json!({
            "workspace_id": workspace_id,
            "doc_kinds": ["content"],
            "limit": 1,
            "cursor": ext_meta_idx["nextCursor"]
          }),
        )
        .await,
        "document_metadata_index_query",
      );
      assert_eq!(ext_meta_page2["exhausted"], true);
      let ext_meta_ids: Vec<&str> = [
        ext_meta_idx["items"][0]["externalId"].as_str(),
        ext_meta_page2["items"][0]["externalId"].as_str(),
      ]
      .into_iter()
      .flatten()
      .collect();
      assert!(!ext_meta_ids.contains(&private_ext.as_str()));
      assert!(ext_meta_ids.contains(&target_ext.as_str()));

      // 3. database_search: databases + rows, database_id filter, scope & membership denial.
      let db_services = state.database_services().expect("database services");
      let created_db = db_services
        .definition
        .create_database(
          owner,
          workspace_id,
          "Orion Incidents Tracker".to_string(),
          None,
          InitialDatabaseViewKind::Table,
        )
        .await
        .expect("create test database");
      let db_id = created_db.database.id;
      structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "database_row_create",
          json!({
            "database_id": db_id,
            "title": "Orion Latency Spike Mitigation",
            "idempotency_key": format!("p4-dbrow-{}", Uuid::new_v4().simple())
          }),
        )
        .await,
        "database_row_create",
      );

      let db_search = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "database_search",
          json!({ "workspace_id": workspace_id, "query": "Orion" }),
        )
        .await,
        "database_search",
      );
      assert!(
        db_search["databases"]
          .as_array()
          .unwrap()
          .iter()
          .any(|d| d["databaseId"] == db_id.to_string())
      );
      assert!(
        db_search["rows"]
          .as_array()
          .unwrap()
          .iter()
          .any(|r| r["title"] == "Orion Latency Spike Mitigation")
      );

      let db_search_scoped = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "database_search",
          json!({ "workspace_id": workspace_id, "database_id": db_id, "query": "Latency" }),
        )
        .await,
        "database_search",
      );
      assert_eq!(db_search_scoped["rows"].as_array().unwrap().len(), 1);
      assert_mcp_error(
        &mcp_tool_call(
          &app,
          &docs_only_token,
          "database_search",
          json!({ "workspace_id": workspace_id, "query": "Orion" }),
        )
        .await,
        "database_search (missing read:databases scope)",
      );
      assert_mcp_error(
        &mcp_tool_call(
          &app,
          &outsider_token,
          "database_search",
          json!({ "workspace_id": workspace_id, "query": "Orion" }),
        )
        .await,
        "database_search (non-member)",
      );

      // 4. rag_context_match: graceful fallback when embeddings unconfigured + membership denial.
      let rag = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "rag_context_match",
          json!({ "workspace_id": workspace_id, "query": "Orion telemetry pipeline", "limit": 5 }),
        )
        .await,
        "rag_context_match",
      );
      assert_eq!(rag["embeddingStatus"]["configured"], false);
      assert_eq!(rag["embeddingStatus"]["available"], false);
      assert!(
        rag["embeddingStatus"]["unavailableReason"]
          .as_str()
          .is_some_and(|s| !s.is_empty())
      );
      assert!(rag["docs"].as_array().unwrap().is_empty());
      assert!(rag["files"].as_array().unwrap().is_empty());
      assert_mcp_error(
        &mcp_tool_call(
          &app,
          &outsider_token,
          "rag_context_match",
          json!({ "workspace_id": workspace_id, "query": "Orion" }),
        )
        .await,
        "rag_context_match (non-member)",
      );

      // 5. document_unlinked_mentions: finds alias mention, excludes linked doc, ACL-redacts private doc, enforces BOTH scopes.
      let mentions = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "document_unlinked_mentions",
          json!({ "workspace_id": workspace_id, "external_id": target_ext }),
        )
        .await,
        "document_unlinked_mentions",
      );
      let mention_source_ids: Vec<&str> = mentions["mentions"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|m| m["sourceExternalId"].as_str())
        .collect();
      assert!(
        mention_source_ids.contains(&mention_ext.as_str()),
        "expected unlinked mention from Quarterly Ops Notes: {mention_source_ids:?}"
      );
      assert!(
        mention_source_ids.contains(&private_ext.as_str()),
        "owner must see unlinked mention from Confidential Orion Audit: {mention_source_ids:?}"
      );
      assert!(
        !mention_source_ids.contains(&linked_ext.as_str()),
        "already-linked doc must be excluded from unlinked mentions: {mention_source_ids:?}"
      );

      let ext_mentions = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &ext_token,
          "document_unlinked_mentions",
          json!({ "workspace_id": workspace_id, "external_id": target_ext }),
        )
        .await,
        "document_unlinked_mentions",
      );
      let ext_mention_ids: Vec<&str> = ext_mentions["mentions"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|m| m["sourceExternalId"].as_str())
        .collect();
      assert!(ext_mention_ids.contains(&mention_ext.as_str()));
      assert!(
        !ext_mention_ids.contains(&private_ext.as_str()),
        "External must not see private mentioning doc: {ext_mention_ids:?}"
      );

      // Dual-scope enforcement: missing read:document_graph OR missing read:docs must fail.
      assert_mcp_error(
        &mcp_tool_call(
          &app,
          &docs_only_token,
          "document_unlinked_mentions",
          json!({ "workspace_id": workspace_id, "external_id": target_ext }),
        )
        .await,
        "document_unlinked_mentions (missing read:document_graph)",
      );
      assert_mcp_error(
        &mcp_tool_call(
          &app,
          &graph_only_token,
          "document_unlinked_mentions",
          json!({ "workspace_id": workspace_id, "external_id": target_ext }),
        )
        .await,
        "document_unlinked_mentions (missing read:docs)",
      );

      // 6. Expanded document_graph_read: default contract vs depth=2 + include_orphans + metadata_filter + include_index_status + ACL.
      let default_graph = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "document_graph_read",
          json!({ "workspace_id": workspace_id, "external_id": target_ext }),
        )
        .await,
        "document_graph_read",
      );
      assert!(default_graph.get("indexStatus").is_none());

      let expanded_graph = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "document_graph_read",
          json!({
            "workspace_id": workspace_id,
            "external_id": target_ext,
            "depth": 2,
            "include_orphans": true,
            "include_index_status": true
          }),
        )
        .await,
        "document_graph_read",
      );
      assert!(expanded_graph.get("indexStatus").is_some());
      let graph_node_ext_ids: Vec<&str> = expanded_graph["graph"]["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|n| n["externalId"].as_str())
        .collect();
      assert!(
        graph_node_ext_ids.contains(&hop_ext.as_str()),
        "depth=2 focus traversal must reach hop-2 node: {graph_node_ext_ids:?}"
      );

      let filtered_graph = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "document_graph_read",
          json!({
            "workspace_id": workspace_id,
            "include_orphans": true,
            "metadata_filter": {
              "document_types": [doc_type_label],
              "statuses": [status_label]
            }
          }),
        )
        .await,
        "document_graph_read",
      );
      let filtered_node_ids: Vec<&str> = filtered_graph["graph"]["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|n| n["externalId"].as_str())
        .collect();
      assert!(
        filtered_node_ids.contains(&target_ext.as_str()),
        "metadata_filter must retain target doc: {filtered_node_ids:?}"
      );

      let ext_graph = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &ext_token,
          "document_graph_read",
          json!({
            "workspace_id": workspace_id,
            "include_orphans": true,
            "include_index_status": true
          }),
        )
        .await,
        "document_graph_read",
      );
      let ext_graph_ids: Vec<&str> = ext_graph["graph"]["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|n| n["externalId"].as_str())
        .collect();
      assert!(!ext_graph_ids.contains(&private_ext.as_str()));
      assert!(!ext_graph_ids.contains(&hop_ext.as_str()));
    })
    .catch_unwind()
    .await;

    helpers::cleanup_workspaces(&pool, &[workspace_id]).await;
    helpers::cleanup_users(&pool, &[owner, external, outsider]).await;
    if let Err(payload) = result {
      std::panic::resume_unwind(payload);
    }
  });
}

// ─── MCP-FC-15: Metadata Catalog, Custom Properties & Review Planning ───

#[test]
fn mcp_phase4_metadata_catalog_custom_properties_and_review_planning() {
  helpers::block_on_large_stack("mcp-phase4-fc15", || async {
    let (app, pool, _auth_store, state, _search_repo) = setup_phase4_mcp_app().await;
    let owner = helpers::create_user(&pool, &format!("p4-m-own-{}", Uuid::new_v4().simple()), true).await;
    let collaborator = helpers::create_user(&pool, &format!("p4-m-col-{}", Uuid::new_v4().simple()), false).await;
    let workspace_id = helpers::create_workspace(&pool, owner).await;

    let result = AssertUnwindSafe(async {
      helpers::create_workspace_root_doc(&pool, workspace_id, owner).await;
      add_member_with_role(&pool, workspace_id, collaborator, "Collaborator").await;

      let (_, owner_token) = create_mcp_key(&state, owner, &["read:workspaces", "read:docs", "write:docs"]).await;
      let (_, collab_token) =
        create_mcp_key(&state, collaborator, &["read:workspaces", "read:docs", "write:docs"]).await;

      // 1. Catalog discovery -> doc_metadata_update -> doc_metadata_transition.
      let catalog_env = mcp_tool_call(
        &app,
        &owner_token,
        "document_metadata_catalog_get",
        json!({ "workspace_id": workspace_id }),
      )
      .await;
      let catalog = structured_ok_checked(&catalog_env, "document_metadata_catalog_get");
      let catalog_summary = catalog_env["result"]["content"][0]["text"]
        .as_str()
        .expect("dual-projection summary");
      assert!(
        catalog_summary.contains("Metadata catalog"),
        "expected compact catalog summary: {catalog_summary}"
      );
      assert!(!catalog["documentTypes"].as_array().unwrap().is_empty());
      assert!(!catalog["statusSchemas"].as_array().unwrap().is_empty());
      assert!(!catalog["statusValues"].as_array().unwrap().is_empty());
      let status_transitions = catalog["statusTransitions"]
        .as_array()
        .expect("seeded status transitions in catalog");
      assert!(!status_transitions.is_empty(), "expected seeded status transitions");
      assert!(
        catalog_summary.contains("transition(s)"),
        "expected transition count in catalog summary: {catalog_summary}"
      );
      assert!(!catalog["fieldDefinitions"].as_array().unwrap().is_empty());

      let doc_type = &catalog["documentTypes"][0];
      let doc_type_id = doc_type["id"].as_str().unwrap().to_string();

      let page = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "create_page",
          json!({
            "workspace_id": workspace_id,
            "title": "Governance Control Matrix",
            "content_markdown": "Security and compliance baseline."
          }),
        )
        .await,
        "create_page",
      );
      let external_id = page["externalId"].as_str().unwrap().to_string();

      let before_meta = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "doc_metadata_get",
          json!({ "workspace_id": workspace_id, "external_id": external_id }),
        )
        .await,
        "doc_metadata_get",
      );
      let review_due = (Utc::now() + Duration::days(10)).to_rfc3339();
      let updated_meta = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "doc_metadata_update",
          json!({
            "workspace_id": workspace_id,
            "external_id": external_id,
            "idempotency_key": format!("p4-meta-upd-{}", Uuid::new_v4().simple()),
            "patch": {
              "expectedMetadataRevision": before_meta["documentMetadata"]["metadata_revision"],
              "documentTypeId": doc_type_id,
              "responsibleUserId": owner,
              "reviewDueAt": review_due
            }
          }),
        )
        .await,
        "doc_metadata_update",
      );
      assert_eq!(
        updated_meta["documentMetadata"]["fields"]
          .as_array()
          .unwrap()
          .iter()
          .find(|f| f["key"] == "documentType")
          .and_then(|f| f["reference"]["id"].as_str()),
        Some(doc_type_id.as_str())
      );

      let current_status_id = updated_meta["documentMetadata"]["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["key"] == "status")
        .and_then(|f| f["reference"]["id"].as_str())
        .expect("effective source status id");
      let allowed_transition = status_transitions
        .iter()
        .find(|tr| tr["fromStatusId"].as_str() == Some(current_status_id))
        .expect("at least one allowed outgoing transition from current status in catalog");
      assert!(
        allowed_transition["fromStatusKey"]
          .as_str()
          .is_some_and(|key| !key.is_empty())
      );
      assert!(allowed_transition["requiredMetadataFields"].is_array());
      assert!(allowed_transition["requiredRoles"].is_array());
      assert!(allowed_transition["createsVersion"].as_str().is_some());
      assert!(allowed_transition["dateEnforcement"].as_str().is_some());

      let next_key = allowed_transition["toStatusKey"]
        .as_str()
        .expect("toStatusKey on allowed transition");
      let expected_to_status_id = allowed_transition["toStatusId"]
        .as_str()
        .expect("toStatusId on allowed transition");
      let expected_okf_status = allowed_transition["toOkfStatus"]
        .as_str()
        .expect("toOkfStatus on allowed transition");
      let transitioned = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "doc_metadata_transition",
          json!({
            "workspace_id": workspace_id,
            "external_id": external_id,
            "to": next_key,
            "idempotency_key": format!("p4-meta-tr-{}", Uuid::new_v4().simple())
          }),
        )
        .await,
        "doc_metadata_transition",
      );
      assert_eq!(transitioned["toStatusId"].as_str(), Some(expected_to_status_id));
      assert!(transitioned.get("validation").is_some());
      let okf_after_transition = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "read_doc",
          json!({
            "workspace_id": workspace_id,
            "external_id": external_id,
            "representation": "markdown",
            "include_okf_frontmatter": true
          }),
        )
        .await,
        "read_doc",
      );
      assert_eq!(
        okf_after_transition["okf"]["frontmatter"]["status"].as_str(),
        Some(expected_okf_status),
        "OKF projected status should reflect the transitioned native status mapping"
      );

      // 2. Custom properties + aliases + OKF declarations roundtrip & replay idempotency.
      let cp_idem = format!("p4-cp-{}", Uuid::new_v4().simple());
      let cp_args = json!({
        "workspace_id": workspace_id,
        "external_id": external_id,
        "idempotency_key": cp_idem,
        "aliases": ["Control Matrix", "GCM-01"],
        "properties": [
          { "key": "owner_team", "valueType": "text", "textValue": "Platform Security" },
          { "key": "severity_rank", "valueType": "number", "numberValue": 2.0 },
          { "key": "customer_facing", "valueType": "checkbox", "boolValue": true },
          { "key": "effective_date", "valueType": "date", "dateValue": "2026-06-15" },
          { "key": "frameworks", "valueType": "list", "listValues": ["ISO-27001", "SOC2"] }
        ],
        "okf_declarations": {
          "description": "Canonical governance matrix",
          "stale_after": "2026-12-31",
          "generated": { "by": "system:myoxus", "at": "2026-06-01" },
          "sources": [{ "id": "s1", "resource": "https://example.com/policy", "title": "Policy" }]
        }
      });
      let cp_first = structured_ok_checked(
        &mcp_tool_call(&app, &owner_token, "doc_custom_properties_update", cp_args.clone()).await,
        "doc_custom_properties_update",
      );
      let cp_replay = structured_ok_checked(
        &mcp_tool_call(&app, &owner_token, "doc_custom_properties_update", cp_args).await,
        "doc_custom_properties_update",
      );
      assert_eq!(cp_first, cp_replay, "same idempotency_key must replay identically");

      let cp_read = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "doc_custom_properties_get",
          json!({ "workspace_id": workspace_id, "external_id": external_id }),
        )
        .await,
        "doc_custom_properties_get",
      );
      assert_eq!(cp_read["aliases"], json!(["Control Matrix", "GCM-01"]));
      assert_eq!(cp_read["properties"].as_array().unwrap().len(), 5);
      assert_eq!(cp_read["okfDeclarations"]["stale_after"], "2026-12-31");
      assert_eq!(cp_read["okfDeclarations"]["description"], "Canonical governance matrix");

      // 2b. Reject server-projected x-myoxus-* override.
      let reserved_err = assert_mcp_error(
        &mcp_tool_call(
          &app,
          &owner_token,
          "doc_custom_properties_update",
          json!({
            "workspace_id": workspace_id,
            "external_id": external_id,
            "idempotency_key": format!("p4-cp-res-{}", Uuid::new_v4().simple()),
            "okf_declarations": { "x-myoxus-doc-id": "spoofed" }
          }),
        )
        .await,
        "doc_custom_properties_update (x-myoxus-* override)",
      );
      assert!(
        reserved_err.contains("x-myoxus-"),
        "expected server-projected key rejection: {reserved_err}"
      );

      // 2c. Actor-aware field lock enforcement (LRN-20260525-METADATA-POLICY-MUST-BE-ACTOR-AWARE-SERVER-SIDE):
      // `reviewDueAt` has `document_edit_role = 'responsible_user'`; non-responsible Collaborator
      // cannot mutate `okf_declarations.stale_after` and DB `docs.meta` stays untouched.
      assert_mcp_error(
        &mcp_tool_call(
          &app,
          &collab_token,
          "doc_custom_properties_update",
          json!({
            "workspace_id": workspace_id,
            "external_id": external_id,
            "idempotency_key": format!("p4-cp-lock-{}", Uuid::new_v4().simple()),
            "okf_declarations": { "stale_after": "2030-01-01" }
          }),
        )
        .await,
        "doc_custom_properties_update (actor-aware stale_after lock)",
      );
      let after_denied = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "doc_custom_properties_get",
          json!({ "workspace_id": workspace_id, "external_id": external_id }),
        )
        .await,
        "doc_custom_properties_get",
      );
      assert_eq!(
        after_denied["okfDeclarations"]["stale_after"], "2026-12-31",
        "denied actor-aware lock must leave docs.meta untouched"
      );

      // 2d. Reject doc_custom_properties_update on DocKind::Overview document.
      let overview_page = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "create_page",
          json!({
            "workspace_id": workspace_id,
            "title": "Workspace Intro Overview",
            "content_markdown": "Overview intro"
          }),
        )
        .await,
        "create_page",
      );
      let overview_ext = overview_page["externalId"].as_str().unwrap().to_string();
      let overview_id = doc_internal_id(&pool, workspace_id, &overview_ext).await;
      sqlx::query("UPDATE docs SET doc_kind = 'overview' WHERE id = $1")
        .bind(overview_id)
        .execute(&pool)
        .await
        .expect("mark doc as overview");
      assert_mcp_error(
        &mcp_tool_call(
          &app,
          &owner_token,
          "doc_custom_properties_update",
          json!({
            "workspace_id": workspace_id,
            "external_id": overview_ext,
            "idempotency_key": format!("p4-cp-ov-{}", Uuid::new_v4().simple()),
            "aliases": ["Forbidden Alias"]
          }),
        )
        .await,
        "doc_custom_properties_update (DocKind::Overview)",
      );

      // 3. doc_review_planning_get & doc_review_planning_configure (stale conflict + replay idempotency).
      let planning = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "doc_review_planning_get",
          json!({ "workspace_id": workspace_id, "external_id": external_id }),
        )
        .await,
        "doc_review_planning_get",
      );
      let current_rev = planning["metadataRevision"].as_i64().expect("metadataRevision");
      assert!(planning["sourceDeadline"].as_str().is_some());

      // Stale revision must fail with conflict.
      assert_mcp_error(
        &mcp_tool_call(
          &app,
          &owner_token,
          "doc_review_planning_configure",
          json!({
            "workspace_id": workspace_id,
            "external_id": external_id,
            "expected_metadata_revision": current_rev + 99,
            "enabled": true,
            "idempotency_key": format!("p4-rev-stale-{}", Uuid::new_v4().simple())
          }),
        )
        .await,
        "doc_review_planning_configure (stale revision)",
      );

      // Valid configure + idempotent replay (including DRV10-03 extended planning options).
      let rev_idem = format!("p4-rev-cfg-{}", Uuid::new_v4().simple());
      let rev_args = json!({
        "workspace_id": workspace_id,
        "external_id": external_id,
        "expected_metadata_revision": current_rev,
        "enabled": true,
        "lead_days": 7,
        "renewal_interval": { "amount": 6, "unit": "months" },
        "renew_valid_until": false,
        "auto_transition_status": true,
        "auto_version_on_approval": true,
        "create_handover_task": false,
        "idempotency_key": rev_idem
      });
      let configured = structured_ok_checked(
        &mcp_tool_call(&app, &owner_token, "doc_review_planning_configure", rev_args.clone()).await,
        "doc_review_planning_configure",
      );
      assert_eq!(configured["enabled"], true);
      assert_eq!(configured["leadDays"], 7);
      assert_eq!(configured["renewalInterval"], json!({ "amount": 6, "unit": "months" }));
      assert_eq!(configured["renewValidUntil"], false);
      assert_eq!(configured["autoTransitionStatus"], true);
      assert_eq!(configured["autoVersionOnApproval"], true);
      assert_eq!(configured["createHandoverTask"], false);
      let configured_replay = structured_ok_checked(
        &mcp_tool_call(&app, &owner_token, "doc_review_planning_configure", rev_args).await,
        "doc_review_planning_configure",
      );
      assert_eq!(configured, configured_replay);

      // Re-read via doc_review_planning_get to verify durable extended options projection.
      let planning_after = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "doc_review_planning_get",
          json!({ "workspace_id": workspace_id, "external_id": external_id }),
        )
        .await,
        "doc_review_planning_get",
      );
      assert_eq!(planning_after["leadDays"], 7);
      assert_eq!(
        planning_after["renewalInterval"],
        json!({ "amount": 6, "unit": "months" })
      );
      assert_eq!(planning_after["autoTransitionStatus"], true);
      assert_eq!(planning_after["autoVersionOnApproval"], true);
      assert_eq!(planning_after["createHandoverTask"], false);

      // Disable again cleanly.
      let rev_after_enable = configured["metadataRevision"].as_i64().unwrap();
      let disabled = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "doc_review_planning_configure",
          json!({
            "workspace_id": workspace_id,
            "external_id": external_id,
            "expected_metadata_revision": rev_after_enable,
            "enabled": false,
            "idempotency_key": format!("p4-rev-off-{}", Uuid::new_v4().simple())
          }),
        )
        .await,
        "doc_review_planning_configure",
      );
      assert_eq!(disabled["enabled"], false);
    })
    .catch_unwind()
    .await;

    helpers::cleanup_workspaces(&pool, &[workspace_id]).await;
    helpers::cleanup_users(&pool, &[owner, collaborator]).await;
    if let Err(payload) = result {
      std::panic::resume_unwind(payload);
    }
  });
}

// ─── MCP-FC-16: Full OKF v0.3 Validate, Export, Bearer Download, Import, Log & Verification ───

#[test]
fn mcp_phase4_okf_bundle_validate_export_import_log_and_verification() {
  helpers::block_on_large_stack("mcp-phase4-fc16", || async {
    let (app, pool, auth_store, state, _search_repo) = setup_phase4_mcp_app().await;
    let owner = helpers::create_user(&pool, &format!("p4-okf-own-{}", Uuid::new_v4().simple()), true).await;
    let owner_session = helpers::create_session(&auth_store, owner).await;
    let collaborator = helpers::create_user(&pool, &format!("p4-okf-col-{}", Uuid::new_v4().simple()), false).await;
    let external = helpers::create_user(&pool, &format!("p4-okf-ext-{}", Uuid::new_v4().simple()), false).await;
    let source_ws = helpers::create_workspace(&pool, owner).await;
    let target_ws = helpers::create_workspace(&pool, owner).await;

    let result = AssertUnwindSafe(async {
      helpers::create_workspace_root_doc(&pool, source_ws, owner).await;
      helpers::create_workspace_root_doc(&pool, target_ws, owner).await;
      add_member_with_role(&pool, source_ws, collaborator, "Collaborator").await;
      add_member_with_role(&pool, source_ws, external, "External").await;

      let (_, owner_token) = create_mcp_key(
        &state,
        owner,
        &["read:workspaces", "read:docs", "write:docs", "read:blobs"],
      )
      .await;
      let (_, collab_token) = create_mcp_key(&state, collaborator, &["read:docs", "write:docs"]).await;
      let (_, ext_token) = create_mcp_key(&state, external, &["read:docs"]).await;
      let (_, no_docs_scope_token) = create_mcp_key(&state, owner, &["read:workspaces"]).await;

      let folder = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "folder_create",
          json!({
            "workspace_id": source_ws,
            "name": "KnowledgeBase",
            "idempotency_key": format!("p4-okf-fld-{}", Uuid::new_v4().simple())
          }),
        )
        .await,
        "folder_create",
      );
      let folder_id = folder["folder"]["id"].as_str().unwrap().to_string();

      let doc_verified = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "create_page",
          json!({
            "workspace_id": source_ws,
            "title": "Backup Restore Procedure",
            "content_markdown": "# Backup Restore\n\nFollow the verified recovery checklist."
          }),
        )
        .await,
        "create_page",
      );
      let verified_ext = doc_verified["externalId"].as_str().unwrap().to_string();
      let verified_id = doc_internal_id(&pool, source_ws, &verified_ext).await;
      place_doc_in_folder(&app, &owner_token, source_ws, &folder_id, &verified_ext).await;

      let doc_stale_private = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "create_page",
          json!({
            "workspace_id": source_ws,
            "title": "Legacy Network Diagram",
            "content_markdown": "Outdated diagram awaiting replacement."
          }),
        )
        .await,
        "create_page",
      );
      let stale_ext = doc_stale_private["externalId"].as_str().unwrap().to_string();

      // Mark doc_stale_private as stale + deprecated in OKF declarations (owner-only; External has no grant).
      structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "doc_custom_properties_update",
          json!({
            "workspace_id": source_ws,
            "external_id": stale_ext,
            "idempotency_key": format!("p4-okf-stale-{}", Uuid::new_v4().simple()),
            "okf_declarations": {
              "status": "deprecated",
              "stale_after": "2020-01-01"
            }
          }),
        )
        .await,
        "doc_custom_properties_update",
      );

      // Set responsibleUserId on doc_verified to owner so actor-aware lock on next_review_at is active.
      let v_meta = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "doc_metadata_get",
          json!({ "workspace_id": source_ws, "external_id": verified_ext }),
        )
        .await,
        "doc_metadata_get",
      );
      structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "doc_metadata_update",
          json!({
            "workspace_id": source_ws,
            "external_id": verified_ext,
            "idempotency_key": format!("p4-okf-resp-{}", Uuid::new_v4().simple()),
            "patch": {
              "expectedMetadataRevision": v_meta["documentMetadata"]["metadata_revision"],
              "responsibleUserId": owner
            }
          }),
        )
        .await,
        "doc_metadata_update",
      );

      // Grant External Reader ONLY on doc_verified.
      grant_doc_role(&pool, verified_id, external, "Reader").await;

      // 1. okf_verification_record: actor-aware lock denial for non-responsible Collaborator leaves docs.meta untouched.
      assert_mcp_error(
        &mcp_tool_call(
          &app,
          &collab_token,
          "okf_verification_record",
          json!({
            "workspace_id": source_ws,
            "external_id": verified_ext,
            "idempotency_key": format!("p4-okf-v-deny-{}", Uuid::new_v4().simple()),
            "method": "manual_review",
            "next_review_at": "2027-06-30T00:00:00Z"
          }),
        )
        .await,
        "okf_verification_record (actor-aware review lock)",
      );
      let cp_before = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "doc_custom_properties_get",
          json!({ "workspace_id": source_ws, "external_id": verified_ext }),
        )
        .await,
        "doc_custom_properties_get",
      );
      assert!(
        cp_before["okfDeclarations"].get("verified").is_none(),
        "denied verification must not write docs.meta.okf.verified"
      );

      // 1b. Owner records verification with next_review_at + idempotent replay.
      let ver_idem = format!("p4-okf-ver-{}", Uuid::new_v4().simple());
      let ver_args = json!({
        "workspace_id": source_ws,
        "external_id": verified_ext,
        "idempotency_key": ver_idem,
        "verified_by": "human:alice-reviewer",
        "verified_at": "2026-06-15T10:30:00Z",
        "method": "drill_execution",
        "evidence": "Verified recovery drill #42 in staging",
        "next_review_at": "2027-06-15T00:00:00Z"
      });
      let ver_first = structured_ok_checked(
        &mcp_tool_call(&app, &owner_token, "okf_verification_record", ver_args.clone()).await,
        "okf_verification_record",
      );
      assert_eq!(ver_first["verifiedCount"], 1);
      assert_eq!(ver_first["recorded"]["verifiedBy"], "human:alice-reviewer");
      assert_eq!(ver_first["recorded"]["method"], "drill_execution");
      assert_eq!(ver_first["nextReviewAt"], "2027-06-15T00:00:00Z");

      let ver_replay = structured_ok_checked(
        &mcp_tool_call(&app, &owner_token, "okf_verification_record", ver_args).await,
        "okf_verification_record",
      );
      assert_eq!(ver_first, ver_replay);

      // 1c. Verify read_doc(representation="markdown", include_okf_frontmatter=true) reflects attestation cleanly!
      let read_okf = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "read_doc",
          json!({
            "workspace_id": source_ws,
            "external_id": verified_ext,
            "representation": "markdown",
            "include_okf_frontmatter": true
          }),
        )
        .await,
        "read_doc",
      );
      let okf_fm = &read_okf["okf"]["frontmatter"];
      assert!(
        okf_fm["stale_after"]
          .as_str()
          .is_some_and(|v| v.starts_with("2027-06-15")),
        "expected OKF frontmatter stale_after for 2027-06-15, got: {:?}",
        okf_fm["stale_after"]
      );
      let verified_entries = okf_fm["verified"].as_array().expect("okf.frontmatter.verified array");
      assert_eq!(verified_entries.len(), 1);
      assert_eq!(verified_entries[0]["by"], "human:alice-reviewer");
      assert_eq!(verified_entries[0]["at"], "2026-06-15T10:30:00Z");
      assert_eq!(verified_entries[0]["method"], "drill_execution");
      assert_eq!(
        verified_entries[0]["evidence"],
        "Verified recovery drill #42 in staging"
      );
      let diagnostics = read_okf["okf"]["diagnostics"].as_array().unwrap();
      assert!(
        !diagnostics
          .iter()
          .any(|d| d.as_str() == Some("noncanonical_verification_declaration")),
        "verification attestation must have zero verification diagnostics: {diagnostics:?}"
      );

      // 2. okf_bundle_validate: workspace scope + folder scope + dual-projection summary + ACL redaction.
      let val_ws_env = mcp_tool_call(
        &app,
        &owner_token,
        "okf_bundle_validate",
        json!({ "workspace_id": source_ws, "include_log": true }),
      )
      .await;
      let val_ws = structured_ok_checked(&val_ws_env, "okf_bundle_validate");
      let val_summary_text = val_ws_env["result"]["content"][0]["text"]
        .as_str()
        .expect("dual-projection summary");
      assert!(
        val_summary_text.contains("OKF v0.3 validation"),
        "expected compact validation summary: {val_summary_text}"
      );
      assert_eq!(val_ws["conceptInventory"]["totalConcepts"], 2);
      assert_eq!(val_ws["conceptInventory"]["unverifiedCount"], 1);
      assert_eq!(val_ws["conceptInventory"]["staleCount"], 1);
      assert_eq!(val_ws["conceptInventory"]["deprecatedCount"], 1);

      let val_folder = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "okf_bundle_validate",
          json!({ "workspace_id": source_ws, "folder_id": folder_id }),
        )
        .await,
        "okf_bundle_validate",
      );
      assert_eq!(val_folder["conceptInventory"]["totalConcepts"], 1);
      assert_eq!(val_folder["conceptInventory"]["unverifiedCount"], 0);
      assert_eq!(val_folder["conceptInventory"]["staleCount"], 0);

      // External lacks full workspace read / BlobsList authority -> WorkspaceExportCapture fails closed
      // with PERMISSION_DENIED so unreadable documents are never leaked in OKF bundle validation or export.
      assert_mcp_error(
        &mcp_tool_call(
          &app,
          &ext_token,
          "okf_bundle_validate",
          json!({ "workspace_id": source_ws }),
        )
        .await,
        "okf_bundle_validate (External fail-closed ACL denial)",
      );
      assert_mcp_error(
        &mcp_tool_call(
          &app,
          &ext_token,
          "okf_bundle_export",
          json!({ "workspace_id": source_ws }),
        )
        .await,
        "okf_bundle_export (External fail-closed ACL denial)",
      );

      // 3. okf_bundle_export + Bearer-authenticated REST download + invalid Bearer no-cookie-fallback.
      let exported = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "okf_bundle_export",
          json!({
            "workspace_id": source_ws,
            "folder_id": folder_id,
            "include_log": true,
            "inline_base64": true
          }),
        )
        .await,
        "okf_bundle_export",
      );
      let download_path = exported["downloadPath"].as_str().expect("downloadPath");
      assert_eq!(download_path, format!("/api/workspaces/{source_ws}/export/okf-bundle"));
      let inline_bytes = BASE64
        .decode(exported["dataBase64"].as_str().expect("dataBase64"))
        .expect("decode okf zip base64");
      assert_eq!(&inline_bytes[0..4], b"PK\x03\x04");
      assert_eq!(inline_bytes.len(), exported["sizeBytes"].as_u64().unwrap() as usize);
      assert_eq!(
        hex::encode(Sha256::digest(&inline_bytes)),
        exported["sha256"].as_str().unwrap()
      );

      // Verify exported ZIP validates cleanly with myoxus_okf::validate_bundle.
      let mut archive = zip::ZipArchive::new(Cursor::new(&inline_bytes)).expect("open okf zip");
      let mut bundle_input = myoxus_okf::OkfBundleInput::default();
      for i in 0..archive.len() {
        let mut entry = archive.by_index(i).expect("zip entry");
        if entry.is_dir() {
          continue;
        }
        let path = entry.name().expect("zip entry name").into_owned();
        if path.ends_with(".md") {
          let mut content = String::new();
          entry.read_to_string(&mut content).expect("read markdown zip entry");
          bundle_input
            .markdown_files
            .push(myoxus_okf::OkfBundleFile { path, content });
        } else {
          bundle_input.asset_paths.push(path);
        }
      }
      let report = myoxus_okf::validate_bundle(&bundle_input);
      assert!(
        report.is_valid(),
        "exported OKF v0.3 bundle must pass validator: {:?}",
        report.findings
      );

      // 3b. Real HTTP POST download with MCP Bearer token (`read:docs`).
      let bearer_resp = app
        .clone()
        .oneshot(
          Request::builder()
            .method("POST")
            .uri(download_path)
            .header(header::AUTHORIZATION, format!("Bearer {owner_token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
              json!({ "folderId": folder_id, "includeLog": true }).to_string(),
            ))
            .expect("okf bearer download request"),
        )
        .await
        .expect("okf bearer download response");
      assert_eq!(bearer_resp.status(), StatusCode::OK);
      assert_eq!(
        bearer_resp
          .headers()
          .get("x-myoxus-okf-documents")
          .and_then(|v| v.to_str().ok()),
        Some("1")
      );
      let downloaded = body_bytes(bearer_resp).await;
      assert_eq!(&downloaded[0..4], b"PK\x03\x04");

      // 3c. Explicit invalid Bearer MUST fail (401) even with a valid session cookie (no fallback).
      let invalid_bearer_resp = app
        .clone()
        .oneshot(
          Request::builder()
            .method("POST")
            .uri(download_path)
            .header(header::AUTHORIZATION, "Bearer myoxus_invalid_token_value")
            .header(header::COOKIE, format!("affine_session={owner_session}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from("{}"))
            .expect("invalid bearer request"),
        )
        .await
        .expect("invalid bearer response");
      assert_eq!(invalid_bearer_resp.status(), StatusCode::UNAUTHORIZED);

      // 3d. Valid Bearer missing `read:docs` scope MUST fail (403).
      let missing_scope_resp = app
        .clone()
        .oneshot(
          Request::builder()
            .method("POST")
            .uri(download_path)
            .header(header::AUTHORIZATION, format!("Bearer {no_docs_scope_token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from("{}"))
            .expect("missing scope request"),
        )
        .await
        .expect("missing scope response");
      assert_eq!(missing_scope_resp.status(), StatusCode::FORBIDDEN);

      // 4. okf_bundle_import: upload exported .okf.zip as workspace blob in target_ws, preview dry_run=true, then apply dry_run=false.
      let blob_key = format!("uploads/okf-import-{}.okf.zip", Uuid::new_v4().simple());
      let blob_sha = hex::encode(Sha256::digest(&inline_bytes));
      state
        .blob_service()
        .upload_single_part_blob(
          target_ws,
          &blob_key,
          Bytes::from(inline_bytes),
          "application/zip",
          Some("application/zip".to_string()),
          Some(&blob_sha),
        )
        .await
        .expect("upload okf bundle blob");

      let target_docs_before: i64 =
        sqlx::query_scalar("SELECT count(*) FROM docs WHERE workspace_id = $1 AND NOT is_workspace_root")
          .bind(target_ws)
          .fetch_one(&pool)
          .await
          .expect("count target docs before");
      assert_eq!(target_docs_before, 0);

      let dry_run = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "okf_bundle_import",
          json!({
            "workspace_id": target_ws,
            "blob_key": blob_key,
            "dry_run": true,
            "idempotency_key": format!("p4-okf-dry-{}", Uuid::new_v4().simple())
          }),
        )
        .await,
        "okf_bundle_import",
      );
      assert_eq!(dry_run["dryRun"], true);
      assert_eq!(dry_run["applied"], false);
      assert_eq!(dry_run["applyAllowed"], true);
      assert!(dry_run["conceptCount"].as_u64().unwrap() >= 1);

      let target_docs_after_dry: i64 =
        sqlx::query_scalar("SELECT count(*) FROM docs WHERE workspace_id = $1 AND NOT is_workspace_root")
          .bind(target_ws)
          .fetch_one(&pool)
          .await
          .expect("count target docs after dry_run");
      assert_eq!(target_docs_after_dry, 0, "dry_run=true must perform zero DB writes");

      let apply_idem = format!("p4-okf-apply-{}", Uuid::new_v4().simple());
      let apply_args = json!({
        "workspace_id": target_ws,
        "blob_key": blob_key,
        "dry_run": false,
        "idempotency_key": apply_idem
      });
      let applied = structured_ok_checked(
        &mcp_tool_call(&app, &owner_token, "okf_bundle_import", apply_args.clone()).await,
        "okf_bundle_import",
      );
      assert_eq!(applied["dryRun"], false);
      assert_eq!(applied["applied"], true);
      assert!(!applied["importedDocumentExternalIds"].as_array().unwrap().is_empty());

      let applied_replay = structured_ok_checked(
        &mcp_tool_call(&app, &owner_token, "okf_bundle_import", apply_args).await,
        "okf_bundle_import",
      );
      assert_eq!(applied, applied_replay, "apply import must replay idempotently");

      let target_docs_after_apply: i64 =
        sqlx::query_scalar("SELECT count(*) FROM docs WHERE workspace_id = $1 AND NOT is_workspace_root")
          .bind(target_ws)
          .fetch_one(&pool)
          .await
          .expect("count target docs after apply");
      assert!(target_docs_after_apply >= 1, "apply import must persist documents");

      // 5. okf_log_read: named version + fallback, newest-first Markdown, no frontmatter, no emails, ACL redaction.
      structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "doc_version_create",
          json!({
            "workspace_id": source_ws,
            "external_id": verified_ext,
            "label": "v1.0-verified"
          }),
        )
        .await,
        "doc_version_create",
      );

      let log_owner = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &owner_token,
          "okf_log_read",
          json!({ "workspace_id": source_ws, "include_lifecycle_fallback": true }),
        )
        .await,
        "okf_log_read",
      );
      let log_md = log_owner["markdown"].as_str().expect("okf_log_read markdown");
      assert!(!log_md.starts_with("---"), "log.md must NOT contain YAML frontmatter");
      assert!(
        !log_md.contains('@'),
        "log.md must NEVER leak email addresses: {log_md}"
      );
      assert!(log_owner["entryCount"].as_u64().unwrap() >= 2);
      assert!(
        log_owner["entries"]
          .as_array()
          .unwrap()
          .iter()
          .any(|e| e["title"] == "Backup Restore Procedure" && e["kind"] == "Version"),
        "expected named version entry in log: {}",
        log_owner["entries"]
      );

      let log_ext = structured_ok_checked(
        &mcp_tool_call(
          &app,
          &ext_token,
          "okf_log_read",
          json!({ "workspace_id": source_ws, "include_lifecycle_fallback": true }),
        )
        .await,
        "okf_log_read",
      );
      assert!(
        !log_ext["markdown"].as_str().unwrap().contains("Legacy Network Diagram"),
        "External must not see private document entries in okf_log_read"
      );
    })
    .catch_unwind()
    .await;

    helpers::cleanup_workspaces(&pool, &[source_ws, target_ws]).await;
    helpers::cleanup_users(&pool, &[owner, collaborator, external]).await;
    if let Err(payload) = result {
      std::panic::resume_unwind(payload);
    }
  });
}
