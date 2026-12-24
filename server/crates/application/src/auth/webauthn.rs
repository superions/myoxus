// SPDX-License-Identifier: AGPL-3.0-or-later
//! Passkeys / WebAuthn (FIDO2) registration, authentication, and credential
//! lifecycle service.
//!
//! Hexagonal & security boundaries:
//! - Pure-Rust W3C WebAuthn Level 2/3 verification built on the workspace's
//!   already-locked `ciborium` CBOR decoder and `aws-lc-rs` cryptography
//!   (ES256 P-256, EdDSA Ed25519, RS256 RSA-PKCS1-SHA256) with zero OpenSSL.
//! - Reuses `Arc<dyn RedisPort>` directly for short-TTL single-use registration
//!   and authentication challenges (zero redundant `WebAuthnChallengeStore`).
//! - Binds Relying Party ID (`rp.id`) and expected `origin` strictly to the
//!   configured `server.origin` — never trusting caller-supplied `Host` or
//!   `Origin` headers.
//! - Enforces User Presence (`UP`), User Verification (`UV`) for passwordless
//!   sign-in, cryptographic signature verification over
//!   `authenticatorData || SHA-256(clientDataJSON)`, and sign-count rollback
//!   rejection per W3C WebAuthn §7.2.

use std::collections::HashMap;
use std::io::Cursor;
use std::sync::Arc;

use async_trait::async_trait;
use aws_lc_rs::{constant_time, signature};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Utc};
use ciborium::Value as CborValue;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use tokio::sync::RwLock;
use tracing::{instrument, warn};
use url::Url;
use uuid::Uuid;

use crate::ports::RedisPort;

/// Challenge lifetime in Redis (5 minutes).
pub const WEBAUTHN_CHALLENGE_TTL_SECONDS: u64 = 300;
/// Timeout advertised in WebAuthn browser options (milliseconds).
pub const WEBAUTHN_TIMEOUT_MS: u64 = WEBAUTHN_CHALLENGE_TTL_SECONDS * 1000;
/// Maximum allowed credential label length in UTF-8 characters.
pub const MAX_PASSKEY_LABEL_LEN: usize = 100;
/// Maximum passkeys allowed per account to prevent unbounded storage growth.
pub const MAX_PASSKEYS_PER_USER: usize = 32;

/// COSE algorithm identifier for ECDSA w/ SHA-256 on P-256.
pub const COSE_ALG_ES256: i64 = -7;
/// COSE algorithm identifier for EdDSA (Ed25519).
pub const COSE_ALG_EDDSA: i64 = -8;
/// COSE algorithm identifier for RSASSA-PKCS1-v1_5 w/ SHA-256.
pub const COSE_ALG_RS256: i64 = -257;

/// Authenticator data flag bit: User Present (UP).
const AUTH_DATA_FLAG_UP: u8 = 0x01;
/// Authenticator data flag bit: User Verified (UV).
const AUTH_DATA_FLAG_UV: u8 = 0x04;
/// Authenticator data flag bit: Attested Credential Data included (AT).
const AUTH_DATA_FLAG_AT: u8 = 0x40;

/// Redis key holding a single-use WebAuthn registration or authentication challenge.
pub fn webauthn_challenge_key(challenge_id: &str) -> String {
  format!("auth:webauthn:challenge:{challenge_id}")
}

/// Redis key indexing a user's active WebAuthn challenge IDs so account
/// suspension or deletion immediately invalidates in-flight challenges.
pub fn webauthn_user_challenge_key(user_id: Uuid) -> String {
  format!("auth:webauthn:user:{user_id}")
}

/// Stored WebAuthn credential row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebAuthnCredentialRecord {
  pub id: Uuid,
  pub user_id: Uuid,
  pub credential_id: Vec<u8>,
  pub public_key_cose: Vec<u8>,
  pub sign_count: u32,
  pub aaguid: Option<String>,
  pub transports: Vec<String>,
  pub label: String,
  pub created_at: DateTime<Utc>,
  pub last_used_at: Option<DateTime<Utc>>,
}

/// Non-sensitive passkey metadata exposed to GraphQL / UI clients.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebAuthnCredentialSummary {
  pub id: Uuid,
  pub label: String,
  pub aaguid: Option<String>,
  pub transports: Vec<String>,
  pub created_at: DateTime<Utc>,
  pub last_used_at: Option<DateTime<Utc>>,
}

impl From<WebAuthnCredentialRecord> for WebAuthnCredentialSummary {
  fn from(record: WebAuthnCredentialRecord) -> Self {
    Self {
      id: record.id,
      label: record.label,
      aaguid: record.aaguid,
      transports: record.transports,
      created_at: record.created_at,
      last_used_at: record.last_used_at,
    }
  }
}

/// Input payload for persisting a newly registered WebAuthn credential.
#[derive(Debug, Clone)]
pub struct NewWebAuthnCredential {
  pub user_id: Uuid,
  pub credential_id: Vec<u8>,
  pub public_key_cose: Vec<u8>,
  pub sign_count: u32,
  pub aaguid: Option<String>,
  pub transports: Vec<String>,
  pub label: String,
}

/// Relying Party descriptor returned in registration options.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WebAuthnRelyingParty {
  pub id: String,
  pub name: String,
}

/// User handle descriptor returned in registration options.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WebAuthnUserEntity {
  /// Base64URL-encoded 16-byte user UUID handle.
  pub id: String,
  pub name: String,
  pub display_name: String,
}

/// Public-key credential parameter entry (`{ type: "public-key", alg }`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WebAuthnPubKeyCredParam {
  #[serde(rename = "type")]
  pub cred_type: String,
  pub alg: i64,
}

/// Credential descriptor for `excludeCredentials` / `allowCredentials`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WebAuthnCredentialDescriptor {
  #[serde(rename = "type")]
  pub cred_type: String,
  /// Base64URL-encoded raw credential ID bytes.
  pub id: String,
  #[serde(skip_serializing_if = "Vec::is_empty", default)]
  pub transports: Vec<String>,
}

/// Authenticator selection criteria advertised during registration.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WebAuthnAuthenticatorSelection {
  pub resident_key: String,
  pub user_verification: String,
}

/// Server response for `POST /api/auth/webauthn/register/begin`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WebAuthnRegistrationBeginResponse {
  pub challenge_id: String,
  pub challenge: String,
  pub rp: WebAuthnRelyingParty,
  pub user: WebAuthnUserEntity,
  pub pub_key_cred_params: Vec<WebAuthnPubKeyCredParam>,
  pub timeout: u64,
  pub attestation: String,
  pub exclude_credentials: Vec<WebAuthnCredentialDescriptor>,
  pub authenticator_selection: WebAuthnAuthenticatorSelection,
}

/// Server response for `POST /api/auth/webauthn/authenticate/begin`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WebAuthnAuthenticationBeginResponse {
  pub challenge_id: String,
  pub challenge: String,
  pub rp_id: String,
  pub timeout: u64,
  pub user_verification: String,
  pub allow_credentials: Vec<WebAuthnCredentialDescriptor>,
}

/// Input payload for `finish_registration`.
#[derive(Debug, Clone)]
pub struct WebAuthnRegistrationFinishInput {
  pub challenge_id: String,
  pub client_data_json_b64: String,
  pub attestation_object_b64: String,
  pub label: Option<String>,
  pub transports: Vec<String>,
}

/// Input payload for `finish_authentication`.
#[derive(Debug, Clone)]
pub struct WebAuthnAuthenticationFinishInput {
  pub challenge_id: String,
  pub credential_id_b64: String,
  pub client_data_json_b64: String,
  pub authenticator_data_b64: String,
  pub signature_b64: String,
  pub user_handle_b64: Option<String>,
}

