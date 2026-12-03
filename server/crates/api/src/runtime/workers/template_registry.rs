// SPDX-License-Identifier: AGPL-3.0-or-later
//! Template Registry reconciliation queue `JobHandler`.

use std::sync::Arc;

// ─── Template Registry Queue Handler ─────────────────────────────────────────

/// Template registry queue handler (P40-B).
///
/// Handles:
/// - `"template-registry.reconcileAll"` — list workspaces with active policies,
///   enqueue a per-workspace reconcile job for each.
/// - `"template-registry.driftScan"` — list workspaces with instances,
///   enqueue a per-workspace drift scan job for each.
/// - `"template-registry.reconcileWorkspace"` — reconcile a single workspace
///   through the same application service used by Registry operations.
/// - `"template-registry.driftScanWorkspace"` — scan live document drift for a single workspace.
///
/// Reconciliation must not duplicate the service with placeholder-only writes.
/// Drift scans and direct reconciliation share the application service's live
/// document owner and conflict policy.
pub struct TemplateRegistryQueueHandler {
  pub registry: myoxus_application::template_registry::TemplateRegistryService,
  pub pool: sqlx::PgPool,
  pub queue: myoxus_worker::RedisQueue,
  pub config_overrides: Arc<tokio::sync::RwLock<crate::config_reload::ConfigOverrides>>,
  pub default_enabled: bool,
  pub default_drift_scan_enabled: bool,
}

#[async_trait::async_trait]
impl myoxus_worker::JobHandler for TemplateRegistryQueueHandler {
  fn queue_name(&self) -> &str {
    "template-registry"
  }

