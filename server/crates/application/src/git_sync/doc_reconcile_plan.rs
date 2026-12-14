// SPDX-License-Identifier: AGPL-3.0-or-later
//! Git Sync document reconcile planning.
//!
//! This module plans document-level sync actions from already-loaded Myoxus
//! and Git state. It deliberately performs no Git, database, blob-store or
//! worker orchestration; the API git-sync engine owns runtime execution.

use std::collections::HashMap;

use tracing::{debug, info, instrument, warn};
use uuid::Uuid;

use super::hierarchy::has_parent_subfolder;
use super::import::{ImportClassification, parse_imported_file};
use super::reconcile::{
  BaselineState, ReconcileAction, SideState, StructuralContext, reconcile_binding, reconcile_binding_full,
};
use myoxus_domain::git_sync::*;

/// Structural baseline seed emitted for a `NoChange` binding whose
/// `baseline_myoxus_path` was `NULL` (pre-`1131` upgrade) or whose bilateral
/// moves converged to the same canonical path. Persisted in PostgreSQL with
/// zero Git writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaselinePathSeed {
  pub binding_id: Uuid,
  pub repo_path: String,
  pub baseline_repo_path: String,
  pub baseline_myoxus_path: String,
}

/// Output of pure document reconciliation planning.
#[derive(Debug)]
pub struct DocReconcilePlan {
  pub run_id: Uuid,
  pub status: RunStatus,
  pub docs_created: i32,
  pub docs_updated: i32,
  pub docs_deleted: i32,
  pub conflicts_found: i32,
  pub error_message: Option<String>,
  pub error_class: Option<ErrorClass>,
  pub commit_oid: Option<String>,
  /// The full list of reconciled actions. The API git-sync engine executes
  /// these actions and records only successfully applied side effects.
  pub actions: Vec<SyncAction>,
  /// Structural baseline seeds for `NoChange` bindings that require DB-only
  /// `baseline_myoxus_path`/`baseline_repo_path` seeding.
  pub baseline_path_seeds: Vec<BaselinePathSeed>,
}

/// A standalone non-Markdown document observed in the Git working tree
/// (`.docx`, `.odt`, `.pptx`, or `binary_document`).
#[derive(Debug, Clone)]
pub struct GitBinaryDocInput {
  pub repo_path: String,
  pub source_format: GitSyncSourceFormat,
  /// Raw Git file SHA-256 hex digest (`M_G`).
  pub content_hash: String,
  /// Legacy active `git_sync_file_bindings.id` promoted to this document binding.
  pub supersedes_file_binding_id: Option<Uuid>,
}

/// A single document action to be executed by the API git-sync engine.
#[derive(Debug, Clone)]
pub struct SyncAction {
  /// Binding ID (nil for new bindings).
  pub binding_id: Uuid,
  /// Document ID in Myoxus.
  pub doc_id: Uuid,
  /// Stable sync ID for Git frontmatter.
  pub sync_id: Uuid,
  /// What to do.
  pub action: ReconcileAction,
  /// Repo path of the target/observed git file:
  /// - inbound actions (`CreateInMyoxus`, `PullToMyoxus`, `MoveInMyoxus`,
  ///   `PullAndMoveInMyoxus`) & conflicts: observed Git path
  /// - outbound `PushToGit`: effective target Git path (`binding.repo_path`
  ///   when content-only; `planned_repo_path` when `myoxus_moved == true`).
  pub repo_path: Option<String>,
  /// `true` when `PushToGit` moves/renames an existing binding away from its
  /// previous `binding.repo_path`.
  pub myoxus_moved: bool,
  /// Planned Myoxus path at conflict/reconcile observation time.
  pub myoxus_repo_path: Option<String>,
  /// Observed Git path at conflict/reconcile observation time.
  pub git_repo_path: Option<String>,
  /// Baseline Git path (`binding.baseline_repo_path` or `binding.repo_path`).
  pub baseline_repo_path: Option<String>,
  /// Observed Myoxus content hash (populated for conflicts).
  pub myoxus_hash: Option<String>,
  /// Observed Git content hash (populated for conflicts).
  pub git_hash: Option<String>,
  /// Document codec format owning this action (`Markdown`, `Docx`, `Odt`,
  /// `Pptx`, or `BinaryDocument`).
  pub source_format: GitSyncSourceFormat,
  /// Legacy active `git_sync_file_bindings.id` to tombstone atomically before
  /// upserting this document binding (set on legacy upgrade cutover).
  pub supersedes_file_binding_id: Option<Uuid>,
}

/// Represents a document's state on the Myoxus side.
#[derive(Debug)]
pub struct MyoxusDocState {
  pub doc_id: Uuid,
  pub title: String,
  pub markdown: Option<String>,
  pub content_hash: Option<String>,
  /// Organizer folder names from root to the document's parent.
  pub folder_path: Vec<String>,
  /// Stable Organizer folder identities corresponding to `folder_path`.
  pub organizer_folder_ids: Vec<String>,
  /// Stable Organizer link-row identity; absent only for unlinked documents.
  pub organizer_entry_id: Option<String>,
  /// Canonical outbound path allocated by the batch planner.
  pub planned_repo_path: Option<String>,
}

/// Plan a document sync run from already-loaded state.
///
/// This is a **pure reconciliation function** — it compares Myoxus and Git
/// states, determines the correct action for each document, and returns
/// aggregate counts. It does NOT perform I/O (no file writes, no DB updates,
/// no Git operations).
///
/// The caller (API git-sync engine) is responsible for:
/// 1. Loading all inputs (docs, bindings, baselines, git files)
/// 2. Calling this function to get the reconciled action list
/// 3. Executing the actions (write files, create bindings, update baselines)
/// 4. Persisting the run status after the plan was applied
///
/// Returns a [`DocReconcilePlan`] containing both aggregate counts and the full
/// [`SyncAction`] list in `result.actions`.
#[instrument(skip(myoxus_docs, existing_bindings, baselines, git_files))]
pub fn plan_doc_sync(
  profile: &GitSyncProfile,
  myoxus_docs: &[MyoxusDocState],
  existing_bindings: &[GitSyncBinding],
  baselines: &[(BindingId, BaselineState)],
  git_files: &[(String, String)], // (repo_path, file_content)
) -> DocReconcilePlan {
  plan_doc_sync_for_direction(
    profile,
    profile.sync_direction,
    myoxus_docs,
    existing_bindings,
    baselines,
    git_files,
  )
}

/// Plan a run with its persisted effective direction. Automatic outgoing
/// sources can therefore reuse a bidirectional profile without enabling any
/// inbound actions. `git_files` must be the complete ordinary inventory after
/// manifest-derived overview classification; a filename or marker alone cannot
/// authorize exclusion. Operational callers fail classification before this planner.
#[instrument(skip(myoxus_docs, existing_bindings, baselines, git_files))]
pub fn plan_doc_sync_for_direction(
  profile: &GitSyncProfile,
  direction: SyncDirection,
  myoxus_docs: &[MyoxusDocState],
  existing_bindings: &[GitSyncBinding],
  baselines: &[(BindingId, BaselineState)],
  git_files: &[(String, String)],
) -> DocReconcilePlan {
  let myoxus_doc_ids: std::collections::HashSet<Uuid> = myoxus_docs.iter().map(|d| d.doc_id).collect();
  plan_doc_sync_for_direction_with_workspace_docs(
    profile,
    direction,
    myoxus_docs,
    &myoxus_doc_ids,
    existing_bindings,
    baselines,
    git_files,
  )
}

/// Plan a run against both the exportable `myoxus_docs` subset and the complete
/// set of `all_workspace_doc_ids` present in `docs` for `profile.workspace_id`
/// (any `doc_kind`, live or soft-deleted, blocked or unblocked).
///
/// R2 safety invariants enforced before planning mutations:
/// - Frontmatter `workspace_id` must match `profile.workspace_id`; mismatches
///   are quarantined so cross-workspace files cannot bind or overwrite rows.
/// - Frontmatter `doc_id` or `sync_id` matching a tombstoned binding, an active
///   binding with a different `sync_id`, or any workspace `docs` row outside
///   `myoxus_docs` yields a conflict or quarantine rather than `CreateInMyoxus`.
#[instrument(skip(myoxus_docs, all_workspace_doc_ids, existing_bindings, baselines, git_files))]
pub fn plan_doc_sync_for_direction_with_workspace_docs(
  profile: &GitSyncProfile,
  direction: SyncDirection,
  myoxus_docs: &[MyoxusDocState],
  all_workspace_doc_ids: &std::collections::HashSet<Uuid>,
  existing_bindings: &[GitSyncBinding],
  baselines: &[(BindingId, BaselineState)],
  git_files: &[(String, String)],
) -> DocReconcilePlan {
  plan_doc_sync_full(
    profile,
    direction,
    myoxus_docs,
    all_workspace_doc_ids,
    existing_bindings,
    baselines,
    git_files,
    &[],
  )
}

#[derive(Clone, Copy)]
enum MatchedGitDoc<'a> {
  Markdown(&'a super::import::ImportedDoc),
  Binary(&'a GitBinaryDocInput),
}

impl<'a> MatchedGitDoc<'a> {
  fn repo_path(&self) -> &'a str {
    match self {
      Self::Markdown(doc) => doc.repo_path.as_str(),
      Self::Binary(doc) => doc.repo_path.as_str(),
    }
  }

  fn content_hash(&self) -> &'a str {
    match self {
      Self::Markdown(doc) => doc.content_hash.as_str(),
      Self::Binary(doc) => doc.content_hash.as_str(),
    }
  }

  fn markdown(&self) -> Option<&'a str> {
    match self {
      Self::Markdown(doc) => Some(doc.markdown.as_str()),
      Self::Binary(_) => None,
    }
  }

  fn supersedes_file_binding_id(&self) -> Option<Uuid> {
    match self {
      Self::Markdown(_) => None,
      Self::Binary(doc) => doc.supersedes_file_binding_id,
    }
  }
}

