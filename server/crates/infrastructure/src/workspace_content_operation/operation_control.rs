// SPDX-License-Identifier: AGPL-3.0-or-later
//! Core operation repository, control/outbox/staging persistence, and shared publication helpers.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use async_trait::async_trait;
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Postgres, Row, Transaction};
use tracing::{error, instrument};
use uuid::Uuid;

use myoxus_application::auth::{AuthError, AuthResult};
use myoxus_application::ports::blob_service::{OperationBlobMaterialization, OperationBlobOwnership};
use myoxus_application::ports::{BlobStoragePort, BlobWriteRequest, PortError};
use myoxus_application::workspace_content_operation::move_publication::WorkspaceContentMoveRevisionManifest;
use myoxus_application::workspace_content_operation::notification::{
  WorkspaceContentNotificationIntent, WorkspaceContentNotificationOutboxPort,
};
use myoxus_application::workspace_content_operation::overview::{
  WorkspaceContentOverviewSnapshot, WorkspaceContentOverviewState, has_folder_mappings,
};
use myoxus_application::workspace_content_operation::publication::{
  WorkspaceContentCopyPublicationBatch, WorkspaceContentPublicationObject,
};
use myoxus_application::workspace_content_operation::{
  MAX_COMPENSATION_KIND_BYTES, MAX_DIAGNOSTIC_INSTANCE_ID_BYTES, MAX_EXTRACT_WORKSPACE_NAME_BYTES,
  MAX_PREVIEW_REVISION_BYTES, MAX_RECIPIENT_EVENT_KIND_BYTES, WorkspaceContentCompensationIntent,
  WorkspaceContentControlRepository, WorkspaceContentCreateResult, WorkspaceContentExecuteRequest,
  WorkspaceContentExecutionMembership, WorkspaceContentGitSyncPlan, WorkspaceContentOperationRepository,
  WorkspaceContentOperationRequest, WorkspaceContentRecipientIntent, WorkspaceContentRedirect,
  WorkspaceContentStagingManifestRepository,
};
use myoxus_domain::entities::WorkspaceRole;
use myoxus_domain::ids::{UserId, WorkspaceContentOperationId};
use myoxus_domain::workspace_content_operation::{
  RedactedWorkspaceContentError, WorkspaceContentErrorCode, WorkspaceContentIdMapping, WorkspaceContentOperationKind,
  WorkspaceContentOperationRecord, WorkspaceContentOperationStatus, WorkspaceContentResourceKind,
  WorkspaceContentResourceRef, WorkspaceContentStagingEntry, WorkspaceContentStagingStatus,
};

#[derive(Clone, Debug)]
pub struct PgWorkspaceContentOperationRepository {
  pub(super) pool: PgPool,
  pub(super) database_templates: Arc<myoxus_application::database::DatabaseStarterTemplateCatalog>,
}

impl PgWorkspaceContentOperationRepository {
  pub fn new(
    pool: PgPool,
    database_templates: Arc<myoxus_application::database::DatabaseStarterTemplateCatalog>,
  ) -> Self {
    Self {
      pool,
      database_templates,
    }
  }

  /// New or reactivated work needs live parents; completed replay needs only
  /// its retained receipt. Account deletion locks the actor before workspaces.
  #[instrument(skip_all, fields(operation_id = %record.id))]
  pub(super) async fn lock_live_parents(
    tx: &mut Transaction<'_, Postgres>,
    record: &WorkspaceContentOperationRecord,
  ) -> AuthResult<()> {
    sqlx::query("SELECT id FROM users WHERE id=$1 FOR KEY SHARE")
      .bind(record.actor_id)
      .fetch_optional(&mut **tx)
      .await
      .map_err(Self::storage)?
      .ok_or_else(|| AuthError::NotFound("user".into()))?;
    let mut ids = vec![record.source_workspace_id];
    ids.extend(record.target_workspace_id);
    ids.sort_unstable();
    ids.dedup();
    let existing: Vec<Uuid> =
      sqlx::query_scalar("SELECT id FROM workspaces WHERE id=ANY($1) ORDER BY id FOR KEY SHARE")
        .bind(&ids)
        .fetch_all(&mut **tx)
        .await
        .map_err(Self::storage)?;
    if !existing.contains(&record.source_workspace_id) {
      return Err(AuthError::NotFound(
        WorkspaceContentErrorCode::SourceWorkspaceMissing.as_str().into(),
      ));
    }
    if existing != ids {
      return Err(AuthError::NotFound(
        WorkspaceContentErrorCode::TargetWorkspaceMissing.as_str().into(),
      ));
    }
    Ok(())
  }

  pub(crate) fn storage(error: sqlx::Error) -> AuthError {
    let error_kind = sqlx_error_kind(&error);
    let database_code = error
      .as_database_error()
      .and_then(|error| error.code())
      .map(|code| code.into_owned());
    let constraint = error.as_database_error().and_then(|error| error.constraint());
    let table = error.as_database_error().and_then(|error| error.table());
    let code = match (database_code.as_deref(), constraint) {
      (Some("23503"), Some("workspace_tag_document_assignments_workspace_id_tag_id_fkey")) => {
        WorkspaceContentErrorCode::TagAssignmentConstraint
      }
      (Some("23503"), _) => WorkspaceContentErrorCode::DatabaseForeignKeyConstraint,
      (Some("23505"), _) => WorkspaceContentErrorCode::DatabaseUniqueConstraint,
      (Some("23514"), _) => WorkspaceContentErrorCode::DatabaseCheckConstraint,
      (Some("23502"), _) => WorkspaceContentErrorCode::DatabaseNotNullConstraint,
      (Some("40001"), _) => WorkspaceContentErrorCode::PublicationSerializationConflict,
      (Some("40P01"), _) => WorkspaceContentErrorCode::PublicationDeadlock,
      _ => WorkspaceContentErrorCode::DatabaseUnavailable,
    };
    error!(
      error_kind,
      database_code,
      constraint,
      table,
      cause = code.as_str(),
      "workspace_content.persistence_failed"
    );
    if !code.retryable() {
      return AuthError::InvalidInput(code.as_str().into());
    }
    AuthError::Storage(WorkspaceContentErrorCode::DatabaseUnavailable.as_str().to_string())
  }

  pub(super) fn invalid(message: &'static str) -> AuthError {
    AuthError::InvalidInput(message.to_string())
  }

  pub(super) fn validate_text(value: &str, max_bytes: usize) -> bool {
    !value.is_empty() && value.len() <= max_bytes && !value.chars().any(char::is_control)
  }

  pub(super) fn valid_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
  }

  pub(super) fn validate_record(record: &WorkspaceContentOperationRecord) -> AuthResult<()> {
    if record.id.is_nil()
      || record.idempotency_id.is_nil()
      || record.actor_id.is_nil()
      || record.source_workspace_id.is_nil()
      || record.target_workspace_id.is_some_and(|id| id.is_nil())
      || record.target_workspace_id == Some(record.source_workspace_id)
      || record.status != WorkspaceContentOperationStatus::Draft
      || !Self::valid_sha256(&record.manifest_hash)
      || record
        .preview_revision
        .as_deref()
        .is_some_and(|value| !Self::validate_text(value, MAX_PREVIEW_REVISION_BYTES))
      || record
        .diagnostic_instance_id
        .as_deref()
        .is_some_and(|value| !Self::validate_text(value, MAX_DIAGNOSTIC_INSTANCE_ID_BYTES))
      || record.error.is_some()
    {
      return Err(Self::invalid(WorkspaceContentErrorCode::RequestInvalid.as_str()));
    }
    if record.kind != WorkspaceContentOperationKind::ExtractFolder && record.target_workspace_id.is_none() {
      return Err(Self::invalid(
        WorkspaceContentErrorCode::TargetWorkspaceMissing.as_str(),
      ));
    }
    Ok(())
  }

  pub(super) async fn record_by_idempotency(
    tx: &mut Transaction<'_, Postgres>,
    idempotency_id: uuid::Uuid,
  ) -> AuthResult<Option<WorkspaceContentOperationRecord>> {
    sqlx::query(sqlx::AssertSqlSafe(format!(
      "{RECORD_SELECT} WHERE idempotency_id = $1"
    )))
    .bind(idempotency_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(Self::storage)?
    .map(|row| map_record(&row))
    .transpose()
  }

  pub(super) async fn load_record(
    tx: &mut Transaction<'_, Postgres>,
    operation_id: WorkspaceContentOperationId,
  ) -> AuthResult<WorkspaceContentOperationRecord> {
    sqlx::query(sqlx::AssertSqlSafe(format!("{RECORD_SELECT} WHERE id = $1")))
      .bind(operation_id)
      .fetch_optional(&mut **tx)
      .await
      .map_err(Self::storage)?
      .ok_or_else(|| AuthError::NotFound(WorkspaceContentErrorCode::OperationMissing.as_str().to_string()))
      .and_then(|row| map_record(&row))
  }

  pub(super) async fn operation_boundaries(
    &self,
    operation_id: WorkspaceContentOperationId,
  ) -> AuthResult<(uuid::Uuid, Option<uuid::Uuid>)> {
    sqlx::query_as("SELECT source_workspace_id, target_workspace_id FROM workspace_content_operations WHERE id = $1")
      .bind(operation_id)
      .fetch_optional(&self.pool)
      .await
      .map_err(Self::storage)?
      .ok_or_else(|| AuthError::NotFound(WorkspaceContentErrorCode::OperationMissing.as_str().to_string()))
  }

  /// Keep operation-owned references inside the persisted source/target
  /// boundary. This is pure manifest validation, not a resource lock.
  pub(super) fn resource_belongs_to_operation(
    resource: &WorkspaceContentResourceRef,
    source_workspace_id: uuid::Uuid,
    target_workspace_id: Option<uuid::Uuid>,
  ) -> bool {
    resource.workspace_id() == source_workspace_id || target_workspace_id == Some(resource.workspace_id())
  }
}

pub(super) const RECORD_SELECT: &str = r#"
  SELECT id, idempotency_id, actor_id, kind, source_workspace_id,
         target_workspace_id, status, preview_revision, manifest_hash,
         error_code, error_message, error_phase, diagnostic_instance_id, created_at,
         updated_at
  FROM workspace_content_operations
"#;

pub(super) const RECORD_COLUMNS: &str = r#"
  id, idempotency_id, actor_id, kind, source_workspace_id,
  target_workspace_id, status, preview_revision, manifest_hash,
  error_code, error_message, error_phase, diagnostic_instance_id, created_at, updated_at
"#;

pub(super) fn operation_kind(value: &str) -> AuthResult<WorkspaceContentOperationKind> {
  match value {
    "move" => Ok(WorkspaceContentOperationKind::Move),
    "copy" => Ok(WorkspaceContentOperationKind::Copy),
    "link" => Ok(WorkspaceContentOperationKind::Link),
    "extract_folder" => Ok(WorkspaceContentOperationKind::ExtractFolder),
    _ => Err(AuthError::Storage(
      WorkspaceContentErrorCode::PublicationKindInvalid.as_str().to_string(),
    )),
  }
}

pub(super) fn workspace_role(value: &str) -> AuthResult<WorkspaceRole> {
  match value {
    "Reader" => Ok(WorkspaceRole::Reader),
    "Commenter" => Ok(WorkspaceRole::Commenter),
    "Collaborator" => Ok(WorkspaceRole::Collaborator),
    "Manager" => Ok(WorkspaceRole::Manager),
    "Admin" => Ok(WorkspaceRole::Admin),
    "Owner" => Ok(WorkspaceRole::Owner),
    _ => Err(AuthError::Storage(
      WorkspaceContentErrorCode::InventoryInvalid.as_str().to_string(),
    )),
  }
}

pub(super) fn workspace_role_name(role: WorkspaceRole) -> &'static str {
  match role {
    WorkspaceRole::External => "External",
    WorkspaceRole::Reader => "Reader",
    WorkspaceRole::Commenter => "Commenter",
    WorkspaceRole::Collaborator => "Collaborator",
    WorkspaceRole::Manager => "Manager",
    WorkspaceRole::Admin => "Admin",
    WorkspaceRole::Owner => "Owner",
  }
}

pub(super) fn operation_status(value: &str) -> AuthResult<WorkspaceContentOperationStatus> {
  match value {
    "draft" => Ok(WorkspaceContentOperationStatus::Draft),
    "previewed" => Ok(WorkspaceContentOperationStatus::Previewed),
    "queued" => Ok(WorkspaceContentOperationStatus::Queued),
    "running" => Ok(WorkspaceContentOperationStatus::Running),
    "succeeded" => Ok(WorkspaceContentOperationStatus::Succeeded),
    "cancelled" => Ok(WorkspaceContentOperationStatus::Cancelled),
    "failed" => Ok(WorkspaceContentOperationStatus::Failed),
    "cleanup_required" => Ok(WorkspaceContentOperationStatus::CleanupRequired),
    _ => Err(AuthError::Storage(
      WorkspaceContentErrorCode::InventoryInvalid.as_str().to_string(),
    )),
  }
}

pub(super) fn resource_kind(value: &str) -> AuthResult<WorkspaceContentResourceKind> {
  match value {
    "document" => Ok(WorkspaceContentResourceKind::Document),
    "database" => Ok(WorkspaceContentResourceKind::Database),
    "collection" => Ok(WorkspaceContentResourceKind::Collection),
    "folder" => Ok(WorkspaceContentResourceKind::Folder),
    "tag" => Ok(WorkspaceContentResourceKind::Tag),
    "blob" => Ok(WorkspaceContentResourceKind::Blob),
    _ => Err(AuthError::Storage(
      WorkspaceContentErrorCode::InventoryInvalid.as_str().to_string(),
    )),
  }
}

