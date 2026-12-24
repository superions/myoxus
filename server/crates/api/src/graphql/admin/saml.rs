// SPDX-License-Identifier: AGPL-3.0-or-later
//! Admin SAML 2.0 metadata XML/URL import and diagnostic test resolvers.
//!
//! All resolvers in this module are mounted exclusively under [`super::AdminRoot`]
//! and enforce [`ensure_admin`] before parsing metadata or probing IdP endpoints
//! (`LRN-20260508-ADMINROOT-WRAPPER-AUTH-NARROWING`).

use std::sync::Arc;
use std::time::Duration;

use async_graphql::{Context, Result, SimpleObject};
use chrono::Utc;
use myoxus_application::auth::{
  MAX_SAML_XML_BYTES, SamlCertificateSummary, inspect_x509_certificate, parse_idp_metadata_xml,
  verify_sp_signing_keypair,
};
use myoxus_contracts::saml_config::{SamlConfig, resolve_effective_saml_config, validate_saml_https_url};
use myoxus_domain::entities::OrganizationUnitStatus;
use tracing::instrument;
use uuid::Uuid;

use crate::state::ApiState;

use super::helpers::ensure_admin;

const SAML_METADATA_FETCH_TIMEOUT: Duration = Duration::from_secs(10);

/// Parsed IdP metadata returned by `admin.importSamlIdpMetadata`.
#[derive(SimpleObject, Debug, Clone)]
pub struct AdminSamlMetadataImportResult {
  #[graphql(name = "entityId")]
  pub entity_id: String,
  #[graphql(name = "ssoUrl")]
  pub sso_url: String,
  #[graphql(name = "signingCerts")]
  pub signing_certs: Vec<String>,
  #[graphql(name = "nameIdFormats")]
  pub name_id_formats: Vec<String>,
  pub warnings: Vec<String>,
}

/// Summary of one configured IdP X.509 signing certificate.
#[derive(SimpleObject, Debug, Clone)]
pub struct AdminSamlCertificateInfo {
  pub subject: String,
  pub issuer: String,
  #[graphql(name = "notBefore")]
  pub not_before: String,
  #[graphql(name = "notAfter")]
  pub not_after: String,
  #[graphql(name = "sha256Fingerprint")]
  pub sha256_fingerprint: String,
  pub expired: bool,
  #[graphql(name = "expiresWithin30Days")]
  pub expires_within_30_days: bool,
}

impl From<SamlCertificateSummary> for AdminSamlCertificateInfo {
  fn from(value: SamlCertificateSummary) -> Self {
    Self {
      subject: value.subject,
      issuer: value.issuer,
      not_before: value.not_before,
      not_after: value.not_after,
      sha256_fingerprint: value.sha256_fingerprint,
      expired: value.expired,
      expires_within_30_days: value.expires_within_30_days,
    }
  }
}

/// Structured result of one diagnostic check executed by `admin.testSamlProvider`.
#[derive(SimpleObject, Debug, Clone)]
pub struct AdminSamlDiagnosticCheck {
  pub name: String,
  pub ok: bool,
  pub detail: String,
}

/// Complete SAML 2.0 SP diagnostic report returned by `admin.testSamlProvider`.
/// Never echoes private keys, secrets, or raw upstream responses.
#[derive(SimpleObject, Debug, Clone)]
pub struct AdminSamlDiagnosticResult {
  pub ok: bool,
  #[graphql(name = "spEntityId")]
  pub sp_entity_id: String,
  #[graphql(name = "acsUrl")]
  pub acs_url: String,
  #[graphql(name = "metadataUrl")]
  pub metadata_url: String,
  #[graphql(name = "spKeypairConfigured")]
  pub sp_keypair_configured: bool,
  pub certificates: Vec<AdminSamlCertificateInfo>,
  pub checks: Vec<AdminSamlDiagnosticCheck>,
  pub warnings: Vec<String>,
}

