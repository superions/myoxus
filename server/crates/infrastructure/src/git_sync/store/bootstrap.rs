// SPDX-License-Identifier: AGPL-3.0-or-later
//! Bootstrap attempt persistence for [`SqlxGitSyncStore`].

use sqlx::Row;
use tracing::instrument;
use uuid::Uuid;

use myoxus_application::git_sync::bootstrap::{
  BootstrapAttempt, BootstrapAttemptPhase, BootstrapPlan, BootstrapReport,
};

use super::SqlxGitSyncStore;
use super::types::{GitSyncResult, GitSyncStoreError};

impl SqlxGitSyncStore {
  fn parse_bootstrap_phase(value: &str) -> GitSyncResult<BootstrapAttemptPhase> {
    match value {
      "Prepared" => Ok(BootstrapAttemptPhase::Prepared),
      "RemoteApplied" => Ok(BootstrapAttemptPhase::RemoteApplied),
      "Completed" => Ok(BootstrapAttemptPhase::Completed),
      "Failed" => Ok(BootstrapAttemptPhase::Failed),
      _ => Err(GitSyncStoreError::InvalidEnum {
        field: "bootstrap_phase".into(),
        value: value.into(),
      }),
    }
  }

  fn map_bootstrap_attempt(row: sqlx::postgres::PgRow) -> GitSyncResult<BootstrapAttempt> {
    let report = serde_json::from_value::<BootstrapReport>(row.get("report"))
      .map_err(|error| GitSyncStoreError::Validation(format!("invalid persisted bootstrap report: {error}")))?;
    Ok(BootstrapAttempt {
      id: row.get("id"),
      profile_id: row.get("profile_id"),
      phase: Self::parse_bootstrap_phase(row.get("phase"))?,
      expected_remote_oid: row.get("expected_remote_oid"),
      observed_remote_oid: row.get("observed_remote_oid"),
      desired_tree_fingerprint: row.get("desired_tree_fingerprint"),
      report,
      error_class: row.get("error_class"),
      error_message: row.get("error_message"),
      created_at: row.get("created_at"),
      updated_at: row.get("updated_at"),
      completed_at: row.get("completed_at"),
    })
  }

