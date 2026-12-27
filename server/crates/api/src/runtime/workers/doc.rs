// SPDX-License-Identifier: AGPL-3.0-or-later
//! Document maintenance queue `JobHandler`.

use std::sync::Arc;

use myoxus_application::doc::DocService;

/// Doc queue handler.
///
/// Handles:
/// - `"doc.mergePendingDocUpdates"` — merges pending updates into a snapshot
/// - `"doc.recordPendingDocUpdatesCount"` — logs pending update counts for monitoring
/// - `"doc.findEmptySummaryDocs"` — finds docs without titles and enqueues fix jobs
/// - `"doc.autoFixedDocSummary"` — attempts to fill in a missing doc title
/// - `"doc.reconcileWorkspaceOverviews"` — reconciles folder overviews after Organizer CRDT updates
pub struct DocQueueHandler {
  pub pool: sqlx::PgPool,
  pub doc_service: Arc<DocService>,
  pub queue: myoxus_worker::RedisQueue,
  pub edit_capture_service: myoxus_application::document_version::DocumentEditCaptureService,
  pub config: Arc<crate::config::AppConfig>,
  pub config_overrides: Arc<tokio::sync::RwLock<crate::config_reload::ConfigOverrides>>,
}

#[async_trait::async_trait]
impl myoxus_worker::JobHandler for DocQueueHandler {
  fn queue_name(&self) -> &str {
    "doc"
  }

