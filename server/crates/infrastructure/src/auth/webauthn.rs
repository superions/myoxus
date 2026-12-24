// SPDX-License-Identifier: AGPL-3.0-or-later
//! PostgreSQL persistence adapter for Passkeys / WebAuthn credentials
//! (`user_webauthn_credentials`).

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sqlx::{PgPool, Row};
use tracing::instrument;
use uuid::Uuid;

use myoxus_application::auth::webauthn::{
  NewWebAuthnCredential, WebAuthnCredentialRecord, WebAuthnCredentialStore, WebAuthnError,
};

/// SQLx implementation of [`WebAuthnCredentialStore`].
#[derive(Clone)]
pub struct SqlxWebAuthnCredentialStore {
  pool: PgPool,
}

impl SqlxWebAuthnCredentialStore {
  pub fn new(pool: PgPool) -> Self {
    Self { pool }
  }

  fn map_db_err(err: sqlx::Error) -> WebAuthnError {
    if let Some(db_err) = err.as_database_error()
      && db_err.code().as_deref() == Some("23505")
    {
      return WebAuthnError::CredentialAlreadyExists;
    }
    WebAuthnError::Storage(err.to_string())
  }

  fn map_row(row: sqlx::postgres::PgRow) -> Result<WebAuthnCredentialRecord, WebAuthnError> {
    let sign_count_i64: i64 = row.get("sign_count");
    let sign_count = u32::try_from(sign_count_i64)
      .map_err(|_| WebAuthnError::Storage(format!("invalid sign_count in database: {sign_count_i64}")))?;
    Ok(WebAuthnCredentialRecord {
      id: row.get("id"),
      user_id: row.get("user_id"),
      credential_id: row.get("credential_id"),
      public_key_cose: row.get("public_key_cose"),
      sign_count,
      aaguid: row.get("aaguid"),
      transports: row.get("transports"),
      label: row.get("label"),
      created_at: row.get("created_at"),
      last_used_at: row.get("last_used_at"),
    })
  }
}

#[async_trait]
impl WebAuthnCredentialStore for SqlxWebAuthnCredentialStore {
  #[instrument(skip(self), fields(user_id = %user_id))]
  async fn list_for_user(&self, user_id: Uuid) -> Result<Vec<WebAuthnCredentialRecord>, WebAuthnError> {
    let rows = sqlx::query(
      r#"
      SELECT id, user_id, credential_id, public_key_cose, sign_count, aaguid, transports, label, created_at, last_used_at
      FROM user_webauthn_credentials
      WHERE user_id = $1
      ORDER BY created_at ASC
      "#,
    )
    .bind(user_id)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    rows.into_iter().map(Self::map_row).collect()
  }

  #[instrument(skip(self), fields(user_id = %user_id))]
  async fn count_for_user(&self, user_id: Uuid) -> Result<usize, WebAuthnError> {
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM user_webauthn_credentials WHERE user_id = $1")
      .bind(user_id)
      .fetch_one(&self.pool)
      .await
      .map_err(Self::map_db_err)?;
    Ok(count.max(0) as usize)
  }

  #[instrument(skip(self, credential_id))]
  async fn get_by_credential_id(
    &self,
    credential_id: &[u8],
  ) -> Result<Option<WebAuthnCredentialRecord>, WebAuthnError> {
    let row = sqlx::query(
      r#"
      SELECT id, user_id, credential_id, public_key_cose, sign_count, aaguid, transports, label, created_at, last_used_at
      FROM user_webauthn_credentials
      WHERE credential_id = $1
      "#,
    )
    .bind(credential_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    row.map(Self::map_row).transpose()
  }

  #[instrument(skip(self, input), fields(user_id = %input.user_id))]
  async fn create_credential(
    &self,
    input: NewWebAuthnCredential,
    now: DateTime<Utc>,
  ) -> Result<WebAuthnCredentialRecord, WebAuthnError> {
    let row = sqlx::query(
      r#"
      INSERT INTO user_webauthn_credentials (
        user_id, credential_id, public_key_cose, sign_count, aaguid, transports, label, created_at
      )
      VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
      RETURNING id, user_id, credential_id, public_key_cose, sign_count, aaguid, transports, label, created_at, last_used_at
      "#,
    )
    .bind(input.user_id)
    .bind(input.credential_id)
    .bind(input.public_key_cose)
    .bind(i64::from(input.sign_count))
    .bind(input.aaguid)
    .bind(input.transports)
    .bind(input.label)
    .bind(now)
    .fetch_one(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    Self::map_row(row)
  }

  #[instrument(skip(self), fields(id = %id, expected_previous_sign_count, new_sign_count))]
  async fn record_usage(
    &self,
    id: Uuid,
    expected_previous_sign_count: u32,
    new_sign_count: u32,
    now: DateTime<Utc>,
  ) -> Result<bool, WebAuthnError> {
    // Enforce optimistic concurrency + monotonic sign_count guard atomically
    // inside PostgreSQL so parallel replays cannot pass simultaneously.
    let updated = sqlx::query(
      r#"
      UPDATE user_webauthn_credentials
      SET sign_count = $3,
          last_used_at = $4
      WHERE id = $1
        AND sign_count = $2
        AND ((sign_count = 0 AND $3 = 0) OR $3 > sign_count)
      "#,
    )
    .bind(id)
    .bind(i64::from(expected_previous_sign_count))
    .bind(i64::from(new_sign_count))
    .bind(now)
    .execute(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    Ok(updated.rows_affected() == 1)
  }

  #[instrument(skip(self, label), fields(user_id = %user_id, id = %id))]
  async fn rename_for_user(
    &self,
    user_id: Uuid,
    id: Uuid,
    label: &str,
  ) -> Result<Option<WebAuthnCredentialRecord>, WebAuthnError> {
    let row = sqlx::query(
      r#"
      UPDATE user_webauthn_credentials
      SET label = $3
      WHERE id = $1 AND user_id = $2
      RETURNING id, user_id, credential_id, public_key_cose, sign_count, aaguid, transports, label, created_at, last_used_at
      "#,
    )
    .bind(id)
    .bind(user_id)
    .bind(label)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    row.map(Self::map_row).transpose()
  }

  #[instrument(skip(self), fields(user_id = %user_id, id = %id))]
  async fn delete_for_user(&self, user_id: Uuid, id: Uuid) -> Result<bool, WebAuthnError> {
    let deleted = sqlx::query("DELETE FROM user_webauthn_credentials WHERE id = $1 AND user_id = $2")
      .bind(id)
      .bind(user_id)
      .execute(&self.pool)
      .await
      .map_err(Self::map_db_err)?;

    Ok(deleted.rows_affected() > 0)
  }
}
