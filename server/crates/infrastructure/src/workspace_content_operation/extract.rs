// SPDX-License-Identifier: AGPL-3.0-or-later
//! PostgreSQL extract target, context, and recovery port implementations.

use async_trait::async_trait;
use sqlx::{Postgres, Row, Transaction};
use tracing::instrument;
use uuid::Uuid;

use myoxus_application::auth::{AuthError, AuthResult};
use myoxus_application::ports::BlobStoragePort;
use myoxus_application::workspace_content_operation::authorization::{
  WorkspaceContentMemberRevision, WorkspaceContentOwnerPrincipal,
};
use myoxus_application::workspace_content_operation::extract::{
  WorkspaceContentExtractContextPort, WorkspaceContentExtractRecoveryPort, WorkspaceContentExtractTarget,
  WorkspaceContentExtractTargetPort, WorkspaceContentExtractTargetRequest,
};
use myoxus_application::workspace_content_operation::move_publication::{
  WorkspaceContentMovePublicationBatch, WorkspaceContentRecipientSnapshot,
};
use myoxus_application::workspace_content_operation::{
  MAX_DIAGNOSTIC_INSTANCE_ID_BYTES, WorkspaceContentOperationRepository,
};
use myoxus_domain::entities::OwnerPrincipalType;
use myoxus_domain::ids::WorkspaceContentOperationId;
use myoxus_domain::workspace_content_operation::{
  RedactedWorkspaceContentError, WorkspaceContentErrorCode, WorkspaceContentOperationKind,
  WorkspaceContentOperationRecord, WorkspaceContentOperationStatus,
};

use crate::workspace::SqlxWorkspaceStore;

use super::move_publication::move_recipient_snapshot_revision;
use super::operation_control::{
  PgWorkspaceContentOperationRepository, RECORD_COLUMNS, RECORD_SELECT, cleanup_operation_blob_keys_in_tx, map_record,
  publication_failure, workspace_role, workspace_role_name,
};

