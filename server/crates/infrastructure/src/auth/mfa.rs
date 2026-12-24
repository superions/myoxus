// SPDX-License-Identifier: AGPL-3.0-or-later
//! PostgreSQL persistence adapter for local TOTP MFA (`user_mfa_totp` and
//! `user_mfa_recovery_codes`).
//!
//! Seals and unseals TOTP secrets at rest exclusively through the canonical
//! `crate::crypto::{encrypt, decrypt}` owner using `crypto.private_key`.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sqlx::{PgPool, Row};
use tracing::instrument;
use uuid::Uuid;

use myoxus_application::auth::mfa::{MfaError, MfaStore, MfaTotpRecord};

use crate::crypto;

/// SQLx implementation of [`MfaStore`] backed by PostgreSQL + AES-256-GCM sealing.
#[derive(Clone)]
pub struct SqlxMfaStore {
  pool: PgPool,
  private_key: String,
}

impl SqlxMfaStore {
  pub fn new(pool: PgPool, private_key: impl Into<String>) -> Self {
    Self {
      pool,
      private_key: private_key.into(),
    }
  }

  fn map_db_err(err: sqlx::Error) -> MfaError {
    MfaError::Storage(err.to_string())
  }
}

#[async_trait]
impl MfaStore for SqlxMfaStore {
  #[instrument(skip(self), fields(user_id = %user_id))]
  async fn get_totp(&self, user_id: Uuid) -> Result<Option<MfaTotpRecord>, MfaError> {
    let row = sqlx::query(
      r#"
      SELECT user_id, encrypted_secret, enabled, enrolled_at, confirmed_at, last_used_at
      FROM user_mfa_totp
      WHERE user_id = $1
      "#,
    )
    .bind(user_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    let Some(row) = row else {
      return Ok(None);
    };

    let ciphertext: Vec<u8> = row.get("encrypted_secret");
    let secret = crypto::decrypt(&self.private_key, &ciphertext)
      .map_err(|e| MfaError::Storage(format!("failed to unseal TOTP secret: {e}")))?;

    Ok(Some(MfaTotpRecord {
      user_id: row.get("user_id"),
      secret,
      enabled: row.get("enabled"),
      enrolled_at: row.get("enrolled_at"),
      confirmed_at: row.get("confirmed_at"),
      last_used_at: row.get("last_used_at"),
    }))
  }

  #[instrument(skip(self, secret), fields(user_id = %user_id))]
  async fn upsert_pending_totp(&self, user_id: Uuid, secret: &[u8], now: DateTime<Utc>) -> Result<(), MfaError> {
    let ciphertext = crypto::encrypt(&self.private_key, secret)
      .map_err(|e| MfaError::Storage(format!("failed to seal TOTP secret: {e}")))?;

    sqlx::query(
      r#"
      INSERT INTO user_mfa_totp (user_id, encrypted_secret, enabled, enrolled_at, confirmed_at, last_used_at, updated_at)
      VALUES ($1, $2, FALSE, $3, NULL, NULL, $3)
      ON CONFLICT (user_id) DO UPDATE
      SET encrypted_secret = EXCLUDED.encrypted_secret,
          enabled = FALSE,
          enrolled_at = EXCLUDED.enrolled_at,
          confirmed_at = NULL,
          last_used_at = NULL,
          updated_at = EXCLUDED.updated_at
      WHERE user_mfa_totp.enabled = FALSE
      "#,
    )
    .bind(user_id)
    .bind(ciphertext)
    .bind(now)
    .execute(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    Ok(())
  }

  #[instrument(skip(self, code_hashes), fields(user_id = %user_id))]
  async fn confirm_totp_with_recovery_codes(
    &self,
    user_id: Uuid,
    code_hashes: &[String],
    now: DateTime<Utc>,
  ) -> Result<(), MfaError> {
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;

    let updated = sqlx::query(
      r#"
      UPDATE user_mfa_totp
      SET enabled = TRUE,
          confirmed_at = $2,
          last_used_at = $2,
          updated_at = $2
      WHERE user_id = $1 AND enabled = FALSE
      "#,
    )
    .bind(user_id)
    .bind(now)
    .execute(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;

    if updated.rows_affected() != 1 {
      return Err(MfaError::EnrollmentNotPending);
    }

    sqlx::query("DELETE FROM user_mfa_recovery_codes WHERE user_id = $1")
      .bind(user_id)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;

    for hash in code_hashes {
      sqlx::query(
        r#"
        INSERT INTO user_mfa_recovery_codes (user_id, code_hash, created_at)
        VALUES ($1, $2, $3)
        "#,
      )
      .bind(user_id)
      .bind(hash)
      .bind(now)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
    }

    tx.commit().await.map_err(Self::map_db_err)?;
    Ok(())
  }

  #[instrument(skip(self, code_hashes), fields(user_id = %user_id))]
  async fn replace_recovery_codes(
    &self,
    user_id: Uuid,
    code_hashes: &[String],
    now: DateTime<Utc>,
  ) -> Result<(), MfaError> {
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;

    let exists: bool =
      sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM user_mfa_totp WHERE user_id = $1 AND enabled = TRUE)")
        .bind(user_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
    if !exists {
      return Err(MfaError::NotEnabled);
    }

    sqlx::query("DELETE FROM user_mfa_recovery_codes WHERE user_id = $1")
      .bind(user_id)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;

    for hash in code_hashes {
      sqlx::query(
        r#"
        INSERT INTO user_mfa_recovery_codes (user_id, code_hash, created_at)
        VALUES ($1, $2, $3)
        "#,
      )
      .bind(user_id)
      .bind(hash)
      .bind(now)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
    }

    tx.commit().await.map_err(Self::map_db_err)?;
    Ok(())
  }

  #[instrument(skip(self), fields(user_id = %user_id))]
  async fn touch_totp_last_used(&self, user_id: Uuid, now: DateTime<Utc>) -> Result<(), MfaError> {
    sqlx::query(
      r#"
      UPDATE user_mfa_totp
      SET last_used_at = $2, updated_at = $2
      WHERE user_id = $1
      "#,
    )
    .bind(user_id)
    .bind(now)
    .execute(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(())
  }

  #[instrument(skip(self), fields(user_id = %user_id))]
  async fn count_unused_recovery_codes(&self, user_id: Uuid) -> Result<usize, MfaError> {
    let count: i64 =
      sqlx::query_scalar("SELECT count(*) FROM user_mfa_recovery_codes WHERE user_id = $1 AND used_at IS NULL")
        .bind(user_id)
        .fetch_one(&self.pool)
        .await
        .map_err(Self::map_db_err)?;
    Ok(count.max(0) as usize)
  }

  #[instrument(skip(self, code_hash), fields(user_id = %user_id))]
  async fn consume_recovery_code(&self, user_id: Uuid, code_hash: &str, now: DateTime<Utc>) -> Result<bool, MfaError> {
    let consumed = sqlx::query_scalar::<_, Uuid>(
      r#"
      UPDATE user_mfa_recovery_codes
      SET used_at = $3
      WHERE id = (
        SELECT id
        FROM user_mfa_recovery_codes
        WHERE user_id = $1 AND code_hash = $2 AND used_at IS NULL
        ORDER BY created_at ASC
        LIMIT 1
        FOR UPDATE SKIP LOCKED
      )
      RETURNING id
      "#,
    )
    .bind(user_id)
    .bind(code_hash)
    .bind(now)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    Ok(consumed.is_some())
  }

  #[instrument(skip(self), fields(user_id = %user_id))]
  async fn delete_user_mfa(&self, user_id: Uuid) -> Result<bool, MfaError> {
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;

    sqlx::query("DELETE FROM user_mfa_recovery_codes WHERE user_id = $1")
      .bind(user_id)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;

    let deleted = sqlx::query("DELETE FROM user_mfa_totp WHERE user_id = $1")
      .bind(user_id)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;

    tx.commit().await.map_err(Self::map_db_err)?;
    Ok(deleted.rows_affected() > 0)
  }
}
