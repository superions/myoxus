// SPDX-License-Identifier: AGPL-3.0-or-later
//! SP-initiated SAML 2.0 Service Provider application service.
//!
//! Directly reuses [`AuthStore`] (`public.connected_accounts` with
//! `provider = "saml"` and `provider_account_id = NameID`) and
//! `Arc<dyn RedisPort>` for single-use `AuthnRequest` tracking and
//! `Assertion/@ID` replay prevention until `NotOnOrAfter`.
//!
//! Security invariants enforced fail-closed:
//! - SP-initiated Web Browser SSO only (HTTP-Redirect `AuthnRequest`,
//!   HTTP-POST `Response` to `/api/auth/saml/acs`). Unsolicited IdP-initiated
//!   responses are rejected. SAML Single Logout (SLO) is explicitly excluded.
//! - DTD / XXE declarations (`<!DOCTYPE`, `<!ENTITY`, `<!ELEMENT`, `<!ATTLIST`)
//!   and NUL bytes are rejected before XML parsing.
//! - XML-DSig verification uses `bergshamra_dsig::DsigContext::new` defaults
//!   (`trusted_keys_only = true`, `strict_verification = true`,
//!   `require_reference_digests = true`, unconditional duplicate-ID rejection)
//!   over the exact `uppsala::Document` from which claims are extracted.
//! - Exactly one `<Assertion>` element may exist anywhere in the document and
//!   it must be a direct child of `<Response>`, covered by a verified signature
//!   from a configured IdP X.509 certificate.
//! - Comment-splitting attacks inside `<Issuer>`, `<NameID>`, `<Audience>`, and
//!   `<AttributeValue>` are rejected by forbidding XML comments and child
//!   elements inside identity/claim leaf nodes.

use std::collections::HashSet;
use std::io::Write;
use std::str::FromStr;
use std::sync::Arc;

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{
  ECDSA_P256_SHA256_ASN1_SIGNING, ECDSA_P384_SHA384_ASN1_SIGNING, EcdsaKeyPair, RSA_PKCS1_SHA256, RsaKeyPair,
};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64_STANDARD};
use bergshamra_dsig::{DsigContext, VerifyResult};
use bergshamra_keys::{KeysManager, loader as key_loader};
use chrono::{DateTime, Duration, Utc};
use flate2::{Compression, write::DeflateEncoder};
use rand::RngCore;
use samael::metadata::EntityDescriptorType;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use tracing::{instrument, warn};
use uppsala::{Document, NodeId, NodeKind};

use myoxus_contracts::saml_config::{
  DEFAULT_SAML_EMAIL_ATTRIBUTE, DEFAULT_SAML_GROUPS_ATTRIBUTE, DEFAULT_SAML_NAME_ATTRIBUTE, SamlConfig,
};

use crate::organization::normalize_group_name;
use crate::ports::RedisPort;

use super::{AuthError, AuthStore, AuthUser, NewConnectedAccount};

/// Canonical `connected_accounts.provider` identifier for SAML 2.0 bindings.
pub const SAML_PROVIDER_NAME: &str = "saml";

/// Maximum accepted decoded XML size for SAML responses and IdP metadata (512 KiB).
pub const MAX_SAML_XML_BYTES: usize = 512 * 1024;

/// Maximum accepted base64-encoded `SAMLResponse` form payload size.
pub const MAX_SAML_RESPONSE_B64_BYTES: usize = 700 * 1024;

/// Maximum allowed clock skew for SAML `NotBefore` / `NotOnOrAfter` checks.
pub const SAML_CLOCK_SKEW_SECONDS: i64 = 60;

/// Pending `AuthnRequest` TTL in Redis (10 minutes).
pub const SAML_AUTHN_REQUEST_TTL_SECONDS: u64 = 600;

/// Minimum and maximum Assertion-ID replay cache TTL in Redis.
const MIN_ASSERTION_REPLAY_TTL_SECONDS: u64 = 60;
const MAX_ASSERTION_REPLAY_TTL_SECONDS: u64 = 86_400;

const SAML_PROTOCOL_NS: &str = "urn:oasis:names:tc:SAML:2.0:protocol";
const SAML_ASSERTION_NS: &str = "urn:oasis:names:tc:SAML:2.0:assertion";
const SAML_STATUS_SUCCESS: &str = "urn:oasis:names:tc:SAML:2.0:status:Success";
const SAML_CM_BEARER: &str = "urn:oasis:names:tc:SAML:2.0:cm:bearer";
const SAML_BINDING_HTTP_REDIRECT: &str = "urn:oasis:names:tc:SAML:2.0:bindings:HTTP-Redirect";
const SAML_BINDING_HTTP_POST: &str = "urn:oasis:names:tc:SAML:2.0:bindings:HTTP-POST";
const SAML_NAMEID_EMAIL: &str = "urn:oasis:names:tc:SAML:1.1:nameid-format:emailAddress";

const SIG_ALG_RSA_SHA256: &str = "http://www.w3.org/2001/04/xmldsig-more#rsa-sha256";
const SIG_ALG_ECDSA_SHA256: &str = "http://www.w3.org/2001/04/xmldsig-more#ecdsa-sha256";
const SIG_ALG_ECDSA_SHA384: &str = "http://www.w3.org/2001/04/xmldsig-more#ecdsa-sha384";

const WELL_KNOWN_EMAIL_ATTRIBUTES: &[&str] = &[
  "email",
  "mail",
  "emailAddress",
  "http://schemas.xmlsoap.org/ws/2005/05/identity/claims/emailaddress",
  "http://schemas.xmlsoap.org/ws/2005/05/identity/claims/name",
  "urn:oid:0.9.2342.19200300.100.1.3",
];

const WELL_KNOWN_NAME_ATTRIBUTES: &[&str] = &[
  "displayName",
  "name",
  "cn",
  "http://schemas.microsoft.com/identity/claims/displayname",
  "http://schemas.xmlsoap.org/ws/2005/05/identity/claims/name",
  "urn:oid:2.16.840.1.113730.3.1.241",
  "urn:oid:2.5.4.3",
];

const WELL_KNOWN_GROUP_ATTRIBUTES: &[&str] = &[
  "groups",
  "memberOf",
  "Role",
  "http://schemas.microsoft.com/ws/2008/06/identity/claims/groups",
  "http://schemas.xmlsoap.org/claims/Group",
  "urn:oid:1.3.6.1.4.1.5923.1.5.1.1",
];

#[derive(Debug, Error)]
pub enum SamlError {
  #[error("SAML authentication is not enabled or not completely configured")]
  NotConfigured,
  #[error("invalid SAML configuration: {0}")]
  InvalidConfiguration(String),
  #[error("SAML payload rejected: {0}")]
  UnsafeXml(String),
  #[error("invalid SAML XML: {0}")]
  InvalidXml(String),
  #[error("SAML XML signature verification failed: {0}")]
  InvalidSignature(String),
  #[error("SAML assertion validation failed: {0}")]
  InvalidAssertion(String),
  #[error("unsolicited or expired SAML response (unknown InResponseTo)")]
  UnsolicitedResponse,
  #[error("SAML response RelayState mismatch")]
  RelayStateMismatch,
  #[error("SAML assertion has already been consumed")]
  AssertionReplayed,
  #[error("user account is suspended")]
  UserDisabled,
  #[error("linked user account is no longer operational")]
  UserDeleted,
  #[error("existing account with matching email must be verified before SAML linking")]
  UnverifiedExistingAccount,
  #[error("new user sign-up via SAML is disabled")]
  SignupDisabled,
  #[error("email domain is not permitted for sign-up: {0}")]
  EmailDomainDisallowed(String),
  #[error("SAML state store error: {0}")]
  StateStore(String),
  #[error("authentication storage error: {0}")]
  AuthStorage(String),
}

