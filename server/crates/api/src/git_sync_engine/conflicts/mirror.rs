// SPDX-License-Identifier: AGPL-3.0-or-later
//! Shared conflict-resolution Git mirror coordination and preparation.
//!
//! Enforces live Admin policy, the production repository URL scheme allowlist
//! (`https://`, `ssh://`, `git@`), credential expiry, and active credential
//! rotation fencing before acquiring the canonical three-layer ownership stack
//! (`PgGitSyncRepositoryCoordination` -> `locking::acquire` on `lock_redis` ->
//! `acquire_profile_mirror`) in lock order and releasing it LIFO on drop.

use std::fmt;
use std::sync::Arc;

use tracing::instrument;
use uuid::Uuid;

use myoxus_application::git_sync::backend::{GitOperationGuard, GitRepositoryPort};
use myoxus_application::git_sync::{
  GitSyncCoordinationError, GitSyncNativeOwnership, GitSyncRepositoryCoordination, GitSyncRepositoryScope,
};
use myoxus_application::ports::RedisPort;
use myoxus_domain::git_sync::GitSyncProfile;
use myoxus_infrastructure::git_sync::{
  Git2Adapter, MirrorDirectoryGuard, MirrorLockError, PgGitSyncRepositoryCoordination, SqlxGitSyncStore,
  acquire_profile_mirror,
};

use crate::config::AppConfig;

use super::ConflictResolutionError;
use crate::git_sync_engine::{credential, error::SyncError, locking, policy::EffectiveGitSyncPolicy, repo};

/// Retains the physical mirror, distributed profile, and repository locks for
/// the exact lifetime of a prepared conflict-resolution [`GitRepositoryPort`].
///
/// Fields are ordered in reverse acquisition order (`_mirror`, `_profile`,
/// `_repository`) so Rust drops them LIFO, mirroring `RunnerOperationOwnership`.
struct ConflictOperationOwnership {
  _mirror: Arc<MirrorDirectoryGuard>,
  _profile: Arc<locking::ProfileLockGuard>,
  _repository: Arc<GitSyncNativeOwnership>,
}

impl fmt::Debug for ConflictOperationOwnership {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_str("ConflictOperationOwnership")
  }
}

/// Shared mirror preparation helper for production document and file conflict
/// resolutions that must inspect raw Git bytes.
///
/// Constructs the single supported [`Git2Adapter`] and delegates to
/// [`prepare_resolution_mirror_with_backend`].
#[instrument(skip_all, fields(profile_id = %profile.id))]
pub(crate) async fn prepare_git_repo_for_resolution(
  store: &SqlxGitSyncStore,
  profile: &GitSyncProfile,
  config: &AppConfig,
  effective_policy: &EffectiveGitSyncPolicy,
  locks: &locking::ProfileLocks,
  lock_redis: &Arc<dyn RedisPort>,
) -> Result<Git2Adapter, ConflictResolutionError> {
  let ssh_host_key_policy = effective_policy.ssh_host_key_policy;
  let https_certificate_policy = effective_policy.https_certificate_policy;
  let allowed_hosts = effective_policy.allowed_hosts.iter().cloned().collect::<Vec<_>>();
  let git_repo = Git2Adapter::with_config(
    config.git_sync.network_timeout_secs,
    config.git_sync.local_timeout_secs,
    config.git_sync.clone_depth,
  )
  .with_ssh_host_key_policy(store.pool(), ssh_host_key_policy, "conflict_resolution", None)
  .with_https_certificate_policy(https_certificate_policy, allowed_hosts);
  prepare_resolution_mirror_with_backend(&git_repo, store, profile, config, effective_policy, locks, lock_redis)
    .await?;
  Ok(git_repo)
}