/// Verified authentication result returned by `finish_authentication`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedWebAuthnAuthentication {
  pub user_id: Uuid,
  pub credential_record_id: Uuid,
  pub user_verified: bool,
  pub mfa_challenge_token: Option<String>,
}

/// Application error for Passkey / WebAuthn operations.
#[derive(Debug, Error)]
pub enum WebAuthnError {
  #[error("WebAuthn challenge is missing, expired, or already used")]
  ChallengeExpired,
  #[error("invalid WebAuthn origin or relying party configuration: {0}")]
  OriginMismatch(String),
  #[error("invalid WebAuthn payload: {0}")]
  InvalidPayload(String),
  #[error("WebAuthn cryptographic signature verification failed")]
  InvalidSignature,
  #[error("WebAuthn user verification is required for passwordless sign-in")]
  UserVerificationRequired,
  #[error("WebAuthn authenticator sign-count rollback detected")]
  SignCountRollback,
  #[error("WebAuthn credential is already registered")]
  CredentialAlreadyExists,
  #[error("WebAuthn credential not found")]
  CredentialNotFound,
  #[error("maximum number of passkeys ({MAX_PASSKEYS_PER_USER}) reached")]
  CredentialLimitReached,
  #[error("invalid passkey label: {0}")]
  InvalidLabel(String),
  #[error("WebAuthn storage error: {0}")]
  Storage(String),
}

/// Persistence port for `user_webauthn_credentials`.
#[async_trait]
pub trait WebAuthnCredentialStore: Send + Sync {
  async fn list_for_user(&self, user_id: Uuid) -> Result<Vec<WebAuthnCredentialRecord>, WebAuthnError>;
  async fn count_for_user(&self, user_id: Uuid) -> Result<usize, WebAuthnError>;
  async fn get_by_credential_id(&self, credential_id: &[u8])
  -> Result<Option<WebAuthnCredentialRecord>, WebAuthnError>;
  async fn create_credential(
    &self,
    input: NewWebAuthnCredential,
    now: DateTime<Utc>,
  ) -> Result<WebAuthnCredentialRecord, WebAuthnError>;
  /// Atomically updates `sign_count` and `last_used_at` while defending against
  /// concurrent replay / rollback races. Returns `Ok(false)` if the stored
  /// `sign_count` advanced concurrently past `new_sign_count`.
  async fn record_usage(
    &self,
    id: Uuid,
    expected_previous_sign_count: u32,
    new_sign_count: u32,
    now: DateTime<Utc>,
  ) -> Result<bool, WebAuthnError>;
  async fn rename_for_user(
    &self,
    user_id: Uuid,
    id: Uuid,
    label: &str,
  ) -> Result<Option<WebAuthnCredentialRecord>, WebAuthnError>;
  async fn delete_for_user(&self, user_id: Uuid, id: Uuid) -> Result<bool, WebAuthnError>;
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum StoredWebAuthnChallenge {
  Registration {
    user_id: Uuid,
    challenge_b64: String,
    expected_origin: String,
    expected_rp_id: String,
  },
  Authentication {
    expected_user_id: Option<Uuid>,
    require_user_verification: bool,
    mfa_challenge_token: Option<String>,
    challenge_b64: String,
    expected_origin: String,
    expected_rp_id: String,
  },
}

/// Authoritative Passkey / WebAuthn application service.
pub struct WebAuthnService {
  store: Arc<dyn WebAuthnCredentialStore>,
  redis: Arc<dyn RedisPort>,
}

impl WebAuthnService {
  pub fn new(store: Arc<dyn WebAuthnCredentialStore>, redis: Arc<dyn RedisPort>) -> Self {
    Self { store, redis }
  }

  /// List all registered passkeys for `user_id`.
  #[instrument(skip(self), fields(user_id = %user_id))]
  pub async fn list_credentials(&self, user_id: Uuid) -> Result<Vec<WebAuthnCredentialSummary>, WebAuthnError> {
    let records = self.store.list_for_user(user_id).await?;
    Ok(records.into_iter().map(WebAuthnCredentialSummary::from).collect())
  }

  /// Check whether `user_id` has at least one registered passkey.
  #[instrument(skip(self), fields(user_id = %user_id))]
  pub async fn has_credentials(&self, user_id: Uuid) -> Result<bool, WebAuthnError> {
    Ok(self.store.count_for_user(user_id).await? > 0)
  }

  /// Rename a passkey owned by `user_id`.
  #[instrument(skip(self), fields(user_id = %user_id, credential_id = %id))]
  pub async fn rename_credential(
    &self,
    user_id: Uuid,
    id: Uuid,
    raw_label: &str,
  ) -> Result<WebAuthnCredentialSummary, WebAuthnError> {
    let label = validate_label(raw_label)?;
    let updated = self
      .store
      .rename_for_user(user_id, id, &label)
      .await?
      .ok_or(WebAuthnError::CredentialNotFound)?;
    Ok(WebAuthnCredentialSummary::from(updated))
  }

  /// Delete a passkey owned by `user_id`.
  #[instrument(skip(self), fields(user_id = %user_id, credential_id = %id))]
  pub async fn delete_credential(&self, user_id: Uuid, id: Uuid) -> Result<(), WebAuthnError> {
    let deleted = self.store.delete_for_user(user_id, id).await?;
    if !deleted {
      return Err(WebAuthnError::CredentialNotFound);
    }
    Ok(())
  }

  /// Begin WebAuthn registration for an authenticated user.
  #[instrument(skip(self, email, display_name, server_origin, rp_name), fields(user_id = %user_id))]
  pub async fn begin_registration(
    &self,
    user_id: Uuid,
    email: &str,
    display_name: Option<&str>,
    server_origin: &str,
    rp_name: &str,
  ) -> Result<WebAuthnRegistrationBeginResponse, WebAuthnError> {
    let (expected_origin, expected_rp_id) = derive_origin_and_rp_id(server_origin)?;
    let existing = self.store.list_for_user(user_id).await?;
    if existing.len() >= MAX_PASSKEYS_PER_USER {
      return Err(WebAuthnError::CredentialLimitReached);
    }

    let challenge_id = random_token_b64url(24);
    let challenge_b64 = random_token_b64url(32);

    let stored = StoredWebAuthnChallenge::Registration {
      user_id,
      challenge_b64: challenge_b64.clone(),
      expected_origin,
      expected_rp_id: expected_rp_id.clone(),
    };
    self.store_challenge(&challenge_id, Some(user_id), &stored).await?;

    let exclude_credentials = existing
      .into_iter()
      .map(|cred| WebAuthnCredentialDescriptor {
        cred_type: "public-key".to_string(),
        id: URL_SAFE_NO_PAD.encode(&cred.credential_id),
        transports: cred.transports,
      })
      .collect();

    let clean_rp_name = {
      let trimmed = rp_name.trim();
      if trimmed.is_empty() {
        "Myoxus".to_string()
      } else {
        trimmed.chars().take(64).collect()
      }
    };
    let clean_display_name = display_name
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .unwrap_or(email)
      .to_string();

    Ok(WebAuthnRegistrationBeginResponse {
      challenge_id,
      challenge: challenge_b64,
      rp: WebAuthnRelyingParty {
        id: expected_rp_id,
        name: clean_rp_name,
      },
      user: WebAuthnUserEntity {
        id: URL_SAFE_NO_PAD.encode(user_id.as_bytes()),
        name: email.to_string(),
        display_name: clean_display_name,
      },
      pub_key_cred_params: vec![
        WebAuthnPubKeyCredParam {
          cred_type: "public-key".to_string(),
          alg: COSE_ALG_ES256,
        },
        WebAuthnPubKeyCredParam {
          cred_type: "public-key".to_string(),
          alg: COSE_ALG_EDDSA,
        },
        WebAuthnPubKeyCredParam {
          cred_type: "public-key".to_string(),
          alg: COSE_ALG_RS256,
        },
      ],
      timeout: WEBAUTHN_TIMEOUT_MS,
      attestation: "none".to_string(),
      exclude_credentials,
      authenticator_selection: WebAuthnAuthenticatorSelection {
        resident_key: "preferred".to_string(),
        user_verification: "preferred".to_string(),
      },
    })
  }