impl From<AuthError> for SamlError {
  fn from(error: AuthError) -> Self {
    Self::AuthStorage(error.to_string())
  }
}

/// Request state persisted in Redis between `/api/auth/saml/login` and `/api/auth/saml/acs`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PendingSamlRequest {
  pub request_id: String,
  pub relay_state: String,
  pub redirect_uri: Option<String>,
  pub server_resume_path: Option<String>,
  pub sp_entity_id: String,
  pub acs_url: String,
  pub created_at: DateTime<Utc>,
}

/// Result of generating an SP-initiated HTTP-Redirect SAML AuthnRequest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SamlLoginInitiation {
  pub request_id: String,
  pub relay_state: String,
  pub redirect_url: String,
}

/// Verified SAML 2.0 assertion claims extracted strictly from the signature-verified DOM.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedSamlAssertion {
  pub assertion_id: String,
  pub in_response_to: String,
  pub issuer: String,
  pub name_id: String,
  pub email: String,
  pub display_name: Option<String>,
  pub groups: Option<Vec<String>>,
  pub not_on_or_after: DateTime<Utc>,
}

/// Outcome of validating and consuming an incoming SAML ACS POST.
#[derive(Debug, Clone)]
pub struct VerifiedSamlAcs {
  pub assertion: VerifiedSamlAssertion,
  pub pending_request: PendingSamlRequest,
}

/// Outcome of resolving or JIT-provisioning the local account for a verified SAML assertion.
#[derive(Debug, Clone)]
pub struct SamlAccountResolution {
  pub user: AuthUser,
  pub newly_created: bool,
  pub newly_linked: bool,
}

/// Parsed fields imported from an Identity Provider SAML 2.0 metadata XML document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedIdpMetadata {
  pub entity_id: String,
  pub sso_url: String,
  pub signing_certs: Vec<String>,
  pub name_id_formats: Vec<String>,
  pub warnings: Vec<String>,
}

/// Parsed X.509 certificate metadata for Admin diagnostics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SamlCertificateSummary {
  pub subject: String,
  pub issuer: String,
  pub not_before: String,
  pub not_after: String,
  pub sha256_fingerprint: String,
  pub expired: bool,
  pub expires_within_30_days: bool,
}

/// Pure application service owning SAML 2.0 SP login initiation, response
/// verification, replay defense, metadata parsing/generation, and account lifecycle.
#[derive(Clone)]
pub struct SamlService {
  auth_store: Arc<dyn AuthStore>,
  redis: Arc<dyn RedisPort>,
}

impl SamlService {
  pub fn new(auth_store: Arc<dyn AuthStore>, redis: Arc<dyn RedisPort>) -> Self {
    Self { auth_store, redis }
  }

  /// Build standards-compliant SAML 2.0 SP Metadata XML for the current server origin.
  pub fn build_sp_metadata_xml(&self, config: &SamlConfig, server_origin: &str) -> Result<String, SamlError> {
    build_sp_metadata_xml(config, server_origin)
  }

  /// Parse and validate an IdP metadata XML document (`<EntityDescriptor>` or `<EntitiesDescriptor>`).
  pub fn parse_idp_metadata_xml(&self, xml: &str) -> Result<ParsedIdpMetadata, SamlError> {
    parse_idp_metadata_xml(xml)
  }

  /// Initiate an SP-initiated HTTP-Redirect SAML 2.0 login and persist the
  /// single-use `AuthnRequest` state in Redis.
  #[instrument(skip(self, config, redirect_uri, server_resume_path))]
  pub async fn initiate_login(
    &self,
    config: &SamlConfig,
    server_origin: &str,
    redirect_uri: Option<String>,
    server_resume_path: Option<String>,
  ) -> Result<SamlLoginInitiation, SamlError> {
    if !config.is_usable() {
      return Err(SamlError::NotConfigured);
    }

    let sp_entity_id = config.effective_sp_entity_id(server_origin);
    let acs_url = config.acs_url(server_origin);
    let request_id = generate_saml_id();
    let relay_state = generate_hex_token(24);
    let now = Utc::now();

    let authn_request_xml = build_authn_request_xml(
      &request_id,
      &now.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
      config.idp_sso_url.trim(),
      &acs_url,
      &sp_entity_id,
      &config.name_id_format,
    );

    let redirect_url = build_http_redirect_url(
      config.idp_sso_url.trim(),
      &authn_request_xml,
      &relay_state,
      config.sp_private_key.trim(),
    )?;

    let pending = PendingSamlRequest {
      request_id: request_id.clone(),
      relay_state: relay_state.clone(),
      redirect_uri,
      server_resume_path,
      sp_entity_id,
      acs_url,
      created_at: now,
    };
    let serialized =
      serde_json::to_string(&pending).map_err(|e| SamlError::StateStore(format!("serialize pending request: {e}")))?;

    self
      .redis
      .set_string(
        &saml_request_redis_key(&request_id),
        &serialized,
        Some(SAML_AUTHN_REQUEST_TTL_SECONDS),
      )
      .await
      .map_err(|e| SamlError::StateStore(e.to_string()))?;

    Ok(SamlLoginInitiation {
      request_id,
      relay_state,
      redirect_url,
    })
  }

  /// Decode, cryptographically verify, structurally validate, and atomically
  /// consume the pending AuthnRequest + Assertion ID for an ACS POST payload.
  #[instrument(skip(self, config, saml_response_b64, relay_state))]
  pub async fn verify_and_consume_acs(
    &self,
    config: &SamlConfig,
    server_origin: &str,
    saml_response_b64: &str,
    relay_state: Option<&str>,
    now: DateTime<Utc>,
  ) -> Result<VerifiedSamlAcs, SamlError> {
    if !config.is_usable() {
      return Err(SamlError::NotConfigured);
    }

    let trimmed_b64 = saml_response_b64.trim();
    if trimmed_b64.is_empty() || trimmed_b64.len() > MAX_SAML_RESPONSE_B64_BYTES {
      return Err(SamlError::UnsafeXml(
        "SAMLResponse payload is empty or exceeds size limit".to_string(),
      ));
    }

    let cleaned_b64: String = trimmed_b64.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    let decoded = BASE64_STANDARD
      .decode(&cleaned_b64)
      .map_err(|_| SamlError::InvalidXml("SAMLResponse is not valid base64".to_string()))?;
    if decoded.len() > MAX_SAML_XML_BYTES {
      return Err(SamlError::UnsafeXml(
        "decoded SAMLResponse exceeds size limit".to_string(),
      ));
    }
    let xml = String::from_utf8(decoded)
      .map_err(|_| SamlError::InvalidXml("decoded SAMLResponse is not valid UTF-8".to_string()))?;

    let sp_entity_id = config.effective_sp_entity_id(server_origin);
    let acs_url = config.acs_url(server_origin);

    let assertion = verify_response_xml(&xml, config, &sp_entity_id, &acs_url, now)?;

    // Atomically consume the single-use AuthnRequest record from Redis so
    // unsolicited responses and concurrent duplicate ACS posts fail closed.
    let req_key = saml_request_redis_key(&assertion.in_response_to);
    let raw_pending = self
      .redis
      .get_string(&req_key)
      .await
      .map_err(|e| SamlError::StateStore(e.to_string()))?
      .ok_or(SamlError::UnsolicitedResponse)?;

    let pending_request: PendingSamlRequest =
      serde_json::from_str(&raw_pending).map_err(|e| SamlError::StateStore(format!("corrupt pending request: {e}")))?;

    if pending_request.sp_entity_id != sp_entity_id || pending_request.acs_url != acs_url {
      return Err(SamlError::UnsolicitedResponse);
    }

    if !pending_request.relay_state.is_empty() {
      let received = relay_state.unwrap_or("").trim();
      if !constant_time_eq(pending_request.relay_state.as_bytes(), received.as_bytes()) {
        return Err(SamlError::RelayStateMismatch);
      }
    }

    let consumed = self
      .redis
      .compare_and_delete(&req_key, &raw_pending)
      .await
      .map_err(|e| SamlError::StateStore(e.to_string()))?;
    if !consumed {
      return Err(SamlError::UnsolicitedResponse);
    }

    // Track Assertion ID until NotOnOrAfter (+ clock skew) to prevent replay.
    let replay_ttl = compute_assertion_replay_ttl(now, assertion.not_on_or_after);
    let replay_key = saml_assertion_replay_redis_key(&assertion.assertion_id);
    let fresh = self
      .redis
      .setnx_string(&replay_key, "1", Some(replay_ttl))
      .await
      .map_err(|e| SamlError::StateStore(e.to_string()))?;
    if !fresh {
      return Err(SamlError::AssertionReplayed);
    }

    Ok(VerifiedSamlAcs {
      assertion,
      pending_request,
    })
  }

