// SPDX-License-Identifier: AGPL-3.0-or-later
//! End-to-end PostgreSQL + HTTP MCP integration tests for Phase 6 operational
//! capabilities (`MCP-FC-22` & `MCP-FC-23`):
//! - `MCP-FC-22` XWS: `workspace_content_op_{preflight,execute,status,undo}`
//!   with dual-workspace ACL enforcement, workbook rejection preservation,
//!   idempotency replay, and real Copy / Move / Undo execution.
//! - `MCP-FC-22` Git Sync: `git_sync_{status,runs_list,bindings_list,conflicts_list,trigger,conflict_resolve}`
//!   with scope + `SettingsRead`/`SettingsUpdate` + live document ACL
//!   enforcement, idempotency replay protection, cross-workspace isolation, and
//!   strict credential/secret redaction.
//! - `MCP-FC-23` Inbox & Activity: `notification_{list,mark_read,mark_all_read}`
//!   cursor pagination & strict `auth.user_id` scoping,
//!   `workspace_recent_activity_list` per-doc `DocAction::Read` filtering,
//!   `doc_audit_list` `DocAction::Read` enforcement & audit log redaction,
//!   and `user_preferences_get` read-only owner scoping.
//! - `MCP-FC-23` Branding & PDF Settings: `workspace_branding_get`,
//!   `workspace_theme_catalog_list`, `document_branding_{get,update}`, and
//!   `pdf_export_settings_{get,update}` with `SettingsRead`/`SettingsUpdate`
//!   enforcement & idempotency replay.
//! - `MCP-FC-23` Audio Transcription: `tools/list` visibility gating (hidden
//!   when STT is unconfigured and fail-closed on direct call; visible &
//!   callable end-to-end when STT is configured & enabled).

use std::collections::BTreeSet;
use std::future::IntoFuture;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use axum::body::{Body, Bytes};
use axum::http::{Request, StatusCode, header};
use axum::routing::post;
use axum::{Json, Router};
use chrono::Utc;
use http_body_util::BodyExt;
use myoxus_application::api_key::ApiKeyService;
use myoxus_application::audit::AuditRecorder;
use myoxus_application::document_metadata::DocumentMetadataService;
use myoxus_application::workspace_content_operation::authorization::WorkspaceContentAuthorizer;
use myoxus_application::workspace_content_operation::control::WorkspaceContentControlService;
use myoxus_application::workspace_content_operation::coordination::{
  WorkspaceContentClusterCoordinator, WorkspaceContentCoordinationResult, WorkspaceContentQueuePort,
};
use myoxus_application::workspace_content_operation::copy::{
  WorkspaceContentCopyExecutor, WorkspaceContentCopySourceService,
};
use myoxus_application::workspace_content_operation::move_publication::WorkspaceContentMovePublicationService;
use myoxus_application::workspace_content_operation::organizer_stage::WorkspaceContentOrganizerStageExecutor;
use myoxus_application::workspace_content_operation::publication::{
  WorkspaceContentCopyPublicationService, WorkspaceContentOrganizerRevisionService,
};
use myoxus_application::workspace_content_operation::reconcile::{
  WorkspaceContentReconcileExecutor, WorkspaceContentReconcileSourceService,
};
use myoxus_application::workspace_content_operation::worker::{
  WorkspaceContentWorkerEnvelope, WorkspaceContentWorkerPort, WorkspaceContentWorkerService,
};
use myoxus_domain::git_sync::{
  AuthMethod, ConflictResolution, ConflictType, GitSyncBinding, GitSyncConflict, GitSyncFileBinding,
  GitSyncFileConflict, GitSyncProfile, GitSyncRun, GitSyncRunSource, GitSyncSourceFormat, RunStatus, SyncDirection,
  TriggerMode,
};
use myoxus_domain::ids::WorkspaceContentOperationId;
use myoxus_domain::workspace_content_operation::WorkspaceContentOperationKind;
use myoxus_infrastructure::api_key::SqlxApiKeyStore;
use myoxus_infrastructure::audit::PgAuditLogStore;
use myoxus_infrastructure::auth::SqlxAuthStore;
use myoxus_infrastructure::document_metadata::PgDocumentMetadataRepository;
use myoxus_infrastructure::git_sync::SqlxGitSyncStore;
use myoxus_infrastructure::pdf_export::{
  PdfBlobStore, PgPdfTemplateRepository, PgPdfWorkspaceBrandAssetRepository, PgPdfWorkspaceTemplateAssignmentRepository,
};
use myoxus_infrastructure::workspace_content_operation::{
  PgWorkspaceContentAuthorizationSource, PgWorkspaceContentCopyPublicationRepository, PgWorkspaceContentGraphSource,
  PgWorkspaceContentMovePublicationRepository, PgWorkspaceContentOperationRepository,
  PgWorkspaceContentRedirectRepository,
};
use myoxus_worker::{
  JobHandler, QueueConfig, RedisQueue, RuntimeConfig, WorkerRuntime,
  job::{Job, JobError},
};
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

use crate::helpers;

const TEST_ORIGIN: &str = "https://phase6-ops-test.myoxus.example";
const TEST_HOST: &str = "phase6-ops-test.myoxus.example";

struct NoopXwsQueue;

#[async_trait]
impl WorkspaceContentQueuePort for NoopXwsQueue {
  async fn wake(&self, _operation_id: WorkspaceContentOperationId) -> WorkspaceContentCoordinationResult<()> {
    Ok(())
  }

  async fn wake_git(&self, _operation_id: WorkspaceContentOperationId) -> WorkspaceContentCoordinationResult<()> {
    Ok(())
  }
}

fn test_redis_queue(prefix: &str) -> RedisQueue {
  let redis_url = std::env::var("TEST_REDIS_URL").unwrap_or_else(|_| "redis://127.0.0.1:6380".to_string());
  RedisQueue::new(&redis_url, format!("{prefix}-{}", Uuid::new_v4().simple())).expect("build test RedisQueue")
}

async fn setup_phase6_mcp_app_with_config(
  configure: impl FnOnce(&mut myoxus_api::config::AppConfig),
) -> (
  Router,
  PgPool,
  Arc<SqlxAuthStore>,
  myoxus_api::state::ApiState,
  Arc<WorkspaceContentWorkerService>,
) {
  let (_, pool, auth_store, state) = helpers::setup_app_with_config_override_and_state(|cfg| {
    cfg.server.origin = TEST_ORIGIN.to_string();
    cfg.mcp.enabled = true;
    configure(cfg);
  })
  .await;

  let audit_store = Arc::new(PgAuditLogStore::new(pool.clone()));
  let doc_metadata_service = DocumentMetadataService::new(Arc::new(PgDocumentMetadataRepository::new(pool.clone())));
  let xws_repo = Arc::new(PgWorkspaceContentOperationRepository::new(
    pool.clone(),
    helpers::database_starter_catalog(),
  ));
  let xws_coordinator = Arc::new(WorkspaceContentClusterCoordinator::new(
    xws_repo.clone(),
    Arc::new(NoopXwsQueue),
    None,
    None,
  ));
  let xws_control = Arc::new(WorkspaceContentControlService::new(
    xws_repo.clone(),
    xws_repo.clone(),
    xws_repo.clone(),
    xws_repo.clone(),
    Arc::new(PgWorkspaceContentGraphSource::new(pool.clone(), state.doc().clone())),
    Arc::new(WorkspaceContentAuthorizer::new(
      state.permission_service(),
      PgWorkspaceContentAuthorizationSource::new(pool.clone()),
    )),
    xws_coordinator,
    xws_repo.clone(),
    state.storage().clone(),
    AuditRecorder::new(audit_store.clone()),
  ));

  let pdf_storage = myoxus_infrastructure::storage::StorageAdapter::new_fs("./test-storage").expect("storage");
  let pdf_blob_store = Arc::new(PdfBlobStore::new(pdf_storage.operator()));
  let pdf_icc_repo = Arc::new(myoxus_infrastructure::pdf_export::PgPdfIccProfileRepository::new(
    pool.clone(),
  ));
  myoxus_infrastructure::pdf_export::seed_system_icc_profiles(pdf_icc_repo, pdf_blob_store.clone())
    .await
    .expect("seed system ICC profiles");
  let queue = test_redis_queue("mcp-p6");

  let clean_overrides = myoxus_api::config_reload::ConfigOverrides::from_sources(
    &state.config_file_baseline,
    &std::collections::HashMap::new(),
  );
  let state = state
    .with_config_overrides(clean_overrides)
    .with_audit_recorder(AuditRecorder::new(audit_store))
    .with_api_key_service(ApiKeyService::new(Arc::new(SqlxApiKeyStore::new(pool.clone()))))
    .with_document_metadata_service(doc_metadata_service.clone())
    .with_workspace_content_control_service(xws_control)
    .with_pdf_blob_store(pdf_blob_store)
    .with_pdf_template_repo(Arc::new(PgPdfTemplateRepository::new(pool.clone())))
    .with_pdf_assignment_repo(Arc::new(PgPdfWorkspaceTemplateAssignmentRepository::new(pool.clone())))
    .with_pdf_brand_repo(Arc::new(PgPdfWorkspaceBrandAssetRepository::new(pool.clone())))
    .with_redis_queue(queue);

  let instance_id = Uuid::new_v4();
  let redirect_repo = Arc::new(PgWorkspaceContentRedirectRepository::new(
    pool.clone(),
    state.doc().clone(),
  ));
  let copy_source = Arc::new(
    WorkspaceContentCopySourceService::new(
      state.doc().clone(),
      state.blob_service(),
      state.permission_service(),
      doc_metadata_service,
    )
    .with_reference_repository(redirect_repo.clone()),
  );
  let reconcile_source = Arc::new(WorkspaceContentReconcileSourceService::new(None, None, None));
  let organizer_stage = Arc::new(WorkspaceContentOrganizerStageExecutor::new(
    xws_repo.clone(),
    xws_repo.clone(),
    state.doc().clone(),
    state.permission_service(),
    state.storage().clone(),
    redirect_repo,
  ));
  let copy_publication = Arc::new(
    WorkspaceContentCopyPublicationService::new(
      xws_repo.clone(),
      xws_repo.clone(),
      reconcile_source.clone(),
      state.storage().clone(),
      Arc::new(PgWorkspaceContentCopyPublicationRepository::new(
        pool.clone(),
        state.storage().clone(),
        helpers::database_starter_catalog(),
      )),
    )
    .with_organizer(
      organizer_stage,
      Arc::new(WorkspaceContentOrganizerRevisionService::new(state.doc().clone())),
    ),
  );
  let move_publication = Arc::new(
    WorkspaceContentMovePublicationService::new(
      xws_repo.clone(),
      xws_repo.clone(),
      state.permission_service(),
      xws_repo.clone(),
      xws_repo.clone(),
      state.doc().clone(),
      Arc::new(PgWorkspaceContentMovePublicationRepository::new(
        pool.clone(),
        state.storage().clone(),
        helpers::database_starter_catalog(),
      )),
      instance_id.to_string(),
    )
    .with_extract(xws_repo.clone(), state.storage().clone()),
  );
  let worker = Arc::new(
    WorkspaceContentWorkerService::new(xws_repo.clone(), instance_id)
      .with_semantic_executor(
        WorkspaceContentOperationKind::Copy,
        Arc::new(
          WorkspaceContentCopyExecutor::new(xws_repo.clone(), xws_repo.clone(), copy_source, state.storage().clone())
            .with_reconciler(Arc::new(WorkspaceContentReconcileExecutor::new(
              xws_repo.clone(),
              xws_repo.clone(),
              reconcile_source,
              state.storage().clone(),
            )))
            .with_publication(copy_publication, instance_id.to_string()),
        ),
      )
      .with_semantic_executor(WorkspaceContentOperationKind::Move, move_publication.clone())
      .with_semantic_executor(WorkspaceContentOperationKind::ExtractFolder, move_publication),
  );

  let app = myoxus_api::build_router_for_mcp_integration_tests(state.clone());
  (app, pool, auth_store, state, worker)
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

async fn mcp_rpc(app: &Router, token: &str, method: &str, params: Value) -> Value {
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
            "method": method,
            "params": params,
          })
          .to_string(),
        ))
        .expect("build MCP request"),
    )
    .await
    .expect("send MCP request");
  assert_eq!(resp.status(), StatusCode::OK, "HTTP status for MCP method {method}");
  body_json(resp).await
}

async fn mcp_tool_call(app: &Router, token: &str, name: &str, arguments: Value) -> Value {
  mcp_rpc(
    app,
    token,
    "tools/call",
    json!({ "name": name, "arguments": arguments }),
  )
  .await
}

