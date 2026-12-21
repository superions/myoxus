// SPDX-License-Identifier: AGPL-3.0-or-later
//! Stage 2a: fail-closed loading of Myoxus document inventory, Organizer
//! snapshot, bindings, baselines, live MIME policy, and single-pass Git
//! working-tree scan.

use std::collections::HashSet;

use tracing::{debug, info, warn};
use uuid::Uuid;

use myoxus_application::git_sync::export::GitSyncManifest;
use myoxus_application::git_sync::reconcile::BaselineState;
use myoxus_domain::git_sync::{BindingId, SyncDirection};

use super::LoadedWorktreeAndBindings;
use crate::git_sync_engine::runner::admission::PreparedSyncContext;
use crate::git_sync_engine::runner::{RunnerServices, persist_attempt_error};
use crate::git_sync_engine::{error::SyncError, loader};

/// Loads workspace inventory, bindings, baselines, live MIME policy, and the
/// single-pass Git working-tree scan fail-closed before path planning.
pub(super) async fn load_worktree_and_bindings(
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
      warn!(
        profile_id = %profile_id,
        run_id = %run_id,
        root_path = %ctx.profile.root_path,
        error = %io_error,
        "failed to create initial Git-Sync root directory"
      );
      let error = SyncError::permanent("failed to create Git Sync root directory", profile_id, "initial_root");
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
      match crate::git_sync_engine::policy::resolve_git_sync_policy(&config.static_policy, &overrides.overrides) {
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
  let all_worktree_paths = worktree_scan.all_worktree_paths;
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
    all_worktree_paths,
    quarantined_git_paths,
    superseded_file_binding_ids,
    scanned_files_denied,
    scanned_files_warned,
    baselines,
  })
}
