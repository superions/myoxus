// SPDX-License-Identifier: AGPL-3.0-or-later
//! Instance-local MCP OAuth 2.0 application ports and `oxide-auth-async` adapters.
//!
//! This module owns the client-agnostic authorization-server boundary for every
//! standards-compliant MCP client (Google Antigravity, OpenAI Codex desktop,
//! ChatGPT Web, and other CIMD-capable clients):
//!
//! - On-demand HTTPS Client ID Metadata Document (CIMD) resolution via
//!   [`CimdClientResolver`] (no static pre-registration table or DCR store).
//! - Strict redirect URI validation: exact string match for verified HTTPS
//!   callbacks, or RFC 8252 §7.3 loopback port matching only when the CIMD
//!   registers an `http` loopback callback (`127.0.0.1`, `[::1]`, `localhost`).
//! - Required `S256` PKCE (`plain` permanently disabled) and canonical RFC 8707
//!   `resource` (`<origin>/mcp`) enforcement via [`build_mcp_oauth_addons`].
//! - Async `oxide_auth_async::primitives::{Registrar, Authorizer, Issuer}`
//!   adapters backed by application ports so Tokio is never blocked on sync I/O
//!   and production never retains in-memory example stores.

use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};
use myoxus_domain::entities::ApiKey;
use myoxus_domain::ids::{ApiKeyId, UserId};
use oxide_auth::frontends::simple::extensions::{
  AccessTokenAddon, AccessTokenRequest, AddonList, AddonResult, AuthorizationAddon, AuthorizationRequest, Pkce,
};
use oxide_auth::primitives::grant::{Extensions, Grant, GrantExtension, Value};
use oxide_auth::primitives::issuer::{IssuedToken, RefreshedToken, TokenType};
use oxide_auth::primitives::registrar::{BoundClient, ClientUrl, ExactUrl, PreGrant, RegisteredUrl, RegistrarError};
use oxide_auth::primitives::scope::Scope;
use oxide_auth_async::primitives::{Authorizer, Issuer, Registrar};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::str::FromStr;
use std::sync::Arc;
use thiserror::Error;
use tracing::{debug, warn};
use url::{Host, Url};
use uuid::Uuid;

use crate::api_key::{
  OAUTH_PROTOCOL_SCOPE_OFFLINE_ACCESS, generate_key_material, hash_secret_token, validate_oauth_requested_scopes,
};

/// Distinct bearer prefix for OAuth-issued MCP access tokens so MCP middleware
/// always routes them through OAuth grant/policy checks and never falls back to
/// manual API-key authentication.
pub const MCP_OAUTH_ACCESS_TOKEN_PREFIX: &str = "myoxus_oauth_";
/// Opaque prefix for single-use MCP OAuth authorization codes (hashed at rest).
pub const MCP_OAUTH_AUTH_CODE_PREFIX: &str = "myoxus_code_";
/// Opaque prefix for single-use rotating MCP OAuth refresh tokens (hashed at rest).
pub const MCP_OAUTH_REFRESH_TOKEN_PREFIX: &str = "myoxus_rt_";

/// Default lifetime for short-lived authorization requests and codes (5 minutes).
pub const MCP_OAUTH_AUTH_REQUEST_TTL_SECONDS: i64 = 5 * 60;
/// Default lifetime for OAuth access tokens (1 hour).
pub const MCP_OAUTH_ACCESS_TOKEN_TTL_SECONDS: i64 = 60 * 60;
/// Absolute lifetime for an OAuth grant and refresh-token family (30 days).
/// Refresh rotation never extends this ceiling.
pub const MCP_OAUTH_GRANT_FAMILY_TTL_SECONDS: i64 = 30 * 24 * 60 * 60;

/// Canonical OAuth grant scope tokens admitted by Myoxus MCP OAuth.
pub const MCP_OAUTH_SCOPE_READ_WORKSPACES: &str = "read:workspaces";
pub const MCP_OAUTH_SCOPE_READ_DOCS: &str = "read:docs";
pub const MCP_OAUTH_SCOPE_WRITE_DOCS: &str = "write:docs";
pub const MCP_OAUTH_SCOPE_OFFLINE_ACCESS: &str = "offline_access";

/// Default readonly scope set applied when an automatic CIMD client omits `scope`.
pub const MCP_OAUTH_DEFAULT_READONLY_SCOPES: &[&str] = &[MCP_OAUTH_SCOPE_READ_WORKSPACES, MCP_OAUTH_SCOPE_READ_DOCS];

/// Private extension identifier used on [`Grant`] to bind the canonical RFC 8707
/// MCP resource indicator across authorization and token exchange.
pub const MCP_RESOURCE_EXTENSION_ID: &str = "myoxus_mcp_resource";
/// Private extension identifier carrying persisted authorization-request binding
/// metadata across `oxide-auth`'s `AccessTokenFlow` `Extend -> Issue` transition.
pub const MCP_GRANT_BINDING_EXTENSION_ID: &str = "myoxus_grant_binding";
/// Private extension identifier carrying pending authorization-request ID during
/// `AuthorizationFlow` consent completion.
pub const MCP_AUTH_REQUEST_CONTEXT_EXTENSION_ID: &str = "myoxus_auth_request_context";

/// Errors produced by the MCP OAuth application boundary.
#[derive(Debug, Error)]
pub enum McpOAuthError {
  #[error("invalid OAuth client metadata: {0}")]
  InvalidClient(String),
  #[error("invalid redirect URI: {0}")]
  InvalidRedirectUri(String),
  #[error("invalid OAuth scope: {0}")]
  InvalidScope(String),
  #[error("invalid OAuth resource indicator: {0}")]
  InvalidResource(String),
  #[error("OAuth client authentication rejected")]
  ClientAuthenticationRejected,
  #[error("OAuth authorization grant rejected: {0}")]
  InvalidGrant(String),
  #[error("OAuth backend error: {0}")]
  Backend(String),
}

/// Verified Client ID Metadata Document (CIMD) resolved on demand for a client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedCimdClient {
  /// Exact HTTPS URL serving as both `client_id` and self-identified metadata URI.
  pub client_id: String,
  /// Sanitized human-readable client name for consent and connection listing.
  pub client_name: String,
  /// Verified origin (`scheme://host[:port]`) of the CIMD URL.
  pub client_origin: String,
  /// Verified `redirect_uris` declared by the CIMD.
  pub redirect_uris: Vec<String>,
  /// Verified `grant_types` declared by the CIMD.
  pub grant_types: Vec<String>,
  /// Verified `token_endpoint_auth_method` (must be `"none"`).
  pub token_endpoint_auth_method: String,
}

impl VerifiedCimdClient {
  /// Returns `true` when the client metadata authorizes `refresh_token` grants.
  pub fn supports_refresh_token(&self) -> bool {
    self.grant_types.iter().any(|g| g == "refresh_token")
  }
}

/// Canonical instance-bound OAuth issuer and MCP resource identifiers derived
/// strictly from effective `server.origin` (never from request `Host` headers).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpOAuthInstanceOrigin {
  issuer: String,
  resource: String,
}

