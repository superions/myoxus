// SPDX-License-Identifier: AGPL-3.0-or-later
//! SQLx-backed Git Sync store implementation.
//!
//! [`SqlxGitSyncStore`] provides CRUD operations for Git Sync profiles,
//! bindings, runs, conflicts, credentials, and baselines against PostgreSQL.

use sqlx::PgPool;

mod binding_repair;
mod bootstrap;
mod conflict_observation;
mod lifecycle;
mod partial_sessions;
mod post_push;
mod profiles;
mod reconciliation;
mod retention;
mod rotation_admission;
mod runs;
mod token_rotation;
mod types;
mod webhooks;

pub use binding_repair::{
  GitSyncBindingRepairMode, GitSyncBindingRepairPreview, GitSyncBindingRepairReport, GitSyncBindingRepairRequest,
  GitSyncCandidateProfile, GitSyncMismatchedDocumentBinding, GitSyncMismatchedFileBinding,
  GitSyncRepairedBindingSummary,
};
pub(crate) use profiles::rehome_credentials_before_profile_deletion;
pub use retention::GitSyncHistoryCleanupBatch;
pub use types::{
  GitSyncBlobPromotion, GitSyncCronAdmission, GitSyncDocumentProjection, GitSyncPostPushCommit,
  GitSyncProfileCleanupState, GitSyncResult, GitSyncStoreError, PendingGitSyncDispatch,
};

/// PostgreSQL-backed implementation of Git Sync persistence.
pub struct SqlxGitSyncStore {
  pool: PgPool,
}

impl SqlxGitSyncStore {
  /// Create a new SQLx-backed Git Sync store.
  pub fn new(pool: PgPool) -> Self {
    Self { pool }
  }

  /// Borrow the underlying connection pool for maintenance and test harnesses.
  pub fn pool(&self) -> PgPool {
    self.pool.clone()
  }
}
