// SPDX-FileCopyrightText: 2026 Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Reusable Rust Edgeless presentation builder and reader over canonical Virgultum Yjs snapshots.
//!
//! This module is the single Rust persistence boundary for Edgeless slide decks
//! (`.pptx` import/export, `.potx` presentation template bundles, and future MCP/PDF slide
//! consumers). Frame sorting mirrors `EdgelessFrameManager.framePresentationComparator` and
//! frame membership mirrors `EdgelessFrameManager.resolveFrameContents`.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use tracing::instrument;
use uuid::Uuid;
use yrs::types::text::YChange;
use yrs::updates::decoder::Decode;
use yrs::{Any, Array, Doc, GetString, Map, Out, ReadTxn, StateVector, Text, Transact, Update};

use super::builder::{YjsTextSegment, insert_yjs_segments};
use super::order_key::{generate_base_key_between, generate_order_key_between};
use super::portable_snapshot::{NATIVE_BOXED_MARKER, insert_snapshot_value};
use super::references::resolve_flavour;

/// Errors returned while decoding or inspecting an Edgeless Yjs deck snapshot.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum EdgelessReadError {
  #[error("invalid Yjs update payload: {0}")]
  InvalidUpdate(String),

  #[error("document snapshot is missing its blocks root")]
  MissingBlocksRoot,
}

/// Axis-aligned bounding rectangle in Edgeless world coordinates (`[x, y, w, h]`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct EdgelessBound {
  pub x: f64,
  pub y: f64,
  pub w: f64,
  pub h: f64,
}

impl EdgelessBound {
  pub const fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
    Self { x, y, w, h }
  }

  pub fn to_xywh(self) -> String {
    format!(
      "[{},{},{},{}]",
      format_num(self.x),
      format_num(self.y),
      format_num(self.w),
      format_num(self.h)
    )
  }

  pub fn from_xywh(raw: &str) -> Option<Self> {
    let parsed: [f64; 4] = serde_json::from_str(raw.trim()).ok()?;
    if !parsed.iter().all(|v| v.is_finite()) {
      return None;
    }
    Some(Self {
      x: parsed[0],
      y: parsed[1],
      w: parsed[2],
      h: parsed[3],
    })
  }

  pub fn max_x(self) -> f64 {
    self.x + self.w
  }

  pub fn max_y(self) -> f64 {
    self.y + self.h
  }

  pub fn center(self) -> (f64, f64) {
    (self.x + self.w / 2.0, self.y + self.h / 2.0)
  }

  pub fn contains_bound(self, other: Self) -> bool {
    other.x >= self.x && other.y >= self.y && other.max_x() <= self.max_x() && other.max_y() <= self.max_y()
  }

  /// Mirrors `EdgelessFrameManager.isElementContainedInFrame`.
  pub fn contains_element(self, element: Self) -> bool {
    if self.w <= 0.0 || self.h <= 0.0 {
      return false;
    }
    let (cx, cy) = element.center();
    if cx > self.x && cx < self.max_x() && cy > self.y && cy < self.max_y() {
      return true;
    }
    let area = element.w * element.h;
    if area <= 0.0 {
      return false;
    }
    let overlap_w = (self.max_x().min(element.max_x()) - self.x.max(element.x)).max(0.0);
    let overlap_h = (self.max_y().min(element.max_y()) - self.y.max(element.y)).max(0.0);
    (overlap_w * overlap_h) / area >= 0.5
  }
}

fn format_num(v: f64) -> String {
  if !v.is_finite() {
    return "0".to_string();
  }
  let rounded = (v * 100.0).round() / 100.0;
  if (rounded - rounded.trunc()).abs() < 1e-9 {
    format!("{}", rounded as i64)
  } else {
    format!("{rounded}")
  }
}

/// Supported per-slide presentation transition types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SlideTransitionType {
  None,
  Fade,
  Push,
  Wipe,
  Zoom,
  Pan,
  Morph,
}

/// Optional directional axis for `push` / `wipe` transitions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SlideTransitionDirection {
  Left,
  Right,
  Up,
  Down,
}

/// Per-slide transition settings stored on `myoxus:frame.props.transition`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlideTransition {
  #[serde(rename = "type")]
  pub transition_type: SlideTransitionType,
  pub duration_ms: u32,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub direction: Option<SlideTransitionDirection>,
}

/// Semantic role tagging stamped onto presentation chrome elements.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DeckRole {
  MasterBackdrop,
  MasterChrome,
  SlideNumber,
}

