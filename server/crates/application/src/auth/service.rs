// SPDX-License-Identifier: AGPL-3.0-or-later
//! High-level [`AuthService`] orchestration and session revocation barrier.

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use tracing::{debug, error, info, instrument, trace, warn};
use uuid::Uuid;

use crate::ports::{BlobStoragePort, MailPort, MailPresentation, MailTemplate, RedisPort, TemplateMail};

use super::password_policy::{PasswordPolicy, PasswordPolicyProvider, StaticPasswordPolicyProvider};
use super::password_reset::{DEFAULT_PASSWORD_RESET_TTL_SECONDS, PasswordResetLink, PasswordResetLinkService};
use super::preferences::{EffectiveAssistance, UserPreferenceDefaults, UserPreferencesPatch, UserPreferencesRecord};
use super::store::AuthStore;
use super::types::{
  AccessToken, AuthError, AuthResult, AuthSession, AuthUser, HistoricalUserProfile, MagicLinkOtp, NewAccessToken,
  NewSession, PreflightResult, SessionContext, SessionGroupLink, SessionRevocationBarrier, SessionRevocationCommit,
  SessionRevocationEffects, SessionRevocationTarget, SessionSnapshot, SignInResult, UpdateAuthUser,
  UserAdminRoleCommit, UserDeletionCommit, UserDeletionOptions, UserSessionEpoch, UserSuspensionCommit,
  VerificationToken, hash_password, validate_email, validate_magic_link_callback, verify_password_hash,
};

/// High-level authentication service.
///
/// `AuthService` orchestrates all user-facing auth operations — sign-in,
/// sign-out, magic links, OAuth, password changes, avatar management — by
/// composing the [`AuthStore`], [`MailPort`], and [`BlobStoragePort`] ports.
///
/// Session snapshots are optionally cached in Redis to reduce database reads
/// on hot authenticated paths.
#[derive(Clone)]
pub struct AuthService {
  /// Underlying auth persistence store.
  pub store: Arc<dyn AuthStore>,
  /// Transactional email port.
  pub mailer: Arc<dyn MailPort>,
  mail_defaults: UserPreferenceDefaults,
  /// Object store for avatar images.
  pub storage: Arc<dyn BlobStoragePort>,
  session_cache: Option<AuthSessionCache>,
  session_ttl_seconds: i64,
  session_ttr_seconds: i64,
  /// TTL for magic-link / OTP verification tokens, in seconds.
  magic_link_ttl_seconds: i64,
  password_reset_links: PasswordResetLinkService,
  password_policy: Arc<dyn PasswordPolicyProvider>,
  session_revocation_observer: Option<Arc<dyn SessionRevocationObserver>>,
  session_revocation_effects: Option<Arc<dyn SessionRevocationEffects>>,
}

/// Process-local side-effect boundary notified only after session revocation
/// has committed. Authentication remains authoritative in the store; the
/// observer exists to stop resources still owned by a revoked live session.
pub trait SessionRevocationObserver: Send + Sync {
  fn session_revoked(&self, session_id: Uuid);
  fn user_sessions_revoked(&self, user_id: Uuid, session_ids: &[Uuid]);
}

#[derive(Clone)]
struct AuthSessionCache {
  redis: Arc<dyn RedisPort>,
  ttl_seconds: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct CachedSessionSnapshot {
  pub(super) snapshot: SessionSnapshot,
  /// `None` is the pre-epoch cache state and remains readable only until this
  /// user experiences the first global session invalidation.
  user_epoch: Option<String>,
}

#[derive(Clone, Copy)]
enum SessionEpochState {
  Blocked,
  Active,
}

#[async_trait]
impl SessionRevocationBarrier for AuthService {
  async fn block(&self, users: &[Uuid]) -> AuthResult<Vec<UserSessionEpoch>> {
    let mut epochs = Vec::with_capacity(users.len());
    for user in users {
      match self.begin_global_session_revoke(*user).await {
        Ok(epoch) => epochs.push(UserSessionEpoch { user_id: *user, epoch }),
        Err(error) => {
          self.rollback(&epochs).await;
          return Err(error);
        }
      }
    }
    Ok(epochs)
  }

  async fn rollback(&self, epochs: &[UserSessionEpoch]) {
    for guard in epochs {
      if self
        .rollback_global_session_revoke(guard.user_id, guard.epoch.as_deref())
        .await
        .is_err()
      {
        error!(user_id = %guard.user_id, "session revocation rolled back while cache remains fail-closed");
      }
    }
  }
}

impl AuthService {
  /// Construct a new `AuthService`.
  ///
  /// `session_ttl_seconds` is the absolute session lifetime; `session_ttr_seconds`
  /// is the time-to-refresh interval after which a sliding renewal is issued.
  pub fn new(
    store: Arc<dyn AuthStore>,
    mailer: Arc<dyn MailPort>,
    storage: Arc<dyn BlobStoragePort>,
    session_ttl_seconds: i64,
    session_ttr_seconds: i64,
  ) -> Self {
    Self {
      password_reset_links: PasswordResetLinkService::new(store.clone(), DEFAULT_PASSWORD_RESET_TTL_SECONDS)
        .expect("static password-reset TTL is valid"),
      store,
      mailer,
      mail_defaults: UserPreferenceDefaults::default(),
      storage,
      session_cache: None,
      session_ttl_seconds,
      session_ttr_seconds,
      magic_link_ttl_seconds: 1800, // 30 minutes default
      password_policy: Arc::new(StaticPasswordPolicyProvider::default()),
      session_revocation_observer: None,
      session_revocation_effects: None,
    }
  }

  /// Construct a new `AuthService` with explicit magic-link TTL.
  pub fn new_with_magic_link_ttl(
    store: Arc<dyn AuthStore>,
    mailer: Arc<dyn MailPort>,
    storage: Arc<dyn BlobStoragePort>,
    session_ttl_seconds: i64,
    session_ttr_seconds: i64,
    magic_link_ttl_seconds: i64,
  ) -> Self {
    Self {
      password_reset_links: PasswordResetLinkService::new(store.clone(), DEFAULT_PASSWORD_RESET_TTL_SECONDS)
        .expect("static password-reset TTL is valid"),
      store,
      mailer,
      mail_defaults: UserPreferenceDefaults::default(),
      storage,
      session_cache: None,
      session_ttl_seconds,
      session_ttr_seconds,
      magic_link_ttl_seconds,
      password_policy: Arc::new(StaticPasswordPolicyProvider::default()),
      session_revocation_observer: None,
      session_revocation_effects: None,
    }
  }

  /// Construct an auth service with independently configured sign-in and
  /// password-reset token lifetimes. Password-reset TTL is restart-bound;
  /// invalid values are rejected instead of silently clamped.
  pub fn new_with_token_ttls(
    store: Arc<dyn AuthStore>,
    mailer: Arc<dyn MailPort>,
    storage: Arc<dyn BlobStoragePort>,
    session_ttl_seconds: i64,
    session_ttr_seconds: i64,
    magic_link_ttl_seconds: i64,
    password_reset_ttl_seconds: i64,
  ) -> AuthResult<Self> {
    Ok(Self {
      password_reset_links: PasswordResetLinkService::new(store.clone(), password_reset_ttl_seconds)?,
      store,
      mailer,
      mail_defaults: UserPreferenceDefaults::default(),
      storage,
      session_cache: None,
      session_ttl_seconds,
      session_ttr_seconds,
      magic_link_ttl_seconds,
      password_policy: Arc::new(StaticPasswordPolicyProvider::default()),
      session_revocation_observer: None,
      session_revocation_effects: None,
    })
  }

