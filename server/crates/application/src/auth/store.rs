// SPDX-License-Identifier: AGPL-3.0-or-later
//! Persistence port trait [`AuthStore`] for authentication artefacts.

use std::collections::{HashMap, HashSet};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use uuid::Uuid;

use myoxus_domain::entities::{DocRole, WorkspaceRole};

use super::capabilities::AuthCapabilityAccountState;
use super::preferences::{EffectiveAssistance, UserPreferencesPatch, UserPreferencesRecord};
use super::types::{
  AccessToken, AuthResult, AuthSession, AuthUser, ConnectedAccount, EmailChangeCommit, HistoricalUserProfile,
  MagicLinkOtp, NewAccessToken, NewConnectedAccount, NewSession, PasswordResetCommit, PasswordUpdateCommit,
  SessionGroupLink, SessionRevocationBarrier, SessionRevocationCommit, SessionRevocationTarget, UpdateAuthUser,
  UserAdminRoleCommit, UserDeletionCommit, UserDeletionOptions, UserSuspensionCommit, VerificationToken,
};

/// Persistence port for all authentication artefacts.
///
/// Each method corresponds to a single atomic database operation.  Callers
/// should prefer [`AuthService`] methods for business logic; the store itself
/// rechecks current native authority where it must remain locked through commit.
#[async_trait]
pub trait AuthStore: Send + Sync {
  /// Return the minimal account projection needed to determine which
  /// authentication methods are operational. Keeping this aggregation behind
  /// the store port avoids loading password hashes into setup diagnostics.
  async fn auth_capability_account_state(&self) -> AuthResult<AuthCapabilityAccountState>;
  /// Fetch a user by email address (case-insensitive).
  async fn get_user_by_email(&self, email: &str) -> AuthResult<Option<AuthUser>>;
  async fn get_user_by_id(&self, user_id: Uuid) -> AuthResult<Option<AuthUser>>;
  /// Batch-fetch users by a set of IDs.  Returns a map of found users keyed
  /// by their ID.  IDs that do not exist are simply absent from the result.
  async fn get_users_by_ids(&self, ids: &[Uuid]) -> AuthResult<HashMap<Uuid, AuthUser>>;
  /// Historical attribution only; never an account or credential lookup.
  async fn get_historical_profile(&self, id: Uuid) -> AuthResult<Option<HistoricalUserProfile>> {
    Ok(self.get_historical_profiles(&[id]).await?.remove(&id))
  }
  async fn get_historical_profiles(&self, ids: &[Uuid]) -> AuthResult<HashMap<Uuid, HistoricalUserProfile>>;
  /// Resolve one explicit user feature override; `None` means no override.
  async fn get_user_feature_override(&self, user_id: Uuid, feature_name: &str) -> AuthResult<Option<bool>>;
  /// Resolve one feature override for several users in one repository read.
  async fn get_user_feature_overrides(&self, user_ids: &[Uuid], feature_name: &str) -> AuthResult<HashMap<Uuid, bool>>;
  /// Persist an explicit feature override and its operator-facing reason.
  async fn set_user_feature_override(
    &self,
    user_id: Uuid,
    feature_name: &str,
    activated: bool,
    reason: &str,
  ) -> AuthResult<()>;
  /// Return the newest session creation time for one user.
  async fn last_login_at(&self, user_id: Uuid) -> AuthResult<Option<DateTime<Utc>>>;
  /// Batch-check which of the given (already-lowercased) emails exist.
  /// Returns the subset of input emails that are already registered.
  async fn get_existing_emails(&self, emails: &[String]) -> AuthResult<HashSet<String>>;
  async fn fulfill_user(&self, email: &str, name: Option<&str>, avatar_url: Option<&str>) -> AuthResult<AuthUser>;
  /// Insert-only administrative creation. `None` means the normalized email
  /// already exists; the losing caller must perform no provisioning writes.
  async fn insert_admin_user(&self, email: &str, name: Option<&str>) -> AuthResult<Option<AuthUser>>;
  async fn update_user(&self, user_id: Uuid, update: UpdateAuthUser) -> AuthResult<AuthUser>;
  /// Existing port adapter; deletion cleanup has one transactional owner.
  async fn delete_user(&self, user_id: Uuid) -> AuthResult<()> {
    self.commit_user_deletion(user_id).await.map(|_| ())
  }