async fn mcp_list_all_tool_names(app: &Router, token: &str) -> BTreeSet<String> {
  let mut cursor: Option<String> = None;
  let mut names = BTreeSet::new();
  loop {
    let params = match &cursor {
      Some(c) => json!({ "cursor": c }),
      None => json!({}),
    };
    let envelope = mcp_rpc(app, token, "tools/list", params).await;
    assert!(envelope.get("error").is_none(), "tools/list returned error: {envelope}");
    let result = &envelope["result"];
    for tool in result["tools"].as_array().expect("tools array") {
      names.insert(tool["name"].as_str().expect("tool name").to_string());
    }
    cursor = result.get("nextCursor").and_then(Value::as_str).map(ToOwned::to_owned);
    if cursor.is_none() {
      break;
    }
  }
  names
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
      format!("phase6-test-{}", Uuid::new_v4().simple()),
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

fn minimal_wav_1s() -> Vec<u8> {
  let size = 16_000_u32;
  let mut v = Vec::new();
  v.extend_from_slice(b"RIFF");
  v.extend_from_slice(&(36 + size).to_le_bytes());
  v.extend_from_slice(b"WAVEfmt ");
  v.extend_from_slice(&16_u32.to_le_bytes());
  v.extend_from_slice(&1_u16.to_le_bytes());
  v.extend_from_slice(&1_u16.to_le_bytes());
  v.extend_from_slice(&8_000_u32.to_le_bytes());
  v.extend_from_slice(&16_000_u32.to_le_bytes());
  v.extend_from_slice(&2_u16.to_le_bytes());
  v.extend_from_slice(&16_u16.to_le_bytes());
  v.extend_from_slice(b"data");
  v.extend_from_slice(&size.to_le_bytes());
  v.resize(44 + size as usize, 0);
  v
}

// ─── 1. MCP-FC-22: XWS Copy, Move, Undo, Dual-Workspace ACL & Workbook Rejection

#[tokio::test]
async fn inv_mcp_phase6_xws_copy_move_undo_acl_and_workbook_rejection() {
  let (app, pool, _auth, state, worker) = setup_phase6_mcp_app_with_config(|_| {}).await;

  let owner = helpers::create_user(&pool, &format!("p6-xws-own-{}", Uuid::new_v4().simple()), false).await;
  let source_only = helpers::create_user(&pool, &format!("p6-xws-src-{}", Uuid::new_v4().simple()), false).await;
  let reader = helpers::create_user(&pool, &format!("p6-xws-rdr-{}", Uuid::new_v4().simple()), false).await;

  let source_ws = helpers::create_workspace(&pool, owner).await;
  let target_ws = helpers::create_workspace(&pool, owner).await;
  helpers::create_workspace_root_doc(&pool, source_ws, owner).await;
  helpers::create_workspace_root_doc(&pool, target_ws, owner).await;

  add_member_with_role(&pool, source_ws, source_only, "Collaborator").await;
  add_member_with_role(&pool, source_ws, reader, "Reader").await;
  add_member_with_role(&pool, target_ws, reader, "Reader").await;

  let (_, owner_token) = create_mcp_key(&state, owner, &["read:docs", "write:docs", "read:workspaces"]).await;
  let (_, owner_readonly_token) = create_mcp_key(&state, owner, &["read:docs"]).await;
  let (_, source_only_token) = create_mcp_key(&state, source_only, &["read:docs", "write:docs"]).await;
  let (_, reader_token) = create_mcp_key(&state, reader, &["read:docs", "write:docs"]).await;

  // Create one normal Page and one native Workbook in source_ws.
  let page_copy = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "create_page",
      json!({
        "workspace_id": source_ws,
        "title": "XWS Copyable Page",
        "content_markdown": "# XWS Copyable Page\n\nCarried across workspaces."
      }),
    )
    .await,
    "create_page(copy)",
  );
  let copy_ext_id = page_copy["externalId"].as_str().expect("externalId").to_string();

  let page_move = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "create_page",
      json!({
        "workspace_id": source_ws,
        "title": "XWS Moveable Page",
        "content_markdown": "# XWS Moveable Page\n\nMoved and undone cleanly."
      }),
    )
    .await,
    "create_page(move)",
  );
  let move_ext_id = page_move["externalId"].as_str().expect("externalId").to_string();

  let wb = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "workbook_create",
      json!({
        "workspace_id": source_ws,
        "title": "XWS Rejected Workbook",
        "idempotency_key": format!("p6-wb-{}", Uuid::new_v4().simple()),
        "sheets": [{ "name": "Sheet1", "rows": [["A", "B"], [1, 2]] }]
      }),
    )
    .await,
    "workbook_create",
  );
  let wb_ext_id = wb["externalId"].as_str().expect("workbook externalId").to_string();

  // 1. Workbook rejection must remain preserved on XWS preflight.
  let wb_err = assert_is_tool_error(
    &mcp_tool_call(
      &app,
      &owner_token,
      "workspace_content_op_preflight",
      json!({
        "kind": "copy",
        "source_workspace_id": source_ws,
        "target_workspace_id": target_ws,
        "resources": [{ "kind": "document", "id": wb_ext_id }]
      }),
    )
    .await,
    "workspace_content_op_preflight(workbook rejected)",
  );
  assert!(
    wb_err.to_string().contains("XWS_SELECTED_RESOURCE_UNSUPPORTED"),
    "expected workbook rejection code, got: {wb_err}"
  );

  // 2. Dual-workspace ACL: user without target_ws membership is denied on preflight.
  assert_is_tool_error(
    &mcp_tool_call(
      &app,
      &source_only_token,
      "workspace_content_op_preflight",
      json!({
        "kind": "copy",
        "source_workspace_id": source_ws,
        "target_workspace_id": target_ws,
        "resources": [{ "kind": "document", "id": copy_ext_id }]
      }),
    )
    .await,
    "workspace_content_op_preflight(no target membership)",
  );

  // 3. Dual-workspace ACL: Reader on both workspaces sees permission_denied blocker
  //    and cannot execute.
  let reader_preflight = structured_ok(
    &mcp_tool_call(
      &app,
      &reader_token,
      "workspace_content_op_preflight",
      json!({
        "kind": "copy",
        "source_workspace_id": source_ws,
        "target_workspace_id": target_ws,
        "resources": [{ "kind": "document", "id": copy_ext_id }]
      }),
    )
    .await,
    "workspace_content_op_preflight(reader)",
  );
  assert!(
    reader_preflight["blockers"]
      .as_array()
      .expect("blockers")
      .iter()
      .any(|b| b.as_str() == Some("permission_denied")),
    "Reader must receive permission_denied blocker: {reader_preflight}"
  );
  assert_is_tool_error(
    &mcp_tool_call(
      &app,
      &reader_token,
      "workspace_content_op_execute",
      json!({
        "operation_id": reader_preflight["operation"]["id"],
        "revision": reader_preflight["revision"],
        "idempotency_key": format!("p6-rdr-exec-{}", Uuid::new_v4().simple())
      }),
    )
    .await,
    "workspace_content_op_execute(reader blocked)",
  );

  // 4. Owner COPY preflight -> scope-denied without write:docs -> execute + replay -> worker -> status.
  let copy_preflight = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_readonly_token,
      "workspace_content_op_preflight",
      json!({
        "kind": "copy",
        "source_workspace_id": source_ws,
        "target_workspace_id": target_ws,
        "resources": [{ "kind": "document", "id": copy_ext_id }]
      }),
    )
    .await,
    "workspace_content_op_preflight(copy)",
  );
  assert_eq!(copy_preflight["blockers"].as_array().unwrap().len(), 0);
  let copy_op_id = Uuid::parse_str(copy_preflight["operation"]["id"].as_str().unwrap()).unwrap();
  let copy_rev = copy_preflight["revision"].as_str().unwrap().to_string();

  assert_is_tool_error(
    &mcp_tool_call(
      &app,
      &owner_readonly_token,
      "workspace_content_op_execute",
      json!({
        "operation_id": copy_op_id,
        "revision": copy_rev,
        "idempotency_key": format!("p6-ro-exec-{}", Uuid::new_v4().simple())
      }),
    )
    .await,
    "workspace_content_op_execute(read-only scope denied)",
  );

  let copy_exec_key = format!("p6-copy-exec-{}", Uuid::new_v4().simple());
  let copy_exec_1 = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "workspace_content_op_execute",
      json!({
        "operation_id": copy_op_id,
        "revision": copy_rev,
        "idempotency_key": copy_exec_key
      }),
    )
    .await,
    "workspace_content_op_execute(copy)",
  );
  assert_eq!(copy_exec_1["status"], "queued");
  let copy_exec_replay = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "workspace_content_op_execute",
      json!({
        "operation_id": copy_op_id,
        "revision": copy_rev,
        "idempotency_key": copy_exec_key
      }),
    )
    .await,
    "workspace_content_op_execute(copy replay)",
  );
  assert_eq!(copy_exec_replay["id"], copy_exec_1["id"]);

  worker
    .execute(WorkspaceContentWorkerEnvelope {
      operation_id: copy_op_id,
    })
    .await
    .expect("execute XWS copy worker");

  let copy_status = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_readonly_token,
      "workspace_content_op_status",
      json!({ "operation_id": copy_op_id }),
    )
    .await,
    "workspace_content_op_status(copy)",
  );
  assert_eq!(copy_status["status"], "succeeded");
  // Actor scoping: reader cannot inspect owner's XWS operation.
  assert_is_tool_error(
    &mcp_tool_call(
      &app,
      &reader_token,
      "workspace_content_op_status",
      json!({ "operation_id": copy_op_id }),
    )
    .await,
    "workspace_content_op_status(foreign actor denied)",
  );

  // 5. Owner MOVE -> worker -> UNDO(execute=true) + replay -> worker -> verify succeeded.
  let move_preflight = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "workspace_content_op_preflight",
      json!({
        "kind": "move",
        "source_workspace_id": source_ws,
        "target_workspace_id": target_ws,
        "resources": [{ "kind": "document", "id": move_ext_id }]
      }),
    )
    .await,
    "workspace_content_op_preflight(move)",
  );
  assert_eq!(move_preflight["blockers"].as_array().unwrap().len(), 0);
  let move_op_id = Uuid::parse_str(move_preflight["operation"]["id"].as_str().unwrap()).unwrap();
  let move_rev = move_preflight["revision"].as_str().unwrap().to_string();

  let move_exec = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "workspace_content_op_execute",
      json!({
        "operation_id": move_op_id,
        "revision": move_rev,
        "idempotency_key": format!("p6-move-exec-{}", Uuid::new_v4().simple())
      }),
    )
    .await,
    "workspace_content_op_execute(move)",
  );
  assert_eq!(move_exec["status"], "queued");

  worker
    .execute(WorkspaceContentWorkerEnvelope {
      operation_id: move_op_id,
    })
    .await
    .expect("execute XWS move worker");

  let move_status = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "workspace_content_op_status",
      json!({ "operation_id": move_op_id }),
    )
    .await,
    "workspace_content_op_status(move)",
  );
  assert_eq!(move_status["status"], "succeeded");

  let undo_key = format!("p6-undo-{}", Uuid::new_v4().simple());
  let undo_resp = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "workspace_content_op_undo",
      json!({
        "origin_operation_id": move_op_id,
        "execute": true,
        "idempotency_key": undo_key
      }),
    )
    .await,
    "workspace_content_op_undo",
  );
  assert_eq!(undo_resp["executed"], true);
  assert_eq!(undo_resp["operation"]["status"], "queued");
  assert_eq!(undo_resp["operation"]["originOperationId"], move_op_id.to_string());
  let undo_op_id = Uuid::parse_str(undo_resp["operation"]["id"].as_str().unwrap()).unwrap();

  let undo_replay = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "workspace_content_op_undo",
      json!({
        "origin_operation_id": move_op_id,
        "execute": true,
        "idempotency_key": undo_key
      }),
    )
    .await,
    "workspace_content_op_undo(replay)",
  );
  assert_eq!(undo_replay["operation"]["id"], undo_resp["operation"]["id"]);

  worker
    .execute(WorkspaceContentWorkerEnvelope {
      operation_id: undo_op_id,
    })
    .await
    .expect("execute XWS undo worker");

  let undo_status = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "workspace_content_op_status",
      json!({ "operation_id": undo_op_id }),
    )
    .await,
    "workspace_content_op_status(undo)",
  );
  assert_eq!(undo_status["status"], "succeeded");
  assert_eq!(undo_status["originOperationId"], move_op_id.to_string());

  helpers::cleanup_users(&pool, &[owner, source_only, reader]).await;
}

// ─── 2. MCP-FC-22: Git Sync Reads, Trigger, ACLs & Redaction ────────────────

