// SPDX-License-Identifier: AGPL-3.0-or-later
//! Bidirectional Git directory <-> Myoxus Organizer hierarchy planner.
//!
//! Pure, deterministic planning shared between outbound path allocation
//! (`export.rs`) and inbound Organizer mutation planning (`runner/planning.rs`
//! and `store/post_push.rs`). Performs zero I/O.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use uuid::Uuid;

use myoxus_domain::git_sync::{GitSyncBinding, GitSyncFileDiagnostic, GitSyncFileDiagnosticKind};

use crate::organizer::{OrganizerLinkType, OrganizerSnapshot, OrganizerSnapshotNode};

use super::export::{GitSyncManifest, GitSyncManifestFolder, GitSyncWriterScope, title_to_slug};
use super::reconcile::ReconcileAction;

/// Normalize a configured `profile.root_path` into path segments (skipping
/// empty segments and `.`).
pub fn normalized_root_segments(root_path: &str) -> Vec<String> {
  root_path
    .trim()
    .trim_matches('/')
    .split('/')
    .filter(|segment| !segment.is_empty() && *segment != ".")
    .map(str::to_string)
    .collect()
}

/// Extract the parent directory segments of `repo_path` beneath `root_path`,
/// preserving the exact Git casing/spelling of every directory segment.
///
/// Examples (for `root_path = "content"`):
/// - `"content/Team/Backend/Runbook.md"` -> `["Team", "Backend"]`
/// - `"content/Runbook.md"` -> `[]`
pub fn relative_parent_dir_segments(root_path: &str, repo_path: &str) -> Vec<String> {
  let root_segments = normalized_root_segments(root_path);
  let mut path_segments: Vec<&str> = repo_path
    .trim()
    .trim_matches('/')
    .split('/')
    .filter(|segment| !segment.is_empty() && *segment != ".")
    .collect();
  if path_segments.is_empty() {
    return Vec::new();
  }
  // Drop the filename segment.
  path_segments.pop();

  let stripped = if !root_segments.is_empty()
    && path_segments.len() >= root_segments.len()
    && path_segments
      .iter()
      .zip(root_segments.iter())
      .all(|(left, right)| left.eq_ignore_ascii_case(right))
  {
    &path_segments[root_segments.len()..]
  } else if root_segments.is_empty() {
    &path_segments[..]
  } else {
    // Path outside configured root has no relative parent directory under root.
    return Vec::new();
  };

  stripped.iter().map(|segment| (*segment).to_string()).collect()
}

/// Returns `true` when `repo_path` resides in at least one subdirectory under
/// `root_path` (i.e. not directly at the root directory).
pub fn has_parent_subfolder(root_path: &str, repo_path: &str) -> bool {
  !relative_parent_dir_segments(root_path, repo_path).is_empty()
}

/// Canonical slug/case-normalized path signature used to detect whether
/// independent moves on Myoxus and Git converged to the same logical target
/// (e.g. `content/archive/alpha.md` vs `content/Archive/Alpha.md`).
pub fn canonical_path_signature(repo_path: &str) -> String {
  let segments: Vec<&str> = repo_path
    .trim()
    .trim_matches('/')
    .split('/')
    .filter(|segment| !segment.is_empty() && *segment != ".")
    .collect();
  let Some((filename, dirs)) = segments.split_last() else {
    return String::new();
  };
  let mut normalized: Vec<String> = dirs.iter().map(|dir| title_to_slug(dir)).collect();
  let normalized_file = match filename.rsplit_once('.') {
    Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => {
      format!("{}.{}", title_to_slug(stem), ext.to_ascii_lowercase())
    }
    _ => title_to_slug(filename),
  };
  normalized.push(normalized_file);
  normalized.join("/")
}

/// Returns `true` when two repository paths denote the same canonical target
/// regardless of directory/filename casing or slug punctuation.
pub fn canonical_paths_equivalent(left: &str, right: &str) -> bool {
  canonical_path_signature(left) == canonical_path_signature(right)
}

/// Extract an `organizer_id -> repo_dir` lookup map from an optional previous
/// sync manifest.
pub fn folder_repo_dir_map_from_manifest(manifest: Option<&GitSyncManifest>) -> HashMap<String, String> {
  let Some(manifest) = manifest else {
    return HashMap::new();
  };
  manifest
    .folders
    .iter()
    .filter_map(|folder| {
      folder
        .repo_dir
        .as_deref()
        .map(|dir| dir.trim().trim_matches('/'))
        .filter(|dir| !dir.is_empty())
        .map(|dir| (folder.organizer_id.clone(), dir.to_string()))
    })
    .collect()
}

/// Derive a `folder_id -> repo_dir` map preserving original Git directory
/// casing from `existing_manifest_dirs` plus active non-tombstoned `bindings`
/// aligned against `organizer_snapshot`.
///
/// Matches directory segments prefix-by-prefix from the Organizer root down to
/// the first slug mismatch (recording each matched ancestor folder's original
/// Git spelling instead of discarding the whole ancestor chain when a deeper
/// subfolder was renamed or moved), keeping both `GitToMyoxus` pull-only runs
/// and conflict resolution folder casing stable without a prior manifest.
pub fn derive_folder_repo_dirs_from_bindings(
  root_path: &str,
  organizer_snapshot: &OrganizerSnapshot,
  document_ids_by_external_key: &HashMap<String, Uuid>,
  bindings: &[GitSyncBinding],
  existing_manifest_dirs: &HashMap<String, String>,
) -> HashMap<String, String> {
  let mut lookup = document_ids_by_external_key.clone();
  let mut active_bindings: Vec<&GitSyncBinding> = bindings.iter().filter(|binding| !binding.tombstone).collect();
  active_bindings.sort_by(|left, right| {
    left
      .repo_path
      .cmp(&right.repo_path)
      .then_with(|| left.id.cmp(&right.id))
  });
  for binding in &active_bindings {
    lookup.entry(binding.doc_id.to_string()).or_insert(binding.doc_id);
  }
  let org_proj = super::projection::project_organizer(organizer_snapshot, &lookup);
  let folder_names_by_id: HashMap<&str, &str> = org_proj
    .folders
    .iter()
    .filter_map(|folder| {
      folder
        .path
        .last()
        .map(|name| (folder.organizer_id.as_str(), name.as_str()))
    })
    .collect();

  // Keep only manifest spellings whose final directory segment still matches
  // the folder's current Organizer name slug so a stale manifest entry (e.g.
  // after a pull-only rename) cannot shadow a valid active-binding spelling.
  // Preserve entries whose `folder_id` is not yet present in `organizer_snapshot`
  // (e.g. newly planned folders passed via `extra_folder_repo_dirs` during
  // conflict resolution).
  let mut folder_repo_dirs: HashMap<String, String> = existing_manifest_dirs
    .iter()
    .filter(|(folder_id, dir)| match folder_names_by_id.get(folder_id.as_str()) {
      Some(name) => dir
        .rsplit('/')
        .next()
        .is_some_and(|last| !last.is_empty() && title_to_slug(last) == title_to_slug(name)),
      None => true,
    })
    .map(|(folder_id, dir)| (folder_id.clone(), dir.clone()))
    .collect();
  for binding in active_bindings {
    let Some(placement) = org_proj.documents.get(&binding.doc_id) else {
      continue;
    };
    let dir_segments = relative_parent_dir_segments(root_path, &binding.repo_path);
    let mut prefix = Vec::with_capacity(dir_segments.len());
    for ((folder_id, folder_name), seg) in placement
      .folder_ids
      .iter()
      .zip(placement.folder_names.iter())
      .zip(dir_segments.iter())
    {
      if title_to_slug(seg) != title_to_slug(folder_name) {
        break;
      }
      prefix.push(seg.clone());
      folder_repo_dirs
        .entry(folder_id.clone())
        .or_insert_with(|| prefix.join("/"));
    }
  }
  folder_repo_dirs
}

