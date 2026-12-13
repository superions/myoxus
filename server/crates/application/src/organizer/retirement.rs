// SPDX-License-Identifier: AGPL-3.0-or-later
//! Final Organizer link removal shared by atomic deletion and automatic catch-up.

use std::collections::{HashMap, HashSet};

use uuid::Uuid;
use yrs::updates::decoder::Decode;
use yrs::{Any, Doc, Map, Out, ReadTxn, Transact, Update};

use super::{DELETED_FLAG, FOLDER_INDEX_MAP, OrganizerError, map_optional_string};

pub struct OrganizerDocumentLinkRemoval {
  pub update: Vec<u8>,
  pub entry_ids: Vec<String>,
}

/// Batched Organizer projection result for overview doc-link retirement and
/// per-folder `overviewDocId` synchronization.
pub struct OrganizerOverviewReconciliation {
  pub update: Vec<u8>,
  pub removed_entry_ids: Vec<String>,
  pub updated_folder_ids: Vec<String>,
}

/// Collect all live `type = 'doc'` link targets `(target_workspace_id, doc_key)`
/// present in an Organizer `db$<ws>$folders` Yjs document.
///
/// Scans canonical root maps (both indexed and unindexed legacy rows) while
/// ignoring tombstoned entries. Any malformed `targetWorkspaceId` falls back
/// conservatively to `organizer_workspace_id` so the Stage-2 `database_row`
/// backfill never misclassifies an Organizer-referenced document.
pub fn list_organizer_doc_targets(
  payload: &[u8],
  organizer_workspace_id: Uuid,
) -> Result<Vec<(Uuid, String)>, OrganizerError> {
  if payload.is_empty() {
    return Ok(Vec::new());
  }
  let doc = Doc::new();
  doc
    .transact_mut()
    .apply_update(Update::decode_v1(payload).map_err(|_| OrganizerError::Decode)?)
    .map_err(|_| OrganizerError::Decode)?;
  let txn = doc.transact();
  let mut targets = Vec::new();
  for (name, _) in txn.root_refs() {
    if name == FOLDER_INDEX_MAP {
      continue;
    }
    let Some(row) = txn.get_map(name) else {
      continue;
    };
    if matches!(row.get(&txn, DELETED_FLAG), Some(Out::Any(Any::Bool(true)))) {
      continue;
    }
    if map_optional_string(&row, &txn, "type").ok().flatten().as_deref() != Some("doc") {
      continue;
    }
    let Some(key) = map_optional_string(&row, &txn, "data")
      .ok()
      .flatten()
      .filter(|value| !value.is_empty())
    else {
      continue;
    };
    let target_workspace = map_optional_string(&row, &txn, "targetWorkspaceId")
      .ok()
      .flatten()
      .and_then(|value| Uuid::parse_str(&value).ok())
      .unwrap_or(organizer_workspace_id);
    targets.push((target_workspace, key));
  }
  Ok(targets)
}

/// Collect all live `type = 'folder'` IDs present in an Organizer
/// `db$<ws>$folders` Yjs document.
///
/// Tombstoned rows (`$$DELETED = true`) and non-folder rows (including Extract's
/// `type = 'workspace'` placeholder and `type = 'doc'` links) are excluded.
pub fn list_live_folder_ids(payload: &[u8]) -> Result<HashSet<String>, OrganizerError> {
  if payload.is_empty() {
    return Ok(HashSet::new());
  }
  let doc = Doc::new();
  doc
    .transact_mut()
    .apply_update(Update::decode_v1(payload).map_err(|_| OrganizerError::Decode)?)
    .map_err(|_| OrganizerError::Decode)?;
  let txn = doc.transact();
  let mut folder_ids = HashSet::new();
  for (name, _) in txn.root_refs() {
    if name == FOLDER_INDEX_MAP {
      continue;
    }
    let Some(row) = txn.get_map(name) else {
      continue;
    };
    if matches!(row.get(&txn, DELETED_FLAG), Some(Out::Any(Any::Bool(true)))) {
      continue;
    }
    if map_optional_string(&row, &txn, "type").ok().flatten().as_deref() != Some("folder") {
      continue;
    }
    let folder_id = map_optional_string(&row, &txn, "id")
      .ok()
      .flatten()
      .unwrap_or_else(|| name.to_string());
    if !folder_id.is_empty() {
      folder_ids.insert(folder_id);
    }
  }
  Ok(folder_ids)
}