/// Indexed Markdown and binary working-tree documents parsed from Git.
struct IndexedGitDocs<'a> {
  git_parsed: Vec<super::import::ImportedDoc>,
  git_by_sync_id: HashMap<Uuid, usize>,
  git_by_path: HashMap<String, usize>,
  git_by_doc_id: HashMap<Uuid, usize>,
  binary_by_path: HashMap<&'a str, &'a GitBinaryDocInput>,
}

/// Binding-to-Git matching outputs from Pass 1 and rename detection Pass 1b.
struct MatchedBindings<'a> {
  matched_git_by_binding: HashMap<Uuid, MatchedGitDoc<'a>>,
  matched_binding_paths: std::collections::HashSet<&'a str>,
  matched_binary_paths: std::collections::HashSet<&'a str>,
}

/// Pre-indexed binding lookup tables shared across planning stages.
struct BindingIndexes<'a> {
  active_by_doc_id: HashMap<Uuid, &'a GitSyncBinding>,
  active_doc_ids: std::collections::HashSet<Uuid>,
  active_sync_ids: std::collections::HashSet<Uuid>,
  tombstoned_by_doc_id: HashMap<Uuid, &'a GitSyncBinding>,
  tombstoned_by_sync_id: HashMap<Uuid, &'a GitSyncBinding>,
}

impl<'a> BindingIndexes<'a> {
  fn build(existing_bindings: &'a [GitSyncBinding]) -> Self {
    let active_by_doc_id: HashMap<Uuid, &'a GitSyncBinding> = existing_bindings
      .iter()
      .filter(|b| !b.tombstone)
      .map(|b| (b.doc_id, b))
      .collect();
    let active_doc_ids = active_by_doc_id.keys().copied().collect();
    let active_sync_ids = existing_bindings
      .iter()
      .filter(|b| !b.tombstone)
      .map(|b| b.sync_id)
      .collect();
    let tombstoned_by_doc_id = existing_bindings
      .iter()
      .filter(|b| b.tombstone)
      .map(|b| (b.doc_id, b))
      .collect();
    let tombstoned_by_sync_id = existing_bindings
      .iter()
      .filter(|b| b.tombstone)
      .map(|b| (b.sync_id, b))
      .collect();
    Self {
      active_by_doc_id,
      active_doc_ids,
      active_sync_ids,
      tombstoned_by_doc_id,
      tombstoned_by_sync_id,
    }
  }
}

/// Stage 1: Parse Markdown frontmatter, quarantine foreign `workspace_id`
/// claims, and build O(1) lookup indexes over Markdown and binary Git files.
fn parse_and_index_git_docs<'a>(
  workspace_id: Uuid,
  git_files: &[(String, String)],
  git_binary_docs: &'a [GitBinaryDocInput],
) -> IndexedGitDocs<'a> {
  let git_parsed: Vec<super::import::ImportedDoc> = git_files
    .iter()
    .filter_map(|(path, content)| match parse_imported_file(path, content) {
      Ok(doc) => {
        if doc.classification == ImportClassification::ExistingDoc && doc.workspace_id != Some(workspace_id) {
          warn!(
            path,
            frontmatter_workspace_id = ?doc.workspace_id,
            profile_workspace_id = %workspace_id,
            "frontmatter workspace_id does not match profile — quarantining"
          );
          None
        } else {
          Some(doc)
        }
      }
      Err(e) => {
        warn!(path, error = %e, "failed to parse git file");
        None
      }
    })
    .collect();

  let mut git_by_sync_id = HashMap::with_capacity(git_parsed.len());
  let mut git_by_path = HashMap::with_capacity(git_parsed.len());
  let mut git_by_doc_id = HashMap::with_capacity(git_parsed.len());
  for (index, doc) in git_parsed.iter().enumerate() {
    if let Some(sid) = doc.sync_id {
      git_by_sync_id.insert(sid, index);
    }
    git_by_path.insert(doc.repo_path.clone(), index);
    if let Some(did) = doc.doc_id {
      git_by_doc_id.insert(did, index);
    }
  }
  let binary_by_path = git_binary_docs
    .iter()
    .map(|doc| (doc.repo_path.as_str(), doc))
    .collect();

  IndexedGitDocs {
    git_parsed,
    git_by_sync_id,
    git_by_path,
    git_by_doc_id,
    binary_by_path,
  }
}

/// Stage 2: Match active bindings by frontmatter `sync_id`, exact `repo_path`,
/// or unique `content_hash` rename detection across Markdown and binary files.
fn match_active_bindings_and_renames<'a>(
  existing_bindings: &[GitSyncBinding],
  indexed: &'a IndexedGitDocs<'a>,
  git_binary_docs: &'a [GitBinaryDocInput],
) -> MatchedBindings<'a> {
  let mut matched_git_by_binding: HashMap<Uuid, MatchedGitDoc<'a>> = HashMap::new();
  let mut matched_binding_paths = std::collections::HashSet::new();
  let mut matched_binary_paths = std::collections::HashSet::new();
  let mut unmatched_active_bindings: Vec<&GitSyncBinding> = Vec::new();

  for binding in existing_bindings {
    if binding.tombstone {
      continue;
    }
    let matched_git = if binding.source_format.is_markdown() {
      indexed
        .git_by_sync_id
        .get(&binding.sync_id)
        .map(|&idx| &indexed.git_parsed[idx])
        .or_else(|| {
          indexed
            .git_by_path
            .get(binding.repo_path.as_str())
            .map(|&idx| &indexed.git_parsed[idx])
            .filter(|document| document.classification == ImportClassification::NewDoc)
        })
        .map(MatchedGitDoc::Markdown)
    } else {
      indexed
        .binary_by_path
        .get(binding.repo_path.as_str())
        .copied()
        .map(MatchedGitDoc::Binary)
    };
    if let Some(document) = matched_git {
      match document {
        MatchedGitDoc::Markdown(doc) => {
          matched_binding_paths.insert(doc.repo_path.as_str());
        }
        MatchedGitDoc::Binary(doc) => {
          matched_binary_paths.insert(doc.repo_path.as_str());
        }
      }
      matched_git_by_binding.insert(binding.id, document);
    } else {
      unmatched_active_bindings.push(binding);
    }
  }

  // Pass 1b: Plain-Markdown and non-Markdown rename detection by unique `content_hash`.
  if !unmatched_active_bindings.is_empty() {
    let mut git_hash_counts: HashMap<&str, usize> = HashMap::new();
    for doc in &indexed.git_parsed {
      *git_hash_counts.entry(doc.content_hash.as_str()).or_insert(0) += 1;
    }
    let mut unmatched_new_docs_by_hash: HashMap<&str, Vec<&super::import::ImportedDoc>> = HashMap::new();
    for doc in &indexed.git_parsed {
      if doc.classification == ImportClassification::NewDoc && !matched_binding_paths.contains(doc.repo_path.as_str()) {
        unmatched_new_docs_by_hash
          .entry(doc.content_hash.as_str())
          .or_default()
          .push(doc);
      }
    }
    let mut unmatched_bindings_by_hash: HashMap<&str, Vec<&GitSyncBinding>> = HashMap::new();
    for binding in &unmatched_active_bindings {
      if binding.source_format == GitSyncSourceFormat::Markdown
        && !indexed.git_by_path.contains_key(binding.repo_path.as_str())
        && let Some(hash) = binding.content_hash.as_deref()
      {
        unmatched_bindings_by_hash.entry(hash).or_default().push(binding);
      }
    }
    for (hash, bindings_for_hash) in unmatched_bindings_by_hash {
      if bindings_for_hash.len() == 1
        && git_hash_counts.get(hash).copied() == Some(1)
        && let Some(candidates) = unmatched_new_docs_by_hash.get(hash)
        && candidates.len() == 1
      {
        let binding = bindings_for_hash[0];
        let moved_doc = candidates[0];
        matched_binding_paths.insert(moved_doc.repo_path.as_str());
        matched_git_by_binding.insert(binding.id, MatchedGitDoc::Markdown(moved_doc));
      }
    }

    // Non-Markdown (Office / BinaryDocument) rename detection by unique SHA-256 `content_hash`.
    let mut binary_hash_counts: HashMap<&str, usize> = HashMap::new();
    for doc in git_binary_docs {
      *binary_hash_counts.entry(doc.content_hash.as_str()).or_insert(0) += 1;
    }
    let mut unmatched_binaries_by_hash: HashMap<&str, Vec<&GitBinaryDocInput>> = HashMap::new();
    for doc in git_binary_docs {
      if !matched_binary_paths.contains(doc.repo_path.as_str()) && doc.supersedes_file_binding_id.is_none() {
        unmatched_binaries_by_hash
          .entry(doc.content_hash.as_str())
          .or_default()
          .push(doc);
      }
    }
    let mut unmatched_non_md_bindings_by_hash: HashMap<&str, Vec<&GitSyncBinding>> = HashMap::new();
    for binding in &unmatched_active_bindings {
      if !binding.source_format.is_markdown()
        && !indexed.binary_by_path.contains_key(binding.repo_path.as_str())
        && let Some(hash) = binding.content_hash.as_deref()
      {
        unmatched_non_md_bindings_by_hash.entry(hash).or_default().push(binding);
      }
    }
    for (hash, bindings_for_hash) in unmatched_non_md_bindings_by_hash {
      if bindings_for_hash.len() == 1
        && binary_hash_counts.get(hash).copied() == Some(1)
        && let Some(candidates) = unmatched_binaries_by_hash.get(hash)
        && candidates.len() == 1
      {
        let binding = bindings_for_hash[0];
        let moved_doc = candidates[0];
        if moved_doc.source_format == binding.source_format {
          matched_binary_paths.insert(moved_doc.repo_path.as_str());
          matched_git_by_binding.insert(binding.id, MatchedGitDoc::Binary(moved_doc));
        }
      }
    }
  }

  MatchedBindings {
    matched_git_by_binding,
    matched_binding_paths,
    matched_binary_paths,
  }
}