impl McpOAuthInstanceOrigin {
  /// Constructs canonical `issuer` (`<origin>`) and `resource` (`<origin>/mcp`)
  /// from the effective `server.origin`.
  ///
  /// Production requires `https://`; `http://` is permitted only for loopback
  /// hosts (`localhost`, `127.0.0.1`, `[::1]`) in local development/test harnesses.
  pub fn from_effective_origin(raw_origin: &str) -> Result<Self, McpOAuthError> {
    let trimmed = raw_origin.trim().trim_end_matches('/');
    let parsed = Url::parse(trimmed)
      .map_err(|_| McpOAuthError::InvalidResource("effective server.origin is not a valid URL".into()))?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
      return Err(McpOAuthError::InvalidResource(
        "effective server.origin must not contain credentials".into(),
      ));
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
      return Err(McpOAuthError::InvalidResource(
        "effective server.origin must not contain query or fragment".into(),
      ));
    }
    if parsed.path() != "/" && !parsed.path().is_empty() {
      return Err(McpOAuthError::InvalidResource(
        "effective server.origin must not contain a path".into(),
      ));
    }
    match parsed.scheme() {
      "https" => {}
      "http" if is_loopback_url(&parsed) => {}
      _ => {
        return Err(McpOAuthError::InvalidResource(
          "OAuth issuer requires HTTPS (loopback HTTP allowed only locally)".into(),
        ));
      }
    }
    let issuer = parsed.origin().ascii_serialization();
    let resource = format!("{issuer}/mcp");
    Ok(Self { issuer, resource })
  }

  pub fn issuer(&self) -> &str {
    &self.issuer
  }

  pub fn resource(&self) -> &str {
    &self.resource
  }

  pub fn resource_metadata_url(&self) -> String {
    format!("{}/.well-known/oauth-protected-resource/mcp", self.issuer)
  }

  /// Validates an RFC 8707 `resource` indicator against this instance's canonical
  /// `<origin>/mcp` resource URI.
  pub fn validate_resource(&self, candidate: &str) -> Result<(), McpOAuthError> {
    if candidate == self.resource {
      Ok(())
    } else {
      Err(McpOAuthError::InvalidResource(
        "resource parameter does not match canonical MCP resource".into(),
      ))
    }
  }
}

/// Returns `true` when `url` targets a loopback host (`127.0.0.1`, `[::1]`, `localhost`).
pub fn is_loopback_url(url: &Url) -> bool {
  match url.host() {
    Some(Host::Domain(domain)) => domain.eq_ignore_ascii_case("localhost"),
    Some(Host::Ipv4(ip)) => ip.is_loopback(),
    Some(Host::Ipv6(ip)) => ip.is_loopback(),
    None => false,
  }
}

/// Validates a requested OAuth `redirect_uri` against the verified `redirect_uris`
/// list from a fetched CIMD document.
///
/// Rules:
/// - Rejects wildcards, embedded credentials, fragments, and non-loopback `http://`.
/// - For registered `https://` URIs: requires an exact byte-for-byte string match.
/// - For registered `http://` loopback URIs (`127.0.0.1`, `[::1]`, `localhost`):
///   applies RFC 8252 §7.3 loopback matching (exact scheme, exact loopback host,
///   exact path, exact query, any ephemeral port).
pub fn validate_redirect_uri_against_cimd(
  requested: &str,
  registered_uris: &[String],
) -> Result<ExactUrl, McpOAuthError> {
  if requested.is_empty() || requested.contains('*') {
    return Err(McpOAuthError::InvalidRedirectUri(
      "redirect_uri must be a concrete URI without wildcards".into(),
    ));
  }
  let req_url =
    Url::parse(requested).map_err(|_| McpOAuthError::InvalidRedirectUri("malformed redirect_uri".into()))?;
  if !req_url.username().is_empty() || req_url.password().is_some() || req_url.fragment().is_some() {
    return Err(McpOAuthError::InvalidRedirectUri(
      "redirect_uri must not contain userinfo or fragments".into(),
    ));
  }

  let matched = match req_url.scheme() {
    "https" => registered_uris.iter().any(|reg| reg == requested),
    "http" if is_loopback_url(&req_url) => registered_uris.iter().any(|reg| {
      if reg.contains('*') {
        return false;
      }
      let Ok(reg_url) = Url::parse(reg) else {
        return false;
      };
      reg_url.scheme() == "http"
        && is_loopback_url(&reg_url)
        && reg_url.username().is_empty()
        && reg_url.password().is_none()
        && reg_url.fragment().is_none()
        && same_loopback_host(&req_url, &reg_url)
        && req_url.path() == reg_url.path()
        && req_url.query() == reg_url.query()
    }),
    _ => false,
  };

  if !matched {
    return Err(McpOAuthError::InvalidRedirectUri(
      "redirect_uri does not match verified client metadata".into(),
    ));
  }

  ExactUrl::from_str(requested)
    .map_err(|_| McpOAuthError::InvalidRedirectUri("redirect_uri is not a valid ExactUrl".into()))
}

fn same_loopback_host(a: &Url, b: &Url) -> bool {
  match (a.host(), b.host()) {
    (Some(Host::Domain(da)), Some(Host::Domain(db))) => da.eq_ignore_ascii_case(db),
    (Some(Host::Ipv4(ia)), Some(Host::Ipv4(ib))) => ia == ib,
    (Some(Host::Ipv6(ia)), Some(Host::Ipv6(ib))) => ia == ib,
    _ => false,
  }
}

/// Validates and normalizes an OAuth scope request for registration/negotiation
/// through the shared [`validate_oauth_requested_scopes`] owner.
///
/// - When `scope` is `None` (or empty), returns the readonly default
///   (`read:workspaces read:docs`).
/// - When `scope` is `Some`, every token must be in the admitted OAuth set
///   (`read:workspaces`, `read:docs`, `write:docs`, `offline_access`) and
///   include at least one MCP operation scope.
pub fn negotiate_oauth_scope(requested: Option<Scope>) -> Result<Scope, McpOAuthError> {
  match requested {
    None => Scope::from_str(&MCP_OAUTH_DEFAULT_READONLY_SCOPES.join(" "))
      .map_err(|_| McpOAuthError::InvalidScope("failed to build default readonly scope".into())),
    Some(scope) => {
      let raw_tokens: Vec<String> = scope.iter().map(str::to_string).collect();
      if raw_tokens.is_empty() {
        return Scope::from_str(&MCP_OAUTH_DEFAULT_READONLY_SCOPES.join(" "))
          .map_err(|_| McpOAuthError::InvalidScope("empty scope".into()));
      }
      let admitted =
        validate_oauth_requested_scopes(&raw_tokens).map_err(|err| McpOAuthError::InvalidScope(err.to_string()))?;
      Scope::from_str(&admitted.join(" "))
        .map_err(|_| McpOAuthError::InvalidScope("invalid scope serialization".into()))
    }
  }
}

/// Validated OAuth authorization scope plan produced at `GET /authorize`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OAuthScopeRequest {
  /// `true` when the client omitted `scope` (or sent whitespace only).
  pub scope_omitted: bool,
  /// Validated requested scopes (defaults to `read:workspaces read:docs` when omitted).
  pub requested_scopes: Vec<String>,
  /// `true` ONLY when `scope` was omitted, allowing the server consent form to
  /// offer the optional unchecked `write:docs` checkbox.
  pub can_offer_optional_write: bool,
  /// `true` when the verified CIMD allows `refresh_token` and either
  /// `offline_access` was explicitly requested or `scope` was omitted.
  pub can_issue_refresh_token: bool,
}

/// User choices submitted on the server-rendered OAuth consent form.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OAuthConsentDecision {
  /// Optional `write:docs` opt-in; honored ONLY when the client omitted `scope`.
  pub allow_write_docs: bool,
  /// Consent to continued access up to the stated 30-day grant expiry when the
  /// client omitted `scope` and supports `refresh_token`.
  pub allow_continued_access: bool,
}