  /// Finish WebAuthn registration: verify single-use challenge, `clientDataJSON`,
  /// `attestationObject` (`authData` + COSE public key), and persist credential.
  #[instrument(skip(self, server_origin, input), fields(user_id = %user_id))]
  pub async fn finish_registration(
    &self,
    user_id: Uuid,
    server_origin: &str,
    input: WebAuthnRegistrationFinishInput,
  ) -> Result<WebAuthnCredentialSummary, WebAuthnError> {
    let (current_origin, current_rp_id) = derive_origin_and_rp_id(server_origin)?;
    let stored = self.consume_challenge(&input.challenge_id).await?;
    let StoredWebAuthnChallenge::Registration {
      user_id: challenge_user_id,
      challenge_b64,
      expected_origin,
      expected_rp_id,
    } = stored
    else {
      return Err(WebAuthnError::ChallengeExpired);
    };

    if challenge_user_id != user_id {
      return Err(WebAuthnError::ChallengeExpired);
    }
    if expected_origin != current_origin || expected_rp_id != current_rp_id {
      return Err(WebAuthnError::OriginMismatch(
        "server origin changed while registration challenge was pending".into(),
      ));
    }

    let client_data_bytes = decode_b64url(&input.client_data_json_b64, "clientDataJSON")?;
    validate_client_data_json(&client_data_bytes, "webauthn.create", &challenge_b64, &expected_origin)?;

    let attestation_bytes = decode_b64url(&input.attestation_object_b64, "attestationObject")?;
    let auth_data_bytes = extract_auth_data_from_attestation(&attestation_bytes)?;
    let parsed = parse_registration_auth_data(&auth_data_bytes, &expected_rp_id)?;

    // Validate the COSE key parses cleanly into a supported algorithm right now
    // so unusable keys can never be persisted.
    let _ = parse_cose_public_key(&parsed.public_key_cose)?;

    if self.store.count_for_user(user_id).await? >= MAX_PASSKEYS_PER_USER {
      return Err(WebAuthnError::CredentialLimitReached);
    }

    let label = match input.label.as_deref() {
      Some(raw) if !raw.trim().is_empty() => validate_label(raw)?,
      _ => default_passkey_label(parsed.aaguid.as_deref()),
    };
    let transports = sanitize_transports(&input.transports);

    let created = self
      .store
      .create_credential(
        NewWebAuthnCredential {
          user_id,
          credential_id: parsed.credential_id,
          public_key_cose: parsed.public_key_cose,
          sign_count: parsed.sign_count,
          aaguid: parsed.aaguid,
          transports,
          label,
        },
        Utc::now(),
      )
      .await?;

    Ok(WebAuthnCredentialSummary::from(created))
  }

  /// Begin WebAuthn authentication — either passwordless (`mfa_challenge_token`
  /// is `None`, requiring `UV`) or as an MFA second factor (`mfa_challenge_token`
  /// is `Some(...)`, bound to `expected_user_id`).
  #[instrument(skip(self, server_origin, mfa_challenge_token), fields(expected_user_id = ?expected_user_id))]
  pub async fn begin_authentication(
    &self,
    server_origin: &str,
    expected_user_id: Option<Uuid>,
    mfa_challenge_token: Option<String>,
  ) -> Result<WebAuthnAuthenticationBeginResponse, WebAuthnError> {
    let (expected_origin, expected_rp_id) = derive_origin_and_rp_id(server_origin)?;
    let is_mfa_second_factor = mfa_challenge_token.is_some();
    if is_mfa_second_factor && expected_user_id.is_none() {
      return Err(WebAuthnError::ChallengeExpired);
    }

    let allow_credentials = if let Some(uid) = expected_user_id {
      self
        .store
        .list_for_user(uid)
        .await?
        .into_iter()
        .map(|cred| WebAuthnCredentialDescriptor {
          cred_type: "public-key".to_string(),
          id: URL_SAFE_NO_PAD.encode(&cred.credential_id),
          transports: cred.transports,
        })
        .collect()
    } else {
      Vec::new()
    };

    if is_mfa_second_factor && allow_credentials.is_empty() {
      return Err(WebAuthnError::CredentialNotFound);
    }

    let challenge_id = random_token_b64url(24);
    let challenge_b64 = random_token_b64url(32);
    let require_user_verification = !is_mfa_second_factor;

    let stored = StoredWebAuthnChallenge::Authentication {
      expected_user_id,
      require_user_verification,
      mfa_challenge_token,
      challenge_b64: challenge_b64.clone(),
      expected_origin,
      expected_rp_id: expected_rp_id.clone(),
    };
    self.store_challenge(&challenge_id, expected_user_id, &stored).await?;

    Ok(WebAuthnAuthenticationBeginResponse {
      challenge_id,
      challenge: challenge_b64,
      rp_id: expected_rp_id,
      timeout: WEBAUTHN_TIMEOUT_MS,
      user_verification: if require_user_verification {
        "required".to_string()
      } else {
        "preferred".to_string()
      },
      allow_credentials,
    })
  }

