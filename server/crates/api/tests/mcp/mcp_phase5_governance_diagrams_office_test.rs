// SPDX-License-Identifier: AGPL-3.0-or-later
//! End-to-end PostgreSQL + HTTP MCP integration tests for Phase 5
//! (`MCP-FC-17`, `MCP-FC-18`, `MCP-FC-19`):
//! - `MCP-FC-17`: `doc_permissions_get`, `doc_access_update` (grant/revoke
//!   immediately changes External/Reader visibility), `doc_version_diff`
//!   (two versions & version-vs-current, denies unauthorized readers per
//!   `LRN-20260501-DOCVER-DIFF-AUTH`), `doc_version_update` (rename/pin/unpin),
//!   `doc_version_delete` (refuses pinned), `doc_history_capture`, `trash_list`,
//!   and `doc_delete_permanently` (refuses active untrashed docs, replays cleanly).
//! - `MCP-FC-18`: roundtrip create/read/patch of `bpmn`, `attachment` (+ standalone
//!   `attachment_page_create`), `embed_synced_doc`, `table_of_contents`,
//!   `document_index`, and `event`; `diagram_mermaid_validate` (invalid vs valid
//!   with SVG); `diagram_template_list` & `diagram_template_get` over shipped
//!   Mermaid and BPMN diagram bundles.
//! - `MCP-FC-19`: DOCX/ODT blob -> `document_import_office` -> edit ->
//!   `document_export_office` + Bearer HTTP download (and invalid Bearer
//!   no-cookie-fallback rejection); PDF/DOCX `blob_extract_text` pagination;
//!   `pdf_export_history_list` & `pdf_export_cancel`; `workspace_export_bundle`
//!   (`obsidian_vault` and `selection` containing mixed Page/Presentation/Workbook
//!   docs + Bearer HTTP downloads).

use std::io::Cursor;
use std::path::Path;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use http_body_util::BodyExt;
use myoxus_application::api_key::ApiKeyService;
use myoxus_application::audit::AuditRecorder;
use myoxus_application::document_metadata::DocumentMetadataService;
use myoxus_application::template_registry::TemplateRegistryService;
use myoxus_application::workspace_export::ObsidianVaultExportService;
use myoxus_domain::template_registry::{ProvisioningMode, SelectionMode};
use myoxus_infrastructure::api_key::SqlxApiKeyStore;
use myoxus_infrastructure::audit::PgAuditLogStore;
use myoxus_infrastructure::auth::SqlxAuthStore;
use myoxus_infrastructure::document_metadata::PgDocumentMetadataRepository;
use myoxus_infrastructure::document_metadata_policy::PgDocumentMetadataPolicyRepository;
use myoxus_infrastructure::document_version::PgDocumentVersionRepository;
use myoxus_infrastructure::template_registry::SqlxTemplateRegistryStore;
use myoxus_infrastructure::workspace::SqlxWorkspaceStore;
use myoxus_infrastructure::workspace_import::PgWorkspaceImportRepository;
use myoxus_infrastructure::workspace_tags::PgWorkspaceTagRepository;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

use crate::helpers;

const TEST_ORIGIN: &str = "https://phase5-test.myoxus.example";
const TEST_HOST: &str = "phase5-test.myoxus.example";

async fn setup_phase5_mcp_app() -> (Router, PgPool, Arc<SqlxAuthStore>, myoxus_api::state::ApiState) {
  let (_, pool, auth_store, state) = helpers::setup_app_with_config_override_and_state(|cfg| {
    cfg.server.origin = TEST_ORIGIN.to_string();
    cfg.mcp.enabled = true;
    cfg.template_registry.enabled = true;
  })
  .await;

  sqlx::query("DELETE FROM app_configs WHERE id = 'template_registry.enabled'")
    .execute(&pool)
    .await
    .ok();

  let template_service = TemplateRegistryService::new(Arc::new(SqlxTemplateRegistryStore::new(pool.clone())))
    .with_materialization(state.doc().clone(), state.storage().clone());
  let doc_metadata_service = DocumentMetadataService::new(Arc::new(PgDocumentMetadataRepository::new(pool.clone())));
  let workspace_export_service = Arc::new(ObsidianVaultExportService::new(
    state.permission_service(),
    Arc::new(SqlxWorkspaceStore::new(
      pool.clone(),
      helpers::database_starter_catalog(),
    )),
    state.doc().clone(),
    Arc::new(doc_metadata_service.clone()),
    Arc::new(PgWorkspaceTagRepository::new(
      pool.clone(),
      helpers::database_starter_catalog(),
    )),
    state.blob_service(),
    Arc::new(PgWorkspaceImportRepository::new(pool.clone())),
  ));

  let state = state
    .with_audit_recorder(AuditRecorder::new(Arc::new(PgAuditLogStore::new(pool.clone()))))
    .with_api_key_service(ApiKeyService::new(Arc::new(SqlxApiKeyStore::new(pool.clone()))))
    .with_document_metadata_service(doc_metadata_service)
    .with_document_metadata_policy_repo(Arc::new(PgDocumentMetadataPolicyRepository::new(pool.clone())))
    .with_document_version_repo(Arc::new(PgDocumentVersionRepository::new(pool.clone())))
    .with_template_registry_service(template_service)
    .with_workspace_export_service(workspace_export_service);

  let app = myoxus_api::build_router_for_mcp_integration_tests(state.clone());
  (app, pool, auth_store, state)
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
      format!("phase5-test-{}", Uuid::new_v4().simple()),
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

async fn seed_shipped_template(
  state: &myoxus_api::state::ApiState,
  admin_user: Uuid,
  workspace_id: Uuid,
  category_dir: &str,
  shipped_slug: &str,
  shipped_filename: &str,
) -> (Uuid, String, Uuid) {
  let registry = state.template_registry().expect("template registry wired");
  let unique_slug = format!("{shipped_slug}-{}", &Uuid::new_v4().simple().to_string()[..8]);
  let path = Path::new(env!("CARGO_MANIFEST_DIR"))
    .join("../../templates")
    .join(category_dir)
    .join(shipped_slug)
    .join(shipped_filename);
  let raw_bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("read shipped bundle {}: {e}", path.display()));
  let mut parsed =
    myoxus_application::template_registry::bundle::parse_bundle(&raw_bytes).expect("parse shipped bundle");
  parsed.manifest.template_id = unique_slug.clone();
  parsed.manifest.checksum = myoxus_application::template_registry::bundle::compute_diagram_bundle_checksum(
    &parsed.manifest,
    parsed.preview_bytes.as_deref(),
  );
  let repacked = myoxus_application::template_registry::bundle::create_export_bundle_from_parsed(&parsed)
    .expect("repack bundle with unique test slug");

  let (entry, revision, _) = registry
    .import_from_bundle_with_filename(&repacked, &format!("{unique_slug}.zip"), admin_user)
    .await
    .expect("import template bundle");
  registry
    .publish_revision(revision.id)
    .await
    .expect("publish template revision");
  registry
    .assign_template_to_workspace(
      workspace_id,
      entry.id,
      SelectionMode::Published,
      None,
      ProvisioningMode::SeedOnce,
    )
    .await
    .expect("assign template to workspace");

  (entry.id, unique_slug, revision.id)
}

