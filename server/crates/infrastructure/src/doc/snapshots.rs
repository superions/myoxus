// SPDX-License-Identifier: AGPL-3.0-or-later
//! [`DocSnapshotStore`] implementation for [`SqlxDocStore`].

use std::collections::BTreeSet;

use async_trait::async_trait;
use sqlx::Row;
use tracing::{instrument, trace};
use uuid::Uuid;

use myoxus_application::auth::{AuthError, AuthResult};
use myoxus_application::doc::DocSnapshotStore;

use crate::document_version::edit_capture_state::lock_key as workspace_document_lock_key;

use super::SqlxDocStore;

#[async_trait]
impl DocSnapshotStore for SqlxDocStore {
  /// Return the current compacted Yjs snapshot.
  ///
  /// Scope is a workspace UUID or authoritative userspace owner UUID. The
  /// single-snapshot model stores at most one row per document; `None` means
  /// the scoped document has not been compacted.
  #[instrument(skip(self))]
  async fn get_snapshot(&self, workspace_id: Uuid, doc_id: Uuid) -> AuthResult<Option<Vec<u8>>> {
    trace!(%workspace_id, %doc_id, "get_snapshot");
    let row = sqlx::query(
      "SELECT payload FROM doc_snapshots WHERE doc_id = $2
       AND (workspace_id = $1 OR EXISTS (
         SELECT 1 FROM docs WHERE id = $2 AND userspace_owner_id = $1
       ))",
    )
    .bind(workspace_id)
    .bind(doc_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    let snapshot = row.map(|r| r.get::<Vec<u8>, _>("payload"));
    trace!(
      %workspace_id, %doc_id,
      found = snapshot.is_some(),
      snapshot_size = snapshot.as_ref().map(|s| s.len()).unwrap_or(0),
      "fetched doc snapshot"
    );
    Ok(snapshot)
  }

  /// Load snapshot payload and compaction metadata in one database read.
  ///
  /// `updated_at` reflects the maximum timestamp among merged updates, not the
  /// wall-clock compaction time, so document timestamp headers remain stable.
  #[instrument(skip(self))]
  async fn get_snapshot_with_meta(
    &self,
    workspace_id: Uuid,
    doc_id: Uuid,
  ) -> AuthResult<Option<myoxus_application::doc::DocSnapshotMeta>> {
    use myoxus_application::doc::DocSnapshotMeta;
    trace!(%workspace_id, %doc_id, "get_snapshot_with_meta");
    let row = sqlx::query(
      "SELECT payload, updated_at, last_sequence FROM doc_snapshots WHERE doc_id = $2
       AND (workspace_id = $1 OR EXISTS (
         SELECT 1 FROM docs WHERE id = $2 AND userspace_owner_id = $1
       ))",
    )
    .bind(workspace_id)
    .bind(doc_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    Ok(row.map(|r| DocSnapshotMeta {
      payload: r.get("payload"),
      updated_at: r.get("updated_at"),
      last_sequence: r.get("last_sequence"),
    }))
  }

  /// Persist a compacted snapshot and its relational side effects atomically.
  ///
  /// Limit enforcement, snapshot upsert, update cleanup, outbox publication,
  /// storage statistics, and title backfill share one transaction. Cache
  /// invalidation runs after commit and is best effort.
  ///
  /// `updated_at` uses the maximum timestamp of the merged updates rather than
  /// `now()`, preserving the `space:load-doc-timestamps` clock contract.
  #[instrument(skip(self, payload))]
  async fn save_snapshot(
    &self,
    doc_id: Uuid,
    workspace_id: Uuid,
    payload: Vec<u8>,
    last_sequence: i64,
  ) -> AuthResult<()> {
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    // The sync scope is the user's UUID; quota and binary storage belong to
    // the canonical personal workspace, including after a team is deleted.
    let owner: Option<Uuid> = sqlx::query_scalar("SELECT userspace_owner_id FROM docs WHERE id=$1")
      .bind(doc_id)
      .fetch_optional(&mut *tx)
      .await
      .map_err(Self::map_db_err)?
      .flatten();
    let lock_space_id = owner.unwrap_or(workspace_id);
    let workspace_id = if let Some(owner) = owner {
      let personal = Self::personal_storage_workspace(&mut tx, owner).await?;
      if workspace_id != owner && workspace_id != personal {
        return Err(AuthError::NotFound("private document".into()));
      }
      personal
    } else {
      workspace_id
    };
    let mut locked_docs = BTreeSet::from([doc_id]);
    locked_docs.extend(Self::title_projection_lock_candidates_in_tx(&mut tx, workspace_id, doc_id, &payload).await?);
    tx.rollback().await.map_err(Self::map_db_err)?;
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    for locked_doc_id in locked_docs.iter().copied() {
      sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1)::bigint)")
        .bind(workspace_document_lock_key(lock_space_id, locked_doc_id))
        .execute(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
    }

    // Section 1: enforce the resolved technical storage limit.
    // Priority chain (see quota_resolver::resolve_effective_quota_with_config):
    //   1. workspaces.storage_quota_bytes (workspace-level override)
    //   2. config default_workspace_quota_mb
    //   4. 0 = unlimited
    //
    // Prefer the Redis projection; on a miss, resolve the complete override
    // hierarchy from SQL. Zero means unlimited.
    let effective_quota = if let Some(cache) = &self.quota_cache {
      match cache.get_quota(workspace_id).await {
        Some(q) => q,
        None => {
          // Cache-Miss: resolve via JOIN query honouring the full 4-level hierarchy.
          let effective =
            crate::quota_resolver::resolve_effective_quota(&self.pool, workspace_id, self.default_workspace_quota_mb)
              .await;
          cache.set_quota(workspace_id, effective).await;
          effective
        }
      }
    } else {
      // No cache: resolve directly via JOIN query.
      crate::quota_resolver::resolve_effective_quota(&self.pool, workspace_id, self.default_workspace_quota_mb).await
    };

    if effective_quota > 0 {
      // Resolve current snapshot plus blob usage from cache or SQL.
      let current_usage = if let Some(cache) = &self.quota_cache {
        match cache.get_usage(workspace_id).await {
          Some((snap, blob)) => (snap + blob) as i64,
          None => {
            let usage: i64 = sqlx::query_scalar(
              "SELECT COALESCE(snapshot_size, 0) + COALESCE(blob_size, 0) FROM workspace_storage_stats WHERE workspace_id = $1",
            )
            .bind(workspace_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(Self::map_db_err)?
            .unwrap_or(0);
            usage
          }
        }
      } else {
        sqlx::query_scalar(
          "SELECT COALESCE(snapshot_size, 0) + COALESCE(blob_size, 0) FROM workspace_storage_stats WHERE workspace_id = $1",
        )
        .bind(workspace_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(Self::map_db_err)?
        .unwrap_or(0)
      };

      // Saturating addition keeps pathological sizes from wrapping the limit
      // check.
      let projected = (current_usage as u64).saturating_add(payload.len() as u64);
      if projected > effective_quota {
        tracing::warn!(
          %workspace_id, %doc_id, current_usage, quota = effective_quota, payload_len = payload.len(),
          "snapshot write rejected: storage quota exceeded"
        );
        return Err(AuthError::StorageQuotaExceeded {
          workspace_id,
          current_bytes: current_usage as u64,
          write_bytes: payload.len() as u64,
          quota_bytes: effective_quota,
        });
      }
    }

    // Section 2: upsert the single snapshot. Its clock is the latest merged
    // update timestamp, preserving incremental timestamp queries. `now()` is
    // used only when no source update remains.
    let snapshot_payload_size = payload.len();
    sqlx::query(
      r#"
            INSERT INTO doc_snapshots (doc_id, workspace_id, payload, last_sequence, updated_at)
            VALUES ($1, $2, $3, $4,
              COALESCE(
                (SELECT MAX(server_timestamp) FROM doc_updates WHERE doc_id = $1 AND sequence <= $4),
                now()
              )
            )
            ON CONFLICT (doc_id) DO UPDATE SET
                payload = EXCLUDED.payload,
                last_sequence = EXCLUDED.last_sequence,
                updated_at = COALESCE(
                  (SELECT MAX(server_timestamp) FROM doc_updates WHERE doc_id = $1 AND sequence <= $4),
                  now()
                )
            "#,
    )
    .bind(doc_id)
    .bind(workspace_id)
    .bind(payload)
    .bind(last_sequence)
    .execute(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;

    // Section 3: remove updates included in the snapshot; later sequences stay.
    let deleted = sqlx::query(
      "DELETE FROM doc_updates updates
       WHERE updates.doc_id = $1 AND updates.sequence <= $2
         AND NOT EXISTS (
           SELECT 1 FROM outbox_events event
           WHERE event.event_type = 'workspace_doc_broadcast'
             AND event.processed_at IS NULL
             AND event.aggregate_id = $1::text
             AND (
               (event.payload->>'sequence')::bigint = updates.sequence
               OR EXISTS (
                 SELECT 1
                 FROM jsonb_array_elements(COALESCE(event.payload->'updates', '[]'::jsonb)) item
                 WHERE item->>'docId' = $1::text
                   AND (item->>'sequence')::bigint = updates.sequence
               )
             )
         )",
    )
    .bind(doc_id)
    .bind(last_sequence)
    .execute(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;

    // Keep search-refresh intent atomic with the compacted snapshot.
    Self::append_doc_updated_outbox(&mut tx, doc_id, workspace_id).await?;

    // Section 5: recompute snapshot usage from source rows. Delta accounting
    // would drift under concurrent compactions; blob usage is retained.
    // Guard with EXISTS: if the workspace was concurrently deleted, skip the stats
    // update instead of failing with a FK violation that would roll back the snapshot.
    sqlx::query(
      r#"
      INSERT INTO workspace_storage_stats (workspace_id, snapshot_size, blob_size, updated_at)
      SELECT $1,
        COALESCE((SELECT SUM(length(payload)) FROM doc_snapshots WHERE workspace_id = $1), 0),
        0, now()
      WHERE EXISTS (
        SELECT 1 FROM workspaces
         WHERE id = $1
           AND lifecycle_state = 'active'
           AND deleted_at IS NULL
      )
      ON CONFLICT (workspace_id) DO UPDATE SET
        snapshot_size = COALESCE(
          (SELECT SUM(length(payload)) FROM doc_snapshots WHERE workspace_id = $1), 0),
        updated_at = now()
      "#,
    )
    .bind(workspace_id)
    .execute(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;

    // Re-read the new snapshot plus any retained tail under the document lock.
    // This preserves an intentionally empty current title even when the
    // compacted snapshot was produced from an older non-empty state.
    if let Some(root) = Self::project_leaf_title_in_tx(
      &mut tx,
      workspace_id,
      doc_id,
      chrono::Utc::now(),
      locked_docs.contains(&workspace_id),
    )
    .await?
    {
      Self::append_workspace_doc_broadcast_outbox(
        &mut tx,
        doc_id,
        workspace_id,
        None,
        "snapshot_title_projection",
        std::slice::from_ref(&root),
      )
      .await?;
    }

    tracing::info!(
      %doc_id,
      last_sequence,
      deleted_updates = deleted.rows_affected(),
      "snapshot saved, old updates deleted, doc_updated event emitted, storage stats updated"
    );
    trace!(
      new_snapshot_size = snapshot_payload_size,
      deleted_update_count = deleted.rows_affected(),
      "snapshot saved after compaction"
    );

    tx.commit().await.map_err(Self::map_db_err)?;

    // After commit, invalidate the best-effort usage cache so the next check
    // observes the committed statistics.
    if let Some(cache) = &self.quota_cache {
      cache.invalidate_usage(workspace_id).await;
    }

    Ok(())
  }
}