  /// Finish WebAuthn authentication: consume single-use challenge, verify
  /// `clientDataJSON`, `authenticatorData` (`rpIdHash`, `UP`, `UV`), COSE
  /// signature over `authenticatorData || SHA-256(clientDataJSON)`, and
  /// monotonic sign counter.
  #[instrument(skip(self, server_origin, input))]
  pub async fn finish_authentication(
    &self,
    server_origin: &str,
    input: WebAuthnAuthenticationFinishInput,
  ) -> Result<VerifiedWebAuthnAuthentication, WebAuthnError> {
    let (current_origin, current_rp_id) = derive_origin_and_rp_id(server_origin)?;
    let stored = self.consume_challenge(&input.challenge_id).await?;
    let StoredWebAuthnChallenge::Authentication {
      expected_user_id,
      require_user_verification,
      mfa_challenge_token,
      challenge_b64,
      expected_origin,
      expected_rp_id,
    } = stored
    else {
      return Err(WebAuthnError::ChallengeExpired);
    };

    if expected_origin != current_origin || expected_rp_id != current_rp_id {
      return Err(WebAuthnError::OriginMismatch(
        "server origin changed while authentication challenge was pending".into(),
      ));
    }

    let credential_id = decode_b64url(&input.credential_id_b64, "credentialId")?;
    let client_data_bytes = decode_b64url(&input.client_data_json_b64, "clientDataJSON")?;
    let auth_data_bytes = decode_b64url(&input.authenticator_data_b64, "authenticatorData")?;
    let signature_bytes = decode_b64url(&input.signature_b64, "signature")?;

    validate_client_data_json(&client_data_bytes, "webauthn.get", &challenge_b64, &expected_origin)?;

    let auth_data = parse_assertion_auth_data(&auth_data_bytes, &expected_rp_id)?;
    if require_user_verification && !auth_data.user_verified {
      return Err(WebAuthnError::UserVerificationRequired);
    }

    let credential = self
      .store
      .get_by_credential_id(&credential_id)
      .await?
      .ok_or(WebAuthnError::CredentialNotFound)?;

    if let Some(expected_uid) = expected_user_id
      && credential.user_id != expected_uid
    {
      return Err(WebAuthnError::CredentialNotFound);
    }

    if let Some(user_handle_b64) = input.user_handle_b64.as_deref()
      && !user_handle_b64.trim().is_empty()
    {
      let handle_bytes = decode_b64url(user_handle_b64, "userHandle")?;
      if handle_bytes.as_slice() != credential.user_id.as_bytes() {
        return Err(WebAuthnError::InvalidPayload(
          "authenticator userHandle does not match credential owner".into(),
        ));
      }
    }

    let client_data_hash = Sha256::digest(&client_data_bytes);
    let mut signed_data = Vec::with_capacity(auth_data_bytes.len() + client_data_hash.len());
    signed_data.extend_from_slice(&auth_data_bytes);
    signed_data.extend_from_slice(&client_data_hash);

    let cose_key = parse_cose_public_key(&credential.public_key_cose)?;
    verify_cose_signature(&cose_key, &signed_data, &signature_bytes)?;

    // W3C WebAuthn §7.2 step 21: detect cloned / rolled-back authenticators.
    // Synced passkeys legitimately emit 0 on every assertion (both stored == 0 and new == 0).
    if (credential.sign_count > 0 || auth_data.sign_count > 0) && auth_data.sign_count <= credential.sign_count {
      warn!(
        user_id = %credential.user_id,
        credential_record_id = %credential.id,
        stored_sign_count = credential.sign_count,
        received_sign_count = auth_data.sign_count,
        "rejected WebAuthn assertion with non-advancing sign_count"
      );
      return Err(WebAuthnError::SignCountRollback);
    }

    let updated = self
      .store
      .record_usage(credential.id, credential.sign_count, auth_data.sign_count, Utc::now())
      .await?;
    if !updated {
      return Err(WebAuthnError::SignCountRollback);
    }

    Ok(VerifiedWebAuthnAuthentication {
      user_id: credential.user_id,
      credential_record_id: credential.id,
      user_verified: auth_data.user_verified,
      mfa_challenge_token,
    })
  }

  /// Clear any active WebAuthn challenge indexed for `user_id`.
  pub async fn clear_pending_challenges_for_user(&self, user_id: Uuid) {
    clear_pending_webauthn_challenges_in_redis(self.redis.as_ref(), user_id).await;
  }

  async fn store_challenge(
    &self,
    challenge_id: &str,
    user_id: Option<Uuid>,
    payload: &StoredWebAuthnChallenge,
  ) -> Result<(), WebAuthnError> {
    if let Some(uid) = user_id {
      self.clear_pending_challenges_for_user(uid).await;
    }
    let json = serde_json::to_string(payload).map_err(|e| WebAuthnError::Storage(e.to_string()))?;
    self
      .redis
      .set_string(
        &webauthn_challenge_key(challenge_id),
        &json,
        Some(WEBAUTHN_CHALLENGE_TTL_SECONDS),
      )
      .await
      .map_err(|e| WebAuthnError::Storage(format!("failed to persist WebAuthn challenge: {e}")))?;
    if let Some(uid) = user_id {
      self
        .redis
        .set_string(
          &webauthn_user_challenge_key(uid),
          challenge_id,
          Some(WEBAUTHN_CHALLENGE_TTL_SECONDS),
        )
        .await
        .map_err(|e| WebAuthnError::Storage(format!("failed to index WebAuthn challenge: {e}")))?;
    }
    Ok(())
  }

