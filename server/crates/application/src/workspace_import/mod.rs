// SPDX-License-Identifier: AGPL-3.0-or-later
//! Account-scoped orchestration for server-backed full-workspace imports.
//!
//! The decoder remains pure in `myoxus-workspace-import`; this module owns
//! authorization, target-id planning and the redacted preview projection.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::Arc;

use crate::auth::{AuthError, AuthResult};
use async_trait::async_trait;
use bytes::Bytes;
use chrono::{Duration, Utc};
use myoxus_domain::entities::DocKind;
use myoxus_domain::ids::{UserId, WorkspaceId, WorkspaceImportId};
use myoxus_domain::workspace_import::{
  WorkspaceImportCompensation, WorkspaceImportCompensationKind, WorkspaceImportIdMapping, WorkspaceImportOperation,
  WorkspaceImportPart, WorkspaceImportPlacementMode, WorkspaceImportProgressStage, WorkspaceImportRecord,
  WorkspaceImportStatus, WorkspaceImportTargetMode,
};
use myoxus_workspace_import::{
  DecodedOmittedObjectCounts, WorkspaceDecoder, WorkspaceImportDiagnostic, WorkspaceImportDiagnosticCode,
  WorkspaceImportDiagnosticSeverity, WorkspaceImportFormat, WorkspaceImportLimits, extract_database_blocks,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map as JsonMap, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::database::import_export::content::snapshot_asset_uri;
use crate::database::{
  DatabaseImportExportService, DeferredCrossDbRelationField, LegacyDatabaseDocumentSource, LegacyDatabaseMigrationPlan,
  NotionDatabaseIdentityPlan, plan_fresh_workspace_legacy_database_migration,
};
use crate::doc::{DocService, DocSpaceKind};
use crate::mime_policy::{MimePolicyConfig, MimePolicyDecision, detect_mime_from_path, evaluate_policy};
use crate::organizer::{CreateOrganizerFolder, CreateOrganizerLink, OrganizerLinkType, OrganizerService};
use crate::permission::{AccessController, PermissionService, WorkspaceResource};
use crate::ports::blob_service::BlobService;
use crate::ports::{BlobStoragePort, BlobWriteRequest};
use crate::worker::WorkQueuePort;
use crate::workspace::WorkspaceStore;
use crate::workspace_tags::WorkspaceTagService;
use crate::{metrics::MetricsCategory, metrics::MetricsService};

mod confluence;
pub mod confluence_body;
mod existing_workspace;
mod notion;
mod obsidian;
mod okf;
pub use confluence::{ConfluenceAssetPlan, ConfluenceDocumentPlan, ConfluenceFolderPlan, ConfluenceWorkspacePlan};
pub use existing_workspace::{
  ExistingWorkspaceImportCommitBatch, ExistingWorkspaceImportCommitResult, ExistingWorkspaceImportDoc,
  ExistingWorkspaceOverviewBinding, ExistingWorkspaceTagMergeSpec,
};
pub use notion::{NotionAssetPlan, NotionDatabasePlan, NotionDocumentPlan, NotionFolderPlan, NotionWorkspacePlan};
pub use obsidian::{
  ObsidianVaultPlan, VaultAssetPlan, VaultClassification, VaultDocumentPlan, VaultFolderPlan, VaultPreservation,
};
pub use okf::{
  MAX_EXISTING_WORKSPACE_IMPORT_BYTES, MAX_EXISTING_WORKSPACE_IMPORT_DOCS, OkfAssetPlan, OkfBundlePlan,
  OkfDocumentPlan, OkfFolderPlan, OkfNativeMetadataHints, OkfPlanningContext,
};

/// Percent-decode UTF-8 archive paths/hrefs safely, refusing NUL bytes and
/// falling back to the original string on invalid UTF-8 sequences.
pub(super) fn percent_decode_safe(input: &str) -> String {
  if !input.as_bytes().contains(&b'%') {
    return input.to_string();
  }
  let Ok(decoded) = urlencoding::decode(input) else {
    return input.to_string();
  };
  if decoded.contains('\0') {
    input.to_string()
  } else {
    decoded.into_owned()
  }
}

/// Post-commit quota cache invalidation port (implemented by `QuotaCache` in
/// infrastructure/API).
#[async_trait]
pub trait WorkspaceQuotaInvalidator: Send + Sync {
  async fn invalidate_usage(&self, workspace_id: WorkspaceId);
}

/// Optional target and format configuration when initiating a workspace import
/// upload session.
#[derive(Debug, Clone, Default)]
pub struct CreateWorkspaceImportUploadOptions {
  pub selected_format: Option<WorkspaceImportFormat>,
  pub target_mode: WorkspaceImportTargetMode,
  pub target_workspace_id: Option<WorkspaceId>,
  pub target_folder_id: Option<String>,
  pub placement_mode: WorkspaceImportPlacementMode,
}

pub const WORKSPACE_IMPORT_QUEUE: &str = "workspace-import";
pub const WORKSPACE_IMPORT_JOB: &str = "workspaceImport.execute";
pub const WORKSPACE_IMPORT_PART_BYTES: usize = 8 * 1024 * 1024;

// Wide `i64` compensation sequence tiers guarantee strictly ordered rollback
// (`ORDER BY sequence DESC`: Database -> RowDoc -> Document -> RecoveryAsset -> Asset -> Workspace)
// without sequence collisions across large archives (`max_rows_per_database = 1M`).
const COMPENSATION_TIER_STRIDE: i64 = 1_000_000_000;
const COMPENSATION_SEQ_ASSET_BASE: i64 = 1_000_000_000;
const COMPENSATION_SEQ_RECOVERY_ASSET_BASE: i64 = 2_000_000_000;
const COMPENSATION_SEQ_DOC_BASE: i64 = 3_000_000_000;
const COMPENSATION_SEQ_ROW_DOC_BASE: i64 = 4_000_000_000;
const COMPENSATION_SEQ_DATABASE_BASE: i64 = 5_000_000_000;

fn checked_compensation_seq(base: i64, offset: usize) -> AuthResult<i64> {
  let offset_i64 = i64::try_from(offset)
    .ok()
    .filter(|&n| n < COMPENSATION_TIER_STRIDE)
    .ok_or_else(|| AuthError::InvalidInput("workspace import compensation sequence overflow".to_string()))?;
  base
    .checked_add(offset_i64)
    .ok_or_else(|| AuthError::InvalidInput("workspace import compensation sequence overflow".to_string()))
}

fn database_apply_error(error: crate::database::DatabaseServiceError) -> AuthError {
  if error.code == crate::database::ERR_STORAGE {
    AuthError::Storage(error.to_string())
  } else {
    AuthError::InvalidInput(error.to_string())
  }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceImportPolicy {
  pub limits: WorkspaceImportLimits,
  pub staging_retention_hours: u64,
  pub job_timeout_seconds: u64,
  pub mime_policy: MimePolicyConfig,
}

impl WorkspaceImportPolicy {
  /// Content-free fingerprint bound to a staged import. A policy change
  /// (including live MIME allowlist, blocklist, or enforcement mode) makes an
  /// unfinished preview stale instead of applying under different limits.
  pub fn fingerprint(&self) -> String {
    let limits = self.limits;
    let material = format!(
      "{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}",
      limits.max_upload_bytes,
      limits.max_expanded_bytes,
      limits.max_archive_entries,
      limits.max_entry_bytes,
      limits.max_compression_ratio,
      limits.max_sqlite_bytes,
      limits.max_document_bytes,
      limits.max_documents,
      limits.max_blocks,
      limits.max_databases,
      limits.max_fields_per_database,
      limits.max_views_per_database,
      limits.max_rows_per_database,
      limits.max_cells_per_database,
      limits.max_assets,
      limits.max_asset_bytes,
      self.staging_retention_hours,
      self.job_timeout_seconds,
    );
    // Conversion and admission semantics are part of the confirmation contract,
    // not just resource limits. Old previews must not apply under changed rules.
    let mut hasher = Sha256::new();
    hasher.update(b"native-selected-embeds-2026-11-13:");
    hasher.update(material.as_bytes());
    hasher.update(b":mime_mode:");
    hasher.update(self.mime_policy.mode.to_string().as_bytes());
    hasher.update(b":mime_allow:");
    hasher.update((self.mime_policy.allowlist.len() as u64).to_le_bytes());
    for entry in &self.mime_policy.allowlist {
      hasher.update((entry.len() as u64).to_le_bytes());
      hasher.update(entry.as_bytes());
    }
    hasher.update(b":mime_block:");
    hasher.update((self.mime_policy.blocklist.len() as u64).to_le_bytes());
    for entry in &self.mime_policy.blocklist {
      hasher.update((entry.len() as u64).to_le_bytes());
      hasher.update(entry.as_bytes());
    }
    hex::encode(hasher.finalize())
  }
}

#[async_trait]
pub trait WorkspaceImportPolicyProvider: Send + Sync {
  async fn current_policy(&self) -> WorkspaceImportPolicy;
}

/// Durable persistence boundary for the import aggregate.
///
/// The repository owns compare-and-transition semantics. Product writes remain
/// behind their existing Workspace, Document, Database and Blob services.
#[async_trait]
pub trait WorkspaceImportRepository: Send + Sync {
  async fn create(&self, record: WorkspaceImportRecord) -> AuthResult<WorkspaceImportRecord>;
  async fn get(&self, import_id: WorkspaceImportId) -> AuthResult<Option<WorkspaceImportRecord>>;
  async fn get_for_actor(
    &self,
    import_id: WorkspaceImportId,
    actor_id: UserId,
  ) -> AuthResult<Option<WorkspaceImportRecord>>;
  async fn upsert_part(&self, actor_id: UserId, part: WorkspaceImportPart) -> AuthResult<WorkspaceImportPart>;
  async fn list_parts(&self, import_id: WorkspaceImportId) -> AuthResult<Vec<WorkspaceImportPart>>;
  async fn complete_upload(
    &self,
    import_id: WorkspaceImportId,
    actor_id: UserId,
    source_size_bytes: i64,
    source_hash: &str,
  ) -> AuthResult<WorkspaceImportRecord>;
  /// Queue exactly one operation. The boolean is true only when a Redis job
  /// must be emitted by the caller.
  async fn queue_operation(
    &self,
    import_id: WorkspaceImportId,
    actor_id: Option<UserId>,
    operation: WorkspaceImportOperation,
  ) -> AuthResult<(WorkspaceImportRecord, bool)>;
  /// Restore the durable pre-queue state if Redis rejects the enqueue. This
  /// prevents an operation from becoming permanently `queued` without a job.
  async fn restore_after_enqueue_failure(
    &self,
    import_id: WorkspaceImportId,
    operation: WorkspaceImportOperation,
  ) -> AuthResult<()>;
  async fn claim_operation(
    &self,
    import_id: WorkspaceImportId,
    operation: WorkspaceImportOperation,
  ) -> AuthResult<WorkspaceImportRecord>;
  /// Reset aggregate progress before replaying an already-running queue
  /// attempt. Product compensation must complete before an apply replay.
  async fn prepare_operation_replay(
    &self,
    import_id: WorkspaceImportId,
    operation: WorkspaceImportOperation,
  ) -> AuthResult<()>;
  async fn store_preview(
    &self,
    import_id: WorkspaceImportId,
    preview: serde_json::Value,
  ) -> AuthResult<WorkspaceImportRecord>;
  async fn mark_succeeded(
    &self,
    import_id: WorkspaceImportId,
    workspace_id: myoxus_domain::ids::WorkspaceId,
    tags: &[myoxus_domain::workspace_tags::WorkspaceTag],
    assignments: &[(Uuid, Vec<Uuid>)],
  ) -> AuthResult<WorkspaceImportRecord>;
  async fn mark_failed(
    &self,
    import_id: WorkspaceImportId,
    error_code: &str,
    error_message: &str,
    cleanup_required: bool,
  ) -> AuthResult<WorkspaceImportRecord>;
  async fn request_cancel(&self, import_id: WorkspaceImportId, actor_id: UserId) -> AuthResult<WorkspaceImportRecord>;
  async fn mark_cancelled(&self, import_id: WorkspaceImportId) -> AuthResult<WorkspaceImportRecord>;
  /// Complete operator recovery without retaining a cleanup-required state.
  async fn complete_cleanup(&self, import_id: WorkspaceImportId) -> AuthResult<WorkspaceImportRecord>;
  async fn update_progress(
    &self,
    import_id: WorkspaceImportId,
    stage: WorkspaceImportProgressStage,
    current: i64,
    total: i64,
  ) -> AuthResult<()>;
  async fn upsert_id_mappings(&self, mappings: &[WorkspaceImportIdMapping]) -> AuthResult<()>;
  async fn list_id_mappings(&self, import_id: WorkspaceImportId) -> AuthResult<Vec<WorkspaceImportIdMapping>>;
  async fn append_compensation(
    &self,
    import_id: WorkspaceImportId,
    sequence: i64,
    kind: WorkspaceImportCompensationKind,
    target_id: &str,
  ) -> AuthResult<WorkspaceImportCompensation>;
  async fn pending_compensations(&self, import_id: WorkspaceImportId) -> AuthResult<Vec<WorkspaceImportCompensation>>;
  async fn complete_compensation(&self, compensation_id: i64) -> AuthResult<()>;
  async fn fail_compensation(&self, compensation_id: i64, redacted_error: &str) -> AuthResult<()>;
  /// Current operator-actionable cleanup backlog. This excludes ordinary
  /// failed/expired imports that retention can purge automatically.
  async fn cleanup_required_count(&self) -> AuthResult<i64>;
  /// Atomically expire safe terminal/staged records and include expired records
  /// whose durable staging metadata still requires deletion.
  async fn claim_retention_candidates(
    &self,
    terminal_before: chrono::DateTime<Utc>,
    limit: i64,
  ) -> AuthResult<Vec<WorkspaceImportRecord>>;
  /// Remove import-only artifacts after protected object deletion succeeds.
  async fn purge_retained_artifacts(&self, import_id: WorkspaceImportId) -> AuthResult<()>;
  /// Check whether the workspace root (`folder_id = None`) or a specific
  /// Organizer folder (`folder_id = Some(id)`) currently has a live overview
  /// document (`workspace_overview_documents WHERE folder_deleted_at IS NULL`).
  async fn has_live_overview_for_slot(&self, _workspace_id: WorkspaceId, _folder_id: Option<&str>) -> AuthResult<bool> {
    Ok(false)
  }
  /// Apply best-effort native OKF metadata and `workspace_overview_documents`
  /// bindings inside a hidden (`lifecycle_state = 'importing'`) Mode (c)
  /// workspace immediately before publication.
  async fn apply_new_workspace_okf_artifacts(
    &self,
    _workspace_id: WorkspaceId,
    _actor_id: UserId,
    _docs: &[(Uuid, OkfNativeMetadataHints)],
    _overviews: &[ExistingWorkspaceOverviewBinding],
  ) -> AuthResult<()> {
    Ok(())
  }
  /// Persist `workspace_overview_documents` bindings and bump
  /// `workspaces.overview_revision` inside a hidden (`lifecycle_state = 'importing'`)
  /// workspace before Organizer/root CRDT updates.
  async fn apply_new_workspace_overview_bindings(
    &self,
    _workspace_id: WorkspaceId,
    _overviews: &[ExistingWorkspaceOverviewBinding],
  ) -> AuthResult<()> {
    Ok(())
  }
  /// Remove any `workspace_overview_documents` row referencing `doc_id` inside
  /// a hidden (`lifecycle_state = 'importing'`) workspace so rollback
  /// compensation can hard-delete imported overview documents without tripping
  /// `workspace_overview_documents_doc_fk` (`ON DELETE NO ACTION`).
  async fn unbind_importing_workspace_overview_doc(&self, _workspace_id: WorkspaceId, _doc_id: Uuid) -> AuthResult<()> {
    Ok(())
  }
  /// Commit a Mode (a) OKF bundle import into an active existing workspace in
  /// **one single PostgreSQL transaction** under canonical lock order, never
  /// modifying `workspaces.lifecycle_state` or `workspace_memberships`.
  async fn commit_existing_workspace_import(
    &self,
    _batch: ExistingWorkspaceImportCommitBatch,
  ) -> AuthResult<ExistingWorkspaceImportCommitResult> {
    Err(AuthError::Storage(
      "existing-workspace OKF import commit repository is not configured".to_string(),
    ))
  }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceImportObjectCounts {
  pub documents: usize,
  pub assets: usize,
  pub databases: usize,
  pub fields: usize,
  pub rows: usize,
  pub cells: usize,
  pub views: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceImportTargetPlan {
  pub workspace_id: Uuid,
  pub document_ids: Vec<Uuid>,
  pub asset_ids: Vec<Uuid>,
  pub database_ids: Vec<Uuid>,
  #[serde(default)]
  pub tag_ids: Vec<Uuid>,
  #[serde(default)]
  pub vault: Option<ObsidianVaultPlan>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub okf: Option<OkfBundlePlan>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub notion: Option<NotionWorkspacePlan>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub confluence: Option<ConfluenceWorkspacePlan>,
}

/// Redacted preview projection. Raw document updates, archive names, SQLite
/// rows, asset bytes and cell values are intentionally absent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceImportPreview {
  pub import_id: WorkspaceImportId,
  pub detected_format: WorkspaceImportFormat,
  /// Source root interpretation selected for this immutable preview.
  pub source_root: String,
  pub proposed_workspace_title: String,
  pub counts: WorkspaceImportObjectCounts,
  pub omitted_counts: DecodedOmittedObjectCounts,
  pub target_plan: WorkspaceImportTargetPlan,
  pub diagnostics: Vec<WorkspaceImportDiagnostic>,
  pub source_hash: String,
  pub config_fingerprint: String,
  /// Fingerprint of the immutable source, selected format, conversion policy
  /// and deterministic target plan accepted by Apply.
  #[serde(default)]
  pub plan_fingerprint: String,
  pub apply_allowed: bool,
}

#[derive(Debug, Clone)]
pub struct WorkspaceImportPreviewService {
  limits: WorkspaceImportLimits,
}

impl WorkspaceImportPreviewService {
  pub const fn new(limits: WorkspaceImportLimits) -> Self {
    Self { limits }
  }

  /// Fully decode and plan one staged import without creating any product
  /// entity. Actor and immutable source/config fingerprints are checked before
  /// the staged path is opened.
  pub fn preview_staged(
    &self,
    actor: UserId,
    record: &WorkspaceImportRecord,
    staged_path: impl AsRef<Path>,
  ) -> Result<WorkspaceImportPreview, WorkspaceImportDiagnostic> {
    self.preview_staged_with_context(actor, record, staged_path, &OkfPlanningContext::default())
  }

  /// Decode and plan one staged import with live-workspace context (used for
  /// Mode (a) existing-workspace OKF bundle imports).
  pub fn preview_staged_with_context(
    &self,
    actor: UserId,
    record: &WorkspaceImportRecord,
    staged_path: impl AsRef<Path>,
    okf_context: &OkfPlanningContext,
  ) -> Result<WorkspaceImportPreview, WorkspaceImportDiagnostic> {
    if record.actor_id != actor {
      return Err(blocking(
        WorkspaceImportDiagnosticCode::MixWorkspaceImportPermissionDenied,
        "workspace import is owned by another account",
      ));
    }
    if record.expires_at <= Utc::now() || record.status == WorkspaceImportStatus::Expired {
      return Err(blocking(
        WorkspaceImportDiagnosticCode::MixWorkspaceImportExpired,
        "workspace import staging record has expired",
      ));
    }
    let is_staged = record.status == WorkspaceImportStatus::Staged;
    let is_preview_worker = record.status == WorkspaceImportStatus::Running
      && record.queued_operation == Some(WorkspaceImportOperation::Preview);
    if !is_staged && !is_preview_worker {
      return Err(blocking(
        WorkspaceImportDiagnosticCode::MixWorkspaceImportApplyBlocked,
        "workspace import is not in the staged state",
      ));
    }
    if record.source_hash.trim().is_empty() || record.config_fingerprint.trim().is_empty() {
      return Err(blocking(
        WorkspaceImportDiagnosticCode::MixWorkspaceImportApplyBlocked,
        "workspace import staging fingerprints are incomplete",
      ));
    }

    let selected_format = selected_format(record).map_err(|_| {
      blocking(
        WorkspaceImportDiagnosticCode::MixWorkspaceImportFormatUnsupported,
        "workspace import selected format is invalid",
      )
    })?;
    let decoded = WorkspaceDecoder::new(self.limits).decode_path_as(staged_path, selected_format)?;
    let database_sources = decoded
      .documents
      .iter()
      .map(|document| {
        extract_database_blocks(document).map(|blocks| LegacyDatabaseDocumentSource {
          source_document_id: document.source_id.clone(),
          blocks,
        })
      })
      .collect::<Result<Vec<_>, _>>()?;
    let database_plan = plan_fresh_workspace_legacy_database_migration(record.id, &database_sources, self.limits);
    Ok(build_preview_with_context_and_limits(
      record,
      &decoded,
      database_plan,
      okf_context,
      self.limits,
    ))
  }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceImportUpload {
  pub import_id: WorkspaceImportId,
  pub part_size_bytes: usize,
  pub max_part_count: usize,
  pub expires_at: chrono::DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceImportWorkerEnvelope {
  pub import_id: WorkspaceImportId,
  pub actor_id: UserId,
  pub operation: WorkspaceImportOperation,
}

/// Durable orchestration for upload, preview, apply, cancellation and cleanup.
#[derive(Clone)]
pub struct WorkspaceImportService {
  repository: Arc<dyn WorkspaceImportRepository>,
  staging: Arc<dyn BlobStoragePort>,
  blobs: Arc<BlobService>,
  workspaces: Arc<dyn WorkspaceStore>,
  documents: DocService,
  databases: Arc<DatabaseImportExportService>,
  queue: Arc<dyn WorkQueuePort>,
  policy: Arc<dyn WorkspaceImportPolicyProvider>,
  permissions: Option<Arc<PermissionService>>,
  tags: Option<Arc<WorkspaceTagService>>,
  quota_invalidator: Option<Arc<dyn WorkspaceQuotaInvalidator>>,
  metrics: Arc<std::sync::RwLock<Option<Arc<MetricsService>>>>,
}

impl WorkspaceImportService {
  #[allow(clippy::too_many_arguments)]
  pub fn new(
    repository: Arc<dyn WorkspaceImportRepository>,
    staging: Arc<dyn BlobStoragePort>,
    blobs: Arc<BlobService>,
    workspaces: Arc<dyn WorkspaceStore>,
    documents: DocService,
    databases: Arc<DatabaseImportExportService>,
    queue: Arc<dyn WorkQueuePort>,
    policy: Arc<dyn WorkspaceImportPolicyProvider>,
  ) -> Self {
    Self {
      repository,
      staging,
      blobs,
      workspaces,
      documents,
      databases,
      queue,
      policy,
      permissions: None,
      tags: None,
      quota_invalidator: None,
      metrics: Arc::new(std::sync::RwLock::new(None)),
    }
  }

  pub fn with_permissions(mut self, permissions: Arc<PermissionService>) -> Self {
    self.permissions = Some(permissions);
    self
  }

  pub fn with_tags(mut self, tags: Arc<WorkspaceTagService>) -> Self {
    self.tags = Some(tags);
    self
  }

  pub fn with_quota_invalidator(mut self, invalidator: Arc<dyn WorkspaceQuotaInvalidator>) -> Self {
    self.quota_invalidator = Some(invalidator);
    self
  }

  pub fn set_metrics_service(&self, metrics: Arc<MetricsService>) {
    if let Ok(mut slot) = self.metrics.write() {
      *slot = Some(metrics);
    }
  }

  fn record_metric(&self, name: &str, labels: &[(&str, &str)], delta: f64) {
    let metrics = self.metrics.read().ok().and_then(|slot| slot.clone());
    let Some(metrics) = metrics else {
      return;
    };
    let mut values = JsonMap::with_capacity(labels.len());
    for (key, value) in labels {
      values.insert((*key).to_string(), Value::String((*value).to_string()));
    }
    metrics.record_with(MetricsCategory::Workspace, name, values, delta);
  }

  /// Record queue observations supplied by the existing BullMQ worker. Labels
  /// are bounded enums only; import ids and filenames are deliberately absent.
  pub fn record_worker_observation(
    &self,
    operation: WorkspaceImportOperation,
    status: Option<WorkspaceImportStatus>,
    duration_ms: f64,
    queue_latency_ms: f64,
    retried: bool,
  ) {
    let operation = operation.as_str();
    self.record_metric(
      "workspace_import_operation_duration_ms_sum",
      &[("operation", operation)],
      duration_ms,
    );
    self.record_metric(
      "workspace_import_operation_duration_ms_count",
      &[("operation", operation)],
      1.0,
    );
    self.record_metric(
      "workspace_import_queue_latency_ms_sum",
      &[("operation", operation)],
      queue_latency_ms.max(0.0),
    );
    self.record_metric(
      "workspace_import_queue_latency_ms_count",
      &[("operation", operation)],
      1.0,
    );
    if retried {
      self.record_metric("workspace_import_retries_total", &[("operation", operation)], 1.0);
    }
    if let Some(status) = status.filter(|status| {
      matches!(
        status,
        WorkspaceImportStatus::Succeeded
          | WorkspaceImportStatus::Failed
          | WorkspaceImportStatus::Cancelled
          | WorkspaceImportStatus::CleanupRequired
          | WorkspaceImportStatus::Expired
      )
    }) {
      self.record_metric(
        "workspace_import_jobs_terminal_total",
        &[("operation", operation), ("status", status.as_str())],
        1.0,
      );
      if status == WorkspaceImportStatus::CleanupRequired {
        self.record_metric("workspace_import_cleanup_required_total", &[], 1.0);
      }
    }
  }

  pub async fn current_policy(&self) -> WorkspaceImportPolicy {
    self.policy.current_policy().await
  }

  #[tracing::instrument(skip(self), fields(%actor_id))]
  pub async fn create_upload(&self, actor_id: UserId) -> AuthResult<WorkspaceImportUpload> {
    self.create_upload_as(actor_id, None).await
  }

  pub async fn create_upload_as(
    &self,
    actor_id: UserId,
    selected_format: Option<WorkspaceImportFormat>,
  ) -> AuthResult<WorkspaceImportUpload> {
    self
      .create_upload_with_options(
        actor_id,
        CreateWorkspaceImportUploadOptions {
          selected_format,
          ..CreateWorkspaceImportUploadOptions::default()
        },
      )
      .await
  }

  #[tracing::instrument(skip(self, options), fields(%actor_id, target_mode = options.target_mode.as_str()))]
  pub async fn create_upload_with_options(
    &self,
    actor_id: UserId,
    options: CreateWorkspaceImportUploadOptions,
  ) -> AuthResult<WorkspaceImportUpload> {
    if options.selected_format.is_some_and(|format| {
      !matches!(
        format,
        WorkspaceImportFormat::ObsidianZip
          | WorkspaceImportFormat::OkfBundle
          | WorkspaceImportFormat::NotionZip
          | WorkspaceImportFormat::ConfluenceZip
      )
    }) {
      return Err(AuthError::InvalidInput(
        "explicit workspace import format is unsupported".to_string(),
      ));
    }
    let normalized_folder_id = options
      .target_folder_id
      .as_deref()
      .map(str::trim)
      .filter(|value| !value.is_empty())
      .map(str::to_owned);
    match options.target_mode {
      WorkspaceImportTargetMode::NewWorkspace => {
        if options.target_workspace_id.is_some() || normalized_folder_id.is_some() {
          return Err(AuthError::InvalidInput(
            "targetWorkspaceId and targetFolderId are only allowed when targetMode is existing_workspace".to_string(),
          ));
        }
      }
      WorkspaceImportTargetMode::ExistingWorkspace => {
        if options.selected_format != Some(WorkspaceImportFormat::OkfBundle) {
          return Err(AuthError::InvalidInput(
            "existing_workspace targetMode is only supported for okf_bundle imports".to_string(),
          ));
        }
        let target_workspace_id = options.target_workspace_id.ok_or_else(|| {
          AuthError::InvalidInput("existing_workspace targetMode requires targetWorkspaceId".to_string())
        })?;
        let workspace = self
          .workspaces
          .get_workspace(target_workspace_id)
          .await?
          .ok_or_else(|| AuthError::NotFound("workspace".to_string()))?;
        if workspace.deleted_at.is_some() {
          return Err(AuthError::NotFound("workspace".to_string()));
        }
        if let Some(permissions) = &self.permissions {
          let resource = WorkspaceResource {
            user_id: actor_id,
            workspace_id: target_workspace_id,
          };
          permissions
            .assert(&resource, myoxus_domain::permission::WorkspaceAction::CreateDoc)
            .await?;
          if options.placement_mode == WorkspaceImportPlacementMode::NewSubfolder || normalized_folder_id.is_some() {
            permissions
              .assert(&resource, myoxus_domain::permission::WorkspaceAction::OrganizeUpdate)
              .await?;
          }
        }
        if let Some(folder_id) = normalized_folder_id.as_deref() {
          let organizer = OrganizerService::new(self.documents.clone());
          let snapshot = organizer
            .snapshot(target_workspace_id)
            .await
            .map_err(|error| AuthError::InvalidInput(format!("target folder cannot be verified: {error}")))?;
          if snapshot.folder(folder_id).is_none() {
            return Err(AuthError::NotFound("target folder".to_string()));
          }
        }
      }
    }

    let now = Utc::now();
    let policy = self.current_policy().await;
    let import_id = Uuid::new_v4();
    let retention_hours = i64::try_from(policy.staging_retention_hours).unwrap_or(i64::MAX);
    let expires_at = now + Duration::hours(retention_hours.max(1));
    self
      .repository
      .create(WorkspaceImportRecord {
        id: import_id,
        actor_id,
        status: WorkspaceImportStatus::Staged,
        selected_format: options.selected_format.map(format_name).unwrap_or("auto").to_string(),
        target_mode: options.target_mode,
        target_folder_id: normalized_folder_id,
        placement_mode: options.placement_mode,
        staging_object_key: format!("workspace-import/{actor_id}/{import_id}"),
        source_hash: String::new(),
        source_size_bytes: 0,
        config_fingerprint: policy.fingerprint(),
        preview: None,
        target_workspace_id: options.target_workspace_id,
        queued_operation: None,
        progress_stage: None,
        progress_current: 0,
        progress_total: 0,
        cancel_requested: false,
        error_code: None,
        error_message: None,
        created_at: now,
        updated_at: now,
        expires_at,
      })
      .await?;
    Ok(WorkspaceImportUpload {
      import_id,
      part_size_bytes: WORKSPACE_IMPORT_PART_BYTES,
      max_part_count: usize::try_from(policy.limits.max_upload_bytes)
        .unwrap_or(usize::MAX)
        .div_ceil(WORKSPACE_IMPORT_PART_BYTES),
      expires_at,
    })
  }

  /// Persist one bounded, authenticated upload part. HTTP signature validation
  /// occurs before this method; account ownership is checked again here.
  #[tracing::instrument(skip(self, body), fields(%actor_id, %import_id, part_number, size = body.len()))]
  pub async fn upload_part(
    &self,
    actor_id: UserId,
    import_id: WorkspaceImportId,
    part_number: i32,
    declared_hash: &str,
    body: Bytes,
  ) -> AuthResult<WorkspaceImportPart> {
    if part_number < 1 || body.is_empty() || body.len() > WORKSPACE_IMPORT_PART_BYTES {
      return Err(AuthError::InvalidInput(
        "workspace import part size or number is invalid".to_string(),
      ));
    }
    let record = self
      .repository
      .get_for_actor(import_id, actor_id)
      .await?
      .ok_or(AuthError::ActionForbidden)?;
    let policy = self.policy_for(&record).await?;
    if record.status != WorkspaceImportStatus::Staged || record.expires_at <= Utc::now() {
      return Err(AuthError::InvalidInput(
        "workspace import is not accepting upload parts".to_string(),
      ));
    }
    if body.len() as u64 > policy.limits.max_upload_bytes {
      return Err(AuthError::InvalidInput(
        WorkspaceImportDiagnosticCode::MixWorkspaceImportUploadLimit
          .as_str()
          .to_string(),
      ));
    }
    let content_hash = hex::encode(Sha256::digest(&body));
    if content_hash != declared_hash {
      return Err(AuthError::InvalidInput(
        "workspace import part hash does not match".to_string(),
      ));
    }
    let object_key = format!("{}/parts/{part_number}", record.staging_object_key);
    self
      .staging
      .write_blob(BlobWriteRequest {
        key: object_key.clone(),
        content_type: Some("application/octet-stream".to_string()),
        body: body.clone(),
      })
      .await
      .map_err(|error| AuthError::Storage(error.to_string()))?;
    self
      .repository
      .upsert_part(
        actor_id,
        WorkspaceImportPart {
          import_id,
          part_number,
          object_key,
          size_bytes: body.len() as i64,
          content_hash,
          created_at: Utc::now(),
        },
      )
      .await
  }

  #[tracing::instrument(skip(self), fields(%actor_id, %import_id, expected_size_bytes))]
  pub async fn complete_upload(
    &self,
    actor_id: UserId,
    import_id: WorkspaceImportId,
    expected_size_bytes: i64,
    expected_hash: &str,
  ) -> AuthResult<WorkspaceImportRecord> {
    let record = self
      .repository
      .get_for_actor(import_id, actor_id)
      .await?
      .ok_or(AuthError::ActionForbidden)?;
    let policy = self.policy_for(&record).await?;
    if expected_size_bytes <= 0 || expected_size_bytes as u64 > policy.limits.max_upload_bytes {
      return Err(AuthError::InvalidInput(
        "workspace import upload exceeds the configured limit".to_string(),
      ));
    }
    if record.status != WorkspaceImportStatus::Staged {
      return Err(AuthError::InvalidInput(
        "workspace import upload is not staged".to_string(),
      ));
    }
    let parts = self.repository.list_parts(import_id).await?;
    if parts.is_empty()
      || parts
        .iter()
        .enumerate()
        .any(|(index, part)| part.part_number != index as i32 + 1)
    {
      return Err(AuthError::InvalidInput(
        "workspace import upload parts are not contiguous".to_string(),
      ));
    }
    let mut hasher = Sha256::new();
    let mut size = 0_i64;
    for part in &parts {
      let response = self
        .staging
        .read_blob(&part.object_key)
        .await
        .map_err(|error| AuthError::Storage(error.to_string()))?;
      if response.data.len() as i64 != part.size_bytes
        || hex::encode(Sha256::digest(&response.data)) != part.content_hash
      {
        return Err(AuthError::InvalidInput(
          "workspace import staged part verification failed".to_string(),
        ));
      }
      size = size
        .checked_add(part.size_bytes)
        .ok_or_else(|| AuthError::InvalidInput("workspace import size overflow".to_string()))?;
      hasher.update(&response.data);
    }
    if size != expected_size_bytes || hex::encode(hasher.finalize()) != expected_hash {
      return Err(AuthError::InvalidInput(
        "workspace import whole-file fingerprint does not match".to_string(),
      ));
    }
    let record = self
      .repository
      .complete_upload(import_id, actor_id, size, expected_hash)
      .await?;
    self.record_metric("workspace_import_staged_bytes_total", &[], size as f64);
    Ok(record)
  }

  pub async fn status(&self, actor_id: UserId, import_id: WorkspaceImportId) -> AuthResult<WorkspaceImportRecord> {
    self
      .repository
      .get_for_actor(import_id, actor_id)
      .await?
      .ok_or(AuthError::ActionForbidden)
  }

  /// Privileged local-operator lookup used by `myoxus-cli`. Account-scoped API
  /// callers must use [`Self::status`] so ownership remains enforced.
  pub async fn operator_status(&self, import_id: WorkspaceImportId) -> AuthResult<WorkspaceImportRecord> {
    self
      .repository
      .get(import_id)
      .await?
      .ok_or_else(|| AuthError::NotFound("workspace import".to_string()))
  }

  pub async fn queue_preview(
    &self,
    actor_id: UserId,
    import_id: WorkspaceImportId,
  ) -> AuthResult<WorkspaceImportRecord> {
    let record = self.status(actor_id, import_id).await?;
    self.policy_for(&record).await?;
    self
      .queue_operation(import_id, Some(actor_id), WorkspaceImportOperation::Preview)
      .await
  }

  pub async fn queue_apply(&self, actor_id: UserId, import_id: WorkspaceImportId) -> AuthResult<WorkspaceImportRecord> {
    let record = self.status(actor_id, import_id).await?;
    self.policy_for(&record).await?;
    self
      .queue_operation(import_id, Some(actor_id), WorkspaceImportOperation::Apply)
      .await
  }

  pub async fn retry_cleanup(&self, import_id: WorkspaceImportId) -> AuthResult<WorkspaceImportRecord> {
    self
      .queue_operation(import_id, None, WorkspaceImportOperation::Cleanup)
      .await
  }

  async fn queue_operation(
    &self,
    import_id: WorkspaceImportId,
    actor_id: Option<UserId>,
    operation: WorkspaceImportOperation,
  ) -> AuthResult<WorkspaceImportRecord> {
    let (record, should_enqueue) = self.repository.queue_operation(import_id, actor_id, operation).await?;
    if should_enqueue
      && let Err(error) = self
        .queue
        .add_job(
          WORKSPACE_IMPORT_QUEUE,
          WORKSPACE_IMPORT_JOB,
          serde_json::to_value(WorkspaceImportWorkerEnvelope {
            import_id,
            actor_id: record.actor_id,
            operation,
          })
          .map_err(|error| AuthError::Storage(error.to_string()))?,
          Some(3),
          None,
        )
        .await
    {
      self
        .repository
        .restore_after_enqueue_failure(import_id, operation)
        .await?;
      return Err(error);
    }
    Ok(record)
  }

  pub async fn cancel(&self, actor_id: UserId, import_id: WorkspaceImportId) -> AuthResult<WorkspaceImportRecord> {
    let record = self.repository.request_cancel(import_id, actor_id).await?;
    self.record_metric("workspace_import_cancellations_total", &[], 1.0);
    Ok(record)
  }

  /// Worker entry point. Redis carries only the envelope; all source and
  /// transition state is reloaded from the durable aggregate.
  #[tracing::instrument(skip(self), fields(import_id = %envelope.import_id, actor_id = %envelope.actor_id, operation = envelope.operation.as_str()))]
  pub async fn run_worker_operation(
    &self,
    envelope: WorkspaceImportWorkerEnvelope,
  ) -> AuthResult<WorkspaceImportRecord> {
    let record = self
      .repository
      .claim_operation(envelope.import_id, envelope.operation)
      .await?;
    if record.actor_id != envelope.actor_id {
      return Err(AuthError::ActionForbidden);
    }
    if matches!(
      (envelope.operation, record.status),
      (WorkspaceImportOperation::Preview, WorkspaceImportStatus::Previewed)
        | (WorkspaceImportOperation::Apply, WorkspaceImportStatus::Succeeded)
        | (WorkspaceImportOperation::Cleanup, WorkspaceImportStatus::Failed)
        | (_, WorkspaceImportStatus::Cancelled)
    ) {
      return Ok(record);
    }
    let replaying = record.progress_stage.is_some();
    // A worker may be retried after its process died mid-apply. Every product
    // write is preceded by a durable compensation entry, so clear that partial
    // hidden target before replaying the immutable id plan.
    if replaying {
      if envelope.operation == WorkspaceImportOperation::Apply
        && !self.repository.pending_compensations(record.id).await?.is_empty()
        && !self.compensate(record.id).await
      {
        return self
          .repository
          .mark_failed(
            record.id,
            WorkspaceImportDiagnosticCode::MixWorkspaceImportCleanupRequired.as_str(),
            "workspace import compensation requires operator recovery",
            true,
          )
          .await;
      }
      self
        .repository
        .prepare_operation_replay(record.id, envelope.operation)
        .await?;
    }
    let result = match envelope.operation {
      WorkspaceImportOperation::Preview => self.run_preview(record.clone()).await,
      WorkspaceImportOperation::Apply => self.run_apply(record.clone()).await,
      WorkspaceImportOperation::Cleanup => self.run_cleanup(record.clone()).await,
    };
    match result {
      Ok(record) => Ok(record),
      Err(error) => {
        let latest = self
          .repository
          .get(record.id)
          .await?
          .ok_or_else(|| AuthError::NotFound("workspace import".to_string()))?;
        let cancelled = latest.cancel_requested;
        if matches!(error, AuthError::Storage(_)) && !cancelled {
          tracing::warn!(import_id = %record.id, error = %error, "workspace import worker operation will retry");
          return Err(error);
        }
        let cleanup_ok = if envelope.operation == WorkspaceImportOperation::Apply {
          self.compensate(record.id).await
        } else {
          true
        };
        if cancelled && cleanup_ok {
          return self.repository.mark_cancelled(record.id).await;
        }
        let code = if cleanup_ok {
          WorkspaceImportDiagnosticCode::MixWorkspaceImportApplyBlocked.as_str()
        } else {
          WorkspaceImportDiagnosticCode::MixWorkspaceImportCleanupRequired.as_str()
        };
        let message = if cleanup_ok {
          "workspace import operation failed"
        } else {
          "workspace import compensation requires operator recovery"
        };
        let failed = self
          .repository
          .mark_failed(record.id, code, message, !cleanup_ok)
          .await?;
        tracing::warn!(import_id = %record.id, error = %error, cleanup_ok, "workspace import worker operation failed");
        Ok(failed)
      }
    }
  }

  /// Finalize a retryable worker failure after the queue exhausts its attempt
  /// budget. This keeps the durable import aggregate out of `running` and uses
  /// the same compensation path as a deterministic apply failure.
  pub async fn finalize_retry_exhaustion(&self, import_id: WorkspaceImportId) -> AuthResult<WorkspaceImportRecord> {
    let latest = self
      .repository
      .get(import_id)
      .await?
      .ok_or_else(|| AuthError::NotFound("workspace import".to_string()))?;
    let cleanup_ok = self.compensate(import_id).await;
    if latest.cancel_requested && cleanup_ok {
      return self.repository.mark_cancelled(import_id).await;
    }
    self
      .repository
      .mark_failed(
        import_id,
        if cleanup_ok {
          WorkspaceImportDiagnosticCode::MixWorkspaceImportApplyBlocked.as_str()
        } else {
          WorkspaceImportDiagnosticCode::MixWorkspaceImportCleanupRequired.as_str()
        },
        if cleanup_ok {
          "workspace import retry budget exhausted"
        } else {
          "workspace import compensation requires operator recovery"
        },
        !cleanup_ok,
      )
      .await
  }

  #[tracing::instrument(skip(self, record), fields(import_id = %record.id, actor_id = %record.actor_id))]
  async fn run_preview(&self, record: WorkspaceImportRecord) -> AuthResult<WorkspaceImportRecord> {
    let policy = self.policy_for_record(record.id).await?;
    self
      .repository
      .update_progress(record.id, WorkspaceImportProgressStage::Validation, 0, 1)
      .await?;
    let okf_context = self.load_existing_workspace_context(&record).await?;
    let staged = self.materialize_staged_file(record.id).await?;
    let preview = match WorkspaceImportPreviewService::new(policy.limits).preview_staged_with_context(
      record.actor_id,
      &record,
      staged.path(),
      &okf_context,
    ) {
      Ok(preview) => preview,
      Err(diagnostic) => {
        return self
          .repository
          .mark_failed(record.id, diagnostic.code.as_str(), &diagnostic.message, false)
          .await;
      }
    };
    let blocking = preview
      .diagnostics
      .iter()
      .filter(|diagnostic| diagnostic.severity == WorkspaceImportDiagnosticSeverity::Blocking)
      .count();
    if blocking > 0 {
      self.record_metric("workspace_import_blocking_diagnostics_total", &[], blocking as f64);
    }
    self
      .repository
      .update_progress(record.id, WorkspaceImportProgressStage::DatabasePlanning, 1, 1)
      .await?;
    let preview = serde_json::to_value(preview).map_err(|error| AuthError::Storage(error.to_string()))?;
    self.repository.store_preview(record.id, preview).await
  }

  #[tracing::instrument(skip(self, record), fields(import_id = %record.id, actor_id = %record.actor_id))]
  async fn run_apply(&self, record: WorkspaceImportRecord) -> AuthResult<WorkspaceImportRecord> {
    let policy = self.policy_for_record(record.id).await?;
    self.ensure_not_cancelled(record.id).await?;
    self
      .repository
      .update_progress(record.id, WorkspaceImportProgressStage::Validation, 0, 1)
      .await?;
    let staged = self.materialize_staged_file(record.id).await?;
    self
      .repository
      .update_progress(record.id, WorkspaceImportProgressStage::Validation, 1, 1)
      .await?;
    if record.target_mode == WorkspaceImportTargetMode::ExistingWorkspace {
      return self
        .run_existing_workspace_okf_apply(record, staged.path(), policy)
        .await;
    }
    let decoder = WorkspaceDecoder::new(policy.limits);
    self
      .repository
      .update_progress(record.id, WorkspaceImportProgressStage::DocumentDecode, 0, 1)
      .await?;
    let decoded = match decoder.decode_path_as(staged.path(), selected_format(&record)?) {
      Ok(decoded) => decoded,
      Err(diagnostic) => {
        return self
          .repository
          .mark_failed(record.id, diagnostic.code.as_str(), &diagnostic.message, false)
          .await;
      }
    };
    self
      .repository
      .update_progress(record.id, WorkspaceImportProgressStage::DocumentDecode, 1, 1)
      .await?;
    self
      .repository
      .update_progress(record.id, WorkspaceImportProgressStage::AssetPlanning, 0, 1)
      .await?;
    let database_sources = match decoded
      .documents
      .iter()
      .map(|document| {
        extract_database_blocks(document).map(|blocks| LegacyDatabaseDocumentSource {
          source_document_id: document.source_id.clone(),
          blocks,
        })
      })
      .collect::<Result<Vec<_>, _>>()
    {
      Ok(database_sources) => database_sources,
      Err(diagnostic) => {
        return self
          .repository
          .mark_failed(record.id, diagnostic.code.as_str(), &diagnostic.message, false)
          .await;
      }
    };
    self
      .repository
      .update_progress(record.id, WorkspaceImportProgressStage::AssetPlanning, 1, 1)
      .await?;
    self
      .repository
      .update_progress(record.id, WorkspaceImportProgressStage::DatabasePlanning, 0, 1)
      .await?;
    let database_plan = plan_fresh_workspace_legacy_database_migration(record.id, &database_sources, policy.limits);
    self
      .repository
      .update_progress(record.id, WorkspaceImportProgressStage::DatabasePlanning, 1, 1)
      .await?;
    let preview = build_preview_with_context_and_limits(
      &record,
      &decoded,
      database_plan.clone(),
      &OkfPlanningContext::default(),
      policy.limits,
    );
    let stored_preview = record
      .preview
      .as_ref()
      .ok_or_else(|| AuthError::InvalidInput("workspace import has no durable preview".to_string()))?;
    let expected_target_plan =
      serde_json::to_value(&preview.target_plan).map_err(|error| AuthError::Storage(error.to_string()))?;
    if !preview.apply_allowed
      || stored_preview.get("sourceHash") != Some(&Value::String(record.source_hash.clone()))
      || stored_preview.get("configFingerprint") != Some(&Value::String(record.config_fingerprint.clone()))
      || stored_preview.get("planFingerprint") != Some(&Value::String(preview.plan_fingerprint.clone()))
      || stored_preview.get("targetPlan") != Some(&expected_target_plan)
    {
      return Err(AuthError::InvalidInput(
        "workspace import preview is stale or blocks apply".to_string(),
      ));
    }

    // Reject malformed native inputs before creating any target workspace,
    // assets or documents. Import-job progress remains owned by this operation.
    for document in &decoded.documents {
      let snapshot = match &document.content {
        myoxus_workspace_import::DecodedDocumentContent::YjsV1(snapshot) => snapshot.clone(),
        myoxus_workspace_import::DecodedDocumentContent::SnapshotBlocks(blocks) => {
          yjs::snapshot_blocks_to_yjs(blocks).map_err(AuthError::InvalidInput)?
        }
        myoxus_workspace_import::DecodedDocumentContent::MarkdownUtf8(_)
        | myoxus_workspace_import::DecodedDocumentContent::HtmlUtf8(_)
        | myoxus_workspace_import::DecodedDocumentContent::CsvUtf8(_)
        | myoxus_workspace_import::DecodedDocumentContent::ConfluenceXhtmlUtf8(_) => continue,
      };
      self.documents.prepare_editable_document_copy(snapshot).await?;
    }
    let mappings = build_id_mappings(record.id, &decoded, &database_plan, &preview.target_plan);
    self.repository.upsert_id_mappings(&mappings).await?;
    let workspace_id = preview.target_plan.workspace_id;
    let vault_plan = preview.target_plan.vault.as_ref();
    let okf_plan = preview.target_plan.okf.as_ref();
    let notion_plan = preview.target_plan.notion.as_ref();
    let confluence_plan = preview.target_plan.confluence.as_ref();
    let (publication_tags, label_assignments) = if notion_plan.is_some() {
      // Notion has no document-level tag sidecar; database `Tags` columns flow
      // through `DatabaseImportExportService` during multi-DB materialization.
      (Vec::new(), Vec::new())
    } else {
      let label_plan = crate::workspace_tags::transfer::plan_import(
        record.id,
        workspace_id,
        record.actor_id,
        if let Some(plan) = confluence_plan {
          plan.labels.as_slice()
        } else if let Some(plan) = okf_plan {
          plan.labels.as_slice()
        } else if let Some(plan) = vault_plan {
          plan.labels.as_slice()
        } else {
          decoded.workspace_tags.as_slice()
        },
        if let Some(plan) = confluence_plan {
          plan.documents.iter().map(|document| &document.tags).collect::<Vec<_>>()
        } else if let Some(plan) = okf_plan {
          plan.documents.iter().map(|document| &document.tags).collect::<Vec<_>>()
        } else if let Some(plan) = vault_plan {
          plan.documents.iter().map(|document| &document.tags).collect::<Vec<_>>()
        } else {
          decoded
            .documents
            .iter()
            .map(|document| &document.tags)
            .collect::<Vec<_>>()
        },
      )
      .map_err(diagnostic_error)?;
      let assignments = if let Some(plan) = confluence_plan {
        plan
          .documents
          .iter()
          .map(|document| {
            (
              document.target_document_id,
              document
                .tags
                .iter()
                .map(|id| label_plan.mappings[id])
                .collect::<Vec<_>>(),
            )
          })
          .collect::<Vec<_>>()
      } else if let Some(plan) = okf_plan {
        plan
          .documents
          .iter()
          .filter(|document| document.doc_kind == DocKind::Content)
          .map(|document| {
            (
              document.target_document_id,
              document
                .tags
                .iter()
                .map(|id| label_plan.mappings[id])
                .collect::<Vec<_>>(),
            )
          })
          .collect::<Vec<_>>()
      } else {
        decoded
          .documents
          .iter()
          .map(|document| {
            let tags = vault_plan
              .and_then(|plan| {
                plan
                  .documents
                  .iter()
                  .find(|planned| planned.source_path == document.source_id)
              })
              .map_or(document.tags.as_slice(), |planned| planned.tags.as_slice());
            (
              target_id(record.id, "document", &document.source_id),
              tags.iter().map(|id| label_plan.mappings[id]).collect::<Vec<_>>(),
            )
          })
          .collect::<Vec<_>>()
      };
      (label_plan.tags, assignments)
    };
    self
      .repository
      .append_compensation(
        record.id,
        0,
        WorkspaceImportCompensationKind::Workspace,
        &workspace_id.to_string(),
      )
      .await?;
    let target_creation_total = preview.target_plan.asset_ids.len() as i64 + 1;
    self
      .repository
      .update_progress(
        record.id,
        WorkspaceImportProgressStage::TargetCreation,
        0,
        target_creation_total,
      )
      .await?;
    let mut workspace_name = crate::workspace::WorkspaceName::parse(&preview.proposed_workspace_title)
      .map_err(|error| AuthError::InvalidInput(error.to_string()))?;
    // Import creates a new workspace even when another vault proposed the same
    // title. Keep the accepted suffix for the workspace root below as well.
    let mut name_attempts = 0;
    loop {
      name_attempts += 1;
      if name_attempts > crate::workspace::MAX_WORKSPACE_NAME_SUFFIX {
        return Err(AuthError::InvalidInput(
          "workspace name suffix space is exhausted".to_string(),
        ));
      }
      match self
        .workspaces
        .create_importing_workspace(record.id, record.actor_id, workspace_id, workspace_name.clone())
        .await
      {
        Err(AuthError::WorkspaceNameConflict { suggestion }) => {
          workspace_name = crate::workspace::WorkspaceName::parse(&suggestion)
            .map_err(|error| AuthError::InvalidInput(error.to_string()))?;
        }
        Ok(workspace) => {
          workspace_name = crate::workspace::WorkspaceName::parse(&workspace.name)
            .map_err(|error| AuthError::InvalidInput(error.to_string()))?;
          break;
        }
        Err(error) => return Err(error),
      }
    }
    self
      .repository
      .update_progress(
        record.id,
        WorkspaceImportProgressStage::TargetCreation,
        1,
        target_creation_total,
      )
      .await?;
    self.ensure_not_cancelled(record.id).await?;

    let mut asset_keys = HashMap::new();
    let mut notion_asset_blob_keys = HashMap::new();
    let mut notion_asset_sizes = HashMap::new();
    let mut confluence_asset_size_overrides: HashMap<String, u64> = HashMap::new();
    let mut uploaded_asset_keys = HashSet::new();
    let mut created_assets = 0_i64;
    if let Some(plan) = confluence_plan {
      // Single-pass streaming asset extraction (depth-1 wrapper handled by
      // decoder; zero raw asset bytes buffered in RAM). For Confluence XML
      // exports, `source_path` is an extensionless numeric storage path
      // (`attachments/<pageId>/<attachmentId>[/<version>]`) while logical
      // `<fileName>` paths live in `alias_keys`; evaluate `source_path` only
      // when it has a file extension or when `alias_keys` is empty so opaque
      // numeric paths neither poison `blobs.mime` nor trigger false denials
      // under strict MIME allowlists.
      let mut representative_by_asset_id: HashMap<Uuid, (&str, u64, &str)> = HashMap::new();
      let mut aliases_by_asset_id: HashMap<Uuid, Vec<&str>> = HashMap::new();
      for asset in &plan.assets {
        representative_by_asset_id.entry(asset.target_asset_id).or_insert((
          asset.source_path.as_str(),
          asset.size_bytes,
          asset.content_hash.as_str(),
        ));
        let alias_list = aliases_by_asset_id.entry(asset.target_asset_id).or_default();
        if asset.alias_keys.is_empty() || Path::new(&asset.source_path).extension().is_some() {
          alias_list.push(asset.source_path.as_str());
        }
        for alias in &asset.alias_keys {
          alias_list.push(alias.as_str());
        }
      }
      for aliases in aliases_by_asset_id.values_mut() {
        aliases.sort_unstable();
        aliases.dedup();
      }
      if !representative_by_asset_id.is_empty() {
        let requested_keys: HashSet<String> = representative_by_asset_id
          .values()
          .map(|(path, _, _)| (*path).to_string())
          .collect();
        let temp_dir = tempfile::tempdir().map_err(|error| AuthError::Storage(error.to_string()))?;
        let extracted = decoder
          .extract_validated_assets_as(
            staged.path(),
            selected_format(&record)?,
            temp_dir.path(),
            &requested_keys,
          )
          .map_err(diagnostic_error)?;
        let extracted_by_key: HashMap<&str, &myoxus_workspace_import::ExtractedArchiveAsset> =
          extracted.iter().map(|item| (item.source_key.as_str(), item)).collect();
        let mut sorted_unique: Vec<(Uuid, &str, u64, &str)> = representative_by_asset_id
          .into_iter()
          .map(|(id, (path, size, hash))| (id, path, size, hash))
          .collect();
        sorted_unique.sort_by(|left, right| left.1.cmp(right.1));
        for (index, (target_asset_id, source_path, expected_size, expected_hash)) in
          sorted_unique.into_iter().enumerate()
        {
          let Some(item) = extracted_by_key.get(source_path) else {
            return Err(AuthError::InvalidInput(
              "Confluence space asset missing during extraction".to_string(),
            ));
          };
          if item.size_bytes != expected_size || item.content_hash != expected_hash {
            return Err(AuthError::InvalidInput(
              "workspace import asset fingerprint changed after preview".to_string(),
            ));
          }
          let fallback_aliases = [source_path];
          let alias_paths = aliases_by_asset_id
            .get(&target_asset_id)
            .map(Vec::as_slice)
            .unwrap_or(&fallback_aliases);
          let validated =
            validate_and_sanitize_staged_asset(&item.path, alias_paths, item.size_bytes, &item.content_hash, &policy)?;
          let blob_key = target_asset_id.to_string();
          if validated.size_bytes != expected_size {
            confluence_asset_size_overrides.insert(blob_key.clone(), validated.size_bytes);
          }
          self
            .repository
            .append_compensation(
              record.id,
              checked_compensation_seq(COMPENSATION_SEQ_ASSET_BASE, index)?,
              WorkspaceImportCompensationKind::Asset,
              &format!("{workspace_id}:{blob_key}"),
            )
            .await?;
          self
            .blobs
            .upload_blob_from_path(
              workspace_id,
              &blob_key,
              item.path.clone(),
              validated.size_bytes,
              &validated.mime,
              Some(&validated.content_hash),
            )
            .await?;
          created_assets += 1;
          self
            .repository
            .update_progress(
              record.id,
              WorkspaceImportProgressStage::TargetCreation,
              created_assets + 1,
              target_creation_total,
            )
            .await?;
          self.ensure_not_cancelled(record.id).await?;
        }
      }
    } else if let Some(plan) = notion_plan {
      // Single-pass streaming asset extraction (depth-1 wrapper handled by
      // decoder; zero raw asset bytes buffered in RAM).
      let mut representative_by_asset_id: HashMap<Uuid, (&str, u64, &str)> = HashMap::new();
      let mut aliases_by_asset_id: HashMap<Uuid, Vec<&str>> = HashMap::new();
      for asset in &plan.assets {
        representative_by_asset_id.entry(asset.target_asset_id).or_insert((
          asset.source_path.as_str(),
          asset.size_bytes,
          asset.content_hash.as_str(),
        ));
        aliases_by_asset_id
          .entry(asset.target_asset_id)
          .or_default()
          .push(asset.source_path.as_str());
      }
      for aliases in aliases_by_asset_id.values_mut() {
        aliases.sort_unstable();
        aliases.dedup();
      }
      if !representative_by_asset_id.is_empty() {
        let requested_keys: HashSet<String> = representative_by_asset_id
          .values()
          .map(|(path, _, _)| (*path).to_string())
          .collect();
        let temp_dir = tempfile::tempdir().map_err(|error| AuthError::Storage(error.to_string()))?;
        let extracted = decoder
          .extract_validated_assets_as(
            staged.path(),
            selected_format(&record)?,
            temp_dir.path(),
            &requested_keys,
          )
          .map_err(diagnostic_error)?;
        let extracted_by_key: HashMap<&str, &myoxus_workspace_import::ExtractedArchiveAsset> =
          extracted.iter().map(|item| (item.source_key.as_str(), item)).collect();
        let mut sorted_unique: Vec<(Uuid, &str, u64, &str)> = representative_by_asset_id
          .into_iter()
          .map(|(id, (path, size, hash))| (id, path, size, hash))
          .collect();
        sorted_unique.sort_by(|left, right| left.1.cmp(right.1));
        for (index, (target_asset_id, source_path, expected_size, expected_hash)) in
          sorted_unique.into_iter().enumerate()
        {
          let Some(item) = extracted_by_key.get(source_path) else {
            return Err(AuthError::InvalidInput(
              "Notion workspace asset missing during extraction".to_string(),
            ));
          };
          if item.size_bytes != expected_size || item.content_hash != expected_hash {
            return Err(AuthError::InvalidInput(
              "workspace import asset fingerprint changed after preview".to_string(),
            ));
          }
          let fallback_aliases = [source_path];
          let alias_paths = aliases_by_asset_id
            .get(&target_asset_id)
            .map(Vec::as_slice)
            .unwrap_or(&fallback_aliases);
          let validated =
            validate_and_sanitize_staged_asset(&item.path, alias_paths, item.size_bytes, &item.content_hash, &policy)?;
          let blob_key = target_asset_id.to_string();
          self
            .repository
            .append_compensation(
              record.id,
              checked_compensation_seq(COMPENSATION_SEQ_ASSET_BASE, index)?,
              WorkspaceImportCompensationKind::Asset,
              &format!("{workspace_id}:{blob_key}"),
            )
            .await?;
          self
            .blobs
            .upload_blob_from_path(
              workspace_id,
              &blob_key,
              item.path.clone(),
              validated.size_bytes,
              &validated.mime,
              Some(&validated.content_hash),
            )
            .await?;
          notion_asset_sizes.insert(blob_key, validated.size_bytes);
          created_assets += 1;
          self
            .repository
            .update_progress(
              record.id,
              WorkspaceImportProgressStage::TargetCreation,
              created_assets + 1,
              target_creation_total,
            )
            .await?;
          self.ensure_not_cancelled(record.id).await?;
        }
      }
      for asset in &plan.assets {
        let blob_key = asset.target_asset_id.to_string();
        notion_asset_blob_keys.insert(asset.source_path.clone(), blob_key.clone());
        asset_keys.insert(snapshot_asset_uri(&asset.source_path), blob_key);
      }
    } else if let Some(plan) = okf_plan {
      // Single-pass streaming extraction avoids O(N²) re-decompression on `.tar.gz`.
      let mut representative_by_asset_id: HashMap<Uuid, (&str, u64, &str)> = HashMap::new();
      let mut aliases_by_asset_id: HashMap<Uuid, Vec<&str>> = HashMap::new();
      for asset in &plan.assets {
        representative_by_asset_id.entry(asset.target_asset_id).or_insert((
          asset.source_path.as_str(),
          asset.size_bytes,
          asset.content_hash.as_str(),
        ));
        aliases_by_asset_id
          .entry(asset.target_asset_id)
          .or_default()
          .push(asset.source_path.as_str());
      }
      for aliases in aliases_by_asset_id.values_mut() {
        aliases.sort_unstable();
        aliases.dedup();
      }
      if !representative_by_asset_id.is_empty() {
        let requested_keys: HashSet<String> = representative_by_asset_id
          .values()
          .map(|(path, _, _)| (*path).to_string())
          .collect();
        let temp_dir = tempfile::tempdir().map_err(|error| AuthError::Storage(error.to_string()))?;
        let extracted = decoder
          .extract_validated_assets_as(
            staged.path(),
            selected_format(&record)?,
            temp_dir.path(),
            &requested_keys,
          )
          .map_err(diagnostic_error)?;
        let extracted_by_key: HashMap<&str, &myoxus_workspace_import::ExtractedArchiveAsset> =
          extracted.iter().map(|item| (item.source_key.as_str(), item)).collect();
        let mut sorted_unique: Vec<(Uuid, &str, u64, &str)> = representative_by_asset_id
          .into_iter()
          .map(|(id, (path, size, hash))| (id, path, size, hash))
          .collect();
        sorted_unique.sort_by(|left, right| left.1.cmp(right.1));
        for (index, (target_asset_id, source_path, expected_size, expected_hash)) in
          sorted_unique.into_iter().enumerate()
        {
          let Some(item) = extracted_by_key.get(source_path) else {
            return Err(AuthError::InvalidInput(
              "OKF bundle asset missing during extraction".to_string(),
            ));
          };
          if item.size_bytes != expected_size || item.content_hash != expected_hash {
            return Err(AuthError::InvalidInput(
              "workspace import asset fingerprint changed after preview".to_string(),
            ));
          }
          let fallback_aliases = [source_path];
          let alias_paths = aliases_by_asset_id
            .get(&target_asset_id)
            .map(Vec::as_slice)
            .unwrap_or(&fallback_aliases);
          let validated =
            validate_and_sanitize_staged_asset(&item.path, alias_paths, item.size_bytes, &item.content_hash, &policy)?;
          let blob_key = target_asset_id.to_string();
          self
            .repository
            .append_compensation(
              record.id,
              checked_compensation_seq(COMPENSATION_SEQ_ASSET_BASE, index)?,
              WorkspaceImportCompensationKind::Asset,
              &format!("{workspace_id}:{blob_key}"),
            )
            .await?;
          self
            .blobs
            .upload_blob_from_path(
              workspace_id,
              &blob_key,
              item.path.clone(),
              validated.size_bytes,
              &validated.mime,
              Some(&validated.content_hash),
            )
            .await?;
          created_assets += 1;
          self
            .repository
            .update_progress(
              record.id,
              WorkspaceImportProgressStage::TargetCreation,
              created_assets + 1,
              target_creation_total,
            )
            .await?;
          self.ensure_not_cancelled(record.id).await?;
        }
      }
      for asset in &plan.assets {
        let blob_key = asset.target_asset_id.to_string();
        asset_keys.insert(asset.source_path.clone(), blob_key.clone());
        let encoded = asset
          .source_path
          .split('/')
          .map(|segment| urlencoding::encode(segment).into_owned())
          .collect::<Vec<_>>()
          .join("/");
        asset_keys.insert(encoded, blob_key.clone());
        for alias in myoxus_workspace_import::asset_aliases(&asset.source_path) {
          asset_keys.insert(alias, blob_key.clone());
        }
      }
    } else {
      let mut aliases_by_asset_id: HashMap<Uuid, Vec<&str>> = HashMap::new();
      for asset in &decoded.assets {
        let target_asset_id = vault_plan
          .and_then(|plan| {
            plan
              .assets
              .iter()
              .find(|planned| planned.source_path == asset.source_key)
          })
          .map_or_else(
            || target_id(record.id, "asset", &asset.source_key),
            |planned| planned.target_asset_id,
          );
        aliases_by_asset_id
          .entry(target_asset_id)
          .or_default()
          .push(asset.source_key.as_str());
      }
      for aliases in aliases_by_asset_id.values_mut() {
        aliases.sort_unstable();
        aliases.dedup();
      }
      for (index, asset) in decoded.assets.iter().enumerate() {
        let target_asset_id = vault_plan
          .and_then(|plan| {
            plan
              .assets
              .iter()
              .find(|planned| planned.source_path == asset.source_key)
          })
          .map_or_else(
            || target_id(record.id, "asset", &asset.source_key),
            |planned| planned.target_asset_id,
          );
        let blob_key = target_asset_id.to_string();
        let mut temp = tempfile::NamedTempFile::new().map_err(|error| AuthError::Storage(error.to_string()))?;
        let copied = decoder
          .copy_asset_to_as(staged.path(), &asset.source_key, selected_format(&record)?, &mut temp)
          .map_err(diagnostic_error)?;
        temp.flush().map_err(|error| AuthError::Storage(error.to_string()))?;
        let copied_hash = hash_file(temp.path())?;
        if copied != asset.size_bytes || copied_hash != asset.content_hash {
          return Err(AuthError::InvalidInput(
            "workspace import asset fingerprint changed after preview".to_string(),
          ));
        }
        if uploaded_asset_keys.insert(blob_key.clone()) {
          let fallback_aliases = [asset.source_key.as_str()];
          let alias_paths = aliases_by_asset_id
            .get(&target_asset_id)
            .map(Vec::as_slice)
            .unwrap_or(&fallback_aliases);
          let validated = validate_and_sanitize_staged_asset(temp.path(), alias_paths, copied, &copied_hash, &policy)?;
          self
            .repository
            .append_compensation(
              record.id,
              checked_compensation_seq(COMPENSATION_SEQ_ASSET_BASE, index)?,
              WorkspaceImportCompensationKind::Asset,
              &format!("{workspace_id}:{blob_key}"),
            )
            .await?;
          self
            .blobs
            .upload_blob_from_path(
              workspace_id,
              &blob_key,
              temp.path().to_path_buf(),
              validated.size_bytes,
              &validated.mime,
              Some(&validated.content_hash),
            )
            .await?;
          created_assets += 1;
        }
        for alias in myoxus_workspace_import::asset_aliases(&asset.source_key) {
          asset_keys.insert(alias, blob_key.clone());
        }
        self
          .repository
          .update_progress(
            record.id,
            WorkspaceImportProgressStage::TargetCreation,
            created_assets + 1,
            target_creation_total,
          )
          .await?;
        self.ensure_not_cancelled(record.id).await?;
      }
    }
    if let Some(plan) = vault_plan {
      for (index, document) in decoded.documents.iter().enumerate() {
        let Some(planned) = plan
          .documents
          .iter()
          .find(|planned| planned.source_path == document.source_id)
        else {
          return Err(AuthError::Storage("Obsidian document plan is incomplete".to_string()));
        };
        let Some(recovery_id) = planned.recovery_source_asset_id else {
          continue;
        };
        let myoxus_workspace_import::DecodedDocumentContent::MarkdownUtf8(bytes) = &document.content else {
          return Err(AuthError::Storage(
            "Obsidian recovery source is not Markdown".to_string(),
          ));
        };
        let blob_key = recovery_id.to_string();
        self
          .repository
          .append_compensation(
            record.id,
            checked_compensation_seq(COMPENSATION_SEQ_RECOVERY_ASSET_BASE, index)?,
            WorkspaceImportCompensationKind::Asset,
            &format!("{workspace_id}:{blob_key}"),
          )
          .await?;
        let mut temp = tempfile::NamedTempFile::new().map_err(|error| AuthError::Storage(error.to_string()))?;
        temp
          .write_all(bytes)
          .and_then(|_| temp.flush())
          .map_err(|error| AuthError::Storage(error.to_string()))?;
        let checksum = hex::encode(Sha256::digest(bytes));
        self
          .blobs
          .upload_blob_from_path(
            workspace_id,
            &blob_key,
            temp.path().to_path_buf(),
            bytes.len() as u64,
            "text/markdown",
            Some(&checksum),
          )
          .await?;
        created_assets += 1;
        self
          .repository
          .update_progress(
            record.id,
            WorkspaceImportProgressStage::TargetCreation,
            created_assets + 1,
            target_creation_total,
          )
          .await?;
        self.ensure_not_cancelled(record.id).await?;
      }
    }

    let mut imported_pages = Vec::new();
    let import_timestamp_ms = record.created_at.timestamp_millis();
    if let Some(plan) = confluence_plan {
      let doc_total = plan.documents.len().max(1) as i64;
      self
        .repository
        .update_progress(
          record.id,
          WorkspaceImportProgressStage::DocumentMaterialization,
          0,
          doc_total,
        )
        .await?;
      let mut overview_bindings = Vec::new();
      let rebuild_ctx = (!confluence_asset_size_overrides.is_empty())
        .then(|| confluence::ConfluenceRebuildContext::new(&decoded, plan, &confluence_asset_size_overrides));
      for (index, planned) in plan.documents.iter().enumerate() {
        let document_id = planned.target_document_id;
        self
          .repository
          .append_compensation(
            record.id,
            checked_compensation_seq(COMPENSATION_SEQ_DOC_BASE, index)?,
            WorkspaceImportCompensationKind::Document,
            &format!("{workspace_id}:{document_id}"),
          )
          .await?;
        let prepared_yjs = if let Some(ctx) = rebuild_ctx.as_ref()
          && planned
            .referenced_asset_keys
            .iter()
            .any(|key| confluence_asset_size_overrides.contains_key(key))
        {
          ctx.rebuild_document_yjs(planned).map_err(diagnostic_error)?
        } else {
          planned.prepared_yjs.clone()
        };
        if prepared_yjs.is_empty() {
          return Err(AuthError::Storage(
            "Confluence document plan is missing prepared Yjs content".to_string(),
          ));
        }
        let prepared = self.documents.prepare_editable_document_copy(prepared_yjs).await?;
        self
          .documents
          .create_imported_doc_with_kind(
            workspace_id,
            document_id,
            planned.display_title.clone(),
            record.actor_id,
            planned.doc_kind,
          )
          .await?;
        self
          .documents
          .push_update_raw(workspace_id, document_id, prepared, DocSpaceKind::Workspace)
          .await?;
        self
          .documents
          .apply_imported_doc_metadata(
            workspace_id,
            document_id,
            planned.display_title.clone(),
            serde_json::json!({ "mode": "page" }),
            planned.created_at_ms,
            false,
          )
          .await?;
        if planned.doc_kind == DocKind::Overview {
          overview_bindings.push(ExistingWorkspaceOverviewBinding {
            folder_id: None,
            doc_id: document_id,
          });
        }
        let created_ms = planned.created_at_ms.unwrap_or(import_timestamp_ms);
        imported_pages.push(yjs::ImportedWorkspacePage {
          id: document_id.to_string(),
          title: planned.display_title.clone(),
          mode: "page".to_string(),
          parent_id: None,
          order: planned.order.clone(),
          created_at_ms: created_ms,
          updated_at_ms: import_timestamp_ms,
          is_trashed: false,
          system_doc_kind: planned.doc_kind.root_projection_kind().map(str::to_owned),
        });
        self
          .repository
          .update_progress(
            record.id,
            WorkspaceImportProgressStage::DocumentMaterialization,
            index as i64 + 1,
            doc_total,
          )
          .await?;
        self.ensure_not_cancelled(record.id).await?;
      }

      // Bind `workspace_overview_documents` (`folder_id = NULL`) and increment
      // `workspaces.overview_revision` BEFORE Organizer and root CRDT updates
      // so ingress projection guards observe the authoritative overview binding.
      self
        .repository
        .apply_new_workspace_overview_bindings(workspace_id, &overview_bindings)
        .await?;
      self.ensure_not_cancelled(record.id).await?;

      if !plan.folders.is_empty() {
        let organizer_input = confluence::build_organizer_placement_input(record.id, plan);
        let organizer_update = crate::organizer::project_import_placement(&[], workspace_id, &organizer_input)
          .map_err(|error| AuthError::InvalidInput(error.to_string()))?;
        if !organizer_update.is_empty() {
          let organizer_key = myoxus_domain::document_key::DocumentKey::parse(format!("db${workspace_id}$folders"))
            .map_err(AuthError::InvalidInput)?;
          self
            .documents
            .push_external_update_raw(workspace_id, organizer_key, organizer_update, DocSpaceKind::Workspace)
            .await?;
        }
        self.ensure_not_cancelled(record.id).await?;
      }
    } else if let Some(plan) = notion_plan {
      let mut uri_replacements = asset_keys.clone();
      for (uri, target_doc_id) in &plan.document_uri_replacements {
        uri_replacements.insert(uri.clone(), target_doc_id.clone());
      }
      let doc_total = plan.documents.len().max(1) as i64;
      self
        .repository
        .update_progress(
          record.id,
          WorkspaceImportProgressStage::DocumentMaterialization,
          0,
          doc_total,
        )
        .await?;
      for (index, planned) in plan.documents.iter().enumerate() {
        let document_id = planned.target_document_id;
        self
          .repository
          .append_compensation(
            record.id,
            checked_compensation_seq(COMPENSATION_SEQ_DOC_BASE, index)?,
            WorkspaceImportCompensationKind::Document,
            &format!("{workspace_id}:{document_id}"),
          )
          .await?;
        if planned.prepared_yjs.is_empty() {
          return Err(AuthError::Storage("Notion document preparation is missing".to_string()));
        }
        let rewritten = yjs::rewrite_snapshot_resource_uris(&planned.prepared_yjs, &uri_replacements)
          .map_err(AuthError::InvalidInput)?;
        if yjs::extract_legacy_database_blocks(&rewritten)
          .map_err(AuthError::InvalidInput)?
          .iter()
          .any(|block| !block.is_reference_only())
        {
          return Err(AuthError::InvalidInput(
            "Notion workspace import retained an editor-local Database payload".to_string(),
          ));
        }
        let initial = self.documents.prepare_editable_document_copy(rewritten).await?;
        self
          .documents
          .create_imported_doc(
            workspace_id,
            document_id,
            planned.display_title.clone(),
            record.actor_id,
          )
          .await?;
        self
          .documents
          .push_update_raw(workspace_id, document_id, initial, DocSpaceKind::Workspace)
          .await?;
        let metadata = serde_json::json!({
          "mode": "page",
          "parentId": planned.parent_document_id.map(|id| id.to_string()),
          "order": planned.source_path,
        });
        self
          .documents
          .apply_imported_doc_metadata(
            workspace_id,
            document_id,
            planned.display_title.clone(),
            metadata,
            None,
            false,
          )
          .await?;
        imported_pages.push(yjs::ImportedWorkspacePage {
          id: document_id.to_string(),
          title: planned.display_title.clone(),
          mode: "page".to_string(),
          parent_id: planned.parent_document_id.map(|id| id.to_string()),
          order: planned.source_path.clone(),
          created_at_ms: import_timestamp_ms,
          updated_at_ms: import_timestamp_ms,
          is_trashed: false,
          system_doc_kind: None,
        });
        self
          .repository
          .update_progress(
            record.id,
            WorkspaceImportProgressStage::DocumentMaterialization,
            index as i64 + 1,
            doc_total,
          )
          .await?;
        self.ensure_not_cancelled(record.id).await?;
      }

      // Build Organizer folder hierarchy (`db$<ws>$folders`) for nested pages.
      if !plan.folders.is_empty() {
        let organizer = OrganizerService::new(self.documents.clone());
        for folder in &plan.folders {
          match organizer
            .create_folder(
              workspace_id,
              CreateOrganizerFolder {
                id: folder.target_folder_id.to_string(),
                parent_id: folder.parent_folder_id.map(|id| id.to_string()),
                name: folder.name.clone(),
                index: None,
              },
            )
            .await
          {
            Ok(_) => {}
            Err(crate::organizer::OrganizerError::DuplicateResource { .. }) => {}
            Err(error) => return Err(AuthError::InvalidInput(error.to_string())),
          }
        }
        for document in &plan.documents {
          let Some(parent_id) = document.organizer_folder_ids.last() else {
            continue;
          };
          match organizer
            .create_link(
              workspace_id,
              CreateOrganizerLink {
                id: target_id(record.id, "organizer-link", &document.source_path).to_string(),
                parent_id: parent_id.to_string(),
                link_type: OrganizerLinkType::Doc,
                target_id: document.target_document_id.to_string(),
                target_workspace_id: None,
                index: None,
              },
            )
            .await
          {
            Ok(_) => {}
            Err(crate::organizer::OrganizerError::DuplicateResource { .. }) => {}
            Err(error) => return Err(AuthError::InvalidInput(error.to_string())),
          }
        }
      }

      // Two-pass multi-database materialization:
      // Pass 1 creates row `DocKind::DatabaseRow` docs (compensation tier 4B+)
      // and all databases/non-cross-DB fields/rows (compensation tier 5B+ so
      // rollback purges databases BEFORE row docs, satisfying owned-doc FKs).
      // Pass 2 adds deferred cross-DB `Relation` fields and edges (including cycles).
      let db_total = plan.databases.len() as i64;
      self
        .repository
        .update_progress(
          record.id,
          WorkspaceImportProgressStage::DatabaseMaterialization,
          0,
          db_total,
        )
        .await?;
      let all_db_identities: HashMap<String, NotionDatabaseIdentityPlan> = plan
        .databases
        .iter()
        .map(|db| {
          (
            db.database_local_id.clone(),
            NotionDatabaseIdentityPlan {
              database_local_id: db.database_local_id.clone(),
              database_id: db.target_database_id,
              field_ids: db.field_ids.iter().map(|(k, v)| (k.clone(), *v)).collect(),
              view_ids: db.view_ids.iter().map(|(k, v)| (k.clone(), *v)).collect(),
              fallback_view_id: db.fallback_view_id,
              row_ids: db.row_ids.iter().map(|(k, v)| (k.clone(), *v)).collect(),
              content_document_ids: db.row_content_doc_ids.iter().map(|(k, v)| (k.clone(), *v)).collect(),
            },
          )
        })
        .collect();
      let mut created_tag_slugs: HashMap<String, Uuid> = HashMap::new();
      let mut all_deferred_relations: Vec<DeferredCrossDbRelationField> = Vec::new();
      let mut original_field_orders: HashMap<Uuid, Vec<Uuid>> = HashMap::new();
      let mut row_doc_comp_seq = 0_usize;

      for (db_index, planned_db) in plan.databases.iter().enumerate() {
        let Some(db_snapshot) = planned_db.snapshot_database.as_ref() else {
          return Err(AuthError::Storage(
            "Notion database snapshot preparation is missing".to_string(),
          ));
        };
        let identity = &all_db_identities[&planned_db.database_local_id];
        let pass1 = self
          .databases
          .prepare_notion_database_pass1(
            record.actor_id,
            workspace_id,
            db_snapshot,
            &plan.workspace_tags_manifest,
            identity,
            &all_db_identities,
            &uri_replacements,
            &notion_asset_blob_keys,
            &notion_asset_sizes,
            &mut created_tag_slugs,
          )
          .map_err(database_apply_error)?;

        // Materialize owned row content documents (`DocKind::DatabaseRow`) BEFORE
        // inserting the database rows that reference them via owned-doc FK.
        for row_doc in &pass1.row_content_docs {
          self
            .repository
            .append_compensation(
              record.id,
              checked_compensation_seq(COMPENSATION_SEQ_ROW_DOC_BASE, row_doc_comp_seq)?,
              WorkspaceImportCompensationKind::Document,
              &format!("{workspace_id}:{}", row_doc.document_id),
            )
            .await?;
          row_doc_comp_seq += 1;
          let prepared = self
            .documents
            .prepare_editable_document_copy(row_doc.yjs_update.clone())
            .await?;
          self
            .documents
            .create_imported_doc_with_kind(
              workspace_id,
              row_doc.document_id,
              row_doc.title.clone(),
              record.actor_id,
              DocKind::DatabaseRow,
            )
            .await?;
          self
            .documents
            .push_update_raw(workspace_id, row_doc.document_id, prepared, DocSpaceKind::Workspace)
            .await?;
          self
            .documents
            .apply_imported_doc_metadata(
              workspace_id,
              row_doc.document_id,
              row_doc.title.clone(),
              serde_json::json!({ "mode": "page" }),
              None,
              false,
            )
            .await?;
          imported_pages.push(yjs::ImportedWorkspacePage {
            id: row_doc.document_id.to_string(),
            title: row_doc.title.clone(),
            mode: "page".to_string(),
            parent_id: None,
            order: format!("{}#row:{}", planned_db.source_path, row_doc.row_id),
            created_at_ms: import_timestamp_ms,
            updated_at_ms: import_timestamp_ms,
            is_trashed: false,
            system_doc_kind: DocKind::DatabaseRow.root_projection_kind().map(str::to_owned),
          });
        }

        all_deferred_relations.extend(pass1.deferred_relations.clone());
        original_field_orders.insert(planned_db.target_database_id, pass1.original_field_order.clone());

        self
          .repository
          .append_compensation(
            record.id,
            checked_compensation_seq(COMPENSATION_SEQ_DATABASE_BASE, db_index)?,
            WorkspaceImportCompensationKind::Database,
            &format!("{workspace_id}:{}", planned_db.target_database_id),
          )
          .await?;
        self
          .databases
          .materialize_notion_database_pass1(workspace_id, pass1)
          .await
          .map_err(database_apply_error)?;
        self
          .repository
          .update_progress(
            record.id,
            WorkspaceImportProgressStage::DatabaseMaterialization,
            db_index as i64 + 1,
            db_total,
          )
          .await?;
        self.ensure_not_cancelled(record.id).await?;
      }

      // Pass 2: wire cross-database Relation fields and row edges (supports cycles).
      self
        .databases
        .wire_cross_database_relations_pass2(
          record.actor_id,
          workspace_id,
          &all_deferred_relations,
          &original_field_orders,
        )
        .await
        .map_err(database_apply_error)?;
      self.ensure_not_cancelled(record.id).await?;
    } else if let Some(plan) = okf_plan {
      let doc_total = plan.documents.len().max(1) as i64;
      self
        .repository
        .update_progress(
          record.id,
          WorkspaceImportProgressStage::DocumentMaterialization,
          0,
          doc_total,
        )
        .await?;
      let mut native_metadata_docs = Vec::new();
      let mut overview_bindings = Vec::new();
      for (index, planned) in plan.documents.iter().enumerate() {
        let document_id = planned.target_document_id;
        self
          .repository
          .append_compensation(
            record.id,
            checked_compensation_seq(COMPENSATION_SEQ_DOC_BASE, index)?,
            WorkspaceImportCompensationKind::Document,
            &format!("{workspace_id}:{document_id}"),
          )
          .await?;
        if planned.prepared_yjs.is_empty() {
          return Err(AuthError::Storage(
            "OKF bundle document preparation is missing".to_string(),
          ));
        }
        let rewritten =
          yjs::rewrite_snapshot_resource_uris(&planned.prepared_yjs, &asset_keys).map_err(AuthError::InvalidInput)?;
        let initial = self.documents.prepare_editable_document_copy(rewritten).await?;
        self
          .documents
          .create_imported_doc_with_kind(
            workspace_id,
            document_id,
            planned.display_title.clone(),
            record.actor_id,
            planned.doc_kind,
          )
          .await?;
        self
          .documents
          .push_update_raw(workspace_id, document_id, initial, DocSpaceKind::Workspace)
          .await?;
        let metadata = match (&planned.doc_kind, &planned.okf_meta) {
          (DocKind::Content, Some(okf_value)) => serde_json::json!({
            "mode": "page",
            "okf": okf_value,
          }),
          _ => serde_json::json!({
            "mode": "page",
          }),
        };
        self
          .documents
          .apply_imported_doc_metadata(
            workspace_id,
            document_id,
            planned.display_title.clone(),
            metadata,
            None,
            false,
          )
          .await?;
        if planned.doc_kind == DocKind::Content {
          native_metadata_docs.push((document_id, planned.native_metadata.clone()));
        } else if planned.doc_kind == DocKind::Overview {
          overview_bindings.push(ExistingWorkspaceOverviewBinding {
            folder_id: planned.overview_folder_id.clone(),
            doc_id: document_id,
          });
        }
        imported_pages.push(yjs::ImportedWorkspacePage {
          id: document_id.to_string(),
          title: planned.display_title.clone(),
          mode: "page".to_string(),
          parent_id: None,
          order: planned.source_path.clone(),
          created_at_ms: import_timestamp_ms,
          updated_at_ms: import_timestamp_ms,
          is_trashed: false,
          system_doc_kind: planned.doc_kind.root_projection_kind().map(str::to_owned),
        });
        self
          .repository
          .update_progress(
            record.id,
            WorkspaceImportProgressStage::DocumentMaterialization,
            index as i64 + 1,
            doc_total,
          )
          .await?;
        self.ensure_not_cancelled(record.id).await?;
      }

      // Apply native OKF metadata and `workspace_overview_documents` BEFORE
      // pushing Organizer and root CRDT updates so ingress projection guards
      // observe the authoritative overview bindings.
      self
        .repository
        .apply_new_workspace_okf_artifacts(workspace_id, record.actor_id, &native_metadata_docs, &overview_bindings)
        .await?;

      let organizer_input = existing_workspace::build_organizer_placement_input(record.id, plan);
      let organizer_update = crate::organizer::project_import_placement(&[], workspace_id, &organizer_input)
        .map_err(|error| AuthError::InvalidInput(error.to_string()))?;
      if !organizer_update.is_empty() {
        let organizer_key = myoxus_domain::document_key::DocumentKey::parse(format!("db${workspace_id}$folders"))
          .map_err(AuthError::InvalidInput)?;
        self
          .documents
          .push_external_update_raw(workspace_id, organizer_key, organizer_update, DocSpaceKind::Workspace)
          .await?;
      }
    } else {
      let document_ids = decoded
        .documents
        .iter()
        .map(|document| {
          (
            document.source_id.clone(),
            target_id(record.id, "document", &document.source_id),
          )
        })
        .collect::<HashMap<_, _>>();
      let mut replacements = document_ids
        .iter()
        .map(|(source, target)| (source.clone(), target.to_string()))
        .collect::<HashMap<_, _>>();
      replacements.extend(asset_keys.clone());
      self
        .repository
        .update_progress(
          record.id,
          WorkspaceImportProgressStage::DocumentMaterialization,
          0,
          decoded.documents.len() as i64,
        )
        .await?;
      imported_pages.reserve(decoded.documents.len());
      for (index, document) in decoded.documents.iter().enumerate() {
        let document_id = document_ids[&document.source_id];
        let planned_vault_document = vault_plan.and_then(|plan| {
          plan
            .documents
            .iter()
            .find(|planned| planned.source_path == document.source_id)
        });
        let document_title =
          planned_vault_document.map_or_else(|| document.title.clone(), |planned| planned.display_title.clone());
        self
          .repository
          .append_compensation(
            record.id,
            checked_compensation_seq(COMPENSATION_SEQ_DOC_BASE, index)?,
            WorkspaceImportCompensationKind::Document,
            &format!("{workspace_id}:{document_id}"),
          )
          .await?;
        let initial = match &document.content {
          myoxus_workspace_import::DecodedDocumentContent::YjsV1(update) => update.clone(),
          myoxus_workspace_import::DecodedDocumentContent::SnapshotBlocks(blocks) => {
            yjs::snapshot_blocks_to_yjs(blocks).map_err(AuthError::InvalidInput)?
          }
          myoxus_workspace_import::DecodedDocumentContent::MarkdownUtf8(_) => planned_vault_document
            .filter(|planned| !planned.prepared_yjs.is_empty())
            .map(|planned| planned.prepared_yjs.clone())
            .ok_or_else(|| AuthError::Storage("Obsidian document preparation is missing".to_string()))?,
          myoxus_workspace_import::DecodedDocumentContent::HtmlUtf8(_)
          | myoxus_workspace_import::DecodedDocumentContent::CsvUtf8(_)
          | myoxus_workspace_import::DecodedDocumentContent::ConfluenceXhtmlUtf8(_) => {
            return Err(AuthError::InvalidInput(
              "workspace import document format preparation is not supported for this pipeline".to_string(),
            ));
          }
        };
        let initial = yjs::rewrite_snapshot_resource_uris(&initial, &replacements).map_err(AuthError::InvalidInput)?;
        let references = database_plan
          .block_references
          .iter()
          .filter(|reference| reference.source_document_id == document.source_id && !reference.already_migrated)
          .map(|reference| yjs::LegacyDatabaseReferenceRewrite {
            block_id: reference.block_id.clone(),
            server_database_id: reference.target_database_id,
            server_view_id: reference.target_view_id,
          })
          .collect::<Vec<_>>();
        let rewritten =
          yjs::rewrite_legacy_database_references(&initial, &references).map_err(AuthError::InvalidInput)?;
        if yjs::extract_legacy_database_blocks(&rewritten.full_state)
          .map_err(AuthError::InvalidInput)?
          .iter()
          .any(|block| !block.is_reference_only())
        {
          return Err(AuthError::InvalidInput(
            "workspace import retained an editor-local Database payload".to_string(),
          ));
        }
        let initial = self
          .documents
          .prepare_editable_document_copy(rewritten.full_state)
          .await?;
        self
          .documents
          .create_imported_doc(workspace_id, document_id, document_title.clone(), record.actor_id)
          .await?;
        self
          .documents
          .push_update_raw(workspace_id, document_id, initial, DocSpaceKind::Workspace)
          .await?;
        let metadata = planned_vault_document.map_or_else(
          || {
            serde_json::json!({
              "mode": document.mode,
              "parentId": document.parent_source_id.as_ref().and_then(|source| document_ids.get(source)).map(Uuid::to_string),
              "order": document.order,
              "createdAt": document.created_at_ms,
            })
          },
          |planned| {
            serde_json::json!({
              "mode": document.mode,
              "order": document.order,
              "obsidian": {
                "sourcePath": planned.source_path,
                "aliases": planned.aliases,
                "properties": planned.properties,
                "recoverySourceKey": planned.recovery_source_asset_id.map(|id| id.to_string()),
              },
            })
          },
        );
        self
          .documents
          .apply_imported_doc_metadata(
            workspace_id,
            document_id,
            document_title.clone(),
            metadata,
            document.created_at_ms,
            document.is_trashed,
          )
          .await?;
        let source_timestamp_ms = document.created_at_ms.unwrap_or(import_timestamp_ms);
        imported_pages.push(yjs::ImportedWorkspacePage {
          id: document_id.to_string(),
          title: document_title,
          mode: document.mode.clone(),
          parent_id: document
            .parent_source_id
            .as_ref()
            .and_then(|source| document_ids.get(source))
            .map(Uuid::to_string),
          order: document.order.clone(),
          created_at_ms: source_timestamp_ms,
          updated_at_ms: source_timestamp_ms,
          is_trashed: document.is_trashed,
          system_doc_kind: None,
        });
        tracing::debug!(
          import_id = %record.id,
          workspace_id = %workspace_id,
          document_id = %document_id,
          position = index,
          "workspace import document materialized"
        );
        self
          .repository
          .update_progress(
            record.id,
            WorkspaceImportProgressStage::DocumentMaterialization,
            index as i64 + 1,
            decoded.documents.len() as i64,
          )
          .await?;
        self.ensure_not_cancelled(record.id).await?;
      }
      if let Some(plan) = vault_plan {
        let organizer = OrganizerService::new(self.documents.clone());
        for folder in &plan.folders {
          organizer
            .create_folder(
              workspace_id,
              CreateOrganizerFolder {
                id: folder.target_folder_id.to_string(),
                parent_id: folder.parent_folder_id.map(|id| id.to_string()),
                name: folder.name.clone(),
                index: None,
              },
            )
            .await
            .map_err(|error| AuthError::InvalidInput(error.to_string()))?;
        }
        for document in &plan.documents {
          let Some(parent_id) = document.organizer_folder_ids.last() else {
            continue;
          };
          organizer
            .create_link(
              workspace_id,
              CreateOrganizerLink {
                id: target_id(record.id, "organizer-link", &document.source_path).to_string(),
                parent_id: parent_id.to_string(),
                link_type: OrganizerLinkType::Doc,
                target_id: document.target_document_id.to_string(),
                target_workspace_id: None,
                index: None,
              },
            )
            .await
            .map_err(|error| AuthError::InvalidInput(error.to_string()))?;
        }
      }
    }
    if notion_plan.is_none() && confluence_plan.is_none() {
      self
        .repository
        .update_progress(
          record.id,
          WorkspaceImportProgressStage::DatabaseMaterialization,
          0,
          database_plan.databases.len() as i64,
        )
        .await?;
      for (index, database) in database_plan.databases.iter().enumerate() {
        self
          .repository
          .append_compensation(
            record.id,
            checked_compensation_seq(COMPENSATION_SEQ_DATABASE_BASE, index)?,
            WorkspaceImportCompensationKind::Database,
            &format!("{workspace_id}:{}", database.target_id),
          )
          .await?;
        self
          .databases
          .materialize_legacy_database_plan(record.actor_id, workspace_id, database, &asset_keys)
          .await
          .map_err(|error| AuthError::InvalidInput(error.to_string()))?;
        self
          .repository
          .update_progress(
            record.id,
            WorkspaceImportProgressStage::DatabaseMaterialization,
            index as i64 + 1,
            database_plan.databases.len() as i64,
          )
          .await?;
        self.ensure_not_cancelled(record.id).await?;
      }
    }
    self
      .repository
      .update_progress(record.id, WorkspaceImportProgressStage::ReferenceRewrite, 1, 1)
      .await?;
    let root_overview_ext_id = okf_plan
      .and_then(|plan| plan.root_overview_doc_id)
      .or_else(|| confluence_plan.and_then(|plan| plan.root_overview_doc_id))
      .map(|id| id.to_string());
    let root = yjs::create_imported_workspace_doc_with_overview(
      workspace_name.display(),
      &imported_pages,
      root_overview_ext_id.as_deref(),
    );
    self
      .documents
      .push_update_raw(workspace_id, workspace_id, root, DocSpaceKind::Workspace)
      .await?;
    self
      .repository
      .update_progress(record.id, WorkspaceImportProgressStage::FinalValidation, 1, 1)
      .await?;
    self.ensure_not_cancelled(record.id).await?;
    self
      .repository
      .update_progress(record.id, WorkspaceImportProgressStage::Publication, 0, 1)
      .await?;
    let result = self
      .repository
      .mark_succeeded(record.id, workspace_id, &publication_tags, &label_assignments)
      .await?;
    if let Some(plan) = notion_plan {
      let db_docs: Vec<(Uuid, &crate::notion_format::NotionDocument)> = plan
        .databases
        .iter()
        .filter_map(|db| db.parsed_document.as_ref().map(|doc| (db.target_database_id, doc)))
        .collect();
      if !db_docs.is_empty()
        && let Err(error) = self
          .databases
          .resolve_notion_people_for_databases(record.actor_id, workspace_id, &db_docs)
          .await
      {
        tracing::warn!(
          import_id = %record.id,
          workspace_id = %workspace_id,
          error = %error,
          "post-publish Notion People resolution failed"
        );
      }
    }
    tracing::info!(import_id = %record.id, workspace_id = %workspace_id, "workspace import target published");
    for (metric, count) in [
      ("workspace_import_migrated_documents_total", preview.counts.documents),
      ("workspace_import_migrated_databases_total", preview.counts.databases),
      ("workspace_import_migrated_rows_total", preview.counts.rows),
      ("workspace_import_migrated_assets_total", preview.counts.assets),
    ] {
      self.record_metric(metric, &[], count as f64);
    }
    if let Err(error) = self.delete_staging_parts(record.id).await {
      tracing::warn!(import_id = %record.id, error = %error, "workspace import staging cleanup deferred to retention");
    }
    Ok(result)
  }

  #[tracing::instrument(skip(self, record), fields(import_id = %record.id, actor_id = %record.actor_id))]
  async fn run_cleanup(&self, record: WorkspaceImportRecord) -> AuthResult<WorkspaceImportRecord> {
    if !self.compensate(record.id).await {
      return Err(AuthError::Storage(
        "workspace import cleanup remains incomplete".to_string(),
      ));
    }
    self.delete_staging_parts(record.id).await?;
    self.repository.complete_cleanup(record.id).await
  }

  /// Expire a bounded batch without racing queued or running operations.
  /// Cleanup-required records are deliberately never selected by retention.
  #[tracing::instrument(skip(self), fields(batch_limit = limit))]
  pub async fn cleanup_retained_imports(&self, limit: i64) -> AuthResult<usize> {
    let policy = self.current_policy().await;
    let terminal_before = Utc::now() - Duration::hours(policy.staging_retention_hours as i64);
    let cleanup_backlog = self.repository.cleanup_required_count().await?;
    self.record_metric("workspace_import_cleanup_backlog_sum", &[], cleanup_backlog as f64);
    self.record_metric("workspace_import_cleanup_backlog_count", &[], 1.0);
    let candidates = self
      .repository
      .claim_retention_candidates(terminal_before, limit.clamp(1, 1_000))
      .await?;
    let mut purged = 0;
    for record in candidates {
      self.delete_staging_parts(record.id).await?;
      self.repository.purge_retained_artifacts(record.id).await?;
      purged += 1;
    }
    if purged > 0 {
      self.record_metric("workspace_import_retention_purged_total", &[], purged as f64);
    }
    Ok(purged)
  }

  async fn ensure_not_cancelled(&self, import_id: WorkspaceImportId) -> AuthResult<()> {
    let record = self
      .repository
      .get(import_id)
      .await?
      .ok_or_else(|| AuthError::NotFound("workspace import".to_string()))?;
    if record.cancel_requested {
      Err(AuthError::InvalidInput(
        WorkspaceImportDiagnosticCode::MixWorkspaceImportCancelled
          .as_str()
          .to_string(),
      ))
    } else {
      Ok(())
    }
  }

  async fn policy_for_record(&self, import_id: WorkspaceImportId) -> AuthResult<WorkspaceImportPolicy> {
    let record = self
      .repository
      .get(import_id)
      .await?
      .ok_or_else(|| AuthError::NotFound("workspace import".to_string()))?;
    self.policy_for(&record).await
  }

  async fn policy_for(&self, record: &WorkspaceImportRecord) -> AuthResult<WorkspaceImportPolicy> {
    let policy = self.current_policy().await;
    if record.config_fingerprint != policy.fingerprint() {
      return Err(AuthError::InvalidInput(
        "workspace import configuration changed; create a new import".to_string(),
      ));
    }
    Ok(policy)
  }

  async fn materialize_staged_file(&self, import_id: WorkspaceImportId) -> AuthResult<tempfile::NamedTempFile> {
    let record = self
      .repository
      .get(import_id)
      .await?
      .ok_or_else(|| AuthError::NotFound("workspace import".to_string()))?;
    let parts = self.repository.list_parts(import_id).await?;
    let mut temp = tempfile::NamedTempFile::new().map_err(|error| AuthError::Storage(error.to_string()))?;
    let mut hasher = Sha256::new();
    let mut total = 0_i64;
    for part in parts {
      let response = self
        .staging
        .read_blob(&part.object_key)
        .await
        .map_err(|error| AuthError::Storage(error.to_string()))?;
      if response.data.len() > WORKSPACE_IMPORT_PART_BYTES
        || response.data.len() as i64 != part.size_bytes
        || hex::encode(Sha256::digest(&response.data)) != part.content_hash
      {
        return Err(AuthError::InvalidInput(
          "workspace import staged part changed after completion".to_string(),
        ));
      }
      temp
        .write_all(&response.data)
        .map_err(|error| AuthError::Storage(error.to_string()))?;
      hasher.update(&response.data);
      total += part.size_bytes;
    }
    temp.flush().map_err(|error| AuthError::Storage(error.to_string()))?;
    if total != record.source_size_bytes || hex::encode(hasher.finalize()) != record.source_hash {
      return Err(AuthError::InvalidInput(
        "workspace import staged source fingerprint changed".to_string(),
      ));
    }
    Ok(temp)
  }

  #[tracing::instrument(skip(self), fields(%import_id))]
  async fn compensate(&self, import_id: WorkspaceImportId) -> bool {
    let compensations = match self.repository.pending_compensations(import_id).await {
      Ok(compensations) => compensations,
      Err(_) => return false,
    };
    let total = compensations.len() as i64;
    if let Err(error) = self
      .repository
      .update_progress(import_id, WorkspaceImportProgressStage::Compensation, 0, total)
      .await
    {
      // A resumed cleanup may already have published a later compensation
      // count. Progress is monotonic, so retaining that durable value is safer
      // than making recovery depend on an informational update.
      tracing::debug!(%import_id, error = %error, "workspace import compensation progress already advanced");
    }
    let mut complete = true;
    for (index, compensation) in compensations.into_iter().enumerate() {
      let result = match compensation.kind {
        WorkspaceImportCompensationKind::Workspace => match Uuid::parse_str(&compensation.target_id) {
          Ok(workspace_id) => {
            self
              .workspaces
              .hard_delete_importing_workspace(import_id, workspace_id)
              .await
          }
          Err(error) => Err(AuthError::Storage(error.to_string())),
        },
        WorkspaceImportCompensationKind::Document => {
          let result = split_target_pair(&compensation.target_id);
          match result {
            Ok((workspace_id, document_id)) => {
              match self
                .repository
                .unbind_importing_workspace_overview_doc(workspace_id, document_id)
                .await
              {
                Ok(()) => self.documents.hard_delete_imported_doc(workspace_id, document_id).await,
                Err(error) => Err(error),
              }
            }
            Err(error) => Err(error),
          }
        }
        WorkspaceImportCompensationKind::Database => match split_target_pair(&compensation.target_id) {
          Ok((workspace_id, database_id)) => {
            match self.databases.delete_imported_database(workspace_id, database_id).await {
              Ok(()) => Ok(()),
              Err(error) if error.code == crate::database::ERR_NOT_FOUND => Ok(()),
              Err(error) => Err(AuthError::Storage(error.to_string())),
            }
          }
          Err(error) => Err(AuthError::Storage(error.to_string())),
        },
        WorkspaceImportCompensationKind::Asset => match split_target_pair(&compensation.target_id) {
          Ok((workspace_id, asset_id)) => {
            self
              .blobs
              .delete_imported_blob(workspace_id, &asset_id.to_string())
              .await
          }
          Err(error) => Err(error),
        },
      };
      if result.is_ok() {
        if self.repository.complete_compensation(compensation.id).await.is_err() {
          complete = false;
        } else if let Err(error) = self
          .repository
          .update_progress(
            import_id,
            WorkspaceImportProgressStage::Compensation,
            index as i64 + 1,
            total,
          )
          .await
        {
          tracing::debug!(%import_id, error = %error, "workspace import compensation progress already advanced");
        }
      } else {
        complete = false;
        self.record_metric(
          "workspace_import_compensation_failures_total",
          &[("kind", compensation.kind.as_str())],
          1.0,
        );
        let _ = self
          .repository
          .fail_compensation(compensation.id, "compensation action failed")
          .await;
      }
    }
    complete
  }

  async fn delete_staging_parts(&self, import_id: WorkspaceImportId) -> AuthResult<()> {
    let parts = self.repository.list_parts(import_id).await?;
    for part in parts {
      self
        .staging
        .delete_blob(&part.object_key)
        .await
        .map_err(|error| AuthError::Storage(error.to_string()))?;
    }
    Ok(())
  }
}

fn build_id_mappings(
  import_id: WorkspaceImportId,
  decoded: &myoxus_workspace_import::DecodedWorkspace,
  database_plan: &LegacyDatabaseMigrationPlan,
  target_plan: &WorkspaceImportTargetPlan,
) -> Vec<WorkspaceImportIdMapping> {
  let now = Utc::now();
  let mut mappings = vec![WorkspaceImportIdMapping {
    import_id,
    kind: myoxus_domain::workspace_import::WorkspaceImportMappingKind::Workspace,
    source_id: "workspace".to_string(),
    target_id: target_plan.workspace_id,
    created_at: now,
  }];
  if let Some(confluence_plan) = &target_plan.confluence {
    mappings.extend(
      confluence_plan
        .documents
        .iter()
        .map(|document| WorkspaceImportIdMapping {
          import_id,
          kind: myoxus_domain::workspace_import::WorkspaceImportMappingKind::Document,
          source_id: document.source_id.clone(),
          target_id: document.target_document_id,
          created_at: now,
        }),
    );
  } else if let Some(notion_plan) = &target_plan.notion {
    mappings.extend(notion_plan.documents.iter().map(|document| WorkspaceImportIdMapping {
      import_id,
      kind: myoxus_domain::workspace_import::WorkspaceImportMappingKind::Document,
      source_id: document.source_path.clone(),
      target_id: document.target_document_id,
      created_at: now,
    }));
    for db in &notion_plan.databases {
      for (doc_key, row_doc_id) in &db.row_content_doc_ids {
        mappings.push(WorkspaceImportIdMapping {
          import_id,
          kind: myoxus_domain::workspace_import::WorkspaceImportMappingKind::Document,
          source_id: format!("{}:row-doc:{doc_key}", db.source_path),
          target_id: *row_doc_id,
          created_at: now,
        });
      }
      mappings.push(WorkspaceImportIdMapping {
        import_id,
        kind: myoxus_domain::workspace_import::WorkspaceImportMappingKind::Database,
        source_id: format!("{}:{}", db.source_path, db.database_local_id),
        target_id: db.target_database_id,
        created_at: now,
      });
      for (local_field, field_id) in &db.field_ids {
        mappings.push(WorkspaceImportIdMapping {
          import_id,
          kind: myoxus_domain::workspace_import::WorkspaceImportMappingKind::Field,
          source_id: format!("{}:{}:{local_field}", db.source_path, db.database_local_id),
          target_id: *field_id,
          created_at: now,
        });
      }
      for (local_view, view_id) in &db.view_ids {
        mappings.push(WorkspaceImportIdMapping {
          import_id,
          kind: myoxus_domain::workspace_import::WorkspaceImportMappingKind::View,
          source_id: format!("{}:{}:{local_view}", db.source_path, db.database_local_id),
          target_id: *view_id,
          created_at: now,
        });
      }
      for (local_row, row_id) in &db.row_ids {
        mappings.push(WorkspaceImportIdMapping {
          import_id,
          kind: myoxus_domain::workspace_import::WorkspaceImportMappingKind::Row,
          source_id: format!("{}:{}:{local_row}", db.source_path, db.database_local_id),
          target_id: *row_id,
          created_at: now,
        });
      }
    }
  } else if let Some(okf_plan) = &target_plan.okf {
    mappings.extend(okf_plan.documents.iter().map(|document| WorkspaceImportIdMapping {
      import_id,
      kind: myoxus_domain::workspace_import::WorkspaceImportMappingKind::Document,
      source_id: document.source_path.clone(),
      target_id: document.target_document_id,
      created_at: now,
    }));
  } else {
    mappings.extend(decoded.documents.iter().map(|document| WorkspaceImportIdMapping {
      import_id,
      kind: myoxus_domain::workspace_import::WorkspaceImportMappingKind::Document,
      source_id: document.source_id.clone(),
      target_id: target_id(import_id, "document", &document.source_id),
      created_at: now,
    }));
  }
  let planned_asset_targets: HashMap<&str, Uuid> = if let Some(plan) = target_plan.confluence.as_ref() {
    plan
      .assets
      .iter()
      .map(|planned| (planned.source_path.as_str(), planned.target_asset_id))
      .collect()
  } else if let Some(plan) = target_plan.notion.as_ref() {
    plan
      .assets
      .iter()
      .map(|planned| (planned.source_path.as_str(), planned.target_asset_id))
      .collect()
  } else if let Some(plan) = target_plan.okf.as_ref() {
    plan
      .assets
      .iter()
      .map(|planned| (planned.source_path.as_str(), planned.target_asset_id))
      .collect()
  } else if let Some(plan) = target_plan.vault.as_ref() {
    plan
      .assets
      .iter()
      .map(|planned| (planned.source_path.as_str(), planned.target_asset_id))
      .collect()
  } else {
    HashMap::new()
  };
  let mut mapped_asset_targets = HashSet::new();
  for asset in &decoded.assets {
    let target_id = planned_asset_targets
      .get(asset.source_key.as_str())
      .copied()
      .unwrap_or_else(|| target_id(import_id, "asset", &asset.source_key));
    // The ledger owns one row per materialized target. Vault path aliases stay
    // in the accepted plan and in the operation-local resource rewrite map.
    if mapped_asset_targets.insert(target_id) {
      mappings.push(WorkspaceImportIdMapping {
        import_id,
        kind: myoxus_domain::workspace_import::WorkspaceImportMappingKind::Asset,
        source_id: asset.source_key.clone(),
        target_id,
        created_at: now,
      });
    }
  }
  for database in &database_plan.databases {
    mappings.push(WorkspaceImportIdMapping {
      import_id,
      kind: myoxus_domain::workspace_import::WorkspaceImportMappingKind::Database,
      source_id: database.source_id.clone(),
      target_id: database.target_id,
      created_at: now,
    });
    mappings.extend(database.fields.iter().map(|field| WorkspaceImportIdMapping {
      import_id,
      kind: myoxus_domain::workspace_import::WorkspaceImportMappingKind::Field,
      source_id: format!("{}:{}", database.source_id, field.source_id),
      target_id: field.target_id,
      created_at: now,
    }));
    mappings.extend(database.views.iter().map(|view| WorkspaceImportIdMapping {
      import_id,
      kind: myoxus_domain::workspace_import::WorkspaceImportMappingKind::View,
      source_id: format!("{}:{}", database.source_id, view.source_id),
      target_id: view.target_id,
      created_at: now,
    }));
    mappings.extend(database.rows.iter().map(|row| WorkspaceImportIdMapping {
      import_id,
      kind: myoxus_domain::workspace_import::WorkspaceImportMappingKind::Row,
      source_id: format!("{}:{}", database.source_id, row.source_id),
      target_id: row.target_id,
      created_at: now,
    }));
  }
  mappings
}

fn split_target_pair(value: &str) -> AuthResult<(Uuid, Uuid)> {
  let (left, right) = value
    .split_once(':')
    .ok_or_else(|| AuthError::Storage("workspace import compensation target is invalid".to_string()))?;
  Ok((
    Uuid::parse_str(left).map_err(|error| AuthError::Storage(error.to_string()))?,
    Uuid::parse_str(right).map_err(|error| AuthError::Storage(error.to_string()))?,
  ))
}

fn diagnostic_error(diagnostic: WorkspaceImportDiagnostic) -> AuthError {
  AuthError::InvalidInput(diagnostic.code.as_str().to_string())
}

fn format_name(format: WorkspaceImportFormat) -> &'static str {
  match format {
    WorkspaceImportFormat::SqliteV1 => "sqlite_v1",
    WorkspaceImportFormat::SqliteDocStorage => "sqlite_doc_storage",
    WorkspaceImportFormat::SnapshotZip => "snapshot_zip",
    WorkspaceImportFormat::ObsidianZip => "obsidian_zip",
    WorkspaceImportFormat::OkfBundle => "okf_bundle",
    WorkspaceImportFormat::NotionZip => "notion_zip",
    WorkspaceImportFormat::ConfluenceZip => "confluence_zip",
  }
}

fn selected_format(record: &WorkspaceImportRecord) -> AuthResult<Option<WorkspaceImportFormat>> {
  match record.selected_format.as_str() {
    "auto" => Ok(None),
    "obsidian_zip" => Ok(Some(WorkspaceImportFormat::ObsidianZip)),
    "okf_bundle" => Ok(Some(WorkspaceImportFormat::OkfBundle)),
    "notion_zip" => Ok(Some(WorkspaceImportFormat::NotionZip)),
    "confluence_zip" => Ok(Some(WorkspaceImportFormat::ConfluenceZip)),
    _ => Err(AuthError::Storage(
      "workspace import contains an invalid selected format".to_string(),
    )),
  }
}

pub(super) struct ValidatedStagedAsset {
  pub mime: String,
  pub size_bytes: u64,
  pub content_hash: String,
}

/// Bounded streaming XML-prolog scanner that identifies SVG root elements
/// (`<svg>`, namespace-prefixed `<prefix:svg>`, or root elements declaring the
/// `http://www.w3.org/2000/svg` namespace) regardless of comment count,
/// processing instructions, or `<!DOCTYPE ... [...]>` internal subsets
/// (including PIs and comments inside the internal subset).
///
/// Streams both UTF-8 and UTF-16LE/BE BOM inputs up to `max_bytes` without
/// buffering the file in RAM, and fails closed if `max_bytes` is exhausted
/// without reaching a decisive `Svg` or `NotSvg` outcome (preventing both
/// leading-whitespace and comment-padding bypasses).
fn scan_xml_root_for_svg(path: &Path, max_bytes: u64) -> AuthResult<bool> {
  const MAX_ROOT_OPEN_TAG_BYTES: usize = 64 * 1024;
  let blocked_error = || {
    AuthError::InvalidInput(
      WorkspaceImportDiagnosticCode::MixWorkspaceImportApplyBlocked
        .as_str()
        .to_string(),
    )
  };

  let mut file = std::fs::File::open(path).map_err(|error| AuthError::Storage(error.to_string()))?;
  let mut head = [0_u8; 4];
  let mut head_len = 0;
  while head_len < head.len() {
    let read = file
      .read(&mut head[head_len..])
      .map_err(|error| AuthError::Storage(error.to_string()))?;
    if read == 0 {
      break;
    }
    head_len += read;
  }
  if head_len == 0 {
    return Ok(false);
  }
  let head_slice = &head[..head_len];

  // UTF-16LE / UTF-16BE BOM: browsers parse UTF-16 XML/SVG while `sanitize_svg`
  // requires UTF-8. Stream up to `max_bytes` iteratively, carrying odd trailing
  // bytes and split surrogate halves across chunk boundaries.
  let is_utf16_le = head_slice.starts_with(&[0xFF, 0xFE]);
  let is_utf16_be = head_slice.starts_with(&[0xFE, 0xFF]);
  if is_utf16_le || is_utf16_be {
    let mut scanner = XmlSvgRootScanner::new(MAX_ROOT_OPEN_TAG_BYTES);
    let mut carry_byte: Option<u8> = None;
    let mut pending_high: Option<u16> = None;
    let mut decoded_buf = String::new();
    let mut total_scanned = head_len as u64;

    let decode_and_feed = |chunk: &[u8],
                           scanner: &mut XmlSvgRootScanner,
                           carry_byte: &mut Option<u8>,
                           pending_high: &mut Option<u16>,
                           decoded_buf: &mut String|
     -> AuthResult<ScanOutcome> {
      decoded_buf.clear();
      let mut iter = chunk.iter().copied();
      let mut units = Vec::with_capacity(chunk.len() / 2 + 1);
      if let Some(prev) = carry_byte.take() {
        if let Some(next) = iter.next() {
          let unit = if is_utf16_le {
            u16::from_le_bytes([prev, next])
          } else {
            u16::from_be_bytes([prev, next])
          };
          units.push(unit);
        } else {
          *carry_byte = Some(prev);
        }
      }
      while let Some(b0) = iter.next() {
        if let Some(b1) = iter.next() {
          let unit = if is_utf16_le {
            u16::from_le_bytes([b0, b1])
          } else {
            u16::from_be_bytes([b0, b1])
          };
          units.push(unit);
        } else {
          *carry_byte = Some(b0);
        }
      }
      for unit in units {
        if let Some(hi) = pending_high.take() {
          if (0xDC00..=0xDFFF).contains(&unit) {
            let scalar = 0x10000 + (((u32::from(hi) - 0xD800) << 10) | (u32::from(unit) - 0xDC00));
            if let Some(ch) = char::from_u32(scalar) {
              decoded_buf.push(ch);
            }
            continue;
          }
          decoded_buf.push(char::REPLACEMENT_CHARACTER);
          // Fall through to handle `unit` itself (could be another high surrogate or BMP char).
        }
        if (0xD800..=0xDBFF).contains(&unit) {
          *pending_high = Some(unit);
        } else if (0xDC00..=0xDFFF).contains(&unit) {
          decoded_buf.push(char::REPLACEMENT_CHARACTER);
        } else if let Some(ch) = char::from_u32(u32::from(unit)) {
          decoded_buf.push(ch);
        }
      }
      Ok(scanner.feed(decoded_buf.as_bytes()))
    };

    match decode_and_feed(
      &head_slice[2..],
      &mut scanner,
      &mut carry_byte,
      &mut pending_high,
      &mut decoded_buf,
    )? {
      ScanOutcome::Svg => return Ok(true),
      ScanOutcome::NotSvg => return Ok(false),
      ScanOutcome::Blocked => return Err(blocked_error()),
      ScanOutcome::NeedMore => {}
    }

    let mut buf = [0_u8; 64 * 1024];
    while total_scanned < max_bytes {
      let want = usize::try_from(max_bytes - total_scanned)
        .unwrap_or(buf.len())
        .min(buf.len());
      let read = file
        .read(&mut buf[..want])
        .map_err(|error| AuthError::Storage(error.to_string()))?;
      if read == 0 {
        return Ok(false);
      }
      total_scanned = total_scanned.saturating_add(read as u64);
      match decode_and_feed(
        &buf[..read],
        &mut scanner,
        &mut carry_byte,
        &mut pending_high,
        &mut decoded_buf,
      )? {
        ScanOutcome::Svg => return Ok(true),
        ScanOutcome::NotSvg => return Ok(false),
        ScanOutcome::Blocked => return Err(blocked_error()),
        ScanOutcome::NeedMore => {}
      }
    }
    // Exhausted `max_bytes` without reaching a decisive non-SVG token
    // (including pure leading whitespace or unclosed prolog/tag): fail closed.
    return Err(blocked_error());
  }

  let start_slice = head_slice.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(head_slice);
  let mut scanner = XmlSvgRootScanner::new(MAX_ROOT_OPEN_TAG_BYTES);
  let mut total_scanned = head_len as u64;
  match scanner.feed(start_slice) {
    ScanOutcome::Svg => return Ok(true),
    ScanOutcome::NotSvg => return Ok(false),
    ScanOutcome::Blocked => return Err(blocked_error()),
    ScanOutcome::NeedMore => {}
  }

  let mut buf = [0_u8; 64 * 1024];
  while total_scanned < max_bytes {
    let want = usize::try_from(max_bytes - total_scanned)
      .unwrap_or(buf.len())
      .min(buf.len());
    let read = file
      .read(&mut buf[..want])
      .map_err(|error| AuthError::Storage(error.to_string()))?;
    if read == 0 {
      return Ok(false);
    }
    total_scanned = total_scanned.saturating_add(read as u64);
    match scanner.feed(&buf[..read]) {
      ScanOutcome::Svg => return Ok(true),
      ScanOutcome::NotSvg => return Ok(false),
      ScanOutcome::Blocked => return Err(blocked_error()),
      ScanOutcome::NeedMore => {}
    }
  }

  // Reached `max_bytes` without a decisive `Svg`/`NotSvg` outcome (including
  // pure leading whitespace or an unclosed XML prolog/tag): fail closed so
  // whitespace or comment padding cannot push `<svg>` past the scan window.
  Err(blocked_error())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScanOutcome {
  NeedMore,
  Svg,
  NotSvg,
  Blocked,
}

#[derive(Debug)]
enum XmlScanState {
  Leading,
  AfterLt {
    buf: [u8; 9],
    len: usize,
  },
  InComment {
    dashes: u8,
  },
  InPi {
    prev_q: bool,
  },
  InDoctype {
    bracket_depth: usize,
    quote: Option<u8>,
    /// Comment/PI prefix tracker inside DOCTYPE internal subset (`<!-- ... -->` / `<? ... ?>`).
    markup_prefix: u8,
    in_comment: bool,
    comment_dashes: u8,
    in_pi: bool,
    pi_prev_q: bool,
  },
  InRootTagName {
    name: Vec<u8>,
  },
  InRootTagAttrs {
    quote: Option<u8>,
    attrs: Vec<u8>,
  },
}

struct XmlSvgRootScanner {
  state: XmlScanState,
  seen_xml_prolog: bool,
  max_open_tag_bytes: usize,
}

impl XmlSvgRootScanner {
  fn new(max_open_tag_bytes: usize) -> Self {
    Self {
      state: XmlScanState::Leading,
      seen_xml_prolog: false,
      max_open_tag_bytes,
    }
  }

  fn is_svg_tag_name(name: &[u8]) -> bool {
    let local = match name.iter().rposition(|&b| b == b':') {
      Some(idx) => &name[idx + 1..],
      None => name,
    };
    local.eq_ignore_ascii_case(b"svg")
  }

  fn attrs_reference_svg_ns(attrs: &[u8]) -> bool {
    let lower: Vec<u8> = attrs.iter().map(u8::to_ascii_lowercase).collect();
    lower
      .windows(b"http://www.w3.org/2000/svg".len())
      .any(|w| w == b"http://www.w3.org/2000/svg")
  }

  fn feed(&mut self, bytes: &[u8]) -> ScanOutcome {
    for &b in bytes {
      match &mut self.state {
        XmlScanState::Leading => {
          if b.is_ascii_whitespace() {
            continue;
          }
          if b == b'<' {
            self.state = XmlScanState::AfterLt { buf: [0; 9], len: 0 };
          } else {
            return ScanOutcome::NotSvg;
          }
        }
        XmlScanState::AfterLt { buf, len } => {
          if *len == 0 {
            if b == b'?' {
              self.seen_xml_prolog = true;
              self.state = XmlScanState::InPi { prev_q: false };
              continue;
            }
            if b != b'!' {
              if b.is_ascii_alphabetic() || b == b'_' || b >= 0x80 {
                self.state = XmlScanState::InRootTagName { name: vec![b] };
                continue;
              }
              return if self.seen_xml_prolog {
                ScanOutcome::Blocked
              } else {
                ScanOutcome::NotSvg
              };
            }
          }
          buf[*len] = b;
          *len += 1;
          let prefix = &buf[..*len];
          if prefix == b"!--" {
            self.seen_xml_prolog = true;
            self.state = XmlScanState::InComment { dashes: 0 };
          } else if prefix.len() == 9 && prefix[..8].eq_ignore_ascii_case(b"!doctype") {
            let sep = prefix[8];
            if sep.is_ascii_whitespace() || sep == b'[' {
              self.seen_xml_prolog = true;
              self.state = XmlScanState::InDoctype {
                bracket_depth: usize::from(sep == b'['),
                quote: None,
                markup_prefix: 0,
                in_comment: false,
                comment_dashes: 0,
                in_pi: false,
                pi_prev_q: false,
              };
            } else if sep == b'>' {
              self.seen_xml_prolog = true;
              self.state = XmlScanState::Leading;
            } else {
              return if self.seen_xml_prolog {
                ScanOutcome::Blocked
              } else {
                ScanOutcome::NotSvg
              };
            }
          } else {
            let can_be_comment = b"!--".starts_with(prefix);
            let can_be_doctype = prefix.len() <= 8
              && prefix
                .iter()
                .zip(b"!doctype".iter())
                .all(|(l, r)| l.eq_ignore_ascii_case(r));
            if !can_be_comment && !can_be_doctype {
              return if self.seen_xml_prolog {
                ScanOutcome::Blocked
              } else {
                ScanOutcome::NotSvg
              };
            }
          }
        }
        XmlScanState::InComment { dashes } => {
          if b == b'-' {
            *dashes = (*dashes).saturating_add(1).min(2);
          } else if b == b'>' && *dashes >= 2 {
            self.state = XmlScanState::Leading;
          } else {
            *dashes = 0;
          }
        }
        XmlScanState::InPi { prev_q } => {
          if *prev_q && b == b'>' {
            self.state = XmlScanState::Leading;
          } else {
            *prev_q = b == b'?';
          }
        }
        XmlScanState::InDoctype {
          bracket_depth,
          quote,
          markup_prefix,
          in_comment,
          comment_dashes,
          in_pi,
          pi_prev_q,
        } => {
          if *in_comment {
            if b == b'-' {
              *comment_dashes = (*comment_dashes).saturating_add(1).min(2);
            } else if b == b'>' && *comment_dashes >= 2 {
              *in_comment = false;
              *comment_dashes = 0;
            } else {
              *comment_dashes = 0;
            }
            continue;
          }
          if *in_pi {
            if *pi_prev_q && b == b'>' {
              *in_pi = false;
              *pi_prev_q = false;
            } else {
              *pi_prev_q = b == b'?';
            }
            continue;
          }
          if let Some(q) = *quote {
            if b == q {
              *quote = None;
            }
            continue;
          }
          if *bracket_depth > 0 {
            match (*markup_prefix, b) {
              (0, b'<') => *markup_prefix = 1,
              (1, b'?') => {
                *in_pi = true;
                *pi_prev_q = false;
                *markup_prefix = 0;
                continue;
              }
              (1, b'!') => *markup_prefix = 2,
              (2, b'-') => *markup_prefix = 3,
              (3, b'-') => {
                *in_comment = true;
                *markup_prefix = 0;
                *comment_dashes = 0;
                continue;
              }
              (_, b'<') => *markup_prefix = 1,
              _ => *markup_prefix = 0,
            }
          }
          match b {
            b'"' | b'\'' => *quote = Some(b),
            b'[' => *bracket_depth = bracket_depth.saturating_add(1),
            b']' => *bracket_depth = bracket_depth.saturating_sub(1),
            b'>' if *bracket_depth == 0 => {
              self.state = XmlScanState::Leading;
            }
            _ => {}
          }
        }
        XmlScanState::InRootTagName { name } => {
          if b.is_ascii_whitespace() || b == b'>' || b == b'/' {
            let is_svg = Self::is_svg_tag_name(name);
            if is_svg {
              return ScanOutcome::Svg;
            }
            if b == b'>' {
              return ScanOutcome::NotSvg;
            }
            self.state = XmlScanState::InRootTagAttrs {
              quote: None,
              attrs: Vec::new(),
            };
          } else {
            if name.len() >= 256 {
              return if self.seen_xml_prolog {
                ScanOutcome::Blocked
              } else {
                ScanOutcome::NotSvg
              };
            }
            name.push(b);
          }
        }
        XmlScanState::InRootTagAttrs { quote, attrs } => {
          if let Some(q) = *quote {
            if b == q {
              *quote = None;
            }
          } else if b == b'"' || b == b'\'' {
            *quote = Some(b);
          } else if b == b'>' {
            return if Self::attrs_reference_svg_ns(attrs) {
              ScanOutcome::Svg
            } else {
              ScanOutcome::NotSvg
            };
          }
          if attrs.len() >= self.max_open_tag_bytes {
            return if self.seen_xml_prolog {
              ScanOutcome::Blocked
            } else {
              ScanOutcome::NotSvg
            };
          }
          attrs.push(b);
        }
      }
    }
    ScanOutcome::NeedMore
  }
}

fn has_svg_extension(path: &str) -> bool {
  Path::new(path)
    .extension()
    .is_some_and(|ext| ext.eq_ignore_ascii_case("svg") || ext.eq_ignore_ascii_case("svgz"))
}

/// Enforce live `MimePolicyConfig` (`detect_mime_from_path` + `evaluate_policy`)
/// across every deduplicated `alias_source_paths` entry and unconditionally
/// sanitize SVG payloads (`crate::svg_sanitizer::sanitize_svg`) before uploading
/// staged assets to workspace blob storage.
///
/// SVG extension (`.svg`/`.svgz`) and streaming XML-root SVG detection are
/// promoted to `image/svg+xml` **before** `evaluate_policy`, so `image/svg+xml`
/// blocklist/allowlist rules can never be bypassed by comment padding, DOCTYPE
/// subsets, namespace prefixes, or `.svg`/`.svgz` spoofing. Rewrites the staged
/// file in place when SVG sanitization succeeds and returns the authoritative
/// `(mime, size_bytes, content_hash)` for upload and proof recording. Fails
/// closed on `MimePolicyDecision::Deny` or any invalid/unsafe SVG payload
/// regardless of `MimeValidationMode`.
pub(super) fn validate_and_sanitize_staged_asset(
  path: &Path,
  alias_source_paths: &[&str],
  size_bytes: u64,
  content_hash: &str,
  policy: &WorkspaceImportPolicy,
) -> AuthResult<ValidatedStagedAsset> {
  let effective_paths: &[&str] = if alias_source_paths.is_empty() {
    &[""]
  } else {
    alias_source_paths
  };
  let max_svg_bytes = crate::svg_sanitizer::MAX_SVG_INPUT_BYTES as u64;
  let is_svg_content = scan_xml_root_for_svg(path, max_svg_bytes)?;

  let mut any_svg = is_svg_content;
  let mut primary_mime: Option<String> = None;

  for &source_path in effective_paths {
    let mut detection =
      detect_mime_from_path(path, source_path, "").map_err(|error| AuthError::Storage(error.to_string()))?;
    let is_svg = is_svg_content
      || has_svg_extension(source_path)
      || detection.effective_mime.eq_ignore_ascii_case("image/svg+xml")
      || detection.detected_mime.eq_ignore_ascii_case("image/svg+xml");
    if is_svg {
      detection.detected_mime = "image/svg+xml".to_string();
      detection.effective_mime = "image/svg+xml".to_string();
      any_svg = true;
    }
    match evaluate_policy(&detection, &policy.mime_policy) {
      MimePolicyDecision::Allow | MimePolicyDecision::Warn { .. } => {}
      MimePolicyDecision::Deny { reason } => {
        tracing::warn!(
          effective_mime = %detection.effective_mime,
          confidence = %detection.confidence,
          reason = %reason,
          "workspace import MIME policy denied asset"
        );
        return Err(AuthError::InvalidInput(
          WorkspaceImportDiagnosticCode::MixWorkspaceImportApplyBlocked
            .as_str()
            .to_string(),
        ));
      }
    }
    if primary_mime.is_none() {
      primary_mime = Some(detection.effective_mime);
    }
  }

  if any_svg {
    if size_bytes > max_svg_bytes {
      tracing::warn!(
        size_bytes,
        max_svg_bytes,
        "workspace import rejected oversized SVG asset"
      );
      return Err(AuthError::InvalidInput(
        WorkspaceImportDiagnosticCode::MixWorkspaceImportApplyBlocked
          .as_str()
          .to_string(),
      ));
    }
    let mut raw = Vec::with_capacity(usize::try_from(size_bytes).unwrap_or(0));
    std::fs::File::open(path)
      .and_then(|file| file.take(max_svg_bytes.saturating_add(1)).read_to_end(&mut raw))
      .map_err(|error| AuthError::Storage(error.to_string()))?;
    if raw.len() as u64 > max_svg_bytes {
      return Err(AuthError::InvalidInput(
        WorkspaceImportDiagnosticCode::MixWorkspaceImportApplyBlocked
          .as_str()
          .to_string(),
      ));
    }
    let sanitized = crate::svg_sanitizer::sanitize_svg(&raw).map_err(|error| {
      tracing::warn!(error = %error, "workspace import rejected unsafe or malformed SVG asset");
      AuthError::InvalidInput(
        WorkspaceImportDiagnosticCode::MixWorkspaceImportApplyBlocked
          .as_str()
          .to_string(),
      )
    })?;
    std::fs::write(path, &sanitized.bytes).map_err(|error| AuthError::Storage(error.to_string()))?;
    let sanitized_hash = hex::encode(Sha256::digest(&sanitized.bytes));
    return Ok(ValidatedStagedAsset {
      mime: "image/svg+xml".to_string(),
      size_bytes: sanitized.bytes.len() as u64,
      content_hash: sanitized_hash,
    });
  }
  Ok(ValidatedStagedAsset {
    mime: primary_mime.unwrap_or_else(|| "application/octet-stream".to_string()),
    size_bytes,
    content_hash: content_hash.to_string(),
  })
}

fn hash_file(path: &Path) -> AuthResult<String> {
  let mut file = std::fs::File::open(path).map_err(|error| AuthError::Storage(error.to_string()))?;
  let mut hasher = Sha256::new();
  let mut buffer = [0_u8; 1024 * 1024];
  loop {
    let read = file
      .read(&mut buffer)
      .map_err(|error| AuthError::Storage(error.to_string()))?;
    if read == 0 {
      break;
    }
    hasher.update(&buffer[..read]);
  }
  Ok(hex::encode(hasher.finalize()))
}

#[cfg(test)]
fn build_preview(
  record: &WorkspaceImportRecord,
  decoded: myoxus_workspace_import::DecodedWorkspace,
  database_plan: LegacyDatabaseMigrationPlan,
) -> WorkspaceImportPreview {
  build_preview_with_context(record, &decoded, database_plan, &OkfPlanningContext::default())
}

pub(super) fn build_preview_with_context(
  record: &WorkspaceImportRecord,
  decoded: &myoxus_workspace_import::DecodedWorkspace,
  database_plan: LegacyDatabaseMigrationPlan,
  okf_context: &OkfPlanningContext,
) -> WorkspaceImportPreview {
  build_preview_with_context_and_limits(
    record,
    decoded,
    database_plan,
    okf_context,
    WorkspaceImportLimits::default(),
  )
}

pub(super) fn build_preview_with_context_and_limits(
  record: &WorkspaceImportRecord,
  decoded: &myoxus_workspace_import::DecodedWorkspace,
  database_plan: LegacyDatabaseMigrationPlan,
  okf_context: &OkfPlanningContext,
  limits: WorkspaceImportLimits,
) -> WorkspaceImportPreview {
  let vault_plan = (decoded.format == WorkspaceImportFormat::ObsidianZip)
    .then(|| obsidian::plan_vault(record, decoded))
    .transpose();
  let okf_plan = (decoded.format == WorkspaceImportFormat::OkfBundle)
    .then(|| okf::plan_okf_bundle(record, decoded, okf_context))
    .transpose();
  let notion_plan = (decoded.format == WorkspaceImportFormat::NotionZip)
    .then(|| notion::plan_notion_workspace(record, decoded, limits))
    .transpose();
  let confluence_plan = (decoded.format == WorkspaceImportFormat::ConfluenceZip)
    .then(|| confluence::plan_confluence_workspace(record, decoded, limits))
    .transpose();

  let target_workspace_id = okf_plan
    .as_ref()
    .ok()
    .and_then(Option::as_ref)
    .map(|plan| plan.target_workspace_id)
    .or(if record.target_mode == WorkspaceImportTargetMode::ExistingWorkspace {
      record.target_workspace_id
    } else {
      None
    })
    .unwrap_or_else(|| target_id(record.id, "workspace", "target"));

  let label_plan = if decoded.format == WorkspaceImportFormat::NotionZip {
    Ok(None)
  } else {
    let planned_tags = if let Ok(Some(plan)) = &confluence_plan {
      Some(plan.documents.iter().map(|document| &document.tags).collect::<Vec<_>>())
    } else if let Ok(Some(plan)) = &okf_plan {
      Some(plan.documents.iter().map(|document| &document.tags).collect::<Vec<_>>())
    } else if let Ok(Some(plan)) = &vault_plan {
      Some(plan.documents.iter().map(|document| &document.tags).collect::<Vec<_>>())
    } else {
      None
    };
    let label_source = if let Ok(Some(plan)) = &confluence_plan {
      plan.labels.as_slice()
    } else if let Ok(Some(plan)) = &okf_plan {
      plan.labels.as_slice()
    } else if let Ok(Some(plan)) = &vault_plan {
      plan.labels.as_slice()
    } else {
      decoded.workspace_tags.as_slice()
    };
    crate::workspace_tags::transfer::plan_import(
      record.id,
      target_workspace_id,
      record.actor_id,
      label_source,
      planned_tags.unwrap_or_else(|| decoded.documents.iter().map(|document| &document.tags).collect()),
    )
    .map(Some)
  };
  let mut diagnostics = decoded.diagnostics.clone();
  if decoded.format == WorkspaceImportFormat::ConfluenceZip {
    for diag in &mut diagnostics {
      if let Some(ctx) = diag.context.as_mut() {
        if let Some(raw_doc_id) = ctx.source_document_id.as_deref() {
          ctx.source_document_id = Some(target_id(record.id, "document", raw_doc_id).to_string());
        }
        ctx.source_path = None;
      }
    }
  }
  if let Ok(Some(plan)) = &vault_plan {
    diagnostics.extend(plan.diagnostics.clone());
  } else if let Err(diagnostic) = &vault_plan {
    diagnostics.push(diagnostic.clone());
  }
  if let Ok(Some(plan)) = &okf_plan {
    diagnostics.extend(plan.diagnostics.clone());
  } else if let Err(diagnostic) = &okf_plan {
    diagnostics.push(diagnostic.clone());
  }
  if let Ok(Some(plan)) = &notion_plan {
    diagnostics.extend(plan.diagnostics.clone());
  } else if let Err(diagnostic) = &notion_plan {
    diagnostics.push(diagnostic.clone());
  }
  if let Ok(Some(plan)) = &confluence_plan {
    diagnostics.extend(plan.diagnostics.clone());
  } else if let Err(diagnostic) = &confluence_plan {
    diagnostics.push(diagnostic.clone());
  }
  if decoded.format == WorkspaceImportFormat::ObsidianZip {
    diagnostics.push(WorkspaceImportDiagnostic::informational(
      WorkspaceImportDiagnosticCode::MixWorkspaceImportVaultRoot,
      "ZIP archive root is the Obsidian vault root; top-level folders are preserved",
    ));
    if decoded.omitted_counts.excluded_entries > 0 {
      diagnostics.push(WorkspaceImportDiagnostic::informational(
        WorkspaceImportDiagnosticCode::MixWorkspaceImportVaultEntriesExcluded,
        format!(
          "{} Obsidian configuration, trash, or operating-system metadata entries are excluded",
          decoded.omitted_counts.excluded_entries
        ),
      ));
    }
  } else if decoded.format == WorkspaceImportFormat::OkfBundle && decoded.omitted_counts.excluded_entries > 0 {
    diagnostics.push(WorkspaceImportDiagnostic::informational(
      WorkspaceImportDiagnosticCode::MixWorkspaceImportVaultEntriesExcluded,
      format!(
        "{} dot-path or operating-system metadata entries are excluded from the OKF bundle",
        decoded.omitted_counts.excluded_entries
      ),
    ));
  }
  match &label_plan {
    Ok(Some(plan)) => diagnostics.extend(plan.diagnostics.clone()),
    Ok(None) => {}
    Err(error) => diagnostics.push(error.clone()),
  }
  diagnostics.extend(database_plan.diagnostics.clone());
  // Enforce a global cap on persisted informational diagnostics BEFORE
  // appending the 6 mandatory omitted-category notices so pathological exports
  // cannot amplify `workspace_imports.preview` JSONB or GraphQL payloads while
  // always preserving every blocking diagnostic and omitted-category notice.
  const MAX_PREVIEW_INFORMATIONAL_DIAGNOSTICS: usize = 256;
  let mut info_kept = 0_usize;
  let mut info_omitted = 0_usize;
  diagnostics.retain(|diag| {
    if diag.severity == WorkspaceImportDiagnosticSeverity::Blocking {
      return true;
    }
    if info_kept < MAX_PREVIEW_INFORMATIONAL_DIAGNOSTICS {
      info_kept += 1;
      true
    } else {
      info_omitted += 1;
      false
    }
  });
  if info_omitted > 0 {
    diagnostics.push(WorkspaceImportDiagnostic::informational(
      WorkspaceImportDiagnosticCode::MixWorkspaceImportVaultContentNormalized,
      format!("{info_omitted} additional informational import diagnostic(s) omitted from preview summary"),
    ));
  }
  diagnostics.extend(omitted_diagnostics());
  let mut omitted_counts = decoded.omitted_counts.clone();
  if let Ok(Some(plan)) = &okf_plan {
    omitted_counts.activity_and_history = omitted_counts
      .activity_and_history
      .saturating_add(plan.skipped_log_count);
  }
  let asset_ids = if let Ok(Some(plan)) = &confluence_plan {
    plan
      .assets
      .iter()
      .map(|asset| asset.target_asset_id)
      .collect::<std::collections::BTreeSet<_>>()
      .into_iter()
      .collect::<Vec<_>>()
  } else if let Ok(Some(plan)) = &notion_plan {
    plan
      .assets
      .iter()
      .map(|asset| asset.target_asset_id)
      .collect::<std::collections::BTreeSet<_>>()
      .into_iter()
      .collect::<Vec<_>>()
  } else if let Ok(Some(plan)) = &okf_plan {
    plan
      .assets
      .iter()
      .map(|asset| asset.target_asset_id)
      .collect::<std::collections::BTreeSet<_>>()
      .into_iter()
      .collect::<Vec<_>>()
  } else if let Ok(Some(plan)) = &vault_plan {
    plan
      .assets
      .iter()
      .map(|asset| asset.target_asset_id)
      .chain(
        plan
          .documents
          .iter()
          .filter_map(|document| document.recovery_source_asset_id),
      )
      .collect::<std::collections::BTreeSet<_>>()
      .into_iter()
      .collect::<Vec<_>>()
  } else {
    decoded
      .assets
      .iter()
      .map(|asset| target_id(record.id, "asset", &asset.source_key))
      .collect()
  };
  let document_ids = if let Ok(Some(plan)) = &confluence_plan {
    plan
      .documents
      .iter()
      .map(|document| document.target_document_id)
      .collect()
  } else if let Ok(Some(plan)) = &notion_plan {
    plan.all_document_ids()
  } else if let Ok(Some(plan)) = &okf_plan {
    plan
      .documents
      .iter()
      .map(|document| document.target_document_id)
      .collect()
  } else {
    decoded
      .documents
      .iter()
      .map(|document| target_id(record.id, "document", &document.source_id))
      .collect()
  };
  let proposed_workspace_title = okf_plan
    .as_ref()
    .ok()
    .and_then(Option::as_ref)
    .map(|plan| sanitize_title(&plan.bundle_title))
    .unwrap_or_else(|| sanitize_title(&decoded.title));
  let document_count = if let Ok(Some(plan)) = &confluence_plan {
    plan.documents.len()
  } else if let Ok(Some(plan)) = &notion_plan {
    plan.total_document_count()
  } else if let Ok(Some(plan)) = &okf_plan {
    plan.documents.len()
  } else {
    decoded.documents.len()
  };
  let asset_count = if let Ok(Some(plan)) = &confluence_plan {
    plan.assets.len()
  } else if let Ok(Some(plan)) = &notion_plan {
    plan.assets.len()
  } else if let Ok(Some(plan)) = &okf_plan {
    plan.assets.len()
  } else {
    decoded.assets.len()
  };
  let (database_ids, databases_count, fields_count, rows_count, cells_count, views_count) =
    if let Ok(Some(plan)) = &notion_plan {
      (
        plan.databases.iter().map(|db| db.target_database_id).collect(),
        plan.databases.len(),
        plan.field_count(),
        plan.row_count(),
        plan.cell_count(),
        plan.view_count(),
      )
    } else {
      (
        database_plan
          .databases
          .iter()
          .map(|database| database.target_id)
          .collect(),
        database_plan.databases.len(),
        database_plan.field_count,
        database_plan.row_count,
        database_plan.cell_count,
        database_plan.view_count,
      )
    };
  let target_plan = WorkspaceImportTargetPlan {
    tag_ids: label_plan
      .as_ref()
      .ok()
      .and_then(Option::as_ref)
      .map(|plan| plan.tags.iter().map(|tag| tag.id).collect())
      .unwrap_or_default(),
    workspace_id: target_workspace_id,
    document_ids,
    asset_ids,
    database_ids,
    vault: vault_plan.ok().flatten(),
    okf: okf_plan.ok().flatten(),
    notion: notion_plan.ok().flatten(),
    confluence: confluence_plan.ok().flatten(),
  };
  let apply_allowed = database_plan.apply_allowed
    && diagnostics
      .iter()
      .all(|diagnostic| diagnostic.severity != WorkspaceImportDiagnosticSeverity::Blocking);
  let plan_fingerprint = obsidian::plan_fingerprint(
    &record.source_hash,
    &record.selected_format,
    &record.config_fingerprint,
    &target_plan,
  );
  let source_root = match decoded.format {
    WorkspaceImportFormat::ObsidianZip => "archive_root".to_string(),
    WorkspaceImportFormat::OkfBundle | WorkspaceImportFormat::NotionZip | WorkspaceImportFormat::ConfluenceZip => {
      if decoded.unwrapped_root_dir.is_some() {
        "single_top_level_directory".to_string()
      } else {
        "archive_root".to_string()
      }
    }
    _ => "source_root".to_string(),
  };
  WorkspaceImportPreview {
    import_id: record.id,
    detected_format: decoded.format,
    source_root,
    proposed_workspace_title,
    counts: WorkspaceImportObjectCounts {
      documents: document_count,
      assets: asset_count,
      databases: databases_count,
      fields: fields_count,
      rows: rows_count,
      cells: cells_count,
      views: views_count,
    },
    omitted_counts,
    target_plan,
    diagnostics,
    source_hash: record.source_hash.clone(),
    config_fingerprint: record.config_fingerprint.clone(),
    plan_fingerprint,
    apply_allowed,
  }
}

fn omitted_diagnostics() -> Vec<WorkspaceImportDiagnostic> {
  [
    (
      WorkspaceImportDiagnosticCode::MixWorkspaceImportMembershipsOmitted,
      "Account memberships are intentionally omitted",
    ),
    (
      WorkspaceImportDiagnosticCode::MixWorkspaceImportSessionsOmitted,
      "Sessions are intentionally omitted",
    ),
    (
      WorkspaceImportDiagnosticCode::MixWorkspaceImportSharingPublicationsOmitted,
      "Sharing and publication state are intentionally omitted",
    ),
    (
      WorkspaceImportDiagnosticCode::MixWorkspaceImportCommentsOmitted,
      "Comments are intentionally omitted",
    ),
    (
      WorkspaceImportDiagnosticCode::MixWorkspaceImportActivityHistoryOmitted,
      "Activity and history are intentionally omitted",
    ),
    (
      WorkspaceImportDiagnosticCode::MixWorkspaceImportExternalIntegrationsCredentialsOmitted,
      "External integrations and credentials are intentionally omitted",
    ),
  ]
  .into_iter()
  .map(|(code, message)| WorkspaceImportDiagnostic {
    code,
    severity: WorkspaceImportDiagnosticSeverity::Informational,
    message: message.to_string(),
    context: None,
  })
  .collect()
}

fn sanitize_title(value: &str) -> String {
  let title = value
    .chars()
    .filter(|character| !character.is_control())
    .take(256)
    .collect::<String>();
  let title = title.trim();
  if title.is_empty() {
    "Imported workspace".to_string()
  } else {
    title.to_string()
  }
}

fn target_id(namespace: Uuid, kind: &str, source_id: &str) -> Uuid {
  Uuid::new_v5(&namespace, format!("{kind}:{source_id}").as_bytes())
}

fn blocking(code: WorkspaceImportDiagnosticCode, message: impl Into<String>) -> WorkspaceImportDiagnostic {
  WorkspaceImportDiagnostic::blocking(code, message)
}

#[cfg(test)]
mod tests {
  use std::collections::HashSet;
  use std::path::{Path, PathBuf};

  use chrono::Duration;
  use myoxus_domain::workspace_import::WorkspaceImportStatus;

  use super::*;

  #[test]
  fn label_validation_blocks_publication_before_target_creation() {
    let record = staged_record(Uuid::new_v4());
    let mut decoded = myoxus_workspace_import::WorkspaceDecoder::new(WorkspaceImportLimits::default())
      .decode_path(fixture("workspace-snapshot-valid.zip"))
      .unwrap();
    decoded.documents[0].tags.push("unknown-label".into());
    let databases = plan_fresh_workspace_legacy_database_migration(record.id, &[], WorkspaceImportLimits::default());
    let preview = build_preview(&record, decoded.clone(), databases);
    assert!(!preview.apply_allowed);
    assert!(preview.target_plan.tag_ids.is_empty());
    assert!(
      preview
        .diagnostics
        .iter()
        .any(|diagnostic| diagnostic.code == WorkspaceImportDiagnosticCode::MixWorkspaceImportApplyBlocked)
    );
  }

  #[test]
  fn obsidian_preview_is_bounded_deterministic_and_carries_apply_materialization() {
    let mut record = staged_record(Uuid::new_v4());
    record.selected_format = "obsidian_zip".to_string();
    let decoded = myoxus_workspace_import::DecodedWorkspace {
      format: WorkspaceImportFormat::ObsidianZip,
      title: "Obsidian vault".to_string(),
      workspace_tags: Vec::new(),
      documents: vec![myoxus_workspace_import::DecodedDocument {
        source_id: "Folder/Note.md".to_string(),
        title: "Note".to_string(),
        mode: "page".to_string(),
        parent_source_id: None,
        order: "Folder/Note.md".to_string(),
        created_at_ms: None,
        is_trashed: false,
        tags: Vec::new(),
        content: myoxus_workspace_import::DecodedDocumentContent::MarkdownUtf8(
          b"# Note\n\nResult $x^2$.\n\n$$\ny=2x\n$$".to_vec(),
        ),
      }],
      assets: Vec::new(),
      directories: vec!["Empty folder".to_string()],
      unwrapped_root_dir: None,
      homepage_source_id: None,
      space_key: None,
      omitted_counts: DecodedOmittedObjectCounts {
        excluded_entries: 2,
        ..DecodedOmittedObjectCounts::default()
      },
      diagnostics: Vec::new(),
    };
    let databases = plan_fresh_workspace_legacy_database_migration(record.id, &[], WorkspaceImportLimits::default());
    let preview = build_preview(&record, decoded.clone(), databases);

    assert_eq!(preview.source_root, "archive_root");
    assert_eq!(preview.counts.documents, 1);
    assert_eq!(preview.omitted_counts.excluded_entries, 2);
    assert!(preview.apply_allowed);
    let vault = preview.target_plan.vault.as_ref().expect("vault target plan");
    assert_eq!(vault.documents[0].source_path, "Folder/Note.md");
    assert!(!vault.documents[0].prepared_yjs.is_empty());
    assert!(!vault.documents[0].recovery_source_required);
    assert!(
      vault
        .classifications
        .iter()
        .any(|finding| finding.code == "VAULT_MATH_NATIVE")
    );
    assert_eq!(vault.folders[0].source_path, "Empty folder");
    assert_eq!(vault.folders[1].source_path, "Folder");
    assert_eq!(
      preview,
      build_preview(
        &record,
        decoded.clone(),
        plan_fresh_workspace_legacy_database_migration(record.id, &[], WorkspaceImportLimits::default(),)
      )
    );
    assert!(
      preview
        .diagnostics
        .iter()
        .any(|diagnostic| { diagnostic.code == WorkspaceImportDiagnosticCode::MixWorkspaceImportVaultRoot })
    );
    let mut unsupported = decoded;
    unsupported.documents[0].content =
      myoxus_workspace_import::DecodedDocumentContent::MarkdownUtf8(b"Before $$x^2$$ after.".to_vec());
    let diagnosed = build_preview(
      &record,
      unsupported,
      plan_fresh_workspace_legacy_database_migration(record.id, &[], WorkspaceImportLimits::default()),
    );
    let recovery = diagnosed.target_plan.vault.as_ref().unwrap();
    assert!(diagnosed.apply_allowed);
    assert!(recovery.documents[0].recovery_source_required);
    assert_eq!(
      recovery.documents[0].target_document_id,
      vault.documents[0].target_document_id
    );
    assert!(
      recovery
        .classifications
        .iter()
        .any(|finding| finding.code == "VAULT_MATH_SOURCE_PRESERVED")
    );
    assert!(
      !recovery
        .classifications
        .iter()
        .any(|finding| finding.code == "VAULT_MATH_NATIVE")
    );
  }

  #[test]
  fn obsidian_preview_binds_forward_and_local_targets_to_its_apply_tree() {
    let record = staged_record(Uuid::new_v4());
    let make_document = |path: &str, source: &str| myoxus_workspace_import::DecodedDocument {
      source_id: path.into(),
      title: path.trim_end_matches(".md").into(),
      mode: "page".into(),
      parent_source_id: None,
      order: path.into(),
      created_at_ms: None,
      is_trashed: false,
      tags: Vec::new(),
      content: myoxus_workspace_import::DecodedDocumentContent::MarkdownUtf8(source.as_bytes().to_vec()),
    };
    let decoded = myoxus_workspace_import::DecodedWorkspace {
      format: WorkspaceImportFormat::ObsidianZip,
      title: "Navigation review".into(),
      workspace_tags: Vec::new(),
      documents: vec![
        make_document(
          "Source.md",
          "# Navigation review\n\nOpen [[Target#Über Größe|the heading]], [the checklist item](Target.md#%5Erelease), or [[Target#^instruction|the instruction]].\n\nLocal decision for the release review. ^local\n\nReturn to [[#^local|the local decision]].\n\n![[Target#Über Größe|Live section]]\n\n![[Target#^instruction|Live instruction]]\n\nCode remains literal: `[[Target#^instruction]]`.\n\n%%The private annotation [[Target#^instruction]] stays literal.%%\n",
        ),
        make_document(
          "Target.md",
          "---\ntitle: Current target\n---\n# Über Größe\n\nRelease instruction for Anna. ^instruction\n\n- Check the backup before publishing. ^release\n  - Confirm the audit log.\n\n## Review notes\n\nThis paragraph is not referenced and needs no generated export anchor.\n",
        ),
      ],
      assets: Vec::new(),
      directories: Vec::new(),
      unwrapped_root_dir: None,
      homepage_source_id: None,
      space_key: None,
      omitted_counts: DecodedOmittedObjectCounts::default(),
      diagnostics: Vec::new(),
    };
    let preview = build_preview(
      &record,
      decoded.clone(),
      plan_fresh_workspace_legacy_database_migration(record.id, &[], WorkspaceImportLimits::default()),
    );
    assert!(preview.apply_allowed);
    let vault = preview.target_plan.vault.as_ref().expect("native vault plan");
    assert!(
      vault
        .documents
        .iter()
        .all(|document| !document.recovery_source_required),
      "all four navigable references must resolve, while code and annotations remain literal: {:?}",
      preview.diagnostics
    );
    assert!(vault.classifications.iter().any(|finding| {
      finding.source_path == "Source.md"
        && finding.code == "VAULT_REFERENCE_TARGET_NATIVE"
        && finding.preservation == VaultPreservation::Native
    }));
    assert!(
      vault
        .classifications
        .iter()
        .any(|finding| finding.source_path == "Source.md"
          && finding.code == "VAULT_EMBED_NATIVE"
          && finding.preservation == VaultPreservation::Native)
    );
    let source = &vault.documents[0];
    let target = &vault.documents[1];
    assert_eq!(target.display_title, "Current target");
    let target_tree = yjs::markdown::markdown_native_targets(&target.prepared_yjs).unwrap();
    let source_tree = yjs::markdown::markdown_native_targets(&source.prepared_yjs).unwrap();
    let heading = yjs::markdown::resolve_markdown_target(&target_tree, "Über Größe").unwrap();
    let item = yjs::markdown::resolve_markdown_target(&target_tree, "^release").unwrap();
    let instruction = yjs::markdown::resolve_markdown_target(&target_tree, "^instruction").unwrap();
    let local = yjs::markdown::resolve_markdown_target(&source_tree, "^local").unwrap();
    let references = yjs::extract_document_references_from_yjs(&source.prepared_yjs).unwrap();
    assert_eq!(references.occurrences.len(), 6);
    for (reference, expected_doc, expected_block) in references
      .occurrences
      .iter()
      .zip([
        (target.target_document_id, &heading.block_id),
        (target.target_document_id, &item.block_id),
        (target.target_document_id, &instruction.block_id),
        (source.target_document_id, &local.block_id),
        (target.target_document_id, &heading.block_id),
        (target.target_document_id, &instruction.block_id),
      ])
      .map(|(reference, (doc, block))| (reference, doc, block))
    {
      assert_eq!(reference.raw_target_doc_id, expected_doc.to_string());
      assert_eq!(
        reference.params_json.get("params").unwrap_or(&reference.params_json)["blockIds"][0],
        expected_block.as_str()
      );
    }
    assert_eq!(references.occurrences[4].params_json["blockSelection"], "section");
    assert_eq!(references.occurrences[5].params_json["blockSelection"], "subtree");
    assert_eq!(
      preview,
      build_preview(
        &record,
        decoded.clone(),
        plan_fresh_workspace_legacy_database_migration(record.id, &[], WorkspaceImportLimits::default()),
      ),
      "confirmation does not depend on fresh operation-local native IDs"
    );

    let mut ambiguous = decoded;
    ambiguous.documents[1].content = myoxus_workspace_import::DecodedDocumentContent::MarkdownUtf8(
      b"# Same\n\n# Same\n\nFirst ^repeat\n\nSecond ^repeat\n".to_vec(),
    );
    ambiguous.documents[0].content = myoxus_workspace_import::DecodedDocumentContent::MarkdownUtf8(
      b"[[Target#Same]] [[Target#^repeat]] [[Target#^missing]]".to_vec(),
    );
    let ambiguous = build_preview(
      &record,
      ambiguous,
      plan_fresh_workspace_legacy_database_migration(record.id, &[], WorkspaceImportLimits::default()),
    );
    let unresolved = &ambiguous.target_plan.vault.as_ref().unwrap().documents[0];
    assert!(unresolved.recovery_source_required);
    assert!(
      yjs::extract_document_references_from_yjs(&unresolved.prepared_yjs)
        .unwrap()
        .occurrences
        .is_empty()
    );
    assert!(
      ambiguous
        .diagnostics
        .iter()
        .any(|diagnostic| diagnostic.code == WorkspaceImportDiagnosticCode::MixWorkspaceImportVaultSourcePreserved)
    );
  }

  #[test]
  fn obsidian_preview_blocks_malformed_yaml_without_dropping_deterministic_identities() {
    let mut record = staged_record(Uuid::new_v4());
    record.selected_format = "obsidian_zip".to_string();
    let decoded = myoxus_workspace_import::DecodedWorkspace {
      format: WorkspaceImportFormat::ObsidianZip,
      title: "Obsidian vault".to_string(),
      workspace_tags: Vec::new(),
      documents: vec![myoxus_workspace_import::DecodedDocument {
        source_id: "Bad.md".to_string(),
        title: "Bad".to_string(),
        mode: "page".to_string(),
        parent_source_id: None,
        order: "Bad.md".to_string(),
        created_at_ms: None,
        is_trashed: false,
        tags: Vec::new(),
        content: myoxus_workspace_import::DecodedDocumentContent::MarkdownUtf8(
          b"---\naliases: [broken\n---\nBody".to_vec(),
        ),
      }],
      assets: Vec::new(),
      directories: Vec::new(),
      unwrapped_root_dir: None,
      homepage_source_id: None,
      space_key: None,
      omitted_counts: DecodedOmittedObjectCounts::default(),
      diagnostics: Vec::new(),
    };
    let preview = build_preview(
      &record,
      decoded,
      plan_fresh_workspace_legacy_database_migration(record.id, &[], WorkspaceImportLimits::default()),
    );

    assert!(!preview.apply_allowed);
    let vault = preview.target_plan.vault.as_ref().expect("blocked vault plan");
    assert_eq!(vault.documents.len(), 1);
    assert!(vault.classifications.iter().any(|classification| {
      classification.source_path == "Bad.md" && classification.preservation == VaultPreservation::Blocking
    }));
    assert!(preview.diagnostics.iter().any(|diagnostic| {
      diagnostic.code == WorkspaceImportDiagnosticCode::MixWorkspaceImportVaultYamlInvalid
        && diagnostic
          .context
          .as_ref()
          .and_then(|context| context.source_path.as_deref())
          == Some("Bad.md")
    }));
  }

  fn footnote_preview(source: &str) -> WorkspaceImportPreview {
    let mut record = staged_record(Uuid::new_v4());
    record.selected_format = "obsidian_zip".into();
    let decoded = myoxus_workspace_import::DecodedWorkspace {
      format: WorkspaceImportFormat::ObsidianZip,
      title: "Footnote vault".into(),
      workspace_tags: Vec::new(),
      documents: vec![myoxus_workspace_import::DecodedDocument {
        source_id: "Note.md".into(),
        title: "Note".into(),
        mode: "page".into(),
        parent_source_id: None,
        order: "Note.md".into(),
        created_at_ms: None,
        is_trashed: false,
        tags: Vec::new(),
        content: myoxus_workspace_import::DecodedDocumentContent::MarkdownUtf8(source.as_bytes().to_vec()),
      }],
      assets: vec![myoxus_workspace_import::DecodedAsset {
        source_key: "media/pixel.svg".into(),
        size_bytes: 114,
        content_hash: "00a99eded544426817c9effcd5d844d93a44f2a4506308fb92aad960cd5d603f".into(),
        alias_keys: Vec::new(),
      }],
      directories: Vec::new(),
      unwrapped_root_dir: None,
      homepage_source_id: None,
      space_key: None,
      omitted_counts: DecodedOmittedObjectCounts::default(),
      diagnostics: Vec::new(),
    };
    build_preview(
      &record,
      decoded,
      plan_fresh_workspace_legacy_database_migration(record.id, &[], WorkspaceImportLimits::default()),
    )
  }

  #[test]
  fn obsidian_invalid_footnotes_block_before_writes_with_bounded_label_only_diagnostics() {
    for (source, label) in [
      ("Missing[^Lost-α]", "Lost-α"),
      ("[^Same]: one\n\n[^same]: two", "same"),
      ("[^outer]: nested[^inner]\n\n[^inner]: body", "inner"),
      ("[^bad]: {\"type\":\"doc\",\"title\":\"PRIVATE-BODY-PAYLOAD\"}", "bad"),
      ("[^bad-json]: {\"type\":\"url\",PRIVATE-BODY-PAYLOAD}", "bad-json"),
    ] {
      let preview = footnote_preview(source);
      assert!(!preview.apply_allowed, "invalid definition must block {label}");
      let vault = preview.target_plan.vault.as_ref().unwrap();
      assert_eq!(vault.documents.len(), 1);
      assert!(vault.documents[0].prepared_yjs.is_empty());
      assert!(vault.documents[0].recovery_source_required);
      assert!(
        vault
          .classifications
          .iter()
          .any(|finding| finding.code == "VAULT_FOOTNOTE_BLOCKING")
      );
      let diagnostic = preview
        .diagnostics
        .iter()
        .find(|d| d.severity == WorkspaceImportDiagnosticSeverity::Blocking)
        .unwrap();
      assert!(
        diagnostic.message.contains(label),
        "label-specific admission failure: {diagnostic:?}"
      );
      assert!(!diagnostic.message.contains("PRIVATE-BODY-PAYLOAD"));
      assert!(diagnostic.message.len() < 400);
    }
  }

  fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
      .join("../workspace_import/tests/fixtures")
      .join(name)
  }

  fn staged_record(actor_id: UserId) -> WorkspaceImportRecord {
    let now = Utc::now();
    WorkspaceImportRecord {
      id: Uuid::new_v4(),
      actor_id,
      status: WorkspaceImportStatus::Staged,
      selected_format: "auto".to_string(),
      target_mode: WorkspaceImportTargetMode::NewWorkspace,
      target_folder_id: None,
      placement_mode: WorkspaceImportPlacementMode::NewSubfolder,
      staging_object_key: "workspace-import/test/source".to_string(),
      source_hash: "fixture-source-hash".to_string(),
      source_size_bytes: 1,
      config_fingerprint: "fixture-config-fingerprint".to_string(),
      preview: None,
      target_workspace_id: None,
      queued_operation: None,
      progress_stage: None,
      progress_current: 0,
      progress_total: 0,
      cancel_requested: false,
      error_code: None,
      error_message: None,
      created_at: now,
      updated_at: now,
      expires_at: now + Duration::hours(1),
    }
  }

  #[test]
  fn both_canonical_sources_share_exact_preview_and_database_conversion_counts() {
    let actor = Uuid::new_v4();
    let service = WorkspaceImportPreviewService::new(WorkspaceImportLimits::default());
    let record = staged_record(actor);
    let sqlite = service
      .preview_staged(actor, &record, fixture("workspace-sqlite-v1-valid.myoxus"))
      .expect("SQLite preview");
    let snapshot = service
      .preview_staged(actor, &record, fixture("workspace-snapshot-valid.zip"))
      .expect("snapshot preview");

    let expected = WorkspaceImportObjectCounts {
      documents: 2,
      assets: 1,
      databases: 2,
      fields: 18,
      rows: 3,
      cells: 24,
      views: 3,
    };
    assert_eq!(sqlite.counts, expected);
    assert_eq!(snapshot.counts, expected);
    assert!(sqlite.apply_allowed, "SQLite diagnostics: {:?}", sqlite.diagnostics);
    assert!(
      snapshot.apply_allowed,
      "snapshot diagnostics: {:?}",
      snapshot.diagnostics
    );
    assert_eq!(sqlite.omitted_counts, DecodedOmittedObjectCounts::default());
    assert_eq!(snapshot.omitted_counts, DecodedOmittedObjectCounts::default());
    let omitted_codes = sqlite
      .diagnostics
      .iter()
      .filter(|diagnostic| diagnostic.severity == WorkspaceImportDiagnosticSeverity::Informational)
      .map(|diagnostic| diagnostic.code)
      .collect::<HashSet<_>>();
    assert_eq!(omitted_codes.len(), 7);
    assert!(omitted_codes.contains(&WorkspaceImportDiagnosticCode::MixWorkspaceImportLabelColorNormalized));
    assert!(omitted_codes.contains(&WorkspaceImportDiagnosticCode::MixWorkspaceImportMembershipsOmitted));
    assert!(omitted_codes.contains(&WorkspaceImportDiagnosticCode::MixWorkspaceImportSessionsOmitted));
    assert!(omitted_codes.contains(&WorkspaceImportDiagnosticCode::MixWorkspaceImportSharingPublicationsOmitted));
    assert!(omitted_codes.contains(&WorkspaceImportDiagnosticCode::MixWorkspaceImportCommentsOmitted));
    assert!(omitted_codes.contains(&WorkspaceImportDiagnosticCode::MixWorkspaceImportActivityHistoryOmitted));
    assert!(
      omitted_codes.contains(&WorkspaceImportDiagnosticCode::MixWorkspaceImportExternalIntegrationsCredentialsOmitted)
    );
    assert_eq!(sqlite.target_plan, snapshot.target_plan);
    assert_eq!(sqlite.source_hash, record.source_hash);
    assert_eq!(sqlite.config_fingerprint, record.config_fingerprint);
    let serialized = serde_json::to_string(&sqlite).expect("preview JSON");
    for prohibited in [
      "yjs",
      "blocks",
      "asset-logo",
      "row-alpha",
      "Server-owned migration",
      "Migration service",
    ] {
      assert!(!serialized.contains(prohibited), "preview leaked {prohibited}");
    }
  }

  #[test]
  fn preview_rejects_cross_account_and_expired_staging_before_decoding() {
    let actor = Uuid::new_v4();
    let service = WorkspaceImportPreviewService::new(WorkspaceImportLimits::default());
    let record = staged_record(actor);
    let denial = service
      .preview_staged(Uuid::new_v4(), &record, fixture("format-does-not-matter"))
      .expect_err("cross-account preview");
    assert_eq!(
      denial.code,
      WorkspaceImportDiagnosticCode::MixWorkspaceImportPermissionDenied
    );

    let mut expired = record;
    expired.expires_at = Utc::now() - Duration::seconds(1);
    let denial = service
      .preview_staged(actor, &expired, fixture("format-does-not-matter"))
      .expect_err("expired preview");
    assert_eq!(denial.code, WorkspaceImportDiagnosticCode::MixWorkspaceImportExpired);
  }

  #[test]
  fn invalid_database_payloads_and_database_limits_block_the_complete_preview() {
    let actor = Uuid::new_v4();
    let record = staged_record(actor);
    let service = WorkspaceImportPreviewService::new(WorkspaceImportLimits::default());
    for fixture_name in ["invalid/database-invalid.zip", "invalid/database-unsupported.zip"] {
      let preview = service
        .preview_staged(actor, &record, fixture(fixture_name))
        .expect("decoder can report Database planner diagnostics");
      assert!(!preview.apply_allowed, "{fixture_name} must block apply");
      assert!(preview.diagnostics.iter().any(|diagnostic| {
        matches!(
          diagnostic.code,
          WorkspaceImportDiagnosticCode::MixWorkspaceImportDatabaseInvalid
            | WorkspaceImportDiagnosticCode::MixWorkspaceImportDatabaseUnsupported
        )
      }));
    }

    for limits in [
      WorkspaceImportLimits {
        max_databases: 1,
        ..WorkspaceImportLimits::default()
      },
      WorkspaceImportLimits {
        max_fields_per_database: 1,
        ..WorkspaceImportLimits::default()
      },
      WorkspaceImportLimits {
        max_views_per_database: 1,
        ..WorkspaceImportLimits::default()
      },
      WorkspaceImportLimits {
        max_rows_per_database: 1,
        ..WorkspaceImportLimits::default()
      },
      WorkspaceImportLimits {
        max_cells_per_database: 1,
        ..WorkspaceImportLimits::default()
      },
    ] {
      let preview = WorkspaceImportPreviewService::new(limits)
        .preview_staged(actor, &record, fixture("workspace-snapshot-valid.zip"))
        .expect("resource-limit preview");
      assert!(!preview.apply_allowed);
      assert!(
        preview
          .diagnostics
          .iter()
          .any(|diagnostic| diagnostic.code == WorkspaceImportDiagnosticCode::MixWorkspaceImportDatabaseUnsupported)
      );
    }
  }

  fn policy_with_mime(
    allowlist: Vec<&str>,
    blocklist: Vec<&str>,
    mode: crate::mime_policy::MimeValidationMode,
  ) -> WorkspaceImportPolicy {
    WorkspaceImportPolicy {
      limits: WorkspaceImportLimits::default(),
      staging_retention_hours: 24,
      job_timeout_seconds: 120,
      mime_policy: MimePolicyConfig {
        allowlist: allowlist.into_iter().map(str::to_owned).collect(),
        blocklist: blocklist.into_iter().map(str::to_owned).collect(),
        mode,
      },
    }
  }

  #[test]
  fn policy_fingerprint_changes_when_mime_policy_changes() {
    use crate::mime_policy::MimeValidationMode;
    let base = policy_with_mime(vec!["image/png", "image/svg+xml"], vec![], MimeValidationMode::Warn);
    let strict = policy_with_mime(vec!["image/png", "image/svg+xml"], vec![], MimeValidationMode::Strict);
    let blocked = policy_with_mime(
      vec!["image/png", "image/svg+xml"],
      vec!["image/svg+xml"],
      MimeValidationMode::Warn,
    );
    let joined = policy_with_mime(vec!["image/png,image/svg+xml"], vec![], MimeValidationMode::Warn);
    assert_ne!(base.fingerprint(), strict.fingerprint());
    assert_ne!(base.fingerprint(), blocked.fingerprint());
    assert_ne!(base.fingerprint(), joined.fingerprint());
  }

  #[test]
  fn staged_asset_validation_enforces_mime_policy_and_sanitizes_svg_unconditionally() {
    use crate::mime_policy::MimeValidationMode;

    // 1. Blocked MIME fails closed in Strict mode, passes in Warn mode.
    let mut exe_file = tempfile::NamedTempFile::new().expect("temp exe");
    let exe_bytes = b"MZ\x90\x00\x03\x00\x00\x00\x04\x00\x00\x00\xff\xff\x00\x00";
    exe_file.write_all(exe_bytes).expect("write exe");
    let exe_hash = hex::encode(Sha256::digest(exe_bytes));
    let strict_policy = policy_with_mime(vec!["image/png", "image/svg+xml"], vec![], MimeValidationMode::Strict);
    let denied = validate_and_sanitize_staged_asset(
      exe_file.path(),
      &["attachments/payload.bin"],
      exe_bytes.len() as u64,
      &exe_hash,
      &strict_policy,
    );
    assert!(matches!(denied, Err(AuthError::InvalidInput(_))));

    let warn_policy = policy_with_mime(vec!["image/png"], vec![], MimeValidationMode::Warn);
    let warned = validate_and_sanitize_staged_asset(
      exe_file.path(),
      &["attachments/payload.bin"],
      exe_bytes.len() as u64,
      &exe_hash,
      &warn_policy,
    )
    .expect("warn mode allows non-SVG");
    assert_eq!(warned.size_bytes, exe_bytes.len() as u64);
    assert_eq!(warned.content_hash, exe_hash);

    // 2. Benign SVG with script/event handler is sanitized and re-hashed in place.
    let mut svg_file = tempfile::NamedTempFile::new().expect("temp svg");
    let raw_svg = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10" onload="alert(1)"><script>alert(1)</script><rect width="10" height="10" fill="red"/></svg>"#;
    svg_file.write_all(raw_svg).expect("write svg");
    let raw_hash = hex::encode(Sha256::digest(raw_svg));
    let sanitized = validate_and_sanitize_staged_asset(
      svg_file.path(),
      &["assets/diagram.svg"],
      raw_svg.len() as u64,
      &raw_hash,
      &strict_policy,
    )
    .expect("benign SVG with stripped script succeeds");
    assert_eq!(sanitized.mime, "image/svg+xml");
    let written = std::fs::read(svg_file.path()).expect("read sanitized svg");
    let written_str = std::str::from_utf8(&written).expect("utf-8 sanitized svg");
    assert!(!written_str.contains("<script"));
    assert!(!written_str.contains("onload"));
    assert_eq!(sanitized.size_bytes, written.len() as u64);
    assert_eq!(sanitized.content_hash, hex::encode(Sha256::digest(&written)));

    // 3. Extensionless raw `<svg>` is caught by both blocklist and SVG sanitizer.
    let block_svg_policy = policy_with_mime(vec!["*/*"], vec!["image/svg+xml"], MimeValidationMode::Strict);
    let mut spoof_svg = tempfile::NamedTempFile::new().expect("temp extensionless svg");
    spoof_svg.write_all(raw_svg).expect("write spoof svg");
    assert!(matches!(
      validate_and_sanitize_staged_asset(
        spoof_svg.path(),
        &["assets/no_extension"],
        raw_svg.len() as u64,
        &raw_hash,
        &block_svg_policy,
      ),
      Err(AuthError::InvalidInput(_))
    ));

    // 4. Malicious/malformed SVG fails closed even under Warn mode.
    let mut bad_svg = tempfile::NamedTempFile::new().expect("temp bad svg");
    let bomb_svg =
      br#"<svg xmlns="http://www.w3.org/2000/svg"><image href="data:image/svg+xml;base64,PHN2Zz48L3N2Zz4="/></svg>"#;
    bad_svg.write_all(bomb_svg).expect("write bomb svg");
    let bomb_hash = hex::encode(Sha256::digest(bomb_svg));
    assert!(matches!(
      validate_and_sanitize_staged_asset(
        bad_svg.path(),
        &["assets/bomb.svg"],
        bomb_svg.len() as u64,
        &bomb_hash,
        &warn_policy,
      ),
      Err(AuthError::InvalidInput(_))
    ));
  }

  #[test]
  fn staged_asset_validation_closes_svg_obfuscation_alias_and_large_docm_bypasses() {
    use crate::mime_policy::MimeValidationMode;

    let block_svg_allow_xml = policy_with_mime(
      vec!["text/xml", "text/plain", "application/zip", "image/png"],
      vec!["image/svg+xml", "application/vnd.ms-word.document.macroEnabled.12"],
      MimeValidationMode::Strict,
    );
    let warn_policy = policy_with_mime(vec!["*/*"], vec![], MimeValidationMode::Warn);

    // A. DOCTYPE internal subset containing `>` before `<svg>`, plus PIs
    // inside DOCTYPE internal subsets containing unquoted `]` or `"`.
    let doctype_svg =
      br#"<!DOCTYPE svg [<!ENTITY x ">">]><svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script></svg>"#;
    let doctype_pi_bracket =
      br#"<!DOCTYPE svg [<?a ] ?>]><svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script></svg>"#;
    let doctype_pi_quote =
      br#"<!DOCTYPE svg [<?a " ?>]><svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script></svg>"#;
    // B. Namespace-prefixed `<s:svg>`
    let ns_svg = br#"<s:svg xmlns:s="http://www.w3.org/2000/svg"><s:script>alert(1)</s:script></s:svg>"#;
    // C. >16 leading comments before `<svg>`
    let many_comments_svg = format!(
      "{}{}",
      "<!--c-->".repeat(24),
      r#"<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script></svg>"#
    );
    // D. >8 KiB leading comment before `<svg>` with `<?xml` prolog
    let huge_comment_svg = format!(
      "<?xml version=\"1.0\"?><!--{}--><svg xmlns=\"http://www.w3.org/2000/svg\"><rect width=\"1\" height=\"1\"/></svg>",
      "A".repeat(12 * 1024)
    );
    // D2. UTF-16LE with >64 KiB leading whitespace before `<svg>`
    let mut utf16_ws_svg = vec![0xFF_u8, 0xFE];
    for ch in " "
      .repeat(35 * 1024)
      .chars()
      .chain(r#"<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script></svg>"#.chars())
    {
      let mut enc = [0_u16; 2];
      for unit in ch.encode_utf16(&mut enc) {
        utf16_ws_svg.extend_from_slice(&unit.to_le_bytes());
      }
    }
    // D3. UTF-16LE comment containing a 4-byte emoji straddling the 64 KiB chunk boundary
    let mut utf16_surrogate_svg = vec![0xFF_u8, 0xFE];
    let prefix_comment = format!("<!--{}🚀-->", "a".repeat(32_761));
    for ch in prefix_comment
      .chars()
      .chain(r#"<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script></svg>"#.chars())
    {
      let mut enc = [0_u16; 2];
      for unit in ch.encode_utf16(&mut enc) {
        utf16_surrogate_svg.extend_from_slice(&unit.to_le_bytes());
      }
    }

    // D3b. UTF-16LE unpaired low/high surrogate inside first comment before `<svg>` (WHATWG U+FFFD replacement)
    let build_utf16_unpaired_surrogate = |surrogate: u16| {
      let mut out = vec![0xFF_u8, 0xFE];
      for ch in "<!--".chars() {
        out.extend_from_slice(&(ch as u16).to_le_bytes());
      }
      out.extend_from_slice(&surrogate.to_le_bytes());
      for ch in r#"--><svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script></svg>"#.chars() {
        out.extend_from_slice(&(ch as u16).to_le_bytes());
      }
      out
    };
    let utf16_unpaired_low = build_utf16_unpaired_surrogate(0xDC00);
    let utf16_unpaired_high = build_utf16_unpaired_surrogate(0xD800);

    for (label, bytes, filename) in [
      ("doctype-subset-xml", doctype_svg.as_slice(), "icon.xml"),
      ("doctype-pi-bracket-xml", doctype_pi_bracket.as_slice(), "icon.xml"),
      ("doctype-pi-quote-xml", doctype_pi_quote.as_slice(), "icon.xml"),
      ("ns-prefix-xml", ns_svg.as_slice(), "icon.xml"),
      ("many-comments-xml", many_comments_svg.as_bytes(), "icon.xml"),
      ("huge-comment-xml", huge_comment_svg.as_bytes(), "icon.xml"),
      ("huge-comment-svg-ext", huge_comment_svg.as_bytes(), "icon.svg"),
      ("utf16-whitespace-padded-xml", utf16_ws_svg.as_slice(), "icon.xml"),
      (
        "utf16-surrogate-boundary-xml",
        utf16_surrogate_svg.as_slice(),
        "icon.xml",
      ),
      (
        "utf16-unpaired-low-surrogate-xml",
        utf16_unpaired_low.as_slice(),
        "icon.xml",
      ),
      (
        "utf16-unpaired-high-surrogate-xml",
        utf16_unpaired_high.as_slice(),
        "icon.xml",
      ),
    ] {
      let mut file = tempfile::NamedTempFile::new().expect(label);
      file.write_all(bytes).expect("write obfuscated svg");
      let hash = hex::encode(Sha256::digest(bytes));
      assert!(
        matches!(
          validate_and_sanitize_staged_asset(
            file.path(),
            &[filename],
            bytes.len() as u64,
            &hash,
            &block_svg_allow_xml
          ),
          Err(AuthError::InvalidInput(_))
        ),
        "{label} must be blocked by image/svg+xml blocklist before evaluation"
      );
    }

    // D4. UTF-8 whitespace-padded file exceeding `max_bytes` fails closed in `scan_xml_root_for_svg`.
    let mut padded_ws = tempfile::NamedTempFile::new().expect("temp ws padded");
    padded_ws
      .write_all(&vec![b' '; 2048])
      .and_then(|_| padded_ws.write_all(b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>"))
      .expect("write ws padded");
    assert!(matches!(
      scan_xml_root_for_svg(padded_ws.path(), 1024),
      Err(AuthError::InvalidInput(_))
    ));

    // E. `.svgz` (gzip-compressed SVG) must be caught by `image/svg+xml` blocklist
    // AND fail closed in `sanitize_svg` even under Warn mode.
    let mut svgz_file = tempfile::NamedTempFile::new().expect("temp svgz");
    let svgz_bytes = b"\x1f\x8b\x08\x00\x00\x00\x00\x00\x00\x03fake-svgz";
    svgz_file.write_all(svgz_bytes).expect("write svgz");
    let svgz_hash = hex::encode(Sha256::digest(svgz_bytes));
    assert!(matches!(
      validate_and_sanitize_staged_asset(
        svgz_file.path(),
        &["assets/diagram.svgz"],
        svgz_bytes.len() as u64,
        &svgz_hash,
        &block_svg_allow_xml,
      ),
      Err(AuthError::InvalidInput(_))
    ));
    assert!(matches!(
      validate_and_sanitize_staged_asset(
        svgz_file.path(),
        &["assets/diagram.svgz"],
        svgz_bytes.len() as u64,
        &svgz_hash,
        &warn_policy,
      ),
      Err(AuthError::InvalidInput(_))
    ));

    // F. Content-hash deduplicated aliases (`a.txt` + `z.html` / `z.svg`) must
    // validate EVERY alias path, not just the first representative.
    let mut alias_file = tempfile::NamedTempFile::new().expect("temp alias");
    let alias_bytes = b"plain text bytes";
    alias_file.write_all(alias_bytes).expect("write alias");
    let alias_hash = hex::encode(Sha256::digest(alias_bytes));
    assert!(matches!(
      validate_and_sanitize_staged_asset(
        alias_file.path(),
        &["assets/a.txt", "assets/z.html"],
        alias_bytes.len() as u64,
        &alias_hash,
        &block_svg_allow_xml,
      ),
      Err(AuthError::InvalidInput(_))
    ));
    assert!(matches!(
      validate_and_sanitize_staged_asset(
        alias_file.path(),
        &["assets/a.txt", "assets/z.svg"],
        alias_bytes.len() as u64,
        &alias_hash,
        &warn_policy,
      ),
      Err(AuthError::InvalidInput(_))
    ));

    // G. >8 KiB macro-enabled `.docm` must refine to `macroEnabled.12` and be
    // denied even when `application/zip` is allowlisted.
    let mut docm_cursor = std::io::Cursor::new(Vec::new());
    {
      let mut writer = zip::ZipWriter::new(&mut docm_cursor);
      let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
      writer.start_file("word/media/pad.bin", opts).unwrap();
      writer.write_all(&vec![b'P'; 24 * 1024]).unwrap();
      writer.start_file("[Content_Types].xml", opts).unwrap();
      writer.write_all(b"<Types/>").unwrap();
      writer.start_file("word/document.xml", opts).unwrap();
      writer.write_all(b"<w:document/>").unwrap();
      writer.start_file("word/vbaProject.bin", opts).unwrap();
      writer.write_all(b"VBA").unwrap();
      writer.finish().unwrap();
    }
    let docm_bytes = docm_cursor.into_inner();
    let mut docm_file = tempfile::NamedTempFile::new().expect("temp docm");
    docm_file.write_all(&docm_bytes).expect("write docm");
    let docm_hash = hex::encode(Sha256::digest(&docm_bytes));
    assert!(matches!(
      validate_and_sanitize_staged_asset(
        docm_file.path(),
        &["attachments/report.docx"],
        docm_bytes.len() as u64,
        &docm_hash,
        &block_svg_allow_xml,
      ),
      Err(AuthError::InvalidInput(_))
    ));
  }
}