/// Stage 3: Unified dual-baseline `(content x structure)` 3-way reconciliation
/// for every active binding, collecting structural baseline seeds when needed.
#[expect(
  clippy::too_many_arguments,
  reason = "pure stage helper receives pre-indexed read-only reconciliation tables"
)]
fn reconcile_active_bindings(
  profile: &GitSyncProfile,
  direction: SyncDirection,
  existing_bindings: &[GitSyncBinding],
  myoxus_by_doc_id: &HashMap<Uuid, &MyoxusDocState>,
  baseline_map: &HashMap<BindingId, &BaselineState>,
  matched_git_by_binding: &HashMap<Uuid, MatchedGitDoc<'_>>,
  actions: &mut Vec<SyncAction>,
  baseline_path_seeds: &mut Vec<BaselinePathSeed>,
) {
  for binding in existing_bindings {
    if binding.tombstone {
      continue;
    }

    let myoxus_doc = myoxus_by_doc_id.get(&binding.doc_id).copied();
    let myoxus_state = myoxus_doc
      .map(|d| SideState {
        exists: true,
        content_hash: d.content_hash.clone(),
        content: d.markdown.clone(),
      })
      .unwrap_or(SideState {
        exists: false,
        content_hash: None,
        content: None,
      });

    let matched_git = matched_git_by_binding.get(&binding.id).copied();
    let git_state = matched_git
      .map(|g| SideState {
        exists: true,
        content_hash: Some(g.content_hash().to_string()),
        content: g.markdown().map(ToOwned::to_owned),
      })
      .unwrap_or(SideState {
        exists: false,
        content_hash: None,
        content: None,
      });

    let baseline = baseline_map.get(&binding.id).copied();
    let baseline_git_path = binding
      .baseline_repo_path
      .as_deref()
      .unwrap_or(binding.repo_path.as_str());
    let needs_legacy_subfolder_heal = binding.baseline_myoxus_path.is_none()
      && myoxus_doc.is_some_and(|doc| doc.folder_path.is_empty())
      && has_parent_subfolder(&profile.root_path, &binding.repo_path);
    let structural_ctx = StructuralContext {
      myoxus_path: myoxus_doc.and_then(|d| d.planned_repo_path.as_deref()),
      git_path: matched_git.map(|g| g.repo_path()),
      baseline_myoxus_path: binding.baseline_myoxus_path.as_deref(),
      baseline_git_path: Some(baseline_git_path),
      needs_legacy_subfolder_heal,
    };

    let outcome = reconcile_binding_full(
      &myoxus_state,
      &git_state,
      baseline,
      binding.content_hash.as_deref(),
      Some(&structural_ctx),
      direction,
    );

    if outcome.seed_structural_baseline
      && outcome.action == ReconcileAction::NoChange
      && let Some(myoxus_path) = myoxus_doc.and_then(|d| d.planned_repo_path.as_deref())
    {
      let observed_git_path = matched_git.map(|g| g.repo_path()).unwrap_or(binding.repo_path.as_str());
      baseline_path_seeds.push(BaselinePathSeed {
        binding_id: binding.id,
        repo_path: observed_git_path.to_string(),
        baseline_repo_path: observed_git_path.to_string(),
        baseline_myoxus_path: myoxus_path.to_string(),
      });
    }

    let action_repo_path = match &outcome.action {
      ReconcileAction::PullToMyoxus | ReconcileAction::MoveInMyoxus | ReconcileAction::PullAndMoveInMyoxus => {
        matched_git.map(|document| document.repo_path().to_string())
      }
      ReconcileAction::PushToGit => {
        if outcome.myoxus_moved {
          myoxus_doc
            .and_then(|d| d.planned_repo_path.clone())
            .or_else(|| Some(binding.repo_path.clone()))
        } else {
          // Content-only edit (or bilateral converged move + Myoxus edit)
          // preserves exact Git casing/path.
          matched_git
            .map(|document| document.repo_path().to_string())
            .or_else(|| Some(binding.repo_path.clone()))
        }
      }
      ReconcileAction::Conflict(_) | ReconcileAction::DeleteConflict(_) => matched_git
        .map(|document| document.repo_path().to_string())
        .or_else(|| Some(binding.repo_path.clone())),
      _ => None,
    };

    actions.push(SyncAction {
      binding_id: binding.id,
      doc_id: binding.doc_id,
      sync_id: binding.sync_id,
      action: outcome.action,
      repo_path: action_repo_path,
      myoxus_moved: outcome.myoxus_moved,
      myoxus_repo_path: myoxus_doc.and_then(|d| d.planned_repo_path.clone()),
      git_repo_path: matched_git.map(|g| g.repo_path().to_string()),
      baseline_repo_path: Some(baseline_git_path.to_string()),
      myoxus_hash: myoxus_state.content_hash,
      git_hash: git_state.content_hash,
      source_format: binding.source_format,
      supersedes_file_binding_id: matched_git.and_then(|g| g.supersedes_file_binding_id()),
    });
  }
}

/// Stage 4: Plan unbound Myoxus documents (`CreateInGit` or frontmatter
/// `doc_id` match without an existing binding).
fn plan_unbound_myoxus_docs(
  direction: SyncDirection,
  can_push: bool,
  myoxus_docs: &[MyoxusDocState],
  binding_indexes: &BindingIndexes<'_>,
  indexed: &IndexedGitDocs<'_>,
  actions: &mut Vec<SyncAction>,
) {
  for doc in myoxus_docs {
    if binding_indexes.active_doc_ids.contains(&doc.doc_id) {
      continue;
    }

    // P53-C: Check if a git file already references this doc_id (e.g., binding
    // was not loaded but the file exists with matching frontmatter). Do not
    // auto-bind if a tombstoned binding exists for that doc_id or sync_id.
    if let Some(&idx) = indexed.git_by_doc_id.get(&doc.doc_id) {
      let matched_git = &indexed.git_parsed[idx];
      if !binding_indexes.tombstoned_by_doc_id.contains_key(&doc.doc_id)
        && matched_git
          .sync_id
          .is_none_or(|sid| !binding_indexes.tombstoned_by_sync_id.contains_key(&sid))
      {
        let myoxus_state = SideState {
          exists: true,
          content_hash: doc.content_hash.clone(),
          content: doc.markdown.clone(),
        };
        let git_state = SideState {
          exists: true,
          content_hash: Some(matched_git.content_hash.clone()),
          content: Some(matched_git.markdown.clone()),
        };
        let action = reconcile_binding(&myoxus_state, &git_state, None, direction);
        let sync_id = matched_git.sync_id.unwrap_or_else(Uuid::new_v4);
        debug!(
          doc_id = %doc.doc_id,
          sync_id = %sync_id,
          ?action,
          "Myoxus doc matched git file by doc_id (no binding) — reconciling"
        );
        actions.push(SyncAction {
          binding_id: Uuid::nil(),
          doc_id: doc.doc_id,
          sync_id,
          action,
          repo_path: Some(matched_git.repo_path.clone()),
          myoxus_moved: false,
          myoxus_repo_path: doc.planned_repo_path.clone(),
          git_repo_path: Some(matched_git.repo_path.clone()),
          baseline_repo_path: None,
          myoxus_hash: myoxus_state.content_hash,
          git_hash: git_state.content_hash,
          source_format: GitSyncSourceFormat::Markdown,
          supersedes_file_binding_id: None,
        });
        continue;
      }
    }

    let action = if can_push {
      ReconcileAction::CreateInGit
    } else {
      debug!(doc_id = %doc.doc_id, "new Myoxus doc skipped by direction policy");
      ReconcileAction::SkippedByPolicy
    };
    actions.push(SyncAction {
      binding_id: Uuid::nil(),
      doc_id: doc.doc_id,
      sync_id: Uuid::new_v4(),
      action,
      repo_path: None,
      myoxus_moved: false,
      myoxus_repo_path: doc.planned_repo_path.clone(),
      git_repo_path: None,
      baseline_repo_path: None,
      myoxus_hash: doc.content_hash.clone(),
      git_hash: None,
      source_format: GitSyncSourceFormat::Markdown,
      supersedes_file_binding_id: None,
    });
  }
}

