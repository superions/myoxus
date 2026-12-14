// SPDX-License-Identifier: AGPL-3.0-or-later
//! Stage 2 (Loading & Planning): modular orchestration for fail-closed state
//! loading, effective path coordinates, document/file projection, 3-way
//! reconciliation + partial-sync batching, inbound document preparation, and
//! derived overview/manifest publication planning.
//!
//! Submodules:
//! - [`load`] — fail-closed DB inventory, bindings, baselines, and single-pass
//!   Git working-tree scan.
//! - [`coordinates`] — effective repository link coordinates, folder casing,
//!   and Git-move detection.
//! - [`projection`] — incremental document projection, legacy file-binding
//!   promotion guard, canonical non-Markdown `M_L` hashing, and file-pipeline
//!   reconciliation.
//! - [`reconcile_stage`] — 3-way document reconciliation, pre-partial cutover
//!   and scan-quarantine filtering, partial-sync batching, Organizer placement,
//!   and inbound document preparation.
//! - [`manifest_stage`] — final path validation, post-run planned paths, and
//!   overview/manifest publication planning.

mod coordinates;
mod load;
mod manifest_stage;
mod projection;
mod reconcile_stage;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use uuid::Uuid;

use myoxus_application::git_sync::doc_reconcile_plan::{BaselinePathSeed, MyoxusDocState, SyncAction};
use myoxus_application::git_sync::export::GitSyncManifest;
use myoxus_application::git_sync::file_reconcile::FileReconcileAction;
use myoxus_application::git_sync::hierarchy::{self, PreparedOrganizerPlan};
use myoxus_application::git_sync::reconcile::BaselineState;
use myoxus_application::markdown::AdmittedMarkdownAttachment;
use myoxus_domain::git_sync::{BindingId, GitSyncBinding, GitSyncFileBinding};

use super::RunnerServices;
use super::admission::PreparedSyncContext;
use crate::git_sync_engine::{error::SyncError, executor, loader, partial};

/// Result of the file reconcile phase (load states, pure reconcile, return actions).
pub(super) struct FileReconcileResult {
  pub actions: Vec<FileReconcileAction>,
  pub denied: usize,
  pub warned: usize,
  /// All admitted non-Markdown file paths observed in Git, used by guarded
  /// empty-folder pruning so directories containing binary assets are never pruned.
  pub git_object_paths: Vec<String>,
  /// State-loading errors are fatal: treating them as an empty side would
  /// manufacture deletes, conflicts, or false success.
  pub error: Option<SyncError>,
}

/// Complete fail-closed DB + Git state loaded before reconciliation planning.
pub(super) struct LoadedSyncState {
  pub ctx: PreparedSyncContext,
  pub load_result: loader::LoadResult,
  pub myoxus_docs: Vec<MyoxusDocState>,
  pub bindings: Vec<GitSyncBinding>,
  pub file_bindings: Vec<GitSyncFileBinding>,
  pub previous_manifest: Option<GitSyncManifest>,
  pub git_files: Vec<(String, String)>,
  pub non_markdown_docs: Vec<loader::LoadedGitDocument>,
  pub observed_git_paths: BTreeSet<String>,
  /// Complete unfiltered regular-file paths observed under `root_path` in the single pass.
  pub all_worktree_paths: BTreeSet<String>,
  pub quarantined_git_paths: HashSet<String>,
  pub non_markdown_snapshots: HashMap<Uuid, Vec<u8>>,
  /// Documents quarantined during scanning (oversized/unreadable/MIME-denied)
  /// or canonical `M_L` hashing (removed/ambiguous bound attachment block)
  /// that must be skipped before partial-batch admission without touching Git.
  pub quarantined_doc_ids: HashSet<Uuid>,
  pub baselines: Vec<(BindingId, BaselineState)>,
  pub planned_paths: HashMap<Uuid, String>,
  pub stored_folder_repo_dirs: HashMap<String, String>,
  pub effective_link_paths: HashMap<Uuid, String>,
  pub projection_selection: loader::ProjectionSelection,
  pub projection_metrics: loader::ProjectionMetrics,
  pub projection_capture: myoxus_application::markdown::PreparedMarkdownBatchExport,
  pub file_reconcile_result: FileReconcileResult,
  pub asset_keys_by_path: HashMap<String, String>,
  pub admitted_assets_by_path: HashMap<String, AdmittedMarkdownAttachment>,
  pub asset_paths: HashMap<String, String>,
}

