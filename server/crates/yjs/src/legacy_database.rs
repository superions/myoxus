// SPDX-License-Identifier: AGPL-3.0-or-later
//! Legacy database block extraction, database-row reference detection, and Yjs JSON/property readers.

use std::collections::{HashMap, HashSet};

use tracing::{instrument, warn};
use uuid::Uuid;
use yrs::updates::decoder::Decode;
use yrs::{Any, Array, Doc, GetString, Map, ReadTxn, StateVector, Transact, Update};

use super::references::{NativeReferencePosition, NativeReferenceRewriteResult, resolve_flavour};

/// Native Database properties have the same scoped/flat/nested reader contract.
/// Undefined optional schema defaults are absent; null or malformed values are
/// present and must not expose cached table contents.
pub(crate) fn has_database_reference_property<T: ReadTxn>(block: &yrs::MapRef, txn: &T, key: &str) -> bool {
  let scoped = format!("prop:{key}");
  let dotted = format!("{key}.");
  let scoped_dotted = format!("{scoped}.");
  // Portable snapshots flatten object properties; their descendants still mark
  // a private reference, even when the marker is malformed or incomplete.
  let matches_property = |candidate: &str| candidate == key || candidate.starts_with(&dotted);
  block.iter(txn).any(|(candidate, value)| {
    (matches_property(candidate) || candidate == scoped || candidate.starts_with(&scoped_dotted))
      && !matches!(value, yrs::Out::Any(Any::Undefined))
  }) || match block.get(txn, "props") {
    Some(yrs::Out::YMap(props)) => props
      .iter(txn)
      .any(|(candidate, value)| matches_property(candidate) && !matches!(value, yrs::Out::Any(Any::Undefined))),
    Some(yrs::Out::Any(Any::Map(props))) => props
      .iter()
      .any(|(candidate, value)| matches_property(candidate) && !matches!(value, Any::Undefined)),
    _ => false,
  }
}

/// Presence, including malformed data, prevents fallthrough to legacy table payloads.
pub fn has_database_row_reference<T: ReadTxn>(block: &yrs::MapRef, txn: &T) -> bool {
  has_database_reference_property(block, txn, "serverRowId")
}

/// Compact references and authoring slots are opaque even if malformed. A
/// missing Row identity must never turn their cached children into public data.
pub fn has_opaque_database_reference<T: ReadTxn>(block: &yrs::MapRef, txn: &T) -> bool {
  has_database_row_reference(block, txn)
    || has_database_reference_property(block, txn, "serverReferencePresentation")
    || has_database_reference_property(block, txn, "templateReference")
}

/// Exclude opaque descendants before rich-text/footer materialization, including
/// the rootless renderer fallback.
pub fn opaque_database_reference_descendants<T: ReadTxn>(blocks: &yrs::MapRef, txn: &T) -> HashSet<String> {
  let mut pending = blocks
    .iter(txn)
    .flat_map(|(_, value)| match value {
      yrs::Out::YMap(block)
        if resolve_flavour(&block_string(&block, txn, "flavour").unwrap_or_default()) == "myoxus:database"
          && has_opaque_database_reference(&block, txn) =>
      {
        block_children(&block, txn)
      }
      _ => Vec::new(),
    })
    .collect::<Vec<_>>();
  let mut hidden = HashSet::new();
  while let Some(id) = pending.pop() {
    if !hidden.insert(id.clone()) {
      continue;
    }
    if let Some(yrs::Out::YMap(block)) = blocks.get(txn, &id) {
      pending.extend(block_children(&block, txn));
    }
  }
  hidden
}

/// A Row is addressed by the complete scoped tuple, never a View or bare Row ID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatabaseRowReference {
  pub workspace_id: Uuid,
  pub database_id: Uuid,
  pub row_id: Uuid,
}

