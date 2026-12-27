// SPDX-License-Identifier: AGPL-3.0-or-later
//! Local TOTP MFA (RFC 6238), single-use recovery codes, policy evaluation, and
//! short-lived Redis pre-auth MFA challenge tracking.
//!
//! Hexagonal boundary:
//! - This module owns all TOTP cryptography (`aws-lc-rs` HMAC-SHA1), Base32
//!   encoding, `otpauth://` URI construction, recovery-code generation/hashing,
//!   replay protection, and pending-MFA challenge state (reusing
//!   `Arc<dyn RedisPort>` directly — zero redundant challenge-store trait).
//! - Secret encryption at rest (`aes-gcm` via `crypto.private_key`) stays
//!   exclusively inside `myoxus_infrastructure::auth::SqlxMfaStore` behind
//!   [`MfaStore`], keeping `myoxus-application` free of `aes-gcm`.

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use aws_lc_rs::{constant_time, hmac};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Utc};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use tokio::sync::RwLock;
use tracing::{instrument, warn};
use uuid::Uuid;

use crate::ports::RedisPort;

use super::SessionContext;

/// Length of newly generated TOTP secrets in bytes (160 bits per RFC 4226 / RFC 6238).
pub const TOTP_SECRET_BYTES: usize = 20;
/// Standard TOTP time-step duration in seconds (RFC 6238).
pub const TOTP_PERIOD_SECONDS: u64 = 30;
/// Standard 6-digit TOTP code length.
pub const TOTP_DIGITS: u32 = 6;
/// Accepted clock-skew window in time steps (`-1`, `0`, `+1` -> 90s total window).
pub const TOTP_SKEW_STEPS: i64 = 1;
/// TTL for used TOTP time-step replay keys in Redis (covers entire skew window).
const TOTP_REPLAY_TTL_SECONDS: u64 = 120;
/// Number of single-use recovery codes issued per enrollment or regeneration.
pub const RECOVERY_CODE_COUNT: usize = 10;
/// TTL for pending-MFA pre-auth challenge tokens in Redis (5 minutes).
pub const PENDING_MFA_TTL_SECONDS: u64 = 300;
/// Maximum failed verification attempts before a pending-MFA token is invalidated.
const PENDING_MFA_MAX_ATTEMPTS: u64 = 5;

/// Unambiguous Crockford-like uppercase alphabet for human-readable recovery codes.
const RECOVERY_ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

/// Redis key prefix for TOTP time-step replay protection.
fn totp_replay_key(user_id: Uuid, step: i64) -> String {
  format!("auth:mfa:totp_used:{user_id}:{step}")
}

/// Redis key for a pending-MFA pre-auth challenge payload.
pub fn pending_mfa_challenge_key(token_hash: &str) -> String {
  format!("auth:mfa:pending:{token_hash}")
}

/// Redis key tracking the failed-attempt count for a pending-MFA challenge.
fn pending_mfa_attempts_key(token_hash: &str) -> String {
  format!("auth:mfa:pending_attempts:{token_hash}")
}

/// Redis key pointing to a user's active pending-MFA token hash so suspension,
/// deletion, or reset immediately revokes any outstanding pre-auth token.
pub fn pending_mfa_user_key(user_id: Uuid) -> String {
  format!("auth:mfa:pending_user:{user_id}")
}

/// Runtime local MFA enforcement policy resolved from `EffectiveConfig`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MfaPolicy {
  pub require_for_admins: bool,
  pub require_for_local_users: bool,
  pub issuer: String,
}

impl Default for MfaPolicy {
  fn default() -> Self {
    Self {
      require_for_admins: false,
      require_for_local_users: false,
      issuer: "Myoxus".to_string(),
    }
  }
}

impl MfaPolicy {
  /// Returns `true` when the active runtime policy requires MFA for a local
  /// password-authenticated user with the given privileges.
  pub fn requires_mfa_for_user(&self, is_admin: bool, has_password: bool) -> bool {
    (self.require_for_admins && is_admin) || (self.require_for_local_users && has_password)
  }
}

/// Persisted TOTP enrollment record returned by [`MfaStore`] with plaintext
/// secret bytes unsealed at the infrastructure boundary.
#[derive(Clone)]
pub struct MfaTotpRecord {
  pub user_id: Uuid,
  pub secret: Vec<u8>,
  pub enabled: bool,
  pub enrolled_at: DateTime<Utc>,
  pub confirmed_at: Option<DateTime<Utc>>,
  pub last_used_at: Option<DateTime<Utc>>,
}

/// Non-sensitive MFA status projection for GraphQL/UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MfaStatus {
  pub totp_enabled: bool,
  pub totp_confirmed_at: Option<DateTime<Utc>>,
  pub recovery_codes_remaining: usize,
  pub required_by_policy: bool,
}

/// One-time TOTP enrollment payload returned only before confirmation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TotpEnrollmentSetup {
  pub secret_base32: String,
  pub otpauth_uri: String,
  pub issuer: String,
}

/// Pending MFA pre-auth state serialized in Redis between password check and
/// MFA verification (or forced first-time enrollment).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingMfaChallenge {
  pub user_id: Uuid,
  pub email: String,
  pub enrollment_required: bool,
  pub context: SessionContext,
  pub previous_session_id: Option<Uuid>,
  pub created_at: DateTime<Utc>,
}

/// Client-facing MFA challenge metadata returned when password authentication
/// requires a second factor (or policy-enforced enrollment) before session creation.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MfaLoginChallenge {
  pub challenge_token: String,
  pub methods: Vec<String>,
  pub enrollment_required: bool,
}

