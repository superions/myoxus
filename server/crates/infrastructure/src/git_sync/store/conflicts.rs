// SPDX-License-Identifier: AGPL-3.0-or-later
//! Document and file conflict queries and resolution persistence for
//! [`SqlxGitSyncStore`].

use std::collections::BTreeSet;

use tracing::{debug, instrument, trace};
use uuid::Uuid;

use myoxus_application::git_sync::hierarchy::PreparedOrganizerPlan;
use myoxus_domain::git_sync::{
  ConflictResolution, GitSyncConflict, GitSyncFileBaseline, GitSyncFileBinding, GitSyncFileConflict,
};

use crate::doc::{ReplaceDocumentSnapshot, SqlxDocStore};

use super::types::{GitSyncResult, GitSyncStoreError};
use super::{SqlxGitSyncStore, conflict_observation};

/// Optional document snapshot mutation applied inside
/// [`SqlxGitSyncStore::commit_resolved_document_conflict`].
pub struct ResolvedDocumentSnapshotWrite<'a> {
  pub title: &'a str,
  pub payload: &'a [u8],
  /// Optional `document_presentation_state.primary_mode` update (e.g. `"presentation"`).
  pub primary_mode: Option<&'a str>,
}

/// Optional blob metadata + bounded search text persisted inside
/// [`SqlxGitSyncStore::commit_resolved_document_conflict`].
pub struct ResolvedDocumentBlobWrite<'a> {
  pub original_source: &'a str,
  pub blob_key: &'a str,
  pub mime: &'a str,
  pub size: usize,
  pub checksum: &'a str,
  pub extracted_search_text: Option<&'a str>,
}

/// Binding + optional baseline update persisted inside
/// [`SqlxGitSyncStore::commit_resolved_document_conflict`].
pub struct ResolvedDocumentBindingPatch {
  pub binding_id: Uuid,
  pub repo_path: String,
  pub baseline_repo_path: Option<String>,
  pub baseline_myoxus_path: Option<String>,
  pub content_hash: Option<String>,
  pub structure_hash: Option<String>,
  pub source_blob_key: Option<String>,
  pub baseline_content_hash: Option<String>,
  pub baseline_commit_oid: Option<String>,
  /// Clear `baseline_content_hash`, `baseline_commit_oid`,
  /// `baseline_myoxus_updated_at`, and `baseline_captured_at` to `NULL` so the
  /// next sync reconciles the active side as a clean `CreateInGit`.
  pub clear_baseline: bool,
  /// Persist `tombstone = true` when resolving `ModifyVsDelete` with `GitWins`,
  /// or `tombstone = false` when keeping/restoring the binding.
  pub tombstone_binding: bool,
}

/// Complete single-transaction payload for committing a resolved document
/// conflict atomically under the same sorted lock order as `commit_post_push`.
pub struct ResolvedDocumentConflictCommit<'a> {
  pub workspace_id: Uuid,
  pub profile_id: Uuid,
  pub conflict_id: Uuid,
  pub doc_id: Uuid,
  pub resolution: ConflictResolution,
  pub resolved_by: Uuid,
  pub snapshot: Option<ResolvedDocumentSnapshotWrite<'a>>,
  /// Soft-delete (`deleted_at = now()`) the content document inside the same
  /// transaction (`ModifyVsDelete` + `GitWins`), mutually exclusive with
  /// `snapshot.is_some()`.
  pub trash_document: bool,
  pub blobs: Vec<ResolvedDocumentBlobWrite<'a>>,
  /// Durable `git_sync_blob_promotions` ledger IDs (`run_id IS NULL`) marked
  /// `db_committed = true` atomically in this transaction.
  pub promotion_ids: Vec<Uuid>,
  pub organizer_plan: Option<&'a PreparedOrganizerPlan>,
  pub binding_patch: Option<ResolvedDocumentBindingPatch>,
}

/// Complete single-transaction payload for committing a resolved file conflict.
pub struct ResolvedFileConflictCommit {
  pub workspace_id: Uuid,
  pub profile_id: Uuid,
  pub conflict_id: Uuid,
  pub resolution: ConflictResolution,
  pub resolved_by: Uuid,
  pub binding: Option<GitSyncFileBinding>,
  pub baseline: Option<GitSyncFileBaseline>,
  /// Delete the per-path `git_sync_file_baselines` row for `(profile_id, repo_path)`
  /// atomically inside the resolution transaction (mutually exclusive with
  /// `baseline.is_some()`).
  pub delete_baseline_repo_path: Option<String>,
  pub register_blob_metadata: bool,
  /// Durable `git_sync_blob_promotions` ledger IDs (`run_id IS NULL`) marked
  /// `db_committed = true` atomically in this transaction.
  pub promotion_ids: Vec<Uuid>,
}

