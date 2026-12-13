// SPDX-License-Identifier: AGPL-3.0-or-later
//! [`GitTokenRotationStore`] implementation and rotation transaction helpers.

use sqlx::{PgConnection, PgPool, Row};
use tracing::error;
use uuid::Uuid;

use myoxus_application::git_sync::git_token_rotation::requested_expiry;
use myoxus_application::git_sync::{
  EncryptedGitCredential, GitTokenRotationAdmission, GitTokenRotationConfiguration, GitTokenRotationState,
  GitTokenRotationStatus, GitTokenRotationStore, GitTokenRotationStoreError,
};

use super::SqlxGitSyncStore;
use super::credentials::lock_credential_dependents;
use super::types::{is_https_repository, parse_token_rotation_provider, parse_token_rotation_state};

pub(super) fn scrubbed_rotation_diagnosis(value: &str) -> String {
  value.chars().take(256).collect()
}

pub(super) fn map_token_rotation_row(
  row: sqlx::postgres::PgRow,
) -> Result<GitTokenRotationStatus, GitTokenRotationStoreError> {
  let renew_before_days = row.get::<i32, _>("renew_before_days");
  let requested_lifetime_days = row.get::<i32, _>("requested_lifetime_days");
  Ok(GitTokenRotationStatus {
    profile_id: row.get("profile_id"),
    provider: parse_token_rotation_provider(row.get("provider"))?,
    enabled: row.get("enabled"),
    renew_before_days: u16::try_from(renew_before_days)
      .map_err(|_| GitTokenRotationStoreError::Storage("invalid persisted renew-before interval".into()))?,
    requested_lifetime_days: u16::try_from(requested_lifetime_days)
      .map_err(|_| GitTokenRotationStoreError::Storage("invalid persisted requested lifetime".into()))?,
    state: parse_token_rotation_state(row.get("state"))?,
    latest_attempt_id: row.get("latest_attempt_id"),
    admitted_credential_id: row.get("admitted_credential_id"),
    current_credential_expires_at: row.get("current_credential_expires_at"),
    last_attempt_at: row.get("last_attempt_at"),
    last_success_at: row.get("last_success_at"),
    diagnosis: row.get("diagnosis"),
    created_at: row.get("created_at"),
    updated_at: row.get("updated_at"),
  })
}

pub(super) const TOKEN_ROTATION_STATUS_COLUMNS: &str = r#"
  rotation.profile_id, rotation.provider, rotation.enabled,
  rotation.renew_before_days, rotation.requested_lifetime_days,
  rotation.state, rotation.latest_attempt_id,
  rotation.admitted_credential_id, rotation.last_attempt_at,
  rotation.last_success_at, rotation.diagnosis,
  rotation.created_at, rotation.updated_at,
  credential.expires_at AS current_credential_expires_at
"#;

pub(super) fn map_token_rotation_db_error(error: sqlx::Error) -> GitTokenRotationStoreError {
  error!(error = %error, "token rotation persistence failed");
  GitTokenRotationStoreError::Storage(error.to_string())
}