/// Decision produced by [`MfaService::evaluate_password_login`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MfaLoginDecision {
  /// No second factor required; caller may issue a session immediately.
  AllowImmediateSession,
  /// Caller must withhold session cookies and present the MFA challenge.
  RequireChallenge(MfaLoginChallenge),
}

/// Result of completing a pending MFA login challenge.
#[derive(Debug, Clone)]
pub struct VerifiedMfaLogin {
  pub challenge: PendingMfaChallenge,
  pub method: &'static str,
}

/// Result of completing a forced policy enrollment during login.
#[derive(Debug, Clone)]
pub struct EnrolledMfaLogin {
  pub challenge: PendingMfaChallenge,
  pub recovery_codes: Vec<String>,
}

/// Domain/application error returned by [`MfaService`].
#[derive(Debug, Error)]
pub enum MfaError {
  #[error("invalid MFA verification code")]
  InvalidCode,
  #[error("MFA verification code has already been used")]
  CodeReplayed,
  #[error("MFA enrollment is not pending")]
  EnrollmentNotPending,
  #[error("MFA is not enabled for this account")]
  NotEnabled,
  #[error("MFA is already enabled for this account")]
  AlreadyEnabled,
  #[error("MFA challenge is invalid or expired")]
  ChallengeExpired,
  #[error("MFA challenge exceeded maximum verification attempts")]
  TooManyAttempts,
  #[error("MFA enrollment is required before completing sign-in")]
  EnrollmentRequired,
  #[error("MFA storage error: {0}")]
  Storage(String),
}

/// SQL persistence port for local TOTP secrets and hashed recovery codes.
///
/// Implementations are responsible for sealing/unsealing `secret` at rest via
/// the server's canonical encryption owner (`myoxus_infrastructure::crypto`).
#[async_trait]
pub trait MfaStore: Send + Sync {
  /// Fetch the user's TOTP record (unsealed), if any exists.
  async fn get_totp(&self, user_id: Uuid) -> Result<Option<MfaTotpRecord>, MfaError>;

  /// Insert or replace a pending (unconfirmed, `enabled = false`) TOTP secret.
  async fn upsert_pending_totp(&self, user_id: Uuid, secret: &[u8], now: DateTime<Utc>) -> Result<(), MfaError>;

  /// Atomically mark a pending TOTP enrollment enabled and replace all recovery
  /// code hashes for the user.
  async fn confirm_totp_with_recovery_codes(
    &self,
    user_id: Uuid,
    code_hashes: &[String],
    now: DateTime<Utc>,
  ) -> Result<(), MfaError>;

  /// Replace all recovery code hashes for an enabled TOTP user.
  async fn replace_recovery_codes(
    &self,
    user_id: Uuid,
    code_hashes: &[String],
    now: DateTime<Utc>,
  ) -> Result<(), MfaError>;

  /// Record `last_used_at` after a successful TOTP verification.
  async fn touch_totp_last_used(&self, user_id: Uuid, now: DateTime<Utc>) -> Result<(), MfaError>;

  /// Count unused recovery codes remaining for the user.
  async fn count_unused_recovery_codes(&self, user_id: Uuid) -> Result<usize, MfaError>;

  /// Atomically consume one unused recovery code matching `code_hash`.
  /// Returns `Ok(true)` if consumed, `Ok(false)` if missing or already used.
  async fn consume_recovery_code(&self, user_id: Uuid, code_hash: &str, now: DateTime<Utc>) -> Result<bool, MfaError>;

  /// Delete the user's TOTP configuration and all recovery codes.
  /// Returns `Ok(true)` if an active or pending TOTP row existed.
  async fn delete_user_mfa(&self, user_id: Uuid) -> Result<bool, MfaError>;
}

/// Cohesive local TOTP MFA application service.
pub struct MfaService {
  store: Arc<dyn MfaStore>,
  redis: Arc<dyn RedisPort>,
}

impl MfaService {
  pub fn new(store: Arc<dyn MfaStore>, redis: Arc<dyn RedisPort>) -> Self {
    Self { store, redis }
  }

  /// Return non-sensitive MFA status for a user account.
  #[instrument(skip(self, policy), fields(user_id = %user_id))]
  pub async fn get_status(
    &self,
    user_id: Uuid,
    is_admin: bool,
    has_password: bool,
    policy: &MfaPolicy,
  ) -> Result<MfaStatus, MfaError> {
    let record = self.store.get_totp(user_id).await?;
    let (totp_enabled, totp_confirmed_at) = match record {
      Some(rec) if rec.enabled => (true, rec.confirmed_at),
      _ => (false, None),
    };
    let recovery_codes_remaining = if totp_enabled {
      self.store.count_unused_recovery_codes(user_id).await?
    } else {
      0
    };
    Ok(MfaStatus {
      totp_enabled,
      totp_confirmed_at,
      recovery_codes_remaining,
      required_by_policy: policy.requires_mfa_for_user(is_admin, has_password),
    })
  }