  async fn process(&self, job: &myoxus_worker::Job) -> Result<Option<serde_json::Value>, myoxus_worker::JobError> {
    use myoxus_application::template_registry::TemplateRegistryStore;
    use myoxus_worker::JobError;
    let job_name = job.name.as_str();

    // Runtime enabled check: skip processing if the feature was disabled
    // via admin settings (app_configs table).  This allows the cron jobs
    // and queue handler to be always registered while the feature is
    // toggled on/off without server restart.
    let (enabled, drift_scan_enabled) = {
      let overrides = self.config_overrides.read().await;
      (
        overrides
          .overrides
          .get("template_registry.enabled")
          .and_then(serde_json::Value::as_bool)
          .unwrap_or(self.default_enabled),
        overrides
          .overrides
          .get("template_registry.drift_scan_enabled")
          .and_then(serde_json::Value::as_bool)
          .unwrap_or(self.default_drift_scan_enabled),
      )
    };
    if !enabled {
      tracing::debug!(job_id = %job.id, job_name, "template-registry disabled at runtime, skipping job");
      return Ok(None);
    }

    tracing::info!(job_id = %job.id, job_name, queue = "template-registry", "processing template-registry job");

    let template_store: Arc<dyn TemplateRegistryStore> =
      Arc::new(myoxus_infrastructure::template_registry::SqlxTemplateRegistryStore::new(self.pool.clone()));

    match job_name {
      "template-registry.reconcileAll" => {
        let pending_jobs = template_store
          .list_recoverable_workspace_reconcile_jobs(200)
          .await
          .map_err(|e| JobError::Permanent(format!("failed to list durable reconcile jobs: {e}")))?;
        let mut recovered_workspaces = std::collections::HashSet::new();
        for pending in pending_jobs {
          let workspace_id = pending.workspace_id.expect("store returns workspace jobs");
          if !recovered_workspaces.insert(workspace_id) {
            continue;
          }
          self
            .queue
            .enqueue(
              "template-registry",
              "template-registry.reconcileWorkspace",
              serde_json::json!({
                "workspaceId": workspace_id,
                "reconcileJobId": pending.id,
              }),
              myoxus_worker::JobOptions {
                max_attempts: 5,
                ..Default::default()
              },
            )
            .await
            .map_err(|e| JobError::Retryable(format!("failed to recover durable template delivery: {e}")))?;
        }
        // Fan-out: discover workspaces with active policies and enqueue
        // individual reconcileWorkspace jobs for each.
        let workspace_ids = template_store
          .list_distinct_policy_workspace_ids()
          .await
          .map_err(|e| JobError::Permanent(format!("failed to list policy workspace IDs: {e}")))?;

        tracing::info!(
          workspace_count = workspace_ids.len(),
          "template-registry.reconcileAll — enqueuing per-workspace jobs"
        );

        let mut enqueued = 0u64;
        for ws_id in &workspace_ids {
          if recovered_workspaces.contains(ws_id) {
            enqueued += 1;
            continue;
          }
          if let Err(e) = self
            .queue
            .enqueue(
              "template-registry",
              "template-registry.reconcileWorkspace",
              serde_json::json!({ "workspaceId": ws_id.to_string() }),
              myoxus_worker::JobOptions::default(),
            )
            .await
          {
            tracing::warn!(
              workspace_id = %ws_id,
              error = %e,
              "reconcileAll — failed to enqueue workspace reconcile job"
            );
          } else {
            enqueued += 1;
          }
        }

        tracing::info!(
          total = workspace_ids.len(),
          enqueued,
          "template-registry.reconcileAll completed"
        );
        Ok(Some(serde_json::json!({
          "workspaces": workspace_ids.len(),
          "enqueued": enqueued,
          "recovered": recovered_workspaces.len(),
        })))
      }

      "template-registry.driftScan" => {
        // Runtime check: skip if drift scanning is disabled via admin settings.
        if !drift_scan_enabled {
          tracing::debug!(job_id = %job.id, "driftScan disabled at runtime, skipping");
          return Ok(None);
        }

        // Fan-out: discover workspaces with instances and enqueue
        // individual driftScanWorkspace jobs for each.
        let workspace_ids = template_store
          .list_distinct_instance_workspace_ids()
          .await
          .map_err(|e| JobError::Permanent(format!("failed to list instance workspace IDs: {e}")))?;

        tracing::info!(
          workspace_count = workspace_ids.len(),
          "template-registry.driftScan — enqueuing per-workspace jobs"
        );

        let mut enqueued = 0u64;
        for ws_id in &workspace_ids {
          if let Err(e) = self
            .queue
            .enqueue(
              "template-registry",
              "template-registry.driftScanWorkspace",
              serde_json::json!({ "workspaceId": ws_id.to_string() }),
              myoxus_worker::JobOptions::default(),
            )
            .await
          {
            tracing::warn!(
              workspace_id = %ws_id,
              error = %e,
              "driftScan — failed to enqueue workspace drift scan job"
            );
          } else {
            enqueued += 1;
          }
        }

        tracing::info!(
          total = workspace_ids.len(),
          enqueued,
          "template-registry.driftScan completed"
        );
        Ok(Some(serde_json::json!({
          "workspaces": workspace_ids.len(),
          "enqueued": enqueued,
        })))
      }

      "template-registry.reconcileWorkspace" => {
        let workspace_id = job
          .data
          .get("workspaceId")
          .and_then(|value| value.as_str())
          .ok_or_else(|| JobError::Permanent("missing workspaceId".into()))?
          .parse::<uuid::Uuid>()
          .map_err(|_| JobError::Permanent("invalid workspaceId".into()))?;
        let reconcile_job_id = job
          .data
          .get("reconcileJobId")
          .map(|value| {
            value
              .as_str()
              .ok_or_else(|| JobError::Permanent("invalid reconcileJobId".into()))?
              .parse::<uuid::Uuid>()
              .map_err(|_| JobError::Permanent("invalid reconcileJobId".into()))
          })
          .transpose()?;
        // Serialize this workspace across worker processes, including retries of
        // old placeholder rows. The transaction owns only the advisory lock;
        // document lifecycle transactions remain with their existing owner.
        let mut lease = self
          .pool
          .begin()
          .await
          .map_err(|_| JobError::Retryable("template lock unavailable".into()))?;
        let locked: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock(hashtextextended($1, 0))")
          .bind(format!("template-reconcile:{workspace_id}"))
          .fetch_one(&mut *lease)
          .await
          .map_err(|_| JobError::Retryable("template lock failed".into()))?;
        if !locked {
          return Err(JobError::Retryable(
            "workspace template reconciliation already running".into(),
          ));
        }
        // Read and transition durable state only after taking the workspace
        // lease. A duplicate queue delivery can otherwise observe Pending
        // before the first delivery completes and repeat materialization.
        let mut durable_job = if let Some(job_id) = reconcile_job_id {
          Some(
            template_store
              .get_reconcile_job(job_id)
              .await
              .map_err(|error| JobError::Retryable(format!("durable reconcile job unavailable: {error}")))?
              .ok_or_else(|| JobError::Permanent("durable reconcile job not found".into()))?,
          )
        } else {
          None
        };
        if let Some(durable) = durable_job.as_mut() {
          if durable.scope != myoxus_domain::template_registry::ReconcileScope::Workspace
            || durable.workspace_id != Some(workspace_id)
          {
            return Err(JobError::Permanent(
              "durable reconcile job does not match workspace payload".into(),
            ));
          }
          if durable.state == myoxus_domain::template_registry::JobState::Completed {
            return Ok(Some(serde_json::json!({
              "workspaceId": workspace_id,
              "delivery": "already-completed",
            })));
          }
          durable.state = myoxus_domain::template_registry::JobState::Running;
          durable.summary = Some(serde_json::json!({ "delivery": "running" }));
          durable.finished_at = None;
          template_store
            .update_reconcile_job(durable)
            .await
            .map_err(|error| JobError::Retryable(format!("durable reconcile job update failed: {error}")))?;
        }
        // The existing application operation owns release defaults, updates,
        // withdrawal and compensation; the handler only drives durable delivery.
        let instances = match self.registry.reconcile_workspace_templates(workspace_id).await {
          Ok(instances) => instances,
          Err(error) => {
            if let Some(durable) = durable_job.as_mut() {
              durable.state = myoxus_domain::template_registry::JobState::Pending;
              durable.summary = Some(serde_json::json!({
                "delivery": "pending",
                "error": "reconcile_failed",
              }));
              let _ = template_store.update_reconcile_job(durable).await;
            }
            return Err(JobError::Retryable(format!("template reconciliation failed: {error}")));
          }
        };
        if instances
          .iter()
          .any(|instance| instance.state == myoxus_domain::template_registry::InstanceState::Error)
        {
          if let Some(durable) = durable_job.as_mut() {
            durable.state = myoxus_domain::template_registry::JobState::Pending;
            durable.summary = Some(serde_json::json!({
              "delivery": "pending",
              "error": "materialization_failed",
            }));
            let _ = template_store.update_reconcile_job(durable).await;
          }
          return Err(JobError::Retryable(
            "template materialization failed; inspect instance diagnostics".into(),
          ));
        }
        if let Some(durable) = durable_job.as_mut() {
          durable.state = myoxus_domain::template_registry::JobState::Completed;
          durable.summary = Some(serde_json::json!({
            "delivery": "completed",
            "instances": instances.len(),
          }));
          durable.finished_at = Some(chrono::Utc::now());
          template_store
            .update_reconcile_job(durable)
            .await
            .map_err(|error| JobError::Retryable(format!("durable reconcile completion failed: {error}")))?;
        }
        Ok(Some(
          serde_json::json!({ "workspaceId": workspace_id, "instances": instances.len() }),
        ))
      }

      "template-registry.driftScanWorkspace" => {
        let workspace_id_str = job
          .data
          .get("workspaceId")
          .and_then(|v| v.as_str())
          .ok_or_else(|| JobError::Permanent("missing workspaceId in job data".to_string()))?;

        let workspace_id: uuid::Uuid = workspace_id_str
          .parse()
          .map_err(|e| JobError::Permanent(format!("invalid workspaceId: {e}")))?;

        let drifted = self
          .registry
          .scan_drift(workspace_id)
          .await
          .map_err(|error| JobError::Retryable(format!("live template drift scan failed: {error}")))?;

        tracing::info!(
          workspace_id = %workspace_id,
          drifted = drifted.len(),
          "template-registry.driftScanWorkspace completed"
        );
        Ok(Some(serde_json::json!({
          "workspaceId": workspace_id.to_string(),
          "drifted": drifted.len(),
        })))
      }

      other => {
        tracing::warn!(job_name = other, "unknown template-registry job name");
        Err(JobError::Permanent(format!("unknown job name: {other}")))
      }
    }
  }
}
