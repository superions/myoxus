// SPDX-FileCopyrightText: 2026 Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Canonical in-place CRDT mutation engine for Virgultum Edgeless presentation decks.
//!
//! Every mutation decodes the live Yjs document state into a [`yrs::Doc`], captures its
//! [`StateVector`] before mutating, applies surgical CRDT operations in-place without ever
//! recreating the document from scratch, resynchronizes 1-based visible `slide-number`
//! elements, and emits ONLY the incremental `encode_diff_v1` delta alongside deterministic
//! operation receipts.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use tracing::instrument;
use yrs::types::text::YChange;
use yrs::updates::decoder::Decode;
use yrs::{Any, Array, Doc, GetString, Map, OffsetKind, Out, ReadTxn, Text, Transact, Update};

use super::edgeless::{
  DeckRole, EdgelessBound, EdgelessBpmnSpec, EdgelessCodeSpec, EdgelessConnectorEndpoint, EdgelessConnectorSpec,
  EdgelessImageSpec, EdgelessLatexSpec, EdgelessMermaidSpec, EdgelessRichBlock, EdgelessShapeSpec,
  EdgelessSurfaceTextSpec, EdgelessTextSpec, PresentationDeckMeta, SlideTransition, alloc_id_from, create_block,
  endpoint_to_any, map_bool, map_f64, map_string, out_to_json, read_edgeless_deck_from_doc, read_text_or_string,
  surface_elements_map, write_bpmn_block, write_code_block, write_latex_block, write_mermaid_block, write_rich_block,
};
use super::order_key::{generate_base_key_between, generate_order_key_between};
use super::portable_snapshot::{NATIVE_BOXED_MARKER, insert_snapshot_value};
use super::references::resolve_flavour;

/// Default horizontal gap between consecutive slides on the Edgeless canvas (world points).
pub const FRAME_HORIZONTAL_GAP: f64 = 160.0;

/// Hard upper bound on operations in one atomic [`apply_edgeless_mutations`] batch.
pub const MAX_EDGELESS_MUTATION_OPS: usize = 32;

/// Errors returned while validating or applying in-place Edgeless CRDT mutations.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum EdgelessMutationError {
  #[error("invalid Yjs update payload: {0}")]
  InvalidUpdate(String),

  #[error("presentation snapshot is missing its page or surface block")]
  MissingPageOrSurface,

  #[error("slide frame '{0}' was not found")]
  FrameNotFound(String),

  #[error("slide element '{0}' was not found")]
  ElementNotFound(String),

  #[error("invalid presentation mutation: {0}")]
  InvalidOperation(String),

  #[error("mutation batch must contain at least one operation")]
  EmptyBatch,

  #[error("mutation batch contains {count} operations, exceeding the limit of {max}")]
  TooManyOperations { count: usize, max: usize },
}

/// Deterministic receipt emitted for each operation in an [`apply_edgeless_mutations`] batch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EdgelessMutationReceipt {
  pub op_index: usize,
  pub kind: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub frame_id: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub element_id: Option<String>,
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub affected_ids: Vec<String>,
}

/// Result of applying a batch of in-place Edgeless CRDT mutations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EdgelessMutationOutput {
  /// Strictly incremental Yjs v1 diff computed against the pre-mutation state vector.
  pub update: Vec<u8>,
  pub receipts: Vec<EdgelessMutationReceipt>,
  pub created_frame_ids: Vec<String>,
  pub updated_frame_ids: Vec<String>,
  pub deleted_frame_ids: Vec<String>,
  pub created_element_ids: Vec<String>,
  pub updated_element_ids: Vec<String>,
  pub deleted_element_ids: Vec<String>,
  pub slide_count: usize,
}

/// Typed input element accepted by [`EdgelessMutation::AddElement`],
/// [`EdgelessMutation::AddSlide`], and [`EdgelessMutation::ApplyTemplateLayers`].
#[derive(Debug, Clone, PartialEq)]
pub enum EdgelessSlideElementInput {
  EdgelessText(EdgelessTextSpec),
  Image(EdgelessImageSpec),
  Shape(EdgelessShapeSpec),
  SurfaceText(EdgelessSurfaceTextSpec),
  Connector(EdgelessConnectorSpec),
  Code(EdgelessCodeSpec),
  Latex(EdgelessLatexSpec),
  Mermaid(EdgelessMermaidSpec),
  Bpmn(EdgelessBpmnSpec),
}

/// Surgical in-place patch for an existing block or surface element.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EdgelessElementPatch {
  pub bound: Option<EdgelessBound>,
  /// When `true` (default), `bound` and unattached connector endpoints are interpreted relative
  /// to the owning slide frame's top-left origin.
  pub relative_to_slide: bool,
  pub text: Option<String>,
  pub blocks: Option<Vec<EdgelessRichBlock>>,
  pub color: Option<String>,
  pub fill_color: Option<String>,
  pub filled: Option<bool>,
  pub stroke_color: Option<String>,
  pub stroke_width: Option<f64>,
  pub stroke_style: Option<String>,
  pub opacity: Option<f64>,
  pub radius: Option<f64>,
  pub rotate: Option<f64>,
  pub scale: Option<f64>,
  pub font_family: Option<String>,
  pub font_size: Option<f64>,
  pub font_weight: Option<String>,
  pub font_style: Option<String>,
  pub text_align: Option<String>,
  pub text_vertical_align: Option<String>,
  pub has_max_width: Option<bool>,
  pub shape_type: Option<String>,
  pub contour: Option<Vec<[f64; 2]>>,
  pub source_id: Option<String>,
  pub caption: Option<String>,
  pub language: Option<Option<String>>,
  pub wrap: Option<bool>,
  pub preview: Option<Option<bool>>,
  pub line_number: Option<Option<bool>>,
  pub latex: Option<String>,
  pub mermaid_source: Option<String>,
  pub title: Option<String>,
  pub diagram_type: Option<Option<String>>,
  pub display_mode: Option<String>,
  pub template_id: Option<Option<String>>,
  pub bpmn_xml: Option<String>,
  pub source: Option<EdgelessConnectorEndpoint>,
  pub target: Option<EdgelessConnectorEndpoint>,
  pub mode: Option<u8>,
  pub rough: Option<bool>,
  pub front_endpoint_style: Option<String>,
  pub rear_endpoint_style: Option<String>,
  pub locked_by_self: Option<bool>,
  pub deck_role: Option<Option<DeckRole>>,
  pub morph_key: Option<Option<String>>,
  pub index: Option<String>,
}

/// Per-frame layer replacement plan for [`EdgelessMutation::ApplyTemplateLayers`].
#[derive(Debug, Clone, PartialEq)]
pub struct TemplateFrameLayerUpdate {
  pub frame_id: String,
  pub slide_layout: Option<String>,
  pub background: Option<String>,
  /// Replacement underlay elements (`master-backdrop`, `master-chrome`), expressed in slide-local
  /// coordinates and stamped strictly below retained user elements.
  pub new_underlay_elements: Vec<EdgelessSlideElementInput>,
  /// Replacement overlay elements (`slide-number`), expressed in slide-local coordinates and
  /// stamped strictly above retained user elements.
  pub new_overlay_elements: Vec<EdgelessSlideElementInput>,
  /// Retained user element/block IDs whose text color fell below WCAG AA contrast on the new
  /// background/underlay, paired with their replacement contrasting hex color.
  pub contrast_text_updates: Vec<(String, String)>,
}

/// Atomic deck-wide template layer replacement payload for [`EdgelessMutation::ApplyTemplateLayers`].
#[derive(Debug, Clone, PartialEq)]
pub struct TemplateSlideLayerSpec {
  pub deck_meta: PresentationDeckMeta,
  pub frame_updates: Vec<TemplateFrameLayerUpdate>,
}

/// Canonical typed Edgeless CRDT mutation operations.
#[derive(Debug, Clone, PartialEq)]
pub enum EdgelessMutation {
  UpdateDeckMeta {
    page_title: Option<String>,
    deck_meta: PresentationDeckMeta,
    merge: bool,
  },
  ApplyTemplateLayers(TemplateSlideLayerSpec),
  AddSlide {
    id: Option<String>,
    title: String,
    insert_at: Option<usize>,
    bound: Option<EdgelessBound>,
    background: String,
    notes: Option<String>,
    hidden: bool,
    slide_layout: Option<String>,
    transition: Option<SlideTransition>,
    morph_key: Option<String>,
    elements: Vec<EdgelessSlideElementInput>,
    reflow_horizontal: bool,
  },
  UpdateSlide {
    frame_id: String,
    title: Option<String>,
    background: Option<String>,
    notes: Option<Option<String>>,
    slide_layout: Option<Option<String>>,
    transition: Option<Option<SlideTransition>>,
    hidden: Option<bool>,
    morph_key: Option<Option<String>>,
    bound: Option<EdgelessBound>,
    move_children_with_bound: bool,
  },
  DuplicateSlide {
    source_frame_id: String,
    insert_at: Option<usize>,
    title: Option<String>,
    reflow_horizontal: bool,
  },
  ReorderSlides {
    frame_ids: Vec<String>,
    reflow_horizontal: bool,
  },
  DeleteSlide {
    frame_id: String,
  },
  AddElement {
    frame_id: Option<String>,
    element: Box<EdgelessSlideElementInput>,
    relative_to_slide: bool,
  },
  UpdateElement {
    element_id: String,
    frame_id: Option<String>,
    patch: Box<EdgelessElementPatch>,
  },
  DeleteElement {
    element_id: String,
  },
  GroupElements {
    frame_id: String,
    element_ids: Vec<String>,
    title: Option<String>,
    id: Option<String>,
  },
  UngroupElements {
    group_id: String,
  },
}

/// Applies 1–32 atomic in-place Edgeless CRDT mutations to a live Yjs document snapshot,
/// returning ONLY the incremental `encode_diff_v1` delta and deterministic receipts.
#[instrument(skip(snapshot_bytes, operations), fields(bytes = snapshot_bytes.len(), ops = operations.len()))]
pub fn apply_edgeless_mutations(
  snapshot_bytes: &[u8],
  operations: &[EdgelessMutation],
) -> Result<EdgelessMutationOutput, EdgelessMutationError> {
  apply_edgeless_mutations_with_mode(snapshot_bytes, operations, false)
}

/// Deterministic variant of [`apply_edgeless_mutations`] for reproducible tests and snapshots.
pub fn apply_edgeless_mutations_deterministic(
  snapshot_bytes: &[u8],
  operations: &[EdgelessMutation],
) -> Result<EdgelessMutationOutput, EdgelessMutationError> {
  apply_edgeless_mutations_with_mode(snapshot_bytes, operations, true)
}

fn apply_edgeless_mutations_with_mode(
  snapshot_bytes: &[u8],
  operations: &[EdgelessMutation],
  deterministic: bool,
) -> Result<EdgelessMutationOutput, EdgelessMutationError> {
  if operations.is_empty() {
    return Err(EdgelessMutationError::EmptyBatch);
  }
  if operations.len() > MAX_EDGELESS_MUTATION_OPS {
    return Err(EdgelessMutationError::TooManyOperations {
      count: operations.len(),
      max: MAX_EDGELESS_MUTATION_OPS,
    });
  }

  let doc = if deterministic {
    Doc::with_client_id(99_001)
  } else {
    Doc::new()
  };
  let _blocks = doc.get_or_insert_map("blocks");
  if !snapshot_bytes.is_empty() {
    let update =
      Update::decode_v1(snapshot_bytes).map_err(|err| EdgelessMutationError::InvalidUpdate(err.to_string()))?;
    let mut txn = doc.transact_mut();
    txn
      .apply_update(update)
      .map_err(|err| EdgelessMutationError::InvalidUpdate(err.to_string()))?;
  }

  let before_sv = doc.transact().state_vector();
  let mut ctx = MutationContext::new(&doc, deterministic)?;

  let mut receipts = Vec::with_capacity(operations.len());
  let mut created_frame_ids = Vec::new();
  let mut updated_frame_ids = Vec::new();
  let mut deleted_frame_ids = Vec::new();
  let mut created_element_ids = Vec::new();
  let mut updated_element_ids = Vec::new();
  let mut deleted_element_ids = Vec::new();

  for (op_index, op) in operations.iter().enumerate() {
    let outcome = ctx.apply_one(op_index, op)?;
    receipts.push(outcome.receipt);
    created_frame_ids.extend(outcome.created_frames);
    updated_frame_ids.extend(outcome.updated_frames);
    deleted_frame_ids.extend(outcome.deleted_frames);
    created_element_ids.extend(outcome.created_elements);
    updated_element_ids.extend(outcome.updated_elements);
    deleted_element_ids.extend(outcome.deleted_elements);
  }

  ctx.sync_slide_numbers();

  let slide_count = ctx.sorted_top_level_frames().len();
  let delta = doc.transact().encode_diff_v1(&before_sv);

  Ok(EdgelessMutationOutput {
    update: delta,
    receipts,
    created_frame_ids,
    updated_frame_ids,
    deleted_frame_ids,
    created_element_ids,
    updated_element_ids,
    deleted_element_ids,
    slide_count,
  })
}

struct OpOutcome {
  receipt: EdgelessMutationReceipt,
  created_frames: Vec<String>,
  updated_frames: Vec<String>,
  deleted_frames: Vec<String>,
  created_elements: Vec<String>,
  updated_elements: Vec<String>,
  deleted_elements: Vec<String>,
}

struct FrameMeta {
  id: String,
  bound: EdgelessBound,
  index: String,
  presentation_index: Option<String>,
}

struct MutationContext<'d> {
  doc: &'d Doc,
  blocks: yrs::MapRef,
  page: yrs::MapRef,
  surface_id: String,
  surface: yrs::MapRef,
  surface_children: yrs::ArrayRef,
  elements_map: yrs::MapRef,
  id_seq: Option<u64>,
  next_seed: i64,
}

impl<'d> MutationContext<'d> {
  fn new(doc: &'d Doc, deterministic: bool) -> Result<Self, EdgelessMutationError> {
    let blocks = doc.get_or_insert_map("blocks");
    let mut page: Option<yrs::MapRef> = None;
    let mut surface_found: Option<(String, yrs::MapRef)> = None;
    let mut max_seed: i64 = 1000;

    {
      let txn = doc.transact();
      for (block_id, val) in blocks.iter(&txn) {
        let Out::YMap(block) = val else { continue };
        let flavour = resolve_flavour(&map_string(&block, &txn, "sys:flavour").unwrap_or_default()).to_string();
        match flavour.as_str() {
          "myoxus:page" => page = Some(block),
          "myoxus:surface" => {
            if let Some(el_map) = surface_elements_map(&block, &txn) {
              for (_, ev) in el_map.iter(&txn) {
                if let Out::YMap(em) = ev
                  && let Some(seed) = map_f64(&em, &txn, "seed")
                {
                  max_seed = max_seed.max(seed as i64);
                }
              }
            }
            surface_found = Some((block_id.to_string(), block));
          }
          _ => {}
        }
      }
    }

    let page = page.ok_or(EdgelessMutationError::MissingPageOrSurface)?;
    let (surface_id, surface) = surface_found.ok_or(EdgelessMutationError::MissingPageOrSurface)?;

    let (surface_children, elements_map) = {
      let mut txn = doc.transact_mut();
      let surface_children = match surface.get(&txn, "sys:children") {
        Some(Out::YArray(arr)) => arr,
        _ => surface.insert(&mut txn, "sys:children", yrs::ArrayPrelim::default()),
      };
      let elements_map = match surface_elements_map(&surface, &txn) {
        Some(map) => map,
        None => {
          let boxed = surface.insert(&mut txn, "prop:elements", yrs::MapPrelim::default());
          boxed.insert(&mut txn, "type", NATIVE_BOXED_MARKER);
          boxed.insert(&mut txn, "value", yrs::MapPrelim::default())
        }
      };
      (surface_children, elements_map)
    };

    Ok(Self {
      doc,
      blocks,
      page,
      surface_id,
      surface,
      surface_children,
      elements_map,
      id_seq: deterministic.then_some(0_u64),
      next_seed: max_seed + 1,
    })
  }

  fn alloc_id(&mut self, prefix: &str) -> String {
    loop {
      let candidate = alloc_id_from(&mut self.id_seq, prefix);
      let exists = {
        let txn = self.doc.transact();
        self.blocks.get(&txn, candidate.as_str()).is_some() || self.elements_map.get(&txn, candidate.as_str()).is_some()
      };
      if !exists {
        return candidate;
      }
    }
  }

  fn alloc_seed(&mut self) -> i64 {
    let s = self.next_seed;
    self.next_seed += 1;
    s
  }

  fn next_order_key(&self, after: Option<&str>, before: Option<&str>) -> String {
    let generated = if self.id_seq.is_some() {
      generate_base_key_between(after, before)
    } else {
      generate_order_key_between(after, before)
    };
    generated.unwrap_or_else(|_| match after {
      Some(prev) => format!("{prev}V"),
      None => "a0".to_string(),
    })
  }

  fn max_layer_index(&self) -> Option<String> {
    let txn = self.doc.transact();
    let mut best: Option<String> = None;
    for (_, val) in self.blocks.iter(&txn) {
      if let Out::YMap(block) = val
        && let Some(idx) = map_string(&block, &txn, "prop:index").filter(|s| !s.is_empty())
        && best.as_deref().is_none_or(|b| idx.as_str() > b)
      {
        best = Some(idx);
      }
    }
    for (_, val) in self.elements_map.iter(&txn) {
      if let Out::YMap(el) = val
        && let Some(idx) = map_string(&el, &txn, "index").filter(|s| !s.is_empty())
        && best.as_deref().is_none_or(|b| idx.as_str() > b)
      {
        best = Some(idx);
      }
    }
    best
  }

  fn sorted_top_level_frames(&self) -> Vec<FrameMeta> {
    let txn = self.doc.transact();
    let mut all_frames = Vec::new();
    let mut nested_frame_ids = HashSet::new();

    for (block_id, val) in self.blocks.iter(&txn) {
      let Out::YMap(block) = val else { continue };
      if resolve_flavour(&map_string(&block, &txn, "sys:flavour").unwrap_or_default()) != "myoxus:frame" {
        continue;
      }
      let explicit_child_ids = read_bool_map_keys(&block, &txn, "prop:childElementIds");
      for cid in &explicit_child_ids {
        if cid != block_id && self.is_frame_block(&txn, cid) {
          nested_frame_ids.insert(cid.clone());
        }
      }
      all_frames.push(FrameMeta {
        id: block_id.to_string(),
        bound: map_string(&block, &txn, "prop:xywh")
          .and_then(|s| EdgelessBound::from_xywh(&s))
          .unwrap_or_default(),
        index: map_string(&block, &txn, "prop:index").unwrap_or_default(),
        presentation_index: map_string(&block, &txn, "prop:presentationIndex").filter(|s| !s.is_empty()),
      });
    }

    let mut top: Vec<FrameMeta> = all_frames
      .into_iter()
      .filter(|f| !nested_frame_ids.contains(&f.id))
      .collect();
    top.sort_by(compare_frame_meta);
    top
  }

  fn is_frame_block(&self, txn: &impl ReadTxn, id: &str) -> bool {
    let Some(Out::YMap(block)) = self.blocks.get(txn, id) else {
      return false;
    };
    resolve_flavour(&map_string(&block, txn, "sys:flavour").unwrap_or_default()) == "myoxus:frame"
  }

  fn get_frame_block(&self, txn: &impl ReadTxn, frame_id: &str) -> Result<yrs::MapRef, EdgelessMutationError> {
    let Some(Out::YMap(block)) = self.blocks.get(txn, frame_id) else {
      return Err(EdgelessMutationError::FrameNotFound(frame_id.to_string()));
    };
    if resolve_flavour(&map_string(&block, txn, "sys:flavour").unwrap_or_default()) != "myoxus:frame" {
      return Err(EdgelessMutationError::FrameNotFound(frame_id.to_string()));
    }
    Ok(block)
  }