#[async_trait]
impl WorkspaceContentExtractTargetPort for PgWorkspaceContentOperationRepository {
  #[instrument(
    skip(self, request),
    fields(operation_id = %request.operation.id, source_workspace_id = %request.operation.source_workspace_id)
  )]
  async fn create_extract_target(
    &self,
    request: WorkspaceContentExtractTargetRequest,
  ) -> AuthResult<WorkspaceContentExtractTarget> {
    let target_workspace_id = request.target_workspace_id;
    if request.operation.kind != WorkspaceContentOperationKind::ExtractFolder
      || request.operation.status != WorkspaceContentOperationStatus::Previewed
      || request.operation.preview_revision.as_deref() != Some(request.membership_revision.as_str())
      || request.source_folder_id.is_empty()
      || request.root_update.is_empty()
      || request.owner_principal.principal_type == OwnerPrincipalType::System
      || request.owner_principal.principal_id.is_nil()
      || target_workspace_id == request.operation.source_workspace_id
    {
      return Err(Self::invalid(WorkspaceContentErrorCode::RequestInvalid.as_str()));
    }
    let principal_type = request.owner_principal.principal_type.as_str();
    let membership_snapshot = serde_json::to_value(&request.memberships)
      .map_err(|_| AuthError::Storage(WorkspaceContentErrorCode::EncodingFailed.as_str().to_string()))?;
    let acl_plan = serde_json::to_value(&request.acl_plan)
      .map_err(|_| AuthError::Storage(WorkspaceContentErrorCode::EncodingFailed.as_str().to_string()))?;

    let mut tx = self.pool.begin().await.map_err(Self::storage)?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL SERIALIZABLE")
      .execute(&mut *tx)
      .await
      .map_err(Self::storage)?;
    let durable = Self::load_record(&mut tx, request.operation.id).await?;
    if durable.kind != WorkspaceContentOperationKind::ExtractFolder
      || durable.status != WorkspaceContentOperationStatus::Previewed
      || durable.actor_id != request.operation.actor_id
      || durable.source_workspace_id != request.operation.source_workspace_id
      || durable.preview_revision != request.operation.preview_revision
      || durable.manifest_hash != request.operation.manifest_hash
      || durable.target_workspace_id.is_some_and(|id| id != target_workspace_id)
    {
      return Err(publication_failure(
        WorkspaceContentErrorCode::ExtractOperationRevisionChanged,
      ));
    }

    if let Some(row) = sqlx::query(
      "SELECT source_workspace_id, source_folder_id, target_workspace_id,
              owner_principal_type::text AS owner_principal_type, owner_principal_id,
              membership_revision, membership_snapshot, acl_publication_plan, git_sync_plan
         FROM workspace_content_extract_targets
        WHERE operation_id = $1",
    )
    .bind(request.operation.id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::storage)?
    {
      let exact_replay = row.get::<Uuid, _>("source_workspace_id") == request.operation.source_workspace_id
        && row.get::<String, _>("source_folder_id") == request.source_folder_id
        && row.get::<Uuid, _>("target_workspace_id") == target_workspace_id
        && row.get::<String, _>("owner_principal_type") == principal_type
        && row.get::<Uuid, _>("owner_principal_id") == request.owner_principal.principal_id
        && row.get::<String, _>("membership_revision") == request.membership_revision
        && row.get::<serde_json::Value, _>("membership_snapshot") == membership_snapshot
        && row.get::<serde_json::Value, _>("acl_publication_plan") == acl_plan
        && row.get::<Option<serde_json::Value>, _>("git_sync_plan")
          == request
            .git_sync_plan
            .as_ref()
            .map(serde_json::to_value)
            .transpose()
            .map_err(|_| Self::invalid(WorkspaceContentErrorCode::EncodingFailed.as_str()))?;
      if !exact_replay {
        return Err(publication_failure(
          WorkspaceContentErrorCode::ExtractTargetReplayChanged,
        ));
      }
      let name = sqlx::query_scalar::<_, String>(
        "SELECT name FROM workspaces
          WHERE id = $1 AND lifecycle_state = 'extracting'
            AND lifecycle_owner_kind = 'workspace_content'
            AND lifecycle_owner_id = $2 AND deleted_at IS NULL",
      )
      .bind(target_workspace_id)
      .bind(request.operation.id)
      .fetch_optional(&mut *tx)
      .await
      .map_err(Self::storage)?
      .ok_or_else(|| publication_failure(WorkspaceContentErrorCode::ExtractTargetLifecycleChanged))?;
      tx.commit().await.map_err(Self::storage)?;
      return Ok(WorkspaceContentExtractTarget {
        operation_id: request.operation.id,
        workspace_id: target_workspace_id,
        name,
      });
    }

    let source = sqlx::query(
      "SELECT owner_principal_type::text AS owner_principal_type, owner_principal_id
         FROM workspaces
        WHERE id = $1 AND lifecycle_state = 'active' AND deleted_at IS NULL
        FOR UPDATE",
    )
    .bind(request.operation.source_workspace_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::storage)?
    .ok_or_else(|| AuthError::NotFound(WorkspaceContentErrorCode::SourceWorkspaceMissing.as_str().to_string()))?;
    if source.get::<String, _>("owner_principal_type") != principal_type
      || source.get::<Option<Uuid>, _>("owner_principal_id") != Some(request.owner_principal.principal_id)
    {
      return Err(Self::invalid("XWS_OWNERSHIP_UNSUPPORTED"));
    }

    let current_memberships = sqlx::query(
      "SELECT user_id, role::text AS role
         FROM workspace_memberships
        WHERE workspace_id = $1 AND status = 'Accepted'
        ORDER BY user_id
        FOR SHARE",
    )
    .bind(request.operation.source_workspace_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(Self::storage)?
    .into_iter()
    .map(|row| {
      let role = workspace_role(&row.get::<String, _>("role"))?;
      Ok(serde_json::json!({
        "userId": row.get::<Uuid, _>("user_id"),
        "role": role,
      }))
    })
    .collect::<AuthResult<Vec<_>>>()?;
    if serde_json::Value::Array(current_memberships) != membership_snapshot {
      return Err(publication_failure(
        WorkspaceContentErrorCode::ExtractMembershipSnapshotChanged,
      ));
    }

    SqlxWorkspaceStore::lock_name_principal(&mut tx, principal_type, request.owner_principal.principal_id).await?;
    SqlxWorkspaceStore::require_available_name(
      &mut tx,
      principal_type,
      request.owner_principal.principal_id,
      &request.name,
      Some(target_workspace_id),
    )
    .await?;

    let owner_user_id = (request.owner_principal.principal_type == OwnerPrincipalType::User)
      .then_some(request.owner_principal.principal_id);
    let management_unit_id = (request.owner_principal.principal_type == OwnerPrincipalType::Ou)
      .then_some(request.owner_principal.principal_id);
    sqlx::query(
      "INSERT INTO workspaces (
         id, owner_user_id, owner_principal_type, owner_principal_id,
         management_unit_id, created_by_user_id, is_personal_workspace,
         name, name_normalized, public, lifecycle_state,
         lifecycle_owner_kind, lifecycle_owner_id, ou_member_role
       )
       VALUES ($1, $2, $3::owner_principal_type, $4, $5, $6, false,
               $7, $8, false, 'extracting', 'workspace_content', $9, CASE WHEN $5::uuid IS NOT NULL THEN 'Collaborator' END)",
    )
    .bind(target_workspace_id)
    .bind(owner_user_id)
    .bind(principal_type)
    .bind(request.owner_principal.principal_id)
    .bind(management_unit_id)
    .bind(request.operation.actor_id)
    .bind(request.name.display())
    .bind(request.name.normalized())
    .bind(request.operation.id)
    .execute(&mut *tx)
    .await
    .map_err(Self::storage)?;
    let task_state = myoxus_application::workspace::tasks::workspace_tasks_initial_state(
      &self.database_templates,
      target_workspace_id,
      Some(request.operation.actor_id),
    )
    .map_err(|error| AuthError::Storage(error.to_string()))?;
    crate::workspace_database::PgDatabaseRepository::ensure_workspace_tasks_in_tx(
      &mut tx,
      &self.database_templates,
      task_state,
    )
    .await
    .map_err(|error| AuthError::Storage(error.to_string()))?;
    sqlx::query(
      "INSERT INTO docs (id, workspace_id, title, is_workspace_root, meta, created_by, updated_by)
       VALUES ($1, $1, $2, true, '{\"docKindStage2CutoverVersion\": \"1\"}'::jsonb, $3, $3)",
    )
    .bind(target_workspace_id)
    .bind(request.name.display())
    .bind(request.operation.actor_id)
    .execute(&mut *tx)
    .await
    .map_err(Self::storage)?;
    sqlx::query(
      "INSERT INTO doc_updates (doc_id, workspace_id, payload, sequence)
       VALUES ($1, $1, $2, 1)",
    )
    .bind(target_workspace_id)
    .bind(&request.root_update)
    .execute(&mut *tx)
    .await
    .map_err(Self::storage)?;
    for member in &request.memberships {
      sqlx::query(
        "INSERT INTO workspace_memberships
           (workspace_id, user_id, role, status, joined_at)
         VALUES ($1, $2, $3, 'Accepted', now())",
      )
      .bind(target_workspace_id)
      .bind(member.user_id)
      .bind(workspace_role_name(member.role))
      .execute(&mut *tx)
      .await
      .map_err(Self::storage)?;
    }
    if request.owner_principal.principal_type == OwnerPrincipalType::Ou {
      sqlx::query(
        "INSERT INTO organization_unit_workspace (unit_id, workspace_id, relationship)
         VALUES ($1, $2, 'owner'::organization_unit_workspace_relationship)",
      )
      .bind(request.owner_principal.principal_id)
      .bind(target_workspace_id)
      .execute(&mut *tx)
      .await
      .map_err(Self::storage)?;
    }
    sqlx::query(
      "INSERT INTO workspace_content_extract_targets (
         operation_id, source_workspace_id, source_folder_id, target_workspace_id,
         owner_principal_type, owner_principal_id, membership_revision,
          membership_snapshot, acl_publication_plan, git_sync_plan
        )
        VALUES ($1, $2, $3, $4, $5::owner_principal_type, $6, $7, $8, $9, $10)",
    )
    .bind(request.operation.id)
    .bind(request.operation.source_workspace_id)
    .bind(&request.source_folder_id)
    .bind(target_workspace_id)
    .bind(principal_type)
    .bind(request.owner_principal.principal_id)
    .bind(&request.membership_revision)
    .bind(&membership_snapshot)
    .bind(&acl_plan)
    .bind(
      request
        .git_sync_plan
        .as_ref()
        .map(serde_json::to_value)
        .transpose()
        .map_err(|_| Self::invalid(WorkspaceContentErrorCode::EncodingFailed.as_str()))?,
    )
    .execute(&mut *tx)
    .await
    .map_err(Self::storage)?;
    sqlx::query(
      "UPDATE workspace_content_operations
          SET target_workspace_id = $2, updated_at = now()
        WHERE id = $1 AND target_workspace_id IS NULL AND status = 'previewed'",
    )
    .bind(request.operation.id)
    .bind(target_workspace_id)
    .execute(&mut *tx)
    .await
    .map_err(Self::storage)?;
    tx.commit().await.map_err(Self::storage)?;
    Ok(WorkspaceContentExtractTarget {
      operation_id: request.operation.id,
      workspace_id: target_workspace_id,
      name: request.name.display().to_string(),
    })
  }
}