  /// Resolve an existing SAML-linked user, link an existing verified-email user,
  /// or JIT-provision a new user gated by `config.allow_signup` and global signup policy.
  #[instrument(skip(self, config, assertion, email_domain_error))]
  pub async fn resolve_or_provision_user(
    &self,
    config: &SamlConfig,
    assertion: &VerifiedSamlAssertion,
    global_signup_allowed: bool,
    email_domain_error: Option<String>,
  ) -> Result<SamlAccountResolution, SamlError> {
    if let Some(connected) = self
      .auth_store
      .get_connected_account(SAML_PROVIDER_NAME, &assertion.name_id)
      .await?
    {
      let user = self
        .auth_store
        .get_user_by_id(connected.user_id)
        .await?
        .ok_or(SamlError::UserDeleted)?;
      if user.disabled {
        warn!(user_id = %user.id, "SAML sign-in rejected for suspended linked account");
        return Err(SamlError::UserDisabled);
      }
      return Ok(SamlAccountResolution {
        user,
        newly_created: false,
        newly_linked: false,
      });
    }

    // No existing SAML connected account — check for an existing local user by email.
    if let Some(existing) = self.auth_store.get_user_by_email(&assertion.email).await? {
      if existing.disabled {
        warn!(user_id = %existing.id, "SAML sign-in rejected for suspended matching-email account");
        return Err(SamlError::UserDisabled);
      }
      if existing.email_verified_at.is_none() {
        warn!(
          user_id = %existing.id,
          "SAML account linking rejected because matching local account email is unverified"
        );
        return Err(SamlError::UnverifiedExistingAccount);
      }
      self
        .auth_store
        .create_connected_account(NewConnectedAccount {
          user_id: existing.id,
          provider: SAML_PROVIDER_NAME.to_string(),
          provider_account_id: assertion.name_id.clone(),
          access_token: None,
          refresh_token: None,
          expires_at: None,
        })
        .await?;
      return Ok(SamlAccountResolution {
        user: existing,
        newly_created: false,
        newly_linked: true,
      });
    }

    // Brand-new user: enforce both SAML-specific and global signup gates.
    if !config.allow_signup || !global_signup_allowed {
      return Err(SamlError::SignupDisabled);
    }
    if let Some(reason) = email_domain_error {
      return Err(SamlError::EmailDomainDisallowed(reason));
    }

    let mut user = self
      .auth_store
      .fulfill_user(&assertion.email, assertion.display_name.as_deref(), None)
      .await?;
    if user.disabled {
      return Err(SamlError::UserDisabled);
    }
    let now = Utc::now();
    if user.email_verified_at.is_none() {
      self.auth_store.set_email_verified(user.id, now).await?;
      user.email_verified_at = Some(now);
    }
    self
      .auth_store
      .create_connected_account(NewConnectedAccount {
        user_id: user.id,
        provider: SAML_PROVIDER_NAME.to_string(),
        provider_account_id: assertion.name_id.clone(),
        access_token: None,
        refresh_token: None,
        expires_at: None,
      })
      .await?;

    Ok(SamlAccountResolution {
      user,
      newly_created: true,
      newly_linked: true,
    })
  }
}

// ─── Pure XML / XML-DSig / SAML helpers ──────────────────────────────────────

/// Reject DTD declarations, external/internal entities, and NUL bytes before parsing.
pub fn reject_unsafe_xml(xml: &str) -> Result<(), SamlError> {
  if xml.is_empty() || xml.len() > MAX_SAML_XML_BYTES {
    return Err(SamlError::UnsafeXml(
      "XML document is empty or exceeds maximum allowed size".to_string(),
    ));
  }
  if xml.bytes().any(|b| b == 0) {
    return Err(SamlError::UnsafeXml("XML document contains NUL bytes".to_string()));
  }
  let upper = xml.to_ascii_uppercase();
  for forbidden in ["<!DOCTYPE", "<!ENTITY", "<!ELEMENT", "<!ATTLIST"] {
    if upper.contains(forbidden) {
      return Err(SamlError::UnsafeXml(format!(
        "DTD/entity declaration ({forbidden}) is forbidden in SAML XML"
      )));
    }
  }
  Ok(())
}

/// Build standards-compliant SAML 2.0 SP Metadata XML (`<md:EntityDescriptor>`).
pub fn build_sp_metadata_xml(config: &SamlConfig, server_origin: &str) -> Result<String, SamlError> {
  let sp_entity_id = config.effective_sp_entity_id(server_origin);
  let acs_url = config.acs_url(server_origin);
  let authn_requests_signed = !config.sp_private_key.trim().is_empty();

  let mut key_descriptor = String::new();
  if !config.sp_signing_cert.trim().is_empty() {
    let der = decode_x509_der(&config.sp_signing_cert)?;
    let cert_b64 = BASE64_STANDARD.encode(&der);
    key_descriptor = format!(
      r#"    <md:KeyDescriptor use="signing">
      <ds:KeyInfo xmlns:ds="http://www.w3.org/2000/09/xmldsig#">
        <ds:X509Data>
          <ds:X509Certificate>{cert_b64}</ds:X509Certificate>
        </ds:X509Data>
      </ds:KeyInfo>
    </md:KeyDescriptor>
"#
    );
  }

  Ok(format!(
    r#"<?xml version="1.0" encoding="UTF-8"?>
<md:EntityDescriptor xmlns:md="urn:oasis:names:tc:SAML:2.0:metadata" entityID="{entity_id}">
  <md:SPSSODescriptor AuthnRequestsSigned="{authn_signed}" WantAssertionsSigned="true" protocolSupportEnumeration="urn:oasis:names:tc:SAML:2.0:protocol">
{key_descriptor}    <md:NameIDFormat>{name_id_format}</md:NameIDFormat>
    <md:AssertionConsumerService Binding="{http_post}" Location="{acs_url}" index="0" isDefault="true"/>
  </md:SPSSODescriptor>
</md:EntityDescriptor>
"#,
    entity_id = xml_escape(&sp_entity_id),
    authn_signed = if authn_requests_signed { "true" } else { "false" },
    key_descriptor = key_descriptor,
    name_id_format = xml_escape(config.name_id_format.trim()),
    http_post = SAML_BINDING_HTTP_POST,
    acs_url = xml_escape(&acs_url),
  ))
}

