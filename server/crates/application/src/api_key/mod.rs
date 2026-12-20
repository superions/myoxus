// SPDX-License-Identifier: AGPL-3.0-or-later
//! MCP API key management: storage port trait, service, and in-memory stub.
//!
//! API keys authenticate MCP clients (Claude Desktop, Cursor, etc.) via
//! `Authorization: Bearer myoxus_<key>` headers. The key is SHA-256 hashed
//! before storage; the plaintext key is returned only once at creation.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use myoxus_domain::entities::ApiKey;
use myoxus_domain::ids::{ApiKeyId, UserId};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio;
use tracing::{debug, instrument};
use uuid::Uuid;

use crate::auth::{AuthError, AuthResult};

/// Prefix for manually created personal MCP API keys.
pub const MANUAL_API_KEY_PREFIX: &str = "myoxus_";

/// Full scope allowlist admitted for manually created MCP API keys via GraphQL.
///
/// Legacy `admin` wildcard and pre-P-DB-01 Database names are intentionally
/// excluded. `read:users`/`write:users` and `read:organization`/`write:organization`
/// additionally require an active global administrator at creation and call time.
pub const MANUAL_MCP_API_KEY_SCOPES: &[&str] = &[
  "read:workspaces",
  "write:workspaces",
  "read:docs",
  "write:docs",
  "read:databases",
  "write:databases",
  "read:document_graph",
  "read:templates",
  "read:automations",
  "write:automations",
  "read:organization",
  "write:organization",
  "read:users",
  "write:users",
  "read:calendar",
  "write:calendar",
];

/// Full canonical MCP operation scopes admitted for instance-local MCP OAuth grants.
///
/// Mirrors [`MANUAL_MCP_API_KEY_SCOPES`]: legacy `admin` wildcard and unknown
/// scopes fail closed. `read:users`, `write:users`, `read:organization`, and
/// `write:organization` additionally require an active global administrator
/// (`is_admin && !disabled`) at authorization/consent time and on every MCP
/// tool call. Protocol-only `offline_access` is never included here and never
/// stored on `api_keys.scopes`.
pub const OAUTH_ADMITTED_OPERATION_SCOPES: &[&str] = MANUAL_MCP_API_KEY_SCOPES;

/// Canonical global-administrator-only MCP scopes (`users` and `organization`).
pub const GLOBAL_ADMIN_ONLY_MCP_SCOPES: &[&str] =
  &["read:organization", "write:organization", "read:users", "write:users"];

/// Returns `true` when `scope` requires an active global administrator.
pub fn is_global_admin_mcp_scope(scope: &str) -> bool {
  GLOBAL_ADMIN_ONLY_MCP_SCOPES.contains(&scope)
}

/// Returns `true` when any scope token requires an active global administrator
/// (`read:users`, `write:users`, `read:organization`, `write:organization`).
pub fn scopes_require_global_admin(scopes: &[String]) -> bool {
  scopes.iter().any(|scope| is_global_admin_mcp_scope(scope))
}

/// Enforces the active-global-administrator requirement for user and
/// organization MCP scopes, preserving canonical error variants.
pub fn check_scopes_admin_requirement(
  scopes: &[String],
  is_active_global_admin: bool,
) -> Result<(), ApiKeyScopeValidationError> {
  if is_active_global_admin {
    return Ok(());
  }
  if scopes
    .iter()
    .any(|scope| matches!(scope.as_str(), "read:users" | "write:users"))
  {
    return Err(ApiKeyScopeValidationError::AdminUserScopeRequired);
  }
  if scopes
    .iter()
    .any(|scope| matches!(scope.as_str(), "read:organization" | "write:organization"))
  {
    return Err(ApiKeyScopeValidationError::AdminOrganizationScopeRequired);
  }
  Ok(())
}

/// OAuth protocol-only scope authorizing refresh-token issuance when the client's
/// CIMD also declares `refresh_token`. Never stored on `api_keys.scopes`.
pub const OAUTH_PROTOCOL_SCOPE_OFFLINE_ACCESS: &str = "offline_access";

/// Validation error returned by the shared credential scope admission owner.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ApiKeyScopeValidationError {
  #[error("Invalid scope: {0}")]
  InvalidScope(String),
  #[error("User MCP scopes require an active global administrator")]
  AdminUserScopeRequired,
  #[error("Organization MCP scopes require an active global administrator")]
  AdminOrganizationScopeRequired,
  #[error("OAuth grants require at least one admitted MCP operation scope")]
  EmptyOAuthOperationScope,
}

