// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Lean, dependency-free Yjs schema guard and pure-Yjs extractor for
//! `myoxus:text-doc` collaborative Text documents.
//!
//! This module validates structure, shared-type safety (rejecting `Y.Xml*` and
//! subdocs so `restore_document_snapshot` remains lossless), and DoS/OOM bounds,
//! and extracts paragraph/table blocks and plain text purely from Yjs state
//! without depending on `craft-*` or SQLx.

use std::collections::{BTreeMap, HashMap, HashSet};

use thiserror::Error;
use yrs::types::text::YChange;
use yrs::updates::decoder::DecodeLimits;
use yrs::{Any, Array, Doc, Map, OffsetKind, Options, Out, ReadTxn, Text, Transact, Update};

use super::legacy_database::{yjs_any_to_string, yjs_out_to_json};
use super::references::{YjsBlockExtractResult, YjsBlockInfo};

/// Canonical Yjs root map name for native collaborative Text documents.
pub const TEXT_DOC_ROOT_KEY: &str = "myoxus:text-doc";

/// Active `myoxus:text-doc` schema version.
pub const TEXT_DOC_SCHEMA_VERSION: u32 = 1;

/// Maximum encoded Yjs update size accepted for `myoxus:text-doc` (32 MiB).
pub const TEXT_DOC_MAX_UPDATE_BYTES: usize = 32 * 1024 * 1024;

/// Structural bounds protecting server memory and CPU against hostile updates.
pub const TEXT_DOC_MAX_STORIES: usize = 8_192;
pub const TEXT_DOC_MAX_BLOCKS_PER_STORY: usize = 65_536;
pub const TEXT_DOC_MAX_TOTAL_BLOCKS: usize = 131_072;
pub const TEXT_DOC_MAX_TABLE_ROWS: usize = 32_767;
pub const TEXT_DOC_MAX_TABLE_COLS: usize = 63;
pub const TEXT_DOC_MAX_TABLE_DEPTH: usize = 18;
pub const TEXT_DOC_MAX_OBJECTS: usize = 131_072;
pub const TEXT_DOC_MAX_REVISIONS: usize = 65_536;
pub const TEXT_DOC_MAX_TEXT_BYTES: usize = 16 * 1024 * 1024;

/// Redacted validation or extraction failure for `myoxus:text-doc` Yjs payloads.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TextDocGuardError {
  #[error("text document Yjs update exceeds maximum allowed size")]
  ExceedsMaxBytes,
  #[error("invalid text document Yjs update")]
  InvalidUpdate,
  #[error("text document Yjs state has unresolved pending updates")]
  PendingDependencies,
  #[error("missing myoxus:text-doc root map")]
  MissingRoot,
  #[error("text document contains an unsupported Yjs shared type")]
  UnsupportedType,
  #[error("invalid text document Yjs structure: {0}")]
  InvalidStructure(&'static str),
  #[error("text document exceeds bounds: {0}")]
  BoundsExceeded(&'static str),
  #[error("comment-anchor write touched non-comment state: {0}")]
  CommentAnchorDeltaRejected(&'static str),
}

/// Kind of block inside a `myoxus:text-doc` story.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextDocBlockKind {
  Paragraph,
  Table,
}

impl TextDocBlockKind {
  pub fn flavour(self) -> &'static str {
    match self {
      Self::Paragraph => "myoxus:text-paragraph",
      Self::Table => "myoxus:text-table",
    }
  }
}

/// Pure-Yjs projection of one paragraph or table block inside a `myoxus:text-doc` story.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextDocExtractedBlock {
  pub id: String,
  pub story_id: String,
  pub order: String,
  pub kind: TextDocBlockKind,
  pub flavour: String,
  pub plain_text: String,
  pub final_text: String,
  pub children_ids: Vec<String>,
}

/// Result of extracting all stories and blocks from a `myoxus:text-doc` Yjs snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextDocExtractResult {
  pub blocks: Vec<TextDocExtractedBlock>,
  pub body_plain_text: String,
  pub body_final_text: String,
  pub all_stories_plain_text: String,
  pub extraction_partial: bool,
}

impl TextDocExtractResult {
  /// Convert into [`YjsBlockExtractResult`] for version-diff comparisons.
  #[must_use]
  pub fn to_yjs_blocks(&self) -> YjsBlockExtractResult {
    YjsBlockExtractResult {
      blocks: self
        .blocks
        .iter()
        .map(|block| YjsBlockInfo {
          id: block.id.clone(),
          flavour: block.flavour.clone(),
          text: block.final_text.clone(),
          plain_text: block.plain_text.clone(),
          children_ids: block.children_ids.clone(),
        })
        .collect(),
      extraction_partial: self.extraction_partial,
    }
  }
}

/// Returns `true` when `doc` contains a `myoxus:text-doc` root map, without mutating `doc`.
#[must_use]
pub fn has_text_doc_root(doc: &Doc) -> bool {
  let txn = doc.transact();
  txn.get_map(TEXT_DOC_ROOT_KEY).is_some()
}

fn new_utf16_doc() -> Doc {
  Doc::with_options(Options {
    offset_kind: OffsetKind::Utf16,
    ..Default::default()
  })
}

fn strict_decode_limits() -> DecodeLimits {
  DecodeLimits::default().with_reject_trailing_bytes(true)
}

/// Decode and validate a complete `myoxus:text-doc` Yjs v1 snapshot.
pub fn validate_text_doc_bytes(bytes: &[u8]) -> Result<(), TextDocGuardError> {
  if bytes.len() > TEXT_DOC_MAX_UPDATE_BYTES {
    return Err(TextDocGuardError::ExceedsMaxBytes);
  }
  let doc = new_utf16_doc();
  let update =
    Update::decode_v1_with_limits(bytes, &strict_decode_limits()).map_err(|_| TextDocGuardError::InvalidUpdate)?;
  {
    let mut txn = doc.transact_mut();
    txn.apply_update(update).map_err(|_| TextDocGuardError::InvalidUpdate)?;
  }
  validate_text_doc_doc(&doc)
}

/// Validate applying `delta` on top of `current_snapshot`, optionally enforcing
/// that only `CommentStart`/`CommentEnd` objects and their inline embeds changed.
pub fn validate_text_doc_update(
  current_snapshot: &[u8],
  delta: &[u8],
  comment_anchor_only: bool,
) -> Result<(), TextDocGuardError> {
  if current_snapshot.len() > TEXT_DOC_MAX_UPDATE_BYTES || delta.len() > TEXT_DOC_MAX_UPDATE_BYTES {
    return Err(TextDocGuardError::ExceedsMaxBytes);
  }

  let doc = new_utf16_doc();
  if !current_snapshot.is_empty() {
    let base = Update::decode_v1_with_limits(current_snapshot, &strict_decode_limits())
      .map_err(|_| TextDocGuardError::InvalidUpdate)?;
    let mut txn = doc.transact_mut();
    txn.apply_update(base).map_err(|_| TextDocGuardError::InvalidUpdate)?;
  }
  validate_text_doc_doc(&doc)?;

  let before_state = if comment_anchor_only {
    let (without_comments, comment_objects) = snapshot_without_comment_anchors(&doc)?;
    let (with_existing_comments, _) = snapshot_projection(&doc, Some(&HashSet::new()))?;
    Some((without_comments, comment_objects, with_existing_comments))
  } else {
    None
  };

  let inc =
    Update::decode_v1_with_limits(delta, &strict_decode_limits()).map_err(|_| TextDocGuardError::InvalidUpdate)?;
  {
    let mut txn = doc.transact_mut();
    txn.apply_update(inc).map_err(|_| TextDocGuardError::InvalidUpdate)?;
  }
  match validate_text_doc_doc(&doc) {
    Ok(()) => {}
    Err(TextDocGuardError::InvalidStructure("unexpected top-level Yjs root")) if comment_anchor_only => {
      return Err(TextDocGuardError::CommentAnchorDeltaRejected(
        "unexpected top-level Yjs root",
      ));
    }
    Err(err) => return Err(err),
  }

  if let Some((before_no_comments, before_comment_objects, before_with_existing)) = before_state {
    let (after_no_comments, after_comment_objects) = snapshot_without_comment_anchors(&doc)?;
    if before_no_comments != after_no_comments {
      return Err(TextDocGuardError::CommentAnchorDeltaRejected(
        "non-comment state was modified",
      ));
    }
    for (obj_id, before_obj) in &before_comment_objects {
      if after_comment_objects.get(obj_id) != Some(before_obj) {
        return Err(TextDocGuardError::CommentAnchorDeltaRejected(
          "existing comment anchor object was deleted or modified",
        ));
      }
    }
    let new_comment_ids: HashSet<String> = after_comment_objects
      .keys()
      .filter(|id| !before_comment_objects.contains_key(*id))
      .cloned()
      .collect();
    let (after_with_existing, _) = snapshot_projection(&doc, Some(&new_comment_ids))?;
    if before_with_existing != after_with_existing {
      return Err(TextDocGuardError::CommentAnchorDeltaRejected(
        "existing comment anchor embed was deleted or moved",
      ));
    }
  }
  Ok(())
}

/// Validate a materialized `yrs::Doc` holding a `myoxus:text-doc` root map without mutating it.
pub fn validate_text_doc_doc(doc: &Doc) -> Result<(), TextDocGuardError> {
  let txn = doc.transact();
  if txn.store().pending_update().is_some() || txn.store().pending_ds().is_some() {
    return Err(TextDocGuardError::PendingDependencies);
  }

  let Some(root) = txn.get_map(TEXT_DOC_ROOT_KEY) else {
    return Err(TextDocGuardError::MissingRoot);
  };

  // Ensure no root shared type introduces XmlFragment/XmlElement/XmlText/Subdoc
  // and reject any top-level root map/array/text other than `myoxus:text-doc`.
  if txn.subdocs().next().is_some() {
    return Err(TextDocGuardError::UnsupportedType);
  }
  for (name, root_ref) in txn.root_refs() {
    match root_ref {
      Out::YMap(_) | Out::YArray(_) | Out::YText(_) | Out::UndefinedRef(_) => {}
      _ => return Err(TextDocGuardError::UnsupportedType),
    }
    if name != TEXT_DOC_ROOT_KEY {
      return Err(TextDocGuardError::InvalidStructure("unexpected top-level Yjs root"));
    }
  }
  for (key, val) in root.iter(&txn) {
    if !matches!(key, "schemaVersion" | "meta" | "revisions" | "objects" | "stories") {
      validate_no_unsupported_nested(&val, &txn, 0)?;
      return Err(TextDocGuardError::InvalidStructure("unexpected text-doc root key"));
    }
  }
  validate_schema_version(&root, &txn)?;
  validate_meta_map(&root, &txn)?;
  validate_revisions_map(&root, &txn)?;
  let objects_map = validate_objects_map(&root, &txn)?;
  validate_stories_map(&root, &objects_map, &txn)?;

  Ok(())
}