/// Parse an IdP metadata XML document (`<EntityDescriptor>` or `<EntitiesDescriptor>`).
pub fn parse_idp_metadata_xml(xml: &str) -> Result<ParsedIdpMetadata, SamlError> {
  reject_unsafe_xml(xml)?;
  let parsed = EntityDescriptorType::from_str(xml)
    .map_err(|error| SamlError::InvalidXml(format!("failed to parse SAML IdP metadata XML: {error}")))?;

  let mut warnings = Vec::new();
  for (descriptor, _effective_valid_until) in parsed.iter() {
    let Some(idp_sso) = descriptor.idp_sso_descriptors.first() else {
      continue;
    };
    let entity_id = descriptor.entity_id.trim().to_string();
    if entity_id.is_empty() {
      continue;
    }

    let sso_url = idp_sso
      .single_sign_on_services
      .iter()
      .find(|ep| ep.binding == SAML_BINDING_HTTP_REDIRECT)
      .or_else(|| {
        idp_sso
          .single_sign_on_services
          .iter()
          .find(|ep| ep.binding == SAML_BINDING_HTTP_POST)
      })
      .map(|ep| ep.location.trim().to_string())
      .ok_or_else(|| {
        SamlError::InvalidXml(
          "IdP metadata does not contain an HTTP-Redirect or HTTP-POST SingleSignOnService".to_string(),
        )
      })?;

    myoxus_contracts::saml_config::validate_saml_https_url("idpSsoUrl", &sso_url, true)
      .map_err(|e| SamlError::InvalidConfiguration(e.to_string()))?;

    let mut signing_certs = Vec::new();
    let mut seen = HashSet::new();
    for kd in &idp_sso.key_descriptors {
      if !kd.is_signing() {
        continue;
      }
      for x509_data in &kd.key_info.x509_data {
        for raw_cert in &x509_data.certificates {
          let der = decode_x509_der(raw_cert)?;
          // Validate the certificate cryptographically before accepting it.
          key_loader::load_x509_cert_der(&der)
            .map_err(|e| SamlError::InvalidConfiguration(format!("unusable IdP X.509 signing certificate: {e}")))?;
          let pem = der_to_pem_certificate(&der);
          if seen.insert(pem.clone()) {
            signing_certs.push(pem);
          }
        }
      }
    }

    if signing_certs.is_empty() {
      return Err(SamlError::InvalidXml(
        "IdP metadata contains no usable X.509 signing certificates".to_string(),
      ));
    }

    if idp_sso
      .single_sign_on_services
      .iter()
      .all(|ep| ep.binding != SAML_BINDING_HTTP_REDIRECT)
    {
      warnings.push("IdP metadata did not advertise HTTP-Redirect SSO binding; selected HTTP-POST URL".to_string());
    }

    return Ok(ParsedIdpMetadata {
      entity_id,
      sso_url,
      signing_certs,
      name_id_formats: idp_sso
        .name_id_formats
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect(),
      warnings,
    });
  }

  Err(SamlError::InvalidXml(
    "metadata XML does not contain an EntityDescriptor with an IDPSSODescriptor".to_string(),
  ))
}