  fn default_slide_size(&self) -> (f64, f64) {
    let txn = self.doc.transact();
    if let Some(val) = self.surface.get(&txn, "prop:presentationDeckMeta")
      && let Some(json_val) = out_to_json(val, &txn, 0)
      && let Ok(meta) = serde_json::from_value::<PresentationDeckMeta>(json_val)
      && let Some(sz) = meta.slide_size
      && sz.width.is_finite()
      && sz.height.is_finite()
      && sz.width >= 100.0
      && sz.height >= 100.0
    {
      return (sz.width, sz.height);
    }
    drop(txn);
    if let Some(first) = self.sorted_top_level_frames().first()
      && first.bound.w >= 100.0
      && first.bound.h >= 100.0
    {
      return (first.bound.w, first.bound.h);
    }
    (960.0, 540.0)
  }

  fn apply_one(&mut self, op_index: usize, op: &EdgelessMutation) -> Result<OpOutcome, EdgelessMutationError> {
    match op {
      EdgelessMutation::UpdateDeckMeta {
        page_title,
        deck_meta,
        merge,
      } => self.op_update_deck_meta(op_index, page_title.as_deref(), deck_meta, *merge),
      EdgelessMutation::ApplyTemplateLayers(spec) => self.op_apply_template_layers(op_index, spec),
      EdgelessMutation::AddSlide {
        id,
        title,
        insert_at,
        bound,
        background,
        notes,
        hidden,
        slide_layout,
        transition,
        morph_key,
        elements,
        reflow_horizontal,
      } => self.op_add_slide(
        op_index,
        id.as_deref(),
        title,
        *insert_at,
        *bound,
        background,
        notes.as_deref(),
        *hidden,
        slide_layout.as_deref(),
        transition.as_ref(),
        morph_key.as_deref(),
        elements,
        *reflow_horizontal,
      ),
      EdgelessMutation::UpdateSlide {
        frame_id,
        title,
        background,
        notes,
        slide_layout,
        transition,
        hidden,
        morph_key,
        bound,
        move_children_with_bound,
      } => self.op_update_slide(
        op_index,
        frame_id,
        title.as_deref(),
        background.as_deref(),
        notes.as_ref().map(|o| o.as_deref()),
        slide_layout.as_ref().map(|o| o.as_deref()),
        transition.as_ref().map(|o| o.as_ref()),
        *hidden,
        morph_key.as_ref().map(|o| o.as_deref()),
        *bound,
        *move_children_with_bound,
      ),
      EdgelessMutation::DuplicateSlide {
        source_frame_id,
        insert_at,
        title,
        reflow_horizontal,
      } => self.op_duplicate_slide(
        op_index,
        source_frame_id,
        *insert_at,
        title.as_deref(),
        *reflow_horizontal,
      ),
      EdgelessMutation::ReorderSlides {
        frame_ids,
        reflow_horizontal,
      } => self.op_reorder_slides(op_index, frame_ids, *reflow_horizontal),
      EdgelessMutation::DeleteSlide { frame_id } => self.op_delete_slide(op_index, frame_id),
      EdgelessMutation::AddElement {
        frame_id,
        element,
        relative_to_slide,
      } => self.op_add_element(op_index, frame_id.as_deref(), element, *relative_to_slide),
      EdgelessMutation::UpdateElement {
        element_id,
        frame_id,
        patch,
      } => self.op_update_element(op_index, element_id, frame_id.as_deref(), patch),
      EdgelessMutation::DeleteElement { element_id } => self.op_delete_element(op_index, element_id),
      EdgelessMutation::GroupElements {
        frame_id,
        element_ids,
        title,
        id,
      } => self.op_group_elements(op_index, frame_id, element_ids, title.as_deref(), id.as_deref()),
      EdgelessMutation::UngroupElements { group_id } => self.op_ungroup_elements(op_index, group_id),
    }
  }

  fn op_update_deck_meta(
    &mut self,
    op_index: usize,
    page_title: Option<&str>,
    incoming: &PresentationDeckMeta,
    merge: bool,
  ) -> Result<OpOutcome, EdgelessMutationError> {
    let existing = {
      let txn = self.doc.transact();
      self
        .surface
        .get(&txn, "prop:presentationDeckMeta")
        .and_then(|val| out_to_json(val, &txn, 0))
        .and_then(|v| serde_json::from_value::<PresentationDeckMeta>(v).ok())
        .unwrap_or_default()
    };

    let mut effective = if merge {
      existing
    } else {
      PresentationDeckMeta::default()
    };
    if incoming.template_id.is_some() {
      effective.template_id = incoming.template_id.clone();
    }
    if incoming.template_version.is_some() {
      effective.template_version = incoming.template_version.clone();
    }
    if incoming.slide_size.is_some() {
      effective.slide_size = incoming.slide_size.clone();
    }
    if incoming.aspect_ratio.is_some() || effective.aspect_ratio.is_some() || effective.slide_size.is_some() {
      effective.aspect_ratio = Some(normalize_aspect_ratio_strict(
        incoming.aspect_ratio.as_deref().or(effective.aspect_ratio.as_deref()),
        effective.slide_size.as_ref().map(|s| (s.width, s.height)),
      ));
    }
    if let Some(in_theme) = &incoming.theme {
      if merge {
        let mut t = effective.theme.unwrap_or_default();
        if in_theme.primary_color.is_some() {
          t.primary_color = in_theme.primary_color.clone();
        }
        if in_theme.accent_color.is_some() {
          t.accent_color = in_theme.accent_color.clone();
        }
        if in_theme.background_color.is_some() {
          t.background_color = in_theme.background_color.clone();
        }
        if in_theme.text_color.is_some() {
          t.text_color = in_theme.text_color.clone();
        }
        if in_theme.heading_font.is_some() {
          t.heading_font = in_theme.heading_font.clone();
        }
        if in_theme.body_font.is_some() {
          t.body_font = in_theme.body_font.clone();
        }
        effective.theme = Some(t);
      } else {
        effective.theme = Some(in_theme.clone());
      }
    }
    if incoming.default_transition.is_some() {
      effective.default_transition = incoming.default_transition.clone();
    }

    let meta_val = serde_json::to_value(&effective)
      .map_err(|err| EdgelessMutationError::InvalidOperation(format!("invalid deck metadata: {err}")))?;

    {
      let mut txn = self.doc.transact_mut();
      if let Some(title) = page_title {
        set_or_replace_ytext(&self.page, &mut txn, "prop:title", title);
      }
      insert_snapshot_value(
        &self.surface,
        &mut txn,
        "prop:presentationDeckMeta".to_string(),
        &meta_val,
      )
      .map_err(|err| EdgelessMutationError::InvalidOperation(format!("failed to persist deck metadata: {err}")))?;
    }

    Ok(OpOutcome {
      receipt: EdgelessMutationReceipt {
        op_index,
        kind: "update_deck_meta".to_string(),
        frame_id: None,
        element_id: None,
        affected_ids: vec![self.surface_id.clone()],
      },
      created_frames: Vec::new(),
      updated_frames: Vec::new(),
      deleted_frames: Vec::new(),
      created_elements: Vec::new(),
      updated_elements: Vec::new(),
      deleted_elements: Vec::new(),
    })
  }

  fn op_apply_template_layers(
    &mut self,
    op_index: usize,
    spec: &TemplateSlideLayerSpec,
  ) -> Result<OpOutcome, EdgelessMutationError> {
    // Validate all target frames up front before modifying anything.
    {
      let txn = self.doc.transact();
      for fu in &spec.frame_updates {
        let _ = self.get_frame_block(&txn, &fu.frame_id)?;
      }
    }

    let mut normalized_meta = spec.deck_meta.clone();
    normalized_meta.aspect_ratio = Some(normalize_aspect_ratio_strict(
      normalized_meta.aspect_ratio.as_deref(),
      normalized_meta.slide_size.as_ref().map(|s| (s.width, s.height)),
    ));
    let meta_val = serde_json::to_value(&normalized_meta)
      .map_err(|err| EdgelessMutationError::InvalidOperation(format!("invalid deck metadata: {err}")))?;
    {
      let mut txn = self.doc.transact_mut();
      insert_snapshot_value(
        &self.surface,
        &mut txn,
        "prop:presentationDeckMeta".to_string(),
        &meta_val,
      )
      .map_err(|err| EdgelessMutationError::InvalidOperation(format!("failed to persist deck metadata: {err}")))?;
    }

    let mut updated_frames = Vec::new();
    let mut created_elements = Vec::new();
    let mut updated_elements = Vec::new();
    let mut deleted_elements = Vec::new();
    let mut affected_ids = Vec::new();

    for fu in &spec.frame_updates {
      let frame_bound = {
        let txn = self.doc.transact();
        let fb = self.get_frame_block(&txn, &fu.frame_id)?;
        map_string(&fb, &txn, "prop:xywh")
          .and_then(|s| EdgelessBound::from_xywh(&s))
          .unwrap_or_default()
      };

      // Collect all member IDs currently owned by this frame (explicit + spatial + group children)
      // without crossing into nested frames.
      let owned_ids = self.collect_frame_member_ids(&fu.frame_id);

      // Partition into master-tagged elements (to delete, skipping `textProtection == "fixed"`)
      // versus retained user elements.
      let mut to_delete_master: Vec<String> = Vec::new();
      let mut retained_ids: Vec<String> = Vec::new();
      {
        let txn = self.doc.transact();
        for id in &owned_ids {
          if let Some(Out::YMap(block)) = self.blocks.get(&txn, id.as_str()) {
            let role = map_string(&block, &txn, "prop:deckRole").and_then(|s| DeckRole::parse(&s));
            let fixed = map_string(&block, &txn, "prop:textProtection").as_deref() == Some("fixed");
            if role.is_some() && !fixed {
              to_delete_master.push(id.clone());
            } else {
              retained_ids.push(id.clone());
            }
          } else if let Some(Out::YMap(el)) = self.elements_map.get(&txn, id.as_str()) {
            let role = map_string(&el, &txn, "deckRole").and_then(|s| DeckRole::parse(&s));
            if role.is_some() {
              to_delete_master.push(id.clone());
            } else {
              retained_ids.push(id.clone());
            }
          }
        }
      }

      // Delete old master elements cleanly.
      let mut deleted_set: HashSet<String> = HashSet::new();
      for del_id in &to_delete_master {
        if deleted_set.contains(del_id) {
          continue;
        }
        let cascaded = self.delete_element_internal(del_id);
        for cid in cascaded {
          if deleted_set.insert(cid.clone()) {
            deleted_elements.push(cid);
          }
        }
      }

      // Compute retained z-index envelope so new underlays sit strictly below user content
      // and new slide-number overlays sit strictly above user content.
      let (min_retained_idx, max_retained_idx) = {
        let txn = self.doc.transact();
        let mut min_idx: Option<String> = None;
        let mut max_idx: Option<String> = None;
        for id in &retained_ids {
          if deleted_set.contains(id) {
            continue;
          }
          let idx = self
            .blocks
            .get(&txn, id.as_str())
            .and_then(|v| match v {
              Out::YMap(m) => map_string(&m, &txn, "prop:index"),
              _ => None,
            })
            .or_else(|| {
              self.elements_map.get(&txn, id.as_str()).and_then(|v| match v {
                Out::YMap(m) => map_string(&m, &txn, "index"),
                _ => None,
              })
            })
            .filter(|s| !s.is_empty());
          if let Some(i) = idx {
            if min_idx.as_deref().is_none_or(|m| i.as_str() < m) {
              min_idx = Some(i.clone());
            }
            if max_idx.as_deref().is_none_or(|m| i.as_str() > m) {
              max_idx = Some(i);
            }
          }
        }
        (min_idx, max_idx)
      };

      // Update frame background and slideLayout.
      {
        let mut txn = self.doc.transact_mut();
        let fb = self.get_frame_block(&txn, &fu.frame_id)?;
        if let Some(bg) = &fu.background {
          fb.insert(&mut txn, "prop:background", bg.as_str());
        }
        if let Some(layout) = &fu.slide_layout {
          fb.insert(&mut txn, "prop:slideLayout", layout.as_str());
        }
      }

      // Apply contrast adaptation to retained user text elements / blocks.
      for (target_id, new_color) in &fu.contrast_text_updates {
        if deleted_set.contains(target_id) {
          continue;
        }
        if self.apply_contrast_color(target_id, new_color) {
          updated_elements.push(target_id.clone());
        }
      }

      // Insert underlay master elements (`master-backdrop`, `master-chrome`) below retained content.
      let mut prev_underlay_idx: Option<String> = None;
      for underlay in &fu.new_underlay_elements {
        let z_key = self.next_order_key(prev_underlay_idx.as_deref(), min_retained_idx.as_deref());
        prev_underlay_idx = Some(z_key.clone());
        let new_id = self.insert_element_internal(Some((&fu.frame_id, frame_bound)), underlay, true, Some(z_key))?;
        created_elements.push(new_id);
      }

      // Insert overlay elements (`slide-number`) above retained content.
      let mut prev_overlay_idx = max_retained_idx.or(prev_underlay_idx);
      for overlay in &fu.new_overlay_elements {
        let z_key = self.next_order_key(prev_overlay_idx.as_deref(), None);
        prev_overlay_idx = Some(z_key.clone());
        let new_id = self.insert_element_internal(Some((&fu.frame_id, frame_bound)), overlay, true, Some(z_key))?;
        created_elements.push(new_id);
      }

      updated_frames.push(fu.frame_id.clone());
      affected_ids.push(fu.frame_id.clone());
    }

    Ok(OpOutcome {
      receipt: EdgelessMutationReceipt {
        op_index,
        kind: "apply_template".to_string(),
        frame_id: None,
        element_id: None,
        affected_ids,
      },
      created_frames: Vec::new(),
      updated_frames,
      deleted_frames: Vec::new(),
      created_elements,
      updated_elements,
      deleted_elements,
    })
  }

  #[allow(clippy::too_many_arguments)]
  fn op_add_slide(
    &mut self,
    op_index: usize,
    explicit_id: Option<&str>,
    title: &str,
    insert_at: Option<usize>,
    explicit_bound: Option<EdgelessBound>,
    background: &str,
    notes: Option<&str>,
    hidden: bool,
    slide_layout: Option<&str>,
    transition: Option<&SlideTransition>,
    morph_key: Option<&str>,
    elements: &[EdgelessSlideElementInput],
    reflow_horizontal: bool,
  ) -> Result<OpOutcome, EdgelessMutationError> {
    let existing_frames = self.sorted_top_level_frames();
    let insert_idx = insert_at.unwrap_or(existing_frames.len()).min(existing_frames.len());
    let (default_w, default_h) = self.default_slide_size();

    let bound = match explicit_bound {
      Some(b) => {
        validate_bound(b, false)?;
        b
      }
      None => {
        let next_x = existing_frames
          .iter()
          .map(|f| f.bound.max_x() + FRAME_HORIZONTAL_GAP)
          .fold(0.0_f64, f64::max);
        EdgelessBound::new(next_x, 0.0, default_w, default_h)
      }
    };

    let frame_id = match explicit_id.map(str::trim).filter(|s| !s.is_empty()) {
      Some(id) => {
        let exists = {
          let txn = self.doc.transact();
          self.blocks.get(&txn, id).is_some() || self.elements_map.get(&txn, id).is_some()
        };
        if exists {
          return Err(EdgelessMutationError::InvalidOperation(format!(
            "slide frame ID '{id}' already exists"
          )));
        }
        id.to_string()
      }
      None => self.alloc_id("frm"),
    };

    let layer_idx = self.next_order_key(self.max_layer_index().as_deref(), None);
    let prev_pres = insert_idx
      .checked_sub(1)
      .and_then(|i| existing_frames.get(i))
      .and_then(|f| f.presentation_index.as_deref());
    let next_pres = existing_frames
      .get(insert_idx)
      .and_then(|f| f.presentation_index.as_deref());
    let pres_index = self.next_order_key(prev_pres, next_pres);

    {
      let mut txn = self.doc.transact_mut();
      let block = create_block(&self.blocks, &mut txn, &frame_id, "myoxus:frame", 1);
      let _ = block.insert(&mut txn, "sys:children", yrs::ArrayPrelim::default());
      let title_text = block.insert(&mut txn, "prop:title", yrs::TextPrelim::new(""));
      if !title.is_empty() {
        title_text.insert(&mut txn, 0, title);
      }
      block.insert(&mut txn, "prop:background", background);
      block.insert(&mut txn, "prop:xywh", bound.to_xywh().as_str());
      block.insert(&mut txn, "prop:index", layer_idx.as_str());
      block.insert(&mut txn, "prop:presentationIndex", pres_index.as_str());
      block.insert(&mut txn, "prop:lockedBySelf", false);
      block.insert(&mut txn, "prop:hidden", hidden);
      // Omit `prop:notes` completely when empty or absent (never `Any::Null`).
      if let Some(notes_str) = notes.filter(|s| !s.is_empty()) {
        let notes_text = block.insert(&mut txn, "prop:notes", yrs::TextPrelim::new(""));
        notes_text.insert(&mut txn, 0, notes_str);
      }
      if let Some(layout) = slide_layout.map(str::trim).filter(|s| !s.is_empty()) {
        block.insert(&mut txn, "prop:slideLayout", layout);
      }
      if let Some(tr) = transition
        && let Ok(val) = serde_json::to_value(tr)
      {
        let _ = insert_snapshot_value(&block, &mut txn, "prop:transition".to_string(), &val);
      }
      if let Some(morph) = morph_key.map(str::trim).filter(|s| !s.is_empty()) {
        block.insert(&mut txn, "prop:morphKey", morph);
      }
      let _ = block.insert(&mut txn, "prop:childElementIds", yrs::MapPrelim::default());
      self.surface_children.push_back(&mut txn, frame_id.as_str());
    }

    // Ensure presentation indices remain strictly monotonic if an existing frame lacked one or collided.
    let mut ordered_ids: Vec<String> = existing_frames.into_iter().map(|f| f.id).collect();
    ordered_ids.insert(insert_idx, frame_id.clone());
    self.assign_monotonic_presentation_indices(&ordered_ids);

    let mut created_elements = Vec::new();
    for el in elements {
      let el_id = self.insert_element_internal(Some((&frame_id, bound)), el, true, None)?;
      created_elements.push(el_id);
    }

    if reflow_horizontal {
      self.reflow_frames_horizontally(&ordered_ids);
    }

    Ok(OpOutcome {
      receipt: EdgelessMutationReceipt {
        op_index,
        kind: "add_slide".to_string(),
        frame_id: Some(frame_id.clone()),
        element_id: None,
        affected_ids: created_elements.clone(),
      },
      created_frames: vec![frame_id],
      updated_frames: Vec::new(),
      deleted_frames: Vec::new(),
      created_elements,
      updated_elements: Vec::new(),
      deleted_elements: Vec::new(),
    })
  }

