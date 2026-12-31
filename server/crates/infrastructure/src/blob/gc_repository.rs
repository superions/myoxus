// SPDX-License-Identifier: AGPL-3.0-or-later
//! Transactional PostgreSQL adapter for [`BlobGcRepository`].
//!
//! Enforces three non-negotiable invariants on every reclamation:
//! 1. **Canonical lock order:** Acquire `workspace_storage_stats FOR UPDATE`
//!    BEFORE locking or mutating `blobs`, `git_sync_blob_promotions`,
//!    `multipart_blob_parts`, or `pdf_export_jobs` (`LRN-20261221-GITSYNC-ATOMIC-PROMOTION-RECLAIM-AND-OWNERSHIP-TRANSFER`).
//! 2. **Live transactional verification:** Re-check global references and
//!    grace-period timestamps inside the transaction right before deletion.
//! 3. **Storage-bytes-before-metadata delete order:** Delete object-storage
//!    bytes via [`BlobStoragePort::delete_blob`] **before** committing any
//!    database row deletion (`LRN-20260430-PDF-CLI-BLOB-ORDER`). Any non-`NotFound`
//!    storage I/O failure rolls back the transaction so database metadata
//!    survives intact for retry on the next sweep.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use myoxus_application::auth::{AuthError, AuthResult};
use myoxus_application::blob_gc::{BlobGcRepository, ExpiredPdfExportCandidate, ReclaimOutcome, StaleMultipartUpload};
use myoxus_application::ports::blob::{StorageKeyReferenceStatus, StorageObjectNamespace};
use myoxus_application::ports::{BlobStoragePort, PortError};
use sqlx::PgPool;
use tracing::{debug, instrument, warn};
use uuid::Uuid;

use super::{SqlxBlobReferenceInventory, SqlxBlobStore};

/// PostgreSQL implementation of [`BlobGcRepository`].
#[derive(Clone)]
pub struct SqlxBlobGcRepository {
  pool: PgPool,
}

impl SqlxBlobGcRepository {
  /// Construct a transactional blob GC repository backed by `pool`.
  pub fn new(pool: PgPool) -> Self {
    Self { pool }
  }

  fn map_db_err(err: sqlx::Error) -> AuthError {
    AuthError::Storage(err.to_string())
  }

  async fn delete_storage_bytes_first(storage: &dyn BlobStoragePort, storage_key: &str) -> bool {
    match storage.delete_blob(storage_key).await {
      Ok(()) | Err(PortError::NotFound(_)) => true,
      Err(err) => {
        warn!(key = %storage_key, error = %err, "storage byte deletion failed; preserving DB metadata for retry");
        false
      }
    }
  }
}

#[async_trait]
impl BlobGcRepository for SqlxBlobGcRepository {
  #[instrument(skip(self), fields(cutoff = %cutoff, limit))]
  async fn list_stale_multipart_uploads(
    &self,
    cutoff: DateTime<Utc>,
    limit: usize,
  ) -> AuthResult<Vec<StaleMultipartUpload>> {
    let rows: Vec<(Uuid, String, String, DateTime<Utc>)> = sqlx::query_as(
      r#"
      SELECT b.workspace_id, b.key, b.upload_id, b.updated_at
      FROM blobs b
      WHERE b.upload_id IS NOT NULL
        AND b.status IN ('uploading', 'failed')
        AND b.updated_at <= $1
        AND NOT EXISTS (
          SELECT 1
          FROM multipart_blob_parts p
          WHERE p.upload_id = b.upload_id
            AND p.updated_at > $1
        )
      ORDER BY b.updated_at ASC, b.workspace_id ASC, b.key ASC
      LIMIT $2
      "#,
    )
    .bind(cutoff)
    .bind(i64::try_from(limit).unwrap_or(i64::MAX))
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    Ok(
      rows
        .into_iter()
        .map(|(workspace_id, key, upload_id, updated_at)| StaleMultipartUpload {
          workspace_id,
          key,
          upload_id,
          updated_at,
        })
        .collect(),
    )
  }

