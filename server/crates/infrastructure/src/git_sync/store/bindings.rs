// SPDX-License-Identifier: AGPL-3.0-or-later
//! Document and file binding + baseline persistence for [`SqlxGitSyncStore`].

use sqlx::Row;
use tracing::{debug, instrument, trace};
use uuid::Uuid;

use myoxus_domain::git_sync::{GitSyncBaseline, GitSyncBinding, GitSyncFileBaseline, GitSyncFileBinding};

use super::SqlxGitSyncStore;
use super::types::{GitSyncResult, GitSyncStoreError};

pub(super) const DOCUMENT_BINDING_COLUMNS: &str = "id, profile_id, workspace_id, doc_id, sync_id, repo_path, \
   last_commit_oid, content_hash, structure_hash, baseline_repo_path, baseline_myoxus_path, source_format, \
   source_blob_key, tombstone, created_at, updated_at";

pub(super) const DOCUMENT_BASELINE_SELECT: &str = "SELECT id AS binding_id, baseline_content_hash AS content_hash, \
   baseline_commit_oid AS commit_oid, baseline_myoxus_updated_at AS myoxus_updated_at, \
   baseline_captured_at AS captured_at FROM git_sync_document_bindings";

pub(super) const FILE_BINDING_COLUMNS: &str = "id, profile_id, workspace_id, blob_key, repo_path, \
   content_hash, mime_type, file_size, tombstoned, created_at, updated_at";

fn map_baseline_row(row: &sqlx::postgres::PgRow) -> GitSyncBaseline {
  GitSyncBaseline {
    binding_id: row.get("binding_id"),
    content_hash: row.get("content_hash"),
    commit_oid: row.get("commit_oid"),
    myoxus_updated_at: row.get("myoxus_updated_at"),
    captured_at: row.get("captured_at"),
  }
}

impl SqlxGitSyncStore {
  // ── Document Binding Operations ──────────────────────────────────────

  /// Insert a new document binding.
  #[instrument(skip(self), fields(binding_id = %binding.id, doc_id = %binding.doc_id))]
  pub async fn create_binding(&self, binding: &GitSyncBinding) -> GitSyncResult<GitSyncBinding> {
    let sql = format!(
      "INSERT INTO git_sync_document_bindings \
         (id, profile_id, workspace_id, doc_id, sync_id, repo_path, \
          last_commit_oid, content_hash, structure_hash, baseline_repo_path, \
          baseline_myoxus_path, source_format, source_blob_key, tombstone) \
       VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14) \
       RETURNING {DOCUMENT_BINDING_COLUMNS}"
    );
    let row = sqlx::query(sqlx::AssertSqlSafe(sql))
      .bind(binding.id)
      .bind(binding.profile_id)
      .bind(binding.workspace_id)
      .bind(binding.doc_id)
      .bind(binding.sync_id)
      .bind(&binding.repo_path)
      .bind(&binding.last_commit_oid)
      .bind(&binding.content_hash)
      .bind(&binding.structure_hash)
      .bind(&binding.baseline_repo_path)
      .bind(&binding.baseline_myoxus_path)
      .bind(binding.source_format.as_str())
      .bind(&binding.source_blob_key)
      .bind(binding.tombstone)
      .fetch_one(&self.pool)
      .await
      .map_err(Self::map_db_err)?;

    let result = Self::map_binding_row(row)?;
    debug!(binding_id = %result.id, "binding created");
    Ok(result)
  }

  /// Fetch a document binding by its ID.
  #[instrument(skip(self))]
  pub async fn get_binding(&self, binding_id: Uuid) -> GitSyncResult<GitSyncBinding> {
    let sql = format!("SELECT {DOCUMENT_BINDING_COLUMNS} FROM git_sync_document_bindings WHERE id = $1");
    let row = sqlx::query(sqlx::AssertSqlSafe(sql))
      .bind(binding_id)
      .fetch_optional(&self.pool)
      .await
      .map_err(Self::map_db_err)?
      .ok_or(GitSyncStoreError::NotFound)?;

    let result = Self::map_binding_row(row)?;
    trace!(binding_id = %result.id, "binding fetched by id");
    Ok(result)
  }

