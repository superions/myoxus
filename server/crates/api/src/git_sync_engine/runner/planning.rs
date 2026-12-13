// SPDX-License-Identifier: AGPL-3.0-or-later
//! Stage 2 (Loading & Planning): fail-closed workspace/Git state loading,
//! file-pipeline reconciliation, document projection, 3-way document
//! reconciliation, partial-sync batching, inbound document preparation, and
//! derived overview/manifest publication planning.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use tracing::{debug, info, trace, warn};
use uuid::Uuid;

use myoxus_application::git_sync::doc_reconcile_plan::{self, BaselinePathSeed, MyoxusDocState, SyncAction};
use myoxus_application::git_sync::export::{self, GitSyncManifest, PathPlanDocument};
use myoxus_application::git_sync::file_reconcile::{self, FileReconcileAction, GitFileEntry};
use myoxus_application::git_sync::hierarchy::{
  self, InboundOrganizerDocument, InboundOrganizerPlanInput, PreparedOrganizerPlan,
};
use myoxus_application::git_sync::import::{self, ImportClassification};
use myoxus_application::git_sync::projection;
use myoxus_application::git_sync::reconcile::{BaselineState, ReconcileAction};
use myoxus_application::markdown::AdmittedMarkdownAttachment;
use myoxus_domain::git_sync::{BindingId, GitSyncBinding, GitSyncFileBinding, GitSyncSourceFormat, SyncDirection};

use super::super::{authz::DocumentAuthorizationGate, codecs, error::SyncError, executor, loader, partial};
use super::admission::PreparedSyncContext;
use super::{RunnerServices, persist_attempt_error};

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
  pub quarantined_git_paths: HashSet<String>,
  pub non_markdown_snapshots: HashMap<Uuid, Vec<u8>>,
  /// Non-Markdown documents whose canonical `M_L` hash failed closed (e.g.
  /// removed or ambiguous bound attachment block) and must be quarantined
  /// per-item without touching Git or aborting sibling sync.
  pub quarantined_non_markdown_doc_ids: HashSet<Uuid>,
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

struct LoadedWorktreeAndBindings {
  ctx: PreparedSyncContext,
  open_partial_before_load: Option<myoxus_domain::git_sync::GitSyncPartialSession>,
  last_sync: Option<chrono::DateTime<chrono::Utc>>,
  load_result: loader::LoadResult,
  myoxus_docs: Vec<MyoxusDocState>,
  bindings: Vec<GitSyncBinding>,
  file_bindings: Vec<GitSyncFileBinding>,
  previous_manifest: Option<GitSyncManifest>,
  mime_config: myoxus_application::mime_policy::MimePolicyConfig,
  git_files: Vec<(String, String)>,
  non_markdown_docs: Vec<loader::LoadedGitDocument>,
  scanned_file_items: Vec<loader::LoadedFileItem>,
  observed_git_paths: BTreeSet<String>,
  quarantined_git_paths: HashSet<String>,
  superseded_file_binding_ids: HashSet<Uuid>,
  scanned_files_denied: usize,
  scanned_files_warned: usize,
  baselines: Vec<(BindingId, BaselineState)>,
}

struct EffectivePathCoordinates {
  planned_paths: HashMap<Uuid, String>,
  stored_folder_repo_dirs: HashMap<String, String>,
  effective_link_paths: HashMap<Uuid, String>,
  baseline_projection_paths: HashMap<Uuid, String>,
  myoxus_moved_doc_ids: HashSet<Uuid>,
  git_moved_doc_ids: HashSet<Uuid>,
  baseline_coordinate_doc_ids: HashSet<Uuid>,
  baseline_myoxus_paths: HashMap<Uuid, String>,
}

struct PlannedDocBatch {
  baseline_path_seeds: Vec<BaselinePathSeed>,
  partial_batch: partial::PartialBatch,
  doc_actions: Vec<SyncAction>,
  failed_partial_doc_ids: Vec<Uuid>,
  failed_partial_action_keys: Vec<partial::PartialActionKey>,
}

struct PreparedInboundMutations {
  doc_actions: Vec<SyncAction>,
  failed_partial_doc_ids: Vec<Uuid>,
  failed_partial_action_keys: Vec<partial::PartialActionKey>,
  prepared_myoxus_documents: executor::PreparedMyoxusDocumentActions,
  org_output: hierarchy::InboundOrganizerPlanOutput,
  post_plan_organizer_snapshot: myoxus_application::organizer::OrganizerSnapshot,
  post_run_organizer_folders: Vec<myoxus_application::git_sync::export::GitSyncManifestFolder>,
  merged_folder_repo_dirs: HashMap<String, String>,
  folders_synced: i32,
  docs_created: i32,
  docs_updated: i32,
  docs_deleted: i32,
  doc_conflicts_found: i32,
}

