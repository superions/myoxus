// SPDX-License-Identifier: AGPL-3.0-or-later
//! Startup and periodic crash recovery for abandoned `Running` runs and
//! uncommitted durable blob promotion records.

use std::sync::Arc;

use sqlx::PgPool;
use tracing::{debug, error, instrument, warn};

use myoxus_application::git_sync::backend::{
  GitOperationGuard, GitRepositoryPort, HttpsCertificatePolicy, SshHostKeyPolicy,
};
use myoxus_application::git_sync::{GitSyncRepositoryCoordination, GitSyncRepositoryScope};
use myoxus_application::ports::{BlobStoragePort, PortError};
use myoxus_domain::git_sync::GitSyncRun;
use myoxus_infrastructure::git_sync::{
  Git2Adapter, GitSyncNativeOwnership, MirrorDirectoryGuard, MirrorLockError, PgGitSyncRepositoryCoordination,
  SqlxGitSyncStore, acquire_profile_mirror,
};

use super::super::{credential, error::SyncError, locking, repo};
use super::{RunnerConfig, RunnerOperationOwnership, repository_guard_error};

struct StaleRunInspectionContext<'a> {
  store: &'a SqlxGitSyncStore,
  pool: &'a PgPool,
  config: &'a RunnerConfig,
  run: &'a GitSyncRun,
  job_id: &'a str,
  ssh_host_key_policy: SshHostKeyPolicy,
  https_certificate_policy: HttpsCertificatePolicy,
  allowed_hosts: Vec<String>,
  profile_guard: Arc<locking::ProfileLockGuard>,
  mirror_guard: Arc<MirrorDirectoryGuard>,
  scope: &'a GitSyncRepositoryScope,
  scope_revision: i64,
  repository_guard: &'a Arc<GitSyncNativeOwnership>,
}

/// Recover process-abandoned `Running` rows at startup and on the periodic
/// reconciliation interval.
///
/// Repository ownership precedes the distributed profile lock so this pass
/// cannot classify a run still active on another server or CLI writer. The
/// authenticated remote ref is then compared with the source OID persisted
/// before working-tree mutation: unchanged remotes produce an ordinary failed
/// run; changed or unknown source state produces an explicit reconciliation
/// marker.
#[instrument(skip(pool, config, locks, blob_storage))]
pub async fn reconcile_stale_running_runs(
  pool: &PgPool,
  config: &RunnerConfig,
  locks: &locking::ProfileLocks,
  blob_storage: &dyn BlobStoragePort,
) {
  let store = SqlxGitSyncStore::new(pool.clone());
  let stale_after_seconds = config
    .lock_ttl_seconds
    .saturating_mul(2)
    .max(
      config
        .network_timeout_secs
        .saturating_add(config.local_timeout_secs)
        .saturating_mul(2),
    )
    .max(900);
  let cutoff = chrono::Utc::now() - chrono::Duration::seconds(stale_after_seconds as i64);
  let stale_runs = match store.list_stale_running_runs(cutoff, 100).await {
    Ok(runs) => runs,
    Err(error) => {
      warn!(%error, "could not inspect stale Git-Sync runs during startup");
      Vec::new()
    }
  };
  let effective_policy = match config.effective_policy().await {
    Ok(policy) => policy,
    Err(error) => {
      warn!(%error, "stale Git-Sync runs remain untouched because effective policy is unavailable");
      recover_blob_promotions(&store, blob_storage, cutoff).await;
      return;
    }
  };
  let ssh_host_key_policy = effective_policy.ssh_host_key_policy;
  let https_certificate_policy = effective_policy.https_certificate_policy;
  let allowed_hosts = effective_policy.allowed_hosts.into_iter().collect::<Vec<_>>();

  for run in stale_runs {
    let Some(job_id) = run.job_id.as_deref() else {
      error!(run_id = %run.id, profile_id = %run.profile_id, "stale Git-Sync run has no queue job identity");
      continue;
    };
    let inspection_lock_ttl = config
      .lock_ttl_seconds
      .max(config.network_timeout_secs.saturating_mul(2))
      .saturating_add(config.local_timeout_secs)
      .saturating_add(60);
    let initial_profile = match store.get_profile(run.profile_id).await {
      Ok(profile) => profile,
      Err(error) => {
        warn!(run_id = %run.id, %error, "stale-run profile unavailable before branch coordination");
        continue;
      }
    };
    let scope = match GitSyncRepositoryScope::new(&initial_profile.repo_url, &initial_profile.branch) {
      Ok(scope) => scope,
      Err(error) => {
        warn!(run_id = %run.id, %error, "stale-run scope invalid");
        continue;
      }
    };
    let repository_guard = match PgGitSyncRepositoryCoordination::new(pool.clone()).acquire(&scope).await {
      Ok(guard) => GitSyncNativeOwnership::new(guard),
      Err(error) => {
        warn!(run_id = %run.id, %error, "stale-run branch is unavailable for inspection");
        continue;
      }
    };
    let profile_guard = match locking::acquire(locks, run.profile_id, &config.lock_redis, inspection_lock_ttl).await {
      Ok(guard) => Arc::new(guard),
      Err(SyncError::AlreadySyncing(_)) => {
        debug!(run_id = %run.id, profile_id = %run.profile_id, "stale-run inspection skipped because another server owns the profile lock");
        continue;
      }
      Err(error) => {
        warn!(run_id = %run.id, profile_id = %run.profile_id, %error, "stale-run inspection skipped because distributed lock state is unavailable");
        continue;
      }
    };
    let mirror_guard = match acquire_profile_mirror(&config.repo_base_dir, run.profile_id).await {
      Ok(guard) => Arc::new(guard),
      Err(MirrorLockError::Busy) => {
        debug!(run_id = %run.id, profile_id = %run.profile_id, "stale-run inspection skipped because native mirror work is still active");
        continue;
      }
      Err(error) => {
        warn!(run_id = %run.id, profile_id = %run.profile_id, %error, "stale-run inspection skipped because physical mirror ownership cannot be verified");
        continue;
      }
    };

    let ctx = StaleRunInspectionContext {
      store: &store,
      pool,
      config,
      run: &run,
      job_id,
      ssh_host_key_policy,
      https_certificate_policy,
      allowed_hosts: allowed_hosts.clone(),
      profile_guard,
      mirror_guard,
      scope: &scope,
      scope_revision: initial_profile.scope_revision,
      repository_guard: &repository_guard,
    };
    if let Err(error) = reconcile_one_stale_running_run(ctx).await {
      warn!(run_id = %run.id, profile_id = %run.profile_id, %error, "stale Git-Sync run remains for operator reconciliation");
    }
  }
  recover_blob_promotions(&store, blob_storage, cutoff).await;
}