pub(super) fn staging_kind(
  value: &str,
) -> AuthResult<(
  WorkspaceContentResourceKind,
  Option<myoxus_domain::workspace_content_operation::WorkspaceContentStagingKind>,
)> {
  use myoxus_domain::workspace_content_operation::WorkspaceContentStagingKind;
  if value == WorkspaceContentStagingKind::WordDocPackage.as_str() {
    return Ok((
      WorkspaceContentResourceKind::Document,
      Some(WorkspaceContentStagingKind::WordDocPackage),
    ));
  }
  Ok((resource_kind(value)?, None))
}

pub(super) fn staging_status(value: &str) -> AuthResult<WorkspaceContentStagingStatus> {
  match value {
    "staged" => Ok(WorkspaceContentStagingStatus::Staged),
    "published" => Ok(WorkspaceContentStagingStatus::Published),
    "cleanup_required" => Ok(WorkspaceContentStagingStatus::CleanupRequired),
    "deleted" => Ok(WorkspaceContentStagingStatus::Deleted),
    _ => Err(AuthError::Storage(
      WorkspaceContentErrorCode::StagingManifestInvalid.as_str().to_string(),
    )),
  }
}

pub(super) fn error_code(value: &str) -> AuthResult<WorkspaceContentErrorCode> {
  WorkspaceContentErrorCode::parse(value)
    .ok_or_else(|| AuthError::Storage(WorkspaceContentErrorCode::InventoryInvalid.as_str().to_string()))
}

pub(super) fn map_record(row: &sqlx::postgres::PgRow) -> AuthResult<WorkspaceContentOperationRecord> {
  let code: Option<String> = row.get("error_code");
  let message: Option<String> = row.get("error_message");
  let error = match (code, message) {
    (Some(code), Some(message)) => Some(
      RedactedWorkspaceContentError::new(error_code(&code)?, message)
        .map(|mut error| {
          error.phase = row.get("error_phase");
          error
        })
        .map_err(|_| AuthError::Storage(WorkspaceContentErrorCode::InventoryInvalid.as_str().to_string()))?,
    ),
    (None, None) => None,
    _ => {
      return Err(AuthError::Storage(
        WorkspaceContentErrorCode::InventoryInvalid.as_str().to_string(),
      ));
    }
  };
  Ok(WorkspaceContentOperationRecord {
    id: row.get("id"),
    idempotency_id: row.get("idempotency_id"),
    actor_id: row.get("actor_id"),
    kind: operation_kind(row.get::<String, _>("kind").as_str())?,
    source_workspace_id: row.get("source_workspace_id"),
    target_workspace_id: row.get("target_workspace_id"),
    status: operation_status(row.get::<String, _>("status").as_str())?,
    preview_revision: row.get("preview_revision"),
    manifest_hash: row.get("manifest_hash"),
    error,
    diagnostic_instance_id: row.get("diagnostic_instance_id"),
    created_at: row.get("created_at"),
    updated_at: row.get("updated_at"),
  })
}

pub(super) fn immutable_replay_matches(
  existing: &WorkspaceContentOperationRecord,
  requested: &WorkspaceContentOperationRecord,
) -> bool {
  existing.actor_id == requested.actor_id
    && existing.kind == requested.kind
    && existing.source_workspace_id == requested.source_workspace_id
    && existing.target_workspace_id == requested.target_workspace_id
    && existing.preview_revision == requested.preview_revision
    && existing.manifest_hash.eq_ignore_ascii_case(&requested.manifest_hash)
}

pub(super) fn make_resource(
  workspace_id: uuid::Uuid,
  kind: String,
  resource_id: String,
) -> AuthResult<WorkspaceContentResourceRef> {
  WorkspaceContentResourceRef::new(workspace_id, resource_kind(&kind)?, resource_id)
    .map_err(|_| AuthError::Storage(WorkspaceContentErrorCode::MappingPlanInvalid.as_str().to_string()))
}

