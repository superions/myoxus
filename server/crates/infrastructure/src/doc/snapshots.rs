// SPDX-License-Identifier: AGPL-3.0-or-later
//! Transactional [`DocSnapshotStore`] implementation for [`SqlxDocStore`].
//!
//! This module is the sole transactional owner of compacted leaf snapshot
//! replacement ([`SqlxDocStore::replace_document_snapshot_in_tx`], including
//! `doc_updates` supersession cleanup, `docs.sync_state_vector_v1` and named-
//! version dirty invalidation, root title projection, and `doc_updated` search
//! outbox events), leaf soft-deletion ([`SqlxDocStore::trash_workspace_document_in_tx`]),
//! Organizer (`db$<workspace_id>$folders`) lock resolution / materialization /
//! plan application, and `workspace_storage_stats.snapshot_size` recomputation.
//! Raw `doc_snapshots` DML outside [`SqlxDocStore`] is forbidden by
//! `git_sync_source_guard_test` (`inv_gitsync_source_02`).

use std::collections::BTreeSet;

use async_trait::async_trait;
use sqlx::Row;
use tracing::{instrument, trace};
use uuid::Uuid;

use myoxus_application::auth::{AuthError, AuthResult};
use myoxus_application::doc::DocSnapshotStore;

use crate::document_version::edit_capture_state::lock_key as workspace_document_lock_key;

use super::SqlxDocStore;

/// Parameters for [`SqlxDocStore::replace_document_snapshot_in_tx`].
pub(crate) struct ReplaceDocumentSnapshot<'a> {
  pub workspace_id: Uuid,
  pub doc_id: Uuid,
  pub payload: &'a [u8],
  pub observed_at: chrono::DateTime<chrono::Utc>,
  pub project_root_title: bool,
  pub actor_user_id: Option<Uuid>,
  pub broadcast_operation: &'a str,
}