  /// Fetch all non-tombstoned document bindings for a profile.
  #[instrument(skip(self))]
  pub async fn get_bindings_by_profile(&self, profile_id: Uuid) -> GitSyncResult<Vec<GitSyncBinding>> {
    let sql = format!(
      "SELECT {DOCUMENT_BINDING_COLUMNS} FROM git_sync_document_bindings \
       WHERE profile_id = $1 AND tombstone = false ORDER BY created_at ASC"
    );
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
      .bind(profile_id)
      .fetch_all(&self.pool)
      .await
      .map_err(Self::map_db_err)?;

    let bindings = rows
      .into_iter()
      .map(Self::map_binding_row)
      .collect::<GitSyncResult<Vec<_>>>()?;
    trace!(count = bindings.len(), "bindings fetched by profile");
    Ok(bindings)
  }

  /// Verify that planned document paths do not collide with surviving owners.
  ///
  /// `vacated_doc_ids` and `vacated_file_ids` identify owners that this run
  /// tombstones or moves to a different path within the same commit
  /// transaction (supporting swaps, chained renames, and delete+recreate).
  /// The active-path unique index also enforces this check at commit time.
  #[instrument(skip(self, paths, vacated_doc_ids, vacated_file_ids), fields(%profile_id, path_count = paths.len()))]
  pub async fn validate_document_paths_available(
    &self,
    profile_id: Uuid,
    paths: &[(Uuid, String)],
    vacated_doc_ids: &std::collections::HashSet<Uuid>,
    vacated_file_ids: &std::collections::HashSet<Uuid>,
  ) -> GitSyncResult<()> {
    let mut planned = std::collections::HashMap::new();
    for (doc_id, repo_path) in paths {
      if repo_path.trim().is_empty() {
        return Err(GitSyncStoreError::Validation(format!(
          "planned path for document {doc_id} is empty"
        )));
      }
      if let Some(existing_doc_id) = planned.insert(repo_path.as_str(), *doc_id)
        && existing_doc_id != *doc_id
      {
        return Err(GitSyncStoreError::Validation(format!(
          "planned repository path {repo_path} is assigned to multiple documents"
        )));
      }
    }
    let repo_paths = paths.iter().map(|(_, path)| path.clone()).collect::<Vec<_>>();
    let owners = sqlx::query(
      "SELECT repo_path, binding_kind AS owner_kind, COALESCE(doc_id, id) AS owner_id
       FROM git_sync_bindings
       WHERE NOT tombstone AND profile_id = $1 AND repo_path = ANY($2)",
    )
    .bind(profile_id)
    .bind(&repo_paths)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    for owner in owners {
      let repo_path: String = owner.get("repo_path");
      let owner_kind: String = owner.get("owner_kind");
      let owner_id: Uuid = owner.get("owner_id");
      let vacated = match owner_kind.as_str() {
        "document" => vacated_doc_ids.contains(&owner_id),
        "file" => vacated_file_ids.contains(&owner_id),
        _ => false,
      };
      if vacated {
        continue;
      }
      if owner_kind != "document" || planned.get(repo_path.as_str()) != Some(&owner_id) {
        return Err(GitSyncStoreError::Validation(format!(
          "planned repository path {repo_path} is already owned by {owner_kind} {owner_id}"
        )));
      }
    }
    Ok(())
  }

