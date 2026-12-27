// SPDX-License-Identifier: AGPL-3.0-or-later
//! Shared, transport-neutral SAML 2.0 Service Provider configuration contract.
//!
//! SAML 2.0 settings cross startup YAML, environment (`MYOXUS__AUTH__SAML__*`
//! and `MYOXUS__AUTH__SAML__SP_PRIVATE_KEY_FILE`), PostgreSQL (`app_configs`),
//! Admin GraphQL, and OU lifecycle deletion guards. Keeping their spelling,
//! redaction, and structural validation here guarantees one canonical contract
//! without placing HTTP or XML-DSig behavior into `myoxus-contracts`.

use std::collections::{BTreeSet, HashMap};
use std::fmt;

use serde::{Deserialize, Serialize};
use url::Url;
use uuid::Uuid;

use crate::oauth_config::{OAuthGroupMappingRuleConfig, OAuthMissingGroupsPolicy, OAuthUnknownGroupsPolicy};

/// Default human-readable button label for SAML 2.0 SSO sign-in.
pub const DEFAULT_SAML_DISPLAY_NAME: &str = "Single Sign-On (SAML)";
/// Default SAML 2.0 NameID format requested in AuthnRequests.
pub const DEFAULT_SAML_NAME_ID_FORMAT: &str = "urn:oasis:names:tc:SAML:1.1:nameid-format:emailAddress";
/// Default email attribute name checked in SAML `<AttributeStatement>`.
pub const DEFAULT_SAML_EMAIL_ATTRIBUTE: &str = "email";
/// Default display-name attribute name checked in SAML `<AttributeStatement>`.
pub const DEFAULT_SAML_NAME_ATTRIBUTE: &str = "displayName";
/// Default groups attribute name checked in SAML `<AttributeStatement>`.
pub const DEFAULT_SAML_GROUPS_ATTRIBUTE: &str = "groups";

/// Maximum number of configured IdP X.509 signing certificates (supports rollover).
pub const MAX_SAML_IDP_SIGNING_CERTS: usize = 8;
/// Maximum byte length of a single PEM/base64 certificate or private key.
pub const MAX_SAML_PEM_BYTES: usize = 16 * 1024;
/// Maximum number of explicit SAML group-to-OU mapping rules.
pub const MAX_SAML_GROUP_MAPPINGS: usize = 256;

/// Error returned when SAML 2.0 configuration fails structural or security validation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SamlConfigError {
  message: String,
}

impl SamlConfigError {
  pub fn new(message: impl Into<String>) -> Self {
    Self {
      message: message.into(),
    }
  }

  pub fn message(&self) -> &str {
    &self.message
  }
}

impl fmt::Display for SamlConfigError {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_str(&self.message)
  }
}

impl std::error::Error for SamlConfigError {}

fn default_true() -> bool {
  true
}

fn default_saml_display_name() -> String {
  DEFAULT_SAML_DISPLAY_NAME.to_string()
}

fn default_saml_name_id_format() -> String {
  DEFAULT_SAML_NAME_ID_FORMAT.to_string()
}

fn default_saml_email_attr() -> String {
  DEFAULT_SAML_EMAIL_ATTRIBUTE.to_string()
}

fn default_saml_name_attr() -> String {
  DEFAULT_SAML_NAME_ATTRIBUTE.to_string()
}

fn default_saml_groups_attr() -> String {
  DEFAULT_SAML_GROUPS_ATTRIBUTE.to_string()
}

fn default_saml_group_mapping_role() -> String {
  "member".to_string()
}

/// Configurable SAML 2.0 assertion `<Attribute>` name mappings for user profile
/// and group claims.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SamlAttributeMappingConfig {
  /// Attribute name (or URI) holding the user's primary email address.
  #[serde(default = "default_saml_email_attr")]
  pub email: String,
  /// Attribute name (or URI) holding the user's display name.
  #[serde(default = "default_saml_name_attr")]
  pub name: String,
  /// Attribute name (or URI) holding the user's IdP group memberships.
  #[serde(default = "default_saml_groups_attr")]
  pub groups: String,
}