#[async_trait]
impl WorkspaceContentOperationRepository for PgWorkspaceContentOperationRepository {
  async fn pending_git_operation_ids(&self, workspace_id: Uuid, actor_id: UserId) -> AuthResult<Vec<Uuid>> {
    sqlx::query_scalar(
      "SELECT o.id FROM workspace_content_extract_targets e
      JOIN workspace_content_operations o ON o.id=COALESCE(e.git_sync_undo_operation_id,e.operation_id)
      WHERE e.git_sync_pending AND o.status='succeeded' AND o.actor_id=$2
        AND (e.source_workspace_id=$1 OR e.target_workspace_id=$1) ORDER BY o.created_at,o.id LIMIT 32",
    )
    .bind(workspace_id)
    .bind(actor_id)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::storage)
  }
  #[instrument(skip(self, record), fields(operation_id = %record.id, actor_id = %record.actor_id))]
  async fn create_or_get(&self, record: WorkspaceContentOperationRecord) -> AuthResult<WorkspaceContentCreateResult> {
    Self::validate_record(&record)?;
    let mut tx = self.pool.begin().await.map_err(Self::storage)?;
    if let Some(existing) = Self::record_by_idempotency(&mut tx, record.idempotency_id).await? {
      if !immutable_replay_matches(&existing, &record) {
        return Err(Self::invalid(WorkspaceContentErrorCode::RequestInvalid.as_str()));
      }
      tx.commit().await.map_err(Self::storage)?;
      return Ok(WorkspaceContentCreateResult {
        record: existing,
        created: false,
      });
    }
    Self::lock_live_parents(&mut tx, &record).await?;
    let mut workspace_ids = vec![record.source_workspace_id];
    workspace_ids.extend(record.target_workspace_id);
    let profiles: Vec<Uuid> =
      sqlx::query_scalar("SELECT id FROM git_sync_profiles WHERE workspace_id = ANY($1) ORDER BY id FOR UPDATE")
        .bind(&workspace_ids)
        .fetch_all(&mut *tx)
        .await
        .map_err(Self::storage)?;
    let rotating: bool = sqlx::query_scalar(
      "SELECT EXISTS(SELECT 1 FROM git_sync_profiles p
       JOIN git_sync_credentials c ON c.id = p.credential_id
       JOIN git_token_rotation r ON r.profile_id = c.profile_id
       WHERE p.id = ANY($1) AND r.state = 'Rotating')",
    )
    .bind(&profiles)
    .fetch_one(&mut *tx)
    .await
    .map_err(Self::storage)?;
    if rotating {
      return Err(AuthError::InvalidInput(
        "workspace has an admitted Git-Sync token rotation".into(),
      ));
    }
    let inserted = sqlx::query(
      r#"
      INSERT INTO workspace_content_operations (
        id, idempotency_id, actor_id, kind, source_workspace_id,
        target_workspace_id, status, preview_revision, manifest_hash,
        diagnostic_instance_id, created_at, updated_at
      ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)
      ON CONFLICT DO NOTHING
      "#,
    )
    .bind(record.id)
    .bind(record.idempotency_id)
    .bind(record.actor_id)
    .bind(record.kind.as_str())
    .bind(record.source_workspace_id)
    .bind(record.target_workspace_id)
    .bind(record.status.as_str())
    .bind(&record.preview_revision)
    .bind(&record.manifest_hash)
    .bind(&record.diagnostic_instance_id)
    .bind(record.created_at)
    .bind(record.updated_at)
    .execute(&mut *tx)
    .await
    .map_err(Self::storage)?
    .rows_affected()
      == 1;

    let durable = if inserted {
      Self::load_record(&mut tx, record.id).await?
    } else {
      let existing = Self::record_by_idempotency(&mut tx, record.idempotency_id)
        .await?
        .ok_or_else(|| Self::invalid(WorkspaceContentErrorCode::RequestInvalid.as_str()))?;
      if !immutable_replay_matches(&existing, &record) {
        return Err(Self::invalid(WorkspaceContentErrorCode::RequestInvalid.as_str()));
      }
      existing
    };
    tx.commit().await.map_err(Self::storage)?;
    Ok(WorkspaceContentCreateResult {
      record: durable,
      created: inserted,
    })
  }

  #[instrument(skip(self), fields(operation_id = %operation_id))]
  async fn get(
    &self,
    operation_id: WorkspaceContentOperationId,
  ) -> AuthResult<Option<WorkspaceContentOperationRecord>> {
    sqlx::query(sqlx::AssertSqlSafe(format!("{RECORD_SELECT} WHERE id = $1")))
      .bind(operation_id)
      .fetch_optional(&self.pool)
      .await
      .map_err(Self::storage)?
      .map(|row| map_record(&row))
      .transpose()
  }

  #[instrument(skip(self, error), fields(operation_id = %operation_id, expected = expected.as_str(), next = next.as_str()))]
  async fn transition(
    &self,
    operation_id: WorkspaceContentOperationId,
    expected: WorkspaceContentOperationStatus,
    next: WorkspaceContentOperationStatus,
    error: Option<RedactedWorkspaceContentError>,
    diagnostic_instance_id: Option<&str>,
  ) -> AuthResult<WorkspaceContentOperationRecord> {
    if !expected.can_transition_to(next) {
      return Err(Self::invalid(
        WorkspaceContentErrorCode::PublicationStateInvalid.as_str(),
      ));
    }
    let failure_state = matches!(
      next,
      WorkspaceContentOperationStatus::Failed | WorkspaceContentOperationStatus::CleanupRequired
    ) || (expected == WorkspaceContentOperationStatus::Running
      && next == WorkspaceContentOperationStatus::Running);
    if failure_state != error.is_some()
      || diagnostic_instance_id.is_some_and(|value| !Self::validate_text(value, MAX_DIAGNOSTIC_INSTANCE_ID_BYTES))
    {
      return Err(Self::invalid(
        WorkspaceContentErrorCode::PublicationStateInvalid.as_str(),
      ));
    }
    let (error_code, error_message) = error
      .as_ref()
      .map(|error| (Some(error.code.as_str()), Some(error.message())))
      .unwrap_or((None, None));
    let mut tx = self.pool.begin().await.map_err(Self::storage)?;
    if expected == WorkspaceContentOperationStatus::Failed && next == WorkspaceContentOperationStatus::Queued {
      let current = Self::load_record(&mut tx, operation_id).await?;
      if current.status == expected {
        Self::lock_live_parents(&mut tx, &current).await?;
      }
    }
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
      r#"
      UPDATE workspace_content_operations
      SET status = $3, error_code = $4, error_message = $5,
          diagnostic_instance_id = $6, error_phase = $7, updated_at = now()
      WHERE id = $1 AND status = $2
      RETURNING {}
      "#,
      RECORD_COLUMNS
    )))
    .bind(operation_id)
    .bind(expected.as_str())
    .bind(next.as_str())
    .bind(error_code)
    .bind(error_message)
    .bind(diagnostic_instance_id)
    .bind(error.as_ref().and_then(|error| error.phase.as_deref()))
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::storage)?;
    tx.commit().await.map_err(Self::storage)?;
    match row {
      Some(row) => map_record(&row),
      None if self.get(operation_id).await?.is_none() => Err(AuthError::NotFound(
        WorkspaceContentErrorCode::OperationMissing.as_str().to_string(),
      )),
      None => Err(publication_failure(
        WorkspaceContentErrorCode::PublicationTerminalConflict,
      )),
    }
  }

  #[instrument(skip(self, redirect), fields(operation_id = %redirect.operation_id))]
  async fn insert_redirect(&self, redirect: WorkspaceContentRedirect) -> AuthResult<bool> {
    let (source_workspace_id, target_workspace_id) = self.operation_boundaries(redirect.operation_id).await?;
    if redirect.source.kind() != redirect.target.kind()
      || redirect.source.workspace_id() != source_workspace_id
      || target_workspace_id != Some(redirect.target.workspace_id())
    {
      return Err(Self::invalid(WorkspaceContentErrorCode::MappingPlanInvalid.as_str()));
    }
    let inserted = sqlx::query(
      r#"
      INSERT INTO workspace_content_operation_redirects (
        operation_id, source_workspace_id, source_kind, source_id,
        target_workspace_id, target_kind, target_id
      ) VALUES ($1, $2, $3, $4, $5, $6, $7)
      ON CONFLICT DO NOTHING
      "#,
    )
    .bind(redirect.operation_id)
    .bind(redirect.source.workspace_id())
    .bind(redirect.source.kind().as_str())
    .bind(redirect.source.resource_id())
    .bind(redirect.target.workspace_id())
    .bind(redirect.target.kind().as_str())
    .bind(redirect.target.resource_id())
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
        SELECT 1 FROM workspace_content_operation_redirects
        WHERE operation_id = $1 AND source_workspace_id = $2
          AND source_kind = $3 AND source_id = $4
          AND target_workspace_id = $5 AND target_kind = $6 AND target_id = $7
      )
      "#,
    )
    .bind(redirect.operation_id)
    .bind(redirect.source.workspace_id())
    .bind(redirect.source.kind().as_str())
    .bind(redirect.source.resource_id())
    .bind(redirect.target.workspace_id())
    .bind(redirect.target.kind().as_str())
    .bind(redirect.target.resource_id())
    .fetch_one(&self.pool)
    .await
    .map_err(Self::storage)?;
    if exact {
      Ok(false)
    } else {
      Err(Self::invalid(WorkspaceContentErrorCode::MappingPlanInvalid.as_str()))
    }
  }

  #[instrument(skip(self))]
  async fn list_reconcilable_operation_ids(&self, limit: usize) -> AuthResult<Vec<WorkspaceContentOperationId>> {
    if limit == 0 || limit > 1_000 {
      return Err(Self::invalid(WorkspaceContentErrorCode::RequestInvalid.as_str()));
    }

    sqlx::query_scalar(
      r#"
      SELECT operation_row.id
      FROM workspace_content_operations operation_row
       WHERE operation_row.status IN ('queued', 'running')
          OR (operation_row.status = 'succeeded' AND EXISTS (
            SELECT 1 FROM workspace_content_extract_targets extract
            WHERE COALESCE(extract.git_sync_undo_operation_id,extract.operation_id) = operation_row.id AND extract.git_sync_pending
              AND NOT extract.git_sync_retry_exhausted
              AND (extract.git_sync_undo_operation_id IS NOT NULL OR extract.git_sync_plan->>'choice'<>'disconnect' OR EXISTS(
                SELECT 1 FROM git_sync_runs r JOIN git_sync_profiles p ON p.id=r.profile_id
                WHERE p.id::text=extract.git_sync_plan->>'sourceProfileId' AND p.enabled AND p.sync_direction<>'GitToMyoxus'
                  AND r.status='Completed' AND NOT r.reconciliation_required AND r.finished_at>=extract.published_at
                  AND r.direction IN ('MyoxusToGit','Bidirectional')))
          ))
      ORDER BY operation_row.updated_at, operation_row.id
      LIMIT $1
      "#,
    )
    .bind(i64::try_from(limit).map_err(|_| Self::invalid(WorkspaceContentErrorCode::RequestInvalid.as_str()))?)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::storage)
  }

  async fn has_reconcilable_git_work(&self, operation_id: WorkspaceContentOperationId) -> AuthResult<bool> {
    sqlx::query_scalar(
      "SELECT EXISTS (
      SELECT 1 FROM workspace_content_extract_targets extract
      JOIN workspace_content_operations operation_row ON operation_row.id = COALESCE(extract.git_sync_undo_operation_id,extract.operation_id)
      WHERE operation_row.id = $1 AND operation_row.status = 'succeeded'
        AND extract.git_sync_pending AND NOT extract.git_sync_retry_exhausted
        AND (extract.git_sync_undo_operation_id IS NOT NULL OR extract.git_sync_plan->>'choice'<>'disconnect' OR EXISTS(
          SELECT 1 FROM git_sync_runs r JOIN git_sync_profiles p ON p.id=r.profile_id
          WHERE p.id::text=extract.git_sync_plan->>'sourceProfileId' AND p.enabled AND p.sync_direction<>'GitToMyoxus'
            AND r.status='Completed' AND NOT r.reconciliation_required AND r.finished_at>=extract.published_at
            AND r.direction IN ('MyoxusToGit','Bidirectional')))
    )",
    )
    .bind(operation_id)
    .fetch_one(&self.pool)
    .await
    .map_err(Self::storage)
  }

  async fn git_work_status(
    &self,
    operation_id: WorkspaceContentOperationId,
  ) -> AuthResult<Option<myoxus_application::workspace_content_operation::WorkspaceContentGitSyncPending>> {
    sqlx::query("SELECT git_sync_pending, git_sync_error_code, git_sync_retry_exhausted,
      jsonb_build_object('choice',plan->'choice','isUndo',COALESCE(plan->'undo','null'::jsonb)<>'null'::jsonb,
        'repository',plan->'repository','branch',plan->'branch','sourceProfileId',plan->'sourceProfileId',
        'newRoot',plan->'targetRoot','ownManifest',plan->'targetManifest','intendedEnabled',plan->'intendedEnabled') AS summary
      FROM (SELECT e.*,COALESCE(git_sync_undo_plan,git_sync_plan) AS plan FROM workspace_content_extract_targets e
        WHERE COALESCE(git_sync_undo_operation_id,operation_id) = $1 AND git_sync_plan IS NOT NULL AND published_at IS NOT NULL) e")
      .bind(operation_id).fetch_optional(&self.pool).await.map_err(Self::storage)?
      .map(|row| {
        let code: Option<String> = row.get("git_sync_error_code");
        Ok(myoxus_application::workspace_content_operation::WorkspaceContentGitSyncPending {
          summary: serde_json::from_value(row.get("summary")).map_err(|_|Self::invalid(WorkspaceContentErrorCode::InventoryInvalid.as_str()))?,
          pending: row.get("git_sync_pending"),
          error_code: code.map(|code| WorkspaceContentErrorCode::parse(&code).ok_or_else(|| Self::invalid(WorkspaceContentErrorCode::InventoryInvalid.as_str()))).transpose()?,
          retry_exhausted: row.get("git_sync_retry_exhausted"),
        })
      }).transpose()
  }

  async fn record_git_failure(
    &self,
    operation_id: WorkspaceContentOperationId,
    code: WorkspaceContentErrorCode,
    exhausted: bool,
  ) -> AuthResult<()> {
    sqlx::query(
      "UPDATE workspace_content_extract_targets SET git_sync_error_code = $2,
      git_sync_retry_exhausted = git_sync_retry_exhausted OR $3
       WHERE COALESCE(git_sync_undo_operation_id,operation_id) = $1 AND git_sync_pending AND published_at IS NOT NULL",
    )
    .bind(operation_id)
    .bind(code.as_str())
    .bind(exhausted)
    .execute(&self.pool)
    .await
    .map_err(Self::storage)?;
    Ok(())
  }

  async fn retry_git_work(&self, operation_id: WorkspaceContentOperationId, actor_id: UserId) -> AuthResult<()> {
    let changed = sqlx::query(
      "UPDATE workspace_content_extract_targets e SET git_sync_error_code =
      CASE WHEN e.git_sync_undo_operation_id IS NULL AND e.git_sync_plan->>'choice'='disconnect' THEN 'XWS_GIT_SYNC_OUTBOUND_CLEANUP_PENDING' ELSE NULL END,
      git_sync_retry_exhausted = false FROM workspace_content_operations o
      WHERE COALESCE(e.git_sync_undo_operation_id,e.operation_id) = $1 AND o.id = $1 AND o.actor_id = $2
        AND o.status = 'succeeded' AND e.git_sync_pending AND e.published_at IS NOT NULL",
    )
    .bind(operation_id)
    .bind(actor_id)
    .execute(&self.pool)
    .await
    .map_err(Self::storage)?
    .rows_affected();
    if changed != 1 {
      return Err(Self::invalid(WorkspaceContentErrorCode::OperationStateInvalid.as_str()));
    }
    Ok(())
  }

  #[instrument(skip(self, intent), fields(operation_id = %intent.operation_id, recipient_id = %intent.recipient_id))]
  async fn enqueue_recipient(&self, intent: WorkspaceContentRecipientIntent) -> AuthResult<bool> {
    let mut canonical_kinds = intent.visible_resource_kinds.clone();
    canonical_kinds.sort();
    canonical_kinds.dedup();
    let mut visible_resource_kinds = intent
      .visible_resource_kinds
      .iter()
      .map(|kind| kind.as_str())
      .collect::<Vec<_>>();
    visible_resource_kinds.sort_unstable();
    visible_resource_kinds.dedup();
    if intent.operation_id.is_nil()
      || intent.recipient_id.is_nil()
      || intent.source_workspace_id.is_nil()
      || intent.actor_id.is_nil()
      || intent.resource_count < 0
      || !Self::validate_text(&intent.source_workspace_name, MAX_EXTRACT_WORKSPACE_NAME_BYTES)
      || canonical_kinds != intent.visible_resource_kinds
      || (intent.resource_count == 0) != visible_resource_kinds.is_empty()
      || !Self::validate_text(&intent.event_kind, MAX_RECIPIENT_EVENT_KIND_BYTES)
      || !Self::validate_text(&intent.recipient_snapshot_revision, MAX_PREVIEW_REVISION_BYTES)
    {
      return Err(Self::invalid(
        WorkspaceContentErrorCode::RecipientBindingInvalid.as_str(),
      ));
    }
    let inserted = sqlx::query(
      r#"
      INSERT INTO workspace_content_operation_recipient_outbox (
        operation_id, recipient_id, event_kind, resource_count,
        visible_resource_kinds, recipient_snapshot_revision,
        source_workspace_id, source_workspace_name, actor_id, published_at
      )
      SELECT $1, $2, $3, $4, $5, $6, $7, $8, $9, now()
      FROM workspace_content_operations operation_row
      WHERE operation_row.id = $1
        AND operation_row.source_workspace_id = $7
        AND operation_row.actor_id = $9
      ON CONFLICT DO NOTHING
      "#,
    )
    .bind(intent.operation_id)
    .bind(intent.recipient_id)
    .bind(&intent.event_kind)
    .bind(intent.resource_count)
    .bind(&visible_resource_kinds)
    .bind(&intent.recipient_snapshot_revision)
    .bind(intent.source_workspace_id)
    .bind(&intent.source_workspace_name)
    .bind(intent.actor_id)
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
        SELECT 1 FROM workspace_content_operation_recipient_outbox
        WHERE operation_id = $1 AND recipient_id = $2 AND event_kind = $3
          AND resource_count = $4 AND visible_resource_kinds = $5
          AND recipient_snapshot_revision = $6
          AND source_workspace_id = $7 AND source_workspace_name = $8
          AND actor_id = $9
      )
      "#,
    )
    .bind(intent.operation_id)
    .bind(intent.recipient_id)
    .bind(&intent.event_kind)
    .bind(intent.resource_count)
    .bind(&visible_resource_kinds)
    .bind(&intent.recipient_snapshot_revision)
    .bind(intent.source_workspace_id)
    .bind(&intent.source_workspace_name)
    .bind(intent.actor_id)
    .fetch_one(&self.pool)
    .await
    .map_err(Self::storage)?;
    if exact {
      Ok(false)
    } else {
      Err(Self::invalid(
        WorkspaceContentErrorCode::RecipientBindingInvalid.as_str(),
      ))
    }
  }

  #[instrument(skip(self, intent), fields(operation_id = %intent.operation_id, sequence = intent.sequence))]
  async fn append_compensation(&self, intent: WorkspaceContentCompensationIntent) -> AuthResult<bool> {
    let (source_workspace_id, target_workspace_id) = self.operation_boundaries(intent.operation_id).await?;
    if intent.operation_id.is_nil()
      || intent.sequence < 0
      || !Self::validate_text(&intent.kind, MAX_COMPENSATION_KIND_BYTES)
      || !Self::resource_belongs_to_operation(&intent.target, source_workspace_id, target_workspace_id)
    {
      return Err(Self::invalid(
        WorkspaceContentErrorCode::StagingManifestInvalid.as_str(),
      ));
    }
    let target_kind_str = intent.effective_target_kind().as_str();
    let inserted = sqlx::query(
      r#"
      INSERT INTO workspace_content_operation_compensations (
        operation_id, sequence, kind, target_workspace_id, target_kind, target_id
      ) VALUES ($1, $2, $3, $4, $5, $6)
      ON CONFLICT DO NOTHING
      "#,
    )
    .bind(intent.operation_id)
    .bind(intent.sequence)
    .bind(&intent.kind)
    .bind(intent.target.workspace_id())
    .bind(target_kind_str)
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
        SELECT 1 FROM workspace_content_operation_compensations
        WHERE operation_id = $1 AND sequence = $2 AND kind = $3
          AND target_workspace_id = $4 AND target_kind = $5 AND target_id = $6
      )
      "#,
    )
    .bind(intent.operation_id)
    .bind(intent.sequence)
    .bind(&intent.kind)
    .bind(intent.target.workspace_id())
    .bind(target_kind_str)
    .bind(intent.target.resource_id())
    .fetch_one(&self.pool)
    .await
    .map_err(Self::storage)?;
    if exact {
      Ok(false)
    } else {
      Err(Self::invalid(WorkspaceContentErrorCode::StagingReplayConflict.as_str()))
    }
  }
}

