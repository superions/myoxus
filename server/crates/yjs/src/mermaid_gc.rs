// SPDX-License-Identifier: AGPL-3.0-or-later
//! Maintenance helpers for detecting and pruning orphaned Mermaid GFX elements
//! stored on `myoxus:surface` blocks.
//!
//! Embedded Page Mermaid diagrams and native Edgeless Mermaid diagrams share
//! `myoxus:surface`'s `prop:elements` map. Older client/server deletion paths
//! could delete a `myoxus:mermaid` block without removing its managed surface
//! elements, leaving orphaned shapes and connectors behind.

use std::collections::{BTreeSet, HashSet};

use thiserror::Error;
use yrs::updates::decoder::Decode;
use yrs::{Any, Doc, Map, ReadTxn, Transact, Update};

use crate::resolve_flavour;

/// Persisted `mermaidRole` wire values owned by Mermaid GFX projections.
///
/// Must stay in sync with
/// `virgultum/editor/blocks/mermaid/src/families/runtime/gfx-element-roles.ts`.
pub const MANAGED_MERMAID_GFX_ROLES: [&str; 5] = [
  "mermaid-flowchart-node",
  "mermaid-flowchart-edge",
  "mermaid-flowchart-subgraph",
  "mermaid-relationship-detail",
  "mermaid-diagram-title",
];