async fn load_sync_state(
  services: &RunnerServices<'_>,
  ctx: PreparedSyncContext,
) -> Result<LoadedSyncState, SyncError> {
  let mut raw = load_worktree_and_bindings(services, ctx).await?;
  let coords = build_effective_path_coordinates(services, &mut raw).await?;
  select_and_project_documents(services, raw, coords).await
}

async fn load_worktree_and_bindings(
  services: &RunnerServices<'_>,
  mut ctx: PreparedSyncContext,
) -> Result<LoadedWorktreeAndBindings, SyncError> {
  let store = &services.store;
  let pool = services.pool;
  let config = services.config;
  let profile_id = ctx.profile.id;
  let run_id = ctx.run.id;

  let open_partial_before_load = match store.get_open_partial_session(profile_id).await {
    Ok(session) => session,
    Err(store_error) => {
      let error = SyncError::permanent(
        format!("load partial session: {store_error}"),
        profile_id,
        "partial_session",
      );
      persist_attempt_error(store, &mut ctx.run, &ctx.queue_job_id, &error, 0).await?;
      return Err(error);
    }
  };

  // Find last successful sync for delta-tracking (load last 10 because current is Running).
  let previous_runs = match store.get_runs_by_profile(profile_id, 10).await {
    Ok(runs) => runs,
    Err(store_error) => {
      let error = SyncError::database(format!("load previous Git-Sync runs: {store_error}"), "load_state");
      persist_attempt_error(store, &mut ctx.run, &ctx.queue_job_id, &error, 0).await?;
      return Err(error);
    }
  };
  let last_completed = previous_runs
    .iter()
    .find(|r| r.id != run_id && r.status == myoxus_domain::git_sync::RunStatus::Completed);
  let last_sync = if open_partial_before_load.is_some() {
    None
  } else {
    last_completed.map(|r| r.started_at)
  };
  let last_commit_oid = if open_partial_before_load.is_some() {
    None
  } else {
    last_completed.and_then(|r| r.commit_after.clone())
  };
  if let Some(ts) = last_sync {
    debug!(last_sync = %ts, last_oid = ?last_commit_oid, "delta-tracking: using previous successful run");
  } else if let Some(session) = &open_partial_before_load {
    debug!(session_id = %session.id, "partial session open — loading full state for stable pending work");
  } else {
    debug!("no previous successful run — full sync");
  }

  let normalized_root = ctx.profile.root_path.trim().trim_matches('/');
  let configured_root = if normalized_root.is_empty() {
    ctx.repo_dir.clone()
  } else {
    ctx.repo_dir.join(normalized_root)
  };
  if !configured_root.exists() {
    let manifest_exists = services.git_repo.read_file(&ctx.profile.manifest_path).await.is_ok();
    if last_completed.is_some() || manifest_exists {
      let error = SyncError::permanent(
        format!(
          "established Git-Sync root `{}` is missing from the checked-out branch",
          ctx.profile.root_path
        ),
        profile_id,
        "missing_root",
      );
      persist_attempt_error(store, &mut ctx.run, &ctx.queue_job_id, &error, 0).await?;
      return Err(error);
    }
    if let Err(io_error) = tokio::fs::create_dir_all(&configured_root).await {
      let error = SyncError::permanent(
        format!("create initial Git-Sync root `{}`: {io_error}", ctx.profile.root_path),
        profile_id,
        "initial_root",
      );
      persist_attempt_error(store, &mut ctx.run, &ctx.queue_job_id, &error, 0).await?;
      return Err(error);
    }
    info!(root_path = %ctx.profile.root_path, "created empty initial Git-Sync root");
  }

  let mut load_result = match loader::load_myoxus_docs_since(
    pool,
    ctx.profile.workspace_id,
    last_sync,
    config.parallel_conversion_threshold,
  )
  .await
  {
    Ok(result) => result,
    Err(error) => {
      let error = error.with_profile_id(profile_id);
      persist_attempt_error(store, &mut ctx.run, &ctx.queue_job_id, &error, 0).await?;
      return Err(error);
    }
  };
  let myoxus_docs = std::mem::take(&mut load_result.docs);
  if load_result.conversion_failures > 0 {
    let error = SyncError::permanent(
      format!(
        "{} document conversion(s) failed before Git mutation: {:?}",
        load_result.conversion_failures, load_result.failed_doc_ids
      ),
      profile_id,
      "document_projection",
    );
    persist_attempt_error(store, &mut ctx.run, &ctx.queue_job_id, &error, 0).await?;
    return Err(error);
  }
  if config.max_docs_per_sync > 0 && load_result.total_docs_in_workspace as usize > config.max_docs_per_sync {
    warn!(
      total = load_result.total_docs_in_workspace,
      limit = config.max_docs_per_sync,
      "workspace exceeds max_docs_per_sync — sync will be partial"
    );
  }

  let bindings = match store.get_bindings_by_profile(profile_id).await {
    Ok(bindings) => bindings,
    Err(store_error) => {
      let error = SyncError::database(format!("load document bindings: {store_error}"), "load_state");
      persist_attempt_error(store, &mut ctx.run, &ctx.queue_job_id, &error, 0).await?;
      return Err(error);
    }
  };
  let mut file_bindings = match store.get_file_bindings_by_profile_for_view(profile_id, true).await {
    Ok(bindings) => bindings,
    Err(store_error) => {
      let error = SyncError::database(format!("load file bindings: {store_error}"), "path_preflight");
      persist_attempt_error(store, &mut ctx.run, &ctx.queue_job_id, &error, 0).await?;
      return Err(error);
    }
  };
  for path in bindings.iter().map(|binding| binding.repo_path.as_str()).chain(
    file_bindings
      .iter()
      .filter(|binding| !binding.tombstoned)
      .map(|binding| binding.repo_path.as_str()),
  ) {
    if ctx
      .writer_scope
      .excludes(path)
      .map_err(|error| SyncError::permanent(error.to_string(), profile_id, "scope_preflight"))?
    {
      let error = SyncError::permanent(
        "active Git-Sync binding enters a delegated repository scope",
        profile_id,
        "scope_preflight",
      );
      persist_attempt_error(store, &mut ctx.run, &ctx.queue_job_id, &error, 0).await?;
      return Err(error);
    }
  }
  file_bindings = file_bindings
    .into_iter()
    .filter_map(|binding| {
      if !binding.tombstoned {
        return Some(Ok(binding));
      }
      match ctx.writer_scope.excludes(&binding.repo_path) {
        Ok(false) => Some(Ok(binding)),
        Ok(true) => None,
        Err(error) => Some(Err(SyncError::permanent(
          error.to_string(),
          profile_id,
          "scope_preflight",
        ))),
      }
    })
    .collect::<Result<Vec<_>, _>>()?;

  let previous_manifest = match services.git_repo.read_file(&ctx.profile.manifest_path).await {
    Ok(bytes) => Some(bytes),
    Err(myoxus_application::git_sync::backend::GitError::NotFound(_)) => None,
    Err(cause) => {
      let error = SyncError::from_git_error(cause, "read overview ownership", "overview_preflight");
      persist_attempt_error(store, &mut ctx.run, &ctx.queue_job_id, &error, 0).await?;
      return Err(error);
    }
  };
  let previous_manifest = match previous_manifest
    .map(|bytes| {
      serde_json::from_slice::<GitSyncManifest>(&bytes)
        .map_err(|error| format!("invalid overview manifest JSON at {}:{}", error.line(), error.column()))
    })
    .transpose()
  {
    Ok(manifest) => manifest,
    Err(message) => {
      let error = SyncError::permanent(message, profile_id, "overview_preflight");
      persist_attempt_error(store, &mut ctx.run, &ctx.queue_job_id, &error, 0).await?;
      return Err(error);
    }
  };
  let previous_manifest = match previous_manifest
    .map(|manifest| {
      ctx
        .writer_scope
        .owned_manifest(&manifest)
        .map_err(|error| error.to_string())
    })
    .transpose()
  {
    Ok(manifest) => manifest,
    Err(message) => {
      let error = SyncError::permanent(message, profile_id, "scope_preflight");
      persist_attempt_error(store, &mut ctx.run, &ctx.queue_job_id, &error, 0).await?;
      return Err(error);
    }
  };

  let (effective_office_sync_mode, effective_standalone_file_mode, mime_config) = {
    let fallback = myoxus_infrastructure::mime_policy_config::MimePolicyFallback {
      allowlist: &config.mime_allowlist_admin,
      blocklist: &config.mime_blocklist_admin,
      validation_mode: &config.mime_validation_mode,
    };
    let overrides = config.config_overrides.read().await;
    let effective_policy =
      match super::super::policy::resolve_git_sync_policy(&config.static_policy, &overrides.overrides) {
        Ok(policy) => policy,
        Err(message) => {
          drop(overrides);
          let error = SyncError::permanent(message, profile_id, "policy_preflight");
          persist_attempt_error(store, &mut ctx.run, &ctx.queue_job_id, &error, 0).await?;
          return Err(error);
        }
      };
    let office_mode = effective_policy.effective_office_sync_mode(&ctx.profile);
    let standalone_mode = effective_policy.effective_standalone_file_mode(&ctx.profile);
    let mime = myoxus_infrastructure::mime_policy_config::resolve_mime_policy_config(&overrides.overrides, &fallback);
    (office_mode, standalone_mode, mime)
  };

  let worktree_scan = match loader::scan_git_working_tree(loader::GitWorkingTreeScanInput {
    repo_dir: &ctx.repo_dir,
    root_path: &ctx.profile.root_path,
    previous_manifest: previous_manifest.as_ref(),
    workspace_id: ctx.profile.workspace_id,
    document_bindings: &bindings,
    file_bindings: &file_bindings,
    mime_policy_config: &mime_config,
    effective_office_sync_mode,
    effective_standalone_file_mode,
    scope: &ctx.writer_scope,
  })
  .await
  {
    Ok(scan) => scan,
    Err(message) => {
      let error = SyncError::permanent(message, profile_id, "overview_preflight");
      persist_attempt_error(store, &mut ctx.run, &ctx.queue_job_id, &error, 0).await?;
      return Err(error);
    }
  };
  let git_files = worktree_scan.markdown_files;
  let mut non_markdown_docs = worktree_scan.non_markdown_documents;
  let mut scanned_file_items = worktree_scan.file_items;
  let observed_git_paths = worktree_scan.observed_paths;
  let quarantined_git_paths = worktree_scan.quarantined_git_paths;
  let superseded_file_binding_ids: HashSet<Uuid> = if ctx.run.direction == SyncDirection::MyoxusToGit {
    // Push-only (`MyoxusToGit`) runs never pull or create Myoxus documents,
    // so legacy file bindings must never be promoted/superseded during push-only runs.
    let mut kept_non_md = Vec::with_capacity(non_markdown_docs.len());
    for doc in non_markdown_docs {
      if doc.supersedes_file_binding_id.is_some() {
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
    HashSet::new()
  } else {
    worktree_scan.superseded_file_bindings.values().copied().collect()
  };
  myoxus_application::git_sync::format_codec::extend_bounded_diagnostics(
    &mut ctx.run.file_diagnostics,
    worktree_scan.diagnostics,
  );
  let scanned_files_denied = worktree_scan.denied_count;
  let scanned_files_warned = worktree_scan.warned_count;

  let baseline_rows = match store.get_baselines_by_profile(profile_id).await {
    Ok(baselines) => baselines,
    Err(store_error) => {
      let error = SyncError::database(format!("load document baselines: {store_error}"), "load_state");
      persist_attempt_error(store, &mut ctx.run, &ctx.queue_job_id, &error, 0).await?;
      return Err(error);
    }
  };
  let baselines: Vec<(BindingId, BaselineState)> = baseline_rows
    .into_iter()
    .map(|bl| {
      (
        bl.binding_id,
        BaselineState {
          content_hash: bl.content_hash,
        },
      )
    })
    .collect();
  info!(
    bindings = bindings.len(),
    file_bindings = file_bindings.len(),
    baselines = baselines.len(),
    "loaded bindings + baselines"
  );

  Ok(LoadedWorktreeAndBindings {
    ctx,
    open_partial_before_load,
    last_sync,
    load_result,
    myoxus_docs,
    bindings,
    file_bindings,
    previous_manifest,
    mime_config,
    git_files,
    non_markdown_docs,
    scanned_file_items,
    observed_git_paths,
    quarantined_git_paths,
    superseded_file_binding_ids,
    scanned_files_denied,
    scanned_files_warned,
    baselines,
  })
}

async fn build_effective_path_coordinates(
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

async fn select_and_project_documents(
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
  let mut quarantined_non_markdown_doc_ids = HashSet::new();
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
        quarantined_non_markdown_doc_ids.insert(binding.doc_id);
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
          quarantined_non_markdown_doc_ids.insert(doc.doc_id);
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
    if quarantined_non_markdown_doc_ids.contains(&doc.doc_id) {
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
    quarantined_git_paths,
    non_markdown_snapshots,
    quarantined_non_markdown_doc_ids,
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

async fn plan_sync_work(
  services: &RunnerServices<'_>,
  mut loaded: LoadedSyncState,
) -> Result<PreparedSyncPlan, SyncError> {
  let batch = plan_documents_and_partial_batch(services, &mut loaded).await?;
  let inbound = prepare_inbound_organizer_and_documents(
    services,
    &mut loaded,
    batch.doc_actions,
    batch.partial_batch.has_more,
    batch.failed_partial_doc_ids,
    batch.failed_partial_action_keys,
  )
  .await?;
  validate_final_paths_and_prepare_manifest(
    services,
    loaded,
    batch.partial_batch,
    batch.baseline_path_seeds,
    inbound,
  )
  .await
}

async fn plan_documents_and_partial_batch(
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
  if !loaded.ctx.excluded_binding_ids.is_empty() {
    if matches!(
      loaded.ctx.run.direction,
      SyncDirection::Bidirectional | SyncDirection::MyoxusToGit
    ) {
      sync_result.actions.retain(|action| {
        !(action.binding_id.is_nil()
          && (loaded.ctx.excluded_doc_ids.contains(&action.doc_id)
            || action
              .repo_path
              .as_deref()
              .is_some_and(|path| loaded.ctx.excluded_repo_paths.contains(path))))
      });
      for action in &mut sync_result.actions {
        if loaded.ctx.excluded_binding_ids.contains(&action.binding_id) {
          action.action = ReconcileAction::DeleteInGit;
          action.repo_path = None;
        }
      }
    } else {
      for action in &mut sync_result.actions {
        if loaded.ctx.excluded_binding_ids.contains(&action.binding_id)
          || (action.binding_id.is_nil()
            && (loaded.ctx.excluded_doc_ids.contains(&action.doc_id)
              || action
                .repo_path
                .as_deref()
                .is_some_and(|path| loaded.ctx.excluded_repo_paths.contains(path))))
        {
          action.action = ReconcileAction::SkippedByPolicy;
          action.repo_path = None;
        }
      }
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
  let mut failed_partial_doc_ids = Vec::new();
  let mut failed_partial_action_keys = Vec::new();
  for action in &mut doc_actions {
    if loaded.quarantined_non_markdown_doc_ids.contains(&action.doc_id) {
      failed_partial_doc_ids.push(action.doc_id);
      if let Some(key) = partial::action_key(action) {
        failed_partial_action_keys.push(key);
      }
      action.action = ReconcileAction::SkippedByPolicy;
      action.supersedes_file_binding_id = None;
      continue;
    }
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

async fn prepare_inbound_organizer_and_documents(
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

async fn validate_final_paths_and_prepare_manifest(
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
      quarantined_doc_ids: &loaded.quarantined_non_markdown_doc_ids,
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
      let observed = loader::observed_output_paths(
        &loaded.ctx.repo_dir,
        &loaded.ctx.profile.root_path,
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

/// File reconcile phase: reconcile pre-scanned Git files with Myoxus bindings (read-only).
#[expect(
  clippy::too_many_arguments,
  reason = "reconcile_file_pipeline consumes single-pass scan results, supersession exclusions, MIME policy, and capture without re-walking disk"
)]
async fn reconcile_file_pipeline(
  services: &RunnerServices<'_>,
  ctx: &PreparedSyncContext,
  captured: &myoxus_application::markdown::PreparedMarkdownBatchExport,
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

  let mut file_actions =
    file_reconcile::reconcile_files(&mut git_files_map, &effective_file_bindings, &file_baselines, direction);
  // Never delete, overwrite, or emit a bogus modify-vs-delete conflict for a
  // bound Myoxus file merely because its Git working-tree file was quarantined
  // at scan time (size limit, strict MIME denial, unreadable, or preflight
  // rejection). Keep the existing binding intact until the violation is fixed.
  for action in &mut file_actions {
    let quarantined_path = match action {
      FileReconcileAction::DeleteFromMyoxus { repo_path, .. }
      | FileReconcileAction::PushToGit { repo_path, .. }
      | FileReconcileAction::Conflict { repo_path, .. }
      | FileReconcileAction::DeleteFromGit { repo_path, .. }
      | FileReconcileAction::PullToMyoxus { repo_path, .. }
        if quarantined_git_paths.contains(repo_path) =>
      {
        Some(repo_path.clone())
      }
      _ => None,
    };
    if let Some(repo_path) = quarantined_path {
      *action = FileReconcileAction::NoChange { repo_path };
    }
  }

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