/// Reconcile an Organizer `db$<ws>$folders` document in one idempotent Yjs delta:
/// 1. Tombstone local `type = 'doc'` links matching `remove_local_doc_keys`
///    (foreign cross-workspace links are preserved).
/// 2. Synchronize read-only `overviewDocId` on every live `type = 'folder'` row
///    against `folder_overviews` (`folder_id -> overview_doc_external_id`),
///    removing any stale or spoofed `overviewDocId` on unbound folders and on
///    every live non-folder row (including Extract `workspace` placeholders).
///
/// Returns an empty `update` when the Organizer document is already converged.
pub fn reconcile_organizer_overview_projections(
  payload: &[u8],
  organizer_workspace_id: Uuid,
  remove_local_doc_keys: &HashSet<String>,
  folder_overviews: &HashMap<String, String>,
) -> Result<OrganizerOverviewReconciliation, OrganizerError> {
  if payload.is_empty() {
    return Ok(OrganizerOverviewReconciliation {
      update: Vec::new(),
      removed_entry_ids: Vec::new(),
      updated_folder_ids: Vec::new(),
    });
  }
  let doc = Doc::new();
  doc
    .transact_mut()
    .apply_update(Update::decode_v1(payload).map_err(|_| OrganizerError::Decode)?)
    .map_err(|_| OrganizerError::Decode)?;
  let index = doc.get_or_insert_map(FOLDER_INDEX_MAP);
  let rows = {
    let txn = doc.transact();
    txn
      .root_refs()
      .filter_map(|(name, _)| {
        (name != FOLDER_INDEX_MAP)
          .then(|| txn.get_map(name).map(|map| (name.to_string(), map)))
          .flatten()
      })
      .collect::<Vec<_>>()
  };

  let mut to_remove = Vec::new();
  let mut to_update_folders: Vec<(String, yrs::MapRef, Option<String>)> = Vec::new();
  {
    let txn = doc.transact();
    for (root_id, row) in rows {
      let is_deleted = matches!(row.get(&txn, DELETED_FLAG), Some(Out::Any(Any::Bool(true))));
      if is_deleted {
        continue;
      }
      let row_type = map_optional_string(&row, &txn, "type").ok().flatten();
      match row_type.as_deref() {
        Some("doc") => {
          let key_matches = map_optional_string(&row, &txn, "data")
            .ok()
            .flatten()
            .is_some_and(|key| remove_local_doc_keys.contains(&key));
          if key_matches {
            let target = map_optional_string(&row, &txn, "targetWorkspaceId")
              .map_err(|_| OrganizerError::MalformedRow(root_id.clone()))?
              .map(|value| Uuid::parse_str(&value).map_err(|_| OrganizerError::MalformedRow(root_id.clone())))
              .transpose()?
              .unwrap_or(organizer_workspace_id);
            if target == organizer_workspace_id {
              let entry_id = map_optional_string(&row, &txn, "id")
                .map_err(|_| OrganizerError::MalformedRow(root_id.clone()))?
                .unwrap_or_else(|| root_id.clone());
              to_remove.push((root_id, entry_id, row));
              continue;
            }
          }
          if row.get(&txn, "overviewDocId").is_some() {
            let row_id = map_optional_string(&row, &txn, "id")
              .ok()
              .flatten()
              .unwrap_or_else(|| root_id.clone());
            to_update_folders.push((row_id, row, None));
          }
        }
        Some("folder") => {
          let folder_id = map_optional_string(&row, &txn, "id")
            .ok()
            .flatten()
            .unwrap_or_else(|| root_id.clone());
          let expected = folder_overviews
            .get(&folder_id)
            .filter(|value| !value.is_empty())
            .cloned();
          let current = map_optional_string(&row, &txn, "overviewDocId").ok().flatten();
          let raw_present = row.get(&txn, "overviewDocId").is_some();
          let needs_change = match &expected {
            Some(expected_id) => current.as_deref() != Some(expected_id.as_str()),
            None => raw_present,
          };
          if needs_change {
            to_update_folders.push((folder_id, row, expected));
          }
        }
        _ => {
          if row.get(&txn, "overviewDocId").is_some() {
            let row_id = map_optional_string(&row, &txn, "id")
              .ok()
              .flatten()
              .unwrap_or_else(|| root_id.clone());
            to_update_folders.push((row_id, row, None));
          }
        }
      }
    }
  }

  if to_remove.is_empty() && to_update_folders.is_empty() {
    return Ok(OrganizerOverviewReconciliation {
      update: Vec::new(),
      removed_entry_ids: Vec::new(),
      updated_folder_ids: Vec::new(),
    });
  }

  let before = doc.transact().state_vector();
  {
    let mut txn = doc.transact_mut();
    if !to_remove.is_empty() {
      index.insert(&mut txn, DELETED_FLAG, true);
      for (root_id, entry_id, row) in &to_remove {
        for field in [
          "id",
          "parentId",
          "data",
          "type",
          "index",
          "targetWorkspaceId",
          "overviewDocId",
        ] {
          row.remove(&mut txn, field);
        }
        row.insert(&mut txn, DELETED_FLAG, true);
        index.remove(&mut txn, root_id);
        index.remove(&mut txn, entry_id);
      }
    }
    for (_, row, expected) in &to_update_folders {
      match expected {
        Some(doc_id) => {
          row.insert(&mut txn, "overviewDocId", doc_id.as_str());
        }
        None => {
          row.remove(&mut txn, "overviewDocId");
        }
      }
    }
  }

  let update = doc.transact().encode_state_as_update_v1(&before);
  Ok(OrganizerOverviewReconciliation {
    update,
    removed_entry_ids: to_remove.into_iter().map(|(_, id, _)| id).collect(),
    updated_folder_ids: to_update_folders.into_iter().map(|(id, _, _)| id).collect(),
  })
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn retirement_removes_indexed_and_unindexed_local_links_but_preserves_foreign_links() {
    let owner = Uuid::new_v4();
    let foreign = Uuid::new_v4();
    let doc = Doc::new();
    let index = doc.get_or_insert_map(FOLDER_INDEX_MAP);
    for (id, indexed, target) in [
      ("indexed", true, None),
      ("unindexed", false, None),
      ("foreign", true, Some(foreign)),
    ] {
      let row = doc.get_or_insert_map(id);
      let mut txn = doc.transact_mut();
      for (field, value) in [
        ("id", id),
        ("parentId", "folder"),
        ("type", "doc"),
        ("data", "deleted-key"),
        ("index", "a0"),
      ] {
        row.insert(&mut txn, field, value);
      }
      if let Some(target) = target {
        row.insert(&mut txn, "targetWorkspaceId", target.to_string());
      }
      if indexed {
        index.insert(&mut txn, id, true);
      }
    }
    let payload = doc.transact().encode_state_as_update_v1(&Default::default());
    let removed = remove_document_links(&payload, owner, owner, &["deleted-key".into()]).unwrap();
    assert_eq!(removed.entry_ids.len(), 2);
    doc
      .transact_mut()
      .apply_update(Update::decode_v1(&removed.update).unwrap())
      .unwrap();
    let txn = doc.transact();
    for id in ["indexed", "unindexed"] {
      let row = txn.get_map(id).unwrap();
      assert!(matches!(row.get(&txn, DELETED_FLAG), Some(Out::Any(Any::Bool(true)))));
      assert!(row.get(&txn, "data").is_none());
      assert!(index.get(&txn, id).is_none());
    }
    assert!(index.get(&txn, "foreign").is_some());
    assert!(txn.get_map("foreign").unwrap().get(&txn, "data").is_some());
    let after = txn.encode_state_as_update_v1(&Default::default());
    assert!(
      remove_document_links(&after, owner, owner, &["deleted-key".into()])
        .unwrap()
        .update
        .is_empty()
    );
  }

  #[test]
  fn overview_projection_reconciles_doc_links_and_folder_overview_ids_idempotently() {
    let owner = Uuid::new_v4();
    let foreign = Uuid::new_v4();
    let doc = Doc::new();
    let index = doc.get_or_insert_map(FOLDER_INDEX_MAP);
    for (id, row_type, data, target, extra_overview) in [
      ("folder-bound", "folder", "Bound", None, None),
      ("folder-stale", "folder", "Stale", None, Some("stale-doc")),
      ("local-overview", "doc", "ov-1", None, None),
      ("foreign-overview", "doc", "ov-1", Some(foreign), None),
      ("regular-doc", "doc", "doc-1", None, None),
    ] {
      let row = doc.get_or_insert_map(id);
      let mut txn = doc.transact_mut();
      row.insert(&mut txn, "id", id);
      row.insert(&mut txn, "type", row_type);
      row.insert(&mut txn, "data", data);
      row.insert(&mut txn, "index", "a0");
      if let Some(target) = target {
        row.insert(&mut txn, "targetWorkspaceId", target.to_string());
      }
      if let Some(extra) = extra_overview {
        row.insert(&mut txn, "overviewDocId", extra);
      }
      index.insert(&mut txn, id, true);
    }
    let payload = doc.transact().encode_state_as_update_v1(&Default::default());
    let targets = list_organizer_doc_targets(&payload, owner).unwrap();
    assert!(targets.contains(&(owner, "ov-1".to_string())));
    assert!(targets.contains(&(foreign, "ov-1".to_string())));
    assert!(targets.contains(&(owner, "doc-1".to_string())));

    let remove_keys = HashSet::from(["ov-1".to_string()]);
    let folder_overviews = HashMap::from([("folder-bound".to_string(), "ov-1".to_string())]);
    let reconciled =
      reconcile_organizer_overview_projections(&payload, owner, &remove_keys, &folder_overviews).unwrap();
    assert_eq!(reconciled.removed_entry_ids, vec!["local-overview".to_string()]);
    assert_eq!(reconciled.updated_folder_ids.len(), 2);

    doc
      .transact_mut()
      .apply_update(Update::decode_v1(&reconciled.update).unwrap())
      .unwrap();
    let txn = doc.transact();
    assert!(matches!(
      txn.get_map("local-overview").unwrap().get(&txn, DELETED_FLAG),
      Some(Out::Any(Any::Bool(true)))
    ));
    assert!(txn.get_map("foreign-overview").unwrap().get(&txn, "data").is_some());
    assert_eq!(
      map_optional_string(&txn.get_map("folder-bound").unwrap(), &txn, "overviewDocId").unwrap(),
      Some("ov-1".to_string())
    );
    assert!(
      txn
        .get_map("folder-stale")
        .unwrap()
        .get(&txn, "overviewDocId")
        .is_none()
    );

    let converged = txn.encode_state_as_update_v1(&Default::default());
    let second = reconcile_organizer_overview_projections(&converged, owner, &remove_keys, &folder_overviews).unwrap();
    assert!(second.update.is_empty());
  }
}

