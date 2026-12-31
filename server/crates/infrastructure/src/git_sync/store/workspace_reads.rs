// SPDX-License-Identifier: AGPL-3.0-or-later
//! Read-only workspace document and access projections for [`SqlxGitSyncStore`].

use std::collections::{BTreeMap, HashSet};

use sqlx::Row;
use uuid::Uuid;

use super::SqlxGitSyncStore;
use super::types::{GitSyncDocumentProjection, GitSyncResult, WorkspaceMarkdownBlobUsage};

impl SqlxGitSyncStore {
  /// Load active ordinary-content document metadata (`DocumentInventoryScope::OrdinaryContent`)
  /// and the uncompacted-update watermark used by Git-Sync reconciliation.
  pub async fn list_document_projections(&self, workspace_id: Uuid) -> GitSyncResult<Vec<GitSyncDocumentProjection>> {
    self
      .list_scoped_document_projections(
        workspace_id,
        myoxus_domain::entities::DocumentInventoryScope::OrdinaryContent,
      )
      .await
  }

  /// Load active workspace/folder overview introductions (`DocumentInventoryScope::OverviewIntro`)
  /// solely for `README.md` introductions and authorized reference resolution;
  /// never materialized as standalone Git files or manifest document entries.
  pub async fn list_overview_intro_projections(
    &self,
    workspace_id: Uuid,
  ) -> GitSyncResult<Vec<GitSyncDocumentProjection>> {
    self
      .list_scoped_document_projections(
        workspace_id,
        myoxus_domain::entities::DocumentInventoryScope::OverviewIntro,
      )
      .await
  }

  async fn list_scoped_document_projections(
    &self,
    workspace_id: Uuid,
    scope: myoxus_domain::entities::DocumentInventoryScope,
  ) -> GitSyncResult<Vec<GitSyncDocumentProjection>> {
    let predicate = crate::doc::inventory::doc_scope_predicate_aliased(scope);
    let query = format!(
      "SELECT d.id, COALESCE(d.title, '') AS title, d.external_id,
              GREATEST(
                d.updated_at,
                COALESCE(s.updated_at, d.updated_at),
                COALESCE(u.updated_at, d.updated_at)
              ) AS effective_updated_at
       FROM docs d
       LEFT JOIN doc_snapshots s ON s.doc_id = d.id
       LEFT JOIN (
         SELECT doc_id, MAX(server_timestamp) AS updated_at
         FROM doc_updates
         GROUP BY doc_id
       ) u ON u.doc_id = d.id
       WHERE d.workspace_id = $1
         AND {predicate}
         AND NOT EXISTS (SELECT 1 FROM document_word_docs wd WHERE wd.doc_id = d.id)
       ORDER BY d.created_at ASC"
    );
    let rows = sqlx::query(sqlx::AssertSqlSafe(query))
      .bind(workspace_id)
      .fetch_all(&self.pool)
      .await
      .map_err(Self::map_db_err)?;
    Ok(
      rows
        .into_iter()
        .map(|row| GitSyncDocumentProjection {
          id: row.get("id"),
          title: row.get("title"),
          external_id: row.get("external_id"),
          effective_updated_at: row.get("effective_updated_at"),
        })
        .collect(),
    )
  }

  /// Return every `docs.id` belonging to `workspace_id` across all `doc_kind`,
  /// `deleted_at`, and `blocked` states so R2 planner checks never confuse an
  /// existing non-exported document with a missing one.
  pub async fn list_all_workspace_doc_ids(&self, workspace_id: Uuid) -> GitSyncResult<HashSet<Uuid>> {
    let ids = sqlx::query_scalar::<_, Uuid>("SELECT id FROM docs WHERE workspace_id = $1")
      .bind(workspace_id)
      .fetch_all(&self.pool)
      .await
      .map_err(Self::map_db_err)?;
    Ok(ids.into_iter().collect())
  }