  async fn consume_challenge(&self, challenge_id: &str) -> Result<StoredWebAuthnChallenge, WebAuthnError> {
    let trimmed = challenge_id.trim();
    if trimmed.is_empty() {
      return Err(WebAuthnError::ChallengeExpired);
    }
    let key = webauthn_challenge_key(trimmed);
    let Some(raw) = self
      .redis
      .get_string(&key)
      .await
      .map_err(|e| WebAuthnError::Storage(format!("failed to read WebAuthn challenge: {e}")))?
    else {
      return Err(WebAuthnError::ChallengeExpired);
    };
    // Delete immediately so replayed finish requests always fail closed, even if
    // subsequent payload validation fails.
    let _ = self.redis.delete_key(&key).await;

    let parsed: StoredWebAuthnChallenge = serde_json::from_str(&raw).map_err(|_| WebAuthnError::ChallengeExpired)?;
    let indexed_user = match &parsed {
      StoredWebAuthnChallenge::Registration { user_id, .. } => Some(*user_id),
      StoredWebAuthnChallenge::Authentication { expected_user_id, .. } => *expected_user_id,
    };
    if let Some(uid) = indexed_user {
      let _ = self.redis.delete_key(&webauthn_user_challenge_key(uid)).await;
    }
    Ok(parsed)
  }
}

/// Shared Redis cleanup helper invoked from `AuthService::finish_global_session_revoke`
/// whenever a user is suspended, deleted, or has all sessions revoked.
pub(crate) async fn clear_pending_webauthn_challenges_in_redis(redis: &dyn RedisPort, user_id: Uuid) {
  let user_key = webauthn_user_challenge_key(user_id);
  if let Ok(Some(challenge_id)) = redis.get_string(&user_key).await {
    let _ = redis.delete_key(&webauthn_challenge_key(&challenge_id)).await;
  }
  let _ = redis.delete_key(&user_key).await;
}

// ─── Origin / RP-ID & clientDataJSON validation ──────────────────────────────

/// Derive canonical expected `(origin, rp_id)` strictly from `server.origin`.
///
/// Enforces `https` for non-localhost deployments and allows `http` strictly
/// for loopback hosts (`localhost`, `127.0.0.1`, `[::1]`) used in local dev/CI.
pub fn derive_origin_and_rp_id(server_origin: &str) -> Result<(String, String), WebAuthnError> {
  let trimmed = server_origin.trim().trim_end_matches('/');
  let parsed = Url::parse(trimmed).map_err(|e| WebAuthnError::OriginMismatch(format!("invalid server.origin: {e}")))?;

  let scheme = parsed.scheme();
  let host = parsed
    .host_str()
    .ok_or_else(|| WebAuthnError::OriginMismatch("server.origin missing host".into()))?;
  let is_loopback = matches!(host, "localhost" | "127.0.0.1" | "::1" | "[::1]");
  if scheme != "https" && !(scheme == "http" && is_loopback) {
    return Err(WebAuthnError::OriginMismatch(
      "WebAuthn requires an https server.origin (or http on localhost)".into(),
    ));
  }

  let rp_id = host.trim_start_matches('[').trim_end_matches(']').to_ascii_lowercase();
  let origin = parsed.origin().ascii_serialization();
  if origin == "null" {
    return Err(WebAuthnError::OriginMismatch(
      "opaque server.origin is not allowed".into(),
    ));
  }
  Ok((origin, rp_id))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CollectedClientData {
  #[serde(rename = "type")]
  kind: String,
  challenge: String,
  origin: String,
  #[serde(default)]
  cross_origin: Option<bool>,
}

fn validate_client_data_json(
  client_data_bytes: &[u8],
  expected_type: &str,
  expected_challenge_b64: &str,
  expected_origin: &str,
) -> Result<(), WebAuthnError> {
  let data: CollectedClientData = serde_json::from_slice(client_data_bytes)
    .map_err(|e| WebAuthnError::InvalidPayload(format!("malformed clientDataJSON: {e}")))?;
  if data.kind != expected_type {
    return Err(WebAuthnError::InvalidPayload(format!(
      "unexpected clientDataJSON type: expected {expected_type}"
    )));
  }
  if constant_time::verify_slices_are_equal(data.challenge.as_bytes(), expected_challenge_b64.as_bytes()).is_err() {
    return Err(WebAuthnError::ChallengeExpired);
  }
  if data.origin != expected_origin {
    return Err(WebAuthnError::OriginMismatch(format!(
      "origin '{}' does not match configured server.origin '{}'",
      data.origin, expected_origin
    )));
  }
  if data.cross_origin == Some(true) {
    return Err(WebAuthnError::OriginMismatch(
      "cross-origin WebAuthn ceremonies are not allowed".into(),
    ));
  }
  Ok(())
}

// ─── CBOR Attestation & AuthenticatorData parsing ────────────────────────────

struct ParsedRegistrationAuthData {
  sign_count: u32,
  aaguid: Option<String>,
  credential_id: Vec<u8>,
  public_key_cose: Vec<u8>,
}

struct ParsedAssertionAuthData {
  user_verified: bool,
  sign_count: u32,
}

fn extract_auth_data_from_attestation(attestation_cbor: &[u8]) -> Result<Vec<u8>, WebAuthnError> {
  let value: CborValue = ciborium::from_reader(Cursor::new(attestation_cbor))
    .map_err(|e| WebAuthnError::InvalidPayload(format!("invalid attestationObject CBOR: {e}")))?;
  let CborValue::Map(entries) = value else {
    return Err(WebAuthnError::InvalidPayload(
      "attestationObject must be a CBOR map".into(),
    ));
  };
  for (k, v) in entries {
    if matches!(k, CborValue::Text(ref key) if key == "authData") {
      if let CborValue::Bytes(bytes) = v {
        return Ok(bytes);
      }
      return Err(WebAuthnError::InvalidPayload(
        "attestationObject.authData must be CBOR bytes".into(),
      ));
    }
  }
  Err(WebAuthnError::InvalidPayload(
    "attestationObject missing authData".into(),
  ))
}

fn verify_rp_id_hash(auth_data: &[u8], expected_rp_id: &str) -> Result<(), WebAuthnError> {
  if auth_data.len() < 37 {
    return Err(WebAuthnError::InvalidPayload(
      "authenticatorData shorter than 37 bytes".into(),
    ));
  }
  let expected_hash = Sha256::digest(expected_rp_id.as_bytes());
  if constant_time::verify_slices_are_equal(&auth_data[0..32], expected_hash.as_slice()).is_err() {
    return Err(WebAuthnError::OriginMismatch(
      "authenticatorData rpIdHash does not match server.origin RP ID".into(),
    ));
  }
  Ok(())
}

fn parse_registration_auth_data(
  auth_data: &[u8],
  expected_rp_id: &str,
) -> Result<ParsedRegistrationAuthData, WebAuthnError> {
  verify_rp_id_hash(auth_data, expected_rp_id)?;
  let flags = auth_data[32];
  if flags & AUTH_DATA_FLAG_UP == 0 {
    return Err(WebAuthnError::InvalidPayload(
      "authenticatorData missing User Present (UP) flag".into(),
    ));
  }
  if flags & AUTH_DATA_FLAG_AT == 0 {
    return Err(WebAuthnError::InvalidPayload(
      "registration authenticatorData missing Attested Credential Data (AT) flag".into(),
    ));
  }
  let sign_count = u32::from_be_bytes([auth_data[33], auth_data[34], auth_data[35], auth_data[36]]);

  // Attested credential data: 16-byte AAGUID + 2-byte credIdLen + credId + COSE public key CBOR
  if auth_data.len() < 37 + 18 {
    return Err(WebAuthnError::InvalidPayload(
      "attested credential data truncated".into(),
    ));
  }
  let aaguid_bytes: [u8; 16] = auth_data[37..53]
    .try_into()
    .map_err(|_| WebAuthnError::InvalidPayload("invalid AAGUID length".into()))?;
  let aaguid = if aaguid_bytes.iter().all(|b| *b == 0) {
    None
  } else {
    Some(Uuid::from_bytes(aaguid_bytes).to_string())
  };

  let cred_id_len = u16::from_be_bytes([auth_data[53], auth_data[54]]) as usize;
  if cred_id_len == 0 || cred_id_len > 1023 || auth_data.len() < 55 + cred_id_len {
    return Err(WebAuthnError::InvalidPayload(
      "invalid credential ID length in attested credential data".into(),
    ));
  }
  let credential_id = auth_data[55..55 + cred_id_len].to_vec();
  let cose_slice = &auth_data[55 + cred_id_len..];
  if cose_slice.is_empty() {
    return Err(WebAuthnError::InvalidPayload("missing COSE public key".into()));
  }

  // Decode the first CBOR item (the COSE public key) and re-serialize cleanly so
  // any trailing WebAuthn extension bytes do not pollute `public_key_cose`.
  let mut cursor = Cursor::new(cose_slice);
  let cose_value: CborValue = ciborium::from_reader(&mut cursor)
    .map_err(|e| WebAuthnError::InvalidPayload(format!("invalid COSE public key CBOR: {e}")))?;
  let mut public_key_cose = Vec::new();
  ciborium::into_writer(&cose_value, &mut public_key_cose)
    .map_err(|e| WebAuthnError::InvalidPayload(format!("failed to encode COSE public key: {e}")))?;

  Ok(ParsedRegistrationAuthData {
    sign_count,
    aaguid,
    credential_id,
    public_key_cose,
  })
}

fn parse_assertion_auth_data(auth_data: &[u8], expected_rp_id: &str) -> Result<ParsedAssertionAuthData, WebAuthnError> {
  verify_rp_id_hash(auth_data, expected_rp_id)?;
  let flags = auth_data[32];
  if flags & AUTH_DATA_FLAG_UP == 0 {
    return Err(WebAuthnError::InvalidPayload(
      "assertion authenticatorData missing User Present (UP) flag".into(),
    ));
  }
  let user_verified = flags & AUTH_DATA_FLAG_UV != 0;
  let sign_count = u32::from_be_bytes([auth_data[33], auth_data[34], auth_data[35], auth_data[36]]);
  Ok(ParsedAssertionAuthData {
    user_verified,
    sign_count,
  })
}

// ─── COSE_Key parsing & aws-lc-rs signature verification ─────────────────────

enum CosePublicKey {
  /// Uncompressed SEC1 P-256 point (`0x04 || x[32] || y[32]`).
  Es256([u8; 65]),
  /// Raw 32-byte Ed25519 public key.
  Ed25519([u8; 32]),
  /// DER-encoded PKCS#1 `RSAPublicKey` (`SEQUENCE { INTEGER n, INTEGER e }`).
  Rs256(Vec<u8>),
}

fn cbor_int(val: &CborValue) -> Option<i128> {
  match val {
    CborValue::Integer(i) => Some(i128::from(*i)),
    _ => None,
  }
}

fn parse_cose_public_key(cose_bytes: &[u8]) -> Result<CosePublicKey, WebAuthnError> {
  let value: CborValue = ciborium::from_reader(Cursor::new(cose_bytes))
    .map_err(|e| WebAuthnError::InvalidPayload(format!("invalid COSE_Key CBOR: {e}")))?;
  let CborValue::Map(entries) = value else {
    return Err(WebAuthnError::InvalidPayload("COSE_Key must be a CBOR map".into()));
  };

  let mut kty: Option<i128> = None;
  let mut alg: Option<i128> = None;
  let mut crv: Option<i128> = None;
  let mut p_neg2: Option<Vec<u8>> = None;
  let mut p_neg3: Option<Vec<u8>> = None;

  for (k, v) in entries {
    match cbor_int(&k) {
      Some(1) => kty = cbor_int(&v),
      Some(3) => alg = cbor_int(&v),
      Some(-1) => {
        if let Some(c) = cbor_int(&v) {
          crv = Some(c);
        } else if let CborValue::Bytes(b) = v {
          // For RSA (kty=3), label -1 is modulus `n`.
          p_neg2 = Some(b);
        }
      }
      Some(-2) => {
        if let CborValue::Bytes(b) = v {
          if kty == Some(3) {
            p_neg3 = Some(b);
          } else {
            p_neg2 = Some(b);
          }
        }
      }
      Some(-3) => {
        if let CborValue::Bytes(b) = v {
          p_neg3 = Some(b);
        }
      }
      _ => {}
    }
  }

  match (kty, alg) {
    (Some(2), Some(a)) if a == i128::from(COSE_ALG_ES256) => {
      if crv != Some(1) {
        return Err(WebAuthnError::InvalidPayload(
          "ES256 key must use P-256 curve (crv=1)".into(),
        ));
      }
      let x = p_neg2.ok_or_else(|| WebAuthnError::InvalidPayload("ES256 key missing x".into()))?;
      let y = p_neg3.ok_or_else(|| WebAuthnError::InvalidPayload("ES256 key missing y".into()))?;
      if x.is_empty() || x.len() > 32 || y.is_empty() || y.len() > 32 {
        return Err(WebAuthnError::InvalidPayload("invalid P-256 coordinate length".into()));
      }
      let mut point = [0u8; 65];
      point[0] = 0x04;
      point[1 + (32 - x.len())..33].copy_from_slice(&x);
      point[33 + (32 - y.len())..65].copy_from_slice(&y);
      Ok(CosePublicKey::Es256(point))
    }
    (Some(1), Some(a)) if a == i128::from(COSE_ALG_EDDSA) => {
      if crv != Some(6) {
        return Err(WebAuthnError::InvalidPayload(
          "EdDSA key must use Ed25519 curve (crv=6)".into(),
        ));
      }
      let x = p_neg2.ok_or_else(|| WebAuthnError::InvalidPayload("Ed25519 key missing x".into()))?;
      let key: [u8; 32] = x
        .try_into()
        .map_err(|_| WebAuthnError::InvalidPayload("Ed25519 public key must be 32 bytes".into()))?;
      Ok(CosePublicKey::Ed25519(key))
    }
    (Some(3), Some(a)) if a == i128::from(COSE_ALG_RS256) => {
      // Re-scan map unambiguously for RSA n (-1) and e (-2) regardless of map key order.
      let value: CborValue = ciborium::from_reader(Cursor::new(cose_bytes))
        .map_err(|e| WebAuthnError::InvalidPayload(format!("invalid RSA COSE_Key CBOR: {e}")))?;
      let CborValue::Map(entries) = value else {
        return Err(WebAuthnError::InvalidPayload("COSE_Key must be a CBOR map".into()));
      };
      let mut n: Option<Vec<u8>> = None;
      let mut e: Option<Vec<u8>> = None;
      for (k, v) in entries {
        match (cbor_int(&k), v) {
          (Some(-1), CborValue::Bytes(b)) => n = Some(b),
          (Some(-2), CborValue::Bytes(b)) => e = Some(b),
          _ => {}
        }
      }
      let n = n.ok_or_else(|| WebAuthnError::InvalidPayload("RS256 key missing modulus n".into()))?;
      let e = e.ok_or_else(|| WebAuthnError::InvalidPayload("RS256 key missing exponent e".into()))?;
      if n.len() < 256 || e.is_empty() {
        return Err(WebAuthnError::InvalidPayload(
          "RS256 key must be at least 2048 bits".into(),
        ));
      }
      Ok(CosePublicKey::Rs256(encode_der_rsa_public_key(&n, &e)))
    }
    _ => Err(WebAuthnError::InvalidPayload(
      "unsupported COSE public key type or algorithm (supported: ES256, EdDSA, RS256)".into(),
    )),
  }
}

fn encode_der_len(buf: &mut Vec<u8>, len: usize) {
  if len < 0x80 {
    buf.push(len as u8);
  } else if len <= 0xff {
    buf.push(0x81);
    buf.push(len as u8);
  } else {
    buf.push(0x82);
    buf.push((len >> 8) as u8);
    buf.push((len & 0xff) as u8);
  }
}

fn encode_der_unsigned_int(buf: &mut Vec<u8>, raw: &[u8]) {
  let trimmed = raw
    .iter()
    .position(|b| *b != 0)
    .map_or(&raw[raw.len() - 1..], |idx| &raw[idx..]);
  let needs_zero_prefix = trimmed.first().is_some_and(|b| b & 0x80 != 0);
  buf.push(0x02);
  encode_der_len(buf, trimmed.len() + usize::from(needs_zero_prefix));
  if needs_zero_prefix {
    buf.push(0x00);
  }
  buf.extend_from_slice(trimmed);
}

fn encode_der_rsa_public_key(n: &[u8], e: &[u8]) -> Vec<u8> {
  let mut inner = Vec::with_capacity(n.len() + e.len() + 16);
  encode_der_unsigned_int(&mut inner, n);
  encode_der_unsigned_int(&mut inner, e);
  let mut out = Vec::with_capacity(inner.len() + 6);
  out.push(0x30);
  encode_der_len(&mut out, inner.len());
  out.extend_from_slice(&inner);
  out
}

fn verify_cose_signature(key: &CosePublicKey, message: &[u8], sig: &[u8]) -> Result<(), WebAuthnError> {
  match key {
    CosePublicKey::Es256(point) => {
      let pk = signature::UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_ASN1, point);
      pk.verify(message, sig).map_err(|_| WebAuthnError::InvalidSignature)
    }
    CosePublicKey::Ed25519(raw) => {
      let pk = signature::UnparsedPublicKey::new(&signature::ED25519, raw);
      pk.verify(message, sig).map_err(|_| WebAuthnError::InvalidSignature)
    }
    CosePublicKey::Rs256(der) => {
      let pk = signature::UnparsedPublicKey::new(&signature::RSA_PKCS1_2048_8192_SHA256, der);
      pk.verify(message, sig).map_err(|_| WebAuthnError::InvalidSignature)
    }
  }
}

// ─── General helpers ─────────────────────────────────────────────────────────

fn random_token_b64url(len: usize) -> String {
  let mut bytes = vec![0u8; len];
  rand::rngs::OsRng.fill_bytes(&mut bytes);
  URL_SAFE_NO_PAD.encode(&bytes)
}

fn decode_b64url(raw: &str, field: &str) -> Result<Vec<u8>, WebAuthnError> {
  let trimmed = raw.trim().trim_end_matches('=');
  URL_SAFE_NO_PAD
    .decode(trimmed)
    .map_err(|e| WebAuthnError::InvalidPayload(format!("invalid base64url in {field}: {e}")))
}

fn validate_label(raw: &str) -> Result<String, WebAuthnError> {
  let trimmed = raw.trim();
  if trimmed.is_empty() {
    return Err(WebAuthnError::InvalidLabel("passkey label must not be empty".into()));
  }
  if trimmed.chars().count() > MAX_PASSKEY_LABEL_LEN {
    return Err(WebAuthnError::InvalidLabel(format!(
      "passkey label must be at most {MAX_PASSKEY_LABEL_LEN} characters"
    )));
  }
  if trimmed.chars().any(char::is_control) {
    return Err(WebAuthnError::InvalidLabel(
      "passkey label must not contain control characters".into(),
    ));
  }
  Ok(trimmed.to_string())
}

fn default_passkey_label(aaguid: Option<&str>) -> String {
  match aaguid {
    Some(id) if !id.is_empty() => format!("Passkey ({})", &id[..id.len().min(8)]),
    _ => "Passkey".to_string(),
  }
}

fn sanitize_transports(transports: &[String]) -> Vec<String> {
  const ALLOWED: &[&str] = &["usb", "nfc", "ble", "smart-card", "hybrid", "internal"];
  let mut out = Vec::new();
  for t in transports {
    let lower = t.trim().to_ascii_lowercase();
    if ALLOWED.contains(&lower.as_str()) && !out.contains(&lower) {
      out.push(lower);
    }
  }
  out
}

// ─── In-memory store for unit & in-memory API tests ──────────────────────────

#[derive(Default)]
pub struct InMemoryWebAuthnCredentialStore {
  records: RwLock<HashMap<Uuid, WebAuthnCredentialRecord>>,
}

#[async_trait]
impl WebAuthnCredentialStore for InMemoryWebAuthnCredentialStore {
  async fn list_for_user(&self, user_id: Uuid) -> Result<Vec<WebAuthnCredentialRecord>, WebAuthnError> {
    let guard = self.records.read().await;
    let mut list: Vec<_> = guard.values().filter(|r| r.user_id == user_id).cloned().collect();
    list.sort_by_key(|r| r.created_at);
    Ok(list)
  }

