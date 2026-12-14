// SPDX-License-Identifier: AGPL-3.0-or-later
//! Stage 2b: effective repository link coordinates, prefix-preserving folder
//! directory casing, and Git-move detection for Markdown and non-Markdown
//! bindings.

use std::collections::{BTreeMap, HashMap, HashSet};

use uuid::Uuid;

use myoxus_application::git_sync::export::{self, PathPlanDocument};
use myoxus_application::git_sync::hierarchy;
use myoxus_application::git_sync::import::{self, ImportClassification};
use myoxus_domain::git_sync::{GitSyncBinding, GitSyncSourceFormat};

use super::{EffectivePathCoordinates, LoadedWorktreeAndBindings};
use crate::git_sync_engine::runner::{RunnerServices, persist_attempt_error};
use crate::git_sync_engine::{error::SyncError, loader};

/// Computes effective repository paths, folder directory casing, and detected
/// Myoxus/Git moves while rejecting duplicate active repository path claims.
pub(super) async fn build_effective_path_coordinates(
  services: &RunnerServices<'_>,
  raw: &mut LoadedWorktreeAndBindings,
) -> Result<EffectivePathCoordinates, SyncError> {
  let store = &services.store;
  let profile_id = raw.ctx.profile.id;
  let binding_by_doc: HashMap<Uuid, &GitSyncBinding> = raw.bindings.iter().map(|b| (b.doc_id, b)).collect();
  let mut occupied_paths = BTreeMap::new();
  for binding in raw
    .file_bindings
    .iter()
    .filter(|binding| !binding.tombstoned && !raw.superseded_file_binding_ids.contains(&binding.id))
  {
    if let Some(previous) = occupied_paths.insert(binding.repo_path.clone(), format!("file:{}", binding.id)) {
      let error = SyncError::permanent(
        format!(
          "duplicate active repository path `{}` owned by {previous} and file:{}",
          binding.repo_path, binding.id
        ),
        profile_id,
        "path_preflight",
      );
      persist_attempt_error(store, &mut raw.ctx.run, &raw.ctx.queue_job_id, &error, 0).await?;
      return Err(error);
    }
  }
  let bound_document_paths: HashSet<&str> = raw.bindings.iter().map(|binding| binding.repo_path.as_str()).collect();
  for (repo_path, _) in &raw.git_files {
    if !bound_document_paths.contains(repo_path.as_str()) {
      occupied_paths
        .entry(repo_path.clone())
        .or_insert_with(|| "unbound-git-document".to_string());
    }
  }
  for doc in &raw.non_markdown_docs {
    if !bound_document_paths.contains(doc.repo_path.as_str()) {
      occupied_paths
        .entry(doc.repo_path.clone())
        .or_insert_with(|| "unbound-git-document".to_string());
    }
  }
  for repo_path in &raw.observed_git_paths {
    if !bound_document_paths.contains(repo_path.as_str()) {
      occupied_paths
        .entry(repo_path.clone())
        .or_insert_with(|| "observed-git-path".to_string());
    }
  }
  for repo_path in &raw.ctx.excluded_repo_paths {
    occupied_paths
      .entry(repo_path.clone())
      .or_insert_with(|| "cutover-excluded-binding".to_string());
  }
  let manifest_folder_repo_dirs = hierarchy::folder_repo_dir_map_from_manifest(raw.previous_manifest.as_ref());
  let mut doc_ids_by_external: HashMap<String, Uuid> = raw
    .load_result
    .reference_external_ids
    .iter()
    .map(|(doc_id, external_id)| (external_id.clone(), *doc_id))
    .collect();
  for doc in &raw.myoxus_docs {
    doc_ids_by_external.entry(doc.doc_id.to_string()).or_insert(doc.doc_id);
  }
  let stored_folder_repo_dirs = hierarchy::derive_folder_repo_dirs_from_bindings(
    &raw.ctx.profile.root_path,
    &raw.load_result.organizer_snapshot,
    &doc_ids_by_external,
    &raw.bindings,
    &manifest_folder_repo_dirs,
  );
  let git_moved_paths = detect_git_moved_doc_paths(
    raw.ctx.profile.workspace_id,
    &raw.bindings,
    &raw.git_files,
    &raw.non_markdown_docs,
  );
  let path_inputs: Vec<PathPlanDocument> = raw
    .myoxus_docs
    .iter()
    .map(|doc| {
      let existing = binding_by_doc.get(&doc.doc_id).copied();
      PathPlanDocument {
        doc_id: doc.doc_id,
        title: doc.title.clone(),
        folder_ids: doc.organizer_folder_ids.clone(),
        folder_names: doc.folder_path.clone(),
        existing_repo_path: existing.map(|binding| binding.repo_path.clone()),
        source_format: existing
          .map(|binding| binding.source_format)
          .unwrap_or(GitSyncSourceFormat::Markdown),
      }
    })
    .collect();
  let mut planned_paths = match export::plan_document_paths_with_folder_dirs(
    &raw.ctx.profile.root_path,
    &path_inputs,
    &stored_folder_repo_dirs,
    &occupied_paths,
  ) {
    Ok(paths) => export::paths_by_document(&paths),
    Err(path_error) => {
      let error = SyncError::permanent(path_error.to_string(), profile_id, "path_preflight");
      persist_attempt_error(store, &mut raw.ctx.run, &raw.ctx.queue_job_id, &error, 0).await?;
      return Err(error);
    }
  };
  let mut reserved_divergent = false;
  for doc in &raw.myoxus_docs {
    let Some(binding) = binding_by_doc.get(&doc.doc_id).copied().filter(|b| !b.tombstone) else {
      continue;
    };
    if git_moved_paths.contains_key(&doc.doc_id) {
      continue;
    }
    let planned = planned_paths.get(&doc.doc_id).map(String::as_str);
    let myoxus_moved = binding
      .baseline_myoxus_path
      .as_deref()
      .is_some_and(|bm| planned != Some(bm));
    if !myoxus_moved && planned != Some(binding.repo_path.as_str()) {
      occupied_paths.entry(binding.repo_path.clone()).or_insert_with(|| {
        reserved_divergent = true;
        format!("bound-doc:{}", doc.doc_id)
      });
    }
  }
  if reserved_divergent {
    planned_paths = match export::plan_document_paths_with_folder_dirs(
      &raw.ctx.profile.root_path,
      &path_inputs,
      &stored_folder_repo_dirs,
      &occupied_paths,
    ) {
      Ok(paths) => export::paths_by_document(&paths),
      Err(path_error) => {
        let error = SyncError::permanent(path_error.to_string(), profile_id, "path_preflight");
        persist_attempt_error(store, &mut raw.ctx.run, &raw.ctx.queue_job_id, &error, 0).await?;
        return Err(error);
      }
    };
  }
  for path in planned_paths.values() {
    if raw
      .ctx
      .writer_scope
      .excludes(path)
      .map_err(|error| SyncError::permanent(error.to_string(), profile_id, "path_preflight"))?
    {
      let error = SyncError::permanent(
        "planned Git-Sync document enters a delegated repository scope",
        profile_id,
        "path_preflight",
      );
      persist_attempt_error(store, &mut raw.ctx.run, &raw.ctx.queue_job_id, &error, 0).await?;
      return Err(error);
    }
  }
  for doc in &mut raw.myoxus_docs {
    doc.planned_repo_path = planned_paths.get(&doc.doc_id).cloned();
  }

  let mut myoxus_moved_doc_ids = HashSet::new();
  let mut git_moved_doc_ids = HashSet::new();
  let mut effective_link_paths = HashMap::with_capacity(raw.myoxus_docs.len());
  let mut claimed_effective_paths = HashSet::with_capacity(raw.myoxus_docs.len());
  let mut baseline_coordinate_doc_ids = HashSet::new();
  let mut baseline_myoxus_paths = HashMap::new();
  let mut pending_unmoved_bindings: Vec<(Uuid, String)> = Vec::new();
  let mut pending_outbound_paths: Vec<(Uuid, String)> = Vec::new();
  for doc in &raw.myoxus_docs {
    let active_binding = binding_by_doc.get(&doc.doc_id).copied().filter(|b| !b.tombstone);
    let myoxus_moved = active_binding
      .and_then(|b| b.baseline_myoxus_path.as_deref())
      .is_some_and(|bm| doc.planned_repo_path.as_deref() != Some(bm));
    let git_moved_path = git_moved_paths.get(&doc.doc_id);
    let git_moved = git_moved_path.is_some();
    if let Some(binding) = active_binding
      && let Some(bm) = &binding.baseline_myoxus_path
    {
      baseline_myoxus_paths.insert(doc.doc_id, bm.clone());
    }
    if myoxus_moved {
      myoxus_moved_doc_ids.insert(doc.doc_id);
    }
    if git_moved {
      git_moved_doc_ids.insert(doc.doc_id);
      if !myoxus_moved {
        baseline_coordinate_doc_ids.insert(doc.doc_id);
      }
    }
    match (myoxus_moved, git_moved_path) {
      (true, Some(git_path)) | (false, Some(git_path)) => {
        if claimed_effective_paths.insert(git_path.trim_matches('/').to_string()) {
          effective_link_paths.insert(doc.doc_id, git_path.clone());
        }
      }
      (true, None) => {
        if let Some(path) = &doc.planned_repo_path {
          pending_outbound_paths.push((doc.doc_id, path.clone()));
        }
      }
      (false, None) => {
        if let Some(binding) = active_binding {
          pending_unmoved_bindings.push((doc.doc_id, binding.repo_path.clone()));
        } else if let Some(path) = &doc.planned_repo_path {
          pending_outbound_paths.push((doc.doc_id, path.clone()));
        }
      }
    }
  }
  for (doc_id, path) in pending_unmoved_bindings {
    if claimed_effective_paths.insert(path.trim_matches('/').to_string()) {
      effective_link_paths.insert(doc_id, path);
    } else {
      baseline_coordinate_doc_ids.insert(doc_id);
    }
  }
  for (doc_id, path) in pending_outbound_paths {
    if claimed_effective_paths.insert(path.trim_matches('/').to_string()) {
      effective_link_paths.insert(doc_id, path);
    }
  }
  let mut baseline_projection_paths = HashMap::with_capacity(raw.myoxus_docs.len());
  let mut occupied_baseline_paths = HashSet::with_capacity(raw.myoxus_docs.len());
  for doc in &raw.myoxus_docs {
    if let Some(binding) = binding_by_doc.get(&doc.doc_id).copied().filter(|b| !b.tombstone) {
      baseline_projection_paths.insert(doc.doc_id, binding.repo_path.clone());
      occupied_baseline_paths.insert(binding.repo_path.trim_matches('/').to_string());
    }
  }
  for doc in &raw.myoxus_docs {
    if baseline_projection_paths.contains_key(&doc.doc_id) {
      continue;
    }
    if let Some(path) = effective_link_paths.get(&doc.doc_id) {
      let normalized = path.trim_matches('/').to_string();
      if occupied_baseline_paths.insert(normalized) {
        baseline_projection_paths.insert(doc.doc_id, path.clone());
      }
    }
  }

  Ok(EffectivePathCoordinates {
    planned_paths,
    stored_folder_repo_dirs,
    effective_link_paths,
    baseline_projection_paths,
    myoxus_moved_doc_ids,
    git_moved_doc_ids,
    baseline_coordinate_doc_ids,
    baseline_myoxus_paths,
  })
}

