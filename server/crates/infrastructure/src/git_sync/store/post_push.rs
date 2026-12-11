// SPDX-License-Identifier: AGPL-3.0-or-later
//! Atomic post-push commit, blob promotion, and reconciliation-flag persistence.

use sqlx::Row;
use tracing::instrument;
use uuid::Uuid;

use myoxus_application::git_sync::finalization::GitSyncPostPushPlan;
use myoxus_domain::git_sync::GitSyncRun;

use crate::document_metadata::initial_sync_audit::{
  ImportedWorkspaceDocumentCreate, ensure_imported_workspace_document_at, workspace_document_first_create_lock_key,
};

use super::types::{GitSyncBlobPromotion, GitSyncPostPushCommit, GitSyncResult, GitSyncStoreError, parse_run_status};
use super::{SqlxGitSyncStore, conflict_observation};

impl SqlxGitSyncStore {
  /// Commit every normal Myoxus-side result after remote Git truth has been
  /// verified. No network, blob or conversion I/O belongs in this transaction.
  #[instrument(skip(self, plan), fields(run_id = %plan.run.id, profile_id = %plan.run.profile_id))]
  pub async fn commit_post_push(&self, plan: &GitSyncPostPushPlan) -> GitSyncResult<GitSyncPostPushCommit> {
    plan.validate().map_err(GitSyncStoreError::Validation)?;
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    let admitted = sqlx::query_scalar::<_, Uuid>(
      "SELECT r.id FROM git_sync_runs r
       JOIN git_sync_profiles p ON p.id = r.profile_id
       WHERE r.id = $1 AND r.profile_id = $2 AND r.status = 'Running'
         AND r.job_id = $3 AND p.workspace_id = $4
       FOR UPDATE",
    )
    .bind(plan.run.id)
    .bind(plan.run.profile_id)
    .bind(&plan.expected_job_id)
    .bind(plan.workspace_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    if admitted.is_none() {
      return Err(GitSyncStoreError::NotFound);
    }

    // Native creates publish their root directory entry and registration in this
    // same final transaction. Reuse the sync writer's first-create → sorted
    // root/leaf lock order before acquiring individual SQL document rows.
    let ids = plan
      .document_upserts
      .iter()
      .map(|document| document.doc_id)
      .collect::<std::collections::BTreeSet<_>>();
    for id in &ids {
      sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1)::bigint)")
        .bind(workspace_document_first_create_lock_key(
          plan.workspace_id,
          &id.to_string(),
        ))
        .execute(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
    }
    if !ids.is_empty() {
      let mut locked = ids.into_iter().collect::<Vec<_>>();
      locked.push(plan.workspace_id);
      crate::doc::SqlxDocStore::lock_page_lifecycle_document_set(&mut tx, plan.workspace_id, &locked)
        .await
        .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;
    }

    let mut docs_created = plan.run.docs_created;
    let mut docs_updated = plan.run.docs_updated;
    let mut docs_deleted = plan.run.docs_deleted;
    let mut document_conflicts_created = 0;
    let mut file_conflicts_created = 0;
    for document in &plan.document_upserts {
      let existing_doc =
        sqlx::query_as::<_, (Uuid, String)>("SELECT workspace_id, doc_kind FROM docs WHERE id = $1 FOR UPDATE")
          .bind(document.doc_id)
          .fetch_optional(&mut *tx)
          .await
          .map_err(Self::map_db_err)?;
      if let Some((existing_workspace, existing_doc_kind)) = existing_doc {
        if existing_workspace != plan.workspace_id {
          return Err(GitSyncStoreError::Validation(format!(
            "document {} already belongs to another workspace",
            document.doc_id
          )));
        }
        let kind = myoxus_domain::entities::DocKind::from_storage(&existing_doc_kind);
        if !matches!(
          kind,
          myoxus_domain::entities::DocKind::Content | myoxus_domain::entities::DocKind::Template
        ) {
          return Err(GitSyncStoreError::Validation(format!(
            "document {} has protected doc_kind={} and cannot be overwritten by git sync",
            document.doc_id,
            kind.as_str()
          )));
        }
        if document.expected_create {
          // R2: When a planned CreateInMyoxus collides with an existing row in
          // the same workspace, `WorkspaceAction::CreateDoc` alone is not enough —
          // enforce `DocAction::Update` for the actor before allowing an overwrite.
          let permissions = myoxus_application::permission::PermissionService::new(std::sync::Arc::new(
            crate::auth::SqlxAuthStore::from_pool(self.pool.clone()),
          ));
          let roles = permissions
            .effective_doc_roles(document.actor_user_id, plan.workspace_id, &[document.doc_id])
            .await
            .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;
          let can_update = roles
            .get(&document.doc_id)
            .is_some_and(|role| role.can(myoxus_domain::permission::DocAction::Update));
          if !can_update {
            return Err(GitSyncStoreError::Validation(format!(
              "document {} already exists and actor lacks DocAction::Update",
              document.doc_id
            )));
          }
        }
      }
      let document_result = ensure_imported_workspace_document_at(
        &mut tx,
        ImportedWorkspaceDocumentCreate {
          doc_id: document.doc_id,
          workspace_id: document.workspace_id,
          title: &document.title,
          actor_user_id: document.actor_user_id,
          client_format: "myoxus-git-sync-import",
          provenance: &document.provenance,
          update_existing_title: true,
        },
        Some(document.observed_at),
      )
      .await
      .map_err(Self::map_db_err)?;
      match (document.expected_create, document_result.created) {
        (true, false) => {
          docs_created = docs_created.saturating_sub(1);
          docs_updated = docs_updated.saturating_add(1);
        }
        (false, true) => {
          docs_updated = docs_updated.saturating_sub(1);
          docs_created = docs_created.saturating_add(1);
        }
        _ => {}
      }
      crate::document_metadata::reject_guide_content_write(&mut tx, document.doc_id)
        .await
        .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;
      let snapshot_result = sqlx::query(
        "INSERT INTO doc_snapshots (doc_id, workspace_id, payload, last_sequence, updated_at)
         VALUES ($1, $2, $3, 1, $4)
         ON CONFLICT (doc_id) DO UPDATE
           SET payload = EXCLUDED.payload, updated_at = EXCLUDED.updated_at
         WHERE doc_snapshots.workspace_id = EXCLUDED.workspace_id",
      )
      .bind(document.doc_id)
      .bind(document.workspace_id)
      .bind(&document.payload)
      .bind(document.observed_at)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
      if snapshot_result.rows_affected() != 1 {
        return Err(GitSyncStoreError::Validation(format!(
          "snapshot {} conflicts with existing workspace ownership",
          document.doc_id
        )));
      }
      if document_result.created {
        let root_state = crate::doc::SqlxDocStore::load_full_doc_in_tx(&mut tx, plan.workspace_id, plan.workspace_id)
          .await
          .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;
        let root = crate::doc::SqlxDocStore::register_created_page_in_tx(
          &mut tx,
          plan.workspace_id,
          document.doc_id,
          &document.doc_id.to_string(),
          &document.title,
          myoxus_domain::entities::DocKind::Content,
          document.observed_at,
          &root_state,
        )
        .await
        .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;
        crate::doc::SqlxDocStore::append_workspace_doc_broadcast_outbox(
          &mut tx,
          document.doc_id,
          plan.workspace_id,
          Some(document.actor_user_id),
          "page_registration",
          std::slice::from_ref(&root),
        )
        .await
        .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;
      }
    }
    for doc_id in &plan.document_deletes {
      let deleted = sqlx::query(
        "UPDATE docs SET deleted_at = now(), updated_at = now()
         WHERE id = $1 AND workspace_id = $2 AND deleted_at IS NULL",
      )
      .bind(doc_id)
      .bind(plan.workspace_id)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
      if deleted.rows_affected() == 0 {
        docs_deleted = docs_deleted.saturating_sub(1);
      }
    }

    for binding in &plan.document_bindings {
      let result = sqlx::query(
        "INSERT INTO git_sync_document_bindings
           (id, profile_id, workspace_id, doc_id, sync_id, repo_path,
            last_commit_oid, content_hash, structure_hash, tombstone)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)
         ON CONFLICT (id, binding_kind) DO UPDATE SET
           repo_path = EXCLUDED.repo_path,
           last_commit_oid = EXCLUDED.last_commit_oid,
           content_hash = EXCLUDED.content_hash,
           structure_hash = EXCLUDED.structure_hash,
           tombstone = EXCLUDED.tombstone,
           updated_at = now()
         WHERE git_sync_document_bindings.profile_id = EXCLUDED.profile_id
           AND git_sync_document_bindings.workspace_id = EXCLUDED.workspace_id
           AND git_sync_document_bindings.doc_id = EXCLUDED.doc_id",
      )
      .bind(binding.id)
      .bind(binding.profile_id)
      .bind(binding.workspace_id)
      .bind(binding.doc_id)
      .bind(binding.sync_id)
      .bind(&binding.repo_path)
      .bind(&binding.last_commit_oid)
      .bind(&binding.content_hash)
      .bind(&binding.structure_hash)
      .bind(binding.tombstone)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
      if result.rows_affected() != 1 {
        return Err(GitSyncStoreError::Validation(format!(
          "document binding {} conflicts with existing ownership",
          binding.id
        )));
      }
    }
    for binding_id in &plan.document_tombstone_ids {
      let result = sqlx::query(
        "UPDATE git_sync_document_bindings SET tombstone = true, updated_at = now()
         WHERE id = $1 AND profile_id = $2",
      )
      .bind(binding_id)
      .bind(plan.run.profile_id)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
      if result.rows_affected() != 1 {
        return Err(GitSyncStoreError::NotFound);
      }
    }
    for baseline in &plan.document_baselines {
      let result = sqlx::query(
        "UPDATE git_sync_document_bindings
         SET (baseline_content_hash, baseline_commit_oid, baseline_myoxus_updated_at, baseline_captured_at) = ($2, $3, $4, now())
         WHERE id = $1 AND profile_id = $5",
      )
      .bind(baseline.binding_id)
      .bind(&baseline.content_hash)
      .bind(&baseline.commit_oid)
      .bind(baseline.myoxus_updated_at)
      .bind(plan.run.profile_id)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
      if result.rows_affected() != 1 {
        return Err(GitSyncStoreError::Validation(format!(
          "document baseline binding {} does not belong to profile {}",
          baseline.binding_id, plan.run.profile_id
        )));
      }
    }
    for conflict in &plan.document_conflicts {
      let owns_objects: bool = sqlx::query_scalar(
        "SELECT EXISTS(
           SELECT 1 FROM docs d
           WHERE d.id = $1 AND d.workspace_id = $2
             AND ($3::uuid IS NULL OR EXISTS(
               SELECT 1 FROM git_sync_document_bindings b
               WHERE b.id = $3 AND b.profile_id = $4
             ))
         )",
      )
      .bind(conflict.doc_id)
      .bind(plan.workspace_id)
      .bind(conflict.binding_id)
      .bind(plan.run.profile_id)
      .fetch_one(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
      if !owns_objects {
        return Err(GitSyncStoreError::Validation(format!(
          "document conflict {} crosses workspace or binding ownership",
          conflict.id
        )));
      }
      document_conflicts_created += usize::from(conflict_observation::document(&mut tx, conflict).await?.1);
    }