/// Select one eligible consumer without moving an admitted attempt. The active
/// credential owns the rotation row; profile enabled/access state only chooses
/// which dependent can steward its next attempt. Caller locks the full lineage.
pub(super) async fn rotation_steward_in_transaction(
  tx: &mut PgConnection,
  credential_id: Uuid,
) -> Result<Option<Uuid>, GitTokenRotationStoreError> {
  let old_owner: Uuid = sqlx::query_scalar("SELECT profile_id FROM git_sync_credentials WHERE id = $1 FOR UPDATE")
    .bind(credential_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(map_token_rotation_db_error)?
    .ok_or(GitTokenRotationStoreError::IncompatibleProfile)?;
  let state = sqlx::query_scalar::<_, String>("SELECT state FROM git_token_rotation WHERE profile_id = $1 FOR UPDATE")
    .bind(old_owner)
    .fetch_optional(&mut *tx)
    .await
    .map_err(map_token_rotation_db_error)?;
  if state.as_deref() == Some("Rotating") {
    return Ok(Some(old_owner));
  }
  let eligible: Option<Uuid> = sqlx::query_scalar(
    "SELECT p.id FROM git_sync_profiles p
     JOIN workspaces w ON w.id = p.workspace_id AND w.lifecycle_state = 'active' AND w.deleted_at IS NULL
     JOIN workspace_effective_roles m ON m.workspace_id = w.id AND m.user_id = p.owner_id
     WHERE p.credential_id = $1 AND p.enabled AND p.auth_method = 'HttpsToken'
       AND p.repo_url ~* '^https://'
     ORDER BY CASE WHEN p.id = $2 THEN 0 ELSE 1 END, p.id LIMIT 1",
  )
  .bind(credential_id)
  .bind(old_owner)
  .fetch_optional(&mut *tx)
  .await
  .map_err(map_token_rotation_db_error)?;
  if let Some(next_owner) = eligible
    && next_owner != old_owner
  {
    sqlx::query("UPDATE git_token_rotation SET profile_id = $2, updated_at = now() WHERE profile_id = $1")
      .bind(old_owner)
      .bind(next_owner)
      .execute(&mut *tx)
      .await
      .map_err(map_token_rotation_db_error)?;
    sqlx::query("UPDATE git_sync_credentials SET profile_id = $2 WHERE id = $1 AND profile_id = $3")
      .bind(credential_id)
      .bind(next_owner)
      .bind(old_owner)
      .execute(&mut *tx)
      .await
      .map_err(map_token_rotation_db_error)?;
  }
  Ok(eligible)
}

#[async_trait::async_trait]
impl GitTokenRotationStore for SqlxGitSyncStore {
  async fn configure(
    &self,
    requested_profile_id: Uuid,
    configuration: GitTokenRotationConfiguration,
  ) -> Result<GitTokenRotationStatus, GitTokenRotationStoreError> {
    configuration
      .validate()
      .map_err(|error| GitTokenRotationStoreError::Storage(error.to_string()))?;
    let mut tx = self.pool.begin().await.map_err(map_token_rotation_db_error)?;
    if !lock_credential_dependents(&mut tx, requested_profile_id)
      .await
      .map_err(map_token_rotation_db_error)?
    {
      return Err(GitTokenRotationStoreError::Conflict);
    }
    let active: Option<Uuid> = sqlx::query_scalar("SELECT credential_id FROM git_sync_profiles WHERE id = $1")
      .bind(requested_profile_id)
      .fetch_optional(&mut *tx)
      .await
      .map_err(map_token_rotation_db_error)?
      .ok_or(GitTokenRotationStoreError::NotFound)?;
    let profile_id = if let Some(credential_id) = active {
      if configuration.enabled {
        rotation_steward_in_transaction(&mut tx, credential_id)
          .await?
          .ok_or(GitTokenRotationStoreError::IncompatibleProfile)?
      } else {
        sqlx::query_scalar("SELECT profile_id FROM git_sync_credentials WHERE id = $1")
          .bind(credential_id)
          .fetch_optional(&mut *tx)
          .await
          .map_err(map_token_rotation_db_error)?
          .ok_or(GitTokenRotationStoreError::IncompatibleProfile)?
      }
    } else {
      requested_profile_id
    };
    let profile = sqlx::query(
      "SELECT enabled, repo_url, auth_method, credential_id
       FROM git_sync_profiles WHERE id = $1 FOR UPDATE",
    )
    .bind(profile_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(map_token_rotation_db_error)?
    .ok_or(GitTokenRotationStoreError::NotFound)?;

    let current_state =
      sqlx::query_scalar::<_, String>("SELECT state FROM git_token_rotation WHERE profile_id = $1 FOR UPDATE")
        .bind(profile_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_token_rotation_db_error)?;
    if current_state.as_deref() == Some("Rotating") {
      return Err(GitTokenRotationStoreError::RotationInProgress);
    }

    if configuration.enabled {
      let credential_id = profile
        .get::<Option<Uuid>, _>("credential_id")
        .ok_or(GitTokenRotationStoreError::IncompatibleProfile)?;
      let compatible = profile.get::<bool, _>("enabled")
        && profile.get::<String, _>("auth_method") == "HttpsToken"
        && is_https_repository(&profile.get::<String, _>("repo_url"));
      let expires = sqlx::query_scalar::<_, Option<chrono::DateTime<chrono::Utc>>>(
        "SELECT expires_at FROM git_sync_credentials WHERE id = $1",
      )
      .bind(credential_id)
      .fetch_optional(&mut *tx)
      .await
      .map_err(map_token_rotation_db_error)?
      .flatten();
      if !compatible || expires.is_none() {
        return Err(GitTokenRotationStoreError::IncompatibleProfile);
      }
    }

    sqlx::query(
      r#"
      INSERT INTO git_token_rotation
        (profile_id, provider, enabled, renew_before_days,
         requested_lifetime_days, state)
      VALUES ($1, $2, $3, $4, $5, 'Configured')
      ON CONFLICT (profile_id) DO UPDATE
      SET provider = EXCLUDED.provider,
          enabled = EXCLUDED.enabled,
          renew_before_days = EXCLUDED.renew_before_days,
          requested_lifetime_days = EXCLUDED.requested_lifetime_days,
          state = CASE
            WHEN git_token_rotation.state = 'ManualIntervention'
              THEN 'ManualIntervention'
            ELSE 'Configured'
          END,
          diagnosis = CASE
            WHEN git_token_rotation.state = 'ManualIntervention'
              THEN git_token_rotation.diagnosis
            ELSE NULL
          END,
          updated_at = now()
      "#,
    )
    .bind(profile_id)
    .bind(configuration.provider.to_string())
    .bind(configuration.enabled)
    .bind(i32::from(configuration.renew_before_days))
    .bind(i32::from(configuration.requested_lifetime_days))
    .execute(&mut *tx)
    .await
    .map_err(map_token_rotation_db_error)?;
    tx.commit().await.map_err(map_token_rotation_db_error)?;
    self
      .status(profile_id)
      .await?
      .ok_or(GitTokenRotationStoreError::NotFound)
  }

  async fn status(&self, profile_id: Uuid) -> Result<Option<GitTokenRotationStatus>, GitTokenRotationStoreError> {
    let query = format!(
      "SELECT {TOKEN_ROTATION_STATUS_COLUMNS}
       FROM git_token_rotation rotation
       JOIN git_sync_profiles profile ON profile.id = rotation.profile_id
       LEFT JOIN git_sync_credentials credential ON credential.id = profile.credential_id
       WHERE rotation.profile_id = COALESCE((
         SELECT c.profile_id FROM git_sync_profiles consumer
         JOIN git_sync_credentials c ON c.id = consumer.credential_id
         WHERE consumer.id = $1
       ), $1)"
    );
    sqlx::query(sqlx::AssertSqlSafe(query.as_str()))
      .bind(profile_id)
      .fetch_optional(&self.pool)
      .await
      .map_err(map_token_rotation_db_error)?
      .map(map_token_rotation_row)
      .transpose()
  }

  async fn admit(
    &self,
    requested_profile_id: Uuid,
    now: chrono::DateTime<chrono::Utc>,
    force: bool,
  ) -> Result<Option<GitTokenRotationAdmission>, GitTokenRotationStoreError> {
    self
      .admit_rotation_owned(requested_profile_id, now, force, None, None)
      .await
  }

  async fn admitted(
    &self,
    profile_id: Uuid,
    attempt_id: Uuid,
  ) -> Result<GitTokenRotationAdmission, GitTokenRotationStoreError> {
    let row = sqlx::query(
      "SELECT profile.workspace_id, profile.repo_url, profile.credential_id,
              rotation.provider, rotation.state, rotation.latest_attempt_id,
              rotation.admitted_credential_id, rotation.requested_lifetime_days,
              rotation.last_attempt_at, credential.label,
              credential.encrypted_data
       FROM git_sync_profiles profile
       JOIN git_token_rotation rotation ON rotation.profile_id = profile.id
        JOIN git_sync_credentials credential
          ON credential.id = rotation.admitted_credential_id
         AND credential.profile_id = profile.id
        JOIN workspaces workspace ON workspace.id = profile.workspace_id
          AND workspace.lifecycle_state = 'active' AND workspace.deleted_at IS NULL
        JOIN workspace_effective_roles membership ON membership.workspace_id = workspace.id
          AND membership.user_id = profile.owner_id
        WHERE profile.id = $1",
    )
    .bind(profile_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(map_token_rotation_db_error)?
    .ok_or(GitTokenRotationStoreError::NotFound)?;
    let credential_id = row
      .get::<Option<Uuid>, _>("credential_id")
      .ok_or(GitTokenRotationStoreError::Conflict)?;
    let admitted_credential_id = row
      .get::<Option<Uuid>, _>("admitted_credential_id")
      .ok_or(GitTokenRotationStoreError::Conflict)?;
    if row.get::<String, _>("state") != "Rotating"
      || row.get::<Option<Uuid>, _>("latest_attempt_id") != Some(attempt_id)
      || credential_id != admitted_credential_id
    {
      return Err(GitTokenRotationStoreError::Conflict);
    }
    let admitted_at = row
      .get::<Option<chrono::DateTime<chrono::Utc>>, _>("last_attempt_at")
      .ok_or(GitTokenRotationStoreError::Conflict)?;
    let requested_lifetime_days = u16::try_from(row.get::<i32, _>("requested_lifetime_days"))
      .map_err(|_| GitTokenRotationStoreError::Storage("invalid persisted requested lifetime".into()))?;
    Ok(GitTokenRotationAdmission {
      profile_id,
      workspace_id: row.get("workspace_id"),
      repository_url: row.get("repo_url"),
      provider: parse_token_rotation_provider(row.get("provider"))?,
      attempt_id,
      credential_id,
      credential_label: row.get("label"),
      encrypted_credential: row.get("encrypted_data"),
      requested_expires_at: requested_expiry(admitted_at, requested_lifetime_days)?,
    })
  }

  async fn record_pre_request_failure(
    &self,
    profile_id: Uuid,
    attempt_id: Uuid,
    diagnosis: &str,
    now: chrono::DateTime<chrono::Utc>,
  ) -> Result<GitTokenRotationStatus, GitTokenRotationStoreError> {
    transition_rotating_attempt(
      &self.pool,
      profile_id,
      attempt_id,
      GitTokenRotationState::Failed,
      diagnosis,
      now,
    )
    .await
  }

  async fn record_manual_intervention(
    &self,
    profile_id: Uuid,
    attempt_id: Uuid,
    diagnosis: &str,
    now: chrono::DateTime<chrono::Utc>,
  ) -> Result<GitTokenRotationStatus, GitTokenRotationStoreError> {
    transition_rotating_attempt(
      &self.pool,
      profile_id,
      attempt_id,
      GitTokenRotationState::ManualIntervention,
      diagnosis,
      now,
    )
    .await
  }

  async fn install_replacement(
    &self,
    admission: &GitTokenRotationAdmission,
    replacement: &EncryptedGitCredential,
    now: chrono::DateTime<chrono::Utc>,
  ) -> Result<GitTokenRotationStatus, GitTokenRotationStoreError> {
    let mut tx = self.pool.begin().await.map_err(map_token_rotation_db_error)?;
    if !lock_credential_dependents(&mut tx, admission.profile_id)
      .await
      .map_err(map_token_rotation_db_error)?
    {
      return Err(GitTokenRotationStoreError::Conflict);
    }
    let active_credential =
      sqlx::query_scalar::<_, Option<Uuid>>("SELECT credential_id FROM git_sync_profiles WHERE id = $1 FOR UPDATE")
        .bind(admission.profile_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_token_rotation_db_error)?
        .flatten()
        .ok_or(GitTokenRotationStoreError::NotFound)?;
    let admitted = sqlx::query(
      "SELECT state, latest_attempt_id, admitted_credential_id
       FROM git_token_rotation WHERE profile_id = $1 FOR UPDATE",
    )
    .bind(admission.profile_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(map_token_rotation_db_error)?
    .ok_or(GitTokenRotationStoreError::NotFound)?;
    if admitted.get::<String, _>("state") != "Rotating"
      || admitted.get::<Option<Uuid>, _>("latest_attempt_id") != Some(admission.attempt_id)
      || admitted.get::<Option<Uuid>, _>("admitted_credential_id") != Some(admission.credential_id)
      || active_credential != admission.credential_id
    {
      return Err(GitTokenRotationStoreError::Conflict);
    }

    let replacement_id: Uuid = sqlx::query_scalar(
      "INSERT INTO git_sync_credentials
         (profile_id, auth_method, label, encrypted_data, expires_at)
       VALUES ($1, 'HttpsToken', $2, $3, $4)
       RETURNING id",
    )
    .bind(admission.profile_id)
    .bind(&replacement.label)
    .bind(&replacement.ciphertext)
    .bind(replacement.expires_at)
    .fetch_one(&mut *tx)
    .await
    .map_err(map_token_rotation_db_error)?;
    let switched =
      sqlx::query("UPDATE git_sync_profiles SET credential_id = $2, updated_at = $3 WHERE credential_id = $1")
        .bind(admission.credential_id)
        .bind(replacement_id)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(map_token_rotation_db_error)?
        .rows_affected();
    if switched == 0 {
      return Err(GitTokenRotationStoreError::Conflict);
    }
    sqlx::query(
      "UPDATE git_token_rotation
       SET state = 'Completed', last_success_at = $3,
           diagnosis = NULL, updated_at = $3
       WHERE profile_id = $1 AND latest_attempt_id = $2",
    )
    .bind(admission.profile_id)
    .bind(admission.attempt_id)
    .bind(now)
    .execute(&mut *tx)
    .await
    .map_err(map_token_rotation_db_error)?;
    sqlx::query("DELETE FROM git_sync_credentials WHERE id = $1 AND profile_id = $2")
      .bind(admission.credential_id)
      .bind(admission.profile_id)
      .execute(&mut *tx)
      .await
      .map_err(map_token_rotation_db_error)?;
    tx.commit().await.map_err(map_token_rotation_db_error)?;
    self
      .status(admission.profile_id)
      .await?
      .ok_or(GitTokenRotationStoreError::NotFound)
  }

  async fn completion_by_attempt(
    &self,
    profile_id: Uuid,
    attempt_id: Uuid,
  ) -> Result<Option<GitTokenRotationStatus>, GitTokenRotationStoreError> {
    if let Some(status) = self.status(profile_id).await?
      && status.latest_attempt_id == Some(attempt_id)
    {
      return Ok(Some(status));
    }
    let query = format!(
      "SELECT {TOKEN_ROTATION_STATUS_COLUMNS}
       FROM git_token_rotation rotation
       JOIN git_sync_profiles profile ON profile.id = rotation.profile_id
       LEFT JOIN git_sync_credentials credential ON credential.id = profile.credential_id
       WHERE rotation.latest_attempt_id = $1 AND rotation.state = 'Completed'"
    );
    sqlx::query(sqlx::AssertSqlSafe(query.as_str()))
      .bind(attempt_id)
      .fetch_optional(&self.pool)
      .await
      .map_err(map_token_rotation_db_error)?
      .map(map_token_rotation_row)
      .transpose()
  }
}

pub(super) async fn transition_rotating_attempt(
  pool: &PgPool,
  profile_id: Uuid,
  attempt_id: Uuid,
  state: GitTokenRotationState,
  diagnosis: &str,
  now: chrono::DateTime<chrono::Utc>,
) -> Result<GitTokenRotationStatus, GitTokenRotationStoreError> {
  debug_assert!(matches!(
    state,
    GitTokenRotationState::Failed | GitTokenRotationState::ManualIntervention
  ));
  let result = sqlx::query(
    "UPDATE git_token_rotation
     SET state = $3, diagnosis = $4, updated_at = $5
     WHERE profile_id = $1 AND latest_attempt_id = $2 AND state = 'Rotating'",
  )
  .bind(profile_id)
  .bind(attempt_id)
  .bind(state.to_string())
  .bind(scrubbed_rotation_diagnosis(diagnosis))
  .bind(now)
  .execute(pool)
  .await
  .map_err(map_token_rotation_db_error)?;
  if result.rows_affected() != 1 {
    return Err(GitTokenRotationStoreError::Conflict);
  }
  let store = SqlxGitSyncStore::new(pool.clone());
  store
    .status(profile_id)
    .await?
    .ok_or(GitTokenRotationStoreError::NotFound)
}