/// Detect active bindings whose corresponding Git document moved to a
/// different path in the working tree (by frontmatter `sync_id` or unique
/// plain-Markdown/binary `content_hash`) before projection selection runs.
fn detect_git_moved_doc_paths(
  workspace_id: Uuid,
  bindings: &[GitSyncBinding],
  git_files: &[(String, String)],
  non_markdown_docs: &[loader::LoadedGitDocument],
) -> HashMap<Uuid, String> {
  let parsed: Vec<_> = git_files
    .iter()
    .filter_map(|(path, content)| {
      import::parse_imported_file(path, content)
        .ok()
        .filter(|doc| doc.classification != ImportClassification::ExistingDoc || doc.workspace_id == Some(workspace_id))
    })
    .collect();
  let git_by_sync_id: HashMap<Uuid, &import::ImportedDoc> =
    parsed.iter().filter_map(|g| g.sync_id.map(|sid| (sid, g))).collect();
  let git_by_path: HashMap<&str, &import::ImportedDoc> = parsed.iter().map(|g| (g.repo_path.as_str(), g)).collect();
  let binary_by_path: HashMap<&str, &loader::LoadedGitDocument> = non_markdown_docs
    .iter()
    .map(|doc| (doc.repo_path.as_str(), doc))
    .collect();

  let mut moved = HashMap::new();
  let mut matched_paths = HashSet::new();
  let mut matched_binary_paths = HashSet::new();
  let mut unmatched = Vec::new();
  for binding in bindings.iter().filter(|b| !b.tombstone) {
    if binding.source_format.is_markdown() {
      let matched = git_by_sync_id.get(&binding.sync_id).copied().or_else(|| {
        git_by_path
          .get(binding.repo_path.as_str())
          .copied()
          .filter(|g| g.classification == ImportClassification::NewDoc)
      });
      if let Some(doc) = matched {
        matched_paths.insert(doc.repo_path.as_str());
        if doc.repo_path != binding.repo_path {
          moved.insert(binding.doc_id, doc.repo_path.clone());
        }
      } else {
        unmatched.push(binding);
      }
    } else if let Some(bin) = binary_by_path.get(binding.repo_path.as_str()).copied() {
      matched_binary_paths.insert(bin.repo_path.as_str());
    } else {
      unmatched.push(binding);
    }
  }
  if !unmatched.is_empty() {
    let mut git_hash_counts: HashMap<&str, usize> = HashMap::new();
    for doc in &parsed {
      *git_hash_counts.entry(doc.content_hash.as_str()).or_insert(0) += 1;
    }
    let mut new_by_hash: HashMap<&str, Vec<&import::ImportedDoc>> = HashMap::new();
    for doc in &parsed {
      if doc.classification == ImportClassification::NewDoc && !matched_paths.contains(doc.repo_path.as_str()) {
        new_by_hash.entry(doc.content_hash.as_str()).or_default().push(doc);
      }
    }
    let mut bindings_by_hash: HashMap<&str, Vec<&GitSyncBinding>> = HashMap::new();
    for binding in &unmatched {
      if binding.source_format == GitSyncSourceFormat::Markdown
        && !git_by_path.contains_key(binding.repo_path.as_str())
        && let Some(hash) = binding.content_hash.as_deref()
      {
        bindings_by_hash.entry(hash).or_default().push(binding);
      }
    }
    for (hash, group) in bindings_by_hash {
      if group.len() == 1
        && git_hash_counts.get(hash).copied() == Some(1)
        && let Some(candidates) = new_by_hash.get(hash)
        && candidates.len() == 1
      {
        let binding = group[0];
        let moved_doc = candidates[0];
        if moved_doc.repo_path != binding.repo_path {
          moved.insert(binding.doc_id, moved_doc.repo_path.clone());
        }
      }
    }

    // Non-Markdown unique SHA-256 rename detection.
    let mut bin_hash_counts: HashMap<&str, usize> = HashMap::new();
    for doc in non_markdown_docs {
      *bin_hash_counts.entry(doc.content_hash.as_str()).or_insert(0) += 1;
    }
    let mut unmatched_bin_by_hash: HashMap<&str, Vec<&loader::LoadedGitDocument>> = HashMap::new();
    for doc in non_markdown_docs {
      if !matched_binary_paths.contains(doc.repo_path.as_str()) && doc.supersedes_file_binding_id.is_none() {
        unmatched_bin_by_hash
          .entry(doc.content_hash.as_str())
          .or_default()
          .push(doc);
      }
    }
    let mut non_md_bindings_by_hash: HashMap<&str, Vec<&GitSyncBinding>> = HashMap::new();
    for binding in &unmatched {
      if !binding.source_format.is_markdown()
        && !binary_by_path.contains_key(binding.repo_path.as_str())
        && let Some(hash) = binding.content_hash.as_deref()
      {
        non_md_bindings_by_hash.entry(hash).or_default().push(binding);
      }
    }
    for (hash, group) in non_md_bindings_by_hash {
      if group.len() == 1
        && bin_hash_counts.get(hash).copied() == Some(1)
        && let Some(candidates) = unmatched_bin_by_hash.get(hash)
        && candidates.len() == 1
      {
        let binding = group[0];
        let moved_doc = candidates[0];
        if moved_doc.source_format == binding.source_format && moved_doc.repo_path != binding.repo_path {
          moved.insert(binding.doc_id, moved_doc.repo_path.clone());
        }
      }
    }
  }
  moved
}