pub(super) const DOCUMENT_CONFLICT_COLUMNS: &str = "id, profile_id, binding_id, doc_id, repo_path, \
   conflict_type, resolution, base_content, myoxus_content, git_content, \
   myoxus_repo_path, git_repo_path, baseline_repo_path, myoxus_hash, git_hash, \
   created_at, resolved_at, resolved_by";

pub(super) const DOCUMENT_CONFLICT_PROJECTION_C: &str = "c.id, c.profile_id, c.binding_id, c.doc_id, c.repo_path, \
   c.conflict_type, c.resolution, c.base_content, c.myoxus_content, c.git_content, \
   c.myoxus_repo_path, c.git_repo_path, c.baseline_repo_path, c.myoxus_hash, c.git_hash, \
   COALESCE(b.source_format, 'markdown') AS source_format, \
   c.created_at, c.resolved_at, c.resolved_by";

pub(super) const DOCUMENT_CONFLICT_SELECT: &str = "SELECT c.id, c.profile_id, c.binding_id, c.doc_id, c.repo_path, \
   c.conflict_type, c.resolution, c.base_content, c.myoxus_content, c.git_content, \
   c.myoxus_repo_path, c.git_repo_path, c.baseline_repo_path, c.myoxus_hash, c.git_hash, \
   COALESCE(b.source_format, 'markdown') AS source_format, \
   c.created_at, c.resolved_at, c.resolved_by \
   FROM git_sync_conflicts c \
   LEFT JOIN git_sync_document_bindings b ON b.id = c.binding_id";

pub(super) const FILE_CONFLICT_COLUMNS: &str = "id, profile_id, run_id, binding_id, blob_key, repo_path, \
   conflict_type, resolution, git_hash, myoxus_hash, baseline_hash, created_at, resolved_at, resolved_by";

impl SqlxGitSyncStore {
  // ── Document Conflict Operations ─────────────────────────────────────

  /// Reuse identical open input, or supersede it with a fresh decision ID.
  #[instrument(skip(self, conflict), fields(conflict_id = %conflict.id, conflict_type = %conflict.conflict_type))]
  pub async fn create_conflict(&self, conflict: &GitSyncConflict) -> GitSyncResult<GitSyncConflict> {
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    let (result, created) = conflict_observation::document(&mut tx, conflict).await?;
    tx.commit().await.map_err(Self::map_db_err)?;
    debug!(conflict_id = %result.id, created, "conflict observed");
    Ok(result)
  }

  /// Fetch conflicts for a profile, optionally including resolved ones.
  ///
  /// Joins `git_sync_document_bindings.source_format` in a single query
  /// (defaulting to `'markdown'` when `binding_id IS NULL`) so GraphQL and UI
  /// consumers compute `allowedResolutions` with zero N+1 queries.
  #[instrument(skip(self))]
  pub async fn get_conflicts_by_profile(
    &self,
    profile_id: Uuid,
    include_resolved: bool,
  ) -> GitSyncResult<Vec<GitSyncConflict>> {
    let sql = if include_resolved {
      format!("{DOCUMENT_CONFLICT_SELECT} WHERE c.profile_id = $1 ORDER BY c.created_at DESC")
    } else {
      format!("{DOCUMENT_CONFLICT_SELECT} WHERE c.profile_id = $1 AND c.resolution = 'Open' ORDER BY c.created_at DESC")
    };

    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
      .bind(profile_id)
      .fetch_all(&self.pool)
      .await
      .map_err(Self::map_db_err)?;

    let conflicts = rows
      .into_iter()
      .map(Self::map_conflict_row)
      .collect::<GitSyncResult<Vec<_>>>()?;
    trace!(count = conflicts.len(), "conflicts fetched by profile");
    Ok(conflicts)
  }

  /// Fetch a single document conflict by its ID.
  #[instrument(skip(self))]
  pub async fn get_conflict(&self, conflict_id: Uuid) -> GitSyncResult<GitSyncConflict> {
    let sql = format!("{DOCUMENT_CONFLICT_SELECT} WHERE c.id = $1");
    let row = sqlx::query(sqlx::AssertSqlSafe(sql))
      .bind(conflict_id)
      .fetch_optional(&self.pool)
      .await
      .map_err(Self::map_db_err)?
      .ok_or(GitSyncStoreError::NotFound)?;

    let result = Self::map_conflict_row(row)?;
    trace!(conflict_id = %result.id, "conflict fetched by id");
    Ok(result)
  }