  /// Lock the user, capture its safe snapshot and credential IDs, then perform
  /// the established content/ownership cleanup and account deletion atomically.
  async fn commit_user_deletion(&self, user_id: Uuid) -> AuthResult<UserDeletionCommit> {
    self
      .commit_user_deletion_with_options(user_id, UserDeletionOptions::default())
      .await
  }

  /// Lock the user and atomically commit deletion according to `options`
  /// (optional atomic display-name anonymization and shared-workspace transfer
  /// pre-flight gate).
  async fn commit_user_deletion_with_options(
    &self,
    user_id: Uuid,
    options: UserDeletionOptions,
  ) -> AuthResult<UserDeletionCommit>;
  /// Atomically replace a user's password hash and revoke every existing
  /// session. Direct administrative password-setting paths must use this
  /// operation instead of composing two independently fallible writes.
  async fn commit_password_update(
    &self,
    user_id: Uuid,
    password_hash: String,
    changed_at: DateTime<Utc>,
  ) -> AuthResult<PasswordUpdateCommit>;
  /// Atomically disable a user, revoke all sessions, and delete all MCP API
  /// keys owned by that user. Implementations must commit all three changes
  /// in one database transaction.
  async fn commit_user_suspension(&self, user_id: Uuid, changed_at: DateTime<Utc>) -> AuthResult<UserSuspensionCommit>;
  /// Lock the target and commit its Admin flag together with existing session
  /// IDs. Missing targets fail; sessions/keys are neither revoked nor deleted.
  async fn commit_user_admin_role(&self, user_id: Uuid, is_admin: bool) -> AuthResult<UserAdminRoleCommit>;
  /// Set a user's disabled status.  When `disabled = true` the account is
  /// suspended (equivalent to `status = 'disabled'` in the DB); when `false`
  /// the account is restored to active.  Returns the updated user.
  async fn set_user_disabled(&self, user_id: Uuid, disabled: bool) -> AuthResult<AuthUser>;
  async fn set_email_verified(&self, user_id: Uuid, verified_at: DateTime<Utc>) -> AuthResult<()>;
  async fn create_session(&self, session: NewSession) -> AuthResult<AuthSession>;
  async fn get_session(&self, session_id: Uuid) -> AuthResult<Option<AuthSession>>;
  /// List all active (non-revoked, unexpired) sessions for `user_id`, newest first.
  async fn list_active_user_sessions(&self, user_id: Uuid, now: DateTime<Utc>) -> AuthResult<Vec<AuthSession>>;
  async fn refresh_session(
    &self,
    session_id: Uuid,
    expires_at: DateTime<Utc>,
    refresh_after: DateTime<Utc>,
  ) -> AuthResult<()>;
  /// Select and lock target sessions, establish the cache barrier, and revoke
  /// unrevoked rows atomically. No expiry filter is applied; previously revoked
  /// rows are captured for stale-cache eviction but retain their timestamp.
  async fn commit_session_revocation(
    &self,
    target: &SessionRevocationTarget,
    revoked_at: DateTime<Utc>,
    barrier: &dyn SessionRevocationBarrier,
  ) -> AuthResult<SessionRevocationCommit>;
  async fn revoke_session(&self, session_id: Uuid, revoked_at: DateTime<Utc>) -> AuthResult<()>;
  async fn revoke_all_user_sessions(&self, user_id: Uuid, revoked_at: DateTime<Utc>) -> AuthResult<()>;

  /// Resolve the group root linked to a session.
  async fn get_session_group_root(&self, session_id: Uuid) -> AuthResult<Option<Uuid>>;
  /// Insert or update one session-group membership.
  async fn upsert_session_group_link(&self, link: SessionGroupLink) -> AuthResult<()>;
  /// Remove one session from its group.
  async fn delete_session_group_link(&self, session_id: Uuid) -> AuthResult<()>;
  /// List group sessions in oldest-first order.
  async fn list_session_group_sessions(&self, root_session_id: Uuid) -> AuthResult<Vec<Uuid>>;
  /// List distinct group users in first-linked order.
  async fn list_session_group_users(&self, root_session_id: Uuid) -> AuthResult<Vec<Uuid>>;
  /// Find the newest group session owned by `user_id`.
  async fn find_session_group_session_for_user(&self, root_session_id: Uuid, user_id: Uuid)
  -> AuthResult<Option<Uuid>>;