/// Cryptographically verify a SAML 2.0 XML `<Response>` and extract validated claims
/// from the **same** parsed `uppsala::Document`.
pub fn verify_response_xml(
  xml: &str,
  config: &SamlConfig,
  sp_entity_id: &str,
  acs_url: &str,
  now: DateTime<Utc>,
) -> Result<VerifiedSamlAssertion, SamlError> {
  reject_unsafe_xml(xml)?;

  let doc = uppsala::parse(xml).map_err(|e| SamlError::InvalidXml(format!("malformed SAML XML: {e}")))?;
  let root = doc
    .document_element()
    .ok_or_else(|| SamlError::InvalidXml("SAML XML has no root element".to_string()))?;

  if !is_element_ns(&doc, root, SAML_PROTOCOL_NS, "Response") {
    return Err(SamlError::InvalidAssertion(
      "SAML root element must be {urn:oasis:names:tc:SAML:2.0:protocol}Response".to_string(),
    ));
  }

  // Reject EncryptedAssertion explicitly so it is never silently ignored.
  if doc
    .descendants(root)
    .into_iter()
    .any(|node| is_element_ns(&doc, node, SAML_ASSERTION_NS, "EncryptedAssertion"))
  {
    return Err(SamlError::InvalidAssertion(
      "EncryptedAssertion is not supported; configure the IdP to send signed unencrypted assertions over HTTPS"
        .to_string(),
    ));
  }

  // Verify every configured IdP signing certificate into a single trusted KeysManager.
  let keys_manager = build_trusted_keys_manager(&config.idp_signing_certs)?;
  let dsig_ctx = DsigContext::new(keys_manager);

  let verify_results = bergshamra_dsig::verify::verify_all_document_with_source(&dsig_ctx, &doc, Some(xml))
    .map_err(|e| SamlError::InvalidSignature(format!("XML-DSig verification error: {e}")))?;

  if verify_results.is_empty() {
    return Err(SamlError::InvalidSignature(
      "SAML response contains no XML digital signature".to_string(),
    ));
  }

  let mut verified_targets = HashSet::new();
  for result in &verify_results {
    match result {
      VerifyResult::Valid { references, .. } => {
        if !result.all_reference_digests_verified() {
          return Err(SamlError::InvalidSignature(
            "XML signature contains unverified reference digests".to_string(),
          ));
        }
        for reference in references {
          if let Some(target) = reference.resolved_node {
            verified_targets.insert(target);
          }
        }
      }
      VerifyResult::Invalid { reason } => {
        return Err(SamlError::InvalidSignature(format!("invalid XML signature: {reason}")));
      }
    }
  }

  // Enforce single-Assertion topology (anti-XSW): exactly one Assertion anywhere
  // in the entire document, and it must be a direct child of <Response>.
  let all_assertions: Vec<NodeId> = doc
    .descendants(root)
    .into_iter()
    .filter(|&node| is_element_ns(&doc, node, SAML_ASSERTION_NS, "Assertion"))
    .collect();
  if all_assertions.len() != 1 {
    return Err(SamlError::InvalidAssertion(format!(
      "expected exactly 1 SAML Assertion, found {}",
      all_assertions.len()
    )));
  }
  let assertion_node = all_assertions[0];
  let direct_assertions: Vec<NodeId> = direct_child_elements_ns(&doc, root, SAML_ASSERTION_NS, "Assertion");
  if direct_assertions != vec![assertion_node] {
    return Err(SamlError::InvalidSignature(
      "SAML Assertion must be a direct child of Response (XML Signature Wrapping rejected)".to_string(),
    ));
  }

  let response_signed = verified_targets.contains(&root);
  let assertion_signed = verified_targets.contains(&assertion_node);
  if !response_signed && !assertion_signed {
    return Err(SamlError::InvalidSignature(
      "verified XML signature does not cover the SAML Response or Assertion".to_string(),
    ));
  }

  // Validate <Status>/<StatusCode Value="Success"/>
  let status_node = direct_child_elements_ns(&doc, root, SAML_PROTOCOL_NS, "Status")
    .into_iter()
    .next()
    .ok_or_else(|| SamlError::InvalidAssertion("SAML Response missing <Status>".to_string()))?;
  let status_code_node = direct_child_elements_ns(&doc, status_node, SAML_PROTOCOL_NS, "StatusCode")
    .into_iter()
    .next()
    .ok_or_else(|| SamlError::InvalidAssertion("SAML Response missing <StatusCode>".to_string()))?;
  let status_value = doc.get_attribute(status_code_node, "Value").unwrap_or("").trim();
  if status_value != SAML_STATUS_SUCCESS {
    return Err(SamlError::InvalidAssertion(format!(
      "SAML authentication failed with status '{status_value}'"
    )));
  }

  // Validate Response/@Destination and Response/@InResponseTo.
  let response_destination = doc.get_attribute(root, "Destination").map(str::trim);
  if let Some(dest) = response_destination {
    if dest != acs_url {
      return Err(SamlError::InvalidAssertion(
        "SAML Response Destination does not match ACS URL".to_string(),
      ));
    }
  } else if response_signed {
    return Err(SamlError::InvalidAssertion(
      "signed SAML Response must include Destination matching ACS URL".to_string(),
    ));
  }

  let response_in_response_to = doc
    .get_attribute(root, "InResponseTo")
    .map(str::trim)
    .filter(|value| !value.is_empty())
    .ok_or(SamlError::UnsolicitedResponse)?
    .to_string();

  let expected_idp = config.idp_entity_id.trim();
  if let Some(response_issuer_node) = direct_child_elements_ns(&doc, root, SAML_ASSERTION_NS, "Issuer")
    .into_iter()
    .next()
  {
    let response_issuer = strict_element_text(&doc, response_issuer_node)?;
    if response_issuer != expected_idp {
      return Err(SamlError::InvalidAssertion(
        "SAML Response Issuer does not match configured IdP Entity ID".to_string(),
      ));
    }
  }

  // Validate Assertion/@ID and Assertion/<Issuer>.
  let assertion_id = doc
    .get_attribute(assertion_node, "ID")
    .map(str::trim)
    .filter(|value| !value.is_empty())
    .ok_or_else(|| SamlError::InvalidAssertion("SAML Assertion missing ID attribute".to_string()))?
    .to_string();

  let assertion_issuer_node = direct_child_elements_ns(&doc, assertion_node, SAML_ASSERTION_NS, "Issuer")
    .into_iter()
    .next()
    .ok_or_else(|| SamlError::InvalidAssertion("SAML Assertion missing <Issuer>".to_string()))?;
  let assertion_issuer = strict_element_text(&doc, assertion_issuer_node)?;
  if assertion_issuer != expected_idp {
    return Err(SamlError::InvalidAssertion(
      "SAML Assertion Issuer does not match configured IdP Entity ID".to_string(),
    ));
  }

  // Validate <Subject>/<NameID> and Bearer <SubjectConfirmationData>.
  let subject_node = direct_child_elements_ns(&doc, assertion_node, SAML_ASSERTION_NS, "Subject")
    .into_iter()
    .next()
    .ok_or_else(|| SamlError::InvalidAssertion("SAML Assertion missing <Subject>".to_string()))?;
  let name_id_node = direct_child_elements_ns(&doc, subject_node, SAML_ASSERTION_NS, "NameID")
    .into_iter()
    .next()
    .ok_or_else(|| SamlError::InvalidAssertion("SAML Assertion missing <NameID>".to_string()))?;
  let name_id_format = doc.get_attribute(name_id_node, "Format").map(str::trim);
  let name_id = strict_element_text(&doc, name_id_node)?;
  if name_id.is_empty() {
    return Err(SamlError::InvalidAssertion(
      "SAML Assertion <NameID> is empty".to_string(),
    ));
  }

  let confirmations = direct_child_elements_ns(&doc, subject_node, SAML_ASSERTION_NS, "SubjectConfirmation");
  let mut bearer_confirmed_not_on_or_after: Option<DateTime<Utc>> = None;
  for conf in confirmations {
    if doc.get_attribute(conf, "Method").map(str::trim) != Some(SAML_CM_BEARER) {
      continue;
    }
    let Some(data) = direct_child_elements_ns(&doc, conf, SAML_ASSERTION_NS, "SubjectConfirmationData")
      .into_iter()
      .next()
    else {
      continue;
    };
    let recipient = doc.get_attribute(data, "Recipient").map(str::trim).unwrap_or("");
    if recipient != acs_url {
      return Err(SamlError::InvalidAssertion(
        "SAML SubjectConfirmationData Recipient does not match ACS URL".to_string(),
      ));
    }
    let scd_in_response_to = doc
      .get_attribute(data, "InResponseTo")
      .map(str::trim)
      .filter(|value| !value.is_empty())
      .ok_or(SamlError::UnsolicitedResponse)?;
    if scd_in_response_to != response_in_response_to {
      return Err(SamlError::InvalidAssertion(
        "SAML SubjectConfirmationData InResponseTo does not match Response InResponseTo".to_string(),
      ));
    }
    let scd_not_on_or_after_str = doc
      .get_attribute(data, "NotOnOrAfter")
      .map(str::trim)
      .filter(|value| !value.is_empty())
      .ok_or_else(|| SamlError::InvalidAssertion("SAML SubjectConfirmationData missing NotOnOrAfter".to_string()))?;
    let scd_not_on_or_after = parse_saml_timestamp(scd_not_on_or_after_str, "SubjectConfirmationData/@NotOnOrAfter")?;
    if now >= scd_not_on_or_after + Duration::seconds(SAML_CLOCK_SKEW_SECONDS) {
      return Err(SamlError::InvalidAssertion(
        "SAML SubjectConfirmationData has expired".to_string(),
      ));
    }
    if let Some(not_before_str) = doc.get_attribute(data, "NotBefore").map(str::trim) {
      let not_before = parse_saml_timestamp(not_before_str, "SubjectConfirmationData/@NotBefore")?;
      if now + Duration::seconds(SAML_CLOCK_SKEW_SECONDS) < not_before {
        return Err(SamlError::InvalidAssertion(
          "SAML SubjectConfirmationData is not yet valid".to_string(),
        ));
      }
    }
    bearer_confirmed_not_on_or_after = Some(scd_not_on_or_after);
    break;
  }
  let scd_expiry = bearer_confirmed_not_on_or_after.ok_or_else(|| {
    SamlError::InvalidAssertion("SAML Assertion missing valid bearer SubjectConfirmationData".to_string())
  })?;

  // Validate <Conditions> (NotBefore, NotOnOrAfter, AudienceRestriction).
  let conditions_node = direct_child_elements_ns(&doc, assertion_node, SAML_ASSERTION_NS, "Conditions")
    .into_iter()
    .next()
    .ok_or_else(|| SamlError::InvalidAssertion("SAML Assertion missing <Conditions>".to_string()))?;

  if let Some(not_before_str) = doc.get_attribute(conditions_node, "NotBefore").map(str::trim) {
    let not_before = parse_saml_timestamp(not_before_str, "Conditions/@NotBefore")?;
    if now + Duration::seconds(SAML_CLOCK_SKEW_SECONDS) < not_before {
      return Err(SamlError::InvalidAssertion(
        "SAML Assertion Conditions/@NotBefore is in the future".to_string(),
      ));
    }
  }
  let cond_not_on_or_after_str = doc
    .get_attribute(conditions_node, "NotOnOrAfter")
    .map(str::trim)
    .filter(|value| !value.is_empty())
    .ok_or_else(|| SamlError::InvalidAssertion("SAML Conditions missing NotOnOrAfter".to_string()))?;
  let cond_not_on_or_after = parse_saml_timestamp(cond_not_on_or_after_str, "Conditions/@NotOnOrAfter")?;
  if now >= cond_not_on_or_after + Duration::seconds(SAML_CLOCK_SKEW_SECONDS) {
    return Err(SamlError::InvalidAssertion("SAML Assertion has expired".to_string()));
  }

  let audience_restrictions = direct_child_elements_ns(&doc, conditions_node, SAML_ASSERTION_NS, "AudienceRestriction");
  if audience_restrictions.is_empty() {
    return Err(SamlError::InvalidAssertion(
      "SAML Conditions missing <AudienceRestriction>".to_string(),
    ));
  }
  for restriction in audience_restrictions {
    let audiences = direct_child_elements_ns(&doc, restriction, SAML_ASSERTION_NS, "Audience");
    let mut matched = false;
    for audience_node in audiences {
      let audience = strict_element_text(&doc, audience_node)?;
      if audience == sp_entity_id {
        matched = true;
        break;
      }
    }
    if !matched {
      return Err(SamlError::InvalidAssertion(
        "SAML Assertion Audience does not include this SP Entity ID".to_string(),
      ));
    }
  }

  // Extract attributes from <AttributeStatement> using comment-immune strict text reads.
  let mut email_values = Vec::new();
  let mut name_values = Vec::new();
  let mut groups_attribute_seen = false;
  let mut group_values = Vec::new();

  for stmt in direct_child_elements_ns(&doc, assertion_node, SAML_ASSERTION_NS, "AttributeStatement") {
    for attr in direct_child_elements_ns(&doc, stmt, SAML_ASSERTION_NS, "Attribute") {
      let attr_name = doc.get_attribute(attr, "Name").map(str::trim).unwrap_or("");
      let friendly_name = doc.get_attribute(attr, "FriendlyName").map(str::trim).unwrap_or("");

      let is_email = matches_attribute(
        attr_name,
        friendly_name,
        &config.attribute_mapping.email,
        DEFAULT_SAML_EMAIL_ATTRIBUTE,
        WELL_KNOWN_EMAIL_ATTRIBUTES,
      );
      let is_name = matches_attribute(
        attr_name,
        friendly_name,
        &config.attribute_mapping.name,
        DEFAULT_SAML_NAME_ATTRIBUTE,
        WELL_KNOWN_NAME_ATTRIBUTES,
      );
      let is_groups = matches_attribute(
        attr_name,
        friendly_name,
        &config.attribute_mapping.groups,
        DEFAULT_SAML_GROUPS_ATTRIBUTE,
        WELL_KNOWN_GROUP_ATTRIBUTES,
      );

      if !is_email && !is_name && !is_groups {
        continue;
      }

      if is_groups {
        groups_attribute_seen = true;
      }

      for value_node in direct_child_elements_ns(&doc, attr, SAML_ASSERTION_NS, "AttributeValue") {
        let value = strict_element_text(&doc, value_node)?;
        if value.is_empty() {
          continue;
        }
        if is_email {
          email_values.push(value.clone());
        }
        if is_name {
          name_values.push(value.clone());
        }
        if is_groups && let Some(normalized) = normalize_group_name(&value) {
          group_values.push(normalized);
        }
      }
    }
  }

  let email = email_values
    .into_iter()
    .find(|v| is_plausible_email(v))
    .or_else(|| {
      if name_id_format == Some(SAML_NAMEID_EMAIL) || is_plausible_email(&name_id) {
        Some(name_id.clone())
      } else {
        None
      }
    })
    .ok_or_else(|| SamlError::InvalidAssertion("SAML Assertion does not provide a valid email address".to_string()))?
    .to_ascii_lowercase();

  let display_name = name_values.into_iter().next();
  let groups = if groups_attribute_seen {
    Some(group_values)
  } else {
    None
  };

  let replay_until = cond_not_on_or_after.max(scd_expiry);

  Ok(VerifiedSamlAssertion {
    assertion_id,
    in_response_to: response_in_response_to,
    issuer: assertion_issuer,
    name_id,
    email,
    display_name,
    groups,
    not_on_or_after: replay_until,
  })
}

