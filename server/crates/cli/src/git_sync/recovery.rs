// SPDX-License-Identifier: AGPL-3.0-or-later
//! Git-Sync reconciliation, binding ownership repair, and cutover recovery commands.

use anyhow::Context;
use myoxus_application::git_sync::{GitRepositoryPort, GitSyncReconciliationError, GitSyncReconciliationService};
use myoxus_infrastructure::git_sync::{
  GitSyncBindingRepairMode, GitSyncBindingRepairRequest, GitSyncCutoverAction, SqlxGitSyncStore,
};
use serde::Serialize;
use sqlx::PgPool;
use tabled::Tabled;
use uuid::Uuid;

use crate::output::{print_json, print_output, print_table};
use crate::services::Services;

use super::args::{CutoverExcludedBindingsArgs, ReconcileArgs, RepairBindingsArgs};
use super::inspect::ReconcileRow;
use super::{acquire_cli_repository_ownership, lifecycle_context, load_stored_auth, parse_uuid};

pub(super) async fn reconcile(args: ReconcileArgs, services: &Services, json: bool) -> anyhow::Result<()> {
  let profile_id = parse_uuid(&args.profile_id, "profile")?;
  let context = lifecycle_context(services, "cli_reconciliation").await?;
  let initial_profile = context
    .store
    .get_profile(profile_id)
    .await
    .context("load Git-Sync profile")?;
  let ownership = acquire_cli_repository_ownership(services, &context.store, &initial_profile).await?;
  context.repository.retain_operation_guard(ownership.clone()).await?;
  let profile = context
    .store
    .get_profile(profile_id)
    .await
    .context("re-read profile after ownership")?;
  context
    .store
    .assert_profile_scope_unambiguous(&profile)
    .await
    .context("reconciliation scope preflight")?;
  let auth = load_stored_auth(context.store.as_ref(), &context.runtime.crypto_private_key, &profile).await?;
  let service = GitSyncReconciliationService::new(context.store.clone(), context.repository.clone());
  let plan = service.inspect(profile_id, &auth).await?;
  ownership
    .ensure_owned()
    .await
    .context("reconciliation branch ownership after inspection")?;
  let report = if args.apply {
    let expected = args
      .expected_remote_oid
      .as_deref()
      .context("--expected-remote-oid is required with --apply")?;
    let unresolved_report = (!plan.unresolved_remote_documents.is_empty()).then(|| plan.report.clone());
    match service.apply(plan, expected, &auth).await {
      Ok(report) => report,
      Err(error @ GitSyncReconciliationError::UnresolvedRemoteDocuments { .. }) => {
        if json {
          print_json(&unresolved_report.expect("unresolved plan must retain its report"));
        }
        return Err(error.into());
      }
      Err(error) => return Err(error.into()),
    }
  } else {
    plan.report
  };
  ownership
    .ensure_owned()
    .await
    .context("reconciliation branch ownership before receipt readback")?;
  if json {
    print_json(&report);
  } else {
    print_table(&[ReconcileRow {
      profile_id: report.profile_id.to_string(),
      remote_oid: report.remote_oid,
      applied: args.apply,
      changes_required: report.changes_required,
      manifest_documents: report.manifest_documents,
      binding_updates: report.binding_updates,
      baseline_upserts: report.baseline_upserts,
      baseline_deletes: report.baseline_deletes,
      file_baseline_commit_clears: report.file_baseline_commit_clears,
      version_link_commit_clears: report.version_link_commit_clears,
      completed_reconciliation_runs: report.completed_reconciliation_runs,
      binding_adoptions: report.binding_adoptions.len(),
      unresolved_remote_documents: report.unresolved_remote_documents.len(),
    }]);
  }
  Ok(())
}

#[derive(Debug, Serialize, Tabled)]
struct MismatchedBindingRow {
  binding_id: String,
  doc_id: String,
  sync_id: String,
  repo_path: String,
  binding_workspace: String,
  document_workspace: String,
  baseline_commit: String,
  open_conflicts: i64,
}