  /// Update mutable fields of a document binding (repo_path, hashes, commit OID).
  #[instrument(skip(self))]
  pub async fn update_binding(&self, binding: &GitSyncBinding) -> GitSyncResult<GitSyncBinding> {
    let sql = format!(
      "UPDATE git_sync_document_bindings \
       SET repo_path = $2, last_commit_oid = $3, content_hash = $4, \
           structure_hash = $5, baseline_repo_path = $6, baseline_myoxus_path = $7, \
           source_format = $8, source_blob_key = $9, updated_at = now() \
       WHERE id = $1 \
       RETURNING {DOCUMENT_BINDING_COLUMNS}"
    );
    let row = sqlx::query(sqlx::AssertSqlSafe(sql))
      .bind(binding.id)
      .bind(&binding.repo_path)
      .bind(&binding.last_commit_oid)
      .bind(&binding.content_hash)
      .bind(&binding.structure_hash)
      .bind(&binding.baseline_repo_path)
      .bind(&binding.baseline_myoxus_path)
      .bind(binding.source_format.as_str())
      .bind(&binding.source_blob_key)
      .fetch_optional(&self.pool)
      .await
      .map_err(Self::map_db_err)?
      .ok_or(GitSyncStoreError::NotFound)?;

    let result = Self::map_binding_row(row)?;
    debug!(binding_id = %result.id, "binding updated");
    Ok(result)
  }

  /// Mark a document binding as tombstoned (soft-delete).
  #[instrument(skip(self))]
  pub async fn mark_tombstone(&self, binding_id: Uuid) -> GitSyncResult<()> {
    let result =
      sqlx::query("UPDATE git_sync_document_bindings SET tombstone = true, updated_at = now() WHERE id = $1")
        .bind(binding_id)
        .execute(&self.pool)
        .await
        .map_err(Self::map_db_err)?;

    if result.rows_affected() == 0 {
      return Err(GitSyncStoreError::NotFound);
    }
    debug!("binding marked as tombstone");
    Ok(())
  }

  // ── Document Baseline Operations ─────────────────────────────────────

