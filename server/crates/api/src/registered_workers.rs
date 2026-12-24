// SPDX-License-Identifier: AGPL-3.0-or-later
//! Startup-owned `RegisteredWorker` inventory and queue-registration guard.
//!
//! Every enabled registered worker must target a queue registered on the
//! `WorkerRuntime`. Otherwise SQL admission would keep writing delayed Redis
//! jobs into an unconsumed queue indefinitely.

use std::collections::BTreeSet;

use myoxus_domain::scheduling::registered::{RegisteredJob as R, RegisteredWorker as W};

use crate::config::AppConfig;

/// Runtime availability of conditionally registered queue handlers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RegisteredWorkerAvailability {
  pub database: bool,
  pub google_calendar_sync: bool,
  pub google_channel_renewal: bool,
}

/// Build the complete startup-owned `RegisteredWorker` inventory for `server`.
///
/// Disabled registrations remain in the returned vector so `RegisteredStartup`
/// updates their `scheduling_schedules` lifecycle to `ended` instead of leaving
/// stale `active` schedules behind.
pub fn build_registered_workers(config: &AppConfig, availability: RegisteredWorkerAvailability) -> Vec<W> {
  // Preserve the staggered native jobs and current startup payloads. Runtime
  // feature checks remain in their handlers, not in a parallel timing registry.
  let mut registered_workers = vec![
    W::cron(R::CleanUserSessions, "0 0 0 * * *", serde_json::json!({})),
    W::cron(R::CleanHistories, "0 15 0 * * *", serde_json::json!({})),
    W::cron(R::CleanNotifications, "0 30 0 * * *", serde_json::json!({})),
    W::cron(R::CleanPendingBlobs, "0 45 0 * * *", serde_json::json!({})),
    W::cron(R::CleanOutbox, "0 0 1 * * *", serde_json::json!({})),
    W::cron(R::CleanAuditLogs, "0 15 1 * * *", serde_json::json!({})),
    W::cron(R::CleanMergedUpdates, "0 0 2 * * *", serde_json::json!({})),
    W::cron(R::CleanGitRepos, "0 0 3 * * *", serde_json::json!({})),
    W::cron(R::CleanSessionLinks, "0 0 3 * * *", serde_json::json!({})),
    // Legacy blob cleanup jobs remain registered as disabled so `RegisteredStartup`
    // transitions deployed `scheduling_schedules` rows to `lifecycle = 'ended'` cleanly;
    // all blob reclamation runs through `RegisteredJob::BlobGc` (`nightly.blobGc`).
    W::cron(R::CleanOrphanedBlobs, "0 15 3 * * *", serde_json::json!({})).with_enabled(false),
    W::cron(R::CleanMultipartUploads, "0 30 3 * * *", serde_json::json!({})).with_enabled(false),
    W::cron(R::CleanCopilotBlobs, "0 45 3 * * *", serde_json::json!({})).with_enabled(false),
    W::cron(R::BlobGc, "0 15 3 * * *", serde_json::json!({})),
    W::cron(R::ReconcileStorage, "0 0 4 * * *", serde_json::json!({})),
    W::cron(R::CleanPdfExports, "0 15 4 * * *", serde_json::json!({})),
    W::cron(R::DocumentVersionDaily, "0 30 4 * * *", serde_json::json!({})),
    W::cron(R::DocumentVersionGc, "0 45 4 * * *", serde_json::json!({})),
    W::cron(R::CleanWorkspaceImports, "0 0 5 * * *", serde_json::json!({})),
    W::cron(R::ScanOrganizerIntegrity, "0 15 5 * * *", serde_json::json!({})),
    W::cron(R::CleanCopilotSessions, "0 30 1 * * *", serde_json::json!({})),
    W::cron(R::GenerateCopilotTitles, "0 45 1 * * *", serde_json::json!({})),
    W::interval(
      R::CountPendingUpdates,
      config.worker.polling.doc_maintenance_interval_ms,
      serde_json::json!({}),
    ),
    W::interval(
      R::FindEmptySummaries,
      config.worker.polling.doc_maintenance_interval_ms,
      serde_json::json!({}),
    ),
    W::interval(R::CaptureDocumentHistory, 30_000, serde_json::json!({})),
    W::interval(
      R::ReindexDocumentGraph,
      config.worker.polling.document_graph_reindex_interval_ms,
      serde_json::json!({
        "workspace_id":null,"limit":config.document_graph.max_reindex_batch,"workspace_limit":config.document_graph.max_catch_up_workspaces,"reason":"catch_up"
      }),
    ),
    W::interval(
      R::RecomputeDatabase,
      config.worker.polling.database_projection_interval_ms,
      serde_json::json!({
        "workspace_id":null,"limit":100,"database_limit":25,"reason":"catch_up"
      }),
    )
    .with_enabled(availability.database),
    W::interval(
      R::CaldavSync,
      config.worker.polling.caldav_sync_interval_ms,
      serde_json::json!({}),
    ),
    W::interval(
      R::GoogleCalendarSync,
      config.worker.polling.google_calendar_sync_interval_ms,
      serde_json::json!({}),
    )
    .with_enabled(availability.google_calendar_sync),
    W::cron(R::GoogleChannelRenewal, "0 0 2 * * *", serde_json::json!({}))
      .with_enabled(availability.google_channel_renewal),
    W::interval(
      R::IndexWorkspaces,
      config.worker.polling.indexer_auto_index_interval_ms,
      serde_json::json!({}),
    ),
    W::interval(
      R::ReconcileTemplates,
      config
        .template_registry
        .drift_scan_interval_seconds
        .saturating_mul(1000),
      serde_json::json!({}),
    ),
    W::cron(R::ScanTemplateDrift, "0 0 2 * * *", serde_json::json!({})),
  ];
  registered_workers.extend(crate::telemetry_worker::telemetry_schedules(
    config.telemetry.flush_interval_seconds,
  ));
  registered_workers.extend(
    crate::metrics_worker::metrics_schedules(config.metrics.flush_interval_seconds)
      .into_iter()
      .map(|worker| {
        let enabled = config.metrics.persistence_enabled || worker.job == R::MetricsRetention;
        worker.with_enabled(enabled)
      }),
  );
  registered_workers
}