impl Default for SamlAttributeMappingConfig {
  fn default() -> Self {
    Self {
      email: default_saml_email_attr(),
      name: default_saml_name_attr(),
      groups: default_saml_groups_attr(),
    }
  }
}

/// SAML 2.0 group-to-organization-unit reconciliation policy.
///
/// Mirrors [`crate::oauth_config::OAuthGroupMappingConfig`] so OIDC and SAML
/// share identical role, missing-group, unknown-group, and OU-archive blocking
/// semantics while keeping `OrganizationUnitMemberSource::Saml` isolated from
/// manual/OIDC/SCIM/LDAP memberships.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SamlGroupMappingConfig {
  #[serde(default)]
  pub enabled: bool,
  #[serde(default = "default_saml_group_mapping_role", alias = "default_role")]
  pub default_role: String,
  #[serde(default = "default_true", alias = "remove_missing_saml_memberships")]
  pub remove_missing_saml_memberships: bool,
  #[serde(default, alias = "missing_groups_policy")]
  pub missing_groups_policy: OAuthMissingGroupsPolicy,
  #[serde(default, alias = "unknown_groups")]
  pub unknown_groups: OAuthUnknownGroupsPolicy,
  #[serde(default)]
  pub mappings: Vec<OAuthGroupMappingRuleConfig>,
}

impl Default for SamlGroupMappingConfig {
  fn default() -> Self {
    Self {
      enabled: false,
      default_role: default_saml_group_mapping_role(),
      remove_missing_saml_memberships: true,
      missing_groups_policy: OAuthMissingGroupsPolicy::default(),
      unknown_groups: OAuthUnknownGroupsPolicy::default(),
      mappings: Vec::new(),
    }
  }
}

/// Complete SAML 2.0 Service Provider configuration projection.
///
/// `Debug` intentionally redacts `sp_private_key` so credential material cannot
/// leak into diagnostics or tracing output.
#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
pub struct SamlConfig {
  /// Enable SP-initiated SAML 2.0 authentication.
  pub enabled: bool,
  /// Human-readable SSO button label displayed on Browser Web and MCP sign-in pages.
  #[serde(default = "default_saml_display_name")]
  pub display_name: String,
  /// Allow Just-In-Time (JIT) provisioning of new users on first SAML sign-in.
  #[serde(default = "default_true")]
  pub allow_signup: bool,
  /// Service Provider Entity ID. When empty, derived from `{server.origin}/api/auth/saml/metadata`.
  pub sp_entity_id: String,
  /// Identity Provider Entity ID (`<EntityDescriptor entityID="...">`).
  pub idp_entity_id: String,
  /// Identity Provider HTTP-Redirect/POST Single Sign-On URL (must be `https://`).
  pub idp_sso_url: String,
  /// Optional IdP metadata XML URL used by Admin import/diagnostics (must be `https://`).
  pub idp_metadata_url: String,
  /// Trusted IdP X.509 signing certificates (PEM or base64 DER). Multiple entries
  /// support zero-downtime IdP signing certificate rollover.
  pub idp_signing_certs: Vec<String>,
  /// Optional SP X.509 signing certificate (PEM) advertised in SP metadata XML.
  pub sp_signing_cert: String,
  /// Optional SP private key (PEM) for signing outgoing AuthnRequests.
  /// Sensitive; supports `MYOXUS__AUTH__SAML__SP_PRIVATE_KEY_FILE`.
  pub sp_private_key: String,
  /// Require signed assertions or signed responses (defaults `true`; unsigned
  /// assertions are always rejected fail-closed at runtime).
  #[serde(default = "default_true")]
  pub want_assertions_signed: bool,
  /// Requested SAML 2.0 NameID format URI.
  #[serde(default = "default_saml_name_id_format")]
  pub name_id_format: String,
  /// Attribute names for email, display name, and groups.
  #[serde(default)]
  pub attribute_mapping: SamlAttributeMappingConfig,
  /// Group-to-organization-unit reconciliation policy.
  #[serde(default)]
  pub group_mapping: SamlGroupMappingConfig,
}