  pub fn with_mail_defaults(mut self, defaults: UserPreferenceDefaults) -> Self {
    self.mail_defaults = defaults;
    self
  }

  /// Auth callers pass the known/requesting account ID. New-address delivery
  /// deliberately never resolves the unconfirmed address as another account.
  #[instrument(skip_all)]
  pub async fn prepare_mail_for_user(
    &self,
    user_id: Option<Uuid>,
    to: &str,
    template: MailTemplate,
    context: serde_json::Value,
  ) -> AuthResult<TemplateMail> {
    let presentation = if let Some(user_id) = user_id {
      let record = self.store.get_user_preferences(user_id).await?;
      MailPresentation::from_preferences(&record.values.resolve(&self.mail_defaults), None)
    } else {
      MailPresentation::from_defaults(&self.mail_defaults, None)
    };
    Ok(TemplateMail::new(to, template, presentation, context))
  }

  /// Attach a Redis-backed session snapshot cache.
  ///
  /// When enabled, [`get_session_snapshot`](Self::get_session_snapshot) first
  /// checks Redis before hitting the database.  `ttl_seconds` is clamped to a
  /// minimum of 10 seconds.
  pub fn with_session_cache(mut self, redis: Arc<dyn RedisPort>, ttl_seconds: u64) -> Self {
    let ttl_seconds = ttl_seconds.max(10);
    self.session_cache = Some(AuthSessionCache { redis, ttl_seconds });
    info!(ttl_seconds, "enabled auth session cache");
    self
  }

  /// Bind the runtime source used by every password-setting operation and by
  /// the public server-config projection.
  pub fn with_password_policy_provider(mut self, provider: Arc<dyn PasswordPolicyProvider>) -> Self {
    self.password_policy = provider;
    self
  }

  /// Attach a process-local observer for resources owned by live sessions.
  /// The callback is deliberately synchronous and runs only after the
  /// authoritative revocation write has succeeded.
  pub fn with_session_revocation_observer(mut self, observer: Arc<dyn SessionRevocationObserver>) -> Self {
    self.session_revocation_observer = Some(observer);
    self
  }

  pub fn with_session_revocation_effects(mut self, effects: Arc<dyn SessionRevocationEffects>) -> Self {
    self.session_revocation_effects = Some(effects);
    self
  }

  pub async fn current_password_policy(&self) -> AuthResult<PasswordPolicy> {
    self.password_policy.current_policy().await
  }

  pub async fn validate_password(&self, password: &str) -> AuthResult<()> {
    self.current_password_policy().await?.validate(password)
  }

  pub(super) fn session_cache_key(session_id: Uuid) -> String {
    format!("auth:session_snapshot:{session_id}")
  }

  pub(super) fn user_session_epoch_key(user_id: Uuid) -> String {
    format!("auth:user_session_epoch:{user_id}")
  }

  async fn load_user_session_epoch(&self, user_id: Uuid) -> Result<Option<String>, ()> {
    let Some(cache) = &self.session_cache else {
      return Ok(None);
    };
    let key = Self::user_session_epoch_key(user_id);
    cache.redis.get_string(&key).await.map_err(|_| {
      warn!(%user_id, "failed to read user session cache epoch");
    })
  }

  fn session_epoch_blocks_auth(epoch: &Option<String>) -> bool {
    epoch.as_deref().is_some_and(|value| value.starts_with("blocked:"))
  }

  /// Claim/release the per-user epoch atomically around a credential mutation.
  /// A blocked epoch is never overwritten, and only its owner can activate it. The
  /// pre-commit state blocks cache authentication outright; the active state
  /// enables snapshots created after the transaction. Epochs expire with the
  /// cache horizon so an interrupted post-commit Redis write cannot leave an
  /// account permanently blocked.
  async fn rotate_user_session_epoch(
    &self,
    user_id: Uuid,
    state: SessionEpochState,
    owned_epoch: Option<&str>,
  ) -> AuthResult<Option<String>> {
    let Some(cache) = &self.session_cache else {
      return Ok(None);
    };
    let key = Self::user_session_epoch_key(user_id);
    let state_name = match state {
      SessionEpochState::Blocked => "blocked",
      SessionEpochState::Active => "active",
    };
    let epoch = format!("{state_name}:{}", Uuid::new_v4());
    let expected = match state {
      SessionEpochState::Blocked => {
        let current = self
          .load_user_session_epoch(user_id)
          .await
          .map_err(|_| AuthError::Storage("session cache invalidation unavailable".into()))?;
        if Self::session_epoch_blocks_auth(&current) {
          return Err(AuthError::Storage(
            "session cache invalidation already in progress".into(),
          ));
        }
        current
      }
      SessionEpochState::Active => Some(
        owned_epoch
          .ok_or_else(|| AuthError::Storage("session cache epoch ownership lost".into()))?
          .to_owned(),
      ),
    };
    for attempt in 1..=3 {
      match cache
        .redis
        .compare_and_set(&key, expected.as_deref(), &epoch, cache.ttl_seconds)
        .await
      {
        Ok(true) => return Ok(Some(epoch)),
        Ok(false) => return Err(AuthError::Storage("session cache epoch changed concurrently".into())),
        Err(_) => warn!(%user_id, attempt, state = state_name, "failed to rotate user session cache epoch"),
      }
    }
    error!(%user_id, state = state_name, "user session cache epoch rotation exhausted retries");
    Err(AuthError::Storage("session cache invalidation unavailable".to_string()))
  }

  fn cache_ttl_for_snapshot(cache_ttl_seconds: u64, snapshot: &SessionSnapshot) -> Option<u64> {
    let remaining_seconds = (snapshot.session.expires_at - Utc::now()).num_seconds();
    if remaining_seconds <= 0 {
      return None;
    }
    Some(cache_ttl_seconds.min(remaining_seconds as u64).max(1))
  }

  #[instrument(skip(self))]
  pub(super) async fn invalidate_session_cache(&self, session_id: Uuid) {
    let Some(cache) = &self.session_cache else {
      return;
    };
    let key = Self::session_cache_key(session_id);
    if let Err(error) = cache.redis.delete_key(&key).await {
      warn!(%session_id, %key, error = %error, "failed to invalidate cached session snapshot");
    } else {
      trace!(%session_id, %key, "invalidated cached session snapshot");
    }
  }

  pub(super) async fn begin_global_session_revoke(&self, user_id: Uuid) -> AuthResult<Option<String>> {
    self
      .rotate_user_session_epoch(user_id, SessionEpochState::Blocked, None)
      .await
  }

  pub(super) async fn rollback_global_session_revoke(&self, user_id: Uuid, epoch: Option<&str>) -> AuthResult<()> {
    self
      .rotate_user_session_epoch(user_id, SessionEpochState::Active, epoch)
      .await
      .map(|_| ())
  }

  /// A role refresh shares the epoch/cache boundary with revocation, but must
  /// never notify credential-revocation observers for still-valid credentials.
  async fn refresh_user_session_snapshots(&self, user_id: Uuid, session_ids: &[Uuid], epoch: Option<&str>) -> bool {
    let activated = self
      .rotate_user_session_epoch(user_id, SessionEpochState::Active, epoch)
      .await
      .is_ok();
    for session_id in session_ids {
      self.invalidate_session_cache(*session_id).await;
    }
    activated
  }