/// Final admitted grant produced when the user approves consent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdmittedOAuthConsent {
  /// Exact OAuth scopes returned in the token response (RFC 6749 §3.3).
  pub granted_scopes: Vec<String>,
  /// Exact MCP operation scopes written to `api_keys.scopes` (never includes
  /// protocol-only `offline_access`).
  pub mcp_operation_scopes: Vec<String>,
  /// Whether to mint a rotating refresh-token family for this grant.
  pub issue_refresh_token: bool,
}

/// Evaluates an incoming OAuth `scope` query parameter against the shared
/// credential scope admission rules and the client's verified CIMD metadata.
pub fn plan_oauth_authorization_scopes(
  raw_scope_param: Option<&str>,
  client: &VerifiedCimdClient,
) -> Result<OAuthScopeRequest, McpOAuthError> {
  let raw_tokens: Vec<String> = raw_scope_param
    .map(|raw| raw.split_ascii_whitespace().map(str::to_string).collect())
    .unwrap_or_default();

  if raw_tokens.is_empty() {
    return Ok(OAuthScopeRequest {
      scope_omitted: true,
      requested_scopes: MCP_OAUTH_DEFAULT_READONLY_SCOPES
        .iter()
        .map(|s| (*s).to_string())
        .collect(),
      can_offer_optional_write: true,
      can_issue_refresh_token: client.supports_refresh_token(),
    });
  }

  let validated =
    validate_oauth_requested_scopes(&raw_tokens).map_err(|err| McpOAuthError::InvalidScope(err.to_string()))?;
  let offline_requested = validated
    .iter()
    .any(|token| token == OAUTH_PROTOCOL_SCOPE_OFFLINE_ACCESS);

  Ok(OAuthScopeRequest {
    scope_omitted: false,
    requested_scopes: validated,
    can_offer_optional_write: false,
    can_issue_refresh_token: client.supports_refresh_token() && offline_requested,
  })
}

/// Resolves the final consented OAuth scopes, MCP operation scopes, and
/// refresh-token eligibility from the persisted authorization request and the
/// user's consent form submission.
///
/// Invariants:
/// - Explicit `scope` requests NEVER widen (even if `allow_write_docs` is set).
/// - Omitted `scope` requests default to readonly (`read:workspaces read:docs`)
///   and optionally include `write:docs` only when `decision.allow_write_docs`
///   is explicitly checked.
/// - `offline_access` never enters `mcp_operation_scopes` (`api_keys.scopes`).
/// - Refresh tokens are issued only when the client's verified CIMD `grant_types`
///   includes `"refresh_token"` AND either `offline_access` was explicitly
///   requested or `scope` was omitted and the user consented to continued access.
pub fn resolve_oauth_consent_grant(
  scope_omitted: bool,
  requested_scopes: &[String],
  client_supports_refresh: bool,
  decision: OAuthConsentDecision,
) -> Result<AdmittedOAuthConsent, McpOAuthError> {
  let validated =
    validate_oauth_requested_scopes(requested_scopes).map_err(|err| McpOAuthError::InvalidScope(err.to_string()))?;

  if !scope_omitted {
    let mcp_operation_scopes = filter_mcp_operation_scopes(&validated);
    if mcp_operation_scopes.is_empty() {
      return Err(McpOAuthError::InvalidScope(
        "explicit OAuth scope must include at least one MCP operation scope".into(),
      ));
    }
    let offline_requested = validated
      .iter()
      .any(|token| token == OAUTH_PROTOCOL_SCOPE_OFFLINE_ACCESS);
    return Ok(AdmittedOAuthConsent {
      granted_scopes: validated,
      mcp_operation_scopes,
      issue_refresh_token: client_supports_refresh && offline_requested,
    });
  }

  let mut granted_scopes: Vec<String> = MCP_OAUTH_DEFAULT_READONLY_SCOPES
    .iter()
    .map(|s| (*s).to_string())
    .collect();
  if decision.allow_write_docs {
    granted_scopes.push(MCP_OAUTH_SCOPE_WRITE_DOCS.to_string());
  }
  let mcp_operation_scopes = filter_mcp_operation_scopes(&granted_scopes);
  Ok(AdmittedOAuthConsent {
    granted_scopes,
    mcp_operation_scopes,
    issue_refresh_token: client_supports_refresh && decision.allow_continued_access,
  })
}

/// Extracts deterministically ordered scope tokens from an `oxide-auth` [`Scope`].
pub fn canonical_scope_tokens(scope: &Scope) -> Vec<String> {
  const ORDER: &[&str] = &[
    MCP_OAUTH_SCOPE_READ_WORKSPACES,
    MCP_OAUTH_SCOPE_READ_DOCS,
    MCP_OAUTH_SCOPE_WRITE_DOCS,
    MCP_OAUTH_SCOPE_OFFLINE_ACCESS,
  ];
  let present: Vec<&str> = scope.iter().collect();
  let mut out = Vec::with_capacity(present.len());
  for &canonical in ORDER {
    if present.contains(&canonical) {
      out.push(canonical.to_string());
    }
  }
  for token in present {
    if !ORDER.contains(&token) && !out.iter().any(|existing| existing == token) {
      out.push(token.to_string());
    }
  }
  out
}

/// Filters granted OAuth scopes down to MCP operation scopes stored on
/// `api_keys.scopes`. Protocol scopes such as `offline_access` never become
/// MCP operation scopes.
pub fn filter_mcp_operation_scopes(granted_scopes: &[String]) -> Vec<String> {
  granted_scopes
    .iter()
    .filter(|scope| scope.as_str() != MCP_OAUTH_SCOPE_OFFLINE_ACCESS)
    .cloned()
    .collect()
}

/// Builds the sanitized `api_keys.name` label for an OAuth grant so the
/// single `mcp_api_key_created` security notification carries the verified
/// CIMD `client_name`.
pub fn oauth_api_key_name(client_name: &str) -> String {
  let cleaned: String = client_name
    .chars()
    .filter(|ch| !ch.is_control())
    .collect::<String>()
    .split_whitespace()
    .collect::<Vec<_>>()
    .join(" ");
  let truncated: String = cleaned.chars().take(80).collect();
  if truncated.is_empty() {
    "MCP OAuth Client".to_string()
  } else {
    truncated
  }
}

// ─── Transactional Persistence DTOs & Port ────────────────────────────────────

/// Input for creating a pending OAuth authorization request (`GET /authorize`).
#[derive(Debug, Clone)]
pub struct NewAuthorizationRequest {
  pub csrf_token_hash: String,
  pub client_id: String,
  pub client_name: String,
  pub client_origin: String,
  pub redirect_uri: String,
  pub resource: String,
  pub state: Option<String>,
  pub code_challenge: String,
  pub scope_omitted: bool,
  pub requested_scopes: Vec<String>,
  pub refresh_allowed: bool,
  pub user_id: Option<UserId>,
  pub session_id: Option<Uuid>,
  pub expires_at: DateTime<Utc>,
}

