// SPDX-License-Identifier: AGPL-3.0-or-later
//! Yjs helpers for lossless Attachment Pages (`source_format = 'binary_document'`).
//!
//! Creates new native attachment pages with exact Virgultum inline-embed
//! properties, resolves the canonical bound attachment block (`myoxus:attachment`
//! or converted standalone `myoxus:image`) fail-closed, and patches attachment
//! properties in-place on inbound Git updates without clobbering companion user
//! notes on the same page.

use std::collections::{HashSet, VecDeque};

use thiserror::Error;
use uuid::Uuid;
use yrs::updates::decoder::Decode;
use yrs::{Any, Array, Doc, Map, Out, ReadTxn, StateVector, Transact, Update};

use super::builder::{YjsDocumentBuilder, create_yjs_block};
use super::legacy_database::{block_children, block_prop_string, block_string};
use super::references::{native_block_property, portable_asset_key, resolve_flavour};

/// Properties written to a native `myoxus:attachment` block for a synced
/// standalone file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AttachmentBlockSpec<'a> {
  pub source_id: &'a str,
  pub name: &'a str,
  pub mime: &'a str,
  pub size: i64,
  pub embed: bool,
  pub style: Option<&'a str>,
}

/// Fail-closed error returned when inspecting a `binary_document` page for its
/// canonical bound attachment blob key.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum BoundAttachmentError {
  #[error("failed to decode Yjs document snapshot: {0}")]
  DecodeFailed(String),
  #[error("bound attachment block is missing from the page")]
  NoCandidate,
  #[error("page contains {count} non-matching attachment blocks; canonical binary is ambiguous")]
  Ambiguous { count: usize },
}

#[derive(Debug, Clone)]
struct CandidateBlock {
  block_id: String,
  flavour: &'static str,
  source_id: String,
}

/// Build a fresh Virgultum page containing one `myoxus:attachment` block with
/// exact inline-embed properties.
pub fn build_attachment_page_yjs(title: &str, spec: &AttachmentBlockSpec<'_>) -> Vec<u8> {
  let mut builder = YjsDocumentBuilder::new(title);
  builder.push_file_with_embed(spec.source_id, spec.name, spec.mime, spec.size, spec.embed, spec.style);
  builder.encode()
}

/// Resolve the canonical bound blob `sourceId` on an Attachment Page.
///
/// Resolution priority:
/// 1. Any non-citation `myoxus:attachment` or `myoxus:image` block whose
///    normalized `prop:sourceId` matches `expected_source_blob_key`.
/// 2. Otherwise, the sole non-citation `myoxus:attachment` block on the page
///    (handles replacing the attachment in the editor).
/// 3. Otherwise, when `allow_image_fallback` is true (bound file is a
///    standalone image) and zero `myoxus:attachment` blocks exist, the sole
///    `myoxus:image` block (handles `turnIntoImageBlock` conversion).
/// 4. Otherwise fail closed with [`BoundAttachmentError::NoCandidate`] or
///    [`BoundAttachmentError::Ambiguous`].
pub fn resolve_bound_attachment_source_id(
  update: &[u8],
  expected_source_blob_key: Option<&str>,
  allow_image_fallback: bool,
) -> Result<String, BoundAttachmentError> {
  let doc = decode_doc(update)?;
  let blocks = doc.get_or_insert_map("blocks");
  let txn = doc.transact();
  let selected = select_bound_candidate(&blocks, &txn, expected_source_blob_key, allow_image_fallback)?;
  Ok(selected.source_id)
}