/// Validated manual GraphQL API-key scope request with its admin-check flags.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedManualScopes {
  pub scopes: Vec<String>,
  pub requires_user_admin: bool,
  pub requires_organization_admin: bool,
}

impl ValidatedManualScopes {
  pub fn requires_global_admin(&self) -> bool {
    self.requires_user_admin || self.requires_organization_admin
  }

  /// Enforces the active-global-administrator requirement for user and
  /// organization MCP scopes, preserving existing GraphQL error messages.
  pub fn check_admin_requirement(&self, is_active_global_admin: bool) -> Result<(), ApiKeyScopeValidationError> {
    if !self.requires_global_admin() || is_active_global_admin {
      return Ok(());
    }
    if self.requires_user_admin {
      Err(ApiKeyScopeValidationError::AdminUserScopeRequired)
    } else {
      Err(ApiKeyScopeValidationError::AdminOrganizationScopeRequired)
    }
  }
}

/// Validates a manual GraphQL MCP API-key scope list against [`MANUAL_MCP_API_KEY_SCOPES`].
pub fn validate_manual_api_key_scopes(scopes: &[String]) -> Result<ValidatedManualScopes, ApiKeyScopeValidationError> {
  for scope in scopes {
    if !MANUAL_MCP_API_KEY_SCOPES.contains(&scope.as_str()) {
      return Err(ApiKeyScopeValidationError::InvalidScope(scope.clone()));
    }
  }
  let requires_organization_admin = scopes
    .iter()
    .any(|scope| matches!(scope.as_str(), "read:organization" | "write:organization"));
  let requires_user_admin = scopes
    .iter()
    .any(|scope| matches!(scope.as_str(), "read:users" | "write:users"));
  Ok(ValidatedManualScopes {
    scopes: scopes.to_vec(),
    requires_user_admin,
    requires_organization_admin,
  })
}

/// Validates an explicit OAuth `scope` list against the full canonical MCP OAuth
/// allowlist ([`OAUTH_ADMITTED_OPERATION_SCOPES`] plus protocol-only
/// `offline_access`).
///
/// Fails closed on unknown/legacy scopes (including `admin`) or empty operation
/// scopes (such as requesting `offline_access` alone), and returns deduplicated
/// tokens in canonical order. Active-global-administrator gating for `users`
/// and `organization` scopes is enforced via [`check_scopes_admin_requirement`].
pub fn validate_oauth_requested_scopes(scopes: &[String]) -> Result<Vec<String>, ApiKeyScopeValidationError> {
  for scope in scopes {
    let admitted = OAUTH_ADMITTED_OPERATION_SCOPES.contains(&scope.as_str())
      || scope.as_str() == OAUTH_PROTOCOL_SCOPE_OFFLINE_ACCESS;
    if !admitted {
      return Err(ApiKeyScopeValidationError::InvalidScope(scope.clone()));
    }
  }

  let mut normalized = Vec::with_capacity(scopes.len());
  for &canonical in OAUTH_ADMITTED_OPERATION_SCOPES {
    if scopes.iter().any(|token| token == canonical) {
      normalized.push(canonical.to_string());
    }
  }
  if scopes.iter().any(|token| token == OAUTH_PROTOCOL_SCOPE_OFFLINE_ACCESS) {
    normalized.push(OAUTH_PROTOCOL_SCOPE_OFFLINE_ACCESS.to_string());
  }

  let has_operation_scope = normalized
    .iter()
    .any(|token| OAUTH_ADMITTED_OPERATION_SCOPES.contains(&token.as_str()));
  if !has_operation_scope {
    return Err(ApiKeyScopeValidationError::EmptyOAuthOperationScope);
  }

  Ok(normalized)
}

/// Freshly generated opaque credential material (plaintext returned once,
/// SHA-256 hex stored at rest).
#[derive(Clone)]
pub struct GeneratedKeyMaterial {
  pub plaintext: String,
  pub key_hash: String,
}

impl std::fmt::Debug for GeneratedKeyMaterial {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("GeneratedKeyMaterial").finish_non_exhaustive()
  }
}