#[async_trait]
impl WorkspaceContentExtractContextPort for PgWorkspaceContentOperationRepository {
  #[instrument(skip_all)]
  async fn extract_target_owner(
    &self,
    operation: &WorkspaceContentOperationRecord,
  ) -> AuthResult<Option<WorkspaceContentOwnerPrincipal>> {
    if operation.kind != WorkspaceContentOperationKind::ExtractFolder
      || operation.status != WorkspaceContentOperationStatus::Running
    {
      return Ok(None);
    }
    let row = sqlx::query(
      "SELECT receipt.owner_principal_type::text AS principal_type, receipt.owner_principal_id
         FROM workspace_content_operations operation
         JOIN workspace_content_extract_targets receipt
           ON receipt.operation_id = operation.id
          AND receipt.source_workspace_id = operation.source_workspace_id
          AND receipt.target_workspace_id = operation.target_workspace_id
          AND receipt.published_at IS NULL
         JOIN workspaces target ON target.id = receipt.target_workspace_id
          AND target.lifecycle_state = 'extracting'
          AND target.lifecycle_owner_kind = 'workspace_content'
          AND target.lifecycle_owner_id = operation.id
          AND target.deleted_at IS NULL
          AND target.owner_principal_type = receipt.owner_principal_type
          AND target.owner_principal_id = receipt.owner_principal_id
         JOIN workspaces source ON source.id = receipt.source_workspace_id
          AND source.lifecycle_state = 'active' AND source.deleted_at IS NULL
        WHERE operation.id = $1 AND operation.actor_id = $2
          AND operation.target_workspace_id = $3 AND operation.source_workspace_id = $4
          AND operation.kind = 'extract_folder' AND operation.status = 'running'",
    )
    .bind(operation.id)
    .bind(operation.actor_id)
    .bind(operation.target_workspace_id)
    .bind(operation.source_workspace_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::storage)?;
    row
      .map(|row| {
        Ok(WorkspaceContentOwnerPrincipal {
          principal_type: OwnerPrincipalType::parse(&row.get::<String, _>("principal_type"))
            .ok_or_else(|| Self::invalid(WorkspaceContentErrorCode::OwnershipUnsupported.as_str()))?,
          principal_id: row.get("owner_principal_id"),
        })
      })
      .transpose()
  }