#[tokio::test]
async fn inv_mcp_phase6_git_sync_reads_trigger_acls_and_redaction() {
  let (app, pool, _auth, state, _worker) = setup_phase6_mcp_app_with_config(|cfg| {
    cfg.git_sync.enabled = true;
  })
  .await;

  let owner = helpers::create_user(&pool, &format!("p6-gs-own-{}", Uuid::new_v4().simple()), false).await;
  let collab = helpers::create_user(&pool, &format!("p6-gs-col-{}", Uuid::new_v4().simple()), false).await;
  let reader = helpers::create_user(&pool, &format!("p6-gs-rdr-{}", Uuid::new_v4().simple()), false).await;
  let workspace_id = helpers::create_workspace(&pool, owner).await;
  helpers::create_workspace_root_doc(&pool, workspace_id, owner).await;
  add_member_with_role(&pool, workspace_id, collab, "Collaborator").await;
  add_member_with_role(&pool, workspace_id, reader, "Reader").await;

  let (_, owner_token) = create_mcp_key(
    &state,
    owner,
    &["read:workspaces", "write:workspaces", "read:docs", "write:docs"],
  )
  .await;
  let (_, owner_ro_ws_token) = create_mcp_key(&state, owner, &["read:workspaces"]).await;
  let (_, collab_token) = create_mcp_key(&state, collab, &["read:workspaces", "write:workspaces"]).await;
  let (_, reader_token) = create_mcp_key(&state, reader, &["read:workspaces", "write:workspaces"]).await;

  // 1. Verify all 6 Git Sync tools (including `git_sync_conflict_resolve`) are
  //    registered in `tools/list`.
  let all_tools = mcp_list_all_tool_names(&app, &owner_token).await;
  for expected in [
    "git_sync_status",
    "git_sync_runs_list",
    "git_sync_bindings_list",
    "git_sync_conflicts_list",
    "git_sync_trigger",
    "git_sync_conflict_resolve",
  ] {
    assert!(
      all_tools.contains(expected),
      "missing expected Git Sync tool {expected}"
    );
  }

  // Create a real document in workspace_id to bind & conflict.
  let created_doc = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "create_page",
      json!({
        "workspace_id": workspace_id,
        "title": "Git Synced Spec",
        "content_markdown": "# Git Synced Spec\n\nBody text."
      }),
    )
    .await,
    "create_page",
  );
  let doc_ext_id = created_doc["externalId"].as_str().unwrap().to_string();
  let doc_internal_id: Uuid = sqlx::query_scalar("SELECT id FROM docs WHERE workspace_id = $1 AND external_id = $2")
    .bind(workspace_id)
    .bind(&doc_ext_id)
    .fetch_one(&pool)
    .await
    .expect("fetch internal doc id");

  // 2. Seed Git Sync profile, encrypted credential, run, bindings, and conflicts
  //    with deliberate secret sentinels in URL / error / credential payload.
  let store = SqlxGitSyncStore::new(pool.clone());
  let secret_pat = "ghp_SUPERSECRETTOKEN999";
  let secret_ssh = "BEGIN-FAKE-PRIVATE-KEY-SENTINEL";
  let repo_slug = format!("p6-docs-{}", Uuid::new_v4().simple());
  let clean_repo_url = format!("https://git.example.test/org/{repo_slug}.git");
  let now = Utc::now();
  let cred_plaintext = format!(r#"{{"token":"{secret_pat}","sshPrivateKey":"{secret_ssh}"}}"#);
  let encrypted = myoxus_infrastructure::crypto::encrypt(&state.config.crypto.private_key, cred_plaintext.as_bytes())
    .expect("encrypt git credential");
  let profile = store
    .upsert_profile_with_credential(
      &GitSyncProfile {
        id: Uuid::new_v4(),
        workspace_id,
        owner_id: owner,
        repo_url: clean_repo_url.clone(),
        branch: "main".to_string(),
        root_path: "content/".to_string(),
        manifest_path: myoxus_application::git_sync::export::GIT_SYNC_MANIFEST_PATH.to_string(),
        scope_revision: 1,
        force_full_projection: false,
        sync_direction: SyncDirection::Bidirectional,
        trigger_mode: TriggerMode::Manual,
        polling_interval_secs: None,
        cron_expression: None,
        cron_timezone: None,
        cron_misfire_policy: None,
        cron_next_scheduled_at: None,
        cron_pending_misfire_scheduled_for: None,
        auth_method: AuthMethod::HttpsToken,
        credential_id: None,
        enabled: true,
        max_mirror_storage_mb: Some(256),
        office_sync_mode: None,
        standalone_file_mode: None,
        created_at: now,
        updated_at: now,
      },
      "default",
      &encrypted,
    )
    .await
    .expect("upsert git sync profile with credential");

  let run = store
    .create_run(&GitSyncRun {
      id: Uuid::new_v4(),
      profile_id: profile.id,
      direction: SyncDirection::Bidirectional,
      trigger_source: GitSyncRunSource::Manual,
      scheduled_for: None,
      status: RunStatus::Completed,
      started_at: now,
      finished_at: Some(now),
      commit_before: Some("aaaa1111".to_string()),
      commit_after: Some("bbbb2222".to_string()),
      observed_remote_oid: Some("bbbb2222".to_string()),
      reconciliation_required: false,
      reconciliation_reason: None,
      docs_created: 1,
      docs_updated: 0,
      docs_deleted: 0,
      conflicts_found: 2,
      files_pulled: 1,
      files_pushed: 0,
      files_deleted: 0,
      files_denied: 0,
      files_warned: 0,
      folders_synced: 0,
      file_diagnostics: Vec::new(),
      error_message: Some(format!(
        "fetch failed from https://bot-user:{secret_pat}@git.example.test/org/{repo_slug}.git"
      )),
      error_class: None,
      job_id: None,
    })
    .await
    .expect("create git sync run");

  let binding = store
    .create_binding(&GitSyncBinding {
      id: Uuid::new_v4(),
      profile_id: profile.id,
      workspace_id,
      doc_id: doc_internal_id,
      sync_id: Uuid::new_v4(),
      repo_path: "content/git-synced-spec.md".to_string(),
      last_commit_oid: Some("bbbb2222".to_string()),
      content_hash: Some("hash-doc".to_string()),
      structure_hash: None,
      baseline_repo_path: Some("content/git-synced-spec.md".to_string()),
      baseline_myoxus_path: None,
      source_format: GitSyncSourceFormat::Markdown,
      source_blob_key: None,
      tombstone: false,
      created_at: now,
      updated_at: now,
    })
    .await
    .expect("create doc binding");

  store
    .upsert_file_binding(&GitSyncFileBinding {
      id: Uuid::new_v4(),
      profile_id: profile.id,
      workspace_id,
      blob_key: "assets/diagram.png".to_string(),
      repo_path: "content/assets/diagram.png".to_string(),
      content_hash: "filehash123".to_string(),
      mime_type: "image/png".to_string(),
      file_size: 4096,
      tombstoned: false,
      created_at: now,
      updated_at: now,
    })
    .await
    .expect("create file binding");

  store
    .create_conflict(&GitSyncConflict {
      id: Uuid::new_v4(),
      profile_id: profile.id,
      binding_id: Some(binding.id),
      doc_id: doc_internal_id,
      repo_path: "content/git-synced-spec.md".to_string(),
      conflict_type: ConflictType::BothModified,
      resolution: ConflictResolution::Open,
      base_content: Some("# Base".to_string()),
      myoxus_content: Some("# Myoxus version".to_string()),
      git_content: Some("# Git version".to_string()),
      myoxus_repo_path: None,
      git_repo_path: None,
      baseline_repo_path: None,
      myoxus_hash: None,
      git_hash: None,
      source_format: GitSyncSourceFormat::Markdown,
      created_at: now,
      resolved_at: None,
      resolved_by: None,
    })
    .await
    .expect("create doc conflict");

  store
    .create_file_conflict(&GitSyncFileConflict {
      id: Uuid::new_v4(),
      profile_id: profile.id,
      run_id: run.id,
      binding_id: None,
      blob_key: Some("assets/diagram.png".to_string()),
      repo_path: "content/assets/diagram.png".to_string(),
      conflict_type: ConflictType::BothModified,
      resolution: ConflictResolution::Open,
      git_hash: Some("githash".to_string()),
      myoxus_hash: Some("myoxushash".to_string()),
      baseline_hash: Some("basehash".to_string()),
      created_at: now,
      resolved_at: None,
      resolved_by: None,
    })
    .await
    .expect("create file conflict");

  // 3. Reader lacks SettingsRead and is denied on all Git Sync reads.
  for tool in [
    "git_sync_status",
    "git_sync_runs_list",
    "git_sync_bindings_list",
    "git_sync_conflicts_list",
  ] {
    assert_is_tool_error(
      &mcp_tool_call(&app, &reader_token, tool, json!({ "workspace_id": workspace_id })).await,
      &format!("{tool}(reader denied)"),
    );
  }

  // 4. Collaborator (has SettingsRead) succeeds on all 4 reads with strict credential redaction.
  let status = structured_ok(
    &mcp_tool_call(
      &app,
      &collab_token,
      "git_sync_status",
      json!({ "workspace_id": workspace_id }),
    )
    .await,
    "git_sync_status",
  );
  assert_eq!(status["configured"], true);
  assert_eq!(status["openDocConflicts"], 1);
  assert_eq!(status["openFileConflicts"], 1);
  assert_eq!(status["totalDocBindings"], 1);
  assert_eq!(status["totalFileBindings"], 1);
  assert_eq!(status["profile"]["credentialConfigured"], true);
  assert_eq!(status["profile"]["repoUrl"], clean_repo_url);
  let expected_redacted_url = format!("https://[REDACTED]@git.example.test/org/{repo_slug}.git");
  assert!(
    status["lastRun"]["errorMessage"]
      .as_str()
      .unwrap()
      .contains(&expected_redacted_url)
  );
  assert!(status["profile"].get("credentialId").is_none());

  let runs = structured_ok(
    &mcp_tool_call(
      &app,
      &collab_token,
      "git_sync_runs_list",
      json!({ "workspace_id": workspace_id, "limit": 10 }),
    )
    .await,
    "git_sync_runs_list",
  );
  assert_eq!(runs["runs"].as_array().unwrap().len(), 1);
  assert!(
    runs["runs"][0]["errorMessage"]
      .as_str()
      .unwrap()
      .contains(&expected_redacted_url)
  );

  let bindings = structured_ok(
    &mcp_tool_call(
      &app,
      &collab_token,
      "git_sync_bindings_list",
      json!({ "workspace_id": workspace_id }),
    )
    .await,
    "git_sync_bindings_list",
  );
  assert_eq!(bindings["documentBindings"][0]["externalId"], doc_ext_id);
  assert_eq!(bindings["fileBindings"][0]["blobKey"], "assets/diagram.png");

  let conflicts_meta = structured_ok(
    &mcp_tool_call(
      &app,
      &collab_token,
      "git_sync_conflicts_list",
      json!({ "workspace_id": workspace_id, "include_content": false }),
    )
    .await,
    "git_sync_conflicts_list(meta)",
  );
  assert_eq!(conflicts_meta["documentConflicts"].as_array().unwrap().len(), 1);
  assert!(conflicts_meta["documentConflicts"][0]["myoxusContent"].is_null());
  assert_eq!(conflicts_meta["fileConflicts"].as_array().unwrap().len(), 1);

  let conflicts_full = structured_ok(
    &mcp_tool_call(
      &app,
      &collab_token,
      "git_sync_conflicts_list",
      json!({ "workspace_id": workspace_id, "include_content": true }),
    )
    .await,
    "git_sync_conflicts_list(content)",
  );
  assert_eq!(
    conflicts_full["documentConflicts"][0]["myoxusContent"],
    "# Myoxus version"
  );

  // Verify ZERO secret leakage across all 4 Git Sync responses.
  let combined = format!("{status}{runs}{bindings}{conflicts_meta}{conflicts_full}");
  for sentinel in [secret_pat, secret_ssh, "bot-user", "credentialId", "encryptedData"] {
    assert!(
      !combined.contains(sentinel),
      "Git Sync MCP output leaked forbidden secret/field '{sentinel}'"
    );
  }

  // 5. git_sync_trigger requires BOTH write:workspaces scope AND SettingsUpdate ACL.
  assert_is_tool_error(
    &mcp_tool_call(
      &app,
      &collab_token,
      "git_sync_trigger",
      json!({
        "workspace_id": workspace_id,
        "idempotency_key": format!("p6-gs-col-{}", Uuid::new_v4().simple())
      }),
    )
    .await,
    "git_sync_trigger(collab denied SettingsUpdate)",
  );
  assert_is_tool_error(
    &mcp_tool_call(
      &app,
      &owner_ro_ws_token,
      "git_sync_trigger",
      json!({
        "workspace_id": workspace_id,
        "idempotency_key": format!("p6-gs-ro-{}", Uuid::new_v4().simple())
      }),
    )
    .await,
    "git_sync_trigger(read-only scope denied)",
  );

  // Wrong direction fails validation.
  assert_is_tool_error(
    &mcp_tool_call(
      &app,
      &owner_token,
      "git_sync_trigger",
      json!({
        "workspace_id": workspace_id,
        "direction": "MyoxusToGit",
        "idempotency_key": format!("p6-gs-dir-{}", Uuid::new_v4().simple())
      }),
    )
    .await,
    "git_sync_trigger(direction mismatch)",
  );

  // Valid trigger + idempotent replay.
  let trig_key = format!("p6-gs-trig-{}", Uuid::new_v4().simple());
  let trig1 = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "git_sync_trigger",
      json!({
        "workspace_id": workspace_id,
        "direction": "Bidirectional",
        "idempotency_key": trig_key
      }),
    )
    .await,
    "git_sync_trigger",
  );
  assert_eq!(trig1["dispatched"], true);
  assert_eq!(trig1["run"]["status"], "Pending");
  let trig_replay = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "git_sync_trigger",
      json!({
        "workspace_id": workspace_id,
        "direction": "Bidirectional",
        "idempotency_key": trig_key
      }),
    )
    .await,
    "git_sync_trigger(replay)",
  );
  assert_eq!(trig_replay["run"]["id"], trig1["run"]["id"]);

  helpers::cleanup_users(&pool, &[owner, collab, reader]).await;
}

