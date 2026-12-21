// SPDX-License-Identifier: AGPL-3.0-or-later
//! Stage 3 (Execution): apply Git working-tree writes/deletes, stage durable
//! inbound blob promotions, assemble and validate `GitSyncRunFinalizationDraft`,
//! and re-verify live document authorization before remote movement.

use std::collections::HashSet;

use tracing::{info, warn};

use myoxus_application::git_sync::doc_reconcile_plan::SyncAction;
use myoxus_application::git_sync::file_reconcile::FileReconcileAction;
use myoxus_application::git_sync::finalization::GitSyncRunFinalizationDraft;
use myoxus_domain::git_sync::SyncDirection;

use super::super::{authz::DocumentAuthorizationGate, codecs, error::SyncError, executor, loader, partial, persist};
use super::admission::PreparedSyncContext;
use super::planning::PreparedSyncPlan;
use super::{FileRunCounters, RunnerServices, persist_attempt_error};

/// Typed stage handoff produced by [`execute_sync_plan`] for Stage 4
/// (`commit_stage`).
pub(super) struct ExecutedSyncWork {
  pub ctx: PreparedSyncContext,
  pub doc_actions: Vec<SyncAction>,
  pub partial_batch: partial::PartialBatch,
  pub docs_created: i32,
  pub docs_updated: i32,
  pub docs_deleted: i32,
  pub doc_conflicts_found: i32,
  pub git_ok: i32,
  pub git_fail: i32,
  pub git_changed: bool,
  pub files_pushed: u32,
  pub files_pulled: u32,
  pub new_binding_count: i32,
  pub tombstoned: i32,
  pub version_links_created: usize,
  pub file_counters: FileRunCounters,
  pub file_git_exec_result: executor::FileExecutionResult,
  pub file_myoxus_exec_result: executor::FileExecutionResult,
  /// All durably promoted workspace blobs for this run (both FilePipeline and
  /// Office/BinaryDocument embedded assets) sharing one rollback & cleanup saga.
  pub all_promoted_blobs: Vec<executor::PulledFile>,
  pub projection_metrics: loader::ProjectionMetrics,
  pub used_fresh_document_graph: bool,
  pub finalization_draft: GitSyncRunFinalizationDraft,
}

