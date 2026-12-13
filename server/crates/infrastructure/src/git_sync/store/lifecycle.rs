// SPDX-License-Identifier: AGPL-3.0-or-later
//! [`GitSyncLifecycleStore`] implementation for [`SqlxGitSyncStore`].

use sqlx::Row;
use uuid::Uuid;

use myoxus_application::git_sync::{
  EncryptedGitCredential, GitSyncDeleteImpact, GitSyncLifecycleStore, GitSyncLifecycleStoreError,
};
use myoxus_domain::git_sync::{AuthMethod, GitSyncProfile, TriggerMode};

use super::SqlxGitSyncStore;
use super::credentials::{lock_credential_dependents, rehome_credentials_before_profile_deletion};
use super::token_rotation::rotation_steward_in_transaction;
use super::types::{GitSyncStoreError, is_https_repository};

fn map_lifecycle_store_error(error: GitSyncStoreError) -> GitSyncLifecycleStoreError {
  match error {
    GitSyncStoreError::NotFound => GitSyncLifecycleStoreError::NotFound,
    GitSyncStoreError::UnfinishedRunConflict { .. }
    | GitSyncStoreError::SshHostKeyConflict(_)
    | GitSyncStoreError::Validation(_) => GitSyncLifecycleStoreError::Conflict(error.to_string()),
    GitSyncStoreError::Database(error) => GitSyncLifecycleStoreError::Storage(error.to_string()),
    GitSyncStoreError::InvalidEnum { .. } | GitSyncStoreError::CommitOutcomeUnknown { .. } => {
      GitSyncLifecycleStoreError::Storage(error.to_string())
    }
  }
}

#[async_trait::async_trait]
impl GitSyncLifecycleStore for SqlxGitSyncStore {
  async fn profile(&self, profile_id: Uuid) -> Result<GitSyncProfile, GitSyncLifecycleStoreError> {
    self.get_profile(profile_id).await.map_err(map_lifecycle_store_error)
  }

