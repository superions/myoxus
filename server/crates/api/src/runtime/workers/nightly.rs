// SPDX-License-Identifier: AGPL-3.0-or-later
//! Nightly retention, cleanup, and maintenance queue `JobHandler`.

use std::sync::Arc;

use myoxus_application::copilot::CopilotService;
use myoxus_application::doc::DocService;
use myoxus_application::ports::RedisPort;

/// Nightly cleanup queue handler.
///
/// Job names use BullMQ format: `"nightly.cleanExpiredUserSessions"`, etc.
/// Retention periods come from canonical live configuration (`cleanup.*`,
/// with Git-Sync SQL history owned by `git_sync.retention_days`).
pub struct NightlyQueueHandler {
  pub pool: sqlx::PgPool,
  pub config: Arc<crate::config::AppConfig>,
  pub config_overrides: Arc<tokio::sync::RwLock<crate::config_reload::ConfigOverrides>>,
  pub blob_storage: Arc<dyn myoxus_application::ports::BlobStoragePort>,
  pub doc_service: Arc<DocService>,
  pub document_version_repo: Arc<dyn myoxus_domain::repositories::DocumentVersionRepository>,
  pub document_version_settings_repo: Arc<dyn myoxus_domain::repositories::DocumentVersioningSettingsRepository>,
  pub audit_recorder: myoxus_application::audit::AuditRecorder,
  pub workspace_import_service: Arc<myoxus_application::workspace_import::WorkspaceImportService>,
  pub pdf_export_cleanup: Arc<myoxus_application::pdf_export::cleanup::PdfExportCleanupService>,
  pub retention: myoxus_application::maintenance::RetentionService,
  pub blob_maintenance: Arc<myoxus_infrastructure::blob::SqlxBlobStore>,
  pub copilot_service: Arc<CopilotService>,
  pub git_sync_locks: crate::git_sync_engine::locking::ProfileLocks,
  pub git_sync_lock_redis: Arc<dyn RedisPort>,
}

impl NightlyQueueHandler {
  pub async fn retention_value(&self, path: &str) -> i64 {
    let fallback = match path {
      "cleanup.history_retention_days" => self.config.cleanup.history_retention_days,
      "cleanup.notification_retention_days" => self.config.cleanup.notification_retention_days,
      "cleanup.pending_blob_retention_hours" => self.config.cleanup.pending_blob_retention_hours,
      "cleanup.outbox_retention_days" => self.config.cleanup.outbox_retention_days,
      _ => unreachable!("nightly retention paths are statically owned"),
    };
    self
      .config_overrides
      .read()
      .await
      .overrides
      .get(path)
      .and_then(serde_json::Value::as_i64)
      .unwrap_or(fallback)
  }
}

#[async_trait::async_trait]
impl myoxus_worker::JobHandler for NightlyQueueHandler {
  fn queue_name(&self) -> &str {
    "nightly"
  }