/// Persisted authorization request / authorization code record.
#[derive(Debug, Clone)]
pub struct AuthorizationRequestRecord {
  pub id: Uuid,
  pub csrf_token_hash: String,
  pub client_id: String,
  pub client_name: String,
  pub client_origin: String,
  pub redirect_uri: String,
  pub resource: String,
  pub state: Option<String>,
  pub code_challenge: String,
  pub scope_omitted: bool,
  pub requested_scopes: Vec<String>,
  pub granted_scopes: Vec<String>,
  pub refresh_allowed: bool,
  pub user_id: Option<UserId>,
  pub session_id: Option<Uuid>,
  pub code_issued_at: Option<DateTime<Utc>>,
  pub consumed_at: Option<DateTime<Utc>>,
  pub expires_at: DateTime<Utc>,
  pub created_at: DateTime<Utc>,
}

/// Input binding an authorization code to an existing pending request after
/// explicit user consent.
#[derive(Debug, Clone)]
pub struct BindAuthorizationCodeInput {
  pub request_id: Uuid,
  pub user_id: UserId,
  pub session_id: Option<Uuid>,
  pub granted_scopes: Vec<String>,
  pub refresh_allowed: bool,
  pub code_hash: String,
}

/// Input issuing an authorization code directly when no prior pending request
/// row exists (for example in direct `AuthorizationFlow` unit/contract paths).
#[derive(Debug, Clone)]
pub struct DirectAuthorizationCodeInput {
  pub user_id: UserId,
  pub session_id: Option<Uuid>,
  pub client_id: String,
  pub client_name: String,
  pub client_origin: String,
  pub redirect_uri: String,
  pub resource: String,
  pub code_challenge: String,
  pub requested_scopes: Vec<String>,
  pub granted_scopes: Vec<String>,
  pub refresh_allowed: bool,
  pub code_hash: String,
  pub expires_at: DateTime<Utc>,
}

/// Persisted MCP OAuth grant linked 1:1 to an `api_keys` row.
#[derive(Debug, Clone)]
pub struct McpOAuthGrantRecord {
  pub id: Uuid,
  pub api_key_id: ApiKeyId,
  pub user_id: UserId,
  pub client_id: String,
  pub client_name: String,
  pub client_origin: String,
  pub redirect_uri: String,
  pub resource: String,
  pub requested_scopes: Vec<String>,
  pub granted_scopes: Vec<String>,
  pub refresh_allowed: bool,
  pub family_expires_at: DateTime<Utc>,
  pub access_expires_at: Option<DateTime<Utc>>,
  pub last_refreshed_at: Option<DateTime<Utc>>,
  pub created_at: DateTime<Utc>,
}

/// Result of atomically consuming an authorization code and minting the initial
/// grant, `api_keys` row (with one `mcp_api_key_created` outbox row), and
/// optional generation-1 refresh token.
#[derive(Clone)]
pub struct IssuedGrantTokens {
  pub grant: McpOAuthGrantRecord,
  pub api_key: ApiKey,
  pub access_token: String,
  pub refresh_token: Option<String>,
  pub access_expires_at: DateTime<Utc>,
}

impl std::fmt::Debug for IssuedGrantTokens {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("IssuedGrantTokens")
      .field("grant_id", &self.grant.id)
      .field("api_key_id", &self.api_key.id)
      .field("has_refresh_token", &self.refresh_token.is_some())
      .field("access_expires_at", &self.access_expires_at)
      .finish_non_exhaustive()
  }
}

/// Active unconsumed refresh token joined with its parent grant.
#[derive(Debug, Clone)]
pub struct RecoveredRefreshGrant {
  pub grant: McpOAuthGrantRecord,
  pub refresh_token_id: Uuid,
  pub generation: i32,
}

/// Result of atomically consuming a refresh token, rotating `api_keys` in place
/// on the existing `ApiKey.id` (with zero duplicate outbox rows), and inserting
/// the next refresh-token generation.
#[derive(Clone)]
pub struct RefreshedGrantTokens {
  pub grant_id: Uuid,
  pub api_key_id: ApiKeyId,
  pub access_token: String,
  pub refresh_token: String,
  pub access_expires_at: DateTime<Utc>,
  pub granted_scopes: Vec<String>,
}

impl std::fmt::Debug for RefreshedGrantTokens {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("RefreshedGrantTokens")
      .field("grant_id", &self.grant_id)
      .field("api_key_id", &self.api_key_id)
      .field("access_expires_at", &self.access_expires_at)
      .finish_non_exhaustive()
  }
}

/// Active OAuth-issued `api_keys` credential joined with its live grant row.
#[derive(Debug, Clone)]
pub struct ActiveOAuthAccessKey {
  pub api_key: ApiKey,
  pub grant: McpOAuthGrantRecord,
}

/// Authoritative transactional persistence port for MCP OAuth authorization
/// requests, grants, and refresh-token families.
#[async_trait]
pub trait McpOAuthStore: Send + Sync {
  async fn create_authorization_request(
    &self,
    input: NewAuthorizationRequest,
  ) -> Result<AuthorizationRequestRecord, McpOAuthError>;

  async fn find_authorization_request(&self, id: Uuid) -> Result<Option<AuthorizationRequestRecord>, McpOAuthError>;

  async fn bind_authorization_request_session(
    &self,
    request_id: Uuid,
    user_id: UserId,
    session_id: Uuid,
  ) -> Result<AuthorizationRequestRecord, McpOAuthError>;

  async fn issue_authorization_code_for_request(
    &self,
    input: BindAuthorizationCodeInput,
  ) -> Result<AuthorizationRequestRecord, McpOAuthError>;

  async fn issue_direct_authorization_code(
    &self,
    input: DirectAuthorizationCodeInput,
  ) -> Result<AuthorizationRequestRecord, McpOAuthError>;

  async fn find_unconsumed_authorization_code(
    &self,
    code_hash: &str,
  ) -> Result<Option<AuthorizationRequestRecord>, McpOAuthError>;

  async fn burn_authorization_code(&self, code_hash: &str) -> Result<bool, McpOAuthError>;

  async fn cancel_authorization_request(&self, request_id: Uuid) -> Result<bool, McpOAuthError>;

  async fn exchange_code_for_grant(
    &self,
    request_id: Uuid,
    code_hash: &str,
    api_key_name: String,
    mcp_scopes: Vec<String>,
    granted_scopes: Vec<String>,
    now: DateTime<Utc>,
  ) -> Result<IssuedGrantTokens, McpOAuthError>;

  async fn recover_refresh_token(
    &self,
    refresh_token_hash: &str,
    now: DateTime<Utc>,
  ) -> Result<Option<RecoveredRefreshGrant>, McpOAuthError>;

  async fn rotate_refresh_token(
    &self,
    refresh_token_hash: &str,
    narrowed_mcp_scopes: Option<Vec<String>>,
    narrowed_granted_scopes: Option<Vec<String>>,
    now: DateTime<Utc>,
  ) -> Result<RefreshedGrantTokens, McpOAuthError>;

  async fn find_active_grant_by_access_key_hash(
    &self,
    key_hash: &str,
    expected_resource: &str,
    now: DateTime<Utc>,
  ) -> Result<Option<ActiveOAuthAccessKey>, McpOAuthError>;

  async fn list_active_grants_for_user(
    &self,
    user_id: UserId,
    now: DateTime<Utc>,
  ) -> Result<Vec<McpOAuthGrantRecord>, McpOAuthError>;

  async fn revoke_grant_for_user(&self, grant_id: Uuid, user_id: UserId) -> Result<bool, McpOAuthError>;

  async fn revoke_by_token_hash(
    &self,
    token_hash: &str,
    expected_client_id: Option<&str>,
  ) -> Result<bool, McpOAuthError>;
}

// ─── Application Ports ────────────────────────────────────────────────────────