pub(super) async fn repair_bindings(args: RepairBindingsArgs, pool: &PgPool, json: bool) -> anyhow::Result<()> {
  let profile_id = Uuid::parse_str(&args.profile_id).context("invalid profile_id UUID")?;
  let store = SqlxGitSyncStore::new(pool.clone());

  if !args.apply {
    let preview = store
      .preview_binding_repair(profile_id)
      .await
      .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    if json {
      print_json(&serde_json::json!({
        "status": "dry_run",
        "preview": preview,
      }));
      return Ok(());
    }
    println!(
      "status=dry_run profile_id={} profile_workspace_id={} enabled={} profile_updated_at={} scope_revision={} mismatched_docs={} mismatched_files={} candidate_targets={}",
      preview.profile_id,
      preview.profile_workspace_id,
      preview.profile_enabled,
      preview.profile_updated_at,
      preview.scope_revision,
      preview.mismatched_document_bindings.len(),
      preview.mismatched_file_bindings.len(),
      preview.candidate_target_profiles.len(),
    );
    let rows = preview
      .mismatched_document_bindings
      .iter()
      .map(|binding| MismatchedBindingRow {
        binding_id: binding.binding_id.to_string(),
        doc_id: binding.doc_id.to_string(),
        sync_id: binding.sync_id.to_string(),
        repo_path: binding.repo_path.clone(),
        binding_workspace: binding.binding_workspace_id.to_string(),
        document_workspace: binding
          .document_workspace_id
          .map(|id| id.to_string())
          .unwrap_or_else(|| "(missing)".to_string()),
        baseline_commit: binding
          .baseline_commit_oid
          .as_deref()
          .map(|oid| oid.chars().take(12).collect())
          .unwrap_or_else(|| "-".to_string()),
        open_conflicts: binding.open_conflict_count,
      })
      .collect::<Vec<_>>();
    print_output(&rows, false);
    return Ok(());
  }

  let mode = match args.mode.as_deref() {
    Some("reassign") => GitSyncBindingRepairMode::Reassign,
    Some("align-workspace") => GitSyncBindingRepairMode::AlignWorkspace,
    Some("detach") => GitSyncBindingRepairMode::Detach,
    Some(other) => anyhow::bail!("invalid --mode '{other}'; expected reassign, align-workspace, or detach"),
    None => anyhow::bail!("--apply requires --mode <reassign|align-workspace|detach>"),
  };
  let expected_raw = args
    .expected_profile_updated_at
    .as_deref()
    .map(str::trim)
    .filter(|value| !value.is_empty())
    .ok_or_else(|| {
      anyhow::anyhow!(
        "MIX_GIT_SYNC_REPAIR_REVISION_REQUIRED: --apply requires --expected-profile-updated-at from a dry-run preview"
      )
    })?;
  let expected_profile_updated_at = chrono::DateTime::parse_from_rfc3339(expected_raw)
    .context("invalid --expected-profile-updated-at RFC3339 timestamp")?
    .with_timezone(&chrono::Utc);
  let target_profile_id = args
    .target_profile
    .as_deref()
    .map(|raw| Uuid::parse_str(raw).context("invalid --target-profile UUID"))
    .transpose()?;
  let binding_ids = args
    .binding_ids
    .iter()
    .map(|raw| Uuid::parse_str(raw).context("invalid --binding-id UUID"))
    .collect::<anyhow::Result<Vec<_>>>()?;

  let report = store
    .apply_binding_repair(GitSyncBindingRepairRequest {
      profile_id,
      expected_profile_updated_at,
      mode,
      target_profile_id,
      binding_ids,
      exclude_source_path: args.exclude_source_path,
    })
    .await
    .map_err(|error| anyhow::anyhow!(error.to_string()))?;

  if json {
    print_json(&serde_json::json!({
      "status": if report.repaired_bindings.is_empty() { "unchanged" } else { "applied" },
      "report": report,
    }));
    return Ok(());
  }
  println!(
    "status={} mode={:?} source_profile_id={} target_profile_id={} repaired={} excluded_source_paths={} remaining_mismatched={}",
    if report.repaired_bindings.is_empty() {
      "unchanged"
    } else {
      "applied"
    },
    report.mode,
    report.source_profile_id,
    report
      .target_profile_id
      .map(|id| id.to_string())
      .unwrap_or_else(|| "-".to_string()),
    report.repaired_bindings.len(),
    report.excluded_source_paths.len(),
    report.remaining_mismatched_document_bindings,
  );
  Ok(())
}

