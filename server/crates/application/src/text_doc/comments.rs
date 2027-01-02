// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Word comment anchor coordinate validation, Yjs `CommentAnchor` delta
//! generation (`WD-10a`), and imported `.docx` comment extraction (`WD-10b`).

use std::collections::HashMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use yjs::TEXT_DOC_MAX_UPDATE_BYTES;
use yrs::types::Delta;
use yrs::updates::decoder::DecodeLimits;
use yrs::{Any, Doc, In, Map, MapPrelim, OffsetKind, Options, Out, ReadTxn, Text, Transact, Update};

/// Maximum UTF-8 byte length accepted for `storyId` and `paraId`.
pub const MAX_TEXT_DOC_COMMENT_ID_BYTES: usize = 256;
/// Maximum UTF-8 byte length accepted for an optional comment quote.
pub const MAX_TEXT_DOC_COMMENT_QUOTE_BYTES: usize = 8192;
const MAX_DURABLE_ID_RETRIES: usize = 8;

/// Extracted external `.docx` comment metadata ready for Postgres ingestion (`WD-10b`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedTextDocComment {
  pub text_doc_durable_id: String,
  pub parent_text_doc_durable_id: Option<String>,
  pub external_author: String,
  pub author_initials: Option<String>,
  pub date_utc: Option<String>,
  pub resolved: bool,
  pub body_text: String,
}

/// Maximum number of `.docx` comments ingested into Postgres on a single upload.
const MAX_IMPORTED_COMMENTS: usize = 2000;
/// Maximum UTF-8 byte length kept per imported comment body.
const MAX_IMPORTED_COMMENT_BODY_BYTES: usize = 256 * 1024;
/// Maximum UTF-8 byte length kept for imported external author names / initials.
const MAX_IMPORTED_COMMENT_AUTHOR_BYTES: usize = 512;

/// Assign deterministic, collision-free 8-uppercase-hex Word durable IDs for
/// every comment in `doc` (reusing valid `comment.durable_id` when present).
///
/// Shared by `extract_imported_text_doc_comments`, `yjs_seed.rs`, and raw
/// package overlay remapping so durable IDs agree across every layer.
pub fn assign_text_doc_durable_ids(doc: &craft_wordmodel::Document) -> std::collections::BTreeMap<u32, String> {
  use std::collections::{BTreeMap, HashSet};

  let mut used_durable: HashSet<String> = HashSet::new();
  let mut id_to_durable: BTreeMap<u32, String> = BTreeMap::new();
  for (&cid, comment) in &doc.comments {
    let preferred = comment
      .durable_id
      .as_deref()
      .map(str::trim)
      .filter(|s| {
        !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
      })
      .map(ToOwned::to_owned);
    let durable = match preferred {
      Some(d) if used_durable.insert(d.clone()) => d,
      _ => {
        let mut seed = (cid & 0x7FFF_FFFE).max(1);
        loop {
          let candidate = format!("{seed:08X}");
          if used_durable.insert(candidate.clone()) {
            break candidate;
          }
          seed = seed.wrapping_add(1) & 0x7FFF_FFFE;
          if seed == 0 {
            seed = 1;
          }
        }
      }
    };
    id_to_durable.insert(cid, durable);
  }
  id_to_durable
}

fn truncate_utf8(input: &str, max_bytes: usize) -> String {
  if input.len() <= max_bytes {
    return input.to_owned();
  }
  let mut end = max_bytes;
  while end > 0 && !input.is_char_boundary(end) {
    end -= 1;
  }
  input[..end].to_owned()
}