async fn cleanup_templates(pool: &PgPool, template_ids: &[Uuid]) {
  if template_ids.is_empty() {
    return;
  }
  sqlx::query("DELETE FROM workspace_template_policies WHERE template_id = ANY($1)")
    .bind(template_ids)
    .execute(pool)
    .await
    .ok();
  sqlx::query("DELETE FROM template_revisions WHERE template_id = ANY($1)")
    .bind(template_ids)
    .execute(pool)
    .await
    .ok();
  sqlx::query("DELETE FROM template_catalog WHERE id = ANY($1)")
    .bind(template_ids)
    .execute(pool)
    .await
    .ok();
}

/// Builds a compact spec-valid PDF 1.4 document with one page per entry in `pages`,
/// using standard Type1 Helvetica text operators so `pdf-extract` extracts every line cleanly.
fn build_minimal_pdf_bytes(pages: &[&str]) -> Vec<u8> {
  assert!(!pages.is_empty());
  let mut pdf = Vec::new();
  pdf.extend_from_slice(b"%PDF-1.4\n");

  // Object numbering:
  // 1 = Catalog, 2 = Pages, 3 = Helvetica Font
  // For each page i: (4 + 2*i) = Page, (5 + 2*i) = Content Stream
  let mut offsets: Vec<usize> = vec![0]; // 1-indexed placeholder
  let page_ids: Vec<usize> = (0..pages.len()).map(|i| 4 + 2 * i).collect();

  let write_obj = |buf: &mut Vec<u8>, offsets: &mut Vec<usize>, id: usize, body: &str| {
    offsets.push(buf.len());
    buf.extend_from_slice(format!("{id} 0 obj\n{body}\nendobj\n").as_bytes());
  };

  write_obj(&mut pdf, &mut offsets, 1, "<< /Type /Catalog /Pages 2 0 R >>");
  let kids = page_ids
    .iter()
    .map(|id| format!("{id} 0 R"))
    .collect::<Vec<_>>()
    .join(" ");
  write_obj(
    &mut pdf,
    &mut offsets,
    2,
    &format!("<< /Type /Pages /Kids [ {kids} ] /Count {} >>", pages.len()),
  );
  write_obj(
    &mut pdf,
    &mut offsets,
    3,
    "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
  );

  for (idx, text) in pages.iter().enumerate() {
    let page_id = 4 + 2 * idx;
    let stream_id = 5 + 2 * idx;
    let escaped = text.replace('\\', "\\\\").replace('(', "\\(").replace(')', "\\)");
    let stream = format!("BT /F1 12 Tf 72 720 Td ({escaped}) Tj ET");
    write_obj(
      &mut pdf,
      &mut offsets,
      page_id,
      &format!(
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 3 0 R >> >> /Contents {stream_id} 0 R >>"
      ),
    );
    write_obj(
      &mut pdf,
      &mut offsets,
      stream_id,
      &format!("<< /Length {} >>\nstream\n{stream}\nendstream", stream.len()),
    );
  }

  let xref_offset = pdf.len();
  pdf.extend_from_slice(format!("xref\n0 {}\n", offsets.len()).as_bytes());
  pdf.extend_from_slice(b"0000000000 65535 f \n");
  for offset in offsets.iter().skip(1) {
    pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
  }
  pdf.extend_from_slice(
    format!(
      "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n",
      offsets.len()
    )
    .as_bytes(),
  );
  pdf
}

// ─── MCP-FC-17: Document ACL, Version Diff/Lifecycle & Trash Governance ───────