/// Patch the bound attachment block on an existing Attachment Page in-place,
/// updating ONLY `prop:sourceId`, `prop:name`, `prop:type`, and `prop:size`
/// (or inserting a new `myoxus:attachment` block into the page's note if the
/// original block was removed) so companion user notes are never clobbered.
pub fn patch_bound_attachment_in_yjs(
  existing_update: &[u8],
  expected_source_blob_key: Option<&str>,
  allow_image_fallback: bool,
  fallback_title: &str,
  spec: &AttachmentBlockSpec<'_>,
) -> Result<Vec<u8>, String> {
  let doc = decode_doc(existing_update).map_err(|error| error.to_string())?;
  let blocks = doc.get_or_insert_map("blocks");

  let target_block = {
    let txn = doc.transact();
    match select_bound_candidate(&blocks, &txn, expected_source_blob_key, allow_image_fallback) {
      Ok(candidate) => Some(candidate),
      Err(BoundAttachmentError::NoCandidate) => None,
      // When multiple non-matching attachment blocks exist during an inbound
      // Git update or GitWins resolution, fall back to inserting a fresh bound
      // attachment block rather than guessing which user block to overwrite.
      Err(BoundAttachmentError::Ambiguous { .. }) => None,
      Err(error) => return Err(error.to_string()),
    }
  };

  if let Some(candidate) = target_block {
    let mut txn = doc.transact_mut();
    if let Some(Out::YMap(block)) = blocks.get(&txn, &candidate.block_id) {
      let source_prop = native_block_property(&block, &txn, "sourceId");
      let size_prop = native_block_property(&block, &txn, "size");
      block.insert(&mut txn, source_prop.as_str(), spec.source_id);
      block.insert(&mut txn, size_prop.as_str(), Any::from(spec.size as f64));
      if candidate.flavour == "myoxus:attachment" {
        let name_prop = native_block_property(&block, &txn, "name");
        let type_prop = native_block_property(&block, &txn, "type");
        block.insert(&mut txn, name_prop.as_str(), spec.name);
        block.insert(&mut txn, type_prop.as_str(), spec.mime);
      }
      return Ok(txn.encode_state_as_update_v1(&StateVector::default()));
    }
  }

  // No matching bound block exists: append a new `myoxus:attachment` under the
  // existing page's first `myoxus:note` block while preserving companion notes.
  let note_block_id = {
    let txn = doc.transact();
    find_primary_note_block_id(&blocks, &txn)
  };
  let Some(note_id) = note_block_id else {
    return Ok(build_attachment_page_yjs(fallback_title, spec));
  };

  let mut txn = doc.transact_mut();
  let new_block_id = format!("git-sync-att-{}", Uuid::new_v4().simple());
  let (block, _) = create_yjs_block(&blocks, &mut txn, &new_block_id, "myoxus:attachment");
  block.insert(&mut txn, "prop:sourceId", spec.source_id);
  block.insert(&mut txn, "prop:name", spec.name);
  block.insert(&mut txn, "prop:type", spec.mime);
  block.insert(&mut txn, "prop:size", Any::from(spec.size as f64));
  block.insert(&mut txn, "prop:embed", spec.embed);
  if let Some(style) = spec.style {
    block.insert(&mut txn, "prop:style", style);
  }
  if let Some(Out::YMap(note)) = blocks.get(&txn, &note_id)
    && let Some(Out::YArray(children)) = note.get(&txn, "sys:children")
  {
    children.push_back(&mut txn, new_block_id.as_str());
    return Ok(txn.encode_state_as_update_v1(&StateVector::default()));
  }

  drop(txn);
  Ok(build_attachment_page_yjs(fallback_title, spec))
}

fn decode_doc(update: &[u8]) -> Result<Doc, BoundAttachmentError> {
  if update.is_empty() {
    return Err(BoundAttachmentError::DecodeFailed("empty Yjs snapshot".into()));
  }
  let doc = Doc::new();
  {
    let mut txn = doc.transact_mut();
    let parsed = Update::decode_v1(update).map_err(|error| BoundAttachmentError::DecodeFailed(error.to_string()))?;
    txn
      .apply_update(parsed)
      .map_err(|error| BoundAttachmentError::DecodeFailed(error.to_string()))?;
  }
  Ok(doc)
}

fn normalize_key(raw: &str) -> String {
  raw.trim().trim_start_matches('/').to_string()
}

fn collect_reachable_block_ids<T: ReadTxn>(blocks: &yrs::MapRef, txn: &T) -> Option<HashSet<String>> {
  let mut root_ids = Vec::new();
  for (id, value) in blocks.iter(txn) {
    let Out::YMap(block) = value else {
      continue;
    };
    let flavour = block_string(&block, txn, "flavour").unwrap_or_default();
    if resolve_flavour(&flavour) == "myoxus:page" {
      root_ids.push(id.to_string());
    }
  }
  if root_ids.is_empty() {
    return None;
  }
  let mut visited = HashSet::new();
  let mut queue = VecDeque::new();
  for root in root_ids {
    if visited.insert(root.clone()) {
      queue.push_back(root);
    }
  }
  while let Some(current_id) = queue.pop_front() {
    let Some(Out::YMap(block)) = blocks.get(txn, &current_id) else {
      continue;
    };
    for child_id in block_children(&block, txn) {
      if visited.insert(child_id.clone()) {
        queue.push_back(child_id);
      }
    }
  }
  Some(visited)
}

