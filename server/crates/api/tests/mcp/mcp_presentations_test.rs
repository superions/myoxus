// SPDX-FileCopyrightText: 2026 Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! End-to-end PostgreSQL + HTTP MCP integration tests for native Presentations
//! (`MCP-FC-06`, `MCP-FC-07`, and `MCP-FC-08`):
//! - `presentation_template_list`, `presentation_create` (with idempotent replay and
//!   `document_presentation_state.primary_mode = 'presentation'`), `presentation_get`,
//!   `presentation_slide_get`, and live workspace/doc ACL enforcement (Reader/External).
//! - Atomic multi-op `presentation_patch` (slides, elements, groups, notes clearing,
//!   lossless template switching preserving user content + contrast adaptation, optimistic
//!   `expected_revision` conflict, unknown-field rejection, idempotent replay) and bounded
//!   WebP `presentation_preview` with MCP `ImageContent` + structured layout diagnostics.
//! - PowerPoint roundtrip: workspace blob -> `presentation_import_pptx` ->
//!   `presentation_patch` -> `presentation_export_pptx` (bounded inline Base64 + downloadPath)
//!   -> Bearer-authenticated `POST /api/workspaces/{ws}/docs/{external_id}/export/pptx`
//!   download, explicit invalid-Bearer no-cookie-fallback rejection, and revoked-key denial.

use std::path::Path;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use bytes::Bytes;
use http_body_util::BodyExt;
use myoxus_application::api_key::ApiKeyService;
use myoxus_application::audit::AuditRecorder;
use myoxus_application::document_metadata::DocumentMetadataService;
use myoxus_application::template_registry::TemplateRegistryService;
use myoxus_domain::template_registry::{ProvisioningMode, SelectionMode};
use myoxus_infrastructure::api_key::SqlxApiKeyStore;
use myoxus_infrastructure::audit::PgAuditLogStore;
use myoxus_infrastructure::auth::SqlxAuthStore;
use myoxus_infrastructure::document_metadata::PgDocumentMetadataRepository;
use myoxus_infrastructure::document_metadata_policy::PgDocumentMetadataPolicyRepository;
use myoxus_infrastructure::document_version::PgDocumentVersionRepository;
use myoxus_infrastructure::template_registry::SqlxTemplateRegistryStore;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

use crate::helpers;

const TEST_ORIGIN: &str = "https://presentations-test.myoxus.example";
const TEST_HOST: &str = "presentations-test.myoxus.example";

