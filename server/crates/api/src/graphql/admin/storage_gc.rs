// SPDX-License-Identifier: AGPL-3.0-or-later
//! Admin Storage Blob GC status, audited dry-run, and confirmed execution resolvers.
//!
//! All resolvers in this module are mounted exclusively under [`super::AdminRoot`]
//! and enforce [`ensure_admin`] before touching storage or audit records
//! (`LRN-20260508-ADMINROOT-WRAPPER-AUTH-NARROWING`).

use std::sync::Arc;

use async_graphql::{Context, Result, SimpleObject};
use chrono::{DateTime, Utc};
use myoxus_application::audit::{AuditCategory, AuditFilter};
use myoxus_application::blob_gc::{BlobGcMode, BlobGcPolicy, BlobGcReport, NamespaceGcStats};
use tracing::instrument;

use crate::state::ApiState;

use super::helpers::{ensure_admin, resolve_audit_actor};

/// Per-namespace orphan and reclamation breakdown returned by Blob GC operations.
#[derive(SimpleObject, Debug, Clone)]
pub struct AdminBlobGcNamespaceStatsType {
  /// Stable snake_case namespace identifier (e.g. `workspace_blob`, `multipart_staging`, `copilot`).
  pub namespace: String,
  /// Total objects scanned under this namespace.
  pub scanned_objects: i64,
  /// Total bytes scanned under this namespace.
  pub scanned_bytes: i64,
  /// Verified unreferenced objects past the grace period.
  pub orphan_objects: i64,
  /// Total bytes across verified orphans in this namespace.
  pub orphan_bytes: i64,
  /// Objects reclaimed in `execute` mode (`0` for read-only scans and dry-runs).
  pub reclaimed_objects: i64,
  /// Bytes reclaimed in `execute` mode (`0` for read-only scans and dry-runs).
  pub reclaimed_bytes: i64,
  /// Objects skipped because object or DB timestamps were still within the grace period.
  pub skipped_grace_period: i64,
  /// Objects skipped fail-closed due to a dirty `document_blob_usage` fence or unknown prefix.
  pub skipped_fenced: i64,
  /// Objects skipped because live transactional verification detected a new reference.
  pub skipped_rereferenced: i64,
  /// Storage I/O delete errors where DB metadata was preserved intact for retry.
  pub delete_errors: i64,
}

impl From<NamespaceGcStats> for AdminBlobGcNamespaceStatsType {
  fn from(value: NamespaceGcStats) -> Self {
    Self {
      namespace: value.namespace.as_str().to_string(),
      scanned_objects: value.scanned_objects as i64,
      scanned_bytes: value.scanned_bytes as i64,
      orphan_objects: value.orphan_objects as i64,
      orphan_bytes: value.orphan_bytes as i64,
      reclaimed_objects: value.reclaimed_objects as i64,
      reclaimed_bytes: value.reclaimed_bytes as i64,
      skipped_grace_period: value.skipped_grace_period as i64,
      skipped_fenced: value.skipped_fenced as i64,
      skipped_rereferenced: value.skipped_rereferenced as i64,
      delete_errors: value.delete_errors as i64,
    }
  }
}

/// Complete report for a read-only orphan scan, dry-run preview, or confirmed GC execution.
#[derive(SimpleObject, Debug, Clone)]
pub struct AdminBlobGcReportType {
  /// `"dry_run"` or `"execute"`.
  pub mode: String,
  pub started_at: DateTime<Utc>,
  pub finished_at: DateTime<Utc>,
  pub grace_period_hours: i64,
  pub batch_size: i32,
  /// `true` iff `NOT EXISTS (SELECT 1 FROM document_blob_usage WHERE dirty)`.
  pub workspace_usage_fence_ready: bool,
  pub batch_limit_reached: bool,
  pub scanned_objects: i64,
  pub scanned_bytes: i64,
  pub orphan_objects: i64,
  pub orphan_bytes: i64,
  pub reclaimed_objects: i64,
  pub reclaimed_bytes: i64,
  pub reclaimed_db_rows: i64,
  pub stale_multipart_uploads_reclaimed: i64,
  pub expired_pdf_jobs_reclaimed: i64,
  pub skipped_grace_period: i64,
  pub skipped_fenced: i64,
  pub skipped_rereferenced: i64,
  pub delete_errors: i64,
  pub namespaces: Vec<AdminBlobGcNamespaceStatsType>,
}

impl From<BlobGcReport> for AdminBlobGcReportType {
  fn from(value: BlobGcReport) -> Self {
    Self {
      mode: value.mode.as_str().to_string(),
      started_at: value.started_at,
      finished_at: value.finished_at,
      grace_period_hours: value.grace_period_hours as i64,
      batch_size: value.batch_size as i32,
      workspace_usage_fence_ready: value.workspace_usage_fence_ready,
      batch_limit_reached: value.batch_limit_reached,
      scanned_objects: value.scanned_objects as i64,
      scanned_bytes: value.scanned_bytes as i64,
      orphan_objects: value.orphan_objects as i64,
      orphan_bytes: value.orphan_bytes as i64,
      reclaimed_objects: value.reclaimed_objects as i64,
      reclaimed_bytes: value.reclaimed_bytes as i64,
      reclaimed_db_rows: value.reclaimed_db_rows as i64,
      stale_multipart_uploads_reclaimed: value.stale_multipart_uploads_reclaimed as i64,
      expired_pdf_jobs_reclaimed: value.expired_pdf_jobs_reclaimed as i64,
      skipped_grace_period: value.skipped_grace_period as i64,
      skipped_fenced: value.skipped_fenced as i64,
      skipped_rereferenced: value.skipped_rereferenced as i64,
      delete_errors: value.delete_errors as i64,
      namespaces: value.namespaces.into_iter().map(Into::into).collect(),
    }
  }
}