#[tokio::test]
async fn inv_mcp_phase6_git_sync_conflict_resolve_document_file_acls_idempotency_and_redaction() {
  let (app, pool, _auth, state, _worker) = setup_phase6_mcp_app_with_config(|cfg| {
    cfg.git_sync.enabled = true;
  })
  .await;

  let owner = helpers::create_user(&pool, &format!("p6-gcr-own-{}", Uuid::new_v4().simple()), false).await;
  let admin = helpers::create_user(&pool, &format!("p6-gcr-adm-{}", Uuid::new_v4().simple()), false).await;
  let collab = helpers::create_user(&pool, &format!("p6-gcr-col-{}", Uuid::new_v4().simple()), false).await;
  let other_owner = helpers::create_user(&pool, &format!("p6-gcr-oth-{}", Uuid::new_v4().simple()), false).await;

  let workspace_id = helpers::create_workspace(&pool, owner).await;
  helpers::create_workspace_root_doc(&pool, workspace_id, owner).await;
  add_member_with_role(&pool, workspace_id, admin, "Admin").await;
  add_member_with_role(&pool, workspace_id, collab, "Collaborator").await;

  let other_workspace_id = helpers::create_workspace(&pool, other_owner).await;
  helpers::create_workspace_root_doc(&pool, other_workspace_id, other_owner).await;

  let (_, owner_ws_only_token) = create_mcp_key(&state, owner, &["read:workspaces", "write:workspaces"]).await;
  let (_, owner_full_token) = create_mcp_key(
    &state,
    owner,
    &["read:workspaces", "write:workspaces", "read:docs", "write:docs"],
  )
  .await;
  let (_, owner_ro_token) = create_mcp_key(&state, owner, &["read:workspaces", "read:docs"]).await;
  let (_, admin_full_token) = create_mcp_key(
    &state,
    admin,
    &["read:workspaces", "write:workspaces", "read:docs", "write:docs"],
  )
  .await;
  let (_, collab_full_token) = create_mcp_key(
    &state,
    collab,
    &["read:workspaces", "write:workspaces", "read:docs", "write:docs"],
  )
  .await;
  let (_, other_owner_token) = create_mcp_key(
    &state,
    other_owner,
    &["read:workspaces", "write:workspaces", "read:docs", "write:docs"],
  )
  .await;

  let store = SqlxGitSyncStore::new(pool.clone());
  let secret_pat = "ghp_CONFLICTRESOLVE_SECRET_777";
  let secret_ssh = "BEGIN-FAKE-SSH-KEY-CONFLICT-SENTINEL";
  let now = Utc::now();
  let cred_plaintext = format!(r#"{{"token":"{secret_pat}","sshPrivateKey":"{secret_ssh}"}}"#);
  let encrypted = myoxus_infrastructure::crypto::encrypt(&state.config.crypto.private_key, cred_plaintext.as_bytes())
    .expect("encrypt git credential");

  let profile = store
    .upsert_profile_with_credential(
      &GitSyncProfile {
        id: Uuid::new_v4(),
        workspace_id,
        owner_id: owner,
        repo_url: format!("https://git.example.test/org/gcr-{}.git", Uuid::new_v4().simple()),
        branch: "main".to_string(),
        root_path: "content/".to_string(),
        manifest_path: myoxus_application::git_sync::export::GIT_SYNC_MANIFEST_PATH.to_string(),
        scope_revision: 1,
        force_full_projection: false,
        sync_direction: SyncDirection::Bidirectional,
        trigger_mode: TriggerMode::Manual,
        polling_interval_secs: None,
        cron_expression: None,
        cron_timezone: None,
        cron_misfire_policy: None,
        cron_next_scheduled_at: None,
        cron_pending_misfire_scheduled_for: None,
        auth_method: AuthMethod::HttpsToken,
        credential_id: None,
        enabled: true,
        max_mirror_storage_mb: Some(256),
        office_sync_mode: None,
        standalone_file_mode: None,
        created_at: now,
        updated_at: now,
      },
      "default",
      &encrypted,
    )
    .await
    .expect("seed primary git sync profile");

  let other_profile = store
    .upsert_profile_with_credential(
      &GitSyncProfile {
        id: Uuid::new_v4(),
        workspace_id: other_workspace_id,
        owner_id: other_owner,
        repo_url: format!("https://git.example.test/org/gcr-other-{}.git", Uuid::new_v4().simple()),
        branch: "main".to_string(),
        root_path: "content/".to_string(),
        manifest_path: myoxus_application::git_sync::export::GIT_SYNC_MANIFEST_PATH.to_string(),
        scope_revision: 1,
        force_full_projection: false,
        sync_direction: SyncDirection::Bidirectional,
        trigger_mode: TriggerMode::Manual,
        polling_interval_secs: None,
        cron_expression: None,
        cron_timezone: None,
        cron_misfire_policy: None,
        cron_next_scheduled_at: None,
        cron_pending_misfire_scheduled_for: None,
        auth_method: AuthMethod::HttpsToken,
        credential_id: None,
        enabled: true,
        max_mirror_storage_mb: Some(256),
        office_sync_mode: None,
        standalone_file_mode: None,
        created_at: now,
        updated_at: now,
      },
      "default",
      &encrypted,
    )
    .await
    .expect("seed other workspace git sync profile");

  let run = store
    .create_run(&GitSyncRun {
      id: Uuid::new_v4(),
      profile_id: profile.id,
      direction: SyncDirection::Bidirectional,
      trigger_source: GitSyncRunSource::Manual,
      scheduled_for: None,
      status: RunStatus::Completed,
      started_at: now,
      finished_at: Some(now),
      commit_before: Some("1111aaaa".to_string()),
      commit_after: Some("2222bbbb".to_string()),
      observed_remote_oid: Some("2222bbbb".to_string()),
      reconciliation_required: false,
      reconciliation_reason: None,
      docs_created: 0,
      docs_updated: 0,
      docs_deleted: 0,
      conflicts_found: 5,
      files_pulled: 0,
      files_pushed: 0,
      files_deleted: 0,
      files_denied: 0,
      files_warned: 0,
      folders_synced: 0,
      file_diagnostics: Vec::new(),
      error_message: None,
      error_class: None,
      job_id: None,
    })
    .await
    .expect("seed run");
  let other_run = store
    .create_run(&GitSyncRun {
      id: Uuid::new_v4(),
      profile_id: other_profile.id,
      direction: SyncDirection::Bidirectional,
      trigger_source: GitSyncRunSource::Manual,
      scheduled_for: None,
      status: RunStatus::Completed,
      started_at: now,
      finished_at: Some(now),
      commit_before: Some("3333cccc".to_string()),
      commit_after: Some("4444dddd".to_string()),
      observed_remote_oid: Some("4444dddd".to_string()),
      reconciliation_required: false,
      reconciliation_reason: None,
      docs_created: 0,
      docs_updated: 0,
      docs_deleted: 0,
      conflicts_found: 2,
      files_pulled: 0,
      files_pushed: 0,
      files_deleted: 0,
      files_denied: 0,
      files_warned: 0,
      folders_synced: 0,
      file_diagnostics: Vec::new(),
      error_message: None,
      error_class: None,
      job_id: None,
    })
    .await
    .expect("seed other run");

  // Helper closure to create a real Myoxus page and return (internal_id, external_id).
  async fn create_seeded_page(
    app: &Router,
    pool: &PgPool,
    token: &str,
    workspace_id: Uuid,
    title: &str,
  ) -> (Uuid, String) {
    let created = structured_ok(
      &mcp_tool_call(
        app,
        token,
        "create_page",
        json!({
          "workspace_id": workspace_id,
          "title": title,
          "content_markdown": format!("# {title}\n\nInitial body.")
        }),
      )
      .await,
      "create_page",
    );
    let ext_id = created["externalId"].as_str().unwrap().to_string();
    let doc_id: Uuid = sqlx::query_scalar("SELECT id FROM docs WHERE workspace_id = $1 AND external_id = $2")
      .bind(workspace_id)
      .bind(&ext_id)
      .fetch_one(pool)
      .await
      .expect("fetch internal doc id");
    (doc_id, ext_id)
  }

  let (doc1_id, doc1_ext) = create_seeded_page(&app, &pool, &owner_full_token, workspace_id, "Conflict Doc One").await;
  let (doc2_id, doc2_ext) = create_seeded_page(&app, &pool, &owner_full_token, workspace_id, "Conflict Doc Two").await;
  let (doc3_id, doc3_ext) =
    create_seeded_page(&app, &pool, &owner_full_token, workspace_id, "Conflict Doc Three").await;
  let (doc_blocked_id, _) =
    create_seeded_page(&app, &pool, &owner_full_token, workspace_id, "Blocked Conflict Doc").await;
  sqlx::query("UPDATE docs SET blocked = true WHERE id = $1")
    .bind(doc_blocked_id)
    .execute(&pool)
    .await
    .expect("mark blocked doc");
  let (other_doc_id, _) = create_seeded_page(&app, &pool, &other_owner_token, other_workspace_id, "Foreign Doc").await;

  let seed_doc_conflict =
    |profile_id: Uuid, ws_id: Uuid, doc_id: Uuid, repo_path: &'static str, conflict_type: ConflictType| {
      let pool = pool.clone();
      async move {
        let store = SqlxGitSyncStore::new(pool);
        let binding = store
          .create_binding(&GitSyncBinding {
            id: Uuid::new_v4(),
            profile_id,
            workspace_id: ws_id,
            doc_id,
            sync_id: Uuid::new_v4(),
            repo_path: repo_path.to_string(),
            last_commit_oid: Some("2222bbbb".to_string()),
            content_hash: Some("hash-base".to_string()),
            structure_hash: None,
            baseline_repo_path: Some(repo_path.to_string()),
            baseline_myoxus_path: Some(repo_path.to_string()),
            source_format: GitSyncSourceFormat::Markdown,
            source_blob_key: None,
            tombstone: false,
            created_at: now,
            updated_at: now,
          })
          .await
          .expect("seed doc binding");
        let conflict = store
          .create_conflict(&GitSyncConflict {
            id: Uuid::new_v4(),
            profile_id,
            binding_id: Some(binding.id),
            doc_id,
            repo_path: repo_path.to_string(),
            conflict_type,
            resolution: ConflictResolution::Open,
            base_content: Some("# Base\n\nBase body.".to_string()),
            myoxus_content: Some("# Myoxus\n\nMyoxus body.".to_string()),
            git_content: if conflict_type == ConflictType::ModifyVsDelete {
              None
            } else {
              Some("# Git\n\nGit body.".to_string())
            },
            myoxus_repo_path: Some(repo_path.to_string()),
            git_repo_path: if conflict_type == ConflictType::ModifyVsDelete {
              None
            } else {
              Some(repo_path.to_string())
            },
            baseline_repo_path: Some(repo_path.to_string()),
            myoxus_hash: Some("myoxus-hash-1".to_string()),
            git_hash: if conflict_type == ConflictType::ModifyVsDelete {
              None
            } else {
              Some("git-hash-1".to_string())
            },
            source_format: GitSyncSourceFormat::Markdown,
            created_at: now,
            resolved_at: None,
            resolved_by: None,
          })
          .await
          .expect("seed doc conflict");
        (binding, conflict)
      }
    };

  let (_b1, c_myoxus_wins) = seed_doc_conflict(
    profile.id,
    workspace_id,
    doc1_id,
    "content/doc-myoxus-wins.md",
    ConflictType::BothModified,
  )
  .await;
  let (_b2, c_manual_merge) = seed_doc_conflict(
    profile.id,
    workspace_id,
    doc2_id,
    "content/doc-manual-merge.md",
    ConflictType::BothModified,
  )
  .await;
  let (b3, c_mvd) = seed_doc_conflict(
    profile.id,
    workspace_id,
    doc3_id,
    "content/doc-modify-vs-delete.md",
    ConflictType::ModifyVsDelete,
  )
  .await;
  let (_b_blocked, c_blocked) = seed_doc_conflict(
    profile.id,
    workspace_id,
    doc_blocked_id,
    "content/doc-blocked.md",
    ConflictType::ModifyVsDelete,
  )
  .await;
  let (_b_other, c_other_doc) = seed_doc_conflict(
    other_profile.id,
    other_workspace_id,
    other_doc_id,
    "content/foreign-doc.md",
    ConflictType::BothModified,
  )
  .await;

  // Seed file bindings & conflicts (BothModified + ModifyVsDelete) + foreign file conflict.
  let fb_both = GitSyncFileBinding {
    id: Uuid::new_v4(),
    profile_id: profile.id,
    workspace_id,
    blob_key: "assets/chart-both.png".to_string(),
    repo_path: "content/assets/chart-both.png".to_string(),
    content_hash: "file-base-hash-1".to_string(),
    mime_type: "image/png".to_string(),
    file_size: 2048,
    tombstoned: false,
    created_at: now,
    updated_at: now,
  };
  store
    .upsert_file_binding(&fb_both)
    .await
    .expect("seed file binding both");
  let fc_both = GitSyncFileConflict {
    id: Uuid::new_v4(),
    profile_id: profile.id,
    run_id: run.id,
    binding_id: Some(fb_both.id),
    blob_key: Some(fb_both.blob_key.clone()),
    repo_path: fb_both.repo_path.clone(),
    conflict_type: ConflictType::BothModified,
    resolution: ConflictResolution::Open,
    git_hash: Some("file-git-hash-1".to_string()),
    myoxus_hash: Some("file-myoxus-hash-1".to_string()),
    baseline_hash: Some("file-base-hash-1".to_string()),
    created_at: now,
    resolved_at: None,
    resolved_by: None,
  };
  store
    .create_file_conflict(&fc_both)
    .await
    .expect("seed file conflict both");

  let fb_mvd = GitSyncFileBinding {
    id: Uuid::new_v4(),
    profile_id: profile.id,
    workspace_id,
    blob_key: "assets/deleted-in-git.png".to_string(),
    repo_path: "content/assets/deleted-in-git.png".to_string(),
    content_hash: "file-base-hash-2".to_string(),
    mime_type: "image/png".to_string(),
    file_size: 1024,
    tombstoned: false,
    created_at: now,
    updated_at: now,
  };
  store.upsert_file_binding(&fb_mvd).await.expect("seed file binding mvd");
  let fc_mvd = GitSyncFileConflict {
    id: Uuid::new_v4(),
    profile_id: profile.id,
    run_id: run.id,
    binding_id: Some(fb_mvd.id),
    blob_key: Some(fb_mvd.blob_key.clone()),
    repo_path: fb_mvd.repo_path.clone(),
    conflict_type: ConflictType::ModifyVsDelete,
    resolution: ConflictResolution::Open,
    git_hash: None,
    myoxus_hash: Some("file-myoxus-hash-2".to_string()),
    baseline_hash: Some("file-base-hash-2".to_string()),
    created_at: now,
    resolved_at: None,
    resolved_by: None,
  };
  store
    .create_file_conflict(&fc_mvd)
    .await
    .expect("seed file conflict mvd");

  let fc_other = GitSyncFileConflict {
    id: Uuid::new_v4(),
    profile_id: other_profile.id,
    run_id: other_run.id,
    binding_id: None,
    blob_key: Some("assets/foreign.png".to_string()),
    repo_path: "content/assets/foreign.png".to_string(),
    conflict_type: ConflictType::BothModified,
    resolution: ConflictResolution::Open,
    git_hash: Some("foreign-git".to_string()),
    myoxus_hash: Some("foreign-myoxus".to_string()),
    baseline_hash: Some("foreign-base".to_string()),
    created_at: now,
    resolved_at: None,
    resolved_by: None,
  };
  store
    .create_file_conflict(&fc_other)
    .await
    .expect("seed foreign file conflict");

  let mut collected_outputs = String::new();

  // ── 1. Document BothModified + MyoxusWins ─────────────────────────────────
  // Read-only scope denied.
  let ro_denied = mcp_tool_call(
    &app,
    &owner_ro_token,
    "git_sync_conflict_resolve",
    json!({
      "workspace_id": workspace_id,
      "conflict_id": c_myoxus_wins.id,
      "conflict_kind": "document",
      "resolution": "MyoxusWins",
      "idempotency_key": format!("gcr-ro-{}", Uuid::new_v4().simple()),
    }),
  )
  .await;
  assert_is_tool_error(&ro_denied, "git_sync_conflict_resolve(read-only scope)");
  assert!(ro_denied.to_string().contains("SCOPE_DENIED"));

  // Non-admin member (Collaborator) denied SettingsUpdate.
  let collab_denied = mcp_tool_call(
    &app,
    &collab_full_token,
    "git_sync_conflict_resolve",
    json!({
      "workspace_id": workspace_id,
      "conflict_id": c_myoxus_wins.id,
      "conflict_kind": "document",
      "resolution": "MyoxusWins",
      "idempotency_key": format!("gcr-col-{}", Uuid::new_v4().simple()),
    }),
  )
  .await;
  assert_is_tool_error(&collab_denied, "git_sync_conflict_resolve(collab denied)");
  assert!(collab_denied.to_string().contains("PERMISSION_DENIED"));

  // Reject merged_content when resolution != ManualMerge.
  assert_is_tool_error(
    &mcp_tool_call(
      &app,
      &owner_ws_only_token,
      "git_sync_conflict_resolve",
      json!({
        "workspace_id": workspace_id,
        "conflict_id": c_myoxus_wins.id,
        "conflict_kind": "document",
        "resolution": "MyoxusWins",
        "merged_content": "# Should be rejected",
        "idempotency_key": format!("gcr-extra-merged-{}", Uuid::new_v4().simple()),
      }),
    )
    .await,
    "git_sync_conflict_resolve(merged_content on MyoxusWins)",
  );

  // Succeeds with `write:workspaces` ALONE (no `write:docs` needed for MyoxusWins).
  let mw_key = format!("gcr-mw-{}", Uuid::new_v4().simple());
  let mw_res = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_ws_only_token,
      "git_sync_conflict_resolve",
      json!({
        "workspace_id": workspace_id,
        "conflict_id": c_myoxus_wins.id,
        "conflict_kind": "document",
        "resolution": "MyoxusWins",
        "idempotency_key": mw_key,
      }),
    )
    .await,
    "git_sync_conflict_resolve(doc MyoxusWins)",
  );
  collected_outputs.push_str(&mw_res.to_string());
  assert_eq!(mw_res["resolved"], true);
  assert_eq!(mw_res["workspaceId"], workspace_id.to_string());
  assert_eq!(mw_res["profileId"], profile.id.to_string());
  assert_eq!(mw_res["conflictId"], c_myoxus_wins.id.to_string());
  assert_eq!(mw_res["conflictKind"], "document");
  assert_eq!(mw_res["externalId"], doc1_ext);
  assert!(
    mw_res.get("docId").is_none(),
    "MCP Dual-ID boundary must not expose internal docId: {mw_res}"
  );
  assert_eq!(mw_res["repoPath"], "content/doc-myoxus-wins.md");
  assert_eq!(mw_res["conflictType"], "BothModified");
  assert_eq!(mw_res["resolution"], "MyoxusWins");

  // Persisted conflict row is closed.
  let c1_after = store.get_conflict(c_myoxus_wins.id).await.expect("reload c1");
  assert_eq!(c1_after.resolution, ConflictResolution::MyoxusWins);
  assert!(c1_after.resolved_at.is_some());

  // Idempotent replay returns identical cached result.
  let mw_replay = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_ws_only_token,
      "git_sync_conflict_resolve",
      json!({
        "workspace_id": workspace_id,
        "conflict_id": c_myoxus_wins.id,
        "conflict_kind": "document",
        "resolution": "MyoxusWins",
        "idempotency_key": mw_key,
      }),
    )
    .await,
    "git_sync_conflict_resolve(doc MyoxusWins replay)",
  );
  assert_eq!(mw_replay, mw_res);

  // Fresh key on already-resolved conflict returns conflict error.
  assert_is_tool_error(
    &mcp_tool_call(
      &app,
      &owner_ws_only_token,
      "git_sync_conflict_resolve",
      json!({
        "workspace_id": workspace_id,
        "conflict_id": c_myoxus_wins.id,
        "conflict_kind": "document",
        "resolution": "MyoxusWins",
        "idempotency_key": format!("gcr-mw-again-{}", Uuid::new_v4().simple()),
      }),
    )
    .await,
    "git_sync_conflict_resolve(already resolved)",
  );

  // ── 2. Document BothModified + ManualMerge ────────────────────────────────
  // Missing `write:docs` fails closed with SCOPE_DENIED before mutating.
  let mm_no_docs_scope = mcp_tool_call(
    &app,
    &owner_ws_only_token,
    "git_sync_conflict_resolve",
    json!({
      "workspace_id": workspace_id,
      "conflict_id": c_manual_merge.id,
      "conflict_kind": "document",
      "resolution": "ManualMerge",
      "merged_content": "# Merged Title\n\nMerged content without write:docs.",
      "idempotency_key": format!("gcr-mm-nodoc-{}", Uuid::new_v4().simple()),
    }),
  )
  .await;
  assert_is_tool_error(
    &mm_no_docs_scope,
    "git_sync_conflict_resolve(ManualMerge missing write:docs)",
  );
  assert!(mm_no_docs_scope.to_string().contains("SCOPE_DENIED"));
  assert_eq!(
    store
      .get_conflict(c_manual_merge.id)
      .await
      .expect("reload c2")
      .resolution,
    ConflictResolution::Open
  );

  // Empty/whitespace merged_content is rejected.
  assert_is_tool_error(
    &mcp_tool_call(
      &app,
      &admin_full_token,
      "git_sync_conflict_resolve",
      json!({
        "workspace_id": workspace_id,
        "conflict_id": c_manual_merge.id,
        "conflict_kind": "document",
        "resolution": "ManualMerge",
        "merged_content": "   \n\t  ",
        "idempotency_key": format!("gcr-mm-empty-{}", Uuid::new_v4().simple()),
      }),
    )
    .await,
    "git_sync_conflict_resolve(ManualMerge whitespace)",
  );

  // Succeeds with Admin holding `write:workspaces` + `write:docs`.
  let mm_key = format!("gcr-mm-ok-{}", Uuid::new_v4().simple());
  let merged_md = "# Merged Spec\n\nAuthoritative merged paragraph from MCP.";
  let mm_res = structured_ok(
    &mcp_tool_call(
      &app,
      &admin_full_token,
      "git_sync_conflict_resolve",
      json!({
        "workspace_id": workspace_id,
        "conflict_id": c_manual_merge.id,
        "conflict_kind": "document",
        "resolution": "ManualMerge",
        "merged_content": merged_md,
        "idempotency_key": mm_key,
      }),
    )
    .await,
    "git_sync_conflict_resolve(doc ManualMerge)",
  );
  collected_outputs.push_str(&mm_res.to_string());
  assert_eq!(mm_res["resolved"], true);
  assert_eq!(mm_res["resolution"], "ManualMerge");
  assert_eq!(mm_res["externalId"], doc2_ext);
  assert!(mm_res.get("docId").is_none());

  let c2_after = store.get_conflict(c_manual_merge.id).await.expect("reload c2");
  assert_eq!(c2_after.resolution, ConflictResolution::ManualMerge);
  assert!(c2_after.resolved_at.is_some());

  // Verify merged content materialized into the persisted Myoxus document snapshot.
  let read_after_merge = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_full_token,
      "read_doc",
      json!({
        "workspace_id": workspace_id,
        "external_id": doc2_ext,
        "representation": "markdown"
      }),
    )
    .await,
    "read_doc(after ManualMerge)",
  );
  assert!(
    read_after_merge
      .to_string()
      .contains("Authoritative merged paragraph from MCP."),
    "ManualMerge must persist merged content into Myoxus snapshot: {read_after_merge}"
  );

  // Replaying the same idempotency_key with different merged_content fails (SHA-256 mismatch).
  assert_is_tool_error(
    &mcp_tool_call(
      &app,
      &admin_full_token,
      "git_sync_conflict_resolve",
      json!({
        "workspace_id": workspace_id,
        "conflict_id": c_manual_merge.id,
        "conflict_kind": "document",
        "resolution": "ManualMerge",
        "merged_content": "# Different merged text",
        "idempotency_key": mm_key,
      }),
    )
    .await,
    "git_sync_conflict_resolve(ManualMerge idempotency payload mismatch)",
  );

  // Replaying with identical payload while Admin still holds permission succeeds.
  let mm_replay = structured_ok(
    &mcp_tool_call(
      &app,
      &admin_full_token,
      "git_sync_conflict_resolve",
      json!({
        "workspace_id": workspace_id,
        "conflict_id": c_manual_merge.id,
        "conflict_kind": "document",
        "resolution": "ManualMerge",
        "merged_content": merged_md,
        "idempotency_key": mm_key,
      }),
    )
    .await,
    "git_sync_conflict_resolve(doc ManualMerge replay)",
  );
  assert_eq!(mm_replay, mm_res);

  // Demote Admin -> Reader and verify live ACL re-check denies replay!
  add_member_with_role(&pool, workspace_id, admin, "Reader").await;
  let demoted_replay = mcp_tool_call(
    &app,
    &admin_full_token,
    "git_sync_conflict_resolve",
    json!({
      "workspace_id": workspace_id,
      "conflict_id": c_manual_merge.id,
      "conflict_kind": "document",
      "resolution": "ManualMerge",
      "merged_content": merged_md,
      "idempotency_key": mm_key,
    }),
  )
  .await;
  assert_is_tool_error(&demoted_replay, "git_sync_conflict_resolve(demoted replay denied)");
  assert!(demoted_replay.to_string().contains("PERMISSION_DENIED"));

  // ── 3. Document ModifyVsDelete + GitWins ──────────────────────────────────
  // Missing `write:docs` fails with SCOPE_DENIED without trashing doc or closing conflict.
  let mvd_no_docs = mcp_tool_call(
    &app,
    &owner_ws_only_token,
    "git_sync_conflict_resolve",
    json!({
      "workspace_id": workspace_id,
      "conflict_id": c_mvd.id,
      "conflict_kind": "document",
      "resolution": "GitWins",
      "idempotency_key": format!("gcr-mvd-nodoc-{}", Uuid::new_v4().simple()),
    }),
  )
  .await;
  assert_is_tool_error(
    &mvd_no_docs,
    "git_sync_conflict_resolve(ModifyVsDelete GitWins no write:docs)",
  );
  assert!(mvd_no_docs.to_string().contains("SCOPE_DENIED"));

  // Non-admin denied before mutating.
  let mvd_collab_denied = mcp_tool_call(
    &app,
    &collab_full_token,
    "git_sync_conflict_resolve",
    json!({
      "workspace_id": workspace_id,
      "conflict_id": c_mvd.id,
      "conflict_kind": "document",
      "resolution": "GitWins",
      "idempotency_key": format!("gcr-mvd-col-{}", Uuid::new_v4().simple()),
    }),
  )
  .await;
  assert_is_tool_error(
    &mvd_collab_denied,
    "git_sync_conflict_resolve(ModifyVsDelete collab denied)",
  );
  assert!(mvd_collab_denied.to_string().contains("PERMISSION_DENIED"));

  // Blocked doc is rejected fail-closed before mutating.
  assert_is_tool_error(
    &mcp_tool_call(
      &app,
      &owner_full_token,
      "git_sync_conflict_resolve",
      json!({
        "workspace_id": workspace_id,
        "conflict_id": c_blocked.id,
        "conflict_kind": "document",
        "resolution": "GitWins",
        "idempotency_key": format!("gcr-mvd-blocked-{}", Uuid::new_v4().simple()),
      }),
    )
    .await,
    "git_sync_conflict_resolve(ModifyVsDelete blocked doc)",
  );
  assert_eq!(
    store
      .get_conflict(c_blocked.id)
      .await
      .expect("reload blocked")
      .resolution,
    ConflictResolution::Open
  );

  // Authorized Owner with `write:workspaces` + `write:docs` resolves ModifyVsDelete + GitWins.
  let mvd_key = format!("gcr-mvd-ok-{}", Uuid::new_v4().simple());
  let mvd_res = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_full_token,
      "git_sync_conflict_resolve",
      json!({
        "workspace_id": workspace_id,
        "conflict_id": c_mvd.id,
        "conflict_kind": "document",
        "resolution": "GitWins",
        "idempotency_key": mvd_key,
      }),
    )
    .await,
    "git_sync_conflict_resolve(doc ModifyVsDelete GitWins)",
  );
  collected_outputs.push_str(&mvd_res.to_string());
  assert_eq!(mvd_res["resolved"], true);
  assert_eq!(mvd_res["externalId"], doc3_ext);
  assert!(mvd_res.get("docId").is_none());
  assert_eq!(mvd_res["conflictType"], "ModifyVsDelete");
  assert_eq!(mvd_res["resolution"], "GitWins");

  let doc3_trashed: bool = sqlx::query_scalar("SELECT deleted_at IS NOT NULL FROM docs WHERE id = $1")
    .bind(doc3_id)
    .fetch_one(&pool)
    .await
    .expect("check doc3 trashed");
  assert!(doc3_trashed, "ModifyVsDelete + GitWins must trash document");
  assert!(
    store.get_binding(b3.id).await.expect("reload b3").tombstone,
    "ModifyVsDelete + GitWins must tombstone document binding"
  );
  assert_eq!(
    store.get_conflict(c_mvd.id).await.expect("reload c_mvd").resolution,
    ConflictResolution::GitWins
  );

  // Post-trash idempotent replay of `mvd_key` must still succeed through both
  // `git_sync_conflict_authz_target` (resolved row) and `DocAction::Delete` (trashed doc).
  let mvd_replay = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_full_token,
      "git_sync_conflict_resolve",
      json!({
        "workspace_id": workspace_id,
        "conflict_id": c_mvd.id,
        "conflict_kind": "document",
        "resolution": "GitWins",
        "idempotency_key": mvd_key,
      }),
    )
    .await,
    "git_sync_conflict_resolve(doc ModifyVsDelete GitWins replay)",
  );
  assert_eq!(mvd_replay, mvd_res);

  // ── 4. File Conflicts, Cross-Workspace Isolation & Secret Redaction ───────
  // Reject ManualMerge on file conflicts.
  assert_is_tool_error(
    &mcp_tool_call(
      &app,
      &owner_full_token,
      "git_sync_conflict_resolve",
      json!({
        "workspace_id": workspace_id,
        "conflict_id": fc_both.id,
        "conflict_kind": "file",
        "resolution": "ManualMerge",
        "merged_content": "not allowed",
        "idempotency_key": format!("gcr-file-mm-{}", Uuid::new_v4().simple()),
      }),
    )
    .await,
    "git_sync_conflict_resolve(file ManualMerge rejected)",
  );

  // File BothModified + MyoxusWins succeeds with `write:workspaces` only.
  let file_mw_res = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_ws_only_token,
      "git_sync_conflict_resolve",
      json!({
        "workspace_id": workspace_id,
        "conflict_id": fc_both.id,
        "conflict_kind": "file",
        "resolution": "MyoxusWins",
        "idempotency_key": format!("gcr-file-mw-{}", Uuid::new_v4().simple()),
      }),
    )
    .await,
    "git_sync_conflict_resolve(file BothModified MyoxusWins)",
  );
  collected_outputs.push_str(&file_mw_res.to_string());
  assert_eq!(file_mw_res["resolved"], true);
  assert_eq!(file_mw_res["conflictKind"], "file");
  assert!(file_mw_res["externalId"].is_null());
  assert!(file_mw_res.get("docId").is_none());
  assert_eq!(file_mw_res["resolution"], "MyoxusWins");
  assert_eq!(
    store
      .get_file_conflict(fc_both.id)
      .await
      .expect("reload fc_both")
      .resolution,
    ConflictResolution::MyoxusWins
  );

  // File ModifyVsDelete + GitWins succeeds with `write:workspaces` only and tombstones file binding.
  let file_mvd_res = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_ws_only_token,
      "git_sync_conflict_resolve",
      json!({
        "workspace_id": workspace_id,
        "conflict_id": fc_mvd.id,
        "conflict_kind": "file",
        "resolution": "GitWins",
        "idempotency_key": format!("gcr-file-mvd-{}", Uuid::new_v4().simple()),
      }),
    )
    .await,
    "git_sync_conflict_resolve(file ModifyVsDelete GitWins)",
  );
  collected_outputs.push_str(&file_mvd_res.to_string());
  assert_eq!(file_mvd_res["resolved"], true);
  assert_eq!(file_mvd_res["conflictKind"], "file");
  assert_eq!(file_mvd_res["conflictType"], "ModifyVsDelete");
  assert_eq!(file_mvd_res["resolution"], "GitWins");
  assert_eq!(
    store
      .get_file_conflict(fc_mvd.id)
      .await
      .expect("reload fc_mvd")
      .resolution,
    ConflictResolution::GitWins
  );
  let fb_mvd_after = store
    .get_file_bindings_by_profile_for_view(profile.id, true)
    .await
    .expect("reload file bindings")
    .into_iter()
    .find(|b| b.id == fb_mvd.id)
    .expect("fb_mvd still present");
  assert!(
    fb_mvd_after.tombstoned,
    "File ModifyVsDelete + GitWins must tombstone file binding"
  );

  // Cross-workspace conflict ID returns NotFound identically to a random unknown ID,
  // without leaking existence or mutating the other workspace's conflict.
  let unknown_doc_err = mcp_tool_call(
    &app,
    &owner_full_token,
    "git_sync_conflict_resolve",
    json!({
      "workspace_id": workspace_id,
      "conflict_id": Uuid::new_v4(),
      "conflict_kind": "document",
      "resolution": "MyoxusWins",
      "idempotency_key": format!("gcr-unk-doc-{}", Uuid::new_v4().simple()),
    }),
  )
  .await;
  let foreign_doc_err = mcp_tool_call(
    &app,
    &owner_full_token,
    "git_sync_conflict_resolve",
    json!({
      "workspace_id": workspace_id,
      "conflict_id": c_other_doc.id,
      "conflict_kind": "document",
      "resolution": "MyoxusWins",
      "idempotency_key": format!("gcr-xws-doc-{}", Uuid::new_v4().simple()),
    }),
  )
  .await;
  assert_is_tool_error(&unknown_doc_err, "git_sync_conflict_resolve(unknown doc conflict)");
  assert_is_tool_error(&foreign_doc_err, "git_sync_conflict_resolve(cross-ws doc conflict)");
  assert_eq!(
    foreign_doc_err["result"]["content"], unknown_doc_err["result"]["content"],
    "cross-workspace document conflict error must match nonexistent conflict error"
  );
  assert_eq!(
    store
      .get_conflict(c_other_doc.id)
      .await
      .expect("reload foreign doc conflict")
      .resolution,
    ConflictResolution::Open
  );

  let foreign_file_err = mcp_tool_call(
    &app,
    &owner_full_token,
    "git_sync_conflict_resolve",
    json!({
      "workspace_id": workspace_id,
      "conflict_id": fc_other.id,
      "conflict_kind": "file",
      "resolution": "MyoxusWins",
      "idempotency_key": format!("gcr-xws-file-{}", Uuid::new_v4().simple()),
    }),
  )
  .await;
  assert_is_tool_error(&foreign_file_err, "git_sync_conflict_resolve(cross-ws file conflict)");
  assert_eq!(
    foreign_file_err["result"]["content"], unknown_doc_err["result"]["content"],
    "cross-workspace file conflict error must match nonexistent conflict error"
  );
  assert_eq!(
    store
      .get_file_conflict(fc_other.id)
      .await
      .expect("reload foreign file conflict")
      .resolution,
    ConflictResolution::Open
  );

  // Verify ZERO secret/credential leakage across all conflict-resolve responses.
  for sentinel in [secret_pat, secret_ssh, "credentialId", "encryptedData"] {
    assert!(
      !collected_outputs.contains(sentinel),
      "git_sync_conflict_resolve leaked forbidden secret/field '{sentinel}'"
    );
  }

  helpers::cleanup_users(&pool, &[owner, admin, collab, other_owner]).await;
}

