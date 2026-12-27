// SPDX-License-Identifier: AGPL-3.0-or-later
//! SAML 2.0 SP end-to-end integration tests (`V1P2-08`).
//!
//! Generates fresh ephemeral ECDSA P-256 X.509 IdP/SP keypairs at runtime
//! (zero hardcoded private keys in repository source) and exercises the real
//! Axum HTTP routes (`/api/auth/saml/{metadata,login,acs}`), protocol-agnostic
//! MCP OAuth SSO resume, Admin GraphQL SAML metadata import & diagnostics,
//! PostgreSQL `connected_accounts` / `organization_unit_member` / audit tables,
//! and Redis single-use AuthnRequest & Assertion-ID replay caches.

use std::io::Read;
use std::sync::Arc;

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair};
use axum::http::{Request, StatusCode, header};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64_STANDARD};
use bergshamra_dsig::DsigContext;
use bergshamra_keys::{KeysManager, loader as key_loader};
use chrono::{Duration, Utc};
use flate2::read::DeflateDecoder;
use http_body_util::BodyExt;
use myoxus_application::mcp_oauth::{CimdClientResolver, McpOAuthError, VerifiedCimdClient};
use myoxus_contracts::oauth_config::{OAuthGroupMappingRuleConfig, OAuthMissingGroupsPolicy, OAuthUnknownGroupsPolicy};
use myoxus_contracts::saml_config::{SamlConfig, SamlGroupMappingConfig};
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

use crate::helpers;

const TEST_ORIGIN: &str = "http://localhost:3010";
const TEST_SP_ENTITY_ID: &str = "http://localhost:3010/api/auth/saml/metadata";
const TEST_ACS_URL: &str = "http://localhost:3010/api/auth/saml/acs";
const TEST_IDP_ENTITY_ID: &str = "https://idp.example.test/saml";
const TEST_IDP_SSO_URL: &str = "https://idp.example.test/saml/sso";

/// Ephemeral ECDSA P-256 test keypair + self-signed X.509v3 certificate generated
/// in memory so zero private key literals are stored in version control.
#[derive(Clone)]
struct EphemeralIdpCert {
  pkcs8_pem: String,
  cert_pem: String,
  cert_b64_der: String,
}

impl EphemeralIdpCert {
  fn generate(cn: &str) -> Self {
    let rng = SystemRandom::new();
    let pkcs8_doc = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng)
      .expect("generate ephemeral ECDSA P-256 PKCS#8");
    let keypair =
      EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, pkcs8_doc.as_ref()).expect("parse generated ECDSA");

    let cert_der = build_self_signed_p256_cert_der(&keypair, cn, &rng);
    let cert_b64_der = BASE64_STANDARD.encode(&cert_der);
    let cert_pem = wrap_pem("CERTIFICATE", &cert_b64_der);
    let pkcs8_pem = wrap_pem("PRIVATE KEY", &BASE64_STANDARD.encode(pkcs8_doc.as_ref()));

    Self {
      pkcs8_pem,
      cert_pem,
      cert_b64_der,
    }
  }

  fn signing_context(&self) -> DsigContext {
    let key = key_loader::load_pem_auto(self.pkcs8_pem.as_bytes(), None).expect("load ephemeral signing key");
    let mut km = KeysManager::new();
    km.add_key(key);
    DsigContext::new(km)
  }

  fn sign_enveloped_xml(&self, xml_with_template: &str) -> String {
    let ctx = self.signing_context();
    bergshamra_dsig::sign::sign(&ctx, xml_with_template).expect("sign SAML XML with ephemeral ECDSA key")
  }
}

fn wrap_pem(label: &str, b64: &str) -> String {
  let mut out = format!("-----BEGIN {label}-----\n");
  for chunk in b64.as_bytes().chunks(64) {
    out.push_str(std::str::from_utf8(chunk).expect("ascii b64"));
    out.push('\n');
  }
  out.push_str(&format!("-----END {label}-----"));
  out
}

fn der_len(len: usize) -> Vec<u8> {
  if len < 0x80 {
    vec![len as u8]
  } else if len <= 0xFF {
    vec![0x81, len as u8]
  } else {
    vec![0x82, (len >> 8) as u8, (len & 0xFF) as u8]
  }
}

fn der_tlv(tag: u8, content: &[u8]) -> Vec<u8> {
  let mut out = Vec::with_capacity(1 + 3 + content.len());
  out.push(tag);
  out.extend_from_slice(&der_len(content.len()));
  out.extend_from_slice(content);
  out
}

fn der_seq(items: &[Vec<u8>]) -> Vec<u8> {
  let mut body = Vec::new();
  for item in items {
    body.extend_from_slice(item);
  }
  der_tlv(0x30, &body)
}

fn der_bit_string(bytes: &[u8]) -> Vec<u8> {
  let mut content = Vec::with_capacity(1 + bytes.len());
  content.push(0x00);
  content.extend_from_slice(bytes);
  der_tlv(0x03, &content)
}

fn der_cn_name(cn: &str) -> Vec<u8> {
  let oid_cn = der_tlv(0x06, &[0x55, 0x04, 0x03]); // 2.5.4.3
  let utf8_cn = der_tlv(0x0C, cn.as_bytes());
  let atv = der_seq(&[oid_cn, utf8_cn]);
  let rdn = der_tlv(0x31, &atv);
  der_seq(&[rdn])
}

fn build_self_signed_p256_cert_der(keypair: &EcdsaKeyPair, cn: &str, rng: &SystemRandom) -> Vec<u8> {
  // ecdsa-with-SHA256: 1.2.840.10045.4.3.2
  let sig_alg = der_seq(&[der_tlv(0x06, &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x04, 0x03, 0x02])]);
  // Version v3: [0] EXPLICIT INTEGER 2
  let version = der_tlv(0xA0, &der_tlv(0x02, &[0x02]));
  let serial = der_tlv(0x02, &[0x01, 0x42]);
  let name = der_cn_name(cn);
  let validity = der_seq(&[
    der_tlv(0x17, b"250101000000Z"), // UTCTime 2025-01-01
    der_tlv(0x17, b"350101000000Z"), // UTCTime 2035-01-01
  ]);
  // SPKI: id-ecPublicKey (1.2.840.10045.2.1) + prime256v1 (1.2.840.10045.3.1.7)
  let ec_alg = der_seq(&[
    der_tlv(0x06, &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x02, 0x01]),
    der_tlv(0x06, &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x03, 0x01, 0x07]),
  ]);
  let spki = der_seq(&[ec_alg, der_bit_string(keypair.public_key().as_ref())]);

  let tbs = der_seq(&[version, serial, sig_alg.clone(), name.clone(), validity, name, spki]);
  let sig = keypair.sign(rng, &tbs).expect("sign ephemeral X.509 TBS");
  der_seq(&[tbs, sig_alg, der_bit_string(sig.as_ref())])
}

