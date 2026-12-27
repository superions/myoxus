// SPDX-License-Identifier: AGPL-3.0-or-later
//! Fail-closed Mark-and-Sweep blob garbage collection service.
//!
//! ## Safety invariants
//!
//! 1. **Authoritative mark phase:** Every sweep begins by collecting a
//!    single-snapshot global reference inventory via [`BlobReferenceInventoryPort`]
//!    (`REPEATABLE READ READ ONLY`).
//! 2. **Global dirty-usage fence:** When `document_blob_usage` contains any
//!    `dirty = true` row, all workspace-scoped blob candidates fail closed
//!    (`skipped_fenced`) to protect potential cross-workspace references.
//! 3. **Unknown prefixes fail closed:** Any storage key that does not match a
//!    known [`StorageObjectNamespace`] is never classified as an orphan or deleted.
//! 4. **Grace period (object mtime + DB timestamps):** Both object storage
//!    `last_modified` and any associated database `deleted_at` / `updated_at` /
//!    `expires_at` timestamps must be at or before `now - grace_period_hours`.
//!    Missing object timestamps fail closed (`skipped_grace_period`).
//! 5. **Live transactional recheck & bytes-before-metadata order:** Immediately
//!    before deleting any bytes, [`BlobGcRepository`] acquires the canonical
//!    workspace lock order (`workspace_storage_stats FOR UPDATE` before `blobs`
//!    or `git_sync_blob_promotions`), re-verifies live references inside the
//!    transaction, deletes object storage bytes **first**, and commits metadata
//!    deletion **only** when byte deletion succeeds (`LRN-20260430-PDF-CLI-BLOB-ORDER`).
//!    Storage I/O failures roll back the transaction so metadata survives for
//!    the next sweep.
//! 6. **Pending-row separation:** `RetentionRepository::clean_pending_blobs`
//!    (`nightly.cleanExpiredPendingBlobs`) remains the sole owner of zero-byte
//!    `status = 'pending'` rows, while `uploading` and `failed` rows flow
//!    exclusively through bytes-before-metadata GC here.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use tracing::{info, instrument, warn};
use uuid::Uuid;

use crate::audit::{AuditActor, AuditCategory, AuditEvent, AuditRecorder, AuditTarget};
use crate::auth::{AuthError, AuthResult};
use crate::ports::blob::{
  BlobReferenceInventoryPort, GlobalBlobReferenceSnapshot, StorageKeyReferenceStatus, StorageObjectNamespace,
};
use crate::ports::{BlobListRequest, BlobStoragePort, PortError};

/// Default page size used when streaming object keys from [`BlobStoragePort`].
const STORAGE_LIST_PAGE_SIZE: usize = 500;

/// Default grace period before unreferenced, soft-deleted, stale multipart, or
/// expired objects become eligible for garbage collection.
pub const DEFAULT_BLOB_GC_GRACE_PERIOD_HOURS: u64 = 24;

/// Default per-run reclamation cap (`storage.gc.batch_size`).
pub const DEFAULT_BLOB_GC_BATCH_SIZE: usize = 500;

/// Effective Mark-and-Sweep garbage collection policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlobGcPolicy {
  /// Whether scheduled nightly reclamation (`nightly.blobGc`) is enabled.
  pub enabled: bool,
  /// Minimum age in hours required before any candidate may be reclaimed.
  pub grace_period_hours: u64,
  /// Maximum number of objects/records reclaimed in a single `Execute` run.
  pub batch_size: usize,
  /// Configured legacy Copilot storage prefix (default `"copilot/"`).
  pub copilot_storage_prefix: String,
}

impl Default for BlobGcPolicy {
  fn default() -> Self {
    Self {
      enabled: false,
      grace_period_hours: DEFAULT_BLOB_GC_GRACE_PERIOD_HOURS,
      batch_size: DEFAULT_BLOB_GC_BATCH_SIZE,
      copilot_storage_prefix: "copilot/".to_string(),
    }
  }
}

impl BlobGcPolicy {
  /// Validate policy bounds fail-closed so an invalid override can never turn
  /// into an immediate-delete or zero-cap sweep.
  pub fn validate(&self) -> AuthResult<()> {
    if !(1..=8_760).contains(&self.grace_period_hours) {
      return Err(AuthError::InvalidInput(
        "storage.gc.grace_period_hours must be between 1 and 8760".to_string(),
      ));
    }
    if !(1..=10_000).contains(&self.batch_size) {
      return Err(AuthError::InvalidInput(
        "storage.gc.batch_size must be between 1 and 10000".to_string(),
      ));
    }
    Ok(())
  }
}

/// Execution mode for a [`BlobGcService`] sweep.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlobGcMode {
  /// Read-only scan that reports verified orphans without mutating storage or DB.
  DryRun,
  /// Destructive sweep that deletes storage bytes first and cleans DB metadata second.
  Execute,
}

impl BlobGcMode {
  pub const fn as_str(self) -> &'static str {
    match self {
      Self::DryRun => "dry_run",
      Self::Execute => "execute",
    }
  }
}

/// Per-namespace accounting within a [`BlobGcReport`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NamespaceGcStats {
  pub namespace: StorageObjectNamespace,
  pub scanned_objects: u64,
  pub scanned_bytes: u64,
  pub orphan_objects: u64,
  pub orphan_bytes: u64,
  pub reclaimed_objects: u64,
  pub reclaimed_bytes: u64,
  pub skipped_grace_period: u64,
  pub skipped_fenced: u64,
  pub skipped_rereferenced: u64,
  pub delete_errors: u64,
}

impl NamespaceGcStats {
  fn new(namespace: StorageObjectNamespace) -> Self {
    Self {
      namespace,
      scanned_objects: 0,
      scanned_bytes: 0,
      orphan_objects: 0,
      orphan_bytes: 0,
      reclaimed_objects: 0,
      reclaimed_bytes: 0,
      skipped_grace_period: 0,
      skipped_fenced: 0,
      skipped_rereferenced: 0,
      delete_errors: 0,
    }
  }
}

/// Structured outcome of a Mark-and-Sweep orphan scan or reclamation run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlobGcReport {
  pub mode: BlobGcMode,
  pub started_at: DateTime<Utc>,
  pub finished_at: DateTime<Utc>,
  pub grace_period_hours: u64,
  pub batch_size: usize,
  pub workspace_usage_fence_ready: bool,
  pub batch_limit_reached: bool,
  pub scanned_objects: u64,
  pub scanned_bytes: u64,
  pub orphan_objects: u64,
  pub orphan_bytes: u64,
  pub reclaimed_objects: u64,
  pub reclaimed_bytes: u64,
  pub reclaimed_db_rows: u64,
  pub stale_multipart_uploads_reclaimed: u64,
  pub expired_pdf_jobs_reclaimed: u64,
  pub skipped_grace_period: u64,
  pub skipped_fenced: u64,
  pub skipped_rereferenced: u64,
  pub delete_errors: u64,
  pub namespaces: Vec<NamespaceGcStats>,
}

