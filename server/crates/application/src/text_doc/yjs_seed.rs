// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Server-side deterministic seeding of `myoxus:text-doc` Yjs state from
//! `craft_wordmodel::Document`.
//!
//! Produces a standalone [`SeededTextDocYjs`] update (composed into `TextDocSeed`
//! during document persistence) with deterministic UUIDs, fractional order keys,
//! SHA-256 `opaqueRef` / `oleRef` addressing into the active package object,
//! and strict enforcement of `DEFAULT_EXTERNAL_UPDATE_MAX_BYTES` (32 MiB).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use craft_wordmodel::para::{COLUMN_BREAK, InlineObject, NoteKind, OBJ, PAGE_BREAK};
use craft_wordmodel::props::{CellProps, RowProps, TableProps};
use craft_wordmodel::{Block, Document, Paragraph, PartKind, Table};
use thiserror::Error;
use uuid::Uuid;
use yrs::types::{Attrs, Delta};
use yrs::updates::encoder::Encode;
use yrs::{
  Any, Doc, In, Map, MapPrelim, OffsetKind, Options, ReadTxn, StateVector, Text, TextPrelim, Transact, TransactionMut,
};

use super::yjs_schema::{
  BODY_STORY_ID, TextDocRevisionMeta, TextDocSchemaError, TextDocStoryKind, TextDocVMerge, compute_embedded_ole_ref,
  compute_graphic_opaque_ref, json_object_to_attrs, json_to_yrs_any, meta_keys, part_story_id,
  rewrite_props_revision_refs, rewrite_section_story_refs, root_keys, story_keys,
};
use crate::doc::write::DEFAULT_EXTERNAL_UPDATE_MAX_BYTES;

const MAX_EQUATION_LATEX_BYTES: usize = 8192;

fn bounded_equation_latex(math: &craft_wordmodel::math::Math, linear: &str) -> Option<String> {
  let converted = if !math.nodes.is_empty() {
    craft_wordmodel::math_latex::to_latex(&math.nodes)
  } else if !linear.trim().is_empty() && linear.len() <= MAX_EQUATION_LATEX_BYTES {
    let parsed = craft_wordmodel::math::parse_linear(linear);
    if parsed.is_empty() {
      return None;
    }
    craft_wordmodel::math_latex::to_latex(&parsed)
  } else {
    return None;
  };
  let trimmed = converted.trim();
  (!trimmed.is_empty() && trimmed.len() <= MAX_EQUATION_LATEX_BYTES).then(|| trimmed.to_string())
}

/// Fixed UUIDv5 namespace for deterministic `myoxus:text-doc` seed identities.
const TEXT_DOC_SEED_NS: Uuid = Uuid::from_bytes([
  0x4b, 0x9e, 0x62, 0x1a, 0x7c, 0x3f, 0x48, 0xa2, 0x91, 0x54, 0x0d, 0x3e, 0x8b, 0xc7, 0x22, 0x01,
]);

/// Options controlling optional workspace-blob mappings during Word Yjs seeding.
#[derive(Clone, Debug, Default)]
pub struct TextDocYjsSeedOptions {
  /// Optional mapping from `Document::media` key -> workspace `blobKey` (when
  /// an image is stored in workspace `blobs` instead of only inside the package).
  pub media_blob_keys: BTreeMap<String, String>,
  /// Optional mapping from `Document::svg_images` SVG media key -> workspace
  /// `svgBlobKey` stored in `meta.svgImages`.
  pub svg_blob_keys: BTreeMap<String, String>,
}

/// Standalone seeded `myoxus:text-doc` Yjs payload and summary metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeededTextDocYjs {
  pub initial_yjs_update: Vec<u8>,
  pub state_vector: Vec<u8>,
  pub story_count: usize,
  pub block_count: usize,
  pub object_count: usize,
  pub revision_count: usize,
  pub opaque_refs: BTreeSet<String>,
  pub ole_refs: BTreeSet<String>,
  pub referenced_media_keys: BTreeSet<String>,
}

/// Server-prepared initial seed for creating a `TextDocument` through [`crate::doc::PageLifecycleService`].
#[derive(Clone, Debug)]
pub struct TextDocSeed {
  pub package_id: Uuid,
  pub object_key: String,
  pub package_sha256: [u8; 32],
  pub package_bytes: u64,
  pub source_format: String,
  pub package_flavor: myoxus_domain::text_doc::TextDocPackageFlavor,
  pub protected_flags: myoxus_domain::text_doc::TextDocProtectedFlags,
  pub seeded_yjs: SeededTextDocYjs,
  pub folder_id: Option<String>,
}

