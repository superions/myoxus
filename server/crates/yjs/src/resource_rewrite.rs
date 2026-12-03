// SPDX-License-Identifier: AGPL-3.0-or-later
//! Snapshot resource URI rewriting, collection extraction, and imported attachment appending.

use std::collections::{HashMap, HashSet};

use uuid::Uuid;
use yrs::types::text::YChange;
use yrs::updates::decoder::Decode;
use yrs::{Any, Array, Doc, Map, ReadTxn, StateVector, Text, Transact, Update};

use super::builder::create_yjs_block;
use super::legacy_database::{block_string, yjs_any_to_json, yjs_out_to_json};

pub(crate) const SNAPSHOT_DOCUMENT_URI_PREFIX: &str = "myoxus-snapshot-document:";
pub(crate) const SNAPSHOT_ASSET_URI_PREFIX: &str = "myoxus-snapshot-asset:";

pub(crate) fn rewrite_snapshot_any(value: &mut Any, replacements: &HashMap<String, String>) -> Result<bool, String> {
  match value {
    Any::String(current) => {
      if let Some(replacement) = replacements.get(current.as_ref()) {
        *current = replacement.clone().into();
        return Ok(true);
      }
      if current.starts_with(SNAPSHOT_DOCUMENT_URI_PREFIX) || current.starts_with(SNAPSHOT_ASSET_URI_PREFIX) {
        return Err(format!("unresolved reserved snapshot URI '{current}'"));
      }
      Ok(false)
    }
    Any::Array(values) => {
      let mut rewritten = values.to_vec();
      let mut changed = false;
      for value in &mut rewritten {
        changed |= rewrite_snapshot_any(value, replacements)?;
      }
      if changed {
        *values = rewritten.into();
      }
      Ok(changed)
    }
    Any::Map(values) => {
      let mut rewritten = values.as_ref().clone();
      let mut changed = false;
      for value in rewritten.values_mut() {
        changed |= rewrite_snapshot_any(value, replacements)?;
      }
      if changed {
        *values = rewritten.into();
      }
      Ok(changed)
    }
    _ => Ok(false),
  }
}

pub(crate) fn collect_any_strings(value: &Any, values: &mut HashSet<String>) {
  match value {
    Any::String(value) => {
      values.insert(value.to_string());
    }
    Any::Array(items) => {
      for item in items.iter() {
        collect_any_strings(item, values);
      }
    }
    Any::Map(items) => {
      for item in items.values() {
        collect_any_strings(item, values);
      }
    }
    _ => {}
  }
}

/// Collect string-valued resource candidates from block properties and YText
/// attributes without exposing document text. Callers intersect this set with
/// known document/blob identities before creating portable manifests.
pub fn collect_yjs_resource_values(update: &[u8]) -> Result<HashSet<String>, String> {
  let doc = Doc::new();
  let blocks = doc.get_or_insert_map("blocks");
  {
    let mut txn = doc.transact_mut();
    let update = Update::decode_v1(update).map_err(|error| format!("resource inventory decode failed: {error}"))?;
    txn
      .apply_update(update)
      .map_err(|error| format!("resource inventory apply failed: {error}"))?;
  }
  let txn = doc.transact();
  let mut resources = HashSet::new();
  for (_, block) in blocks.iter(&txn) {
    let yrs::Out::YMap(block) = block else {
      continue;
    };
    for (key, value) in block.iter(&txn) {
      match value {
        yrs::Out::Any(value) => collect_any_strings(&value, &mut resources),
        yrs::Out::YMap(props) if key == "props" => {
          for (_, value) in props.iter(&txn) {
            if let yrs::Out::Any(value) = value {
              collect_any_strings(&value, &mut resources);
            }
          }
        }
        yrs::Out::YText(text) => {
          for chunk in text.diff(&txn, YChange::identity) {
            if let Some(attrs) = chunk.attributes {
              for value in attrs.values() {
                collect_any_strings(value, &mut resources);
              }
            }
          }
        }
        _ => {}
      }
    }
  }
  Ok(resources)
}