/// Rewrite only complete tuples admitted by the caller's actual publication mapping.
/// Missing/malformed/foreign references and prose keep their original values.
#[instrument(skip_all)]
pub fn rewrite_database_row_references(
  update: &[u8],
  mappings: &[(DatabaseRowReference, DatabaseRowReference)],
  client_id: u64,
) -> Result<NativeReferenceRewriteResult, String> {
  if mappings.is_empty() {
    return Ok(NativeReferenceRewriteResult {
      full_state: update.to_vec(),
      incremental_update: Vec::new(),
    });
  }
  let doc = Doc::with_client_id(client_id);
  let blocks = doc.get_or_insert_map("blocks");
  {
    let mut txn = doc.transact_mut();
    txn
      .apply_update(Update::decode_v1(update).map_err(|_| "Row reference decode failed")?)
      .map_err(|_| "Row reference apply failed")?;
  }
  let before = doc.transact().state_vector();
  let mut txn = doc.transact_mut();
  let mut changed = false;
  let database_blocks = blocks
    .iter(&txn)
    .filter_map(|(_, value)| match value {
      yrs::Out::YMap(block) => Some(block),
      _ => None,
    })
    .collect::<Vec<_>>();
  for block in database_blocks {
    if resolve_flavour(&block_string(&block, &txn, "flavour").unwrap_or_default()) != "myoxus:database" {
      continue;
    }
    if block_prop_json(&block, &txn, "serverViewId").is_some_and(|value| !value.is_null()) {
      continue;
    }
    let parse = |key| block_prop_string(&block, &txn, key).and_then(|id| Uuid::parse_str(&id).ok());
    let (Some(workspace_id), Some(database_id), Some(row_id)) = (
      parse("serverWorkspaceId"),
      parse("serverDatabaseId"),
      parse("serverRowId"),
    ) else {
      continue;
    };
    let current = DatabaseRowReference {
      workspace_id,
      database_id,
      row_id,
    };
    let Some((_, target)) = mappings.iter().find(|(source, _)| source == &current) else {
      continue;
    };
    if &current == target {
      continue;
    }
    if before.contains_client(&yrs::ClientID::new(client_id)) {
      return Err("Row reference writer collides with source".into());
    }
    changed = true;
    for (key, value) in [
      ("serverWorkspaceId", target.workspace_id),
      ("serverDatabaseId", target.database_id),
      ("serverRowId", target.row_id),
    ] {
      let prefixed = format!("prop:{key}");
      if block.get(&txn, &prefixed).is_some() {
        block.insert(&mut txn, prefixed, value.to_string());
      } else if block.get(&txn, key).is_some() {
        block.insert(&mut txn, key, value.to_string());
      } else if let Some(yrs::Out::YMap(props)) = block.get(&txn, "props") {
        props.insert(&mut txn, key, value.to_string());
      } else {
        return Err("Row reference property disappeared".into());
      }
    }
  }
  // An encoded empty Yjs diff can still carry a historical delete set. Return
  // the caller's actual no-change signal without manufacturing a stream write.
  if !changed {
    return Ok(NativeReferenceRewriteResult {
      full_state: update.to_vec(),
      incremental_update: Vec::new(),
    });
  }
  Ok(NativeReferenceRewriteResult {
    full_state: txn.encode_state_as_update_v1(&StateVector::default()),
    incremental_update: txn.encode_state_as_update_v1(&before),
  })
}

/// One row owned by an editor-local Database block before server migration.
#[derive(Debug, Clone, PartialEq)]
pub struct LegacyDatabaseRow {
  pub source_id: String,
  pub title: String,
}

/// Neutral legacy Database payload extracted from a persisted Yjs document.
///
/// The extractor intentionally does not understand Myoxus Database domain
/// rules. The application migration planner validates and maps these source
/// values, while this type preserves enough structure to distinguish a full
/// editor-local payload from an already reference-only block.
#[derive(Debug, Clone, PartialEq)]
pub struct LegacyDatabaseBlock {
  pub block_id: String,
  pub source_database_id: Option<String>,
  pub title: String,
  pub columns: serde_json::Value,
  pub views: serde_json::Value,
  pub cells: serde_json::Value,
  pub rows: Vec<LegacyDatabaseRow>,
  pub server_database_id: Option<String>,
  pub server_view_id: Option<String>,
}

