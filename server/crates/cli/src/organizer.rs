// SPDX-License-Identifier: AGPL-3.0-or-later
//! Explicit Organizer order-key maintenance commands.

use anyhow::Context;
use clap::{Args, Subcommand};
use myoxus_application::organizer::{
  OrganizerDuplicateRepairPlan, OrganizerDuplicateRepairSelection, OrganizerError, OrganizerReindexPlan,
  OrganizerService,
};
use serde::Serialize;
use tabled::Tabled;
use uuid::Uuid;

use crate::output::{print_json, print_output};
use crate::services::Services;

#[derive(Subcommand)]
pub enum OrganizerCommand {
  /// Preview or explicitly apply an order-preserving fractional-key repair.
  ReindexOrder(ReindexOrderArgs),
  /// Preview or explicitly repair duplicate Organizer resource links with revision checking.
  RepairDuplicates(RepairDuplicatesArgs),
}

#[derive(Args, Debug)]
pub struct ReindexOrderArgs {
  /// Workspace UUID whose Organizer system document is inspected.
  #[arg(long)]
  workspace_id: String,
  /// Append the planned index-only Yjs repair. Omit for dry-run.
  #[arg(long, default_value_t = false)]
  apply: bool,
}

#[derive(Args, Debug)]
pub struct RepairDuplicatesArgs {
  /// Workspace UUID whose Organizer system document is inspected.
  #[arg(long)]
  workspace_id: String,
  /// Revision token from a prior dry-run preview. Required with --apply.
  #[arg(long)]
  expected_revision: Option<String>,
  /// Explicit Organizer entry ID to keep for a conflicting duplicate group (repeatable).
  #[arg(long = "keep-entry")]
  keep_entries: Vec<String>,
  /// Explicit Organizer entry ID to remove for a duplicate group (repeatable).
  #[arg(long = "remove-entry")]
  remove_entries: Vec<String>,
  /// Repair only unambiguous same-folder duplicates and leave conflicting folders untouched.
  #[arg(long, default_value_t = false)]
  safe_only: bool,
  /// Append the planned tombstone Yjs repair. Omit for dry-run preview.
  #[arg(long, default_value_t = false)]
  apply: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ReindexResult<'a> {
  status: &'static str,
  revision: &'a str,
  affected_parent_groups: usize,
  row_count: usize,
  sequence: Option<i64>,
  groups: &'a [myoxus_application::organizer::OrganizerReindexGroup],
}

#[derive(Debug, Serialize, Tabled)]
struct ReindexRow {
  parent_id: String,
  row_id: String,
  before_index: String,
  after_index: String,
}

#[derive(Debug, Serialize, Tabled)]
struct DuplicateRepairRow {
  link_type: String,
  target_id: String,
  classification: String,
  resolution: String,
  entry_id: String,
  parent_id: String,
  parent_name: String,
  action: String,
}

pub async fn run(command: OrganizerCommand, services: &Services, json: bool) -> anyhow::Result<()> {
  match command {
    OrganizerCommand::ReindexOrder(args) => reindex_order(args, services, json).await,
    OrganizerCommand::RepairDuplicates(args) => repair_duplicates(args, services, json).await,
  }
}

async fn reindex_order(args: ReindexOrderArgs, services: &Services, json: bool) -> anyhow::Result<()> {
  let workspace_id = Uuid::parse_str(&args.workspace_id).context("invalid workspace-id UUID")?;
  let organizer = OrganizerService::new(services.doc.clone());
  let plan = organizer
    .plan_reindex(workspace_id)
    .await
    .map_err(|error| anyhow::anyhow!(error.to_string()))?;

  if !args.apply {
    print_plan("dry_run", &plan, None, json);
    return Ok(());
  }
  if plan.is_empty() {
    print_plan("unchanged", &plan, None, json);
    return Ok(());
  }

  match organizer.apply_reindex(&plan).await {
    Ok(sequence) => {
      print_plan("applied", &plan, sequence, json);
      Ok(())
    }
    Err(OrganizerError::StaleRevision {
      expected_revision,
      current_revision,
    }) => {
      if json {
        print_json(&serde_json::json!({
          "status": "stale",
          "expectedRevision": expected_revision,
          "currentRevision": current_revision,
        }));
      }
      anyhow::bail!("MIX_ORGANIZER_REINDEX_STALE: Organizer changed after planning; no update was written")
    }
    Err(error) => Err(anyhow::anyhow!(error.to_string())),
  }
}

fn print_plan(status: &'static str, plan: &OrganizerReindexPlan, sequence: Option<i64>, json: bool) {
  if json {
    print_json(&ReindexResult {
      status,
      revision: &plan.revision,
      affected_parent_groups: plan.groups.len(),
      row_count: plan.row_count,
      sequence,
      groups: &plan.groups,
    });
    return;
  }
  println!(
    "status={status} revision={} affected_parent_groups={} row_count={}{}",
    plan.revision,
    plan.groups.len(),
    plan.row_count,
    sequence.map(|value| format!(" sequence={value}")).unwrap_or_default()
  );
  let rows = plan
    .groups
    .iter()
    .flat_map(|group| {
      group.rows.iter().map(|row| ReindexRow {
        parent_id: group.parent_id.clone().unwrap_or_else(|| "(root)".to_string()),
        row_id: row.id.clone(),
        before_index: row.before_index.clone(),
        after_index: row.after_index.clone(),
      })
    })
    .collect::<Vec<_>>();
  print_output(&rows, false);
}