  /// Admit one bootstrap only while the profile is disabled and no normal run
  /// can mutate the same state. The report is scrubbed and contains no content
  /// bytes or credentials.
  #[instrument(skip(self, report), fields(%profile_id, %attempt_id))]
  pub async fn create_bootstrap_attempt(
    &self,
    attempt_id: Uuid,
    profile_id: Uuid,
    expected_remote_oid: &str,
    report: &BootstrapReport,
  ) -> GitSyncResult<BootstrapAttempt> {
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    let enabled = sqlx::query_scalar::<_, bool>("SELECT enabled FROM git_sync_profiles WHERE id = $1 FOR UPDATE")
      .bind(profile_id)
      .fetch_optional(&mut *tx)
      .await
      .map_err(Self::map_db_err)?
      .ok_or(GitSyncStoreError::NotFound)?;
    if enabled {
      return Err(GitSyncStoreError::Validation(
        "Git-Sync profile must be disabled before bootstrap".into(),
      ));
    }
    let pending: bool = sqlx::query_scalar(
      "SELECT EXISTS(SELECT 1 FROM workspace_content_extract_targets e
      JOIN git_sync_profiles p ON p.workspace_id = e.target_workspace_id WHERE p.id = $1 AND e.git_sync_pending)",
    )
    .bind(profile_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    if pending {
      return Err(GitSyncStoreError::Validation("XWS_GIT_SYNC_HANDOFF_UNAVAILABLE".into()));
    }
    let unfinished = sqlx::query_scalar::<_, bool>(
      "SELECT EXISTS(
         SELECT 1 FROM git_sync_runs
         WHERE profile_id = $1 AND status IN ('Pending', 'Running')
       )",
    )
    .bind(profile_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    if unfinished {
      return Err(GitSyncStoreError::Validation(
        "Git-Sync profile has an unfinished normal run".into(),
      ));
    }
    let report_json = serde_json::to_value(report)
      .map_err(|error| GitSyncStoreError::Validation(format!("serialize bootstrap report: {error}")))?;
    let row = sqlx::query(
      "INSERT INTO git_sync_bootstrap_attempts
         (id, profile_id, phase, expected_remote_oid,
          desired_tree_fingerprint, report)
       VALUES ($1, $2, 'Prepared', $3, $4, $5)
       RETURNING id, profile_id, phase, expected_remote_oid,
         observed_remote_oid, desired_tree_fingerprint, report,
         error_class, error_message, created_at, updated_at, completed_at",
    )
    .bind(attempt_id)
    .bind(profile_id)
    .bind(expected_remote_oid)
    .bind(&report.desired_tree_fingerprint)
    .bind(report_json)
    .fetch_one(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    tx.commit().await.map_err(Self::map_db_err)?;
    Self::map_bootstrap_attempt(row)
  }

  #[instrument(skip(self))]
  pub async fn get_bootstrap_attempt(&self, attempt_id: Uuid) -> GitSyncResult<BootstrapAttempt> {
    let row = sqlx::query(
      "SELECT id, profile_id, phase, expected_remote_oid,
         observed_remote_oid, desired_tree_fingerprint, report,
         error_class, error_message, created_at, updated_at, completed_at
       FROM git_sync_bootstrap_attempts WHERE id = $1",
    )
    .bind(attempt_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?
    .ok_or(GitSyncStoreError::NotFound)?;
    Self::map_bootstrap_attempt(row)
  }

  /// Persist authenticated remote truth before any normal-state SQL mutation.
  #[instrument(skip(self))]
  pub async fn mark_bootstrap_remote_applied(
    &self,
    attempt_id: Uuid,
    observed_remote_oid: &str,
  ) -> GitSyncResult<BootstrapAttempt> {
    let row = sqlx::query(
      "UPDATE git_sync_bootstrap_attempts
       SET phase = 'RemoteApplied', observed_remote_oid = $2,
           error_class = NULL, error_message = NULL, updated_at = now()
       WHERE id = $1 AND phase = 'Prepared'
       RETURNING id, profile_id, phase, expected_remote_oid,
         observed_remote_oid, desired_tree_fingerprint, report,
         error_class, error_message, created_at, updated_at, completed_at",
    )
    .bind(attempt_id)
    .bind(observed_remote_oid)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?
    .ok_or_else(|| GitSyncStoreError::Validation("bootstrap attempt is not Prepared".into()))?;
    Self::map_bootstrap_attempt(row)
  }

  /// Atomically replace normal-state bindings/baselines and complete the audit.
  ///
  /// Release active paths before assigning replacements so swaps and moves cannot collide.
  #[instrument(skip(self, plan), fields(%attempt_id, %remote_oid))]
  pub async fn complete_bootstrap(
    &self,
    attempt_id: Uuid,
    remote_oid: &str,
    plan: &BootstrapPlan,
  ) -> GitSyncResult<BootstrapAttempt> {
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    let row = sqlx::query(
      "SELECT a.profile_id, a.phase, a.observed_remote_oid,
              a.desired_tree_fingerprint, p.enabled
       FROM git_sync_bootstrap_attempts a
       JOIN git_sync_profiles p ON p.id = a.profile_id
       WHERE a.id = $1
       FOR UPDATE OF a, p",
    )
    .bind(attempt_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_db_err)?
    .ok_or(GitSyncStoreError::NotFound)?;
    let profile_id: Uuid = row.get("profile_id");
    let phase: String = row.get("phase");
    let observed: Option<String> = row.get("observed_remote_oid");
    let fingerprint: String = row.get("desired_tree_fingerprint");
    let enabled: bool = row.get("enabled");
    if profile_id != plan.report.profile_id
      || phase != "RemoteApplied"
      || observed.as_deref() != Some(remote_oid)
      || fingerprint != plan.report.desired_tree_fingerprint
      || enabled
    {
      return Err(GitSyncStoreError::Validation(
        "bootstrap finalization guard does not match persisted remote truth".into(),
      ));
    }
    let unfinished = sqlx::query_scalar::<_, bool>(
      "SELECT EXISTS(
         SELECT 1 FROM git_sync_runs
         WHERE profile_id = $1 AND status IN ('Pending', 'Running')
       )",
    )
    .bind(profile_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    if unfinished {
      return Err(GitSyncStoreError::Validation(
        "normal Git-Sync run became active during bootstrap".into(),
      ));
    }

    sqlx::query(
      "UPDATE git_sync_bindings SET tombstone = true, updated_at = now() WHERE profile_id = $1 AND NOT tombstone",
    )
    .bind(profile_id)
    .execute(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;

    for binding in &plan.document_bindings {
      let result = sqlx::query(
        "INSERT INTO git_sync_document_bindings
           (id, profile_id, workspace_id, doc_id, sync_id, repo_path,
            last_commit_oid, content_hash, structure_hash, baseline_repo_path,
            baseline_myoxus_path, source_format, source_blob_key, tombstone,
            created_at, updated_at)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,false,$14,now())
         ON CONFLICT (id, binding_kind) DO UPDATE SET
           repo_path = EXCLUDED.repo_path,
           last_commit_oid = EXCLUDED.last_commit_oid,
           content_hash = EXCLUDED.content_hash,
           structure_hash = EXCLUDED.structure_hash,
           baseline_repo_path = EXCLUDED.baseline_repo_path,
           baseline_myoxus_path = EXCLUDED.baseline_myoxus_path,
           source_format = EXCLUDED.source_format,
           source_blob_key = EXCLUDED.source_blob_key,
           tombstone = false,
           updated_at = now()
         WHERE git_sync_document_bindings.profile_id = EXCLUDED.profile_id
           AND git_sync_document_bindings.workspace_id = EXCLUDED.workspace_id
           AND git_sync_document_bindings.doc_id = EXCLUDED.doc_id
           AND git_sync_document_bindings.sync_id = EXCLUDED.sync_id",
      )
      .bind(binding.id)
      .bind(binding.profile_id)
      .bind(binding.workspace_id)
      .bind(binding.doc_id)
      .bind(binding.sync_id)
      .bind(&binding.repo_path)
      .bind(remote_oid)
      .bind(&binding.content_hash)
      .bind(&binding.structure_hash)
      .bind(&binding.baseline_repo_path)
      .bind(&binding.baseline_myoxus_path)
      .bind(binding.source_format.as_str())
      .bind(&binding.source_blob_key)
      .bind(binding.created_at)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
      if result.rows_affected() != 1 {
        return Err(GitSyncStoreError::Validation(format!(
          "document binding {} conflicts with persisted ownership",
          binding.id
        )));
      }
    }
    for baseline in &plan.document_baselines {
      let result = sqlx::query(
        "UPDATE git_sync_document_bindings
         SET (baseline_content_hash, baseline_commit_oid, baseline_myoxus_updated_at, baseline_captured_at) = ($2, $3, $4, $5)
         WHERE id = $1 AND profile_id = $6",
      )
      .bind(baseline.binding_id)
      .bind(&baseline.content_hash)
      .bind(remote_oid)
      .bind(baseline.myoxus_updated_at)
      .bind(baseline.captured_at)
      .bind(profile_id)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
      if result.rows_affected() != 1 {
        return Err(GitSyncStoreError::NotFound);
      }
    }
    for binding in &plan.file_bindings {
      let result = sqlx::query(
        "INSERT INTO git_sync_file_bindings
           (id, profile_id, workspace_id, blob_key, repo_path,
            content_hash, mime_type, file_size, tombstoned, created_at, updated_at)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,false,$9,now())
         ON CONFLICT (id, binding_kind) DO UPDATE SET
           blob_key = EXCLUDED.blob_key,
           repo_path = EXCLUDED.repo_path,
           content_hash = EXCLUDED.content_hash,
           mime_type = EXCLUDED.mime_type,
           file_size = EXCLUDED.file_size,
           tombstoned = false,
           updated_at = now()
         WHERE git_sync_file_bindings.profile_id = EXCLUDED.profile_id
           AND git_sync_file_bindings.workspace_id = EXCLUDED.workspace_id",
      )
      .bind(binding.id)
      .bind(binding.profile_id)
      .bind(binding.workspace_id)
      .bind(&binding.blob_key)
      .bind(&binding.repo_path)
      .bind(&binding.content_hash)
      .bind(&binding.mime_type)
      .bind(binding.file_size)
      .bind(binding.created_at)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
      if result.rows_affected() != 1 {
        return Err(GitSyncStoreError::Validation(format!(
          "file binding {} conflicts with persisted ownership",
          binding.id
        )));
      }
    }
    sqlx::query("DELETE FROM git_sync_file_baselines WHERE profile_id = $1")
      .bind(profile_id)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
    for baseline in &plan.file_baselines {
      sqlx::query(
        "INSERT INTO git_sync_file_baselines
           (id, profile_id, blob_key, repo_path, content_hash, commit_oid, synced_at)
         VALUES ($1,$2,$3,$4,$5,$6,$7)",
      )
      .bind(baseline.id)
      .bind(baseline.profile_id)
      .bind(&baseline.blob_key)
      .bind(&baseline.repo_path)
      .bind(&baseline.content_hash)
      .bind(remote_oid)
      .bind(baseline.synced_at)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
    }

    sqlx::query(
      "UPDATE git_sync_profiles
       SET force_full_projection = FALSE, updated_at = now()
       WHERE id = $1 AND force_full_projection = TRUE",
    )
    .bind(profile_id)
    .execute(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;

    let result = sqlx::query(
      "UPDATE git_sync_bootstrap_attempts
       SET phase = 'Completed', completed_at = now(), updated_at = now()
       WHERE id = $1 AND phase = 'RemoteApplied'
       RETURNING id, profile_id, phase, expected_remote_oid,
         observed_remote_oid, desired_tree_fingerprint, report,
         error_class, error_message, created_at, updated_at, completed_at",
    )
    .bind(attempt_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    tx.commit().await.map_err(Self::map_db_err)?;
    Self::map_bootstrap_attempt(result)
  }

  #[instrument(skip(self, message))]
  pub async fn fail_bootstrap_attempt(
    &self,
    attempt_id: Uuid,
    class: &str,
    message: &str,
  ) -> GitSyncResult<BootstrapAttempt> {
    let row = sqlx::query(
      "UPDATE git_sync_bootstrap_attempts
       SET phase = 'Failed', error_class = $2, error_message = $3,
           observed_remote_oid = NULL, completed_at = NULL, updated_at = now()
       WHERE id = $1 AND phase = 'Prepared'
       RETURNING id, profile_id, phase, expected_remote_oid,
         observed_remote_oid, desired_tree_fingerprint, report,
         error_class, error_message, created_at, updated_at, completed_at",
    )
    .bind(attempt_id)
    .bind(class)
    .bind(message)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?
    .ok_or_else(|| GitSyncStoreError::Validation("bootstrap attempt cannot transition to Failed".into()))?;
    Self::map_bootstrap_attempt(row)
  }

  /// Attach a scrubbed diagnostic while preserving the resumable saga phase.
  #[instrument(skip(self, message))]
  pub async fn record_bootstrap_error(&self, attempt_id: Uuid, class: &str, message: &str) -> GitSyncResult<()> {
    let result = sqlx::query(
      "UPDATE git_sync_bootstrap_attempts
       SET error_class = $2, error_message = $3, updated_at = now()
       WHERE id = $1 AND phase IN ('Prepared', 'RemoteApplied')",
    )
    .bind(attempt_id)
    .bind(class)
    .bind(message)
    .execute(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    if result.rows_affected() != 1 {
      return Err(GitSyncStoreError::Validation(
        "bootstrap attempt is not recoverable".into(),
      ));
    }
    Ok(())
  }
}