/// One blob-backed source reference retained by a portable Yjs block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortableAssetReference {
  pub block_id: String,
  pub source_key: String,
  pub raw_source_key: String,
  pub workspace_id: Option<String>,
  pub position: NativeReferencePosition,
}

/// Target reference for one validated editor-local Database block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyDatabaseReferenceRewrite {
  pub block_id: String,
  pub server_database_id: Uuid,
  pub server_view_id: Option<Uuid>,
}

/// Both persistence forms produced by a Database reference rewrite.
/// Existing documents append `incremental_update`; newly imported documents
/// persist only `full_state` and therefore never expose the legacy payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyDatabaseRewriteResult {
  pub incremental_update: Vec<u8>,
  pub full_state: Vec<u8>,
  pub rewritten_block_count: usize,
}

impl LegacyDatabaseBlock {
  pub fn is_reference_only(&self) -> bool {
    self.server_database_id.as_ref().is_some_and(|id| !id.trim().is_empty())
      && self.columns.as_array().is_some_and(Vec::is_empty)
      && self.views.as_array().is_some_and(Vec::is_empty)
      && self.cells.as_object().is_some_and(serde_json::Map::is_empty)
      && self.rows.is_empty()
  }
}

pub(crate) fn yjs_any_to_json(value: &Any) -> serde_json::Value {
  match value {
    Any::Null | Any::Undefined => serde_json::Value::Null,
    Any::Bool(value) => serde_json::Value::Bool(*value),
    Any::Number(value) => value
      .as_f64()
      .and_then(serde_json::Number::from_f64)
      .or_else(|| value.as_i64().map(Into::into))
      .map(serde_json::Value::Number)
      .unwrap_or(serde_json::Value::Null),
    Any::BigInt(value) => serde_json::Value::Number(serde_json::Number::from(*value)),
    Any::String(value) => serde_json::Value::String(value.to_string()),
    Any::Array(values) => serde_json::Value::Array(values.iter().map(yjs_any_to_json).collect()),
    Any::Map(map) => {
      let mut out = serde_json::Map::new();
      for (key, value) in map.iter() {
        out.insert(key.to_string(), yjs_any_to_json(value));
      }
      serde_json::Value::Object(out)
    }
    _ => serde_json::Value::Null,
  }
}

pub(crate) fn yjs_out_to_json<T: ReadTxn>(value: yrs::Out, txn: &T) -> serde_json::Value {
  match value {
    yrs::Out::Any(value) => yjs_any_to_json(&value),
    yrs::Out::YArray(array) => {
      serde_json::Value::Array(array.iter(txn).map(|value| yjs_out_to_json(value, txn)).collect())
    }
    yrs::Out::YMap(map) => {
      let mut output = serde_json::Map::new();
      for (key, value) in map.iter(txn) {
        output.insert(key.to_string(), yjs_out_to_json(value, txn));
      }
      serde_json::Value::Object(output)
    }
    yrs::Out::YText(text) => serde_json::Value::String(text.get_string(txn)),
    _ => serde_json::Value::Null,
  }
}

pub(crate) fn yjs_any_to_string(value: &Any) -> Option<String> {
  match value {
    Any::String(value) => Some(value.to_string()),
    Any::Number(value) => Some(value.to_string()),
    Any::BigInt(value) => Some(value.to_string()),
    _ => None,
  }
}

pub(crate) fn block_string<T: ReadTxn>(block_map: &yrs::MapRef, txn: &T, key: &str) -> Option<String> {
  let prefixed = format!("sys:{key}");
  block_map
    .get(txn, &prefixed)
    .or_else(|| block_map.get(txn, key))
    .and_then(|value| match value {
      yrs::Out::Any(Any::String(value)) => Some(value.to_string()),
      _ => None,
    })
}