/// Parse uploaded IdP metadata XML or fetch it from an explicit `https://` URL
/// using the SSRF-hardened shared outbound HTTP client (`additional_ca` aware).
#[instrument(skip(ctx, xml, url))]
pub(super) async fn import_saml_idp_metadata(
  ctx: &Context<'_>,
  xml: Option<String>,
  url: Option<String>,
) -> Result<AdminSamlMetadataImportResult> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  ensure_admin(ctx).await?;

  let raw_xml = match (
    xml.as_deref().map(str::trim).filter(|s| !s.is_empty()),
    url.as_deref().map(str::trim).filter(|s| !s.is_empty()),
  ) {
    (Some(inline_xml), None) => inline_xml.to_string(),
    (None, Some(metadata_url)) => fetch_idp_metadata_xml(state, metadata_url).await?,
    (Some(_), Some(_)) => {
      return Err(async_graphql::Error::new(
        "Provide either xml or url to import SAML IdP metadata, not both",
      ));
    }
    (None, None) => {
      return Err(async_graphql::Error::new(
        "Either xml or url is required to import SAML IdP metadata",
      ));
    }
  };

  let parsed = parse_idp_metadata_xml(&raw_xml).map_err(|error| async_graphql::Error::new(error.to_string()))?;

  Ok(AdminSamlMetadataImportResult {
    entity_id: parsed.entity_id,
    sso_url: parsed.sso_url,
    signing_certs: parsed.signing_certs,
    name_id_formats: parsed.name_id_formats,
    warnings: parsed.warnings,
  })
}