/// Async port resolving and validating HTTPS Client ID Metadata Documents (CIMD)
/// on demand (implemented in `myoxus-infrastructure` with bounded SSRF policy).
#[async_trait]
pub trait CimdClientResolver: Send + Sync {
  async fn resolve_client(&self, client_id: &str) -> Result<VerifiedCimdClient, McpOAuthError>;
}

/// Async persistence port for short-lived single-use OAuth authorization codes.
#[async_trait]
pub trait McpOAuthAuthorizerPort: Send + Sync {
  async fn issue_code(&self, grant: Grant) -> Result<String, McpOAuthError>;
  async fn consume_code(&self, code: &str) -> Result<Option<Grant>, McpOAuthError>;
}

/// Async transactional port for OAuth token issuance and in-place refresh rotation.
#[async_trait]
pub trait McpOAuthIssuerPort: Send + Sync {
  async fn issue_token(&self, grant: Grant) -> Result<IssuedToken, McpOAuthError>;
  async fn refresh_token(&self, refresh_token: &str, grant: Grant) -> Result<RefreshedToken, McpOAuthError>;
  async fn recover_refresh_grant(&self, refresh_token: &str) -> Result<Option<Grant>, McpOAuthError>;
}

// ─── oxide-auth-async Primitive Adapters ──────────────────────────────────────

/// Async `oxide_auth_async::primitives::Registrar` backed by on-demand CIMD
/// resolution rather than a static pre-registration table.
#[derive(Clone)]
pub struct McpOAuthRegistrar {
  resolver: Arc<dyn CimdClientResolver>,
}

impl McpOAuthRegistrar {
  pub fn new(resolver: Arc<dyn CimdClientResolver>) -> Self {
    Self { resolver }
  }
}

#[async_trait]
impl Registrar for McpOAuthRegistrar {
  async fn bound_redirect<'a>(&self, bound: ClientUrl<'a>) -> Result<BoundClient<'a>, RegistrarError> {
    let client_id = bound.client_id.as_ref();
    let Some(requested_redirect) = bound.redirect_uri.as_ref() else {
      debug!(client_id = %client_id, "rejecting OAuth authorize without explicit redirect_uri");
      return Err(RegistrarError::Unspecified);
    };

    let client = self
      .resolver
      .resolve_client(client_id)
      .await
      .map_err(|err| map_registrar_error(&err))?;
    if client.token_endpoint_auth_method != "none" {
      warn!(client_id = %client.client_id, "rejecting non-public CIMD client");
      return Err(RegistrarError::Unspecified);
    }

    let exact = validate_redirect_uri_against_cimd(requested_redirect.as_str(), &client.redirect_uris)
      .map_err(|_| RegistrarError::Unspecified)?;

    Ok(BoundClient {
      client_id: Cow::Owned(client.client_id),
      redirect_uri: Cow::Owned(RegisteredUrl::Exact(exact)),
    })
  }

  async fn negotiate<'a>(&self, client: BoundClient<'a>, scope: Option<Scope>) -> Result<PreGrant, RegistrarError> {
    let negotiated = negotiate_oauth_scope(scope).map_err(|_| RegistrarError::Unspecified)?;
    Ok(PreGrant {
      client_id: client.client_id.into_owned(),
      redirect_uri: client.redirect_uri.into_owned(),
      scope: negotiated,
    })
  }

  async fn check(&self, client_id: &str, passphrase: Option<&[u8]>) -> Result<(), RegistrarError> {
    // Public CIMD clients (`token_endpoint_auth_method: "none"`) must never
    // authenticate with client secrets or HTTP Basic passphrases.
    if passphrase.is_some() {
      return Err(RegistrarError::Unspecified);
    }
    let client = self
      .resolver
      .resolve_client(client_id)
      .await
      .map_err(|err| map_registrar_error(&err))?;
    if client.token_endpoint_auth_method != "none" {
      return Err(RegistrarError::Unspecified);
    }
    Ok(())
  }
}

fn map_registrar_error(err: &McpOAuthError) -> RegistrarError {
  match err {
    McpOAuthError::Backend(_) => RegistrarError::PrimitiveError,
    _ => RegistrarError::Unspecified,
  }
}

/// Async `oxide_auth_async::primitives::Authorizer` backed by [`McpOAuthAuthorizerPort`].
pub struct McpOAuthAuthorizer {
  port: Arc<dyn McpOAuthAuthorizerPort>,
}

impl McpOAuthAuthorizer {
  pub fn new(port: Arc<dyn McpOAuthAuthorizerPort>) -> Self {
    Self { port }
  }
}

#[async_trait]
impl Authorizer for McpOAuthAuthorizer {
  async fn authorize(&mut self, grant: Grant) -> Result<String, ()> {
    self.port.issue_code(grant).await.map_err(|err| {
      warn!(error = %err, "failed to issue MCP OAuth authorization code");
    })
  }

  async fn extract(&mut self, code: &str) -> Result<Option<Grant>, ()> {
    self.port.consume_code(code).await.map_err(|err| {
      warn!(error = %err, "failed to consume MCP OAuth authorization code");
    })
  }
}

/// Async `oxide_auth_async::primitives::Issuer` backed by [`McpOAuthIssuerPort`].
pub struct McpOAuthIssuer {
  port: Arc<dyn McpOAuthIssuerPort>,
}

impl McpOAuthIssuer {
  pub fn new(port: Arc<dyn McpOAuthIssuerPort>) -> Self {
    Self { port }
  }
}

#[async_trait]
impl Issuer for McpOAuthIssuer {
  async fn issue(&mut self, grant: Grant) -> Result<IssuedToken, ()> {
    self.port.issue_token(grant).await.map_err(|err| {
      warn!(error = %err, "failed to issue MCP OAuth token");
    })
  }

  async fn refresh(&mut self, token: &str, grant: Grant) -> Result<RefreshedToken, ()> {
    self.port.refresh_token(token, grant).await.map_err(|err| {
      warn!(error = %err, "failed to refresh MCP OAuth token");
    })
  }

  async fn recover_token(&mut self, _token: &str) -> Result<Option<Grant>, ()> {
    // Access-token authentication is owned directly by the existing MCP bearer
    // middleware against `api_keys` + OAuth grant checks rather than oxide-auth's
    // resource flow.
    Ok(None)
  }

  async fn recover_refresh(&mut self, token: &str) -> Result<Option<Grant>, ()> {
    self.port.recover_refresh_grant(token).await.map_err(|err| {
      warn!(error = %err, "failed to recover MCP OAuth refresh grant");
    })
  }
}

// ─── Protocol Extensions: Required S256 PKCE + RFC 8707 Resource ──────────────

/// `oxide-auth` code-grant addon enforcing canonical RFC 8707 `resource` binding
/// (`<origin>/mcp`) across authorization and token exchange.
#[derive(Clone, Debug)]
pub struct McpResourceAddon {
  canonical_resource: String,
}

impl McpResourceAddon {
  pub fn new(canonical_resource: impl Into<String>) -> Self {
    Self {
      canonical_resource: canonical_resource.into(),
    }
  }

  pub fn canonical_resource(&self) -> &str {
    &self.canonical_resource
  }
}

impl GrantExtension for McpResourceAddon {
  fn identifier(&self) -> &'static str {
    MCP_RESOURCE_EXTENSION_ID
  }
}