pub(crate) fn block_prop_string<T: ReadTxn>(block_map: &yrs::MapRef, txn: &T, key: &str) -> Option<String> {
  let prefixed = format!("prop:{key}");
  if let Some(value) = block_map.get(txn, &prefixed).or_else(|| block_map.get(txn, key)) {
    match value {
      yrs::Out::Any(Any::String(value)) => return Some(value.to_string()),
      yrs::Out::Any(Any::Number(value)) => return Some(value.to_string()),
      yrs::Out::Any(Any::BigInt(value)) => return Some(value.to_string()),
      yrs::Out::YText(text) => return Some(text.get_string(txn)),
      _ => {}
    }
  }
  block_map.get(txn, "props").and_then(|value| match value {
    yrs::Out::YMap(props) => props.get(txn, key).and_then(|value| match value {
      yrs::Out::Any(Any::String(value)) => Some(value.to_string()),
      yrs::Out::Any(Any::Number(value)) => Some(value.to_string()),
      yrs::Out::Any(Any::BigInt(value)) => Some(value.to_string()),
      yrs::Out::YText(text) => Some(text.get_string(txn)),
      _ => None,
    }),
    _ => None,
  })
}

pub(crate) fn insert_json_path(
  target: &mut serde_json::Map<String, serde_json::Value>,
  path: &[&str],
  value: serde_json::Value,
) {
  let Some((head, tail)) = path.split_first() else {
    return;
  };
  if tail.is_empty() {
    target.insert((*head).to_string(), value);
    return;
  }
  let child = target
    .entry((*head).to_string())
    .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
  if !child.is_object() {
    *child = serde_json::Value::Object(serde_json::Map::new());
  }
  insert_json_path(
    child
      .as_object_mut()
      .expect("JSON path child was initialized as an object"),
    tail,
    value,
  );
}

pub(crate) fn collect_flat_block_prop<T: ReadTxn>(
  map: &yrs::MapRef,
  txn: &T,
  prefix: &str,
  output: &mut serde_json::Map<String, serde_json::Value>,
) {
  for (stored_key, value) in map.iter(txn) {
    let Some(path) = stored_key.strip_prefix(prefix) else {
      continue;
    };
    let segments = path
      .split('.')
      .filter(|segment| !segment.is_empty())
      .collect::<Vec<_>>();
    if !segments.is_empty() {
      insert_json_path(output, &segments, yjs_out_to_json(value, txn));
    }
  }
}

pub(crate) fn block_prop_json<T: ReadTxn>(block_map: &yrs::MapRef, txn: &T, key: &str) -> Option<serde_json::Value> {
  let prefixed = format!("prop:{key}");
  if let Some(value) = block_map.get(txn, &prefixed).or_else(|| block_map.get(txn, key)) {
    return Some(yjs_out_to_json(value, txn));
  }
  let mut flattened = serde_json::Map::new();
  collect_flat_block_prop(block_map, txn, &format!("{prefixed}."), &mut flattened);
  collect_flat_block_prop(block_map, txn, &format!("{key}."), &mut flattened);
  if let Some(yrs::Out::YMap(props)) = block_map.get(txn, "props") {
    if let Some(value) = props.get(txn, key) {
      return Some(yjs_out_to_json(value, txn));
    }
    collect_flat_block_prop(&props, txn, &format!("{key}."), &mut flattened);
  }
  (!flattened.is_empty()).then_some(serde_json::Value::Object(flattened))
}

