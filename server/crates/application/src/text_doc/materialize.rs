// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Fail-closed materialization of `myoxus:text-doc` Yjs state plus the active
//! immutable package object into [`craft_wordmodel::Document`] and `.docx`/`.docm`/
//! `.dotx`/`.dotm` package bytes via [`craft_docx::write_as_with_options`].
//!
//! Security & fidelity guarantees:
//! - Validates incoming Yjs snapshots with strict `DecodeLimits` and
//!   `yjs::text_doc_guard::validate_text_doc_doc`.
//! - Reconciles all 5 paired marker kinds (`CommentStart/End`, `BookmarkStart/End`,
//!   `PermStart/End`, `FieldStart/End`, `ControlStart/End`) by `pairId` before
//!   writing OOXML.
//! - Deterministically normalizes CRDT tables (`[startColId..endColId]`,
//!   `VMerge::Continue`, `MAX_ROWS = 32_767`, `MAX_COLS = 63`,
//!   `MAX_TABLE_DEPTH = 18`, trailing paragraph in every cell and story).
//! - Sets `CoreProps.title <- docs.title` (single truth), enforces
//!   `removePersonalInformation` / `removeDateAndTime`, preserves
//!   `Settings.protection` (`w:documentProtection` enforcement/hash/salt) verbatim,
//!   preserves untouched `glossary` (verified via `craft_docx::glossary_fingerprint`),
//!   `latentStyles`, `passthrough`, passively preserved embedded `.odttf` fonts,
//!   VBA per `package_flavor`, and original comments via a pluggable hook.
//! - Surfaces [`craft_docx::DocxError::MailMerge`] explicitly unless caller passes
//!   `discard_unusable_mail_merge = true`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use craft_docx::{DocxError, Flavor, WriteOptions};
use craft_wordmodel::control::ControlWrap;
use craft_wordmodel::graphic::{Embedded, Graphic, GraphicItem, GraphicKind};
use craft_wordmodel::para::{
  COLUMN_BREAK, CanvasStyle, Float, GroupChild, InlineObject, MAX_GROUP_CHILDREN, NoteKind, OBJ, PAGE_BREAK, PTabAlign,
  PTabBase, RubyAlign, ShapeKind,
};
use craft_wordmodel::props::{CellProps, CharProps, ParaProps, Rgb, RowProps, TabLeader, TableProps, VMerge};
use craft_wordmodel::section::SectionProps;
use craft_wordmodel::styles::StyleSheet;
use craft_wordmodel::table::{MAX_COLS, MAX_ROWS, MAX_TABLE_DEPTH};
use craft_wordmodel::{
  Block, Blocks, Cell, CoreProps, CustomProp, Document, NoteSeparators, Numbering, Paragraph, Part, PartKind, Row, Run,
  Settings, Source, Table, TextBody, free_id, para_block,
};
use myoxus_domain::text_doc::TextDocPackageFlavor;
use serde_json::{Map, Value};
use thiserror::Error;
use tracing::warn;
use yjs::text_doc_guard::{TEXT_DOC_MAX_UPDATE_BYTES, TEXT_DOC_ROOT_KEY, TextDocGuardError, validate_text_doc_doc};
use yrs::types::text::YChange;
use yrs::updates::decoder::DecodeLimits;
use yrs::{Any, Doc, Map as _, OffsetKind, Options, Out, ReadTxn, Text as _, Transact, Update};

use super::revisions_write::{
  RevisionRegistry, attrs_to_json_object, extract_para_mark_revs_from_props, yjs_out_to_json_value,
};
use super::yjs_schema::{
  BODY_STORY_ID, ENDNOTE_STORY_PREFIX, FOOTER_STORY_PREFIX, FOOTNOTE_STORY_PREFIX, HEADER_STORY_PREFIX,
  TEXTBOX_STORY_PREFIX, compute_embedded_ole_ref, compute_graphic_opaque_ref, meta_keys, root_keys, story_keys,
};

/// Bounded package read limits when loading the active immutable `.docx` package.
const MAX_PACKAGE_PART_BYTES: u64 = 64 * 1024 * 1024;
const MAX_PACKAGE_TOTAL_BYTES: u64 = 256 * 1024 * 1024;
const MAX_PACKAGE_XML_ELEMENTS: usize = 2_000_000;
const MAX_GROUP_NESTING_DEPTH: usize = 16;

/// Pluggable comments-overlay hook invoked during `myoxus:text-doc` materialization
/// to resolve durable Postgres comment anchors (`textDocDurableId`) and overlay live
/// Postgres comments onto the materialized [`craft_wordmodel::Document`].
///
/// Wave 1 callers pass `None`; Wave 2 (`WD-10b`) wires `comments_overlay.rs` here.
pub trait TextDocCommentsOverlay {
  /// Resolve a `commentStart`/`commentEnd` anchor carrying a `textDocDurableId`:
  /// - `Some(Some(id))`: map this anchor to `id`.
  /// - `Some(None)`: suppress this anchor (e.g. deleted comment in Postgres).
  /// - `None`: fall back to package durable-ID mapping or sequential allocation.
  fn resolve_durable_id(&mut self, _durable_id: &str) -> Option<Option<u32>> {
    None
  }

  fn apply(&mut self, doc: &mut Document) -> Result<(), TextDocMaterializeError>;
}

/// Options controlling fail-closed `.docx` materialization.
pub struct MaterializeTextDocOptions<'a> {
  /// Authoritative document title (`docs.title`), written to `CoreProps.title`.
  pub doc_title: &'a str,
  /// Target OOXML package flavor (`.docx`, `.docm`, `.dotx`, `.dotm`).
  pub package_flavor: TextDocPackageFlavor,
  /// Explicit caller consent to drop unusable mail-merge settings on export.
  pub discard_unusable_mail_merge: bool,
  /// Active immutable package object bytes (`original_package_id` or `head_package_id`).
  pub active_package_bytes: Option<&'a [u8]>,
  /// Optional password if `active_package_bytes` is encrypted.
  pub active_package_password: Option<&'a str>,
  /// Workspace-stored image/SVG blobs keyed by workspace `blobKey`.
  pub workspace_media: BTreeMap<String, Arc<Vec<u8>>>,
  /// Optional comments overlay hook (wired in Wave 2 `WD-10b`).
  pub comments_overlay: Option<&'a mut dyn TextDocCommentsOverlay>,
}

impl Default for MaterializeTextDocOptions<'_> {
  fn default() -> Self {
    Self {
      doc_title: "",
      package_flavor: TextDocPackageFlavor::Docx,
      discard_unusable_mail_merge: false,
      active_package_bytes: None,
      active_package_password: None,
      workspace_media: BTreeMap::new(),
      comments_overlay: None,
    }
  }
}

/// Materialized Text document model and encoded OOXML package bytes.
#[derive(Clone, Debug)]
pub struct MaterializedTextDoc {
  pub docx_bytes: Vec<u8>,
  pub document: Document,
  pub preserved_untouched_glossary: bool,
}

