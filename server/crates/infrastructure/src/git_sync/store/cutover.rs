// SPDX-License-Identifier: AGPL-3.0-or-later
//! Content-only (`doc_kind = 'content'`) Git-Sync cutover for previously bound
//! non-content documents (`template`, `guide`, `overview`, `database_row`,
//! `system`).
//!
//! Deliberately separate from the cross-workspace mismatch filter in
//! [`super::binding_repair`]: this module targets active same-workspace
//! bindings whose `docs.doc_kind <> 'content'`, reusing
//! [`SqlxGitSyncStore::insert_file_scope_exclusion_in_tx`] for pull-only
//! (`GitToMyoxus`) profiles and arming `force_full_projection` for
//! outbound-capable (`Bidirectional`, `MyoxusToGit`) profiles.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, Row};
use tracing::instrument;
use uuid::Uuid;

use myoxus_application::git_sync::export::{GitSyncWriterScope, is_nested_scope_path};
use myoxus_domain::git_sync::{GitSyncProfile, RepoPath, SyncDirection};

use super::SqlxGitSyncStore;
use super::types::{GitSyncResult, GitSyncStoreError};

/// Cutover strategy determined by the profile's sync direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GitSyncCutoverAction {
  /// Outbound-capable profile (`Bidirectional`, `MyoxusToGit`): arm
  /// `force_full_projection = true`; the next outbound run removes the bound
  /// files via `DeleteInGit`, tombstones their bindings, drops their manifest
  /// entries, and re-projects all surviving referrers in one wave.
  DeleteInGitOnSync,
  /// Pull-only profile (`GitToMyoxus`): tombstone the binding and add a
  /// file-level scope exclusion so the file neither loops on `SkippedByPolicy`
  /// nor re-imports as a duplicate.
  DetachAndExclude,
}

impl GitSyncCutoverAction {
  pub fn for_direction(direction: SyncDirection) -> Self {
    match direction {
      SyncDirection::GitToMyoxus => Self::DetachAndExclude,
      SyncDirection::Bidirectional | SyncDirection::MyoxusToGit => Self::DeleteInGitOnSync,
    }
  }
}

/// Active same-workspace binding pointing at a non-`content` document.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitSyncExcludedBinding {
  pub binding_id: Uuid,
  pub doc_id: Uuid,
  pub doc_title: String,
  pub doc_kind: String,
  pub sync_id: Uuid,
  pub repo_path: String,
  pub planned_action: GitSyncCutoverAction,
}

/// Read-only inspection output for `myoxus-cli git-sync cutover-excluded-bindings`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitSyncCutoverPreview {
  pub profile_id: Uuid,
  pub profile_workspace_id: Uuid,
  pub sync_direction: SyncDirection,
  pub profile_enabled: bool,
  pub profile_updated_at: DateTime<Utc>,
  pub scope_revision: i64,
  pub force_full_projection: bool,
  pub excluded_bindings: Vec<GitSyncExcludedBinding>,
}

/// Persisted result of executing `cutover_excluded_bindings`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitSyncCutoverReport {
  pub operation_id: Uuid,
  pub profile_id: Uuid,
  pub sync_direction: SyncDirection,
  pub action: GitSyncCutoverAction,
  pub detached_bindings: Vec<GitSyncExcludedBinding>,
  pub pending_delete_bindings: Vec<GitSyncExcludedBinding>,
  pub excluded_paths: Vec<String>,
  pub force_full_projection_armed: bool,
  pub remaining_excluded_bindings: usize,
}

impl SqlxGitSyncStore {
  /// Inspect active non-`content` bindings on a profile without modifying state.
  #[instrument(skip(self), fields(%profile_id))]
  pub async fn preview_cutover_excluded_bindings(&self, profile_id: Uuid) -> GitSyncResult<GitSyncCutoverPreview> {
    let mut conn = self.pool.acquire().await.map_err(Self::map_db_err)?;
    let profile = Self::profile_in(&mut conn, profile_id).await?;
    let excluded_bindings = Self::load_excluded_document_bindings(&mut conn, &profile).await?;
    Ok(GitSyncCutoverPreview {
      profile_id: profile.id,
      profile_workspace_id: profile.workspace_id,
      sync_direction: profile.sync_direction,
      profile_enabled: profile.enabled,
      profile_updated_at: profile.updated_at,
      scope_revision: profile.scope_revision,
      force_full_projection: profile.force_full_projection,
      excluded_bindings,
    })
  }