impl DeckRole {
  pub const fn as_str(self) -> &'static str {
    match self {
      Self::MasterBackdrop => "master-backdrop",
      Self::MasterChrome => "master-chrome",
      Self::SlideNumber => "slide-number",
    }
  }

  pub fn parse(raw: &str) -> Option<Self> {
    match raw {
      "master-backdrop" => Some(Self::MasterBackdrop),
      "master-chrome" => Some(Self::MasterChrome),
      "slide-number" => Some(Self::SlideNumber),
      _ => None,
    }
  }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PresentationDeckSlideSize {
  pub width: f64,
  pub height: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PresentationDeckTheme {
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub primary_color: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub accent_color: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub background_color: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub text_color: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub heading_font: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub body_font: Option<String>,
}

/// Deck-level metadata persisted on `myoxus:surface.props.presentationDeckMeta`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PresentationDeckMeta {
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub template_id: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub template_version: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub aspect_ratio: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub slide_size: Option<PresentationDeckSlideSize>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub theme: Option<PresentationDeckTheme>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub default_transition: Option<SlideTransition>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct EdgelessTableCellSpec {
  pub segments: Vec<YjsTextSegment>,
  pub background_color: Option<String>,
  pub colspan: Option<u32>,
  pub rowspan: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct EdgelessTableSpec {
  pub rows: Vec<Vec<EdgelessTableCellSpec>>,
  pub row_backgrounds: Vec<Option<String>>,
  pub column_widths: Vec<Option<f64>>,
  pub column_alignments: Vec<Option<String>>,
  pub header_rows: Option<u32>,
  pub header_column: Option<bool>,
  pub striped: Option<bool>,
  pub appearance: Option<String>,
  pub density: Option<String>,
}

/// Content blocks nested inside `myoxus:edgeless-text`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub enum EdgelessRichBlock {
  Paragraph {
    kind: String,
    segments: Vec<YjsTextSegment>,
    text_align: Option<String>,
  },
  List {
    kind: String,
    segments: Vec<YjsTextSegment>,
    checked: bool,
    order: Option<u32>,
    bullet_style: Option<String>,
    children: Vec<EdgelessRichBlock>,
  },
  Table(EdgelessTableSpec),
}

#[derive(Debug, Clone, PartialEq)]
pub struct EdgelessFrameSpec {
  pub id: Option<String>,
  pub title: String,
  pub bound: EdgelessBound,
  pub background: String,
  pub notes: Option<String>,
  pub hidden: bool,
  pub slide_layout: Option<String>,
  pub transition: Option<SlideTransition>,
  pub locked_by_self: bool,
  pub deck_role: Option<DeckRole>,
  pub morph_key: Option<String>,
}

impl Default for EdgelessFrameSpec {
  fn default() -> Self {
    Self {
      id: None,
      title: String::new(),
      bound: EdgelessBound::new(0.0, 0.0, 960.0, 540.0),
      background: "#ffffff".to_string(),
      notes: None,
      hidden: false,
      slide_layout: None,
      transition: None,
      locked_by_self: false,
      deck_role: None,
      morph_key: None,
    }
  }
}

#[derive(Debug, Clone, PartialEq)]
pub struct EdgelessTextSpec {
  pub id: Option<String>,
  pub bound: EdgelessBound,
  pub blocks: Vec<EdgelessRichBlock>,
  pub color: String,
  pub font_family: String,
  pub font_style: String,
  pub font_weight: String,
  pub text_align: String,
  pub has_max_width: bool,
  pub scale: f64,
  pub rotate: f64,
  pub locked_by_self: bool,
  pub deck_role: Option<DeckRole>,
  pub morph_key: Option<String>,
}

impl Default for EdgelessTextSpec {
  fn default() -> Self {
    Self {
      id: None,
      bound: EdgelessBound::new(0.0, 0.0, 320.0, 48.0),
      blocks: Vec::new(),
      color: "#1f2937".to_string(),
      font_family: "Inter".to_string(),
      font_style: "normal".to_string(),
      font_weight: "400".to_string(),
      text_align: "left".to_string(),
      has_max_width: true,
      scale: 1.0,
      rotate: 0.0,
      locked_by_self: false,
      deck_role: None,
      morph_key: None,
    }
  }
}

#[derive(Debug, Clone, PartialEq)]
pub struct EdgelessImageSpec {
  pub id: Option<String>,
  pub bound: EdgelessBound,
  pub source_id: String,
  pub caption: String,
  pub width: f64,
  pub height: f64,
  pub size: i64,
  pub rotate: f64,
  pub locked_by_self: bool,
  pub deck_role: Option<DeckRole>,
  pub morph_key: Option<String>,
}

impl Default for EdgelessImageSpec {
  fn default() -> Self {
    Self {
      id: None,
      bound: EdgelessBound::new(0.0, 0.0, 320.0, 240.0),
      source_id: String::new(),
      caption: String::new(),
      width: 320.0,
      height: 240.0,
      size: -1,
      rotate: 0.0,
      locked_by_self: false,
      deck_role: None,
      morph_key: None,
    }
  }
}

#[derive(Debug, Clone, PartialEq)]
pub struct EdgelessShapeSpec {
  pub id: Option<String>,
  pub bound: EdgelessBound,
  pub shape_type: String,
  pub shape_style: String,
  pub filled: bool,
  pub fill_color: String,
  pub stroke_color: String,
  pub stroke_width: f64,
  pub stroke_style: String,
  pub radius: f64,
  pub rotate: f64,
  pub roughness: f64,
  pub opacity: f64,
  pub contour: Vec<[f64; 2]>,
  pub text: Option<String>,
  pub color: String,
  pub font_family: String,
  pub font_size: f64,
  pub font_weight: String,
  pub font_style: String,
  pub text_align: String,
  pub text_vertical_align: String,
  pub locked_by_self: bool,
  pub deck_role: Option<DeckRole>,
  pub morph_key: Option<String>,
}

impl Default for EdgelessShapeSpec {
  fn default() -> Self {
    Self {
      id: None,
      bound: EdgelessBound::new(0.0, 0.0, 160.0, 100.0),
      shape_type: "rect".to_string(),
      shape_style: "General".to_string(),
      filled: true,
      fill_color: "#ffffff".to_string(),
      stroke_color: "#1f2937".to_string(),
      stroke_width: 2.0,
      stroke_style: "solid".to_string(),
      radius: 0.0,
      rotate: 0.0,
      roughness: 1.4,
      opacity: 1.0,
      contour: Vec::new(),
      text: None,
      color: "#1f2937".to_string(),
      font_family: "Inter".to_string(),
      font_size: 16.0,
      font_weight: "400".to_string(),
      font_style: "normal".to_string(),
      text_align: "center".to_string(),
      text_vertical_align: "center".to_string(),
      locked_by_self: false,
      deck_role: None,
      morph_key: None,
    }
  }
}

#[derive(Debug, Clone, PartialEq)]
pub struct EdgelessSurfaceTextSpec {
  pub id: Option<String>,
  pub bound: EdgelessBound,
  pub text: String,
  pub color: String,
  pub font_family: String,
  pub font_size: f64,
  pub font_weight: String,
  pub font_style: String,
  pub text_align: String,
  pub rotate: f64,
  pub has_max_width: bool,
  pub locked_by_self: bool,
  pub deck_role: Option<DeckRole>,
  pub morph_key: Option<String>,
}

impl Default for EdgelessSurfaceTextSpec {
  fn default() -> Self {
    Self {
      id: None,
      bound: EdgelessBound::new(0.0, 0.0, 240.0, 36.0),
      text: String::new(),
      color: "#1f2937".to_string(),
      font_family: "Inter".to_string(),
      font_size: 16.0,
      font_weight: "400".to_string(),
      font_style: "normal".to_string(),
      text_align: "left".to_string(),
      rotate: 0.0,
      has_max_width: true,
      locked_by_self: false,
      deck_role: None,
      morph_key: None,
    }
  }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct EdgelessConnectorEndpoint {
  pub id: Option<String>,
  pub position: Option<[f64; 2]>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EdgelessConnectorSpec {
  pub id: Option<String>,
  pub bound: EdgelessBound,
  pub mode: u8,
  pub stroke: String,
  pub stroke_width: f64,
  pub stroke_style: String,
  pub rough: bool,
  pub front_endpoint_style: String,
  pub rear_endpoint_style: String,
  pub source: EdgelessConnectorEndpoint,
  pub target: EdgelessConnectorEndpoint,
  pub locked_by_self: bool,
  pub deck_role: Option<DeckRole>,
  pub morph_key: Option<String>,
}

impl Default for EdgelessConnectorSpec {
  fn default() -> Self {
    Self {
      id: None,
      bound: EdgelessBound::new(0.0, 0.0, 100.0, 0.0),
      mode: 0,
      stroke: "#1f2937".to_string(),
      stroke_width: 2.0,
      stroke_style: "solid".to_string(),
      rough: false,
      front_endpoint_style: "None".to_string(),
      rear_endpoint_style: "Arrow".to_string(),
      source: EdgelessConnectorEndpoint::default(),
      target: EdgelessConnectorEndpoint::default(),
      locked_by_self: false,
      deck_role: None,
      morph_key: None,
    }
  }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EdgelessGroupSpec {
  pub id: Option<String>,
  pub title: String,
  pub child_ids: Vec<String>,
  pub locked_by_self: bool,
  pub deck_role: Option<DeckRole>,
  pub morph_key: Option<String>,
}

/// Authoring spec for a `myoxus:code` block placed on a presentation slide.
#[derive(Debug, Clone, PartialEq)]
pub struct EdgelessCodeSpec {
  pub id: Option<String>,
  pub bound: EdgelessBound,
  pub code: String,
  pub language: Option<String>,
  pub wrap: bool,
  pub caption: String,
  pub preview: Option<bool>,
  pub line_number: Option<bool>,
  pub rotate: f64,
  pub locked_by_self: bool,
  pub deck_role: Option<DeckRole>,
  pub morph_key: Option<String>,
}

impl Default for EdgelessCodeSpec {
  fn default() -> Self {
    Self {
      id: None,
      bound: EdgelessBound::new(0.0, 0.0, 480.0, 220.0),
      code: String::new(),
      language: None,
      wrap: false,
      caption: String::new(),
      preview: None,
      line_number: None,
      rotate: 0.0,
      locked_by_self: false,
      deck_role: None,
      morph_key: None,
    }
  }
}

/// Authoring spec for a `myoxus:latex` block placed on a presentation slide.
#[derive(Debug, Clone, PartialEq)]
pub struct EdgelessLatexSpec {
  pub id: Option<String>,
  pub bound: EdgelessBound,
  pub latex: String,
  pub scale: f64,
  pub rotate: f64,
  pub locked_by_self: bool,
  pub deck_role: Option<DeckRole>,
  pub morph_key: Option<String>,
}

impl Default for EdgelessLatexSpec {
  fn default() -> Self {
    Self {
      id: None,
      bound: EdgelessBound::new(0.0, 0.0, 360.0, 80.0),
      latex: String::new(),
      scale: 1.0,
      rotate: 0.0,
      locked_by_self: false,
      deck_role: None,
      morph_key: None,
    }
  }
}

/// Authoring spec for a `myoxus:mermaid` diagram block placed on a presentation slide.
#[derive(Debug, Clone, PartialEq)]
pub struct EdgelessMermaidSpec {
  pub id: Option<String>,
  pub bound: EdgelessBound,
  pub source: String,
  pub title: String,
  pub caption: String,
  pub diagram_type: Option<String>,
  pub display_mode: String,
  pub template_id: Option<String>,
  pub locked_by_self: bool,
  pub deck_role: Option<DeckRole>,
  pub morph_key: Option<String>,
}

impl Default for EdgelessMermaidSpec {
  fn default() -> Self {
    Self {
      id: None,
      bound: EdgelessBound::new(0.0, 0.0, 520.0, 320.0),
      source: String::new(),
      title: String::new(),
      caption: String::new(),
      diagram_type: None,
      display_mode: "display".to_string(),
      template_id: None,
      locked_by_self: false,
      deck_role: None,
      morph_key: None,
    }
  }
}

/// Authoring spec for a `myoxus:bpmn` diagram block placed on a presentation slide.
#[derive(Debug, Clone, PartialEq)]
pub struct EdgelessBpmnSpec {
  pub id: Option<String>,
  pub bound: EdgelessBound,
  pub title: String,
  pub caption: String,
  pub xml: String,
  pub selected_head: Option<String>,
  pub locked_by_self: bool,
  pub deck_role: Option<DeckRole>,
  pub morph_key: Option<String>,
}

impl Default for EdgelessBpmnSpec {
  fn default() -> Self {
    Self {
      id: None,
      bound: EdgelessBound::new(0.0, 0.0, 560.0, 340.0),
      title: String::new(),
      caption: String::new(),
      xml: String::new(),
      selected_head: None,
      locked_by_self: false,
      deck_role: None,
      morph_key: None,
    }
  }
}

/// Programmatic builder producing canonical Virgultum Edgeless Yjs snapshots.
pub struct EdgelessDocumentBuilder {
  doc: Doc,
  blocks: yrs::MapRef,
  surface: yrs::MapRef,
  surface_children: yrs::ArrayRef,
  elements_map: yrs::MapRef,
  frame_child_maps: HashMap<String, yrs::MapRef>,
  last_layer_index: Option<String>,
  last_presentation_index: Option<String>,
  next_seed: i64,
  deterministic_id_seq: Option<u64>,
}

impl EdgelessDocumentBuilder {
  pub fn new(page_title: impl Into<String>) -> Self {
    Self::new_with_mode(page_title, false)
  }

  /// Creates a builder with deterministic block/element IDs and a fixed Yjs
  /// client ID so repeated normalization of identical inputs (e.g. `.potx`
  /// template bundles) produces byte-identical snapshots and checksums.
  pub fn new_deterministic(page_title: impl Into<String>) -> Self {
    Self::new_with_mode(page_title, true)
  }

  fn new_with_mode(page_title: impl Into<String>, deterministic: bool) -> Self {
    let doc = if deterministic {
      Doc::with_client_id(1)
    } else {
      Doc::new()
    };
    let blocks = doc.get_or_insert_map("blocks");
    let mut deterministic_id_seq = deterministic.then_some(0_u64);
    let page_id = alloc_id_from(&mut deterministic_id_seq, "page");
    let surface_id = alloc_id_from(&mut deterministic_id_seq, "surf");

    let (surface, surface_children, elements_map) = {
      let mut txn = doc.transact_mut();

      let page = create_block(&blocks, &mut txn, &page_id, "myoxus:page", 2);
      let page_children = page.insert(&mut txn, "sys:children", yrs::ArrayPrelim::default());
      page_children.push_back(&mut txn, surface_id.as_str());
      let title_text = page.insert(&mut txn, "prop:title", yrs::TextPrelim::new(""));
      let title_str = page_title.into();
      if !title_str.is_empty() {
        title_text.insert(&mut txn, 0, &title_str);
      }

      let surface = create_block(&blocks, &mut txn, &surface_id, "myoxus:surface", 6);
      let surface_children = surface.insert(&mut txn, "sys:children", yrs::ArrayPrelim::default());
      surface.insert(&mut txn, "prop:exportSnapshotBlobId", "");
      surface.insert(&mut txn, "prop:exportSnapshotWidth", 0.0_f64);
      surface.insert(&mut txn, "prop:exportSnapshotHeight", 0.0_f64);

      let boxed = surface.insert(&mut txn, "prop:elements", yrs::MapPrelim::default());
      boxed.insert(&mut txn, "type", NATIVE_BOXED_MARKER);
      let elements_map = boxed.insert(&mut txn, "value", yrs::MapPrelim::default());
      (surface, surface_children, elements_map)
    };

    Self {
      doc,
      blocks,
      surface,
      surface_children,
      elements_map,
      frame_child_maps: HashMap::new(),
      last_layer_index: None,
      last_presentation_index: None,
      next_seed: 1001,
      deterministic_id_seq,
    }
  }

  fn alloc_id(&mut self, prefix: &str) -> String {
    alloc_id_from(&mut self.deterministic_id_seq, prefix)
  }

  fn alloc_layer_index(&mut self) -> String {
    let key = if self.deterministic_id_seq.is_some() {
      generate_base_key_between(self.last_layer_index.as_deref(), None)
    } else {
      generate_order_key_between(self.last_layer_index.as_deref(), None)
    }
    .unwrap_or_else(|_| format!("a{:08}", self.next_seed));
    self.last_layer_index = Some(key.clone());
    key
  }

  fn alloc_presentation_index(&mut self) -> String {
    let key = if self.deterministic_id_seq.is_some() {
      generate_base_key_between(self.last_presentation_index.as_deref(), None)
    } else {
      generate_order_key_between(self.last_presentation_index.as_deref(), None)
    }
    .unwrap_or_else(|_| format!("a{:08}", self.next_seed));
    self.last_presentation_index = Some(key.clone());
    key
  }

  fn alloc_seed(&mut self) -> i64 {
    let seed = self.next_seed;
    self.next_seed += 1;
    seed
  }

  pub fn set_presentation_deck_meta(&mut self, meta: &PresentationDeckMeta) {
    if let Ok(value) = serde_json::to_value(meta) {
      let mut txn = self.doc.transact_mut();
      let _ = insert_snapshot_value(&self.surface, &mut txn, "prop:presentationDeckMeta".to_string(), &value);
    }
  }

  pub fn add_frame(&mut self, spec: EdgelessFrameSpec) -> String {
    let id = spec.id.unwrap_or_else(|| self.alloc_id("frm"));
    let index = self.alloc_layer_index();
    let pres_index = self.alloc_presentation_index();
    let mut txn = self.doc.transact_mut();

    let block = create_block(&self.blocks, &mut txn, &id, "myoxus:frame", 1);
    let _ = block.insert(&mut txn, "sys:children", yrs::ArrayPrelim::default());
    let title = block.insert(&mut txn, "prop:title", yrs::TextPrelim::new(""));
    if !spec.title.is_empty() {
      title.insert(&mut txn, 0, &spec.title);
    }
    block.insert(&mut txn, "prop:background", spec.background.as_str());
    block.insert(&mut txn, "prop:xywh", spec.bound.to_xywh().as_str());
    block.insert(&mut txn, "prop:index", index.as_str());
    block.insert(&mut txn, "prop:presentationIndex", pres_index.as_str());
    block.insert(&mut txn, "prop:lockedBySelf", spec.locked_by_self);
    block.insert(&mut txn, "prop:hidden", spec.hidden);
    if let Some(notes_str) = spec.notes {
      let notes = block.insert(&mut txn, "prop:notes", yrs::TextPrelim::new(""));
      if !notes_str.is_empty() {
        notes.insert(&mut txn, 0, &notes_str);
      }
    }
    if let Some(layout) = spec.slide_layout {
      block.insert(&mut txn, "prop:slideLayout", layout.as_str());
    }
    if let Some(transition) = spec.transition
      && let Ok(value) = serde_json::to_value(transition)
    {
      let _ = insert_snapshot_value(&block, &mut txn, "prop:transition".to_string(), &value);
    }
    if let Some(role) = spec.deck_role {
      block.insert(&mut txn, "prop:deckRole", role.as_str());
    }
    if let Some(morph) = spec.morph_key {
      block.insert(&mut txn, "prop:morphKey", morph.as_str());
    }
    let child_map = block.insert(&mut txn, "prop:childElementIds", yrs::MapPrelim::default());
    self.surface_children.push_back(&mut txn, id.as_str());
    drop(txn);

    self.frame_child_maps.insert(id.clone(), child_map);
    id
  }

  pub fn attach_to_frame(&mut self, frame_id: &str, element_id: &str) {
    if let Some(child_map) = self.frame_child_maps.get(frame_id) {
      let mut txn = self.doc.transact_mut();
      child_map.insert(&mut txn, element_id, true);
    }
  }

  pub fn add_edgeless_text(&mut self, frame_id: Option<&str>, spec: EdgelessTextSpec) -> String {
    let id = spec.id.unwrap_or_else(|| self.alloc_id("etxt"));
    let index = self.alloc_layer_index();
    let mut txn = self.doc.transact_mut();

    let block = create_block(&self.blocks, &mut txn, &id, "myoxus:edgeless-text", 1);
    let children = block.insert(&mut txn, "sys:children", yrs::ArrayPrelim::default());
    block.insert(&mut txn, "prop:xywh", spec.bound.to_xywh().as_str());
    block.insert(&mut txn, "prop:index", index.as_str());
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
    if let Some(morph) = spec.morph_key {
      block.insert(&mut txn, "prop:morphKey", morph.as_str());
    }

    for rich in &spec.blocks {
      if let Some(child_id) = write_rich_block(&self.blocks, &mut txn, rich, &mut self.deterministic_id_seq) {
        children.push_back(&mut txn, child_id.as_str());
      }
    }

    self.surface_children.push_back(&mut txn, id.as_str());
    drop(txn);

    if let Some(fid) = frame_id {
      self.attach_to_frame(fid, &id);
    }
    id
  }

  pub fn add_image(&mut self, frame_id: Option<&str>, spec: EdgelessImageSpec) -> String {
    let id = spec.id.unwrap_or_else(|| self.alloc_id("img"));
    let index = self.alloc_layer_index();
    let mut txn = self.doc.transact_mut();

    let block = create_block(&self.blocks, &mut txn, &id, "myoxus:image", 1);
    let _ = block.insert(&mut txn, "sys:children", yrs::ArrayPrelim::default());
    block.insert(&mut txn, "prop:xywh", spec.bound.to_xywh().as_str());
    block.insert(&mut txn, "prop:index", index.as_str());
    block.insert(&mut txn, "prop:lockedBySelf", spec.locked_by_self);
    block.insert(&mut txn, "prop:rotate", spec.rotate);
    block.insert(&mut txn, "prop:sourceId", spec.source_id.as_str());
    block.insert(&mut txn, "prop:caption", spec.caption.as_str());
    block.insert(&mut txn, "prop:width", spec.width);
    block.insert(&mut txn, "prop:height", spec.height);
    block.insert(&mut txn, "prop:size", spec.size as f64);
    if let Some(role) = spec.deck_role {
      block.insert(&mut txn, "prop:deckRole", role.as_str());
    }
    if let Some(morph) = spec.morph_key {
      block.insert(&mut txn, "prop:morphKey", morph.as_str());
    }
    self.surface_children.push_back(&mut txn, id.as_str());
    drop(txn);

    if let Some(fid) = frame_id {
      self.attach_to_frame(fid, &id);
    }
    id
  }

  pub fn add_shape(&mut self, frame_id: Option<&str>, spec: EdgelessShapeSpec) -> String {
    let id = spec.id.unwrap_or_else(|| self.alloc_id("shp"));
    let index = self.alloc_layer_index();
    let seed = self.alloc_seed();
    let mut txn = self.doc.transact_mut();

    let map = self
      .elements_map
      .insert(&mut txn, id.clone(), yrs::MapPrelim::default());
    map.insert(&mut txn, "id", id.as_str());
    map.insert(&mut txn, "type", "shape");
    map.insert(&mut txn, "index", index.as_str());
    map.insert(&mut txn, "seed", seed as f64);
    map.insert(&mut txn, "xywh", spec.bound.to_xywh().as_str());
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
    if let Some(text_str) = spec.text {
      let text = map.insert(&mut txn, "text", yrs::TextPrelim::new(""));
      if !text_str.is_empty() {
        text.insert(&mut txn, 0, &text_str);
      }
    }
    if let Some(role) = spec.deck_role {
      map.insert(&mut txn, "deckRole", role.as_str());
    }
    if let Some(morph) = spec.morph_key {
      map.insert(&mut txn, "morphKey", morph.as_str());
    }
    drop(txn);

    if let Some(fid) = frame_id {
      self.attach_to_frame(fid, &id);
    }
    id
  }

  pub fn add_surface_text(&mut self, frame_id: Option<&str>, spec: EdgelessSurfaceTextSpec) -> String {
    let id = spec.id.unwrap_or_else(|| self.alloc_id("txt"));
    let index = self.alloc_layer_index();
    let seed = self.alloc_seed();
    let mut txn = self.doc.transact_mut();

    let map = self
      .elements_map
      .insert(&mut txn, id.clone(), yrs::MapPrelim::default());
    map.insert(&mut txn, "id", id.as_str());
    map.insert(&mut txn, "type", "text");
    map.insert(&mut txn, "index", index.as_str());
    map.insert(&mut txn, "seed", seed as f64);
    map.insert(&mut txn, "xywh", spec.bound.to_xywh().as_str());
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
    if let Some(morph) = spec.morph_key {
      map.insert(&mut txn, "morphKey", morph.as_str());
    }
    drop(txn);

    if let Some(fid) = frame_id {
      self.attach_to_frame(fid, &id);
    }
    id
  }

  pub fn add_connector(&mut self, frame_id: Option<&str>, spec: EdgelessConnectorSpec) -> String {
    let id = spec.id.unwrap_or_else(|| self.alloc_id("con"));
    let index = self.alloc_layer_index();
    let seed = self.alloc_seed();
    let mut txn = self.doc.transact_mut();

    let map = self
      .elements_map
      .insert(&mut txn, id.clone(), yrs::MapPrelim::default());
    map.insert(&mut txn, "id", id.as_str());
    map.insert(&mut txn, "type", "connector");
    map.insert(&mut txn, "index", index.as_str());
    map.insert(&mut txn, "seed", seed as f64);
    map.insert(&mut txn, "xywh", spec.bound.to_xywh().as_str());
    map.insert(&mut txn, "mode", f64::from(spec.mode));
    map.insert(&mut txn, "stroke", spec.stroke.as_str());
    map.insert(&mut txn, "strokeWidth", spec.stroke_width);
    map.insert(&mut txn, "strokeStyle", spec.stroke_style.as_str());
    map.insert(&mut txn, "rough", spec.rough);
    map.insert(&mut txn, "roughness", 1.4_f64);
    map.insert(&mut txn, "frontEndpointStyle", spec.front_endpoint_style.as_str());
    map.insert(&mut txn, "rearEndpointStyle", spec.rear_endpoint_style.as_str());
    map.insert(&mut txn, "lockedBySelf", spec.locked_by_self);
    map.insert(&mut txn, "source", endpoint_to_any(&spec.source));
    map.insert(&mut txn, "target", endpoint_to_any(&spec.target));
    if let Some(role) = spec.deck_role {
      map.insert(&mut txn, "deckRole", role.as_str());
    }
    if let Some(morph) = spec.morph_key {
      map.insert(&mut txn, "morphKey", morph.as_str());
    }
    drop(txn);

    if let Some(fid) = frame_id {
      self.attach_to_frame(fid, &id);
    }
    id
  }

  pub fn add_group(&mut self, frame_id: Option<&str>, spec: EdgelessGroupSpec) -> String {
    let id = spec.id.unwrap_or_else(|| self.alloc_id("grp"));
    let index = self.alloc_layer_index();
    let seed = self.alloc_seed();
    let mut txn = self.doc.transact_mut();

    let map = self
      .elements_map
      .insert(&mut txn, id.clone(), yrs::MapPrelim::default());
    map.insert(&mut txn, "id", id.as_str());
    map.insert(&mut txn, "type", "group");
    map.insert(&mut txn, "index", index.as_str());
    map.insert(&mut txn, "seed", seed as f64);
    let title = map.insert(&mut txn, "title", yrs::TextPrelim::new(""));
    if !spec.title.is_empty() {
      title.insert(&mut txn, 0, &spec.title);
    }
    let children = map.insert(&mut txn, "children", yrs::MapPrelim::default());
    for child_id in &spec.child_ids {
      children.insert(&mut txn, child_id.as_str(), true);
    }
    map.insert(&mut txn, "lockedBySelf", spec.locked_by_self);
    if let Some(role) = spec.deck_role {
      map.insert(&mut txn, "deckRole", role.as_str());
    }
    if let Some(morph) = spec.morph_key {
      map.insert(&mut txn, "morphKey", morph.as_str());
    }
    drop(txn);

    if let Some(fid) = frame_id {
      self.attach_to_frame(fid, &id);
    }
    id
  }

  pub fn add_code(&mut self, frame_id: Option<&str>, spec: EdgelessCodeSpec) -> String {
    let id = spec.id.clone().unwrap_or_else(|| self.alloc_id("code"));
    let index = self.alloc_layer_index();
    let mut txn = self.doc.transact_mut();
    write_code_block(&self.blocks, &mut txn, &id, &index, &spec);
    self.surface_children.push_back(&mut txn, id.as_str());
    drop(txn);

    if let Some(fid) = frame_id {
      self.attach_to_frame(fid, &id);
    }
    id
  }

  pub fn add_latex(&mut self, frame_id: Option<&str>, spec: EdgelessLatexSpec) -> String {
    let id = spec.id.clone().unwrap_or_else(|| self.alloc_id("ltx"));
    let index = self.alloc_layer_index();
    let mut txn = self.doc.transact_mut();
    write_latex_block(&self.blocks, &mut txn, &id, &index, &spec);
    self.surface_children.push_back(&mut txn, id.as_str());
    drop(txn);

    if let Some(fid) = frame_id {
      self.attach_to_frame(fid, &id);
    }
    id
  }

  pub fn add_mermaid(&mut self, frame_id: Option<&str>, spec: EdgelessMermaidSpec) -> String {
    let id = spec.id.clone().unwrap_or_else(|| self.alloc_id("mmd"));
    let index = self.alloc_layer_index();
    let mut txn = self.doc.transact_mut();
    write_mermaid_block(&self.blocks, &mut txn, &id, &index, &spec);
    self.surface_children.push_back(&mut txn, id.as_str());
    drop(txn);

    if let Some(fid) = frame_id {
      self.attach_to_frame(fid, &id);
    }
    id
  }

  pub fn add_bpmn(&mut self, frame_id: Option<&str>, spec: EdgelessBpmnSpec) -> String {
    let id = spec.id.clone().unwrap_or_else(|| self.alloc_id("bpmn"));
    let index = self.alloc_layer_index();
    let mut txn = self.doc.transact_mut();
    write_bpmn_block(
      &self.blocks,
      &mut txn,
      &id,
      &index,
      &spec,
      &mut self.deterministic_id_seq,
    );
    self.surface_children.push_back(&mut txn, id.as_str());
    drop(txn);

    if let Some(fid) = frame_id {
      self.attach_to_frame(fid, &id);
    }
    id
  }

  pub fn encode_update_v1(&self) -> Vec<u8> {
    self.doc.transact().encode_state_as_update_v1(&StateVector::default())
  }
}

pub(crate) fn next_id(prefix: &str) -> String {
  let raw = Uuid::new_v4().simple().to_string();
  format!("{prefix}-{}", &raw[..12])
}

pub(crate) fn alloc_id_from(seq: &mut Option<u64>, prefix: &str) -> String {
  if let Some(counter) = seq.as_mut() {
    *counter += 1;
    format!("{prefix}-{:012x}", *counter)
  } else {
    next_id(prefix)
  }
}

pub(crate) fn create_block(
  blocks: &yrs::MapRef,
  txn: &mut yrs::TransactionMut<'_>,
  id: &str,
  flavour: &str,
  version: u32,
) -> yrs::MapRef {
  let block = blocks.insert(txn, id.to_string(), yrs::MapPrelim::default());
  block.insert(txn, "sys:id", id);
  block.insert(txn, "sys:flavour", flavour);
  block.insert(txn, "sys:version", f64::from(version));
  block
}

pub(crate) fn write_code_block(
  blocks: &yrs::MapRef,
  txn: &mut yrs::TransactionMut<'_>,
  id: &str,
  index: &str,
  spec: &EdgelessCodeSpec,
) {
  let block = create_block(blocks, txn, id, "myoxus:code", 1);
  let _ = block.insert(txn, "sys:children", yrs::ArrayPrelim::default());
  block.insert(txn, "prop:xywh", spec.bound.to_xywh().as_str());
  block.insert(txn, "prop:index", index);
  block.insert(txn, "prop:rotate", spec.rotate);
  block.insert(txn, "prop:lockedBySelf", spec.locked_by_self);
  let text = block.insert(txn, "prop:text", yrs::TextPrelim::new(""));
  if !spec.code.is_empty() {
    text.insert(txn, 0, &spec.code);
  }
  if let Some(lang) = spec.language.as_deref().filter(|s| !s.trim().is_empty()) {
    block.insert(txn, "prop:language", lang);
  }
  block.insert(txn, "prop:wrap", spec.wrap);
  block.insert(txn, "prop:caption", spec.caption.as_str());
  if let Some(preview) = spec.preview {
    block.insert(txn, "prop:preview", preview);
  }
  if let Some(line_number) = spec.line_number {
    block.insert(txn, "prop:lineNumber", line_number);
  }
  if let Some(role) = spec.deck_role {
    block.insert(txn, "prop:deckRole", role.as_str());
  }
  if let Some(morph) = spec.morph_key.as_deref() {
    block.insert(txn, "prop:morphKey", morph);
  }
}

pub(crate) fn write_latex_block(
  blocks: &yrs::MapRef,
  txn: &mut yrs::TransactionMut<'_>,
  id: &str,
  index: &str,
  spec: &EdgelessLatexSpec,
) {
  let block = create_block(blocks, txn, id, "myoxus:latex", 1);
  let _ = block.insert(txn, "sys:children", yrs::ArrayPrelim::default());
  block.insert(txn, "prop:xywh", spec.bound.to_xywh().as_str());
  block.insert(txn, "prop:index", index);
  block.insert(txn, "prop:scale", spec.scale);
  block.insert(txn, "prop:rotate", spec.rotate);
  block.insert(txn, "prop:lockedBySelf", spec.locked_by_self);
  block.insert(txn, "prop:latex", spec.latex.as_str());
  if let Some(role) = spec.deck_role {
    block.insert(txn, "prop:deckRole", role.as_str());
  }
  if let Some(morph) = spec.morph_key.as_deref() {
    block.insert(txn, "prop:morphKey", morph);
  }
}

pub(crate) fn write_mermaid_block(
  blocks: &yrs::MapRef,
  txn: &mut yrs::TransactionMut<'_>,
  id: &str,
  index: &str,
  spec: &EdgelessMermaidSpec,
) {
  let block = create_block(blocks, txn, id, "myoxus:mermaid", 2);
  let _ = block.insert(txn, "sys:children", yrs::ArrayPrelim::default());
  let _ = block.insert(txn, "prop:childElementIds", yrs::MapPrelim::default());
  block.insert(txn, "prop:xywh", spec.bound.to_xywh().as_str());
  block.insert(txn, "prop:index", index);
  block.insert(txn, "prop:lockedBySelf", spec.locked_by_self);
  block.insert(txn, "prop:diagramVersion", 1.0_f64);
  block.insert(txn, "prop:familyData", "");
  let display_mode = if spec.display_mode.trim().is_empty() {
    "display"
  } else {
    spec.display_mode.as_str()
  };
  block.insert(txn, "prop:displayMode", display_mode);
  let source = block.insert(txn, "prop:source", yrs::TextPrelim::new(""));
  if !spec.source.is_empty() {
    source.insert(txn, 0, &spec.source);
  }
  block.insert(txn, "prop:lastValidSource", spec.source.as_str());
  block.insert(txn, "prop:sourceHash", "");
  let title = block.insert(txn, "prop:title", yrs::TextPrelim::new(""));
  if !spec.title.is_empty() {
    title.insert(txn, 0, &spec.title);
  }
  if !spec.caption.is_empty() {
    block.insert(txn, "prop:caption", spec.caption.as_str());
  }
  if let Some(diagram_type) = spec.diagram_type.as_deref().filter(|s| !s.trim().is_empty()) {
    block.insert(txn, "prop:diagramType", diagram_type);
  }
  if let Some(template_id) = spec.template_id.as_deref().filter(|s| !s.trim().is_empty()) {
    block.insert(txn, "prop:templateId", template_id);
  }
  if let Some(role) = spec.deck_role {
    block.insert(txn, "prop:deckRole", role.as_str());
  }
  if let Some(morph) = spec.morph_key.as_deref() {
    block.insert(txn, "prop:morphKey", morph);
  }
}

pub(crate) fn write_bpmn_block(
  blocks: &yrs::MapRef,
  txn: &mut yrs::TransactionMut<'_>,
  id: &str,
  index: &str,
  spec: &EdgelessBpmnSpec,
  id_seq: &mut Option<u64>,
) {
  let block = create_block(blocks, txn, id, "myoxus:bpmn", 2);
  let _ = block.insert(txn, "sys:children", yrs::ArrayPrelim::default());
  block.insert(txn, "prop:xywh", spec.bound.to_xywh().as_str());
  block.insert(txn, "prop:index", index);
  block.insert(txn, "prop:lockedBySelf", spec.locked_by_self);
  let title = block.insert(txn, "prop:title", yrs::TextPrelim::new(""));
  if !spec.title.is_empty() {
    title.insert(txn, 0, &spec.title);
  }
  block.insert(txn, "prop:caption", spec.caption.as_str());
  let heads = block.insert(txn, "prop:sourceHeads", yrs::MapPrelim::default());
  let _links = block.insert(txn, "prop:sourceLinks", yrs::MapPrelim::default());
  if !spec.xml.is_empty() {
    let head_id = spec
      .selected_head
      .clone()
      .filter(|s| !s.trim().is_empty())
      .unwrap_or_else(|| alloc_id_from(id_seq, "head"));
    heads.insert(txn, head_id.as_str(), spec.xml.as_str());
    block.insert(txn, "prop:selectedHead", head_id.as_str());
  } else {
    block.insert(txn, "prop:selectedHead", "");
  }
  if let Some(role) = spec.deck_role {
    block.insert(txn, "prop:deckRole", role.as_str());
  }
  if let Some(morph) = spec.morph_key.as_deref() {
    block.insert(txn, "prop:morphKey", morph);
  }
}

pub(crate) fn endpoint_to_any(endpoint: &EdgelessConnectorEndpoint) -> Any {
  let mut map = HashMap::new();
  if let Some(id) = &endpoint.id {
    map.insert("id".to_string(), Any::String(id.clone().into()));
  }
  if let Some([x, y]) = endpoint.position {
    map.insert(
      "position".to_string(),
      Any::Array(vec![Any::from(x), Any::from(y)].into()),
    );
  }
  Any::Map(Arc::new(map))
}

pub(crate) fn write_rich_block(
  blocks: &yrs::MapRef,
  txn: &mut yrs::TransactionMut<'_>,
  rich: &EdgelessRichBlock,
  id_seq: &mut Option<u64>,
) -> Option<String> {
  match rich {
    EdgelessRichBlock::Paragraph {
      kind,
      segments,
      text_align,
    } => {
      let id = alloc_id_from(id_seq, "par");
      let block = create_block(blocks, txn, &id, "myoxus:paragraph", 1);
      let _ = block.insert(txn, "sys:children", yrs::ArrayPrelim::default());
      block.insert(txn, "prop:type", kind.as_str());
      if let Some(align) = text_align {
        block.insert(txn, "prop:textAlign", align.as_str());
      }
      let text = block.insert(txn, "prop:text", yrs::TextPrelim::new(""));
      insert_yjs_segments(&text, txn, 0, segments);
      Some(id)
    }
    EdgelessRichBlock::List {
      kind,
      segments,
      checked,
      order,
      bullet_style,
      children,
    } => {
      let id = alloc_id_from(id_seq, "lst");
      let block = create_block(blocks, txn, &id, "myoxus:list", 1);
      let child_arr = block.insert(txn, "sys:children", yrs::ArrayPrelim::default());
      block.insert(txn, "prop:type", kind.as_str());
      block.insert(txn, "prop:checked", *checked);
      if let Some(ord) = order {
        block.insert(txn, "prop:order", f64::from(*ord));
      }
      if let Some(style) = bullet_style.as_deref().filter(|s| !s.is_empty()) {
        block.insert(txn, "prop:bulletStyle", style);
      }
      let text = block.insert(txn, "prop:text", yrs::TextPrelim::new(""));
      insert_yjs_segments(&text, txn, 0, segments);
      for nested in children {
        if let Some(child_id) = write_rich_block(blocks, txn, nested, id_seq) {
          child_arr.push_back(txn, child_id.as_str());
        }
      }
      Some(id)
    }
    EdgelessRichBlock::Table(spec) => write_table_block(blocks, txn, spec, id_seq),
  }
}

fn write_table_block(
  blocks: &yrs::MapRef,
  txn: &mut yrs::TransactionMut<'_>,
  spec: &EdgelessTableSpec,
  id_seq: &mut Option<u64>,
) -> Option<String> {
  let raw_col_count = spec.rows.iter().map(Vec::len).max().unwrap_or(0);
  if spec.rows.is_empty() || raw_col_count == 0 {
    return None;
  }
  let col_count = raw_col_count.min(MAX_TABLE_COLS);
  let max_rows = MAX_TABLE_ROWS.min(MAX_TABLE_CELLS / col_count.max(1));
  let row_count = spec.rows.len().min(max_rows);
  if row_count == 0 || col_count == 0 {
    return None;
  }
  let id = alloc_id_from(id_seq, "tbl");
  let block = create_block(blocks, txn, &id, "myoxus:table", 1);
  let _ = block.insert(txn, "sys:children", yrs::ArrayPrelim::default());
  if let Some(header_rows) = spec.header_rows {
    block.insert(txn, "prop:headerRows", f64::from(header_rows));
  }
  if let Some(header_column) = spec.header_column {
    block.insert(txn, "prop:headerColumn", header_column);
  }
  if let Some(striped) = spec.striped {
    block.insert(txn, "prop:striped", striped);
  }
  if let Some(appearance) = &spec.appearance {
    block.insert(txn, "prop:appearance", appearance.as_str());
  }
  if let Some(density) = &spec.density {
    block.insert(txn, "prop:density", density.as_str());
  }

  for row_idx in 0..row_count {
    let row_id = format!("row-{row_idx:04}");
    block.insert(txn, format!("prop:rows.{row_id}.rowId"), row_id.as_str());
    block.insert(
      txn,
      format!("prop:rows.{row_id}.order"),
      format!("a0{row_idx:08}1").as_str(),
    );
    if let Some(bg) = spec.row_backgrounds.get(row_idx).and_then(Option::as_deref) {
      block.insert(txn, format!("prop:rows.{row_id}.backgroundColor"), bg);
    }
  }
  for col_idx in 0..col_count {
    let col_id = format!("col-{col_idx:04}");
    block.insert(txn, format!("prop:columns.{col_id}.columnId"), col_id.as_str());
    block.insert(
      txn,
      format!("prop:columns.{col_id}.order"),
      format!("a0{col_idx:08}1").as_str(),
    );
    if let Some(width) = spec.column_widths.get(col_idx).copied().flatten() {
      block.insert(txn, format!("prop:columns.{col_id}.width"), width);
    }
    if let Some(align) = spec.column_alignments.get(col_idx).and_then(Option::as_deref) {
      block.insert(txn, format!("prop:columns.{col_id}.textAlign"), align);
    }
  }
  for (row_idx, row) in spec.rows.iter().take(row_count).enumerate() {
    let row_id = format!("row-{row_idx:04}");
    for col_idx in 0..col_count {
      let col_id = format!("col-{col_idx:04}");
      let text = block.insert(
        txn,
        format!("prop:cells.{row_id}:{col_id}.text"),
        yrs::TextPrelim::new(""),
      );
      if let Some(cell) = row.get(col_idx) {
        insert_yjs_segments(&text, txn, 0, &cell.segments);
        if let Some(bg) = &cell.background_color {
          block.insert(
            txn,
            format!("prop:cells.{row_id}:{col_id}.backgroundColor"),
            bg.as_str(),
          );
        }
        if let Some(colspan) = cell.colspan.filter(|v| *v >= 2) {
          block.insert(txn, format!("prop:cells.{row_id}:{col_id}.colspan"), f64::from(colspan));
        }
        if let Some(rowspan) = cell.rowspan.filter(|v| *v >= 2) {
          block.insert(txn, format!("prop:cells.{row_id}:{col_id}.rowspan"), f64::from(rowspan));
        }
      }
    }
  }
  Some(id)
}

// ---------------------------------------------------------------------------
// Typed Reader (`read_edgeless_deck`)
// ---------------------------------------------------------------------------

/// Decoded Edgeless slide element (either a surface primitive or a canvas block).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub enum EdgelessSlideElement {
  EdgelessText(EdgelessTextElement),
  Image(EdgelessImageElement),
  Note(EdgelessNoteElement),
  Shape(EdgelessShapeElement),
  SurfaceText(EdgelessSurfaceTextElement),
  Connector(EdgelessConnectorElement),
  Group(EdgelessGroupElement),
  Code(EdgelessCodeElement),
  Latex(EdgelessLatexElement),
  Mermaid(EdgelessMermaidElement),
  Bpmn(EdgelessBpmnElement),
}

impl EdgelessSlideElement {
  pub fn id(&self) -> &str {
    match self {
      Self::EdgelessText(e) => &e.id,
      Self::Image(e) => &e.id,
      Self::Note(e) => &e.id,
      Self::Shape(e) => &e.id,
      Self::SurfaceText(e) => &e.id,
      Self::Connector(e) => &e.id,
      Self::Group(e) => &e.id,
      Self::Code(e) => &e.id,
      Self::Latex(e) => &e.id,
      Self::Mermaid(e) => &e.id,
      Self::Bpmn(e) => &e.id,
    }
  }

  pub fn index(&self) -> &str {
    match self {
      Self::EdgelessText(e) => &e.index,
      Self::Image(e) => &e.index,
      Self::Note(e) => &e.index,
      Self::Shape(e) => &e.index,
      Self::SurfaceText(e) => &e.index,
      Self::Connector(e) => &e.index,
      Self::Group(e) => &e.index,
      Self::Code(e) => &e.index,
      Self::Latex(e) => &e.index,
      Self::Mermaid(e) => &e.index,
      Self::Bpmn(e) => &e.index,
    }
  }

  pub fn bound(&self) -> EdgelessBound {
    match self {
      Self::EdgelessText(e) => e.bound,
      Self::Image(e) => e.bound,
      Self::Note(e) => e.bound,
      Self::Shape(e) => e.bound,
      Self::SurfaceText(e) => e.bound,
      Self::Connector(e) => e.bound,
      Self::Group(e) => e.bound,
      Self::Code(e) => e.bound,
      Self::Latex(e) => e.bound,
      Self::Mermaid(e) => e.bound,
      Self::Bpmn(e) => e.bound,
    }
  }

  pub fn deck_role(&self) -> Option<DeckRole> {
    match self {
      Self::EdgelessText(e) => e.deck_role,
      Self::Image(e) => e.deck_role,
      Self::Note(e) => e.deck_role,
      Self::Shape(e) => e.deck_role,
      Self::SurfaceText(e) => e.deck_role,
      Self::Connector(e) => e.deck_role,
      Self::Group(e) => e.deck_role,
      Self::Code(e) => e.deck_role,
      Self::Latex(e) => e.deck_role,
      Self::Mermaid(e) => e.deck_role,
      Self::Bpmn(e) => e.deck_role,
    }
  }

  pub fn morph_key(&self) -> Option<&str> {
    match self {
      Self::EdgelessText(e) => e.morph_key.as_deref(),
      Self::Image(e) => e.morph_key.as_deref(),
      Self::Note(e) => e.morph_key.as_deref(),
      Self::Shape(e) => e.morph_key.as_deref(),
      Self::SurfaceText(e) => e.morph_key.as_deref(),
      Self::Connector(e) => e.morph_key.as_deref(),
      Self::Group(e) => e.morph_key.as_deref(),
      Self::Code(e) => e.morph_key.as_deref(),
      Self::Latex(e) => e.morph_key.as_deref(),
      Self::Mermaid(e) => e.morph_key.as_deref(),
      Self::Bpmn(e) => e.morph_key.as_deref(),
    }
  }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EdgelessTextElement {
  pub id: String,
  pub index: String,
  pub bound: EdgelessBound,
  pub blocks: Vec<EdgelessRichBlock>,
  pub color: String,
  pub font_family: String,
  pub font_style: String,
  pub font_weight: String,
  pub text_align: String,
  pub has_max_width: bool,
  pub scale: f64,
  pub rotate: f64,
  pub locked_by_self: bool,
  pub deck_role: Option<DeckRole>,
  pub morph_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EdgelessImageElement {
  pub id: String,
  pub index: String,
  pub bound: EdgelessBound,
  pub source_id: String,
  pub caption: String,
  pub width: f64,
  pub height: f64,
  pub size: i64,
  pub rotate: f64,
  pub locked_by_self: bool,
  pub deck_role: Option<DeckRole>,
  pub morph_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EdgelessNoteElement {
  pub id: String,
  pub index: String,
  pub bound: EdgelessBound,
  pub background: String,
  pub blocks: Vec<EdgelessRichBlock>,
  pub locked_by_self: bool,
  pub deck_role: Option<DeckRole>,
  pub morph_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EdgelessShapeElement {
  pub id: String,
  pub index: String,
  pub bound: EdgelessBound,
  pub shape_type: String,
  pub shape_style: String,
  pub filled: bool,
  pub fill_color: String,
  pub stroke_color: String,
  pub stroke_width: f64,
  pub stroke_style: String,
  pub radius: f64,
  pub rotate: f64,
  pub roughness: f64,
  pub opacity: f64,
  pub contour: Vec<[f64; 2]>,
  pub text: Option<String>,
  pub color: String,
  pub font_family: String,
  pub font_size: f64,
  pub font_weight: String,
  pub font_style: String,
  pub text_align: String,
  pub text_vertical_align: String,
  pub locked_by_self: bool,
  pub deck_role: Option<DeckRole>,
  pub morph_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EdgelessSurfaceTextElement {
  pub id: String,
  pub index: String,
  pub bound: EdgelessBound,
  pub text: String,
  pub color: String,
  pub font_family: String,
  pub font_size: f64,
  pub font_weight: String,
  pub font_style: String,
  pub text_align: String,
  pub rotate: f64,
  pub has_max_width: bool,
  pub locked_by_self: bool,
  pub deck_role: Option<DeckRole>,
  pub morph_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EdgelessConnectorElement {
  pub id: String,
  pub index: String,
  pub bound: EdgelessBound,
  pub mode: u8,
  pub stroke: String,
  pub stroke_width: f64,
  pub stroke_style: String,
  pub rough: bool,
  pub front_endpoint_style: String,
  pub rear_endpoint_style: String,
  pub source: EdgelessConnectorEndpoint,
  pub target: EdgelessConnectorEndpoint,
  pub locked_by_self: bool,
  pub deck_role: Option<DeckRole>,
  pub morph_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EdgelessGroupElement {
  pub id: String,
  pub index: String,
  pub bound: EdgelessBound,
  pub title: String,
  pub child_ids: Vec<String>,
  pub locked_by_self: bool,
  pub deck_role: Option<DeckRole>,
  pub morph_key: Option<String>,
}

/// Decoded `myoxus:code` block placed on a presentation slide.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EdgelessCodeElement {
  pub id: String,
  pub index: String,
  pub bound: EdgelessBound,
  pub code: String,
  pub language: Option<String>,
  pub wrap: bool,
  pub caption: String,
  pub preview: Option<bool>,
  pub line_number: Option<bool>,
  pub rotate: f64,
  pub locked_by_self: bool,
  pub deck_role: Option<DeckRole>,
  pub morph_key: Option<String>,
}

/// Decoded `myoxus:latex` block placed on a presentation slide.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EdgelessLatexElement {
  pub id: String,
  pub index: String,
  pub bound: EdgelessBound,
  pub latex: String,
  pub scale: f64,
  pub rotate: f64,
  pub locked_by_self: bool,
  pub deck_role: Option<DeckRole>,
  pub morph_key: Option<String>,
}

/// Decoded `myoxus:mermaid` diagram block placed on a presentation slide.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EdgelessMermaidElement {
  pub id: String,
  pub index: String,
  pub bound: EdgelessBound,
  pub source: String,
  pub title: String,
  pub caption: String,
  pub diagram_type: Option<String>,
  pub display_mode: String,
  pub template_id: Option<String>,
  pub locked_by_self: bool,
  pub deck_role: Option<DeckRole>,
  pub morph_key: Option<String>,
}

/// Decoded `myoxus:bpmn` diagram block placed on a presentation slide.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EdgelessBpmnElement {
  pub id: String,
  pub index: String,
  pub bound: EdgelessBound,
  pub title: String,
  pub caption: String,
  pub xml: String,
  pub selected_head: Option<String>,
  pub locked_by_self: bool,
  pub deck_role: Option<DeckRole>,
  pub morph_key: Option<String>,
}

/// Decoded presentation slide (`myoxus:frame`) with its resolved members.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EdgelessFrameSnapshot {
  pub id: String,
  pub title: String,
  pub bound: EdgelessBound,
  pub index: String,
  pub presentation_index: Option<String>,
  pub background: String,
  pub notes: Option<String>,
  pub hidden: bool,
  pub slide_layout: Option<String>,
  pub transition: Option<SlideTransition>,
  pub locked_by_self: bool,
  pub deck_role: Option<DeckRole>,
  pub morph_key: Option<String>,
  pub explicit_child_ids: Vec<String>,
  /// Resolved elements belonging to this slide (explicit + spatial fallback, z-ordered by `index`).
  pub elements: Vec<EdgelessSlideElement>,
}

/// Typed representation of a decoded Edgeless presentation document.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EdgelessDeckSnapshot {
  pub page_title: String,
  pub surface_id: Option<String>,
  pub presentation_deck_meta: Option<PresentationDeckMeta>,
  /// Frames ordered strictly by `EdgelessFrameManager.framePresentationComparator`.
  pub frames: Vec<EdgelessFrameSnapshot>,
  /// Elements on the canvas not owned by any frame.
  pub unframed_elements: Vec<EdgelessSlideElement>,
}

/// Decode a Virgultum Yjs v1 update snapshot into a typed [`EdgelessDeckSnapshot`].
#[instrument(skip(snapshot_bytes), fields(bytes = snapshot_bytes.len()))]
pub fn read_edgeless_deck(snapshot_bytes: &[u8]) -> Result<EdgelessDeckSnapshot, EdgelessReadError> {
  let doc = Doc::new();
  let _blocks = doc.get_or_insert_map("blocks");
  if !snapshot_bytes.is_empty() {
    let update = Update::decode_v1(snapshot_bytes).map_err(|err| EdgelessReadError::InvalidUpdate(err.to_string()))?;
    let mut txn = doc.transact_mut();
    txn
      .apply_update(update)
      .map_err(|err| EdgelessReadError::InvalidUpdate(err.to_string()))?;
  }
  read_edgeless_deck_from_doc(&doc)
}

/// Decode an already-materialized [`yrs::Doc`] into a typed [`EdgelessDeckSnapshot`].
pub fn read_edgeless_deck_from_doc(doc: &Doc) -> Result<EdgelessDeckSnapshot, EdgelessReadError> {
  let blocks = doc.get_or_insert_map("blocks");
  let txn = doc.transact();
  if blocks.len(&txn) == 0 {
    return Err(EdgelessReadError::MissingBlocksRoot);
  }

  let mut page_title = String::new();
  let mut surface_id: Option<String> = None;
  let mut presentation_deck_meta: Option<PresentationDeckMeta> = None;
  let mut raw_frames: Vec<RawFrame> = Vec::new();
  let mut all_elements: HashMap<String, EdgelessSlideElement> = HashMap::new();
  let mut rich_visited: HashSet<String> = HashSet::new();
  let mut rich_budget: usize = MAX_RICH_BLOCKS;
  let mut table_cell_budget: usize = MAX_DECK_TABLE_CELLS;

  let mut surface_child_ids: HashSet<String> = HashSet::new();
  let mut rich_container_child_ids: HashSet<String> = HashSet::new();
  let mut deferred_slide_blocks: Vec<(String, String, yrs::MapRef)> = Vec::new();

  for (block_id, value) in blocks.iter(&txn) {
    let Out::YMap(block) = value else { continue };
    let flavour = resolve_flavour(&map_string(&block, &txn, "sys:flavour").unwrap_or_default()).to_string();
    match flavour.as_str() {
      "myoxus:page" => {
        page_title = read_text_or_string(&block, &txn, "prop:title").unwrap_or_default();
      }
      "myoxus:surface" => {
        surface_id = Some(block_id.to_string());
        if let Some(Out::YArray(children)) = block.get(&txn, "sys:children") {
          for child_val in children.iter(&txn) {
            if let Out::Any(Any::String(cid)) = child_val {
              surface_child_ids.insert(cid.to_string());
            }
          }
        }
        if let Some(val) = block.get(&txn, "prop:presentationDeckMeta")
          && let Some(json_val) = out_to_json(val, &txn, 0)
        {
          presentation_deck_meta = serde_json::from_value(json_val).ok();
        }
        if let Some(elements_map) = surface_elements_map(&block, &txn) {
          for (el_id, el_val) in elements_map.iter(&txn) {
            let Out::YMap(el_map) = el_val else { continue };
            if let Some(parsed) = parse_surface_element(el_id, &el_map, &txn) {
              all_elements.insert(el_id.to_string(), parsed);
            }
          }
        }
      }
      "myoxus:frame" => {
        raw_frames.push(parse_frame(block_id, &block, &txn));
      }
      "myoxus:edgeless-text" => {
        collect_direct_sys_children(&block, &txn, &mut rich_container_child_ids);
        let parsed = parse_edgeless_text(
          block_id,
          &block,
          &blocks,
          &txn,
          &mut rich_visited,
          &mut rich_budget,
          &mut table_cell_budget,
        );
        all_elements.insert(block_id.to_string(), EdgelessSlideElement::EdgelessText(parsed));
      }
      "myoxus:image" => {
        let parsed = parse_image_block(block_id, &block, &txn);
        all_elements.insert(block_id.to_string(), EdgelessSlideElement::Image(parsed));
      }
      "myoxus:note" => {
        collect_direct_sys_children(&block, &txn, &mut rich_container_child_ids);
        let parsed = parse_note_block(
          block_id,
          &block,
          &blocks,
          &txn,
          &mut rich_visited,
          &mut rich_budget,
          &mut table_cell_budget,
        );
        all_elements.insert(block_id.to_string(), EdgelessSlideElement::Note(parsed));
      }
      "myoxus:paragraph" | "myoxus:list" | "myoxus:callout" | "myoxus:footnote-definition" => {
        collect_direct_sys_children(&block, &txn, &mut rich_container_child_ids);
      }
      "myoxus:code" | "myoxus:latex" | "myoxus:mermaid" | "myoxus:bpmn" => {
        deferred_slide_blocks.push((block_id.to_string(), flavour, block));
      }
      _ => {}
    }
  }

  let mut explicit_slide_block_ids: HashSet<String> = HashSet::new();
  for frame in &raw_frames {
    for cid in &frame.explicit_child_ids {
      explicit_slide_block_ids.insert(cid.clone());
    }
  }
  for el in all_elements.values() {
    if let EdgelessSlideElement::Group(group) = el {
      for cid in &group.child_ids {
        explicit_slide_block_ids.insert(cid.clone());
      }
    }
  }

  for (block_id, flavour, block) in deferred_slide_blocks {
    let has_xywh = map_string(&block, &txn, "prop:xywh")
      .and_then(|s| EdgelessBound::from_xywh(&s))
      .is_some();
    let is_slide_element = surface_child_ids.contains(&block_id)
      || explicit_slide_block_ids.contains(&block_id)
      || (!rich_container_child_ids.contains(&block_id) && has_xywh);
    if !is_slide_element {
      continue;
    }
    let parsed = match flavour.as_str() {
      "myoxus:code" => EdgelessSlideElement::Code(parse_code_block(&block_id, &block, &txn)),
      "myoxus:latex" => EdgelessSlideElement::Latex(parse_latex_block(&block_id, &block, &txn)),
      "myoxus:mermaid" => EdgelessSlideElement::Mermaid(parse_mermaid_block(&block_id, &block, &txn)),
      "myoxus:bpmn" => EdgelessSlideElement::Bpmn(parse_bpmn_block(&block_id, &block, &txn)),
      _ => continue,
    };
    all_elements.insert(block_id, parsed);
  }

  // Compute group bounds from their children so spatial containment works accurately on groups.
  let group_ids: Vec<String> = all_elements
    .iter()
    .filter_map(|(id, el)| matches!(el, EdgelessSlideElement::Group(_)).then_some(id.clone()))
    .collect();
  for gid in &group_ids {
    let computed = compute_group_bound(gid, &all_elements, &mut HashSet::new(), 0);
    if let Some(bound) = computed
      && let Some(EdgelessSlideElement::Group(group)) = all_elements.get_mut(gid)
    {
      group.bound = bound;
    }
  }

  // Sort frames with exact `EdgelessFrameManager.framePresentationComparator`.
  raw_frames.sort_by(compare_frames_presentation_order);

  // Determine elements already inside a group (non-top-level) and elements explicitly owned by a frame.
  let mut grouped_children: HashSet<String> = HashSet::new();
  for el in all_elements.values() {
    if let EdgelessSlideElement::Group(group) = el {
      for cid in &group.child_ids {
        grouped_children.insert(cid.clone());
      }
    }
  }
  let mut explicit_parent_frame: HashMap<String, String> = HashMap::new();
  for frame in &raw_frames {
    for cid in &frame.explicit_child_ids {
      explicit_parent_frame
        .entry(cid.clone())
        .or_insert_with(|| frame.id.clone());
    }
  }

  // Assign each top-level unowned element to at most one winning frame (mirroring `resolveFrameContents`).
  let mut spatial_assignments: HashMap<String, Vec<String>> = HashMap::new();
  for (el_id, el) in &all_elements {
    if grouped_children.contains(el_id) || explicit_parent_frame.contains_key(el_id) {
      continue;
    }
    let competing: Vec<&RawFrame> = raw_frames
      .iter()
      .filter(|frame| frame.bound.contains_element(el.bound()))
      .collect();
    if let Some(winner) = pick_winning_frame(&competing) {
      spatial_assignments
        .entry(winner.id.clone())
        .or_default()
        .push(el_id.clone());
    }
  }

  let mut claimed_ids: HashSet<String> = HashSet::new();
  let mut frames = Vec::with_capacity(raw_frames.len());
  for frame in raw_frames {
    let mut member_ids: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::from([frame.id.clone()]);

    for cid in &frame.explicit_child_ids {
      if explicit_parent_frame.get(cid).is_some_and(|owner| owner == &frame.id)
        && !claimed_ids.contains(cid)
        && seen.insert(cid.clone())
        && all_elements.contains_key(cid)
      {
        member_ids.push(cid.clone());
      }
    }
    if let Some(spatial) = spatial_assignments.get(&frame.id) {
      for cid in spatial {
        if !claimed_ids.contains(cid) && seen.insert(cid.clone()) {
          member_ids.push(cid.clone());
        }
      }
    }

    // Expand group members recursively (preserving group itself + children with cycle guard).
    let mut resolved: Vec<EdgelessSlideElement> = Vec::new();
    let mut visited: HashSet<String> = HashSet::from([frame.id.clone()]);
    for mid in member_ids {
      collect_element_recursive(&mid, &all_elements, &claimed_ids, &mut visited, &mut resolved, 0);
    }
    resolved.sort_by(|a, b| a.index().cmp(b.index()).then_with(|| a.id().cmp(b.id())));
    for el in &resolved {
      claimed_ids.insert(el.id().to_string());
    }

    frames.push(EdgelessFrameSnapshot {
      id: frame.id,
      title: frame.title,
      bound: frame.bound,
      index: frame.index,
      presentation_index: frame.presentation_index,
      background: frame.background,
      notes: frame.notes,
      hidden: frame.hidden,
      slide_layout: frame.slide_layout,
      transition: frame.transition,
      locked_by_self: frame.locked_by_self,
      deck_role: frame.deck_role,
      morph_key: frame.morph_key,
      explicit_child_ids: frame.explicit_child_ids,
      elements: resolved,
    });
  }

  let mut unframed_elements: Vec<EdgelessSlideElement> = all_elements
    .into_iter()
    .filter(|(id, _)| !claimed_ids.contains(id))
    .map(|(_, el)| el)
    .collect();
  unframed_elements.sort_by(|a, b| a.index().cmp(b.index()).then_with(|| a.id().cmp(b.id())));

  Ok(EdgelessDeckSnapshot {
    page_title,
    surface_id,
    presentation_deck_meta,
    frames,
    unframed_elements,
  })
}

struct RawFrame {
  id: String,
  title: String,
  bound: EdgelessBound,
  index: String,
  presentation_index: Option<String>,
  background: String,
  notes: Option<String>,
  hidden: bool,
  slide_layout: Option<String>,
  transition: Option<SlideTransition>,
  locked_by_self: bool,
  deck_role: Option<DeckRole>,
  morph_key: Option<String>,
  explicit_child_ids: Vec<String>,
}

/// Exact Rust mirror of `EdgelessFrameManager.framePresentationComparator`.
fn compare_frames_presentation_order(a: &RawFrame, b: &RawFrame) -> Ordering {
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

/// Exact Rust mirror of `EdgelessFrameManager._pickWinningFrame`.
fn pick_winning_frame<'a>(candidates: &[&'a RawFrame]) -> Option<&'a RawFrame> {
  if candidates.is_empty() {
    return None;
  }
  if candidates.len() == 1 {
    return Some(candidates[0]);
  }
  let innermost: Vec<&RawFrame> = candidates
    .iter()
    .copied()
    .filter(|candidate| {
      !candidates.iter().any(|other| {
        other.id != candidate.id
          && (candidate.explicit_child_ids.contains(&other.id)
            || (candidate.bound.contains_bound(other.bound) && !other.bound.contains_bound(candidate.bound)))
      })
    })
    .collect();
  let pool = if innermost.is_empty() { candidates } else { &innermost };
  pool
    .iter()
    .copied()
    .max_by(|a, b| a.index.cmp(&b.index).then_with(|| a.id.cmp(&b.id)))
}

const MAX_GROUP_DEPTH: usize = 16;
const MAX_RICH_BLOCKS: usize = 20_000;
const MAX_TABLE_ROWS: usize = 500;
const MAX_TABLE_COLS: usize = 100;
const MAX_TABLE_CELLS: usize = 50_000;
const MAX_DECK_TABLE_CELLS: usize = 100_000;

fn collect_element_recursive(
  id: &str,
  all: &HashMap<String, EdgelessSlideElement>,
  claimed: &HashSet<String>,
  visited: &mut HashSet<String>,
  out: &mut Vec<EdgelessSlideElement>,
  depth: usize,
) {
  if depth > MAX_GROUP_DEPTH || claimed.contains(id) || !visited.insert(id.to_string()) {
    return;
  }
  let Some(el) = all.get(id) else { return };
  out.push(el.clone());
  if let EdgelessSlideElement::Group(group) = el {
    for cid in &group.child_ids {
      collect_element_recursive(cid, all, claimed, visited, out, depth + 1);
    }
  }
}

fn compute_group_bound(
  group_id: &str,
  all: &HashMap<String, EdgelessSlideElement>,
  visiting: &mut HashSet<String>,
  depth: usize,
) -> Option<EdgelessBound> {
  if depth > MAX_GROUP_DEPTH || !visiting.insert(group_id.to_string()) {
    return None;
  }
  let Some(EdgelessSlideElement::Group(group)) = all.get(group_id) else {
    return None;
  };
  let mut min_x = f64::INFINITY;
  let mut min_y = f64::INFINITY;
  let mut max_x = f64::NEG_INFINITY;
  let mut max_y = f64::NEG_INFINITY;
  for cid in &group.child_ids {
    let b = match all.get(cid) {
      Some(EdgelessSlideElement::Group(_)) => compute_group_bound(cid, all, visiting, depth + 1),
      Some(other) => Some(other.bound()),
      None => None,
    };
    if let Some(b) = b {
      min_x = min_x.min(b.x);
      min_y = min_y.min(b.y);
      max_x = max_x.max(b.max_x());
      max_y = max_y.max(b.max_y());
    }
  }
  if min_x.is_finite() && min_y.is_finite() && max_x.is_finite() && max_y.is_finite() {
    Some(EdgelessBound::new(
      min_x,
      min_y,
      (max_x - min_x).max(0.0),
      (max_y - min_y).max(0.0),
    ))
  } else {
    None
  }
}

pub(crate) fn surface_elements_map(surface: &yrs::MapRef, txn: &impl ReadTxn) -> Option<yrs::MapRef> {
  let Out::YMap(boxed) = surface.get(txn, "prop:elements")? else {
    return None;
  };
  match boxed.get(txn, "value") {
    Some(Out::YMap(map)) => Some(map),
    _ => Some(boxed),
  }
}

fn parse_frame(id: &str, block: &yrs::MapRef, txn: &impl ReadTxn) -> RawFrame {
  let title = read_text_or_string(block, txn, "prop:title").unwrap_or_default();
  let bound = map_string(block, txn, "prop:xywh")
    .and_then(|s| EdgelessBound::from_xywh(&s))
    .unwrap_or_default();
  let index = map_string(block, txn, "prop:index").unwrap_or_default();
  let presentation_index = map_string(block, txn, "prop:presentationIndex").filter(|s| !s.is_empty());
  let background = read_color_prop(block, txn, "prop:background").unwrap_or_else(|| "transparent".to_string());
  let notes = read_text_or_string(block, txn, "prop:notes");
  let hidden = map_bool(block, txn, "prop:hidden").unwrap_or(false);
  let slide_layout = map_string(block, txn, "prop:slideLayout").filter(|s| !s.is_empty());
  let transition = block
    .get(txn, "prop:transition")
    .and_then(|val| out_to_json(val, txn, 0))
    .and_then(|val| serde_json::from_value(val).ok());
  let locked_by_self = map_bool(block, txn, "prop:lockedBySelf").unwrap_or(false);
  let deck_role = map_string(block, txn, "prop:deckRole").and_then(|s| DeckRole::parse(&s));
  let morph_key = map_string(block, txn, "prop:morphKey").filter(|s| !s.is_empty());

  let mut explicit_child_ids = Vec::new();
  if let Some(val) = block.get(txn, "prop:childElementIds") {
    match val {
      Out::YMap(map) => {
        for (k, v) in map.iter(txn) {
          if matches!(v, Out::Any(Any::Bool(true))) {
            explicit_child_ids.push(k.to_string());
          }
        }
      }
      Out::Any(Any::Map(map)) => {
        for (k, v) in map.iter() {
          if matches!(v, Any::Bool(true)) {
            explicit_child_ids.push(k.clone());
          }
        }
      }
      _ => {}
    }
  }
  explicit_child_ids.sort();

  RawFrame {
    id: id.to_string(),
    title,
    bound,
    index,
    presentation_index,
    background,
    notes,
    hidden,
    slide_layout,
    transition,
    locked_by_self,
    deck_role,
    morph_key,
    explicit_child_ids,
  }
}

fn parse_edgeless_text(
  id: &str,
  block: &yrs::MapRef,
  blocks: &yrs::MapRef,
  txn: &impl ReadTxn,
  rich_visited: &mut HashSet<String>,
  rich_budget: &mut usize,
  table_cell_budget: &mut usize,
) -> EdgelessTextElement {
  let rich_blocks = read_child_rich_blocks(block, blocks, txn, 0, rich_visited, rich_budget, table_cell_budget);
  EdgelessTextElement {
    id: id.to_string(),
    index: map_string(block, txn, "prop:index").unwrap_or_default(),
    bound: map_string(block, txn, "prop:xywh")
      .and_then(|s| EdgelessBound::from_xywh(&s))
      .unwrap_or_default(),
    blocks: rich_blocks,
    color: read_color_prop(block, txn, "prop:color").unwrap_or_else(|| "#1f2937".to_string()),
    font_family: map_string(block, txn, "prop:fontFamily").unwrap_or_else(|| "Inter".to_string()),
    font_style: map_string(block, txn, "prop:fontStyle").unwrap_or_else(|| "normal".to_string()),
    font_weight: map_string(block, txn, "prop:fontWeight").unwrap_or_else(|| "400".to_string()),
    text_align: map_string(block, txn, "prop:textAlign").unwrap_or_else(|| "left".to_string()),
    has_max_width: map_bool(block, txn, "prop:hasMaxWidth").unwrap_or(false),
    scale: map_f64(block, txn, "prop:scale").unwrap_or(1.0),
    rotate: map_f64(block, txn, "prop:rotate").unwrap_or(0.0),
    locked_by_self: map_bool(block, txn, "prop:lockedBySelf").unwrap_or(false),
    deck_role: map_string(block, txn, "prop:deckRole").and_then(|s| DeckRole::parse(&s)),
    morph_key: map_string(block, txn, "prop:morphKey").filter(|s| !s.is_empty()),
  }
}

fn parse_note_block(
  id: &str,
  block: &yrs::MapRef,
  blocks: &yrs::MapRef,
  txn: &impl ReadTxn,
  rich_visited: &mut HashSet<String>,
  rich_budget: &mut usize,
  table_cell_budget: &mut usize,
) -> EdgelessNoteElement {
  EdgelessNoteElement {
    id: id.to_string(),
    index: map_string(block, txn, "prop:index").unwrap_or_default(),
    bound: map_string(block, txn, "prop:xywh")
      .and_then(|s| EdgelessBound::from_xywh(&s))
      .unwrap_or_default(),
    background: read_color_prop(block, txn, "prop:background").unwrap_or_else(|| "#ffffff".to_string()),
    blocks: read_child_rich_blocks(block, blocks, txn, 0, rich_visited, rich_budget, table_cell_budget),
    locked_by_self: map_bool(block, txn, "prop:lockedBySelf").unwrap_or(false),
    deck_role: map_string(block, txn, "prop:deckRole").and_then(|s| DeckRole::parse(&s)),
    morph_key: map_string(block, txn, "prop:morphKey").filter(|s| !s.is_empty()),
  }
}

fn collect_direct_sys_children(block: &yrs::MapRef, txn: &impl ReadTxn, out: &mut HashSet<String>) {
  if let Some(Out::YArray(children)) = block.get(txn, "sys:children") {
    for child_val in children.iter(txn) {
      if let Out::Any(Any::String(cid)) = child_val {
        out.insert(cid.to_string());
      }
    }
  }
}

fn parse_code_block(id: &str, block: &yrs::MapRef, txn: &impl ReadTxn) -> EdgelessCodeElement {
  EdgelessCodeElement {
    id: id.to_string(),
    index: map_string(block, txn, "prop:index").unwrap_or_default(),
    bound: map_string(block, txn, "prop:xywh")
      .and_then(|s| EdgelessBound::from_xywh(&s))
      .unwrap_or_default(),
    code: read_text_or_string(block, txn, "prop:text").unwrap_or_default(),
    language: map_string(block, txn, "prop:language").filter(|s| !s.trim().is_empty()),
    wrap: map_bool(block, txn, "prop:wrap").unwrap_or(false),
    caption: map_string(block, txn, "prop:caption").unwrap_or_default(),
    preview: map_bool(block, txn, "prop:preview"),
    line_number: map_bool(block, txn, "prop:lineNumber"),
    rotate: map_f64(block, txn, "prop:rotate").unwrap_or(0.0),
    locked_by_self: map_bool(block, txn, "prop:lockedBySelf").unwrap_or(false),
    deck_role: map_string(block, txn, "prop:deckRole").and_then(|s| DeckRole::parse(&s)),
    morph_key: map_string(block, txn, "prop:morphKey").filter(|s| !s.is_empty()),
  }
}

fn parse_latex_block(id: &str, block: &yrs::MapRef, txn: &impl ReadTxn) -> EdgelessLatexElement {
  EdgelessLatexElement {
    id: id.to_string(),
    index: map_string(block, txn, "prop:index").unwrap_or_default(),
    bound: map_string(block, txn, "prop:xywh")
      .and_then(|s| EdgelessBound::from_xywh(&s))
      .unwrap_or_default(),
    latex: read_text_or_string(block, txn, "prop:latex").unwrap_or_default(),
    scale: map_f64(block, txn, "prop:scale").unwrap_or(1.0),
    rotate: map_f64(block, txn, "prop:rotate").unwrap_or(0.0),
    locked_by_self: map_bool(block, txn, "prop:lockedBySelf").unwrap_or(false),
    deck_role: map_string(block, txn, "prop:deckRole").and_then(|s| DeckRole::parse(&s)),
    morph_key: map_string(block, txn, "prop:morphKey").filter(|s| !s.is_empty()),
  }
}

fn parse_mermaid_block(id: &str, block: &yrs::MapRef, txn: &impl ReadTxn) -> EdgelessMermaidElement {
  let source = read_text_or_string(block, txn, "prop:source")
    .filter(|s| !s.is_empty())
    .or_else(|| map_string(block, txn, "prop:lastValidSource"))
    .unwrap_or_default();
  EdgelessMermaidElement {
    id: id.to_string(),
    index: map_string(block, txn, "prop:index").unwrap_or_default(),
    bound: map_string(block, txn, "prop:xywh")
      .and_then(|s| EdgelessBound::from_xywh(&s))
      .unwrap_or_default(),
    source,
    title: read_text_or_string(block, txn, "prop:title").unwrap_or_default(),
    caption: map_string(block, txn, "prop:caption").unwrap_or_default(),
    diagram_type: map_string(block, txn, "prop:diagramType").filter(|s| !s.trim().is_empty()),
    display_mode: map_string(block, txn, "prop:displayMode").unwrap_or_else(|| "display".to_string()),
    template_id: map_string(block, txn, "prop:templateId").filter(|s| !s.trim().is_empty()),
    locked_by_self: map_bool(block, txn, "prop:lockedBySelf").unwrap_or(false),
    deck_role: map_string(block, txn, "prop:deckRole").and_then(|s| DeckRole::parse(&s)),
    morph_key: map_string(block, txn, "prop:morphKey").filter(|s| !s.is_empty()),
  }
}

fn parse_bpmn_block(id: &str, block: &yrs::MapRef, txn: &impl ReadTxn) -> EdgelessBpmnElement {
  let selected_head = map_string(block, txn, "prop:selectedHead").filter(|s| !s.trim().is_empty());
  let mut heads: Vec<(String, String)> = Vec::new();
  if let Some(val) = block.get(txn, "prop:sourceHeads") {
    match val {
      Out::YMap(map) => {
        for (k, v) in map.iter(txn) {
          if let Out::Any(Any::String(s)) = v {
            heads.push((k.to_string(), s.to_string()));
          } else if let Out::YText(t) = v {
            heads.push((k.to_string(), t.get_string(txn)));
          }
        }
      }
      Out::Any(Any::Map(map)) => {
        for (k, v) in map.iter() {
          if let Any::String(s) = v {
            heads.push((k.clone(), s.to_string()));
          }
        }
      }
      _ => {}
    }
  }
  heads.sort_by(|a, b| a.0.cmp(&b.0));
  let xml = selected_head
    .as_deref()
    .and_then(|head| heads.iter().find(|(k, _)| k == head).map(|(_, v)| v.clone()))
    .or_else(|| heads.first().map(|(_, v)| v.clone()))
    .unwrap_or_default();
  EdgelessBpmnElement {
    id: id.to_string(),
    index: map_string(block, txn, "prop:index").unwrap_or_default(),
    bound: map_string(block, txn, "prop:xywh")
      .and_then(|s| EdgelessBound::from_xywh(&s))
      .unwrap_or_default(),
    title: read_text_or_string(block, txn, "prop:title").unwrap_or_default(),
    caption: map_string(block, txn, "prop:caption").unwrap_or_default(),
    xml,
    selected_head,
    locked_by_self: map_bool(block, txn, "prop:lockedBySelf").unwrap_or(false),
    deck_role: map_string(block, txn, "prop:deckRole").and_then(|s| DeckRole::parse(&s)),
    morph_key: map_string(block, txn, "prop:morphKey").filter(|s| !s.is_empty()),
  }
}

fn parse_image_block(id: &str, block: &yrs::MapRef, txn: &impl ReadTxn) -> EdgelessImageElement {
  EdgelessImageElement {
    id: id.to_string(),
    index: map_string(block, txn, "prop:index").unwrap_or_default(),
    bound: map_string(block, txn, "prop:xywh")
      .and_then(|s| EdgelessBound::from_xywh(&s))
      .unwrap_or_default(),
    source_id: map_string(block, txn, "prop:sourceId").unwrap_or_default(),
    caption: map_string(block, txn, "prop:caption").unwrap_or_default(),
    width: map_f64(block, txn, "prop:width").unwrap_or(0.0),
    height: map_f64(block, txn, "prop:height").unwrap_or(0.0),
    size: map_f64(block, txn, "prop:size").map(|v| v as i64).unwrap_or(-1),
    rotate: map_f64(block, txn, "prop:rotate").unwrap_or(0.0),
    locked_by_self: map_bool(block, txn, "prop:lockedBySelf").unwrap_or(false),
    deck_role: map_string(block, txn, "prop:deckRole").and_then(|s| DeckRole::parse(&s)),
    morph_key: map_string(block, txn, "prop:morphKey").filter(|s| !s.is_empty()),
  }
}

fn parse_surface_element(id: &str, map: &yrs::MapRef, txn: &impl ReadTxn) -> Option<EdgelessSlideElement> {
  let kind = map_string(map, txn, "type")?;
  let index = map_string(map, txn, "index").unwrap_or_default();
  let bound = map_string(map, txn, "xywh")
    .and_then(|s| EdgelessBound::from_xywh(&s))
    .unwrap_or_default();
  let locked_by_self = map_bool(map, txn, "lockedBySelf").unwrap_or(false);
  let deck_role = map_string(map, txn, "deckRole").and_then(|s| DeckRole::parse(&s));
  let morph_key = map_string(map, txn, "morphKey").filter(|s| !s.is_empty());

  match kind.as_str() {
    "shape" => {
      let contour = read_contour(map, txn, "contour")
        .or_else(|| read_contour(map, txn, "mermaidContour"))
        .unwrap_or_default();
      Some(EdgelessSlideElement::Shape(EdgelessShapeElement {
        id: id.to_string(),
        index,
        bound,
        shape_type: map_string(map, txn, "shapeType").unwrap_or_else(|| "rect".to_string()),
        shape_style: map_string(map, txn, "shapeStyle").unwrap_or_else(|| "General".to_string()),
        filled: map_bool(map, txn, "filled").unwrap_or(false),
        fill_color: read_color_prop(map, txn, "fillColor").unwrap_or_else(|| "#ffffff".to_string()),
        stroke_color: read_color_prop(map, txn, "strokeColor").unwrap_or_else(|| "#1f2937".to_string()),
        stroke_width: map_f64(map, txn, "strokeWidth").unwrap_or(2.0),
        stroke_style: map_string(map, txn, "strokeStyle").unwrap_or_else(|| "solid".to_string()),
        radius: map_f64(map, txn, "radius").unwrap_or(0.0),
        rotate: map_f64(map, txn, "rotate").unwrap_or(0.0),
        roughness: map_f64(map, txn, "roughness").unwrap_or(1.4),
        opacity: map_f64(map, txn, "opacity").unwrap_or(1.0).clamp(0.0, 1.0),
        contour,
        text: read_text_or_string(map, txn, "text"),
        color: read_color_prop(map, txn, "color").unwrap_or_else(|| "#1f2937".to_string()),
        font_family: map_string(map, txn, "fontFamily").unwrap_or_else(|| "Inter".to_string()),
        font_size: map_f64(map, txn, "fontSize").unwrap_or(16.0),
        font_weight: map_string(map, txn, "fontWeight").unwrap_or_else(|| "400".to_string()),
        font_style: map_string(map, txn, "fontStyle").unwrap_or_else(|| "normal".to_string()),
        text_align: map_string(map, txn, "textAlign").unwrap_or_else(|| "center".to_string()),
        text_vertical_align: map_string(map, txn, "textVerticalAlign").unwrap_or_else(|| "center".to_string()),
        locked_by_self,
        deck_role,
        morph_key,
      }))
    }
    "text" => Some(EdgelessSlideElement::SurfaceText(EdgelessSurfaceTextElement {
      id: id.to_string(),
      index,
      bound,
      text: read_text_or_string(map, txn, "text").unwrap_or_default(),
      color: read_color_prop(map, txn, "color").unwrap_or_else(|| "#1f2937".to_string()),
      font_family: map_string(map, txn, "fontFamily").unwrap_or_else(|| "Inter".to_string()),
      font_size: map_f64(map, txn, "fontSize").unwrap_or(16.0),
      font_weight: map_string(map, txn, "fontWeight").unwrap_or_else(|| "400".to_string()),
      font_style: map_string(map, txn, "fontStyle").unwrap_or_else(|| "normal".to_string()),
      text_align: map_string(map, txn, "textAlign").unwrap_or_else(|| "left".to_string()),
      rotate: map_f64(map, txn, "rotate").unwrap_or(0.0),
      has_max_width: map_bool(map, txn, "hasMaxWidth").unwrap_or(false),
      locked_by_self,
      deck_role,
      morph_key,
    })),
    "connector" => Some(EdgelessSlideElement::Connector(EdgelessConnectorElement {
      id: id.to_string(),
      index,
      bound,
      mode: map_f64(map, txn, "mode").map(|v| v as u8).unwrap_or(0),
      stroke: read_color_prop(map, txn, "stroke").unwrap_or_else(|| "#1f2937".to_string()),
      stroke_width: map_f64(map, txn, "strokeWidth").unwrap_or(2.0),
      stroke_style: map_string(map, txn, "strokeStyle").unwrap_or_else(|| "solid".to_string()),
      rough: map_bool(map, txn, "rough").unwrap_or(false),
      front_endpoint_style: map_string(map, txn, "frontEndpointStyle").unwrap_or_else(|| "None".to_string()),
      rear_endpoint_style: map_string(map, txn, "rearEndpointStyle").unwrap_or_else(|| "Arrow".to_string()),
      source: read_connector_endpoint(map, txn, "source"),
      target: read_connector_endpoint(map, txn, "target"),
      locked_by_self,
      deck_role,
      morph_key,
    })),
    "group" => {
      let mut child_ids = Vec::new();
      if let Some(val) = map.get(txn, "children") {
        match val {
          Out::YMap(cmap) => {
            for (k, v) in cmap.iter(txn) {
              if matches!(v, Out::Any(Any::Bool(true))) {
                child_ids.push(k.to_string());
              }
            }
          }
          Out::Any(Any::Map(cmap)) => {
            for (k, v) in cmap.iter() {
              if matches!(v, Any::Bool(true)) {
                child_ids.push(k.clone());
              }
            }
          }
          _ => {}
        }
      }
      child_ids.sort();
      Some(EdgelessSlideElement::Group(EdgelessGroupElement {
        id: id.to_string(),
        index,
        bound,
        title: read_text_or_string(map, txn, "title").unwrap_or_default(),
        child_ids,
        locked_by_self,
        deck_role,
        morph_key,
      }))
    }
    _ => None,
  }
}

fn read_child_rich_blocks(
  parent: &yrs::MapRef,
  blocks: &yrs::MapRef,
  txn: &impl ReadTxn,
  depth: usize,
  visited: &mut HashSet<String>,
  budget: &mut usize,
  table_cell_budget: &mut usize,
) -> Vec<EdgelessRichBlock> {
  if depth > 16 || *budget == 0 {
    return Vec::new();
  }
  let Some(Out::YArray(children)) = parent.get(txn, "sys:children") else {
    return Vec::new();
  };
  let mut out = Vec::new();
  for child_val in children.iter(txn) {
    if *budget == 0 {
      break;
    }
    let Out::Any(Any::String(cid)) = child_val else {
      continue;
    };
    if !visited.insert(cid.to_string()) {
      continue;
    }
    let Some(Out::YMap(child)) = blocks.get(txn, cid.as_ref()) else {
      continue;
    };
    *budget = budget.saturating_sub(1);
    let flavour = resolve_flavour(&map_string(&child, txn, "sys:flavour").unwrap_or_default()).to_string();
    match flavour.as_str() {
      "myoxus:paragraph" => {
        let kind = map_string(&child, txn, "prop:type").unwrap_or_else(|| "text".to_string());
        let text_align = map_string(&child, txn, "prop:textAlign");
        let segments = read_rich_text_segments(&child, txn, "prop:text");
        out.push(EdgelessRichBlock::Paragraph {
          kind,
          segments,
          text_align,
        });
      }
      "myoxus:list" => {
        let kind = map_string(&child, txn, "prop:type").unwrap_or_else(|| "bulleted".to_string());
        let checked = map_bool(&child, txn, "prop:checked").unwrap_or(false);
        let order = map_f64(&child, txn, "prop:order").map(|v| v as u32);
        let bullet_style = map_string(&child, txn, "prop:bulletStyle").filter(|s| !s.is_empty());
        let segments = read_rich_text_segments(&child, txn, "prop:text");
        let nested = read_child_rich_blocks(&child, blocks, txn, depth + 1, visited, budget, table_cell_budget);
        out.push(EdgelessRichBlock::List {
          kind,
          segments,
          checked,
          order,
          bullet_style,
          children: nested,
        });
      }
      "myoxus:table" => {
        if let Some(table) = read_table_block(&child, txn, table_cell_budget) {
          out.push(EdgelessRichBlock::Table(table));
        }
      }
      _ => {}
    }
  }
  out
}

fn read_table_block(
  block: &yrs::MapRef,
  txn: &impl ReadTxn,
  table_cell_budget: &mut usize,
) -> Option<EdgelessTableSpec> {
  if *table_cell_budget == 0 {
    return None;
  }
  let mut rows_meta: HashMap<String, (String, Option<String>)> = HashMap::new();
  let mut cols_meta: HashMap<String, (String, Option<f64>, Option<String>)> = HashMap::new();
  let mut cells_meta: HashMap<(String, String), EdgelessTableCellSpec> = HashMap::new();

  for (key, value) in block.iter(txn) {
    let Some(prop) = key.strip_prefix("prop:") else {
      continue;
    };
    if let Some(rest) = prop.strip_prefix("rows.")
      && let Some((rid, field)) = rest.split_once('.')
    {
      let entry = rows_meta.entry(rid.to_string()).or_default();
      match field {
        "order" => {
          if let Out::Any(Any::String(s)) = value {
            entry.0 = s.to_string();
          }
        }
        "backgroundColor" => {
          if let Out::Any(Any::String(s)) = value {
            entry.1 = Some(s.to_string());
          }
        }
        _ => {}
      }
    } else if let Some(rest) = prop.strip_prefix("columns.")
      && let Some((cid, field)) = rest.split_once('.')
    {
      let entry = cols_meta.entry(cid.to_string()).or_default();
      match field {
        "order" => {
          if let Out::Any(Any::String(s)) = value {
            entry.0 = s.to_string();
          }
        }
        "width" => {
          if let Out::Any(Any::Number(n)) = value
            && let Some(f) = n.as_f64()
          {
            entry.1 = Some(f);
          }
        }
        "textAlign" => {
          if let Out::Any(Any::String(s)) = value {
            entry.2 = Some(s.to_string());
          }
        }
        _ => {}
      }
    } else if let Some(rest) = prop.strip_prefix("cells.")
      && let Some((coord, field)) = rest.split_once('.')
      && let Some((rid, cid)) = coord.split_once(':')
    {
      let entry = cells_meta.entry((rid.to_string(), cid.to_string())).or_default();
      match field {
        "text" => {
          if let Out::YText(text) = value {
            entry.segments = extract_ytext_segments(&text, txn);
          }
        }
        "backgroundColor" => {
          if let Out::Any(Any::String(s)) = value {
            entry.background_color = Some(s.to_string());
          }
        }
        "colspan" => {
          if let Out::Any(Any::Number(n)) = value
            && let Some(f) = n.as_f64()
          {
            entry.colspan = Some(f as u32);
          }
        }
        "rowspan" => {
          if let Out::Any(Any::Number(n)) = value
            && let Some(f) = n.as_f64()
          {
            entry.rowspan = Some(f as u32);
          }
        }
        _ => {}
      }
    }
  }

  let mut ordered_rows: Vec<(String, String, Option<String>)> =
    rows_meta.into_iter().map(|(id, (ord, bg))| (id, ord, bg)).collect();
  ordered_rows.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));

  let mut ordered_cols: Vec<(String, String, Option<f64>, Option<String>)> = cols_meta
    .into_iter()
    .map(|(id, (ord, width, align))| (id, ord, width, align))
    .collect();
  ordered_cols.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));

  if ordered_rows.is_empty() || ordered_cols.is_empty() {
    return None;
  }

  ordered_cols.truncate(MAX_TABLE_COLS);
  let cols_len = ordered_cols.len().max(1);
  let max_rows = MAX_TABLE_ROWS
    .min(MAX_TABLE_CELLS / cols_len)
    .min(*table_cell_budget / cols_len);
  if max_rows == 0 {
    return None;
  }
  ordered_rows.truncate(max_rows);
  *table_cell_budget = table_cell_budget.saturating_sub(ordered_rows.len().saturating_mul(cols_len));

  let mut rows = Vec::with_capacity(ordered_rows.len());
  let mut row_backgrounds = Vec::with_capacity(ordered_rows.len());
  for (rid, _, rbg) in &ordered_rows {
    row_backgrounds.push(rbg.clone());
    let mut row_cells = Vec::with_capacity(ordered_cols.len());
    for (cid, _, _, _) in &ordered_cols {
      row_cells.push(cells_meta.remove(&(rid.clone(), cid.clone())).unwrap_or_default());
    }
    rows.push(row_cells);
  }

  Some(EdgelessTableSpec {
    rows,
    row_backgrounds,
    column_widths: ordered_cols.iter().map(|c| c.2).collect(),
    column_alignments: ordered_cols.iter().map(|c| c.3.clone()).collect(),
    header_rows: map_f64(block, txn, "prop:headerRows").map(|v| v as u32),
    header_column: map_bool(block, txn, "prop:headerColumn"),
    striped: map_bool(block, txn, "prop:striped"),
    appearance: map_string(block, txn, "prop:appearance"),
    density: map_string(block, txn, "prop:density"),
  })
}

