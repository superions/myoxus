// SPDX-License-Identifier: AGPL-3.0-or-later
//! Calendar reminder, CalDAV sync, and Google Calendar sync queue `JobHandler`s.

use std::sync::Arc;

use myoxus_application::calendar::{CalendarReminderDispatcher, CalendarService};

// ─── Calendar Queue Handler ──────────────────────────────────────────────────

/// Processes `calendar.processReminder` and
/// `calendar.processPendingWrites` jobs.
///
/// - `calendar.processReminder`: marks a single reminder as delivered.
/// - `calendar.processPendingWrites`: retries deferred write-back operations
///   that failed when the remote server was unreachable.
pub struct CalendarQueueHandler {
  pub dispatcher: Arc<CalendarReminderDispatcher>,
  pub calendar_service: Arc<CalendarService>,
}

#[async_trait::async_trait]
impl myoxus_worker::JobHandler for CalendarQueueHandler {
  fn queue_name(&self) -> &str {
    "calendar-reminder"
  }

  async fn process(&self, job: &myoxus_worker::Job) -> Result<Option<serde_json::Value>, myoxus_worker::JobError> {
    use myoxus_application::calendar::ReminderDispatchPayload;
    use myoxus_worker::JobError;

    let job_name = job.name.as_str();
    tracing::info!(job_id = %job.id, job_name, queue = "calendar-reminder", "processing calendar job");

    match job_name {
      "calendar.processReminder" => {
        let payload: ReminderDispatchPayload = serde_json::from_value(job.data.clone())
          .map_err(|e| JobError::Permanent(format!("invalid calendar.processReminder payload: {e}")))?;

        self
          .dispatcher
          .process_admitted_reminder(payload.reminder_id,payload.admission.as_ref())
          .await
          .map_err(|e| {
            tracing::warn!(job_id = %job.id, reminder_id = %payload.reminder_id, error = %e, "calendar reminder processing failed");
            JobError::Retryable(e.to_string())
          })?;
        Ok(None)
      }
      // P90-CAL-F-05: process deferred write-back operations.
      "calendar.processPendingWrites" => {
        let limit = job.data["limit"].as_i64().unwrap_or(50);
        let due = self
          .calendar_service
          .list_due_pending_writes(limit)
          .await
          .map_err(|e| {
            tracing::warn!(job_id = %job.id, error = %e, "calendar processPendingWrites: list_due failed");
            JobError::Retryable(e.to_string())
          })?;

        let mut processed = 0u32;
        let mut failed = 0u32;

        for write in due {
          let result = self.calendar_service.execute_pending_write(&write).await;

          match result {
            Ok(()) => {
              processed += 1;
            }
            Err(_error) => {
              tracing::warn!(
                write_id = %write.id,
                event_id = ?write.event_id,
                attempted_retry_count = write.retry_count + 1,
                "calendar pending write execution failed"
              );
              failed += 1;
            }
          }
        }

        tracing::info!(
          job_id = %job.id,
          processed,
          failed,
          "calendar.processPendingWrites completed"
        );
        Ok(Some(serde_json::json!({ "processed": processed, "failed": failed })))
      }
      _ => {
        tracing::warn!(job_id = %job.id, job_name, "unknown calendar job type, skipping");
        Ok(None)
      }
    }
  }
}

// ─── CalDAV Sync Queue Handler ───────────────────────────────────────────────

/// Worker handler for the `caldav-sync` queue.
///
/// Handles the `caldav.syncAll` job: runs a full CalDAV pull-sync cycle for
/// all enabled CalDAV calendar accounts and upserts events into the local DB.
pub struct CalDavSyncQueueHandler {
  pub svc: Arc<myoxus_infrastructure::caldav::sync::CalDavSyncService>,
}

#[async_trait::async_trait]
impl myoxus_worker::JobHandler for CalDavSyncQueueHandler {
  fn queue_name(&self) -> &str {
    "caldav-sync"
  }

  async fn process(&self, job: &myoxus_worker::Job) -> Result<Option<serde_json::Value>, myoxus_worker::JobError> {
    use myoxus_worker::JobError;
    let job_name = job.name.as_str();
    tracing::info!(job_id = %job.id, job_name, queue = "caldav-sync", "processing CalDAV sync job");

    match job_name {
      "caldav.syncAll" => {
        let result = self
          .svc
          .run_sync()
          .await
          .map_err(|_| JobError::Retryable("CalDAV sync coordination unavailable".to_string()))?;
        tracing::info!(
          job_id = %job.id,
          accounts = result.accounts_processed,
          subscriptions = result.subscriptions_synced,
          events = result.events_upserted,
          errors = result.errors.len(),
          "caldav.syncAll completed"
        );
        if !result.errors.is_empty() {
          // Partial errors are non-fatal — log them but return success so
          // the job is not retried (errors are per-account, not global).
          for (account_id, msg) in &result.errors {
            tracing::warn!(job_id = %job.id, %account_id, error = %msg, "caldav.syncAll: per-account error");
          }
        }
        Ok(Some(serde_json::json!({
          "accounts_processed": result.accounts_processed,
          "subscriptions_synced": result.subscriptions_synced,
          "events_upserted": result.events_upserted,
          "error_count": result.errors.len(),
        })))
      }
      _ => {
        tracing::warn!(job_id = %job.id, job_name, "unknown caldav-sync job type, skipping");
        Err(JobError::Permanent(format!("unknown caldav-sync job: {job_name}")))
      }
    }
  }
}

