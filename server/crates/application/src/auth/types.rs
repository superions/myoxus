// SPDX-License-Identifier: AGPL-3.0-or-later
//! Authentication DTOs, error types, password hashing, and input validators.

use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tracing::{error, trace};
use uuid::Uuid;

/// Projection of a user account used throughout the auth domain.
///
/// This is a lighter-weight counterpart to [`myoxus_domain::entities::User`]
/// that includes all auth-relevant fields without coupling to domain entities.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthUser {
  /// User's primary key.
  pub id: Uuid,
  /// Normalised (lowercase) email address.
  pub email: String,
  /// Display name, if set.
  pub name: Option<String>,
  /// URL of the user's avatar image.
  pub avatar_url: Option<String>,
  /// Argon2 password hash, absent for OAuth-only accounts.
  pub password_hash: Option<String>,
  /// Whether the user has server administrator privileges.
  pub is_admin: bool,
  /// If `true` the account is suspended and sign-in is rejected.
  pub disabled: bool,
  /// When the user's primary email was verified.  `None` = unverified.
  pub email_verified_at: Option<DateTime<Utc>>,
  /// `false` for "shadow" accounts created to represent pending invitees.
  pub registered: bool,
}

/// Read-only attribution profile, including retained historical identities.
/// Deleted identities expose their original UUID/name, an empty email and no
/// avatar. This port must never be used to authenticate or grant permissions.
#[derive(Debug, Clone)]
pub struct HistoricalUserProfile {
  pub id: Uuid,
  pub name: Option<String>,
  pub email: String,
  pub avatar_url: Option<String>,
}

impl From<&AuthUser> for HistoricalUserProfile {
  fn from(user: &AuthUser) -> Self {
    let deleted = user.email == format!("deleted:{}", user.id);
    Self {
      id: user.id,
      name: user.name.clone(),
      email: if deleted { String::new() } else { user.email.clone() },
      avatar_url: if deleted { None } else { user.avatar_url.clone() },
    }
  }
}

/// Non-secret user projection returned by administrative mutation commits.
///
/// Unlike [`AuthUser`], this type deliberately has no password hash or other
/// credential material. Credential mutations return this representation rather than exposing
/// stored hashes at their commit boundary.
#[derive(Debug, Clone, Serialize)]
pub struct AuthUserProjection {
  pub id: Uuid,
  pub email: String,
  pub name: Option<String>,
  pub avatar_url: Option<String>,
  pub is_admin: bool,
  pub disabled: bool,
  pub email_verified_at: Option<DateTime<Utc>>,
  pub has_password: bool,
}

impl From<&AuthUser> for AuthUserProjection {
  fn from(user: &AuthUser) -> Self {
    Self {
      id: user.id,
      email: user.email.clone(),
      name: user.name.clone(),
      avatar_url: user.avatar_url.clone(),
      is_admin: user.is_admin,
      disabled: user.disabled,
      email_verified_at: user.email_verified_at,
      has_password: user.password_hash.is_some(),
    }
  }
}

/// Represents a browser/device session bound to a user account.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthSession {
  /// Session's primary key.
  pub id: Uuid,
  /// The user this session belongs to.
  pub user_id: Uuid,
  /// CSRF prevention token that must accompany state-mutating requests.
  pub csrf_token: String,
  /// User-agent string from the device that created the session.
  pub user_agent: Option<String>,
  /// IP address from which the session was created.
  pub ip_address: Option<String>,
  /// Absolute expiry time; requests after this timestamp are rejected.
  pub expires_at: DateTime<Utc>,
  /// Time after which a sliding refresh should be issued.
  pub refresh_after: DateTime<Utc>,
  /// Set when the session is explicitly revoked (sign-out or admin action).
  pub revoked_at: Option<DateTime<Utc>>,
  /// When the session record was created.
  pub created_at: DateTime<Utc>,
}

/// Durable membership of one session in a multi-user browser session group.
#[derive(Debug, Clone, Copy)]
pub struct SessionGroupLink {
  pub session_id: Uuid,
  pub root_session_id: Uuid,
  pub user_id: Uuid,
  pub created_at: DateTime<Utc>,
}