/// Stale multipart upload candidate tracked in `blobs` / `multipart_blob_parts`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaleMultipartUpload {
  pub workspace_id: Uuid,
  pub key: String,
  pub upload_id: String,
  pub updated_at: DateTime<Utc>,
}

/// Expired PDF export job candidate whose `expires_at` has passed the GC grace period.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpiredPdfExportCandidate {
  pub job_id: Uuid,
  pub workspace_id: Uuid,
  pub output_blob_id: Uuid,
  pub expires_at: DateTime<Utc>,
}

/// Outcome of one transactional live-recheck and bytes-before-metadata delete attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReclaimOutcome {
  /// Storage bytes were deleted first and any associated DB rows were removed.
  Reclaimed { deleted_db_rows: u64 },
  /// Live transactional recheck detected a reference; neither bytes nor DB were mutated.
  Rereferenced,
  /// Global dirty-usage fence or unknown namespace blocked deletion fail-closed.
  Fenced,
  /// DB timestamp (`deleted_at`, `updated_at`, or `expires_at`) is still inside grace period.
  WithinGracePeriod,
  /// Object-storage delete failed; DB transaction was rolled back so metadata survives for retry.
  StorageDeleteFailed,
}

/// Transactional persistence port backing [`BlobGcService`].
#[async_trait]
pub trait BlobGcRepository: Send + Sync {
  /// List abandoned multipart uploads (`status IN ('uploading', 'failed')`, `upload_id IS NOT NULL`)
  /// whose latest row/part activity is at or before `cutoff`.
  async fn list_stale_multipart_uploads(
    &self,
    cutoff: DateTime<Utc>,
    limit: usize,
  ) -> AuthResult<Vec<StaleMultipartUpload>>;

  /// List expired `pdf_export_jobs` rows (`output_blob_id IS NOT NULL`, `expires_at <= cutoff`).
  async fn list_expired_pdf_exports(
    &self,
    cutoff: DateTime<Utc>,
    limit: usize,
  ) -> AuthResult<Vec<ExpiredPdfExportCandidate>>;

  /// Dry-run DB grace-period check for a workspace blob candidate (`{workspace_id}/{relative_key}`).
  ///
  /// Returns `true` if no `blobs` row exists or the row's relevant timestamp
  /// (`deleted_at` when soft-deleted, otherwise `updated_at`) is at or before `cutoff`.
  async fn is_workspace_blob_past_grace_period(
    &self,
    workspace_id: Uuid,
    relative_key: &str,
    cutoff: DateTime<Utc>,
  ) -> AuthResult<bool>;

  /// Live-verified, bytes-before-metadata reclamation of one unreferenced object key.
  async fn reclaim_unreferenced_object(
    &self,
    storage: &dyn BlobStoragePort,
    storage_key: &str,
    copilot_storage_prefix: &str,
    cutoff: DateTime<Utc>,
  ) -> AuthResult<ReclaimOutcome>;

  /// Live-verified, bytes-before-metadata reclamation of one stale multipart upload
  /// across both `{workspace_id}/multipart/{upload_id}/` and `__multipart/{upload_id}/`.
  async fn reclaim_stale_multipart_upload(
    &self,
    storage: &dyn BlobStoragePort,
    candidate: &StaleMultipartUpload,
    staged_part_keys: &[String],
    cutoff: DateTime<Utc>,
  ) -> AuthResult<ReclaimOutcome>;

  /// Live-verified, bytes-before-metadata reclamation of one expired PDF export job
  /// and its output blob(s).
  async fn reclaim_expired_pdf_export(
    &self,
    storage: &dyn BlobStoragePort,
    candidate: &ExpiredPdfExportCandidate,
    cutoff: DateTime<Utc>,
  ) -> AuthResult<ReclaimOutcome>;

  /// List stale non-pending `blobs` rows (`deleted_at <= cutoff`, `status = 'failed'`,
  /// or absent workspace) for metadata-only cleanup when storage bytes are already absent.
  async fn list_stale_orphan_blob_rows(&self, cutoff: DateTime<Utc>, limit: usize) -> AuthResult<Vec<(Uuid, String)>>;
}

/// Application owner for authoritative orphan scanning and Mark-and-Sweep blob GC.
#[derive(Clone)]
pub struct BlobGcService {
  inventory: Arc<dyn BlobReferenceInventoryPort>,
  repo: Arc<dyn BlobGcRepository>,
  storage: Arc<dyn BlobStoragePort>,
  audit_recorder: AuditRecorder,
}

impl BlobGcService {
  /// Construct a new [`BlobGcService`] from its capability ports.
  pub fn new(
    inventory: Arc<dyn BlobReferenceInventoryPort>,
    repo: Arc<dyn BlobGcRepository>,
    storage: Arc<dyn BlobStoragePort>,
    audit_recorder: AuditRecorder,
  ) -> Self {
    Self {
      inventory,
      repo,
      storage,
      audit_recorder,
    }
  }

  /// Perform a read-only orphan scan without writing an audit event.
  ///
  /// Used by passive inspection surfaces (`myoxus-cli storage orphans` and
  /// Admin storage status readback).
  #[instrument(skip(self), fields(grace_period_hours = policy.grace_period_hours, batch_size = policy.batch_size))]
  pub async fn scan_orphans(&self, policy: &BlobGcPolicy) -> AuthResult<BlobGcReport> {
    self.execute_sweep(BlobGcMode::DryRun, policy, Utc::now()).await
  }

  /// Run a GC sweep (`DryRun` or `Execute`) and record an `admin_audit_log`
  /// event under `category = 'workspace'`.
  #[instrument(skip(self, actor), fields(mode = mode.as_str(), grace_period_hours = policy.grace_period_hours, batch_size = policy.batch_size))]
  pub async fn run(&self, mode: BlobGcMode, policy: &BlobGcPolicy, actor: AuditActor) -> AuthResult<BlobGcReport> {
    let report = self.execute_sweep(mode, policy, Utc::now()).await?;
    let event_key = match mode {
      BlobGcMode::DryRun => "storage.blob_gc.dry_run",
      BlobGcMode::Execute => "storage.blob_gc.run",
    };
    let summary = serde_json::to_value(&report).ok();
    self
      .audit_recorder
      .record(AuditEvent::mutation(
        event_key,
        AuditCategory::Workspace,
        Some(AuditTarget {
          target_type: "storage".to_string(),
          target_id: "blob_gc".to_string(),
          target_label: Some("Global Blob GC".to_string()),
        }),
        actor,
        None,
        summary,
      ))
      .await;
    Ok(report)
  }

