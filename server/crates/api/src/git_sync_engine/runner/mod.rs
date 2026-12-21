// SPDX-License-Identifier: AGPL-3.0-or-later
//! Top-level Git Sync pipeline coordinator — the single entry point called by
//! `GitSyncQueueHandler`.
//!
//! # Sync pipeline
//!
//! ```text
//!  1. `admission`    — Acquire repository + profile + physical mirror guards,
//!                      claim the durable run intent, validate policy/scope/
//!                      credentials/disk, prepare the mirror, record
//!                      `commit_before` -> `PreparedSyncContext`.
//!  2. `planning`     — Load DB + Git state fail-closed (`LoadedSyncState`),
//!                      reconcile documents & files, claim partial-sync batch,
//!                      prepare inbound document payloads via
//!                      `GitSyncDocumentCodec` (Markdown, Office,
//!                      `binary_document` Attachment Pages) and derived
//!                      overviews/manifest -> `PreparedSyncPlan`.
//!  3. `execution`    — Apply Git working-tree writes/deletes, stage inbound
//!                      blob objects under the durable promotion ledger,
//!                      assemble and validate `GitSyncRunFinalizationDraft`,
//!                      re-verify live authorization -> `ExecutedSyncWork`.
//!  4. `commit_stage` — Commit/push and prove remote ref equality, execute
//!                      atomic `commit_post_push` (handling lost acks and
//!                      reconciliation markers), clean committed blob stages,
//!                      invalidate status cache, return summary JSON.
//! ```
//!
//! Startup and periodic crash recovery live in [`recovery`].

mod admission;
mod commit_stage;
mod execution;
mod planning;
mod recovery;

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use sqlx::PgPool;
use tracing::{debug, error, instrument, warn};
use uuid::Uuid;

use myoxus_application::git_sync::backend::GitRepositoryPort;
use myoxus_application::git_sync::{GitSyncCoordinationError, GitSyncRepositoryCoordination, GitSyncRepositoryScope};
use myoxus_application::ports::{BlobStoragePort, RedisPort};
use myoxus_domain::git_sync::{GitSyncRun, GitSyncRunSource, SyncDirection};
use myoxus_infrastructure::git_sync::{
  Git2Adapter, GitSyncNativeOwnership, MirrorLockError, PgGitSyncRepositoryCoordination, SqlxGitSyncStore,
};

use super::{error::SyncError, locking, persist};

pub use recovery::reconcile_stale_running_runs;

/// Configuration passed to the runner from the worker handler.
#[derive(Clone)]
pub struct RunnerConfig {
  /// Same native reader used by Web/Public, injected from initialized services.
  /// Outbound publication fails closed when unavailable.
  pub overview_service: Option<myoxus_application::workspace_overview::WorkspaceOverviewService>,
  /// Public origin used for canonical document-reference URLs.
  pub server_origin: String,
  /// Base directory for cloned repositories.
  pub repo_base_dir: PathBuf,
  /// Static Git-Sync policy from YAML/ENV; DB overrides are resolved at run time.
  pub static_policy: crate::config::GitSyncPolicyConfig,
  /// Universal live configuration snapshot shared with request handlers.
  pub config_overrides: Arc<tokio::sync::RwLock<crate::config_reload::ConfigOverrides>>,
  /// Server's crypto.private_key for credential decryption.
  pub crypto_key: String,
  /// Timeout in seconds for git network operations (clone, fetch, push).
  pub network_timeout_secs: u64,
  /// Timeout in seconds for git local operations (checkout, commit).
  pub local_timeout_secs: u64,
  /// Maximum number of document/Markdown actions claimed from a durable
  /// partial-sync session per run. `0` keeps the run unlimited.
  ///
  /// The loader still compares the full state; this limit is applied only to
  /// mutating doc actions so batches can continue without hiding conflicts or
  /// starving pending session items.
  pub max_docs_per_sync: usize,
  /// Positive shallow clone/fetch depth for network remotes.
  ///
  /// `0` is rejected by configuration validation. Local test remotes may still
  /// be cloned fully because libgit2 cannot shallow-fetch local transports.
  pub clone_depth: u32,
  /// Maximum push retry attempts before failing.
  pub push_max_retries: u32,
  /// Git commit author name for sync commits.
  pub commit_author_name: String,
  /// Git commit author email for sync commits.
  pub commit_author_email: String,
  /// Number of docs above which Yjs conversion switches to parallel mode.
  pub parallel_conversion_threshold: usize,
  /// Maximum total size in MB for all local git mirror repos. 0 = unlimited.
  pub max_mirror_storage_mb: u64,
  /// Minimum free disk space in MB required before clone/fetch.
  pub min_free_disk_mb: u64,
  /// TTL for the per-profile distributed sync lock in Redis.
  /// Must cover the max expected sync wall-clock; defaults to 300s.
  pub lock_ttl_seconds: u64,
  /// Required lock-role Redis adapter for profile leases and stale-run inspection.
  pub lock_redis: Arc<dyn RedisPort>,
  /// Cache-role Redis adapter, or the established session-role fallback, used
  /// only for Git status cache invalidation.
  pub cache_redis: Arc<dyn RedisPort>,
  /// Redis namespace for cache key construction.
  pub redis_namespace: String,
  /// Fallback MIME allowlist from startup config (used when DB has no override).
  pub mime_allowlist_admin: Vec<String>,
  /// Fallback MIME blocklist from startup config (used when DB has no override).
  pub mime_blocklist_admin: Vec<String>,
  /// Fallback MIME validation mode from startup config ("strict" or "warn").
  pub mime_validation_mode: String,
}

