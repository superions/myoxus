// SPDX-License-Identifier: AGPL-3.0-or-later
//! MXP-10: End-to-end client-agnostic MCP OAuth-to-document integration tests.
//!
//! Covers HTTPS CIMD (Antigravity / ChatGPT Web shape) and RFC 8252 loopback
//! CIMD (Codex shape), production MCP document search/read/patch/readback,
//! readonly default denial, omitted-scope consent `write:docs` opt-in,
//! explicit-scope non-widening, live ACL revocation, protocol security
//! rejections (code reuse, PKCE, CSRF, redirect mismatch, account switch,
//! wrong resource, suspension, terminal deletion), atomic in-place refresh
//! rotation preserving `ApiKey.id` without duplicate `mcp_api_key_created`
//! outbox emails, consumed-refresh reuse family revocation, live OAuth/MCP
//! feature toggles with manual-key preservation, and synthetic secret-sentinel
//! log redaction.

use std::collections::HashMap;
use std::io::{self, Write};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{Duration, Utc};
use http_body_util::BodyExt;
use myoxus_application::audit::AuditRecorder;
use myoxus_application::mcp_oauth::{CimdClientResolver, McpOAuthError, VerifiedCimdClient};
use myoxus_domain::git_sync::{
  AuthMethod, ConflictResolution, ConflictType, GitSyncBinding, GitSyncConflict, GitSyncProfile, GitSyncSourceFormat,
  SyncDirection, TriggerMode,
};
use myoxus_infrastructure::audit::PgAuditLogStore;
use myoxus_infrastructure::auth::SqlxAuthStore;
use myoxus_infrastructure::document_metadata::PgDocumentMetadataRepository;
use myoxus_infrastructure::document_metadata_policy::PgDocumentMetadataPolicyRepository;
use myoxus_infrastructure::document_version::PgDocumentVersionRepository;
use myoxus_infrastructure::git_sync::SqlxGitSyncStore;
use myoxus_infrastructure::search::SqlxSearchRepository;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tower::ServiceExt;
use tracing_subscriber::layer::SubscriberExt;
use uuid::Uuid;

use crate::helpers;

const TEST_ORIGIN: &str = "https://oauth-test.myoxus.example";
const TEST_HOST: &str = "oauth-test.myoxus.example";
const TEST_RESOURCE: &str = "https://oauth-test.myoxus.example/mcp";

const HTTPS_CIMD_ID: &str = "https://antigravity.google/oauth/client-metadata.json";
const HTTPS_REDIRECT_URI: &str = "https://antigravity.google/oauth-callback";

const LOOPBACK_CIMD_ID: &str = "https://codex.openai.example/oauth/client-metadata.json";
const LOOPBACK_REGISTERED_URI: &str = "http://127.0.0.1/callback";
const LOOPBACK_EPHEMERAL_URI: &str = "http://127.0.0.1:49152/callback";

struct FixtureCimdResolver {
  clients: HashMap<String, VerifiedCimdClient>,
}

impl FixtureCimdResolver {
  fn standard() -> Self {
    let mut clients = HashMap::new();
    clients.insert(
      HTTPS_CIMD_ID.to_string(),
      VerifiedCimdClient {
        client_id: HTTPS_CIMD_ID.to_string(),
        client_name: "Google Antigravity".to_string(),
        client_origin: "https://antigravity.google".to_string(),
        redirect_uris: vec![HTTPS_REDIRECT_URI.to_string()],
        grant_types: vec!["authorization_code".to_string(), "refresh_token".to_string()],
        token_endpoint_auth_method: "none".to_string(),
      },
    );
    clients.insert(
      LOOPBACK_CIMD_ID.to_string(),
      VerifiedCimdClient {
        client_id: LOOPBACK_CIMD_ID.to_string(),
        client_name: "Codex Desktop".to_string(),
        client_origin: "https://codex.openai.example".to_string(),
        redirect_uris: vec![LOOPBACK_REGISTERED_URI.to_string()],
        grant_types: vec!["authorization_code".to_string(), "refresh_token".to_string()],
        token_endpoint_auth_method: "none".to_string(),
      },
    );
    Self { clients }
  }
}

#[async_trait]
impl CimdClientResolver for FixtureCimdResolver {
  async fn resolve_client(&self, client_id: &str) -> Result<VerifiedCimdClient, McpOAuthError> {
    self
      .clients
      .get(client_id)
      .cloned()
      .ok_or_else(|| McpOAuthError::InvalidClient("unknown fixture CIMD client".into()))
  }
}

async fn setup_oauth_mcp_app() -> (Router, PgPool, Arc<SqlxAuthStore>, myoxus_api::state::ApiState) {
  let (_, pool, auth_store, state) = helpers::setup_app_with_config_override_and_state(|cfg| {
    cfg.server.origin = TEST_ORIGIN.to_string();
    cfg.mcp.enabled = true;
    cfg.mcp.oauth.enabled = true;
  })
  .await;

  let state = state
    .with_mcp_oauth_cimd_resolver(Arc::new(FixtureCimdResolver::standard()))
    .with_audit_recorder(AuditRecorder::new(Arc::new(PgAuditLogStore::new(pool.clone()))))
    .with_api_key_service(myoxus_application::api_key::ApiKeyService::new(Arc::new(
      myoxus_infrastructure::api_key::SqlxApiKeyStore::new(pool.clone()),
    )))
    .with_document_metadata_service(myoxus_application::document_metadata::DocumentMetadataService::new(
      Arc::new(PgDocumentMetadataRepository::new(pool.clone())),
    ))
    .with_document_metadata_policy_repo(Arc::new(PgDocumentMetadataPolicyRepository::new(pool.clone())))
    .with_document_version_repo(Arc::new(PgDocumentVersionRepository::new(pool.clone())))
    .with_search_repository(Arc::new(SqlxSearchRepository::new(pool.clone())));

  let app = myoxus_api::build_router_for_mcp_integration_tests(state.clone());
  (app, pool, auth_store, state)
}

fn pkce_s256(verifier: &str) -> String {
  let digest = Sha256::digest(verifier.as_bytes());
  URL_SAFE_NO_PAD.encode(digest)
}

fn extract_cookie(resp: &axum::response::Response, name: &str) -> Option<String> {
  for value in resp.headers().get_all(header::SET_COOKIE) {
    let raw = value.to_str().ok()?;
    let pair = raw.split(';').next()?;
    let (k, v) = pair.split_once('=')?;
    if k.trim() == name {
      return Some(v.to_string());
    }
  }
  None
}

async fn body_text(resp: axum::response::Response) -> String {
  let bytes = resp.into_body().collect().await.expect("collect body").to_bytes();
  String::from_utf8(bytes.to_vec()).expect("utf8 body")
}

async fn body_json(resp: axum::response::Response) -> Value {
  let text = body_text(resp).await;
  serde_json::from_str(&text).unwrap_or_else(|e| panic!("invalid JSON ({e}): {text}"))
}

struct FlowTokens {
  access_token: String,
  refresh_token: String,
  code: String,
  csrf_token: String,
}

async fn complete_oauth_flow(
  app: &Router,
  session_id: Uuid,
  client_id: &str,
  redirect_uri: &str,
  scope: Option<&str>,
  allow_write_docs: bool,
  verifier: &str,
) -> FlowTokens {
  let challenge = pkce_s256(verifier);
  let state_param = format!("st-{}", Uuid::new_v4().simple());
  let mut uri = format!(
    "/api/auth/mcp/oauth/authorize?response_type=code&client_id={}&redirect_uri={}&code_challenge={}&code_challenge_method=S256&resource={}&state={}",
    urlencoding::encode(client_id),
    urlencoding::encode(redirect_uri),
    urlencoding::encode(&challenge),
    urlencoding::encode(TEST_RESOURCE),
    urlencoding::encode(&state_param),
  );
  if let Some(s) = scope {
    uri.push_str(&format!("&scope={}", urlencoding::encode(s)));
  }

  let auth_resp = app
    .clone()
    .oneshot(
      Request::builder()
        .method("GET")
        .uri(&uri)
        .header(header::ACCEPT, "application/json")
        .header(header::COOKIE, format!("affine_session={session_id}"))
        .body(Body::empty())
        .expect("authorize request"),
    )
    .await
    .expect("authorize response");
  assert_eq!(auth_resp.status(), StatusCode::OK, "GET /authorize must succeed");
  let csrf_cookie = extract_cookie(&auth_resp, "myoxus_mcp_oauth_csrf").expect("csrf cookie");
  let auth_json = body_json(auth_resp).await;
  assert_eq!(auth_json["state"], "consent");
  let request_id = auth_json["request_id"].as_str().expect("request_id").to_string();
  let csrf_token = auth_json["csrf_token"].as_str().expect("csrf_token").to_string();
  assert_eq!(csrf_cookie, csrf_token);

  let mut consent_form = format!(
    "request_id={}&csrf_token={}&decision=allow",
    urlencoding::encode(&request_id),
    urlencoding::encode(&csrf_token),
  );
  if allow_write_docs {
    consent_form.push_str("&allow_write_docs=1");
  }

  let consent_resp = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/api/auth/mcp/oauth/consent")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header(
          header::COOKIE,
          format!("affine_session={session_id}; myoxus_mcp_oauth_csrf={csrf_cookie}"),
        )
        .body(Body::from(consent_form))
        .expect("consent request"),
    )
    .await
    .expect("consent response");
  assert!(
    consent_resp.status().is_redirection(),
    "POST /consent must redirect, got {}",
    consent_resp.status()
  );
  let location = consent_resp
    .headers()
    .get(header::LOCATION)
    .expect("Location header")
    .to_str()
    .expect("Location UTF-8")
    .to_string();
  let parsed = reqwest::Url::parse(&location).expect("valid callback URL");
  let pairs: HashMap<String, String> = parsed.query_pairs().into_owned().collect();
  assert_eq!(pairs.get("state").map(String::as_str), Some(state_param.as_str()));
  assert_eq!(pairs.get("iss").map(String::as_str), Some(TEST_ORIGIN));
  let code = pairs.get("code").expect("authorization code").clone();

  let token_body = format!(
    "grant_type=authorization_code&code={}&client_id={}&redirect_uri={}&code_verifier={}&resource={}",
    urlencoding::encode(&code),
    urlencoding::encode(client_id),
    urlencoding::encode(redirect_uri),
    urlencoding::encode(verifier),
    urlencoding::encode(TEST_RESOURCE),
  );
  let token_resp = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/api/auth/mcp/oauth/token")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(token_body))
        .expect("token request"),
    )
    .await
    .expect("token response");
  assert_eq!(token_resp.status(), StatusCode::OK, "POST /token must succeed");
  assert_eq!(token_resp.headers().get(header::CACHE_CONTROL).unwrap(), "no-store");
  let token_json = body_json(token_resp).await;
  let access_token = token_json["access_token"].as_str().expect("access_token").to_string();
  let refresh_token = token_json["refresh_token"].as_str().expect("refresh_token").to_string();
  assert!(access_token.starts_with("myoxus_oauth_"));

  FlowTokens {
    access_token,
    refresh_token,
    code,
    csrf_token,
  }
}

