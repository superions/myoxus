// SPDX-License-Identifier: AGPL-3.0-or-later
//! Local TOTP MFA (RFC 6238), single-use recovery codes, policy enforcement,
//! shared MCP OAuth password-sign-in outcome, and deletion/suspension cleanup
//! end-to-end integration tests (`V1P2-10`).

use std::sync::Arc;

use axum::http::{Request, StatusCode, header};
use chrono::Utc;
use http_body_util::BodyExt;
use myoxus_application::auth::mfa::{RECOVERY_CODE_COUNT, compute_totp_at};
use myoxus_application::mcp_oauth::{CimdClientResolver, McpOAuthError, VerifiedCimdClient};
use myoxus_application::ports::RedisPort;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

use crate::helpers;

const TEST_ORIGIN: &str = "http://localhost:3010";

struct StubCimdResolver;

#[async_trait::async_trait]
impl CimdClientResolver for StubCimdResolver {
  async fn resolve_client(&self, client_id: &str) -> Result<VerifiedCimdClient, McpOAuthError> {
    Ok(VerifiedCimdClient {
      client_id: client_id.to_string(),
      client_name: "Test MCP Client".to_string(),
      client_origin: "https://client.example.test".to_string(),
      redirect_uris: vec!["https://client.example.test/callback".to_string()],
      grant_types: vec!["authorization_code".to_string(), "refresh_token".to_string()],
      token_endpoint_auth_method: "none".to_string(),
    })
  }
}

fn decode_base32_rfc4648(input: &str) -> Vec<u8> {
  let mut out = Vec::new();
  let mut buffer: u32 = 0;
  let mut bits_left: u32 = 0;
  for ch in input.bytes() {
    let val = match ch {
      b'A'..=b'Z' => (ch - b'A') as u32,
      b'2'..=b'7' => (ch - b'2' + 26) as u32,
      b'=' | b' ' | b'\n' | b'\r' => continue,
      other => panic!("invalid base32 char: {other}"),
    };
    buffer = (buffer << 5) | val;
    bits_left += 5;
    if bits_left >= 8 {
      bits_left -= 8;
      out.push(((buffer >> bits_left) & 0xff) as u8);
    }
  }
  out
}

async fn post_json(
  app: &axum::Router,
  uri: &str,
  body: Value,
  cookie: Option<&str>,
) -> (StatusCode, axum::http::HeaderMap, Value) {
  let mut builder = Request::builder()
    .method("POST")
    .uri(uri)
    .header(header::CONTENT_TYPE, "application/json");
  if let Some(c) = cookie {
    builder = builder.header(header::COOKIE, c);
  }
  let resp = app
    .clone()
    .oneshot(builder.body(axum::body::Body::from(body.to_string())).unwrap())
    .await
    .expect("send POST json");
  let status = resp.status();
  let headers = resp.headers().clone();
  let bytes = resp.into_body().collect().await.unwrap().to_bytes();
  let json_val: Value =
    serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({ "raw": String::from_utf8_lossy(&bytes) }));
  (status, headers, json_val)
}

fn extract_cookie_pair(headers: &axum::http::HeaderMap) -> Option<String> {
  let mut cookies = Vec::new();
  for val in headers.get_all(header::SET_COOKIE) {
    if let Ok(raw) = val.to_str()
      && let Some(pair) = raw.split(';').next()
      && !pair.ends_with('=')
    {
      cookies.push(pair.to_string());
    }
  }
  if cookies.is_empty() {
    None
  } else {
    Some(cookies.join("; "))
  }
}

fn extract_csrf_from_cookie_header(cookie_header: &str) -> String {
  cookie_header
    .split(';')
    .map(str::trim)
    .find_map(|part| part.strip_prefix("myoxus_csrf_token="))
    .unwrap_or("")
    .to_string()
}