  /// Begin TOTP enrollment by generating a fresh 160-bit secret and persisting
  /// it as unconfirmed (`enabled = false`). Rejects if TOTP is already enabled.
  #[instrument(skip(self, email, issuer), fields(user_id = %user_id))]
  pub async fn begin_totp_enrollment(
    &self,
    user_id: Uuid,
    email: &str,
    issuer: &str,
  ) -> Result<TotpEnrollmentSetup, MfaError> {
    if let Some(existing) = self.store.get_totp(user_id).await?
      && existing.enabled
    {
      return Err(MfaError::AlreadyEnabled);
    }

    let mut secret = vec![0u8; TOTP_SECRET_BYTES];
    rand::rngs::OsRng.fill_bytes(&mut secret);

    let normalized_issuer = normalize_issuer(issuer);
    self.store.upsert_pending_totp(user_id, &secret, Utc::now()).await?;

    let secret_base32 = base32_encode(&secret);
    let otpauth_uri = build_otpauth_uri(&normalized_issuer, email, &secret_base32);
    Ok(TotpEnrollmentSetup {
      secret_base32,
      otpauth_uri,
      issuer: normalized_issuer,
    })
  }

  /// Confirm a pending TOTP enrollment with a valid 6-digit code, activate TOTP,
  /// and return 10 freshly generated single-use recovery codes (plaintext once).
  #[instrument(skip(self, code), fields(user_id = %user_id))]
  pub async fn confirm_totp_enrollment(&self, user_id: Uuid, code: &str) -> Result<Vec<String>, MfaError> {
    let Some(record) = self.store.get_totp(user_id).await? else {
      return Err(MfaError::EnrollmentNotPending);
    };
    if record.enabled {
      return Err(MfaError::AlreadyEnabled);
    }

    let now = Utc::now();
    let step = verify_totp_code(&record.secret, code, now.timestamp())?;
    self.claim_totp_step(user_id, step).await?;

    let (codes, hashes) = generate_recovery_codes(user_id);
    self
      .store
      .confirm_totp_with_recovery_codes(user_id, &hashes, now)
      .await?;
    Ok(codes)
  }

  /// Regenerate all recovery codes after verifying a live TOTP code.
  #[instrument(skip(self, totp_code), fields(user_id = %user_id))]
  pub async fn regenerate_recovery_codes(&self, user_id: Uuid, totp_code: &str) -> Result<Vec<String>, MfaError> {
    let Some(record) = self.store.get_totp(user_id).await? else {
      return Err(MfaError::NotEnabled);
    };
    if !record.enabled {
      return Err(MfaError::NotEnabled);
    }

    let now = Utc::now();
    let step = verify_totp_code(&record.secret, totp_code, now.timestamp())?;
    self.claim_totp_step(user_id, step).await?;

    let (codes, hashes) = generate_recovery_codes(user_id);
    self.store.replace_recovery_codes(user_id, &hashes, now).await?;
    Ok(codes)
  }

  /// Disable local TOTP MFA after verifying either a live TOTP code or a valid
  /// unused recovery code. Caller must rotate `UserSessionEpoch` on success.
  #[instrument(skip(self, code), fields(user_id = %user_id))]
  pub async fn disable_totp(&self, user_id: Uuid, code: &str) -> Result<(), MfaError> {
    let Some(record) = self.store.get_totp(user_id).await? else {
      return Err(MfaError::NotEnabled);
    };
    if !record.enabled {
      return Err(MfaError::NotEnabled);
    }

    self
      .verify_user_second_factor(user_id, &record.secret, code, Utc::now())
      .await?;
    self.store.delete_user_mfa(user_id).await?;
    self.clear_pending_challenges_for_user(user_id).await;
    Ok(())
  }

  /// Operator / CLI reset for lockout recovery: removes TOTP secret, all
  /// recovery codes, and any pending login challenges.
  /// Returns `Ok(true)` if TOTP state existed. Caller must revoke sessions /
  /// rotate `UserSessionEpoch`.
  #[instrument(skip(self), fields(user_id = %user_id))]
  pub async fn reset_user_mfa(&self, user_id: Uuid) -> Result<bool, MfaError> {
    let removed = self.store.delete_user_mfa(user_id).await?;
    self.clear_pending_challenges_for_user(user_id).await;
    Ok(removed)
  }

  /// Evaluate whether a password-verified user requires an MFA challenge (or
  /// forced policy enrollment) before receiving a session.
  ///
  /// SAML and OIDC SSO paths deliberately never invoke this helper — federated
  /// logins trust IdP-enforced MFA and must not double-prompt local TOTP.
  #[instrument(skip(self, email, policy, context), fields(user_id = %user_id))]
  #[allow(clippy::too_many_arguments)]
  pub async fn evaluate_password_login(
    &self,
    user_id: Uuid,
    email: &str,
    is_admin: bool,
    has_password: bool,
    policy: &MfaPolicy,
    context: SessionContext,
    previous_session_id: Option<Uuid>,
  ) -> Result<MfaLoginDecision, MfaError> {
    self
      .evaluate_password_login_with_passkeys(
        user_id,
        email,
        is_admin,
        has_password,
        false,
        policy,
        context,
        previous_session_id,
      )
      .await
  }

  /// Evaluate whether a password-verified user requires an MFA challenge,
  /// accounting for both enrolled TOTP and registered WebAuthn passkeys.
  #[instrument(skip(self, email, policy, context), fields(user_id = %user_id, has_passkeys))]
  #[allow(clippy::too_many_arguments)]
  pub async fn evaluate_password_login_with_passkeys(
    &self,
    user_id: Uuid,
    email: &str,
    is_admin: bool,
    has_password: bool,
    has_passkeys: bool,
    policy: &MfaPolicy,
    context: SessionContext,
    previous_session_id: Option<Uuid>,
  ) -> Result<MfaLoginDecision, MfaError> {
    let record = self.store.get_totp(user_id).await?;
    let totp_enabled = record.as_ref().is_some_and(|r| r.enabled);
    let policy_required = policy.requires_mfa_for_user(is_admin, has_password);

    if !totp_enabled && !policy_required {
      return Ok(MfaLoginDecision::AllowImmediateSession);
    }

    let enrollment_required = !totp_enabled && !has_passkeys;
    let token = self
      .issue_pending_challenge(PendingMfaChallenge {
        user_id,
        email: email.to_string(),
        enrollment_required,
        context,
        previous_session_id,
        created_at: Utc::now(),
      })
      .await?;

    let mut methods = Vec::new();
    if !enrollment_required {
      if totp_enabled {
        methods.push("totp".to_string());
        methods.push("recovery_code".to_string());
      }
      if has_passkeys {
        methods.push("webauthn".to_string());
      }
    }

    Ok(MfaLoginDecision::RequireChallenge(MfaLoginChallenge {
      challenge_token: token,
      methods,
      enrollment_required,
    }))
  }