  /// Internal sweep implementation parameterized by `now` for deterministic tests.
  pub async fn execute_sweep(
    &self,
    mode: BlobGcMode,
    policy: &BlobGcPolicy,
    now: DateTime<Utc>,
  ) -> AuthResult<BlobGcReport> {
    policy.validate()?;

    let started_at = now;
    let cutoff = now - Duration::hours(policy.grace_period_hours as i64);

    // Phase 1 (Mark): Capture a single point-in-time global reference snapshot.
    let snapshot = self
      .inventory
      .collect_global_references(&policy.copilot_storage_prefix)
      .await?;

    let mut acc = SweepAccumulator::new(mode, started_at, policy, snapshot.workspace_usage_fence_ready);
    let mut handled_keys: HashSet<String> = HashSet::new();

    // Phase 2: Reclaim stale multipart uploads across BOTH `{workspace_id}/multipart/{upload_id}/`
    // and `__multipart/{upload_id}/` before the full-root object scan so active-row stale uploads
    // are neither missed nor double-counted.
    self
      .process_stale_multipart_uploads(mode, policy, cutoff, &mut acc, &mut handled_keys)
      .await?;

    // Phase 3: Reclaim expired PDF export jobs whose `expires_at <= cutoff`.
    self
      .process_expired_pdf_exports(mode, policy, cutoff, &snapshot, &mut acc, &mut handled_keys)
      .await?;

    // Phase 4 (Sweep): Stream the entire object-storage root in deterministic lexicographical order.
    self
      .process_storage_root(mode, policy, cutoff, &snapshot, &mut acc, &mut handled_keys)
      .await?;

    // Phase 5: In `Execute` mode, clean up stale DB-only `blobs` rows whose storage bytes are
    // already absent (`stat_object` -> `None`), honoring the global dirty-usage fence and batch cap.
    if mode == BlobGcMode::Execute && snapshot.workspace_usage_fence_ready && acc.remaining_budget(policy) > 0 {
      self
        .process_orphan_db_only_blob_rows(policy, cutoff, &mut acc, &mut handled_keys)
        .await?;
    }

    let report = acc.finish(Utc::now());
    info!(
      mode = report.mode.as_str(),
      workspace_usage_fence_ready = report.workspace_usage_fence_ready,
      scanned_objects = report.scanned_objects,
      orphan_objects = report.orphan_objects,
      orphan_bytes = report.orphan_bytes,
      reclaimed_objects = report.reclaimed_objects,
      reclaimed_bytes = report.reclaimed_bytes,
      reclaimed_db_rows = report.reclaimed_db_rows,
      stale_multipart_uploads_reclaimed = report.stale_multipart_uploads_reclaimed,
      expired_pdf_jobs_reclaimed = report.expired_pdf_jobs_reclaimed,
      skipped_grace_period = report.skipped_grace_period,
      skipped_fenced = report.skipped_fenced,
      skipped_rereferenced = report.skipped_rereferenced,
      delete_errors = report.delete_errors,
      batch_limit_reached = report.batch_limit_reached,
      "blob GC sweep completed"
    );
    Ok(report)
  }