impl SqlxDocStore {
  /// Recompute `workspace_storage_stats.snapshot_size` from persisted
  /// `doc_snapshots` and retained workbook packages inside the caller's transaction.
  ///
  /// Batch callers (such as Git Sync `commit_post_push`) invoke this once per
  /// transaction after all document snapshot writes complete to avoid O(N²)
  /// full-workspace sums. Skips safely if the workspace was concurrently
  /// deleted so no foreign-key violation rolls back the transaction.
  pub(crate) async fn recompute_workspace_snapshot_storage_stats_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
  ) -> AuthResult<()> {
    Self::lock_storage_in_tx(tx, workspace_id).await?;
    sqlx::query(
      "UPDATE workspace_storage_stats s SET snapshot_size=workspace_snapshot_bytes($1), updated_at=now()
       FROM workspaces w WHERE s.workspace_id=$1 AND w.id=s.workspace_id
       AND w.lifecycle_state='active' AND w.deleted_at IS NULL",
    )
    .bind(workspace_id)
    .execute(&mut **tx)
    .await
    .map_err(Self::map_db_err)?;
    Ok(())
  }

  /// Atomically replace a `doc_kind = 'content'` leaf document's compacted
  /// snapshot inside the caller's transaction.
  ///
  /// # Lock contract
  /// The caller must already hold the sorted advisory document lock
  /// ([`SqlxDocStore::lock_page_lifecycle_document_set`] or
  /// [`SqlxDocStore::lock_page_lifecycle_documents`]) covering `doc_id` (and
  /// `workspace_id` whenever `project_root_title` is `true`).
  ///
  /// # Invariants enforced
  /// - Rejects missing, root, blocked, non-`content`, and Guide documents.
  /// - Advances `last_sequence` past `GREATEST(MAX(doc_updates.sequence), prev_last_sequence)`
  ///   so any superseded browser `doc_updates` can never resurrect on read even
  ///   while pinned by an unprocessed `workspace_doc_broadcast` outbox event.
  /// - Deletes superseded `doc_updates` (preserving the pending broadcast guard).
  /// - Invalidates `docs.sync_state_vector_v1` so subsequent Yjs pushes cannot
  ///   fast-path against a stale pre-replacement clock vector, and marks any
  ///   named version dirty (`mark_named_version_dirty_in_tx`).
  /// - Emits a transactional `doc_updated` search outbox event.
  /// - Optionally projects updated leaf title to workspace root `meta.pages`
  ///   and appends its `workspace_doc_broadcast` outbox event.
  /// - Leaves `recompute_workspace_snapshot_storage_stats_in_tx` to the caller
  ///   so bulk imports pay O(1) stats recomputation per batch.
  pub(crate) async fn replace_document_snapshot_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    req: ReplaceDocumentSnapshot<'_>,
  ) -> AuthResult<i64> {
    let target: Option<(String, bool, bool)> = sqlx::query_as(
      "SELECT doc_kind, is_workspace_root, blocked
         FROM docs
        WHERE id = $1 AND workspace_id = $2
        FOR UPDATE",
    )
    .bind(req.doc_id)
    .bind(req.workspace_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(Self::map_db_err)?;
    let Some((doc_kind, is_workspace_root, blocked)) = target else {
      return Err(AuthError::NotFound("document".into()));
    };
    Self::require_standard_page_in_tx(tx, req.doc_id).await?;
    if is_workspace_root || blocked || doc_kind != "content" {
      return Err(AuthError::InvalidInput(format!(
        "cannot overwrite protected or non-content document ({doc_kind})"
      )));
    }
    crate::document_metadata::reject_guide_content_write(tx, req.doc_id)
      .await
      .map_err(|error| AuthError::InvalidInput(error.to_string()))?;

    let next_sequence: i64 = sqlx::query_scalar(
      "SELECT GREATEST(
         COALESCE((SELECT MAX(sequence) FROM doc_updates WHERE workspace_id = $2 AND doc_id = $1), 0),
         COALESCE((SELECT last_sequence FROM doc_snapshots WHERE workspace_id = $2 AND doc_id = $1), 0)
       ) + 1",
    )
    .bind(req.doc_id)
    .bind(req.workspace_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(Self::map_db_err)?;

    let snapshot_result = sqlx::query(
      "INSERT INTO doc_snapshots (doc_id, workspace_id, payload, last_sequence, updated_at)
       VALUES ($1, $2, $3, $4, $5)
       ON CONFLICT (doc_id) DO UPDATE SET
         payload = EXCLUDED.payload,
         last_sequence = EXCLUDED.last_sequence,
         updated_at = EXCLUDED.updated_at
       WHERE doc_snapshots.workspace_id = EXCLUDED.workspace_id",
    )
    .bind(req.doc_id)
    .bind(req.workspace_id)
    .bind(req.payload)
    .bind(next_sequence)
    .bind(req.observed_at)
    .execute(&mut **tx)
    .await
    .map_err(Self::map_db_err)?;
    if snapshot_result.rows_affected() != 1 {
      return Err(AuthError::InvalidInput(format!(
        "snapshot {} conflicts with existing workspace ownership",
        req.doc_id
      )));
    }

    // Remove superseded updates while preserving any row still referenced by
    // an unprocessed broadcast outbox event. Because `last_sequence` advanced
    // past them, retained broadcast rows cannot resurrect on subsequent reads.
    sqlx::query(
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
    .bind(req.doc_id)
    .bind(next_sequence)
    .execute(&mut **tx)
    .await
    .map_err(Self::map_db_err)?;

    // Invalidate the cached Yjs state vector so `push_update` re-reads the
    // replaced snapshot rather than misclassifying incoming updates against
    // stale pre-replacement struct clocks.
    sqlx::query("UPDATE docs SET sync_state_vector_v1 = NULL WHERE id = $1")
      .bind(req.doc_id)
      .execute(&mut **tx)
      .await
      .map_err(Self::map_db_err)?;
    crate::document_metadata::PgDocumentMetadataRepository::mark_named_version_dirty_in_tx(tx, req.doc_id)
      .await
      .map_err(Self::map_db_err)?;

    Self::append_doc_updated_outbox(tx, req.doc_id, req.workspace_id).await?;

    if req.project_root_title
      && let Some(root) = Self::project_leaf_title_in_tx(tx, req.workspace_id, req.doc_id, req.observed_at, true)
        .await
        .map_err(|error| AuthError::Storage(error.to_string()))?
    {
      Self::append_workspace_doc_broadcast_outbox(
        tx,
        req.doc_id,
        req.workspace_id,
        req.actor_user_id,
        req.broadcast_operation,
        std::slice::from_ref(&root),
      )
      .await
      .map_err(|error| AuthError::Storage(error.to_string()))?;
    }

    Ok(next_sequence)
  }

  /// Synchronize `meta.pages[].trash` on the workspace root Yjs document if an
  /// entry for `external_id` exists in the current root state, emitting the
  /// corresponding `workspace_doc_broadcast` outbox event.
  ///
  /// The caller must already hold the workspace-root advisory lock.
  pub(crate) async fn sync_root_page_trash_if_present_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
    doc_id: Uuid,
    external_id: &str,
    is_trashed: bool,
    actor_user_id: Option<Uuid>,
    committed_at: chrono::DateTime<chrono::Utc>,
  ) -> AuthResult<bool> {
    let root_state = Self::load_full_doc_in_tx(tx, workspace_id, workspace_id).await?;
    if root_state.is_empty() {
      return Ok(false);
    }
    let mutation = yjs::update_root_page_metadata(
      &root_state,
      external_id,
      None,
      Some(is_trashed),
      None,
      committed_at.timestamp_millis(),
    )
    .map_err(AuthError::Storage)?;
    if mutation.matched_entries == 0 || mutation.update.is_empty() {
      return Ok(false);
    }
    let root = Self::append_lifecycle_delta(tx, workspace_id, workspace_id, mutation.update)
      .await
      .map_err(|error| AuthError::Storage(error.to_string()))?;
    Self::append_workspace_doc_broadcast_outbox(
      tx,
      doc_id,
      workspace_id,
      actor_user_id,
      "set_trash",
      std::slice::from_ref(&root),
    )
    .await
    .map_err(|error| AuthError::Storage(error.to_string()))?;
    Ok(true)
  }

  /// Soft-delete a `doc_kind = 'content'` leaf document inside the caller's
  /// transaction, synchronizing workspace root `meta.pages[].trash` and
  /// emitting the transactional `doc_updated` search outbox event.
  ///
  /// The caller must already hold the sorted page-lifecycle advisory lock
  /// covering `workspace_id` and `doc_id`. Returns `true` when the row
  /// transitioned from active to trashed.
  pub(crate) async fn trash_workspace_document_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
    doc_id: Uuid,
    actor_user_id: Option<Uuid>,
    committed_at: chrono::DateTime<chrono::Utc>,
  ) -> AuthResult<bool> {
    let external_id: Option<String> = sqlx::query_scalar(
      "UPDATE docs
          SET deleted_at = $3,
              updated_by = COALESCE($4, updated_by),
              updated_at = $3
        WHERE id = $1
          AND workspace_id = $2
          AND deleted_at IS NULL
          AND doc_kind = 'content'
          AND NOT is_workspace_root
          AND NOT blocked
       RETURNING external_id",
    )
    .bind(doc_id)
    .bind(workspace_id)
    .bind(committed_at)
    .bind(actor_user_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(Self::map_db_err)?;
    let Some(external_id) = external_id else {
      return Ok(false);
    };
    Self::sync_root_page_trash_if_present_in_tx(
      tx,
      workspace_id,
      doc_id,
      &external_id,
      true,
      actor_user_id,
      committed_at,
    )
    .await?;
    Self::append_doc_updated_outbox(tx, doc_id, workspace_id).await?;
    Ok(true)
  }

  /// Resolve the deterministic `db$<workspace_id>$folders` Organizer document ID
  /// under the first-create advisory lock **before** acquiring the sorted
  /// [`Self::lock_page_lifecycle_document_set`] lock set.
  ///
  /// Returning `(doc_id, needs_insert)` instead of executing `INSERT INTO docs`
  /// immediately preserves the canonical `{root, organizer} -> workspaces` lock
  /// order (`workspace_import.rs`), preventing AB-BA deadlocks with workspace
  /// moves when cold-starting the Organizer document row. Callers must invoke
  /// [`Self::materialize_organizer_doc_row_in_tx`] once `needs_insert` is `true`
  /// **after** `lock_page_lifecycle_document_set` completes.
  pub(crate) async fn resolve_organizer_doc_id_for_lock_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
  ) -> AuthResult<(Uuid, bool)> {
    let external_id = format!("db${workspace_id}$folders");
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1)::bigint)")
      .bind(
        crate::document_metadata::initial_sync_audit::workspace_document_first_create_lock_key(
          workspace_id,
          &external_id,
        ),
      )
      .execute(&mut **tx)
      .await
      .map_err(Self::map_db_err)?;

    if let Some(doc_id) = sqlx::query_scalar::<_, Uuid>(
      "SELECT id FROM docs
        WHERE workspace_id = $1 AND external_id = $2 AND deleted_at IS NULL",
    )
    .bind(workspace_id)
    .bind(&external_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(Self::map_db_err)?
    {
      return Ok((doc_id, false));
    }

    let doc_id = Uuid::new_v5(
      &workspace_id,
      format!("system-document:{workspace_id}:{external_id}").as_bytes(),
    );
    Ok((doc_id, true))
  }

  /// Materialize a missing `db$<workspace_id>$folders` Organizer `docs` row
  /// **after** [`Self::lock_page_lifecycle_document_set`] has acquired the
  /// sorted advisory locks (while still holding the first-create lock from
  /// [`Self::resolve_organizer_doc_id_for_lock_in_tx`]).
  pub(crate) async fn materialize_organizer_doc_row_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
    organizer_doc_id: Uuid,
    actor_user_id: Uuid,
  ) -> AuthResult<()> {
    let external_id = format!("db${workspace_id}$folders");
    sqlx::query(
      "INSERT INTO docs
         (id, workspace_id, external_id, title, is_workspace_root, doc_kind, created_by, updated_by)
       VALUES ($1, $2, $3, '', false, 'system', $4, $4)
       ON CONFLICT (id) DO NOTHING",
    )
    .bind(organizer_doc_id)
    .bind(workspace_id)
    .bind(&external_id)
    .bind(actor_user_id)
    .execute(&mut **tx)
    .await
    .map_err(Self::map_db_err)?;
    Ok(())
  }

  /// Apply a [`myoxus_application::git_sync::hierarchy::PreparedOrganizerPlan`]
  /// atomically to the already-locked `db$<workspace_id>$folders` Organizer
  /// document, reconcile overview projections, and append the
  /// `workspace_doc_broadcast` outbox event inside the caller's transaction.
  ///
  /// Returns the actual number of folders created or pruned.
  pub(crate) async fn apply_git_sync_organizer_plan_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
    organizer_doc_id: Uuid,
    actor_user_id: Uuid,
    broadcast_operation: &str,
    plan: &myoxus_application::git_sync::hierarchy::PreparedOrganizerPlan,
  ) -> AuthResult<i32> {
    if plan.is_empty() {
      return Ok(0);
    }
    let locked_organizer: Option<Uuid> = sqlx::query_scalar(
      "SELECT id FROM docs
        WHERE id = $1 AND workspace_id = $2 AND deleted_at IS NULL
        FOR UPDATE",
    )
    .bind(organizer_doc_id)
    .bind(workspace_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(Self::map_db_err)?;
    if locked_organizer.is_none() {
      return Err(AuthError::NotFound("workspace organizer document".to_string()));
    }

    // Re-check live overview introductions under lock so a concurrently
    // attached folder intro is never orphaned by empty-folder pruning.
    let mut effective_plan = plan.clone();
    if !effective_plan.folder_deletes.is_empty() {
      let candidate_ids: Vec<String> = effective_plan
        .folder_deletes
        .iter()
        .map(|delete| delete.folder_id.clone())
        .collect();
      let protected_overview_folders: Vec<String> = sqlx::query_scalar(
        "SELECT wod.folder_id
           FROM workspace_overview_documents wod
           JOIN docs d ON d.id = wod.doc_id AND d.workspace_id = wod.workspace_id
          WHERE wod.workspace_id = $1
            AND wod.folder_id = ANY($2)
            AND wod.folder_deleted_at IS NULL
            AND d.doc_kind = 'overview'
            AND d.deleted_at IS NULL",
      )
      .bind(workspace_id)
      .bind(&candidate_ids)
      .fetch_all(&mut **tx)
      .await
      .map_err(Self::map_db_err)?;
      if !protected_overview_folders.is_empty() {
        let protected: std::collections::HashSet<&str> =
          protected_overview_folders.iter().map(String::as_str).collect();
        effective_plan
          .folder_deletes
          .retain(|delete| !protected.contains(delete.folder_id.as_str()));
      }
    }

    let current_payload = Self::load_full_doc_in_tx(tx, workspace_id, organizer_doc_id).await?;
    let delta =
      myoxus_application::organizer::project_git_sync_organizer_plan(&current_payload, workspace_id, &effective_plan)
        .map_err(|error| AuthError::Storage(format!("git-sync organizer update failed: {error}")))?;
    if delta.update.is_empty() {
      return Ok(0);
    }

    let persisted = Self::append_lifecycle_delta(tx, workspace_id, organizer_doc_id, delta.update)
      .await
      .map_err(|error| AuthError::Storage(error.to_string()))?;
    let mut updates = vec![persisted];
    let after_payload = Self::load_full_doc_in_tx(tx, workspace_id, organizer_doc_id).await?;
    if let Some(overview_delta) = crate::workspace_overview::reconcile_organizer_overview_projection_in_tx(
      tx,
      workspace_id,
      organizer_doc_id,
      Some(after_payload),
    )
    .await?
    {
      updates.push(overview_delta);
    }
    Self::append_workspace_doc_broadcast_outbox(
      tx,
      organizer_doc_id,
      workspace_id,
      Some(actor_user_id),
      broadcast_operation,
      &updates,
    )
    .await
    .map_err(|error| AuthError::Storage(error.to_string()))?;

    Ok(delta.folders_synced)
  }
}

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

    Self::require_non_workbook_in_tx(&mut tx, doc_id).await?;
    // Section 1: enforce the resolved technical storage limit.
    // Priority chain (see quota_resolver::resolve_effective_quota):
    //   1. workspaces.storage_quota_bytes (workspace-level override)
    //   2. config default_workspace_quota_mb
    //   3. 0 = unlimited
    //
    // Prefer the Redis projection; on a miss, resolve the complete override
    // hierarchy from SQL. Zero means unlimited.
    let effective_quota = if let Some(cache) = &self.quota_cache {
      match cache.get_quota(workspace_id).await {
        Some(q) => q,
        None => {
          // Cache miss: resolve via SQL query honoring the full 3-level hierarchy.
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
    Self::recompute_workspace_snapshot_storage_stats_in_tx(&mut tx, workspace_id).await?;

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
