// SPDX-License-Identifier: AGPL-3.0-or-later

//! Private package storage. The owning document supplies workspace and ACL identity.
//! No blob, storage key, object promotion or post-commit package write is involved.

use myoxus_application::{
  auth::{AuthError, AuthResult},
  doc::PageLifecycleDelta,
  organizer::{ImportOrganizerDocLinkSpec, ImportOrganizerPlacementInput, project_import_placement},
  xlsx::WorkbookSeed,
};
use sqlx::{Postgres, Row, Transaction};
use uuid::Uuid;

use super::SqlxDocStore;
mod command;
mod links;

impl SqlxDocStore {
  /// Read committed metadata only. Never return the original deltas for a retry.
  pub(super) async fn import_receipt<'e>(
    &self,
    db: impl sqlx::Executor<'e, Database = Postgres>,
    workspace: Uuid,
    actor: Uuid,
    request: &myoxus_application::xlsx::ImportReceipt,
  ) -> AuthResult<Option<myoxus_domain::entities::Doc>> {
    let row = sqlx::query(
      "SELECT r.request_sha256,d.*,
              CASE
                WHEN w.doc_id IS NOT NULL THEN 'workbook'
                WHEN wd.doc_id IS NOT NULL THEN 'word_document'
                ELSE 'standard'
              END AS editor_kind,
              p.primary_mode
       FROM workbook_import_receipts r
       LEFT JOIN docs d
         ON d.id=r.doc_id AND d.workspace_id=r.workspace_id AND d.deleted_at IS NULL AND NOT d.blocked
       LEFT JOIN document_workbooks w ON w.doc_id = d.id
       LEFT JOIN document_word_docs wd ON wd.doc_id = d.id
       LEFT JOIN document_presentation_state p ON p.doc_id = d.id
       WHERE r.workspace_id=$1 AND r.actor_id=$2 AND r.operation_id=$3",
    )
    .bind(workspace)
    .bind(actor)
    .bind(request.operation_id)
    .fetch_optional(db)
    .await
    .map_err(Self::map_db_err)?;
    let Some(row) = row else { return Ok(None) };
    if row.get::<Vec<u8>, _>("request_sha256") != request.request_sha256 {
      return Err(AuthError::InvalidInput("MIX_WORKBOOK_OPERATION_CONFLICT".into()));
    }
    if row.get::<Option<Uuid>, _>("id").is_none() {
      return Err(AuthError::NotFound("workbook".into()));
    }
    Ok(Some(self.map_doc_row(row)))
  }

  /// Call under the same advisory document lock used by lifecycle creation.
  pub(crate) async fn is_workbook_in_tx(tx: &mut Transaction<'_, Postgres>, doc_id: Uuid) -> AuthResult<bool> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM document_workbooks WHERE doc_id=$1)")
      .bind(doc_id)
      .fetch_one(&mut **tx)
      .await
      .map_err(Self::map_db_err)
  }

  /// Hold the accounting row before taking a fresh statement snapshot of totals.
  /// This also serializes package creation with compaction and blob reservations.
  pub(super) async fn lock_storage_in_tx(tx: &mut Transaction<'_, Postgres>, workspace_id: Uuid) -> AuthResult<()> {
    sqlx::query(
      "INSERT INTO workspace_storage_stats (workspace_id,snapshot_size,blob_size)
      SELECT id,0,0 FROM workspaces WHERE id=$1 ON CONFLICT(workspace_id) DO NOTHING",
    )
    .bind(workspace_id)
    .execute(&mut **tx)
    .await
    .map_err(Self::map_db_err)?;
    sqlx::query("SELECT workspace_id FROM workspace_storage_stats WHERE workspace_id=$1 FOR UPDATE")
      .bind(workspace_id)
      .execute(&mut **tx)
      .await
      .map_err(Self::map_db_err)?;
    Ok(())
  }

  pub(super) async fn insert_workbook_in_tx(
    &self,
    tx: &mut Transaction<'_, Postgres>,
    workspace_id: Uuid,
    doc_id: Uuid,
    seed: &WorkbookSeed,
    created_at: chrono::DateTime<chrono::Utc>,
  ) -> AuthResult<()> {
    Self::lock_storage_in_tx(tx, workspace_id).await?;
    self
      .reserve_workbook_bytes(tx, workspace_id, seed.package().len() as u64)
      .await?;
    sqlx::query("INSERT INTO document_workbooks (doc_id,original_revision_id,head_revision_id) VALUES ($1,$2,$2)")
      .bind(doc_id)
      .bind(seed.revision_id)
      .execute(&mut **tx)
      .await
      .map_err(Self::map_db_err)?;
    sqlx::query(
      "INSERT INTO workbook_revisions(doc_id,revision_id,package,sheets,calculation,signed,created_at)
      VALUES($1,$2,$3,$4,$5,$6,$7)",
    )
    .bind(doc_id)
    .bind(seed.revision_id)
    .bind(seed.package())
    .bind(sqlx::types::Json(&seed.sheets))
    .bind(sqlx::types::Json(&seed.calculation))
    .bind(seed.signed)
    .bind(created_at)
    .execute(&mut **tx)
    .await
    .map_err(Self::map_db_err)?;
    Ok(())
  }

  /// The caller holds the workspace accounting lock. Charge the retained
  /// package total after any undo evictions in the same transaction.
  async fn reserve_workbook_bytes(
    &self,
    tx: &mut Transaction<'_, Postgres>,
    workspace_id: Uuid,
    write_bytes: u64,
  ) -> AuthResult<()> {
    let (override_bytes, used): (Option<i64>, i64) = sqlx::query_as(
      "SELECT w.storage_quota_bytes,s.snapshot_size+s.blob_size FROM workspaces w
       JOIN workspace_storage_stats s ON s.workspace_id=w.id
       WHERE w.id=$1 AND w.lifecycle_state='active' AND w.deleted_at IS NULL",
    )
    .bind(workspace_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(Self::map_db_err)?;
    let quota_bytes = myoxus_application::quota::effective_quota_bytes(override_bytes, self.default_workspace_quota_mb);
    let current_bytes = used as u64;
    if quota_bytes > 0 && current_bytes.saturating_add(write_bytes) > quota_bytes {
      return Err(AuthError::StorageQuotaExceeded {
        workspace_id,
        current_bytes,
        write_bytes,
        quota_bytes,
      });
    }
    sqlx::query(
      "UPDATE workspace_storage_stats SET snapshot_size=snapshot_size+$2,updated_at=now() WHERE workspace_id=$1",
    )
    .bind(workspace_id)
    .bind(write_bytes as i64)
    .execute(&mut **tx)
    .await
    .map_err(Self::map_db_err)?;
    Ok(())
  }

  /// Resolve the destination again after taking the sorted root, leaf and Organizer locks.
  pub(super) async fn place_workbook_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    workspace_id: Uuid,
    organizer_id: Uuid,
    folder_id: &str,
    external_id: &str,
  ) -> AuthResult<PageLifecycleDelta> {
    sqlx::query("SELECT id FROM docs WHERE workspace_id=$1 AND id=$2 AND external_id=$3 AND NOT blocked AND deleted_at IS NULL FOR UPDATE")
      .bind(workspace_id).bind(organizer_id).bind(format!("db${workspace_id}$folders"))
      .fetch_optional(&mut **tx).await.map_err(Self::map_db_err)?.ok_or_else(||AuthError::NotFound("Organizer".into()))?;
    let state = Self::load_full_doc_in_tx(tx, workspace_id, organizer_id).await?;
    let delta = project_import_placement(
      &state,
      workspace_id,
      &ImportOrganizerPlacementInput {
        target_folder_id: Some(folder_id.into()),
        folders: vec![],
        existing_folder_overview: None,
        links: vec![ImportOrganizerDocLinkSpec {
          entry_id: Uuid::new_v4().to_string(),
          folder_id: folder_id.into(),
          doc_external_id: external_id.into(),
        }],
      },
    )
    .map_err(|_| AuthError::InvalidInput("MIX_WORKBOOK_DESTINATION_UNAVAILABLE".into()))?;
    let placement = Self::append_lifecycle_delta(tx, workspace_id, organizer_id, delta).await?;
    Self::append_doc_updated_outbox(tx, organizer_id, workspace_id).await?;
    Ok(placement)
  }
}