fn read_rich_text_segments(map: &yrs::MapRef, txn: &impl ReadTxn, key: &str) -> Vec<YjsTextSegment> {
  match map.get(txn, key) {
    Some(Out::YText(text)) => extract_ytext_segments(&text, txn),
    Some(Out::Any(Any::String(s))) if !s.is_empty() => vec![YjsTextSegment::plain(s.to_string())],
    _ => Vec::new(),
  }
}

fn extract_ytext_segments(text: &yrs::TextRef, txn: &impl ReadTxn) -> Vec<YjsTextSegment> {
  let mut segments = Vec::new();
  for diff in text.diff(txn, YChange::identity) {
    let Out::Any(Any::String(chunk)) = diff.insert else {
      continue;
    };
    let mut seg = YjsTextSegment::plain(chunk.to_string());
    if let Some(attrs) = diff.attributes {
      seg.bold = matches!(attrs.get("bold"), Some(Any::Bool(true)));
      seg.italic = matches!(attrs.get("italic"), Some(Any::Bool(true)));
      seg.underline = matches!(attrs.get("underline"), Some(Any::Bool(true)));
      seg.strike = matches!(attrs.get("strike"), Some(Any::Bool(true)));
      seg.code = matches!(attrs.get("code"), Some(Any::Bool(true)));
      if let Some(Any::String(c)) = attrs.get("color") {
        seg.color = Some(c.to_string());
      }
      if let Some(Any::String(bg)) = attrs.get("background") {
        seg.background = Some(bg.to_string());
      }
      if let Some(Any::String(link)) = attrs.get("link") {
        seg.link = Some(link.to_string());
      }
      if let Some(Any::String(ff)) = attrs.get("fontFamily") {
        let trimmed = ff.trim();
        if !trimmed.is_empty() {
          seg.font_family = Some(trimmed.to_string());
        }
      }
      match attrs.get("fontSize") {
        Some(Any::Number(n)) => {
          if let Some(v) = n.as_f64().filter(|v| v.is_finite() && *v >= 6.0 && *v <= 200.0) {
            seg.font_size = Some(v.round() as u16);
          }
        }
        Some(Any::BigInt(n)) if (6..=200).contains(n) => {
          seg.font_size = Some(*n as u16);
        }
        _ => {}
      }
    }
    segments.push(seg);
  }
  segments
}