// ─── Google Calendar Sync Queue Handler ──────────────────────────────────────

/// Worker handler for the `google-calendar-sync` queue.
///
/// Handles:
/// - `googleCalendar.syncAll` — full/incremental pull-sync cycle for all accounts.
/// - `calendar.googleDeltaSync` — delta sync triggered by a webhook notification.
/// - `calendar.renewGoogleChannels` — renew expiring push-notification channels.
pub struct GoogleCalendarSyncQueueHandler {
  pub svc: Arc<myoxus_infrastructure::google_calendar::GoogleCalendarSyncService>,
  pub renewal_svc: Option<Arc<myoxus_infrastructure::google_calendar::GoogleChannelRenewalService>>,
}

#[async_trait::async_trait]
impl myoxus_worker::JobHandler for GoogleCalendarSyncQueueHandler {
  fn queue_name(&self) -> &str {
    "google-calendar-sync"
  }

  async fn process(&self, job: &myoxus_worker::Job) -> Result<Option<serde_json::Value>, myoxus_worker::JobError> {
    use myoxus_worker::JobError;
    let job_name = job.name.as_str();
    tracing::info!(job_id = %job.id, job_name, queue = "google-calendar-sync", "processing Google Calendar sync job");

    match job_name {
      "googleCalendar.syncAll" => {
        let result = self
          .svc
          .run_sync()
          .await
          .map_err(|_| JobError::Retryable("Google Calendar sync coordination unavailable".to_string()))?;
        tracing::info!(
          job_id = %job.id,
          accounts = result.accounts_processed,
          subscriptions = result.subscriptions_synced,
          events = result.events_upserted,
          incremental = result.incremental_syncs,
          full = result.full_syncs,
          errors = result.errors.len(),
          "googleCalendar.syncAll completed"
        );
        if !result.errors.is_empty() {
          for (account_id, msg) in &result.errors {
            tracing::warn!(job_id = %job.id, %account_id, error = %msg, "googleCalendar.syncAll: per-account error");
          }
        }
        Ok(Some(serde_json::json!({
          "accounts_processed": result.accounts_processed,
          "subscriptions_synced": result.subscriptions_synced,
          "events_upserted": result.events_upserted,
          "incremental_syncs": result.incremental_syncs,
          "full_syncs": result.full_syncs,
          "error_count": result.errors.len(),
        })))
      }
      "calendar.googleDeltaSync" => {
        // Webhook-triggered delta sync: run a full sync cycle (which will use
        // syncToken for incremental sync when available).
        tracing::info!(job_id = %job.id, "calendar.googleDeltaSync: running sync triggered by webhook");
        let result = self
          .svc
          .run_sync()
          .await
          .map_err(|_| JobError::Retryable("Google Calendar sync coordination unavailable".to_string()))?;
        tracing::info!(
          job_id = %job.id,
          events = result.events_upserted,
          errors = result.errors.len(),
          "calendar.googleDeltaSync completed"
        );
        Ok(Some(serde_json::json!({
          "events_upserted": result.events_upserted,
          "error_count": result.errors.len(),
        })))
      }
      "calendar.renewGoogleChannels" => {
        if let Some(renewal) = &self.renewal_svc {
          let result = renewal.run_renewal().await;
          tracing::info!(
            job_id = %job.id,
            checked = result.checked,
            renewed = result.renewed,
            errors = result.errors.len(),
            "calendar.renewGoogleChannels completed"
          );
          if !result.errors.is_empty() {
            for (sub_id, msg) in &result.errors {
              tracing::warn!(job_id = %job.id, %sub_id, error = %msg, "calendar.renewGoogleChannels: per-subscription error");
            }
          }
          Ok(Some(serde_json::json!({
            "checked": result.checked,
            "renewed": result.renewed,
            "error_count": result.errors.len(),
          })))
        } else {
          tracing::info!(job_id = %job.id, "calendar.renewGoogleChannels: no webhook_base_url configured, skipping renewal");
          Ok(Some(
            serde_json::json!({ "skipped": true, "reason": "no webhook_base_url" }),
          ))
        }
      }
      _ => {
        tracing::warn!(job_id = %job.id, job_name, "unknown google-calendar-sync job type, skipping");
        Err(JobError::Permanent(format!(
          "unknown google-calendar-sync job: {job_name}"
        )))
      }
    }
  }
}