  async fn list_all_under_prefix(&self, prefix: &str) -> AuthResult<Vec<(String, u64, Option<DateTime<Utc>>)>> {
    let mut out = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
      let page = self
        .storage
        .list_prefix(BlobListRequest {
          prefix: prefix.to_string(),
          cursor: cursor.clone(),
          limit: STORAGE_LIST_PAGE_SIZE,
        })
        .await
        .map_err(map_port_err)?;
      for obj in page.objects {
        out.push((obj.key, obj.size, obj.last_modified));
      }
      cursor = page.next_cursor;
      if cursor.is_none() {
        break;
      }
    }
    Ok(out)
  }

  async fn stat_object_optional(&self, key: &str) -> AuthResult<Option<crate::ports::BlobObjectMetadata>> {
    match self.storage.stat_object(key).await {
      Ok(meta) => Ok(Some(meta)),
      Err(PortError::NotFound(_)) => Ok(None),
      Err(err) => Err(map_port_err(err)),
    }
  }

  async fn resolve_last_modified(
    &self,
    key: &str,
    listed_mtime: Option<DateTime<Utc>>,
  ) -> AuthResult<Option<DateTime<Utc>>> {
    if listed_mtime.is_some() {
      return Ok(listed_mtime);
    }
    Ok(
      self
        .stat_object_optional(key)
        .await?
        .and_then(|meta| meta.last_modified),
    )
  }

  async fn process_stale_multipart_uploads(
    &self,
    mode: BlobGcMode,
    policy: &BlobGcPolicy,
    cutoff: DateTime<Utc>,
    acc: &mut SweepAccumulator,
    handled_keys: &mut HashSet<String>,
  ) -> AuthResult<()> {
    let fetch_limit = if mode == BlobGcMode::Execute {
      policy.batch_size.saturating_add(1)
    } else {
      10_000
    };
    let candidates = self.repo.list_stale_multipart_uploads(cutoff, fetch_limit).await?;
    for candidate in candidates {
      if mode == BlobGcMode::Execute && acc.remaining_budget(policy) == 0 {
        acc.batch_limit_reached = true;
        break;
      }

      let ws_prefix = format!("{}/multipart/{}/", candidate.workspace_id, candidate.upload_id);
      let global_prefix = format!("__multipart/{}/", candidate.upload_id);

      let mut staged = self.list_all_under_prefix(&ws_prefix).await?;
      staged.extend(self.list_all_under_prefix(&global_prefix).await?);

      let mut part_keys = Vec::with_capacity(staged.len());
      let mut total_part_bytes = 0_u64;
      let mut any_within_grace = false;

      for (key, size, listed_mtime) in &staged {
        handled_keys.insert(key.clone());
        acc.record_scanned(StorageObjectNamespace::MultipartStaging, *size);
        let mtime = self.resolve_last_modified(key, *listed_mtime).await?;
        if !is_past_cutoff(mtime, cutoff) {
          any_within_grace = true;
        }
        part_keys.push(key.clone());
        total_part_bytes = total_part_bytes.saturating_add(*size);
      }

      if any_within_grace {
        for _ in &part_keys {
          acc.record_skipped_grace(StorageObjectNamespace::MultipartStaging);
        }
        continue;
      }

      for (_key, size, _mtime) in &staged {
        acc.record_orphan(StorageObjectNamespace::MultipartStaging, *size);
      }

      if mode == BlobGcMode::DryRun {
        continue;
      }

      match self
        .repo
        .reclaim_stale_multipart_upload(self.storage.as_ref(), &candidate, &part_keys, cutoff)
        .await?
      {
        ReclaimOutcome::Reclaimed { deleted_db_rows } => {
          acc.action_count += 1;
          acc.stale_multipart_uploads_reclaimed += 1;
          acc.reclaimed_db_rows += deleted_db_rows;
          acc.record_reclaimed_batch(
            StorageObjectNamespace::MultipartStaging,
            part_keys.len() as u64,
            total_part_bytes,
          );
        }
        ReclaimOutcome::Rereferenced => {
          acc.undo_orphan_batch(
            StorageObjectNamespace::MultipartStaging,
            part_keys.len() as u64,
            total_part_bytes,
          );
          acc.record_skipped_rereferenced_batch(StorageObjectNamespace::MultipartStaging, part_keys.len() as u64);
        }
        ReclaimOutcome::Fenced => {
          acc.undo_orphan_batch(
            StorageObjectNamespace::MultipartStaging,
            part_keys.len() as u64,
            total_part_bytes,
          );
          acc.record_skipped_fenced_batch(StorageObjectNamespace::MultipartStaging, part_keys.len() as u64);
        }
        ReclaimOutcome::WithinGracePeriod => {
          acc.undo_orphan_batch(
            StorageObjectNamespace::MultipartStaging,
            part_keys.len() as u64,
            total_part_bytes,
          );
          acc.record_skipped_grace_batch(StorageObjectNamespace::MultipartStaging, part_keys.len() as u64);
        }
        ReclaimOutcome::StorageDeleteFailed => {
          acc.record_delete_error(StorageObjectNamespace::MultipartStaging);
        }
      }
    }
    Ok(())
  }

  async fn process_expired_pdf_exports(
    &self,
    mode: BlobGcMode,
    policy: &BlobGcPolicy,
    cutoff: DateTime<Utc>,
    snapshot: &GlobalBlobReferenceSnapshot,
    acc: &mut SweepAccumulator,
    handled_keys: &mut HashSet<String>,
  ) -> AuthResult<()> {
    let fetch_limit = if mode == BlobGcMode::Execute {
      policy.batch_size.saturating_add(1)
    } else {
      10_000
    };
    let candidates = self.repo.list_expired_pdf_exports(cutoff, fetch_limit).await?;
    for candidate in candidates {
      if mode == BlobGcMode::Execute && acc.remaining_budget(policy) == 0 {
        acc.batch_limit_reached = true;
        break;
      }

      let ws_key = format!("{}/pdf-export/{}", candidate.workspace_id, candidate.output_blob_id);
      let root_key = format!("pdf-export/{}", candidate.output_blob_id);

      let mut existing_objects: Vec<(String, StorageObjectNamespace, u64, Option<DateTime<Utc>>)> = Vec::new();
      if let Some(meta) = self.stat_object_optional(&ws_key).await? {
        handled_keys.insert(ws_key.clone());
        acc.record_scanned(StorageObjectNamespace::WorkspaceBlob, meta.size);
        existing_objects.push((
          ws_key,
          StorageObjectNamespace::WorkspaceBlob,
          meta.size,
          meta.last_modified,
        ));
      }
      if let Some(meta) = self.stat_object_optional(&root_key).await? {
        handled_keys.insert(root_key.clone());
        acc.record_scanned(StorageObjectNamespace::PdfExport, meta.size);
        existing_objects.push((
          root_key,
          StorageObjectNamespace::PdfExport,
          meta.size,
          meta.last_modified,
        ));
      }

      if !snapshot.workspace_usage_fence_ready {
        for (_k, ns, _sz, _m) in &existing_objects {
          acc.record_skipped_fenced(*ns);
        }
        continue;
      }

      let any_within_grace = existing_objects
        .iter()
        .any(|(_k, _ns, _sz, mtime)| !is_past_cutoff(*mtime, cutoff));
      if any_within_grace {
        for (_k, ns, _sz, _m) in &existing_objects {
          acc.record_skipped_grace(*ns);
        }
        continue;
      }

      for (_k, ns, sz, _m) in &existing_objects {
        acc.record_orphan(*ns, *sz);
      }

      if mode == BlobGcMode::DryRun {
        continue;
      }

      match self
        .repo
        .reclaim_expired_pdf_export(self.storage.as_ref(), &candidate, cutoff)
        .await?
      {
        ReclaimOutcome::Reclaimed { deleted_db_rows } => {
          acc.action_count += 1;
          acc.expired_pdf_jobs_reclaimed += 1;
          acc.reclaimed_db_rows += deleted_db_rows;
          for (_k, ns, sz, _m) in &existing_objects {
            acc.record_reclaimed(*ns, *sz);
          }
        }
        ReclaimOutcome::Rereferenced => {
          for (_k, ns, sz, _m) in &existing_objects {
            acc.undo_orphan(*ns, *sz);
            acc.record_skipped_rereferenced(*ns);
          }
        }
        ReclaimOutcome::Fenced => {
          for (_k, ns, sz, _m) in &existing_objects {
            acc.undo_orphan(*ns, *sz);
            acc.record_skipped_fenced(*ns);
          }
        }
        ReclaimOutcome::WithinGracePeriod => {
          for (_k, ns, sz, _m) in &existing_objects {
            acc.undo_orphan(*ns, *sz);
            acc.record_skipped_grace(*ns);
          }
        }
        ReclaimOutcome::StorageDeleteFailed => {
          let ns = existing_objects
            .first()
            .map(|(_, ns, _, _)| *ns)
            .unwrap_or(StorageObjectNamespace::PdfExport);
          acc.record_delete_error(ns);
        }
      }
    }
    Ok(())
  }

  async fn process_storage_root(
    &self,
    mode: BlobGcMode,
    policy: &BlobGcPolicy,
    cutoff: DateTime<Utc>,
    snapshot: &GlobalBlobReferenceSnapshot,
    acc: &mut SweepAccumulator,
    handled_keys: &mut HashSet<String>,
  ) -> AuthResult<()> {
    let mut cursor: Option<String> = None;
    loop {
      if mode == BlobGcMode::Execute && acc.remaining_budget(policy) == 0 {
        acc.batch_limit_reached = true;
        break;
      }

      let page = self
        .storage
        .list_prefix(BlobListRequest {
          prefix: String::new(),
          cursor: cursor.clone(),
          limit: STORAGE_LIST_PAGE_SIZE,
        })
        .await
        .map_err(map_port_err)?;

      for obj in page.objects {
        if handled_keys.contains(&obj.key) {
          continue;
        }
        let (ns, status) = snapshot.classify_key(&obj.key, &policy.copilot_storage_prefix);
        acc.record_scanned(ns, obj.size);

        match status {
          StorageKeyReferenceStatus::Referenced => continue,
          StorageKeyReferenceStatus::Fenced => {
            acc.record_skipped_fenced(ns);
            continue;
          }
          StorageKeyReferenceStatus::Unreferenced => {}
        }

        let mtime = self.resolve_last_modified(&obj.key, obj.last_modified).await?;
        if !is_past_cutoff(mtime, cutoff) {
          acc.record_skipped_grace(ns);
          continue;
        }

        if ns == StorageObjectNamespace::WorkspaceBlob {
          let Some((ws_raw, rel_key)) = obj.key.split_once('/') else {
            acc.record_skipped_fenced(ns);
            continue;
          };
          let Ok(workspace_id) = Uuid::parse_str(ws_raw) else {
            acc.record_skipped_fenced(ns);
            continue;
          };
          if !self
            .repo
            .is_workspace_blob_past_grace_period(workspace_id, rel_key, cutoff)
            .await?
          {
            acc.record_skipped_grace(ns);
            continue;
          }
        }

        acc.record_orphan(ns, obj.size);
        handled_keys.insert(obj.key.clone());

        if mode == BlobGcMode::DryRun {
          continue;
        }

        if acc.remaining_budget(policy) == 0 {
          acc.batch_limit_reached = true;
          break;
        }

        match self
          .repo
          .reclaim_unreferenced_object(self.storage.as_ref(), &obj.key, &policy.copilot_storage_prefix, cutoff)
          .await?
        {
          ReclaimOutcome::Reclaimed { deleted_db_rows } => {
            acc.action_count += 1;
            acc.reclaimed_db_rows += deleted_db_rows;
            acc.record_reclaimed(ns, obj.size);
          }
          ReclaimOutcome::Rereferenced => {
            acc.undo_orphan(ns, obj.size);
            acc.record_skipped_rereferenced(ns);
          }
          ReclaimOutcome::Fenced => {
            acc.undo_orphan(ns, obj.size);
            acc.record_skipped_fenced(ns);
          }
          ReclaimOutcome::WithinGracePeriod => {
            acc.undo_orphan(ns, obj.size);
            acc.record_skipped_grace(ns);
          }
          ReclaimOutcome::StorageDeleteFailed => {
            warn!(key = %obj.key, "blob GC storage delete failed; DB metadata preserved for retry");
            acc.record_delete_error(ns);
          }
        }
      }

      if acc.batch_limit_reached {
        break;
      }
      cursor = page.next_cursor;
      if cursor.is_none() {
        break;
      }
    }
    Ok(())
  }

  async fn process_orphan_db_only_blob_rows(
    &self,
    policy: &BlobGcPolicy,
    cutoff: DateTime<Utc>,
    acc: &mut SweepAccumulator,
    handled_keys: &mut HashSet<String>,
  ) -> AuthResult<()> {
    let remaining = acc.remaining_budget(policy);
    if remaining == 0 {
      return Ok(());
    }
    let rows = self
      .repo
      .list_stale_orphan_blob_rows(cutoff, remaining.saturating_add(1))
      .await?;
    for (workspace_id, rel_key) in rows {
      if acc.remaining_budget(policy) == 0 {
        acc.batch_limit_reached = true;
        break;
      }
      let storage_key = format!("{workspace_id}/{rel_key}");
      if handled_keys.contains(&storage_key) {
        continue;
      }
      if self.stat_object_optional(&storage_key).await?.is_some() {
        continue;
      }
      handled_keys.insert(storage_key.clone());
      match self
        .repo
        .reclaim_unreferenced_object(
          self.storage.as_ref(),
          &storage_key,
          &policy.copilot_storage_prefix,
          cutoff,
        )
        .await?
      {
        ReclaimOutcome::Reclaimed { deleted_db_rows } => {
          if deleted_db_rows > 0 {
            acc.action_count += 1;
            acc.reclaimed_db_rows += deleted_db_rows;
          }
        }
        ReclaimOutcome::Rereferenced => {
          acc.record_skipped_rereferenced(StorageObjectNamespace::WorkspaceBlob);
        }
        ReclaimOutcome::Fenced => {
          acc.record_skipped_fenced(StorageObjectNamespace::WorkspaceBlob);
        }
        ReclaimOutcome::WithinGracePeriod => {
          acc.record_skipped_grace(StorageObjectNamespace::WorkspaceBlob);
        }
        ReclaimOutcome::StorageDeleteFailed => {
          acc.record_delete_error(StorageObjectNamespace::WorkspaceBlob);
        }
      }
    }
    Ok(())
  }
}