/// Shared canonical folder-directory resolver used by outbound path planning
/// (`export::plan_document_paths_with_folder_dirs`) and manifest projection.
///
/// Preserves the established Git directory spelling (`repo_dir` segment) of
/// imported mixed-case folders (e.g. `"Team"`) so new Myoxus documents created
/// inside `"Team"` land under `content/Team/` rather than splitting into
/// `content/team/`. Whenever a folder's Organizer name is genuinely renamed to
/// a different slug (e.g. `"Team"` -> `"Engineering"`), the stale `repo_dir`
/// segment is retired and the new slug takes effect.
pub fn resolve_folder_directory_segments(
  folder_ids: &[String],
  folder_names: &[String],
  stored_repo_dirs: &HashMap<String, String>,
) -> Vec<String> {
  folder_names
    .iter()
    .enumerate()
    .map(|(index, name)| {
      let current_slug = title_to_slug(name);
      if let Some(folder_id) = folder_ids.get(index)
        && let Some(stored_dir) = stored_repo_dirs.get(folder_id)
        && let Some(stored_segment) = stored_dir.rsplit('/').next().filter(|seg| !seg.is_empty())
        && title_to_slug(stored_segment) == current_slug
      {
        return stored_segment.to_string();
      }
      current_slug
    })
    .collect()
}

/// Compute `repo_dir` strings for every folder in `folders`, preserving any
/// established Git directory spelling whose slug still matches the folder's
/// current Organizer name.
pub fn populate_manifest_folder_repo_dirs(
  folders: &mut [GitSyncManifestFolder],
  stored_repo_dirs: &HashMap<String, String>,
) {
  for folder in folders {
    let segments = resolve_folder_directory_segments(&folder.organizer_path, &folder.path, stored_repo_dirs);
    if !segments.is_empty() {
      folder.repo_dir = Some(segments.join("/"));
    }
  }
}

/// Deterministic Organizer folder ID derived from workspace, logical parent,
/// and canonical segment slug, avoiding collisions with existing row IDs.
pub fn deterministic_folder_id(
  workspace_id: Uuid,
  parent_folder_id: Option<&str>,
  segment_slug: &str,
  used_ids: &HashSet<String>,
) -> String {
  let parent = parent_folder_id.unwrap_or("");
  let base_key = format!("git-sync-folder:{parent}:{segment_slug}");
  let candidate = Uuid::new_v5(&workspace_id, base_key.as_bytes()).to_string();
  if !used_ids.contains(&candidate) {
    return candidate;
  }
  for suffix in 1u32.. {
    let salted = format!("{base_key}#{suffix}");
    let candidate = Uuid::new_v5(&workspace_id, salted.as_bytes()).to_string();
    if !used_ids.contains(&candidate) {
      return candidate;
    }
  }
  unreachable!("u32 suffix space exhausted")
}

/// Deterministic Organizer doc-link row ID derived from workspace and doc_id.
pub fn deterministic_doc_entry_id(workspace_id: Uuid, doc_id: Uuid, used_ids: &HashSet<String>) -> String {
  let base_key = format!("git-sync-doc-link:{doc_id}");
  let candidate = Uuid::new_v5(&workspace_id, base_key.as_bytes()).to_string();
  if !used_ids.contains(&candidate) {
    return candidate;
  }
  for suffix in 1u32.. {
    let salted = format!("{base_key}#{suffix}");
    let candidate = Uuid::new_v5(&workspace_id, salted.as_bytes()).to_string();
    if !used_ids.contains(&candidate) {
      return candidate;
    }
  }
  unreachable!("u32 suffix space exhausted")
}

/// Folder creation operation ordered strictly parent-before-child.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedOrganizerFolderCreate {
  pub folder_id: String,
  pub parent_folder_id: Option<String>,
  pub name: String,
  /// Git directory path relative to `profile.root_path` (e.g. `"Team/Backend"`).
  pub repo_dir: String,
}

/// Document link mutation in `db$<workspace_id>$folders`.
///
/// Per Myoxus Organizer invariants (`OrganizerInconsistencyKind::EntryAtRoot`),
/// `OrganizerLinkType::Doc` rows always live inside a folder (`parent_folder_id`
/// is always a concrete folder ID). Moving a document to workspace root removes
/// its folder link (`Delete`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreparedOrganizerDocLinkMutation {
  Create {
    entry_id: String,
    doc_id: Uuid,
    external_id: String,
    parent_folder_id: String,
  },
  Move {
    existing_entry_id: String,
    doc_id: Uuid,
    external_id: String,
    target_parent_folder_id: String,
  },
  Delete {
    doc_id: Uuid,
    external_id: String,
  },
}

/// Guarded empty-folder tombstone ordered strictly child-before-parent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedOrganizerFolderDelete {
  pub folder_id: String,
}

/// Pure, transactional Organizer mutation plan carried on
/// [`super::finalization::GitSyncRunFinalizationDraft`] and committed atomically
/// inside `commit_post_push`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PreparedOrganizerPlan {
  /// Organizer snapshot revision observed during planning.
  pub expected_organizer_revision: String,
  /// Folder creates in strict parent-before-child topological order.
  pub folder_creates: Vec<PreparedOrganizerFolderCreate>,
  /// Document link creates, reparents, and removals.
  pub doc_link_mutations: Vec<PreparedOrganizerDocLinkMutation>,
  /// Guarded empty-folder prunes in strict child-before-parent order.
  pub folder_deletes: Vec<PreparedOrganizerFolderDelete>,
  /// Updated `organizer_id -> repo_dir` map covering existing + created folders.
  pub folder_repo_dirs: BTreeMap<String, String>,
  /// Number of folders created or pruned in this run (`git_sync_runs.folders_synced`).
  pub folders_synced: i32,
}

impl PreparedOrganizerPlan {
  pub fn is_empty(&self) -> bool {
    self.folder_creates.is_empty() && self.doc_link_mutations.is_empty() && self.folder_deletes.is_empty()
  }