#[tokio::test]
async fn inv_mcp_phase5_doc_governance_acl_versions_and_trash() {
  let (app, pool, _auth_store, state) = setup_phase5_mcp_app().await;

  let owner = helpers::create_user(&pool, &format!("p5-gov-own-{}", Uuid::new_v4().simple()), true).await;
  let reader = helpers::create_user(&pool, &format!("p5-gov-rdr-{}", Uuid::new_v4().simple()), false).await;
  let external = helpers::create_user(&pool, &format!("p5-gov-ext-{}", Uuid::new_v4().simple()), false).await;
  let workspace_id = helpers::create_workspace(&pool, owner).await;
  helpers::create_workspace_root_doc(&pool, workspace_id, owner).await;
  add_member_with_role(&pool, workspace_id, reader, "Reader").await;
  add_member_with_role(&pool, workspace_id, external, "External").await;

  let (_own_kid, owner_token) = create_mcp_key(
    &state,
    owner,
    &["read:workspaces", "read:docs", "write:docs", "read:databases"],
  )
  .await;
  let (_rdr_kid, reader_token) = create_mcp_key(&state, reader, &["read:docs", "write:docs"]).await;
  let (_ext_kid, ext_token) = create_mcp_key(&state, external, &["read:docs", "write:docs"]).await;

  // 1. Create a document with initial content.
  let created = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "create_page",
      json!({
        "workspace_id": workspace_id,
        "title": "Governance Spec",
        "content_markdown": "# Governance Spec\n\nInitial baseline paragraph."
      }),
    )
    .await,
    "create_page",
  );
  let external_id = created["externalId"].as_str().expect("externalId").to_string();

  // 2. Owner reads permissions; External is denied before grant.
  let own_perms = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "doc_permissions_get",
      json!({ "workspace_id": workspace_id, "external_id": external_id }),
    )
    .await,
    "doc_permissions_get",
  );
  assert_eq!(own_perms["permissions"]["docUsersManage"], true);
  assert_eq!(own_perms["grantedUsersVisible"], true);

  assert_is_tool_error(
    &mcp_tool_call(
      &app,
      &ext_token,
      "doc_permissions_get",
      json!({ "workspace_id": workspace_id, "external_id": external_id }),
    )
    .await,
    "doc_permissions_get(external denied)",
  );

  // 3. Grant Reader access to External via doc_access_update (and test replay).
  let grant_key = format!("p5-grant-{}", Uuid::new_v4().simple());
  let grant_args = json!({
    "workspace_id": workspace_id,
    "external_id": external_id,
    "default_role": "Reader",
    "grants": [{ "user_id": external, "role": "Reader" }],
    "idempotency_key": grant_key,
  });
  let grant_res = structured_ok(
    &mcp_tool_call(&app, &owner_token, "doc_access_update", grant_args.clone()).await,
    "doc_access_update(grant)",
  );
  assert_eq!(grant_res["defaultRoleUpdated"], true);
  assert_eq!(grant_res["grantedCount"], 1);
  assert_eq!(grant_res["permissions"]["defaultRole"], "Reader");

  let grant_replay = structured_ok(
    &mcp_tool_call(&app, &owner_token, "doc_access_update", grant_args).await,
    "doc_access_update(replay)",
  );
  assert_eq!(grant_replay["grantedCount"], 1);

  // External can now read doc permissions and doc content, but cannot manage ACL.
  let ext_perms = structured_ok(
    &mcp_tool_call(
      &app,
      &ext_token,
      "doc_permissions_get",
      json!({ "workspace_id": workspace_id, "external_id": external_id }),
    )
    .await,
    "doc_permissions_get(external after grant)",
  );
  assert_eq!(ext_perms["effectiveRole"], "Reader");
  assert_eq!(ext_perms["permissions"]["docRead"], true);
  assert_eq!(ext_perms["permissions"]["docUsersManage"], false);

  assert_is_tool_error(
    &mcp_tool_call(
      &app,
      &ext_token,
      "doc_access_update",
      json!({
        "workspace_id": workspace_id,
        "external_id": external_id,
        "default_role": "Editor",
        "idempotency_key": format!("p5-ext-deny-{}", Uuid::new_v4().simple()),
      }),
    )
    .await,
    "doc_access_update(external denied)",
  );

  // 4. Revoke External -> immediately loses visibility.
  let revoke_res = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "doc_access_update",
      json!({
        "workspace_id": workspace_id,
        "external_id": external_id,
        "revoke_user_ids": [external],
        "idempotency_key": format!("p5-revoke-{}", Uuid::new_v4().simple()),
      }),
    )
    .await,
    "doc_access_update(revoke)",
  );
  assert_eq!(revoke_res["revokedCount"], 1);

  assert_is_tool_error(
    &mcp_tool_call(
      &app,
      &ext_token,
      "doc_permissions_get",
      json!({ "workspace_id": workspace_id, "external_id": external_id }),
    )
    .await,
    "doc_permissions_get(external after revoke)",
  );

  // 5. Capture history v1, edit document, capture history v2, diff both modes.
  let cap1 = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "doc_history_capture",
      json!({
        "workspace_id": workspace_id,
        "external_id": external_id,
        "name": "Baseline v1",
        "description": "First milestone",
        "idempotency_key": format!("p5-cap1-{}", Uuid::new_v4().simple()),
      }),
    )
    .await,
    "doc_history_capture(v1)",
  );
  let v1_id = cap1["version"]["id"].as_str().expect("v1 version id").to_string();

  structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "doc_patch",
      json!({
        "workspace_id": workspace_id,
        "external_id": external_id,
        "operation": "append_blocks",
        "fragment": {
          "schemaVersion": "myoxus.document-fragment.v1",
          "blocks": [{ "kind": "paragraph", "text": [{ "text": "Second milestone addition." }] }]
        },
        "idempotency_key": format!("p5-edit1-{}", Uuid::new_v4().simple()),
      }),
    )
    .await,
    "doc_patch(append)",
  );

  let cap2 = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "doc_history_capture",
      json!({
        "workspace_id": workspace_id,
        "external_id": external_id,
        "name": "Milestone v2",
        "idempotency_key": format!("p5-cap2-{}", Uuid::new_v4().simple()),
      }),
    )
    .await,
    "doc_history_capture(v2)",
  );
  let v2_id = cap2["version"]["id"].as_str().expect("v2 version id").to_string();

  // Diff v1 -> v2 (authorized Reader & Owner)
  let diff_versions = structured_ok(
    &mcp_tool_call(
      &app,
      &reader_token,
      "doc_version_diff",
      json!({
        "workspace_id": workspace_id,
        "external_id": external_id,
        "from_version_id": v1_id,
        "to_version_id": v2_id,
      }),
    )
    .await,
    "doc_version_diff(v1->v2)",
  );
  assert_eq!(diff_versions["changed"], true);
  assert_eq!(diff_versions["comparedAgainstCurrent"], false);
  assert!(
    diff_versions["totalBlockDiffs"].as_u64().unwrap_or(0) >= 1,
    "expected block diffs between v1 and v2: {diff_versions}"
  );

  // Diff v1 -> current (to_version_id omitted)
  let diff_current = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "doc_version_diff",
      json!({
        "workspace_id": workspace_id,
        "external_id": external_id,
        "from_version_id": v1_id,
      }),
    )
    .await,
    "doc_version_diff(v1->current)",
  );
  assert_eq!(diff_current["comparedAgainstCurrent"], true);
  assert_eq!(diff_current["changed"], true);

  // LRN-20260501-DOCVER-DIFF-AUTH: revoked External actor MUST be denied diff.
  assert_is_tool_error(
    &mcp_tool_call(
      &app,
      &ext_token,
      "doc_version_diff",
      json!({
        "workspace_id": workspace_id,
        "external_id": external_id,
        "from_version_id": v1_id,
        "to_version_id": v2_id,
      }),
    )
    .await,
    "doc_version_diff(unauthorized external denied)",
  );

  // 6. doc_version_update (rename + pin) & doc_version_delete (refuse pinned -> unpin -> delete).
  let pinned = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "doc_version_update",
      json!({
        "workspace_id": workspace_id,
        "external_id": external_id,
        "version_id": v2_id,
        "label": "Milestone v2 Final",
        "description": "Pinned for audit",
        "pinned": true,
        "idempotency_key": format!("p5-vupd1-{}", Uuid::new_v4().simple()),
      }),
    )
    .await,
    "doc_version_update(rename+pin)",
  );
  assert_eq!(pinned["version"]["label"], "Milestone v2 Final");
  assert_eq!(pinned["version"]["isPinned"], true);

  // Deleting a pinned version must be refused.
  assert_is_tool_error(
    &mcp_tool_call(
      &app,
      &owner_token,
      "doc_version_delete",
      json!({
        "workspace_id": workspace_id,
        "external_id": external_id,
        "version_id": v2_id,
        "idempotency_key": format!("p5-vdel-pin-{}", Uuid::new_v4().simple()),
      }),
    )
    .await,
    "doc_version_delete(pinned refused)",
  );

  // Unpin and delete cleanly.
  let unpinned = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "doc_version_update",
      json!({
        "workspace_id": workspace_id,
        "external_id": external_id,
        "version_id": v2_id,
        "pinned": false,
        "idempotency_key": format!("p5-vupd2-{}", Uuid::new_v4().simple()),
      }),
    )
    .await,
    "doc_version_update(unpin)",
  );
  assert_eq!(unpinned["version"]["isPinned"], false);

  let deleted_ver = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "doc_version_delete",
      json!({
        "workspace_id": workspace_id,
        "external_id": external_id,
        "version_id": v2_id,
        "idempotency_key": format!("p5-vdel-ok-{}", Uuid::new_v4().simple()),
      }),
    )
    .await,
    "doc_version_delete(unpinned)",
  );
  assert_eq!(deleted_ver["deleted"], true);

  // 7. Permanent delete refuses active (untrashed) documents.
  assert_is_tool_error(
    &mcp_tool_call(
      &app,
      &owner_token,
      "doc_delete_permanently",
      json!({
        "workspace_id": workspace_id,
        "external_id": external_id,
        "confirm": true,
        "expected_external_id": external_id,
        "idempotency_key": format!("p5-pdel-active-{}", Uuid::new_v4().simple()),
      }),
    )
    .await,
    "doc_delete_permanently(active refused)",
  );

  // 8. Soft-delete -> trash_list sees it -> doc_delete_permanently purges it + idempotent replay succeeds.
  structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "delete_page",
      json!({ "workspace_id": workspace_id, "external_id": external_id }),
    )
    .await,
    "delete_page",
  );

  let trash = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "trash_list",
      json!({ "workspace_id": workspace_id, "include_databases": true }),
    )
    .await,
    "trash_list",
  );
  let trashed_docs = trash["documents"].as_array().expect("documents array");
  assert!(
    trashed_docs
      .iter()
      .any(|d| d["externalId"].as_str() == Some(external_id.as_str())),
    "trashed doc must appear in trash_list: {trash}"
  );

  let purge_key = format!("p5-purge-{}", Uuid::new_v4().simple());
  let purge_args = json!({
    "workspace_id": workspace_id,
    "external_id": external_id,
    "confirm": true,
    "expected_external_id": external_id,
    "idempotency_key": purge_key,
  });
  let purged = structured_ok(
    &mcp_tool_call(&app, &owner_token, "doc_delete_permanently", purge_args.clone()).await,
    "doc_delete_permanently(trashed)",
  );
  assert_eq!(purged["deleted"], true);

  // Idempotent replay after purge returns cached receipt cleanly.
  let purge_replay = structured_ok(
    &mcp_tool_call(&app, &owner_token, "doc_delete_permanently", purge_args).await,
    "doc_delete_permanently(replay)",
  );
  assert_eq!(purge_replay["deleted"], true);
  assert_eq!(purge_replay["externalId"], external_id);

  let trash_after = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "trash_list",
      json!({ "workspace_id": workspace_id }),
    )
    .await,
    "trash_list(after purge)",
  );
  assert!(
    !trash_after["documents"]
      .as_array()
      .unwrap()
      .iter()
      .any(|d| d["externalId"].as_str() == Some(external_id.as_str())),
    "purged doc must no longer appear in trash_list"
  );

  helpers::cleanup_users(&pool, &[owner, reader, external]).await;
}

