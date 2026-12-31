// SPDX-License-Identifier: AGPL-3.0-or-later

//! Serialize publication with history, lifecycle and other workbook commands.
use super::{AuthError, AuthResult, Postgres, SqlxDocStore, Transaction, Uuid};
use myoxus_application::{
  permission::DocResource,
  xlsx::{Publication, WorkbookCommit, WorkbookOperation, WorkbookWrite},
};
use myoxus_domain::{permission::DocAction, workbook::CellRange};
use sqlx::{Row, types::Json};

const UNDO_BYTES: i32 = 64 << 20;

impl SqlxDocStore {
  pub(in crate::doc) async fn command_receipt<'e>(
    db: impl sqlx::Executor<'e, Database = Postgres>,
    source: &DocResource,
    operation: &WorkbookOperation,
  ) -> AuthResult<Option<WorkbookCommit>> {
    let row: Option<(Vec<u8>, Uuid, bool)> = sqlx::query_as(
      "SELECT r.request_sha256,r.revision_id,r.changed FROM workbook_command_receipts r
       JOIN docs d ON r.doc_id=d.id AND d.workspace_id=$1
       WHERE r.doc_id=$2 AND r.actor_id=$3 AND r.operation_id=$4
       AND d.deleted_at IS NULL AND NOT d.blocked AND d.doc_kind='content'",
    )
    .bind(source.workspace_id)
    .bind(source.doc_id)
    .bind(source.user_id)
    .bind(operation.id)
    .fetch_optional(db)
    .await
    .map_err(Self::map_db_err)?;
    let Some((digest, revision_id, changed)) = row else {
      return Ok(None);
    };
    if digest != operation.digest {
      return Err(AuthError::InvalidInput("MIX_WORKBOOK_OPERATION_CONFLICT".into()));
    }
    Ok(Some(WorkbookCommit {
      revision_id,
      changed,
      replayed: true,
    }))
  }

  /// Use the same role resolution as PermissionService, with grants locked
  /// on this connection until the write commits. Direct document grants may
  /// exist even without a workspace role.
  pub(in crate::doc) async fn check_workbook_access(
    tx: &mut Transaction<'_, Postgres>,
    source: &DocResource,
    action: DocAction,
  ) -> AuthResult<()> {
    Self::check_workbook_access_with(tx, source, action, Self::map_db_err, std::convert::identity).await
  }

  pub(in crate::doc) async fn check_workbook_access_for_history(
    tx: &mut Transaction<'_, Postgres>,
    source: &DocResource,
    action: DocAction,
  ) -> Result<(), myoxus_application::doc::history::HistoryCaptureError> {
    Self::check_workbook_access_with(
      tx,
      source,
      action,
      super::super::history_capture_lock_error,
      myoxus_application::doc::history::HistoryCaptureError::from,
    )
    .await
  }

  async fn check_workbook_access_with<E>(
    tx: &mut Transaction<'_, Postgres>,
    source: &DocResource,
    action: DocAction,
    map_db: fn(sqlx::Error) -> E,
    map_auth: fn(AuthError) -> E,
  ) -> Result<(), E> {
    sqlx::query(
      "SELECT w.id FROM workspaces w JOIN users u ON u.id=$2
      WHERE w.id=$1 AND w.lifecycle_state='active' AND w.deleted_at IS NULL AND u.status='active'
      FOR SHARE OF w,u",
    )
    .bind(source.workspace_id)
    .bind(source.user_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(map_db)?
    .ok_or_else(|| map_auth(AuthError::ActionForbidden))?;
    let access = sqlx::query(
      "SELECT direct_role, role, owner_ou_manager FROM workspace_effective_roles
       WHERE workspace_id=$1 AND user_id=$2 FOR SHARE",
    )
    .bind(source.workspace_id)
    .bind(source.user_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(map_db)?
    .as_ref()
    .map(crate::workspace::map_workspace_access)
    .transpose()
    .map_err(map_auth)?
    .unwrap_or_default();
    let explicit =
      sqlx::query_scalar::<_, String>("SELECT role FROM doc_user_permissions WHERE doc_id=$1 AND user_id=$2 FOR SHARE")
        .bind(source.doc_id)
        .bind(source.user_id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(map_db)?;
    if !access
      .document_role(explicit.as_deref().map(Self::parse_doc_role))
      .can(action)
    {
      return Err(map_auth(AuthError::ActionForbidden));
    }
    Ok(())
  }

  pub(in crate::doc) async fn publish_workbook(
    &self,
    source: &DocResource,
    write: WorkbookWrite,
  ) -> AuthResult<WorkbookCommit> {
    let WorkbookWrite {
      operation,
      publication,
      inline,
      mut target,
      anchor_epoch,
    } = write;
    let DocResource {
      user_id: actor,
      workspace_id,
      doc_id,
    } = *source;
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    let mut locks = vec![doc_id];
    if let Some(scope) = &inline {
      locks.push(scope.page_id)
    }
    Self::lock_page_lifecycle_document_set(&mut tx, workspace_id, &locks).await?;
    if let Some(scope) = &inline {
      Self::lock_calc_page(
        &mut tx,
        &DocResource {
          doc_id: scope.page_id,
          ..*source
        },
        Some(scope.sequence),
      )
      .await?;
    }
    let (head, size, signed, epoch): (Uuid, i32, bool, i64) = sqlx::query_as(
      "SELECT w.head_revision_id,octet_length(r.package),r.signed,w.anchor_epoch FROM docs d
       JOIN document_workbooks w ON w.doc_id=d.id
       JOIN workbook_revisions r ON r.doc_id=d.id AND r.revision_id=w.head_revision_id
       WHERE d.workspace_id=$1 AND d.id=$2 AND d.deleted_at IS NULL AND NOT d.blocked
       AND d.doc_kind='content' AND ($3::text IS NULL OR d.external_id=$3) FOR UPDATE OF d,w",
    )
    .bind(workspace_id)
    .bind(doc_id)
    .bind(inline.as_ref().map(|s| &s.link.workbook_id))
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_db_err)?
    .ok_or_else(|| AuthError::NotFound("workbook".into()))?;
    Self::check_workbook_access(&mut tx, source, DocAction::Update).await?;
    if let Some(commit) = Self::command_receipt(&mut *tx, source, &operation).await? {
      tx.commit().await.map_err(Self::map_db_err)?;
      return Ok(commit);
    }
    if head != operation.base_revision || anchor_epoch.is_some_and(|e| e != epoch) {
      return Err(AuthError::InvalidInput("MIX_WORKBOOK_HEAD_CHANGED".into()));
    }
    if signed {
      return Err(AuthError::InvalidInput("MIX_WORKBOOK_SIGNED_READ_ONLY".into()));
    }
    let changed = !matches!(publication, Publication::Unchanged);
    let revision_id = if changed {
      Self::lock_storage_in_tx(&mut tx, workspace_id).await?;
      let revision = Uuid::new_v4();
      let write_bytes = Self::stage_revision(
        &mut tx,
        source,
        &publication,
        revision,
        inline.map(|s| s.area),
        &mut target,
      )
      .await?;
      Self::pin_previous_head(
        &mut tx,
        source,
        head,
        size,
        matches!(publication, Publication::Undo),
        target,
      )
      .await?;
      // Evictions have released only unreferenced packages. On refusal the
      // transaction also rolls back the evictions and any consumed undo slot.
      self.reserve_workbook_bytes(&mut tx, workspace_id, write_bytes).await?;
      Self::advance_workbook_in_tx(&mut tx, workspace_id, doc_id, actor, revision, "workbook_edit").await?;
      revision
    } else {
      head
    };
    sqlx::query(
      "INSERT INTO workbook_command_receipts(doc_id,actor_id,operation_id,request_sha256,revision_id,changed)
      VALUES($1,$2,$3,$4,$5,$6)",
    )
    .bind(doc_id)
    .bind(actor)
    .bind(operation.id)
    .bind(operation.digest.as_slice())
    .bind(revision_id)
    .bind(changed)
    .execute(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    tx.commit().await.map_err(Self::map_db_err)?;
    if changed && let Some(cache) = &self.quota_cache {
      cache.invalidate_usage(workspace_id).await;
    }
    Ok(WorkbookCommit {
      revision_id,
      changed,
      replayed: false,
    })
  }

  async fn stage_revision(
    tx: &mut Transaction<'_, Postgres>,
    source: &DocResource,
    publication: &Publication,
    revision: Uuid,
    bounds: Option<CellRange>,
    target: &mut Option<CellRange>,
  ) -> AuthResult<u64> {
    let (doc, actor) = (source.doc_id, source.user_id);
    match publication {
      Publication::Replace(next) => {
        sqlx::query("DELETE FROM workbook_undo_revisions WHERE doc_id=$1 AND (redo OR actor_id IS DISTINCT FROM $2)")
          .bind(doc)
          .bind(actor)
          .execute(&mut **tx)
          .await
          .map_err(Self::map_db_err)?;
        sqlx::query(
          "INSERT INTO workbook_revisions(doc_id,revision_id,package,sheets,calculation,signed,created_at)
          VALUES($1,$2,$3,$4,$5,false,now())",
        )
        .bind(doc)
        .bind(revision)
        .bind(next.package())
        .bind(sqlx::types::Json(&next.sheets))
        .bind(sqlx::types::Json(&next.calculation))
        .execute(&mut **tx)
        .await
        .map_err(Self::map_db_err)?;
        Ok(next.package().len() as u64)
      }
      Publication::Undo | Publication::Redo => {
        // Copy before consuming the pin. Its DELETE trigger may remove the
        // selected revision. A fresh identity prevents stale base reuse.
        let pin = sqlx::query(
          "SELECT slot,revision_id,edit_target,linked_sheets FROM workbook_undo_revisions WHERE doc_id=$1 AND actor_id=$2
           AND redo=$3 ORDER BY position DESC LIMIT 1",
        )
        .bind(doc)
        .bind(actor)
        .bind(matches!(publication, Publication::Redo))
        .fetch_optional(&mut **tx)
        .await
        .map_err(Self::map_db_err)?
        .ok_or_else(|| AuthError::InvalidInput("MIX_WORKBOOK_HISTORY_UNAVAILABLE".into()))?;
        let slot: i16 = pin.get("slot");
        *target = pin
          .try_get::<Option<Json<CellRange>>, _>("edit_target")
          .map_err(Self::map_db_err)?
          .map(|t| t.0);
        if bounds.is_some_and(|b| !target.is_some_and(|t| b.contains(t))) {
          return Err(AuthError::InvalidInput("MIX_WORKBOOK_HISTORY_UNAVAILABLE".into()));
        }
        // A cell-only undo keeps links registered after the edit. Structural
        // undo instead selects the original sheet identities and rectangles.
        let links = if target.is_some() {
          Some(
            sqlx::query_scalar(
              "SELECT COALESCE(w.linked_sheets,r.sheets) FROM document_workbooks w
             JOIN workbook_revisions r ON w.doc_id=r.doc_id AND w.head_revision_id=r.revision_id WHERE w.doc_id=$1",
            )
            .bind(doc)
            .fetch_one(&mut **tx)
            .await
            .map_err(Self::map_db_err)?,
          )
        } else {
          pin.get("linked_sheets")
        };
        let size = Self::copy_workbook_revision(tx, doc, pin.get("revision_id"), revision, links).await?;
        sqlx::query("DELETE FROM workbook_undo_revisions WHERE doc_id=$1 AND slot=$2")
          .bind(doc)
          .bind(slot)
          .execute(&mut **tx)
          .await
          .map_err(Self::map_db_err)?;
        Ok(size as u64)
      }
      Publication::Unchanged => Err(AuthError::InvalidInput("MIX_WORKBOOK_INVALID_COMMAND".into())),
    }
  }

  async fn pin_previous_head(
    tx: &mut Transaction<'_, Postgres>,
    source: &DocResource,
    head: Uuid,
    size: i32,
    redo: bool,
    target: Option<CellRange>,
  ) -> AuthResult<()> {
    sqlx::query(
      "WITH ranked AS (
        SELECT u.slot,row_number() OVER recent AS n,sum(octet_length(r.package)) OVER recent AS bytes
        FROM workbook_undo_revisions u JOIN workbook_revisions r USING(doc_id,revision_id)
        WHERE u.doc_id=$1 WINDOW recent AS (ORDER BY u.position DESC)
      ) DELETE FROM workbook_undo_revisions u USING ranked a
        WHERE u.doc_id=$1 AND u.slot=a.slot AND (a.n>=50 OR a.bytes>$2)",
    )
    .bind(source.doc_id)
    .bind(i64::from(UNDO_BYTES - size))
    .execute(&mut **tx)
    .await
    .map_err(Self::map_db_err)?;
    sqlx::query(
      "INSERT INTO workbook_undo_revisions(doc_id,slot,revision_id,actor_id,redo,edit_target,linked_sheets)
      SELECT $1,min(k)::smallint,$2,$3,$4,$5,(SELECT linked_sheets FROM document_workbooks WHERE doc_id=$1) FROM generate_series(0,49) k WHERE NOT EXISTS(
        SELECT 1 FROM workbook_undo_revisions WHERE doc_id=$1 AND slot=k)",
    )
    .bind(source.doc_id)
    .bind(head)
    .bind(source.user_id)
    .bind(redo)
    .bind(target.map(Json))
    .execute(&mut **tx)
    .await
    .map_err(Self::map_db_err)?;
    Ok(())
  }
}