pub(crate) fn read_text_or_string(map: &yrs::MapRef, txn: &impl ReadTxn, key: &str) -> Option<String> {
  match map.get(txn, key) {
    Some(Out::YText(text)) => Some(text.get_string(txn)),
    Some(Out::Any(Any::String(s))) => Some(s.to_string()),
    _ => None,
  }
}

pub(crate) fn read_color_prop(map: &yrs::MapRef, txn: &impl ReadTxn, key: &str) -> Option<String> {
  match map.get(txn, key) {
    Some(Out::Any(Any::String(s))) => Some(s.to_string()),
    Some(Out::Any(Any::Map(m))) => m
      .get("light")
      .or_else(|| m.get("normal"))
      .or_else(|| m.get("dark"))
      .and_then(|v| match v {
        Any::String(s) => Some(s.to_string()),
        _ => None,
      }),
    Some(Out::YMap(m)) => map_string(&m, txn, "light")
      .or_else(|| map_string(&m, txn, "normal"))
      .or_else(|| map_string(&m, txn, "dark")),
    _ => None,
  }
}

fn read_contour(map: &yrs::MapRef, txn: &impl ReadTxn, key: &str) -> Option<Vec<[f64; 2]>> {
  let val = map.get(txn, key)?;
  let json = out_to_json(val, txn, 0)?;
  let arr = json.as_array()?;
  let pts: Vec<[f64; 2]> = arr
    .iter()
    .filter_map(|item| {
      let pair = item.as_array()?;
      let x = pair.first()?.as_f64()?;
      let y = pair.get(1)?.as_f64()?;
      (x.is_finite() && y.is_finite()).then_some([x, y])
    })
    .collect();
  (pts.len() >= 3).then_some(pts)
}