impl fmt::Debug for RunnerConfig {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.debug_struct("RunnerConfig")
      .field("repo_base_dir", &self.repo_base_dir)
      .field("network_timeout_secs", &self.network_timeout_secs)
      .field("local_timeout_secs", &self.local_timeout_secs)
      .field("max_docs_per_sync", &self.max_docs_per_sync)
      .field("clone_depth", &self.clone_depth)
      .field("push_max_retries", &self.push_max_retries)
      .field("parallel_conversion_threshold", &self.parallel_conversion_threshold)
      .field("max_mirror_storage_mb", &self.max_mirror_storage_mb)
      .field("min_free_disk_mb", &self.min_free_disk_mb)
      .field("lock_ttl_seconds", &self.lock_ttl_seconds)
      .field("lock_redis", &"...")
      .field("cache_redis", &"...")
      .finish()
  }
}

impl Default for RunnerConfig {
  fn default() -> Self {
    Self {
      overview_service: None,
      repo_base_dir: std::env::temp_dir().join("myoxus-git-sync"),
      server_origin: "https://myoxus.test".to_string(),
      static_policy: crate::config::GitSyncPolicyConfig::default(),
      config_overrides: Arc::new(tokio::sync::RwLock::new(
        crate::config_reload::ConfigOverrides::default(),
      )),
      crypto_key: String::new(),
      network_timeout_secs: 120,
      local_timeout_secs: 30,
      max_docs_per_sync: 0,
      clone_depth: 1,
      push_max_retries: 1,
      commit_author_name: "Myoxus Sync".to_string(),
      commit_author_email: "sync@myoxus.local".to_string(),
      parallel_conversion_threshold: 10,
      max_mirror_storage_mb: 1024,
      min_free_disk_mb: 500,
      lock_ttl_seconds: 300,
      lock_redis: Arc::new(myoxus_infrastructure::redis::InMemoryRedisAdapter::new(
        "myoxus:git-sync-test-lock",
      )),
      cache_redis: Arc::new(myoxus_infrastructure::redis::InMemoryRedisAdapter::new(
        "myoxus:git-sync-test-cache",
      )),
      redis_namespace: "myoxus".to_string(),
      mime_allowlist_admin: Vec::new(),
      mime_blocklist_admin: Vec::new(),
      mime_validation_mode: "warn".to_string(),
    }
  }
}

impl RunnerConfig {
  pub async fn effective_policy(&self) -> Result<super::policy::EffectiveGitSyncPolicy, String> {
    let overrides = self.config_overrides.read().await;
    super::policy::resolve_git_sync_policy(&self.static_policy, &overrides.overrides)
  }
}

/// Counters for the file sync pipeline, reported in the run summary JSON.
#[derive(Debug, Default)]
pub struct FileRunCounters {
  pub pulled: usize,
  pub pushed: usize,
  pub deleted: usize,
  pub conflicted: usize,
  pub denied: usize,
  pub errors: usize,
}