fn validate_schema_version<T: ReadTxn>(root: &yrs::MapRef, txn: &T) -> Result<(), TextDocGuardError> {
  match root.get(txn, "schemaVersion") {
    Some(Out::Any(Any::Number(v)))
      if v.as_f64() == Some(f64::from(TEXT_DOC_SCHEMA_VERSION))
        || v.as_i64() == Some(i64::from(TEXT_DOC_SCHEMA_VERSION)) =>
    {
      Ok(())
    }
    Some(Out::Any(Any::BigInt(v))) if v == i64::from(TEXT_DOC_SCHEMA_VERSION) => Ok(()),
    _ => Err(TextDocGuardError::InvalidStructure("schemaVersion must equal 1")),
  }
}

fn validate_no_unsupported_nested<T: ReadTxn>(out: &Out, txn: &T, depth: usize) -> Result<(), TextDocGuardError> {
  if depth > 64 {
    return Err(TextDocGuardError::BoundsExceeded("nesting depth"));
  }
  match out {
    Out::Any(_) => Ok(()),
    Out::YMap(map) => {
      for (_, v) in map.iter(txn) {
        validate_no_unsupported_nested(&v, txn, depth + 1)?;
      }
      Ok(())
    }
    Out::YArray(arr) => {
      for v in arr.iter(txn) {
        validate_no_unsupported_nested(&v, txn, depth + 1)?;
      }
      Ok(())
    }
    Out::YText(text) => {
      for chunk in text.diff(txn, YChange::identity) {
        match chunk.insert {
          Out::Any(_) => {}
          _ => return Err(TextDocGuardError::UnsupportedType),
        }
      }
      Ok(())
    }
    _ => Err(TextDocGuardError::UnsupportedType),
  }
}

fn validate_meta_map<T: ReadTxn>(root: &yrs::MapRef, txn: &T) -> Result<(), TextDocGuardError> {
  let Some(Out::YMap(meta)) = root.get(txn, "meta") else {
    return Err(TextDocGuardError::InvalidStructure("meta must be a Y.Map"));
  };
  for (key, value) in meta.iter(txn) {
    validate_no_unsupported_nested(&value, txn, 0)?;
    if key == "svgImages" {
      match value {
        Out::YMap(svg_map) => {
          for (_, target) in svg_map.iter(txn) {
            validate_svg_pointer(&target, txn)?;
          }
        }
        Out::Any(Any::Map(svg_map)) => {
          for target in svg_map.values() {
            validate_svg_pointer_any(target)?;
          }
        }
        _ => return Err(TextDocGuardError::InvalidStructure("meta.svgImages must be a map")),
      }
    }
  }
  Ok(())
}

fn validate_svg_pointer<T: ReadTxn>(out: &Out, txn: &T) -> Result<(), TextDocGuardError> {
  match out {
    Out::Any(any) => validate_svg_pointer_any(any),
    Out::YMap(map) => match map.get(txn, "blobKey") {
      Some(Out::Any(Any::String(s))) => reject_raw_svg_markup(s.as_ref()),
      _ => Err(TextDocGuardError::InvalidStructure("svgImages entry missing blobKey")),
    },
    _ => Err(TextDocGuardError::InvalidStructure(
      "svgImages entry must be a string pointer",
    )),
  }
}

fn validate_svg_pointer_any(any: &Any) -> Result<(), TextDocGuardError> {
  match any {
    Any::String(s) => reject_raw_svg_markup(s.as_ref()),
    Any::Map(m) => match m.get("blobKey") {
      Some(Any::String(s)) => reject_raw_svg_markup(s.as_ref()),
      _ => Err(TextDocGuardError::InvalidStructure("svgImages entry missing blobKey")),
    },
    _ => Err(TextDocGuardError::InvalidStructure(
      "svgImages entry must be a string pointer",
    )),
  }
}

fn reject_raw_svg_markup(value: &str) -> Result<(), TextDocGuardError> {
  let trimmed = value.trim_start();
  if trimmed.starts_with("<svg") || trimmed.starts_with("<?xml") || trimmed.contains('<') {
    return Err(TextDocGuardError::InvalidStructure(
      "meta.svgImages must contain blob pointers only, never raw SVG XML",
    ));
  }
  Ok(())
}

fn validate_revisions_map<T: ReadTxn>(root: &yrs::MapRef, txn: &T) -> Result<(), TextDocGuardError> {
  let Some(Out::YMap(revisions)) = root.get(txn, "revisions") else {
    return Err(TextDocGuardError::InvalidStructure("revisions must be a Y.Map"));
  };
  let mut count = 0usize;
  for (rev_id, value) in revisions.iter(txn) {
    count += 1;
    if count > TEXT_DOC_MAX_REVISIONS {
      return Err(TextDocGuardError::BoundsExceeded("revisions"));
    }
    if rev_id.trim().is_empty() {
      return Err(TextDocGuardError::InvalidStructure("empty revision id"));
    }
    match &value {
      Out::Any(Any::Map(_)) | Out::YMap(_) => validate_no_unsupported_nested(&value, txn, 0)?,
      _ => return Err(TextDocGuardError::InvalidStructure("revision entry must be a map")),
    }
  }
  Ok(())
}

fn validate_objects_map<T: ReadTxn>(root: &yrs::MapRef, txn: &T) -> Result<yrs::MapRef, TextDocGuardError> {
  let Some(Out::YMap(objects)) = root.get(txn, "objects") else {
    return Err(TextDocGuardError::InvalidStructure("objects must be a Y.Map"));
  };
  let mut count = 0usize;
  for (obj_id, value) in objects.iter(txn) {
    count += 1;
    if count > TEXT_DOC_MAX_OBJECTS {
      return Err(TextDocGuardError::BoundsExceeded("objects"));
    }
    if obj_id.trim().is_empty() {
      return Err(TextDocGuardError::InvalidStructure("empty object id"));
    }
    let Out::YMap(obj_map) = value else {
      return Err(TextDocGuardError::InvalidStructure("object entry must be a Y.Map"));
    };
    validate_no_unsupported_nested(&Out::YMap(obj_map.clone()), txn, 0)?;
    match obj_map.get(txn, "type") {
      Some(Out::Any(Any::String(kind))) if !kind.trim().is_empty() => {}
      _ => return Err(TextDocGuardError::InvalidStructure("object missing non-empty type")),
    }
    if obj_map.get(txn, "svgXml").is_some() {
      return Err(TextDocGuardError::InvalidStructure(
        "objects must never embed raw svgXml",
      ));
    }
  }
  Ok(objects)
}

