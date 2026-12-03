// SPDX-License-Identifier: AGPL-3.0-or-later
//! Git Sync pending-run dispatcher loop and direction parser.

// ─── Native Git intent recovery and delivery ────────────────────────────────

pub async fn run_git_sync_pending_dispatcher(
  pool: sqlx::PgPool,
  redis_queue: myoxus_worker::RedisQueue,
  runner_config: crate::git_sync_engine::runner::RunnerConfig,
  mut shutdown: tokio::sync::watch::Receiver<bool>,
) {
  let store = myoxus_infrastructure::git_sync::SqlxGitSyncStore::new(pool);
  tracing::info!("git-sync pending dispatcher started");
  loop {
    tokio::select! {
      _ = shutdown.changed() => {
        if *shutdown.borrow() {
          tracing::info!("git-sync pending dispatcher shutting down");
          break;
        }
      }
      _ = tokio::time::sleep(std::time::Duration::from_secs(1)) => {
        // History capture is durable data-driven intent, not a clock rule.
        // Recover receipts held behind busy Runs through this existing native
        // dispatcher, independently of the retired automatic timing branches.
        match runner_config.effective_policy().await {
          Ok(policy)=>if let Err(error)=store.drain_history_capture_intents(&policy.lifecycle_policy(),100).await{
            tracing::warn!(%error,"git-sync history intent recovery unavailable");
          },
          Err(_)=>tracing::warn!("git-sync history intent policy unavailable"),
        }
        match crate::git_sync_engine::dispatch::dispatch_pending_runs(&redis_queue, &store, 100).await {
          Ok(pass) if pass.attempted == 0 => {}
          Ok(pass) => {
            if !pass.failures.is_empty() {
              tracing::warn!(
                attempted = pass.attempted,
                acknowledged = pass.acknowledged,
                failures = ?pass.failures,
                "git-sync pending dispatch pass completed with isolated failures"
              );
            } else {
              tracing::debug!(
                attempted = pass.attempted,
                acknowledged = pass.acknowledged,
                "git-sync pending runs dispatched"
              );
            }
          }
          Err(error) => tracing::warn!(%error, "git-sync pending dispatch pass failed"),
        }
      }
    }
  }
}

pub fn parse_git_sync_direction(
  value: &str,
) -> Result<myoxus_domain::git_sync::SyncDirection, Box<dyn std::error::Error + Send + Sync>> {
  match value {
    "Bidirectional" => Ok(myoxus_domain::git_sync::SyncDirection::Bidirectional),
    "MyoxusToGit" => Ok(myoxus_domain::git_sync::SyncDirection::MyoxusToGit),
    "GitToMyoxus" => Ok(myoxus_domain::git_sync::SyncDirection::GitToMyoxus),
    other => Err(format!("invalid persisted Git-Sync direction: {other}").into()),
  }
}