fn read_connector_endpoint(map: &yrs::MapRef, txn: &impl ReadTxn, key: &str) -> EdgelessConnectorEndpoint {
  let Some(val) = map.get(txn, key) else {
    return EdgelessConnectorEndpoint::default();
  };
  let Some(json) = out_to_json(val, txn, 0) else {
    return EdgelessConnectorEndpoint::default();
  };
  let id = json.get("id").and_then(|v| v.as_str()).map(ToString::to_string);
  let position = json.get("position").and_then(|v| v.as_array()).and_then(|arr| {
    let x = arr.first()?.as_f64()?;
    let y = arr.get(1)?.as_f64()?;
    (x.is_finite() && y.is_finite()).then_some([x, y])
  });
  EdgelessConnectorEndpoint { id, position }
}

pub(crate) fn map_string(map: &yrs::MapRef, txn: &impl ReadTxn, key: &str) -> Option<String> {
  match map.get(txn, key) {
    Some(Out::Any(Any::String(s))) => Some(s.to_string()),
    _ => None,
  }
}

pub(crate) fn map_bool(map: &yrs::MapRef, txn: &impl ReadTxn, key: &str) -> Option<bool> {
  match map.get(txn, key) {
    Some(Out::Any(Any::Bool(b))) => Some(b),
    _ => None,
  }
}

