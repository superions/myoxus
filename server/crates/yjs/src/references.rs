// SPDX-License-Identifier: AGPL-3.0-or-later
//! Flavour resolution, block extraction, portable asset references, and native document reference rewriting.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use tracing::{debug, instrument, warn};
use uuid::Uuid;
use yrs::types::Attrs;
use yrs::types::text::YChange;
use yrs::updates::decoder::Decode;
use yrs::{Any, Array, Doc, Map, ReadTxn, StateVector, Text, Transact, Update};

use super::annotation;
use super::legacy_database::{
  PortableAssetReference, block_children, block_prop_json, block_prop_string, block_string, yjs_any_to_json,
  yjs_any_to_string, yjs_out_to_json,
};
use super::markdown::extract_formatted_text;
use super::portable_snapshot::json_to_yjs_any;

/// Normalises a block flavour string for server-side import/read boundaries.
///
/// True one-to-one legacy `affine:*` aliases map to their canonical
/// `myoxus:*` names. Semantic exceptions such as `affine:heading` project to
/// the active storage flavour (`myoxus:paragraph`) and must be interpreted from
/// their props by the caller. The function returns canonical or unknown names
/// unchanged.
pub fn resolve_flavour(flavour: &str) -> &str {
  match flavour {
    "affine:page" => "myoxus:page",
    "affine:note" => "myoxus:note",
    "affine:paragraph" => "myoxus:paragraph",
    // There is no active `myoxus:heading` storage schema. Legacy headings are
    // projected onto the active paragraph storage flavour and rendered by
    // their level/type props in reader code.
    "affine:heading" => "myoxus:paragraph",
    "affine:list" => "myoxus:list",
    "affine:code" => "myoxus:code",
    "affine:divider" => "myoxus:divider",
    "affine:callout" => "myoxus:callout",
    "affine:image" => "myoxus:image",
    "affine:attachment" => "myoxus:attachment",
    "affine:bookmark" => "myoxus:bookmark",
    "affine:database" => "myoxus:database",
    "affine:table" => "myoxus:table",
    "affine:latex" => "myoxus:latex",
    "affine:frame" => "myoxus:frame",
    "affine:surface-ref" => "myoxus:surface-ref",
    "affine:edgeless-text" => "myoxus:edgeless-text",
    "affine:surface" => "myoxus:surface",
    "affine:embed-iframe" => "myoxus:embed-iframe",
    "affine:embed-figma" => "myoxus:embed-figma",
    "affine:embed-github" => "myoxus:embed-github",
    "affine:embed-youtube" => "myoxus:embed-youtube",
    "affine:embed-loom" => "myoxus:embed-loom",
    "affine:embed-html" => "myoxus:embed-html",
    "affine:embed-linked-doc" => "myoxus:embed-linked-doc",
    "affine:embed-synced-doc" => "myoxus:embed-synced-doc",
    other => other,
  }
}

/// Minimal, stable block projection for server-side document-version diffs.
///
/// The projection intentionally keeps only fields that are meaningful for a
/// user-visible diff: canonical block flavour, rendered text content and child
/// references. Rich renderer-only properties stay out of this contract so the
/// diff remains stable across unrelated export/presentation changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct YjsBlockInfo {
  pub id: String,
  pub flavour: String,
  /// Deployed named-version summary, including native rich-text formatting.
  pub text: String,
  /// Authored prose only; presentation and embeds are reported separately.
  pub plain_text: String,
  pub children_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct YjsBlockExtractResult {
  pub blocks: Vec<YjsBlockInfo>,
  pub extraction_partial: bool,
}

/// Neutral document-reference kind extracted from a Yjs document snapshot.
///
/// This type deliberately lives in the `yjs` crate, not in the domain crate: it
/// describes only what the CRDT snapshot contains. The application layer maps
/// it to the Document Graph domain model and performs workspace/document
/// existence checks, ACL redaction and persistence decisions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocumentReferenceLinkKind {
  InlineReference,
  EmbedLinkedDoc,
  EmbedSyncedDoc,
  SurfaceRef,
  DatabaseCellReference,
}

impl DocumentReferenceLinkKind {
  pub fn as_str(self) -> &'static str {
    match self {
      Self::InlineReference => "inline_reference",
      Self::EmbedLinkedDoc => "embed_linked_doc",
      Self::EmbedSyncedDoc => "embed_synced_doc",
      Self::SurfaceRef => "surface_ref",
      Self::DatabaseCellReference => "database_cell_reference",
    }
  }
}

/// Exact native location, independent of application resource identities or policy.
/// Text offsets use the document's UTF-16 coordinate space; ordinary string
/// properties, block IDs and local footnote definition IDs are never selectors.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NativeReferencePosition {
  BlockProperty {
    block_id: String,
    property: String,
  },
  TextAttribute {
    block_id: String,
    property: String,
    start: u32,
    length: u32,
    attribute: String,
    path: Vec<String>,
  },
  /// Blob key reference inside a `myoxus:text-doc` `objects[object_id]` entry.
  TextDocObjectBlob {
    object_id: String,
    /// Key/index path inside `objects[object_id]` ending in `"blobKey"`.
    path: Vec<String>,
  },
  /// Blob key reference inside a `myoxus:text-doc` `meta.svgImages[media_key]` entry.
  TextDocMetaSvg {
    media_key: String,
  },
}