  async fn extract_source_folder_id(&self, operation_id: WorkspaceContentOperationId) -> AuthResult<String> {
    sqlx::query_scalar(
      "SELECT source_folder_id
         FROM workspace_content_extract_targets
        WHERE operation_id = $1",
    )
    .bind(operation_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::storage)?
    .ok_or_else(|| AuthError::NotFound(WorkspaceContentErrorCode::StagingManifestInvalid.as_str().to_string()))
  }

  async fn extract_recipient_snapshot(
    &self,
    operation: &WorkspaceContentOperationRecord,
  ) -> AuthResult<WorkspaceContentRecipientSnapshot> {
    let row = sqlx::query(
      "SELECT receipt.membership_snapshot, source.name
         FROM workspace_content_extract_targets receipt
         JOIN workspace_content_operations operation ON operation.id = receipt.operation_id
         JOIN workspaces source ON source.id = receipt.source_workspace_id
        WHERE operation.id = $1 AND operation.actor_id = $2
          AND operation.source_workspace_id = $3 AND operation.target_workspace_id = $4
          AND operation.kind = 'extract_folder' AND operation.status = 'running'
          AND receipt.published_at IS NULL",
    )
    .bind(operation.id)
    .bind(operation.actor_id)
    .bind(operation.source_workspace_id)
    .bind(operation.target_workspace_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::storage)?
    .ok_or_else(|| AuthError::NotFound(WorkspaceContentErrorCode::StagingManifestInvalid.as_str().to_string()))?;
    let members: Vec<WorkspaceContentMemberRevision> = serde_json::from_value(row.get("membership_snapshot"))
      .map_err(|_| Self::invalid(WorkspaceContentErrorCode::InventoryInvalid.as_str()))?;
    let mut recipients = members
      .into_iter()
      .map(|member| (member.user_id, workspace_role_name(member.role).to_string()))
      .collect::<Vec<_>>();
    if !recipients.iter().any(|(id, _)| *id == operation.actor_id) {
      recipients.push((operation.actor_id, "Actor".to_string()));
    }
    recipients.sort_by_key(|(id, _)| *id);
    let source_workspace_name: String = row.get("name");
    Ok(WorkspaceContentRecipientSnapshot {
      revision: move_recipient_snapshot_revision(operation.source_workspace_id, &source_workspace_name, &recipients),
      source_workspace_name,
      recipient_ids: recipients.into_iter().map(|(id, _)| id).collect(),
    })
  }
}