async fn mcp_call_raw(app: &Router, token: Option<&str>, method: &str, params: Value) -> axum::response::Response {
  let mut builder = Request::builder()
    .method("POST")
    .uri("/mcp")
    .header(header::HOST, TEST_HOST)
    .header(header::CONTENT_TYPE, "application/json")
    .header(header::ACCEPT, "application/json, text/event-stream")
    .header("mcp-protocol-version", "2025-11-25");
  if let Some(t) = token {
    builder = builder.header(header::AUTHORIZATION, format!("Bearer {t}"));
  }
  app
    .clone()
    .oneshot(
      builder
        .body(Body::from(
          json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }).to_string(),
        ))
        .expect("mcp request"),
    )
    .await
    .expect("mcp response")
}

async fn mcp_tool(app: &Router, token: &str, name: &str, arguments: Value) -> Value {
  let resp = mcp_call_raw(
    app,
    Some(token),
    "tools/call",
    json!({ "name": name, "arguments": arguments }),
  )
  .await;
  assert_eq!(resp.status(), StatusCode::OK, "MCP HTTP status for {name}");
  body_json(resp).await
}

async fn cleanup_oauth_requests(pool: &PgPool, user_ids: &[Uuid]) {
  sqlx::query("DELETE FROM mcp_oauth_authorization_requests WHERE user_id = ANY($1)")
    .bind(user_ids)
    .execute(pool)
    .await
    .expect("cleanup oauth authorization requests");
  let user_id_texts: Vec<String> = user_ids.iter().map(Uuid::to_string).collect();
  sqlx::query("DELETE FROM outbox_events WHERE event_type = 'mcp_api_key_created' AND payload->>'userId' = ANY($1)")
    .bind(&user_id_texts)
    .execute(pool)
    .await
    .expect("cleanup mcp_api_key_created outbox events");
}