    let promoted_keys: Vec<String> = sqlx::query_scalar(
      "SELECT final_key FROM git_sync_blob_promotions WHERE id=ANY($1) AND workspace_id=$2 AND run_id=$3",
    )
    .bind(&plan.blob_promotion_ids)
    .bind(plan.workspace_id)
    .bind(plan.run.id)
    .fetch_all(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    let normal_assets = plan
      .file_bindings
      .iter()
      .filter(|binding| promoted_keys.contains(&format!("{}/{}", plan.workspace_id, binding.blob_key)))
      .map(|binding| {
        Ok(myoxus_application::markdown::PreparedMarkdownAssetWrite {
          metadata: myoxus_application::markdown::MaterializedMarkdownAsset {
            original_source: binding.repo_path.clone(),
            blob_key: binding.blob_key.clone(),
            mime: binding.mime_type.clone(),
            size: usize::try_from(binding.file_size)
              .map_err(|_| GitSyncStoreError::Validation("Git asset size out of range".into()))?,
            checksum: binding.content_hash.clone(),
          },
          bytes: bytes::Bytes::new(),
        })
      })
      .collect::<GitSyncResult<Vec<_>>>()?;
    if !normal_assets.is_empty() {
      crate::blob::SqlxBlobStore::new(self.pool.clone())
        .reserve_markdown_import_assets_in_tx(&mut tx, plan.workspace_id, &normal_assets)
        .await
        .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;
    }

    for binding in &plan.file_bindings {
      let result = sqlx::query(
        "INSERT INTO git_sync_file_bindings
           (id, profile_id, workspace_id, blob_key, repo_path,
            content_hash, mime_type, file_size, tombstoned)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)
         ON CONFLICT (profile_id, repo_path) WHERE binding_kind = 'file' DO UPDATE SET
           blob_key = EXCLUDED.blob_key,
           content_hash = EXCLUDED.content_hash,
           mime_type = EXCLUDED.mime_type,
           file_size = EXCLUDED.file_size,
           tombstoned = EXCLUDED.tombstoned,
           updated_at = now()
         WHERE git_sync_file_bindings.workspace_id = EXCLUDED.workspace_id",
      )
      .bind(binding.id)
      .bind(binding.profile_id)
      .bind(binding.workspace_id)
      .bind(&binding.blob_key)
      .bind(&binding.repo_path)
      .bind(&binding.content_hash)
      .bind(&binding.mime_type)
      .bind(binding.file_size)
      .bind(binding.tombstoned)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
      if result.rows_affected() != 1 {
        return Err(GitSyncStoreError::Validation(format!(
          "file binding {} conflicts with existing workspace ownership",
          binding.id
        )));
      }
    }
    for repo_path in &plan.file_tombstone_paths {
      sqlx::query(
        "UPDATE git_sync_file_bindings
         SET tombstoned = true, updated_at = now()
         WHERE profile_id = $1 AND repo_path = $2 AND tombstoned = false",
      )
      .bind(plan.run.profile_id)
      .bind(repo_path)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
    }
    for baseline in &plan.file_baselines {
      sqlx::query(
        "INSERT INTO git_sync_file_baselines
           (id, profile_id, blob_key, content_hash, commit_oid, synced_at)
         VALUES ($1,$2,$3,$4,$5,now())
         ON CONFLICT (profile_id, blob_key) DO UPDATE SET
           content_hash = EXCLUDED.content_hash,
           commit_oid = EXCLUDED.commit_oid,
           synced_at = now()",
      )
      .bind(baseline.id)
      .bind(baseline.profile_id)
      .bind(&baseline.blob_key)
      .bind(&baseline.content_hash)
      .bind(&baseline.commit_oid)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
    }
    for blob_key in &plan.file_baseline_deletes {
      sqlx::query("DELETE FROM git_sync_file_baselines WHERE profile_id = $1 AND blob_key = $2")
        .bind(plan.run.profile_id)
        .bind(blob_key)
        .execute(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
    }
    for conflict in &plan.file_conflicts {
      if let Some(binding_id) = conflict.binding_id {
        let owns_binding: bool = sqlx::query_scalar(
          "SELECT EXISTS(
             SELECT 1 FROM git_sync_file_bindings
             WHERE id = $1 AND profile_id = $2 AND workspace_id = $3
           )",
        )
        .bind(binding_id)
        .bind(plan.run.profile_id)
        .bind(plan.workspace_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
        if !owns_binding {
          return Err(GitSyncStoreError::Validation(format!(
            "file conflict {} crosses binding ownership",
            conflict.id
          )));
        }
      }
      file_conflicts_created += usize::from(conflict_observation::file(&mut tx, conflict).await?.1);
    }
    for link in &plan.version_links {
      sqlx::query(
        "INSERT INTO git_sync_version_links
           (id, profile_id, run_id, sync_object_kind, sync_object_id,
            direction, git_commit_oid, myoxus_history_id, repo_path, content_hash)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)",
      )
      .bind(link.id)
      .bind(link.profile_id)
      .bind(link.run_id)
      .bind(&link.sync_object_kind)
      .bind(&link.sync_object_id)
      .bind(&link.direction)
      .bind(&link.git_commit_oid)
      .bind(link.myoxus_history_id)
      .bind(&link.repo_path)
      .bind(&link.content_hash)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
    }
    if !plan.blob_promotion_ids.is_empty() {
      let promoted = sqlx::query(
        "UPDATE git_sync_blob_promotions
         SET db_committed = true
         WHERE id = ANY($1) AND run_id = $2 AND profile_id = $3
           AND newly_promoted IS NOT NULL AND db_committed = false",
      )
      .bind(&plan.blob_promotion_ids)
      .bind(plan.run.id)
      .bind(plan.run.profile_id)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
      if promoted.rows_affected() != plan.blob_promotion_ids.len() as u64 {
        return Err(GitSyncStoreError::Validation(format!(
          "expected {} prepared blob promotion(s), updated {}",
          plan.blob_promotion_ids.len(),
          promoted.rows_affected()
        )));
      }
    }