/// Stage 3: apply outbound Git working-tree writes/deletes, stage inbound blob
/// promotions under the durable saga ledger, assemble and validate the
/// pre-commit [`GitSyncRunFinalizationDraft`], and re-verify live document
/// read/write authorization via `DocumentAuthorizationGate` before pushing.
pub(super) async fn execute_sync_plan(
  services: &RunnerServices<'_>,
  plan: PreparedSyncPlan,
) -> Result<ExecutedSyncWork, SyncError> {
  let PreparedSyncPlan {
    mut ctx,
    myoxus_docs,
    bindings,
    file_bindings,
    git_files,
    non_markdown_snapshots,
    reference_external_ids,
    used_fresh_document_graph,
    projection_metrics,
    file_reconcile_result,
    partial_batch,
    doc_actions,
    baseline_path_seeds,
    post_run_planned_paths,
    organizer_plan,
    folders_synced,
    failed_partial_doc_ids,
    failed_partial_action_keys,
    prepared_myoxus_documents,
    docs_created,
    docs_updated,
    docs_deleted,
    doc_conflicts_found,
    mut prepared_manifest,
    overview_writes,
    overview_deletes,
  } = plan;

  let store = &services.store;
  let git_repo = services.git_repo;
  let blob_storage = services.blob_storage;
  let profile_id = ctx.profile.id;
  let run_id = ctx.run.id;

  let mut overview_changed = false;
  // Retire old derived bytes first so no later cleanup can delete an ordinary
  // owner that reclaimed a previous README path.
  for path in overview_deletes {
    if let Err(cause) = git_repo.delete_file(&path).await {
      let error = SyncError::from_git_error(cause, "retire overview output", "overview_projection");
      persist_attempt_error(store, &mut ctx.run, &ctx.queue_job_id, &error, doc_conflicts_found).await?;
      return Err(error);
    }
    overview_changed = true;
  }

  // Execute doc git-side actions (write/delete Markdown, Office, and binary documents).
  let encode_ctx = codecs::OutboundEncodeContext {
    pool: services.pool,
    blob_storage,
    non_markdown_snapshots: &non_markdown_snapshots,
  };
  let git_batch = executor::execute_git_actions(
    git_repo,
    &encode_ctx,
    &doc_actions,
    &myoxus_docs,
    &ctx.profile,
    &bindings,
  )
  .await;
  let git_ok = git_batch.successes;
  let git_fail = git_batch.failures;
  if !git_batch.failed_doc_ids.is_empty() {
    warn!(failed_docs = ?git_batch.failed_doc_ids, "git-side partial failures");
  }

  let file_git_exec_result = executor::execute_file_git_actions(
    &file_reconcile_result.actions,
    git_repo,
    blob_storage,
    ctx.profile.workspace_id,
    ctx.profile.id,
  )
  .await;

  if !file_git_exec_result.errors.is_empty() {
    warn!(
      profile_id = %ctx.profile.id,
      workspace_id = %ctx.profile.workspace_id,
      error_count = file_git_exec_result.errors.len(),
      "git-sync: pre-commit file git execution had per-file errors"
    );
    for fe in &file_git_exec_result.errors {
      warn!(
        profile_id = %ctx.profile.id,
        file_path = %fe.repo_path,
        action = %fe.action,
        error = %fe.message,
        "git-sync: pre-commit file git execution error"
      );
    }
  }

  info!(
    profile_id = %ctx.profile.id,
    pushed = file_git_exec_result.pushed.len(),
    deleted_git = file_git_exec_result.deleted_git.len(),
    errors = file_git_exec_result.errors.len(),
    git_changed = file_git_exec_result.git_changed,
    "git-sync: pre-commit file git execution complete"
  );
  if git_batch.failures > 0 || !file_git_exec_result.errors.is_empty() {
    let error = SyncError::permanent(
      format!(
        "pre-push execution failed (document errors: {}, file errors: {}); no remote update attempted",
        git_batch.failures,
        file_git_exec_result.errors.len()
      ),
      profile_id,
      "pre_push_execution",
    );
    persist_attempt_error(store, &mut ctx.run, &ctx.queue_job_id, &error, doc_conflicts_found).await?;
    return Err(error);
  }

  for (path, bytes) in overview_writes {
    match git_repo.read_file(&path).await {
      Ok(existing) if existing == bytes => continue,
      Ok(_) | Err(myoxus_application::git_sync::backend::GitError::NotFound(_)) => {}
      Err(cause) => {
        let error = SyncError::from_git_error(cause, "read overview output", "overview_projection");
        persist_attempt_error(store, &mut ctx.run, &ctx.queue_job_id, &error, doc_conflicts_found).await?;
        return Err(error);
      }
    }
    if let Err(cause) = git_repo.write_file(&path, &bytes).await {
      let error = SyncError::from_git_error(cause, "write overview output", "overview_projection");
      persist_attempt_error(store, &mut ctx.run, &ctx.queue_job_id, &error, doc_conflicts_found).await?;
      return Err(error);
    }
    overview_changed = true;
  }

  // Stamp exact written Git-side hashes (`M_G`) onto manifest documents for
  // outbound Office/Binary writes so the manifest matches the next run's
  // working-tree scan byte-for-byte with zero follow-up commits.
  for document in &mut prepared_manifest.documents {
    if let Some(git_hash) = git_batch.written_git_hashes.get(&document.doc_id) {
      document.content_hash = git_hash.clone();
    }
  }
  let prepared_manifest_bytes = match prepared_manifest.to_json() {
    Ok(json) => json.into_bytes(),
    Err(error) => {
      let error = SyncError::permanent(format!("serialize Git-Sync manifest: {error}"), profile_id, "manifest");
      persist_attempt_error(store, &mut ctx.run, &ctx.queue_job_id, &error, doc_conflicts_found).await?;
      return Err(error);
    }
  };

  let manifest_changed = if ctx.run.direction == SyncDirection::GitToMyoxus {
    false
  } else {
    match git_repo.read_file(&ctx.profile.manifest_path).await {
      Ok(existing) if existing == prepared_manifest_bytes => false,
      Ok(_) | Err(myoxus_application::git_sync::backend::GitError::NotFound(_)) => {
        if let Err(write_error) = git_repo
          .write_file(&ctx.profile.manifest_path, &prepared_manifest_bytes)
          .await
        {
          let error = SyncError::permanent(
            format!("write Git-Sync manifest: {write_error}"),
            profile_id,
            "manifest",
          );
          persist_attempt_error(store, &mut ctx.run, &ctx.queue_job_id, &error, doc_conflicts_found).await?;
          return Err(error);
        }
        true
      }
      Err(manifest_error) => {
        let error = SyncError::permanent(
          format!("read Git-Sync manifest: {manifest_error}"),
          profile_id,
          "manifest",
        );
        persist_attempt_error(store, &mut ctx.run, &ctx.queue_job_id, &error, doc_conflicts_found).await?;
        return Err(error);
      }
    }
  };

  let git_changed = git_batch.git_changed || file_git_exec_result.git_changed || manifest_changed || overview_changed;
  let files_pushed = file_git_exec_result.pushed.len() as u32;
  let files_pulled = file_reconcile_result
    .actions
    .iter()
    .filter(|a| matches!(a, FileReconcileAction::PullToMyoxus { .. }))
    .count() as u32;

  // Stage inbound file objects under a durable promotion ledger before remote movement.
  let file_myoxus_exec_result = executor::execute_file_myoxus_actions_durable(
    &file_reconcile_result.actions,
    git_repo,
    blob_storage,
    ctx.profile.workspace_id,
    ctx.profile.id,
    store,
    run_id,
  )
  .await;
  if !file_myoxus_exec_result.errors.is_empty() {
    let mut reason = format!(
      "pre-push blob preparation failed for {} file(s)",
      file_myoxus_exec_result.errors.len()
    );
    if let Err(cleanup_error) =
      executor::cleanup_file_promotions(store, blob_storage, &file_myoxus_exec_result.pulled, false).await
    {
      reason.push_str(&format!("; {cleanup_error}"));
    }
    let error = SyncError::permanent(reason, profile_id, "prepare_file_objects");
    persist_attempt_error(store, &mut ctx.run, &ctx.queue_job_id, &error, doc_conflicts_found).await?;
    return Err(error);
  }

  // Stage inbound document-codec blobs (Office embedded media + binary_document
  // payloads) through the exact same durable blob-promotion saga.
  let mut all_promoted_blobs = file_myoxus_exec_result.pulled.clone();
  let mut document_asset_writes = Vec::new();
  let mut blob_extracted_search_text = git_batch.outbound_extracted_search_text.clone();
  let mut promoted_doc_blob_keys: HashSet<String> = file_myoxus_exec_result
    .pulled
    .iter()
    .map(|file| file.blob_key.clone())
    .collect();
  for pending in &prepared_myoxus_documents.document_assets {
    let blob_key = pending.asset.metadata.blob_key.clone();
    if let Some(text) = &pending.extracted_search_text {
      blob_extracted_search_text.push((blob_key.clone(), text.clone()));
    }
    if !promoted_doc_blob_keys.insert(blob_key.clone()) {
      document_asset_writes.push(myoxus_application::markdown::PreparedMarkdownAssetWrite {
        metadata: pending.asset.metadata.clone(),
        bytes: bytes::Bytes::new(),
      });
      continue;
    }
    match executor::blob_saga::promote_blob_durable(executor::blob_saga::BlobPromotionRequest {
      blob_storage,
      workspace_id: ctx.profile.workspace_id,
      profile_id: ctx.profile.id,
      repo_path: &pending.repo_path,
      content_hash: &pending.asset.metadata.checksum,
      bytes: &pending.asset.bytes,
      mime_type: &pending.asset.metadata.mime,
      blob_key_override: Some(&blob_key),
      promotion_context: Some((store, Some(run_id))),
    })
    .await
    {
      Ok(promoted) => {
        all_promoted_blobs.push(promoted);
        document_asset_writes.push(myoxus_application::markdown::PreparedMarkdownAssetWrite {
          metadata: pending.asset.metadata.clone(),
          bytes: bytes::Bytes::new(),
        });
      }
      Err(mut reason) => {
        if let Err(cleanup_error) =
          executor::cleanup_file_promotions(store, blob_storage, &all_promoted_blobs, false).await
        {
          reason.push_str(&format!("; {cleanup_error}"));
        }
        let error = SyncError::permanent(reason, profile_id, "prepare_document_blobs");
        persist_attempt_error(store, &mut ctx.run, &ctx.queue_job_id, &error, doc_conflicts_found).await?;
        return Err(error);
      }
    }
  }

  let executed_file_actions = executed_file_actions_for_persist(
    &file_reconcile_result.actions,
    &file_git_exec_result,
    &file_myoxus_exec_result,
  );
  let facts = match persist::build_persistence_draft(persist::PersistenceDraftInput {
    actions: &doc_actions,
    baseline_path_seeds: &baseline_path_seeds,
    post_run_planned_paths: &post_run_planned_paths,
    myoxus_docs: &myoxus_docs,
    existing_bindings: &bindings,
    git_files: &git_files,
    written_paths: &git_batch.written_paths,
    written_git_hashes: &git_batch.written_git_hashes,
    updated_source_blob_keys: &git_batch.updated_source_blob_keys,
    file_actions: &executed_file_actions,
    existing_file_bindings: &file_bindings,
    prepared_documents: &prepared_myoxus_documents.upserts,
    imported_hashes: &prepared_myoxus_documents.imported_hashes,
    prepared_source_blob_keys: &prepared_myoxus_documents.source_blob_keys,
    document_asset_writes,
    blob_extracted_search_text,
    primary_mode_updates: prepared_myoxus_documents.primary_mode_updates,
    profile: &ctx.profile,
    run_id,
  }) {
    Ok(facts) => facts,
    Err(mut reason) => {
      if let Err(cleanup_error) =
        executor::cleanup_file_promotions(store, blob_storage, &all_promoted_blobs, false).await
      {
        reason.push_str(&format!("; {cleanup_error}"));
      }
      let error = SyncError::permanent(reason, profile_id, "build_finalization");
      persist_attempt_error(store, &mut ctx.run, &ctx.queue_job_id, &error, doc_conflicts_found).await?;
      return Err(error);
    }
  };
  let new_binding_count = facts
    .document_bindings
    .iter()
    .filter(|binding| !bindings.iter().any(|current| current.id == binding.id))
    .count() as i32;
  let tombstoned = facts.document_tombstone_ids.len() as i32;
  let version_links_created = facts.version_links.len();
  let mut file_counters = FileRunCounters {
    denied: file_reconcile_result.denied,
    errors: 0,
    ..FileRunCounters::default()
  };
  for action in &executed_file_actions {
    match action {
      FileReconcileAction::PullToMyoxus { .. } => file_counters.pulled += 1,
      FileReconcileAction::PushToGit { .. } => file_counters.pushed += 1,
      FileReconcileAction::DeleteFromGit { .. } | FileReconcileAction::DeleteFromMyoxus { .. } => {
        file_counters.deleted += 1
      }
      FileReconcileAction::Conflict { .. } => file_counters.conflicted += 1,
      FileReconcileAction::NoChange { .. } => {}
    }
  }

  let partial_finalization = partial::build_partial_finalization(
    &partial_batch,
    run_id,
    &doc_actions,
    &failed_partial_doc_ids,
    &failed_partial_action_keys,
  );
  ctx.run.docs_created = docs_created;
  ctx.run.docs_updated = docs_updated;
  ctx.run.docs_deleted = docs_deleted;
  ctx.run.conflicts_found = doc_conflicts_found;
  ctx.run.files_pulled = file_counters.pulled as i32;
  ctx.run.files_pushed = file_counters.pushed as i32;
  ctx.run.files_deleted = file_counters.deleted as i32;
  ctx.run.files_denied = file_reconcile_result.denied as i32;
  ctx.run.files_warned = file_reconcile_result.warned as i32;
  ctx.run.folders_synced = folders_synced;
  let finalization_draft = GitSyncRunFinalizationDraft {
    run: ctx.run.clone(),
    workspace_id: ctx.profile.workspace_id,
    expected_job_id: ctx.queue_job_id.clone(),
    document_upserts: prepared_myoxus_documents.upserts,
    document_deletes: prepared_myoxus_documents.deletes,
    persistence: facts,
    blob_promotion_ids: all_promoted_blobs.iter().filter_map(|file| file.promotion_id).collect(),
    partial: partial_finalization,
    organizer_plan,
  };
  if let Err(mut reason) = finalization_draft.validate() {
    if let Err(cleanup_error) = executor::cleanup_file_promotions(store, blob_storage, &all_promoted_blobs, false).await
    {
      reason.push_str(&format!("; {cleanup_error}"));
    }
    let error = SyncError::permanent(reason, profile_id, "validate_finalization_draft");
    persist_attempt_error(store, &mut ctx.run, &ctx.queue_job_id, &error, doc_conflicts_found).await?;
    return Err(error);
  }

  // Blob preparation is asynchronous. Recheck live document access and write
  // capabilities at the publication boundary, never against cached bodies.
  let authz = DocumentAuthorizationGate::new(store);
  let access = async {
    authz
      .authorize_projection_documents(
        ctx.profile.workspace_id,
        ctx.profile.owner_id,
        &reference_external_ids.keys().copied().collect(),
      )
      .await?;
    authz
      .authorize_document_mutations(
        &ctx.profile,
        &finalization_draft.document_upserts,
        &finalization_draft.document_deletes,
      )
      .await
  }
  .await;
  if let Err(error) = access {
    let error = match executor::cleanup_file_promotions(store, blob_storage, &all_promoted_blobs, false).await {
      Ok(()) => error,
      Err(cleanup) => SyncError::permanent(
        format!("{error}; authorization cleanup failed: {cleanup}"),
        profile_id,
        "authorization_cleanup",
      ),
    };
    persist_attempt_error(store, &mut ctx.run, &ctx.queue_job_id, &error, doc_conflicts_found).await?;
    return Err(error);
  }

  Ok(ExecutedSyncWork {
    ctx,
    doc_actions,
    partial_batch,
    docs_created,
    docs_updated,
    docs_deleted,
    doc_conflicts_found,
    git_ok,
    git_fail,
    git_changed,
    files_pushed,
    files_pulled,
    new_binding_count,
    tombstoned,
    version_links_created,
    file_counters,
    file_git_exec_result,
    file_myoxus_exec_result,
    all_promoted_blobs,
    projection_metrics,
    used_fresh_document_graph,
    finalization_draft,
  })
}