  #[allow(clippy::too_many_arguments)]
  fn op_update_slide(
    &mut self,
    op_index: usize,
    frame_id: &str,
    title: Option<&str>,
    background: Option<&str>,
    notes: Option<Option<&str>>,
    slide_layout: Option<Option<&str>>,
    transition: Option<Option<&SlideTransition>>,
    hidden: Option<bool>,
    morph_key: Option<Option<&str>>,
    bound: Option<EdgelessBound>,
    move_children_with_bound: bool,
  ) -> Result<OpOutcome, EdgelessMutationError> {
    if let Some(b) = bound {
      validate_bound(b, false)?;
    }

    let old_bound = {
      let txn = self.doc.transact();
      let fb = self.get_frame_block(&txn, frame_id)?;
      map_string(&fb, &txn, "prop:xywh")
        .and_then(|s| EdgelessBound::from_xywh(&s))
        .unwrap_or_default()
    };

    {
      let mut txn = self.doc.transact_mut();
      let fb = self.get_frame_block(&txn, frame_id)?;
      if let Some(new_title) = title {
        set_or_replace_ytext(&fb, &mut txn, "prop:title", new_title);
      }
      if let Some(bg) = background {
        fb.insert(&mut txn, "prop:background", bg);
      }
      if let Some(notes_opt) = notes {
        match notes_opt.filter(|s| !s.is_empty()) {
          Some(text_val) => set_or_replace_ytext(&fb, &mut txn, "prop:notes", text_val),
          // Never write `Any::Null` for cleared notes — omit `prop:notes` completely.
          None => {
            fb.remove(&mut txn, "prop:notes");
          }
        }
      }
      if let Some(layout_opt) = slide_layout {
        match layout_opt.map(str::trim).filter(|s| !s.is_empty()) {
          Some(layout) => {
            fb.insert(&mut txn, "prop:slideLayout", layout);
          }
          None => {
            fb.remove(&mut txn, "prop:slideLayout");
          }
        }
      }
      if let Some(tr_opt) = transition {
        match tr_opt {
          Some(tr) => {
            let val = serde_json::to_value(tr)
              .map_err(|err| EdgelessMutationError::InvalidOperation(format!("invalid transition: {err}")))?;
            insert_snapshot_value(&fb, &mut txn, "prop:transition".to_string(), &val)
              .map_err(|err| EdgelessMutationError::InvalidOperation(format!("failed to write transition: {err}")))?;
          }
          None => {
            fb.remove(&mut txn, "prop:transition");
          }
        }
      }
      if let Some(h) = hidden {
        fb.insert(&mut txn, "prop:hidden", h);
      }
      if let Some(morph_opt) = morph_key {
        match morph_opt.map(str::trim).filter(|s| !s.is_empty()) {
          Some(morph) => {
            fb.insert(&mut txn, "prop:morphKey", morph);
          }
          None => {
            fb.remove(&mut txn, "prop:morphKey");
          }
        }
      }
      if let Some(new_bound) = bound {
        fb.insert(&mut txn, "prop:xywh", new_bound.to_xywh().as_str());
      }
    }

    if let Some(new_bound) = bound
      && move_children_with_bound
    {
      let dx = new_bound.x - old_bound.x;
      let dy = new_bound.y - old_bound.y;
      if dx.abs() > 1e-9 || dy.abs() > 1e-9 {
        self.translate_frame_members(frame_id, dx, dy);
      }
    }

    Ok(OpOutcome {
      receipt: EdgelessMutationReceipt {
        op_index,
        kind: "update_slide".to_string(),
        frame_id: Some(frame_id.to_string()),
        element_id: None,
        affected_ids: vec![frame_id.to_string()],
      },
      created_frames: Vec::new(),
      updated_frames: vec![frame_id.to_string()],
      deleted_frames: Vec::new(),
      created_elements: Vec::new(),
      updated_elements: Vec::new(),
      deleted_elements: Vec::new(),
    })
  }

  fn op_duplicate_slide(
    &mut self,
    op_index: usize,
    source_frame_id: &str,
    insert_at: Option<usize>,
    title_override: Option<&str>,
    reflow_horizontal: bool,
  ) -> Result<OpOutcome, EdgelessMutationError> {
    let existing_frames = self.sorted_top_level_frames();
    let Some(source_pos) = existing_frames.iter().position(|f| f.id == source_frame_id) else {
      return Err(EdgelessMutationError::FrameNotFound(source_frame_id.to_string()));
    };
    let source_bound = existing_frames[source_pos].bound;
    let insert_idx = insert_at.unwrap_or(source_pos + 1).min(existing_frames.len());

    let next_x = existing_frames
      .iter()
      .map(|f| f.bound.max_x() + FRAME_HORIZONTAL_GAP)
      .fold(0.0_f64, f64::max);
    let new_bound = EdgelessBound::new(next_x, source_bound.y, source_bound.w, source_bound.h);
    let dx = new_bound.x - source_bound.x;
    let dy = new_bound.y - source_bound.y;

    let new_frame_id = self.alloc_id("frm");
    let source_members = self.collect_frame_member_ids(source_frame_id);

    // Pre-allocate deterministic replacement IDs for every cloned member so groups and
    // intra-slide connectors remap cleanly.
    let mut id_remap: HashMap<String, String> = HashMap::new();
    for old_id in &source_members {
      let prefix = self.id_prefix_for_existing(old_id);
      let new_id = self.alloc_id(prefix);
      id_remap.insert(old_id.clone(), new_id);
    }

    // Clone the frame block itself.
    let frame_layer_idx = self.next_order_key(self.max_layer_index().as_deref(), None);
    let (source_direct_children, cloned_element_ids) = {
      let txn_read = self.doc.transact();
      let src_block = self.get_frame_block(&txn_read, source_frame_id)?;
      let src_title = read_text_or_string(&src_block, &txn_read, "prop:title").unwrap_or_default();
      let src_bg = map_string(&src_block, &txn_read, "prop:background").unwrap_or_else(|| "#ffffff".to_string());
      let src_notes = read_text_or_string(&src_block, &txn_read, "prop:notes").filter(|s| !s.is_empty());
      let src_hidden = map_bool(&src_block, &txn_read, "prop:hidden").unwrap_or(false);
      let src_layout = map_string(&src_block, &txn_read, "prop:slideLayout").filter(|s| !s.is_empty());
      let src_transition = src_block
        .get(&txn_read, "prop:transition")
        .and_then(|v| out_to_json(v, &txn_read, 0));
      let src_morph = map_string(&src_block, &txn_read, "prop:morphKey").filter(|s| !s.is_empty());
      let src_direct = read_bool_map_keys(&src_block, &txn_read, "prop:childElementIds");
      drop(txn_read);

      let mut txn = self.doc.transact_mut();
      let new_frame = create_block(&self.blocks, &mut txn, &new_frame_id, "myoxus:frame", 1);
      let _ = new_frame.insert(&mut txn, "sys:children", yrs::ArrayPrelim::default());
      let title_str = title_override
        .map(str::to_string)
        .unwrap_or_else(|| if src_title.is_empty() { String::new() } else { src_title });
      let title_y = new_frame.insert(&mut txn, "prop:title", yrs::TextPrelim::new(""));
      if !title_str.is_empty() {
        title_y.insert(&mut txn, 0, &title_str);
      }
      new_frame.insert(&mut txn, "prop:background", src_bg.as_str());
      new_frame.insert(&mut txn, "prop:xywh", new_bound.to_xywh().as_str());
      new_frame.insert(&mut txn, "prop:index", frame_layer_idx.as_str());
      new_frame.insert(&mut txn, "prop:presentationIndex", "a0");
      new_frame.insert(&mut txn, "prop:lockedBySelf", false);
      new_frame.insert(&mut txn, "prop:hidden", src_hidden);
      if let Some(notes_str) = src_notes {
        let notes_y = new_frame.insert(&mut txn, "prop:notes", yrs::TextPrelim::new(""));
        notes_y.insert(&mut txn, 0, &notes_str);
      }
      if let Some(layout) = src_layout {
        new_frame.insert(&mut txn, "prop:slideLayout", layout.as_str());
      }
      if let Some(tr_val) = src_transition {
        let _ = insert_snapshot_value(&new_frame, &mut txn, "prop:transition".to_string(), &tr_val);
      }
      if let Some(morph) = src_morph {
        new_frame.insert(&mut txn, "prop:morphKey", morph.as_str());
      }
      let new_child_map = new_frame.insert(&mut txn, "prop:childElementIds", yrs::MapPrelim::default());
      for old_cid in &src_direct {
        if let Some(new_cid) = id_remap.get(old_cid) {
          new_child_map.insert(&mut txn, new_cid.as_str(), true);
        }
      }
      self.surface_children.push_back(&mut txn, new_frame_id.as_str());
      drop(txn);

      let mut created_els = Vec::new();
      for old_id in &source_members {
        let Some(new_id) = id_remap.get(old_id).cloned() else {
          continue;
        };
        if self.clone_member_element(old_id, &new_id, dx, dy, &id_remap) {
          created_els.push(new_id);
        }
      }
      (src_direct, created_els)
    };

    // If any spatial-only top-level member was not in `src_direct`, attach its top-level clone
    // explicitly to the duplicated frame so ownership is unambiguous.
    let grouped_new_children: HashSet<String> = {
      let txn = self.doc.transact();
      let mut set = HashSet::new();
      for new_id in &cloned_element_ids {
        if let Some(Out::YMap(el)) = self.elements_map.get(&txn, new_id.as_str())
          && map_string(&el, &txn, "type").as_deref() == Some("group")
        {
          for cid in read_bool_map_keys(&el, &txn, "children") {
            set.insert(cid);
          }
        }
      }
      set
    };
    {
      let mut txn = self.doc.transact_mut();
      if let Ok(new_frame) = self.get_frame_block(&txn, &new_frame_id)
        && let Some(Out::YMap(child_map)) = new_frame.get(&txn, "prop:childElementIds")
      {
        for old_id in &source_members {
          if source_direct_children.contains(old_id) {
            continue;
          }
          if let Some(new_id) = id_remap.get(old_id)
            && !grouped_new_children.contains(new_id)
          {
            child_map.insert(&mut txn, new_id.as_str(), true);
          }
        }
      }
    }

    let mut ordered_ids: Vec<String> = existing_frames.into_iter().map(|f| f.id).collect();
    ordered_ids.insert(insert_idx, new_frame_id.clone());
    self.assign_monotonic_presentation_indices(&ordered_ids);
    if reflow_horizontal {
      self.reflow_frames_horizontally(&ordered_ids);
    }

    Ok(OpOutcome {
      receipt: EdgelessMutationReceipt {
        op_index,
        kind: "duplicate_slide".to_string(),
        frame_id: Some(new_frame_id.clone()),
        element_id: None,
        affected_ids: cloned_element_ids.clone(),
      },
      created_frames: vec![new_frame_id],
      updated_frames: Vec::new(),
      deleted_frames: Vec::new(),
      created_elements: cloned_element_ids,
      updated_elements: Vec::new(),
      deleted_elements: Vec::new(),
    })
  }

  fn op_reorder_slides(
    &mut self,
    op_index: usize,
    frame_ids: &[String],
    reflow_horizontal: bool,
  ) -> Result<OpOutcome, EdgelessMutationError> {
    let existing = self.sorted_top_level_frames();
    let existing_set: HashSet<&str> = existing.iter().map(|f| f.id.as_str()).collect();
    if frame_ids.len() != existing.len() {
      return Err(EdgelessMutationError::InvalidOperation(format!(
        "reorder_slides requires all {} slide frame IDs (got {})",
        existing.len(),
        frame_ids.len()
      )));
    }
    let mut seen: HashSet<&str> = HashSet::with_capacity(frame_ids.len());
    for fid in frame_ids {
      if !existing_set.contains(fid.as_str()) {
        return Err(EdgelessMutationError::FrameNotFound(fid.clone()));
      }
      if !seen.insert(fid.as_str()) {
        return Err(EdgelessMutationError::InvalidOperation(format!(
          "duplicate frame_id '{fid}' in reorder_slides"
        )));
      }
    }

    self.assign_monotonic_presentation_indices(frame_ids);
    if reflow_horizontal {
      self.reflow_frames_horizontally(frame_ids);
    }

    Ok(OpOutcome {
      receipt: EdgelessMutationReceipt {
        op_index,
        kind: "reorder_slides".to_string(),
        frame_id: None,
        element_id: None,
        affected_ids: frame_ids.to_vec(),
      },
      created_frames: Vec::new(),
      updated_frames: frame_ids.to_vec(),
      deleted_frames: Vec::new(),
      created_elements: Vec::new(),
      updated_elements: Vec::new(),
      deleted_elements: Vec::new(),
    })
  }

  fn op_delete_slide(&mut self, op_index: usize, frame_id: &str) -> Result<OpOutcome, EdgelessMutationError> {
    {
      let txn = self.doc.transact();
      let _ = self.get_frame_block(&txn, frame_id)?;
    }

    let member_ids = self.collect_frame_member_ids(frame_id);
    let mut deleted_elements = Vec::new();
    let mut deleted_set: HashSet<String> = HashSet::new();
    for mid in &member_ids {
      if deleted_set.contains(mid) {
        continue;
      }
      for cid in self.delete_element_internal(mid) {
        if deleted_set.insert(cid.clone()) {
          deleted_elements.push(cid);
        }
      }
    }

    // Remove the frame itself from blocks, surface.sys:children, any parent frame/group, and connectors.
    {
      let mut txn = self.doc.transact_mut();
      self.blocks.remove(&mut txn, frame_id);
      remove_from_yarray(&self.surface_children, &mut txn, frame_id);
    }
    self.scrub_dangling_references(&HashSet::from([frame_id.to_string()]));

    Ok(OpOutcome {
      receipt: EdgelessMutationReceipt {
        op_index,
        kind: "delete_slide".to_string(),
        frame_id: Some(frame_id.to_string()),
        element_id: None,
        affected_ids: deleted_elements.clone(),
      },
      created_frames: Vec::new(),
      updated_frames: Vec::new(),
      deleted_frames: vec![frame_id.to_string()],
      created_elements: Vec::new(),
      updated_elements: Vec::new(),
      deleted_elements,
    })
  }

  fn op_add_element(
    &mut self,
    op_index: usize,
    frame_id: Option<&str>,
    element: &EdgelessSlideElementInput,
    relative_to_slide: bool,
  ) -> Result<OpOutcome, EdgelessMutationError> {
    let frame_ctx = match frame_id {
      Some(fid) => {
        let txn = self.doc.transact();
        let fb = self.get_frame_block(&txn, fid)?;
        let bound = map_string(&fb, &txn, "prop:xywh")
          .and_then(|s| EdgelessBound::from_xywh(&s))
          .unwrap_or_default();
        Some((fid, bound))
      }
      None => None,
    };

    let created_id = self.insert_element_internal(frame_ctx, element, relative_to_slide, None)?;

    Ok(OpOutcome {
      receipt: EdgelessMutationReceipt {
        op_index,
        kind: "add_element".to_string(),
        frame_id: frame_id.map(ToString::to_string),
        element_id: Some(created_id.clone()),
        affected_ids: vec![created_id.clone()],
      },
      created_frames: Vec::new(),
      updated_frames: Vec::new(),
      deleted_frames: Vec::new(),
      created_elements: vec![created_id],
      updated_elements: Vec::new(),
      deleted_elements: Vec::new(),
    })
  }

