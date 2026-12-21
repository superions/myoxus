// SPDX-License-Identifier: AGPL-3.0-or-later
//! Stage 1 (Admission): lock acquisition, durable run claim, policy/scope/
//! credential/disk preflights, mirror preparation, and `commit_before` capture.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use tracing::{instrument, trace, warn};
use uuid::Uuid;

use myoxus_application::git_sync::GitSyncRepositoryScope;
use myoxus_application::git_sync::backend::{GitAuth, GitOperationGuard};
use myoxus_application::git_sync::export::GitSyncWriterScope;
use myoxus_domain::git_sync::{ErrorClass, GitSyncProfile, GitSyncRun, GitSyncRunSource};
use myoxus_infrastructure::disk;
use myoxus_infrastructure::git_sync::{GitSyncNativeOwnership, SqlxGitSyncStore, acquire_profile_mirror};

use super::super::{credential, error::SyncError, locking, persist, repo};
use super::{
  RunnerOperationOwnership, RunnerServices, SyncTrigger, mirror_lock_error, persist_attempt_error,
  repository_guard_error,
};

/// Typed stage handoff produced by [`admit_sync_run`] and owned for the rest of
/// the pipeline so distributed/mirror leases stay alive until finalization.
pub(super) struct PreparedSyncContext {
  pub _lock_guard: Arc<locking::ProfileLockGuard>,
  pub run: GitSyncRun,
  pub profile: GitSyncProfile,
  pub queue_job_id: String,
  pub auth: GitAuth,
  pub repo_dir: PathBuf,
  pub source_remote_oid: String,
  pub writer_scope: GitSyncWriterScope,
  pub excluded_binding_ids: HashSet<Uuid>,
  pub excluded_doc_ids: HashSet<Uuid>,
  pub excluded_repo_paths: HashSet<String>,
}

async fn fail_admitted_run(
  store: &SqlxGitSyncStore,
  run: &mut GitSyncRun,
  profile_id: Uuid,
  message: String,
  error_class: ErrorClass,
  phase: &'static str,
) -> SyncError {
  if let Err(persist_err) = persist::finalize_run(
    store,
    run,
    persist::RunFinalizationOutcome::failed(0, message.clone(), error_class),
  )
  .await
  {
    return persist_err;
  }
  SyncError::permanent(message, profile_id, phase)
}