fn validate_stories_map<T: ReadTxn>(
  root: &yrs::MapRef,
  objects: &yrs::MapRef,
  txn: &T,
) -> Result<(), TextDocGuardError> {
  let Some(Out::YMap(stories)) = root.get(txn, "stories") else {
    return Err(TextDocGuardError::InvalidStructure("stories must be a Y.Map"));
  };
  if stories.len(txn) as usize > TEXT_DOC_MAX_STORIES {
    return Err(TextDocGuardError::BoundsExceeded("stories"));
  }
  let mut body_present = false;
  let mut total_blocks = 0usize;
  let mut total_text_bytes = 0usize;
  let mut cell_story_edges: HashMap<String, Vec<String>> = HashMap::new();
  let mut claimed_cell_stories: HashSet<String> = HashSet::new();

  for (story_id, story_out) in stories.iter(txn) {
    if story_id == "body" {
      body_present = true;
    }
    let Out::YMap(story_map) = story_out else {
      return Err(TextDocGuardError::InvalidStructure("story must be a Y.Map"));
    };
    for (k, v) in story_map.iter(txn) {
      if !matches!(k, "kind" | "partBody" | "blocks") {
        validate_no_unsupported_nested(&v, txn, 0)?;
      }
    }
    match story_map.get(txn, "kind") {
      Some(Out::Any(Any::String(kind)))
        if matches!(
          kind.as_ref(),
          "body" | "header" | "footer" | "footnote" | "endnote" | "textbox" | "cell"
        ) => {}
      _ => return Err(TextDocGuardError::InvalidStructure("invalid story kind")),
    }
    if let Some(part_body) = story_map.get(txn, "partBody") {
      match part_body {
        Out::Any(Any::Map(_)) | Out::YMap(_) => validate_no_unsupported_nested(&part_body, txn, 0)?,
        _ => return Err(TextDocGuardError::InvalidStructure("story.partBody must be a map")),
      }
    }
    let Some(Out::YMap(blocks)) = story_map.get(txn, "blocks") else {
      return Err(TextDocGuardError::InvalidStructure("story.blocks must be a Y.Map"));
    };
    let story_block_count = blocks.len(txn) as usize;
    if story_block_count > TEXT_DOC_MAX_BLOCKS_PER_STORY {
      return Err(TextDocGuardError::BoundsExceeded("blocks per story"));
    }
    total_blocks = total_blocks.saturating_add(story_block_count);
    if total_blocks > TEXT_DOC_MAX_TOTAL_BLOCKS {
      return Err(TextDocGuardError::BoundsExceeded("total blocks"));
    }

    for (block_id, block_out) in blocks.iter(txn) {
      if block_id.trim().is_empty() {
        return Err(TextDocGuardError::InvalidStructure("empty block id"));
      }
      let Out::YMap(block_map) = block_out else {
        return Err(TextDocGuardError::InvalidStructure("block must be a Y.Map"));
      };
      match block_map.get(txn, "order") {
        Some(Out::Any(Any::String(ord))) if !ord.is_empty() => {}
        _ => return Err(TextDocGuardError::InvalidStructure("block missing order key")),
      }
      match block_map.get(txn, "kind") {
        Some(Out::Any(Any::String(k))) if k.as_ref() == "para" => {
          validate_para_block(&block_map, objects, txn, &mut total_text_bytes)?;
        }
        Some(Out::Any(Any::String(k))) if k.as_ref() == "table" => {
          let edges = validate_table_block(&block_map, &stories, &mut claimed_cell_stories, txn)?;
          if !edges.is_empty() {
            cell_story_edges.entry(story_id.to_string()).or_default().extend(edges);
          }
        }
        _ => return Err(TextDocGuardError::InvalidStructure("block kind must be para or table")),
      }
    }
  }

  if !body_present {
    return Err(TextDocGuardError::InvalidStructure("missing body story"));
  }

  // Verify nested table depth <= TEXT_DOC_MAX_TABLE_DEPTH and cycle freedom.
  enum DfsStep<'a> {
    Enter(&'a str, usize),
    Exit(&'a str),
  }

  let mut verified_max_depth: HashMap<&str, usize> = HashMap::new();
  for start_story in cell_story_edges.keys() {
    if verified_max_depth.contains_key(start_story.as_str()) {
      continue;
    }
    let mut stack: Vec<DfsStep<'_>> = vec![DfsStep::Enter(start_story.as_str(), 0)];
    let mut active: HashSet<&str> = HashSet::new();
    while let Some(step) = stack.pop() {
      match step {
        DfsStep::Enter(node, depth) => {
          if depth > TEXT_DOC_MAX_TABLE_DEPTH {
            return Err(TextDocGuardError::BoundsExceeded("table nesting depth"));
          }
          if let Some(&cached_height) = verified_max_depth.get(node) {
            if depth.saturating_add(cached_height) > TEXT_DOC_MAX_TABLE_DEPTH {
              return Err(TextDocGuardError::BoundsExceeded("table nesting depth"));
            }
            continue;
          }
          if !active.insert(node) {
            return Err(TextDocGuardError::InvalidStructure("cyclic table cell story reference"));
          }
          stack.push(DfsStep::Exit(node));
          if let Some(children) = cell_story_edges.get(node) {
            for child in children {
              if active.contains(child.as_str()) {
                return Err(TextDocGuardError::InvalidStructure("cyclic table cell story reference"));
              }
              stack.push(DfsStep::Enter(child.as_str(), depth + 1));
            }
          }
        }
        DfsStep::Exit(node) => {
          active.remove(node);
          let mut max_child = 0usize;
          if let Some(children) = cell_story_edges.get(node) {
            for child in children {
              let child_h = verified_max_depth.get(child.as_str()).copied().unwrap_or(0);
              max_child = max_child.max(1 + child_h);
            }
          }
          verified_max_depth.insert(node, max_child);
        }
      }
    }
  }

  Ok(())
}

fn validate_para_block<T: ReadTxn>(
  block_map: &yrs::MapRef,
  _objects: &yrs::MapRef,
  txn: &T,
  total_text_bytes: &mut usize,
) -> Result<(), TextDocGuardError> {
  for (k, v) in block_map.iter(txn) {
    if !matches!(k, "order" | "kind" | "props" | "mark" | "section" | "text") {
      validate_no_unsupported_nested(&v, txn, 0)?;
    }
  }
  for optional_map in ["props", "mark", "section"] {
    if let Some(val) = block_map.get(txn, optional_map) {
      match val {
        Out::Any(Any::Map(_)) | Out::YMap(_) => validate_no_unsupported_nested(&val, txn, 0)?,
        _ => {
          return Err(TextDocGuardError::InvalidStructure(
            "para property payload must be a map",
          ));
        }
      }
    }
  }
  let Some(Out::YText(text)) = block_map.get(txn, "text") else {
    return Err(TextDocGuardError::InvalidStructure("para.text must be a Y.Text"));
  };
  for chunk in text.diff(txn, YChange::identity) {
    match chunk.insert {
      Out::Any(Any::String(s)) => {
        *total_text_bytes = total_text_bytes.saturating_add(s.len());
        if *total_text_bytes > TEXT_DOC_MAX_TEXT_BYTES {
          return Err(TextDocGuardError::BoundsExceeded("total text bytes"));
        }
      }
      Out::Any(Any::Map(embed)) => {
        if embed.contains_key("objId") {
          if !matches!(embed.get("objId"), Some(Any::String(_))) {
            return Err(TextDocGuardError::InvalidStructure("embed objId must be a string"));
          }
        } else if embed.get("kind").and_then(yjs_any_to_string).as_deref() == Some("break") {
          let break_type = embed.get("breakType").and_then(yjs_any_to_string);
          if !matches!(break_type.as_deref(), Some("page" | "column")) {
            return Err(TextDocGuardError::InvalidStructure("invalid break embed breakType"));
          }
        } else {
          return Err(TextDocGuardError::InvalidStructure("unsupported Y.Text embed"));
        }
      }
      Out::Any(_) => return Err(TextDocGuardError::InvalidStructure("unexpected Y.Text embed type")),
      _ => return Err(TextDocGuardError::UnsupportedType),
    }
  }
  Ok(())
}

fn validate_table_block<T: ReadTxn>(
  block_map: &yrs::MapRef,
  stories: &yrs::MapRef,
  claimed_cell_stories: &mut HashSet<String>,
  txn: &T,
) -> Result<Vec<String>, TextDocGuardError> {
  for (k, v) in block_map.iter(txn) {
    if !matches!(
      k,
      "order" | "kind" | "props" | "controls" | "gridCols" | "rows" | "cells"
    ) {
      validate_no_unsupported_nested(&v, txn, 0)?;
    }
  }
  for optional_map in ["props", "controls"] {
    if let Some(val) = block_map.get(txn, optional_map) {
      match val {
        Out::Any(Any::Map(_)) | Out::YMap(_) => validate_no_unsupported_nested(&val, txn, 0)?,
        _ => {
          return Err(TextDocGuardError::InvalidStructure(
            "table property payload must be a map",
          ));
        }
      }
    }
  }

  let Some(Out::YMap(grid_cols)) = block_map.get(txn, "gridCols") else {
    return Err(TextDocGuardError::InvalidStructure("table.gridCols must be a Y.Map"));
  };
  if grid_cols.len(txn) as usize > TEXT_DOC_MAX_TABLE_COLS {
    return Err(TextDocGuardError::BoundsExceeded("table columns"));
  }
  let mut col_ids = HashSet::new();
  for (col_id, col_out) in grid_cols.iter(txn) {
    col_ids.insert(col_id.to_string());
    validate_no_unsupported_nested(&col_out, txn, 0)?;
    match col_out {
      Out::Any(Any::Map(m)) => {
        if !matches!(m.get("order"), Some(Any::String(_))) {
          return Err(TextDocGuardError::InvalidStructure("gridCol missing order"));
        }
      }
      Out::YMap(m) => {
        if !matches!(m.get(txn, "order"), Some(Out::Any(Any::String(_)))) {
          return Err(TextDocGuardError::InvalidStructure("gridCol missing order"));
        }
      }
      _ => return Err(TextDocGuardError::InvalidStructure("gridCol must be a map")),
    }
  }

  let Some(Out::YMap(rows)) = block_map.get(txn, "rows") else {
    return Err(TextDocGuardError::InvalidStructure("table.rows must be a Y.Map"));
  };
  if rows.len(txn) as usize > TEXT_DOC_MAX_TABLE_ROWS {
    return Err(TextDocGuardError::BoundsExceeded("table rows"));
  }
  let mut row_ids = HashSet::new();
  for (row_id, row_out) in rows.iter(txn) {
    row_ids.insert(row_id.to_string());
    validate_no_unsupported_nested(&row_out, txn, 0)?;
    match row_out {
      Out::Any(Any::Map(m)) => {
        if !matches!(m.get("order"), Some(Any::String(_))) {
          return Err(TextDocGuardError::InvalidStructure("row missing order"));
        }
      }
      Out::YMap(m) => {
        if !matches!(m.get(txn, "order"), Some(Out::Any(Any::String(_)))) {
          return Err(TextDocGuardError::InvalidStructure("row missing order"));
        }
      }
      _ => return Err(TextDocGuardError::InvalidStructure("row must be a map")),
    }
  }

  let Some(Out::YMap(cells)) = block_map.get(txn, "cells") else {
    return Err(TextDocGuardError::InvalidStructure("table.cells must be a Y.Map"));
  };
  let cell_count = cells.len(txn) as usize;
  let max_cells_for_grid = row_ids.len().saturating_mul(col_ids.len());
  if cell_count > max_cells_for_grid || cell_count > TEXT_DOC_MAX_TOTAL_BLOCKS {
    return Err(TextDocGuardError::BoundsExceeded("table cells"));
  }
  let mut seen_positions: HashSet<(String, String)> = HashSet::with_capacity(cell_count);
  let mut cell_stories = Vec::with_capacity(cell_count);
  for (_cell_key, cell_out) in cells.iter(txn) {
    validate_no_unsupported_nested(&cell_out, txn, 0)?;
    let (row_id, start_col_id, end_col_id, vmerge, story_id) = match cell_out {
      Out::YMap(cell) => (
        get_map_str(&cell, txn, "rowId"),
        get_map_str(&cell, txn, "startColId"),
        get_map_str(&cell, txn, "endColId"),
        get_map_str(&cell, txn, "vmerge"),
        get_map_str(&cell, txn, "storyId"),
      ),
      Out::Any(Any::Map(cell)) => (
        cell.get("rowId").and_then(yjs_any_to_string),
        cell.get("startColId").and_then(yjs_any_to_string),
        cell.get("endColId").and_then(yjs_any_to_string),
        cell.get("vmerge").and_then(yjs_any_to_string),
        cell.get("storyId").and_then(yjs_any_to_string),
      ),
      _ => return Err(TextDocGuardError::InvalidStructure("cell must be a map")),
    };
    let Some(row_id) = row_id else {
      return Err(TextDocGuardError::InvalidStructure("cell missing rowId"));
    };
    let Some(start_col_id) = start_col_id else {
      return Err(TextDocGuardError::InvalidStructure("cell missing startColId"));
    };
    let Some(end_col_id) = end_col_id else {
      return Err(TextDocGuardError::InvalidStructure("cell missing endColId"));
    };
    if !row_ids.contains(&row_id) || !col_ids.contains(&start_col_id) || !col_ids.contains(&end_col_id) {
      return Err(TextDocGuardError::InvalidStructure(
        "cell references unknown row or column",
      ));
    }
    if !seen_positions.insert((row_id, start_col_id)) {
      return Err(TextDocGuardError::InvalidStructure("duplicate table cell position"));
    }
    if !matches!(vmerge.as_deref(), Some("none" | "restart" | "continue")) {
      return Err(TextDocGuardError::InvalidStructure("cell invalid vmerge"));
    }
    let Some(story_id) = story_id else {
      return Err(TextDocGuardError::InvalidStructure("cell missing storyId"));
    };
    if stories.get(txn, &story_id).is_none() {
      return Err(TextDocGuardError::InvalidStructure("cell references missing story"));
    }
    if !claimed_cell_stories.insert(story_id.clone()) {
      return Err(TextDocGuardError::InvalidStructure(
        "cell story already claimed by another cell",
      ));
    }
    cell_stories.push(story_id);
  }

  Ok(cell_stories)
}

fn get_map_str<T: ReadTxn>(map: &yrs::MapRef, txn: &T, key: &str) -> Option<String> {
  match map.get(txn, key) {
    Some(Out::Any(Any::String(s))) => Some(s.to_string()),
    _ => None,
  }
}

/// Canonical projection of a `myoxus:text-doc` state excluding `CommentStart`/`CommentEnd`
/// objects and their `{ objId }` inline embeds, used to verify `CommentAnchor`-only deltas.
fn snapshot_without_comment_anchors(
  doc: &Doc,
) -> Result<(serde_json::Value, BTreeMap<String, serde_json::Value>), TextDocGuardError> {
  snapshot_projection(doc, None)
}

/// Project `myoxus:text-doc` state while stripping either all comment anchors (`strip_ids == None`)
/// or a specific set of comment object IDs (`strip_ids == Some(ids)`), coalescing adjacent `String`
/// runs that share identical attributes after anchor removal.
fn snapshot_projection(
  doc: &Doc,
  strip_ids: Option<&HashSet<String>>,
) -> Result<(serde_json::Value, BTreeMap<String, serde_json::Value>), TextDocGuardError> {
  let txn = doc.transact();
  if txn.subdocs().next().is_some() {
    return Err(TextDocGuardError::UnsupportedType);
  }
  for (name, root_ref) in txn.root_refs() {
    match root_ref {
      Out::YMap(_) | Out::YArray(_) | Out::YText(_) | Out::UndefinedRef(_) => {}
      _ => return Err(TextDocGuardError::UnsupportedType),
    }
    if name != TEXT_DOC_ROOT_KEY {
      return Err(TextDocGuardError::CommentAnchorDeltaRejected(
        "unexpected top-level Yjs root",
      ));
    }
  }
  let Some(root) = txn.get_map(TEXT_DOC_ROOT_KEY) else {
    return Err(TextDocGuardError::MissingRoot);
  };

  for (key, _) in root.iter(&txn) {
    if !matches!(key, "schemaVersion" | "meta" | "revisions" | "objects" | "stories") {
      return Err(TextDocGuardError::CommentAnchorDeltaRejected(
        "unexpected text-doc root key",
      ));
    }
  }

  let mut comment_objects: BTreeMap<String, serde_json::Value> = BTreeMap::new();
  if let Some(Out::YMap(objects)) = root.get(&txn, "objects") {
    for (obj_id, obj_out) in objects.iter(&txn) {
      if let Out::YMap(obj_map) = &obj_out {
        let kind = get_map_str(obj_map, &txn, "type");
        if matches!(kind.as_deref(), Some("commentStart" | "commentEnd")) {
          comment_objects.insert(obj_id.to_string(), yjs_out_to_json(obj_out, &txn));
        }
      }
    }
  }

  let mut filtered_objects = serde_json::Map::new();
  if let Some(Out::YMap(objects)) = root.get(&txn, "objects") {
    for (obj_id, obj_out) in objects.iter(&txn) {
      let should_strip = match strip_ids {
        None => comment_objects.contains_key(obj_id),
        Some(ids) => ids.contains(obj_id),
      };
      if should_strip {
        continue;
      }
      filtered_objects.insert(obj_id.to_string(), yjs_out_to_json(obj_out, &txn));
    }
  }

  let mut root_json = serde_json::Map::new();
  if let Some(sv) = root.get(&txn, "schemaVersion") {
    root_json.insert("schemaVersion".into(), yjs_out_to_json(sv, &txn));
  }
  if let Some(meta) = root.get(&txn, "meta") {
    root_json.insert("meta".into(), yjs_out_to_json(meta, &txn));
  }
  if let Some(revisions) = root.get(&txn, "revisions") {
    root_json.insert("revisions".into(), yjs_out_to_json(revisions, &txn));
  }
  root_json.insert("objects".into(), serde_json::Value::Object(filtered_objects));

  let mut stories_json = serde_json::Map::new();
  if let Some(Out::YMap(stories)) = root.get(&txn, "stories") {
    let mut sorted_stories: Vec<_> = stories.iter(&txn).collect();
    sorted_stories.sort_by(|a, b| a.0.cmp(b.0));
    for (story_id, story_out) in sorted_stories {
      let Out::YMap(story_map) = story_out else {
        continue;
      };
      let mut story_obj = match yjs_out_to_json(Out::YMap(story_map.clone()), &txn) {
        serde_json::Value::Object(map) => map,
        _ => serde_json::Map::new(),
      };
      let mut blocks_obj = serde_json::Map::new();
      if let Some(Out::YMap(blocks)) = story_map.get(&txn, "blocks") {
        let mut sorted_blocks: Vec<_> = blocks.iter(&txn).collect();
        sorted_blocks.sort_by(|a, b| a.0.cmp(b.0));
        for (block_id, block_out) in sorted_blocks {
          let Out::YMap(block_map) = block_out else {
            continue;
          };
          let mut block_json = match yjs_out_to_json(Out::YMap(block_map.clone()), &txn) {
            serde_json::Value::Object(map) => map,
            _ => serde_json::Map::new(),
          };
          if let Some(Out::YText(text)) = block_map.get(&txn, "text") {
            let mut filtered_runs: Vec<serde_json::Value> = Vec::new();
            for chunk in text.diff(&txn, YChange::identity) {
              if let Out::Any(Any::Map(embed)) = &chunk.insert
                && let Some(Any::String(obj_id)) = embed.get("objId")
              {
                let should_strip = match strip_ids {
                  None => comment_objects.contains_key(obj_id.as_ref()),
                  Some(ids) => ids.contains(obj_id.as_ref()),
                };
                if should_strip {
                  continue;
                }
              }
              let val = yjs_out_to_json(chunk.insert, &txn);
              let attrs_val = match chunk.attributes {
                Some(a) if !a.is_empty() => serde_json::Value::Object(
                  a.iter()
                    .map(|(k, v)| (k.to_string(), yjs_out_to_json(Out::Any(v.clone()), &txn)))
                    .collect::<serde_json::Map<_, _>>(),
                ),
                _ => serde_json::Value::Null,
              };
              if let serde_json::Value::String(s) = &val
                && let Some(serde_json::Value::Object(prev)) = filtered_runs.last_mut()
                && prev.get("attrs") == Some(&attrs_val)
                && let Some(serde_json::Value::String(prev_s)) = prev.get_mut("insert")
              {
                prev_s.push_str(s);
                continue;
              }
              filtered_runs.push(serde_json::json!({ "insert": val, "attrs": attrs_val }));
            }
            block_json.insert("text".into(), serde_json::Value::Array(filtered_runs));
          }
          blocks_obj.insert(block_id.to_string(), serde_json::Value::Object(block_json));
        }
      }
      story_obj.insert("blocks".into(), serde_json::Value::Object(blocks_obj));
      stories_json.insert(story_id.to_string(), serde_json::Value::Object(story_obj));
    }
  }
  root_json.insert("stories".into(), serde_json::Value::Object(stories_json));
  Ok((serde_json::Value::Object(root_json), comment_objects))
}

/// Extract ordered paragraph/table blocks and text from a `myoxus:text-doc` Yjs v1 snapshot.
pub fn extract_text_doc_blocks(bytes: &[u8]) -> Result<TextDocExtractResult, TextDocGuardError> {
  if bytes.len() > TEXT_DOC_MAX_UPDATE_BYTES {
    return Err(TextDocGuardError::ExceedsMaxBytes);
  }
  let doc = new_utf16_doc();
  if !bytes.is_empty() {
    let update =
      Update::decode_v1_with_limits(bytes, &strict_decode_limits()).map_err(|_| TextDocGuardError::InvalidUpdate)?;
    let mut txn = doc.transact_mut();
    txn.apply_update(update).map_err(|_| TextDocGuardError::InvalidUpdate)?;
  }
  extract_text_doc_blocks_from_doc(&doc)
}

/// Extract ordered paragraph/table blocks and text from an open `yrs::Doc` without mutating it.
pub fn extract_text_doc_blocks_from_doc(doc: &Doc) -> Result<TextDocExtractResult, TextDocGuardError> {
  validate_text_doc_doc(doc)?;
  let txn = doc.transact();
  let Some(root) = txn.get_map(TEXT_DOC_ROOT_KEY) else {
    return Err(TextDocGuardError::MissingRoot);
  };
  let Some(Out::YMap(stories)) = root.get(&txn, "stories") else {
    return Err(TextDocGuardError::InvalidStructure("stories must be a Y.Map"));
  };
  let Some(Out::YMap(objects)) = root.get(&txn, "objects") else {
    return Err(TextDocGuardError::InvalidStructure("objects must be a Y.Map"));
  };

  let mut story_ids: Vec<(String, String)> = Vec::new();
  for (story_id, story_out) in stories.iter(&txn) {
    if let Out::YMap(story_map) = story_out {
      let kind = get_map_str(&story_map, &txn, "kind").unwrap_or_default();
      if kind != "cell" {
        story_ids.push((story_id.to_string(), kind));
      }
    }
  }
  story_ids.sort_by(|a, b| story_sort_key(&a.0, &a.1).cmp(&story_sort_key(&b.0, &b.1)));

  let mut extracted_blocks = Vec::new();
  let mut body_plain_parts = Vec::new();
  let mut body_final_parts = Vec::new();
  let mut all_plain_parts = Vec::new();
  let mut partial = false;
  let mut budget = ExtractBudget::default();

  for (story_id, story_kind) in &story_ids {
    let Some(Out::YMap(story_map)) = stories.get(&txn, story_id) else {
      continue;
    };
    let (story_plain, story_final) = extract_story_blocks(
      story_id,
      story_kind,
      &story_map,
      &stories,
      &objects,
      &txn,
      &mut extracted_blocks,
      &mut partial,
      0,
      &mut budget,
    );
    if story_id == "body" {
      if !story_plain.is_empty() {
        body_plain_parts.push(story_plain.clone());
      }
      if !story_final.is_empty() {
        body_final_parts.push(story_final);
      }
    }
    if !story_plain.is_empty() {
      all_plain_parts.push(story_plain);
    }
  }

  Ok(TextDocExtractResult {
    blocks: extracted_blocks,
    body_plain_text: body_plain_parts.join("\n"),
    body_final_text: body_final_parts.join("\n"),
    all_stories_plain_text: all_plain_parts.join("\n"),
    extraction_partial: partial,
  })
}

/// Pure-Yjs full-document plain-text extractor (body, headers/footers, notes, text boxes, tables)
/// for Search, Copilot/RAG, and previews.
pub fn extract_text_doc_plain_text_from_doc(doc: &Doc) -> Result<String, TextDocGuardError> {
  Ok(extract_text_doc_blocks_from_doc(doc)?.all_stories_plain_text)
}

fn story_sort_key<'a>(story_id: &'a str, kind: &'a str) -> (u8, &'a str) {
  let rank = match kind {
    "body" => 0,
    "header" => 1,
    "footer" => 2,
    "footnote" => 3,
    "endnote" => 4,
    "textbox" => 5,
    "cell" => 6,
    _ => 7,
  };
  (rank, story_id)
}