  async fn count_for_user(&self, user_id: Uuid) -> Result<usize, WebAuthnError> {
    let guard = self.records.read().await;
    Ok(guard.values().filter(|r| r.user_id == user_id).count())
  }

  async fn get_by_credential_id(
    &self,
    credential_id: &[u8],
  ) -> Result<Option<WebAuthnCredentialRecord>, WebAuthnError> {
    let guard = self.records.read().await;
    Ok(guard.values().find(|r| r.credential_id == credential_id).cloned())
  }

  async fn create_credential(
    &self,
    input: NewWebAuthnCredential,
    now: DateTime<Utc>,
  ) -> Result<WebAuthnCredentialRecord, WebAuthnError> {
    let mut guard = self.records.write().await;
    if guard.values().any(|r| r.credential_id == input.credential_id) {
      return Err(WebAuthnError::CredentialAlreadyExists);
    }
    let id = Uuid::new_v4();
    let rec = WebAuthnCredentialRecord {
      id,
      user_id: input.user_id,
      credential_id: input.credential_id,
      public_key_cose: input.public_key_cose,
      sign_count: input.sign_count,
      aaguid: input.aaguid,
      transports: input.transports,
      label: input.label,
      created_at: now,
      last_used_at: None,
    };
    guard.insert(id, rec.clone());
    Ok(rec)
  }

