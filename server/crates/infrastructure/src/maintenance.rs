// SPDX-License-Identifier: AGPL-3.0-or-later
//! PostgreSQL adapter for bounded cross-capability retention rules.

use async_trait::async_trait;
use sqlx::PgPool;

use myoxus_application::{
  auth::{AuthError, AuthResult},
  maintenance::RetentionRepository,
};

const BATCH_LIMIT: i64 = 5000;

pub struct SqlxRetentionRepository {
  pool: PgPool,
}

impl SqlxRetentionRepository {
  pub fn new(pool: PgPool) -> Self {
    Self { pool }
  }

  async fn drain_document_histories(&self, days: i64) -> AuthResult<u64> {
    let days = i32::try_from(days).unwrap_or(i32::MAX);
    let workspaces: Vec<uuid::Uuid> = sqlx::query_scalar(
      "SELECT DISTINCT h.workspace_id
       FROM doc_histories h
       WHERE h.created_at < NOW() - make_interval(days => $1)
         AND NOT EXISTS (
           SELECT 1 FROM document_version v WHERE v.doc_history_id = h.id
         )
       ORDER BY h.workspace_id ASC",
    )
    .bind(days)
    .fetch_all(&self.pool)
    .await
    .map_err(|error| AuthError::Storage(error.to_string()))?;

    let mut total = 0;
    for workspace_id in workspaces {
      let mut contended_retries = 0;
      loop {
        let mut tx = self
          .pool
          .begin()
          .await
          .map_err(|error| AuthError::Storage(error.to_string()))?;
        // Canonical lock order: lock `workspace_storage_stats(ws) FOR UPDATE`
        // BEFORE selecting/deleting `doc_histories` (whose `AFTER DELETE` trigger
        // fires `release_text_doc_package`).
        sqlx::query(
          "INSERT INTO workspace_storage_stats (workspace_id, snapshot_size, blob_size)
           SELECT id, 0, 0 FROM workspaces WHERE id = $1
           ON CONFLICT (workspace_id) DO NOTHING",
        )
        .bind(workspace_id)
        .execute(&mut *tx)
        .await
        .map_err(|error| AuthError::Storage(error.to_string()))?;
        sqlx::query("SELECT workspace_id FROM workspace_storage_stats WHERE workspace_id = $1 FOR UPDATE")
          .bind(workspace_id)
          .fetch_optional(&mut *tx)
          .await
          .map_err(|error| AuthError::Storage(error.to_string()))?;

        let result = sqlx::query(
          "WITH candidates AS (
             SELECT h.id
             FROM doc_histories h
             WHERE h.workspace_id = $1
               AND h.created_at < NOW() - make_interval(days => $2)
               AND NOT EXISTS (
                 SELECT 1 FROM document_version v WHERE v.doc_history_id = h.id
               )
             ORDER BY h.id
             FOR UPDATE OF h SKIP LOCKED
             LIMIT $3
           )
           DELETE FROM doc_histories h
           USING candidates c
           WHERE h.id = c.id",
        )
        .bind(workspace_id)
        .bind(days)
        .bind(BATCH_LIMIT)
        .execute(&mut *tx)
        .await
        .map_err(|error| AuthError::Storage(error.to_string()))?;
        let affected = result.rows_affected();
        tx.commit()
          .await
          .map_err(|error| AuthError::Storage(error.to_string()))?;

        total += affected;
        if affected > 0 {
          contended_retries = 0;
        } else {
          let remaining: bool = sqlx::query_scalar(
            "SELECT EXISTS (
               SELECT 1 FROM doc_histories h
               WHERE h.workspace_id = $1
                 AND h.created_at < NOW() - make_interval(days => $2)
                 AND NOT EXISTS (
                   SELECT 1 FROM document_version v WHERE v.doc_history_id = h.id
                 )
             )",
          )
          .bind(workspace_id)
          .bind(days)
          .fetch_one(&self.pool)
          .await
          .map_err(|error| AuthError::Storage(error.to_string()))?;
          if !remaining || contended_retries >= 2 {
            break;
          }
          contended_retries += 1;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
      }
    }
    Ok(total)
  }

  async fn drain(&self, operation: RetentionOperation) -> AuthResult<u64> {
    let mut total = 0;
    loop {
      let result = match operation {
        RetentionOperation::Sessions => {
          sqlx::query("DELETE FROM sessions WHERE id IN (SELECT id FROM sessions WHERE expires_at < NOW() LIMIT $1)")
            .bind(BATCH_LIMIT)
            .execute(&self.pool)
            .await
        }
        RetentionOperation::Notifications(days) => {
          // Preserve inserted-only Task and Document Review delivery evidence until
          // their outbox receipt is terminal, including a crash after optional SMTP delivery.
          sqlx::query(
            "DELETE FROM notifications WHERE id IN (SELECT id FROM notifications \
           WHERE created_at < NOW() - make_interval(days => $1) \
             AND NOT (notification_type IN ('database.row.assigned', 'database.task.changed') \
               AND EXISTS (SELECT 1 FROM outbox_events event \
                 WHERE event.id::text = notifications.payload->>'taskNotificationEventId' \
                   AND event.event_type='database_task_notification' \
                   AND event.payload->'deliveryComplete' IS DISTINCT FROM 'true'::jsonb)) \
             AND NOT (notification_type LIKE 'document_review.%' \
               AND EXISTS (SELECT 1 FROM outbox_events event \
                 WHERE event.id::text = notifications.payload->>'reviewNotificationEventId' \
                   AND event.event_type IN ('document_review_notification', 'document_review_reminder_due') \
                   AND event.payload->'deliveryComplete' IS DISTINCT FROM 'true'::jsonb)) LIMIT $2)",
          )
          .bind(i32::try_from(days).unwrap_or(i32::MAX))
          .bind(BATCH_LIMIT)
          .execute(&self.pool)
          .await
        }
        RetentionOperation::PendingBlobs(hours) => {
          sqlx::query(
            "DELETE FROM blobs WHERE ctid IN (SELECT ctid FROM blobs WHERE status = 'pending' \
           AND created_at < NOW() - make_interval(hours => $1) LIMIT $2)",
          )
          .bind(i32::try_from(hours).unwrap_or(i32::MAX))
          .bind(BATCH_LIMIT)
          .execute(&self.pool)
          .await
        }
        RetentionOperation::ProcessedOutbox(days) => {
          // Task and Document Review handoffs are acknowledged before delivery.
          // Preserve replay receipts until the worker durably records delivery or terminal drop.
          sqlx::query(
            "DELETE FROM outbox_events WHERE id IN (SELECT id FROM outbox_events \
           WHERE processed_at IS NOT NULL AND processed_at < NOW() - make_interval(days => $1) \
           AND (event_type NOT IN ('database_task_notification', 'document_review_notification', 'document_review_reminder_due') \
             OR payload->'deliveryComplete' = 'true'::jsonb) LIMIT $2)",
          )
          .bind(i32::try_from(days).unwrap_or(i32::MAX))
          .bind(BATCH_LIMIT)
          .execute(&self.pool)
          .await
        }
        RetentionOperation::AuditLogs(days) => {
          sqlx::query(
            "DELETE FROM admin_audit_log WHERE id IN (SELECT id FROM admin_audit_log \
           WHERE created_at < NOW() - make_interval(days => $1) ORDER BY created_at ASC, id ASC LIMIT $2)",
          )
          .bind(i32::try_from(days).unwrap_or(i32::MAX))
          .bind(BATCH_LIMIT)
          .execute(&self.pool)
          .await
        }
        RetentionOperation::RegisteredOccurrences => {
          // Native queue retries no longer consult SQL after outbox handoff.
          // The current cursor remains evidence during startup registration.
          sqlx::query(
            "WITH candidates AS (
            SELECT o.id FROM scheduling_occurrences o JOIN scheduling_schedules s ON s.id=o.schedule_id
            WHERE o.native_job_id IS NOT NULL AND s.target_json->>'kind'='registered_job'
              AND o.nominal_due_at < now()
              AND (s.next_due_at IS NULL OR o.nominal_due_at < s.next_due_at)
              AND NOT EXISTS (SELECT FROM outbox_events e WHERE e.processed_at IS NULL
                AND e.event_type='registered_job_due' AND e.payload->>'dispatchId'=o.dispatch_id::text)
            LIMIT $1 FOR UPDATE OF o SKIP LOCKED)
            DELETE FROM scheduling_occurrences o USING candidates c WHERE o.id=c.id",
          )
          .bind(BATCH_LIMIT)
          .execute(&self.pool)
          .await
        }
        RetentionOperation::MergedDocumentUpdates => {
          sqlx::query(
            "DELETE FROM doc_updates WHERE id IN (SELECT du.id FROM doc_updates du \
           JOIN doc_snapshots ds ON du.doc_id = ds.doc_id WHERE du.sequence <= ds.last_sequence LIMIT $1)",
          )
          .bind(BATCH_LIMIT)
          .execute(&self.pool)
          .await
        }
        RetentionOperation::OrphanedSessionLinks => {
          sqlx::query(
            "DELETE FROM session_links WHERE session_id IN (SELECT sl.session_id FROM session_links sl \
           WHERE NOT EXISTS (SELECT 1 FROM sessions s WHERE s.id = sl.session_id) \
              OR NOT EXISTS (SELECT 1 FROM sessions s WHERE s.id = sl.root_session_id) LIMIT $1)",
          )
          .bind(BATCH_LIMIT)
          .execute(&self.pool)
          .await
        }
        RetentionOperation::McpOAuthAuthorizationRequests => {
          sqlx::query(
            "DELETE FROM mcp_oauth_authorization_requests \
             WHERE id IN (SELECT id FROM mcp_oauth_authorization_requests WHERE expires_at < NOW() LIMIT $1)",
          )
          .bind(BATCH_LIMIT)
          .execute(&self.pool)
          .await
        }
        RetentionOperation::McpOAuthGrants => {
          // Delete through `api_keys` so PostgreSQL cascades `mcp_oauth_grants`
          // and `mcp_oauth_refresh_tokens` in the same statement without ever
          // leaving an orphaned key or touching manual API keys.
          sqlx::query(
            "DELETE FROM api_keys \
             WHERE id IN (SELECT api_key_id FROM mcp_oauth_grants \
               WHERE family_expires_at < NOW() OR revoked_at IS NOT NULL LIMIT $1)",
          )
          .bind(BATCH_LIMIT)
          .execute(&self.pool)
          .await
        }
      }
      .map_err(|error| AuthError::Storage(error.to_string()))?;
      let affected = result.rows_affected();
      total += affected;
      if affected == 0 {
        return Ok(total);
      }
      tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
  }
}

