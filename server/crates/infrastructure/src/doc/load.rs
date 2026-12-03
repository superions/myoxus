// SPDX-License-Identifier: AGPL-3.0-or-later
//! [`DocLoadStore`] implementation for [`SqlxDocStore`].

use async_trait::async_trait;
use futures_util::TryStreamExt;
use sqlx::Row;
use tracing::{instrument, trace};
use uuid::Uuid;

use myoxus_application::auth::{AuthError, AuthResult};
use myoxus_application::doc::{DocLoadCancellation, DocLoadStore, DocStateStreamMeta, DocUpdateStreamStats};

use super::SqlxDocStore;

#[async_trait]
impl DocLoadStore for SqlxDocStore {
  /// Stream snapshot and tail from one repeatable-read database view.
  ///
  /// Compaction replaces the snapshot and deletes covered updates in one
  /// transaction. Reading both tables under `READ COMMITTED` in separate
  /// statements can therefore observe an old snapshot after the corresponding
  /// tail was deleted. This read-only repeatable-read transaction prevents that
  /// data-loss window while the capacity-one channel bounds row ownership.
  #[instrument(skip(self, sender, cancellation), fields(%sync_operation_id, %workspace_id, %doc_id))]
  async fn stream_doc_state(
    &self,
    sync_operation_id: Uuid,
    workspace_id: Uuid,
    doc_id: Uuid,
    sender: tokio::sync::mpsc::Sender<Vec<u8>>,
    cancellation: DocLoadCancellation,
  ) -> AuthResult<DocStateStreamMeta> {
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;

    let doc_row = sqlx::query(
      "SELECT deleted_at, userspace_owner_id FROM docs
       WHERE id = $1 AND (workspace_id = $2 OR userspace_owner_id = $2)",
    )
    .bind(doc_id)
    .bind(workspace_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    let exists = doc_row.as_ref().is_some_and(|row| {
      row
        .get::<Option<chrono::DateTime<chrono::Utc>>, _>("deleted_at")
        .is_none()
    });

    // Userspace wire scope is the owner UUID; existing update/snapshot rows
    // retain a workspace FK. Resolve access from the authoritative document,
    // rather than confusing that physical container with the private owner.
    let userspace = doc_row
      .as_ref()
      .is_some_and(|row| row.get::<Option<Uuid>, _>("userspace_owner_id") == Some(workspace_id));
    let snapshot = sqlx::query(
      "SELECT payload, updated_at, last_sequence FROM doc_snapshots
       WHERE doc_id = $2 AND (workspace_id = $1 OR $3)",
    )
    .bind(workspace_id)
    .bind(doc_id)
    .bind(userspace)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    let (snapshot_payload, updated_at, last_sequence) = match snapshot {
      Some(row) => (
        row.get::<Vec<u8>, _>("payload"),
        Some(row.get("updated_at")),
        row.get("last_sequence"),
      ),
      None => (Vec::new(), None, -1_i64),
    };
    let mut revision = last_sequence.max(0);
    let mut stats = DocUpdateStreamStats::default();
    if !snapshot_payload.is_empty() {
      stats.update_count = 1;
      stats.input_bytes = snapshot_payload.len();
      tokio::select! {
        _ = cancellation.cancelled() => return Err(AuthError::DocSyncCancelled),
        sent = sender.send(snapshot_payload) => sent.map_err(|_| AuthError::DocSyncCancelled)?,
      }
    }

    {
      let mut rows = sqlx::query(
        "SELECT payload, sequence FROM doc_updates
         WHERE doc_id = $2 AND (workspace_id = $1 OR $4) AND sequence > $3
         ORDER BY sequence ASC",
      )
      .bind(workspace_id)
      .bind(doc_id)
      .bind(last_sequence)
      .bind(userspace)
      .fetch(&mut *tx);
      loop {
        let next = tokio::select! {
          _ = cancellation.cancelled() => return Err(AuthError::DocSyncCancelled),
          row = rows.try_next() => row.map_err(Self::map_db_err)?,
        };
        let Some(row) = next else {
          break;
        };
        let payload: Vec<u8> = row.get("payload");
        revision = revision.max(row.get("sequence"));
        stats.update_count += 1;
        stats.input_bytes = stats.input_bytes.saturating_add(payload.len());
        tokio::select! {
          _ = cancellation.cancelled() => return Err(AuthError::DocSyncCancelled),
          sent = sender.send(payload) => sent.map_err(|_| AuthError::DocSyncCancelled)?,
        }
      }
    }
    tx.commit().await.map_err(Self::map_db_err)?;

    trace!(
      %sync_operation_id,
      %workspace_id,
      %doc_id,
      update_count = stats.update_count,
      input_bytes = stats.input_bytes,
      "streamed consistent doc snapshot and tail"
    );
    Ok(DocStateStreamMeta {
      revision,
      updated_at,
      exists,
      has_real_content: stats.update_count > 0,
      stats,
    })
  }
}