  async fn record_usage(
    &self,
    id: Uuid,
    expected_previous_sign_count: u32,
    new_sign_count: u32,
    now: DateTime<Utc>,
  ) -> Result<bool, WebAuthnError> {
    let mut guard = self.records.write().await;
    let Some(rec) = guard.get_mut(&id) else {
      return Ok(false);
    };
    if rec.sign_count != expected_previous_sign_count {
      return Ok(false);
    }
    if (rec.sign_count > 0 || new_sign_count > 0) && new_sign_count <= rec.sign_count {
      return Ok(false);
    }
    rec.sign_count = new_sign_count;
    rec.last_used_at = Some(now);
    Ok(true)
  }

  async fn rename_for_user(
    &self,
    user_id: Uuid,
    id: Uuid,
    label: &str,
  ) -> Result<Option<WebAuthnCredentialRecord>, WebAuthnError> {
    let mut guard = self.records.write().await;
    let Some(rec) = guard.get_mut(&id) else {
      return Ok(None);
    };
    if rec.user_id != user_id {
      return Ok(None);
    }
    rec.label = label.to_string();
    Ok(Some(rec.clone()))
  }

  async fn delete_for_user(&self, user_id: Uuid, id: Uuid) -> Result<bool, WebAuthnError> {
    let mut guard = self.records.write().await;
    if guard.get(&id).is_some_and(|r| r.user_id == user_id) {
      guard.remove(&id);
      return Ok(true);
    }
    Ok(false)
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::ports::PortResult;
  use aws_lc_rs::{
    rand::SystemRandom,
    signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, Ed25519KeyPair, KeyPair},
  };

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

  fn build_es256_cose_key(keypair: &EcdsaKeyPair) -> Vec<u8> {
    let pub_bytes = keypair.public_key().as_ref();
    assert_eq!(pub_bytes.len(), 65);
    assert_eq!(pub_bytes[0], 0x04);
    let x = pub_bytes[1..33].to_vec();
    let y = pub_bytes[33..65].to_vec();
    let map = CborValue::Map(vec![
      (CborValue::Integer(1.into()), CborValue::Integer(2.into())),
      (CborValue::Integer(3.into()), CborValue::Integer(COSE_ALG_ES256.into())),
      (CborValue::Integer((-1).into()), CborValue::Integer(1.into())),
      (CborValue::Integer((-2).into()), CborValue::Bytes(x)),
      (CborValue::Integer((-3).into()), CborValue::Bytes(y)),
    ]);
    let mut out = Vec::new();
    ciborium::into_writer(&map, &mut out).unwrap();
    out
  }

  fn build_ed25519_cose_key(keypair: &Ed25519KeyPair) -> Vec<u8> {
    let pub_bytes = keypair.public_key().as_ref().to_vec();
    let map = CborValue::Map(vec![
      (CborValue::Integer(1.into()), CborValue::Integer(1.into())),
      (CborValue::Integer(3.into()), CborValue::Integer(COSE_ALG_EDDSA.into())),
      (CborValue::Integer((-1).into()), CborValue::Integer(6.into())),
      (CborValue::Integer((-2).into()), CborValue::Bytes(pub_bytes)),
    ]);
    let mut out = Vec::new();
    ciborium::into_writer(&map, &mut out).unwrap();
    out
  }

  fn build_attestation_object(rp_id: &str, sign_count: u32, cred_id: &[u8], cose_key: &[u8]) -> Vec<u8> {
    let mut auth_data = Vec::new();
    auth_data.extend_from_slice(&Sha256::digest(rp_id.as_bytes()));
    auth_data.push(AUTH_DATA_FLAG_UP | AUTH_DATA_FLAG_UV | AUTH_DATA_FLAG_AT);
    auth_data.extend_from_slice(&sign_count.to_be_bytes());
    auth_data.extend_from_slice(&[0u8; 16]); // AAGUID
    auth_data.extend_from_slice(&(cred_id.len() as u16).to_be_bytes());
    auth_data.extend_from_slice(cred_id);
    auth_data.extend_from_slice(cose_key);

    let att = CborValue::Map(vec![
      (CborValue::Text("fmt".into()), CborValue::Text("none".into())),
      (CborValue::Text("attStmt".into()), CborValue::Map(vec![])),
      (CborValue::Text("authData".into()), CborValue::Bytes(auth_data)),
    ]);
    let mut out = Vec::new();
    ciborium::into_writer(&att, &mut out).unwrap();
    out
  }