/// Errors returned while seeding `myoxus:text-doc` Yjs state.
#[derive(Debug, Error)]
pub enum TextDocSeedError {
  #[error(transparent)]
  Schema(#[from] TextDocSchemaError),
  #[error("failed to serialize word model payload: {0}")]
  Serialize(#[from] serde_json::Error),
  #[error("fractional order key generation failed")]
  OrderKey,
  #[error("seeded text-doc Yjs update ({actual} bytes) exceeds maximum allowed ({max} bytes)")]
  ExceedsMaxUpdateBytes { actual: usize, max: usize },
  #[error("seeded text-doc Yjs failed structural guard: {0}")]
  Guard(#[from] yjs::text_doc_guard::TextDocGuardError),
}

/// Seed a deterministic `myoxus:text-doc` Yjs v1 snapshot from `doc` using default options.
pub fn seed_text_doc_yjs(doc: &Document) -> Result<SeededTextDocYjs, TextDocSeedError> {
  seed_text_doc_yjs_with_options(doc, &TextDocYjsSeedOptions::default())
}

/// Seed a deterministic `myoxus:text-doc` Yjs v1 snapshot from `doc` with explicit blob-key mappings.
pub fn seed_text_doc_yjs_with_options(
  doc: &Document,
  opts: &TextDocYjsSeedOptions,
) -> Result<SeededTextDocYjs, TextDocSeedError> {
  let ydoc = Doc::with_options(Options {
    client_id: yrs::ClientID::new(1),
    offset_kind: OffsetKind::Utf16,
    ..Default::default()
  });

  let rev_ids = build_revision_id_map(doc.revisions.len());
  let root = ydoc.get_or_insert_map(yjs::text_doc_guard::TEXT_DOC_ROOT_KEY);
  let comment_durable_ids = super::comments::assign_text_doc_durable_ids(doc);
  let mut ctx = SeedCtx {
    doc,
    opts,
    rev_ids: &rev_ids,
    comment_durable_ids: &comment_durable_ids,
    stories_map: root.clone(),
    objects_map: root.clone(),
    story_count: 0,
    block_count: 0,
    object_count: 0,
    pair_seq: 0,
    opaque_refs: BTreeSet::new(),
    ole_refs: BTreeSet::new(),
    referenced_media_keys: BTreeSet::new(),
  };

  {
    let mut txn = ydoc.transact_mut();
    root.insert(
      &mut txn,
      root_keys::SCHEMA_VERSION,
      Any::from(f64::from(yjs::text_doc_guard::TEXT_DOC_SCHEMA_VERSION)),
    );

    let meta_map = root.insert(&mut txn, root_keys::META, MapPrelim::default());
    seed_meta(&meta_map, &mut txn, doc, opts, &rev_ids, &mut ctx.referenced_media_keys)?;

    let revisions_map = root.insert(&mut txn, root_keys::REVISIONS, MapPrelim::default());
    for (idx, rev) in doc.revisions.iter().enumerate() {
      let rev_id = rev_ids
        .get(&(idx as u32))
        .cloned()
        .unwrap_or_else(|| deterministic_rev_id(idx as u32));
      let meta = TextDocRevisionMeta {
        kind: rev.kind,
        author: rev.author.clone(),
        date: rev.date.clone(),
        move_name: rev.move_name.clone(),
        date_utc: rev.date_utc.clone(),
      };
      let any = json_to_yrs_any(&serde_json::to_value(&meta)?)?;
      revisions_map.insert(&mut txn, rev_id, any);
    }

    ctx.stories_map = root.insert(&mut txn, root_keys::STORIES, MapPrelim::default());
    ctx.objects_map = root.insert(&mut txn, root_keys::OBJECTS, MapPrelim::default());

    let fallback_body;
    let body_blocks: &[Arc<Block>] = if doc.body.is_empty() {
      fallback_body = [craft_wordmodel::para_block(Paragraph::new())];
      &fallback_body
    } else {
      &doc.body
    };
    let mut body_stacks = StoryPairStacks::default();
    ctx.seed_story(
      &mut txn,
      BODY_STORY_ID,
      TextDocStoryKind::Body,
      None,
      body_blocks,
      &mut body_stacks,
    )?;

    for (&part_id, part) in &doc.parts {
      let Some(story_id) = part_story_id(part.kind, part_id) else {
        continue;
      };
      let kind = match part.kind {
        PartKind::Header => TextDocStoryKind::Header,
        PartKind::Footer => TextDocStoryKind::Footer,
        PartKind::Footnote => TextDocStoryKind::Footnote,
        PartKind::Endnote => TextDocStoryKind::Endnote,
        PartKind::TextBox => TextDocStoryKind::Textbox,
        PartKind::Comment => continue,
      };
      let part_body_json = if part.kind == PartKind::TextBox && !part.body.is_default() {
        Some(serialize_text_body(&part.body)?)
      } else {
        None
      };
      let fallback_part;
      let part_blocks: &[Arc<Block>] = if part.blocks.is_empty() {
        fallback_part = [craft_wordmodel::para_block(Paragraph::new())];
        &fallback_part
      } else {
        &part.blocks
      };
      let mut part_stacks = StoryPairStacks::default();
      ctx.seed_story(&mut txn, &story_id, kind, part_body_json, part_blocks, &mut part_stacks)?;
    }
  }

  let txn = ydoc.transact();
  let initial_yjs_update = txn.encode_state_as_update_v1(&StateVector::default());
  if initial_yjs_update.len() > DEFAULT_EXTERNAL_UPDATE_MAX_BYTES {
    return Err(TextDocSeedError::ExceedsMaxUpdateBytes {
      actual: initial_yjs_update.len(),
      max: DEFAULT_EXTERNAL_UPDATE_MAX_BYTES,
    });
  }
  let state_vector = txn.state_vector().encode_v1();
  drop(txn);

  yjs::text_doc_guard::validate_text_doc_bytes(&initial_yjs_update)?;

  Ok(SeededTextDocYjs {
    initial_yjs_update,
    state_vector,
    story_count: ctx.story_count,
    block_count: ctx.block_count,
    object_count: ctx.object_count,
    revision_count: doc.revisions.len(),
    opaque_refs: ctx.opaque_refs,
    ole_refs: ctx.ole_refs,
    referenced_media_keys: ctx.referenced_media_keys,
  })
}

fn deterministic_id(scope: &str) -> String {
  Uuid::new_v5(&TEXT_DOC_SEED_NS, scope.as_bytes()).to_string()
}

fn deterministic_rev_id(idx: u32) -> String {
  deterministic_id(&format!("rev:{idx}"))
}

fn build_revision_id_map(len: usize) -> BTreeMap<u32, String> {
  (0..len).map(|i| (i as u32, deterministic_rev_id(i as u32))).collect()
}

fn seed_meta(
  meta_map: &yrs::MapRef,
  txn: &mut TransactionMut<'_>,
  doc: &Document,
  opts: &TextDocYjsSeedOptions,
  rev_ids: &BTreeMap<u32, String>,
  referenced_media_keys: &mut BTreeSet<String>,
) -> Result<(), TextDocSeedError> {
  meta_map.insert(
    txn,
    meta_keys::CORE_PROPS,
    json_to_yrs_any(&serde_json::to_value(&doc.core)?)?,
  );

  if !doc.custom_props.is_empty() {
    meta_map.insert(
      txn,
      meta_keys::CUSTOM_PROPS,
      json_to_yrs_any(&serde_json::to_value(&doc.custom_props)?)?,
    );
  }

  let mut settings_val = serde_json::to_value(&doc.settings)?;
  if let Some(page_pic) = settings_val.get_mut("pagePicture").and_then(|v| v.as_object_mut())
    && let Some(fill_type) = page_pic.remove("fill_type")
  {
    page_pic.insert("fillType".to_string(), fill_type);
  }
  if let Some(page_pic) = &doc.settings.page_picture
    && !page_pic.media.is_empty()
  {
    referenced_media_keys.insert(page_pic.media.clone());
  }
  meta_map.insert(txn, meta_keys::SETTINGS, json_to_yrs_any(&settings_val)?);

  let mut last_section_val = serde_json::to_value(&doc.last_section)?;
  rewrite_section_story_refs(&mut last_section_val, rev_ids, &deterministic_rev_id);
  meta_map.insert(txn, meta_keys::LAST_SECTION, json_to_yrs_any(&last_section_val)?);

  let mut styles_val = serde_json::to_value(&*doc.styles)?;
  if let Some(style_list) = styles_val.get_mut("styles").and_then(|v| v.as_array_mut()) {
    for style in style_list {
      if let Some(para_change) = style.get_mut("paraChange").and_then(|v| v.as_object_mut()) {
        if let Some(idx) = para_change
          .get("rev")
          .and_then(|v| v.as_u64())
          .and_then(|i| u32::try_from(i).ok())
        {
          let rev_id = rev_ids.get(&idx).cloned().unwrap_or_else(|| deterministic_rev_id(idx));
          para_change.insert("rev".to_string(), serde_json::Value::String(rev_id));
        }
        if let Some(old) = para_change.get_mut("old") {
          rewrite_props_revision_refs(old, rev_ids, &deterministic_rev_id);
        }
      }
      if let Some(chr_change) = style.get_mut("chrChange").and_then(|v| v.as_object_mut()) {
        if let Some(idx) = chr_change
          .get("rev")
          .and_then(|v| v.as_u64())
          .and_then(|i| u32::try_from(i).ok())
        {
          let rev_id = rev_ids.get(&idx).cloned().unwrap_or_else(|| deterministic_rev_id(idx));
          chr_change.insert("rev".to_string(), serde_json::Value::String(rev_id));
        }
        if let Some(old) = chr_change.get_mut("old") {
          rewrite_props_revision_refs(old, rev_ids, &deterministic_rev_id);
        }
      }
    }
  }
  meta_map.insert(txn, meta_keys::STYLES, json_to_yrs_any(&styles_val)?);

  let mut numbering_val = serde_json::to_value(&*doc.numbering)?;
  if let Some(abstracts) = numbering_val.get_mut("abstracts").and_then(|v| v.as_array_mut()) {
    for abs in abstracts {
      if let Some(obj) = abs.as_object_mut() {
        if let Some(v) = obj.remove("multi_level_type") {
          obj.insert("multiLevelType".to_string(), v);
        }
        if let Some(v) = obj.remove("restart_after_section_break") {
          obj.insert("restartAfterSectionBreak".to_string(), v);
        }
      }
    }
  }
  meta_map.insert(txn, meta_keys::NUMBERING, json_to_yrs_any(&numbering_val)?);

  if !doc.sources.is_empty() {
    meta_map.insert(
      txn,
      meta_keys::SOURCES,
      json_to_yrs_any(&serde_json::to_value(&doc.sources)?)?,
    );
  }

  if !doc.footnote_separators.is_empty() {
    meta_map.insert(
      txn,
      meta_keys::FOOTNOTE_SEPARATORS,
      json_to_yrs_any(&serde_json::to_value(&doc.footnote_separators)?)?,
    );
  }
  if !doc.endnote_separators.is_empty() {
    meta_map.insert(
      txn,
      meta_keys::ENDNOTE_SEPARATORS,
      json_to_yrs_any(&serde_json::to_value(&doc.endnote_separators)?)?,
    );
  }

  let svg_images_map = meta_map.insert(txn, meta_keys::SVG_IMAGES, MapPrelim::default());
  let mut package_svg_pairs: Vec<(&String, &String)> = Vec::new();
  for (raster_key, svg_media_key) in &doc.svg_images {
    referenced_media_keys.insert(raster_key.clone());
    referenced_media_keys.insert(svg_media_key.clone());
    if let Some(svg_blob_key) = opts
      .svg_blob_keys
      .get(svg_media_key)
      .or_else(|| opts.media_blob_keys.get(svg_media_key))
    {
      svg_images_map.insert(txn, raster_key.as_str(), Any::String(svg_blob_key.clone().into()));
    } else {
      package_svg_pairs.push((raster_key, svg_media_key));
    }
  }
  if !package_svg_pairs.is_empty() {
    let pkg_svg_map = meta_map.insert(txn, meta_keys::PACKAGE_SVG_IMAGES, MapPrelim::default());
    for (raster_key, svg_media_key) in package_svg_pairs {
      pkg_svg_map.insert(txn, raster_key.as_str(), Any::String(svg_media_key.clone().into()));
    }
  }

  let mp = &doc.missing_pictures;
  if !mp.list.is_empty() || mp.truncated || mp.total > 0 || !mp.main.is_empty() {
    let part_names: BTreeMap<String, &str> = mp.part_names.iter().map(|(k, v)| (k.to_string(), v.as_ref())).collect();
    let mp_json = serde_json::json!({
      "list": mp.list,
      "truncated": mp.truncated,
      "total": mp.total,
      "main": mp.main,
      "partNames": part_names,
      "mediaParts": mp.media_parts,
    });
    meta_map.insert(txn, meta_keys::MISSING_PICTURES, json_to_yrs_any(&mp_json)?);
  }

  if !doc.skipped_parts.is_empty() {
    meta_map.insert(
      txn,
      meta_keys::SKIPPED_PARTS,
      json_to_yrs_any(&serde_json::to_value(&doc.skipped_parts)?)?,
    );
  }

  Ok(())
}

fn serialize_text_body(body: &craft_wordmodel::TextBody) -> Result<serde_json::Value, TextDocSeedError> {
  let mut val = serde_json::to_value(body)?;
  if let Some(obj) = val.as_object_mut()
    && let Some(next_id) = obj.remove("next").and_then(|v| v.as_u64())
  {
    obj.insert(
      "nextStoryId".to_string(),
      serde_json::Value::String(format!("{}{next_id}", super::yjs_schema::TEXTBOX_STORY_PREFIX)),
    );
  }
  Ok(val)
}

#[derive(Default)]
struct StoryPairStacks {
  fields: Vec<String>,
  controls: Vec<String>,
  comments: HashMap<u32, Vec<String>>,
  bookmarks: HashMap<String, Vec<String>>,
  perms: HashMap<u32, Vec<String>>,
}

struct SeedCtx<'a> {
  doc: &'a Document,
  opts: &'a TextDocYjsSeedOptions,
  rev_ids: &'a BTreeMap<u32, String>,
  comment_durable_ids: &'a BTreeMap<u32, String>,
  stories_map: yrs::MapRef,
  objects_map: yrs::MapRef,
  story_count: usize,
  block_count: usize,
  object_count: usize,
  pair_seq: u64,
  opaque_refs: BTreeSet<String>,
  ole_refs: BTreeSet<String>,
  referenced_media_keys: BTreeSet<String>,
}

impl<'a> SeedCtx<'a> {
  fn next_pair_id(&mut self, scope: &str) -> String {
    self.pair_seq += 1;
    deterministic_id(&format!("pair:{scope}:{}", self.pair_seq))
  }

  fn seed_story(
    &mut self,
    txn: &mut TransactionMut<'_>,
    story_id: &str,
    kind: TextDocStoryKind,
    part_body: Option<serde_json::Value>,
    blocks: &[Arc<Block>],
    stacks: &mut StoryPairStacks,
  ) -> Result<(), TextDocSeedError> {
    self.story_count += 1;
    let story_map = self.stories_map.insert(txn, story_id, MapPrelim::default());
    story_map.insert(txn, story_keys::KIND, Any::String(kind.as_str().into()));
    if let Some(pb) = part_body {
      story_map.insert(txn, story_keys::PART_BODY, json_to_yrs_any(&pb)?);
    }
    let blocks_map = story_map.insert(txn, story_keys::BLOCKS, MapPrelim::default());
    let mut prev_order: Option<String> = None;

    for (idx, block) in blocks.iter().enumerate() {
      let order = yjs::order_key::generate_base_key_between(prev_order.as_deref(), None)
        .map_err(|_| TextDocSeedError::OrderKey)?;
      prev_order = Some(order.clone());
      let block_id = deterministic_id(&format!("story:{story_id}:block:{idx}"));
      self.block_count += 1;

      match &**block {
        Block::Para(para) => {
          self.seed_para_block(txn, &blocks_map, story_id, &block_id, &order, para, stacks)?;
        }
        Block::Table(table) => {
          self.seed_table_block(txn, &blocks_map, story_id, &block_id, &order, table, stacks)?;
        }
      }
    }

    Ok(())
  }

  #[allow(clippy::too_many_arguments)]
  fn seed_para_block(
    &mut self,
    txn: &mut TransactionMut<'_>,
    blocks_map: &yrs::MapRef,
    story_id: &str,
    block_id: &str,
    order: &str,
    para: &Paragraph,
    stacks: &mut StoryPairStacks,
  ) -> Result<(), TextDocSeedError> {
    let block_map = blocks_map.insert(txn, block_id, MapPrelim::default());
    block_map.insert(txn, "order", Any::String(order.into()));
    block_map.insert(txn, "kind", Any::String("para".into()));

    if !para.props.is_empty() {
      let mut props_val = serde_json::to_value(&para.props)?;
      rewrite_props_revision_refs(&mut props_val, self.rev_ids, &deterministic_rev_id);
      block_map.insert(txn, "props", json_to_yrs_any(&props_val)?);
    }

    if !para.mark.is_empty() {
      let mut mark_val = serde_json::to_value(&para.mark)?;
      rewrite_props_revision_refs(&mut mark_val, self.rev_ids, &deterministic_rev_id);
      block_map.insert(txn, "mark", json_to_yrs_any(&mark_val)?);
    }

    if let Some(section) = &para.section {
      let mut section_val = serde_json::to_value(&**section)?;
      rewrite_section_story_refs(&mut section_val, self.rev_ids, &deterministic_rev_id);
      block_map.insert(txn, "section", json_to_yrs_any(&section_val)?);
    }

    let ytext = block_map.insert(txn, "text", TextPrelim::new(""));
    let mut deltas: Vec<Delta<In>> = Vec::new();
    let mut obj_idx = 0usize;
    let mut cursor = 0usize;

    for run in &para.runs {
      let end = cursor.saturating_add(run.len).min(para.text.len());
      if end > cursor {
        let attrs_opt = if run.props.is_empty() {
          None
        } else {
          let mut props_val = serde_json::to_value(&run.props)?;
          rewrite_props_revision_refs(&mut props_val, self.rev_ids, &deterministic_rev_id);
          let attrs = json_object_to_attrs(&props_val)?;
          (!attrs.is_empty()).then(|| Box::new(attrs))
        };
        self.push_para_slice(
          txn,
          story_id,
          block_id,
          para,
          &para.text[cursor..end],
          attrs_opt,
          &mut obj_idx,
          stacks,
          &mut deltas,
        )?;
        cursor = end;
      }
    }

    if cursor < para.text.len() {
      self.push_para_slice(
        txn,
        story_id,
        block_id,
        para,
        &para.text[cursor..],
        None,
        &mut obj_idx,
        stacks,
        &mut deltas,
      )?;
    }

    if !deltas.is_empty() {
      ytext.apply_delta(txn, deltas);
    }
    Ok(())
  }

  #[allow(clippy::too_many_arguments)]
  fn push_para_slice(
    &mut self,
    txn: &mut TransactionMut<'_>,
    story_id: &str,
    block_id: &str,
    para: &Paragraph,
    slice: &str,
    attrs_opt: Option<Box<Attrs>>,
    obj_idx: &mut usize,
    stacks: &mut StoryPairStacks,
    deltas: &mut Vec<Delta<In>>,
  ) -> Result<(), TextDocSeedError> {
    let mut plain_start = 0usize;
    for (rel_idx, ch) in slice.char_indices() {
      if ch == OBJ || ch == PAGE_BREAK || ch == COLUMN_BREAK {
        if rel_idx > plain_start {
          deltas.push(Delta::Inserted(
            In::Any(Any::String(slice[plain_start..rel_idx].into())),
            attrs_opt.clone(),
          ));
        }
        if ch == OBJ {
          let obj = para.objects.get(*obj_idx);
          let current_obj_idx = *obj_idx;
          *obj_idx += 1;
          if let Some(inline_obj) = obj {
            let obj_id = deterministic_id(&format!("story:{story_id}:block:{block_id}:obj:{current_obj_idx}"));
            self.seed_inline_object(txn, &obj_id, inline_obj, stacks)?;
            let embed = Any::Map(Arc::new(HashMap::from([(
              "objId".to_string(),
              Any::String(obj_id.into()),
            )])));
            deltas.push(Delta::Inserted(In::Any(embed), attrs_opt.clone()));
          }
        } else {
          let break_type = if ch == PAGE_BREAK { "page" } else { "column" };
          let embed = Any::Map(Arc::new(HashMap::from([
            ("kind".to_string(), Any::String("break".into())),
            ("breakType".to_string(), Any::String(break_type.into())),
          ])));
          deltas.push(Delta::Inserted(In::Any(embed), attrs_opt.clone()));
        }
        plain_start = rel_idx + ch.len_utf8();
      }
    }
    if plain_start < slice.len() {
      deltas.push(Delta::Inserted(
        In::Any(Any::String(slice[plain_start..].into())),
        attrs_opt,
      ));
    }
    Ok(())
  }

  #[allow(clippy::too_many_arguments)]
  fn seed_table_block(
    &mut self,
    txn: &mut TransactionMut<'_>,
    blocks_map: &yrs::MapRef,
    parent_story_id: &str,
    block_id: &str,
    order: &str,
    table: &Table,
    stacks: &mut StoryPairStacks,
  ) -> Result<(), TextDocSeedError> {
    let block_map = blocks_map.insert(txn, block_id, MapPrelim::default());
    block_map.insert(txn, "order", Any::String(order.into()));
    block_map.insert(txn, "kind", Any::String("table".into()));

    if table.props != TableProps::default() {
      let mut props_val = serde_json::to_value(&table.props)?;
      rewrite_props_revision_refs(&mut props_val, self.rev_ids, &deterministic_rev_id);
      block_map.insert(txn, "props", json_to_yrs_any(&props_val)?);
    }

    if !table.controls.is_empty() {
      let controls_val = self.serialize_control_wrap(&table.controls)?;
      block_map.insert(txn, "controls", json_to_yrs_any(&controls_val)?);
    }

    let grid_cols_map = block_map.insert(txn, "gridCols", MapPrelim::default());
    let num_cols = table.cols();
    let mut col_ids = Vec::with_capacity(num_cols);
    let mut prev_col_order: Option<String> = None;
    for c_idx in 0..num_cols {
      let col_order = yjs::order_key::generate_base_key_between(prev_col_order.as_deref(), None)
        .map_err(|_| TextDocSeedError::OrderKey)?;
      prev_col_order = Some(col_order.clone());
      let col_id = deterministic_id(&format!("table:{parent_story_id}:{block_id}:col:{c_idx}"));
      let width = table.grid.get(c_idx).copied().unwrap_or(72.0);
      let col_entry = Any::Map(Arc::new(HashMap::from([
        ("order".to_string(), Any::String(col_order.into())),
        ("width".to_string(), Any::from(f64::from(width))),
      ])));
      grid_cols_map.insert(txn, col_id.as_str(), col_entry);
      col_ids.push(col_id);
    }

    let rows_map = block_map.insert(txn, "rows", MapPrelim::default());
    let cells_map = block_map.insert(txn, "cells", MapPrelim::default());
    let mut prev_row_order: Option<String> = None;

    for (r_idx, row) in table.rows.iter().enumerate() {
      let row_order = yjs::order_key::generate_base_key_between(prev_row_order.as_deref(), None)
        .map_err(|_| TextDocSeedError::OrderKey)?;
      prev_row_order = Some(row_order.clone());
      let row_id = deterministic_id(&format!("table:{parent_story_id}:{block_id}:row:{r_idx}"));

      let mut row_map = HashMap::from([("order".to_string(), Any::String(row_order.into()))]);
      if row.props != RowProps::default() {
        let mut rprops_val = serde_json::to_value(&row.props)?;
        rewrite_props_revision_refs(&mut rprops_val, self.rev_ids, &deterministic_rev_id);
        row_map.insert("props".to_string(), json_to_yrs_any(&rprops_val)?);
      }
      if !row.controls.is_empty() {
        let controls_val = self.serialize_control_wrap(&row.controls)?;
        row_map.insert("controls".to_string(), json_to_yrs_any(&controls_val)?);
      }
      rows_map.insert(txn, row_id.as_str(), Any::Map(Arc::new(row_map)));

      let mut grid_pos = row.first_grid();
      for (c_idx, cell) in row.cells.iter().enumerate() {
        if grid_pos >= num_cols {
          break;
        }
        let span = cell.span();
        let start_col_id = &col_ids[grid_pos];
        let end_grid = (grid_pos + span - 1).min(num_cols - 1);
        let end_col_id = &col_ids[end_grid];
        grid_pos += span;

        let cell_key = format!("{row_id}:{start_col_id}");
        let cell_story_id = format!(
          "{}{}",
          super::yjs_schema::CELL_STORY_PREFIX,
          deterministic_id(&format!("table:{parent_story_id}:{block_id}:cell:{r_idx}:{c_idx}"))
        );

        let cell_map = cells_map.insert(txn, cell_key.as_str(), MapPrelim::default());
        cell_map.insert(txn, "rowId", Any::String(row_id.clone().into()));
        cell_map.insert(txn, "startColId", Any::String(start_col_id.clone().into()));
        cell_map.insert(txn, "endColId", Any::String(end_col_id.clone().into()));
        cell_map.insert(
          txn,
          "vmerge",
          Any::String(TextDocVMerge::from(cell.props.vmerge).as_str().into()),
        );
        cell_map.insert(txn, "storyId", Any::String(cell_story_id.clone().into()));

        if let Some(picture) = &cell.props.picture
          && !picture.media.is_empty()
        {
          self.referenced_media_keys.insert(picture.media.clone());
        }
        let default_structural = CellProps {
          span: cell.props.span,
          vmerge: cell.props.vmerge,
          ..Default::default()
        };
        if cell.props != default_structural {
          let mut cprops_val = serde_json::to_value(&cell.props)?;
          if let Some(obj) = cprops_val.as_object_mut() {
            obj.remove("span");
            obj.remove("vmerge");
          }
          rewrite_props_revision_refs(&mut cprops_val, self.rev_ids, &deterministic_rev_id);
          cell_map.insert(txn, "props", json_to_yrs_any(&cprops_val)?);
        }
        if !cell.controls.is_empty() {
          let controls_val = self.serialize_control_wrap(&cell.controls)?;
          cell_map.insert(txn, "controls", json_to_yrs_any(&controls_val)?);
        }

        let fallback_cell;
        let cell_blocks: &[Arc<Block>] = if cell.blocks.is_empty() {
          fallback_cell = [craft_wordmodel::para_block(Paragraph::new())];
          &fallback_cell
        } else {
          &cell.blocks
        };
        self.seed_story(txn, &cell_story_id, TextDocStoryKind::Cell, None, cell_blocks, stacks)?;
      }
    }

    Ok(())
  }

  fn seed_inline_object(
    &mut self,
    txn: &mut TransactionMut<'_>,
    obj_id: &str,
    obj: &InlineObject,
    stacks: &mut StoryPairStacks,
  ) -> Result<(), TextDocSeedError> {
    self.object_count += 1;
    let obj_map = self.objects_map.insert(txn, obj_id, MapPrelim::default());
    let json_val = self.inline_object_to_json(obj, stacks)?;
    if let Some(fields) = json_val.as_object() {
      for (k, v) in fields {
        if !v.is_null() {
          obj_map.insert(txn, k.as_str(), json_to_yrs_any(v)?);
        }
      }
    }
    Ok(())
  }

  fn inline_object_to_json(
    &mut self,
    obj: &InlineObject,
    stacks: &mut StoryPairStacks,
  ) -> Result<serde_json::Value, TextDocSeedError> {
    match obj {
      InlineObject::Image {
        media,
        w,
        h,
        alt,
        float,
        crop,
        fx,
        ole,
      } => {
        if !media.is_empty() {
          self.referenced_media_keys.insert(media.clone());
        }
        let mut map = serde_json::Map::new();
        map.insert("type".into(), serde_json::json!("image"));
        if !media.is_empty() {
          if let Some(blob_key) = self.opts.media_blob_keys.get(media) {
            map.insert("blobKey".into(), serde_json::json!(blob_key));
          }
          if self.doc.media.contains_key(media) || !self.opts.media_blob_keys.contains_key(media) {
            map.insert("packageMediaKey".into(), serde_json::json!(media));
          }
        }
        map.insert("w".into(), serde_json::json!(w));
        map.insert("h".into(), serde_json::json!(h));
        if !alt.is_empty() {
          map.insert("alt".into(), serde_json::json!(alt));
        }
        if *float != Default::default() {
          map.insert("float".into(), serde_json::to_value(float)?);
        }
        if *crop != [0.0; 4] {
          map.insert("crop".into(), serde_json::json!(crop));
        }
        if !fx.is_identity() {
          map.insert("fx".into(), serde_json::to_value(fx)?);
        }
        if let Some(embedded) = ole {
          let ole_ref = compute_embedded_ole_ref(embedded)?;
          self.ole_refs.insert(ole_ref.clone());
          map.insert("oleRef".into(), serde_json::json!(ole_ref));
        }
        Ok(serde_json::Value::Object(map))
      }
      InlineObject::Graphic {
        w,
        h,
        alt,
        float,
        graphic,
      } => {
        let opaque_ref = compute_graphic_opaque_ref(graphic)?;
        self.opaque_refs.insert(opaque_ref.clone());
        for item in &graphic.items {
          if let craft_wordmodel::graphic::GraphicItem::Image { media, .. } = item
            && !media.is_empty()
          {
            self.referenced_media_keys.insert(media.clone());
          }
        }
        let mut map = serde_json::Map::new();
        map.insert("type".into(), serde_json::json!("graphic"));
        map.insert("w".into(), serde_json::json!(w));
        map.insert("h".into(), serde_json::json!(h));
        if !alt.is_empty() {
          map.insert("alt".into(), serde_json::json!(alt));
        }
        if *float != Default::default() {
          map.insert("float".into(), serde_json::to_value(float)?);
        }
        map.insert("graphicKind".into(), serde_json::to_value(graphic.kind)?);
        map.insert("opaqueRef".into(), serde_json::json!(opaque_ref));
        Ok(serde_json::Value::Object(map))
      }
      InlineObject::Shape {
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
      } => {
        let mut map = serde_json::Map::new();
        map.insert("type".into(), serde_json::json!("shape"));
        map.insert("kind".into(), serde_json::to_value(kind)?);
        map.insert("w".into(), serde_json::json!(w));
        map.insert("h".into(), serde_json::json!(h));
        if let Some(f) = fill {
          map.insert("fill".into(), serde_json::to_value(f)?);
        }
        if let Some(s) = stroke {
          map.insert("stroke".into(), serde_json::to_value(s)?);
        }
        if *stroke_width != 0.0 {
          map.insert("strokeWidth".into(), serde_json::json!(stroke_width));
        }
        if *float != Default::default() {
          map.insert("float".into(), serde_json::to_value(float)?);
        }
        if let Some(part_id) = story {
          map.insert(
            "storyId".into(),
            serde_json::json!(format!("{}{part_id}", super::yjs_schema::TEXTBOX_STORY_PREFIX)),
          );
        }
        if let Some(ff) = freeform {
          map.insert("freeform".into(), serde_json::to_value(ff)?);
        }
        if !effects.is_empty() {
          map.insert("effects".into(), serde_json::to_value(effects)?);
        }
        if !extra.is_empty() {
          map.insert("extra".into(), serde_json::to_value(extra)?);
        }
        Ok(serde_json::Value::Object(map))
      }
      InlineObject::Group {
        w,
        h,
        float,
        ch_w,
        ch_h,
        children,
        canvas,
      } => {
        let mut child_vals = Vec::with_capacity(children.len());
        for child in children {
          let mut child_map = serde_json::Map::new();
          child_map.insert("x".into(), serde_json::json!(child.x));
          child_map.insert("y".into(), serde_json::json!(child.y));
          if let Some(link) = &child.link {
            child_map.insert("link".into(), serde_json::json!(link));
          }
          child_map.insert("obj".into(), self.inline_object_to_json(&child.obj, stacks)?);
          child_vals.push(serde_json::Value::Object(child_map));
        }
        let mut map = serde_json::Map::new();
        map.insert("type".into(), serde_json::json!("group"));
        map.insert("w".into(), serde_json::json!(w));
        map.insert("h".into(), serde_json::json!(h));
        if *float != Default::default() {
          map.insert("float".into(), serde_json::to_value(float)?);
        }
        map.insert("chW".into(), serde_json::json!(ch_w));
        map.insert("chH".into(), serde_json::json!(ch_h));
        map.insert("children".into(), serde_json::Value::Array(child_vals));
        if let Some(c) = canvas {
          map.insert("canvas".into(), serde_json::to_value(c)?);
        }
        Ok(serde_json::Value::Object(map))
      }
      InlineObject::Field {
        instr,
        result,
        locked,
        dirty,
        code,
        form,
      } => {
        let mut map = serde_json::Map::new();
        map.insert("type".into(), serde_json::json!("field"));
        map.insert("instr".into(), serde_json::json!(instr));
        if !result.is_empty() {
          map.insert("result".into(), serde_json::json!(result));
        }
        if *locked {
          map.insert("locked".into(), serde_json::json!(true));
        }
        if *dirty {
          map.insert("dirty".into(), serde_json::json!(true));
        }
        if *code {
          map.insert("code".into(), serde_json::json!(true));
        }
        if !form.is_empty() {
          map.insert("form".into(), serde_json::json!(form));
        }
        Ok(serde_json::Value::Object(map))
      }
      InlineObject::FieldStart { instr, locked, dirty } => {
        let pair_id = self.next_pair_id("field");
        stacks.fields.push(pair_id.clone());
        let mut map = serde_json::Map::new();
        map.insert("type".into(), serde_json::json!("fieldStart"));
        map.insert("pairId".into(), serde_json::json!(pair_id));
        map.insert("instr".into(), serde_json::json!(instr));
        if *locked {
          map.insert("locked".into(), serde_json::json!(true));
        }
        if *dirty {
          map.insert("dirty".into(), serde_json::json!(true));
        }
        Ok(serde_json::Value::Object(map))
      }
      InlineObject::FieldEnd => {
        let pair_id = stacks.fields.pop().unwrap_or_else(|| self.next_pair_id("field-orphan"));
        Ok(serde_json::json!({ "type": "fieldEnd", "pairId": pair_id }))
      }
      InlineObject::ControlStart { control } => {
        let pair_id = self.next_pair_id("control");
        stacks.controls.push(pair_id.clone());
        let control_val = self.serialize_content_control(control)?;
        Ok(serde_json::json!({
          "type": "controlStart",
          "pairId": pair_id,
          "control": control_val,
        }))
      }
      InlineObject::ControlEnd => {
        let pair_id = stacks
          .controls
          .pop()
          .unwrap_or_else(|| self.next_pair_id("control-orphan"));
        Ok(serde_json::json!({ "type": "controlEnd", "pairId": pair_id }))
      }
      InlineObject::NoteRef { kind, id, custom } => {
        let (note_kind, prefix) = match kind {
          NoteKind::Footnote => ("footnote", super::yjs_schema::FOOTNOTE_STORY_PREFIX),
          NoteKind::Endnote => ("endnote", super::yjs_schema::ENDNOTE_STORY_PREFIX),
        };
        let mut map = serde_json::Map::new();
        map.insert("type".into(), serde_json::json!("noteRef"));
        map.insert("noteKind".into(), serde_json::json!(note_kind));
        map.insert("storyId".into(), serde_json::json!(format!("{prefix}{id}")));
        if !custom.is_empty() {
          map.insert("custom".into(), serde_json::json!(custom));
        }
        Ok(serde_json::Value::Object(map))
      }
      InlineObject::BookmarkStart { name } => {
        let pair_id = self.next_pair_id("bookmark");
        stacks.bookmarks.entry(name.clone()).or_default().push(pair_id.clone());
        Ok(serde_json::json!({
          "type": "bookmarkStart",
          "pairId": pair_id,
          "name": name,
        }))
      }
      InlineObject::BookmarkEnd { name } => {
        let pair_id = stacks
          .bookmarks
          .get_mut(name)
          .and_then(Vec::pop)
          .unwrap_or_else(|| self.next_pair_id("bookmark-orphan"));
        Ok(serde_json::json!({
          "type": "bookmarkEnd",
          "pairId": pair_id,
          "name": name,
        }))
      }
      InlineObject::CommentStart { id } => {
        let pair_id = self.next_pair_id("comment");
        stacks.comments.entry(*id).or_default().push(pair_id.clone());
        let mut map = serde_json::Map::new();
        map.insert("type".into(), serde_json::json!("commentStart"));
        map.insert("pairId".into(), serde_json::json!(pair_id));
        map.insert("commentId".into(), serde_json::json!(id));
        if let Some(durable_id) = self.comment_durable_ids.get(id) {
          map.insert("textDocDurableId".into(), serde_json::json!(durable_id));
        }
        Ok(serde_json::Value::Object(map))
      }
      InlineObject::CommentEnd { id } => {
        let pair_id = stacks
          .comments
          .get_mut(id)
          .and_then(Vec::pop)
          .unwrap_or_else(|| self.next_pair_id("comment-orphan"));
        let mut map = serde_json::Map::new();
        map.insert("type".into(), serde_json::json!("commentEnd"));
        map.insert("pairId".into(), serde_json::json!(pair_id));
        map.insert("commentId".into(), serde_json::json!(id));
        if let Some(durable_id) = self.comment_durable_ids.get(id) {
          map.insert("textDocDurableId".into(), serde_json::json!(durable_id));
        }
        Ok(serde_json::Value::Object(map))
      }
      InlineObject::PermStart { id, group, editor } => {
        let pair_id = self.next_pair_id("perm");
        stacks.perms.entry(*id).or_default().push(pair_id.clone());
        let mut map = serde_json::Map::new();
        map.insert("type".into(), serde_json::json!("permStart"));
        map.insert("pairId".into(), serde_json::json!(pair_id));
        map.insert("permId".into(), serde_json::json!(id));
        if !group.is_empty() {
          map.insert("group".into(), serde_json::json!(group));
        }
        if !editor.is_empty() {
          map.insert("editor".into(), serde_json::json!(editor));
        }
        Ok(serde_json::Value::Object(map))
      }
      InlineObject::PermEnd { id } => {
        let pair_id = stacks
          .perms
          .get_mut(id)
          .and_then(Vec::pop)
          .unwrap_or_else(|| self.next_pair_id("perm-orphan"));
        Ok(serde_json::json!({
          "type": "permEnd",
          "pairId": pair_id,
          "permId": id,
        }))
      }
      InlineObject::Equation { linear, display, math } => {
        let mut map = serde_json::Map::new();
        map.insert("type".into(), serde_json::json!("equation"));
        map.insert("linear".into(), serde_json::json!(linear));
        if let Some(latex) = bounded_equation_latex(math, linear) {
          map.insert("latex".into(), serde_json::json!(latex));
        }
        if *display {
          map.insert("display".into(), serde_json::json!(true));
        }
        if !math.is_empty() {
          map.insert("math".into(), serde_json::to_value(math)?);
        }
        Ok(serde_json::Value::Object(map))
      }
      InlineObject::Ruby {
        base,
        ruby,
        align,
        size,
        raise,
        base_size,
        lang,
        props,
      } => {
        let mut map = serde_json::Map::new();
        map.insert("type".into(), serde_json::json!("ruby"));
        map.insert("base".into(), serde_json::json!(base));
        map.insert("ruby".into(), serde_json::json!(ruby));
        map.insert("align".into(), serde_json::to_value(align)?);
        map.insert("size".into(), serde_json::json!(size));
        map.insert("raise".into(), serde_json::json!(raise));
        if *base_size != 0.0 {
          map.insert("baseSize".into(), serde_json::json!(base_size));
        }
        if !lang.is_empty() {
          map.insert("lang".into(), serde_json::json!(lang));
        }
        if !props.is_empty() {
          let mut p_val = serde_json::to_value(props)?;
          rewrite_props_revision_refs(&mut p_val, self.rev_ids, &deterministic_rev_id);
          map.insert("props".into(), p_val);
        }
        Ok(serde_json::Value::Object(map))
      }
      InlineObject::PositionalTab {
        align,
        relative_to,
        leader,
      } => Ok(serde_json::json!({
        "type": "positionalTab",
        "align": align,
        "relativeTo": relative_to,
        "leader": leader,
      })),
      InlineObject::Opaque { format, xml, text } => {
        let mut map = serde_json::Map::new();
        map.insert("type".into(), serde_json::json!("opaque"));
        map.insert("format".into(), serde_json::json!(format));
        map.insert("xml".into(), serde_json::json!(xml));
        if !text.is_empty() {
          map.insert("text".into(), serde_json::json!(text));
        }
        Ok(serde_json::Value::Object(map))
      }
    }
  }

  fn serialize_content_control(
    &self,
    control: &craft_wordmodel::ContentControl,
  ) -> Result<serde_json::Value, TextDocSeedError> {
    let mut val = serde_json::to_value(control)?;
    if let Some(run_props) = val.get_mut("runProps") {
      rewrite_props_revision_refs(run_props, self.rev_ids, &deterministic_rev_id);
    }
    Ok(val)
  }

  fn serialize_control_wrap(&self, wrap: &craft_wordmodel::ControlWrap) -> Result<serde_json::Value, TextDocSeedError> {
    let open: Vec<serde_json::Value> = wrap
      .open
      .iter()
      .map(|c| self.serialize_content_control(c))
      .collect::<Result<_, _>>()?;
    Ok(serde_json::json!({
      "open": open,
      "close": wrap.close,
    }))
  }
}

#[cfg(test)]
mod tests {
  use super::super::yjs_schema::{TEXT_DOC_ROOT_KEY, TEXT_DOC_SCHEMA_VERSION};
  use super::*;
  use craft_wordmodel::control::{ContentControl, ControlKind, ControlLock, ControlWrap};
  use craft_wordmodel::graphic::{Embedded, EmbeddedRef, Graphic, GraphicKind};
  use craft_wordmodel::numbering::{AbstractNum, Level, Num, Numbering};
  use craft_wordmodel::para::{Float, GroupChild, InlineObject, NoteKind, PTabAlign, PTabBase, RubyAlign, ShapeKind};
  use craft_wordmodel::props::{
    Align, CharProps, NumChange, ParaProps, PropChange, Rgb, RowProps, TabLeader, TableProps, TextColor, VMerge,
  };
  use craft_wordmodel::section::{HeaderSet, SectionProps, SectionStart};
  use craft_wordmodel::{
    Cell, CoreProps, CustomProp, NoteSeparators, Part, PartKind, Revision, RevisionKind, Row, Run, Source, TextBody,
  };
  use sha2::Digest;
  use std::collections::BTreeMap;
  use std::path::PathBuf;
  use yrs::updates::decoder::DecodeLimits;
  use yrs::{Map, Out, ReadTxn, Transact, Update};

  fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../build/fixtures/contracts/text-doc")
  }

  fn complex_docx_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../build/fixtures/office/complex-multipage-fidelity.docx")
  }

