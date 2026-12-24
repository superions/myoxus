// SPDX-License-Identifier: AGPL-3.0-or-later
//! SQLx persistence for the durable workspace-import aggregate.

use std::collections::{BTreeSet, HashMap};
use std::str::FromStr;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use myoxus_application::auth::{AuthError, AuthResult};
use myoxus_application::doc::PageLifecycleDelta;
use myoxus_application::workspace_export::{WorkspaceExportProvenance, WorkspaceExportProvenancePort};
use myoxus_application::workspace_import::{
  ExistingWorkspaceImportCommitBatch, ExistingWorkspaceImportCommitResult, ExistingWorkspaceOverviewBinding,
  OkfNativeMetadataHints, WorkspaceImportRepository,
};
use myoxus_domain::entities::{DocKind, WorkspaceRole};
use myoxus_domain::ids::{UserId, WorkspaceId, WorkspaceImportId};
use myoxus_domain::permission::WorkspaceAction;
use myoxus_domain::workspace_import::{
  WorkspaceImportCompensation, WorkspaceImportCompensationKind, WorkspaceImportIdMapping, WorkspaceImportMappingKind,
  WorkspaceImportOperation, WorkspaceImportPart, WorkspaceImportPlacementMode, WorkspaceImportProgressStage,
  WorkspaceImportRecord, WorkspaceImportStatus, WorkspaceImportTargetMode,
};
use myoxus_domain::workspace_tags::{WorkspaceTag, WorkspaceTagColorRole};
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Postgres, Row, Transaction};
use tracing::instrument;
use uuid::Uuid;

#[derive(Clone, Debug)]
pub struct PgWorkspaceImportRepository {
  pool: PgPool,
  default_workspace_quota_mb: u64,
}

impl PgWorkspaceImportRepository {
  pub fn new(pool: PgPool) -> Self {
    Self {
      pool,
      default_workspace_quota_mb: 0,
    }
  }

  pub fn with_quota_config(mut self, default_workspace_quota_mb: u64) -> Self {
    self.default_workspace_quota_mb = default_workspace_quota_mb;
    self
  }

  fn storage(error: sqlx::Error) -> AuthError {
    if crate::auth::is_terminal_account_error(&error) {
      return AuthError::NotFound("user".into());
    }
    AuthError::Storage(error.to_string())
  }

  async fn locked_record(
    tx: &mut Transaction<'_, Postgres>,
    import_id: WorkspaceImportId,
  ) -> AuthResult<WorkspaceImportRecord> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
      "{} WHERE id = $1 FOR UPDATE",
      RECORD_SELECT
    )))
    .bind(import_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(Self::storage)?
    .ok_or_else(|| AuthError::NotFound("workspace import".to_string()))?;
    map_record(&row)
  }

  async fn updated_record(
    tx: &mut Transaction<'_, Postgres>,
    import_id: WorkspaceImportId,
  ) -> AuthResult<WorkspaceImportRecord> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!("{} WHERE id = $1", RECORD_SELECT)))
      .bind(import_id)
      .fetch_one(&mut **tx)
      .await
      .map_err(Self::storage)?;
    map_record(&row)
  }
}

#[async_trait]
impl WorkspaceExportProvenancePort for PgWorkspaceImportRepository {
  #[instrument(skip(self))]
  async fn latest_obsidian_provenance(&self, workspace_id: Uuid) -> AuthResult<Vec<WorkspaceExportProvenance>> {
    let rows = sqlx::query(
      r#"
      SELECT mapping.kind, mapping.source_id, mapping.target_id
      FROM workspace_import_id_mappings AS mapping
      JOIN workspace_imports AS import ON import.id = mapping.import_id
      WHERE import.target_workspace_id = $1
        AND import.status = 'succeeded'
        AND import.selected_format = 'obsidian_zip'
      ORDER BY import.updated_at DESC, mapping.kind, mapping.source_id
      "#,
    )
    .bind(workspace_id)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::storage)?;
    let mut seen = std::collections::HashSet::new();
    Ok(
      rows
        .into_iter()
        .filter_map(|row| {
          let kind: String = row.get("kind");
          let target_id = row.get::<Uuid, _>("target_id").to_string();
          seen
            .insert((kind.clone(), target_id.clone()))
            .then(|| WorkspaceExportProvenance {
              kind,
              source_path: row.get("source_id"),
              target_id,
            })
        })
        .collect(),
    )
  }
}

const RECORD_SELECT: &str = r#"
  SELECT id, actor_id, status, selected_format, target_mode, target_folder_id,
         placement_mode, staging_object_key, source_hash,
         source_size_bytes, config_fingerprint, preview, target_workspace_id,
         queued_operation, progress_stage, progress_current, progress_total,
         cancel_requested, error_code, error_message, created_at, updated_at,
         expires_at
  FROM workspace_imports
"#;

const RECORD_COLUMNS: &str = r#"id, actor_id, status, selected_format, target_mode, target_folder_id,
         placement_mode, staging_object_key, source_hash,
         source_size_bytes, config_fingerprint, preview, target_workspace_id,
         queued_operation, progress_stage, progress_current, progress_total,
         cancel_requested, error_code, error_message, created_at, updated_at,
         expires_at"#;

fn target_mode(value: &str) -> AuthResult<WorkspaceImportTargetMode> {
  match value {
    "new_workspace" => Ok(WorkspaceImportTargetMode::NewWorkspace),
    "existing_workspace" => Ok(WorkspaceImportTargetMode::ExistingWorkspace),
    _ => Err(AuthError::Storage(
      "workspace import contains an invalid target_mode".to_string(),
    )),
  }
}

fn placement_mode(value: &str) -> AuthResult<WorkspaceImportPlacementMode> {
  match value {
    "new_subfolder" => Ok(WorkspaceImportPlacementMode::NewSubfolder),
    "direct" => Ok(WorkspaceImportPlacementMode::Direct),
    _ => Err(AuthError::Storage(
      "workspace import contains an invalid placement_mode".to_string(),
    )),
  }
}

fn status(value: &str) -> AuthResult<WorkspaceImportStatus> {
  match value {
    "staged" => Ok(WorkspaceImportStatus::Staged),
    "previewed" => Ok(WorkspaceImportStatus::Previewed),
    "queued" => Ok(WorkspaceImportStatus::Queued),
    "running" => Ok(WorkspaceImportStatus::Running),
    "succeeded" => Ok(WorkspaceImportStatus::Succeeded),
    "failed" => Ok(WorkspaceImportStatus::Failed),
    "cancelled" => Ok(WorkspaceImportStatus::Cancelled),
    "cleanup_required" => Ok(WorkspaceImportStatus::CleanupRequired),
    "expired" => Ok(WorkspaceImportStatus::Expired),
    _ => Err(AuthError::Storage(
      "workspace import contains an invalid status".to_string(),
    )),
  }
}

fn operation(value: Option<String>) -> AuthResult<Option<WorkspaceImportOperation>> {
  value
    .map(|value| match value.as_str() {
      "preview" => Ok(WorkspaceImportOperation::Preview),
      "apply" => Ok(WorkspaceImportOperation::Apply),
      "cleanup" => Ok(WorkspaceImportOperation::Cleanup),
      _ => Err(AuthError::Storage(
        "workspace import contains an invalid operation".to_string(),
      )),
    })
    .transpose()
}

fn progress_stage(value: Option<String>) -> AuthResult<Option<WorkspaceImportProgressStage>> {
  value
    .map(|value| match value.as_str() {
      "validation" => Ok(WorkspaceImportProgressStage::Validation),
      "document_decode" => Ok(WorkspaceImportProgressStage::DocumentDecode),
      "asset_planning" => Ok(WorkspaceImportProgressStage::AssetPlanning),
      "database_planning" => Ok(WorkspaceImportProgressStage::DatabasePlanning),
      "target_creation" => Ok(WorkspaceImportProgressStage::TargetCreation),
      "document_materialization" => Ok(WorkspaceImportProgressStage::DocumentMaterialization),
      "database_materialization" => Ok(WorkspaceImportProgressStage::DatabaseMaterialization),
      "reference_rewrite" => Ok(WorkspaceImportProgressStage::ReferenceRewrite),
      "final_validation" => Ok(WorkspaceImportProgressStage::FinalValidation),
      "publication" => Ok(WorkspaceImportProgressStage::Publication),
      "compensation" => Ok(WorkspaceImportProgressStage::Compensation),
      _ => Err(AuthError::Storage(
        "workspace import contains an invalid progress stage".to_string(),
      )),
    })
    .transpose()
}