/// Extract imported `.docx` comment threads in topological order (parents before
/// replies) with unique 8-hex `text_doc_durable_id`s, ready for Postgres ingestion.
pub fn extract_imported_text_doc_comments(doc: &craft_wordmodel::Document) -> Vec<ImportedTextDocComment> {
  use std::collections::HashSet;

  if doc.comments.is_empty() {
    return Vec::new();
  }
  let id_to_durable = assign_text_doc_durable_ids(doc);

  // Two-pass topological ordering (roots first, then replies whose parent is emitted).
  let mut ordered_ids: Vec<u32> = Vec::with_capacity(doc.comments.len());
  let mut emitted: HashSet<u32> = HashSet::new();
  let mut remaining: Vec<u32> = doc.comments.keys().copied().collect();
  while !remaining.is_empty() {
    let before = remaining.len();
    remaining.retain(|&cid| {
      let parent = doc.comments.get(&cid).and_then(|c| c.parent);
      let ready = match parent {
        None => true,
        Some(pid) if !doc.comments.contains_key(&pid) => true,
        Some(pid) => emitted.contains(&pid),
      };
      if ready {
        emitted.insert(cid);
        ordered_ids.push(cid);
        false
      } else {
        true
      }
    });
    if remaining.len() == before {
      // Break malformed cycles deterministically.
      for cid in remaining.drain(..) {
        ordered_ids.push(cid);
      }
    }
  }

  let mut out = Vec::with_capacity(ordered_ids.len().min(MAX_IMPORTED_COMMENTS));
  for cid in ordered_ids.into_iter().take(MAX_IMPORTED_COMMENTS) {
    let Some(comment) = doc.comments.get(&cid) else {
      continue;
    };
    let Some(text_doc_durable_id) = id_to_durable.get(&cid).cloned() else {
      continue;
    };
    let parent_text_doc_durable_id = comment
      .parent
      .and_then(|pid| id_to_durable.get(&pid).cloned())
      .filter(|pd| *pd != text_doc_durable_id);
    let author = {
      let trimmed = comment.author.trim();
      if trimmed.is_empty() {
        "External Author".to_owned()
      } else {
        truncate_utf8(trimmed, MAX_IMPORTED_COMMENT_AUTHOR_BYTES)
      }
    };
    let initials = {
      let trimmed = comment.initials.trim();
      (!trimmed.is_empty()).then(|| truncate_utf8(trimmed, 32))
    };
    let date_utc = comment
      .date_utc
      .as_deref()
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .or_else(|| {
        let d = comment.date.trim();
        (!d.is_empty()).then_some(d)
      })
      .map(ToOwned::to_owned);
    let raw_body = doc
      .parts
      .get(&comment.part)
      .map(|part| extract_blocks_plain_text(&part.blocks))
      .unwrap_or_default();
    let body_text = truncate_utf8(&raw_body, MAX_IMPORTED_COMMENT_BODY_BYTES);

    out.push(ImportedTextDocComment {
      text_doc_durable_id,
      parent_text_doc_durable_id,
      external_author: author,
      author_initials: initials,
      date_utc,
      resolved: comment.resolved,
      body_text,
    });
  }
  out
}

fn extract_blocks_plain_text(blocks: &[Arc<craft_wordmodel::Block>]) -> String {
  let mut lines = Vec::new();
  collect_blocks_plain_text(blocks, &mut lines);
  lines.join("\n")
}

fn collect_blocks_plain_text(blocks: &[Arc<craft_wordmodel::Block>], lines: &mut Vec<String>) {
  for block in blocks {
    match &**block {
      craft_wordmodel::Block::Para(p) => {
        let cleaned: String = p.text.chars().filter(|&c| c != craft_wordmodel::para::OBJ).collect();
        lines.push(cleaned);
      }
      craft_wordmodel::Block::Table(t) => {
        for row in &t.rows {
          for cell in &row.cells {
            collect_blocks_plain_text(&cell.blocks, lines);
          }
        }
      }
    }
  }
}

/// Build a valid wrapped `DocCommentContent` JSON envelope matching
/// `client/libs/core/src/modules/comment/types.ts`, `doc-comment-store.ts`,
/// and Virgultum's canonical `myoxus:page` -> `myoxus:note` -> `myoxus:paragraph` schema.
pub fn build_doc_comment_content(body_text: &str, preview: Option<&str>) -> serde_json::Value {
  let page_id = uuid::Uuid::new_v4().to_string();
  let note_id = uuid::Uuid::new_v4().to_string();
  let excerpt = preview
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .unwrap_or_else(|| body_text.trim());
  let preview_str: String = excerpt.chars().take(140).collect();
  let paragraphs: Vec<serde_json::Value> = body_text
    .split('\n')
    .map(|line| {
      serde_json::json!({
        "id": uuid::Uuid::new_v4().to_string(),
        "flavour": "myoxus:paragraph",
        "type": "block",
        "props": {
          "type": "text",
          "text": {
            "$virgultum:internal:text$": true,
            "delta": [{ "insert": line }]
          }
        },
        "children": []
      })
    })
    .collect();
  serde_json::json!({
    "snapshot": {
      "type": "page",
      "version": 2,
      "meta": {
        "id": page_id,
        "title": "",
        "createDate": 0,
        "tags": []
      },
      "blocks": {
        "id": page_id,
        "flavour": "myoxus:page",
        "type": "block",
        "props": {
          "title": {
            "$virgultum:internal:text$": true,
            "delta": []
          }
        },
        "children": [
          {
            "id": note_id,
            "flavour": "myoxus:note",
            "type": "block",
            "props": {
              "xywh": "[0,0,800,95]",
              "background": "--myoxus-background-secondary-color",
              "index": "a0",
              "hidden": false,
              "displayMode": "both"
            },
            "children": paragraphs
          }
        ]
      }
    },
    "preview": preview_str
  })
}