#[derive(Default)]
struct ExtractBudget {
  active_stories: HashSet<String>,
  visited_cell_stories: HashSet<String>,
  output_bytes: usize,
  steps: usize,
}

impl ExtractBudget {
  fn charge_output(&mut self, bytes: usize) -> bool {
    self.output_bytes = self.output_bytes.saturating_add(bytes);
    self.output_bytes <= TEXT_DOC_MAX_TEXT_BYTES
  }

  fn step(&mut self) -> bool {
    self.steps = self.steps.saturating_add(1);
    self.steps <= TEXT_DOC_MAX_TOTAL_BLOCKS.saturating_mul(2)
  }
}

#[allow(clippy::too_many_arguments)]
fn extract_story_blocks<T: ReadTxn>(
  story_id: &str,
  story_kind: &str,
  story_map: &yrs::MapRef,
  stories: &yrs::MapRef,
  objects: &yrs::MapRef,
  txn: &T,
  out_blocks: &mut Vec<TextDocExtractedBlock>,
  partial: &mut bool,
  depth: usize,
  budget: &mut ExtractBudget,
) -> (String, String) {
  if !budget.step()
    || !budget.active_stories.insert(story_id.to_string())
    || (story_kind == "cell" && !budget.visited_cell_stories.insert(story_id.to_string()))
  {
    *partial = true;
    return (String::new(), String::new());
  }
  let Some(Out::YMap(blocks)) = story_map.get(txn, "blocks") else {
    budget.active_stories.remove(story_id);
    *partial = true;
    return (String::new(), String::new());
  };

  let mut ordered: Vec<(String, String, yrs::MapRef)> = Vec::new();
  for (block_id, block_out) in blocks.iter(txn) {
    if let Out::YMap(block_map) = block_out {
      let order = get_map_str(&block_map, txn, "order").unwrap_or_default();
      ordered.push((order, block_id.to_string(), block_map));
    } else {
      *partial = true;
    }
  }
  ordered.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

  let mut story_plain_lines = Vec::new();
  let mut story_final_lines = Vec::new();

  for (order, block_id, block_map) in ordered {
    let kind = get_map_str(&block_map, txn, "kind").unwrap_or_default();
    match kind.as_str() {
      "para" => {
        let (plain_text, final_text, children_ids) = extract_para_text(&block_map, objects, txn, partial);
        if !budget.charge_output(plain_text.len().max(final_text.len())) {
          *partial = true;
          break;
        }
        if !plain_text.is_empty() {
          story_plain_lines.push(plain_text.clone());
        }
        if !final_text.is_empty() {
          story_final_lines.push(final_text.clone());
        }
        out_blocks.push(TextDocExtractedBlock {
          id: block_id,
          story_id: story_id.to_string(),
          order,
          kind: TextDocBlockKind::Paragraph,
          flavour: TextDocBlockKind::Paragraph.flavour().to_string(),
          plain_text,
          final_text,
          children_ids,
        });
      }
      "table" => {
        let (plain_text, final_text, children_ids) =
          extract_table_text(&block_map, stories, objects, txn, partial, depth, budget);
        if !plain_text.is_empty() {
          story_plain_lines.push(plain_text.clone());
        }
        if !final_text.is_empty() {
          story_final_lines.push(final_text.clone());
        }
        out_blocks.push(TextDocExtractedBlock {
          id: block_id,
          story_id: story_id.to_string(),
          order,
          kind: TextDocBlockKind::Table,
          flavour: TextDocBlockKind::Table.flavour().to_string(),
          plain_text,
          final_text,
          children_ids,
        });
      }
      _ => {
        *partial = true;
      }
    }
  }

  budget.active_stories.remove(story_id);
  (story_plain_lines.join("\n"), story_final_lines.join("\n"))
}