fn is_past_cutoff(last_modified: Option<DateTime<Utc>>, cutoff: DateTime<Utc>) -> bool {
  matches!(last_modified, Some(ts) if ts <= cutoff)
}

fn map_port_err(err: PortError) -> AuthError {
  AuthError::Storage(err.to_string())
}

struct SweepAccumulator {
  mode: BlobGcMode,
  started_at: DateTime<Utc>,
  grace_period_hours: u64,
  batch_size: usize,
  workspace_usage_fence_ready: bool,
  batch_limit_reached: bool,
  action_count: usize,
  reclaimed_db_rows: u64,
  stale_multipart_uploads_reclaimed: u64,
  expired_pdf_jobs_reclaimed: u64,
  by_namespace: BTreeMap<StorageObjectNamespace, NamespaceGcStats>,
}

impl SweepAccumulator {
  fn new(
    mode: BlobGcMode,
    started_at: DateTime<Utc>,
    policy: &BlobGcPolicy,
    workspace_usage_fence_ready: bool,
  ) -> Self {
    Self {
      mode,
      started_at,
      grace_period_hours: policy.grace_period_hours,
      batch_size: policy.batch_size,
      workspace_usage_fence_ready,
      batch_limit_reached: false,
      action_count: 0,
      reclaimed_db_rows: 0,
      stale_multipart_uploads_reclaimed: 0,
      expired_pdf_jobs_reclaimed: 0,
      by_namespace: BTreeMap::new(),
    }
  }

