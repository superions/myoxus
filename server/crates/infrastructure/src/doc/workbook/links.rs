// SPDX-License-Identifier: AGPL-3.0-or-later

//! Revision-local anchor allocation takes the same locks as workbook edits.
//! It neither modifies the XLSX nor consumes an undo slot.
use super::{AuthError, AuthResult, Postgres, SqlxDocStore, Transaction, Uuid};
use myoxus_application::{
  permission::DocResource,
  xlsx::{CalcBinding, CalcRange},
};
use myoxus_domain::{
  permission::DocAction,
  workbook::{RangeAnchor, SheetIdentity},
};
use sqlx::types::Json;

fn unavailable() -> AuthError {
  AuthError::InvalidInput("MIX_CALC_TABLE_UNAVAILABLE".into())
}

impl SqlxDocStore {
  pub(super) async fn lock_calc_page(
    tx: &mut Transaction<'_, Postgres>,
    page: &DocResource,
    sequence: Option<i64>,
  ) -> AuthResult<()> {
    sqlx::query(
      "SELECT id FROM docs WHERE workspace_id=$1 AND id=$2 AND deleted_at IS NULL
      AND NOT blocked AND NOT is_workspace_root AND doc_kind='content'
      AND NOT EXISTS(SELECT 1 FROM document_workbooks WHERE doc_id=$2)
      AND NOT EXISTS(SELECT 1 FROM document_word_docs WHERE doc_id=$2) FOR SHARE",
    )
    .bind(page.workspace_id)
    .bind(page.doc_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(Self::map_db_err)?
    .ok_or_else(unavailable)?;
    Self::check_workbook_access(tx, page, DocAction::Update).await?;
    Self::check_content_revision_in_tx(tx, page.workspace_id, page.doc_id, sequence).await
  }

  pub(in crate::doc) async fn register_range(
    &self,
    page: &DocResource,
    source: Uuid,
    revision: Uuid,
    selection: CalcRange,
  ) -> AuthResult<Uuid> {
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    Self::lock_page_lifecycle_document_set(&mut tx, page.workspace_id, &[page.doc_id, source]).await?;
    Self::lock_calc_page(&mut tx, page, None).await?;
    let Json(mut sheets): Json<Vec<SheetIdentity>> = sqlx::query_scalar(
      "SELECT COALESCE(w.linked_sheets,r.sheets) FROM docs d JOIN document_workbooks w ON w.doc_id=d.id
       JOIN workbook_revisions r ON r.doc_id=d.id AND r.revision_id=w.head_revision_id
       WHERE d.workspace_id=$1 AND d.id=$2 AND w.head_revision_id=$3 AND NOT d.blocked
         AND d.deleted_at IS NULL AND d.doc_kind='content' FOR UPDATE OF d,w",
    )
    .bind(page.workspace_id)
    .bind(source)
    .bind(revision)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_db_err)?
    .ok_or_else(|| AuthError::InvalidInput("MIX_WORKBOOK_HEAD_CHANGED".into()))?;
    Self::check_workbook_access(
      &mut tx,
      &DocResource {
        doc_id: source,
        ..*page
      },
      DocAction::Read,
    )
    .await?;
    let count: usize = sheets.iter().map(|s| s.anchors.len()).sum();
    let sheet = sheets
      .iter_mut()
      .find(|s| s.id == selection.area.sheet_id)
      .ok_or_else(unavailable)?;
    if let Some(anchor) = sheet
      .anchors
      .iter()
      .find(|a| a.area == Some(selection.area) && a.kind == selection.kind)
    {
      tx.commit().await.map_err(Self::map_db_err)?;
      return Ok(anchor.id);
    }
    if count >= 4096 {
      return Err(AuthError::InvalidInput("MIX_WORKBOOK_VIEW_LIMIT".into()));
    }
    let id = Uuid::new_v4();
    sheet.anchors.push(RangeAnchor {
      id,
      area: Some(selection.area),
      kind: selection.kind,
    });
    sqlx::query("UPDATE document_workbooks SET linked_sheets=$2,anchor_epoch=anchor_epoch+1 WHERE doc_id=$1")
      .bind(source)
      .bind(Json(sheets))
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
    tx.commit().await.map_err(Self::map_db_err)?;
    Ok(id)
  }

