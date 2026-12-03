// SPDX-License-Identifier: AGPL-3.0-or-later
//! PostgreSQL link-intent and link-publication port implementations.

use async_trait::async_trait;
use sqlx::Row;
use tracing::instrument;
use uuid::Uuid;

use myoxus_application::auth::{AuthError, AuthResult};
use myoxus_application::workspace_content_operation::link::{
  WorkspaceContentLinkPublicationBatch, WorkspaceContentLinkPublicationPort,
};
use myoxus_application::workspace_content_operation::{
  MAX_DIAGNOSTIC_INSTANCE_ID_BYTES, MAX_ORGANIZER_ENTRY_ID_BYTES, MAX_ORGANIZER_INDEX_BYTES,
  MAX_PREVIEW_REVISION_BYTES, WorkspaceContentLinkIntent, WorkspaceContentLinkIntentRepository,
  WorkspaceContentOperationRequest, WorkspaceContentOperationSelection,
};
use myoxus_domain::ids::WorkspaceContentOperationId;
use myoxus_domain::workspace_content_operation::{
  WorkspaceContentErrorCode, WorkspaceContentOperationKind, WorkspaceContentOperationRecord,
  WorkspaceContentOperationStatus, WorkspaceContentResourceKind, WorkspaceContentResourceRef,
};

use super::copy_publication::append_copy_update;
use super::operation_control::{
  PgWorkspaceContentOperationRepository, RECORD_COLUMNS, RECORD_SELECT, ensure_system_document, make_resource,
  map_record, operation_kind, operation_status, publication_failure,
};