fn extract_para_text<T: ReadTxn>(
  block_map: &yrs::MapRef,
  objects: &yrs::MapRef,
  txn: &T,
  partial: &mut bool,
) -> (String, String, Vec<String>) {
  let Some(Out::YText(text)) = block_map.get(txn, "text") else {
    *partial = true;
    return (String::new(), String::new(), Vec::new());
  };

  let mut plain = String::new();
  let mut final_out = String::new();
  let mut children_ids = Vec::new();

  for chunk in text.diff(txn, YChange::identity) {
    let is_deleted = chunk.attributes.as_ref().is_some_and(|attrs| {
      attrs
        .get("del")
        .is_some_and(|v| !matches!(v, Any::Null | Any::Undefined))
    });
    match chunk.insert {
      Out::Any(Any::String(s)) => {
        plain.push_str(&s);
        if !is_deleted {
          final_out.push_str(&s);
        }
      }
      Out::Any(Any::Map(embed)) => {
        if let Some(Any::String(obj_id)) = embed.get("objId") {
          if let Some(Out::YMap(obj_map)) = objects.get(txn, obj_id.as_ref()) {
            let obj_type = get_map_str(&obj_map, txn, "type").unwrap_or_default();
            let piece = match obj_type.as_str() {
              "field" => get_map_str(&obj_map, txn, "result").unwrap_or_default(),
              "equation" => get_map_str(&obj_map, txn, "linear").unwrap_or_default(),
              "ruby" => get_map_str(&obj_map, txn, "base").unwrap_or_default(),
              "positionalTab" => "\t".to_string(),
              "opaque" => get_map_str(&obj_map, txn, "text").unwrap_or_default(),
              "shape" | "noteRef" => {
                if let Some(sid) = get_map_str(&obj_map, txn, "storyId") {
                  children_ids.push(sid);
                }
                String::new()
              }
              "image" | "graphic" | "group" => {
                *partial = true;
                String::new()
              }
              _ => String::new(),
            };
            plain.push_str(&piece);
            if !is_deleted {
              final_out.push_str(&piece);
            }
          } else {
            *partial = true;
          }
        } else if embed.get("kind").and_then(yjs_any_to_string).as_deref() == Some("break") {
          plain.push('\n');
          if !is_deleted {
            final_out.push('\n');
          }
        }
      }
      _ => {
        *partial = true;
      }
    }
  }

  (plain, final_out, children_ids)
}