#[tokio::test]
async fn mcp_oauth_https_and_loopback_cimd_document_boundary_and_live_acl() {
  let (app, pool, auth_store, state) = setup_oauth_mcp_app().await;
  let owner = helpers::create_user(&pool, &format!("oauth-owner-{}", Uuid::new_v4().simple()), false).await;
  let editor = helpers::create_user(&pool, &format!("oauth-editor-{}", Uuid::new_v4().simple()), false).await;
  let workspace_id = helpers::create_workspace(&pool, owner).await;
  helpers::create_workspace_root_doc(&pool, workspace_id, owner).await;

  helpers::add_workspace_member(&pool, workspace_id, editor).await;

  let owner_session = helpers::create_session(&auth_store, owner).await;
  let editor_session = helpers::create_session(&auth_store, editor).await;

  // 1. HTTPS CIMD (Antigravity / ChatGPT Web shape) — omitted scope -> readonly baseline
  let ro_tokens = complete_oauth_flow(
    &app,
    owner_session,
    HTTPS_CIMD_ID,
    HTTPS_REDIRECT_URI,
    None,
    false,
    "https-readonly-pkce-verifier-0000000000000000000000000001",
  )
  .await;

  let ws_list = mcp_tool(&app, &ro_tokens.access_token, "list_workspaces", json!({})).await;
  assert!(
    ws_list["result"]["structuredContent"]["workspaces"]
      .to_string()
      .contains(&workspace_id.to_string()),
    "readonly OAuth grant must list accessible workspaces: {ws_list}"
  );

  let ro_write_denied = mcp_tool(
    &app,
    &ro_tokens.access_token,
    "create_page",
    json!({
      "workspace_id": workspace_id,
      "title": "Blocked Readonly Page",
      "idempotency_key": "ro-denied-1",
    }),
  )
  .await;
  assert_eq!(ro_write_denied["result"]["isError"], true);
  assert!(
    ro_write_denied.to_string().contains("SCOPE_DENIED"),
    "readonly default grant must deny write with SCOPE_DENIED: {ro_write_denied}"
  );

  // 2. Explicit-scope non-widening: client requests explicit readonly scope,
  // attacker still posts allow_write_docs=1 -> MUST NOT widen to write:docs!
  let explicit_ro = complete_oauth_flow(
    &app,
    owner_session,
    HTTPS_CIMD_ID,
    HTTPS_REDIRECT_URI,
    Some("read:workspaces read:docs offline_access"),
    true,
    "https-explicit-nonwiden-verifier-000000000000000000000002",
  )
  .await;
  let explicit_write_denied = mcp_tool(
    &app,
    &explicit_ro.access_token,
    "create_page",
    json!({
      "workspace_id": workspace_id,
      "title": "Non-Widening Check",
      "idempotency_key": "explicit-nonwiden-1",
    }),
  )
  .await;
  assert_eq!(explicit_write_denied["result"]["isError"], true);
  assert!(explicit_write_denied.to_string().contains("SCOPE_DENIED"));

  // 3. Loopback CIMD (Codex shape with ephemeral port) — omitted scope + opt-in write:docs
  let rw_tokens = complete_oauth_flow(
    &app,
    owner_session,
    LOOPBACK_CIMD_ID,
    LOOPBACK_EPHEMERAL_URI,
    None,
    true,
    "loopback-readwrite-pkce-verifier-000000000000000000000003",
  )
  .await;

  let created = mcp_tool(
    &app,
    &rw_tokens.access_token,
    "create_page",
    json!({
      "workspace_id": workspace_id,
      "title": "OAuth Integration Spec",
      "content_markdown": "Initial paragraph for OAuth readback.",
      "idempotency_key": "oauth-create-1",
    }),
  )
  .await;
  assert_ne!(
    created["result"]["isError"], true,
    "write-opted-in OAuth grant must create page: {created}"
  );
  let external_id = created["result"]["structuredContent"]["externalId"]
    .as_str()
    .expect("created externalId")
    .to_string();

  // Search + read_doc + doc_patch + persisted readback
  let searched = mcp_tool(
    &app,
    &ro_tokens.access_token,
    "search_docs",
    json!({ "workspace_id": workspace_id, "query": "OAuth Integration" }),
  )
  .await;
  assert_ne!(
    searched["result"]["isError"], true,
    "search_docs must succeed: {searched}"
  );

  let read_before = mcp_tool(
    &app,
    &ro_tokens.access_token,
    "read_doc",
    json!({ "workspace_id": workspace_id, "external_id": external_id, "representation": "structured" }),
  )
  .await;
  assert!(
    read_before
      .to_string()
      .contains("Initial paragraph for OAuth readback."),
    "read_doc must return persisted content: {read_before}"
  );

  let patched = mcp_tool(
    &app,
    &rw_tokens.access_token,
    "doc_patch",
    json!({
      "workspace_id": workspace_id,
      "external_id": external_id,
      "operation": "append_blocks",
      "idempotency_key": "oauth-patch-1",
      "fragment": {
        "schemaVersion": "myoxus.document-fragment.v1",
        "blocks": [{ "kind": "paragraph", "spans": [{ "text": "Patched via OAuth bearer." }] }]
      }
    }),
  )
  .await;
  assert_ne!(patched["result"]["isError"], true, "doc_patch must succeed: {patched}");

  let read_after = mcp_tool(
    &app,
    &ro_tokens.access_token,
    "read_doc",
    json!({ "workspace_id": workspace_id, "external_id": external_id, "representation": "structured" }),
  )
  .await;
  assert!(
    read_after.to_string().contains("Patched via OAuth bearer."),
    "persisted readback must reflect doc_patch: {read_after}"
  );

  // 4. OAuth bearer token MUST be rejected on legacy workspace MCP bridge and manual ApiKeyService::authenticate
  assert!(
    state
      .api_key_service()
      .authenticate(&rw_tokens.access_token)
      .await
      .is_err()
  );
  let legacy_bridge = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri(format!("/api/workspaces/{workspace_id}/mcp/"))
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {}", rw_tokens.access_token))
        .header(header::COOKIE, format!("affine_session={owner_session}"))
        .body(Body::from(r#"{"jsonrpc":"2.0","method":"initialize","id":1}"#))
        .expect("legacy bridge req"),
    )
    .await
    .expect("legacy bridge resp");
  assert_eq!(legacy_bridge.status(), StatusCode::UNAUTHORIZED);

  // 5. Live ACL removal before replay: editor gets OAuth token, reads doc, loses membership -> denied immediately!
  let editor_tokens = complete_oauth_flow(
    &app,
    editor_session,
    HTTPS_CIMD_ID,
    HTTPS_REDIRECT_URI,
    None,
    false,
    "editor-acl-check-pkce-verifier-00000000000000000000000004",
  )
  .await;
  let editor_ok = mcp_tool(
    &app,
    &editor_tokens.access_token,
    "read_doc",
    json!({ "workspace_id": workspace_id, "external_id": external_id, "representation": "structured" }),
  )
  .await;
  assert_ne!(editor_ok["result"]["isError"], true);

  sqlx::query("DELETE FROM workspace_memberships WHERE workspace_id = $1 AND user_id = $2")
    .bind(workspace_id)
    .bind(editor)
    .execute(&pool)
    .await
    .expect("remove editor ACL");

  let editor_denied = mcp_tool(
    &app,
    &editor_tokens.access_token,
    "read_doc",
    json!({ "workspace_id": workspace_id, "external_id": external_id, "representation": "structured" }),
  )
  .await;
  assert_eq!(
    editor_denied["result"]["isError"], true,
    "live ACL removal must immediately block replay: {editor_denied}"
  );

  cleanup_oauth_requests(&pool, &[owner, editor]).await;
  helpers::cleanup_users(&pool, &[owner, editor]).await;
}

#[tokio::test]
async fn mcp_oauth_refresh_rotation_reuse_revocation_and_single_outbox_email() {
  let (app, pool, auth_store, _) = setup_oauth_mcp_app().await;
  let user_id = helpers::create_user(&pool, &format!("oauth-rot-{}", Uuid::new_v4().simple()), false).await;
  let session_id = helpers::create_session(&auth_store, user_id).await;

  let initial = complete_oauth_flow(
    &app,
    session_id,
    HTTPS_CIMD_ID,
    HTTPS_REDIRECT_URI,
    None,
    false,
    "rotation-flow-pkce-verifier-00000000000000000000000000005",
  )
  .await;

  let (grant_id, api_key_id): (Uuid, Uuid) =
    sqlx::query_as("SELECT id, api_key_id FROM mcp_oauth_grants WHERE user_id = $1")
      .bind(user_id)
      .fetch_one(&pool)
      .await
      .expect("persisted grant");

  let outbox_before: i64 = sqlx::query_scalar(
    "SELECT COUNT(*) FROM outbox_events WHERE event_type = 'mcp_api_key_created' AND aggregate_id = $1",
  )
  .bind(api_key_id.to_string())
  .fetch_one(&pool)
  .await
  .expect("outbox count before");
  assert_eq!(
    outbox_before, 1,
    "initial grant must emit exactly one security email outbox row"
  );

  // Refresh rotation in place
  let refresh_body = format!(
    "grant_type=refresh_token&refresh_token={}&client_id={}&resource={}",
    urlencoding::encode(&initial.refresh_token),
    urlencoding::encode(HTTPS_CIMD_ID),
    urlencoding::encode(TEST_RESOURCE),
  );
  let refresh_resp = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/api/auth/mcp/oauth/token")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(refresh_body))
        .expect("refresh req"),
    )
    .await
    .expect("refresh resp");
  assert_eq!(refresh_resp.status(), StatusCode::OK);
  let rotated = body_json(refresh_resp).await;
  let rotated_access = rotated["access_token"].as_str().expect("rotated access").to_string();
  let rotated_refresh = rotated["refresh_token"].as_str().expect("rotated refresh").to_string();
  assert_ne!(rotated_access, initial.access_token);
  assert_ne!(rotated_refresh, initial.refresh_token);

  // Verify ApiKey.id preserved and ZERO duplicate outbox emails created
  let api_key_id_after: Uuid = sqlx::query_scalar("SELECT api_key_id FROM mcp_oauth_grants WHERE id = $1")
    .bind(grant_id)
    .fetch_one(&pool)
    .await
    .expect("api_key_id after rotation");
  assert_eq!(api_key_id_after, api_key_id, "refresh must preserve ApiKey.id in place");

  let outbox_after: i64 = sqlx::query_scalar(
    "SELECT COUNT(*) FROM outbox_events WHERE event_type = 'mcp_api_key_created' AND aggregate_id = $1",
  )
  .bind(api_key_id.to_string())
  .fetch_one(&pool)
  .await
  .expect("outbox count after");
  assert_eq!(
    outbox_after, 1,
    "refresh rotation must NOT emit duplicate security emails"
  );

  // Old access token rejected; rotated access token succeeds
  assert_eq!(
    mcp_call_raw(&app, Some(&initial.access_token), "ping", json!({}))
      .await
      .status(),
    StatusCode::UNAUTHORIZED
  );
  assert_eq!(
    mcp_call_raw(&app, Some(&rotated_access), "ping", json!({}))
      .await
      .status(),
    StatusCode::OK
  );

  // Unknown random token revocation MUST NOT revoke the active grant
  let unknown_revoke = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/api/auth/mcp/oauth/revoke")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from("token=myoxus_oauth_random_unknown_token_value_123456"))
        .expect("unknown revoke"),
    )
    .await
    .expect("unknown revoke resp");
  assert_eq!(unknown_revoke.status(), StatusCode::OK);
  assert_eq!(
    mcp_call_raw(&app, Some(&rotated_access), "ping", json!({}))
      .await
      .status(),
    StatusCode::OK
  );

  // Replaying consumed initial refresh token revokes the ENTIRE grant family
  let replay_body = format!(
    "grant_type=refresh_token&refresh_token={}&client_id={}&resource={}",
    urlencoding::encode(&initial.refresh_token),
    urlencoding::encode(HTTPS_CIMD_ID),
    urlencoding::encode(TEST_RESOURCE),
  );
  let replay_resp = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/api/auth/mcp/oauth/token")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(replay_body))
        .expect("replay req"),
    )
    .await
    .expect("replay resp");
  assert_eq!(replay_resp.status(), StatusCode::BAD_REQUEST);

  // Both rotated access token and rotated refresh token are now dead
  assert_eq!(
    mcp_call_raw(&app, Some(&rotated_access), "ping", json!({}))
      .await
      .status(),
    StatusCode::UNAUTHORIZED
  );
  let post_family_revoke_refresh = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/api/auth/mcp/oauth/token")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(format!(
          "grant_type=refresh_token&refresh_token={}&client_id={}&resource={}",
          urlencoding::encode(&rotated_refresh),
          urlencoding::encode(HTTPS_CIMD_ID),
          urlencoding::encode(TEST_RESOURCE),
        )))
        .expect("post revoke refresh"),
    )
    .await
    .expect("post revoke refresh resp");
  assert_eq!(post_family_revoke_refresh.status(), StatusCode::BAD_REQUEST);

  // Connections endpoint lists grant even after access token expired (active refresh family)
  // and CSRF-protected POST disconnects it!
  let second = complete_oauth_flow(
    &app,
    session_id,
    HTTPS_CIMD_ID,
    HTTPS_REDIRECT_URI,
    None,
    false,
    "connections-expired-access-verifier-000000000000000000006",
  )
  .await;
  let second_grant_id: Uuid = sqlx::query_scalar("SELECT id FROM mcp_oauth_grants WHERE user_id = $1")
    .bind(user_id)
    .fetch_one(&pool)
    .await
    .expect("second grant");
  sqlx::query("UPDATE api_keys SET expires_at = $1 WHERE user_id = $2")
    .bind(Utc::now() - Duration::minutes(5))
    .bind(user_id)
    .execute(&pool)
    .await
    .expect("expire access token");

  let conn_get = app
    .clone()
    .oneshot(
      Request::builder()
        .method("GET")
        .uri("/api/auth/mcp/oauth/connections")
        .header(header::ACCEPT, "application/json")
        .header(header::COOKIE, format!("affine_session={session_id}"))
        .body(Body::empty())
        .expect("connections get"),
    )
    .await
    .expect("connections get resp");
  assert_eq!(conn_get.status(), StatusCode::OK);
  let conn_csrf = extract_cookie(&conn_get, "myoxus_mcp_oauth_conn_csrf").expect("conn csrf cookie");
  let conn_json = body_json(conn_get).await;
  assert_eq!(conn_json["grants"].as_array().expect("grants").len(), 1);
  assert_eq!(conn_json["grants"][0]["id"], second_grant_id.to_string());

  // Bad CSRF rejected with 403
  let bad_conn_post = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/api/auth/mcp/oauth/connections")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header(
          header::COOKIE,
          format!("affine_session={session_id}; myoxus_mcp_oauth_conn_csrf={conn_csrf}"),
        )
        .body(Body::from(format!(
          "csrf_token=wrong_csrf_token_value&grant_id={second_grant_id}"
        )))
        .expect("bad csrf post"),
    )
    .await
    .expect("bad csrf resp");
  assert_eq!(bad_conn_post.status(), StatusCode::FORBIDDEN);

  // Valid CSRF revokes grant immediately
  let ok_conn_post = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/api/auth/mcp/oauth/connections")
        .header(header::ACCEPT, "application/json")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header(
          header::COOKIE,
          format!("affine_session={session_id}; myoxus_mcp_oauth_conn_csrf={conn_csrf}"),
        )
        .body(Body::from(format!(
          "csrf_token={}&grant_id={second_grant_id}",
          urlencoding::encode(&conn_csrf)
        )))
        .expect("ok conn post"),
    )
    .await
    .expect("ok conn resp");
  assert_eq!(ok_conn_post.status(), StatusCode::OK);
  assert_eq!(body_json(ok_conn_post).await["revoked"], true);

  // Also verify revoked refresh token fails at /token
  let revoked_rt = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/api/auth/mcp/oauth/token")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(format!(
          "grant_type=refresh_token&refresh_token={}&client_id={}&resource={}",
          urlencoding::encode(&second.refresh_token),
          urlencoding::encode(HTTPS_CIMD_ID),
          urlencoding::encode(TEST_RESOURCE),
        )))
        .expect("revoked rt"),
    )
    .await
    .expect("revoked rt resp");
  assert_eq!(revoked_rt.status(), StatusCode::BAD_REQUEST);

  cleanup_oauth_requests(&pool, &[user_id]).await;
  helpers::cleanup_users(&pool, &[user_id]).await;
}

