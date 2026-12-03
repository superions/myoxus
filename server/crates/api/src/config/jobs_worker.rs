// SPDX-License-Identifier: AGPL-3.0-or-later
//! Background job queue defaults, per-queue policies, and worker polling configuration.

use serde::{Deserialize, Serialize};

pub(super) fn default_cron_tick_interval_seconds() -> u64 {
  30
}

pub(super) fn default_polling_doc_maintenance_interval_ms() -> u64 {
  120_000
}

pub(super) fn default_polling_indexer_auto_index_interval_ms() -> u64 {
  30_000
}

pub(super) fn default_polling_document_graph_reindex_interval_ms() -> u64 {
  30_000
}

pub(super) fn default_polling_database_projection_interval_ms() -> u64 {
  30_000
}

pub(super) fn default_polling_workspace_automation_retry_interval_ms() -> u64 {
  30_000
}

pub(super) fn default_polling_caldav_sync_interval_ms() -> u64 {
  // 15 minutes — CalDAV pull-sync poll interval.
  900_000
}

pub(super) fn default_polling_google_calendar_sync_interval_ms() -> u64 {
  // 15 minutes — Google Calendar pull-sync poll interval.
  900_000
}

pub(super) fn default_job_attempts() -> u32 {
  5
}

pub(super) fn default_true() -> bool {
  true
}

pub(super) fn default_backoff_type() -> String {
  "exponential".to_string()
}

pub(super) fn default_backoff_delay() -> u64 {
  1000
}

pub(super) fn default_remove_on_fail_age() -> u64 {
  86400
}

pub(super) fn default_remove_on_fail_count() -> u32 {
  500
}

/// Typed queue defaults for the BullMQ-compatible job system.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobQueueDefaults {
  #[serde(default = "default_job_attempts")]
  pub attempts: u32,
  #[serde(default)]
  pub backoff: JobBackoffConfig,
  #[serde(default = "default_true", rename = "removeOnComplete")]
  pub remove_on_complete: bool,
  #[serde(default, rename = "removeOnFail")]
  pub remove_on_fail: JobRemoveOnFailConfig,
}