impl AuthorizationAddon for McpResourceAddon {
  fn execute(&self, request: &dyn AuthorizationRequest) -> AddonResult {
    if let Some(requested) = request.extension("resource")
      && requested.as_ref() != self.canonical_resource
    {
      return AddonResult::Err;
    }
    AddonResult::Data(Value::private(Some(self.canonical_resource.clone())))
  }
}

impl AccessTokenAddon for McpResourceAddon {
  fn execute(&self, request: &dyn AccessTokenRequest, code_data: Option<Value>) -> AddonResult {
    let bound = match code_data.and_then(|v| v.into_private_value().ok()).flatten() {
      Some(resource) if resource == self.canonical_resource => resource,
      _ => return AddonResult::Err,
    };
    if let Some(requested) = request.extension("resource")
      && requested.as_ref() != bound
    {
      return AddonResult::Err;
    }
    AddonResult::Data(Value::private(Some(bound)))
  }
}

/// Pass-through addon preserving private grant-binding metadata across
/// `oxide-auth`'s `AccessTokenFlow` `Extend -> Issue` transition so code
/// consumption, key issuance, and grant creation commit in one transaction.
#[derive(Clone, Debug, Default)]
pub struct McpGrantBindingAddon;

impl GrantExtension for McpGrantBindingAddon {
  fn identifier(&self) -> &'static str {
    MCP_GRANT_BINDING_EXTENSION_ID
  }
}

impl AuthorizationAddon for McpGrantBindingAddon {
  fn execute(&self, _request: &dyn AuthorizationRequest) -> AddonResult {
    AddonResult::Ok
  }
}

impl AccessTokenAddon for McpGrantBindingAddon {
  fn execute(&self, _request: &dyn AccessTokenRequest, code_data: Option<Value>) -> AddonResult {
    match code_data {
      Some(value) => AddonResult::Data(value),
      None => AddonResult::Ok,
    }
  }
}

/// Private serialized context attached to a `Grant` between `AuthorizationFlow`
/// consent completion and [`McpOAuthStoreAdapter::issue_code`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthRequestIssueContext {
  pub request_id: Option<Uuid>,
  pub session_id: Option<Uuid>,
  pub client_name: String,
  pub client_origin: String,
  pub requested_scopes: Vec<String>,
  pub refresh_allowed: bool,
}

/// Authorization addon attaching server-validated [`AuthRequestIssueContext`] to
/// the `Grant` built by `oxide-auth`'s `AuthorizationFlow`.
#[derive(Clone, Debug)]
pub struct McpAuthContextAddon {
  serialized: String,
}

impl McpAuthContextAddon {
  pub fn new(context: &AuthRequestIssueContext) -> Result<Self, McpOAuthError> {
    let serialized = serde_json::to_string(context).map_err(|err| McpOAuthError::Backend(err.to_string()))?;
    Ok(Self { serialized })
  }
}

impl GrantExtension for McpAuthContextAddon {
  fn identifier(&self) -> &'static str {
    MCP_AUTH_REQUEST_CONTEXT_EXTENSION_ID
  }
}

impl AuthorizationAddon for McpAuthContextAddon {
  fn execute(&self, _request: &dyn AuthorizationRequest) -> AddonResult {
    AddonResult::Data(Value::private(Some(self.serialized.clone())))
  }
}

impl AccessTokenAddon for McpAuthContextAddon {
  fn execute(&self, _request: &dyn AccessTokenRequest, _code_data: Option<Value>) -> AddonResult {
    AddonResult::Ok
  }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct GrantBindingPayload {
  request_id: Uuid,
  code_hash: String,
  client_name: String,
}

/// Adapter bridging [`McpOAuthStore`] to `oxide-auth-async`'s
/// [`McpOAuthAuthorizerPort`] and [`McpOAuthIssuerPort`].
#[derive(Clone)]
pub struct McpOAuthStoreAdapter {
  store: Arc<dyn McpOAuthStore>,
}

impl McpOAuthStoreAdapter {
  pub fn new(store: Arc<dyn McpOAuthStore>) -> Self {
    Self { store }
  }

  pub fn store(&self) -> &Arc<dyn McpOAuthStore> {
    &self.store
  }
}

fn private_ext<'a>(grant: &'a Grant, key: &str) -> Option<&'a str> {
  grant.extensions.private().find(|(k, _)| *k == key).and_then(|(_, v)| v)
}

#[async_trait]
impl McpOAuthAuthorizerPort for McpOAuthStoreAdapter {
  async fn issue_code(&self, grant: Grant) -> Result<String, McpOAuthError> {
    let user_id =
      Uuid::parse_str(&grant.owner_id).map_err(|_| McpOAuthError::InvalidGrant("invalid owner_id on grant".into()))?;
    let pkce_encoded =
      private_ext(&grant, "pkce").ok_or_else(|| McpOAuthError::InvalidGrant("missing S256 PKCE challenge".into()))?;
    let code_challenge = pkce_encoded
      .strip_suffix('S')
      .ok_or_else(|| McpOAuthError::InvalidGrant("PKCE method must be S256".into()))?
      .to_string();
    let resource = private_ext(&grant, MCP_RESOURCE_EXTENSION_ID)
      .ok_or_else(|| McpOAuthError::InvalidResource("missing canonical MCP resource binding".into()))?
      .to_string();

    let ctx = private_ext(&grant, MCP_AUTH_REQUEST_CONTEXT_EXTENSION_ID)
      .and_then(|raw| serde_json::from_str::<AuthRequestIssueContext>(raw).ok());

    let granted_scopes = canonical_scope_tokens(&grant.scope);
    let material = generate_key_material(MCP_OAUTH_AUTH_CODE_PREFIX);

    if let Some(AuthRequestIssueContext {
      request_id: Some(request_id),
      session_id,
      refresh_allowed,
      ..
    }) = ctx
    {
      self
        .store
        .issue_authorization_code_for_request(BindAuthorizationCodeInput {
          request_id,
          user_id,
          session_id,
          granted_scopes,
          refresh_allowed,
          code_hash: material.key_hash,
        })
        .await?;
    } else {
      let (session_id, client_name, client_origin, requested_scopes, refresh_allowed) = match ctx {
        Some(c) => (
          c.session_id,
          c.client_name,
          c.client_origin,
          c.requested_scopes,
          c.refresh_allowed,
        ),
        None => {
          let origin = Url::parse(&grant.client_id)
            .map(|u| u.origin().ascii_serialization())
            .unwrap_or_default();
          let refresh = granted_scopes
            .iter()
            .any(|s| s.as_str() == MCP_OAUTH_SCOPE_OFFLINE_ACCESS);
          (None, grant.client_id.clone(), origin, granted_scopes.clone(), refresh)
        }
      };
      let expires_at = Utc::now() + Duration::seconds(MCP_OAUTH_AUTH_REQUEST_TTL_SECONDS);
      self
        .store
        .issue_direct_authorization_code(DirectAuthorizationCodeInput {
          user_id,
          session_id,
          client_id: grant.client_id,
          client_name,
          client_origin,
          redirect_uri: grant.redirect_uri.to_string(),
          resource,
          code_challenge,
          requested_scopes,
          granted_scopes,
          refresh_allowed,
          code_hash: material.key_hash,
          expires_at,
        })
        .await?;
    }

    Ok(material.plaintext)
  }

