// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Frozen canonical `myoxus:word-doc` Yjs schema contract, SHA-256 opaque
//! addressing helpers, and JSON<->Yjs value conversion utilities.
//!
//! All data inside `myoxus:word-doc` uses strictly `Y.Map`, `Y.Array`, `Y.Text`,
//! and `yrs::Any` values/embeds (never `Y.XmlFragment` or subdocuments) so
//! `yjs::restore_document_snapshot` remains 100% lossless.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use yrs::Any;

pub use yjs::word_doc_guard::{
  WORD_DOC_MAX_BLOCKS_PER_STORY, WORD_DOC_MAX_OBJECTS, WORD_DOC_MAX_REVISIONS, WORD_DOC_MAX_STORIES,
  WORD_DOC_MAX_TABLE_COLS, WORD_DOC_MAX_TABLE_DEPTH, WORD_DOC_MAX_TABLE_ROWS, WORD_DOC_MAX_TEXT_BYTES,
  WORD_DOC_MAX_TOTAL_BLOCKS, WORD_DOC_MAX_UPDATE_BYTES, WORD_DOC_ROOT_KEY, WORD_DOC_SCHEMA_VERSION,
};

/// Root-level keys inside the `myoxus:word-doc` `Y.Map`.
pub mod root_keys {
  pub const SCHEMA_VERSION: &str = "schemaVersion";
  pub const META: &str = "meta";
  pub const REVISIONS: &str = "revisions";
  pub const STORIES: &str = "stories";
  pub const OBJECTS: &str = "objects";
}

/// Keys inside `myoxus:word-doc.meta`.
pub mod meta_keys {
  pub const CORE_PROPS: &str = "coreProps";
  pub const CUSTOM_PROPS: &str = "customProps";
  pub const SETTINGS: &str = "settings";
  pub const LAST_SECTION: &str = "lastSection";
  pub const STYLES: &str = "styles";
  pub const NUMBERING: &str = "numbering";
  pub const SOURCES: &str = "sources";
  pub const FOOTNOTE_SEPARATORS: &str = "footnoteSeparators";
  pub const ENDNOTE_SEPARATORS: &str = "endnoteSeparators";
  pub const SVG_IMAGES: &str = "svgImages";
  pub const PACKAGE_SVG_IMAGES: &str = "packageSvgImages";
  pub const MISSING_PICTURES: &str = "missingPictures";
  pub const SKIPPED_PARTS: &str = "skippedParts";
}

/// Keys inside a `Story` (`myoxus:word-doc.stories[storyId]`).
pub mod story_keys {
  pub const KIND: &str = "kind";
  pub const PART_BODY: &str = "partBody";
  pub const BLOCKS: &str = "blocks";
}

/// Story ownership prefixes & constants.
pub const BODY_STORY_ID: &str = "body";
pub const HEADER_STORY_PREFIX: &str = "header:";
pub const FOOTER_STORY_PREFIX: &str = "footer:";
pub const FOOTNOTE_STORY_PREFIX: &str = "footnote:";
pub const ENDNOTE_STORY_PREFIX: &str = "endnote:";
pub const TEXTBOX_STORY_PREFIX: &str = "textbox:";
pub const CELL_STORY_PREFIX: &str = "cell:";

/// Story kind strings inside `stories[storyId].kind`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WordDocStoryKind {
  Body,
  Header,
  Footer,
  Footnote,
  Endnote,
  Textbox,
  Cell,
}

impl WordDocStoryKind {
  #[must_use]
  pub const fn as_str(self) -> &'static str {
    match self {
      Self::Body => "body",
      Self::Header => "header",
      Self::Footer => "footer",
      Self::Footnote => "footnote",
      Self::Endnote => "endnote",
      Self::Textbox => "textbox",
      Self::Cell => "cell",
    }
  }
}

/// Vertical merge state stored on each table cell in `myoxus:word-doc`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum WordDocVMerge {
  #[default]
  None,
  Restart,
  Continue,
}

impl WordDocVMerge {
  #[must_use]
  pub const fn as_str(self) -> &'static str {
    match self {
      Self::None => "none",
      Self::Restart => "restart",
      Self::Continue => "continue",
    }
  }
}