#[async_trait]
impl WorkspaceContentControlRepository for PgWorkspaceContentOperationRepository {
  async fn store_git_undo_plan(
    &self,
    operation_id: Uuid,
    plan: Option<&WorkspaceContentGitSyncPlan>,
  ) -> AuthResult<()> {
    let plan = plan
      .map(serde_json::to_value)
      .transpose()
      .map_err(|_| Self::invalid(WorkspaceContentErrorCode::EncodingFailed.as_str()))?;
    let changed = sqlx::query(
      "UPDATE workspace_content_operation_requests SET git_sync_undo_plan=$2
      WHERE operation_id=$1 AND (git_sync_undo_plan IS NULL OR git_sync_undo_plan IS NOT DISTINCT FROM $2)",
    )
    .bind(operation_id)
    .bind(plan)
    .execute(&self.pool)
    .await
    .map_err(Self::storage)?
    .rows_affected();
    if changed != 1 {
      return Err(Self::invalid(WorkspaceContentErrorCode::PreflightStale.as_str()));
    }
    Ok(())
  }
  #[instrument(skip(self, request), fields(operation_id = %operation_id))]
  async fn store_request(
    &self,
    operation_id: WorkspaceContentOperationId,
    request: &WorkspaceContentOperationRequest,
    origin_operation_id: Option<WorkspaceContentOperationId>,
  ) -> AuthResult<()> {
    let value =
      serde_json::to_value(request).map_err(|_| Self::invalid(WorkspaceContentErrorCode::EncodingFailed.as_str()))?;
    let mut tx = self.pool.begin().await.map_err(Self::storage)?;
    let operation = Self::load_record(&mut tx, operation_id).await?;
    if operation.kind != request.kind
      || operation.source_workspace_id != request.source_workspace_id
      || (operation.kind != WorkspaceContentOperationKind::ExtractFolder
        && operation.target_workspace_id != Some(request.target_workspace_id))
      || origin_operation_id == Some(operation_id)
    {
      return Err(Self::invalid(WorkspaceContentErrorCode::MappingPlanInvalid.as_str()));
    }
    let inserted = sqlx::query(
      "INSERT INTO workspace_content_operation_requests
         (operation_id, request, origin_operation_id)
       VALUES ($1, $2, $3)
       ON CONFLICT DO NOTHING",
    )
    .bind(operation_id)
    .bind(&value)
    .bind(origin_operation_id)
    .execute(&mut *tx)
    .await
    .map_err(Self::storage)?
    .rows_affected()
      == 1;
    if !inserted {
      let row = sqlx::query(
        "SELECT request, origin_operation_id
           FROM workspace_content_operation_requests
          WHERE operation_id = $1",
      )
      .bind(operation_id)
      .fetch_one(&mut *tx)
      .await
      .map_err(Self::storage)?;
      if row.get::<serde_json::Value, _>("request") != value
        || row.get::<Option<Uuid>, _>("origin_operation_id") != origin_operation_id
      {
        return Err(Self::invalid(WorkspaceContentErrorCode::RequestInvalid.as_str()));
      }
    }
    tx.commit().await.map_err(Self::storage)
  }

  async fn load_request(
    &self,
    operation_id: WorkspaceContentOperationId,
  ) -> AuthResult<Option<(WorkspaceContentOperationRequest, Option<WorkspaceContentOperationId>)>> {
    sqlx::query(
      "SELECT request, origin_operation_id
         FROM workspace_content_operation_requests
        WHERE operation_id = $1",
    )
    .bind(operation_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::storage)?
    .map(|row| {
      let request = serde_json::from_value(row.get("request"))
        .map_err(|_| AuthError::Storage(WorkspaceContentErrorCode::RequestInvalid.as_str().to_string()))?;
      Ok((request, row.get("origin_operation_id")))
    })
    .transpose()
  }

  #[instrument(skip(self, request), fields(operation_id = %request.operation_id, actor_id = %request.actor_id))]
  async fn queue_previewed(
    &self,
    request: &WorkspaceContentExecuteRequest,
  ) -> AuthResult<WorkspaceContentOperationRecord> {
    if request.operation_id.is_nil()
      || request.actor_id.is_nil()
      || !Self::validate_text(&request.revision, MAX_PREVIEW_REVISION_BYTES)
    {
      return Err(Self::invalid(WorkspaceContentErrorCode::RequestInvalid.as_str()));
    }
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
      "UPDATE workspace_content_operations
          SET status = 'queued', updated_at = now()
        WHERE id = $1 AND actor_id = $2 AND status = 'previewed'
          AND preview_revision = $3
        RETURNING {RECORD_COLUMNS}"
    )))
    .bind(request.operation_id)
    .bind(request.actor_id)
    .bind(&request.revision)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::storage)?;
    match row {
      Some(row) => map_record(&row),
      None => Err(AuthError::NotFound(
        WorkspaceContentErrorCode::OperationMissing.as_str().to_string(),
      )),
    }
  }

  async fn store_execution_memberships(
    &self,
    operation_id: WorkspaceContentOperationId,
    memberships: &[WorkspaceContentExecutionMembership],
  ) -> AuthResult<()> {
    let mut canonical = memberships.to_vec();
    canonical.sort_by_key(|membership| membership.user_id);
    canonical.dedup_by_key(|membership| membership.user_id);
    if canonical != memberships
      || canonical
        .iter()
        .any(|membership| membership.user_id.is_nil() || membership.role == WorkspaceRole::Owner)
    {
      return Err(Self::invalid(WorkspaceContentErrorCode::InventoryInvalid.as_str()));
    }
    let value = serde_json::to_value(&canonical)
      .map_err(|_| Self::invalid(WorkspaceContentErrorCode::EncodingFailed.as_str()))?;
    let affected = sqlx::query(
      "UPDATE workspace_content_operation_requests request_row
          SET execution_memberships = $2
         FROM workspace_content_operations operation_row
        WHERE request_row.operation_id = $1
          AND operation_row.id = request_row.operation_id
          AND operation_row.status = 'previewed'
          AND (
            request_row.execution_memberships = '[]'::jsonb
            OR request_row.execution_memberships = $2
          )",
    )
    .bind(operation_id)
    .bind(value)
    .execute(&self.pool)
    .await
    .map_err(Self::storage)?
    .rows_affected();
    if affected == 1 {
      Ok(())
    } else {
      Err(publication_failure(
        WorkspaceContentErrorCode::WorkspaceContentTargetMembershipChanged,
      ))
    }
  }

  #[instrument(skip(self), fields(operation_id = %operation_id, actor_id = %actor_id))]
  async fn cancel_unpublished(
    &self,
    operation_id: WorkspaceContentOperationId,
    actor_id: UserId,
  ) -> AuthResult<WorkspaceContentOperationRecord> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
      "UPDATE workspace_content_operations operation_row
          SET status = 'cancelled', error_code = NULL, error_message = NULL, error_phase = NULL,
              diagnostic_instance_id = NULL, updated_at = now()
        WHERE operation_row.id = $1 AND operation_row.actor_id = $2
          AND operation_row.status IN ('draft', 'previewed', 'queued', 'running')
          AND NOT EXISTS (SELECT 1 FROM workspace_content_publications published WHERE published.operation_id = operation_row.id)
        RETURNING {RECORD_COLUMNS}"
    )))
    .bind(operation_id)
    .bind(actor_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::storage)?;
    match row {
      Some(row) => map_record(&row),
      None => Err(AuthError::NotFound(
        WorkspaceContentErrorCode::OperationMissing.as_str().to_string(),
      )),
    }
  }

  async fn cancelled_private_blob_targets(
    &self,
    operation_id: WorkspaceContentOperationId,
  ) -> AuthResult<Vec<WorkspaceContentResourceRef>> {
    let mut tx = self.pool.begin().await.map_err(Self::storage)?;
    let operation = Self::load_record(&mut tx, operation_id).await?;
    if operation.status != WorkspaceContentOperationStatus::Cancelled
      && !(operation.status == WorkspaceContentOperationStatus::CleanupRequired
        && operation
          .error
          .as_ref()
          .is_some_and(RedactedWorkspaceContentError::is_cancellation_cleanup))
    {
      return Err(Self::invalid(
        WorkspaceContentErrorCode::PublicationStateInvalid.as_str(),
      ));
    }
    // Keep blob cancellation targets strictly `blob`-typed so `word-doc-packages/*`
    // are never routed through blob cleanup; sweep WordDocPackage intents separately
    // via `cleanup_operation_word_doc_package_in_tx`.
    let rows = sqlx::query(
      "SELECT target_workspace_id, target_id FROM workspace_content_operation_compensations intent
       WHERE operation_id=$1 AND kind='delete_operation_blob' AND target_kind='blob'
         AND NOT EXISTS(SELECT 1 FROM blobs WHERE workspace_id=intent.target_workspace_id AND key=intent.target_id AND deleted_at IS NULL)
         AND NOT EXISTS(SELECT 1 FROM workspace_content_publications WHERE operation_id=$1 AND kind<>'link')
       ORDER BY sequence")
      .bind(operation_id).fetch_all(&mut *tx).await.map_err(Self::storage)?;
    let targets = rows
      .into_iter()
      .map(|row| make_resource(row.get("target_workspace_id"), "blob".into(), row.get("target_id")))
      .collect::<AuthResult<Vec<_>>>()?;
    tx.commit().await.map_err(Self::storage)?;
    Ok(targets)
  }

  async fn retry_failed(
    &self,
    operation_id: WorkspaceContentOperationId,
    actor_id: UserId,
    revision: &str,
  ) -> AuthResult<WorkspaceContentOperationRecord> {
    let mut tx = self.pool.begin().await.map_err(Self::storage)?;
    let current = Self::load_record(&mut tx, operation_id).await?;
    if current.actor_id != actor_id
      || current.status != WorkspaceContentOperationStatus::Failed
      || current.preview_revision.as_deref() != Some(revision)
    {
      return Err(AuthError::NotFound(
        WorkspaceContentErrorCode::OperationMissing.as_str().into(),
      ));
    }
    Self::lock_live_parents(&mut tx, &current).await?;
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
      "UPDATE workspace_content_operations
          SET status = 'queued', error_code = NULL, error_message = NULL, error_phase = NULL,
              diagnostic_instance_id = NULL, updated_at = now()
        WHERE id = $1 AND actor_id = $2 AND status = 'failed'
          AND preview_revision = $3
        RETURNING {RECORD_COLUMNS}"
    )))
    .bind(operation_id)
    .bind(actor_id)
    .bind(revision)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::storage)?;
    tx.commit().await.map_err(Self::storage)?;
    row
      .map(|row| map_record(&row))
      .transpose()?
      .ok_or_else(|| AuthError::NotFound(WorkspaceContentErrorCode::OperationMissing.as_str().to_string()))
  }

  async fn mark_cancel_cleanup_required(
    &self,
    operation_id: WorkspaceContentOperationId,
  ) -> AuthResult<WorkspaceContentOperationRecord> {
    let error = RedactedWorkspaceContentError::new(
      WorkspaceContentErrorCode::CancellationCleanupRequired,
      "The cancelled operation still requires cleanup of unpublished staging.",
    )
    .map_err(|_| Self::invalid(WorkspaceContentErrorCode::RequestInvalid.as_str()))?
    .with_phase("compensation");
    self
      .transition(
        operation_id,
        WorkspaceContentOperationStatus::Cancelled,
        WorkspaceContentOperationStatus::CleanupRequired,
        Some(error),
        None,
      )
      .await
  }

  async fn complete_cancel_cleanup(
    &self,
    operation_id: WorkspaceContentOperationId,
  ) -> AuthResult<WorkspaceContentOperationRecord> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
      "UPDATE workspace_content_operations
          SET status = 'cancelled', error_code = NULL, error_message = NULL, error_phase = NULL,
              diagnostic_instance_id = NULL, updated_at = now()
        WHERE id = $1 AND status = 'cleanup_required'
          AND (error_code = 'XWS_CANCELLATION_CLEANUP_REQUIRED' OR (error_code = 'XWS_WORKER_EXECUTION_FAILED' AND error_message = 'workspace content cancellation cleanup requires retry'))
        RETURNING {RECORD_COLUMNS}"
    )))
    .bind(operation_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::storage)?;
    row
      .map(|row| map_record(&row))
      .transpose()?
      .ok_or_else(|| Self::invalid(WorkspaceContentErrorCode::PublicationStateInvalid.as_str()))
  }

  async fn mark_staging_deleted(&self, operation_id: WorkspaceContentOperationId) -> AuthResult<()> {
    let mut tx = self.pool.begin().await.map_err(Self::storage)?;
    let status: String = sqlx::query_scalar("SELECT status FROM workspace_content_operations WHERE id = $1 FOR UPDATE")
      .bind(operation_id)
      .fetch_optional(&mut *tx)
      .await
      .map_err(Self::storage)?
      .ok_or_else(|| AuthError::NotFound(WorkspaceContentErrorCode::OperationMissing.as_str().to_string()))?;
    if !matches!(status.as_str(), "cancelled" | "cleanup_required") {
      return Err(Self::invalid(
        WorkspaceContentErrorCode::PublicationStateInvalid.as_str(),
      ));
    }
    sqlx::query(
      "UPDATE workspace_content_operation_staging
          SET publication_status = 'deleted', updated_at = now()
        WHERE operation_id = $1 AND publication_status <> 'published'",
    )
    .bind(operation_id)
    .execute(&mut *tx)
    .await
    .map_err(Self::storage)?;
    tx.commit().await.map_err(Self::storage)
  }

  async fn resume_cleanup_required(
    &self,
    operation_id: WorkspaceContentOperationId,
  ) -> AuthResult<WorkspaceContentOperationRecord> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
      "UPDATE workspace_content_operations
          SET status = CASE WHEN kind = 'extract_folder' THEN status ELSE 'running' END,
              error_phase = CASE WHEN kind = 'extract_folder' THEN error_phase ELSE NULL END,
              error_code = CASE WHEN kind = 'extract_folder' THEN error_code ELSE NULL END,
              error_message = CASE WHEN kind = 'extract_folder' THEN error_message ELSE NULL END,
              diagnostic_instance_id = NULL, updated_at = now()
        WHERE id = $1 AND status = 'cleanup_required'
          AND NOT (error_code = 'XWS_CANCELLATION_CLEANUP_REQUIRED' OR (error_code = 'XWS_WORKER_EXECUTION_FAILED' AND error_message = 'workspace content cancellation cleanup requires retry'))
        RETURNING {RECORD_COLUMNS}"
    )))
    .bind(operation_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::storage)?;
    row
      .map(|row| map_record(&row))
      .transpose()?
      .ok_or_else(|| Self::invalid(WorkspaceContentErrorCode::PublicationStateInvalid.as_str()))
  }
}