  fn update_golden() -> bool {
    std::env::var_os("UPDATE_TEXT_DOC_GOLDEN_FIXTURES").is_some()
  }

  fn build_rich_features_doc() -> (Document, TextDocYjsSeedOptions) {
    let mut doc = Document::new();
    doc.core = CoreProps {
      title: "Golden Interop Contract".into(),
      creator: "Daniel Scharf".into(),
      subject: "TextDoc Yjs Schema".into(),
      revision: 3,
      ..Default::default()
    };
    doc.custom_props = vec![CustomProp {
      name: "ContractVersion".into(),
      kind: "lpwstr".into(),
      value: "v1".into(),
      link_target: None,
      odf_user_field: false,
    }];
    doc.sources = vec![Source {
      tag: "ECMA376".into(),
      kind: "standard".into(),
      title: "Office Open XML".into(),
      year: "2016".into(),
      ..Default::default()
    }];
    doc.settings.track_changes = true;
    doc.settings.even_odd_headers = true;
    doc.settings.remove_personal_info = false;

    // Numbering with preserved nsid
    let mut abs = AbstractNum {
      id: 1,
      name: Some("ContractList".into()),
      levels: vec![Level::default()],
      nsid: Some("1A2B3C4D".into()),
      tmpl: Some("AABBCCDD".into()),
      multi_level_type: Some("multilevel".into()),
      restart_after_section_break: true,
      ..Default::default()
    };
    abs.levels[0].text = "%1.".into();
    doc.numbering = Arc::new(Numbering {
      abstracts: vec![abs],
      nums: vec![Num {
        id: 1,
        abstract_id: 1,
        start_overrides: vec![(0, 1)],
        level_overrides: Vec::new(),
      }],
    });

    // Revisions: Insert, Delete, Format, Move pair
    doc.revisions = vec![
      Revision::new(RevisionKind::Insert, "Alice", "2026-12-30T10:00:00Z"),
      Revision::new(RevisionKind::Delete, "Bob", "2026-12-30T10:05:00Z"),
      Revision::new(RevisionKind::Format, "Alice", "2026-12-30T10:06:00Z"),
      Revision {
        kind: RevisionKind::Insert,
        author: "Carol".into(),
        date: "2026-12-30T10:07:00Z".into(),
        move_name: Some("move-block-1".into()),
        date_utc: Some("2026-12-30T10:07:00Z".into()),
      },
    ];

    doc.comments.insert(
      1,
      craft_wordmodel::Comment {
        author: "Reviewer".into(),
        initials: "RV".into(),
        date: "2026-12-30T09:00:00Z".into(),
        parent: None,
        resolved: false,
        part: 99,
        durable_id: Some("CAFEBABE".into()),
        date_utc: Some("2026-12-30T09:00:00Z".into()),
      },
    );

    // Media + SVG pointer + OLE + Graphic
    doc
      .media
      .insert("image1.png".into(), Arc::new(vec![0x89, 0x50, 0x4E, 0x47]));
    doc.media.insert("image1.svg".into(), Arc::new(b"<svg/>".to_vec()));
    doc.svg_images.insert("image1.png".into(), "image1.svg".into());

    // Parts: header(1), footer(2), footnote(3), endnote(4), textbox(5), textbox(6)
    doc.parts.insert(
      1,
      Part {
        kind: PartKind::Header,
        blocks: vec![craft_wordmodel::para_block(Paragraph::with_text(
          "Confidential Header",
          CharProps::default(),
        ))],
        body: TextBody::default(),
      },
    );
    doc.parts.insert(
      2,
      Part {
        kind: PartKind::Footer,
        blocks: vec![craft_wordmodel::para_block(Paragraph::with_text(
          "Page Footer",
          CharProps::default(),
        ))],
        body: TextBody::default(),
      },
    );
    doc.parts.insert(
      3,
      Part {
        kind: PartKind::Footnote,
        blocks: vec![craft_wordmodel::para_block(Paragraph::with_text(
          "Footnote body text.",
          CharProps::default(),
        ))],
        body: TextBody::default(),
      },
    );
    doc.parts.insert(
      4,
      Part {
        kind: PartKind::Endnote,
        blocks: vec![craft_wordmodel::para_block(Paragraph::with_text(
          "Endnote body text.",
          CharProps::default(),
        ))],
        body: TextBody::default(),
      },
    );
    doc.parts.insert(
      6,
      Part {
        kind: PartKind::TextBox,
        blocks: vec![craft_wordmodel::para_block(Paragraph::with_text(
          "Linked textbox overflow.",
          CharProps::default(),
        ))],
        body: TextBody::default(),
      },
    );
    doc.parts.insert(
      5,
      Part {
        kind: PartKind::TextBox,
        blocks: vec![craft_wordmodel::para_block(Paragraph::with_text(
          "Primary textbox content.",
          CharProps::default(),
        ))],
        body: TextBody {
          next: Some(6),
          auto_fit: true,
          ..Default::default()
        },
      },
    );

    doc.footnote_separators = NoteSeparators {
      separator: Some(vec![craft_wordmodel::para_block(Paragraph {
        text: OBJ.to_string(),
        runs: vec![Run {
          len: OBJ.len_utf8(),
          props: CharProps::default(),
        }],
        objects: vec![InlineObject::note_separator(false)],
        ..Paragraph::new()
      })]),
      continuation_separator: None,
      continuation_notice: None,
    };

    // Section 1 (portrait) + Section 2 (landscape)
    let mut sect1 = SectionProps {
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
    sect1.start = SectionStart::NextPage;
    doc.last_section = SectionProps {
      landscape: true,
      page_w: 792.0,
      page_h: 612.0,
      ..Default::default()
    };

    // Paragraph 1: rich runs + tracked insert/delete/format + all 5 marker pairs + inline objects + page/column break
    let ole = Arc::new(Embedded {
      xml: "<w:object><v:shape/></w:object>".into(),
      refs: vec![EmbeddedRef {
        id: "rId5".into(),
        kind: "http://schemas.openxmlformats.org/officeDocument/2006/relationships/oleObject".into(),
        target: "word/embeddings/oleObject1.bin".into(),
        external: false,
      }],
    });
    let graphic = Arc::new(Graphic {
      kind: GraphicKind::Chart,
      w: 200.0,
      h: 120.0,
      source: Some(Arc::new(Embedded {
        xml: "<a:graphic/>".into(),
        refs: vec![EmbeddedRef {
          id: "rId6".into(),
          kind: "http://schemas.openxmlformats.org/officeDocument/2006/relationships/chart".into(),
          target: "word/charts/chart1.xml".into(),
          external: false,
        }],
      })),
      ..Default::default()
    });

    let objects_p1 = vec![
      InlineObject::CommentStart { id: 1 },
      InlineObject::BookmarkStart {
        name: "bm_intro".into(),
      },
      InlineObject::PermStart {
        id: 10,
        group: "everyone".into(),
        editor: String::new(),
      },
      InlineObject::FieldStart {
        instr: "TOC \\o \"1-3\"".into(),
        locked: false,
        dirty: true,
      },
      InlineObject::ControlStart {
        control: Box::new(ContentControl {
          id: Some(42),
          tag: "clause".into(),
          title: "Clause".into(),
          lock: ControlLock::Unlocked,
          kind: ControlKind::RichText,
          ..Default::default()
        }),
      },
      InlineObject::Image {
        media: "image1.png".into(),
        w: 160.0,
        h: 90.0,
        alt: "Chart fallback".into(),
        float: Float::default(),
        crop: [0.0; 4],
        fx: Default::default(),
        ole: Some(ole),
      },
      InlineObject::Graphic {
        w: 200.0,
        h: 120.0,
        alt: "Sales chart".into(),
        float: Float::default(),
        graphic,
      },
      InlineObject::Shape {
        kind: ShapeKind::TextBox,
        w: 180.0,
        h: 80.0,
        fill: None,
        stroke: Some(Rgb(0, 0, 0)),
        stroke_width: 1.0,
        float: Float::default(),
        story: Some(5),
        freeform: None,
        effects: Default::default(),
        extra: Default::default(),
      },
      InlineObject::Group {
        w: 100.0,
        h: 60.0,
        float: Float::default(),
        ch_w: 100.0,
        ch_h: 60.0,
        children: vec![GroupChild {
          x: 10.0,
          y: 5.0,
          link: Some("https://example.org/group-member".into()),
          obj: InlineObject::Image {
            media: "group_img.png".into(),
            w: 40.0,
            h: 40.0,
            alt: "Nested group image".into(),
            float: Float::default(),
            crop: [0.0; 4],
            fx: Default::default(),
            ole: None,
          },
        }],
        canvas: None,
      },
      InlineObject::Equation {
        linear: "E=mc^2".into(),
        display: false,
        math: Default::default(),
      },
      InlineObject::Field {
        instr: "PAGE".into(),
        result: "1".into(),
        locked: false,
        dirty: false,
        code: false,
        form: String::new(),
      },
      InlineObject::PositionalTab {
        align: PTabAlign::Right,
        relative_to: PTabBase::Margin,
        leader: TabLeader::Dot,
      },
      InlineObject::Ruby {
        base: "漢".into(),
        ruby: "かん".into(),
        align: RubyAlign::Center,
        size: 6.0,
        raise: 10.0,
        base_size: 11.0,
        lang: "ja-JP".into(),
        props: Box::new(CharProps::default()),
      },
      InlineObject::NoteRef {
        kind: NoteKind::Footnote,
        id: 3,
        custom: String::new(),
      },
      InlineObject::NoteRef {
        kind: NoteKind::Endnote,
        id: 4,
        custom: String::new(),
      },
      InlineObject::ControlEnd,
      InlineObject::FieldEnd,
      InlineObject::PermEnd { id: 10 },
      InlineObject::BookmarkEnd {
        name: "bm_intro".into(),
      },
      InlineObject::CommentEnd { id: 1 },
    ];

    let mut p1_text = String::new();
    let mut p1_runs = Vec::new();
    // First 5 markers
    for _ in 0..5 {
      p1_text.push(OBJ);
    }
    let marker_len = 5 * OBJ.len_utf8();
    p1_runs.push(Run {
      len: marker_len,
      props: CharProps::default(),
    });
    let s_ins = "Inserted ";
    p1_text.push_str(s_ins);
    p1_runs.push(Run {
      len: s_ins.len(),
      props: CharProps {
        bold: Some(true),
        color: Some(TextColor::Rgb(Rgb(0x15, 0x60, 0x82))),
        ins: Some(0),
        ..Default::default()
      },
    });
    let s_del = "Deleted ";
    p1_text.push_str(s_del);
    p1_runs.push(Run {
      len: s_del.len(),
      props: CharProps {
        del: Some(1),
        ..Default::default()
      },
    });
    let s_fmt = "Formatted";
    p1_text.push_str(s_fmt);
    p1_runs.push(Run {
      len: s_fmt.len(),
      props: CharProps {
        italic: Some(true),
        fmt_change: PropChange::boxed(
          2,
          CharProps {
            italic: Some(false),
            ..Default::default()
          },
        ),
        ..Default::default()
      },
    });
    // Remaining 15 objects + page break + column break
    let mut obj_tail = String::new();
    for _ in 5..objects_p1.len() {
      obj_tail.push(OBJ);
    }
    obj_tail.push(PAGE_BREAK);
    obj_tail.push(COLUMN_BREAK);
    p1_text.push_str(&obj_tail);
    p1_runs.push(Run {
      len: obj_tail.len(),
      props: CharProps::default(),
    });

    let p1 = Paragraph {
      text: p1_text,
      runs: p1_runs,
      props: ParaProps {
        style: Some("Heading1".into()),
        align: Some(Align::Left),
        num_change: Some(Box::new(NumChange {
          rev: 0,
          original: "1.".into(),
        })),
        fmt_change: PropChange::boxed(
          2,
          ParaProps {
            align: Some(Align::Center),
            ..Default::default()
          },
        ),
        ..Default::default()
      },
      mark: CharProps {
        ins: Some(3),
        ..Default::default()
      },
      objects: objects_p1,
      section: Some(Box::new(sect1)),
      ..Paragraph::new()
    };

    // Merged + nested Table
    let nested_table = Table::new(1, 2, 140.0);
    let mut row0_cell0 = Cell::with_text("Merged Header");
    row0_cell0.props.span = 2;
    row0_cell0.props.vmerge = VMerge::Restart;
    let mut row0_cell2 = Cell::with_text("Col3");
    row0_cell2.props.vmerge = VMerge::Restart;

    let mut row1_cell0 = Cell::empty();
    row1_cell0.props.vmerge = VMerge::Continue;
    row1_cell0.blocks = vec![
      Arc::new(Block::Table(nested_table)),
      craft_wordmodel::para_block(Paragraph::with_text("AfterNested", CharProps::default())),
    ];
    let row1_cell1 = Cell::with_text("B2");
    let mut row1_cell2 = Cell::with_text("C2-cont");
    row1_cell2.props.vmerge = VMerge::Continue;

    let table = Table {
      props: TableProps {
        style: Some("TableGrid".into()),
        fixed: true,
        ..Default::default()
      },
      grid: vec![120.0, 120.0, 120.0],
      rows: vec![
        Row {
          props: RowProps {
            header: true,
            cant_split: true,
            ..Default::default()
          },
          cells: vec![row0_cell0, row0_cell2],
          controls: ControlWrap::default(),
        },
        Row {
          props: RowProps {
            del: Some(1),
            ..Default::default()
          },
          cells: vec![row1_cell0, row1_cell1, row1_cell2],
          controls: ControlWrap::default(),
        },
      ],
      controls: ControlWrap {
        open: vec![ContentControl {
          tag: "tblWrap".into(),
          title: "Table Wrapper".into(),
          ..Default::default()
        }],
        close: 1,
      },
    };

    doc.body = vec![
      craft_wordmodel::para_block(p1),
      Arc::new(Block::Table(table)),
      craft_wordmodel::para_block(Paragraph::with_text("Trailing Section 2", CharProps::default())),
    ];

    let mut opts = TextDocYjsSeedOptions::default();
    opts.media_blob_keys.insert("image1.png".into(), "blob-img-01".into());
    opts
      .media_blob_keys
      .insert("group_img.png".into(), "blob-img-group".into());
    opts.svg_blob_keys.insert("image1.svg".into(), "blob-svg-01".into());

    (doc, opts)
  }

  fn build_100_page_docx_bytes() -> Vec<u8> {
    let mut doc = Document::new();
    let mut body = Vec::with_capacity(600);
    for page in 0..100 {
      let heading = Paragraph {
        text: format!("Section Heading {page}"),
        runs: vec![Run {
          len: format!("Section Heading {page}").len(),
          props: CharProps {
            bold: Some(true),
            size: Some(14.0),
            ..Default::default()
          },
        }],
        props: ParaProps {
          style: Some("Heading1".into()),
          page_break_before: Some(page > 0),
          ..Default::default()
        },
        ..Paragraph::new()
      };
      body.push(craft_wordmodel::para_block(heading));

      for para_idx in 0..4 {
        let text = format!(
          "Page {page} paragraph {para_idx}: collaborative text document corpus stress validation with formatting and deterministic Yjs seeding."
        );
        body.push(craft_wordmodel::para_block(Paragraph::with_text(
          &text,
          CharProps {
            font: Some("Carlito".into()),
            size: Some(11.0),
            ..Default::default()
          },
        )));
      }

      if page % 5 == 0 {
        body.push(Arc::new(Block::Table(Table::new(2, 3, 450.0))));
      }
    }
    doc.body = body;
    doc.parts.insert(
      1,
      Part {
        kind: PartKind::Header,
        blocks: vec![craft_wordmodel::para_block(Paragraph::with_text(
          "100-Page Corpus Header",
          CharProps::default(),
        ))],
        body: TextBody::default(),
      },
    );
    doc.last_section.headers.default = Some(1);
    craft_docx::write(&doc).expect("write 100-page docx")
  }

  fn inspect_seeded_expectations(name: &str, seeded: &SeededTextDocYjs, workspace: Uuid) -> serde_json::Value {
    let extracted =
      yjs::text_doc_guard::extract_text_doc_blocks(&seeded.initial_yjs_update).expect("extract seeded blocks");
    let blob_keys = yjs::document_blob_keys(workspace, &seeded.initial_yjs_update).expect("extract blob keys");

    let doc = Doc::new();
    let update = Update::decode_v1_with_limits(
      &seeded.initial_yjs_update,
      &DecodeLimits::default().with_reject_trailing_bytes(true),
    )
    .expect("strict decode limits");
    doc.transact_mut().apply_update(update).expect("apply seeded update");

    let txn = doc.transact();
    let root = txn.get_map(TEXT_DOC_ROOT_KEY).expect("root");
    let mut story_ids = Vec::new();
    if let Some(Out::YMap(stories)) = root.get(&txn, "stories") {
      for (k, _) in stories.iter(&txn) {
        story_ids.push(k.to_string());
      }
    }
    story_ids.sort();

    let mut revision_ids = Vec::new();
    if let Some(Out::YMap(revisions)) = root.get(&txn, "revisions") {
      for (k, _) in revisions.iter(&txn) {
        revision_ids.push(k.to_string());
      }
    }
    revision_ids.sort();

    let mut marker_pairs: BTreeMap<String, Vec<String>> = BTreeMap::new();
    if let Some(Out::YMap(objects)) = root.get(&txn, "objects") {
      for (_, obj_out) in objects.iter(&txn) {
        if let Out::YMap(obj_map) = obj_out {
          let typ = match obj_map.get(&txn, "type") {
            Some(Out::Any(Any::String(s))) => s.to_string(),
            _ => continue,
          };
          if let Some(Out::Any(Any::String(pair_id))) = obj_map.get(&txn, "pairId") {
            marker_pairs.entry(typ).or_default().push(pair_id.to_string());
          }
        }
      }
    }
    for vals in marker_pairs.values_mut() {
      vals.sort();
    }

    let relative_blob_keys: Vec<String> = blob_keys
      .iter()
      .map(|k| k.strip_prefix(&format!("{workspace}/")).unwrap_or(k).to_string())
      .collect();

    serde_json::json!({
      "fixture": name,
      "schemaVersion": TEXT_DOC_SCHEMA_VERSION,
      "updateBytes": seeded.initial_yjs_update.len(),
      "withinMaxUpdateBytes": seeded.initial_yjs_update.len() <= DEFAULT_EXTERNAL_UPDATE_MAX_BYTES,
      "storyCount": seeded.story_count,
      "blockCount": seeded.block_count,
      "objectCount": seeded.object_count,
      "revisionCount": seeded.revision_count,
      "storyIds": story_ids,
      "revisionIds": revision_ids,
      "markerPairs": marker_pairs,
      "relativeBlobKeys": relative_blob_keys,
      "opaqueRefs": seeded.opaque_refs.iter().collect::<Vec<_>>(),
      "oleRefs": seeded.ole_refs.iter().collect::<Vec<_>>(),
      "referencedMediaKeys": seeded.referenced_media_keys.iter().collect::<Vec<_>>(),
      "extractedBlockCount": extracted.blocks.len(),
      "bodyPlainTextSha256": hex::encode(sha2::Sha256::digest(extracted.body_plain_text.as_bytes())),
      "bodyFinalTextSha256": hex::encode(sha2::Sha256::digest(extracted.body_final_text.as_bytes())),
    })
  }

  fn write_or_verify_fixture(name: &str, seeded: &SeededTextDocYjs) {
    let dir = fixtures_dir();
    let yjs_path = dir.join(format!("{name}.yjs"));
    let json_path = dir.join(format!("{name}.json"));
    let ws = Uuid::nil();
    let actual_json = inspect_seeded_expectations(name, seeded, ws);

    if update_golden() {
      std::fs::create_dir_all(&dir).expect("create golden fixtures dir");
      std::fs::write(&yjs_path, &seeded.initial_yjs_update).expect("write golden .yjs");
      std::fs::write(
        &json_path,
        format!("{}\n", serde_json::to_string_pretty(&actual_json).unwrap()),
      )
      .expect("write golden .json");
      return;
    }

    let checked_in_yjs =
      std::fs::read(&yjs_path).unwrap_or_else(|e| panic!("missing golden fixture {}: {e}", yjs_path.display()));
    assert!(checked_in_yjs.len() <= DEFAULT_EXTERNAL_UPDATE_MAX_BYTES);
    yjs::text_doc_guard::validate_text_doc_bytes(&checked_in_yjs).expect("checked-in golden .yjs must validate");

    let checked_in_json: serde_json::Value = serde_json::from_str(
      &std::fs::read_to_string(&json_path)
        .unwrap_or_else(|e| panic!("missing golden json {}: {e}", json_path.display())),
    )
    .expect("parse golden json");

    // Verify checked-in .yjs matches checked-in .json expectations, and fresh seed matches semantically.
    for key in [
      "fixture",
      "schemaVersion",
      "storyCount",
      "blockCount",
      "objectCount",
      "revisionCount",
      "storyIds",
      "revisionIds",
      "markerPairs",
      "relativeBlobKeys",
      "opaqueRefs",
      "oleRefs",
      "referencedMediaKeys",
      "extractedBlockCount",
      "bodyPlainTextSha256",
      "bodyFinalTextSha256",
    ] {
      assert_eq!(
        actual_json.get(key),
        checked_in_json.get(key),
        "golden mismatch on {name}.{key}"
      );
    }

    // Verify native restore_document_snapshot works directly against checked-in golden .yjs!
    let restore_delta = yjs::restore_document_snapshot(&[], &checked_in_yjs)
      .expect("restore_document_snapshot works on checked-in golden .yjs");
    yjs::text_doc_guard::validate_text_doc_bytes(&restore_delta).expect("restored golden snapshot passes guard");
  }

  #[test]
  fn golden_complex_fidelity_fixture_roundtrips_and_validates() {
    let docx_bytes = std::fs::read(complex_docx_path()).expect("read complex-multipage-fidelity.docx");
    let text_doc = craft_docx::read(&docx_bytes).expect("parse complex docx");
    let seeded = seed_text_doc_yjs(&text_doc).expect("seed complex docx");
    assert!(seeded.block_count > 10);
    assert!(seeded.initial_yjs_update.len() <= DEFAULT_EXTERNAL_UPDATE_MAX_BYTES);
    write_or_verify_fixture("complex-fidelity", &seeded);
  }

  #[test]
  fn golden_rich_features_fixture_covers_all_schema_constructs() {
    let (text_doc, opts) = build_rich_features_doc();
    let seeded = seed_text_doc_yjs_with_options(&text_doc, &opts).expect("seed rich features");
    assert_eq!(seeded.revision_count, 4);
    assert!(!seeded.opaque_refs.is_empty());
    assert!(!seeded.ole_refs.is_empty());

    let extracted =
      yjs::text_doc_guard::extract_text_doc_blocks(&seeded.initial_yjs_update).expect("extract rich features");
    assert!(extracted.body_plain_text.contains("Deleted "));
    assert!(!extracted.body_final_text.contains("Deleted "));
    assert!(extracted.body_plain_text.contains("AfterNested"));
    assert!(!extracted.body_final_text.contains("AfterNested"));
    assert!(extracted.all_stories_plain_text.contains("Confidential Header"));
    assert!(extracted.all_stories_plain_text.contains("Footnote body text."));
    assert!(extracted.all_stories_plain_text.contains("Primary textbox content."));

    let ws = Uuid::new_v4();
    let mut blob_keys = yjs::document_blob_keys(ws, &seeded.initial_yjs_update).expect("blob keys");
    blob_keys.sort();
    assert_eq!(
      blob_keys,
      vec![
        format!("{ws}/blob-img-01"),
        format!("{ws}/blob-img-group"),
        format!("{ws}/blob-svg-01"),
      ]
    );

    // Verify meta.numbering.abstracts emits frozen camelCase keys.
    {
      let ydoc = Doc::new();
      let update = Update::decode_v1_with_limits(
        &seeded.initial_yjs_update,
        &DecodeLimits::default().with_reject_trailing_bytes(true),
      )
      .expect("decode rich-features update");
      ydoc
        .transact_mut()
        .apply_update(update)
        .expect("apply rich-features update");
      let txn = ydoc.transact();
      let root = txn.get_map(TEXT_DOC_ROOT_KEY).expect("root");
      let Some(Out::YMap(meta)) = root.get(&txn, "meta") else {
        panic!("missing meta")
      };
      let Some(Out::Any(Any::Map(numbering))) = meta.get(&txn, "numbering") else {
        panic!("missing meta.numbering")
      };
      let Some(Any::Array(abstracts)) = numbering.get("abstracts") else {
        panic!("missing meta.numbering.abstracts")
      };
      let Some(Any::Map(abs0)) = abstracts.first() else {
        panic!("missing abstracts[0]")
      };
      assert_eq!(abs0.get("multiLevelType"), Some(&Any::String("multilevel".into())));
      assert_eq!(abs0.get("restartAfterSectionBreak"), Some(&Any::Bool(true)));
      assert!(!abs0.contains_key("multi_level_type"));
      assert!(!abs0.contains_key("restart_after_section_break"));
    }

    write_or_verify_fixture("rich-features", &seeded);
  }

  #[test]
  fn golden_100_page_docx_seed_respects_decode_limits_and_32_mib_cap() {
    let docx_bytes = build_100_page_docx_bytes();
    let text_doc = craft_docx::read_with_limits(&docx_bytes, None, 16 * 1024 * 1024, 64 * 1024 * 1024, 500_000)
      .expect("read 100-page docx with limits");
    let seeded = seed_text_doc_yjs(&text_doc).expect("seed 100-page docx");
    assert!(
      seeded.block_count >= 520,
      "expected >= 520 blocks, got {}",
      seeded.block_count
    );
    assert!(
      seeded.initial_yjs_update.len() < DEFAULT_EXTERNAL_UPDATE_MAX_BYTES,
      "100-page seed {} bytes must stay well below 32 MiB",
      seeded.initial_yjs_update.len()
    );
    write_or_verify_fixture("hundred-page-stress", &seeded);
  }

  #[test]
  fn cross_cell_comment_and_bookmark_share_pair_id() {
    let mut start_text = String::new();
    start_text.push(OBJ);
    start_text.push(OBJ);
    start_text.push_str("Start");
    let start_para = Paragraph {
      text: start_text.clone(),
      runs: vec![Run {
        len: start_text.len(),
        props: CharProps::default(),
      }],
      objects: vec![
        InlineObject::CommentStart { id: 7 },
        InlineObject::BookmarkStart {
          name: "bm_cross_cell".into(),
        },
      ],
      ..Paragraph::new()
    };

    let mut end_text = String::from("End");
    end_text.push(OBJ);
    end_text.push(OBJ);
    let end_para = Paragraph {
      text: end_text.clone(),
      runs: vec![Run {
        len: end_text.len(),
        props: CharProps::default(),
      }],
      objects: vec![
        InlineObject::BookmarkEnd {
          name: "bm_cross_cell".into(),
        },
        InlineObject::CommentEnd { id: 7 },
      ],
      ..Paragraph::new()
    };

    let mut cell0 = Cell::empty();
    cell0.blocks = vec![craft_wordmodel::para_block(start_para)];
    let mut cell1 = Cell::empty();
    cell1.blocks = vec![craft_wordmodel::para_block(end_para)];

    let mut table = Table::new(1, 2, 300.0);
    table.rows[0].cells = vec![cell0, cell1];

    let mut doc = Document::new();
    doc.body = vec![Arc::new(Block::Table(table))];

    let seeded = seed_text_doc_yjs(&doc).expect("seed cross-cell markers");
    let inspected = inspect_seeded_expectations("cross-cell", &seeded, Uuid::new_v4());
    let marker_pairs = inspected["markerPairs"].as_object().expect("markerPairs map");
    assert_eq!(marker_pairs.get("commentStart"), marker_pairs.get("commentEnd"));
    assert_eq!(marker_pairs.get("bookmarkStart"), marker_pairs.get("bookmarkEnd"));
    assert_eq!(marker_pairs["commentStart"].as_array().map(Vec::len), Some(1));
    assert_eq!(marker_pairs["bookmarkStart"].as_array().map(Vec::len), Some(1));
  }

  #[test]
  fn reject_oversized_text_above_32_mib_cap() {
    let big = "x".repeat(DEFAULT_EXTERNAL_UPDATE_MAX_BYTES + 1024);
    let doc = Document::from_text(&big);
    let err = seed_text_doc_yjs(&doc).expect_err("must reject > 32 MiB seed");
    assert!(matches!(err, TextDocSeedError::ExceedsMaxUpdateBytes { .. }));
  }
}