  fn op_update_element(
    &mut self,
    op_index: usize,
    element_id: &str,
    explicit_frame_id: Option<&str>,
    patch: &EdgelessElementPatch,
  ) -> Result<OpOutcome, EdgelessMutationError> {
    let owning_frame = self.resolve_owning_frame_bound(element_id, explicit_frame_id)?;
    let (is_block, is_surface) = {
      let txn = self.doc.transact();
      (
        matches!(self.blocks.get(&txn, element_id), Some(Out::YMap(_))),
        matches!(self.elements_map.get(&txn, element_id), Some(Out::YMap(_))),
      )
    };
    if !is_block && !is_surface {
      return Err(EdgelessMutationError::ElementNotFound(element_id.to_string()));
    }

    let translated_bound = match patch.bound {
      Some(b) => {
        let allow_zero_span = is_surface
          && {
            let txn = self.doc.transact();
            matches!(self.elements_map.get(&txn, element_id), Some(Out::YMap(m)) if map_string(&m, &txn, "type").as_deref() == Some("connector"))
          };
        validate_bound(b, allow_zero_span)?;
        let world = if patch.relative_to_slide
          && let Some((_, fb)) = owning_frame
        {
          EdgelessBound::new(fb.x + b.x, fb.y + b.y, b.w, b.h)
        } else {
          b
        };
        Some(world)
      }
      None => None,
    };

    if is_block {
      let flavour = {
        let txn = self.doc.transact();
        let Some(Out::YMap(block)) = self.blocks.get(&txn, element_id) else {
          return Err(EdgelessMutationError::ElementNotFound(element_id.to_string()));
        };
        resolve_flavour(&map_string(&block, &txn, "sys:flavour").unwrap_or_default()).to_string()
      };
      if flavour == "myoxus:frame" {
        return Err(EdgelessMutationError::InvalidOperation(
          "use update_slide to mutate a slide frame".to_string(),
        ));
      }

      let mut old_rich_to_delete = Vec::new();
      {
        let mut txn = self.doc.transact_mut();
        let Some(Out::YMap(block)) = self.blocks.get(&txn, element_id) else {
          return Err(EdgelessMutationError::ElementNotFound(element_id.to_string()));
        };

        if let Some(world) = translated_bound {
          block.insert(&mut txn, "prop:xywh", world.to_xywh().as_str());
        }
        if let Some(idx) = patch.index.as_deref().filter(|s| !s.trim().is_empty()) {
          block.insert(&mut txn, "prop:index", idx);
        }
        if let Some(locked) = patch.locked_by_self {
          block.insert(&mut txn, "prop:lockedBySelf", locked);
        }
        if let Some(role_opt) = patch.deck_role {
          match role_opt {
            Some(role) => {
              block.insert(&mut txn, "prop:deckRole", role.as_str());
            }
            None => {
              block.remove(&mut txn, "prop:deckRole");
            }
          }
        }
        if let Some(morph_opt) = &patch.morph_key {
          match morph_opt.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(m) => {
              block.insert(&mut txn, "prop:morphKey", m);
            }
            None => {
              block.remove(&mut txn, "prop:morphKey");
            }
          }
        }
        if let Some(rotate) = patch.rotate.filter(|v| v.is_finite()) {
          block.insert(&mut txn, "prop:rotate", rotate);
        }
        if let Some(scale) = patch.scale.filter(|v| v.is_finite() && *v > 0.0) {
          block.insert(&mut txn, "prop:scale", scale);
        }

        match flavour.as_str() {
          "myoxus:edgeless-text" => {
            if let Some(color) = &patch.color {
              block.insert(&mut txn, "prop:color", color.as_str());
            }
            if let Some(ff) = &patch.font_family {
              block.insert(&mut txn, "prop:fontFamily", ff.as_str());
            }
            if let Some(fs) = &patch.font_style {
              block.insert(&mut txn, "prop:fontStyle", fs.as_str());
            }
            if let Some(fw) = &patch.font_weight {
              block.insert(&mut txn, "prop:fontWeight", fw.as_str());
            }
            if let Some(ta) = &patch.text_align {
              block.insert(&mut txn, "prop:textAlign", ta.as_str());
            }
            if let Some(hmw) = patch.has_max_width {
              block.insert(&mut txn, "prop:hasMaxWidth", hmw);
            }
            if let Some(new_blocks) = &patch.blocks {
              replace_rich_children(
                &self.blocks,
                &block,
                &mut txn,
                new_blocks,
                &mut self.id_seq,
                &mut old_rich_to_delete,
              );
            }
          }
          "myoxus:note" => {
            if let Some(bg) = &patch.fill_color {
              block.insert(&mut txn, "prop:background", bg.as_str());
            }
            if let Some(new_blocks) = &patch.blocks {
              replace_rich_children(
                &self.blocks,
                &block,
                &mut txn,
                new_blocks,
                &mut self.id_seq,
                &mut old_rich_to_delete,
              );
            }
          }
          "myoxus:image" => {
            if let Some(source_id) = &patch.source_id {
              block.insert(&mut txn, "prop:sourceId", source_id.as_str());
            }
            if let Some(caption) = &patch.caption {
              block.insert(&mut txn, "prop:caption", caption.as_str());
            }
            if let Some(world) = translated_bound {
              block.insert(&mut txn, "prop:width", world.w);
              block.insert(&mut txn, "prop:height", world.h);
            }
          }
          "myoxus:code" => {
            if let Some(code) = &patch.text {
              set_or_replace_ytext(&block, &mut txn, "prop:text", code);
            }
            if let Some(lang_opt) = &patch.language {
              match lang_opt.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                Some(l) => {
                  block.insert(&mut txn, "prop:language", l);
                }
                None => {
                  block.remove(&mut txn, "prop:language");
                }
              }
            }
            if let Some(wrap) = patch.wrap {
              block.insert(&mut txn, "prop:wrap", wrap);
            }
            if let Some(caption) = &patch.caption {
              block.insert(&mut txn, "prop:caption", caption.as_str());
            }
            if let Some(prev_opt) = patch.preview {
              match prev_opt {
                Some(p) => {
                  block.insert(&mut txn, "prop:preview", p);
                }
                None => {
                  block.remove(&mut txn, "prop:preview");
                }
              }
            }
            if let Some(ln_opt) = patch.line_number {
              match ln_opt {
                Some(ln) => {
                  block.insert(&mut txn, "prop:lineNumber", ln);
                }
                None => {
                  block.remove(&mut txn, "prop:lineNumber");
                }
              }
            }
          }
          "myoxus:latex" => {
            if let Some(latex) = patch.latex.as_deref().or(patch.text.as_deref()) {
              block.insert(&mut txn, "prop:latex", latex);
            }
          }
          "myoxus:mermaid" => {
            if let Some(src) = patch.mermaid_source.as_deref().or(patch.text.as_deref()) {
              set_or_replace_ytext(&block, &mut txn, "prop:source", src);
              block.insert(&mut txn, "prop:lastValidSource", src);
            }
            if let Some(title) = &patch.title {
              set_or_replace_ytext(&block, &mut txn, "prop:title", title);
            }
            if let Some(caption) = &patch.caption {
              block.insert(&mut txn, "prop:caption", caption.as_str());
            }
            if let Some(dt_opt) = &patch.diagram_type {
              match dt_opt.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                Some(dt) => {
                  block.insert(&mut txn, "prop:diagramType", dt);
                }
                None => {
                  block.remove(&mut txn, "prop:diagramType");
                }
              }
            }
            if let Some(dm) = &patch.display_mode {
              block.insert(&mut txn, "prop:displayMode", dm.as_str());
            }
            if let Some(tid_opt) = &patch.template_id {
              match tid_opt.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                Some(tid) => {
                  block.insert(&mut txn, "prop:templateId", tid);
                }
                None => {
                  block.remove(&mut txn, "prop:templateId");
                }
              }
            }
          }
          "myoxus:bpmn" => {
            if let Some(title) = &patch.title {
              set_or_replace_ytext(&block, &mut txn, "prop:title", title);
            }
            if let Some(caption) = &patch.caption {
              block.insert(&mut txn, "prop:caption", caption.as_str());
            }
            if let Some(xml) = &patch.bpmn_xml {
              let prev_head = map_string(&block, &txn, "prop:selectedHead").filter(|s| !s.is_empty());
              let new_head = alloc_id_from(&mut self.id_seq, "head");
              let heads = match block.get(&txn, "prop:sourceHeads") {
                Some(Out::YMap(m)) => m,
                _ => block.insert(&mut txn, "prop:sourceHeads", yrs::MapPrelim::default()),
              };
              heads.insert(&mut txn, new_head.as_str(), xml.as_str());
              if let Some(prev) = prev_head {
                let links = match block.get(&txn, "prop:sourceLinks") {
                  Some(Out::YMap(m)) => m,
                  _ => block.insert(&mut txn, "prop:sourceLinks", yrs::MapPrelim::default()),
                };
                links.insert(&mut txn, new_head.as_str(), prev.as_str());
              }
              block.insert(&mut txn, "prop:selectedHead", new_head.as_str());
            }
          }
          _ => {}
        }

        for old_id in old_rich_to_delete {
          self.blocks.remove(&mut txn, old_id.as_str());
        }
      }
    } else {
      // Surface element update (`shape`, `text`, `connector`, `group`).
      // Pre-validate connector endpoints if provided.
      let source_ep = match &patch.source {
        Some(ep) => Some(self.normalize_connector_endpoint(
          ep,
          owning_frame.as_ref().map(|(_, b)| *b),
          patch.relative_to_slide,
        )?),
        None => None,
      };
      let target_ep = match &patch.target {
        Some(ep) => Some(self.normalize_connector_endpoint(
          ep,
          owning_frame.as_ref().map(|(_, b)| *b),
          patch.relative_to_slide,
        )?),
        None => None,
      };

      let mut txn = self.doc.transact_mut();
      let Some(Out::YMap(el)) = self.elements_map.get(&txn, element_id) else {
        return Err(EdgelessMutationError::ElementNotFound(element_id.to_string()));
      };
      let kind = map_string(&el, &txn, "type").unwrap_or_default();

      if let Some(world) = translated_bound {
        el.insert(&mut txn, "xywh", world.to_xywh().as_str());
      }
      if let Some(idx) = patch.index.as_deref().filter(|s| !s.trim().is_empty()) {
        el.insert(&mut txn, "index", idx);
      }
      if let Some(locked) = patch.locked_by_self {
        el.insert(&mut txn, "lockedBySelf", locked);
      }
      if let Some(role_opt) = patch.deck_role {
        match role_opt {
          Some(role) => {
            el.insert(&mut txn, "deckRole", role.as_str());
          }
          None => {
            el.remove(&mut txn, "deckRole");
          }
        }
      }
      if let Some(morph_opt) = &patch.morph_key {
        match morph_opt.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
          Some(m) => {
            el.insert(&mut txn, "morphKey", m);
          }
          None => {
            el.remove(&mut txn, "morphKey");
          }
        }
      }
      if let Some(rotate) = patch.rotate.filter(|v| v.is_finite()) {
        el.insert(&mut txn, "rotate", rotate);
      }

      match kind.as_str() {
        "shape" => {
          if let Some(st) = &patch.shape_type {
            el.insert(&mut txn, "shapeType", st.as_str());
          }
          if let Some(filled) = patch.filled {
            el.insert(&mut txn, "filled", filled);
          }
          if let Some(fc) = &patch.fill_color {
            el.insert(&mut txn, "fillColor", fc.as_str());
          }
          if let Some(sc) = &patch.stroke_color {
            el.insert(&mut txn, "strokeColor", sc.as_str());
          }
          if let Some(sw) = patch.stroke_width.filter(|v| v.is_finite() && *v >= 0.0) {
            el.insert(&mut txn, "strokeWidth", sw);
          }
          if let Some(ss) = &patch.stroke_style {
            el.insert(&mut txn, "strokeStyle", ss.as_str());
          }
          if let Some(radius) = patch.radius.filter(|v| v.is_finite() && *v >= 0.0) {
            el.insert(&mut txn, "radius", radius);
          }
          if let Some(opacity) = patch.opacity.filter(|v| v.is_finite()) {
            el.insert(&mut txn, "opacity", opacity.clamp(0.0, 1.0));
          }
          if let Some(contour) = &patch.contour {
            if contour.is_empty() {
              el.remove(&mut txn, "contour");
            } else {
              let pts: Vec<Any> = contour
                .iter()
                .map(|[x, y]| Any::Array(vec![Any::from(*x), Any::from(*y)].into()))
                .collect();
              el.insert(&mut txn, "contour", Any::Array(pts.into()));
            }
          }
          if let Some(text) = &patch.text {
            set_or_replace_ytext(&el, &mut txn, "text", text);
          }
          if let Some(color) = &patch.color {
            el.insert(&mut txn, "color", color.as_str());
          }
          if let Some(ff) = &patch.font_family {
            el.insert(&mut txn, "fontFamily", ff.as_str());
          }
          if let Some(fs) = patch.font_size.filter(|v| v.is_finite() && *v > 0.0) {
            el.insert(&mut txn, "fontSize", fs);
          }
          if let Some(fw) = &patch.font_weight {
            el.insert(&mut txn, "fontWeight", fw.as_str());
          }
          if let Some(fst) = &patch.font_style {
            el.insert(&mut txn, "fontStyle", fst.as_str());
          }
          if let Some(ta) = &patch.text_align {
            el.insert(&mut txn, "textAlign", ta.as_str());
            el.insert(&mut txn, "textHorizontalAlign", ta.as_str());
          }
          if let Some(tva) = &patch.text_vertical_align {
            el.insert(&mut txn, "textVerticalAlign", tva.as_str());
          }
        }
        "text" => {
          if let Some(text) = &patch.text {
            set_or_replace_ytext(&el, &mut txn, "text", text);
          }
          if let Some(color) = &patch.color {
            el.insert(&mut txn, "color", color.as_str());
          }
          if let Some(ff) = &patch.font_family {
            el.insert(&mut txn, "fontFamily", ff.as_str());
          }
          if let Some(fs) = patch.font_size.filter(|v| v.is_finite() && *v > 0.0) {
            el.insert(&mut txn, "fontSize", fs);
          }
          if let Some(fw) = &patch.font_weight {
            el.insert(&mut txn, "fontWeight", fw.as_str());
          }
          if let Some(fst) = &patch.font_style {
            el.insert(&mut txn, "fontStyle", fst.as_str());
          }
          if let Some(ta) = &patch.text_align {
            el.insert(&mut txn, "textAlign", ta.as_str());
          }
          if let Some(hmw) = patch.has_max_width {
            el.insert(&mut txn, "hasMaxWidth", hmw);
          }
        }
        "connector" => {
          if let Some(mode) = patch.mode {
            el.insert(&mut txn, "mode", f64::from(mode));
          }
          if let Some(sc) = patch.stroke_color.as_deref().or(patch.color.as_deref()) {
            el.insert(&mut txn, "stroke", sc);
          }
          if let Some(sw) = patch.stroke_width.filter(|v| v.is_finite() && *v >= 0.0) {
            el.insert(&mut txn, "strokeWidth", sw);
          }
          if let Some(ss) = &patch.stroke_style {
            el.insert(&mut txn, "strokeStyle", ss.as_str());
          }
          if let Some(rough) = patch.rough {
            el.insert(&mut txn, "rough", rough);
          }
          if let Some(fep) = &patch.front_endpoint_style {
            el.insert(&mut txn, "frontEndpointStyle", fep.as_str());
          }
          if let Some(rep) = &patch.rear_endpoint_style {
            el.insert(&mut txn, "rearEndpointStyle", rep.as_str());
          }
          if let Some(src) = &source_ep {
            el.insert(&mut txn, "source", endpoint_to_any(src));
          }
          if let Some(tgt) = &target_ep {
            el.insert(&mut txn, "target", endpoint_to_any(tgt));
          }
        }
        "group" => {
          if let Some(title) = patch.title.as_deref().or(patch.text.as_deref()) {
            set_or_replace_ytext(&el, &mut txn, "title", title);
          }
        }
        _ => {}
      }
    }

    Ok(OpOutcome {
      receipt: EdgelessMutationReceipt {
        op_index,
        kind: "update_element".to_string(),
        frame_id: owning_frame.map(|(fid, _)| fid),
        element_id: Some(element_id.to_string()),
        affected_ids: vec![element_id.to_string()],
      },
      created_frames: Vec::new(),
      updated_frames: Vec::new(),
      deleted_frames: Vec::new(),
      created_elements: Vec::new(),
      updated_elements: vec![element_id.to_string()],
      deleted_elements: Vec::new(),
    })
  }

  fn op_delete_element(&mut self, op_index: usize, element_id: &str) -> Result<OpOutcome, EdgelessMutationError> {
    {
      let txn = self.doc.transact();
      if self.is_frame_block(&txn, element_id) {
        return Err(EdgelessMutationError::InvalidOperation(
          "use delete_slide to delete a slide frame".to_string(),
        ));
      }
      let exists = self.blocks.get(&txn, element_id).is_some() || self.elements_map.get(&txn, element_id).is_some();
      if !exists {
        return Err(EdgelessMutationError::ElementNotFound(element_id.to_string()));
      }
    }

    let deleted = self.delete_element_internal(element_id);

    Ok(OpOutcome {
      receipt: EdgelessMutationReceipt {
        op_index,
        kind: "delete_element".to_string(),
        frame_id: None,
        element_id: Some(element_id.to_string()),
        affected_ids: deleted.clone(),
      },
      created_frames: Vec::new(),
      updated_frames: Vec::new(),
      deleted_frames: Vec::new(),
      created_elements: Vec::new(),
      updated_elements: Vec::new(),
      deleted_elements: deleted,
    })
  }

  fn op_group_elements(
    &mut self,
    op_index: usize,
    frame_id: &str,
    element_ids: &[String],
    title: Option<&str>,
    explicit_id: Option<&str>,
  ) -> Result<OpOutcome, EdgelessMutationError> {
    if element_ids.len() < 2 {
      return Err(EdgelessMutationError::InvalidOperation(
        "group_elements requires at least 2 distinct element IDs".to_string(),
      ));
    }

    let mut unique_ids = Vec::with_capacity(element_ids.len());
    let mut seen = HashSet::new();
    for id in element_ids {
      let trimmed = id.trim();
      if trimmed.is_empty() || !seen.insert(trimmed.to_string()) {
        return Err(EdgelessMutationError::InvalidOperation(format!(
          "duplicate or empty element_id '{id}' in group_elements"
        )));
      }
      unique_ids.push(trimmed.to_string());
    }

    {
      let txn = self.doc.transact();
      let _ = self.get_frame_block(&txn, frame_id)?;
      for cid in &unique_ids {
        if self.is_frame_block(&txn, cid) {
          return Err(EdgelessMutationError::InvalidOperation(format!(
            "cannot group slide frame '{cid}'"
          )));
        }
        let exists =
          self.blocks.get(&txn, cid.as_str()).is_some() || self.elements_map.get(&txn, cid.as_str()).is_some();
        if !exists {
          return Err(EdgelessMutationError::ElementNotFound(cid.clone()));
        }
      }
    }

    let group_id = match explicit_id.map(str::trim).filter(|s| !s.is_empty()) {
      Some(id) => {
        let exists = {
          let txn = self.doc.transact();
          self.blocks.get(&txn, id).is_some() || self.elements_map.get(&txn, id).is_some()
        };
        if exists {
          return Err(EdgelessMutationError::InvalidOperation(format!(
            "group ID '{id}' already exists"
          )));
        }
        id.to_string()
      }
      None => self.alloc_id("grp"),
    };

    let layer_idx = self.next_order_key(self.max_layer_index().as_deref(), None);
    let seed = self.alloc_seed();

    {
      let mut txn = self.doc.transact_mut();

      // Remove grouped elements from any previous group so every element has at most one parent group.
      let existing_groups: Vec<String> = self
        .elements_map
        .iter(&txn)
        .filter_map(|(k, v)| match v {
          Out::YMap(m) if map_string(&m, &txn, "type").as_deref() == Some("group") => Some(k.to_string()),
          _ => None,
        })
        .collect();
      for old_gid in existing_groups {
        if let Some(Out::YMap(gm)) = self.elements_map.get(&txn, old_gid.as_str())
          && let Some(Out::YMap(cmap)) = gm.get(&txn, "children")
        {
          for cid in &unique_ids {
            cmap.remove(&mut txn, cid.as_str());
          }
        }
      }

      // Create the new group surface element.
      let map = self
        .elements_map
        .insert(&mut txn, group_id.clone(), yrs::MapPrelim::default());
      map.insert(&mut txn, "id", group_id.as_str());
      map.insert(&mut txn, "type", "group");
      map.insert(&mut txn, "index", layer_idx.as_str());
      map.insert(&mut txn, "seed", seed as f64);
      let title_y = map.insert(&mut txn, "title", yrs::TextPrelim::new(""));
      if let Some(t) = title.filter(|s| !s.is_empty()) {
        title_y.insert(&mut txn, 0, t);
      }
      let children = map.insert(&mut txn, "children", yrs::MapPrelim::default());
      for cid in &unique_ids {
        children.insert(&mut txn, cid.as_str(), true);
      }
      map.insert(&mut txn, "lockedBySelf", false);

      // Enforce top-level-only invariant on `frame.prop:childElementIds`:
      // insert group ID and REMOVE all newly grouped child IDs from every frame's childElementIds.
      let all_frame_ids: Vec<String> = self
        .blocks
        .iter(&txn)
        .filter_map(|(k, v)| match v {
          Out::YMap(b)
            if resolve_flavour(&map_string(&b, &txn, "sys:flavour").unwrap_or_default()) == "myoxus:frame" =>
          {
            Some(k.to_string())
          }
          _ => None,
        })
        .collect();
      for fid in all_frame_ids {
        if let Some(Out::YMap(fb)) = self.blocks.get(&txn, fid.as_str())
          && let Some(Out::YMap(cids)) = fb.get(&txn, "prop:childElementIds")
        {
          for cid in &unique_ids {
            cids.remove(&mut txn, cid.as_str());
          }
          if fid == frame_id {
            cids.insert(&mut txn, group_id.as_str(), true);
          }
        }
      }
    }

    Ok(OpOutcome {
      receipt: EdgelessMutationReceipt {
        op_index,
        kind: "group_elements".to_string(),
        frame_id: Some(frame_id.to_string()),
        element_id: Some(group_id.clone()),
        affected_ids: unique_ids,
      },
      created_frames: Vec::new(),
      updated_frames: vec![frame_id.to_string()],
      deleted_frames: Vec::new(),
      created_elements: vec![group_id],
      updated_elements: Vec::new(),
      deleted_elements: Vec::new(),
    })
  }

  fn op_ungroup_elements(&mut self, op_index: usize, group_id: &str) -> Result<OpOutcome, EdgelessMutationError> {
    let (child_ids, parent_group_id, owning_frame_id) = {
      let txn = self.doc.transact();
      let Some(Out::YMap(el)) = self.elements_map.get(&txn, group_id) else {
        return Err(EdgelessMutationError::ElementNotFound(group_id.to_string()));
      };
      if map_string(&el, &txn, "type").as_deref() != Some("group") {
        return Err(EdgelessMutationError::InvalidOperation(format!(
          "element '{group_id}' is not a group"
        )));
      }
      let children = read_bool_map_keys(&el, &txn, "children");

      let mut parent_group = None;
      for (gid, v) in self.elements_map.iter(&txn) {
        if gid == group_id {
          continue;
        }
        if let Out::YMap(m) = v
          && map_string(&m, &txn, "type").as_deref() == Some("group")
          && read_bool_map_keys(&m, &txn, "children").iter().any(|c| c == group_id)
        {
          parent_group = Some(gid.to_string());
          break;
        }
      }

      let mut owner_frame = None;
      for (fid, v) in self.blocks.iter(&txn) {
        if let Out::YMap(b) = v
          && resolve_flavour(&map_string(&b, &txn, "sys:flavour").unwrap_or_default()) == "myoxus:frame"
          && read_bool_map_keys(&b, &txn, "prop:childElementIds")
            .iter()
            .any(|c| c == group_id)
        {
          owner_frame = Some(fid.to_string());
          break;
        }
      }

      (children, parent_group, owner_frame)
    };

    {
      let mut txn = self.doc.transact_mut();
      if let Some(pgid) = &parent_group_id {
        if let Some(Out::YMap(pg)) = self.elements_map.get(&txn, pgid.as_str())
          && let Some(Out::YMap(cmap)) = pg.get(&txn, "children")
        {
          cmap.remove(&mut txn, group_id);
          for cid in &child_ids {
            cmap.insert(&mut txn, cid.as_str(), true);
          }
        }
      } else if let Some(fid) = &owning_frame_id
        && let Some(Out::YMap(fb)) = self.blocks.get(&txn, fid.as_str())
      {
        let cids = match fb.get(&txn, "prop:childElementIds") {
          Some(Out::YMap(m)) => m,
          _ => fb.insert(&mut txn, "prop:childElementIds", yrs::MapPrelim::default()),
        };
        cids.remove(&mut txn, group_id);
        for cid in &child_ids {
          cids.insert(&mut txn, cid.as_str(), true);
        }
      }
      self.elements_map.remove(&mut txn, group_id);
    }

    self.scrub_dangling_references(&HashSet::from([group_id.to_string()]));

    Ok(OpOutcome {
      receipt: EdgelessMutationReceipt {
        op_index,
        kind: "ungroup_elements".to_string(),
        frame_id: owning_frame_id.clone(),
        element_id: Some(group_id.to_string()),
        affected_ids: child_ids,
      },
      created_frames: Vec::new(),
      updated_frames: owning_frame_id.into_iter().collect(),
      deleted_frames: Vec::new(),
      created_elements: Vec::new(),
      updated_elements: Vec::new(),
      deleted_elements: vec![group_id.to_string()],
    })
  }

  fn insert_element_internal(
    &mut self,
    frame_ctx: Option<(&str, EdgelessBound)>,
    input: &EdgelessSlideElementInput,
    relative_to_slide: bool,
    explicit_index: Option<String>,
  ) -> Result<String, EdgelessMutationError> {
    let translate = |bound: EdgelessBound, allow_zero_span: bool| -> Result<EdgelessBound, EdgelessMutationError> {
      validate_bound(bound, allow_zero_span)?;
      if relative_to_slide && let Some((_, fb)) = frame_ctx {
        Ok(EdgelessBound::new(fb.x + bound.x, fb.y + bound.y, bound.w, bound.h))
      } else {
        Ok(bound)
      }
    };

    let layer_idx = explicit_index.unwrap_or_else(|| self.next_order_key(self.max_layer_index().as_deref(), None));

    let id = match input {
      EdgelessSlideElementInput::EdgelessText(spec) => {
        let world_bound = translate(spec.bound, false)?;
        let id = self.resolve_new_id(spec.id.as_deref(), "etxt")?;
        let mut txn = self.doc.transact_mut();
        let block = create_block(&self.blocks, &mut txn, &id, "myoxus:edgeless-text", 1);
        let children = block.insert(&mut txn, "sys:children", yrs::ArrayPrelim::default());
        block.insert(&mut txn, "prop:xywh", world_bound.to_xywh().as_str());
        block.insert(&mut txn, "prop:index", layer_idx.as_str());
        block.insert(&mut txn, "prop:lockedBySelf", spec.locked_by_self);
        block.insert(&mut txn, "prop:scale", spec.scale);
        block.insert(&mut txn, "prop:rotate", spec.rotate);
        block.insert(&mut txn, "prop:hasMaxWidth", spec.has_max_width);
        block.insert(&mut txn, "prop:color", spec.color.as_str());
        block.insert(&mut txn, "prop:fontFamily", spec.font_family.as_str());
        block.insert(&mut txn, "prop:fontStyle", spec.font_style.as_str());
        block.insert(&mut txn, "prop:fontWeight", spec.font_weight.as_str());
        block.insert(&mut txn, "prop:textAlign", spec.text_align.as_str());
        if let Some(role) = spec.deck_role {
          block.insert(&mut txn, "prop:deckRole", role.as_str());
        }
        if let Some(morph) = spec.morph_key.as_deref().filter(|s| !s.is_empty()) {
          block.insert(&mut txn, "prop:morphKey", morph);
        }
        for rich in &spec.blocks {
          if let Some(cid) = write_rich_block(&self.blocks, &mut txn, rich, &mut self.id_seq) {
            children.push_back(&mut txn, cid.as_str());
          }
        }
        self.surface_children.push_back(&mut txn, id.as_str());
        id
      }
      EdgelessSlideElementInput::Image(spec) => {
        let world_bound = translate(spec.bound, false)?;
        let id = self.resolve_new_id(spec.id.as_deref(), "img")?;
        let mut txn = self.doc.transact_mut();
        let block = create_block(&self.blocks, &mut txn, &id, "myoxus:image", 1);
        let _ = block.insert(&mut txn, "sys:children", yrs::ArrayPrelim::default());
        block.insert(&mut txn, "prop:xywh", world_bound.to_xywh().as_str());
        block.insert(&mut txn, "prop:index", layer_idx.as_str());
        block.insert(&mut txn, "prop:lockedBySelf", spec.locked_by_self);
        block.insert(&mut txn, "prop:rotate", spec.rotate);
        block.insert(&mut txn, "prop:sourceId", spec.source_id.as_str());
        block.insert(&mut txn, "prop:caption", spec.caption.as_str());
        block.insert(
          &mut txn,
          "prop:width",
          if spec.width > 0.0 { spec.width } else { world_bound.w },
        );
        block.insert(
          &mut txn,
          "prop:height",
          if spec.height > 0.0 { spec.height } else { world_bound.h },
        );
        block.insert(&mut txn, "prop:size", spec.size as f64);
        if let Some(role) = spec.deck_role {
          block.insert(&mut txn, "prop:deckRole", role.as_str());
        }
        if let Some(morph) = spec.morph_key.as_deref().filter(|s| !s.is_empty()) {
          block.insert(&mut txn, "prop:morphKey", morph);
        }
        self.surface_children.push_back(&mut txn, id.as_str());
        id
      }
      EdgelessSlideElementInput::Shape(spec) => {
        let world_bound = translate(spec.bound, false)?;
        let id = self.resolve_new_id(spec.id.as_deref(), "shp")?;
        let seed = self.alloc_seed();
        let mut txn = self.doc.transact_mut();
        let map = self
          .elements_map
          .insert(&mut txn, id.clone(), yrs::MapPrelim::default());
        map.insert(&mut txn, "id", id.as_str());
        map.insert(&mut txn, "type", "shape");
        map.insert(&mut txn, "index", layer_idx.as_str());
        map.insert(&mut txn, "seed", seed as f64);
        map.insert(&mut txn, "xywh", world_bound.to_xywh().as_str());
        map.insert(&mut txn, "shapeType", spec.shape_type.as_str());
        map.insert(&mut txn, "shapeStyle", spec.shape_style.as_str());
        map.insert(&mut txn, "filled", spec.filled);
        map.insert(&mut txn, "fillColor", spec.fill_color.as_str());
        map.insert(&mut txn, "strokeColor", spec.stroke_color.as_str());
        map.insert(&mut txn, "strokeWidth", spec.stroke_width);
        map.insert(&mut txn, "strokeStyle", spec.stroke_style.as_str());
        map.insert(&mut txn, "radius", spec.radius);
        map.insert(&mut txn, "rotate", spec.rotate);
        map.insert(&mut txn, "roughness", spec.roughness);
        map.insert(&mut txn, "opacity", spec.opacity.clamp(0.0, 1.0));
        map.insert(&mut txn, "lockedBySelf", spec.locked_by_self);
        map.insert(&mut txn, "color", spec.color.as_str());
        map.insert(&mut txn, "fontFamily", spec.font_family.as_str());
        map.insert(&mut txn, "fontSize", spec.font_size);
        map.insert(&mut txn, "fontWeight", spec.font_weight.as_str());
        map.insert(&mut txn, "fontStyle", spec.font_style.as_str());
        map.insert(&mut txn, "textAlign", spec.text_align.as_str());
        map.insert(&mut txn, "textHorizontalAlign", spec.text_align.as_str());
        map.insert(&mut txn, "textVerticalAlign", spec.text_vertical_align.as_str());
        if !spec.contour.is_empty() {
          let pts: Vec<Any> = spec
            .contour
            .iter()
            .map(|[x, y]| Any::Array(vec![Any::from(*x), Any::from(*y)].into()))
            .collect();
          map.insert(&mut txn, "contour", Any::Array(pts.into()));
        }
        if let Some(text_str) = &spec.text {
          let text = map.insert(&mut txn, "text", yrs::TextPrelim::new(""));
          if !text_str.is_empty() {
            text.insert(&mut txn, 0, text_str);
          }
        }
        if let Some(role) = spec.deck_role {
          map.insert(&mut txn, "deckRole", role.as_str());
        }
        if let Some(morph) = spec.morph_key.as_deref().filter(|s| !s.is_empty()) {
          map.insert(&mut txn, "morphKey", morph);
        }
        id
      }
      EdgelessSlideElementInput::SurfaceText(spec) => {
        let world_bound = translate(spec.bound, false)?;
        let id = self.resolve_new_id(spec.id.as_deref(), "txt")?;
        let seed = self.alloc_seed();
        let mut txn = self.doc.transact_mut();
        let map = self
          .elements_map
          .insert(&mut txn, id.clone(), yrs::MapPrelim::default());
        map.insert(&mut txn, "id", id.as_str());
        map.insert(&mut txn, "type", "text");
        map.insert(&mut txn, "index", layer_idx.as_str());
        map.insert(&mut txn, "seed", seed as f64);
        map.insert(&mut txn, "xywh", world_bound.to_xywh().as_str());
        let text = map.insert(&mut txn, "text", yrs::TextPrelim::new(""));
        if !spec.text.is_empty() {
          text.insert(&mut txn, 0, &spec.text);
        }
        map.insert(&mut txn, "color", spec.color.as_str());
        map.insert(&mut txn, "fontFamily", spec.font_family.as_str());
        map.insert(&mut txn, "fontSize", spec.font_size);
        map.insert(&mut txn, "fontWeight", spec.font_weight.as_str());
        map.insert(&mut txn, "fontStyle", spec.font_style.as_str());
        map.insert(&mut txn, "textAlign", spec.text_align.as_str());
        map.insert(&mut txn, "rotate", spec.rotate);
        map.insert(&mut txn, "hasMaxWidth", spec.has_max_width);
        map.insert(&mut txn, "lockedBySelf", spec.locked_by_self);
        if let Some(role) = spec.deck_role {
          map.insert(&mut txn, "deckRole", role.as_str());
        }
        if let Some(morph) = spec.morph_key.as_deref().filter(|s| !s.is_empty()) {
          map.insert(&mut txn, "morphKey", morph);
        }
        id
      }
      EdgelessSlideElementInput::Connector(spec) => {
        let world_bound = translate(spec.bound, true)?;
        let src = self.normalize_connector_endpoint(&spec.source, frame_ctx.map(|(_, b)| b), relative_to_slide)?;
        let tgt = self.normalize_connector_endpoint(&spec.target, frame_ctx.map(|(_, b)| b), relative_to_slide)?;
        let id = self.resolve_new_id(spec.id.as_deref(), "con")?;
        let seed = self.alloc_seed();
        let mut txn = self.doc.transact_mut();
        let map = self
          .elements_map
          .insert(&mut txn, id.clone(), yrs::MapPrelim::default());
        map.insert(&mut txn, "id", id.as_str());
        map.insert(&mut txn, "type", "connector");
        map.insert(&mut txn, "index", layer_idx.as_str());
        map.insert(&mut txn, "seed", seed as f64);
        map.insert(&mut txn, "xywh", world_bound.to_xywh().as_str());
        map.insert(&mut txn, "mode", f64::from(spec.mode));
        map.insert(&mut txn, "stroke", spec.stroke.as_str());
        map.insert(&mut txn, "strokeWidth", spec.stroke_width);
        map.insert(&mut txn, "strokeStyle", spec.stroke_style.as_str());
        map.insert(&mut txn, "rough", spec.rough);
        map.insert(&mut txn, "roughness", 1.4_f64);
        map.insert(&mut txn, "frontEndpointStyle", spec.front_endpoint_style.as_str());
        map.insert(&mut txn, "rearEndpointStyle", spec.rear_endpoint_style.as_str());
        map.insert(&mut txn, "lockedBySelf", spec.locked_by_self);
        map.insert(&mut txn, "source", endpoint_to_any(&src));
        map.insert(&mut txn, "target", endpoint_to_any(&tgt));
        if let Some(role) = spec.deck_role {
          map.insert(&mut txn, "deckRole", role.as_str());
        }
        if let Some(morph) = spec.morph_key.as_deref().filter(|s| !s.is_empty()) {
          map.insert(&mut txn, "morphKey", morph);
        }
        id
      }
      EdgelessSlideElementInput::Code(spec) => {
        let mut cloned = spec.clone();
        cloned.bound = translate(spec.bound, false)?;
        let id = self.resolve_new_id(spec.id.as_deref(), "code")?;
        let mut txn = self.doc.transact_mut();
        write_code_block(&self.blocks, &mut txn, &id, &layer_idx, &cloned);
        self.surface_children.push_back(&mut txn, id.as_str());
        id
      }
      EdgelessSlideElementInput::Latex(spec) => {
        let mut cloned = spec.clone();
        cloned.bound = translate(spec.bound, false)?;
        let id = self.resolve_new_id(spec.id.as_deref(), "ltx")?;
        let mut txn = self.doc.transact_mut();
        write_latex_block(&self.blocks, &mut txn, &id, &layer_idx, &cloned);
        self.surface_children.push_back(&mut txn, id.as_str());
        id
      }
      EdgelessSlideElementInput::Mermaid(spec) => {
        let mut cloned = spec.clone();
        cloned.bound = translate(spec.bound, false)?;
        let id = self.resolve_new_id(spec.id.as_deref(), "mmd")?;
        let mut txn = self.doc.transact_mut();
        write_mermaid_block(&self.blocks, &mut txn, &id, &layer_idx, &cloned);
        self.surface_children.push_back(&mut txn, id.as_str());
        id
      }
      EdgelessSlideElementInput::Bpmn(spec) => {
        let mut cloned = spec.clone();
        cloned.bound = translate(spec.bound, false)?;
        let id = self.resolve_new_id(spec.id.as_deref(), "bpmn")?;
        let mut txn = self.doc.transact_mut();
        write_bpmn_block(&self.blocks, &mut txn, &id, &layer_idx, &cloned, &mut self.id_seq);
        self.surface_children.push_back(&mut txn, id.as_str());
        id
      }
    };

    if let Some((fid, _)) = frame_ctx {
      let mut txn = self.doc.transact_mut();
      if let Ok(fb) = self.get_frame_block(&txn, fid) {
        let child_map = match fb.get(&txn, "prop:childElementIds") {
          Some(Out::YMap(m)) => m,
          _ => fb.insert(&mut txn, "prop:childElementIds", yrs::MapPrelim::default()),
        };
        child_map.insert(&mut txn, id.as_str(), true);
      }
    }

    Ok(id)
  }

  fn resolve_new_id(&mut self, explicit: Option<&str>, prefix: &str) -> Result<String, EdgelessMutationError> {
    match explicit.map(str::trim).filter(|s| !s.is_empty()) {
      Some(id) => {
        let exists = {
          let txn = self.doc.transact();
          self.blocks.get(&txn, id).is_some() || self.elements_map.get(&txn, id).is_some()
        };
        if exists {
          return Err(EdgelessMutationError::InvalidOperation(format!(
            "element ID '{id}' already exists"
          )));
        }
        Ok(id.to_string())
      }
      None => Ok(self.alloc_id(prefix)),
    }
  }

  fn normalize_connector_endpoint(
    &self,
    endpoint: &EdgelessConnectorEndpoint,
    frame_bound: Option<EdgelessBound>,
    relative_to_slide: bool,
  ) -> Result<EdgelessConnectorEndpoint, EdgelessMutationError> {
    if let Some(target_id) = endpoint.id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
      let exists = {
        let txn = self.doc.transact();
        self.blocks.get(&txn, target_id).is_some() || self.elements_map.get(&txn, target_id).is_some()
      };
      if !exists {
        return Err(EdgelessMutationError::ElementNotFound(target_id.to_string()));
      }
      if let Some([x, y]) = endpoint.position
        && (!x.is_finite() || !y.is_finite() || !(0.0..=1.0).contains(&x) || !(0.0..=1.0).contains(&y))
      {
        return Err(EdgelessMutationError::InvalidOperation(
          "attached connector endpoint position must be normalized within [0.0, 1.0]".to_string(),
        ));
      }
      Ok(EdgelessConnectorEndpoint {
        id: Some(target_id.to_string()),
        position: endpoint.position,
      })
    } else {
      let position = match endpoint.position {
        Some([x, y]) => {
          if !x.is_finite() || !y.is_finite() {
            return Err(EdgelessMutationError::InvalidOperation(
              "connector endpoint coordinates must be finite".to_string(),
            ));
          }
          if relative_to_slide && let Some(fb) = frame_bound {
            Some([fb.x + x, fb.y + y])
          } else {
            Some([x, y])
          }
        }
        None => None,
      };
      Ok(EdgelessConnectorEndpoint { id: None, position })
    }
  }

  fn resolve_owning_frame_bound(
    &self,
    element_id: &str,
    explicit_frame_id: Option<&str>,
  ) -> Result<Option<(String, EdgelessBound)>, EdgelessMutationError> {
    if let Some(fid) = explicit_frame_id {
      let txn = self.doc.transact();
      let fb = self.get_frame_block(&txn, fid)?;
      let bound = map_string(&fb, &txn, "prop:xywh")
        .and_then(|s| EdgelessBound::from_xywh(&s))
        .unwrap_or_default();
      return Ok(Some((fid.to_string(), bound)));
    }
    if let Ok(deck) = read_edgeless_deck_from_doc(self.doc) {
      for frame in deck.frames {
        if frame.elements.iter().any(|el| el.id() == element_id) {
          return Ok(Some((frame.id, frame.bound)));
        }
      }
    }
    Ok(None)
  }

  fn collect_frame_member_ids(&self, frame_id: &str) -> Vec<String> {
    let Ok(deck) = read_edgeless_deck_from_doc(self.doc) else {
      return Vec::new();
    };
    let Some(frame) = deck.frames.into_iter().find(|f| f.id == frame_id) else {
      return Vec::new();
    };
    frame.elements.into_iter().map(|e| e.id().to_string()).collect()
  }

  fn delete_element_internal(&mut self, element_id: &str) -> Vec<String> {
    let mut to_remove: Vec<String> = Vec::new();
    let mut visited: HashSet<String> = HashSet::new();
    {
      let txn = self.doc.transact();
      self.collect_delete_cascade(&txn, element_id, &mut visited, &mut to_remove, 0);
    }

    let mut deleted_top_or_members = Vec::new();
    let mut deleted_set = HashSet::new();
    {
      let mut txn = self.doc.transact_mut();
      for id in &to_remove {
        if self.blocks.get(&txn, id.as_str()).is_some() {
          self.blocks.remove(&mut txn, id.as_str());
          remove_from_yarray(&self.surface_children, &mut txn, id);
          deleted_set.insert(id.clone());
          deleted_top_or_members.push(id.clone());
        } else if self.elements_map.get(&txn, id.as_str()).is_some() {
          self.elements_map.remove(&mut txn, id.as_str());
          deleted_set.insert(id.clone());
          deleted_top_or_members.push(id.clone());
        }
      }
    }

    if !deleted_set.is_empty() {
      self.scrub_dangling_references(&deleted_set);
    }
    deleted_top_or_members
  }

  fn collect_delete_cascade(
    &self,
    txn: &impl ReadTxn,
    id: &str,
    visited: &mut HashSet<String>,
    out: &mut Vec<String>,
    depth: usize,
  ) {
    if depth > 24 || !visited.insert(id.to_string()) {
      return;
    }
    if let Some(Out::YMap(block)) = self.blocks.get(txn, id) {
      if resolve_flavour(&map_string(&block, txn, "sys:flavour").unwrap_or_default()) == "myoxus:frame" {
        return;
      }
      out.push(id.to_string());
      if let Some(Out::YArray(children)) = block.get(txn, "sys:children") {
        for v in children.iter(txn) {
          if let Out::Any(Any::String(cid)) = v {
            self.collect_delete_cascade(txn, cid.as_ref(), visited, out, depth + 1);
          }
        }
      }
      return;
    }
    if let Some(Out::YMap(el)) = self.elements_map.get(txn, id) {
      out.push(id.to_string());
      if map_string(&el, txn, "type").as_deref() == Some("group") {
        for cid in read_bool_map_keys(&el, txn, "children") {
          self.collect_delete_cascade(txn, &cid, visited, out, depth + 1);
        }
      }
    }
  }

  /// Removes deleted IDs from every frame's `prop:childElementIds`, prunes deleted children from
  /// surviving groups (deleting groups that become empty to fixed point), and clears dangling
  /// connector `source.id` / `target.id` references across the entire deck.
  fn scrub_dangling_references(&mut self, initial_deleted: &HashSet<String>) {
    let mut removed = initial_deleted.clone();
    let mut txn = self.doc.transact_mut();

    // Fixed-point group pruning.
    loop {
      let mut newly_emptied = Vec::new();
      let group_ids: Vec<String> = self
        .elements_map
        .iter(&txn)
        .filter_map(|(k, v)| match v {
          Out::YMap(m) if map_string(&m, &txn, "type").as_deref() == Some("group") => Some(k.to_string()),
          _ => None,
        })
        .collect();
      for gid in group_ids {
        let Some(Out::YMap(gm)) = self.elements_map.get(&txn, gid.as_str()) else {
          continue;
        };
        let Some(Out::YMap(cmap)) = gm.get(&txn, "children") else {
          continue;
        };
        let mut pruned_any = false;
        let current_keys: Vec<String> = cmap.iter(&txn).map(|(k, _)| k.to_string()).collect();
        for ck in current_keys {
          if removed.contains(&ck) {
            cmap.remove(&mut txn, ck.as_str());
            pruned_any = true;
          }
        }
        if pruned_any && cmap.len(&txn) == 0 {
          newly_emptied.push(gid);
        }
      }
      if newly_emptied.is_empty() {
        break;
      }
      for gid in newly_emptied {
        self.elements_map.remove(&mut txn, gid.as_str());
        removed.insert(gid);
      }
    }

    // Prune frame `prop:childElementIds`.
    let frame_ids: Vec<String> = self
      .blocks
      .iter(&txn)
      .filter_map(|(k, v)| match v {
        Out::YMap(b) if resolve_flavour(&map_string(&b, &txn, "sys:flavour").unwrap_or_default()) == "myoxus:frame" => {
          Some(k.to_string())
        }
        _ => None,
      })
      .collect();
    for fid in frame_ids {
      if let Some(Out::YMap(fb)) = self.blocks.get(&txn, fid.as_str())
        && let Some(Out::YMap(cids)) = fb.get(&txn, "prop:childElementIds")
      {
        for rid in &removed {
          cids.remove(&mut txn, rid.as_str());
        }
      }
    }

    // Scrub dangling connector endpoint IDs while retaining any explicit position.
    let connector_ids: Vec<String> = self
      .elements_map
      .iter(&txn)
      .filter_map(|(k, v)| match v {
        Out::YMap(m) if map_string(&m, &txn, "type").as_deref() == Some("connector") => Some(k.to_string()),
        _ => None,
      })
      .collect();
    for cid in connector_ids {
      let Some(Out::YMap(cm)) = self.elements_map.get(&txn, cid.as_str()) else {
        continue;
      };
      for endpoint_key in ["source", "target"] {
        let ep_json = cm.get(&txn, endpoint_key).and_then(|v| out_to_json(v, &txn, 0));
        if let Some(obj) = ep_json.as_ref().and_then(serde_json::Value::as_object)
          && let Some(target_id) = obj.get("id").and_then(serde_json::Value::as_str)
          && removed.contains(target_id)
        {
          let pos = obj
            .get("position")
            .and_then(serde_json::Value::as_array)
            .and_then(|arr| {
              let x = arr.first()?.as_f64()?;
              let y = arr.get(1)?.as_f64()?;
              (x.is_finite() && y.is_finite()).then_some([x, y])
            });
          // Detached connector clears `id`; if its old position was normalized [0..1], convert
          // to a safe world anchor from the connector's own bound.
          let fallback_bound = map_string(&cm, &txn, "xywh")
            .and_then(|s| EdgelessBound::from_xywh(&s))
            .unwrap_or_default();
          let detached_pos = match pos {
            Some([x, y]) if (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y) => {
              if endpoint_key == "source" {
                Some([fallback_bound.x, fallback_bound.y])
              } else {
                Some([fallback_bound.max_x(), fallback_bound.max_y()])
              }
            }
            other => other,
          };
          cm.insert(
            &mut txn,
            endpoint_key,
            endpoint_to_any(&EdgelessConnectorEndpoint {
              id: None,
              position: detached_pos,
            }),
          );
        }
      }
    }
  }

  fn assign_monotonic_presentation_indices(&mut self, ordered_frame_ids: &[String]) {
    let mut txn = self.doc.transact_mut();
    let mut prev: Option<String> = None;
    for fid in ordered_frame_ids {
      let next_key = generate_base_key_between(prev.as_deref(), None)
        .unwrap_or_else(|_| format!("a{}", prev.as_deref().unwrap_or("")));
      if let Some(Out::YMap(fb)) = self.blocks.get(&txn, fid.as_str()) {
        fb.insert(&mut txn, "prop:presentationIndex", next_key.as_str());
      }
      prev = Some(next_key);
    }
  }

  fn reflow_frames_horizontally(&mut self, ordered_frame_ids: &[String]) {
    let mut next_x = 0.0_f64;
    for fid in ordered_frame_ids {
      let bound = {
        let txn = self.doc.transact();
        let Some(Out::YMap(fb)) = self.blocks.get(&txn, fid.as_str()) else {
          continue;
        };
        map_string(&fb, &txn, "prop:xywh")
          .and_then(|s| EdgelessBound::from_xywh(&s))
          .unwrap_or_else(|| EdgelessBound::new(0.0, 0.0, 960.0, 540.0))
      };
      let dx = next_x - bound.x;
      let dy = 0.0 - bound.y;
      let new_bound = EdgelessBound::new(next_x, 0.0, bound.w, bound.h);
      next_x += bound.w + FRAME_HORIZONTAL_GAP;
      if dx.abs() <= 1e-9 && dy.abs() <= 1e-9 {
        continue;
      }
      {
        let mut txn = self.doc.transact_mut();
        if let Some(Out::YMap(fb)) = self.blocks.get(&txn, fid.as_str()) {
          fb.insert(&mut txn, "prop:xywh", new_bound.to_xywh().as_str());
        }
      }
      self.translate_frame_members(fid, dx, dy);
    }
  }

  fn translate_frame_members(&mut self, frame_id: &str, dx: f64, dy: f64) {
    let members = self.collect_frame_member_ids(frame_id);
    let mut txn = self.doc.transact_mut();
    for id in members {
      if let Some(Out::YMap(block)) = self.blocks.get(&txn, id.as_str()) {
        if let Some(b) = map_string(&block, &txn, "prop:xywh").and_then(|s| EdgelessBound::from_xywh(&s)) {
          let shifted = EdgelessBound::new(b.x + dx, b.y + dy, b.w, b.h);
          block.insert(&mut txn, "prop:xywh", shifted.to_xywh().as_str());
        }
        continue;
      }
      if let Some(Out::YMap(el)) = self.elements_map.get(&txn, id.as_str()) {
        if let Some(b) = map_string(&el, &txn, "xywh").and_then(|s| EdgelessBound::from_xywh(&s)) {
          let shifted = EdgelessBound::new(b.x + dx, b.y + dy, b.w, b.h);
          el.insert(&mut txn, "xywh", shifted.to_xywh().as_str());
        }
        if map_string(&el, &txn, "type").as_deref() == Some("connector") {
          for ep_key in ["source", "target"] {
            if let Some(ep_json) = el.get(&txn, ep_key).and_then(|v| out_to_json(v, &txn, 0))
              && ep_json.get("id").and_then(serde_json::Value::as_str).is_none()
              && let Some(pos) = ep_json.get("position").and_then(serde_json::Value::as_array)
              && let (Some(x), Some(y)) = (
                pos.first().and_then(|v| v.as_f64()),
                pos.get(1).and_then(|v| v.as_f64()),
              )
            {
              el.insert(
                &mut txn,
                ep_key,
                endpoint_to_any(&EdgelessConnectorEndpoint {
                  id: None,
                  position: Some([x + dx, y + dy]),
                }),
              );
            }
          }
        }
      }
    }
  }

  fn apply_contrast_color(&mut self, target_id: &str, contrasting_hex: &str) -> bool {
    let offset_kind = self.doc.offset_kind();
    let mut txn = self.doc.transact_mut();
    if let Some(Out::YMap(block)) = self.blocks.get(&txn, target_id) {
      let flavour = resolve_flavour(&map_string(&block, &txn, "sys:flavour").unwrap_or_default()).to_string();
      if map_string(&block, &txn, "prop:textProtection").as_deref() == Some("fixed") {
        return false;
      }
      let mut changed = false;
      if flavour == "myoxus:edgeless-text" {
        block.insert(&mut txn, "prop:color", contrasting_hex);
        changed = true;
      }
      if let Some(Out::YText(text)) = block.get(&txn, "prop:text")
        && recolor_ytext_explicit_colors(&text, &mut txn, contrasting_hex, offset_kind)
      {
        changed = true;
      }
      // Also adapt explicit inline color attributes inside child rich blocks.
      let mut stack: Vec<String> = Vec::new();
      if let Some(Out::YArray(children)) = block.get(&txn, "sys:children") {
        for v in children.iter(&txn) {
          if let Out::Any(Any::String(cid)) = v {
            stack.push(cid.to_string());
          }
        }
      }
      let mut visited = HashSet::new();
      while let Some(cid) = stack.pop() {
        if !visited.insert(cid.clone()) {
          continue;
        }
        let Some(Out::YMap(child)) = self.blocks.get(&txn, cid.as_str()) else {
          continue;
        };
        if map_string(&child, &txn, "prop:textProtection").as_deref() == Some("fixed") {
          continue;
        }
        if let Some(Out::YText(text)) = child.get(&txn, "prop:text")
          && recolor_ytext_explicit_colors(&text, &mut txn, contrasting_hex, offset_kind)
        {
          changed = true;
        }
        if let Some(Out::YArray(grand)) = child.get(&txn, "sys:children") {
          for v in grand.iter(&txn) {
            if let Out::Any(Any::String(gcid)) = v {
              stack.push(gcid.to_string());
            }
          }
        }
      }
      return changed;
    }

    if let Some(Out::YMap(el)) = self.elements_map.get(&txn, target_id) {
      let kind = map_string(&el, &txn, "type").unwrap_or_default();
      if matches!(kind.as_str(), "text" | "shape") {
        el.insert(&mut txn, "color", contrasting_hex);
        if let Some(Out::YText(text)) = el.get(&txn, "text") {
          let _ = recolor_ytext_explicit_colors(&text, &mut txn, contrasting_hex, offset_kind);
        }
        return true;
      }
    }
    false
  }

  fn id_prefix_for_existing(&self, id: &str) -> &'static str {
    let txn = self.doc.transact();
    if let Some(Out::YMap(block)) = self.blocks.get(&txn, id) {
      return match resolve_flavour(&map_string(&block, &txn, "sys:flavour").unwrap_or_default()) {
        "myoxus:edgeless-text" => "etxt",
        "myoxus:image" => "img",
        "myoxus:note" => "note",
        "myoxus:code" => "code",
        "myoxus:latex" => "ltx",
        "myoxus:mermaid" => "mmd",
        "myoxus:bpmn" => "bpmn",
        _ => "blk",
      };
    }
    if let Some(Out::YMap(el)) = self.elements_map.get(&txn, id) {
      return match map_string(&el, &txn, "type").as_deref() {
        Some("shape") => "shp",
        Some("text") => "txt",
        Some("connector") => "con",
        Some("group") => "grp",
        _ => "el",
      };
    }
    "el"
  }

  fn clone_member_element(
    &mut self,
    old_id: &str,
    new_id: &str,
    dx: f64,
    dy: f64,
    id_remap: &HashMap<String, String>,
  ) -> bool {
    let is_block = {
      let txn = self.doc.transact();
      matches!(self.blocks.get(&txn, old_id), Some(Out::YMap(_)))
    };

    if is_block {
      let cloned_ok = self.clone_block_recursive(old_id, new_id, dx, dy, true);
      if cloned_ok {
        let mut txn = self.doc.transact_mut();
        self.surface_children.push_back(&mut txn, new_id);
      }
      return cloned_ok;
    }

    // Clone surface element.
    let snapshot: Option<(String, Vec<(String, ClonedProp)>)> = {
      let txn = self.doc.transact();
      self.elements_map.get(&txn, old_id).and_then(|v| match v {
        Out::YMap(el) => {
          let kind = map_string(&el, &txn, "type")?;
          let mut props = Vec::new();
          for (k, val) in el.iter(&txn) {
            if matches!(k, "id" | "seed") {
              continue;
            }
            if let Some(cp) = capture_prop(&val, &txn) {
              props.push((k.to_string(), cp));
            }
          }
          Some((kind, props))
        }
        _ => None,
      })
    };

    let Some((kind, props)) = snapshot else {
      return false;
    };
    let seed = self.alloc_seed();
    let mut txn = self.doc.transact_mut();
    let map = self
      .elements_map
      .insert(&mut txn, new_id.to_string(), yrs::MapPrelim::default());
    map.insert(&mut txn, "id", new_id);
    map.insert(&mut txn, "seed", seed as f64);
    for (k, val) in props {
      if k == "xywh"
        && let ClonedProp::Any(Any::String(ref raw)) = val
        && let Some(b) = EdgelessBound::from_xywh(raw)
      {
        let shifted = EdgelessBound::new(b.x + dx, b.y + dy, b.w, b.h);
        map.insert(&mut txn, "xywh", shifted.to_xywh().as_str());
        continue;
      }
      if kind == "group"
        && k == "children"
        && let ClonedProp::BoolMap(ref keys) = val
      {
        let cmap = map.insert(&mut txn, "children", yrs::MapPrelim::default());
        for old_child in keys {
          let mapped = id_remap.get(old_child).unwrap_or(old_child);
          cmap.insert(&mut txn, mapped.as_str(), true);
        }
        continue;
      }
      if kind == "connector"
        && (k == "source" || k == "target")
        && let ClonedProp::Any(ref any) = val
      {
        let remapped = remap_and_shift_connector_endpoint(any, dx, dy, id_remap);
        map.insert(&mut txn, k, remapped);
        continue;
      }
      write_cloned_prop(&map, &mut txn, &k, &val);
    }
    true
  }

  fn clone_block_recursive(&mut self, old_id: &str, new_id: &str, dx: f64, dy: f64, shift_xywh: bool) -> bool {
    type CapturedBlock = (String, u32, Vec<String>, Vec<(String, ClonedProp)>);
    let captured: Option<CapturedBlock> = {
      let txn = self.doc.transact();
      self.blocks.get(&txn, old_id).and_then(|v| match v {
        Out::YMap(block) => {
          let flavour = map_string(&block, &txn, "sys:flavour")?;
          let version = map_f64(&block, &txn, "sys:version").unwrap_or(1.0) as u32;
          let mut children = Vec::new();
          if let Some(Out::YArray(arr)) = block.get(&txn, "sys:children") {
            for item in arr.iter(&txn) {
              if let Out::Any(Any::String(s)) = item {
                children.push(s.to_string());
              }
            }
          }
          let mut props = Vec::new();
          for (k, val) in block.iter(&txn) {
            if matches!(k, "sys:id" | "sys:flavour" | "sys:version" | "sys:children") {
              continue;
            }
            if let Some(cp) = capture_prop(&val, &txn) {
              props.push((k.to_string(), cp));
            }
          }
          Some((flavour, version, children, props))
        }
        _ => None,
      })
    };

    let Some((flavour, version, children, props)) = captured else {
      return false;
    };

    let mut new_child_ids = Vec::with_capacity(children.len());
    for old_child in &children {
      let cid = self.alloc_id("blk");
      if self.clone_block_recursive(old_child, &cid, 0.0, 0.0, false) {
        new_child_ids.push(cid);
      }
    }

    let mut txn = self.doc.transact_mut();
    let block = create_block(&self.blocks, &mut txn, new_id, &flavour, version);
    let child_arr = block.insert(&mut txn, "sys:children", yrs::ArrayPrelim::default());
    for cid in &new_child_ids {
      child_arr.push_back(&mut txn, cid.as_str());
    }
    for (k, val) in props {
      if shift_xywh
        && k == "prop:xywh"
        && let ClonedProp::Any(Any::String(ref raw)) = val
        && let Some(b) = EdgelessBound::from_xywh(raw)
      {
        let shifted = EdgelessBound::new(b.x + dx, b.y + dy, b.w, b.h);
        block.insert(&mut txn, "prop:xywh", shifted.to_xywh().as_str());
        continue;
      }
      write_cloned_prop(&block, &mut txn, &k, &val);
    }
    true
  }

  /// Synchronizes all `deckRole == "slide-number"` elements across top-level frames in
  /// presentation order (1-based for visible slides, empty string for hidden slides), matching
  /// `EdgelessFrameManager.syncSlideNumberElements`.
  fn sync_slide_numbers(&mut self) {
    let Ok(deck) = read_edgeless_deck_from_doc(self.doc) else {
      return;
    };
    if deck.frames.is_empty() {
      return;
    }

    let total_visible = deck.frames.iter().filter(|f| !f.hidden).count();
    let mut visible_num_by_frame: HashMap<String, Option<usize>> = HashMap::new();
    let mut seq = 0_usize;
    for frame in &deck.frames {
      if frame.hidden {
        visible_num_by_frame.insert(frame.id.clone(), None);
      } else {
        seq += 1;
        visible_num_by_frame.insert(frame.id.clone(), Some(seq));
      }
    }

    // Discover dominant slide-number format pattern from the first non-empty visible slide-number.
    let mut dominant_pattern = String::new();
    for frame in &deck.frames {
      if frame.hidden {
        continue;
      }
      for el in &frame.elements {
        if el.deck_role() != Some(DeckRole::SlideNumber) {
          continue;
        }
        let sample = self.read_slide_number_text(el.id());
        if !sample.trim().is_empty() {
          dominant_pattern = sample;
          break;
        }
      }
      if !dominant_pattern.is_empty() {
        break;
      }
    }

    for frame in &deck.frames {
      let slide_num = visible_num_by_frame.get(&frame.id).copied().flatten();
      for el in &frame.elements {
        if el.deck_role() != Some(DeckRole::SlideNumber) {
          continue;
        }
        let current = self.read_slide_number_text(el.id());
        let next = match slide_num {
          None => String::new(),
          Some(index) => {
            let template = if current.trim().is_empty() {
              dominant_pattern.as_str()
            } else {
              current.as_str()
            };
            format_slide_number_text(template, index, total_visible)
          }
        };
        if current != next {
          self.write_slide_number_text(el.id(), &next);
        }
      }
    }
  }

  fn read_slide_number_text(&self, element_id: &str) -> String {
    let txn = self.doc.transact();
    if let Some(Out::YMap(block)) = self.blocks.get(&txn, element_id) {
      if let Some(Out::YArray(children)) = block.get(&txn, "sys:children") {
        for v in children.iter(&txn) {
          if let Out::Any(Any::String(cid)) = v
            && let Some(Out::YMap(child)) = self.blocks.get(&txn, cid.as_ref())
            && let Some(text) = read_text_or_string(&child, &txn, "prop:text")
          {
            return text;
          }
        }
      }
      return read_text_or_string(&block, &txn, "prop:text").unwrap_or_default();
    }
    if let Some(Out::YMap(el)) = self.elements_map.get(&txn, element_id) {
      return read_text_or_string(&el, &txn, "text").unwrap_or_default();
    }
    String::new()
  }

  fn write_slide_number_text(&mut self, element_id: &str, value: &str) {
    let mut txn = self.doc.transact_mut();
    if let Some(Out::YMap(block)) = self.blocks.get(&txn, element_id) {
      if let Some(Out::YArray(children)) = block.get(&txn, "sys:children") {
        let first_cid = children.iter(&txn).find_map(|v| match v {
          Out::Any(Any::String(cid)) => Some(cid.to_string()),
          _ => None,
        });
        if let Some(cid) = first_cid
          && let Some(Out::YMap(child)) = self.blocks.get(&txn, cid.as_str())
        {
          replace_ytext_preserving_first_attrs(&child, &mut txn, "prop:text", value);
          return;
        }
      }
      replace_ytext_preserving_first_attrs(&block, &mut txn, "prop:text", value);
      return;
    }
    if let Some(Out::YMap(el)) = self.elements_map.get(&txn, element_id) {
      replace_ytext_preserving_first_attrs(&el, &mut txn, "text", value);
    }
  }
}