#[tokio::test]
async fn mcp_oauth_security_rejections_suspension_deletion_and_live_toggles() {
  let (app, pool, auth_store, state) = setup_oauth_mcp_app().await;
  let user_a = helpers::create_user(&pool, &format!("oauth-seca-{}", Uuid::new_v4().simple()), false).await;
  let user_b = helpers::create_user(&pool, &format!("oauth-secb-{}", Uuid::new_v4().simple()), false).await;
  let session_a = helpers::create_session(&auth_store, user_a).await;
  let session_b = helpers::create_session(&auth_store, user_b).await;

  // 1. Invalid redirect_uri rejected locally (400, no Location header)
  let bad_redir = app
    .clone()
    .oneshot(
      Request::builder()
        .method("GET")
        .uri(format!(
          "/api/auth/mcp/oauth/authorize?response_type=code&client_id={}&redirect_uri={}&code_challenge={}&code_challenge_method=S256",
          urlencoding::encode(HTTPS_CIMD_ID),
          urlencoding::encode("https://evil.attacker.invalid/cb"),
          urlencoding::encode(&pkce_s256("redir-mismatch-pkce-verifier-000000000000000000000007")),
        ))
        .header(header::ACCEPT, "application/json")
        .body(Body::empty())
        .expect("bad redir"),
    )
    .await
    .expect("bad redir resp");
  assert_eq!(bad_redir.status(), StatusCode::BAD_REQUEST);
  assert!(bad_redir.headers().get(header::LOCATION).is_none());

  // 2. Account switch between GET /authorize (user A) and POST /consent (user B) -> 409 Conflict
  let auth_a = app
    .clone()
    .oneshot(
      Request::builder()
        .method("GET")
        .uri(format!(
          "/api/auth/mcp/oauth/authorize?response_type=code&client_id={}&redirect_uri={}&code_challenge={}&code_challenge_method=S256&resource={}",
          urlencoding::encode(HTTPS_CIMD_ID),
          urlencoding::encode(HTTPS_REDIRECT_URI),
          urlencoding::encode(&pkce_s256("switch-pkce-verifier-00000000000000000000000000000008")),
          urlencoding::encode(TEST_RESOURCE),
        ))
        .header(header::ACCEPT, "application/json")
        .header(header::COOKIE, format!("affine_session={session_a}"))
        .body(Body::empty())
        .expect("auth a"),
    )
    .await
    .expect("auth a resp");
  let csrf_a = extract_cookie(&auth_a, "myoxus_mcp_oauth_csrf").expect("csrf a");
  let req_id_a = body_json(auth_a).await["request_id"]
    .as_str()
    .expect("req_id_a")
    .to_string();

  // Bad CSRF -> 403
  let bad_csrf_consent = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/api/auth/mcp/oauth/consent")
        .header(header::ACCEPT, "application/json")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header(
          header::COOKIE,
          format!("affine_session={session_a}; myoxus_mcp_oauth_csrf={csrf_a}"),
        )
        .body(Body::from(format!(
          "request_id={req_id_a}&csrf_token=tampered&decision=allow"
        )))
        .expect("bad csrf consent"),
    )
    .await
    .expect("bad csrf consent resp");
  assert_eq!(bad_csrf_consent.status(), StatusCode::FORBIDDEN);

  // Account switch -> 409 Conflict
  let switched_consent = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/api/auth/mcp/oauth/consent")
        .header(header::ACCEPT, "application/json")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header(
          header::COOKIE,
          format!("affine_session={session_b}; myoxus_mcp_oauth_csrf={csrf_a}"),
        )
        .body(Body::from(format!(
          "request_id={req_id_a}&csrf_token={}&decision=allow",
          urlencoding::encode(&csrf_a)
        )))
        .expect("switched consent"),
    )
    .await
    .expect("switched consent resp");
  assert_eq!(switched_consent.status(), StatusCode::CONFLICT);

  // 3. PKCE mismatch + code reuse + wrong resource
  let verifier = "pkce-code-reuse-verifier-000000000000000000000000000009";
  let tokens_a = complete_oauth_flow(
    &app,
    session_a,
    HTTPS_CIMD_ID,
    HTTPS_REDIRECT_URI,
    None,
    false,
    verifier,
  )
  .await;
  // Replaying already-exchanged code fails
  let code_reuse = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/api/auth/mcp/oauth/token")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(format!(
          "grant_type=authorization_code&code={}&client_id={}&redirect_uri={}&code_verifier={}&resource={}",
          urlencoding::encode(&tokens_a.code),
          urlencoding::encode(HTTPS_CIMD_ID),
          urlencoding::encode(HTTPS_REDIRECT_URI),
          urlencoding::encode(verifier),
          urlencoding::encode(TEST_RESOURCE),
        )))
        .expect("code reuse"),
    )
    .await
    .expect("code reuse resp");
  assert_eq!(code_reuse.status(), StatusCode::BAD_REQUEST);

  // Wrong resource at /token rejected even with valid refresh token
  let wrong_res = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/api/auth/mcp/oauth/token")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(format!(
          "grant_type=refresh_token&refresh_token={}&client_id={}&resource={}",
          urlencoding::encode(&tokens_a.refresh_token),
          urlencoding::encode(HTTPS_CIMD_ID),
          urlencoding::encode("https://other-instance.example/mcp"),
        )))
        .expect("wrong res"),
    )
    .await
    .expect("wrong res resp");
  assert_eq!(wrong_res.status(), StatusCode::BAD_REQUEST);

  // 4. Live OAuth-only disable/re-enable, global mcp.enabled precedence, manual key preservation
  let (_, manual_key) = state
    .api_key_service()
    .generate(
      user_a,
      "manual-preserved".into(),
      vec!["read:workspaces".into(), "read:docs".into()],
      None,
    )
    .await
    .expect("manual key");

  // Disable OAuth only -> OAuth discovery 404, OAuth bearer 401 (no resource_metadata), manual key 200, /connections 200!
  *state.config_overrides.write().await = myoxus_api::config_reload::ConfigOverrides::new(HashMap::from([
    ("mcp.enabled".to_string(), json!(true)),
    ("mcp.oauth.enabled".to_string(), json!(false)),
  ]));
  let prm_off = app
    .clone()
    .oneshot(
      Request::builder()
        .uri("/.well-known/oauth-protected-resource/mcp")
        .body(Body::empty())
        .expect("prm off"),
    )
    .await
    .expect("prm off resp");
  assert_eq!(prm_off.status(), StatusCode::NOT_FOUND);

  let oauth_off_mcp = mcp_call_raw(&app, Some(&tokens_a.access_token), "ping", json!({})).await;
  assert_eq!(oauth_off_mcp.status(), StatusCode::UNAUTHORIZED);
  assert!(oauth_off_mcp.headers().get(header::WWW_AUTHENTICATE).is_none());

  let manual_still_ok = mcp_call_raw(&app, Some(&manual_key), "ping", json!({})).await;
  assert_eq!(manual_still_ok.status(), StatusCode::OK);

  let conn_still_available = app
    .clone()
    .oneshot(
      Request::builder()
        .uri("/api/auth/mcp/oauth/connections")
        .header(header::ACCEPT, "application/json")
        .header(header::COOKIE, format!("affine_session={session_a}"))
        .body(Body::empty())
        .expect("conn while off"),
    )
    .await
    .expect("conn while off resp");
  assert_eq!(conn_still_available.status(), StatusCode::OK);

  // Global mcp.enabled=false overrides mcp.oauth.enabled=true
  *state.config_overrides.write().await = myoxus_api::config_reload::ConfigOverrides::new(HashMap::from([
    ("mcp.enabled".to_string(), json!(false)),
    ("mcp.oauth.enabled".to_string(), json!(true)),
  ]));
  assert_eq!(
    mcp_call_raw(&app, Some(&manual_key), "ping", json!({})).await.status(),
    StatusCode::NOT_FOUND
  );
  let asm_mcp_off = app
    .clone()
    .oneshot(
      Request::builder()
        .uri("/.well-known/oauth-authorization-server")
        .body(Body::empty())
        .expect("asm off"),
    )
    .await
    .expect("asm off resp");
  assert_eq!(asm_mcp_off.status(), StatusCode::NOT_FOUND);

  // Re-enable both -> OAuth bearer works again immediately!
  *state.config_overrides.write().await = myoxus_api::config_reload::ConfigOverrides::new(HashMap::from([
    ("mcp.enabled".to_string(), json!(true)),
    ("mcp.oauth.enabled".to_string(), json!(true)),
  ]));
  assert_eq!(
    mcp_call_raw(&app, Some(&tokens_a.access_token), "ping", json!({}))
      .await
      .status(),
    StatusCode::OK
  );

  // 5. User suspension revokes user A's OAuth grants immediately
  use myoxus_application::auth::AuthStore;
  auth_store
    .commit_user_suspension(user_a, Utc::now())
    .await
    .expect("suspend user A");
  assert_eq!(
    mcp_call_raw(&app, Some(&tokens_a.access_token), "ping", json!({}))
      .await
      .status(),
    StatusCode::UNAUTHORIZED
  );

  // 6. Terminal user deletion revokes user B's OAuth grants immediately
  let tokens_b = complete_oauth_flow(
    &app,
    session_b,
    HTTPS_CIMD_ID,
    HTTPS_REDIRECT_URI,
    None,
    false,
    "user-b-deletion-pkce-verifier-00000000000000000000000010",
  )
  .await;
  assert_eq!(
    mcp_call_raw(&app, Some(&tokens_b.access_token), "ping", json!({}))
      .await
      .status(),
    StatusCode::OK
  );
  auth_store.commit_user_deletion(user_b).await.expect("delete user B");
  assert_eq!(
    mcp_call_raw(&app, Some(&tokens_b.access_token), "ping", json!({}))
      .await
      .status(),
    StatusCode::UNAUTHORIZED
  );

  cleanup_oauth_requests(&pool, &[user_a, user_b]).await;
  helpers::cleanup_users(&pool, &[user_a, user_b]).await;
}

#[derive(Clone, Default)]
struct CaptureBuf(Arc<Mutex<Vec<u8>>>);

impl Write for CaptureBuf {
  fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
    self.0.lock().expect("lock log buf").extend_from_slice(buf);
    Ok(buf.len())
  }
  fn flush(&mut self) -> io::Result<()> {
    Ok(())
  }
}