fn map_record(row: &sqlx::postgres::PgRow) -> AuthResult<WorkspaceImportRecord> {
  Ok(WorkspaceImportRecord {
    id: row.get("id"),
    actor_id: row.get("actor_id"),
    status: status(row.get::<String, _>("status").as_str())?,
    selected_format: row.get("selected_format"),
    target_mode: target_mode(row.get::<String, _>("target_mode").as_str())?,
    target_folder_id: row.get("target_folder_id"),
    placement_mode: placement_mode(row.get::<String, _>("placement_mode").as_str())?,
    staging_object_key: row.get("staging_object_key"),
    source_hash: row.get("source_hash"),
    source_size_bytes: row.get("source_size_bytes"),
    config_fingerprint: row.get("config_fingerprint"),
    preview: row.get("preview"),
    target_workspace_id: row.get("target_workspace_id"),
    queued_operation: operation(row.get("queued_operation"))?,
    progress_stage: progress_stage(row.get("progress_stage"))?,
    progress_current: row.get("progress_current"),
    progress_total: row.get("progress_total"),
    cancel_requested: row.get("cancel_requested"),
    error_code: row.get("error_code"),
    error_message: row.get("error_message"),
    created_at: row.get("created_at"),
    updated_at: row.get("updated_at"),
    expires_at: row.get("expires_at"),
  })
}

fn map_part(row: &sqlx::postgres::PgRow) -> WorkspaceImportPart {
  WorkspaceImportPart {
    import_id: row.get("import_id"),
    part_number: row.get("part_number"),
    object_key: row.get("object_key"),
    size_bytes: row.get("size_bytes"),
    content_hash: row.get("content_hash"),
    created_at: row.get("created_at"),
  }
}

fn mapping_kind(value: &str) -> AuthResult<WorkspaceImportMappingKind> {
  match value {
    "workspace" => Ok(WorkspaceImportMappingKind::Workspace),
    "document" => Ok(WorkspaceImportMappingKind::Document),
    "database" => Ok(WorkspaceImportMappingKind::Database),
    "view" => Ok(WorkspaceImportMappingKind::View),
    "field" => Ok(WorkspaceImportMappingKind::Field),
    "row" => Ok(WorkspaceImportMappingKind::Row),
    "asset" => Ok(WorkspaceImportMappingKind::Asset),
    _ => Err(AuthError::Storage(
      "workspace import contains an invalid mapping kind".to_string(),
    )),
  }
}

fn compensation_kind(value: &str) -> AuthResult<WorkspaceImportCompensationKind> {
  match value {
    "workspace" => Ok(WorkspaceImportCompensationKind::Workspace),
    "document" => Ok(WorkspaceImportCompensationKind::Document),
    "database" => Ok(WorkspaceImportCompensationKind::Database),
    "asset" => Ok(WorkspaceImportCompensationKind::Asset),
    _ => Err(AuthError::Storage(
      "workspace import contains an invalid compensation kind".to_string(),
    )),
  }
}

fn map_compensation(row: &sqlx::postgres::PgRow) -> AuthResult<WorkspaceImportCompensation> {
  Ok(WorkspaceImportCompensation {
    id: row.get("id"),
    import_id: row.get("import_id"),
    sequence: row.get("sequence"),
    kind: compensation_kind(row.get::<String, _>("kind").as_str())?,
    target_id: row.get("target_id"),
    completed_at: row.get("completed_at"),
    last_error: row.get("last_error"),
    created_at: row.get("created_at"),
  })
}

#[async_trait]
impl WorkspaceImportRepository for PgWorkspaceImportRepository {
  #[instrument(skip(self, record), fields(import_id = %record.id, actor_id = %record.actor_id))]
  async fn create(&self, record: WorkspaceImportRecord) -> AuthResult<WorkspaceImportRecord> {
    sqlx::query(
      r#"
      INSERT INTO workspace_imports (
        id, actor_id, status, selected_format, target_mode, target_folder_id,
        placement_mode, staging_object_key, source_hash,
        source_size_bytes, config_fingerprint, preview, target_workspace_id,
        queued_operation, progress_stage, progress_current, progress_total,
        cancel_requested, error_code, error_message, created_at, updated_at,
        expires_at
      ) VALUES (
        $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14,
        $15, $16, $17, $18, $19, $20, $21, $22, $23
      )
      "#,
    )
    .bind(record.id)
    .bind(record.actor_id)
    .bind(record.status.as_str())
    .bind(&record.selected_format)
    .bind(record.target_mode.as_str())
    .bind(&record.target_folder_id)
    .bind(record.placement_mode.as_str())
    .bind(&record.staging_object_key)
    .bind(&record.source_hash)
    .bind(record.source_size_bytes)
    .bind(&record.config_fingerprint)
    .bind(&record.preview)
    .bind(record.target_workspace_id)
    .bind(record.queued_operation.map(WorkspaceImportOperation::as_str))
    .bind(record.progress_stage.map(WorkspaceImportProgressStage::as_str))
    .bind(record.progress_current)
    .bind(record.progress_total)
    .bind(record.cancel_requested)
    .bind(&record.error_code)
    .bind(&record.error_message)
    .bind(record.created_at)
    .bind(record.updated_at)
    .bind(record.expires_at)
    .execute(&self.pool)
    .await
    .map_err(Self::storage)?;
    Ok(record)
  }