fn extract_table_text<T: ReadTxn>(
  block_map: &yrs::MapRef,
  stories: &yrs::MapRef,
  objects: &yrs::MapRef,
  txn: &T,
  partial: &mut bool,
  depth: usize,
  budget: &mut ExtractBudget,
) -> (String, String, Vec<String>) {
  if depth > TEXT_DOC_MAX_TABLE_DEPTH || !budget.step() {
    *partial = true;
    return (String::new(), String::new(), Vec::new());
  }

  let (Some(Out::YMap(grid_cols)), Some(Out::YMap(rows)), Some(Out::YMap(cells))) = (
    block_map.get(txn, "gridCols"),
    block_map.get(txn, "rows"),
    block_map.get(txn, "cells"),
  ) else {
    *partial = true;
    return (String::new(), String::new(), Vec::new());
  };

  let mut col_order: BTreeMap<String, (String, String)> = BTreeMap::new();
  for (col_id, col_out) in grid_cols.iter(txn) {
    let ord = match col_out {
      Out::YMap(m) => get_map_str(&m, txn, "order").unwrap_or_default(),
      Out::Any(Any::Map(m)) => m.get("order").and_then(yjs_any_to_string).unwrap_or_default(),
      _ => String::new(),
    };
    col_order.insert(col_id.to_string(), (ord, col_id.to_string()));
  }

  let mut ordered_rows: Vec<(String, String, bool)> = Vec::new();
  for (row_id, row_out) in rows.iter(txn) {
    let (ord, deleted) = match row_out {
      Out::YMap(m) => (
        get_map_str(&m, txn, "order").unwrap_or_default(),
        match m.get(txn, "props") {
          Some(Out::Any(Any::Map(p))) => p.contains_key("del"),
          Some(Out::YMap(p)) => p.get(txn, "del").is_some(),
          _ => false,
        },
      ),
      Out::Any(Any::Map(m)) => (
        m.get("order").and_then(yjs_any_to_string).unwrap_or_default(),
        match m.get("props") {
          Some(Any::Map(p)) => p.contains_key("del"),
          _ => false,
        },
      ),
      _ => (String::new(), false),
    };
    ordered_rows.push((ord, row_id.to_string(), deleted));
  }
  ordered_rows.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

  type RowCellEntry = ((String, String), String);
  let mut row_cells: BTreeMap<String, Vec<RowCellEntry>> = BTreeMap::new();
  for (_cell_key, cell_out) in cells.iter(txn) {
    let (row_id, start_col_id, story_id) = match cell_out {
      Out::YMap(m) => (
        get_map_str(&m, txn, "rowId"),
        get_map_str(&m, txn, "startColId"),
        get_map_str(&m, txn, "storyId"),
      ),
      Out::Any(Any::Map(m)) => (
        m.get("rowId").and_then(yjs_any_to_string),
        m.get("startColId").and_then(yjs_any_to_string),
        m.get("storyId").and_then(yjs_any_to_string),
      ),
      _ => (None, None, None),
    };
    if let (Some(row_id), Some(col_id), Some(story_id)) = (row_id, start_col_id, story_id) {
      let col_key = col_order
        .get(&col_id)
        .cloned()
        .unwrap_or_else(|| (String::new(), col_id));
      row_cells.entry(row_id).or_default().push((col_key, story_id));
    }
  }

  let mut children_ids = Vec::new();
  let mut plain_rows = Vec::new();
  let mut final_rows = Vec::new();
  let mut dummy_blocks = Vec::new();

  for (_ord, row_id, row_deleted) in ordered_rows {
    let Some(mut cells_in_row) = row_cells.remove(&row_id) else {
      continue;
    };
    cells_in_row.sort_by(|a, b| a.0.cmp(&b.0));
    let mut plain_cells = Vec::new();
    let mut final_cells = Vec::new();
    for (_col_key, story_id) in cells_in_row {
      if budget.active_stories.contains(&story_id) || budget.visited_cell_stories.contains(&story_id) {
        *partial = true;
        continue;
      }
      children_ids.push(story_id.clone());
      if let Some(Out::YMap(cell_story)) = stories.get(txn, &story_id) {
        let (cell_plain, cell_final) = extract_story_blocks(
          &story_id,
          "cell",
          &cell_story,
          stories,
          objects,
          txn,
          &mut dummy_blocks,
          partial,
          depth + 1,
          budget,
        );
        plain_cells.push(cell_plain);
        if !row_deleted {
          final_cells.push(cell_final);
        }
      } else {
        *partial = true;
      }
    }
    plain_rows.push(plain_cells.join("\t"));
    if !row_deleted {
      final_rows.push(final_cells.join("\t"));
    }
  }

  (plain_rows.join("\n"), final_rows.join("\n"), children_ids)
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::{document_blob_keys_from_doc, restore_document_snapshot};
  use std::sync::Arc;
  use uuid::Uuid;
  use yrs::types::Delta;
  use yrs::updates::decoder::Decode;
  use yrs::{In, MapPrelim, StateVector, TextPrelim};

  fn build_sample_text_doc(workspace_other: Uuid) -> Doc {
    let doc = new_utf16_doc();
    {
      let root = doc.get_or_insert_map(TEXT_DOC_ROOT_KEY);
      let mut txn = doc.transact_mut();
      root.insert(&mut txn, "schemaVersion", Any::from(1.0));

      let meta = root.insert(&mut txn, "meta", MapPrelim::default());
      let svg_images = meta.insert(&mut txn, "svgImages", MapPrelim::default());
      svg_images.insert(&mut txn, "img-raster.png", Any::String("svg-blob-key-1".into()));

      let revisions = root.insert(&mut txn, "revisions", MapPrelim::default());
      revisions.insert(
        &mut txn,
        "11111111-1111-4111-8111-111111111111",
        Any::Map(Arc::new(HashMap::from([
          ("kind".to_string(), Any::String("delete".into())),
          ("author".to_string(), Any::String("Alice".into())),
          ("date".to_string(), Any::String("2026-12-30T10:00:00Z".into())),
        ]))),
      );

      let objects = root.insert(&mut txn, "objects", MapPrelim::default());
      let img = objects.insert(&mut txn, "obj-img-1", MapPrelim::default());
      img.insert(&mut txn, "type", Any::String("image".into()));
      img.insert(&mut txn, "blobKey", Any::String("blob-image-1".into()));
      img.insert(&mut txn, "packageMediaKey", Any::String("image1.png".into()));

      let grp = objects.insert(&mut txn, "obj-grp-1", MapPrelim::default());
      grp.insert(&mut txn, "type", Any::String("group".into()));
      grp.insert(
        &mut txn,
        "children",
        Any::Array(
          vec![Any::Map(Arc::new(HashMap::from([
            ("x".to_string(), Any::from(0.0)),
            ("y".to_string(), Any::from(0.0)),
            (
              "obj".to_string(),
              Any::Map(Arc::new(HashMap::from([
                ("type".to_string(), Any::String("image".into())),
                (
                  "workspaceId".to_string(),
                  Any::String(workspace_other.to_string().into()),
                ),
                ("blobKey".to_string(), Any::String("nested-blob-2".into())),
              ]))),
            ),
          ])))]
          .into(),
        ),
      );

      let field = objects.insert(&mut txn, "obj-field-1", MapPrelim::default());
      field.insert(&mut txn, "type", Any::String("field".into()));
      field.insert(&mut txn, "instr", Any::String("PAGE".into()));
      field.insert(&mut txn, "result", Any::String("3".into()));

      let stories = root.insert(&mut txn, "stories", MapPrelim::default());
      let body = stories.insert(&mut txn, "body", MapPrelim::default());
      body.insert(&mut txn, "kind", Any::String("body".into()));
      let blocks = body.insert(&mut txn, "blocks", MapPrelim::default());

      let p1 = blocks.insert(&mut txn, "blk-1", MapPrelim::default());
      p1.insert(&mut txn, "order", Any::String("a0".into()));
      p1.insert(&mut txn, "kind", Any::String("para".into()));
      let t1 = p1.insert(&mut txn, "text", TextPrelim::new(""));
      t1.apply_delta(
        &mut txn,
        vec![
          Delta::Inserted(In::Any(Any::String("Hello ".into())), None),
          Delta::Inserted(
            In::Any(Any::String("old ".into())),
            Some(Box::new(HashMap::from([(
              Arc::from("del"),
              Any::String("11111111-1111-4111-8111-111111111111".into()),
            )]))),
          ),
          Delta::Inserted(
            In::Any(Any::Map(Arc::new(HashMap::from([(
              "objId".to_string(),
              Any::String("obj-field-1".into()),
            )])))),
            None,
          ),
        ],
      );

      let cell_story = stories.insert(&mut txn, "cell:c1", MapPrelim::default());
      cell_story.insert(&mut txn, "kind", Any::String("cell".into()));
      let cell_blocks = cell_story.insert(&mut txn, "blocks", MapPrelim::default());
      let cp = cell_blocks.insert(&mut txn, "blk-c1", MapPrelim::default());
      cp.insert(&mut txn, "order", Any::String("a0".into()));
      cp.insert(&mut txn, "kind", Any::String("para".into()));
      cp.insert(&mut txn, "text", TextPrelim::new("CellText"));

      let tbl = blocks.insert(&mut txn, "blk-2", MapPrelim::default());
      tbl.insert(&mut txn, "order", Any::String("a1".into()));
      tbl.insert(&mut txn, "kind", Any::String("table".into()));
      let gcols = tbl.insert(&mut txn, "gridCols", MapPrelim::default());
      gcols.insert(
        &mut txn,
        "col-1",
        Any::Map(Arc::new(HashMap::from([
          ("order".to_string(), Any::String("a0".into())),
          ("width".to_string(), Any::from(120.0)),
        ]))),
      );
      let rows = tbl.insert(&mut txn, "rows", MapPrelim::default());
      rows.insert(
        &mut txn,
        "row-1",
        Any::Map(Arc::new(HashMap::from([(
          "order".to_string(),
          Any::String("a0".into()),
        )]))),
      );
      let cells = tbl.insert(&mut txn, "cells", MapPrelim::default());
      let c1 = cells.insert(&mut txn, "row-1:col-1", MapPrelim::default());
      c1.insert(&mut txn, "rowId", Any::String("row-1".into()));
      c1.insert(&mut txn, "startColId", Any::String("col-1".into()));
      c1.insert(&mut txn, "endColId", Any::String("col-1".into()));
      c1.insert(&mut txn, "vmerge", Any::String("none".into()));
      c1.insert(&mut txn, "storyId", Any::String("cell:c1".into()));
    }
    doc
  }

  #[test]
  fn blob_keys_scan_text_doc_without_mutating_standard_pages() {
    let ws_local = Uuid::new_v4();
    let ws_other = Uuid::new_v4();
    let text_doc = build_sample_text_doc(ws_other);

    let keys = document_blob_keys_from_doc(ws_local, &text_doc).expect("text-doc blob keys");
    let mut expected = vec![
      format!("{ws_local}/blob-image-1"),
      format!("{ws_local}/nested-blob-2"),
      format!("{ws_local}/svg-blob-key-1"),
      format!("{ws_other}/nested-blob-2"),
    ];
    expected.sort();
    assert_eq!(keys, expected);
    // Must not insert a "blocks" root map into a TextDocument!
    assert!(text_doc.transact().get_map("blocks").is_none());

    // Standard Page doc must NEVER gain a "myoxus:text-doc" root map!
    let page_doc = Doc::new();
    {
      let blocks = page_doc.get_or_insert_map("blocks");
      let mut txn = page_doc.transact_mut();
      let blk = blocks.insert(&mut txn, "b1", MapPrelim::default());
      blk.insert(&mut txn, "prop:sourceId", "page-img-1");
    }
    let sv_before = page_doc.transact().state_vector();
    let page_keys = document_blob_keys_from_doc(ws_local, &page_doc).expect("standard page keys");
    assert_eq!(page_keys, vec![format!("{ws_local}/page-img-1")]);
    assert!(page_doc.transact().get_map(TEXT_DOC_ROOT_KEY).is_none());
    assert_eq!(page_doc.transact().state_vector(), sv_before);
  }

  #[test]
  fn validates_extracts_restores_and_enforces_comment_anchor_delta() {
    let ws_other = Uuid::new_v4();
    let doc = build_sample_text_doc(ws_other);
    let snap_a = doc.transact().encode_state_as_update_v1(&StateVector::default());
    validate_text_doc_bytes(&snap_a).expect("valid snapshot");

    let extracted = extract_text_doc_blocks(&snap_a).expect("extract blocks");
    assert_eq!(extracted.blocks.len(), 2);
    assert_eq!(extracted.body_plain_text, "Hello old 3\nCellText");
    assert_eq!(extracted.body_final_text, "Hello 3\nCellText");

    // Valid CommentAnchor delta (adds CommentStart/End + embed in text).
    let before_sv = doc.transact().state_vector();
    {
      let root = doc.get_or_insert_map(TEXT_DOC_ROOT_KEY);
      let mut txn = doc.transact_mut();
      let Some(Out::YMap(objects)) = root.get(&txn, "objects") else {
        unreachable!()
      };
      let cs = objects.insert(&mut txn, "obj-cs-1", MapPrelim::default());
      cs.insert(&mut txn, "type", Any::String("commentStart".into()));
      cs.insert(&mut txn, "pairId", Any::String("pair-c-1".into()));
      cs.insert(&mut txn, "textDocDurableId", Any::String("ABCD1234".into()));
      let Some(Out::YMap(stories)) = root.get(&txn, "stories") else {
        unreachable!()
      };
      let Some(Out::YMap(body)) = stories.get(&txn, "body") else {
        unreachable!()
      };
      let Some(Out::YMap(blocks)) = body.get(&txn, "blocks") else {
        unreachable!()
      };
      let Some(Out::YMap(p1)) = blocks.get(&txn, "blk-1") else {
        unreachable!()
      };
      let Some(Out::YText(t1)) = p1.get(&txn, "text") else {
        unreachable!()
      };
      t1.insert_embed(
        &mut txn,
        0,
        Any::Map(Arc::new(HashMap::from([(
          "objId".to_string(),
          Any::String("obj-cs-1".into()),
        )]))),
      );
    }
    let comment_delta = doc.transact().encode_state_as_update_v1(&before_sv);
    validate_text_doc_update(&snap_a, &comment_delta, true).expect("comment-anchor delta admitted");

    // Mutating prose text under CommentAnchor mode must fail closed.
    let before_bad_sv = doc.transact().state_vector();
    let snap_b = doc.transact().encode_state_as_update_v1(&StateVector::default());
    {
      let root = doc.get_or_insert_map(TEXT_DOC_ROOT_KEY);
      let mut txn = doc.transact_mut();
      let Some(Out::YMap(stories)) = root.get(&txn, "stories") else {
        unreachable!()
      };
      let Some(Out::YMap(body)) = stories.get(&txn, "body") else {
        unreachable!()
      };
      let Some(Out::YMap(blocks)) = body.get(&txn, "blocks") else {
        unreachable!()
      };
      let Some(Out::YMap(p1)) = blocks.get(&txn, "blk-1") else {
        unreachable!()
      };
      let Some(Out::YText(t1)) = p1.get(&txn, "text") else {
        unreachable!()
      };
      t1.insert(&mut txn, 1, "tamper");
    }
    let bad_comment_delta = doc.transact().encode_state_as_update_v1(&before_bad_sv);
    assert!(matches!(
      validate_text_doc_update(&snap_b, &bad_comment_delta, true),
      Err(TextDocGuardError::CommentAnchorDeltaRejected(_))
    ));

    // Native restore_document_snapshot must restore snap_a cleanly over snap_b.
    let restore_delta = restore_document_snapshot(&snap_b, &snap_a).expect("restore works natively");
    let restored = new_utf16_doc();
    restored
      .transact_mut()
      .apply_update(Update::decode_v1(&snap_b).unwrap())
      .unwrap();
    restored
      .transact_mut()
      .apply_update(Update::decode_v1(&restore_delta).unwrap())
      .unwrap();
    let restored_extract = extract_text_doc_blocks_from_doc(&restored).expect("restored doc valid");
    assert_eq!(restored_extract, extracted);
  }

  #[test]
  fn comment_anchor_mode_allows_mid_run_inserts_and_protects_existing_anchors_and_root_keys() {
    let doc = build_sample_text_doc(Uuid::new_v4());
    // Seed a pre-existing commentStart + commentEnd pair around "Hello ".
    {
      let root = doc.get_or_insert_map(TEXT_DOC_ROOT_KEY);
      let mut txn = doc.transact_mut();
      let Some(Out::YMap(objects)) = root.get(&txn, "objects") else {
        unreachable!()
      };
      let cs0 = objects.insert(&mut txn, "obj-cs-0", MapPrelim::default());
      cs0.insert(&mut txn, "type", Any::String("commentStart".into()));
      cs0.insert(&mut txn, "pairId", Any::String("pair-c-0".into()));
      cs0.insert(&mut txn, "textDocDurableId", Any::String("00000001".into()));
      let ce0 = objects.insert(&mut txn, "obj-ce-0", MapPrelim::default());
      ce0.insert(&mut txn, "type", Any::String("commentEnd".into()));
      ce0.insert(&mut txn, "pairId", Any::String("pair-c-0".into()));
      ce0.insert(&mut txn, "textDocDurableId", Any::String("00000001".into()));

      let Some(Out::YMap(stories)) = root.get(&txn, "stories") else {
        unreachable!()
      };
      let Some(Out::YMap(body)) = stories.get(&txn, "body") else {
        unreachable!()
      };
      let Some(Out::YMap(blocks)) = body.get(&txn, "blocks") else {
        unreachable!()
      };
      let Some(Out::YMap(p1)) = blocks.get(&txn, "blk-1") else {
        unreachable!()
      };
      let Some(Out::YText(t1)) = p1.get(&txn, "text") else {
        unreachable!()
      };
      t1.insert_embed(
        &mut txn,
        0,
        Any::Map(Arc::new(HashMap::from([(
          "objId".to_string(),
          Any::String("obj-cs-0".into()),
        )]))),
      );
      t1.insert_embed(
        &mut txn,
        7,
        Any::Map(Arc::new(HashMap::from([(
          "objId".to_string(),
          Any::String("obj-ce-0".into()),
        )]))),
      );
    }

    let base_snap = doc.transact().encode_state_as_update_v1(&StateVector::default());
    validate_text_doc_bytes(&base_snap).expect("base doc with existing comment anchors valid");

    // (a) Mid-run CommentAnchor insert inside "Hello " (plain) and "old " (formatted) must succeed.
    let clone_mid = new_utf16_doc();
    clone_mid
      .transact_mut()
      .apply_update(Update::decode_v1(&base_snap).unwrap())
      .unwrap();
    let sv_before_mid = clone_mid.transact().state_vector();
    {
      let root = clone_mid.get_or_insert_map(TEXT_DOC_ROOT_KEY);
      let mut txn = clone_mid.transact_mut();
      let Some(Out::YMap(objects)) = root.get(&txn, "objects") else {
        unreachable!()
      };
      let cs_mid = objects.insert(&mut txn, "obj-cs-mid", MapPrelim::default());
      cs_mid.insert(&mut txn, "type", Any::String("commentStart".into()));
      cs_mid.insert(&mut txn, "pairId", Any::String("pair-mid".into()));
      let ce_mid = objects.insert(&mut txn, "obj-ce-mid", MapPrelim::default());
      ce_mid.insert(&mut txn, "type", Any::String("commentEnd".into()));
      ce_mid.insert(&mut txn, "pairId", Any::String("pair-mid".into()));

      let Some(Out::YMap(stories)) = root.get(&txn, "stories") else {
        unreachable!()
      };
      let Some(Out::YMap(body)) = stories.get(&txn, "body") else {
        unreachable!()
      };
      let Some(Out::YMap(blocks)) = body.get(&txn, "blocks") else {
        unreachable!()
      };
      let Some(Out::YMap(p1)) = blocks.get(&txn, "blk-1") else {
        unreachable!()
      };
      let Some(Out::YText(t1)) = p1.get(&txn, "text") else {
        unreachable!()
      };
      // Offset 4 sits inside "Hello " (after embed + "Hel"); offset 11 sits inside "old ".
      t1.insert_embed(
        &mut txn,
        4,
        Any::Map(Arc::new(HashMap::from([(
          "objId".to_string(),
          Any::String("obj-cs-mid".into()),
        )]))),
      );
      t1.insert_embed(
        &mut txn,
        11,
        Any::Map(Arc::new(HashMap::from([(
          "objId".to_string(),
          Any::String("obj-ce-mid".into()),
        )]))),
      );
    }
    let mid_delta = clone_mid.transact().encode_state_as_update_v1(&sv_before_mid);
    validate_text_doc_update(&base_snap, &mid_delta, true).expect("mid-run CommentAnchor insert must succeed");

    // (b1) Deleting an existing commentStart object must be rejected.
    let clone_del_obj = new_utf16_doc();
    clone_del_obj
      .transact_mut()
      .apply_update(Update::decode_v1(&base_snap).unwrap())
      .unwrap();
    let sv_del_obj = clone_del_obj.transact().state_vector();
    {
      let root = clone_del_obj.get_or_insert_map(TEXT_DOC_ROOT_KEY);
      let mut txn = clone_del_obj.transact_mut();
      let Some(Out::YMap(objects)) = root.get(&txn, "objects") else {
        unreachable!()
      };
      objects.remove(&mut txn, "obj-cs-0");
    }
    let del_obj_delta = clone_del_obj.transact().encode_state_as_update_v1(&sv_del_obj);
    assert!(matches!(
      validate_text_doc_update(&base_snap, &del_obj_delta, true),
      Err(TextDocGuardError::CommentAnchorDeltaRejected(_))
    ));

    // (b2) Mutating an existing commentEnd object must be rejected.
    let clone_mut_obj = new_utf16_doc();
    clone_mut_obj
      .transact_mut()
      .apply_update(Update::decode_v1(&base_snap).unwrap())
      .unwrap();
    let sv_mut_obj = clone_mut_obj.transact().state_vector();
    {
      let root = clone_mut_obj.get_or_insert_map(TEXT_DOC_ROOT_KEY);
      let mut txn = clone_mut_obj.transact_mut();
      let Some(Out::YMap(objects)) = root.get(&txn, "objects") else {
        unreachable!()
      };
      let Some(Out::YMap(ce0)) = objects.get(&txn, "obj-ce-0") else {
        unreachable!()
      };
      ce0.insert(&mut txn, "pairId", Any::String("tampered-pair".into()));
    }
    let mut_obj_delta = clone_mut_obj.transact().encode_state_as_update_v1(&sv_mut_obj);
    assert!(matches!(
      validate_text_doc_update(&base_snap, &mut_obj_delta, true),
      Err(TextDocGuardError::CommentAnchorDeltaRejected(_))
    ));

    // (b3) Deleting/moving an existing comment embed in text must be rejected.
    let clone_del_embed = new_utf16_doc();
    clone_del_embed
      .transact_mut()
      .apply_update(Update::decode_v1(&base_snap).unwrap())
      .unwrap();
    let sv_del_embed = clone_del_embed.transact().state_vector();
    {
      let root = clone_del_embed.get_or_insert_map(TEXT_DOC_ROOT_KEY);
      let mut txn = clone_del_embed.transact_mut();
      let Some(Out::YMap(stories)) = root.get(&txn, "stories") else {
        unreachable!()
      };
      let Some(Out::YMap(body)) = stories.get(&txn, "body") else {
        unreachable!()
      };
      let Some(Out::YMap(blocks)) = body.get(&txn, "blocks") else {
        unreachable!()
      };
      let Some(Out::YMap(p1)) = blocks.get(&txn, "blk-1") else {
        unreachable!()
      };
      let Some(Out::YText(t1)) = p1.get(&txn, "text") else {
        unreachable!()
      };
      t1.remove_range(&mut txn, 0, 1);
      t1.insert_embed(
        &mut txn,
        2,
        Any::Map(Arc::new(HashMap::from([(
          "objId".to_string(),
          Any::String("obj-cs-0".into()),
        )]))),
      );
    }
    let move_embed_delta = clone_del_embed.transact().encode_state_as_update_v1(&sv_del_embed);
    assert!(matches!(
      validate_text_doc_update(&base_snap, &move_embed_delta, true),
      Err(TextDocGuardError::CommentAnchorDeltaRejected(_))
    ));

    // (b4) Mutating revisions in CommentAnchor mode must be rejected.
    let clone_rev = new_utf16_doc();
    clone_rev
      .transact_mut()
      .apply_update(Update::decode_v1(&base_snap).unwrap())
      .unwrap();
    let sv_rev = clone_rev.transact().state_vector();
    {
      let root = clone_rev.get_or_insert_map(TEXT_DOC_ROOT_KEY);
      let mut txn = clone_rev.transact_mut();
      let Some(Out::YMap(revisions)) = root.get(&txn, "revisions") else {
        unreachable!()
      };
      revisions.insert(
        &mut txn,
        "22222222-2222-4222-8222-222222222222",
        Any::Map(Arc::new(HashMap::from([
          ("kind".to_string(), Any::String("insert".into())),
          ("author".to_string(), Any::String("Mallory".into())),
          ("date".to_string(), Any::String("2026-12-30T11:00:00Z".into())),
        ]))),
      );
    }
    let rev_delta = clone_rev.transact().encode_state_as_update_v1(&sv_rev);
    assert!(matches!(
      validate_text_doc_update(&base_snap, &rev_delta, true),
      Err(TextDocGuardError::CommentAnchorDeltaRejected(_))
    ));

    // (b5) Adding styles or any extra root key must be rejected both structurally and in CommentAnchor mode.
    for extra_key in ["styles", "extraRootKey"] {
      let clone_extra = new_utf16_doc();
      clone_extra
        .transact_mut()
        .apply_update(Update::decode_v1(&base_snap).unwrap())
        .unwrap();
      let sv_extra = clone_extra.transact().state_vector();
      {
        let root = clone_extra.get_or_insert_map(TEXT_DOC_ROOT_KEY);
        let mut txn = clone_extra.transact_mut();
        root.insert(&mut txn, extra_key, MapPrelim::default());
      }
      let extra_snap = clone_extra
        .transact()
        .encode_state_as_update_v1(&StateVector::default());
      assert!(matches!(
        validate_text_doc_bytes(&extra_snap),
        Err(TextDocGuardError::InvalidStructure("unexpected text-doc root key"))
      ));
      let extra_delta = clone_extra.transact().encode_state_as_update_v1(&sv_extra);
      assert!(validate_text_doc_update(&base_snap, &extra_delta, true).is_err());
    }
  }

  #[test]
  fn rejects_length_2_table_story_cycle() {
    let doc = new_utf16_doc();
    {
      let root = doc.get_or_insert_map(TEXT_DOC_ROOT_KEY);
      let mut txn = doc.transact_mut();
      root.insert(&mut txn, "schemaVersion", Any::from(1.0));
      root.insert(&mut txn, "meta", MapPrelim::default());
      root.insert(&mut txn, "revisions", MapPrelim::default());
      root.insert(&mut txn, "objects", MapPrelim::default());
      let stories = root.insert(&mut txn, "stories", MapPrelim::default());

      let body = stories.insert(&mut txn, "body", MapPrelim::default());
      body.insert(&mut txn, "kind", Any::String("body".into()));
      let body_blocks = body.insert(&mut txn, "blocks", MapPrelim::default());
      let bp = body_blocks.insert(&mut txn, "blk-body", MapPrelim::default());
      bp.insert(&mut txn, "order", Any::String("a0".into()));
      bp.insert(&mut txn, "kind", Any::String("para".into()));
      bp.insert(&mut txn, "text", TextPrelim::new("root"));

      for (story_id, target_story_id) in [("cell:a", "cell:b"), ("cell:b", "cell:a")] {
        let cell_story = stories.insert(&mut txn, story_id, MapPrelim::default());
        cell_story.insert(&mut txn, "kind", Any::String("cell".into()));
        let blocks = cell_story.insert(&mut txn, "blocks", MapPrelim::default());
        let tbl = blocks.insert(&mut txn, "tbl", MapPrelim::default());
        tbl.insert(&mut txn, "order", Any::String("a0".into()));
        tbl.insert(&mut txn, "kind", Any::String("table".into()));
        let gcols = tbl.insert(&mut txn, "gridCols", MapPrelim::default());
        gcols.insert(
          &mut txn,
          "c1",
          Any::Map(Arc::new(HashMap::from([(
            "order".to_string(),
            Any::String("a0".into()),
          )]))),
        );
        let rows = tbl.insert(&mut txn, "rows", MapPrelim::default());
        rows.insert(
          &mut txn,
          "r1",
          Any::Map(Arc::new(HashMap::from([(
            "order".to_string(),
            Any::String("a0".into()),
          )]))),
        );
        let cells = tbl.insert(&mut txn, "cells", MapPrelim::default());
        let cell = cells.insert(&mut txn, "r1:c1", MapPrelim::default());
        cell.insert(&mut txn, "rowId", Any::String("r1".into()));
        cell.insert(&mut txn, "startColId", Any::String("c1".into()));
        cell.insert(&mut txn, "endColId", Any::String("c1".into()));
        cell.insert(&mut txn, "vmerge", Any::String("none".into()));
        cell.insert(&mut txn, "storyId", Any::String(target_story_id.into()));
      }
    }
    let bytes = doc.transact().encode_state_as_update_v1(&StateVector::default());
    assert_eq!(
      validate_text_doc_bytes(&bytes),
      Err(TextDocGuardError::InvalidStructure("cyclic table cell story reference"))
    );
  }

  #[test]
  fn rejects_xml_fragment_and_raw_svg_xml() {
    let xml_doc = Doc::new();
    {
      let root = xml_doc.get_or_insert_map(TEXT_DOC_ROOT_KEY);
      let mut txn = xml_doc.transact_mut();
      root.insert(&mut txn, "schemaVersion", Any::from(1.0));
      root.insert(&mut txn, "xml", yrs::XmlElementPrelim::empty("p"));
    }
    let bytes = xml_doc.transact().encode_state_as_update_v1(&StateVector::default());
    assert!(matches!(
      validate_text_doc_bytes(&bytes),
      Err(TextDocGuardError::UnsupportedType)
    ));

    let raw_svg = build_sample_text_doc(Uuid::new_v4());
    {
      let root = raw_svg.get_or_insert_map(TEXT_DOC_ROOT_KEY);
      let mut txn = raw_svg.transact_mut();
      let Some(Out::YMap(meta)) = root.get(&txn, "meta") else {
        unreachable!()
      };
      let Some(Out::YMap(svgs)) = meta.get(&txn, "svgImages") else {
        unreachable!()
      };
      svgs.insert(&mut txn, "bad.png", Any::String("<svg xmlns='...'/>".into()));
    }
    let svg_bytes = raw_svg.transact().encode_state_as_update_v1(&StateVector::default());
    assert!(matches!(
      validate_text_doc_bytes(&svg_bytes),
      Err(TextDocGuardError::InvalidStructure(_))
    ));
  }

  #[test]
  fn rejects_table_cell_cap_duplicate_position_shared_story_and_extract_cycles() {
    // 1. Extra top-level Yjs root in validate_text_doc_doc & CommentAnchor.
    for (is_xml, root_name) in [(false, "blocks"), (true, "rogueXml")] {
      let doc = build_sample_text_doc(Uuid::new_v4());
      let sv = doc.transact().state_vector();
      let base_snap = doc.transact().encode_state_as_update_v1(&StateVector::default());
      if is_xml {
        let xml = doc.get_or_insert_xml_fragment(root_name);
        let mut txn = doc.transact_mut();
        yrs::XmlFragment::insert(&xml, &mut txn, 0, yrs::XmlElementPrelim::empty("p"));
      } else {
        let extra = doc.get_or_insert_map(root_name);
        let mut txn = doc.transact_mut();
        extra.insert(&mut txn, "k", Any::String("v".into()));
      }
      let snap = doc.transact().encode_state_as_update_v1(&StateVector::default());
      let delta = doc.transact().encode_state_as_update_v1(&sv);
      if is_xml {
        assert!(matches!(
          validate_text_doc_doc(&doc),
          Err(TextDocGuardError::UnsupportedType)
        ));
      }
      assert_eq!(
        validate_text_doc_bytes(&snap),
        Err(TextDocGuardError::InvalidStructure("unexpected top-level Yjs root"))
      );
      assert_eq!(
        validate_text_doc_update(&base_snap, &delta, true),
        Err(TextDocGuardError::CommentAnchorDeltaRejected(
          "unexpected top-level Yjs root"
        ))
      );
    }

    // 2. Duplicate (rowId, startColId) cell position and cell-count cap.
    {
      let doc = build_sample_text_doc(Uuid::new_v4());
      {
        let root = doc.get_or_insert_map(TEXT_DOC_ROOT_KEY);
        let mut txn = doc.transact_mut();
        let Some(Out::YMap(stories)) = root.get(&txn, "stories") else {
          unreachable!()
        };
        let c2_story = stories.insert(&mut txn, "cell:c2", MapPrelim::default());
        c2_story.insert(&mut txn, "kind", Any::String("cell".into()));
        let cb = c2_story.insert(&mut txn, "blocks", MapPrelim::default());
        let cp = cb.insert(&mut txn, "cp2", MapPrelim::default());
        cp.insert(&mut txn, "order", Any::String("a0".into()));
        cp.insert(&mut txn, "kind", Any::String("para".into()));
        cp.insert(&mut txn, "text", TextPrelim::new("Dup"));

        let Some(Out::YMap(body)) = stories.get(&txn, "body") else {
          unreachable!()
        };
        let Some(Out::YMap(blocks)) = body.get(&txn, "blocks") else {
          unreachable!()
        };
        let Some(Out::YMap(tbl)) = blocks.get(&txn, "blk-2") else {
          unreachable!()
        };
        let Some(Out::YMap(cells)) = tbl.get(&txn, "cells") else {
          unreachable!()
        };
        let c2 = cells.insert(&mut txn, "row-1:col-1-dup", MapPrelim::default());
        c2.insert(&mut txn, "rowId", Any::String("row-1".into()));
        c2.insert(&mut txn, "startColId", Any::String("col-1".into()));
        c2.insert(&mut txn, "endColId", Any::String("col-1".into()));
        c2.insert(&mut txn, "vmerge", Any::String("none".into()));
        c2.insert(&mut txn, "storyId", Any::String("cell:c2".into()));
      }
      // 2 cells in a 1x1 grid hits the table cells cap first.
      assert_eq!(
        validate_text_doc_doc(&doc),
        Err(TextDocGuardError::BoundsExceeded("table cells"))
      );
      // Add a 2nd column so cell count (2 <= 1*2) passes cap and hits duplicate (rowId, startColId).
      {
        let root = doc.get_or_insert_map(TEXT_DOC_ROOT_KEY);
        let mut txn = doc.transact_mut();
        let Some(Out::YMap(stories)) = root.get(&txn, "stories") else {
          unreachable!()
        };
        let Some(Out::YMap(body)) = stories.get(&txn, "body") else {
          unreachable!()
        };
        let Some(Out::YMap(blocks)) = body.get(&txn, "blocks") else {
          unreachable!()
        };
        let Some(Out::YMap(tbl)) = blocks.get(&txn, "blk-2") else {
          unreachable!()
        };
        let Some(Out::YMap(gcols)) = tbl.get(&txn, "gridCols") else {
          unreachable!()
        };
        gcols.insert(
          &mut txn,
          "col-2",
          Any::Map(Arc::new(HashMap::from([(
            "order".to_string(),
            Any::String("a1".into()),
          )]))),
        );
      }
      assert_eq!(
        validate_text_doc_doc(&doc),
        Err(TextDocGuardError::InvalidStructure("duplicate table cell position"))
      );

      // Fix startColId to col-2, but point both cells to the same storyId (`cell:c1`) -> single-owner check rejects.
      {
        let root = doc.get_or_insert_map(TEXT_DOC_ROOT_KEY);
        let mut txn = doc.transact_mut();
        let Some(Out::YMap(stories)) = root.get(&txn, "stories") else {
          unreachable!()
        };
        let Some(Out::YMap(body)) = stories.get(&txn, "body") else {
          unreachable!()
        };
        let Some(Out::YMap(blocks)) = body.get(&txn, "blocks") else {
          unreachable!()
        };
        let Some(Out::YMap(tbl)) = blocks.get(&txn, "blk-2") else {
          unreachable!()
        };
        let Some(Out::YMap(cells)) = tbl.get(&txn, "cells") else {
          unreachable!()
        };
        let Some(Out::YMap(c2)) = cells.get(&txn, "row-1:col-1-dup") else {
          unreachable!()
        };
        c2.insert(&mut txn, "startColId", Any::String("col-2".into()));
        c2.insert(&mut txn, "endColId", Any::String("col-2".into()));
        c2.insert(&mut txn, "storyId", Any::String("cell:c1".into()));
      }
      assert_eq!(
        validate_text_doc_doc(&doc),
        Err(TextDocGuardError::InvalidStructure(
          "cell story already claimed by another cell"
        ))
      );
    }

    // 3. Direct extract_table_text cycle / duplicate guard terminates with partial = true.
    {
      let doc = build_sample_text_doc(Uuid::new_v4());
      {
        let root = doc.get_or_insert_map(TEXT_DOC_ROOT_KEY);
        let mut txn = doc.transact_mut();
        let Some(Out::YMap(stories)) = root.get(&txn, "stories") else {
          unreachable!()
        };
        let Some(Out::YMap(c1_story)) = stories.get(&txn, "cell:c1") else {
          unreachable!()
        };
        let Some(Out::YMap(c1_blocks)) = c1_story.get(&txn, "blocks") else {
          unreachable!()
        };
        let tbl = c1_blocks.insert(&mut txn, "nested-self-tbl", MapPrelim::default());
        tbl.insert(&mut txn, "order", Any::String("a1".into()));
        tbl.insert(&mut txn, "kind", Any::String("table".into()));
        let gcols = tbl.insert(&mut txn, "gridCols", MapPrelim::default());
        gcols.insert(
          &mut txn,
          "col-1",
          Any::Map(Arc::new(HashMap::from([(
            "order".to_string(),
            Any::String("a0".into()),
          )]))),
        );
        let rows = tbl.insert(&mut txn, "rows", MapPrelim::default());
        rows.insert(
          &mut txn,
          "row-1",
          Any::Map(Arc::new(HashMap::from([(
            "order".to_string(),
            Any::String("a0".into()),
          )]))),
        );
        let cells = tbl.insert(&mut txn, "cells", MapPrelim::default());
        let c = cells.insert(&mut txn, "r1:c1", MapPrelim::default());
        c.insert(&mut txn, "rowId", Any::String("row-1".into()));
        c.insert(&mut txn, "startColId", Any::String("col-1".into()));
        c.insert(&mut txn, "endColId", Any::String("col-1".into()));
        c.insert(&mut txn, "vmerge", Any::String("none".into()));
        c.insert(&mut txn, "storyId", Any::String("cell:c1".into()));
      }
      let txn = doc.transact();
      let root = txn.get_map(TEXT_DOC_ROOT_KEY).unwrap();
      let Out::YMap(stories) = root.get(&txn, "stories").unwrap() else {
        unreachable!()
      };
      let Out::YMap(objects) = root.get(&txn, "objects").unwrap() else {
        unreachable!()
      };
      let Out::YMap(c1_story) = stories.get(&txn, "cell:c1").unwrap() else {
        unreachable!()
      };
      let mut out_blocks = Vec::new();
      let mut partial = false;
      let mut budget = ExtractBudget::default();
      let _ = extract_story_blocks(
        "cell:c1",
        "cell",
        &c1_story,
        &stories,
        &objects,
        &txn,
        &mut out_blocks,
        &mut partial,
        0,
        &mut budget,
      );
      assert!(partial, "cyclic cell table must terminate cleanly with partial = true");
    }
  }
}
