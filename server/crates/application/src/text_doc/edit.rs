// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Pure-Yjs structured read & live body-edit delta builder for `TextDocument`
//! MCP tools (`WD-13`).
//!
//! Keeps all `yrs` mutation and guard-validation logic inside `myoxus-application`
//! so `myoxus-mcp` remains a thin transport adapter with zero direct `yrs`
//! dependency.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;
use yjs::text_doc_guard::{
  TEXT_DOC_MAX_UPDATE_BYTES, TEXT_DOC_ROOT_KEY, TextDocBlockKind, TextDocGuardError, extract_text_doc_blocks_from_doc,
  validate_text_doc_update,
};
use yrs::updates::decoder::DecodeLimits;
use yrs::{Any, ClientID, Doc, Map, MapPrelim, OffsetKind, Options, Out, ReadTxn, Text, TextPrelim, Transact, Update};

use super::text_extract::{collect_body_heading_levels, decode_text_doc_yjs};
use super::yjs_schema::{BODY_STORY_ID, root_keys, story_keys};

/// Maximum operations accepted in one atomic `text_doc_edit` batch.
pub const MAX_TEXT_DOC_EDIT_OPS: usize = 50;
/// Maximum total UTF-8 text bytes accepted across one `text_doc_edit` or seed batch.
pub const MAX_TEXT_DOC_EDIT_TEXT_BYTES: usize = 512 * 1024;
/// Maximum initial paragraphs accepted when creating a seeded `text_doc_create`.
pub const MAX_TEXT_DOC_CREATE_PARAGRAPHS: usize = 200;

/// Structured error returned by [`read_text_doc_blocks`] and [`build_text_doc_edit_delta`].
#[derive(Debug, Error)]
pub enum TextDocEditError {
  #[error("{0}")]
  NotFound(String),
  #[error("{0}")]
  InvalidInput(String),
  #[error(transparent)]
  Guard(#[from] TextDocGuardError),
}

/// One readable block projected from a `myoxus:text-doc` Yjs snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextDocReadBlock {
  pub block_id: String,
  pub story_id: String,
  pub order: String,
  pub kind: String,
  pub text: String,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub heading_level: Option<u8>,
}

/// Full pure-Yjs structural projection of a `TextDocument`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextDocReadView {
  pub blocks: Vec<TextDocReadBlock>,
  pub headings: Vec<String>,
  pub total_blocks: usize,
  pub word_count: usize,
  pub story_count: usize,
  pub partial: bool,
}

/// One live collaborative mutation inside `text_doc_edit`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextDocEditOp {
  InsertParagraph {
    text: String,
    after_block_id: Option<String>,
  },
  AppendText {
    block_id: String,
    text: String,
  },
  ReplaceParagraphText {
    block_id: String,
    text: String,
  },
  DeleteParagraph {
    block_id: String,
  },
  SetHeadingLevel {
    block_id: String,
    level: Option<u8>,
  },
}

/// Extract ordered blocks, headings, word count, and story count strictly from
/// `myoxus:text-doc` Yjs bytes.
pub fn read_text_doc_blocks(snapshot: &[u8]) -> Result<TextDocReadView, TextDocEditError> {
  if snapshot.is_empty() {
    return Ok(TextDocReadView {
      blocks: Vec::new(),
      headings: Vec::new(),
      total_blocks: 0,
      word_count: 0,
      story_count: 0,
      partial: false,
    });
  }
  let doc = decode_text_doc_yjs(snapshot).map_err(|err| TextDocEditError::InvalidInput(err.to_string()))?;
  let extracted = extract_text_doc_blocks_from_doc(&doc)?;
  let heading_levels: BTreeMap<String, u8> = collect_body_heading_levels(&doc);
  let story_count = {
    let txn = doc.transact();
    txn
      .get_map(TEXT_DOC_ROOT_KEY)
      .and_then(|root| match root.get(&txn, root_keys::STORIES) {
        Some(Out::YMap(stories)) => Some(stories.len(&txn) as usize),
        _ => None,
      })
      .unwrap_or(0)
  };

  let mut headings = Vec::new();
  let mut word_count = 0usize;
  let mut blocks = Vec::with_capacity(extracted.blocks.len());
  for block in extracted.blocks {
    let is_body = block.story_id == BODY_STORY_ID;
    let heading_level = if is_body && block.kind == TextDocBlockKind::Paragraph {
      heading_levels.get(&block.id).copied()
    } else {
      None
    };
    if is_body {
      let trimmed = block.final_text.trim();
      if !trimmed.is_empty() {
        word_count = word_count.saturating_add(trimmed.split_whitespace().count());
        if heading_level.is_some() {
          headings.push(trimmed.split_whitespace().collect::<Vec<_>>().join(" "));
        }
      }
    }
    blocks.push(TextDocReadBlock {
      block_id: block.id,
      story_id: block.story_id,
      order: block.order,
      kind: match block.kind {
        TextDocBlockKind::Paragraph => "paragraph".to_string(),
        TextDocBlockKind::Table => "table".to_string(),
      },
      text: block.final_text,
      heading_level,
    });
  }

  let total_blocks = blocks.len();
  Ok(TextDocReadView {
    blocks,
    headings,
    total_blocks,
    word_count,
    story_count,
    partial: extracted.extraction_partial,
  })
}