/// Normalizes `aspectRatio` strictly to `"16:9" | "4:3" | "custom"` so Virgultum's
/// `normalizePresentationDeckMeta` Zod schema never discards deck metadata.
pub fn normalize_aspect_ratio_strict(raw: Option<&str>, slide_size: Option<(f64, f64)>) -> String {
  if let Some(v) = raw.map(str::trim).filter(|s| !s.is_empty()) {
    match v {
      "16:9" => return "16:9".to_string(),
      "4:3" => return "4:3".to_string(),
      "custom" => return "custom".to_string(),
      _ => {}
    }
  }
  if let Some((w, h)) = slide_size
    && w.is_finite()
    && h.is_finite()
    && w > 0.0
    && h > 0.0
  {
    let r = w / h;
    if (r - 16.0 / 9.0).abs() < 0.03 {
      return "16:9".to_string();
    }
    if (r - 4.0 / 3.0).abs() < 0.03 {
      return "4:3".to_string();
    }
    return "custom".to_string();
  }
  if raw.is_some_and(|s| !s.trim().is_empty()) {
    "custom".to_string()
  } else {
    "16:9".to_string()
  }
}

/// Formats a 1-based slide number while preserving an existing pattern such as `"1 / 5"`,
/// `"Slide 2 of 8"`, or `"1"`. Mirrors `formatSlideNumberText` in Virgultum.
pub fn format_slide_number_text(existing: &str, index: usize, total: usize) -> String {
  let trimmed = existing.trim();
  if trimmed.is_empty() || trimmed == "#" || trimmed == "<#>" {
    return index.to_string();
  }
  // Look for "<prefix><num1><sep><num2><suffix>" where sep is `/`, `of`, `von`, `sur`, `de`.
  if let Some(formatted) = try_format_of_pattern(existing, index, total) {
    return formatted;
  }
  // Look for single number "<prefix><num><suffix>".
  let bytes = existing.as_bytes();
  let mut start = None;
  let mut end = None;
  for (i, &b) in bytes.iter().enumerate() {
    if b.is_ascii_digit() {
      if start.is_none() {
        start = Some(i);
      }
      end = Some(i + 1);
    } else if start.is_some() {
      break;
    }
  }
  if let (Some(s), Some(e)) = (start, end) {
    // Ensure there are no later digits after `e`.
    if !bytes[e..].iter().any(|b| b.is_ascii_digit()) {
      return format!("{}{index}{}", &existing[..s], &existing[e..]);
    }
  }
  existing.to_string()
}