/// Tombstone only document links to these keys in the qualified target workspace.
///
/// Scan canonical row maps, not just the visible/indexed projection: legacy
/// unindexed rows and indexed tombstones need the same cleanup. Foreign links
/// with a coincidentally identical external key are never removed. Trash does
/// not use this projection, so restore keeps the original placement.
pub fn remove_document_links(
  payload: &[u8],
  organizer_workspace_id: Uuid,
  target_workspace_id: Uuid,
  document_keys: &[String],
) -> Result<OrganizerDocumentLinkRemoval, OrganizerError> {
  let doc = Doc::new();
  if !payload.is_empty() {
    doc
      .transact_mut()
      .apply_update(Update::decode_v1(payload).map_err(|_| OrganizerError::Decode)?)
      .map_err(|_| OrganizerError::Decode)?;
  }
  let index = doc.get_or_insert_map(FOLDER_INDEX_MAP);
  let rows = {
    let txn = doc.transact();
    txn
      .root_refs()
      // Root types decoded from updates have no encoded Map type tag. Resolve
      // them through the named root accessor, as the Organizer ORM does.
      .filter_map(|(name, _)| {
        (name != FOLDER_INDEX_MAP)
          .then(|| txn.get_map(name).map(|map| (name.to_string(), map)))
          .flatten()
      })
      .collect::<Vec<_>>()
  };
  let mut selected = Vec::new();
  {
    let txn = doc.transact();
    for (root_id, row) in rows {
      let indexed_tombstone =
        matches!(row.get(&txn, DELETED_FLAG), Some(Out::Any(Any::Bool(true)))) && index.get(&txn, &root_id).is_some();
      let target_matches = map_optional_string(&row, &txn, "type").ok().flatten().as_deref() == Some("doc")
        && map_optional_string(&row, &txn, "data")
          .ok()
          .flatten()
          .is_some_and(|key| document_keys.contains(&key));
      if !target_matches && !indexed_tombstone {
        continue;
      }
      // A tombstone has no target fields; clearing its stale index is safe.
      if target_matches {
        let target = map_optional_string(&row, &txn, "targetWorkspaceId")
          .map_err(|_| OrganizerError::MalformedRow(root_id.clone()))?
          .map(|value| Uuid::parse_str(&value).map_err(|_| OrganizerError::MalformedRow(root_id.clone())))
          .transpose()?
          .unwrap_or(organizer_workspace_id);
        if target != target_workspace_id {
          continue;
        }
      }
      let entry_id = map_optional_string(&row, &txn, "id")
        .map_err(|_| OrganizerError::MalformedRow(root_id.clone()))?
        .unwrap_or_else(|| root_id.clone());
      selected.push((root_id, entry_id, row));
    }
  }
  if selected.is_empty() {
    return Ok(OrganizerDocumentLinkRemoval {
      update: Vec::new(),
      entry_ids: Vec::new(),
    });
  }
  let before = doc.transact().state_vector();
  {
    let mut txn = doc.transact_mut();
    index.insert(&mut txn, DELETED_FLAG, true);
    for (root_id, entry_id, row) in &selected {
      for field in [
        "id",
        "parentId",
        "data",
        "type",
        "index",
        "targetWorkspaceId",
        "overviewDocId",
      ] {
        row.remove(&mut txn, field);
      }
      row.insert(&mut txn, DELETED_FLAG, true);
      index.remove(&mut txn, root_id);
      index.remove(&mut txn, entry_id);
    }
  }
  let update = doc.transact().encode_state_as_update_v1(&before);
  Ok(OrganizerDocumentLinkRemoval {
    update,
    entry_ids: selected.into_iter().map(|(_, id, _)| id).collect(),
  })
}
