// SPDX-License-Identifier: AGPL-3.0-or-later
//! Controlled repair for Git-Sync bindings whose document ownership drifted
//! across workspaces without a Git-Sync scope handoff.
//!
//! All mutations run inside a serializable transaction with profile row locks,
//! revision fencing (`updated_at`), idle-profile guards, and explicit preservation
//! of `id`, `sync_id`, `repo_path`, `content_hash`, `structure_hash`,
//! `last_commit_oid`, and every `baseline_*` column.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, SecondsFormat, Utc};
use myoxus_application::git_sync::export::{GitSyncWriterScope, is_nested_scope_path};
use myoxus_domain::git_sync::{GitSyncProfile, GitSyncScopeExclusion, RepoPath};
use serde::Serialize;
use sqlx::{PgConnection, Row};
use uuid::Uuid;

use super::SqlxGitSyncStore;
use super::types::{GitSyncResult, GitSyncStoreError, PROFILE_SELECT};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GitSyncBindingRepairMode {
  /// Reassign mismatched document bindings to a target profile owning the
  /// documents' current workspace on the same repository and branch.
  Reassign,
  /// Realign `binding.workspace_id` back to the profile's workspace when the
  /// underlying document already lives in the profile's workspace.
  AlignWorkspace,
  /// Tombstone mismatched bindings while preserving their sync identity and
  /// baseline columns, optionally adding file-level source exclusions.
  Detach,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitSyncCandidateProfile {
  pub profile_id: Uuid,
  pub workspace_id: Uuid,
  pub repo_url: String,
  pub branch: String,
  pub root_path: String,
  pub enabled: bool,
  pub same_repository_branch: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitSyncMismatchedDocumentBinding {
  pub binding_id: Uuid,
  pub doc_id: Uuid,
  pub doc_title: Option<String>,
  pub doc_deleted_at: Option<DateTime<Utc>>,
  pub sync_id: Uuid,
  pub repo_path: String,
  pub binding_workspace_id: Uuid,
  pub document_workspace_id: Option<Uuid>,
  pub content_hash: Option<String>,
  pub last_commit_oid: Option<String>,
  pub baseline_content_hash: Option<String>,
  pub baseline_commit_oid: Option<String>,
  pub open_conflict_count: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitSyncMismatchedFileBinding {
  pub binding_id: Uuid,
  pub blob_key: String,
  pub repo_path: String,
  pub binding_workspace_id: Uuid,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitSyncBindingRepairPreview {
  pub profile_id: Uuid,
  pub profile_workspace_id: Uuid,
  pub profile_enabled: bool,
  pub profile_updated_at: String,
  pub scope_revision: i64,
  pub repo_url: String,
  pub branch: String,
  pub root_path: String,
  pub mismatched_document_bindings: Vec<GitSyncMismatchedDocumentBinding>,
  pub mismatched_file_bindings: Vec<GitSyncMismatchedFileBinding>,
  pub candidate_target_profiles: Vec<GitSyncCandidateProfile>,
}

#[derive(Debug, Clone)]
pub struct GitSyncBindingRepairRequest {
  pub profile_id: Uuid,
  pub expected_profile_updated_at: DateTime<Utc>,
  pub mode: GitSyncBindingRepairMode,
  pub target_profile_id: Option<Uuid>,
  pub binding_ids: Vec<Uuid>,
  pub exclude_source_path: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitSyncRepairedBindingSummary {
  pub binding_id: Uuid,
  pub doc_id: Uuid,
  pub sync_id: Uuid,
  pub repo_path: String,
  pub previous_profile_id: Uuid,
  pub new_profile_id: Uuid,
  pub previous_workspace_id: Uuid,
  pub new_workspace_id: Uuid,
  pub tombstoned: bool,
  pub baseline_commit_oid: Option<String>,
  pub baseline_content_hash: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitSyncBindingRepairReport {
  pub mode: GitSyncBindingRepairMode,
  pub repair_operation_id: Uuid,
  pub source_profile_id: Uuid,
  pub target_profile_id: Option<Uuid>,
  pub repaired_bindings: Vec<GitSyncRepairedBindingSummary>,
  pub excluded_source_paths: Vec<String>,
  pub remaining_mismatched_document_bindings: usize,
  pub preserved_sync_identities_and_baselines: bool,
}

impl SqlxGitSyncStore {
  /// Inspect active Git-Sync document and file bindings whose workspace
  /// ownership conflicts with `profile_id`, without mutating any state.
  #[tracing::instrument(skip(self), fields(%profile_id))]
  pub async fn preview_binding_repair(&self, profile_id: Uuid) -> GitSyncResult<GitSyncBindingRepairPreview> {
    let profile = self.get_profile(profile_id).await?;
    let mut conn = self.pool.acquire().await.map_err(Self::map_db_err)?;
    let mismatched_document_bindings = Self::load_mismatched_document_bindings(&mut conn, &profile).await?;
    let mismatched_file_bindings = Self::load_mismatched_file_bindings(&mut conn, &profile).await?;

    let target_workspaces = mismatched_document_bindings
      .iter()
      .filter_map(|binding| binding.document_workspace_id)
      .filter(|workspace_id| *workspace_id != profile.workspace_id)
      .collect::<BTreeSet<_>>()
      .into_iter()
      .collect::<Vec<_>>();
    let mut candidate_target_profiles = Vec::new();
    if !target_workspaces.is_empty() {
      let rows = sqlx::query(
        "SELECT id, workspace_id, repo_url, branch, root_path, enabled
         FROM git_sync_profiles
         WHERE workspace_id = ANY($1)
         ORDER BY workspace_id ASC, id ASC",
      )
      .bind(&target_workspaces)
      .fetch_all(&mut *conn)
      .await
      .map_err(Self::map_db_err)?;
      for row in rows {
        let repo_url: String = row.get("repo_url");
        let branch: String = row.get("branch");
        let same_repository_branch = repo_url == profile.repo_url && branch == profile.branch;
        candidate_target_profiles.push(GitSyncCandidateProfile {
          profile_id: row.get("id"),
          workspace_id: row.get("workspace_id"),
          repo_url,
          branch,
          root_path: row.get("root_path"),
          enabled: row.get("enabled"),
          same_repository_branch,
        });
      }
    }

    if !mismatched_document_bindings.is_empty() || !mismatched_file_bindings.is_empty() {
      let mismatched_binding_ids = mismatched_document_bindings
        .iter()
        .map(|binding| binding.binding_id)
        .collect::<Vec<_>>();
      let mismatched_doc_ids = mismatched_document_bindings
        .iter()
        .map(|binding| binding.doc_id)
        .collect::<Vec<_>>();
      let candidate_target_profile_ids = candidate_target_profiles
        .iter()
        .map(|candidate| candidate.profile_id)
        .collect::<Vec<_>>();
      tracing::warn!(
        %profile_id,
        profile_workspace_id = %profile.workspace_id,
        profile_enabled = profile.enabled,
        scope_revision = profile.scope_revision,
        mismatched_doc_count = mismatched_document_bindings.len(),
        mismatched_file_count = mismatched_file_bindings.len(),
        ?mismatched_binding_ids,
        ?mismatched_doc_ids,
        ?candidate_target_profile_ids,
        "git_sync.binding_repair.preview_detected_mismatch"
      );
    } else {
      tracing::info!(
        %profile_id,
        profile_workspace_id = %profile.workspace_id,
        "git_sync.binding_repair.preview_clean"
      );
    }

    Ok(GitSyncBindingRepairPreview {
      profile_id: profile.id,
      profile_workspace_id: profile.workspace_id,
      profile_enabled: profile.enabled,
      profile_updated_at: profile.updated_at.to_rfc3339_opts(SecondsFormat::Nanos, true),
      scope_revision: profile.scope_revision,
      repo_url: profile.repo_url,
      branch: profile.branch,
      root_path: profile.root_path,
      mismatched_document_bindings,
      mismatched_file_bindings,
      candidate_target_profiles,
    })
  }

  /// Apply a controlled, revision-fenced binding ownership repair while
  /// preserving `id`, `sync_id`, `repo_path`, hashes, and all baseline columns.
  #[tracing::instrument(skip(self, request), fields(source_profile_id = %request.profile_id, target_profile_id = ?request.target_profile_id, mode = ?request.mode, exclude_source_path = request.exclude_source_path))]
  pub async fn apply_binding_repair(
    &self,
    request: GitSyncBindingRepairRequest,
  ) -> GitSyncResult<GitSyncBindingRepairReport> {
    let source_profile_id = request.profile_id;
    let target_profile_id = request.target_profile_id;
    let mode = request.mode;
    self.apply_binding_repair_inner(request).await.inspect_err(|error| {
      tracing::warn!(
        %source_profile_id,
        ?target_profile_id,
        ?mode,
        error = %error,
        "git_sync.binding_repair.rejected"
      );
    })
  }

  async fn apply_binding_repair_inner(
    &self,
    request: GitSyncBindingRepairRequest,
  ) -> GitSyncResult<GitSyncBindingRepairReport> {
    if request.mode == GitSyncBindingRepairMode::Reassign && request.target_profile_id.is_none() {
      return Err(GitSyncStoreError::Validation(
        "reassign mode requires --target-profile".into(),
      ));
    }
    if request.mode != GitSyncBindingRepairMode::Reassign && request.target_profile_id.is_some() {
      return Err(GitSyncStoreError::Validation(
        "--target-profile is only valid with --mode reassign".into(),
      ));
    }
    if request.mode == GitSyncBindingRepairMode::AlignWorkspace && request.exclude_source_path {
      return Err(GitSyncStoreError::Validation(
        "--exclude-source-path is not valid with --mode align-workspace".into(),
      ));
    }
    if request.target_profile_id == Some(request.profile_id) {
      return Err(GitSyncStoreError::Validation(
        "target profile must be different from source profile".into(),
      ));
    }

    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL SERIALIZABLE")
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;

    let mut locked_profile_ids = vec![request.profile_id];
    if let Some(target_id) = request.target_profile_id {
      locked_profile_ids.push(target_id);
    }
    locked_profile_ids.sort();
    locked_profile_ids.dedup();

    sqlx::query_scalar::<_, Uuid>("SELECT id FROM git_sync_profiles WHERE id = ANY($1) ORDER BY id ASC FOR UPDATE")
      .bind(&locked_profile_ids)
      .fetch_all(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;

    let locked_rows = sqlx::query(sqlx::AssertSqlSafe(format!(
      "{PROFILE_SELECT} WHERE p.id = ANY($1) ORDER BY p.id ASC"
    )))
    .bind(&locked_profile_ids)
    .fetch_all(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    let mut locked_profiles = BTreeMap::<Uuid, GitSyncProfile>::new();
    for row in locked_rows {
      let profile = Self::map_profile_row(row)?;
      locked_profiles.insert(profile.id, profile);
    }
    let source = locked_profiles
      .get(&request.profile_id)
      .cloned()
      .ok_or(GitSyncStoreError::NotFound)?;
    let target = match request.target_profile_id {
      Some(target_id) => Some(
        locked_profiles
          .get(&target_id)
          .cloned()
          .ok_or(GitSyncStoreError::NotFound)?,
      ),
      None => None,
    };

    if source.updated_at != request.expected_profile_updated_at {
      return Err(GitSyncStoreError::Validation(format!(
        "MIX_GIT_SYNC_REPAIR_STALE: profile {} changed since preview (expected {}, current {})",
        source.id,
        request
          .expected_profile_updated_at
          .to_rfc3339_opts(SecondsFormat::Nanos, true),
        source.updated_at.to_rfc3339_opts(SecondsFormat::Nanos, true),
      )));
    }
    if source.enabled {
      return Err(GitSyncStoreError::Validation(format!(
        "source profile {} must be disabled before repairing bindings",
        source.id
      )));
    }
    if let Some(target_profile) = &target
      && target_profile.enabled
    {
      return Err(GitSyncStoreError::Validation(format!(
        "target profile {} must be disabled before repairing bindings",
        target_profile.id
      )));
    }

    Self::assert_profiles_idle_in_tx(&mut tx, &locked_profile_ids).await?;

    let all_mismatched = Self::load_mismatched_document_bindings(&mut tx, &source).await?;
    let selected = if request.binding_ids.is_empty() {
      all_mismatched.clone()
    } else {
      let requested = request.binding_ids.iter().copied().collect::<BTreeSet<_>>();
      let matched = all_mismatched
        .iter()
        .filter(|binding| requested.contains(&binding.binding_id))
        .cloned()
        .collect::<Vec<_>>();
      if matched.len() != requested.len() {
        let found = matched
          .iter()
          .map(|binding| binding.binding_id)
          .collect::<BTreeSet<_>>();
        let missing = requested
          .difference(&found)
          .map(Uuid::to_string)
          .collect::<Vec<_>>()
          .join(", ");
        return Err(GitSyncStoreError::Validation(format!(
          "requested binding IDs are not active mismatched bindings on profile {}: [{}]",
          source.id, missing
        )));
      }
      matched
    };

    if selected.is_empty() {
      let repair_operation_id = Uuid::new_v4();
      tx.commit().await.map_err(Self::map_db_err)?;
      tracing::info!(
        %repair_operation_id,
        source_profile_id = %source.id,
        source_workspace_id = %source.workspace_id,
        target_profile_id = ?target.as_ref().map(|profile| profile.id),
        mode = ?request.mode,
        "git_sync.binding_repair.noop_clean"
      );
      return Ok(GitSyncBindingRepairReport {
        mode: request.mode,
        repair_operation_id,
        source_profile_id: source.id,
        target_profile_id: target.as_ref().map(|profile| profile.id),
        repaired_bindings: Vec::new(),
        excluded_source_paths: Vec::new(),
        remaining_mismatched_document_bindings: 0,
        preserved_sync_identities_and_baselines: true,
      });
    }

    let conflicted = selected
      .iter()
      .filter(|binding| binding.open_conflict_count > 0)
      .map(|binding| binding.binding_id.to_string())
      .collect::<Vec<_>>();
    if !conflicted.is_empty() {
      return Err(GitSyncStoreError::Validation(format!(
        "cannot repair bindings with open conflicts: [{}]",
        conflicted.join(", ")
      )));
    }

    let source_exclusions = Self::load_scope_exclusions_in_tx(&mut tx, source.id).await?;
    let mut source_scope = GitSyncWriterScope::new(source_exclusions);
    let mut source_scope_revision = source.scope_revision;
    let repair_operation_id = Uuid::new_v4();
    let mut excluded_source_paths = Vec::new();
    let mut repaired_bindings = Vec::with_capacity(selected.len());

    match request.mode {
      GitSyncBindingRepairMode::Reassign => {
        let target = target.as_ref().expect("target profile validated");
        if target.repo_url != source.repo_url || target.branch != source.branch {
          return Err(GitSyncStoreError::Validation(format!(
            "target profile {} targets a different repository or branch than source profile {}; preserving baselines requires the same repository and branch (use --mode detach if moving to a separate repository)",
            target.id, source.id
          )));
        }
        let target_exclusions = Self::load_scope_exclusions_in_tx(&mut tx, target.id).await?;
        let target_scope = GitSyncWriterScope::new(target_exclusions);

        for binding in &selected {
          if binding.doc_deleted_at.is_some() {
            return Err(GitSyncStoreError::Validation(format!(
              "binding {} targets deleted document {}; use --mode detach instead",
              binding.binding_id, binding.doc_id
            )));
          }
          if binding.document_workspace_id != Some(target.workspace_id) {
            return Err(GitSyncStoreError::Validation(format!(
              "binding {} targets document {} in workspace {:?}, not target profile workspace {}",
              binding.binding_id, binding.doc_id, binding.document_workspace_id, target.workspace_id
            )));
          }
          let repo_path =
            RepoPath::new(binding.repo_path.clone()).map_err(|reason| GitSyncStoreError::Validation(reason.into()))?;
          let inside_target_root = is_nested_scope_path(&target.root_path, &repo_path)
            .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;
          if !inside_target_root {
            return Err(GitSyncStoreError::Validation(format!(
              "binding {} path '{}' is outside target profile {} root '{}'",
              binding.binding_id, binding.repo_path, target.id, target.root_path
            )));
          }
          let excluded_by_target = target_scope
            .excludes(repo_path.as_str())
            .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;
          if excluded_by_target {
            return Err(GitSyncStoreError::Validation(format!(
              "binding {} path '{}' is excluded by target profile {} scope fences",
              binding.binding_id, binding.repo_path, target.id
            )));
          }
          let inside_source_root = is_nested_scope_path(&source.root_path, &repo_path)
            .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;
          let excluded_by_source = source_scope
            .excludes(repo_path.as_str())
            .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;
          if inside_source_root && !excluded_by_source && !request.exclude_source_path {
            return Err(GitSyncStoreError::Validation(format!(
              "binding {} path '{}' still lies inside source profile {} writer scope; pass --exclude-source-path to add a file-level scope fence on the source profile",
              binding.binding_id, binding.repo_path, source.id
            )));
          }

          let collision: bool = sqlx::query_scalar(
            "SELECT EXISTS(
               SELECT 1
               FROM git_sync_bindings
               WHERE profile_id = $1
                 AND NOT tombstone
                 AND (repo_path = $2 OR sync_id = $3 OR doc_id = $4)
             )",
          )
          .bind(target.id)
          .bind(&binding.repo_path)
          .bind(binding.sync_id)
          .bind(binding.doc_id)
          .fetch_one(&mut *tx)
          .await
          .map_err(Self::map_db_err)?;
          if collision {
            return Err(GitSyncStoreError::Validation(format!(
              "target profile {} already has an active binding colliding with binding {} (path '{}', sync_id {}, doc_id {})",
              target.id, binding.binding_id, binding.repo_path, binding.sync_id, binding.doc_id
            )));
          }

          let source_blob_key: Option<String> = sqlx::query_scalar(
            "SELECT source_blob_key
             FROM git_sync_document_bindings
             WHERE id = $1 AND profile_id = $2 AND NOT tombstone
             FOR UPDATE",
          )
          .bind(binding.binding_id)
          .bind(source.id)
          .fetch_optional(&mut *tx)
          .await
          .map_err(Self::map_db_err)?
          .flatten();
          if let Some(ref key) = source_blob_key {
            let blob_present: bool = sqlx::query_scalar(
              "SELECT EXISTS(
                 SELECT 1 FROM blobs
                 WHERE workspace_id = $1 AND key = $2 AND deleted_at IS NULL
               )",
            )
            .bind(target.workspace_id)
            .bind(key)
            .fetch_one(&mut *tx)
            .await
            .map_err(Self::map_db_err)?;
            if !blob_present {
              return Err(GitSyncStoreError::Validation(format!(
                "binding {} references source_blob_key '{}' missing from target workspace {}; use detach mode",
                binding.binding_id, key, target.workspace_id
              )));
            }
          }

          let updated = sqlx::query(
            "UPDATE git_sync_document_bindings
             SET profile_id = $2,
                 workspace_id = $3,
                 updated_at = now()
             WHERE id = $1
               AND profile_id = $4
               AND NOT tombstone",
          )
          .bind(binding.binding_id)
          .bind(target.id)
          .bind(target.workspace_id)
          .bind(source.id)
          .execute(&mut *tx)
          .await
          .map_err(Self::map_db_err)?
          .rows_affected();
          if updated != 1 {
            return Err(GitSyncStoreError::Validation(format!(
              "binding {} changed concurrently during repair",
              binding.binding_id
            )));
          }

          if request.exclude_source_path && inside_source_root && !excluded_by_source {
            Self::insert_file_scope_exclusion_in_tx(
              &mut tx,
              &source,
              &repo_path,
              Some(target.id),
              repair_operation_id,
              &mut source_scope_revision,
              &mut source_scope,
            )
            .await?;
            excluded_source_paths.push(binding.repo_path.clone());
          }

          repaired_bindings.push(GitSyncRepairedBindingSummary {
            binding_id: binding.binding_id,
            doc_id: binding.doc_id,
            sync_id: binding.sync_id,
            repo_path: binding.repo_path.clone(),
            previous_profile_id: source.id,
            new_profile_id: target.id,
            previous_workspace_id: binding.binding_workspace_id,
            new_workspace_id: target.workspace_id,
            tombstoned: false,
            baseline_commit_oid: binding.baseline_commit_oid.clone(),
            baseline_content_hash: binding.baseline_content_hash.clone(),
          });
        }

        sqlx::query("UPDATE git_sync_profiles SET updated_at = now() WHERE id = ANY($1)")
          .bind([source.id, target.id])
          .execute(&mut *tx)
          .await
          .map_err(Self::map_db_err)?;

        let target_remaining = Self::load_mismatched_document_bindings(&mut tx, target).await?;
        if !target_remaining.is_empty() {
          return Err(GitSyncStoreError::Validation(format!(
            "target profile {} still has {} mismatched active document bindings after repair",
            target.id,
            target_remaining.len()
          )));
        }
      }
      GitSyncBindingRepairMode::AlignWorkspace => {
        for binding in &selected {
          if binding.doc_deleted_at.is_some() {
            return Err(GitSyncStoreError::Validation(format!(
              "binding {} targets deleted document {}; use --mode detach instead",
              binding.binding_id, binding.doc_id
            )));
          }
          if binding.document_workspace_id != Some(source.workspace_id) {
            return Err(GitSyncStoreError::Validation(format!(
              "binding {} document {} currently belongs to workspace {:?}, not source profile workspace {}; use --mode reassign or --mode detach",
              binding.binding_id, binding.doc_id, binding.document_workspace_id, source.workspace_id
            )));
          }
          let source_blob_key: Option<String> = sqlx::query_scalar(
            "SELECT source_blob_key
             FROM git_sync_document_bindings
             WHERE id = $1 AND profile_id = $2 AND NOT tombstone
             FOR UPDATE",
          )
          .bind(binding.binding_id)
          .bind(source.id)
          .fetch_optional(&mut *tx)
          .await
          .map_err(Self::map_db_err)?
          .flatten();
          if let Some(ref key) = source_blob_key {
            let blob_present: bool = sqlx::query_scalar(
              "SELECT EXISTS(
                 SELECT 1 FROM blobs
                 WHERE workspace_id = $1 AND key = $2 AND deleted_at IS NULL
               )",
            )
            .bind(source.workspace_id)
            .bind(key)
            .fetch_one(&mut *tx)
            .await
            .map_err(Self::map_db_err)?;
            if !blob_present {
              return Err(GitSyncStoreError::Validation(format!(
                "binding {} references source_blob_key '{}' missing from source workspace {}; use detach mode",
                binding.binding_id, key, source.workspace_id
              )));
            }
          }
          let updated = sqlx::query(
            "UPDATE git_sync_document_bindings
             SET workspace_id = $2,
                 updated_at = now()
             WHERE id = $1
               AND profile_id = $3
               AND NOT tombstone",
          )
          .bind(binding.binding_id)
          .bind(source.workspace_id)
          .bind(source.id)
          .execute(&mut *tx)
          .await
          .map_err(Self::map_db_err)?
          .rows_affected();
          if updated != 1 {
            return Err(GitSyncStoreError::Validation(format!(
              "binding {} changed concurrently during repair",
              binding.binding_id
            )));
          }
          repaired_bindings.push(GitSyncRepairedBindingSummary {
            binding_id: binding.binding_id,
            doc_id: binding.doc_id,
            sync_id: binding.sync_id,
            repo_path: binding.repo_path.clone(),
            previous_profile_id: source.id,
            new_profile_id: source.id,
            previous_workspace_id: binding.binding_workspace_id,
            new_workspace_id: source.workspace_id,
            tombstoned: false,
            baseline_commit_oid: binding.baseline_commit_oid.clone(),
            baseline_content_hash: binding.baseline_content_hash.clone(),
          });
        }
        sqlx::query("UPDATE git_sync_profiles SET updated_at = now() WHERE id = $1")
          .bind(source.id)
          .execute(&mut *tx)
          .await
          .map_err(Self::map_db_err)?;
      }
      GitSyncBindingRepairMode::Detach => {
        for binding in &selected {
          let repo_path =
            RepoPath::new(binding.repo_path.clone()).map_err(|reason| GitSyncStoreError::Validation(reason.into()))?;
          let updated = sqlx::query(
            "UPDATE git_sync_document_bindings
             SET tombstone = true,
                 workspace_id = $2,
                 updated_at = now()
             WHERE id = $1
               AND profile_id = $3
               AND NOT tombstone",
          )
          .bind(binding.binding_id)
          .bind(source.workspace_id)
          .bind(source.id)
          .execute(&mut *tx)
          .await
          .map_err(Self::map_db_err)?
          .rows_affected();
          if updated != 1 {
            return Err(GitSyncStoreError::Validation(format!(
              "binding {} changed concurrently during repair",
              binding.binding_id
            )));
          }
          if request.exclude_source_path {
            let inside_source_root = is_nested_scope_path(&source.root_path, &repo_path)
              .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;
            let excluded_by_source = source_scope
              .excludes(repo_path.as_str())
              .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;
            if inside_source_root && !excluded_by_source {
              Self::insert_file_scope_exclusion_in_tx(
                &mut tx,
                &source,
                &repo_path,
                None,
                repair_operation_id,
                &mut source_scope_revision,
                &mut source_scope,
              )
              .await?;
              excluded_source_paths.push(binding.repo_path.clone());
            }
          }
          repaired_bindings.push(GitSyncRepairedBindingSummary {
            binding_id: binding.binding_id,
            doc_id: binding.doc_id,
            sync_id: binding.sync_id,
            repo_path: binding.repo_path.clone(),
            previous_profile_id: source.id,
            new_profile_id: source.id,
            previous_workspace_id: binding.binding_workspace_id,
            new_workspace_id: source.workspace_id,
            tombstoned: true,
            baseline_commit_oid: binding.baseline_commit_oid.clone(),
            baseline_content_hash: binding.baseline_content_hash.clone(),
          });
        }
        sqlx::query("UPDATE git_sync_profiles SET updated_at = now() WHERE id = $1")
          .bind(source.id)
          .execute(&mut *tx)
          .await
          .map_err(Self::map_db_err)?;
      }
    }

    let remaining_mismatched_document_bindings = Self::load_mismatched_document_bindings(&mut tx, &source).await?.len();
    tx.commit().await.map_err(Self::map_db_err)?;

    let repaired_binding_ids = repaired_bindings
      .iter()
      .map(|summary| summary.binding_id)
      .collect::<Vec<_>>();
    let repaired_doc_ids = repaired_bindings
      .iter()
      .map(|summary| summary.doc_id)
      .collect::<Vec<_>>();
    let repaired_sync_ids = repaired_bindings
      .iter()
      .map(|summary| summary.sync_id)
      .collect::<Vec<_>>();
    tracing::info!(
      %repair_operation_id,
      source_profile_id = %source.id,
      source_workspace_id = %source.workspace_id,
      target_profile_id = ?target.as_ref().map(|profile| profile.id),
      target_workspace_id = ?target.as_ref().map(|profile| profile.workspace_id),
      mode = ?request.mode,
      repaired_count = repaired_bindings.len(),
      ?repaired_binding_ids,
      ?repaired_doc_ids,
      ?repaired_sync_ids,
      excluded_source_paths = ?excluded_source_paths,
      remaining_mismatched_document_bindings,
      "git_sync.binding_repair.applied"
    );

    Ok(GitSyncBindingRepairReport {
      mode: request.mode,
      repair_operation_id,
      source_profile_id: source.id,
      target_profile_id: target.as_ref().map(|profile| profile.id),
      repaired_bindings,
      excluded_source_paths,
      remaining_mismatched_document_bindings,
      preserved_sync_identities_and_baselines: true,
    })
  }

  async fn load_mismatched_document_bindings(
    conn: &mut PgConnection,
    profile: &GitSyncProfile,
  ) -> GitSyncResult<Vec<GitSyncMismatchedDocumentBinding>> {
    let rows = sqlx::query(
      "SELECT binding.id AS binding_id,
              binding.doc_id,
              document.title AS doc_title,
              document.deleted_at AS doc_deleted_at,
              binding.sync_id,
              binding.repo_path,
              binding.workspace_id AS binding_workspace_id,
              document.workspace_id AS document_workspace_id,
              binding.content_hash,
              binding.last_commit_oid,
              binding.baseline_content_hash,
              binding.baseline_commit_oid,
              (
                SELECT count(*)
                FROM git_sync_conflicts c
                WHERE c.binding_id = binding.id
                  AND c.resolution = 'Open'
              ) AS open_conflict_count
       FROM git_sync_document_bindings binding
       LEFT JOIN docs document ON document.id = binding.doc_id
       WHERE binding.profile_id = $1
         AND NOT binding.tombstone
         AND (
           binding.workspace_id <> $2
           OR (document.id IS NOT NULL AND document.workspace_id <> $2)
         )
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
        .map(|row| GitSyncMismatchedDocumentBinding {
          binding_id: row.get("binding_id"),
          doc_id: row.get("doc_id"),
          doc_title: row.get("doc_title"),
          doc_deleted_at: row.get("doc_deleted_at"),
          sync_id: row.get("sync_id"),
          repo_path: row.get("repo_path"),
          binding_workspace_id: row.get("binding_workspace_id"),
          document_workspace_id: row.get("document_workspace_id"),
          content_hash: row.get("content_hash"),
          last_commit_oid: row.get("last_commit_oid"),
          baseline_content_hash: row.get("baseline_content_hash"),
          baseline_commit_oid: row.get("baseline_commit_oid"),
          open_conflict_count: row.get("open_conflict_count"),
        })
        .collect(),
    )
  }

  async fn load_mismatched_file_bindings(
    conn: &mut PgConnection,
    profile: &GitSyncProfile,
  ) -> GitSyncResult<Vec<GitSyncMismatchedFileBinding>> {
    let rows = sqlx::query(
      "SELECT id AS binding_id, blob_key, repo_path, workspace_id AS binding_workspace_id
       FROM git_sync_file_bindings
       WHERE profile_id = $1
         AND NOT tombstoned
         AND workspace_id <> $2
       ORDER BY repo_path ASC, id ASC",
    )
    .bind(profile.id)
    .bind(profile.workspace_id)
    .fetch_all(&mut *conn)
    .await
    .map_err(Self::map_db_err)?;

    Ok(
      rows
        .into_iter()
        .map(|row| GitSyncMismatchedFileBinding {
          binding_id: row.get("binding_id"),
          blob_key: row.get("blob_key"),
          repo_path: row.get("repo_path"),
          binding_workspace_id: row.get("binding_workspace_id"),
        })
        .collect(),
    )
  }

  pub(super) async fn load_scope_exclusions_in_tx(
    conn: &mut PgConnection,
    profile_id: Uuid,
  ) -> GitSyncResult<Vec<GitSyncScopeExclusion>> {
    let rows = sqlx::query(
      "SELECT id, profile_id, repo_path, is_directory, destination_profile_id,
              originating_operation_id, scope_revision
       FROM git_sync_scope_exclusions
       WHERE profile_id = $1
       ORDER BY scope_revision ASC",
    )
    .bind(profile_id)
    .fetch_all(&mut *conn)
    .await
    .map_err(Self::map_db_err)?;
    rows
      .into_iter()
      .map(|row| {
        Ok(GitSyncScopeExclusion {
          id: row.get("id"),
          profile_id: row.get("profile_id"),
          repo_path: RepoPath::new(row.get::<String, _>("repo_path"))
            .map_err(|reason| GitSyncStoreError::Validation(reason.into()))?,
          is_directory: row.get("is_directory"),
          destination_profile_id: row.get("destination_profile_id"),
          originating_operation_id: row.get("originating_operation_id"),
          scope_revision: row.get("scope_revision"),
        })
      })
      .collect()
  }

  pub(super) async fn assert_profiles_idle_in_tx(conn: &mut PgConnection, profile_ids: &[Uuid]) -> GitSyncResult<()> {
    let busy: bool = sqlx::query_scalar(
      "SELECT EXISTS(
         SELECT 1 FROM git_sync_runs
         WHERE profile_id = ANY($1)
           AND (status IN ('Pending', 'Running') OR reconciliation_required)
       )
       OR EXISTS(
         SELECT 1 FROM git_sync_partial_sessions
         WHERE profile_id = ANY($1) AND status = 'Open'
       )
       OR EXISTS(
         SELECT 1 FROM git_sync_bootstrap_attempts
         WHERE profile_id = ANY($1) AND phase IN ('Prepared', 'RemoteApplied')
       )
       OR EXISTS(
         SELECT 1
         FROM git_sync_profiles p
         JOIN git_sync_credentials c ON c.id = p.credential_id
         JOIN git_token_rotation r ON r.profile_id = c.profile_id
         WHERE p.id = ANY($1) AND r.state = 'Rotating'
       )
       OR EXISTS(
         SELECT 1
         FROM workspace_content_extract_targets
         WHERE git_sync_pending
           AND (git_sync_plan->>'sourceProfileId') = ANY(SELECT id::text FROM unnest($1::uuid[]) AS id)
       )",
    )
    .bind(profile_ids)
    .fetch_one(&mut *conn)
    .await
    .map_err(Self::map_db_err)?;
    if busy {
      return Err(GitSyncStoreError::Validation(
        "affected Git-Sync profile has an active run, pending reconciliation, open partial session, bootstrap attempt, token rotation, or pending extract handoff".into(),
      ));
    }
    Ok(())
  }

  pub(super) async fn insert_file_scope_exclusion_in_tx(
    conn: &mut PgConnection,
    source: &GitSyncProfile,
    repo_path: &RepoPath,
    destination_profile_id: Option<Uuid>,
    originating_operation_id: Uuid,
    scope_revision: &mut i64,
    source_scope: &mut GitSyncWriterScope,
  ) -> GitSyncResult<()> {
    if repo_path.as_str().eq_ignore_ascii_case(&source.manifest_path) {
      return Err(GitSyncStoreError::Validation(format!(
        "cannot add scope exclusion for profile manifest path '{}'",
        source.manifest_path
      )));
    }
    let next_revision = *scope_revision + 1;
    let updated = sqlx::query(
      "UPDATE git_sync_profiles
       SET scope_revision = $2, updated_at = now()
       WHERE id = $1 AND scope_revision = $3",
    )
    .bind(source.id)
    .bind(next_revision)
    .bind(*scope_revision)
    .execute(&mut *conn)
    .await
    .map_err(Self::map_db_err)?
    .rows_affected();
    if updated != 1 {
      return Err(GitSyncStoreError::Validation(format!(
        "profile {} scope_revision changed concurrently during repair",
        source.id
      )));
    }
    let id: Uuid = sqlx::query_scalar(
      "INSERT INTO git_sync_scope_exclusions
         (profile_id, repo_path, is_directory, destination_profile_id, originating_operation_id, scope_revision)
       VALUES ($1, $2, false, $3, $4, $5)
       RETURNING id",
    )
    .bind(source.id)
    .bind(repo_path.as_str())
    .bind(destination_profile_id)
    .bind(originating_operation_id)
    .bind(next_revision)
    .fetch_one(&mut *conn)
    .await
    .map_err(Self::map_db_err)?;
    *scope_revision = next_revision;
    let mut updated_exclusions = source_scope.exclusions().to_vec();
    updated_exclusions.push(GitSyncScopeExclusion {
      id,
      profile_id: source.id,
      repo_path: repo_path.clone(),
      is_directory: false,
      destination_profile_id,
      originating_operation_id,
      scope_revision: next_revision,
    });
    *source_scope = GitSyncWriterScope::new(updated_exclusions);
    Ok(())
  }
}