#[tokio::test]
async fn mcp_oauth_secret_sentinels_never_enter_logs() {
  let (app, pool, auth_store, _) = setup_oauth_mcp_app().await;
  let user_id = helpers::create_user(&pool, &format!("oauth-log-{}", Uuid::new_v4().simple()), false).await;
  let session_id = helpers::create_session(&auth_store, user_id).await;

  let capture = CaptureBuf::default();
  let capture_clone = capture.clone();
  let subscriber = tracing_subscriber::registry().with(
    tracing_subscriber::fmt::layer()
      .with_ansi(false)
      .with_writer(move || capture_clone.clone()),
  );
  let _guard = tracing::subscriber::set_default(subscriber);

  let pkce_sentinel = "PKCE_VERIFIER_SENTINEL_MXP10_AABBCCDD1122334455667788";
  let tokens = complete_oauth_flow(
    &app,
    session_id,
    HTTPS_CIMD_ID,
    HTTPS_REDIRECT_URI,
    None,
    false,
    pkce_sentinel,
  )
  .await;

  assert_eq!(
    mcp_call_raw(&app, Some(&tokens.access_token), "ping", json!({}))
      .await
      .status(),
    StatusCode::OK
  );

  let refresh_resp = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/api/auth/mcp/oauth/token")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(format!(
          "grant_type=refresh_token&refresh_token={}&client_id={}&resource={}",
          urlencoding::encode(&tokens.refresh_token),
          urlencoding::encode(HTTPS_CIMD_ID),
          urlencoding::encode(TEST_RESOURCE),
        )))
        .expect("refresh sentinel"),
    )
    .await
    .expect("refresh sentinel resp");
  assert_eq!(refresh_resp.status(), StatusCode::OK);
  let rotated = body_json(refresh_resp).await;
  let rotated_access = rotated["access_token"].as_str().expect("rotated access").to_string();
  let rotated_refresh = rotated["refresh_token"].as_str().expect("rotated refresh").to_string();

  let revoke_resp = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/api/auth/mcp/oauth/revoke")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(format!("token={}", urlencoding::encode(&rotated_refresh))))
        .expect("revoke sentinel"),
    )
    .await
    .expect("revoke sentinel resp");
  assert_eq!(revoke_resp.status(), StatusCode::OK);

  drop(_guard);

  let logs = String::from_utf8_lossy(&capture.0.lock().expect("read logs")).to_string();
  for (label, secret) in [
    ("pkce_verifier", pkce_sentinel),
    ("authorization_code", tokens.code.as_str()),
    ("csrf_token", tokens.csrf_token.as_str()),
    ("access_token", tokens.access_token.as_str()),
    ("refresh_token", tokens.refresh_token.as_str()),
    ("rotated_access_token", rotated_access.as_str()),
    ("rotated_refresh_token", rotated_refresh.as_str()),
  ] {
    assert!(
      !logs.contains(secret),
      "secret sentinel `{label}` leaked into tracing logs!"
    );
  }

  cleanup_oauth_requests(&pool, &[user_id]).await;
  helpers::cleanup_users(&pool, &[user_id]).await;
}

struct ScopedFlowResult {
  access_token: String,
  refresh_token: Option<String>,
  granted_scope: String,
}

#[allow(clippy::too_many_arguments)]
async fn complete_oauth_flow_with_opt_in_scopes(
  app: &Router,
  session_id: Uuid,
  client_id: &str,
  redirect_uri: &str,
  scope: Option<&str>,
  allow_write_docs: bool,
  allow_scopes: &[&str],
  verifier: &str,
) -> ScopedFlowResult {
  let challenge = pkce_s256(verifier);
  let state_param = format!("st-{}", Uuid::new_v4().simple());
  let mut uri = format!(
    "/api/auth/mcp/oauth/authorize?response_type=code&client_id={}&redirect_uri={}&code_challenge={}&code_challenge_method=S256&resource={}&state={}",
    urlencoding::encode(client_id),
    urlencoding::encode(redirect_uri),
    urlencoding::encode(&challenge),
    urlencoding::encode(TEST_RESOURCE),
    urlencoding::encode(&state_param),
  );
  if let Some(s) = scope {
    uri.push_str(&format!("&scope={}", urlencoding::encode(s)));
  }

  let auth_resp = app
    .clone()
    .oneshot(
      Request::builder()
        .method("GET")
        .uri(&uri)
        .header(header::ACCEPT, "application/json")
        .header(header::COOKIE, format!("affine_session={session_id}"))
        .body(Body::empty())
        .expect("authorize request"),
    )
    .await
    .expect("authorize response");
  assert_eq!(auth_resp.status(), StatusCode::OK, "GET /authorize must succeed");
  let csrf_cookie = extract_cookie(&auth_resp, "myoxus_mcp_oauth_csrf").expect("csrf cookie");
  let auth_json = body_json(auth_resp).await;
  assert_eq!(auth_json["state"], "consent");
  let request_id = auth_json["request_id"].as_str().expect("request_id").to_string();
  let csrf_token = auth_json["csrf_token"].as_str().expect("csrf_token").to_string();
  assert_eq!(csrf_cookie, csrf_token);

  let mut consent_form = format!(
    "request_id={}&csrf_token={}&decision=allow",
    urlencoding::encode(&request_id),
    urlencoding::encode(&csrf_token),
  );
  if allow_write_docs {
    consent_form.push_str("&allow_write_docs=1");
  }
  for opt_scope in allow_scopes {
    consent_form.push_str(&format!("&allow_scopes={}", urlencoding::encode(opt_scope)));
  }

  let consent_resp = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/api/auth/mcp/oauth/consent")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header(
          header::COOKIE,
          format!("affine_session={session_id}; myoxus_mcp_oauth_csrf={csrf_cookie}"),
        )
        .body(Body::from(consent_form))
        .expect("consent request"),
    )
    .await
    .expect("consent response");
  assert!(
    consent_resp.status().is_redirection(),
    "POST /consent must redirect, got {}",
    consent_resp.status()
  );
  let location = consent_resp
    .headers()
    .get(header::LOCATION)
    .expect("Location header")
    .to_str()
    .expect("Location UTF-8")
    .to_string();
  let parsed = reqwest::Url::parse(&location).expect("valid callback URL");
  let pairs: HashMap<String, String> = parsed.query_pairs().into_owned().collect();
  assert_eq!(pairs.get("state").map(String::as_str), Some(state_param.as_str()));
  assert_eq!(pairs.get("iss").map(String::as_str), Some(TEST_ORIGIN));
  let code = pairs
    .get("code")
    .unwrap_or_else(|| panic!("expected authorization code, got redirect: {location}"))
    .clone();

  let token_body = format!(
    "grant_type=authorization_code&code={}&client_id={}&redirect_uri={}&code_verifier={}&resource={}",
    urlencoding::encode(&code),
    urlencoding::encode(client_id),
    urlencoding::encode(redirect_uri),
    urlencoding::encode(verifier),
    urlencoding::encode(TEST_RESOURCE),
  );
  let token_resp = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/api/auth/mcp/oauth/token")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(token_body))
        .expect("token request"),
    )
    .await
    .expect("token response");
  assert_eq!(token_resp.status(), StatusCode::OK, "POST /token must succeed");
  let token_json = body_json(token_resp).await;
  ScopedFlowResult {
    access_token: token_json["access_token"].as_str().expect("access_token").to_string(),
    refresh_token: token_json["refresh_token"].as_str().map(str::to_string),
    granted_scope: token_json["scope"].as_str().unwrap_or_default().to_string(),
  }
}

async fn persisted_api_key_scopes(pool: &PgPool, access_token: &str) -> Vec<String> {
  let key_hash = myoxus_application::api_key::hash_secret_token(access_token);
  sqlx::query_scalar("SELECT scopes FROM api_keys WHERE key_hash = $1")
    .bind(key_hash)
    .fetch_one(pool)
    .await
    .expect("persisted api_keys.scopes")
}