  /// Rotate the per-user session cache epoch after an MFA state change (disable
  /// or reset) so every cluster node drops stale cached session snapshots.
  #[instrument(skip(self), fields(user_id = %user_id))]
  pub async fn rotate_user_session_epoch_for_mfa(&self, user_id: Uuid) -> AuthResult<()> {
    let epoch = self.begin_global_session_revoke(user_id).await?;
    let activated = self
      .refresh_user_session_snapshots(user_id, &[], epoch.as_deref())
      .await;
    if !activated {
      error!(%user_id, "MFA epoch rotation failed to reactivate epoch; auth remains fail-closed");
      return Err(AuthError::Storage("session cache invalidation unavailable".to_string()));
    }
    Ok(())
  }

  /// Clear any pending MFA or WebAuthn pre-auth challenges stored in Redis
  /// for `user_id` when an account is suspended, deleted, or globally revoked.
  async fn clear_pending_mfa_challenge_cache(&self, user_id: Uuid) {
    let Some(cache) = &self.session_cache else {
      return;
    };
    let user_key = super::mfa::pending_mfa_user_key(user_id);
    if let Ok(Some(token_hash)) = cache.redis.get_string(&user_key).await {
      let _ = cache
        .redis
        .delete_key(&super::mfa::pending_mfa_challenge_key(&token_hash))
        .await;
    }
    let _ = cache.redis.delete_key(&user_key).await;
    super::webauthn::clear_pending_webauthn_challenges_in_redis(cache.redis.as_ref(), user_id).await;
  }
  async fn finish_global_session_revoke(&self, user_id: Uuid, revoked_session_ids: Vec<Uuid>, epoch: Option<&str>) {
    self.clear_pending_mfa_challenge_cache(user_id).await;
    let activated = self
      .refresh_user_session_snapshots(user_id, &revoked_session_ids, epoch)
      .await;
    if let Some(observer) = &self.session_revocation_observer {
      observer.user_sessions_revoked(user_id, &revoked_session_ids);
    }
    if let Some(effects) = &self.session_revocation_effects {
      effects.user_sessions_revoked(user_id).await;
    }
    if !activated {
      // The database transaction is authoritative. The blocked pre-commit
      // epoch remains fail-closed until the cache horizon expires.
      error!(%user_id, "credential mutation committed while the session cache remains fail-closed");
    }
  }

  #[instrument(skip(self))]
  pub(super) async fn load_cached_session_snapshot(&self, session_id: Uuid) -> Option<SessionSnapshot> {
    let Some(cache) = &self.session_cache else {
      return None;
    };
    let key = Self::session_cache_key(session_id);
    let value = match cache.redis.get_string(&key).await {
      Ok(value) => value,
      Err(error) => {
        warn!(%session_id, %key, error = %error, "failed to read cached session snapshot");
        return None;
      }
    }?;
    let (snapshot, cached_epoch) = match serde_json::from_str::<CachedSessionSnapshot>(&value) {
      Ok(envelope) => (envelope.snapshot, envelope.user_epoch),
      Err(_) => match serde_json::from_str::<SessionSnapshot>(&value) {
        // Existing deployments can consume their old cache shape until a
        // user epoch is established. The first global revoke invalidates it.
        Ok(snapshot) => (snapshot, None),
        Err(error) => {
          warn!(%session_id, %key, error = %error, "invalid cached session snapshot payload");
          self.invalidate_session_cache(session_id).await;
          return None;
        }
      },
    };
    if snapshot.user.disabled {
      trace!(user_id = %snapshot.user.id, %session_id, "cached session snapshot belongs to a disabled user");
      self.invalidate_session_cache(session_id).await;
      return None;
    }
    // Verification changes the account while retaining the browser session.
    // Reload unverified identities until confirmation is visible; rotating a
    // credential-revocation epoch here could release a concurrent revoke fence.
    if snapshot.user.email_verified_at.is_none() {
      self.invalidate_session_cache(session_id).await;
      return None;
    }
    let current_epoch = self.load_user_session_epoch(snapshot.user.id).await.ok()?;
    if Self::session_epoch_blocks_auth(&current_epoch) {
      trace!(%session_id, "user session epoch blocks cache authentication");
      self.invalidate_session_cache(session_id).await;
      return None;
    }
    if cached_epoch != current_epoch {
      trace!(%session_id, "cached session snapshot has a stale user epoch");
      self.invalidate_session_cache(session_id).await;
      return None;
    }
    if snapshot.session.revoked_at.is_some() || snapshot.session.expires_at <= Utc::now() {
      trace!(%session_id, %key, "cached session snapshot is stale");
      self.invalidate_session_cache(session_id).await;
      return None;
    }
    debug!(%session_id, %key, "session cache hit");
    Some(snapshot)
  }

  #[instrument(skip(self, snapshot))]
  async fn store_session_snapshot_cache(
    &self,
    session_id: Uuid,
    snapshot: &SessionSnapshot,
    user_epoch: Option<String>,
  ) {
    let Some(cache) = &self.session_cache else {
      return;
    };
    let Some(ttl_seconds) = Self::cache_ttl_for_snapshot(cache.ttl_seconds, snapshot) else {
      self.invalidate_session_cache(session_id).await;
      return;
    };
    let key = Self::session_cache_key(session_id);
    let value = match serde_json::to_string(&CachedSessionSnapshot {
      snapshot: snapshot.clone(),
      user_epoch,
    }) {
      Ok(value) => value,
      Err(error) => {
        warn!(%session_id, %key, error = %error, "failed to encode session snapshot for cache");
        return;
      }
    };
    if let Err(error) = cache.redis.set_string(&key, &value, Some(ttl_seconds)).await {
      warn!(%session_id, %key, ttl_seconds, error = %error, "failed to store session snapshot cache");
    } else {
      trace!(%session_id, %key, ttl_seconds, "stored session snapshot cache");
    }
  }

  /// Check whether an account exists for `email` and whether it has a password.
  ///
  /// Called before the sign-in form is shown to decide which credential input
  /// fields to render.
  #[instrument(skip(self))]
  pub async fn preflight(&self, email: &str) -> AuthResult<PreflightResult> {
    trace!(email, "running sign-in preflight");
    validate_email(email)?;

    let user = self.store.get_user_by_email(email).await?;
    let result = match user {
      Some(user) => PreflightResult {
        registered: user.registered,
        has_password: user.password_hash.is_some(),
      },
      None => PreflightResult {
        registered: false,
        has_password: false,
      },
    };
    debug!(
      email,
      registered = result.registered,
      has_password = result.has_password,
      "preflight result resolved"
    );
    Ok(result)
  }

  /// Attempt to sign in with the given credentials.
  ///
  /// If `password` is `Some`, password authentication is attempted.  If the
  /// password is missing, a magic-link flow is initiated instead.
  #[instrument(skip(self, password, context))]
  pub async fn sign_in(
    &self,
    email: &str,
    password: Option<&str>,
    context: SessionContext,
  ) -> AuthResult<SignInResult> {
    info!(email, "handling sign-in attempt");
    validate_email(email)?;

    if let Some(password) = password {
      return self.password_sign_in(email, password, context).await;
    }

    info!(email, "password missing, switching to magic-link flow");
    Ok(SignInResult::MagicLinkRequested {
      email: email.to_owned(),
    })
  }