  /// Validate structural ordering and non-duplication invariants before
  /// submission to `commit_post_push`.
  pub fn validate(&self) -> Result<(), String> {
    if self.folders_synced < 0 {
      return Err("organizer plan has negative folders_synced counter".to_string());
    }
    let mut created_ids = HashSet::new();
    for create in &self.folder_creates {
      if create.folder_id.trim().is_empty() || create.name.trim().is_empty() {
        return Err("organizer folder create has empty id or name".to_string());
      }
      if !created_ids.insert(create.folder_id.as_str()) {
        return Err(format!("duplicate organizer folder create {}", create.folder_id));
      }
    }
    // Verify parent-before-child ordering for newly created folder chains.
    let mut seen_so_far = HashSet::new();
    for create in &self.folder_creates {
      if let Some(parent_id) = create.parent_folder_id.as_deref()
        && created_ids.contains(parent_id)
        && !seen_so_far.contains(parent_id)
      {
        return Err(format!(
          "organizer folder {} appears before its newly created parent {}",
          create.folder_id, parent_id
        ));
      }
      seen_so_far.insert(create.folder_id.as_str());
    }
    let mut deleted_ids = HashSet::new();
    for delete in &self.folder_deletes {
      if delete.folder_id.trim().is_empty() {
        return Err("organizer folder delete has empty folder_id".to_string());
      }
      if created_ids.contains(delete.folder_id.as_str()) {
        return Err(format!(
          "organizer folder {} is both created and deleted in one plan",
          delete.folder_id
        ));
      }
      if !deleted_ids.insert(delete.folder_id.as_str()) {
        return Err(format!("duplicate organizer folder delete {}", delete.folder_id));
      }
    }
    let mut mutated_docs = HashSet::new();
    for mutation in &self.doc_link_mutations {
      let (doc_id, external_id) = match mutation {
        PreparedOrganizerDocLinkMutation::Create {
          entry_id,
          doc_id,
          external_id,
          parent_folder_id,
        } => {
          if entry_id.trim().is_empty() || parent_folder_id.trim().is_empty() {
            return Err(format!("organizer link create for doc {doc_id} has empty id or parent"));
          }
          if deleted_ids.contains(parent_folder_id.as_str()) {
            return Err(format!(
              "organizer link create for doc {doc_id} targets deleted folder {parent_folder_id}"
            ));
          }
          (*doc_id, external_id.as_str())
        }
        PreparedOrganizerDocLinkMutation::Move {
          existing_entry_id,
          doc_id,
          external_id,
          target_parent_folder_id,
        } => {
          if existing_entry_id.trim().is_empty() || target_parent_folder_id.trim().is_empty() {
            return Err(format!("organizer link move for doc {doc_id} has empty id or target"));
          }
          if deleted_ids.contains(target_parent_folder_id.as_str()) {
            return Err(format!(
              "organizer link move for doc {doc_id} targets deleted folder {target_parent_folder_id}"
            ));
          }
          (*doc_id, external_id.as_str())
        }
        PreparedOrganizerDocLinkMutation::Delete { doc_id, external_id } => (*doc_id, external_id.as_str()),
      };
      if external_id.trim().is_empty() {
        return Err(format!(
          "organizer link mutation for doc {doc_id} has empty external_id"
        ));
      }
      if !mutated_docs.insert(doc_id) {
        return Err(format!("duplicate organizer link mutation for doc {doc_id}"));
      }
    }
    Ok(())
  }
}

/// One inbound document participating in Organizer hierarchy planning.
#[derive(Debug, Clone)]
pub struct InboundOrganizerDocument {
  pub doc_id: Uuid,
  pub binding_id: Uuid,
  pub external_id: String,
  pub action: ReconcileAction,
  pub repo_path: Option<String>,
}

/// Resolved Organizer placement for an inbound document after planning.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedInboundPlacement {
  pub doc_id: Uuid,
  pub organizer_entry_id: Option<String>,
  pub folder_ids: Vec<String>,
  pub folder_names: Vec<String>,
}

/// Fail-closed ambiguity record when two active sibling Organizer folders
/// collide on the same name or slug for an inbound Git path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AmbiguousFolderFailure {
  pub doc_id: Uuid,
  pub binding_id: Uuid,
  pub repo_path: String,
  pub segment: String,
  pub candidate_folder_ids: Vec<String>,
  pub message: String,
}

/// Complete input to [`plan_inbound_organizer_mutations`].
pub struct InboundOrganizerPlanInput<'a> {
  pub workspace_id: Uuid,
  pub root_path: &'a str,
  pub organizer_snapshot: &'a OrganizerSnapshot,
  pub previous_manifest: Option<&'a GitSyncManifest>,
  pub documents: &'a [InboundOrganizerDocument],
  /// All surviving Git repository paths beneath `root_path` (documents + files)
  /// so empty-folder pruning can verify a directory is truly absent in Git.
  pub surviving_git_paths: &'a [String],
  /// Organizer folder IDs that own a non-empty `workspace_overview_documents`
  /// intro document (never pruned).
  pub non_empty_overview_folder_ids: &'a HashSet<String>,
  /// Writer scope fences (folders overlapping any fence are never pruned).
  pub writer_scope: &'a GitSyncWriterScope,
  /// Strictly disables empty-folder pruning while a partial sync session has
  /// remaining batches.
  pub partial_has_more: bool,
}

/// Pure planning result returned by [`plan_inbound_organizer_mutations`].
#[derive(Debug, Clone)]
pub struct InboundOrganizerPlanOutput {
  pub plan: PreparedOrganizerPlan,
  pub resolved_placements: HashMap<Uuid, ResolvedInboundPlacement>,
  pub ambiguous_documents: Vec<AmbiguousFolderFailure>,
  pub diagnostics: Vec<GitSyncFileDiagnostic>,
}

#[derive(Debug, Clone)]
struct FolderNodeState {
  id: String,
  parent_id: Option<String>,
  name: String,
  child_folder_ids: BTreeSet<String>,
  /// Local `OrganizerLinkType::Doc` links (`entry_id -> external_id`).
  doc_links: BTreeMap<String, String>,
  /// Count of non-doc or cross-workspace Organizer children (`database`,
  /// `collection`, `tag`, `workspace`, `folder_link`, etc.).
  non_doc_entries: usize,
  /// True when this folder existed in `organizer_snapshot` before this run.
  pre_existing: bool,
}

