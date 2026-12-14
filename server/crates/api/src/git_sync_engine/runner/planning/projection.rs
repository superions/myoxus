// SPDX-License-Identifier: AGPL-3.0-or-later
//! Stage 2c: incremental Markdown projection, authoritative legacy file-binding
//! promotion guard, canonical non-Markdown `M_L` hashing, and file-pipeline
//! reconciliation.

use std::collections::{BTreeSet, HashMap, HashSet};

use tracing::{debug, info, trace, warn};
use uuid::Uuid;

use myoxus_application::git_sync::file_reconcile::{self, FileReconcileAction, GitFileEntry};
use myoxus_application::git_sync::reconcile::BaselineState;
use myoxus_application::markdown::AdmittedMarkdownAttachment;
use myoxus_domain::git_sync::{BindingId, GitSyncBinding, GitSyncFileBinding, GitSyncSourceFormat, SyncDirection};

use super::{EffectivePathCoordinates, FileReconcileResult, LoadedSyncState, LoadedWorktreeAndBindings};
use crate::git_sync_engine::runner::admission::PreparedSyncContext;
use crate::git_sync_engine::runner::{RunnerServices, persist_attempt_error};
use crate::git_sync_engine::{authz::DocumentAuthorizationGate, codecs, error::SyncError, loader};

/// Safe operator-facing diagnostic message for a failed canonical `M_L` hash on
/// a bound non-Markdown document. Keeps known domain diagnostics (missing or
/// ambiguous attachment blocks, missing blobs) actionable while redacting raw
/// storage, database, or decoder internals.
fn sanitize_non_markdown_hash_diagnostic(format: GitSyncSourceFormat, reason: &str) -> String {
  if reason.contains("bound attachment block is missing") {
    return "Bound attachment block is missing from the attachment page".to_string();
  }
  if reason.contains("canonical binary is ambiguous") {
    return "Attachment page contains multiple non-matching attachment blocks; canonical file is ambiguous".to_string();
  }
  if reason.contains("is missing or incomplete") {
    return "Referenced attachment blob is missing or incomplete".to_string();
  }
  if reason.contains("blob checksum lookup failed") || reason.contains("could not be read from storage") {
    return "Referenced attachment blob could not be read from workspace storage".to_string();
  }
  if reason.contains("has no stored checksum") {
    return "Referenced attachment blob has no verified checksum".to_string();
  }
  format!(
    "Failed to compute canonical content hash for synced {} document",
    format.as_str()
  )
}