/// Extract plain text from a persisted `DocCommentContent` JSON body for
/// round-trip materialization into native OOXML `comments.xml` parts.
pub fn extract_comment_plain_text(body: &serde_json::Value) -> String {
  let mut parts = Vec::new();
  if let Some(blocks) = body.get("snapshot").and_then(|s| s.get("blocks")) {
    collect_snapshot_text(blocks, &mut parts);
  }
  if !parts.is_empty() {
    return parts.join("\n");
  }
  if let Some(text) = body.get("text").and_then(serde_json::Value::as_str) {
    return text.to_owned();
  }
  if let Some(preview) = body.get("preview").and_then(serde_json::Value::as_str) {
    return preview.to_owned();
  }
  String::new()
}

fn collect_snapshot_text(node: &serde_json::Value, out: &mut Vec<String>) {
  if let Some(delta) = node
    .get("props")
    .and_then(|p| p.get("text"))
    .and_then(|t| t.get("delta"))
    .and_then(serde_json::Value::as_array)
  {
    let mut line = String::new();
    for op in delta {
      if let Some(ins) = op.get("insert").and_then(serde_json::Value::as_str) {
        line.push_str(ins);
      }
    }
    out.push(line);
  }
  if let Some(children) = node.get("children").and_then(serde_json::Value::as_array) {
    for child in children {
      collect_snapshot_text(child, out);
    }
  }
}

/// Coordinates referencing a paragraph range inside a `TextDocument` Yjs snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextDocCommentAnchorSpec {
  pub story_id: String,
  pub para_id: String,
  pub start_rel_pos: usize,
  pub end_rel_pos: usize,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub quote: Option<String>,
}

/// Typed validation error returned before inserting a Postgres comment row.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum TextDocCommentAnchorError {
  #[error("invalid Word comment anchor: {0}")]
  Invalid(String),
  #[error("Text document Yjs snapshot is unavailable or invalid: {0}")]
  Snapshot(String),
}

/// Generate a fresh 8-uppercase-hex Word durable identifier (`w14:paraId` / `w15:durableId`).
pub fn generate_text_doc_durable_id() -> String {
  let raw = uuid::Uuid::new_v4().as_bytes()[..4]
    .iter()
    .fold(0u32, |acc, b| (acc << 8) | u32::from(*b));
  // Word reserves 0x00000000 and >= 0x80000000.
  let masked = (raw & 0x7FFF_FFFE).max(1);
  format!("{masked:08X}")
}