/// Input DTO for creating a new session (passed to [`AuthStore::create_session`]).
#[derive(Debug, Clone)]
pub struct NewSession {
  /// Client-provided or generated session ID.
  pub id: Uuid,
  /// User the session is created for.
  pub user_id: Uuid,
  /// CSRF token to embed in cookies / headers.
  pub csrf_token: String,
  /// User-agent header from the request.
  pub user_agent: Option<String>,
  /// Client IP address.
  pub ip_address: Option<String>,
  /// Absolute expiry timestamp.
  pub expires_at: DateTime<Utc>,
  /// Timestamp after which a sliding refresh should be issued.
  pub refresh_after: DateTime<Utc>,
  /// Creation timestamp.
  pub created_at: DateTime<Utc>,
}

/// HTTP-request metadata captured when a session is created.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SessionContext {
  /// Value of the `User-Agent` request header.
  pub user_agent: Option<String>,
  /// Client IP address extracted from the request (after proxy headers).
  pub ip_address: Option<String>,
}

/// A combined user + session pair cached in Redis and returned on every
/// authenticated request.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionSnapshot {
  /// The authenticated user.
  pub user: AuthUser,
  /// The active session.
  pub session: AuthSession,
}

/// Result of the sign-in preflight check (before the user enters credentials).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreflightResult {
  /// Whether a registered account exists for the email address.
  pub registered: bool,
  /// Whether the account has a password set (i.e. supports password login).
  pub has_password: bool,
}

/// Outcome of a sign-in attempt.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum SignInResult {
  /// Password authentication succeeded; the session has been created.
  PasswordSignIn { user: AuthUser, session: Box<AuthSession> },
  /// No password was supplied; a magic-link email has been dispatched.
  MagicLinkRequested { email: String },
}

/// A single-use verification token used for email verification, password
/// resets, OAuth state, and open-app sign-in.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VerificationToken {
  /// Primary key.
  pub id: Uuid,
  /// User the token is bound to, if applicable.
  pub user_id: Option<Uuid>,
  /// Purpose discriminator (e.g. `"VerifyEmail"`, `"ChangePassword"`,
  /// `"OpenAppSignIn"`).
  pub kind: String,
  /// Opaque hash of the raw token string stored securely.
  pub token_hash: String,
  /// Email address associated with the token (for passwordless flows).
  pub email: Option<String>,
  /// Token expiry timestamp.
  pub expires_at: DateTime<Utc>,
  /// Set once the token has been consumed.
  pub used_at: Option<DateTime<Utc>>,
  /// When the token was created.
  pub created_at: DateTime<Utc>,
  /// Arbitrary JSON payload (e.g. OAuth `state` parameters).
  pub extra: Option<serde_json::Value>,
}

/// Trusted session-revocation selector. User strings retain the CLI's exact
/// email-or-UUID lookup; sessions created after selection are outside the cut.
#[derive(Debug, Clone)]
pub enum SessionRevocationTarget {
  Session(Uuid),
  User(String),
  /// Revoke all sessions for `user_id` except the caller's active `keep_session_id`.
  UserOtherSessions {
    user_id: Uuid,
    keep_session_id: Uuid,
  },
  All,
}

/// Target identifiers and newly revoked row count from one transaction.
/// Already revoked rows participate in cache eviction without another write.
#[derive(Debug, Clone, Default)]
pub struct SessionRevocationCommit {
  pub sessions: Vec<(Uuid, Uuid)>,
  pub revoked_count: usize,
  pub epochs: Vec<UserSessionEpoch>,
}

/// Operation-owned cache fence; never reused by a later credential mutation.
#[derive(Debug, Clone)]
pub struct UserSessionEpoch {
  pub user_id: Uuid,
  pub epoch: Option<String>,
}

/// Authentication barrier held around the store's atomic revocation. Stores
/// roll back durable writes before restoring the barrier on failure.
#[async_trait]
pub trait SessionRevocationBarrier: Send + Sync {
  async fn block(&self, users: &[Uuid]) -> AuthResult<Vec<UserSessionEpoch>>;
  async fn rollback(&self, epochs: &[UserSessionEpoch]);
}

/// Awaited post-commit publication; failures cannot undo a database commit.
#[async_trait]
pub trait SessionRevocationEffects: Send + Sync {
  async fn session_revoked(&self, session_id: Uuid);
  async fn user_sessions_revoked(&self, user_id: Uuid);
}

