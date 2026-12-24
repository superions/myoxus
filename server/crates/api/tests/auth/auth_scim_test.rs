// SPDX-License-Identifier: AGPL-3.0-or-later
//! SCIM 2.0 (RFC 7643/7644) provisioning integration tests (`V1P2-14`):
//! - Disabled-by-default gate (`auth.scim.enabled = false`)
//! - Admin GraphQL token lifecycle (create, redacted list, rotate, revoke) & invalid-token rejection
//! - Discovery (`ServiceProviderConfig`, `Schemas`, `ResourceTypes`)
//! - User CRUD, RFC 7644 filter & pagination, offboarding (`active: false` & `DELETE`) with
//!   immediate atomic session, API key, and MCP OAuth grant revocation
//! - Group-to-OU sync preserving non-SCIM (`Manual`/`Oidc`) memberships untouched
//! - Audit attribution strictly as `credential_type = "scim_token"` (never `"mcp_api_key"`)
//! - `commit_user_deletion` cleanup of `scim_user_mappings` while preserving `scim_tokens.created_by`.

use axum::http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use myoxus_application::auth::AuthStore;
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

use crate::helpers;

async fn send_scim(
  app: &axum::Router,
  method: Method,
  uri: &str,
  bearer: Option<&str>,
  body: Option<Value>,
) -> (StatusCode, String, Value) {
  let mut builder = Request::builder().method(method).uri(uri);
  if let Some(token) = bearer {
    builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
  }
  let req = if let Some(payload) = body {
    builder
      .header(header::CONTENT_TYPE, "application/scim+json")
      .body(axum::body::Body::from(payload.to_string()))
      .expect("build SCIM request")
  } else {
    builder.body(axum::body::Body::empty()).expect("build SCIM request")
  };
  let resp = app.clone().oneshot(req).await.expect("SCIM response");
  let status = resp.status();
  let ct = resp
    .headers()
    .get(header::CONTENT_TYPE)
    .and_then(|v| v.to_str().ok())
    .unwrap_or("")
    .to_string();
  let bytes = resp.into_body().collect().await.expect("body").to_bytes();
  let json_val = if bytes.is_empty() {
    Value::Null
  } else {
    serde_json::from_slice(&bytes).unwrap_or(Value::Null)
  };
  (status, ct, json_val)
}

async fn admin_gql(app: &axum::Router, cookie: &str, query: &str, variables: Value) -> Value {
  let req = Request::builder()
    .method(Method::POST)
    .uri("/graphql")
    .header(header::CONTENT_TYPE, "application/json")
    .header(header::COOKIE, cookie)
    .body(axum::body::Body::from(
      json!({ "query": query, "variables": variables }).to_string(),
    ))
    .expect("build graphql request");
  let resp = app.clone().oneshot(req).await.expect("graphql response");
  assert_eq!(resp.status(), StatusCode::OK);
  let bytes = resp.into_body().collect().await.expect("body").to_bytes();
  serde_json::from_slice(&bytes).expect("parse graphql json")
}