#[derive(Clone, Copy)]
enum RetentionOperation {
  Sessions,
  Notifications(i64),
  PendingBlobs(i64),
  ProcessedOutbox(i64),
  AuditLogs(i64),
  RegisteredOccurrences,
  MergedDocumentUpdates,
  OrphanedSessionLinks,
  McpOAuthAuthorizationRequests,
  McpOAuthGrants,
}

#[async_trait]
impl RetentionRepository for SqlxRetentionRepository {
  async fn clean_expired_sessions(&self) -> AuthResult<u64> {
    self.drain(RetentionOperation::Sessions).await
  }

  async fn clean_document_histories(&self, retention_days: i64) -> AuthResult<u64> {
    self.drain_document_histories(retention_days).await
  }

  async fn clean_notifications(&self, retention_days: i64) -> AuthResult<u64> {
    self.drain(RetentionOperation::Notifications(retention_days)).await
  }

  async fn clean_pending_blobs(&self, retention_hours: i64) -> AuthResult<u64> {
    self.drain(RetentionOperation::PendingBlobs(retention_hours)).await
  }

  async fn clean_processed_outbox_events(&self, retention_days: i64) -> AuthResult<u64> {
    self.drain(RetentionOperation::ProcessedOutbox(retention_days)).await
  }

  async fn clean_audit_logs(&self, retention_days: i64) -> AuthResult<u64> {
    self.drain(RetentionOperation::AuditLogs(retention_days)).await
  }

  async fn clean_registered_occurrences(&self) -> AuthResult<u64> {
    self.drain(RetentionOperation::RegisteredOccurrences).await
  }

  async fn clean_merged_document_updates(&self) -> AuthResult<u64> {
    self.drain(RetentionOperation::MergedDocumentUpdates).await
  }

  async fn clean_orphaned_session_links(&self) -> AuthResult<u64> {
    self.drain(RetentionOperation::OrphanedSessionLinks).await
  }

  async fn clean_expired_mcp_oauth(&self) -> AuthResult<u64> {
    let requests = self.drain(RetentionOperation::McpOAuthAuthorizationRequests).await?;
    let grants = self.drain(RetentionOperation::McpOAuthGrants).await?;
    Ok(requests + grants)
  }
}