  /// Operator CLI cutover entrypoint: requires an idle profile and exact
  /// `expected_profile_updated_at` revision fence from a prior dry-run preview.
  #[instrument(skip(self), fields(%profile_id))]
  pub async fn apply_cutover_excluded_bindings(
    &self,
    profile_id: Uuid,
    expected_profile_updated_at: DateTime<Utc>,
  ) -> GitSyncResult<GitSyncCutoverReport> {
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL SERIALIZABLE")
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;

    let profile = Self::locked_profile_in(&mut tx, profile_id).await?;
    if profile.updated_at != expected_profile_updated_at {
      return Err(GitSyncStoreError::Validation(format!(
        "MIX_GIT_SYNC_CUTOVER_REVISION_MISMATCH: profile {} updated_at changed from {} to {}; rerun dry-run preview",
        profile.id, expected_profile_updated_at, profile.updated_at
      )));
    }
    Self::assert_profiles_idle_in_tx(&mut tx, &[profile.id]).await?;

    let report = Self::execute_cutover_excluded_bindings_in_tx(&mut tx, &profile).await?;
    tx.commit().await.map_err(Self::map_db_err)?;

    tracing::info!(
      operation_id = %report.operation_id,
      profile_id = %report.profile_id,
      direction = %report.sync_direction,
      action = ?report.action,
      detached_count = report.detached_bindings.len(),
      pending_delete_count = report.pending_delete_bindings.len(),
      excluded_paths = ?report.excluded_paths,
      force_full_projection_armed = report.force_full_projection_armed,
      remaining_excluded_bindings = report.remaining_excluded_bindings,
      "git_sync.cutover_excluded_bindings.applied"
    );
    Ok(report)
  }

  /// Runner cutover entrypoint executed under the profile's distributed lock
  /// and active run ownership. Performs zero writes when no non-`content`
  /// bindings exist.
  #[instrument(skip(self), fields(%profile_id))]
  pub async fn cutover_excluded_bindings(&self, profile_id: Uuid) -> GitSyncResult<GitSyncCutoverReport> {
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL SERIALIZABLE")
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;

    let profile = Self::locked_profile_in(&mut tx, profile_id).await?;
    let report = Self::execute_cutover_excluded_bindings_in_tx(&mut tx, &profile).await?;
    tx.commit().await.map_err(Self::map_db_err)?;

    if !report.detached_bindings.is_empty() || !report.pending_delete_bindings.is_empty() {
      tracing::info!(
        operation_id = %report.operation_id,
        profile_id = %report.profile_id,
        direction = %report.sync_direction,
        action = ?report.action,
        detached_count = report.detached_bindings.len(),
        pending_delete_count = report.pending_delete_bindings.len(),
        excluded_paths = ?report.excluded_paths,
        force_full_projection_armed = report.force_full_projection_armed,
        remaining_excluded_bindings = report.remaining_excluded_bindings,
        "git_sync.cutover_excluded_bindings.prepared_for_run"
      );
    }
    Ok(report)
  }