  /// Read a pending MFA challenge without consuming it (used when starting a
  /// WebAuthn second-factor ceremony bound to an existing MFA pre-auth token).
  #[instrument(skip(self, challenge_token))]
  pub async fn peek_pending_challenge(&self, challenge_token: &str) -> Result<PendingMfaChallenge, MfaError> {
    let (_token_hash, pending) = self.load_pending_challenge(challenge_token).await?;
    if pending.enrollment_required {
      return Err(MfaError::EnrollmentRequired);
    }
    Ok(pending)
  }

  /// Atomically consume a pending MFA challenge after an external factor (such
  /// as WebAuthn/Passkey assertion) has verified `expected_user_id`.
  #[instrument(skip(self, challenge_token), fields(expected_user_id = %expected_user_id, method))]
  pub async fn consume_pending_challenge_for_verified_factor(
    &self,
    challenge_token: &str,
    expected_user_id: Uuid,
    method: &'static str,
  ) -> Result<VerifiedMfaLogin, MfaError> {
    let (token_hash, pending) = self.load_pending_challenge(challenge_token).await?;
    if pending.enrollment_required {
      return Err(MfaError::EnrollmentRequired);
    }
    if pending.user_id != expected_user_id {
      return Err(MfaError::ChallengeExpired);
    }
    self.consume_pending_challenge(&token_hash, pending.user_id).await;
    Ok(VerifiedMfaLogin {
      challenge: pending,
      method,
    })
  }

  /// Verify a 6-digit TOTP code or single-use recovery code against a pending
  /// MFA pre-auth challenge token and consume the challenge on success.
  #[instrument(skip(self, challenge_token, code))]
  pub async fn verify_login_challenge(&self, challenge_token: &str, code: &str) -> Result<VerifiedMfaLogin, MfaError> {
    let (token_hash, pending) = self.load_pending_challenge(challenge_token).await?;
    if pending.enrollment_required {
      return Err(MfaError::EnrollmentRequired);
    }

    let Some(record) = self.store.get_totp(pending.user_id).await? else {
      return Err(MfaError::NotEnabled);
    };
    if !record.enabled {
      return Err(MfaError::NotEnabled);
    }

    let now = Utc::now();
    match self
      .verify_user_second_factor(pending.user_id, &record.secret, code, now)
      .await
    {
      Ok(method) => {
        self.consume_pending_challenge(&token_hash, pending.user_id).await;
        if method == "totp" {
          let _ = self.store.touch_totp_last_used(pending.user_id, now).await;
        }
        Ok(VerifiedMfaLogin {
          challenge: pending,
          method,
        })
      }
      Err(err) => {
        if matches!(err, MfaError::InvalidCode | MfaError::CodeReplayed) {
          self.record_failed_attempt(&token_hash, pending.user_id).await?;
        }
        Err(err)
      }
    }
  }

  /// Begin forced TOTP enrollment using a valid `enrollment_required` pre-auth
  /// challenge token (before any session cookie has been issued).
  #[instrument(skip(self, challenge_token, issuer))]
  pub async fn begin_challenge_enrollment(
    &self,
    challenge_token: &str,
    issuer: &str,
  ) -> Result<TotpEnrollmentSetup, MfaError> {
    let (_token_hash, pending) = self.load_pending_challenge(challenge_token).await?;
    if !pending.enrollment_required {
      return Err(MfaError::AlreadyEnabled);
    }
    self
      .begin_totp_enrollment(pending.user_id, &pending.email, issuer)
      .await
  }

  /// Confirm forced TOTP enrollment using a valid `enrollment_required` pre-auth
  /// challenge token, consuming the challenge and returning recovery codes.
  #[instrument(skip(self, challenge_token, code))]
  pub async fn confirm_challenge_enrollment(
    &self,
    challenge_token: &str,
    code: &str,
  ) -> Result<EnrolledMfaLogin, MfaError> {
    let (token_hash, pending) = self.load_pending_challenge(challenge_token).await?;
    if !pending.enrollment_required {
      return Err(MfaError::AlreadyEnabled);
    }

    match self.confirm_totp_enrollment(pending.user_id, code).await {
      Ok(recovery_codes) => {
        self.consume_pending_challenge(&token_hash, pending.user_id).await;
        Ok(EnrolledMfaLogin {
          challenge: pending,
          recovery_codes,
        })
      }
      Err(err) => {
        if matches!(err, MfaError::InvalidCode | MfaError::CodeReplayed) {
          self.record_failed_attempt(&token_hash, pending.user_id).await?;
        }
        Err(err)
      }
    }
  }