fn collect_candidates<T: ReadTxn>(blocks: &yrs::MapRef, txn: &T) -> Vec<CandidateBlock> {
  let reachable = collect_reachable_block_ids(blocks, txn);
  let mut candidates = Vec::new();
  for (id, value) in blocks.iter(txn) {
    if reachable.as_ref().is_some_and(|set| !set.contains(id)) {
      continue;
    }
    let Out::YMap(block) = value else {
      continue;
    };
    let raw_flavour = block_string(&block, txn, "flavour").unwrap_or_default();
    let flavour = match resolve_flavour(&raw_flavour) {
      "myoxus:attachment" => {
        if block_prop_string(&block, txn, "style").as_deref() == Some("citation") {
          continue;
        }
        "myoxus:attachment"
      }
      "myoxus:image" => "myoxus:image",
      _ => continue,
    };
    let Some(raw_source) = block_prop_string(&block, txn, "sourceId") else {
      continue;
    };
    if !portable_asset_key(&raw_source) {
      continue;
    }
    let source_id = normalize_key(&raw_source);
    if source_id.is_empty() {
      continue;
    }
    candidates.push(CandidateBlock {
      block_id: id.to_string(),
      flavour,
      source_id,
    });
  }
  candidates.sort_by(|a, b| a.block_id.cmp(&b.block_id));
  candidates
}

fn select_bound_candidate<T: ReadTxn>(
  blocks: &yrs::MapRef,
  txn: &T,
  expected_source_blob_key: Option<&str>,
  allow_image_fallback: bool,
) -> Result<CandidateBlock, BoundAttachmentError> {
  let candidates = collect_candidates(blocks, txn);
  if let Some(expected) = expected_source_blob_key.map(normalize_key).filter(|k| !k.is_empty())
    && let Some(matched) = candidates.iter().find(|candidate| candidate.source_id == expected)
  {
    return Ok(matched.clone());
  }

  let attachments: Vec<CandidateBlock> = candidates
    .iter()
    .filter(|candidate| candidate.flavour == "myoxus:attachment")
    .cloned()
    .collect();
  match attachments.len() {
    1 => return Ok(attachments.into_iter().next().expect("checked len == 1")),
    count if count > 1 => return Err(BoundAttachmentError::Ambiguous { count }),
    _ => {}
  }

  if allow_image_fallback {
    let images: Vec<CandidateBlock> = candidates
      .into_iter()
      .filter(|candidate| candidate.flavour == "myoxus:image")
      .collect();
    return match images.len() {
      1 => Ok(images.into_iter().next().expect("checked len == 1")),
      count if count > 1 => Err(BoundAttachmentError::Ambiguous { count }),
      _ => Err(BoundAttachmentError::NoCandidate),
    };
  }

  Err(BoundAttachmentError::NoCandidate)
}