/// Generate a high-entropy opaque bearer or protocol secret with the given
/// prefix and its SHA-256 hex digest.
pub fn generate_key_material(prefix: &str) -> GeneratedKeyMaterial {
  use rand::Rng;

  let random_bytes: [u8; 32] = rand::thread_rng().r#gen();
  let base62 = encode_base62(&random_bytes);
  let plaintext = format!("{prefix}{base62}");
  let key_hash = hash_secret_token(&plaintext);
  GeneratedKeyMaterial { plaintext, key_hash }
}

/// Compute the canonical SHA-256 hex digest for an opaque API key or OAuth token.
pub fn hash_secret_token(raw: &str) -> String {
  use sha2::{Digest, Sha256};

  hex::encode(Sha256::digest(raw.as_bytes()))
}

/// Input DTO for creating a new API key.
#[derive(Debug, Clone)]
pub struct NewApiKey {
  pub user_id: UserId,
  pub name: String,
  pub key_hash: String,
  pub scopes: Vec<String>,
  pub expires_at: Option<DateTime<Utc>>,
}

/// Storage port for MCP API keys.
///
/// Infrastructure crate implements this for PostgreSQL; tests use the
/// in-memory stub provided in this module.
#[async_trait]
pub trait ApiKeyStore: Send + Sync {
  /// Persist a new API key record.
  async fn create(&self, key: NewApiKey) -> AuthResult<ApiKey>;

  /// Look up a key by its SHA-256 hash.  Returns `None` if the hash is not
  /// found or the key has expired.
  async fn find_by_hash(&self, hash: &str) -> AuthResult<Option<ApiKey>>;

  /// Revalidate an already authenticated identity without retaining its token.
  /// Production implementations also require the owner's account to be active.
  async fn find_active_by_owner(&self, _id: ApiKeyId, _owner: UserId) -> AuthResult<Option<ApiKey>> {
    Err(AuthError::Storage(
      "API key identity revalidation is unavailable".into(),
    ))
  }

  /// Update `last_used_at` to now (best-effort; errors are logged and ignored).
  async fn touch_last_used(&self, id: ApiKeyId) -> AuthResult<()>;

  /// Permanently delete a key.
  async fn delete(&self, id: ApiKeyId) -> AuthResult<()>;

  /// List all API keys for a user (without hashes for security).
  async fn list_by_user(&self, user_id: UserId) -> AuthResult<Vec<ApiKey>>;
}

// ─── Service ──────────────────────────────────────────────────────────────────

/// Application service wrapping [`ApiKeyStore`].
///
/// Handles key generation (random bytes + base62 encoding), hashing, and
/// delegation to the store.
#[derive(Clone)]
pub struct ApiKeyService {
  pub store: Arc<dyn ApiKeyStore>,
}

impl std::fmt::Debug for ApiKeyService {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("ApiKeyService").finish_non_exhaustive()
  }
}

impl ApiKeyService {
  pub fn new(store: Arc<dyn ApiKeyStore>) -> Self {
    Self { store }
  }

  /// Generate a new API key, store it (hashed), and return the plaintext key.
  ///
  /// The returned plaintext (`myoxus_<base62>`) is shown once and never stored.
  #[instrument(skip(self))]
  pub async fn generate(
    &self,
    user_id: UserId,
    name: String,
    scopes: Vec<String>,
    expires_at: Option<DateTime<Utc>>,
  ) -> AuthResult<(ApiKey, String)> {
    let material = generate_key_material(MANUAL_API_KEY_PREFIX);

    let record = self
      .store
      .create(NewApiKey {
        user_id,
        name,
        key_hash: material.key_hash,
        scopes,
        expires_at,
      })
      .await?;

    debug!(key_id = %record.id, user_id = %user_id, "generated new API key");
    Ok((record, material.plaintext))
  }

  /// Authenticate a manual `myoxus_...` key, returning the resolved [`ApiKey`]
  /// if valid. Updates `last_used_at` asynchronously.
  ///
  /// Rejects OAuth-backed `myoxus_oauth_...` bearer tokens so non-MCP callers
  /// and manual-key paths can never bypass canonical `<origin>/mcp` resource
  /// and live `mcp.oauth.enabled` enforcement.
  #[instrument(skip_all)]
  pub async fn authenticate(&self, raw_key: &str) -> AuthResult<ApiKey> {
    if raw_key.starts_with(crate::mcp_oauth::MCP_OAUTH_ACCESS_TOKEN_PREFIX) {
      return Err(AuthError::InvalidToken);
    }

    let hash = hash_secret_token(raw_key);
    let key = self.store.find_by_hash(&hash).await?.ok_or(AuthError::InvalidToken)?;

    // Check expiry
    if let Some(expires_at) = key.expires_at
      && expires_at < Utc::now()
    {
      return Err(AuthError::ExpiredToken);
    }

    self.touch_last_used_async(key.id);
    Ok(key)
  }