impl SqlxDocStore {
  /// Call under the document lock for both manual and automatic capture.
  pub(crate) async fn workbook_capture_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    doc_id: Uuid,
  ) -> Result<Option<(Uuid, Vec<u8>)>, sqlx::Error> {
    sqlx::query_as(
      "SELECT head_revision_id,workbook_content_hash(doc_id,head_revision_id,linked_sheets) FROM document_workbooks WHERE doc_id=$1",
    )
    .bind(doc_id)
    .fetch_optional(&mut **tx)
    .await
  }

  /// Restore appends a new immutable package. The old head remains pinned by
  /// its recovery capture even when it had no name or previous history entry.
  pub(super) async fn restore_workbook_in_tx(
    &self,
    tx: &mut Transaction<'_, Postgres>,
    request: &myoxus_application::doc::history::HistoryRestoreRequest,
  ) -> Result<(i64, i64), myoxus_application::doc::history::HistoryCaptureError> {
    use myoxus_application::doc::history::{
      DocHistoryOrigin, HistoryCapture, HistoryCaptureError, HistoryCaptureProvenance,
    };
    let (workspace_id, doc_id) = (request.workspace_id, request.doc_id);
    let actor = request.actor.user_id.ok_or(AuthError::ActionForbidden)?;
    if request.expected_sequence.is_none() {
      return Err(AuthError::InvalidInput("MIX_WORKBOOK_EXPECTED_HEAD_REQUIRED".into()).into());
    }
    let (selected, size, signed, links): (Uuid, i32, bool, Option<serde_json::Value>) = sqlx::query_as(
      "SELECT r.revision_id,octet_length(r.package),head.signed OR r.signed,h.workbook_linked_sheets
       FROM docs d JOIN document_workbooks w ON w.doc_id=d.id
       JOIN workbook_revisions head ON head.doc_id=w.doc_id AND head.revision_id=w.head_revision_id
       JOIN doc_histories h ON h.doc_id=d.id AND h.workspace_id=d.workspace_id
       JOIN workbook_revisions r ON r.doc_id=d.id AND r.revision_id=h.workbook_revision_id
       WHERE d.workspace_id=$1 AND d.id=$2 AND h.id=$3 AND NOT d.blocked AND d.deleted_at IS NULL
       FOR UPDATE OF d,w",
    )
    .bind(workspace_id)
    .bind(doc_id)
    .bind(request.history_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(super::history_capture_lock_error)?
    .ok_or(HistoryCaptureError::StaleEntry)?;
    if signed {
      return Err(AuthError::InvalidInput("MIX_WORKBOOK_SIGNED_READ_ONLY".into()).into());
    }
    Self::check_workbook_access_for_history(
      tx,
      &myoxus_application::permission::DocResource {
        user_id: actor,
        workspace_id,
        doc_id,
      },
      myoxus_domain::permission::DocAction::Restore,
    )
    .await?;
    Self::check_content_revision_in_tx(tx, workspace_id, doc_id, request.expected_sequence).await?;
    Self::lock_storage_for_history_in_tx(tx, workspace_id).await?;
    sqlx::query("DELETE FROM workbook_undo_revisions WHERE doc_id=$1")
      .bind(doc_id)
      .execute(&mut **tx)
      .await
      .map_err(Self::map_db_err)?;
    self.reserve_workbook_bytes(tx, workspace_id, size as u64).await?;
    let HistoryCapture::Snapshot(recovery) = self
      .capture_history_in_tx(
        tx,
        workspace_id,
        doc_id,
        HistoryCaptureProvenance {
          origin: DocHistoryOrigin::Recovery,
          actor_id: Some(actor),
        },
        None,
      )
      .await?
    else {
      return Err(AuthError::Storage("workbook recovery capture missing".into()).into());
    };
    let revision = Uuid::new_v4();
    Self::copy_workbook_revision(tx, doc_id, selected, revision, links).await?;
    let sequence = Self::advance_workbook_in_tx(tx, workspace_id, doc_id, actor, revision, "restore_history").await?;
    Ok((sequence, recovery))
  }

  async fn copy_workbook_revision(
    tx: &mut Transaction<'_, Postgres>,
    doc_id: Uuid,
    selected: Uuid,
    revision: Uuid,
    links: Option<serde_json::Value>,
  ) -> AuthResult<i32> {
    sqlx::query_scalar("INSERT INTO workbook_revisions(doc_id,revision_id,package,sheets,calculation,signed,created_at)
      SELECT doc_id,$3,package,COALESCE($4,sheets),calculation,signed,now() FROM workbook_revisions WHERE doc_id=$1 AND revision_id=$2
      RETURNING octet_length(package)")
      .bind(doc_id).bind(selected).bind(revision).bind(links).fetch_one(&mut **tx).await.map_err(Self::map_db_err)
  }

  async fn advance_workbook_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    workspace_id: Uuid,
    doc_id: Uuid,
    actor: Uuid,
    revision: Uuid,
    event: &str,
  ) -> AuthResult<i64> {
    let state = Self::load_full_doc_in_tx(tx, workspace_id, doc_id).await?;
    let delta = myoxus_application::xlsx::advance_signal(&state, revision)?;
    sqlx::query("UPDATE document_workbooks SET head_revision_id=$2,linked_sheets=NULL,anchor_epoch=0 WHERE doc_id=$1")
      .bind(doc_id)
      .bind(revision)
      .execute(&mut **tx)
      .await
      .map_err(Self::map_db_err)?;
    sqlx::query("UPDATE docs SET updated_by=$2,updated_at=now() WHERE id=$1")
      .bind(doc_id)
      .bind(actor)
      .execute(&mut **tx)
      .await
      .map_err(Self::map_db_err)?;
    let leaf = Self::append_lifecycle_delta(tx, workspace_id, doc_id, delta)
      .await
      .map_err(AuthError::from)?;
    let sequence = leaf.sequence;
    crate::document_version::edit_capture_state::mark_dirty(tx, workspace_id, doc_id, sequence)
      .await
      .map_err(Self::map_db_err)?;
    Self::append_workspace_doc_broadcast_outbox(tx, doc_id, workspace_id, Some(actor), event, &[leaf])
      .await
      .map_err(AuthError::from)?;
    Self::append_doc_updated_outbox(tx, doc_id, workspace_id).await?;
    Ok(sequence)
  }
}