/// Shared runtime services threaded across pipeline stages.
pub(super) struct RunnerServices<'a> {
  pub pool: &'a PgPool,
  pub store: SqlxGitSyncStore,
  pub config: &'a RunnerConfig,
  pub locks: &'a locking::ProfileLocks,
  pub blob_storage: &'a dyn BlobStoragePort,
  pub git_repo: &'a dyn GitRepositoryPort,
}

/// Immutable trigger identity for one admitted sync attempt.
pub(super) struct SyncTrigger<'a> {
  pub profile_id: Uuid,
  pub run_id: Uuid,
  pub queue_job_id: &'a str,
  pub direction: SyncDirection,
  pub trigger_source: GitSyncRunSource,
}

/// Retains the physical mirror, distributed profile, and repository locks for
/// the exact lifetime of a native Git operation.
///
/// Rust drops struct fields in declaration order (top to bottom), so fields are
/// ordered in reverse acquisition order (`_mirror`, `_profile`, `_repository`)
/// to release locks strictly LIFO, matching `ConflictOperationOwnership`.
pub(super) struct RunnerOperationOwnership {
  pub _mirror: Arc<myoxus_infrastructure::git_sync::MirrorDirectoryGuard>,
  pub _profile: Arc<locking::ProfileLockGuard>,
  pub _repository: Arc<GitSyncNativeOwnership>,
}

impl fmt::Debug for RunnerOperationOwnership {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_str("RunnerOperationOwnership")
  }
}

pub(super) fn mirror_lock_error(error: MirrorLockError, profile_id: Uuid, phase: &'static str) -> SyncError {
  match error {
    MirrorLockError::Busy => SyncError::AlreadySyncing(profile_id),
    MirrorLockError::Unsafe(message) => SyncError::permanent(message, profile_id, phase),
    MirrorLockError::Filesystem(error) => {
      SyncError::retryable(format!("physical mirror lock unavailable: {error}"), profile_id, phase)
    }
  }
}

pub(super) fn repository_guard_error(error: GitSyncCoordinationError, profile_id: Uuid) -> SyncError {
  match error {
    GitSyncCoordinationError::Busy | GitSyncCoordinationError::Unavailable => {
      SyncError::retryable(error.to_string(), profile_id, "repository_guard")
    }
    GitSyncCoordinationError::InvalidScope | GitSyncCoordinationError::Lost => {
      SyncError::permanent(error.to_string(), profile_id, "repository_guard")
    }
  }
}

/// Execute a complete sync run.
///
/// This is the single entry point called by the `GitSyncQueueHandler`.
/// It orchestrates the full lifecycle: admission -> planning -> execution ->
/// remote commit & atomic finalization.
#[instrument(skip(pool, config, locks, blob_storage), fields(%profile_id, %run_id))]
#[expect(
  clippy::too_many_arguments,
  reason = "public worker entrypoint preserves its established capability and trigger parameters"
)]
pub async fn run_sync(
  pool: &PgPool,
  config: &RunnerConfig,
  locks: &locking::ProfileLocks,
  blob_storage: &dyn BlobStoragePort,
  profile_id: Uuid,
  run_id: Uuid,
  queue_job_id: &str,
  direction: SyncDirection,
  trigger_source: GitSyncRunSource,
) -> Result<serde_json::Value, SyncError> {
  // Queue delivery may outlive terminal SQL history. A missing durable intent
  // is a no-op, never permission to reconstruct work or touch the repository.
  match SqlxGitSyncStore::new(pool.clone()).get_run(run_id).await {
    Ok(_) => {}
    Err(myoxus_infrastructure::git_sync::GitSyncStoreError::NotFound) => {
      return Ok(serde_json::json!({"runId":run_id,"status":"Skipped","reason":"run_missing"}));
    }
    Err(error) => {
      return Err(SyncError::database(
        format!("load durable run intent: {error}"),
        "run_admission",
      ));
    }
  }
  let effective_policy = config.effective_policy().await.ok();
  let ssh_host_key_policy = effective_policy
    .as_ref()
    .map(|policy| policy.ssh_host_key_policy)
    .unwrap_or(config.static_policy.ssh_host_key_policy);
  let https_certificate_policy = effective_policy
    .as_ref()
    .map(|policy| policy.https_certificate_policy)
    .unwrap_or(config.static_policy.https_certificate_policy);
  let allowed_hosts = effective_policy
    .map(|policy| policy.allowed_hosts.into_iter().collect::<Vec<_>>())
    .unwrap_or_else(|| config.static_policy.allowed_hosts.clone());
  let git_repo = Git2Adapter::with_config(
    config.network_timeout_secs,
    config.local_timeout_secs,
    config.clone_depth,
  )
  .with_ssh_host_key_policy(pool.clone(), ssh_host_key_policy, "sync_run", None)
  .with_https_certificate_policy(https_certificate_policy, allowed_hosts);

  let services = RunnerServices {
    pool,
    store: SqlxGitSyncStore::new(pool.clone()),
    config,
    locks,
    blob_storage,
    git_repo: &git_repo,
  };
  let trigger = SyncTrigger {
    profile_id,
    run_id,
    queue_job_id,
    direction,
    trigger_source,
  };
  run_sync_pipeline(&services, &trigger).await
}