#[derive(Debug, Serialize, Tabled)]
struct ExcludedBindingRow {
  binding_id: String,
  doc_id: String,
  doc_kind: String,
  doc_title: String,
  repo_path: String,
  planned_action: String,
}

fn format_cutover_action(action: GitSyncCutoverAction) -> &'static str {
  match action {
    GitSyncCutoverAction::DeleteInGitOnSync => "delete_in_git_on_sync",
    GitSyncCutoverAction::DetachAndExclude => "detach_and_exclude",
  }
}

pub(super) async fn cutover_excluded_bindings(
  args: CutoverExcludedBindingsArgs,
  pool: &PgPool,
  json: bool,
) -> anyhow::Result<()> {
  let profile_id = Uuid::parse_str(&args.profile_id).context("invalid profile_id UUID")?;
  let store = SqlxGitSyncStore::new(pool.clone());

  if !args.apply {
    let preview = store
      .preview_cutover_excluded_bindings(profile_id)
      .await
      .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    if json {
      print_json(&serde_json::json!({
        "status": "dry_run",
        "preview": preview,
      }));
      return Ok(());
    }
    println!(
      "status=dry_run profile_id={} profile_workspace_id={} direction={} enabled={} profile_updated_at={} scope_revision={} force_full_projection={} excluded_bindings={}",
      preview.profile_id,
      preview.profile_workspace_id,
      preview.sync_direction,
      preview.profile_enabled,
      preview.profile_updated_at,
      preview.scope_revision,
      preview.force_full_projection,
      preview.excluded_bindings.len(),
    );
    let rows = preview
      .excluded_bindings
      .iter()
      .map(|binding| ExcludedBindingRow {
        binding_id: binding.binding_id.to_string(),
        doc_id: binding.doc_id.to_string(),
        doc_kind: binding.doc_kind.clone(),
        doc_title: binding.doc_title.clone(),
        repo_path: binding.repo_path.clone(),
        planned_action: format_cutover_action(binding.planned_action).to_string(),
      })
      .collect::<Vec<_>>();
    print_output(&rows, false);
    return Ok(());
  }

  let expected_raw = args
    .expected_profile_updated_at
    .as_deref()
    .map(str::trim)
    .filter(|value| !value.is_empty())
    .ok_or_else(|| {
      anyhow::anyhow!(
        "MIX_GIT_SYNC_CUTOVER_REVISION_REQUIRED: --apply requires --expected-profile-updated-at from a dry-run preview"
      )
    })?;
  let expected_profile_updated_at = chrono::DateTime::parse_from_rfc3339(expected_raw)
    .context("invalid --expected-profile-updated-at RFC3339 timestamp")?
    .with_timezone(&chrono::Utc);

  let report = store
    .apply_cutover_excluded_bindings(profile_id, expected_profile_updated_at)
    .await
    .map_err(|error| anyhow::anyhow!(error.to_string()))?;

  let changed = !report.detached_bindings.is_empty() || report.force_full_projection_armed;
  let status = if changed { "applied" } else { "unchanged" };
  if json {
    print_json(&serde_json::json!({
      "status": status,
      "report": report,
    }));
    return Ok(());
  }
  println!(
    "status={} action={} profile_id={} direction={} detached={} pending_delete={} excluded_paths={} force_full_projection_armed={} remaining_excluded={}",
    status,
    format_cutover_action(report.action),
    report.profile_id,
    report.sync_direction,
    report.detached_bindings.len(),
    report.pending_delete_bindings.len(),
    report.excluded_paths.len(),
    report.force_full_projection_armed,
    report.remaining_excluded_bindings,
  );
  Ok(())
}