  async fn execute_cutover_excluded_bindings_in_tx(
    tx: &mut PgConnection,
    profile: &GitSyncProfile,
  ) -> GitSyncResult<GitSyncCutoverReport> {
    let operation_id = Uuid::new_v4();
    let action = GitSyncCutoverAction::for_direction(profile.sync_direction);
    let excluded = Self::load_excluded_document_bindings(tx, profile).await?;
    if excluded.is_empty() {
      return Ok(GitSyncCutoverReport {
        operation_id,
        profile_id: profile.id,
        sync_direction: profile.sync_direction,
        action,
        detached_bindings: Vec::new(),
        pending_delete_bindings: Vec::new(),
        excluded_paths: Vec::new(),
        force_full_projection_armed: false,
        remaining_excluded_bindings: 0,
      });
    }

    match action {
      GitSyncCutoverAction::DetachAndExclude => {
        let exclusions = Self::load_scope_exclusions_in_tx(tx, profile.id).await?;
        let mut scope = GitSyncWriterScope::new(exclusions);
        let mut scope_revision = profile.scope_revision;
        let mut excluded_paths = Vec::new();

        for binding in &excluded {
          let repo_path =
            RepoPath::new(binding.repo_path.clone()).map_err(|reason| GitSyncStoreError::Validation(reason.into()))?;
          let updated = sqlx::query(
            "UPDATE git_sync_document_bindings
             SET tombstone = true, updated_at = now()
             WHERE id = $1 AND profile_id = $2 AND NOT tombstone",
          )
          .bind(binding.binding_id)
          .bind(profile.id)
          .execute(&mut *tx)
          .await
          .map_err(Self::map_db_err)?
          .rows_affected();
          if updated != 1 {
            return Err(GitSyncStoreError::Validation(format!(
              "excluded binding {} changed concurrently during cutover",
              binding.binding_id
            )));
          }

          let inside_root = is_nested_scope_path(&profile.root_path, &repo_path)
            .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;
          let already_excluded = scope
            .excludes(repo_path.as_str())
            .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;
          if inside_root && !already_excluded {
            Self::insert_file_scope_exclusion_in_tx(
              tx,
              profile,
              &repo_path,
              None,
              operation_id,
              &mut scope_revision,
              &mut scope,
            )
            .await?;
            excluded_paths.push(binding.repo_path.clone());
          }
        }

        sqlx::query("UPDATE git_sync_profiles SET updated_at = now() WHERE id = $1")
          .bind(profile.id)
          .execute(&mut *tx)
          .await
          .map_err(Self::map_db_err)?;

        let remaining_excluded_bindings = Self::load_excluded_document_bindings(tx, profile).await?.len();
        Ok(GitSyncCutoverReport {
          operation_id,
          profile_id: profile.id,
          sync_direction: profile.sync_direction,
          action,
          detached_bindings: excluded,
          pending_delete_bindings: Vec::new(),
          excluded_paths,
          force_full_projection_armed: false,
          remaining_excluded_bindings,
        })
      }
      GitSyncCutoverAction::DeleteInGitOnSync => {
        let armed = sqlx::query(
          "UPDATE git_sync_profiles
           SET force_full_projection = TRUE, updated_at = now()
           WHERE id = $1 AND force_full_projection = FALSE",
        )
        .bind(profile.id)
        .execute(&mut *tx)
        .await
        .map_err(Self::map_db_err)?
        .rows_affected()
          > 0;

        let remaining_excluded_bindings = excluded.len();
        Ok(GitSyncCutoverReport {
          operation_id,
          profile_id: profile.id,
          sync_direction: profile.sync_direction,
          action,
          detached_bindings: Vec::new(),
          pending_delete_bindings: excluded,
          excluded_paths: Vec::new(),
          force_full_projection_armed: armed || profile.force_full_projection,
          remaining_excluded_bindings,
        })
      }
    }
  }

  async fn load_excluded_document_bindings(
    conn: &mut PgConnection,
    profile: &GitSyncProfile,
  ) -> GitSyncResult<Vec<GitSyncExcludedBinding>> {
    let planned_action = GitSyncCutoverAction::for_direction(profile.sync_direction);
    let rows = sqlx::query(
      "SELECT binding.id AS binding_id,
              binding.doc_id,
              COALESCE(document.title, '') AS doc_title,
              document.doc_kind,
              binding.sync_id,
              binding.repo_path
       FROM git_sync_document_bindings binding
       JOIN docs document ON document.id = binding.doc_id
       WHERE binding.profile_id = $1
         AND NOT binding.tombstone
         AND document.workspace_id = $2
         AND document.doc_kind <> 'content'
       ORDER BY binding.repo_path ASC, binding.id ASC",
    )
    .bind(profile.id)
    .bind(profile.workspace_id)
    .fetch_all(&mut *conn)
    .await
    .map_err(Self::map_db_err)?;

    Ok(
      rows
        .into_iter()
        .map(|row| GitSyncExcludedBinding {
          binding_id: row.get("binding_id"),
          doc_id: row.get("doc_id"),
          doc_title: row.get("doc_title"),
          doc_kind: row.get("doc_kind"),
          sync_id: row.get("sync_id"),
          repo_path: row.get("repo_path"),
          planned_action,
        })
        .collect(),
    )
  }
}
