// SPDX-License-Identifier: AGPL-3.0-or-later
//! Stage 2d: 3-way document reconciliation, pre-partial cutover and
//! scan-quarantine filtering, partial-sync batching, inbound Organizer
//! placement (including stage-boundary ambiguity quarantine), and inbound
//! document preparation.

use std::collections::{HashMap, HashSet};

use tracing::{info, warn};
use uuid::Uuid;

use myoxus_application::git_sync::doc_reconcile_plan::{self, MyoxusDocState, SyncAction};
use myoxus_application::git_sync::file_reconcile::FileReconcileAction;
use myoxus_application::git_sync::hierarchy::{
  self, InboundOrganizerDocument, InboundOrganizerPlanInput, PreparedOrganizerPlan,
};
use myoxus_application::git_sync::projection;
use myoxus_application::git_sync::reconcile::ReconcileAction;
use myoxus_domain::git_sync::{GitSyncBinding, SyncDirection};

use super::{FileReconcileResult, LoadedSyncState, PlannedDocBatch, PreparedInboundMutations};
use crate::git_sync_engine::runner::{RunnerServices, persist_attempt_error};
use crate::git_sync_engine::{authz::DocumentAuthorizationGate, error::SyncError, executor, loader, partial};

/// Runs 3-way document reconciliation, applies excluded-binding cutover and
/// scan-quarantine filtering, and claims the bounded partial-sync batch.
pub(super) async fn plan_documents_and_partial_batch(
  services: &RunnerServices<'_>,
  loaded: &mut LoadedSyncState,
) -> Result<PlannedDocBatch, SyncError> {
  let store = &services.store;
  let config = services.config;
  let profile_id = loaded.ctx.profile.id;
  let run_id = loaded.ctx.run.id;

  let git_binary_docs: Vec<doc_reconcile_plan::GitBinaryDocInput> = loaded
    .non_markdown_docs
    .iter()
    .map(|doc| doc_reconcile_plan::GitBinaryDocInput {
      repo_path: doc.repo_path.clone(),
      source_format: doc.source_format,
      content_hash: doc.content_hash.clone(),
      supersedes_file_binding_id: doc.supersedes_file_binding_id,
    })
    .collect();
  let mut sync_result = doc_reconcile_plan::plan_doc_sync_full(
    &loaded.ctx.profile,
    loaded.ctx.run.direction,
    &loaded.myoxus_docs,
    &loaded.load_result.all_workspace_doc_ids,
    &loaded.bindings,
    &loaded.baselines,
    &loaded.git_files,
    &git_binary_docs,
  );
  doc_reconcile_plan::apply_excluded_binding_cutover(
    &mut sync_result.actions,
    loaded.ctx.run.direction,
    &loaded.ctx.excluded_binding_ids,
    &loaded.ctx.excluded_doc_ids,
    &loaded.ctx.excluded_repo_paths,
  );
  // Filter scan- and hash-quarantined documents BEFORE partial batching so
  // quarantined items are never persisted into pending partial sessions only
  // to be skipped afterward.
  for action in &mut sync_result.actions {
    if loaded.quarantined_doc_ids.contains(&action.doc_id) {
      action.action = ReconcileAction::SkippedByPolicy;
      action.supersedes_file_binding_id = None;
    }
  }

  let partial_batch = match partial::prepare_partial_batch(
    store,
    partial::PartialBatchRequest {
      profile_id,
      direction: loaded.ctx.run.direction,
      run_id,
      max_items: config.max_docs_per_sync,
      workspace_watermark: loaded.load_result.workspace_watermark,
      git_commit_oid: Some(loaded.ctx.source_remote_oid.clone()),
      planned_actions: &sync_result.actions,
    },
  )
  .await
  {
    Ok(batch) => batch,
    Err(error) => {
      persist_attempt_error(store, &mut loaded.ctx.run, &loaded.ctx.queue_job_id, &error, 0).await?;
      return Err(error);
    }
  };
  let mut doc_actions = partial::filter_doc_actions_for_partial(&sync_result.actions, &partial_batch);
  // Pre-existing open partial-session items that became quarantined mid-session
  // (either bound doc IDs or unbound Git repo paths) must finalize as `Failed`,
  // not `Completed`.
  let failed_partial_doc_ids: Vec<Uuid> = partial_batch
    .selected_items
    .iter()
    .filter_map(|item| item.doc_id)
    .filter(|doc_id| loaded.quarantined_doc_ids.contains(doc_id))
    .collect();
  let failed_partial_action_keys: Vec<partial::PartialActionKey> = partial_batch
    .selected_items
    .iter()
    .filter(|item| {
      item
        .repo_path
        .as_deref()
        .is_some_and(|path| loaded.quarantined_git_paths.contains(path))
    })
    .map(partial::PartialActionKey::from_item)
    .collect();
  for action in &mut doc_actions {
    if matches!(
      action.action,
      ReconcileAction::CreateInMyoxus | ReconcileAction::PullToMyoxus | ReconcileAction::PullAndMoveInMyoxus
    ) && action.doc_id.is_nil()
    {
      action.doc_id = Uuid::new_v4();
    }
  }

  Ok(PlannedDocBatch {
    baseline_path_seeds: sync_result.baseline_path_seeds,
    partial_batch,
    doc_actions,
    failed_partial_doc_ids,
    failed_partial_action_keys,
  })
}