/// Stage 5: Plan unbound Markdown files discovered in Git, enforcing R2
/// tombstoned-binding and existing-workspace-doc collision safety guards.
#[expect(
  clippy::too_many_arguments,
  reason = "pure stage helper enforces R2 tombstone and workspace collision invariants"
)]
fn plan_unbound_git_docs(
  can_pull: bool,
  indexed: &IndexedGitDocs<'_>,
  matched_binding_paths: &std::collections::HashSet<&str>,
  binding_indexes: &BindingIndexes<'_>,
  myoxus_by_doc_id: &HashMap<Uuid, &MyoxusDocState>,
  myoxus_doc_ids: &std::collections::HashSet<Uuid>,
  all_workspace_doc_ids: &std::collections::HashSet<Uuid>,
  actions: &mut Vec<SyncAction>,
) {
  for parsed in &indexed.git_parsed {
    if matched_binding_paths.contains(parsed.repo_path.as_str()) {
      continue;
    }
    let has_binding = parsed
      .sync_id
      .is_some_and(|sid| binding_indexes.active_sync_ids.contains(&sid));

    if parsed.classification == ImportClassification::ExistingDoc && !has_binding {
      let tombstoned = parsed
        .sync_id
        .and_then(|sid| binding_indexes.tombstoned_by_sync_id.get(&sid).copied())
        .or_else(|| {
          parsed
            .doc_id
            .and_then(|did| binding_indexes.tombstoned_by_doc_id.get(&did).copied())
        });
      if let Some(binding) = tombstoned {
        if all_workspace_doc_ids.contains(&binding.doc_id) {
          warn!(
            repo_path = %parsed.repo_path,
            doc_id = %binding.doc_id,
            binding_id = %binding.id,
            "Git file references tombstoned binding — emitting DeleteConflict instead of CreateInMyoxus"
          );
          actions.push(SyncAction {
            binding_id: binding.id,
            doc_id: binding.doc_id,
            sync_id: binding.sync_id,
            action: ReconcileAction::DeleteConflict(ConflictType::DeleteVsModify),
            repo_path: Some(parsed.repo_path.clone()),
            myoxus_moved: false,
            myoxus_repo_path: None,
            git_repo_path: Some(parsed.repo_path.clone()),
            baseline_repo_path: binding
              .baseline_repo_path
              .clone()
              .or_else(|| Some(binding.repo_path.clone())),
            myoxus_hash: None,
            git_hash: Some(parsed.content_hash.clone()),
            source_format: binding.source_format,
            supersedes_file_binding_id: None,
          });
        } else {
          warn!(
            repo_path = %parsed.repo_path,
            doc_id = %binding.doc_id,
            binding_id = %binding.id,
            "Git file references tombstoned binding whose document was removed — quarantining"
          );
        }
        continue;
      }

      if let Some(did) = parsed.doc_id {
        if let Some(active) = binding_indexes.active_by_doc_id.get(&did) {
          warn!(
            repo_path = %parsed.repo_path,
            doc_id = %did,
            binding_id = %active.id,
            "Git file claims doc_id of an active binding under a different sync_id — emitting Conflict"
          );
          actions.push(SyncAction {
            binding_id: active.id,
            doc_id: active.doc_id,
            sync_id: active.sync_id,
            action: ReconcileAction::Conflict(ConflictType::BothModified),
            repo_path: Some(parsed.repo_path.clone()),
            myoxus_moved: false,
            myoxus_repo_path: myoxus_by_doc_id.get(&did).and_then(|d| d.planned_repo_path.clone()),
            git_repo_path: Some(parsed.repo_path.clone()),
            baseline_repo_path: active
              .baseline_repo_path
              .clone()
              .or_else(|| Some(active.repo_path.clone())),
            myoxus_hash: myoxus_by_doc_id.get(&did).and_then(|d| d.content_hash.clone()),
            git_hash: Some(parsed.content_hash.clone()),
            source_format: active.source_format,
            supersedes_file_binding_id: None,
          });
          continue;
        }
        if !myoxus_doc_ids.contains(&did) && all_workspace_doc_ids.contains(&did) {
          warn!(
            repo_path = %parsed.repo_path,
            doc_id = %did,
            "Git file claims existing workspace doc_id outside export inventory — emitting Conflict instead of CreateInMyoxus"
          );
          actions.push(SyncAction {
            binding_id: Uuid::nil(),
            doc_id: did,
            sync_id: parsed.sync_id.unwrap_or_else(Uuid::new_v4),
            action: ReconcileAction::Conflict(ConflictType::BothModified),
            repo_path: Some(parsed.repo_path.clone()),
            myoxus_moved: false,
            myoxus_repo_path: None,
            git_repo_path: Some(parsed.repo_path.clone()),
            baseline_repo_path: None,
            myoxus_hash: None,
            git_hash: Some(parsed.content_hash.clone()),
            source_format: GitSyncSourceFormat::Markdown,
            supersedes_file_binding_id: None,
          });
          continue;
        }
      }
    }

    let already_matched_by_doc_id = parsed.doc_id.is_some_and(|did| myoxus_doc_ids.contains(&did));
    if already_matched_by_doc_id {
      continue;
    }

    if parsed.classification == ImportClassification::NewDoc
      || (parsed.classification == ImportClassification::ExistingDoc && !has_binding)
    {
      if !can_pull {
        debug!(repo_path = %parsed.repo_path, "new Git file skipped by direction policy");
        continue;
      }
      if parsed.classification == ImportClassification::ExistingDoc && !has_binding {
        debug!(
          repo_path = %parsed.repo_path,
          sync_id = ?parsed.sync_id,
          "ExistingDoc with no binding — treating as CreateInMyoxus"
        );
      }
      let sync_id = parsed.sync_id.unwrap_or_else(Uuid::new_v4);
      let doc_id = parsed.doc_id.unwrap_or_else(Uuid::new_v4);
      actions.push(SyncAction {
        binding_id: Uuid::nil(),
        doc_id,
        sync_id,
        action: ReconcileAction::CreateInMyoxus,
        repo_path: Some(parsed.repo_path.clone()),
        myoxus_moved: false,
        myoxus_repo_path: None,
        git_repo_path: Some(parsed.repo_path.clone()),
        baseline_repo_path: None,
        myoxus_hash: None,
        git_hash: Some(parsed.content_hash.clone()),
        source_format: GitSyncSourceFormat::Markdown,
        supersedes_file_binding_id: None,
      });
    }
  }
}

/// Stage 6: Plan unbound standalone non-Markdown documents (`.docx`, `.odt`,
/// `.pptx`, `binary_document`) discovered in Git.
fn plan_unbound_binary_docs(
  can_pull: bool,
  git_binary_docs: &[GitBinaryDocInput],
  matched_binary_paths: &std::collections::HashSet<&str>,
  actions: &mut Vec<SyncAction>,
) {
  for binary in git_binary_docs {
    if matched_binary_paths.contains(binary.repo_path.as_str()) {
      continue;
    }
    if !can_pull {
      debug!(
        repo_path = %binary.repo_path,
        source_format = binary.source_format.as_str(),
        "new non-Markdown Git document skipped by direction policy"
      );
      continue;
    }
    actions.push(SyncAction {
      binding_id: Uuid::nil(),
      doc_id: Uuid::new_v4(),
      sync_id: Uuid::new_v4(),
      action: ReconcileAction::CreateInMyoxus,
      repo_path: Some(binary.repo_path.clone()),
      myoxus_moved: false,
      myoxus_repo_path: None,
      git_repo_path: Some(binary.repo_path.clone()),
      baseline_repo_path: None,
      myoxus_hash: None,
      git_hash: Some(binary.content_hash.clone()),
      source_format: binary.source_format,
      supersedes_file_binding_id: binary.supersedes_file_binding_id,
    });
  }
}

/// Apply cutover exclusion policy to planned document actions before partial
/// batching: retires excluded bindings from Git on outgoing runs, or skips
/// them on pull-only runs, and drops unbound actions colliding with excluded
/// docs/paths.
pub fn apply_excluded_binding_cutover(
  actions: &mut Vec<SyncAction>,
  direction: SyncDirection,
  excluded_binding_ids: &std::collections::HashSet<Uuid>,
  excluded_doc_ids: &std::collections::HashSet<Uuid>,
  excluded_repo_paths: &std::collections::HashSet<String>,
) {
  if excluded_binding_ids.is_empty() {
    return;
  }
  if matches!(direction, SyncDirection::Bidirectional | SyncDirection::MyoxusToGit) {
    actions.retain(|action| {
      !(action.binding_id.is_nil()
        && (excluded_doc_ids.contains(&action.doc_id)
          || action
            .repo_path
            .as_deref()
            .is_some_and(|path| excluded_repo_paths.contains(path))))
    });
    for action in actions.iter_mut() {
      if excluded_binding_ids.contains(&action.binding_id) {
        action.action = ReconcileAction::DeleteInGit;
        action.repo_path = None;
      }
    }
  } else {
    for action in actions.iter_mut() {
      if excluded_binding_ids.contains(&action.binding_id)
        || (action.binding_id.is_nil()
          && (excluded_doc_ids.contains(&action.doc_id)
            || action
              .repo_path
              .as_deref()
              .is_some_and(|path| excluded_repo_paths.contains(path))))
      {
        action.action = ReconcileAction::SkippedByPolicy;
        action.repo_path = None;
      }
    }
  }
}