/// Inspect one X.509 certificate (PEM or raw base64 DER) for Admin diagnostics.
pub fn inspect_x509_certificate(raw: &str, now: DateTime<Utc>) -> Result<SamlCertificateSummary, SamlError> {
  let der = decode_x509_der(raw)?;
  // Also confirm bergshamra-keys can extract a usable verification key.
  key_loader::load_x509_cert_der(&der)
    .map_err(|e| SamlError::InvalidConfiguration(format!("unsupported certificate key: {e}")))?;

  let (_, cert) = x509_parser::parse_x509_certificate(&der)
    .map_err(|e| SamlError::InvalidConfiguration(format!("invalid X.509 certificate: {e}")))?;

  let not_before_ts = cert.validity().not_before.timestamp();
  let not_after_ts = cert.validity().not_after.timestamp();
  let not_before = DateTime::from_timestamp(not_before_ts, 0)
    .map(|dt| dt.to_rfc3339())
    .unwrap_or_else(|| cert.validity().not_before.to_string());
  let not_after_dt = DateTime::from_timestamp(not_after_ts, 0);
  let not_after = not_after_dt
    .map(|dt| dt.to_rfc3339())
    .unwrap_or_else(|| cert.validity().not_after.to_string());
  let expired = not_after_dt.is_some_and(|dt| dt <= now);
  let expires_within_30_days = not_after_dt.is_some_and(|dt| dt > now && dt <= now + Duration::days(30));

  let mut hasher = Sha256::new();
  hasher.update(&der);
  let digest = hasher.finalize();
  let sha256_fingerprint = digest
    .iter()
    .map(|byte| format!("{byte:02X}"))
    .collect::<Vec<_>>()
    .join(":");

  Ok(SamlCertificateSummary {
    subject: cert.subject().to_string(),
    issuer: cert.issuer().to_string(),
    not_before,
    not_after,
    sha256_fingerprint,
    expired,
    expires_within_30_days,
  })
}

/// Verify that an optional SP signing certificate and SP private key parse
/// cleanly and match the same public key (SPKI DER equality).
pub fn verify_sp_signing_keypair(sp_signing_cert: &str, sp_private_key: &str) -> Result<(), SamlError> {
  let has_cert = !sp_signing_cert.trim().is_empty();
  let has_key = !sp_private_key.trim().is_empty();
  if !has_cert && !has_key {
    return Ok(());
  }
  if has_key {
    let key = key_loader::load_pem_auto(sp_private_key.trim().as_bytes(), None)
      .map_err(|e| SamlError::InvalidConfiguration(format!("invalid SP private key: {e}")))?;
    if !key.data.has_private_key() {
      return Err(SamlError::InvalidConfiguration(
        "auth.saml.sp_private_key does not contain a private key".to_string(),
      ));
    }
    if has_cert {
      let cert_der = decode_x509_der(sp_signing_cert)?;
      let cert_key = key_loader::load_x509_cert_der(&cert_der)
        .map_err(|e| SamlError::InvalidConfiguration(format!("invalid SP signing certificate: {e}")))?;
      let key_spki = key.data.to_spki_der();
      let cert_spki = cert_key.data.to_spki_der();
      if key_spki.is_none() || key_spki != cert_spki {
        return Err(SamlError::InvalidConfiguration(
          "auth.saml.sp_signing_cert does not match auth.saml.sp_private_key".to_string(),
        ));
      }
    }
  } else if has_cert {
    let cert_der = decode_x509_der(sp_signing_cert)?;
    key_loader::load_x509_cert_der(&cert_der)
      .map_err(|e| SamlError::InvalidConfiguration(format!("invalid SP signing certificate: {e}")))?;
  }
  Ok(())
}

// ─── Internal helpers ────────────────────────────────────────────────────────

fn build_trusted_keys_manager(certs: &[String]) -> Result<KeysManager, SamlError> {
  let mut manager = KeysManager::new();
  let mut loaded = 0usize;
  for raw in certs {
    if raw.trim().is_empty() {
      continue;
    }
    let der = decode_x509_der(raw)?;
    let key = key_loader::load_x509_cert_der(&der)
      .map_err(|e| SamlError::InvalidConfiguration(format!("failed to load IdP X.509 signing certificate: {e}")))?;
    manager.add_key(key);
    loaded += 1;
  }
  if loaded == 0 {
    return Err(SamlError::InvalidConfiguration(
      "at least one trusted IdP X.509 signing certificate is required".to_string(),
    ));
  }
  Ok(manager)
}

