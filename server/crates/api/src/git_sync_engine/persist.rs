// SPDX-License-Identifier: AGPL-3.0-or-later
//! Post-sync persistence draft assembly and run finalization helpers.
//!
//! Converts planned and executed sync actions into a validated
//! [`GitSyncPersistenceDraft`] before remote push, preserving dual structural
//! baselines (`baseline_repo_path` / `baseline_myoxus_path`), pre-1131 legacy
//! subfolder upgrade healing (`defer_legacy_subfolder_heal`), DB-only
//! `baseline_path_seeds`, per-path file baselines, and run-to-commit version
//! links.

use std::collections::HashMap;

use tracing::{info, instrument, trace};
use uuid::Uuid;

use myoxus_application::git_sync::doc_reconcile_plan::{BaselinePathSeed, MyoxusDocState, SyncAction};
use myoxus_application::git_sync::file_reconcile::{FileReconcileAction, blob_key_for_content, blob_key_for_repo_path};
use myoxus_application::git_sync::finalization::{
  DocumentBaselineDraft, GitSyncPersistenceDraft, PreparedDocumentUpsert,
};
use myoxus_application::git_sync::hierarchy::has_parent_subfolder;
use myoxus_application::git_sync::projection;
use myoxus_application::git_sync::reconcile::ReconcileAction;
use myoxus_domain::git_sync::{
  ConflictResolution, GitSyncBinding, GitSyncConflict, GitSyncFileBaseline, GitSyncFileBinding, GitSyncFileConflict,
  GitSyncProfile, GitSyncRun, GitSyncVersionLink,
};
use myoxus_infrastructure::git_sync::SqlxGitSyncStore;

/// Typed input for assembling atomic post-push bindings, baselines, conflicts,
/// and version links before the remote moves.
pub struct PersistenceDraftInput<'a> {
  pub actions: &'a [SyncAction],
  pub baseline_path_seeds: &'a [BaselinePathSeed],
  pub post_run_planned_paths: &'a HashMap<Uuid, String>,
  pub myoxus_docs: &'a [MyoxusDocState],
  pub existing_bindings: &'a [GitSyncBinding],
  pub git_files: &'a [(String, String)],
  pub written_paths: &'a HashMap<Uuid, String>,
  /// Exact observed Git-side hash (`M_G`) for each written outbound document.
  pub written_git_hashes: &'a HashMap<Uuid, String>,
  /// Updated `source_blob_key` per `doc_id` from outbound `binary_document` writes.
  pub updated_source_blob_keys: &'a HashMap<Uuid, String>,
  pub file_actions: &'a [FileReconcileAction],
  pub existing_file_bindings: &'a [GitSyncFileBinding],
  pub prepared_documents: &'a [PreparedDocumentUpsert],
  pub imported_hashes: &'a HashMap<Uuid, (String, String)>,
  /// Updated `source_blob_key` per `doc_id` from inbound `binary_document` imports.
  pub prepared_source_blob_keys: &'a HashMap<Uuid, String>,
  pub document_asset_writes: Vec<myoxus_application::markdown::PreparedMarkdownAssetWrite>,
  pub blob_extracted_search_text: Vec<(String, String)>,
  pub primary_mode_updates: Vec<(Uuid, String)>,
  pub profile: &'a GitSyncProfile,
  pub run_id: Uuid,
}