#[async_trait]
impl WorkspaceContentExtractRecoveryPort for PgWorkspaceContentOperationRepository {
  #[instrument(skip(self, failure, storage), fields(%operation_id, phase = "compensation", initial_cause = failure.code.as_str()))]
  async fn compensate_extract(
    &self,
    operation_id: WorkspaceContentOperationId,
    diagnostic_instance_id: &str,
    failure: RedactedWorkspaceContentError,
    storage: &dyn BlobStoragePort,
  ) -> AuthResult<WorkspaceContentOperationRecord> {
    if !Self::validate_text(diagnostic_instance_id, MAX_DIAGNOSTIC_INSTANCE_ID_BYTES) {
      return Err(Self::invalid(
        WorkspaceContentErrorCode::DiagnosticInstanceInvalid.as_str(),
      ));
    }
    let mut tx = self.pool.begin().await.map_err(Self::storage)?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL SERIALIZABLE")
      .execute(&mut *tx)
      .await
      .map_err(Self::storage)?;
    let row = sqlx::query(sqlx::AssertSqlSafe(format!("{RECORD_SELECT} WHERE id = $1 FOR UPDATE")))
      .bind(operation_id)
      .fetch_optional(&mut *tx)
      .await
      .map_err(Self::storage)?
      .ok_or_else(|| AuthError::NotFound(WorkspaceContentErrorCode::OperationMissing.as_str().to_string()))?;
    let record = map_record(&row)?;
    if record.kind != WorkspaceContentOperationKind::ExtractFolder {
      return Err(Self::invalid(
        WorkspaceContentErrorCode::PublicationKindInvalid.as_str(),
      ));
    }
    if record.status == WorkspaceContentOperationStatus::Succeeded {
      tx.commit().await.map_err(Self::storage)?;
      return Ok(record);
    }
    if matches!(
      record.status,
      WorkspaceContentOperationStatus::Cancelled | WorkspaceContentOperationStatus::Failed
    ) && record.target_workspace_id.is_none()
    {
      tx.commit().await.map_err(Self::storage)?;
      return Ok(record);
    }
    let target = sqlx::query(
      "SELECT target_workspace_id, published_at
         FROM workspace_content_extract_targets
        WHERE operation_id = $1
        FOR UPDATE",
    )
    .bind(operation_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::storage)?;
    let Some(target) = target else {
      return Err(publication_failure(
        WorkspaceContentErrorCode::ExtractRecoveryTargetReceiptIsMissing,
      ));
    };
    if target
      .get::<Option<chrono::DateTime<chrono::Utc>>, _>("published_at")
      .is_some()
    {
      return Err(publication_failure(
        WorkspaceContentErrorCode::PublishedExtractCannotBeCompensated,
      ));
    }
    let target_workspace_id: Uuid = target.get("target_workspace_id");
    let private_keys = sqlx::query_scalar::<_, String>(
      "SELECT target_workspace_id::text || '/' || target_id
         FROM workspace_content_operation_compensations
        WHERE operation_id = $1 AND kind = 'delete_operation_blob' AND target_kind = 'blob'
        ORDER BY sequence",
    )
    .bind(operation_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(Self::storage)?
    .into_iter()
    .collect();
    // The receipt lock also fences publication while private bytes are removed.
    // A failed deletion retains both the intent and hidden target for recovery.
    cleanup_operation_blob_keys_in_tx(&mut tx, storage, operation_id, &private_keys).await?;
    let text_doc_pkg_keys: Vec<(Uuid, String)> = sqlx::query_as(
      "SELECT target_workspace_id, target_id
         FROM workspace_content_operation_compensations
        WHERE operation_id = $1 AND kind = 'delete_operation_text_doc_package' AND target_kind = 'text_doc_package'
          AND completed_at IS NULL
        ORDER BY sequence",
    )
    .bind(operation_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(Self::storage)?;
    for (ws_id, pkg_key) in text_doc_pkg_keys {
      super::operation_control::cleanup_operation_text_doc_package_in_tx(
        &mut tx,
        storage,
        operation_id,
        &pkg_key,
        ws_id,
        &pkg_key,
      )
      .await?;
    }
    let pending_private_objects: bool = sqlx::query_scalar(
      "SELECT EXISTS(SELECT 1 FROM workspace_content_operation_compensations
         WHERE operation_id = $1 AND kind IN ('delete_operation_blob', 'delete_operation_text_doc_package') AND completed_at IS NULL)",
    )
    .bind(operation_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(Self::storage)?;
    if pending_private_objects {
      // Referenced bytes must survive. Never cascade the target or erase the
      // recovery intent when the canonical Blob owner's fence denied cleanup.
      return Err(publication_failure(WorkspaceContentErrorCode::BlobCompensationFailed));
    }
    for table in [
      "workspace_content_move_revision_manifests",
      "workspace_content_operation_recipient_outbox",
      "workspace_content_operation_staging",
      "workspace_content_operation_mappings",
      // Staged bytes have been removed by the recovery service; materialized
      // target bytes were cleaned above. RESTRICT must not outlive these intents.
      "workspace_content_operation_compensations",
      "workspace_content_extract_targets",
    ] {
      sqlx::query(sqlx::AssertSqlSafe(format!(
        "DELETE FROM {table} WHERE operation_id = $1"
      )))
      .bind(operation_id)
      .execute(&mut *tx)
      .await
      .map_err(Self::storage)?;
    }
    // The locked current row, not the worker's earlier snapshot, decides
    // whether cancellation won the race with semantic failure.
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
      "UPDATE workspace_content_operations
          SET target_workspace_id = NULL,
              status = CASE WHEN status = 'cancelled' OR
                (error_code = 'XWS_CANCELLATION_CLEANUP_REQUIRED' OR (error_code = 'XWS_WORKER_EXECUTION_FAILED' AND error_message = 'workspace content cancellation cleanup requires retry'))
                THEN 'cancelled' ELSE 'failed' END,
              error_code = CASE WHEN status = 'cancelled' OR
                (error_code = 'XWS_CANCELLATION_CLEANUP_REQUIRED' OR (error_code = 'XWS_WORKER_EXECUTION_FAILED' AND error_message = 'workspace content cancellation cleanup requires retry'))
                THEN NULL ELSE $2 END,
              error_message = CASE WHEN status = 'cancelled' OR
                (error_code = 'XWS_CANCELLATION_CLEANUP_REQUIRED' OR (error_code = 'XWS_WORKER_EXECUTION_FAILED' AND error_message = 'workspace content cancellation cleanup requires retry'))
                THEN NULL ELSE $3 END,
              error_phase = CASE WHEN status = 'cancelled' OR
                (error_code = 'XWS_CANCELLATION_CLEANUP_REQUIRED' OR (error_code = 'XWS_WORKER_EXECUTION_FAILED' AND error_message = 'workspace content cancellation cleanup requires retry'))
                THEN NULL ELSE $5 END,
              diagnostic_instance_id = $4, updated_at = now()
        WHERE id = $1 AND status <> 'succeeded'
        RETURNING {RECORD_COLUMNS}"
    )))
    .bind(operation_id)
    .bind(failure.code.as_str())
    .bind(failure.message())
    .bind(diagnostic_instance_id)
    .bind(failure.phase.as_deref())
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::storage)?
    .ok_or_else(|| publication_failure(WorkspaceContentErrorCode::ExtractRecoveryStateChanged))?;
    let deleted = sqlx::query(
      "DELETE FROM workspaces
        WHERE id = $1 AND lifecycle_state = 'extracting'
          AND lifecycle_owner_kind = 'workspace_content'
          AND lifecycle_owner_id = $2",
    )
    .bind(target_workspace_id)
    .bind(operation_id)
    .execute(&mut *tx)
    .await
    .map_err(Self::storage)?
    .rows_affected();
    if deleted != 1 {
      return Err(publication_failure(
        WorkspaceContentErrorCode::ExtractRecoveryTargetLifecycleChanged,
      ));
    }
    let failed = map_record(&row)?;
    tx.commit().await.map_err(Self::storage)?;
    Ok(failed)
  }

  #[instrument(skip(self, failure), fields(%operation_id, phase = "compensation", initial_cause = failure.code.as_str()))]
  async fn mark_extract_cleanup_required(
    &self,
    operation_id: WorkspaceContentOperationId,
    diagnostic_instance_id: &str,
    failure: RedactedWorkspaceContentError,
  ) -> AuthResult<WorkspaceContentOperationRecord> {
    if !Self::validate_text(diagnostic_instance_id, MAX_DIAGNOSTIC_INSTANCE_ID_BYTES) {
      return Err(Self::invalid(
        WorkspaceContentErrorCode::DiagnosticInstanceInvalid.as_str(),
      ));
    }
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
      "UPDATE workspace_content_operations
          SET status = 'cleanup_required',
              error_code = CASE WHEN status = 'cancelled'
                THEN 'XWS_CANCELLATION_CLEANUP_REQUIRED' ELSE COALESCE(error_code, $2) END,
              error_message = CASE WHEN status = 'cancelled'
                THEN 'workspace content cancellation cleanup requires retry'
                ELSE COALESCE(error_message, $3) END,
              error_phase = CASE WHEN status = 'cancelled' THEN 'compensation' WHEN error_code IS NULL THEN $5 ELSE error_phase END,
              diagnostic_instance_id = $4, updated_at = now()
        WHERE id = $1 AND kind = 'extract_folder'
          AND status IN ('running', 'cleanup_required', 'cancelled')
          AND target_workspace_id IS NOT NULL
        RETURNING {RECORD_COLUMNS}"
    )))
    .bind(operation_id)
    .bind(failure.code.as_str())
    .bind(failure.message())
    .bind(diagnostic_instance_id)
    .bind(failure.phase.as_deref())
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::storage)?;
    if let Some(row) = row {
      return map_record(&row);
    }
    let record = self
      .get(operation_id)
      .await?
      .ok_or_else(|| Self::invalid(WorkspaceContentErrorCode::OperationMissing.as_str()))?;
    if record.kind == WorkspaceContentOperationKind::ExtractFolder
      && (record.status == WorkspaceContentOperationStatus::Succeeded
        || (matches!(
          record.status,
          WorkspaceContentOperationStatus::Cancelled | WorkspaceContentOperationStatus::Failed
        ) && record.target_workspace_id.is_none()))
    {
      return Ok(record);
    }
    Err(publication_failure(
      WorkspaceContentErrorCode::ExtractRecoveryStateChanged,
    ))
  }
}