pub(crate) fn map_f64(map: &yrs::MapRef, txn: &impl ReadTxn, key: &str) -> Option<f64> {
  match map.get(txn, key) {
    Some(Out::Any(Any::Number(n))) => n.as_f64().filter(|v| v.is_finite()),
    Some(Out::Any(Any::BigInt(n))) => Some(n as f64),
    _ => None,
  }
}

pub(crate) fn out_to_json(val: Out, txn: &impl ReadTxn, depth: usize) -> Option<serde_json::Value> {
  if depth > 32 {
    return None;
  }
  match val {
    Out::Any(any) => any_to_json(&any, depth),
    Out::YMap(map) => {
      let mut obj = serde_json::Map::new();
      for (k, v) in map.iter(txn) {
        if let Some(jv) = out_to_json(v, txn, depth + 1) {
          obj.insert(k.to_string(), jv);
        }
      }
      Some(serde_json::Value::Object(obj))
    }
    Out::YArray(arr) => {
      let mut items = Vec::new();
      for v in arr.iter(txn) {
        if let Some(jv) = out_to_json(v, txn, depth + 1) {
          items.push(jv);
        }
      }
      Some(serde_json::Value::Array(items))
    }
    Out::YText(text) => Some(serde_json::Value::String(text.get_string(txn))),
    _ => None,
  }
}