/// Read the canonical workspace Collections from the root Yjs document.
///
/// Collections remain stored under `setting.collections`; server-side
/// Organizer links and transfer shortcut projections use this decoder rather
/// than introducing a second Collection store. Malformed entries and duplicate identities fail closed
/// because silently omitting either would lose rules or allow-list members.
pub fn extract_workspace_collections(update: &[u8]) -> Result<Vec<serde_json::Value>, String> {
  let doc = Doc::new();
  let setting = doc.get_or_insert_map("setting");
  {
    let mut txn = doc.transact_mut();
    let update = Update::decode_v1(update).map_err(|error| format!("workspace collection decode failed: {error}"))?;
    txn
      .apply_update(update)
      .map_err(|error| format!("workspace collection apply failed: {error}"))?;
  }
  let txn = doc.transact();
  let Some(collections) = setting.get(&txn, "collections") else {
    return Ok(Vec::new());
  };
  let values = match collections {
    yrs::Out::YArray(collections) => collections
      .iter(&txn)
      .map(|value| yjs_out_to_json(value, &txn))
      .collect::<Vec<_>>(),
    yrs::Out::Any(Any::Array(collections)) => collections.iter().map(yjs_any_to_json).collect(),
    _ => return Err("workspace collections must be a Yjs array".to_string()),
  };
  let mut seen = HashSet::with_capacity(values.len());
  for value in &values {
    let id = value
      .get("id")
      .and_then(serde_json::Value::as_str)
      .filter(|id| !id.trim().is_empty())
      .ok_or_else(|| "workspace collection identity is invalid".to_string())?;
    if !seen.insert(id.to_string()) {
      return Err("workspace collection identities are not unique".to_string());
    }
  }
  Ok(values)
}

/// Rewrite reserved portable snapshot URIs inside a Virgultum Yjs document.
///
/// The caller provides exact URI-to-live-value mappings. Block properties and
/// formatted text attributes are rewritten without converting through a lossy
/// text format. Any reserved URI not present in the mapping fails the whole
/// operation so portable identifiers can never leak into persisted documents.
pub fn rewrite_snapshot_resource_uris(
  update: &[u8],
  replacements: &HashMap<String, String>,
) -> Result<Vec<u8>, String> {
  rewrite_resource_values(update, replacements, None)
}

/// Rewrite mapped resource values with a deterministic local Yjs client ID.
///
/// Operation replays must produce byte-identical staged snapshots. The caller
/// therefore supplies a stable client ID derived from durable operation and
/// target identities. A collision with an existing source client fails closed
/// instead of corrupting the CRDT struct clock space.
pub fn rewrite_resource_values_deterministic(
  update: &[u8],
  replacements: &HashMap<String, String>,
  client_id: u64,
) -> Result<Vec<u8>, String> {
  rewrite_resource_values(update, replacements, Some(client_id))
}

/// One imported file reference appended to the canonical note as an attachment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedAttachment {
  pub source_id: String,
  pub name: String,
  pub mime: String,
  pub size: i64,
}

/// Append server-authorized file embeds to an already prepared document.
///
/// Markdown owns text conversion, while vault adapters use this narrow bridge
/// for file embeds that have no Markdown block representation. Source IDs are
/// intentionally left portable so the existing resource rewrite can bind them
/// to uploaded workspace blobs in the same apply transaction.
pub fn append_imported_attachments(update: &[u8], attachments: &[ImportedAttachment]) -> Result<Vec<u8>, String> {
  if attachments.is_empty() {
    return Ok(update.to_vec());
  }
  let doc = Doc::new();
  let blocks = doc.get_or_insert_map("blocks");
  {
    let mut txn = doc.transact_mut();
    let update = Update::decode_v1(update).map_err(|error| format!("attachment import decode failed: {error}"))?;
    txn
      .apply_update(update)
      .map_err(|error| format!("attachment import apply failed: {error}"))?;
  }
  let note_children = {
    let txn = doc.transact();
    let mut notes = blocks.iter(&txn).filter_map(|(_, value)| {
      let yrs::Out::YMap(block) = value else { return None };
      (block_string(&block, &txn, "flavour").as_deref() == Some("myoxus:note"))
        .then(|| block.get(&txn, "sys:children"))
        .flatten()
        .and_then(|value| match value {
          yrs::Out::YArray(children) => Some(children),
          _ => None,
        })
    });
    let note = notes
      .next()
      .ok_or_else(|| "attachment import requires one canonical note".to_string())?;
    if notes.next().is_some() {
      return Err("attachment import found multiple canonical notes".to_string());
    }
    note
  };
  {
    let mut txn = doc.transact_mut();
    for attachment in attachments {
      let id = format!("import-attachment-{}", Uuid::new_v4().simple());
      let (block, _) = create_yjs_block(&blocks, &mut txn, &id, "myoxus:attachment");
      block.insert(&mut txn, "prop:sourceId", attachment.source_id.as_str());
      block.insert(&mut txn, "prop:name", attachment.name.as_str());
      block.insert(&mut txn, "prop:type", attachment.mime.as_str());
      block.insert(&mut txn, "prop:size", Any::BigInt(attachment.size));
      block.insert(&mut txn, "prop:embed", false);
      note_children.push_back(&mut txn, id.as_str());
    }
  }
  Ok(doc.transact().encode_state_as_update_v1(&StateVector::default()))
}

