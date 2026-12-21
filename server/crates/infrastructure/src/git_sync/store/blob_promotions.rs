// SPDX-License-Identifier: AGPL-3.0-or-later
//! Staged blob-promotion saga persistence, recovery listing, and unreferenced
//! external-blob cleanup for [`SqlxGitSyncStore`].

use sqlx::Row;
use uuid::Uuid;

use super::SqlxGitSyncStore;
use super::types::{GitSyncBlobPromotion, GitSyncResult, GitSyncStoreError, parse_run_status};

impl SqlxGitSyncStore {
  /// Register a durable blob-promotion saga entry before copying staged bytes
  /// to `final_key`.
  ///
  /// When `run_id` is `Some`, locks `git_sync_profiles` and `git_sync_runs`
  /// (`FOR KEY SHARE`, verifying `status = 'Running'`) before
  /// `workspace_storage_stats` (`FOR SHARE`). When `run_id` is `None`
  /// (conflict-resolution promotions), skips the `git_sync_runs` check while
  /// preserving `git_sync_profiles` -> `workspace_storage_stats` lock order
  /// so concurrent soft-deleted blob GC cannot purge `final_key` before commit.
  pub async fn create_blob_promotion(
    &self,
    id: Uuid,
    run_id: Option<Uuid>,
    profile_id: Uuid,
    workspace_id: Uuid,
    stage_key: &str,
    final_key: &str,
  ) -> GitSyncResult<()> {
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    // Canonical lock order across Git-Sync & Blob transactions:
    //   git_sync_profiles -> (optional) git_sync_runs -> workspace_storage_stats -> blobs
    // Locking `git_sync_profiles` (and `git_sync_runs` when run-scoped) with
    // `FOR KEY SHARE` BEFORE `workspace_storage_stats` (`FOR SHARE`) prevents
    // AB-BA deadlocks against `commit_post_push` and conflict-resolution commits.
    let profile_exists: Option<Uuid> =
      sqlx::query_scalar("SELECT id FROM git_sync_profiles WHERE id = $1 AND workspace_id = $2 FOR KEY SHARE")
        .bind(profile_id)
        .bind(workspace_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
    if profile_exists.is_none() {
      return Err(GitSyncStoreError::NotFound);
    }
    if let Some(run_id) = run_id {
      let run_running: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM git_sync_runs WHERE id = $1 AND profile_id = $2 AND status = 'Running' FOR KEY SHARE",
      )
      .bind(run_id)
      .bind(profile_id)
      .fetch_optional(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
      if run_running.is_none() {
        return Err(GitSyncStoreError::NotFound);
      }
    }

    // Serialize promotion registration against concurrent soft-deleted blob GC
    // (`purge_deleted_blob_atomically` takes `FOR UPDATE` on the same row) so
    // GC cannot purge the target object between `read_blob` and `commit_post_push`.
    sqlx::query(
      "INSERT INTO workspace_storage_stats (workspace_id, snapshot_size, blob_size)
       SELECT id, 0, 0 FROM workspaces WHERE id = $1
       ON CONFLICT (workspace_id) DO NOTHING",
    )
    .bind(workspace_id)
    .execute(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    sqlx::query("SELECT workspace_id FROM workspace_storage_stats WHERE workspace_id = $1 FOR SHARE")
      .bind(workspace_id)
      .fetch_optional(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;

    let result = sqlx::query(
      "INSERT INTO git_sync_blob_promotions
         (id, run_id, profile_id, workspace_id, stage_key, final_key)
       VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(id)
    .bind(run_id)
    .bind(profile_id)
    .bind(workspace_id)
    .bind(stage_key)
    .bind(final_key)
    .execute(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    if result.rows_affected() != 1 {
      return Err(GitSyncStoreError::NotFound);
    }
    tx.commit().await.map_err(Self::map_db_err)
  }

  /// Record whether `final_key` was newly promoted by this run (vs already
  /// present in object storage) so rollback/recovery only deletes objects this
  /// run actually created.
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

  /// Delete completed or recovered blob-promotion saga rows by ID.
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

  /// List aged saga entries belonging to committed promotions, conflict
  /// resolutions (`run_id IS NULL`), or non-`Running` runs that crash recovery
  /// can safely clean up.
  pub async fn list_recoverable_blob_promotions(
    &self,
    older_than: chrono::DateTime<chrono::Utc>,
    limit: i64,
  ) -> GitSyncResult<Vec<GitSyncBlobPromotion>> {
    let rows = sqlx::query(
      "SELECT p.id, p.run_id, p.profile_id, p.workspace_id, p.stage_key,
              p.final_key, p.newly_promoted, p.db_committed, r.status
       FROM git_sync_blob_promotions p
       LEFT JOIN git_sync_runs r ON r.id = p.run_id
       WHERE p.created_at < $1
         AND (p.db_committed = true OR p.run_id IS NULL OR r.status <> 'Running')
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
        let run_status = row
          .try_get::<Option<String>, _>("status")
          .map_err(Self::map_db_err)?
          .as_deref()
          .map(parse_run_status)
          .transpose()?;
        Ok(GitSyncBlobPromotion {
          id: row.try_get("id").map_err(Self::map_db_err)?,
          run_id: row.try_get("run_id").map_err(Self::map_db_err)?,
          profile_id: row.try_get("profile_id").map_err(Self::map_db_err)?,
          workspace_id: row.try_get("workspace_id").map_err(Self::map_db_err)?,
          stage_key: row.try_get("stage_key").map_err(Self::map_db_err)?,
          final_key: row.try_get("final_key").map_err(Self::map_db_err)?,
          newly_promoted: row.try_get("newly_promoted").map_err(Self::map_db_err)?,
          db_committed: row.try_get("db_committed").map_err(Self::map_db_err)?,
          run_status,
        })
      })
      .collect()
  }

  /// Return `true` if `storage_key` is still referenced by any active file
  /// binding, active document binding `source_blob_key`, or `blobs` row.
  ///
  /// Rollback and crash recovery must check this before deleting `final_key`
  /// so shared content-addressed objects are never removed while live.
  pub async fn blob_key_is_referenced(&self, _profile_id: Uuid, storage_key: &str) -> GitSyncResult<bool> {
    sqlx::query_scalar(
      "SELECT EXISTS(
         SELECT 1 FROM git_sync_file_bindings
         WHERE tombstoned = false
           AND (blob_key = $1 OR workspace_id::text || '/' || blob_key = $1)
       ) OR EXISTS(
         SELECT 1 FROM git_sync_document_bindings
         WHERE tombstone = false
           AND source_blob_key IS NOT NULL
           AND (source_blob_key = $1 OR workspace_id::text || '/' || source_blob_key = $1)
       ) OR EXISTS(
         SELECT 1 FROM blobs WHERE workspace_id::text || '/' || key = $1
       )",
    )
    .bind(storage_key)
    .fetch_one(&self.pool)
    .await
    .map_err(Self::map_db_err)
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
}