  async fn create_profile(
    &self,
    profile: GitSyncProfile,
    credential: EncryptedGitCredential,
  ) -> Result<GitSyncProfile, GitSyncLifecycleStoreError> {
    let mut tx = self
      .pool
      .begin()
      .await
      .map_err(|error| GitSyncLifecycleStoreError::Storage(error.to_string()))?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1::text, 0))")
      .bind(profile.workspace_id)
      .execute(&mut *tx)
      .await
      .map_err(|error| GitSyncLifecycleStoreError::Storage(error.to_string()))?;

    let existing = sqlx::query_scalar::<_, Uuid>(
      "SELECT id FROM git_sync_profiles WHERE workspace_id = $1 ORDER BY created_at LIMIT 1 FOR UPDATE",
    )
    .bind(profile.workspace_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| GitSyncLifecycleStoreError::Storage(error.to_string()))?;
    if existing.is_some() {
      return Err(GitSyncLifecycleStoreError::Conflict(
        "workspace already has a Git-Sync profile; use update".to_string(),
      ));
    }
    Self::admit_profile_scope(&mut tx, &profile)
      .await
      .map_err(map_lifecycle_store_error)?;

    sqlx::query(
      r#"
      INSERT INTO git_sync_profiles
        (id, workspace_id, owner_id, repo_url, branch, root_path,
         sync_direction, trigger_mode, polling_interval_secs, auth_method,
         cron_expression, cron_timezone, cron_misfire_policy,
           credential_id, enabled, max_mirror_storage_mb, manifest_path,
           office_sync_mode, standalone_file_mode)
      VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,NULL,$14,$15,$16,$17,$18)
      "#,
    )
    .bind(profile.id)
    .bind(profile.workspace_id)
    .bind(profile.owner_id)
    .bind(&profile.repo_url)
    .bind(&profile.branch)
    .bind(&profile.root_path)
    .bind(profile.sync_direction.to_string())
    .bind(profile.trigger_mode.to_string())
    .bind(profile.polling_interval_secs)
    .bind(profile.auth_method.to_string())
    .bind(&profile.cron_expression)
    .bind(&profile.cron_timezone)
    .bind(profile.cron_misfire_policy.map(|value| value.to_string()))
    .bind(profile.enabled)
    .bind(profile.max_mirror_storage_mb)
    .bind(&profile.manifest_path)
    .bind(
      profile
        .office_sync_mode
        .map(myoxus_domain::git_sync::OfficeSyncMode::as_str),
    )
    .bind(
      profile
        .standalone_file_mode
        .map(myoxus_domain::git_sync::StandaloneFileMode::as_str),
    )
    .execute(&mut *tx)
    .await
    .map_err(|error| GitSyncLifecycleStoreError::Storage(error.to_string()))?;

    let credential_id: Uuid = sqlx::query_scalar(
      r#"
      INSERT INTO git_sync_credentials
        (profile_id, auth_method, label, encrypted_data, expires_at)
      VALUES ($1,$2,$3,$4,$5)
      RETURNING id
      "#,
    )
    .bind(profile.id)
    .bind(profile.auth_method.to_string())
    .bind(&credential.label)
    .bind(&credential.ciphertext)
    .bind(credential.expires_at)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| GitSyncLifecycleStoreError::Storage(error.to_string()))?;

    sqlx::query(
      r#"
      UPDATE git_sync_profiles SET credential_id = $2, updated_at = now()
      WHERE id = $1
      "#,
    )
    .bind(profile.id)
    .bind(credential_id)
    .execute(&mut *tx)
    .await
    .map_err(|error| GitSyncLifecycleStoreError::Storage(error.to_string()))?;
    Self::write_schedules_in(&mut tx, None, &profile)
      .await
      .map_err(map_lifecycle_store_error)?;
    let stored = Self::profile_in(&mut tx, profile.id)
      .await
      .map_err(map_lifecycle_store_error)?;
    tx.commit()
      .await
      .map_err(|error| GitSyncLifecycleStoreError::Storage(error.to_string()))?;
    Ok(stored)
  }

  async fn update_profile(
    &self,
    profile: GitSyncProfile,
    credential: Option<EncryptedGitCredential>,
  ) -> Result<GitSyncProfile, GitSyncLifecycleStoreError> {
    let mut tx = self
      .pool
      .begin()
      .await
      .map_err(|error| GitSyncLifecycleStoreError::Storage(error.to_string()))?;
    let stable = lock_credential_dependents(&mut tx, profile.id)
      .await
      .map_err(|error| GitSyncLifecycleStoreError::Storage(error.to_string()))?;
    if !stable {
      return Err(GitSyncLifecycleStoreError::Conflict(
        "credential changed while locking dependents; retry".into(),
      ));
    }
    let current = Self::locked_profile_in(&mut tx, profile.id)
      .await
      .map_err(map_lifecycle_store_error)?;
    if current.updated_at != profile.updated_at {
      return Err(GitSyncLifecycleStoreError::Conflict(
        "profile changed while the remote probe was running; retry with current values".to_string(),
      ));
    }
    if current.manifest_path != profile.manifest_path {
      return Err(GitSyncLifecycleStoreError::Conflict(
        "Git-Sync manifest address is immutable".to_string(),
      ));
    }
    if current.credential_id != profile.credential_id {
      return Err(GitSyncLifecycleStoreError::Conflict(
        "profile update cannot attach a credential".into(),
      ));
    }
    if current.repo_url != profile.repo_url
      || current.branch != profile.branch
      || current.root_path != profile.root_path
    {
      Self::admit_profile_scope(&mut tx, &profile)
        .await
        .map_err(map_lifecycle_store_error)?;
    }

    let rotation_state = sqlx::query_scalar::<_, String>(
      "SELECT state FROM git_token_rotation WHERE profile_id = COALESCE(
           (SELECT c.profile_id FROM git_sync_credentials c WHERE c.id = $1), $2) FOR UPDATE",
    )
    .bind(current.credential_id)
    .bind(profile.id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| GitSyncLifecycleStoreError::Storage(error.to_string()))?;
    if rotation_state.as_deref() == Some("Rotating") {
      return Err(GitSyncLifecycleStoreError::Conflict(
        "profile cannot change while token rotation is active".to_string(),
      ));
    }

    let running = sqlx::query_scalar::<_, bool>(
      "SELECT EXISTS(SELECT 1 FROM git_sync_runs WHERE profile_id = $1 AND status = 'Running')",
    )
    .bind(profile.id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| GitSyncLifecycleStoreError::Storage(error.to_string()))?;
    if running {
      return Err(GitSyncLifecycleStoreError::RunningSync);
    }

    let history_capture_was_active = current.enabled && current.trigger_mode == TriggerMode::HistoryCapture;
    let history_capture_will_be_active = profile.enabled && profile.trigger_mode == TriggerMode::HistoryCapture;
    let history_activation_changed = history_capture_was_active != history_capture_will_be_active;

    let cancelled_pending_run_ids: Vec<Uuid> = sqlx::query_scalar(
      r#"
      UPDATE git_sync_runs
      SET status = 'Cancelled', finished_at = now(), commit_after = NULL,
          error_message = 'profile configuration changed before dispatch',
          error_class = NULL, job_id = NULL
      WHERE profile_id = $1 AND status = 'Pending'
      RETURNING id
      "#,
    )
    .bind(profile.id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|error| GitSyncLifecycleStoreError::Storage(error.to_string()))?;

    if history_capture_will_be_active && !cancelled_pending_run_ids.is_empty() {
      sqlx::query(
        "UPDATE git_sync_history_capture_receipts
         SET assigned_run_id = NULL, assigned_at = NULL
         WHERE profile_id = $1 AND discarded_at IS NULL
           AND assigned_run_id = ANY($2)",
      )
      .bind(profile.id)
      .bind(&cancelled_pending_run_ids)
      .execute(&mut *tx)
      .await
      .map_err(|error| GitSyncLifecycleStoreError::Storage(error.to_string()))?;
    } else if history_capture_was_active {
      sqlx::query(
        "UPDATE git_sync_history_capture_receipts
         SET discarded_at = now()
         WHERE profile_id = $1 AND discarded_at IS NULL
           AND (assigned_run_id IS NULL OR assigned_run_id = ANY($2))",
      )
      .bind(profile.id)
      .bind(&cancelled_pending_run_ids)
      .execute(&mut *tx)
      .await
      .map_err(|error| GitSyncLifecycleStoreError::Storage(error.to_string()))?;
    }

    let replaces_credential = credential.is_some();
    let replacement_has_expiry = credential
      .as_ref()
      .is_some_and(|credential| credential.expires_at.is_some());
    let mut credential_id = current.credential_id;
    if let Some(credential) = credential {
      let new_credential_id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO git_sync_credentials
          (profile_id, auth_method, label, encrypted_data, expires_at)
        VALUES ($1,$2,$3,$4,$5)
        RETURNING id
        "#,
      )
      .bind(profile.id)
      .bind(profile.auth_method.to_string())
      .bind(&credential.label)
      .bind(&credential.ciphertext)
      .bind(credential.expires_at)
      .fetch_one(&mut *tx)
      .await
      .map_err(|error| GitSyncLifecycleStoreError::Storage(error.to_string()))?;
      credential_id = Some(new_credential_id);
      if current.credential_id.is_some() {
        rehome_credentials_before_profile_deletion(&mut tx, &[profile.id])
          .await
          .map_err(|error| GitSyncLifecycleStoreError::Storage(error.to_string()))?;
      }
    }

    sqlx::query(
      r#"
      UPDATE git_sync_profiles
      SET repo_url = $2, branch = $3, root_path = $4,
          sync_direction = $5, trigger_mode = $6,
          polling_interval_secs = $7, cron_expression = $8,
          cron_timezone = $9, cron_misfire_policy = $10,
          auth_method = $11, credential_id = $12, enabled = $13,
          max_mirror_storage_mb = $14, office_sync_mode = $16,
          standalone_file_mode = $17,
          activation_generation = activation_generation + CASE WHEN $15 THEN 1 ELSE 0 END,
          updated_at = now()
      WHERE id = $1
      "#,
    )
    .bind(profile.id)
    .bind(&profile.repo_url)
    .bind(&profile.branch)
    .bind(&profile.root_path)
    .bind(profile.sync_direction.to_string())
    .bind(profile.trigger_mode.to_string())
    .bind(profile.polling_interval_secs)
    .bind(&profile.cron_expression)
    .bind(&profile.cron_timezone)
    .bind(profile.cron_misfire_policy.map(|value| value.to_string()))
    .bind(profile.auth_method.to_string())
    .bind(credential_id)
    .bind(profile.enabled)
    .bind(profile.max_mirror_storage_mb)
    .bind(history_activation_changed)
    .bind(
      profile
        .office_sync_mode
        .map(myoxus_domain::git_sync::OfficeSyncMode::as_str),
    )
    .bind(
      profile
        .standalone_file_mode
        .map(myoxus_domain::git_sync::StandaloneFileMode::as_str),
    )
    .execute(&mut *tx)
    .await
    .map_err(|error| GitSyncLifecycleStoreError::Storage(error.to_string()))?;

    if let Some(previous_credential_id) = current.credential_id
      && Some(previous_credential_id) != credential_id
    {
      sqlx::query("DELETE FROM git_sync_credentials WHERE id = $1 AND profile_id = $2")
        .bind(previous_credential_id)
        .bind(profile.id)
        .execute(&mut *tx)
        .await
        .map_err(|error| GitSyncLifecycleStoreError::Storage(error.to_string()))?;
    }
    let active_credential_has_expiry = if replaces_credential {
      replacement_has_expiry
    } else if let Some(credential_id) = credential_id {
      sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM git_sync_credentials WHERE id = $1 AND expires_at IS NOT NULL)",
      )
      .bind(credential_id)
      .fetch_one(&mut *tx)
      .await
      .map_err(|error| GitSyncLifecycleStoreError::Storage(error.to_string()))?
    } else {
      false
    };
    let rotation_compatible = profile.enabled
      && profile.auth_method == AuthMethod::HttpsToken
      && is_https_repository(&profile.repo_url)
      && active_credential_has_expiry;
    let shared_credential: bool = if let Some(credential_id) = current.credential_id {
      sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM git_sync_profiles WHERE credential_id = $1 AND id <> $2)")
        .bind(credential_id)
        .bind(profile.id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| GitSyncLifecycleStoreError::Storage(error.to_string()))?
    } else {
      false
    };
    if !replaces_credential
      && shared_credential
      && let Some(credential_id) = current.credential_id
    {
      rotation_steward_in_transaction(&mut tx, credential_id)
        .await
        .map_err(|error| GitSyncLifecycleStoreError::Storage(error.to_string()))?;
    }
    sqlx::query(
      "UPDATE git_token_rotation
       SET enabled = CASE WHEN $2 THEN enabled ELSE false END,
           state = CASE
             WHEN $3 AND state = 'ManualIntervention' THEN 'Configured'
             ELSE state
           END,
           diagnosis = CASE
             WHEN $3 AND state = 'ManualIntervention' THEN NULL
             ELSE diagnosis
           END,
           updated_at = now()
        WHERE profile_id = $1 AND NOT $4",
    )
    .bind(profile.id)
    .bind(rotation_compatible)
    .bind(replaces_credential)
    .bind(shared_credential && !replaces_credential)
    .execute(&mut *tx)
    .await
    .map_err(|error| GitSyncLifecycleStoreError::Storage(error.to_string()))?;
    Self::write_schedules_in(&mut tx, Some(&current), &profile)
      .await
      .map_err(map_lifecycle_store_error)?;
    let stored = Self::profile_in(&mut tx, profile.id)
      .await
      .map_err(map_lifecycle_store_error)?;
    tx.commit()
      .await
      .map_err(|error| GitSyncLifecycleStoreError::Storage(error.to_string()))?;
    Ok(stored)
  }

  async fn delete_impact(&self, profile_id: Uuid) -> Result<GitSyncDeleteImpact, GitSyncLifecycleStoreError> {
    let exists = sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM git_sync_profiles WHERE id = $1)")
      .bind(profile_id)
      .fetch_one(&self.pool)
      .await
      .map_err(|error| GitSyncLifecycleStoreError::Storage(error.to_string()))?;
    if !exists {
      return Err(GitSyncLifecycleStoreError::NotFound);
    }
    let row = sqlx::query(
      r#"
      SELECT
        (SELECT COUNT(*) FROM git_sync_runs WHERE profile_id = $1) AS runs,
        COUNT(doc_id) AS document_bindings, COUNT(blob_key) AS file_bindings,
        (
          (SELECT COUNT(*) FROM git_sync_conflicts WHERE profile_id = $1 AND resolution = 'Open')
          + (SELECT COUNT(*) FROM git_sync_file_conflicts WHERE profile_id = $1 AND resolution = 'Open')
        ) AS open_conflicts,
        (SELECT COUNT(*) FROM git_sync_credentials WHERE profile_id = $1) AS credentials
      FROM git_sync_bindings WHERE profile_id = $1
      "#,
    )
    .bind(profile_id)
    .fetch_one(&self.pool)
    .await
    .map_err(|error| GitSyncLifecycleStoreError::Storage(error.to_string()))?;
    Ok(GitSyncDeleteImpact {
      profile_id,
      runs: row.get("runs"),
      document_bindings: row.get("document_bindings"),
      file_bindings: row.get("file_bindings"),
      open_conflicts: row.get("open_conflicts"),
      credentials: row.get("credentials"),
    })
  }

  async fn delete_profile(&self, profile_id: Uuid) -> Result<(), GitSyncLifecycleStoreError> {
    let mut tx = self
      .pool
      .begin()
      .await
      .map_err(|error| GitSyncLifecycleStoreError::Storage(error.to_string()))?;
    let stable = lock_credential_dependents(&mut tx, profile_id)
      .await
      .map_err(|error| GitSyncLifecycleStoreError::Storage(error.to_string()))?;
    if !stable {
      return Err(GitSyncLifecycleStoreError::Conflict(
        "credential changed while locking dependents; retry".into(),
      ));
    }
    let found = sqlx::query_scalar::<_, Uuid>("SELECT id FROM git_sync_profiles WHERE id = $1 FOR UPDATE")
      .bind(profile_id)
      .fetch_optional(&mut *tx)
      .await
      .map_err(|error| GitSyncLifecycleStoreError::Storage(error.to_string()))?;
    if found.is_none() {
      return Err(GitSyncLifecycleStoreError::NotFound);
    }
    let rotating = sqlx::query_scalar::<_, bool>(
      "SELECT EXISTS(
         SELECT 1 FROM git_token_rotation
         WHERE profile_id = $1 AND state = 'Rotating'
       )",
    )
    .bind(profile_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| GitSyncLifecycleStoreError::Storage(error.to_string()))?;
    if rotating {
      return Err(GitSyncLifecycleStoreError::Conflict(
        "profile cannot be deleted while token rotation is active".to_string(),
      ));
    }
    let running = sqlx::query_scalar::<_, bool>(
      "SELECT EXISTS(SELECT 1 FROM git_sync_runs WHERE profile_id = $1 AND status = 'Running')",
    )
    .bind(profile_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| GitSyncLifecycleStoreError::Storage(error.to_string()))?;
    if running {
      return Err(GitSyncLifecycleStoreError::RunningSync);
    }
    rehome_credentials_before_profile_deletion(&mut tx, &[profile_id])
      .await
      .map_err(|error| GitSyncLifecycleStoreError::Storage(error.to_string()))?;
    sqlx::query("DELETE FROM git_sync_profiles WHERE id = $1")
      .bind(profile_id)
      .execute(&mut *tx)
      .await
      .map_err(|error| GitSyncLifecycleStoreError::Storage(error.to_string()))?;
    tx.commit()
      .await
      .map_err(|error| GitSyncLifecycleStoreError::Storage(error.to_string()))?;
    Ok(())
  }
}