/// Run non-mutating SAML 2.0 configuration, certificate, SP keypair, metadata
/// reachability, and OU mapping target diagnostics without exposing secrets.
#[instrument(skip(ctx, config))]
pub(super) async fn test_saml_provider(
  ctx: &Context<'_>,
  config: Option<serde_json::Value>,
) -> Result<AdminSamlDiagnosticResult> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  ensure_admin(ctx).await?;

  let saved_effective = state
    .effective_config()
    .await
    .saml()
    .map_err(|error| async_graphql::Error::new(format!("saved SAML configuration is invalid: {error}")))?;

  let candidate = match config {
    Some(value) if !value.is_null() => decode_candidate_saml_config(&saved_effective, value)?,
    _ => saved_effective,
  };

  let sp_entity_id = candidate.effective_sp_entity_id(&state.config.server.origin);
  let acs_url = candidate.acs_url(&state.config.server.origin);
  let metadata_url = format!(
    "{}/api/auth/saml/metadata",
    state.config.server.origin.trim_end_matches('/')
  );

  let mut checks = Vec::new();
  let mut warnings = Vec::new();
  let mut certificates = Vec::new();
  let mut all_ok = true;

  // 1. Validate structural SAML config contract.
  match candidate.validate_complete() {
    Ok(()) => checks.push(AdminSamlDiagnosticCheck {
      name: "configuration".to_string(),
      ok: true,
      detail: "SAML configuration passes schema and security validation".to_string(),
    }),
    Err(error) => {
      all_ok = false;
      checks.push(AdminSamlDiagnosticCheck {
        name: "configuration".to_string(),
        ok: false,
        detail: error.to_string(),
      });
    }
  }

  // 2. Inspect every configured IdP X.509 signing certificate.
  let now = Utc::now();
  if candidate.idp_signing_certs.is_empty() {
    all_ok = false;
    checks.push(AdminSamlDiagnosticCheck {
      name: "idp_certificates".to_string(),
      ok: false,
      detail: "No IdP X.509 signing certificates configured".to_string(),
    });
  } else {
    let mut certs_ok = true;
    for (idx, raw_cert) in candidate.idp_signing_certs.iter().enumerate() {
      match inspect_x509_certificate(raw_cert, now) {
        Ok(summary) => {
          if summary.expired {
            certs_ok = false;
            warnings.push(format!(
              "IdP signing certificate #{} is expired ({})",
              idx + 1,
              summary.not_after
            ));
          } else if summary.expires_within_30_days {
            warnings.push(format!(
              "IdP signing certificate #{} expires within 30 days ({})",
              idx + 1,
              summary.not_after
            ));
          }
          certificates.push(summary.into());
        }
        Err(error) => {
          certs_ok = false;
          warnings.push(format!("IdP signing certificate #{} invalid: {error}", idx + 1));
        }
      }
    }
    if !certs_ok {
      all_ok = false;
    }
    checks.push(AdminSamlDiagnosticCheck {
      name: "idp_certificates".to_string(),
      ok: certs_ok,
      detail: format!(
        "Validated {} IdP signing certificate(s)",
        candidate.idp_signing_certs.len()
      ),
    });
  }

  // 3. Validate optional SP signing certificate & private key pair match.
  let sp_keypair_configured = !candidate.sp_private_key.trim().is_empty();
  match verify_sp_signing_keypair(&candidate.sp_signing_cert, &candidate.sp_private_key) {
    Ok(()) => checks.push(AdminSamlDiagnosticCheck {
      name: "sp_keypair".to_string(),
      ok: true,
      detail: if sp_keypair_configured {
        "SP signing private key is valid and matches SP certificate".to_string()
      } else {
        "Unsigned AuthnRequests (optional SP private key not configured)".to_string()
      },
    }),
    Err(error) => {
      all_ok = false;
      checks.push(AdminSamlDiagnosticCheck {
        name: "sp_keypair".to_string(),
        ok: false,
        detail: error.to_string(),
      });
    }
  }

  // 4. Optional IdP metadata URL reachability check (bounded, SSRF-safe).
  if !candidate.idp_metadata_url.trim().is_empty() {
    match fetch_idp_metadata_xml(state, candidate.idp_metadata_url.trim()).await {
      Ok(xml) => match parse_idp_metadata_xml(&xml) {
        Ok(parsed) => {
          if !candidate.idp_entity_id.trim().is_empty() && parsed.entity_id != candidate.idp_entity_id.trim() {
            warnings.push("IdP metadata entityID differs from configured auth.saml.idp_entity_id".to_string());
          }
          checks.push(AdminSamlDiagnosticCheck {
            name: "idp_metadata_url".to_string(),
            ok: true,
            detail: format!(
              "Fetched valid SAML 2.0 metadata ({} signing cert(s))",
              parsed.signing_certs.len()
            ),
          });
        }
        Err(error) => {
          all_ok = false;
          checks.push(AdminSamlDiagnosticCheck {
            name: "idp_metadata_url".to_string(),
            ok: false,
            detail: error.to_string(),
          });
        }
      },
      Err(error) => {
        all_ok = false;
        checks.push(AdminSamlDiagnosticCheck {
          name: "idp_metadata_url".to_string(),
          ok: false,
          detail: error.message,
        });
      }
    }
  }

  // 5. Verify configured OU group mapping targets exist and are active.
  if candidate.group_mapping.enabled {
    let mut ou_ok = true;
    if let Some(unit_repo) = state.organization_unit_repo() {
      for rule in &candidate.group_mapping.mappings {
        match Uuid::parse_str(rule.target_unit_id.trim()) {
          Ok(unit_id) => match unit_repo.get_by_id(unit_id).await {
            Ok(Some(unit)) if unit.status == OrganizationUnitStatus::Active => {}
            Ok(Some(_)) => {
              ou_ok = false;
              warnings.push(format!("Mapped target OU {unit_id} is not active"));
            }
            Ok(None) => {
              ou_ok = false;
              warnings.push(format!("Mapped target OU {unit_id} does not exist"));
            }
            Err(_) => {
              ou_ok = false;
              warnings.push(format!("Failed to inspect mapped target OU {unit_id}"));
            }
          },
          Err(_) => {
            ou_ok = false;
            warnings.push("Group mapping contains an invalid targetUnitId UUID".to_string());
          }
        }
      }
    }
    if !ou_ok {
      all_ok = false;
    }
    checks.push(AdminSamlDiagnosticCheck {
      name: "group_mapping".to_string(),
      ok: ou_ok,
      detail: format!(
        "Checked {} group-to-OU mapping rule(s)",
        candidate.group_mapping.mappings.len()
      ),
    });
  }

  Ok(AdminSamlDiagnosticResult {
    ok: all_ok,
    sp_entity_id,
    acs_url,
    metadata_url,
    sp_keypair_configured,
    certificates,
    checks,
    warnings,
  })
}

