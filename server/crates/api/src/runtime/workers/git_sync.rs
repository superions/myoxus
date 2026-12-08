// SPDX-License-Identifier: AGPL-3.0-or-later
//! Git Sync background queue `JobHandler`.

use std::sync::Arc;

use super::super::git_sync_dispatcher::parse_git_sync_direction;

// ─── Git Sync Queue Handler ──────────────────────────────────────────────────

/// Worker handler for the `git-sync` queue.
///
/// Thin wrapper that delegates to `git_sync_engine::runner::run_sync` which
/// implements the full sync lifecycle in a structured, modular fashion.
pub struct GitSyncQueueHandler {
  pub pool: sqlx::PgPool,
  pub runner_config: crate::git_sync_engine::runner::RunnerConfig,
  pub locks: crate::git_sync_engine::locking::ProfileLocks,
  pub blob_storage: std::sync::Arc<dyn myoxus_application::ports::BlobStoragePort>,
  pub token_rotation: Arc<myoxus_application::git_sync::GitTokenRotationService>,
}

#[async_trait::async_trait]
impl myoxus_worker::JobHandler for GitSyncQueueHandler {
  fn queue_name(&self) -> &str {
    "git-sync"
  }

  async fn process(&self, job: &myoxus_worker::Job) -> Result<Option<serde_json::Value>, myoxus_worker::JobError> {
    use myoxus_worker::JobError;

    let job_name = job.name.as_str();
    tracing::info!(job_id = %job.id, job_name, queue = "git-sync", "processing git-sync job");

    match job_name {
      "git-sync.tokenRotation" => {
        let profile_id: uuid::Uuid = job.data["profileId"]
          .as_str()
          .ok_or_else(|| JobError::Permanent("missing token-rotation profileId".into()))
          .and_then(|value| {
            value
              .parse()
              .map_err(|_| JobError::Permanent("invalid token-rotation profileId".into()))
          })?;
        let attempt_id: uuid::Uuid = job.data["attemptId"]
          .as_str()
          .ok_or_else(|| JobError::Permanent("missing token-rotation attemptId".into()))
          .and_then(|value| {
            value
              .parse()
              .map_err(|_| JobError::Permanent("invalid token-rotation attemptId".into()))
          })?;
        let current = self
          .token_rotation
          .status(profile_id)
          .await
          .map_err(|error| JobError::Retryable(error.to_string()))?
          .ok_or_else(|| JobError::Permanent("token-rotation state not found".into()))?;
        if current.latest_attempt_id != Some(attempt_id) {
          // A steward move or a later attempt makes this delivery obsolete. It
          // must neither request another token nor mark the newer attempt lost.
          return Ok(Some(serde_json::to_value(current).map_err(|_| {
            JobError::Permanent("token-rotation status could not be serialized".into())
          })?));
        }
        if job.attempts_made > 0 {
          if current.state != myoxus_application::git_sync::GitTokenRotationState::Rotating {
            return Ok(Some(serde_json::to_value(current).map_err(|_| {
              JobError::Permanent("token-rotation status could not be serialized".into())
            })?));
          }
          let status = self
            .token_rotation
            .mark_process_loss(profile_id, attempt_id, chrono::Utc::now())
            .await
            .map_err(|error| JobError::Retryable(error.to_string()))?;
          return Ok(Some(serde_json::to_value(status).map_err(|_| {
            JobError::Permanent("token-rotation status could not be serialized".into())
          })?));
        }
        match self
          .token_rotation
          .execute_attempt(profile_id, attempt_id, chrono::Utc::now())
          .await
        {
          Ok(status) => Ok(Some(serde_json::to_value(status).map_err(|_| {
            JobError::Permanent("token-rotation status could not be serialized".into())
          })?)),
          Err(error) => match self.token_rotation.status(profile_id).await {
            Ok(Some(status)) if status.state != myoxus_application::git_sync::GitTokenRotationState::Rotating => {
              Ok(Some(serde_json::to_value(status).map_err(|_| {
                JobError::Permanent("token-rotation status could not be serialized".into())
              })?))
            }
            Ok(_) | Err(_) => Err(JobError::Retryable(error.to_string())),
          },
        }
      }
      "git-sync.syncRun" => {
        let profile_id: uuid::Uuid = job.data["profileId"]
          .as_str()
          .ok_or_else(|| JobError::Permanent("missing profileId".into()))
          .and_then(|s| {
            s.parse()
              .map_err(|_| JobError::Permanent(format!("invalid profileId: {s}")))
          })?;
        let run_id: uuid::Uuid = job.data["runId"]
          .as_str()
          .ok_or_else(|| JobError::Permanent("missing runId".into()))
          .and_then(|s| {
            s.parse()
              .map_err(|_| JobError::Permanent(format!("invalid runId: {s}")))
          })?;
        let direction = job.data["direction"]
          .as_str()
          .ok_or_else(|| JobError::Permanent("missing direction".into()))
          .and_then(|value| parse_git_sync_direction(value).map_err(|error| JobError::Permanent(error.to_string())))?;
        let trigger_source = match job.data["trigger"].as_str() {
          Some("Manual") => myoxus_domain::git_sync::GitSyncRunSource::Manual,
          Some("Polling") => myoxus_domain::git_sync::GitSyncRunSource::Polling,
          Some("Webhook") => myoxus_domain::git_sync::GitSyncRunSource::Webhook,
          Some("Cron") => myoxus_domain::git_sync::GitSyncRunSource::Cron,
          Some("HistoryCapture") => myoxus_domain::git_sync::GitSyncRunSource::HistoryCapture,
          Some(other) => return Err(JobError::Permanent(format!("invalid trigger source: {other}"))),
          None => return Err(JobError::Permanent("missing trigger source".into())),
        };

        // Delegate to the structured sync engine
        match crate::git_sync_engine::runner::run_sync(
          &self.pool,
          &self.runner_config,
          &self.locks,
          self.blob_storage.as_ref(),
          profile_id,
          run_id,
          &job.id,
          direction,
          trigger_source,
        )
        .await
        {
          Ok(result) => Ok(Some(result)),
          Err(e) => {
            // `persist_attempt_error` already logs every in-run failure with
            // run/profile/phase context; only emit here if `run_sync` failed
            // before reaching attempt persistence (e.g. run_admission or lock).
            if matches!(e.phase(), "run_admission" | "profile_lock") {
              tracing::warn!(
                job_id = %job.id,
                %profile_id,
                %run_id,
                phase = e.phase(),
                retryable = e.is_retryable(),
                error_class = ?e.to_error_class(),
                error = %e,
                "git_sync.worker_run_failed"
              );
            }
            if e.is_retryable() {
              Err(JobError::Retryable(e.to_string()))
            } else {
              Err(JobError::Permanent(e.to_string()))
            }
          }
        }
      }
      _ => {
        tracing::warn!(job_id = %job.id, job_name, "unknown git-sync job type, skipping");
        Ok(None)
      }
    }
  }

