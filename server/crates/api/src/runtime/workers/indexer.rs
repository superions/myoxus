// SPDX-License-Identifier: AGPL-3.0-or-later
//! Search indexer queue `JobHandler`.

use std::sync::Arc;

use myoxus_application::search::SearchIndexerService;

/// Indexer queue handler.
///
/// Routes `"indexer.indexDoc"`, `"indexer.deleteDoc"`, `"indexer.indexWorkspace"`,
/// `"indexer.deleteWorkspace"`, and `"indexer.autoIndexWorkspaces"` jobs to
/// `SearchIndexerService.process_payload()`.
pub struct IndexerQueueHandler {
  pub search_indexer: Arc<SearchIndexerService>,
}

#[async_trait::async_trait]
impl myoxus_worker::JobHandler for IndexerQueueHandler {
  fn queue_name(&self) -> &str {
    "indexer"
  }

  async fn process(&self, job: &myoxus_worker::Job) -> Result<Option<serde_json::Value>, myoxus_worker::JobError> {
    use myoxus_application::search::SearchIndexJobPayload;
    use myoxus_worker::JobError;

    let job_name = job.name.as_str();
    tracing::info!(job_id = %job.id, job_name, queue = "indexer", "processing indexer job");

    let payload: SearchIndexJobPayload = match job_name {
      "indexer.indexDoc" => {
        let workspace_id: uuid::Uuid = job.data["workspaceId"]
          .as_str()
          .ok_or_else(|| JobError::Permanent("indexer.indexDoc missing workspaceId".to_string()))
          .and_then(|s| {
            s.parse()
              .map_err(|_| JobError::Permanent(format!("invalid workspaceId: {s}")))
          })?;
        let doc_id: uuid::Uuid = job.data["docId"]
          .as_str()
          .ok_or_else(|| JobError::Permanent("indexer.indexDoc missing docId".to_string()))
          .and_then(|s| {
            s.parse()
              .map_err(|_| JobError::Permanent(format!("invalid docId: {s}")))
          })?;
        let kind = job.data["kind"].as_str().unwrap_or("snapshot");
        match kind {
          "snapshot" => SearchIndexJobPayload::Snapshot {
            workspace_id,
            doc_id,
            title: job.data["title"].as_str().unwrap_or("").to_string(),
            plain_text: job.data["plainText"].as_str().unwrap_or("").to_string(),
          },
          "delta" => SearchIndexJobPayload::Delta {
            workspace_id,
            doc_id,
            title: job.data["title"].as_str().map(str::to_string),
            append_plain_text: job.data["appendPlainText"].as_str().map(str::to_string),
            replace_plain_text: job.data["replacePlainText"].as_str().map(str::to_string),
          },
          "deferred" => SearchIndexJobPayload::DeferredSnapshot { workspace_id, doc_id },
          _ => SearchIndexJobPayload::DeferredSnapshot { workspace_id, doc_id },
        }
      }
      "indexer.autoIndexWorkspaces" => {
        // The recurring no-run-id job drains one bounded blob-usage batch and
        // reconciles up to one bounded batch of stale `search_content` rows.
        // Only jobs enqueued by start_full_reindex() / start_incremental_reindex()
        // carry a valid runId referencing an existing reindex_runs row.
        let run_id = match job.data["runId"].as_str().and_then(|s| s.parse::<uuid::Uuid>().ok()) {
          Some(id) => id,
          None => {
            self
              .search_indexer
              .refresh_pending_blob_usage()
              .await
              .map_err(|error| JobError::Retryable(error.to_string()))?;
            if !job.data["blobUsageOnly"].as_bool().unwrap_or(false) {
              let reconciliation_batch_size = job.data["reconcileBatchSize"].as_i64().unwrap_or(200);
              self
                .search_indexer
                .reconcile_stale_search_content(reconciliation_batch_size)
                .await
                .map_err(|error| JobError::Retryable(error.to_string()))?;
            }
            return Ok(None);
          }
        };
        let batch_size = job.data["batchSize"].as_i64().unwrap_or(50);
        SearchIndexJobPayload::Reindex { run_id, batch_size }
      }
      "indexer.deleteDoc" => {
        let workspace_id: uuid::Uuid = job.data["workspaceId"]
          .as_str()
          .ok_or_else(|| JobError::Permanent("indexer.deleteDoc missing workspaceId".to_string()))
          .and_then(|s| {
            s.parse()
              .map_err(|_| JobError::Permanent(format!("invalid workspaceId: {s}")))
          })?;
        let doc_id: uuid::Uuid = job.data["docId"]
          .as_str()
          .ok_or_else(|| JobError::Permanent("indexer.deleteDoc missing docId".to_string()))
          .and_then(|s| {
            s.parse()
              .map_err(|_| JobError::Permanent(format!("invalid docId: {s}")))
          })?;
        if job.data["onlyIfInactive"].as_bool().unwrap_or(false) {
          SearchIndexJobPayload::DeleteDocIfInactive { workspace_id, doc_id }
        } else {
          SearchIndexJobPayload::DeleteDoc { workspace_id, doc_id }
        }
      }
      "indexer.indexWorkspace" => {
        let workspace_id: uuid::Uuid = job.data["workspaceId"]
          .as_str()
          .ok_or_else(|| JobError::Permanent("indexer.indexWorkspace missing workspaceId".to_string()))
          .and_then(|s| {
            s.parse()
              .map_err(|_| JobError::Permanent(format!("invalid workspaceId: {s}")))
          })?;
        SearchIndexJobPayload::IndexWorkspace { workspace_id }
      }
      "indexer.deleteWorkspace" => {
        let workspace_id: uuid::Uuid = job.data["workspaceId"]
          .as_str()
          .ok_or_else(|| JobError::Permanent("indexer.deleteWorkspace missing workspaceId".to_string()))
          .and_then(|s| {
            s.parse()
              .map_err(|_| JobError::Permanent(format!("invalid workspaceId: {s}")))
          })?;
        SearchIndexJobPayload::DeleteWorkspace { workspace_id }
      }
      _ => {
        tracing::warn!(job_id = %job.id, job_name, "unknown indexer job type, skipping");
        return Ok(None);
      }
    };

    self.search_indexer.process_payload(payload).await.map_err(|e| {
      tracing::error!(job_id = %job.id, job_name, error = %e, "indexer job failed");
      JobError::Retryable(e.to_string())
    })?;
    Ok(None)
  }
}