  /// Fire-and-forget update of `api_keys.last_used_at` for an authenticated key.
  pub fn touch_last_used_async(&self, id: ApiKeyId) {
    let store = self.store.clone();
    tokio::spawn(async move {
      if let Err(e) = store.touch_last_used(id).await {
        tracing::warn!(key_id = %id, error = %e, "failed to update api key last_used_at");
      }
    });
  }

  #[instrument(skip(self))]
  pub async fn list_by_user(&self, user_id: UserId) -> AuthResult<Vec<ApiKey>> {
    self.store.list_by_user(user_id).await
  }

  /// Fresh authority for a long-lived transport; labels and workspace settings
  /// never constrain the personal key. Each target still needs current ACLs.
  #[instrument(skip_all)]
  pub async fn revalidate(&self, id: ApiKeyId, owner: UserId) -> AuthResult<ApiKey> {
    let key = self
      .store
      .find_active_by_owner(id, owner)
      .await?
      .ok_or(AuthError::InvalidToken)?;
    if key.expires_at.is_some_and(|expiry| expiry <= Utc::now()) {
      return Err(AuthError::ExpiredToken);
    }
    Ok(key)
  }

  #[instrument(skip(self))]
  pub async fn delete(&self, id: ApiKeyId) -> AuthResult<()> {
    self.store.delete(id).await
  }
}

/// Encode 32 bytes as base62 (characters: 0-9, A-Z, a-z).
///
/// Treats the input as a single 256-bit big-endian unsigned integer and
/// converts it to base-62 via repeated division, preserving full entropy.
/// Output is always 43 characters (zero-padded), since ceil(256 * log2 / log62) = 43.
pub(crate) fn encode_base62(bytes: &[u8]) -> String {
  const CHARS: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
  const OUTPUT_LEN: usize = 43; // ceil(256 * ln2 / ln62)

  // Work on a mutable copy of the big-endian byte array.
  let mut num = [0u8; 32];
  num.copy_from_slice(&bytes[..32]);

  let mut digits = Vec::with_capacity(OUTPUT_LEN);

  // Repeated schoolbook division of the 256-bit number by 62.
  for _ in 0..OUTPUT_LEN {
    let mut remainder: u16 = 0;
    for byte in num.iter_mut() {
      let dividend = (remainder << 8) | (*byte as u16);
      *byte = (dividend / 62) as u8;
      remainder = dividend % 62;
    }
    digits.push(CHARS[remainder as usize]);
  }

  // Digits were collected LSB-first; reverse for big-endian output.
  digits.reverse();
  String::from_utf8(digits).unwrap_or_default()
}

// ─── In-memory stub (tests) ───────────────────────────────────────────────────

#[derive(Debug, Default)]
pub struct InMemoryApiKeyStore {
  keys: Mutex<HashMap<ApiKeyId, ApiKey>>,
}

#[async_trait]
impl ApiKeyStore for InMemoryApiKeyStore {
  async fn find_active_by_owner(&self, id: ApiKeyId, owner: UserId) -> AuthResult<Option<ApiKey>> {
    Ok(
      self
        .keys
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .get(&id)
        .filter(|key| key.user_id == owner && key.expires_at.is_none_or(|expiry| expiry > Utc::now()))
        .cloned(),
    )
  }
  async fn create(&self, input: NewApiKey) -> AuthResult<ApiKey> {
    let key = ApiKey {
      id: Uuid::new_v4(),
      user_id: input.user_id,
      name: input.name,
      key_hash: input.key_hash,
      scopes: input.scopes,
      created_at: Utc::now(),
      last_used_at: None,
      expires_at: input.expires_at,
    };
    self
      .keys
      .lock()
      .expect("test: InMemoryApiKeyStore mutex poisoned")
      .insert(key.id, key.clone());
    Ok(key)
  }

  async fn find_by_hash(&self, hash: &str) -> AuthResult<Option<ApiKey>> {
    let now = Utc::now();
    Ok(
      self
        .keys
        .lock()
        .expect("test: InMemoryApiKeyStore mutex poisoned")
        .values()
        .find(|k| k.key_hash == hash && k.expires_at.map(|e| e > now).unwrap_or(true))
        .cloned(),
    )
  }