/// Stage 1: acquire profile + physical mirror leases, claim the durable run,
/// verify live Admin policy/scope/credentials/disk headroom, prepare the local
/// mirror, and capture `commit_before`.
#[instrument(skip_all, fields(profile_id = %trigger.profile_id, run_id = %trigger.run_id))]
pub(super) async fn admit_sync_run(
  services: &RunnerServices<'_>,
  trigger: &SyncTrigger<'_>,
  scope: &GitSyncRepositoryScope,
  scope_revision: i64,
  repository_guard: &Arc<GitSyncNativeOwnership>,
) -> Result<PreparedSyncContext, SyncError> {
  let profile_id = trigger.profile_id;
  let run_id = trigger.run_id;
  let queue_job_id = trigger.queue_job_id;
  let store = &services.store;
  let config = services.config;

  // 1. Acquire the mandatory distributed profile lock before any local or
  //    durable side effect (TTL is operator-configurable).
  let lock_guard =
    Arc::new(locking::acquire(services.locks, profile_id, &config.lock_redis, config.lock_ttl_seconds).await?);
  let mirror_guard = Arc::new(
    acquire_profile_mirror(&config.repo_base_dir, profile_id)
      .await
      .map_err(|error| mirror_lock_error(error, profile_id, "acquire_mirror_lock"))?,
  );
  let operation_guard: Arc<dyn GitOperationGuard> = Arc::new(RunnerOperationOwnership {
    _mirror: mirror_guard,
    _profile: Arc::clone(&lock_guard),
    _repository: Arc::clone(repository_guard),
  });
  services
    .git_repo
    .retain_operation_guard(operation_guard)
    .await
    .map_err(|error| SyncError::from_git_error(error, "retain native mirror ownership", "acquire_mirror_lock"))?;

  // 2. Atomically claim the exact durable intent before profile credentials,
  //    repository state, bindings, blobs, or Git I/O are touched.
  let Some(mut run) = store
    .claim_pending_run(
      run_id,
      profile_id,
      trigger.direction,
      trigger.trigger_source,
      queue_job_id,
    )
    .await
    .map_err(|error| SyncError::permanent(format!("claim run: {error}"), profile_id, "run_admission"))?
  else {
    return Err(SyncError::permanent(
      "Git-Sync run is terminal, stale, disabled, or no longer matches profile policy",
      profile_id,
      "run_admission",
    ));
  };

  // 3. Load profile and verify scope / ownership / excluded-binding cutover.
  let mut profile = match store.get_profile(profile_id).await {
    Ok(profile) => profile,
    Err(store_error) => {
      let error = SyncError::permanent(format!("load profile: {store_error}"), profile_id, "load_profile");
      persist_attempt_error(store, &mut run, queue_job_id, &error, 0).await?;
      return Err(error);
    }
  };

  if !scope.matches(&profile.repo_url, &profile.branch) || profile.scope_revision != scope_revision {
    let error = SyncError::permanent(
      "Git-Sync repository scope changed while acquiring ownership",
      profile_id,
      "repository_guard",
    );
    persist_attempt_error(store, &mut run, queue_job_id, &error, 0).await?;
    return Err(error);
  }

  if let Err(cause) = store.assert_profile_scope_unambiguous(&profile).await {
    let error = SyncError::permanent(
      format!("Git-Sync scope preflight: {cause}"),
      profile_id,
      "scope_preflight",
    );
    persist_attempt_error(store, &mut run, queue_job_id, &error, 0).await?;
    return Err(error);
  }
  let binding_preflight = match store.assert_bound_documents_in_workspace(&profile).await {
    Ok(()) => store.assert_bound_files_in_workspace(&profile).await,
    Err(cause) => Err(cause),
  };
  if let Err(cause) = binding_preflight {
    let error = SyncError::permanent(
      format!("Git-Sync binding preflight: {cause}"),
      profile_id,
      "scope_preflight",
    );
    persist_attempt_error(store, &mut run, queue_job_id, &error, 0).await?;
    return Err(error);
  }

  // DKO-08: Content-only (`doc_kind = 'content'`) cutover for previously bound
  // non-content documents.
  let cutover_report = match store.cutover_excluded_bindings(profile_id).await {
    Ok(report) => report,
    Err(cause) => {
      let error = SyncError::permanent(
        format!("Git-Sync excluded-binding cutover: {cause}"),
        profile_id,
        "cutover_excluded_bindings",
      );
      persist_attempt_error(store, &mut run, queue_job_id, &error, 0).await?;
      return Err(error);
    }
  };
  if !cutover_report.detached_bindings.is_empty() || cutover_report.force_full_projection_armed {
    profile = match store.get_profile(profile_id).await {
      Ok(updated) => updated,
      Err(store_error) => {
        let error = SyncError::permanent(
          format!("reload profile after cutover: {store_error}"),
          profile_id,
          "cutover_excluded_bindings",
        );
        persist_attempt_error(store, &mut run, queue_job_id, &error, 0).await?;
        return Err(error);
      }
    };
  }
  let excluded_binding_ids: HashSet<Uuid> = cutover_report
    .pending_delete_bindings
    .iter()
    .map(|binding| binding.binding_id)
    .collect();
  let excluded_doc_ids: HashSet<Uuid> = cutover_report
    .pending_delete_bindings
    .iter()
    .map(|binding| binding.doc_id)
    .collect();
  let excluded_repo_paths: HashSet<String> = cutover_report
    .pending_delete_bindings
    .iter()
    .map(|binding| binding.repo_path.clone())
    .collect();

  let writer_scope = match store.writer_scope(&profile).await {
    Ok(scope) => scope,
    Err(cause) => {
      let error = SyncError::permanent(
        format!("Git-Sync scope inventory: {cause}"),
        profile_id,
        "scope_preflight",
      );
      persist_attempt_error(store, &mut run, queue_job_id, &error, 0).await?;
      return Err(error);
    }
  };

  // Workspace membership remains the concrete document-access boundary for
  // Git-Sync. Organization/manager roles do not authorize a runner after the
  // profile owner loses accepted membership.
  let has_access = store
    .owner_has_active_workspace_access(profile.owner_id, profile.workspace_id)
    .await
    .unwrap_or(false);
  if !has_access {
    let msg = format!(
      "profile owner {} no longer has workspace access (workspace {})",
      profile.owner_id, profile.workspace_id
    );
    warn!(profile_id = %profile_id, owner_id = %profile.owner_id, workspace_id = %profile.workspace_id, "membership check failed");
    return Err(
      fail_admitted_run(
        store,
        &mut run,
        profile_id,
        msg,
        ErrorClass::InternalError,
        "membership_check",
      )
      .await,
    );
  }

  let policy = match config.effective_policy().await {
    Ok(policy) => policy,
    Err(msg) => {
      return Err(
        fail_admitted_run(
          store,
          &mut run,
          profile_id,
          msg,
          ErrorClass::InternalError,
          "load_policy",
        )
        .await,
      );
    }
  };
  if let Some(msg) = policy.profile_violation(&profile) {
    warn!(profile_id = %profile_id, reason = %msg, "git-sync runner blocked by current policy");
    return Err(
      fail_admitted_run(
        store,
        &mut run,
        profile_id,
        msg,
        ErrorClass::InternalError,
        "validate_policy",
      )
      .await,
    );
  }
  if trigger.trigger_source == GitSyncRunSource::HistoryCapture
    && (!policy.auto_sync_allowed || !policy.is_sync_direction_allowed(run.direction))
  {
    let msg = "history capture sync is not allowed by current automatic-sync policy".to_string();
    return Err(
      fail_admitted_run(
        store,
        &mut run,
        profile_id,
        msg,
        ErrorClass::InternalError,
        "validate_policy",
      )
      .await,
    );
  }

  // 4. Load + decrypt credentials and check expiry.
  let Some(credential_id) = profile.credential_id else {
    let msg = "profile has no credential configured".to_string();
    return Err(fail_admitted_run(store, &mut run, profile_id, msg, ErrorClass::GitAuth, "load_credential").await);
  };
  let cred_ref = match store.get_credential(credential_id).await {
    Ok(cred_ref) => cred_ref,
    Err(e) => {
      let msg = format!("load credential ref: {e}");
      return Err(fail_admitted_run(store, &mut run, profile_id, msg, ErrorClass::GitAuth, "load_credential").await);
    }
  };
  if cred_ref.is_expired() {
    let msg = format!(
      "credentials expired at {} — please rotate credentials to resume syncing",
      cred_ref.expires_at.expect("is_expired() guarantees expires_at is Some")
    );
    warn!(profile_id = %profile_id, credential_id = %credential_id, "credential expired, refusing to sync");
    return Err(
      fail_admitted_run(
        store,
        &mut run,
        profile_id,
        msg,
        ErrorClass::GitAuth,
        "credential_expiry_check",
      )
      .await,
    );
  }
  if cred_ref.expires_within(chrono::Duration::days(7)) {
    warn!(
      profile_id = %profile_id,
      credential_id = %credential_id,
      expires_at = ?cred_ref.expires_at,
      "credential expires within 7 days — consider rotating"
    );
  }
  let encrypted = match store.get_credential_encrypted_data(credential_id).await {
    Ok(encrypted) => encrypted,
    Err(e) => {
      let msg = format!("load credential: {e}");
      return Err(fail_admitted_run(store, &mut run, profile_id, msg, ErrorClass::GitAuth, "load_credential").await);
    }
  };
  let cred_json = match credential::decrypt(&config.crypto_key, &encrypted) {
    Ok(cred_json) => cred_json,
    Err(e) => {
      persist::finalize_run(
        store,
        &mut run,
        persist::RunFinalizationOutcome::failed(0, e.to_string(), ErrorClass::GitAuth),
      )
      .await?;
      return Err(e);
    }
  };
  let auth = match credential::build_auth(profile_id, profile.auth_method, &cred_json) {
    Ok(auth) => auth,
    Err(e) => {
      persist::finalize_run(
        store,
        &mut run,
        persist::RunFinalizationOutcome::failed(0, e.to_string(), ErrorClass::GitAuth),
      )
      .await?;
      return Err(e);
    }
  };

  // 5. Defense-in-depth validation of profile URL, root_path, branch, and disk limits.
  if !profile.repo_url.starts_with("https://")
    && !profile.repo_url.starts_with("ssh://")
    && !profile.repo_url.starts_with("git@")
  {
    let msg = format!(
      "invalid repo URL scheme: {} — only https://, ssh://, and git@ are allowed",
      profile.repo_url
    );
    return Err(
      fail_admitted_run(
        store,
        &mut run,
        profile_id,
        msg,
        ErrorClass::InternalError,
        "validate_profile",
      )
      .await,
    );
  }
  if profile.root_path.starts_with('/') || profile.root_path.contains("..") || profile.root_path.contains('\0') {
    let msg = format!(
      "invalid root_path: '{}' — must be relative, no traversal",
      profile.root_path
    );
    return Err(
      fail_admitted_run(
        store,
        &mut run,
        profile_id,
        msg,
        ErrorClass::InternalError,
        "validate_profile",
      )
      .await,
    );
  }
  if profile.branch.contains("..") || profile.branch.contains('\0') || profile.branch.contains(' ') {
    let msg = format!(
      "invalid branch name: '{}' — contains prohibited characters",
      profile.branch
    );
    return Err(
      fail_admitted_run(
        store,
        &mut run,
        profile_id,
        msg,
        ErrorClass::InternalError,
        "validate_profile",
      )
      .await,
    );
  }

  let effective_mirror_limit_mb: u64 = match profile.max_mirror_storage_mb {
    Some(limit) if limit >= 0 => limit as u64,
    Some(limit) => {
      let msg = format!("invalid max_mirror_storage_mb override: {limit}");
      return Err(
        fail_admitted_run(
          store,
          &mut run,
          profile_id,
          msg,
          ErrorClass::InternalError,
          "disk_preflight",
        )
        .await,
      );
    }
    None => config.max_mirror_storage_mb,
  };
  trace!(
    effective_mirror_limit_mb,
    profile_override = ?profile.max_mirror_storage_mb,
    global_limit_mb = config.max_mirror_storage_mb,
    "resolved effective mirror storage limit"
  );

  // 6. Prepare Git working tree (clone/fetch/checkout) and record commit_before.
  let repo_dir = repo::repo_dir(&config.repo_base_dir, profile_id);
  if let Err(msg) = disk::preflight_check(
    &config.repo_base_dir,
    effective_mirror_limit_mb,
    config.min_free_disk_mb,
  )
  .await
  {
    warn!(profile_id = %profile_id, error = %msg, "git-sync disk preflight blocked run before git I/O");
    return Err(
      fail_admitted_run(
        store,
        &mut run,
        profile_id,
        msg,
        ErrorClass::InternalError,
        "disk_preflight",
      )
      .await,
    );
  }

  repository_guard
    .ensure_owned()
    .await
    .map_err(|error| repository_guard_error(error, profile_id))?;
  let ensure_owned = |phase| lock_guard.ensure_owned(phase);
  let prepared = match repo::prepare(
    services.git_repo,
    &profile,
    &auth,
    &config.repo_base_dir,
    Some(repo::MirrorMaterializationContext {
      attempt_id: run_id,
      max_storage_mb: effective_mirror_limit_mb,
      min_free_disk_mb: config.min_free_disk_mb,
    }),
    &ensure_owned,
  )
  .await
  {
    Ok(prepared) => prepared,
    Err(error) => {
      persist_attempt_error(store, &mut run, queue_job_id, &error, 0).await?;
      return Err(error);
    }
  };
  let source_local_oid = match services.git_repo.head_oid().await {
    Ok(oid) => oid,
    Err(error) => {
      let error = SyncError::from_git_error(error, "read prepared local HEAD", "observe_source_revision");
      persist_attempt_error(store, &mut run, queue_job_id, &error, 0).await?;
      return Err(error);
    }
  };
  let source_remote_oid = prepared.source_remote_oid;
  if source_local_oid != source_remote_oid {
    let error = SyncError::Retryable {
      message: format!(
        "prepared local HEAD {source_local_oid} does not match remote branch {} at {source_remote_oid}",
        profile.branch
      ),
      profile_id,
      phase: "observe_source_revision",
    };
    persist_attempt_error(store, &mut run, queue_job_id, &error, 0).await?;
    return Err(error);
  }
  match store
    .record_running_source_oid(run_id, queue_job_id, &source_remote_oid)
    .await
  {
    Ok(true) => run.commit_before = Some(source_remote_oid.clone()),
    Ok(false) => {
      let error = SyncError::permanent(
        "running Git-Sync admission changed before source revision could be recorded",
        profile_id,
        "record_source_revision",
      );
      persist_attempt_error(store, &mut run, queue_job_id, &error, 0).await?;
      return Err(error);
    }
    Err(store_error) => {
      let error = SyncError::permanent(
        format!("record Git-Sync source revision: {store_error}"),
        profile_id,
        "record_source_revision",
      );
      persist_attempt_error(store, &mut run, queue_job_id, &error, 0).await?;
      return Err(error);
    }
  }

  Ok(PreparedSyncContext {
    _lock_guard: lock_guard,
    run,
    profile,
    queue_job_id: queue_job_id.to_string(),
    auth,
    repo_dir,
    source_remote_oid,
    writer_scope,
    excluded_binding_ids,
    excluded_doc_ids,
    excluded_repo_paths,
  })
}
