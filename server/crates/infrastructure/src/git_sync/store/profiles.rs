// SPDX-License-Identifier: AGPL-3.0-or-later
//! Profile CRUD, credential-coupled upsert, and verified Extract capture
//! persistence for [`SqlxGitSyncStore`].

use sqlx::Row;
use tracing::{debug, instrument, trace};
use uuid::Uuid;

use myoxus_domain::git_sync::GitSyncProfile;

use super::SqlxGitSyncStore;
use super::credentials::{lock_credential_dependents, rehome_credentials_before_profile_deletion};
use super::types::{GitSyncProfileCleanupState, GitSyncResult, GitSyncStoreError, PROFILE_SELECT};

impl SqlxGitSyncStore {
  /// Return every persisted profile id for conservative local mirror cleanup.
  /// Scheduler enablement is intentionally unrelated to filesystem ownership.
  pub async fn list_profile_ids(&self) -> GitSyncResult<Vec<Uuid>> {
    sqlx::query_scalar("SELECT id FROM git_sync_profiles")
      .fetch_all(&self.pool)
      .await
      .map_err(Self::map_db_err)
  }

  /// Recheck durable profile ownership and unfinished run state while cleanup
  /// already holds the profile's distributed and physical guards.
  pub async fn profile_cleanup_state(&self, profile_id: Uuid) -> GitSyncResult<GitSyncProfileCleanupState> {
    let row = sqlx::query(
      "SELECT
         EXISTS(SELECT 1 FROM git_sync_profiles WHERE id = $1) AS profile_exists,
         EXISTS(
           SELECT 1 FROM git_sync_runs
           WHERE profile_id = $1 AND status IN ('Pending', 'Running')
         ) AS unfinished_run",
    )
    .bind(profile_id)
    .fetch_one(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(GitSyncProfileCleanupState {
      exists: row.get("profile_exists"),
      has_unfinished_run: row.get("unfinished_run"),
    })
  }

  pub async fn verified_extract_capture(
    &self,
    profile: &GitSyncProfile,
  ) -> GitSyncResult<Option<myoxus_application::workspace_content_operation::WorkspaceContentGitSyncCapture>> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Capture {
      updated_at: chrono::DateTime<chrono::Utc>,
      scope_revision: i64,
      capture: myoxus_application::workspace_content_operation::WorkspaceContentGitSyncCapture,
    }
    let value: Option<serde_json::Value> =
      sqlx::query_scalar("SELECT extract_verified_capture FROM git_sync_profiles WHERE id=$1")
        .bind(profile.id)
        .fetch_one(&self.pool)
        .await
        .map_err(Self::map_db_err)?;
    let Some(value) = value else {
      return Ok(None);
    };
    let mut capture: Capture = serde_json::from_value(value)
      .map_err(|_| GitSyncStoreError::Validation("invalid verified Extract inventory".into()))?;
    capture.capture.remote_verified = false;
    Ok(
      (capture.updated_at == profile.updated_at && capture.scope_revision == profile.scope_revision)
        .then_some(capture.capture),
    )
  }