impl Default for JobQueueDefaults {
  fn default() -> Self {
    Self {
      attempts: default_job_attempts(),
      backoff: JobBackoffConfig::default(),
      remove_on_complete: default_true(),
      remove_on_fail: JobRemoveOnFailConfig::default(),
    }
  }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobBackoffConfig {
  #[serde(default = "default_backoff_type", rename = "type")]
  pub backoff_type: String,
  #[serde(default = "default_backoff_delay")]
  pub delay: u64,
}

impl Default for JobBackoffConfig {
  fn default() -> Self {
    Self {
      backoff_type: default_backoff_type(),
      delay: default_backoff_delay(),
    }
  }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobRemoveOnFailConfig {
  #[serde(default = "default_remove_on_fail_age")]
  pub age: u64,
  #[serde(default = "default_remove_on_fail_count")]
  pub count: u32,
}

impl Default for JobRemoveOnFailConfig {
  fn default() -> Self {
    Self {
      age: default_remove_on_fail_age(),
      count: default_remove_on_fail_count(),
    }
  }
}

pub(super) fn default_poll_timeout_seconds() -> u64 {
  5
}

/// Typed worker configuration for the BullMQ-compatible job system.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobWorkerDefaults {
  /// Maximum bounded dequeue-poll duration in seconds.
  ///
  /// The worker probes with one atomic Lua transaction every 100 ms during
  /// this window and then checks for configuration changes or shutdown.
  #[serde(default = "default_poll_timeout_seconds", rename = "pollTimeoutSeconds")]
  pub poll_timeout_seconds: u64,
}

impl Default for JobWorkerDefaults {
  fn default() -> Self {
    Self {
      poll_timeout_seconds: default_poll_timeout_seconds(),
    }
  }
}

pub(super) fn default_job_queue_concurrency() -> i64 {
  1
}

pub(super) fn default_job_copilot_concurrency() -> i64 {
  2
}

pub(super) fn default_job_notification_concurrency() -> i64 {
  4
}

pub(super) fn default_job_indexer_concurrency() -> i64 {
  3
}

pub(super) fn default_job_calendar_reminder_concurrency() -> i64 {
  2
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobQueuePolicyConfig {
  #[serde(default = "default_job_queue_concurrency")]
  pub concurrency: i64,
}

impl Default for JobQueuePolicyConfig {
  fn default() -> Self {
    Self {
      concurrency: default_job_queue_concurrency(),
    }
  }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobQueuesConfig {
  #[serde(default = "default_job_copilot_queue")]
  pub copilot: JobQueuePolicyConfig,
  #[serde(default)]
  pub doc: JobQueuePolicyConfig,
  #[serde(default = "default_job_indexer_queue")]
  pub indexer: JobQueuePolicyConfig,
  #[serde(default, rename = "document-graph")]
  pub document_graph: JobQueuePolicyConfig,
  #[serde(default = "default_job_notification_queue")]
  pub notification: JobQueuePolicyConfig,
  #[serde(default)]
  pub nightly: JobQueuePolicyConfig,
  #[serde(default = "default_job_calendar_reminder_queue", rename = "calendar-reminder")]
  pub calendar_reminder: JobQueuePolicyConfig,
  #[serde(default, rename = "git-sync")]
  pub git_sync: JobQueuePolicyConfig,
  #[serde(default, rename = "template-registry")]
  pub template_registry: JobQueuePolicyConfig,
  #[serde(default, rename = "caldav-sync")]
  pub caldav_sync: JobQueuePolicyConfig,
  #[serde(default, rename = "google-calendar-sync")]
  pub google_calendar_sync: JobQueuePolicyConfig,
  #[serde(default, rename = "pdf-export")]
  pub pdf_export: JobQueuePolicyConfig,
  #[serde(default, alias = "workspace-database", alias = "database")]
  pub database: JobQueuePolicyConfig,
  #[serde(default, rename = "workspace-automation")]
  pub workspace_automation: JobQueuePolicyConfig,
  #[serde(default, rename = "workspace-content-operation")]
  pub workspace_content_operation: JobQueuePolicyConfig,
}

pub(super) fn default_job_copilot_queue() -> JobQueuePolicyConfig {
  JobQueuePolicyConfig {
    concurrency: default_job_copilot_concurrency(),
  }
}

pub(super) fn default_job_indexer_queue() -> JobQueuePolicyConfig {
  JobQueuePolicyConfig {
    concurrency: default_job_indexer_concurrency(),
  }
}

pub(super) fn default_job_notification_queue() -> JobQueuePolicyConfig {
  JobQueuePolicyConfig {
    concurrency: default_job_notification_concurrency(),
  }
}

pub(super) fn default_job_calendar_reminder_queue() -> JobQueuePolicyConfig {
  JobQueuePolicyConfig {
    concurrency: default_job_calendar_reminder_concurrency(),
  }
}

impl Default for JobQueuesConfig {
  fn default() -> Self {
    Self {
      copilot: default_job_copilot_queue(),
      doc: JobQueuePolicyConfig::default(),
      indexer: default_job_indexer_queue(),
      document_graph: JobQueuePolicyConfig::default(),
      notification: default_job_notification_queue(),
      nightly: JobQueuePolicyConfig::default(),
      calendar_reminder: default_job_calendar_reminder_queue(),
      git_sync: JobQueuePolicyConfig::default(),
      template_registry: JobQueuePolicyConfig::default(),
      caldav_sync: JobQueuePolicyConfig::default(),
      google_calendar_sync: JobQueuePolicyConfig::default(),
      pdf_export: JobQueuePolicyConfig::default(),
      database: JobQueuePolicyConfig::default(),
      workspace_automation: JobQueuePolicyConfig::default(),
      workspace_content_operation: JobQueuePolicyConfig::default(),
    }
  }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct JobConfig {
  #[serde(default)]
  pub queue: JobQueueDefaults,
  #[serde(default)]
  pub worker: JobWorkerDefaults,
  #[serde(default)]
  pub queues: JobQueuesConfig,
}

/// Startup-owned intervals for registered background-job schedules.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct WorkerPollingConfig {
  /// Interval (ms) for doc maintenance jobs (`recordPendingDocUpdatesCount`,
  /// `findEmptySummaryDocs`). Default: 120 000 ms (2 min).
  #[serde(default = "default_polling_doc_maintenance_interval_ms")]
  pub doc_maintenance_interval_ms: u64,
  /// Interval (ms) for `indexer.autoIndexWorkspaces`. Default: 30 000 ms (30 s).
  #[serde(default = "default_polling_indexer_auto_index_interval_ms")]
  pub indexer_auto_index_interval_ms: u64,
  /// Interval (ms) for `documentGraph.reindexWorkspaceBatch`. Default: 30 000 ms (30 s).
  #[serde(default = "default_polling_document_graph_reindex_interval_ms")]
  pub document_graph_reindex_interval_ms: u64,
  /// Interval (ms) for Database projection catch-up jobs. Default: 30 000 ms (30 s).
  #[serde(
    default = "default_polling_database_projection_interval_ms",
    alias = "database_projection_interval_ms"
  )]
  pub database_projection_interval_ms: u64,
  /// Interval (ms) for retrying failed Workspace Automation runs. Default: 30 000 ms (30 s).
  #[serde(default = "default_polling_workspace_automation_retry_interval_ms")]
  pub workspace_automation_retry_interval_ms: u64,
  /// Interval (ms) for `caldav.syncAll` pull-sync. Default: 900 000 ms (15 min).
  #[serde(default = "default_polling_caldav_sync_interval_ms")]
  pub caldav_sync_interval_ms: u64,
  /// Interval (ms) for `googleCalendar.syncAll` pull-sync. Default: 900 000 ms (15 min).
  #[serde(default = "default_polling_google_calendar_sync_interval_ms")]
  pub google_calendar_sync_interval_ms: u64,
}

impl Default for WorkerPollingConfig {
  fn default() -> Self {
    Self {
      doc_maintenance_interval_ms: default_polling_doc_maintenance_interval_ms(),
      indexer_auto_index_interval_ms: default_polling_indexer_auto_index_interval_ms(),
      document_graph_reindex_interval_ms: default_polling_document_graph_reindex_interval_ms(),
      database_projection_interval_ms: default_polling_database_projection_interval_ms(),
      workspace_automation_retry_interval_ms: default_polling_workspace_automation_retry_interval_ms(),
      caldav_sync_interval_ms: default_polling_caldav_sync_interval_ms(),
      google_calendar_sync_interval_ms: default_polling_google_calendar_sync_interval_ms(),
    }
  }
}

/// Top-level worker system configuration.
///
/// After the M-JOB-C1 consolidation, only polling intervals and the cron tick
/// remain here. Queue policy lives under `job.*`; both families are
/// materialized once during startup because worker topology and scheduler
/// registration cannot be changed coherently in a running process.
#[derive(Debug, Clone, Deserialize, Default, Serialize)]
pub struct WorkerConfig {
  /// Startup-owned intervals for registered background-job schedules.
  #[serde(default)]
  pub polling: WorkerPollingConfig,
  /// Tick interval (seconds) for the cron scheduler loop. Default: 30.
  #[serde(default = "default_cron_tick_interval_seconds")]
  pub cron_tick_interval_seconds: u64,
}