#[async_trait]
impl WorkspaceContentLinkIntentRepository for PgWorkspaceContentOperationRepository {
  #[instrument(skip(self, intent), fields(operation_id = %intent.operation_id))]
  async fn store_link_intent(&self, intent: WorkspaceContentLinkIntent) -> AuthResult<bool> {
    if intent.operation_id.is_nil()
      || !Self::validate_text(&intent.entry_id, MAX_ORGANIZER_ENTRY_ID_BYTES)
      || !Self::validate_text(&intent.parent_id, MAX_ORGANIZER_ENTRY_ID_BYTES)
      || !Self::validate_text(&intent.index, MAX_ORGANIZER_INDEX_BYTES)
      || !Self::validate_text(&intent.organizer_revision, MAX_PREVIEW_REVISION_BYTES)
      || intent.entry_id.trim() != intent.entry_id
      || intent.parent_id.trim() != intent.parent_id
      || intent.index.trim() != intent.index
      || intent.target.kind() == WorkspaceContentResourceKind::Blob
    {
      return Err(Self::invalid(WorkspaceContentErrorCode::MappingPlanInvalid.as_str()));
    }
    let operation = sqlx::query(
      r#"
      SELECT kind, source_workspace_id, target_workspace_id, status
      FROM workspace_content_operations
      WHERE id = $1
      "#,
    )
    .bind(intent.operation_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::storage)?
    .ok_or_else(|| AuthError::NotFound(WorkspaceContentErrorCode::OperationMissing.as_str().to_string()))?;
    if operation_kind(operation.get::<String, _>("kind").as_str())? != WorkspaceContentOperationKind::Link
      || operation.get::<uuid::Uuid, _>("source_workspace_id") != intent.target.workspace_id()
      || operation.get::<Option<uuid::Uuid>, _>("target_workspace_id").is_none()
      || !matches!(
        operation_status(operation.get::<String, _>("status").as_str())?,
        WorkspaceContentOperationStatus::Draft | WorkspaceContentOperationStatus::Previewed
      )
    {
      return Err(Self::invalid(WorkspaceContentErrorCode::MappingPlanInvalid.as_str()));
    }
    let inserted = sqlx::query(
      r#"
      INSERT INTO workspace_content_operation_link_intents (
        operation_id, entry_id, parent_id, organizer_index, organizer_revision,
        target_workspace_id, target_kind, target_id
      ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
      ON CONFLICT DO NOTHING
      "#,
    )
    .bind(intent.operation_id)
    .bind(&intent.entry_id)
    .bind(&intent.parent_id)
    .bind(&intent.index)
    .bind(&intent.organizer_revision)
    .bind(intent.target.workspace_id())
    .bind(intent.target.kind().as_str())
    .bind(intent.target.resource_id())
    .execute(&self.pool)
    .await
    .map_err(Self::storage)?
    .rows_affected()
      == 1;
    if inserted {
      return Ok(true);
    }
    let exact: bool = sqlx::query_scalar(
      r#"
      SELECT EXISTS(
        SELECT 1
        FROM workspace_content_operation_link_intents
        WHERE operation_id = $1 AND entry_id = $2 AND parent_id = $3
          AND organizer_index = $4 AND organizer_revision = $5
          AND target_workspace_id = $6 AND target_kind = $7 AND target_id = $8
      )
      "#,
    )
    .bind(intent.operation_id)
    .bind(&intent.entry_id)
    .bind(&intent.parent_id)
    .bind(&intent.index)
    .bind(&intent.organizer_revision)
    .bind(intent.target.workspace_id())
    .bind(intent.target.kind().as_str())
    .bind(intent.target.resource_id())
    .fetch_one(&self.pool)
    .await
    .map_err(Self::storage)?;
    if exact {
      Ok(false)
    } else {
      Err(Self::invalid(WorkspaceContentErrorCode::MappingPlanInvalid.as_str()))
    }
  }

  async fn get_link_intent(
    &self,
    operation_id: WorkspaceContentOperationId,
  ) -> AuthResult<Option<WorkspaceContentLinkIntent>> {
    let row = sqlx::query(
      r#"
      SELECT entry_id, parent_id, organizer_index, organizer_revision,
             target_workspace_id, target_kind, target_id
      FROM workspace_content_operation_link_intents
      WHERE operation_id = $1
      "#,
    )
    .bind(operation_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::storage)?;
    row
      .map(|row| {
        Ok(WorkspaceContentLinkIntent {
          operation_id,
          entry_id: row.get("entry_id"),
          parent_id: row.get("parent_id"),
          index: row.get("organizer_index"),
          organizer_revision: row.get("organizer_revision"),
          target: make_resource(
            row.get("target_workspace_id"),
            row.get("target_kind"),
            row.get("target_id"),
          )?,
        })
      })
      .transpose()
  }
}

#[async_trait]
impl WorkspaceContentLinkPublicationPort for PgWorkspaceContentOperationRepository {
  #[instrument(skip(self, batch), fields(operation_id = %batch.operation.id))]
  async fn publish_link(
    &self,
    batch: WorkspaceContentLinkPublicationBatch,
    diagnostic_instance_id: &str,
  ) -> AuthResult<WorkspaceContentOperationRecord> {
    if !Self::validate_text(diagnostic_instance_id, MAX_DIAGNOSTIC_INSTANCE_ID_BYTES) {
      return Err(Self::invalid(
        WorkspaceContentErrorCode::DiagnosticInstanceInvalid.as_str(),
      ));
    }
    if batch.intent.target.kind() == WorkspaceContentResourceKind::Collection {
      return Err(Self::invalid(
        WorkspaceContentErrorCode::SelectedResourceUnsupported.as_str(),
      ));
    }
    let target_workspace_id = batch
      .operation
      .target_workspace_id
      .ok_or_else(|| Self::invalid(WorkspaceContentErrorCode::TargetWorkspaceMissing.as_str()))?;
    if batch.operation.kind != WorkspaceContentOperationKind::Link
      || batch.operation.status != WorkspaceContentOperationStatus::Running
      || batch.intent.operation_id != batch.operation.id
      || batch.intent.target.workspace_id() != batch.operation.source_workspace_id
      || batch.organizer.row.id != batch.intent.entry_id
      || batch.organizer.row.parent_id.as_deref() != Some(batch.intent.parent_id.as_str())
      || batch.organizer.row.index != batch.intent.index
      || batch.organizer.revision != batch.intent.organizer_revision
      || batch.organizer.row.data != batch.intent.target.resource_id()
      || batch.organizer.row.target_workspace_id != Some(batch.intent.target.workspace_id())
    {
      return Err(Self::invalid(WorkspaceContentErrorCode::MappingPlanInvalid.as_str()));
    }

    let mut tx = self.pool.begin().await.map_err(Self::storage)?;
    let current = sqlx::query(sqlx::AssertSqlSafe(format!("{RECORD_SELECT} WHERE id = $1 FOR UPDATE")))
      .bind(batch.operation.id)
      .fetch_optional(&mut *tx)
      .await
      .map_err(Self::storage)?
      .ok_or_else(|| AuthError::NotFound(WorkspaceContentErrorCode::OperationMissing.as_str().to_string()))
      .and_then(|row| map_record(&row))?;

    if let Some(receipt) = sqlx::query(
      "SELECT target_workspace_id, organizer_revision, organizer_sequence, entry_id
       FROM workspace_content_publications WHERE kind='link' AND operation_id = $1",
    )
    .bind(batch.operation.id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::storage)?
    {
      if current.status == WorkspaceContentOperationStatus::Succeeded
        && receipt.get::<Uuid, _>("target_workspace_id") == target_workspace_id
        && receipt.get::<String, _>("organizer_revision") == batch.organizer.revision
        && receipt.get::<String, _>("entry_id") == batch.intent.entry_id
      {
        tx.commit().await.map_err(Self::storage)?;
        return Ok(current);
      }
      return Err(publication_failure(
        WorkspaceContentErrorCode::PublicationTerminalConflict,
      ));
    }
    if current != batch.operation {
      return Err(Self::invalid(
        WorkspaceContentErrorCode::PublicationTerminalConflict.as_str(),
      ));
    }

    let request_value: serde_json::Value =
      sqlx::query_scalar("SELECT request FROM workspace_content_operation_requests WHERE operation_id = $1")
        .bind(batch.operation.id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(Self::storage)?
        .ok_or_else(|| Self::invalid(WorkspaceContentErrorCode::RequestInvalid.as_str()))?;
    let request: WorkspaceContentOperationRequest = serde_json::from_value(request_value)
      .map_err(|_| Self::invalid(WorkspaceContentErrorCode::RequestInvalid.as_str()))?;
    // An older first-closure-member intent must not publish a different selected resource.
    if request.kind != WorkspaceContentOperationKind::Link
      || request.source_workspace_id != batch.operation.source_workspace_id
      || request.target_workspace_id != target_workspace_id
      || !matches!(&request.selection, WorkspaceContentOperationSelection::Resources { resources }
        if resources.as_slice() == std::slice::from_ref(&batch.intent.target))
    {
      return Err(publication_failure(WorkspaceContentErrorCode::RequestInvalid));
    }

    let intent_exact: bool = sqlx::query_scalar(
      "SELECT EXISTS(
         SELECT 1 FROM workspace_content_operation_link_intents
         WHERE operation_id = $1 AND entry_id = $2 AND parent_id = $3
           AND organizer_index = $4 AND organizer_revision = $5
           AND target_workspace_id = $6 AND target_kind = $7 AND target_id = $8
       )",
    )
    .bind(batch.operation.id)
    .bind(&batch.intent.entry_id)
    .bind(&batch.intent.parent_id)
    .bind(&batch.intent.index)
    .bind(&batch.intent.organizer_revision)
    .bind(batch.intent.target.workspace_id())
    .bind(batch.intent.target.kind().as_str())
    .bind(batch.intent.target.resource_id())
    .fetch_one(&mut *tx)
    .await
    .map_err(Self::storage)?;
    if !intent_exact {
      return Err(publication_failure(WorkspaceContentErrorCode::MappingPlanInvalid));
    }

    let organizer_resource = WorkspaceContentResourceRef::new(
      target_workspace_id,
      WorkspaceContentResourceKind::Document,
      format!("db${target_workspace_id}$folders"),
    )
    .map_err(|_| Self::invalid(WorkspaceContentErrorCode::OrganizerTargetInvalid.as_str()))?;
    let resources = vec![batch.intent.target.clone(), organizer_resource];

    let organizer_sequence = if batch.organizer.update.is_empty() {
      None
    } else {
      let doc_id = ensure_system_document(
        &mut tx,
        batch.operation.id,
        target_workspace_id,
        &format!("db${target_workspace_id}$folders"),
        batch.operation.actor_id,
      )
      .await?;
      let sequence = append_copy_update(&mut tx, doc_id, target_workspace_id, &batch.organizer.update).await?;
      sqlx::query(
        "INSERT INTO outbox_events
           (id, aggregate_type, aggregate_id, event_type, payload, created_at)
         VALUES ($1, 'doc', $2, 'workspace_doc_broadcast', $3, now())
         ON CONFLICT (id) DO NOTHING",
      )
      .bind(Uuid::new_v5(
        &batch.operation.id,
        format!("workspace-doc-broadcast:{target_workspace_id}:{doc_id}:{sequence}").as_bytes(),
      ))
      .bind(doc_id.to_string())
      .bind(serde_json::json!({
        "workspaceId": target_workspace_id,
        "docId": doc_id,
        "sequence": sequence,
        "actorUserId": batch.operation.actor_id,
      }))
      .execute(&mut *tx)
      .await
      .map_err(Self::storage)?;
      Some(sequence)
    };

    sqlx::query(
      "INSERT INTO outbox_events
         (id, aggregate_type, aggregate_id, event_type, payload, created_at)
       VALUES ($1, 'workspace_content_operation', $2, 'workspace_content_published', $3, now())
       ON CONFLICT (id) DO NOTHING",
    )
    .bind(Uuid::new_v5(&batch.operation.id, b"workspace-content-published"))
    .bind(batch.operation.id.to_string())
    .bind(serde_json::json!({
      "operationId": batch.operation.id,
      "targetWorkspaceId": target_workspace_id,
      "resources": resources,
    }))
    .execute(&mut *tx)
    .await
    .map_err(Self::storage)?;
    sqlx::query(
      "INSERT INTO workspace_content_publications
         (kind, operation_id, target_workspace_id, organizer_revision, organizer_sequence,
          entry_id, diagnostic_instance_id)
       VALUES ('link', $1, $2, $3, $4, $5, $6)",
    )
    .bind(batch.operation.id)
    .bind(target_workspace_id)
    .bind(&batch.organizer.revision)
    .bind(organizer_sequence)
    .bind(&batch.intent.entry_id)
    .bind(diagnostic_instance_id)
    .execute(&mut *tx)
    .await
    .map_err(Self::storage)?;
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
      "UPDATE workspace_content_operations
       SET status = 'succeeded', diagnostic_instance_id = $2,
           error_code = NULL, error_message = NULL, error_phase = NULL, updated_at = now()
       WHERE id = $1 AND status = 'running'
       RETURNING {RECORD_COLUMNS}"
    )))
    .bind(batch.operation.id)
    .bind(diagnostic_instance_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::storage)?
    .ok_or_else(|| Self::invalid(WorkspaceContentErrorCode::PublicationTerminalConflict.as_str()))?;
    let record = map_record(&row)?;
    tx.commit().await.map_err(Self::storage)?;
    Ok(record)
  }
}