  /// Return `docs.external_id` for a workspace document regardless of
  /// `deleted_at`, `blocked`, or `doc_kind` so `DeleteVsModify` conflict
  /// restore and Organizer placement resolve the real Dual-ID `external_id`
  /// instead of falling back to `doc_id.to_string()`.
  pub async fn get_document_external_id_any_state(
    &self,
    workspace_id: Uuid,
    doc_id: Uuid,
  ) -> GitSyncResult<Option<String>> {
    let external_id: Option<Option<String>> =
      sqlx::query_scalar("SELECT external_id FROM docs WHERE workspace_id = $1 AND id = $2")
        .bind(workspace_id)
        .bind(doc_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(Self::map_db_err)?;
    Ok(external_id.flatten())
  }

  /// Return the subset of `doc_ids` that currently exist in `workspace_id`
  /// regardless of `deleted_at`/`blocked`/`doc_kind`. Used by authorization
  /// gates to require `DocAction::Update` whenever a planned create collides
  /// with an existing workspace row.
  pub async fn list_existing_workspace_doc_ids(
    &self,
    workspace_id: Uuid,
    doc_ids: &[Uuid],
  ) -> GitSyncResult<Vec<Uuid>> {
    if doc_ids.is_empty() {
      return Ok(Vec::new());
    }
    sqlx::query_scalar("SELECT id FROM docs WHERE workspace_id = $1 AND id = ANY($2)")
      .bind(workspace_id)
      .bind(doc_ids)
      .fetch_all(&self.pool)
      .await
      .map_err(Self::map_db_err)
  }

  /// Return the subset of `doc_ids` in `workspace_id` that are currently live,
  /// non-blocked, non-root documents eligible for export authorization checks.
  pub async fn list_live_workspace_doc_ids(
    &self,
    workspace_id: Uuid,
    doc_ids: &[Uuid],
  ) -> GitSyncResult<HashSet<Uuid>> {
    if doc_ids.is_empty() {
      return Ok(HashSet::new());
    }
    let live: Vec<Uuid> = sqlx::query_scalar(
      "SELECT id FROM docs
       WHERE workspace_id = $1 AND id = ANY($2)
         AND deleted_at IS NULL AND blocked = false AND NOT is_workspace_root",
    )
    .bind(workspace_id)
    .bind(doc_ids)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(live.into_iter().collect())
  }

  /// Return document ids deleted at or after the supplied reconciliation
  /// watermark. Database failures are surfaced instead of silently dropping
  /// delete propagation.
  pub async fn list_deleted_document_ids_since(
    &self,
    workspace_id: Uuid,
    cutoff: chrono::DateTime<chrono::Utc>,
  ) -> GitSyncResult<Vec<Uuid>> {
    sqlx::query_scalar(
      "SELECT id FROM docs
       WHERE workspace_id = $1
         AND deleted_at IS NOT NULL
         AND deleted_at >= $2
         AND is_workspace_root = false",
    )
    .bind(workspace_id)
    .bind(cutoff)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)
  }

