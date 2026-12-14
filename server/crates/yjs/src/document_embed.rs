// SPDX-License-Identifier: AGPL-3.0-or-later
//! Output-only materialization of the existing selected document reference.
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::PortableSnapshotBlock;
use std::collections::HashSet;
use yrs::{Map, ReadTxn};

/// A containing document cannot grant access to data hidden in a reference.
/// Even malformed Calc Tables are opaque leaves, independent of their props.
pub fn is_opaque_reference<T: ReadTxn>(block: &yrs::MapRef, txn: &T) -> bool {
  match crate::resolve_flavour(&crate::block_string(block, txn, "flavour").unwrap_or_default()) {
    "myoxus:calc-table" => true,
    "myoxus:database" => crate::has_opaque_database_reference(block, txn),
    _ => false,
  }
}

/// Exclude opaque descendants before rich-text/footer materialization, including
/// the rootless renderer fallback.
pub fn opaque_reference_descendants<T: ReadTxn>(blocks: &yrs::MapRef, txn: &T) -> HashSet<String> {
  let mut pending = blocks
    .iter(txn)
    .flat_map(|(_, value)| match value {
      yrs::Out::YMap(block) if is_opaque_reference(&block, txn) => crate::block_children(&block, txn),
      _ => Vec::new(),
    })
    .collect::<Vec<_>>();
  let mut hidden = HashSet::new();
  while let Some(id) = pending.pop() {
    if !hidden.insert(id.clone()) {
      continue;
    }
    if let Some(yrs::Out::YMap(block)) = blocks.get(txn, &id) {
      pending.extend(crate::block_children(&block, txn));
    }
  }
  hidden
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Definition {
  pub id: String,
  pub page_id: String,
  pub workspace_id: Option<String>,
  pub params: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CalcTableDefinition {
  pub id: String,
  pub workbook_id: String,
  pub anchor_id: uuid::Uuid,
  #[serde(default)]
  pub include_public_values: bool,
}

/// Only reachable native blocks in a single Page may authorize a live
/// calculation. Detached CRDT residue is not a link.
pub fn calc_tables(doc: &yrs::Doc) -> Vec<(String, String, uuid::Uuid)> {
  calc_table_definitions(doc)
    .into_iter()
    .map(|def| (def.id, def.workbook_id, def.anchor_id))
    .collect()
}

fn calc_table_definitions(doc: &yrs::Doc) -> Vec<CalcTableDefinition> {
  use yrs::{Any, Out, Transact};
  let txn = doc.transact();
  let Some(blocks) = txn.get_map("blocks") else {
    return vec![];
  };
  let string = |b: &yrs::MapRef, k: &str| match b.get(&txn, k) {
    Some(Out::Any(Any::String(v))) => Some(v.to_string()),
    _ => None,
  };
  let flag = |b: &yrs::MapRef, k: &str| matches!(b.get(&txn, k), Some(Out::Any(Any::Bool(true))));
  let mut roots = blocks.iter(&txn).filter_map(|(id, v)| {
    let Out::YMap(b) = v else { return None };
    (crate::resolve_flavour(&string(&b, "sys:flavour")?) == "myoxus:page").then(|| id.to_owned())
  });
  let Some(root) = roots.next() else { return vec![] };
  if roots.next().is_some() {
    return vec![];
  }
  let mut todo = vec![root];
  let mut visited = std::collections::HashSet::new();
  let mut links = Vec::new();
  while let Some(id) = todo.pop() {
    if !visited.insert(id.clone()) {
      return vec![];
    }
    let Some(Out::YMap(block)) = blocks.get(&txn, &id) else {
      continue;
    };
    if string(&block, "sys:id").as_deref() != Some(&id) {
      continue;
    }
    let Some(flavour) = string(&block, "sys:flavour") else {
      continue;
    };
    match crate::resolve_flavour(&flavour) {
      "myoxus:surface" => continue,
      "myoxus:calc-table" => {
        if let (Some(workbook_id), Some(anchor_id)) = (
          string(&block, "prop:workbookId"),
          string(&block, "prop:anchorId").and_then(|v| uuid::Uuid::parse_str(&v).ok()),
        ) {
          links.push(CalcTableDefinition {
            id,
            workbook_id,
            anchor_id,
            include_public_values: flag(&block, "prop:includePublicValues"),
          });
        }
      }
      _ => todo.extend(crate::legacy_database::block_children(&block, &txn)),
    }
  }
  links
}

/// Extract reachable native Calc Table definitions from an encoded Yjs-v1 snapshot.
pub fn inspect_calc_tables(snapshot: &[u8]) -> Vec<CalcTableDefinition> {
  use yrs::{Transact, updates::decoder::Decode};
  if snapshot.is_empty() {
    return Vec::new();
  }
  let Ok(update) = yrs::Update::decode_v1(snapshot) else {
    return Vec::new();
  };
  let doc = yrs::Doc::new();
  {
    let mut txn = doc.transact_mut();
    if txn.apply_update(update).is_err() {
      return Vec::new();
    }
  }
  calc_table_definitions(&doc)
}

/// Extract reachable native Calc Table blocks from an encoded Yjs-v1 snapshot.
pub fn calc_tables_in_snapshot(snapshot: &[u8]) -> Vec<(String, String, uuid::Uuid)> {
  inspect_calc_tables(snapshot)
    .into_iter()
    .map(|def| (def.id, def.workbook_id, def.anchor_id))
    .collect()
}

fn capture(snapshot: &[u8]) -> Result<Vec<PortableSnapshotBlock>, String> {
  let capture = crate::native_snapshot::document_to_export_snapshot(snapshot, "embed-output", "")?;
  serde_json::from_value(capture["blocks"].clone()).map_err(|_| "invalid embed capture".into())
}

pub fn inspect(snapshot: &[u8]) -> Result<Vec<Definition>, String> {
  if snapshot.is_empty() {
    return Ok(Vec::new());
  }
  if !crate::extract_document_references_from_yjs(snapshot)?
    .occurrences
    .iter()
    .any(|reference| {
      reference.link_kind == crate::DocumentReferenceLinkKind::EmbedSyncedDoc
        && crate::markdown::markdown_block_selection(Some(&reference.params_json)) != Ok(None)
    })
  {
    return Ok(Vec::new());
  }
  capture(snapshot)?
    .into_iter()
    .filter(|block| block.flavour == "myoxus:embed-synced-doc")
    .filter_map(|block| {
      let params = block.props.get("params")?;
      if crate::markdown::markdown_block_selection(Some(params)) == Ok(None) {
        return None;
      }
      Some(Ok(Definition {
        id: block.id,
        page_id: block
          .props
          .get("pageId")
          .and_then(Value::as_str)
          .unwrap_or_default()
          .into(),
        workspace_id: block
          .props
          .get("workspaceId")
          .map(|value| value.as_str().unwrap_or_default().to_string()),
        params: params.clone(),
      }))
    })
    .collect()
}

/// Strip document scaffolding only after the canonical range selector ran.
pub fn body(snapshot: &[u8]) -> Result<Vec<PortableSnapshotBlock>, String> {
  let blocks = capture(snapshot)?;
  let map = blocks
    .iter()
    .map(|block| (block.id.as_str(), block))
    .collect::<std::collections::BTreeMap<_, _>>();
  let root = blocks
    .iter()
    .find(|block| block.flavour == "myoxus:page")
    .ok_or("missing embed root")?;
  fn append(
    id: &str,
    map: &std::collections::BTreeMap<&str, &PortableSnapshotBlock>,
    output: &mut Vec<PortableSnapshotBlock>,
  ) {
    let block = map[id];
    if matches!(block.flavour.as_str(), "myoxus:page" | "myoxus:note") {
      for child in &block.children {
        append(child, map, output);
      }
    } else {
      output.push(block.clone());
      for child in &block.children {
        append(child, map, output);
      }
    }
  }
  let mut output = Vec::new();
  append(&root.id, &map, &mut output);
  Ok(output)
}

/// An unavailable body remains the native unsupported block, so downstream
/// renderers emit their existing diagnosed placeholder. Never widen a selection.
pub fn project(
  snapshot: &[u8],
  outputs: &[(Definition, Option<Vec<PortableSnapshotBlock>>)],
) -> Result<Vec<u8>, String> {
  project_all(snapshot, outputs, &[])
}

/// Project both selected synced-document embeds and authorized static Calc Table
/// projections in one snapshot pass. Unauthorized Calc Tables retain their
/// opaque flavour with source props stripped so downstream renderers emit a
/// neutral placeholder without leaking workbook keys or anchors.
pub fn project_all(
  snapshot: &[u8],
  outputs: &[(Definition, Option<Vec<PortableSnapshotBlock>>)],
  calc_outputs: &[(CalcTableDefinition, Option<Vec<PortableSnapshotBlock>>)],
) -> Result<Vec<u8>, String> {
  if outputs.is_empty() && calc_outputs.is_empty() {
    return Ok(snapshot.to_vec());
  }
  if inspect(snapshot)?
    != outputs
      .iter()
      .map(|(definition, _)| definition.clone())
      .collect::<Vec<_>>()
  {
    return Err("embed output does not match source".into());
  }
  if inspect_calc_tables(snapshot)
    != calc_outputs
      .iter()
      .map(|(definition, _)| definition.clone())
      .collect::<Vec<_>>()
  {
    return Err("calc table output does not match source".into());
  }
  let mut blocks = capture(snapshot)?;
  fn splice_blocks(
    blocks: &mut Vec<PortableSnapshotBlock>,
    target_id: &str,
    prefix: &str,
    body: &[PortableSnapshotBlock],
  ) -> Result<(), String> {
    let mut names = std::collections::BTreeMap::new();
    for block in body {
      let mut id = format!("{target_id}:{prefix}:{}", block.id);
      while blocks.iter().any(|block| block.id == id) || names.values().any(|value| value == &id) {
        id.push('_');
      }
      names.insert(block.id.clone(), id);
    }
    let children = body
      .iter()
      .flat_map(|block| &block.children)
      .collect::<std::collections::BTreeSet<_>>();
    let roots = body
      .iter()
      .filter(|block| !children.contains(&block.id))
      .map(|block| names[&block.id].clone())
      .collect::<Vec<_>>();
    for block in blocks.iter_mut() {
      if let Some(index) = block.children.iter().position(|id| id == target_id) {
        block.children.splice(index..index + 1, roots.clone());
      }
    }
    blocks.retain(|block| block.id != target_id);
    for block in body {
      let mut block = block.clone();
      block.id = names[&block.id].clone();
      block.children = block
        .children
        .iter()
        .map(|id| names.get(id).cloned().ok_or("missing embedded child"))
        .collect::<Result<_, _>>()?;
      blocks.push(block);
    }
    Ok(())
  }
  for (definition, body) in outputs {
    let Some(body) = body else {
      continue;
    };
    splice_blocks(&mut blocks, &definition.id, "embed", body)?;
  }
  for (definition, body) in calc_outputs {
    if let Some(body) = body {
      splice_blocks(&mut blocks, &definition.id, "calc", body)?;
    } else if let Some(block) = blocks.iter_mut().find(|block| block.id == definition.id) {
      // Strip workbookId/anchorId from unavailable placeholders so projected
      // output never carries source document keys or live endpoints.
      block.props.clear();
    }
  }
  crate::snapshot_blocks_to_yjs(&blocks)
}
