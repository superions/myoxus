// SPDX-License-Identifier: AGPL-3.0-or-later
//! [`GitSyncReconciliationStore`] implementation for [`SqlxGitSyncStore`].

use sqlx::Row;
use uuid::Uuid;

use myoxus_application::git_sync::{
  GitSyncReconciliationInventory, GitSyncReconciliationPlan, GitSyncReconciliationStore,
  GitSyncReconciliationStoreError, ReconciliationDocument,
};
use myoxus_domain::git_sync::GitSyncVersionLink;

use super::SqlxGitSyncStore;
use super::types::{GitSyncResult, GitSyncStoreError};

#[async_trait::async_trait]
impl GitSyncReconciliationStore for SqlxGitSyncStore {
  async fn inventory(
    &self,
    profile_id: Uuid,
  ) -> Result<GitSyncReconciliationInventory, GitSyncReconciliationStoreError> {
    let profile = self
      .get_profile(profile_id)
      .await
      .map_err(map_reconciliation_store_error)?;
    self
      .assert_bound_documents_in_workspace(&profile)
      .await
      .map_err(map_reconciliation_store_error)?;
    self
      .assert_bound_files_in_workspace(&profile)
      .await
      .map_err(map_reconciliation_store_error)?;
    let scope = self
      .writer_scope(&profile)
      .await
      .map_err(map_reconciliation_store_error)?;
    let running = sqlx::query_scalar::<_, bool>(
      "SELECT EXISTS(SELECT 1 FROM git_sync_runs WHERE profile_id = $1 AND status = 'Running')",
    )
    .bind(profile_id)
    .fetch_one(&self.pool)
    .await
    .map_err(|error| GitSyncReconciliationStoreError::Storage(error.to_string()))?;
    if running {
      return Err(GitSyncReconciliationStoreError::RunningSync);
    }
    let document_rows = sqlx::query(
      "SELECT id, title, updated_at FROM docs
       WHERE workspace_id = $1 AND deleted_at IS NULL AND is_workspace_root = false
       ORDER BY id",
    )
    .bind(profile.workspace_id)
    .fetch_all(&self.pool)
    .await
    .map_err(|error| GitSyncReconciliationStoreError::Storage(error.to_string()))?;
    let documents = document_rows
      .into_iter()
      .map(|row| ReconciliationDocument {
        id: row.get("id"),
        title: row.get("title"),
        updated_at: row.get("updated_at"),
      })
      .collect();
    let bindings = self
      .get_bindings_by_profile(profile_id)
      .await
      .map_err(map_reconciliation_store_error)?;
    for binding in &bindings {
      if scope
        .excludes(&binding.repo_path)
        .map_err(|error| GitSyncReconciliationStoreError::Conflict(error.to_string()))?
      {
        return Err(GitSyncReconciliationStoreError::Conflict(
          "active document binding enters a delegated scope".into(),
        ));
      }
    }
    let tombstoned_binding_rows = sqlx::query(
      r#"
      SELECT id, profile_id, workspace_id, doc_id, sync_id, repo_path,
             last_commit_oid, content_hash, structure_hash, tombstone,
             created_at, updated_at
      FROM git_sync_document_bindings
      WHERE profile_id = $1 AND tombstone = true
      ORDER BY created_at, id
      "#,
    )
    .bind(profile_id)
    .fetch_all(&self.pool)
    .await
    .map_err(|error| GitSyncReconciliationStoreError::Storage(error.to_string()))?;
    let tombstoned_bindings = tombstoned_binding_rows
      .into_iter()
      .map(Self::map_binding_row)
      .collect::<GitSyncResult<Vec<_>>>()
      .map_err(map_reconciliation_store_error)?;
    let tombstoned_bindings = tombstoned_bindings
      .into_iter()
      .filter_map(|binding| match scope.excludes(&binding.repo_path) {
        Ok(false) => Some(Ok(binding)),
        Ok(true) => None,
        Err(error) => Some(Err(GitSyncReconciliationStoreError::Conflict(error.to_string()))),
      })
      .collect::<Result<Vec<_>, _>>()?;
    let baselines = self
      .get_baselines_by_profile(profile_id)
      .await
      .map_err(map_reconciliation_store_error)?;
    let file_bindings = self
      .get_file_bindings_by_profile(profile_id)
      .await
      .map_err(map_reconciliation_store_error)?;
    for binding in &file_bindings {
      if !binding.tombstoned
        && scope
          .excludes(&binding.repo_path)
          .map_err(|error| GitSyncReconciliationStoreError::Conflict(error.to_string()))?
      {
        return Err(GitSyncReconciliationStoreError::Conflict(
          "active file binding enters a delegated scope".into(),
        ));
      }
    }
    let file_bindings = file_bindings
      .into_iter()
      .filter_map(|binding| match scope.excludes(&binding.repo_path) {
        Ok(false) => Some(Ok(binding)),
        Ok(true) => None,
        Err(error) => Some(Err(GitSyncReconciliationStoreError::Conflict(error.to_string()))),
      })
      .collect::<Result<Vec<_>, _>>()?;
    let file_baselines = self
      .get_file_baselines_by_profile(profile_id)
      .await
      .map_err(map_reconciliation_store_error)?;
    let run_rows = sqlx::query(
      r#"
      SELECT id, profile_id, direction, trigger_source, scheduled_for, status, started_at, finished_at,
             commit_before, commit_after, observed_remote_oid,
             reconciliation_required, reconciliation_reason,
             docs_created, docs_updated, docs_deleted, conflicts_found,
             error_message, error_class, job_id
      FROM git_sync_runs WHERE profile_id = $1 ORDER BY started_at, id
      "#,
    )
    .bind(profile_id)
    .fetch_all(&self.pool)
    .await
    .map_err(|error| GitSyncReconciliationStoreError::Storage(error.to_string()))?;
    let runs = run_rows
      .into_iter()
      .map(Self::map_run_row)
      .collect::<GitSyncResult<Vec<_>>>()
      .map_err(map_reconciliation_store_error)?;
    let link_rows = sqlx::query(
      r#"
      SELECT id, profile_id, run_id, sync_object_kind, sync_object_id,
             direction, git_commit_oid, myoxus_history_id, repo_path,
             content_hash, created_at
      FROM git_sync_version_links WHERE profile_id = $1 ORDER BY created_at, id
      "#,
    )
    .bind(profile_id)
    .fetch_all(&self.pool)
    .await
    .map_err(|error| GitSyncReconciliationStoreError::Storage(error.to_string()))?;
    let version_links = link_rows
      .into_iter()
      .map(|row| GitSyncVersionLink {
        id: row.get("id"),
        profile_id: row.get("profile_id"),
        run_id: row.get("run_id"),
        sync_object_kind: row.get("sync_object_kind"),
        sync_object_id: row.get("sync_object_id"),
        direction: row.get("direction"),
        git_commit_oid: row.get("git_commit_oid"),
        myoxus_history_id: row.get("myoxus_history_id"),
        repo_path: row.get("repo_path"),
        content_hash: row.get("content_hash"),
        created_at: row.get("created_at"),
      })
      .collect::<Vec<_>>();
    let version_links = version_links
      .into_iter()
      .filter_map(|link| match scope.excludes(&link.repo_path) {
        Ok(true) => None,
        Ok(false) => Some(Ok(link)),
        Err(error) => Some(Err(GitSyncReconciliationStoreError::Conflict(error.to_string()))),
      })
      .collect::<Result<Vec<_>, _>>()?;
    Ok(GitSyncReconciliationInventory {
      profile,
      scope,
      documents,
      bindings,
      tombstoned_bindings,
      baselines,
      file_bindings,
      file_baselines,
      runs,
      version_links,
    })
  }