impl Default for SamlConfig {
  fn default() -> Self {
    Self {
      enabled: false,
      display_name: default_saml_display_name(),
      allow_signup: true,
      sp_entity_id: String::new(),
      idp_entity_id: String::new(),
      idp_sso_url: String::new(),
      idp_metadata_url: String::new(),
      idp_signing_certs: Vec::new(),
      sp_signing_cert: String::new(),
      sp_private_key: String::new(),
      want_assertions_signed: true,
      name_id_format: default_saml_name_id_format(),
      attribute_mapping: SamlAttributeMappingConfig::default(),
      group_mapping: SamlGroupMappingConfig::default(),
    }
  }
}

impl fmt::Debug for SamlConfig {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.debug_struct("SamlConfig")
      .field("enabled", &self.enabled)
      .field("display_name", &self.display_name)
      .field("allow_signup", &self.allow_signup)
      .field("sp_entity_id", &self.sp_entity_id)
      .field("idp_entity_id", &self.idp_entity_id)
      .field("idp_sso_url", &self.idp_sso_url)
      .field("idp_metadata_url", &self.idp_metadata_url)
      .field("idp_signing_certs_count", &self.idp_signing_certs.len())
      .field("has_sp_signing_cert", &(!self.sp_signing_cert.trim().is_empty()))
      .field(
        "sp_private_key",
        &if self.sp_private_key.trim().is_empty() {
          "<empty>"
        } else {
          "<redacted>"
        },
      )
      .field("want_assertions_signed", &self.want_assertions_signed)
      .field("name_id_format", &self.name_id_format)
      .field("attribute_mapping", &self.attribute_mapping)
      .field("group_mapping", &self.group_mapping)
      .finish()
  }
}

impl SamlConfig {
  /// Effective SP Entity ID, deriving `{server_origin}/api/auth/saml/metadata`
  /// when `sp_entity_id` is unset.
  pub fn effective_sp_entity_id(&self, server_origin: &str) -> String {
    let trimmed = self.sp_entity_id.trim();
    if !trimmed.is_empty() {
      return trimmed.to_string();
    }
    format!("{}/api/auth/saml/metadata", server_origin.trim_end_matches('/'))
  }

  /// Effective Assertion Consumer Service (ACS) URL for this server origin.
  pub fn acs_url(&self, server_origin: &str) -> String {
    format!("{}/api/auth/saml/acs", server_origin.trim_end_matches('/'))
  }

  /// Whether this SAML configuration is enabled and satisfies the minimum
  /// structural prerequisites required to initiate and verify SAML 2.0 logins.
  pub fn is_usable(&self) -> bool {
    self.enabled && self.validate_complete().is_ok()
  }

  /// Validate structural and security invariants of a complete SAML config.
  pub fn validate_complete(&self) -> Result<(), SamlConfigError> {
    validate_saml_display_name(&self.display_name)?;
    validate_saml_name_id_format(&self.name_id_format)?;
    validate_saml_optional_entity_id("spEntityId", &self.sp_entity_id)?;
    validate_saml_optional_entity_id("idpEntityId", &self.idp_entity_id)?;
    validate_saml_https_url("idpSsoUrl", &self.idp_sso_url, self.enabled)?;
    validate_saml_https_url("idpMetadataUrl", &self.idp_metadata_url, false)?;
    validate_saml_idp_signing_certs(&self.idp_signing_certs)?;
    if !self.sp_signing_cert.trim().is_empty() {
      validate_saml_certificate("spSigningCert", &self.sp_signing_cert)?;
    }
    if !self.sp_private_key.trim().is_empty() {
      validate_saml_private_key(&self.sp_private_key)?;
    }
    validate_saml_attribute_mapping(&self.attribute_mapping)?;
    validate_saml_group_mapping(&self.group_mapping)?;

    if self.enabled {
      if self.idp_entity_id.trim().is_empty() {
        return Err(SamlConfigError::new(
          "auth.saml.idp_entity_id is required when auth.saml.enabled is true",
        ));
      }
      if self.idp_signing_certs.is_empty() {
        return Err(SamlConfigError::new(
          "auth.saml.idp_signing_certs must contain at least one IdP X.509 signing certificate when auth.saml.enabled is true",
        ));
      }
    }
    Ok(())
  }
}