pub(super) async fn verify_extract_target(
  tx: &mut Transaction<'_, Postgres>,
  batch: &WorkspaceContentMovePublicationBatch,
) -> AuthResult<()> {
  let target_workspace_id = batch
    .operation
    .target_workspace_id
    .ok_or_else(|| publication_failure(WorkspaceContentErrorCode::ExtractTargetWorkspaceIsMissing))?;
  let row = sqlx::query(
    "SELECT source_workspace_id, source_folder_id, target_workspace_id,
            owner_principal_type::text AS owner_principal_type, owner_principal_id,
            membership_snapshot
       FROM workspace_content_extract_targets
      WHERE operation_id = $1 AND published_at IS NULL
      FOR UPDATE",
  )
  .bind(batch.operation.id)
  .fetch_optional(&mut **tx)
  .await
  .map_err(PgWorkspaceContentOperationRepository::storage)?
  .ok_or_else(|| publication_failure(WorkspaceContentErrorCode::ExtractTargetReceiptIsMissing))?;
  if row.get::<Uuid, _>("source_workspace_id") != batch.operation.source_workspace_id
    || row.get::<Uuid, _>("target_workspace_id") != target_workspace_id
    || Some(row.get::<String, _>("source_folder_id").as_str()) != batch.extract_source_folder_id.as_deref()
  {
    return Err(publication_failure(
      WorkspaceContentErrorCode::ExtractTargetReceiptChanged,
    ));
  }
  let target_owner = sqlx::query(
    "SELECT owner_principal_type::text AS owner_principal_type, owner_principal_id
       FROM workspaces WHERE id = $1 AND lifecycle_state = 'extracting'
         AND lifecycle_owner_kind = 'workspace_content' AND lifecycle_owner_id = $2
         AND deleted_at IS NULL",
  )
  .bind(target_workspace_id)
  .bind(batch.operation.id)
  .fetch_optional(&mut **tx)
  .await
  .map_err(PgWorkspaceContentOperationRepository::storage)?
  .ok_or_else(|| publication_failure(WorkspaceContentErrorCode::ExtractTargetLifecycleOwnershipChanged))?;
  if target_owner.get::<String, _>("owner_principal_type") != row.get::<String, _>("owner_principal_type")
    || target_owner.get::<Option<Uuid>, _>("owner_principal_id") != Some(row.get::<Uuid, _>("owner_principal_id"))
  {
    return Err(publication_failure(
      WorkspaceContentErrorCode::ExtractTargetOwnershipChanged,
    ));
  }
  let expected_memberships = row.get::<serde_json::Value, _>("membership_snapshot");
  // The target is private to this operation. Its start-time snapshot is
  // immutable; the source is allowed to change membership after admission.
  for workspace_id in [target_workspace_id] {
    let memberships = sqlx::query(
      "SELECT user_id, role FROM workspace_memberships
        WHERE workspace_id = $1 AND status = 'Accepted'
        ORDER BY user_id FOR SHARE",
    )
    .bind(workspace_id)
    .fetch_all(&mut **tx)
    .await
    .map_err(PgWorkspaceContentOperationRepository::storage)?
    .into_iter()
    .map(|member| {
      let role = workspace_role(&member.get::<String, _>("role"))?;
      Ok(serde_json::json!({
        "userId": member.get::<Uuid, _>("user_id"),
        "role": role,
      }))
    })
    .collect::<AuthResult<Vec<_>>>()?;
    if serde_json::Value::Array(memberships) != expected_memberships {
      return Err(publication_failure(
        WorkspaceContentErrorCode::ExtractMembershipSnapshotChanged,
      ));
    }
  }
  let valid_root: bool = sqlx::query_scalar(
    "SELECT EXISTS(
       SELECT 1 FROM docs d
       JOIN doc_updates u ON u.doc_id = d.id AND u.workspace_id = d.workspace_id
       WHERE d.id = $1 AND d.workspace_id = $1 AND d.is_workspace_root
         AND d.deleted_at IS NULL AND u.sequence = 1 AND octet_length(u.payload) > 0
     )",
  )
  .bind(target_workspace_id)
  .fetch_one(&mut **tx)
  .await
  .map_err(PgWorkspaceContentOperationRepository::storage)?;
  if !valid_root {
    return Err(publication_failure(WorkspaceContentErrorCode::ExtractTargetRootChanged));
  }
  Ok(())
}