  #[instrument(skip(self), fields(cutoff = %cutoff, limit))]
  async fn list_expired_pdf_exports(
    &self,
    cutoff: DateTime<Utc>,
    limit: usize,
  ) -> AuthResult<Vec<ExpiredPdfExportCandidate>> {
    let rows: Vec<(Uuid, Uuid, Uuid, DateTime<Utc>)> = sqlx::query_as(
      r#"
      SELECT id, workspace_id, output_blob_id, expires_at
      FROM pdf_export_jobs
      WHERE output_blob_id IS NOT NULL
        AND expires_at IS NOT NULL
        AND expires_at <= $1
      ORDER BY expires_at ASC, id ASC
      LIMIT $2
      "#,
    )
    .bind(cutoff)
    .bind(i64::try_from(limit).unwrap_or(i64::MAX))
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    Ok(
      rows
        .into_iter()
        .map(
          |(job_id, workspace_id, output_blob_id, expires_at)| ExpiredPdfExportCandidate {
            job_id,
            workspace_id,
            output_blob_id,
            expires_at,
          },
        )
        .collect(),
    )
  }

  #[instrument(skip(self), fields(%workspace_id, relative_key))]
  async fn is_workspace_blob_past_grace_period(
    &self,
    workspace_id: Uuid,
    relative_key: &str,
    cutoff: DateTime<Utc>,
  ) -> AuthResult<bool> {
    let row: Option<(Option<DateTime<Utc>>, DateTime<Utc>)> =
      sqlx::query_as("SELECT deleted_at, updated_at FROM blobs WHERE workspace_id = $1 AND key = $2")
        .bind(workspace_id)
        .bind(relative_key)
        .fetch_optional(&self.pool)
        .await
        .map_err(Self::map_db_err)?;

    Ok(match row {
      None => true,
      Some((Some(deleted_at), _)) => deleted_at <= cutoff,
      Some((None, updated_at)) => updated_at <= cutoff,
    })
  }