/// Email/account/token changes and captured session fences from one commit.
#[derive(Debug, Clone)]
pub struct EmailChangeCommit {
  pub user: AuthUser,
  pub revoked_session_ids: Vec<Uuid>,
  pub epochs: Vec<UserSessionEpoch>,
}

/// Result of the atomic password-reset persistence transaction.
///
/// The session identifiers let the application invalidate only snapshots
/// which can contain pre-reset authentication state. They are collected in
/// the same transaction that revokes those sessions, so cache invalidation
/// cannot silently miss a database session known to the commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasswordResetCommit {
  pub user_id: Uuid,
  pub revoked_session_ids: Vec<Uuid>,
}

/// Result of an administrative password update and its atomic session revoke.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasswordUpdateCommit {
  pub user_id: Uuid,
  pub revoked_session_ids: Vec<Uuid>,
}

/// Known role commit and the existing snapshots that must be refreshed.
/// Credentials and their expiry remain unchanged; no secrets cross this port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserAdminRoleCommit {
  pub user_id: Uuid,
  pub previous_is_admin: bool,
  pub is_admin: bool,
  pub session_ids: Vec<Uuid>,
}

/// Options controlling transactional permanent account deletion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserDeletionOptions {
  /// Optional replacement display name applied atomically inside the terminal
  /// `UPDATE users SET status='deleted', name=...` statement so the
  /// `users_preserve_deleted_identity` trigger is satisfied and the retained
  /// name is immediately anonymized.
  pub anonymize_name: Option<String>,
  /// Whether shared workspaces owned by the user may be automatically
  /// reassigned to the ownerless `system` principal. Administrative account
  /// deletion keeps `true`; GDPR erasure defaults to `false` so operators must
  /// transfer shared workspaces first or pass `--transfer-shared-to-system`.
  pub allow_shared_workspace_transfer_to_system: bool,
}

impl Default for UserDeletionOptions {
  fn default() -> Self {
    Self {
      anonymize_name: None,
      allow_shared_workspace_transfer_to_system: true,
    }
  }
}

/// Known permanent account deletion with retained UUID/name attribution.
/// The snapshot contains no old email/avatar, hashes or tokens. Credential IDs
/// captured before explicit cleanup drive cache eviction and live revocation.
/// `avatar_key` is returned strictly for post-commit object-storage cleanup and
/// must NEVER be logged or written into audit payloads.
#[derive(Clone)]
pub struct UserDeletionCommit {
  pub user: AuthUserProjection,
  pub revoked_session_ids: Vec<Uuid>,
  pub deleted_api_key_ids: Vec<Uuid>,
  pub avatar_key: Option<String>,
  pub transferred_shared_workspace_ids: Vec<Uuid>,
}

impl std::fmt::Debug for UserDeletionCommit {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("UserDeletionCommit")
      .field("user", &self.user)
      .field("revoked_session_ids", &self.revoked_session_ids)
      .field("deleted_api_key_ids", &self.deleted_api_key_ids)
      .field("has_avatar_key", &self.avatar_key.is_some())
      .field(
        "transferred_shared_workspace_ids",
        &self.transferred_shared_workspace_ids,
      )
      .finish()
  }
}

/// Result of the atomic administrative user suspension transaction.
///
/// The persistence layer returns only identifiers needed for cache and
/// credential invalidation. It never returns API-key hashes or other secret
/// material to the application layer.
#[derive(Debug, Clone)]
pub struct UserSuspensionCommit {
  pub user: AuthUserProjection,
  pub revoked_session_ids: Vec<Uuid>,
  pub deleted_api_key_ids: Vec<Uuid>,
}

/// A long-lived API access token (personal access token / machine token).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccessToken {
  /// Primary key.
  pub id: Uuid,
  /// User the token belongs to.
  pub user_id: Uuid,
  /// Human-readable label chosen by the user.
  pub name: String,
  /// SHA-256 hash of the raw `ut_<uuid>` token string.
  pub token_hash: String,
  /// Optional expiry.  `None` = never expires.
  pub expires_at: Option<DateTime<Utc>>,
  /// When the token was created.
  pub created_at: DateTime<Utc>,
  /// Updated on each successful authentication with this token.
  pub last_used_at: Option<DateTime<Utc>>,
}

