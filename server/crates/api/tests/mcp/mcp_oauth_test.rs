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
use myoxus_infrastructure::audit::PgAuditLogStore;
use myoxus_infrastructure::auth::SqlxAuthStore;
use myoxus_infrastructure::document_metadata::PgDocumentMetadataRepository;
use myoxus_infrastructure::document_metadata_policy::PgDocumentMetadataPolicyRepository;
use myoxus_infrastructure::document_version::PgDocumentVersionRepository;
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
  sqlx::query("DELETE FROM outbox_events WHERE event_type = 'mcp_api_key_created' AND payload->>'user_id' = ANY($1)")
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