fn try_format_of_pattern(existing: &str, index: usize, total: usize) -> Option<String> {
  let bytes = existing.as_bytes();
  let mut i = 0;
  while i < bytes.len() && !bytes[i].is_ascii_digit() {
    i += 1;
  }
  let n1_start = i;
  while i < bytes.len() && bytes[i].is_ascii_digit() {
    i += 1;
  }
  let n1_end = i;
  if n1_start == n1_end {
    return None;
  }
  let sep_start = i;
  while i < bytes.len() && !bytes[i].is_ascii_digit() {
    i += 1;
  }
  let sep_end = i;
  let sep_trimmed = existing[sep_start..sep_end].trim().to_ascii_lowercase();
  if !matches!(sep_trimmed.as_str(), "/" | "of" | "von" | "sur" | "de") {
    return None;
  }
  let n2_start = i;
  while i < bytes.len() && bytes[i].is_ascii_digit() {
    i += 1;
  }
  let n2_end = i;
  if n2_start == n2_end || bytes[n2_end..].iter().any(|b| b.is_ascii_digit()) {
    return None;
  }
  Some(format!(
    "{}{index}{}{total}{}",
    &existing[..n1_start],
    &existing[sep_start..sep_end],
    &existing[n2_end..]
  ))
}

fn validate_bound(bound: EdgelessBound, allow_zero_span: bool) -> Result<(), EdgelessMutationError> {
  if !bound.x.is_finite() || !bound.y.is_finite() || !bound.w.is_finite() || !bound.h.is_finite() {
    return Err(EdgelessMutationError::InvalidOperation(
      "element coordinates and dimensions must be finite numbers".to_string(),
    ));
  }
  if bound.w < 0.0 || bound.h < 0.0 || (!allow_zero_span && (bound.w <= 0.0 || bound.h <= 0.0)) {
    return Err(EdgelessMutationError::InvalidOperation(
      "element width and height must be positive".to_string(),
    ));
  }
  Ok(())
}