/// Build and locally guard-validate a minimal Yjs v1 delta applying `ops` onto
/// the `body` story of `current_snapshot`.
///
/// Returns `(delta_bytes, affected_block_ids)`.
pub fn build_text_doc_edit_delta(
  current_snapshot: &[u8],
  ops: &[TextDocEditOp],
) -> Result<(Vec<u8>, Vec<String>), TextDocEditError> {
  if ops.is_empty() {
    return Err(TextDocEditError::InvalidInput(
      "at least one edit operation is required".to_string(),
    ));
  }
  if ops.len() > MAX_TEXT_DOC_EDIT_OPS {
    return Err(TextDocEditError::InvalidInput(format!(
      "edit batch exceeds maximum of {MAX_TEXT_DOC_EDIT_OPS} operations"
    )));
  }
  if current_snapshot.len() > TEXT_DOC_MAX_UPDATE_BYTES {
    return Err(TextDocEditError::Guard(TextDocGuardError::ExceedsMaxBytes));
  }

  let mut total_text_bytes = 0usize;
  for op in ops {
    match op {
      TextDocEditOp::InsertParagraph { text, .. }
      | TextDocEditOp::AppendText { text, .. }
      | TextDocEditOp::ReplaceParagraphText { text, .. } => {
        total_text_bytes = total_text_bytes.saturating_add(text.len());
      }
      TextDocEditOp::SetHeadingLevel { level: Some(lvl), .. } if !(1..=6).contains(lvl) => {
        return Err(TextDocEditError::InvalidInput(
          "heading level must be between 1 and 6, or null to clear".to_string(),
        ));
      }
      TextDocEditOp::DeleteParagraph { .. } | TextDocEditOp::SetHeadingLevel { .. } => {}
    }
  }
  if total_text_bytes > MAX_TEXT_DOC_EDIT_TEXT_BYTES {
    return Err(TextDocEditError::InvalidInput(format!(
      "edit batch text exceeds maximum of {MAX_TEXT_DOC_EDIT_TEXT_BYTES} bytes"
    )));
  }

  let client_bytes = Uuid::new_v4().into_bytes();
  // Keep random client IDs within 32 bits (safe for both 53-bit Yjs JS interop and `small-client`).
  let random_client_id = u64::from(u32::from_le_bytes(client_bytes[..4].try_into().expect("4 bytes")));
  let doc = Doc::with_options(Options {
    client_id: ClientID::new(if random_client_id == 0 { 1 } else { random_client_id }),
    offset_kind: OffsetKind::Utf16,
    ..Default::default()
  });

  if !current_snapshot.is_empty() {
    let base = Update::decode_v1_with_limits(
      current_snapshot,
      &DecodeLimits::default().with_reject_trailing_bytes(true),
    )
    .map_err(|err| TextDocEditError::InvalidInput(format!("invalid current Yjs snapshot: {err}")))?;
    let mut txn = doc.transact_mut();
    txn
      .apply_update(base)
      .map_err(|err| TextDocEditError::InvalidInput(format!("failed to apply current Yjs snapshot: {err}")))?;
  }

  let before_sv = doc.transact().state_vector();
  let mut affected_block_ids = Vec::with_capacity(ops.len());

  {
    let mut txn = doc.transact_mut();
    let Some(root) = txn.get_map(TEXT_DOC_ROOT_KEY) else {
      return Err(TextDocEditError::Guard(TextDocGuardError::MissingRoot));
    };
    let Some(Out::YMap(stories)) = root.get(&txn, root_keys::STORIES) else {
      return Err(TextDocEditError::Guard(TextDocGuardError::InvalidStructure(
        "stories must be a Y.Map",
      )));
    };
    let Some(Out::YMap(body)) = stories.get(&txn, BODY_STORY_ID) else {
      return Err(TextDocEditError::Guard(TextDocGuardError::InvalidStructure(
        "missing body story",
      )));
    };
    let Some(Out::YMap(blocks)) = body.get(&txn, story_keys::BLOCKS) else {
      return Err(TextDocEditError::Guard(TextDocGuardError::InvalidStructure(
        "body.blocks must be a Y.Map",
      )));
    };

    for op in ops {
      match op {
        TextDocEditOp::InsertParagraph { text, after_block_id } => {
          let ordered = ordered_body_blocks(&blocks, &txn);
          let (prev_order, next_order) = match after_block_id.as_deref() {
            None => (ordered.last().map(|(_, ord)| ord.as_str()), None),
            Some(after_id) => {
              let pos = ordered
                .iter()
                .position(|(id, _)| id == after_id)
                .ok_or_else(|| TextDocEditError::NotFound(format!("body block '{after_id}' not found")))?;
              let prev = Some(ordered[pos].1.as_str());
              let next = ordered.get(pos + 1).map(|(_, ord)| ord.as_str());
              (prev, next)
            }
          };
          let order = yjs::order_key::generate_base_key_between(prev_order, next_order)
            .map_err(|_| TextDocEditError::InvalidInput("failed to allocate block order key".to_string()))?;

          let block_id = format!("p-{}", Uuid::new_v4());
          let block_map = blocks.insert(&mut txn, block_id.as_str(), MapPrelim::default());
          block_map.insert(&mut txn, "order", Any::String(order.into()));
          block_map.insert(&mut txn, "kind", Any::String("para".into()));
          block_map.insert(&mut txn, "text", TextPrelim::new(text.as_str()));
          affected_block_ids.push(block_id);
        }
        TextDocEditOp::AppendText { block_id, text } => {
          let block_map = require_body_para_block(&blocks, &txn, block_id)?;
          let ytext = ensure_para_ytext(&block_map, &mut txn);
          let end = ytext.len(&txn);
          if !text.is_empty() {
            ytext.insert(&mut txn, end, text.as_str());
          }
          affected_block_ids.push(block_id.clone());
        }
        TextDocEditOp::ReplaceParagraphText { block_id, text } => {
          // Plain-text replacement replaces the full Y.Text range while keeping paragraph props/mark/section intact.
          let block_map = require_body_para_block(&blocks, &txn, block_id)?;
          let ytext = ensure_para_ytext(&block_map, &mut txn);
          let len = ytext.len(&txn);
          if len > 0 {
            ytext.remove_range(&mut txn, 0, len);
          }
          if !text.is_empty() {
            ytext.insert(&mut txn, 0, text.as_str());
          }
          affected_block_ids.push(block_id.clone());
        }
        TextDocEditOp::DeleteParagraph { block_id } => {
          let _ = require_body_para_block(&blocks, &txn, block_id)?;
          if blocks.len(&txn) <= 1 {
            return Err(TextDocEditError::InvalidInput(
              "cannot delete the last remaining block in body".to_string(),
            ));
          }
          blocks.remove(&mut txn, block_id.as_str());
          affected_block_ids.push(block_id.clone());
        }
        TextDocEditOp::SetHeadingLevel { block_id, level } => {
          let block_map = require_body_para_block(&blocks, &txn, block_id)?;
          // OOXML outlineLvl is 0-based (0..=8 -> headings 1..=9); 9 explicitly overrides style-inherited headings.
          let outline_value = Any::from(f64::from(level.map_or(9, |lvl| lvl - 1)));
          match block_map.get(&txn, "props") {
            Some(Out::YMap(props_map)) => {
              props_map.remove(&mut txn, "outlineLvl");
              props_map.insert(&mut txn, "outlineLevel", outline_value);
            }
            Some(Out::Any(Any::Map(existing))) => {
              let mut updated: HashMap<String, Any> = existing.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
              updated.remove("outlineLvl");
              updated.insert("outlineLevel".to_string(), outline_value);
              block_map.insert(&mut txn, "props", Any::Map(Arc::new(updated)));
            }
            None => {
              let mut map = HashMap::new();
              map.insert("outlineLevel".to_string(), outline_value);
              block_map.insert(&mut txn, "props", Any::Map(Arc::new(map)));
            }
            Some(_) => {
              return Err(TextDocEditError::Guard(TextDocGuardError::InvalidStructure(
                "paragraph props must be a map",
              )));
            }
          }
          affected_block_ids.push(block_id.clone());
        }
      }
    }
  }

  let delta = doc.transact().encode_state_as_update_v1(&before_sv);
  validate_text_doc_update(current_snapshot, &delta, false)?;
  Ok((delta, affected_block_ids))
}

