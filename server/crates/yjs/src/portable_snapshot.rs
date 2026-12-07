// SPDX-License-Identifier: AGPL-3.0-or-later
//! Portable snapshot block encoding to Yjs v1 and rich-text plain-text extraction.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use yrs::types::Attrs;
use yrs::{Any, Array, Doc, Map, ReadTxn, StateVector, Text, Transact};

use super::native_text_protection;
use super::references::resolve_flavour;

/// Convert the allowlisted snapshot block representation into a normal Yjs v1
/// document before application-owned reference rewrites run.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PortableSnapshotBlock {
  pub id: String,
  pub flavour: String,
  // The Snapshot decoder accepts an absent version, but not an explicit null.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub version: Option<u64>,
  #[serde(default)]
  pub props: serde_json::Map<String, serde_json::Value>,
  #[serde(default)]
  pub children: Vec<String>,
}

pub(crate) const SNAPSHOT_TEXT_MARKERS: [&str; 2] = ["$blocksuite:internal:text$", "$virgultum:internal:text$"];
// Canonical writes use Virgultum; readers retain historical snapshot support.
pub(crate) const NATIVE_BOXED_MARKER: &str = "$virgultum:internal:native$";
pub(crate) const SNAPSHOT_NATIVE_MARKERS: [&str; 2] = ["$blocksuite:internal:native$", "$virgultum:internal:native$"];
pub(crate) const SNAPSHOT_SURFACE_TEXT_MARKERS: [&str; 2] = ["affine:surface:text", "myoxus:surface:text"];
pub(crate) const SNAPSHOT_SURFACE_MAP_MARKERS: [&str; 2] = ["affine:surface:ymap", "myoxus:surface:ymap"];

pub(crate) fn snapshot_marker<'a>(
  value: &'a serde_json::Value,
  markers: &[&str],
) -> Option<&'a serde_json::Map<String, serde_json::Value>> {
  let value = value.as_object()?;
  markers
    .iter()
    .any(|marker| value.get(*marker).and_then(serde_json::Value::as_bool) == Some(true))
    .then_some(value)
}

pub(crate) fn snapshot_text_chunks(value: &serde_json::Value) -> Result<Vec<(String, Attrs)>, String> {
  if let Some(value) = value.as_str() {
    return Ok(vec![(value.to_string(), Attrs::new())]);
  }
  let marker = snapshot_marker(value, &SNAPSHOT_TEXT_MARKERS)
    .or_else(|| snapshot_marker(value, &SNAPSHOT_SURFACE_TEXT_MARKERS))
    .ok_or_else(|| "snapshot rich-text value has an unsupported representation".to_string())?;
  let delta = marker
    .get("delta")
    .and_then(serde_json::Value::as_array)
    .ok_or_else(|| "snapshot rich-text value is missing its delta".to_string())?;
  delta
    .iter()
    .map(|operation| {
      let operation = operation
        .as_object()
        .ok_or_else(|| "snapshot rich-text delta operation must be an object".to_string())?;
      let insert = operation
        .get("insert")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| "snapshot rich-text delta operation must insert text".to_string())?;
      let attributes = operation
        .get("attributes")
        .map(|attributes| {
          attributes
            .as_object()
            .ok_or_else(|| "snapshot rich-text attributes must be an object".to_string())?
            .iter()
            .map(|(key, value)| Ok((key.as_str().into(), json_to_yjs_any(value)?)))
            .collect::<Result<Attrs, String>>()
        })
        .transpose()?
        .unwrap_or_default();
      crate::document_field::FieldRun::decode(insert, &attributes)?;
      Ok((insert.to_string(), attributes))
    })
    .collect()
}

/// Extract display text from a canonical snapshot Text value without losing
/// the formatted delta used by the document materializer.
pub fn snapshot_rich_text_plain_text(value: &serde_json::Value) -> Result<String, String> {
  snapshot_text_chunks(value).map(|chunks| chunks.into_iter().map(|(text, _)| text).collect())
}

pub(crate) fn insert_snapshot_text(
  target: &yrs::MapRef,
  txn: &mut yrs::TransactionMut<'_>,
  key: String,
  value: &serde_json::Value,
) -> Result<(), String> {
  let text = target.insert(txn, key, yrs::TextPrelim::new(""));
  for (value, attributes) in snapshot_text_chunks(value)? {
    // `Doc::new()` uses byte offsets. Computing UTF-16 offsets here corrupts
    // formatted non-ASCII text (and panics in debug builds inside yrs).
    let offset = text.len(txn);
    text.insert_with_attributes(txn, offset, &value, attributes);
  }
  Ok(())
}

pub(crate) fn insert_snapshot_text_into_array(
  target: &yrs::ArrayRef,
  txn: &mut yrs::TransactionMut<'_>,
  value: &serde_json::Value,
) -> Result<(), String> {
  let text = target.push_back(txn, yrs::TextPrelim::new(""));
  for (value, attributes) in snapshot_text_chunks(value)? {
    let offset = text.len(txn);
    text.insert_with_attributes(txn, offset, &value, attributes);
  }
  Ok(())
}