fn executed_file_actions_for_persist(
  actions: &[FileReconcileAction],
  git_exec: &executor::FileExecutionResult,
  myoxus_exec: &executor::FileExecutionResult,
) -> Vec<FileReconcileAction> {
  let pushed: HashSet<(&str, &str)> = git_exec
    .pushed
    .iter()
    .map(|p| (p.repo_path.as_str(), p.blob_key.as_str()))
    .collect();
  let deleted_git: HashSet<&str> = git_exec.deleted_git.iter().map(String::as_str).collect();
  let pulled: HashSet<&str> = myoxus_exec.pulled.iter().map(|p| p.repo_path.as_str()).collect();
  let deleted_myoxus: HashSet<(&str, &str)> = myoxus_exec
    .deleted_myoxus_paths
    .iter()
    .zip(myoxus_exec.deleted_myoxus.iter())
    .map(|(repo_path, blob_key)| (repo_path.as_str(), blob_key.as_str()))
    .collect();
  let conflicts: HashSet<&str> = myoxus_exec.conflicts.iter().map(|c| c.repo_path.as_str()).collect();

  actions
    .iter()
    .filter_map(|action| match action {
      FileReconcileAction::PullToMyoxus { repo_path, .. } if pulled.contains(repo_path.as_str()) => {
        Some(action.clone())
      }
      FileReconcileAction::PushToGit {
        repo_path, blob_key, ..
      } if pushed.contains(&(repo_path.as_str(), blob_key.as_str())) => Some(action.clone()),
      FileReconcileAction::DeleteFromGit { repo_path, .. } if deleted_git.contains(repo_path.as_str()) => {
        Some(action.clone())
      }
      FileReconcileAction::DeleteFromMyoxus { repo_path, blob_key }
        if deleted_myoxus.contains(&(repo_path.as_str(), blob_key.as_str())) =>
      {
        Some(action.clone())
      }
      FileReconcileAction::Conflict { repo_path, .. } if conflicts.contains(repo_path.as_str()) => Some(action.clone()),
      _ => None,
    })
    .collect()
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::git_sync_engine::executor::{FileConflict, PulledFile, PushedFile};

  #[test]
  fn executed_file_actions_for_persist_keeps_only_successful_side_effects() {
    let actions = vec![
      FileReconcileAction::PushToGit {
        repo_path: "assets/ok.png".to_string(),
        blob_key: "blob-ok".to_string(),
        content_hash: "h-ok".to_string(),
      },
      FileReconcileAction::PushToGit {
        repo_path: "assets/failed.png".to_string(),
        blob_key: "blob-failed".to_string(),
        content_hash: "h-failed".to_string(),
      },
      FileReconcileAction::PullToMyoxus {
        repo_path: "assets/pulled.png".to_string(),
        content_hash: "h-pulled".to_string(),
        bytes: vec![1, 2, 3],
        mime_type: "image/png".to_string(),
      },
      FileReconcileAction::DeleteFromGit {
        repo_path: "assets/deleted-git.png".to_string(),
        blob_key: "blob-deleted-git".to_string(),
      },
      FileReconcileAction::DeleteFromMyoxus {
        repo_path: "assets/deleted-myoxus.png".to_string(),
        blob_key: "blob-deleted-myoxus".to_string(),
      },
      FileReconcileAction::Conflict {
        repo_path: "assets/conflict.png".to_string(),
        conflict_type: myoxus_domain::git_sync::ConflictType::BothModified,
        git_hash: "git".to_string(),
        myoxus_hash: "myoxus".to_string(),
        baseline_hash: "base".to_string(),
      },
    ];

    let mut git_exec = executor::FileExecutionResult::default();
    git_exec.pushed.push(PushedFile {
      repo_path: "assets/ok.png".to_string(),
      blob_key: "blob-ok".to_string(),
      content_hash: "h-ok".to_string(),
    });
    git_exec.deleted_git.push("assets/deleted-git.png".to_string());

    let mut myoxus_exec = executor::FileExecutionResult::default();
    myoxus_exec.pulled.push(PulledFile {
      repo_path: "assets/pulled.png".to_string(),
      blob_key: "git-sync/profile/assets/pulled.png".to_string(),
      storage_key: "workspace/fixture-object".into(),
      content_hash: "h-pulled".to_string(),
      mime_type: "image/png".to_string(),
      size: 3,
      newly_promoted: true,
      promotion_id: None,
      stage_key: None,
    });
    myoxus_exec
      .deleted_myoxus_paths
      .push("assets/deleted-myoxus.png".to_string());
    myoxus_exec.deleted_myoxus.push("blob-deleted-myoxus".to_string());
    myoxus_exec.conflicts.push(FileConflict {
      repo_path: "assets/conflict.png".to_string(),
      conflict_type: myoxus_domain::git_sync::ConflictType::BothModified,
      git_hash: "git".to_string(),
      myoxus_hash: "myoxus".to_string(),
      baseline_hash: "base".to_string(),
    });

    let persisted = executed_file_actions_for_persist(&actions, &git_exec, &myoxus_exec);
    assert_eq!(
      persisted.len(),
      5,
      "failed file actions must not be persisted as successful bindings/baselines"
    );
    assert!(
      !persisted.iter().any(
        |action| matches!(action, FileReconcileAction::PushToGit { repo_path, .. } if repo_path == "assets/failed.png")
      ),
      "failed PushToGit must be filtered out"
    );
  }
}