fn decode_candidate_saml_config(saved: &SamlConfig, value: serde_json::Value) -> Result<SamlConfig> {
  let Some(object) = value.as_object() else {
    return Err(async_graphql::Error::new("SAML config candidate must be a JSON object"));
  };
  let mut overrides = std::collections::HashMap::new();
  for (raw_key, raw_val) in object {
    let canonical = match raw_key.as_str() {
      "enabled" => "auth.saml.enabled",
      "displayName" | "display_name" => "auth.saml.display_name",
      "allowSignup" | "allow_signup" => "auth.saml.allow_signup",
      "spEntityId" | "sp_entity_id" => "auth.saml.sp_entity_id",
      "idpEntityId" | "idp_entity_id" => "auth.saml.idp_entity_id",
      "idpSsoUrl" | "idp_sso_url" => "auth.saml.idp_sso_url",
      "idpMetadataUrl" | "idp_metadata_url" => "auth.saml.idp_metadata_url",
      "idpSigningCerts" | "idp_signing_certs" => "auth.saml.idp_signing_certs",
      "spSigningCert" | "sp_signing_cert" => "auth.saml.sp_signing_cert",
      "spPrivateKey" | "sp_private_key" => {
        // Masked placeholder or omitted secret preserves the saved SP private key.
        if raw_val
          .as_str()
          .is_some_and(|s| s.trim().is_empty() || s.contains("••••") || s == "********")
        {
          continue;
        }
        "auth.saml.sp_private_key"
      }
      "wantAssertionsSigned" | "want_assertions_signed" => "auth.saml.want_assertions_signed",
      "nameIdFormat" | "name_id_format" => "auth.saml.name_id_format",
      "attributeMapping" | "attribute_mapping" => "auth.saml.attribute_mapping",
      "groupMapping" | "group_mapping" => "auth.saml.group_mapping",
      other => {
        return Err(async_graphql::Error::new(format!(
          "unknown SAML diagnostic field `{other}`"
        )));
      }
    };
    overrides.insert(canonical.to_string(), raw_val.clone());
  }

  resolve_effective_saml_config(saved, &overrides).map_err(|error| async_graphql::Error::new(error.to_string()))
}

async fn fetch_idp_metadata_xml(state: &ApiState, raw_url: &str) -> Result<String> {
  validate_saml_https_url("idpMetadataUrl", raw_url, true)
    .map_err(|error| async_graphql::Error::new(error.to_string()))?;

  // Enforce both static URL validation and connection-time DNS public-IP SSRF
  // filtering with redirects disabled so DNS rebinding or 3xx hops can never
  // reach loopback, private, link-local, or cloud-metadata endpoints.
  let parsed = myoxus_infrastructure::tls::ssrf::validate_public_http_url(raw_url, false, false).map_err(|_| {
    async_graphql::Error::new("idpMetadataUrl must not target localhost, loopback, private, or link-local addresses")
  })?;
  let client = myoxus_infrastructure::tls::ssrf::build_public_ssrf_http_client(
    reqwest::Client::builder().timeout(SAML_METADATA_FETCH_TIMEOUT),
    state.config.additional_ca.as_ref(),
    false,
  )
  .map_err(|_| async_graphql::Error::new("failed to initialize SSRF-safe SAML metadata HTTP client"))?;

  let mut response = client
    .get(parsed)
    .header(
      reqwest::header::ACCEPT,
      "application/samlmetadata+xml, application/xml, text/xml",
    )
    .send()
    .await
    .map_err(|err| {
      if myoxus_infrastructure::tls::ssrf::is_blocked_ssrf_error(&err) {
        async_graphql::Error::new("idpMetadataUrl resolves to a blocked non-public address")
      } else {
        async_graphql::Error::new("failed to fetch SAML IdP metadata from configured URL")
      }
    })?;

  if !response.status().is_success() {
    return Err(async_graphql::Error::new(format!(
      "SAML IdP metadata URL returned HTTP {}",
      response.status().as_u16()
    )));
  }

  let mut bytes = Vec::new();
  while let Some(chunk) = response
    .chunk()
    .await
    .map_err(|_| async_graphql::Error::new("failed to read SAML IdP metadata response body"))?
  {
    if bytes.len().saturating_add(chunk.len()) > MAX_SAML_XML_BYTES {
      return Err(async_graphql::Error::new(
        "SAML IdP metadata response exceeds maximum allowed size (512 KiB)",
      ));
    }
    bytes.extend_from_slice(&chunk);
  }

  String::from_utf8(bytes).map_err(|_| async_graphql::Error::new("SAML IdP metadata response is not valid UTF-8 XML"))
}