/// Summary of the most recent audited GC run or dry-run recorded in `admin_audit_log`.
#[derive(SimpleObject, Debug, Clone)]
pub struct AdminBlobGcLastRunType {
  pub event_id: String,
  pub event_key: String,
  pub actor_label: Option<String>,
  pub actor_kind: String,
  pub created_at: DateTime<Utc>,
  pub report: Option<AdminBlobGcReportType>,
}

/// Live Admin Storage GC overview: effective settings, current read-only orphan scan,
/// and most recent audited run summary.
#[derive(SimpleObject, Debug, Clone)]
pub struct AdminBlobGcStatusType {
  pub enabled: bool,
  pub grace_period_hours: i64,
  pub batch_size: i32,
  pub current_scan: AdminBlobGcReportType,
  pub last_run: Option<AdminBlobGcLastRunType>,
}

fn apply_policy_overrides(
  mut policy: BlobGcPolicy,
  grace_period_hours: Option<i32>,
  batch_size: Option<i32>,
) -> Result<BlobGcPolicy> {
  if let Some(hours) = grace_period_hours {
    let parsed =
      u64::try_from(hours).map_err(|_| async_graphql::Error::new("gracePeriodHours must be between 1 and 8760"))?;
    policy.grace_period_hours = parsed;
  }
  if let Some(size) = batch_size {
    let parsed =
      usize::try_from(size).map_err(|_| async_graphql::Error::new("batchSize must be between 1 and 10000"))?;
    policy.batch_size = parsed;
  }
  policy.validate().map_err(crate::graphql::utils::map_gql_error)?;
  Ok(policy)
}

#[instrument(skip(ctx), level = "debug")]
pub(super) async fn blob_gc_status(ctx: &Context<'_>) -> Result<AdminBlobGcStatusType> {
  ensure_admin(ctx).await?;
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  let service = state
    .blob_gc_service()
    .ok_or_else(|| async_graphql::Error::new("Blob garbage collection service is not configured"))?;
  let policy = state
    .effective_config()
    .await
    .storage_gc_policy()
    .map_err(async_graphql::Error::new)?;

  let current_scan = service
    .scan_orphans(&policy)
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;

  let recent_entries = state
    .audit_recorder()
    .list(
      AuditFilter {
        category: Some(AuditCategory::Workspace),
        event_key_prefix: Some("storage.blob_gc.".to_string()),
        ..Default::default()
      },
      0,
      1,
    )
    .await
    .map_err(|err| async_graphql::Error::new(format!("failed to read blob GC audit history: {err}")))?;

  let last_run = recent_entries.into_iter().next().map(|entry| {
    let parsed_report = entry
      .new_value
      .and_then(|val| serde_json::from_value::<BlobGcReport>(val).ok())
      .map(Into::into);
    AdminBlobGcLastRunType {
      event_id: entry.id.to_string(),
      event_key: entry.event_key,
      actor_label: entry.actor_label,
      actor_kind: entry.actor_kind.as_str().to_string(),
      created_at: entry.created_at,
      report: parsed_report,
    }
  });

  Ok(AdminBlobGcStatusType {
    enabled: policy.enabled,
    grace_period_hours: policy.grace_period_hours as i64,
    batch_size: policy.batch_size as i32,
    current_scan: current_scan.into(),
    last_run,
  })
}

#[instrument(skip(ctx), level = "info")]
pub(super) async fn dry_run_blob_gc(
  ctx: &Context<'_>,
  grace_period_hours: Option<i32>,
  batch_size: Option<i32>,
) -> Result<AdminBlobGcReportType> {
  ensure_admin(ctx).await?;
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  let service = state
    .blob_gc_service()
    .ok_or_else(|| async_graphql::Error::new("Blob garbage collection service is not configured"))?;
  let base_policy = state
    .effective_config()
    .await
    .storage_gc_policy()
    .map_err(async_graphql::Error::new)?;
  let policy = apply_policy_overrides(base_policy, grace_period_hours, batch_size)?;
  let actor = resolve_audit_actor(ctx).await;

  let report = service
    .run(BlobGcMode::DryRun, &policy, actor)
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;
  Ok(report.into())
}

#[instrument(skip(ctx), level = "info")]
pub(super) async fn run_blob_gc(
  ctx: &Context<'_>,
  confirm: bool,
  grace_period_hours: Option<i32>,
  batch_size: Option<i32>,
) -> Result<AdminBlobGcReportType> {
  ensure_admin(ctx).await?;
  if !confirm {
    return Err(async_graphql::Error::new(
      "Destructive blob garbage collection requires explicit confirmation (confirm: true)",
    ));
  }
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  let service = state
    .blob_gc_service()
    .ok_or_else(|| async_graphql::Error::new("Blob garbage collection service is not configured"))?;
  let base_policy = state
    .effective_config()
    .await
    .storage_gc_policy()
    .map_err(async_graphql::Error::new)?;
  let policy = apply_policy_overrides(base_policy, grace_period_hours, batch_size)?;
  let actor = resolve_audit_actor(ctx).await;

  let report = service
    .run(BlobGcMode::Execute, &policy, actor)
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;
  Ok(report.into())
}