#[tokio::test]
async fn mcp_oauth_full_16_scope_parity_consent_groups_and_admin_gating() {
  let (_, pool, auth_store, state) = helpers::setup_app_with_config_override_and_state(|cfg| {
    cfg.server.origin = TEST_ORIGIN.to_string();
    cfg.mcp.enabled = true;
    cfg.mcp.oauth.enabled = true;
    cfg.git_sync.enabled = true;
  })
  .await;

  let redis_url = std::env::var("TEST_REDIS_URL").unwrap_or_else(|_| "redis://127.0.0.1:6380".to_string());
  let queue = myoxus_worker::RedisQueue::new(&redis_url, format!("mcp-oauth-parity-{}", Uuid::new_v4().as_simple()))
    .expect("isolated redis queue");

  let state = state
    .with_redis_queue(queue.clone())
    .with_mcp_oauth_cimd_resolver(Arc::new(FixtureCimdResolver::standard()))
    .with_audit_recorder(AuditRecorder::new(Arc::new(PgAuditLogStore::new(pool.clone()))))
    .with_api_key_service(myoxus_application::api_key::ApiKeyService::new(Arc::new(
      myoxus_infrastructure::api_key::SqlxApiKeyStore::new(pool.clone()),
    )))
    .with_document_metadata_service(myoxus_application::document_metadata::DocumentMetadataService::new(
      Arc::new(PgDocumentMetadataRepository::new(pool.clone())),
    ))
    .with_document_metadata_policy_repo(Arc::new(PgDocumentMetadataPolicyRepository::new(pool.clone())))
    .with_document_version_repo(Arc::new(PgDocumentVersionRepository::new(pool.clone())))
    .with_search_repository(Arc::new(SqlxSearchRepository::new(pool.clone())));
  let app = myoxus_api::build_router_for_mcp_integration_tests(state.clone());

  let member = helpers::create_user(&pool, &format!("oauth-member-{}", Uuid::new_v4().simple()), false).await;
  let admin = helpers::create_user(&pool, &format!("oauth-admin-{}", Uuid::new_v4().simple()), true).await;
  let demoted_admin = helpers::create_user(&pool, &format!("oauth-demoted-{}", Uuid::new_v4().simple()), true).await;

  let workspace_id = helpers::create_workspace(&pool, member).await;
  helpers::create_workspace_root_doc(&pool, workspace_id, member).await;

  // Seed a Git Sync profile on the member's workspace so `git_sync_trigger` runs end-to-end.
  let git_store = SqlxGitSyncStore::new(pool.clone());
  let now = Utc::now();
  let encrypted = myoxus_infrastructure::crypto::encrypt(
    &state.config.crypto.private_key,
    br#"{"token":"ghp_oauth_parity_test_sentinel"}"#,
  )
  .expect("encrypt git sync credential");
  git_store
    .upsert_profile_with_credential(
      &GitSyncProfile {
        id: Uuid::new_v4(),
        workspace_id,
        owner_id: member,
        repo_url: format!("https://git.example.test/org/oauth-{}.git", Uuid::new_v4().simple()),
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
        max_mirror_storage_mb: Some(128),
        office_sync_mode: None,
        standalone_file_mode: None,
        created_at: now,
        updated_at: now,
      },
      "default",
      &encrypted,
    )
    .await
    .expect("seed git sync profile");

  let member_session = helpers::create_session(&auth_store, member).await;
  let admin_session = helpers::create_session(&auth_store, admin).await;
  let demoted_session = helpers::create_session(&auth_store, demoted_admin).await;

  // 1. Server-rendered HTML consent page checks:
  //    - Non-admin sees all 6 standard capability groups unchecked, NEVER admin group.
  //    - Active global admin sees all 6 standard groups PLUS elevated admin group unchecked.
  //    - Explicit `scope` renders ZERO optional checkboxes even for an admin.
  let base_auth_uri = format!(
    "/api/auth/mcp/oauth/authorize?response_type=code&client_id={}&redirect_uri={}&code_challenge={}&code_challenge_method=S256&resource={}&state=html-check",
    urlencoding::encode(HTTPS_CIMD_ID),
    urlencoding::encode(HTTPS_REDIRECT_URI),
    urlencoding::encode(&pkce_s256("html-render-check-verifier-0000000000000000000000000001")),
    urlencoding::encode(TEST_RESOURCE),
  );
  let member_html_resp = app
    .clone()
    .oneshot(
      Request::builder()
        .method("GET")
        .uri(&base_auth_uri)
        .header(header::ACCEPT, "text/html")
        .header(header::COOKIE, format!("affine_session={member_session}"))
        .body(Body::empty())
        .expect("member consent html req"),
    )
    .await
    .expect("member consent html resp");
  assert_eq!(member_html_resp.status(), StatusCode::OK);
  let member_html = body_text(member_html_resp).await;
  for expected_opt in [
    "write:docs",
    "write:workspaces",
    "read:databases",
    "write:databases",
    "read:calendar",
    "write:calendar",
    "read:automations",
    "write:automations",
    "read:document_graph",
    "read:templates",
  ] {
    assert!(
      member_html.contains(&format!("name=\"allow_scopes\" value=\"{expected_opt}\"")),
      "non-admin consent HTML missing checkbox for {expected_opt}"
    );
  }
  assert!(!member_html.contains("data-mcp-oauth-admin-group"));
  for admin_scope in ["read:users", "write:users", "read:organization", "write:organization"] {
    assert!(
      !member_html.contains(admin_scope),
      "non-admin consent HTML must not render admin scope {admin_scope}"
    );
  }
  assert!(!member_html.contains(" checked"));

  let admin_html_resp = app
    .clone()
    .oneshot(
      Request::builder()
        .method("GET")
        .uri(&base_auth_uri)
        .header(header::ACCEPT, "text/html")
        .header(header::COOKIE, format!("affine_session={admin_session}"))
        .body(Body::empty())
        .expect("admin consent html req"),
    )
    .await
    .expect("admin consent html resp");
  assert_eq!(admin_html_resp.status(), StatusCode::OK);
  let admin_html = body_text(admin_html_resp).await;
  assert!(admin_html.contains("data-mcp-oauth-admin-group"));
  for admin_scope in ["read:users", "write:users", "read:organization", "write:organization"] {
    assert!(
      admin_html.contains(&format!("name=\"allow_scopes\" value=\"{admin_scope}\"")),
      "admin consent HTML missing checkbox for {admin_scope}"
    );
  }
  assert!(!admin_html.contains(" checked"));

  let explicit_html_resp = app
    .clone()
    .oneshot(
      Request::builder()
        .method("GET")
        .uri(format!(
          "{base_auth_uri}&scope={}",
          urlencoding::encode("read:workspaces read:users")
        ))
        .header(header::ACCEPT, "text/html")
        .header(header::COOKIE, format!("affine_session={admin_session}"))
        .body(Body::empty())
        .expect("explicit admin html req"),
    )
    .await
    .expect("explicit admin html resp");
  assert_eq!(explicit_html_resp.status(), StatusCode::OK);
  let explicit_html = body_text(explicit_html_resp).await;
  assert!(!explicit_html.contains("name=\"allow_scopes\""));
  assert!(explicit_html.contains("data-mcp-oauth-elevated-warning"));

  // 2. Readonly default when `scope` is omitted and no optional checkboxes are checked.
  let ro = complete_oauth_flow_with_opt_in_scopes(
    &app,
    member_session,
    HTTPS_CIMD_ID,
    HTTPS_REDIRECT_URI,
    None,
    false,
    &[],
    "parity-readonly-default-verifier-000000000000000000000002",
  )
  .await;
  assert_eq!(
    persisted_api_key_scopes(&pool, &ro.access_token).await,
    vec!["read:workspaces", "read:docs"]
  );
  for (tool, args) in [
    (
      "git_sync_trigger",
      json!({ "workspace_id": workspace_id, "idempotency_key": "ro-gs-1" }),
    ),
    ("database_list", json!({ "workspace_id": workspace_id })),
    ("calendar_accounts_list", json!({})),
    ("automation_list", json!({ "workspace_id": workspace_id })),
    ("document_graph_read", json!({ "workspace_id": workspace_id })),
    ("user_list", json!({})),
  ] {
    let res = mcp_tool(&app, &ro.access_token, tool, args).await;
    assert_eq!(res["result"]["isError"], true, "{tool} must fail for readonly default");
    assert!(
      res.to_string().contains("SCOPE_DENIED"),
      "{tool} must fail with SCOPE_DENIED: {res}"
    );
  }

  // 3. Opt-in consent grants for all non-admin capability groups (`write:workspaces`,
  //    `databases`, `calendar`, `automations`, `document_graph`, `templates`, `write:docs`)
  //    and real MCP execution including `git_sync_trigger`.
  let opted = complete_oauth_flow_with_opt_in_scopes(
    &app,
    member_session,
    LOOPBACK_CIMD_ID,
    LOOPBACK_EPHEMERAL_URI,
    None,
    false,
    &[
      "write:docs",
      "write:workspaces",
      "read:databases",
      "write:databases",
      "read:calendar",
      "write:calendar",
      "read:automations",
      "write:automations",
      "read:document_graph",
      "read:templates",
    ],
    "parity-opt-in-all-member-verifier-0000000000000000000003",
  )
  .await;
  let stored_member_scopes = persisted_api_key_scopes(&pool, &opted.access_token).await;
  assert_eq!(
    stored_member_scopes,
    vec![
      "read:workspaces",
      "write:workspaces",
      "read:docs",
      "write:docs",
      "read:databases",
      "write:databases",
      "read:document_graph",
      "read:templates",
      "read:automations",
      "write:automations",
      "read:calendar",
      "write:calendar",
    ]
  );
  assert!(!stored_member_scopes.contains(&"offline_access".to_string()));

  // Real Git Sync manual trigger via OAuth token with opted-in `write:workspaces`!
  let gs_trig = mcp_tool(
    &app,
    &opted.access_token,
    "git_sync_trigger",
    json!({
      "workspace_id": workspace_id,
      "direction": "Bidirectional",
      "idempotency_key": format!("oauth-gs-trig-{}", Uuid::new_v4().simple()),
    }),
  )
  .await;
  assert_ne!(
    gs_trig["result"]["isError"], true,
    "git_sync_trigger must succeed with write:workspaces OAuth grant: {gs_trig}"
  );
  assert_eq!(gs_trig["result"]["structuredContent"]["dispatched"], true);
  assert_eq!(gs_trig["result"]["structuredContent"]["run"]["status"], "Pending");

  for (tool, args) in [
    ("database_list", json!({ "workspace_id": workspace_id })),
    ("calendar_accounts_list", json!({})),
    ("automation_list", json!({ "workspace_id": workspace_id })),
    ("document_graph_read", json!({ "workspace_id": workspace_id })),
  ] {
    let res = mcp_tool(&app, &opted.access_token, tool, args).await;
    assert_ne!(
      res["result"]["isError"], true,
      "{tool} must succeed with opted-in OAuth scopes: {res}"
    );
  }
  let non_admin_user_list = mcp_tool(&app, &opted.access_token, "user_list", json!({})).await;
  assert_eq!(non_admin_user_list["result"]["isError"], true);
  assert!(non_admin_user_list.to_string().contains("SCOPE_DENIED"));

  // 4. Explicit `scope` NEVER widens even if forged `allow_write_docs` and `allow_scopes` are POSTed,
  //    and `offline_access` is never persisted on `api_keys.scopes`.
  let explicit_non_widen = complete_oauth_flow_with_opt_in_scopes(
    &app,
    member_session,
    HTTPS_CIMD_ID,
    HTTPS_REDIRECT_URI,
    Some("read:workspaces read:docs offline_access"),
    true,
    &["write:workspaces", "read:databases", "read:users"],
    "parity-explicit-nonwiden-verifier-0000000000000000000004",
  )
  .await;
  let mut explicit_granted_tokens: Vec<&str> = explicit_non_widen.granted_scope.split_ascii_whitespace().collect();
  explicit_granted_tokens.sort_unstable();
  assert_eq!(
    explicit_granted_tokens,
    vec!["offline_access", "read:docs", "read:workspaces"]
  );
  assert!(explicit_non_widen.refresh_token.is_some());
  assert_eq!(
    persisted_api_key_scopes(&pool, &explicit_non_widen.access_token).await,
    vec!["read:workspaces", "read:docs"]
  );
  let explicit_db_denied = mcp_tool(
    &app,
    &explicit_non_widen.access_token,
    "database_list",
    json!({ "workspace_id": workspace_id }),
  )
  .await;
  assert_eq!(explicit_db_denied["result"]["isError"], true);
  assert!(explicit_db_denied.to_string().contains("SCOPE_DENIED"));

  // Explicit multi-scope without `offline_access` issues access token only.
  let explicit_db_only = complete_oauth_flow_with_opt_in_scopes(
    &app,
    member_session,
    HTTPS_CIMD_ID,
    HTTPS_REDIRECT_URI,
    Some("read:workspaces read:databases"),
    false,
    &[],
    "parity-explicit-db-only-verifier-00000000000000000000005",
  )
  .await;
  assert!(explicit_db_only.refresh_token.is_none());
  assert_eq!(
    persisted_api_key_scopes(&pool, &explicit_db_only.access_token).await,
    vec!["read:workspaces", "read:databases"]
  );
  let explicit_db_ok = mcp_tool(
    &app,
    &explicit_db_only.access_token,
    "database_list",
    json!({ "workspace_id": workspace_id }),
  )
  .await;
  assert_ne!(explicit_db_ok["result"]["isError"], true);

  // 5. Active global admin CAN grant `read:users`, `write:users`, `read:organization`,
  //    `write:organization` (both via omitted-scope opt-in and explicit `scope`).
  let admin_opt = complete_oauth_flow_with_opt_in_scopes(
    &app,
    admin_session,
    HTTPS_CIMD_ID,
    HTTPS_REDIRECT_URI,
    None,
    false,
    &["read:users", "write:users", "read:organization", "write:organization"],
    "parity-admin-opt-in-verifier-000000000000000000000000006",
  )
  .await;
  assert_eq!(
    persisted_api_key_scopes(&pool, &admin_opt.access_token).await,
    vec![
      "read:workspaces",
      "read:docs",
      "read:organization",
      "write:organization",
      "read:users",
      "write:users",
    ]
  );
  let admin_user_list = mcp_tool(&app, &admin_opt.access_token, "user_list", json!({})).await;
  assert_ne!(
    admin_user_list["result"]["isError"], true,
    "active global admin OAuth grant with read:users must execute user_list: {admin_user_list}"
  );

  // 6. Fail-closed rejections:
  //    a) Unknown scope, legacy `admin`, and `offline_access`-only -> `error=invalid_scope`.
  for bad_scope in ["admin", "read:docs foo:bar", "offline_access"] {
    let resp = app
      .clone()
      .oneshot(
        Request::builder()
          .method("GET")
          .uri(format!("{base_auth_uri}&scope={}", urlencoding::encode(bad_scope)))
          .header(header::COOKIE, format!("affine_session={admin_session}"))
          .body(Body::empty())
          .expect("bad scope req"),
      )
      .await
      .expect("bad scope resp");
    assert!(resp.status().is_redirection());
    let loc = resp.headers().get(header::LOCATION).unwrap().to_str().unwrap();
    assert!(
      loc.contains("error=invalid_scope") && !loc.contains("code="),
      "expected invalid_scope for `{bad_scope}`, got {loc}"
    );
  }

  //    b) Non-admin explicit admin scope while signed in -> immediate `error=access_denied`.
  for admin_scope in [
    "read:workspaces read:users",
    "read:workspaces write:users",
    "read:workspaces read:organization",
    "read:workspaces write:organization",
  ] {
    let resp = app
      .clone()
      .oneshot(
        Request::builder()
          .method("GET")
          .uri(format!("{base_auth_uri}&scope={}", urlencoding::encode(admin_scope)))
          .header(header::COOKIE, format!("affine_session={member_session}"))
          .body(Body::empty())
          .expect("non-admin explicit req"),
      )
      .await
      .expect("non-admin explicit resp");
    assert!(resp.status().is_redirection());
    let loc = resp.headers().get(header::LOCATION).unwrap().to_str().unwrap();
    assert!(
      loc.contains("error=access_denied") && !loc.contains("code="),
      "non-admin explicit `{admin_scope}` must redirect access_denied: {loc}"
    );
  }

  //    c) Unauthenticated explicit admin scope -> non-admin resumes -> `error=access_denied`.
  let unauth_admin_scope = app
    .clone()
    .oneshot(
      Request::builder()
        .method("GET")
        .uri(format!(
          "{base_auth_uri}&scope={}",
          urlencoding::encode("read:workspaces write:organization")
        ))
        .header(header::ACCEPT, "application/json")
        .body(Body::empty())
        .expect("unauth admin scope req"),
    )
    .await
    .expect("unauth admin scope resp");
  assert_eq!(unauth_admin_scope.status(), StatusCode::OK);
  let unauth_csrf = extract_cookie(&unauth_admin_scope, "myoxus_mcp_oauth_csrf").expect("unauth csrf");
  let unauth_req_id = body_json(unauth_admin_scope).await["request_id"]
    .as_str()
    .expect("request_id")
    .to_string();
  let resumed_non_admin = app
    .clone()
    .oneshot(
      Request::builder()
        .method("GET")
        .uri(format!("/api/auth/mcp/oauth/authorize?request_id={unauth_req_id}"))
        .header(
          header::COOKIE,
          format!("affine_session={member_session}; myoxus_mcp_oauth_csrf={unauth_csrf}"),
        )
        .body(Body::empty())
        .expect("resumed non-admin req"),
    )
    .await
    .expect("resumed non-admin resp");
  assert!(resumed_non_admin.status().is_redirection());
  let resumed_loc = resumed_non_admin
    .headers()
    .get(header::LOCATION)
    .unwrap()
    .to_str()
    .unwrap();
  assert!(
    resumed_loc.contains("error=access_denied") && !resumed_loc.contains("code="),
    "non-admin resuming explicit admin scope must fail closed: {resumed_loc}"
  );

  //    d) Non-admin tampering omitted-scope POST /consent with admin or invalid scopes -> fail closed!
  for (forged_scope, expected_error) in [
    ("read:users", "access_denied"),
    ("write:organization", "access_denied"),
    ("admin", "invalid_scope"),
    ("offline_access", "invalid_scope"),
  ] {
    let auth_resp = app
      .clone()
      .oneshot(
        Request::builder()
          .method("GET")
          .uri(&base_auth_uri)
          .header(header::ACCEPT, "application/json")
          .header(header::COOKIE, format!("affine_session={member_session}"))
          .body(Body::empty())
          .expect("tamper auth req"),
      )
      .await
      .expect("tamper auth resp");
    let csrf = extract_cookie(&auth_resp, "myoxus_mcp_oauth_csrf").expect("csrf");
    let req_id = body_json(auth_resp).await["request_id"]
      .as_str()
      .expect("request_id")
      .to_string();
    let tampered = app
      .clone()
      .oneshot(
        Request::builder()
          .method("POST")
          .uri("/api/auth/mcp/oauth/consent")
          .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
          .header(
            header::COOKIE,
            format!("affine_session={member_session}; myoxus_mcp_oauth_csrf={csrf}"),
          )
          .body(Body::from(format!(
            "request_id={}&csrf_token={}&decision=allow&allow_scopes={}",
            urlencoding::encode(&req_id),
            urlencoding::encode(&csrf),
            urlencoding::encode(forged_scope),
          )))
          .expect("tamper consent req"),
      )
      .await
      .expect("tamper consent resp");
    assert!(tampered.status().is_redirection());
    let loc = tampered.headers().get(header::LOCATION).unwrap().to_str().unwrap();
    assert!(
      loc.contains(&format!("error={expected_error}")) && !loc.contains("code="),
      "forged `{forged_scope}` must redirect {expected_error}, got {loc}"
    );
  }

  //    e) Live admin demotion between GET /authorize and POST /consent -> fails closed!
  let demoted_auth = app
    .clone()
    .oneshot(
      Request::builder()
        .method("GET")
        .uri(&base_auth_uri)
        .header(header::ACCEPT, "application/json")
        .header(header::COOKIE, format!("affine_session={demoted_session}"))
        .body(Body::empty())
        .expect("demoted auth req"),
    )
    .await
    .expect("demoted auth resp");
  let demoted_csrf = extract_cookie(&demoted_auth, "myoxus_mcp_oauth_csrf").expect("demoted csrf");
  let demoted_auth_json = body_json(demoted_auth).await;
  assert_eq!(demoted_auth_json["is_active_global_admin"], true);
  let demoted_req_id = demoted_auth_json["request_id"].as_str().expect("req_id").to_string();

  sqlx::query("UPDATE users SET is_admin = FALSE WHERE id = $1")
    .bind(demoted_admin)
    .execute(&pool)
    .await
    .expect("demote admin before consent submit");

  let demoted_submit = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/api/auth/mcp/oauth/consent")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header(
          header::COOKIE,
          format!("affine_session={demoted_session}; myoxus_mcp_oauth_csrf={demoted_csrf}"),
        )
        .body(Body::from(format!(
          "request_id={}&csrf_token={}&decision=allow&allow_scopes=read%3Ausers",
          urlencoding::encode(&demoted_req_id),
          urlencoding::encode(&demoted_csrf),
        )))
        .expect("demoted submit req"),
    )
    .await
    .expect("demoted submit resp");
  assert!(demoted_submit.status().is_redirection());
  let demoted_loc = demoted_submit
    .headers()
    .get(header::LOCATION)
    .unwrap()
    .to_str()
    .unwrap();
  assert!(
    demoted_loc.contains("error=access_denied") && !demoted_loc.contains("code="),
    "demoted admin submitting read:users must fail closed: {demoted_loc}"
  );
  let demoted_grants: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM mcp_oauth_grants WHERE user_id = $1")
    .bind(demoted_admin)
    .fetch_one(&pool)
    .await
    .expect("demoted grant count");
  assert_eq!(demoted_grants, 0);

  let _ = queue.empty_queue("git-sync").await;
  cleanup_oauth_requests(&pool, &[member, admin, demoted_admin]).await;
  helpers::cleanup_users(&pool, &[member, admin, demoted_admin]).await;
}