/// Projects changed Markdown documents, enforces the authoritative legacy
/// file-binding promotion guard, computes canonical `M_L` hashes for bound
/// non-Markdown documents, and reconciles the non-Markdown file pipeline.
pub(super) async fn select_and_project_documents(
  services: &RunnerServices<'_>,
  raw: LoadedWorktreeAndBindings,
  coords: EffectivePathCoordinates,
) -> Result<LoadedSyncState, SyncError> {
  let LoadedWorktreeAndBindings {
    mut ctx,
    open_partial_before_load,
    last_sync,
    load_result,
    mut myoxus_docs,
    bindings,
    mut file_bindings,
    previous_manifest,
    mime_config,
    git_files,
    mut non_markdown_docs,
    mut scanned_file_items,
    observed_git_paths,
    all_worktree_paths,
    quarantined_git_paths,
    mut superseded_file_binding_ids,
    scanned_files_denied,
    scanned_files_warned,
    baselines,
  } = raw;
  let EffectivePathCoordinates {
    planned_paths,
    stored_folder_repo_dirs,
    effective_link_paths,
    baseline_projection_paths,
    myoxus_moved_doc_ids,
    git_moved_doc_ids,
    baseline_coordinate_doc_ids,
    baseline_myoxus_paths,
  } = coords;

  let store = &services.store;
  let pool = services.pool;
  let config = services.config;
  let profile_id = ctx.profile.id;
  let binding_by_doc: HashMap<Uuid, &GitSyncBinding> = bindings.iter().map(|b| (b.doc_id, b)).collect();
  let active_doc_ids: HashSet<Uuid> = myoxus_docs.iter().map(|doc| doc.doc_id).collect();
  let binding_by_id: HashMap<Uuid, Uuid> = bindings.iter().map(|b| (b.id, b.doc_id)).collect();
  let baseline_doc_ids: HashSet<Uuid> = baselines
    .iter()
    .filter_map(|(binding_id, _)| binding_by_id.get(binding_id).copied())
    .collect();
  let force_full_projection = ctx.run.direction != SyncDirection::GitToMyoxus
    && (ctx.profile.force_full_projection || !ctx.excluded_binding_ids.is_empty());
  let projection_since = if force_full_projection {
    None
  } else {
    open_partial_before_load
      .as_ref()
      .and_then(|session| session.source_workspace_watermark)
      .or(last_sync)
  };
  let pending_partial_doc_ids = if let Some(session) = &open_partial_before_load {
    let limit = if config.max_docs_per_sync == 0 {
      usize::MAX
    } else {
      config.max_docs_per_sync
    };
    match store.peek_next_pending_partial_doc_ids(session.id, limit).await {
      Ok(doc_ids) => Some(doc_ids.into_iter().collect::<HashSet<_>>()),
      Err(store_error) => {
        let error = SyncError::permanent(
          format!("preview partial document batch: {store_error}"),
          profile_id,
          "partial_items",
        );
        persist_attempt_error(store, &mut ctx.run, &ctx.queue_job_id, &error, 0).await?;
        return Err(error);
      }
    }
  } else {
    None
  };
  let mut projection_selection = match loader::select_projection_doc_ids_with_moves(
    pool,
    loader::ProjectionSelectionInput {
      workspace_id: ctx.profile.workspace_id,
      docs: &myoxus_docs,
      effective_updated_at: &load_result.effective_updated_at,
      since: projection_since,
      baseline_doc_ids: &baseline_doc_ids,
      baseline_paths: &baseline_myoxus_paths,
      moved_doc_ids: &myoxus_moved_doc_ids,
      git_moved_doc_ids: &git_moved_doc_ids,
      pending_partial_doc_ids: pending_partial_doc_ids.as_ref(),
    },
  )
  .await
  {
    Ok(selection) => selection,
    Err(error) => {
      persist_attempt_error(store, &mut ctx.run, &ctx.queue_job_id, &error, 0).await?;
      return Err(error);
    }
  };
  let open_conflict_ids = match store
    .projection_required_conflict_document_ids(profile_id, projection_since)
    .await
  {
    Ok(ids) => ids,
    Err(error) => {
      let error = SyncError::database(format!("load unresolved document projection: {error}"), "load_state");
      persist_attempt_error(store, &mut ctx.run, &ctx.queue_job_id, &error, 0).await?;
      return Err(error);
    }
  };
  let open_conflict_set: HashSet<Uuid> = open_conflict_ids.iter().copied().collect();
  projection_selection
    .doc_ids
    .extend(open_conflict_ids.into_iter().filter(|id| {
      active_doc_ids.contains(id)
        && pending_partial_doc_ids
          .as_ref()
          .is_none_or(|pending| pending.contains(id))
    }));
  let unchanged_git_only_moved_ids: HashSet<Uuid> = git_moved_doc_ids
    .iter()
    .copied()
    .filter(|id| {
      !myoxus_moved_doc_ids.contains(id)
        && baseline_doc_ids.contains(id)
        && !open_conflict_set.contains(id)
        && projection_since.is_some_and(|since| {
          load_result
            .effective_updated_at
            .get(id)
            .is_some_and(|updated| *updated <= since)
        })
    })
    .collect();
  if !unchanged_git_only_moved_ids.is_empty() {
    projection_selection
      .doc_ids
      .retain(|id| !unchanged_git_only_moved_ids.contains(id));
  }
  let non_markdown_bound_doc_ids: HashSet<Uuid> = bindings
    .iter()
    .filter(|b| !b.tombstone && !b.source_format.is_markdown())
    .map(|b| b.doc_id)
    .collect();
  let markdown_projection_doc_ids: HashSet<Uuid> = projection_selection
    .doc_ids
    .iter()
    .copied()
    .filter(|id| !non_markdown_bound_doc_ids.contains(id))
    .collect();
  let non_markdown_projection_doc_ids: HashSet<Uuid> = projection_selection
    .doc_ids
    .iter()
    .copied()
    .filter(|id| non_markdown_bound_doc_ids.contains(id))
    .collect();
  debug!(
    selected = projection_selection.doc_ids.len(),
    markdown_selected = markdown_projection_doc_ids.len(),
    non_markdown_selected = non_markdown_projection_doc_ids.len(),
    total = myoxus_docs.len(),
    used_fresh_document_graph = projection_selection.used_fresh_document_graph,
    "selected document payloads for Git projection"
  );

  let authz = DocumentAuthorizationGate::new(store);
  if let Err(error) = authz
    .authorize_projection_documents(
      ctx.profile.workspace_id,
      ctx.profile.owner_id,
      &load_result.reference_external_ids.keys().copied().collect(),
    )
    .await
  {
    persist_attempt_error(store, &mut ctx.run, &ctx.queue_job_id, &error, 0).await?;
    return Err(error);
  }
  let loader::CaptureProjectionResult {
    capture: projection_capture,
    selected: projection_ids,
    anchor_mutated_doc_ids,
  } = match loader::capture_myoxus_docs_with_effective_paths(
    pool,
    loader::CaptureProjectionInput {
      workspace_id: ctx.profile.workspace_id,
      server_origin: &config.server_origin,
      docs: &myoxus_docs,
      authorized_documents: &load_result.reference_documents,
      external_ids: &load_result.reference_external_ids,
      projection_doc_ids: &markdown_projection_doc_ids,
      non_markdown_doc_ids: &non_markdown_bound_doc_ids,
      unchanged_git_only_moved_doc_ids: &unchanged_git_only_moved_ids,
      effective_paths: &effective_link_paths,
    },
  )
  .await
  {
    Ok(captured) => captured,
    Err(error) => {
      persist_attempt_error(store, &mut ctx.run, &ctx.queue_job_id, &error, 0).await?;
      return Err(error);
    }
  };

  let mut non_markdown_snapshots = HashMap::new();
  let mut quarantined_doc_ids = HashSet::new();
  {
    let scanned_doc_paths: HashSet<&str> = git_files
      .iter()
      .map(|(path, _)| path.as_str())
      .chain(non_markdown_docs.iter().map(|doc| doc.repo_path.as_str()))
      .collect();
    for binding in bindings.iter().filter(|binding| !binding.tombstone) {
      if quarantined_git_paths.contains(&binding.repo_path)
        || (observed_git_paths.contains(&binding.repo_path) && !scanned_doc_paths.contains(binding.repo_path.as_str()))
      {
        quarantined_doc_ids.insert(binding.doc_id);
      }
    }
  }

  if !superseded_file_binding_ids.is_empty() {
    let mut markdown_workspace_doc_ids: Vec<Uuid> = myoxus_docs
      .iter()
      .filter(|doc| !non_markdown_bound_doc_ids.contains(&doc.doc_id))
      .map(|doc| doc.doc_id)
      .collect();
    // Include active workspace/folder overview introductions (`README.md`) so
    // legacy non-`assets/` file bindings referenced only from overview intros
    // are never broken by promotion.
    markdown_workspace_doc_ids.extend(load_result.overview_doc_ids.iter().copied());
    let blob_usage = match store
      .list_markdown_referenced_blob_keys_for_workspace_docs(ctx.profile.workspace_id, &markdown_workspace_doc_ids)
      .await
    {
      Ok(usage) => usage,
      Err(error) => {
        let error = SyncError::database(
          format!("failed to load workspace Markdown blob usage: {error}"),
          "legacy_file_promotion_guard",
        )
        .with_profile_id(profile_id);
        persist_attempt_error(store, &mut ctx.run, &ctx.queue_job_id, &error, 0).await?;
        return Err(error);
      }
    };
    let mut myoxus_referenced_blob_keys = blob_usage.referenced_blob_keys;
    let mut block_all_superseded_promotions = false;
    let workspace_key_prefix = format!("{}/", ctx.profile.workspace_id);
    for (snapshot_key, payload) in &projection_capture.snapshots {
      match yjs::extract_portable_asset_references(payload) {
        Ok(refs) => {
          myoxus_referenced_blob_keys.extend(refs.into_iter().map(|asset| {
            asset
              .source_key
              .strip_prefix(&workspace_key_prefix)
              .unwrap_or(&asset.source_key)
              .to_string()
          }));
        }
        Err(error) => {
          warn!(
            profile_id = %profile_id,
            snapshot_key = %snapshot_key,
            error = %error,
            "failed to extract portable asset references from projected Markdown snapshot; blocking legacy file-binding promotions conservatively"
          );
          block_all_superseded_promotions = true;
        }
      }
    }
    let unprojected_dirty_doc_ids: HashSet<Uuid> = blob_usage
      .unindexed_doc_ids
      .into_iter()
      .filter(|doc_id| {
        let snapshot_key = load_result
          .reference_external_ids
          .get(doc_id)
          .cloned()
          .unwrap_or_else(|| doc_id.to_string());
        !projection_capture.snapshots.contains_key(&snapshot_key)
      })
      .collect();
    if !block_all_superseded_promotions && !unprojected_dirty_doc_ids.is_empty() {
      let doc_service = myoxus_application::doc::DocService::new(std::sync::Arc::new(
        myoxus_infrastructure::doc::SqlxDocStore::new(pool.clone()),
      ));
      let dirty_snapshots =
        match loader::load_projection_snapshots(&doc_service, ctx.profile.workspace_id, &unprojected_dirty_doc_ids)
          .await
        {
          Ok(snapshots) => snapshots,
          Err(error) => {
            let error = error.with_profile_id(profile_id);
            persist_attempt_error(store, &mut ctx.run, &ctx.queue_job_id, &error, 0).await?;
            return Err(error);
          }
        };
      for (doc_id, payload) in &dirty_snapshots {
        match yjs::extract_portable_asset_references(payload) {
          Ok(refs) => {
            myoxus_referenced_blob_keys.extend(refs.into_iter().map(|asset| {
              asset
                .source_key
                .strip_prefix(&workspace_key_prefix)
                .unwrap_or(&asset.source_key)
                .to_string()
            }));
          }
          Err(error) => {
            warn!(
              profile_id = %profile_id,
              doc_id = %doc_id,
              error = %error,
              "failed to extract portable asset references from unindexed Markdown snapshot; blocking legacy file-binding promotions conservatively"
            );
            block_all_superseded_promotions = true;
          }
        }
      }
    }
    let blocked_promotions: HashSet<Uuid> = if block_all_superseded_promotions {
      superseded_file_binding_ids.clone()
    } else {
      file_bindings
        .iter()
        .filter(|binding| {
          superseded_file_binding_ids.contains(&binding.id) && myoxus_referenced_blob_keys.contains(&binding.blob_key)
        })
        .map(|binding| binding.id)
        .collect()
    };
    if !blocked_promotions.is_empty() {
      superseded_file_binding_ids.retain(|id| !blocked_promotions.contains(id));
      let mut kept_non_md = Vec::with_capacity(non_markdown_docs.len());
      for doc in non_markdown_docs {
        if doc
          .supersedes_file_binding_id
          .is_some_and(|id| blocked_promotions.contains(&id))
        {
          scanned_file_items.push(loader::LoadedFileItem {
            repo_path: doc.repo_path,
            content_hash: doc.content_hash,
            bytes: doc.bytes,
            mime_result: doc.mime_result,
            policy_decision: doc.policy_decision,
          });
        } else {
          kept_non_md.push(doc);
        }
      }
      non_markdown_docs = kept_non_md;
    }
  }
  if !non_markdown_projection_doc_ids.is_empty() {
    let doc_service = myoxus_application::doc::DocService::new(std::sync::Arc::new(
      myoxus_infrastructure::doc::SqlxDocStore::new(pool.clone()),
    ));
    non_markdown_snapshots =
      match loader::load_projection_snapshots(&doc_service, ctx.profile.workspace_id, &non_markdown_projection_doc_ids)
        .await
      {
        Ok(snapshots) => snapshots,
        Err(error) => {
          let error = error.with_profile_id(profile_id);
          persist_attempt_error(store, &mut ctx.run, &ctx.queue_job_id, &error, 0).await?;
          return Err(error);
        }
      };
    for doc in &mut myoxus_docs {
      if !non_markdown_projection_doc_ids.contains(&doc.doc_id) {
        continue;
      }
      let Some(binding) = binding_by_doc.get(&doc.doc_id).copied() else {
        continue;
      };
      let Some(snapshot) = non_markdown_snapshots.get(&doc.doc_id) else {
        continue;
      };
      match codecs::compute_myoxus_content_hash(
        pool,
        Some(services.blob_storage),
        ctx.profile.workspace_id,
        binding.source_format,
        &binding.repo_path,
        &doc.title,
        snapshot,
        binding.source_blob_key.as_deref(),
      )
      .await
      {
        Ok(canonical_hash) => {
          doc.content_hash = Some(canonical_hash);
        }
        Err(reason) => {
          warn!(
            profile_id = %profile_id,
            doc_id = %doc.doc_id,
            repo_path = %binding.repo_path,
            source_format = binding.source_format.as_str(),
            reason = %reason,
            "git-sync: failed to compute canonical hash for bound non-Markdown document"
          );
          quarantined_doc_ids.insert(doc.doc_id);
          let safe_message = sanitize_non_markdown_hash_diagnostic(binding.source_format, &reason);
          myoxus_application::git_sync::format_codec::push_bounded_diagnostic(
            &mut ctx.run.file_diagnostics,
            binding.repo_path.clone(),
            myoxus_domain::git_sync::GitSyncFileDiagnosticKind::ConversionFailed,
            None,
            &safe_message,
          );
        }
      }
    }
  }

  let file_reconcile_result = reconcile_file_pipeline(
    services,
    &ctx,
    &projection_capture,
    &all_worktree_paths,
    &effective_link_paths,
    &mut file_bindings,
    &superseded_file_binding_ids,
    &quarantined_git_paths,
    scanned_file_items,
    scanned_files_denied,
    scanned_files_warned,
    &mime_config,
  )
  .await;
  if let Some(error) = file_reconcile_result.error {
    persist_attempt_error(store, &mut ctx.run, &ctx.queue_job_id, &error, 0).await?;
    return Err(error);
  }

  let mut asset_keys_by_path = file_bindings
    .iter()
    .filter(|binding| !binding.tombstoned && !superseded_file_binding_ids.contains(&binding.id))
    .map(|binding| (binding.repo_path.clone(), binding.blob_key.clone()))
    .collect::<HashMap<_, _>>();
  let mut admitted_assets_by_path = file_bindings
    .iter()
    .filter(|binding| !binding.tombstoned && !superseded_file_binding_ids.contains(&binding.id))
    .map(|binding| {
      (
        binding.repo_path.clone(),
        AdmittedMarkdownAttachment {
          blob_key: binding.blob_key.clone(),
          mime_type: binding.mime_type.clone(),
          file_size: binding.file_size,
        },
      )
    })
    .collect::<HashMap<_, _>>();
  for action in &file_reconcile_result.actions {
    match action {
      FileReconcileAction::PushToGit {
        repo_path, blob_key, ..
      } => {
        asset_keys_by_path.insert(repo_path.clone(), blob_key.clone());
      }
      FileReconcileAction::PullToMyoxus {
        repo_path,
        content_hash,
        bytes,
        mime_type,
      } => {
        let blob_key = file_reconcile::blob_key_for_content(ctx.profile.id, content_hash);
        asset_keys_by_path.insert(repo_path.clone(), blob_key.clone());
        admitted_assets_by_path.insert(
          repo_path.clone(),
          AdmittedMarkdownAttachment {
            blob_key,
            mime_type: mime_type.clone(),
            file_size: bytes.len() as i64,
          },
        );
      }
      FileReconcileAction::DeleteFromMyoxus { repo_path, .. }
      | FileReconcileAction::DeleteFromGit { repo_path, .. } => {
        asset_keys_by_path.remove(repo_path);
        admitted_assets_by_path.remove(repo_path);
      }
      _ => {}
    }
  }
  let asset_paths = asset_keys_by_path
    .iter()
    .fold(HashMap::<String, String>::new(), |mut paths, (path, key)| {
      paths
        .entry(key.clone())
        .and_modify(|existing| {
          if path < existing {
            *existing = path.clone();
          }
        })
        .or_insert_with(|| path.clone());
      paths
    });
  let (conversion_failures, failed_doc_ids, projection_metrics, projection_capture) =
    match loader::project_myoxus_docs_with_effective_paths(
      &mut myoxus_docs,
      loader::ProjectDocsInput {
        external_ids: &load_result.reference_external_ids,
        captured: projection_capture,
        selected: &projection_ids,
        parallel_threshold: config.parallel_conversion_threshold,
        asset_paths: &asset_paths,
        effective_paths: &effective_link_paths,
        baseline_paths: Some(&baseline_projection_paths),
        git_only_moved_doc_ids: &baseline_coordinate_doc_ids,
      },
    )
    .await
    {
      Ok(result) => result,
      Err(error) => {
        persist_attempt_error(store, &mut ctx.run, &ctx.queue_job_id, &error, 0).await?;
        return Err(error);
      }
    };
  if conversion_failures > 0 {
    let error = SyncError::permanent(
      format!("{conversion_failures} document conversion(s) failed before Git mutation: {failed_doc_ids:?}"),
      profile_id,
      "document_projection",
    );
    persist_attempt_error(store, &mut ctx.run, &ctx.queue_job_id, &error, 0).await?;
    return Err(error);
  }

  let baseline_by_binding: HashMap<BindingId, &BaselineState> = baselines.iter().map(|(bid, bl)| (*bid, bl)).collect();
  let baseline_hash_by_doc: HashMap<Uuid, String> = bindings
    .iter()
    .filter_map(|b| {
      baseline_by_binding
        .get(&b.id)
        .map(|bl| (b.doc_id, bl.content_hash.clone()))
    })
    .collect();
  for doc in &mut myoxus_docs {
    if quarantined_doc_ids.contains(&doc.doc_id) {
      continue;
    }
    let unchanged_git_move_without_anchor_update =
      unchanged_git_only_moved_ids.contains(&doc.doc_id) && !anchor_mutated_doc_ids.contains(&doc.doc_id);
    if ((doc.markdown.is_none() && doc.content_hash.is_none()) || unchanged_git_move_without_anchor_update)
      && let Some(hash) = baseline_hash_by_doc.get(&doc.doc_id)
    {
      doc.content_hash = Some(hash.clone());
      trace!(doc_id = %doc.doc_id, "backfilled content_hash from baseline for unchanged doc");
    }
  }

  Ok(LoadedSyncState {
    ctx,
    load_result,
    myoxus_docs,
    bindings,
    file_bindings,
    previous_manifest,
    git_files,
    non_markdown_docs,
    observed_git_paths,
    all_worktree_paths,
    quarantined_git_paths,
    non_markdown_snapshots,
    quarantined_doc_ids,
    baselines,
    planned_paths,
    stored_folder_repo_dirs,
    effective_link_paths,
    projection_selection,
    projection_metrics,
    projection_capture,
    file_reconcile_result,
    asset_keys_by_path,
    admitted_assets_by_path,
    asset_paths,
  })
}