/// Full pure document reconciliation planner unifying Markdown and standalone
/// non-Markdown documents (`.docx`, `.odt`, `.pptx`, `binary_document`) through
/// one dual-baseline 3-way reconciliation pass.
#[expect(
  clippy::too_many_arguments,
  reason = "pure planner entrypoint preserves exact caller symmetry with plan_doc_sync_for_direction_with_workspace_docs"
)]
#[instrument(skip(
  myoxus_docs,
  all_workspace_doc_ids,
  existing_bindings,
  baselines,
  git_files,
  git_binary_docs
))]
pub fn plan_doc_sync_full(
  profile: &GitSyncProfile,
  direction: SyncDirection,
  myoxus_docs: &[MyoxusDocState],
  all_workspace_doc_ids: &std::collections::HashSet<Uuid>,
  existing_bindings: &[GitSyncBinding],
  baselines: &[(BindingId, BaselineState)],
  git_files: &[(String, String)],
  git_binary_docs: &[GitBinaryDocInput],
) -> DocReconcilePlan {
  info!(
    profile_id = %profile.id,
    direction = %direction,
    myoxus_docs = myoxus_docs.len(),
    all_workspace_docs = all_workspace_doc_ids.len(),
    git_files = git_files.len(),
    git_binary_docs = git_binary_docs.len(),
    bindings = existing_bindings.len(),
    "planning document sync"
  );

  let baseline_map: HashMap<BindingId, &BaselineState> = baselines.iter().map(|(id, b)| (*id, b)).collect();
  let myoxus_by_doc_id: HashMap<Uuid, &MyoxusDocState> = myoxus_docs.iter().map(|d| (d.doc_id, d)).collect();
  let myoxus_doc_ids: std::collections::HashSet<Uuid> = myoxus_docs.iter().map(|d| d.doc_id).collect();
  let binding_indexes = BindingIndexes::build(existing_bindings);

  let indexed = parse_and_index_git_docs(profile.workspace_id, git_files, git_binary_docs);
  let matched = match_active_bindings_and_renames(existing_bindings, &indexed, git_binary_docs);

  let can_push = matches!(direction, SyncDirection::Bidirectional | SyncDirection::MyoxusToGit);
  let can_pull = matches!(direction, SyncDirection::Bidirectional | SyncDirection::GitToMyoxus);

  let mut actions = Vec::new();
  let mut baseline_path_seeds = Vec::new();
  reconcile_active_bindings(
    profile,
    direction,
    existing_bindings,
    &myoxus_by_doc_id,
    &baseline_map,
    &matched.matched_git_by_binding,
    &mut actions,
    &mut baseline_path_seeds,
  );
  plan_unbound_myoxus_docs(
    direction,
    can_push,
    myoxus_docs,
    &binding_indexes,
    &indexed,
    &mut actions,
  );
  plan_unbound_git_docs(
    can_pull,
    &indexed,
    &matched.matched_binding_paths,
    &binding_indexes,
    &myoxus_by_doc_id,
    &myoxus_doc_ids,
    all_workspace_doc_ids,
    &mut actions,
  );
  plan_unbound_binary_docs(can_pull, git_binary_docs, &matched.matched_binary_paths, &mut actions);

  let mut result = DocReconcilePlan {
    run_id: Uuid::new_v4(),
    status: RunStatus::Completed,
    docs_created: 0,
    docs_updated: 0,
    docs_deleted: 0,
    conflicts_found: 0,
    error_message: None,
    error_class: None,
    commit_oid: None,
    actions: Vec::new(),
    baseline_path_seeds,
  };
  for item in &actions {
    match item.action {
      ReconcileAction::CreateInGit | ReconcileAction::CreateInMyoxus => result.docs_created += 1,
      ReconcileAction::PushToGit
      | ReconcileAction::PullToMyoxus
      | ReconcileAction::MoveInMyoxus
      | ReconcileAction::PullAndMoveInMyoxus => result.docs_updated += 1,
      ReconcileAction::DeleteInGit | ReconcileAction::DeleteInMyoxus => result.docs_deleted += 1,
      ReconcileAction::Conflict(_) | ReconcileAction::DeleteConflict(_) => result.conflicts_found += 1,
      _ => {}
    }
  }
  result.actions = actions;
  info!(
    created = result.docs_created,
    updated = result.docs_updated,
    deleted = result.docs_deleted,
    conflicts = result.conflicts_found,
    actions = result.actions.len(),
    "sync run completed"
  );
  result
}

#[cfg(test)]
mod tests {
  use super::*;
  use chrono::Utc;

  // ── Helpers ──────────────────────────────────────────────────────────

  fn make_profile(direction: SyncDirection) -> GitSyncProfile {
    let now = Utc::now();
    GitSyncProfile {
      id: Uuid::new_v4(),
      workspace_id: Uuid::new_v4(),
      owner_id: Uuid::new_v4(),
      repo_url: "https://example.com/repo.git".into(),
      branch: "main".into(),
      root_path: "content/".into(),
      manifest_path: crate::git_sync::export::GIT_SYNC_MANIFEST_PATH.into(),
      scope_revision: 0,
      force_full_projection: false,
      sync_direction: direction,
      trigger_mode: TriggerMode::Manual,
      polling_interval_secs: None,
      cron_expression: None,
      cron_timezone: None,
      cron_misfire_policy: None,
      cron_next_scheduled_at: None,
      cron_pending_misfire_scheduled_for: None,
      auth_method: AuthMethod::HttpsToken,
      credential_id: None,
      enabled: true,
      max_mirror_storage_mb: None,
      office_sync_mode: None,
      standalone_file_mode: None,
      created_at: now,
      updated_at: now,
    }
  }

  fn make_binding(profile_id: ProfileId, doc_id: Uuid, sync_id: Uuid) -> GitSyncBinding {
    let now = Utc::now();
    GitSyncBinding {
      id: Uuid::new_v4(),
      profile_id,
      workspace_id: Uuid::new_v4(),
      doc_id,
      sync_id,
      repo_path: "content/test.md".into(),
      last_commit_oid: None,
      content_hash: Some("oldhash".into()),
      structure_hash: None,
      baseline_repo_path: None,
      baseline_myoxus_path: None,
      source_format: myoxus_domain::git_sync::GitSyncSourceFormat::Markdown,
      source_blob_key: None,
      tombstone: false,
      created_at: now,
      updated_at: now,
    }
  }

  fn make_myoxus_doc(doc_id: Uuid, title: &str, hash: &str) -> MyoxusDocState {
    MyoxusDocState {
      doc_id,
      title: title.into(),
      markdown: Some(format!("# {title}\n\nContent")),
      content_hash: Some(hash.into()),
      folder_path: vec![],
      organizer_folder_ids: vec![],
      organizer_entry_id: None,
      planned_repo_path: None,
    }
  }

  // ── Empty inputs → no-op result ─────────────────────────────────────

  #[test]
  fn empty_inputs_produces_noop_result() {
    let profile = make_profile(SyncDirection::Bidirectional);
    let result = plan_doc_sync(&profile, &[], &[], &[], &[]);

    assert_eq!(result.status, RunStatus::Completed);
    assert_eq!(result.docs_created, 0);
    assert_eq!(result.docs_updated, 0);
    assert_eq!(result.docs_deleted, 0);
    assert_eq!(result.conflicts_found, 0);
    assert!(result.error_message.is_none());
  }

  // ── Myoxus docs only → all CreateInGit ──────────────────────────────

  #[test]
  fn myoxus_docs_only_creates_in_git() {
    let profile = make_profile(SyncDirection::Bidirectional);
    let doc1 = make_myoxus_doc(Uuid::new_v4(), "Doc One", "hash1");
    let doc2 = make_myoxus_doc(Uuid::new_v4(), "Doc Two", "hash2");

    let result = plan_doc_sync(&profile, &[doc1, doc2], &[], &[], &[]);

    assert_eq!(result.status, RunStatus::Completed);
    assert_eq!(result.docs_created, 2);
    assert_eq!(result.docs_updated, 0);
    assert_eq!(result.docs_deleted, 0);
  }

  // ── Git files only → all CreateInMyoxus ─────────────────────────────

  #[test]
  fn git_files_only_creates_in_myoxus() {
    let profile = make_profile(SyncDirection::Bidirectional);
    // Files without frontmatter = NewDoc classification
    let git_files = vec![
      ("content/new-doc.md".to_string(), "# New Doc\n\nHello\n".to_string()),
      ("content/another.md".to_string(), "# Another\n\nWorld\n".to_string()),
    ];

    let result = plan_doc_sync(&profile, &[], &[], &[], &git_files);

    assert_eq!(result.status, RunStatus::Completed);
    assert_eq!(result.docs_created, 2);
  }

  // ── Matching content → NoChange ─────────────────────────────────────

  #[test]
  fn matching_content_produces_no_change() {
    let profile = make_profile(SyncDirection::Bidirectional);
    let doc_id = Uuid::new_v4();
    let sync_id = Uuid::new_v4();
    let ws_id = profile.workspace_id;

    // Both sides have same content hash
    let content = "# Test\n\nSame content\n";
    let hash = crate::markdown::content_hash(content);

    let myoxus_doc = MyoxusDocState {
      doc_id,
      title: "Test".into(),
      markdown: Some(content.into()),
      content_hash: Some(hash.clone()),
      folder_path: vec![],
      organizer_folder_ids: vec![],
      organizer_entry_id: None,
      planned_repo_path: None,
    };

    // Build a git file with frontmatter so it gets classified as ExistingDoc
    let frontmatter =
      format!("---\nsync_id: {sync_id}\ndoc_id: {doc_id}\nworkspace_id: {ws_id}\ntitle: \"Test\"\n---\n{content}");

    let mut binding = make_binding(profile.id, doc_id, sync_id);
    binding.content_hash = Some(hash.clone());
    let baseline = (
      binding.id,
      BaselineState {
        content_hash: hash.clone(),
      },
    );

    let git_files = vec![("content/test.md".to_string(), frontmatter)];

    let result = plan_doc_sync(&profile, &[myoxus_doc], &[binding], &[baseline], &git_files);

    assert_eq!(result.status, RunStatus::Completed);
    assert_eq!(result.docs_created, 0);
    assert_eq!(result.docs_updated, 0);
    assert_eq!(result.docs_deleted, 0);
    assert_eq!(result.conflicts_found, 0);
  }