fn index_organizer_tree(
  workspace_id: Uuid,
  nodes: &[OrganizerSnapshotNode],
  logical_parent: Option<&str>,
  folders: &mut BTreeMap<String, FolderNodeState>,
  root_folder_ids: &mut BTreeSet<String>,
  doc_links_by_ext: &mut HashMap<String, Vec<(String, String)>>,
  used_ids: &mut HashSet<String>,
) {
  for node in nodes {
    used_ids.insert(node.row.id.clone());
    if node.row.is_workspace_root() {
      index_organizer_tree(
        workspace_id,
        &node.children,
        logical_parent,
        folders,
        root_folder_ids,
        doc_links_by_ext,
        used_ids,
      );
      continue;
    }
    if node.row.is_folder() {
      let id = node.row.id.clone();
      let parent = logical_parent.map(str::to_string);
      if let Some(parent_id) = &parent {
        if let Some(parent_state) = folders.get_mut(parent_id) {
          parent_state.child_folder_ids.insert(id.clone());
        }
      } else {
        root_folder_ids.insert(id.clone());
      }
      folders.insert(
        id.clone(),
        FolderNodeState {
          id: id.clone(),
          parent_id: parent,
          name: node.row.data.clone(),
          child_folder_ids: BTreeSet::new(),
          doc_links: BTreeMap::new(),
          non_doc_entries: 0,
          pre_existing: true,
        },
      );
      index_organizer_tree(
        workspace_id,
        &node.children,
        Some(&id),
        folders,
        root_folder_ids,
        doc_links_by_ext,
        used_ids,
      );
      continue;
    }

    let Some(parent_id) = logical_parent else {
      continue;
    };
    let is_local_doc = node.row.link_type() == Ok(OrganizerLinkType::Doc)
      && node.row.effective_target_workspace_id(workspace_id) == workspace_id;
    if let Some(parent_state) = folders.get_mut(parent_id) {
      if is_local_doc {
        parent_state
          .doc_links
          .insert(node.row.id.clone(), node.row.data.clone());
        doc_links_by_ext
          .entry(node.row.data.clone())
          .or_default()
          .push((node.row.id.clone(), parent_id.to_string()));
      } else {
        parent_state.non_doc_entries += 1;
      }
    }
  }
}

fn folder_ancestor_chain(folder_id: &str, folders: &BTreeMap<String, FolderNodeState>) -> (Vec<String>, Vec<String>) {
  let mut ids = Vec::new();
  let mut names = Vec::new();
  let mut current = Some(folder_id);
  let mut seen = HashSet::new();
  while let Some(id) = current {
    if !seen.insert(id) {
      break;
    }
    let Some(state) = folders.get(id) else {
      break;
    };
    ids.push(state.id.clone());
    names.push(state.name.clone());
    current = state.parent_id.as_deref();
  }
  ids.reverse();
  names.reverse();
  (ids, names)
}

fn folder_intersects_writer_scope(
  root_path: &str,
  relative_dir_segments: &[String],
  writer_scope: &GitSyncWriterScope,
) -> bool {
  if relative_dir_segments.is_empty() {
    return false;
  }
  let mut full_segments = normalized_root_segments(root_path);
  full_segments.extend(relative_dir_segments.iter().cloned());
  let full_dir = full_segments.join("/");
  if writer_scope.excludes(&full_dir).unwrap_or(true) {
    return true;
  }
  let dir_prefix = format!("{}/", full_dir.to_lowercase());
  writer_scope.exclusions().iter().any(|exclusion| {
    let fence = exclusion.repo_path.as_str().to_lowercase();
    fence == full_dir.to_lowercase() || fence.starts_with(&dir_prefix)
  })
}