/// Reclaim aged durable `git_sync_blob_promotions` entries across both
/// run-scoped (`run_id IS NOT NULL`) and conflict-resolution (`run_id IS NULL`)
/// promotions: always remove temporary staging objects first, then delete
/// committed rows only with `db_committed = true` or atomically reclaim
/// uncommitted rows (including mid-write `NULL` crashes and sibling ownership
/// transfer) via [`SqlxGitSyncStore::reclaim_uncommitted_blob_promotion`].
async fn recover_blob_promotions(
  store: &SqlxGitSyncStore,
  blob_storage: &dyn BlobStoragePort,
  older_than: chrono::DateTime<chrono::Utc>,
) {
  let promotions = match store.list_recoverable_blob_promotions(older_than, 100).await {
    Ok(promotions) => promotions,
    Err(error) => {
      warn!(%error, "could not inspect durable Git-Sync blob promotions");
      return;
    }
  };
  for promotion in promotions {
    match blob_storage.delete_blob(&promotion.stage_key).await {
      Ok(()) | Err(PortError::NotFound(_)) => {}
      Err(error) => {
        warn!(
          promotion_id = %promotion.id,
          stage_key = %promotion.stage_key,
          %error,
          "failed to recover Git-Sync blob stage"
        );
        continue;
      }
    }
    if promotion.db_committed {
      if let Err(error) = store.delete_committed_blob_promotion_records(&[promotion.id]).await {
        warn!(
          promotion_id = %promotion.id,
          %error,
          "failed to remove recovered committed blob promotion ledger"
        );
      }
    } else if let Err(error) = store
      .reclaim_uncommitted_blob_promotion(blob_storage, promotion.id, &promotion.final_key)
      .await
    {
      warn!(
        promotion_id = %promotion.id,
        %error,
        "failed to reclaim uncommitted Git-Sync blob promotion"
      );
    }
  }
}