  /// Clear any active pending MFA challenge tracked for `user_id`.
  pub async fn clear_pending_challenges_for_user(&self, user_id: Uuid) {
    let user_key = pending_mfa_user_key(user_id);
    if let Ok(Some(token_hash)) = self.redis.get_string(&user_key).await {
      let _ = self.redis.delete_key(&pending_mfa_challenge_key(&token_hash)).await;
      let _ = self.redis.delete_key(&pending_mfa_attempts_key(&token_hash)).await;
    }
    let _ = self.redis.delete_key(&user_key).await;
  }

  async fn issue_pending_challenge(&self, pending: PendingMfaChallenge) -> Result<String, MfaError> {
    // Supersede any earlier pending challenge for the same user so each user has
    // at most one active pre-auth token and suspension cleanup is O(1).
    self.clear_pending_challenges_for_user(pending.user_id).await;

    let mut raw = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut raw);
    let token = URL_SAFE_NO_PAD.encode(raw);
    let token_hash = sha256_hex(&token);

    let payload = serde_json::to_string(&pending).map_err(|e| MfaError::Storage(e.to_string()))?;
    self
      .redis
      .set_string(
        &pending_mfa_challenge_key(&token_hash),
        &payload,
        Some(PENDING_MFA_TTL_SECONDS),
      )
      .await
      .map_err(|e| MfaError::Storage(format!("failed to persist MFA challenge: {e}")))?;
    self
      .redis
      .set_string(
        &pending_mfa_user_key(pending.user_id),
        &token_hash,
        Some(PENDING_MFA_TTL_SECONDS),
      )
      .await
      .map_err(|e| MfaError::Storage(format!("failed to index MFA challenge: {e}")))?;

    Ok(token)
  }

  async fn load_pending_challenge(&self, challenge_token: &str) -> Result<(String, PendingMfaChallenge), MfaError> {
    let trimmed = challenge_token.trim();
    if trimmed.is_empty() {
      return Err(MfaError::ChallengeExpired);
    }
    let token_hash = sha256_hex(trimmed);
    let key = pending_mfa_challenge_key(&token_hash);
    let Some(raw) = self
      .redis
      .get_string(&key)
      .await
      .map_err(|e| MfaError::Storage(format!("failed to read MFA challenge: {e}")))?
    else {
      return Err(MfaError::ChallengeExpired);
    };
    let pending: PendingMfaChallenge = serde_json::from_str(&raw).map_err(|_| MfaError::ChallengeExpired)?;
    Ok((token_hash, pending))
  }

  async fn consume_pending_challenge(&self, token_hash: &str, user_id: Uuid) {
    let _ = self.redis.delete_key(&pending_mfa_challenge_key(token_hash)).await;
    let _ = self.redis.delete_key(&pending_mfa_attempts_key(token_hash)).await;
    let _ = self.redis.delete_key(&pending_mfa_user_key(user_id)).await;
  }

  async fn record_failed_attempt(&self, token_hash: &str, user_id: Uuid) -> Result<(), MfaError> {
    let attempts_key = pending_mfa_attempts_key(token_hash);
    let count = self
      .redis
      .increase(&attempts_key, 1)
      .await
      .map_err(|e| MfaError::Storage(format!("failed to track MFA attempts: {e}")))?;
    let _ = self.redis.expire_key(&attempts_key, PENDING_MFA_TTL_SECONDS).await;
    if count as u64 >= PENDING_MFA_MAX_ATTEMPTS {
      warn!(%user_id, attempts = count, "invalidating pending MFA challenge after max failed attempts");
      self.consume_pending_challenge(token_hash, user_id).await;
      return Err(MfaError::TooManyAttempts);
    }
    Ok(())
  }

  async fn verify_user_second_factor(
    &self,
    user_id: Uuid,
    secret: &[u8],
    raw_code: &str,
    now: DateTime<Utc>,
  ) -> Result<&'static str, MfaError> {
    let trimmed = raw_code.trim();
    if trimmed.is_empty() {
      return Err(MfaError::InvalidCode);
    }

    // 6-digit numeric input is verified as a TOTP code with replay guard.
    let digits_only: String = trimmed.chars().filter(|c| !c.is_whitespace() && *c != '-').collect();
    if digits_only.len() == TOTP_DIGITS as usize && digits_only.bytes().all(|b| b.is_ascii_digit()) {
      let step = verify_totp_code(secret, &digits_only, now.timestamp())?;
      self.claim_totp_step(user_id, step).await?;
      return Ok("totp");
    }

    // Otherwise check single-use recovery codes (case-insensitive, hyphen-tolerant).
    let normalized = normalize_recovery_code(trimmed);
    if normalized.len() < 8 {
      return Err(MfaError::InvalidCode);
    }
    let code_hash = hash_recovery_code(user_id, &normalized);
    if self.store.consume_recovery_code(user_id, &code_hash, now).await? {
      return Ok("recovery_code");
    }

    Err(MfaError::InvalidCode)
  }

  async fn claim_totp_step(&self, user_id: Uuid, step: i64) -> Result<(), MfaError> {
    let key = totp_replay_key(user_id, step);
    let claimed = self
      .redis
      .setnx_string(&key, "1", Some(TOTP_REPLAY_TTL_SECONDS))
      .await
      .map_err(|e| MfaError::Storage(format!("TOTP replay guard unavailable: {e}")))?;
    if !claimed {
      return Err(MfaError::CodeReplayed);
    }
    Ok(())
  }
}

// ─── RFC 6238 TOTP & Base32 helpers ──────────────────────────────────────────

