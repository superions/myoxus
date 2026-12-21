// SPDX-License-Identifier: AGPL-3.0-or-later
//! Transport-agnostic semantic Git-Sync conflict resolution.
//!
//! Resolving a conflict must change the next sync decision, not only the
//! `git_sync_conflicts.resolution` marker. This module owns the server-side
//! resolution logic without any GraphQL/HTTP transport dependency so GraphQL,
//! Admin, and CLI callers share one authoritative contract:
//! - [`document`] — document conflict resolution (`GitWins`, `MyoxusWins`,
//!   `ManualMerge`, `Dismissed`) across content, structural, and delete
//!   conflicts with atomic Organizer and baseline updates.
//! - [`file`] — file-object conflict resolution (`GitWins`, `MyoxusWins`,
//!   `Dismissed`) across `BothModified`, `ModifyVsDelete`, and `DeleteVsModify`
//!   with live MIME policy enforcement on `GitWins`, workspace-scoped
//!   content-addressed blob promotion, and per-path baseline updates/cleanup.
//! - [`mirror`] — policy, URL-scheme, and credential-rotation fencing followed
//!   by shared repository/profile/mirror lock acquisition and cold mirror
//!   materialization retained LIFO on the prepared [`GitRepositoryPort`].

mod document;
mod file;
mod mirror;

use std::collections::HashMap;
use std::sync::Arc;

use sha2::{Digest, Sha256};
use thiserror::Error;
use uuid::Uuid;

use myoxus_application::mime_policy::{MimePolicyConfig, MimeValidationMode};
use myoxus_application::ports::{BlobStoragePort, RedisPort};
use myoxus_domain::git_sync::GitSyncProfile;
use myoxus_infrastructure::git_sync::{GitSyncStoreError, SqlxGitSyncStore};
use myoxus_infrastructure::mime_policy_config::{MimePolicyFallback, resolve_mime_policy_config};

use crate::config::{AppConfig, GitSyncPolicyConfig};

use super::{locking, policy::EffectiveGitSyncPolicy};

pub use document::{
  resolve_document_conflict, resolve_document_conflict_with_backend, resolve_document_conflict_with_prepared_git_repo,
};
pub use file::{
  resolve_file_conflict, resolve_file_conflict_with_backend, resolve_file_conflict_with_prepared_git_repo,
};
pub(crate) use mirror::{prepare_git_repo_for_resolution, prepare_resolution_mirror_with_backend};

/// Transport-agnostic error returned by Git-Sync conflict resolution.
#[derive(Debug, Error)]
pub enum ConflictResolutionError {
  #[error("{0} is already resolved")]
  AlreadyResolved(&'static str),
  #[error("{0}")]
  InvalidResolution(String),
  #[error("{0}")]
  Validation(String),
  #[error("{0}")]
  Busy(String),
  #[error("{0}")]
  NotFound(String),
  #[error("{0}")]
  Git(String),
  #[error("{0}")]
  Storage(String),
}

/// Shared dependency bundle passed into document and file conflict resolution.
pub struct ConflictResolutionContext<'a> {
  pub store: &'a SqlxGitSyncStore,
  pub profile: &'a GitSyncProfile,
  pub resolved_by: Uuid,
  pub blob_storage: Option<&'a dyn BlobStoragePort>,
  pub config: Option<&'a AppConfig>,
  pub policy: Option<&'a EffectiveGitSyncPolicy>,
  pub locks: Option<&'a locking::ProfileLocks>,
  pub lock_redis: Option<&'a Arc<dyn RedisPort>>,
}

/// Resolve the authoritative live MIME policy for `GitWins` conflict resolution.
///
/// Precedence:
/// 1. Live Admin-resolved [`EffectiveGitSyncPolicy::mime_policy`] when `ctx.policy` is present.
/// 2. Startup `config.git_sync` policy projected via [`resolve_mime_policy_config`] when only `ctx.config` is present.
/// 3. Explicit fail-closed `MimeValidationMode::Strict` over the 39 default MIME types when neither
///    `ctx.policy` nor `ctx.config` is provided (never relying on `GitSyncPolicyConfig::default().mime_validation_mode`,
///    which defaults to `"warn"`).
pub(super) fn resolve_conflict_mime_policy(ctx: &ConflictResolutionContext<'_>) -> MimePolicyConfig {
  if let Some(policy) = ctx.policy {
    return policy.mime_policy.clone();
  }
  if let Some(config) = ctx.config {
    let fallback = MimePolicyFallback {
      allowlist: &config.git_sync.mime_allowlist_admin,
      blocklist: &config.git_sync.mime_blocklist_admin,
      validation_mode: &config.git_sync.mime_validation_mode,
    };
    return resolve_mime_policy_config(&HashMap::new(), &fallback);
  }
  let defaults = GitSyncPolicyConfig::default();
  MimePolicyConfig {
    allowlist: defaults.mime_allowlist_admin,
    blocklist: defaults.mime_blocklist_admin,
    mode: MimeValidationMode::Strict,
  }
}