  async fn consume_code(&self, code: &str) -> Result<Option<Grant>, McpOAuthError> {
    let code_hash = hash_secret_token(code);
    let Some(record) = self.store.find_unconsumed_authorization_code(&code_hash).await? else {
      return Ok(None);
    };
    if record.expires_at <= Utc::now() || record.consumed_at.is_some() {
      return Ok(None);
    }
    let Some(user_id) = record.user_id else {
      return Ok(None);
    };
    let redirect_uri = Url::parse(&record.redirect_uri)
      .map_err(|_| McpOAuthError::InvalidRedirectUri("stored redirect_uri is invalid".into()))?;
    let scope = Scope::from_str(&record.granted_scopes.join(" "))
      .map_err(|_| McpOAuthError::InvalidScope("stored granted_scopes are invalid".into()))?;

    let mut extensions = Extensions::new();
    extensions.set_raw(
      "pkce".to_string(),
      Value::private(Some(format!("{}S", record.code_challenge))),
    );
    extensions.set_raw(
      MCP_RESOURCE_EXTENSION_ID.to_string(),
      Value::private(Some(record.resource)),
    );
    let binding = serde_json::to_string(&GrantBindingPayload {
      request_id: record.id,
      code_hash,
      client_name: record.client_name,
    })
    .map_err(|err| McpOAuthError::Backend(err.to_string()))?;
    extensions.set_raw(
      MCP_GRANT_BINDING_EXTENSION_ID.to_string(),
      Value::private(Some(binding)),
    );

    Ok(Some(Grant {
      owner_id: user_id.to_string(),
      client_id: record.client_id,
      scope,
      redirect_uri,
      until: record.expires_at,
      extensions,
    }))
  }
}

#[async_trait]
impl McpOAuthIssuerPort for McpOAuthStoreAdapter {
  async fn issue_token(&self, grant: Grant) -> Result<IssuedToken, McpOAuthError> {
    let binding_raw = private_ext(&grant, MCP_GRANT_BINDING_EXTENSION_ID)
      .ok_or_else(|| McpOAuthError::InvalidGrant("missing authorization-request binding".into()))?;
    let binding: GrantBindingPayload = serde_json::from_str(binding_raw)
      .map_err(|_| McpOAuthError::InvalidGrant("corrupt authorization-request binding".into()))?;
    let granted_scopes = canonical_scope_tokens(&grant.scope);
    let mcp_scopes = filter_mcp_operation_scopes(&granted_scopes);
    let api_key_name = oauth_api_key_name(&binding.client_name);

    let issued = self
      .store
      .exchange_code_for_grant(
        binding.request_id,
        &binding.code_hash,
        api_key_name,
        mcp_scopes,
        granted_scopes,
        Utc::now(),
      )
      .await?;

    Ok(IssuedToken {
      token: issued.access_token,
      refresh: issued.refresh_token,
      until: issued.access_expires_at,
      token_type: TokenType::Bearer,
    })
  }

  async fn refresh_token(&self, refresh_token: &str, grant: Grant) -> Result<RefreshedToken, McpOAuthError> {
    let token_hash = hash_secret_token(refresh_token);
    let requested_granted = canonical_scope_tokens(&grant.scope);
    let requested_mcp = filter_mcp_operation_scopes(&requested_granted);

    let refreshed = self
      .store
      .rotate_refresh_token(&token_hash, Some(requested_mcp), Some(requested_granted), Utc::now())
      .await?;

    Ok(RefreshedToken {
      token: refreshed.access_token,
      refresh: Some(refreshed.refresh_token),
      until: refreshed.access_expires_at,
      token_type: TokenType::Bearer,
    })
  }

  async fn recover_refresh_grant(&self, refresh_token: &str) -> Result<Option<Grant>, McpOAuthError> {
    let token_hash = hash_secret_token(refresh_token);
    let Some(recovered) = self.store.recover_refresh_token(&token_hash, Utc::now()).await? else {
      return Ok(None);
    };
    let redirect_uri = Url::parse(&recovered.grant.redirect_uri)
      .map_err(|_| McpOAuthError::InvalidRedirectUri("stored redirect_uri is invalid".into()))?;
    let scope = Scope::from_str(&recovered.grant.granted_scopes.join(" "))
      .map_err(|_| McpOAuthError::InvalidScope("stored granted_scopes are invalid".into()))?;
    let mut extensions = Extensions::new();
    extensions.set_raw(
      MCP_RESOURCE_EXTENSION_ID.to_string(),
      Value::private(Some(recovered.grant.resource)),
    );

    Ok(Some(Grant {
      owner_id: recovered.grant.user_id.to_string(),
      client_id: recovered.grant.client_id,
      scope,
      redirect_uri,
      until: recovered.grant.family_expires_at,
      extensions,
    }))
  }
}

/// Builds the mandatory `oxide-auth` extension list for MCP OAuth:
/// - `Pkce::required()` with `S256` ONLY (`plain` remains permanently disabled).
/// - [`McpResourceAddon`] enforcing canonical RFC 8707 `resource` (`<origin>/mcp`).
/// - [`McpGrantBindingAddon`] preserving authorization-request binding for atomic
///   single-transaction code consumption and grant issuance.
pub fn build_mcp_oauth_addons(canonical_resource: impl Into<String>) -> AddonList {
  build_mcp_oauth_addons_with_context(canonical_resource, None)
}

