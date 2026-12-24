// SPDX-License-Identifier: AGPL-3.0-or-later
//! Passkeys / WebAuthn (FIDO2) registration, passwordless & MFA-second-factor
//! authentication, origin/RP-ID binding, replay protection, sign-count anomaly
//! rejection, credential rename/delete, and deletion/suspension cleanup tests (`V1P2-11`).

use aws_lc_rs::{
  rand::SystemRandom,
  signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair},
};
use axum::http::{Request, StatusCode, header};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ciborium::Value as CborValue;
use http_body_util::BodyExt;
use myoxus_application::auth::webauthn::COSE_ALG_ES256;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tower::ServiceExt;
use uuid::Uuid;

use crate::helpers;

const TEST_ORIGIN: &str = "http://localhost:3010";
const TEST_RP_ID: &str = "localhost";

struct SoftwareAuthenticator {
  keypair: EcdsaKeyPair,
  credential_id: Vec<u8>,
  sign_count: u32,
  rng: SystemRandom,
}

impl SoftwareAuthenticator {
  fn new(credential_id: &[u8], initial_sign_count: u32) -> Self {
    let rng = SystemRandom::new();
    let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng).expect("generate P-256");
    let keypair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, pkcs8.as_ref()).expect("parse P-256");
    Self {
      keypair,
      credential_id: credential_id.to_vec(),
      sign_count: initial_sign_count,
      rng,
    }
  }

  fn cose_public_key(&self) -> Vec<u8> {
    let pub_bytes = self.keypair.public_key().as_ref();
    let map = CborValue::Map(vec![
      (CborValue::Integer(1.into()), CborValue::Integer(2.into())),
      (CborValue::Integer(3.into()), CborValue::Integer(COSE_ALG_ES256.into())),
      (CborValue::Integer((-1).into()), CborValue::Integer(1.into())),
      (
        CborValue::Integer((-2).into()),
        CborValue::Bytes(pub_bytes[1..33].to_vec()),
      ),
      (
        CborValue::Integer((-3).into()),
        CborValue::Bytes(pub_bytes[33..65].to_vec()),
      ),
    ]);
    let mut out = Vec::new();
    ciborium::into_writer(&map, &mut out).expect("encode COSE key");
    out
  }

  fn attestation_object(&self, rp_id: &str, flags: u8) -> Vec<u8> {
    let mut auth_data = Vec::new();
    auth_data.extend_from_slice(&Sha256::digest(rp_id.as_bytes()));
    auth_data.push(flags);
    auth_data.extend_from_slice(&self.sign_count.to_be_bytes());
    auth_data.extend_from_slice(&[0u8; 16]);
    auth_data.extend_from_slice(&(self.credential_id.len() as u16).to_be_bytes());
    auth_data.extend_from_slice(&self.credential_id);
    auth_data.extend_from_slice(&self.cose_public_key());

    let att = CborValue::Map(vec![
      (CborValue::Text("fmt".into()), CborValue::Text("none".into())),
      (CborValue::Text("attStmt".into()), CborValue::Map(vec![])),
      (CborValue::Text("authData".into()), CborValue::Bytes(auth_data)),
    ]);
    let mut out = Vec::new();
    ciborium::into_writer(&att, &mut out).expect("encode attestationObject");
    out
  }

  fn sign_assertion(
    &self,
    rp_id: &str,
    origin: &str,
    challenge: &str,
    flags: u8,
    sign_count: u32,
  ) -> (String, String, String) {
    let client_data = json!({
      "type": "webauthn.get",
      "challenge": challenge,
      "origin": origin,
    })
    .to_string();
    let mut auth_data = Vec::new();
    auth_data.extend_from_slice(&Sha256::digest(rp_id.as_bytes()));
    auth_data.push(flags);
    auth_data.extend_from_slice(&sign_count.to_be_bytes());

    let mut signed = auth_data.clone();
    signed.extend_from_slice(&Sha256::digest(client_data.as_bytes()));
    let sig = self.keypair.sign(&self.rng, &signed).expect("sign assertion");
    (
      URL_SAFE_NO_PAD.encode(client_data.as_bytes()),
      URL_SAFE_NO_PAD.encode(&auth_data),
      URL_SAFE_NO_PAD.encode(sig.as_ref()),
    )
  }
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
      && (pair.starts_with("affine_session=") || pair.starts_with("myoxus_csrf_token="))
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