  // ── Tombstoned bindings are skipped ─────────────────────────────────

  #[test]
  fn tombstoned_bindings_are_skipped() {
    let profile = make_profile(SyncDirection::Bidirectional);
    let doc_id = Uuid::new_v4();
    let sync_id = Uuid::new_v4();

    let mut binding = make_binding(profile.id, doc_id, sync_id);
    binding.tombstone = true;

    let myoxus_doc = make_myoxus_doc(doc_id, "Test", "hash1");

    let result = plan_doc_sync(&profile, &[myoxus_doc], &[binding], &[], &[]);

    // The tombstoned binding is skipped, so the doc appears as "new" → CreateInGit
    assert_eq!(result.docs_created, 1);
  }

  // ── P21-15f: Full-workspace completeness — no docs silently skipped ─

  #[test]
  fn all_myoxus_docs_produce_actions() {
    let profile = make_profile(SyncDirection::Bidirectional);
    let docs: Vec<MyoxusDocState> = (0..5)
      .map(|i| make_myoxus_doc(Uuid::new_v4(), &format!("Doc {i}"), &format!("hash{i}")))
      .collect();

    let result = plan_doc_sync(&profile, &docs, &[], &[], &[]);

    // All 5 docs should produce CreateInGit actions
    assert_eq!(
      result.docs_created, 5,
      "all docs must be processed, none silently skipped"
    );
    assert_eq!(result.status, RunStatus::Completed);
  }

  #[test]
  fn all_git_files_produce_actions() {
    let profile = make_profile(SyncDirection::Bidirectional);
    let git_files: Vec<(String, String)> = (0..4)
      .map(|i| (format!("content/doc-{i}.md"), format!("# Doc {i}\n\nContent {i}\n")))
      .collect();

    let result = plan_doc_sync(&profile, &[], &[], &[], &git_files);

    assert_eq!(
      result.docs_created, 4,
      "all git files must be processed, none silently skipped"
    );
  }

  #[test]
  fn mixed_inputs_all_accounted_for() {
    let profile = make_profile(SyncDirection::Bidirectional);
    let doc_id = Uuid::new_v4();
    let sync_id = Uuid::new_v4();
    let ws_id = profile.workspace_id;

    // 1 existing binding with matching content (NoChange)
    let hash = crate::markdown::content_hash("# Existing\n\nSame\n");
    let myoxus_existing = MyoxusDocState {
      doc_id,
      title: "Existing".into(),
      markdown: Some("# Existing\n\nSame\n".into()),
      content_hash: Some(hash.clone()),
      folder_path: vec![],
      organizer_folder_ids: vec![],
      organizer_entry_id: None,
      planned_repo_path: None,
    };
    let mut binding = make_binding(profile.id, doc_id, sync_id);
    binding.repo_path = "content/existing.md".into();
    binding.content_hash = Some(hash.clone());
    let baseline = (
      binding.id,
      BaselineState {
        content_hash: hash.clone(),
      },
    );
    let git_existing = format!(
      "---\nsync_id: {sync_id}\ndoc_id: {doc_id}\nworkspace_id: {ws_id}\ntitle: \"Existing\"\n---\n# Existing\n\nSame\n"
    );

    // 1 new Myoxus doc (CreateInGit)
    let new_doc = make_myoxus_doc(Uuid::new_v4(), "New Doc", "newhash");

    // 1 new Git file (CreateInMyoxus)
    let new_git = ("content/from-git.md".to_string(), "# From Git\n\nHello\n".to_string());

    let result = plan_doc_sync(
      &profile,
      &[myoxus_existing, new_doc],
      &[binding],
      &[baseline],
      &[("content/existing.md".into(), git_existing), new_git],
    );

    // 1 CreateInGit + 1 CreateInMyoxus = 2 created, 0 updated, 0 conflicts
    assert_eq!(result.docs_created, 2);
    assert_eq!(result.docs_updated, 0);
    assert_eq!(result.conflicts_found, 0);
    assert_eq!(result.status, RunStatus::Completed);
  }

  // ── P53-A: ExistingDoc with no binding → CreateInMyoxus ────────────

  #[test]
  fn existing_doc_without_binding_creates_in_myoxus() {
    let profile = make_profile(SyncDirection::Bidirectional);
    let sync_id = Uuid::new_v4();
    let doc_id = Uuid::new_v4();
    let ws_id = profile.workspace_id;

    // Git file has valid frontmatter (ExistingDoc) but NO binding exists
    let frontmatter = format!(
      "---\nsync_id: {sync_id}\ndoc_id: {doc_id}\nworkspace_id: {ws_id}\ntitle: \"Orphan\"\n---\n# Orphan\n\nContent\n"
    );
    let git_files = vec![("content/orphan.md".to_string(), frontmatter)];

    let result = plan_doc_sync(&profile, &[], &[], &[], &git_files);

    assert_eq!(
      result.docs_created, 1,
      "ExistingDoc without binding must create in Myoxus"
    );
    assert!(
      result
        .actions
        .iter()
        .any(|a| a.action == ReconcileAction::CreateInMyoxus),
      "action must be CreateInMyoxus"
    );
    // Preserve the original sync_id from frontmatter
    assert!(
      result.actions.iter().any(|a| a.sync_id == sync_id),
      "sync_id from frontmatter must be preserved"
    );
  }

  #[test]
  fn existing_doc_with_binding_not_duplicated() {
    let profile = make_profile(SyncDirection::Bidirectional);
    let doc_id = Uuid::new_v4();
    let sync_id = Uuid::new_v4();
    let ws_id = profile.workspace_id;
    let hash = crate::markdown::content_hash("# Bound\n\nContent\n");

    let mut binding = make_binding(profile.id, doc_id, sync_id);
    binding.repo_path = "content/bound.md".into();
    binding.content_hash = Some(hash.clone());
    let baseline = (
      binding.id,
      BaselineState {
        content_hash: hash.clone(),
      },
    );

    let myoxus_doc = MyoxusDocState {
      doc_id,
      title: "Bound".into(),
      markdown: Some("# Bound\n\nContent\n".into()),
      content_hash: Some(hash.clone()),
      folder_path: vec![],
      organizer_folder_ids: vec![],
      organizer_entry_id: None,
      planned_repo_path: None,
    };

    let frontmatter = format!(
      "---\nsync_id: {sync_id}\ndoc_id: {doc_id}\nworkspace_id: {ws_id}\ntitle: \"Bound\"\n---\n# Bound\n\nContent\n"
    );
    let git_files = vec![("content/bound.md".to_string(), frontmatter)];
    let result = plan_doc_sync(&profile, &[myoxus_doc], &[binding], &[baseline], &git_files);
    assert_eq!(result.docs_created, 0, "bound doc must not be re-created");
  }

  // ── P53-B: SyncAction includes repo_path for new git files ────────

  #[test]
  fn new_git_file_action_has_repo_path() {
    let profile = make_profile(SyncDirection::Bidirectional);
    let git_files = vec![("content/new-file.md".to_string(), "# New\n\nHello\n".to_string())];

    let result = plan_doc_sync(&profile, &[], &[], &[], &git_files);

    assert_eq!(result.docs_created, 1);
    let action = &result.actions[0];
    assert_eq!(action.action, ReconcileAction::CreateInMyoxus);
    assert_eq!(
      action.repo_path.as_deref(),
      Some("content/new-file.md"),
      "repo_path must be set for new git files"
    );
  }

  // ── CreateInGit action has repo_path=None (derived by persist layer from title)

  #[test]
  fn create_in_git_action_has_no_repo_path() {
    let profile = make_profile(SyncDirection::Bidirectional);
    let doc = make_myoxus_doc(Uuid::new_v4(), "My Document", "hash1");

    let result = plan_doc_sync(&profile, &[doc], &[], &[], &[]);

    assert_eq!(result.docs_created, 1);
    let action = &result.actions[0];
    assert_eq!(action.action, ReconcileAction::CreateInGit);
    assert!(
      action.repo_path.is_none(),
      "CreateInGit must have repo_path=None (derived from doc title by persist layer)"
    );
  }

  // ── CreateInMyoxus action carries actual git file path (not derived from title)

  #[test]
  fn create_in_myoxus_action_has_actual_git_path() {
    let profile = make_profile(SyncDirection::Bidirectional);
    let git_files = vec![
      (
        "content/projektplan-q1.md".to_string(),
        "# Projektplan Q1\n\nDetails\n".to_string(),
      ),
      (
        "content/subfolder/notes.md".to_string(),
        "# Notes\n\nMore\n".to_string(),
      ),
    ];

    let result = plan_doc_sync(&profile, &[], &[], &[], &git_files);

    assert_eq!(result.docs_created, 2);
    for action in &result.actions {
      assert_eq!(action.action, ReconcileAction::CreateInMyoxus);
      assert!(
        action.repo_path.is_some(),
        "CreateInMyoxus must carry the actual git file path"
      );
    }
    let paths: Vec<_> = result.actions.iter().filter_map(|a| a.repo_path.as_deref()).collect();
    assert!(paths.contains(&"content/projektplan-q1.md"), "must contain actual path");
    assert!(
      paths.contains(&"content/subfolder/notes.md"),
      "must contain subfolder path"
    );
  }