// ─── 3. MCP-FC-23: Inbox Notifications, Workspace Recent Activity, Doc Audit & Prefs

#[tokio::test]
async fn inv_mcp_phase6_inbox_notifications_activity_audit_and_preferences() {
  let (app, pool, _auth, state, _worker) = setup_phase6_mcp_app_with_config(|_| {}).await;

  let alice = helpers::create_user(&pool, &format!("p6-act-alice-{}", Uuid::new_v4().simple()), false).await;
  let bob = helpers::create_user(&pool, &format!("p6-act-bob-{}", Uuid::new_v4().simple()), false).await;
  let ext_user = helpers::create_user(&pool, &format!("p6-act-ext-{}", Uuid::new_v4().simple()), false).await;

  let workspace_id = helpers::create_workspace(&pool, alice).await;
  helpers::create_workspace_root_doc(&pool, workspace_id, alice).await;
  add_member_with_role(&pool, workspace_id, bob, "Collaborator").await;
  add_member_with_role(&pool, workspace_id, ext_user, "External").await;

  let (_, alice_token) = create_mcp_key(
    &state,
    alice,
    &["read:workspaces", "write:workspaces", "read:docs", "write:docs"],
  )
  .await;
  let (_, bob_token) = create_mcp_key(&state, bob, &["read:workspaces", "write:workspaces", "read:docs"]).await;
  let (_, ext_token) = create_mcp_key(&state, ext_user, &["read:docs"]).await;

  // 1. Seed 3 unread notifications for Alice and 1 for Bob.
  let n1 = state
    .notification()
    .create_notification(alice, "mention".into(), None, None, json!({ "summary": "First" }))
    .await
    .expect("n1");
  let _n2 = state
    .notification()
    .create_notification(alice, "comment".into(), None, None, json!({ "summary": "Second" }))
    .await
    .expect("n2");
  let _n3 = state
    .notification()
    .create_notification(alice, "general".into(), None, None, json!({ "summary": "Third" }))
    .await
    .expect("n3");
  let bob_n = state
    .notification()
    .create_notification(bob, "mention".into(), None, None, json!({ "summary": "Bob private" }))
    .await
    .expect("bob_n");

  // Cursor pagination strictly scoped to Alice (never returns Bob's notification).
  let page1 = structured_ok(
    &mcp_tool_call(&app, &alice_token, "notification_list", json!({ "first": 2 })).await,
    "notification_list(page1)",
  );
  assert_eq!(page1["userId"], alice.to_string());
  assert_eq!(page1["unreadCount"], 3);
  assert_eq!(page1["edges"].as_array().unwrap().len(), 2);
  assert_eq!(page1["pageInfo"]["hasNextPage"], true);
  let end_cursor = page1["pageInfo"]["endCursor"].as_str().unwrap().to_string();

  let page2 = structured_ok(
    &mcp_tool_call(
      &app,
      &alice_token,
      "notification_list",
      json!({ "first": 2, "after": end_cursor }),
    )
    .await,
    "notification_list(page2)",
  );
  assert_eq!(page2["edges"].as_array().unwrap().len(), 1);
  assert_eq!(page2["pageInfo"]["hasNextPage"], false);
  let all_alice_str = format!("{page1}{page2}");
  assert!(
    !all_alice_str.contains(&bob_n.id.to_string()),
    "Alice's inbox must never include Bob's notification"
  );

  // Cross-user isolation: Bob cannot mark Alice's notification read.
  let cross_mark = structured_ok(
    &mcp_tool_call(
      &app,
      &bob_token,
      "notification_mark_read",
      json!({
        "notification_id": n1.id,
        "idempotency_key": format!("p6-bob-cross-{}", Uuid::new_v4().simple())
      }),
    )
    .await,
    "notification_mark_read(cross-user)",
  );
  assert_eq!(cross_mark["markedRead"], false);
  assert_eq!(cross_mark["unreadCount"], 1);

  // Alice marks n1 read (with idempotent replay) then marks all remaining read.
  let mark_key = format!("p6-alice-mark-{}", Uuid::new_v4().simple());
  let marked = structured_ok(
    &mcp_tool_call(
      &app,
      &alice_token,
      "notification_mark_read",
      json!({ "notification_id": n1.id, "idempotency_key": mark_key }),
    )
    .await,
    "notification_mark_read(alice)",
  );
  assert_eq!(marked["markedRead"], true);
  assert_eq!(marked["unreadCount"], 2);
  let marked_replay = structured_ok(
    &mcp_tool_call(
      &app,
      &alice_token,
      "notification_mark_read",
      json!({ "notification_id": n1.id, "idempotency_key": mark_key }),
    )
    .await,
    "notification_mark_read(replay)",
  );
  assert_eq!(marked_replay["markedRead"], true);

  let marked_all = structured_ok(
    &mcp_tool_call(
      &app,
      &alice_token,
      "notification_mark_all_read",
      json!({ "idempotency_key": format!("p6-alice-all-{}", Uuid::new_v4().simple()) }),
    )
    .await,
    "notification_mark_all_read",
  );
  assert_eq!(marked_all["markedCount"], 2);
  assert_eq!(marked_all["unreadCount"], 0);

  // Bob's inbox remains untouched (still 1 unread).
  let bob_list = structured_ok(
    &mcp_tool_call(&app, &bob_token, "notification_list", json!({})).await,
    "notification_list(bob)",
  );
  assert_eq!(bob_list["unreadCount"], 1);

  // 2. Workspace recent activity per-doc DocAction::Read filtering.
  let doc_a = structured_ok(
    &mcp_tool_call(
      &app,
      &alice_token,
      "create_page",
      json!({ "workspace_id": workspace_id, "title": "Activity Doc A", "content_markdown": "Hello A" }),
    )
    .await,
    "create_page(A)",
  );
  let doc_a_ext = doc_a["externalId"].as_str().unwrap().to_string();
  let _doc_b = structured_ok(
    &mcp_tool_call(
      &app,
      &alice_token,
      "create_page",
      json!({ "workspace_id": workspace_id, "title": "Activity Doc B", "content_markdown": "Hello B" }),
    )
    .await,
    "create_page(B)",
  );

  let alice_act = structured_ok(
    &mcp_tool_call(
      &app,
      &alice_token,
      "workspace_recent_activity_list",
      json!({ "workspace_id": workspace_id, "include_last_accessed_members": true }),
    )
    .await,
    "workspace_recent_activity_list(alice)",
  );
  assert_eq!(alice_act["totalCount"], 2);
  assert_eq!(alice_act["lastAccessedMembersVisible"], true);

  // External user has no per-doc grant yet -> sees 0 docs & no member roster.
  let ext_act = structured_ok(
    &mcp_tool_call(
      &app,
      &ext_token,
      "workspace_recent_activity_list",
      json!({ "workspace_id": workspace_id, "include_last_accessed_members": true }),
    )
    .await,
    "workspace_recent_activity_list(external)",
  );
  assert_eq!(ext_act["totalCount"], 0);
  assert_eq!(ext_act["lastAccessedMembersVisible"], false);

  // 3. Document audit feed: DocAction::Read enforcement + global exclusion + redaction.
  let doc_a_internal: Uuid = sqlx::query_scalar("SELECT id FROM docs WHERE workspace_id = $1 AND external_id = $2")
    .bind(workspace_id)
    .bind(&doc_a_ext)
    .fetch_one(&pool)
    .await
    .expect("doc_a internal id");

  let audit_tag = Uuid::new_v4().simple().to_string();
  let leak_email = format!("secret-alice-{audit_tag}@internal.test");
  let secret_token = format!("tok_audit_secret_{audit_tag}");
  let doc_audit_id = Uuid::new_v4();
  let global_audit_id = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO admin_audit_log \
       (id, event_key, category, target_type, target_id, target_label, actor_user_id, actor_label, actor_kind, credential_type, credential_id, new_value, metadata, created_at) \
     VALUES \
       ($1, 'document_metadata.set', 'document_version', 'document', $2, 'Activity Doc A', $3, $4, 'api_key', 'api_key', 'cred-secret-id', $5, $6, now()), \
       ($7, 'organization.policy.update', 'organization', 'organization', $8, 'global-sentinel', $3, $4, 'user', NULL, NULL, '{}', $9, now())",
  )
  .bind(doc_audit_id)
  .bind(doc_a_internal.to_string())
  .bind(alice)
  .bind(&leak_email)
  .bind(json!({
    "docId": doc_a_internal.to_string(),
    "workspaceId": workspace_id.to_string(),
    "status": "published",
    "secretToken": secret_token
  }))
  .bind(json!({
    "testTag": audit_tag,
    "api_key_id": "key-uuid-leak",
    "password": "plain-password-leak",
    "safeNote": "ok"
  }))
  .bind(global_audit_id)
  .bind(format!("global-{audit_tag}"))
  .bind(json!({ "testTag": audit_tag }))
  .execute(&pool)
  .await
  .expect("seed audit rows");

  // External without DocAction::Read is denied.
  assert_is_tool_error(
    &mcp_tool_call(
      &app,
      &ext_token,
      "doc_audit_list",
      json!({ "workspace_id": workspace_id, "external_id": doc_a_ext }),
    )
    .await,
    "doc_audit_list(external denied)",
  );

  // Alice reads redacted document audit log.
  let audit_out = structured_ok(
    &mcp_tool_call(
      &app,
      &alice_token,
      "doc_audit_list",
      json!({ "workspace_id": workspace_id, "external_id": doc_a_ext }),
    )
    .await,
    "doc_audit_list(alice)",
  );
  let entries = audit_out["entries"].as_array().unwrap();
  assert!(
    entries.iter().any(|e| e["eventKey"] == "document_metadata.set"),
    "expected document_metadata.set entry: {audit_out}"
  );
  let audit_serialized = audit_out.to_string();
  for forbidden in [
    leak_email.as_str(),
    secret_token.as_str(),
    "cred-secret-id",
    "key-uuid-leak",
    "plain-password-leak",
    "global-sentinel",
    "organization.policy.update",
  ] {
    assert!(
      !audit_serialized.contains(forbidden),
      "doc_audit_list leaked forbidden field/value '{forbidden}': {audit_out}"
    );
  }

  // 4. Read-only user_preferences_get strictly scoped to API-key owner.
  let prefs = structured_ok(
    &mcp_tool_call(&app, &alice_token, "user_preferences_get", json!({})).await,
    "user_preferences_get",
  );
  assert_eq!(prefs["userId"], alice.to_string());
  assert!(prefs["locale"].is_string());
  assert!(prefs["timezone"].is_string());
  assert!(prefs["notifications"]["receiveMentionEmail"].is_boolean());
  assert!(prefs["notifications"]["notifyCreatedDocuments"].is_boolean());
  // Unknown user_id parameter is rejected by deny_unknown_fields.
  assert_is_tool_error(
    &mcp_tool_call(&app, &alice_token, "user_preferences_get", json!({ "user_id": bob })).await,
    "user_preferences_get(reject user_id)",
  );

  sqlx::query("DELETE FROM admin_audit_log WHERE id IN ($1, $2)")
    .bind(doc_audit_id)
    .bind(global_audit_id)
    .execute(&pool)
    .await
    .ok();
  helpers::cleanup_users(&pool, &[alice, bob, ext_user]).await;
}