pub(crate) fn rewrite_resource_values(
  update: &[u8],
  replacements: &HashMap<String, String>,
  client_id: Option<u64>,
) -> Result<Vec<u8>, String> {
  let doc = client_id.map(Doc::with_client_id).unwrap_or_default();
  let blocks = doc.get_or_insert_map("blocks");
  {
    let mut txn = doc.transact_mut();
    let update = Update::decode_v1(update).map_err(|error| format!("snapshot URI decode failed: {error}"))?;
    txn
      .apply_update(update)
      .map_err(|error| format!("snapshot URI apply failed: {error}"))?;
  }
  if let Some(client_id) = client_id
    && doc
      .transact()
      .state_vector()
      .contains_client(&yrs::ClientID::new(client_id))
  {
    return Err("resource rewrite client identifier collides with source state".to_string());
  }

  let block_maps = {
    let txn = doc.transact();
    blocks
      .iter(&txn)
      .filter_map(|(_, value)| match value {
        yrs::Out::YMap(map) => Some(map),
        _ => None,
      })
      .collect::<Vec<_>>()
  };
  let mut txn = doc.transact_mut();
  let mut text_rewrites = Vec::new();
  for block in block_maps {
    let values = block
      .iter(&txn)
      .map(|(key, value)| (key.to_string(), value))
      .collect::<Vec<_>>();
    for (key, value) in values {
      match value {
        yrs::Out::Any(mut value) => {
          if !rewrite_snapshot_any(&mut value, replacements)? {
            continue;
          }
          block.insert(&mut txn, key, value);
        }
        yrs::Out::YMap(props) if key == "props" => {
          let values = props
            .iter(&txn)
            .map(|(key, value)| (key.to_string(), value))
            .collect::<Vec<_>>();
          for (prop_key, value) in values {
            if let yrs::Out::Any(mut value) = value
              && rewrite_snapshot_any(&mut value, replacements)?
            {
              props.insert(&mut txn, prop_key, value);
            }
          }
        }
        yrs::Out::YText(text) => {
          let mut chunks = Vec::new();
          let mut changed = false;
          for chunk in text.diff(&txn, YChange::identity) {
            let yrs::Out::Any(Any::String(value)) = chunk.insert else {
              return Err("snapshot URI rewrite does not support embedded YText values".to_string());
            };
            let mut attrs = chunk.attributes.map(|attrs| *attrs).unwrap_or_default();
            for value in attrs.values_mut() {
              changed |= rewrite_snapshot_any(value, replacements)?;
            }
            chunks.push((value.to_string(), attrs));
          }
          if changed {
            text_rewrites.push((text, chunks));
          }
        }
        _ => {}
      }
    }
  }
  for (text, chunks) in text_rewrites {
    let length = text.len(&txn);
    if length > 0 {
      text.remove_range(&mut txn, 0, length);
    }
    for (value, attrs) in chunks {
      let offset = text.len(&txn);
      text.insert_with_attributes(&mut txn, offset, &value, attrs);
    }
  }
  Ok(txn.encode_state_as_update_v1(&StateVector::default()))
}