async fn graphql_authed(app: &axum::Router, cookie_header: &str, payload: Value) -> Value {
  let csrf = extract_csrf_from_cookie_header(cookie_header);
  let resp = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/graphql")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::COOKIE, cookie_header)
        .header("x-myoxus-csrf-token", csrf)
        .body(axum::body::Body::from(payload.to_string()))
        .unwrap(),
    )
    .await
    .expect("POST /graphql");
  assert_eq!(resp.status(), StatusCode::OK);
  let bytes = resp.into_body().collect().await.unwrap().to_bytes();
  serde_json::from_slice(&bytes).expect("graphql json")
}

async fn seed_password_user(pool: &PgPool, email: &str, password: &str, is_admin: bool) -> Uuid {
  let user_id = Uuid::new_v4();
  let hash = myoxus_application::auth::hash_password_for_testing(password).expect("hash password");
  sqlx::query(
    "INSERT INTO users (id, email, name, password_hash, status, is_admin, email_verified_at, created_at, updated_at)
     VALUES ($1, $2, 'MFA Test User', $3, 'active', $4, now(), now(), now())",
  )
  .bind(user_id)
  .bind(email)
  .bind(hash)
  .bind(is_admin)
  .execute(pool)
  .await
  .expect("insert password user");
  user_id
}

async fn cleanup_user(pool: &PgPool, user_id: Uuid) {
  let _ = sqlx::query("DELETE FROM workspaces WHERE owner_user_id = $1")
    .bind(user_id)
    .execute(pool)
    .await;
  let _ = sqlx::query("DELETE FROM admin_audit_log WHERE target_id = $1 OR actor_user_id = $2")
    .bind(user_id.to_string())
    .bind(user_id)
    .execute(pool)
    .await;
  let _ = sqlx::query("DELETE FROM users WHERE id = $1")
    .bind(user_id)
    .execute(pool)
    .await;
}