  async fn get(&self, import_id: WorkspaceImportId) -> AuthResult<Option<WorkspaceImportRecord>> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!("{} WHERE id = $1", RECORD_SELECT)))
      .bind(import_id)
      .fetch_optional(&self.pool)
      .await
      .map_err(Self::storage)?;
    row.as_ref().map(map_record).transpose()
  }

  async fn get_for_actor(
    &self,
    import_id: WorkspaceImportId,
    actor_id: UserId,
  ) -> AuthResult<Option<WorkspaceImportRecord>> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
      "{} WHERE id = $1 AND actor_id = $2",
      RECORD_SELECT
    )))
    .bind(import_id)
    .bind(actor_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::storage)?;
    row.as_ref().map(map_record).transpose()
  }

  #[instrument(skip(self, part), fields(import_id = %part.import_id, part_number = part.part_number))]
  async fn upsert_part(&self, actor_id: UserId, part: WorkspaceImportPart) -> AuthResult<WorkspaceImportPart> {
    let row = sqlx::query(
      r#"
      INSERT INTO workspace_import_parts (import_id, part_number, object_key, size_bytes, content_hash)
      SELECT $1, $2, $3, $4, $5
      FROM workspace_imports
      WHERE id = $1 AND actor_id = $6 AND status = 'staged'
      ON CONFLICT (import_id, part_number) DO UPDATE SET
        object_key = EXCLUDED.object_key,
        size_bytes = EXCLUDED.size_bytes,
        content_hash = EXCLUDED.content_hash
      WHERE workspace_import_parts.object_key = EXCLUDED.object_key
        AND workspace_import_parts.size_bytes = EXCLUDED.size_bytes
        AND workspace_import_parts.content_hash = EXCLUDED.content_hash
      RETURNING import_id, part_number, object_key, size_bytes, content_hash, created_at
      "#,
    )
    .bind(part.import_id)
    .bind(part.part_number)
    .bind(&part.object_key)
    .bind(part.size_bytes)
    .bind(&part.content_hash)
    .bind(actor_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::storage)?
    .ok_or_else(|| AuthError::InvalidInput("workspace import part conflicts with durable staging state".to_string()))?;
    Ok(map_part(&row))
  }

  async fn list_parts(&self, import_id: WorkspaceImportId) -> AuthResult<Vec<WorkspaceImportPart>> {
    let rows = sqlx::query(
      r#"
      SELECT import_id, part_number, object_key, size_bytes, content_hash, created_at
      FROM workspace_import_parts WHERE import_id = $1 ORDER BY part_number
      "#,
    )
    .bind(import_id)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::storage)?;
    Ok(rows.iter().map(map_part).collect())
  }

  async fn complete_upload(
    &self,
    import_id: WorkspaceImportId,
    actor_id: UserId,
    source_size_bytes: i64,
    source_hash: &str,
  ) -> AuthResult<WorkspaceImportRecord> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
      r#"
      UPDATE workspace_imports SET
        source_size_bytes = $3, source_hash = $4, updated_at = now()
      WHERE id = $1 AND actor_id = $2 AND status = 'staged'
        AND (source_hash = '' OR (source_hash = $4 AND source_size_bytes = $3))
      RETURNING {}
      "#,
      RECORD_COLUMNS
    )))
    .bind(import_id)
    .bind(actor_id)
    .bind(source_size_bytes)
    .bind(source_hash)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::storage)?
    .ok_or_else(|| AuthError::InvalidInput("workspace import upload cannot be completed".to_string()))?;
    map_record(&row)
  }

  #[instrument(skip(self), fields(import_id = %import_id, operation = operation.as_str()))]
  async fn queue_operation(
    &self,
    import_id: WorkspaceImportId,
    actor_id: Option<UserId>,
    operation: WorkspaceImportOperation,
  ) -> AuthResult<(WorkspaceImportRecord, bool)> {
    let mut tx = self.pool.begin().await.map_err(Self::storage)?;
    let record = Self::locked_record(&mut tx, import_id).await?;
    if actor_id.is_some_and(|actor_id| actor_id != record.actor_id) {
      return Err(AuthError::ActionForbidden);
    }
    // Operator cleanup is an idempotent recovery action. Once compensation
    // completed, a repeated CLI/Admin request returns the durable failed
    // projection without enqueueing another job or reopening terminal state.
    if operation == WorkspaceImportOperation::Cleanup && record.status == WorkspaceImportStatus::Failed {
      tx.commit().await.map_err(Self::storage)?;
      return Ok((record, false));
    }
    if record.queued_operation == Some(operation)
      && matches!(
        record.status,
        WorkspaceImportStatus::Queued | WorkspaceImportStatus::Running
      )
    {
      tx.commit().await.map_err(Self::storage)?;
      return Ok((record, false));
    }
    let allowed = match operation {
      WorkspaceImportOperation::Preview => {
        record.status == WorkspaceImportStatus::Staged
          || (record.status == WorkspaceImportStatus::Failed && record.preview.is_none())
      }
      WorkspaceImportOperation::Apply => {
        record.status == WorkspaceImportStatus::Previewed
          || (record.status == WorkspaceImportStatus::Failed && record.preview.is_some())
      }
      WorkspaceImportOperation::Cleanup => record.status == WorkspaceImportStatus::CleanupRequired,
    };
    if !allowed || !record.status.can_transition_to(WorkspaceImportStatus::Queued) {
      return Err(AuthError::InvalidInput(format!(
        "workspace import operation {} is invalid from {}",
        operation.as_str(),
        record.status.as_str()
      )));
    }
    if operation == WorkspaceImportOperation::Preview && record.source_hash.is_empty() {
      return Err(AuthError::InvalidInput(
        "workspace import upload is incomplete".to_string(),
      ));
    }
    if operation == WorkspaceImportOperation::Apply
      && !record
        .preview
        .as_ref()
        .and_then(|preview| preview.get("applyAllowed"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
      return Err(AuthError::InvalidInput(
        "workspace import preview blocks apply".to_string(),
      ));
    }
    sqlx::query(
      r#"
      UPDATE workspace_imports SET status = 'queued', queued_operation = $2,
        cancel_requested = false, error_code = NULL, error_message = NULL,
        progress_stage = NULL, progress_stage_rank = 0,
        progress_current = 0, progress_total = 0,
        updated_at = now()
      WHERE id = $1
      "#,
    )
    .bind(import_id)
    .bind(operation.as_str())
    .execute(&mut *tx)
    .await
    .map_err(Self::storage)?;
    let record = Self::updated_record(&mut tx, import_id).await?;
    tx.commit().await.map_err(Self::storage)?;
    Ok((record, true))
  }

  async fn restore_after_enqueue_failure(
    &self,
    import_id: WorkspaceImportId,
    operation: WorkspaceImportOperation,
  ) -> AuthResult<()> {
    let restored_status = match operation {
      WorkspaceImportOperation::Preview => "staged",
      WorkspaceImportOperation::Apply => "previewed",
      WorkspaceImportOperation::Cleanup => "cleanup_required",
    };
    let result = sqlx::query(
      r#"
      UPDATE workspace_imports SET status = $3, queued_operation = NULL,
        progress_stage = NULL, progress_stage_rank = 0,
        progress_current = 0, progress_total = 0, updated_at = now()
      WHERE id = $1 AND status = 'queued' AND queued_operation = $2
      "#,
    )
    .bind(import_id)
    .bind(operation.as_str())
    .bind(restored_status)
    .execute(&self.pool)
    .await
    .map_err(Self::storage)?;
    if result.rows_affected() != 1 {
      return Err(AuthError::InvalidInput(
        "workspace import enqueue failure could not restore durable state".to_string(),
      ));
    }
    Ok(())
  }

  async fn claim_operation(
    &self,
    import_id: WorkspaceImportId,
    operation: WorkspaceImportOperation,
  ) -> AuthResult<WorkspaceImportRecord> {
    let mut tx = self.pool.begin().await.map_err(Self::storage)?;
    let record = Self::locked_record(&mut tx, import_id).await?;
    if matches!(
      (operation, record.status),
      (WorkspaceImportOperation::Preview, WorkspaceImportStatus::Previewed)
        | (WorkspaceImportOperation::Apply, WorkspaceImportStatus::Succeeded)
        | (WorkspaceImportOperation::Cleanup, WorkspaceImportStatus::Failed)
        | (_, WorkspaceImportStatus::Cancelled)
    ) {
      tx.commit().await.map_err(Self::storage)?;
      return Ok(record);
    }
    if record.queued_operation != Some(operation) {
      return Err(AuthError::InvalidInput(
        "workspace import worker operation does not match durable state".to_string(),
      ));
    }
    if record.status == WorkspaceImportStatus::Running {
      tx.commit().await.map_err(Self::storage)?;
      return Ok(record);
    }
    if record.status != WorkspaceImportStatus::Queued {
      return Err(AuthError::InvalidInput("workspace import is not queued".to_string()));
    }
    sqlx::query("UPDATE workspace_imports SET status = 'running', updated_at = now() WHERE id = $1")
      .bind(import_id)
      .execute(&mut *tx)
      .await
      .map_err(Self::storage)?;
    let record = Self::updated_record(&mut tx, import_id).await?;
    tx.commit().await.map_err(Self::storage)?;
    Ok(record)
  }

  async fn prepare_operation_replay(
    &self,
    import_id: WorkspaceImportId,
    operation: WorkspaceImportOperation,
  ) -> AuthResult<()> {
    let result = sqlx::query(
      r#"
      UPDATE workspace_imports SET progress_stage = NULL, progress_stage_rank = 0,
        progress_current = 0, progress_total = 0, updated_at = now()
      WHERE id = $1 AND status = 'running' AND queued_operation = $2
        AND (
          $2 <> 'apply'
          OR NOT EXISTS (
            SELECT 1 FROM workspace_import_compensations
            WHERE import_id = $1 AND completed_at IS NULL
          )
        )
      "#,
    )
    .bind(import_id)
    .bind(operation.as_str())
    .execute(&self.pool)
    .await
    .map_err(Self::storage)?;
    if result.rows_affected() != 1 {
      return Err(AuthError::InvalidInput(
        "workspace import retry cannot replay before compensation completes".to_string(),
      ));
    }
    Ok(())
  }

  async fn store_preview(&self, import_id: WorkspaceImportId, preview: Value) -> AuthResult<WorkspaceImportRecord> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
      r#"
      UPDATE workspace_imports SET status = 'previewed', preview = $2,
        queued_operation = NULL, progress_current = progress_total,
        updated_at = now()
      WHERE id = $1 AND status = 'running' AND queued_operation = 'preview'
      RETURNING {}
      "#,
      RECORD_COLUMNS
    )))
    .bind(import_id)
    .bind(preview)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::storage)?
    .ok_or_else(|| AuthError::InvalidInput("workspace import preview transition failed".to_string()))?;
    map_record(&row)
  }

  async fn mark_succeeded(
    &self,
    import_id: WorkspaceImportId,
    workspace_id: WorkspaceId,
    tags: &[myoxus_domain::workspace_tags::WorkspaceTag],
    assignments: &[(Uuid, Vec<Uuid>)],
  ) -> AuthResult<WorkspaceImportRecord> {
    let mut tx = self.pool.begin().await.map_err(Self::storage)?;
    let import = Self::locked_record(&mut tx, import_id).await?;
    if import.status != WorkspaceImportStatus::Running
      || import.queued_operation != Some(WorkspaceImportOperation::Apply)
      || import.actor_id == Uuid::nil()
    {
      return Err(AuthError::InvalidInput(
        "workspace import success transition failed".to_string(),
      ));
    }
    // Catalog and assignments become visible in the same transaction as the
    // hidden workspace. Any failure retains the existing compensation owner.
    crate::workspace_tags::PgWorkspaceTagRepository::import_tags_in_tx(
      &mut tx,
      workspace_id,
      import.actor_id,
      tags,
      assignments,
    )
    .await
    .map_err(|error| AuthError::Storage(error.to_string()))?;
    let published = sqlx::query(
      r#"
      UPDATE workspaces
         SET lifecycle_state = 'active',
             lifecycle_owner_kind = NULL,
             lifecycle_owner_id = NULL,
             updated_at = now()
       WHERE id = $1
         AND owner_user_id = $2
         AND lifecycle_state = 'importing'
         AND lifecycle_owner_kind = 'import'
         AND lifecycle_owner_id = $3
         AND deleted_at IS NULL
      "#,
    )
    .bind(workspace_id)
    .bind(import.actor_id)
    .bind(import_id)
    .execute(&mut *tx)
    .await
    .map_err(Self::storage)?;
    if published.rows_affected() != 1 {
      return Err(AuthError::InvalidInput(
        "workspace import target cannot be published".to_string(),
      ));
    }
    sqlx::query(
      r#"
      INSERT INTO workspace_memberships (workspace_id, user_id, role, status, joined_at)
      VALUES ($1, $2, 'Owner', 'Accepted', now())
      ON CONFLICT (workspace_id, user_id) DO UPDATE SET role = 'Owner', status = 'Accepted'
      "#,
    )
    .bind(workspace_id)
    .bind(import.actor_id)
    .execute(&mut *tx)
    .await
    .map_err(Self::storage)?;
    sqlx::query(
      r#"
      UPDATE workspace_imports SET status = 'succeeded', target_workspace_id = $2,
        queued_operation = NULL, progress_stage = 'publication',
        progress_current = GREATEST(progress_total, 1), progress_total = GREATEST(progress_total, 1),
        updated_at = now()
      WHERE id = $1
      "#,
    )
    .bind(import_id)
    .bind(workspace_id)
    .execute(&mut *tx)
    .await
    .map_err(Self::storage)?;
    let record = Self::updated_record(&mut tx, import_id).await?;
    tx.commit().await.map_err(Self::storage)?;
    Ok(record)
  }

  async fn mark_failed(
    &self,
    import_id: WorkspaceImportId,
    error_code: &str,
    error_message: &str,
    cleanup_required: bool,
  ) -> AuthResult<WorkspaceImportRecord> {
    let target = if cleanup_required { "cleanup_required" } else { "failed" };
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
      r#"
      UPDATE workspace_imports SET status = $2, queued_operation = NULL,
        error_code = $3, error_message = $4, updated_at = now()
      WHERE id = $1 AND status IN ('queued', 'running')
      RETURNING {}
      "#,
      RECORD_COLUMNS
    )))
    .bind(import_id)
    .bind(target)
    .bind(error_code)
    .bind(error_message)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::storage)?
    .ok_or_else(|| AuthError::InvalidInput("workspace import failure transition failed".to_string()))?;
    map_record(&row)
  }

  async fn request_cancel(&self, import_id: WorkspaceImportId, actor_id: UserId) -> AuthResult<WorkspaceImportRecord> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
      r#"
      UPDATE workspace_imports SET
        status = CASE WHEN status = 'running' THEN status ELSE 'cancelled' END,
        cancel_requested = true,
        queued_operation = CASE WHEN status = 'running' THEN queued_operation ELSE NULL END,
        updated_at = now()
      WHERE id = $1 AND actor_id = $2
        AND status IN ('staged', 'previewed', 'queued', 'running')
      RETURNING {}
      "#,
      RECORD_COLUMNS
    )))
    .bind(import_id)
    .bind(actor_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::storage)?
    .ok_or_else(|| AuthError::InvalidInput("workspace import cannot be cancelled".to_string()))?;
    map_record(&row)
  }

  async fn mark_cancelled(&self, import_id: WorkspaceImportId) -> AuthResult<WorkspaceImportRecord> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
      r#"
      UPDATE workspace_imports SET status = 'cancelled', queued_operation = NULL,
        cancel_requested = true, updated_at = now()
      WHERE id = $1 AND status IN ('queued', 'running')
      RETURNING {}
      "#,
      RECORD_COLUMNS
    )))
    .bind(import_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::storage)?
    .ok_or_else(|| AuthError::InvalidInput("workspace import cancel transition failed".to_string()))?;
    map_record(&row)
  }

  async fn complete_cleanup(&self, import_id: WorkspaceImportId) -> AuthResult<WorkspaceImportRecord> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
      r#"
      UPDATE workspace_imports SET status = 'failed', queued_operation = NULL,
        error_code = 'MIX_WORKSPACE_IMPORT_APPLY_BLOCKED',
        error_message = 'workspace import failed; recovery cleanup completed',
        updated_at = now()
      WHERE id = $1 AND status = 'running' AND queued_operation = 'cleanup'
      RETURNING {}
      "#,
      RECORD_COLUMNS
    )))
    .bind(import_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::storage)?
    .ok_or_else(|| AuthError::InvalidInput("workspace import cleanup transition failed".to_string()))?;
    map_record(&row)
  }

  async fn update_progress(
    &self,
    import_id: WorkspaceImportId,
    stage: WorkspaceImportProgressStage,
    current: i64,
    total: i64,
  ) -> AuthResult<()> {
    if current < 0 || total < 0 || current > total {
      return Err(AuthError::InvalidInput(
        "workspace import progress is invalid".to_string(),
      ));
    }
    let result = sqlx::query(
      r#"
      UPDATE workspace_imports SET progress_stage = $2, progress_stage_rank = $5,
        progress_current = $3, progress_total = $4, updated_at = now()
      WHERE id = $1 AND status = 'running'
        AND ($5 > progress_stage_rank OR ($5 = progress_stage_rank AND $3 >= progress_current))
      "#,
    )
    .bind(import_id)
    .bind(stage.as_str())
    .bind(current)
    .bind(total)
    .bind(stage.rank())
    .execute(&self.pool)
    .await
    .map_err(Self::storage)?;
    if result.rows_affected() != 1 {
      return Err(AuthError::InvalidInput(
        "workspace import progress regressed or job is not running".to_string(),
      ));
    }
    Ok(())
  }

  async fn upsert_id_mappings(&self, mappings: &[WorkspaceImportIdMapping]) -> AuthResult<()> {
    let mut tx = self.pool.begin().await.map_err(Self::storage)?;
    for mapping in mappings {
      let row = sqlx::query(
        r#"
        INSERT INTO workspace_import_id_mappings (import_id, kind, source_id, target_id)
        VALUES ($1, $2, $3, $4)
        ON CONFLICT (import_id, kind, source_id) DO UPDATE SET target_id = EXCLUDED.target_id
        WHERE workspace_import_id_mappings.target_id = EXCLUDED.target_id
        RETURNING target_id
        "#,
      )
      .bind(mapping.import_id)
      .bind(mapping.kind.as_str())
      .bind(&mapping.source_id)
      .bind(mapping.target_id)
      .fetch_optional(&mut *tx)
      .await
      .map_err(Self::storage)?;
      if row.is_none() {
        return Err(AuthError::InvalidInput(
          "workspace import id mapping conflicts with the immutable plan".to_string(),
        ));
      }
    }
    tx.commit().await.map_err(Self::storage)
  }

  async fn list_id_mappings(&self, import_id: WorkspaceImportId) -> AuthResult<Vec<WorkspaceImportIdMapping>> {
    let rows = sqlx::query(
      r#"
      SELECT import_id, kind, source_id, target_id, created_at
      FROM workspace_import_id_mappings
      WHERE import_id = $1 ORDER BY kind, source_id
      "#,
    )
    .bind(import_id)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::storage)?;
    rows
      .iter()
      .map(|row| {
        Ok(WorkspaceImportIdMapping {
          import_id: row.get("import_id"),
          kind: mapping_kind(row.get::<String, _>("kind").as_str())?,
          source_id: row.get("source_id"),
          target_id: row.get("target_id"),
          created_at: row.get("created_at"),
        })
      })
      .collect()
  }

  async fn append_compensation(
    &self,
    import_id: WorkspaceImportId,
    sequence: i64,
    kind: WorkspaceImportCompensationKind,
    target_id: &str,
  ) -> AuthResult<WorkspaceImportCompensation> {
    let row = sqlx::query(
      r#"
      INSERT INTO workspace_import_compensations (import_id, sequence, kind, target_id)
      VALUES ($1, $2, $3, $4)
        ON CONFLICT (import_id, kind, target_id) DO UPDATE SET
          completed_at = NULL, last_error = NULL
      RETURNING id, import_id, sequence, kind, target_id, completed_at, last_error, created_at
      "#,
    )
    .bind(import_id)
    .bind(sequence)
    .bind(kind.as_str())
    .bind(target_id)
    .fetch_one(&self.pool)
    .await
    .map_err(Self::storage)?;
    map_compensation(&row)
  }

  async fn pending_compensations(&self, import_id: WorkspaceImportId) -> AuthResult<Vec<WorkspaceImportCompensation>> {
    let rows = sqlx::query(
      r#"
      SELECT id, import_id, sequence, kind, target_id, completed_at, last_error, created_at
      FROM workspace_import_compensations
      WHERE import_id = $1 AND completed_at IS NULL
      ORDER BY sequence DESC
      "#,
    )
    .bind(import_id)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::storage)?;
    rows.iter().map(map_compensation).collect()
  }

  async fn complete_compensation(&self, compensation_id: i64) -> AuthResult<()> {
    sqlx::query("UPDATE workspace_import_compensations SET completed_at = now(), last_error = NULL WHERE id = $1")
      .bind(compensation_id)
      .execute(&self.pool)
      .await
      .map_err(Self::storage)?;
    Ok(())
  }

  async fn fail_compensation(&self, compensation_id: i64, redacted_error: &str) -> AuthResult<()> {
    sqlx::query("UPDATE workspace_import_compensations SET last_error = $2 WHERE id = $1")
      .bind(compensation_id)
      .bind(redacted_error)
      .execute(&self.pool)
      .await
      .map_err(Self::storage)?;
    Ok(())
  }

  async fn cleanup_required_count(&self) -> AuthResult<i64> {
    sqlx::query_scalar("SELECT count(*) FROM workspace_imports WHERE status = 'cleanup_required'")
      .fetch_one(&self.pool)
      .await
      .map_err(Self::storage)
  }

  async fn claim_retention_candidates(
    &self,
    terminal_before: DateTime<Utc>,
    limit: i64,
  ) -> AuthResult<Vec<WorkspaceImportRecord>> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
      r#"
      WITH candidates AS (
        SELECT id
        FROM workspace_imports
        WHERE (
          (status IN ('staged', 'previewed') AND expires_at <= now())
          OR (status IN ('succeeded', 'failed', 'cancelled') AND updated_at <= $1)
          OR (status = 'expired' AND EXISTS (
            SELECT 1 FROM workspace_import_parts WHERE import_id = workspace_imports.id
          ))
        )
        ORDER BY updated_at, id
        FOR UPDATE SKIP LOCKED
        LIMIT $2
      ), expired AS (
        UPDATE workspace_imports AS imports
        SET status = 'expired', queued_operation = NULL,
            error_code = COALESCE(imports.error_code, 'MIX_WORKSPACE_IMPORT_EXPIRED'),
            error_message = COALESCE(imports.error_message, 'workspace import staging retention expired'),
            updated_at = CASE WHEN imports.status = 'expired' THEN imports.updated_at ELSE now() END
        FROM candidates
        WHERE imports.id = candidates.id
        RETURNING imports.*
      )
      SELECT {} FROM expired
      "#,
      RECORD_COLUMNS
    )))
    .bind(terminal_before)
    .bind(limit)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::storage)?;
    rows.iter().map(map_record).collect()
  }

  async fn purge_retained_artifacts(&self, import_id: WorkspaceImportId) -> AuthResult<()> {
    let mut tx = self.pool.begin().await.map_err(Self::storage)?;
    let locked = Self::locked_record(&mut tx, import_id).await?;
    if locked.status != WorkspaceImportStatus::Expired {
      return Err(AuthError::InvalidInput(
        "workspace import artifacts can only be purged after expiry".to_string(),
      ));
    }
    for table in [
      "workspace_import_parts",
      "workspace_import_id_mappings",
      "workspace_import_compensations",
    ] {
      sqlx::query(sqlx::AssertSqlSafe(format!("DELETE FROM {table} WHERE import_id = $1")))
        .bind(import_id)
        .execute(&mut *tx)
        .await
        .map_err(Self::storage)?;
    }
    sqlx::query("UPDATE workspace_imports SET preview = NULL WHERE id = $1")
      .bind(import_id)
      .execute(&mut *tx)
      .await
      .map_err(Self::storage)?;
    tx.commit().await.map_err(Self::storage)
  }

  async fn has_live_overview_for_slot(&self, workspace_id: WorkspaceId, folder_id: Option<&str>) -> AuthResult<bool> {
    sqlx::query_scalar(
      r#"
      SELECT EXISTS(
        SELECT 1
        FROM workspace_overview_documents wod
        JOIN docs d ON d.id = wod.doc_id AND d.workspace_id = wod.workspace_id
        WHERE wod.workspace_id = $1
          AND wod.folder_id IS NOT DISTINCT FROM $2
          AND wod.folder_deleted_at IS NULL
          AND d.doc_kind = 'overview'
          AND d.deleted_at IS NULL
      )
      "#,
    )
    .bind(workspace_id)
    .bind(folder_id)
    .fetch_one(&self.pool)
    .await
    .map_err(Self::storage)
  }

  #[instrument(skip(self, docs, overviews), fields(%workspace_id, %actor_id, doc_count = docs.len(), overview_count = overviews.len()))]
  async fn apply_new_workspace_okf_artifacts(
    &self,
    workspace_id: WorkspaceId,
    actor_id: UserId,
    docs: &[(Uuid, OkfNativeMetadataHints)],
    overviews: &[ExistingWorkspaceOverviewBinding],
  ) -> AuthResult<()> {
    if docs.is_empty() && overviews.is_empty() {
      return Ok(());
    }
    let mut tx = self.pool.begin().await.map_err(Self::storage)?;
    let importing: Option<Uuid> = sqlx::query_scalar(
      "SELECT id FROM workspaces
       WHERE id = $1 AND lifecycle_state = 'importing' AND deleted_at IS NULL
       FOR UPDATE",
    )
    .bind(workspace_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::storage)?;
    if importing.is_none() {
      return Err(AuthError::InvalidInput(
        "workspace import target is no longer in importing state".to_string(),
      ));
    }
    for (doc_id, hints) in docs {
      apply_okf_native_metadata_in_tx(&mut tx, workspace_id, *doc_id, actor_id, hints).await?;
    }
    insert_new_workspace_overviews_in_tx(&mut tx, workspace_id, overviews).await?;
    tx.commit().await.map_err(Self::storage)
  }

  #[instrument(skip(self, overviews), fields(%workspace_id, overview_count = overviews.len()))]
  async fn apply_new_workspace_overview_bindings(
    &self,
    workspace_id: WorkspaceId,
    overviews: &[ExistingWorkspaceOverviewBinding],
  ) -> AuthResult<()> {
    if overviews.is_empty() {
      return Ok(());
    }
    let mut tx = self.pool.begin().await.map_err(Self::storage)?;
    let importing: Option<Uuid> = sqlx::query_scalar(
      "SELECT id FROM workspaces
       WHERE id = $1 AND lifecycle_state = 'importing' AND deleted_at IS NULL
       FOR UPDATE",
    )
    .bind(workspace_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::storage)?;
    if importing.is_none() {
      return Err(AuthError::InvalidInput(
        "workspace import target is no longer in importing state".to_string(),
      ));
    }
    insert_new_workspace_overviews_in_tx(&mut tx, workspace_id, overviews).await?;
    tx.commit().await.map_err(Self::storage)
  }

  #[instrument(skip(self), fields(%workspace_id, %doc_id))]
  async fn unbind_importing_workspace_overview_doc(&self, workspace_id: WorkspaceId, doc_id: Uuid) -> AuthResult<()> {
    sqlx::query(
      r#"
      DELETE FROM workspace_overview_documents AS wod
      USING workspaces AS w
      WHERE wod.workspace_id = $1
        AND wod.doc_id = $2
        AND w.id = wod.workspace_id
        AND w.lifecycle_state = 'importing'
      "#,
    )
    .bind(workspace_id)
    .bind(doc_id)
    .execute(&self.pool)
    .await
    .map_err(Self::storage)?;
    Ok(())
  }

  /// Atomic single-transaction commit for Mode (a) OKF bundle imports into an
  /// active workspace.
  ///
  /// Global lock order:
  /// 1. `workspace_imports` (`FOR UPDATE`)
  /// 2. `workspaces` + `workspace_storage_stats` (`FOR UPDATE` via
  ///    `verify_operation_blob_quota`) + `workspace_effective_roles` (`FOR SHARE`)
  /// 3. `workspace_document_first_create_lock_key` if Organizer doc does not
  ///    yet exist
  /// 4. `{root, organizer}` advisory locks in ascending UUID order
  ///
  /// Never modifies `workspaces.lifecycle_state` or `workspace_memberships`.
  #[instrument(skip(self, batch), fields(import_id = %batch.import_id, target_workspace_id = %batch.target_workspace_id, actor_id = %batch.actor_id))]
  async fn commit_existing_workspace_import(
    &self,
    batch: ExistingWorkspaceImportCommitBatch,
  ) -> AuthResult<ExistingWorkspaceImportCommitResult> {
    let target_ws = batch.target_workspace_id;
    let mut tx = self.pool.begin().await.map_err(Self::storage)?;

    // 1. Lock `workspace_imports` aggregate row.
    let import = Self::locked_record(&mut tx, batch.import_id).await?;
    if import.status != WorkspaceImportStatus::Running
      || import.queued_operation != Some(WorkspaceImportOperation::Apply)
      || import.target_mode != WorkspaceImportTargetMode::ExistingWorkspace
      || import.target_workspace_id != Some(target_ws)
      || import.actor_id != batch.actor_id
      || import.cancel_requested
    {
      return Err(AuthError::InvalidInput(
        "existing-workspace OKF import transition state is invalid".to_string(),
      ));
    }

    // 2. Locate or create the Organizer system document under
    //    `workspace_document_first_create_lock_key` if missing, then acquire
    //    `{root, organizer}` advisory locks in ascending UUID order BEFORE
    //    locking `workspaces` / `workspace_storage_stats` (canonical lock order
    //    matching `SqlxDocStore::save_snapshot` and `move_publication`).
    // 2. Determine the Organizer document ID BEFORE locking `{root, organizer}`
    //    and `workspaces`. Defer any cold-start `INSERT INTO docs` until Step 4
    //    has locked `{root, organizer}` and `workspaces FOR UPDATE` so we never
    //    acquire `workspaces FOR KEY SHARE` ahead of the canonical lock order.
    let organizer_key = format!("db${target_ws}$folders");
    let (organizer_doc_id, organizer_needs_insert) = match sqlx::query_scalar::<_, Uuid>(
      "SELECT id FROM docs
       WHERE workspace_id = $1 AND external_id = $2 AND deleted_at IS NULL",
    )
    .bind(target_ws)
    .bind(&organizer_key)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::storage)?
    {
      Some(existing) => (existing, false),
      None => {
        sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1)::bigint)")
          .bind(
            crate::document_metadata::initial_sync_audit::workspace_document_first_create_lock_key(
              target_ws,
              &organizer_key,
            ),
          )
          .execute(&mut *tx)
          .await
          .map_err(Self::storage)?;
        match sqlx::query_scalar::<_, Uuid>(
          "SELECT id FROM docs
           WHERE workspace_id = $1 AND external_id = $2 AND deleted_at IS NULL",
        )
        .bind(target_ws)
        .bind(&organizer_key)
        .fetch_optional(&mut *tx)
        .await
        .map_err(Self::storage)?
        {
          Some(existing) => (existing, false),
          None => (Uuid::new_v4(), true),
        }
      }
    };

    // 3. Lock `{root, organizer}` in ascending UUID order.
    let lock_ids = BTreeSet::from([target_ws, organizer_doc_id]);
    for locked_doc_id in lock_ids {
      sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1)::bigint)")
        .bind(crate::document_version::edit_capture_state::lock_key(
          target_ws,
          locked_doc_id,
        ))
        .execute(&mut *tx)
        .await
        .map_err(Self::storage)?;
    }

    // 4. Lock `workspaces` + `workspace_storage_stats` and verify combined
    //    blob + Yjs document payload quota, active lifecycle, and active actor
    //    permissions (`users.status = 'active'`).
    let doc_payload_bytes: u64 = batch
      .documents
      .iter()
      .fold(0_u64, |acc, doc| acc.saturating_add(doc.yjs_update.len() as u64));
    crate::workspace_content_operation::operation_control::verify_operation_blob_and_doc_quota(
      &mut tx,
      target_ws,
      &batch.blob_proofs,
      doc_payload_bytes,
      self.default_workspace_quota_mb,
    )
    .await?;

    let is_active: bool = sqlx::query_scalar(
      "SELECT lifecycle_state = 'active' AND deleted_at IS NULL
       FROM workspaces WHERE id = $1",
    )
    .bind(target_ws)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::storage)?
    .unwrap_or(false);
    if !is_active {
      return Err(AuthError::NotFound("workspace".to_string()));
    }

    let role_str: Option<String> = sqlx::query_scalar(
      "SELECT r.role
       FROM workspace_effective_roles r
       JOIN users u ON u.id = r.user_id AND u.status = 'active'
       WHERE r.workspace_id = $1 AND r.user_id = $2
       FOR SHARE OF r, u",
    )
    .bind(target_ws)
    .bind(batch.actor_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::storage)?;
    let role = role_str
      .as_deref()
      .and_then(parse_workspace_role)
      .ok_or(AuthError::ActionForbidden)?;
    if !role.can(WorkspaceAction::CreateDoc)
      || (batch.requires_organize_update && !role.can(WorkspaceAction::OrganizeUpdate))
      || (batch.requires_blobs_write && !role.can(WorkspaceAction::BlobsWrite))
      || (batch.requires_settings_update && !role.can(WorkspaceAction::SettingsUpdate))
    {
      return Err(AuthError::ActionForbidden);
    }

    if organizer_needs_insert {
      sqlx::query(
        r#"
        INSERT INTO docs (
          id, external_id, workspace_id, title, is_workspace_root, doc_kind,
          default_role, created_by, updated_by
        )
        VALUES ($1, $2, $3, '', false, 'system', 'viewer', $4, $4)
        "#,
      )
      .bind(organizer_doc_id)
      .bind(&organizer_key)
      .bind(target_ws)
      .bind(batch.actor_id)
      .execute(&mut *tx)
      .await
      .map_err(Self::storage)?;
    }

    // 5. Load live Organizer state and compute one single batched delta
    //    (verifying target_folder_id still exists and projecting folder
    //    `overviewDocId` atomically).
    let organizer_state = crate::doc::SqlxDocStore::load_full_doc_in_tx(&mut tx, target_ws, organizer_doc_id).await?;
    let organizer_delta =
      myoxus_application::organizer::project_import_placement(&organizer_state, target_ws, &batch.organizer_placement)
        .map_err(|error| AuthError::InvalidInput(format!("organizer import placement failed: {error}")))?;

    // 6. Write docs (`content` + `overview`), `doc_user_permissions` (`Owner`),
    //    `doc_updates`, `page_registration_evidence` (`'registered'`), native
    //    metadata, and `document_graph_index_state` (`'stale'` for content).
    let mut broadcast_deltas: Vec<PageLifecycleDelta> = Vec::with_capacity(batch.documents.len() + 2);
    let mut root_pages: Vec<(String, String, Option<&'static str>)> = Vec::with_capacity(batch.documents.len());
    for doc in &batch.documents {
      let ext_id = doc.doc_id.to_string();
      sqlx::query(
        r#"
        INSERT INTO docs (
          id, external_id, workspace_id, title, meta, is_workspace_root, doc_kind,
          default_role, created_by, updated_by
        )
        VALUES ($1, $2, $3, $4, $5, false, $6, 'viewer', $7, $7)
        "#,
      )
      .bind(doc.doc_id)
      .bind(&ext_id)
      .bind(target_ws)
      .bind(&doc.title)
      .bind(&doc.meta)
      .bind(doc.doc_kind.as_str())
      .bind(batch.actor_id)
      .execute(&mut *tx)
      .await
      .map_err(Self::storage)?;

      sqlx::query("INSERT INTO doc_user_permissions (user_id, doc_id, role) VALUES ($1, $2, 'Owner')")
        .bind(batch.actor_id)
        .bind(doc.doc_id)
        .execute(&mut *tx)
        .await
        .map_err(Self::storage)?;

      let payload_hash = Sha256::digest(&doc.yjs_update).to_vec();
      sqlx::query(
        "INSERT INTO doc_updates (doc_id, workspace_id, payload, sequence, payload_sha256)
         VALUES ($1, $2, $3, 1, $4)",
      )
      .bind(doc.doc_id)
      .bind(target_ws)
      .bind(&doc.yjs_update)
      .bind(payload_hash)
      .execute(&mut *tx)
      .await
      .map_err(Self::storage)?;

      sqlx::query(
        r#"
        INSERT INTO page_registration_evidence (workspace_id, external_id, doc_id, state)
        VALUES ($1, $2, $3, 'registered')
        ON CONFLICT (workspace_id, external_id) DO UPDATE
          SET doc_id = EXCLUDED.doc_id, state = 'registered'
        "#,
      )
      .bind(target_ws)
      .bind(&ext_id)
      .bind(doc.doc_id)
      .execute(&mut *tx)
      .await
      .map_err(Self::storage)?;

      if doc.doc_kind == DocKind::Content {
        apply_okf_native_metadata_in_tx(&mut tx, target_ws, doc.doc_id, batch.actor_id, &doc.native_metadata).await?;
        sqlx::query(
          r#"
          INSERT INTO document_graph_index_state
            (workspace_id, doc_id, stale_state, queued_at, started_at, failed_at, error_code, error_message)
          VALUES ($1, $2, 'stale', NULL, NULL, NULL, NULL, NULL)
          ON CONFLICT (workspace_id, doc_id) DO UPDATE
            SET stale_state = 'stale', failed_at = NULL, error_code = NULL, error_message = NULL
          "#,
        )
        .bind(target_ws)
        .bind(doc.doc_id)
        .execute(&mut *tx)
        .await
        .map_err(Self::storage)?;
        crate::doc::SqlxDocStore::append_doc_updated_outbox(&mut tx, doc.doc_id, target_ws).await?;
      }

      root_pages.push((ext_id, doc.title.clone(), doc.doc_kind.root_projection_kind()));
      broadcast_deltas.push(PageLifecycleDelta {
        doc_id: doc.doc_id,
        sequence: 1,
        delta: doc.yjs_update.clone(),
      });
    }

    // 7. Publish `blobs` catalog rows and update `workspace_storage_stats`.
    crate::workspace_content_operation::operation_control::publish_operation_blob_catalog(
      &mut tx,
      target_ws,
      &batch.blob_proofs,
    )
    .await?;

    // 8. Bind `workspace_overview_documents` (enforcing non-overwrite guard
    //    under lock) and bump `workspaces.overview_revision`.
    for ov in &batch.overviews {
      let occupied: bool = sqlx::query_scalar(
        r#"
        SELECT EXISTS(
          SELECT 1 FROM workspace_overview_documents
          WHERE workspace_id = $1
            AND folder_id IS NOT DISTINCT FROM $2
            AND folder_deleted_at IS NULL
        )
        "#,
      )
      .bind(target_ws)
      .bind(&ov.folder_id)
      .fetch_one(&mut *tx)
      .await
      .map_err(Self::storage)?;
      if occupied {
        return Err(AuthError::InvalidInput(
          "MIX_WORKSPACE_IMPORT_APPLY_BLOCKED: target overview slot is already occupied".to_string(),
        ));
      }
      sqlx::query(
        "INSERT INTO workspace_overview_documents (workspace_id, folder_id, doc_id, doc_kind)
         VALUES ($1, $2, $3, 'overview')",
      )
      .bind(target_ws)
      .bind(&ov.folder_id)
      .bind(ov.doc_id)
      .execute(&mut *tx)
      .await
      .map_err(Self::storage)?;
    }
    if !batch.overviews.is_empty() {
      sqlx::query("UPDATE workspaces SET overview_revision = overview_revision + 1, updated_at = now() WHERE id = $1")
        .bind(target_ws)
        .execute(&mut *tx)
        .await
        .map_err(Self::storage)?;
    }

    // 9. Merge `workspace_tags` by `lower(name)` and insert assignments.
    let mut tag_id_by_lower_name: HashMap<String, Uuid> = HashMap::new();
    let mut touched_tag_ids: BTreeSet<Uuid> = BTreeSet::new();
    let now = Utc::now();
    for spec in &batch.tag_specs {
      let lower_key = spec.name.to_lowercase();
      if tag_id_by_lower_name.contains_key(&lower_key) {
        continue;
      }
      let existing: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM workspace_tags
         WHERE workspace_id = $1 AND archived_at IS NULL AND lower(name) = lower($2)
         ORDER BY id LIMIT 1
         FOR SHARE",
      )
      .bind(target_ws)
      .bind(&spec.name)
      .fetch_optional(&mut *tx)
      .await
      .map_err(Self::storage)?;
      let tag_id = if let Some(existing_id) = existing {
        existing_id
      } else {
        let mut candidate_id = spec.fallback_id;
        let retired = crate::workspace_tags::PgWorkspaceTagRepository::is_retired_id_in_tx(
          &mut tx,
          target_ws,
          &candidate_id.to_string(),
        )
        .await
        .map_err(|error| AuthError::Storage(error.to_string()))?;
        let id_taken: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM workspace_tags WHERE id = $1)")
          .bind(candidate_id)
          .fetch_one(&mut *tx)
          .await
          .map_err(Self::storage)?;
        if retired || id_taken {
          candidate_id = Uuid::new_v4();
        }
        let slug_base = WorkspaceTag::slug_base(&spec.name).unwrap_or_else(|_| "tag".to_string());
        let slug =
          crate::workspace_tags::PgWorkspaceTagRepository::available_slug_in_tx(&mut tx, target_ws, &slug_base)
            .await
            .map_err(|error| AuthError::Storage(error.to_string()))?;
        let color_role = WorkspaceTagColorRole::from_str(&spec.color_role).unwrap_or(WorkspaceTagColorRole::Grey);
        let new_tag = WorkspaceTag {
          id: candidate_id,
          workspace_id: target_ws,
          name: spec.name.clone(),
          slug,
          color_role,
          description: None,
          archived_at: None,
          created_at: now,
          updated_at: now,
          created_by: Some(batch.actor_id),
          updated_by: Some(batch.actor_id),
        };
        crate::workspace_tags::PgWorkspaceTagRepository::insert_tag_in_tx(&mut tx, &new_tag)
          .await
          .map_err(Self::storage)?;
        candidate_id
      };
      tag_id_by_lower_name.insert(lower_key, tag_id);
      touched_tag_ids.insert(tag_id);
    }
    let mut doc_tag_rows: Vec<(Uuid, Vec<Uuid>)> = batch
      .documents
      .iter()
      .filter(|doc| doc.doc_kind == DocKind::Content && !doc.tag_names.is_empty())
      .map(|doc| {
        let mut seen = BTreeSet::new();
        let ids: Vec<Uuid> = doc
          .tag_names
          .iter()
          .filter_map(|name| tag_id_by_lower_name.get(&name.to_lowercase()).copied())
          .filter(|id| seen.insert(*id))
          .collect();
        (doc.doc_id, ids)
      })
      .collect();
    doc_tag_rows.sort_by_key(|(doc_id, _)| *doc_id);
    for (doc_id, tag_ids) in doc_tag_rows {
      for (position, tag_id) in tag_ids.into_iter().enumerate() {
        crate::workspace_tags::PgWorkspaceTagRepository::insert_document_assignment_in_tx(
          &mut tx,
          target_ws,
          doc_id,
          tag_id,
          i32::try_from(position).unwrap_or(i32::MAX),
          Some(batch.actor_id),
        )
        .await
        .map_err(Self::storage)?;
      }
    }

    // 10. Append ONE root `meta.pages` update (including `systemDocKind = "overview"`
    //     and `rootOverviewDocId` when applicable).
    let root_state = crate::doc::SqlxDocStore::load_full_doc_in_tx(&mut tx, target_ws, target_ws).await?;
    let root_delta = yjs::add_pages_to_root_doc_with_kinds_and_overview(
      &[root_state],
      &root_pages,
      batch.root_overview_doc_id.as_deref(),
    )
    .map_err(|error| AuthError::Storage(format!("root meta.pages import update failed: {error}")))?;
    if !root_delta.is_empty() {
      let persisted =
        crate::doc::SqlxDocStore::append_lifecycle_delta(&mut tx, target_ws, target_ws, root_delta).await?;
      broadcast_deltas.push(persisted);
    }

    // 11. Append ONE batched Organizer update.
    if !organizer_delta.is_empty() {
      let persisted =
        crate::doc::SqlxDocStore::append_lifecycle_delta(&mut tx, target_ws, organizer_doc_id, organizer_delta).await?;
      broadcast_deltas.push(persisted);
    }

    // 12. Emit `workspace_doc_broadcast` outbox event covering all CRDT deltas.
    if !broadcast_deltas.is_empty() {
      crate::doc::SqlxDocStore::append_workspace_doc_broadcast_outbox(
        &mut tx,
        batch.import_id,
        target_ws,
        Some(batch.actor_id),
        "okf_bundle_import",
        &broadcast_deltas,
      )
      .await
      .map_err(|error| AuthError::Storage(error.to_string()))?;
    }

    // 13. Transition `workspace_imports` to `succeeded` without ever touching
    //     `workspaces.lifecycle_state` or `workspace_memberships`.
    let record = mark_existing_workspace_import_succeeded(&mut tx, batch.import_id).await?;
    tx.commit().await.map_err(Self::storage)?;

    Ok(ExistingWorkspaceImportCommitResult {
      record,
      touched_tag_ids: touched_tag_ids.into_iter().collect(),
      imported_doc_count: batch.documents.len(),
      imported_asset_count: batch.blob_proofs.len(),
    })
  }
}