/// Input for creating a new access token record.
pub struct NewAccessToken {
  /// User the token belongs to.
  pub user_id: Uuid,
  /// Human-readable label.
  pub name: String,
  /// Pre-computed SHA-256 hash of the raw token.
  pub token_hash: String,
  /// Optional expiry date.
  pub expires_at: Option<DateTime<Utc>>,
}

/// An OAuth provider account linked to a Myoxus user.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectedAccount {
  /// Primary key.
  pub id: Uuid,
  /// Myoxus user this account is linked to.
  pub user_id: Uuid,
  /// OAuth provider identifier (e.g. `"google"`, `"github"`).
  pub provider: String,
  /// The user's subject / account ID within the provider.
  pub provider_account_id: String,
  /// Current provider access token (encrypted at rest).
  pub access_token: Option<String>,
  /// Provider refresh token used to obtain new access tokens.
  pub refresh_token: Option<String>,
  /// When the access token expires.
  pub expires_at: Option<DateTime<Utc>>,
  /// When the link was established.
  pub created_at: DateTime<Utc>,
}

/// Input for creating a new connected-account record.
pub struct NewConnectedAccount {
  /// Myoxus user this account belongs to.
  pub user_id: Uuid,
  /// Provider identifier.
  pub provider: String,
  /// User's ID within the provider.
  pub provider_account_id: String,
  /// Initial access token.
  pub access_token: Option<String>,
  /// Initial refresh token.
  pub refresh_token: Option<String>,
  /// Access token expiry.
  pub expires_at: Option<DateTime<Utc>>,
}

/// A 6-digit magic-link one-time password entry bound to an email address.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MagicLinkOtp {
  /// Destination email address.
  pub email: String,
  /// The 6-digit OTP sent to the user.
  pub otp: String,
  /// The verification token created alongside this OTP (for cross-reference).
  pub verification_token_id: Uuid,
  /// Optional client-generated nonce that must match at consumption time to
  /// prevent OTP theft by a third party.
  pub client_nonce: Option<String>,
  /// When this OTP expires.
  pub expires_at: DateTime<Utc>,
}

/// Partial-update DTO for mutating an [`AuthUser`]'s profile fields.
///
/// Each field is double-`Option` where the outer `Option` signals "this field
/// should be updated" and the inner `Option` carries the new value (`None`
/// clears the field).  Fields left as outer-`None` are not modified.
#[derive(Debug, Clone, Default)]
pub struct UpdateAuthUser {
  /// New display name; `Some(None)` clears it.
  pub name: Option<Option<String>>,
  /// New avatar URL; `Some(None)` removes the avatar.
  pub avatar_url: Option<Option<String>>,
  /// New primary email address.
  pub email: Option<String>,
}

