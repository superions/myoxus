// SPDX-License-Identifier: AGPL-3.0-or-later
//! Stage 2e: final outbound path validation, post-run normalized path
//! computation, and derived overview/manifest publication planning reusing the
//! single-pass worktree inventory.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use uuid::Uuid;

use myoxus_application::git_sync::doc_reconcile_plan::{BaselinePathSeed, MyoxusDocState, SyncAction};
use myoxus_application::git_sync::export::{self, GitSyncManifest, PathPlanDocument};
use myoxus_application::git_sync::file_reconcile::FileReconcileAction;
use myoxus_application::git_sync::hierarchy;
use myoxus_application::git_sync::reconcile::ReconcileAction;
use myoxus_domain::git_sync::{GitSyncBinding, GitSyncFileBinding, GitSyncSourceFormat, SyncDirection};

use super::{LoadedSyncState, PreparedInboundMutations, PreparedSyncPlan};
use crate::git_sync_engine::runner::admission::PreparedSyncContext;
use crate::git_sync_engine::runner::{RunnerServices, persist_attempt_error};
use crate::git_sync_engine::{error::SyncError, executor, loader, partial};

/// Validates final outbound paths, computes post-run planned paths, and
/// prepares overview and manifest writes/deletes using the single-pass scan.
pub(super) async fn validate_final_paths_and_prepare_manifest(
  services: &RunnerServices<'_>,
  mut loaded: LoadedSyncState,
  partial_batch: partial::PartialBatch,
  baseline_path_seeds: Vec<BaselinePathSeed>,
  inbound: PreparedInboundMutations,
) -> Result<PreparedSyncPlan, SyncError> {
  let store = &services.store;
  let pool = services.pool;
  let config = services.config;
  let profile_id = loaded.ctx.profile.id;
  let doc_conflicts_found = inbound.doc_conflicts_found;

  let post_run_planned_paths = match compute_post_run_planned_paths(PostRunPathPlanInput {
    ctx: &loaded.ctx,
    myoxus_docs: &loaded.myoxus_docs,
    bindings: &loaded.bindings,
    git_files: &loaded.git_files,
    non_markdown_docs: &loaded.non_markdown_docs,
    observed_git_paths: &loaded.observed_git_paths,
    file_bindings: &loaded.file_bindings,
    file_actions: &loaded.file_reconcile_result.actions,
    doc_actions: &inbound.doc_actions,
    baseline_path_seeds: &baseline_path_seeds,
    prepared_myoxus_documents: &inbound.prepared_myoxus_documents,
    resolved_placements: &inbound.org_output.resolved_placements,
    merged_folder_repo_dirs: &inbound.merged_folder_repo_dirs,
  }) {
    Ok(paths) => paths,
    Err(message) => {
      let error = SyncError::permanent(message, profile_id, "post_run_path_plan");
      persist_attempt_error(
        store,
        &mut loaded.ctx.run,
        &loaded.ctx.queue_job_id,
        &error,
        doc_conflicts_found,
      )
      .await?;
      return Err(error);
    }
  };

  {
    let doc_map: HashMap<Uuid, &MyoxusDocState> = loaded.myoxus_docs.iter().map(|d| (d.doc_id, d)).collect();
    let binding_by_id: HashMap<Uuid, &GitSyncBinding> = loaded.bindings.iter().map(|b| (b.id, b)).collect();
    let mut final_doc_paths: HashMap<Uuid, String> = loaded
      .bindings
      .iter()
      .filter(|b| !b.tombstone)
      .map(|b| (b.doc_id, b.repo_path.clone()))
      .collect();
    for seed in &baseline_path_seeds {
      if let Some(binding) = binding_by_id.get(&seed.binding_id) {
        final_doc_paths.insert(binding.doc_id, seed.repo_path.clone());
      }
    }
    for action in &inbound.doc_actions {
      match action.action {
        ReconcileAction::DeleteInGit | ReconcileAction::DeleteInMyoxus => {
          final_doc_paths.remove(&action.doc_id);
        }
        ReconcileAction::CreateInGit | ReconcileAction::PushToGit => {
          if let Some(doc) = doc_map.get(&action.doc_id)
            && let Some(target) = executor::target_write_repo_path(action, doc, &binding_by_id)
          {
            final_doc_paths.insert(action.doc_id, target.to_string());
          }
        }
        ReconcileAction::CreateInMyoxus
        | ReconcileAction::PullToMyoxus
        | ReconcileAction::MoveInMyoxus
        | ReconcileAction::PullAndMoveInMyoxus => {
          if let Some(path) = &action.repo_path {
            final_doc_paths.insert(action.doc_id, path.clone());
          }
        }
        _ => {}
      }
    }
    let vacated_doc_ids: HashSet<Uuid> = loaded
      .bindings
      .iter()
      .filter(|b| !b.tombstone)
      .filter(|b| final_doc_paths.get(&b.doc_id).map(String::as_str) != Some(b.repo_path.as_str()))
      .map(|b| b.doc_id)
      .collect();
    let file_binding_id_by_path: HashMap<&str, Uuid> = loaded
      .file_bindings
      .iter()
      .filter(|fb| !fb.tombstoned)
      .map(|fb| (fb.repo_path.as_str(), fb.id))
      .collect();
    let mut vacated_file_ids: HashSet<Uuid> = loaded
      .file_reconcile_result
      .actions
      .iter()
      .filter_map(|fa| match fa {
        FileReconcileAction::DeleteFromGit { repo_path, .. }
        | FileReconcileAction::DeleteFromMyoxus { repo_path, .. } => {
          file_binding_id_by_path.get(repo_path.as_str()).copied()
        }
        _ => None,
      })
      .collect();
    for action in &inbound.doc_actions {
      if matches!(action.action, ReconcileAction::CreateInMyoxus)
        && let Some(superseded_id) = action.supersedes_file_binding_id
      {
        vacated_file_ids.insert(superseded_id);
      }
    }
    let path_reservations: Vec<(Uuid, String)> = final_doc_paths.into_iter().collect();
    if let Err(reservation_error) = store
      .validate_document_paths_available(profile_id, &path_reservations, &vacated_doc_ids, &vacated_file_ids)
      .await
    {
      let error = SyncError::permanent(
        format!("reserve outbound repository paths: {reservation_error}"),
        profile_id,
        "path_preflight",
      );
      persist_attempt_error(
        store,
        &mut loaded.ctx.run,
        &loaded.ctx.queue_job_id,
        &error,
        doc_conflicts_found,
      )
      .await?;
      return Err(error);
    }
  }

  let superseded_in_plan: HashSet<Uuid> = inbound
    .doc_actions
    .iter()
    .filter(|a| matches!(a.action, ReconcileAction::CreateInMyoxus))
    .filter_map(|a| a.supersedes_file_binding_id)
    .collect();
  let overview_file_bindings: Vec<GitSyncFileBinding> = loaded
    .file_bindings
    .iter()
    .filter(|fb| !superseded_in_plan.contains(&fb.id))
    .cloned()
    .collect();
  let projection_capture = loaded.projection_capture;
  let prepared_projection = async {
    let (documents, bodies) = executor::effective_manifest_documents(executor::EffectiveManifestInput {
      workspace_id: loaded.ctx.profile.workspace_id,
      docs: &loaded.myoxus_docs,
      actions: &inbound.doc_actions,
      baseline_path_seeds: &baseline_path_seeds,
      bindings: &loaded.bindings,
      git_files: &loaded.git_files,
      non_markdown_docs: &loaded.non_markdown_docs,
      quarantined_doc_ids: &loaded.quarantined_doc_ids,
      prepared: &inbound.prepared_myoxus_documents,
      resolved_placements: &inbound.org_output.resolved_placements,
      previous: loaded.previous_manifest.as_ref(),
    })?;
    let mut manifest = GitSyncManifest::new(
      loaded.ctx.profile.workspace_id,
      inbound.post_plan_organizer_snapshot.revision.clone(),
      inbound.post_run_organizer_folders.clone(),
      documents,
    );
    let mut writes = BTreeMap::new();
    let mut deletes = Vec::new();
    if loaded.ctx.run.direction != SyncDirection::GitToMyoxus {
      let service = config
        .overview_service
        .as_ref()
        .ok_or("native overview reader is unavailable")?;
      let observed = loader::extend_observed_with_previous_overviews(
        &loaded.ctx.repo_dir,
        &loaded.all_worktree_paths,
        loaded.previous_manifest.as_ref(),
        &loaded.ctx.writer_scope,
      )
      .await?;
      let prepared = executor::prepare_overview_publication(executor::OverviewPublicationInput {
        pool,
        profile: &loaded.ctx.profile,
        origin: &config.server_origin,
        service,
        snapshot: &inbound.post_plan_organizer_snapshot,
        manifest,
        bodies,
        prepared: &inbound.prepared_myoxus_documents,
        actions: &inbound.doc_actions,
        bindings: &loaded.bindings,
        file_actions: &loaded.file_reconcile_result.actions,
        file_bindings: &overview_file_bindings,
        observed,
        previous: loaded.previous_manifest.as_ref(),
        asset_paths: &loaded.asset_paths,
        capture: projection_capture,
        scope: &loaded.ctx.writer_scope,
      })
      .await?;
      manifest = prepared.manifest;
      writes = prepared.writes;
      deletes = prepared.deletes;
    }
    Ok::<_, String>((manifest, writes, deletes))
  }
  .await;
  let (prepared_manifest, overview_writes, overview_deletes) = match prepared_projection {
    Ok(prepared) => prepared,
    Err(message) => {
      let error = SyncError::permanent(message, profile_id, "overview_projection");
      persist_attempt_error(
        store,
        &mut loaded.ctx.run,
        &loaded.ctx.queue_job_id,
        &error,
        doc_conflicts_found,
      )
      .await?;
      return Err(error);
    }
  };

  let organizer_plan = (!inbound.org_output.plan.is_empty()).then_some(inbound.org_output.plan);

  Ok(PreparedSyncPlan {
    ctx: loaded.ctx,
    myoxus_docs: loaded.myoxus_docs,
    bindings: loaded.bindings,
    file_bindings: loaded.file_bindings,
    git_files: loaded.git_files,
    non_markdown_snapshots: loaded.non_markdown_snapshots,
    reference_external_ids: loaded.load_result.reference_external_ids,
    used_fresh_document_graph: loaded.projection_selection.used_fresh_document_graph,
    projection_metrics: loaded.projection_metrics,
    file_reconcile_result: loaded.file_reconcile_result,
    partial_batch,
    doc_actions: inbound.doc_actions,
    baseline_path_seeds,
    post_run_planned_paths,
    organizer_plan,
    folders_synced: inbound.folders_synced,
    failed_partial_doc_ids: inbound.failed_partial_doc_ids,
    failed_partial_action_keys: inbound.failed_partial_action_keys,
    prepared_myoxus_documents: inbound.prepared_myoxus_documents,
    docs_created: inbound.docs_created,
    docs_updated: inbound.docs_updated,
    docs_deleted: inbound.docs_deleted,
    doc_conflicts_found: inbound.doc_conflicts_found,
    prepared_manifest,
    overview_writes,
    overview_deletes,
  })
}