fn normalize_issuer(raw: &str) -> String {
  let cleaned: String = raw
    .trim()
    .chars()
    .filter(|c| *c != ':' && !c.is_control())
    .take(64)
    .collect();
  if cleaned.is_empty() {
    "Myoxus".to_string()
  } else {
    cleaned
  }
}

fn percent_encode_uri_component(input: &str) -> String {
  let mut out = String::with_capacity(input.len());
  for byte in input.bytes() {
    match byte {
      b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(byte as char),
      _ => {
        const HEX: &[u8; 16] = b"0123456789ABCDEF";
        out.push('%');
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
      }
    }
  }
  out
}

/// Build an RFC-compliant `otpauth://totp/` provisioning URI suitable for QR encoding.
pub fn build_otpauth_uri(issuer: &str, account_email: &str, secret_base32: &str) -> String {
  let enc_issuer = percent_encode_uri_component(issuer);
  let enc_account = percent_encode_uri_component(account_email.trim());
  format!(
    "otpauth://totp/{enc_issuer}:{enc_account}?secret={secret_base32}&issuer={enc_issuer}&algorithm=SHA1&digits={TOTP_DIGITS}&period={TOTP_PERIOD_SECONDS}"
  )
}

/// Encode bytes as uppercase unpadded RFC 4648 Base32.
pub fn base32_encode(data: &[u8]) -> String {
  const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
  let mut out = String::with_capacity((data.len() * 8).div_ceil(5));
  let mut buffer: u32 = 0;
  let mut bits_left: u32 = 0;
  for &byte in data {
    buffer = (buffer << 8) | u32::from(byte);
    bits_left += 8;
    while bits_left >= 5 {
      bits_left -= 5;
      let idx = ((buffer >> bits_left) & 0x1f) as usize;
      out.push(ALPHABET[idx] as char);
    }
  }
  if bits_left > 0 {
    let idx = ((buffer << (5 - bits_left)) & 0x1f) as usize;
    out.push(ALPHABET[idx] as char);
  }
  out
}

/// Compute a 6-digit RFC 4226 / RFC 6238 HMAC-SHA1 TOTP code for a given time step.
pub fn compute_totp_for_step(secret: &[u8], step: i64) -> String {
  let counter = (step as u64).to_be_bytes();
  let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, secret);
  let tag = hmac::sign(&key, &counter);
  let digest = tag.as_ref();
  let offset = (digest[digest.len() - 1] & 0x0f) as usize;
  let binary = ((u32::from(digest[offset]) & 0x7f) << 24)
    | (u32::from(digest[offset + 1]) << 16)
    | (u32::from(digest[offset + 2]) << 8)
    | u32::from(digest[offset + 3]);
  let modulo = 10u32.pow(TOTP_DIGITS);
  format!("{:0width$}", binary % modulo, width = TOTP_DIGITS as usize)
}

/// Compute the 6-digit TOTP code for `unix_timestamp` seconds.
pub fn compute_totp_at(secret: &[u8], unix_timestamp: i64) -> String {
  let step = unix_timestamp.div_euclid(TOTP_PERIOD_SECONDS as i64);
  compute_totp_for_step(secret, step)
}

/// Verify a 6-digit TOTP code against `secret` within `±TOTP_SKEW_STEPS`.
/// Returns the exact matched time step so the caller can enforce replay defense.
pub fn verify_totp_code(secret: &[u8], raw_code: &str, unix_timestamp: i64) -> Result<i64, MfaError> {
  let code: String = raw_code
    .trim()
    .chars()
    .filter(|c| !c.is_whitespace() && *c != '-')
    .collect();
  if code.len() != TOTP_DIGITS as usize || !code.bytes().all(|b| b.is_ascii_digit()) {
    return Err(MfaError::InvalidCode);
  }

  let current_step = unix_timestamp.div_euclid(TOTP_PERIOD_SECONDS as i64);
  let mut matched_step = None;
  for delta in -TOTP_SKEW_STEPS..=TOTP_SKEW_STEPS {
    let candidate_step = current_step + delta;
    if candidate_step < 0 {
      continue;
    }
    let expected = compute_totp_for_step(secret, candidate_step);
    if constant_time::verify_slices_are_equal(expected.as_bytes(), code.as_bytes()).is_ok() {
      matched_step = Some(candidate_step);
    }
  }
  matched_step.ok_or(MfaError::InvalidCode)
}

// ─── Recovery code helpers ───────────────────────────────────────────────────

fn sha256_hex(input: &str) -> String {
  hex::encode(Sha256::digest(input.as_bytes()))
}

fn normalize_recovery_code(raw: &str) -> String {
  raw
    .chars()
    .filter(|c| c.is_ascii_alphanumeric())
    .map(|c| c.to_ascii_uppercase())
    .collect()
}

/// Domain-separated, per-user salted SHA-256 hash of a normalized recovery code.
pub fn hash_recovery_code(user_id: Uuid, normalized_code: &str) -> String {
  let mut hasher = Sha256::new();
  hasher.update(b"myoxus-mfa-recovery-v1:");
  hasher.update(user_id.as_bytes());
  hasher.update(b":");
  hasher.update(normalized_code.as_bytes());
  hex::encode(hasher.finalize())
}

fn generate_one_recovery_code() -> String {
  let mut bytes = [0u8; 12];
  rand::rngs::OsRng.fill_bytes(&mut bytes);
  let chars: Vec<char> = bytes
    .iter()
    .map(|b| RECOVERY_ALPHABET[(*b as usize) % RECOVERY_ALPHABET.len()] as char)
    .collect();
  format!(
    "{}-{}-{}",
    chars[0..4].iter().collect::<String>(),
    chars[4..8].iter().collect::<String>(),
    chars[8..12].iter().collect::<String>()
  )
}