/// Inspect one abandoned `Running` run against authenticated remote truth,
/// finalizing or flagging it for reconciliation without leaking credentials.
#[instrument(skip_all, fields(run_id = %ctx.run.id, profile_id = %ctx.run.profile_id))]
async fn reconcile_one_stale_running_run(ctx: StaleRunInspectionContext<'_>) -> Result<(), SyncError> {
  let StaleRunInspectionContext {
    store,
    pool,
    config,
    run,
    job_id,
    ssh_host_key_policy,
    https_certificate_policy,
    allowed_hosts,
    profile_guard,
    mirror_guard,
    scope,
    scope_revision,
    repository_guard,
  } = ctx;

  let profile = store.get_profile(run.profile_id).await.map_err(|error| {
    SyncError::permanent(
      format!("load stale-run profile: {error}"),
      run.profile_id,
      "stale_run_reconciliation",
    )
  })?;
  if !scope.matches(&profile.repo_url, &profile.branch) || profile.scope_revision != scope_revision {
    return Err(SyncError::permanent(
      "stale-run branch changed before inspection",
      run.profile_id,
      "stale_run_reconciliation",
    ));
  }
  let credential_id = profile.credential_id.ok_or_else(|| {
    SyncError::permanent(
      "stale-run profile has no credential",
      run.profile_id,
      "stale_run_reconciliation",
    )
  })?;
  let encrypted = store
    .get_credential_encrypted_data(credential_id)
    .await
    .map_err(|error| {
      SyncError::permanent(
        format!("load stale-run credential: {error}"),
        run.profile_id,
        "stale_run_reconciliation",
      )
    })?;
  let credential_json = credential::decrypt(&config.crypto_key, &encrypted)?;
  let auth = credential::build_auth(run.profile_id, profile.auth_method, &credential_json)?;
  let git_repo = Git2Adapter::with_config(
    config.network_timeout_secs,
    config.local_timeout_secs,
    config.clone_depth,
  )
  .with_ssh_host_key_policy(pool.clone(), ssh_host_key_policy, "stale_run_reconciliation", None)
  .with_https_certificate_policy(https_certificate_policy, allowed_hosts);
  let operation_guard: Arc<dyn GitOperationGuard> = Arc::new(RunnerOperationOwnership {
    _mirror: mirror_guard,
    _profile: Arc::clone(&profile_guard),
    _repository: Arc::clone(repository_guard),
  });
  git_repo
    .retain_operation_guard(operation_guard)
    .await
    .map_err(|error| {
      SyncError::from_git_error(error, "retain stale-run mirror ownership", "stale_run_reconciliation")
    })?;
  let max_storage_mb = match profile.max_mirror_storage_mb {
    Some(limit) if limit >= 0 => limit as u64,
    Some(limit) => {
      return Err(SyncError::permanent(
        format!("invalid max_mirror_storage_mb override: {limit}"),
        profile.id,
        "stale_run_reconciliation",
      ));
    }
    None => config.max_mirror_storage_mb,
  };
  let ensure_owned = |phase| profile_guard.ensure_owned(phase);
  let remote_oid = repo::prepare_remote_observation(
    &git_repo,
    &profile,
    &auth,
    &config.repo_base_dir,
    repo::MirrorMaterializationContext {
      attempt_id: run.id,
      max_storage_mb,
      min_free_disk_mb: config.min_free_disk_mb,
    },
    &ensure_owned,
  )
  .await?;
  profile_guard.ensure_owned("stale_run_reconciliation")?;
  repository_guard
    .ensure_owned()
    .await
    .map_err(|error| repository_guard_error(error, run.profile_id))?;
  let source_unchanged = run.commit_before.as_deref() == Some(remote_oid.as_str());
  let reason = if source_unchanged {
    "stale Running run recovered at startup; authenticated remote remained at the recorded source revision"
  } else {
    "stale Running run recovered at startup; authenticated remote differs from or cannot be compared with the recorded source revision"
  };
  let updated = if source_unchanged {
    store
      .fail_stale_running_run_without_remote_change(run.id, run.profile_id, job_id, &remote_oid, reason)
      .await
  } else {
    store
      .mark_reconciliation_required(run, job_id, &remote_oid, reason)
      .await
  }
  .map_err(|error| {
    SyncError::permanent(
      format!("persist stale-run classification: {error}"),
      run.profile_id,
      "stale_run_reconciliation",
    )
  })?;
  if !updated {
    return Err(SyncError::permanent(
      "stale run changed while startup reconciliation was in progress",
      run.profile_id,
      "stale_run_reconciliation",
    ));
  }
  repository_guard
    .ensure_owned()
    .await
    .map_err(|error| repository_guard_error(error, run.profile_id))?;
  warn!(
    run_id = %run.id,
    profile_id = %run.profile_id,
    %remote_oid,
    reconciliation_required = !source_unchanged,
    "stale Git-Sync run classified"
  );
  Ok(())
}
