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
  #[instrument(skip_all)]
  async fn workbook_candidates(&self, workspace: Uuid) -> AuthResult<Vec<myoxus_domain::entities::Doc>> {
    let rows = sqlx::query(
      "SELECT d.id,d.external_id,d.workspace_id,d.userspace_owner_id,d.title,d.meta,d.blocked,
       d.is_workspace_root,d.doc_kind,d.public_mode,d.default_role,d.created_by,d.updated_by,
       d.created_at,d.updated_at,d.deleted_at,
       'workbook'::text AS editor_kind,
       p.primary_mode
       FROM document_workbooks w JOIN docs d ON d.id=w.doc_id
       LEFT JOIN document_presentation_state p ON p.doc_id=d.id
       WHERE d.workspace_id=$1 AND d.doc_kind='content' AND NOT d.blocked AND d.deleted_at IS NULL
       ORDER BY d.updated_at DESC, d.id",
    )
    .bind(workspace)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(rows.into_iter().map(|r| self.map_doc_row(r)).collect())
  }
  #[instrument(skip_all)]
  async fn calc_binding(
    &self,
    source: &myoxus_application::permission::DocResource,
    page: Uuid,
    sequence: i64,
    link: &myoxus_application::xlsx::CalcLink,
  ) -> AuthResult<myoxus_application::xlsx::CalcBinding> {
    self.live_binding(source, page, sequence, link).await
  }
  #[instrument(skip_all)]
  async fn historical_calc_binding(
    &self,
    page: &myoxus_application::permission::DocResource,
    history_id: i64,
    link: &myoxus_application::xlsx::CalcLink,
  ) -> AuthResult<(Uuid, myoxus_application::xlsx::CalcBinding)> {
    self.historical_binding(page, history_id, link).await
  }
  #[instrument(skip_all)]
  async fn workbook_history_actions(
    &self,
    source: &myoxus_application::permission::DocResource,
    head: Uuid,
    bounds: Option<myoxus_domain::workbook::CellRange>,
  ) -> AuthResult<(bool, bool)> {
    let rows = sqlx::query(
      "SELECT u.redo,u.edit_target FROM document_workbooks w JOIN docs d ON d.id=w.doc_id
       LEFT JOIN LATERAL (SELECT DISTINCT ON(redo) redo,edit_target FROM workbook_undo_revisions
          WHERE doc_id=w.doc_id AND actor_id=$3 ORDER BY redo,position DESC) u ON true
       WHERE d.id=$1 AND d.workspace_id=$2 AND NOT d.blocked AND d.deleted_at IS NULL AND w.head_revision_id=$4",
    )
    .bind(source.doc_id)
    .bind(source.workspace_id)
    .bind(source.user_id)
    .bind(head)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    if rows.is_empty() {
      return Err(AuthError::InvalidInput("MIX_WORKBOOK_HEAD_CHANGED".into()));
    }
    let mut actions = [false, false];
    for row in rows {
      if let Some(redo) = row.get::<Option<bool>, _>("redo") {
        let target: Option<sqlx::types::Json<myoxus_domain::workbook::CellRange>> =
          row.try_get("edit_target").map_err(Self::map_db_err)?;
        actions[usize::from(redo)] = bounds.is_none_or(|b| target.is_some_and(|t| b.contains(t.0)));
      }
    }
    Ok((actions[0], actions[1]))
  }

  #[instrument(skip_all)]
  async fn workbook_command_receipt(
    &self,
    source: &myoxus_application::permission::DocResource,
    operation: &myoxus_application::xlsx::WorkbookOperation,
  ) -> AuthResult<Option<myoxus_application::xlsx::WorkbookCommit>> {
    Self::command_receipt(&self.pool, source, operation).await
  }
  #[instrument(skip_all)]
  async fn workbook_pointer(
    &self,
    workspace: Uuid,
    doc: Uuid,
    history: Option<i64>,
  ) -> AuthResult<Option<myoxus_application::xlsx::WorkbookPointer>> {
    let (head, selected): (Option<Uuid>, Option<Uuid>) = sqlx::query_as(
      "SELECT w.head_revision_id,CASE WHEN $3::bigint IS NULL THEN w.head_revision_id
        ELSE h.workbook_revision_id END
       FROM docs d LEFT JOIN document_workbooks w ON w.doc_id=d.id
       LEFT JOIN doc_histories h ON h.doc_id=d.id AND h.workspace_id=d.workspace_id AND h.id=$3
       WHERE d.workspace_id=$1 AND d.id=$2 AND NOT d.blocked AND d.deleted_at IS NULL",
    )
    .bind(workspace)
    .bind(doc)
    .bind(history)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?
    .ok_or_else(|| AuthError::NotFound("document".into()))?;
    match (head, selected) {
      (Some(head_id), Some(revision_id)) => {
        Ok(Some(myoxus_application::xlsx::WorkbookPointer { head_id, revision_id }))
      }
      (None, None) if history.is_none() => Ok(None),
      _ => Err(AuthError::NotFound("workbook revision".into())),
    }
  }

  #[instrument(skip_all)]
  async fn workbook_import_receipt(
    &self,
    workspace: Uuid,
    actor: Uuid,
    request: &myoxus_application::xlsx::ImportReceipt,
  ) -> AuthResult<Option<myoxus_domain::entities::Doc>> {
    self.import_receipt(&self.pool, workspace, actor, request).await
  }

  #[instrument(skip_all)]
  async fn workbook_revision(
    &self,
    workspace_id: Uuid,
    doc_id: Uuid,
    selection: myoxus_application::xlsx::WorkbookSelection,
  ) -> AuthResult<Option<myoxus_application::xlsx::WorkbookRevision>> {
    use myoxus_application::xlsx::{MAX_XLSX_BYTES, WorkbookRevision, WorkbookSelection};
    let (history, pinned) = match selection {
      WorkbookSelection::History(id) => (Some(id), None),
      WorkbookSelection::Revision(id) => (None, Some(id)),
      WorkbookSelection::Current | WorkbookSelection::Original => (None, None),
    };
    let row = sqlx::query(
      "SELECT d.title,w.head_revision_id,r.revision_id,r.package,r.package_sha256,
        COALESCE(CASE WHEN $3::bigint IS NOT NULL THEN (SELECT workbook_linked_sheets FROM doc_histories WHERE id=$3 AND doc_id=d.id)
          WHEN NOT $4 AND $6::uuid IS NULL THEN w.linked_sheets END,r.sheets) AS sheets,w.anchor_epoch,r.calculation,r.signed,
        GREATEST(COALESCE((SELECT last_sequence FROM doc_snapshots WHERE doc_id=d.id),0),
                 COALESCE((SELECT MAX(sequence) FROM doc_updates WHERE doc_id=d.id),0)) AS sequence
       FROM docs d JOIN document_workbooks w ON w.doc_id=d.id
       JOIN workbook_revisions r ON r.doc_id=d.id AND r.revision_id=CASE
         WHEN $3::bigint IS NOT NULL THEN (SELECT workbook_revision_id FROM doc_histories WHERE id=$3 AND doc_id=d.id AND workspace_id=d.workspace_id)
         WHEN $4 THEN w.original_revision_id
         WHEN $6::uuid IS NOT NULL THEN $6
         ELSE w.head_revision_id END
       WHERE d.workspace_id=$1 AND d.id=$2 AND d.deleted_at IS NULL AND NOT d.blocked AND d.doc_kind='content'
       AND octet_length(r.package) <= $5",
    )
    .bind(workspace_id)
    .bind(doc_id)
    .bind(history)
    .bind(matches!(selection, WorkbookSelection::Original))
    .bind(MAX_XLSX_BYTES as i32)
    .bind(pinned)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    let Some(row) = row else { return Ok(None) };
    let sqlx::types::Json(sheets) = row.try_get("sheets").map_err(Self::map_db_err)?;
    let sqlx::types::Json(calculation) = row.try_get("calculation").map_err(Self::map_db_err)?;
    Ok(Some(WorkbookRevision {
      anchor_epoch: row.get("anchor_epoch"),
      head_id: row.get("head_revision_id"),
      revision_id: row.get("revision_id"),
      sequence: row.get("sequence"),
      title: row.get("title"),
      package: row.get::<Vec<u8>, _>("package").into(),
      sha256: row
        .get::<Vec<u8>, _>("package_sha256")
        .try_into()
        .map_err(|_| AuthError::Storage("invalid workbook digest".into()))?,
      sheets,
      calculation,
      signed: row.get("signed"),
    }))
  }

  #[instrument(skip_all)]
  async fn text_doc_record(
    &self,
    workspace_id: Uuid,
    doc_id: Uuid,
    selection: myoxus_application::text_doc::TextDocPackageSelection,
  ) -> AuthResult<Option<myoxus_application::text_doc::TextDocStoredRecord>> {
    self.load_text_doc_record(workspace_id, doc_id, selection).await
  }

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