/// Assemble the pre-commit [`GitSyncPersistenceDraft`] covering document and
/// file bindings, dual structural baselines (keeping `baseline_myoxus_path`
/// `None` when pre-1131 legacy subfolder healing is deferred), DB-only
/// `baseline_path_seeds`, conflicts, per-path file baselines (isolated per
/// `repo_path` even when sibling paths share identical content-addressed
/// bytes), asset writes, `blobs.extracted_search_text`, and primary-mode
/// updates.
pub fn build_persistence_draft(input: PersistenceDraftInput<'_>) -> Result<GitSyncPersistenceDraft, String> {
  let PersistenceDraftInput {
    actions,
    baseline_path_seeds,
    post_run_planned_paths,
    myoxus_docs,
    existing_bindings,
    git_files,
    written_paths,
    written_git_hashes,
    updated_source_blob_keys,
    file_actions,
    existing_file_bindings,
    prepared_documents,
    imported_hashes,
    prepared_source_blob_keys,
    document_asset_writes,
    blob_extracted_search_text,
    primary_mode_updates,
    profile,
    run_id,
  } = input;
  let mut facts = GitSyncPersistenceDraft {
    document_asset_writes,
    blob_extracted_search_text,
    primary_mode_updates,
    ..GitSyncPersistenceDraft::default()
  };
  let now = chrono::Utc::now();
  let docs_by_id: HashMap<Uuid, &MyoxusDocState> = myoxus_docs.iter().map(|doc| (doc.doc_id, doc)).collect();
  let prepared_titles: HashMap<Uuid, &str> = prepared_documents
    .iter()
    .map(|document| (document.doc_id, document.title.as_str()))
    .collect();
  let bindings_by_id: HashMap<Uuid, &GitSyncBinding> =
    existing_bindings.iter().map(|binding| (binding.id, binding)).collect();
  let file_bindings_by_path: HashMap<&str, &GitSyncFileBinding> = existing_file_bindings
    .iter()
    .map(|binding| (binding.repo_path.as_str(), binding))
    .collect();

  for action in actions {
    match action.action {
      ReconcileAction::CreateInGit
      | ReconcileAction::PushToGit
      | ReconcileAction::CreateInMyoxus
      | ReconcileAction::PullToMyoxus
      | ReconcileAction::MoveInMyoxus
      | ReconcileAction::PullAndMoveInMyoxus => {
        let repo_path = written_paths
          .get(&action.doc_id)
          .cloned()
          .or_else(|| action.repo_path.clone())
          .or_else(|| {
            bindings_by_id
              .get(&action.binding_id)
              .map(|binding| binding.repo_path.clone())
          })
          .ok_or_else(|| format!("successful document action {} has no repository path", action.doc_id))?;
        let (baseline_hash, git_source_hash) = match action.action {
          ReconcileAction::CreateInGit | ReconcileAction::PushToGit => {
            let baseline_hash = docs_by_id
              .get(&action.doc_id)
              .and_then(|doc| doc.content_hash.clone())
              .ok_or_else(|| {
                format!(
                  "successful outbound document action {} has no content hash",
                  action.doc_id
                )
              })?;
            let git_source_hash = written_git_hashes
              .get(&action.doc_id)
              .cloned()
              .unwrap_or_else(|| baseline_hash.clone());
            (baseline_hash, git_source_hash)
          }
          ReconcileAction::MoveInMyoxus => {
            let myoxus_hash = action
              .myoxus_hash
              .clone()
              .or_else(|| docs_by_id.get(&action.doc_id).and_then(|doc| doc.content_hash.clone()))
              .or_else(|| {
                bindings_by_id
                  .get(&action.binding_id)
                  .and_then(|binding| binding.content_hash.clone())
              })
              .ok_or_else(|| format!("successful MoveInMyoxus action {} has no content hash", action.doc_id))?;
            let git_hash = action
              .git_hash
              .clone()
              .or_else(|| {
                bindings_by_id
                  .get(&action.binding_id)
                  .and_then(|binding| binding.content_hash.clone())
              })
              .unwrap_or_else(|| myoxus_hash.clone());
            (myoxus_hash, git_hash)
          }
          _ => imported_hashes.get(&action.doc_id).cloned().ok_or_else(|| {
            format!(
              "successful inbound document action {} has no prepared baseline",
              action.doc_id
            )
          })?,
        };
        let resolved_baseline_myoxus_path = post_run_planned_paths
          .get(&action.doc_id)
          .cloned()
          .or_else(|| action.myoxus_repo_path.clone())
          .or_else(|| Some(repo_path.clone()));
        let resolved_source_blob_key = prepared_source_blob_keys
          .get(&action.doc_id)
          .or_else(|| updated_source_blob_keys.get(&action.doc_id))
          .cloned();
        if matches!(action.action, ReconcileAction::CreateInMyoxus)
          && let Some(superseded_id) = action.supersedes_file_binding_id
          && !facts.superseded_file_binding_ids.contains(&superseded_id)
        {
          facts.superseded_file_binding_ids.push(superseded_id);
        }
        let mut binding = if action.binding_id.is_nil() {
          GitSyncBinding {
            id: Uuid::new_v4(),
            profile_id: profile.id,
            workspace_id: profile.workspace_id,
            doc_id: action.doc_id,
            sync_id: action.sync_id,
            repo_path: repo_path.clone(),
            last_commit_oid: None,
            content_hash: Some(git_source_hash.clone()),
            structure_hash: prepared_titles
              .get(&action.doc_id)
              .copied()
              .or_else(|| docs_by_id.get(&action.doc_id).map(|doc| doc.title.as_str()))
              .map(|title| projection::structure_hash(&repo_path, title)),
            baseline_repo_path: Some(repo_path.clone()),
            baseline_myoxus_path: resolved_baseline_myoxus_path,
            source_format: super::codecs::source_format_for_action(action, &bindings_by_id),
            source_blob_key: resolved_source_blob_key,
            tombstone: false,
            created_at: now,
            updated_at: now,
          }
        } else {
          let mut binding = (*bindings_by_id
            .get(&action.binding_id)
            .ok_or_else(|| format!("binding {} missing from current state", action.binding_id))?)
          .clone();
          // Preserve `baseline_myoxus_path = None` when an upgraded pre-1131
          // subfolder binding pushed a content-only edit while still at Organizer
          // root so the subsequent run heals its Organizer placement cleanly.
          let defer_legacy_subfolder_heal = matches!(action.action, ReconcileAction::PushToGit)
            && !action.myoxus_moved
            && binding.baseline_myoxus_path.is_none()
            && docs_by_id
              .get(&action.doc_id)
              .is_some_and(|doc| doc.folder_path.is_empty())
            && has_parent_subfolder(&profile.root_path, &repo_path);
          binding.repo_path = repo_path.clone();
          binding.baseline_repo_path = Some(repo_path.clone());
          if !defer_legacy_subfolder_heal {
            binding.baseline_myoxus_path = resolved_baseline_myoxus_path;
          }
          binding.last_commit_oid = None;
          binding.content_hash = Some(git_source_hash.clone());
          if let Some(blob_key) = resolved_source_blob_key {
            binding.source_blob_key = Some(blob_key);
          }
          binding.structure_hash = prepared_titles
            .get(&action.doc_id)
            .copied()
            .or_else(|| docs_by_id.get(&action.doc_id).map(|doc| doc.title.as_str()))
            .map(|title| projection::structure_hash(&repo_path, title));
          binding
        };
        binding.tombstone = false;
        facts.document_bindings.push(binding.clone());
        facts.document_baselines.push(DocumentBaselineDraft {
          binding_id: binding.id,
          content_hash: baseline_hash,
          myoxus_updated_at: now,
          captured_at: now,
        });
      }
      ReconcileAction::DeleteInGit | ReconcileAction::DeleteInMyoxus => {
        if action.binding_id.is_nil() {
          return Err(format!("delete action {} has no binding", action.doc_id));
        }
        facts.document_tombstone_ids.push(action.binding_id);
      }
      ReconcileAction::Conflict(conflict_type) | ReconcileAction::DeleteConflict(conflict_type) => {
        let binding = bindings_by_id.get(&action.binding_id).copied();
        let repo_path = binding
          .map(|value| value.repo_path.clone())
          .or_else(|| action.repo_path.clone())
          .filter(|path| !path.trim().is_empty())
          .ok_or_else(|| format!("document conflict {} has no repository path", action.doc_id))?;
        let git_lookup_path = action.git_repo_path.as_deref().unwrap_or(&repo_path);
        // Candidate identity only: the SQL observation rule may reuse an older
        // open decision. Only committed insert counts are reported as created.
        facts.document_conflicts.push(GitSyncConflict {
          id: Uuid::new_v4(),
          profile_id: profile.id,
          binding_id: binding.map(|value| value.id),
          doc_id: action.doc_id,
          repo_path: repo_path.clone(),
          conflict_type,
          resolution: ConflictResolution::Open,
          base_content: None,
          myoxus_content: docs_by_id.get(&action.doc_id).and_then(|doc| doc.markdown.clone()),
          git_content: git_files
            .iter()
            .find(|(path, _)| path == git_lookup_path)
            .map(|(_, content)| content.clone()),
          myoxus_repo_path: action.myoxus_repo_path.clone().or_else(|| {
            docs_by_id
              .get(&action.doc_id)
              .and_then(|doc| doc.planned_repo_path.clone())
          }),
          git_repo_path: action.git_repo_path.clone().or_else(|| Some(repo_path.clone())),
          baseline_repo_path: action
            .baseline_repo_path
            .clone()
            .or_else(|| binding.and_then(|value| value.baseline_repo_path.clone()))
            .or_else(|| binding.map(|value| value.repo_path.clone())),
          myoxus_hash: action
            .myoxus_hash
            .clone()
            .or_else(|| docs_by_id.get(&action.doc_id).and_then(|doc| doc.content_hash.clone())),
          git_hash: action.git_hash.clone(),
          source_format: binding.map(|value| value.source_format).unwrap_or(action.source_format),
          created_at: now,
          resolved_at: None,
          resolved_by: None,
        });
      }
      ReconcileAction::NoChange | ReconcileAction::SkippedByPolicy => {}
    }
  }

  // Persist DB-only structural baseline seeds (pre-1131 mixed-case root bindings
  // or converged bilateral moves) with zero Git commits.
  let emitted_binding_ids: std::collections::HashSet<Uuid> = facts
    .document_bindings
    .iter()
    .map(|binding| binding.id)
    .chain(facts.document_tombstone_ids.iter().copied())
    .collect();
  for seed in baseline_path_seeds {
    if emitted_binding_ids.contains(&seed.binding_id) {
      continue;
    }
    let Some(existing) = bindings_by_id.get(&seed.binding_id) else {
      continue;
    };
    let mut binding = (*existing).clone();
    binding.repo_path = seed.repo_path.clone();
    binding.last_commit_oid = None;
    binding.baseline_repo_path = Some(seed.baseline_repo_path.clone());
    binding.baseline_myoxus_path = Some(
      post_run_planned_paths
        .get(&binding.doc_id)
        .cloned()
        .unwrap_or_else(|| seed.baseline_myoxus_path.clone()),
    );
    if let Some(doc) = docs_by_id.get(&binding.doc_id) {
      binding.structure_hash = Some(projection::structure_hash(&seed.repo_path, &doc.title));
    }
    binding.tombstone = false;
    facts.document_bindings.push(binding);
  }

  for action in file_actions {
    match action {
      FileReconcileAction::PullToMyoxus {
        repo_path,
        content_hash,
        bytes,
        mime_type,
      } => {
        let blob_key = blob_key_for_content(profile.id, content_hash);
        facts.file_bindings.push(GitSyncFileBinding {
          id: file_bindings_by_path
            .get(repo_path.as_str())
            .map(|binding| binding.id)
            .unwrap_or_else(Uuid::new_v4),
          profile_id: profile.id,
          workspace_id: profile.workspace_id,
          blob_key: blob_key.clone(),
          repo_path: repo_path.clone(),
          content_hash: content_hash.clone(),
          mime_type: mime_type.clone(),
          file_size: bytes.len() as i64,
          tombstoned: false,
          created_at: now,
          updated_at: now,
        });
        facts.file_baselines.push(GitSyncFileBaseline {
          id: Uuid::new_v4(),
          profile_id: profile.id,
          blob_key,
          repo_path: repo_path.clone(),
          content_hash: content_hash.clone(),
          commit_oid: None,
          synced_at: now,
        });
      }
      FileReconcileAction::PushToGit {
        repo_path,
        blob_key,
        content_hash,
      } => {
        let mut binding = (**file_bindings_by_path
          .get(repo_path.as_str())
          .ok_or_else(|| format!("missing prepared file binding for {repo_path}"))?)
        .clone();
        binding.content_hash = content_hash.clone();
        binding.updated_at = now;
        binding.tombstoned = false;
        facts.file_bindings.push(binding);
        facts.file_baselines.push(GitSyncFileBaseline {
          id: Uuid::new_v4(),
          profile_id: profile.id,
          blob_key: blob_key.clone(),
          repo_path: repo_path.clone(),
          content_hash: content_hash.clone(),
          commit_oid: None,
          synced_at: now,
        });
      }
      FileReconcileAction::DeleteFromGit { repo_path, .. }
      | FileReconcileAction::DeleteFromMyoxus { repo_path, .. } => {
        facts.file_tombstone_paths.push(repo_path.clone());
        facts.file_baseline_deletes.push(repo_path.clone());
      }
      FileReconcileAction::Conflict {
        repo_path,
        conflict_type,
        git_hash,
        myoxus_hash,
        baseline_hash,
      } => {
        let binding = file_bindings_by_path.get(repo_path.as_str()).copied();
        facts.file_conflicts.push(GitSyncFileConflict {
          id: Uuid::new_v4(),
          profile_id: profile.id,
          run_id,
          binding_id: binding.map(|value| value.id),
          blob_key: binding
            .map(|value| value.blob_key.clone())
            .or_else(|| Some(blob_key_for_repo_path(profile.id, repo_path))),
          repo_path: repo_path.clone(),
          conflict_type: *conflict_type,
          resolution: ConflictResolution::Open,
          git_hash: (!git_hash.is_empty()).then(|| git_hash.clone()),
          myoxus_hash: (!myoxus_hash.is_empty()).then(|| myoxus_hash.clone()),
          baseline_hash: (!baseline_hash.is_empty()).then(|| baseline_hash.clone()),
          created_at: now,
          resolved_at: None,
          resolved_by: None,
        });
      }
      FileReconcileAction::NoChange { .. } => {}
    }
  }

  // Persist one baseline fact per `(profile, repo_path)` while rejecting an
  // impossible blob-key or content-hash disagreement for the same repository
  // path before the remote can move. Sibling paths sharing identical bytes
  // (`blob_key`) keep independent per-path baseline rows.
  let mut baseline_by_path: HashMap<String, (String, String)> = HashMap::new();
  let mut normalized_baselines = Vec::with_capacity(facts.file_baselines.len());
  for baseline in facts.file_baselines.drain(..) {
    match baseline_by_path.get(&baseline.repo_path) {
      Some((existing_blob_key, existing_hash))
        if existing_blob_key == &baseline.blob_key && existing_hash == &baseline.content_hash => {}
      Some(_) => {
        return Err(format!(
          "file baseline {} has conflicting facts for repository path {}",
          baseline.id, baseline.repo_path
        ));
      }
      None => {
        baseline_by_path.insert(
          baseline.repo_path.clone(),
          (baseline.blob_key.clone(), baseline.content_hash.clone()),
        );
        normalized_baselines.push(baseline);
      }
    }
  }
  facts.file_baselines = normalized_baselines;

  facts.version_links = build_version_links(&VersionLinksInput {
    profile_id: profile.id,
    run_id,
    commit_oid: None,
    doc_actions: actions,
    myoxus_docs,
    existing_bindings,
    written_paths,
    imported_hashes,
    file_actions,
  })?;
  Ok(facts)
}