fn ordered_body_blocks<T: ReadTxn>(blocks: &yrs::MapRef, txn: &T) -> Vec<(String, String)> {
  let mut items: Vec<(String, String)> = blocks
    .iter(txn)
    .filter_map(|(id, out)| {
      let Out::YMap(block_map) = out else {
        return None;
      };
      let order = match block_map.get(txn, "order") {
        Some(Out::Any(Any::String(s))) => s.to_string(),
        _ => String::new(),
      };
      Some((id.to_string(), order))
    })
    .collect();
  items.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
  items
}

fn require_body_para_block<T: ReadTxn>(
  blocks: &yrs::MapRef,
  txn: &T,
  block_id: &str,
) -> Result<yrs::MapRef, TextDocEditError> {
  let Some(Out::YMap(block_map)) = blocks.get(txn, block_id) else {
    return Err(TextDocEditError::NotFound(format!("body block '{block_id}' not found")));
  };
  let is_para = matches!(block_map.get(txn, "kind"), Some(Out::Any(Any::String(k))) if k.as_ref() == "para");
  if !is_para {
    return Err(TextDocEditError::InvalidInput(format!(
      "body block '{block_id}' is not a text paragraph"
    )));
  }
  Ok(block_map)
}

fn ensure_para_ytext(block_map: &yrs::MapRef, txn: &mut yrs::TransactionMut<'_>) -> yrs::TextRef {
  match block_map.get(txn, "text") {
    Some(Out::YText(t)) => t,
    _ => block_map.insert(txn, "text", TextPrelim::new("")),
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use craft_wordmodel::{Document, Paragraph, Run, para_block};

  #[test]
  fn reads_and_edits_body_paragraphs_and_headings_with_guard_validation() {
    let mut para = Paragraph::new();
    para.text = "Hello World".into();
    para.runs.push(Run {
      len: para.text.len(),
      props: Default::default(),
    });
    let mut doc = Document::default();
    doc.body = vec![para_block(para)];
    let seeded = crate::text_doc::seed_text_doc_yjs(&doc).expect("seed");

    let initial = read_text_doc_blocks(&seeded.initial_yjs_update).expect("initial read");
    assert_eq!(initial.total_blocks, 1);
    assert_eq!(initial.blocks[0].text, "Hello World");
    let first_id = initial.blocks[0].block_id.clone();

    let (delta, affected) = build_text_doc_edit_delta(
      &seeded.initial_yjs_update,
      &[
        TextDocEditOp::SetHeadingLevel {
          block_id: first_id.clone(),
          level: Some(1),
        },
        TextDocEditOp::InsertParagraph {
          text: "Second paragraph".to_string(),
          after_block_id: Some(first_id.clone()),
        },
        TextDocEditOp::AppendText {
          block_id: first_id.clone(),
          text: "!".to_string(),
        },
      ],
    )
    .expect("build delta");
    assert_eq!(affected.len(), 3);
    let inserted_id = affected[1].clone();

    let merged_doc = decode_text_doc_yjs(&seeded.initial_yjs_update).expect("decode");
    {
      let upd = Update::decode_v1_with_limits(&delta, &DecodeLimits::default().with_reject_trailing_bytes(true))
        .expect("decode delta");
      merged_doc.transact_mut().apply_update(upd).expect("apply");
    }
    let merged = merged_doc
      .transact()
      .encode_state_as_update_v1(&yrs::StateVector::default());
    let after = read_text_doc_blocks(&merged).expect("after read");
    assert_eq!(after.total_blocks, 2);
    assert_eq!(after.blocks[0].text, "Hello World!");
    assert_eq!(after.blocks[0].heading_level, Some(1));
    assert_eq!(after.blocks[1].block_id, inserted_id);
    assert_eq!(after.blocks[1].text, "Second paragraph");
    assert_eq!(after.headings, vec!["Hello World!"]);

    // Clearing heading level writes explicit outlineLevel=9 to override style inheritance.
    let (clear_delta, _) = build_text_doc_edit_delta(
      &merged,
      &[TextDocEditOp::SetHeadingLevel {
        block_id: first_id.clone(),
        level: None,
      }],
    )
    .expect("clear heading");
    let cleared_doc = decode_text_doc_yjs(&merged).expect("decode merged");
    {
      let upd = Update::decode_v1_with_limits(&clear_delta, &DecodeLimits::default().with_reject_trailing_bytes(true))
        .expect("decode clear");
      cleared_doc.transact_mut().apply_update(upd).expect("apply clear");
    }
    let cleared = cleared_doc
      .transact()
      .encode_state_as_update_v1(&yrs::StateVector::default());
    let after_clear = read_text_doc_blocks(&cleared).expect("read cleared");
    assert_eq!(after_clear.blocks[0].heading_level, None);
    assert!(after_clear.headings.is_empty());

    // Deleting the last remaining block must be rejected.
    let err = build_text_doc_edit_delta(
      &seeded.initial_yjs_update,
      &[TextDocEditOp::DeleteParagraph { block_id: first_id }],
    )
    .expect_err("cannot delete last block");
    assert!(matches!(err, TextDocEditError::InvalidInput(_)));
  }
}