  pub(in crate::doc) async fn live_binding(
    &self,
    source: &DocResource,
    page: Uuid,
    sequence: i64,
    link: &myoxus_application::xlsx::CalcLink,
  ) -> AuthResult<CalcBinding> {
    let (title, revision_id, Json(record)): (String, Uuid, Json<RangeAnchor>) = sqlx::query_as(
      "SELECT d.title,w.head_revision_id,link FROM docs d JOIN document_workbooks w ON w.doc_id=d.id
       JOIN workbook_revisions r ON r.doc_id=d.id AND r.revision_id=w.head_revision_id
       JOIN docs p ON p.workspace_id=d.workspace_id AND p.id=$3
       CROSS JOIN LATERAL jsonb_array_elements(COALESCE(w.linked_sheets,r.sheets)) sheet
       CROSS JOIN LATERAL jsonb_array_elements(sheet->'anchors') link
       WHERE d.workspace_id=$1 AND d.id=$2 AND d.deleted_at IS NULL AND NOT d.blocked AND d.doc_kind='content'
         AND p.deleted_at IS NULL AND NOT p.blocked AND NOT p.is_workspace_root AND p.doc_kind='content'
         AND NOT EXISTS(SELECT 1 FROM document_workbooks WHERE doc_id=p.id)
         AND NOT EXISTS(SELECT 1 FROM document_word_docs WHERE doc_id=p.id)
         AND GREATEST(COALESCE((SELECT last_sequence FROM doc_snapshots WHERE doc_id=p.id),0),
                      COALESCE((SELECT MAX(sequence) FROM doc_updates WHERE doc_id=p.id),0))=$4
         AND d.external_id=$6 AND link->>'id'=$5 AND link->'area'->>'sheet_id'=sheet->>'id'",
    )
    .bind(source.workspace_id)
    .bind(source.doc_id)
    .bind(page)
    .bind(sequence)
    .bind(link.anchor_id.to_string())
    .bind(&link.workbook_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?
    .ok_or_else(unavailable)?;
    Ok(CalcBinding {
      title,
      revision_id,
      selection: CalcRange {
        area: record.area.ok_or_else(unavailable)?,
        kind: record.kind,
      },
    })
  }

  /// Bind every reachable Calc Table in a newly captured Page history snapshot
  /// to the source workbook's current head revision and resolved anchor.
  /// Unresolved, deleted or tombstoned targets are omitted so historical reads
  /// render a neutral placeholder rather than substituting the live head.
  pub(crate) async fn capture_history_calc_embeds_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    workspace_id: Uuid,
    page_doc_id: Uuid,
    history_id: i64,
    snapshot: &[u8],
  ) -> Result<(), sqlx::Error> {
    let links = yjs::document_embed::calc_tables_in_snapshot(snapshot);
    if links.is_empty() {
      return Ok(());
    }
    for (block_id, workbook_key, anchor_id) in links {
      sqlx::query(
        "INSERT INTO doc_history_calc_embeds (
           history_id, block_id, workbook_doc_id, workbook_revision_id, anchor_id, selection
         )
         SELECT $1, $2, d.id, w.head_revision_id, $5, link
         FROM docs d
         JOIN document_workbooks w ON w.doc_id = d.id
         JOIN workbook_revisions r ON r.doc_id = d.id AND r.revision_id = w.head_revision_id
         CROSS JOIN LATERAL jsonb_array_elements(COALESCE(w.linked_sheets, r.sheets)) sheet
         CROSS JOIN LATERAL jsonb_array_elements(sheet->'anchors') link
         WHERE d.workspace_id = $3
           AND d.id <> $4
           AND d.external_id = $6
           AND d.deleted_at IS NULL
           AND NOT d.blocked
           AND d.doc_kind = 'content'
           AND link->>'id' = $5::text
           AND link->'area' IS NOT NULL
           AND link->'area' <> 'null'::jsonb
           AND link->'area'->>'sheet_id' = sheet->>'id'
         ON CONFLICT (history_id, block_id) DO NOTHING",
      )
      .bind(history_id)
      .bind(block_id)
      .bind(workspace_id)
      .bind(page_doc_id)
      .bind(anchor_id)
      .bind(workbook_key)
      .execute(&mut **tx)
      .await?;
    }
    Ok(())
  }

  pub(in crate::doc) async fn historical_binding(
    &self,
    page: &DocResource,
    history_id: i64,
    link: &myoxus_application::xlsx::CalcLink,
  ) -> AuthResult<(Uuid, CalcBinding)> {
    let (source_id, title, revision_id, Json(record)): (Uuid, String, Uuid, Json<RangeAnchor>) = sqlx::query_as(
      "SELECT d.id, d.title, e.workbook_revision_id, e.selection
       FROM doc_history_calc_embeds e
       JOIN doc_histories h ON h.id = e.history_id
       JOIN docs p ON p.id = h.doc_id AND p.workspace_id = h.workspace_id
       JOIN docs d ON d.id = e.workbook_doc_id AND d.workspace_id = h.workspace_id
       JOIN document_workbooks w ON w.doc_id = d.id
       JOIN workbook_revisions r ON r.doc_id = e.workbook_doc_id AND r.revision_id = e.workbook_revision_id
       WHERE h.workspace_id = $1
         AND h.doc_id = $2
         AND h.id = $3
         AND e.block_id = $4
         AND e.anchor_id = $5
         AND d.external_id = $6
         AND d.id <> p.id
         AND d.deleted_at IS NULL
         AND NOT d.blocked
         AND d.doc_kind = 'content'
         AND p.deleted_at IS NULL
         AND NOT p.blocked
         AND NOT p.is_workspace_root
         AND p.doc_kind = 'content'
         AND NOT EXISTS (SELECT 1 FROM document_workbooks WHERE doc_id = p.id)
         AND NOT EXISTS (SELECT 1 FROM document_word_docs WHERE doc_id = p.id)",
    )
    .bind(page.workspace_id)
    .bind(page.doc_id)
    .bind(history_id)
    .bind(&link.block_id)
    .bind(link.anchor_id)
    .bind(&link.workbook_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?
    .ok_or_else(unavailable)?;
    Ok((
      source_id,
      CalcBinding {
        title,
        revision_id,
        selection: CalcRange {
          area: record.area.ok_or_else(unavailable)?,
          kind: record.kind,
        },
      },
    ))
  }
}