fn decode_x509_der(raw: &str) -> Result<Vec<u8>, SamlError> {
  let trimmed = raw.trim();
  let b64: String = if trimmed.contains("-----BEGIN CERTIFICATE-----") {
    trimmed
      .lines()
      .map(str::trim)
      .filter(|line| !line.starts_with("-----BEGIN ") && !line.starts_with("-----END ") && !line.is_empty())
      .collect()
  } else {
    trimmed.chars().filter(|c| !c.is_ascii_whitespace()).collect()
  };
  BASE64_STANDARD
    .decode(&b64)
    .map_err(|_| SamlError::InvalidConfiguration("X.509 certificate is not valid PEM/base64 DER".to_string()))
}

fn der_to_pem_certificate(der: &[u8]) -> String {
  let b64 = BASE64_STANDARD.encode(der);
  let mut pem = String::from("-----BEGIN CERTIFICATE-----\n");
  for chunk in b64.as_bytes().chunks(64) {
    if let Ok(line) = std::str::from_utf8(chunk) {
      pem.push_str(line);
      pem.push('\n');
    }
  }
  pem.push_str("-----END CERTIFICATE-----");
  pem
}

fn decode_private_key_pkcs8_der(pem: &str) -> Result<Vec<u8>, SamlError> {
  let trimmed = pem.trim();
  let b64: String = trimmed
    .lines()
    .map(str::trim)
    .filter(|line| !line.starts_with("-----BEGIN ") && !line.starts_with("-----END ") && !line.is_empty())
    .collect();
  BASE64_STANDARD
    .decode(&b64)
    .map_err(|_| SamlError::InvalidConfiguration("SP private key is not valid PEM".to_string()))
}

fn build_authn_request_xml(
  request_id: &str,
  issue_instant: &str,
  destination: &str,
  acs_url: &str,
  sp_entity_id: &str,
  name_id_format: &str,
) -> String {
  format!(
    r#"<samlp:AuthnRequest xmlns:samlp="urn:oasis:names:tc:SAML:2.0:protocol" xmlns:saml="urn:oasis:names:tc:SAML:2.0:assertion" ID="{id}" Version="2.0" IssueInstant="{instant}" Destination="{destination}" ProtocolBinding="{binding}" AssertionConsumerServiceURL="{acs_url}"><saml:Issuer>{issuer}</saml:Issuer><samlp:NameIDPolicy Format="{name_id_format}" AllowCreate="true"/></samlp:AuthnRequest>"#,
    id = xml_escape(request_id),
    instant = xml_escape(issue_instant),
    destination = xml_escape(destination),
    binding = SAML_BINDING_HTTP_POST,
    acs_url = xml_escape(acs_url),
    issuer = xml_escape(sp_entity_id),
    name_id_format = xml_escape(name_id_format.trim()),
  )
}

fn build_http_redirect_url(
  idp_sso_url: &str,
  authn_request_xml: &str,
  relay_state: &str,
  sp_private_key_pem: &str,
) -> Result<String, SamlError> {
  let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
  encoder
    .write_all(authn_request_xml.as_bytes())
    .map_err(|e| SamlError::InvalidXml(format!("failed to deflate AuthnRequest: {e}")))?;
  let deflated = encoder
    .finish()
    .map_err(|e| SamlError::InvalidXml(format!("failed to finalize deflated AuthnRequest: {e}")))?;
  let encoded_request = BASE64_STANDARD.encode(&deflated);

  let mut query = format!(
    "SAMLRequest={}&RelayState={}",
    urlencoding::encode(&encoded_request),
    urlencoding::encode(relay_state)
  );

  if !sp_private_key_pem.is_empty() {
    let (sig_alg, signature_b64) = sign_redirect_query(&query, sp_private_key_pem)?;
    query.push_str(&format!(
      "&SigAlg={}&Signature={}",
      urlencoding::encode(sig_alg),
      urlencoding::encode(&signature_b64)
    ));
  }

  let separator = if idp_sso_url.contains('?') { '&' } else { '?' };
  Ok(format!("{idp_sso_url}{separator}{query}"))
}

fn sign_redirect_query(base_query: &str, sp_private_key_pem: &str) -> Result<(&'static str, String), SamlError> {
  let pkcs8_der = decode_private_key_pkcs8_der(sp_private_key_pem)?;
  let rng = SystemRandom::new();

  if let Ok(rsa_key) = RsaKeyPair::from_pkcs8(&pkcs8_der) {
    let to_sign = format!("{base_query}&SigAlg={}", urlencoding::encode(SIG_ALG_RSA_SHA256));
    let mut sig = vec![0u8; rsa_key.public_modulus_len()];
    rsa_key
      .sign(&RSA_PKCS1_SHA256, &rng, to_sign.as_bytes(), &mut sig)
      .map_err(|_| SamlError::InvalidConfiguration("RSA AuthnRequest signing failed".to_string()))?;
    return Ok((SIG_ALG_RSA_SHA256, BASE64_STANDARD.encode(&sig)));
  }

  if let Ok(ec_key) = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &pkcs8_der) {
    let to_sign = format!("{base_query}&SigAlg={}", urlencoding::encode(SIG_ALG_ECDSA_SHA256));
    let sig = ec_key
      .sign(&rng, to_sign.as_bytes())
      .map_err(|_| SamlError::InvalidConfiguration("ECDSA P-256 AuthnRequest signing failed".to_string()))?;
    return Ok((SIG_ALG_ECDSA_SHA256, BASE64_STANDARD.encode(sig.as_ref())));
  }

  if let Ok(ec_key) = EcdsaKeyPair::from_pkcs8(&ECDSA_P384_SHA384_ASN1_SIGNING, &pkcs8_der) {
    let to_sign = format!("{base_query}&SigAlg={}", urlencoding::encode(SIG_ALG_ECDSA_SHA384));
    let sig = ec_key
      .sign(&rng, to_sign.as_bytes())
      .map_err(|_| SamlError::InvalidConfiguration("ECDSA P-384 AuthnRequest signing failed".to_string()))?;
    return Ok((SIG_ALG_ECDSA_SHA384, BASE64_STANDARD.encode(sig.as_ref())));
  }

  Err(SamlError::InvalidConfiguration(
    "SP private key must be an RSA or ECDSA (P-256/P-384) PKCS#8 PEM key".to_string(),
  ))
}

fn is_element_ns(doc: &Document<'_>, node: NodeId, expected_ns: &str, expected_local: &str) -> bool {
  doc
    .element(node)
    .is_some_and(|el| el.name.namespace_uri.as_deref() == Some(expected_ns) && el.name.local_name == expected_local)
}

fn direct_child_elements_ns(
  doc: &Document<'_>,
  parent: NodeId,
  expected_ns: &str,
  expected_local: &str,
) -> Vec<NodeId> {
  doc
    .children(parent)
    .into_iter()
    .filter(|&child| is_element_ns(doc, child, expected_ns, expected_local))
    .collect()
}

/// Read text content of a SAML identity/claim leaf element while explicitly
/// rejecting XML comments, child elements, and processing instructions
/// (prevents SAML XML comment-splitting vulnerabilities).
fn strict_element_text(doc: &Document<'_>, node: NodeId) -> Result<String, SamlError> {
  let mut text = String::new();
  for child in doc.children(node) {
    match doc.node_kind(child) {
      Some(NodeKind::Text(t)) | Some(NodeKind::CData(t)) => text.push_str(t),
      Some(NodeKind::Comment(_)) => {
        return Err(SamlError::UnsafeXml(
          "XML comments inside SAML identity/claim elements are forbidden".to_string(),
        ));
      }
      Some(NodeKind::Element(_)) | Some(NodeKind::ProcessingInstruction(_)) => {
        return Err(SamlError::UnsafeXml(
          "unexpected nested element or processing instruction inside SAML value".to_string(),
        ));
      }
      _ => {}
    }
  }
  Ok(text.trim().to_string())
}