impl From<craft_wordmodel::props::VMerge> for WordDocVMerge {
  fn from(value: craft_wordmodel::props::VMerge) -> Self {
    match value {
      craft_wordmodel::props::VMerge::None => Self::None,
      craft_wordmodel::props::VMerge::Restart => Self::Restart,
      craft_wordmodel::props::VMerge::Continue => Self::Continue,
    }
  }
}

/// Revision metadata stored in `myoxus:word-doc.revisions[revId]`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WordDocRevisionMeta {
  pub kind: craft_wordmodel::RevisionKind,
  pub author: String,
  pub date: String,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub move_name: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub date_utc: Option<String>,
}

/// Break embed payload inside `para.text` (`Y.Text`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WordDocBreakEmbed {
  pub kind: String,
  pub break_type: String,
}

/// Schema conversion error.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum WordDocSchemaError {
  #[error("failed to serialize word-doc schema payload: {0}")]
  Serialize(String),
  #[error("unsupported numeric value in word-doc schema payload")]
  UnsupportedNumber,
}

/// Deterministic content-addressed SHA-256 reference (`"sha256:<hex>"`) for
/// preserved `craft_wordmodel::graphic::Graphic` payloads stored in the active package.
pub fn compute_graphic_opaque_ref(graphic: &craft_wordmodel::graphic::Graphic) -> Result<String, WordDocSchemaError> {
  let bytes = serde_json::to_vec(graphic).map_err(|e| WordDocSchemaError::Serialize(e.to_string()))?;
  Ok(format!("sha256:{}", hex::encode(Sha256::digest(&bytes))))
}

/// Deterministic content-addressed SHA-256 reference (`"sha256:<hex>"`) for
/// preserved `craft_wordmodel::graphic::Embedded` (OLE / signature line) payloads.
pub fn compute_embedded_ole_ref(embedded: &craft_wordmodel::graphic::Embedded) -> Result<String, WordDocSchemaError> {
  let bytes = serde_json::to_vec(embedded).map_err(|e| WordDocSchemaError::Serialize(e.to_string()))?;
  Ok(format!("sha256:{}", hex::encode(Sha256::digest(&bytes))))
}

/// Convert a [`serde_json::Value`] into [`yrs::Any`].
pub fn json_to_yrs_any(value: &serde_json::Value) -> Result<Any, WordDocSchemaError> {
  match value {
    serde_json::Value::Null => Ok(Any::Null),
    serde_json::Value::Bool(v) => Ok(Any::Bool(*v)),
    serde_json::Value::Number(v) => v.as_f64().map(Any::from).ok_or(WordDocSchemaError::UnsupportedNumber),
    serde_json::Value::String(v) => Ok(Any::String(v.clone().into())),
    serde_json::Value::Array(items) => items
      .iter()
      .map(json_to_yrs_any)
      .collect::<Result<Vec<_>, _>>()
      .map(|vec| Any::Array(vec.into())),
    serde_json::Value::Object(map) => map
      .iter()
      .map(|(k, v)| Ok((k.clone(), json_to_yrs_any(v)?)))
      .collect::<Result<HashMap<_, _>, _>>()
      .map(|m| Any::Map(Arc::new(m))),
  }
}

/// Convert a [`serde_json::Value::Object`] into `yrs::types::Attrs` (`HashMap<Arc<str>, Any>`).
pub fn json_object_to_attrs(value: &serde_json::Value) -> Result<HashMap<Arc<str>, Any>, WordDocSchemaError> {
  let Some(obj) = value.as_object() else {
    return Ok(HashMap::new());
  };
  let mut attrs = HashMap::with_capacity(obj.len());
  for (k, v) in obj {
    if !v.is_null() {
      attrs.insert(Arc::from(k.as_str()), json_to_yrs_any(v)?);
    }
  }
  Ok(attrs)
}

