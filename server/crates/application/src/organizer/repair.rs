// SPDX-License-Identifier: AGPL-3.0-or-later
//! Targeted preview and revision-checked repair for duplicate Organizer links.
//!
//! Planning operates purely on one decoded Organizer revision. Same-folder
//! duplicates have an unambiguous canonical survivor; conflicting placements
//! across distinct folders require explicit operator selection and are never
//! guessed automatically.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use uuid::Uuid;
use yrs::updates::decoder::Decode;
use yrs::{Doc, Map, ReadTxn, Transact, Update};

use super::{
  DELETED_FLAG, FOLDER_INDEX_MAP, OrganizerError, OrganizerInconsistency, OrganizerLinkType, OrganizerRow,
  TolerantOrganizerSnapshot, resolve_organizer_folder_id, tombstone_organizer_row,
};

/// Whether a duplicate link group agrees on one folder or conflicts across folders.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OrganizerDuplicateClassification {
  SameFolder,
  ConflictingFolders,
}

/// Resolution status for one duplicate link group in a repair preview.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OrganizerDuplicateResolution {
  AutoResolvable,
  ResolvedBySelection,
  ManualDecisionRequired,
}

/// Planned action for an individual duplicate link entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OrganizerDuplicateEntryAction {
  Keep,
  Remove,
  Unresolved,
}

/// One candidate entry in a duplicate Organizer link group.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrganizerDuplicateEntry {
  pub entry_id: String,
  pub parent_id: Option<String>,
  pub folder_path: Vec<String>,
  pub index: String,
  pub action: OrganizerDuplicateEntryAction,
}

/// One resource with multiple active Organizer link rows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrganizerDuplicateGroup {
  pub link_type: OrganizerLinkType,
  pub target_workspace_id: Uuid,
  pub target_id: String,
  pub classification: OrganizerDuplicateClassification,
  pub resolution: OrganizerDuplicateResolution,
  pub entries: Vec<OrganizerDuplicateEntry>,
}

/// Explicit operator selection for targeted duplicate link repair.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OrganizerDuplicateRepairSelection {
  pub keep_entries: BTreeSet<String>,
  pub remove_entries: BTreeSet<String>,
  /// When true, apply only unambiguous same-folder groups while reporting
  /// conflicting groups untouched (used by background integrity maintenance).
  pub safe_only: bool,
}

/// Deterministic duplicate repair plan bound to one content-addressed revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrganizerDuplicateRepairPlan {
  pub workspace_id: Uuid,
  pub revision: String,
  pub safe_only: bool,
  pub groups: Vec<OrganizerDuplicateGroup>,
  pub removed_entry_ids: Vec<String>,
  pub unresolved_entry_ids: Vec<String>,
  pub other_inconsistencies: Vec<OrganizerInconsistency>,
  #[serde(skip)]
  pub(crate) delta: Vec<u8>,
}

impl OrganizerDuplicateRepairPlan {
  pub fn has_unresolved_conflicts(&self) -> bool {
    !self.unresolved_entry_ids.is_empty()
  }

  pub fn has_planned_removals(&self) -> bool {
    !self.removed_entry_ids.is_empty()
  }

  pub fn unresolved_conflict_count(&self) -> usize {
    self
      .groups
      .iter()
      .filter(|group| group.resolution == OrganizerDuplicateResolution::ManualDecisionRequired)
      .count()
  }

  pub fn conflicting_folder_groups(&self) -> Vec<&OrganizerDuplicateGroup> {
    self
      .groups
      .iter()
      .filter(|group| group.classification == OrganizerDuplicateClassification::ConflictingFolders)
      .collect()
  }

  pub fn kept_entry_ids(&self) -> Vec<String> {
    self
      .groups
      .iter()
      .flat_map(|group| group.entries.iter())
      .filter(|entry| entry.action == OrganizerDuplicateEntryAction::Keep)
      .map(|entry| entry.entry_id.clone())
      .collect()
  }
}

