// SPDX-License-Identifier: AGPL-3.0-or-later
//! Single-transaction post-push persistence and reconciliation-flag commit.
//!
//! [`SqlxGitSyncStore::commit_post_push`] commits all Myoxus-side effects of an
//! already-verified Git sync run in one PostgreSQL transaction using the shared
//! deterministic lock order:
//! 1. `git_sync_runs` + `git_sync_profiles` (`FOR UPDATE`),
//! 2. sorted first-create advisory locks for new documents and `db$<ws>$folders`,
//! 3. sorted page-lifecycle advisory lock set (`{workspace_root, organizer, leaf docs}`),
//! 4. `docs FOR UPDATE` inside [`SqlxDocStore`] helpers.
//!
//! All document snapshot replacements, soft deletes, and Organizer mutations
//! flow exclusively through [`SqlxDocStore`] so `doc_updates` cleanup,
//! `docs.sync_state_vector_v1` and named-version invalidation, root title
//! projection, `doc_updated` search outbox events, and `workspace_storage_stats`
//! recomputation stay consistent. Binding path swaps/chained renames stage
//! through temporary sentinel paths and tombstone superseded file bindings
//! before upserting active rows so `git_sync_active_path` stays unique.
//! `blobs.extracted_search_text` backfills run in the same transaction so
//! attachment-page full-text search stays decoupled from `git_sync_bindings`.

use tracing::instrument;
use uuid::Uuid;

use myoxus_application::git_sync::finalization::GitSyncPostPushPlan;
use myoxus_domain::git_sync::GitSyncRun;

use crate::doc::{ReplaceDocumentSnapshot, SqlxDocStore};
use crate::document_metadata::initial_sync_audit::{
  ImportedWorkspaceDocumentCreate, ensure_imported_workspace_document_at, workspace_document_first_create_lock_key,
};

use super::types::{GitSyncPostPushCommit, GitSyncResult, GitSyncStoreError, RUN_COLUMNS};
use super::{SqlxGitSyncStore, conflict_observation};

struct PostPushCounters {
  docs_created: i32,
  docs_updated: i32,
  docs_deleted: i32,
  folders_synced: i32,
  document_conflicts_created: usize,
  file_conflicts_created: usize,
}