  // ── P53-C: Re-sync with matching doc_id → NoChange, not CreateInGit

  #[test]
  fn resync_doc_with_matching_git_file_no_duplicate_create() {
    let profile = make_profile(SyncDirection::Bidirectional);
    let doc_id = Uuid::new_v4();
    let sync_id = Uuid::new_v4();
    let ws_id = profile.workspace_id;
    let content = "# Re-synced\n\nSame content\n";
    let hash = crate::markdown::content_hash(content);

    // Myoxus doc exists but has NO binding
    let myoxus_doc = MyoxusDocState {
      doc_id,
      title: "Re-synced".into(),
      markdown: Some(content.into()),
      content_hash: Some(hash.clone()),
      folder_path: vec![],
      organizer_folder_ids: vec![],
      organizer_entry_id: None,
      planned_repo_path: None,
    };

    // Git file references this doc_id in frontmatter, same content
    let frontmatter =
      format!("---\nsync_id: {sync_id}\ndoc_id: {doc_id}\nworkspace_id: {ws_id}\ntitle: \"Re-synced\"\n---\n{content}");
    let git_files = vec![("content/re-synced.md".to_string(), frontmatter)];

    // NO bindings passed — simulates stale/missing binding state
    let result = plan_doc_sync(&profile, &[myoxus_doc], &[], &[], &git_files);

    // Both sides have same content → NoChange, NOT CreateInGit + CreateInMyoxus
    assert_eq!(result.docs_created, 0, "matching content must not inflate create count");
    assert_eq!(result.docs_updated, 0);
    // Should produce NoChange action, not CreateInGit
    assert!(
      !result.actions.iter().any(|a| a.action == ReconcileAction::CreateInGit),
      "must not generate CreateInGit when git file already exists for this doc"
    );
  }

  // ── P53-C-02: Re-sync counter — no duplicate CreateInGit actions ────

  #[test]
  fn resync_with_existing_bindings_and_matching_content_no_duplicate_create() {
    // Scenario: Initial sync produced CreateInGit actions.
    // On re-sync, bindings now exist and content matches on both sides.
    // Verify: no CreateInGit actions are generated (all should be NoChange).
    let profile = make_profile(SyncDirection::Bidirectional);
    let doc_id = Uuid::new_v4();
    let sync_id = Uuid::new_v4();
    let ws_id = profile.workspace_id;
    let content = "# Doc\n\nContent\n";
    let hash = crate::markdown::content_hash(content);

    // Myoxus doc exists
    let myoxus_doc = MyoxusDocState {
      doc_id,
      title: "Doc".into(),
      markdown: Some(content.into()),
      content_hash: Some(hash.clone()),
      folder_path: vec![],
      organizer_folder_ids: vec![],
      organizer_entry_id: None,
      planned_repo_path: None,
    };

    // Binding exists (was created during first sync)
    let mut binding = make_binding(profile.id, doc_id, sync_id);
    binding.repo_path = "content/doc.md".into();
    binding.content_hash = Some(hash.clone());
    let baseline = (
      binding.id,
      BaselineState {
        content_hash: hash.clone(),
      },
    );

    // Git file exists with same content
    let frontmatter =
      format!("---\nsync_id: {sync_id}\ndoc_id: {doc_id}\nworkspace_id: {ws_id}\ntitle: \"Doc\"\n---\n{content}");
    let git_files = vec![("content/doc.md".to_string(), frontmatter)];

    let result = plan_doc_sync(&profile, &[myoxus_doc], &[binding], &[baseline], &git_files);

    // With matching content and existing binding+baseline, no creates should occur
    assert_eq!(
      result.docs_created, 0,
      "re-sync with matching content must not create duplicates"
    );
    assert_eq!(result.docs_updated, 0, "re-sync with matching content must not update");
    assert!(
      !result.actions.iter().any(|a| a.action == ReconcileAction::CreateInGit),
      "must not generate CreateInGit when binding exists and content matches"
    );
  }

  // ── P51-D-08: Both sides changed with baseline → Conflict ──────────

  #[test]
  fn both_changed_produces_conflict() {
    let profile = make_profile(SyncDirection::Bidirectional);
    let doc_id = Uuid::new_v4();
    let sync_id = Uuid::new_v4();
    let ws_id = profile.workspace_id;

    // Baseline content hash (the last known common state)
    let baseline_content = "# Doc\n\nOriginal content\n";
    let baseline_hash = crate::markdown::content_hash(baseline_content);

    // Myoxus doc has DIFFERENT content than baseline
    let myoxus_content = "# Doc\n\nMyoxus edited version\n";
    let myoxus_hash = crate::markdown::content_hash(myoxus_content);
    assert_ne!(myoxus_hash, baseline_hash, "precondition: myoxus differs from baseline");

    let myoxus_doc = MyoxusDocState {
      doc_id,
      title: "Doc".into(),
      markdown: Some(myoxus_content.into()),
      content_hash: Some(myoxus_hash),
      folder_path: vec![],
      organizer_folder_ids: vec![],
      organizer_entry_id: None,
      planned_repo_path: None,
    };

    // Git file has DIFFERENT content than both baseline and Myoxus
    let git_content = "# Doc\n\nGit edited version\n";
    let git_hash = crate::markdown::content_hash(git_content);
    assert_ne!(git_hash, baseline_hash, "precondition: git differs from baseline");
    assert_ne!(
      git_hash,
      crate::markdown::content_hash(myoxus_content),
      "precondition: git differs from myoxus"
    );

    let frontmatter =
      format!("---\nsync_id: {sync_id}\ndoc_id: {doc_id}\nworkspace_id: {ws_id}\ntitle: \"Doc\"\n---\n{git_content}");
    let git_files = vec![("content/doc.md".to_string(), frontmatter)];

    // Binding exists with baseline pointing to original content
    let mut binding = make_binding(profile.id, doc_id, sync_id);
    binding.repo_path = "content/doc.md".into();
    let baseline = (
      binding.id,
      BaselineState {
        content_hash: baseline_hash,
      },
    );

    let result = plan_doc_sync(&profile, &[myoxus_doc], &[binding], &[baseline], &git_files);

    assert_eq!(result.status, RunStatus::Completed);
    assert_eq!(result.conflicts_found, 1, "both sides changed → must detect conflict");
    assert!(
      result
        .actions
        .iter()
        .any(|a| matches!(a.action, ReconcileAction::Conflict(_))),
      "must produce Conflict action type"
    );
    assert_eq!(result.docs_created, 0, "conflict must not create");
    assert_eq!(result.docs_updated, 0, "conflict must not update");
  }

  #[test]
  fn resync_doc_with_changed_git_file_produces_conflict() {
    let profile = make_profile(SyncDirection::Bidirectional);
    let doc_id = Uuid::new_v4();
    let sync_id = Uuid::new_v4();
    let ws_id = profile.workspace_id;

    // Myoxus doc
    let myoxus_doc = MyoxusDocState {
      doc_id,
      title: "Doc".into(),
      markdown: Some("# Doc\n\nMyoxus version\n".into()),
      content_hash: Some(crate::markdown::content_hash("# Doc\n\nMyoxus version\n")),
      folder_path: vec![],
      organizer_folder_ids: vec![],
      organizer_entry_id: None,
      planned_repo_path: None,
    };

    // Git file with different content
    let frontmatter = format!(
      "---\nsync_id: {sync_id}\ndoc_id: {doc_id}\nworkspace_id: {ws_id}\ntitle: \"Doc\"\n---\n# Doc\n\nGit version\n"
    );
    let git_files = vec![("content/doc.md".to_string(), frontmatter)];

    let result = plan_doc_sync(&profile, &[myoxus_doc], &[], &[], &git_files);

    // Different content, no baseline → conflict (not 2x create)
    assert_eq!(result.docs_created, 0, "must not create when content differs");
    assert_eq!(
      result.conflicts_found, 1,
      "different content without baseline → conflict"
    );
  }

  #[test]
  fn r2_foreign_workspace_frontmatter_is_quarantined() {
    let profile = make_profile(SyncDirection::Bidirectional);
    let doc_id = Uuid::new_v4();
    let sync_id = Uuid::new_v4();
    let foreign_ws = Uuid::new_v4();
    let frontmatter = format!(
      "---\nsync_id: {sync_id}\ndoc_id: {doc_id}\nworkspace_id: {foreign_ws}\ntitle: \"Foreign\"\n---\n# Foreign\n"
    );
    let result = plan_doc_sync(&profile, &[], &[], &[], &[("content/foreign.md".into(), frontmatter)]);
    assert_eq!(result.docs_created, 0);
    assert_eq!(result.docs_updated, 0);
    assert!(result.actions.is_empty(), "foreign workspace_id must be quarantined");
  }

  #[test]
  fn r2_unbound_doc_id_matching_non_exported_workspace_doc_emits_conflict() {
    let profile = make_profile(SyncDirection::Bidirectional);
    let protected_doc_id = Uuid::new_v4();
    let sync_id = Uuid::new_v4();
    let ws_id = profile.workspace_id;
    let frontmatter = format!(
      "---\nsync_id: {sync_id}\ndoc_id: {protected_doc_id}\nworkspace_id: {ws_id}\ntitle: \"Crafted\"\n---\n# Crafted\n"
    );
    let all_docs = std::collections::HashSet::from([protected_doc_id]);
    let result = plan_doc_sync_for_direction_with_workspace_docs(
      &profile,
      SyncDirection::Bidirectional,
      &[],
      &all_docs,
      &[],
      &[],
      &[("content/crafted.md".into(), frontmatter)],
    );
    assert_eq!(result.docs_created, 0);
    assert_eq!(result.conflicts_found, 1);
    assert!(
      result
        .actions
        .iter()
        .any(|a| a.doc_id == protected_doc_id && matches!(a.action, ReconcileAction::Conflict(_)))
    );
  }

