// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Pure-Yjs text, heading, markdown, and excerpt extraction for `TextDocument`.
//!
//! Strictly operates on `&yrs::Doc` / `&[u8]` with zero dependency on
//! `TextDocService`, `BlobService`, or active `.docx` package objects so Search,
//! Copilot/RAG, and hover previews remain fast, isolated, and fail-closed.

use std::collections::{BTreeMap, HashMap};

use yjs::word_doc_guard::{
  WORD_DOC_MAX_UPDATE_BYTES, WORD_DOC_ROOT_KEY, WordDocBlockKind, extract_word_doc_blocks_from_doc, has_word_doc_root,
};
use yrs::updates::decoder::DecodeLimits;
use yrs::{Any, Doc, Map, OffsetKind, Options, Out, ReadTxn, Transact, Update};

use super::materialize::TextDocMaterializeError;
use super::yjs_schema::{BODY_STORY_ID, meta_keys, root_keys, story_keys};

/// Extracted plain-text projection derived strictly from `myoxus:word-doc` Yjs state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TextDocExtractedText {
  /// Full searchable text across body, headers/footers, footnotes, endnotes, text boxes, and tables.
  pub plain_text: String,
  /// Final body text (excluding deleted tracked-change runs) formatted with Markdown `#` headings.
  pub markdown: String,
  /// Extracted body heading texts in document order (outline levels 1..=9).
  pub headings: Vec<String>,
  /// Bounded single-line preview excerpt derived from final body text.
  pub excerpt: String,
  /// Whitespace-separated token count across final body text.
  pub word_count: usize,
  /// True if extraction hit a structural or output-byte bound.
  pub partial: bool,
}

/// Returns `true` when `yjs_bytes` decodes cleanly as a `myoxus:word-doc` snapshot.
pub fn is_text_doc_yjs(yjs_bytes: &[u8]) -> bool {
  decode_if_text_doc_yjs(yjs_bytes).is_ok_and(|doc| doc.is_some())
}

/// Decode `yjs_bytes` once and return `Ok(Some(doc))` when it carries a `myoxus:word-doc`
/// root map, or `Ok(None)` for empty payloads, non-Word documents, or payloads above
/// `WORD_DOC_MAX_UPDATE_BYTES` (allowing callers with known non-Word documents to keep
/// their own size policies while avoiding double decoding).
///
/// Callers that already know a document is a `TextDocument` should call
/// [`extract_text_doc_text_from_yjs`] directly so `ExceedsMaxBytes` fails closed.
pub fn decode_if_text_doc_yjs(yjs_bytes: &[u8]) -> Result<Option<Doc>, TextDocMaterializeError> {
  if yjs_bytes.is_empty() || yjs_bytes.len() > WORD_DOC_MAX_UPDATE_BYTES {
    return Ok(None);
  }
  let doc = decode_text_doc_yjs(yjs_bytes)?;
  Ok(has_word_doc_root(&doc).then_some(doc))
}

/// Decode a `myoxus:word-doc` Yjs v1 snapshot with UTF-16 offset semantics and strict limits.
pub fn decode_text_doc_yjs(yjs_bytes: &[u8]) -> Result<Doc, TextDocMaterializeError> {
  if yjs_bytes.len() > WORD_DOC_MAX_UPDATE_BYTES {
    return Err(TextDocMaterializeError::ExceedsMaxBytes);
  }
  let doc = Doc::with_options(Options {
    offset_kind: OffsetKind::Utf16,
    ..Default::default()
  });
  if !yjs_bytes.is_empty() {
    let update = Update::decode_v1_with_limits(yjs_bytes, &DecodeLimits::default().with_reject_trailing_bytes(true))
      .map_err(|err| TextDocMaterializeError::InvalidYjs(err.to_string()))?;
    let mut txn = doc.transact_mut();
    txn
      .apply_update(update)
      .map_err(|err| TextDocMaterializeError::InvalidYjs(err.to_string()))?;
  }
  Ok(doc)
}