fn any_to_json(any: &Any, depth: usize) -> Option<serde_json::Value> {
  if depth > 32 {
    return None;
  }
  match any {
    Any::Null | Any::Undefined => Some(serde_json::Value::Null),
    Any::Bool(b) => Some(serde_json::Value::Bool(*b)),
    Any::Number(n) => n.as_f64().and_then(|f| {
      if f.is_finite() && f.fract() == 0.0 && f >= (i64::MIN as f64) && f <= (i64::MAX as f64) {
        Some(serde_json::Value::Number((f as i64).into()))
      } else {
        serde_json::Number::from_f64(f).map(serde_json::Value::Number)
      }
    }),
    Any::BigInt(n) => Some(serde_json::Value::Number((*n).into())),
    Any::String(s) => Some(serde_json::Value::String(s.to_string())),
    Any::Array(arr) => {
      let items: Vec<_> = arr.iter().filter_map(|v| any_to_json(v, depth + 1)).collect();
      Some(serde_json::Value::Array(items))
    }
    Any::Map(map) => {
      let mut obj = serde_json::Map::new();
      for (k, v) in map.iter() {
        if let Some(jv) = any_to_json(v, depth + 1) {
          obj.insert(k.clone(), jv);
        }
      }
      Some(serde_json::Value::Object(obj))
    }
    Any::Buffer(_) => None,
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::{PortableSnapshotBlock, document_to_snapshot, snapshot_blocks_to_yjs};

  #[test]
  fn builder_to_reader_and_portable_snapshot_roundtrip_preserves_all_slide_elements() {
    let mut builder = EdgelessDocumentBuilder::new("Q3 Board Deck");
    builder.set_presentation_deck_meta(&PresentationDeckMeta {
      template_id: Some("myoxus-clean-16x9".to_string()),
      template_version: Some("1.0.0".to_string()),
      aspect_ratio: Some("16:9".to_string()),
      slide_size: Some(PresentationDeckSlideSize {
        width: 960.0,
        height: 540.0,
      }),
      theme: Some(PresentationDeckTheme {
        primary_color: Some("#1d4ed8".to_string()),
        accent_color: Some("#0ea5e9".to_string()),
        background_color: Some("#ffffff".to_string()),
        text_color: Some("#111827".to_string()),
        heading_font: Some("Inter".to_string()),
        body_font: Some("Inter".to_string()),
      }),
      default_transition: Some(SlideTransition {
        transition_type: SlideTransitionType::Fade,
        duration_ms: 350,
        direction: None,
      }),
    });

    let slide1 = builder.add_frame(EdgelessFrameSpec {
      title: "Cover".to_string(),
      bound: EdgelessBound::new(0.0, 0.0, 960.0, 540.0),
      background: "#f8fafc".to_string(),
      notes: Some("Welcome everyone to Q3 review".to_string()),
      hidden: false,
      slide_layout: Some("title".to_string()),
      transition: Some(SlideTransition {
        transition_type: SlideTransitionType::Push,
        duration_ms: 450,
        direction: Some(SlideTransitionDirection::Left),
      }),
      ..Default::default()
    });

    let text_id = builder.add_edgeless_text(
      Some(&slide1),
      EdgelessTextSpec {
        bound: EdgelessBound::new(60.0, 80.0, 480.0, 220.0),
        blocks: vec![
          EdgelessRichBlock::Paragraph {
            kind: "h1".to_string(),
            segments: vec![YjsTextSegment {
              text: "Q3 Highlights".to_string(),
              bold: true,
              ..Default::default()
            }],
            text_align: Some("left".to_string()),
          },
          EdgelessRichBlock::List {
            kind: "bulleted".to_string(),
            segments: vec![YjsTextSegment::plain("Revenue +42%")],
            checked: false,
            order: None,
            bullet_style: Some("disc".to_string()),
            children: vec![],
          },
          EdgelessRichBlock::Table(EdgelessTableSpec {
            rows: vec![
              vec![
                EdgelessTableCellSpec {
                  segments: vec![YjsTextSegment::plain("Region")],
                  background_color: Some("#e2e8f0".to_string()),
                  colspan: None,
                  rowspan: None,
                },
                EdgelessTableCellSpec {
                  segments: vec![YjsTextSegment::plain("ARR")],
                  background_color: Some("#e2e8f0".to_string()),
                  colspan: None,
                  rowspan: None,
                },
              ],
              vec![
                EdgelessTableCellSpec {
                  segments: vec![YjsTextSegment::plain("EMEA")],
                  colspan: Some(2),
                  ..Default::default()
                },
                EdgelessTableCellSpec::default(),
              ],
            ],
            header_rows: Some(1),
            ..Default::default()
          }),
        ],
        morph_key: Some("hero-text".to_string()),
        ..Default::default()
      },
    );

    let shape_id = builder.add_shape(
      Some(&slide1),
      EdgelessShapeSpec {
        bound: EdgelessBound::new(600.0, 120.0, 220.0, 140.0),
        opacity: 0.65,
        contour: vec![[0.0, 0.0], [0.85, 0.0], [1.0, 0.5], [0.85, 1.0], [0.0, 1.0]],
        text: Some("Growth".to_string()),
        deck_role: Some(DeckRole::MasterChrome),
        morph_key: Some("chevron-1".to_string()),
        locked_by_self: true,
        ..Default::default()
      },
    );

    let image_id = builder.add_image(
      Some(&slide1),
      EdgelessImageSpec {
        bound: EdgelessBound::new(600.0, 300.0, 200.0, 120.0),
        source_id: "blob-chart-webp".to_string(),
        caption: "Chart fallback".to_string(),
        width: 400.0,
        height: 240.0,
        size: 12345,
        ..Default::default()
      },
    );

    let stext_id = builder.add_surface_text(
      Some(&slide1),
      EdgelessSurfaceTextSpec {
        bound: EdgelessBound::new(880.0, 500.0, 50.0, 24.0),
        text: "1".to_string(),
        deck_role: Some(DeckRole::SlideNumber),
        ..Default::default()
      },
    );

    let conn_id = builder.add_connector(
      Some(&slide1),
      EdgelessConnectorSpec {
        bound: EdgelessBound::new(540.0, 180.0, 60.0, 10.0),
        source: EdgelessConnectorEndpoint {
          id: Some(text_id.clone()),
          position: Some([1.0, 0.5]),
        },
        target: EdgelessConnectorEndpoint {
          id: Some(shape_id.clone()),
          position: Some([0.0, 0.5]),
        },
        ..Default::default()
      },
    );

    let _group_id = builder.add_group(
      Some(&slide1),
      EdgelessGroupSpec {
        title: "Badge Group".to_string(),
        child_ids: vec![shape_id.clone(), image_id.clone()],
        ..Default::default()
      },
    );

    let _slide2 = builder.add_frame(EdgelessFrameSpec {
      title: "Backup".to_string(),
      bound: EdgelessBound::new(1040.0, 0.0, 960.0, 540.0),
      hidden: true,
      ..Default::default()
    });

    let encoded = builder.encode_update_v1();
    let deck = read_edgeless_deck(&encoded).expect("deck should decode cleanly");

    assert_eq!(deck.page_title, "Q3 Board Deck");
    assert_eq!(
      deck
        .presentation_deck_meta
        .as_ref()
        .and_then(|m| m.template_id.as_deref()),
      Some("myoxus-clean-16x9")
    );
    assert_eq!(deck.frames.len(), 2);
    assert_eq!(deck.frames[0].title, "Cover");
    assert_eq!(deck.frames[0].notes.as_deref(), Some("Welcome everyone to Q3 review"));
    assert!(!deck.frames[0].hidden);
    assert_eq!(deck.frames[0].slide_layout.as_deref(), Some("title"));
    assert_eq!(
      deck.frames[0].transition,
      Some(SlideTransition {
        transition_type: SlideTransitionType::Push,
        duration_ms: 450,
        direction: Some(SlideTransitionDirection::Left),
      })
    );
    assert!(deck.frames[1].hidden);
    assert!(deck.unframed_elements.is_empty());

    // Verify rich edgeless-text with nested table, shape opacity/contour/deckRole/morphKey, image, connector, surface text.
    let ids: HashSet<&str> = deck.frames[0].elements.iter().map(EdgelessSlideElement::id).collect();
    assert!(ids.contains(text_id.as_str()));
    assert!(ids.contains(shape_id.as_str()));
    assert!(ids.contains(image_id.as_str()));
    assert!(ids.contains(stext_id.as_str()));
    assert!(ids.contains(conn_id.as_str()));

    let text_el = deck.frames[0]
      .elements
      .iter()
      .find_map(|el| match el {
        EdgelessSlideElement::EdgelessText(t) if t.id == text_id => Some(t),
        _ => None,
      })
      .expect("edgeless-text present");
    assert_eq!(text_el.morph_key.as_deref(), Some("hero-text"));
    assert_eq!(text_el.blocks.len(), 3);
    assert!(matches!(
      &text_el.blocks[2],
      EdgelessRichBlock::Table(t) if t.header_rows == Some(1) && t.rows[1][0].colspan == Some(2)
    ));

    let shape_el = deck.frames[0]
      .elements
      .iter()
      .find_map(|el| match el {
        EdgelessSlideElement::Shape(s) if s.id == shape_id => Some(s),
        _ => None,
      })
      .expect("shape present");
    assert!((shape_el.opacity - 0.65).abs() < 1e-6);
    assert_eq!(shape_el.contour.len(), 5);
    assert_eq!(shape_el.deck_role, Some(DeckRole::MasterChrome));
    assert_eq!(shape_el.morph_key.as_deref(), Some("chevron-1"));

    // Verify lossless roundtrip through portable/native snapshot (Phase 3 template bundles).
    let snap = document_to_snapshot(&encoded, "doc-deck-1", "Q3 Board Deck").expect("native snapshot");
    let blocks_val: Vec<PortableSnapshotBlock> =
      serde_json::from_value(snap["blocks"].clone()).expect("deserialize portable blocks");
    let rebuilt_bytes = snapshot_blocks_to_yjs(&blocks_val).expect("rebuilt Yjs from portable snapshot");
    let rebuilt_deck = read_edgeless_deck(&rebuilt_bytes).expect("re-read rebuilt deck");
    assert_eq!(rebuilt_deck.frames.len(), 2);
    assert_eq!(
      rebuilt_deck.frames[0].notes.as_deref(),
      Some("Welcome everyone to Q3 review")
    );
    assert_eq!(rebuilt_deck.frames[0].transition, deck.frames[0].transition);
    assert!(rebuilt_deck.frames[1].hidden);
    assert_eq!(rebuilt_deck.presentation_deck_meta, deck.presentation_deck_meta);
  }

  #[test]
  fn spatial_fallback_and_frame_order_match_virgultum_resolve_frame_contents() {
    let mut builder = EdgelessDocumentBuilder::new("Spatial Parity");
    let outer = builder.add_frame(EdgelessFrameSpec {
      id: Some("frame-outer".to_string()),
      title: "Outer".to_string(),
      bound: EdgelessBound::new(0.0, 0.0, 960.0, 540.0),
      ..Default::default()
    });
    let inner = builder.add_frame(EdgelessFrameSpec {
      id: Some("frame-inner".to_string()),
      title: "Inner".to_string(),
      bound: EdgelessBound::new(100.0, 100.0, 300.0, 200.0),
      ..Default::default()
    });

    // Unowned shapes (frame_id = None) resolved purely via spatial fallback.
    let inside_inner = builder.add_shape(
      None,
      EdgelessShapeSpec {
        id: Some("shp-inner".to_string()),
        bound: EdgelessBound::new(150.0, 150.0, 80.0, 60.0),
        ..Default::default()
      },
    );
    // Straddles outer's right edge with >= 50% overlap (60% inside [0..960]).
    let overlap_outer = builder.add_shape(
      None,
      EdgelessShapeSpec {
        id: Some("shp-overlap".to_string()),
        bound: EdgelessBound::new(900.0, 50.0, 100.0, 100.0),
        ..Default::default()
      },
    );
    // Completely outside both frames.
    let outside = builder.add_shape(
      None,
      EdgelessShapeSpec {
        id: Some("shp-outside".to_string()),
        bound: EdgelessBound::new(1400.0, 50.0, 100.0, 100.0),
        ..Default::default()
      },
    );

    let bytes = builder.encode_update_v1();
    let deck = read_edgeless_deck(&bytes).expect("decode spatial deck");
    assert_eq!(deck.frames[0].id, outer);
    assert_eq!(deck.frames[1].id, inner);

    let outer_ids: Vec<&str> = deck.frames[0].elements.iter().map(EdgelessSlideElement::id).collect();
    let inner_ids: Vec<&str> = deck.frames[1].elements.iter().map(EdgelessSlideElement::id).collect();
    let unframed_ids: Vec<&str> = deck.unframed_elements.iter().map(EdgelessSlideElement::id).collect();

    // Innermost frame wins exclusive ownership over enclosing outer frame.
    assert_eq!(inner_ids, vec![inside_inner.as_str()]);
    assert_eq!(outer_ids, vec![overlap_outer.as_str()]);
    assert_eq!(unframed_ids, vec![outside.as_str()]);
  }

  #[test]
  fn read_edgeless_deck_bounds_shared_dag_tables_and_duplicate_frame_claims() {
    let doc = Doc::with_client_id(1);
    let blocks = doc.get_or_insert_map("blocks");
    {
      let mut txn = doc.transact_mut();
      let page = create_block(&blocks, &mut txn, "page-1", "myoxus:page", 2);
      let pc = page.insert(&mut txn, "sys:children", yrs::ArrayPrelim::default());
      pc.push_back(&mut txn, "surf-1");

      let surf = create_block(&blocks, &mut txn, "surf-1", "myoxus:surface", 6);
      let _ = surf.insert(&mut txn, "sys:children", yrs::ArrayPrelim::default());

      // One shared sparse table block referenced by 3 edgeless-text blocks.
      let tbl = create_block(&blocks, &mut txn, "tbl-shared", "myoxus:table", 1);
      let _ = tbl.insert(&mut txn, "sys:children", yrs::ArrayPrelim::default());
      for r in 0..4 {
        tbl.insert(&mut txn, format!("prop:rows.r{r}.order"), format!("a{r}").as_str());
      }
      for c in 0..3 {
        tbl.insert(&mut txn, format!("prop:columns.c{c}.order"), format!("a{c}").as_str());
      }

      for idx in 0..3 {
        let etxt_id = format!("etxt-{idx}");
        let etxt = create_block(&blocks, &mut txn, &etxt_id, "myoxus:edgeless-text", 1);
        let ch = etxt.insert(&mut txn, "sys:children", yrs::ArrayPrelim::default());
        ch.push_back(&mut txn, "tbl-shared");
        etxt.insert(&mut txn, "prop:xywh", "[10,10,100,100]");
        etxt.insert(&mut txn, "prop:index", format!("a{idx}").as_str());
      }

      // Two frames both listing the same `etxt-0` in `prop:childElementIds`.
      for (f_idx, fid) in ["frm-1", "frm-2"].iter().enumerate() {
        let frame = create_block(&blocks, &mut txn, fid, "myoxus:frame", 1);
        let _ = frame.insert(&mut txn, "sys:children", yrs::ArrayPrelim::default());
        frame.insert(&mut txn, "prop:xywh", format!("[{},0,960,540]", f_idx * 1200).as_str());
        frame.insert(&mut txn, "prop:index", format!("a{f_idx}").as_str());
        frame.insert(&mut txn, "prop:presentationIndex", format!("a{f_idx}").as_str());
        let cids = frame.insert(&mut txn, "prop:childElementIds", yrs::MapPrelim::default());
        cids.insert(&mut txn, "etxt-0", true);
        cids.insert(&mut txn, "etxt-1", true);
        cids.insert(&mut txn, "etxt-2", true);
      }
    }

    let update = doc.transact().encode_state_as_update_v1(&StateVector::default());
    let deck = read_edgeless_deck(&update).expect("decode hardened deck");
    assert_eq!(deck.frames.len(), 2);
    // Single-frame ownership: frm-1 owns etxt-0..2; frm-2 does not duplicate them.
    assert_eq!(deck.frames[0].elements.len(), 3);
    assert_eq!(deck.frames[1].elements.len(), 0);

    // Deck-wide rich_visited deduplication: the shared table is materialized at most once.
    let table_count: usize = deck.frames[0]
      .elements
      .iter()
      .filter_map(|el| match el {
        EdgelessSlideElement::EdgelessText(t) => Some(
          t.blocks
            .iter()
            .filter(|b| matches!(b, EdgelessRichBlock::Table(_)))
            .count(),
        ),
        _ => None,
      })
      .sum();
    assert_eq!(
      table_count, 1,
      "DAG-shared table must be read at most once across the deck"
    );
  }

  #[test]
  fn slide_code_latex_mermaid_bpmn_blocks_roundtrip_through_reader_and_portable_snapshot() {
    let mut builder = EdgelessDocumentBuilder::new_deterministic("Technical Architecture");
    let slide1 = builder.add_frame(EdgelessFrameSpec {
      title: "Diagrams & Code".into(),
      bound: EdgelessBound::new(0.0, 0.0, 960.0, 540.0),
      ..Default::default()
    });
    let code_id = builder.add_code(
      Some(&slide1),
      EdgelessCodeSpec {
        bound: EdgelessBound::new(40.0, 60.0, 400.0, 180.0),
        code: "fn main() { println!(\"ok\"); }".into(),
        language: Some("rust".into()),
        wrap: true,
        caption: "Entrypoint".into(),
        line_number: Some(true),
        ..Default::default()
      },
    );
    let latex_id = builder.add_latex(
      Some(&slide1),
      EdgelessLatexSpec {
        bound: EdgelessBound::new(40.0, 260.0, 400.0, 80.0),
        latex: "E = mc^2".into(),
        scale: 1.25,
        ..Default::default()
      },
    );
    let mermaid_id = builder.add_mermaid(
      Some(&slide1),
      EdgelessMermaidSpec {
        bound: EdgelessBound::new(480.0, 60.0, 440.0, 210.0),
        source: "flowchart LR\n  A[Client] --> B[Server]".into(),
        title: "Request Flow".into(),
        caption: "Sync path".into(),
        diagram_type: Some("flowchart".into()),
        ..Default::default()
      },
    );
    let bpmn_id = builder.add_bpmn(
      Some(&slide1),
      EdgelessBpmnSpec {
        bound: EdgelessBound::new(480.0, 290.0, 440.0, 210.0),
        title: "Approval Process".into(),
        caption: "Governance".into(),
        xml: "<bpmn:definitions id=\"d1\"/>".into(),
        ..Default::default()
      },
    );

    let encoded = builder.encode_update_v1();
    let deck = read_edgeless_deck(&encoded).expect("decode slide rich blocks");
    assert_eq!(deck.frames.len(), 1);
    assert!(deck.unframed_elements.is_empty());
    assert_eq!(deck.frames[0].elements.len(), 4);

    assert!(deck.frames[0].elements.iter().any(|el| matches!(
      el,
      EdgelessSlideElement::Code(c)
        if c.id == code_id && c.language.as_deref() == Some("rust") && c.code.contains("println!") && c.wrap
    )));
    assert!(deck.frames[0].elements.iter().any(|el| matches!(
      el,
      EdgelessSlideElement::Latex(l) if l.id == latex_id && l.latex == "E = mc^2" && (l.scale - 1.25).abs() < 1e-6
    )));
    assert!(deck.frames[0].elements.iter().any(|el| matches!(
      el,
      EdgelessSlideElement::Mermaid(m)
        if m.id == mermaid_id && m.source.contains("flowchart LR") && m.title == "Request Flow"
    )));
    assert!(deck.frames[0].elements.iter().any(|el| matches!(
      el,
      EdgelessSlideElement::Bpmn(b)
        if b.id == bpmn_id && b.title == "Approval Process" && b.xml == "<bpmn:definitions id=\"d1\"/>"
    )));

    // Verify lossless roundtrip through native/portable snapshot.
    let snap = document_to_snapshot(&encoded, "doc-tech-1", "Technical Architecture").expect("snapshot");
    let blocks_val: Vec<PortableSnapshotBlock> =
      serde_json::from_value(snap["blocks"].clone()).expect("portable blocks");
    let rebuilt = snapshot_blocks_to_yjs(&blocks_val).expect("rebuild yjs");
    let roundtripped = read_edgeless_deck(&rebuilt).expect("re-read deck");
    assert_eq!(roundtripped.frames[0].elements.len(), 4);
    assert!(roundtripped.frames[0].elements.iter().any(|el| matches!(
      el,
      EdgelessSlideElement::Bpmn(b) if b.xml == "<bpmn:definitions id=\"d1\"/>"
    )));
  }
}