/// Plan deterministic inbound Organizer folder creates, document link creates /
/// reparents / removals, and guarded empty-folder pruning.
///
/// Resolution order per directory segment under `current_parent`:
/// 1. Exact case-insensitive name match among active Organizer siblings
///    (fails closed on >1 match).
/// 2. Preserved `previous_manifest.folders` `repo_dir` or `title_to_slug` match
///    among active Organizer siblings (fails closed on >1 match).
/// 3. Create missing folder in parent-before-child order (committed only after
///    the entire parent chain resolves without ambiguity).
pub fn plan_inbound_organizer_mutations(input: &InboundOrganizerPlanInput<'_>) -> InboundOrganizerPlanOutput {
  let mut folders: BTreeMap<String, FolderNodeState> = BTreeMap::new();
  let mut root_folder_ids: BTreeSet<String> = BTreeSet::new();
  let mut doc_links_by_ext: HashMap<String, Vec<(String, String)>> = HashMap::new();
  let mut used_ids: HashSet<String> = HashSet::new();

  index_organizer_tree(
    input.workspace_id,
    &input.organizer_snapshot.roots,
    None,
    &mut folders,
    &mut root_folder_ids,
    &mut doc_links_by_ext,
    &mut used_ids,
  );

  // Seed established repo_dir spellings from previous manifest for folders that
  // still exist with matching slug.
  let manifest_repo_dirs = folder_repo_dir_map_from_manifest(input.previous_manifest);
  // Authoritative `folder_id -> repo_dir` map containing ONLY spellings grounded
  // in `previous_manifest` or inbound Git paths resolved in this run. Keeping
  // synthetic `title_to_slug` fallbacks out of `plan.folder_repo_dirs` ensures
  // callers merging active-binding spellings (e.g. folders created during
  // conflict resolution prior to a manifest refresh) never get downgraded to
  // lowercase slugs.
  let mut explicit_folder_repo_dirs: BTreeMap<String, String> = manifest_repo_dirs
    .iter()
    .filter(|(id, dir)| {
      folders.get(id.as_str()).is_some_and(|folder| {
        dir
          .rsplit('/')
          .next()
          .is_some_and(|last| !last.is_empty() && title_to_slug(last) == title_to_slug(&folder.name))
      })
    })
    .map(|(id, dir)| (id.clone(), dir.clone()))
    .collect();
  let mut folder_repo_dirs: BTreeMap<String, String> = BTreeMap::new();
  for folder_id in folders.keys() {
    let (chain_ids, chain_names) = folder_ancestor_chain(folder_id, &folders);
    let segments = resolve_folder_directory_segments(&chain_ids, &chain_names, &manifest_repo_dirs);
    if !segments.is_empty() {
      folder_repo_dirs.insert(folder_id.clone(), segments.join("/"));
    }
  }

  let mut plan = PreparedOrganizerPlan {
    expected_organizer_revision: input.organizer_snapshot.revision.clone(),
    folder_creates: Vec::new(),
    doc_link_mutations: Vec::new(),
    folder_deletes: Vec::new(),
    folder_repo_dirs: BTreeMap::new(),
    folders_synced: 0,
  };
  let mut resolved_placements: HashMap<Uuid, ResolvedInboundPlacement> = HashMap::new();
  let mut ambiguous_documents: Vec<AmbiguousFolderFailure> = Vec::new();
  let mut diagnostics: Vec<GitSyncFileDiagnostic> = Vec::new();
  // Only folders that actually lost an inbound document link (or a pruned
  // child folder) in this run are eligible for empty-folder pruning, so empty
  // Myoxus folders and Myoxus-emptied folders are never destroyed.
  let mut prunable_folder_ids: HashSet<String> = HashSet::new();

  // Deterministic ordering across documents.
  let mut ordered_docs: Vec<&InboundOrganizerDocument> = input.documents.iter().collect();
  ordered_docs.sort_by(|left, right| {
    left
      .repo_path
      .as_deref()
      .unwrap_or("")
      .cmp(right.repo_path.as_deref().unwrap_or(""))
      .then_with(|| left.doc_id.cmp(&right.doc_id))
  });

  for doc in ordered_docs {
    match doc.action {
      ReconcileAction::DeleteInMyoxus => {
        if let Some(entries) = doc_links_by_ext.remove(&doc.external_id) {
          for (entry_id, parent_id) in entries {
            if let Some(parent_state) = folders.get_mut(&parent_id) {
              parent_state.doc_links.remove(&entry_id);
              prunable_folder_ids.insert(parent_id);
            }
          }
          plan.doc_link_mutations.push(PreparedOrganizerDocLinkMutation::Delete {
            doc_id: doc.doc_id,
            external_id: doc.external_id.clone(),
          });
        }
      }
      ReconcileAction::CreateInMyoxus | ReconcileAction::MoveInMyoxus | ReconcileAction::PullAndMoveInMyoxus => {
        let Some(repo_path) = doc.repo_path.as_deref() else {
          continue;
        };
        let dir_segments = relative_parent_dir_segments(input.root_path, repo_path);

        // Validate and plan the full directory chain before mutating `folders`,
        // so a deeper ambiguous segment never leaves orphan ancestor creates.
        let mut current_parent: Option<String> = None;
        let mut resolved_chain_ids: Vec<String> = Vec::new();
        let mut resolved_chain_names: Vec<String> = Vec::new();
        let mut pending_creates: Vec<PreparedOrganizerFolderCreate> = Vec::new();
        let mut pending_repo_dirs: Vec<(String, String)> = Vec::new();
        let mut temp_used_ids = used_ids.clone();
        let mut ambiguity: Option<AmbiguousFolderFailure> = None;
        let mut cumulative_segments: Vec<String> = Vec::new();

        for segment in &dir_segments {
          cumulative_segments.push(segment.clone());
          let cumulative_repo_dir = cumulative_segments.join("/");
          let segment_slug = title_to_slug(segment);

          // Collect active sibling folder IDs under `current_parent`.
          let sibling_ids: Vec<String> = match current_parent.as_deref() {
            None => root_folder_ids.iter().cloned().collect(),
            Some(pid) => folders
              .get(pid)
              .map(|f| f.child_folder_ids.iter().cloned().collect())
              .unwrap_or_default(),
          };

          // 1. Collect all active siblings colliding on canonical slug or manifest repo_dir
          //    as well as exact case-insensitive name matches (Unicode lowercase).
          let segment_lower = segment.to_lowercase();
          let cumulative_repo_dir_lower = cumulative_repo_dir.to_lowercase();
          let exact_matches: Vec<String> = sibling_ids
            .iter()
            .filter(|sid| {
              folders
                .get(sid.as_str())
                .is_some_and(|f| f.name.to_lowercase() == segment_lower)
            })
            .cloned()
            .collect();

          let slug_matches: Vec<String> = sibling_ids
            .iter()
            .filter(|sid| {
              let Some(folder) = folders.get(sid.as_str()) else {
                return false;
              };
              let name_slug_match = title_to_slug(&folder.name) == segment_slug;
              let repo_dir_match = folder_repo_dirs
                .get(sid.as_str())
                .and_then(|dir| dir.rsplit('/').next())
                .is_some_and(|last| last.to_lowercase() == segment_lower);
              name_slug_match || repo_dir_match
            })
            .cloned()
            .collect();

          let manifest_pinned: Vec<String> = slug_matches
            .iter()
            .filter(|sid| {
              explicit_folder_repo_dirs
                .get(sid.as_str())
                .is_some_and(|dir| dir.to_lowercase() == cumulative_repo_dir_lower)
            })
            .cloned()
            .collect();

          if exact_matches.len() > 1 {
            let message = format!(
              "ambiguous sibling Organizer folders ({}) match directory segment `{segment}` for `{repo_path}`",
              exact_matches.join(", ")
            );
            ambiguity = Some(AmbiguousFolderFailure {
              doc_id: doc.doc_id,
              binding_id: doc.binding_id,
              repo_path: repo_path.to_string(),
              segment: segment.clone(),
              candidate_folder_ids: exact_matches,
              message,
            });
            break;
          }

          if slug_matches.len() > 1 {
            if manifest_pinned.len() == 1 {
              let matched_id = manifest_pinned.into_iter().next().unwrap();
              let name = folders[&matched_id].name.clone();
              pending_repo_dirs.push((matched_id.clone(), cumulative_repo_dir));
              resolved_chain_ids.push(matched_id.clone());
              resolved_chain_names.push(name);
              current_parent = Some(matched_id);
              continue;
            }
            let message = format!(
              "ambiguous sibling Organizer folders ({}) collide on slug `{segment_slug}` for `{repo_path}`",
              slug_matches.join(", ")
            );
            ambiguity = Some(AmbiguousFolderFailure {
              doc_id: doc.doc_id,
              binding_id: doc.binding_id,
              repo_path: repo_path.to_string(),
              segment: segment.clone(),
              candidate_folder_ids: slug_matches,
              message,
            });
            break;
          }

          if let Some(matched_id) = exact_matches
            .into_iter()
            .next()
            .or_else(|| slug_matches.into_iter().next())
          {
            let name = folders[&matched_id].name.clone();
            pending_repo_dirs.push((matched_id.clone(), cumulative_repo_dir));
            resolved_chain_ids.push(matched_id.clone());
            resolved_chain_names.push(name);
            current_parent = Some(matched_id);
            continue;
          }

          // 3. Plan a new folder create under `current_parent`.
          let new_folder_id = deterministic_folder_id(
            input.workspace_id,
            current_parent.as_deref(),
            &segment_slug,
            &temp_used_ids,
          );
          temp_used_ids.insert(new_folder_id.clone());
          pending_creates.push(PreparedOrganizerFolderCreate {
            folder_id: new_folder_id.clone(),
            parent_folder_id: current_parent.clone(),
            name: segment.clone(),
            repo_dir: cumulative_repo_dir.clone(),
          });
          pending_repo_dirs.push((new_folder_id.clone(), cumulative_repo_dir));
          resolved_chain_ids.push(new_folder_id.clone());
          resolved_chain_names.push(segment.clone());
          current_parent = Some(new_folder_id);
        }

        if let Some(failure) = ambiguity {
          diagnostics.push(GitSyncFileDiagnostic {
            repo_path: failure.repo_path.clone(),
            kind: GitSyncFileDiagnosticKind::AmbiguousFolder,
            message: failure.message.clone(),
            detected_mime: None,
          });
          ambiguous_documents.push(failure);
          continue;
        }

        // Commit validated folder creates into in-memory state.
        for create in pending_creates {
          used_ids.insert(create.folder_id.clone());
          if let Some(parent_id) = &create.parent_folder_id {
            if let Some(parent_state) = folders.get_mut(parent_id) {
              parent_state.child_folder_ids.insert(create.folder_id.clone());
            }
          } else {
            root_folder_ids.insert(create.folder_id.clone());
          }
          folders.insert(
            create.folder_id.clone(),
            FolderNodeState {
              id: create.folder_id.clone(),
              parent_id: create.parent_folder_id.clone(),
              name: create.name.clone(),
              child_folder_ids: BTreeSet::new(),
              doc_links: BTreeMap::new(),
              non_doc_entries: 0,
              pre_existing: false,
            },
          );
          plan.folder_creates.push(create);
        }
        for (folder_id, repo_dir) in pending_repo_dirs {
          explicit_folder_repo_dirs.entry(folder_id.clone()).or_insert_with(|| {
            folder_repo_dirs.insert(folder_id, repo_dir.clone());
            repo_dir
          });
        }

        // Plan document link placement.
        let target_parent_folder_id = current_parent;
        let existing_links = doc_links_by_ext.get(&doc.external_id).cloned().unwrap_or_default();
        let resolved_entry_id = match (target_parent_folder_id, existing_links.first().cloned()) {
          (Some(target_folder), Some((existing_entry_id, current_parent_id))) => {
            if current_parent_id == target_folder {
              Some(existing_entry_id)
            } else {
              if let Some(old_parent) = folders.get_mut(&current_parent_id) {
                old_parent.doc_links.remove(&existing_entry_id);
                prunable_folder_ids.insert(current_parent_id);
              }
              if let Some(new_parent) = folders.get_mut(&target_folder) {
                new_parent
                  .doc_links
                  .insert(existing_entry_id.clone(), doc.external_id.clone());
              }
              doc_links_by_ext.insert(
                doc.external_id.clone(),
                vec![(existing_entry_id.clone(), target_folder.clone())],
              );
              plan.doc_link_mutations.push(PreparedOrganizerDocLinkMutation::Move {
                existing_entry_id: existing_entry_id.clone(),
                doc_id: doc.doc_id,
                external_id: doc.external_id.clone(),
                target_parent_folder_id: target_folder,
              });
              Some(existing_entry_id)
            }
          }
          (Some(target_folder), None) => {
            let entry_id = deterministic_doc_entry_id(input.workspace_id, doc.doc_id, &used_ids);
            used_ids.insert(entry_id.clone());
            if let Some(new_parent) = folders.get_mut(&target_folder) {
              new_parent.doc_links.insert(entry_id.clone(), doc.external_id.clone());
            }
            doc_links_by_ext.insert(doc.external_id.clone(), vec![(entry_id.clone(), target_folder.clone())]);
            plan.doc_link_mutations.push(PreparedOrganizerDocLinkMutation::Create {
              entry_id: entry_id.clone(),
              doc_id: doc.doc_id,
              external_id: doc.external_id.clone(),
              parent_folder_id: target_folder,
            });
            Some(entry_id)
          }
          (None, Some(_)) => {
            // Moved to workspace root: remove Organizer folder links so we
            // never leave a doc link inside its old folder or violate EntryAtRoot.
            if let Some(entries) = doc_links_by_ext.remove(&doc.external_id) {
              for (entry_id, parent_id) in entries {
                if let Some(parent_state) = folders.get_mut(&parent_id) {
                  parent_state.doc_links.remove(&entry_id);
                  prunable_folder_ids.insert(parent_id);
                }
              }
            }
            plan.doc_link_mutations.push(PreparedOrganizerDocLinkMutation::Delete {
              doc_id: doc.doc_id,
              external_id: doc.external_id.clone(),
            });
            None
          }
          (None, None) => None,
        };

        resolved_placements.insert(
          doc.doc_id,
          ResolvedInboundPlacement {
            doc_id: doc.doc_id,
            organizer_entry_id: resolved_entry_id,
            folder_ids: resolved_chain_ids,
            folder_names: resolved_chain_names,
          },
        );
      }
      _ => {}
    }
  }

  // Guarded empty-folder pruning (bottom-up, deepest folders first).
  if !input.partial_has_more
    && let Some(prev_manifest) = input.previous_manifest
  {
    let manifest_folder_ids: HashSet<&str> = prev_manifest.folders.iter().map(|f| f.organizer_id.as_str()).collect();

    // Collect canonical slugified directory prefixes of all surviving Git paths.
    let mut surviving_dir_prefixes: HashSet<String> = HashSet::new();
    for path in input.surviving_git_paths {
      let segs = relative_parent_dir_segments(input.root_path, path);
      let mut slug_prefix = Vec::with_capacity(segs.len());
      for seg in segs {
        slug_prefix.push(title_to_slug(&seg));
        surviving_dir_prefixes.insert(slug_prefix.join("/"));
      }
    }

    // Order pre-existing folders deepest-first, tie-breaking deterministically by ID.
    let mut candidates: Vec<(usize, String)> = folders
      .values()
      .filter(|f| f.pre_existing && manifest_folder_ids.contains(f.id.as_str()))
      .map(|f| {
        let (chain, _) = folder_ancestor_chain(&f.id, &folders);
        (chain.len(), f.id.clone())
      })
      .collect();
    candidates.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));

    for (_, folder_id) in candidates {
      if !prunable_folder_ids.contains(&folder_id) {
        continue;
      }
      let Some(state) = folders.get(&folder_id) else {
        continue;
      };
      if !state.child_folder_ids.is_empty() || !state.doc_links.is_empty() || state.non_doc_entries > 0 {
        continue;
      }
      if input.non_empty_overview_folder_ids.contains(&folder_id) {
        continue;
      }

      let (_, chain_names) = folder_ancestor_chain(&folder_id, &folders);
      let canonical_dir_key = chain_names
        .iter()
        .map(|name| title_to_slug(name))
        .collect::<Vec<_>>()
        .join("/");
      let stored_dir_key = folder_repo_dirs
        .get(&folder_id)
        .map(|dir| dir.split('/').map(title_to_slug).collect::<Vec<_>>().join("/"));
      if surviving_dir_prefixes.contains(&canonical_dir_key)
        || stored_dir_key
          .as_deref()
          .is_some_and(|key| surviving_dir_prefixes.contains(key))
      {
        continue;
      }

      let scope_segments: Vec<String> = folder_repo_dirs
        .get(&folder_id)
        .map(|dir| dir.split('/').map(str::to_string).collect())
        .unwrap_or_else(|| chain_names.iter().map(|name| title_to_slug(name)).collect());
      if folder_intersects_writer_scope(input.root_path, &scope_segments, input.writer_scope) {
        continue;
      }

      // All 6 guards passed: prune this empty folder and detach from its parent.
      let parent_id = state.parent_id.clone();
      folders.remove(&folder_id);
      folder_repo_dirs.remove(&folder_id);
      explicit_folder_repo_dirs.remove(&folder_id);
      if let Some(pid) = parent_id {
        if let Some(parent_state) = folders.get_mut(&pid) {
          parent_state.child_folder_ids.remove(&folder_id);
        }
        prunable_folder_ids.insert(pid);
      } else {
        root_folder_ids.remove(&folder_id);
      }
      plan.folder_deletes.push(PreparedOrganizerFolderDelete { folder_id });
    }
  }

  plan.folders_synced = (plan.folder_creates.len() + plan.folder_deletes.len()) as i32;
  plan.folder_repo_dirs = explicit_folder_repo_dirs;

  InboundOrganizerPlanOutput {
    plan,
    resolved_placements,
    ambiguous_documents,
    diagnostics,
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::organizer::OrganizerRow;
  use myoxus_domain::git_sync::{GitSyncScopeExclusion, RepoPath};

  fn folder_node(
    id: &str,
    parent: Option<&str>,
    name: &str,
    children: Vec<OrganizerSnapshotNode>,
  ) -> OrganizerSnapshotNode {
    OrganizerSnapshotNode {
      row: OrganizerRow {
        id: id.into(),
        parent_id: parent.map(str::to_string),
        data: name.into(),
        row_type: "folder".into(),
        index: id.into(),
        target_workspace_id: None,
      },
      children,
    }
  }

  fn doc_node(id: &str, parent: &str, external_id: &str, ws: Uuid) -> OrganizerSnapshotNode {
    OrganizerSnapshotNode {
      row: OrganizerRow {
        id: id.into(),
        parent_id: Some(parent.into()),
        data: external_id.into(),
        row_type: "doc".into(),
        index: id.into(),
        target_workspace_id: Some(ws),
      },
      children: vec![],
    }
  }

  fn database_node(id: &str, parent: &str, db_id: &str, ws: Uuid) -> OrganizerSnapshotNode {
    OrganizerSnapshotNode {
      row: OrganizerRow {
        id: id.into(),
        parent_id: Some(parent.into()),
        data: db_id.into(),
        row_type: "database".into(),
        index: id.into(),
        target_workspace_id: Some(ws),
      },
      children: vec![],
    }
  }

  #[test]
  fn relative_parent_and_canonical_signature_handle_mixed_case() {
    assert_eq!(
      relative_parent_dir_segments("content", "content/Team/Backend/Runbook.md"),
      vec!["Team", "Backend"]
    );
    assert!(relative_parent_dir_segments("content", "content/Runbook.md").is_empty());
    assert!(has_parent_subfolder("content", "content/Team/Runbook.md"));
    assert!(!has_parent_subfolder("content", "content/Runbook.md"));
    assert!(canonical_paths_equivalent(
      "content/Team/Runbook.md",
      "content/team/runbook.md"
    ));
    assert!(!canonical_paths_equivalent(
      "content/Team/Runbook.md",
      "content/Archive/Runbook.md"
    ));
  }

  #[test]
  fn resolve_folder_directory_segments_preserves_mixed_case_until_renamed() {
    let stored = HashMap::from([
      ("f1".to_string(), "Team".to_string()),
      ("f2".to_string(), "Team/Q4 Specs".to_string()),
    ]);
    assert_eq!(
      resolve_folder_directory_segments(
        &["f1".into(), "f2".into()],
        &["Team".into(), "Q4 Specs".into()],
        &stored
      ),
      vec!["Team", "Q4 Specs"]
    );
    // Genuine rename in Myoxus retires the stale repo_dir segment.
    assert_eq!(
      resolve_folder_directory_segments(
        &["f1".into(), "f2".into()],
        &["Engineering".into(), "Q4 Specs".into()],
        &stored
      ),
      vec!["engineering", "Q4 Specs"]
    );
  }

  #[test]
  fn inbound_create_builds_parent_before_child_and_retains_repo_dir() {
    let ws = Uuid::new_v4();
    let doc_id = Uuid::new_v4();
    let snapshot = OrganizerSnapshot {
      workspace_id: ws,
      revision: "rev-1".into(),
      roots: vec![],
    };
    let scope = GitSyncWriterScope::new(vec![]);
    let out = plan_inbound_organizer_mutations(&InboundOrganizerPlanInput {
      workspace_id: ws,
      root_path: "content",
      organizer_snapshot: &snapshot,
      previous_manifest: None,
      documents: &[InboundOrganizerDocument {
        doc_id,
        binding_id: Uuid::nil(),
        external_id: doc_id.to_string(),
        action: ReconcileAction::CreateInMyoxus,
        repo_path: Some("content/Team/Backend/Runbook.md".into()),
      }],
      surviving_git_paths: &["content/Team/Backend/Runbook.md".into()],
      non_empty_overview_folder_ids: &HashSet::new(),
      writer_scope: &scope,
      partial_has_more: false,
    });
    assert!(out.ambiguous_documents.is_empty());
    assert!(out.plan.validate().is_ok());
    assert_eq!(out.plan.folder_creates.len(), 2);
    assert_eq!(out.plan.folder_creates[0].name, "Team");
    assert_eq!(out.plan.folder_creates[0].parent_folder_id, None);
    assert_eq!(out.plan.folder_creates[0].repo_dir, "Team");
    assert_eq!(out.plan.folder_creates[1].name, "Backend");
    assert_eq!(
      out.plan.folder_creates[1].parent_folder_id.as_deref(),
      Some(out.plan.folder_creates[0].folder_id.as_str())
    );
    assert_eq!(out.plan.folder_creates[1].repo_dir, "Team/Backend");
    assert_eq!(out.plan.doc_link_mutations.len(), 1);
    assert_eq!(out.plan.folders_synced, 2);
    assert_eq!(
      out
        .plan
        .folder_repo_dirs
        .get(&out.plan.folder_creates[0].folder_id)
        .map(String::as_str),
      Some("Team")
    );
  }

  #[test]
  fn ambiguous_sibling_slug_fails_closed_without_orphan_creates() {
    let ws = Uuid::new_v4();
    let doc_id = Uuid::new_v4();
    // Both "Team A" and "Team.A" produce title_to_slug == "team-a".
    let snapshot = OrganizerSnapshot {
      workspace_id: ws,
      revision: "rev-2".into(),
      roots: vec![
        folder_node("f-space", None, "Team A", vec![]),
        folder_node("f-dot", None, "Team.A", vec![]),
      ],
    };
    let scope = GitSyncWriterScope::new(vec![]);
    let out = plan_inbound_organizer_mutations(&InboundOrganizerPlanInput {
      workspace_id: ws,
      root_path: "content",
      organizer_snapshot: &snapshot,
      previous_manifest: None,
      documents: &[InboundOrganizerDocument {
        doc_id,
        binding_id: Uuid::nil(),
        external_id: doc_id.to_string(),
        action: ReconcileAction::CreateInMyoxus,
        repo_path: Some("content/team-a/Sub/Doc.md".into()),
      }],
      surviving_git_paths: &["content/team-a/Sub/Doc.md".into()],
      non_empty_overview_folder_ids: &HashSet::new(),
      writer_scope: &scope,
      partial_has_more: false,
    });
    assert_eq!(out.ambiguous_documents.len(), 1);
    assert_eq!(out.diagnostics.len(), 1);
    assert_eq!(out.diagnostics[0].kind, GitSyncFileDiagnosticKind::AmbiguousFolder);
    assert!(out.plan.folder_creates.is_empty());
    assert!(out.plan.doc_link_mutations.is_empty());
  }

  #[test]
  fn empty_folder_pruning_honors_all_guards() {
    let ws = Uuid::new_v4();
    let deleted_doc = Uuid::new_v4();
    let snapshot = OrganizerSnapshot {
      workspace_id: ws,
      revision: "rev-3".into(),
      roots: vec![
        folder_node(
          "f-empty-prune",
          None,
          "Old",
          vec![doc_node("e-del", "f-empty-prune", &deleted_doc.to_string(), ws)],
        ),
        folder_node(
          "f-has-db",
          None,
          "DbFolder",
          vec![database_node("e-db", "f-has-db", "db-1", ws)],
        ),
        folder_node("f-has-overview", None, "IntroFolder", vec![]),
        folder_node("f-fenced", None, "Delegated", vec![]),
        folder_node("f-local-only", None, "LocalDraft", vec![]),
      ],
    };
    let prev_manifest = GitSyncManifest::new(
      ws,
      "rev-2".into(),
      vec![
        GitSyncManifestFolder {
          organizer_id: "f-empty-prune".into(),
          parent_organizer_id: None,
          name: "Old".into(),
          organizer_path: vec!["f-empty-prune".into()],
          path: vec!["Old".into()],
          repo_dir: Some("Old".into()),
          overview: None,
        },
        GitSyncManifestFolder {
          organizer_id: "f-has-db".into(),
          parent_organizer_id: None,
          name: "DbFolder".into(),
          organizer_path: vec!["f-has-db".into()],
          path: vec!["DbFolder".into()],
          repo_dir: Some("DbFolder".into()),
          overview: None,
        },
        GitSyncManifestFolder {
          organizer_id: "f-has-overview".into(),
          parent_organizer_id: None,
          name: "IntroFolder".into(),
          organizer_path: vec!["f-has-overview".into()],
          path: vec!["IntroFolder".into()],
          repo_dir: Some("IntroFolder".into()),
          overview: None,
        },
        GitSyncManifestFolder {
          organizer_id: "f-fenced".into(),
          parent_organizer_id: None,
          name: "Delegated".into(),
          organizer_path: vec!["f-fenced".into()],
          path: vec!["Delegated".into()],
          repo_dir: Some("Delegated".into()),
          overview: None,
        },
      ],
      vec![],
    );
    let scope = GitSyncWriterScope::new(vec![GitSyncScopeExclusion {
      id: Uuid::new_v4(),
      profile_id: Uuid::new_v4(),
      repo_path: RepoPath::new("content/Delegated").unwrap(),
      is_directory: true,
      destination_profile_id: None,
      originating_operation_id: Uuid::new_v4(),
      scope_revision: 1,
    }]);
    let overview_folders = HashSet::from(["f-has-overview".to_string()]);

    // When partial_has_more = true, zero folders may be pruned.
    let partial_out = plan_inbound_organizer_mutations(&InboundOrganizerPlanInput {
      workspace_id: ws,
      root_path: "content",
      organizer_snapshot: &snapshot,
      previous_manifest: Some(&prev_manifest),
      documents: &[InboundOrganizerDocument {
        doc_id: deleted_doc,
        binding_id: Uuid::new_v4(),
        external_id: deleted_doc.to_string(),
        action: ReconcileAction::DeleteInMyoxus,
        repo_path: None,
      }],
      surviving_git_paths: &[],
      non_empty_overview_folder_ids: &overview_folders,
      writer_scope: &scope,
      partial_has_more: true,
    });
    assert!(partial_out.plan.folder_deletes.is_empty());

    // When partial_has_more = false, ONLY `f-empty-prune` is pruned.
    let full_out = plan_inbound_organizer_mutations(&InboundOrganizerPlanInput {
      workspace_id: ws,
      root_path: "content",
      organizer_snapshot: &snapshot,
      previous_manifest: Some(&prev_manifest),
      documents: &[InboundOrganizerDocument {
        doc_id: deleted_doc,
        binding_id: Uuid::new_v4(),
        external_id: deleted_doc.to_string(),
        action: ReconcileAction::DeleteInMyoxus,
        repo_path: None,
      }],
      surviving_git_paths: &[],
      non_empty_overview_folder_ids: &overview_folders,
      writer_scope: &scope,
      partial_has_more: false,
    });
    assert!(full_out.plan.validate().is_ok());
    assert_eq!(
      full_out.plan.folder_deletes,
      vec![PreparedOrganizerFolderDelete {
        folder_id: "f-empty-prune".into(),
      }]
    );
    assert_eq!(full_out.plan.folders_synced, 1);
  }

  #[test]
  fn derive_folder_repo_dirs_preserves_matched_ancestor_prefix_on_deeper_rename() {
    let ws = Uuid::new_v4();
    let doc_id = Uuid::new_v4();
    let now = chrono::Utc::now();
    // Organizer has `Team` (id=f-team) -> `Platform` (id=f-renamed), while the
    // active binding still references `content/Team/Backend/Runbook.md`.
    let snapshot = OrganizerSnapshot {
      workspace_id: ws,
      revision: "rev-prefix".into(),
      roots: vec![folder_node(
        "f-team",
        None,
        "Team",
        vec![folder_node(
          "f-renamed",
          Some("f-team"),
          "Platform",
          vec![doc_node("e-doc", "f-renamed", "ext-runbook", ws)],
        )],
      )],
    };
    let binding = GitSyncBinding {
      id: Uuid::new_v4(),
      profile_id: Uuid::new_v4(),
      workspace_id: ws,
      doc_id,
      sync_id: Uuid::new_v4(),
      repo_path: "content/Team/Backend/Runbook.md".into(),
      baseline_repo_path: Some("content/Team/Backend/Runbook.md".into()),
      baseline_myoxus_path: None,
      source_format: myoxus_domain::git_sync::GitSyncSourceFormat::Markdown,
      source_blob_key: None,
      content_hash: None,
      structure_hash: None,
      last_commit_oid: None,
      tombstone: false,
      created_at: now,
      updated_at: now,
    };
    let ext_map = HashMap::from([("ext-runbook".to_string(), doc_id)]);

    let derived = derive_folder_repo_dirs_from_bindings("content", &snapshot, &ext_map, &[binding], &HashMap::new());
    assert_eq!(derived.get("f-team").map(String::as_str), Some("Team"));
    assert!(
      !derived.contains_key("f-renamed"),
      "renamed child folder must not inherit stale Git directory name"
    );

    // A stale slug-mismatched manifest entry must not shadow a valid active
    // binding's mixed-case folder spelling.
    let stale_manifest = HashMap::from([("f-team".to_string(), "LegacyOldName".to_string())]);
    let derived_with_stale = derive_folder_repo_dirs_from_bindings(
      "content",
      &snapshot,
      &ext_map,
      &[GitSyncBinding {
        id: Uuid::new_v4(),
        profile_id: Uuid::new_v4(),
        workspace_id: ws,
        doc_id,
        sync_id: Uuid::new_v4(),
        repo_path: "content/Team/Platform/Runbook.md".into(),
        baseline_repo_path: Some("content/Team/Platform/Runbook.md".into()),
        baseline_myoxus_path: None,
        source_format: myoxus_domain::git_sync::GitSyncSourceFormat::Markdown,
        source_blob_key: None,
        content_hash: None,
        structure_hash: None,
        last_commit_oid: None,
        tombstone: false,
        created_at: now,
        updated_at: now,
      }],
      &stale_manifest,
    );
    assert_eq!(derived_with_stale.get("f-team").map(String::as_str), Some("Team"));
    assert_eq!(
      derived_with_stale.get("f-renamed").map(String::as_str),
      Some("Team/Platform")
    );
  }
}