  async fn apply(&self, plan: GitSyncReconciliationPlan) -> Result<(), GitSyncReconciliationStoreError> {
    if !plan.unresolved_remote_documents.is_empty() {
      return Err(GitSyncReconciliationStoreError::Conflict(format!(
        "reconciliation has {} unresolved remote document(s)",
        plan.unresolved_remote_documents.len()
      )));
    }
    let mut tx = self
      .pool
      .begin()
      .await
      .map_err(|error| GitSyncReconciliationStoreError::Storage(error.to_string()))?;
    let profile =
      sqlx::query("SELECT workspace_id, enabled, updated_at FROM git_sync_profiles WHERE id = $1 FOR UPDATE")
        .bind(plan.profile_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| GitSyncReconciliationStoreError::Storage(error.to_string()))?
        .ok_or(GitSyncReconciliationStoreError::NotFound)?;
    if profile.get::<bool, _>("enabled") {
      return Err(GitSyncReconciliationStoreError::ProfileEnabled);
    }
    if profile.get::<chrono::DateTime<chrono::Utc>, _>("updated_at") != plan.profile_updated_at {
      return Err(GitSyncReconciliationStoreError::Conflict(
        "profile changed after the reconciliation inventory was captured".to_string(),
      ));
    }
    let workspace_id = profile.get::<Uuid, _>("workspace_id");
    if plan.report.profile_id != plan.profile_id
      || plan.report.workspace_id != workspace_id
      || plan.report.remote_oid != plan.expected_remote_oid
    {
      return Err(GitSyncReconciliationStoreError::Conflict(
        "reconciliation report does not match the locked profile or remote revision".to_string(),
      ));
    }
    let running = sqlx::query_scalar::<_, bool>(
      "SELECT EXISTS(SELECT 1 FROM git_sync_runs WHERE profile_id = $1 AND status = 'Running')",
    )
    .bind(plan.profile_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| GitSyncReconciliationStoreError::Storage(error.to_string()))?;
    if running {
      return Err(GitSyncReconciliationStoreError::RunningSync);
    }

    let mut actual_changes = 0_u64;
    for adoption in &plan.binding_adoptions {
      let binding = &adoption.binding;
      if binding.profile_id != plan.profile_id
        || binding.workspace_id != workspace_id
        || binding.tombstone
        || adoption.baseline.binding_id != binding.id
        || binding.last_commit_oid.as_deref() != Some(plan.expected_remote_oid.as_str())
        || adoption.baseline.commit_oid != plan.expected_remote_oid
        || binding.content_hash.as_deref() != Some(adoption.baseline.content_hash.as_str())
      {
        return Err(GitSyncReconciliationStoreError::Conflict(format!(
          "binding adoption {} has inconsistent ownership or revision",
          binding.doc_id
        )));
      }
      let existing = sqlx::query(
        r#"
        SELECT id, workspace_id, doc_id, sync_id, repo_path, last_commit_oid,
               content_hash, structure_hash, tombstone
        FROM git_sync_document_bindings
        WHERE profile_id = $1
          AND (id = $2 OR doc_id = $3 OR sync_id = $4 OR repo_path = $5)
        ORDER BY id
        "#,
      )
      .bind(plan.profile_id)
      .bind(binding.id)
      .bind(binding.doc_id)
      .bind(binding.sync_id)
      .bind(&binding.repo_path)
      .fetch_all(&mut *tx)
      .await
      .map_err(|error| GitSyncReconciliationStoreError::Storage(error.to_string()))?;
      if existing.is_empty() {
        let inserted = sqlx::query(
          r#"
          INSERT INTO git_sync_document_bindings
            (id, profile_id, workspace_id, doc_id, sync_id, repo_path,
             last_commit_oid, content_hash, structure_hash, tombstone)
          SELECT $1, $2, $3, $4, $5, $6, $7, $8, $9, false
          WHERE EXISTS (
            SELECT 1 FROM docs
            WHERE id = $4 AND workspace_id = $3 AND deleted_at IS NULL
              AND is_workspace_root = false
          )
          "#,
        )
        .bind(binding.id)
        .bind(plan.profile_id)
        .bind(binding.workspace_id)
        .bind(binding.doc_id)
        .bind(binding.sync_id)
        .bind(&binding.repo_path)
        .bind(&binding.last_commit_oid)
        .bind(&binding.content_hash)
        .bind(&binding.structure_hash)
        .execute(&mut *tx)
        .await
        .map_err(|error| {
          GitSyncReconciliationStoreError::Conflict(format!("binding adoption {} failed: {error}", binding.doc_id))
        })?;
        if inserted.rows_affected() != 1 {
          return Err(GitSyncReconciliationStoreError::Conflict(format!(
            "document {} is no longer an active workspace document",
            binding.doc_id
          )));
        }
        actual_changes += 1;
      } else if existing.len() != 1
        || existing[0].get::<Uuid, _>("id") != binding.id
        || existing[0].get::<Uuid, _>("workspace_id") != binding.workspace_id
        || existing[0].get::<Uuid, _>("doc_id") != binding.doc_id
        || existing[0].get::<Uuid, _>("sync_id") != binding.sync_id
        || existing[0].get::<String, _>("repo_path") != binding.repo_path
        || existing[0].get::<Option<String>, _>("last_commit_oid") != binding.last_commit_oid
        || existing[0].get::<Option<String>, _>("content_hash") != binding.content_hash
        || existing[0].get::<Option<String>, _>("structure_hash") != binding.structure_hash
        || existing[0].get::<bool, _>("tombstone")
      {
        return Err(GitSyncReconciliationStoreError::Conflict(format!(
          "binding adoption {} conflicts with current binding identity",
          binding.doc_id
        )));
      }

      let baseline = &adoption.baseline;
      let changed = sqlx::query(
        r#"
        UPDATE git_sync_document_bindings
         SET (baseline_content_hash, baseline_commit_oid, baseline_myoxus_updated_at, baseline_captured_at) = ($2, $3, $4, $5)
         WHERE id = $1
           AND (baseline_content_hash, baseline_commit_oid, baseline_myoxus_updated_at) IS DISTINCT FROM ($2, $3, $4)
        "#,
      )
      .bind(baseline.binding_id)
      .bind(&baseline.content_hash)
      .bind(&baseline.commit_oid)
      .bind(baseline.myoxus_updated_at)
      .bind(baseline.captured_at)
      .execute(&mut *tx)
      .await
      .map_err(|error| GitSyncReconciliationStoreError::Storage(error.to_string()))?;
      actual_changes += changed.rows_affected();
    }
    let mut effective_binding_updates = Vec::new();
    for binding in &plan.binding_updates {
      let current = sqlx::query(
        "SELECT repo_path, last_commit_oid, content_hash, structure_hash
         FROM git_sync_document_bindings WHERE id = $1 AND profile_id = $2",
      )
      .bind(binding.id)
      .bind(plan.profile_id)
      .fetch_optional(&mut *tx)
      .await
      .map_err(|error| GitSyncReconciliationStoreError::Storage(error.to_string()))?
      .ok_or_else(|| {
        GitSyncReconciliationStoreError::Conflict(format!("binding {} disappeared during reconciliation", binding.id))
      })?;
      if current.get::<String, _>("repo_path") != binding.repo_path
        || current.get::<Option<String>, _>("last_commit_oid") != binding.last_commit_oid
        || current.get::<Option<String>, _>("content_hash") != binding.content_hash
        || current.get::<Option<String>, _>("structure_hash") != binding.structure_hash
      {
        effective_binding_updates.push(binding);
      }
    }

    // Move every changing binding through a transaction-local unique path.
    // This permits safe path swaps while the cross-kind ownership trigger
    // continues to enforce uniqueness after every row update.
    for binding in &effective_binding_updates {
      let temporary_path = format!(".myoxus-reconcile/{}.pending", binding.id);
      let changed = sqlx::query(
        "UPDATE git_sync_document_bindings SET repo_path = $3, updated_at = now()
         WHERE id = $1 AND profile_id = $2",
      )
      .bind(binding.id)
      .bind(plan.profile_id)
      .bind(temporary_path)
      .execute(&mut *tx)
      .await
      .map_err(|error| GitSyncReconciliationStoreError::Storage(error.to_string()))?;
      if changed.rows_affected() != 1 {
        return Err(GitSyncReconciliationStoreError::Conflict(format!(
          "binding {} disappeared during reconciliation",
          binding.id
        )));
      }
    }
    for binding in &effective_binding_updates {
      let changed = sqlx::query(
        "UPDATE git_sync_document_bindings
         SET repo_path = $3, last_commit_oid = $4, content_hash = $5,
             structure_hash = $6, updated_at = now()
         WHERE id = $1 AND profile_id = $2",
      )
      .bind(binding.id)
      .bind(plan.profile_id)
      .bind(&binding.repo_path)
      .bind(&binding.last_commit_oid)
      .bind(&binding.content_hash)
      .bind(&binding.structure_hash)
      .execute(&mut *tx)
      .await
      .map_err(|error| GitSyncReconciliationStoreError::Storage(error.to_string()))?;
      actual_changes += changed.rows_affected();
    }
    for binding_id in &plan.baseline_deletes {
      let changed = sqlx::query(
        "UPDATE git_sync_document_bindings
         SET (baseline_content_hash, baseline_commit_oid, baseline_myoxus_updated_at, baseline_captured_at) = (NULL, NULL, NULL, NULL)
         WHERE id = $1 AND profile_id = $2 AND baseline_content_hash IS NOT NULL",
      )
      .bind(binding_id)
      .bind(plan.profile_id)
      .execute(&mut *tx)
      .await
      .map_err(|error| GitSyncReconciliationStoreError::Storage(error.to_string()))?;
      actual_changes += changed.rows_affected();
    }
    for baseline in &plan.baseline_upserts {
      let changed = sqlx::query(
        r#"
        UPDATE git_sync_document_bindings
         SET (baseline_content_hash, baseline_commit_oid, baseline_myoxus_updated_at, baseline_captured_at) = ($2, $3, $4, $5)
         WHERE id = $1 AND profile_id = $6
           AND (baseline_content_hash, baseline_commit_oid, baseline_myoxus_updated_at) IS DISTINCT FROM ($2, $3, $4)
        "#,
      )
      .bind(baseline.binding_id)
      .bind(&baseline.content_hash)
      .bind(&baseline.commit_oid)
      .bind(baseline.myoxus_updated_at)
      .bind(baseline.captured_at)
      .bind(plan.profile_id)
      .execute(&mut *tx)
      .await
      .map_err(|error| GitSyncReconciliationStoreError::Storage(error.to_string()))?;
      actual_changes += changed.rows_affected();
    }
    for baseline in &plan.file_baseline_updates {
      let changed = sqlx::query(
        "UPDATE git_sync_file_baselines SET commit_oid = NULL, synced_at = now()
         WHERE id = $1 AND profile_id = $2 AND commit_oid IS NOT NULL",
      )
      .bind(baseline.id)
      .bind(plan.profile_id)
      .execute(&mut *tx)
      .await
      .map_err(|error| GitSyncReconciliationStoreError::Storage(error.to_string()))?;
      actual_changes += changed.rows_affected();
    }
    if !plan.version_link_clear_commits.is_empty() {
      let changed = sqlx::query(
        "UPDATE git_sync_version_links SET git_commit_oid = NULL
         WHERE profile_id = $1 AND id = ANY($2) AND git_commit_oid IS NOT NULL",
      )
      .bind(plan.profile_id)
      .bind(&plan.version_link_clear_commits)
      .execute(&mut *tx)
      .await
      .map_err(|error| GitSyncReconciliationStoreError::Storage(error.to_string()))?;
      actual_changes += changed.rows_affected();
    }
    if !plan.completed_reconciliation_runs.is_empty() {
      let valid = sqlx::query_scalar::<_, i64>(
        r#"
        SELECT COUNT(*) FROM git_sync_runs
        WHERE profile_id = $1 AND id = ANY($2)
          AND (
            (
              status = 'Failed' AND reconciliation_required = true
              AND observed_remote_oid = $3
            )
            OR (
              status = 'Completed' AND reconciliation_required = false
              AND observed_remote_oid = $3 AND commit_after = $3
            )
          )
        "#,
      )
      .bind(plan.profile_id)
      .bind(&plan.completed_reconciliation_runs)
      .bind(&plan.expected_remote_oid)
      .fetch_one(&mut *tx)
      .await
      .map_err(|error| GitSyncReconciliationStoreError::Storage(error.to_string()))?;
      if valid != plan.completed_reconciliation_runs.len() as i64 {
        return Err(GitSyncReconciliationStoreError::Conflict(
          "reconciliation-required run changed after inventory".to_string(),
        ));
      }
      let changed = sqlx::query(
        r#"
        UPDATE git_sync_runs
        SET status = 'Completed', finished_at = COALESCE(finished_at, now()),
            commit_after = $3, reconciliation_required = false,
            reconciliation_reason = NULL, error_message = NULL, error_class = NULL
        WHERE profile_id = $1 AND id = ANY($2)
          AND status = 'Failed' AND reconciliation_required = true
          AND observed_remote_oid = $3
        "#,
      )
      .bind(plan.profile_id)
      .bind(&plan.completed_reconciliation_runs)
      .bind(&plan.expected_remote_oid)
      .execute(&mut *tx)
      .await
      .map_err(|error| GitSyncReconciliationStoreError::Storage(error.to_string()))?;
      actual_changes += changed.rows_affected();
    }
    if actual_changes > 0 {
      let report = serde_json::to_value(&plan.report)
        .map_err(|error| GitSyncReconciliationStoreError::Storage(error.to_string()))?;
      sqlx::query(
        r#"
        INSERT INTO admin_audit_log
          (event_key, category, target_type, target_id, target_label,
           new_value, actor_user_id, actor_label, metadata, actor_kind)
        VALUES
          ('git_sync.reconcile.apply', 'workspace', 'git_sync_profile',
           $1, 'Git-Sync profile', $2, NULL, 'myoxus-cli',
           jsonb_build_object('remoteOid', $3, 'changedRows', $4), 'system')
        "#,
      )
      .bind(plan.profile_id.to_string())
      .bind(report)
      .bind(&plan.expected_remote_oid)
      .bind(actual_changes as i64)
      .execute(&mut *tx)
      .await
      .map_err(|error| GitSyncReconciliationStoreError::Storage(error.to_string()))?;
    }
    tx.commit()
      .await
      .map_err(|error| GitSyncReconciliationStoreError::Storage(error.to_string()))?;
    Ok(())
  }
}

fn map_reconciliation_store_error(error: GitSyncStoreError) -> GitSyncReconciliationStoreError {
  match error {
    GitSyncStoreError::NotFound => GitSyncReconciliationStoreError::NotFound,
    GitSyncStoreError::Validation(message) => GitSyncReconciliationStoreError::Conflict(message),
    GitSyncStoreError::Database(error) => GitSyncReconciliationStoreError::Storage(error.to_string()),
    other => GitSyncReconciliationStoreError::Storage(other.to_string()),
  }
}