fn dsig_template_for_id(ref_id: &str) -> String {
  format!(
    r##"<ds:Signature xmlns:ds="http://www.w3.org/2000/09/xmldsig#"><ds:SignedInfo><ds:CanonicalizationMethod Algorithm="http://www.w3.org/2001/10/xml-exc-c14n#"/><ds:SignatureMethod Algorithm="http://www.w3.org/2001/04/xmldsig-more#ecdsa-sha256"/><ds:Reference URI="#{ref_id}"><ds:Transforms><ds:Transform Algorithm="http://www.w3.org/2000/09/xmldsig#enveloped-signature"/><ds:Transform Algorithm="http://www.w3.org/2001/10/xml-exc-c14n#"/></ds:Transforms><ds:DigestMethod Algorithm="http://www.w3.org/2001/04/xmlenc#sha256"/><ds:DigestValue></ds:DigestValue></ds:Reference></ds:SignedInfo><ds:SignatureValue></ds:SignatureValue></ds:Signature>"##
  )
}

#[derive(Clone, Copy)]
enum SignScope {
  Assertion,
  Response,
  Unsigned,
}

struct SamlFixtureParams<'a> {
  response_id: String,
  assertion_id: String,
  in_response_to: &'a str,
  destination: &'a str,
  recipient: &'a str,
  issuer: &'a str,
  audience: &'a str,
  name_id: &'a str,
  attributes_xml: String,
  not_before: String,
  not_on_or_after: String,
  sign_scope: SignScope,
}

impl<'a> SamlFixtureParams<'a> {
  fn valid(in_response_to: &'a str, name_id: &'a str, attributes_xml: String, sign_scope: SignScope) -> Self {
    let now = Utc::now();
    Self {
      response_id: format!("_resp_{}", Uuid::new_v4().simple()),
      assertion_id: format!("_assert_{}", Uuid::new_v4().simple()),
      in_response_to,
      destination: TEST_ACS_URL,
      recipient: TEST_ACS_URL,
      issuer: TEST_IDP_ENTITY_ID,
      audience: TEST_SP_ENTITY_ID,
      name_id,
      attributes_xml,
      not_before: (now - Duration::seconds(30)).format("%Y-%m-%dT%H:%M:%SZ").to_string(),
      not_on_or_after: (now + Duration::minutes(5)).format("%Y-%m-%dT%H:%M:%SZ").to_string(),
      sign_scope,
    }
  }
}