    if let Some(partial) = &plan.partial {
      let owns_session: bool = sqlx::query_scalar(
        "SELECT EXISTS(
           SELECT 1 FROM git_sync_partial_sessions
           WHERE id = $1 AND profile_id = $2
         )",
      )
      .bind(partial.session_id)
      .bind(plan.run.profile_id)
      .fetch_one(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
      if !owns_session {
        return Err(GitSyncStoreError::Validation(
          "partial finalization crosses session ownership".to_string(),
        ));
      }
      for (item_ids, status, error_class, error_message) in [
        (&partial.completed_item_ids, "Completed", None, None),
        (
          &partial.failed_item_ids,
          "Failed",
          Some("InternalError"),
          Some("action failed during sync run"),
        ),
        (
          &partial.conflicted_item_ids,
          "Conflicted",
          Some("GitConflict"),
          Some("conflict detected during sync planning"),
        ),
      ] {
        if item_ids.is_empty() {
          continue;
        }
        let updated = sqlx::query(
          "UPDATE git_sync_partial_items
           SET status = $2, last_run_id = $3, error_class = $4,
               error_message = $5, updated_at = now()
           WHERE id = ANY($1) AND status = 'Running' AND last_run_id = $3",
        )
        .bind(item_ids)
        .bind(status)
        .bind(partial.run_id)
        .bind(error_class)
        .bind(error_message)
        .execute(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
        if updated.rows_affected() != item_ids.len() as u64 {
          return Err(GitSyncStoreError::Validation(format!(
            "partial finalization expected {} {status} item(s), updated {}",
            item_ids.len(),
            updated.rows_affected()
          )));
        }
      }
      sqlx::query(
        "WITH counts AS (
           SELECT COUNT(*)::int AS total,
                  COUNT(*) FILTER (WHERE status IN ('Completed','Failed','Conflicted'))::int AS processed,
                  COUNT(*) FILTER (WHERE status IN ('Failed','Conflicted'))::int AS failed,
                  COUNT(*) FILTER (WHERE status IN ('Pending','Running'))::int AS remaining
           FROM git_sync_partial_items WHERE session_id = $1
         )
         UPDATE git_sync_partial_sessions s
         SET total_items = counts.total, processed_items = counts.processed,
             failed_items = counts.failed, last_run_id = $2,
             status = CASE WHEN counts.remaining = 0 AND counts.failed = 0 THEN 'Completed'
                           WHEN counts.remaining = 0 THEN 'CompletedWithFailures'
                           ELSE 'Open' END,
             completed_at = CASE WHEN counts.remaining = 0
                                 THEN COALESCE(s.completed_at, now()) ELSE NULL END,
             updated_at = now()
         FROM counts WHERE s.id = $1",
      )
      .bind(partial.session_id)
      .bind(partial.run_id)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
    }