// ─── MCP-FC-18: Rich Native Blocks, Attachment Page, Mermaid & Diagram Templates

#[tokio::test]
async fn inv_mcp_phase5_rich_blocks_attachment_page_mermaid_and_templates() {
  let _guard = helpers::TEMPLATE_REGISTRY_LOCK
    .get_or_init(|| std::sync::Mutex::new(()))
    .lock()
    .unwrap_or_else(|poisoned| poisoned.into_inner());
  let (app, pool, _auth_store, state) = setup_phase5_mcp_app().await;

  let owner = helpers::create_user(&pool, &format!("p5-blk-own-{}", Uuid::new_v4().simple()), true).await;
  let workspace_id = helpers::create_workspace(&pool, owner).await;
  helpers::create_workspace_root_doc(&pool, workspace_id, owner).await;

  let (_own_kid, owner_token) = create_mcp_key(
    &state,
    owner,
    &[
      "read:workspaces",
      "read:docs",
      "write:docs",
      "read:calendar",
      "write:calendar",
    ],
  )
  .await;

  // 1. Seed verified workspace targets: blob, target page, folder, and calendar event.
  let blob_key = format!("phase5-attach-{}.pdf", Uuid::new_v4().simple());
  let pdf_bytes = build_minimal_pdf_bytes(&["Attachment Specification Page 1"]);
  structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "blob_upload",
      json!({
        "workspace_id": workspace_id,
        "key": blob_key,
        "mime": "application/pdf",
        "dataBase64": BASE64.encode(&pdf_bytes),
      }),
    )
    .await,
    "blob_upload",
  );

  let target_page = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "create_page",
      json!({ "workspace_id": workspace_id, "title": "Synced Target" }),
    )
    .await,
    "create_page(target)",
  );
  let target_ext_id = target_page["externalId"]
    .as_str()
    .expect("target externalId")
    .to_string();

  let folder = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "folder_create",
      json!({ "workspace_id": workspace_id, "name": "Architecture" }),
    )
    .await,
    "folder_create",
  );
  let folder_id = folder["folder"]["id"].as_str().expect("folder id").to_string();

  let cal_event = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "calendar_event_create",
      json!({
        "workspace_id": workspace_id,
        "title": "Architecture Review",
        "starts_at": "2026-12-22T10:00:00Z",
        "ends_at": "2026-12-22T11:00:00Z",
        "idempotency_key": format!("p5-cal-{}", Uuid::new_v4().simple()),
      }),
    )
    .await,
    "calendar_event_create",
  );
  let event_id = cal_event["id"].as_str().expect("calendar event id").to_string();

  // 2. Create page with all 6 new native rich block kinds and read back in structured mode.
  let bpmn_v1 = "<definitions id=\"d1\"><process id=\"p1\"/></definitions>";
  let host_page = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "create_page",
      json!({
        "workspace_id": workspace_id,
        "title": "Rich Blocks Hub",
        "fragment": {
          "schemaVersion": "myoxus.document-fragment.v1",
          "blocks": [
            { "kind": "bpmn", "xml": bpmn_v1, "title": "Order Flow", "caption": "Draft v1" },
            { "kind": "attachment", "sourceId": blob_key, "name": "spec.pdf", "caption": "Primary spec" },
            { "kind": "embed_synced_doc", "pageId": target_ext_id, "caption": "Embedded target" },
            { "kind": "table_of_contents", "maxDepth": 4 },
            { "kind": "document_index", "folderId": folder_id, "title": "Architecture Docs" },
            { "kind": "event", "eventId": event_id }
          ]
        }
      }),
    )
    .await,
    "create_page(rich blocks)",
  );
  let host_ext_id = host_page["externalId"].as_str().expect("host externalId").to_string();

  let read_before = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "read_doc",
      json!({ "workspace_id": workspace_id, "external_id": host_ext_id, "representation": "structured" }),
    )
    .await,
    "read_doc(structured before patch)",
  );
  let blocks = read_before["document"]["blocks"].as_array().expect("structured blocks");
  let bpmn_block = blocks.iter().find(|b| b["kind"] == "bpmn").expect("bpmn block");
  assert_eq!(bpmn_block["xml"], bpmn_v1);
  assert_eq!(bpmn_block["title"], "Order Flow");
  let bpmn_block_id = bpmn_block["blockId"].as_str().expect("bpmn blockId").to_string();

  let attach_block = blocks
    .iter()
    .find(|b| b["kind"] == "attachment")
    .expect("attachment block");
  assert_eq!(attach_block["sourceId"], blob_key);
  assert_eq!(attach_block["name"], "spec.pdf");
  let attach_block_id = attach_block["blockId"].as_str().expect("attach blockId").to_string();

  let embed_block = blocks
    .iter()
    .find(|b| b["kind"] == "embed_synced_doc")
    .expect("embed_synced_doc block");
  assert_eq!(embed_block["pageId"], target_ext_id);

  let toc_block = blocks
    .iter()
    .find(|b| b["kind"] == "table_of_contents")
    .expect("table_of_contents block");
  assert_eq!(toc_block["maxLevel"], 4);
  let toc_block_id = toc_block["blockId"].as_str().expect("toc blockId").to_string();

  let idx_block = blocks
    .iter()
    .find(|b| b["kind"] == "document_index")
    .expect("document_index block");
  assert_eq!(idx_block["folderId"], folder_id);
  assert_eq!(idx_block["title"], "Architecture Docs");

  let ev_block = blocks.iter().find(|b| b["kind"] == "event").expect("event block");
  assert_eq!(ev_block["eventId"], event_id);

  // 3. Patch rich block properties via doc_patch(update_block_properties).
  let bpmn_v2 = "<definitions id=\"d2\"><process id=\"p2\"/></definitions>";
  structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "doc_patch",
      json!({
        "workspace_id": workspace_id,
        "external_id": host_ext_id,
        "operation": "update_block_properties",
        "block_id": bpmn_block_id,
        "properties": { "xml": bpmn_v2, "title": "Order Flow v2" },
        "idempotency_key": format!("p5-patch-bpmn-{}", Uuid::new_v4().simple()),
      }),
    )
    .await,
    "doc_patch(bpmn)",
  );
  structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "doc_patch",
      json!({
        "workspace_id": workspace_id,
        "external_id": host_ext_id,
        "operation": "update_block_properties",
        "block_id": attach_block_id,
        "properties": { "name": "spec-v2.pdf" },
        "idempotency_key": format!("p5-patch-att-{}", Uuid::new_v4().simple()),
      }),
    )
    .await,
    "doc_patch(attachment)",
  );
  structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "doc_patch",
      json!({
        "workspace_id": workspace_id,
        "external_id": host_ext_id,
        "operation": "update_block_properties",
        "block_id": toc_block_id,
        "properties": { "maxDepth": 2 },
        "idempotency_key": format!("p5-patch-toc-{}", Uuid::new_v4().simple()),
      }),
    )
    .await,
    "doc_patch(toc)",
  );

  let read_after = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "read_doc",
      json!({ "workspace_id": workspace_id, "external_id": host_ext_id, "representation": "structured" }),
    )
    .await,
    "read_doc(structured after patch)",
  );
  let after_blocks = read_after["document"]["blocks"].as_array().expect("blocks after patch");
  let bpmn_after = after_blocks.iter().find(|b| b["kind"] == "bpmn").expect("bpmn after");
  assert_eq!(bpmn_after["xml"], bpmn_v2);
  assert_eq!(bpmn_after["title"], "Order Flow v2");
  let att_after = after_blocks
    .iter()
    .find(|b| b["kind"] == "attachment")
    .expect("attachment after");
  assert_eq!(att_after["name"], "spec-v2.pdf");
  let toc_after = after_blocks
    .iter()
    .find(|b| b["kind"] == "table_of_contents")
    .expect("toc after");
  assert_eq!(toc_after["maxLevel"], 2);

  // 4. Standalone Attachment Page creation with folder placement & idempotency replay.
  let ap_key = format!("p5-ap-{}", Uuid::new_v4().simple());
  let ap_args = json!({
    "workspace_id": workspace_id,
    "blob_key": blob_key,
    "title": "Standalone Spec Page",
    "name": "spec.pdf",
    "embed": true,
    "folder_id": folder_id,
    "idempotency_key": ap_key,
  });
  let ap_created = structured_ok(
    &mcp_tool_call(&app, &owner_token, "attachment_page_create", ap_args.clone()).await,
    "attachment_page_create",
  );
  let ap_replay = structured_ok(
    &mcp_tool_call(&app, &owner_token, "attachment_page_create", ap_args).await,
    "attachment_page_create(replay)",
  );
  assert_eq!(ap_created["externalId"], ap_replay["externalId"]);
  assert_eq!(ap_created["folderId"], folder_id);

  // 5. diagram_mermaid_validate: invalid rejected, valid returns SVG + dimensions.
  let bad_mmd = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "diagram_mermaid_validate",
      json!({ "source": "not_a_valid_mermaid_diagram ::: broken >>>", "include_svg": true }),
    )
    .await,
    "diagram_mermaid_validate(invalid)",
  );
  assert_eq!(bad_mmd["valid"], false);
  assert!(
    !bad_mmd["diagnostics"].as_array().unwrap().is_empty(),
    "invalid mermaid must emit diagnostics"
  );
  assert!(bad_mmd["svg"].is_null());

  let good_mmd = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "diagram_mermaid_validate",
      json!({ "source": "flowchart LR\n  A[Request] --> B[Approved]", "include_svg": true }),
    )
    .await,
    "diagram_mermaid_validate(valid)",
  );
  assert_eq!(good_mmd["valid"], true);
  assert_eq!(good_mmd["diagramType"], "flowchart");
  assert!(
    good_mmd["svg"].as_str().is_some_and(|s| s.contains("<svg")),
    "valid mermaid with include_svg=true must return SVG"
  );

  // 6. Curated diagram template catalog over shipped Mermaid & BPMN bundles.
  let (mmd_tpl_id, _mmd_slug, mmd_rev_id) = seed_shipped_template(
    &state,
    owner,
    workspace_id,
    "diagrams",
    "myoxus-mermaid-templates",
    "1.0.1.zip",
  )
  .await;
  let (bpmn_tpl_id, _bpmn_slug, bpmn_rev_id) = seed_shipped_template(
    &state,
    owner,
    workspace_id,
    "diagrams",
    "myoxus-bpmn-templates",
    "1.0.1.zip",
  )
  .await;

  let mmd_list = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "diagram_template_list",
      json!({ "workspace_id": workspace_id, "format": "mermaid", "locale": "en" }),
    )
    .await,
    "diagram_template_list(mermaid)",
  );
  let mmd_bundles = mmd_list["bundles"].as_array().expect("mermaid bundles");
  let first_mmd_bundle = mmd_bundles
    .iter()
    .find(|b| b["revisionId"].as_str() == Some(&mmd_rev_id.to_string()))
    .expect("seeded mermaid bundle present");
  let first_mmd_entry_id = first_mmd_bundle["templates"][0]["id"]
    .as_str()
    .expect("first mermaid entry id")
    .to_string();

  let mmd_detail = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "diagram_template_get",
      json!({
        "workspace_id": workspace_id,
        "revision_id": mmd_rev_id,
        "template_id": first_mmd_entry_id,
      }),
    )
    .await,
    "diagram_template_get(mermaid)",
  );
  assert_eq!(mmd_detail["format"], "mermaid");
  assert!(!mmd_detail["source"].as_str().unwrap_or("").trim().is_empty());

  let bpmn_list = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "diagram_template_list",
      json!({ "workspace_id": workspace_id, "format": "bpmn", "locale": "en" }),
    )
    .await,
    "diagram_template_list(bpmn)",
  );
  let first_bpmn_bundle = bpmn_list["bundles"]
    .as_array()
    .unwrap()
    .iter()
    .find(|b| b["revisionId"].as_str() == Some(&bpmn_rev_id.to_string()))
    .expect("seeded bpmn bundle present");
  let first_bpmn_entry_id = first_bpmn_bundle["templates"][0]["id"]
    .as_str()
    .expect("first bpmn entry id")
    .to_string();

  let bpmn_detail = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "diagram_template_get",
      json!({
        "workspace_id": workspace_id,
        "revision_id": bpmn_rev_id,
        "template_id": first_bpmn_entry_id,
      }),
    )
    .await,
    "diagram_template_get(bpmn)",
  );
  assert_eq!(bpmn_detail["format"], "bpmn");
  assert!(
    bpmn_detail["source"].as_str().unwrap_or("").contains('<'),
    "BPMN template must return XML source"
  );

  cleanup_templates(&pool, &[mmd_tpl_id, bpmn_tpl_id]).await;
  helpers::cleanup_users(&pool, &[owner]).await;
}

