// SPDX-License-Identifier: AGPL-3.0-or-later
//! [`GitSyncReconciliationStore`] implementation for [`SqlxGitSyncStore`].

use std::collections::BTreeSet;
use std::sync::Arc;

use sqlx::Row;
use uuid::Uuid;

use myoxus_application::doc::DocService;
use myoxus_application::git_sync::{
  GitSyncReconciliationInventory, GitSyncReconciliationPlan, GitSyncReconciliationStore,
  GitSyncReconciliationStoreError, ReconciledNonMarkdownState, ReconciliationDocument,
};
use myoxus_domain::git_sync::{GitSyncSourceFormat, GitSyncVersionLink};

use super::SqlxGitSyncStore;
use super::types::{GitSyncResult, GitSyncStoreError};
use crate::doc::SqlxDocStore;

#[async_trait::async_trait]
impl GitSyncReconciliationStore for SqlxGitSyncStore {
  async fn inventory(
    &self,
    profile_id: Uuid,
  ) -> Result<GitSyncReconciliationInventory, GitSyncReconciliationStoreError> {
    let profile = self
      .get_profile(profile_id)
      .await
      .map_err(map_reconciliation_store_error)?;
    self
      .assert_bound_documents_in_workspace(&profile)
      .await
      .map_err(map_reconciliation_store_error)?;
    self
      .assert_bound_files_in_workspace(&profile)
      .await
      .map_err(map_reconciliation_store_error)?;
    let scope = self
      .writer_scope(&profile)
      .await
      .map_err(map_reconciliation_store_error)?;
    let running = sqlx::query_scalar::<_, bool>(
      "SELECT EXISTS(SELECT 1 FROM git_sync_runs WHERE profile_id = $1 AND status = 'Running')",
    )
    .bind(profile_id)
    .fetch_one(&self.pool)
    .await
    .map_err(|error| GitSyncReconciliationStoreError::Storage(error.to_string()))?;
    if running {
      return Err(GitSyncReconciliationStoreError::RunningSync);
    }
    let document_rows = sqlx::query(
      "SELECT id, title, updated_at FROM docs
       WHERE workspace_id = $1 AND deleted_at IS NULL AND is_workspace_root = false
       ORDER BY id",
    )
    .bind(profile.workspace_id)
    .fetch_all(&self.pool)
    .await
    .map_err(|error| GitSyncReconciliationStoreError::Storage(error.to_string()))?;
    let documents = document_rows
      .into_iter()
      .map(|row| ReconciliationDocument {
        id: row.get("id"),
        title: row.get("title"),
        updated_at: row.get("updated_at"),
      })
      .collect();
    let bindings = self
      .get_bindings_by_profile(profile_id)
      .await
      .map_err(map_reconciliation_store_error)?;
    for binding in &bindings {
      if scope
        .excludes(&binding.repo_path)
        .map_err(|error| GitSyncReconciliationStoreError::Conflict(error.to_string()))?
      {
        return Err(GitSyncReconciliationStoreError::Conflict(
          "active document binding enters a delegated scope".into(),
        ));
      }
    }
    let tombstoned_sql = format!(
      "SELECT {} FROM git_sync_document_bindings WHERE profile_id = $1 AND tombstone = true ORDER BY created_at, id",
      super::bindings::DOCUMENT_BINDING_COLUMNS
    );
    let tombstoned_binding_rows = sqlx::query(sqlx::AssertSqlSafe(tombstoned_sql))
      .bind(profile_id)
      .fetch_all(&self.pool)
      .await
      .map_err(|error| GitSyncReconciliationStoreError::Storage(error.to_string()))?;
    let tombstoned_bindings = tombstoned_binding_rows
      .into_iter()
      .map(Self::map_binding_row)
      .collect::<GitSyncResult<Vec<_>>>()
      .map_err(map_reconciliation_store_error)?;
    let tombstoned_bindings = tombstoned_bindings
      .into_iter()
      .filter_map(|binding| match scope.excludes(&binding.repo_path) {
        Ok(false) => Some(Ok(binding)),
        Ok(true) => None,
        Err(error) => Some(Err(GitSyncReconciliationStoreError::Conflict(error.to_string()))),
      })
      .collect::<Result<Vec<_>, _>>()?;
    let baselines = self
      .get_baselines_by_profile(profile_id)
      .await
      .map_err(map_reconciliation_store_error)?;
    let file_bindings = self
      .get_file_bindings_by_profile(profile_id)
      .await
      .map_err(map_reconciliation_store_error)?;
    for binding in &file_bindings {
      if !binding.tombstoned
        && scope
          .excludes(&binding.repo_path)
          .map_err(|error| GitSyncReconciliationStoreError::Conflict(error.to_string()))?
      {
        return Err(GitSyncReconciliationStoreError::Conflict(
          "active file binding enters a delegated scope".into(),
        ));
      }
    }
    let file_bindings = file_bindings
      .into_iter()
      .filter_map(|binding| match scope.excludes(&binding.repo_path) {
        Ok(false) => Some(Ok(binding)),
        Ok(true) => None,
        Err(error) => Some(Err(GitSyncReconciliationStoreError::Conflict(error.to_string()))),
      })
      .collect::<Result<Vec<_>, _>>()?;
    let file_baselines = self
      .get_file_baselines_by_profile(profile_id)
      .await
      .map_err(map_reconciliation_store_error)?;
    let file_baselines = file_baselines
      .into_iter()
      .filter_map(|baseline| match scope.excludes(&baseline.repo_path) {
        Ok(false) => Some(Ok(baseline)),
        Ok(true) => None,
        Err(error) => Some(Err(GitSyncReconciliationStoreError::Conflict(error.to_string()))),
      })
      .collect::<Result<Vec<_>, _>>()?;
    let runs_sql = format!(
      "SELECT {} FROM git_sync_runs WHERE profile_id = $1 ORDER BY started_at, id",
      super::types::RUN_COLUMNS
    );
    let run_rows = sqlx::query(sqlx::AssertSqlSafe(runs_sql))
      .bind(profile_id)
      .fetch_all(&self.pool)
      .await
      .map_err(|error| GitSyncReconciliationStoreError::Storage(error.to_string()))?;
    let runs = run_rows
      .into_iter()
      .map(Self::map_run_row)
      .collect::<GitSyncResult<Vec<_>>>()
      .map_err(map_reconciliation_store_error)?;
    let link_rows = sqlx::query(
      r#"
      SELECT id, profile_id, run_id, sync_object_kind, sync_object_id,
             direction, git_commit_oid, myoxus_history_id, repo_path,
             content_hash, created_at
      FROM git_sync_version_links WHERE profile_id = $1 ORDER BY created_at, id
      "#,
    )
    .bind(profile_id)
    .fetch_all(&self.pool)
    .await
    .map_err(|error| GitSyncReconciliationStoreError::Storage(error.to_string()))?;
    let version_links = link_rows
      .into_iter()
      .map(|row| GitSyncVersionLink {
        id: row.get("id"),
        profile_id: row.get("profile_id"),
        run_id: row.get("run_id"),
        sync_object_kind: row.get("sync_object_kind"),
        sync_object_id: row.get("sync_object_id"),
        direction: row.get("direction"),
        git_commit_oid: row.get("git_commit_oid"),
        myoxus_history_id: row.get("myoxus_history_id"),
        repo_path: row.get("repo_path"),
        content_hash: row.get("content_hash"),
        created_at: row.get("created_at"),
      })
      .collect::<Vec<_>>();
    let version_links = version_links
      .into_iter()
      .filter_map(|link| match scope.excludes(&link.repo_path) {
        Ok(true) => None,
        Ok(false) => Some(Ok(link)),
        Err(error) => Some(Err(GitSyncReconciliationStoreError::Conflict(error.to_string()))),
      })
      .collect::<Result<Vec<_>, _>>()?;
    Ok(GitSyncReconciliationInventory {
      profile,
      scope,
      documents,
      bindings,
      tombstoned_bindings,
      baselines,
      file_bindings,
      file_baselines,
      runs,
      version_links,
    })
  }