  pub async fn save_verified_extract_capture(
    &self,
    profile: &GitSyncProfile,
    capture: &myoxus_application::workspace_content_operation::WorkspaceContentGitSyncCapture,
  ) -> GitSyncResult<()> {
    sqlx::query(
      "UPDATE git_sync_profiles SET extract_verified_capture=$2 WHERE id=$1 AND updated_at=$3 AND scope_revision=$4",
    )
    .bind(profile.id)
    .bind(serde_json::json!({"updatedAt":profile.updated_at,"scopeRevision":profile.scope_revision,"capture":capture}))
    .bind(profile.updated_at)
    .bind(profile.scope_revision)
    .execute(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(())
  }

  /// Insert a new Git sync profile.
  #[instrument(skip(self), fields(profile_id = %profile.id, workspace_id = %profile.workspace_id))]
  pub async fn create_profile(&self, profile: &GitSyncProfile) -> GitSyncResult<GitSyncProfile> {
    if profile.credential_id.is_some() {
      return Err(GitSyncStoreError::Validation(
        "profile creation cannot attach an existing Git-Sync credential".into(),
      ));
    }
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    Self::admit_profile_scope(&mut tx, profile).await?;
    sqlx::query(
      r#"
            INSERT INTO git_sync_profiles
                (id, workspace_id, owner_id, repo_url, branch, root_path,
                 sync_direction, trigger_mode, polling_interval_secs,
                 cron_expression, cron_timezone, cron_misfire_policy,
                 auth_method, credential_id, enabled, max_mirror_storage_mb,
                 manifest_path, office_sync_mode, standalone_file_mode)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19)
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
    .bind(&profile.cron_expression)
    .bind(&profile.cron_timezone)
    .bind(profile.cron_misfire_policy.map(|value| value.to_string()))
    .bind(profile.auth_method.to_string())
    .bind(profile.credential_id)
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
    .map_err(Self::map_db_err)?;

    Self::write_schedules_in(&mut tx, None, profile).await?;
    let result = Self::profile_in(&mut tx, profile.id).await?;
    tx.commit().await.map_err(Self::map_db_err)?;
    debug!(profile_id = %result.id, "git sync profile created");
    Ok(result)
  }

  /// Create or update the latest workspace profile and atomically rotate credentials.
  ///
  /// The operation is transactional:
  /// 1. lock latest profile row for the workspace (if present),
  /// 2. insert/update profile metadata,
  /// 3. insert new credential,
  /// 4. update `credential_id`,
  /// 5. transfer stewardship if shared; otherwise delete the old credential.
  #[instrument(skip_all, fields(workspace_id = %profile.workspace_id))]
  pub async fn upsert_profile_with_credential(
    &self,
    profile: &GitSyncProfile,
    credential_label: &str,
    encrypted_data: &[u8],
  ) -> GitSyncResult<GitSyncProfile> {
    self
      .upsert_profile_with_credential_expiry(profile, credential_label, encrypted_data, None)
      .await
  }

  /// Create or update the latest workspace profile and atomically rotate credentials,
  /// with an optional credential expiry timestamp.
  #[instrument(skip_all, fields(workspace_id = %profile.workspace_id))]
  pub async fn upsert_profile_with_credential_expiry(
    &self,
    profile: &GitSyncProfile,
    credential_label: &str,
    encrypted_data: &[u8],
    credential_expires_at: Option<chrono::DateTime<chrono::Utc>>,
  ) -> GitSyncResult<GitSyncProfile> {
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    // This upsert addresses the latest profile in a Workspace, not necessarily
    // the supplied profile ID. Lock that current lineage before its own row.
    if let Some(existing_id) = sqlx::query_scalar::<_, Uuid>(
      "SELECT id FROM git_sync_profiles WHERE workspace_id = $1 ORDER BY created_at DESC LIMIT 1",
    )
    .bind(profile.workspace_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_db_err)?
    {
      let stable = lock_credential_dependents(&mut tx, existing_id)
        .await
        .map_err(Self::map_db_err)?;
      if !stable {
        return Err(GitSyncStoreError::Validation(
          "credential changed while locking dependents; retry".into(),
        ));
      }
    }

    let existing = sqlx::query(
      r#"
            SELECT id, owner_id, credential_id, manifest_path
            FROM git_sync_profiles
            WHERE workspace_id = $1
            ORDER BY created_at DESC
            LIMIT 1
            FOR UPDATE
            "#,
    )
    .bind(profile.workspace_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;

    let previous = if let Some(row) = existing.as_ref() {
      Some(Self::profile_in(&mut tx, row.get("id")).await?)
    } else {
      None
    };
    let (profile_id, owner_id, old_credential_id) = if let Some(row) = existing {
      if row.get::<String, _>("manifest_path") != profile.manifest_path {
        return Err(GitSyncStoreError::Validation(
          "Git-Sync manifest address is immutable".into(),
        ));
      }
      (
        row.get::<Uuid, _>("id"),
        row.get::<Uuid, _>("owner_id"),
        row.get::<Option<Uuid>, _>("credential_id"),
      )
    } else {
      if profile.credential_id.is_some() {
        return Err(GitSyncStoreError::Validation(
          "profile creation cannot attach a credential".into(),
        ));
      }
      (profile.id, profile.owner_id, None)
    };
    if old_credential_id.is_some() && profile.credential_id != old_credential_id {
      return Err(GitSyncStoreError::Validation(
        "profile update cannot attach a credential".into(),
      ));
    }
    if let Some(credential_id) = old_credential_id {
      let rotating: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM git_token_rotation rotation
         JOIN git_sync_credentials c ON c.profile_id = rotation.profile_id
         WHERE c.id = $1 AND rotation.state = 'Rotating')",
      )
      .bind(credential_id)
      .fetch_one(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
      if rotating {
        return Err(GitSyncStoreError::Validation(
          "credential rotation is in progress".into(),
        ));
      }
    }
    let mut admitted = profile.clone();
    admitted.id = profile_id;
    admitted.owner_id = owner_id;
    admitted.enabled = true;
    Self::admit_profile_scope(&mut tx, &admitted).await?;

    let existing_any = sqlx::query_scalar::<_, i32>("SELECT 1 FROM git_sync_profiles WHERE id = $1")
      .bind(profile_id)
      .fetch_optional(&mut *tx)
      .await
      .map_err(Self::map_db_err)?
      .is_some();

    if existing_any {
      sqlx::query(
        r#"
                UPDATE git_sync_profiles
                SET owner_id = $2,
                    repo_url = $3,
                    branch = $4,
                    root_path = $5,
                    sync_direction = $6,
                    trigger_mode = $7,
                    polling_interval_secs = $8,
                    cron_expression = $9,
                    cron_timezone = $10,
                    cron_misfire_policy = $11,
                    auth_method = $12,
                    max_mirror_storage_mb = $13,
                    office_sync_mode = $14,
                    standalone_file_mode = $15,
                    enabled = true,
                    updated_at = now()
                WHERE id = $1
                "#,
      )
      .bind(profile_id)
      .bind(owner_id)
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
      .bind(profile.max_mirror_storage_mb)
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
      .map_err(Self::map_db_err)?;
    } else {
      sqlx::query(
        r#"
                INSERT INTO git_sync_profiles
                    (id, workspace_id, owner_id, repo_url, branch, root_path,
                     sync_direction, trigger_mode, polling_interval_secs,
                     cron_expression, cron_timezone, cron_misfire_policy,
                       auth_method, credential_id, enabled, max_mirror_storage_mb,
                       manifest_path, office_sync_mode, standalone_file_mode)
                VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, NULL, true, $14, $15, $16, $17)
                "#,
      )
      .bind(profile_id)
      .bind(profile.workspace_id)
      .bind(owner_id)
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
      .map_err(Self::map_db_err)?;
    }

    let new_credential_id: Uuid = sqlx::query_scalar(
      r#"
            INSERT INTO git_sync_credentials
                (profile_id, auth_method, label, encrypted_data, expires_at)
            VALUES ($1, $2, $3, $4, $5)
            RETURNING id
            "#,
    )
    .bind(profile_id)
    .bind(profile.auth_method.to_string())
    .bind(credential_label)
    .bind(encrypted_data)
    .bind(credential_expires_at)
    .fetch_one(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;

    if old_credential_id.is_some() {
      rehome_credentials_before_profile_deletion(&mut tx, &[profile_id])
        .await
        .map_err(Self::map_db_err)?;
    }
    sqlx::query(
      r#"
            UPDATE git_sync_profiles
            SET credential_id = $1,
                updated_at = now()
            WHERE id = $2
            "#,
    )
    .bind(new_credential_id)
    .bind(profile_id)
    .execute(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;

    if let Some(previous_credential_id) = old_credential_id
      && previous_credential_id != new_credential_id
    {
      sqlx::query("DELETE FROM git_sync_credentials WHERE id = $1 AND profile_id = $2")
        .bind(previous_credential_id)
        .bind(profile_id)
        .execute(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
    }

    Self::write_schedules_in(&mut tx, previous.as_ref(), &admitted).await?;
    let result = Self::profile_in(&mut tx, profile_id).await?;
    tx.commit().await.map_err(Self::map_db_err)?;
    debug!(profile_id = %result.id, credential_id = %new_credential_id, "profile upserted with credential");
    Ok(result)
  }

  /// Share the source's active pointer only with its fenced Extract child.
  /// Descendants may repeat this operation without copying encrypted bytes.
  #[instrument(skip_all, fields(source_id = %source_id, target_id = %target_id))]
  pub async fn inherit_extracted_credential(&self, source_id: Uuid, target_id: Uuid) -> GitSyncResult<Uuid> {
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    let rows = sqlx::query(
      "SELECT id, workspace_id, owner_id, repo_url, branch, root_path, auth_method, credential_id
       FROM git_sync_profiles WHERE id IN ($1, $2) ORDER BY id FOR UPDATE",
    )
    .bind(source_id)
    .bind(target_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    if source_id == target_id || rows.len() != 2 {
      return Err(GitSyncStoreError::Validation(
        "Extract needs two distinct profiles".into(),
      ));
    }
    let source = rows
      .iter()
      .find(|row| row.get::<Uuid, _>("id") == source_id)
      .ok_or(GitSyncStoreError::NotFound)?;
    let target = rows
      .iter()
      .find(|row| row.get::<Uuid, _>("id") == target_id)
      .ok_or(GitSyncStoreError::NotFound)?;
    if source.get::<Uuid, _>("workspace_id") == target.get::<Uuid, _>("workspace_id")
      || source.get::<Uuid, _>("owner_id") != target.get::<Uuid, _>("owner_id")
      || source.get::<String, _>("repo_url") != target.get::<String, _>("repo_url")
      || source.get::<String, _>("branch") != target.get::<String, _>("branch")
      || source.get::<String, _>("auth_method") != target.get::<String, _>("auth_method")
    {
      return Err(GitSyncStoreError::Validation(
        "Extract credential scope does not match".into(),
      ));
    }
    let credential_id: Uuid = source
      .get::<Option<Uuid>, _>("credential_id")
      .ok_or_else(|| GitSyncStoreError::Validation("Extract source has no active credential".into()))?;
    if target
      .get::<Option<Uuid>, _>("credential_id")
      .is_some_and(|id| id != credential_id)
    {
      return Err(GitSyncStoreError::Validation(
        "Extract target already has a credential".into(),
      ));
    }
    let independently_configured: bool =
      sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM git_token_rotation WHERE profile_id = $1)")
        .bind(target_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
    if independently_configured {
      return Err(GitSyncStoreError::Validation(
        "Extract target already has an independent rotation configuration".into(),
      ));
    }
    let fenced: bool = sqlx::query_scalar(
      "SELECT EXISTS(SELECT 1 FROM git_sync_scope_exclusions
       WHERE profile_id = $1 AND destination_profile_id = $2
         AND is_directory AND repo_path = trim(trailing '/' from $3))",
    )
    .bind(source_id)
    .bind(target_id)
    .bind(target.get::<String, _>("root_path"))
    .fetch_one(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    let steward_matches: bool = sqlx::query_scalar(
      "SELECT EXISTS(
       SELECT 1 FROM git_sync_credentials c JOIN git_sync_profiles steward ON steward.id = c.profile_id
       WHERE c.id = $1 AND steward.owner_id = $2 AND steward.repo_url = $3
         AND steward.branch = $4 AND c.auth_method = $5)",
    )
    .bind(credential_id)
    .bind(source.get::<Uuid, _>("owner_id"))
    .bind(source.get::<String, _>("repo_url"))
    .bind(source.get::<String, _>("branch"))
    .bind(source.get::<String, _>("auth_method"))
    .fetch_one(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    if !fenced || !steward_matches {
      return Err(GitSyncStoreError::Validation(
        "Extract credential lineage is not registered".into(),
      ));
    }
    let rotation_active: bool = sqlx::query_scalar(
      "SELECT EXISTS(SELECT 1 FROM git_token_rotation rotation
        JOIN git_sync_credentials c ON c.profile_id = rotation.profile_id
        WHERE c.id = $1 AND rotation.state = 'Rotating')",
    )
    .bind(credential_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    if rotation_active {
      return Err(GitSyncStoreError::Validation(
        "Extract cannot inherit a credential during rotation".into(),
      ));
    }
    sqlx::query("UPDATE git_sync_profiles SET credential_id = $2, updated_at = now() WHERE id = $1")
      .bind(target_id)
      .bind(credential_id)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
    tx.commit().await.map_err(Self::map_db_err)?;
    Ok(credential_id)
  }

  /// Fetch a profile by its ID.
  #[instrument(skip(self))]
  pub async fn get_profile(&self, profile_id: Uuid) -> GitSyncResult<GitSyncProfile> {
    let mut conn = self.pool.acquire().await.map_err(Self::map_db_err)?;
    let result = Self::profile_in(&mut conn, profile_id).await?;
    trace!(profile_id = %result.id, "profile fetched by id");
    Ok(result)
  }

  /// Fetch the (enabled) profile for a workspace.
  #[instrument(skip(self))]
  pub async fn get_profile_by_workspace(&self, workspace_id: Uuid) -> GitSyncResult<Option<GitSyncProfile>> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
      "{PROFILE_SELECT} WHERE p.workspace_id=$1 AND p.enabled=true"
    )))
    .bind(workspace_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    let result = row.map(Self::map_profile_row).transpose()?;
    trace!(found = result.is_some(), "profile lookup by workspace");
    Ok(result)
  }

  /// Configuration/status reads include paused profiles. Display ordering is
  /// not run admission; collision checks still cover every configured scope.
  pub async fn get_configured_profile_by_workspace(&self, workspace_id: Uuid) -> GitSyncResult<Option<GitSyncProfile>> {
    sqlx::query(sqlx::AssertSqlSafe(format!(
      "{PROFILE_SELECT} WHERE p.workspace_id=$1 ORDER BY p.enabled DESC,p.created_at DESC,p.id DESC LIMIT 1"
    )))
    .bind(workspace_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?
    .map(Self::map_profile_row)
    .transpose()
  }

  /// Update mutable fields of a profile.
  #[instrument(skip(self))]
  pub async fn update_profile(&self, profile: &GitSyncProfile) -> GitSyncResult<GitSyncProfile> {
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    let current = Self::locked_profile_in(&mut tx, profile.id).await?;
    if current.manifest_path != profile.manifest_path {
      return Err(GitSyncStoreError::Validation(
        "Git-Sync manifest address is immutable".into(),
      ));
    }
    if current.credential_id != profile.credential_id {
      return Err(GitSyncStoreError::Validation(
        "profile update cannot attach a credential".into(),
      ));
    }
    let rotating: bool = sqlx::query_scalar(
      "SELECT EXISTS(SELECT 1 FROM git_token_rotation rotation
       JOIN git_sync_credentials c ON c.profile_id = rotation.profile_id
       WHERE c.id = $1 AND rotation.state = 'Rotating')",
    )
    .bind(profile.credential_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    if rotating {
      return Err(GitSyncStoreError::Validation(
        "credential rotation is in progress".into(),
      ));
    }
    if current.repo_url != profile.repo_url
      || current.branch != profile.branch
      || current.root_path != profile.root_path
    {
      Self::admit_profile_scope(&mut tx, profile).await?;
    }
    sqlx::query(
      r#"
            UPDATE git_sync_profiles
            SET repo_url = $2, branch = $3, root_path = $4,
                sync_direction = $5, trigger_mode = $6,
                polling_interval_secs = $7, cron_expression = $8,
                cron_timezone = $9, cron_misfire_policy = $10,
                auth_method = $11, credential_id = $12, enabled = $13,
                max_mirror_storage_mb = $14, office_sync_mode = $15, standalone_file_mode = $16, updated_at = now()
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
    .bind(profile.credential_id)
    .bind(profile.enabled)
    .bind(profile.max_mirror_storage_mb)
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
    .map_err(Self::map_db_err)?;

    Self::write_schedules_in(&mut tx, Some(&current), profile).await?;
    let result = Self::profile_in(&mut tx, profile.id).await?;
    tx.commit().await.map_err(Self::map_db_err)?;
    debug!(profile_id = %result.id, "git sync profile updated");
    Ok(result)
  }

  /// Delete a profile and all associated data (cascading).
  #[instrument(skip(self))]
  pub async fn delete_profile(&self, profile_id: Uuid) -> GitSyncResult<()> {
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    rehome_credentials_before_profile_deletion(&mut tx, &[profile_id])
      .await
      .map_err(Self::map_db_err)?;
    let result = sqlx::query("DELETE FROM git_sync_profiles WHERE id = $1")
      .bind(profile_id)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;

    if result.rows_affected() == 0 {
      return Err(GitSyncStoreError::NotFound);
    }
    tx.commit().await.map_err(Self::map_db_err)?;
    debug!("git sync profile deleted");
    Ok(())
  }
}