/// Fail-closed materialization error.
#[derive(Debug, Error)]
pub enum TextDocMaterializeError {
  #[error("text document Yjs payload exceeds maximum allowed size")]
  ExceedsMaxBytes,
  #[error("invalid text document Yjs payload: {0}")]
  InvalidYjs(String),
  #[error("text document Yjs validation failed: {0}")]
  Guard(#[from] TextDocGuardError),
  #[error("failed to read active word package: {0}")]
  PackageRead(String),
  #[error("mail merge settings cannot be preserved without explicit consent: {0}")]
  MailMerge(String),
  #[error("failed to write word package: {0}")]
  DocxWrite(String),
  #[error("text document structural bounds exceeded: {0}")]
  BoundsExceeded(&'static str),
  #[error("invalid text document structure: {0}")]
  InvalidStructure(&'static str),
  #[error("failed to deserialize text document payload: {0}")]
  Json(#[from] serde_json::Error),
  #[error("comments overlay failed: {0}")]
  CommentsOverlay(String),
}

fn map_flavor(flavor: TextDocPackageFlavor) -> Flavor {
  match flavor {
    TextDocPackageFlavor::Docx => Flavor::Document,
    TextDocPackageFlavor::Docm => Flavor::MacroDocument,
    TextDocPackageFlavor::Dotx => Flavor::Template,
    TextDocPackageFlavor::Dotm => Flavor::MacroTemplate,
  }
}

fn map_docx_error(err: DocxError) -> TextDocMaterializeError {
  match err {
    DocxError::MailMerge(reason) => TextDocMaterializeError::MailMerge(reason),
    other => TextDocMaterializeError::DocxWrite(other.to_string()),
  }
}

/// Materialize `yjs_bytes` + optional active package into [`craft_wordmodel::Document`]
/// and serialize via [`craft_docx::write_as_with_options`].
pub fn materialize_text_doc_bytes(
  yjs_bytes: &[u8],
  opts: &mut MaterializeTextDocOptions<'_>,
) -> Result<MaterializedTextDoc, TextDocMaterializeError> {
  let (document, preserved_untouched_glossary) = materialize_text_doc_to_model(yjs_bytes, opts)?;
  let flavor = map_flavor(opts.package_flavor);
  let write_opts = WriteOptions {
    discard_unusable_mail_merge: opts.discard_unusable_mail_merge,
  };
  let docx_bytes = craft_docx::write_as_with_options(&document, flavor, write_opts).map_err(map_docx_error)?;
  Ok(MaterializedTextDoc {
    docx_bytes,
    document,
    preserved_untouched_glossary,
  })
}

/// Materialize `yjs_bytes` + optional active package into [`craft_wordmodel::Document`]
/// without zip serialization (running `pairId` reconciliation, CRDT table normalization,
/// `CoreProps.title`, privacy/protection/glossary/passthrough preservation, and optional
/// comments overlay hook).
pub fn materialize_text_doc_to_model(
  yjs_bytes: &[u8],
  opts: &mut MaterializeTextDocOptions<'_>,
) -> Result<(Document, bool), TextDocMaterializeError> {
  if yjs_bytes.len() > TEXT_DOC_MAX_UPDATE_BYTES {
    return Err(TextDocMaterializeError::ExceedsMaxBytes);
  }

  let ydoc = Doc::with_options(Options {
    offset_kind: OffsetKind::Utf16,
    ..Default::default()
  });
  if !yjs_bytes.is_empty() {
    let update = Update::decode_v1_with_limits(yjs_bytes, &DecodeLimits::default().with_reject_trailing_bytes(true))
      .map_err(|e| TextDocMaterializeError::InvalidYjs(e.to_string()))?;
    let mut txn = ydoc.transact_mut();
    txn
      .apply_update(update)
      .map_err(|e| TextDocMaterializeError::InvalidYjs(e.to_string()))?;
  }
  validate_text_doc_doc(&ydoc)?;

  let pkg_doc = match opts.active_package_bytes {
    Some(bytes) => {
      let parsed = craft_docx::read_with_limits(
        bytes,
        opts.active_package_password,
        MAX_PACKAGE_PART_BYTES,
        MAX_PACKAGE_TOTAL_BYTES,
        MAX_PACKAGE_XML_ELEMENTS,
      )
      .map_err(|e| TextDocMaterializeError::PackageRead(e.to_string()))?;
      Some(parsed)
    }
    None => None,
  };

  let pkg_index = PackageIndex::from_package(pkg_doc.as_ref());
  let txn = ydoc.transact();
  let root = txn
    .get_map(TEXT_DOC_ROOT_KEY)
    .ok_or(TextDocMaterializeError::InvalidStructure(
      "missing myoxus:text-doc root",
    ))?;

  let mut revisions = match root.get(&txn, root_keys::REVISIONS) {
    Some(Out::YMap(rev_map)) => RevisionRegistry::from_yjs_map(Some(&rev_map), &txn),
    _ => RevisionRegistry::default(),
  };

  let stories_map = match root.get(&txn, root_keys::STORIES) {
    Some(Out::YMap(m)) => m,
    _ => return Err(TextDocMaterializeError::InvalidStructure("missing stories map")),
  };
  let objects_map = match root.get(&txn, root_keys::OBJECTS) {
    Some(Out::YMap(m)) => m,
    _ => return Err(TextDocMaterializeError::InvalidStructure("missing objects map")),
  };
  let meta_map = match root.get(&txn, root_keys::META) {
    Some(Out::YMap(m)) => m,
    _ => return Err(TextDocMaterializeError::InvalidStructure("missing meta map")),
  };

  // 1. Collect all stories and assign deterministic non-colliding `u32` Part IDs to
  //    header, footer, footnote, endnote, and textbox stories.
  let mut story_refs: BTreeMap<String, yrs::MapRef> = BTreeMap::new();
  for (story_id, out) in stories_map.iter(&txn) {
    let Out::YMap(story_map) = out else {
      return Err(TextDocMaterializeError::InvalidStructure("story entry must be a Y.Map"));
    };
    story_refs.insert(story_id.to_string(), story_map);
  }
  let story_to_part_id = allocate_story_part_ids(&story_refs, &txn)?;

  // 2. Reconstruct meta (CoreProps, CustomProps, Settings, LastSection, Styles,
  //    Numbering, Sources, NoteSeparators, SVG pointers, MissingPictures, SkippedParts).
  let mut doc = Document::new();
  doc.body.clear();
  doc.parts.clear();

  let svg_pointers = read_svg_pointers(&meta_map, &txn);

  doc.core = read_core_props(&meta_map, &txn, pkg_doc.as_ref())?;
  doc.core.title = opts.doc_title.to_string();

  doc.custom_props = read_custom_props(&meta_map, &txn, pkg_doc.as_ref())?;
  doc.sources = read_sources(&meta_map, &txn, pkg_doc.as_ref())?;

  doc.settings = read_settings(&meta_map, &txn, pkg_doc.as_ref())?;
  if doc.settings.remove_personal_info {
    doc.core.creator.clear();
    doc.core.last_modified_by.clear();
  }

  doc.last_section = read_last_section(&meta_map, &txn, &mut revisions, &story_to_part_id)?;
  doc.styles = Arc::new(read_styles(
    &meta_map,
    &txn,
    &mut revisions,
    pkg_doc.as_ref().and_then(|p| p.styles.latent_styles.as_deref()),
  )?);
  doc.numbering = Arc::new(read_numbering(&meta_map, &txn, &mut revisions)?);
  doc.footnote_separators = read_note_separators(&meta_map, meta_keys::FOOTNOTE_SEPARATORS, &txn, &mut revisions)?;
  doc.endnote_separators = read_note_separators(&meta_map, meta_keys::ENDNOTE_SEPARATORS, &txn, &mut revisions)?;
  doc.missing_pictures = read_missing_pictures(&meta_map, &txn);
  doc.skipped_parts = read_skipped_parts(&meta_map, &txn);

  // 3. Parse all objects up front and index media requirements.
  let raw_objects = read_raw_objects(&objects_map, &txn)?;

  // 4. Pre-write CRDT table normalization plan + pairId reconciliation across
  //    all 5 paired marker kinds (`CommentStart/End`, `BookmarkStart/End`,
  //    `PermStart/End`, `FieldStart/End`, `ControlStart/End`).
  let initial_next_comment_id = compute_initial_next_comment_id(pkg_doc.as_ref(), &raw_objects);
  let mut ctx = MaterializeCtx {
    txn: &txn,
    story_refs: &story_refs,
    raw_objects: &raw_objects,
    story_to_part_id: &story_to_part_id,
    pkg_index: &pkg_index,
    pkg_doc: pkg_doc.as_ref(),
    workspace_media: &opts.workspace_media,
    svg_pointers: &svg_pointers,
    revisions: &mut revisions,
    comments_overlay: opts.comments_overlay.as_deref_mut(),
    fallback_durable_to_id: HashMap::new(),
    next_durable_comment_id: initial_next_comment_id,
    media: BTreeMap::new(),
    svg_images: BTreeMap::new(),
    marker_decisions: HashMap::new(),
    normalized_tables: HashMap::new(),
  };

  // Normalize all tables first (so cell story ordering & absorbed duplicates are settled
  // before pairId scanning traverses top-level stories into their cells).
  ctx.prepare_all_stories()?;

  // Materialize `body` and every secondary Part story.
  let mut body_blocks = ctx.materialize_story(BODY_STORY_ID, 0)?;
  ensure_story_trailing_paragraph(&mut body_blocks);
  doc.body = body_blocks;

  for (story_id, &part_id) in &story_to_part_id {
    let story_map = story_refs
      .get(story_id)
      .ok_or(TextDocMaterializeError::InvalidStructure("missing mapped story"))?;
    let kind = story_kind_from_map(story_map, &txn)?;
    let part_kind = match kind {
      StoryKindTag::Header => PartKind::Header,
      StoryKindTag::Footer => PartKind::Footer,
      StoryKindTag::Footnote => PartKind::Footnote,
      StoryKindTag::Endnote => PartKind::Endnote,
      StoryKindTag::Textbox => PartKind::TextBox,
      StoryKindTag::Body | StoryKindTag::Cell => continue,
    };
    let text_body = if part_kind == PartKind::TextBox {
      read_text_body(story_map, &txn, &story_to_part_id)?
    } else {
      TextBody::default()
    };
    let mut blocks = ctx.materialize_story(story_id, 0)?;
    ensure_story_trailing_paragraph(&mut blocks);
    doc.parts.insert(
      part_id,
      Part {
        kind: part_kind,
        blocks,
        body: text_body,
      },
    );
  }

  // Ensure settings.pagePicture media is carried into `doc.media`.
  if let Some(page_pic) = &doc.settings.page_picture
    && !page_pic.media.is_empty()
  {
    ctx.ensure_named_media(&page_pic.media);
  }

  doc.media = std::mem::take(&mut ctx.media);
  doc.svg_images = std::mem::take(&mut ctx.svg_images);
  drop(ctx);

  // 5. Populate revision table.
  doc.revisions = revisions.into_revisions();

  // 6. Preserve passthrough (embedded fonts, unmodeled parts, settings_merge orig,
  //    mailMerge rels, customXml, app.kept, theme.fonts, VBA), untouched glossary,
  //    and original comments (ready for optional `comments_overlay` hook).
  let mut preserved_untouched_glossary = false;
  if let Some(pkg) = pkg_doc.as_ref() {
    doc.passthrough = pkg.passthrough.clone();
    doc.glossary = pkg.glossary.clone();
    if !pkg.glossary.is_empty() {
      let current_fp = craft_docx::glossary_fingerprint(&doc);
      if pkg
        .passthrough
        .get("wordcraft:glossary.read")
        .is_some_and(|orig| orig.as_slice() == current_fp.as_bytes())
      {
        preserved_untouched_glossary = true;
      }
    }
    copy_package_comments_and_parts(&mut doc, pkg);
    copy_package_comment_media(&mut doc, pkg);
  }

  // 7. Invoke pluggable comments overlay hook (`WD-10b` extension point).
  if let Some(overlay) = opts.comments_overlay.as_deref_mut() {
    overlay.apply(&mut doc)?;
  }

  // 8. Final OOXML safety balancing and story/cell non-emptiness invariants.
  doc.balance_field_ranges();
  doc.balance_controls();
  doc.ensure_nonempty();

  Ok((doc, preserved_untouched_glossary))
}

fn copy_package_comments_and_parts(doc: &mut Document, pkg: &Document) {
  if pkg.comments.is_empty() {
    return;
  }
  let mut used_ids: HashSet<u32> = doc.parts.keys().copied().collect();
  let mut largest = doc.parts.keys().copied().max();
  for (&cid, comment) in &pkg.comments {
    let mut cloned = comment.clone();
    if let Some(part) = pkg.parts.get(&comment.part) {
      let target_part_id = if !used_ids.contains(&comment.part) {
        comment.part
      } else {
        let next = free_id(largest, used_ids.iter().copied(), 1).unwrap_or(u32::MAX);
        largest = Some(largest.map_or(next, |m| m.max(next)));
        next
      };
      used_ids.insert(target_part_id);
      cloned.part = target_part_id;
      let mut part_clone = part.clone();
      ensure_story_trailing_paragraph(&mut part_clone.blocks);
      doc.parts.insert(target_part_id, part_clone);
    }
    doc.comments.insert(cid, cloned);
  }
}

fn copy_package_comment_media(doc: &mut Document, pkg: &Document) {
  for comment in pkg.comments.values() {
    if let Some(part) = pkg.parts.get(&comment.part) {
      collect_media_from_blocks(&part.blocks, pkg, doc);
    }
  }
}

fn collect_media_from_blocks(blocks: &[Arc<Block>], pkg: &Document, dst: &mut Document) {
  for block in blocks {
    match &**block {
      Block::Para(p) => {
        for obj in &p.objects {
          collect_media_from_obj(obj, pkg, dst);
        }
      }
      Block::Table(t) => {
        for row in &t.rows {
          for cell in &row.cells {
            if let Some(pic) = &cell.props.picture
              && let Some(bytes) = pkg.media.get(&pic.media)
            {
              dst.media.entry(pic.media.clone()).or_insert_with(|| bytes.clone());
            }
            collect_media_from_blocks(&cell.blocks, pkg, dst);
          }
        }
      }
    }
  }
}

fn collect_media_from_obj(obj: &InlineObject, pkg: &Document, dst: &mut Document) {
  match obj {
    InlineObject::Image { media, .. } => {
      if let Some(bytes) = pkg.media.get(media) {
        dst.media.entry(media.clone()).or_insert_with(|| bytes.clone());
      }
      if let Some(svg_key) = pkg.svg_images.get(media)
        && let Some(svg_bytes) = pkg.media.get(svg_key)
      {
        dst.media.entry(svg_key.clone()).or_insert_with(|| svg_bytes.clone());
        dst.svg_images.entry(media.clone()).or_insert_with(|| svg_key.clone());
      }
    }
    InlineObject::Graphic { graphic, .. } => {
      for item in &graphic.items {
        if let GraphicItem::Image { media, .. } = item
          && let Some(bytes) = pkg.media.get(media)
        {
          dst.media.entry(media.clone()).or_insert_with(|| bytes.clone());
        }
      }
    }
    InlineObject::Group { children, .. } => {
      for child in children {
        collect_media_from_obj(&child.obj, pkg, dst);
      }
    }
    _ => {}
  }
}

struct PackageIndex {
  graphics: HashMap<String, Arc<Graphic>>,
  ole: HashMap<String, Arc<Embedded>>,
  comment_durable_to_id: HashMap<String, u32>,
}

impl PackageIndex {
  fn from_package(pkg: Option<&Document>) -> Self {
    let mut idx = Self {
      graphics: HashMap::new(),
      ole: HashMap::new(),
      comment_durable_to_id: HashMap::new(),
    };
    let Some(doc) = pkg else {
      return idx;
    };
    for (&cid, comment) in &doc.comments {
      if let Some(durable) = &comment.durable_id {
        idx.comment_durable_to_id.insert(durable.clone(), cid);
      }
    }
    idx.scan_blocks(&doc.body, 0);
    for part in doc.parts.values() {
      idx.scan_blocks(&part.blocks, 0);
    }
    for blocks in [
      &doc.footnote_separators.separator,
      &doc.footnote_separators.continuation_separator,
      &doc.footnote_separators.continuation_notice,
      &doc.endnote_separators.separator,
      &doc.endnote_separators.continuation_separator,
      &doc.endnote_separators.continuation_notice,
    ]
    .into_iter()
    .flatten()
    {
      idx.scan_blocks(blocks, 0);
    }
    idx
  }

  fn scan_blocks(&mut self, blocks: &[Arc<Block>], depth: usize) {
    if depth > MAX_TABLE_DEPTH {
      return;
    }
    for block in blocks {
      match &**block {
        Block::Para(p) => {
          for obj in &p.objects {
            self.scan_obj(obj, 0);
          }
        }
        Block::Table(t) => {
          for row in &t.rows {
            for cell in &row.cells {
              self.scan_blocks(&cell.blocks, depth + 1);
            }
          }
        }
      }
    }
  }

  fn scan_obj(&mut self, obj: &InlineObject, group_depth: usize) {
    if group_depth > MAX_GROUP_NESTING_DEPTH {
      return;
    }
    match obj {
      InlineObject::Image {
        ole: Some(embedded), ..
      } => {
        if let Ok(key) = compute_embedded_ole_ref(embedded) {
          self.ole.entry(key).or_insert_with(|| embedded.clone());
        }
      }
      InlineObject::Graphic { graphic, .. } => {
        if let Ok(key) = compute_graphic_opaque_ref(graphic) {
          self.graphics.entry(key).or_insert_with(|| graphic.clone());
        }
      }
      InlineObject::Group { children, .. } => {
        for child in children {
          self.scan_obj(&child.obj, group_depth + 1);
        }
      }
      _ => {}
    }
  }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StoryKindTag {
  Body,
  Header,
  Footer,
  Footnote,
  Endnote,
  Textbox,
  Cell,
}

fn story_kind_from_map<T: ReadTxn>(story_map: &yrs::MapRef, txn: &T) -> Result<StoryKindTag, TextDocMaterializeError> {
  match story_map.get(txn, story_keys::KIND) {
    Some(Out::Any(Any::String(s))) => match s.as_ref() {
      "body" => Ok(StoryKindTag::Body),
      "header" => Ok(StoryKindTag::Header),
      "footer" => Ok(StoryKindTag::Footer),
      "footnote" => Ok(StoryKindTag::Footnote),
      "endnote" => Ok(StoryKindTag::Endnote),
      "textbox" => Ok(StoryKindTag::Textbox),
      "cell" => Ok(StoryKindTag::Cell),
      _ => Err(TextDocMaterializeError::InvalidStructure("unknown story kind")),
    },
    _ => Err(TextDocMaterializeError::InvalidStructure("story missing kind")),
  }
}

fn allocate_story_part_ids<T: ReadTxn>(
  stories: &BTreeMap<String, yrs::MapRef>,
  txn: &T,
) -> Result<BTreeMap<String, u32>, TextDocMaterializeError> {
  let mut mapping = BTreeMap::new();
  let mut used = HashSet::new();
  let mut unparsed = Vec::new();

  for (story_id, story_map) in stories {
    let kind = story_kind_from_map(story_map, txn)?;
    if matches!(kind, StoryKindTag::Body | StoryKindTag::Cell) {
      continue;
    }
    let suffix = match kind {
      StoryKindTag::Header => story_id.strip_prefix(HEADER_STORY_PREFIX),
      StoryKindTag::Footer => story_id.strip_prefix(FOOTER_STORY_PREFIX),
      StoryKindTag::Footnote => story_id.strip_prefix(FOOTNOTE_STORY_PREFIX),
      StoryKindTag::Endnote => story_id.strip_prefix(ENDNOTE_STORY_PREFIX),
      StoryKindTag::Textbox => story_id.strip_prefix(TEXTBOX_STORY_PREFIX),
      StoryKindTag::Body | StoryKindTag::Cell => None,
    };
    if let Some(num_str) = suffix
      && let Ok(parsed_id) = num_str.parse::<u32>()
      && parsed_id > 0
      && used.insert(parsed_id)
    {
      mapping.insert(story_id.clone(), parsed_id);
    } else {
      unparsed.push(story_id.clone());
    }
  }

  let mut largest = used.iter().copied().max();
  for story_id in unparsed {
    let next_id = free_id(largest, used.iter().copied(), 1)
      .ok_or(TextDocMaterializeError::BoundsExceeded("exhausted story part IDs"))?;
    used.insert(next_id);
    largest = Some(largest.map_or(next_id, |m| m.max(next_id)));
    mapping.insert(story_id, next_id);
  }
  Ok(mapping)
}

#[derive(Default)]
struct SvgPointerTable {
  workspace_svg_by_raster: HashMap<String, String>,
  package_svg_by_raster: HashMap<String, String>,
}

fn read_svg_pointers<T: ReadTxn>(meta_map: &yrs::MapRef, txn: &T) -> SvgPointerTable {
  let mut table = SvgPointerTable::default();
  if let Some(out) = meta_map.get(txn, meta_keys::SVG_IMAGES)
    && let Some(obj) = yjs_out_to_json_value(out, txn).as_object()
  {
    for (k, v) in obj {
      if let Some(s) = v.as_str() {
        table.workspace_svg_by_raster.insert(k.clone(), s.to_string());
      }
    }
  }
  if let Some(out) = meta_map.get(txn, meta_keys::PACKAGE_SVG_IMAGES)
    && let Some(obj) = yjs_out_to_json_value(out, txn).as_object()
  {
    for (k, v) in obj {
      if let Some(s) = v.as_str() {
        table.package_svg_by_raster.insert(k.clone(), s.to_string());
      }
    }
  }
  table
}

fn read_core_props<T: ReadTxn>(
  meta_map: &yrs::MapRef,
  txn: &T,
  pkg_doc: Option<&Document>,
) -> Result<CoreProps, TextDocMaterializeError> {
  if let Some(out) = meta_map.get(txn, meta_keys::CORE_PROPS) {
    let val = yjs_out_to_json_value(out, txn);
    if !val.is_null() {
      return Ok(serde_json::from_value(val)?);
    }
  }
  Ok(pkg_doc.map(|d| d.core.clone()).unwrap_or_default())
}

fn read_custom_props<T: ReadTxn>(
  meta_map: &yrs::MapRef,
  txn: &T,
  pkg_doc: Option<&Document>,
) -> Result<Vec<CustomProp>, TextDocMaterializeError> {
  if let Some(out) = meta_map.get(txn, meta_keys::CUSTOM_PROPS) {
    let val = yjs_out_to_json_value(out, txn);
    if !val.is_null() {
      return Ok(serde_json::from_value(val)?);
    }
  }
  Ok(pkg_doc.map(|d| d.custom_props.clone()).unwrap_or_default())
}

fn read_sources<T: ReadTxn>(
  meta_map: &yrs::MapRef,
  txn: &T,
  pkg_doc: Option<&Document>,
) -> Result<Vec<Source>, TextDocMaterializeError> {
  if let Some(out) = meta_map.get(txn, meta_keys::SOURCES) {
    let val = yjs_out_to_json_value(out, txn);
    if !val.is_null() {
      return Ok(serde_json::from_value(val)?);
    }
  }
  Ok(pkg_doc.map(|d| d.sources.clone()).unwrap_or_default())
}

fn read_settings<T: ReadTxn>(
  meta_map: &yrs::MapRef,
  txn: &T,
  pkg_doc: Option<&Document>,
) -> Result<Settings, TextDocMaterializeError> {
  let mut settings = if let Some(out) = meta_map.get(txn, meta_keys::SETTINGS) {
    let mut val = yjs_out_to_json_value(out, txn);
    if let Some(page_pic) = val.get_mut("pagePicture").and_then(Value::as_object_mut)
      && let Some(fill_type) = page_pic.remove("fillType")
      && !page_pic.contains_key("fill_type")
    {
      page_pic.insert("fill_type".to_string(), fill_type);
    }
    if val.is_null() {
      Settings::default()
    } else {
      serde_json::from_value(val)?
    }
  } else {
    pkg_doc.map(|d| d.settings.clone()).unwrap_or_default()
  };

  if let Some(pkg) = pkg_doc {
    if pkg.settings.protection.is_some() {
      settings.protection = pkg.settings.protection.clone();
      settings.protect_formatting = pkg.settings.protect_formatting;
      settings.protect_hash = pkg.settings.protect_hash.clone();
    }
    if settings.roman_fonts.is_empty() && !pkg.settings.roman_fonts.is_empty() {
      settings.roman_fonts = pkg.settings.roman_fonts.clone();
    }
  }

  if settings.protection.as_deref() == Some("trackedChanges") {
    settings.track_changes = true;
  }

  Ok(settings)
}

fn read_last_section<T: ReadTxn>(
  meta_map: &yrs::MapRef,
  txn: &T,
  revisions: &mut RevisionRegistry,
  story_to_part_id: &BTreeMap<String, u32>,
) -> Result<SectionProps, TextDocMaterializeError> {
  let Some(out) = meta_map.get(txn, meta_keys::LAST_SECTION) else {
    return Ok(SectionProps::default());
  };
  let mut val = yjs_out_to_json_value(out, txn);
  if val.is_null() {
    return Ok(SectionProps::default());
  }
  normalize_section_json_value(&mut val, revisions, story_to_part_id);
  Ok(serde_json::from_value(val)?)
}

fn normalize_section_json_value(
  val: &mut Value,
  revisions: &mut RevisionRegistry,
  story_to_part_id: &BTreeMap<String, u32>,
) {
  normalize_section_compat_fields(val);
  normalize_borders_in_value(val);
  revisions.rewrite_section_json(val, story_to_part_id);
}

fn normalize_section_compat_fields(val: &mut Value) {
  let Some(obj) = val.as_object_mut() else {
    return;
  };
  if let Some(margins) = obj.remove("margins").and_then(|v| v.as_object().cloned()) {
    for (src, dst) in [
      ("top", "marginTop"),
      ("bottom", "marginBottom"),
      ("left", "marginLeft"),
      ("right", "marginRight"),
      ("header", "header"),
      ("footer", "footer"),
      ("headerGap", "headerGap"),
      ("footerGap", "footerGap"),
    ] {
      if !obj.contains_key(dst)
        && let Some(v) = margins.get(src)
      {
        obj.insert(dst.to_string(), v.clone());
      }
    }
  }
  if let Some(cols_num) = obj.get("columns").and_then(Value::as_u64) {
    let spacing = obj.remove("colSpacing").and_then(|v| v.as_f64()).unwrap_or(36.0);
    let widths = obj
      .remove("colWidths")
      .and_then(|v| v.as_array().cloned())
      .unwrap_or_default();
    let sep = obj.remove("colSep").and_then(|v| v.as_bool()).unwrap_or(false);
    let mapped_widths: Vec<Value> = widths
      .into_iter()
      .map(|w| Value::Array(vec![w, Value::from(spacing)]))
      .collect();
    obj.insert(
      "columns".to_string(),
      serde_json::json!({
        "count": cols_num,
        "space": spacing,
        "separator": sep,
        "widths": mapped_widths,
      }),
    );
  }
  if let Some(bidi) = obj.remove("bidi")
    && !obj.contains_key("rtl")
  {
    obj.insert("rtl".to_string(), bidi);
  }
  if let Some(fmt_change) = obj.get_mut("fmtChange").and_then(Value::as_object_mut)
    && let Some(old) = fmt_change.get_mut("old")
  {
    normalize_section_compat_fields(old);
  }
}

fn read_styles<T: ReadTxn>(
  meta_map: &yrs::MapRef,
  txn: &T,
  revisions: &mut RevisionRegistry,
  pkg_latent_styles: Option<&str>,
) -> Result<StyleSheet, TextDocMaterializeError> {
  let Some(out) = meta_map.get(txn, meta_keys::STYLES) else {
    let mut sheet = StyleSheet::builtin();
    if sheet.latent_styles.is_none() {
      sheet.latent_styles = pkg_latent_styles.map(str::to_string);
    }
    return Ok(sheet);
  };
  let mut val = yjs_out_to_json_value(out, txn);
  if val.is_null() {
    let mut sheet = StyleSheet::builtin();
    if sheet.latent_styles.is_none() {
      sheet.latent_styles = pkg_latent_styles.map(str::to_string);
    }
    return Ok(sheet);
  }
  normalize_borders_in_value(&mut val);
  normalize_para_compat_in_value(&mut val);
  if let Some(obj) = val.as_object_mut() {
    if let Some(def_para) = obj.get_mut("defaultPara") {
      revisions.rewrite_props_json(def_para);
    }
    if let Some(def_chr) = obj.get_mut("defaultChr") {
      revisions.rewrite_props_json(def_chr);
    }
    if let Some(style_list) = obj.get_mut("styles").and_then(Value::as_array_mut) {
      for style in style_list {
        revisions.rewrite_style_json(style);
      }
    }
  }
  let mut sheet: StyleSheet = serde_json::from_value(val)?;
  if sheet.latent_styles.is_none() {
    sheet.latent_styles = pkg_latent_styles.map(str::to_string);
  }
  Ok(sheet)
}

fn read_numbering<T: ReadTxn>(
  meta_map: &yrs::MapRef,
  txn: &T,
  revisions: &mut RevisionRegistry,
) -> Result<Numbering, TextDocMaterializeError> {
  let Some(out) = meta_map.get(txn, meta_keys::NUMBERING) else {
    return Ok(Numbering::default());
  };
  let mut val = yjs_out_to_json_value(out, txn);
  if val.is_null() {
    return Ok(Numbering::default());
  }
  normalize_borders_in_value(&mut val);
  if let Some(obj) = val.as_object_mut() {
    if let Some(abstracts) = obj.get_mut("abstracts").and_then(Value::as_array_mut) {
      for abs in abstracts {
        if let Some(abs_obj) = abs.as_object_mut() {
          if let Some(v) = abs_obj.remove("multiLevelType")
            && !abs_obj.contains_key("multi_level_type")
          {
            abs_obj.insert("multi_level_type".to_string(), v);
          }
          if let Some(v) = abs_obj.remove("restartAfterSectionBreak")
            && !abs_obj.contains_key("restart_after_section_break")
          {
            abs_obj.insert("restart_after_section_break".to_string(), v);
          }
          if let Some(levels) = abs_obj.get_mut("levels").and_then(Value::as_array_mut) {
            for lvl in levels {
              if let Some(chr) = lvl.as_object_mut().and_then(|l| l.get_mut("chr")) {
                revisions.rewrite_props_json(chr);
              }
            }
          }
        }
      }
    }
    if let Some(nums) = obj.get_mut("nums").and_then(Value::as_array_mut) {
      for num in nums {
        if let Some(overrides) = num
          .as_object_mut()
          .and_then(|n| n.get_mut("levelOverrides"))
          .and_then(Value::as_array_mut)
        {
          for entry in overrides {
            if let Some(pair) = entry.as_array_mut()
              && let Some(chr) = pair
                .get_mut(1)
                .and_then(Value::as_object_mut)
                .and_then(|l| l.get_mut("chr"))
            {
              revisions.rewrite_props_json(chr);
            }
          }
        }
      }
    }
  }
  Ok(serde_json::from_value(val)?)
}

fn read_note_separators<T: ReadTxn>(
  meta_map: &yrs::MapRef,
  key: &str,
  txn: &T,
  revisions: &mut RevisionRegistry,
) -> Result<NoteSeparators, TextDocMaterializeError> {
  let Some(out) = meta_map.get(txn, key) else {
    return Ok(NoteSeparators::default());
  };
  let mut val = yjs_out_to_json_value(out, txn);
  if val.is_null() {
    return Ok(NoteSeparators::default());
  }
  normalize_borders_in_value(&mut val);
  normalize_para_compat_in_value(&mut val);
  revisions.rewrite_props_json(&mut val);
  Ok(serde_json::from_value(val)?)
}

fn read_missing_pictures<T: ReadTxn>(meta_map: &yrs::MapRef, txn: &T) -> craft_wordmodel::MissingPictures {
  let Some(out) = meta_map.get(txn, meta_keys::MISSING_PICTURES) else {
    return craft_wordmodel::MissingPictures::default();
  };
  let val = yjs_out_to_json_value(out, txn);
  let Some(obj) = val.as_object() else {
    return craft_wordmodel::MissingPictures::default();
  };
  let mut mp = craft_wordmodel::MissingPictures::default();
  mp.main = obj.get("main").and_then(Value::as_str).unwrap_or_default().to_string();
  if let Some(list) = obj.get("list").and_then(Value::as_array) {
    for item in list {
      if let Ok(rec) = serde_json::from_value::<craft_wordmodel::MissingPicture>(item.clone()) {
        mp.push(rec);
      }
    }
  }
  if let Some(part_names) = obj.get("partNames").and_then(Value::as_object) {
    for (k, v) in part_names {
      if let (Ok(id), Some(name)) = (k.parse::<u32>(), v.as_str()) {
        mp.part_names.insert(id, Arc::from(name));
      }
    }
  }
  if let Some(media_parts) = obj.get("mediaParts").and_then(Value::as_object) {
    for (k, v) in media_parts {
      if let Some(name) = v.as_str() {
        mp.media_parts.insert(k.clone(), name.to_string());
      }
    }
  }
  mp.truncated = obj.get("truncated").and_then(Value::as_bool).unwrap_or(mp.truncated);
  if let Some(total) = obj.get("total").and_then(Value::as_u64) {
    mp.total = mp.total.max(total);
  }
  mp
}

fn read_skipped_parts<T: ReadTxn>(meta_map: &yrs::MapRef, txn: &T) -> Vec<String> {
  let Some(out) = meta_map.get(txn, meta_keys::SKIPPED_PARTS) else {
    return Vec::new();
  };
  let val = yjs_out_to_json_value(out, txn);
  serde_json::from_value(val).unwrap_or_default()
}

fn read_text_body<T: ReadTxn>(
  story_map: &yrs::MapRef,
  txn: &T,
  story_to_part_id: &BTreeMap<String, u32>,
) -> Result<TextBody, TextDocMaterializeError> {
  let Some(out) = story_map.get(txn, story_keys::PART_BODY) else {
    return Ok(TextBody::default());
  };
  let mut val = yjs_out_to_json_value(out, txn);
  if val.is_null() {
    return Ok(TextBody::default());
  }
  if let Some(obj) = val.as_object_mut()
    && let Some(next_story_id) = obj.remove("nextStoryId").and_then(|v| v.as_str().map(str::to_string))
    && let Some(&next_part_id) = story_to_part_id.get(&next_story_id)
  {
    obj.insert("next".to_string(), Value::from(next_part_id));
  }
  Ok(serde_json::from_value(val)?)
}

fn read_raw_objects<T: ReadTxn>(
  objects_map: &yrs::MapRef,
  txn: &T,
) -> Result<HashMap<String, Map<String, Value>>, TextDocMaterializeError> {
  let mut out = HashMap::with_capacity(objects_map.len(txn) as usize);
  for (obj_id, obj_val) in objects_map.iter(txn) {
    let json = yjs_out_to_json_value(obj_val, txn);
    let Some(map) = json.as_object().cloned() else {
      return Err(TextDocMaterializeError::InvalidStructure("object entry must be a map"));
    };
    out.insert(obj_id.to_string(), map);
  }
  Ok(out)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum MarkerPairKind {
  Comment,
  Bookmark,
  Perm,
  Field,
  Control,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MarkerEnd {
  Start,
  End,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct MarkerLoc {
  story_id: String,
  block_id: String,
  embed_ordinal: usize,
}

#[derive(Clone, Debug)]
struct MarkerDecision {
  keep: bool,
  aligned_name: Option<String>,
  aligned_id: Option<u32>,
}

struct PendingMarker {
  loc: MarkerLoc,
  aligned_name: Option<String>,
  aligned_id: Option<u32>,
}

#[derive(Clone, Debug)]
struct NormalizedCellPlan {
  start_idx: usize,
  end_idx: usize,
  vmerge: VMerge,
  primary_story_id: String,
  merged_story_ids: Vec<String>,
  props: CellProps,
  controls: ControlWrap,
}

struct NormalizedRowPlan {
  props: RowProps,
  controls: ControlWrap,
  cells: Vec<NormalizedCellPlan>,
}

struct NormalizedTablePlan {
  props: TableProps,
  controls: ControlWrap,
  grid: Vec<f32>,
  rows: Vec<NormalizedRowPlan>,
}

struct MaterializeCtx<'a, 'b, 'o, T: ReadTxn> {
  txn: &'a T,
  story_refs: &'a BTreeMap<String, yrs::MapRef>,
  raw_objects: &'a HashMap<String, Map<String, Value>>,
  story_to_part_id: &'a BTreeMap<String, u32>,
  pkg_index: &'a PackageIndex,
  pkg_doc: Option<&'a Document>,
  workspace_media: &'a BTreeMap<String, Arc<Vec<u8>>>,
  svg_pointers: &'a SvgPointerTable,
  revisions: &'a mut RevisionRegistry,
  comments_overlay: Option<&'b mut (dyn TextDocCommentsOverlay + 'o)>,
  fallback_durable_to_id: HashMap<String, u32>,
  next_durable_comment_id: u32,
  media: BTreeMap<String, Arc<Vec<u8>>>,
  svg_images: BTreeMap<String, String>,
  marker_decisions: HashMap<MarkerLoc, MarkerDecision>,
  normalized_tables: HashMap<(String, String), NormalizedTablePlan>,
}

impl<T: ReadTxn> MaterializeCtx<'_, '_, '_, T> {
  fn prepare_all_stories(&mut self) -> Result<(), TextDocMaterializeError> {
    let mut visited_cells = HashSet::new();
    let top_stories: Vec<String> = self
      .story_refs
      .iter()
      .filter_map(|(id, map)| {
        let kind = story_kind_from_map(map, self.txn).ok()?;
        (!matches!(kind, StoryKindTag::Cell)).then(|| id.clone())
      })
      .collect();

    for story_id in top_stories {
      let mut range_open_keyed: HashMap<(MarkerPairKind, String), Vec<PendingMarker>> = HashMap::new();
      let mut range_open_unkeyed: HashMap<(MarkerPairKind, String), Vec<PendingMarker>> = HashMap::new();
      self.prepare_story_recursive(
        &story_id,
        0,
        &mut visited_cells,
        &mut range_open_keyed,
        &mut range_open_unkeyed,
      )?;
      // Any remaining unclosed range starts in this top-level story are orphans.
      for pending in range_open_keyed
        .into_values()
        .chain(range_open_unkeyed.into_values())
        .flatten()
      {
        self.marker_decisions.insert(
          pending.loc,
          MarkerDecision {
            keep: false,
            aligned_name: None,
            aligned_id: None,
          },
        );
      }
    }
    Ok(())
  }

  fn prepare_story_recursive(
    &mut self,
    story_id: &str,
    table_depth: usize,
    visited_stories: &mut HashSet<String>,
    range_open_keyed: &mut HashMap<(MarkerPairKind, String), Vec<PendingMarker>>,
    range_open_unkeyed: &mut HashMap<(MarkerPairKind, String), Vec<PendingMarker>>,
  ) -> Result<(), TextDocMaterializeError> {
    if !visited_stories.insert(story_id.to_string()) {
      return Err(TextDocMaterializeError::InvalidStructure("cyclic story reference"));
    }

    let ordered_blocks = self.ordered_story_blocks(story_id)?;
    let mut tree_open_keyed: HashMap<(MarkerPairKind, String), Vec<PendingMarker>> = HashMap::new();
    let mut tree_open_unkeyed: HashMap<MarkerPairKind, Vec<PendingMarker>> = HashMap::new();

    for (block_id, block_map) in ordered_blocks {
      match block_kind(&block_map, self.txn)? {
        BlockKindTag::Para => {
          self.scan_para_markers(
            story_id,
            &block_id,
            &block_map,
            range_open_keyed,
            range_open_unkeyed,
            &mut tree_open_keyed,
            &mut tree_open_unkeyed,
          )?;
        }
        BlockKindTag::Table => {
          if table_depth >= MAX_TABLE_DEPTH {
            return Err(TextDocMaterializeError::BoundsExceeded("table nesting depth"));
          }
          let plan = self.normalize_table_plan(story_id, &block_id, &block_map)?;
          let cell_stories: Vec<String> = plan
            .rows
            .iter()
            .flat_map(|r| r.cells.iter())
            .flat_map(|c| std::iter::once(c.primary_story_id.clone()).chain(c.merged_story_ids.iter().cloned()))
            .collect();
          self
            .normalized_tables
            .insert((story_id.to_string(), block_id.clone()), plan);
          for cell_story_id in cell_stories {
            if cell_story_id.is_empty() {
              continue;
            }
            self.prepare_story_recursive(
              &cell_story_id,
              table_depth + 1,
              visited_stories,
              range_open_keyed,
              range_open_unkeyed,
            )?;
          }
        }
      }
    }

    // Any unclosed FieldStart/ControlStart within this block list is an orphan.
    for pending in tree_open_keyed
      .into_values()
      .chain(tree_open_unkeyed.into_values())
      .flatten()
    {
      self.marker_decisions.insert(
        pending.loc,
        MarkerDecision {
          keep: false,
          aligned_name: None,
          aligned_id: None,
        },
      );
    }

    visited_stories.remove(story_id);
    Ok(())
  }

  #[allow(clippy::too_many_arguments)]
  fn scan_para_markers(
    &mut self,
    story_id: &str,
    block_id: &str,
    block_map: &yrs::MapRef,
    range_open_keyed: &mut HashMap<(MarkerPairKind, String), Vec<PendingMarker>>,
    range_open_unkeyed: &mut HashMap<(MarkerPairKind, String), Vec<PendingMarker>>,
    tree_open_keyed: &mut HashMap<(MarkerPairKind, String), Vec<PendingMarker>>,
    tree_open_unkeyed: &mut HashMap<MarkerPairKind, Vec<PendingMarker>>,
  ) -> Result<(), TextDocMaterializeError> {
    let Some(Out::YText(text)) = block_map.get(self.txn, "text") else {
      return Err(TextDocMaterializeError::InvalidStructure("para.text must be Y.Text"));
    };

    let mut embed_ordinal = 0usize;
    for chunk in text.diff(self.txn, YChange::identity) {
      let Out::Any(Any::Map(embed)) = chunk.insert else {
        continue;
      };
      let Some(Any::String(obj_id)) = embed.get("objId") else {
        continue;
      };
      let current_ord = embed_ordinal;
      embed_ordinal += 1;

      let Some(obj_map) = self.raw_objects.get(obj_id.as_ref()) else {
        continue;
      };
      let Some(obj_type) = obj_map.get("type").and_then(Value::as_str) else {
        continue;
      };
      let Some((kind, end)) = classify_paired_marker(obj_type) else {
        continue;
      };

      let loc = MarkerLoc {
        story_id: story_id.to_string(),
        block_id: block_id.to_string(),
        embed_ordinal: current_ord,
      };
      let pair_id = obj_map
        .get("pairId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

      let (aligned_name, aligned_id, fallback_key) = match kind {
        MarkerPairKind::Bookmark => {
          let name = obj_map
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
          (Some(name.clone()), None, format!("bm:{name}"))
        }
        MarkerPairKind::Comment => {
          let Some(cid) = self.resolve_comment_id(obj_map) else {
            self.marker_decisions.insert(
              loc,
              MarkerDecision {
                keep: false,
                aligned_name: None,
                aligned_id: None,
              },
            );
            continue;
          };
          (None, Some(cid), format!("cm:{cid}"))
        }
        MarkerPairKind::Perm => {
          let pid = obj_map
            .get("permId")
            .and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok());
          (None, pid, format!("pm:{}", pid.unwrap_or(0)))
        }
        MarkerPairKind::Field => (None, None, "field".to_string()),
        MarkerPairKind::Control => (None, None, "control".to_string()),
      };

      let is_tree = matches!(kind, MarkerPairKind::Field | MarkerPairKind::Control);
      match end {
        MarkerEnd::Start => {
          let pending = PendingMarker {
            loc,
            aligned_name,
            aligned_id,
          };
          if let Some(pid) = pair_id {
            let map = if is_tree {
              &mut *tree_open_keyed
            } else {
              &mut *range_open_keyed
            };
            map.entry((kind, pid)).or_default().push(pending);
          } else if is_tree {
            tree_open_unkeyed.entry(kind).or_default().push(pending);
          } else {
            range_open_unkeyed
              .entry((kind, fallback_key))
              .or_default()
              .push(pending);
          }
        }
        MarkerEnd::End => {
          let matched = if let Some(pid) = pair_id {
            let map = if is_tree {
              &mut *tree_open_keyed
            } else {
              &mut *range_open_keyed
            };
            map.get_mut(&(kind, pid)).and_then(Vec::pop)
          } else if is_tree {
            tree_open_unkeyed.get_mut(&kind).and_then(Vec::pop)
          } else {
            range_open_unkeyed.get_mut(&(kind, fallback_key)).and_then(Vec::pop)
          };
          if let Some(start) = matched {
            self.marker_decisions.insert(
              start.loc,
              MarkerDecision {
                keep: true,
                aligned_name: start.aligned_name.clone(),
                aligned_id: start.aligned_id,
              },
            );
            self.marker_decisions.insert(
              loc,
              MarkerDecision {
                keep: true,
                aligned_name: start.aligned_name,
                aligned_id: start.aligned_id,
              },
            );
          } else {
            self.marker_decisions.insert(
              loc,
              MarkerDecision {
                keep: false,
                aligned_name: None,
                aligned_id: None,
              },
            );
          }
        }
      }
    }
    Ok(())
  }

  fn ordered_story_blocks(&self, story_id: &str) -> Result<Vec<(String, yrs::MapRef)>, TextDocMaterializeError> {
    let story_map = self
      .story_refs
      .get(story_id)
      .ok_or(TextDocMaterializeError::InvalidStructure("referenced story missing"))?;
    let Some(Out::YMap(blocks_map)) = story_map.get(self.txn, story_keys::BLOCKS) else {
      return Err(TextDocMaterializeError::InvalidStructure("story missing blocks map"));
    };

    let mut entries: Vec<(String, String, yrs::MapRef)> = Vec::new();
    for (block_id, block_out) in blocks_map.iter(self.txn) {
      let Out::YMap(block_map) = block_out else {
        return Err(TextDocMaterializeError::InvalidStructure("block must be a Y.Map"));
      };
      let order = match block_map.get(self.txn, "order") {
        Some(Out::Any(Any::String(ord))) => ord.to_string(),
        _ => return Err(TextDocMaterializeError::InvalidStructure("block missing order")),
      };
      entries.push((order, block_id.to_string(), block_map));
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    Ok(entries.into_iter().map(|(_, id, m)| (id, m)).collect())
  }

  fn normalize_table_plan(
    &mut self,
    _parent_story_id: &str,
    _block_id: &str,
    block_map: &yrs::MapRef,
  ) -> Result<NormalizedTablePlan, TextDocMaterializeError> {
    let table_props = match block_map.get(self.txn, "props") {
      Some(out) => {
        let mut val = yjs_out_to_json_value(out, self.txn);
        if val.is_null() {
          TableProps::default()
        } else {
          normalize_borders_in_value(&mut val);
          self.revisions.rewrite_props_json(&mut val);
          serde_json::from_value(val)?
        }
      }
      None => TableProps::default(),
    };

    let table_controls = match block_map.get(self.txn, "controls") {
      Some(out) => read_control_wrap(yjs_out_to_json_value(out, self.txn), self.revisions)?,
      None => ControlWrap::default(),
    };

    let Some(Out::YMap(grid_cols_map)) = block_map.get(self.txn, "gridCols") else {
      return Err(TextDocMaterializeError::InvalidStructure("table missing gridCols"));
    };
    if grid_cols_map.len(self.txn) as usize > MAX_COLS {
      return Err(TextDocMaterializeError::BoundsExceeded("table columns exceed MAX_COLS"));
    }

    let mut cols: Vec<(String, String, f32)> = Vec::new();
    for (col_id, col_out) in grid_cols_map.iter(self.txn) {
      let col_val = yjs_out_to_json_value(col_out, self.txn);
      let Some(col_obj) = col_val.as_object() else {
        return Err(TextDocMaterializeError::InvalidStructure("gridCol must be a map"));
      };
      let order = col_obj
        .get("order")
        .and_then(Value::as_str)
        .ok_or(TextDocMaterializeError::InvalidStructure("gridCol missing order"))?
        .to_string();
      let width = col_obj
        .get("width")
        .and_then(Value::as_f64)
        .map(|w| w as f32)
        .filter(|w| w.is_finite() && *w > 0.0)
        .unwrap_or(72.0);
      cols.push((order, col_id.to_string(), width));
    }
    cols.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let num_cols = cols.len();
    let col_index_by_id: HashMap<&str, usize> = cols
      .iter()
      .enumerate()
      .map(|(i, (_, id, _))| (id.as_str(), i))
      .collect();
    let grid_widths: Vec<f32> = cols.iter().map(|(_, _, w)| *w).collect();

    let Some(Out::YMap(rows_map)) = block_map.get(self.txn, "rows") else {
      return Err(TextDocMaterializeError::InvalidStructure("table missing rows"));
    };
    if rows_map.len(self.txn) as usize > MAX_ROWS {
      return Err(TextDocMaterializeError::BoundsExceeded("table rows exceed MAX_ROWS"));
    }

    struct RawRow {
      order: String,
      row_id: String,
      props: RowProps,
      controls: ControlWrap,
      grid_before: usize,
      active_end: usize,
    }
    let mut raw_rows: Vec<RawRow> = Vec::new();
    for (row_id, row_out) in rows_map.iter(self.txn) {
      let row_val = yjs_out_to_json_value(row_out, self.txn);
      let Some(row_obj) = row_val.as_object() else {
        return Err(TextDocMaterializeError::InvalidStructure("row must be a map"));
      };
      let order = row_obj
        .get("order")
        .and_then(Value::as_str)
        .ok_or(TextDocMaterializeError::InvalidStructure("row missing order"))?
        .to_string();
      let mut props = match row_obj.get("props") {
        Some(p) if !p.is_null() => {
          let mut p_val = p.clone();
          normalize_borders_in_value(&mut p_val);
          self.revisions.rewrite_props_json(&mut p_val);
          serde_json::from_value(p_val)?
        }
        _ => RowProps::default(),
      };
      let controls = match row_obj.get("controls") {
        Some(c) if !c.is_null() => read_control_wrap(c.clone(), self.revisions)?,
        _ => ControlWrap::default(),
      };
      let (gb, ga, active_end) = if num_cols == 0 {
        (0, 0, 0)
      } else {
        let mut gb = (props.grid_before as usize).min(num_cols);
        let mut ga = (props.grid_after as usize).min(num_cols);
        if gb >= num_cols.saturating_sub(ga) {
          gb = gb.min(num_cols - 1);
          ga = ga.min(num_cols - 1 - gb);
        }
        props.grid_before = gb as u32;
        props.grid_after = ga as u32;
        (gb, ga, num_cols - ga)
      };
      let _ = ga;
      raw_rows.push(RawRow {
        order,
        row_id: row_id.to_string(),
        props,
        controls,
        grid_before: gb,
        active_end,
      });
    }
    raw_rows.sort_by(|a, b| a.order.cmp(&b.order).then_with(|| a.row_id.cmp(&b.row_id)));

    if num_cols == 0 || raw_rows.is_empty() {
      return Ok(NormalizedTablePlan {
        props: table_props,
        controls: table_controls,
        grid: grid_widths,
        rows: Vec::new(),
      });
    }

    let row_index_by_id: HashMap<&str, usize> = raw_rows
      .iter()
      .enumerate()
      .map(|(i, r)| (r.row_id.as_str(), i))
      .collect();

    let Some(Out::YMap(cells_map)) = block_map.get(self.txn, "cells") else {
      return Err(TextDocMaterializeError::InvalidStructure("table missing cells"));
    };

    struct CandidateCell {
      existing_key: String,
      canonical_key: String,
      row_idx: usize,
      start_idx: usize,
      end_idx: usize,
      vmerge: VMerge,
      story_id: String,
      props: CellProps,
      controls: ControlWrap,
    }
    let mut candidates: Vec<CandidateCell> = Vec::new();

    for (existing_key, cell_out) in cells_map.iter(self.txn) {
      let cell_val = yjs_out_to_json_value(cell_out, self.txn);
      let Some(cell_obj) = cell_val.as_object() else {
        continue;
      };
      let Some(row_id) = cell_obj.get("rowId").and_then(Value::as_str) else {
        continue;
      };
      let Some(&row_idx) = row_index_by_id.get(row_id) else {
        continue;
      };
      let start_col_opt = cell_obj
        .get("startColId")
        .and_then(Value::as_str)
        .and_then(|id| col_index_by_id.get(id).copied());
      let end_col_opt = cell_obj
        .get("endColId")
        .and_then(Value::as_str)
        .and_then(|id| col_index_by_id.get(id).copied());
      let (mut start_idx, mut end_idx) = match (start_col_opt, end_col_opt) {
        (Some(s), Some(e)) => (s, e),
        (Some(s), None) => (s, s),
        (None, Some(e)) => (e, e),
        (None, None) => continue,
      };
      if start_idx > end_idx {
        std::mem::swap(&mut start_idx, &mut end_idx);
      }

      let row_meta = &raw_rows[row_idx];
      if end_idx < row_meta.grid_before || start_idx >= row_meta.active_end {
        continue;
      }
      start_idx = start_idx.max(row_meta.grid_before);
      end_idx = end_idx.min(row_meta.active_end - 1);

      let Some(story_id) = cell_obj.get("storyId").and_then(Value::as_str) else {
        continue;
      };
      if !self.story_refs.contains_key(story_id) {
        return Err(TextDocMaterializeError::InvalidStructure(
          "cell references missing story",
        ));
      }
      let vmerge = match cell_obj.get("vmerge").and_then(Value::as_str) {
        Some("restart") => VMerge::Restart,
        Some("continue") => VMerge::Continue,
        _ => VMerge::None,
      };
      let props = match cell_obj.get("props") {
        Some(p) if !p.is_null() => {
          let mut p_val = p.clone();
          normalize_borders_in_value(&mut p_val);
          self.revisions.rewrite_props_json(&mut p_val);
          serde_json::from_value(p_val)?
        }
        _ => CellProps::default(),
      };
      let controls = match cell_obj.get("controls") {
        Some(c) if !c.is_null() => read_control_wrap(c.clone(), self.revisions)?,
        _ => ControlWrap::default(),
      };

      let canonical_key = format!("{row_id}:{}", cols[start_idx].1);
      candidates.push(CandidateCell {
        existing_key: existing_key.to_string(),
        canonical_key,
        row_idx,
        start_idx,
        end_idx,
        vmerge,
        story_id: story_id.to_string(),
        props,
        controls,
      });
    }

    candidates.sort_by(|a, b| {
      a.canonical_key
        .cmp(&b.canonical_key)
        .then_with(|| a.existing_key.cmp(&b.existing_key))
    });

    // Deduplicate concurrent cells sharing the same `(rowId, startColId)`.
    let mut by_row: Vec<Vec<NormalizedCellPlan>> = (0..raw_rows.len()).map(|_| Vec::new()).collect();
    let mut seen_canonical: HashMap<String, usize> = HashMap::new();
    for cand in candidates {
      if let Some(&winner_idx) = seen_canonical.get(&cand.canonical_key) {
        if let Some(winner) = by_row[cand.row_idx].get_mut(winner_idx)
          && winner.primary_story_id != cand.story_id
          && !self.is_single_empty_paragraph_story(&cand.story_id)
        {
          winner.merged_story_ids.push(cand.story_id);
        }
        continue;
      }
      let row_list = &mut by_row[cand.row_idx];
      seen_canonical.insert(cand.canonical_key, row_list.len());
      row_list.push(NormalizedCellPlan {
        start_idx: cand.start_idx,
        end_idx: cand.end_idx,
        vmerge: cand.vmerge,
        primary_story_id: cand.story_id,
        merged_story_ids: Vec::new(),
        props: cand.props,
        controls: cand.controls,
      });
    }

    let mut normalized_rows: Vec<NormalizedRowPlan> = Vec::with_capacity(raw_rows.len());
    let mut prev_slots: Option<Vec<Option<(usize, usize, VMerge)>>> = None;

    for (r_idx, row_meta) in raw_rows.into_iter().enumerate() {
      let mut row_cells = std::mem::take(&mut by_row[r_idx]);
      row_cells.sort_by(|a, b| {
        a.start_idx
          .cmp(&b.start_idx)
          .then_with(|| a.end_idx.cmp(&b.end_idx))
          .then_with(|| a.primary_story_id.cmp(&b.primary_story_id))
      });

      let mut clean_cells: Vec<NormalizedCellPlan> = Vec::with_capacity(row_cells.len());
      for cell in row_cells {
        if let Some(prev) = clean_cells.last_mut()
          && cell.start_idx <= prev.end_idx
        {
          if cell.start_idx > prev.start_idx
            && cell.end_idx <= prev.end_idx
            && self.is_single_empty_paragraph_story(&cell.primary_story_id)
            && cell.merged_story_ids.is_empty()
          {
            // Absorb empty concurrent cell created inside a horizontally merged span.
            continue;
          } else if cell.start_idx > prev.start_idx {
            prev.end_idx = cell.start_idx - 1;
            clean_cells.push(cell);
          } else {
            if cell.primary_story_id != prev.primary_story_id
              && !self.is_single_empty_paragraph_story(&cell.primary_story_id)
            {
              prev.merged_story_ids.push(cell.primary_story_id);
            }
            for s in cell.merged_story_ids {
              if s != prev.primary_story_id {
                prev.merged_story_ids.push(s);
              }
            }
          }
        } else {
          clean_cells.push(cell);
        }
      }

      // Fill any uncovered grid gaps in `[grid_before .. active_end)` deterministically.
      let mut covered = vec![false; num_cols];
      for c in &clean_cells {
        for slot in covered.iter_mut().take(c.end_idx + 1).skip(c.start_idx) {
          *slot = true;
        }
      }
      for col_idx in row_meta.grid_before..row_meta.active_end {
        if !covered[col_idx] {
          clean_cells.push(NormalizedCellPlan {
            start_idx: col_idx,
            end_idx: col_idx,
            vmerge: VMerge::None,
            primary_story_id: String::new(),
            merged_story_ids: Vec::new(),
            props: CellProps {
              width: Some(grid_widths[col_idx]),
              span: 1,
              vmerge: VMerge::None,
              ..Default::default()
            },
            controls: ControlWrap::default(),
          });
        }
      }
      clean_cells.sort_by_key(|c| c.start_idx);

      // Reconcile `VMerge::Continue` against the preceding row's grid slots.
      let mut cur_slots: Vec<Option<(usize, usize, VMerge)>> = vec![None; num_cols];
      for cell in &mut clean_cells {
        if cell.vmerge == VMerge::Continue {
          let valid_parent = prev_slots
            .as_ref()
            .and_then(|slots| slots.get(cell.start_idx).copied().flatten())
            .is_some_and(|(p_start, p_end, p_vmerge)| {
              p_start == cell.start_idx
                && p_end == cell.end_idx
                && matches!(p_vmerge, VMerge::Restart | VMerge::Continue)
            });
          if !valid_parent {
            cell.vmerge = VMerge::None;
          }
        }
        cell.props.span = (cell.end_idx - cell.start_idx + 1).clamp(1, MAX_COLS) as u32;
        cell.props.vmerge = cell.vmerge;
        for slot in cur_slots.iter_mut().take(cell.end_idx + 1).skip(cell.start_idx) {
          *slot = Some((cell.start_idx, cell.end_idx, cell.vmerge));
        }
      }
      prev_slots = Some(cur_slots);

      normalized_rows.push(NormalizedRowPlan {
        props: row_meta.props,
        controls: row_meta.controls,
        cells: clean_cells,
      });
    }

    Ok(NormalizedTablePlan {
      props: table_props,
      controls: table_controls,
      grid: grid_widths,
      rows: normalized_rows,
    })
  }

  fn is_single_empty_paragraph_story(&self, story_id: &str) -> bool {
    let Ok(blocks) = self.ordered_story_blocks(story_id) else {
      return false;
    };
    if blocks.len() != 1 {
      return false;
    }
    let (_, block_map) = &blocks[0];
    if !matches!(block_kind(block_map, self.txn), Ok(BlockKindTag::Para)) {
      return false;
    }
    match block_map.get(self.txn, "text") {
      Some(Out::YText(text)) => {
        use yrs::GetString;
        text.get_string(self.txn).is_empty() && text.diff(self.txn, YChange::identity).is_empty()
      }
      _ => false,
    }
  }

  fn materialize_story(&mut self, story_id: &str, depth: usize) -> Result<Blocks, TextDocMaterializeError> {
    let ordered = self.ordered_story_blocks(story_id)?;
    let mut blocks: Blocks = Vec::with_capacity(ordered.len());
    for (block_id, block_map) in ordered {
      match block_kind(&block_map, self.txn)? {
        BlockKindTag::Para => {
          let para = self.materialize_para(story_id, &block_id, &block_map)?;
          blocks.push(para_block(para));
        }
        BlockKindTag::Table => {
          if let Some(table) = self.materialize_table(story_id, &block_id, depth)? {
            blocks.push(Arc::new(Block::Table(table)));
          }
        }
      }
    }
    ensure_story_trailing_paragraph(&mut blocks);
    Ok(blocks)
  }

  fn materialize_para(
    &mut self,
    story_id: &str,
    block_id: &str,
    block_map: &yrs::MapRef,
  ) -> Result<Paragraph, TextDocMaterializeError> {
    let mut extra_mark_ins = None;
    let mut extra_mark_del = None;
    let props = match block_map.get(self.txn, "props") {
      Some(out) => {
        let mut val = yjs_out_to_json_value(out, self.txn);
        if val.is_null() {
          ParaProps::default()
        } else {
          normalize_borders_in_value(&mut val);
          normalize_para_compat_in_value(&mut val);
          if let Some(obj) = val.as_object_mut() {
            (extra_mark_ins, extra_mark_del) = extract_para_mark_revs_from_props(self.revisions, obj);
          }
          self.revisions.rewrite_props_json(&mut val);
          serde_json::from_value(val)?
        }
      }
      None => ParaProps::default(),
    };

    let mut mark = match block_map.get(self.txn, "mark") {
      Some(out) => {
        let mut val = yjs_out_to_json_value(out, self.txn);
        if val.is_null() {
          CharProps::default()
        } else {
          normalize_borders_in_value(&mut val);
          self.revisions.rewrite_props_json(&mut val);
          serde_json::from_value(val)?
        }
      }
      None => CharProps::default(),
    };
    if mark.ins.is_none() {
      mark.ins = extra_mark_ins;
    }
    if mark.del.is_none() {
      mark.del = extra_mark_del;
    }

    let section = match block_map.get(self.txn, "section") {
      Some(out) => {
        let mut val = yjs_out_to_json_value(out, self.txn);
        if val.is_null() {
          None
        } else {
          normalize_section_json_value(&mut val, self.revisions, self.story_to_part_id);
          Some(Box::new(serde_json::from_value::<SectionProps>(val)?))
        }
      }
      None => None,
    };

    let Some(Out::YText(text_ref)) = block_map.get(self.txn, "text") else {
      return Err(TextDocMaterializeError::InvalidStructure("para missing Y.Text"));
    };

    let mut text = String::new();
    let mut runs: Vec<Run> = Vec::new();
    let mut objects: Vec<InlineObject> = Vec::new();
    let mut embed_ordinal = 0usize;

    for chunk in text_ref.diff(self.txn, YChange::identity) {
      let run_props = match chunk.attributes {
        Some(ref attrs) if !attrs.is_empty() => {
          let mut val = attrs_to_json_object(attrs);
          normalize_borders_in_value(&mut val);
          self.revisions.rewrite_props_json(&mut val);
          serde_json::from_value::<CharProps>(val)?
        }
        _ => CharProps::default(),
      };

      match chunk.insert {
        Out::Any(Any::String(s)) => {
          let clean: std::borrow::Cow<'_, str> = if s.contains(OBJ) {
            s.chars().filter(|&c| c != OBJ).collect::<String>().into()
          } else {
            s.as_ref().into()
          };
          if !clean.is_empty() {
            text.push_str(&clean);
            push_coalesced_run(&mut runs, clean.len(), &run_props);
          }
        }
        Out::Any(Any::Map(embed)) => {
          if let Some(Any::String(obj_id)) = embed.get("objId") {
            let current_ord = embed_ordinal;
            embed_ordinal += 1;
            let loc = MarkerLoc {
              story_id: story_id.to_string(),
              block_id: block_id.to_string(),
              embed_ordinal: current_ord,
            };
            if let Some(obj) = self.materialize_embed_object(obj_id.as_ref(), &loc)? {
              text.push(OBJ);
              objects.push(obj);
              push_coalesced_run(&mut runs, OBJ.len_utf8(), &run_props);
            }
          } else if matches!(embed.get("kind"), Some(Any::String(k)) if k.as_ref() == "break") {
            match embed.get("breakType") {
              Some(Any::String(bt)) if bt.as_ref() == "page" => {
                text.push(PAGE_BREAK);
                push_coalesced_run(&mut runs, PAGE_BREAK.len_utf8(), &run_props);
              }
              Some(Any::String(bt)) if bt.as_ref() == "column" => {
                text.push(COLUMN_BREAK);
                push_coalesced_run(&mut runs, COLUMN_BREAK.len_utf8(), &run_props);
              }
              _ => {}
            }
          }
        }
        _ => {}
      }
    }

    Ok(Paragraph {
      text,
      runs,
      props,
      mark,
      objects,
      section,
      rev: craft_wordmodel::para::next_rev(),
    })
  }

  fn materialize_table(
    &mut self,
    parent_story_id: &str,
    block_id: &str,
    depth: usize,
  ) -> Result<Option<Table>, TextDocMaterializeError> {
    if depth >= MAX_TABLE_DEPTH {
      return Err(TextDocMaterializeError::BoundsExceeded("table nesting depth"));
    }
    let Some(plan) = self
      .normalized_tables
      .remove(&(parent_story_id.to_string(), block_id.to_string()))
    else {
      return Err(TextDocMaterializeError::InvalidStructure(
        "missing normalized table plan",
      ));
    };
    if plan.grid.is_empty() || plan.rows.is_empty() {
      return Ok(None);
    }

    let mut rows = Vec::with_capacity(plan.rows.len());
    for row_plan in plan.rows {
      let mut cells = Vec::with_capacity(row_plan.cells.len());
      for mut cell_plan in row_plan.cells {
        let mut blocks = if cell_plan.primary_story_id.is_empty() {
          vec![para_block(Paragraph::new())]
        } else {
          self.materialize_story(&cell_plan.primary_story_id, depth + 1)?
        };
        for merged_story_id in cell_plan.merged_story_ids {
          let extra = self.materialize_story(&merged_story_id, depth + 1)?;
          blocks.extend(extra);
        }
        ensure_story_trailing_paragraph(&mut blocks);
        if let Some(pic) = &cell_plan.props.picture
          && !pic.media.is_empty()
        {
          self.ensure_named_media(&pic.media);
        }
        cell_plan.props.span = cell_plan.props.span.clamp(1, MAX_COLS as u32);
        cells.push(Cell {
          props: cell_plan.props,
          blocks,
          controls: cell_plan.controls,
        });
      }
      rows.push(Row {
        props: row_plan.props,
        cells,
        controls: row_plan.controls,
      });
    }

    Ok(Some(Table {
      props: plan.props,
      grid: plan.grid,
      rows,
      controls: plan.controls,
    }))
  }

  fn materialize_embed_object(
    &mut self,
    obj_id: &str,
    loc: &MarkerLoc,
  ) -> Result<Option<InlineObject>, TextDocMaterializeError> {
    let Some(obj_map) = self.raw_objects.get(obj_id) else {
      return Err(TextDocMaterializeError::InvalidStructure("missing referenced object"));
    };
    let obj_type = obj_map
      .get("type")
      .and_then(Value::as_str)
      .ok_or(TextDocMaterializeError::InvalidStructure("object missing type"))?;

    if classify_paired_marker(obj_type).is_some() {
      let Some(decision) = self.marker_decisions.get(loc) else {
        return Ok(None);
      };
      if !decision.keep {
        return Ok(None);
      }
      let decision = decision.clone();
      return self
        .materialize_inline_object_inner(obj_map, Some(&decision), 0)
        .map(Some);
    }

    self.materialize_inline_object_inner(obj_map, None, 0).map(Some)
  }

  fn materialize_inline_object_inner(
    &mut self,
    obj_map: &Map<String, Value>,
    decision: Option<&MarkerDecision>,
    group_depth: usize,
  ) -> Result<InlineObject, TextDocMaterializeError> {
    if group_depth > MAX_GROUP_NESTING_DEPTH {
      return Err(TextDocMaterializeError::BoundsExceeded("group nesting depth"));
    }
    let obj_type = obj_map
      .get("type")
      .and_then(Value::as_str)
      .ok_or(TextDocMaterializeError::InvalidStructure("object missing type"))?;

    match obj_type {
      "image" => {
        let w = get_f32(obj_map, "w", 72.0);
        let h = get_f32(obj_map, "h", 72.0);
        let alt = obj_map
          .get("alt")
          .and_then(Value::as_str)
          .unwrap_or_default()
          .to_string();
        let float = match obj_map.get("float") {
          Some(v) if !v.is_null() => serde_json::from_value::<Float>(v.clone())?,
          _ => Float::default(),
        };
        let crop = match obj_map.get("crop") {
          Some(v) if !v.is_null() => serde_json::from_value::<[f32; 4]>(v.clone())?,
          _ => [0.0; 4],
        };
        let fx = match obj_map.get("fx") {
          Some(v) if !v.is_null() => serde_json::from_value(v.clone())?,
          _ => Default::default(),
        };
        let ole = obj_map
          .get("oleRef")
          .and_then(Value::as_str)
          .and_then(|ole_ref| self.pkg_index.ole.get(ole_ref).cloned());
        let media = self.resolve_image_media_key(obj_map);
        Ok(InlineObject::Image {
          media,
          w,
          h,
          alt,
          float,
          crop,
          fx,
          ole,
        })
      }
      "graphic" => {
        let w = get_f32(obj_map, "w", 120.0);
        let h = get_f32(obj_map, "h", 90.0);
        let alt = obj_map
          .get("alt")
          .and_then(Value::as_str)
          .unwrap_or_default()
          .to_string();
        let float = match obj_map.get("float") {
          Some(v) if !v.is_null() => serde_json::from_value::<Float>(v.clone())?,
          _ => Float::default(),
        };
        let graphic_kind = match obj_map.get("graphicKind") {
          Some(v) if !v.is_null() => serde_json::from_value::<GraphicKind>(v.clone())?,
          _ => GraphicKind::Chart,
        };
        let opaque_ref = obj_map.get("opaqueRef").and_then(Value::as_str);
        let graphic = if let Some(key) = opaque_ref
          && let Some(found) = self.pkg_index.graphics.get(key)
        {
          for item in &found.items {
            if let GraphicItem::Image { media, .. } = item
              && !media.is_empty()
            {
              self.ensure_named_media(media);
            }
          }
          found.clone()
        } else {
          if opaque_ref.is_some() && self.pkg_doc.is_some() {
            warn!(
              "text_doc::materialize: graphic opaqueRef not found in active package; falling back to empty graphic"
            );
          }
          Arc::new(Graphic {
            kind: graphic_kind,
            w,
            h,
            ..Default::default()
          })
        };
        Ok(InlineObject::Graphic {
          w,
          h,
          alt,
          float,
          graphic,
        })
      }
      "shape" => {
        let kind = match obj_map.get("kind") {
          Some(v) if !v.is_null() => serde_json::from_value::<ShapeKind>(v.clone())?,
          _ => ShapeKind::Rectangle,
        };
        let w = get_f32(obj_map, "w", 100.0);
        let h = get_f32(obj_map, "h", 60.0);
        let fill = match obj_map.get("fill") {
          Some(v) if !v.is_null() => serde_json::from_value(v.clone())?,
          _ => None,
        };
        let stroke = match obj_map.get("stroke") {
          Some(v) if !v.is_null() => serde_json::from_value::<Option<Rgb>>(v.clone())?,
          _ => None,
        };
        let stroke_width = get_f32(obj_map, "strokeWidth", 0.0);
        let float = match obj_map.get("float") {
          Some(v) if !v.is_null() => serde_json::from_value::<Float>(v.clone())?,
          _ => Float::default(),
        };
        let story = obj_map
          .get("storyId")
          .and_then(Value::as_str)
          .and_then(|sid| self.story_to_part_id.get(sid).copied());
        let freeform = match obj_map.get("freeform") {
          Some(v) if !v.is_null() => Some(serde_json::from_value(v.clone())?),
          _ => None,
        };
        let effects = match obj_map.get("effects") {
          Some(v) if !v.is_null() => serde_json::from_value(v.clone())?,
          _ => Default::default(),
        };
        let extra = match obj_map.get("extra") {
          Some(v) if !v.is_null() => serde_json::from_value(v.clone())?,
          _ => Default::default(),
        };
        Ok(InlineObject::Shape {
          kind,
          w,
          h,
          fill,
          stroke,
          stroke_width,
          float,
          story,
          freeform,
          effects,
          extra,
        })
      }
      "group" => {
        let w = get_f32(obj_map, "w", 100.0);
        let h = get_f32(obj_map, "h", 100.0);
        let float = match obj_map.get("float") {
          Some(v) if !v.is_null() => serde_json::from_value::<Float>(v.clone())?,
          _ => Float::default(),
        };
        let ch_w = get_f32(obj_map, "chW", w);
        let ch_h = get_f32(obj_map, "chH", h);
        let canvas = match obj_map.get("canvas") {
          Some(v) if !v.is_null() => Some(serde_json::from_value::<CanvasStyle>(v.clone())?),
          _ => None,
        };
        let raw_children = obj_map
          .get("children")
          .and_then(Value::as_array)
          .map(Vec::as_slice)
          .unwrap_or(&[]);
        if raw_children.len() > MAX_GROUP_CHILDREN {
          return Err(TextDocMaterializeError::BoundsExceeded("group children exceed limit"));
        }
        let mut children = Vec::with_capacity(raw_children.len());
        for child_val in raw_children {
          let Some(child_obj) = child_val.as_object() else {
            continue;
          };
          let x = get_f32(child_obj, "x", 0.0);
          let y = get_f32(child_obj, "y", 0.0);
          let link = child_obj.get("link").and_then(Value::as_str).map(str::to_string);
          let Some(inner_map) = child_obj.get("obj").and_then(Value::as_object) else {
            continue;
          };
          let obj = self.materialize_inline_object_inner(inner_map, None, group_depth + 1)?;
          children.push(GroupChild { x, y, obj, link });
        }
        Ok(InlineObject::Group {
          w,
          h,
          float,
          ch_w,
          ch_h,
          children,
          canvas,
        })
      }
      "equation" => {
        const MAX_EQUATION_LATEX_BYTES: usize = 8192;
        let mut linear = obj_map
          .get("linear")
          .and_then(Value::as_str)
          .unwrap_or_default()
          .to_string();
        let latex = obj_map
          .get("latex")
          .and_then(Value::as_str)
          .map(str::trim)
          .filter(|s| !s.is_empty());
        let display = obj_map.get("display").and_then(Value::as_bool).unwrap_or(false);
        let mut math: craft_wordmodel::math::Math = match obj_map.get("math") {
          Some(v) if !v.is_null() => serde_json::from_value(v.clone())?,
          _ => Default::default(),
        };
        if math.is_empty()
          && let Some(src) = latex
          && src.len() <= MAX_EQUATION_LATEX_BYTES
        {
          let nodes = craft_wordmodel::math_latex::parse_latex(src);
          if !nodes.is_empty() {
            let canonical_linear = craft_wordmodel::math::to_linear(&nodes);
            if !canonical_linear.is_empty() {
              linear = canonical_linear;
            }
            math = craft_wordmodel::math::Math {
              nodes,
              ..Default::default()
            };
          }
        }
        Ok(InlineObject::Equation { linear, display, math })
      }
      "field" => {
        let instr = obj_map
          .get("instr")
          .and_then(Value::as_str)
          .unwrap_or_default()
          .to_string();
        let result = obj_map
          .get("result")
          .and_then(Value::as_str)
          .unwrap_or_default()
          .to_string();
        let locked = obj_map.get("locked").and_then(Value::as_bool).unwrap_or(false);
        let dirty = obj_map.get("dirty").and_then(Value::as_bool).unwrap_or(false);
        let code = obj_map.get("code").and_then(Value::as_bool).unwrap_or(false);
        let form = obj_map
          .get("form")
          .and_then(Value::as_str)
          .unwrap_or_default()
          .to_string();
        Ok(InlineObject::Field {
          instr,
          result,
          locked,
          dirty,
          code,
          form,
        })
      }
      "fieldStart" => {
        let instr = obj_map
          .get("instr")
          .and_then(Value::as_str)
          .unwrap_or_default()
          .to_string();
        let locked = obj_map.get("locked").and_then(Value::as_bool).unwrap_or(false);
        let dirty = obj_map.get("dirty").and_then(Value::as_bool).unwrap_or(false);
        Ok(InlineObject::FieldStart { instr, locked, dirty })
      }
      "fieldEnd" => Ok(InlineObject::FieldEnd),
      "controlStart" => {
        let mut control_val = obj_map
          .get("control")
          .cloned()
          .ok_or(TextDocMaterializeError::InvalidStructure(
            "controlStart missing control",
          ))?;
        normalize_borders_in_value(&mut control_val);
        if let Some(run_props) = control_val.as_object_mut().and_then(|c| c.get_mut("runProps")) {
          self.revisions.rewrite_props_json(run_props);
        }
        let control = serde_json::from_value(control_val)?;
        Ok(InlineObject::ControlStart {
          control: Box::new(control),
        })
      }
      "controlEnd" => Ok(InlineObject::ControlEnd),
      "noteRef" => {
        let kind = match obj_map.get("noteKind").and_then(Value::as_str) {
          Some("endnote") => NoteKind::Endnote,
          _ => NoteKind::Footnote,
        };
        let story_id = obj_map
          .get("storyId")
          .and_then(Value::as_str)
          .ok_or(TextDocMaterializeError::InvalidStructure("noteRef missing storyId"))?;
        let id = self
          .story_to_part_id
          .get(story_id)
          .copied()
          .ok_or(TextDocMaterializeError::InvalidStructure(
            "noteRef references missing story",
          ))?;
        let custom = obj_map
          .get("custom")
          .and_then(Value::as_str)
          .unwrap_or_default()
          .to_string();
        Ok(InlineObject::NoteRef { kind, id, custom })
      }
      "bookmarkStart" => {
        let name = decision
          .and_then(|d| d.aligned_name.clone())
          .or_else(|| obj_map.get("name").and_then(Value::as_str).map(str::to_string))
          .unwrap_or_default();
        Ok(InlineObject::BookmarkStart { name })
      }
      "bookmarkEnd" => {
        let name = decision
          .and_then(|d| d.aligned_name.clone())
          .or_else(|| obj_map.get("name").and_then(Value::as_str).map(str::to_string))
          .unwrap_or_default();
        Ok(InlineObject::BookmarkEnd { name })
      }
      "commentStart" => {
        let id = decision
          .and_then(|d| d.aligned_id)
          .or_else(|| self.resolve_comment_id(obj_map))
          .unwrap_or(0);
        Ok(InlineObject::CommentStart { id })
      }
      "commentEnd" => {
        let id = decision
          .and_then(|d| d.aligned_id)
          .or_else(|| self.resolve_comment_id(obj_map))
          .unwrap_or(0);
        Ok(InlineObject::CommentEnd { id })
      }
      "permStart" => {
        let id = decision
          .and_then(|d| d.aligned_id)
          .or_else(|| {
            obj_map
              .get("permId")
              .and_then(Value::as_u64)
              .and_then(|v| u32::try_from(v).ok())
          })
          .unwrap_or(0);
        let group = obj_map
          .get("group")
          .and_then(Value::as_str)
          .unwrap_or_default()
          .to_string();
        let editor = obj_map
          .get("editor")
          .and_then(Value::as_str)
          .unwrap_or_default()
          .to_string();
        Ok(InlineObject::PermStart { id, group, editor })
      }
      "permEnd" => {
        let id = decision
          .and_then(|d| d.aligned_id)
          .or_else(|| {
            obj_map
              .get("permId")
              .and_then(Value::as_u64)
              .and_then(|v| u32::try_from(v).ok())
          })
          .unwrap_or(0);
        Ok(InlineObject::PermEnd { id })
      }
      "ruby" => {
        let base = obj_map
          .get("base")
          .and_then(Value::as_str)
          .unwrap_or_default()
          .to_string();
        let ruby = obj_map
          .get("ruby")
          .and_then(Value::as_str)
          .unwrap_or_default()
          .to_string();
        let align = match obj_map.get("align") {
          Some(v) if !v.is_null() => serde_json::from_value::<RubyAlign>(v.clone())?,
          _ => RubyAlign::Center,
        };
        let size = get_f32(obj_map, "size", 6.0);
        let raise = get_f32(obj_map, "raise", 10.0);
        let base_size = get_f32(obj_map, "baseSize", 0.0);
        let lang = obj_map
          .get("lang")
          .and_then(Value::as_str)
          .unwrap_or_default()
          .to_string();
        let props = match obj_map.get("props") {
          Some(v) if !v.is_null() => {
            let mut p_val = v.clone();
            normalize_borders_in_value(&mut p_val);
            self.revisions.rewrite_props_json(&mut p_val);
            Box::new(serde_json::from_value::<CharProps>(p_val)?)
          }
          _ => Box::new(CharProps::default()),
        };
        Ok(InlineObject::Ruby {
          base,
          ruby,
          align,
          size,
          raise,
          base_size,
          lang,
          props,
        })
      }
      "positionalTab" => {
        let align = match obj_map.get("align") {
          Some(v) if !v.is_null() => serde_json::from_value::<PTabAlign>(v.clone())?,
          _ => PTabAlign::Left,
        };
        let relative_to = match obj_map.get("relativeTo") {
          Some(v) if !v.is_null() => serde_json::from_value::<PTabBase>(v.clone())?,
          _ => PTabBase::Margin,
        };
        let leader = match obj_map.get("leader") {
          Some(v) if !v.is_null() => serde_json::from_value::<TabLeader>(v.clone())?,
          _ => TabLeader::None,
        };
        Ok(InlineObject::PositionalTab {
          align,
          relative_to,
          leader,
        })
      }
      "opaque" => {
        let format = obj_map
          .get("format")
          .and_then(Value::as_str)
          .unwrap_or_default()
          .to_string();
        let xml = obj_map
          .get("xml")
          .and_then(Value::as_str)
          .unwrap_or_default()
          .to_string();
        let text = obj_map
          .get("text")
          .and_then(Value::as_str)
          .unwrap_or_default()
          .to_string();
        Ok(InlineObject::Opaque { format, xml, text })
      }
      _ => Err(TextDocMaterializeError::InvalidStructure(
        "unsupported inline object type",
      )),
    }
  }

  fn resolve_comment_id(&mut self, obj_map: &Map<String, Value>) -> Option<u32> {
    let durable_id = obj_map
      .get("textDocDurableId")
      .and_then(Value::as_str)
      .map(str::trim)
      .filter(|s| !s.is_empty());
    let explicit_id = obj_map
      .get("commentId")
      .and_then(Value::as_u64)
      .and_then(|v| u32::try_from(v).ok());

    if let Some(durable) = durable_id {
      if let Some(overlay) = self.comments_overlay.as_deref_mut()
        && let Some(resolved) = overlay.resolve_durable_id(durable)
      {
        return resolved;
      }
      if let Some(&pkg_id) = self.pkg_index.comment_durable_to_id.get(durable) {
        return Some(pkg_id);
      }
      if let Some(cid) = explicit_id.filter(|&id| id > 0) {
        return Some(cid);
      }
      if let Some(&allocated) = self.fallback_durable_to_id.get(durable) {
        return Some(allocated);
      }
      let allocated = self.next_durable_comment_id.max(1);
      self.next_durable_comment_id = allocated.saturating_add(1).max(1);
      self.fallback_durable_to_id.insert(durable.to_string(), allocated);
      return Some(allocated);
    }

    explicit_id
  }

  fn resolve_image_media_key(&mut self, obj_map: &Map<String, Value>) -> String {
    let pkg_media_key = obj_map
      .get("packageMediaKey")
      .and_then(Value::as_str)
      .map(str::trim)
      .filter(|s| !s.is_empty());
    let blob_key = obj_map
      .get("blobKey")
      .and_then(Value::as_str)
      .map(str::trim)
      .filter(|s| !s.is_empty());

    if let Some(pk) = pkg_media_key
      && let Some(pkg) = self.pkg_doc
      && let Some(bytes) = pkg.media.get(pk)
    {
      self.media.entry(pk.to_string()).or_insert_with(|| bytes.clone());
      self.attach_svg_for_raster(pk);
      return pk.to_string();
    }

    if let Some(bk) = blob_key
      && let Some(bytes) = self.workspace_media.get(bk)
    {
      let key = pkg_media_key.map_or_else(|| sanitize_blob_media_key(bk), str::to_string);
      self.media.entry(key.clone()).or_insert_with(|| bytes.clone());
      self.attach_svg_for_raster_with_lookup(&key, bk);
      return key;
    }

    pkg_media_key.or(blob_key).map(str::to_string).unwrap_or_default()
  }

  fn ensure_named_media(&mut self, media_key: &str) {
    if let Some(pkg) = self.pkg_doc
      && let Some(bytes) = pkg.media.get(media_key)
    {
      self.media.entry(media_key.to_string()).or_insert_with(|| bytes.clone());
      self.attach_svg_for_raster(media_key);
      return;
    }
    if let Some(bytes) = self.workspace_media.get(media_key) {
      self.media.entry(media_key.to_string()).or_insert_with(|| bytes.clone());
      self.attach_svg_for_raster(media_key);
    }
  }

  fn attach_svg_for_raster(&mut self, raster_key: &str) {
    self.attach_svg_for_raster_with_lookup(raster_key, raster_key);
  }

  fn attach_svg_for_raster_with_lookup(&mut self, raster_key: &str, lookup_key: &str) {
    let svg_blob = self
      .svg_pointers
      .workspace_svg_by_raster
      .get(raster_key)
      .or_else(|| self.svg_pointers.workspace_svg_by_raster.get(lookup_key));
    if let Some(svg_blob_key) = svg_blob
      && let Some(svg_bytes) = self.workspace_media.get(svg_blob_key)
    {
      match crate::svg_sanitizer::sanitize_svg(svg_bytes.as_slice()) {
        Ok(sanitized) => {
          let svg_media_key = sanitize_svg_media_key(svg_blob_key);
          self
            .media
            .entry(svg_media_key.clone())
            .or_insert_with(|| Arc::new(sanitized.bytes));
          self.svg_images.insert(raster_key.to_string(), svg_media_key);
        }
        Err(_) => {
          warn!(
            svg_blob_key,
            "text_doc::materialize: skipped unsafe workspace SVG blob; preserving raster fallback only"
          );
        }
      }
      return;
    }

    let pkg_svg = self
      .svg_pointers
      .package_svg_by_raster
      .get(raster_key)
      .or_else(|| self.svg_pointers.package_svg_by_raster.get(lookup_key));
    if let Some(svg_media_key) = pkg_svg
      && let Some(pkg) = self.pkg_doc
      && let Some(svg_bytes) = pkg.media.get(svg_media_key)
    {
      self
        .media
        .entry(svg_media_key.clone())
        .or_insert_with(|| svg_bytes.clone());
      self.svg_images.insert(raster_key.to_string(), svg_media_key.clone());
    }
  }
}

enum BlockKindTag {
  Para,
  Table,
}

fn block_kind<T: ReadTxn>(block_map: &yrs::MapRef, txn: &T) -> Result<BlockKindTag, TextDocMaterializeError> {
  match block_map.get(txn, "kind") {
    Some(Out::Any(Any::String(k))) if k.as_ref() == "para" => Ok(BlockKindTag::Para),
    Some(Out::Any(Any::String(k))) if k.as_ref() == "table" => Ok(BlockKindTag::Table),
    _ => Err(TextDocMaterializeError::InvalidStructure("invalid block kind")),
  }
}

fn classify_paired_marker(obj_type: &str) -> Option<(MarkerPairKind, MarkerEnd)> {
  match obj_type {
    "commentStart" => Some((MarkerPairKind::Comment, MarkerEnd::Start)),
    "commentEnd" => Some((MarkerPairKind::Comment, MarkerEnd::End)),
    "bookmarkStart" => Some((MarkerPairKind::Bookmark, MarkerEnd::Start)),
    "bookmarkEnd" => Some((MarkerPairKind::Bookmark, MarkerEnd::End)),
    "permStart" => Some((MarkerPairKind::Perm, MarkerEnd::Start)),
    "permEnd" => Some((MarkerPairKind::Perm, MarkerEnd::End)),
    "fieldStart" => Some((MarkerPairKind::Field, MarkerEnd::Start)),
    "fieldEnd" => Some((MarkerPairKind::Field, MarkerEnd::End)),
    "controlStart" => Some((MarkerPairKind::Control, MarkerEnd::Start)),
    "controlEnd" => Some((MarkerPairKind::Control, MarkerEnd::End)),
    _ => None,
  }
}

fn read_control_wrap(mut val: Value, revisions: &mut RevisionRegistry) -> Result<ControlWrap, TextDocMaterializeError> {
  normalize_borders_in_value(&mut val);
  if let Some(open_arr) = val
    .as_object_mut()
    .and_then(|o| o.get_mut("open"))
    .and_then(Value::as_array_mut)
  {
    for control in open_arr {
      if let Some(run_props) = control.as_object_mut().and_then(|c| c.get_mut("runProps")) {
        revisions.rewrite_props_json(run_props);
      }
    }
  }
  Ok(serde_json::from_value(val)?)
}

fn push_coalesced_run(runs: &mut Vec<Run>, len: usize, props: &CharProps) {
  if len == 0 {
    return;
  }
  match runs.last_mut() {
    Some(last) if last.props == *props => last.len += len,
    _ => runs.push(Run {
      len,
      props: props.clone(),
    }),
  }
}

fn ensure_story_trailing_paragraph(blocks: &mut Blocks) {
  if !blocks.iter().any(|b| matches!(**b, Block::Para(_)))
    || matches!(blocks.last().map(|b| &**b), Some(Block::Table(_)))
  {
    blocks.push(para_block(Paragraph::new()));
  }
}

fn get_f32(map: &Map<String, Value>, key: &str, default: f32) -> f32 {
  map
    .get(key)
    .and_then(Value::as_f64)
    .map(|v| v as f32)
    .filter(|v| v.is_finite())
    .unwrap_or(default)
}

fn sanitize_blob_media_key(blob_key: &str) -> String {
  let clean: String = blob_key
    .chars()
    .map(|c| {
      if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
        c
      } else {
        '_'
      }
    })
    .take(72)
    .collect();
  if clean.is_empty() {
    "blob_image".to_string()
  } else {
    clean
  }
}

fn sanitize_svg_media_key(svg_blob_key: &str) -> String {
  let base = sanitize_blob_media_key(svg_blob_key);
  if base.to_ascii_lowercase().ends_with(".svg") {
    base
  } else {
    format!("{base}.svg")
  }
}

/// Normalize TS `"insideV"` border field spelling to `craft_wordmodel`'s `"inside_v"`
/// across nested `Borders` payloads.
fn normalize_borders_in_value(val: &mut Value) {
  match val {
    Value::Array(items) => {
      for item in items {
        normalize_borders_in_value(item);
      }
    }
    Value::Object(map) => {
      if let Some(inside_v) = map.remove("insideV")
        && !map.contains_key("inside_v")
      {
        map.insert("inside_v".to_string(), inside_v);
      }
      for v in map.values_mut() {
        normalize_borders_in_value(v);
      }
    }
    _ => {}
  }
}

fn compute_initial_next_comment_id(
  pkg_doc: Option<&Document>,
  raw_objects: &HashMap<String, Map<String, Value>>,
) -> u32 {
  let pkg_max = pkg_doc.and_then(|d| d.comments.keys().copied().max()).unwrap_or(0);
  let obj_max = raw_objects
    .values()
    .filter(|obj| {
      matches!(
        obj.get("type").and_then(Value::as_str),
        Some("commentStart" | "commentEnd")
      )
    })
    .filter_map(|obj| obj.get("commentId").and_then(Value::as_u64))
    .filter_map(|v| u32::try_from(v).ok())
    .max()
    .unwrap_or(0);
  pkg_max.max(obj_max).saturating_add(1).max(1)
}

/// Normalize TS compatibility keys (`outlineLvl` -> `outlineLevel`,
/// `adjustRightInd` -> `adjustRightIndent`, and `ParaProps.num` object -> `numbering`)
/// without altering `NumRef::num` scalar IDs.
fn normalize_para_compat_in_value(val: &mut Value) {
  match val {
    Value::Array(items) => {
      for item in items {
        normalize_para_compat_in_value(item);
      }
    }
    Value::Object(map) => {
      if let Some(v) = map.remove("outlineLvl")
        && !map.contains_key("outlineLevel")
      {
        map.insert("outlineLevel".to_string(), v);
      }
      if let Some(v) = map.remove("adjustRightInd")
        && !map.contains_key("adjustRightIndent")
      {
        map.insert("adjustRightIndent".to_string(), v);
      }
      if map.get("num").is_some_and(Value::is_object)
        && !map.contains_key("numbering")
        && let Some(v) = map.remove("num")
      {
        map.insert("numbering".to_string(), v);
      } else if map.get("num").is_some_and(Value::is_null) {
        map.remove("num");
      }
      for v in map.values_mut() {
        normalize_para_compat_in_value(v);
      }
    }
    _ => {}
  }
}

#[cfg(test)]
mod tests {
  use std::path::PathBuf;

  use super::*;
  use crate::text_doc::yjs_seed::seed_text_doc_yjs;
  use craft_wordmodel::control::{ContentControl, ControlKind, ControlLock};
  use craft_wordmodel::numbering::{AbstractNum, Level, Num};
  use craft_wordmodel::props::{CharProps, NumChange, PropChange, Rgb, TextColor};
  use craft_wordmodel::section::HeaderSet;
  use craft_wordmodel::styles::{Style, StyleKind};
  use craft_wordmodel::{BuildingBlock, Comment, Revision, RevisionKind};
  use yrs::{MapPrelim, TextPrelim};

  fn complex_docx_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../build/fixtures/office/complex-multipage-fidelity.docx")
  }

  fn build_full_feature_package() -> Vec<u8> {
    let mut doc = Document::new();
    doc.core.title = "Original Package Title".to_string();
    doc.core.creator = "Jane Author".to_string();
    doc.core.last_modified_by = "Bob Editor".to_string();

    // Theme + settings + protection hash/salt + privacy flags
    doc.settings.major_font = "Source Serif 4".to_string();
    doc.settings.minor_font = "Source Sans 3".to_string();
    doc.settings.track_changes = true;
    doc.settings.protection = Some("trackedChanges".to_string());
    doc.settings.protect_formatting = true;
    doc.settings.protect_hash = vec![
      ("w:algorithmName".to_string(), "SHA-512".to_string()),
      ("w:hashValue".to_string(), "dGVzdGhhc2g=".to_string()),
      ("w:saltValue".to_string(), "dGVzdHNhbHQ=".to_string()),
      ("w:spinCount".to_string(), "100000".to_string()),
    ];

    // Numbering with restart_after_section_break
    let mut abs = AbstractNum {
      id: 1,
      name: Some("List".into()),
      nsid: Some("12345678".into()),
      multi_level_type: Some("multilevel".into()),
      restart_after_section_break: true,
      ..Default::default()
    };
    abs.levels.push(Level::default());
    doc.numbering = Arc::new(Numbering {
      abstracts: vec![abs],
      nums: vec![Num {
        id: 1,
        abstract_id: 1,
        start_overrides: vec![(0, 1)],
        level_overrides: Vec::new(),
      }],
    });

    // Latent styles + custom style
    let mut styles = StyleSheet::builtin();
    styles.latent_styles = Some(
      r#"<w:latentStyles w:defLockedState="0" w:defUIPriority="99"><w:lsdException w:name="Normal" w:uiPriority="0"/></w:latentStyles>"#
        .to_string(),
    );
    styles.upsert(Style {
      id: "AccentQuote".into(),
      name: "Accent Quote".into(),
      kind: StyleKind::Paragraph,
      based_on: Some("Normal".into()),
      para: ParaProps {
        space_after: Some(12.0),
        ..Default::default()
      },
      ..Default::default()
    });
    doc.styles = Arc::new(styles);

    // Glossary building block
    doc.glossary = vec![BuildingBlock {
      name: "Disclaimer".into(),
      gallery: craft_wordmodel::QUICK_PARTS_GALLERY.into(),
      category: "Legal".into(),
      blocks: vec![para_block(Paragraph::with_text(
        "Standard disclaimer.",
        CharProps::default(),
      ))],
      ..Default::default()
    }];

    // Unmodeled part + passive embedded font table + passive .odttf + VBA
    doc.passthrough.insert(
      "word/fontTable.xml".into(),
      Arc::new(
        br#"<w:fonts xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:font w:name="Source Sans 3"><w:embedRegular xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" r:id="rId1"/></w:font></w:fonts>"#
          .to_vec(),
      ),
    );
    doc.passthrough.insert(
      "word/fonts/font1.odttf".into(),
      Arc::new(b"PASSIVE_ODTTF_PLACEHOLDER".to_vec()),
    );
    doc.passthrough.insert(
      "wordcraft:embedded.parts".into(),
      Arc::new(
        b"P\tword/fontTable.xml\tapplication/vnd.openxmlformats-officedocument.wordprocessingml.fontTable+xml\nP\tword/fonts/font1.odttf\tapplication/vnd.openxmlformats-officedocument.obfuscatedFont\nR\tword/fontTable.xml\trId1\thttp://schemas.openxmlformats.org/officeDocument/2006/relationships/fontRegular\tword/fonts/font1.odttf\tI\n"
          .to_vec(),
      ),
    );
    doc
      .passthrough
      .insert("word/vbaProject.bin".into(), Arc::new(b"VBA_OPAQUE_BIN".to_vec()));

    // Revisions
    doc.revisions = vec![
      Revision::new(RevisionKind::Insert, "Alice", "2026-12-30T10:00:00Z"),
      Revision::new(RevisionKind::Delete, "Bob", "2026-12-30T10:05:00Z"),
      Revision::new(RevisionKind::Format, "Carol", "2026-12-30T10:06:00Z"),
    ];

    // Comments + header + footer + footnote
    doc.parts.insert(
      1,
      Part {
        kind: PartKind::Header,
        blocks: vec![para_block(Paragraph::with_text("Header Text", CharProps::default()))],
        body: TextBody::default(),
      },
    );
    doc.parts.insert(
      2,
      Part {
        kind: PartKind::Footer,
        blocks: vec![para_block(Paragraph::with_text("Footer Text", CharProps::default()))],
        body: TextBody::default(),
      },
    );
    doc.parts.insert(
      3,
      Part {
        kind: PartKind::Footnote,
        blocks: vec![para_block(Paragraph::with_text("Footnote Text", CharProps::default()))],
        body: TextBody::default(),
      },
    );
    doc.parts.insert(
      4,
      Part {
        kind: PartKind::Comment,
        blocks: vec![para_block(Paragraph::with_text(
          "Original comment.",
          CharProps::default(),
        ))],
        body: TextBody::default(),
      },
    );
    doc.comments.insert(
      1,
      Comment {
        author: "Reviewer".into(),
        initials: "RV".into(),
        date: "2026-12-30T09:00:00Z".into(),
        parent: None,
        resolved: false,
        part: 4,
        durable_id: Some("11223344".into()),
        date_utc: Some("2026-12-30T09:00:00Z".into()),
      },
    );

    doc.last_section = SectionProps {
      headers: HeaderSet {
        default: Some(1),
        first: None,
        even: None,
      },
      footers: HeaderSet {
        default: Some(2),
        first: None,
        even: None,
      },
      ..Default::default()
    };

    // Paragraph with all 5 paired marker kinds, revisions, noteRef, and merged table
    let mut p = Paragraph::new();
    p.push_object(InlineObject::CommentStart { id: 1 }, &CharProps::default());
    p.push_object(
      InlineObject::BookmarkStart { name: "bm1".into() },
      &CharProps::default(),
    );
    p.push_object(
      InlineObject::PermStart {
        id: 7,
        group: "everyone".into(),
        editor: String::new(),
      },
      &CharProps::default(),
    );
    p.push_object(
      InlineObject::FieldStart {
        instr: "DATE".into(),
        locked: false,
        dirty: false,
      },
      &CharProps::default(),
    );
    p.push_object(
      InlineObject::ControlStart {
        control: Box::new(ContentControl {
          tag: "tag1".into(),
          title: "Title 1".into(),
          lock: ControlLock::Unlocked,
          kind: ControlKind::RichText,
          ..Default::default()
        }),
      },
      &CharProps::default(),
    );
    p.push_text(
      "Added ",
      &CharProps {
        ins: Some(0),
        color: Some(TextColor::Rgb(Rgb(0x11, 0x22, 0x33))),
        ..Default::default()
      },
    );
    p.push_text(
      "Removed",
      &CharProps {
        del: Some(1),
        fmt_change: PropChange::boxed(
          2,
          CharProps {
            bold: Some(false),
            ..Default::default()
          },
        ),
        ..Default::default()
      },
    );
    p.push_object(
      InlineObject::NoteRef {
        kind: NoteKind::Footnote,
        id: 3,
        custom: String::new(),
      },
      &CharProps::default(),
    );
    p.push_object(InlineObject::ControlEnd, &CharProps::default());
    p.push_object(InlineObject::FieldEnd, &CharProps::default());
    p.push_object(InlineObject::PermEnd { id: 7 }, &CharProps::default());
    p.push_object(InlineObject::BookmarkEnd { name: "bm1".into() }, &CharProps::default());
    p.push_object(InlineObject::CommentEnd { id: 1 }, &CharProps::default());
    p.props.num_change = Some(Box::new(NumChange {
      rev: 2,
      original: "1.".into(),
    }));
    p.mark.ins = Some(0);

    let mut tbl = Table {
      grid: vec![180.0, 180.0],
      rows: vec![
        Row {
          cells: vec![
            Cell {
              props: CellProps {
                span: 1,
                vmerge: VMerge::Restart,
                ..Default::default()
              },
              blocks: vec![para_block(Paragraph::with_text("A1", CharProps::default()))],
              ..Default::default()
            },
            Cell::with_text("B1"),
          ],
          ..Default::default()
        },
        Row {
          props: RowProps {
            del: Some(1),
            ..Default::default()
          },
          cells: vec![
            Cell {
              props: CellProps {
                span: 1,
                vmerge: VMerge::Continue,
                ..Default::default()
              },
              blocks: vec![para_block(Paragraph::new())],
              ..Default::default()
            },
            Cell::with_text("B2"),
          ],
          ..Default::default()
        },
      ],
      ..Default::default()
    };
    tbl.props.fmt_change = PropChange::boxed(
      2,
      TableProps {
        fixed: true,
        ..Default::default()
      },
    );

    doc.body = vec![
      para_block(p),
      Arc::new(Block::Table(tbl)),
      para_block(Paragraph::with_text("Trailing", CharProps::default())),
    ];

    craft_docx::write_as_with_options(&doc, Flavor::MacroDocument, WriteOptions::default())
      .expect("write full feature macro package")
  }

  #[test]
  fn roundtrip_complex_fidelity_and_full_feature_package_preserves_invariants() {
    // 1. Complex multi-page fidelity fixture roundtrip
    let complex_bytes = std::fs::read(complex_docx_path()).expect("read complex fixture");
    let complex_doc = craft_docx::read(&complex_bytes).expect("parse complex fixture");
    let complex_seed = seed_text_doc_yjs(&complex_doc).expect("seed complex");

    let mut opts = MaterializeTextDocOptions {
      doc_title: "Canonical SQL Title",
      package_flavor: TextDocPackageFlavor::Docx,
      active_package_bytes: Some(&complex_bytes),
      ..Default::default()
    };
    let out =
      materialize_text_doc_bytes(&complex_seed.initial_yjs_update, &mut opts).expect("materialize complex fixture");
    let reparsed = craft_docx::read_with_limits(
      &out.docx_bytes,
      None,
      MAX_PACKAGE_PART_BYTES,
      MAX_PACKAGE_TOTAL_BYTES,
      MAX_PACKAGE_XML_ELEMENTS,
    )
    .expect("reparse materialized complex docx");
    assert_eq!(reparsed.core.title, "Canonical SQL Title");
    assert!(!reparsed.body.is_empty());

    // 2. Full feature macro package: protection, latentStyles, glossary, VBA,
    //    embedded fonts, comments, revisions, numbering, paired markers, merged table
    let pkg_bytes = build_full_feature_package();
    let pkg_doc = craft_docx::read(&pkg_bytes).expect("read full feature package");
    let seeded = seed_text_doc_yjs(&pkg_doc).expect("seed full feature package");

    let mut docm_opts = MaterializeTextDocOptions {
      doc_title: "Updated Single-Truth Title",
      package_flavor: TextDocPackageFlavor::Docm,
      active_package_bytes: Some(&pkg_bytes),
      ..Default::default()
    };
    let docm_out = materialize_text_doc_bytes(&seeded.initial_yjs_update, &mut docm_opts).expect("materialize docm");
    assert!(docm_out.preserved_untouched_glossary);

    let re_docm = craft_docx::read(&docm_out.docx_bytes).expect("reparse docm");
    assert_eq!(re_docm.core.title, "Updated Single-Truth Title");
    assert_eq!(re_docm.settings.protection.as_deref(), Some("trackedChanges"));
    assert!(re_docm.settings.protect_formatting);
    assert_eq!(re_docm.settings.protect_hash.len(), 4);
    assert!(re_docm.styles.latent_styles.is_some());
    assert_eq!(re_docm.glossary.len(), 1);
    assert_eq!(re_docm.glossary[0].name, "Disclaimer");
    assert!(re_docm.passthrough.contains_key("word/vbaProject.bin"));
    assert!(re_docm.passthrough.contains_key("word/fonts/font1.odttf"));
    assert_eq!(re_docm.comments.len(), 1);
    assert_eq!(
      re_docm.comments.get(&1).and_then(|c| c.durable_id.as_deref()),
      Some("11223344")
    );
    assert!(re_docm.numbering.abstracts[0].restart_after_section_break);
    assert_eq!(re_docm.numbering.abstracts[0].nsid.as_deref(), Some("12345678"));
    assert!(!re_docm.revisions.is_empty());

    // Row deletion `w:trPr/w:del` and table `fmtChange` survived roundtrip
    let table = re_docm.body[1].as_table().expect("table");
    assert!(table.rows[1].props.del.is_some());
    assert_eq!(table.props.fmt_change.as_ref().map(|c| c.old.fixed), Some(true));
    assert_eq!(table.rows[0].cells[0].props.vmerge, VMerge::Restart);
    assert_eq!(table.rows[1].cells[0].props.vmerge, VMerge::Continue);

    // Stripping VBA when package_flavor is Docx
    let mut docx_opts = MaterializeTextDocOptions {
      doc_title: "Macro-Free Copy",
      package_flavor: TextDocPackageFlavor::Docx,
      active_package_bytes: Some(&pkg_bytes),
      ..Default::default()
    };
    let docx_out = materialize_text_doc_bytes(&seeded.initial_yjs_update, &mut docx_opts).expect("materialize docx");
    let re_docx = craft_docx::read(&docx_out.docx_bytes).expect("reparse docx");
    assert!(!re_docx.passthrough.contains_key("word/vbaProject.bin"));
  }

  #[test]
  fn privacy_flags_and_mail_merge_consent_are_enforced() {
    let mut doc = Document::new();
    doc.core.creator = "Private User".into();
    doc.core.last_modified_by = "Private Editor".into();
    doc.settings.remove_personal_info = true;
    doc.settings.remove_date_time = true;
    doc.revisions.push(Revision {
      kind: RevisionKind::Insert,
      author: "Secret Author".into(),
      date: "2026-12-30T12:00:00Z".into(),
      move_name: None,
      date_utc: Some("2026-12-30T12:00:00Z".into()),
    });
    doc.parts.insert(
      1,
      Part {
        kind: PartKind::Comment,
        blocks: vec![para_block(Paragraph::with_text("Note", CharProps::default()))],
        body: TextBody::default(),
      },
    );
    doc.comments.insert(
      1,
      Comment {
        author: "Secret Commenter".into(),
        initials: "SC".into(),
        date: "2026-12-30T12:00:00Z".into(),
        parent: None,
        resolved: false,
        part: 1,
        durable_id: Some("AABBCCDD".into()),
        date_utc: Some("2026-12-30T12:00:00Z".into()),
      },
    );
    let mut p = Paragraph::with_text(
      "Hi",
      CharProps {
        ins: Some(0),
        ..Default::default()
      },
    );
    p.push_object(InlineObject::CommentStart { id: 1 }, &CharProps::default());
    p.push_object(InlineObject::CommentEnd { id: 1 }, &CharProps::default());
    doc.body = vec![para_block(p)];

    let pkg_bytes = craft_docx::write(&doc).expect("write private doc");
    let pkg_doc = craft_docx::read(&pkg_bytes).expect("read private doc");
    let seeded = seed_text_doc_yjs(&pkg_doc).expect("seed");

    let mut opts = MaterializeTextDocOptions {
      doc_title: "Redacted Title",
      package_flavor: TextDocPackageFlavor::Docx,
      active_package_bytes: Some(&pkg_bytes),
      ..Default::default()
    };
    let out = materialize_text_doc_bytes(&seeded.initial_yjs_update, &mut opts).expect("materialize");
    let re = craft_docx::read(&out.docx_bytes).expect("reparse");
    assert_eq!(re.core.title, "Redacted Title");
    assert!(re.core.creator.is_empty());
    assert!(re.core.last_modified_by.is_empty());
    assert_eq!(re.revisions[0].author, "Author");
    assert!(re.revisions[0].date.is_empty());
    assert!(re.revisions[0].date_utc.is_none());
    assert_eq!(re.comments.get(&1).map(|c| c.author.as_str()), Some("Author"));
    assert_eq!(re.comments.get(&1).map(|c| c.date.as_str()), Some(""));

    // Broken/unusable mail-merge settings must fail with MailMerge unless consent is given.
    let mut mm_doc = Document::new();
    mm_doc.passthrough.insert(
      "wordcraft:settings.orig".into(),
      Arc::new(
        br#"<w:settings xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:mailMerge><w:dataSource r:id="rIdMissing"/></w:mailMerge></w:settings>"#
          .to_vec(),
      ),
    );
    mm_doc.passthrough.insert(
      "wordcraft:settings.mailMerge.rels".into(),
      Arc::new(br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"/>"#.to_vec()),
    );
    let mm_seed = seed_text_doc_yjs(&mm_doc).expect("seed mm");
    // Simulate package bytes carrying unusable mail merge by passing a valid docx and injecting
    // unusable mail-merge into the model via comments_overlay or direct write_as_with_options test.
    struct InjectBrokenMailMerge;
    impl TextDocCommentsOverlay for InjectBrokenMailMerge {
      fn apply(&mut self, doc: &mut Document) -> Result<(), TextDocMaterializeError> {
        doc.passthrough.insert(
          "wordcraft:settings.orig".into(),
          Arc::new(
            br#"<w:settings xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:mailMerge><w:dataSource r:id="rIdMissing"/></w:mailMerge></w:settings>"#
              .to_vec(),
          ),
        );
        doc.passthrough.insert(
          "wordcraft:settings.mailMerge.rels".into(),
          Arc::new(
            br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"/>"#.to_vec(),
          ),
        );
        Ok(())
      }
    }
    let mut hook = InjectBrokenMailMerge;
    let mut mm_opts = MaterializeTextDocOptions {
      doc_title: "Mail Merge",
      comments_overlay: Some(&mut hook),
      ..Default::default()
    };
    let err = materialize_text_doc_bytes(&mm_seed.initial_yjs_update, &mut mm_opts)
      .expect_err("unusable mail merge must fail without consent");
    assert!(matches!(err, TextDocMaterializeError::MailMerge(_)));

    let mut consent_hook = InjectBrokenMailMerge;
    let mut consent_opts = MaterializeTextDocOptions {
      doc_title: "Mail Merge",
      discard_unusable_mail_merge: true,
      comments_overlay: Some(&mut consent_hook),
      ..Default::default()
    };
    let ok = materialize_text_doc_bytes(&mm_seed.initial_yjs_update, &mut consent_opts)
      .expect("explicit consent drops unusable mail merge");
    assert!(!ok.docx_bytes.is_empty());
  }

  #[test]
  fn crdt_table_normalizer_and_pair_id_reconciliation_handle_concurrent_anomalies() {
    // Build a document with:
    // 1. Orphan CommentStart / BookmarkEnd / PermStart / FieldStart / ControlEnd markers
    // 2. A concurrent table with:
    //    - duplicate cell at (r0, c0) with content to merge
    //    - overlapping empty cell inside a merged [c0..c1] span
    //    - missing gap cell at (r1, c1)
    //    - orphan VMerge::Continue on row 0 and mismatched VMerge::Continue on row 1
    //    - cell story ending in a nested table (must gain trailing paragraph)
    let ydoc = Doc::with_options(Options {
      offset_kind: OffsetKind::Utf16,
      ..Default::default()
    });
    let root = ydoc.get_or_insert_map(TEXT_DOC_ROOT_KEY);
    {
      let mut txn = ydoc.transact_mut();
      root.insert(&mut txn, root_keys::SCHEMA_VERSION, Any::from(1.0_f64));
      let meta = root.insert(&mut txn, root_keys::META, MapPrelim::default());
      meta.insert(&mut txn, meta_keys::SVG_IMAGES, MapPrelim::default());
      root.insert(&mut txn, root_keys::REVISIONS, MapPrelim::default());

      let objects = root.insert(&mut txn, root_keys::OBJECTS, MapPrelim::default());
      for (id, val) in [
        (
          "bm-start-ok",
          serde_json::json!({ "type": "bookmarkStart", "pairId": "p-bm-ok", "name": "valid" }),
        ),
        (
          "bm-end-ok",
          serde_json::json!({ "type": "bookmarkEnd", "pairId": "p-bm-ok", "name": "renamed" }),
        ),
        (
          "bm-end-orphan",
          serde_json::json!({ "type": "bookmarkEnd", "pairId": "p-bm-missing", "name": "orphan" }),
        ),
        (
          "cm-start-orphan",
          serde_json::json!({ "type": "commentStart", "pairId": "p-cm-missing", "commentId": 99 }),
        ),
        (
          "pm-start-orphan",
          serde_json::json!({ "type": "permStart", "pairId": "p-pm-missing", "permId": 5 }),
        ),
        (
          "fld-start-orphan",
          serde_json::json!({ "type": "fieldStart", "pairId": "p-fld-missing", "instr": "PAGE" }),
        ),
        (
          "ctl-end-orphan",
          serde_json::json!({ "type": "controlEnd", "pairId": "p-ctl-missing" }),
        ),
      ] {
        let m = objects.insert(&mut txn, id, MapPrelim::default());
        for (k, v) in val.as_object().unwrap() {
          m.insert(
            &mut txn,
            k.as_str(),
            crate::text_doc::yjs_schema::json_to_yrs_any(v).unwrap(),
          );
        }
      }

      let stories = root.insert(&mut txn, root_keys::STORIES, MapPrelim::default());

      // Helper closure to create a simple paragraph story
      let mut make_para_story = |story_id: &str, kind: &str, text_val: &str| {
        let s = stories.insert(&mut txn, story_id, MapPrelim::default());
        s.insert(&mut txn, story_keys::KIND, Any::String(kind.into()));
        let blks = s.insert(&mut txn, story_keys::BLOCKS, MapPrelim::default());
        let p = blks.insert(&mut txn, "b0", MapPrelim::default());
        p.insert(&mut txn, "order", Any::String("a0".into()));
        p.insert(&mut txn, "kind", Any::String("para".into()));
        p.insert(&mut txn, "text", TextPrelim::new(text_val));
      };
      make_para_story("cell:r0c1", "cell", "DupContent");
      make_para_story("cell:r1c0", "cell", "Row1Col0");
      make_para_story("cell:nested-leaf", "cell", "Inner");

      // Cell r0c0 ends in a nested table (no trailing paragraph yet in Yjs)
      let cell_r0c0 = stories.insert(&mut txn, "cell:r0c0", MapPrelim::default());
      cell_r0c0.insert(&mut txn, story_keys::KIND, Any::String("cell".into()));
      let r0c0_blks = cell_r0c0.insert(&mut txn, story_keys::BLOCKS, MapPrelim::default());
      let nested_tbl = r0c0_blks.insert(&mut txn, "nt0", MapPrelim::default());
      nested_tbl.insert(&mut txn, "order", Any::String("a0".into()));
      nested_tbl.insert(&mut txn, "kind", Any::String("table".into()));
      let ngc = nested_tbl.insert(&mut txn, "gridCols", MapPrelim::default());
      ngc.insert(
        &mut txn,
        "nc0",
        crate::text_doc::yjs_schema::json_to_yrs_any(&serde_json::json!({ "order": "a0", "width": 100.0 })).unwrap(),
      );
      let nrs = nested_tbl.insert(&mut txn, "rows", MapPrelim::default());
      nrs.insert(
        &mut txn,
        "nr0",
        crate::text_doc::yjs_schema::json_to_yrs_any(&serde_json::json!({ "order": "a0" })).unwrap(),
      );
      let ncs = nested_tbl.insert(&mut txn, "cells", MapPrelim::default());
      ncs.insert(
        &mut txn,
        "nr0:nc0",
        crate::text_doc::yjs_schema::json_to_yrs_any(&serde_json::json!({
          "rowId": "nr0",
          "startColId": "nc0",
          "endColId": "nc0",
          "vmerge": "none",
          "storyId": "cell:nested-leaf"
        }))
        .unwrap(),
      );

      // Body story: paragraph with paired + orphan markers, followed by table (no trailing para!)
      let body = stories.insert(&mut txn, BODY_STORY_ID, MapPrelim::default());
      body.insert(&mut txn, story_keys::KIND, Any::String("body".into()));
      let body_blks = body.insert(&mut txn, story_keys::BLOCKS, MapPrelim::default());

      let p0 = body_blks.insert(&mut txn, "p0", MapPrelim::default());
      p0.insert(&mut txn, "order", Any::String("a0".into()));
      p0.insert(&mut txn, "kind", Any::String("para".into()));
      let yt = p0.insert(&mut txn, "text", TextPrelim::new(""));
      let mut idx = 0u32;
      for embed_id in [
        "cm-start-orphan",
        "bm-start-ok",
        "pm-start-orphan",
        "fld-start-orphan",
        "bm-end-orphan",
        "ctl-end-orphan",
        "bm-end-ok",
      ] {
        let embed = Any::Map(Arc::new(HashMap::from([(
          "objId".into(),
          Any::String(embed_id.into()),
        )])));
        yt.insert_embed(&mut txn, idx, embed);
        idx += 1;
        if embed_id == "bm-start-ok" {
          yt.insert(&mut txn, idx, "Body");
          idx += 4;
        }
      }

      let t0 = body_blks.insert(&mut txn, "t0", MapPrelim::default());
      t0.insert(&mut txn, "order", Any::String("a1".into()));
      t0.insert(&mut txn, "kind", Any::String("table".into()));
      let gc = t0.insert(&mut txn, "gridCols", MapPrelim::default());
      gc.insert(
        &mut txn,
        "c0",
        crate::text_doc::yjs_schema::json_to_yrs_any(&serde_json::json!({ "order": "a0", "width": 150.0 })).unwrap(),
      );
      gc.insert(
        &mut txn,
        "c1",
        crate::text_doc::yjs_schema::json_to_yrs_any(&serde_json::json!({ "order": "a1", "width": 150.0 })).unwrap(),
      );
      let rs = t0.insert(&mut txn, "rows", MapPrelim::default());
      rs.insert(
        &mut txn,
        "r0",
        crate::text_doc::yjs_schema::json_to_yrs_any(&serde_json::json!({ "order": "a0" })).unwrap(),
      );
      rs.insert(
        &mut txn,
        "r1",
        crate::text_doc::yjs_schema::json_to_yrs_any(&serde_json::json!({ "order": "a1" })).unwrap(),
      );
      let cs = t0.insert(&mut txn, "cells", MapPrelim::default());
      for (k, v) in [
        (
          "r0:c0",
          serde_json::json!({ "rowId": "r0", "startColId": "c0", "endColId": "c1", "vmerge": "continue", "storyId": "cell:r0c0" }),
        ),
        (
          "r0:c1",
          serde_json::json!({ "rowId": "r0", "startColId": "c1", "endColId": "c1", "vmerge": "none", "storyId": "cell:r0c1" }),
        ),
        (
          "r1:c0",
          serde_json::json!({ "rowId": "r1", "startColId": "c0", "endColId": "c0", "vmerge": "continue", "storyId": "cell:r1c0" }),
        ),
      ] {
        cs.insert(&mut txn, k, crate::text_doc::yjs_schema::json_to_yrs_any(&v).unwrap());
      }
    }

    let bytes = ydoc.transact().encode_state_as_update_v1(&yrs::StateVector::default());
    let mut opts = MaterializeTextDocOptions {
      doc_title: "Normalized CRDT",
      ..Default::default()
    };
    let out = materialize_text_doc_bytes(&bytes, &mut opts).expect("materialize normalized CRDT doc");

    // Verify paragraph kept only the valid bookmark pair with aligned name "valid"
    let p0 = out.document.body[0].as_para().expect("p0");
    assert_eq!(
      p0.objects,
      vec![
        InlineObject::BookmarkStart { name: "valid".into() },
        InlineObject::BookmarkEnd { name: "valid".into() },
      ]
    );
    // Body ends in a trailing paragraph after the table
    assert!(out.document.body.last().is_some_and(|b| b.as_para().is_some()));

    // Verify normalized table:
    let tbl = out.document.body[1].as_table().expect("tbl");
    assert_eq!(tbl.rows.len(), 2);
    // Row 0 clamped overlapping [c0..c1] to [c0..c0] span=1 before non-empty c1 ("DupContent")
    // and cleared invalid row-0 vmerge=continue.
    assert_eq!(tbl.rows[0].cells.len(), 2);
    assert_eq!(tbl.rows[0].cells[0].props.span, 1);
    assert_eq!(tbl.rows[0].cells[0].props.vmerge, VMerge::None);
    // Trailing paragraph added after nested table + overlapping c1 content preserved.
    assert!(
      tbl.rows[0].cells[0]
        .blocks
        .last()
        .is_some_and(|b| b.as_para().is_some())
    );
    assert_eq!(tbl.rows[0].cells[1].props.span, 1);
    assert!(
      tbl.rows[0].cells[1]
        .blocks
        .iter()
        .any(|b| b.as_para().is_some_and(|p| p.text == "DupContent"))
    );
    // Row 1 filled the missing c1 gap cell and cleared invalid vmerge=continue.
    assert_eq!(tbl.rows[1].cells.len(), 2);
    assert_eq!(tbl.rows[1].cells[0].props.vmerge, VMerge::None);

    // Output .docx must parse cleanly via craft_docx::read_with_limits
    let re = craft_docx::read_with_limits(&out.docx_bytes, None, 16 * 1024 * 1024, 64 * 1024 * 1024, 500_000)
      .expect("reparse normalized docx");
    assert_eq!(re.core.title, "Normalized CRDT");
  }

  #[test]
  fn para_props_num_alias_and_text_doc_durable_id_comment_anchors_materialize_cleanly() {
    let ydoc = Doc::with_options(Options {
      offset_kind: OffsetKind::Utf16,
      ..Default::default()
    });
    let root = ydoc.get_or_insert_map(TEXT_DOC_ROOT_KEY);
    {
      let mut txn = ydoc.transact_mut();
      root.insert(&mut txn, root_keys::SCHEMA_VERSION, Any::from(1.0_f64));
      let meta = root.insert(&mut txn, root_keys::META, MapPrelim::default());
      meta.insert(&mut txn, meta_keys::SVG_IMAGES, MapPrelim::default());
      meta.insert(
        &mut txn,
        meta_keys::NUMBERING,
        crate::text_doc::yjs_schema::json_to_yrs_any(&serde_json::json!({
          "abstracts": [{
            "id": 1,
            "name": "BulletList",
            "multiLevelType": "hybridMultilevel",
            "levels": [{
              "start": 1,
              "format": "bullet",
              "text": "\u{2022}",
              "align": "left",
              "indent": 36.0,
              "hanging": 18.0,
              "suffix": "tab"
            }]
          }],
          "nums": [{ "id": 7, "abstractId": 1, "startOverrides": [] }]
        }))
        .unwrap(),
      );
      root.insert(&mut txn, root_keys::REVISIONS, MapPrelim::default());

      let objects = root.insert(&mut txn, root_keys::OBJECTS, MapPrelim::default());
      for (id, val) in [
        (
          "cm-a-start",
          serde_json::json!({ "type": "commentStart", "pairId": "p-a", "textDocDurableId": "0A1B2C3D" }),
        ),
        (
          "cm-a-end",
          serde_json::json!({ "type": "commentEnd", "pairId": "p-a", "textDocDurableId": "0A1B2C3D" }),
        ),
        (
          "cm-b-start",
          serde_json::json!({ "type": "commentStart", "pairId": "p-b", "textDocDurableId": "0A1B2C3E" }),
        ),
        (
          "cm-b-end",
          serde_json::json!({ "type": "commentEnd", "pairId": "p-b", "textDocDurableId": "0A1B2C3E" }),
        ),
      ] {
        let m = objects.insert(&mut txn, id, MapPrelim::default());
        for (k, v) in val.as_object().unwrap() {
          m.insert(
            &mut txn,
            k.as_str(),
            crate::text_doc::yjs_schema::json_to_yrs_any(v).unwrap(),
          );
        }
      }

      let stories = root.insert(&mut txn, root_keys::STORIES, MapPrelim::default());
      let body = stories.insert(&mut txn, BODY_STORY_ID, MapPrelim::default());
      body.insert(&mut txn, story_keys::KIND, Any::String("body".into()));
      let blks = body.insert(&mut txn, story_keys::BLOCKS, MapPrelim::default());
      let p0 = blks.insert(&mut txn, "p0", MapPrelim::default());
      p0.insert(&mut txn, "order", Any::String("a0".into()));
      p0.insert(&mut txn, "kind", Any::String("para".into()));
      // TS `toggleParagraphList` writes `para.props.num` instead of `numbering`
      p0.insert(
        &mut txn,
        "props",
        crate::text_doc::yjs_schema::json_to_yrs_any(&serde_json::json!({
          "num": { "num": 7, "level": 0 }
        }))
        .unwrap(),
      );
      let yt = p0.insert(&mut txn, "text", TextPrelim::new(""));
      let mut idx = 0u32;
      for embed_id in ["cm-a-start", "cm-b-start", "cm-a-end", "cm-b-end"] {
        let embed = Any::Map(Arc::new(HashMap::from([(
          "objId".into(),
          Any::String(embed_id.into()),
        )])));
        yt.insert_embed(&mut txn, idx, embed);
        idx += 1;
        if embed_id == "cm-b-start" {
          yt.insert(&mut txn, idx, "ListItem");
          idx += 8;
        }
      }
    }

    let bytes = ydoc.transact().encode_state_as_update_v1(&yrs::StateVector::default());

    // 1. Without overlay: `para.props.num` -> `ParaProps::numbering`, and distinct `textDocDurableId`
    //    anchors allocate distinct non-zero sequential IDs (never collapsing to 0).
    let mut no_overlay_opts = MaterializeTextDocOptions {
      doc_title: "Durable Comments",
      ..Default::default()
    };
    let no_overlay_out = materialize_text_doc_bytes(&bytes, &mut no_overlay_opts).expect("materialize without overlay");
    let p0 = no_overlay_out.document.body[0].as_para().expect("p0");
    assert_eq!(
      p0.props.numbering,
      Some(craft_wordmodel::props::NumRef { num: 7, level: 0 })
    );
    let comment_ids: Vec<u32> = p0
      .objects
      .iter()
      .filter_map(|o| match o {
        InlineObject::CommentStart { id } | InlineObject::CommentEnd { id } => Some(*id),
        _ => None,
      })
      .collect();
    assert_eq!(comment_ids.len(), 4);
    assert_eq!(comment_ids[0], comment_ids[2]); // 0A1B2C3D start == end
    assert_eq!(comment_ids[1], comment_ids[3]); // 0A1B2C3E start == end
    assert_ne!(comment_ids[0], 0);
    assert_ne!(comment_ids[1], 0);
    assert_ne!(comment_ids[0], comment_ids[1]);

    // Reparsed DOCX preserves the paragraph numbering reference
    let re = craft_docx::read(&no_overlay_out.docx_bytes).expect("reparse docx");
    assert_eq!(
      re.body[0].as_para().and_then(|p| p.props.numbering),
      Some(craft_wordmodel::props::NumRef { num: 7, level: 0 })
    );

    // 2. With active TextDocCommentsOverlay: remap 0A1B2C3D -> 42 and suppress deleted 0A1B2C3E
    struct OverlayHook;
    impl TextDocCommentsOverlay for OverlayHook {
      fn resolve_durable_id(&mut self, durable_id: &str) -> Option<Option<u32>> {
        match durable_id {
          "0A1B2C3D" => Some(Some(42)),
          "0A1B2C3E" => Some(None),
          _ => None,
        }
      }
      fn apply(&mut self, doc: &mut Document) -> Result<(), TextDocMaterializeError> {
        doc.parts.insert(
          99,
          Part {
            kind: PartKind::Comment,
            blocks: vec![para_block(Paragraph::with_text(
              "Overlay comment",
              CharProps::default(),
            ))],
            body: TextBody::default(),
          },
        );
        doc.comments.insert(
          42,
          Comment {
            author: "Overlay User".into(),
            initials: "OU".into(),
            date: "2026-12-31T10:00:00Z".into(),
            parent: None,
            resolved: false,
            part: 99,
            durable_id: Some("0A1B2C3D".into()),
            date_utc: None,
          },
        );
        Ok(())
      }
    }
    let mut overlay = OverlayHook;
    let mut overlay_opts = MaterializeTextDocOptions {
      doc_title: "Overlay Comments",
      comments_overlay: Some(&mut overlay),
      ..Default::default()
    };
    let overlay_out = materialize_text_doc_bytes(&bytes, &mut overlay_opts).expect("materialize with overlay");
    let overlay_p0 = overlay_out.document.body[0].as_para().expect("overlay p0");
    assert_eq!(
      overlay_p0.objects,
      vec![
        InlineObject::CommentStart { id: 42 },
        InlineObject::CommentEnd { id: 42 },
      ]
    );
    let re_overlay = craft_docx::read(&overlay_out.docx_bytes).expect("reparse overlay docx");
    assert_eq!(re_overlay.comments.len(), 1);
    assert_eq!(
      re_overlay.comments.get(&42).and_then(|c| c.durable_id.as_deref()),
      Some("0A1B2C3D")
    );
  }
}