/// Execute a sync run using an injected Git backend.
///
/// Production calls [`run_sync`], which wires the single supported
/// [`Git2Adapter`]. Tests use this seam to exercise the full runner without
/// weakening production URL validation or introducing local `file://` profiles.
#[doc(hidden)]
#[instrument(skip(pool, config, locks, blob_storage, git_repo), fields(%profile_id, %run_id))]
pub async fn run_sync_with_git_repo(
  pool: &PgPool,
  config: &RunnerConfig,
  locks: &locking::ProfileLocks,
  blob_storage: &dyn BlobStoragePort,
  git_repo: &dyn GitRepositoryPort,
  profile_id: Uuid,
  run_id: Uuid,
) -> Result<serde_json::Value, SyncError> {
  let store = SqlxGitSyncStore::new(pool.clone());
  let run = store
    .get_run(run_id)
    .await
    .map_err(|error| SyncError::permanent(format!("load run admission: {error}"), profile_id, "run_admission"))?;
  let job_id = run
    .job_id
    .clone()
    .ok_or_else(|| SyncError::permanent("run has no persisted queue job id", profile_id, "run_admission"))?;
  let services = RunnerServices {
    pool,
    store,
    config,
    locks,
    blob_storage,
    git_repo,
  };
  let trigger = SyncTrigger {
    profile_id,
    run_id,
    queue_job_id: &job_id,
    direction: run.direction,
    trigger_source: run.trigger_source,
  };
  run_sync_pipeline(&services, &trigger).await
}

async fn run_sync_pipeline(
  services: &RunnerServices<'_>,
  trigger: &SyncTrigger<'_>,
) -> Result<serde_json::Value, SyncError> {
  let initial_profile = services.store.get_profile(trigger.profile_id).await.map_err(|error| {
    SyncError::permanent(
      format!("load repository scope: {error}"),
      trigger.profile_id,
      "repository_guard",
    )
  })?;
  let scope = GitSyncRepositoryScope::new(&initial_profile.repo_url, &initial_profile.branch)
    .map_err(|error| repository_guard_error(error, trigger.profile_id))?;
  let coordinator = PgGitSyncRepositoryCoordination::new(services.pool.clone());
  let repository_guard = coordinator
    .acquire(&scope)
    .await
    .map_err(|error| repository_guard_error(error, trigger.profile_id))?;
  let repository_guard = GitSyncNativeOwnership::new(repository_guard);

  let result = async {
    let ctx = admission::admit_sync_run(
      services,
      trigger,
      &scope,
      initial_profile.scope_revision,
      &repository_guard,
    )
    .await?;
    let plan = planning::load_and_plan_sync(services, ctx).await?;
    let work = execution::execute_sync_plan(services, plan).await?;
    commit_stage::commit_and_finalize(services, work, &repository_guard).await
  }
  .await;

  if result.is_ok() {
    repository_guard
      .ensure_owned()
      .await
      .map_err(|error| repository_guard_error(error, trigger.profile_id))?;
  }
  result
}