    let error_class = plan.run.error_class.map(|value| value.to_string());
    let row = sqlx::query(
      "UPDATE git_sync_runs
       SET status = $4, finished_at = $5, commit_after = $6,
           observed_remote_oid = $7, reconciliation_required = false,
           reconciliation_reason = NULL,
           docs_created = $8, docs_updated = $9, docs_deleted = $10,
           conflicts_found = $11, error_message = $12, error_class = $13
       WHERE id = $1 AND profile_id = $2 AND status = 'Running' AND job_id = $3
       RETURNING id, profile_id, direction, trigger_source, scheduled_for, status, started_at, finished_at,
                 commit_before, commit_after, observed_remote_oid,
                 reconciliation_required, reconciliation_reason,
                 docs_created, docs_updated, docs_deleted, conflicts_found,
                 error_message, error_class, job_id",
    )
    .bind(plan.run.id)
    .bind(plan.run.profile_id)
    .bind(&plan.expected_job_id)
    .bind(plan.run.status.to_string())
    .bind(plan.run.finished_at)
    .bind(&plan.run.commit_after)
    .bind(&plan.run.observed_remote_oid)
    .bind(docs_created)
    .bind(docs_updated)
    .bind(docs_deleted)
    .bind(plan.run.conflicts_found)
    .bind(&plan.run.error_message)
    .bind(&error_class)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_db_err)?
    .ok_or(GitSyncStoreError::NotFound)?;
    let finalized = Self::map_run_row(row)?;
    tx.commit()
      .await
      .map_err(|error| GitSyncStoreError::CommitOutcomeUnknown {
        run_id: plan.run.id,
        message: error.to_string(),
        document_conflicts_created,
        file_conflicts_created,
      })?;
    Ok(GitSyncPostPushCommit {
      run: finalized,
      document_conflicts_created,
      file_conflicts_created,
    })
  }

  pub async fn create_blob_promotion(
    &self,
    id: Uuid,
    run_id: Uuid,
    profile_id: Uuid,
    workspace_id: Uuid,
    stage_key: &str,
    final_key: &str,
  ) -> GitSyncResult<()> {
    sqlx::query(
      "INSERT INTO git_sync_blob_promotions
         (id, run_id, profile_id, workspace_id, stage_key, final_key)
       SELECT $1, r.id, r.profile_id, p.workspace_id, $5, $6
       FROM git_sync_runs r
       JOIN git_sync_profiles p ON p.id = r.profile_id
       WHERE r.id = $2 AND r.profile_id = $3 AND r.status = 'Running'
         AND p.workspace_id = $4",
    )
    .bind(id)
    .bind(run_id)
    .bind(profile_id)
    .bind(workspace_id)
    .bind(stage_key)
    .bind(final_key)
    .execute(&self.pool)
    .await
    .map_err(Self::map_db_err)
    .and_then(|result| {
      if result.rows_affected() == 1 {
        Ok(())
      } else {
        Err(GitSyncStoreError::NotFound)
      }
    })
  }

  pub async fn mark_blob_promotion_prepared(&self, id: Uuid, newly_promoted: bool) -> GitSyncResult<()> {
    let result = sqlx::query(
      "UPDATE git_sync_blob_promotions
       SET newly_promoted = $2
       WHERE id = $1 AND newly_promoted IS NULL AND db_committed = false",
    )
    .bind(id)
    .bind(newly_promoted)
    .execute(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    if result.rows_affected() == 1 {
      Ok(())
    } else {
      Err(GitSyncStoreError::NotFound)
    }
  }

  pub async fn delete_blob_promotion_records(&self, ids: &[Uuid]) -> GitSyncResult<u64> {
    if ids.is_empty() {
      return Ok(0);
    }
    sqlx::query("DELETE FROM git_sync_blob_promotions WHERE id = ANY($1)")
      .bind(ids)
      .execute(&self.pool)
      .await
      .map(|result| result.rows_affected())
      .map_err(Self::map_db_err)
  }

  pub async fn list_recoverable_blob_promotions(
    &self,
    older_than: chrono::DateTime<chrono::Utc>,
    limit: i64,
  ) -> GitSyncResult<Vec<GitSyncBlobPromotion>> {
    let rows = sqlx::query(
      "SELECT p.id, p.run_id, p.profile_id, p.workspace_id, p.stage_key,
              p.final_key, p.newly_promoted, p.db_committed, r.status
       FROM git_sync_blob_promotions p
       JOIN git_sync_runs r ON r.id = p.run_id
       WHERE p.created_at < $1
         AND (p.db_committed = true OR r.status <> 'Running')
       ORDER BY p.created_at, p.id
       LIMIT $2",
    )
    .bind(older_than)
    .bind(limit)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    rows
      .into_iter()
      .map(|row| {
        Ok(GitSyncBlobPromotion {
          id: row.try_get("id").map_err(Self::map_db_err)?,
          run_id: row.try_get("run_id").map_err(Self::map_db_err)?,
          profile_id: row.try_get("profile_id").map_err(Self::map_db_err)?,
          workspace_id: row.try_get("workspace_id").map_err(Self::map_db_err)?,
          stage_key: row.try_get("stage_key").map_err(Self::map_db_err)?,
          final_key: row.try_get("final_key").map_err(Self::map_db_err)?,
          newly_promoted: row.try_get("newly_promoted").map_err(Self::map_db_err)?,
          db_committed: row.try_get("db_committed").map_err(Self::map_db_err)?,
          run_status: parse_run_status(&row.try_get::<String, _>("status").map_err(Self::map_db_err)?)?,
        })
      })
      .collect()
  }

  pub async fn blob_key_is_referenced(&self, _profile_id: Uuid, storage_key: &str) -> GitSyncResult<bool> {
    sqlx::query_scalar(
      "SELECT EXISTS(SELECT 1 FROM git_sync_file_bindings WHERE tombstoned=false AND (blob_key=$1 OR workspace_id::text || '/' || blob_key=$1)) OR EXISTS(SELECT 1 FROM blobs WHERE workspace_id::text || '/' || key=$1)",
    ).bind(storage_key).fetch_one(&self.pool).await.map_err(Self::map_db_err)
  }

  /// Only an attempt-owned newly promoted object may reach this method. Keep
  /// normal blob publication behind the workspace accounting row while checking
  /// references and deleting external bytes; a concurrent upload cannot commit
  /// its metadata between the check and deletion. Recovery uses the same fence.
  pub async fn cleanup_unreferenced_blob_object(
    &self,
    storage: &dyn myoxus_application::ports::BlobStoragePort,
    storage_key: &str,
  ) -> GitSyncResult<bool> {
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    let unreferenced = crate::blob::SqlxBlobStore::lock_unreferenced_import_object_cleanup_in_tx(&mut tx, storage_key)
      .await
      .map_err(|error| GitSyncStoreError::Validation(format!("uncommitted blob reference fence: {error}")))?;
    if unreferenced {
      storage
        .delete_blob(storage_key)
        .await
        .map_err(|error| GitSyncStoreError::Validation(format!("uncommitted blob cleanup: {error}")))?;
    }
    // A missing accounting row was only a temporary lock anchor. Failed import
    // compensation must not leave a newly created normal statistics row behind.
    tx.rollback().await.map_err(Self::map_db_err)?;
    Ok(unreferenced)
  }

  /// Emergency saga marker used only after the remote branch was verified but
  /// the normal post-push transaction rolled back.
  #[instrument(skip(self, run, reason), fields(run_id = %run.id, profile_id = %run.profile_id, job_id))]
  pub async fn mark_reconciliation_required(
    &self,
    run: &GitSyncRun,
    job_id: &str,
    observed_remote_oid: &str,
    reason: &str,
  ) -> GitSyncResult<bool> {
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    let result = sqlx::query(
      "UPDATE git_sync_runs
       SET status = 'Failed', finished_at = now(), commit_after = NULL,
           observed_remote_oid = $4, reconciliation_required = true,
           reconciliation_reason = $5, error_message = $5,
           error_class = 'InternalError', docs_created = $6,
           docs_updated = $7, docs_deleted = $8, conflicts_found = $9
       WHERE id = $1 AND profile_id = $2 AND status = 'Running' AND job_id = $3",
    )
    .bind(run.id)
    .bind(run.profile_id)
    .bind(job_id)
    .bind(observed_remote_oid)
    .bind(reason)
    .bind(run.docs_created)
    .bind(run.docs_updated)
    .bind(run.docs_deleted)
    .bind(run.conflicts_found)
    .execute(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    if result.rows_affected() == 1 {
      sqlx::query(
        "UPDATE git_sync_partial_items
         SET status = 'Failed', error_class = 'InternalError',
             error_message = $2, updated_at = now()
         WHERE last_run_id = $1 AND status = 'Running'",
      )
      .bind(run.id)
      .bind(reason)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
      sqlx::query(
        "WITH affected AS (
           SELECT DISTINCT session_id FROM git_sync_partial_items WHERE last_run_id = $1
         ), counts AS (
           SELECT i.session_id, COUNT(*)::int AS total,
                  COUNT(*) FILTER (WHERE i.status IN ('Completed','Failed','Conflicted'))::int AS processed,
                  COUNT(*) FILTER (WHERE i.status IN ('Failed','Conflicted'))::int AS failed,
                  COUNT(*) FILTER (WHERE i.status IN ('Pending','Running'))::int AS remaining
           FROM git_sync_partial_items i
           JOIN affected a ON a.session_id = i.session_id
           GROUP BY i.session_id
         )
         UPDATE git_sync_partial_sessions s
         SET total_items = counts.total, processed_items = counts.processed,
             failed_items = counts.failed, last_run_id = $1,
             status = CASE WHEN counts.remaining = 0 THEN 'CompletedWithFailures' ELSE 'Open' END,
             completed_at = CASE WHEN counts.remaining = 0 THEN COALESCE(s.completed_at, now()) ELSE NULL END,
             updated_at = now()
         FROM counts WHERE s.id = counts.session_id",
      )
      .bind(run.id)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
    }
    tx.commit().await.map_err(Self::map_db_err)?;
    Ok(result.rows_affected() == 1)
  }
}