/// Complete pre-mutation execution plan handed from [`load_and_plan_sync`] to
/// Stage 3 (`execution`).
pub(super) struct PreparedSyncPlan {
  pub ctx: PreparedSyncContext,
  pub myoxus_docs: Vec<MyoxusDocState>,
  pub bindings: Vec<GitSyncBinding>,
  pub file_bindings: Vec<GitSyncFileBinding>,
  pub git_files: Vec<(String, String)>,
  pub non_markdown_snapshots: HashMap<Uuid, Vec<u8>>,
  pub reference_external_ids: HashMap<Uuid, String>,
  pub used_fresh_document_graph: bool,
  pub projection_metrics: loader::ProjectionMetrics,
  pub file_reconcile_result: FileReconcileResult,
  pub partial_batch: partial::PartialBatch,
  pub doc_actions: Vec<SyncAction>,
  pub baseline_path_seeds: Vec<BaselinePathSeed>,
  pub post_run_planned_paths: HashMap<Uuid, String>,
  pub organizer_plan: Option<PreparedOrganizerPlan>,
  pub folders_synced: i32,
  pub failed_partial_doc_ids: Vec<Uuid>,
  pub failed_partial_action_keys: Vec<partial::PartialActionKey>,
  pub prepared_myoxus_documents: executor::PreparedMyoxusDocumentActions,
  pub docs_created: i32,
  pub docs_updated: i32,
  pub docs_deleted: i32,
  pub doc_conflicts_found: i32,
  pub prepared_manifest: GitSyncManifest,
  pub overview_writes: BTreeMap<String, Vec<u8>>,
  pub overview_deletes: Vec<String>,
}

/// Stage 2: load DB and Git state fail-closed, classify working-tree files in
/// one pass, reconcile documents and files against dual baselines, claim any
/// partial-sync batch, and prepare inbound document payloads plus derived
/// overviews/manifest.
pub(super) async fn load_and_plan_sync(
  services: &RunnerServices<'_>,
  ctx: PreparedSyncContext,
) -> Result<PreparedSyncPlan, SyncError> {
  let loaded = load_sync_state(services, ctx).await?;
  plan_sync_work(services, loaded).await
}

/// Stage 2a handoff: raw fail-closed DB inventory, bindings, baselines, live
/// MIME policy, and single-pass Git working-tree scan before path coordination.
pub(super) struct LoadedWorktreeAndBindings {
  pub(super) ctx: PreparedSyncContext,
  pub(super) open_partial_before_load: Option<myoxus_domain::git_sync::GitSyncPartialSession>,
  pub(super) last_sync: Option<chrono::DateTime<chrono::Utc>>,
  pub(super) load_result: loader::LoadResult,
  pub(super) myoxus_docs: Vec<MyoxusDocState>,
  pub(super) bindings: Vec<GitSyncBinding>,
  pub(super) file_bindings: Vec<GitSyncFileBinding>,
  pub(super) previous_manifest: Option<GitSyncManifest>,
  pub(super) mime_config: myoxus_application::mime_policy::MimePolicyConfig,
  pub(super) git_files: Vec<(String, String)>,
  pub(super) non_markdown_docs: Vec<loader::LoadedGitDocument>,
  pub(super) scanned_file_items: Vec<loader::LoadedFileItem>,
  pub(super) observed_git_paths: BTreeSet<String>,
  pub(super) all_worktree_paths: BTreeSet<String>,
  pub(super) quarantined_git_paths: HashSet<String>,
  pub(super) superseded_file_binding_ids: HashSet<Uuid>,
  pub(super) scanned_files_denied: usize,
  pub(super) scanned_files_warned: usize,
  pub(super) baselines: Vec<(BindingId, BaselineState)>,
}