  /// Resolve the durable root of a browser session group.
  pub async fn session_group_root(&self, session_id: Uuid) -> AuthResult<Option<Uuid>> {
    self.store.get_session_group_root(session_id).await
  }

  /// Resolve one explicit user feature override.
  pub async fn user_feature_override(&self, user_id: Uuid, feature_name: &str) -> AuthResult<Option<bool>> {
    self.store.get_user_feature_override(user_id, feature_name).await
  }

  /// Resolve one explicit feature override for several users.
  pub async fn user_feature_overrides(&self, user_ids: &[Uuid], feature_name: &str) -> AuthResult<HashMap<Uuid, bool>> {
    self.store.get_user_feature_overrides(user_ids, feature_name).await
  }

  /// Persist an explicit feature override.
  pub async fn set_user_feature_override(
    &self,
    user_id: Uuid,
    feature_name: &str,
    activated: bool,
    reason: &str,
  ) -> AuthResult<()> {
    self
      .store
      .set_user_feature_override(user_id, feature_name, activated, reason)
      .await
  }

  /// Return the timestamp of the user's newest session.
  pub async fn last_login_at(&self, user_id: Uuid) -> AuthResult<Option<DateTime<Utc>>> {
    self.store.last_login_at(user_id).await
  }

  /// Persist one browser session-group membership.
  pub async fn upsert_session_group_link(&self, link: SessionGroupLink) -> AuthResult<()> {
    self.store.upsert_session_group_link(link).await
  }

  /// Remove one browser session from its group.
  pub async fn delete_session_group_link(&self, session_id: Uuid) -> AuthResult<()> {
    self.store.delete_session_group_link(session_id).await
  }

  /// List session IDs in a group in oldest-first order.
  pub async fn list_session_group_sessions(&self, root_session_id: Uuid) -> AuthResult<Vec<Uuid>> {
    self.store.list_session_group_sessions(root_session_id).await
  }

  /// List distinct users in a group in first-linked order.
  pub async fn list_session_group_users(&self, root_session_id: Uuid) -> AuthResult<Vec<Uuid>> {
    self.store.list_session_group_users(root_session_id).await
  }

  /// Find the newest group session owned by one user.
  pub async fn find_session_group_session_for_user(
    &self,
    root_session_id: Uuid,
    user_id: Uuid,
  ) -> AuthResult<Option<Uuid>> {
    self
      .store
      .find_session_group_session_for_user(root_session_id, user_id)
      .await
  }

  /// List all active (non-revoked, unexpired) sessions owned by `user_id`, newest first.
  #[instrument(skip(self), fields(user_id = %user_id))]
  pub async fn list_active_user_sessions(&self, user_id: Uuid) -> AuthResult<Vec<AuthSession>> {
    self.store.list_active_user_sessions(user_id, Utc::now()).await
  }

  /// Self-service revocation of a single session owned by `caller_user_id`.
  ///
  /// Fails closed with [`AuthError::ActionForbidden`] if the session belongs to
  /// another user, or [`AuthError::NotFound`] if the session does not exist.
  #[instrument(skip(self), fields(caller_user_id = %caller_user_id, session_id = %session_id))]
  pub async fn revoke_user_session(
    &self,
    caller_user_id: Uuid,
    session_id: Uuid,
  ) -> AuthResult<SessionRevocationCommit> {
    let Some(session) = self.store.get_session(session_id).await? else {
      return Err(AuthError::NotFound("session not found".to_string()));
    };
    if session.user_id != caller_user_id {
      return Err(AuthError::ActionForbidden);
    }
    self.revoke_sessions(SessionRevocationTarget::Session(session_id)).await
  }

  /// Self-service revocation of all sessions owned by `caller_user_id` except
  /// the currently active `keep_session_id`.
  #[instrument(skip(self), fields(caller_user_id = %caller_user_id, keep_session_id = %keep_session_id))]
  pub async fn revoke_other_user_sessions(
    &self,
    caller_user_id: Uuid,
    keep_session_id: Uuid,
  ) -> AuthResult<SessionRevocationCommit> {
    self
      .revoke_sessions(SessionRevocationTarget::UserOtherSessions {
        user_id: caller_user_id,
        keep_session_id,
      })
      .await
  }

  /// Revoke a captured set atomically. Cache failures before the commit abort;
  /// failures after it retain committed revocations and the fail-closed epoch.
  #[instrument(skip_all)]
  pub async fn revoke_sessions(&self, target: SessionRevocationTarget) -> AuthResult<SessionRevocationCommit> {
    let commit = self.store.commit_session_revocation(&target, Utc::now(), self).await?;
    for guard in &commit.epochs {
      let user = guard.user_id;
      let epoch = guard.epoch.as_deref();
      let sessions: Vec<Uuid> = commit
        .sessions
        .iter()
        .filter(|(_, owner)| *owner == user)
        .map(|(id, _)| *id)
        .collect();
      match &target {
        SessionRevocationTarget::Session(id) => {
          if !self.refresh_user_session_snapshots(user, &sessions, epoch).await {
            error!(%user, "session revoke committed while authentication remains fail-closed");
          }
          if let Some(observer) = &self.session_revocation_observer {
            observer.session_revoked(*id);
          }
          if let Some(effects) = &self.session_revocation_effects {
            effects.session_revoked(*id).await;
          }
        }
        SessionRevocationTarget::UserOtherSessions { .. } => {
          if !self.refresh_user_session_snapshots(user, &sessions, epoch).await {
            error!(%user, "other-sessions revoke committed while authentication remains fail-closed");
          }
          for &revoked_id in &sessions {
            if let Some(observer) = &self.session_revocation_observer {
              observer.session_revoked(revoked_id);
            }
            if let Some(effects) = &self.session_revocation_effects {
              effects.session_revoked(revoked_id).await;
            }
          }
        }
        SessionRevocationTarget::User(_) | SessionRevocationTarget::All => {
          self.finish_global_session_revoke(user, sessions, epoch).await;
        }
      }
    }
    Ok(commit)
  }

  /// Sign-out uses the same commit/cache fence as trusted session administration.
  #[instrument(skip(self))]
  pub async fn sign_out(&self, session_id: Uuid) -> AuthResult<()> {
    self
      .revoke_sessions(SessionRevocationTarget::Session(session_id))
      .await?;
    Ok(())
  }