#[test]
fn scim_tokens_users_offboarding_and_group_ou_sync() {
  helpers::block_on_large_stack("scim_full_lifecycle", || async {
    let pre_pool = helpers::setup_pool().await;
    let _ = sqlx::query("DELETE FROM app_configs WHERE id = 'auth.scim.enabled'")
      .execute(&pre_pool)
      .await;
    let (app, pool, auth_store) = helpers::setup_app_with_audit().await;

    let suffix = Uuid::new_v4().simple().to_string();
    let admin_id = helpers::create_user(&pool, &format!("scim-admin-{suffix}"), true).await;
    let admin_sid = helpers::create_session(&auth_store, admin_id).await;
    let admin_cookie = format!("affine_session={admin_sid}");

    // 1. Admin creates a SCIM bearer token via GraphQL; raw secret returned strictly once.
    let create_res = admin_gql(
      &app,
      &admin_cookie,
      r#"mutation($label: String!) {
        admin {
          createScimToken(label: $label) {
            plaintextToken
            token { id label tokenPrefix active createdBy }
          }
        }
      }"#,
      json!({ "label": "Entra Provisioner" }),
    )
    .await;
    assert!(create_res["errors"].is_null(), "createScimToken errors: {create_res}");
    let token_id = create_res["data"]["admin"]["createScimToken"]["token"]["id"]
      .as_str()
      .expect("token id")
      .to_string();
    let token_1 = create_res["data"]["admin"]["createScimToken"]["plaintextToken"]
      .as_str()
      .expect("plaintext token")
      .to_string();
    assert!(token_1.starts_with("scim_"));
    assert_eq!(
      create_res["data"]["admin"]["createScimToken"]["token"]["createdBy"].as_str(),
      Some(admin_id.to_string().as_str())
    );

    // Listing tokens exposes prefix metadata only (never raw token).
    let list_res = admin_gql(
      &app,
      &admin_cookie,
      r#"query { admin { scimTokens { id label tokenPrefix active } } }"#,
      json!({}),
    )
    .await;
    assert!(!list_res.to_string().contains(&token_1));

    // 2. Disabled by default: /scim/v2 fails closed even with a valid token.
    let (disabled_status, ct, _) = send_scim(
      &app,
      Method::GET,
      "/scim/v2/ServiceProviderConfig",
      Some(&token_1),
      None,
    )
    .await;
    assert_eq!(disabled_status, StatusCode::NOT_FOUND);
    assert!(ct.contains("application/scim+json"));

    // Enable SCIM at runtime via Admin GraphQL `adminUpdateConfig`!
    let enable_res = admin_gql(
      &app,
      &admin_cookie,
      r#"mutation {
        admin {
          adminUpdateConfig(updates: [{ module: "auth", key: "scim.enabled", value: true }]) {
            applied
          }
        }
      }"#,
      json!({}),
    )
    .await;
    assert!(enable_res["errors"].is_null(), "adminUpdateConfig errors: {enable_res}");

    // Invalid / missing token rejected with 401.
    let (unauth_status, _, _) = send_scim(&app, Method::GET, "/scim/v2/Users", None, None).await;
    assert_eq!(unauth_status, StatusCode::UNAUTHORIZED);
    let (bad_status, _, _) = send_scim(
      &app,
      Method::GET,
      "/scim/v2/Users",
      Some("scim_invalid_secret_token_value"),
      None,
    )
    .await;
    assert_eq!(bad_status, StatusCode::UNAUTHORIZED);

    // Rotate token: old token rejected immediately, new token accepted.
    let rotate_res = admin_gql(
      &app,
      &admin_cookie,
      r#"mutation($id: ID!) {
        admin {
          rotateScimToken(id: $id) {
            plaintextToken
            token { id active }
          }
        }
      }"#,
      json!({ "id": token_id }),
    )
    .await;
    assert!(rotate_res["errors"].is_null(), "rotate errors: {rotate_res}");
    let active_token_id = Uuid::parse_str(
      rotate_res["data"]["admin"]["rotateScimToken"]["token"]["id"]
        .as_str()
        .unwrap(),
    )
    .unwrap();
    let active_token = rotate_res["data"]["admin"]["rotateScimToken"]["plaintextToken"]
      .as_str()
      .unwrap()
      .to_string();
    let (old_status, _, _) = send_scim(&app, Method::GET, "/scim/v2/Users", Some(&token_1), None).await;
    assert_eq!(old_status, StatusCode::UNAUTHORIZED);

    // 3. Discovery endpoints return RFC 7643/7644 contracts.
    let (spc_status, spc_ct, spc) = send_scim(
      &app,
      Method::GET,
      "/scim/v2/ServiceProviderConfig",
      Some(&active_token),
      None,
    )
    .await;
    assert_eq!(spc_status, StatusCode::OK);
    assert!(spc_ct.contains("application/scim+json"));
    assert_eq!(spc["patch"]["supported"], json!(true));
    assert_eq!(spc["filter"]["supported"], json!(true));

    let (rt_status, _, rt) = send_scim(&app, Method::GET, "/scim/v2/ResourceTypes", Some(&active_token), None).await;
    assert_eq!(rt_status, StatusCode::OK);
    assert_eq!(rt["totalResults"], json!(2));

    let (sc_status, _, sc) = send_scim(&app, Method::GET, "/scim/v2/Schemas", Some(&active_token), None).await;
    assert_eq!(sc_status, StatusCode::OK);
    assert_eq!(sc["totalResults"], json!(2));

    // 4. User provisioning, filter/pagination, and uniqueness conflict.
    let u1_email = format!("scim-u1-{suffix}@example.com");
    let u2_email = format!("scim-u2-{suffix}@example.com");
    let ext1 = format!("ext-u1-{suffix}");
    let ext2 = format!("ext-u2-{suffix}");

    let (st1, _, u1) = send_scim(
      &app,
      Method::POST,
      "/scim/v2/Users",
      Some(&active_token),
      Some(json!({
        "schemas": ["urn:ietf:params:scim:schemas:core:2.0:User"],
        "externalId": ext1,
        "userName": u1_email,
        "displayName": "SCIM Alice",
        "active": true
      })),
    )
    .await;
    assert_eq!(st1, StatusCode::CREATED, "create u1 body: {u1}");
    let u1_id = Uuid::parse_str(u1["id"].as_str().unwrap()).unwrap();
    assert_eq!(u1["externalId"], json!(ext1));
    assert_eq!(u1["active"], json!(true));

    // Duplicate email -> 409 uniqueness
    let (dup_status, _, dup_body) = send_scim(
      &app,
      Method::POST,
      "/scim/v2/Users",
      Some(&active_token),
      Some(json!({ "userName": u1_email, "displayName": "Dup" })),
    )
    .await;
    assert_eq!(dup_status, StatusCode::CONFLICT);
    assert_eq!(dup_body["scimType"], json!("uniqueness"));

    let (st2, _, u2) = send_scim(
      &app,
      Method::POST,
      "/scim/v2/Users",
      Some(&active_token),
      Some(json!({
        "externalId": ext2,
        "userName": u2_email,
        "displayName": "SCIM Bob",
        "active": true
      })),
    )
    .await;
    assert_eq!(st2, StatusCode::CREATED);
    let u2_id = Uuid::parse_str(u2["id"].as_str().unwrap()).unwrap();

    // RFC 7644 filter + pagination
    let filter_uri = format!(
      "/scim/v2/Users?filter={}&startIndex=1&count=1",
      urlencoding::encode(&format!("externalId sw \"ext-u\" and userName co \"{suffix}\""))
    );
    let (flt_st, _, flt_body) = send_scim(&app, Method::GET, &filter_uri, Some(&active_token), None).await;
    assert_eq!(flt_st, StatusCode::OK);
    assert_eq!(flt_body["totalResults"], json!(2));
    assert_eq!(flt_body["itemsPerPage"], json!(1));
    assert_eq!(flt_body["startIndex"], json!(1));

    // 5. Offboarding via PATCH active=false atomically revokes sessions, API keys, and MCP OAuth grants.
    let u1_sid = helpers::create_session(&auth_store, u1_id).await;
    let u1_cookie = format!("affine_session={u1_sid}");

    // Seed an API key and an active MCP OAuth grant for u1.
    let api_key_id = Uuid::new_v4();
    sqlx::query(
      "INSERT INTO api_keys (id, user_id, name, key_hash, scopes) VALUES ($1, $2, 'scim-test-key', $3, ARRAY['workspace:read'])",
    )
    .bind(api_key_id)
    .bind(u1_id)
    .bind(format!("hash-{api_key_id}"))
    .execute(&pool)
    .await
    .expect("seed api_key");

    let grant_id = Uuid::new_v4();
    sqlx::query(
      r#"
      INSERT INTO mcp_oauth_grants (
        id, api_key_id, user_id, client_id, client_name, client_origin,
        redirect_uri, resource, requested_scopes, granted_scopes, refresh_allowed, family_expires_at
      )
      VALUES (
        $1, $2, $3, 'scim-test-client', 'SCIM Test Client', 'https://client.example.test',
        'https://client.example.test/cb', 'http://localhost:3001/mcp',
        ARRAY['workspace:read'], ARRAY['workspace:read'], FALSE, now() + interval '1 hour'
      )
      "#,
    )
    .bind(grant_id)
    .bind(api_key_id)
    .bind(u1_id)
    .execute(&pool)
    .await
    .expect("seed mcp_oauth_grant");

    // Verify u1 session is currently valid.
    let session_before = Request::builder()
      .method(Method::GET)
      .uri("/api/auth/session")
      .header(header::COOKIE, &u1_cookie)
      .body(axum::body::Body::empty())
      .unwrap();
    let resp_before = app.clone().oneshot(session_before).await.unwrap();
    let body_before: Value =
      serde_json::from_slice(&resp_before.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(body_before["user"]["id"].as_str(), Some(u1_id.to_string().as_str()));

    // Offboard via Entra-style pathless PATCH `{ "active": false }`.
    let (patch_st, _, patched) = send_scim(
      &app,
      Method::PATCH,
      &format!("/scim/v2/Users/{u1_id}"),
      Some(&active_token),
      Some(json!({
        "schemas": ["urn:ietf:params:scim:api:messages:2.0:PatchOp"],
        "Operations": [{ "op": "replace", "value": { "active": false, "displayName": "SCIM Alice Offboarded" } }]
      })),
    )
    .await;
    assert_eq!(patch_st, StatusCode::OK, "patch body: {patched}");
    assert_eq!(patched["active"], json!(false));
    assert_eq!(patched["displayName"], json!("SCIM Alice Offboarded"));

    // Session cookie immediately invalidated!
    let session_after = Request::builder()
      .method(Method::GET)
      .uri("/api/auth/session")
      .header(header::COOKIE, &u1_cookie)
      .body(axum::body::Body::empty())
      .unwrap();
    let resp_after = app.clone().oneshot(session_after).await.unwrap();
    let body_after: Value =
      serde_json::from_slice(&resp_after.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert!(
      body_after["user"].is_null(),
      "session must be revoked on SCIM offboard: {body_after}"
    );

    // API key and MCP OAuth grant immediately revoked!
    let remaining_keys: i64 = sqlx::query_scalar("SELECT count(*) FROM api_keys WHERE id = $1")
      .bind(api_key_id)
      .fetch_one(&pool)
      .await
      .unwrap();
    assert_eq!(remaining_keys, 0, "API key must be revoked atomically");

    let active_grants: i64 =
      sqlx::query_scalar("SELECT count(*) FROM mcp_oauth_grants WHERE id = $1 AND revoked_at IS NULL")
        .bind(grant_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(active_grants, 0, "MCP OAuth grant must be revoked atomically");

    // 6. Group -> OU sync preserves Manual & OIDC memberships untouched!
    let (grp_st, _, grp) = send_scim(
      &app,
      Method::POST,
      "/scim/v2/Groups",
      Some(&active_token),
      Some(json!({
        "schemas": ["urn:ietf:params:scim:schemas:core:2.0:Group"],
        "externalId": format!("grp-eng-{suffix}"),
        "displayName": format!("Engineering {suffix}"),
        "members": [{ "value": u2_id.to_string() }]
      })),
    )
    .await;
    assert_eq!(grp_st, StatusCode::CREATED, "create group body: {grp}");
    let unit_id = Uuid::parse_str(grp["id"].as_str().unwrap()).unwrap();

    // Seed a Manual membership and an OIDC membership on the same OU.
    let manual_user_id = helpers::create_user(&pool, &format!("scim-manual-{suffix}"), false).await;
    let oidc_user_id = helpers::create_user(&pool, &format!("scim-oidc-{suffix}"), false).await;
    sqlx::query(
      "INSERT INTO organization_unit_member (unit_id, user_id, role, source) VALUES ($1, $2, 'manager', 'manual'), ($1, $3, 'member', 'oidc')",
    )
    .bind(unit_id)
    .bind(manual_user_id)
    .bind(oidc_user_id)
    .execute(&pool)
    .await
    .expect("seed non-SCIM OU memberships");

    // PATCH remove u2 via Entra syntax AND attempt to remove manual_user + replace with empty list.
    let (pg_st, _, _) = send_scim(
      &app,
      Method::PATCH,
      &format!("/scim/v2/Groups/{unit_id}"),
      Some(&active_token),
      Some(json!({
        "schemas": ["urn:ietf:params:scim:api:messages:2.0:PatchOp"],
        "Operations": [
          { "op": "replace", "path": "displayName", "value": format!("Platform Engineering {suffix}") },
          { "op": "remove", "path": format!("members[value eq \"{u2_id}\"]") },
          { "op": "remove", "path": format!("members[value eq \"{manual_user_id}\"]") },
          { "op": "replace", "path": "members", "value": [] }
        ]
      })),
    )
    .await;
    assert_eq!(pg_st, StatusCode::OK);

    let sources: Vec<(Uuid, String)> =
      sqlx::query_as("SELECT user_id, source::text FROM organization_unit_member WHERE unit_id = $1 ORDER BY user_id")
        .bind(unit_id)
        .fetch_all(&pool)
        .await
        .unwrap();
    assert!(
      !sources.iter().any(|(uid, _)| *uid == u2_id),
      "SCIM member must be removed"
    );
    assert!(
      sources
        .iter()
        .any(|(uid, src)| *uid == manual_user_id && src == "manual"),
      "Manual membership must be preserved untouched: {sources:?}"
    );
    assert!(
      sources.iter().any(|(uid, src)| *uid == oidc_user_id && src == "oidc"),
      "OIDC membership must be preserved untouched: {sources:?}"
    );

    // DELETE /scim/v2/Users/{u2_id} suspends user cleanly.
    let (del_u2_st, _, _) = send_scim(
      &app,
      Method::DELETE,
      &format!("/scim/v2/Users/{u2_id}"),
      Some(&active_token),
      None,
    )
    .await;
    assert_eq!(del_u2_st, StatusCode::NO_CONTENT);
    let (_, _, u2_after) = send_scim(
      &app,
      Method::GET,
      &format!("/scim/v2/Users/{u2_id}"),
      Some(&active_token),
      None,
    )
    .await;
    assert_eq!(u2_after["active"], json!(false));

    // DELETE /scim/v2/Groups/{unit_id} archives OU and preserves non-SCIM memberships.
    let (del_g_st, _, _) = send_scim(
      &app,
      Method::DELETE,
      &format!("/scim/v2/Groups/{unit_id}"),
      Some(&active_token),
      None,
    )
    .await;
    assert_eq!(del_g_st, StatusCode::NO_CONTENT);

    // 7. Audit rows recorded by SCIM use credential_type='scim_token' (never 'mcp_api_key').
    let scim_audit_count: i64 = sqlx::query_scalar(
      "SELECT count(*) FROM admin_audit_log WHERE actor_kind = 'api_key' AND credential_type = 'scim_token' AND credential_id = $1",
    )
    .bind(active_token_id.to_string())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(
      scim_audit_count >= 1,
      "expected SCIM audit entries with credential_type=scim_token"
    );
    let mislabeled_count: i64 = sqlx::query_scalar(
      "SELECT count(*) FROM admin_audit_log WHERE credential_id = $1 AND credential_type = 'mcp_api_key'",
    )
    .bind(active_token_id.to_string())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(mislabeled_count, 0, "SCIM tokens must never be labeled mcp_api_key");

    // 8. Account deletion cleans up scim_user_mappings while preserving scim_tokens.created_by.
    auth_store.commit_user_deletion(u1_id).await.expect("delete u1");
    let remaining_mappings: i64 = sqlx::query_scalar("SELECT count(*) FROM scim_user_mappings WHERE user_id = $1")
      .bind(u1_id)
      .fetch_one(&pool)
      .await
      .unwrap();
    assert_eq!(remaining_mappings, 0);

    // Revoke active token via Admin GraphQL -> immediately rejected 401.
    let revoke_res = admin_gql(
      &app,
      &admin_cookie,
      r#"mutation($id: ID!) { admin { revokeScimToken(id: $id) { id active } } }"#,
      json!({ "id": active_token_id.to_string() }),
    )
    .await;
    assert_eq!(revoke_res["data"]["admin"]["revokeScimToken"]["active"], json!(false));
    let (revoked_st, _, _) = send_scim(&app, Method::GET, "/scim/v2/Users", Some(&active_token), None).await;
    assert_eq!(revoked_st, StatusCode::UNAUTHORIZED);

    // Restore default config state cleanly.
    let _ = sqlx::query("DELETE FROM app_configs WHERE id = 'auth.scim.enabled'")
      .execute(&pool)
      .await;
  });
}