  fn remaining_budget(&self, policy: &BlobGcPolicy) -> usize {
    policy.batch_size.saturating_sub(self.action_count)
  }

  fn entry(&mut self, ns: StorageObjectNamespace) -> &mut NamespaceGcStats {
    self.by_namespace.entry(ns).or_insert_with(|| NamespaceGcStats::new(ns))
  }

  fn record_scanned(&mut self, ns: StorageObjectNamespace, bytes: u64) {
    let e = self.entry(ns);
    e.scanned_objects += 1;
    e.scanned_bytes = e.scanned_bytes.saturating_add(bytes);
  }

  fn record_orphan(&mut self, ns: StorageObjectNamespace, bytes: u64) {
    let e = self.entry(ns);
    e.orphan_objects += 1;
    e.orphan_bytes = e.orphan_bytes.saturating_add(bytes);
  }

  fn undo_orphan(&mut self, ns: StorageObjectNamespace, bytes: u64) {
    self.undo_orphan_batch(ns, 1, bytes);
  }

  fn undo_orphan_batch(&mut self, ns: StorageObjectNamespace, count: u64, bytes: u64) {
    let e = self.entry(ns);
    e.orphan_objects = e.orphan_objects.saturating_sub(count);
    e.orphan_bytes = e.orphan_bytes.saturating_sub(bytes);
  }

  fn record_reclaimed(&mut self, ns: StorageObjectNamespace, bytes: u64) {
    self.record_reclaimed_batch(ns, 1, bytes);
  }

  fn record_reclaimed_batch(&mut self, ns: StorageObjectNamespace, count: u64, bytes: u64) {
    let e = self.entry(ns);
    e.reclaimed_objects += count;
    e.reclaimed_bytes = e.reclaimed_bytes.saturating_add(bytes);
  }

  fn record_skipped_grace(&mut self, ns: StorageObjectNamespace) {
    self.record_skipped_grace_batch(ns, 1);
  }

  fn record_skipped_grace_batch(&mut self, ns: StorageObjectNamespace, count: u64) {
    self.entry(ns).skipped_grace_period += count;
  }

  fn record_skipped_fenced(&mut self, ns: StorageObjectNamespace) {
    self.record_skipped_fenced_batch(ns, 1);
  }

  fn record_skipped_fenced_batch(&mut self, ns: StorageObjectNamespace, count: u64) {
    self.entry(ns).skipped_fenced += count;
  }

  fn record_skipped_rereferenced(&mut self, ns: StorageObjectNamespace) {
    self.record_skipped_rereferenced_batch(ns, 1);
  }

  fn record_skipped_rereferenced_batch(&mut self, ns: StorageObjectNamespace, count: u64) {
    self.entry(ns).skipped_rereferenced += count;
  }

  fn record_delete_error(&mut self, ns: StorageObjectNamespace) {
    self.entry(ns).delete_errors += 1;
  }