impl SqlxGitSyncStore {
  /// Commit every normal Myoxus-side result after remote Git truth has been
  /// verified, in one PostgreSQL transaction. No network, blob, or conversion
  /// I/O belongs in this transaction.
  ///
  /// Enforces the canonical lock order (`git_sync_runs`/`git_sync_profiles` ->
  /// sorted first-create advisory locks -> `db$<ws>$folders` -> sorted
  /// `{workspace_root, organizer, leaf docs}` -> `docs FOR UPDATE`), routes all
  /// snapshot/trash/Organizer writes through [`SqlxDocStore`], tombstones
  /// legacy superseded file bindings before active path upserts, persists
  /// `blobs.extracted_search_text`, and maps uncertain commit acknowledgements
  /// to [`GitSyncStoreError::CommitOutcomeUnknown`] so callers re-read DB truth.
  #[instrument(skip(self, plan), fields(run_id = %plan.run.id, profile_id = %plan.run.profile_id))]
  pub async fn commit_post_push(&self, plan: &GitSyncPostPushPlan) -> GitSyncResult<GitSyncPostPushCommit> {
    plan.validate().map_err(GitSyncStoreError::Validation)?;
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    let admitted = sqlx::query_as::<_, (Uuid, Uuid)>(
      "SELECT r.id, p.owner_id FROM git_sync_runs r
       JOIN git_sync_profiles p ON p.id = r.profile_id
       WHERE r.id = $1 AND r.profile_id = $2 AND r.status = 'Running'
         AND r.job_id = $3 AND p.workspace_id = $4
       FOR UPDATE",
    )
    .bind(plan.run.id)
    .bind(plan.run.profile_id)
    .bind(&plan.expected_job_id)
    .bind(plan.workspace_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    let Some((_, profile_owner_id)) = admitted else {
      return Err(GitSyncStoreError::NotFound);
    };

    let organizer_plan = plan.organizer_plan.as_ref().filter(|org| !org.is_empty());
    let organizer_doc_id = Self::acquire_post_push_locks_in_tx(&mut tx, plan, profile_owner_id, organizer_plan).await?;

    let mut counters = PostPushCounters {
      docs_created: plan.run.docs_created,
      docs_updated: plan.run.docs_updated,
      docs_deleted: plan.run.docs_deleted,
      folders_synced: plan.run.folders_synced,
      document_conflicts_created: 0,
      file_conflicts_created: 0,
    };
    self
      .apply_post_push_document_mutations_in_tx(
        &mut tx,
        plan,
        profile_owner_id,
        organizer_doc_id,
        organizer_plan,
        &mut counters,
      )
      .await?;
    Self::apply_post_push_document_bindings_and_conflicts_in_tx(&mut tx, plan, &mut counters).await?;
    self
      .apply_post_push_file_bindings_blobs_and_conflicts_in_tx(&mut tx, plan, &mut counters)
      .await?;
    let finalized = Self::finalize_post_push_partial_and_run_in_tx(&mut tx, plan, &counters).await?;

    tx.commit()
      .await
      .map_err(|error| GitSyncStoreError::CommitOutcomeUnknown {
        run_id: plan.run.id,
        message: error.to_string(),
        document_conflicts_created: counters.document_conflicts_created,
        file_conflicts_created: counters.file_conflicts_created,
      })?;
    Ok(GitSyncPostPushCommit {
      run: finalized,
      document_conflicts_created: counters.document_conflicts_created,
      file_conflicts_created: counters.file_conflicts_created,
    })
  }

  /// Phase 1 of `commit_post_push`: acquire sorted first-create advisory locks,
  /// resolve `db$<ws>$folders`, acquire sorted page-lifecycle document locks
  /// across `{workspace_id, organizer, leaf docs}`, and materialize any missing
  /// Organizer row only after locking.
  async fn acquire_post_push_locks_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    plan: &GitSyncPostPushPlan,
    profile_owner_id: Uuid,
    organizer_plan: Option<&myoxus_application::git_sync::hierarchy::PreparedOrganizerPlan>,
  ) -> GitSyncResult<Option<Uuid>> {
    let upsert_ids = plan
      .document_upserts
      .iter()
      .map(|document| document.doc_id)
      .collect::<std::collections::BTreeSet<_>>();
    let mut first_create_keys = upsert_ids
      .iter()
      .map(|id| workspace_document_first_create_lock_key(plan.workspace_id, &id.to_string()))
      .collect::<std::collections::BTreeSet<_>>();
    if organizer_plan.is_some() {
      let organizer_ext_id = format!("db${}$folders", plan.workspace_id);
      first_create_keys.insert(workspace_document_first_create_lock_key(
        plan.workspace_id,
        &organizer_ext_id,
      ));
    }
    for key in &first_create_keys {
      sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1)::bigint)")
        .bind(key)
        .execute(&mut **tx)
        .await
        .map_err(Self::map_db_err)?;
    }
    let organizer_lock = if organizer_plan.is_some() {
      Some(
        SqlxDocStore::resolve_organizer_doc_id_for_lock_in_tx(tx, plan.workspace_id)
          .await
          .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?,
      )
    } else {
      None
    };
    let organizer_doc_id = organizer_lock.map(|(id, _)| id);

    let mut lock_ids = upsert_ids;
    lock_ids.extend(plan.document_deletes.iter().copied());
    if let Some(org_plan) = organizer_plan {
      for mutation in &org_plan.doc_link_mutations {
        let doc_id = match mutation {
          myoxus_application::git_sync::hierarchy::PreparedOrganizerDocLinkMutation::Create { doc_id, .. }
          | myoxus_application::git_sync::hierarchy::PreparedOrganizerDocLinkMutation::Move { doc_id, .. }
          | myoxus_application::git_sync::hierarchy::PreparedOrganizerDocLinkMutation::Delete { doc_id, .. } => *doc_id,
        };
        lock_ids.insert(doc_id);
      }
    }
    if let Some(org_doc_id) = organizer_doc_id {
      lock_ids.insert(org_doc_id);
    }
    if !lock_ids.is_empty() {
      lock_ids.insert(plan.workspace_id);
      let locked = lock_ids.into_iter().collect::<Vec<_>>();
      SqlxDocStore::lock_page_lifecycle_document_set(tx, plan.workspace_id, &locked)
        .await
        .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;
    }
    if let Some((org_id, true)) = organizer_lock {
      SqlxDocStore::materialize_organizer_doc_row_in_tx(tx, plan.workspace_id, org_id, profile_owner_id)
        .await
        .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;
    }
    Ok(organizer_doc_id)
  }

  /// Phase 2 of `commit_post_push`: apply document upserts, snapshot stats,
  /// presentation primary-mode updates, soft deletes, and Organizer mutations
  /// via [`SqlxDocStore`].
  async fn apply_post_push_document_mutations_in_tx(
    &self,
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    plan: &GitSyncPostPushPlan,
    profile_owner_id: Uuid,
    organizer_doc_id: Option<Uuid>,
    organizer_plan: Option<&myoxus_application::git_sync::hierarchy::PreparedOrganizerPlan>,
    counters: &mut PostPushCounters,
  ) -> GitSyncResult<()> {
    for document in &plan.document_upserts {
      let existing_doc =
        sqlx::query_as::<_, (Uuid, String)>("SELECT workspace_id, doc_kind FROM docs WHERE id = $1 FOR UPDATE")
          .bind(document.doc_id)
          .fetch_optional(&mut **tx)
          .await
          .map_err(Self::map_db_err)?;
      if let Some((existing_workspace, existing_doc_kind)) = existing_doc {
        if existing_workspace != plan.workspace_id {
          return Err(GitSyncStoreError::Validation(format!(
            "document {} already belongs to another workspace",
            document.doc_id
          )));
        }
        let kind = myoxus_domain::entities::DocKind::from_storage(&existing_doc_kind);
        if kind != myoxus_domain::entities::DocKind::Content {
          return Err(GitSyncStoreError::Validation(format!(
            "document {} has protected doc_kind={} and cannot be overwritten by git sync",
            document.doc_id,
            kind.as_str()
          )));
        }
        if document.expected_create {
          // When a planned CreateInMyoxus collides with an existing row in the
          // same workspace, `WorkspaceAction::CreateDoc` alone is not enough —
          // enforce `DocAction::Update` for the actor before allowing an overwrite.
          let permissions = myoxus_application::permission::PermissionService::new(std::sync::Arc::new(
            crate::auth::SqlxAuthStore::from_pool(self.pool.clone()),
          ));
          let roles = permissions
            .effective_doc_roles(document.actor_user_id, plan.workspace_id, &[document.doc_id])
            .await
            .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;
          let can_update = roles
            .get(&document.doc_id)
            .is_some_and(|role| role.can(myoxus_domain::permission::DocAction::Update));
          if !can_update {
            return Err(GitSyncStoreError::Validation(format!(
              "document {} already exists and actor lacks DocAction::Update",
              document.doc_id
            )));
          }
        }
      }
      let document_result = ensure_imported_workspace_document_at(
        tx,
        ImportedWorkspaceDocumentCreate {
          doc_id: document.doc_id,
          workspace_id: document.workspace_id,
          title: &document.title,
          actor_user_id: document.actor_user_id,
          client_format: "myoxus-git-sync-import",
          provenance: &document.provenance,
          update_existing_title: true,
        },
        Some(document.observed_at),
      )
      .await
      .map_err(Self::map_db_err)?;
      match (document.expected_create, document_result.created) {
        (true, false) => {
          counters.docs_created = counters.docs_created.saturating_sub(1);
          counters.docs_updated = counters.docs_updated.saturating_add(1);
        }
        (false, true) => {
          counters.docs_updated = counters.docs_updated.saturating_sub(1);
          counters.docs_created = counters.docs_created.saturating_add(1);
        }
        _ => {}
      }
      SqlxDocStore::replace_document_snapshot_in_tx(
        tx,
        ReplaceDocumentSnapshot {
          workspace_id: document.workspace_id,
          doc_id: document.doc_id,
          payload: &document.payload,
          observed_at: document.observed_at,
          project_root_title: !document_result.created,
          actor_user_id: Some(document.actor_user_id),
          broadcast_operation: "git_sync_snapshot_update",
        },
      )
      .await
      .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;
      if document_result.created {
        let root_state = SqlxDocStore::load_full_doc_in_tx(tx, plan.workspace_id, plan.workspace_id)
          .await
          .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;
        let root = SqlxDocStore::register_created_page_in_tx(
          tx,
          plan.workspace_id,
          document.doc_id,
          &document.doc_id.to_string(),
          &document.title,
          myoxus_domain::entities::DocKind::Content,
          document.observed_at,
          &root_state,
        )
        .await
        .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;
        SqlxDocStore::append_workspace_doc_broadcast_outbox(
          tx,
          document.doc_id,
          plan.workspace_id,
          Some(document.actor_user_id),
          "page_registration",
          std::slice::from_ref(&root),
        )
        .await
        .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;
      }
    }
    if !plan.document_upserts.is_empty() {
      SqlxDocStore::recompute_workspace_snapshot_storage_stats_in_tx(tx, plan.workspace_id)
        .await
        .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;
    }
    if !plan.primary_mode_updates.is_empty() {
      for (doc_id, primary_mode) in &plan.primary_mode_updates {
        sqlx::query(
          "INSERT INTO document_presentation_state (doc_id, primary_mode, updated_by, updated_at)
           VALUES ($1, $2, $3, now())
           ON CONFLICT (doc_id) DO UPDATE SET
             primary_mode = EXCLUDED.primary_mode,
             updated_by = EXCLUDED.updated_by,
             updated_at = now()",
        )
        .bind(doc_id)
        .bind(primary_mode)
        .bind(profile_owner_id)
        .execute(&mut **tx)
        .await
        .map_err(Self::map_db_err)?;
      }
      sqlx::query("SELECT bump_workspace_document_metadata_index_revision($1)")
        .bind(plan.workspace_id)
        .execute(&mut **tx)
        .await
        .map_err(Self::map_db_err)?;
    }
    let delete_committed_at = chrono::Utc::now();
    for doc_id in &plan.document_deletes {
      let trashed = SqlxDocStore::trash_workspace_document_in_tx(
        tx,
        plan.workspace_id,
        *doc_id,
        Some(profile_owner_id),
        delete_committed_at,
      )
      .await
      .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;
      if !trashed {
        counters.docs_deleted = counters.docs_deleted.saturating_sub(1);
      }
    }
    if let (Some(org_doc_id), Some(org_plan)) = (organizer_doc_id, organizer_plan) {
      counters.folders_synced = SqlxDocStore::apply_git_sync_organizer_plan_in_tx(
        tx,
        plan.workspace_id,
        org_doc_id,
        profile_owner_id,
        "git_sync_organizer_update",
        org_plan,
      )
      .await
      .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;
    }
    Ok(())
  }

  /// Phase 3 of `commit_post_push`: tombstone retired document/file bindings,
  /// stage changing document paths to prevent `git_sync_active_path` swaps,
  /// upsert document bindings/baselines, and persist document conflicts.
  async fn apply_post_push_document_bindings_and_conflicts_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    plan: &GitSyncPostPushPlan,
    counters: &mut PostPushCounters,
  ) -> GitSyncResult<()> {
    for binding_id in &plan.document_tombstone_ids {
      let result = sqlx::query(
        "UPDATE git_sync_document_bindings SET tombstone = true, updated_at = now()
         WHERE id = $1 AND profile_id = $2",
      )
      .bind(binding_id)
      .bind(plan.run.profile_id)
      .execute(&mut **tx)
      .await
      .map_err(Self::map_db_err)?;
      if result.rows_affected() != 1 {
        return Err(GitSyncStoreError::NotFound);
      }
    }
    for repo_path in &plan.file_tombstone_paths {
      sqlx::query(
        "UPDATE git_sync_file_bindings
         SET tombstoned = true, updated_at = now()
         WHERE profile_id = $1 AND repo_path = $2 AND tombstoned = false",
      )
      .bind(plan.run.profile_id)
      .bind(repo_path)
      .execute(&mut **tx)
      .await
      .map_err(Self::map_db_err)?;
    }
    for file_binding_id in &plan.superseded_file_binding_ids {
      let blob_key: Option<String> = sqlx::query_scalar(
        "UPDATE git_sync_file_bindings
         SET tombstoned = true, updated_at = now()
         WHERE id = $1 AND profile_id = $2 AND tombstoned = false
         RETURNING blob_key",
      )
      .bind(file_binding_id)
      .bind(plan.run.profile_id)
      .fetch_optional(&mut **tx)
      .await
      .map_err(Self::map_db_err)?;
      if let Some(blob_key) = blob_key {
        sqlx::query(
          "DELETE FROM git_sync_file_baselines
           WHERE profile_id = $1 AND blob_key = $2
             AND NOT EXISTS (
               SELECT 1 FROM git_sync_file_bindings
               WHERE profile_id = $1 AND blob_key = $2 AND tombstoned = false
             )",
        )
        .bind(plan.run.profile_id)
        .bind(&blob_key)
        .execute(&mut **tx)
        .await
        .map_err(Self::map_db_err)?;
      }
    }
    // Stage existing bindings whose `repo_path` is changing through temporary
    // transaction-local paths so path swaps (A<->B) and chained renames
    // (A->B, B->C) never hit `git_sync_active_path` (23505) mid-loop.
    for binding in &plan.document_bindings {
      sqlx::query(
        "UPDATE git_sync_document_bindings
         SET repo_path = $3, updated_at = now()
         WHERE id = $1 AND profile_id = $2 AND workspace_id = $4 AND doc_id = $5
           AND NOT tombstone AND repo_path IS DISTINCT FROM $6",
      )
      .bind(binding.id)
      .bind(binding.profile_id)
      .bind(format!(".myoxus-commit/{}.pending", binding.id))
      .bind(binding.workspace_id)
      .bind(binding.doc_id)
      .bind(&binding.repo_path)
      .execute(&mut **tx)
      .await
      .map_err(Self::map_db_err)?;
    }
    for binding in &plan.document_bindings {
      let result = sqlx::query(
        "INSERT INTO git_sync_document_bindings
           (id, profile_id, workspace_id, doc_id, sync_id, repo_path,
            last_commit_oid, content_hash, structure_hash, baseline_repo_path,
            baseline_myoxus_path, source_format, source_blob_key, tombstone)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14)
         ON CONFLICT (id, binding_kind) DO UPDATE SET
           repo_path = EXCLUDED.repo_path,
           last_commit_oid = EXCLUDED.last_commit_oid,
           content_hash = EXCLUDED.content_hash,
           structure_hash = EXCLUDED.structure_hash,
           baseline_repo_path = EXCLUDED.baseline_repo_path,
           baseline_myoxus_path = EXCLUDED.baseline_myoxus_path,
           source_format = EXCLUDED.source_format,
           source_blob_key = EXCLUDED.source_blob_key,
           tombstone = EXCLUDED.tombstone,
           updated_at = now()
         WHERE git_sync_document_bindings.profile_id = EXCLUDED.profile_id
           AND git_sync_document_bindings.workspace_id = EXCLUDED.workspace_id
           AND git_sync_document_bindings.doc_id = EXCLUDED.doc_id",
      )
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
      .execute(&mut **tx)
      .await
      .map_err(Self::map_db_err)?;
      if result.rows_affected() != 1 {
        return Err(GitSyncStoreError::Validation(format!(
          "document binding {} conflicts with existing ownership",
          binding.id
        )));
      }
    }
    for baseline in &plan.document_baselines {
      let result = sqlx::query(
        "UPDATE git_sync_document_bindings
         SET (baseline_content_hash, baseline_commit_oid, baseline_myoxus_updated_at, baseline_captured_at) = ($2, $3, $4, now())
         WHERE id = $1 AND profile_id = $5",
      )
      .bind(baseline.binding_id)
      .bind(&baseline.content_hash)
      .bind(&baseline.commit_oid)
      .bind(baseline.myoxus_updated_at)
      .bind(plan.run.profile_id)
      .execute(&mut **tx)
      .await
      .map_err(Self::map_db_err)?;
      if result.rows_affected() != 1 {
        return Err(GitSyncStoreError::Validation(format!(
          "document baseline binding {} does not belong to profile {}",
          baseline.binding_id, plan.run.profile_id
        )));
      }
    }
    for conflict in &plan.document_conflicts {
      let owns_objects: bool = sqlx::query_scalar(
        "SELECT EXISTS(
           SELECT 1 FROM docs d
           WHERE d.id = $1 AND d.workspace_id = $2
             AND ($3::uuid IS NULL OR EXISTS(
               SELECT 1 FROM git_sync_document_bindings b
               WHERE b.id = $3 AND b.profile_id = $4
             ))
         )",
      )
      .bind(conflict.doc_id)
      .bind(plan.workspace_id)
      .bind(conflict.binding_id)
      .bind(plan.run.profile_id)
      .fetch_one(&mut **tx)
      .await
      .map_err(Self::map_db_err)?;
      if !owns_objects {
        return Err(GitSyncStoreError::Validation(format!(
          "document conflict {} crosses workspace or binding ownership",
          conflict.id
        )));
      }
      counters.document_conflicts_created += usize::from(conflict_observation::document(tx, conflict).await?.1);
    }
    Ok(())
  }

  /// Phase 4 of `commit_post_push`: register promoted blob metadata, persist
  /// `blobs.extracted_search_text`, upsert file bindings/baselines/conflicts,
  /// record version links, and mark blob promotions committed.
  async fn apply_post_push_file_bindings_blobs_and_conflicts_in_tx(
    &self,
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    plan: &GitSyncPostPushPlan,
    counters: &mut PostPushCounters,
  ) -> GitSyncResult<()> {
    let promoted_keys: Vec<String> = sqlx::query_scalar(
      "SELECT final_key FROM git_sync_blob_promotions WHERE id=ANY($1) AND workspace_id=$2 AND run_id=$3",
    )
    .bind(&plan.blob_promotion_ids)
    .bind(plan.workspace_id)
    .bind(plan.run.id)
    .fetch_all(&mut **tx)
    .await
    .map_err(Self::map_db_err)?;
    let promoted_key_set: std::collections::HashSet<&str> = promoted_keys.iter().map(String::as_str).collect();
    let mut seen_blob_keys = std::collections::HashSet::new();
    let mut normal_assets = Vec::new();
    for binding in &plan.file_bindings {
      let storage_key = format!("{}/{}", plan.workspace_id, binding.blob_key);
      if !promoted_key_set.contains(storage_key.as_str()) || !seen_blob_keys.insert(binding.blob_key.clone()) {
        continue;
      }
      normal_assets.push(myoxus_application::markdown::PreparedMarkdownAssetWrite {
        metadata: myoxus_application::markdown::MaterializedMarkdownAsset {
          original_source: binding.repo_path.clone(),
          blob_key: binding.blob_key.clone(),
          mime: binding.mime_type.clone(),
          size: usize::try_from(binding.file_size)
            .map_err(|_| GitSyncStoreError::Validation("Git asset size out of range".into()))?,
          checksum: binding.content_hash.clone(),
        },
        bytes: bytes::Bytes::new(),
      });
    }
    for asset in &plan.document_asset_writes {
      let storage_key = format!("{}/{}", plan.workspace_id, asset.metadata.blob_key);
      if !promoted_key_set.contains(storage_key.as_str()) || !seen_blob_keys.insert(asset.metadata.blob_key.clone()) {
        continue;
      }
      normal_assets.push(myoxus_application::markdown::PreparedMarkdownAssetWrite {
        metadata: asset.metadata.clone(),
        bytes: bytes::Bytes::new(),
      });
    }
    if !normal_assets.is_empty() {
      crate::blob::SqlxBlobStore::new(self.pool.clone())
        .reserve_markdown_import_assets_in_tx(tx, plan.workspace_id, &normal_assets)
        .await
        .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;
    }
    let mut backfilled_search_blob_keys = std::collections::HashSet::new();
    for (blob_key, extracted_text) in &plan.blob_extracted_search_text {
      crate::blob::SqlxBlobStore::set_blob_extracted_search_text_in_tx(
        tx,
        plan.workspace_id,
        blob_key,
        Some(extracted_text.as_str()),
      )
      .await
      .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;
      backfilled_search_blob_keys.insert(blob_key.as_str());
    }
    if !backfilled_search_blob_keys.is_empty() {
      let upserted_doc_ids: std::collections::HashSet<Uuid> =
        plan.document_upserts.iter().map(|doc| doc.doc_id).collect();
      let mut reindex_doc_ids = std::collections::BTreeSet::new();
      for binding in &plan.document_bindings {
        if !binding.tombstone
          && !upserted_doc_ids.contains(&binding.doc_id)
          && binding
            .source_blob_key
            .as_deref()
            .is_some_and(|key| backfilled_search_blob_keys.contains(key))
        {
          reindex_doc_ids.insert(binding.doc_id);
        }
      }
      for doc_id in reindex_doc_ids {
        SqlxDocStore::append_doc_updated_outbox(tx, doc_id, plan.workspace_id)
          .await
          .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;
      }
    }
    for binding in &plan.file_bindings {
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
      .execute(&mut **tx)
      .await
      .map_err(Self::map_db_err)?;
      if result.rows_affected() != 1 {
        return Err(GitSyncStoreError::Validation(format!(
          "file binding {} conflicts with existing workspace ownership",
          binding.id
        )));
      }
    }
    for baseline in &plan.file_baselines {
      sqlx::query(
        "INSERT INTO git_sync_file_baselines
           (id, profile_id, blob_key, content_hash, commit_oid, synced_at)
         VALUES ($1,$2,$3,$4,$5,now())
         ON CONFLICT (profile_id, blob_key) DO UPDATE SET
           content_hash = EXCLUDED.content_hash,
           commit_oid = EXCLUDED.commit_oid,
           synced_at = now()",
      )
      .bind(baseline.id)
      .bind(baseline.profile_id)
      .bind(&baseline.blob_key)
      .bind(&baseline.content_hash)
      .bind(&baseline.commit_oid)
      .execute(&mut **tx)
      .await
      .map_err(Self::map_db_err)?;
    }
    for blob_key in &plan.file_baseline_deletes {
      sqlx::query("DELETE FROM git_sync_file_baselines WHERE profile_id = $1 AND blob_key = $2")
        .bind(plan.run.profile_id)
        .bind(blob_key)
        .execute(&mut **tx)
        .await
        .map_err(Self::map_db_err)?;
    }
    for conflict in &plan.file_conflicts {
      if let Some(binding_id) = conflict.binding_id {
        let owns_binding: bool = sqlx::query_scalar(
          "SELECT EXISTS(
             SELECT 1 FROM git_sync_file_bindings
             WHERE id = $1 AND profile_id = $2 AND workspace_id = $3
           )",
        )
        .bind(binding_id)
        .bind(plan.run.profile_id)
        .bind(plan.workspace_id)
        .fetch_one(&mut **tx)
        .await
        .map_err(Self::map_db_err)?;
        if !owns_binding {
          return Err(GitSyncStoreError::Validation(format!(
            "file conflict {} crosses binding ownership",
            conflict.id
          )));
        }
      }
      counters.file_conflicts_created += usize::from(conflict_observation::file(tx, conflict).await?.1);
    }
    for link in &plan.version_links {
      sqlx::query(
        "INSERT INTO git_sync_version_links
           (id, profile_id, run_id, sync_object_kind, sync_object_id,
            direction, git_commit_oid, myoxus_history_id, repo_path, content_hash)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)",
      )
      .bind(link.id)
      .bind(link.profile_id)
      .bind(link.run_id)
      .bind(&link.sync_object_kind)
      .bind(&link.sync_object_id)
      .bind(&link.direction)
      .bind(&link.git_commit_oid)
      .bind(link.myoxus_history_id)
      .bind(&link.repo_path)
      .bind(&link.content_hash)
      .execute(&mut **tx)
      .await
      .map_err(Self::map_db_err)?;
    }
    if !plan.blob_promotion_ids.is_empty() {
      let promoted = sqlx::query(
        "UPDATE git_sync_blob_promotions
         SET db_committed = true
         WHERE id = ANY($1) AND run_id = $2 AND profile_id = $3
           AND newly_promoted IS NOT NULL AND db_committed = false",
      )
      .bind(&plan.blob_promotion_ids)
      .bind(plan.run.id)
      .bind(plan.run.profile_id)
      .execute(&mut **tx)
      .await
      .map_err(Self::map_db_err)?;
      if promoted.rows_affected() != plan.blob_promotion_ids.len() as u64 {
        return Err(GitSyncStoreError::Validation(format!(
          "expected {} prepared blob promotion(s), updated {}",
          plan.blob_promotion_ids.len(),
          promoted.rows_affected()
        )));
      }
    }
    Ok(())
  }

  /// Phase 5 of `commit_post_push`: advance partial-session item/session rows,
  /// disarm `force_full_projection` when cutover completes, and finalize the
  /// `git_sync_runs` row.
  async fn finalize_post_push_partial_and_run_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    plan: &GitSyncPostPushPlan,
    counters: &PostPushCounters,
  ) -> GitSyncResult<GitSyncRun> {
    if let Some(partial) = &plan.partial {
      let owns_session: bool = sqlx::query_scalar(
        "SELECT EXISTS(
           SELECT 1 FROM git_sync_partial_sessions
           WHERE id = $1 AND profile_id = $2
         )",
      )
      .bind(partial.session_id)
      .bind(plan.run.profile_id)
      .fetch_one(&mut **tx)
      .await
      .map_err(Self::map_db_err)?;
      if !owns_session {
        return Err(GitSyncStoreError::Validation(
          "partial finalization crosses session ownership".to_string(),
        ));
      }
      for (item_ids, status, error_class, error_message) in [
        (&partial.completed_item_ids, "Completed", None, None),
        (
          &partial.failed_item_ids,
          "Failed",
          Some("InternalError"),
          Some("action failed during sync run"),
        ),
        (
          &partial.conflicted_item_ids,
          "Conflicted",
          Some("GitConflict"),
          Some("conflict detected during sync planning"),
        ),
      ] {
        if item_ids.is_empty() {
          continue;
        }
        let updated = sqlx::query(
          "UPDATE git_sync_partial_items
           SET status = $2, last_run_id = $3, error_class = $4,
               error_message = $5, updated_at = now()
           WHERE id = ANY($1) AND status = 'Running' AND last_run_id = $3",
        )
        .bind(item_ids)
        .bind(status)
        .bind(partial.run_id)
        .bind(error_class)
        .bind(error_message)
        .execute(&mut **tx)
        .await
        .map_err(Self::map_db_err)?;
        if updated.rows_affected() != item_ids.len() as u64 {
          return Err(GitSyncStoreError::Validation(format!(
            "partial finalization expected {} {status} item(s), updated {}",
            item_ids.len(),
            updated.rows_affected()
          )));
        }
      }
      sqlx::query(
        "WITH counts AS (
           SELECT COUNT(*)::int AS total,
                  COUNT(*) FILTER (WHERE status IN ('Completed','Failed','Conflicted'))::int AS processed,
                  COUNT(*) FILTER (WHERE status IN ('Failed','Conflicted'))::int AS failed,
                  COUNT(*) FILTER (WHERE status IN ('Pending','Running'))::int AS remaining
           FROM git_sync_partial_items WHERE session_id = $1
         )
         UPDATE git_sync_partial_sessions s
         SET total_items = counts.total, processed_items = counts.processed,
             failed_items = counts.failed, last_run_id = $2,
             status = CASE WHEN counts.remaining = 0 AND counts.failed = 0 THEN 'Completed'
                           WHEN counts.remaining = 0 THEN 'CompletedWithFailures'
                           ELSE 'Open' END,
             completed_at = CASE WHEN counts.remaining = 0
                                 THEN COALESCE(s.completed_at, now()) ELSE NULL END,
             updated_at = now()
         FROM counts WHERE s.id = $1",
      )
      .bind(partial.session_id)
      .bind(partial.run_id)
      .execute(&mut **tx)
      .await
      .map_err(Self::map_db_err)?;
    }

    // Atomically disarm `force_full_projection` once an outbound run completes
    // with no open partial session and no remaining active non-content bindings.
    if plan.run.direction != myoxus_domain::git_sync::SyncDirection::GitToMyoxus {
      sqlx::query(
        "UPDATE git_sync_profiles
         SET force_full_projection = FALSE, updated_at = now()
         WHERE id = $1
           AND force_full_projection = TRUE
           AND NOT EXISTS (
             SELECT 1 FROM git_sync_partial_sessions
             WHERE profile_id = $1 AND status = 'Open'
           )
           AND NOT EXISTS (
             SELECT 1 FROM git_sync_document_bindings b
             JOIN docs d ON d.id = b.doc_id
             WHERE b.profile_id = $1
               AND NOT b.tombstone
               AND d.workspace_id = $2
               AND d.doc_kind <> 'content'
           )",
      )
      .bind(plan.run.profile_id)
      .bind(plan.workspace_id)
      .execute(&mut **tx)
      .await
      .map_err(Self::map_db_err)?;
    }

    let error_class = plan.run.error_class.map(|value| value.to_string());
    let file_diagnostics_json = serde_json::to_value(&plan.run.file_diagnostics)
      .map_err(|error| GitSyncStoreError::Validation(format!("serialize file_diagnostics: {error}")))?;
    let update_run_sql = format!(
      "UPDATE git_sync_runs
       SET status = $4, finished_at = $5, commit_after = $6,
           observed_remote_oid = $7, reconciliation_required = false,
           reconciliation_reason = NULL,
           docs_created = $8, docs_updated = $9, docs_deleted = $10,
           conflicts_found = $11, error_message = $12, error_class = $13,
           files_pulled = $14, files_pushed = $15, files_deleted = $16,
           files_denied = $17, files_warned = $18, folders_synced = $19,
           file_diagnostics_json = $20
       WHERE id = $1 AND profile_id = $2 AND status = 'Running' AND job_id = $3
       RETURNING {RUN_COLUMNS}"
    );
    let row = sqlx::query(sqlx::AssertSqlSafe(update_run_sql))
      .bind(plan.run.id)
      .bind(plan.run.profile_id)
      .bind(&plan.expected_job_id)
      .bind(plan.run.status.to_string())
      .bind(plan.run.finished_at)
      .bind(&plan.run.commit_after)
      .bind(&plan.run.observed_remote_oid)
      .bind(counters.docs_created)
      .bind(counters.docs_updated)
      .bind(counters.docs_deleted)
      .bind(plan.run.conflicts_found)
      .bind(&plan.run.error_message)
      .bind(&error_class)
      .bind(plan.run.files_pulled)
      .bind(plan.run.files_pushed)
      .bind(plan.run.files_deleted)
      .bind(plan.run.files_denied)
      .bind(plan.run.files_warned)
      .bind(counters.folders_synced)
      .bind(&file_diagnostics_json)
      .fetch_optional(&mut **tx)
      .await
      .map_err(Self::map_db_err)?
      .ok_or(GitSyncStoreError::NotFound)?;
    Self::map_run_row(row)
  }

  /// Emergency saga marker used only after the remote branch was verified but
  /// the normal post-push transaction rolled back.
  #[instrument(skip(self, run, reason), fields(run_id = %run.id, profile_id = %run.profile_id, job_id))]
  pub async fn mark_reconciliation_required(
    &self,
    run: &GitSyncRun,
    job_id: &str,
    observed_remote_oid: &str,
    reason: &str,
  ) -> GitSyncResult<bool> {
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    let file_diagnostics_json = serde_json::to_value(&run.file_diagnostics)
      .map_err(|error| GitSyncStoreError::Validation(format!("serialize file_diagnostics: {error}")))?;
    let result = sqlx::query(
      "UPDATE git_sync_runs
       SET status = 'Failed', finished_at = now(), commit_after = NULL,
           observed_remote_oid = $4, reconciliation_required = true,
           reconciliation_reason = $5, error_message = $5,
           error_class = 'InternalError', docs_created = $6,
           docs_updated = $7, docs_deleted = $8, conflicts_found = $9,
           files_pulled = $10, files_pushed = $11, files_deleted = $12,
           files_denied = $13, files_warned = $14, folders_synced = $15,
           file_diagnostics_json = $16
       WHERE id = $1 AND profile_id = $2 AND status = 'Running' AND job_id = $3",
    )
    .bind(run.id)
    .bind(run.profile_id)
    .bind(job_id)
    .bind(observed_remote_oid)
    .bind(reason)
    .bind(run.docs_created)
    .bind(run.docs_updated)
    .bind(run.docs_deleted)
    .bind(run.conflicts_found)
    .bind(run.files_pulled)
    .bind(run.files_pushed)
    .bind(run.files_deleted)
    .bind(run.files_denied)
    .bind(run.files_warned)
    .bind(run.folders_synced)
    .bind(&file_diagnostics_json)
    .execute(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    if result.rows_affected() == 1 {
      sqlx::query(
        "UPDATE git_sync_partial_items
         SET status = 'Failed', error_class = 'InternalError',
             error_message = $2, updated_at = now()
         WHERE last_run_id = $1 AND status = 'Running'",
      )
      .bind(run.id)
      .bind(reason)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
      sqlx::query(
        "WITH affected AS (
           SELECT DISTINCT session_id FROM git_sync_partial_items WHERE last_run_id = $1
         ), counts AS (
           SELECT i.session_id, COUNT(*)::int AS total,
                  COUNT(*) FILTER (WHERE i.status IN ('Completed','Failed','Conflicted'))::int AS processed,
                  COUNT(*) FILTER (WHERE i.status IN ('Failed','Conflicted'))::int AS failed,
                  COUNT(*) FILTER (WHERE i.status IN ('Pending','Running'))::int AS remaining
           FROM git_sync_partial_items i
           JOIN affected a ON a.session_id = i.session_id
           GROUP BY i.session_id
         )
         UPDATE git_sync_partial_sessions s
         SET total_items = counts.total, processed_items = counts.processed,
             failed_items = counts.failed, last_run_id = $1,
             status = CASE WHEN counts.remaining = 0 THEN 'CompletedWithFailures' ELSE 'Open' END,
             completed_at = CASE WHEN counts.remaining = 0 THEN COALESCE(s.completed_at, now()) ELSE NULL END,
             updated_at = now()
         FROM counts WHERE s.id = counts.session_id",
      )
      .bind(run.id)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
    }
    tx.commit().await.map_err(Self::map_db_err)?;
    Ok(result.rows_affected() == 1)
  }
}