pub(crate) fn block_children<T: ReadTxn>(block_map: &yrs::MapRef, txn: &T) -> Vec<String> {
  block_map
    .get(txn, "sys:children")
    .or_else(|| block_map.get(txn, "children"))
    .and_then(|value| match value {
      yrs::Out::YArray(array) => Some(
        array
          .iter(txn)
          .filter_map(|item| match item {
            yrs::Out::Any(Any::String(value)) => Some(value.to_string()),
            _ => None,
          })
          .collect(),
      ),
      yrs::Out::Any(Any::Array(array)) => Some(array.iter().filter_map(yjs_any_to_string).collect()),
      _ => None,
    })
    .unwrap_or_default()
}

/// Extract every canonical or aliased editor-local Database block from a Yjs
/// v1 document. `affine:database` is resolved through [`resolve_flavour`], so
/// callers never implement a second alias branch.
#[instrument(skip(update))]
pub fn extract_legacy_database_blocks(update: &[u8]) -> Result<Vec<LegacyDatabaseBlock>, String> {
  if update.is_empty() {
    return Ok(Vec::new());
  }
  let doc = Doc::new();
  let blocks = doc.get_or_insert_map("blocks");
  {
    let mut txn = doc.transact_mut();
    let update = Update::decode_v1(update).map_err(|error| format!("legacy Database decode failed: {error}"))?;
    txn
      .apply_update(update)
      .map_err(|error| format!("legacy Database apply failed: {error}"))?;
  }
  let txn = doc.transact();
  let block_maps = blocks
    .iter(&txn)
    .filter_map(|(id, value)| match value {
      yrs::Out::YMap(map) => Some((id.to_string(), map)),
      _ => None,
    })
    .collect::<HashMap<_, _>>();
  let mut databases = Vec::new();
  for (block_id, block) in &block_maps {
    let raw_flavour = block_string(block, &txn, "flavour").unwrap_or_default();
    if resolve_flavour(&raw_flavour) != "myoxus:database" {
      continue;
    }
    if has_opaque_database_reference(block, &txn) {
      continue;
    }
    let rows = block_children(block, &txn)
      .into_iter()
      .map(|source_id| {
        let title = block_maps
          .get(&source_id)
          .and_then(|row| block_prop_string(row, &txn, "text").or_else(|| block_prop_string(row, &txn, "title")))
          .unwrap_or_default();
        LegacyDatabaseRow { source_id, title }
      })
      .collect();
    databases.push(LegacyDatabaseBlock {
      source_database_id: block_prop_string(block, &txn, "databaseId"),
      title: block_prop_string(block, &txn, "title").unwrap_or_default(),
      columns: block_prop_json(block, &txn, "columns").unwrap_or_else(|| serde_json::json!([])),
      views: block_prop_json(block, &txn, "views").unwrap_or_else(|| serde_json::json!([])),
      cells: block_prop_json(block, &txn, "cells").unwrap_or_else(|| serde_json::json!({})),
      rows,
      server_database_id: block_prop_string(block, &txn, "serverDatabaseId"),
      server_view_id: block_prop_string(block, &txn, "serverViewId"),
      block_id: block_id.clone(),
    });
  }
  databases.sort_by(|left, right| left.block_id.cmp(&right.block_id));
  Ok(databases)
}