/// Fail closed if any enabled registered worker targets an unregistered queue.
pub fn ensure_registered_worker_queues<'a>(
  workers: &[W],
  registered_queues: impl IntoIterator<Item = &'a str>,
) -> Result<(), String> {
  let queues: BTreeSet<&str> = registered_queues.into_iter().collect();
  for worker in workers {
    if worker.schedule.enabled && !queues.contains(worker.job.queue()) {
      return Err(format!(
        "enabled registered worker {:?} targets unregistered queue {}",
        worker.job,
        worker.job.queue()
      ));
    }
  }
  Ok(())
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn build_registered_workers_covers_inventory_and_gates_optional_handlers() {
    let config = AppConfig::configured_baseline().expect("test config");
    let workers = build_registered_workers(
      &config,
      RegisteredWorkerAvailability {
        database: false,
        google_calendar_sync: false,
        google_channel_renewal: false,
      },
    );

    let unique: BTreeSet<_> = workers.iter().map(|w| w.job).collect();
    assert_eq!(workers.len(), R::ALL.len());
    assert_eq!(unique.len(), R::ALL.len());

    let is_enabled = |job: R| {
      workers
        .iter()
        .find(|w| w.job == job)
        .expect("registered job present")
        .schedule
        .enabled
    };
    assert!(!is_enabled(R::RecomputeDatabase));
    assert!(!is_enabled(R::GoogleCalendarSync));
    assert!(!is_enabled(R::GoogleChannelRenewal));
    assert!(!is_enabled(R::CleanOrphanedBlobs));
    assert!(!is_enabled(R::CleanMultipartUploads));
    assert!(!is_enabled(R::CleanCopilotBlobs));
    assert!(is_enabled(R::BlobGc));
    assert!(is_enabled(R::CaldavSync));
    assert!(is_enabled(R::IndexWorkspaces));

    // Only queues whose handlers are actually registered are present.
    let registered_queues = [
      "caldav-sync",
      "copilot",
      "doc",
      "document-graph",
      "indexer",
      "metrics-flush",
      "nightly",
      "telemetry-flush",
      "template-registry",
    ];
    assert!(ensure_registered_worker_queues(&workers, registered_queues).is_ok());
  }

  #[test]
  fn ensure_registered_worker_queues_rejects_enabled_unconsumed_queue() {
    let config = AppConfig::configured_baseline().expect("test config");
    let workers = build_registered_workers(
      &config,
      RegisteredWorkerAvailability {
        database: true,
        google_calendar_sync: true,
        google_channel_renewal: false,
      },
    );

    let err = ensure_registered_worker_queues(
      &workers,
      [
        "caldav-sync",
        "copilot",
        "database",
        "doc",
        "document-graph",
        "indexer",
        "metrics-flush",
        "nightly",
        "telemetry-flush",
        "template-registry",
      ],
    )
    .expect_err("enabled GoogleCalendarSync without handler must fail closed");
    assert!(err.contains("google-calendar-sync"), "unexpected error: {err}");
  }
}