  /// Load the full session snapshot (user + session) for the given session ID.
  ///
  /// Returns `None` if the session does not exist, is expired, or has been
  /// revoked.  Caches the result in Redis when a session cache is configured.
  #[instrument(skip(self))]
  pub async fn get_session_snapshot(&self, session_id: Uuid) -> AuthResult<Option<SessionSnapshot>> {
    trace!(%session_id, "loading session snapshot");
    if let Some(cached) = self.load_cached_session_snapshot(session_id).await {
      return Ok(Some(cached));
    }

    let Some(mut session) = self.store.get_session(session_id).await? else {
      debug!(%session_id, "session not found");
      return Ok(None);
    };

    // A global reset rotates the user epoch around its database transaction.
    // On a cache miss, capture that epoch and then reload the session: this
    // closes the race where the first DB read completed before the revoke but
    // the cache write happened after it. A second epoch read below makes the
    // snapshot linearizable with either side of the reset operation; a final
    // check below also fences a cache write crossing the commit.
    let guarded_epoch: Option<Option<String>> = if self.session_cache.is_some() {
      match self.load_user_session_epoch(session.user_id).await {
        Ok(epoch) if Self::session_epoch_blocks_auth(&epoch) => return Ok(None),
        Ok(epoch) => {
          let Some(reloaded) = self.store.get_session(session_id).await? else {
            return Ok(None);
          };
          session = reloaded;
          Some(epoch)
        }
        // Once Redis-backed epochs participate in global revocation they are
        // a security barrier, not merely a performance cache. Returning the
        // first DB read here could authenticate a session read immediately
        // before a concurrent password-reset commit.
        Err(()) => return Ok(None),
      }
    } else {
      None
    };

    if session.revoked_at.is_some() {
      debug!(%session_id, "session revoked");
      return Ok(None);
    }

    if session.expires_at <= Utc::now() {
      debug!(%session_id, "session expired");
      return Ok(None);
    }

    let Some(user) = self.store.get_user_by_id(session.user_id).await? else {
      warn!(user_id = %session.user_id, %session_id, "user for session not found");
      return Ok(None);
    };

    if user.disabled {
      debug!(user_id = %user.id, %session_id, "session user is disabled");
      self.invalidate_session_cache(session_id).await;
      return Ok(None);
    }

    let snapshot = SessionSnapshot { user, session };
    if let Some(epoch_before) = guarded_epoch {
      let epoch_after = match self.load_user_session_epoch(snapshot.user.id).await {
        Ok(epoch) => epoch,
        Err(()) => return Ok(None),
      };
      if Self::session_epoch_blocks_auth(&epoch_after) {
        return Ok(None);
      }
      if epoch_before != epoch_after {
        trace!(%session_id, "user session epoch changed during snapshot load");
        return Ok(None);
      }
      self
        .store_session_snapshot_cache(session_id, &snapshot, epoch_after.clone())
        .await;
      // A cache write can complete after the role/deletion transaction and its
      // eviction. Recheck before accepting that fill, then remove its stale
      // envelope; the next request must reload the committed identity.
      match self.load_user_session_epoch(snapshot.user.id).await {
        Ok(epoch) if epoch == epoch_after && !Self::session_epoch_blocks_auth(&epoch) => {}
        _ => {
          self.invalidate_session_cache(session_id).await;
          return Ok(None);
        }
      }
    }
    Ok(Some(snapshot))
  }

  /// Extend the session's expiry if `refresh_after` has passed.
  ///
  /// Returns the (possibly refreshed) snapshot, or `None` if the session is
  /// no longer valid.
  #[instrument(skip(self))]
  pub async fn refresh_session_if_needed(&self, session_id: Uuid) -> AuthResult<Option<SessionSnapshot>> {
    let Some(snapshot) = self.get_session_snapshot(session_id).await? else {
      return Ok(None);
    };

    if snapshot.session.refresh_after > Utc::now() {
      trace!(%session_id, "session refresh not needed yet");
      return Ok(Some(snapshot));
    }

    info!(%session_id, "refreshing session");
    let now = Utc::now();
    let expires_at = now + Duration::seconds(self.session_ttl_seconds.max(60));
    let refresh_after = now + Duration::seconds(self.session_ttr_seconds.max(30));
    self.invalidate_session_cache(session_id).await;

    self
      .store
      .refresh_session(session_id, expires_at, refresh_after)
      .await?;

    // Return updated snapshot
    self.get_session_snapshot(session_id).await
  }

  /// Create a new authenticated session for `user_id`.
  #[instrument(skip(self, context))]
  pub async fn create_user_session(&self, user_id: Uuid, context: SessionContext) -> AuthResult<AuthSession> {
    info!(%user_id, "creating new session");
    let now = Utc::now();
    let expires_at = now + Duration::seconds(self.session_ttl_seconds.max(60));
    let refresh_after = now + Duration::seconds(self.session_ttr_seconds.max(30));
    self
      .store
      .create_session(NewSession {
        id: Uuid::new_v4(),
        user_id,
        csrf_token: Uuid::new_v4().to_string(),
        user_agent: context.user_agent,
        ip_address: context.ip_address,
        expires_at,
        refresh_after,
        created_at: now,
      })
      .await
  }

  /// Commit an Admin-role change while retaining all credentials. Epochs
  /// fence concurrent fills before/after the transaction. Post-commit cache
  /// failure keeps authentication blocked without misreporting a rollback.
  #[instrument(skip(self), fields(user_id = %user_id))]
  pub async fn set_user_admin_role(&self, user_id: Uuid, is_admin: bool) -> AuthResult<UserAdminRoleCommit> {
    let epoch = self.begin_global_session_revoke(user_id).await?;
    let commit = match self.store.commit_user_admin_role(user_id, is_admin).await {
      Ok(commit) => commit,
      Err(error) => {
        if self
          .rollback_global_session_revoke(user_id, epoch.as_deref())
          .await
          .is_err()
        {
          error!(%user_id, "failed to restore session epoch after role rollback");
        }
        return Err(error);
      }
    };
    if commit.user_id != user_id || commit.is_admin != is_admin {
      for session in &commit.session_ids {
        self.invalidate_session_cache(*session).await;
      }
      return Err(AuthError::Storage("Admin role commit mismatch".into()));
    }
    if !self
      .refresh_user_session_snapshots(user_id, &commit.session_ids, epoch.as_deref())
      .await
    {
      error!(%user_id, "Admin role committed while authentication remains fail-closed");
    }
    Ok(commit)
  }

  /// Suspend a user and revoke every session and MCP API key atomically.
  ///
  /// The Redis epoch is placed in a fail-closed state before the database
  /// transaction starts. A failed transaction rolls that barrier back; a
  /// committed transaction keeps the barrier active if post-commit Redis
  /// activation fails. The database commit remains authoritative.
  #[instrument(skip(self), fields(user_id = %user_id))]
  pub async fn suspend_user(&self, user_id: Uuid, changed_at: DateTime<Utc>) -> AuthResult<UserSuspensionCommit> {
    let epoch = self.begin_global_session_revoke(user_id).await?;
    let commit = match self.store.commit_user_suspension(user_id, changed_at).await {
      Ok(commit) => commit,
      Err(error) => {
        if let Err(rollback_error) = self.rollback_global_session_revoke(user_id, epoch.as_deref()).await {
          error!(%user_id, %rollback_error, "failed to restore session epoch after suspension rollback");
        }
        return Err(error);
      }
    };

    if commit.user.id != user_id || !commit.user.disabled {
      error!(
        %user_id,
        committed_user_id = %commit.user.id,
        committed_disabled = commit.user.disabled,
        "suspension store returned an invalid commit"
      );
      // The database transaction has already committed, but its returned
      // projection is not trustworthy. Keep the pre-commit epoch blocked and
      // only remove cache entries whose identifiers are still known.
      for session_id in commit.revoked_session_ids {
        self.invalidate_session_cache(session_id).await;
      }
      return Err(AuthError::Storage("user suspension commit mismatch".to_string()));
    }

    self
      .finish_global_session_revoke(user_id, commit.revoked_session_ids.clone(), epoch.as_deref())
      .await;
    info!(
      %user_id,
      revoked_sessions = commit.revoked_session_ids.len(),
      deleted_api_keys = commit.deleted_api_key_ids.len(),
      "user suspended and credentials revoked"
    );
    Ok(commit)
  }