fn compare_frame_meta(a: &FrameMeta, b: &FrameMeta) -> Ordering {
  match (a.presentation_index.as_deref(), b.presentation_index.as_deref()) {
    (Some(ap), Some(bp)) => match ap.cmp(bp) {
      Ordering::Equal => a.index.cmp(&b.index).then_with(|| a.id.cmp(&b.id)),
      other => other,
    },
    (Some(_), None) => Ordering::Less,
    (None, Some(_)) => Ordering::Greater,
    (None, None) => a.index.cmp(&b.index).then_with(|| a.id.cmp(&b.id)),
  }
}

fn read_bool_map_keys(parent: &yrs::MapRef, txn: &impl ReadTxn, key: &str) -> Vec<String> {
  let mut keys = Vec::new();
  if let Some(val) = parent.get(txn, key) {
    match val {
      Out::YMap(map) => {
        for (k, v) in map.iter(txn) {
          if matches!(v, Out::Any(Any::Bool(true))) {
            keys.push(k.to_string());
          }
        }
      }
      Out::Any(Any::Map(map)) => {
        for (k, v) in map.iter() {
          if matches!(v, Any::Bool(true)) {
            keys.push(k.clone());
          }
        }
      }
      _ => {}
    }
  }
  keys.sort();
  keys
}

fn remove_from_yarray(array: &yrs::ArrayRef, txn: &mut yrs::TransactionMut<'_>, target: &str) {
  let mut positions = Vec::new();
  for (idx, val) in array.iter(txn).enumerate() {
    if let Out::Any(Any::String(s)) = val
      && s.as_ref() == target
    {
      positions.push(idx as u32);
    }
  }
  for pos in positions.into_iter().rev() {
    array.remove(txn, pos);
  }
}

fn set_or_replace_ytext(map: &yrs::MapRef, txn: &mut yrs::TransactionMut<'_>, key: &str, value: &str) {
  if let Some(Out::YText(text)) = map.get(txn, key) {
    if text.get_string(txn) == value {
      return;
    }
    let len = text.len(txn);
    if len > 0 {
      text.remove_range(txn, 0, len);
    }
    if !value.is_empty() {
      text.insert(txn, 0, value);
    }
  } else {
    let text = map.insert(txn, key.to_string(), yrs::TextPrelim::new(""));
    if !value.is_empty() {
      text.insert(txn, 0, value);
    }
  }
}

fn replace_ytext_preserving_first_attrs(map: &yrs::MapRef, txn: &mut yrs::TransactionMut<'_>, key: &str, value: &str) {
  if let Some(Out::YText(text)) = map.get(txn, key) {
    if text.get_string(txn) == value {
      return;
    }
    let first_attrs = text
      .diff(txn, YChange::identity)
      .into_iter()
      .find_map(|d| match d.insert {
        Out::Any(Any::String(_)) => d.attributes.map(|a| (*a).clone()),
        _ => None,
      });
    let len = text.len(txn);
    if len > 0 {
      text.remove_range(txn, 0, len);
    }
    if !value.is_empty() {
      if let Some(attrs) = first_attrs {
        text.insert_with_attributes(txn, 0, value, attrs);
      } else {
        text.insert(txn, 0, value);
      }
    }
  } else {
    let text = map.insert(txn, key.to_string(), yrs::TextPrelim::new(""));
    if !value.is_empty() {
      text.insert(txn, 0, value);
    }
  }
}

fn recolor_ytext_explicit_colors(
  text: &yrs::TextRef,
  txn: &mut yrs::TransactionMut<'_>,
  contrasting_hex: &str,
  offset_kind: OffsetKind,
) -> bool {
  let diffs: Vec<(u32, u32, bool)> = {
    let mut offset = 0_u32;
    let mut runs = Vec::new();
    for diff in text.diff(txn, YChange::identity) {
      let chunk_len = match &diff.insert {
        Out::Any(Any::String(s)) => match offset_kind {
          OffsetKind::Bytes => s.len() as u32,
          OffsetKind::Utf16 => s.encode_utf16().count() as u32,
        },
        _ => 1,
      };
      let has_color = diff
        .attributes
        .as_ref()
        .is_some_and(|attrs| attrs.get("color").is_some());
      runs.push((offset, chunk_len, has_color));
      offset = offset.saturating_add(chunk_len);
    }
    runs
  };

  let mut changed = false;
  for (offset, len, has_color) in diffs {
    if has_color && len > 0 {
      let mut attrs = yrs::types::Attrs::new();
      attrs.insert("color".into(), Any::String(contrasting_hex.into()));
      text.format(txn, offset, len, attrs);
      changed = true;
    }
  }
  changed
}

fn replace_rich_children(
  blocks: &yrs::MapRef,
  parent: &yrs::MapRef,
  txn: &mut yrs::TransactionMut<'_>,
  new_blocks: &[EdgelessRichBlock],
  id_seq: &mut Option<u64>,
  old_to_delete: &mut Vec<String>,
) {
  // Collect old rich children recursively before clearing `sys:children`.
  let mut queue = Vec::new();
  if let Some(Out::YArray(children)) = parent.get(txn, "sys:children") {
    for v in children.iter(txn) {
      if let Out::Any(Any::String(cid)) = v {
        queue.push(cid.to_string());
      }
    }
    let len = children.len(txn);
    if len > 0 {
      children.remove_range(txn, 0, len);
    }
  }
  let mut visited = HashSet::new();
  while let Some(cid) = queue.pop() {
    if !visited.insert(cid.clone()) {
      continue;
    }
    old_to_delete.push(cid.clone());
    if let Some(Out::YMap(child)) = blocks.get(txn, cid.as_str())
      && let Some(Out::YArray(nested)) = child.get(txn, "sys:children")
    {
      for v in nested.iter(txn) {
        if let Out::Any(Any::String(ncid)) = v {
          queue.push(ncid.to_string());
        }
      }
    }
  }

  let children = match parent.get(txn, "sys:children") {
    Some(Out::YArray(arr)) => arr,
    _ => parent.insert(txn, "sys:children", yrs::ArrayPrelim::default()),
  };
  for rich in new_blocks {
    if let Some(cid) = write_rich_block(blocks, txn, rich, id_seq) {
      children.push_back(txn, cid.as_str());
    }
  }
}

#[derive(Clone)]
enum ClonedProp {
  Any(Any),
  YText(Vec<(String, Option<yrs::types::Attrs>)>),
  BoolMap(Vec<String>),
  StringMap(Vec<(String, String)>),
  Json(serde_json::Value),
}

fn capture_prop(val: &Out, txn: &impl ReadTxn) -> Option<ClonedProp> {
  match val {
    Out::Any(any) => Some(ClonedProp::Any(any.clone())),
    Out::YText(text) => {
      let mut runs = Vec::new();
      for d in text.diff(txn, YChange::identity) {
        if let Out::Any(Any::String(s)) = d.insert {
          runs.push((s.to_string(), d.attributes.map(|a| (*a).clone())));
        }
      }
      Some(ClonedProp::YText(runs))
    }
    Out::YMap(map) => {
      let mut all_bool = true;
      let mut all_str = true;
      let mut bool_keys = Vec::new();
      let mut str_pairs = Vec::new();
      for (k, v) in map.iter(txn) {
        match v {
          Out::Any(Any::Bool(b)) => {
            all_str = false;
            if b {
              bool_keys.push(k.to_string());
            }
          }
          Out::Any(Any::String(s)) => {
            all_bool = false;
            str_pairs.push((k.to_string(), s.to_string()));
          }
          _ => {
            all_bool = false;
            all_str = false;
          }
        }
      }
      if all_bool {
        bool_keys.sort();
        Some(ClonedProp::BoolMap(bool_keys))
      } else if all_str && !str_pairs.is_empty() {
        str_pairs.sort_by(|a, b| a.0.cmp(&b.0));
        Some(ClonedProp::StringMap(str_pairs))
      } else {
        out_to_json(val.clone(), txn, 0).map(ClonedProp::Json)
      }
    }
    Out::YArray(_) => out_to_json(val.clone(), txn, 0).map(ClonedProp::Json),
    _ => None,
  }
}

fn write_cloned_prop(parent: &yrs::MapRef, txn: &mut yrs::TransactionMut<'_>, key: &str, val: &ClonedProp) {
  match val {
    ClonedProp::Any(any) => {
      parent.insert(txn, key.to_string(), any.clone());
    }
    ClonedProp::YText(runs) => {
      let text = parent.insert(txn, key.to_string(), yrs::TextPrelim::new(""));
      let mut offset = 0_u32;
      for (chunk, attrs) in runs {
        if chunk.is_empty() {
          continue;
        }
        if let Some(a) = attrs {
          text.insert_with_attributes(txn, offset, chunk, a.clone());
        } else {
          text.insert(txn, offset, chunk);
        }
        offset = text.len(txn);
      }
    }
    ClonedProp::BoolMap(keys) => {
      let map = parent.insert(txn, key.to_string(), yrs::MapPrelim::default());
      for k in keys {
        map.insert(txn, k.as_str(), true);
      }
    }
    ClonedProp::StringMap(pairs) => {
      let map = parent.insert(txn, key.to_string(), yrs::MapPrelim::default());
      for (k, v) in pairs {
        map.insert(txn, k.as_str(), v.as_str());
      }
    }
    ClonedProp::Json(jv) => {
      let _ = insert_snapshot_value(parent, txn, key.to_string(), jv);
    }
  }
}