#[tokio::test]
async fn mcp_oauth_git_sync_conflict_resolve_enforces_dual_scope_and_live_acls() {
  let (_, pool, auth_store, state) = helpers::setup_app_with_config_override_and_state(|cfg| {
    cfg.server.origin = TEST_ORIGIN.to_string();
    cfg.mcp.enabled = true;
    cfg.mcp.oauth.enabled = true;
    cfg.git_sync.enabled = true;
  })
  .await;

  let state = state
    .with_mcp_oauth_cimd_resolver(Arc::new(FixtureCimdResolver::standard()))
    .with_audit_recorder(AuditRecorder::new(Arc::new(PgAuditLogStore::new(pool.clone()))))
    .with_api_key_service(myoxus_application::api_key::ApiKeyService::new(Arc::new(
      myoxus_infrastructure::api_key::SqlxApiKeyStore::new(pool.clone()),
    )));
  let app = myoxus_api::build_router_for_mcp_integration_tests(state.clone());

  let owner = helpers::create_user(&pool, &format!("oauth-gcr-own-{}", Uuid::new_v4().simple()), false).await;
  let collab = helpers::create_user(&pool, &format!("oauth-gcr-col-{}", Uuid::new_v4().simple()), false).await;
  let workspace_id = helpers::create_workspace(&pool, owner).await;
  helpers::create_workspace_root_doc(&pool, workspace_id, owner).await;
  sqlx::query(
    "INSERT INTO workspace_memberships (workspace_id, user_id, role, status, joined_at) VALUES ($1, $2, 'Collaborator', 'Accepted', now())",
  )
  .bind(workspace_id)
  .bind(collab)
  .execute(&pool)
  .await
  .expect("add collaborator");

  let owner_session = helpers::create_session(&auth_store, owner).await;
  let collab_session = helpers::create_session(&auth_store, collab).await;

  // Token 1: Owner consented with `write:workspaces` ONLY (no `write:docs`).
  let ws_only = complete_oauth_flow_with_opt_in_scopes(
    &app,
    owner_session,
    HTTPS_CIMD_ID,
    HTTPS_REDIRECT_URI,
    None,
    false,
    &["write:workspaces"],
    "oauth-gcr-ws-only-verifier-00000000000000000000000000001",
  )
  .await;
  assert_eq!(
    persisted_api_key_scopes(&pool, &ws_only.access_token).await,
    vec!["read:workspaces", "write:workspaces", "read:docs"]
  );

  // Token 2: Owner consented with `write:workspaces` + `write:docs`.
  let ws_and_docs = complete_oauth_flow_with_opt_in_scopes(
    &app,
    owner_session,
    LOOPBACK_CIMD_ID,
    LOOPBACK_EPHEMERAL_URI,
    None,
    false,
    &["write:workspaces", "write:docs"],
    "oauth-gcr-ws-docs-verifier-00000000000000000000000000002",
  )
  .await;
  assert_eq!(
    persisted_api_key_scopes(&pool, &ws_and_docs.access_token).await,
    vec!["read:workspaces", "write:workspaces", "read:docs", "write:docs"]
  );

  // Token 3: Collaborator consented with `write:workspaces` + `write:docs` (still lacks SettingsUpdate ACL).
  let collab_ws_and_docs = complete_oauth_flow_with_opt_in_scopes(
    &app,
    collab_session,
    HTTPS_CIMD_ID,
    HTTPS_REDIRECT_URI,
    None,
    false,
    &["write:workspaces", "write:docs"],
    "oauth-gcr-col-docs-verifier-00000000000000000000000000003",
  )
  .await;

  // Seed Git Sync profile and two open Markdown BothModified document conflicts.
  let git_store = SqlxGitSyncStore::new(pool.clone());
  let now = Utc::now();
  let encrypted = myoxus_infrastructure::crypto::encrypt(
    &state.config.crypto.private_key,
    br#"{"token":"ghp_oauth_conflict_resolve_sentinel"}"#,
  )
  .expect("encrypt git credential");
  let profile = git_store
    .upsert_profile_with_credential(
      &GitSyncProfile {
        id: Uuid::new_v4(),
        workspace_id,
        owner_id: owner,
        repo_url: format!("https://git.example.test/org/oauth-gcr-{}.git", Uuid::new_v4().simple()),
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
        max_mirror_storage_mb: Some(128),
        office_sync_mode: None,
        standalone_file_mode: None,
        created_at: now,
        updated_at: now,
      },
      "default",
      &encrypted,
    )
    .await
    .expect("seed git sync profile");

  let create_conflict = |title: &'static str, repo_path: &'static str| {
    let app = app.clone();
    let pool = pool.clone();
    let token = ws_and_docs.access_token.clone();
    let profile_id = profile.id;
    async move {
      let git_store = SqlxGitSyncStore::new(pool.clone());
      let page = mcp_tool(
        &app,
        &token,
        "create_page",
        json!({
          "workspace_id": workspace_id,
          "title": title,
          "content_markdown": format!("# {title}\n\nInitial.")
        }),
      )
      .await;
      let ext_id = page["result"]["structuredContent"]["externalId"]
        .as_str()
        .expect("page externalId")
        .to_string();
      let doc_id: Uuid = sqlx::query_scalar("SELECT id FROM docs WHERE workspace_id = $1 AND external_id = $2")
        .bind(workspace_id)
        .bind(&ext_id)
        .fetch_one(&pool)
        .await
        .expect("doc id");
      let binding = git_store
        .create_binding(&GitSyncBinding {
          id: Uuid::new_v4(),
          profile_id,
          workspace_id,
          doc_id,
          sync_id: Uuid::new_v4(),
          repo_path: repo_path.to_string(),
          last_commit_oid: Some("aaaa1111".to_string()),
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
        .expect("binding");
      let conflict = git_store
        .create_conflict(&GitSyncConflict {
          id: Uuid::new_v4(),
          profile_id,
          binding_id: Some(binding.id),
          doc_id,
          repo_path: repo_path.to_string(),
          conflict_type: ConflictType::BothModified,
          resolution: ConflictResolution::Open,
          base_content: Some("# Base".to_string()),
          myoxus_content: Some("# Myoxus".to_string()),
          git_content: Some("# Git".to_string()),
          myoxus_repo_path: Some(repo_path.to_string()),
          git_repo_path: Some(repo_path.to_string()),
          baseline_repo_path: Some(repo_path.to_string()),
          myoxus_hash: Some("myoxus-h".to_string()),
          git_hash: Some("git-h".to_string()),
          source_format: GitSyncSourceFormat::Markdown,
          created_at: now,
          resolved_at: None,
          resolved_by: None,
        })
        .await
        .expect("conflict");
      (conflict, ext_id)
    }
  };

  let (conflict_a, _ext_a) = create_conflict("OAuth Conflict A", "content/oauth-a.md").await;
  let (conflict_b, ext_b) = create_conflict("OAuth Conflict B", "content/oauth-b.md").await;

  // 1. OAuth token with `write:workspaces` ONLY is DENIED (`SCOPE_DENIED`) on `ManualMerge`.
  let denied_mm = mcp_tool(
    &app,
    &ws_only.access_token,
    "git_sync_conflict_resolve",
    json!({
      "workspace_id": workspace_id,
      "conflict_id": conflict_a.id,
      "conflict_kind": "document",
      "resolution": "ManualMerge",
      "merged_content": "# Should Fail Without write:docs",
      "idempotency_key": format!("oauth-gcr-mm-deny-{}", Uuid::new_v4().simple()),
    }),
  )
  .await;
  assert_eq!(denied_mm["result"]["isError"], true);
  assert!(
    denied_mm.to_string().contains("SCOPE_DENIED"),
    "ManualMerge without write:docs must fail with SCOPE_DENIED: {denied_mm}"
  );
  assert_eq!(
    git_store
      .get_conflict(conflict_a.id)
      .await
      .expect("reload a")
      .resolution,
    ConflictResolution::Open
  );

  // 2. Same `write:workspaces`-only OAuth token IS PERMITTED on `MyoxusWins`.
  let ok_mw = mcp_tool(
    &app,
    &ws_only.access_token,
    "git_sync_conflict_resolve",
    json!({
      "workspace_id": workspace_id,
      "conflict_id": conflict_a.id,
      "conflict_kind": "document",
      "resolution": "MyoxusWins",
      "idempotency_key": format!("oauth-gcr-mw-ok-{}", Uuid::new_v4().simple()),
    }),
  )
  .await;
  assert_ne!(
    ok_mw["result"]["isError"], true,
    "MyoxusWins must succeed with write:workspaces-only OAuth token: {ok_mw}"
  );
  assert_eq!(ok_mw["result"]["structuredContent"]["resolved"], true);
  assert_eq!(ok_mw["result"]["structuredContent"]["resolution"], "MyoxusWins");

  // 3. Collaborator with BOTH `write:workspaces` + `write:docs` is STILL DENIED by live SettingsUpdate ACL.
  let collab_denied = mcp_tool(
    &app,
    &collab_ws_and_docs.access_token,
    "git_sync_conflict_resolve",
    json!({
      "workspace_id": workspace_id,
      "conflict_id": conflict_b.id,
      "conflict_kind": "document",
      "resolution": "ManualMerge",
      "merged_content": "# Blocked by live ACL",
      "idempotency_key": format!("oauth-gcr-col-deny-{}", Uuid::new_v4().simple()),
    }),
  )
  .await;
  assert_eq!(collab_denied["result"]["isError"], true);
  assert!(
    collab_denied.to_string().contains("PERMISSION_DENIED"),
    "Collaborator OAuth token must still fail live SettingsUpdate ACL: {collab_denied}"
  );
  assert_eq!(
    git_store
      .get_conflict(conflict_b.id)
      .await
      .expect("reload b")
      .resolution,
    ConflictResolution::Open
  );

  // 4. Owner with BOTH `write:workspaces` + `write:docs` resolves `ManualMerge` end-to-end.
  let ok_mm = mcp_tool(
    &app,
    &ws_and_docs.access_token,
    "git_sync_conflict_resolve",
    json!({
      "workspace_id": workspace_id,
      "conflict_id": conflict_b.id,
      "conflict_kind": "document",
      "resolution": "ManualMerge",
      "merged_content": "# OAuth Merged Spec\n\nMerged via consented OAuth token.",
      "idempotency_key": format!("oauth-gcr-mm-ok-{}", Uuid::new_v4().simple()),
    }),
  )
  .await;
  assert_ne!(
    ok_mm["result"]["isError"], true,
    "ManualMerge must succeed with write:workspaces + write:docs OAuth grant: {ok_mm}"
  );
  assert_eq!(ok_mm["result"]["structuredContent"]["resolved"], true);
  assert_eq!(ok_mm["result"]["structuredContent"]["resolution"], "ManualMerge");
  assert_eq!(
    git_store
      .get_conflict(conflict_b.id)
      .await
      .expect("reload b")
      .resolution,
    ConflictResolution::ManualMerge
  );

  let read_b = mcp_tool(
    &app,
    &ws_and_docs.access_token,
    "read_doc",
    json!({
      "workspace_id": workspace_id,
      "external_id": ext_b,
      "representation": "markdown"
    }),
  )
  .await;
  assert!(
    read_b.to_string().contains("Merged via consented OAuth token."),
    "OAuth ManualMerge must update Myoxus document snapshot: {read_b}"
  );

  cleanup_oauth_requests(&pool, &[owner, collab]).await;
  helpers::cleanup_users(&pool, &[owner, collab]).await;
}