  async fn process(&self, job: &myoxus_worker::Job) -> Result<Option<serde_json::Value>, myoxus_worker::JobError> {
    use myoxus_worker::JobError;
    let job_name = job.name.as_str();
    tracing::info!(job_id = %job.id, job_name, queue = "doc", "processing doc job");

    match job_name {
      "doc.mergePendingDocUpdates" => {
        let workspace_id: uuid::Uuid = job.data["workspaceId"]
          .as_str()
          .ok_or_else(|| JobError::Permanent("doc.mergePendingDocUpdates missing workspaceId".to_string()))
          .and_then(|s| {
            s.parse()
              .map_err(|_| JobError::Permanent(format!("invalid workspaceId: {s}")))
          })?;
        let doc_id: uuid::Uuid = job.data["docId"]
          .as_str()
          .ok_or_else(|| JobError::Permanent("doc.mergePendingDocUpdates missing docId".to_string()))
          .and_then(|s| {
            s.parse()
              .map_err(|_| JobError::Permanent(format!("invalid docId: {s}")))
          })?;

        let merged = self
          .doc_service
          .merge_pending_updates(workspace_id, doc_id, 1)
          .await
          .map_err(|e| {
            tracing::error!(job_id = %job.id, %doc_id, error = %e, "merge_pending_updates failed");
            JobError::Retryable(e.to_string())
          })?;

        tracing::info!(job_id = %job.id, %doc_id, merged_count = merged, "doc pending updates merged");
        Ok(Some(serde_json::json!({ "merged": merged })))
      }

      "doc.recordPendingDocUpdatesCount" => {
        let count = self.doc_service.count_all_pending_updates().await.map_err(|e| {
          tracing::warn!(job_id = %job.id, error = %e, "count_all_pending_updates failed");
          JobError::Retryable(e.to_string())
        })?;
        tracing::info!(job_id = %job.id, pending_doc_updates = count, "recorded pending doc updates count");
        Ok(Some(serde_json::json!({ "pendingDocUpdates": count })))
      }

      "doc.captureDueDocumentHistory" => {
        let overrides = self.config_overrides.read().await;
        let global = myoxus_application::document_version::GlobalEditCaptureSettings {
          enabled: overrides
            .overrides
            .get("doc.history.enabled")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(self.config.doc.history.enabled),
          interval_ms: overrides
            .overrides
            .get("doc.history.interval")
            .and_then(serde_json::Value::as_i64)
            .unwrap_or_else(|| i64::try_from(self.config.doc.history.interval).unwrap_or(i64::MAX)),
          ..Default::default()
        };
        drop(overrides);
        let summary = tokio::time::timeout(
          std::time::Duration::from_secs(20),
          self
            .edit_capture_service
            .run_once(&global, chrono::Utc::now(), 200, 100),
        )
        .await
        .map_err(|_| JobError::Retryable("captureDueDocumentHistory timed out".to_string()))?
        .map_err(|error| JobError::Retryable(format!("captureDueDocumentHistory: {error}")))?;
        Ok(Some(
          serde_json::to_value(summary).unwrap_or_else(|_| serde_json::json!({})),
        ))
      }

      "doc.findEmptySummaryDocs" => {
        // The repository returns only ordinary documents with pending updates.
        // Root/system docs do not own visible titles, and a titleless document
        // without new updates must not be queued forever.
        let candidates = self
          .doc_service
          .find_title_backfill_candidates(100)
          .await
          .map_err(|e| {
            tracing::error!(job_id = %job.id, error = %e, "findEmptySummaryDocs lookup failed");
            JobError::Retryable(e.to_string())
          })?;

        let found = candidates.len();
        for candidate in candidates {
          let workspace_id = candidate.workspace_id;
          let doc_id = candidate.doc_id;
          let opts = myoxus_worker::JobOptions::default();
          if let Err(e) = self
            .queue
            .enqueue(
              "doc",
              "doc.autoFixedDocSummary",
              serde_json::json!({ "workspaceId": workspace_id.to_string(), "docId": doc_id.to_string() }),
              opts,
            )
            .await
          {
            tracing::warn!(job_id = %job.id, %doc_id, error = %e, "failed to enqueue doc.autoFixedDocSummary");
          }
        }

        tracing::info!(job_id = %job.id, found, "findEmptySummaryDocs: enqueued fix jobs");
        Ok(Some(serde_json::json!({ "found": found })))
      }

      "doc.autoFixedDocSummary" => {
        let workspace_id: uuid::Uuid = job.data["workspaceId"]
          .as_str()
          .ok_or_else(|| JobError::Permanent("doc.autoFixedDocSummary missing workspaceId".to_string()))
          .and_then(|s| {
            s.parse()
              .map_err(|_| JobError::Permanent(format!("invalid workspaceId: {s}")))
          })?;
        let doc_id: uuid::Uuid = job.data["docId"]
          .as_str()
          .ok_or_else(|| JobError::Permanent("doc.autoFixedDocSummary missing docId".to_string()))
          .and_then(|s| {
            s.parse()
              .map_err(|_| JobError::Permanent(format!("invalid docId: {s}")))
          })?;

        let meta = self
          .doc_service
          .get_metadata(doc_id)
          .await
          .map_err(|e| JobError::Retryable(e.to_string()))?;

        if let Some(doc) = meta {
          if doc.title.is_empty() {
            // `save_snapshot` extracts the title from the merged Yjs state in
            // the same transaction. It also consumes the selected pending
            // updates, so an intrinsically untitled document will not be
            // selected again until it receives new content.
            let merged = self.doc_service.merge_pending_updates(workspace_id, doc_id, 1)
              .await
              .map_err(|e| {
                tracing::warn!(job_id = %job.id, %doc_id, error = %e, "autoFixedDocSummary: merge_pending_updates failed");
                JobError::Retryable(e.to_string())
              })?;
            tracing::info!(job_id = %job.id, %doc_id, merged, "autoFixedDocSummary: merged pending updates for title fix");
          } else {
            tracing::debug!(job_id = %job.id, %doc_id, "autoFixedDocSummary: doc already has title, skipping");
          }
        } else {
          tracing::debug!(job_id = %job.id, %doc_id, "autoFixedDocSummary: doc not found, skipping");
        }
        Ok(None)
      }

      "doc.reconcileWorkspaceOverviews" => {
        let workspace_id: uuid::Uuid = job.data["workspaceId"]
          .as_str()
          .ok_or_else(|| JobError::Permanent("doc.reconcileWorkspaceOverviews missing workspaceId".to_string()))
          .and_then(|s| {
            s.parse()
              .map_err(|_| JobError::Permanent(format!("invalid workspaceId: {s}")))
          })?;
        let reconciler = myoxus_application::workspace_overview::OverviewReconcilerService::new(Arc::new(
          myoxus_infrastructure::workspace_overview::SqlxWorkspaceOverviewStore::new(self.pool.clone()),
        ));
        let report = reconciler
          .reconcile_workspace(workspace_id)
          .await
          .map_err(|error| JobError::Retryable(format!("reconcileWorkspaceOverviews: {error}")))?;
        Ok(Some(serde_json::json!({
          "workspaceId": workspace_id.to_string(),
          "softDeleted": report.soft_deleted_count,
          "restored": report.restored_count,
          "cleanedFolderSettings": report.cleaned_folder_settings_count,
          "organizerProjected": report.organizer_projected,
          "rootProjected": report.root_projected,
        })))
      }

      _ => {
        tracing::warn!(job_id = %job.id, job_name, "unknown doc job type, skipping");
        Ok(None)
      }
    }
  }
}