fn generate_recovery_codes(user_id: Uuid) -> (Vec<String>, Vec<String>) {
  let mut codes = Vec::with_capacity(RECOVERY_CODE_COUNT);
  let mut hashes = Vec::with_capacity(RECOVERY_CODE_COUNT);
  for _ in 0..RECOVERY_CODE_COUNT {
    let code = generate_one_recovery_code();
    let hash = hash_recovery_code(user_id, &normalize_recovery_code(&code));
    codes.push(code);
    hashes.push(hash);
  }
  (codes, hashes)
}

// ─── In-memory store for unit & test harnesses ───────────────────────────────

type RecoveryCodeEntry = (String, Option<DateTime<Utc>>);

#[derive(Default)]
struct InMemoryMfaState {
  totp: HashMap<Uuid, MfaTotpRecord>,
  recovery_codes: HashMap<Uuid, Vec<RecoveryCodeEntry>>,
}

/// In-memory [`MfaStore`] implementation for unit tests and in-memory API harnesses.
#[derive(Default)]
pub struct InMemoryMfaStore {
  state: RwLock<InMemoryMfaState>,
}

impl InMemoryMfaStore {
  pub fn new() -> Self {
    Self::default()
  }
}

#[async_trait]
impl MfaStore for InMemoryMfaStore {
  async fn get_totp(&self, user_id: Uuid) -> Result<Option<MfaTotpRecord>, MfaError> {
    Ok(self.state.read().await.totp.get(&user_id).cloned())
  }

  async fn upsert_pending_totp(&self, user_id: Uuid, secret: &[u8], now: DateTime<Utc>) -> Result<(), MfaError> {
    let mut guard = self.state.write().await;
    guard.totp.insert(
      user_id,
      MfaTotpRecord {
        user_id,
        secret: secret.to_vec(),
        enabled: false,
        enrolled_at: now,
        confirmed_at: None,
        last_used_at: None,
      },
    );
    Ok(())
  }

  async fn confirm_totp_with_recovery_codes(
    &self,
    user_id: Uuid,
    code_hashes: &[String],
    now: DateTime<Utc>,
  ) -> Result<(), MfaError> {
    let mut guard = self.state.write().await;
    let Some(rec) = guard.totp.get_mut(&user_id) else {
      return Err(MfaError::EnrollmentNotPending);
    };
    rec.enabled = true;
    rec.confirmed_at = Some(now);
    rec.last_used_at = Some(now);
    guard
      .recovery_codes
      .insert(user_id, code_hashes.iter().map(|h| (h.clone(), None)).collect());
    Ok(())
  }

  async fn replace_recovery_codes(
    &self,
    user_id: Uuid,
    code_hashes: &[String],
    _now: DateTime<Utc>,
  ) -> Result<(), MfaError> {
    let mut guard = self.state.write().await;
    guard
      .recovery_codes
      .insert(user_id, code_hashes.iter().map(|h| (h.clone(), None)).collect());
    Ok(())
  }

  async fn touch_totp_last_used(&self, user_id: Uuid, now: DateTime<Utc>) -> Result<(), MfaError> {
    let mut guard = self.state.write().await;
    if let Some(rec) = guard.totp.get_mut(&user_id) {
      rec.last_used_at = Some(now);
    }
    Ok(())
  }

  async fn count_unused_recovery_codes(&self, user_id: Uuid) -> Result<usize, MfaError> {
    let guard = self.state.read().await;
    Ok(
      guard
        .recovery_codes
        .get(&user_id)
        .map_or(0, |codes| codes.iter().filter(|(_, used)| used.is_none()).count()),
    )
  }

  async fn consume_recovery_code(&self, user_id: Uuid, code_hash: &str, now: DateTime<Utc>) -> Result<bool, MfaError> {
    let mut guard = self.state.write().await;
    let Some(codes) = guard.recovery_codes.get_mut(&user_id) else {
      return Ok(false);
    };
    for (stored_hash, used_at) in codes.iter_mut() {
      if used_at.is_none()
        && constant_time::verify_slices_are_equal(stored_hash.as_bytes(), code_hash.as_bytes()).is_ok()
      {
        *used_at = Some(now);
        return Ok(true);
      }
    }
    Ok(false)
  }