fn parse_saml_timestamp(raw: &str, field: &str) -> Result<DateTime<Utc>, SamlError> {
  DateTime::parse_from_rfc3339(raw)
    .map(|dt| dt.with_timezone(&Utc))
    .map_err(|_| SamlError::InvalidAssertion(format!("invalid RFC 3339 timestamp in {field}")))
}

fn matches_attribute(
  attr_name: &str,
  friendly_name: &str,
  configured: &str,
  default_name: &str,
  well_known_aliases: &[&str],
) -> bool {
  let configured = configured.trim();
  if !configured.is_empty() && (attr_name == configured || friendly_name == configured) {
    return true;
  }
  if configured == default_name {
    return well_known_aliases
      .iter()
      .any(|alias| attr_name.eq_ignore_ascii_case(alias) || friendly_name.eq_ignore_ascii_case(alias));
  }
  false
}

fn is_plausible_email(candidate: &str) -> bool {
  let trimmed = candidate.trim();
  if trimmed.is_empty() || trimmed.len() > 254 || trimmed.chars().any(char::is_whitespace) {
    return false;
  }
  let Some((local, domain)) = trimmed.split_once('@') else {
    return false;
  };
  !local.is_empty() && domain.contains('.') && !domain.starts_with('.') && !domain.ends_with('.')
}

fn xml_escape(input: &str) -> String {
  input
    .replace('&', "&amp;")
    .replace('<', "&lt;")
    .replace('>', "&gt;")
    .replace('"', "&quot;")
    .replace('\'', "&apos;")
}

fn generate_saml_id() -> String {
  format!("_myoxus_{}", generate_hex_token(16))
}

fn generate_hex_token(byte_len: usize) -> String {
  let mut buf = vec![0u8; byte_len];
  rand::rngs::OsRng.fill_bytes(&mut buf);
  hex::encode(buf)
}

fn saml_request_redis_key(request_id: &str) -> String {
  format!("saml:req:{}", sha256_hex(request_id))
}

fn saml_assertion_replay_redis_key(assertion_id: &str) -> String {
  format!("saml:assertion:{}", sha256_hex(assertion_id))
}

fn sha256_hex(value: &str) -> String {
  let mut hasher = Sha256::new();
  hasher.update(value.as_bytes());
  hex::encode(hasher.finalize())
}

fn compute_assertion_replay_ttl(now: DateTime<Utc>, not_on_or_after: DateTime<Utc>) -> u64 {
  let remaining = (not_on_or_after - now).num_seconds().max(0) as u64 + SAML_CLOCK_SKEW_SECONDS as u64;
  remaining.clamp(MIN_ASSERTION_REPLAY_TTL_SECONDS, MAX_ASSERTION_REPLAY_TTL_SECONDS)
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
  if a.len() != b.len() {
    return false;
  }
  let mut diff = 0u8;
  for (&x, &y) in a.iter().zip(b.iter()) {
    diff |= x ^ y;
  }
  diff == 0
}

#[cfg(test)]
mod tests {
  use super::*;
  use std::collections::HashMap;
  use tokio::sync::RwLock;

  use crate::ports::{PortError, PortResult};

  #[derive(Default)]
  struct InMemorySamlRedis {
    entries: RwLock<HashMap<String, String>>,
  }

  #[async_trait::async_trait]
  impl RedisPort for InMemorySamlRedis {
    async fn get_string(&self, key: &str) -> PortResult<Option<String>> {
      Ok(self.entries.read().await.get(key).cloned())
    }

    async fn set_string(&self, key: &str, value: &str, _ttl_seconds: Option<u64>) -> PortResult<()> {
      self.entries.write().await.insert(key.to_string(), value.to_string());
      Ok(())
    }

    async fn delete_key(&self, key: &str) -> PortResult<()> {
      self.entries.write().await.remove(key);
      Ok(())
    }

    async fn setnx_string(&self, key: &str, value: &str, _ttl_seconds: Option<u64>) -> PortResult<bool> {
      let mut map = self.entries.write().await;
      if map.contains_key(key) {
        return Ok(false);
      }
      map.insert(key.to_string(), value.to_string());
      Ok(true)
    }

    async fn compare_and_delete(&self, key: &str, expected_value: &str) -> PortResult<bool> {
      let mut map = self.entries.write().await;
      if map.get(key).map(String::as_str) == Some(expected_value) {
        map.remove(key);
        return Ok(true);
      }
      Ok(false)
    }

    async fn has_key(&self, key: &str) -> PortResult<bool> {
      Ok(self.entries.read().await.contains_key(key))
    }

    async fn expire_key(&self, _key: &str, _ttl_seconds: u64) -> PortResult<bool> {
      Err(PortError::InvalidInput("unused".to_string()))
    }
  }

  #[test]
  fn unsafe_xml_rejects_doctype_entity_and_nul() {
    assert!(matches!(
      reject_unsafe_xml("<!DOCTYPE foo [<!ENTITY xxe SYSTEM \"file:///etc/passwd\">]><Response/>"),
      Err(SamlError::UnsafeXml(_))
    ));
    assert!(matches!(
      reject_unsafe_xml("<!entity test 'a'><Response/>"),
      Err(SamlError::UnsafeXml(_))
    ));
    assert!(matches!(
      reject_unsafe_xml("<Response>\0</Response>"),
      Err(SamlError::UnsafeXml(_))
    ));
  }

  #[test]
  fn sp_metadata_xml_uses_derived_entity_id_and_omits_slo() {
    let cfg = SamlConfig::default();
    let xml = build_sp_metadata_xml(&cfg, "https://myoxus.example.com").expect("sp metadata");
    assert!(xml.contains("entityID=\"https://myoxus.example.com/api/auth/saml/metadata\""));
    assert!(xml.contains("Location=\"https://myoxus.example.com/api/auth/saml/acs\""));
    assert!(xml.contains("WantAssertionsSigned=\"true\""));
    assert!(!xml.contains("SingleLogoutService"));
  }

  #[test]
  fn strict_element_text_rejects_xml_comment_splitting() {
    let xml = r#"<NameID>admin<!-- split -->@example.com</NameID>"#;
    let doc = uppsala::parse(xml).expect("parse xml");
    let root = doc.document_element().expect("root");
    assert!(matches!(strict_element_text(&doc, root), Err(SamlError::UnsafeXml(_))));
  }

  #[test]
  fn compute_assertion_replay_ttl_clamps_safely() {
    let now = Utc::now();
    assert_eq!(compute_assertion_replay_ttl(now, now + Duration::seconds(300)), 360);
    assert_eq!(
      compute_assertion_replay_ttl(now, now - Duration::seconds(10)),
      MIN_ASSERTION_REPLAY_TTL_SECONDS
    );
    assert_eq!(
      compute_assertion_replay_ttl(now, now + Duration::days(30)),
      MAX_ASSERTION_REPLAY_TTL_SECONDS
    );
  }

  #[tokio::test]
  async fn saml_service_rejects_unconfigured_login_and_acs_fail_closed() {
    let auth_store = Arc::new(crate::auth::InMemoryAuthStore::default());
    let redis = Arc::new(InMemorySamlRedis::default());
    let service = SamlService::new(auth_store, redis);
    let disabled = SamlConfig::default();

    assert!(matches!(
      service
        .initiate_login(&disabled, "https://app.example.com", None, None)
        .await,
      Err(SamlError::NotConfigured)
    ));
    assert!(matches!(
      service
        .verify_and_consume_acs(
          &disabled,
          "https://app.example.com",
          "PHJlc3BvbnNlLz4=",
          None,
          Utc::now()
        )
        .await,
      Err(SamlError::NotConfigured)
    ));
  }
}