/// Typed input for building commit/version traceability links.
pub struct VersionLinksInput<'a> {
  pub profile_id: Uuid,
  pub run_id: Uuid,
  pub commit_oid: Option<&'a str>,
  pub doc_actions: &'a [SyncAction],
  pub myoxus_docs: &'a [MyoxusDocState],
  pub existing_bindings: &'a [GitSyncBinding],
  pub written_paths: &'a HashMap<Uuid, String>,
  pub imported_hashes: &'a HashMap<Uuid, (String, String)>,
  pub file_actions: &'a [FileReconcileAction],
}

/// Build run-to-commit [`GitSyncVersionLink`] provenance rows for every
/// document and file mutation executed in the sync run.
pub fn build_version_links(input: &VersionLinksInput<'_>) -> Result<Vec<GitSyncVersionLink>, String> {
  let VersionLinksInput {
    profile_id,
    run_id,
    commit_oid,
    doc_actions,
    myoxus_docs,
    existing_bindings,
    written_paths,
    imported_hashes,
    file_actions,
  } = *input;
  let doc_map: HashMap<Uuid, &MyoxusDocState> = myoxus_docs.iter().map(|d| (d.doc_id, d)).collect();
  let binding_paths: HashMap<Uuid, &str> = existing_bindings
    .iter()
    .map(|binding| (binding.id, binding.repo_path.as_str()))
    .collect();

  let mut links: Vec<GitSyncVersionLink> = Vec::new();
  let now = chrono::Utc::now();

  // ── Doc links ──────────────────────────────────────────────────────────
  for action in doc_actions {
    let direction = match action.action {
      ReconcileAction::PushToGit | ReconcileAction::CreateInGit => "push",
      ReconcileAction::PullToMyoxus
      | ReconcileAction::CreateInMyoxus
      | ReconcileAction::MoveInMyoxus
      | ReconcileAction::PullAndMoveInMyoxus => "pull",
      _ => continue, // NoChange, Delete*, Conflict — no version link
    };

    // For push: only create link if the doc was actually written to git.
    if matches!(action.action, ReconcileAction::PushToGit | ReconcileAction::CreateInGit)
      && !written_paths.contains_key(&action.doc_id)
    {
      trace!(doc_id = %action.doc_id, "skipping version link — doc not written to git");
      continue;
    }

    let repo_path = written_paths
      .get(&action.doc_id)
      .cloned()
      .or_else(|| action.repo_path.clone())
      .or_else(|| binding_paths.get(&action.binding_id).map(|path| (*path).to_string()))
      .filter(|path| !path.trim().is_empty())
      .ok_or_else(|| format!("version link for document {} has no repository path", action.doc_id))?;

    let content_hash = imported_hashes
      .get(&action.doc_id)
      .map(|(baseline_hash, _)| baseline_hash.clone())
      .or_else(|| doc_map.get(&action.doc_id).and_then(|d| d.content_hash.clone()));

    links.push(GitSyncVersionLink {
      id: Uuid::new_v4(),
      profile_id,
      run_id,
      sync_object_kind: "doc".to_string(),
      sync_object_id: action.doc_id.to_string(),
      direction: direction.to_string(),
      git_commit_oid: commit_oid.map(|s| s.to_string()),
      myoxus_history_id: None,
      repo_path,
      content_hash,
      created_at: now,
    });
  }

  // ── File links ─────────────────────────────────────────────────────────
  for action in file_actions {
    match action {
      FileReconcileAction::PullToMyoxus {
        repo_path,
        content_hash,
        ..
      } => {
        links.push(GitSyncVersionLink {
          id: Uuid::new_v4(),
          profile_id,
          run_id,
          sync_object_kind: "file".to_string(),
          sync_object_id: repo_path.clone(),
          direction: "pull".to_string(),
          git_commit_oid: commit_oid.map(|s| s.to_string()),
          myoxus_history_id: None,
          repo_path: repo_path.clone(),
          content_hash: Some(content_hash.clone()),
          created_at: now,
        });
      }
      FileReconcileAction::PushToGit {
        repo_path,
        blob_key,
        content_hash,
      } => {
        links.push(GitSyncVersionLink {
          id: Uuid::new_v4(),
          profile_id,
          run_id,
          sync_object_kind: "file".to_string(),
          sync_object_id: blob_key.clone(),
          direction: "push".to_string(),
          git_commit_oid: commit_oid.map(|s| s.to_string()),
          myoxus_history_id: None,
          repo_path: repo_path.clone(),
          content_hash: Some(content_hash.clone()),
          created_at: now,
        });
      }
      // Delete, Conflict, NoChange — no version link needed.
      _ => {}
    }
  }

  Ok(links)
}