/// Overlay database `app_configs` overrides (`auth.saml.*`) on top of the
/// startup file/ENV [`SamlConfig`] snapshot using one shared resolution path.
pub fn resolve_effective_saml_config(
  startup: &SamlConfig,
  overrides: &HashMap<String, serde_json::Value>,
) -> Result<SamlConfig, SamlConfigError> {
  let mut cfg = startup.clone();
  if let Some(v) = overrides.get("auth.saml.enabled").and_then(serde_json::Value::as_bool) {
    cfg.enabled = v;
  }
  if let Some(v) = overrides
    .get("auth.saml.display_name")
    .and_then(serde_json::Value::as_str)
  {
    cfg.display_name = v.to_string();
  }
  if let Some(v) = overrides
    .get("auth.saml.allow_signup")
    .and_then(serde_json::Value::as_bool)
  {
    cfg.allow_signup = v;
  }
  if let Some(v) = overrides
    .get("auth.saml.sp_entity_id")
    .and_then(serde_json::Value::as_str)
  {
    cfg.sp_entity_id = v.to_string();
  }
  if let Some(v) = overrides
    .get("auth.saml.idp_entity_id")
    .and_then(serde_json::Value::as_str)
  {
    cfg.idp_entity_id = v.to_string();
  }
  if let Some(v) = overrides
    .get("auth.saml.idp_sso_url")
    .and_then(serde_json::Value::as_str)
  {
    cfg.idp_sso_url = v.to_string();
  }
  if let Some(v) = overrides
    .get("auth.saml.idp_metadata_url")
    .and_then(serde_json::Value::as_str)
  {
    cfg.idp_metadata_url = v.to_string();
  }
  if let Some(v) = overrides.get("auth.saml.idp_signing_certs") {
    let certs: Vec<String> = serde_json::from_value(v.clone())
      .map_err(|err| SamlConfigError::new(format!("auth.saml.idp_signing_certs: {err}")))?;
    cfg.idp_signing_certs = certs;
  }
  if let Some(v) = overrides
    .get("auth.saml.sp_signing_cert")
    .and_then(serde_json::Value::as_str)
  {
    cfg.sp_signing_cert = v.to_string();
  }
  if let Some(v) = overrides
    .get("auth.saml.sp_private_key")
    .and_then(serde_json::Value::as_str)
  {
    cfg.sp_private_key = v.to_string();
  }
  if let Some(v) = overrides
    .get("auth.saml.want_assertions_signed")
    .and_then(serde_json::Value::as_bool)
  {
    cfg.want_assertions_signed = v;
  }
  if let Some(v) = overrides
    .get("auth.saml.name_id_format")
    .and_then(serde_json::Value::as_str)
  {
    cfg.name_id_format = v.to_string();
  }
  if let Some(v) = overrides.get("auth.saml.attribute_mapping") {
    cfg.attribute_mapping = decode_saml_attribute_mapping(v.clone())?;
  }
  if let Some(v) = overrides.get("auth.saml.group_mapping") {
    cfg.group_mapping = decode_saml_group_mapping(v.clone())?;
  }
  Ok(cfg)
}