/// Errors produced by the authentication service and store.
///
/// HTTP handlers in `crates/api` map these variants to appropriate HTTP status
/// codes (e.g. `WrongSignInCredentials` → 401, `ActionForbidden` → 403).
#[derive(Debug, Error)]
pub enum AuthError {
  /// The supplied email address is syntactically invalid.
  #[error("invalid email")]
  InvalidEmail,
  /// Password authentication failed (user not found or wrong password).
  #[error("wrong sign-in credentials")]
  WrongSignInCredentials,
  /// The current user is not permitted to perform this action.
  #[error("action forbidden")]
  ActionForbidden,
  /// The provided token is malformed or does not exist.
  #[error("invalid token")]
  InvalidToken,
  /// The provided token exists but has passed its expiry time.
  #[error("expired token")]
  ExpiredToken,
  /// The requested token record was not found (distinct from `InvalidToken`
  /// in contexts where the absence is semantically meaningful).
  #[error("token not found")]
  TokenNotFound,
  /// The OAuth state cookie / token has expired.
  #[error("oauth state expired")]
  OauthStateExpired,
  /// New account creation is disabled on this instance.
  #[error("sign up forbidden")]
  SignUpForbidden,
  /// The request requires an authenticated session.
  #[error("authentication required")]
  AuthenticationRequired,
  /// The requested resource was not found.
  #[error("not found: {0}")]
  NotFound(String),
  /// The caller supplied invalid input data.
  #[error("invalid input: {0}")]
  InvalidInput(String),
  /// A workspace name is already reserved by the same ownership principal.
  #[error("XWS_WORKSPACE_NAME_CONFLICT")]
  WorkspaceNameConflict {
    /// Smallest currently free deterministic alternative.
    suggestion: String,
  },
  #[error("WORKSPACE_OVERVIEW_REVISION_CONFLICT")]
  WorkspaceOverviewRevisionConflict { current_revision: i64 },
  /// The write would exceed the workspace's storage quota.
  #[error("storage quota exceeded: {current_bytes} used + {write_bytes} write > {quota_bytes} limit")]
  StorageQuotaExceeded {
    workspace_id: uuid::Uuid,
    current_bytes: u64,
    write_bytes: u64,
    quota_bytes: u64,
  },
  /// An external Yjs update exceeded the configured decoded-byte limit.
  #[error("document update exceeds the configured maximum of {max_bytes} bytes")]
  UpdateTooLarge { max_bytes: usize },
  /// An external payload is not structurally valid Yjs v1.
  #[error("invalid Yjs v1 update")]
  InvalidYjsUpdate,
  /// The bounded blocking validator could not be acquired or completed.
  #[error("Yjs update validation is temporarily unavailable")]
  YjsValidationUnavailable,
  /// A client supplied a malformed Yjs-v1 state vector to the sync protocol.
  #[error("invalid Yjs v1 state vector")]
  InvalidYjsStateVector,
  /// A document load or diff exceeded the configured WebSocket payload bound.
  #[error("document sync payload exceeds the configured maximum of {max_bytes} bytes")]
  DocSyncPayloadTooLarge { max_bytes: usize },
  /// A document load stopped because its owning socket no longer exists.
  #[error("document sync load was cancelled")]
  DocSyncCancelled,
  /// The shared bounded Yjs decoder gate was closed or its worker failed.
  #[error("Yjs decoder is temporarily unavailable")]
  YjsDecoderUnavailable,
  #[error("row attachment failed: {0}")]
  RowAttachment(myoxus_domain::repositories::RepositoryError),
  /// An internal storage or I/O error occurred.
  #[error("storage failure: {0}")]
  Storage(String),
}

/// Convenience alias for all auth service results.
pub type AuthResult<T> = Result<T, AuthError>;

/// Hash a plain-text password using Argon2id with a freshly generated salt.
///
/// The returned string is in the PHC format (`$argon2id$...`) and can be
/// stored directly in the database.
pub fn hash_password(password: &str) -> AuthResult<String> {
  trace!("hashing password");
  Argon2::default()
    .hash_password(password.as_bytes())
    .map(|hash| hash.to_string())
    .map_err(|err| {
      error!(error = %err, "password hashing failed");
      AuthError::Storage(format!("password hashing failed: {err}"))
    })
}

/// Alias for [`hash_password`] intended for test code; behaviour is identical.
pub fn hash_password_for_testing(password: &str) -> AuthResult<String> {
  hash_password(password)
}

/// Verify a plain-text password against a stored PHC-format Argon2 hash.
///
/// Returns `false` rather than an error if the hash is malformed, so callers
/// can treat malformed hashes the same as mismatches.
pub fn verify_password_hash(hash: &str, password: &str) -> bool {
  let Ok(parsed_hash) = PasswordHash::new(hash) else {
    return false;
  };

  Argon2::default()
    .verify_password(password.as_bytes(), &parsed_hash)
    .is_ok()
}

/// Perform a minimal syntactic validation on an email address.
///
/// Only checks that the string is non-empty and contains `@`.  This is
/// intentionally lenient — full RFC 5322 parsing is left to the transport
/// layer (e.g. the mail provider will reject truly invalid addresses).
pub fn validate_email(email: &str) -> AuthResult<()> {
  let trimmed = email.trim();
  if trimmed.is_empty() || !trimmed.contains('@') {
    return Err(AuthError::InvalidEmail);
  }
  Ok(())
}

/// API-RV-05: Validate magic-link callback URL.
///
/// Only relative paths (starting with `/`, not `//`) are accepted to prevent
/// open-redirect / phishing attacks via external callback domains.
pub fn validate_magic_link_callback(callback_url: &str) -> AuthResult<()> {
  if !callback_url.starts_with('/') || callback_url.starts_with("//") {
    return Err(AuthError::InvalidInput(
      "callback_url must be a relative path (starting with /)".to_string(),
    ));
  }
  Ok(())
}