// ─── 4. MCP-FC-23: Branding & PDF Export Settings ACLs & Updates

#[tokio::test]
async fn inv_mcp_phase6_branding_and_pdf_export_settings_acls() {
  let (app, pool, _auth, state, _worker) = setup_phase6_mcp_app_with_config(|_| {}).await;

  let owner = helpers::create_user(&pool, &format!("p6-br-own-{}", Uuid::new_v4().simple()), false).await;
  let collab = helpers::create_user(&pool, &format!("p6-br-col-{}", Uuid::new_v4().simple()), false).await;
  let reader = helpers::create_user(&pool, &format!("p6-br-rdr-{}", Uuid::new_v4().simple()), false).await;
  let workspace_id = helpers::create_workspace(&pool, owner).await;
  add_member_with_role(&pool, workspace_id, collab, "Collaborator").await;
  add_member_with_role(&pool, workspace_id, reader, "Reader").await;

  let (_, owner_token) = create_mcp_key(&state, owner, &["read:workspaces", "write:workspaces"]).await;
  let (_, collab_token) = create_mcp_key(&state, collab, &["read:workspaces", "write:workspaces"]).await;
  let (_, reader_token) = create_mcp_key(&state, reader, &["read:workspaces", "write:workspaces"]).await;

  // 1. Reader lacks SettingsRead and is denied on all 4 branding/PDF settings reads.
  for tool in [
    "workspace_branding_get",
    "workspace_theme_catalog_list",
    "document_branding_get",
    "pdf_export_settings_get",
  ] {
    assert_is_tool_error(
      &mcp_tool_call(&app, &reader_token, tool, json!({ "workspace_id": workspace_id })).await,
      &format!("{tool}(reader denied)"),
    );
  }

  // 2. Collaborator (SettingsRead) succeeds on all 4 reads, denied on both writes.
  let ws_branding = structured_ok(
    &mcp_tool_call(
      &app,
      &collab_token,
      "workspace_branding_get",
      json!({ "workspace_id": workspace_id }),
    )
    .await,
    "workspace_branding_get",
  );
  assert_eq!(ws_branding["workspaceId"], workspace_id.to_string());
  assert!(!ws_branding["theme"]["slug"].as_str().unwrap().is_empty());

  let catalog = structured_ok(
    &mcp_tool_call(
      &app,
      &collab_token,
      "workspace_theme_catalog_list",
      json!({ "workspace_id": workspace_id }),
    )
    .await,
    "workspace_theme_catalog_list",
  );
  assert!(!catalog["themes"].as_array().unwrap().is_empty());

  let doc_branding = structured_ok(
    &mcp_tool_call(
      &app,
      &collab_token,
      "document_branding_get",
      json!({ "workspace_id": workspace_id }),
    )
    .await,
    "document_branding_get",
  );
  assert_eq!(doc_branding["workspaceId"], workspace_id.to_string());

  let pdf_settings = structured_ok(
    &mcp_tool_call(
      &app,
      &collab_token,
      "pdf_export_settings_get",
      json!({ "workspace_id": workspace_id }),
    )
    .await,
    "pdf_export_settings_get",
  );
  assert_eq!(pdf_settings["workspaceId"], workspace_id.to_string());
  assert_eq!(pdf_settings["ligaturesEnabled"], true);

  // Collaborator lacks SettingsUpdate -> denied on both writes.
  assert_is_tool_error(
    &mcp_tool_call(
      &app,
      &collab_token,
      "document_branding_update",
      json!({
        "workspace_id": workspace_id,
        "footer_text": "Unauthorized",
        "idempotency_key": format!("p6-col-dbu-{}", Uuid::new_v4().simple())
      }),
    )
    .await,
    "document_branding_update(collab denied)",
  );
  assert_is_tool_error(
    &mcp_tool_call(
      &app,
      &collab_token,
      "pdf_export_settings_update",
      json!({
        "workspace_id": workspace_id,
        "paper_size": "Letter",
        "idempotency_key": format!("p6-col-pdfu-{}", Uuid::new_v4().simple())
      }),
    )
    .await,
    "pdf_export_settings_update(collab denied)",
  );

  // 3. Owner updates document branding (rejects half color pair, applies full pair + footer, replays cleanly).
  assert_is_tool_error(
    &mcp_tool_call(
      &app,
      &owner_token,
      "document_branding_update",
      json!({
        "workspace_id": workspace_id,
        "primary_color": "#112233",
        "idempotency_key": format!("p6-half-col-{}", Uuid::new_v4().simple())
      }),
    )
    .await,
    "document_branding_update(half color pair rejected)",
  );

  let dbu_key = format!("p6-own-dbu-{}", Uuid::new_v4().simple());
  let dbu = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "document_branding_update",
      json!({
        "workspace_id": workspace_id,
        "footer_text": "Confidential — Acme Corp",
        "primary_color": "#1A2B3C",
        "accent_color": "#4D5E6F",
        "idempotency_key": dbu_key
      }),
    )
    .await,
    "document_branding_update",
  );
  assert_eq!(dbu["footerText"], "Confidential — Acme Corp");
  assert_eq!(dbu["brandColorPrimary"], "#1a2b3c");
  assert_eq!(dbu["brandColorAccent"], "#4d5e6f");
  let dbu_replay = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "document_branding_update",
      json!({
        "workspace_id": workspace_id,
        "footer_text": "Confidential — Acme Corp",
        "primary_color": "#1A2B3C",
        "accent_color": "#4D5E6F",
        "idempotency_key": dbu_key
      }),
    )
    .await,
    "document_branding_update(replay)",
  );
  assert_eq!(dbu_replay, dbu);

  // Switch color policy to plain.
  let dbu_plain = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "document_branding_update",
      json!({
        "workspace_id": workspace_id,
        "color_policy": "plain",
        "idempotency_key": format!("p6-own-plain-{}", Uuid::new_v4().simple())
      }),
    )
    .await,
    "document_branding_update(plain)",
  );
  assert_eq!(dbu_plain["colorPolicy"], "plain");
  assert_eq!(dbu_plain["colorPaletteKey"], "plain");

  // 4. Owner updates PDF export settings + idempotent replay + readback.
  let pdf_key = format!("p6-own-pdfu-{}", Uuid::new_v4().simple());
  let pdf_upd = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "pdf_export_settings_update",
      json!({
        "workspace_id": workspace_id,
        "paper_size": "Letter",
        "locale": "de-DE",
        "color_profile": "CMYK_FOGRA39",
        "image_quality": "high",
        "ligatures_enabled": false,
        "idempotency_key": pdf_key
      }),
    )
    .await,
    "pdf_export_settings_update",
  );
  assert_eq!(pdf_upd["defaultPaperSize"], "Letter");
  assert_eq!(pdf_upd["defaultLocale"], "de-DE");
  assert_eq!(pdf_upd["defaultColorProfile"], "CMYK_FOGRA39");
  assert_eq!(pdf_upd["defaultImageQuality"], "high");
  assert_eq!(pdf_upd["ligaturesEnabled"], false);

  let pdf_replay = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "pdf_export_settings_update",
      json!({
        "workspace_id": workspace_id,
        "paper_size": "Letter",
        "locale": "de-DE",
        "color_profile": "CMYK_FOGRA39",
        "image_quality": "high",
        "ligatures_enabled": false,
        "idempotency_key": pdf_key
      }),
    )
    .await,
    "pdf_export_settings_update(replay)",
  );
  assert_eq!(pdf_replay, pdf_upd);

  helpers::cleanup_users(&pool, &[owner, collab, reader]).await;
}