// ---------------------------------------------------------------------------
// Normalization & strict decoding helpers
// ---------------------------------------------------------------------------

/// Normalize an `auth.saml.attribute_mapping` object layer to canonical camelCase.
pub fn normalize_saml_attribute_mapping_layer(value: serde_json::Value) -> Result<serde_json::Value, SamlConfigError> {
  normalize_object_keys(
    value,
    "auth.saml.attribute_mapping",
    &[("email", "email"), ("name", "name"), ("groups", "groups")],
  )
}

/// Decode and validate an `auth.saml.attribute_mapping` JSON value.
pub fn decode_saml_attribute_mapping(value: serde_json::Value) -> Result<SamlAttributeMappingConfig, SamlConfigError> {
  let normalized = normalize_saml_attribute_mapping_layer(value)?;
  let parsed: SamlAttributeMappingConfig = serde_path_to_error::deserialize(normalized)
    .map_err(|err| SamlConfigError::new(format!("auth.saml.attribute_mapping: {err}")))?;
  validate_saml_attribute_mapping(&parsed)?;
  Ok(parsed)
}

/// Normalize an `auth.saml.group_mapping` object layer to canonical camelCase.
pub fn normalize_saml_group_mapping_layer(value: serde_json::Value) -> Result<serde_json::Value, SamlConfigError> {
  let normalized = normalize_object_keys(
    value,
    "auth.saml.group_mapping",
    &[
      ("enabled", "enabled"),
      ("defaultRole", "default_role"),
      ("removeMissingSamlMemberships", "remove_missing_saml_memberships"),
      ("missingGroupsPolicy", "missing_groups_policy"),
      ("unknownGroups", "unknown_groups"),
      ("mappings", "mappings"),
    ],
  )?;
  let mut object = normalized
    .as_object()
    .cloned()
    .ok_or_else(|| SamlConfigError::new("auth.saml.group_mapping must be an object"))?;
  if let Some(mappings) = object.remove("mappings") {
    let arr = mappings
      .as_array()
      .ok_or_else(|| SamlConfigError::new("auth.saml.group_mapping.mappings must be an array"))?;
    let mut normalized_rules = Vec::with_capacity(arr.len());
    for (idx, rule) in arr.iter().enumerate() {
      normalized_rules.push(normalize_object_keys(
        rule.clone(),
        &format!("auth.saml.group_mapping.mappings[{idx}]"),
        &[
          ("providerGroup", "provider_group"),
          ("targetUnitId", "target_unit_id"),
          ("role", "role"),
        ],
      )?);
    }
    object.insert("mappings".to_string(), serde_json::Value::Array(normalized_rules));
  }
  Ok(serde_json::Value::Object(object))
}

/// Decode and validate an `auth.saml.group_mapping` JSON value.
pub fn decode_saml_group_mapping(value: serde_json::Value) -> Result<SamlGroupMappingConfig, SamlConfigError> {
  let normalized = normalize_saml_group_mapping_layer(value)?;
  let parsed: SamlGroupMappingConfig = serde_path_to_error::deserialize(normalized)
    .map_err(|err| SamlConfigError::new(format!("auth.saml.group_mapping: {err}")))?;
  validate_saml_group_mapping(&parsed)?;
  Ok(parsed)
}

fn normalize_object_keys(
  value: serde_json::Value,
  context: &str,
  allowed: &[(&str, &str)],
) -> Result<serde_json::Value, SamlConfigError> {
  let map = value
    .as_object()
    .ok_or_else(|| SamlConfigError::new(format!("{context} must be an object")))?;
  let mut out = serde_json::Map::with_capacity(map.len());
  for (raw_key, val) in map {
    let Some((canonical, _)) = allowed
      .iter()
      .find(|(camel, snake)| raw_key == camel || raw_key == snake)
    else {
      return Err(SamlConfigError::new(format!("{context}: unknown field `{raw_key}`")));
    };
    if out.contains_key(*canonical) {
      return Err(SamlConfigError::new(format!(
        "{context}: duplicate field `{canonical}` (both camelCase and snake_case provided)"
      )));
    }
    out.insert((*canonical).to_string(), val.clone());
  }
  Ok(serde_json::Value::Object(out))
}