struct PostRunPathPlanInput<'a> {
  ctx: &'a PreparedSyncContext,
  myoxus_docs: &'a [MyoxusDocState],
  bindings: &'a [GitSyncBinding],
  git_files: &'a [(String, String)],
  non_markdown_docs: &'a [loader::LoadedGitDocument],
  observed_git_paths: &'a BTreeSet<String>,
  file_bindings: &'a [GitSyncFileBinding],
  file_actions: &'a [FileReconcileAction],
  doc_actions: &'a [SyncAction],
  baseline_path_seeds: &'a [BaselinePathSeed],
  prepared_myoxus_documents: &'a executor::PreparedMyoxusDocumentActions,
  resolved_placements: &'a HashMap<Uuid, hierarchy::ResolvedInboundPlacement>,
  merged_folder_repo_dirs: &'a HashMap<String, String>,
}

/// Compute the normalized Myoxus structural path for every surviving document
/// after this run's inbound/outbound Organizer and title mutations so persisted
/// `baseline_myoxus_path` matches Run 2's `plan_document_paths_with_folder_dirs`
/// identically.
fn compute_post_run_planned_paths(input: PostRunPathPlanInput<'_>) -> Result<HashMap<Uuid, String>, String> {
  let PostRunPathPlanInput {
    ctx,
    myoxus_docs,
    bindings,
    git_files,
    non_markdown_docs,
    observed_git_paths,
    file_bindings,
    file_actions,
    doc_actions,
    baseline_path_seeds,
    prepared_myoxus_documents,
    resolved_placements,
    merged_folder_repo_dirs,
  } = input;
  let deleted_doc_ids: HashSet<Uuid> = doc_actions
    .iter()
    .filter(|a| matches!(a.action, ReconcileAction::DeleteInMyoxus | ReconcileAction::DeleteInGit))
    .map(|a| a.doc_id)
    .collect();
  let binding_by_doc: HashMap<Uuid, &GitSyncBinding> = bindings
    .iter()
    .filter(|b| !b.tombstone)
    .map(|b| (b.doc_id, b))
    .collect();
  let binding_by_id: HashMap<Uuid, &GitSyncBinding> = bindings.iter().map(|b| (b.id, b)).collect();
  let seed_path_by_doc: HashMap<Uuid, &str> = baseline_path_seeds
    .iter()
    .filter_map(|seed| {
      binding_by_id
        .get(&seed.binding_id)
        .map(|binding| (binding.doc_id, seed.repo_path.as_str()))
    })
    .collect();
  let action_by_doc: HashMap<Uuid, &SyncAction> = doc_actions.iter().map(|a| (a.doc_id, a)).collect();
  let upsert_by_doc: HashMap<Uuid, &myoxus_application::git_sync::finalization::PreparedDocumentUpsert> =
    prepared_myoxus_documents
      .upserts
      .iter()
      .map(|u| (u.doc_id, u))
      .collect();
  let superseded_file_ids: HashSet<Uuid> = doc_actions
    .iter()
    .filter(|a| matches!(a.action, ReconcileAction::CreateInMyoxus))
    .filter_map(|a| a.supersedes_file_binding_id)
    .collect();

  let mut occupied = BTreeMap::new();
  for fb in file_bindings
    .iter()
    .filter(|fb| !fb.tombstoned && !superseded_file_ids.contains(&fb.id))
  {
    occupied.insert(fb.repo_path.clone(), format!("file:{}", fb.id));
  }
  for fa in file_actions {
    match fa {
      FileReconcileAction::DeleteFromGit { repo_path, .. }
      | FileReconcileAction::DeleteFromMyoxus { repo_path, .. } => {
        occupied.remove(repo_path);
      }
      FileReconcileAction::PushToGit { repo_path, .. } | FileReconcileAction::PullToMyoxus { repo_path, .. } => {
        occupied
          .entry(repo_path.clone())
          .or_insert_with(|| "file-action".to_string());
      }
      _ => {}
    }
  }
  for repo_path in &ctx.excluded_repo_paths {
    occupied
      .entry(repo_path.clone())
      .or_insert_with(|| "cutover-excluded-binding".to_string());
  }
  // Retain surviving unbound Git documents in `occupied` (matching
  // pre-run `occupied_paths`) so duplicate-title collision suffixes never drift
  // between `planned_paths` and persisted `baseline_myoxus_path`.
  let mut claimed_git_doc_paths: HashSet<&str> = bindings
    .iter()
    .filter(|b| !b.tombstone && !deleted_doc_ids.contains(&b.doc_id))
    .map(|b| b.repo_path.as_str())
    .collect();
  for seed in baseline_path_seeds {
    claimed_git_doc_paths.insert(seed.repo_path.as_str());
  }
  for action in doc_actions {
    match action.action {
      ReconcileAction::CreateInMyoxus
      | ReconcileAction::PullToMyoxus
      | ReconcileAction::MoveInMyoxus
      | ReconcileAction::PullAndMoveInMyoxus
      | ReconcileAction::PushToGit
      | ReconcileAction::CreateInGit
      | ReconcileAction::DeleteInGit
      | ReconcileAction::DeleteInMyoxus => {
        if let Some(path) = action.repo_path.as_deref() {
          claimed_git_doc_paths.insert(path);
        }
        if let Some(path) = action.git_repo_path.as_deref() {
          claimed_git_doc_paths.insert(path);
        }
      }
      _ => {}
    }
  }
  for (repo_path, _) in git_files {
    if !claimed_git_doc_paths.contains(repo_path.as_str()) {
      occupied
        .entry(repo_path.clone())
        .or_insert_with(|| "unbound-git-document".to_string());
    }
  }
  let mut deleted_git_paths: HashSet<&str> = HashSet::new();
  for action in doc_actions {
    if matches!(action.action, ReconcileAction::DeleteInGit)
      && let Some(binding) = binding_by_id.get(&action.binding_id)
    {
      deleted_git_paths.insert(binding.repo_path.as_str());
    }
    if matches!(action.action, ReconcileAction::PushToGit)
      && action.myoxus_moved
      && let Some(binding) = binding_by_id.get(&action.binding_id)
    {
      deleted_git_paths.insert(binding.repo_path.as_str());
    }
  }
  for fa in file_actions {
    if let FileReconcileAction::DeleteFromGit { repo_path, .. } = fa {
      deleted_git_paths.insert(repo_path.as_str());
    }
  }
  for doc in non_markdown_docs {
    if !claimed_git_doc_paths.contains(doc.repo_path.as_str()) {
      occupied
        .entry(doc.repo_path.clone())
        .or_insert_with(|| "unbound-git-document".to_string());
    }
  }
  for repo_path in observed_git_paths {
    if !claimed_git_doc_paths.contains(repo_path.as_str()) && !deleted_git_paths.contains(repo_path.as_str()) {
      occupied
        .entry(repo_path.clone())
        .or_insert_with(|| "observed-git-path".to_string());
    }
  }

  let mut seen_docs = HashSet::new();
  let mut inputs = Vec::with_capacity(myoxus_docs.len() + prepared_myoxus_documents.upserts.len());
  for doc in myoxus_docs {
    if deleted_doc_ids.contains(&doc.doc_id) {
      continue;
    }
    seen_docs.insert(doc.doc_id);
    let (folder_ids, folder_names) = if let Some(resolved) = resolved_placements.get(&doc.doc_id) {
      (resolved.folder_ids.clone(), resolved.folder_names.clone())
    } else {
      (doc.organizer_folder_ids.clone(), doc.folder_path.clone())
    };
    let title = upsert_by_doc
      .get(&doc.doc_id)
      .map(|u| u.title.clone())
      .unwrap_or_else(|| doc.title.clone());
    let existing_repo_path = action_by_doc
      .get(&doc.doc_id)
      .and_then(|action| match action.action {
        ReconcileAction::MoveInMyoxus | ReconcileAction::PullAndMoveInMyoxus | ReconcileAction::PullToMyoxus => {
          action.repo_path.clone()
        }
        ReconcileAction::PushToGit | ReconcileAction::CreateInGit if action.myoxus_moved => {
          doc.planned_repo_path.clone()
        }
        ReconcileAction::PushToGit => action.repo_path.clone(),
        _ => None,
      })
      .or_else(|| seed_path_by_doc.get(&doc.doc_id).map(|p| (*p).to_string()))
      .or_else(|| binding_by_doc.get(&doc.doc_id).map(|b| b.repo_path.clone()))
      .or_else(|| doc.planned_repo_path.clone());
    let source_format = binding_by_doc
      .get(&doc.doc_id)
      .map(|b| b.source_format)
      .or_else(|| action_by_doc.get(&doc.doc_id).map(|a| a.source_format))
      .unwrap_or(GitSyncSourceFormat::Markdown);
    inputs.push(PathPlanDocument {
      doc_id: doc.doc_id,
      title,
      folder_ids,
      folder_names,
      existing_repo_path,
      source_format,
    });
  }
  for upsert in &prepared_myoxus_documents.upserts {
    if seen_docs.contains(&upsert.doc_id) || deleted_doc_ids.contains(&upsert.doc_id) {
      continue;
    }
    seen_docs.insert(upsert.doc_id);
    let (folder_ids, folder_names) = if let Some(resolved) = resolved_placements.get(&upsert.doc_id) {
      (resolved.folder_ids.clone(), resolved.folder_names.clone())
    } else {
      (upsert.organizer_folder_ids.clone(), Vec::new())
    };
    let action_opt = action_by_doc.get(&upsert.doc_id).copied();
    let existing_repo_path = action_opt.and_then(|action| action.repo_path.clone());
    let source_format = action_opt
      .map(|action| action.source_format)
      .unwrap_or(GitSyncSourceFormat::Markdown);
    inputs.push(PathPlanDocument {
      doc_id: upsert.doc_id,
      title: upsert.title.clone(),
      folder_ids,
      folder_names,
      existing_repo_path,
      source_format,
    });
  }

  let mut planned =
    export::plan_document_paths_with_folder_dirs(&ctx.profile.root_path, &inputs, merged_folder_repo_dirs, &occupied)
      .map_err(|error| error.to_string())?;
  let mut paths = export::paths_by_document(&planned);
  // Mirror pre-run divergent-binding reservation so persisted
  // `baseline_myoxus_path` matches the next run's `planned_repo_path`.
  let mut reserved_divergent = false;
  for item in &inputs {
    if let Some(existing) = &item.existing_repo_path
      && paths.get(&item.doc_id).map(String::as_str) != Some(existing.as_str())
    {
      occupied.entry(existing.clone()).or_insert_with(|| {
        reserved_divergent = true;
        format!("bound-doc:{}", item.doc_id)
      });
    }
  }
  if reserved_divergent {
    planned =
      export::plan_document_paths_with_folder_dirs(&ctx.profile.root_path, &inputs, merged_folder_repo_dirs, &occupied)
        .map_err(|error| error.to_string())?;
    paths = export::paths_by_document(&planned);
  }
  Ok(paths)
}