  #[test]
  fn derive_origin_enforces_https_except_loopback() {
    assert_eq!(
      derive_origin_and_rp_id("https://docs.example.org/").unwrap(),
      ("https://docs.example.org".to_string(), "docs.example.org".to_string())
    );
    assert_eq!(
      derive_origin_and_rp_id("http://localhost:3010").unwrap(),
      ("http://localhost:3010".to_string(), "localhost".to_string())
    );
    assert!(derive_origin_and_rp_id("http://docs.example.org").is_err());
  }

  #[tokio::test]
  async fn es256_and_ed25519_register_authenticate_and_reject_rollback() {
    let store = Arc::new(InMemoryWebAuthnCredentialStore::default());
    let redis = Arc::new(StubRedis::default());
    let svc = WebAuthnService::new(store, redis);
    let user_id = Uuid::new_v4();
    let origin = "https://myoxus.example.test";
    let rng = SystemRandom::new();

    // 1. Register ES256 passkey with initial sign_count = 5
    let begin = svc
      .begin_registration(user_id, "alice@example.test", Some("Alice"), origin, "Myoxus")
      .await
      .unwrap();
    let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng).unwrap();
    let keypair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, pkcs8.as_ref()).unwrap();
    let cred_id = b"es256-cred-1".to_vec();
    let att_obj = build_attestation_object("myoxus.example.test", 5, &cred_id, &build_es256_cose_key(&keypair));
    let client_data = serde_json::json!({
      "type": "webauthn.create",
      "challenge": begin.challenge,
      "origin": origin,
    })
    .to_string();

    let registered = svc
      .finish_registration(
        user_id,
        origin,
        WebAuthnRegistrationFinishInput {
          challenge_id: begin.challenge_id,
          client_data_json_b64: URL_SAFE_NO_PAD.encode(client_data.as_bytes()),
          attestation_object_b64: URL_SAFE_NO_PAD.encode(&att_obj),
          label: Some("YubiKey 5".into()),
          transports: vec!["usb".into(), "nfc".into()],
        },
      )
      .await
      .unwrap();
    assert_eq!(registered.label, "YubiKey 5");

    // 2. Authenticate passwordless with advancing sign_count = 6
    let auth_begin = svc.begin_authentication(origin, Some(user_id), None).await.unwrap();
    let auth_client_data = serde_json::json!({
      "type": "webauthn.get",
      "challenge": auth_begin.challenge,
      "origin": origin,
    })
    .to_string();
    let mut auth_data = Vec::new();
    auth_data.extend_from_slice(&Sha256::digest(b"myoxus.example.test"));
    auth_data.push(AUTH_DATA_FLAG_UP | AUTH_DATA_FLAG_UV);
    auth_data.extend_from_slice(&6u32.to_be_bytes());
    let mut signed = auth_data.clone();
    signed.extend_from_slice(&Sha256::digest(auth_client_data.as_bytes()));
    let sig = keypair.sign(&rng, &signed).unwrap();

    let verified = svc
      .finish_authentication(
        origin,
        WebAuthnAuthenticationFinishInput {
          challenge_id: auth_begin.challenge_id,
          credential_id_b64: URL_SAFE_NO_PAD.encode(&cred_id),
          client_data_json_b64: URL_SAFE_NO_PAD.encode(auth_client_data.as_bytes()),
          authenticator_data_b64: URL_SAFE_NO_PAD.encode(&auth_data),
          signature_b64: URL_SAFE_NO_PAD.encode(sig.as_ref()),
          user_handle_b64: Some(URL_SAFE_NO_PAD.encode(user_id.as_bytes())),
        },
      )
      .await
      .unwrap();
    assert_eq!(verified.user_id, user_id);
    assert!(verified.user_verified);

    // 3. Reject sign_count rollback (6 -> 6)
    let auth_begin2 = svc.begin_authentication(origin, Some(user_id), None).await.unwrap();
    let auth_client_data2 = serde_json::json!({
      "type": "webauthn.get",
      "challenge": auth_begin2.challenge,
      "origin": origin,
    })
    .to_string();
    let mut signed2 = auth_data.clone();
    signed2.extend_from_slice(&Sha256::digest(auth_client_data2.as_bytes()));
    let sig2 = keypair.sign(&rng, &signed2).unwrap();
    let err = svc
      .finish_authentication(
        origin,
        WebAuthnAuthenticationFinishInput {
          challenge_id: auth_begin2.challenge_id,
          credential_id_b64: URL_SAFE_NO_PAD.encode(&cred_id),
          client_data_json_b64: URL_SAFE_NO_PAD.encode(auth_client_data2.as_bytes()),
          authenticator_data_b64: URL_SAFE_NO_PAD.encode(&auth_data),
          signature_b64: URL_SAFE_NO_PAD.encode(sig2.as_ref()),
          user_handle_b64: None,
        },
      )
      .await
      .unwrap_err();
    assert!(matches!(err, WebAuthnError::SignCountRollback));

    // 4. Register & authenticate Ed25519 synced passkey (sign_count 0 -> 0 allowed)
    let ed_begin = svc
      .begin_registration(user_id, "alice@example.test", None, origin, "Myoxus")
      .await
      .unwrap();
    let ed_pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
    let ed_kp = Ed25519KeyPair::from_pkcs8(ed_pkcs8.as_ref()).unwrap();
    let ed_cred_id = b"ed25519-cred-1".to_vec();
    let ed_att = build_attestation_object("myoxus.example.test", 0, &ed_cred_id, &build_ed25519_cose_key(&ed_kp));
    let ed_client_data = serde_json::json!({
      "type": "webauthn.create",
      "challenge": ed_begin.challenge,
      "origin": origin,
    })
    .to_string();
    svc
      .finish_registration(
        user_id,
        origin,
        WebAuthnRegistrationFinishInput {
          challenge_id: ed_begin.challenge_id,
          client_data_json_b64: URL_SAFE_NO_PAD.encode(ed_client_data.as_bytes()),
          attestation_object_b64: URL_SAFE_NO_PAD.encode(&ed_att),
          label: Some("iCloud Passkey".into()),
          transports: vec!["internal".into(), "hybrid".into()],
        },
      )
      .await
      .unwrap();

    let ed_auth_begin = svc.begin_authentication(origin, None, None).await.unwrap();
    let ed_auth_cd = serde_json::json!({
      "type": "webauthn.get",
      "challenge": ed_auth_begin.challenge,
      "origin": origin,
    })
    .to_string();
    let mut ed_ad = Vec::new();
    ed_ad.extend_from_slice(&Sha256::digest(b"myoxus.example.test"));
    ed_ad.push(AUTH_DATA_FLAG_UP | AUTH_DATA_FLAG_UV);
    ed_ad.extend_from_slice(&0u32.to_be_bytes());
    let mut ed_signed = ed_ad.clone();
    ed_signed.extend_from_slice(&Sha256::digest(ed_auth_cd.as_bytes()));
    let ed_sig = ed_kp.sign(&ed_signed);
    let ed_verified = svc
      .finish_authentication(
        origin,
        WebAuthnAuthenticationFinishInput {
          challenge_id: ed_auth_begin.challenge_id,
          credential_id_b64: URL_SAFE_NO_PAD.encode(&ed_cred_id),
          client_data_json_b64: URL_SAFE_NO_PAD.encode(ed_auth_cd.as_bytes()),
          authenticator_data_b64: URL_SAFE_NO_PAD.encode(&ed_ad),
          signature_b64: URL_SAFE_NO_PAD.encode(ed_sig.as_ref()),
          user_handle_b64: None,
        },
      )
      .await
      .unwrap();
    assert_eq!(ed_verified.user_id, user_id);
  }
}