// ---------------------------------------------------------------------------
// Field-level validators shared by startup & DB writeback
// ---------------------------------------------------------------------------

pub fn validate_saml_display_name(value: &str) -> Result<(), SamlConfigError> {
  let trimmed = value.trim();
  if trimmed.is_empty() || trimmed.len() > 128 || value.chars().any(char::is_control) {
    return Err(SamlConfigError::new(
      "auth.saml.display_name must be a non-empty string (<= 128 chars) without control characters",
    ));
  }
  Ok(())
}

pub fn validate_saml_name_id_format(value: &str) -> Result<(), SamlConfigError> {
  let trimmed = value.trim();
  if trimmed.is_empty() || trimmed.len() > 256 || trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
    return Err(SamlConfigError::new(
      "auth.saml.name_id_format must be a non-empty SAML URI without whitespace or control characters",
    ));
  }
  Ok(())
}

pub fn validate_saml_optional_entity_id(field: &str, value: &str) -> Result<(), SamlConfigError> {
  let trimmed = value.trim();
  if trimmed.is_empty() {
    return Ok(());
  }
  if trimmed.len() > 1024 || trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
    return Err(SamlConfigError::new(format!(
      "auth.saml.{field} must be <= 1024 chars without whitespace or control characters"
    )));
  }
  Ok(())
}

pub fn validate_saml_https_url(field: &str, value: &str, required: bool) -> Result<(), SamlConfigError> {
  let trimmed = value.trim();
  if trimmed.is_empty() {
    if required {
      return Err(SamlConfigError::new(format!(
        "auth.saml.{field} is required when auth.saml.enabled is true"
      )));
    }
    return Ok(());
  }
  if trimmed.len() > 2048 || trimmed.chars().any(char::is_control) {
    return Err(SamlConfigError::new(format!(
      "auth.saml.{field} must be <= 2048 chars without control characters"
    )));
  }
  let parsed =
    Url::parse(trimmed).map_err(|_| SamlConfigError::new(format!("auth.saml.{field} must be a valid HTTPS URL")))?;
  if parsed.scheme() != "https" {
    return Err(SamlConfigError::new(format!("auth.saml.{field} must use https://")));
  }
  if parsed.host_str().is_none() {
    return Err(SamlConfigError::new(format!(
      "auth.saml.{field} must include a hostname"
    )));
  }
  if !parsed.username().is_empty() || parsed.password().is_some() {
    return Err(SamlConfigError::new(format!(
      "auth.saml.{field} must not embed credentials"
    )));
  }
  Ok(())
}

pub fn validate_saml_certificate(field: &str, cert: &str) -> Result<(), SamlConfigError> {
  let trimmed = cert.trim();
  if trimmed.is_empty() || trimmed.len() > MAX_SAML_PEM_BYTES {
    return Err(SamlConfigError::new(format!(
      "auth.saml.{field}: certificate must be non-empty and <= {MAX_SAML_PEM_BYTES} bytes"
    )));
  }
  if trimmed.contains('\0') {
    return Err(SamlConfigError::new(format!(
      "auth.saml.{field}: certificate must not contain NUL bytes"
    )));
  }
  let is_pem = trimmed.starts_with("-----BEGIN CERTIFICATE-----") && trimmed.ends_with("-----END CERTIFICATE-----");
  let is_raw_b64 = !trimmed.contains("-----")
    && trimmed
      .chars()
      .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '/' | '=' | '\n' | '\r' | ' '));
  if !is_pem && !is_raw_b64 {
    return Err(SamlConfigError::new(format!(
      "auth.saml.{field}: certificate must be PEM (BEGIN CERTIFICATE) or base64-encoded DER"
    )));
  }
  Ok(())
}

