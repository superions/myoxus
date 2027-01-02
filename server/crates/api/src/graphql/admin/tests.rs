// SPDX-License-Identifier: AGPL-3.0-or-later
//! Unit tests for admin GraphQL CA authorization and OIDC diagnostics.

use std::sync::Arc;

use crate::config::OAuthCustomProviderConfig;
use serde_json::json;

use super::helpers::{apply_oidc_claim_sample, fetch_oidc_test_json, parse_safe_oidc_test_url};
use super::*;

#[tokio::test]
async fn ca_administration_authenticates_before_touching_bootstrap_or_uploads() {
  let config = yaml_serde::from_str(
    r#"
server: {port: 3001, host: "127.0.0.1", origin: "http://localhost:3001", session_ttl: 3600, session_ttr: 3600}
database: {url: "postgres://localhost/test"}
redis: {enabled: false, url: null, namespace: "myoxus"}
mail: {sender: "noreply@test.local", smtp_port: 587}
storage: {backend: "local", root: "./test-storage"}
oauth: {google_client_id: null, google_client_secret: null, github_client_id: null, github_client_secret: null}
"#,
  )
  .expect("in-memory config");
  let schema = async_graphql::Schema::build(
    AdminRoot::default(),
    AdminRoot::default(),
    async_graphql::EmptySubscription,
  )
  .data(Arc::new(crate::state::ApiState::new(config)))
  .data(axum::http::HeaderMap::new())
  .finish();
  let mut upload = async_graphql::Request::new("mutation($file: Upload!){adminApplyCaBundle(file:$file){path}}")
    .variables(async_graphql::Variables::from_json(json!({"file": null})));
  upload.set_upload(
    "variables.file",
    async_graphql::UploadValue {
      filename: "invalid.pem".into(),
      content_type: None,
      content: tempfile::tempfile().expect("isolated upload"),
    },
  );
  for request in [
    async_graphql::Request::new("{adminCaBundleStatus{path}}"),
    async_graphql::Request::new("mutation{adminRestoreCaBundle{path}}"),
    async_graphql::Request::new("mutation{adminRemoveCaBundle{path}}"),
    upload,
  ] {
    let response = schema.execute(request).await;
    assert_eq!(response.errors.len(), 1);
    assert_eq!(
      response.errors[0]
        .extensions
        .as_ref()
        .and_then(|extensions| extensions.get("code")),
      Some(&async_graphql::Value::from("UNAUTHORIZED"))
    );
  }
}

fn oidc_test_config() -> OAuthCustomProviderConfig {
  serde_json::from_value(json!({
    "clientId": "client",
    "clientSecret": "secret",
    "authUrl": "https://issuer.example.test/auth",
    "tokenUrl": "https://issuer.example.test/token",
    "userinfoUrl": "https://issuer.example.test/userinfo",
    "claims": { "groups": "realm.groups" },
    "groupMapping": {
      "enabled": true,
      "defaultRole": "member",
      "mappings": [
        { "providerGroup": "finance", "targetUnitId": "unit-finance" },
        { "providerGroup": "engineering", "targetUnitId": "unit-engineering" }
      ]
    }
  }))
  .expect("valid OIDC test config")
}

#[test]
fn oidc_diagnostic_url_guard_allows_https_and_localhost_only() {
  assert!(parse_safe_oidc_test_url("https://issuer.example.test/.well-known/openid-configuration").is_ok());
  assert!(parse_safe_oidc_test_url("http://localhost:9000/.well-known/openid-configuration").is_ok());
  assert!(parse_safe_oidc_test_url("http://127.0.0.1:9000/.well-known/openid-configuration").is_ok());
  assert!(parse_safe_oidc_test_url("http://issuer.example.test/.well-known/openid-configuration").is_err());
  assert!(parse_safe_oidc_test_url("file:///etc/passwd").is_err());
  let error = parse_safe_oidc_test_url("https://operator:credential-marker@issuer.test/?code=code-marker")
    .expect_err("URL credentials rejected");
  assert!(!error.contains("credential-marker"));
  assert!(!error.contains("code-marker"));
}

#[tokio::test]
async fn oidc_diagnostics_keep_phases_and_snapshot_but_never_echo_provider_secrets() {
  use tokio::io::{AsyncReadExt, AsyncWriteExt};
  use tracing::instrument::WithSubscriber;

  let log = tempfile::NamedTempFile::new().expect("temporary log capture");
  let writer = log.reopen().expect("log writer");
  let subscriber = tracing_subscriber::fmt()
    .with_ansi(false)
    .without_time()
    .with_max_level(tracing::Level::WARN)
    .with_writer(move || writer.try_clone().expect("clone log writer"))
    .finish();
  async {
      for (status, body, phase, expected) in [
        ("401 Unauthorized", "token-marker cookie-marker credential-marker", "oidc_discovery", "http_rejected"),
        ("200 OK", "not-json PEM-marker token-marker", "oidc_jwks", "invalid_response"),
      ] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("fixture listener");
        let address = listener.local_addr().expect("fixture address");
        let server = tokio::spawn(async move {
          let (mut stream, _) = listener.accept().await.expect("fixture connection");
          let mut request = [0u8; 4096];
          assert!(stream.read(&mut request).await.expect("fixture request") > 0);
          let response = format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
          stream.write_all(response.as_bytes()).await.expect("fixture response");
        });
        let client = myoxus_infrastructure::tls::build_http_client(reqwest::Client::builder().timeout(std::time::Duration::from_secs(2)), None).expect("diagnostic client");
        let error = fetch_oidc_test_json(&client, &format!("http://{address}/?code=code-marker&token=token-marker"), phase, "snapshot-fixture").await.expect_err("provider failure");
        assert!(error.contains(phase));
        assert!(error.contains(expected));
        for secret in ["token-marker", "cookie-marker", "credential-marker", "PEM-marker", "code-marker"] {
          assert!(!error.contains(secret), "public error leaked fixture secret");
        }
        server.await.expect("fixture complete");
      }
    }.with_subscriber(subscriber).await;
  let logs = std::fs::read_to_string(log.path()).expect("captured logs");
  assert!(logs.contains("snapshot-fixture"));
  assert!(logs.contains("oidc_discovery"));
  assert!(logs.contains("oidc_jwks"));
  for secret in [
    "token-marker",
    "cookie-marker",
    "credential-marker",
    "PEM-marker",
    "code-marker",
  ] {
    assert!(!logs.contains(secret), "log leaked fixture secret");
  }
}

#[test]
fn oidc_diagnostic_sample_counts_groups_without_returning_raw_claims() {
  let config = oidc_test_config();
  let mut result = AdminOidcProviderTestResult {
    discovery_ok: true,
    jwks_ok: true,
    issuer: Some("https://issuer.example.test".to_string()),
    authorization_endpoint_present: true,
    token_endpoint_present: true,
    userinfo_endpoint_present: true,
    jwks_key_count: 1,
    groups_claim_present: false,
    groups_count: 0,
    mapped_groups_count: 0,
    unknown_groups_count: 0,
    warnings: Vec::new(),
  };

  apply_oidc_claim_sample(
    &mut result,
    &config,
    &json!({ "realm": { "groups": ["finance", "unknown", "engineering"] } }),
  );

  assert!(result.groups_claim_present);
  assert_eq!(result.groups_count, 3);
  assert_eq!(result.mapped_groups_count, 2);
  assert_eq!(result.unknown_groups_count, 1);
  assert!(result.warnings.is_empty());
}