/// Validate syntactic bounds on `(story_id, para_id, start_rel_pos, end_rel_pos, quote)`
/// for both live Yjs-anchored and quote-only (signed/read-only) comment creation.
pub fn validate_comment_anchor_spec(anchor: &TextDocCommentAnchorSpec) -> Result<(), TextDocCommentAnchorError> {
  let story_id = anchor.story_id.trim();
  let para_id = anchor.para_id.trim();
  if story_id.is_empty() || para_id.is_empty() {
    return Err(TextDocCommentAnchorError::Invalid(
      "storyId and paraId are required".to_owned(),
    ));
  }
  if story_id.len() > MAX_TEXT_DOC_COMMENT_ID_BYTES || para_id.len() > MAX_TEXT_DOC_COMMENT_ID_BYTES {
    return Err(TextDocCommentAnchorError::Invalid(
      "storyId and paraId exceed maximum length".to_owned(),
    ));
  }
  if anchor.start_rel_pos > anchor.end_rel_pos {
    return Err(TextDocCommentAnchorError::Invalid(
      "startRelPos must not exceed endRelPos".to_owned(),
    ));
  }
  if anchor
    .quote
    .as_ref()
    .is_some_and(|q| q.len() > MAX_TEXT_DOC_COMMENT_QUOTE_BYTES)
  {
    return Err(TextDocCommentAnchorError::Invalid(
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
  anchor: &TextDocCommentAnchorSpec,
) -> Result<(String, Vec<u8>), TextDocCommentAnchorError> {
  validate_comment_anchor_spec(anchor)?;
  if snapshot_bytes.len() > TEXT_DOC_MAX_UPDATE_BYTES {
    return Err(TextDocCommentAnchorError::Snapshot(
      "snapshot exceeds maximum allowed size".to_owned(),
    ));
  }

  let start_u32 = u32::try_from(anchor.start_rel_pos)
    .map_err(|_| TextDocCommentAnchorError::Invalid("startRelPos overflows u32".to_owned()))?;
  let span_u32 = u32::try_from(anchor.end_rel_pos - anchor.start_rel_pos)
    .map_err(|_| TextDocCommentAnchorError::Invalid("anchor span overflows u32".to_owned()))?;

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
  .map_err(|err| TextDocCommentAnchorError::Snapshot(err.to_string()))?;
  {
    let mut txn = doc.transact_mut();
    txn
      .apply_update(update)
      .map_err(|err| TextDocCommentAnchorError::Snapshot(err.to_string()))?;
  }

  let sv = doc.transact().state_vector();
  let root = doc.get_or_insert_map(yjs::TEXT_DOC_ROOT_KEY);
  let mut txn = doc.transact_mut();

  let Some(Out::YMap(stories)) = root.get(&txn, "stories") else {
    return Err(TextDocCommentAnchorError::Snapshot("missing stories map".to_owned()));
  };
  let Some(Out::YMap(story)) = stories.get(&txn, story_id) else {
    return Err(TextDocCommentAnchorError::Invalid(format!(
      "unknown storyId '{story_id}'"
    )));
  };
  let Some(Out::YMap(blocks)) = story.get(&txn, "blocks") else {
    return Err(TextDocCommentAnchorError::Invalid(format!(
      "story '{story_id}' has no blocks map"
    )));
  };
  let Some(Out::YMap(para)) = blocks.get(&txn, para_id) else {
    return Err(TextDocCommentAnchorError::Invalid(format!(
      "unknown paraId '{para_id}' in story '{story_id}'"
    )));
  };
  let Some(Out::YText(text)) = para.get(&txn, "text") else {
    return Err(TextDocCommentAnchorError::Invalid(format!(
      "block '{para_id}' is not a text paragraph"
    )));
  };
  let text_len = usize::try_from(text.len(&txn)).unwrap_or(0);
  if anchor.end_rel_pos > text_len {
    return Err(TextDocCommentAnchorError::Invalid(format!(
      "endRelPos {} exceeds paragraph length {}",
      anchor.end_rel_pos, text_len
    )));
  }

  let Some(Out::YMap(objects)) = root.get(&txn, "objects") else {
    return Err(TextDocCommentAnchorError::Snapshot("missing objects map".to_owned()));
  };

  let mut selected: Option<(String, String, String, String)> = None;
  for _ in 0..MAX_DURABLE_ID_RETRIES {
    let candidate = generate_text_doc_durable_id();
    let start_id = format!("cstart-{candidate}");
    let end_id = format!("cend-{candidate}");
    if !objects.contains_key(&txn, start_id.as_str()) && !objects.contains_key(&txn, end_id.as_str()) {
      let pair_id = format!("pair-cm-{candidate}");
      selected = Some((candidate, start_id, end_id, pair_id));
      break;
    }
  }
  let Some((durable_id, start_id, end_id, pair_id)) = selected else {
    return Err(TextDocCommentAnchorError::Invalid(
      "failed to allocate a unique Word comment durableId".to_owned(),
    ));
  };

  let s_map = objects.insert(&mut txn, start_id.as_str(), MapPrelim::default());
  s_map.insert(&mut txn, "type", "commentStart");
  s_map.insert(&mut txn, "pairId", pair_id.as_str());
  s_map.insert(&mut txn, "textDocDurableId", durable_id.as_str());
  let e_map = objects.insert(&mut txn, end_id.as_str(), MapPrelim::default());
  e_map.insert(&mut txn, "type", "commentEnd");
  e_map.insert(&mut txn, "pairId", pair_id.as_str());
  e_map.insert(&mut txn, "textDocDurableId", durable_id.as_str());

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