  fn finish(self, finished_at: DateTime<Utc>) -> BlobGcReport {
    let namespaces: Vec<NamespaceGcStats> = self.by_namespace.into_values().collect();
    let scanned_objects = namespaces.iter().map(|n| n.scanned_objects).sum();
    let scanned_bytes = namespaces.iter().map(|n| n.scanned_bytes).sum();
    let orphan_objects = namespaces.iter().map(|n| n.orphan_objects).sum();
    let orphan_bytes = namespaces.iter().map(|n| n.orphan_bytes).sum();
    let reclaimed_objects = namespaces.iter().map(|n| n.reclaimed_objects).sum();
    let reclaimed_bytes = namespaces.iter().map(|n| n.reclaimed_bytes).sum();
    let skipped_grace_period = namespaces.iter().map(|n| n.skipped_grace_period).sum();
    let skipped_fenced = namespaces.iter().map(|n| n.skipped_fenced).sum();
    let skipped_rereferenced = namespaces.iter().map(|n| n.skipped_rereferenced).sum();
    let delete_errors = namespaces.iter().map(|n| n.delete_errors).sum();

    BlobGcReport {
      mode: self.mode,
      started_at: self.started_at,
      finished_at,
      grace_period_hours: self.grace_period_hours,
      batch_size: self.batch_size,
      workspace_usage_fence_ready: self.workspace_usage_fence_ready,
      batch_limit_reached: self.batch_limit_reached,
      scanned_objects,
      scanned_bytes,
      orphan_objects,
      orphan_bytes,
      reclaimed_objects,
      reclaimed_bytes,
      reclaimed_db_rows: self.reclaimed_db_rows,
      stale_multipart_uploads_reclaimed: self.stale_multipart_uploads_reclaimed,
      expired_pdf_jobs_reclaimed: self.expired_pdf_jobs_reclaimed,
      skipped_grace_period,
      skipped_fenced,
      skipped_rereferenced,
      delete_errors,
      namespaces,
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::ports::{
    BlobListPage, BlobObjectMetadata, BlobPathWriteRequest, BlobReadResponse, BlobWriteRequest,
    MultipartCompleteRequest, MultipartCreateRequest, MultipartCreateResponse, MultipartPartUrlRequest,
    MultipartPartUrlResponse, PortResult,
  };
  use bytes::Bytes;
  use myoxus_domain::audit::{AuditEntry, AuditError, AuditFilter, AuditLogStore};
  use std::path::Path;
  use std::sync::Mutex;

  type FakeStorageEntry = (u64, Option<DateTime<Utc>>);

  #[derive(Default)]
  struct FakeStorage {
    objects: Mutex<BTreeMap<String, FakeStorageEntry>>,
    fail_delete_keys: Mutex<HashSet<String>>,
    deleted_keys: Mutex<Vec<String>>,
  }

  impl FakeStorage {
    fn insert(&self, key: &str, size: u64, last_modified: Option<DateTime<Utc>>) {
      self
        .objects
        .lock()
        .expect("lock")
        .insert(key.to_string(), (size, last_modified));
    }

    fn fail_deletes_for(&self, key: &str) {
      self.fail_delete_keys.lock().expect("lock").insert(key.to_string());
    }

    fn remaining_keys(&self) -> Vec<String> {
      self.objects.lock().expect("lock").keys().cloned().collect()
    }
  }

  #[async_trait]
  impl BlobStoragePort for FakeStorage {
    async fn write_blob(&self, _req: BlobWriteRequest) -> PortResult<()> {
      Ok(())
    }
    async fn write_blob_from_path(&self, _req: BlobPathWriteRequest) -> PortResult<()> {
      Ok(())
    }
    async fn read_blob(&self, key: &str) -> PortResult<BlobReadResponse> {
      Err(PortError::NotFound(key.to_string()))
    }
    async fn read_blob_to_path(&self, key: &str, _dest: &Path) -> PortResult<BlobObjectMetadata> {
      Err(PortError::NotFound(key.to_string()))
    }
    async fn stat_object(&self, key: &str) -> PortResult<BlobObjectMetadata> {
      self
        .objects
        .lock()
        .expect("lock")
        .get(key)
        .map(|(size, mtime)| BlobObjectMetadata {
          key: key.to_string(),
          size: *size,
          last_modified: *mtime,
          etag: None,
          content_type: None,
        })
        .ok_or_else(|| PortError::NotFound(key.to_string()))
    }
    async fn list_prefix(&self, req: BlobListRequest) -> PortResult<BlobListPage> {
      let guard = self.objects.lock().expect("lock");
      let mut matches: Vec<BlobObjectMetadata> = guard
        .iter()
        .filter(|(k, _)| k.starts_with(&req.prefix))
        .filter(|(k, _)| req.cursor.as_deref().is_none_or(|c| k.as_str() > c))
        .map(|(k, (size, mtime))| BlobObjectMetadata {
          key: k.clone(),
          size: *size,
          last_modified: *mtime,
          etag: None,
          content_type: None,
        })
        .collect();
      let has_more = matches.len() > req.limit;
      matches.truncate(req.limit);
      let next_cursor = if has_more {
        matches.last().map(|o| o.key.clone())
      } else {
        None
      };
      Ok(BlobListPage {
        objects: matches,
        next_cursor,
      })
    }
    async fn delete_blob(&self, key: &str) -> PortResult<()> {
      if self.fail_delete_keys.lock().expect("lock").contains(key) {
        return Err(PortError::Transport("injected storage I/O failure".to_string()));
      }
      self.deleted_keys.lock().expect("lock").push(key.to_string());
      self.objects.lock().expect("lock").remove(key);
      Ok(())
    }
    async fn put_avatar(&self, key: &str, _data: Bytes, _content_type: &str) -> PortResult<String> {
      Ok(key.to_string())
    }
    async fn get_avatar(&self, key: &str) -> PortResult<BlobReadResponse> {
      Err(PortError::NotFound(key.to_string()))
    }
    async fn delete_avatar(&self, _key: &str) -> PortResult<()> {
      Ok(())
    }
    async fn create_multipart_upload(&self, _req: MultipartCreateRequest) -> PortResult<MultipartCreateResponse> {
      Err(PortError::Transport("unused".into()))
    }
    async fn create_multipart_part_url(&self, _req: MultipartPartUrlRequest) -> PortResult<MultipartPartUrlResponse> {
      Err(PortError::Transport("unused".into()))
    }
    async fn complete_multipart_upload(&self, _req: MultipartCompleteRequest) -> PortResult<()> {
      Err(PortError::Transport("unused".into()))
    }
    async fn abort_multipart_upload(&self, _upload_id: Uuid) -> PortResult<()> {
      Ok(())
    }
  }

  struct FakeInventory {
    snapshot: GlobalBlobReferenceSnapshot,
  }

  #[async_trait]
  impl BlobReferenceInventoryPort for FakeInventory {
    async fn collect_global_references(
      &self,
      _copilot_storage_prefix: &str,
    ) -> AuthResult<GlobalBlobReferenceSnapshot> {
      Ok(self.snapshot.clone())
    }
    async fn check_storage_key_status(
      &self,
      storage_key: &str,
      copilot_storage_prefix: &str,
    ) -> AuthResult<StorageKeyReferenceStatus> {
      Ok(self.snapshot.classify_key(storage_key, copilot_storage_prefix).1)
    }
  }

  #[derive(Default)]
  struct FakeGcRepo {
    stale_multiparts: Vec<StaleMultipartUpload>,
    expired_pdfs: Vec<ExpiredPdfExportCandidate>,
    rereferenced_keys: HashSet<String>,
    reclaimed_keys: Mutex<Vec<String>>,
  }

  #[async_trait]
  impl BlobGcRepository for FakeGcRepo {
    async fn list_stale_multipart_uploads(
      &self,
      _cutoff: DateTime<Utc>,
      limit: usize,
    ) -> AuthResult<Vec<StaleMultipartUpload>> {
      Ok(self.stale_multiparts.iter().take(limit).cloned().collect())
    }
    async fn list_expired_pdf_exports(
      &self,
      _cutoff: DateTime<Utc>,
      limit: usize,
    ) -> AuthResult<Vec<ExpiredPdfExportCandidate>> {
      Ok(self.expired_pdfs.iter().take(limit).cloned().collect())
    }
    async fn is_workspace_blob_past_grace_period(
      &self,
      _workspace_id: Uuid,
      _relative_key: &str,
      _cutoff: DateTime<Utc>,
    ) -> AuthResult<bool> {
      Ok(true)
    }
    async fn reclaim_unreferenced_object(
      &self,
      storage: &dyn BlobStoragePort,
      storage_key: &str,
      _copilot_storage_prefix: &str,
      _cutoff: DateTime<Utc>,
    ) -> AuthResult<ReclaimOutcome> {
      if self.rereferenced_keys.contains(storage_key) {
        return Ok(ReclaimOutcome::Rereferenced);
      }
      if storage.delete_blob(storage_key).await.is_err() {
        return Ok(ReclaimOutcome::StorageDeleteFailed);
      }
      self.reclaimed_keys.lock().expect("lock").push(storage_key.to_string());
      Ok(ReclaimOutcome::Reclaimed { deleted_db_rows: 1 })
    }
    async fn reclaim_stale_multipart_upload(
      &self,
      storage: &dyn BlobStoragePort,
      _candidate: &StaleMultipartUpload,
      staged_part_keys: &[String],
      _cutoff: DateTime<Utc>,
    ) -> AuthResult<ReclaimOutcome> {
      for key in staged_part_keys {
        if storage.delete_blob(key).await.is_err() {
          return Ok(ReclaimOutcome::StorageDeleteFailed);
        }
      }
      Ok(ReclaimOutcome::Reclaimed { deleted_db_rows: 1 })
    }
    async fn reclaim_expired_pdf_export(
      &self,
      storage: &dyn BlobStoragePort,
      candidate: &ExpiredPdfExportCandidate,
      _cutoff: DateTime<Utc>,
    ) -> AuthResult<ReclaimOutcome> {
      let key = format!("{}/pdf-export/{}", candidate.workspace_id, candidate.output_blob_id);
      if storage.delete_blob(&key).await.is_err() {
        return Ok(ReclaimOutcome::StorageDeleteFailed);
      }
      Ok(ReclaimOutcome::Reclaimed { deleted_db_rows: 2 })
    }
    async fn list_stale_orphan_blob_rows(
      &self,
      _cutoff: DateTime<Utc>,
      _limit: usize,
    ) -> AuthResult<Vec<(Uuid, String)>> {
      Ok(Vec::new())
    }
  }

  #[derive(Default)]
  struct RecordingAuditStore {
    events: Mutex<Vec<AuditEvent>>,
  }

  #[async_trait]
  impl AuditLogStore for RecordingAuditStore {
    async fn record(&self, event: AuditEvent) -> Result<(), AuditError> {
      self.events.lock().expect("lock").push(event);
      Ok(())
    }
    async fn list(&self, _filter: AuditFilter, _skip: i64, _take: i64) -> Result<Vec<AuditEntry>, AuditError> {
      Ok(Vec::new())
    }
    async fn list_cursor(
      &self,
      _filter: AuditFilter,
      _after: Option<myoxus_domain::audit::AuditCursor>,
      _limit: i64,
    ) -> Result<Vec<AuditEntry>, AuditError> {
      Ok(Vec::new())
    }
    async fn count(&self, _filter: AuditFilter) -> Result<i64, AuditError> {
      Ok(0)
    }
    async fn get_by_id(&self, _id: Uuid) -> Result<Option<AuditEntry>, AuditError> {
      Ok(None)
    }
  }

  #[tokio::test]
  async fn sweep_respects_grace_period_dirty_fence_unknown_prefixes_io_failures_and_audit() {
    let now = Utc::now();
    let old = now - Duration::hours(48);
    let fresh = now - Duration::hours(2);
    let ws = Uuid::new_v4();

    let live_key = format!("{ws}/live.bin");
    let orphan_ws_key = format!("{ws}/orphan.bin");
    let fresh_orphan_key = format!("{ws}/fresh.bin");
    let no_mtime_key = "avatars/no-mtime.png".to_string();
    let unknown_key = "custom-operator-dir/keep.txt".to_string();
    let fail_io_key = "copilot-output/w/u/fail.png".to_string();
    let ok_copilot_key = "copilot-output/w/u/old.png".to_string();

    let storage = Arc::new(FakeStorage::default());
    storage.insert(&live_key, 100, Some(old));
    storage.insert(&orphan_ws_key, 200, Some(old));
    storage.insert(&fresh_orphan_key, 300, Some(fresh));
    storage.insert(&no_mtime_key, 400, None);
    storage.insert(&unknown_key, 500, Some(old));
    storage.insert(&fail_io_key, 600, Some(old));
    storage.insert(&ok_copilot_key, 700, Some(old));
    storage.fail_deletes_for(&fail_io_key);

    let mut snapshot = GlobalBlobReferenceSnapshot {
      workspace_usage_fence_ready: false,
      ..Default::default()
    };
    snapshot.live_storage_keys.insert(live_key.clone());

    let audit_store = Arc::new(RecordingAuditStore::default());
    let service = BlobGcService::new(
      Arc::new(FakeInventory { snapshot }),
      Arc::new(FakeGcRepo::default()),
      storage.clone(),
      AuditRecorder::new(audit_store.clone()),
    );

    let policy = BlobGcPolicy::default();
    // Read-only scan_orphans writes NO audit event and respects dirty fence.
    let dry = service.scan_orphans(&policy).await.expect("scan_orphans");
    assert!(!dry.workspace_usage_fence_ready);
    assert_eq!(dry.orphan_objects, 2, "only copilot keys are unfenced when dirty=true");
    assert_eq!(dry.orphan_bytes, 1300);
    assert_eq!(
      dry.skipped_fenced, 4,
      "all 3 workspace blobs + unknown prefix are fenced fail-closed when dirty=true"
    );
    assert_eq!(dry.skipped_grace_period, 1, "missing mtime fails closed");
    assert!(audit_store.events.lock().expect("lock").is_empty());

    // Execute run records workspace audit event, preserves failed I/O key, deletes only ok_copilot_key.
    let executed = service
      .run(BlobGcMode::Execute, &policy, AuditActor::system())
      .await
      .expect("execute run");
    assert_eq!(executed.reclaimed_objects, 1);
    assert_eq!(executed.reclaimed_bytes, 700);
    assert_eq!(executed.delete_errors, 1);
    assert!(!storage.remaining_keys().contains(&ok_copilot_key));
    assert!(storage.remaining_keys().contains(&fail_io_key));
    assert!(storage.remaining_keys().contains(&live_key));
    assert!(storage.remaining_keys().contains(&orphan_ws_key));
    assert!(storage.remaining_keys().contains(&unknown_key));

    let events = audit_store.events.lock().expect("lock");
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].category, AuditCategory::Workspace);
    assert_eq!(events[0].event_key, "storage.blob_gc.run");
  }