#[derive(Debug, Error, PartialEq, Eq)]
pub enum MermaidOrphanPruneError {
  #[error("invalid Yjs document payload")]
  InvalidYjsPayload,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MermaidOrphanPruneResult {
  /// Sorted surface element IDs removed because they carry a managed
  /// `mermaidRole` and are not referenced by any surviving block's
  /// `prop:childElementIds`.
  pub orphan_element_ids: Vec<String>,
  /// Minimal append-only Yjs v1 update removing the orphaned elements, or
  /// `None` when the document has no orphaned Mermaid surface elements.
  pub delta: Option<Vec<u8>>,
}

pub(crate) fn block_child_element_ids(block: &yrs::MapRef, txn: &impl ReadTxn) -> Vec<String> {
  match block
    .get(txn, "prop:childElementIds")
    .or_else(|| block.get(txn, "childElementIds"))
  {
    Some(yrs::Out::YMap(map)) => {
      let is_boxed = matches!(
        map.get(txn, "type"),
        Some(yrs::Out::Any(Any::String(marker)))
          if crate::SNAPSHOT_NATIVE_MARKERS.contains(&marker.as_ref())
      );
      if is_boxed {
        match map.get(txn, "value") {
          Some(yrs::Out::YMap(inner)) => inner
            .iter(txn)
            .filter(|(_, value)| !matches!(value, yrs::Out::Any(Any::Bool(false) | Any::Null | Any::Undefined)))
            .map(|(key, _)| key.to_string())
            .collect(),
          Some(yrs::Out::Any(Any::Map(inner))) => inner
            .iter()
            .filter(|(_, value)| !matches!(value, Any::Bool(false) | Any::Null | Any::Undefined))
            .map(|(key, _)| key.to_string())
            .collect(),
          _ => Vec::new(),
        }
      } else {
        map
          .iter(txn)
          .filter(|(_, value)| !matches!(value, yrs::Out::Any(Any::Bool(false) | Any::Null | Any::Undefined)))
          .map(|(key, _)| key.to_string())
          .collect()
      }
    }
    Some(yrs::Out::Any(Any::Map(map))) => {
      let entries = if matches!(
        map.get("type"),
        Some(Any::String(marker)) if crate::SNAPSHOT_NATIVE_MARKERS.contains(&marker.as_ref())
      ) {
        match map.get("value") {
          Some(Any::Map(inner)) => inner,
          _ => return Vec::new(),
        }
      } else {
        &map
      };
      entries
        .iter()
        .filter(|(_, value)| !matches!(value, Any::Bool(false) | Any::Null | Any::Undefined))
        .map(|(key, _)| key.to_string())
        .collect()
    }
    _ => Vec::new(),
  }
}

pub(crate) fn surface_elements_map(block: &yrs::MapRef, txn: &impl ReadTxn) -> Option<yrs::MapRef> {
  let yrs::Out::YMap(elements) = block.get(txn, "prop:elements")? else {
    return None;
  };
  let is_boxed = matches!(
    elements.get(txn, "type"),
    Some(yrs::Out::Any(Any::String(marker)))
      if crate::SNAPSHOT_NATIVE_MARKERS.contains(&marker.as_ref())
  );
  if is_boxed {
    match elements.get(txn, "value") {
      Some(yrs::Out::YMap(inner)) => Some(inner),
      _ => None,
    }
  } else {
    Some(elements)
  }
}

fn block_flavour(block: &yrs::MapRef, txn: &impl ReadTxn) -> Option<String> {
  match block.get(txn, "sys:flavour").or_else(|| block.get(txn, "flavour")) {
    Some(yrs::Out::Any(Any::String(value))) => Some(value.to_string()),
    _ => None,
  }
}

pub(crate) fn collect_surface_group_child_ids(value: &yrs::Out, txn: &impl ReadTxn, owned: &mut HashSet<String>) {
  let children = match value {
    yrs::Out::YMap(map) => {
      if !matches!(map.get(txn, "type"), Some(yrs::Out::Any(Any::String(t))) if t.as_ref() == "group") {
        return;
      }
      map.get(txn, "children")
    }
    yrs::Out::Any(Any::Map(map)) => {
      if !matches!(map.get("type"), Some(Any::String(t)) if t.as_ref() == "group") {
        return;
      }
      map.get("children").cloned().map(yrs::Out::Any)
    }
    _ => return,
  };
  let Some(children) = children else {
    return;
  };
  match children {
    yrs::Out::YMap(children_map) => {
      let is_boxed = matches!(
        children_map.get(txn, "type"),
        Some(yrs::Out::Any(Any::String(marker)))
          if crate::SNAPSHOT_NATIVE_MARKERS.contains(&marker.as_ref())
      );
      let target = if is_boxed {
        match children_map.get(txn, "value") {
          Some(yrs::Out::YMap(inner)) => inner,
          _ => return,
        }
      } else {
        children_map
      };
      for (child_id, entry) in target.iter(txn) {
        if !matches!(entry, yrs::Out::Any(Any::Bool(false) | Any::Null | Any::Undefined)) {
          owned.insert(child_id.to_string());
        }
      }
    }
    yrs::Out::Any(Any::Map(children_map)) => {
      let entries = if matches!(
        children_map.get("type"),
        Some(Any::String(marker)) if crate::SNAPSHOT_NATIVE_MARKERS.contains(&marker.as_ref())
      ) {
        match children_map.get("value") {
          Some(Any::Map(inner)) => inner,
          _ => return,
        }
      } else {
        &children_map
      };
      for (child_id, entry) in entries.iter() {
        if !matches!(entry, Any::Bool(false) | Any::Null | Any::Undefined) {
          owned.insert(child_id.to_string());
        }
      }
    }
    _ => {}
  }
}

fn element_mermaid_role(value: &yrs::Out, txn: &impl ReadTxn) -> Option<String> {
  match value {
    yrs::Out::YMap(map) => match map.get(txn, "mermaidRole") {
      Some(yrs::Out::Any(Any::String(role))) => Some(role.to_string()),
      _ => None,
    },
    yrs::Out::Any(Any::Map(map)) => match map.get("mermaidRole") {
      Some(Any::String(role)) => Some(role.to_string()),
      _ => None,
    },
    _ => None,
  }
}

fn is_managed_mermaid_role(role: &str) -> bool {
  MANAGED_MERMAID_GFX_ROLES.contains(&role)
}

/// Inspect a full Yjs v1 document state and compute a minimal append-only Yjs
/// update that deletes orphaned Mermaid GFX elements from `myoxus:surface`.
///
/// An element in `myoxus:surface`'s `prop:elements` map is considered an orphan
/// if and only if:
/// 1. It carries one of [`MANAGED_MERMAID_GFX_ROLES`] in `mermaidRole`.
/// 2. Its ID is not present in any surviving block's `prop:childElementIds`
///    (covering both `myoxus:mermaid` and legacy `myoxus:frame` owners).
///
/// Ordinary user canvas shapes without a managed `mermaidRole` are never
/// touched.
pub fn prune_orphaned_mermaid_surface_elements(
  state: &[u8],
) -> Result<MermaidOrphanPruneResult, MermaidOrphanPruneError> {
  if state.is_empty() {
    return Ok(MermaidOrphanPruneResult {
      orphan_element_ids: Vec::new(),
      delta: None,
    });
  }

  let doc = Doc::new();
  let update = Update::decode_v1(state).map_err(|_| MermaidOrphanPruneError::InvalidYjsPayload)?;
  doc
    .transact_mut()
    .apply_update(update)
    .map_err(|_| MermaidOrphanPruneError::InvalidYjsPayload)?;

  let blocks = doc.get_or_insert_map("blocks");
  let mut txn = doc.transact_mut();

  let mut owned_element_ids = HashSet::new();
  let mut surface_maps = Vec::new();
  for (_, value) in blocks.iter(&txn) {
    let yrs::Out::YMap(block) = value else {
      continue;
    };
    for element_id in block_child_element_ids(&block, &txn) {
      owned_element_ids.insert(element_id);
    }
    if block_flavour(&block, &txn).is_some_and(|flavour| resolve_flavour(&flavour) == "myoxus:surface")
      && let Some(elements_map) = surface_elements_map(&block, &txn)
    {
      surface_maps.push(elements_map);
    }
  }

  // Also protect elements referenced by user-created surface `group` elements
  // so maintenance pruning can never leave a dangling group membership entry.
  for elements_map in &surface_maps {
    for (_, value) in elements_map.iter(&txn) {
      collect_surface_group_child_ids(&value, &txn, &mut owned_element_ids);
    }
  }

  let mut orphan_ids = BTreeSet::new();
  let mut removals: Vec<(yrs::MapRef, Vec<String>)> = Vec::new();
  for elements_map in surface_maps {
    let mut keys_to_remove = Vec::new();
    for (element_id, value) in elements_map.iter(&txn) {
      if owned_element_ids.contains(element_id) {
        continue;
      }
      if element_mermaid_role(&value, &txn).is_some_and(|role| is_managed_mermaid_role(&role)) {
        orphan_ids.insert(element_id.to_string());
        keys_to_remove.push(element_id.to_string());
      }
    }
    if !keys_to_remove.is_empty() {
      removals.push((elements_map, keys_to_remove));
    }
  }

  if removals.is_empty() {
    return Ok(MermaidOrphanPruneResult {
      orphan_element_ids: Vec::new(),
      delta: None,
    });
  }

  for (elements_map, keys_to_remove) in removals {
    for element_id in keys_to_remove {
      elements_map.remove(&mut txn, element_id.as_str());
    }
  }

  let delta = txn.encode_update_v1();
  Ok(MermaidOrphanPruneResult {
    orphan_element_ids: orphan_ids.into_iter().collect(),
    delta: Some(delta),
  })
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::{markdown_to_yjs, merge_updates};
  use yrs::MapPrelim;

  fn surface_element_keys(state: &[u8]) -> Vec<String> {
    let doc = Doc::new();
    doc
      .transact_mut()
      .apply_update(Update::decode_v1(state).expect("decode"))
      .expect("apply");
    let blocks = doc.get_or_insert_map("blocks");
    let txn = doc.transact();
    for (_, value) in blocks.iter(&txn) {
      if let yrs::Out::YMap(block) = value
        && block_flavour(&block, &txn).is_some_and(|flavour| resolve_flavour(&flavour) == "myoxus:surface")
        && let Some(elements) = surface_elements_map(&block, &txn)
      {
        let mut keys: Vec<String> = elements.iter(&txn).map(|(k, _)| k.to_string()).collect();
        keys.sort();
        return keys;
      }
    }
    Vec::new()
  }

  #[test]
  fn prunes_only_unowned_managed_mermaid_surface_elements_and_is_idempotent() {
    let base = markdown_to_yjs("Workflow", "```mermaid\nflowchart TD\n  A --> B\n```").expect("fixture");
    let doc = Doc::new();
    doc
      .transact_mut()
      .apply_update(Update::decode_v1(&base).unwrap())
      .unwrap();

    let state = {
      let blocks = doc.get_or_insert_map("blocks");
      let mut txn = doc.transact_mut();
      let mut mermaid_id = String::new();
      let mut surface_id = String::new();
      for (id, value) in blocks.iter(&txn) {
        if let yrs::Out::YMap(block) = value {
          match block_flavour(&block, &txn).as_deref() {
            Some("myoxus:mermaid") => mermaid_id = id.to_string(),
            Some("myoxus:surface") => surface_id = id.to_string(),
            _ => {}
          }
        }
      }
      let yrs::Out::YMap(mermaid) = blocks.get(&txn, &mermaid_id).unwrap() else {
        panic!("mermaid block");
      };
      let child_ids = mermaid.insert(&mut txn, "prop:childElementIds", MapPrelim::default());
      child_ids.insert(&mut txn, "live-node", true);
      child_ids.insert(&mut txn, "live-edge", true);
      child_ids.insert(&mut txn, "detached-flag-false", false);

      // Legacy frame owner also protects its children, including boxed maps.
      let frame = blocks.insert(&mut txn, "legacy-frame", MapPrelim::default());
      frame.insert(&mut txn, "sys:id", "legacy-frame");
      frame.insert(&mut txn, "sys:flavour", "myoxus:frame");
      let boxed_frame_children = frame.insert(&mut txn, "prop:childElementIds", MapPrelim::default());
      boxed_frame_children.insert(&mut txn, "type", crate::NATIVE_BOXED_MARKER);
      let frame_children = boxed_frame_children.insert(&mut txn, "value", MapPrelim::default());
      frame_children.insert(&mut txn, "frame-node", true);

      let yrs::Out::YMap(surface) = blocks.get(&txn, &surface_id).unwrap() else {
        panic!("surface block");
      };
      let elements = surface_elements_map(&surface, &txn).expect("elements");

      let add_element = |txn: &mut yrs::TransactionMut<'_>, id: &str, role: Option<&str>| {
        let el = elements.insert(txn, id, MapPrelim::default());
        el.insert(txn, "id", id);
        if let Some(role) = role {
          el.insert(txn, "mermaidRole", role);
        }
      };

      add_element(&mut txn, "live-node", Some("mermaid-flowchart-node"));
      add_element(&mut txn, "live-edge", Some("mermaid-flowchart-edge"));
      add_element(&mut txn, "frame-node", Some("mermaid-flowchart-node"));
      add_element(&mut txn, "grouped-node", Some("mermaid-flowchart-node"));
      let group = elements.insert(&mut txn, "user-group", MapPrelim::default());
      group.insert(&mut txn, "id", "user-group");
      group.insert(&mut txn, "type", "group");
      let group_children = group.insert(&mut txn, "children", MapPrelim::default());
      group_children.insert(&mut txn, "grouped-node", true);
      add_element(&mut txn, "user-shape", None);
      add_element(&mut txn, "custom-role-shape", Some("user-custom-role"));
      add_element(&mut txn, "orphan-node", Some("mermaid-flowchart-node"));
      add_element(&mut txn, "orphan-edge", Some("mermaid-flowchart-edge"));
      add_element(&mut txn, "orphan-subgraph", Some("mermaid-flowchart-subgraph"));
      add_element(&mut txn, "orphan-detail", Some("mermaid-relationship-detail"));
      add_element(&mut txn, "orphan-title", Some("mermaid-diagram-title"));
      add_element(&mut txn, "detached-flag-false", Some("mermaid-flowchart-node"));

      txn.encode_state_as_update_v1(&Default::default())
    };

    let result = prune_orphaned_mermaid_surface_elements(&state).expect("prune");
    assert_eq!(
      result.orphan_element_ids,
      vec![
        "detached-flag-false".to_string(),
        "orphan-detail".to_string(),
        "orphan-edge".to_string(),
        "orphan-node".to_string(),
        "orphan-subgraph".to_string(),
        "orphan-title".to_string(),
      ]
    );
    let delta = result.delta.expect("delta");
    let merged = merge_updates(vec![state, delta]).expect("merge");
    assert_eq!(
      surface_element_keys(&merged),
      vec![
        "custom-role-shape".to_string(),
        "frame-node".to_string(),
        "grouped-node".to_string(),
        "live-edge".to_string(),
        "live-node".to_string(),
        "user-group".to_string(),
        "user-shape".to_string(),
      ]
    );

    // Second pass is an exact no-op.
    let second = prune_orphaned_mermaid_surface_elements(&merged).expect("second prune");
    assert!(second.orphan_element_ids.is_empty());
    assert!(second.delta.is_none());
  }

  #[test]
  fn handles_empty_and_invalid_payloads() {
    let empty = prune_orphaned_mermaid_surface_elements(&[]).expect("empty");
    assert!(empty.orphan_element_ids.is_empty());
    assert!(empty.delta.is_none());

    assert_eq!(
      prune_orphaned_mermaid_surface_elements(&[0xff, 0xff, 0xff]),
      Err(MermaidOrphanPruneError::InvalidYjsPayload)
    );
  }
}
