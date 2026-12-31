// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Word comment anchor coordinate validation, Yjs `CommentAnchor` delta
//! generation (`WD-10a`), and imported `.docx` comment extraction (`WD-10b`).

use std::collections::HashMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use yjs::WORD_DOC_MAX_UPDATE_BYTES;
use yrs::types::Delta;
use yrs::updates::decoder::DecodeLimits;
use yrs::{Any, Doc, In, Map, MapPrelim, OffsetKind, Options, Out, ReadTxn, Text, Transact, Update};

/// Maximum UTF-8 byte length accepted for `storyId` and `paraId`.
pub const MAX_WORD_COMMENT_ID_BYTES: usize = 256;
/// Maximum UTF-8 byte length accepted for an optional comment quote.
pub const MAX_WORD_COMMENT_QUOTE_BYTES: usize = 8192;
const MAX_DURABLE_ID_RETRIES: usize = 8;

/// Extracted external `.docx` comment metadata ready for Postgres ingestion
/// (full extraction implemented in `WD-10b`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedWordDocComment {
  pub word_durable_id: String,
  pub parent_word_durable_id: Option<String>,
  pub external_author: String,
  pub author_initials: Option<String>,
  pub date_utc: Option<String>,
  pub resolved: bool,
  pub body_text: String,
}

/// Extract imported `.docx` comments for Postgres ingestion (stub until `WD-10b`).
pub fn extract_imported_word_doc_comments(_doc: &craft_wordmodel::Document) -> Vec<ImportedWordDocComment> {
  Vec::new()
}

/// Coordinates referencing a paragraph range inside a `WordDocument` Yjs snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WordDocCommentAnchorSpec {
  pub story_id: String,
  pub para_id: String,
  pub start_rel_pos: usize,
  pub end_rel_pos: usize,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub quote: Option<String>,
}

/// Typed validation error returned before inserting a Postgres comment row.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum WordDocCommentAnchorError {
  #[error("invalid Word comment anchor: {0}")]
  Invalid(String),
  #[error("Word document Yjs snapshot is unavailable or invalid: {0}")]
  Snapshot(String),
}

/// Generate a fresh 8-uppercase-hex Word durable identifier (`w14:paraId` / `w15:durableId`).
pub fn generate_word_durable_id() -> String {
  let raw = uuid::Uuid::new_v4().as_bytes()[..4]
    .iter()
    .fold(0u32, |acc, b| (acc << 8) | u32::from(*b));
  // Word reserves 0x00000000 and >= 0x80000000.
  let masked = (raw & 0x7FFF_FFFE).max(1);
  format!("{masked:08X}")
}

/// Validate syntactic bounds on `(story_id, para_id, start_rel_pos, end_rel_pos, quote)`
/// for both live Yjs-anchored and quote-only (signed/read-only) comment creation.
pub fn validate_comment_anchor_spec(anchor: &WordDocCommentAnchorSpec) -> Result<(), WordDocCommentAnchorError> {
  let story_id = anchor.story_id.trim();
  let para_id = anchor.para_id.trim();
  if story_id.is_empty() || para_id.is_empty() {
    return Err(WordDocCommentAnchorError::Invalid(
      "storyId and paraId are required".to_owned(),
    ));
  }
  if story_id.len() > MAX_WORD_COMMENT_ID_BYTES || para_id.len() > MAX_WORD_COMMENT_ID_BYTES {
    return Err(WordDocCommentAnchorError::Invalid(
      "storyId and paraId exceed maximum length".to_owned(),
    ));
  }
  if anchor.start_rel_pos > anchor.end_rel_pos {
    return Err(WordDocCommentAnchorError::Invalid(
      "startRelPos must not exceed endRelPos".to_owned(),
    ));
  }
  if anchor
    .quote
    .as_ref()
    .is_some_and(|q| q.len() > MAX_WORD_COMMENT_QUOTE_BYTES)
  {
    return Err(WordDocCommentAnchorError::Invalid(
      "quote exceeds maximum length".to_owned(),
    ));
  }
  Ok(())
}

