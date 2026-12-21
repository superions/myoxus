// SPDX-License-Identifier: AGPL-3.0-or-later
//! Staged blob-promotion saga persistence, recovery listing, and unreferenced
//! external-blob cleanup for [`SqlxGitSyncStore`].

use sqlx::Row;
use uuid::Uuid;

use super::SqlxGitSyncStore;
use super::types::{GitSyncBlobPromotion, GitSyncResult, GitSyncStoreError, parse_run_status};

/// Outcome of [`SqlxGitSyncStore::reclaim_uncommitted_blob_promotion`].
///
/// Distinguishes a row that already committed (`AlreadyCommitted`, where object
/// storage must never be touched) from a row that was already deleted
/// (`Missing`, e.g. by a concurrent profile cascade or aged-row recovery, where
/// a caller that actually wrote `final_key` may fall back to
/// [`SqlxGitSyncStore::cleanup_unreferenced_blob_object`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReclaimBlobPromotionOutcome {
  /// The uncommitted ledger row was locked, handled (deleted or ownership
  /// transferred), and removed atomically.
  Reclaimed,
  /// The ledger row was already marked `db_committed = true`; object storage
  /// and ledger row were left untouched.
  AlreadyCommitted,
  /// No ledger row with `promotion_id` existed anymore.
  Missing,
}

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
  ///
  /// Preserves `newly_promoted = true` if a concurrent sibling rollback or
  /// recovery already transferred cleanup ownership to this in-flight ledger
  /// row while `newly_promoted` was still `NULL`.
  pub async fn mark_blob_promotion_prepared(&self, id: Uuid, newly_promoted: bool) -> GitSyncResult<()> {
    let result = sqlx::query(
      "UPDATE git_sync_blob_promotions
       SET newly_promoted = COALESCE(newly_promoted, $2) OR $2
       WHERE id = $1
         AND db_committed = false
         AND (newly_promoted IS NULL OR newly_promoted = true)",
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

  /// Delete completed (`db_committed = true`) blob-promotion saga rows by ID
  /// after temporary staging objects have been removed.
  ///
  /// Guarding `db_committed = true` ensures committed stage-only cleanup can
  /// never accidentally remove an uncommitted row; uncommitted rows must
  /// always go through [`Self::reclaim_uncommitted_blob_promotion`].
  pub async fn delete_committed_blob_promotion_records(&self, ids: &[Uuid]) -> GitSyncResult<u64> {
    if ids.is_empty() {
      return Ok(0);
    }
    sqlx::query("DELETE FROM git_sync_blob_promotions WHERE id = ANY($1) AND db_committed = true")
      .bind(ids)
      .execute(&self.pool)
      .await
      .map(|result| result.rows_affected())
      .map_err(Self::map_db_err)
  }

  /// Atomically reclaim one uncommitted `git_sync_blob_promotions` row and its
  /// unreferenced physical object in a single committed PostgreSQL transaction.
  ///
  /// Enforces the canonical lock order (`workspace_storage_stats FOR UPDATE` ->
  /// `git_sync_blob_promotions FOR UPDATE`, matching `create_blob_promotion`,
  /// `commit_post_push`, and `commit_resolved_{file,document}_conflict`) so:
  /// 1. A stalled commit referencing `promotion_id` cannot commit dangling DB
  ///    metadata after this call deletes the physical object (the ledger row
  ///    is deleted in the same transaction, causing the commit's
  ///    `UPDATE git_sync_blob_promotions SET db_committed = true` check to fail
  ///    closed and roll back).
  /// 2. If `promotion_id` already committed (`db_committed = true`), returns
  ///    [`ReclaimBlobPromotionOutcome::AlreadyCommitted`] without touching
  ///    object storage or deleting the ledger row; if the ledger row is already
  ///    absent, returns [`ReclaimBlobPromotionOutcome::Missing`].
  /// 3. When `newly_promoted != Some(false)` (covering both `Some(true)` and
  ///    mid-write crash `None`, while preserving pre-existing `Some(false)`
  ///    objects) and `final_key` is still referenced by another uncommitted
  ///    sibling promotion, cleanup ownership (`newly_promoted = true`) is
  ///    transferred to remaining uncommitted siblings sharing `final_key`
  ///    before deleting this row so later rollback/recovery of the last
  ///    sibling reclaims the physical bytes without leaking.
  pub async fn reclaim_uncommitted_blob_promotion(
    &self,
    storage: &dyn myoxus_application::ports::BlobStoragePort,
    promotion_id: Uuid,
    final_key: &str,
  ) -> GitSyncResult<ReclaimBlobPromotionOutcome> {
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    crate::blob::SqlxBlobStore::lock_workspace_storage_stats_for_storage_key_in_tx(&mut tx, final_key)
      .await
      .map_err(|error| GitSyncStoreError::Validation(format!("uncommitted blob reference fence: {error}")))?;

    let row: Option<(String, Option<bool>, bool)> = sqlx::query_as(
      "SELECT final_key, newly_promoted, db_committed
       FROM git_sync_blob_promotions
       WHERE id = $1
       FOR UPDATE",
    )
    .bind(promotion_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    let Some((row_final_key, newly_promoted, db_committed)) = row else {
      tx.rollback().await.map_err(Self::map_db_err)?;
      return Ok(ReclaimBlobPromotionOutcome::Missing);
    };
    if db_committed {
      tx.rollback().await.map_err(Self::map_db_err)?;
      return Ok(ReclaimBlobPromotionOutcome::AlreadyCommitted);
    }
    if row_final_key != final_key {
      return Err(GitSyncStoreError::Validation(format!(
        "blob promotion {promotion_id} final_key mismatch"
      )));
    }

    if newly_promoted != Some(false) {
      let unreferenced =
        crate::blob::SqlxBlobStore::is_import_object_unreferenced_in_tx(&mut tx, &row_final_key, Some(promotion_id))
          .await
          .map_err(|error| GitSyncStoreError::Validation(format!("uncommitted blob reference fence: {error}")))?;
      if unreferenced {
        match storage.delete_blob(&row_final_key).await {
          Ok(()) | Err(myoxus_application::ports::PortError::NotFound(_)) => {}
          Err(error) => {
            return Err(GitSyncStoreError::Validation(format!(
              "uncommitted blob cleanup: {error}"
            )));
          }
        }
      } else {
        sqlx::query(
          "UPDATE git_sync_blob_promotions
           SET newly_promoted = true
           WHERE final_key = $1
             AND id <> $2
             AND db_committed = false
             AND COALESCE(newly_promoted, false) = false",
        )
        .bind(&row_final_key)
        .bind(promotion_id)
        .execute(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
      }
    }

    sqlx::query("DELETE FROM git_sync_blob_promotions WHERE id = $1 AND db_committed = false")
      .bind(promotion_id)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
    tx.commit().await.map_err(Self::map_db_err)?;
    Ok(ReclaimBlobPromotionOutcome::Reclaimed)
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
  /// normal blob publication and concurrent `git_sync_blob_promotions`
  /// registrations behind the workspace accounting row while checking
  /// references and deleting external bytes; a concurrent upload or promotion
  /// cannot commit between the check and deletion. Pass
  /// `exclude_promotion_id = Some(id)` when cleaning up a specific promotion
  /// ledger row so other active promotions sharing `final_key` still protect
  /// the physical object. Recovery uses the same fence.
  pub async fn cleanup_unreferenced_blob_object(
    &self,
    storage: &dyn myoxus_application::ports::BlobStoragePort,
    storage_key: &str,
    exclude_promotion_id: Option<Uuid>,
  ) -> GitSyncResult<bool> {
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    let unreferenced = crate::blob::SqlxBlobStore::lock_unreferenced_import_object_cleanup_in_tx(
      &mut tx,
      storage_key,
      exclude_promotion_id,
    )
    .await
    .map_err(|error| GitSyncStoreError::Validation(format!("uncommitted blob reference fence: {error}")))?;
    if unreferenced {
      match storage.delete_blob(storage_key).await {
        Ok(()) | Err(myoxus_application::ports::PortError::NotFound(_)) => {}
        Err(error) => {
          return Err(GitSyncStoreError::Validation(format!(
            "uncommitted blob cleanup: {error}"
          )));
        }
      }
    }
    // A missing accounting row was only a temporary lock anchor. Failed import
    // compensation must not leave a newly created normal statistics row behind.
    tx.rollback().await.map_err(Self::map_db_err)?;
    Ok(unreferenced)
  }
}