  async fn process(&self, job: &myoxus_worker::Job) -> Result<Option<serde_json::Value>, myoxus_worker::JobError> {
    use myoxus_worker::JobError;
    let job_name = job.name.as_str();
    tracing::info!(job_id = %job.id, job_name, queue = "nightly", "processing nightly cleanup job");
    match job_name {
      "nightly.cleanExpiredUserSessions" => {
        let sessions = self
          .retention
          .clean_expired_sessions()
          .await
          .map_err(|error| JobError::Retryable(format!("cleanExpiredUserSessions: {error}")))?;
        let mcp_oauth = self
          .retention
          .clean_expired_mcp_oauth()
          .await
          .map_err(|error| JobError::Retryable(format!("cleanExpiredMcpOAuth: {error}")))?;
        Ok(Some(serde_json::json!({
          "rows_affected": sessions + mcp_oauth,
          "sessions": sessions,
          "mcpOAuth": mcp_oauth,
        })))
      }
      "nightly.cleanExpiredHistories" => {
        // FIXED: targets doc_histories (point-in-time backups), NOT doc_snapshots (primary content).
        // doc_snapshots must NEVER be deleted by a cleanup job.
        let days = self.retention_value("cleanup.history_retention_days").await;
        let total = self
          .retention
          .clean_document_histories(days)
          .await
          .map_err(|error| JobError::Retryable(format!("cleanExpiredHistories: {error}")))?;
        Ok(Some(
          serde_json::json!({ "rows_affected": total, "retentionDays": days }),
        ))
      }
      "nightly.cleanExpiredNotifications" => {
        let days = self.retention_value("cleanup.notification_retention_days").await;
        let total = self
          .retention
          .clean_notifications(days)
          .await
          .map_err(|error| JobError::Retryable(format!("cleanExpiredNotifications: {error}")))?;
        Ok(Some(
          serde_json::json!({ "rows_affected": total, "retentionDays": days }),
        ))
      }
      "nightly.cleanExpiredPendingBlobs" => {
        let hours = self.retention_value("cleanup.pending_blob_retention_hours").await;
        let total = self
          .retention
          .clean_pending_blobs(hours)
          .await
          .map_err(|error| JobError::Retryable(format!("cleanExpiredPendingBlobs: {error}")))?;
        Ok(Some(
          serde_json::json!({ "rows_affected": total, "retentionHours": hours }),
        ))
      }
      "nightly.cleanProcessedOutboxEvents" => {
        let days = self.retention_value("cleanup.outbox_retention_days").await;
        let total = self
          .retention
          .clean_processed_outbox_events(days)
          .await
          .map_err(|error| JobError::Retryable(format!("cleanProcessedOutboxEvents: {error}")))?;
        let occurrences = self
          .retention
          .clean_registered_occurrences()
          .await
          .map_err(|error| JobError::Retryable(format!("cleanRegisteredOccurrences: {error}")))?;
        Ok(Some(
          serde_json::json!({ "rows_affected": total + occurrences, "outbox": total, "registeredOccurrences": occurrences, "retentionDays": days }),
        ))
      }
      "nightly.cleanMergedDocUpdates" => {
        // NIGHTLY-ROB-03: Uses a transaction to prevent race with concurrent snapshot merges.
        // NIGHTLY-ROB-04: Batched to avoid long locks.
        // Selects candidate IDs first (with a snapshot-consistent read), then deletes by ID.
        let total = self
          .retention
          .clean_merged_document_updates()
          .await
          .map_err(|error| JobError::Retryable(format!("cleanMergedDocUpdates: {error}")))?;
        Ok(Some(serde_json::json!({ "rows_affected": total })))
      }
      "nightly.cleanStaleGitSyncRepos" => {
        let effective = crate::config_reload::EffectiveConfig::new(
          self.config.clone(),
          Arc::new(self.config_overrides.read().await.clone()),
        );
        let retention_days = effective.git_sync_retention_days().map_err(JobError::Permanent)?;
        let maintenance = crate::git_sync_engine::maintenance::GitSyncMaintenance::new(
          myoxus_infrastructure::git_sync::SqlxGitSyncStore::new(self.pool.clone()),
          std::path::PathBuf::from(&self.config.git_sync.repo_base_dir),
          self.git_sync_locks.clone(),
          self.git_sync_lock_redis.clone(),
          self.config.git_sync.lock_ttl_seconds,
        );
        let report = maintenance
          .cleanup_with_retention(retention_days)
          .await
          .map_err(|error| {
            tracing::error!(%error, "cleanStaleGitSyncRepos failed closed and preserved unverified paths");
            JobError::Retryable(format!("cleanStaleGitSyncRepos: {error}"))
          })?;
        tracing::info!(
          cleaned_canonical_mirrors = report.cleaned_canonical_mirrors,
          cleaned_staging = report.cleaned_staging,
          retained_existing_mirrors = report.retained_existing_mirrors,
          retained_current_staging = report.retained_current_staging,
          retained_unfinished_staging = report.retained_unfinished_staging,
          retained_busy_candidates = report.retained_busy_candidates,
          retained_unknown_entries = report.retained_unknown_entries,
          sql_deleted_rows = report.sql_history.deleted.values().sum::<u64>(),
          sql_protected_profiles = report.sql_history.protected_profiles,
          sql_busy_profiles = report.sql_history.busy_profiles,
          sql_budget_exhausted = report.sql_history.budget_exhausted,
          "conservative Git-Sync maintenance completed"
        );
        Ok(Some(serde_json::json!({
          "retentionDays": retention_days,
          "sqlHistory": report.sql_history,
          "cleaned": report.cleaned_canonical_mirrors,
          "cleanedStaging": report.cleaned_staging,
          "retainedExistingMirrors": report.retained_existing_mirrors,
          "retainedCurrentStaging": report.retained_current_staging,
          "retainedUnfinishedStaging": report.retained_unfinished_staging,
          "retainedBusyCandidates": report.retained_busy_candidates,
          "retainedUnknownEntries": report.retained_unknown_entries,
        })))
      }
      "nightly.cleanOrphanedSessionLinks" => {
        let total = self
          .retention
          .clean_orphaned_session_links()
          .await
          .map_err(|error| JobError::Retryable(format!("cleanOrphanedSessionLinks: {error}")))?;
        Ok(Some(serde_json::json!({ "rows_affected": total })))
      }
      "nightly.cleanOrphanedBlobs" => {
        // Orphans have no Workspace record; a soft-deletion timestamp never
        // authorizes purging bytes needed by administrative recovery.
        let grace_hours = 24;

        // Find old registry rows whose Workspace record is absent.
        let cleanup = self
          .blob_maintenance
          .clean_orphaned_workspace_blobs(grace_hours, 500, 10_000)
          .await
          .map_err(|error| JobError::Retryable(format!("cleanOrphanedBlobs: {error}")))?;

        let workspace_count = cleanup.workspaces.len();
        let total_blob_count: i64 = cleanup.workspaces.iter().map(|(_, count)| count).sum();

        if workspace_count == 0 {
          tracing::info!(grace_hours, "cleanOrphanedBlobs: no orphaned blobs found");
          return Ok(Some(serde_json::json!({
            "orphanedWorkspaces": 0,
            "orphanedBlobRows": 0,
            "graceHours": grace_hours,
          })));
        }

        tracing::warn!(
          workspace_count,
          total_blob_count,
          grace_hours,
          "cleanOrphanedBlobs: found old blob rows without Workspace records"
        );

        // Step 2: Log per-workspace details so operators can investigate.
        for (ws_id, blob_count) in &cleanup.workspaces {
          tracing::warn!(
            workspace_id = %ws_id,
            blob_count,
            "cleanOrphanedBlobs: absent Workspace has orphaned blob rows"
          );
        }

        // Step 3: Collect blob keys for the affected workspaces (cap at 10 000 to
        // avoid unbounded memory use).
        tracing::info!(
          orphan_key_count = cleanup.orphan_key_count,
          "cleanOrphanedBlobs: collected orphaned blob keys for cleanup"
        );

        // Step 4: Delete the orphaned blob rows from the DB.  Storage file removal
        // is best-effort — if the files are already gone (happy path) this is a no-op;
        // if they are not, they will be collected by storage-level lifecycle rules or
        // a future storage-scanning job.
        let deleted_rows = cleanup.deleted_rows;

        tracing::info!(
          workspace_count,
          deleted_rows,
          grace_hours,
          "cleanOrphanedBlobs: orphaned blob rows removed"
        );

        Ok(Some(serde_json::json!({
          "orphanedWorkspaces": workspace_count,
          "orphanedBlobRows": total_blob_count,
          "deletedRows": deleted_rows,
          "graceHours": grace_hours,
        })))
      }
      "nightly.cleanStaleMultipartUploads" => {
        // MED-11: Find blobs with non-null upload_id created > 24h ago.
        // These are abandoned multipart uploads where the client disconnected
        // before completing or aborting. We clear the upload_id and set status
        // to 'failed'. The actual storage-backend abort (freeing S3 parts) is
        // best-effort — if the backend has lifecycle rules, they will also clean up.
        let hours = 24;
        let count = self
          .blob_maintenance
          .clean_stale_multipart_uploads(hours, 1000)
          .await
          .map_err(|error| JobError::Retryable(format!("clean stale multipart uploads: {error}")))?;
        tracing::info!(
          cleaned = count,
          retention_hours = hours,
          "stale multipart upload cleanup completed"
        );
        Ok(Some(serde_json::json!({ "cleaned": count, "retentionHours": hours })))
      }
      "nightly.reconcileStorageStats" => {
        // BF-SRV-02e: Recalculate workspace storage stats from source tables
        // and write a daily snapshot for trend charts.
        let today = chrono::Utc::now().date_naive();
        let reconciled = self
          .blob_maintenance
          .reconcile_workspace_storage_stats(today)
          .await
          .map_err(|error| JobError::Retryable(format!("reconcile storage stats: {error}")))?;

        tracing::info!(reconciled, "reconciled workspace storage stats");
        Ok(Some(serde_json::json!({ "reconciled": reconciled })))
      }
      "nightly.cleanOrphanedCopilotBlobs" => {
        // P100-SRV-H-09c: Delete copilot blobs (blob_key values stored in
        // copilot_messages JSONB) that are not referenced by any active
        // copilot session.  Copilot messages are CASCADE-deleted when their
        // session is deleted, but the actual blob files in storage remain.
        //
        // Strategy:
        //  1. Extract all blob_key strings from active copilot_messages.
        //  2. Extract all blob_key strings from orphaned messages (sessions
        //     that no longer exist — possible if CASCADE failed or if
        //     message rows were inserted without a valid session).
        //     In practice these should be rare; this job catches the edge case.
        //  3. Delete storage objects for orphaned keys (best-effort).
        //  4. Log the count of deleted blobs.
        //
        // Note: copilot blobs are stored directly in blob storage under the
        // configured storage_prefix (default "copilot/"); they are NOT tracked
        // in the `blobs` DB table, so this job operates on JSONB extraction.

        let storage_prefix = self.config.copilot.storage_prefix.trim_end_matches('/').to_string();

        // Step 1: Collect all blob_key values from active sessions.
        // A session is "active" if a corresponding row exists in copilot_sessions.
        // We extract the blobKey field from within the __attachmentRefs JSON array
        // embedded in each message's content JSONB.
        let active_keys = self
          .copilot_service
          .active_attachment_blob_keys()
          .await
          .map_err(|error| JobError::Retryable(format!("cleanOrphanedCopilotBlobs: {error}")))?;

        tracing::debug!(
          active_count = active_keys.len(),
          "cleanOrphanedCopilotBlobs: collected active blob keys"
        );

        // Step 2: Collect blob_key values from messages whose session no longer
        // exists.  Normally CASCADE prevents these, but we guard against it.
        let orphaned_keys = self
          .copilot_service
          .orphaned_attachment_blob_keys()
          .await
          .map_err(|error| JobError::Retryable(format!("cleanOrphanedCopilotBlobs: {error}")))?;

        if orphaned_keys.is_empty() {
          tracing::info!(
            active_blob_count = active_keys.len(),
            storage_prefix,
            "cleanOrphanedCopilotBlobs: no orphaned copilot blobs found"
          );
          return Ok(Some(serde_json::json!({
            "deletedBlobs": 0,
            "activeBlobCount": active_keys.len(),
          })));
        }

        tracing::warn!(
          orphaned_count = orphaned_keys.len(),
          "cleanOrphanedCopilotBlobs: found orphaned copilot blob keys — deleting from storage"
        );

        // Step 3: Delete orphaned blobs from storage (best-effort).
        let mut deleted = 0usize;
        let mut errors = 0usize;
        for key in &orphaned_keys {
          let storage_key = if key.starts_with(&storage_prefix) {
            key.clone()
          } else {
            format!("{storage_prefix}/{key}")
          };
          match self.blob_storage.delete_blob(&storage_key).await {
            Ok(_) => {
              deleted += 1;
              tracing::trace!(key = %storage_key, "cleanOrphanedCopilotBlobs: deleted blob");
            }
            Err(e) => {
              errors += 1;
              tracing::warn!(key = %storage_key, error = %e, "cleanOrphanedCopilotBlobs: failed to delete blob (non-fatal)");
            }
          }
        }

        tracing::info!(
          deleted,
          errors,
          orphaned_count = orphaned_keys.len(),
          "cleanOrphanedCopilotBlobs: cleanup complete"
        );

        Ok(Some(serde_json::json!({
          "deletedBlobs": deleted,
          "deleteErrors": errors,
          "orphanedCount": orphaned_keys.len(),
          "activeBlobCount": active_keys.len(),
        })))
      }
      "nightly.cleanExpiredPdfExportJobs" => {
        // #314: Purge expired PDF export job rows and their output blobs.
        // Implementation lives in `crate::pdf_export_cleanup` so it can be
        // unit-tested without the BullMQ runtime.
        let report = crate::pdf_export_cleanup::clean_expired_pdf_export_jobs(&self.pdf_export_cleanup)
          .await
          .map_err(|e| JobError::Retryable(format!("cleanExpiredPdfExportJobs: {e}")))?;
        Ok(Some(serde_json::json!({
          "expiredJobs": report.expired_jobs,
          "deletedJobs": report.deleted_jobs,
          "deletedBlobs": report.deleted_blobs,
          "deletedBlobRows": report.deleted_blob_rows,
          "deleteErrors": report.delete_errors,
        })))
      }
      "nightly.documentVersionDaily" => {
        let service = myoxus_application::document_version::DocumentVersionAutoTriggerService::new(
          self.doc_service.clone(),
          self.document_version_repo.clone(),
          self.document_version_settings_repo.clone(),
        );
        let report = service
          .run_daily()
          .await
          .map_err(|e| JobError::Retryable(format!("documentVersionDaily: {e}")))?;
        Ok(Some(
          serde_json::to_value(report).unwrap_or_else(|_| serde_json::json!({})),
        ))
      }
      "nightly.documentVersionGc" => {
        let targets = self
          .document_version_settings_repo
          .list_retention_targets()
          .await
          .map_err(|e| JobError::Retryable(format!("documentVersionGc:listTargets: {e}")))?;
        let mut deleted_total = 0usize;
        let mut failed = 0usize;
        for target in &targets {
          match self
            .document_version_repo
            .gc_unpinned_older_than_count(target.doc_id, target.retention_count)
            .await
          {
            Ok(deleted) => {
              deleted_total += deleted.len();
              for version in deleted {
                self
                  .audit_recorder
                  .record(myoxus_domain::audit::AuditEvent::mutation(
                    "document_version.gc.delete",
                    myoxus_domain::audit::AuditCategory::DocumentVersion,
                    Some(myoxus_domain::audit::AuditTarget::entity(
                      "document_version",
                      version.id,
                      Some(version.label.clone()),
                    )),
                    myoxus_domain::audit::AuditActor::system(),
                    Some(serde_json::json!({
                      "docId": version.doc_id,
                      "workspaceId": version.workspace_id,
                      "docHistoryId": version.doc_history_id,
                      "label": version.label,
                      "retentionCount": target.retention_count,
                    })),
                    None,
                  ))
                  .await;
              }
            }
            Err(err) => {
              failed += 1;
              tracing::warn!(
                doc_id = %target.doc_id,
                workspace_id = %target.workspace_id,
                retention_count = target.retention_count,
                error = %err,
                "document version retention GC failed for target"
              );
            }
          }
        }
        tracing::info!(
          targets = targets.len(),
          deleted = deleted_total,
          failed,
          "document version retention GC finished"
        );
        Ok(Some(serde_json::json!({
          "targets": targets.len(),
          "deleted": deleted_total,
          "failed": failed,
        })))
      }
      "nightly.cleanExpiredWorkspaceImports" => {
        let purged = self
          .workspace_import_service
          .cleanup_retained_imports(250)
          .await
          .map_err(|_| JobError::Retryable("workspace import retention cleanup failed".to_string()))?;
        tracing::info!(purged, "workspace import retention cleanup completed");
        Ok(Some(serde_json::json!({ "imports_purged": purged })))
      }
      "nightly.scanOrganizerIntegrity" => {
        let overrides = self.config_overrides.read().await;
        let retention_days = overrides
          .overrides
          .get("cleanup.deleted_overview_retention_days")
          .and_then(serde_json::Value::as_i64)
          .unwrap_or(self.config.cleanup.deleted_overview_retention_days)
          .clamp(1, 3650);
        drop(overrides);
        let report = scan_organizer_integrity(&self.pool, (*self.doc_service).clone(), retention_days).await?;
        Ok(Some(report))
      }
      _ => {
        tracing::warn!(job_id = %job.id, job_name, "unknown nightly job type, skipping");
        Ok(None)
      }
    }
  }
}