// ─── MCP-FC-19: Office Hub, Blob Extract, PDF History/Cancel & Bundles ────────

#[tokio::test]
async fn inv_mcp_phase5_office_hub_blob_extract_pdf_lifecycle_and_bundles() {
  let _guard = helpers::TEMPLATE_REGISTRY_LOCK
    .get_or_init(|| std::sync::Mutex::new(()))
    .lock()
    .unwrap_or_else(|poisoned| poisoned.into_inner());
  let (app, pool, auth_store, state) = setup_phase5_mcp_app().await;

  let owner = helpers::create_user(&pool, &format!("p5-off-own-{}", Uuid::new_v4().simple()), true).await;
  let reader = helpers::create_user(&pool, &format!("p5-off-rdr-{}", Uuid::new_v4().simple()), false).await;
  let workspace_id = helpers::create_workspace(&pool, owner).await;
  helpers::create_workspace_root_doc(&pool, workspace_id, owner).await;
  add_member_with_role(&pool, workspace_id, reader, "Reader").await;

  let owner_session = helpers::create_session(&auth_store, owner).await;
  let (_own_kid, owner_token) = create_mcp_key(&state, owner, &["read:workspaces", "read:docs", "write:docs"]).await;
  let (_rdr_kid, reader_token) = create_mcp_key(&state, reader, &["read:docs"]).await;

  // 1. Create source Page, export to DOCX & ODT, verify Bearer download + invalid-Bearer rejection.
  let source_page = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "create_page",
      json!({
        "workspace_id": workspace_id,
        "title": "Quarterly Office Report",
        "content_markdown": "# Quarterly Office Report\n\nRevenue grew by 24 percent across all divisions."
      }),
    )
    .await,
    "create_page(office source)",
  );
  let page_ext_id = source_page["externalId"].as_str().expect("page externalId").to_string();

  let docx_export = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "document_export_office",
      json!({
        "workspace_id": workspace_id,
        "external_id": page_ext_id,
        "format": "docx",
        "inline_base64": true,
      }),
    )
    .await,
    "document_export_office(docx)",
  );
  let docx_bytes = BASE64
    .decode(docx_export["dataBase64"].as_str().expect("docx base64"))
    .expect("decode docx base64");
  assert_eq!(&docx_bytes[0..4], b"PK\x03\x04");
  let docx_download_path = docx_export["downloadPath"].as_str().expect("docx downloadPath");

  let bearer_docx = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri(docx_download_path)
        .header(header::HOST, TEST_HOST)
        .header(header::AUTHORIZATION, format!("Bearer {owner_token}"))
        .body(Body::empty())
        .expect("bearer docx request"),
    )
    .await
    .expect("bearer docx response");
  assert_eq!(bearer_docx.status(), StatusCode::OK);
  let downloaded_docx = body_bytes(bearer_docx).await;
  assert_eq!(&downloaded_docx[0..4], b"PK\x03\x04");

  // Explicit invalid Bearer must return 401 even when valid session cookie is attached.
  let invalid_bearer = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri(docx_download_path)
        .header(header::HOST, TEST_HOST)
        .header(header::AUTHORIZATION, "Bearer myoxus_invalid_token_phase5")
        .header(header::COOKIE, format!("affine_session={owner_session}"))
        .body(Body::empty())
        .expect("invalid bearer docx request"),
    )
    .await
    .expect("invalid bearer docx response");
  assert_eq!(invalid_bearer.status(), StatusCode::UNAUTHORIZED);

  let odt_export = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "document_export_office",
      json!({
        "workspace_id": workspace_id,
        "external_id": page_ext_id,
        "format": "odt",
        "inline_base64": true,
      }),
    )
    .await,
    "document_export_office(odt)",
  );
  let odt_bytes = BASE64
    .decode(odt_export["dataBase64"].as_str().expect("odt base64"))
    .expect("decode odt base64");
  assert_eq!(&odt_bytes[0..4], b"PK\x03\x04");

  // 2. Upload DOCX & ODT blobs -> document_import_office -> edit -> re-export.
  let docx_blob_key = format!("office-in-{}.docx", Uuid::new_v4().simple());
  structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "blob_upload",
      json!({
        "workspace_id": workspace_id,
        "key": docx_blob_key,
        "mime": "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "dataBase64": BASE64.encode(&docx_bytes),
      }),
    )
    .await,
    "blob_upload(docx)",
  );

  let import_key = format!("p5-imp-docx-{}", Uuid::new_v4().simple());
  let import_args = json!({
    "workspace_id": workspace_id,
    "blob_key": docx_blob_key,
    "filename": "report.docx",
    "title": "Imported Office Report",
    "idempotency_key": import_key,
  });
  let imported = structured_ok(
    &mcp_tool_call(&app, &owner_token, "document_import_office", import_args.clone()).await,
    "document_import_office(docx)",
  );
  let imported_replay = structured_ok(
    &mcp_tool_call(&app, &owner_token, "document_import_office", import_args).await,
    "document_import_office(replay)",
  );
  assert_eq!(imported["externalId"], imported_replay["externalId"]);
  assert_eq!(imported["format"], "docx");
  let imported_ext_id = imported["externalId"]
    .as_str()
    .expect("imported externalId")
    .to_string();

  structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "doc_patch",
      json!({
        "workspace_id": workspace_id,
        "external_id": imported_ext_id,
        "operation": "append_blocks",
        "fragment": {
          "schemaVersion": "myoxus.document-fragment.v1",
          "blocks": [{ "kind": "paragraph", "text": [{ "text": "Edited after Office import." }] }]
        },
        "idempotency_key": format!("p5-edit-imp-{}", Uuid::new_v4().simple()),
      }),
    )
    .await,
    "doc_patch(imported office doc)",
  );

  let reexported = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "document_export_office",
      json!({
        "workspace_id": workspace_id,
        "external_id": imported_ext_id,
        "format": "odt",
        "inline_base64": false,
      }),
    )
    .await,
    "document_export_office(reexport odt)",
  );
  assert_eq!(reexported["format"], "odt");
  assert!(reexported["dataBase64"].is_null());
  assert_eq!(reexported["inlineBase64Omitted"], false);

  // 3. blob_extract_text on PDF & DOCX with pagination.
  let pdf_blob_key = format!("extract-sample-{}.pdf", Uuid::new_v4().simple());
  let sample_pdf = build_minimal_pdf_bytes(&["Chapter One Executive Summary", "Chapter Two Financial Outlook"]);
  structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "blob_upload",
      json!({
        "workspace_id": workspace_id,
        "key": pdf_blob_key,
        "mime": "application/pdf",
        "dataBase64": BASE64.encode(&sample_pdf),
      }),
    )
    .await,
    "blob_upload(pdf)",
  );

  let pdf_extracted = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "blob_extract_text",
      json!({
        "workspace_id": workspace_id,
        "key": pdf_blob_key,
        "chunk_offset": 0,
        "chunk_limit": 1,
        "max_chars": 4096,
      }),
    )
    .await,
    "blob_extract_text(pdf)",
  );
  assert_eq!(pdf_extracted["format"], "pdf");
  assert_eq!(pdf_extracted["pageCount"], 2);
  assert!(pdf_extracted["text"].as_str().unwrap_or("").contains("Chapter"));

  let docx_extracted = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "blob_extract_text",
      json!({
        "workspace_id": workspace_id,
        "key": docx_blob_key,
        "filename": "report.docx",
        "chunk_offset": 0,
        "chunk_limit": 10,
      }),
    )
    .await,
    "blob_extract_text(docx)",
  );
  assert_eq!(docx_extracted["format"], "docx");
  assert!(docx_extracted["text"].as_str().unwrap_or("").contains("Revenue grew"));

  // 4. pdf_export_history_list & pdf_export_cancel (ownership check + cancel + replay).
  let page_internal_id: Uuid = sqlx::query_scalar("SELECT id FROM docs WHERE workspace_id = $1 AND external_id = $2")
    .bind(workspace_id)
    .bind(&page_ext_id)
    .fetch_one(&pool)
    .await
    .expect("resolve internal page id");
  let queued_job_id: Uuid = sqlx::query_scalar(
    "INSERT INTO pdf_export_jobs (workspace_id, doc_id, requested_by, template_id, render_inputs, options_hash, status, sync_or_async) \
     VALUES ($1, $2, $3, 'default', '{}'::jsonb, $4, 'queued', 'async') RETURNING id",
  )
  .bind(workspace_id)
  .bind(page_internal_id)
  .bind(owner)
  .bind(format!("hash-{}", Uuid::new_v4().simple()))
  .fetch_one(&pool)
  .await
  .expect("insert queued pdf job");

  let history = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "pdf_export_history_list",
      json!({ "workspace_id": workspace_id, "external_id": page_ext_id, "limit": 10 }),
    )
    .await,
    "pdf_export_history_list",
  );
  let jobs = history["jobs"].as_array().expect("jobs array");
  assert!(
    jobs
      .iter()
      .any(|j| j["jobId"].as_str() == Some(&queued_job_id.to_string()) && j["status"] == "queued"),
    "queued job must appear in pdf_export_history_list: {history}"
  );

  // Non-owner Reader is denied cancellation.
  assert_is_tool_error(
    &mcp_tool_call(
      &app,
      &reader_token,
      "pdf_export_cancel",
      json!({
        "job_id": queued_job_id,
        "idempotency_key": format!("p5-cancel-deny-{}", Uuid::new_v4().simple()),
      }),
    )
    .await,
    "pdf_export_cancel(non-owner denied)",
  );

  // Requester cancels cleanly and replays cleanly.
  let cancel_key = format!("p5-cancel-{}", Uuid::new_v4().simple());
  let cancel_args = json!({ "job_id": queued_job_id, "idempotency_key": cancel_key });
  let cancelled = structured_ok(
    &mcp_tool_call(&app, &owner_token, "pdf_export_cancel", cancel_args.clone()).await,
    "pdf_export_cancel",
  );
  assert_eq!(cancelled["cancelled"], true);
  let cancel_replay = structured_ok(
    &mcp_tool_call(&app, &owner_token, "pdf_export_cancel", cancel_args).await,
    "pdf_export_cancel(replay)",
  );
  assert_eq!(cancel_replay["cancelled"], true);

  // 5. Mixed Page + Presentation + Workbook selection ZIP & Obsidian Vault export + Bearer downloads.
  let (clean_tpl_id, clean_slug, _clean_rev) = seed_shipped_template(
    &state,
    owner,
    workspace_id,
    "presentations",
    "myoxus-clean-16x9",
    "1.0.3.zip",
  )
  .await;
  let pres = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "presentation_create",
      json!({
        "workspace_id": workspace_id,
        "title": "Board Deck",
        "template_id": clean_slug,
        "idempotency_key": format!("p5-pres-{}", Uuid::new_v4().simple()),
        "slides": [{ "layout": "title", "title": "Board Summary", "subtitle": "Q4" }],
      }),
    )
    .await,
    "presentation_create",
  );
  let pres_ext_id = pres["externalId"].as_str().expect("pres externalId").to_string();

  let wb = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "workbook_create",
      json!({
        "workspace_id": workspace_id,
        "title": "Revenue Model",
        "idempotency_key": format!("p5-wb-{}", Uuid::new_v4().simple()),
        "sheets": [{
          "name": "Summary",
          "rows": [["Quarter", "Amount"], ["Q4", 42000]]
        }]
      }),
    )
    .await,
    "workbook_create",
  );
  let wb_ext_id = wb["externalId"].as_str().expect("workbook externalId").to_string();

  // Obsidian Vault bundle + Bearer GET download
  let obsidian = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "workspace_export_bundle",
      json!({
        "workspace_id": workspace_id,
        "format": "obsidian_vault",
        "inline_base64": true,
      }),
    )
    .await,
    "workspace_export_bundle(obsidian_vault)",
  );
  assert_eq!(obsidian["format"], "obsidian_vault");
  assert_eq!(obsidian["downloadMethod"], "GET");
  let obs_zip_bytes = BASE64
    .decode(obsidian["dataBase64"].as_str().expect("obsidian base64"))
    .expect("decode obsidian zip");
  assert_eq!(
    hex::encode(Sha256::digest(&obs_zip_bytes)),
    obsidian["sha256"].as_str().unwrap()
  );

  let bearer_obs = app
    .clone()
    .oneshot(
      Request::builder()
        .method("GET")
        .uri(obsidian["downloadPath"].as_str().expect("obsidian downloadPath"))
        .header(header::HOST, TEST_HOST)
        .header(header::AUTHORIZATION, format!("Bearer {owner_token}"))
        .body(Body::empty())
        .expect("bearer obsidian request"),
    )
    .await
    .expect("bearer obsidian response");
  assert_eq!(bearer_obs.status(), StatusCode::OK);

  // Selection bundle containing Page + Presentation + Workbook
  let selection = structured_ok(
    &mcp_tool_call(
      &app,
      &owner_token,
      "workspace_export_bundle",
      json!({
        "workspace_id": workspace_id,
        "format": "selection",
        "external_ids": [page_ext_id, pres_ext_id, wb_ext_id],
        "page_format": "docx",
        "inline_base64": true,
      }),
    )
    .await,
    "workspace_export_bundle(selection)",
  );
  assert_eq!(selection["format"], "selection");
  assert_eq!(selection["documentCount"], 3);
  assert_eq!(selection["downloadMethod"], "POST");
  let sel_zip_bytes = BASE64
    .decode(selection["dataBase64"].as_str().expect("selection base64"))
    .expect("decode selection zip");
  assert_eq!(
    hex::encode(Sha256::digest(&sel_zip_bytes)),
    selection["sha256"].as_str().unwrap()
  );

  // Inspect selection ZIP entries: must include .docx, .pptx, and .xlsx.
  let mut archive = zip::ZipArchive::new(Cursor::new(&sel_zip_bytes)).expect("open selection zip");
  let names: Vec<String> = (0..archive.len())
    .map(|i| {
      archive
        .by_index(i)
        .expect("zip entry")
        .name()
        .expect("zip entry name")
        .into_owned()
    })
    .collect();
  assert!(
    names.iter().any(|n| n.ends_with(".docx")),
    "selection ZIP missing .docx: {names:?}"
  );
  assert!(
    names.iter().any(|n| n.ends_with(".pptx")),
    "selection ZIP missing .pptx: {names:?}"
  );
  assert!(
    names.iter().any(|n| n.ends_with(".xlsx")),
    "selection ZIP missing .xlsx: {names:?}"
  );

  // Verify Bearer HTTP download of selection endpoint directly.
  let bearer_sel = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri(selection["downloadPath"].as_str().expect("selection downloadPath"))
        .header(header::HOST, TEST_HOST)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {owner_token}"))
        .body(Body::from(selection["downloadBody"].to_string()))
        .expect("bearer selection request"),
    )
    .await
    .expect("bearer selection response");
  assert_eq!(bearer_sel.status(), StatusCode::OK);
  let downloaded_sel = body_bytes(bearer_sel).await;
  assert_eq!(&downloaded_sel[0..4], b"PK\x03\x04");

  cleanup_templates(&pool, &[clean_tpl_id]).await;
  helpers::cleanup_users(&pool, &[owner, reader]).await;
}