  /// Resolve a document conflict by updating its resolution, resolver, and timestamp.
  #[instrument(skip(self))]
  pub async fn resolve_conflict(
    &self,
    conflict_id: Uuid,
    resolution: ConflictResolution,
    resolved_by: Uuid,
  ) -> GitSyncResult<GitSyncConflict> {
    let sql = format!(
      "WITH resolved AS (
         UPDATE git_sync_conflicts
         SET resolution = $2, resolved_by = $3, resolved_at = now()
         WHERE id = $1 AND resolution = 'Open'
         RETURNING {DOCUMENT_CONFLICT_COLUMNS}
       )
       SELECT {DOCUMENT_CONFLICT_PROJECTION_C}
       FROM resolved c
       LEFT JOIN git_sync_document_bindings b ON b.id = c.binding_id"
    );
    let row = sqlx::query(sqlx::AssertSqlSafe(sql))
      .bind(conflict_id)
      .bind(resolution.to_string())
      .bind(resolved_by)
      .fetch_optional(&self.pool)
      .await
      .map_err(Self::map_db_err)?
      .ok_or(GitSyncStoreError::NotFound)?;

    let result = Self::map_conflict_row(row)?;
    debug!(conflict_id = %result.id, resolution = %result.resolution, "conflict resolved");
    Ok(result)
  }

  // ── File Conflict Operations ─────────────────────────────────────────

  /// Reuse identical open input; changed hashes/ownership supersede its ID.
  #[instrument(skip(self, conflict), fields(conflict_id = %conflict.id))]
  pub async fn create_file_conflict(&self, conflict: &GitSyncFileConflict) -> GitSyncResult<()> {
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    let (observed, created) = conflict_observation::file(&mut tx, conflict).await?;
    tx.commit().await.map_err(Self::map_db_err)?;
    debug!(conflict_id = %observed.id, created, "file conflict observed");
    Ok(())
  }

  /// Immutable conflict IDs may have been superseded since an API read. Check
  /// durable decision state before any content/baseline or remote side effect.
  pub async fn conflict_is_open(&self, id: Uuid, file: bool) -> GitSyncResult<bool> {
    let sql = if file {
      "SELECT EXISTS(SELECT 1 FROM git_sync_file_conflicts WHERE id=$1 AND resolution='Open')"
    } else {
      "SELECT EXISTS(SELECT 1 FROM git_sync_conflicts WHERE id=$1 AND resolution='Open')"
    };
    sqlx::query_scalar(sql)
      .bind(id)
      .fetch_one(&self.pool)
      .await
      .map_err(Self::map_db_err)
  }

  /// A completed run's workspace watermark does not acknowledge conflicted
  /// local content. Those documents still need an actual current projection.
  pub async fn open_conflict_document_ids(&self, profile_id: Uuid) -> GitSyncResult<Vec<Uuid>> {
    sqlx::query_scalar("SELECT doc_id FROM git_sync_conflicts WHERE profile_id=$1 AND resolution='Open'")
      .bind(profile_id)
      .fetch_all(&self.pool)
      .await
      .map_err(Self::map_db_err)
  }

  /// Return document IDs with open conflicts OR conflicts resolved via
  /// `MyoxusWins` at/after `since`, because `MyoxusWins` keeps Myoxus's older
  /// `docs.updated_at` timestamp while advancing `binding.content_hash` so the
  /// next sync must compute a live Myoxus projection/hash rather than
  /// backfilling the stale baseline.
  pub async fn projection_required_conflict_document_ids(
    &self,
    profile_id: Uuid,
    since: Option<chrono::DateTime<chrono::Utc>>,
  ) -> GitSyncResult<Vec<Uuid>> {
    match since {
      Some(cutoff) => sqlx::query_scalar(
        "SELECT DISTINCT doc_id FROM git_sync_conflicts
         WHERE profile_id = $1
           AND (resolution = 'Open' OR (resolution = 'MyoxusWins' AND resolved_at >= $2))",
      )
      .bind(profile_id)
      .bind(cutoff)
      .fetch_all(&self.pool)
      .await
      .map_err(Self::map_db_err),
      None => self.open_conflict_document_ids(profile_id).await,
    }
  }

  /// Fetch file conflicts for a profile.
  ///
  /// File conflicts are intentionally separate from document conflicts because
  /// they identify blob/binding state and do not expose mergeable text bodies.
  #[instrument(skip(self))]
  pub async fn get_file_conflicts_by_profile(
    &self,
    profile_id: Uuid,
    resolved: bool,
  ) -> GitSyncResult<Vec<GitSyncFileConflict>> {
    let sql = if resolved {
      format!(
        "SELECT {FILE_CONFLICT_COLUMNS} FROM git_sync_file_conflicts \
         WHERE profile_id = $1 AND resolution <> 'Open' ORDER BY created_at DESC"
      )
    } else {
      format!(
        "SELECT {FILE_CONFLICT_COLUMNS} FROM git_sync_file_conflicts \
         WHERE profile_id = $1 AND resolution = 'Open' ORDER BY created_at DESC"
      )
    };

    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
      .bind(profile_id)
      .fetch_all(&self.pool)
      .await
      .map_err(Self::map_db_err)?;

    rows.into_iter().map(Self::map_file_conflict_row).collect()
  }

  /// Fetch a single file conflict by its ID.
  #[instrument(skip(self))]
  pub async fn get_file_conflict(&self, conflict_id: Uuid) -> GitSyncResult<GitSyncFileConflict> {
    let sql = format!("SELECT {FILE_CONFLICT_COLUMNS} FROM git_sync_file_conflicts WHERE id = $1");
    let row = sqlx::query(sqlx::AssertSqlSafe(sql))
      .bind(conflict_id)
      .fetch_optional(&self.pool)
      .await
      .map_err(Self::map_db_err)?
      .ok_or(GitSyncStoreError::NotFound)?;

    Self::map_file_conflict_row(row)
  }

  /// Resolve a file conflict by updating its marker.
  ///
  /// The `resolution = 'Open'` guard keeps conflict resolution idempotent and
  /// prevents late GraphQL/Admin retries from overwriting the first resolver.
  #[instrument(skip(self))]
  pub async fn resolve_file_conflict(
    &self,
    conflict_id: Uuid,
    resolution: ConflictResolution,
    resolved_by: Uuid,
  ) -> GitSyncResult<GitSyncFileConflict> {
    let sql = format!(
      "UPDATE git_sync_file_conflicts \
       SET resolution = $2, resolved_by = $3, resolved_at = now() \
       WHERE id = $1 AND resolution = 'Open' \
       RETURNING {FILE_CONFLICT_COLUMNS}"
    );
    let row = sqlx::query(sqlx::AssertSqlSafe(sql))
      .bind(conflict_id)
      .bind(resolution.to_string())
      .bind(resolved_by)
      .fetch_optional(&self.pool)
      .await
      .map_err(Self::map_db_err)?
      .ok_or(GitSyncStoreError::NotFound)?;

    let result = Self::map_file_conflict_row(row)?;
    debug!(conflict_id = %result.id, resolution = %result.resolution, "file conflict resolved");
    Ok(result)
  }

  /// Atomically commit all side effects of a document conflict resolution in
  /// one PostgreSQL transaction using the exact same deterministic sorted lock
  /// order as `commit_post_push` (`git_sync_profiles FOR UPDATE` ->
  /// `db$<ws>$folders` first-create lock -> sorted `{workspace_root, organizer,
  /// leaf doc}` page-lifecycle locks -> conflict row
  /// (`git_sync_conflicts FOR UPDATE`) -> `docs FOR UPDATE`).
  #[instrument(skip(self, commit), fields(conflict_id = %commit.conflict_id, doc_id = %commit.doc_id, resolution = %commit.resolution))]
  pub async fn commit_resolved_document_conflict(
    &self,
    commit: ResolvedDocumentConflictCommit<'_>,
  ) -> GitSyncResult<GitSyncConflict> {
    if commit.resolution == ConflictResolution::Open {
      return Err(GitSyncStoreError::Validation(
        "Open is not a valid conflict resolution".to_string(),
      ));
    }
    if commit.trash_document && commit.snapshot.is_some() {
      return Err(GitSyncStoreError::Validation(
        "conflict resolution cannot simultaneously write a snapshot and trash the document".to_string(),
      ));
    }
    if commit.binding_patch.as_ref().is_some_and(|patch| {
      patch.clear_baseline
        && patch
          .baseline_content_hash
          .as_deref()
          .is_some_and(|hash| !hash.is_empty())
    }) {
      return Err(GitSyncStoreError::Validation(
        "conflict resolution binding patch cannot both clear and set baseline_content_hash".to_string(),
      ));
    }
    let organizer_plan = commit.organizer_plan.filter(|plan| !plan.is_empty());
    if let Some(plan) = organizer_plan {
      plan.validate().map_err(GitSyncStoreError::Validation)?;
    }
    let unique_promotions: BTreeSet<Uuid> = commit.promotion_ids.iter().copied().collect();
    if unique_promotions.len() != commit.promotion_ids.len() {
      return Err(GitSyncStoreError::Validation(
        "document conflict resolution contains duplicate blob promotion IDs".to_string(),
      ));
    }

    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;

    // Acquire the profile row lock FIRST, matching `commit_post_push`,
    // `conflict_observation`, `reconciliation`, and `bootstrap` so concurrent
    // sync/conflict transactions never invert `(profile, conflict, binding)`.
    let locked_profile: Option<Uuid> =
      sqlx::query_scalar("SELECT id FROM git_sync_profiles WHERE id = $1 AND workspace_id = $2 FOR UPDATE")
        .bind(commit.profile_id)
        .bind(commit.workspace_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
    if locked_profile.is_none() {
      return Err(GitSyncStoreError::NotFound);
    }

    let organizer_lock = if organizer_plan.is_some() {
      Some(
        SqlxDocStore::resolve_organizer_doc_id_for_lock_in_tx(&mut tx, commit.workspace_id)
          .await
          .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?,
      )
    } else {
      None
    };
    let organizer_doc_id = organizer_lock.map(|(id, _)| id);

    if commit.snapshot.is_some() || organizer_doc_id.is_some() || commit.trash_document {
      let mut lock_ids = BTreeSet::from([commit.workspace_id, commit.doc_id]);
      if let Some(org_id) = organizer_doc_id {
        lock_ids.insert(org_id);
      }
      let locked = lock_ids.into_iter().collect::<Vec<_>>();
      SqlxDocStore::lock_page_lifecycle_document_set(&mut tx, commit.workspace_id, &locked)
        .await
        .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;
    }
    if let Some((org_id, true)) = organizer_lock {
      SqlxDocStore::materialize_organizer_doc_row_in_tx(&mut tx, commit.workspace_id, org_id, commit.resolved_by)
        .await
        .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;
    }

    let open_conflict: Option<Uuid> = sqlx::query_scalar(
      "SELECT id FROM git_sync_conflicts
        WHERE id = $1 AND profile_id = $2 AND resolution = 'Open'
        FOR UPDATE",
    )
    .bind(commit.conflict_id)
    .bind(commit.profile_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    if open_conflict.is_none() {
      return Err(GitSyncStoreError::NotFound);
    }

    if !commit.blobs.is_empty() {
      let prepared_assets: Vec<myoxus_application::markdown::PreparedMarkdownAssetWrite> = commit
        .blobs
        .iter()
        .map(|blob| myoxus_application::markdown::PreparedMarkdownAssetWrite {
          metadata: myoxus_application::markdown::MaterializedMarkdownAsset {
            original_source: blob.original_source.to_string(),
            blob_key: blob.blob_key.to_string(),
            mime: blob.mime.to_string(),
            size: blob.size,
            checksum: blob.checksum.to_string(),
          },
          bytes: bytes::Bytes::new(),
        })
        .collect();
      crate::blob::SqlxBlobStore::new(self.pool.clone())
        .reserve_markdown_import_assets_in_tx(&mut tx, commit.workspace_id, &prepared_assets)
        .await
        .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;
      for blob in &commit.blobs {
        if let Some(text) = blob.extracted_search_text {
          crate::blob::SqlxBlobStore::set_blob_extracted_search_text_in_tx(
            &mut tx,
            commit.workspace_id,
            blob.blob_key,
            Some(text),
          )
          .await
          .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;
        }
      }
    }

    let observed_at = chrono::Utc::now();
    if commit.trash_document {
      let target: Option<(String, bool, bool)> = sqlx::query_as(
        "SELECT doc_kind, is_workspace_root, blocked
           FROM docs
          WHERE id = $1 AND workspace_id = $2
          FOR UPDATE",
      )
      .bind(commit.doc_id)
      .bind(commit.workspace_id)
      .fetch_optional(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
      let Some((doc_kind, is_workspace_root, blocked)) = target else {
        return Err(GitSyncStoreError::Validation(
          "document for conflict no longer exists in this workspace".to_string(),
        ));
      };
      if is_workspace_root || blocked || doc_kind != "content" {
        return Err(GitSyncStoreError::Validation(format!(
          "git-sync conflict resolution cannot trash protected or non-content document ({doc_kind})"
        )));
      }
      crate::document_metadata::reject_guide_content_write(&mut tx, commit.doc_id)
        .await
        .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;

      SqlxDocStore::trash_workspace_document_in_tx(
        &mut tx,
        commit.workspace_id,
        commit.doc_id,
        Some(commit.resolved_by),
        observed_at,
      )
      .await
      .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;
    }
    if let Some(snap) = commit.snapshot {
      let target: Option<(String, bool, bool, bool, Option<String>)> = sqlx::query_as(
        "SELECT doc_kind, is_workspace_root, blocked, deleted_at IS NOT NULL, external_id
           FROM docs
          WHERE id = $1 AND workspace_id = $2
          FOR UPDATE",
      )
      .bind(commit.doc_id)
      .bind(commit.workspace_id)
      .fetch_optional(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
      let Some((doc_kind, is_workspace_root, blocked, was_trashed, external_id)) = target else {
        return Err(GitSyncStoreError::Validation(
          "document for conflict no longer exists in this workspace".to_string(),
        ));
      };
      if is_workspace_root || blocked || doc_kind != "content" {
        return Err(GitSyncStoreError::Validation(format!(
          "git-sync conflict resolution cannot overwrite protected or non-content document ({doc_kind})"
        )));
      }
      crate::document_metadata::reject_guide_content_write(&mut tx, commit.doc_id)
        .await
        .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;

      let updated = sqlx::query(
        "UPDATE docs
            SET title = $3, updated_by = $4, updated_at = $5, deleted_at = NULL
          WHERE id = $1 AND workspace_id = $2
            AND doc_kind = 'content' AND NOT is_workspace_root AND NOT blocked",
      )
      .bind(commit.doc_id)
      .bind(commit.workspace_id)
      .bind(snap.title)
      .bind(commit.resolved_by)
      .bind(observed_at)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
      if updated.rows_affected() == 0 {
        return Err(GitSyncStoreError::Validation(
          "document for conflict no longer exists in this workspace".to_string(),
        ));
      }

      SqlxDocStore::replace_document_snapshot_in_tx(
        &mut tx,
        ReplaceDocumentSnapshot {
          workspace_id: commit.workspace_id,
          doc_id: commit.doc_id,
          payload: snap.payload,
          observed_at,
          project_root_title: true,
          actor_user_id: Some(commit.resolved_by),
          broadcast_operation: "git_sync_conflict_resolution",
        },
      )
      .await
      .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;

      if was_trashed {
        let root_external_id = external_id.unwrap_or_else(|| commit.doc_id.to_string());
        SqlxDocStore::sync_root_page_trash_if_present_in_tx(
          &mut tx,
          commit.workspace_id,
          commit.doc_id,
          &root_external_id,
          false,
          Some(commit.resolved_by),
          observed_at,
        )
        .await
        .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;
      }
      if let Some(primary_mode) = snap.primary_mode {
        sqlx::query(
          "INSERT INTO document_presentation_state (doc_id, primary_mode, updated_by)
           VALUES ($1, $2, $3)
           ON CONFLICT (doc_id) DO UPDATE SET
             primary_mode = EXCLUDED.primary_mode,
             updated_by = EXCLUDED.updated_by,
             updated_at = now()",
        )
        .bind(commit.doc_id)
        .bind(primary_mode)
        .bind(commit.resolved_by)
        .execute(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
        sqlx::query("SELECT bump_workspace_document_metadata_index_revision($1)")
          .bind(commit.workspace_id)
          .execute(&mut *tx)
          .await
          .map_err(Self::map_db_err)?;
      }
      SqlxDocStore::recompute_workspace_snapshot_storage_stats_in_tx(&mut tx, commit.workspace_id)
        .await
        .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;
    }

    if let (Some(org_doc_id), Some(org_plan)) = (organizer_doc_id, organizer_plan) {
      SqlxDocStore::apply_git_sync_organizer_plan_in_tx(
        &mut tx,
        commit.workspace_id,
        org_doc_id,
        commit.resolved_by,
        "git_sync_conflict_organizer_update",
        org_plan,
      )
      .await
      .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;
    }

    if let Some(patch) = commit.binding_patch {
      let updated = sqlx::query(
        "UPDATE git_sync_document_bindings
            SET repo_path = $5,
                baseline_repo_path = $6,
                baseline_myoxus_path = $7,
                content_hash = $8,
                structure_hash = $9,
                source_blob_key = $10,
                tombstone = $11,
                updated_at = now()
          WHERE id = $1 AND profile_id = $2 AND workspace_id = $3 AND doc_id = $4",
      )
      .bind(patch.binding_id)
      .bind(commit.profile_id)
      .bind(commit.workspace_id)
      .bind(commit.doc_id)
      .bind(&patch.repo_path)
      .bind(&patch.baseline_repo_path)
      .bind(&patch.baseline_myoxus_path)
      .bind(&patch.content_hash)
      .bind(&patch.structure_hash)
      .bind(&patch.source_blob_key)
      .bind(patch.tombstone_binding)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
      if updated.rows_affected() != 1 {
        return Err(GitSyncStoreError::Validation(format!(
          "conflict binding {} does not belong to profile {} and document {}",
          patch.binding_id, commit.profile_id, commit.doc_id
        )));
      }
      if patch.clear_baseline {
        sqlx::query(
          "UPDATE git_sync_document_bindings
              SET baseline_content_hash = NULL,
                  baseline_commit_oid = NULL,
                  baseline_myoxus_updated_at = NULL,
                  baseline_captured_at = NULL
            WHERE id = $1 AND profile_id = $2",
        )
        .bind(patch.binding_id)
        .bind(commit.profile_id)
        .execute(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
      } else if let Some(base_hash) = patch.baseline_content_hash.filter(|h| !h.is_empty()) {
        sqlx::query(
          "UPDATE git_sync_document_bindings
              SET (baseline_content_hash, baseline_commit_oid, baseline_myoxus_updated_at, baseline_captured_at)
                  = ($2, COALESCE($3, baseline_commit_oid, last_commit_oid, ''), now(), now())
            WHERE id = $1 AND profile_id = $4",
        )
        .bind(patch.binding_id)
        .bind(base_hash)
        .bind(patch.baseline_commit_oid)
        .bind(commit.profile_id)
        .execute(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
      }
    }

    if !commit.promotion_ids.is_empty() {
      let promoted = sqlx::query(
        "UPDATE git_sync_blob_promotions
         SET db_committed = true
         WHERE id = ANY($1) AND workspace_id = $2 AND profile_id = $3
           AND run_id IS NULL AND newly_promoted IS NOT NULL AND db_committed = false",
      )
      .bind(&commit.promotion_ids)
      .bind(commit.workspace_id)
      .bind(commit.profile_id)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
      if promoted.rows_affected() != commit.promotion_ids.len() as u64 {
        return Err(GitSyncStoreError::Validation(format!(
          "expected {} prepared conflict blob promotion(s), updated {}",
          commit.promotion_ids.len(),
          promoted.rows_affected()
        )));
      }
    }

    let sql = format!(
      "WITH resolved AS (
         UPDATE git_sync_conflicts
         SET resolution = $2, resolved_by = $3, resolved_at = now()
         WHERE id = $1 AND profile_id = $4 AND resolution = 'Open'
         RETURNING {DOCUMENT_CONFLICT_COLUMNS}
       )
       SELECT {DOCUMENT_CONFLICT_PROJECTION_C}
       FROM resolved c
       LEFT JOIN git_sync_document_bindings b ON b.id = c.binding_id"
    );
    let row = sqlx::query(sqlx::AssertSqlSafe(sql))
      .bind(commit.conflict_id)
      .bind(commit.resolution.to_string())
      .bind(commit.resolved_by)
      .bind(commit.profile_id)
      .fetch_optional(&mut *tx)
      .await
      .map_err(Self::map_db_err)?
      .ok_or(GitSyncStoreError::NotFound)?;

    let result = Self::map_conflict_row(row)?;
    tx.commit().await.map_err(Self::map_db_err)?;
    debug!(conflict_id = %result.id, resolution = %result.resolution, "document conflict committed atomically");
    Ok(result)
  }

  /// Atomically commit all side effects of a file conflict resolution in one
  /// PostgreSQL transaction, locking `git_sync_profiles FOR UPDATE` first
  /// (matching `commit_post_push` and `conflict_observation::file`), then
  /// re-asserting `WHERE resolution = 'Open' FOR UPDATE`, reserving blob
  /// accounting, upserting binding/baseline or deleting
  /// `delete_baseline_repo_path`, marking `promotion_ids` (`run_id IS NULL`)
  /// `db_committed = true`, and marking resolved.
  #[instrument(skip(self, commit), fields(conflict_id = %commit.conflict_id, resolution = %commit.resolution))]
  pub async fn commit_resolved_file_conflict(
    &self,
    commit: ResolvedFileConflictCommit,
  ) -> GitSyncResult<GitSyncFileConflict> {
    if matches!(
      commit.resolution,
      ConflictResolution::Open | ConflictResolution::ManualMerge
    ) {
      return Err(GitSyncStoreError::Validation(format!(
        "{} is not valid for file conflict resolution",
        commit.resolution
      )));
    }
    if commit.baseline.is_some() && commit.delete_baseline_repo_path.is_some() {
      return Err(GitSyncStoreError::Validation(
        "file conflict resolution cannot simultaneously upsert and delete a file baseline".to_string(),
      ));
    }
    if commit
      .delete_baseline_repo_path
      .as_deref()
      .is_some_and(|path| path.trim().is_empty())
    {
      return Err(GitSyncStoreError::Validation(
        "file conflict resolution delete_baseline_repo_path must not be empty".to_string(),
      ));
    }
    let unique_promotions: BTreeSet<Uuid> = commit.promotion_ids.iter().copied().collect();
    if unique_promotions.len() != commit.promotion_ids.len() {
      return Err(GitSyncStoreError::Validation(
        "file conflict resolution contains duplicate blob promotion IDs".to_string(),
      ));
    }

    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    // Acquire the profile row lock FIRST so FK `FOR KEY SHARE` on
    // `git_sync_file_bindings` / `git_sync_file_baselines` cannot deadlock
    // against concurrent `commit_post_push` or `conflict_observation::file`.
    let locked_profile: Option<Uuid> =
      sqlx::query_scalar("SELECT id FROM git_sync_profiles WHERE id = $1 AND workspace_id = $2 FOR UPDATE")
        .bind(commit.profile_id)
        .bind(commit.workspace_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
    if locked_profile.is_none() {
      return Err(GitSyncStoreError::NotFound);
    }
    let open_conflict: Option<Uuid> = sqlx::query_scalar(
      "SELECT id FROM git_sync_file_conflicts
        WHERE id = $1 AND profile_id = $2 AND resolution = 'Open'
        FOR UPDATE",
    )
    .bind(commit.conflict_id)
    .bind(commit.profile_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    if open_conflict.is_none() {
      return Err(GitSyncStoreError::NotFound);
    }

    if let Some(binding) = &commit.binding {
      if commit.register_blob_metadata {
        let size = usize::try_from(binding.file_size)
          .map_err(|_| GitSyncStoreError::Validation("resolved file size out of range".into()))?;
        let asset = myoxus_application::markdown::PreparedMarkdownAssetWrite {
          metadata: myoxus_application::markdown::MaterializedMarkdownAsset {
            original_source: binding.repo_path.clone(),
            blob_key: binding.blob_key.clone(),
            mime: binding.mime_type.clone(),
            size,
            checksum: binding.content_hash.clone(),
          },
          bytes: bytes::Bytes::new(),
        };
        crate::blob::SqlxBlobStore::new(self.pool.clone())
          .reserve_markdown_import_assets_in_tx(&mut tx, commit.workspace_id, std::slice::from_ref(&asset))
          .await
          .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;
      }
      let result = sqlx::query(
        "INSERT INTO git_sync_file_bindings
           (id, profile_id, workspace_id, blob_key, repo_path,
            content_hash, mime_type, file_size, tombstoned)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)
         ON CONFLICT (profile_id, repo_path) WHERE binding_kind = 'file' DO UPDATE SET
           blob_key = EXCLUDED.blob_key,
           content_hash = EXCLUDED.content_hash,
           mime_type = EXCLUDED.mime_type,
           file_size = EXCLUDED.file_size,
           tombstoned = EXCLUDED.tombstoned,
           updated_at = now()
         WHERE git_sync_file_bindings.workspace_id = EXCLUDED.workspace_id",
      )
      .bind(binding.id)
      .bind(binding.profile_id)
      .bind(binding.workspace_id)
      .bind(&binding.blob_key)
      .bind(&binding.repo_path)
      .bind(&binding.content_hash)
      .bind(&binding.mime_type)
      .bind(binding.file_size)
      .bind(binding.tombstoned)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
      if result.rows_affected() != 1 {
        return Err(GitSyncStoreError::Validation(format!(
          "resolved file binding {} conflicts with existing workspace ownership",
          binding.id
        )));
      }
    }

    if let Some(baseline) = &commit.baseline {
      sqlx::query(
        "INSERT INTO git_sync_file_baselines
           (id, profile_id, blob_key, repo_path, content_hash, commit_oid, synced_at)
         VALUES ($1,$2,$3,$4,$5,$6,now())
         ON CONFLICT (profile_id, repo_path) DO UPDATE SET
           blob_key = EXCLUDED.blob_key,
           content_hash = EXCLUDED.content_hash,
           commit_oid = EXCLUDED.commit_oid,
           synced_at = now()",
      )
      .bind(baseline.id)
      .bind(baseline.profile_id)
      .bind(&baseline.blob_key)
      .bind(&baseline.repo_path)
      .bind(&baseline.content_hash)
      .bind(&baseline.commit_oid)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
    }

    if let Some(repo_path) = &commit.delete_baseline_repo_path {
      sqlx::query("DELETE FROM git_sync_file_baselines WHERE profile_id = $1 AND repo_path = $2")
        .bind(commit.profile_id)
        .bind(repo_path)
        .execute(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
    }

    if !commit.promotion_ids.is_empty() {
      let promoted = sqlx::query(
        "UPDATE git_sync_blob_promotions
         SET db_committed = true
         WHERE id = ANY($1) AND workspace_id = $2 AND profile_id = $3
           AND run_id IS NULL AND newly_promoted IS NOT NULL AND db_committed = false",
      )
      .bind(&commit.promotion_ids)
      .bind(commit.workspace_id)
      .bind(commit.profile_id)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
      if promoted.rows_affected() != commit.promotion_ids.len() as u64 {
        return Err(GitSyncStoreError::Validation(format!(
          "expected {} prepared conflict blob promotion(s), updated {}",
          commit.promotion_ids.len(),
          promoted.rows_affected()
        )));
      }
    }

    let sql = format!(
      "UPDATE git_sync_file_conflicts
          SET resolution = $2, resolved_by = $3, resolved_at = now()
        WHERE id = $1 AND profile_id = $4 AND resolution = 'Open'
       RETURNING {FILE_CONFLICT_COLUMNS}"
    );
    let row = sqlx::query(sqlx::AssertSqlSafe(sql))
      .bind(commit.conflict_id)
      .bind(commit.resolution.to_string())
      .bind(commit.resolved_by)
      .bind(commit.profile_id)
      .fetch_optional(&mut *tx)
      .await
      .map_err(Self::map_db_err)?
      .ok_or(GitSyncStoreError::NotFound)?;

    let result = Self::map_file_conflict_row(row)?;
    tx.commit().await.map_err(Self::map_db_err)?;
    debug!(conflict_id = %result.id, resolution = %result.resolution, "file conflict committed atomically");
    Ok(result)
  }
}