  async fn create_verification_token(
    &self,
    user_id: Option<Uuid>,
    kind: &str,
    token_hash: &str,
    email: Option<&str>,
    expires_at: DateTime<Utc>,
    extra: Option<serde_json::Value>,
  ) -> AuthResult<VerificationToken>;
  async fn get_verification_token(&self, token_hash: &str) -> AuthResult<Option<VerificationToken>>;
  async fn find_verification_token(
    &self,
    kind: &str,
    token_hash: &str,
    user_id: Option<Uuid>,
  ) -> AuthResult<Option<VerificationToken>>;
  async fn consume_verification_token(&self, token_hash: &str, used_at: DateTime<Utc>) -> AuthResult<()>;

  /// Validate the bound VerifyEmail token and live account under locks, then
  /// commit email verification, token consumption and all session revocations.
  /// Fences roll back only after a confirmed DB rollback; uncertain commits
  /// remain blocked. No raw token or email may enter diagnostic metadata.
  async fn commit_email_change(
    &self,
    user_id: Uuid,
    token: &str,
    email: &str,
    changed_at: DateTime<Utc>,
    barrier: &dyn SessionRevocationBarrier,
  ) -> AuthResult<EmailChangeCommit>;

  /// Atomically validate and consume a `ChangePassword` token, replace the
  /// bound user's password hash, and revoke every existing user session.
  /// Implementations must lock or conditionally update the token so concurrent
  /// callers cannot both succeed.
  async fn commit_password_reset(
    &self,
    token_hash: &str,
    password_hash: String,
    changed_at: DateTime<Utc>,
  ) -> AuthResult<PasswordResetCommit>;

  async fn create_access_token(&self, input: NewAccessToken) -> AuthResult<AccessToken>;
  async fn list_access_tokens(&self, user_id: Uuid) -> AuthResult<Vec<AccessToken>>;
  async fn revoke_access_token(&self, id: Uuid, user_id: Uuid) -> AuthResult<()>;

  async fn get_user_preferences(&self, user_id: Uuid) -> AuthResult<UserPreferencesRecord>;
  async fn acknowledge_workspace_starter_assistance(&self, actor: Uuid, request_id: Uuid) -> AuthResult<()>;
  async fn get_assistance(
    &self,
    user_id: Uuid,
    workspace_id: Option<Uuid>,
    project_id: Option<Uuid>,
  ) -> AuthResult<EffectiveAssistance>;
  async fn patch_user_preferences(
    &self,
    user_id: Uuid,
    patch: UserPreferencesPatch,
  ) -> AuthResult<UserPreferencesRecord>;
  async fn has_shared_workspace(&self, user_id1: Uuid, user_id2: Uuid) -> AuthResult<bool>;
  async fn get_workspace_role(&self, user_id: Uuid, workspace_id: Uuid) -> AuthResult<Option<WorkspaceRole>>;
  async fn workspace_access(
    &self,
    user_id: Uuid,
    workspace_id: Uuid,
  ) -> AuthResult<crate::permission::WorkspaceAccess> {
    let direct_role = self.get_workspace_role(user_id, workspace_id).await?;
    Ok(crate::permission::WorkspaceAccess {
      direct_role,
      effective_role: direct_role,
      owner_ou_manager: false,
    })
  }
  async fn get_doc_role(&self, user_id: Uuid, doc_id: Uuid) -> AuthResult<Option<DocRole>>;
  /// Fetch explicit document-role overrides for one user in one database call.
  /// Missing document IDs are intentionally absent from the result.
  async fn get_doc_roles_bulk(&self, user_id: Uuid, doc_ids: &[Uuid]) -> AuthResult<HashMap<Uuid, DocRole>>;

  async fn get_connected_account(
    &self,
    provider: &str,
    provider_account_id: &str,
  ) -> AuthResult<Option<ConnectedAccount>>;
  async fn create_connected_account(&self, input: NewConnectedAccount) -> AuthResult<ConnectedAccount>;
  async fn update_connected_account(
    &self,
    id: Uuid,
    access_token: Option<String>,
    refresh_token: Option<String>,
    expires_at: Option<DateTime<Utc>>,
  ) -> AuthResult<()>;

  async fn upsert_magic_link_otp(&self, otp: MagicLinkOtp) -> AuthResult<()>;
  async fn get_magic_link_otp(&self, email: &str, otp: &str) -> AuthResult<Option<MagicLinkOtp>>;
  /// Consume the existing OTP/token under the bound account lock. Existing
  /// accounts resolve by UUID; only unbound signup tokens may fulfill by email.
  async fn consume_magic_link_otp(
    &self,
    email: &str,
    otp: &str,
    client_nonce: Option<&str>,
    used_at: DateTime<Utc>,
  ) -> AuthResult<AuthUser>;
}