pub(super) async fn persist_attempt_error(
  store: &SqlxGitSyncStore,
  run: &mut GitSyncRun,
  queue_job_id: &str,
  error: &SyncError,
  conflicts_found: i32,
) -> Result<(), SyncError> {
  if error.is_retryable() {
    warn!(
      run_id = %run.id,
      profile_id = %run.profile_id,
      queue_job_id,
      phase = error.phase(),
      retryable = true,
      error_class = ?error.to_error_class(),
      conflicts_found,
      error = %error,
      "git_sync.attempt_failed"
    );
    match store
      .release_run_for_retry(run.id, queue_job_id, &error.to_string(), error.to_error_class())
      .await
    {
      Ok(true) => {
        run.status = myoxus_domain::git_sync::RunStatus::Pending;
        run.error_message = Some(error.to_string());
        run.error_class = Some(error.to_error_class());
        return Ok(());
      }
      Ok(false) => {}
      Err(store_error) => {
        error!(run_id = %run.id, error = %store_error, "failed to release retryable Git-Sync run");
      }
    }
    persist::finalize_run(
      store,
      run,
      persist::RunFinalizationOutcome::failed(
        conflicts_found,
        format!("retry state persistence failed after: {error}"),
        myoxus_domain::git_sync::ErrorClass::InternalError,
      ),
    )
    .await?;
    return Err(SyncError::permanent(
      format!("could not persist retryable run state after: {error}"),
      run.profile_id,
      "retry_state",
    ));
  }

  error!(
    run_id = %run.id,
    profile_id = %run.profile_id,
    queue_job_id,
    phase = error.phase(),
    retryable = false,
    error_class = ?error.to_error_class(),
    conflicts_found,
    error = %error,
    "git_sync.attempt_failed"
  );
  persist::finalize_run(
    store,
    run,
    persist::RunFinalizationOutcome::failed(conflicts_found, error.to_string(), error.to_error_class()),
  )
  .await?;
  Ok(())
}

pub(super) async fn persist_post_push_failure(
  store: &SqlxGitSyncStore,
  run: &mut GitSyncRun,
  queue_job_id: &str,
  failure: &SyncError,
  conflicts_found: i32,
  pushed_remote_oid: Option<&str>,
) -> Result<(), SyncError> {
  let Some(observed_remote_oid) = pushed_remote_oid else {
    return persist_attempt_error(store, run, queue_job_id, failure, conflicts_found).await;
  };
  let reason = failure.to_string();
  match store
    .mark_reconciliation_required(run, queue_job_id, observed_remote_oid, &reason)
    .await
  {
    Ok(true) => {
      run.status = myoxus_domain::git_sync::RunStatus::Failed;
      run.finished_at = Some(chrono::Utc::now());
      run.commit_after = None;
      run.observed_remote_oid = Some(observed_remote_oid.to_string());
      run.reconciliation_required = true;
      run.reconciliation_reason = Some(reason.clone());
      run.error_message = Some(reason);
      run.error_class = Some(myoxus_domain::git_sync::ErrorClass::InternalError);
      error!(
        run_id = %run.id,
        profile_id = %run.profile_id,
        %observed_remote_oid,
        "remote moved but Git-Sync finalization failed; reconciliation recorded"
      );
      Ok(())
    }
    Ok(false) => Err(SyncError::permanent(
      format!(
        "remote moved to {observed_remote_oid}, but reconciliation marker did not match the running job after: {failure}"
      ),
      run.profile_id,
      "record_reconciliation",
    )),
    Err(store_error) => Err(SyncError::permanent(
      format!(
        "remote moved to {observed_remote_oid}, but reconciliation marker could not be persisted after {failure}: {store_error}"
      ),
      run.profile_id,
      "record_reconciliation",
    )),
  }
}

/// P38-E-01: Invalidate the git sync status Redis cache for a workspace.
///
/// Called after every sync run finalization so the `gitSyncStatus` resolver
/// fetches fresh counts on the next query.
pub(super) async fn invalidate_git_status_cache(config: &RunnerConfig, workspace_id: Uuid) {
  let cache = myoxus_infrastructure::quota_cache::QuotaCache::new(config.cache_redis.clone(), &config.redis_namespace);
  cache.invalidate_git_status(workspace_id).await;
  debug!(workspace_id = %workspace_id, "invalidated git_status cache after sync run");
}