#[async_trait]
impl WorkspaceContentNotificationOutboxPort for PgWorkspaceContentOperationRepository {
  #[instrument(skip(self))]
  async fn claim(&self, limit: usize) -> AuthResult<Vec<WorkspaceContentNotificationIntent>> {
    if limit == 0 || limit > 100 {
      return Err(Self::invalid(WorkspaceContentErrorCode::RequestInvalid.as_str()));
    }
    let rows = sqlx::query(
      r#"
      WITH candidates AS (
        SELECT id
          FROM workspace_content_operation_recipient_outbox
         WHERE (
           status IN ('pending', 'failed')
           OR (status = 'processing' AND lease_expires_at < now())
         )
           AND attempt_count < 10
         ORDER BY created_at, id
         LIMIT $1
         FOR UPDATE SKIP LOCKED
      )
      UPDATE workspace_content_operation_recipient_outbox outbox
         SET status = 'processing',
             attempt_count = outbox.attempt_count + 1,
             lease_expires_at = now() + interval '2 minutes',
             last_error = NULL,
             updated_at = now()
        FROM candidates
       WHERE outbox.id = candidates.id
      RETURNING outbox.id, outbox.operation_id, outbox.recipient_id,
                outbox.event_kind, outbox.resource_count,
                outbox.visible_resource_kinds, outbox.source_workspace_id,
                outbox.source_workspace_name, outbox.actor_id,
                outbox.published_at
      "#,
    )
    .bind(i64::try_from(limit).map_err(|_| Self::invalid(WorkspaceContentErrorCode::RequestInvalid.as_str()))?)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::storage)?;
    rows
      .into_iter()
      .map(|row| {
        let visible_resource_kinds = row
          .get::<Vec<String>, _>("visible_resource_kinds")
          .into_iter()
          .map(|kind| resource_kind(&kind))
          .collect::<AuthResult<Vec<_>>>()?;
        Ok(WorkspaceContentNotificationIntent {
          id: row.get("id"),
          operation_id: row.get("operation_id"),
          recipient_id: row.get("recipient_id"),
          event_kind: row.get("event_kind"),
          source_workspace_id: row.get("source_workspace_id"),
          source_workspace_name: row.get("source_workspace_name"),
          actor_id: row.get("actor_id"),
          published_at: row.get("published_at"),
          resource_count: row.get("resource_count"),
          visible_resource_kinds,
        })
      })
      .collect()
  }

  async fn mark_dispatched(&self, intent_id: i64) -> AuthResult<()> {
    let affected = sqlx::query(
      "UPDATE workspace_content_operation_recipient_outbox
          SET status = 'dispatched', dispatched_at = now(),
              lease_expires_at = NULL, last_error = NULL, updated_at = now()
        WHERE id = $1 AND status = 'processing'",
    )
    .bind(intent_id)
    .execute(&self.pool)
    .await
    .map_err(Self::storage)?
    .rows_affected();
    if affected == 1 {
      Ok(())
    } else {
      Err(Self::invalid(
        WorkspaceContentErrorCode::RecipientBindingInvalid.as_str(),
      ))
    }
  }

  async fn mark_failed(&self, intent_id: i64, reason: &'static str) -> AuthResult<()> {
    if !Self::validate_text(reason, 512) {
      return Err(Self::invalid(WorkspaceContentErrorCode::RequestInvalid.as_str()));
    }
    let affected = sqlx::query(
      "UPDATE workspace_content_operation_recipient_outbox
          SET status = 'failed', lease_expires_at = NULL,
              last_error = $2, updated_at = now()
        WHERE id = $1 AND status = 'processing'",
    )
    .bind(intent_id)
    .bind(reason)
    .execute(&self.pool)
    .await
    .map_err(Self::storage)?
    .rows_affected();
    if affected == 1 {
      Ok(())
    } else {
      Err(Self::invalid(
        WorkspaceContentErrorCode::RecipientBindingInvalid.as_str(),
      ))
    }
  }
}