/// Terminal counters and error payload recorded when finalizing a run outside
/// `commit_post_push` (e.g. pre-push admission/validation/execution failure).
pub struct RunFinalizationOutcome {
  pub docs_created: i32,
  pub docs_updated: i32,
  pub docs_deleted: i32,
  pub conflicts_found: i32,
  pub commit_oid: Option<String>,
  pub error: Option<(String, myoxus_domain::git_sync::ErrorClass)>,
}

impl RunFinalizationOutcome {
  pub fn failed(
    conflicts_found: i32,
    message: impl Into<String>,
    error_class: myoxus_domain::git_sync::ErrorClass,
  ) -> Self {
    Self {
      docs_created: 0,
      docs_updated: 0,
      docs_deleted: 0,
      conflicts_found,
      commit_oid: None,
      error: Some((message.into(), error_class)),
    }
  }
}

/// Finalize the run record: set status to Completed or Failed, record counts and commit OID.
#[instrument(skip_all)]
pub async fn finalize_run(
  store: &SqlxGitSyncStore,
  run: &mut GitSyncRun,
  outcome: RunFinalizationOutcome,
) -> Result<(), super::error::SyncError> {
  let RunFinalizationOutcome {
    docs_created,
    docs_updated,
    docs_deleted,
    conflicts_found,
    commit_oid,
    error,
  } = outcome;
  run.docs_created = docs_created;
  run.docs_updated = docs_updated;
  run.docs_deleted = docs_deleted;
  run.conflicts_found = conflicts_found;

  if let Some((msg, class)) = error {
    run.fail(msg, class).map_err(|error| {
      super::error::SyncError::permanent(format!("fail run domain state: {error}"), run.profile_id, "finalize")
    })?;
  } else {
    run.complete(commit_oid).map_err(|error| {
      super::error::SyncError::permanent(
        format!("complete run domain state: {error}"),
        run.profile_id,
        "finalize",
      )
    })?;
  }

  store.update_run(run).await.map_err(|error| {
    super::error::SyncError::permanent(
      format!("persist terminal Git-Sync run state: {error}"),
      run.profile_id,
      "finalize",
    )
  })?;
  info!(
    run_id = %run.id,
    status = %run.status,
    created = docs_created,
    updated = docs_updated,
    deleted = docs_deleted,
    conflicts = conflicts_found,
    "sync run finalized"
  );
  Ok(())
}
