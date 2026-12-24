// SPDX-License-Identifier: AGPL-3.0-or-later
//! Thin BullMQ/Redis queue handler and durable watermark dispatcher for
//! optional SIEM NDJSON webhook delivery.
//!
//! Domain HTTP clients remain strictly inside `myoxus-infrastructure`
//! (`HttpAuditSiemSink`) behind `myoxus_application::audit::AuditSiemSinkPort`;
//! `myoxus-worker` never acquires domain HTTP clients.

use std::sync::Arc;

use myoxus_application::audit::{AuditExportRecord, AuditSiemDeliveryRequest, AuditSiemSinkPort, scrub_audit_value};
use myoxus_domain::audit::AuditError;
use myoxus_infrastructure::audit::PgAuditLogStore;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use tokio::sync::RwLock;

use crate::config::AppConfig;
use crate::config_reload::{ConfigOverrides, EffectiveConfig};
use crate::state::ApiState;

/// Canonical Redis queue name for non-blocking SIEM audit export delivery.
pub const AUDIT_SIEM_QUEUE: &str = "audit-siem";

/// Canonical job name for one redacted NDJSON SIEM batch delivery.
pub const AUDIT_SIEM_DELIVER_JOB: &str = "audit.siem.deliverBatch";

const SIEM_BATCH_LIMIT: i64 = 100;

/// Serialized queue payload for an `audit-siem` delivery job.
///
/// Records are scrubbed before enqueue so Redis never holds unredacted secret
/// leaves even transiently.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditSiemBatchJobPayload {
  pub delivery_id: String,
  pub records: Vec<AuditExportRecord>,
}

/// Drain up to one bounded batch of newly committed `admin_audit_log` rows
/// past the durable `audit_siem_watermark` cursor and enqueue an idempotent
/// delivery job onto `audit-siem`.
///
/// Returns `Ok(0)` immediately without touching Postgres or Redis whenever
/// `audit.siem.enabled` is false or `audit.siem.endpoint` is empty.
pub async fn drain_pending_siem_batch(
  pool: &PgPool,
  redis_queue: &myoxus_worker::RedisQueue,
  state: &ApiState,
) -> Result<usize, String> {
  let siem = state.effective_config().await.audit_siem_config();
  if !siem.enabled || siem.endpoint.trim().is_empty() {
    return Ok(0);
  }
  drain_pending_siem_batch_to_queue(pool, redis_queue, SIEM_BATCH_LIMIT).await
}

/// Core durable watermark drainer usable both from the outbox loop and
/// deterministic integration tests.
pub async fn drain_pending_siem_batch_to_queue(
  pool: &PgPool,
  redis_queue: &myoxus_worker::RedisQueue,
  limit: i64,
) -> Result<usize, String> {
  let store = PgAuditLogStore::new(pool.clone());
  store
    .drain_siem_batch(limit, |entries| {
      let queue = redis_queue.clone();
      async move {
        let last_id = entries
          .last()
          .map(|entry| entry.id)
          .ok_or_else(|| AuditError::Storage("empty SIEM batch".to_string()))?;
        let delivery_id = format!("audit-siem:{last_id}");
        let records: Vec<AuditExportRecord> = entries.iter().map(AuditExportRecord::from).collect();
        let payload = AuditSiemBatchJobPayload {
          delivery_id: delivery_id.clone(),
          records,
        };
        let data = serde_json::to_value(&payload)
          .map_err(|err| AuditError::Storage(format!("serialize SIEM job payload: {err}")))?;
        queue
          .enqueue_idempotent(
            AUDIT_SIEM_QUEUE,
            &delivery_id,
            AUDIT_SIEM_DELIVER_JOB,
            data,
            myoxus_worker::JobOptions {
              max_attempts: 5,
              ..Default::default()
            },
          )
          .await
          .map_err(|err| AuditError::Storage(format!("enqueue SIEM job: {err}")))?;
        Ok(())
      }
    })
    .await
    .map_err(|err| err.to_string())
}

/// Thin queue `JobHandler` delivering redacted NDJSON audit batches through
/// [`AuditSiemSinkPort`].
pub struct AuditSiemQueueHandler {
  pub config: Arc<AppConfig>,
  pub config_overrides: Arc<RwLock<ConfigOverrides>>,
  pub sink: Arc<dyn AuditSiemSinkPort>,
}

#[async_trait::async_trait]
impl myoxus_worker::JobHandler for AuditSiemQueueHandler {
  fn queue_name(&self) -> &str {
    AUDIT_SIEM_QUEUE
  }

  async fn process(&self, job: &myoxus_worker::Job) -> Result<Option<serde_json::Value>, myoxus_worker::JobError> {
    use myoxus_worker::JobError;

    if job.name != AUDIT_SIEM_DELIVER_JOB {
      return Err(JobError::Permanent(format!(
        "unknown audit-siem job name: {}",
        job.name
      )));
    }

    let effective = EffectiveConfig::new(
      self.config.clone(),
      Arc::new(self.config_overrides.read().await.clone()),
    );
    let siem = effective.audit_siem_config();
    if !siem.enabled || siem.endpoint.trim().is_empty() {
      tracing::debug!(job_id = %job.id, "audit-siem delivery skipped because SIEM export is disabled");
      return Ok(Some(serde_json::json!({
        "skipped": true,
        "reason": "disabled",
      })));
    }

    let mut payload: AuditSiemBatchJobPayload = serde_json::from_value(job.data.clone())
      .map_err(|err| JobError::Permanent(format!("invalid audit-siem job payload: {err}")))?;
    if payload.records.is_empty() {
      return Ok(Some(serde_json::json!({ "delivered": 0 })));
    }
    // Defensive re-scrubbing in case an older or manually injected job payload
    // bypassed enqueue-time redaction.
    for record in &mut payload.records {
      record.old_value = record.old_value.as_ref().map(scrub_audit_value);
      record.new_value = record.new_value.as_ref().map(scrub_audit_value);
      record.metadata = record.metadata.as_ref().map(scrub_audit_value);
    }

    let count = payload.records.len();
    let request = AuditSiemDeliveryRequest::from_records(
      siem.endpoint,
      payload.delivery_id,
      &payload.records,
      Some(siem.secret.as_str()),
      siem.timeout_seconds,
    )
    .map_err(|err| JobError::Permanent(err.to_string()))?;

    let response = self.sink.deliver(request).await.map_err(|err| {
      if err.retryable {
        JobError::Retryable(err.to_string())
      } else {
        JobError::Permanent(err.to_string())
      }
    })?;

    Ok(Some(serde_json::json!({
      "delivered": count,
      "status": response.status,
    })))
  }
}