/// Variant of [`build_mcp_oauth_addons`] attaching server-validated
/// [`AuthRequestIssueContext`] during `AuthorizationFlow` consent completion.
pub fn build_mcp_oauth_addons_with_context(
  canonical_resource: impl Into<String>,
  context: Option<&AuthRequestIssueContext>,
) -> AddonList {
  let mut addons = AddonList::new();
  addons.push_code(Pkce::required());
  addons.push_code(McpResourceAddon::new(canonical_resource));
  addons.push_code(McpGrantBindingAddon);
  if let Some(ctx) = context
    && let Ok(addon) = McpAuthContextAddon::new(ctx)
  {
    addons.push_code(addon);
  }
  addons
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn instance_origin_enforces_https_except_loopback() {
    let prod = McpOAuthInstanceOrigin::from_effective_origin("https://docs.example.com/").unwrap();
    assert_eq!(prod.issuer(), "https://docs.example.com");
    assert_eq!(prod.resource(), "https://docs.example.com/mcp");
    assert!(prod.validate_resource("https://docs.example.com/mcp").is_ok());
    assert!(prod.validate_resource("https://docs.example.com/mcp/").is_err());
    assert!(prod.validate_resource("https://other.example.com/mcp").is_err());

    let local = McpOAuthInstanceOrigin::from_effective_origin("http://127.0.0.1:3010").unwrap();
    assert_eq!(local.issuer(), "http://127.0.0.1:3010");
    assert_eq!(local.resource(), "http://127.0.0.1:3010/mcp");

    assert!(McpOAuthInstanceOrigin::from_effective_origin("http://docs.example.com").is_err());
    assert!(McpOAuthInstanceOrigin::from_effective_origin("https://docs.example.com/subpath").is_err());
  }

  #[test]
  fn redirect_validation_allows_exact_https_and_rfc8252_loopback_only() {
    let https_only = vec!["https://antigravity.google/oauth-callback".to_string()];
    assert!(validate_redirect_uri_against_cimd("https://antigravity.google/oauth-callback", &https_only).is_ok());
    assert!(validate_redirect_uri_against_cimd("https://antigravity.google/oauth-callback/", &https_only).is_err());
    assert!(validate_redirect_uri_against_cimd("http://127.0.0.1:4321/callback", &https_only).is_err());

    let loopback = vec!["http://127.0.0.1/callback".to_string()];
    assert!(validate_redirect_uri_against_cimd("http://127.0.0.1:54321/callback", &loopback).is_ok());
    assert!(validate_redirect_uri_against_cimd("http://127.0.0.1:54321/other", &loopback).is_err());
    assert!(validate_redirect_uri_against_cimd("http://localhost:54321/callback", &loopback).is_err());
    assert!(validate_redirect_uri_against_cimd("http://evil.example.com:54321/callback", &loopback).is_err());
  }

  #[test]
  fn scope_negotiation_defaults_readonly_and_rejects_elevated_scopes() {
    let default_scope = negotiate_oauth_scope(None).unwrap();
    let mut default_tokens: Vec<&str> = default_scope.iter().collect();
    default_tokens.sort_unstable();
    assert_eq!(default_tokens, vec!["read:docs", "read:workspaces"]);

    let explicit = negotiate_oauth_scope(Some(
      Scope::from_str("read:workspaces read:docs write:docs offline_access").unwrap(),
    ))
    .unwrap();
    let mut explicit_tokens: Vec<&str> = explicit.iter().collect();
    explicit_tokens.sort_unstable();
    assert_eq!(
      explicit_tokens,
      vec!["offline_access", "read:docs", "read:workspaces", "write:docs"]
    );

    assert!(negotiate_oauth_scope(Some(Scope::from_str("read:users").unwrap())).is_err());
    assert!(negotiate_oauth_scope(Some(Scope::from_str("write:organization").unwrap())).is_err());
    assert!(negotiate_oauth_scope(Some(Scope::from_str("offline_access").unwrap())).is_err());
  }

  #[test]
  fn shared_scope_admission_enforces_manual_and_oauth_consent_contracts() {
    use crate::api_key::{ApiKeyScopeValidationError, validate_manual_api_key_scopes};

    // Manual GraphQL API key scopes preserve all 16 scopes and exact admin error messages.
    let manual_org = validate_manual_api_key_scopes(&["read:docs".into(), "read:organization".into()]).unwrap();
    assert!(manual_org.requires_organization_admin);
    assert!(!manual_org.requires_user_admin);
    assert_eq!(
      manual_org.check_admin_requirement(false).unwrap_err().to_string(),
      "Organization MCP scopes require an active global administrator"
    );
    let manual_user_and_org =
      validate_manual_api_key_scopes(&["read:organization".into(), "write:users".into()]).unwrap();
    assert_eq!(
      manual_user_and_org
        .check_admin_requirement(false)
        .unwrap_err()
        .to_string(),
      "User MCP scopes require an active global administrator"
    );
    assert!(manual_user_and_org.check_admin_requirement(true).is_ok());
    assert_eq!(
      validate_manual_api_key_scopes(&["offline_access".into()]).unwrap_err(),
      ApiKeyScopeValidationError::InvalidScope("offline_access".into())
    );
    assert_eq!(
      validate_manual_api_key_scopes(&["admin".into()]).unwrap_err(),
      ApiKeyScopeValidationError::InvalidScope("admin".into())
    );

    let refresh_client = VerifiedCimdClient {
      client_id: "https://client.example.invalid/oauth/metadata.json".into(),
      client_name: "Antigravity".into(),
      client_origin: "https://client.example.invalid".into(),
      redirect_uris: vec!["http://127.0.0.1/callback".into()],
      grant_types: vec!["authorization_code".into(), "refresh_token".into()],
      token_endpoint_auth_method: "none".into(),
    };
    let no_refresh_client = VerifiedCimdClient {
      grant_types: vec!["authorization_code".into()],
      ..refresh_client.clone()
    };

    // Omitted scope -> readonly default, optional write:docs, refresh when CIMD allows & user consents.
    let omitted_plan = plan_oauth_authorization_scopes(None, &refresh_client).unwrap();
    assert!(omitted_plan.scope_omitted);
    assert!(omitted_plan.can_offer_optional_write);
    assert!(omitted_plan.can_issue_refresh_token);
    assert_eq!(omitted_plan.requested_scopes, vec!["read:workspaces", "read:docs"]);

    let omitted_ro = resolve_oauth_consent_grant(
      true,
      &omitted_plan.requested_scopes,
      refresh_client.supports_refresh_token(),
      OAuthConsentDecision {
        allow_write_docs: false,
        allow_continued_access: true,
      },
    )
    .unwrap();
    assert_eq!(omitted_ro.granted_scopes, vec!["read:workspaces", "read:docs"]);
    assert_eq!(omitted_ro.mcp_operation_scopes, vec!["read:workspaces", "read:docs"]);
    assert!(omitted_ro.issue_refresh_token);

    let omitted_rw = resolve_oauth_consent_grant(
      true,
      &omitted_plan.requested_scopes,
      refresh_client.supports_refresh_token(),
      OAuthConsentDecision {
        allow_write_docs: true,
        allow_continued_access: true,
      },
    )
    .unwrap();
    assert_eq!(
      omitted_rw.granted_scopes,
      vec!["read:workspaces", "read:docs", "write:docs"]
    );
    assert_eq!(
      omitted_rw.mcp_operation_scopes,
      vec!["read:workspaces", "read:docs", "write:docs"]
    );
    assert!(omitted_rw.issue_refresh_token);

    // Explicit readonly scope -> NEVER widens even if allow_write_docs is forged true; no refresh without offline_access.
    let explicit_ro_plan = plan_oauth_authorization_scopes(Some("read:docs read:workspaces"), &refresh_client).unwrap();
    assert!(!explicit_ro_plan.scope_omitted);
    assert!(!explicit_ro_plan.can_offer_optional_write);
    assert!(!explicit_ro_plan.can_issue_refresh_token);
    let explicit_ro = resolve_oauth_consent_grant(
      false,
      &explicit_ro_plan.requested_scopes,
      refresh_client.supports_refresh_token(),
      OAuthConsentDecision {
        allow_write_docs: true,
        allow_continued_access: true,
      },
    )
    .unwrap();
    assert_eq!(explicit_ro.granted_scopes, vec!["read:workspaces", "read:docs"]);
    assert!(!explicit_ro.issue_refresh_token);

    // Explicit scope with offline_access -> refresh only if CIMD allows; offline_access excluded from api_keys.scopes.
    let explicit_offline = plan_oauth_authorization_scopes(Some("read:docs offline_access"), &refresh_client).unwrap();
    assert!(explicit_offline.can_issue_refresh_token);
    let granted_offline = resolve_oauth_consent_grant(
      false,
      &explicit_offline.requested_scopes,
      refresh_client.supports_refresh_token(),
      OAuthConsentDecision::default(),
    )
    .unwrap();
    assert_eq!(granted_offline.granted_scopes, vec!["read:docs", "offline_access"]);
    assert_eq!(granted_offline.mcp_operation_scopes, vec!["read:docs"]);
    assert!(granted_offline.issue_refresh_token);

    let granted_no_refresh_cimd = resolve_oauth_consent_grant(
      false,
      &explicit_offline.requested_scopes,
      no_refresh_client.supports_refresh_token(),
      OAuthConsentDecision::default(),
    )
    .unwrap();
    assert!(!granted_no_refresh_cimd.issue_refresh_token);

    // Unknown or elevated scopes fail closed.
    assert!(plan_oauth_authorization_scopes(Some("read:docs read:users"), &refresh_client).is_err());
    assert!(plan_oauth_authorization_scopes(Some("read:docs write:databases"), &refresh_client).is_err());
    assert!(plan_oauth_authorization_scopes(Some("offline_access"), &refresh_client).is_err());
  }
}