  async fn resolve_non_markdown_document_state(
    &self,
    workspace_id: Uuid,
    doc_id: Uuid,
    repo_path: &str,
    declared_source_format: Option<GitSyncSourceFormat>,
    remote_content_hash: &str,
    expected_source_blob_key: Option<&str>,
  ) -> Result<ReconciledNonMarkdownState, GitSyncReconciliationStoreError> {
    let title = self
      .get_active_document_title(workspace_id, doc_id)
      .await
      .map_err(map_reconciliation_store_error)?
      .unwrap_or_default();
    let doc_service = DocService::new(Arc::new(SqlxDocStore::new(self.pool.clone())));
    let payload = match doc_service.load_full_doc(workspace_id, doc_id).await {
      Ok(bytes) => bytes,
      Err(_) => return Ok(ReconciledNonMarkdownState::default()),
    };

    let allow_image = matches!(
      std::path::Path::new(repo_path)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref(),
      Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" | "avif" | "ico" | "tif" | "tiff")
    );

    // When neither an existing binding nor the manifest declared `sourceFormat`
    // (legacy manifest adoption), inspect the local Yjs document to distinguish
    // an Attachment Page (`binary_document`) from an editable Office document.
    let resolved_attachment_key =
      yjs::attachment_page::resolve_bound_attachment_source_id(&payload, expected_source_blob_key, allow_image).ok();
    let attachment_matches_remote = if let Some(ref key) = resolved_attachment_key {
      self
        .get_completed_blob_checksum(workspace_id, key)
        .await
        .map_err(map_reconciliation_store_error)?
        .flatten()
        .as_deref()
        == Some(remote_content_hash)
    } else {
      false
    };

    let effective_format = declared_source_format.unwrap_or_else(|| {
      if attachment_matches_remote {
        GitSyncSourceFormat::BinaryDocument
      } else {
        match std::path::Path::new(repo_path)
          .extension()
          .and_then(|ext| ext.to_str())
          .map(str::to_ascii_lowercase)
          .as_deref()
        {
          Some("docx") => GitSyncSourceFormat::Docx,
          Some("odt") => GitSyncSourceFormat::Odt,
          Some("pptx") => GitSyncSourceFormat::Pptx,
          _ => GitSyncSourceFormat::BinaryDocument,
        }
      }
    });

    match effective_format {
      GitSyncSourceFormat::BinaryDocument => {
        let blob_key = if attachment_matches_remote {
          resolved_attachment_key
        } else {
          // Fall back to resolving an active completed blob by verified SHA-256
          // when the page was edited or expected_source_blob_key was absent.
          resolved_attachment_key.or({
            sqlx::query_scalar::<_, String>(
              "SELECT key FROM blobs
               WHERE workspace_id = $1 AND checksum = $2
                 AND status = 'completed' AND deleted_at IS NULL
               ORDER BY created_at DESC LIMIT 1",
            )
            .bind(workspace_id)
            .bind(remote_content_hash)
            .fetch_optional(&self.pool)
            .await
            .map_err(|error| GitSyncReconciliationStoreError::Storage(error.to_string()))?
          })
        };
        Ok(ReconciledNonMarkdownState {
          source_format: Some(GitSyncSourceFormat::BinaryDocument),
          baseline_content_hash: Some(remote_content_hash.to_string()),
          source_blob_key: blob_key,
        })
      }
      GitSyncSourceFormat::Docx | GitSyncSourceFormat::Odt => {
        let mut keys = BTreeSet::new();
        if let Ok(refs) = yjs::extract_portable_asset_references(&payload) {
          keys.extend(refs.into_iter().map(|r| r.source_key));
        }
        if let Ok(ir) =
          myoxus_public_render::document_from_yjs_for_editing(Uuid::nil(), Uuid::nil(), &title, "", &payload)
        {
          for candidate in myoxus_public_render::resolve_asset_candidates(&ir) {
            keys.insert(candidate.blob_key);
          }
        }
        let keys_vec: Vec<String> = keys.into_iter().collect();
        let checksums = self
          .load_completed_blob_checksums(workspace_id, &keys_vec)
          .await
          .map_err(map_reconciliation_store_error)?;
        let baseline_ml =
          myoxus_application::git_sync::format_codec::canonical_doc_ir_hash(&payload, &title, &checksums).ok();
        Ok(ReconciledNonMarkdownState {
          source_format: Some(effective_format),
          baseline_content_hash: baseline_ml,
          source_blob_key: None,
        })
      }
      GitSyncSourceFormat::Pptx => {
        let mut keys = BTreeSet::new();
        if let Ok(deck) = yjs::edgeless::read_edgeless_deck(&payload) {
          keys.extend(myoxus_application::pptx::collect_referenced_blob_keys(&deck));
        }
        let keys_vec: Vec<String> = keys.into_iter().collect();
        let checksums = self
          .load_completed_blob_checksums(workspace_id, &keys_vec)
          .await
          .map_err(map_reconciliation_store_error)?;
        let baseline_ml =
          myoxus_application::git_sync::format_codec::canonical_edgeless_deck_hash(&payload, &checksums).ok();
        Ok(ReconciledNonMarkdownState {
          source_format: Some(GitSyncSourceFormat::Pptx),
          baseline_content_hash: baseline_ml,
          source_blob_key: None,
        })
      }
      GitSyncSourceFormat::Markdown => Ok(ReconciledNonMarkdownState::default()),
    }
  }