/// 1. Full local TOTP MFA lifecycle:
///    enrollment (sealed at rest in DB) -> confirmation -> 10 single-use recovery codes ->
///    secret never returned again -> password sign-in withholds session until MFA ->
///    replayed TOTP code rejected -> recovery code succeeds once and fails reuse ->
///    recovery code regeneration -> MFA disable rotates `UserSessionEpoch` -> direct login restored.
#[test]
fn totp_mfa_enrollment_signin_replay_recovery_disable_and_epoch_rotation() {
  helpers::block_on_large_stack("totp_mfa_lifecycle", || async {
    let (app, pool, _auth_store, state) = helpers::setup_app_with_config_override_and_state(|cfg| {
      cfg.server.origin = TEST_ORIGIN.to_string();
      cfg.redis.session_cache.enabled = true;
    })
    .await;

    let suffix = Uuid::new_v4().simple().to_string();
    let email = format!("mfa-lifecycle-{suffix}@example.test");
    let password = "MfaTestPassword!2026";
    let user_id = seed_password_user(&pool, &email, password, false).await;

    // Step 1: Initial sign-in succeeds directly (MFA not yet enrolled, policy false by default).
    let (status, headers, body) = post_json(
      &app,
      "/api/auth/sign-in",
      json!({ "email": email, "password": password }),
      None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "initial sign-in failed: {body}");
    assert_eq!(body["email"], email);
    let cookie = extract_cookie_pair(&headers).expect("session cookies on initial sign-in");

    let status_gql = graphql_authed(
      &app,
      &cookie,
      json!({
        "query": "{ currentUser { mfaEnabled mfaConfirmedAt mfaRecoveryCodesRemaining mfaRequiredByPolicy } }"
      }),
    )
    .await;
    assert_eq!(status_gql["data"]["currentUser"]["mfaEnabled"], false);
    assert_eq!(status_gql["data"]["currentUser"]["mfaRecoveryCodesRemaining"], 0);
    assert_eq!(status_gql["data"]["currentUser"]["mfaRequiredByPolicy"], false);

    // Step 2: Begin TOTP enrollment via GraphQL.
    let begin_gql = graphql_authed(
      &app,
      &cookie,
      json!({
        "query": "mutation { beginTotpEnrollment { secret otpauthUri issuer } }"
      }),
    )
    .await;
    assert!(
      begin_gql.get("errors").is_none(),
      "beginTotpEnrollment failed: {begin_gql}"
    );
    let secret_b32 = begin_gql["data"]["beginTotpEnrollment"]["secret"]
      .as_str()
      .expect("secret")
      .to_string();
    let otpauth_uri = begin_gql["data"]["beginTotpEnrollment"]["otpauthUri"]
      .as_str()
      .expect("otpauthUri");
    assert!(otpauth_uri.starts_with("otpauth://totp/Myoxus:"));
    let secret_bytes = decode_base32_rfc4648(&secret_b32);

    // Verify encrypted_secret in PostgreSQL is sealed (does NOT equal plaintext secret bytes).
    let ciphertext: Vec<u8> = sqlx::query_scalar("SELECT encrypted_secret FROM user_mfa_totp WHERE user_id = $1")
      .bind(user_id)
      .fetch_one(&pool)
      .await
      .expect("read encrypted_secret");
    assert!(ciphertext.len() > secret_bytes.len() + 12);
    assert!(
      !ciphertext
        .windows(secret_bytes.len())
        .any(|w| w == secret_bytes.as_slice()),
      "plaintext TOTP secret must never be stored unencrypted in PostgreSQL"
    );

    // Step 3: Wrong confirmation code fails; valid code confirms & yields 10 recovery codes.
    let bad_confirm = graphql_authed(
      &app,
      &cookie,
      json!({
        "query": "mutation($code: String!) { confirmTotpEnrollment(code: $code) { recoveryCodes } }",
        "variables": { "code": "000000" }
      }),
    )
    .await;
    assert!(bad_confirm.get("errors").is_some(), "wrong code must be rejected");

    let live_code = compute_totp_at(&secret_bytes, Utc::now().timestamp());
    let confirm_gql = graphql_authed(
      &app,
      &cookie,
      json!({
        "query": "mutation($code: String!) { confirmTotpEnrollment(code: $code) { recoveryCodes } }",
        "variables": { "code": live_code }
      }),
    )
    .await;
    assert!(confirm_gql.get("errors").is_none(), "confirm failed: {confirm_gql}");
    let recovery_codes: Vec<String> = confirm_gql["data"]["confirmTotpEnrollment"]["recoveryCodes"]
      .as_array()
      .expect("recovery codes array")
      .iter()
      .map(|v| v.as_str().unwrap().to_string())
      .collect();
    assert_eq!(recovery_codes.len(), RECOVERY_CODE_COUNT);

    // Re-calling beginTotpEnrollment after confirmation is rejected (secret never returned again).
    let rebegin = graphql_authed(
      &app,
      &cookie,
      json!({ "query": "mutation { beginTotpEnrollment { secret } }" }),
    )
    .await;
    assert!(rebegin.get("errors").is_some(), "cannot re-begin once TOTP is enabled");

    // Step 4: Password sign-in now requires MFA and creates NO session row / NO cookie.
    let sessions_before: i64 = sqlx::query_scalar("SELECT count(*) FROM sessions WHERE user_id = $1")
      .bind(user_id)
      .fetch_one(&pool)
      .await
      .expect("count sessions before");

    let (status, mfa_headers, mfa_body) = post_json(
      &app,
      "/api/auth/sign-in",
      json!({ "email": email, "password": password }),
      None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(mfa_body["mfaRequired"], true);
    assert_eq!(mfa_body["enrollmentRequired"], false);
    assert!(
      extract_cookie_pair(&mfa_headers).is_none(),
      "password step must NOT set session cookies when MFA is required"
    );
    let sessions_after_step1: i64 = sqlx::query_scalar("SELECT count(*) FROM sessions WHERE user_id = $1")
      .bind(user_id)
      .fetch_one(&pool)
      .await
      .expect("count sessions after step 1");
    assert_eq!(
      sessions_after_step1, sessions_before,
      "no sessions row may be persisted before MFA verification succeeds"
    );
    let challenge_token = mfa_body["challengeToken"].as_str().expect("challengeToken").to_string();

    // Step 5: Replaying the TOTP code already used during confirmation in the same window is rejected.
    let (replay_status, _, replay_body) = post_json(
      &app,
      "/api/auth/mfa/verify",
      json!({ "challengeToken": challenge_token, "code": live_code }),
      None,
    )
    .await;
    assert_eq!(
      replay_status,
      StatusCode::BAD_REQUEST,
      "replayed TOTP must fail: {replay_body}"
    );
    assert_eq!(replay_body["name"], "MFA_CODE_REPLAYED");

    // Step 6: Single-use recovery code succeeds and issues session cookies.
    let spent_code = recovery_codes[0].clone();
    let (verify_status, verify_headers, verify_body) = post_json(
      &app,
      "/api/auth/mfa/verify",
      json!({ "challengeToken": challenge_token, "code": spent_code }),
      None,
    )
    .await;
    assert_eq!(
      verify_status,
      StatusCode::OK,
      "recovery code login failed: {verify_body}"
    );
    assert_eq!(verify_body["email"], email);
    let mfa_cookie = extract_cookie_pair(&verify_headers).expect("session cookies after MFA verify");

    // Remaining recovery codes decremented from 10 to 9.
    let after_recovery = graphql_authed(
      &app,
      &mfa_cookie,
      json!({ "query": "{ currentUser { mfaEnabled mfaRecoveryCodesRemaining } }" }),
    )
    .await;
    assert_eq!(after_recovery["data"]["currentUser"]["mfaEnabled"], true);
    assert_eq!(after_recovery["data"]["currentUser"]["mfaRecoveryCodesRemaining"], 9);

    // Step 7: Reusing the exact same spent recovery code on a new sign-in fails.
    let (_, _, mfa_body2) = post_json(
      &app,
      "/api/auth/sign-in",
      json!({ "email": email, "password": password }),
      None,
    )
    .await;
    let challenge_token2 = mfa_body2["challengeToken"].as_str().unwrap().to_string();
    let (reuse_status, _, reuse_body) = post_json(
      &app,
      "/api/auth/mfa/verify",
      json!({ "challengeToken": challenge_token2, "code": spent_code }),
      None,
    )
    .await;
    assert_eq!(
      reuse_status,
      StatusCode::BAD_REQUEST,
      "spent recovery code must fail: {reuse_body}"
    );
    assert_eq!(reuse_body["name"], "MFA_INVALID_CODE");

    // Step 8: Disable TOTP MFA with another valid recovery code and verify UserSessionEpoch rotation.
    let epoch_key = format!("auth:user_session_epoch:{user_id}");
    let epoch_before = state
      .redis_port()
      .get_string(&epoch_key)
      .await
      .expect("read epoch before");

    let disable_gql = graphql_authed(
      &app,
      &mfa_cookie,
      json!({
        "query": "mutation($code: String!) { disableTotpMfa(code: $code) }",
        "variables": { "code": recovery_codes[1] }
      }),
    )
    .await;
    assert!(
      disable_gql.get("errors").is_none(),
      "disableTotpMfa failed: {disable_gql}"
    );
    assert_eq!(disable_gql["data"]["disableTotpMfa"], true);

    let epoch_after = state
      .redis_port()
      .get_string(&epoch_key)
      .await
      .expect("read epoch after");
    assert_ne!(epoch_after, epoch_before, "disabling MFA must rotate UserSessionEpoch");
    assert!(
      epoch_after.as_deref().is_some_and(|e| e.starts_with("active:")),
      "UserSessionEpoch must settle in active state: {epoch_after:?}"
    );

    // Direct password sign-in succeeds again without MFA prompt.
    let (direct_status, direct_headers, direct_body) = post_json(
      &app,
      "/api/auth/sign-in",
      json!({ "email": email, "password": password }),
      None,
    )
    .await;
    assert_eq!(direct_status, StatusCode::OK);
    assert!(direct_body.get("mfaRequired").is_none());
    assert!(extract_cookie_pair(&direct_headers).is_some());

    cleanup_user(&pool, user_id).await;
  });
}

/// 2. Runtime MFA policy enforcement (`auth.mfa.require_for_admins` &
///    `auth.mfa.require_for_local_users`): off by default, forces first-time
///    enrollment challenge when enabled before issuing any session cookie.
#[test]
fn mfa_policy_enforcement_and_forced_enrollment_at_login() {
  helpers::block_on_large_stack("mfa_policy_enforcement", || async {
    let (app, pool, _auth_store, _state) = helpers::setup_app_with_config_override_and_state(|cfg| {
      cfg.server.origin = TEST_ORIGIN.to_string();
      cfg.auth.mfa.require_for_admins = true;
      cfg.auth.mfa.require_for_local_users = false;
      cfg.auth.mfa.issuer = "Myoxus Policy Test".to_string();
    })
    .await;

    let suffix = Uuid::new_v4().simple().to_string();
    let admin_email = format!("mfa-admin-{suffix}@example.test");
    let user_email = format!("mfa-regular-{suffix}@example.test");
    let password = "PolicyPassword!2026";
    let admin_id = seed_password_user(&pool, &admin_email, password, true).await;
    let regular_id = seed_password_user(&pool, &user_email, password, false).await;

    // Non-admin user is not covered by require_for_admins -> immediate session.
    let (reg_status, reg_headers, reg_body) = post_json(
      &app,
      "/api/auth/sign-in",
      json!({ "email": user_email, "password": password }),
      None,
    )
    .await;
    assert_eq!(reg_status, StatusCode::OK, "non-admin login failed: {reg_body}");
    assert!(reg_body.get("mfaRequired").is_none());
    assert!(extract_cookie_pair(&reg_headers).is_some());

    // Admin without TOTP gets forced enrollment challenge with zero cookies.
    let (adm_status, adm_headers, adm_body) = post_json(
      &app,
      "/api/auth/sign-in",
      json!({ "email": admin_email, "password": password }),
      None,
    )
    .await;
    assert_eq!(adm_status, StatusCode::OK);
    assert_eq!(adm_body["mfaRequired"], true);
    assert_eq!(adm_body["enrollmentRequired"], true);
    assert!(extract_cookie_pair(&adm_headers).is_none());
    let challenge_token = adm_body["challengeToken"].as_str().unwrap().to_string();

    // Cannot bypass forced enrollment via /api/auth/mfa/verify.
    let (bypass_status, _, bypass_body) = post_json(
      &app,
      "/api/auth/mfa/verify",
      json!({ "challengeToken": challenge_token, "code": "123456" }),
      None,
    )
    .await;
    assert_eq!(bypass_status, StatusCode::FORBIDDEN);
    assert_eq!(bypass_body["name"], "MFA_ENROLLMENT_REQUIRED");

    // Complete forced enrollment via pre-auth challenge endpoints.
    let (begin_status, _, begin_body) = post_json(
      &app,
      "/api/auth/mfa/enroll-challenge/begin",
      json!({ "challengeToken": challenge_token }),
      None,
    )
    .await;
    assert_eq!(
      begin_status,
      StatusCode::OK,
      "begin enroll-challenge failed: {begin_body}"
    );
    assert_eq!(begin_body["issuer"], "Myoxus Policy Test");
    let secret_bytes = decode_base32_rfc4648(begin_body["secret"].as_str().unwrap());
    let code = compute_totp_at(&secret_bytes, Utc::now().timestamp());

    let (confirm_status, confirm_headers, confirm_body) = post_json(
      &app,
      "/api/auth/mfa/enroll-challenge/confirm",
      json!({ "challengeToken": challenge_token, "code": code }),
      None,
    )
    .await;
    assert_eq!(
      confirm_status,
      StatusCode::OK,
      "confirm enroll-challenge failed: {confirm_body}"
    );
    assert_eq!(confirm_body["user"]["email"], admin_email);
    assert_eq!(
      confirm_body["recoveryCodes"].as_array().unwrap().len(),
      RECOVERY_CODE_COUNT
    );
    assert!(
      extract_cookie_pair(&confirm_headers).is_some(),
      "confirming forced enrollment must issue session cookies"
    );

    cleanup_user(&pool, admin_id).await;
    cleanup_user(&pool, regular_id).await;
  });
}

/// 3. Interactive MCP OAuth login consumes the shared `auth::base`
///    `PasswordSignInOutcome::{Authenticated, MfaRequired}` without any TOTP
///    or crypto logic in `mcp_oauth.rs`, plus suspension & deletion cleanup.
#[test]
fn mfa_mcp_oauth_shared_outcome_and_suspension_deletion_cleanup() {
  helpers::block_on_large_stack("mfa_mcp_oauth_cleanup", || async {
    let (_, pool, _auth_store, state) = helpers::setup_app_with_config_override_and_state(|cfg| {
      cfg.server.origin = TEST_ORIGIN.to_string();
      cfg.redis.session_cache.enabled = true;
      cfg.mcp.enabled = true;
      cfg.mcp.oauth.enabled = true;
    })
    .await;

    let state = state.with_mcp_oauth_cimd_resolver(Arc::new(StubCimdResolver));
    let app = myoxus_api::build_router_for_integration_tests(state.clone());

    let suffix = Uuid::new_v4().simple().to_string();
    let email = format!("mfa-mcp-{suffix}@example.test");
    let password = "McpMfaPassword!2026";
    let user_id = seed_password_user(&pool, &email, password, false).await;

    // Enroll TOTP directly via MfaService so we have deterministic recovery codes.
    let mfa = state.mfa_service().expect("mfa_service wired");
    let setup = mfa
      .begin_totp_enrollment(user_id, &email, "Myoxus")
      .await
      .expect("begin enrollment");
    let secret_bytes = decode_base32_rfc4648(&setup.secret_base32);
    let init_code = compute_totp_at(&secret_bytes, Utc::now().timestamp());
    let recovery_codes = mfa
      .confirm_totp_enrollment(user_id, &init_code)
      .await
      .expect("confirm enrollment");

    // Step 1: Start unauthenticated MCP OAuth authorize flow.
    let auth_uri = format!(
      "/api/auth/mcp/oauth/authorize?response_type=code&client_id={}&redirect_uri={}&resource={}&code_challenge=E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM&code_challenge_method=S256&state=mcp-mfa-state&scope=read%3Adocs",
      urlencoding::encode("https://client.example.test/client.json"),
      urlencoding::encode("https://client.example.test/callback"),
      urlencoding::encode(&format!("{TEST_ORIGIN}/mcp")),
    );
    let auth_resp = app
      .clone()
      .oneshot(
        Request::builder()
          .uri(&auth_uri)
          .header(header::ACCEPT, "application/json")
          .body(axum::body::Body::empty())
          .unwrap(),
      )
      .await
      .expect("GET mcp oauth authorize");
    assert_eq!(auth_resp.status(), StatusCode::OK);
    let csrf_cookie = auth_resp
      .headers()
      .get_all(header::SET_COOKIE)
      .iter()
      .filter_map(|v| v.to_str().ok())
      .find_map(|raw| {
        raw
          .strip_prefix("myoxus_mcp_oauth_csrf=")
          .and_then(|s| s.split(';').next())
      })
      .expect("mcp oauth csrf cookie")
      .to_string();
    let auth_json: Value =
      serde_json::from_slice(&auth_resp.into_body().collect().await.unwrap().to_bytes()).expect("authorize json");
    let request_id = auth_json["request_id"].as_str().expect("request_id").to_string();

    // Step 2: Submit password login -> receives `mfa_required` with zero cookies.
    let pwd_form = format!(
      "request_id={}&csrf_token={}&method=password&email={}&password={}",
      urlencoding::encode(&request_id),
      urlencoding::encode(&csrf_cookie),
      urlencoding::encode(&email),
      urlencoding::encode(password),
    );
    let pwd_resp = app
      .clone()
      .oneshot(
        Request::builder()
          .method("POST")
          .uri("/api/auth/mcp/oauth/login")
          .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
          .header(header::ACCEPT, "application/json")
          .header(header::COOKIE, format!("myoxus_mcp_oauth_csrf={csrf_cookie}"))
          .body(axum::body::Body::from(pwd_form))
          .unwrap(),
      )
      .await
      .expect("POST mcp oauth password login");
    assert_eq!(pwd_resp.status(), StatusCode::OK);
    assert!(
      extract_cookie_pair(pwd_resp.headers()).is_none(),
      "MCP OAuth password step must not issue session cookies before MFA"
    );
    let pwd_json: Value =
      serde_json::from_slice(&pwd_resp.into_body().collect().await.unwrap().to_bytes()).expect("pwd json");
    assert_eq!(pwd_json["status"], "mfa_required");
    assert_eq!(pwd_json["mfaRequired"], true);
    let challenge_token = pwd_json["challengeToken"].as_str().expect("challengeToken").to_string();

    // Step 3: Complete MCP OAuth MFA step (`method=mfa_verify`) using a recovery code.
    let mfa_form = format!(
      "request_id={}&csrf_token={}&method=mfa_verify&challenge_token={}&code={}",
      urlencoding::encode(&request_id),
      urlencoding::encode(&csrf_cookie),
      urlencoding::encode(&challenge_token),
      urlencoding::encode(&recovery_codes[0]),
    );
    let mfa_resp = app
      .clone()
      .oneshot(
        Request::builder()
          .method("POST")
          .uri("/api/auth/mcp/oauth/login")
          .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
          .header(header::ACCEPT, "application/json")
          .header(header::COOKIE, format!("myoxus_mcp_oauth_csrf={csrf_cookie}"))
          .body(axum::body::Body::from(mfa_form))
          .unwrap(),
      )
      .await
      .expect("POST mcp oauth mfa_verify");
    assert_eq!(mfa_resp.status(), StatusCode::OK);
    assert!(
      extract_cookie_pair(mfa_resp.headers()).is_some(),
      "MCP OAuth MFA verify must set session cookies"
    );
    let mfa_json: Value =
      serde_json::from_slice(&mfa_resp.into_body().collect().await.unwrap().to_bytes()).expect("mfa json");
    assert!(
      mfa_json["redirectTo"].as_str().is_some_and(|r| r.contains(&request_id)),
      "expected redirectTo resuming authorize request: {mfa_json}"
    );

    // Step 4: Suspension cleanup — create a pending MFA challenge, suspend the user,
    // and assert the pending challenge can no longer be completed.
    let (_, _, pending_body) = post_json(
      &app,
      "/api/auth/sign-in",
      json!({ "email": email, "password": password }),
      None,
    )
    .await;
    let pending_token = pending_body["challengeToken"].as_str().unwrap().to_string();
    state
      .auth()
      .suspend_user(user_id, Utc::now())
      .await
      .expect("suspend user");
    let (susp_status, _, _) = post_json(
      &app,
      "/api/auth/mfa/verify",
      json!({ "challengeToken": pending_token, "code": recovery_codes[1] }),
      None,
    )
    .await;
    assert_eq!(
      susp_status,
      StatusCode::UNAUTHORIZED,
      "pending MFA challenge must be invalidated on atomic suspension"
    );

    // Step 5: Permanent deletion removes `user_mfa_totp` & `user_mfa_recovery_codes`,
    // and `guard_operational_account_reference()` blocks new inserts for deleted user.
    state
      .auth()
      .delete_account_with_commit(user_id)
      .await
      .expect("commit_user_deletion");
    let totp_left: i64 = sqlx::query_scalar("SELECT count(*) FROM user_mfa_totp WHERE user_id = $1")
      .bind(user_id)
      .fetch_one(&pool)
      .await
      .expect("count totp after delete");
    let codes_left: i64 = sqlx::query_scalar("SELECT count(*) FROM user_mfa_recovery_codes WHERE user_id = $1")
      .bind(user_id)
      .fetch_one(&pool)
      .await
      .expect("count recovery codes after delete");
    assert_eq!(totp_left, 0);
    assert_eq!(codes_left, 0);

    let insert_guard =
      sqlx::query("INSERT INTO user_mfa_totp (user_id, encrypted_secret, enabled) VALUES ($1, $2, FALSE)")
        .bind(user_id)
        .bind(vec![1u8, 2, 3])
        .execute(&pool)
        .await;
    assert!(
      insert_guard.is_err(),
      "guard_operational_account_reference must block MFA inserts for deleted accounts"
    );

    cleanup_user(&pool, user_id).await;
  });
}