/// Deterministic canonical story ID for a `craft_wordmodel` `PartKind` + numeric ID.
#[must_use]
pub fn part_story_id(kind: craft_wordmodel::PartKind, part_id: u32) -> Option<String> {
  match kind {
    craft_wordmodel::PartKind::Header => Some(format!("{HEADER_STORY_PREFIX}{part_id}")),
    craft_wordmodel::PartKind::Footer => Some(format!("{FOOTER_STORY_PREFIX}{part_id}")),
    craft_wordmodel::PartKind::Footnote => Some(format!("{FOOTNOTE_STORY_PREFIX}{part_id}")),
    craft_wordmodel::PartKind::Endnote => Some(format!("{ENDNOTE_STORY_PREFIX}{part_id}")),
    craft_wordmodel::PartKind::TextBox => Some(format!("{TEXTBOX_STORY_PREFIX}{part_id}")),
    craft_wordmodel::PartKind::Comment => None,
  }
}

/// Rewrite `HeaderSet` (`default`, `first`, `even`) numeric `u32` part IDs in a
/// serialized `SectionProps` JSON object into canonical `header:*` / `footer:*` `storyId` strings.
pub fn rewrite_section_story_refs(
  section_val: &mut serde_json::Value,
  rev_ids: &BTreeMap<u32, String>,
  fallback_rev: &dyn Fn(u32) -> String,
) {
  let Some(obj) = section_val.as_object_mut() else {
    return;
  };
  for (field, prefix) in [("headers", HEADER_STORY_PREFIX), ("footers", FOOTER_STORY_PREFIX)] {
    if let Some(set_obj) = obj.get_mut(field).and_then(|v| v.as_object_mut()) {
      let mut rewritten = serde_json::Map::new();
      for slot in ["default", "first", "even"] {
        if let Some(id) = set_obj.get(slot).and_then(|v| v.as_u64()) {
          rewritten.insert(slot.to_string(), serde_json::Value::String(format!("{prefix}{id}")));
        } else if let Some(s) = set_obj.get(slot).and_then(|v| v.as_str()) {
          rewritten.insert(slot.to_string(), serde_json::Value::String(s.to_string()));
        }
      }
      if rewritten.is_empty() {
        obj.remove(field);
      } else {
        obj.insert(field.to_string(), serde_json::Value::Object(rewritten));
      }
    }
  }
  if let Some(fmt_change) = obj.get_mut("fmtChange").and_then(|v| v.as_object_mut()) {
    rewrite_rev_field(fmt_change, "rev", rev_ids, fallback_rev);
    if let Some(old) = fmt_change.get_mut("old") {
      rewrite_section_story_refs(old, rev_ids, fallback_rev);
    }
  }
}

/// Rewrite `u32` revision indices (`ins`, `del`, `fmtChange.rev`, `numChange.rev`)
/// in serialized property objects into UUID `revId` strings.
pub fn rewrite_props_revision_refs(
  val: &mut serde_json::Value,
  rev_ids: &BTreeMap<u32, String>,
  fallback_rev: &dyn Fn(u32) -> String,
) {
  let Some(obj) = val.as_object_mut() else {
    return;
  };
  rewrite_rev_field(obj, "ins", rev_ids, fallback_rev);
  rewrite_rev_field(obj, "del", rev_ids, fallback_rev);
  if let Some(num_change) = obj.get_mut("numChange").and_then(|v| v.as_object_mut()) {
    rewrite_rev_field(num_change, "rev", rev_ids, fallback_rev);
  }
  if let Some(fmt_change) = obj.get_mut("fmtChange").and_then(|v| v.as_object_mut()) {
    rewrite_rev_field(fmt_change, "rev", rev_ids, fallback_rev);
    if let Some(old) = fmt_change.get_mut("old") {
      rewrite_props_revision_refs(old, rev_ids, fallback_rev);
    }
  }
}

fn rewrite_rev_field(
  obj: &mut serde_json::Map<String, serde_json::Value>,
  key: &str,
  rev_ids: &BTreeMap<u32, String>,
  fallback_rev: &dyn Fn(u32) -> String,
) {
  if let Some(idx_u64) = obj.get(key).and_then(|v| v.as_u64())
    && let Ok(idx) = u32::try_from(idx_u64)
  {
    let rev_id = rev_ids.get(&idx).cloned().unwrap_or_else(|| fallback_rev(idx));
    obj.insert(key.to_string(), serde_json::Value::String(rev_id));
  }
}