async fn mark_existing_workspace_import_succeeded(
  tx: &mut Transaction<'_, Postgres>,
  import_id: WorkspaceImportId,
) -> AuthResult<WorkspaceImportRecord> {
  let row = sqlx::query(sqlx::AssertSqlSafe(format!(
    r#"
    UPDATE workspace_imports
       SET status = 'succeeded',
           queued_operation = NULL,
           progress_stage = 'publication',
           progress_current = GREATEST(progress_total, 1),
           progress_total = GREATEST(progress_total, 1),
           updated_at = now()
     WHERE id = $1
       AND status = 'running'
       AND queued_operation = 'apply'
       AND target_mode = 'existing_workspace'
    RETURNING {}
    "#,
    RECORD_COLUMNS
  )))
  .bind(import_id)
  .fetch_optional(&mut **tx)
  .await
  .map_err(PgWorkspaceImportRepository::storage)?
  .ok_or_else(|| AuthError::InvalidInput("existing-workspace OKF import success transition failed".to_string()))?;
  map_record(&row)
}

fn parse_workspace_role(value: &str) -> Option<WorkspaceRole> {
  match value {
    "External" => Some(WorkspaceRole::External),
    "Reader" => Some(WorkspaceRole::Reader),
    "Commenter" => Some(WorkspaceRole::Commenter),
    "Collaborator" => Some(WorkspaceRole::Collaborator),
    "Manager" => Some(WorkspaceRole::Manager),
    "Admin" => Some(WorkspaceRole::Admin),
    "Owner" => Some(WorkspaceRole::Owner),
    _ => None,
  }
}