#[async_trait]
impl WorkspaceContentStagingManifestRepository for PgWorkspaceContentOperationRepository {
  #[instrument(skip(self, mappings, entries), fields(operation_id = %operation_id, mapping_count = mappings.len(), staging_count = entries.len()))]
  async fn store_manifest(
    &self,
    operation_id: WorkspaceContentOperationId,
    manifest_hash: &str,
    mappings: &[WorkspaceContentIdMapping],
    entries: &[WorkspaceContentStagingEntry],
  ) -> AuthResult<()> {
    if operation_id.is_nil() || !Self::valid_sha256(manifest_hash) {
      return Err(Self::invalid(
        WorkspaceContentErrorCode::StagingManifestInvalid.as_str(),
      ));
    }
    let mut tx = self.pool.begin().await.map_err(Self::storage)?;
    let operation = sqlx::query(
      r#"
      SELECT kind, manifest_hash, status, source_workspace_id, target_workspace_id
      FROM workspace_content_operations
      WHERE id = $1
      FOR UPDATE
      "#,
    )
    .bind(operation_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::storage)?
    .ok_or_else(|| AuthError::NotFound(WorkspaceContentErrorCode::OperationMissing.as_str().to_string()))?;
    let durable_hash: String = operation.get("manifest_hash");
    let kind = operation_kind(operation.get::<String, _>("kind").as_str())?;
    let status = operation_status(operation.get::<String, _>("status").as_str())?;
    let source_workspace_id: uuid::Uuid = operation.get("source_workspace_id");
    let target_workspace_id: Option<uuid::Uuid> = operation.get("target_workspace_id");
    if !durable_hash.eq_ignore_ascii_case(manifest_hash)
      || !(matches!(
        status,
        WorkspaceContentOperationStatus::Draft | WorkspaceContentOperationStatus::Previewed
      ) || status == WorkspaceContentOperationStatus::Running
        && matches!(
          kind,
          WorkspaceContentOperationKind::Copy | WorkspaceContentOperationKind::ExtractFolder
        ))
    {
      return Err(Self::invalid(WorkspaceContentErrorCode::StagingReplayConflict.as_str()));
    }

    for mapping in mappings {
      let valid_boundary = if kind == WorkspaceContentOperationKind::Link {
        // Link publishes only an Organizer reference. It deliberately keeps
        // the qualified source identity instead of materializing a resource
        // in the destination workspace.
        mapping.source == mapping.target
      } else {
        target_workspace_id == Some(mapping.target.workspace_id())
      };
      if mapping.source.workspace_id() != source_workspace_id || !valid_boundary {
        return Err(Self::invalid(WorkspaceContentErrorCode::MappingPlanInvalid.as_str()));
      }
      let result = sqlx::query(
        r#"
        INSERT INTO workspace_content_operation_mappings (
          operation_id, source_workspace_id, source_kind, source_id,
          target_workspace_id, target_kind, target_id
        ) VALUES ($1, $2, $3, $4, $5, $6, $7)
        ON CONFLICT (operation_id, source_workspace_id, source_kind, source_id)
        DO UPDATE SET target_id = workspace_content_operation_mappings.target_id
        WHERE workspace_content_operation_mappings.target_workspace_id = EXCLUDED.target_workspace_id
          AND workspace_content_operation_mappings.target_kind = EXCLUDED.target_kind
          AND workspace_content_operation_mappings.target_id = EXCLUDED.target_id
        "#,
      )
      .bind(operation_id)
      .bind(mapping.source.workspace_id())
      .bind(mapping.source.kind().as_str())
      .bind(mapping.source.resource_id())
      .bind(mapping.target.workspace_id())
      .bind(mapping.target.kind().as_str())
      .bind(mapping.target.resource_id())
      .execute(&mut *tx)
      .await
      .map_err(Self::storage)?;
      if result.rows_affected() != 1 {
        return Err(Self::invalid(WorkspaceContentErrorCode::StagingReplayConflict.as_str()));
      }
    }

    for entry in entries {
      if entry.operation_id != operation_id
        || !Self::resource_belongs_to_operation(&entry.resource, source_workspace_id, target_workspace_id)
      {
        return Err(Self::invalid(
          WorkspaceContentErrorCode::StagingManifestInvalid.as_str(),
        ));
      }
      let result = sqlx::query(
        r#"
        INSERT INTO workspace_content_operation_staging (
          operation_id, sequence, resource_workspace_id, resource_kind,
          resource_id, object_key, content_hash, size_bytes, publication_status
        ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
        ON CONFLICT (operation_id, sequence)
        DO UPDATE SET sequence = workspace_content_operation_staging.sequence
        WHERE workspace_content_operation_staging.resource_workspace_id = EXCLUDED.resource_workspace_id
          AND workspace_content_operation_staging.resource_kind = EXCLUDED.resource_kind
          AND workspace_content_operation_staging.resource_id = EXCLUDED.resource_id
          AND workspace_content_operation_staging.object_key = EXCLUDED.object_key
          AND lower(workspace_content_operation_staging.content_hash) = lower(EXCLUDED.content_hash)
          AND workspace_content_operation_staging.size_bytes = EXCLUDED.size_bytes
          AND workspace_content_operation_staging.publication_status = EXCLUDED.publication_status
        "#,
      )
      .bind(operation_id)
      .bind(entry.sequence)
      .bind(entry.resource.workspace_id())
      .bind(entry.effective_storage_kind().as_str())
      .bind(entry.resource.resource_id())
      .bind(entry.object_key())
      .bind(entry.content_hash())
      .bind(entry.size_bytes)
      .bind(entry.status.as_str())
      .execute(&mut *tx)
      .await
      .map_err(Self::storage)?;
      if result.rows_affected() != 1 {
        return Err(Self::invalid(WorkspaceContentErrorCode::StagingReplayConflict.as_str()));
      }
    }

    let mapping_count: i64 =
      sqlx::query_scalar("SELECT count(*) FROM workspace_content_operation_mappings WHERE operation_id = $1")
        .bind(operation_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(Self::storage)?;
    let staging_count: i64 =
      sqlx::query_scalar("SELECT count(*) FROM workspace_content_operation_staging WHERE operation_id = $1")
        .bind(operation_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(Self::storage)?;
    if usize::try_from(mapping_count) != Ok(mappings.len()) || usize::try_from(staging_count) != Ok(entries.len()) {
      return Err(Self::invalid(WorkspaceContentErrorCode::StagingReplayConflict.as_str()));
    }
    tx.commit().await.map_err(Self::storage)
  }

  async fn list_mappings(
    &self,
    operation_id: WorkspaceContentOperationId,
  ) -> AuthResult<Vec<WorkspaceContentIdMapping>> {
    let rows = sqlx::query(
      r#"
      SELECT source_workspace_id, source_kind, source_id,
             target_workspace_id, target_kind, target_id
      FROM workspace_content_operation_mappings
      WHERE operation_id = $1
      ORDER BY source_workspace_id, source_kind, source_id
      "#,
    )
    .bind(operation_id)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::storage)?;
    rows
      .into_iter()
      .map(|row| {
        WorkspaceContentIdMapping::new(
          make_resource(
            row.get("source_workspace_id"),
            row.get("source_kind"),
            row.get("source_id"),
          )?,
          make_resource(
            row.get("target_workspace_id"),
            row.get("target_kind"),
            row.get("target_id"),
          )?,
        )
        .map_err(|_| AuthError::Storage(WorkspaceContentErrorCode::MappingPlanInvalid.as_str().to_string()))
      })
      .collect()
  }

  async fn list_staging_entries(
    &self,
    operation_id: WorkspaceContentOperationId,
  ) -> AuthResult<Vec<WorkspaceContentStagingEntry>> {
    let rows = sqlx::query(
      r#"
      SELECT sequence, resource_workspace_id, resource_kind, resource_id,
             object_key, content_hash, size_bytes, publication_status
      FROM workspace_content_operation_staging
      WHERE operation_id = $1
      ORDER BY sequence
      "#,
    )
    .bind(operation_id)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::storage)?;
    rows
      .into_iter()
      .map(|row| {
        let (rk, override_kind) = staging_kind(row.get::<String, _>("resource_kind").as_str())?;
        let resource = WorkspaceContentResourceRef::new(
          row.get("resource_workspace_id"),
          rk,
          row.get::<String, _>("resource_id"),
        )
        .map_err(|_| AuthError::Storage(WorkspaceContentErrorCode::MappingPlanInvalid.as_str().to_string()))?;
        let mut entry = WorkspaceContentStagingEntry::new(
          operation_id,
          row.get("sequence"),
          resource,
          row.get::<String, _>("object_key"),
          row.get::<String, _>("content_hash"),
          row.get("size_bytes"),
        )
        .map_err(|_| AuthError::Storage(WorkspaceContentErrorCode::StagingManifestInvalid.as_str().to_string()))?;
        entry.storage_kind = override_kind;
        entry.status = staging_status(row.get::<String, _>("publication_status").as_str())?;
        Ok(entry)
      })
      .collect()
  }
}

/// Registered conditions survive persistence and transport without aggregation.
/// Operation/phase spans route the event through the central workers group.
pub(super) fn workspace_overview_state(
  row: &sqlx::postgres::PgRow,
  workspace_id: Uuid,
) -> AuthResult<WorkspaceContentOverviewState> {
  let (settings, revision) = crate::workspace::SqlxWorkspaceStore::overview_from_row(row)?;
  Ok(WorkspaceContentOverviewState::from_workspace(
    workspace_id,
    revision,
    settings,
  ))
}

/// Apply configuration in the same transaction as Organizer/document ownership.
/// Copy locks only after its document writes; NO KEY UPDATE avoids conflicting
/// with the native workspace foreign-key locks taken by those writes.
pub(super) async fn publish_operation_overviews(
  tx: &mut Transaction<'_, Postgres>,
  operation: &WorkspaceContentOperationRecord,
  mappings: &[WorkspaceContentIdMapping],
  captured: Option<&WorkspaceContentOverviewSnapshot>,
  extracted_folder_id: Option<&str>,
) -> AuthResult<()> {
  if !has_folder_mappings(mappings) {
    return Ok(());
  }
  let target_workspace_id = operation
    .target_workspace_id
    .ok_or_else(|| publication_failure(WorkspaceContentErrorCode::TargetWorkspaceMissing))?;
  let current = if let Some(captured) = captured {
    captured.clone()
  } else {
    let mut states = BTreeMap::new();
    for id in BTreeSet::from([operation.source_workspace_id, target_workspace_id]) {
      let (settings, revision) = crate::workspace::SqlxWorkspaceStore::lock_overview_in_transaction(tx, id).await?;
      states.insert(
        id,
        WorkspaceContentOverviewState::from_workspace(id, revision, settings),
      );
    }
    WorkspaceContentOverviewSnapshot {
      source: states
        .remove(&operation.source_workspace_id)
        .ok_or_else(|| publication_failure(WorkspaceContentErrorCode::PublicationWorkspaceMissing))?,
      target: Some(
        states
          .remove(&target_workspace_id)
          .ok_or_else(|| publication_failure(WorkspaceContentErrorCode::PublicationWorkspaceMissing))?,
      ),
      extracted_folder_id: extracted_folder_id.map(str::to_owned),
    }
  };
  if current.source.workspace_id != operation.source_workspace_id
    || current
      .target
      .as_ref()
      .is_none_or(|target| target.workspace_id != target_workspace_id)
    || current.extracted_folder_id.as_deref() != extracted_folder_id
    || !current.accepts_publication_revision(operation.kind, mappings, operation.preview_revision.as_deref())
  {
    return Err(publication_failure(WorkspaceContentErrorCode::PreflightStale));
  }
  let target = current
    .target
    .as_ref()
    .ok_or_else(|| publication_failure(WorkspaceContentErrorCode::PublicationWorkspaceMissing))?;
  let origin_id = if operation.kind == WorkspaceContentOperationKind::Move {
    sqlx::query_scalar::<_, Option<Uuid>>(
      "SELECT origin_operation_id FROM workspace_content_operation_requests WHERE operation_id=$1",
    )
    .bind(operation.id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(PgWorkspaceContentOperationRepository::storage)?
    .flatten()
  } else {
    None
  };
  let origin = if let Some(origin_id) = origin_id {
    let row = sqlx::query(
      "SELECT o.kind, m.manifest, m.manifest_hash
       FROM workspace_content_move_revision_manifests m
       JOIN workspace_content_operations o ON o.id=m.operation_id
       WHERE m.operation_id=$1 AND o.status='succeeded'
         AND o.source_workspace_id=$2 AND o.target_workspace_id=$3
         AND o.kind IN ('move','extract_folder')
         AND EXISTS(SELECT 1 FROM workspace_content_publications p WHERE p.kind IN ('move','extract_folder') AND p.operation_id=o.id AND p.manifest_hash=o.manifest_hash)",
    ).bind(origin_id).bind(target_workspace_id).bind(operation.source_workspace_id)
      .fetch_optional(&mut **tx).await.map_err(PgWorkspaceContentOperationRepository::storage)?
      .ok_or_else(|| publication_failure(WorkspaceContentErrorCode::UndoHasNoCommittedOriginReceipt))?;
    let manifest: WorkspaceContentMoveRevisionManifest = serde_json::from_value(row.get("manifest"))
      .map_err(|_| publication_failure(WorkspaceContentErrorCode::StagingManifestInvalid))?;
    let value =
      serde_json::to_value(&manifest).map_err(|_| publication_failure(WorkspaceContentErrorCode::EncodingFailed))?;
    if !row
      .get::<String, _>("manifest_hash")
      .eq_ignore_ascii_case(&hash_values(&[value])?)
    {
      return Err(publication_failure(
        WorkspaceContentErrorCode::UndoOriginLineageHashChanged,
      ));
    }
    if let Some(overview) = manifest.overview {
      let rows = sqlx::query(
        "SELECT source_workspace_id, source_kind, source_id, target_workspace_id, target_kind, target_id
         FROM workspace_content_operation_mappings WHERE operation_id=$1
         ORDER BY source_workspace_id, source_kind, source_id",
      )
      .bind(origin_id)
      .fetch_all(&mut **tx)
      .await
      .map_err(PgWorkspaceContentOperationRepository::storage)?;
      let original_mappings = rows
        .into_iter()
        .map(|row| {
          WorkspaceContentIdMapping::new(
            make_resource(
              row.get("source_workspace_id"),
              row.get("source_kind"),
              row.get("source_id"),
            )?,
            make_resource(
              row.get("target_workspace_id"),
              row.get("target_kind"),
              row.get("target_id"),
            )?,
          )
          .map_err(|_| publication_failure(WorkspaceContentErrorCode::MappingPlanInvalid))
        })
        .collect::<AuthResult<Vec<_>>>()?;
      myoxus_application::workspace_content_operation::reject_collection_mappings(&original_mappings)?;
      let kind = if row.get::<String, _>("kind") == "extract_folder" {
        WorkspaceContentOperationKind::ExtractFolder
      } else {
        WorkspaceContentOperationKind::Move
      };
      Some((kind, overview, original_mappings))
    } else {
      None
    }
  } else {
    None
  };
  let (source_settings, target_settings) = if let Some((kind, origin, original_mappings)) = origin {
    let (restored_source, remaining_target) =
      origin.restore(kind, &original_mappings, mappings, target, &current.source)?;
    (remaining_target, restored_source)
  } else {
    current.project(operation.kind, mappings)?
  };
  for (state, settings) in [(&current.source, &source_settings), (target, &target_settings)] {
    if state.overview_settings() != *settings {
      crate::workspace::SqlxWorkspaceStore::write_overview_in_transaction(
        tx,
        state.workspace_id,
        state.revision,
        settings,
      )
      .await?;
    }
  }
  Ok(())
}

pub(crate) fn publication_failure(code: WorkspaceContentErrorCode) -> AuthError {
  error!(
    cause = code.as_str(),
    reason = code.safe_message(),
    "workspace_content.condition_failed"
  );
  AuthError::InvalidInput(code.as_str().to_string())
}

/// Only an acknowledged transaction abort is safe to repeat without receipt
/// readback. Content changes and unknown commit outcomes never enter this path.
pub(super) fn publication_transaction_retry_cause(error: &AuthError) -> Option<WorkspaceContentErrorCode> {
  let (AuthError::InvalidInput(value) | AuthError::Storage(value)) = error else {
    return None;
  };
  WorkspaceContentErrorCode::parse(value).filter(|code| {
    matches!(
      code,
      WorkspaceContentErrorCode::PublicationSerializationConflict | WorkspaceContentErrorCode::PublicationDeadlock
    )
  })
}

/// SQLx strings can contain credentials, SQL text or row values. Retain the
/// exact error variant and PostgreSQL schema identifiers instead of Display.
pub(super) fn sqlx_error_kind(error: &sqlx::Error) -> &'static str {
  match error {
    sqlx::Error::Configuration(_) => "configuration",
    sqlx::Error::InvalidArgument(_) => "invalid_argument",
    sqlx::Error::Database(_) => "database",
    sqlx::Error::Io(_) => "io",
    sqlx::Error::Tls(_) => "tls",
    sqlx::Error::Protocol(_) => "protocol",
    sqlx::Error::RowNotFound => "row_not_found",
    sqlx::Error::TypeNotFound { .. } => "type_not_found",
    sqlx::Error::ColumnIndexOutOfBounds { .. } => "column_index_out_of_bounds",
    sqlx::Error::ColumnNotFound(_) => "column_not_found",
    sqlx::Error::ColumnDecode { .. } => "column_decode",
    sqlx::Error::Decode(_) => "decode",
    sqlx::Error::Encode(_) => "encode",
    sqlx::Error::AnyDriverError(_) => "driver",
    sqlx::Error::PoolTimedOut => "pool_timed_out",
    sqlx::Error::PoolClosed => "pool_closed",
    sqlx::Error::WorkerCrashed => "worker_crashed",
    sqlx::Error::Migrate(_) => "migration",
    sqlx::Error::InvalidSavePointStatement => "invalid_savepoint_statement",
    sqlx::Error::BeginFailed => "begin_failed",
    _ => "unregistered_sqlx_variant",
  }
}

pub(super) fn hash_values(values: &[serde_json::Value]) -> AuthResult<String> {
  let bytes = serde_json::to_vec(values)
    .map_err(|_| AuthError::Storage(WorkspaceContentErrorCode::EncodingFailed.as_str().to_string()))?;
  Ok(hex::encode(Sha256::digest(bytes)))
}

pub(super) async fn verify_publication_manifest(
  tx: &mut Transaction<'_, Postgres>,
  batch: &WorkspaceContentCopyPublicationBatch,
) -> AuthResult<()> {
  let mapping_rows = sqlx::query(
    r#"
    SELECT source_workspace_id, source_kind, source_id,
           target_workspace_id, target_kind, target_id
    FROM workspace_content_operation_mappings
    WHERE operation_id = $1
    ORDER BY source_workspace_id, source_kind, source_id
    FOR UPDATE
    "#,
  )
  .bind(batch.operation.id)
  .fetch_all(&mut **tx)
  .await
  .map_err(PgWorkspaceContentOperationRepository::storage)?;
  let mut durable_mappings = mapping_rows
    .into_iter()
    .map(|row| {
      WorkspaceContentIdMapping::new(
        make_resource(
          row.get("source_workspace_id"),
          row.get("source_kind"),
          row.get("source_id"),
        )?,
        make_resource(
          row.get("target_workspace_id"),
          row.get("target_kind"),
          row.get("target_id"),
        )?,
      )
      .map_err(|_| AuthError::Storage(WorkspaceContentErrorCode::MappingPlanInvalid.as_str().to_string()))
    })
    .collect::<AuthResult<Vec<_>>>()?;
  durable_mappings.sort_by(|left, right| left.source.cmp(&right.source));
  let mut expected_mappings = batch.mappings.clone();
  expected_mappings.sort_by(|left, right| left.source.cmp(&right.source));
  if durable_mappings != expected_mappings {
    return Err(AuthError::InvalidInput(
      WorkspaceContentErrorCode::MappingPlanInvalid.as_str().to_string(),
    ));
  }

  let staging_rows = sqlx::query(
    r#"
    SELECT sequence, resource_workspace_id, resource_kind, resource_id,
           object_key, content_hash, size_bytes, publication_status
    FROM workspace_content_operation_staging
    WHERE operation_id = $1
    ORDER BY sequence
    FOR UPDATE
    "#,
  )
  .bind(batch.operation.id)
  .fetch_all(&mut **tx)
  .await
  .map_err(PgWorkspaceContentOperationRepository::storage)?;
  if staging_rows.len() != batch.staging_entries.len() {
    return Err(AuthError::InvalidInput(
      WorkspaceContentErrorCode::StagingManifestInvalid.as_str().to_string(),
    ));
  }
  for (row, expected) in staging_rows.into_iter().zip(&batch.staging_entries) {
    let (rk, override_kind) = staging_kind(row.get::<String, _>("resource_kind").as_str())?;
    let row_resource = WorkspaceContentResourceRef::new(
      row.get("resource_workspace_id"),
      rk,
      row.get::<String, _>("resource_id"),
    )
    .map_err(|_| AuthError::Storage(WorkspaceContentErrorCode::MappingPlanInvalid.as_str().to_string()))?;
    if row.get::<i32, _>("sequence") != expected.sequence
      || row_resource != expected.resource
      || override_kind != expected.storage_kind
      || row.get::<String, _>("object_key") != expected.object_key()
      || !row
        .get::<String, _>("content_hash")
        .eq_ignore_ascii_case(expected.content_hash())
      || row.get::<i64, _>("size_bytes") != expected.size_bytes
      || row.get::<String, _>("publication_status") != WorkspaceContentStagingStatus::Staged.as_str()
      || expected.status != WorkspaceContentStagingStatus::Staged
    {
      return Err(AuthError::InvalidInput(
        WorkspaceContentErrorCode::StagingManifestInvalid.as_str().to_string(),
      ));
    }
  }

  Ok(())
}

pub(crate) async fn publish_operation_blob_catalog(
  tx: &mut Transaction<'_, Postgres>,
  target_workspace_id: Uuid,
  objects: &[OperationBlobMaterialization],
) -> AuthResult<()> {
  for object in objects {
    let resource = &object.resource;
    let content_type = &object.content_type;
    let checksum = &object.sha256;
    let size = i64::try_from(object.size_bytes)
      .map_err(|_| AuthError::InvalidInput(WorkspaceContentErrorCode::BlobSizeLimit.as_str().to_string()))?;
    let inserted = sqlx::query(
      r#"
          INSERT INTO blobs (workspace_id, key, size, mime, checksum, status, deleted_at)
          VALUES ($1, $2, $3, $4, $5, 'completed', NULL)
          ON CONFLICT (workspace_id, key) DO NOTHING
          "#,
    )
    .bind(target_workspace_id)
    .bind(resource.resource_id())
    .bind(size)
    .bind(content_type)
    .bind(checksum)
    .execute(&mut **tx)
    .await
    .map_err(PgWorkspaceContentOperationRepository::storage)?
    .rows_affected();
    if inserted == 0 {
      let exact: bool = sqlx::query_scalar(
        r#"
            SELECT EXISTS (
              SELECT 1 FROM blobs
              WHERE workspace_id = $1 AND key = $2 AND size = $3
                AND mime = $4 AND lower(checksum) = lower($5)
                AND status = 'completed' AND deleted_at IS NULL
              FOR UPDATE
            )
            "#,
      )
      .bind(target_workspace_id)
      .bind(resource.resource_id())
      .bind(size)
      .bind(content_type)
      .bind(checksum)
      .fetch_one(&mut **tx)
      .await
      .map_err(PgWorkspaceContentOperationRepository::storage)?;
      if !exact {
        return Err(AuthError::InvalidInput(
          WorkspaceContentErrorCode::TargetBlobMetadataConflict
            .as_str()
            .to_string(),
        ));
      }
    } else {
      sqlx::query(
        r#"
            INSERT INTO workspace_storage_stats (workspace_id, blob_size, updated_at)
            VALUES ($1, $2, now())
            ON CONFLICT (workspace_id) DO UPDATE
              SET blob_size = workspace_storage_stats.blob_size + EXCLUDED.blob_size,
                  updated_at = now()
            "#,
      )
      .bind(target_workspace_id)
      .bind(size)
      .execute(&mut **tx)
      .await
      .map_err(PgWorkspaceContentOperationRepository::storage)?;
    }
  }

  Ok(())
}

pub(crate) async fn verify_operation_blob_quota(
  tx: &mut Transaction<'_, Postgres>,
  workspace_id: Uuid,
  objects: &[OperationBlobMaterialization],
  default_workspace_quota_mb: u64,
) -> AuthResult<()> {
  verify_operation_blob_and_doc_quota(tx, workspace_id, objects, 0, default_workspace_quota_mb).await
}

pub(crate) async fn verify_operation_blob_and_doc_quota(
  tx: &mut Transaction<'_, Postgres>,
  workspace_id: Uuid,
  objects: &[OperationBlobMaterialization],
  extra_doc_bytes: u64,
  default_workspace_quota_mb: u64,
) -> AuthResult<()> {
  sqlx::query(
    "INSERT INTO workspace_storage_stats (workspace_id, snapshot_size, blob_size, updated_at)
     VALUES ($1, 0, 0, now())
     ON CONFLICT (workspace_id) DO NOTHING",
  )
  .bind(workspace_id)
  .execute(&mut **tx)
  .await
  .map_err(PgWorkspaceContentOperationRepository::storage)?;
  let workspace_policy = sqlx::query(
    r#"
    SELECT w.storage_quota_bytes AS workspace_quota_bytes,
           COALESCE(s.snapshot_size, 0)::BIGINT AS snapshot_bytes,
           COALESCE(s.blob_size, 0)::BIGINT AS blob_bytes
    FROM workspaces w
    JOIN workspace_storage_stats s ON s.workspace_id = w.id
    WHERE w.id = $1 AND w.deleted_at IS NULL
    FOR UPDATE OF w, s
    "#,
  )
  .bind(workspace_id)
  .fetch_optional(&mut **tx)
  .await
  .map_err(PgWorkspaceContentOperationRepository::storage)?
  .ok_or_else(|| AuthError::NotFound(WorkspaceContentErrorCode::TargetWorkspaceMissing.as_str().to_string()))?;
  let quota = myoxus_application::quota::effective_quota_bytes(
    workspace_policy.get("workspace_quota_bytes"),
    default_workspace_quota_mb,
  );
  let current_usage = workspace_policy
    .get::<i64, _>("snapshot_bytes")
    .saturating_add(workspace_policy.get::<i64, _>("blob_bytes"))
    .max(0) as u64;
  let mut write_bytes = extra_doc_bytes;
  for object in objects {
    let resource = &object.resource;
    let content_type = &object.content_type;
    let checksum = &object.sha256;
    let existing = sqlx::query(
      "SELECT size, mime, checksum, status, deleted_at
       FROM blobs WHERE workspace_id = $1 AND key = $2 FOR UPDATE",
    )
    .bind(workspace_id)
    .bind(resource.resource_id())
    .fetch_optional(&mut **tx)
    .await
    .map_err(PgWorkspaceContentOperationRepository::storage)?;
    if let Some(existing) = existing {
      if existing.get::<i64, _>("size") != object.size_bytes as i64
        || existing.get::<String, _>("mime") != *content_type
        || !existing
          .get::<Option<String>, _>("checksum")
          .as_deref()
          .is_some_and(|value| value.eq_ignore_ascii_case(checksum))
        || existing.get::<String, _>("status") != "completed"
        || existing
          .get::<Option<chrono::DateTime<chrono::Utc>>, _>("deleted_at")
          .is_some()
      {
        return Err(AuthError::InvalidInput(
          WorkspaceContentErrorCode::TargetBlobMetadataConflict
            .as_str()
            .to_string(),
        ));
      }
    } else {
      write_bytes = write_bytes.saturating_add(object.size_bytes);
    }
  }
  if let Err(exceeded) = myoxus_application::quota::check_quota(current_usage, write_bytes, quota) {
    return Err(AuthError::StorageQuotaExceeded {
      workspace_id,
      current_bytes: exceeded.current_bytes,
      write_bytes: exceeded.write_bytes,
      quota_bytes: exceeded.quota_bytes,
    });
  }
  Ok(())
}

pub(super) async fn apply_operation_memberships(
  tx: &mut Transaction<'_, Postgres>,
  operation_id: WorkspaceContentOperationId,
  target_workspace_id: Uuid,
) -> AuthResult<()> {
  let value: serde_json::Value = sqlx::query_scalar(
    "SELECT execution_memberships
       FROM workspace_content_operation_requests
      WHERE operation_id = $1",
  )
  .bind(operation_id)
  .fetch_optional(&mut **tx)
  .await
  .map_err(PgWorkspaceContentOperationRepository::storage)?
  .ok_or_else(|| AuthError::NotFound(WorkspaceContentErrorCode::MappingPlanInvalid.as_str().to_string()))?;
  let memberships: Vec<WorkspaceContentExecutionMembership> = serde_json::from_value(value)
    .map_err(|_| AuthError::Storage(WorkspaceContentErrorCode::InventoryInvalid.as_str().to_string()))?;
  for membership in memberships {
    let inserted = sqlx::query(
      "INSERT INTO workspace_memberships
         (workspace_id, user_id, role, status, joined_at)
       VALUES ($1, $2, $3, 'Accepted', now())
       ON CONFLICT (workspace_id, user_id) DO NOTHING",
    )
    .bind(target_workspace_id)
    .bind(membership.user_id)
    .bind(workspace_role_name(membership.role))
    .execute(&mut **tx)
    .await
    .map_err(PgWorkspaceContentOperationRepository::storage)?
    .rows_affected();
    if inserted == 0 {
      let exact: bool = sqlx::query_scalar(
        "SELECT EXISTS(
           SELECT 1 FROM workspace_memberships
            WHERE workspace_id = $1 AND user_id = $2
              AND role = $3 AND status = 'Accepted'
         )",
      )
      .bind(target_workspace_id)
      .bind(membership.user_id)
      .bind(workspace_role_name(membership.role))
      .fetch_one(&mut **tx)
      .await
      .map_err(PgWorkspaceContentOperationRepository::storage)?;
      if !exact {
        return Err(publication_failure(
          WorkspaceContentErrorCode::WorkspaceContentTargetMembershipChanged,
        ));
      }
    }
  }
  Ok(())
}