  #[test]
  fn r2_tombstoned_binding_emits_delete_conflict_or_quarantines() {
    let profile = make_profile(SyncDirection::Bidirectional);
    let doc_id = Uuid::new_v4();
    let sync_id = Uuid::new_v4();
    let ws_id = profile.workspace_id;
    let mut tombstoned = make_binding(profile.id, doc_id, sync_id);
    tombstoned.workspace_id = ws_id;
    tombstoned.tombstone = true;
    let frontmatter = format!(
      "---\nsync_id: {sync_id}\ndoc_id: {doc_id}\nworkspace_id: {ws_id}\ntitle: \"Resurrect\"\n---\n# Resurrect\n"
    );

    // When doc still exists in workspace docs -> DeleteConflict (never CreateInMyoxus).
    let with_doc = plan_doc_sync_for_direction_with_workspace_docs(
      &profile,
      SyncDirection::Bidirectional,
      &[],
      &std::collections::HashSet::from([doc_id]),
      std::slice::from_ref(&tombstoned),
      &[],
      &[("content/resurrect.md".into(), frontmatter.clone())],
    );
    assert_eq!(with_doc.docs_created, 0);
    assert_eq!(with_doc.conflicts_found, 1);
    assert!(
      with_doc
        .actions
        .iter()
        .any(|a| matches!(a.action, ReconcileAction::DeleteConflict(_)))
    );

    // When doc was permanently deleted -> quarantined (no CreateInMyoxus, no invalid conflict FK).
    let without_doc = plan_doc_sync_for_direction_with_workspace_docs(
      &profile,
      SyncDirection::Bidirectional,
      &[],
      &std::collections::HashSet::new(),
      &[tombstoned],
      &[],
      &[("content/resurrect.md".into(), frontmatter)],
    );
    assert_eq!(without_doc.docs_created, 0);
    assert_eq!(without_doc.conflicts_found, 0);
    assert!(without_doc.actions.is_empty());
  }

  #[test]
  fn plain_markdown_move_detected_uniquely_and_fails_closed_when_ambiguous() {
    let profile = make_profile(SyncDirection::Bidirectional);
    let doc_id = Uuid::new_v4();
    let sync_id = Uuid::new_v4();
    let body = "# Unique Note\n\nBody text\n";
    let body_hash = crate::markdown::content_hash(body);

    let mut binding = make_binding(profile.id, doc_id, sync_id);
    binding.workspace_id = profile.workspace_id;
    binding.repo_path = "content/Team/Old.md".into();
    binding.baseline_repo_path = Some("content/Team/Old.md".into());
    binding.baseline_myoxus_path = Some("content/team/old.md".into());
    binding.content_hash = Some(body_hash.clone());

    let myoxus_doc = MyoxusDocState {
      doc_id,
      title: "Unique Note".into(),
      markdown: Some(body.into()),
      content_hash: Some(body_hash.clone()),
      folder_path: vec!["Team".into()],
      organizer_folder_ids: vec!["f-team".into()],
      organizer_entry_id: Some("e-1".into()),
      planned_repo_path: Some("content/team/old.md".into()),
    };
    let baselines = vec![(
      binding.id,
      BaselineState {
        content_hash: body_hash.clone(),
      },
    )];

    // Unique move -> MoveInMyoxus without delete+create.
    let unique = plan_doc_sync(
      &profile,
      std::slice::from_ref(&myoxus_doc),
      std::slice::from_ref(&binding),
      &baselines,
      &[("content/Archive/Moved.md".into(), body.into())],
    );
    assert_eq!(unique.actions.len(), 1);
    assert_eq!(unique.actions[0].action, ReconcileAction::MoveInMyoxus);
    assert_eq!(unique.actions[0].repo_path.as_deref(), Some("content/Archive/Moved.md"));
    assert_eq!(unique.docs_updated, 1);

    // Ambiguous duplicate content in two new paths -> fails closed (delete + 2 creates).
    let ambiguous = plan_doc_sync(
      &profile,
      std::slice::from_ref(&myoxus_doc),
      std::slice::from_ref(&binding),
      &baselines,
      &[
        ("content/Archive/CopyA.md".into(), body.into()),
        ("content/Archive/CopyB.md".into(), body.into()),
      ],
    );
    assert!(
      ambiguous
        .actions
        .iter()
        .all(|a| !matches!(a.action, ReconcileAction::MoveInMyoxus))
    );
    assert!(
      ambiguous
        .actions
        .iter()
        .any(|a| matches!(a.action, ReconcileAction::DeleteInMyoxus))
    );
  }

  #[test]
  fn dual_baseline_detects_rename_vs_rename_and_pre1131_heal_and_seed() {
    let profile = make_profile(SyncDirection::Bidirectional);
    let doc_id = Uuid::new_v4();
    let sync_id = Uuid::new_v4();
    let ws = profile.workspace_id;
    let body = "Stable body";
    let body_hash = crate::markdown::content_hash(body);
    let fm = format!("---\nsync_id: {sync_id}\ndoc_id: {doc_id}\nworkspace_id: {ws}\ntitle: \"Alpha\"\n---\n{body}");
    let git_hash = crate::markdown::content_hash(body);

    // 1. Bilateral move -> RenameVsRename with both paths & baseline path populated.
    let mut binding = make_binding(profile.id, doc_id, sync_id);
    binding.workspace_id = ws;
    binding.repo_path = "content/Team/Alpha.md".into();
    binding.baseline_repo_path = Some("content/Team/Alpha.md".into());
    binding.baseline_myoxus_path = Some("content/team/alpha.md".into());
    binding.content_hash = Some(git_hash.clone());
    let doc_moved = MyoxusDocState {
      doc_id,
      title: "Alpha".into(),
      markdown: Some(body.into()),
      content_hash: Some(body_hash.clone()),
      folder_path: vec!["Engineering".into()],
      organizer_folder_ids: vec!["f-eng".into()],
      organizer_entry_id: Some("e-1".into()),
      planned_repo_path: Some("content/engineering/alpha.md".into()),
    };
    let baselines = vec![(
      binding.id,
      BaselineState {
        content_hash: body_hash.clone(),
      },
    )];
    let rvr = plan_doc_sync(
      &profile,
      &[doc_moved],
      &[binding.clone()],
      &baselines,
      &[("content/Archive/Alpha.md".into(), fm.clone())],
    );
    assert_eq!(rvr.conflicts_found, 1);
    assert_eq!(
      rvr.actions[0].action,
      ReconcileAction::Conflict(ConflictType::RenameVsRename)
    );
    assert_eq!(
      rvr.actions[0].myoxus_repo_path.as_deref(),
      Some("content/engineering/alpha.md")
    );
    assert_eq!(
      rvr.actions[0].git_repo_path.as_deref(),
      Some("content/Archive/Alpha.md")
    );
    assert_eq!(
      rvr.actions[0].baseline_repo_path.as_deref(),
      Some("content/Team/Alpha.md")
    );

    // 2. Upgraded pre-1131 row at Organizer root while Git lives in subfolder -> MoveInMyoxus heal.
    let mut legacy = binding.clone();
    legacy.baseline_myoxus_path = None;
    let root_doc = MyoxusDocState {
      doc_id,
      title: "Alpha".into(),
      markdown: Some(body.into()),
      content_hash: Some(body_hash.clone()),
      folder_path: vec![],
      organizer_folder_ids: vec![],
      organizer_entry_id: None,
      planned_repo_path: Some("content/alpha.md".into()),
    };
    let healed = plan_doc_sync(
      &profile,
      &[root_doc],
      &[legacy],
      &baselines,
      &[("content/Team/Alpha.md".into(), fm.clone())],
    );
    assert_eq!(healed.actions[0].action, ReconcileAction::MoveInMyoxus);
    assert_eq!(healed.actions[0].repo_path.as_deref(), Some("content/Team/Alpha.md"));

    // 3. Upgraded pre-1131 row at root with mixed-case root file -> NoChange + baseline_path_seeds.
    let mut legacy_root = binding;
    legacy_root.repo_path = "content/Alpha.md".into();
    legacy_root.baseline_repo_path = Some("content/Alpha.md".into());
    legacy_root.baseline_myoxus_path = None;
    let root_doc_2 = MyoxusDocState {
      doc_id,
      title: "Alpha".into(),
      markdown: Some(body.into()),
      content_hash: Some(body_hash),
      folder_path: vec![],
      organizer_folder_ids: vec![],
      organizer_entry_id: None,
      planned_repo_path: Some("content/alpha.md".into()),
    };
    let seeded = plan_doc_sync(
      &profile,
      &[root_doc_2],
      &[legacy_root],
      &baselines,
      &[("content/Alpha.md".into(), fm)],
    );
    assert_eq!(seeded.actions[0].action, ReconcileAction::NoChange);
    assert_eq!(seeded.baseline_path_seeds.len(), 1);
    assert_eq!(seeded.baseline_path_seeds[0].baseline_myoxus_path, "content/alpha.md");
  }
}