  #[instrument(skip(self, storage), fields(storage_key))]
  async fn reclaim_unreferenced_object(
    &self,
    storage: &dyn BlobStoragePort,
    storage_key: &str,
    copilot_storage_prefix: &str,
    cutoff: DateTime<Utc>,
  ) -> AuthResult<ReclaimOutcome> {
    let namespace = StorageObjectNamespace::classify(storage_key, copilot_storage_prefix);
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;

    // Live transactional reference verification. For `WorkspaceBlob`, this
    // acquires `workspace_storage_stats FOR UPDATE` first (canonical lock order)
    // and enforces the global `document_blob_usage.dirty` fence.
    match SqlxBlobReferenceInventory::check_storage_key_status_in_tx(&mut tx, storage_key, copilot_storage_prefix)
      .await?
    {
      StorageKeyReferenceStatus::Referenced => {
        tx.rollback().await.map_err(Self::map_db_err)?;
        return Ok(ReclaimOutcome::Rereferenced);
      }
      StorageKeyReferenceStatus::Fenced => {
        tx.rollback().await.map_err(Self::map_db_err)?;
        return Ok(ReclaimOutcome::Fenced);
      }
      StorageKeyReferenceStatus::Unreferenced => {}
    }

    if namespace == StorageObjectNamespace::WorkspaceBlob {
      let Some((ws_raw, relative_key)) = storage_key.split_once('/') else {
        tx.rollback().await.map_err(Self::map_db_err)?;
        return Ok(ReclaimOutcome::Fenced);
      };
      let Ok(workspace_id) = Uuid::parse_str(ws_raw) else {
        tx.rollback().await.map_err(Self::map_db_err)?;
        return Ok(ReclaimOutcome::Fenced);
      };

      // Lock the `blobs` row AFTER `workspace_storage_stats` (already locked above).
      let row: Option<(Uuid, i64, String, Option<DateTime<Utc>>, DateTime<Utc>)> = sqlx::query_as(
        "SELECT blob_id, size, status, deleted_at, updated_at
         FROM blobs
         WHERE workspace_id = $1 AND key = $2
         FOR UPDATE",
      )
      .bind(workspace_id)
      .bind(relative_key)
      .fetch_optional(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;

      if let Some((_blob_id, _size, ref status, deleted_at, updated_at)) = row {
        // Pending zero-byte rows remain exclusively owned by `nightly.cleanExpiredPendingBlobs`.
        if deleted_at.is_none() && (status == "pending" || status == "uploading") {
          tx.rollback().await.map_err(Self::map_db_err)?;
          return Ok(ReclaimOutcome::Rereferenced);
        }
        let relevant_ts = deleted_at.unwrap_or(updated_at);
        if relevant_ts > cutoff {
          tx.rollback().await.map_err(Self::map_db_err)?;
          return Ok(ReclaimOutcome::WithinGracePeriod);
        }
      }

      // Storage-bytes-before-metadata delete order: delete object bytes FIRST.
      // If storage I/O fails, roll back so the DB row stays intact for retry.
      if !Self::delete_storage_bytes_first(storage, storage_key).await {
        let _ = tx.rollback().await;
        return Ok(ReclaimOutcome::StorageDeleteFailed);
      }

      let mut deleted_db_rows = 0_u64;
      if let Some((blob_id, size, _status, deleted_at, _updated_at)) = row {
        let res = sqlx::query("DELETE FROM blobs WHERE blob_id = $1")
          .bind(blob_id)
          .execute(&mut *tx)
          .await
          .map_err(Self::map_db_err)?;
        deleted_db_rows = res.rows_affected();

        // Soft-delete already decremented `workspace_storage_stats.blob_size`;
        // decrement here only when removing a non-soft-deleted row.
        if deleted_db_rows > 0 && deleted_at.is_none() && size > 0 {
          sqlx::query(
            "UPDATE workspace_storage_stats
             SET blob_size = GREATEST(blob_size - $2, 0), updated_at = now()
             WHERE workspace_id = $1",
          )
          .bind(workspace_id)
          .bind(size)
          .execute(&mut *tx)
          .await
          .map_err(Self::map_db_err)?;
        }
      }

      tx.commit().await.map_err(Self::map_db_err)?;
      debug!(storage_key, deleted_db_rows, "reclaimed unreferenced workspace blob");
      return Ok(ReclaimOutcome::Reclaimed { deleted_db_rows });
    }

    // Non-workspace object-storage namespaces carry no owned `blobs` row to delete,
    // but still execute inside the verified transaction window.
    if !Self::delete_storage_bytes_first(storage, storage_key).await {
      let _ = tx.rollback().await;
      return Ok(ReclaimOutcome::StorageDeleteFailed);
    }

    tx.commit().await.map_err(Self::map_db_err)?;
    debug!(
      storage_key,
      namespace = namespace.as_str(),
      "reclaimed unreferenced object"
    );
    Ok(ReclaimOutcome::Reclaimed { deleted_db_rows: 0 })
  }

  #[instrument(skip(self, storage, staged_part_keys), fields(workspace_id = %candidate.workspace_id, upload_id = %candidate.upload_id, parts = staged_part_keys.len()))]
  async fn reclaim_stale_multipart_upload(
    &self,
    storage: &dyn BlobStoragePort,
    candidate: &StaleMultipartUpload,
    staged_part_keys: &[String],
    cutoff: DateTime<Utc>,
  ) -> AuthResult<ReclaimOutcome> {
    let final_storage_key = format!("{}/{}", candidate.workspace_id, candidate.key);
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;

    // Canonical lock order: lock `workspace_storage_stats` BEFORE `blobs`.
    SqlxBlobStore::lock_workspace_storage_stats_for_storage_key_in_tx(&mut tx, &final_storage_key).await?;

    let row: Option<(Uuid, i64, String, Option<String>, Option<DateTime<Utc>>, DateTime<Utc>)> = sqlx::query_as(
      "SELECT blob_id, size, status, upload_id, deleted_at, updated_at
       FROM blobs
       WHERE workspace_id = $1 AND key = $2
       FOR UPDATE",
    )
    .bind(candidate.workspace_id)
    .bind(&candidate.key)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;

    let Some((blob_id, size, status, upload_id, deleted_at, updated_at)) = row else {
      tx.rollback().await.map_err(Self::map_db_err)?;
      return Ok(ReclaimOutcome::Rereferenced);
    };

    if upload_id.as_deref() != Some(candidate.upload_id.as_str()) || (status != "uploading" && status != "failed") {
      tx.rollback().await.map_err(Self::map_db_err)?;
      return Ok(ReclaimOutcome::Rereferenced);
    }
    if updated_at > cutoff {
      tx.rollback().await.map_err(Self::map_db_err)?;
      return Ok(ReclaimOutcome::WithinGracePeriod);
    }

    let newer_part_exists: bool =
      sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM multipart_blob_parts WHERE upload_id = $1 AND updated_at > $2)")
        .bind(&candidate.upload_id)
        .bind(cutoff)
        .fetch_one(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
    if newer_part_exists {
      tx.rollback().await.map_err(Self::map_db_err)?;
      return Ok(ReclaimOutcome::WithinGracePeriod);
    }

    // Storage-bytes-before-metadata delete order: remove EVERY staged part across
    // `{workspace_id}/multipart/{upload_id}/` and `__multipart/{upload_id}/` BEFORE
    // mutating `multipart_blob_parts` or `blobs`.
    for part_key in staged_part_keys {
      if !Self::delete_storage_bytes_first(storage, part_key).await {
        let _ = tx.rollback().await;
        return Ok(ReclaimOutcome::StorageDeleteFailed);
      }
    }
    if let Ok(parsed_upload_id) = Uuid::parse_str(&candidate.upload_id) {
      // Best-effort abort for in-memory/S3 session state after staged keys are gone.
      let _ = storage.abort_multipart_upload(parsed_upload_id).await;
    }

    let deleted_parts = sqlx::query("DELETE FROM multipart_blob_parts WHERE upload_id = $1")
      .bind(&candidate.upload_id)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?
      .rows_affected();

    // Only drop the abandoned `blobs` row when no final object exists in storage;
    // otherwise clear `upload_id` and mark `failed` so a later pass handles it cleanly.
    let final_exists = match storage.stat_object(&final_storage_key).await {
      Ok(_) => true,
      Err(PortError::NotFound(_)) => false,
      Err(err) => {
        warn!(key = %final_storage_key, error = %err, "stat_object failed during stale multipart cleanup; keeping blobs row as failed");
        true
      }
    };

    let deleted_blob_rows = if !final_exists {
      let res = sqlx::query("DELETE FROM blobs WHERE blob_id = $1")
        .bind(blob_id)
        .execute(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
      if res.rows_affected() > 0 && deleted_at.is_none() && size > 0 {
        sqlx::query(
          "UPDATE workspace_storage_stats
           SET blob_size = GREATEST(blob_size - $2, 0), updated_at = now()
           WHERE workspace_id = $1",
        )
        .bind(candidate.workspace_id)
        .bind(size)
        .execute(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
      }
      res.rows_affected()
    } else {
      sqlx::query("UPDATE blobs SET upload_id = NULL, status = 'failed', updated_at = now() WHERE blob_id = $1")
        .bind(blob_id)
        .execute(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
      0
    };

    tx.commit().await.map_err(Self::map_db_err)?;
    Ok(ReclaimOutcome::Reclaimed {
      deleted_db_rows: deleted_parts + deleted_blob_rows,
    })
  }

  #[instrument(skip(self, storage), fields(job_id = %candidate.job_id, workspace_id = %candidate.workspace_id, blob_id = %candidate.output_blob_id))]
  async fn reclaim_expired_pdf_export(
    &self,
    storage: &dyn BlobStoragePort,
    candidate: &ExpiredPdfExportCandidate,
    cutoff: DateTime<Utc>,
  ) -> AuthResult<ReclaimOutcome> {
    let relative_key = format!("pdf-export/{}", candidate.output_blob_id);
    let ws_storage_key = format!("{}/{}", candidate.workspace_id, relative_key);
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;

    // Canonical lock order: acquire `workspace_storage_stats FOR UPDATE` BEFORE `blobs` / `pdf_export_jobs`.
    SqlxBlobStore::lock_workspace_storage_stats_for_storage_key_in_tx(&mut tx, &ws_storage_key).await?;

    let dirty_exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM document_blob_usage WHERE dirty)")
      .fetch_one(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
    if dirty_exists {
      tx.rollback().await.map_err(Self::map_db_err)?;
      return Ok(ReclaimOutcome::Fenced);
    }

    let still_expired: Option<bool> = sqlx::query_scalar(
      "SELECT (expires_at IS NOT NULL AND expires_at <= $4)
       FROM pdf_export_jobs
       WHERE id = $1 AND workspace_id = $2 AND output_blob_id = $3
       FOR UPDATE",
    )
    .bind(candidate.job_id)
    .bind(candidate.workspace_id)
    .bind(candidate.output_blob_id)
    .bind(cutoff)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    match still_expired {
      Some(true) => {}
      Some(false) => {
        tx.rollback().await.map_err(Self::map_db_err)?;
        return Ok(ReclaimOutcome::WithinGracePeriod);
      }
      None => {
        tx.rollback().await.map_err(Self::map_db_err)?;
        return Ok(ReclaimOutcome::Rereferenced);
      }
    }

    // Protect the blob if any other job or document/attachment references it.
    let shared_elsewhere: bool = sqlx::query_scalar(
      r#"
      SELECT
        EXISTS(
          SELECT 1 FROM pdf_export_jobs
          WHERE id <> $1 AND output_blob_id = $2
        )
        OR EXISTS(
          SELECT 1 FROM document_blob_usage u
          WHERE cardinality(u.keys) > 0 AND u.keys @> ARRAY[$3::text]
        )
        OR EXISTS(
          SELECT 1 FROM comment_attachments
          WHERE workspace_id = $4 AND storage_key = $5
        )
        OR EXISTS(
          SELECT 1 FROM doc_history_blob_pins
          WHERE blob_workspace_id = $4 AND blob_key = $5
        )
      "#,
    )
    .bind(candidate.job_id)
    .bind(candidate.output_blob_id)
    .bind(&ws_storage_key)
    .bind(candidate.workspace_id)
    .bind(&relative_key)
    .fetch_one(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    if shared_elsewhere {
      tx.rollback().await.map_err(Self::map_db_err)?;
      return Ok(ReclaimOutcome::Rereferenced);
    }

    let blob_row: Option<(Uuid, i64, Option<DateTime<Utc>>)> = sqlx::query_as(
      "SELECT blob_id, size, deleted_at
       FROM blobs
       WHERE workspace_id = $1 AND key = $2
       FOR UPDATE",
    )
    .bind(candidate.workspace_id)
    .bind(&relative_key)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;

    // Storage-bytes-before-metadata delete order: remove workspace PDF export object
    // (and legacy root `pdf-export/{id}` if present) BEFORE deleting DB rows.
    if !Self::delete_storage_bytes_first(storage, &ws_storage_key).await {
      let _ = tx.rollback().await;
      return Ok(ReclaimOutcome::StorageDeleteFailed);
    }
    if !Self::delete_storage_bytes_first(storage, &relative_key).await {
      let _ = tx.rollback().await;
      return Ok(ReclaimOutcome::StorageDeleteFailed);
    }

    let mut deleted_db_rows = 0_u64;
    if let Some((blob_id, size, deleted_at)) = blob_row {
      let res = sqlx::query("DELETE FROM blobs WHERE blob_id = $1")
        .bind(blob_id)
        .execute(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
      deleted_db_rows += res.rows_affected();
      if res.rows_affected() > 0 && deleted_at.is_none() && size > 0 {
        sqlx::query(
          "UPDATE workspace_storage_stats
           SET blob_size = GREATEST(blob_size - $2, 0), updated_at = now()
           WHERE workspace_id = $1",
        )
        .bind(candidate.workspace_id)
        .bind(size)
        .execute(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
      }
    }

    let deleted_jobs = sqlx::query("DELETE FROM pdf_export_jobs WHERE id = $1")
      .bind(candidate.job_id)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?
      .rows_affected();
    deleted_db_rows += deleted_jobs;

    tx.commit().await.map_err(Self::map_db_err)?;
    Ok(ReclaimOutcome::Reclaimed { deleted_db_rows })
  }

  #[instrument(skip(self), fields(cutoff = %cutoff, limit))]
  async fn list_stale_orphan_blob_rows(&self, cutoff: DateTime<Utc>, limit: usize) -> AuthResult<Vec<(Uuid, String)>> {
    // Excludes `status = 'pending'` (`deleted_at IS NULL`) because zero-byte
    // pending rows remain exclusively owned by `nightly.cleanExpiredPendingBlobs`.
    let rows: Vec<(Uuid, String)> = sqlx::query_as(
      r#"
      SELECT b.workspace_id, b.key
      FROM blobs b
      WHERE (
          (b.deleted_at IS NOT NULL AND b.deleted_at <= $1)
          OR (b.deleted_at IS NULL AND b.status = 'failed' AND b.updated_at <= $1)
          OR (
            b.status <> 'pending'
            AND b.updated_at <= $1
            AND NOT EXISTS (SELECT 1 FROM workspaces w WHERE w.id = b.workspace_id)
          )
        )
        AND NOT EXISTS (
          SELECT 1 FROM doc_history_blob_pins p
          WHERE p.blob_workspace_id = b.workspace_id AND p.blob_key = b.key
        )
      ORDER BY COALESCE(b.deleted_at, b.updated_at) ASC, b.workspace_id ASC, b.key ASC
      LIMIT $2
      "#,
    )
    .bind(cutoff)
    .bind(i64::try_from(limit).unwrap_or(i64::MAX))
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(rows)
  }
}