  /// Check the concrete active-workspace membership required before a Git-Sync
  /// run may mutate document state.
  pub async fn owner_has_active_workspace_access(&self, owner_id: Uuid, workspace_id: Uuid) -> GitSyncResult<bool> {
    sqlx::query_scalar(
      "SELECT EXISTS(
         SELECT 1
           FROM workspace_effective_roles membership
           JOIN workspaces workspace ON workspace.id = membership.workspace_id
            AND workspace.lifecycle_state = 'active'
            AND workspace.deleted_at IS NULL
          WHERE membership.user_id = $1
            AND membership.workspace_id = $2
       )",
    )
    .bind(owner_id)
    .bind(workspace_id)
    .fetch_one(&self.pool)
    .await
    .map_err(Self::map_db_err)
  }

  /// Return Organizer folder IDs that currently own a live
  /// `workspace_overview_documents` introduction document so guarded
  /// empty-folder pruning never discards user-authored folder intros.
  pub async fn list_non_empty_overview_folder_ids(&self, workspace_id: Uuid) -> GitSyncResult<HashSet<String>> {
    let ids: Vec<String> = sqlx::query_scalar(
      "SELECT wod.folder_id
         FROM workspace_overview_documents wod
         JOIN docs d ON d.id = wod.doc_id AND d.workspace_id = wod.workspace_id
        WHERE wod.workspace_id = $1
          AND wod.folder_id IS NOT NULL
          AND wod.folder_deleted_at IS NULL
          AND d.doc_kind = 'overview'
          AND d.deleted_at IS NULL",
    )
    .bind(workspace_id)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(ids.into_iter().collect())
  }

  /// Batch-load verified non-null SHA-256 checksums for completed active
  /// workspace blobs (`key -> checksum`), used for canonical `M_L` hashing.
  pub async fn load_completed_blob_checksums(
    &self,
    workspace_id: Uuid,
    keys: &[String],
  ) -> GitSyncResult<BTreeMap<String, String>> {
    if keys.is_empty() {
      return Ok(BTreeMap::new());
    }
    let rows: Vec<(String, String)> = sqlx::query_as(
      "SELECT key, checksum FROM blobs
       WHERE workspace_id = $1 AND key = ANY($2)
         AND status = 'completed' AND deleted_at IS NULL AND checksum IS NOT NULL",
    )
    .bind(workspace_id)
    .bind(keys)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(rows.into_iter().collect())
  }

  /// Return the optional stored checksum for one active completed workspace blob.
  /// Returns `Ok(None)` when the blob does not exist or is not completed, and
  /// `Ok(Some(None))` when the blob exists with a `NULL` checksum.
  pub async fn get_completed_blob_checksum(
    &self,
    workspace_id: Uuid,
    key: &str,
  ) -> GitSyncResult<Option<Option<String>>> {
    let row: Option<(Option<String>,)> = sqlx::query_as(
      "SELECT checksum FROM blobs
       WHERE workspace_id = $1 AND key = $2
         AND status = 'completed' AND deleted_at IS NULL",
    )
    .bind(workspace_id)
    .bind(key)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(row.map(|(checksum,)| checksum))
  }

  /// Return `(extracted_search_text, mime)` for one active completed workspace blob.
  pub async fn get_completed_blob_search_text_and_mime(
    &self,
    workspace_id: Uuid,
    key: &str,
  ) -> GitSyncResult<Option<(Option<String>, String)>> {
    sqlx::query_as(
      "SELECT extracted_search_text, mime FROM blobs
       WHERE workspace_id = $1 AND key = $2
         AND status = 'completed' AND deleted_at IS NULL",
    )
    .bind(workspace_id)
    .bind(key)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)
  }

  /// Return the active non-deleted title of one workspace document.
  pub async fn get_active_document_title(&self, workspace_id: Uuid, doc_id: Uuid) -> GitSyncResult<Option<String>> {
    let row: Option<(Option<String>,)> = sqlx::query_as(
      "SELECT title FROM docs
       WHERE workspace_id = $1 AND id = $2 AND deleted_at IS NULL",
    )
    .bind(workspace_id)
    .bind(doc_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(row.and_then(|(title,)| title))
  }

  /// Inspect persisted `document_blob_usage` rows for `doc_ids` in
  /// `workspace_id` regardless of incremental sync watermarks.
  ///
  /// Returns unqualified blob keys (stripping any `<workspace_id>/` prefix to
  /// match `git_sync_file_bindings.blob_key`) from clean (`dirty = false`)
  /// rows, together with any `doc_ids` whose usage row is missing or still
  /// marked `dirty = true` so callers can inspect those documents via bounded
  /// live reads before allowing legacy file-binding promotions.
  pub async fn list_markdown_referenced_blob_keys_for_workspace_docs(
    &self,
    workspace_id: Uuid,
    doc_ids: &[Uuid],
  ) -> GitSyncResult<WorkspaceMarkdownBlobUsage> {
    if doc_ids.is_empty() {
      return Ok(WorkspaceMarkdownBlobUsage::default());
    }
    let rows: Vec<(Uuid, Vec<String>, bool)> = sqlx::query_as(
      "SELECT doc_id, keys, dirty
         FROM document_blob_usage
        WHERE workspace_id = $1 AND doc_id = ANY($2)",
    )
    .bind(workspace_id)
    .bind(doc_ids)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    let prefix = format!("{workspace_id}/");
    let mut referenced_blob_keys = HashSet::new();
    let mut clean_doc_ids = HashSet::with_capacity(rows.len());
    for (doc_id, keys, dirty) in rows {
      if !dirty {
        clean_doc_ids.insert(doc_id);
        for key in keys {
          let normalized = key.strip_prefix(&prefix).unwrap_or(&key);
          if !normalized.is_empty() {
            referenced_blob_keys.insert(normalized.to_string());
          }
        }
      }
    }

    let mut seen_requested = HashSet::with_capacity(doc_ids.len());
    let mut unindexed_doc_ids = Vec::new();
    for &doc_id in doc_ids {
      if seen_requested.insert(doc_id) && !clean_doc_ids.contains(&doc_id) {
        unindexed_doc_ids.push(doc_id);
      }
    }
    Ok(WorkspaceMarkdownBlobUsage {
      referenced_blob_keys,
      unindexed_doc_ids,
    })
  }
}