fn find_primary_note_block_id<T: ReadTxn>(blocks: &yrs::MapRef, txn: &T) -> Option<String> {
  let reachable = collect_reachable_block_ids(blocks, txn);
  let mut note_ids = Vec::new();
  for (id, value) in blocks.iter(txn) {
    if reachable.as_ref().is_some_and(|set| !set.contains(id)) {
      continue;
    }
    let Out::YMap(block) = value else {
      continue;
    };
    let flavour = block_string(&block, txn, "flavour").unwrap_or_default();
    if resolve_flavour(&flavour) == "myoxus:note" {
      note_ids.push(id.to_string());
    }
  }
  note_ids.sort();
  note_ids.into_iter().next()
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::{YjsTextSegment, extract_text_from_yjs};

  #[test]
  fn build_attachment_page_sets_expected_embed_and_style_props() {
    let spec = AttachmentBlockSpec {
      source_id: "git-sync/p1/objects/abc",
      name: "report.pdf",
      mime: "application/pdf",
      size: 4096,
      embed: true,
      style: Some("pdf"),
    };
    let yjs = build_attachment_page_yjs("report", &spec);
    let resolved = resolve_bound_attachment_source_id(&yjs, Some("git-sync/p1/objects/abc"), false).unwrap();
    assert_eq!(resolved, "git-sync/p1/objects/abc");

    let doc = decode_doc(&yjs).unwrap();
    let blocks = doc.get_or_insert_map("blocks");
    let txn = doc.transact();
    let attachment = blocks
      .iter(&txn)
      .find_map(|(_, value)| match value {
        Out::YMap(block) if block_string(&block, &txn, "flavour").as_deref() == Some("myoxus:attachment") => {
          Some(block)
        }
        _ => None,
      })
      .expect("attachment block present");
    assert_eq!(
      block_prop_string(&attachment, &txn, "sourceId").as_deref(),
      Some("git-sync/p1/objects/abc")
    );
    assert_eq!(
      block_prop_string(&attachment, &txn, "name").as_deref(),
      Some("report.pdf")
    );
    assert_eq!(
      block_prop_string(&attachment, &txn, "type").as_deref(),
      Some("application/pdf")
    );
    assert_eq!(attachment.get(&txn, "prop:embed"), Some(Out::Any(Any::Bool(true))));
    assert_eq!(block_prop_string(&attachment, &txn, "style").as_deref(), Some("pdf"));
    assert_eq!(attachment.get(&txn, "prop:size"), Some(Out::Any(Any::from(4096.0))));
    drop(txn);
    // Verify native_snapshot accepts the generated attachment page cleanly
    // (no JS BigInt incompatibility in `prop:size`).
    let snapshot = crate::document_to_snapshot(&yjs, "doc-1", "Quarterly Report")
      .expect("attachment page must convert cleanly to native snapshot");
    assert_eq!(snapshot["meta"]["title"], "Quarterly Report");
  }

  #[test]
  fn patch_bound_attachment_preserves_companion_notes_and_updates_only_metadata() {
    let mut builder = YjsDocumentBuilder::new("Quarterly Report");
    builder.push_file_with_embed(
      "git-sync/p1/objects/v1",
      "report.pdf",
      "application/pdf",
      100,
      true,
      Some("pdf"),
    );
    builder.push_paragraph(&[YjsTextSegment::plain("Important companion user note about Q1.")]);
    let existing = builder.encode();

    let updated = patch_bound_attachment_in_yjs(
      &existing,
      Some("git-sync/p1/objects/v1"),
      false,
      "Quarterly Report",
      &AttachmentBlockSpec {
        source_id: "git-sync/p1/objects/v2",
        name: "report-v2.pdf",
        mime: "application/pdf",
        size: 250,
        embed: true,
        style: Some("pdf"),
      },
    )
    .unwrap();

    let extracted = extract_text_from_yjs(&updated).unwrap();
    assert!(
      extracted.markdown.contains("Important companion user note about Q1."),
      "companion user note must survive inbound binary update: {}",
      extracted.markdown
    );
    assert_eq!(
      resolve_bound_attachment_source_id(&updated, Some("git-sync/p1/objects/v2"), false).unwrap(),
      "git-sync/p1/objects/v2"
    );
  }

  #[test]
  fn resolve_bound_attachment_handles_replacement_image_fallback_and_fail_closed_ambiguity() {
    // Replacement: sole attachment with new sourceId resolves cleanly.
    let mut builder = YjsDocumentBuilder::new("Report");
    builder.push_file_with_embed(
      "user-upload-v2",
      "report.pdf",
      "application/pdf",
      512,
      true,
      Some("pdf"),
    );
    let replaced = builder.encode();
    assert_eq!(
      resolve_bound_attachment_source_id(&replaced, Some("git-sync/p1/objects/v1"), false).unwrap(),
      "user-upload-v2"
    );

    // Removed attachment on a PDF page with a companion image must fail closed (not export the image as PDF!).
    let mut pdf_removed = YjsDocumentBuilder::new("Report");
    pdf_removed.push_image("companion-screenshot", "screenshot");
    let pdf_removed_bytes = pdf_removed.encode();
    assert_eq!(
      resolve_bound_attachment_source_id(&pdf_removed_bytes, Some("git-sync/p1/objects/v1"), false),
      Err(BoundAttachmentError::NoCandidate)
    );
    // Standalone image converted via turnIntoImageBlock resolves when image fallback is allowed.
    assert_eq!(
      resolve_bound_attachment_source_id(&pdf_removed_bytes, Some("git-sync/p1/objects/v1"), true).unwrap(),
      "companion-screenshot"
    );

    // Ambiguous: two non-matching attachments fail closed.
    let mut ambiguous = YjsDocumentBuilder::new("Report");
    ambiguous.push_file_with_embed("blob-a", "a.pdf", "application/pdf", 10, true, Some("pdf"));
    ambiguous.push_file_with_embed("blob-b", "b.pdf", "application/pdf", 20, true, Some("pdf"));
    let ambiguous_bytes = ambiguous.encode();
    assert_eq!(
      resolve_bound_attachment_source_id(&ambiguous_bytes, Some("git-sync/p1/objects/v1"), false),
      Err(BoundAttachmentError::Ambiguous { count: 2 })
    );
  }

  #[test]
  fn patch_inserts_attachment_when_original_block_was_deleted_while_preserving_notes() {
    let mut builder = YjsDocumentBuilder::new("Report");
    builder.push_paragraph(&[YjsTextSegment::plain("Keep these notes intact.")]);
    let existing = builder.encode();

    let patched = patch_bound_attachment_in_yjs(
      &existing,
      Some("git-sync/p1/objects/v1"),
      false,
      "Report",
      &AttachmentBlockSpec {
        source_id: "git-sync/p1/objects/v2",
        name: "report.pdf",
        mime: "application/pdf",
        size: 300,
        embed: true,
        style: Some("pdf"),
      },
    )
    .unwrap();

    let extracted = extract_text_from_yjs(&patched).unwrap();
    assert!(extracted.markdown.contains("Keep these notes intact."));
    assert_eq!(
      resolve_bound_attachment_source_id(&patched, Some("git-sync/p1/objects/v2"), false).unwrap(),
      "git-sync/p1/objects/v2"
    );
  }
}