/// Extract searchable plain text, headings, markdown, and excerpt from a `myoxus:word-doc` Yjs snapshot.
pub fn extract_text_doc_text_from_yjs(yjs_bytes: &[u8]) -> Result<TextDocExtractedText, TextDocMaterializeError> {
  if yjs_bytes.is_empty() {
    return Ok(TextDocExtractedText::default());
  }
  let doc = decode_text_doc_yjs(yjs_bytes)?;
  extract_text_doc_text_from_doc(&doc)
}

/// Extract searchable plain text, headings, markdown, and excerpt from an open `yrs::Doc`.
pub fn extract_text_doc_text_from_doc(doc: &Doc) -> Result<TextDocExtractedText, TextDocMaterializeError> {
  let extracted = extract_word_doc_blocks_from_doc(doc)?;
  let heading_levels = collect_body_heading_levels(doc);

  let mut headings = Vec::new();
  let mut markdown_lines = Vec::new();
  let mut word_count = 0usize;

  for block in &extracted.blocks {
    if block.story_id != BODY_STORY_ID {
      continue;
    }
    let text = block.final_text.trim();
    if text.is_empty() {
      continue;
    }
    word_count = word_count.saturating_add(text.split_whitespace().count());
    if block.kind == WordDocBlockKind::Paragraph
      && let Some(&level) = heading_levels.get(&block.id)
    {
      let single_line = collapse_whitespace(text);
      if !single_line.is_empty() {
        headings.push(single_line.clone());
        let hashes = "#".repeat(level.clamp(1, 6) as usize);
        markdown_lines.push(format!("{hashes} {single_line}"));
        continue;
      }
    }
    markdown_lines.push(text.to_string());
  }

  let excerpt = bounded_excerpt(&extracted.body_final_text, DEFAULT_EXCERPT_CHARS);

  Ok(TextDocExtractedText {
    plain_text: extracted.all_stories_plain_text,
    markdown: markdown_lines.join("\n\n"),
    headings,
    excerpt,
    word_count,
    partial: extracted.extraction_partial,
  })
}

/// Extract a bounded plain-text preview excerpt from a `myoxus:word-doc` Yjs snapshot.
pub fn extract_text_doc_excerpt_from_yjs(
  yjs_bytes: &[u8],
  max_chars: usize,
) -> Result<String, TextDocMaterializeError> {
  if yjs_bytes.is_empty() || max_chars == 0 {
    return Ok(String::new());
  }
  let doc = decode_text_doc_yjs(yjs_bytes)?;
  extract_text_doc_excerpt_from_doc(&doc, max_chars)
}

/// Extract a bounded plain-text preview excerpt from an open `yrs::Doc`.
pub fn extract_text_doc_excerpt_from_doc(doc: &Doc, max_chars: usize) -> Result<String, TextDocMaterializeError> {
  if max_chars == 0 {
    return Ok(String::new());
  }
  let extracted = extract_word_doc_blocks_from_doc(doc)?;
  Ok(bounded_excerpt(&extracted.body_final_text, max_chars))
}

const DEFAULT_EXCERPT_CHARS: usize = 240;