/// File reconcile phase: reconcile pre-scanned Git files with Myoxus bindings (read-only).
#[expect(
  clippy::too_many_arguments,
  reason = "reconcile_file_pipeline consumes single-pass scan results, supersession exclusions, MIME policy, and capture without re-walking disk"
)]
async fn reconcile_file_pipeline(
  services: &RunnerServices<'_>,
  ctx: &PreparedSyncContext,
  captured: &myoxus_application::markdown::PreparedMarkdownBatchExport,
  all_worktree_paths: &BTreeSet<String>,
  planned_paths: &HashMap<Uuid, String>,
  myoxus_file_bindings: &mut Vec<GitSyncFileBinding>,
  superseded_file_binding_ids: &HashSet<Uuid>,
  quarantined_git_paths: &HashSet<String>,
  file_items: Vec<loader::LoadedFileItem>,
  denied: usize,
  warned: usize,
  mime_config: &myoxus_application::mime_policy::MimePolicyConfig,
) -> FileReconcileResult {
  let profile = &ctx.profile;
  let direction = ctx.run.direction;
  let repo_dir = &ctx.repo_dir;
  let scope = &ctx.writer_scope;

  let git_object_paths: Vec<String> = file_items.iter().map(|item| item.repo_path.clone()).collect();

  // Exclude superseded legacy file bindings BEFORE admitting referenced assets
  // so newly admitted Markdown assets never treat a binding being tombstoned as
  // an active owner, then append any newly admitted bindings back into
  // `myoxus_file_bindings`.
  let mut effective_file_bindings: Vec<GitSyncFileBinding> = myoxus_file_bindings
    .iter()
    .filter(|binding| !superseded_file_binding_ids.contains(&binding.id))
    .cloned()
    .collect();
  if direction != SyncDirection::GitToMyoxus {
    let existing_len = effective_file_bindings.len();
    if let Err(message) = loader::admit_referenced_assets(
      services.pool,
      services.blob_storage,
      profile,
      captured,
      repo_dir,
      all_worktree_paths,
      planned_paths,
      &mut effective_file_bindings,
      mime_config,
      scope,
    )
    .await
    {
      return FileReconcileResult {
        actions: Vec::new(),
        denied,
        warned,
        git_object_paths,
        error: Some(SyncError::permanent(message, profile.id, "asset_preflight")),
      };
    }
    if effective_file_bindings.len() > existing_len {
      myoxus_file_bindings.extend(effective_file_bindings[existing_len..].iter().cloned());
    }
  }
  for binding in effective_file_bindings.iter().filter(|binding| !binding.tombstoned) {
    match scope.excludes(&binding.repo_path) {
      Ok(false) => {}
      Ok(true) | Err(_) => {
        return FileReconcileResult {
          actions: Vec::new(),
          denied,
          warned,
          git_object_paths,
          error: Some(SyncError::permanent(
            "Git-Sync asset enters a delegated repository scope",
            profile.id,
            "asset_preflight",
          )),
        };
      }
    }
  }

  if file_items.is_empty() && effective_file_bindings.is_empty() {
    trace!("no file objects on either side — file pipeline skipped");
    return FileReconcileResult {
      actions: Vec::new(),
      denied,
      warned,
      git_object_paths,
      error: None,
    };
  }

  let file_baselines = match services.store.get_file_baselines_by_profile(profile.id).await {
    Ok(b) => b,
    Err(e) => {
      warn!(error = %e, "failed to load file baselines — aborting file reconcile");
      return FileReconcileResult {
        actions: Vec::new(),
        denied,
        warned,
        git_object_paths,
        error: Some(SyncError::database(
          format!("load file baselines: {e}"),
          "file_reconcile",
        )),
      };
    }
  };

  info!(
    git_files = file_items.len(),
    myoxus_bindings = effective_file_bindings.len(),
    baselines = file_baselines.len(),
    denied,
    warned,
    "file pipeline: loaded states"
  );

  let mut git_files_map: HashMap<String, GitFileEntry> = file_items
    .into_iter()
    .map(|item| {
      (
        item.repo_path,
        GitFileEntry {
          content_hash: item.content_hash,
          bytes: item.bytes,
          mime_type: item.mime_result.effective_mime.clone(),
        },
      )
    })
    .collect();

  let file_actions = file_reconcile::reconcile_files_with_quarantine(
    &mut git_files_map,
    &effective_file_bindings,
    &file_baselines,
    direction,
    quarantined_git_paths,
  );

  let mut n_pull = 0usize;
  let mut n_push = 0usize;
  let mut n_del = 0usize;
  let mut n_conflict = 0usize;
  let mut n_no_change = 0usize;
  for action in &file_actions {
    match action {
      FileReconcileAction::PullToMyoxus { .. } => n_pull += 1,
      FileReconcileAction::PushToGit { .. } => n_push += 1,
      FileReconcileAction::DeleteFromGit { .. } | FileReconcileAction::DeleteFromMyoxus { .. } => n_del += 1,
      FileReconcileAction::Conflict { .. } => n_conflict += 1,
      FileReconcileAction::NoChange { .. } => n_no_change += 1,
    }
  }

  info!(
    pull = n_pull,
    push = n_push,
    delete = n_del,
    conflict = n_conflict,
    no_change = n_no_change,
    "file reconcile complete"
  );

  FileReconcileResult {
    actions: file_actions,
    denied,
    warned,
    git_object_paths,
    error: None,
  }
}