/// Validate `(story_id, para_id, start_rel_pos, end_rel_pos)` against the current
/// UTF-16 Yjs snapshot and produce a minimal `CommentAnchor`-only Yjs v1 update
/// delta using a fresh random client ID and a collision-free durable ID.
pub fn validate_and_build_comment_anchor_delta(
  snapshot_bytes: &[u8],
  anchor: &WordDocCommentAnchorSpec,
) -> Result<(String, Vec<u8>), WordDocCommentAnchorError> {
  validate_comment_anchor_spec(anchor)?;
  if snapshot_bytes.len() > WORD_DOC_MAX_UPDATE_BYTES {
    return Err(WordDocCommentAnchorError::Snapshot(
      "snapshot exceeds maximum allowed size".to_owned(),
    ));
  }

  let start_u32 = u32::try_from(anchor.start_rel_pos)
    .map_err(|_| WordDocCommentAnchorError::Invalid("startRelPos overflows u32".to_owned()))?;
  let span_u32 = u32::try_from(anchor.end_rel_pos - anchor.start_rel_pos)
    .map_err(|_| WordDocCommentAnchorError::Invalid("anchor span overflows u32".to_owned()))?;

  let doc = Doc::with_options(Options {
    offset_kind: OffsetKind::Utf16,
    ..Default::default()
  });
  let story_id = anchor.story_id.trim();
  let para_id = anchor.para_id.trim();
  let update = Update::decode_v1_with_limits(
    snapshot_bytes,
    &DecodeLimits::default().with_reject_trailing_bytes(true),
  )
  .map_err(|err| WordDocCommentAnchorError::Snapshot(err.to_string()))?;
  {
    let mut txn = doc.transact_mut();
    txn
      .apply_update(update)
      .map_err(|err| WordDocCommentAnchorError::Snapshot(err.to_string()))?;
  }

  let sv = doc.transact().state_vector();
  let root = doc.get_or_insert_map(yjs::WORD_DOC_ROOT_KEY);
  let mut txn = doc.transact_mut();

  let Some(Out::YMap(stories)) = root.get(&txn, "stories") else {
    return Err(WordDocCommentAnchorError::Snapshot("missing stories map".to_owned()));
  };
  let Some(Out::YMap(story)) = stories.get(&txn, story_id) else {
    return Err(WordDocCommentAnchorError::Invalid(format!(
      "unknown storyId '{story_id}'"
    )));
  };
  let Some(Out::YMap(blocks)) = story.get(&txn, "blocks") else {
    return Err(WordDocCommentAnchorError::Invalid(format!(
      "story '{story_id}' has no blocks map"
    )));
  };
  let Some(Out::YMap(para)) = blocks.get(&txn, para_id) else {
    return Err(WordDocCommentAnchorError::Invalid(format!(
      "unknown paraId '{para_id}' in story '{story_id}'"
    )));
  };
  let Some(Out::YText(text)) = para.get(&txn, "text") else {
    return Err(WordDocCommentAnchorError::Invalid(format!(
      "block '{para_id}' is not a text paragraph"
    )));
  };
  let text_len = usize::try_from(text.len(&txn)).unwrap_or(0);
  if anchor.end_rel_pos > text_len {
    return Err(WordDocCommentAnchorError::Invalid(format!(
      "endRelPos {} exceeds paragraph length {}",
      anchor.end_rel_pos, text_len
    )));
  }

  let Some(Out::YMap(objects)) = root.get(&txn, "objects") else {
    return Err(WordDocCommentAnchorError::Snapshot("missing objects map".to_owned()));
  };

  let mut selected: Option<(String, String, String, String)> = None;
  for _ in 0..MAX_DURABLE_ID_RETRIES {
    let candidate = generate_word_durable_id();
    let start_id = format!("cstart-{candidate}");
    let end_id = format!("cend-{candidate}");
    if !objects.contains_key(&txn, start_id.as_str()) && !objects.contains_key(&txn, end_id.as_str()) {
      let pair_id = format!("pair-cm-{candidate}");
      selected = Some((candidate, start_id, end_id, pair_id));
      break;
    }
  }
  let Some((durable_id, start_id, end_id, pair_id)) = selected else {
    return Err(WordDocCommentAnchorError::Invalid(
      "failed to allocate a unique Word comment durableId".to_owned(),
    ));
  };

  let s_map = objects.insert(&mut txn, start_id.as_str(), MapPrelim::default());
  s_map.insert(&mut txn, "type", "commentStart");
  s_map.insert(&mut txn, "pairId", pair_id.as_str());
  s_map.insert(&mut txn, "wordDurableId", durable_id.as_str());
  let e_map = objects.insert(&mut txn, end_id.as_str(), MapPrelim::default());
  e_map.insert(&mut txn, "type", "commentEnd");
  e_map.insert(&mut txn, "pairId", pair_id.as_str());
  e_map.insert(&mut txn, "wordDurableId", durable_id.as_str());

  let start_embed = Any::Map(Arc::new(HashMap::from([(
    "objId".to_string(),
    Any::String(start_id.into()),
  )])));
  let end_embed = Any::Map(Arc::new(HashMap::from([(
    "objId".to_string(),
    Any::String(end_id.into()),
  )])));

  let mut deltas = Vec::with_capacity(4);
  if start_u32 > 0 {
    deltas.push(Delta::Retain(start_u32, None));
  }
  deltas.push(Delta::Inserted(In::Any(start_embed), None));
  if span_u32 > 0 {
    deltas.push(Delta::Retain(span_u32, None));
  }
  deltas.push(Delta::Inserted(In::Any(end_embed), None));
  text.apply_delta(&mut txn, deltas);

  drop(txn);
  let delta = doc.transact().encode_state_as_update_v1(&sv);
  Ok((durable_id, delta))
}