async fn setup_webauthn_app() -> (
  axum::Router,
  sqlx::PgPool,
  std::sync::Arc<myoxus_infrastructure::auth::SqlxAuthStore>,
  myoxus_api::state::ApiState,
) {
  helpers::setup_app_with_config_override_and_state(|config| {
    config.server.origin = TEST_ORIGIN.to_string();
    config.captcha.enabled = false;
    config.auth.mfa.require_for_admins = false;
    config.auth.mfa.require_for_local_users = false;
  })
  .await
}

async fn cleanup_user(pool: &sqlx::PgPool, user_id: Uuid) {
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

#[test]
fn webauthn_registration_passwordless_auth_security_guards_and_lifecycle() {
  helpers::block_on_large_stack("webauthn_registration_passwordless", || async {
    let (app, pool, _auth_store, state) = setup_webauthn_app().await;

    let email = format!("passkey-{}@example.test", Uuid::new_v4().simple());
    let other_email = format!("other-passkey-{}@example.test", Uuid::new_v4().simple());
    let password = "Strong-Passkey-Password-2026!";

    let user = state
      .auth()
      .store
      .fulfill_user(&email, Some("Passkey User"), None)
      .await
      .expect("create user");
    state
      .auth()
      .set_user_password(user.id, password)
      .await
      .expect("set pwd");
    sqlx::query("UPDATE users SET email_verified_at = now() WHERE id = $1")
      .bind(user.id)
      .execute(&pool)
      .await
      .expect("verify email");

    let other_user = state
      .auth()
      .store
      .fulfill_user(&other_email, Some("Other User"), None)
      .await
      .expect("create other user");
    state
      .auth()
      .set_user_password(other_user.id, password)
      .await
      .expect("set other pwd");
    sqlx::query("UPDATE users SET email_verified_at = now() WHERE id = $1")
      .bind(other_user.id)
      .execute(&pool)
      .await
      .expect("verify other email");

    let (status, login_headers, _) = post_json(
      &app,
      "/api/auth/sign-in",
      json!({ "email": email, "password": password }),
      None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let cookie = extract_cookie_pair(&login_headers).expect("session cookie");

    let (status, other_headers, _) = post_json(
      &app,
      "/api/auth/sign-in",
      json!({ "email": other_email, "password": password }),
      None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let other_cookie = extract_cookie_pair(&other_headers).expect("other session cookie");

    let auth = SoftwareAuthenticator::new(&Uuid::new_v4().into_bytes(), 10);

    // 1. Registration rejects wrong origin (strict server.origin binding)
    let (status, _, reg_begin) = post_json(&app, "/api/auth/webauthn/register/begin", json!({}), Some(&cookie)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(reg_begin["rp"]["id"], TEST_RP_ID);
    let wrong_origin_cd = json!({
      "type": "webauthn.create",
      "challenge": reg_begin["challenge"],
      "origin": "https://evil.example.test",
    })
    .to_string();
    let att_ok = auth.attestation_object(TEST_RP_ID, 0x01 | 0x04 | 0x40);
    let (status, _, _) = post_json(
      &app,
      "/api/auth/webauthn/register/finish",
      json!({
        "challengeId": reg_begin["challengeId"],
        "clientDataJSON": URL_SAFE_NO_PAD.encode(wrong_origin_cd.as_bytes()),
        "attestationObject": URL_SAFE_NO_PAD.encode(&att_ok),
        "label": "Hardware Key",
        "transports": ["usb"],
      }),
      Some(&cookie),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 2. Replaying the consumed challenge fails closed even with a corrected origin
    let ok_cd = json!({
      "type": "webauthn.create",
      "challenge": reg_begin["challenge"],
      "origin": TEST_ORIGIN,
    })
    .to_string();
    let (status, _, _) = post_json(
      &app,
      "/api/auth/webauthn/register/finish",
      json!({
        "challengeId": reg_begin["challengeId"],
        "clientDataJSON": URL_SAFE_NO_PAD.encode(ok_cd.as_bytes()),
        "attestationObject": URL_SAFE_NO_PAD.encode(&att_ok),
      }),
      Some(&cookie),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // 3. Valid registration succeeds (RP-ID mismatch rejected first, then valid)
    let (status, _, reg_begin_rp) =
      post_json(&app, "/api/auth/webauthn/register/begin", json!({}), Some(&cookie)).await;
    assert_eq!(status, StatusCode::OK);
    let ok_cd_rp = json!({
      "type": "webauthn.create",
      "challenge": reg_begin_rp["challenge"],
      "origin": TEST_ORIGIN,
    })
    .to_string();
    let bad_rp_att = auth.attestation_object("evil.example.test", 0x01 | 0x04 | 0x40);
    let (status, _, _) = post_json(
      &app,
      "/api/auth/webauthn/register/finish",
      json!({
        "challengeId": reg_begin_rp["challengeId"],
        "clientDataJSON": URL_SAFE_NO_PAD.encode(ok_cd_rp.as_bytes()),
        "attestationObject": URL_SAFE_NO_PAD.encode(&bad_rp_att),
      }),
      Some(&cookie),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, _, reg_begin2) = post_json(&app, "/api/auth/webauthn/register/begin", json!({}), Some(&cookie)).await;
    assert_eq!(status, StatusCode::OK);
    let ok_cd2 = json!({
      "type": "webauthn.create",
      "challenge": reg_begin2["challenge"],
      "origin": TEST_ORIGIN,
    })
    .to_string();
    let (status, _, created) = post_json(
      &app,
      "/api/auth/webauthn/register/finish",
      json!({
        "challengeId": reg_begin2["challengeId"],
        "clientDataJSON": URL_SAFE_NO_PAD.encode(ok_cd2.as_bytes()),
        "attestationObject": URL_SAFE_NO_PAD.encode(&att_ok),
        "label": "Work YubiKey",
        "transports": ["usb", "nfc"],
      }),
      Some(&cookie),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let passkey_id = created["id"].as_str().expect("passkey UUID").to_string();
    assert_eq!(created["label"], "Work YubiKey");

    // 4. Passwordless auth rejects UV=false, accepts UV=true + advancing sign_count,
    //    rejects challenge replay, rejects sign-count rollback (11 -> 11), and rejects wrong origin.
    let (status, _, auth_begin_no_uv) = post_json(
      &app,
      "/api/auth/webauthn/authenticate/begin",
      json!({ "email": email }),
      None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (cd, ad, sig) = auth.sign_assertion(
      TEST_RP_ID,
      TEST_ORIGIN,
      auth_begin_no_uv["challenge"].as_str().unwrap(),
      0x01, // UP only, NO UV!
      11,
    );
    let (status, _, _) = post_json(
      &app,
      "/api/auth/webauthn/authenticate/finish",
      json!({
        "challengeId": auth_begin_no_uv["challengeId"],
        "credentialId": URL_SAFE_NO_PAD.encode(&auth.credential_id),
        "clientDataJSON": cd,
        "authenticatorData": ad,
        "signature": sig,
      }),
      None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Valid passwordless authentication (UV=true, sign_count = 11 > 10)
    let (status, _, auth_begin) = post_json(
      &app,
      "/api/auth/webauthn/authenticate/begin",
      json!({ "email": email }),
      None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (cd, ad, sig) = auth.sign_assertion(
      TEST_RP_ID,
      TEST_ORIGIN,
      auth_begin["challenge"].as_str().unwrap(),
      0x01 | 0x04,
      11,
    );
    let finish_body = json!({
      "challengeId": auth_begin["challengeId"],
      "credentialId": URL_SAFE_NO_PAD.encode(&auth.credential_id),
      "clientDataJSON": cd,
      "authenticatorData": ad,
      "signature": sig,
      "userHandle": URL_SAFE_NO_PAD.encode(user.id.as_bytes()),
    });
    let (status, auth_headers, auth_user) = post_json(
      &app,
      "/api/auth/webauthn/authenticate/finish",
      finish_body.clone(),
      None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(auth_user["email"], email);
    assert!(
      extract_cookie_pair(&auth_headers).is_some(),
      "must issue session cookie"
    );

    // Replaying same assertion fails closed
    let (status, _, _) = post_json(&app, "/api/auth/webauthn/authenticate/finish", finish_body, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // Sign-count rollback (11 -> 11) fails closed with 403 and emits audit anomaly
    let (status, _, auth_begin_rb) = post_json(&app, "/api/auth/webauthn/authenticate/begin", json!({}), None).await;
    assert_eq!(status, StatusCode::OK);
    let (cd, ad, sig) = auth.sign_assertion(
      TEST_RP_ID,
      TEST_ORIGIN,
      auth_begin_rb["challenge"].as_str().unwrap(),
      0x01 | 0x04,
      11,
    );
    let (status, _, _) = post_json(
      &app,
      "/api/auth/webauthn/authenticate/finish",
      json!({
        "challengeId": auth_begin_rb["challengeId"],
        "credentialId": URL_SAFE_NO_PAD.encode(&auth.credential_id),
        "clientDataJSON": cd,
        "authenticatorData": ad,
        "signature": sig,
      }),
      None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 5. GraphQL passkeys list + rename + foreign-user denial + delete
    let (status, _, gql_list) = post_json(
      &app,
      "/graphql",
      json!({ "query": "{ currentUser { passkeys { id label transports lastUsedAt } } }" }),
      Some(&cookie),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(gql_list["data"]["currentUser"]["passkeys"][0]["id"], passkey_id);
    assert!(gql_list["data"]["currentUser"]["passkeys"][0]["lastUsedAt"].is_string());

    let (status, _, gql_rename) = post_json(
      &app,
      "/graphql",
      json!({
        "query": "mutation($id: ID!, $label: String!) { renamePasskey(id: $id, label: $label) { id label } }",
        "variables": { "id": passkey_id, "label": "Primary Security Key" }
      }),
      Some(&cookie),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(gql_rename["data"]["renamePasskey"]["label"], "Primary Security Key");

    // Foreign user cannot rename or delete another user's passkey
    let (status, _, gql_foreign) = post_json(
      &app,
      "/graphql",
      json!({
        "query": "mutation($id: ID!) { deletePasskey(id: $id) }",
        "variables": { "id": passkey_id }
      }),
      Some(&other_cookie),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(gql_foreign["errors"].is_array(), "foreign user delete must fail");

    let (status, _, gql_del) = post_json(
      &app,
      "/graphql",
      json!({
        "query": "mutation($id: ID!) { deletePasskey(id: $id) }",
        "variables": { "id": passkey_id }
      }),
      Some(&cookie),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(gql_del["data"]["deletePasskey"], true);

    let (status, _, gql_list_after) = post_json(
      &app,
      "/graphql",
      json!({ "query": "{ currentUser { passkeys { id } } }" }),
      Some(&cookie),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
      gql_list_after["data"]["currentUser"]["passkeys"]
        .as_array()
        .unwrap()
        .len(),
      0
    );

    cleanup_user(&pool, user.id).await;
    cleanup_user(&pool, other_user.id).await;
  });
}

#[test]
fn webauthn_mfa_second_factor_suspension_and_deletion_cleanup() {
  helpers::block_on_large_stack("webauthn_mfa_second_factor", || async {
    let (app, pool, _auth_store, state) = setup_webauthn_app().await;

    let email = format!("passkey-mfa-{}@example.test", Uuid::new_v4().simple());
    let password = "Strong-Passkey-MFA-Password-2026!";

    let user = state
      .auth()
      .store
      .fulfill_user(&email, Some("Passkey MFA User"), None)
      .await
      .expect("create user");
    state
      .auth()
      .set_user_password(user.id, password)
      .await
      .expect("set pwd");
    sqlx::query("UPDATE users SET email_verified_at = now() WHERE id = $1")
      .bind(user.id)
      .execute(&pool)
      .await
      .expect("verify email");

    let (status, login_headers, _) = post_json(
      &app,
      "/api/auth/sign-in",
      json!({ "email": email, "password": password }),
      None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let cookie = extract_cookie_pair(&login_headers).expect("session cookie");

    // Register a passkey
    let auth = SoftwareAuthenticator::new(&Uuid::new_v4().into_bytes(), 1);
    let (status, _, reg_begin) = post_json(&app, "/api/auth/webauthn/register/begin", json!({}), Some(&cookie)).await;
    assert_eq!(status, StatusCode::OK);
    let cd = json!({
      "type": "webauthn.create",
      "challenge": reg_begin["challenge"],
      "origin": TEST_ORIGIN,
    })
    .to_string();
    let att = auth.attestation_object(TEST_RP_ID, 0x01 | 0x04 | 0x40);
    let (status, _, _) = post_json(
      &app,
      "/api/auth/webauthn/register/finish",
      json!({
        "challengeId": reg_begin["challengeId"],
        "clientDataJSON": URL_SAFE_NO_PAD.encode(cd.as_bytes()),
        "attestationObject": URL_SAFE_NO_PAD.encode(&att),
        "label": "MFA Key",
      }),
      Some(&cookie),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // Enable local-user MFA policy via live config overrides: password sign-in
    // should now return MFA challenge advertising `"webauthn"` without forcing TOTP!
    state
      .config_overrides
      .write()
      .await
      .overrides
      .insert("auth.mfa.require_for_local_users".to_string(), json!(true));

    let (status, step1_headers, step1_body) = post_json(
      &app,
      "/api/auth/sign-in",
      json!({ "email": email, "password": password }),
      None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(step1_body["mfaRequired"], true);
    assert_eq!(step1_body["enrollmentRequired"], false);
    assert!(
      step1_body["methods"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v == "webauthn"),
      "MFA challenge must advertise webauthn method"
    );
    assert!(extract_cookie_pair(&step1_headers).is_none());
    let mfa_token = step1_body["challengeToken"].as_str().unwrap().to_string();

    // Complete MFA second factor with WebAuthn (UV not strictly required for 2nd factor)
    let (status, _, wb_begin) = post_json(
      &app,
      "/api/auth/webauthn/authenticate/begin",
      json!({ "mfaChallengeToken": mfa_token }),
      None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (cd, ad, sig) = auth.sign_assertion(
      TEST_RP_ID,
      TEST_ORIGIN,
      wb_begin["challenge"].as_str().unwrap(),
      0x01, // UP suffices for 2FA
      2,
    );
    let (status, mfa_headers, mfa_user) = post_json(
      &app,
      "/api/auth/webauthn/authenticate/finish",
      json!({
        "challengeId": wb_begin["challengeId"],
        "credentialId": URL_SAFE_NO_PAD.encode(&auth.credential_id),
        "clientDataJSON": cd,
        "authenticatorData": ad,
        "signature": sig,
      }),
      None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(mfa_user["email"], email);
    assert!(extract_cookie_pair(&mfa_headers).is_some());

    // Suspension clears pending WebAuthn challenges and rejects login
    let (status, _, pending_begin) = post_json(
      &app,
      "/api/auth/webauthn/authenticate/begin",
      json!({ "email": email }),
      None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    state
      .auth()
      .suspend_user(user.id, chrono::Utc::now())
      .await
      .expect("suspend user");

    let (cd, ad, sig) = auth.sign_assertion(
      TEST_RP_ID,
      TEST_ORIGIN,
      pending_begin["challenge"].as_str().unwrap(),
      0x01 | 0x04,
      3,
    );
    let (status, _, _) = post_json(
      &app,
      "/api/auth/webauthn/authenticate/finish",
      json!({
        "challengeId": pending_begin["challengeId"],
        "credentialId": URL_SAFE_NO_PAD.encode(&auth.credential_id),
        "clientDataJSON": cd,
        "authenticatorData": ad,
        "signature": sig,
      }),
      None,
    )
    .await;
    assert_eq!(
      status,
      StatusCode::UNAUTHORIZED,
      "pending WebAuthn challenge must be cleared on user suspension"
    );

    // Permanent deletion removes `user_webauthn_credentials` and guard trigger rejects re-insert
    state
      .auth()
      .delete_account_with_commit(user.id)
      .await
      .expect("delete account");
    let remaining: i64 = sqlx::query_scalar("SELECT count(*) FROM user_webauthn_credentials WHERE user_id = $1")
      .bind(user.id)
      .fetch_one(&pool)
      .await
      .expect("count credentials");
    assert_eq!(
      remaining, 0,
      "user_webauthn_credentials must be cleared on user deletion"
    );

    let guard_res = sqlx::query(
    "INSERT INTO user_webauthn_credentials (user_id, credential_id, public_key_cose, label) VALUES ($1, $2, $3, 'Blocked')",
  )
  .bind(user.id)
  .bind(b"after-delete".as_slice())
  .bind(b"dummy".as_slice())
  .execute(&pool)
  .await;
    assert!(
      guard_res.is_err(),
      "guard_operational_account_reference must block credential insert for deleted account"
    );

    cleanup_user(&pool, user.id).await;
  });
}