/// Replace validated editor-local Database blocks with reference-only props.
///
/// The function is intentionally structural: it removes every legacy schema,
/// view, cell and row source from all supported historical property layouts,
/// removes the Database-owned row blocks, and emits a Yjs delta against the
/// supplied state. Callers never construct or persist replacement snapshots.
#[instrument(skip(update, rewrites))]
pub fn rewrite_legacy_database_references(
  update: &[u8],
  rewrites: &[LegacyDatabaseReferenceRewrite],
) -> Result<LegacyDatabaseRewriteResult, String> {
  if rewrites.is_empty() {
    return Ok(LegacyDatabaseRewriteResult {
      incremental_update: vec![0, 0],
      full_state: update.to_vec(),
      rewritten_block_count: 0,
    });
  }
  let doc = Doc::new();
  let blocks = doc.get_or_insert_map("blocks");
  {
    let mut txn = doc.transact_mut();
    let update =
      Update::decode_v1(update).map_err(|error| format!("legacy Database rewrite decode failed: {error}"))?;
    txn
      .apply_update(update)
      .map_err(|error| format!("legacy Database rewrite apply failed: {error}"))?;
  }
  let state_before = doc.transact().state_vector();
  let mut rewritten_block_count = 0;
  {
    let mut txn = doc.transact_mut();
    for rewrite in rewrites {
      let block = blocks
        .get(&txn, &rewrite.block_id)
        .and_then(|value| match value {
          yrs::Out::YMap(block) => Some(block),
          _ => None,
        })
        .ok_or_else(|| format!("legacy Database rewrite block '{}' is missing", rewrite.block_id))?;
      let raw_flavour = block_string(&block, &txn, "flavour").unwrap_or_default();
      if resolve_flavour(&raw_flavour) != "myoxus:database" {
        return Err(format!(
          "legacy Database rewrite block '{}' has the wrong flavour",
          rewrite.block_id
        ));
      }
      let row_ids = block_children(&block, &txn);
      for key in [
        "databaseId",
        "title",
        "columns",
        "views",
        "cells",
        "prop:databaseId",
        "prop:title",
        "prop:columns",
        "prop:views",
        "prop:cells",
      ] {
        block.remove(&mut txn, key);
      }
      let flattened_payload_keys = block
        .iter(&txn)
        .map(|(key, _)| key.to_string())
        .filter(|key| {
          ["databaseId", "title", "columns", "views", "cells"]
            .iter()
            .any(|property| key.starts_with(&format!("{property}.")) || key.starts_with(&format!("prop:{property}.")))
        })
        .collect::<Vec<_>>();
      for key in flattened_payload_keys {
        block.remove(&mut txn, &key);
      }
      if let Some(yrs::Out::YMap(props)) = block.get(&txn, "props") {
        for key in ["databaseId", "title", "columns", "views", "cells"] {
          props.remove(&mut txn, key);
        }
        let flattened_payload_keys = props
          .iter(&txn)
          .map(|(key, _)| key.to_string())
          .filter(|key| {
            ["databaseId", "title", "columns", "views", "cells"]
              .iter()
              .any(|property| key.starts_with(&format!("{property}.")))
          })
          .collect::<Vec<_>>();
        for key in flattened_payload_keys {
          props.remove(&mut txn, &key);
        }
        props.insert(&mut txn, "serverDatabaseId", rewrite.server_database_id.to_string());
        if let Some(view_id) = rewrite.server_view_id {
          props.insert(&mut txn, "serverViewId", view_id.to_string());
        } else {
          props.remove(&mut txn, "serverViewId");
        }
      } else {
        block.insert(
          &mut txn,
          "prop:serverDatabaseId",
          rewrite.server_database_id.to_string(),
        );
        if let Some(view_id) = rewrite.server_view_id {
          block.insert(&mut txn, "prop:serverViewId", view_id.to_string());
        } else {
          block.remove(&mut txn, "prop:serverViewId");
        }
      }
      block.remove(&mut txn, "sys:children");
      block.insert(&mut txn, "sys:children", yrs::ArrayPrelim::default());
      block.remove(&mut txn, "children");
      for row_id in row_ids {
        blocks.remove(&mut txn, row_id.as_str());
      }
      rewritten_block_count += 1;
    }
  }
  let txn = doc.transact();
  let incremental_update = txn.encode_state_as_update_v1(&state_before);
  let full_state = txn.encode_state_as_update_v1(&StateVector::default());
  drop(txn);

  let remaining = extract_legacy_database_blocks(&full_state)?;
  if remaining.iter().any(|block| !block.is_reference_only()) {
    return Err("legacy Database rewrite retained editor-local payload".to_string());
  }
  Ok(LegacyDatabaseRewriteResult {
    incremental_update,
    full_state,
    rewritten_block_count,
  })
}