pub(super) fn plan(
  workspace_id: Uuid,
  source: &[u8],
  revision: &str,
  rows: &[OrganizerRow],
  tolerant: &TolerantOrganizerSnapshot,
  selection: &OrganizerDuplicateRepairSelection,
) -> Result<OrganizerDuplicateRepairPlan, OrganizerError> {
  if let Some(overlap) = selection.keep_entries.intersection(&selection.remove_entries).next() {
    return Err(OrganizerError::InvalidRepairSelection(format!(
      "entry `{overlap}` cannot be both kept and removed"
    )));
  }

  // Group active link rows using the same uniqueness key as strict validation:
  // (link_type, effective_target_workspace_id, target_id).
  let mut by_key = BTreeMap::<(OrganizerLinkType, Uuid, String), Vec<&OrganizerRow>>::new();
  for row in rows.iter().filter(|row| !row.is_folder()) {
    let Ok(link_type) = row.link_type() else {
      continue;
    };
    by_key
      .entry((
        link_type,
        row.effective_target_workspace_id(workspace_id),
        row.data.clone(),
      ))
      .or_default()
      .push(row);
  }

  let mut duplicate_groups = Vec::new();
  let mut all_duplicate_entry_ids = BTreeSet::new();
  for ((link_type, target_workspace_id, target_id), mut entries) in by_key {
    if entries.len() <= 1 {
      continue;
    }
    entries.sort_by(|left, right| left.index.cmp(&right.index).then_with(|| left.id.cmp(&right.id)));
    for entry in &entries {
      all_duplicate_entry_ids.insert(entry.id.clone());
    }
    duplicate_groups.push((link_type, target_workspace_id, target_id, entries));
  }

  for entry_id in selection.keep_entries.iter().chain(selection.remove_entries.iter()) {
    if !all_duplicate_entry_ids.contains(entry_id) {
      return Err(OrganizerError::InvalidRepairSelection(format!(
        "entry `{entry_id}` is not part of any duplicate resource link group"
      )));
    }
  }

  let mut groups = Vec::with_capacity(duplicate_groups.len());
  let mut removed_entry_ids = Vec::new();
  let mut unresolved_entry_ids = Vec::new();

  for (link_type, target_workspace_id, target_id, entries) in duplicate_groups {
    let unique_parents = entries
      .iter()
      .map(|row| row.parent_id.as_deref())
      .collect::<BTreeSet<_>>();
    let classification = if unique_parents.len() == 1 && unique_parents.iter().all(Option::is_some) {
      OrganizerDuplicateClassification::SameFolder
    } else {
      OrganizerDuplicateClassification::ConflictingFolders
    };

    let selected_keeps = entries
      .iter()
      .filter(|row| selection.keep_entries.contains(&row.id))
      .map(|row| row.id.clone())
      .collect::<Vec<_>>();
    if selected_keeps.len() > 1 {
      return Err(OrganizerError::InvalidRepairSelection(format!(
        "duplicate group for `{target_id}` cannot keep multiple entries: {}",
        selected_keeps.join(", ")
      )));
    }
    let selected_removes = entries
      .iter()
      .filter(|row| selection.remove_entries.contains(&row.id))
      .map(|row| row.id.clone())
      .collect::<BTreeSet<_>>();

    let (resolution, entry_actions): (OrganizerDuplicateResolution, Vec<OrganizerDuplicateEntryAction>) = if let Some(
      keep_id,
    ) =
      selected_keeps.first()
    {
      let actions = entries
        .iter()
        .map(|row| {
          if &row.id == keep_id {
            OrganizerDuplicateEntryAction::Keep
          } else {
            OrganizerDuplicateEntryAction::Remove
          }
        })
        .collect();
      (OrganizerDuplicateResolution::ResolvedBySelection, actions)
    } else if !selected_removes.is_empty() {
      let remaining = entries.iter().filter(|row| !selected_removes.contains(&row.id)).count();
      if remaining > 1 {
        return Err(OrganizerError::InvalidRepairSelection(format!(
          "selection for `{target_id}` still leaves {remaining} active duplicate entries; pass --keep-entry or remove all but at most one entry"
        )));
      }
      let actions = entries
        .iter()
        .map(|row| {
          if selected_removes.contains(&row.id) {
            OrganizerDuplicateEntryAction::Remove
          } else {
            OrganizerDuplicateEntryAction::Keep
          }
        })
        .collect();
      (OrganizerDuplicateResolution::ResolvedBySelection, actions)
    } else {
      match classification {
        OrganizerDuplicateClassification::SameFolder => {
          let actions = entries
            .iter()
            .enumerate()
            .map(|(position, _)| {
              if position == 0 {
                OrganizerDuplicateEntryAction::Keep
              } else {
                OrganizerDuplicateEntryAction::Remove
              }
            })
            .collect();
          (OrganizerDuplicateResolution::AutoResolvable, actions)
        }
        OrganizerDuplicateClassification::ConflictingFolders => {
          let actions = vec![OrganizerDuplicateEntryAction::Unresolved; entries.len()];
          (OrganizerDuplicateResolution::ManualDecisionRequired, actions)
        }
      }
    };

    let mut planned_entries = Vec::with_capacity(entries.len());
    for (row, action) in entries.into_iter().zip(entry_actions) {
      let folder_path = row
        .parent_id
        .as_deref()
        .and_then(|parent_id| resolve_organizer_folder_id(&tolerant.snapshot, parent_id))
        .map(|resolved| resolved.path)
        .unwrap_or_default();
      match action {
        OrganizerDuplicateEntryAction::Remove => removed_entry_ids.push(row.id.clone()),
        OrganizerDuplicateEntryAction::Unresolved => unresolved_entry_ids.push(row.id.clone()),
        OrganizerDuplicateEntryAction::Keep => {}
      }
      planned_entries.push(OrganizerDuplicateEntry {
        entry_id: row.id.clone(),
        parent_id: row.parent_id.clone(),
        folder_path,
        index: row.index.clone(),
        action,
      });
    }

    groups.push(OrganizerDuplicateGroup {
      link_type,
      target_workspace_id,
      target_id,
      classification,
      resolution,
      entries: planned_entries,
    });
  }

  removed_entry_ids.sort();
  removed_entry_ids.dedup();
  unresolved_entry_ids.sort();
  unresolved_entry_ids.dedup();

  let other_inconsistencies = tolerant
    .inconsistencies
    .iter()
    .filter(|issue| issue.kind != super::OrganizerInconsistencyKind::DuplicateResourceLink)
    .cloned()
    .collect();

  let delta = if removed_entry_ids.is_empty() || (!selection.safe_only && !unresolved_entry_ids.is_empty()) {
    Vec::new()
  } else {
    let repair_doc = Doc::new();
    if !source.is_empty() {
      let update = Update::decode_v1(source).map_err(|error| {
        tracing::error!(
          %workspace_id,
          revision,
          payload_bytes = source.len(),
          error = %error,
          "organizer.duplicate_repair.yjs_decode_failed"
        );
        OrganizerError::Decode
      })?;
      repair_doc.transact_mut().apply_update(update).map_err(|error| {
        tracing::error!(
          %workspace_id,
          revision,
          payload_bytes = source.len(),
          error = %error,
          "organizer.duplicate_repair.yjs_apply_failed"
        );
        OrganizerError::Decode
      })?;
    }
    let before = repair_doc.transact().state_vector();
    let index_map = repair_doc.get_or_insert_map(FOLDER_INDEX_MAP);
    let target_rows = removed_entry_ids
      .iter()
      .map(|id| (id.as_str(), repair_doc.get_or_insert_map(id.as_str())))
      .collect::<Vec<_>>();
    {
      let mut txn = repair_doc.transact_mut();
      index_map.insert(&mut txn, DELETED_FLAG, true);
      for (id, row) in &target_rows {
        tombstone_organizer_row(row, &mut txn, id);
        index_map.remove(&mut txn, id);
      }
    }
    repair_doc.transact().encode_state_as_update_v1(&before)
  };

  Ok(OrganizerDuplicateRepairPlan {
    workspace_id,
    revision: revision.to_string(),
    safe_only: selection.safe_only,
    groups,
    removed_entry_ids,
    unresolved_entry_ids,
    other_inconsistencies,
    delta,
  })
}