pub fn validate_saml_idp_signing_certs(certs: &[String]) -> Result<(), SamlConfigError> {
  if certs.len() > MAX_SAML_IDP_SIGNING_CERTS {
    return Err(SamlConfigError::new(format!(
      "auth.saml.idp_signing_certs supports at most {MAX_SAML_IDP_SIGNING_CERTS} certificates"
    )));
  }
  for (idx, cert) in certs.iter().enumerate() {
    validate_saml_certificate(&format!("idp_signing_certs[{idx}]"), cert)?;
  }
  Ok(())
}

pub fn validate_saml_private_key(key: &str) -> Result<(), SamlConfigError> {
  let trimmed = key.trim();
  if trimmed.is_empty() {
    return Ok(());
  }
  if trimmed.len() > MAX_SAML_PEM_BYTES || trimmed.contains('\0') {
    return Err(SamlConfigError::new(format!(
      "auth.saml.sp_private_key must be <= {MAX_SAML_PEM_BYTES} bytes without NUL bytes"
    )));
  }
  let valid_header = [
    ("-----BEGIN PRIVATE KEY-----", "-----END PRIVATE KEY-----"),
    ("-----BEGIN RSA PRIVATE KEY-----", "-----END RSA PRIVATE KEY-----"),
    ("-----BEGIN EC PRIVATE KEY-----", "-----END EC PRIVATE KEY-----"),
  ]
  .iter()
  .any(|(begin, end)| trimmed.starts_with(begin) && trimmed.ends_with(end));
  if !valid_header {
    return Err(SamlConfigError::new(
      "auth.saml.sp_private_key must be a PEM-encoded PKCS#8, RSA, or EC private key",
    ));
  }
  Ok(())
}

pub fn validate_saml_attribute_mapping(mapping: &SamlAttributeMappingConfig) -> Result<(), SamlConfigError> {
  for (field, val) in [
    ("email", mapping.email.as_str()),
    ("name", mapping.name.as_str()),
    ("groups", mapping.groups.as_str()),
  ] {
    let trimmed = val.trim();
    if trimmed.is_empty() || trimmed.len() > 256 || trimmed.chars().any(char::is_control) {
      return Err(SamlConfigError::new(format!(
        "auth.saml.attribute_mapping.{field} must be a non-empty string (<= 256 chars) without control characters"
      )));
    }
  }
  Ok(())
}

pub fn validate_saml_group_mapping(mapping: &SamlGroupMappingConfig) -> Result<(), SamlConfigError> {
  if !matches!(mapping.default_role.as_str(), "reader" | "member" | "manager") {
    return Err(SamlConfigError::new(format!(
      "auth.saml.group_mapping.defaultRole must be reader, member, or manager; got '{}'",
      mapping.default_role
    )));
  }
  if mapping.mappings.len() > MAX_SAML_GROUP_MAPPINGS {
    return Err(SamlConfigError::new(format!(
      "auth.saml.group_mapping.mappings supports at most {MAX_SAML_GROUP_MAPPINGS} rules"
    )));
  }
  let mut seen_groups = BTreeSet::new();
  for (idx, rule) in mapping.mappings.iter().enumerate() {
    let group = rule.provider_group.trim();
    if group.is_empty() || group.len() > 256 || rule.provider_group.chars().any(char::is_control) {
      return Err(SamlConfigError::new(format!(
        "auth.saml.group_mapping.mappings[{idx}].providerGroup must be non-empty (<= 256 chars) without control characters"
      )));
    }
    if !seen_groups.insert(rule.provider_group.clone()) {
      return Err(SamlConfigError::new(format!(
        "auth.saml.group_mapping.mappings[{idx}]: duplicate providerGroup '{}'",
        rule.provider_group
      )));
    }
    if Uuid::parse_str(&rule.target_unit_id).is_err() {
      return Err(SamlConfigError::new(format!(
        "auth.saml.group_mapping.mappings[{idx}].targetUnitId must be a valid UUID"
      )));
    }
    if let Some(role) = rule.role.as_deref()
      && !matches!(role, "reader" | "member" | "manager")
    {
      return Err(SamlConfigError::new(format!(
        "auth.saml.group_mapping.mappings[{idx}].role must be reader, member, or manager; got '{role}'"
      )));
    }
  }
  Ok(())
}