/// A caller-admitted change at one extracted native occurrence. IDs here are
/// codec values: workspace/kind resolution and keep/remap/omit policy belong
/// to application, whose qualified resource addresses remain authoritative.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NativeReferenceRewrite {
  pub position: NativeReferencePosition,
  pub expected_id: String,
  pub expected_workspace_id: Option<String>,
  /// None omits only a reference annotation/atom or reference-only block.
  pub replacement: Option<NativeReferenceReplacement>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NativeReferenceReplacement {
  pub id: String,
  pub workspace_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeReferenceRewriteResult {
  pub full_state: Vec<u8>,
  pub incremental_update: Vec<u8>,
}

/// One raw document-reference occurrence found inside a Yjs snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentReferenceOccurrence {
  pub source_block_id: String,
  pub source_parent_block_id: Option<String>,
  pub source_parent_flavour: Option<String>,
  pub raw_target_doc_id: String,
  /// Absence is legacy containing-workspace meaning. A present malformed value
  /// must not be converted to absence by application resolution.
  pub target_workspace_id: Option<String>,
  pub position: NativeReferencePosition,
  pub link_kind: DocumentReferenceLinkKind,
  pub params_json: serde_json::Value,
  pub markdown_preview: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentReferenceExtraction {
  pub occurrences: Vec<DocumentReferenceOccurrence>,
  /// Reachable blocks in the tree reader's document order. Other graph
  /// consumers also retain references in detached or non-navigation blocks.
  pub navigation_order: HashMap<String, usize>,
  pub extraction_partial: bool,
}

/// Extract blob-backed references from portable block flavours without
/// interpreting URLs as workspace assets. The workspace decoder uses this to
/// reject incomplete SQLite inputs before any product write is planned.
#[instrument(skip(update))]
pub fn extract_portable_asset_references(update: &[u8]) -> Result<Vec<PortableAssetReference>, String> {
  extract_asset_references(update)
}

/// Extract readable `prop:name` filenames for non-citation `myoxus:attachment`
/// blocks keyed by normalized `prop:sourceId`, so outbound asset allocation can
/// preserve human-readable filenames under `assets/`.
#[instrument(skip(update))]
pub fn extract_portable_attachment_names(update: &[u8]) -> Result<HashMap<String, String>, String> {
  if update.is_empty() {
    return Ok(HashMap::new());
  }
  let doc = Doc::new();
  let blocks = doc.get_or_insert_map("blocks");
  {
    let mut txn = doc.transact_mut();
    let update = Update::decode_v1(update).map_err(|error| format!("portable attachment decode failed: {error}"))?;
    txn
      .apply_update(update)
      .map_err(|error| format!("portable attachment apply failed: {error}"))?;
  }
  let txn = doc.transact();
  let mut names = HashMap::<String, String>::new();
  for (_, value) in blocks.iter(&txn) {
    let yrs::Out::YMap(block) = value else {
      continue;
    };
    let raw_flavour = block_string(&block, &txn, "flavour").unwrap_or_default();
    if resolve_flavour(&raw_flavour) != "myoxus:attachment" {
      continue;
    }
    if block_prop_string(&block, &txn, "style").as_deref() == Some("citation") {
      continue;
    }
    let Some(source_key) = block_prop_string(&block, &txn, "sourceId") else {
      continue;
    };
    let normalized = source_key.trim().trim_start_matches('/').to_string();
    if normalized.is_empty() {
      continue;
    }
    if let Some(name) = block_prop_string(&block, &txn, "name") {
      let trimmed = name.trim();
      if !trimmed.is_empty() {
        names
          .entry(normalized)
          .and_modify(|existing| {
            if trimmed < existing.as_str() {
              *existing = trimmed.to_string();
            }
          })
          .or_insert_with(|| trimmed.to_string());
      }
    }
  }
  Ok(names)
}

/// Cleanup requires a complete materialization; unlike an import inventory,
/// an unresolved CRDT dependency cannot be interpreted as an empty key set.
pub fn document_blob_keys_from_doc(workspace: Uuid, doc: &Doc) -> Result<Vec<String>, String> {
  // Read-only transaction: never `get_or_insert_map` so Standard Pages and
  // TextDocuments are never mutated by asset scanning.
  let txn = doc.transact();
  if txn.store().pending_update().is_some() || txn.store().pending_ds().is_some() {
    return Err("incomplete document asset projection".into());
  }
  let mut keys = BTreeSet::new();
  if let Some(blocks) = txn.get_map("blocks") {
    for (_, block) in blocks.iter(&txn) {
      let yrs::Out::YMap(_) = &block else {
        return Err("invalid block in document asset projection".into());
      };
      collect_blob_properties(workspace, workspace, "", block, &txn, &mut keys);
    }
  }
  if let Some(text_doc) = txn.get_map(super::text_doc_guard::TEXT_DOC_ROOT_KEY) {
    collect_text_doc_blob_keys(workspace, &text_doc, &txn, &mut keys)?;
  }
  Ok(keys.into_iter().collect())
}

fn insert_text_doc_blob_key(local: Uuid, scope: Uuid, raw_key: &str, keys: &mut BTreeSet<String>) {
  let key = raw_key.trim().trim_start_matches('/');
  if key.is_empty() {
    return;
  }
  if let Some((prefix, rest)) = key.split_once('/')
    && !rest.is_empty()
    && let Ok(parsed_ws) = Uuid::parse_str(prefix)
  {
    keys.insert(format!("{parsed_ws}/{rest}"));
    return;
  }
  for owner in [local, scope] {
    keys.insert(format!("{owner}/{key}"));
  }
}

fn collect_text_doc_object_blobs<T: ReadTxn>(
  local: Uuid,
  scope: Uuid,
  field: &str,
  value: yrs::Out,
  txn: &T,
  keys: &mut BTreeSet<String>,
) {
  match value {
    yrs::Out::YMap(map) => {
      let scope = native_block_workspace(&map, txn)
        .and_then(|s| Uuid::parse_str(&s).ok())
        .unwrap_or(scope);
      for (name, inner) in map.iter(txn) {
        collect_text_doc_object_blobs(local, scope, name, inner, txn, keys);
      }
    }
    yrs::Out::Any(Any::Map(map)) => {
      let scope = map
        .get("workspaceId")
        .and_then(yjs_any_to_string)
        .and_then(|s| Uuid::parse_str(&s).ok())
        .unwrap_or(scope);
      for (name, inner) in map.iter() {
        collect_text_doc_object_blobs(local, scope, name, inner.clone().into(), txn, keys);
      }
    }
    yrs::Out::YArray(arr) => {
      for inner in arr.iter(txn) {
        collect_text_doc_object_blobs(local, scope, field, inner, txn, keys);
      }
    }
    yrs::Out::Any(Any::Array(arr)) => {
      for inner in arr.iter() {
        collect_text_doc_object_blobs(local, scope, field, inner.clone().into(), txn, keys);
      }
    }
    yrs::Out::Any(Any::String(raw_key)) if field == "blobKey" => {
      insert_text_doc_blob_key(local, scope, &raw_key, keys);
    }
    _ => {}
  }
}

fn collect_text_doc_blob_keys<T: ReadTxn>(
  workspace: Uuid,
  text_doc: &yrs::MapRef,
  txn: &T,
  keys: &mut BTreeSet<String>,
) -> Result<(), String> {
  match text_doc.get(txn, "objects") {
    Some(yrs::Out::YMap(objects)) => {
      for (_, obj) in objects.iter(txn) {
        let yrs::Out::YMap(_) = &obj else {
          return Err("invalid text-doc object in document asset projection".into());
        };
        collect_text_doc_object_blobs(workspace, workspace, "", obj, txn, keys);
      }
    }
    Some(_) => return Err("invalid text-doc objects in document asset projection".into()),
    None => {}
  }

  let svg_images = match text_doc.get(txn, "meta") {
    Some(yrs::Out::YMap(meta)) => meta.get(txn, "svgImages"),
    Some(yrs::Out::Any(Any::Map(meta))) => meta.get("svgImages").cloned().map(yrs::Out::Any),
    Some(_) => return Err("invalid text-doc meta in document asset projection".into()),
    None => None,
  };

  match svg_images {
    Some(yrs::Out::YMap(map)) => {
      for (_, value) in map.iter(txn) {
        match value {
          yrs::Out::Any(Any::String(raw_key)) => insert_text_doc_blob_key(workspace, workspace, &raw_key, keys),
          yrs::Out::YMap(inner) => {
            let scope = native_block_workspace(&inner, txn)
              .and_then(|s| Uuid::parse_str(&s).ok())
              .unwrap_or(workspace);
            if let Some(yrs::Out::Any(Any::String(raw_key))) = inner.get(txn, "blobKey") {
              insert_text_doc_blob_key(workspace, scope, &raw_key, keys);
            }
          }
          yrs::Out::Any(Any::Map(inner)) => {
            let scope = inner
              .get("workspaceId")
              .and_then(yjs_any_to_string)
              .and_then(|s| Uuid::parse_str(&s).ok())
              .unwrap_or(workspace);
            if let Some(Any::String(raw_key)) = inner.get("blobKey") {
              insert_text_doc_blob_key(workspace, scope, raw_key, keys);
            }
          }
          _ => {}
        }
      }
    }
    Some(yrs::Out::Any(Any::Map(map))) => {
      for value in map.values() {
        match value {
          Any::String(raw_key) => insert_text_doc_blob_key(workspace, workspace, raw_key, keys),
          Any::Map(inner) => {
            let scope = inner
              .get("workspaceId")
              .and_then(yjs_any_to_string)
              .and_then(|s| Uuid::parse_str(&s).ok())
              .unwrap_or(workspace);
            if let Some(Any::String(raw_key)) = inner.get("blobKey") {
              insert_text_doc_blob_key(workspace, scope, raw_key, keys);
            }
          }
          _ => {}
        }
      }
    }
    Some(_) => return Err("invalid text-doc svgImages in document asset projection".into()),
    None => {}
  }

  Ok(())
}

/// Cleanup requires a complete materialization; unlike an import inventory,
/// an unresolved CRDT dependency cannot be interpreted as an empty key set.
pub fn document_blob_keys(workspace: Uuid, update: &[u8]) -> Result<Vec<String>, String> {
  let doc = Doc::new();
  {
    let mut txn = doc.transact_mut();
    txn
      .apply_update(Update::decode_v1(update).map_err(|e| e.to_string())?)
      .map_err(|e| e.to_string())?;
  }
  document_blob_keys_from_doc(workspace, &doc)
}

// Rendering uses the physical workspace; native export can also resolve a
// qualified workspace. Protect both, including nested previews and citations.
pub(crate) fn collect_blob_properties<T: ReadTxn>(
  local: Uuid,
  scope: Uuid,
  field: &str,
  value: yrs::Out,
  txn: &T,
  keys: &mut BTreeSet<String>,
) {
  let subfield = |name: &str| name.rsplit([':', '.']).next().unwrap_or("").to_owned();
  match value {
    yrs::Out::YMap(map) => {
      let scope = native_block_workspace(&map, txn)
        .and_then(|s| Uuid::parse_str(&s).ok())
        .unwrap_or(scope);
      for (field, value) in map.iter(txn) {
        collect_blob_properties(local, scope, &subfield(field), value, txn, keys);
      }
    }
    yrs::Out::Any(Any::Map(map)) => {
      let scope = map
        .get("workspaceId")
        .and_then(yjs_any_to_string)
        .and_then(|s| Uuid::parse_str(&s).ok())
        .unwrap_or(scope);
      for (field, value) in map.iter() {
        collect_blob_properties(local, scope, &subfield(field), value.clone().into(), txn, keys);
      }
    }
    yrs::Out::YArray(arr) => {
      for value in arr.iter(txn) {
        collect_blob_properties(local, scope, field, value, txn, keys);
      }
    }
    yrs::Out::Any(Any::Array(arr)) => {
      for value in arr.iter() {
        collect_blob_properties(local, scope, field, value.clone().into(), txn, keys);
      }
    }
    yrs::Out::YText(text) => {
      for chunk in text.diff(txn, YChange::identity) {
        if let Some(attrs) = chunk.attributes {
          for (name, value) in *attrs {
            collect_blob_properties(local, scope, &name, value.into(), txn, keys);
          }
        }
      }
    }
    yrs::Out::Any(Any::String(key)) if matches!(field, "sourceId" | "blobId" | "blobKey") => {
      let key = key.trim().trim_start_matches('/');
      if !key.is_empty() {
        for owner in [local, scope] {
          keys.insert(format!("{owner}/{key}"));
        }
      }
    }
    _ => {}
  }
}

pub(crate) fn extract_asset_references(update: &[u8]) -> Result<Vec<PortableAssetReference>, String> {
  if update.is_empty() {
    return Ok(Vec::new());
  }
  let doc = Doc::new();
  let blocks = doc.get_or_insert_map("blocks");
  {
    let mut txn = doc.transact_mut();
    let update = Update::decode_v1(update).map_err(|error| format!("portable asset decode failed: {error}"))?;
    txn
      .apply_update(update)
      .map_err(|error| format!("portable asset apply failed: {error}"))?;
  }
  let txn = doc.transact();
  let mut references = Vec::new();
  for (block_id, value) in blocks.iter(&txn) {
    let yrs::Out::YMap(block) = value else {
      continue;
    };
    let raw_flavour = block_string(&block, &txn, "flavour").unwrap_or_default();
    let flavour = resolve_flavour(&raw_flavour);
    if matches!(flavour, "myoxus:image" | "myoxus:attachment" | "myoxus:bookmark")
      && let Some(source_key) = block_prop_string(&block, &txn, "sourceId")
      && portable_asset_key(&source_key)
    {
      references.push(PortableAssetReference {
        block_id: block_id.into(),
        source_key: source_key.trim().trim_start_matches('/').into(),
        raw_source_key: source_key.clone(),
        workspace_id: native_block_workspace(&block, &txn),
        position: NativeReferencePosition::BlockProperty {
          block_id: block_id.into(),
          property: native_block_property(&block, &txn, "sourceId"),
        },
      });
    }
    for (property, value) in block.iter(&txn) {
      let yrs::Out::YText(text) = value else {
        continue;
      };
      let mut offset = 0;
      for chunk in text.diff(&txn, YChange::identity) {
        let start = offset;
        let length = match &chunk.insert {
          yrs::Out::Any(Any::String(value)) => value.encode_utf16().count() as u32,
          _ => 1,
        };
        offset += length;
        if annotation::annotation_id(chunk.attributes.as_deref()).is_some() {
          continue;
        }
        let Some(Any::Map(footnote)) = chunk.attributes.as_deref().and_then(|attrs| attrs.get("footnote")) else {
          continue;
        };
        let Some(Any::Map(reference)) = footnote.get("reference") else {
          continue;
        };
        if reference.get("type").and_then(yjs_any_to_string).as_deref() != Some("attachment") {
          continue;
        }
        let Some(source_key) = reference
          .get("blobId")
          .and_then(yjs_any_to_string)
          .filter(|key| portable_asset_key(key))
        else {
          continue;
        };
        references.push(PortableAssetReference {
          block_id: block_id.into(),
          raw_source_key: source_key.clone(),
          source_key,
          workspace_id: native_workspace_qualification(reference.get("workspaceId")),
          position: NativeReferencePosition::TextAttribute {
            block_id: block_id.into(),
            property: property.into(),
            start,
            length,
            attribute: "footnote".into(),
            path: vec!["reference".into(), "blobId".into()],
          },
        });
      }
    }
  }
  if let Some(text_doc) = txn.get_map(super::text_doc_guard::TEXT_DOC_ROOT_KEY) {
    collect_text_doc_portable_asset_references(&text_doc, &txn, &mut references);
  }
  references.sort_by(|left, right| {
    left
      .block_id
      .cmp(&right.block_id)
      .then_with(|| left.source_key.cmp(&right.source_key))
      .then_with(|| left.position.cmp(&right.position))
  });
  Ok(references)
}

pub(crate) fn portable_asset_key(value: &str) -> bool {
  let key = value.trim().trim_start_matches('/');
  !key.is_empty()
    && !["http://", "https://", "data:", "blob:"]
      .iter()
      .any(|scheme| key.starts_with(scheme))
}

pub(crate) fn native_workspace_qualification(value: Option<&Any>) -> Option<String> {
  value.map(|value| yjs_any_to_string(value).unwrap_or_else(|| yjs_any_to_json(value).to_string()))
}

pub(crate) fn native_block_property<T: ReadTxn>(block: &yrs::MapRef, txn: &T, property: &str) -> String {
  let qualified = format!("prop:{property}");
  if block.get(txn, property).is_some() && block.get(txn, &qualified).is_none() {
    property.into()
  } else {
    qualified
  }
}

pub(crate) fn native_block_workspace<T: ReadTxn>(block: &yrs::MapRef, txn: &T) -> Option<String> {
  block
    .get(txn, "prop:workspaceId")
    .or_else(|| block.get(txn, "workspaceId"))
    .map(|value| match value {
      yrs::Out::Any(value) => native_workspace_qualification(Some(&value)).unwrap(),
      value => yjs_out_to_json(value, txn).to_string(),
    })
}

pub(crate) fn truncate_preview(value: &str) -> String {
  const PREVIEW_MAX_CHARS: usize = 256;
  let trimmed = value.trim();
  trimmed.chars().take(PREVIEW_MAX_CHARS).collect()
}

pub(crate) fn reference_params_json(payload: &HashMap<String, Any>) -> serde_json::Value {
  let mut params = serde_json::Map::new();
  for (key, value) in payload {
    if key.as_str() == "type" || key.as_str() == "pageId" || key.as_str() == "docId" || key.as_str() == "workspaceId" {
      continue;
    }
    params.insert(key.to_string(), yjs_any_to_json(value));
  }
  serde_json::Value::Object(params)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn extract_ytext_document_references<T: ReadTxn>(
  text: &yrs::TextRef,
  txn: &T,
  source_block_id: &str,
  property: &str,
  source_parent_block_id: Option<String>,
  source_parent_flavour: Option<String>,
  link_kind: DocumentReferenceLinkKind,
  occurrences: &mut Vec<DocumentReferenceOccurrence>,
) {
  let mut offset = 0;
  for chunk in text.diff(txn, YChange::identity) {
    let start = offset;
    let length = match &chunk.insert {
      yrs::Out::Any(Any::String(value)) => value.encode_utf16().count() as u32,
      _ => 1,
    };
    offset += length;
    // Native annotation text is literal even when adjacent Yjs formatting
    // deltas retain reference attributes. Match the Markdown/read projection.
    if annotation::annotation_id(chunk.attributes.as_deref()).is_some() {
      continue;
    }
    let preview = match &chunk.insert {
      yrs::Out::Any(Any::String(value)) => truncate_preview(value),
      _ => String::new(),
    };
    let Some(attrs) = chunk.attributes.as_ref() else {
      continue;
    };
    let linked = attrs.get("reference").and_then(|value| match value {
      Any::Map(reference) if reference.get("type").and_then(yjs_any_to_string).as_deref() == Some("LinkedPage") => {
        Some(reference.as_ref())
      }
      _ => None,
    });
    let citation = attrs
      .get("footnote")
      .and_then(|value| match value {
        Any::Map(footnote) => footnote.get("reference"),
        _ => None,
      })
      .and_then(|value| match value {
        Any::Map(reference) if reference.get("type").and_then(yjs_any_to_string).as_deref() == Some("doc") => {
          Some(reference.as_ref())
        }
        _ => None,
      });
    for (reference, attribute, prefix) in linked
      .into_iter()
      .map(|reference| (reference, "reference", Vec::<String>::new()))
      .chain(
        citation
          .into_iter()
          .map(|reference| (reference, "footnote", vec!["reference".into()])),
      )
    {
      let key = if reference.contains_key("pageId") {
        "pageId"
      } else {
        "docId"
      };
      // Recognized malformed targets remain typed occurrences. Do not coerce
      // numeric IDs into unrelated valid routes; the bound writer omits them.
      let raw_target_doc_id = reference
        .get(key)
        .and_then(|value| match value {
          Any::String(value) => Some(value.to_string()),
          _ => None,
        })
        .unwrap_or_default();
      let mut path = prefix;
      path.push(key.into());
      occurrences.push(DocumentReferenceOccurrence {
        source_block_id: source_block_id.to_string(),
        source_parent_block_id: source_parent_block_id.clone(),
        source_parent_flavour: source_parent_flavour.clone(),
        raw_target_doc_id,
        target_workspace_id: native_workspace_qualification(reference.get("workspaceId")),
        position: NativeReferencePosition::TextAttribute {
          block_id: source_block_id.into(),
          property: property.into(),
          start,
          length,
          attribute: attribute.into(),
          path,
        },
        link_kind,
        params_json: reference_params_json(reference),
        markdown_preview: preview.clone(),
      });
    }
  }
}

/// Extract internal document references from a Virgultum Yjs v1 snapshot.
///
/// The extractor is intentionally narrow: it reads explicit internal document
/// references and document citations only. External links, attachments, local
/// footnote definitions, Mermaid edges,
/// database row/document ownership and sync provenance stay out of P5 so the
/// Document Graph cannot accidentally become a catch-all provenance graph.
#[instrument(skip(update))]
pub fn extract_document_references_from_yjs(update: &[u8]) -> Result<DocumentReferenceExtraction, String> {
  if update.is_empty() {
    return Ok(DocumentReferenceExtraction {
      occurrences: Vec::new(),
      navigation_order: HashMap::new(),
      extraction_partial: false,
    });
  }

  let doc = Doc::new();
  let blocks_map = doc.get_or_insert_map("blocks");
  {
    let mut txn = doc.transact_mut();
    let update = Update::decode_v1(update).map_err(|error| format!("document reference decode failed: {error}"))?;
    txn
      .apply_update(update)
      .map_err(|error| format!("document reference apply failed: {error}"))?;
  }

  let txn = doc.transact();
  let mut occurrences = Vec::new();
  let mut extraction_partial = false;
  let mut parent_by_child: HashMap<String, (String, String)> = HashMap::new();
  let mut block_maps: Vec<(String, yrs::MapRef)> = Vec::new();

  for (block_id, value) in blocks_map.iter(&txn) {
    let yrs::Out::YMap(block_map) = value else {
      extraction_partial = true;
      continue;
    };
    let raw_flavour = block_string(&block_map, &txn, "flavour").unwrap_or_default();
    let flavour = resolve_flavour(&raw_flavour).to_string();
    for child_id in block_children(&block_map, &txn) {
      parent_by_child.insert(child_id, (block_id.to_string(), flavour.clone()));
    }
    block_maps.push((block_id.to_string(), block_map));
  }

  block_maps.sort_by(|a, b| a.0.cmp(&b.0));
  for (block_id, block_map) in block_maps {
    let raw_flavour = block_string(&block_map, &txn, "flavour").unwrap_or_default();
    let flavour = resolve_flavour(&raw_flavour).to_string();
    if flavour == "myoxus:annotation" {
      continue;
    }
    let parent = parent_by_child.get(&block_id).cloned();

    match flavour.as_str() {
      "myoxus:embed-linked-doc" | "myoxus:embed-synced-doc" | "myoxus:surface-ref" => {
        let property = native_block_property(&block_map, &txn, "pageId");
        let target = block_map.get(&txn, &property);
        // Surface references without a document target can represent local
        // canvas geometry. Linked/synced blocks are document-only references.
        if target.is_some() || flavour != "myoxus:surface-ref" {
          let raw_target_doc_id = match target {
            Some(yrs::Out::Any(Any::String(value))) => value.to_string(),
            _ => String::new(),
          };
          let link_kind = match flavour.as_str() {
            "myoxus:embed-linked-doc" => DocumentReferenceLinkKind::EmbedLinkedDoc,
            "myoxus:embed-synced-doc" => DocumentReferenceLinkKind::EmbedSyncedDoc,
            _ => DocumentReferenceLinkKind::SurfaceRef,
          };
          occurrences.push(DocumentReferenceOccurrence {
            source_block_id: block_id.clone(),
            source_parent_block_id: parent.as_ref().map(|(id, _)| id.clone()),
            source_parent_flavour: parent.as_ref().map(|(_, flavour)| flavour.clone()),
            raw_target_doc_id,
            target_workspace_id: native_block_workspace(&block_map, &txn),
            position: NativeReferencePosition::BlockProperty {
              block_id: block_id.clone(),
              property: native_block_property(&block_map, &txn, "pageId"),
            },
            link_kind,
            params_json: block_prop_json(&block_map, &txn, "params")
              .unwrap_or_else(|| serde_json::Value::Object(serde_json::Map::new())),
            markdown_preview: String::new(),
          });
        }
      }
      _ => {}
    }

    for (key, value) in block_map.iter(&txn) {
      let yrs::Out::YText(text) = value else {
        continue;
      };
      let is_database_cell = flavour == "myoxus:database" && key.starts_with("prop:cells.") && key.ends_with(".text");
      let is_regular_text = key == "prop:text" || key == "text" || key == "prop:title";
      if !is_database_cell && !is_regular_text {
        continue;
      }
      let link_kind = if is_database_cell {
        DocumentReferenceLinkKind::DatabaseCellReference
      } else {
        DocumentReferenceLinkKind::InlineReference
      };
      extract_ytext_document_references(
        &text,
        &txn,
        &block_id,
        key,
        parent.as_ref().map(|(id, _)| id.clone()),
        parent.as_ref().map(|(_, flavour)| flavour.clone()),
        link_kind,
        &mut occurrences,
      );
    }
  }

  let mut navigation_order = HashMap::new();
  if !occurrences.is_empty() {
    let roots = blocks_map
      .iter(&txn)
      .filter_map(|(id, value)| {
        let yrs::Out::YMap(block) = value else { return None };
        block_string(&block, &txn, "flavour")
          .filter(|kind| resolve_flavour(kind) == "myoxus:page")
          .map(|_| id.to_string())
      })
      .take(2)
      .collect::<Vec<_>>();
    if let [root] = roots.as_slice() {
      let mut stack = vec![root.clone()];
      let mut visited = HashSet::new();
      while let Some(id) = stack.pop() {
        if !visited.insert(id.clone()) {
          continue;
        }
        let Some(yrs::Out::YMap(block)) = blocks_map.get(&txn, &id) else {
          continue;
        };
        stack.extend(block_children(&block, &txn).into_iter().rev());
        if block_string(&block, &txn, "flavour").is_some_and(|kind| {
          matches!(
            resolve_flavour(&kind),
            "myoxus:paragraph"
              | "myoxus:list"
              | "myoxus:code"
              | "myoxus:embed-linked-doc"
              | "myoxus:embed-synced-doc"
              | "myoxus:database"
          )
        }) {
          navigation_order.insert(id, navigation_order.len());
        }
      }
    }
  }
  debug!(
    occurrence_count = occurrences.len(),
    extraction_partial, "document reference extraction complete"
  );
  Ok(DocumentReferenceExtraction {
    occurrences,
    navigation_order,
    extraction_partial,
  })
}

/// Write exact native occurrences while preserving native CRDT identities.
/// Selectors are bound by the caller's immutable snapshot/manifest. No arbitrary
/// string property, caption, URL, element ID or local definition ID is searched.
pub fn rewrite_native_references(
  update: &[u8],
  rewrites: &[NativeReferenceRewrite],
  client_id: u64,
) -> Result<NativeReferenceRewriteResult, String> {
  // A typed selector must be a canonical occurrence of this snapshot, not
  // merely an arbitrary property/range that happens to contain the same text.
  let positions = extract_document_references_from_yjs(update)?
    .occurrences
    .into_iter()
    .map(|item| (item.position, (item.raw_target_doc_id, item.target_workspace_id)))
    .chain(
      extract_portable_asset_references(update)?
        .into_iter()
        .map(|item| (item.position, (item.raw_source_key, item.workspace_id))),
    )
    .collect::<std::collections::BTreeMap<_, _>>();
  // Historical numeric block selectors are checked against the exact scalar
  // below. They must not turn an arbitrary property or text range into a target.
  if rewrites.iter().any(|rewrite| {
    !positions.get(&rewrite.position).is_some_and(|(id, workspace)| {
      workspace == &rewrite.expected_workspace_id
        && (id == &rewrite.expected_id
          || (id.is_empty()
            && !rewrite.expected_id.is_empty()
            && matches!(rewrite.position, NativeReferencePosition::BlockProperty { .. })))
    })
  }) {
    return Err("native reference selector is not a canonical occurrence".into());
  }
  let mut options = yrs::Options::with_client_id(yrs::ClientID::new(client_id));
  options.offset_kind = yrs::OffsetKind::Utf16;
  let doc = Doc::with_options(options);
  let blocks = doc.get_or_insert_map("blocks");
  {
    let mut txn = doc.transact_mut();
    txn
      .apply_update(Update::decode_v1(update).map_err(|_| "native reference decode failed")?)
      .map_err(|_| "native reference apply failed")?;
  }
  let before = doc.transact().state_vector();
  if before.contains_client(&yrs::ClientID::new(client_id)) {
    return Err("native reference writer client collides with source".into());
  }
  let mut ordered = rewrites.iter().collect::<Vec<_>>();
  ordered.sort_by(|left, right| right.position.cmp(&left.position));
  if ordered.windows(2).any(|pair| pair[0].position == pair[1].position) {
    return Err("native reference selectors are not unique".into());
  }
  let mut txn = doc.transact_mut();
  for rewrite in ordered {
    match &rewrite.position {
      NativeReferencePosition::BlockProperty { block_id, property } => {
        let Some(yrs::Out::YMap(block)) = blocks.get(&txn, block_id) else {
          return Err("native reference block is missing".into());
        };
        let actual = block
          .get(&txn, property)
          .and_then(|value| match value {
            yrs::Out::Any(Any::String(value)) => Some(value.to_string()),
            // Committed version-2 block selectors admitted numeric IDs. Keep
            // that exact binding for historical readers; new document captures use an
            // empty malformed ID and omit it. The value check still rejects
            // stale or arbitrary selectors before any mutation.
            yrs::Out::Any(value @ (Any::Number(_) | Any::BigInt(_))) if !rewrite.expected_id.is_empty() => {
              yjs_any_to_string(&value)
            }
            _ => None,
          })
          .unwrap_or_default();
        if actual != rewrite.expected_id || native_block_workspace(&block, &txn) != rewrite.expected_workspace_id {
          return Err("native reference selector is stale".into());
        }
        if let Some(target) = &rewrite.replacement {
          block.insert(&mut txn, property.as_str(), target.id.as_str());
          let scope_property = native_block_property(&block, &txn, "workspaceId");
          if let Some(workspace_id) = &target.workspace_id {
            block.insert(&mut txn, scope_property.as_str(), workspace_id.as_str());
          } else {
            block.remove(&mut txn, &scope_property);
          }
        } else {
          let flavour = block_string(&block, &txn, "flavour").unwrap_or_default();
          // Unknown historical attachment provenance makes the asset
          // unavailable without dropping its block, caption or child content.
          if matches!(
            resolve_flavour(&flavour),
            "myoxus:image" | "myoxus:attachment" | "myoxus:bookmark"
          ) && property == &native_block_property(&block, &txn, "sourceId")
          {
            block.remove(&mut txn, property);
            let scope = native_block_property(&block, &txn, "workspaceId");
            block.remove(&mut txn, &scope);
            continue;
          }
          if !matches!(
            resolve_flavour(&flavour),
            "myoxus:embed-linked-doc" | "myoxus:embed-synced-doc" | "myoxus:surface-ref"
          ) {
            return Err("native omission requires a reference-only block".into());
          }
          let children = block_children(&block, &txn);
          let parents = blocks
            .iter(&txn)
            .filter_map(|(_, value)| match value {
              yrs::Out::YMap(parent) => Some(parent),
              _ => None,
            })
            .collect::<Vec<_>>();
          for parent in parents {
            let children_property = if parent.get(&txn, "sys:children").is_some() {
              "sys:children"
            } else {
              "children"
            };
            let edges = match parent.get(&txn, children_property) {
              Some(yrs::Out::YArray(edges)) => edges,
              Some(yrs::Out::Any(Any::Array(edges))) => {
                let mut next = Vec::new();
                for edge in edges.iter() {
                  if matches!(edge, Any::String(value) if value.as_ref() == block_id) {
                    next.extend(children.iter().map(|id| Any::String(id.clone().into())));
                  } else {
                    next.push(edge.clone());
                  }
                }
                parent.insert(&mut txn, children_property, Any::Array(next.into()));
                continue;
              }
              _ => continue,
            };
            let matches = edges
              .iter(&txn)
              .enumerate()
              .filter_map(|(index, value)| match value {
                yrs::Out::Any(Any::String(value)) if value.as_ref() == block_id => Some(index as u32),
                _ => None,
              })
              .collect::<Vec<_>>();
            for index in matches.into_iter().rev() {
              edges.remove_range(&mut txn, index, 1);
              edges.insert_range(&mut txn, index, children.iter().map(String::as_str));
            }
          }
          blocks.remove(&mut txn, block_id);
        }
      }
      NativeReferencePosition::TextAttribute {
        block_id,
        property,
        start,
        length,
        attribute,
        path,
      } => {
        let Some(yrs::Out::YMap(block)) = blocks.get(&txn, block_id) else {
          return Err("native reference block is missing".into());
        };
        let Some(yrs::Out::YText(text)) = block.get(&txn, property) else {
          return Err("native reference text is missing".into());
        };
        let mut offset = 0;
        let (chunk_start, chunk) = text
          .diff(&txn, YChange::identity)
          .into_iter()
          .filter_map(|chunk| {
            let begin = offset;
            offset += match &chunk.insert {
              yrs::Out::Any(Any::String(value)) => value.encode_utf16().count() as u32,
              _ => 1,
            };
            (begin <= *start && offset >= start.saturating_add(*length)).then_some((begin, chunk))
          })
          .next()
          .ok_or("native reference text selector is stale")?;
        let value = chunk
          .attributes
          .as_deref()
          .and_then(|attrs| attrs.get(attribute.as_str()))
          .ok_or("native reference annotation is missing")?;
        let mut value = yjs_any_to_json(value);
        let mut container = &mut value;
        let (key, parents) = path.split_last().ok_or("native reference path is empty")?;
        for parent in parents {
          container = container.get_mut(parent).ok_or("native reference path is stale")?;
        }
        if container
          .get(key)
          .and_then(serde_json::Value::as_str)
          .unwrap_or_default()
          != rewrite.expected_id
          || container
            .get("workspaceId")
            .map(|value| value.as_str().map(str::to_string).unwrap_or_else(|| value.to_string()))
            != rewrite.expected_workspace_id
        {
          return Err("native reference annotation selector is stale".into());
        }
        if let Some(target) = &rewrite.replacement {
          let object = container
            .as_object_mut()
            .ok_or("native reference annotation is malformed")?;
          object.insert(key.clone(), serde_json::Value::String(target.id.clone()));
          if let Some(workspace_id) = &target.workspace_id {
            object.insert("workspaceId".into(), serde_json::Value::String(workspace_id.clone()));
          } else {
            object.remove("workspaceId");
          }
          text.format(
            &mut txn,
            *start,
            *length,
            Attrs::from([(attribute.clone().into(), json_to_yjs_any(&value)?)]),
          );
        } else {
          let atom = match &chunk.insert {
            yrs::Out::Any(Any::String(value)) => {
              let units = value
                .encode_utf16()
                .skip((*start - chunk_start) as usize)
                .take(*length as usize)
                .collect::<Vec<_>>();
              // Native ReferenceNode uses exactly one annotated space. Ordinary
              // annotated text, including longer whitespace, keeps its content.
              units.as_slice() == [0x20] || units.iter().all(|unit| matches!(unit, 0xfffc | 0x200b))
            }
            _ => true,
          };
          if atom {
            text.remove_range(&mut txn, *start, *length);
          } else {
            text.format(
              &mut txn,
              *start,
              *length,
              Attrs::from([(attribute.clone().into(), Any::Null)]),
            );
          }
        }
      }
      NativeReferencePosition::TextDocObjectBlob { object_id, path } => {
        let Some(root) = txn.get_map(super::text_doc_guard::TEXT_DOC_ROOT_KEY) else {
          return Err("text-doc root map is missing".into());
        };
        let Some(yrs::Out::YMap(objects)) = root.get(&txn, "objects") else {
          return Err("text-doc objects map is missing".into());
        };
        let Some(yrs::Out::YMap(obj)) = objects.get(&txn, object_id) else {
          return Err("text-doc reference object is missing".into());
        };
        rewrite_text_doc_object_blob(&mut txn, &obj, path, rewrite, None)?;
      }
      NativeReferencePosition::TextDocMetaSvg { media_key } => {
        let Some(root) = txn.get_map(super::text_doc_guard::TEXT_DOC_ROOT_KEY) else {
          return Err("text-doc root map is missing".into());
        };
        rewrite_text_doc_meta_svg(&mut txn, &root, media_key, rewrite)?;
      }
    }
  }
  Ok(NativeReferenceRewriteResult {
    full_state: txn.encode_state_as_update_v1(&StateVector::default()),
    incremental_update: txn.encode_state_as_update_v1(&before),
  })
}

fn split_text_doc_blob_key(raw_key: &str) -> (Option<String>, String) {
  let trimmed = raw_key.trim().trim_start_matches('/');
  if let Some((prefix, rest)) = trimmed.split_once('/')
    && !rest.is_empty()
    && let Ok(parsed_ws) = Uuid::parse_str(prefix)
  {
    return (Some(parsed_ws.to_string()), rest.to_string());
  }
  (None, trimmed.to_string())
}

fn collect_text_doc_object_asset_refs<T: ReadTxn>(
  object_id: &str,
  path: &mut Vec<String>,
  scope: Option<String>,
  value: yrs::Out,
  txn: &T,
  out: &mut Vec<PortableAssetReference>,
) {
  match value {
    yrs::Out::YMap(map) => {
      let next_scope = native_block_workspace(&map, txn).or(scope);
      for (name, inner) in map.iter(txn) {
        path.push(name.to_string());
        collect_text_doc_object_asset_refs(object_id, path, next_scope.clone(), inner, txn, out);
        path.pop();
      }
    }
    yrs::Out::Any(Any::Map(map)) => {
      let next_scope = map.get("workspaceId").and_then(yjs_any_to_string).or(scope);
      for (name, inner) in map.iter() {
        path.push(name.to_string());
        collect_text_doc_object_asset_refs(object_id, path, next_scope.clone(), inner.clone().into(), txn, out);
        path.pop();
      }
    }
    yrs::Out::YArray(arr) => {
      for (idx, inner) in arr.iter(txn).enumerate() {
        path.push(idx.to_string());
        collect_text_doc_object_asset_refs(object_id, path, scope.clone(), inner, txn, out);
        path.pop();
      }
    }
    yrs::Out::Any(Any::Array(arr)) => {
      for (idx, inner) in arr.iter().enumerate() {
        path.push(idx.to_string());
        collect_text_doc_object_asset_refs(object_id, path, scope.clone(), inner.clone().into(), txn, out);
        path.pop();
      }
    }
    yrs::Out::Any(Any::String(raw_key)) if path.last().is_some_and(|k| k == "blobKey") => {
      let (prefix_ws, key) = split_text_doc_blob_key(&raw_key);
      if !key.is_empty() && portable_asset_key(&key) {
        let workspace_id = prefix_ws.or(scope);
        out.push(PortableAssetReference {
          block_id: format!("text-obj:{object_id}"),
          raw_source_key: key.clone(),
          source_key: key,
          workspace_id,
          position: NativeReferencePosition::TextDocObjectBlob {
            object_id: object_id.to_string(),
            path: path.clone(),
          },
        });
      }
    }
    _ => {}
  }
}

fn collect_text_doc_portable_asset_references<T: ReadTxn>(
  text_doc: &yrs::MapRef,
  txn: &T,
  out: &mut Vec<PortableAssetReference>,
) {
  if let Some(yrs::Out::YMap(objects)) = text_doc.get(txn, "objects") {
    for (object_id, value) in objects.iter(txn) {
      let mut path = Vec::new();
      collect_text_doc_object_asset_refs(object_id, &mut path, None, value, txn, out);
    }
  }
  let svg_images = match text_doc.get(txn, "meta") {
    Some(yrs::Out::YMap(meta)) => meta.get(txn, "svgImages"),
    Some(yrs::Out::Any(Any::Map(meta))) => meta.get("svgImages").cloned().map(yrs::Out::Any),
    _ => None,
  };
  let push_svg = |media_key: &str, raw_key: &str, map_ws: Option<String>, out: &mut Vec<PortableAssetReference>| {
    let (prefix_ws, key) = split_text_doc_blob_key(raw_key);
    if !key.is_empty() && portable_asset_key(&key) {
      out.push(PortableAssetReference {
        block_id: format!("text-svg:{media_key}"),
        raw_source_key: key.clone(),
        source_key: key,
        workspace_id: prefix_ws.or(map_ws),
        position: NativeReferencePosition::TextDocMetaSvg {
          media_key: media_key.to_string(),
        },
      });
    }
  };
  match svg_images {
    Some(yrs::Out::YMap(map)) => {
      for (media_key, value) in map.iter(txn) {
        match value {
          yrs::Out::Any(Any::String(raw_key)) => push_svg(media_key, &raw_key, None, out),
          yrs::Out::YMap(inner) => {
            if let Some(yrs::Out::Any(Any::String(raw_key))) = inner.get(txn, "blobKey") {
              push_svg(media_key, &raw_key, native_block_workspace(&inner, txn), out);
            }
          }
          yrs::Out::Any(Any::Map(inner)) => {
            if let Some(Any::String(raw_key)) = inner.get("blobKey") {
              push_svg(
                media_key,
                raw_key,
                inner.get("workspaceId").and_then(yjs_any_to_string),
                out,
              );
            }
          }
          _ => {}
        }
      }
    }
    Some(yrs::Out::Any(Any::Map(map))) => {
      for (media_key, value) in map.iter() {
        match value {
          Any::String(raw_key) => push_svg(media_key, raw_key, None, out),
          Any::Map(inner) => {
            if let Some(Any::String(raw_key)) = inner.get("blobKey") {
              push_svg(
                media_key,
                raw_key,
                inner.get("workspaceId").and_then(yjs_any_to_string),
                out,
              );
            }
          }
          _ => {}
        }
      }
    }
    _ => {}
  }
}

fn rewrite_text_doc_any_path(
  current: &mut Any,
  path: &[String],
  rewrite: &NativeReferenceRewrite,
  scope: Option<String>,
) -> Result<bool, String> {
  let Some((head, tail)) = path.split_first() else {
    return Err("text-doc reference path is empty".into());
  };
  match current {
    Any::Map(arc_map) => {
      let mut map = (**arc_map).clone();
      let cur_scope = map.get("workspaceId").and_then(yjs_any_to_string).or(scope);
      if tail.is_empty() {
        let raw = map
          .get(head.as_str())
          .and_then(yjs_any_to_string)
          .ok_or("text-doc blobKey is missing")?;
        let (prefix_ws, actual_key) = split_text_doc_blob_key(&raw);
        let actual_ws = prefix_ws.or(cur_scope);
        if actual_key != rewrite.expected_id || actual_ws != rewrite.expected_workspace_id {
          return Err("text-doc reference selector is stale".into());
        }
        match &rewrite.replacement {
          Some(target) => {
            let next_val = match &target.workspace_id {
              Some(ws) if raw.contains('/') && Uuid::parse_str(raw.split('/').next().unwrap_or("")).is_ok() => {
                format!("{ws}/{}", target.id)
              }
              _ => target.id.clone(),
            };
            map.insert(head.clone(), Any::String(next_val.into()));
            if let Some(ws) = &target.workspace_id {
              map.insert("workspaceId".to_string(), Any::String(ws.clone().into()));
            } else {
              map.remove("workspaceId");
            }
          }
          None => {
            map.remove(head.as_str());
            if map.len() == 1 && map.contains_key("workspaceId") {
              map.remove("workspaceId");
            }
          }
        }
        *arc_map = Arc::new(map);
        return Ok(true);
      }
      let Some(child) = map.get_mut(head.as_str()) else {
        return Err("text-doc reference path is stale".into());
      };
      let changed = rewrite_text_doc_any_path(child, tail, rewrite, cur_scope)?;
      *arc_map = Arc::new(map);
      Ok(changed)
    }
    Any::Array(arc_arr) => {
      let idx: usize = head
        .parse()
        .map_err(|_| "text-doc array index is invalid".to_string())?;
      let mut arr = arc_arr.to_vec();
      let Some(child) = arr.get_mut(idx) else {
        return Err("text-doc array index is out of bounds".into());
      };
      let changed = rewrite_text_doc_any_path(child, tail, rewrite, scope)?;
      *arc_arr = Arc::from(arr);
      Ok(changed)
    }
    _ => Err("text-doc reference container is malformed".into()),
  }
}

fn rewrite_text_doc_object_blob(
  txn: &mut yrs::TransactionMut<'_>,
  obj: &yrs::MapRef,
  path: &[String],
  rewrite: &NativeReferenceRewrite,
  inherited_scope: Option<String>,
) -> Result<(), String> {
  let Some((head, tail)) = path.split_first() else {
    return Err("text-doc reference path is empty".into());
  };
  let cur_scope = native_block_workspace(obj, txn).or(inherited_scope);
  if tail.is_empty() {
    let raw = match obj.get(txn, head.as_str()) {
      Some(yrs::Out::Any(Any::String(s))) => s.to_string(),
      _ => return Err("text-doc blobKey is missing".into()),
    };
    let (prefix_ws, actual_key) = split_text_doc_blob_key(&raw);
    let actual_ws = prefix_ws.or(cur_scope);
    if actual_key != rewrite.expected_id || actual_ws != rewrite.expected_workspace_id {
      return Err("text-doc reference selector is stale".into());
    }
    match &rewrite.replacement {
      Some(target) => {
        let next_val = match &target.workspace_id {
          Some(ws) if raw.contains('/') && Uuid::parse_str(raw.split('/').next().unwrap_or("")).is_ok() => {
            format!("{ws}/{}", target.id)
          }
          _ => target.id.clone(),
        };
        obj.insert(txn, head.as_str(), next_val.as_str());
        if let Some(ws) = &target.workspace_id {
          obj.insert(txn, "workspaceId", ws.as_str());
        } else {
          obj.remove(txn, "workspaceId");
        }
      }
      None => {
        obj.remove(txn, head.as_str());
        if obj.len(txn) == 1 && obj.contains_key(txn, "workspaceId") {
          obj.remove(txn, "workspaceId");
        }
      }
    }
    return Ok(());
  }
  match obj.get(txn, head.as_str()) {
    Some(yrs::Out::YMap(child)) => rewrite_text_doc_object_blob(txn, &child, tail, rewrite, cur_scope),
    Some(yrs::Out::Any(mut any)) => {
      rewrite_text_doc_any_path(&mut any, tail, rewrite, cur_scope)?;
      obj.insert(txn, head.as_str(), any);
      Ok(())
    }
    Some(yrs::Out::YArray(arr)) => {
      let (idx_str, rest) = tail.split_first().ok_or("text-doc array path is empty")?;
      let idx: u32 = idx_str
        .parse()
        .map_err(|_| "text-doc array index is invalid".to_string())?;
      match arr.get(txn, idx) {
        Some(yrs::Out::YMap(child)) => rewrite_text_doc_object_blob(txn, &child, rest, rewrite, cur_scope),
        Some(yrs::Out::Any(mut any)) => {
          rewrite_text_doc_any_path(&mut any, rest, rewrite, cur_scope)?;
          arr.remove(txn, idx);
          arr.insert(txn, idx, any);
          Ok(())
        }
        _ => Err("text-doc array target is missing".into()),
      }
    }
    _ => Err("text-doc reference path is stale".into()),
  }
}

fn rewrite_text_doc_meta_svg(
  txn: &mut yrs::TransactionMut<'_>,
  root: &yrs::MapRef,
  media_key: &str,
  rewrite: &NativeReferenceRewrite,
) -> Result<(), String> {
  let Some(yrs::Out::YMap(meta)) = root.get(txn, "meta") else {
    return Err("text-doc meta map is missing".into());
  };
  let Some(svg_val) = meta.get(txn, "svgImages") else {
    return Err("text-doc meta.svgImages is missing".into());
  };
  match svg_val {
    yrs::Out::YMap(svg_map) => match svg_map.get(txn, media_key) {
      Some(yrs::Out::Any(Any::String(raw))) => {
        let (actual_ws, actual_key) = split_text_doc_blob_key(&raw);
        if actual_key != rewrite.expected_id || actual_ws != rewrite.expected_workspace_id {
          return Err("text-doc svgImages selector is stale".into());
        }
        match &rewrite.replacement {
          Some(target) => {
            let next_val = match &target.workspace_id {
              Some(ws) => format!("{ws}/{}", target.id),
              None => target.id.clone(),
            };
            svg_map.insert(txn, media_key, next_val.as_str());
          }
          None => {
            svg_map.remove(txn, media_key);
          }
        }
        Ok(())
      }
      Some(yrs::Out::YMap(inner)) => rewrite_text_doc_object_blob(txn, &inner, &["blobKey".to_string()], rewrite, None),
      Some(yrs::Out::Any(Any::Map(arc_map))) => {
        let mut any = Any::Map(arc_map);
        rewrite_text_doc_any_path(&mut any, &["blobKey".to_string()], rewrite, None)?;
        svg_map.insert(txn, media_key, any);
        Ok(())
      }
      _ => Err("text-doc meta.svgImages entry is missing".into()),
    },
    yrs::Out::Any(Any::Map(arc_svg)) => {
      let mut svg_map = (*arc_svg).clone();
      let Some(entry) = svg_map.get_mut(media_key) else {
        return Err("text-doc meta.svgImages entry is missing".into());
      };
      match entry {
        Any::String(raw) => {
          let raw_str = raw.to_string();
          let (actual_ws, actual_key) = split_text_doc_blob_key(&raw_str);
          if actual_key != rewrite.expected_id || actual_ws != rewrite.expected_workspace_id {
            return Err("text-doc svgImages selector is stale".into());
          }
          match &rewrite.replacement {
            Some(target) => {
              let next_val = match &target.workspace_id {
                Some(ws) => format!("{ws}/{}", target.id),
                None => target.id.clone(),
              };
              *entry = Any::String(next_val.into());
            }
            None => {
              svg_map.remove(media_key);
            }
          }
        }
        Any::Map(_) => {
          rewrite_text_doc_any_path(entry, &["blobKey".to_string()], rewrite, None)?;
        }
        _ => return Err("text-doc meta.svgImages entry is malformed".into()),
      }
      meta.insert(txn, "svgImages", Any::Map(Arc::new(svg_map)));
      Ok(())
    }
    _ => Err("text-doc meta.svgImages is malformed".into()),
  }
}

/// Extract a deterministic block projection from a Yjs v1 snapshot.
///
/// Supports the currently emitted `sys:*`/`prop:*` keys and the older
/// unprefixed block fields in older snapshots.
#[instrument(skip(data))]
pub fn extract_blocks_from_yjs(data: &[u8]) -> Result<YjsBlockExtractResult, String> {
  if data.is_empty() {
    return Ok(YjsBlockExtractResult {
      blocks: Vec::new(),
      extraction_partial: false,
    });
  }

  let doc = Doc::new();
  let blocks_map = doc.get_or_insert_map("blocks");
  {
    let mut tx = doc.transact_mut();
    let update = Update::decode_v1(data).map_err(|e| e.to_string())?;
    tx.apply_update(update).map_err(|e| e.to_string())?;
  }

  fn get_block_string(block_map: &yrs::MapRef, txn: &yrs::TransactionMut<'_>, key: &str) -> Option<String> {
    let prefixed = format!("sys:{key}");
    block_map
      .get(txn, &prefixed)
      .or_else(|| block_map.get(txn, key))
      .and_then(|v| match v {
        yrs::Out::Any(yrs::Any::String(s)) => Some(s.to_string()),
        _ => None,
      })
  }

  fn get_text(block_map: &yrs::MapRef, txn: &yrs::TransactionMut<'_>, flavour: &str, partial: &mut bool) -> String {
    // The native page title is authored prose too, not a renderer property.
    let (prefixed, legacy) = if flavour == "myoxus:page" {
      ("prop:title", "title")
    } else {
      ("prop:text", "text")
    };
    let value = block_map.get(txn, prefixed).or_else(|| block_map.get(txn, legacy));
    match value {
      Some(yrs::Out::YText(text)) => {
        // Plain runs cannot establish equality of native embeds or attributes.
        // Retain useful prose, while reporting what this reading projection omits.
        *partial |= text.diff(txn, YChange::identity).iter().any(|run| {
          !matches!(&run.insert, yrs::Out::Any(Any::String(_)))
            || run.attributes.as_ref().is_some_and(|attributes| !attributes.is_empty())
        });
        text
          .diff(txn, YChange::identity)
          .iter()
          .filter_map(|run| match &run.insert {
            yrs::Out::Any(Any::String(text)) => Some(text.as_ref()),
            _ => None,
          })
          .collect()
      }
      // Older native blocks store plain text directly. Reading a complete
      // string loses no text attributes and must not reject canonical imports.
      Some(yrs::Out::Any(Any::String(text))) => text.to_string(),
      Some(_) => {
        *partial = true;
        String::new()
      }
      None => String::new(),
    }
  }

  let txn = doc.transact_mut();
  let mut blocks = Vec::new();
  // Nonempty CRDT state without native blocks is outside this prose projection.
  let mut partial = blocks_map.len(&txn) == 0 && !txn.state_vector().is_empty();

  for (id, value) in blocks_map.iter(&txn) {
    let yrs::Out::YMap(block_map) = value else {
      partial = true;
      continue;
    };

    let raw_flavour = get_block_string(&block_map, &txn, "flavour").unwrap_or_default();
    if raw_flavour.is_empty() {
      partial = true;
    }
    let children = block_map
      .get(&txn, "sys:children")
      .or_else(|| block_map.get(&txn, "children"));
    let children_ids = match children {
      Some(yrs::Out::YArray(children)) => children
        .iter(&txn)
        .filter_map(|child| match child {
          yrs::Out::Any(Any::String(id)) => Some(id.to_string()),
          _ => {
            partial = true;
            None
          }
        })
        .collect(),
      Some(_) => {
        partial = true;
        Vec::new()
      }
      None => Vec::new(),
    };

    blocks.push(YjsBlockInfo {
      id: id.to_string(),
      flavour: resolve_flavour(&raw_flavour).to_string(),
      text: match block_map.get(&txn, "prop:text").or_else(|| block_map.get(&txn, "text")) {
        Some(yrs::Out::YText(text)) => extract_formatted_text(&text, &txn),
        _ => String::new(),
      },
      plain_text: get_text(&block_map, &txn, resolve_flavour(&raw_flavour), &mut partial),
      children_ids,
    });
  }

  blocks.sort_by(|a, b| a.id.cmp(&b.id));
  debug!(block_count = blocks.len(), partial, "yjs block extraction complete");
  Ok(YjsBlockExtractResult {
    blocks,
    extraction_partial: partial,
  })
}

#[cfg(test)]
mod tests {
  use super::*;
  use yrs::{Map, MapPrelim};

  #[test]
  fn text_doc_blob_keys_normalize_uppercase_uuid_prefix_to_lowercase() {
    let ws = Uuid::parse_str("550e8400-e29b-41d4-a716-446655440000").unwrap();
    let other_ws = Uuid::parse_str("aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee").unwrap();
    let other_upper = other_ws.to_string().to_ascii_uppercase();

    let doc = Doc::new();
    {
      let root = doc.get_or_insert_map(crate::text_doc_guard::TEXT_DOC_ROOT_KEY);
      let mut txn = doc.transact_mut();
      let objects = root.insert(&mut txn, "objects", MapPrelim::default());
      let img = objects.insert(&mut txn, "img-1", MapPrelim::default());
      img.insert(&mut txn, "type", Any::String("image".into()));
      img.insert(
        &mut txn,
        "blobKey",
        Any::String(format!("{other_upper}/images/Hero.png").into()),
      );
    }

    let keys = document_blob_keys_from_doc(ws, &doc).expect("extract blob keys");
    assert_eq!(keys, vec![format!("{other_ws}/images/Hero.png")]);
  }

  #[test]
  fn text_doc_portable_asset_references_extract_rewrite_and_omit() {
    let ws = Uuid::new_v4();
    let other_ws = Uuid::new_v4();
    let target_ws = Uuid::new_v4();
    let doc = Doc::with_options(yrs::Options {
      offset_kind: yrs::OffsetKind::Utf16,
      ..Default::default()
    });
    {
      let root = doc.get_or_insert_map(crate::text_doc_guard::TEXT_DOC_ROOT_KEY);
      let mut txn = doc.transact_mut();
      let objects = root.insert(&mut txn, "objects", MapPrelim::default());
      let img = objects.insert(&mut txn, "img-1", MapPrelim::default());
      img.insert(&mut txn, "type", Any::String("image".into()));
      img.insert(&mut txn, "blobKey", Any::String("img/hero.png".into()));
      let meta = root.insert(&mut txn, "meta", MapPrelim::default());
      let svgs = meta.insert(&mut txn, "svgImages", MapPrelim::default());
      svgs.insert(
        &mut txn,
        "diagram.svg",
        Any::String(format!("{other_ws}/svg/diagram.svg").into()),
      );
    }
    let snapshot = doc.transact().encode_state_as_update_v1(&StateVector::default());
    let refs = extract_portable_asset_references(&snapshot).expect("extract word doc refs");
    assert_eq!(refs.len(), 2);
    let obj_ref = refs
      .iter()
      .find(
        |r| matches!(&r.position, NativeReferencePosition::TextDocObjectBlob { object_id, .. } if object_id == "img-1"),
      )
      .expect("obj ref");
    assert_eq!(obj_ref.source_key, "img/hero.png");
    let svg_ref = refs
      .iter()
      .find(
        |r| matches!(&r.position, NativeReferencePosition::TextDocMetaSvg { media_key } if media_key == "diagram.svg"),
      )
      .expect("svg ref");
    assert_eq!(svg_ref.raw_source_key, "svg/diagram.svg");
    assert_eq!(svg_ref.source_key, "svg/diagram.svg");
    assert_eq!(svg_ref.workspace_id.as_deref(), Some(other_ws.to_string().as_str()));

    let rewritten = rewrite_native_references(
      &snapshot,
      &[
        NativeReferenceRewrite {
          position: obj_ref.position.clone(),
          expected_id: obj_ref.raw_source_key.clone(),
          expected_workspace_id: None,
          replacement: Some(NativeReferenceReplacement {
            id: "copied/hero.png".into(),
            workspace_id: Some(target_ws.to_string()),
          }),
        },
        NativeReferenceRewrite {
          position: svg_ref.position.clone(),
          expected_id: svg_ref.raw_source_key.clone(),
          expected_workspace_id: Some(other_ws.to_string()),
          replacement: Some(NativeReferenceReplacement {
            id: "copied/diagram.svg".into(),
            workspace_id: Some(target_ws.to_string()),
          }),
        },
      ],
      42,
    )
    .expect("rewrite word doc refs");
    let after = extract_portable_asset_references(&rewritten.full_state).expect("re-extract");
    assert_eq!(after.len(), 2);
    assert!(after.iter().any(|r| r.source_key == "copied/hero.png"
      && r.workspace_id.as_deref() == Some(target_ws.to_string().as_str())));
    assert!(after.iter().any(
      |r| r.source_key == "copied/diagram.svg" && r.workspace_id.as_deref() == Some(target_ws.to_string().as_str())
    ));
    let keys = document_blob_keys(ws, &rewritten.full_state).expect("blob keys");
    assert!(keys.contains(&format!("{target_ws}/copied/hero.png")));
    assert!(keys.contains(&format!("{target_ws}/copied/diagram.svg")));
  }
}