  /// Change a verified account's email and revoke its existing sessions in one
  /// store commit. Publication/cache failures after commit remain fail-closed.
  #[instrument(skip_all)]
  pub async fn change_email(&self, user_id: Uuid, token: &str, email: &str) -> AuthResult<AuthUser> {
    let decoded = urlencoding::decode(email)
      .map(|s| s.into_owned())
      .unwrap_or_else(|_| email.to_string());
    let commit = self
      .store
      .commit_email_change(user_id, token, &decoded, Utc::now(), self)
      .await?;
    let epoch = commit
      .epochs
      .iter()
      .find(|e| e.user_id == user_id)
      .and_then(|e| e.epoch.as_deref());
    self
      .finish_global_session_revoke(user_id, commit.revoked_session_ids, epoch)
      .await;
    Ok(commit.user)
  }

  /// Validate a `ChangePassword` token and update the user's password hash.
  ///
  /// On success all existing sessions for the user are revoked.
  /// The user_id is extracted from the token record itself (API-C-01),
  /// not from any client-supplied parameter.
  #[instrument(skip(self, token, new_password))]
  pub async fn change_password(&self, token: &str, new_password: &str) -> AuthResult<()> {
    info!("changing password via verification token");
    self.validate_password(new_password).await?;
    let Some(verification_token) = self
      .store
      .find_verification_token("ChangePassword", token, None)
      .await?
    else {
      warn!("invalid or missing change-password token");
      return Err(AuthError::InvalidToken);
    };

    let Some(user_id) = verification_token.user_id else {
      warn!("change-password token has no associated user_id");
      return Err(AuthError::InvalidToken);
    };

    if verification_token.used_at.is_some() {
      warn!(%user_id, "change-password token already used");
      return Err(AuthError::InvalidToken);
    }

    if verification_token.expires_at <= Utc::now() {
      warn!(%user_id, "change-password token expired");
      return Err(AuthError::ExpiredToken);
    }

    let hash = hash_password(new_password)?;
    // Epoch A makes every snapshot created before this operation stale. The
    // post-commit rotation below catches a snapshot loaded concurrently from
    // the database while the transaction is in flight.
    let epoch = self.begin_global_session_revoke(user_id).await?;
    let commit = match self.store.commit_password_reset(token, hash, Utc::now()).await {
      Ok(commit) => commit,
      Err(error) => {
        self.rollback_global_session_revoke(user_id, epoch.as_deref()).await?;
        return Err(error);
      }
    };
    if commit.user_id != user_id {
      error!(%user_id, committed_user_id = %commit.user_id, "password reset store returned a mismatched user");
      return Err(AuthError::Storage("password reset commit mismatch".to_string()));
    }
    self
      .finish_global_session_revoke(user_id, commit.revoked_session_ids, epoch.as_deref())
      .await;

    info!(%user_id, "password changed successfully");
    Ok(())
  }

  /// Set a password through an administrative ingress while enforcing the
  /// effective policy and atomically revoking all existing sessions.
  #[instrument(skip(self, new_password), fields(user_id = %user_id))]
  pub async fn set_user_password(&self, user_id: Uuid, new_password: &str) -> AuthResult<()> {
    self.validate_password(new_password).await?;
    let hash = hash_password(new_password)?;
    let epoch = self.begin_global_session_revoke(user_id).await?;
    let commit = match self.store.commit_password_update(user_id, hash, Utc::now()).await {
      Ok(commit) => commit,
      Err(error) => {
        self.rollback_global_session_revoke(user_id, epoch.as_deref()).await?;
        return Err(error);
      }
    };
    if commit.user_id != user_id {
      error!(%user_id, committed_user_id = %commit.user_id, "password update store returned a mismatched user");
      return Err(AuthError::Storage("password update commit mismatch".to_string()));
    }
    self
      .finish_global_session_revoke(user_id, commit.revoked_session_ids, epoch.as_deref())
      .await;
    info!(%user_id, "user password updated and sessions revoked");
    Ok(())
  }

  /// Create a canonical one-time password-reset link for a user.
  #[instrument(skip_all, fields(user_id = %user_id))]
  pub async fn create_password_reset_link(
    &self,
    user_id: Uuid,
    server_origin: &str,
    callback_path: Option<&str>,
  ) -> AuthResult<PasswordResetLink> {
    self
      .password_reset_links
      .create_link(user_id, server_origin, callback_path)
      .await
  }

  /// Verify the user's email address using a `VerifyEmail` token.
  #[instrument(skip(self, token))]
  pub async fn verify_email(&self, user_id: Uuid, token: &str) -> AuthResult<()> {
    info!(%user_id, "verifying user email");
    let Some(verification_token) = self
      .store
      .find_verification_token("VerifyEmail", token, Some(user_id))
      .await?
    else {
      warn!(%user_id, "invalid or missing verify-email token");
      return Err(AuthError::InvalidToken);
    };

    if verification_token.used_at.is_some() {
      warn!(%user_id, "verify-email token already used");
      return Err(AuthError::InvalidToken);
    }

    if verification_token.expires_at <= Utc::now() {
      warn!(%user_id, "verify-email token expired");
      return Err(AuthError::ExpiredToken);
    }

    self.store.set_email_verified(user_id, Utc::now()).await?;
    self.store.consume_verification_token(token, Utc::now()).await?;

    info!(%user_id, "email verified successfully");
    Ok(())
  }

  /// Generate a new personal access token for `user_id`.
  ///
  /// Returns a tuple of the persisted [`AccessToken`] record and the raw
  /// plaintext token string (shown only once to the user).
  #[instrument(skip(self))]
  pub async fn create_access_token(
    &self,
    user_id: Uuid,
    name: String,
    expires_at: Option<DateTime<Utc>>,
  ) -> AuthResult<(AccessToken, String)> {
    info!(%user_id, token_name = %name, "creating user access token");
    use sha2::{Digest, Sha256};
    let raw_token = format!("ut_{}", Uuid::new_v4().simple());
    let mut hasher = Sha256::new();
    hasher.update(raw_token.as_bytes());
    let token_hash = hex::encode(hasher.finalize());

    let token = self
      .store
      .create_access_token(NewAccessToken {
        user_id,
        name,
        token_hash,
        expires_at,
      })
      .await?;

    Ok((token, raw_token))
  }

  #[instrument(skip(self))]
  pub async fn list_access_tokens(&self, user_id: Uuid) -> AuthResult<Vec<AccessToken>> {
    trace!(%user_id, "listing user access tokens");
    self.store.list_access_tokens(user_id).await
  }

  #[instrument(skip(self))]
  pub async fn revoke_access_token(&self, id: Uuid, user_id: Uuid) -> AuthResult<()> {
    info!(token_id = %id, %user_id, "revoking user access token");
    self.store.revoke_access_token(id, user_id).await
  }

  #[instrument(skip(self))]
  pub async fn get_user_preferences(&self, user_id: Uuid) -> AuthResult<UserPreferencesRecord> {
    trace!(%user_id, "reading user preferences");
    self.store.get_user_preferences(user_id).await
  }

  /// Acknowledge the accepted Workspace choice once, atomically with its scoped
  /// preference patch. Replaying a completed receipt never rewrites preferences.
  #[instrument(skip_all)]
  pub async fn acknowledge_workspace_starter_assistance(&self, actor: Uuid, request_id: Uuid) -> AuthResult<()> {
    self
      .store
      .acknowledge_workspace_starter_assistance(actor, request_id)
      .await
  }