  async fn apply(&self, plan: GitSyncReconciliationPlan) -> Result<(), GitSyncReconciliationStoreError> {
    if !plan.unresolved_remote_documents.is_empty() {
      return Err(GitSyncReconciliationStoreError::Conflict(format!(
        "reconciliation has {} unresolved remote document(s)",
        plan.unresolved_remote_documents.len()
      )));
    }
    let mut tx = self
      .pool
      .begin()
      .await
      .map_err(|error| GitSyncReconciliationStoreError::Storage(error.to_string()))?;
    let profile =
      sqlx::query("SELECT workspace_id, enabled, updated_at FROM git_sync_profiles WHERE id = $1 FOR UPDATE")
        .bind(plan.profile_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| GitSyncReconciliationStoreError::Storage(error.to_string()))?
        .ok_or(GitSyncReconciliationStoreError::NotFound)?;
    if profile.get::<bool, _>("enabled") {
      return Err(GitSyncReconciliationStoreError::ProfileEnabled);
    }
    if profile.get::<chrono::DateTime<chrono::Utc>, _>("updated_at") != plan.profile_updated_at {
      return Err(GitSyncReconciliationStoreError::Conflict(
        "profile changed after the reconciliation inventory was captured".to_string(),
      ));
    }
    let workspace_id = profile.get::<Uuid, _>("workspace_id");
    if plan.report.profile_id != plan.profile_id
      || plan.report.workspace_id != workspace_id
      || plan.report.remote_oid != plan.expected_remote_oid
    {
      return Err(GitSyncReconciliationStoreError::Conflict(
        "reconciliation report does not match the locked profile or remote revision".to_string(),
      ));
    }
    let running = sqlx::query_scalar::<_, bool>(
      "SELECT EXISTS(SELECT 1 FROM git_sync_runs WHERE profile_id = $1 AND status = 'Running')",
    )
    .bind(plan.profile_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| GitSyncReconciliationStoreError::Storage(error.to_string()))?;
    if running {
      return Err(GitSyncReconciliationStoreError::RunningSync);
    }

    let mut actual_changes = 0_u64;
    for adoption in &plan.binding_adoptions {
      let binding = &adoption.binding;
      let symmetric_format = matches!(
        binding.source_format,
        GitSyncSourceFormat::Markdown | GitSyncSourceFormat::BinaryDocument
      );
      let hash_inconsistent = if symmetric_format {
        binding.content_hash.as_deref() != Some(adoption.baseline.content_hash.as_str())
      } else {
        binding.content_hash.as_deref().is_none_or(str::is_empty) || adoption.baseline.content_hash.is_empty()
      };
      if binding.profile_id != plan.profile_id
        || binding.workspace_id != workspace_id
        || binding.tombstone
        || adoption.baseline.binding_id != binding.id
        || binding.last_commit_oid.as_deref() != Some(plan.expected_remote_oid.as_str())
        || adoption.baseline.commit_oid != plan.expected_remote_oid
        || hash_inconsistent
      {
        return Err(GitSyncReconciliationStoreError::Conflict(format!(
          "binding adoption {} has inconsistent ownership or revision",
          binding.doc_id
        )));
      }
      let existing = sqlx::query(
        r#"
        SELECT id, workspace_id, doc_id, sync_id, repo_path, last_commit_oid,
               content_hash, structure_hash, baseline_repo_path, baseline_myoxus_path,
               source_format, source_blob_key, tombstone
        FROM git_sync_document_bindings
        WHERE profile_id = $1
          AND (id = $2 OR doc_id = $3 OR sync_id = $4 OR repo_path = $5)
        ORDER BY id
        "#,
      )
      .bind(plan.profile_id)
      .bind(binding.id)
      .bind(binding.doc_id)
      .bind(binding.sync_id)
      .bind(&binding.repo_path)
      .fetch_all(&mut *tx)
      .await
      .map_err(|error| GitSyncReconciliationStoreError::Storage(error.to_string()))?;
      if existing.is_empty() {
        let inserted = sqlx::query(
          r#"
          INSERT INTO git_sync_document_bindings
            (id, profile_id, workspace_id, doc_id, sync_id, repo_path,
             last_commit_oid, content_hash, structure_hash, baseline_repo_path,
             baseline_myoxus_path, source_format, source_blob_key, tombstone)
          SELECT $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, false
          WHERE EXISTS (
            SELECT 1 FROM docs
            WHERE id = $4 AND workspace_id = $3 AND deleted_at IS NULL
              AND is_workspace_root = false
          )
          "#,
        )
        .bind(binding.id)
        .bind(plan.profile_id)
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
        .execute(&mut *tx)
        .await
        .map_err(|error| {
          GitSyncReconciliationStoreError::Conflict(format!("binding adoption {} failed: {error}", binding.doc_id))
        })?;
        if inserted.rows_affected() != 1 {
          return Err(GitSyncReconciliationStoreError::Conflict(format!(
            "document {} is no longer an active workspace document",
            binding.doc_id
          )));
        }
        actual_changes += 1;
      } else if existing.len() != 1
        || existing[0].get::<Uuid, _>("id") != binding.id
        || existing[0].get::<Uuid, _>("workspace_id") != binding.workspace_id
        || existing[0].get::<Uuid, _>("doc_id") != binding.doc_id
        || existing[0].get::<Uuid, _>("sync_id") != binding.sync_id
        || existing[0].get::<String, _>("repo_path") != binding.repo_path
        || existing[0].get::<Option<String>, _>("last_commit_oid") != binding.last_commit_oid
        || existing[0].get::<Option<String>, _>("content_hash") != binding.content_hash
        || existing[0].get::<Option<String>, _>("structure_hash") != binding.structure_hash
        || existing[0].get::<Option<String>, _>("baseline_repo_path") != binding.baseline_repo_path
        || existing[0].get::<Option<String>, _>("baseline_myoxus_path") != binding.baseline_myoxus_path
        || existing[0].get::<String, _>("source_format") != binding.source_format.as_str()
        || existing[0].get::<Option<String>, _>("source_blob_key") != binding.source_blob_key
        || existing[0].get::<bool, _>("tombstone")
      {
        return Err(GitSyncReconciliationStoreError::Conflict(format!(
          "binding adoption {} conflicts with current binding identity",
          binding.doc_id
        )));
      }

      let baseline = &adoption.baseline;
      let changed = sqlx::query(
        r#"
        UPDATE git_sync_document_bindings
         SET (baseline_content_hash, baseline_commit_oid, baseline_myoxus_updated_at, baseline_captured_at) = ($2, $3, $4, $5)
         WHERE id = $1
           AND (baseline_content_hash, baseline_commit_oid, baseline_myoxus_updated_at) IS DISTINCT FROM ($2, $3, $4)
        "#,
      )
      .bind(baseline.binding_id)
      .bind(&baseline.content_hash)
      .bind(&baseline.commit_oid)
      .bind(baseline.myoxus_updated_at)
      .bind(baseline.captured_at)
      .execute(&mut *tx)
      .await
      .map_err(|error| GitSyncReconciliationStoreError::Storage(error.to_string()))?;
      actual_changes += changed.rows_affected();
    }
    let mut effective_binding_updates = Vec::new();
    for binding in &plan.binding_updates {
      let current = sqlx::query(
        "SELECT repo_path, last_commit_oid, content_hash, structure_hash,
                baseline_repo_path, baseline_myoxus_path, source_format, source_blob_key
         FROM git_sync_document_bindings WHERE id = $1 AND profile_id = $2",
      )
      .bind(binding.id)
      .bind(plan.profile_id)
      .fetch_optional(&mut *tx)
      .await
      .map_err(|error| GitSyncReconciliationStoreError::Storage(error.to_string()))?
      .ok_or_else(|| {
        GitSyncReconciliationStoreError::Conflict(format!("binding {} disappeared during reconciliation", binding.id))
      })?;
      if current.get::<String, _>("repo_path") != binding.repo_path
        || current.get::<Option<String>, _>("last_commit_oid") != binding.last_commit_oid
        || current.get::<Option<String>, _>("content_hash") != binding.content_hash
        || current.get::<Option<String>, _>("structure_hash") != binding.structure_hash
        || current.get::<Option<String>, _>("baseline_repo_path") != binding.baseline_repo_path
        || current.get::<Option<String>, _>("baseline_myoxus_path") != binding.baseline_myoxus_path
        || current.get::<String, _>("source_format") != binding.source_format.as_str()
        || current.get::<Option<String>, _>("source_blob_key") != binding.source_blob_key
      {
        effective_binding_updates.push(binding);
      }
    }

    // Move every changing binding through a transaction-local unique path.
    // This permits safe path swaps while the cross-kind ownership trigger
    // continues to enforce uniqueness after every row update.
    for binding in &effective_binding_updates {
      let temporary_path = format!(".myoxus-reconcile/{}.pending", binding.id);
      let changed = sqlx::query(
        "UPDATE git_sync_document_bindings SET repo_path = $3, updated_at = now()
         WHERE id = $1 AND profile_id = $2",
      )
      .bind(binding.id)
      .bind(plan.profile_id)
      .bind(temporary_path)
      .execute(&mut *tx)
      .await
      .map_err(|error| GitSyncReconciliationStoreError::Storage(error.to_string()))?;
      if changed.rows_affected() != 1 {
        return Err(GitSyncReconciliationStoreError::Conflict(format!(
          "binding {} disappeared during reconciliation",
          binding.id
        )));
      }
    }
    for binding in &effective_binding_updates {
      let changed = sqlx::query(
        "UPDATE git_sync_document_bindings
         SET repo_path = $3, last_commit_oid = $4, content_hash = $5,
             structure_hash = $6, baseline_repo_path = $7, baseline_myoxus_path = $8,
             source_format = $9, source_blob_key = $10, updated_at = now()
         WHERE id = $1 AND profile_id = $2",
      )
      .bind(binding.id)
      .bind(plan.profile_id)
      .bind(&binding.repo_path)
      .bind(&binding.last_commit_oid)
      .bind(&binding.content_hash)
      .bind(&binding.structure_hash)
      .bind(&binding.baseline_repo_path)
      .bind(&binding.baseline_myoxus_path)
      .bind(binding.source_format.as_str())
      .bind(&binding.source_blob_key)
      .execute(&mut *tx)
      .await
      .map_err(|error| GitSyncReconciliationStoreError::Storage(error.to_string()))?;
      actual_changes += changed.rows_affected();
    }
    for binding_id in &plan.baseline_deletes {
      let changed = sqlx::query(
        "UPDATE git_sync_document_bindings
         SET (baseline_content_hash, baseline_commit_oid, baseline_myoxus_updated_at,
              baseline_captured_at, baseline_repo_path, baseline_myoxus_path) =
             (NULL, NULL, NULL, NULL, NULL, NULL)
         WHERE id = $1 AND profile_id = $2
           AND (baseline_content_hash IS NOT NULL OR baseline_repo_path IS NOT NULL OR baseline_myoxus_path IS NOT NULL)",
      )
      .bind(binding_id)
      .bind(plan.profile_id)
      .execute(&mut *tx)
      .await
      .map_err(|error| GitSyncReconciliationStoreError::Storage(error.to_string()))?;
      actual_changes += changed.rows_affected();
    }
    for baseline in &plan.baseline_upserts {
      let changed = sqlx::query(
        r#"
        UPDATE git_sync_document_bindings
         SET (baseline_content_hash, baseline_commit_oid, baseline_myoxus_updated_at, baseline_captured_at) = ($2, $3, $4, $5)
         WHERE id = $1 AND profile_id = $6
           AND (baseline_content_hash, baseline_commit_oid, baseline_myoxus_updated_at) IS DISTINCT FROM ($2, $3, $4)
        "#,
      )
      .bind(baseline.binding_id)
      .bind(&baseline.content_hash)
      .bind(&baseline.commit_oid)
      .bind(baseline.myoxus_updated_at)
      .bind(baseline.captured_at)
      .bind(plan.profile_id)
      .execute(&mut *tx)
      .await
      .map_err(|error| GitSyncReconciliationStoreError::Storage(error.to_string()))?;
      actual_changes += changed.rows_affected();
    }
    for baseline in &plan.file_baseline_updates {
      let changed = sqlx::query(
        "UPDATE git_sync_file_baselines SET commit_oid = NULL, synced_at = now()
         WHERE id = $1 AND profile_id = $2 AND commit_oid IS NOT NULL",
      )
      .bind(baseline.id)
      .bind(plan.profile_id)
      .execute(&mut *tx)
      .await
      .map_err(|error| GitSyncReconciliationStoreError::Storage(error.to_string()))?;
      actual_changes += changed.rows_affected();
    }
    if !plan.version_link_clear_commits.is_empty() {
      let changed = sqlx::query(
        "UPDATE git_sync_version_links SET git_commit_oid = NULL
         WHERE profile_id = $1 AND id = ANY($2) AND git_commit_oid IS NOT NULL",
      )
      .bind(plan.profile_id)
      .bind(&plan.version_link_clear_commits)
      .execute(&mut *tx)
      .await
      .map_err(|error| GitSyncReconciliationStoreError::Storage(error.to_string()))?;
      actual_changes += changed.rows_affected();
    }
    if !plan.completed_reconciliation_runs.is_empty() {
      let valid = sqlx::query_scalar::<_, i64>(
        r#"
        SELECT COUNT(*) FROM git_sync_runs
        WHERE profile_id = $1 AND id = ANY($2)
          AND (
            (
              status = 'Failed' AND reconciliation_required = true
              AND observed_remote_oid = $3
            )
            OR (
              status = 'Completed' AND reconciliation_required = false
              AND observed_remote_oid = $3 AND commit_after = $3
            )
          )
        "#,
      )
      .bind(plan.profile_id)
      .bind(&plan.completed_reconciliation_runs)
      .bind(&plan.expected_remote_oid)
      .fetch_one(&mut *tx)
      .await
      .map_err(|error| GitSyncReconciliationStoreError::Storage(error.to_string()))?;
      if valid != plan.completed_reconciliation_runs.len() as i64 {
        return Err(GitSyncReconciliationStoreError::Conflict(
          "reconciliation-required run changed after inventory".to_string(),
        ));
      }
      let changed = sqlx::query(
        r#"
        UPDATE git_sync_runs
        SET status = 'Completed', finished_at = COALESCE(finished_at, now()),
            commit_after = $3, reconciliation_required = false,
            reconciliation_reason = NULL, error_message = NULL, error_class = NULL
        WHERE profile_id = $1 AND id = ANY($2)
          AND status = 'Failed' AND reconciliation_required = true
          AND observed_remote_oid = $3
        "#,
      )
      .bind(plan.profile_id)
      .bind(&plan.completed_reconciliation_runs)
      .bind(&plan.expected_remote_oid)
      .execute(&mut *tx)
      .await
      .map_err(|error| GitSyncReconciliationStoreError::Storage(error.to_string()))?;
      actual_changes += changed.rows_affected();
    }
    if actual_changes > 0 {
      let report = serde_json::to_value(&plan.report)
        .map_err(|error| GitSyncReconciliationStoreError::Storage(error.to_string()))?;
      sqlx::query(
        r#"
        INSERT INTO admin_audit_log
          (event_key, category, target_type, target_id, target_label,
           new_value, actor_user_id, actor_label, metadata, actor_kind)
        VALUES
          ('git_sync.reconcile.apply', 'workspace', 'git_sync_profile',
           $1, 'Git-Sync profile', $2, NULL, 'myoxus-cli',
           jsonb_build_object('remoteOid', $3, 'changedRows', $4), 'system')
        "#,
      )
      .bind(plan.profile_id.to_string())
      .bind(report)
      .bind(&plan.expected_remote_oid)
      .bind(actual_changes as i64)
      .execute(&mut *tx)
      .await
      .map_err(|error| GitSyncReconciliationStoreError::Storage(error.to_string()))?;
    }
    tx.commit()
      .await
      .map_err(|error| GitSyncReconciliationStoreError::Storage(error.to_string()))?;
    Ok(())
  }
}

fn map_reconciliation_store_error(error: GitSyncStoreError) -> GitSyncReconciliationStoreError {
  match error {
    GitSyncStoreError::NotFound => GitSyncReconciliationStoreError::NotFound,
    GitSyncStoreError::Validation(message) => GitSyncReconciliationStoreError::Conflict(message),
    GitSyncStoreError::Database(error) => GitSyncReconciliationStoreError::Storage(error.to_string()),
    other => GitSyncReconciliationStoreError::Storage(other.to_string()),
  }
}