fn build_saml_response_xml(params: &SamlFixtureParams<'_>, cert: &EphemeralIdpCert) -> String {
  let now_str = Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
  let resp_sig = match params.sign_scope {
    SignScope::Response => dsig_template_for_id(&params.response_id),
    _ => String::new(),
  };
  let assert_sig = match params.sign_scope {
    SignScope::Assertion => dsig_template_for_id(&params.assertion_id),
    _ => String::new(),
  };
  let in_resp_attr = if params.in_response_to.is_empty() {
    String::new()
  } else {
    format!(r#" InResponseTo="{}""#, params.in_response_to)
  };
  let scd_in_resp_attr = if params.in_response_to.is_empty() {
    String::new()
  } else {
    format!(r#" InResponseTo="{}""#, params.in_response_to)
  };

  let template = format!(
    r#"<samlp:Response xmlns:samlp="urn:oasis:names:tc:SAML:2.0:protocol" xmlns:saml="urn:oasis:names:tc:SAML:2.0:assertion" ID="{resp_id}" Version="2.0" IssueInstant="{now}" Destination="{dest}"{in_resp_attr}><saml:Issuer>{issuer}</saml:Issuer>{resp_sig}<samlp:Status><samlp:StatusCode Value="urn:oasis:names:tc:SAML:2.0:status:Success"/></samlp:Status><saml:Assertion ID="{assert_id}" Version="2.0" IssueInstant="{now}"><saml:Issuer>{issuer}</saml:Issuer>{assert_sig}<saml:Subject><saml:NameID Format="urn:oasis:names:tc:SAML:1.1:nameid-format:emailAddress">{name_id}</saml:NameID><saml:SubjectConfirmation Method="urn:oasis:names:tc:SAML:2.0:cm:bearer"><saml:SubjectConfirmationData Recipient="{recipient}" NotOnOrAfter="{not_after}"{scd_in_resp_attr}/></saml:SubjectConfirmation></saml:Subject><saml:Conditions NotBefore="{not_before}" NotOnOrAfter="{not_after}"><saml:AudienceRestriction><saml:Audience>{audience}</saml:Audience></saml:AudienceRestriction></saml:Conditions><saml:AuthnStatement AuthnInstant="{now}"><saml:AuthnContext><saml:AuthnContextClassRef>urn:oasis:names:tc:SAML:2.0:ac:classes:PasswordProtectedTransport</saml:AuthnContextClassRef></saml:AuthnContext></saml:AuthnStatement><saml:AttributeStatement>{attrs}</saml:AttributeStatement></saml:Assertion></samlp:Response>"#,
    resp_id = params.response_id,
    assert_id = params.assertion_id,
    now = now_str,
    dest = params.destination,
    in_resp_attr = in_resp_attr,
    issuer = params.issuer,
    resp_sig = resp_sig,
    assert_sig = assert_sig,
    name_id = params.name_id,
    recipient = params.recipient,
    not_after = params.not_on_or_after,
    scd_in_resp_attr = scd_in_resp_attr,
    not_before = params.not_before,
    audience = params.audience,
    attrs = params.attributes_xml,
  );

  match params.sign_scope {
    SignScope::Unsigned => template,
    SignScope::Assertion | SignScope::Response => cert.sign_enveloped_xml(&template),
  }
}

/// Extract `(request_id, relay_state)` from a `/api/auth/saml/login` HTTP-Redirect `Location` URL.
fn extract_authn_request_from_redirect(location: &str) -> (String, String) {
  let parsed = reqwest::Url::parse(location).expect("valid IdP redirect URL");
  let mut saml_request = None;
  let mut relay_state = None;
  for (k, v) in parsed.query_pairs() {
    if k == "SAMLRequest" {
      saml_request = Some(v.into_owned());
    } else if k == "RelayState" {
      relay_state = Some(v.into_owned());
    }
  }
  let saml_request = saml_request.expect("SAMLRequest query param");
  let relay_state = relay_state.expect("RelayState query param");
  let deflated = BASE64_STANDARD.decode(&saml_request).expect("base64 SAMLRequest");
  let mut decoder = DeflateDecoder::new(&deflated[..]);
  let mut xml = String::new();
  decoder.read_to_string(&mut xml).expect("inflate AuthnRequest");

  let req_id = xml
    .split("ID=\"")
    .nth(1)
    .and_then(|rest| rest.split('"').next())
    .expect("AuthnRequest ID attribute")
    .to_string();
  (req_id, relay_state)
}

async fn initiate_saml_login(app: &axum::Router, query: &str) -> (String, String, String) {
  let uri = if query.is_empty() {
    "/api/auth/saml/login".to_string()
  } else {
    format!("/api/auth/saml/login?{query}")
  };
  let resp = app
    .clone()
    .oneshot(Request::builder().uri(&uri).body(axum::body::Body::empty()).unwrap())
    .await
    .expect("GET /api/auth/saml/login");
  assert!(
    resp.status().is_redirection(),
    "expected redirect from /api/auth/saml/login, got {}",
    resp.status()
  );
  let location = resp
    .headers()
    .get(header::LOCATION)
    .expect("Location header")
    .to_str()
    .expect("Location UTF-8")
    .to_string();
  let (req_id, relay_state) = extract_authn_request_from_redirect(&location);
  (req_id, relay_state, location)
}

async fn post_saml_acs(app: &axum::Router, xml: &str, relay_state: Option<&str>) -> axum::response::Response {
  let b64 = BASE64_STANDARD.encode(xml.as_bytes());
  let mut body = format!("SAMLResponse={}", urlencoding::encode(&b64));
  if let Some(rs) = relay_state {
    body.push_str(&format!("&RelayState={}", urlencoding::encode(rs)));
  }
  app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/api/auth/saml/acs")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(axum::body::Body::from(body))
        .unwrap(),
    )
    .await
    .expect("POST /api/auth/saml/acs")
}

fn base_saml_config(certs: Vec<String>) -> SamlConfig {
  SamlConfig {
    enabled: true,
    display_name: "Corporate SAML".to_string(),
    allow_signup: true,
    sp_entity_id: String::new(),
    idp_entity_id: TEST_IDP_ENTITY_ID.to_string(),
    idp_sso_url: TEST_IDP_SSO_URL.to_string(),
    idp_metadata_url: String::new(),
    idp_signing_certs: certs,
    sp_signing_cert: String::new(),
    sp_private_key: String::new(),
    want_assertions_signed: true,
    name_id_format: "urn:oasis:names:tc:SAML:1.1:nameid-format:emailAddress".to_string(),
    attribute_mapping: Default::default(),
    group_mapping: SamlGroupMappingConfig::default(),
  }
}

async fn create_test_ou(pool: &PgPool, label: &str) -> Uuid {
  let (org_id, unit_type_id): (Uuid, Uuid) = sqlx::query_as(
    "SELECT o.id, t.id
       FROM organization o
       JOIN organization_unit_type t ON t.organization_id = o.id
      ORDER BY t.created_at ASC LIMIT 1",
  )
  .fetch_one(pool)
  .await
  .expect("seeded organization + unit type");
  let id = Uuid::new_v4();
  let slug = format!("saml-ou-{label}-{}", id.simple());
  sqlx::query(
    "INSERT INTO organization_unit (id, organization_id, unit_type_id, name, slug, status)
     VALUES ($1, $2, $3, $4, $5, 'active')",
  )
  .bind(id)
  .bind(org_id)
  .bind(unit_type_id)
  .bind(format!("SAML OU {label}"))
  .bind(slug)
  .execute(pool)
  .await
  .expect("insert test OU");
  id
}

async fn cleanup_user_and_ous(pool: &PgPool, emails: &[&str], unit_ids: &[Uuid]) {
  for email in emails {
    if let Some(uid) = sqlx::query_scalar::<_, Uuid>("SELECT id FROM users WHERE lower(email) = lower($1)")
      .bind(email)
      .fetch_optional(pool)
      .await
      .expect("lookup cleanup user")
    {
      sqlx::query("DELETE FROM organization_unit_member WHERE user_id = $1")
        .bind(uid)
        .execute(pool)
        .await
        .expect("cleanup OU members");
      sqlx::query("DELETE FROM admin_audit_log WHERE actor_user_id = $1 OR target_id = $2")
        .bind(uid)
        .bind(uid.to_string())
        .execute(pool)
        .await
        .expect("cleanup audit");
      sqlx::query("DELETE FROM workspaces WHERE owner_user_id = $1")
        .bind(uid)
        .execute(pool)
        .await
        .expect("cleanup personal workspaces");
      sqlx::query("DELETE FROM workspace_memberships WHERE user_id = $1")
        .bind(uid)
        .execute(pool)
        .await
        .expect("cleanup ws memberships");
      sqlx::query("DELETE FROM connected_accounts WHERE user_id = $1")
        .bind(uid)
        .execute(pool)
        .await
        .expect("cleanup connected_accounts");
      sqlx::query("DELETE FROM sessions WHERE user_id = $1")
        .bind(uid)
        .execute(pool)
        .await
        .expect("cleanup sessions");
      sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(uid)
        .execute(pool)
        .await
        .expect("cleanup user");
    }
  }
  for unit_id in unit_ids {
    sqlx::query("DELETE FROM organization_unit_member WHERE unit_id = $1")
      .bind(unit_id)
      .execute(pool)
      .await
      .expect("cleanup OU member by unit");
    sqlx::query("DELETE FROM admin_audit_log WHERE target_id = $1")
      .bind(unit_id.to_string())
      .execute(pool)
      .await
      .expect("cleanup unit audit");
    sqlx::query("DELETE FROM organization_unit WHERE id = $1")
      .bind(unit_id)
      .execute(pool)
      .await
      .expect("cleanup OU");
  }
}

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

/// 1. Valid signed SAML 2.0 login across Entra ID, Keycloak, Authentik, and
/// Shibboleth claim/signing shapes + zero-downtime IdP certificate rollover +
/// SP Metadata XML + signed outgoing AuthnRequest.
#[tokio::test]
async fn saml_sp_login_supports_all_four_idp_shapes_cert_rollover_and_signed_authn_request() {
  let idp_cert_old = EphemeralIdpCert::generate("IdP Old Key");
  let idp_cert_new = EphemeralIdpCert::generate("IdP New Key");
  let sp_cert = EphemeralIdpCert::generate("Myoxus SP Key");

  let mut saml_cfg = base_saml_config(vec![idp_cert_old.cert_pem.clone(), idp_cert_new.cert_pem.clone()]);
  saml_cfg.sp_signing_cert = sp_cert.cert_pem.clone();
  saml_cfg.sp_private_key = sp_cert.pkcs8_pem.clone();

  let (app, pool, _store) = helpers::setup_app_with_config_override(move |cfg| {
    cfg.server.origin = TEST_ORIGIN.to_string();
    cfg.auth.saml = saml_cfg.clone();
  })
  .await;

  // Verify SP Metadata XML endpoint works and omits SingleLogoutService.
  let meta_resp = app
    .clone()
    .oneshot(
      Request::builder()
        .uri("/api/auth/saml/metadata")
        .body(axum::body::Body::empty())
        .unwrap(),
    )
    .await
    .expect("GET metadata");
  assert_eq!(meta_resp.status(), StatusCode::OK);
  assert_eq!(
    meta_resp
      .headers()
      .get(header::CONTENT_TYPE)
      .and_then(|v| v.to_str().ok()),
    Some("application/samlmetadata+xml; charset=utf-8")
  );
  let meta_body = String::from_utf8(meta_resp.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
  assert!(meta_body.contains(TEST_SP_ENTITY_ID));
  assert!(meta_body.contains(TEST_ACS_URL));
  assert!(meta_body.contains(r#"AuthnRequestsSigned="true""#));
  assert!(meta_body.contains(r#"WantAssertionsSigned="true""#));
  assert!(meta_body.contains(&sp_cert.cert_b64_der));
  assert!(!meta_body.contains("SingleLogoutService"));

  let suffix = Uuid::new_v4().simple().to_string();
  let entra_email = format!("entra-{suffix}@example.test");
  let keycloak_email = format!("keycloak-{suffix}@example.test");
  let authentik_email = format!("authentik-{suffix}@example.test");
  let shib_email = format!("shib-{suffix}@example.test");

  let shapes = [
    (
      "entra",
      &idp_cert_old,
      SignScope::Assertion,
      entra_email.as_str(),
      format!("entra-oid-{suffix}"),
      format!(
        r#"<saml:Attribute Name="http://schemas.xmlsoap.org/ws/2005/05/identity/claims/emailaddress"><saml:AttributeValue>{entra_email}</saml:AttributeValue></saml:Attribute><saml:Attribute Name="http://schemas.microsoft.com/identity/claims/displayname"><saml:AttributeValue>Entra User</saml:AttributeValue></saml:Attribute><saml:Attribute Name="http://schemas.microsoft.com/ws/2008/06/identity/claims/groups"><saml:AttributeValue>eng-guid</saml:AttributeValue></saml:Attribute>"#
      ),
    ),
    (
      "keycloak",
      &idp_cert_new, // Rollover: signed with new cert!
      SignScope::Response,
      keycloak_email.as_str(),
      format!("kc-sub-{suffix}"),
      format!(
        r#"<saml:Attribute Name="email"><saml:AttributeValue>{keycloak_email}</saml:AttributeValue></saml:Attribute><saml:Attribute Name="displayName"><saml:AttributeValue>Keycloak User</saml:AttributeValue></saml:Attribute><saml:Attribute Name="groups"><saml:AttributeValue>/org/team-a</saml:AttributeValue></saml:Attribute>"#
      ),
    ),
    (
      "authentik",
      &idp_cert_old,
      SignScope::Assertion,
      authentik_email.as_str(),
      format!("ak-sub-{suffix}"),
      format!(
        r#"<saml:Attribute Name="http://schemas.xmlsoap.org/ws/2005/05/identity/claims/emailaddress"><saml:AttributeValue>{authentik_email}</saml:AttributeValue></saml:Attribute><saml:Attribute Name="http://schemas.xmlsoap.org/claims/Group"><saml:AttributeValue>myoxus-users</saml:AttributeValue></saml:Attribute>"#
      ),
    ),
    (
      "shibboleth",
      &idp_cert_new,
      SignScope::Assertion,
      shib_email.as_str(),
      format!("shib-eppn-{suffix}"),
      format!(
        r#"<saml:Attribute Name="urn:oid:0.9.2342.19200300.100.1.3" FriendlyName="mail"><saml:AttributeValue>{shib_email}</saml:AttributeValue></saml:Attribute><saml:Attribute Name="urn:oid:2.16.840.1.113730.3.1.241" FriendlyName="displayName"><saml:AttributeValue>Shibboleth User</saml:AttributeValue></saml:Attribute><saml:Attribute Name="urn:oid:1.3.6.1.4.1.5923.1.5.1.1" FriendlyName="isMemberOf"><saml:AttributeValue>faculty</saml:AttributeValue></saml:Attribute>"#
      ),
    ),
  ];

  for (label, cert, scope, expected_email, name_id, attrs_xml) in shapes {
    let (req_id, relay_state, redirect_url) = initiate_saml_login(&app, "redirect_uri=%2Fworkspace").await;
    // Signed outgoing AuthnRequest carries SigAlg + Signature query params!
    assert!(
      redirect_url.contains("SigAlg=") && redirect_url.contains("Signature="),
      "{label}: expected signed HTTP-Redirect AuthnRequest URL"
    );

    let params = SamlFixtureParams::valid(&req_id, &name_id, attrs_xml, scope);
    let signed_xml = build_saml_response_xml(&params, cert);
    let acs_resp = post_saml_acs(&app, &signed_xml, Some(&relay_state)).await;
    assert_eq!(acs_resp.status(), StatusCode::SEE_OTHER, "{label}: ACS should succeed");
    assert_eq!(
      acs_resp.headers().get(header::LOCATION).and_then(|v| v.to_str().ok()),
      Some("/workspace")
    );
    let has_session_cookie = acs_resp
      .headers()
      .get_all(header::SET_COOKIE)
      .iter()
      .any(|v| v.to_str().unwrap_or("").starts_with("affine_session="));
    assert!(has_session_cookie, "{label}: session cookie must be issued");

    // Verify connected_accounts binding & verified user persisted.
    let linked: (Uuid, String) = sqlx::query_as(
      "SELECT u.id, ca.provider_account_id
         FROM users u
         JOIN connected_accounts ca ON ca.user_id = u.id
        WHERE lower(u.email) = lower($1) AND ca.provider = 'saml'",
    )
    .bind(expected_email)
    .fetch_one(&pool)
    .await
    .expect("SAML connected account persisted");
    assert_eq!(linked.1, name_id);
  }

  cleanup_user_and_ous(
    &pool,
    &[&entra_email, &keycloak_email, &authentik_email, &shib_email],
    &[],
  )
  .await;
}

/// 2. Cryptographic & XML attack rejection matrix: unsigned, unsolicited,
/// RelayState mismatch, expired, future NotBefore, tampered payload, wrong
/// audience/destination/recipient/issuer, XSW, comment-splitting, DTD/XXE,
/// and Assertion-ID + AuthnRequest replay.
#[tokio::test]
async fn saml_acs_rejects_unsigned_unsolicited_expired_tampered_xsw_xxe_comment_and_replay_attacks() {
  let idp_cert = EphemeralIdpCert::generate("IdP Attack Test");
  let rogue_cert = EphemeralIdpCert::generate("Attacker Rogue Key");
  let saml_cfg = base_saml_config(vec![idp_cert.cert_pem.clone()]);

  let (app, pool, _store) = helpers::setup_app_with_config_override(move |cfg| {
    cfg.server.origin = TEST_ORIGIN.to_string();
    cfg.auth.saml = saml_cfg.clone();
  })
  .await;

  let email = format!("saml-sec-{}@example.test", Uuid::new_v4().simple());
  let email_attr =
    format!(r#"<saml:Attribute Name="email"><saml:AttributeValue>{email}</saml:AttributeValue></saml:Attribute>"#);

  // (a) Unsigned assertion
  let (req_id, relay_state, _) = initiate_saml_login(&app, "").await;
  let unsigned_xml = build_saml_response_xml(
    &SamlFixtureParams::valid(&req_id, &email, email_attr.clone(), SignScope::Unsigned),
    &idp_cert,
  );
  assert_eq!(
    post_saml_acs(&app, &unsigned_xml, Some(&relay_state)).await.status(),
    StatusCode::UNAUTHORIZED,
    "unsigned assertion must be rejected"
  );

  // (b) Signed by untrusted attacker certificate
  let (req_id, relay_state, _) = initiate_saml_login(&app, "").await;
  let rogue_xml = build_saml_response_xml(
    &SamlFixtureParams::valid(&req_id, &email, email_attr.clone(), SignScope::Assertion),
    &rogue_cert,
  );
  assert_eq!(
    post_saml_acs(&app, &rogue_xml, Some(&relay_state)).await.status(),
    StatusCode::UNAUTHORIZED,
    "rogue-key signed assertion must be rejected"
  );

  // (c) Unsolicited IdP-initiated response (missing InResponseTo + unknown InResponseTo)
  let unsolicited_xml = build_saml_response_xml(
    &SamlFixtureParams::valid("", &email, email_attr.clone(), SignScope::Assertion),
    &idp_cert,
  );
  assert_eq!(
    post_saml_acs(&app, &unsolicited_xml, None).await.status(),
    StatusCode::UNAUTHORIZED,
    "missing InResponseTo must be rejected"
  );
  let unknown_irt_xml = build_saml_response_xml(
    &SamlFixtureParams::valid(
      "_myoxus_unknown_request_id",
      &email,
      email_attr.clone(),
      SignScope::Assertion,
    ),
    &idp_cert,
  );
  assert_eq!(
    post_saml_acs(&app, &unknown_irt_xml, None).await.status(),
    StatusCode::UNAUTHORIZED,
    "unknown InResponseTo must be rejected"
  );

  // (d) RelayState mismatch
  let (req_id, _relay_state, _) = initiate_saml_login(&app, "").await;
  let valid_for_rs = build_saml_response_xml(
    &SamlFixtureParams::valid(&req_id, &email, email_attr.clone(), SignScope::Assertion),
    &idp_cert,
  );
  assert_eq!(
    post_saml_acs(&app, &valid_for_rs, Some("tampered-relay-state"))
      .await
      .status(),
    StatusCode::UNAUTHORIZED,
    "RelayState mismatch must be rejected"
  );

  // (e) Expired NotOnOrAfter
  let (req_id, relay_state, _) = initiate_saml_login(&app, "").await;
  let mut expired = SamlFixtureParams::valid(&req_id, &email, email_attr.clone(), SignScope::Assertion);
  expired.not_on_or_after = (Utc::now() - Duration::minutes(5))
    .format("%Y-%m-%dT%H:%M:%SZ")
    .to_string();
  let expired_xml = build_saml_response_xml(&expired, &idp_cert);
  assert_eq!(
    post_saml_acs(&app, &expired_xml, Some(&relay_state)).await.status(),
    StatusCode::UNAUTHORIZED,
    "expired assertion must be rejected"
  );

  // (f) Future NotBefore
  let (req_id, relay_state, _) = initiate_saml_login(&app, "").await;
  let mut future = SamlFixtureParams::valid(&req_id, &email, email_attr.clone(), SignScope::Assertion);
  future.not_before = (Utc::now() + Duration::minutes(10))
    .format("%Y-%m-%dT%H:%M:%SZ")
    .to_string();
  let future_xml = build_saml_response_xml(&future, &idp_cert);
  assert_eq!(
    post_saml_acs(&app, &future_xml, Some(&relay_state)).await.status(),
    StatusCode::UNAUTHORIZED,
    "future NotBefore must be rejected"
  );

  // (g) Wrong Audience, Destination, Recipient, Issuer
  for (case, mutate) in [
    (
      "audience",
      Box::new(|p: &mut SamlFixtureParams<'_>| p.audience = "https://other-sp.example.test")
        as Box<dyn Fn(&mut SamlFixtureParams<'_>)>,
    ),
    (
      "destination",
      Box::new(|p: &mut SamlFixtureParams<'_>| p.destination = "https://evil.example.test/acs"),
    ),
    (
      "recipient",
      Box::new(|p: &mut SamlFixtureParams<'_>| p.recipient = "https://evil.example.test/acs"),
    ),
    (
      "issuer",
      Box::new(|p: &mut SamlFixtureParams<'_>| p.issuer = "https://evil-idp.example.test"),
    ),
  ] {
    let (req_id, relay_state, _) = initiate_saml_login(&app, "").await;
    let mut p = SamlFixtureParams::valid(&req_id, &email, email_attr.clone(), SignScope::Assertion);
    mutate(&mut p);
    let xml = build_saml_response_xml(&p, &idp_cert);
    assert_eq!(
      post_saml_acs(&app, &xml, Some(&relay_state)).await.status(),
      StatusCode::UNAUTHORIZED,
      "wrong {case} must be rejected"
    );
  }

  // (h) Tampered email after signing
  let (req_id, relay_state, _) = initiate_saml_login(&app, "").await;
  let signed_valid = build_saml_response_xml(
    &SamlFixtureParams::valid(&req_id, &email, email_attr.clone(), SignScope::Assertion),
    &idp_cert,
  );
  let tampered = signed_valid.replace(&email, "attacker@evil.test");
  assert_eq!(
    post_saml_acs(&app, &tampered, Some(&relay_state)).await.status(),
    StatusCode::UNAUTHORIZED,
    "tampered assertion must fail XML-DSig verification"
  );

  // (i) XSW attack: inject unsigned decoy Assertion alongside signed Assertion
  let (req_id, relay_state, _) = initiate_saml_login(&app, "").await;
  let signed_orig = build_saml_response_xml(
    &SamlFixtureParams::valid(&req_id, &email, email_attr.clone(), SignScope::Assertion),
    &idp_cert,
  );
  let injected_evil = format!(
    r#"<saml:Assertion xmlns:saml="urn:oasis:names:tc:SAML:2.0:assertion" ID="_evil_xsw" Version="2.0" IssueInstant="2026-12-23T00:00:00Z"><saml:Issuer>{TEST_IDP_ENTITY_ID}</saml:Issuer><saml:Subject><saml:NameID>admin@example.test</saml:NameID></saml:Subject></saml:Assertion></samlp:Response>"#
  );
  let xsw_xml = signed_orig.replace("</samlp:Response>", &injected_evil);
  assert_eq!(
    post_saml_acs(&app, &xsw_xml, Some(&relay_state)).await.status(),
    StatusCode::UNAUTHORIZED,
    "XSW injected second Assertion must be rejected"
  );

  // (j) XML Comment-splitting inside NameID (even when signed by IdP!)
  let (req_id, relay_state, _) = initiate_saml_login(&app, "").await;
  let comment_name_id = "admin<!-- comment -->@example.test";
  let comment_xml = build_saml_response_xml(
    &SamlFixtureParams::valid(&req_id, comment_name_id, email_attr.clone(), SignScope::Assertion),
    &idp_cert,
  );
  assert_eq!(
    post_saml_acs(&app, &comment_xml, Some(&relay_state)).await.status(),
    StatusCode::UNAUTHORIZED,
    "XML comment-splitting inside NameID must be rejected"
  );

  // (k) DTD / XXE payload
  let xxe_xml = r#"<?xml version="1.0"?><!DOCTYPE foo [<!ENTITY xxe SYSTEM "file:///etc/passwd">]><samlp:Response xmlns:samlp="urn:oasis:names:tc:SAML:2.0:protocol">&xxe;</samlp:Response>"#;
  assert_eq!(
    post_saml_acs(&app, xxe_xml, None).await.status(),
    StatusCode::UNAUTHORIZED,
    "DTD/XXE XML must be rejected"
  );

  // (l) Replay: valid login succeeds once, replaying same ACS or same Assertion ID fails closed!
  let (req_id_1, relay_1, _) = initiate_saml_login(&app, "").await;
  let shared_assertion_id = format!("_replay_id_{}", Uuid::new_v4().simple());
  let mut p1 = SamlFixtureParams::valid(&req_id_1, &email, email_attr.clone(), SignScope::Assertion);
  p1.assertion_id = shared_assertion_id.clone();
  let xml_1 = build_saml_response_xml(&p1, &idp_cert);
  assert_eq!(
    post_saml_acs(&app, &xml_1, Some(&relay_1)).await.status(),
    StatusCode::SEE_OTHER,
    "initial valid SAML ACS should succeed"
  );
  // Exact replay of same AuthnRequest + Response
  assert_eq!(
    post_saml_acs(&app, &xml_1, Some(&relay_1)).await.status(),
    StatusCode::UNAUTHORIZED,
    "replaying consumed AuthnRequest must fail"
  );
  // Replay of same Assertion/@ID under a fresh AuthnRequest ID
  let (req_id_2, relay_2, _) = initiate_saml_login(&app, "").await;
  let mut p2 = SamlFixtureParams::valid(&req_id_2, &email, email_attr, SignScope::Assertion);
  p2.assertion_id = shared_assertion_id;
  let xml_2 = build_saml_response_xml(&p2, &idp_cert);
  assert_eq!(
    post_saml_acs(&app, &xml_2, Some(&relay_2)).await.status(),
    StatusCode::UNAUTHORIZED,
    "replaying Assertion ID across requests must fail"
  );

  cleanup_user_and_ous(&pool, &[&email], &[]).await;
}

/// 3. Account lifecycle (allow_signup=false, verified-email linking, unverified
///    rejection, suspended rejection) + provider-agnostic SAML OU group sync,
///    removal, conflict preservation (Manual/OIDC preserved), and Admin GraphQL
///    metadata import & diagnostics.
#[test]
fn saml_account_lifecycle_ou_group_sync_and_admin_graphql_tools() {
  helpers::block_on_large_stack("saml-lifecycle-ou-admin", || async {
    let idp_cert = EphemeralIdpCert::generate("IdP Lifecycle Test");

    let (app, pool, store) = helpers::setup_app_with_config_override({
      let cert_pem = idp_cert.cert_pem.clone();
      move |cfg| {
        cfg.server.origin = TEST_ORIGIN.to_string();
        cfg.auth.saml = base_saml_config(vec![cert_pem.clone()]);
      }
    })
    .await;

    let ou_eng = create_test_ou(&pool, "eng").await;
    let ou_ops = create_test_ou(&pool, "ops").await;
    let ou_manual = create_test_ou(&pool, "manual").await;

    let suffix = Uuid::new_v4().simple().to_string();
    let verified_email = format!("saml-verified-{suffix}@example.test");
    let unverified_email = format!("saml-unverified-{suffix}@example.test");
    let suspended_email = format!("saml-suspended-{suffix}@example.test");
    let blocked_jit_email = format!("saml-no-jit-{suffix}@example.test");

    // Seed verified user with a pre-existing Manual membership in `ou_manual`
    // and a pre-existing OIDC membership in `ou_ops` (both must be preserved!).
    let verified_uid = Uuid::new_v4();
    sqlx::query("INSERT INTO users (id, email, name, status, email_verified_at) VALUES ($1, $2, 'Verified Local', 'active', NOW())")
    .bind(verified_uid)
    .bind(&verified_email)
    .execute(&pool)
    .await
    .expect("seed verified user");
    sqlx::query(
      "INSERT INTO organization_unit_member (unit_id, user_id, role, source)
     VALUES ($1, $2, 'manager', 'manual'), ($3, $2, 'member', 'oidc')",
    )
    .bind(ou_manual)
    .bind(verified_uid)
    .bind(ou_ops)
    .execute(&pool)
    .await
    .expect("seed manual + oidc memberships");

    let unverified_uid = Uuid::new_v4();
    sqlx::query("INSERT INTO users (id, email, name, status, email_verified_at) VALUES ($1, $2, 'Unverified Local', 'active', NULL)")
    .bind(unverified_uid)
    .bind(&unverified_email)
    .execute(&pool)
    .await
    .expect("seed unverified user");

    let suspended_uid = Uuid::new_v4();
    sqlx::query("INSERT INTO users (id, email, name, status, email_verified_at) VALUES ($1, $2, 'Suspended Local', 'disabled', NOW())")
    .bind(suspended_uid)
    .bind(&suspended_email)
    .execute(&pool)
    .await
    .expect("seed suspended user");

    // Configure SAML group mapping + allow_signup = false via a second app instance
    // sharing the same pool.
    let saml_cfg_mapped = SamlConfig {
      allow_signup: false,
      group_mapping: SamlGroupMappingConfig {
        enabled: true,
        default_role: "reader".to_string(),
        remove_missing_saml_memberships: true,
        missing_groups_policy: OAuthMissingGroupsPolicy::DenyLogin,
        unknown_groups: OAuthUnknownGroupsPolicy::Ignore,
        mappings: vec![
          OAuthGroupMappingRuleConfig {
            provider_group: "eng".to_string(),
            target_unit_id: ou_eng.to_string(),
            role: Some("member".to_string()),
          },
          OAuthGroupMappingRuleConfig {
            provider_group: "manual-conflict".to_string(),
            target_unit_id: ou_manual.to_string(),
            role: Some("reader".to_string()),
          },
          OAuthGroupMappingRuleConfig {
            provider_group: "oidc-conflict".to_string(),
            target_unit_id: ou_ops.to_string(),
            role: Some("reader".to_string()),
          },
        ],
      },
      ..base_saml_config(vec![idp_cert.cert_pem.clone()])
    };

    let (app_mapped, _pool2, _store2) = helpers::setup_app_with_config_override(move |cfg| {
      cfg.server.origin = TEST_ORIGIN.to_string();
      cfg.auth.saml = saml_cfg_mapped.clone();
    })
    .await;

    // (a) allow_signup = false rejects brand-new JIT user
    let (req_id, relay_state, _) = initiate_saml_login(&app_mapped, "").await;
    let xml_jit = build_saml_response_xml(
      &SamlFixtureParams::valid(
        &req_id,
        &format!("jit-{suffix}"),
        format!(
          r#"<saml:Attribute Name="email"><saml:AttributeValue>{blocked_jit_email}</saml:AttributeValue></saml:Attribute><saml:Attribute Name="groups"><saml:AttributeValue>eng</saml:AttributeValue></saml:Attribute>"#
        ),
        SignScope::Assertion,
      ),
      &idp_cert,
    );
    assert_eq!(
      post_saml_acs(&app_mapped, &xml_jit, Some(&relay_state)).await.status(),
      StatusCode::FORBIDDEN,
      "allow_signup=false must block brand-new SAML JIT signup"
    );

    // (b) Unverified local user cannot be linked via email match
    let (req_id, relay_state, _) = initiate_saml_login(&app_mapped, "").await;
    let xml_unverified = build_saml_response_xml(
      &SamlFixtureParams::valid(
        &req_id,
        &format!("unver-{suffix}"),
        format!(
          r#"<saml:Attribute Name="email"><saml:AttributeValue>{unverified_email}</saml:AttributeValue></saml:Attribute><saml:Attribute Name="groups"><saml:AttributeValue>eng</saml:AttributeValue></saml:Attribute>"#
        ),
        SignScope::Assertion,
      ),
      &idp_cert,
    );
    assert_eq!(
      post_saml_acs(&app_mapped, &xml_unverified, Some(&relay_state))
        .await
        .status(),
      StatusCode::FORBIDDEN,
      "unverified existing local account must not be linked"
    );

    // (c) Suspended user fails closed
    let (req_id, relay_state, _) = initiate_saml_login(&app_mapped, "").await;
    let xml_suspended = build_saml_response_xml(
      &SamlFixtureParams::valid(
        &req_id,
        &format!("susp-{suffix}"),
        format!(
          r#"<saml:Attribute Name="email"><saml:AttributeValue>{suspended_email}</saml:AttributeValue></saml:Attribute><saml:Attribute Name="groups"><saml:AttributeValue>eng</saml:AttributeValue></saml:Attribute>"#
        ),
        SignScope::Assertion,
      ),
      &idp_cert,
    );
    assert_eq!(
      post_saml_acs(&app_mapped, &xml_suspended, Some(&relay_state))
        .await
        .status(),
      StatusCode::FORBIDDEN,
      "suspended user must be rejected"
    );

    // (d) Missing required groups claim fails closed before linking
    let (req_id, relay_state, _) = initiate_saml_login(&app_mapped, "").await;
    let xml_no_groups = build_saml_response_xml(
      &SamlFixtureParams::valid(
        &req_id,
        &format!("ver-{suffix}"),
        format!(
          r#"<saml:Attribute Name="email"><saml:AttributeValue>{verified_email}</saml:AttributeValue></saml:Attribute>"#
        ),
        SignScope::Assertion,
      ),
      &idp_cert,
    );
    assert_eq!(
      post_saml_acs(&app_mapped, &xml_no_groups, Some(&relay_state))
        .await
        .status(),
      StatusCode::FORBIDDEN,
      "missing groups claim with deny_login must fail closed"
    );

    // (e) Verified local user links cleanly, adds `source='saml'` in ou_eng,
    // and preserves Manual (ou_manual) + OIDC (ou_ops) on conflict!
    let (req_id, relay_state, _) = initiate_saml_login(&app_mapped, "").await;
    let xml_verified = build_saml_response_xml(
      &SamlFixtureParams::valid(
        &req_id,
        &format!("ver-{suffix}"),
        format!(
          r#"<saml:Attribute Name="email"><saml:AttributeValue>{verified_email}</saml:AttributeValue></saml:Attribute><saml:Attribute Name="groups"><saml:AttributeValue>eng</saml:AttributeValue><saml:AttributeValue>manual-conflict</saml:AttributeValue><saml:AttributeValue>oidc-conflict</saml:AttributeValue></saml:Attribute>"#
        ),
        SignScope::Assertion,
      ),
      &idp_cert,
    );
    assert_eq!(
      post_saml_acs(&app_mapped, &xml_verified, Some(&relay_state))
        .await
        .status(),
      StatusCode::SEE_OTHER
    );

    let memberships: Vec<(Uuid, String, String)> = sqlx::query_as(
      "SELECT unit_id, role::text, source::text
       FROM organization_unit_member
      WHERE user_id = $1
      ORDER BY unit_id",
    )
    .bind(verified_uid)
    .fetch_all(&pool)
    .await
    .expect("fetch reconciled OU memberships");

    assert!(
      memberships
        .iter()
        .any(|(u, r, s)| *u == ou_eng && r == "member" && s == "saml"),
      "expected SAML membership in ou_eng: {memberships:?}"
    );
    assert!(
      memberships
        .iter()
        .any(|(u, r, s)| *u == ou_manual && r == "manager" && s == "manual"),
      "Manual membership must be preserved untouched: {memberships:?}"
    );
    assert!(
      memberships
        .iter()
        .any(|(u, r, s)| *u == ou_ops && r == "member" && s == "oidc"),
      "OIDC membership must be preserved untouched: {memberships:?}"
    );

    // (f) Subsequent login dropping `eng` removes `source='saml'` from ou_eng
    // while STILL preserving Manual & OIDC memberships!
    let (req_id, relay_state, _) = initiate_saml_login(&app_mapped, "").await;
    let xml_drop = build_saml_response_xml(
      &SamlFixtureParams::valid(
        &req_id,
        &format!("ver-{suffix}"),
        format!(
          r#"<saml:Attribute Name="email"><saml:AttributeValue>{verified_email}</saml:AttributeValue></saml:Attribute><saml:Attribute Name="groups"><saml:AttributeValue>unmapped-only</saml:AttributeValue></saml:Attribute>"#
        ),
        SignScope::Assertion,
      ),
      &idp_cert,
    );
    assert_eq!(
      post_saml_acs(&app_mapped, &xml_drop, Some(&relay_state)).await.status(),
      StatusCode::SEE_OTHER
    );

    let after_drop: Vec<(Uuid, String)> =
      sqlx::query_as("SELECT unit_id, source::text FROM organization_unit_member WHERE user_id = $1")
        .bind(verified_uid)
        .fetch_all(&pool)
        .await
        .expect("memberships after drop");
    assert!(
      !after_drop.iter().any(|(u, _)| *u == ou_eng),
      "stale SAML membership must be removed: {after_drop:?}"
    );
    assert!(after_drop.iter().any(|(u, s)| *u == ou_manual && s == "manual"));
    assert!(after_drop.iter().any(|(u, s)| *u == ou_ops && s == "oidc"));

    // (g) Admin GraphQL: importSamlIdpMetadata (including aggregate EntitiesDescriptor) & testSamlProvider
    let (admin_uid, admin_session) = helpers::seed_admin(&pool, &store).await;
    let aggregate_idp_xml = format!(
      r#"<md:EntitiesDescriptor xmlns:md="urn:oasis:names:tc:SAML:2.0:metadata" xmlns:ds="http://www.w3.org/2000/09/xmldsig#"><md:EntityDescriptor entityID="{TEST_IDP_ENTITY_ID}"><md:IDPSSODescriptor protocolSupportEnumeration="urn:oasis:names:tc:SAML:2.0:protocol"><md:KeyDescriptor use="signing"><ds:KeyInfo><ds:X509Data><ds:X509Certificate>{cert}</ds:X509Certificate></ds:X509Data></ds:KeyInfo></md:KeyDescriptor><md:SingleSignOnService Binding="urn:oasis:names:tc:SAML:2.0:bindings:HTTP-Redirect" Location="{TEST_IDP_SSO_URL}"/></md:IDPSSODescriptor></md:EntityDescriptor></md:EntitiesDescriptor>"#,
      cert = idp_cert.cert_b64_der
    );

    let import_res = helpers::gql(
    &app,
    admin_session,
    json!({
      "query": "mutation ImportSaml($xml: String) { admin { importSamlIdpMetadata(xml: $xml) { entityId ssoUrl signingCerts warnings } } }",
      "variables": { "xml": aggregate_idp_xml }
    }),
  )
  .await;
    assert!(
      import_res.get("errors").is_none(),
      "importSamlIdpMetadata failed: {import_res}"
    );
    assert_eq!(
      import_res["data"]["admin"]["importSamlIdpMetadata"]["entityId"],
      TEST_IDP_ENTITY_ID
    );
    assert_eq!(
      import_res["data"]["admin"]["importSamlIdpMetadata"]["ssoUrl"],
      TEST_IDP_SSO_URL
    );
    assert_eq!(
      import_res["data"]["admin"]["importSamlIdpMetadata"]["signingCerts"]
        .as_array()
        .unwrap()
        .len(),
      1
    );

    // SSRF loopback URL must be rejected
    let ssrf_res = helpers::gql(
      &app,
      admin_session,
      json!({
        "query": "mutation ImportUrl($url: String) { admin { importSamlIdpMetadata(url: $url) { entityId } } }",
        "variables": { "url": "https://127.0.0.1/metadata.xml" }
      }),
    )
    .await;
    assert!(ssrf_res.get("errors").is_some(), "loopback URL must be rejected");

    let diag_res = helpers::gql(
    &app_mapped,
    admin_session,
    json!({
      "query": "mutation TestSaml { admin { testSamlProvider { ok spEntityId acsUrl certificates { subject expired sha256Fingerprint } checks { name ok } } } }"
    }),
  )
  .await;
    assert!(diag_res.get("errors").is_none(), "testSamlProvider failed: {diag_res}");
    assert_eq!(diag_res["data"]["admin"]["testSamlProvider"]["ok"], true);
    assert_eq!(
      diag_res["data"]["admin"]["testSamlProvider"]["certificates"]
        .as_array()
        .unwrap()
        .len(),
      1
    );

    sqlx::query("DELETE FROM sessions WHERE user_id = $1")
      .bind(admin_uid)
      .execute(&pool)
      .await
      .expect("cleanup admin sessions");
    sqlx::query("DELETE FROM users WHERE id = $1")
      .bind(admin_uid)
      .execute(&pool)
      .await
      .expect("cleanup admin user");

    cleanup_user_and_ous(
      &pool,
      &[&verified_email, &unverified_email, &suspended_email, &blocked_jit_email],
      &[ou_eng, ou_ops, ou_manual],
    )
    .await;
  });
}

/// 4. Protocol-agnostic SSO resume into MCP OAuth: `mcp_oauth.rs` discovers and
/// launches SAML exclusively through `api/src/auth/sso.rs`, and `/api/auth/saml/acs`
/// sets the session cookie and resumes `/api/auth/mcp/oauth/authorize?request_id=...`.
#[tokio::test]
async fn saml_resumes_mcp_oauth_flow_through_protocol_agnostic_sso_facade() {
  let idp_cert = EphemeralIdpCert::generate("IdP MCP Resume Test");
  let saml_cfg = base_saml_config(vec![idp_cert.cert_pem.clone()]);

  let (_, pool, _auth_store, state) = helpers::setup_app_with_config_override_and_state(move |cfg| {
    cfg.server.origin = TEST_ORIGIN.to_string();
    cfg.mcp.enabled = true;
    cfg.mcp.oauth.enabled = true;
    cfg.auth.saml = saml_cfg;
  })
  .await;

  let state = state.with_mcp_oauth_cimd_resolver(Arc::new(StubCimdResolver));
  let app = myoxus_api::build_router_for_integration_tests(state);

  // Step 1: Unauthenticated MCP OAuth authorize renders SAML in `sso_providers`.
  let auth_uri = format!(
    "/api/auth/mcp/oauth/authorize?response_type=code&client_id={}&redirect_uri={}&resource={}&code_challenge=E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM&code_challenge_method=S256&state=mcp-saml-state&scope=read%3Adocs",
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
  let sso_providers = auth_json["sso_providers"].as_array().expect("sso_providers");
  assert!(
    sso_providers.iter().any(|p| p == "saml"),
    "expected saml in protocol-agnostic sso_providers: {sso_providers:?}"
  );

  // Step 2: Submit `method=sso&provider=saml` to `/api/auth/mcp/oauth/login`.
  let login_form = format!(
    "request_id={}&csrf_token={}&method=sso&provider=saml",
    urlencoding::encode(&request_id),
    urlencoding::encode(&csrf_cookie),
  );
  let login_resp = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/api/auth/mcp/oauth/login")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header(header::ACCEPT, "application/json")
        .header(header::COOKIE, format!("myoxus_mcp_oauth_csrf={csrf_cookie}"))
        .body(axum::body::Body::from(login_form))
        .unwrap(),
    )
    .await
    .expect("POST mcp oauth login sso");
  assert_eq!(login_resp.status(), StatusCode::OK);
  let login_json: Value =
    serde_json::from_slice(&login_resp.into_body().collect().await.unwrap().to_bytes()).expect("login json");
  let idp_redirect = login_json["redirectTo"].as_str().expect("redirectTo IdP URL");
  assert!(idp_redirect.starts_with(TEST_IDP_SSO_URL));

  // Step 3: Post signed SAML Response to `/api/auth/saml/acs` and confirm direct
  // resume to `/api/auth/mcp/oauth/authorize?request_id=<uuid>` with session cookie!
  let (saml_req_id, relay_state) = extract_authn_request_from_redirect(idp_redirect);
  let email = format!("mcp-saml-{}@example.test", Uuid::new_v4().simple());
  let signed_xml = build_saml_response_xml(
    &SamlFixtureParams::valid(
      &saml_req_id,
      &email,
      format!(r#"<saml:Attribute Name="email"><saml:AttributeValue>{email}</saml:AttributeValue></saml:Attribute>"#),
      SignScope::Assertion,
    ),
    &idp_cert,
  );
  let acs_resp = post_saml_acs(&app, &signed_xml, Some(&relay_state)).await;
  assert_eq!(acs_resp.status(), StatusCode::SEE_OTHER);
  assert_eq!(
    acs_resp.headers().get(header::LOCATION).and_then(|v| v.to_str().ok()),
    Some(format!("/api/auth/mcp/oauth/authorize?request_id={request_id}").as_str()),
    "SAML ACS must resume the exact MCP OAuth authorization request"
  );
  let has_session_cookie = acs_resp
    .headers()
    .get_all(header::SET_COOKIE)
    .iter()
    .any(|v| v.to_str().unwrap_or("").starts_with("affine_session="));
  assert!(
    has_session_cookie,
    "SAML ACS must set session cookie before resuming MCP OAuth"
  );

  sqlx::query("DELETE FROM mcp_oauth_authorization_requests WHERE id = $1")
    .bind(Uuid::parse_str(&request_id).expect("uuid"))
    .execute(&pool)
    .await
    .expect("cleanup mcp auth request");
  cleanup_user_and_ous(&pool, &[&email], &[]).await;
}