/// Shared mirror preparation helper for any [`GitRepositoryPort`] during
/// document or file conflict resolution.
///
/// Enforces live Admin policy, the production URL scheme allowlist
/// (`https://`, `ssh://`, `git@`), active credential rotation fencing
/// (`ConflictResolutionError::Busy`), and credential expiry BEFORE acquiring
/// any lock or dialing Git. Then acquires the same canonical ownership stack as
/// `runner/admission.rs` (PostgreSQL repository coordination -> process-local &
/// Redis lock-role profile lease -> physical mirror directory lock), retains it
/// on `git_repo`, and materializes cold mirrors via attempt-owned staging.
#[instrument(skip_all, fields(profile_id = %profile.id))]
pub(crate) async fn prepare_resolution_mirror_with_backend(
  git_repo: &dyn GitRepositoryPort,
  store: &SqlxGitSyncStore,
  profile: &GitSyncProfile,
  config: &AppConfig,
  effective_policy: &EffectiveGitSyncPolicy,
  locks: &locking::ProfileLocks,
  lock_redis: &Arc<dyn RedisPort>,
) -> Result<(), ConflictResolutionError> {
  if !effective_policy.enabled {
    return Err(ConflictResolutionError::Validation(
      "Git Sync is disabled by administrator policy".into(),
    ));
  }
  if !effective_policy.is_auth_method_allowed(profile.auth_method) {
    return Err(ConflictResolutionError::Validation(
      "authentication method is not allowed by administrator policy".into(),
    ));
  }
  if !profile.repo_url.starts_with("https://")
    && !profile.repo_url.starts_with("ssh://")
    && !profile.repo_url.starts_with("git@")
  {
    return Err(ConflictResolutionError::Validation(
      "invalid repository URL scheme: only https://, ssh://, and git@ are allowed".into(),
    ));
  }
  if !effective_policy.is_repo_host_allowed(&profile.repo_url) {
    return Err(ConflictResolutionError::Validation(
      "repository host is not allowed by administrator policy".into(),
    ));
  }
  let credential_id = profile
    .credential_id
    .ok_or_else(|| ConflictResolutionError::Validation("git sync profile has no credential configured".into()))?;
  let cred_ref = store
    .get_credential(credential_id)
    .await
    .map_err(|e| ConflictResolutionError::Storage(format!("failed to load git sync credential: {e}")))?;
  if store
    .credential_rotation_in_progress(credential_id)
    .await
    .map_err(|e| ConflictResolutionError::Storage(format!("failed to check credential rotation state: {e}")))?
  {
    return Err(ConflictResolutionError::Busy(
      "Git Sync credential rotation is in progress; please retry after rotation completes".into(),
    ));
  }
  if cred_ref.is_expired() {
    return Err(ConflictResolutionError::Validation(
      "git sync credential has expired; rotate credentials before resolving conflicts from Git".into(),
    ));
  }

  let scope = GitSyncRepositoryScope::new(&profile.repo_url, &profile.branch)
    .map_err(|e| ConflictResolutionError::Validation(e.to_string()))?;
  let repository_guard = GitSyncNativeOwnership::new(
    PgGitSyncRepositoryCoordination::new(store.pool())
      .acquire(&scope)
      .await
      .map_err(|error| match error {
        GitSyncCoordinationError::Busy => ConflictResolutionError::Busy(
          "Git repository is currently locked by another Git Sync operation; please retry".into(),
        ),
        GitSyncCoordinationError::InvalidScope => ConflictResolutionError::Validation(error.to_string()),
        GitSyncCoordinationError::Unavailable | GitSyncCoordinationError::Lost => {
          ConflictResolutionError::Storage(error.to_string())
        }
      })?,
  );
  let lock_guard = Arc::new(
    locking::acquire(locks, profile.id, lock_redis, config.git_sync.lock_ttl_seconds)
      .await
      .map_err(|error| match error {
        SyncError::AlreadySyncing(_) => {
          ConflictResolutionError::Busy("Git Sync profile is currently busy; please retry".into())
        }
        other => ConflictResolutionError::Storage(other.to_string()),
      })?,
  );
  let repo_base_dir = std::path::PathBuf::from(&config.git_sync.repo_base_dir);
  let mirror_guard = Arc::new(acquire_profile_mirror(&repo_base_dir, profile.id).await.map_err(
    |error| match error {
      MirrorLockError::Busy => {
        ConflictResolutionError::Busy("Git Sync local mirror is currently busy; please retry".into())
      }
      MirrorLockError::Unsafe(msg) => ConflictResolutionError::Storage(msg),
      MirrorLockError::Filesystem(err) => {
        ConflictResolutionError::Storage(format!("physical mirror lock unavailable: {err}"))
      }
    },
  )?);

  let encrypted = store
    .get_credential_encrypted_data(credential_id)
    .await
    .map_err(|e| ConflictResolutionError::Storage(format!("failed to load git sync credential: {e}")))?;
  let cred_json = credential::decrypt(&config.crypto.private_key, &encrypted)
    .map_err(|e| ConflictResolutionError::Storage(e.to_string()))?;
  let auth = credential::build_auth(profile.id, profile.auth_method, &cred_json)
    .map_err(|e| ConflictResolutionError::Validation(e.to_string()))?;

  let effective_mirror_limit_mb = match profile.max_mirror_storage_mb {
    Some(limit) if limit >= 0 => limit as u64,
    Some(limit) => {
      return Err(ConflictResolutionError::Validation(format!(
        "invalid max_mirror_storage_mb override: {limit}"
      )));
    }
    None => effective_policy.max_mirror_storage_mb,
  };
  if let Err(msg) = myoxus_infrastructure::disk::preflight_check(
    &repo_base_dir,
    effective_mirror_limit_mb,
    config.git_sync.min_free_disk_mb,
  )
  .await
  {
    return Err(ConflictResolutionError::Storage(msg));
  }

  let operation_guard: Arc<dyn GitOperationGuard> = Arc::new(ConflictOperationOwnership {
    _mirror: mirror_guard,
    _profile: Arc::clone(&lock_guard),
    _repository: Arc::clone(&repository_guard),
  });
  git_repo
    .retain_operation_guard(operation_guard)
    .await
    .map_err(|e| ConflictResolutionError::Git(format!("retain conflict mirror ownership: {e}")))?;

  repository_guard
    .ensure_owned()
    .await
    .map_err(|e| ConflictResolutionError::Storage(e.to_string()))?;
  let ensure_owned = |phase| lock_guard.ensure_owned(phase);
  repo::prepare(
    git_repo,
    profile,
    &auth,
    &repo_base_dir,
    Some(repo::MirrorMaterializationContext {
      attempt_id: Uuid::new_v4(),
      max_storage_mb: effective_mirror_limit_mb,
      min_free_disk_mb: config.git_sync.min_free_disk_mb,
    }),
    &ensure_owned,
  )
  .await
  .map_err(|e| ConflictResolutionError::Git(e.to_string()))?;
  Ok(())
}