async fn setup_presentations_mcp_app() -> (Router, PgPool, Arc<SqlxAuthStore>, myoxus_api::state::ApiState) {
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

  let state = state
    .with_audit_recorder(AuditRecorder::new(Arc::new(PgAuditLogStore::new(pool.clone()))))
    .with_api_key_service(ApiKeyService::new(Arc::new(SqlxApiKeyStore::new(pool.clone()))))
    .with_document_metadata_service(DocumentMetadataService::new(Arc::new(
      PgDocumentMetadataRepository::new(pool.clone()),
    )))
    .with_document_metadata_policy_repo(Arc::new(PgDocumentMetadataPolicyRepository::new(pool.clone())))
    .with_document_version_repo(Arc::new(PgDocumentVersionRepository::new(pool.clone())))
    .with_template_registry_service(template_service);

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

fn assert_tool_error_code(envelope: &Value, expected_code: &str) {
  let result = &envelope["result"];
  assert_eq!(
    result.get("isError").and_then(Value::as_bool),
    Some(true),
    "expected tool error with code {expected_code}, got: {envelope}"
  );
  let code = result["structuredContent"]["code"].as_str().unwrap_or_default();
  assert_eq!(code, expected_code, "unexpected error code in {result}");
}

async fn create_mcp_key(state: &myoxus_api::state::ApiState, user_id: Uuid, scopes: &[&str]) -> (Uuid, String) {
  let api_keys = state.api_key_service();
  let (record, plaintext) = api_keys
    .generate(
      user_id,
      format!("pres-test-{}", Uuid::new_v4().simple()),
      scopes.iter().map(|s| s.to_string()).collect(),
      None,
    )
    .await
    .expect("generate test MCP API key");
  (record.id, plaintext)
}

async fn seed_presentation_template(
  state: &myoxus_api::state::ApiState,
  admin_user: Uuid,
  workspace_id: Uuid,
  shipped_slug: &str,
  shipped_filename: &str,
) -> (Uuid, String, Uuid) {
  let registry = state.template_registry().expect("template registry wired");
  let unique_slug = format!("{shipped_slug}-{}", &Uuid::new_v4().simple().to_string()[..8]);
  let path = Path::new(env!("CARGO_MANIFEST_DIR"))
    .join("../../templates/presentations")
    .join(shipped_slug)
    .join(shipped_filename);
  let raw_bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("read shipped bundle {}: {e}", path.display()));
  let mut parsed =
    myoxus_application::template_registry::bundle::parse_bundle(&raw_bytes).expect("parse shipped presentation bundle");
  parsed.manifest.template_id = unique_slug.clone();
  let repacked = myoxus_application::template_registry::bundle::create_export_bundle_from_parsed(&parsed)
    .expect("repack starter bundle with unique test slug");

  let (entry, revision, _) = registry
    .import_from_bundle_with_filename(&repacked, &format!("{unique_slug}.zip"), admin_user)
    .await
    .expect("import presentation template bundle");
  registry
    .publish_revision(revision.id)
    .await
    .expect("publish presentation template revision");
  registry
    .assign_template_to_workspace(
      workspace_id,
      entry.id,
      SelectionMode::Published,
      None,
      ProvisioningMode::SeedOnce,
    )
    .await
    .expect("assign presentation template to workspace");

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

// ─── MCP-FC-06: Template discovery, multi-slide create, replay, readback & ACL ───

#[tokio::test]
async fn inv_mcp_presentations_template_discovery_create_replay_readback_and_acl() {
  let _guard = helpers::TEMPLATE_REGISTRY_LOCK
    .get_or_init(|| std::sync::Mutex::new(()))
    .lock()
    .unwrap_or_else(|poisoned| poisoned.into_inner());
  let (app, pool, _auth_store, state) = setup_presentations_mcp_app().await;

  let owner = helpers::create_user(&pool, &format!("pres-own-{}", Uuid::new_v4().simple()), true).await;
  let reader = helpers::create_user(&pool, &format!("pres-rdr-{}", Uuid::new_v4().simple()), false).await;
  let external = helpers::create_user(&pool, &format!("pres-ext-{}", Uuid::new_v4().simple()), false).await;
  let workspace_id = helpers::create_workspace(&pool, owner).await;
  helpers::create_workspace_root_doc(&pool, workspace_id, owner).await;
  add_member_with_role(&pool, workspace_id, reader, "Reader").await;
  add_member_with_role(&pool, workspace_id, external, "External").await;

  let (clean_id, clean_slug, _clean_rev) =
    seed_presentation_template(&state, owner, workspace_id, "myoxus-clean-16x9", "1.0.3.zip").await;

  let (_owner_key_id, owner_token) =
    create_mcp_key(&state, owner, &["read:workspaces", "read:docs", "write:docs"]).await;
  let (_reader_key_id, reader_token) =
    create_mcp_key(&state, reader, &["read:workspaces", "read:docs", "write:docs"]).await;
  let (_ext_key_id, ext_token) =
    create_mcp_key(&state, external, &["read:workspaces", "read:docs", "write:docs"]).await;

  // 1. Discover templates via presentation_template_list.
  let list_resp = mcp_tool_call(
    &app,
    &owner_token,
    "presentation_template_list",
    json!({ "workspace_id": workspace_id, "locale": "en" }),
  )
  .await;
  let list_data = structured_ok(&list_resp, "presentation_template_list");
  let templates = list_data["templates"].as_array().expect("templates array");
  let clean_tpl = templates
    .iter()
    .find(|t| t["slug"].as_str() == Some(clean_slug.as_str()))
    .expect("seeded clean presentation template must be discovered");
  assert_eq!(clean_tpl["themeAdaptive"], true);
  assert_eq!(clean_tpl["aspectRatio"], "16:9");
  assert!(
    clean_tpl["layouts"].as_array().is_some_and(|l| l.len() >= 5),
    "template must expose layout safeZone and slot metadata"
  );

  // 2. Create multi-slide presentation with semantic slots and idempotency key.
  let create_args = json!({
    "workspace_id": workspace_id,
    "title": "Q4 Executive Deck",
    "idempotency_key": format!("pres-create-{}", Uuid::new_v4().simple()),
    "template_id": clean_slug,
    "slides": [
      {
        "layout": "title",
        "title": "Q4 Platform Review",
        "subtitle": "Reliability & MCP Launch",
        "notes": "Introduce the engineering milestones."
      },
      {
        "layout": "content",
        "title": "Key Achievements",
        "body_markdown": "- Shipped **Native Presentations** over MCP\n- Zero downtime migrations"
      },
      {
        "layout": "table",
        "title": "Latency SLOs",
        "table": {
          "columns": ["Service", "p95"],
          "rows": [["API", "42ms"], ["Preview", "310ms"]],
          "header_row": true,
          "striped": true
        }
      }
    ]
  });

  let create_resp = mcp_tool_call(&app, &owner_token, "presentation_create", create_args.clone()).await;
  let created = structured_ok(&create_resp, "presentation_create");
  let external_id = created["externalId"].as_str().expect("externalId").to_string();
  assert_eq!(created["slideCount"], 3);
  assert_eq!(created["primaryMode"], "presentation");
  assert_eq!(created["deckMeta"]["aspectRatio"], "16:9");

  // Verify `document_presentation_state.primary_mode = 'presentation'` persisted in PostgreSQL.
  let primary_mode: Option<String> = sqlx::query_scalar(
    "SELECT p.primary_mode FROM docs d JOIN document_presentation_state p ON p.doc_id = d.id WHERE d.workspace_id = $1 AND d.external_id = $2",
  )
  .bind(workspace_id)
  .bind(&external_id)
  .fetch_optional(&pool)
  .await
  .expect("query primary_mode")
  .flatten();
  assert_eq!(primary_mode.as_deref(), Some("presentation"));

  // 3. Idempotent replay returns identical externalId without creating a duplicate doc.
  let replay_resp = mcp_tool_call(&app, &owner_token, "presentation_create", create_args).await;
  let replayed = structured_ok(&replay_resp, "presentation_create (replay)");
  assert_eq!(replayed["externalId"], created["externalId"]);

  // 4. Readback via presentation_get and presentation_slide_get.
  let get_resp = mcp_tool_call(
    &app,
    &owner_token,
    "presentation_get",
    json!({ "workspace_id": workspace_id, "external_id": external_id }),
  )
  .await;
  let deck = structured_ok(&get_resp, "presentation_get");
  assert_eq!(deck["totalSlides"], 3);
  assert_eq!(deck["visibleSlides"], 3);
  assert_eq!(deck["slides"][0]["hasNotes"], true);
  assert_eq!(deck["slides"][1]["hasNotes"], false);

  let slide_get_resp = mcp_tool_call(
    &app,
    &owner_token,
    "presentation_slide_get",
    json!({
      "workspace_id": workspace_id,
      "external_id": external_id,
      "slide_numbers": [1, 2]
    }),
  )
  .await;
  let slides_detail = structured_ok(&slide_get_resp, "presentation_slide_get");
  assert_eq!(slides_detail["slides"].as_array().unwrap().len(), 2);
  assert_eq!(
    slides_detail["slides"][0]["notes"].as_str(),
    Some("Introduce the engineering milestones.")
  );
  let slide1_elems = slides_detail["slides"][0]["elements"].as_array().unwrap();
  assert!(
    slide1_elems
      .iter()
      .any(|e| e["deckRole"].is_null() && e["slideBound"]["w"].as_f64().unwrap_or(0.0) > 0.0),
    "user elements must expose slideBound and have null deckRole"
  );

  // 5. ACL enforcement: Reader can read but cannot create; External cannot read ungranted doc or create.
  let reader_get = mcp_tool_call(
    &app,
    &reader_token,
    "presentation_get",
    json!({ "workspace_id": workspace_id, "external_id": external_id }),
  )
  .await;
  assert_eq!(structured_ok(&reader_get, "reader presentation_get")["totalSlides"], 3);

  let reader_create = mcp_tool_call(
    &app,
    &reader_token,
    "presentation_create",
    json!({
      "workspace_id": workspace_id,
      "title": "Unauthorized Reader Deck",
      "idempotency_key": format!("rdr-{}", Uuid::new_v4().simple())
    }),
  )
  .await;
  assert_tool_error_code(&reader_create, "PERMISSION_DENIED");

  let ext_get = mcp_tool_call(
    &app,
    &ext_token,
    "presentation_get",
    json!({ "workspace_id": workspace_id, "external_id": external_id }),
  )
  .await;
  assert_tool_error_code(&ext_get, "PERMISSION_DENIED");

  cleanup_templates(&pool, &[clean_id]).await;
  helpers::cleanup_users(&pool, &[owner, reader, external]).await;
}

// ─── MCP-FC-07: Atomic presentation_patch, template switch, conflicts & WebP preview ───

#[tokio::test]
async fn inv_mcp_presentations_patch_atomic_ops_template_switch_conflict_and_preview() {
  let _guard = helpers::TEMPLATE_REGISTRY_LOCK
    .get_or_init(|| std::sync::Mutex::new(()))
    .lock()
    .unwrap_or_else(|poisoned| poisoned.into_inner());
  let (app, pool, _auth_store, state) = setup_presentations_mcp_app().await;

  let owner = helpers::create_user(&pool, &format!("pres-pat-{}", Uuid::new_v4().simple()), true).await;
  let workspace_id = helpers::create_workspace(&pool, owner).await;
  helpers::create_workspace_root_doc(&pool, workspace_id, owner).await;

  let (clean_id, clean_slug, _) =
    seed_presentation_template(&state, owner, workspace_id, "myoxus-clean-16x9", "1.0.3.zip").await;
  let (midnight_id, midnight_slug, _) =
    seed_presentation_template(&state, owner, workspace_id, "myoxus-midnight-16x9", "1.0.1.zip").await;
  let (_key_id, token) = create_mcp_key(&state, owner, &["read:workspaces", "read:docs", "write:docs"]).await;

  // Create initial deck from Clean template.
  let created = structured_ok(
    &mcp_tool_call(
      &app,
      &token,
      "presentation_create",
      json!({
        "workspace_id": workspace_id,
        "title": "Architecture Pitch",
        "idempotency_key": format!("patch-init-{}", Uuid::new_v4().simple()),
        "template_id": clean_slug,
        "slides": [
          { "layout": "title", "title": "System Overview", "subtitle": "2026 Roadmap", "notes": "Old notes" },
          { "layout": "content", "title": "Core Invariants", "body_markdown": "- In-place Yjs CRDT mutations\n- Lossless template switch" }
        ]
      }),
    )
    .await,
    "presentation_create",
  );
  let external_id = created["externalId"].as_str().unwrap().to_string();
  let rev1 = created["revision"].as_str().unwrap().to_string();
  let frame1_id = created["frameIds"][0].as_str().unwrap().to_string();
  let frame2_id = created["frameIds"][1].as_str().unwrap().to_string();

  // Capture user element IDs on slide 2 before switching templates.
  let before_slide2 = structured_ok(
    &mcp_tool_call(
      &app,
      &token,
      "presentation_slide_get",
      json!({ "workspace_id": workspace_id, "external_id": external_id, "frame_ids": [frame2_id] }),
    )
    .await,
    "presentation_slide_get (before)",
  );
  let user_ids_before: Vec<String> = before_slide2["slides"][0]["elements"]
    .as_array()
    .unwrap()
    .iter()
    .filter(|e| e["deckRole"].is_null())
    .map(|e| e["id"].as_str().unwrap().to_string())
    .collect();
  assert!(user_ids_before.len() >= 2);

  // 1. Unknown field inside a tagged operation must be rejected (`deny_unknown_fields`).
  let unknown_field_resp = mcp_tool_call(
    &app,
    &token,
    "presentation_patch",
    json!({
      "workspace_id": workspace_id,
      "external_id": external_id,
      "idempotency_key": format!("unk-{}", Uuid::new_v4().simple()),
      "operations": [{
        "op": "update_slide",
        "frame_id": frame1_id,
        "title": "Should Fail",
        "bogus_ignored_field": true
      }]
    }),
  )
  .await;
  assert_tool_error_code(&unknown_field_resp, "INVALID_ARGUMENT");

  // 2. Stale expected_revision must fail with CONFLICT without mutating.
  let stale_resp = mcp_tool_call(
    &app,
    &token,
    "presentation_patch",
    json!({
      "workspace_id": workspace_id,
      "external_id": external_id,
      "idempotency_key": format!("stale-{}", Uuid::new_v4().simple()),
      "expected_revision": "0".repeat(64),
      "operations": [{
        "op": "update_slide",
        "frame_id": frame1_id,
        "title": "Stale Title"
      }]
    }),
  )
  .await;
  assert_tool_error_code(&stale_resp, "CONFLICT");

  // 3. Atomic multi-op patch: clear notes, add code block + mermaid block, group, switch template to Midnight.
  let patch_key = format!("multi-op-{}", Uuid::new_v4().simple());
  let patch_args = json!({
    "workspace_id": workspace_id,
    "external_id": external_id,
    "idempotency_key": patch_key,
    "expected_revision": rev1,
    "operations": [
      {
        "op": "update_slide",
        "frame_id": frame1_id,
        "notes": null,
        "title": "System Overview v2"
      },
      {
        "op": "add_element",
        "frame_id": frame2_id,
        "element": {
          "kind": "code",
          "id": "code_demo",
          "bound": { "x": 60, "y": 330, "w": 360, "h": 120 },
          "code": "fn main() { println!(\"ok\"); }",
          "language": "rust"
        }
      },
      {
        "op": "add_element",
        "frame_id": frame2_id,
        "element": {
          "kind": "mermaid",
          "id": "mmd_demo",
          "bound": { "x": 450, "y": 330, "w": 380, "h": 120 },
          "source": "graph LR; A-->B;",
          "title": "Flow"
        }
      },
      {
        "op": "group_elements",
        "frame_id": frame2_id,
        "element_ids": ["code_demo", "mmd_demo"],
        "title": "Technical Visuals"
      },
      {
        "op": "apply_template",
        "template_id": midnight_slug
      }
    ]
  });

  let patch_resp = mcp_tool_call(&app, &token, "presentation_patch", patch_args.clone()).await;
  let patched = structured_ok(&patch_resp, "presentation_patch");
  assert_eq!(patched["slideCount"], 2);
  assert_ne!(patched["revision"], json!(rev1));

  // Replay with same idempotency key returns identical receipt cleanly.
  let patch_replay = structured_ok(
    &mcp_tool_call(&app, &token, "presentation_patch", patch_args).await,
    "presentation_patch (replay)",
  );
  assert_eq!(patch_replay["revision"], patched["revision"]);

  // Verify user element IDs survived the template switch & notes were cleared cleanly.
  let after_slides = structured_ok(
    &mcp_tool_call(
      &app,
      &token,
      "presentation_slide_get",
      json!({ "workspace_id": workspace_id, "external_id": external_id, "slide_numbers": [1, 2] }),
    )
    .await,
    "presentation_slide_get (after)",
  );
  assert!(after_slides["slides"][0]["notes"].is_null());
  let after_ids: Vec<String> = after_slides["slides"][1]["elements"]
    .as_array()
    .unwrap()
    .iter()
    .map(|e| e["id"].as_str().unwrap().to_string())
    .collect();
  for id in &user_ids_before {
    assert!(after_ids.contains(id), "template switch lost user element {id}");
  }

  // 4. Add an out-of-frame text element to trigger layout diagnostics in presentation_preview.
  let _ = structured_ok(
    &mcp_tool_call(
      &app,
      &token,
      "presentation_patch",
      json!({
        "workspace_id": workspace_id,
        "external_id": external_id,
        "idempotency_key": format!("oof-{}", Uuid::new_v4().simple()),
        "operations": [{
          "op": "add_element",
          "frame_id": frame1_id,
          "element": {
            "kind": "surface_text",
            "bound": { "x": 860, "y": 40, "w": 240, "h": 48 },
            "text": "Clipped overflow text"
          }
        }]
      }),
    )
    .await,
    "presentation_patch (out-of-frame)",
  );

  let preview_envelope = mcp_tool_call(
    &app,
    &token,
    "presentation_preview",
    json!({
      "workspace_id": workspace_id,
      "external_id": external_id,
      "slide_numbers": [1, 2],
      "max_width": 640
    }),
  )
  .await;
  let preview_data = structured_ok(&preview_envelope, "presentation_preview");
  let rendered_slides = preview_data["renderedSlides"].as_array().unwrap();
  assert_eq!(rendered_slides.len(), 2);
  assert_eq!(rendered_slides[0]["width"], 640);
  assert_eq!(rendered_slides[0]["mimeType"], "image/webp");
  assert!(
    rendered_slides[0]["diagnostics"]
      .as_array()
      .unwrap()
      .iter()
      .any(|d| d["kind"] == "out_of_frame"),
    "expected out_of_frame diagnostic on slide 1: {rendered_slides:?}"
  );

  // Verify MCP ImageContent blocks (`type == "image"`, `mimeType == "image/webp"`, valid RIFF/WEBP).
  let content_blocks = preview_envelope["result"]["content"].as_array().expect("content array");
  let image_blocks: Vec<&Value> = content_blocks
    .iter()
    .filter(|b| b["type"].as_str() == Some("image"))
    .collect();
  assert_eq!(
    image_blocks.len(),
    2,
    "expected 2 MCP ImageContent blocks: {content_blocks:?}"
  );
  for img in image_blocks {
    assert_eq!(img["mimeType"], "image/webp");
    let raw = BASE64
      .decode(img["data"].as_str().expect("base64 image data"))
      .expect("decode webp base64");
    assert_eq!(&raw[0..4], b"RIFF");
    assert_eq!(&raw[8..12], b"WEBP");
  }

  cleanup_templates(&pool, &[clean_id, midnight_id]).await;
  helpers::cleanup_users(&pool, &[owner]).await;
}

// ─── MCP-FC-08: Blob -> import_pptx -> patch -> export_pptx -> Bearer download & revocation ───

#[tokio::test]
async fn inv_mcp_presentations_pptx_import_patch_export_and_bearer_download_roundtrip() {
  let (app, pool, auth_store, state) = setup_presentations_mcp_app().await;

  let owner = helpers::create_user(&pool, &format!("pres-io-{}", Uuid::new_v4().simple()), false).await;
  let owner_session = helpers::create_session(&auth_store, owner).await;
  let workspace_id = helpers::create_workspace(&pool, owner).await;
  helpers::create_workspace_root_doc(&pool, workspace_id, owner).await;

  let (key_id, token) = create_mcp_key(&state, owner, &["read:workspaces", "read:docs", "write:docs"]).await;

  // Build a valid seed .pptx via MCP create + export, then upload it as a workspace attachment blob.
  let seed_created = structured_ok(
    &mcp_tool_call(
      &app,
      &token,
      "presentation_create",
      json!({
        "workspace_id": workspace_id,
        "title": "Seed PowerPoint",
        "idempotency_key": format!("seed-pptx-{}", Uuid::new_v4().simple()),
        "custom_canvas": true,
        "slides": [
          { "layout": "title", "title": "Imported From PPTX", "subtitle": "Roundtrip Fidelity" }
        ]
      }),
    )
    .await,
    "seed presentation_create",
  );
  let seed_exported = structured_ok(
    &mcp_tool_call(
      &app,
      &token,
      "presentation_export_pptx",
      json!({
        "workspace_id": workspace_id,
        "external_id": seed_created["externalId"],
        "inline_base64": true
      }),
    )
    .await,
    "seed presentation_export_pptx",
  );
  let seed_pptx_bytes = BASE64
    .decode(seed_exported["dataBase64"].as_str().expect("inline seed pptx"))
    .expect("decode seed pptx");
  assert_eq!(&seed_pptx_bytes[0..4], b"PK\x03\x04");

  let blob_key = format!("uploads/roundtrip-{}.pptx", Uuid::new_v4().simple());
  let blob_sha = hex::encode(Sha256::digest(&seed_pptx_bytes));
  state
    .blob_service()
    .upload_single_part_blob(
      workspace_id,
      &blob_key,
      Bytes::from(seed_pptx_bytes),
      myoxus_application::pptx::PPTX_MIME_TYPE,
      Some(myoxus_application::pptx::PPTX_MIME_TYPE.to_string()),
      Some(&blob_sha),
    )
    .await
    .expect("upload seed pptx blob");

  // 1. Import via presentation_import_pptx.
  let imported = structured_ok(
    &mcp_tool_call(
      &app,
      &token,
      "presentation_import_pptx",
      json!({
        "workspace_id": workspace_id,
        "blob_key": blob_key,
        "idempotency_key": format!("imp-{}", Uuid::new_v4().simple()),
        "filename": "quarterly.pptx",
        "title": "Quarterly Roundtrip"
      }),
    )
    .await,
    "presentation_import_pptx",
  );
  let imported_ext_id = imported["externalId"].as_str().unwrap().to_string();
  assert_eq!(imported["slideCount"], 1);

  // 2. Patch imported deck with a second slide.
  let patched = structured_ok(
    &mcp_tool_call(
      &app,
      &token,
      "presentation_patch",
      json!({
        "workspace_id": workspace_id,
        "external_id": imported_ext_id,
        "idempotency_key": format!("imp-patch-{}", Uuid::new_v4().simple()),
        "operations": [{
          "op": "add_slide",
          "title": "Appended Follow-up",
          "elements": [{
            "kind": "surface_text",
            "bound": { "x": 60, "y": 80, "w": 600, "h": 60 },
            "text": "Added via MCP presentation_patch"
          }]
        }]
      }),
    )
    .await,
    "presentation_patch on imported deck",
  );
  assert_eq!(patched["slideCount"], 2);

  // 3. Export via presentation_export_pptx with inline_base64=true.
  let exported = structured_ok(
    &mcp_tool_call(
      &app,
      &token,
      "presentation_export_pptx",
      json!({
        "workspace_id": workspace_id,
        "external_id": imported_ext_id,
        "inline_base64": true
      }),
    )
    .await,
    "presentation_export_pptx",
  );
  let download_path = exported["downloadPath"].as_str().expect("downloadPath");
  assert_eq!(
    download_path,
    format!("/api/workspaces/{workspace_id}/docs/{imported_ext_id}/export/pptx")
  );
  let inline_bytes = BASE64
    .decode(exported["dataBase64"].as_str().expect("inline dataBase64"))
    .expect("decode exported pptx");
  assert_eq!(inline_bytes.len(), exported["sizeBytes"].as_u64().unwrap() as usize);
  assert_eq!(
    hex::encode(Sha256::digest(&inline_bytes)),
    exported["sha256"].as_str().unwrap()
  );

  // 4. Download directly via POST downloadPath authenticated with MCP Bearer token (`read:docs`).
  let bearer_resp = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri(download_path)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from("{}"))
        .expect("bearer download request"),
    )
    .await
    .expect("bearer download response");
  assert_eq!(bearer_resp.status(), StatusCode::OK);
  assert_eq!(
    bearer_resp
      .headers()
      .get(header::CONTENT_TYPE)
      .and_then(|v| v.to_str().ok()),
    Some(myoxus_application::pptx::PPTX_MIME_TYPE)
  );
  let downloaded = body_bytes(bearer_resp).await;
  assert_eq!(&downloaded[0..4], b"PK\x03\x04");

  // 5. Explicit invalid Bearer MUST reject (401) even when a valid session cookie is present.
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

  // 6. Revoke API key and confirm subsequent Bearer download is denied (401).
  state.api_key_service().delete(key_id).await.expect("revoke api key");

  let revoked_resp = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri(download_path)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from("{}"))
        .expect("revoked bearer request"),
    )
    .await
    .expect("revoked bearer response");
  assert_eq!(revoked_resp.status(), StatusCode::UNAUTHORIZED);

  helpers::cleanup_users(&pool, &[owner]).await;
}