pub(crate) fn insert_snapshot_native(
  target: &yrs::MapRef,
  txn: &mut yrs::TransactionMut<'_>,
  key: String,
  marker: &serde_json::Map<String, serde_json::Value>,
) -> Result<(), String> {
  let boxed = target.insert(txn, key, yrs::MapPrelim::default());
  boxed.insert(txn, "type", NATIVE_BOXED_MARKER);
  boxed.insert(
    txn,
    "value",
    json_to_yjs_any(marker.get("value").unwrap_or(&serde_json::Value::Null))?,
  );
  Ok(())
}

pub(crate) fn insert_snapshot_value(
  target: &yrs::MapRef,
  txn: &mut yrs::TransactionMut<'_>,
  key: String,
  value: &serde_json::Value,
) -> Result<(), String> {
  if snapshot_marker(value, &SNAPSHOT_TEXT_MARKERS).is_some() {
    return insert_snapshot_text(target, txn, key, value);
  }
  if let Some(marker) = snapshot_marker(value, &SNAPSHOT_NATIVE_MARKERS) {
    return insert_snapshot_native(target, txn, key, marker);
  }
  match value {
    serde_json::Value::Array(values) => {
      let array = target.insert(txn, key, yrs::ArrayPrelim::default());
      for value in values {
        push_snapshot_value(&array, txn, value)?;
      }
    }
    serde_json::Value::Object(values) => {
      let map = target.insert(txn, key, yrs::MapPrelim::default());
      for (key, value) in values {
        insert_snapshot_value(&map, txn, key.clone(), value)?;
      }
    }
    _ => {
      target.insert(txn, key, json_to_yjs_any(value)?);
    }
  }
  Ok(())
}

pub(crate) fn insert_snapshot_property(
  target: &yrs::MapRef,
  txn: &mut yrs::TransactionMut<'_>,
  key: String,
  value: &serde_json::Value,
) -> Result<(), String> {
  if snapshot_marker(value, &SNAPSHOT_TEXT_MARKERS).is_some()
    || snapshot_marker(value, &SNAPSHOT_NATIVE_MARKERS).is_some()
  {
    return insert_snapshot_value(target, txn, key, value);
  }
  if let serde_json::Value::Object(values) = value {
    // Virgultum's table model uses a flat Y.Map: nested plain-object
    // properties are stored as `prop:columns.role.width`, not as a Y.Map under
    // `prop:columns`. The latter cannot be loaded by ReactiveFlatYMap. Marker
    // objects remain real Y.Text/Boxed values and arrays remain collaborative.
    for (child_key, child_value) in values {
      insert_snapshot_property(target, txn, format!("{key}.{child_key}"), child_value)?;
    }
    return Ok(());
  }
  insert_snapshot_value(target, txn, key, value)
}

pub(crate) fn push_snapshot_value(
  target: &yrs::ArrayRef,
  txn: &mut yrs::TransactionMut<'_>,
  value: &serde_json::Value,
) -> Result<(), String> {
  if snapshot_marker(value, &SNAPSHOT_TEXT_MARKERS).is_some() {
    return insert_snapshot_text_into_array(target, txn, value);
  }
  if let Some(marker) = snapshot_marker(value, &SNAPSHOT_NATIVE_MARKERS) {
    let boxed = target.push_back(txn, yrs::MapPrelim::default());
    boxed.insert(txn, "type", NATIVE_BOXED_MARKER);
    boxed.insert(
      txn,
      "value",
      json_to_yjs_any(marker.get("value").unwrap_or(&serde_json::Value::Null))?,
    );
    return Ok(());
  }
  match value {
    serde_json::Value::Array(values) => {
      let array = target.push_back(txn, yrs::ArrayPrelim::default());
      for value in values {
        push_snapshot_value(&array, txn, value)?;
      }
    }
    serde_json::Value::Object(values) => {
      let map = target.push_back(txn, yrs::MapPrelim::default());
      for (key, value) in values {
        insert_snapshot_value(&map, txn, key.clone(), value)?;
      }
    }
    _ => {
      target.push_back(txn, json_to_yjs_any(value)?);
    }
  }
  Ok(())
}

pub(crate) fn insert_surface_elements(
  target: &yrs::MapRef,
  txn: &mut yrs::TransactionMut<'_>,
  key: String,
  value: &serde_json::Value,
) -> Result<(), String> {
  let elements = value
    .as_object()
    .ok_or_else(|| "snapshot surface elements must be an object".to_string())?;
  let boxed = target.insert(txn, key, yrs::MapPrelim::default());
  boxed.insert(txn, "type", NATIVE_BOXED_MARKER);
  let value_map = boxed.insert(txn, "value", yrs::MapPrelim::default());
  for (element_id, element) in elements {
    let element = element
      .as_object()
      .ok_or_else(|| "snapshot surface element must be an object".to_string())?;
    let element_map = value_map.insert(txn, element_id.clone(), yrs::MapPrelim::default());
    for (property, value) in element {
      if snapshot_marker(value, &SNAPSHOT_SURFACE_TEXT_MARKERS).is_some() {
        insert_snapshot_text(&element_map, txn, property.clone(), value)?;
      } else if let Some(marker) = snapshot_marker(value, &SNAPSHOT_SURFACE_MAP_MARKERS) {
        let map = element_map.insert(txn, property.clone(), yrs::MapPrelim::default());
        let values = marker
          .get("json")
          .and_then(serde_json::Value::as_object)
          .ok_or_else(|| "snapshot surface map is missing its JSON value".to_string())?;
        for (key, value) in values {
          map.insert(txn, key.clone(), json_to_yjs_any(value)?);
        }
      } else {
        element_map.insert(txn, property.clone(), json_to_yjs_any(value)?);
      }
    }
  }
  Ok(())
}