async fn repair_duplicates(args: RepairDuplicatesArgs, services: &Services, json: bool) -> anyhow::Result<()> {
  let workspace_id = Uuid::parse_str(&args.workspace_id).context("invalid workspace-id UUID")?;
  let selection = OrganizerDuplicateRepairSelection {
    keep_entries: args.keep_entries.into_iter().collect(),
    remove_entries: args.remove_entries.into_iter().collect(),
    safe_only: args.safe_only,
  };
  let organizer = OrganizerService::new(services.doc.clone());

  if !args.apply {
    let plan = organizer
      .plan_duplicate_repair(workspace_id, &selection)
      .await
      .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    print_duplicate_plan("dry_run", &plan, json);
    return Ok(());
  }

  let expected_revision = args
    .expected_revision
    .as_deref()
    .map(str::trim)
    .filter(|value| !value.is_empty())
    .ok_or_else(|| {
      anyhow::anyhow!(
        "MIX_ORGANIZER_REPAIR_REVISION_REQUIRED: --apply requires --expected-revision from a dry-run preview"
      )
    })?;

  match organizer
    .apply_duplicate_repair_at_revision(workspace_id, expected_revision, &selection)
    .await
  {
    Ok((plan, sequence)) => {
      let status = if plan.removed_entry_ids.is_empty() {
        "unchanged"
      } else {
        "applied"
      };
      print_duplicate_applied(status, &plan, sequence, json);
      Ok(())
    }
    Err(OrganizerError::StaleRevision {
      expected_revision,
      current_revision,
    }) => {
      if json {
        print_json(&serde_json::json!({
          "status": "stale",
          "workspaceId": workspace_id,
          "expectedRevision": expected_revision,
          "currentRevision": current_revision,
        }));
      }
      anyhow::bail!("MIX_ORGANIZER_REPAIR_STALE: Organizer changed after planning; no update was written")
    }
    Err(OrganizerError::RepairConflict {
      workspace_id,
      entry_ids,
    }) => {
      if json {
        print_json(&serde_json::json!({
          "status": "conflict",
          "workspaceId": workspace_id,
          "entryIds": entry_ids,
        }));
      }
      anyhow::bail!(
        "MIX_ORGANIZER_REPAIR_CONFLICT: conflicting cross-folder duplicate entries in workspace {workspace_id} (entries: [{}]); pass --keep-entry or --remove-entry explicitly",
        entry_ids.join(", ")
      )
    }
    Err(error) => Err(anyhow::anyhow!(error.to_string())),
  }
}

fn print_duplicate_plan(status: &'static str, plan: &OrganizerDuplicateRepairPlan, json: bool) {
  if json {
    print_json(&serde_json::json!({
      "status": status,
      "workspaceId": plan.workspace_id,
      "revision": plan.revision,
      "duplicateGroupCount": plan.groups.len(),
      "unresolvedConflictCount": plan.unresolved_conflict_count(),
      "removableEntryCount": plan.removed_entry_ids.len(),
      "groups": plan.groups,
      "otherInconsistencies": plan.other_inconsistencies,
    }));
    return;
  }
  println!(
    "status={status} workspace_id={} revision={} duplicate_groups={} unresolved_conflicts={} removable_entries={} other_inconsistencies={}",
    plan.workspace_id,
    plan.revision,
    plan.groups.len(),
    plan.unresolved_conflict_count(),
    plan.removed_entry_ids.len(),
    plan.other_inconsistencies.len(),
  );
  let rows = plan
    .groups
    .iter()
    .flat_map(|group| {
      group.entries.iter().map(|entry| DuplicateRepairRow {
        link_type: group.link_type.as_str().to_string(),
        target_id: group.target_id.clone(),
        classification: format!("{:?}", group.classification),
        resolution: format!("{:?}", group.resolution),
        entry_id: entry.entry_id.clone(),
        parent_id: entry.parent_id.clone().unwrap_or_else(|| "(root)".to_string()),
        parent_name: if entry.folder_path.is_empty() {
          "-".to_string()
        } else {
          entry.folder_path.join("/")
        },
        action: format!("{:?}", entry.action),
      })
    })
    .collect::<Vec<_>>();
  print_output(&rows, false);
}

fn print_duplicate_applied(
  status: &'static str,
  plan: &OrganizerDuplicateRepairPlan,
  sequence: Option<i64>,
  json: bool,
) {
  let kept_entries = plan.kept_entry_ids();
  if json {
    print_json(&serde_json::json!({
      "status": status,
      "workspaceId": plan.workspace_id,
      "revision": plan.revision,
      "sequence": sequence,
      "keptEntries": kept_entries,
      "removedEntries": plan.removed_entry_ids,
      "skippedConflictGroups": plan.unresolved_conflict_count(),
      "otherInconsistencies": plan.other_inconsistencies,
    }));
    return;
  }
  println!(
    "status={status} workspace_id={} revision={} removed_entries={} kept_entries={} skipped_conflicts={} other_inconsistencies={}{}",
    plan.workspace_id,
    plan.revision,
    plan.removed_entry_ids.len(),
    kept_entries.len(),
    plan.unresolved_conflict_count(),
    plan.other_inconsistencies.len(),
    sequence.map(|value| format!(" sequence={value}")).unwrap_or_default(),
  );
}