/// Plans inbound Organizer folder mutations (quarantining ambiguous sibling
/// folder matches at the stage boundary) and prepares inbound Myoxus snapshots.
pub(super) async fn prepare_inbound_organizer_and_documents(
  services: &RunnerServices<'_>,
  loaded: &mut LoadedSyncState,
  mut doc_actions: Vec<SyncAction>,
  partial_has_more: bool,
  mut failed_partial_doc_ids: Vec<Uuid>,
  mut failed_partial_action_keys: Vec<partial::PartialActionKey>,
) -> Result<PreparedInboundMutations, SyncError> {
  let store = &services.store;
  let pool = services.pool;
  let config = services.config;
  let profile_id = loaded.ctx.profile.id;

  let non_empty_overview_folder_ids = if loaded.ctx.run.direction == SyncDirection::MyoxusToGit {
    HashSet::new()
  } else {
    match store
      .list_non_empty_overview_folder_ids(loaded.ctx.profile.workspace_id)
      .await
    {
      Ok(ids) => ids,
      Err(store_error) => {
        let error = SyncError::database(
          format!("load folder overview introductions: {store_error}"),
          "organizer_plan",
        );
        persist_attempt_error(store, &mut loaded.ctx.run, &loaded.ctx.queue_job_id, &error, 0).await?;
        return Err(error);
      }
    }
  };
  let build_organizer_output = |loaded: &LoadedSyncState, actions_slice: &[SyncAction]| {
    if loaded.ctx.run.direction == SyncDirection::MyoxusToGit {
      hierarchy::InboundOrganizerPlanOutput {
        plan: PreparedOrganizerPlan {
          expected_organizer_revision: loaded.load_result.organizer_snapshot.revision.clone(),
          ..PreparedOrganizerPlan::default()
        },
        resolved_placements: HashMap::new(),
        ambiguous_documents: Vec::new(),
        diagnostics: Vec::new(),
      }
    } else {
      let inbound_organizer_docs: Vec<InboundOrganizerDocument> = actions_slice
        .iter()
        .filter(|action| {
          matches!(
            action.action,
            ReconcileAction::CreateInMyoxus
              | ReconcileAction::MoveInMyoxus
              | ReconcileAction::PullAndMoveInMyoxus
              | ReconcileAction::DeleteInMyoxus
          )
        })
        .map(|action| InboundOrganizerDocument {
          doc_id: action.doc_id,
          binding_id: action.binding_id,
          external_id: loaded
            .load_result
            .reference_external_ids
            .get(&action.doc_id)
            .cloned()
            .unwrap_or_else(|| action.doc_id.to_string()),
          action: action.action.clone(),
          repo_path: action.repo_path.clone(),
        })
        .collect();
      let surviving_git_paths = collect_surviving_git_paths(
        &loaded.git_files,
        &loaded.non_markdown_docs,
        &loaded.quarantined_git_paths,
        actions_slice,
        &loaded.myoxus_docs,
        &loaded.bindings,
        &loaded.file_reconcile_result,
      );
      hierarchy::plan_inbound_organizer_mutations(&InboundOrganizerPlanInput {
        workspace_id: loaded.ctx.profile.workspace_id,
        root_path: &loaded.ctx.profile.root_path,
        organizer_snapshot: &loaded.load_result.organizer_snapshot,
        previous_manifest: loaded.previous_manifest.as_ref(),
        documents: &inbound_organizer_docs,
        surviving_git_paths: &surviving_git_paths,
        non_empty_overview_folder_ids: &non_empty_overview_folder_ids,
        writer_scope: &loaded.ctx.writer_scope,
        partial_has_more,
      })
    }
  };
  let mut org_output = build_organizer_output(loaded, &doc_actions);
  if !org_output.diagnostics.is_empty() {
    myoxus_application::git_sync::format_codec::extend_bounded_diagnostics(
      &mut loaded.ctx.run.file_diagnostics,
      org_output.diagnostics.clone(),
    );
  }
  // Stage-boundary Organizer ambiguity quarantine: `plan_inbound_organizer_mutations`
  // requires `partial_has_more` (known only after partial batching) so ambiguous
  // sibling folder matches are quarantined cleanly at this stage boundary and
  // recorded as failed partial items so they do not stall sibling sync.
  if !org_output.ambiguous_documents.is_empty() {
    let ambiguous_ids: HashSet<Uuid> = org_output.ambiguous_documents.iter().map(|f| f.doc_id).collect();
    for failure in &org_output.ambiguous_documents {
      warn!(
        profile_id = %profile_id,
        doc_id = %failure.doc_id,
        repo_path = %failure.repo_path,
        segment = %failure.segment,
        candidates = ?failure.candidate_folder_ids,
        "git-sync: ambiguous sibling Organizer folder — skipping inbound document placement"
      );
      failed_partial_doc_ids.push(failure.doc_id);
    }
    for action in &mut doc_actions {
      if ambiguous_ids.contains(&action.doc_id) {
        if let Some(key) = partial::action_key(action) {
          failed_partial_action_keys.push(key);
        }
        action.action = ReconcileAction::SkippedByPolicy;
        action.supersedes_file_binding_id = None;
      }
    }
  }

  let pre_prepare_actions = doc_actions.clone();
  let prepared_myoxus_documents = match executor::prepare_myoxus_document_actions_with_placements(
    pool,
    executor::PrepareMyoxusDocumentsInput {
      actions: &doc_actions,
      git_files: &loaded.git_files,
      non_markdown_docs: &loaded.non_markdown_docs,
      blob_storage: Some(services.blob_storage),
      profile: &loaded.ctx.profile,
      server_origin: &config.server_origin,
      authorized_documents: &loaded.load_result.reference_documents,
      external_ids_by_doc: &loaded.load_result.reference_external_ids,
      bindings: &loaded.bindings,
      planned_paths: &loaded.planned_paths,
      effective_export_paths: &loaded.effective_link_paths,
      asset_keys_by_path: &loaded.asset_keys_by_path,
      admitted_assets_by_path: &loaded.admitted_assets_by_path,
      resolved_placements: &org_output.resolved_placements,
    },
  )
  .await
  {
    Ok(prepared) => prepared,
    Err(message) => {
      let error = SyncError::permanent(message, profile_id, "prepare_myoxus_documents");
      persist_attempt_error(store, &mut loaded.ctx.run, &loaded.ctx.queue_job_id, &error, 0).await?;
      return Err(error);
    }
  };
  if !prepared_myoxus_documents.diagnostics.is_empty() {
    myoxus_application::git_sync::format_codec::extend_bounded_diagnostics(
      &mut loaded.ctx.run.file_diagnostics,
      prepared_myoxus_documents.diagnostics.clone(),
    );
  }
  let doc_actions = prepared_myoxus_documents.actions.clone();
  if !prepared_myoxus_documents.quarantined_doc_ids.is_empty() {
    let quarantined_set: HashSet<Uuid> = prepared_myoxus_documents.quarantined_doc_ids.iter().copied().collect();
    for action in &pre_prepare_actions {
      if quarantined_set.contains(&action.doc_id) {
        failed_partial_doc_ids.push(action.doc_id);
        if let Some(key) = partial::action_key(action) {
          failed_partial_action_keys.push(key);
        }
      }
    }
    org_output = build_organizer_output(loaded, &doc_actions);
  }

  let org_delta = match myoxus_application::organizer::project_git_sync_organizer_plan(
    &loaded.load_result.organizer_payload,
    loaded.ctx.profile.workspace_id,
    &org_output.plan,
  ) {
    Ok(delta) => delta,
    Err(error) => {
      let error = SyncError::permanent(
        format!("project inbound Organizer delta: {error}"),
        profile_id,
        "organizer_plan",
      );
      persist_attempt_error(store, &mut loaded.ctx.run, &loaded.ctx.queue_job_id, &error, 0).await?;
      return Err(error);
    }
  };
  let post_plan_organizer_snapshot = org_delta.snapshot;
  let folders_synced = org_delta.folders_synced;

  let mut merged_folder_repo_dirs = loaded.stored_folder_repo_dirs.clone();
  for delete in &org_output.plan.folder_deletes {
    merged_folder_repo_dirs.remove(&delete.folder_id);
  }
  for (folder_id, repo_dir) in &org_output.plan.folder_repo_dirs {
    merged_folder_repo_dirs.insert(folder_id.clone(), repo_dir.clone());
  }
  let mut post_run_ids_by_ext: HashMap<String, Uuid> = loaded
    .load_result
    .reference_external_ids
    .iter()
    .map(|(id, ext)| (ext.clone(), *id))
    .collect();
  for action in &doc_actions {
    if matches!(action.action, ReconcileAction::CreateInMyoxus) {
      post_run_ids_by_ext
        .entry(action.doc_id.to_string())
        .or_insert(action.doc_id);
    }
  }
  let mut post_run_organizer_folders =
    projection::project_organizer(&post_plan_organizer_snapshot, &post_run_ids_by_ext).folders;
  hierarchy::populate_manifest_folder_repo_dirs(&mut post_run_organizer_folders, &merged_folder_repo_dirs);
  let (docs_created, docs_updated, docs_deleted, doc_conflicts_found) = partial::count_selected_actions(&doc_actions);
  info!(
    actions = doc_actions.len(),
    partial = partial_has_more,
    created = docs_created,
    updated = docs_updated,
    deleted = docs_deleted,
    conflicts = doc_conflicts_found,
    folders_synced,
    "reconcile complete"
  );

  let authz = DocumentAuthorizationGate::new(store);
  if let Err(error) = authz
    .authorize_projection_documents(
      loaded.ctx.profile.workspace_id,
      loaded.ctx.profile.owner_id,
      &loaded.load_result.reference_external_ids.keys().copied().collect(),
    )
    .await
  {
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
  if let Err(error) = authz
    .authorize_document_mutations(
      &loaded.ctx.profile,
      &prepared_myoxus_documents.upserts,
      &prepared_myoxus_documents.deletes,
    )
    .await
  {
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

  Ok(PreparedInboundMutations {
    doc_actions,
    failed_partial_doc_ids,
    failed_partial_action_keys,
    prepared_myoxus_documents,
    org_output,
    post_plan_organizer_snapshot,
    post_run_organizer_folders,
    merged_folder_repo_dirs,
    folders_synced,
    docs_created,
    docs_updated,
    docs_deleted,
    doc_conflicts_found,
  })
}

/// Collect all Git repository paths (documents + non-Markdown objects) that will
/// exist beneath `root_path` after this run's actions execute, so empty-folder
/// pruning only removes directories truly absent from the repository.
fn collect_surviving_git_paths(
  git_files: &[(String, String)],
  non_markdown_docs: &[loader::LoadedGitDocument],
  quarantined_git_paths: &HashSet<String>,
  doc_actions: &[SyncAction],
  myoxus_docs: &[MyoxusDocState],
  bindings: &[GitSyncBinding],
  file_reconcile_result: &FileReconcileResult,
) -> Vec<String> {
  let doc_map: HashMap<Uuid, &MyoxusDocState> = myoxus_docs.iter().map(|d| (d.doc_id, d)).collect();
  let binding_map: HashMap<Uuid, &GitSyncBinding> = bindings.iter().map(|b| (b.id, b)).collect();
  let mut paths: HashSet<String> = git_files.iter().map(|(path, _)| path.clone()).collect();
  paths.extend(non_markdown_docs.iter().map(|doc| doc.repo_path.clone()));
  paths.extend(quarantined_git_paths.iter().cloned());
  paths.extend(file_reconcile_result.git_object_paths.iter().cloned());

  for action in doc_actions {
    match action.action {
      ReconcileAction::DeleteInGit => {
        if let Some(binding) = binding_map.get(&action.binding_id) {
          paths.remove(&binding.repo_path);
        }
      }
      ReconcileAction::CreateInGit => {
        if let Some(doc) = doc_map.get(&action.doc_id)
          && let Some(target) = executor::target_write_repo_path(action, doc, &binding_map)
        {
          paths.insert(target.to_string());
        }
      }
      ReconcileAction::PushToGit => {
        if let Some(doc) = doc_map.get(&action.doc_id)
          && let Some(target) = executor::target_write_repo_path(action, doc, &binding_map)
        {
          if action.myoxus_moved
            && let Some(binding) = binding_map.get(&action.binding_id)
            && binding.repo_path != target
          {
            paths.remove(&binding.repo_path);
          }
          paths.insert(target.to_string());
        }
      }
      _ => {}
    }
  }
  for file_action in &file_reconcile_result.actions {
    match file_action {
      FileReconcileAction::DeleteFromGit { repo_path, .. } => {
        paths.remove(repo_path);
      }
      FileReconcileAction::PushToGit { repo_path, .. } => {
        paths.insert(repo_path.clone());
      }
      _ => {}
    }
  }
  paths.into_iter().collect()
}