/// Apply best-effort native Myoxus document metadata extracted from OKF v0.3
/// standard fields (`type`, `status`, `stale_after`) and `x-myoxus-*` vendor
/// keys (`x-myoxus-document-number`, `x-myoxus-classification`,
/// `x-myoxus-retention-policy`, `x-myoxus-language`, `x-myoxus-audience`,
/// `x-myoxus-native-status`, `x-myoxus-journal-date`).
///
/// Unrecognized or inactive keys are safely skipped so workspace/org defaults
/// materialized on insert remain intact.
async fn apply_okf_native_metadata_in_tx(
  tx: &mut Transaction<'_, Postgres>,
  workspace_id: WorkspaceId,
  doc_id: Uuid,
  actor_id: UserId,
  hints: &OkfNativeMetadataHints,
) -> AuthResult<()> {
  let document_type_id: Option<Uuid> = match hints.document_type_key.as_deref() {
    Some(key) => sqlx::query_scalar(
      "SELECT id FROM document_type_definition
       WHERE is_active AND (lower(key) = lower($1) OR lower(label) = lower($1))
       ORDER BY CASE WHEN lower(key) = lower($1) THEN 0 ELSE 1 END, id
       LIMIT 1",
    )
    .bind(key)
    .fetch_optional(&mut **tx)
    .await
    .map_err(PgWorkspaceImportRepository::storage)?,
    None => None,
  };

  let classification_id: Option<Uuid> = match hints.classification_key.as_deref() {
    Some(key) => sqlx::query_scalar(
      "SELECT id FROM document_classification_definition
       WHERE is_active AND lower(key) = lower($1)
       LIMIT 1",
    )
    .bind(key)
    .fetch_optional(&mut **tx)
    .await
    .map_err(PgWorkspaceImportRepository::storage)?,
    None => None,
  };

  let retention_policy_id: Option<Uuid> = match hints.retention_policy_key.as_deref() {
    Some(key) => sqlx::query_scalar(
      "SELECT id FROM document_retention_policy_definition
       WHERE is_active AND lower(key) = lower($1)
       LIMIT 1",
    )
    .bind(key)
    .fetch_optional(&mut **tx)
    .await
    .map_err(PgWorkspaceImportRepository::storage)?,
    None => None,
  };

  let language_id: Option<Uuid> = match hints.language_key.as_deref() {
    Some(key) => sqlx::query_scalar(
      "SELECT id FROM language_definition
       WHERE is_active AND lower(key) = lower($1)
       LIMIT 1",
    )
    .bind(key)
    .fetch_optional(&mut **tx)
    .await
    .map_err(PgWorkspaceImportRepository::storage)?,
    None => None,
  };

  // Prefer the workspace's (or organization's) active status schema when
  // resolving native or OKF status keys; fall back to the simple schema.
  let preferred_schema_id: Option<Uuid> = sqlx::query_scalar(
    r#"
    SELECT COALESCE(
      (SELECT status_schema_id FROM document_workspace_settings WHERE workspace_id = $1),
      (SELECT status_schema_id FROM organization_document_settings
        WHERE organization_id = document_metadata_effective_organization_id($1)
        LIMIT 1),
      (SELECT id FROM document_status_schema WHERE key = 'simple' AND is_active LIMIT 1)
    )
    "#,
  )
  .bind(workspace_id)
  .fetch_optional(&mut **tx)
  .await
  .map_err(PgWorkspaceImportRepository::storage)?
  .flatten();

  let mut status_id: Option<Uuid> = None;
  if let Some(native_status_key) = hints.native_status_key.as_deref() {
    status_id = sqlx::query_scalar(
      r#"
      SELECT v.id
      FROM document_status_value v
      WHERE v.is_active
        AND lower(v.key) = lower($1)
      ORDER BY CASE WHEN v.schema_id IS NOT DISTINCT FROM $2 THEN 0 ELSE 1 END,
               v.sort_order,
               v.id
      LIMIT 1
      "#,
    )
    .bind(native_status_key)
    .bind(preferred_schema_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(PgWorkspaceImportRepository::storage)?;
  }
  if status_id.is_none()
    && let Some(okf_status) = hints.okf_status.as_deref()
  {
    status_id = sqlx::query_scalar(
      r#"
      SELECT v.id
      FROM document_status_value v
      WHERE v.is_active
        AND v.okf_status = $1
      ORDER BY CASE WHEN v.schema_id IS NOT DISTINCT FROM $2 THEN 0 ELSE 1 END,
               v.sort_order,
               v.id
      LIMIT 1
      "#,
    )
    .bind(okf_status)
    .bind(preferred_schema_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(PgWorkspaceImportRepository::storage)?;
  }

  let has_doc_column_updates = document_type_id.is_some()
    || status_id.is_some()
    || classification_id.is_some()
    || retention_policy_id.is_some()
    || language_id.is_some()
    || hints.document_number.is_some()
    || hints.review_due_at.is_some()
    || hints.journal_date.is_some();

  if has_doc_column_updates {
    sqlx::query(
      r#"
      UPDATE docs
         SET document_type_id = COALESCE($3, document_type_id),
             document_type_source = CASE WHEN $3 IS NOT NULL THEN 'document' ELSE document_type_source END,
             status_id = COALESCE($4, status_id),
             status_source = CASE WHEN $4 IS NOT NULL THEN 'document' ELSE status_source END,
             classification_id = COALESCE($5, classification_id),
             classification_source = CASE WHEN $5 IS NOT NULL THEN 'document' ELSE classification_source END,
             retention_policy_id = COALESCE($6, retention_policy_id),
             retention_policy_source = CASE WHEN $6 IS NOT NULL THEN 'document' ELSE retention_policy_source END,
             language_id = COALESCE($7, language_id),
             language_source = CASE WHEN $7 IS NOT NULL THEN 'document' ELSE language_source END,
             document_number = COALESCE($8, document_number),
             review_due_at = COALESCE($9, review_due_at),
             journal_date = COALESCE($10, journal_date),
             metadata_updated_at = now(),
             metadata_updated_by = $11
       WHERE workspace_id = $1 AND id = $2 AND doc_kind = 'content'
      "#,
    )
    .bind(workspace_id)
    .bind(doc_id)
    .bind(document_type_id)
    .bind(status_id)
    .bind(classification_id)
    .bind(retention_policy_id)
    .bind(language_id)
    .bind(&hints.document_number)
    .bind(hints.review_due_at)
    .bind(hints.journal_date)
    .bind(actor_id)
    .execute(&mut **tx)
    .await
    .map_err(PgWorkspaceImportRepository::storage)?;
  }

  if !hints.audience_keys.is_empty() {
    let lower_keys: Vec<String> = hints.audience_keys.iter().map(|k| k.to_lowercase()).collect();
    let audience_ids: Vec<Uuid> = sqlx::query_scalar(
      "SELECT id FROM document_audience_definition
       WHERE is_active AND lower(key) = ANY($1)
       ORDER BY sort_order, id",
    )
    .bind(&lower_keys)
    .fetch_all(&mut **tx)
    .await
    .map_err(PgWorkspaceImportRepository::storage)?;
    if !audience_ids.is_empty() {
      sqlx::query("DELETE FROM doc_audience_assignment WHERE doc_id = $1")
        .bind(doc_id)
        .execute(&mut **tx)
        .await
        .map_err(PgWorkspaceImportRepository::storage)?;
      for audience_id in audience_ids {
        sqlx::query(
          "INSERT INTO doc_audience_assignment (doc_id, audience_id, source, assigned_by)
           VALUES ($1, $2, 'document', $3)
           ON CONFLICT (doc_id, audience_id) DO NOTHING",
        )
        .bind(doc_id)
        .bind(audience_id)
        .bind(actor_id)
        .execute(&mut **tx)
        .await
        .map_err(PgWorkspaceImportRepository::storage)?;
      }
      sqlx::query("UPDATE docs SET audience_source = 'document' WHERE workspace_id = $1 AND id = $2")
        .bind(workspace_id)
        .bind(doc_id)
        .execute(&mut **tx)
        .await
        .map_err(PgWorkspaceImportRepository::storage)?;
    }
  }
  Ok(())
}

async fn insert_new_workspace_overviews_in_tx(
  tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
  workspace_id: WorkspaceId,
  overviews: &[ExistingWorkspaceOverviewBinding],
) -> AuthResult<()> {
  for overview in overviews {
    sqlx::query(
      r#"
      INSERT INTO workspace_overview_documents (workspace_id, folder_id, doc_id, doc_kind)
      VALUES ($1, $2, $3, 'overview')
      ON CONFLICT (doc_id) DO NOTHING
      "#,
    )
    .bind(workspace_id)
    .bind(&overview.folder_id)
    .bind(overview.doc_id)
    .execute(&mut **tx)
    .await
    .map_err(PgWorkspaceImportRepository::storage)?;
  }
  if !overviews.is_empty() {
    let result = sqlx::query(
      "UPDATE workspaces
       SET overview_revision = overview_revision + 1, updated_at = now()
       WHERE id = $1 AND lifecycle_state = 'importing' AND deleted_at IS NULL",
    )
    .bind(workspace_id)
    .execute(&mut **tx)
    .await
    .map_err(PgWorkspaceImportRepository::storage)?;
    if result.rows_affected() != 1 {
      return Err(AuthError::InvalidInput(
        "workspace import target is no longer in importing state".to_string(),
      ));
    }
  }
  Ok(())
}