  #[instrument(skip_all)]
  pub async fn get_assistance(
    &self,
    user_id: Uuid,
    workspace_id: Option<Uuid>,
    project_id: Option<Uuid>,
  ) -> AuthResult<EffectiveAssistance> {
    if project_id.is_some() && workspace_id.is_none() {
      return Err(AuthError::InvalidInput(
        "project assistance requires a workspace".into(),
      ));
    }
    self.store.get_assistance(user_id, workspace_id, project_id).await
  }

  #[instrument(skip(self))]
  pub async fn patch_user_preferences(
    &self,
    user_id: Uuid,
    patch: UserPreferencesPatch,
  ) -> AuthResult<UserPreferencesRecord> {
    info!(%user_id, "updating user preferences");
    self.store.patch_user_preferences(user_id, patch).await
  }

  /// Look up a user by email with ACL enforcement.
  ///
  /// Returns `None` if the target user does not exist **or** if the requesting
  /// user (`current_user_id`) does not share a workspace with them.
  #[instrument(skip(self))]
  pub async fn get_user_by_email(&self, email: &str, current_user_id: Uuid) -> AuthResult<Option<AuthUser>> {
    trace!(email, requester_id = %current_user_id, "resolving user by email with ACL");
    let Some(user) = self.store.get_user_by_email(email).await? else {
      return Ok(None);
    };

    if user.id == current_user_id {
      return Ok(Some(user));
    }

    if self.store.has_shared_workspace(current_user_id, user.id).await? {
      debug!(requester_id = %current_user_id, target_user_id = %user.id, "shared workspace found");
      return Ok(Some(user));
    }

    warn!(requester_id = %current_user_id, target_user_id = %user.id, email, "user-by-email access denied");
    Ok(None)
  }

  #[instrument(skip(self))]
  pub async fn get_user_by_id(&self, user_id: Uuid) -> AuthResult<Option<AuthUser>> {
    trace!(%user_id, "resolving user by id");
    self.store.get_user_by_id(user_id).await
  }

  /// Resolve several user profiles in one repository read.
  pub async fn get_historical_profile(&self, id: Uuid) -> AuthResult<Option<HistoricalUserProfile>> {
    self.store.get_historical_profile(id).await
  }
  pub async fn get_historical_profiles(&self, ids: &[Uuid]) -> AuthResult<HashMap<Uuid, HistoricalUserProfile>> {
    self.store.get_historical_profiles(ids).await
  }

  pub async fn get_users_by_ids(&self, user_ids: &[Uuid]) -> AuthResult<HashMap<Uuid, AuthUser>> {
    self.store.get_users_by_ids(user_ids).await
  }

  /// Persist an OAuth CSRF state token with arbitrary `extra` payload and
  /// return the raw token string.
  #[instrument(skip(self, extra))]
  pub async fn save_oauth_state(&self, kind: &str, extra: serde_json::Value) -> AuthResult<String> {
    debug!(kind, "saving oauth state");
    let token = Uuid::new_v4().to_string();
    self
      .store
      .create_verification_token(None, kind, &token, None, Utc::now() + Duration::hours(3), Some(extra))
      .await?;
    Ok(token)
  }

  /// Retrieve an OAuth state token without consuming it.
  ///
  /// Returns `None` if the token does not exist, has expired, or has been
  /// consumed.
  #[instrument(skip(self, token))]
  pub async fn get_oauth_state(&self, kind: &str, token: &str) -> AuthResult<Option<VerificationToken>> {
    trace!(kind, "resolving oauth state");
    let Some(vt) = self.store.get_verification_token(token).await? else {
      return Ok(None);
    };
    if vt.kind != kind || vt.used_at.is_some() || vt.expires_at <= Utc::now() {
      debug!(kind, "oauth state token invalid, used or expired");
      return Ok(None);
    }
    Ok(Some(vt))
  }

  /// Mark an OAuth state token as consumed.
  #[instrument(skip(self, token))]
  pub async fn consume_oauth_state(&self, token: &str) -> AuthResult<()> {
    debug!("consuming oauth state token");
    self.store.consume_verification_token(token, Utc::now()).await
  }

  /// Apply a partial profile update to a user and return the updated record.
  #[instrument(skip(self, update))]
  pub async fn update_profile(&self, user_id: Uuid, update: UpdateAuthUser) -> AuthResult<AuthUser> {
    info!(%user_id, "updating user profile");
    self.store.update_user(user_id, update).await
  }

  /// Preserve the existing self-service response contract through the same
  /// deletion commit used by the administrative owner.
  #[instrument(skip(self))]
  pub async fn delete_account(&self, user_id: Uuid) -> AuthResult<()> {
    self.delete_account_with_commit(user_id).await.map(|_| ())
  }

  /// Fence authentication before permanent account deletion. Rollback restores the epoch;
  /// a known commit evicts captured snapshots and notifies revocation even
  /// if Redis activation fails. No post-cascade credential reread is needed.
  #[instrument(skip(self), fields(user_id = %user_id))]
  pub async fn delete_account_with_commit(&self, user_id: Uuid) -> AuthResult<UserDeletionCommit> {
    self
      .delete_account_with_options(user_id, UserDeletionOptions::default())
      .await
  }

  /// Fence authentication and commit permanent account deletion with explicit
  /// anonymization and shared-workspace ownership options.
  #[instrument(skip(self, options), fields(user_id = %user_id))]
  pub async fn delete_account_with_options(
    &self,
    user_id: Uuid,
    options: UserDeletionOptions,
  ) -> AuthResult<UserDeletionCommit> {
    let epoch = self.begin_global_session_revoke(user_id).await?;
    let commit = match self.store.commit_user_deletion_with_options(user_id, options).await {
      Ok(commit) => commit,
      Err(error) => {
        if self
          .rollback_global_session_revoke(user_id, epoch.as_deref())
          .await
          .is_err()
        {
          error!(%user_id, "failed to restore session epoch after deletion rollback");
        }
        return Err(error);
      }
    };
    if commit.user.id != user_id {
      for session in &commit.revoked_session_ids {
        self.invalidate_session_cache(*session).await;
      }
      return Err(AuthError::Storage("account deletion commit mismatch".into()));
    }
    self
      .finish_global_session_revoke(user_id, commit.revoked_session_ids.clone(), epoch.as_deref())
      .await;
    Ok(commit)
  }

  /// Upload a new avatar image, replacing any existing one.
  ///
  /// The image bytes are stored via the blob storage port and the user's
  /// `avatar_url` field is updated to point to the new URL.
  #[instrument(skip(self, data))]
  pub async fn upload_avatar(&self, user_id: Uuid, data: bytes::Bytes, content_type: &str) -> AuthResult<AuthUser> {
    info!(%user_id, content_type, "uploading avatar");
    let user = self.store.get_user_by_id(user_id).await?.ok_or_else(|| {
      error!(%user_id, "user not found during avatar upload");
      AuthError::Storage("User not found".into())
    })?;

    let key = format!("{}-avatar-{}", user_id, Utc::now().timestamp_millis());
    let avatar_url = self.storage.put_avatar(&key, data, content_type).await.map_err(|e| {
      error!(%user_id, error = %e, "failed to store avatar");
      AuthError::Storage(e.to_string())
    })?;

    if let Some(old_avatar) = &user.avatar_url {
      debug!(%user_id, old_avatar, "deleting old avatar");
      self.storage.delete_avatar(old_avatar).await.ok();
    }

    self
      .store
      .update_user(
        user_id,
        UpdateAuthUser {
          avatar_url: Some(Some(avatar_url)),
          ..Default::default()
        },
      )
      .await
  }