  async fn delete_user_mfa(&self, user_id: Uuid) -> Result<bool, MfaError> {
    let mut guard = self.state.write().await;
    let removed = guard.totp.remove(&user_id).is_some();
    guard.recovery_codes.remove(&user_id);
    Ok(removed)
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::ports::PortResult;

  #[derive(Default)]
  struct StubRedis {
    kv: RwLock<HashMap<String, String>>,
  }

  #[async_trait]
  impl RedisPort for StubRedis {
    async fn get_string(&self, key: &str) -> PortResult<Option<String>> {
      Ok(self.kv.read().await.get(key).cloned())
    }
    async fn set_string(&self, key: &str, value: &str, _ttl: Option<u64>) -> PortResult<()> {
      self.kv.write().await.insert(key.to_string(), value.to_string());
      Ok(())
    }
    async fn delete_key(&self, key: &str) -> PortResult<()> {
      self.kv.write().await.remove(key);
      Ok(())
    }
    async fn setnx_string(&self, key: &str, value: &str, _ttl: Option<u64>) -> PortResult<bool> {
      let mut guard = self.kv.write().await;
      if guard.contains_key(key) {
        return Ok(false);
      }
      guard.insert(key.to_string(), value.to_string());
      Ok(true)
    }
    async fn increase(&self, key: &str, count: i64) -> PortResult<i64> {
      let mut guard = self.kv.write().await;
      let next = guard.get(key).and_then(|v| v.parse::<i64>().ok()).unwrap_or(0) + count;
      guard.insert(key.to_string(), next.to_string());
      Ok(next)
    }
    async fn expire_key(&self, key: &str, _ttl: u64) -> PortResult<bool> {
      Ok(self.kv.read().await.contains_key(key))
    }
  }

  #[test]
  fn rfc6238_sha1_test_vectors_match() {
    // RFC 6238 Appendix B ASCII seed "12345678901234567890" (last 6 digits of the 8-digit vectors).
    let secret = b"12345678901234567890";
    assert_eq!(compute_totp_at(secret, 59), "287082");
    assert_eq!(compute_totp_at(secret, 1_111_111_109), "081804");
    assert_eq!(compute_totp_at(secret, 1_111_111_111), "050471");
    assert_eq!(compute_totp_at(secret, 1_234_567_890), "005924");
    assert_eq!(compute_totp_at(secret, 2_000_000_000), "279037");
    assert_eq!(base32_encode(secret), "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
  }

  #[tokio::test]
  async fn enrollment_replay_defense_recovery_codes_and_policy_enforcement() {
    let store = Arc::new(InMemoryMfaStore::new());
    let redis: Arc<dyn RedisPort> = Arc::new(StubRedis::default());
    let svc = MfaService::new(store.clone(), redis);
    let user_id = Uuid::new_v4();

    // Policy off by default -> immediate session allowed
    let default_policy = MfaPolicy::default();
    let decision = svc
      .evaluate_password_login(
        user_id,
        "alice@example.test",
        true,
        true,
        &default_policy,
        SessionContext::default(),
        None,
      )
      .await
      .unwrap();
    assert_eq!(decision, MfaLoginDecision::AllowImmediateSession);

    // Admin policy enabled -> forces enrollment challenge before session
    let admin_policy = MfaPolicy {
      require_for_admins: true,
      require_for_local_users: false,
      issuer: "Myoxus Corp".to_string(),
    };
    let decision = svc
      .evaluate_password_login(
        user_id,
        "alice@example.test",
        true,
        true,
        &admin_policy,
        SessionContext::default(),
        None,
      )
      .await
      .unwrap();
    let MfaLoginDecision::RequireChallenge(challenge) = decision else {
      panic!("expected forced enrollment challenge");
    };
    assert!(challenge.enrollment_required);
    assert!(challenge.methods.is_empty());

    // Cannot bypass enrollment via verify_login_challenge
    assert!(matches!(
      svc.verify_login_challenge(&challenge.challenge_token, "123456").await,
      Err(MfaError::EnrollmentRequired)
    ));

    // Complete forced enrollment via challenge token
    let setup = svc
      .begin_challenge_enrollment(&challenge.challenge_token, &admin_policy.issuer)
      .await
      .unwrap();
    assert!(
      setup
        .otpauth_uri
        .starts_with("otpauth://totp/Myoxus%20Corp:alice%40example.test?")
    );
    let stored = store.get_totp(user_id).await.unwrap().unwrap();
    let code = compute_totp_at(&stored.secret, Utc::now().timestamp());
    let enrolled = svc
      .confirm_challenge_enrollment(&challenge.challenge_token, &code)
      .await
      .unwrap();
    assert_eq!(enrolled.recovery_codes.len(), RECOVERY_CODE_COUNT);

    // Next password login requires MFA verification (not enrollment)
    let decision2 = svc
      .evaluate_password_login(
        user_id,
        "alice@example.test",
        true,
        true,
        &default_policy,
        SessionContext::default(),
        None,
      )
      .await
      .unwrap();
    let MfaLoginDecision::RequireChallenge(challenge2) = decision2 else {
      panic!("expected MFA verification challenge");
    };
    assert!(!challenge2.enrollment_required);

    // Replaying the exact same TOTP code within the same 30s time step is rejected
    assert!(matches!(
      svc.verify_login_challenge(&challenge2.challenge_token, &code).await,
      Err(MfaError::CodeReplayed)
    ));

    // Single-use recovery code succeeds once and fails on reuse
    let recovery = enrolled.recovery_codes[0].clone();
    let verified = svc
      .verify_login_challenge(&challenge2.challenge_token, &recovery)
      .await
      .unwrap();
    assert_eq!(verified.method, "recovery_code");

    let status = svc.get_status(user_id, true, true, &default_policy).await.unwrap();
    assert!(status.totp_enabled);
    assert_eq!(status.recovery_codes_remaining, RECOVERY_CODE_COUNT - 1);

    // Reusing the spent recovery code fails
    let MfaLoginDecision::RequireChallenge(challenge3) = svc
      .evaluate_password_login(
        user_id,
        "alice@example.test",
        true,
        true,
        &default_policy,
        SessionContext::default(),
        None,
      )
      .await
      .unwrap()
    else {
      panic!("expected challenge");
    };
    assert!(matches!(
      svc.verify_login_challenge(&challenge3.challenge_token, &recovery).await,
      Err(MfaError::InvalidCode)
    ));

    // Reset removes TOTP + pending challenges
    assert!(svc.reset_user_mfa(user_id).await.unwrap());
    assert!(matches!(
      svc
        .verify_login_challenge(&challenge3.challenge_token, &enrolled.recovery_codes[1])
        .await,
      Err(MfaError::ChallengeExpired)
    ));
  }
}
