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
//!   `Dismissed`) with workspace-scoped content-addressed blob promotion and
//!   obsolete baseline cleanup.
//! - [`mirror`] — shared repository/profile/mirror lock acquisition and cold
//!   mirror materialization retained on the prepared `Git2Adapter`.

mod document;
mod file;
mod mirror;

use std::sync::Arc;

use sha2::{Digest, Sha256};
use thiserror::Error;
use uuid::Uuid;

use myoxus_application::ports::{BlobStoragePort, RedisPort};
use myoxus_domain::git_sync::GitSyncProfile;
use myoxus_infrastructure::git_sync::{GitSyncStoreError, SqlxGitSyncStore};

use crate::config::AppConfig;

use super::{locking, policy::EffectiveGitSyncPolicy};

pub use document::{resolve_document_conflict, resolve_document_conflict_with_prepared_git_repo};
pub use file::{resolve_file_conflict, resolve_file_conflict_with_prepared_git_repo};
pub(crate) use mirror::prepare_git_repo_for_resolution;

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