fn collapse_whitespace(input: &str) -> String {
  input.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn bounded_excerpt(input: &str, max_chars: usize) -> String {
  if max_chars == 0 {
    return String::new();
  }
  let collapsed = collapse_whitespace(input);
  if collapsed.is_empty() {
    return String::new();
  }
  let total_chars = collapsed.chars().count();
  if total_chars <= max_chars {
    return collapsed;
  }
  if max_chars == 1 {
    return "…".to_string();
  }
  let mut out: String = collapsed.chars().take(max_chars - 1).collect();
  out = out.trim_end().to_string();
  out.push('…');
  out
}

/// Resolve heading outline levels (1..=9) for paragraphs inside the `body` story.
///
/// Checks direct paragraph `props.outlineLevel` / `props.outlineLvl` first (Word uses
/// 0-based `0..=8`), then falls back to `props.style` matched against `meta.styles`
/// and standard built-in heading style names (`Heading1`..`Heading9`, `Title`).
pub(crate) fn collect_body_heading_levels(doc: &Doc) -> BTreeMap<String, u8> {
  let mut levels = BTreeMap::new();
  let txn = doc.transact();
  let Some(root) = txn.get_map(WORD_DOC_ROOT_KEY) else {
    return levels;
  };
  let style_outline_levels = collect_style_outline_levels(&root, &txn);
  let Some(Out::YMap(stories)) = root.get(&txn, root_keys::STORIES) else {
    return levels;
  };
  let Some(Out::YMap(body)) = stories.get(&txn, BODY_STORY_ID) else {
    return levels;
  };
  let Some(Out::YMap(blocks)) = body.get(&txn, story_keys::BLOCKS) else {
    return levels;
  };
  for (block_id, block_out) in blocks.iter(&txn) {
    let Out::YMap(block_map) = block_out else {
      continue;
    };
    let is_para = matches!(block_map.get(&txn, "kind"), Some(Out::Any(Any::String(k))) if k.as_ref() == "para");
    if !is_para {
      continue;
    }
    let Some(props_out) = block_map.get(&txn, "props") else {
      continue;
    };
    if let Some(level) = resolve_para_heading_level(&props_out, &txn, &style_outline_levels) {
      levels.insert(block_id.to_string(), level);
    }
  }
  levels
}

fn collect_style_outline_levels<T: ReadTxn>(root: &yrs::MapRef, txn: &T) -> HashMap<String, u8> {
  let mut map = HashMap::new();
  let styles_out = match root.get(txn, root_keys::META) {
    Some(Out::YMap(meta)) => meta.get(txn, meta_keys::STYLES),
    Some(Out::Any(Any::Map(meta))) => meta.get(meta_keys::STYLES).cloned().map(Out::Any),
    _ => None,
  };
  let Some(Out::Any(Any::Map(styles_root))) = styles_out else {
    return map;
  };
  let Some(Any::Array(styles)) = styles_root.get("styles") else {
    return map;
  };
  // Collect style id -> (parent_id, direct_outline_level).
  // Outer `Option`: `None` means inherit from `basedOn`; `Some(None)` means explicit
  // body-text override (`outlineLevel: 9`) that stops inheritance.
  let mut raw: HashMap<String, (Option<String>, Option<Option<u8>>)> = HashMap::new();
  for entry in styles.iter() {
    let Any::Map(style) = entry else {
      continue;
    };
    let Some(Any::String(id)) = style.get("id") else {
      continue;
    };
    let parent = match style.get("basedOn") {
      Some(Any::String(p)) => Some(p.to_string()),
      _ => None,
    };
    let direct = style
      .get("para")
      .and_then(|p| match p {
        Any::Map(pm) => pm.get("outlineLevel").or_else(|| pm.get("outlineLvl")),
        _ => None,
      })
      .and_then(any_to_heading_override)
      .or_else(|| infer_heading_level_from_style_id(id.as_ref()).map(Some));
    raw.insert(id.to_string(), (parent, direct));
  }
  for id in raw.keys() {
    let mut cur = Some(id.as_str());
    let mut depth = 0usize;
    while let Some(name) = cur {
      if depth >= 16 {
        break;
      }
      depth += 1;
      let Some((parent, direct)) = raw.get(name) else {
        break;
      };
      if let Some(resolved) = direct {
        if let Some(level) = resolved {
          map.insert(id.clone(), *level);
        }
        break;
      }
      cur = parent.as_deref();
    }
  }
  map
}

fn resolve_para_heading_level<T: ReadTxn>(
  props_out: &Out,
  txn: &T,
  style_outline_levels: &HashMap<String, u8>,
) -> Option<u8> {
  let (direct, style_id) = match props_out {
    Out::Any(Any::Map(m)) => (
      m.get("outlineLevel")
        .or_else(|| m.get("outlineLvl"))
        .and_then(any_to_heading_override),
      m.get("style").and_then(|v| match v {
        Any::String(s) => Some(s.to_string()),
        _ => None,
      }),
    ),
    Out::YMap(m) => (
      m.get(txn, "outlineLevel")
        .or_else(|| m.get(txn, "outlineLvl"))
        .and_then(|v| match v {
          Out::Any(a) => any_to_heading_override(&a),
          _ => None,
        }),
      m.get(txn, "style").and_then(|v| match v {
        Out::Any(Any::String(s)) => Some(s.to_string()),
        _ => None,
      }),
    ),
    _ => return None,
  };
  if let Some(resolved) = direct {
    return resolved;
  }
  let sid = style_id?;
  style_outline_levels
    .get(&sid)
    .copied()
    .or_else(|| infer_heading_level_from_style_id(&sid))
}

/// Parse OOXML `w:outlineLvl` (0-based):
/// - `0..=8` -> `Some(Some(1..=9))` (heading level),
/// - `9` -> `Some(None)` (explicit body-text override stopping inheritance),
/// - anything else -> `None` (absent or invalid, keep inheriting).
fn any_to_heading_override(value: &Any) -> Option<Option<u8>> {
  let raw = match value {
    Any::Number(n) => n.as_i64().or_else(|| {
      n.as_f64()
        .filter(|f| f.is_finite() && f.fract() == 0.0)
        .map(|f| f as i64)
    })?,
    Any::BigInt(n) => *n,
    _ => return None,
  };
  if (0..=8).contains(&raw) {
    Some(Some(raw as u8 + 1))
  } else if raw == 9 {
    Some(None)
  } else {
    None
  }
}

fn infer_heading_level_from_style_id(style_id: &str) -> Option<u8> {
  let normalized = style_id.trim().to_lowercase().replace([' ', '_', '-'], "");
  if normalized == "title" {
    return Some(1);
  }
  let rest = normalized
    .strip_prefix("heading")
    .or_else(|| normalized.strip_prefix("berschrift"))
    .or_else(|| normalized.strip_prefix("überschrift"))?;
  let level = rest.parse::<u8>().ok()?;
  (1..=9).contains(&level).then_some(level)
}

#[cfg(test)]
mod tests {
  use super::*;
  use craft_wordmodel::props::ParaProps;
  use craft_wordmodel::{Document, Paragraph, Run, para_block};

  #[test]
  fn extracts_headings_plain_text_markdown_and_bounded_excerpt_purely_from_yjs() {
    let mut heading = Paragraph::new();
    heading.text = "Quarterly Review".into();
    heading.runs.push(Run {
      len: heading.text.len(),
      props: Default::default(),
    });
    heading.props = ParaProps {
      outline_level: Some(0),
      ..Default::default()
    };

    let mut body = Paragraph::new();
    body.text = "Revenue grew steadily across all regions during the quarter.".into();
    body.runs.push(Run {
      len: body.text.len(),
      props: Default::default(),
    });

    let mut doc = Document::default();
    doc.body = vec![para_block(heading), para_block(body)];
    let seeded = crate::text_doc::seed_text_doc_yjs(&doc).expect("seed");
    let extracted = extract_text_doc_text_from_yjs(&seeded.initial_yjs_update).expect("extract");

    assert_eq!(extracted.headings, vec!["Quarterly Review"]);
    assert!(extracted.plain_text.contains("Quarterly Review"));
    assert!(extracted.plain_text.contains("Revenue grew steadily"));
    assert!(extracted.markdown.starts_with("# Quarterly Review\n\n"));
    assert_eq!(extracted.word_count, 11);

    let short = extract_text_doc_excerpt_from_yjs(&seeded.initial_yjs_update, 20).expect("excerpt");
    assert!(short.ends_with('…'));
    assert!(short.chars().count() <= 20);

    // Explicit `outlineLevel = 9` stops heading-style inheritance; German casing matches.
    assert_eq!(infer_heading_level_from_style_id("Überschrift 2"), Some(2));
    assert_eq!(any_to_heading_override(&Any::from(9.0)), Some(None));
    assert_eq!(any_to_heading_override(&Any::from(0.0)), Some(Some(1)));
  }
}