pub(super) fn map_commit_error(error: GitSyncStoreError) -> ConflictResolutionError {
  match error {
    GitSyncStoreError::NotFound => ConflictResolutionError::AlreadyResolved("conflict"),
    GitSyncStoreError::Validation(message) => ConflictResolutionError::Validation(message),
    other => ConflictResolutionError::Storage(format!("failed to commit conflict resolution: {other}")),
  }
}

pub(super) fn sha256_hex(bytes: &[u8]) -> String {
  let mut hasher = Sha256::new();
  hasher.update(bytes);
  hex::encode(hasher.finalize())
}

#[cfg(test)]
mod tests {
  use chrono::Utc;
  use myoxus_domain::git_sync::{AuthMethod, SyncDirection, TriggerMode};

  use super::*;
  use crate::git_sync_engine::policy::resolve_git_sync_policy;

  fn dummy_profile() -> GitSyncProfile {
    let now = Utc::now();
    GitSyncProfile {
      id: Uuid::new_v4(),
      workspace_id: Uuid::new_v4(),
      owner_id: Uuid::new_v4(),
      repo_url: "https://git.example.test/team/repo.git".to_string(),
      branch: "main".to_string(),
      root_path: "content/".to_string(),
      manifest_path: ".myoxus-git-sync-manifest.json".to_string(),
      scope_revision: 0,
      force_full_projection: false,
      sync_direction: SyncDirection::Bidirectional,
      trigger_mode: TriggerMode::Manual,
      polling_interval_secs: None,
      cron_expression: None,
      cron_timezone: None,
      cron_misfire_policy: None,
      cron_next_scheduled_at: None,
      cron_pending_misfire_scheduled_for: None,
      auth_method: AuthMethod::HttpsToken,
      credential_id: None,
      enabled: true,
      max_mirror_storage_mb: None,
      office_sync_mode: None,
      standalone_file_mode: None,
      created_at: now,
      updated_at: now,
    }
  }

  fn dummy_store() -> SqlxGitSyncStore {
    let pool = sqlx::postgres::PgPoolOptions::new()
      .connect_lazy("postgres://postgres:postgres@127.0.0.1:5432/postgres")
      .expect("lazy pool");
    SqlxGitSyncStore::new(pool)
  }

  #[tokio::test]
  async fn resolve_conflict_mime_policy_fails_closed_when_policy_and_config_are_absent() {
    let store = dummy_store();
    let profile = dummy_profile();
    let ctx = ConflictResolutionContext {
      store: &store,
      profile: &profile,
      resolved_by: Uuid::new_v4(),
      blob_storage: None,
      config: None,
      policy: None,
      locks: None,
      lock_redis: None,
    };
    let resolved = resolve_conflict_mime_policy(&ctx);
    let defaults = GitSyncPolicyConfig::default();
    assert_eq!(resolved.mode, MimeValidationMode::Strict);
    assert_eq!(resolved.allowlist, defaults.mime_allowlist_admin);
    assert_eq!(resolved.allowlist.len(), 39);
    assert!(resolved.blocklist.is_empty());
  }

  #[tokio::test]
  async fn resolve_conflict_mime_policy_prefers_live_policy_then_startup_config() {
    let store = dummy_store();
    let profile = dummy_profile();
    let mut cfg = AppConfig::configured_baseline().expect("test config");
    cfg.git_sync.mime_validation_mode = "warn".to_string();
    cfg.git_sync.mime_blocklist_admin = vec!["application/zip".to_string()];

    let ctx_cfg_only = ConflictResolutionContext {
      store: &store,
      profile: &profile,
      resolved_by: Uuid::new_v4(),
      blob_storage: None,
      config: Some(&cfg),
      policy: None,
      locks: None,
      lock_redis: None,
    };
    let from_cfg = resolve_conflict_mime_policy(&ctx_cfg_only);
    assert_eq!(from_cfg.mode, MimeValidationMode::Warn);
    assert_eq!(from_cfg.blocklist, vec!["application/zip".to_string()]);

    let overrides = HashMap::from([
      ("git_sync.mime_validation_mode".to_string(), serde_json::json!("strict")),
      (
        "git_sync.mime_blocklist_admin".to_string(),
        serde_json::json!(["image/png"]),
      ),
    ]);
    let policy = resolve_git_sync_policy(&cfg.git_sync, &overrides).expect("resolve live policy");
    let ctx_with_policy = ConflictResolutionContext {
      store: &store,
      profile: &profile,
      resolved_by: Uuid::new_v4(),
      blob_storage: None,
      config: Some(&cfg),
      policy: Some(&policy),
      locks: None,
      lock_redis: None,
    };
    let from_policy = resolve_conflict_mime_policy(&ctx_with_policy);
    assert_eq!(from_policy.mode, MimeValidationMode::Strict);
    assert_eq!(from_policy.blocklist, vec!["image/png".to_string()]);
  }
}