  /// Remove the user's avatar image from storage and clear the URL field.
  #[instrument(skip(self))]
  pub async fn remove_avatar(&self, user_id: Uuid) -> AuthResult<()> {
    info!(%user_id, "removing avatar");
    let user = self.store.get_user_by_id(user_id).await?.ok_or_else(|| {
      error!(%user_id, "user not found during avatar removal");
      AuthError::Storage("User not found".into())
    })?;

    if let Some(old_avatar) = &user.avatar_url {
      debug!(%user_id, old_avatar, "deleting avatar from storage");
      self.storage.delete_avatar(old_avatar).await.ok();
    }

    self
      .store
      .update_user(
        user_id,
        UpdateAuthUser {
          avatar_url: Some(None),
          ..Default::default()
        },
      )
      .await?;
    Ok(())
  }

  /// Verify email + active account status + Argon2id password hash without
  /// issuing a session yet.
  ///
  /// Used by the shared `api::auth::base` password sign-in owner so MFA
  /// challenges can be enforced before any `sessions` row is persisted.
  #[instrument(skip(self, password))]
  pub async fn verify_password_credentials(&self, email: &str, password: &str) -> AuthResult<AuthUser> {
    debug!(email, "verifying password credentials");
    validate_email(email)?;
    let Some(user) = self.store.get_user_by_email(email).await? else {
      warn!(email, "sign-in failed: user not found");
      return Err(AuthError::WrongSignInCredentials);
    };

    if user.disabled {
      warn!(email, "sign-in failed: user disabled");
      return Err(AuthError::WrongSignInCredentials);
    }

    let Some(password_hash) = user.password_hash.as_deref() else {
      warn!(email, "sign-in failed: password missing");
      return Err(AuthError::WrongSignInCredentials);
    };

    if !verify_password_hash(password_hash, password) {
      warn!(email, "sign-in failed: wrong password");
      return Err(AuthError::WrongSignInCredentials);
    }

    Ok(user)
  }

  async fn password_sign_in(&self, email: &str, password: &str, context: SessionContext) -> AuthResult<SignInResult> {
    let user = self.verify_password_credentials(email, password).await?;
    let session = self.create_user_session(user.id, context).await?;
    info!(user_id = %user.id, email = %user.email, "password sign-in succeeded");

    Ok(SignInResult::PasswordSignIn {
      user,
      session: Box::new(session),
    })
  }

  /// Generate a 6-digit OTP, store it, and email a magic-link to `email`.
  ///
  /// `callback_url` is the redirect destination embedded in the link.
  /// `client_nonce` must be provided again when consuming the OTP to prevent
  /// replay attacks.
  ///
  /// The `callback_url` is validated by [`validate_magic_link_callback`] before use.
  #[instrument(skip(self, callback_url, client_nonce))]
  pub async fn request_magic_link(
    &self,
    email: &str,
    callback_url: &str,
    client_nonce: Option<String>,
  ) -> AuthResult<()> {
    info!(email, "requesting magic link");
    validate_email(email)?;

    // API-RV-05: Validate callback_url
    validate_magic_link_callback(callback_url)?;

    let user = self.store.get_user_by_email(email).await?;
    let is_signup = user.is_none();

    let ttl_in_sec = self.magic_link_ttl_seconds;
    let vt = self
      .store
      .create_verification_token(
        user.as_ref().map(|user| user.id),
        "SignIn",
        &Uuid::new_v4().to_string(), // internal token
        Some(email),
        Utc::now() + Duration::seconds(ttl_in_sec),
        None,
      )
      .await?;

    // Generate 6-digit OTP
    use rand::Rng;
    let otp = format!("{:06}", rand::thread_rng().gen_range(0..1000000));

    self
      .store
      .upsert_magic_link_otp(MagicLinkOtp {
        email: email.to_string(),
        otp: otp.clone(),
        verification_token_id: vt.id,
        client_nonce: client_nonce.clone(),
        expires_at: Utc::now() + Duration::seconds(ttl_in_sec),
      })
      .await?;

    // In legacy, the link is callback_url?token=OTP&email=EMAIL
    let magic_link = if callback_url.contains('?') {
      format!("{}&token={}&email={}", callback_url, otp, urlencoding::encode(email))
    } else {
      format!("{}?token={}&email={}", callback_url, otp, urlencoding::encode(email))
    };

    debug!(email, "sending magic link");
    let mail = self
      .prepare_mail_for_user(
        user.as_ref().map(|user| user.id),
        email,
        if is_signup {
          MailTemplate::Welcome
        } else {
          MailTemplate::SignIn
        },
        serde_json::json!({"url":magic_link,"otp":otp}),
      )
      .await?;
    self.mailer.send_template(mail).await.map_err(|e| {
      error!(email, error = %e, "failed to send magic link");
      AuthError::Storage(e.to_string())
    })?;

    info!(email, "magic link requested");
    Ok(())
  }

  /// Validate and consume a magic-link OTP, returning the user account.
  ///
  /// Existing-account codes resolve their bound UUID under its lock. Only an
  /// unbound signup code may fulfill by email; old codes never cross recreation.
  #[instrument(skip(self, otp, client_nonce))]
  pub async fn consume_magic_link_otp(
    &self,
    email: &str,
    otp: &str,
    client_nonce: Option<String>,
  ) -> AuthResult<AuthUser> {
    self
      .store
      .consume_magic_link_otp(email, otp, client_nonce.as_deref(), Utc::now())
      .await
  }

  /// Generate a short-lived (`OpenAppSignIn`) code for seamless sign-in to the
  /// desktop / mobile application.
  #[instrument(skip(self))]
  pub async fn request_open_app_sign_in_code(&self, user_id: Uuid) -> AuthResult<String> {
    info!(%user_id, "requesting open-app sign-in code");
    let code = Uuid::new_v4().to_string();
    self
      .store
      .create_verification_token(
        Some(user_id),
        "OpenAppSignIn",
        &code,
        None,
        Utc::now() + Duration::minutes(5),
        None,
      )
      .await?;
    Ok(code)
  }

  /// Validate an open-app code and return the associated user.
  #[instrument(skip(self))]
  pub async fn open_app_sign_in(&self, code: &str) -> AuthResult<AuthUser> {
    debug!("attempting open-app sign-in via code");
    let Some(vt) = self.store.get_verification_token(code).await? else {
      warn!("invalid or missing open-app code");
      return Err(AuthError::InvalidToken);
    };

    if vt.kind != "OpenAppSignIn" || vt.used_at.is_some() || vt.expires_at <= Utc::now() {
      warn!("open-app code invalid, used or expired");
      return Err(AuthError::InvalidToken);
    }

    let Some(user_id) = vt.user_id else {
      error!("open-app code missing user_id");
      return Err(AuthError::InvalidToken);
    };

    let user = self.store.get_user_by_id(user_id).await?.ok_or_else(|| {
      error!(%user_id, "user not found for open-app sign-in");
      AuthError::Storage("User not found".into())
    })?;

    self.store.consume_verification_token(code, Utc::now()).await?;

    info!(user_id = %user.id, email = %user.email, "open-app sign-in succeeded");
    Ok(user)
  }
}