  async fn touch_last_used(&self, id: ApiKeyId) -> AuthResult<()> {
    if let Some(key) = self
      .keys
      .lock()
      .expect("test: InMemoryApiKeyStore mutex poisoned")
      .get_mut(&id)
    {
      key.last_used_at = Some(Utc::now());
    }
    Ok(())
  }

  async fn delete(&self, id: ApiKeyId) -> AuthResult<()> {
    self
      .keys
      .lock()
      .expect("test: InMemoryApiKeyStore mutex poisoned")
      .remove(&id);
    Ok(())
  }

  async fn list_by_user(&self, user_id: UserId) -> AuthResult<Vec<ApiKey>> {
    Ok(
      self
        .keys
        .lock()
        .expect("test: InMemoryApiKeyStore mutex poisoned")
        .values()
        .filter(|k| k.user_id == user_id)
        .cloned()
        .collect(),
    )
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn oauth_scope_validation_admits_all_16_canonical_scopes_and_gates_admin_scopes() {
    assert_eq!(OAUTH_ADMITTED_OPERATION_SCOPES.len(), 16);
    assert_eq!(OAUTH_ADMITTED_OPERATION_SCOPES, MANUAL_MCP_API_KEY_SCOPES);

    // Full canonical set plus duplicate and offline_access normalizes deterministically.
    let mut input: Vec<String> = MANUAL_MCP_API_KEY_SCOPES
      .iter()
      .rev()
      .map(|s| (*s).to_string())
      .collect();
    input.push(OAUTH_PROTOCOL_SCOPE_OFFLINE_ACCESS.to_string());
    input.push("read:docs".to_string());
    let normalized = validate_oauth_requested_scopes(&input).unwrap();
    let mut expected: Vec<String> = MANUAL_MCP_API_KEY_SCOPES.iter().map(|s| (*s).to_string()).collect();
    expected.push(OAUTH_PROTOCOL_SCOPE_OFFLINE_ACCESS.to_string());
    assert_eq!(normalized, expected);

    // offline_access alone and empty fail closed with EmptyOAuthOperationScope.
    assert_eq!(
      validate_oauth_requested_scopes(&[OAUTH_PROTOCOL_SCOPE_OFFLINE_ACCESS.into()]).unwrap_err(),
      ApiKeyScopeValidationError::EmptyOAuthOperationScope
    );
    assert_eq!(
      validate_oauth_requested_scopes(&[]).unwrap_err(),
      ApiKeyScopeValidationError::EmptyOAuthOperationScope
    );

    // Legacy `admin` wildcard and unknown scopes fail closed with InvalidScope.
    assert_eq!(
      validate_oauth_requested_scopes(&["read:docs".into(), "admin".into()]).unwrap_err(),
      ApiKeyScopeValidationError::InvalidScope("admin".into())
    );
    assert_eq!(
      validate_oauth_requested_scopes(&["read:docs".into(), "write:unknown".into()]).unwrap_err(),
      ApiKeyScopeValidationError::InvalidScope("write:unknown".into())
    );

    // Global-admin scope helpers gate users & organization strictly.
    assert!(!scopes_require_global_admin(&[
      "read:workspaces".into(),
      "write:workspaces".into(),
      "read:databases".into(),
      "write:calendar".into(),
      "write:automations".into(),
      "read:document_graph".into(),
      "read:templates".into(),
    ]));
    for admin_scope in ["read:users", "write:users", "read:organization", "write:organization"] {
      assert!(is_global_admin_mcp_scope(admin_scope));
      assert!(scopes_require_global_admin(&[admin_scope.into()]));
      assert!(check_scopes_admin_requirement(&[admin_scope.into()], false).is_err());
      assert!(check_scopes_admin_requirement(&[admin_scope.into()], true).is_ok());
    }
    assert_eq!(
      check_scopes_admin_requirement(&["read:organization".into()], false).unwrap_err(),
      ApiKeyScopeValidationError::AdminOrganizationScopeRequired
    );
    assert_eq!(
      check_scopes_admin_requirement(&["read:organization".into(), "read:users".into()], false).unwrap_err(),
      ApiKeyScopeValidationError::AdminUserScopeRequired
    );
  }
}