pub fn snapshot_blocks_to_yjs(source_blocks: &[PortableSnapshotBlock]) -> Result<Vec<u8>, String> {
  let doc = Doc::new();
  let target_blocks = doc.get_or_insert_map("blocks");
  {
    let mut txn = doc.transact_mut();
    let mut ids = HashSet::new();
    for source in source_blocks {
      if !ids.insert(source.id.clone()) {
        return Err("snapshot block collection contains duplicate identities".to_string());
      }
      let id = source.id.clone();
      let block = target_blocks.insert(
        &mut txn,
        id.clone(),
        std::iter::empty::<(String, Any)>().collect::<yrs::MapPrelim>(),
      );
      block.insert(&mut txn, "sys:id", id);
      let flavour = resolve_flavour(&source.flavour);
      block.insert(&mut txn, "sys:flavour", flavour);
      if let Some(version) = source.version {
        block.insert(&mut txn, "sys:version", version as f64);
      }
      // Virgultum's block model requires a collaborative Y.Array here. An
      // Any::Array has the same JSON shape but is a scalar Y.Map value, so the
      // editor rejects the imported block before it can construct its model.
      let target_children = block.insert(&mut txn, "sys:children", yrs::ArrayPrelim::default());
      for child in &source.children {
        target_children.push_back(&mut txn, child.as_str());
      }
      for (key, value) in &source.props {
        let target_key = format!("prop:{key}");
        if snapshot_property_is_opaque_reference(flavour, key) && value.is_object() {
          // These are raw protocol objects, not ordinary reactive properties.
          // Keep valid binder markers and malformed/empty privacy sentinels.
          block.insert(&mut txn, target_key, json_to_yjs_any(value)?);
        } else if snapshot_property_is_rich_text(flavour, key) {
          if flavour == "myoxus:frame" && key == "notes" && value.is_null() {
            continue;
          }
          insert_snapshot_text(&block, &mut txn, target_key, value)?;
        } else if flavour == "myoxus:surface" && key == "elements" {
          insert_surface_elements(&block, &mut txn, target_key, value)?;
        } else if flavour == "myoxus:table" {
          // Only the table uses FlatSyncController. Other block properties use
          // native shared maps, including empty objects and repeat bindings.
          insert_snapshot_property(&block, &mut txn, target_key, value)?;
        } else {
          insert_snapshot_value(&block, &mut txn, target_key, value)?;
        }
      }
    }
    native_text_protection::validate(&target_blocks, &txn)?;
  }
  Ok(doc.transact().encode_state_as_update_v1(&StateVector::default()))
}

pub(crate) fn snapshot_property_is_opaque_reference(flavour: &str, property: &str) -> bool {
  flavour == "myoxus:database"
    && matches!(
      property,
      "templateReference" | "serverRowId" | "serverReferencePresentation"
    )
}

pub(crate) fn snapshot_property_is_rich_text(flavour: &str, property: &str) -> bool {
  matches!(
    (flavour, property),
    ("myoxus:page", "title")
      | ("myoxus:paragraph", "text")
      | ("myoxus:list", "text")
      | ("myoxus:code", "text")
      | ("myoxus:callout", "text")
      | ("myoxus:frame", "title")
      | ("myoxus:frame", "notes")
      | ("myoxus:database", "title")
      | ("myoxus:bpmn", "title")
      | ("myoxus:mermaid", "source")
      | ("myoxus:mermaid", "title")
  )
}

pub(crate) fn json_to_yjs_any(value: &serde_json::Value) -> Result<Any, String> {
  match value {
    serde_json::Value::Null => Ok(Any::Null),
    serde_json::Value::Bool(value) => Ok(Any::Bool(*value)),
    serde_json::Value::Number(value) => value
      .as_f64()
      .map(Any::from)
      .ok_or_else(|| "snapshot numeric property is outside the supported range".to_string()),
    serde_json::Value::String(value) => Ok(Any::String(value.clone().into())),
    serde_json::Value::Array(values) => values
      .iter()
      .map(json_to_yjs_any)
      .collect::<Result<Vec<_>, _>>()
      .map(|values| Any::Array(values.into())),
    serde_json::Value::Object(values) => values
      .iter()
      .map(|(key, value)| Ok((key.clone(), json_to_yjs_any(value)?)))
      .collect::<Result<HashMap<_, _>, String>>()
      .map(|values| Any::Map(Arc::new(values))),
  }
}