/// Stage 2b handoff: resolved repository link coordinates, prefix-preserving
/// folder directory casing, and detected Myoxus/Git path moves.
pub(super) struct EffectivePathCoordinates {
  pub(super) planned_paths: HashMap<Uuid, String>,
  pub(super) stored_folder_repo_dirs: HashMap<String, String>,
  pub(super) effective_link_paths: HashMap<Uuid, String>,
  pub(super) baseline_projection_paths: HashMap<Uuid, String>,
  pub(super) myoxus_moved_doc_ids: HashSet<Uuid>,
  pub(super) git_moved_doc_ids: HashSet<Uuid>,
  pub(super) baseline_coordinate_doc_ids: HashSet<Uuid>,
  pub(super) baseline_myoxus_paths: HashMap<Uuid, String>,
}

/// Stage 2d-1 handoff: 3-way document actions after cutover/quarantine
/// filtering and partial-sync batch admission.
pub(super) struct PlannedDocBatch {
  pub(super) baseline_path_seeds: Vec<BaselinePathSeed>,
  pub(super) partial_batch: partial::PartialBatch,
  pub(super) doc_actions: Vec<SyncAction>,
  pub(super) failed_partial_doc_ids: Vec<Uuid>,
  pub(super) failed_partial_action_keys: Vec<partial::PartialActionKey>,
}

/// Stage 2d-2 handoff: prepared inbound document snapshots, Organizer folder
/// plan (with ambiguity quarantine applied), and run counters.
pub(super) struct PreparedInboundMutations {
  pub(super) doc_actions: Vec<SyncAction>,
  pub(super) failed_partial_doc_ids: Vec<Uuid>,
  pub(super) failed_partial_action_keys: Vec<partial::PartialActionKey>,
  pub(super) prepared_myoxus_documents: executor::PreparedMyoxusDocumentActions,
  pub(super) org_output: hierarchy::InboundOrganizerPlanOutput,
  pub(super) post_plan_organizer_snapshot: myoxus_application::organizer::OrganizerSnapshot,
  pub(super) post_run_organizer_folders: Vec<myoxus_application::git_sync::export::GitSyncManifestFolder>,
  pub(super) merged_folder_repo_dirs: HashMap<String, String>,
  pub(super) folders_synced: i32,
  pub(super) docs_created: i32,
  pub(super) docs_updated: i32,
  pub(super) docs_deleted: i32,
  pub(super) doc_conflicts_found: i32,
}

async fn load_sync_state(
  services: &RunnerServices<'_>,
  ctx: PreparedSyncContext,
) -> Result<LoadedSyncState, SyncError> {
  let mut raw = load::load_worktree_and_bindings(services, ctx).await?;
  let coords = coordinates::build_effective_path_coordinates(services, &mut raw).await?;
  projection::select_and_project_documents(services, raw, coords).await
}

async fn plan_sync_work(
  services: &RunnerServices<'_>,
  mut loaded: LoadedSyncState,
) -> Result<PreparedSyncPlan, SyncError> {
  let batch = reconcile_stage::plan_documents_and_partial_batch(services, &mut loaded).await?;
  let inbound = reconcile_stage::prepare_inbound_organizer_and_documents(
    services,
    &mut loaded,
    batch.doc_actions,
    batch.partial_batch.has_more,
    batch.failed_partial_doc_ids,
    batch.failed_partial_action_keys,
  )
  .await?;
  manifest_stage::validate_final_paths_and_prepare_manifest(
    services,
    loaded,
    batch.partial_batch,
    batch.baseline_path_seeds,
    inbound,
  )
  .await
}