/// Scan active workspace Organizers for duplicate resource links and other
/// structural inconsistencies.
///
/// Only unambiguous same-folder duplicates are auto-repaired (with revision
/// checking). Conflicting cross-folder placements and non-duplicate
/// inconsistencies are logged with diagnostic identifiers and never guessed.
pub async fn scan_organizer_integrity(
  pool: &sqlx::PgPool,
  doc_service: DocService,
  deleted_overview_retention_days: i64,
) -> Result<serde_json::Value, myoxus_worker::JobError> {
  use myoxus_application::organizer::{OrganizerDuplicateRepairSelection, OrganizerError, OrganizerService};
  use myoxus_application::workspace_overview::OverviewReconcilerService;
  use myoxus_infrastructure::workspace_overview::SqlxWorkspaceOverviewStore;
  use myoxus_worker::JobError;

  let organizer = OrganizerService::new(doc_service);
  let overview_reconciler = OverviewReconcilerService::new(Arc::new(SqlxWorkspaceOverviewStore::new(pool.clone())));
  let safe_selection = OrganizerDuplicateRepairSelection {
    safe_only: true,
    ..Default::default()
  };

  let mut cursor = uuid::Uuid::nil();
  let mut scanned_workspaces = 0usize;
  let mut inconsistent_workspaces = 0usize;
  let mut auto_repaired_workspaces = 0usize;
  let mut auto_removed_entries = 0usize;
  let mut conflicting_duplicate_groups = 0usize;
  let mut other_inconsistency_count = 0usize;
  let mut skipped_stale_revisions = 0usize;
  let mut failed_workspaces = 0usize;
  let mut overviews_soft_deleted = 0usize;
  let mut overviews_restored = 0usize;

  loop {
    let workspaces: Vec<uuid::Uuid> = sqlx::query_scalar(
      "SELECT d.workspace_id
       FROM docs d
       JOIN workspaces w ON w.id = d.workspace_id
       WHERE d.external_id = 'db$' || d.workspace_id::text || '$folders'
         AND d.deleted_at IS NULL
         AND w.deleted_at IS NULL
         AND w.lifecycle_state = 'active'
         AND d.workspace_id > $1
       ORDER BY d.workspace_id ASC
       LIMIT 100",
    )
    .bind(cursor)
    .fetch_all(pool)
    .await
    .map_err(|error| JobError::Retryable(format!("scanOrganizerIntegrity: {error}")))?;

    if workspaces.is_empty() {
      break;
    }

    for workspace_id in workspaces {
      cursor = workspace_id;
      let plan = match organizer.plan_duplicate_repair(workspace_id, &safe_selection).await {
        Ok(plan) => plan,
        Err(error) => {
          failed_workspaces += 1;
          tracing::warn!(
            %workspace_id,
            error_kind = error.diagnostic_kind(),
            entry_ids = ?error.affected_entry_ids(),
            diagnostic = %error.diagnostic_summary(workspace_id),
            "organizer.integrity_scan.workspace_failed"
          );
          continue;
        }
      };

      scanned_workspaces += 1;
      if !plan.groups.is_empty() || !plan.other_inconsistencies.is_empty() {
        inconsistent_workspaces += 1;
      }

      if plan.has_planned_removals() {
        match organizer.apply_duplicate_repair(&plan).await {
          Ok(sequence) => {
            auto_repaired_workspaces += 1;
            auto_removed_entries += plan.removed_entry_ids.len();
            tracing::info!(
              %workspace_id,
              removed_entries = ?plan.removed_entry_ids,
              ?sequence,
              "organizer.integrity_scan.same_folder_duplicates_repaired"
            );
          }
          Err(OrganizerError::StaleRevision { .. }) => {
            skipped_stale_revisions += 1;
            tracing::info!(
              %workspace_id,
              "organizer.integrity_scan.skipped_stale_revision"
            );
          }
          Err(error) => {
            failed_workspaces += 1;
            tracing::warn!(
              %workspace_id,
              error_kind = error.diagnostic_kind(),
              entry_ids = ?error.affected_entry_ids(),
              diagnostic = %error.diagnostic_summary(workspace_id),
              "organizer.integrity_scan.auto_repair_failed"
            );
          }
        }
      }

      for group in plan.conflicting_folder_groups() {
        conflicting_duplicate_groups += 1;
        let entry_ids = group
          .entries
          .iter()
          .map(|entry| entry.entry_id.as_str())
          .collect::<Vec<_>>();
        let parent_ids = group
          .entries
          .iter()
          .map(|entry| entry.parent_id.as_deref())
          .collect::<Vec<_>>();
        tracing::warn!(
          %workspace_id,
          error_kind = "duplicate_resource_conflict",
          link_type = group.link_type.as_str(),
          target_workspace_id = %group.target_workspace_id,
          target_id = %group.target_id,
          ?entry_ids,
          ?parent_ids,
          "organizer.integrity_scan.conflicting_duplicate_requires_manual_repair"
        );
      }

      for issue in &plan.other_inconsistencies {
        other_inconsistency_count += 1;
        tracing::warn!(
          %workspace_id,
          error_kind = issue.kind.as_str(),
          entry_ids = ?issue.entry_ids,
          parent_ids = ?issue.parent_ids,
          "organizer.integrity_scan.inconsistency_detected"
        );
      }

      match overview_reconciler.reconcile_workspace(workspace_id).await {
        Ok(report) => {
          overviews_soft_deleted += report.soft_deleted_count;
          overviews_restored += report.restored_count;
        }
        Err(error) => {
          tracing::warn!(
            %workspace_id,
            error = %error,
            "organizer.integrity_scan.overview_reconcile_failed"
          );
        }
      }
    }
  }

  let overviews_purged = match overview_reconciler
    .purge_expired_deleted_overviews(deleted_overview_retention_days, 500)
    .await
  {
    Ok(report) => report.purged_count,
    Err(error) => {
      tracing::warn!(error = %error, "organizer.integrity_scan.overview_purge_failed");
      0
    }
  };

  tracing::info!(
    scanned_workspaces,
    inconsistent_workspaces,
    auto_repaired_workspaces,
    auto_removed_entries,
    conflicting_duplicate_groups,
    other_inconsistency_count,
    skipped_stale_revisions,
    failed_workspaces,
    overviews_soft_deleted,
    overviews_restored,
    overviews_purged,
    "organizer integrity scan completed"
  );

  Ok(serde_json::json!({
    "scannedWorkspaces": scanned_workspaces,
    "inconsistentWorkspaces": inconsistent_workspaces,
    "autoRepairedWorkspaces": auto_repaired_workspaces,
    "autoRemovedEntries": auto_removed_entries,
    "conflictingDuplicateGroups": conflicting_duplicate_groups,
    "otherInconsistencies": other_inconsistency_count,
    "skippedStaleRevisions": skipped_stale_revisions,
    "failedWorkspaces": failed_workspaces,
    "overviewsSoftDeleted": overviews_soft_deleted,
    "overviewsRestored": overviews_restored,
    "overviewsPurged": overviews_purged,
  }))
}