  #[tokio::test]
  async fn execute_enforces_batch_size_cap_and_rereferenced_check() {
    let now = Utc::now();
    let old = now - Duration::hours(48);
    let storage = Arc::new(FakeStorage::default());
    storage.insert("avatars/a.png", 10, Some(old));
    storage.insert("avatars/b.png", 20, Some(old));
    storage.insert("avatars/c.png", 30, Some(old));

    let mut repo = FakeGcRepo::default();
    repo.rereferenced_keys.insert("avatars/a.png".to_string());

    let service = BlobGcService::new(
      Arc::new(FakeInventory {
        snapshot: GlobalBlobReferenceSnapshot {
          workspace_usage_fence_ready: true,
          ..Default::default()
        },
      }),
      Arc::new(repo),
      storage.clone(),
      AuditRecorder::noop(),
    );

    let policy = BlobGcPolicy {
      enabled: true,
      grace_period_hours: 24,
      batch_size: 1,
      copilot_storage_prefix: "copilot/".to_string(),
    };
    let report = service
      .execute_sweep(BlobGcMode::Execute, &policy, now)
      .await
      .expect("bounded sweep");
    assert!(report.batch_limit_reached);
    assert_eq!(report.skipped_rereferenced, 1);
    assert_eq!(report.reclaimed_objects, 1);
    assert_eq!(report.reclaimed_bytes, 20);
    assert!(storage.remaining_keys().contains(&"avatars/a.png".to_string()));
    assert!(!storage.remaining_keys().contains(&"avatars/b.png".to_string()));
    assert!(storage.remaining_keys().contains(&"avatars/c.png".to_string()));
  }
}
