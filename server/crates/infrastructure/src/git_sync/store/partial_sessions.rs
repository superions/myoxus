// SPDX-License-Identifier: AGPL-3.0-or-later
//! Partial sync session and item-queue persistence for [`SqlxGitSyncStore`].

use tracing::{debug, instrument};
use uuid::Uuid;

use myoxus_domain::git_sync::{ErrorClass, GitSyncPartialItem, GitSyncPartialSession, PartialItemStatus};

use super::SqlxGitSyncStore;
use super::types::{GitSyncResult, GitSyncStoreError};

impl SqlxGitSyncStore {
  // ── Partial Sync Session Operations ─────────────────────────────────

  /// Fetch the active partial session for a profile, if one exists.
  #[instrument(skip(self), fields(profile_id = %profile_id))]
  pub async fn get_open_partial_session(&self, profile_id: Uuid) -> GitSyncResult<Option<GitSyncPartialSession>> {
    let row = sqlx::query(
      r#"
      SELECT id, profile_id, direction, source_workspace_watermark, source_git_commit_oid,
             status, total_items, processed_items, failed_items, created_run_id,
             last_run_id, created_at, updated_at, completed_at
      FROM git_sync_partial_sessions
      WHERE profile_id = $1 AND status = 'Open'
      ORDER BY created_at ASC
      LIMIT 1
      "#,
    )
    .bind(profile_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    row.map(Self::map_partial_session_row).transpose()
  }

  /// Fetch the latest partial session for status surfaces.
  #[instrument(skip(self), fields(profile_id = %profile_id))]
  pub async fn get_latest_partial_session(&self, profile_id: Uuid) -> GitSyncResult<Option<GitSyncPartialSession>> {
    let row = sqlx::query(
      r#"
      SELECT id, profile_id, direction, source_workspace_watermark, source_git_commit_oid,
             status, total_items, processed_items, failed_items, created_run_id,
             last_run_id, created_at, updated_at, completed_at
      FROM git_sync_partial_sessions
      WHERE profile_id = $1
      ORDER BY created_at DESC
      LIMIT 1
      "#,
    )
    .bind(profile_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    row.map(Self::map_partial_session_row).transpose()
  }

  /// Preview the same deterministic pending document slice that the next run
  /// will claim. The runner uses this only to admit body payloads before the
  /// reconciliation plan reaches the existing claiming boundary.
  pub async fn peek_next_pending_partial_doc_ids(&self, session_id: Uuid, limit: usize) -> GitSyncResult<Vec<Uuid>> {
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    let rows = sqlx::query_scalar::<_, Uuid>(
      r#"
      SELECT doc_id
      FROM git_sync_partial_items
      WHERE session_id = $1 AND status = 'Pending' AND doc_id IS NOT NULL
      ORDER BY sort_key ASC
      LIMIT $2
      "#,
    )
    .bind(session_id)
    .bind(limit)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(rows)
  }

  /// Create a partial session and all deterministic items in one transaction.
  #[instrument(skip(self, session, items), fields(session_id = %session.id, profile_id = %session.profile_id, items = items.len()))]
  pub async fn create_partial_session_with_items(
    &self,
    session: &GitSyncPartialSession,
    items: &[GitSyncPartialItem],
  ) -> GitSyncResult<GitSyncPartialSession> {
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;

    let row = sqlx::query(
      r#"
      INSERT INTO git_sync_partial_sessions
        (id, profile_id, direction, source_workspace_watermark, source_git_commit_oid,
         status, total_items, processed_items, failed_items, created_run_id, last_run_id,
         created_at, updated_at, completed_at)
      VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)
      RETURNING id, profile_id, direction, source_workspace_watermark, source_git_commit_oid,
                status, total_items, processed_items, failed_items, created_run_id,
                last_run_id, created_at, updated_at, completed_at
      "#,
    )
    .bind(session.id)
    .bind(session.profile_id)
    .bind(session.direction.to_string())
    .bind(session.source_workspace_watermark)
    .bind(&session.source_git_commit_oid)
    .bind(session.status.to_string())
    .bind(session.total_items)
    .bind(session.processed_items)
    .bind(session.failed_items)
    .bind(session.created_run_id)
    .bind(session.last_run_id)
    .bind(session.created_at)
    .bind(session.updated_at)
    .bind(session.completed_at)
    .fetch_one(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;

    for item in items {
      let error_class_str = item.error_class.map(|ec| ec.to_string());
      sqlx::query(
        r#"
        INSERT INTO git_sync_partial_items
          (id, session_id, profile_id, item_kind, item_key, doc_id, repo_path, sort_key,
           status, attempts, last_run_id, error_class, error_message, created_at, updated_at)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)
        "#,
      )
      .bind(item.id)
      .bind(item.session_id)
      .bind(item.profile_id)
      .bind(item.item_kind.to_string())
      .bind(&item.item_key)
      .bind(item.doc_id)
      .bind(&item.repo_path)
      .bind(&item.sort_key)
      .bind(item.status.to_string())
      .bind(item.attempts)
      .bind(item.last_run_id)
      .bind(&error_class_str)
      .bind(&item.error_message)
      .bind(item.created_at)
      .bind(item.updated_at)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
    }

    tx.commit().await.map_err(Self::map_db_err)?;
    let created = Self::map_partial_session_row(row)?;
    debug!(session_id = %created.id, total_items = created.total_items, "partial sync session created");
    Ok(created)
  }

  /// Mark and return the next pending items for a run.
  #[instrument(skip(self), fields(session_id = %session_id, run_id = %run_id, limit = limit))]
  pub async fn claim_next_partial_items(
    &self,
    session_id: Uuid,
    run_id: Uuid,
    limit: usize,
  ) -> GitSyncResult<Vec<GitSyncPartialItem>> {
    let rows = sqlx::query(
      r#"
      WITH selected AS (
        SELECT id
        FROM git_sync_partial_items
        WHERE session_id = $1 AND status = 'Pending'
        ORDER BY sort_key ASC
        LIMIT $2
        FOR UPDATE SKIP LOCKED
      )
      UPDATE git_sync_partial_items i
      SET status = 'Running',
          attempts = attempts + 1,
          last_run_id = $3,
          updated_at = now(),
          error_class = NULL,
          error_message = NULL
      FROM selected
      WHERE i.id = selected.id
      RETURNING i.id, i.session_id, i.profile_id, i.item_kind, i.item_key,
                i.doc_id, i.repo_path, i.sort_key, i.status, i.attempts,
                i.last_run_id, i.error_class, i.error_message, i.created_at, i.updated_at
      "#,
    )
    .bind(session_id)
    .bind(limit as i64)
    .bind(run_id)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    rows.into_iter().map(Self::map_partial_item_row).collect()
  }

  #[instrument(skip(self, item_ids, error_message), fields(count = item_ids.len(), status = %status))]
  pub async fn mark_partial_items(
    &self,
    item_ids: &[Uuid],
    status: PartialItemStatus,
    run_id: Uuid,
    error_class: Option<ErrorClass>,
    error_message: Option<&str>,
  ) -> GitSyncResult<()> {
    if item_ids.is_empty() {
      return Ok(());
    }
    let error_class_str = error_class.map(|ec| ec.to_string());
    sqlx::query(
      r#"
      UPDATE git_sync_partial_items
      SET status = $2,
          last_run_id = $3,
          error_class = $4,
          error_message = $5,
          updated_at = now()
      WHERE id = ANY($1)
      "#,
    )
    .bind(item_ids)
    .bind(status.to_string())
    .bind(run_id)
    .bind(&error_class_str)
    .bind(error_message)
    .execute(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(())
  }

  /// Recompute session counters and close the session when no work remains.
  #[instrument(skip(self), fields(session_id = %session_id, run_id = %run_id))]
  pub async fn refresh_partial_session_counters(
    &self,
    session_id: Uuid,
    run_id: Uuid,
  ) -> GitSyncResult<GitSyncPartialSession> {
    let row = sqlx::query(
      r#"
      WITH counts AS (
        SELECT
          COUNT(*)::int AS total,
          COUNT(*) FILTER (WHERE status IN ('Completed', 'Failed', 'Conflicted'))::int AS processed,
          COUNT(*) FILTER (WHERE status IN ('Failed', 'Conflicted'))::int AS failed,
          COUNT(*) FILTER (WHERE status IN ('Pending', 'Running'))::int AS remaining
        FROM git_sync_partial_items
        WHERE session_id = $1
      )
      UPDATE git_sync_partial_sessions s
      SET total_items = counts.total,
          processed_items = counts.processed,
          failed_items = counts.failed,
          last_run_id = $2,
          status = CASE
            WHEN counts.remaining = 0 AND counts.failed = 0 THEN 'Completed'
            WHEN counts.remaining = 0 THEN 'CompletedWithFailures'
            ELSE 'Open'
          END,
          completed_at = CASE
            WHEN counts.remaining = 0 THEN COALESCE(s.completed_at, now())
            ELSE NULL
          END,
          updated_at = now()
      FROM counts
      WHERE s.id = $1
      RETURNING s.id, s.profile_id, s.direction, s.source_workspace_watermark, s.source_git_commit_oid,
                s.status, s.total_items, s.processed_items, s.failed_items, s.created_run_id,
                s.last_run_id, s.created_at, s.updated_at, s.completed_at
      "#,
    )
    .bind(session_id)
    .bind(run_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?
    .ok_or(GitSyncStoreError::NotFound)?;

    Self::map_partial_session_row(row)
  }
}