  /// Insert or update a baseline for a document binding.
  #[instrument(skip(self))]
  pub async fn upsert_baseline(&self, baseline: &GitSyncBaseline) -> GitSyncResult<()> {
    let result = sqlx::query(
      "UPDATE git_sync_document_bindings
       SET (baseline_content_hash, baseline_commit_oid, baseline_myoxus_updated_at, baseline_captured_at) = ($2, $3, $4, now())
         WHERE id = $1",
    )
    .bind(baseline.binding_id)
    .bind(&baseline.content_hash)
    .bind(&baseline.commit_oid)
    .bind(baseline.myoxus_updated_at)
    .execute(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    if result.rows_affected() != 1 {
      return Err(GitSyncStoreError::NotFound);
    }

    debug!(binding_id = %baseline.binding_id, "baseline upserted");
    Ok(())
  }

  /// Fetch the baseline for a document binding.
  #[instrument(skip(self))]
  pub async fn get_baseline(&self, binding_id: Uuid) -> GitSyncResult<Option<GitSyncBaseline>> {
    let sql = format!("{DOCUMENT_BASELINE_SELECT} WHERE baseline_content_hash IS NOT NULL AND id = $1");
    let row = sqlx::query(sqlx::AssertSqlSafe(sql))
      .bind(binding_id)
      .fetch_optional(&self.pool)
      .await
      .map_err(Self::map_db_err)?;

    let result = row.as_ref().map(map_baseline_row);
    trace!(found = result.is_some(), "baseline lookup");
    Ok(result)
  }

  /// Fetch baselines for all active document bindings of a profile (bulk load).
  #[instrument(skip(self))]
  pub async fn get_baselines_by_profile(&self, profile_id: Uuid) -> GitSyncResult<Vec<GitSyncBaseline>> {
    let sql = format!(
      "{DOCUMENT_BASELINE_SELECT} WHERE baseline_content_hash IS NOT NULL AND profile_id = $1 AND NOT tombstone"
    );
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
      .bind(profile_id)
      .fetch_all(&self.pool)
      .await
      .map_err(Self::map_db_err)?;

    let baselines: Vec<GitSyncBaseline> = rows.iter().map(map_baseline_row).collect();
    debug!(count = baselines.len(), %profile_id, "loaded baselines for profile");
    Ok(baselines)
  }

  // ── File Binding Operations ──────────────────────────────────────────

  /// Fetch all non-tombstoned file bindings for a profile.
  #[instrument(skip(self))]
  pub async fn get_file_bindings_by_profile(&self, profile_id: Uuid) -> GitSyncResult<Vec<GitSyncFileBinding>> {
    let sql = format!(
      "SELECT {FILE_BINDING_COLUMNS} FROM git_sync_file_bindings \
       WHERE profile_id = $1 AND tombstoned = false ORDER BY created_at ASC"
    );
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
      .bind(profile_id)
      .fetch_all(&self.pool)
      .await
      .map_err(Self::map_db_err)?;

    let bindings = rows
      .into_iter()
      .map(Self::map_file_binding_row)
      .collect::<GitSyncResult<Vec<_>>>()?;
    trace!(count = bindings.len(), %profile_id, "file bindings fetched by profile");
    Ok(bindings)
  }

  /// Fetch file bindings for API/admin views with optional tombstoned rows.
  #[instrument(skip(self))]
  pub async fn get_file_bindings_by_profile_for_view(
    &self,
    profile_id: Uuid,
    include_tombstoned: bool,
  ) -> GitSyncResult<Vec<GitSyncFileBinding>> {
    let sql = format!(
      "SELECT {FILE_BINDING_COLUMNS} FROM git_sync_file_bindings \
       WHERE profile_id = $1 AND ($2 OR tombstoned = false) ORDER BY created_at ASC"
    );
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
      .bind(profile_id)
      .bind(include_tombstoned)
      .fetch_all(&self.pool)
      .await
      .map_err(Self::map_db_err)?;

    rows.into_iter().map(Self::map_file_binding_row).collect()
  }

  /// Fetch a single file binding by ID.
  #[instrument(skip(self))]
  pub async fn get_file_binding(&self, binding_id: Uuid) -> GitSyncResult<GitSyncFileBinding> {
    let sql = format!("SELECT {FILE_BINDING_COLUMNS} FROM git_sync_file_bindings WHERE id = $1");
    let row = sqlx::query(sqlx::AssertSqlSafe(sql))
      .bind(binding_id)
      .fetch_optional(&self.pool)
      .await
      .map_err(Self::map_db_err)?
      .ok_or(GitSyncStoreError::NotFound)?;

    Self::map_file_binding_row(row)
  }

  /// Fetch a file binding by profile and repo path, including tombstoned rows.
  #[instrument(skip(self))]
  pub async fn get_file_binding_by_profile_path(
    &self,
    profile_id: Uuid,
    repo_path: &str,
  ) -> GitSyncResult<Option<GitSyncFileBinding>> {
    let sql =
      format!("SELECT {FILE_BINDING_COLUMNS} FROM git_sync_file_bindings WHERE profile_id = $1 AND repo_path = $2");
    let row = sqlx::query(sqlx::AssertSqlSafe(sql))
      .bind(profile_id)
      .bind(repo_path)
      .fetch_optional(&self.pool)
      .await
      .map_err(Self::map_db_err)?;

    row.map(Self::map_file_binding_row).transpose()
  }

  /// Insert or update a file binding (keyed on `profile_id + repo_path`).
  #[instrument(skip(self), fields(profile_id = %binding.profile_id, repo_path = %binding.repo_path))]
  pub async fn upsert_file_binding(&self, binding: &GitSyncFileBinding) -> GitSyncResult<()> {
    sqlx::query(
      r#"
            INSERT INTO git_sync_file_bindings
                (id, profile_id, workspace_id, blob_key, repo_path,
                 content_hash, mime_type, file_size, tombstoned)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
            ON CONFLICT (profile_id, repo_path) WHERE binding_kind = 'file' DO UPDATE SET
                blob_key = EXCLUDED.blob_key,
                content_hash = EXCLUDED.content_hash,
                mime_type = EXCLUDED.mime_type,
                file_size = EXCLUDED.file_size,
                tombstoned = EXCLUDED.tombstoned,
                updated_at = now()
            "#,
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
    .execute(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    debug!(profile_id = %binding.profile_id, repo_path = %binding.repo_path, "file binding upserted");
    Ok(())
  }

  /// Mark a file binding as tombstoned (soft-delete) by profile and repo path.
  #[instrument(skip(self))]
  pub async fn tombstone_file_binding(&self, profile_id: Uuid, repo_path: &str) -> GitSyncResult<()> {
    let result = sqlx::query(
      r#"
            UPDATE git_sync_file_bindings
            SET tombstoned = true, updated_at = now()
            WHERE profile_id = $1 AND repo_path = $2 AND tombstoned = false
            "#,
    )
    .bind(profile_id)
    .bind(repo_path)
    .execute(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    if result.rows_affected() == 0 {
      return Err(GitSyncStoreError::NotFound);
    }
    debug!(%profile_id, %repo_path, "file binding tombstoned");
    Ok(())
  }

  // ── File Baseline Operations ────────────────────────────────────────

  /// Fetch all per-path file baselines for a profile.
  #[instrument(skip(self))]
  pub async fn get_file_baselines_by_profile(&self, profile_id: Uuid) -> GitSyncResult<Vec<GitSyncFileBaseline>> {
    let rows = sqlx::query(
      r#"
            SELECT id, profile_id, blob_key, repo_path, content_hash, commit_oid, synced_at
            FROM git_sync_file_baselines
            WHERE profile_id = $1
            "#,
    )
    .bind(profile_id)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    let baselines = rows
      .into_iter()
      .map(Self::map_file_baseline_row)
      .collect::<GitSyncResult<Vec<_>>>()?;
    debug!(count = baselines.len(), %profile_id, "loaded file baselines for profile");
    Ok(baselines)
  }

  /// Insert or update a per-path file baseline (keyed on `(profile_id, repo_path)`).
  #[instrument(skip(self), fields(profile_id = %baseline.profile_id, repo_path = %baseline.repo_path, blob_key = %baseline.blob_key))]
  pub async fn upsert_file_baseline(&self, baseline: &GitSyncFileBaseline) -> GitSyncResult<()> {
    sqlx::query(
      r#"
            INSERT INTO git_sync_file_baselines
                (id, profile_id, blob_key, repo_path, content_hash, commit_oid, synced_at)
            VALUES ($1, $2, $3, $4, $5, $6, now())
            ON CONFLICT (profile_id, repo_path) DO UPDATE SET
                blob_key = EXCLUDED.blob_key,
                content_hash = EXCLUDED.content_hash,
                commit_oid = EXCLUDED.commit_oid,
                synced_at = now()
            "#,
    )
    .bind(baseline.id)
    .bind(baseline.profile_id)
    .bind(&baseline.blob_key)
    .bind(&baseline.repo_path)
    .bind(&baseline.content_hash)
    .bind(&baseline.commit_oid)
    .execute(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    debug!(profile_id = %baseline.profile_id, repo_path = %baseline.repo_path, blob_key = %baseline.blob_key, "file baseline upserted");
    Ok(())
  }

  /// Delete a per-path file baseline by `(profile_id, repo_path)`.
  #[instrument(skip(self))]
  pub async fn delete_file_baseline(&self, profile_id: Uuid, repo_path: &str) -> GitSyncResult<()> {
    let result = sqlx::query(
      r#"
            DELETE FROM git_sync_file_baselines
            WHERE profile_id = $1 AND repo_path = $2
            "#,
    )
    .bind(profile_id)
    .bind(repo_path)
    .execute(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    if result.rows_affected() == 0 {
      return Err(GitSyncStoreError::NotFound);
    }
    debug!(%profile_id, %repo_path, "file baseline deleted");
    Ok(())
  }
}