  async fn on_retry_exhausted(&self, job: &myoxus_worker::Job, message: &str) -> Result<(), String> {
    if job.name == "git-sync.tokenRotation" {
      let profile_id = job.data["profileId"]
        .as_str()
        .ok_or_else(|| "exhausted token-rotation job has no profileId".to_string())?
        .parse::<uuid::Uuid>()
        .map_err(|_| "exhausted token-rotation job has an invalid profileId".to_string())?;
      let attempt_id = job.data["attemptId"]
        .as_str()
        .ok_or_else(|| "exhausted token-rotation job has no attemptId".to_string())?
        .parse::<uuid::Uuid>()
        .map_err(|_| "exhausted token-rotation job has an invalid attemptId".to_string())?;
      let status = self
        .token_rotation
        .status(profile_id)
        .await
        .map_err(|error| format!("inspect exhausted token rotation: {error}"))?
        .ok_or_else(|| "exhausted token-rotation state not found".to_string())?;
      if status.latest_attempt_id != Some(attempt_id)
        || status.state != myoxus_application::git_sync::GitTokenRotationState::Rotating
      {
        return Ok(());
      }
      self
        .token_rotation
        .mark_process_loss(profile_id, attempt_id, chrono::Utc::now())
        .await
        .map_err(|error| format!("close exhausted token rotation: {error}"))?;
      return Ok(());
    }
    let run_id = job.data["runId"]
      .as_str()
      .ok_or_else(|| "exhausted Git-Sync job has no runId".to_string())?
      .parse::<uuid::Uuid>()
      .map_err(|error| format!("invalid exhausted Git-Sync runId: {error}"))?;
    let store = myoxus_infrastructure::git_sync::SqlxGitSyncStore::new(self.pool.clone());
    let terminal_message = format!("queue retry budget exhausted: {message}");
    match store
      .fail_pending_run_after_retry_exhaustion(run_id, &job.id, &terminal_message)
      .await
      .map_err(|error| format!("fail exhausted Git-Sync run {run_id}: {error}"))?
    {
      true => Ok(()),
      false => {
        let run = store
          .get_run(run_id)
          .await
          .map_err(|error| format!("inspect exhausted Git-Sync run {run_id}: {error}"))?;
        if matches!(
          run.status,
          myoxus_domain::git_sync::RunStatus::Completed
            | myoxus_domain::git_sync::RunStatus::Failed
            | myoxus_domain::git_sync::RunStatus::Cancelled
        ) {
          Ok(())
        } else {
          Err(format!(
            "exhausted Git-Sync run {run_id} remained {} or job identity changed",
            run.status
          ))
        }
      }
    }
  }
}
