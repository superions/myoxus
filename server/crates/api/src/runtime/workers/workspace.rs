// SPDX-License-Identifier: AGPL-3.0-or-later
//! Workspace background queue `JobHandler`.

use std::sync::Arc;

/// Workspace queue handler.
///
/// Handles:
/// - `"workspace.cleanupBlobs"` — delete blob files from storage for a deleted workspace.
///   Payload: `{ "workspaceId": "...", "blobKeys": ["key1", "key2", ...] }`
///   AdminRoot snapshots keys before permanent SQL deletion and enqueues this job
///   afterward. Every retained Workspace row protects its bytes from older jobs.
pub struct WorkspaceQueueHandler {
  pub blob_storage: Arc<dyn myoxus_application::ports::BlobStoragePort>,
  pub blob_maintenance: Arc<myoxus_infrastructure::blob::SqlxBlobStore>,
}

#[async_trait::async_trait]
impl myoxus_worker::JobHandler for WorkspaceQueueHandler {
  fn queue_name(&self) -> &str {
    "workspace"
  }

  async fn process(&self, job: &myoxus_worker::Job) -> Result<Option<serde_json::Value>, myoxus_worker::JobError> {
    use myoxus_worker::JobError;
    let job_name = job.name.as_str();
    tracing::info!(job_id = %job.id, job_name, queue = "workspace", "processing workspace job");

    match job_name {
      "workspace.cleanupBlobs" => {
        // P100-SRV-A: Delete OpenDAL blob files for a workspace that was cascade-deleted.
        let workspace_id = job.data["workspaceId"]
          .as_str()
          .ok_or_else(|| JobError::Permanent("workspace.cleanupBlobs missing workspaceId".to_string()))?;
        let blob_keys = job.data["blobKeys"]
          .as_array()
          .ok_or_else(|| JobError::Permanent("workspace.cleanupBlobs missing blobKeys array".to_string()))?;
        let id = uuid::Uuid::parse_str(workspace_id)
          .map_err(|_| JobError::Permanent("workspace.cleanupBlobs invalid workspaceId".into()))?;
        // Old soft-delete callers could enqueue this purge job. Any retained
        // Workspace record protects its bytes, including trash and archives.
        if self
          .blob_maintenance
          .workspace_record_exists(id)
          .await
          .map_err(|_| JobError::Retryable("workspace.cleanupBlobs purge check unavailable".into()))?
        {
          tracing::info!(workspace_id, "retained Workspace protects blobs from purge job");
          return Ok(Some(serde_json::json!({"skipped":true,"deleted":0})));
        }

        let total = blob_keys.len();
        let mut deleted = 0usize;
        let mut failed = 0usize;

        for key_val in blob_keys {
          let Some(key) = key_val.as_str() else { continue };
          // Registry keys are Workspace-relative, as in BlobService's normal
          // read/write/delete paths; the storage adapter requires the prefix.
          let storage_key = myoxus_application::ports::blob::BlobKey::parse(key)
            .map_err(|_| JobError::Permanent("workspace.cleanupBlobs invalid relative blob key".into()))?
            .storage_key(id);
          match self.blob_storage.delete_blob(&storage_key).await {
            Ok(()) => {
              deleted += 1;
              tracing::trace!(workspace_id, key, "deleted blob file for removed workspace");
            }
            Err(e) => {
              failed += 1;
              tracing::warn!(workspace_id, key, error = %e, "failed to delete blob file for removed workspace");
            }
          }
        }

        tracing::info!(workspace_id, total, deleted, failed, "workspace.cleanupBlobs completed");
        if failed > 0 {
          // Partial failure: retryable so the job can be reattempted for the orphaned files.
          // However since we don't track which keys succeeded, the full list will be retried.
          // delete_blob is idempotent (silently succeeds for missing objects), so this is safe.
          return Err(JobError::Retryable(format!(
            "workspace.cleanupBlobs: {failed}/{total} blob deletions failed, will retry"
          )));
        }

        Ok(Some(
          serde_json::json!({ "deleted": deleted, "failed": failed, "total": total }),
        ))
      }
      _ => {
        tracing::warn!(job_id = %job.id, job_name, "unknown workspace job type, skipping");
        Ok(None)
      }
    }
  }
}