// ─── 5. MCP-FC-23: Audio Transcription Visibility Gating & End-to-End Flow

struct TestTranscriptionJobHandler(Arc<myoxus_api::state::ApiState>);

#[async_trait]
impl JobHandler for TestTranscriptionJobHandler {
  fn queue_name(&self) -> &str {
    "copilot"
  }

  async fn process(&self, job: &Job) -> Result<Option<Value>, JobError> {
    self
      .0
      .transcription_pipeline()
      .map_err(|e| JobError::Retryable(e.to_string()))?
      .process_queued(
        job
          .name
          .strip_prefix("copilot.transcript.")
          .expect("audio delivery action"),
        &job.id,
        &job.data,
        self.0.transcription_service().await,
        self.0.transcription_job_policy(),
      )
      .await
      .map_err(|e| JobError::Retryable(e.to_string()))?;
    Ok(None)
  }
}

#[tokio::test]
async fn inv_mcp_phase6_transcription_gating_and_submission() {
  // Part A: STT disabled/unconfigured -> tools MUST be hidden from tools/list
  //         and fail closed when invoked directly.
  {
    let (app, pool, _auth, state, _worker) = setup_phase6_mcp_app_with_config(|cfg| {
      cfg.transcription.enabled = false;
      cfg.transcription.endpoint.clear();
      cfg.transcription.model.clear();
    })
    .await;
    let user = helpers::create_user(&pool, &format!("p6-stt-off-{}", Uuid::new_v4().simple()), false).await;
    let workspace_id = helpers::create_workspace(&pool, user).await;
    let (_, token) = create_mcp_key(
      &state,
      user,
      &["read:docs", "write:docs", "read:workspaces", "write:workspaces"],
    )
    .await;

    let visible = mcp_list_all_tool_names(&app, &token).await;
    assert!(
      !visible.contains("transcription_submit"),
      "transcription_submit must be hidden when STT is unconfigured"
    );
    assert!(
      !visible.contains("transcription_status_get"),
      "transcription_status_get must be hidden when STT is unconfigured"
    );

    assert_is_tool_error(
      &mcp_tool_call(
        &app,
        &token,
        "transcription_submit",
        json!({
          "workspace_id": workspace_id,
          "blob_key": "audio/sample.wav",
          "idempotency_key": format!("p6-stt-off-sub-{}", Uuid::new_v4().simple())
        }),
      )
      .await,
      "transcription_submit(STT disabled fails closed)",
    );
    assert_is_tool_error(
      &mcp_tool_call(
        &app,
        &token,
        "transcription_status_get",
        json!({ "workspace_id": workspace_id, "job_id": Uuid::new_v4() }),
      )
      .await,
      "transcription_status_get(STT disabled fails closed)",
    );

    helpers::cleanup_users(&pool, &[user]).await;
  }

  // Part B: STT enabled & configured -> tools visible in tools/list, submit
  //         valid audio workspace blob, process via mock STT endpoint, read transcript.
  let mock_router = Router::new().route(
    "/v1/audio/transcriptions",
    post(|_body: Bytes| async {
      (
        StatusCode::OK,
        Json(json!({
          "text": "Hello from MCP speech test.",
          "language": "en",
          "duration": 1.0,
          "segments": [
            { "text": "Hello from MCP speech test.", "start": 0.0, "end": 1.0 }
          ]
        })),
      )
    }),
  );
  let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
    .await
    .expect("bind mock STT listener");
  let mock_addr = listener.local_addr().expect("mock STT addr");
  let mock_server = tokio::spawn(axum::serve(listener, mock_router).into_future());
  let endpoint = format!("http://{mock_addr}/v1");

  let (app, pool, _auth, state, _worker) = setup_phase6_mcp_app_with_config(|cfg| {
    cfg.transcription.enabled = true;
    cfg.transcription.endpoint = endpoint.clone();
    cfg.transcription.model = "test-whisper".to_string();
    cfg.transcription.api_key = None;
    cfg.transcription.language = Some("en".to_string());
  })
  .await;

  let owner = helpers::create_user(&pool, &format!("p6-stt-own-{}", Uuid::new_v4().simple()), false).await;
  let other_collab = helpers::create_user(&pool, &format!("p6-stt-oth-{}", Uuid::new_v4().simple()), false).await;
  let reader = helpers::create_user(&pool, &format!("p6-stt-rdr-{}", Uuid::new_v4().simple()), false).await;
  let workspace_id = helpers::create_workspace(&pool, owner).await;
  add_member_with_role(&pool, workspace_id, other_collab, "Collaborator").await;
  add_member_with_role(&pool, workspace_id, reader, "Reader").await;

  let (_, owner_token) = create_mcp_key(&state, owner, &["read:docs", "write:docs"]).await;
  let (_, other_token) = create_mcp_key(&state, other_collab, &["read:docs", "write:docs"]).await;
  let (_, reader_token) = create_mcp_key(&state, reader, &["read:docs", "write:docs"]).await;

  let visible = mcp_list_all_tool_names(&app, &owner_token).await;
  assert!(
    visible.contains("transcription_submit") && visible.contains("transcription_status_get"),
    "transcription tools must be visible when STT is enabled & configured"
  );

  // Upload a valid 1s WAV blob to the workspace.
  let blob_key = format!("audio/mcp-test-{}.wav", Uuid::new_v4().simple());
  state
    .blob_service()
    .upload_single_part_blob(
      workspace_id,
      &blob_key,
      Bytes::from(minimal_wav_1s()),
      "audio/wav",
      Some("audio/wav".to_string()),
      None,
    )
    .await
    .expect("upload test wav blob");

  // Reader lacks WorkspaceAction::Transcription / CreateDoc -> denied.
  assert_is_tool_error(
    &mcp_tool_call(
      &app,
      &reader_token,
      "transcription_submit",
      json!({
        "workspace_id": workspace_id,
        "blob_key": blob_key,
        "idempotency_key": format!("p6-stt-rdr-{}", Uuid::new_v4().simple())
      }),
    )
    .await,
    "transcription_submit(reader denied)",
  );

  // Start worker runtime to process the transcription queue job.
  let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
  let mut runtime = WorkerRuntime::new(
    state.redis_queue().expect("redis queue wired"),
    RuntimeConfig {
      poll_timeout_seconds: 1,
      stall_check_interval_ms: 1000,
      shutdown_timeout_seconds: 3,
      ..Default::default()
    },
    shutdown_rx,
  );
  runtime.register(
    TestTranscriptionJobHandler(Arc::new(state.clone())),
    QueueConfig {
      concurrency: 1,
      max_attempts: 2,
      ..Default::default()
    },
  );
  let worker_handles = runtime.spawn();

  // Owner submits transcription + replays idempotently.
  let sub_key = format!("p6-stt-sub-{}", Uuid::new_v4().simple());
  let submitted = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "transcription_submit",
      json!({
        "workspace_id": workspace_id,
        "blob_key": blob_key,
        "idempotency_key": sub_key
      }),
    )
    .await,
    "transcription_submit",
  );
  let job_id = submitted["jobId"].as_str().expect("jobId").to_string();

  let submitted_replay = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "transcription_submit",
      json!({
        "workspace_id": workspace_id,
        "blob_key": blob_key,
        "idempotency_key": sub_key
      }),
    )
    .await,
    "transcription_submit(replay)",
  );
  assert_eq!(submitted_replay["jobId"], job_id);

  // Poll transcription_status_get until finished.
  let mut final_status = Value::Null;
  for _ in 0..40 {
    let status = structured_ok(
      &mcp_tool_call(
        &app,
        &owner_token,
        "transcription_status_get",
        json!({ "workspace_id": workspace_id, "job_id": job_id }),
      )
      .await,
      "transcription_status_get",
    );
    if status["status"] == "finished" {
      final_status = status;
      break;
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
  }
  assert_eq!(final_status["status"], "finished", "job did not finish in time");
  assert_eq!(final_status["text"], "Hello from MCP speech test.");
  assert_eq!(final_status["segments"].as_array().unwrap().len(), 1);

  // Another user in the same workspace cannot read owner's transcription job.
  assert_is_tool_error(
    &mcp_tool_call(
      &app,
      &other_token,
      "transcription_status_get",
      json!({ "workspace_id": workspace_id, "job_id": job_id }),
    )
    .await,
    "transcription_status_get(foreign user denied)",
  );

  let _ = shutdown_tx.send(true);
  for handle in worker_handles {
    let _ = tokio::time::timeout(Duration::from_secs(5), handle).await;
  }
  mock_server.abort();
  helpers::cleanup_users(&pool, &[owner, other_collab, reader]).await;
}