#[cfg(test)]
mod tests {
  use super::*;
  use serde_json::json;

  #[test]
  fn saml_config_defaults_are_disabled_and_structurally_valid() {
    let cfg = SamlConfig::default();
    assert!(!cfg.enabled);
    assert!(cfg.allow_signup);
    assert!(cfg.want_assertions_signed);
    assert!(!cfg.is_usable());
    cfg.validate_complete().expect("disabled default must validate");
    assert_eq!(
      cfg.effective_sp_entity_id("https://myoxus.example.com/"),
      "https://myoxus.example.com/api/auth/saml/metadata"
    );
    assert_eq!(
      cfg.acs_url("https://myoxus.example.com/"),
      "https://myoxus.example.com/api/auth/saml/acs"
    );
  }

  #[test]
  fn saml_config_debug_redacts_sp_private_key() {
    let cfg = SamlConfig {
      sp_private_key: "-----BEGIN PRIVATE KEY-----\nTOPSECRETKEYMATERIAL\n-----END PRIVATE KEY-----".to_string(),
      ..SamlConfig::default()
    };
    let rendered = format!("{cfg:?}");
    assert!(!rendered.contains("TOPSECRETKEYMATERIAL"));
    assert!(rendered.contains("<redacted>"));
  }

  #[test]
  fn saml_config_requires_https_sso_url_entity_id_and_cert_when_enabled() {
    let mut cfg = SamlConfig {
      enabled: true,
      ..SamlConfig::default()
    };
    assert!(cfg.validate_complete().is_err());

    cfg.idp_entity_id = "https://idp.example.com/entity".to_string();
    cfg.idp_sso_url = "http://idp.example.com/sso".to_string();
    cfg.idp_signing_certs = vec!["-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----".to_string()];
    assert!(cfg.validate_complete().is_err(), "http SSO URL must fail");

    cfg.idp_sso_url = "https://idp.example.com/sso".to_string();
    cfg.validate_complete().expect("valid enabled SAML config must pass");
    assert!(cfg.is_usable());
  }

  #[test]
  fn saml_group_mapping_normalizes_aliases_and_rejects_duplicates() {
    let unit = Uuid::new_v4().to_string();
    let decoded = decode_saml_group_mapping(json!({
      "enabled": true,
      "default_role": "manager",
      "remove_missing_saml_memberships": false,
      "missing_groups_policy": "allow_without_memberships",
      "unknown_groups": "deny_login",
      "mappings": [
        { "provider_group": "eng", "target_unit_id": unit, "role": "member" }
      ]
    }))
    .expect("snake_case aliases must normalize cleanly");
    assert!(decoded.enabled);
    assert_eq!(decoded.default_role, "manager");
    assert!(!decoded.remove_missing_saml_memberships);
    assert_eq!(decoded.mappings.len(), 1);

    let duplicate_spelling = decode_saml_group_mapping(json!({
      "defaultRole": "member",
      "default_role": "manager"
    }));
    assert!(duplicate_spelling.is_err());

    let duplicate_group = decode_saml_group_mapping(json!({
      "enabled": true,
      "mappings": [
        { "providerGroup": "eng", "targetUnitId": unit },
        { "providerGroup": "eng", "targetUnitId": unit }
      ]
    }));
    assert!(duplicate_group.is_err());
  }
}