pub(super) async fn ensure_system_document(
  tx: &mut Transaction<'_, Postgres>,
  operation_id: Uuid,
  workspace_id: Uuid,
  external_id: &str,
  actor_id: Uuid,
) -> AuthResult<Uuid> {
  if let Some(doc_id) = sqlx::query_scalar::<_, Uuid>(
    "SELECT id FROM docs
     WHERE workspace_id = $1 AND external_id = $2 AND deleted_at IS NULL
     FOR UPDATE",
  )
  .bind(workspace_id)
  .bind(external_id)
  .fetch_optional(&mut **tx)
  .await
  .map_err(PgWorkspaceContentOperationRepository::storage)?
  {
    return Ok(doc_id);
  }
  let doc_id = Uuid::new_v5(
    &operation_id,
    format!("system-document:{workspace_id}:{external_id}").as_bytes(),
  );
  sqlx::query(
    "INSERT INTO docs
       (id, workspace_id, external_id, title, is_workspace_root, created_by, updated_by)
     VALUES ($1, $2, $3, '', false, $4, $4)",
  )
  .bind(doc_id)
  .bind(workspace_id)
  .bind(external_id)
  .bind(actor_id)
  .execute(&mut **tx)
  .await
  .map_err(PgWorkspaceContentOperationRepository::storage)?;
  Ok(doc_id)
}

pub(super) fn parse_target_uuid(resource: &WorkspaceContentResourceRef, _label: &str) -> AuthResult<Uuid> {
  Uuid::parse_str(resource.resource_id())
    .map_err(|_| AuthError::InvalidInput(WorkspaceContentErrorCode::MappingPlanInvalid.as_str().into()))
}