fn remap_and_shift_connector_endpoint(any: &Any, dx: f64, dy: f64, id_remap: &HashMap<String, String>) -> Any {
  let Any::Map(map) = any else {
    return any.clone();
  };
  let mut out = HashMap::new();
  let attached = map.get("id").and_then(|v| match v {
    Any::String(s) if !s.trim().is_empty() => Some(s.as_ref()),
    _ => None,
  });
  if let Some(old_id) = attached {
    let target = id_remap.get(old_id).map(String::as_str).unwrap_or(old_id);
    out.insert("id".to_string(), Any::String(target.into()));
    if let Some(pos) = map.get("position") {
      out.insert("position".to_string(), pos.clone());
    }
  } else if let Some(Any::Array(arr)) = map.get("position")
    && arr.len() == 2
    && let (Any::Number(nx), Any::Number(ny)) = (&arr[0], &arr[1])
    && let (Some(x), Some(y)) = (nx.as_f64(), ny.as_f64())
  {
    out.insert(
      "position".to_string(),
      Any::Array(vec![Any::from(x + dx), Any::from(y + dy)].into()),
    );
  }
  Any::Map(Arc::new(out))
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::edgeless::{
    EdgelessDocumentBuilder, EdgelessFrameSpec, EdgelessSlideElement, EdgelessTableCellSpec, EdgelessTableSpec,
    PresentationDeckSlideSize, PresentationDeckTheme, SlideTransitionDirection, SlideTransitionType,
    read_edgeless_deck,
  };
  use crate::{PortableSnapshotBlock, YjsTextSegment, document_to_snapshot, merge_updates, snapshot_blocks_to_yjs};

  fn seed_two_slide_deck() -> (Vec<u8>, String, String, String, String) {
    let mut b = EdgelessDocumentBuilder::new_deterministic("Board Deck");
    b.set_presentation_deck_meta(&PresentationDeckMeta {
      template_id: Some("myoxus-clean-16x9".into()),
      template_version: Some("1.0.3".into()),
      aspect_ratio: Some("16:9".into()),
      slide_size: Some(PresentationDeckSlideSize {
        width: 960.0,
        height: 540.0,
      }),
      theme: Some(PresentationDeckTheme {
        primary_color: Some("#1f3a52".into()),
        accent_color: Some("#d97706".into()),
        background_color: Some("#ffffff".into()),
        text_color: Some("#1f2330".into()),
        heading_font: Some("Inter".into()),
        body_font: Some("Inter".into()),
      }),
      default_transition: None,
    });
    let s1 = b.add_frame(EdgelessFrameSpec {
      id: Some("frm-1".into()),
      title: "Cover".into(),
      bound: EdgelessBound::new(0.0, 0.0, 960.0, 540.0),
      background: "#ffffff".into(),
      notes: Some("Opening notes".into()),
      slide_layout: Some("title".into()),
      ..Default::default()
    });
    let title_el = b.add_edgeless_text(
      Some(&s1),
      EdgelessTextSpec {
        id: Some("etxt-1".into()),
        bound: EdgelessBound::new(60.0, 80.0, 600.0, 90.0),
        blocks: vec![EdgelessRichBlock::Paragraph {
          kind: "h1".into(),
          segments: vec![YjsTextSegment::plain("Q4 Update")],
          text_align: None,
        }],
        ..Default::default()
      },
    );
    let _s1_num = b.add_surface_text(
      Some(&s1),
      EdgelessSurfaceTextSpec {
        id: Some("num-1".into()),
        bound: EdgelessBound::new(880.0, 500.0, 50.0, 24.0),
        text: "1 / 2".into(),
        deck_role: Some(DeckRole::SlideNumber),
        ..Default::default()
      },
    );

    let s2 = b.add_frame(EdgelessFrameSpec {
      id: Some("frm-2".into()),
      title: "Metrics".into(),
      bound: EdgelessBound::new(1120.0, 0.0, 960.0, 540.0),
      background: "#ffffff".into(),
      slide_layout: Some("content".into()),
      ..Default::default()
    });
    let box_el = b.add_shape(
      Some(&s2),
      EdgelessShapeSpec {
        id: Some("shp-2".into()),
        bound: EdgelessBound::new(1180.0, 100.0, 200.0, 100.0),
        text: Some("ARR".into()),
        ..Default::default()
      },
    );
    let _s2_num = b.add_surface_text(
      Some(&s2),
      EdgelessSurfaceTextSpec {
        id: Some("num-2".into()),
        bound: EdgelessBound::new(2000.0, 500.0, 50.0, 24.0),
        text: "2 / 2".into(),
        deck_role: Some(DeckRole::SlideNumber),
        ..Default::default()
      },
    );

    (b.encode_update_v1(), s1, s2, title_el, box_el)
  }

  #[test]
  fn update_slide_omits_prop_notes_completely_when_cleared_never_null() {
    let (base, s1, _, _, _) = seed_two_slide_deck();
    let out = apply_edgeless_mutations_deterministic(
      &base,
      &[EdgelessMutation::UpdateSlide {
        frame_id: s1.clone(),
        title: Some("Updated Cover".into()),
        background: Some("#f8fafc".into()),
        notes: Some(None),
        slide_layout: None,
        transition: Some(Some(SlideTransition {
          transition_type: SlideTransitionType::Fade,
          duration_ms: 350,
          direction: None,
        })),
        hidden: Some(false),
        morph_key: Some(Some("cover-slide".into())),
        bound: None,
        move_children_with_bound: false,
      }],
    )
    .expect("update_slide");

    let merged = merge_updates(vec![base.clone(), out.update.clone()]).expect("merge incremental update");
    let deck = read_edgeless_deck(&merged).expect("read deck");
    assert_eq!(deck.frames[0].title, "Updated Cover");
    assert_eq!(deck.frames[0].notes, None);
    assert_eq!(deck.frames[0].background, "#f8fafc");
    assert_eq!(deck.frames[0].morph_key.as_deref(), Some("cover-slide"));

    // Verify raw Yjs map actually omitted `prop:notes` (NOT `Any::Null`).
    let doc = Doc::new();
    let blocks = doc.get_or_insert_map("blocks");
    {
      let mut txn = doc.transact_mut();
      txn.apply_update(Update::decode_v1(&merged).unwrap()).unwrap();
    }
    let txn = doc.transact();
    let Out::YMap(frame_map) = blocks.get(&txn, s1.as_str()).unwrap() else {
      panic!("frame map missing");
    };
    assert!(
      frame_map.get(&txn, "prop:notes").is_none(),
      "cleared prop:notes must be removed completely, never Any::Null"
    );
  }

  #[test]
  fn group_and_ungroup_enforce_top_level_frame_child_ids_and_slide_local_translation() {
    let (base, _, s2, _, box_el) = seed_two_slide_deck();
    let out = apply_edgeless_mutations_deterministic(
      &base,
      &[
        EdgelessMutation::AddElement {
          frame_id: Some(s2.clone()),
          relative_to_slide: true,
          element: Box::new(EdgelessSlideElementInput::Shape(EdgelessShapeSpec {
            id: Some("shp-local".into()),
            bound: EdgelessBound::new(300.0, 120.0, 180.0, 80.0),
            text: Some("Margin".into()),
            ..Default::default()
          })),
        },
        EdgelessMutation::AddElement {
          frame_id: Some(s2.clone()),
          relative_to_slide: true,
          element: Box::new(EdgelessSlideElementInput::Connector(EdgelessConnectorSpec {
            id: Some("con-link".into()),
            bound: EdgelessBound::new(260.0, 150.0, 40.0, 0.0),
            source: EdgelessConnectorEndpoint {
              id: Some(box_el.clone()),
              position: Some([1.0, 0.5]),
            },
            target: EdgelessConnectorEndpoint {
              id: Some("shp-local".into()),
              position: Some([0.0, 0.5]),
            },
            ..Default::default()
          })),
        },
        EdgelessMutation::GroupElements {
          frame_id: s2.clone(),
          element_ids: vec![box_el.clone(), "shp-local".into()],
          title: Some("KPI Pair".into()),
          id: Some("grp-kpi".into()),
        },
      ],
    )
    .expect("add+group");

    let merged = merge_updates(vec![base.clone(), out.update.clone()]).expect("merge");
    let deck = read_edgeless_deck(&merged).expect("read");
    let f2 = &deck.frames[1];

    // Verify slide-local bound translated by frame origin (1120, 0).
    let shp_local = f2
      .elements
      .iter()
      .find_map(|el| match el {
        EdgelessSlideElement::Shape(s) if s.id == "shp-local" => Some(s),
        _ => None,
      })
      .expect("shp-local present");
    assert!((shp_local.bound.x - 1420.0).abs() < 1e-6);
    assert!((shp_local.bound.y - 120.0).abs() < 1e-6);

    // Top-level-only invariant: grp-kpi is in explicit_child_ids, NOT shp-2 or shp-local!
    assert!(f2.explicit_child_ids.contains(&"grp-kpi".to_string()));
    assert!(!f2.explicit_child_ids.contains(&box_el));
    assert!(!f2.explicit_child_ids.contains(&"shp-local".to_string()));

    // Now ungroup and verify children return to frame's explicit_child_ids.
    let ungroup_out = apply_edgeless_mutations_deterministic(
      &merged,
      &[EdgelessMutation::UngroupElements {
        group_id: "grp-kpi".into(),
      }],
    )
    .expect("ungroup");
    let merged2 = merge_updates(vec![merged.clone(), ungroup_out.update.clone()]).expect("merge2");
    let deck2 = read_edgeless_deck(&merged2).expect("read2");
    assert!(!deck2.frames[1].explicit_child_ids.contains(&"grp-kpi".to_string()));
    assert!(deck2.frames[1].explicit_child_ids.contains(&box_el));
    assert!(deck2.frames[1].explicit_child_ids.contains(&"shp-local".to_string()));
  }

  #[test]
  fn duplicate_reorder_delete_and_slide_number_resync_converge_with_concurrent_client_edits() {
    let (base, s1, s2, title_el, box_el) = seed_two_slide_deck();

    // Concurrent client edit on Slide 1's title block.
    let client_doc = Doc::with_client_id(77_777);
    let client_blocks = client_doc.get_or_insert_map("blocks");
    {
      let mut txn = client_doc.transact_mut();
      txn.apply_update(Update::decode_v1(&base).unwrap()).unwrap();
    }
    let client_sv = client_doc.transact().state_vector();
    {
      let mut txn = client_doc.transact_mut();
      let Out::YMap(etxt) = client_blocks.get(&txn, title_el.as_str()).unwrap() else {
        panic!("etxt missing");
      };
      let Out::YArray(children) = etxt.get(&txn, "sys:children").unwrap() else {
        panic!("children missing");
      };
      let Out::Any(Any::String(par_id)) = children.get(&txn, 0).unwrap() else {
        panic!("par id missing");
      };
      let Out::YMap(par) = client_blocks.get(&txn, par_id.as_ref()).unwrap() else {
        panic!("par missing");
      };
      let Out::YText(ytext) = par.get(&txn, "prop:text").unwrap() else {
        panic!("ytext missing");
      };
      let len = ytext.len(&txn);
      ytext.insert(&mut txn, len, " — Live Client Edit");
    }
    let client_delta = client_doc.transact().encode_diff_v1(&client_sv);

    // Server concurrently duplicates slide 2, adds a rich code/mermaid/table element, hides slide 2, and reorders.
    let server_out = apply_edgeless_mutations_deterministic(
      &base,
      &[
        EdgelessMutation::DuplicateSlide {
          source_frame_id: s2.clone(),
          insert_at: None,
          title: Some("Metrics Copy".into()),
          reflow_horizontal: true,
        },
        EdgelessMutation::UpdateSlide {
          frame_id: s2.clone(),
          title: None,
          background: None,
          notes: None,
          slide_layout: None,
          transition: None,
          hidden: Some(true),
          morph_key: None,
          bound: None,
          move_children_with_bound: false,
        },
        EdgelessMutation::AddElement {
          frame_id: Some(s1.clone()),
          relative_to_slide: true,
          element: Box::new(EdgelessSlideElementInput::Code(EdgelessCodeSpec {
            id: Some("code-1".into()),
            bound: EdgelessBound::new(60.0, 220.0, 400.0, 160.0),
            code: "let x = 42;".into(),
            language: Some("rust".into()),
            ..Default::default()
          })),
        },
        EdgelessMutation::AddElement {
          frame_id: Some(s1.clone()),
          relative_to_slide: true,
          element: Box::new(EdgelessSlideElementInput::EdgelessText(EdgelessTextSpec {
            id: Some("tbl-wrap".into()),
            bound: EdgelessBound::new(500.0, 220.0, 380.0, 160.0),
            blocks: vec![EdgelessRichBlock::Table(EdgelessTableSpec {
              rows: vec![vec![
                EdgelessTableCellSpec {
                  segments: vec![YjsTextSegment::plain("Metric")],
                  ..Default::default()
                },
                EdgelessTableCellSpec {
                  segments: vec![YjsTextSegment::plain("Value")],
                  ..Default::default()
                },
              ]],
              header_rows: Some(1),
              ..Default::default()
            })],
            ..Default::default()
          })),
        },
      ],
    )
    .expect("server batch");

    assert_eq!(server_out.slide_count, 3);
    assert_eq!(server_out.created_frame_ids.len(), 1);
    let dup_frame_id = server_out.created_frame_ids[0].clone();

    // Merge in BOTH orders to prove CRDT convergence and preservation of concurrent client edits.
    let order_a = merge_updates(vec![base.clone(), client_delta.clone(), server_out.update.clone()]).expect("merge A");
    let order_b = merge_updates(vec![base.clone(), server_out.update.clone(), client_delta.clone()]).expect("merge B");
    let deck_a = read_edgeless_deck(&order_a).expect("deck A");
    let deck_b = read_edgeless_deck(&order_b).expect("deck B");
    assert_eq!(deck_a, deck_b, "both merge orders must converge identically");

    // Verify concurrent client edit survived on slide 1!
    let s1_title_text = deck_a.frames[0]
      .elements
      .iter()
      .find_map(|el| match el {
        EdgelessSlideElement::EdgelessText(t) if t.id == title_el => Some(&t.blocks),
        _ => None,
      })
      .expect("slide 1 title block present");
    let EdgelessRichBlock::Paragraph { segments, .. } = &s1_title_text[0] else {
      panic!("expected paragraph");
    };
    let joined: String = segments.iter().map(|s| s.text.as_str()).collect();
    assert_eq!(joined, "Q4 Update — Live Client Edit");

    // Verify 1-based visible slide numbering: slide 1 => "1 / 2", hidden slide 2 => "", slide 3 => "2 / 2".
    let slide_num_of = |frame_idx: usize| -> String {
      deck_a.frames[frame_idx]
        .elements
        .iter()
        .find_map(|el| match el {
          EdgelessSlideElement::SurfaceText(t) if t.deck_role == Some(DeckRole::SlideNumber) => Some(t.text.clone()),
          _ => None,
        })
        .unwrap_or_default()
    };
    assert_eq!(slide_num_of(0), "1 / 2");
    assert_eq!(slide_num_of(1), "");
    assert_eq!(slide_num_of(2), "2 / 2");

    // Reorder slides (putting duplicated slide first) and delete original slide 2; verify cascading cleanup.
    let reorder_and_delete = apply_edgeless_mutations_deterministic(
      &order_a,
      &[
        EdgelessMutation::ReorderSlides {
          frame_ids: vec![dup_frame_id.clone(), s1.clone(), s2.clone()],
          reflow_horizontal: true,
        },
        EdgelessMutation::DeleteSlide { frame_id: s2.clone() },
      ],
    )
    .expect("reorder+delete");
    let final_state = merge_updates(vec![order_a.clone(), reorder_and_delete.update.clone()]).expect("merge final");
    let final_deck = read_edgeless_deck(&final_state).expect("read final");
    assert_eq!(final_deck.frames.len(), 2);
    assert_eq!(final_deck.frames[0].id, dup_frame_id);
    assert_eq!(final_deck.frames[1].id, s1);
    assert!((final_deck.frames[0].bound.x - 0.0).abs() < 1e-6);
    assert!((final_deck.frames[1].bound.x - (960.0 + FRAME_HORIZONTAL_GAP)).abs() < 1e-6);
    // Original box_el from deleted s2 must be gone, while cloned box on dup_frame survived.
    assert!(
      !final_deck
        .frames
        .iter()
        .any(|f| f.elements.iter().any(|e| e.id() == box_el))
    );
    assert!(final_deck.unframed_elements.is_empty());

    // Roundtrip final state through portable/native snapshot.
    let snap = document_to_snapshot(&final_state, "doc-mut-1", "Board Deck").expect("snapshot");
    let pblocks: Vec<PortableSnapshotBlock> = serde_json::from_value(snap["blocks"].clone()).expect("pblocks");
    let rebuilt = snapshot_blocks_to_yjs(&pblocks).expect("rebuilt");
    let rebuilt_deck = read_edgeless_deck(&rebuilt).expect("rebuilt deck");
    assert_eq!(rebuilt_deck.frames.len(), 2);
    assert_eq!(rebuilt_deck.frames[0].id, dup_frame_id);
    assert!(rebuilt_deck.frames[1].elements.iter().any(|el| matches!(
      el,
      EdgelessSlideElement::Code(c) if c.id == "code-1" && c.code == "let x = 42;"
    )));
  }

  #[test]
  fn update_deck_meta_normalizes_16_10_to_custom_and_apply_template_layers_preserves_user_content() {
    let (base, s1, _, title_el, _) = seed_two_slide_deck();
    let out = apply_edgeless_mutations_deterministic(
      &base,
      &[
        EdgelessMutation::UpdateDeckMeta {
          page_title: Some("Executive Deck".into()),
          deck_meta: PresentationDeckMeta {
            aspect_ratio: Some("16:10".into()),
            slide_size: Some(PresentationDeckSlideSize {
              width: 960.0,
              height: 600.0,
            }),
            default_transition: Some(SlideTransition {
              transition_type: SlideTransitionType::Push,
              duration_ms: 400,
              direction: Some(SlideTransitionDirection::Left),
            }),
            ..Default::default()
          },
          merge: true,
        },
        EdgelessMutation::ApplyTemplateLayers(TemplateSlideLayerSpec {
          deck_meta: PresentationDeckMeta {
            template_id: Some("myoxus-midnight-16x9".into()),
            template_version: Some("1.0.1".into()),
            aspect_ratio: Some("16:10".into()),
            slide_size: Some(PresentationDeckSlideSize {
              width: 960.0,
              height: 600.0,
            }),
            theme: Some(PresentationDeckTheme {
              background_color: Some("#0e131d".into()),
              text_color: Some("#f1f4f8".into()),
              ..Default::default()
            }),
            default_transition: None,
          },
          frame_updates: vec![TemplateFrameLayerUpdate {
            frame_id: s1.clone(),
            slide_layout: Some("title".into()),
            background: Some("#0e131d".into()),
            new_underlay_elements: vec![EdgelessSlideElementInput::Shape(EdgelessShapeSpec {
              id: Some("bg-bar".into()),
              bound: EdgelessBound::new(0.0, 0.0, 960.0, 12.0),
              fill_color: "#4ade80".into(),
              deck_role: Some(DeckRole::MasterChrome),
              locked_by_self: true,
              ..Default::default()
            })],
            new_overlay_elements: vec![EdgelessSlideElementInput::SurfaceText(EdgelessSurfaceTextSpec {
              id: Some("new-num-1".into()),
              bound: EdgelessBound::new(880.0, 500.0, 50.0, 24.0),
              text: "1".into(),
              color: "#9ba6b8".into(),
              deck_role: Some(DeckRole::SlideNumber),
              locked_by_self: true,
              ..Default::default()
            })],
            contrast_text_updates: vec![(title_el.clone(), "#f1f4f8".into())],
          }],
        }),
      ],
    )
    .expect("meta + apply_template_layers");

    let merged = merge_updates(vec![base.clone(), out.update.clone()]).expect("merge");
    let deck = read_edgeless_deck(&merged).expect("read");
    assert_eq!(deck.page_title, "Executive Deck");
    let meta = deck.presentation_deck_meta.expect("meta");
    assert_eq!(meta.aspect_ratio.as_deref(), Some("custom"));
    assert_eq!(meta.template_id.as_deref(), Some("myoxus-midnight-16x9"));

    // User title element preserved, contrast-adapted to light ink, old num-1 replaced by new-num-1,
    // and z-order keeps bg-bar < etxt-1 < new-num-1!
    let f1 = &deck.frames[0];
    let bg_pos = f1.elements.iter().position(|e| e.id() == "bg-bar").expect("bg-bar");
    let user_pos = f1.elements.iter().position(|e| e.id() == title_el).expect("user text");
    let num_pos = f1
      .elements
      .iter()
      .position(|e| e.id() == "new-num-1")
      .expect("new-num-1");
    assert!(
      bg_pos < user_pos && user_pos < num_pos,
      "z-order must be underlay < user < slide-number"
    );
    assert!(
      !f1.elements.iter().any(|e| e.id() == "num-1"),
      "old slide-number removed"
    );
    let EdgelessSlideElement::EdgelessText(user_el) = &f1.elements[user_pos] else {
      panic!("expected edgeless-text");
    };
    assert_eq!(user_el.color, "#f1f4f8");
  }

  #[test]
  fn delete_element_cleans_dangling_connectors_and_update_element_mutates_rich_blocks() {
    let (base, s1, _, title_el, _) = seed_two_slide_deck();
    let add_out = apply_edgeless_mutations_deterministic(
      &base,
      &[
        EdgelessMutation::AddElement {
          frame_id: Some(s1.clone()),
          relative_to_slide: true,
          element: Box::new(EdgelessSlideElementInput::Shape(EdgelessShapeSpec {
            id: Some("shp-target".into()),
            bound: EdgelessBound::new(500.0, 100.0, 180.0, 80.0),
            ..Default::default()
          })),
        },
        EdgelessMutation::AddElement {
          frame_id: Some(s1.clone()),
          relative_to_slide: true,
          element: Box::new(EdgelessSlideElementInput::Connector(EdgelessConnectorSpec {
            id: Some("con-1".into()),
            bound: EdgelessBound::new(400.0, 120.0, 100.0, 10.0),
            source: EdgelessConnectorEndpoint {
              id: Some(title_el.clone()),
              position: Some([1.0, 0.5]),
            },
            target: EdgelessConnectorEndpoint {
              id: Some("shp-target".into()),
              position: Some([0.0, 0.5]),
            },
            ..Default::default()
          })),
        },
        EdgelessMutation::AddElement {
          frame_id: Some(s1.clone()),
          relative_to_slide: true,
          element: Box::new(EdgelessSlideElementInput::Bpmn(EdgelessBpmnSpec {
            id: Some("bpmn-1".into()),
            bound: EdgelessBound::new(60.0, 220.0, 360.0, 220.0),
            title: "V1 Flow".into(),
            xml: "<bpmn:definitions id=\"v1\"/>".into(),
            ..Default::default()
          })),
        },
      ],
    )
    .expect("add target+connector+bpmn");
    let state1 = merge_updates(vec![base, add_out.update]).expect("merge1");

    let mut_out = apply_edgeless_mutations_deterministic(
      &state1,
      &[
        EdgelessMutation::DeleteElement {
          element_id: "shp-target".into(),
        },
        EdgelessMutation::UpdateElement {
          element_id: "bpmn-1".into(),
          frame_id: Some(s1.clone()),
          patch: Box::new(EdgelessElementPatch {
            title: Some("V2 Flow".into()),
            bpmn_xml: Some("<bpmn:definitions id=\"v2\"/>".into()),
            ..Default::default()
          }),
        },
        EdgelessMutation::UpdateElement {
          element_id: title_el.clone(),
          frame_id: Some(s1.clone()),
          patch: Box::new(EdgelessElementPatch {
            blocks: Some(vec![EdgelessRichBlock::Paragraph {
              kind: "h1".into(),
              segments: vec![YjsTextSegment::plain("Replaced Title")],
              text_align: Some("center".into()),
            }]),
            ..Default::default()
          }),
        },
      ],
    )
    .expect("delete+update");
    let state2 = merge_updates(vec![state1, mut_out.update]).expect("merge2");
    let deck = read_edgeless_deck(&state2).expect("read2");

    let con = deck.frames[0]
      .elements
      .iter()
      .find_map(|el| match el {
        EdgelessSlideElement::Connector(c) if c.id == "con-1" => Some(c),
        _ => None,
      })
      .expect("connector retained");
    assert_eq!(con.source.id.as_deref(), Some(title_el.as_str()));
    assert_eq!(con.target.id, None, "dangling target id must be cleared");

    let bpmn = deck.frames[0]
      .elements
      .iter()
      .find_map(|el| match el {
        EdgelessSlideElement::Bpmn(b) if b.id == "bpmn-1" => Some(b),
        _ => None,
      })
      .expect("bpmn present");
    assert_eq!(bpmn.title, "V2 Flow");
    assert_eq!(bpmn.xml, "<bpmn:definitions id=\"v2\"/>");
  }
}