/// One materialization owner for Copy and identity-preserving transfers.
/// Private intents precede I/O; canonical catalog and receipt fences decide cleanup.
/// Stage one bounded set of assets through the existing private intent owner.
/// Metadata/accounting stays invisible until SQL publication. The caller keeps
/// cumulative keys so failures in later source reads compensate earlier writes.
pub(super) async fn materialize_operation_blobs(
  pool: &PgPool,
  storage: &dyn BlobStoragePort,
  operation: &WorkspaceContentOperationRecord,
  objects: &[WorkspaceContentPublicationObject],
  phase: &mut &'static str,
  sequence_offset: usize,
  newly_written_blob_keys: &mut BTreeSet<String>,
) -> AuthResult<Vec<OperationBlobMaterialization>> {
  let target_workspace_id = operation
    .target_workspace_id
    .ok_or_else(|| AuthError::InvalidInput(WorkspaceContentErrorCode::TargetWorkspaceMissing.as_str().into()))?;
  *phase = "blob_materialization";
  let mut proofs = Vec::new();
  for (blob_index, object) in objects.iter().enumerate() {
    let WorkspaceContentPublicationObject::Blob {
      resource,
      bytes,
      content_type,
    } = object
    else {
      continue;
    };
    if resource.workspace_id() != target_workspace_id {
      return Err(AuthError::InvalidInput(
        WorkspaceContentErrorCode::MappingPlanInvalid.as_str().into(),
      ));
    }
    let storage_key = format!("{target_workspace_id}/{}", resource.resource_id());
    let row = sqlx::query("SELECT EXISTS(SELECT 1 FROM blobs WHERE workspace_id=$2 AND key=$3 AND deleted_at IS NULL AND status='completed') AS canonical,
      EXISTS(SELECT 1 FROM workspace_content_operation_compensations WHERE operation_id=$1 AND kind='delete_operation_blob' AND target_workspace_id=$2 AND target_kind='blob' AND target_id=$3) AS previously_owned")
      .bind(operation.id).bind(target_workspace_id).bind(resource.resource_id()).fetch_one(pool).await
      .map_err(PgWorkspaceContentOperationRepository::storage)?;
    let canonical: bool = row.get("canonical");
    let previously_owned: bool = row.get("previously_owned");
    match storage.read_blob(&storage_key).await {
      Ok(existing) if existing.data == *bytes => {
        if !canonical && !previously_owned {
          return Err(AuthError::InvalidInput(
            WorkspaceContentErrorCode::TargetBlobBytesConflict.as_str().into(),
          ));
        }
        if previously_owned {
          newly_written_blob_keys.insert(storage_key.clone());
        }
      }
      Ok(_) => {
        return Err(AuthError::InvalidInput(
          WorkspaceContentErrorCode::BlobIntegrityMismatch.as_str().into(),
        ));
      }
      Err(PortError::NotFound(_)) => {
        // Intent precedes I/O, including a write that reports an ambiguous
        // error after creating a partial object. Live catalogs fence cleanup.
        PgWorkspaceContentOperationRepository::new(
          pool.clone(),
          std::sync::Arc::new(
            crate::database_templates::load_database_template_catalog(
              &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates/databases"),
            )
            .expect("database catalog fixture"),
          ),
        )
        .append_compensation(WorkspaceContentCompensationIntent {
          operation_id: operation.id,
          sequence: 1_000_000
            + i64::try_from(sequence_offset + blob_index)
              .map_err(|_| AuthError::InvalidInput(WorkspaceContentErrorCode::ResourceCountInvalid.as_str().into()))?,
          kind: "delete_operation_blob".into(),
          target: resource.clone(),
          target_kind_override: None,
        })
        .await?;
        newly_written_blob_keys.insert(storage_key.clone());
        storage
          .write_blob(BlobWriteRequest {
            key: storage_key.clone(),
            content_type: Some(content_type.clone()),
            body: bytes.clone(),
          })
          .await
          .map_err(publication_storage)?;
        let readback = storage.read_blob(&storage_key).await.map_err(publication_storage)?;
        if readback.data != *bytes {
          return Err(AuthError::Storage(
            WorkspaceContentErrorCode::BlobIntegrityMismatch.as_str().into(),
          ));
        }
      }
      Err(error) => return Err(publication_storage(error)),
    }
    proofs.push(OperationBlobMaterialization {
      operation_id: operation.id,
      resource: resource.clone(),
      object_key: storage_key,
      sha256: hex::encode(Sha256::digest(bytes)),
      size_bytes: bytes.len() as u64,
      content_type: content_type.clone(),
      ownership: if canonical {
        OperationBlobOwnership::Reused
      } else {
        OperationBlobOwnership::OperationOwned
      },
    });
  }
  Ok(proofs)
}

/// Recovery state never replaces the primary failure. Cancellation retains
/// its distinct recovery action instead of becoming eligible for publication.
pub(super) async fn persist_materialization_cleanup_failure(
  pool: &PgPool,
  operation_id: Uuid,
  failure: &RedactedWorkspaceContentError,
) {
  if let Err(error) = sqlx::query("UPDATE workspace_content_operations SET status='cleanup_required',
    error_code=CASE WHEN status='cancelled' OR error_code='XWS_CANCELLATION_CLEANUP_REQUIRED' THEN 'XWS_CANCELLATION_CLEANUP_REQUIRED' ELSE $2 END,
    error_message=CASE WHEN status='cancelled' OR error_code='XWS_CANCELLATION_CLEANUP_REQUIRED' THEN 'The cancelled operation still requires cleanup of unpublished objects.' ELSE $3 END,
    error_phase=CASE WHEN status='cancelled' OR error_code='XWS_CANCELLATION_CLEANUP_REQUIRED' THEN 'compensation' ELSE $4 END,
    updated_at=now() WHERE id=$1 AND status IN ('running','cancelled','cleanup_required')")
    .bind(operation_id).bind(failure.code.as_str()).bind(failure.message()).bind(&failure.phase)
    .execute(pool).await
  {
    let error = PgWorkspaceContentOperationRepository::storage(error);
    let cause = match &error {
      AuthError::InvalidInput(code) | AuthError::Storage(code) => code.as_str(),
      _ => WorkspaceContentErrorCode::UnexpectedValidation.as_str(),
    };
    error!(operation_id = %operation_id, phase = "compensation", initial_cause = failure.code.as_str(), cause,
      "workspace_content.failure_persistence_failed");
  }
}

/// A failed ACK cannot authorize deletion. Serialize against the operation
/// transaction, then protect every live catalog entry (including another
/// operation's publication) before deleting only a recorded private intent.
#[tracing::instrument(skip_all, fields(%operation_id, phase = "publication_receipt"))]
pub(super) async fn operation_publication_receipt(
  pool: &PgPool,
  operation_id: Uuid,
) -> AuthResult<Option<WorkspaceContentOperationRecord>> {
  let mut tx = pool
    .begin()
    .await
    .map_err(PgWorkspaceContentOperationRepository::storage)?;
  let row = sqlx::query(sqlx::AssertSqlSafe(format!("{RECORD_SELECT} WHERE id=$1 FOR UPDATE")))
    .bind(operation_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(PgWorkspaceContentOperationRepository::storage)?;
  let record = map_record(&row)?;
  let committed: bool = sqlx::query_scalar(
    "SELECT EXISTS(SELECT 1 FROM workspace_content_publications WHERE operation_id=$1 AND kind<>'link')",
  )
  .bind(operation_id)
  .fetch_one(&mut *tx)
  .await
  .map_err(PgWorkspaceContentOperationRepository::storage)?;
  tx.commit()
    .await
    .map_err(PgWorkspaceContentOperationRepository::storage)?;
  if committed { Ok(Some(record)) } else { Ok(None) }
}

#[tracing::instrument(skip_all, fields(%operation_id, phase = "compensation"))]
pub(super) async fn cleanup_operation_blob_keys(
  pool: &PgPool,
  storage: &dyn BlobStoragePort,
  operation_id: Uuid,
  keys: &BTreeSet<String>,
) -> AuthResult<()> {
  if keys.is_empty() {
    return Ok(());
  }
  let mut tx = pool
    .begin()
    .await
    .map_err(PgWorkspaceContentOperationRepository::storage)?;
  // Keep the receipt lock until external deletion finishes. A concurrent
  // delivery of this operation cannot publish after a stale absence check.
  sqlx::query("SELECT id FROM workspace_content_operations WHERE id=$1 FOR UPDATE")
    .bind(operation_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(PgWorkspaceContentOperationRepository::storage)?;
  cleanup_operation_blob_keys_in_tx(&mut tx, storage, operation_id, keys).await?;
  tx.commit()
    .await
    .map_err(PgWorkspaceContentOperationRepository::storage)?;
  Ok(())
}

/// The caller holds the operation receipt lock until deletion and intent
/// completion commit together. Reuse this fence during Extract recovery too.
pub(super) async fn cleanup_operation_blob_keys_in_tx(
  tx: &mut Transaction<'_, Postgres>,
  storage: &dyn BlobStoragePort,
  operation_id: Uuid,
  keys: &BTreeSet<String>,
) -> AuthResult<()> {
  for key in keys {
    let Some((scope, blob_key)) = key.split_once('/') else {
      return Err(AuthError::InvalidInput(
        WorkspaceContentErrorCode::MappingPlanInvalid.as_str().into(),
      ));
    };
    let workspace_id = Uuid::parse_str(scope)
      .map_err(|_| AuthError::InvalidInput(WorkspaceContentErrorCode::MappingPlanInvalid.as_str().into()))?;
    let owned_unpublished: bool = sqlx::query_scalar(
      "SELECT EXISTS(SELECT 1 FROM workspace_content_operation_compensations WHERE operation_id=$1 AND kind='delete_operation_blob' AND target_workspace_id=$2 AND target_kind='blob' AND target_id=$3)
       AND NOT EXISTS(SELECT 1 FROM blobs WHERE workspace_id=$2 AND key=$3 AND deleted_at IS NULL)
       AND NOT EXISTS(SELECT 1 FROM workspace_content_publications WHERE operation_id=$1 AND kind<>'link')")
      .bind(operation_id).bind(workspace_id).bind(blob_key).fetch_one(&mut **tx).await.map_err(PgWorkspaceContentOperationRepository::storage)?;
    // Reuse the Blob owner's accounting/catalog fence, including unrelated
    // canonical import references. It serializes publication through deletion.
    let unreferenced = crate::blob::SqlxBlobStore::lock_unreferenced_import_object_cleanup_in_tx(tx, key, None).await?;
    if owned_unpublished
      && unreferenced
      && let Err(error) = storage.delete_blob(key).await
    {
      error!(operation_id = %operation_id, phase = "compensation", error_kind = port_error_kind(&error), "workspace_content.compensation_failed");
      return Err(AuthError::Storage(
        WorkspaceContentErrorCode::BlobCompensationFailed.as_str().into(),
      ));
    }
    if owned_unpublished && unreferenced {
      sqlx::query(
        "UPDATE workspace_content_operation_compensations
            SET completed_at = now(), last_error_code = NULL, last_error_message = NULL
          WHERE operation_id = $1 AND kind = 'delete_operation_blob'
            AND target_workspace_id = $2 AND target_kind = 'blob' AND target_id = $3",
      )
      .bind(operation_id)
      .bind(workspace_id)
      .bind(blob_key)
      .execute(&mut **tx)
      .await
      .map_err(PgWorkspaceContentOperationRepository::storage)?;
    }
  }
  Ok(())
}

/// Fenced compensation cleanup for unpublished `word-doc-packages/*` objects.
/// Never feeds `word-doc-packages/*` keys into `cleanup_operation_blob_keys_in_tx`.
pub(super) async fn cleanup_operation_word_doc_package_in_tx(
  tx: &mut Transaction<'_, Postgres>,
  storage: &dyn BlobStoragePort,
  operation_id: Uuid,
  object_key: &str,
  target_workspace_id: Uuid,
  target_doc_key: &str,
) -> AuthResult<()> {
  if !object_key.starts_with("word-doc-packages/") {
    return Err(AuthError::InvalidInput(
      WorkspaceContentErrorCode::MappingPlanInvalid.as_str().into(),
    ));
  }
  let referenced: bool =
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM document_word_doc_packages WHERE object_key = $1)")
      .bind(object_key)
      .fetch_one(&mut **tx)
      .await
      .map_err(PgWorkspaceContentOperationRepository::storage)?;
  if referenced {
    return Ok(());
  }
  let published: bool = sqlx::query_scalar(
    "SELECT EXISTS(SELECT 1 FROM workspace_content_publications WHERE operation_id = $1 AND kind <> 'link')",
  )
  .bind(operation_id)
  .fetch_one(&mut **tx)
  .await
  .map_err(PgWorkspaceContentOperationRepository::storage)?;
  if published {
    return Ok(());
  }
  if let Err(error) = storage.delete_blob(object_key).await {
    error!(
      operation_id = %operation_id,
      phase = "compensation",
      error_kind = port_error_kind(&error),
      "workspace_content.word_doc_package_compensation_failed"
    );
    return Err(AuthError::Storage(
      WorkspaceContentErrorCode::BlobCompensationFailed.as_str().into(),
    ));
  }
  sqlx::query(
    "UPDATE workspace_content_operation_compensations
        SET completed_at = now(), last_error_code = NULL, last_error_message = NULL
      WHERE operation_id = $1 AND kind = 'delete_operation_word_doc_package'
        AND target_workspace_id = $2 AND target_kind = 'word_doc_package' AND target_id = $3",
  )
  .bind(operation_id)
  .bind(target_workspace_id)
  .bind(target_doc_key)
  .execute(&mut **tx)
  .await
  .map_err(PgWorkspaceContentOperationRepository::storage)?;
  Ok(())
}

pub(super) fn publication_storage(error: PortError) -> AuthError {
  let error_kind = port_error_kind(&error);
  error!(error_kind, "workspace content target Blob storage failed");
  match error {
    PortError::InvalidInput(_) => {
      AuthError::InvalidInput(WorkspaceContentErrorCode::MappingPlanInvalid.as_str().into())
    }
    PortError::Conflict(_) => {
      AuthError::InvalidInput(WorkspaceContentErrorCode::TargetBlobBytesConflict.as_str().into())
    }
    PortError::NotFound(_) | PortError::Transport(_) => {
      AuthError::Storage(WorkspaceContentErrorCode::BlobMaterializationFailed.as_str().into())
    }
  }
}

pub(super) fn port_error_kind(error: &PortError) -> &'static str {
  match error {
    PortError::InvalidInput(_) => "invalid_input",
    PortError::NotFound(_) => "not_found",
    PortError::Conflict(_) => "conflict",
    PortError::Transport(_) => "transport",
  }
}

pub(super) fn publication_repository_error(error: myoxus_domain::repositories::RepositoryError) -> AuthError {
  use myoxus_domain::repositories::RepositoryError;
  let (code, kind) = match error {
    RepositoryError::NotFound(_) => (WorkspaceContentErrorCode::TargetDefinitionMissing, "not_found"),
    RepositoryError::Conflict(_) => (WorkspaceContentErrorCode::DatabaseUniqueConstraint, "conflict"),
    RepositoryError::Validation(_) => (WorkspaceContentErrorCode::MappingPlanInvalid, "validation"),
    RepositoryError::Storage(_) => (WorkspaceContentErrorCode::DatabaseUnavailable, "storage"),
  };
  error!(
    error_kind = kind,
    cause = code.as_str(),
    "workspace_content.tag_persistence_failed"
  );
  if code.retryable() {
    AuthError::Storage(code.as_str().into())
  } else {
    AuthError::InvalidInput(code.as_str().into())
  }
}

pub(super) fn publication_tag_error(error: myoxus_domain::workspace_tags::WorkspaceTagAssignmentError) -> AuthError {
  use myoxus_domain::workspace_tags::WorkspaceTagAssignmentError;
  let error_kind = match &error {
    WorkspaceTagAssignmentError::InvalidReferences => "invalid_references",
    WorkspaceTagAssignmentError::ArchivedReference => "archived_reference",
    WorkspaceTagAssignmentError::Repository(_) => "repository",
  };
  error!(error_kind, "workspace_content.tag_assignment_failed");
  match error {
    WorkspaceTagAssignmentError::InvalidReferences | WorkspaceTagAssignmentError::ArchivedReference => {
      AuthError::InvalidInput(WorkspaceContentErrorCode::TagAssignmentConstraint.as_str().into())
    }
    WorkspaceTagAssignmentError::Repository(error) => publication_database_error(error),
  }
}

pub(crate) fn publication_database_error(error: myoxus_domain::repositories::RepositoryError) -> AuthError {
  use myoxus_domain::repositories::RepositoryError;
  let error_kind = match &error {
    RepositoryError::NotFound(_) => "not_found",
    RepositoryError::Conflict(_) => "conflict",
    RepositoryError::Validation(_) => "validation",
    RepositoryError::Storage(_) => "storage",
  };
  let code = match &error {
    RepositoryError::Conflict(code) => {
      WorkspaceContentErrorCode::parse(code).unwrap_or(WorkspaceContentErrorCode::DatabaseCheckConstraint)
    }
    RepositoryError::NotFound(code) => {
      WorkspaceContentErrorCode::parse(code).unwrap_or(WorkspaceContentErrorCode::DatabaseIdentityInvalid)
    }
    RepositoryError::Validation(_) => WorkspaceContentErrorCode::DatabaseSnapshotInvalid,
    RepositoryError::Storage(_) => WorkspaceContentErrorCode::DatabaseUnavailable,
  };
  error!(
    error_kind,
    cause = code.as_str(),
    reason = code.safe_message(),
    "workspace_content.repository_failed"
  );
  if code.retryable() {
    AuthError::Storage(code.as_str().into())
  } else {
    AuthError::InvalidInput(code.as_str().into())
  }
}
