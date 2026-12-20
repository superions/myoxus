// SPDX-FileCopyrightText: 2026 Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Server-side presentation template inspection, semantic slide materialization, and lossless
//! atomic template switching.
//!
//! Mirrors the canonical client-side materializer invariants
//! (`presentation-template-materializer.ts` and `EdgelessFrameManager.applyPresentationTemplate`)
//! so AI/MCP and server workflows produce byte-compatible, WCAG-checked Edgeless presentations
//! directly from persisted template bundles without duplicating template definitions.

use std::collections::BTreeMap;

use deckcraft_color::Rgba;
use serde::{Deserialize, Serialize};
use tracing::instrument;
use uuid::Uuid;
use yjs::edgeless::{
  DeckRole, EdgelessBound, EdgelessBpmnSpec, EdgelessCodeSpec, EdgelessConnectorEndpoint, EdgelessConnectorSpec,
  EdgelessDeckSnapshot, EdgelessDocumentBuilder, EdgelessFrameSnapshot, EdgelessFrameSpec, EdgelessImageSpec,
  EdgelessLatexSpec, EdgelessMermaidSpec, EdgelessRichBlock, EdgelessShapeSpec, EdgelessSlideElement,
  EdgelessSurfaceTextSpec, EdgelessTableCellSpec, EdgelessTableSpec, EdgelessTextSpec, PresentationDeckMeta,
  PresentationDeckSlideSize, PresentationDeckTheme, SlideTransition, read_edgeless_deck,
};
use yjs::edgeless_mutation::{
  EdgelessSlideElementInput, FRAME_HORIZONTAL_GAP, TemplateFrameLayerUpdate, TemplateSlideLayerSpec,
  format_slide_number_text, normalize_aspect_ratio_strict,
};
use yjs::{DocumentFragmentBlock, DocumentListKind, DocumentTextSegment, YjsTextSegment};

use crate::auth::{AuthError, AuthResult};
use crate::doc::document_fragment_from_markdown;
use crate::pptx::import::rgba_to_hex;
use crate::pptx::retheme::{
  ThemePaletteInput, contrast_ratio, ensure_contrast, manifest_is_theme_adaptive, parse_hex_rgba, pick_contrast_ink,
  project_theme_descriptor, retheme_presentation_bundle,
};
use crate::pptx::theme_projection::resolve_or_retheme_bundle_blocking;
use crate::template_registry::bundle::{
  Manifest, PresentationLayoutDescriptor, PresentationSlideSize, PresentationThemeDescriptor, TemplateBundleZipLimits,
  extract_presentation_layouts_payload_from_bundle,
};
use crate::template_registry::{TemplateRegistryZipLimits, prepare_presentation_layouts_payload};

/// Cloned asset payload extracted from a presentation template bundle and ready for
/// workspace `BlobService` materialization.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaterializedTemplateAsset {
  pub key: String,
  pub sha256: String,
  pub mime: String,
  pub bytes: Vec<u8>,
}

fn font_size_u16(size: f64) -> u16 {
  size.round().clamp(6.0, 400.0) as u16
}

fn make_text_segment(
  text: String,
  bold: bool,
  italic: bool,
  color: Option<String>,
  font_size: Option<u16>,
) -> YjsTextSegment {
  let mut seg = YjsTextSegment::default();
  seg.text = text;
  seg.bold = bold;
  seg.italic = italic;
  seg.color = color;
  seg.font_size = font_size;
  seg
}

/// WCAG AA contrast floor for adapted user text during template switches.
const WCAG_AA_TEXT_CONTRAST: f64 = 4.5;
/// Maximum slides allowed in a single `presentation_create` request.
pub const MAX_MATERIALIZED_SLIDES: usize = 64;
/// Default canvas dimensions when authoring a custom deck without a template.
pub const DEFAULT_SLIDE_WIDTH: f64 = 960.0;
pub const DEFAULT_SLIDE_HEIGHT: f64 = 540.0;

/// Semantic placeholder role supported by presentation layouts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LayoutSlotKind {
  Title,
  Subtitle,
  Body,
  LeftColumn,
  RightColumn,
  Media,
  Table,
}

impl LayoutSlotKind {
  pub const fn as_str(self) -> &'static str {
    match self {
      Self::Title => "title",
      Self::Subtitle => "subtitle",
      Self::Body => "body",
      Self::LeftColumn => "left-column",
      Self::RightColumn => "right-column",
      Self::Media => "media",
      Self::Table => "table",
    }
  }
}

/// Slide-local safe content rectangle guaranteed to stay clear of edge-hugging master chrome
/// and slide-number layers.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LayoutSafeZone {
  pub x: f64,
  pub y: f64,
  pub w: f64,
  pub h: f64,
}

impl LayoutSafeZone {
  pub fn to_bound(self) -> EdgelessBound {
    EdgelessBound::new(self.x, self.y, self.w, self.h)
  }
}

/// Extracted visual style of a template placeholder slot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlotTypography {
  pub color: String,
  pub font_family: String,
  pub font_size: f64,
  pub font_weight: String,
  pub font_style: String,
  pub text_align: String,
}

/// Semantic placeholder slot extracted from a template layout frame.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LayoutPlaceholderSlot {
  pub kind: LayoutSlotKind,
  pub x: f64,
  pub y: f64,
  pub w: f64,
  pub h: f64,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub typography: Option<SlotTypography>,
}

impl LayoutPlaceholderSlot {
  pub fn bound(&self) -> EdgelessBound {
    EdgelessBound::new(self.x, self.y, self.w, self.h)
  }
}

/// Public layout metadata exposed by template discovery and used by semantic slide creation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PresentationLayoutSlotInfo {
  pub id: String,
  pub role: String,
  pub title: String,
  pub safe_zone: LayoutSafeZone,
  pub slots: Vec<LayoutPlaceholderSlot>,
  pub background: String,
}

/// Public catalog descriptor returned by `presentation_template_list`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PresentationTemplateDescriptor {
  pub template_id: Uuid,
  pub slug: String,
  pub revision_id: Uuid,
  pub version: String,
  pub title: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub description: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub category: Option<String>,
  pub tags: Vec<String>,
  pub theme_adaptive: bool,
  pub aspect_ratio: String,
  pub slide_size: PresentationSlideSize,
  pub theme: PresentationThemeDescriptor,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub default_transition: Option<SlideTransition>,
  pub layouts: Vec<PresentationLayoutSlotInfo>,
}

/// Verified image slot for `media-text` or content slides.
#[derive(Debug, Clone, PartialEq)]
pub struct SlideMediaSlot {
  pub blob_key: String,
  pub caption: Option<String>,
  pub width: Option<u32>,
  pub height: Option<u32>,
}

/// Simple structured table slot for `table` or content slides.
#[derive(Debug, Clone, PartialEq)]
pub struct SlideTableSlot {
  pub columns: Vec<String>,
  pub rows: Vec<Vec<String>>,
  pub header_row: bool,
  pub striped: bool,
}

/// Semantic authoring input for one slide during `presentation_create`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SlideSlotContent {
  /// Target layout `id` or `role` (`"title"`, `"section"`, `"content"`, `"two-column"`,
  /// `"media-text"`, `"table"`, `"blank"`).
  pub layout: Option<String>,
  /// Slide title (also used as frame title if `frame_title` is omitted).
  pub title: Option<String>,
  /// Explicit frame title override shown in the slide navigator.
  pub frame_title: Option<String>,
  pub subtitle: Option<String>,
  pub body_markdown: Option<String>,
  pub body_blocks: Option<Vec<EdgelessRichBlock>>,
  pub left_column_markdown: Option<String>,
  pub left_column_blocks: Option<Vec<EdgelessRichBlock>>,
  pub right_column_markdown: Option<String>,
  pub right_column_blocks: Option<Vec<EdgelessRichBlock>>,
  pub media: Option<SlideMediaSlot>,
  pub table: Option<SlideTableSlot>,
  /// Arbitrary additional slide-local elements (user content, never stamped with `deckRole`).
  pub elements: Vec<EdgelessSlideElementInput>,
  pub notes: Option<String>,
  pub transition: Option<SlideTransition>,
  pub background: Option<String>,
  pub hidden: bool,
  pub morph_key: Option<String>,
}

/// Custom deck parameters when creating a presentation without a template bundle.
#[derive(Debug, Clone, PartialEq)]
pub struct CustomDeckSpec {
  pub title: String,
  pub aspect_ratio: Option<String>,
  pub slide_width: Option<f64>,
  pub slide_height: Option<f64>,
  pub background: Option<String>,
  pub theme: Option<PresentationDeckTheme>,
  pub default_transition: Option<SlideTransition>,
  pub slides: Vec<SlideSlotContent>,
}

/// Decoded template layout ready for slide materialization or atomic template switching.
#[derive(Debug, Clone)]
pub struct LoadedTemplateLayout {
  pub descriptor: PresentationLayoutDescriptor,
  pub frame_bound: EdgelessBound,
  pub background: String,
  pub safe_zone: LayoutSafeZone,
  pub slots: Vec<LayoutPlaceholderSlot>,
  /// Locked master layers (`master-backdrop`, `master-chrome`), expressed in slide-local coordinates.
  pub underlay_layers: Vec<EdgelessSlideElementInput>,
  /// Locked overlay layers (`slide-number`), expressed in slide-local coordinates.
  pub overlay_layers: Vec<EdgelessSlideElementInput>,
}

/// Fully unpacked (and optionally dynamically re-themed) presentation template bundle.
#[derive(Debug, Clone)]
pub struct LoadedPresentationTemplate {
  pub slug: String,
  pub version: String,
  pub manifest: Manifest,
  pub theme_adaptive: bool,
  pub aspect_ratio: String,
  pub slide_size: PresentationSlideSize,
  pub theme: PresentationThemeDescriptor,
  pub default_transition: Option<SlideTransition>,
  pub layouts: Vec<LoadedTemplateLayout>,
  pub assets: Vec<MaterializedTemplateAsset>,
}

/// Output of materializing a fresh presentation deck snapshot.
#[derive(Debug, Clone)]
pub struct MaterializedTemplateDeck {
  pub title: String,
  pub snapshot: Vec<u8>,
  pub assets: Vec<MaterializedTemplateAsset>,
  pub slide_count: usize,
  pub frame_ids: Vec<String>,
  pub deck_meta: PresentationDeckMeta,
}

fn to_registry_zip_limits(limits: TemplateBundleZipLimits) -> TemplateRegistryZipLimits {
  TemplateRegistryZipLimits {
    max_entries: limits.max_entries.max(1) as u64,
    max_entry_uncompressed_size_mb: (limits.max_single_file_size / (1024 * 1024)).max(1),
    max_total_uncompressed_size_mb: (limits.max_total_uncompressed_size / (1024 * 1024)).max(1),
    max_compression_ratio: limits.max_compression_ratio,
    max_path_length: limits.max_path_length.max(64) as u64,
  }
}

/// Loads, optionally re-themes (for `"theme-adaptive"` bundles), and inspects all layouts and
/// placeholder slots from a presentation template bundle ZIP.
#[instrument(skip(bundle_bytes, palette, approved_fonts), fields(slug, byte_len = bundle_bytes.len()))]
pub fn load_presentation_template(
  revision_id: Option<Uuid>,
  slug: &str,
  bundle_bytes: &[u8],
  palette: &ThemePaletteInput,
  approved_fonts: &[Vec<u8>],
  zip_limits: TemplateBundleZipLimits,
) -> AuthResult<LoadedPresentationTemplate> {
  let (raw_manifest, raw_layouts_zip) = extract_presentation_layouts_payload_from_bundle(bundle_bytes, zip_limits)?;
  if raw_manifest.kind.as_deref() != Some("presentation") {
    return Err(AuthError::InvalidInput(
      "MIX_PRESENTATION_TEMPLATE_INVALID_KIND: template bundle is not a presentation template".into(),
    ));
  }

  let is_adaptive = manifest_is_theme_adaptive(&raw_manifest);
  let (effective_manifest, effective_layouts_zip) = if is_adaptive {
    if let Some(rev_id) = revision_id {
      let rethemed =
        resolve_or_retheme_bundle_blocking(rev_id, slug, bundle_bytes, palette, approved_fonts, zip_limits)?;
      (rethemed.manifest.clone(), rethemed.layouts_zip.clone())
    } else {
      let rethemed = retheme_presentation_bundle(bundle_bytes, slug, palette, approved_fonts, zip_limits)?;
      (rethemed.manifest, rethemed.layouts_zip)
    }
  } else {
    (raw_manifest, raw_layouts_zip)
  };

  let pres_manifest = effective_manifest.presentation.as_ref().ok_or_else(|| {
    AuthError::InvalidInput("MIX_PRESENTATION_TEMPLATE_INVALID: missing presentation manifest metadata".into())
  })?;

  let prepared = prepare_presentation_layouts_payload(&effective_layouts_zip, to_registry_zip_limits(zip_limits))?;
  let layouts_deck = read_edgeless_deck(&prepared.update)
    .map_err(|err| AuthError::InvalidInput(format!("MIX_PRESENTATION_TEMPLATE_INVALID: {err}")))?;

  let slide_size = pres_manifest.slide_size.clone();
  let aspect_ratio = normalize_aspect_ratio_strict(
    Some(&pres_manifest.aspect_ratio),
    Some((slide_size.width, slide_size.height)),
  );
  let theme = if is_adaptive {
    project_theme_descriptor(slug, palette)
  } else {
    pres_manifest.theme.clone()
  };

  let mut loaded_layouts = Vec::with_capacity(pres_manifest.layouts.len());
  for (idx, desc) in pres_manifest.layouts.iter().enumerate() {
    let frame = layouts_deck
      .frames
      .iter()
      .find(|f| f.slide_layout.as_deref() == Some(desc.id.as_str()))
      .or_else(|| layouts_deck.frames.get(idx));

    let loaded = match frame {
      Some(frame) => extract_loaded_layout(desc, frame, &theme),
      None => fallback_loaded_layout(desc, &slide_size, &theme),
    };
    loaded_layouts.push(loaded);
  }

  if loaded_layouts.is_empty() {
    let fallback_desc = PresentationLayoutDescriptor {
      id: "content".to_string(),
      role: "content".to_string(),
      title: "Title & Content".to_string(),
      preview_path: "previews/content.webp".to_string(),
    };
    loaded_layouts.push(fallback_loaded_layout(&fallback_desc, &slide_size, &theme));
  }

  let default_transition = pres_manifest.default_transition.clone();
  let assets = prepared
    .assets
    .into_iter()
    .map(|a| MaterializedTemplateAsset {
      key: a.key,
      sha256: a.sha256,
      mime: a.mime,
      bytes: a.bytes,
    })
    .collect();

  Ok(LoadedPresentationTemplate {
    slug: slug.to_string(),
    version: effective_manifest.version.clone(),
    manifest: effective_manifest,
    theme_adaptive: is_adaptive,
    aspect_ratio,
    slide_size,
    theme,
    default_transition,
    layouts: loaded_layouts,
    assets,
  })
}

impl LoadedPresentationTemplate {
  /// Converts loaded layout definitions into public discovery metadata.
  pub fn layout_infos(&self) -> Vec<PresentationLayoutSlotInfo> {
    self
      .layouts
      .iter()
      .map(|layout| PresentationLayoutSlotInfo {
        id: layout.descriptor.id.clone(),
        role: layout.descriptor.role.clone(),
        title: layout.descriptor.title.clone(),
        safe_zone: layout.safe_zone,
        slots: layout.slots.clone(),
        background: layout.background.clone(),
      })
      .collect()
  }

  /// Builds canonical `PresentationDeckMeta` bound to this template.
  pub fn build_deck_meta(&self) -> PresentationDeckMeta {
    PresentationDeckMeta {
      template_id: Some(self.slug.clone()),
      template_version: Some(self.version.clone()),
      aspect_ratio: Some(self.aspect_ratio.clone()),
      slide_size: Some(PresentationDeckSlideSize {
        width: self.slide_size.width,
        height: self.slide_size.height,
      }),
      theme: Some(PresentationDeckTheme {
        primary_color: Some(self.theme.accent.clone()),
        accent_color: Some(self.theme.accent.clone()),
        background_color: Some(self.theme.background.clone()),
        text_color: Some(self.theme.foreground.clone()),
        heading_font: self.theme.heading_font.clone(),
        body_font: Some(self.theme.primary_font.clone()),
      }),
      default_transition: self.default_transition.clone(),
    }
  }

  /// Resolves a layout by explicit `id` or semantic `role`, falling back to sensible slide-position
  /// defaults (`title` for first slide, `content` for subsequent slides, then first available layout).
  pub fn resolve_layout(&self, requested: Option<&str>, slide_index: usize) -> &LoadedTemplateLayout {
    if let Some(raw) = requested.map(str::trim).filter(|s| !s.is_empty()) {
      if let Some(exact) = self.layouts.iter().find(|l| l.descriptor.id.eq_ignore_ascii_case(raw)) {
        return exact;
      }
      if let Some(by_role) = self
        .layouts
        .iter()
        .find(|l| l.descriptor.role.eq_ignore_ascii_case(raw))
      {
        return by_role;
      }
      if let Some(by_title) = self
        .layouts
        .iter()
        .find(|l| l.descriptor.title.eq_ignore_ascii_case(raw))
      {
        return by_title;
      }
    }

    let preferred_role = if slide_index == 0 { "title" } else { "content" };
    self
      .layouts
      .iter()
      .find(|l| l.descriptor.role.eq_ignore_ascii_case(preferred_role))
      .or_else(|| self.layouts.iter().find(|l| l.descriptor.role == "content"))
      .unwrap_or(&self.layouts[0])
  }
}

/// Converts a slide element from world coordinates into a slide-local [`EdgelessSlideElementInput`],
/// optionally scaling from `source_size` to `target_size`.
fn element_to_slide_local_input(
  elem: &EdgelessSlideElement,
  frame_origin: (f64, f64),
  scale_x: f64,
  scale_y: f64,
  force_locked: bool,
  override_role: Option<DeckRole>,
) -> Option<EdgelessSlideElementInput> {
  let map_bound = |b: EdgelessBound| -> EdgelessBound {
    EdgelessBound::new(
      ((b.x - frame_origin.0) * scale_x).round(),
      ((b.y - frame_origin.1) * scale_y).round(),
      (b.w * scale_x).max(1.0).round(),
      (b.h * scale_y).max(1.0).round(),
    )
  };
  let map_endpoint = |ep: &EdgelessConnectorEndpoint| -> EdgelessConnectorEndpoint {
    if ep.id.is_some() {
      ep.clone()
    } else {
      EdgelessConnectorEndpoint {
        id: None,
        position: ep.position.map(|[x, y]| {
          [
            ((x - frame_origin.0) * scale_x).round(),
            ((y - frame_origin.1) * scale_y).round(),
          ]
        }),
      }
    }
  };
  let avg_scale = ((scale_x + scale_y) * 0.5).clamp(0.25, 4.0);

  match elem {
    EdgelessSlideElement::EdgelessText(e) => Some(EdgelessSlideElementInput::EdgelessText(EdgelessTextSpec {
      id: None,
      bound: map_bound(e.bound),
      blocks: e.blocks.clone(),
      color: e.color.clone(),
      font_family: e.font_family.clone(),
      font_style: e.font_style.clone(),
      font_weight: e.font_weight.clone(),
      text_align: e.text_align.clone(),
      has_max_width: e.has_max_width,
      scale: e.scale,
      rotate: e.rotate,
      locked_by_self: force_locked || e.locked_by_self,
      deck_role: override_role.or(e.deck_role),
      morph_key: e.morph_key.clone(),
    })),
    EdgelessSlideElement::Image(e) => {
      let b = map_bound(e.bound);
      Some(EdgelessSlideElementInput::Image(EdgelessImageSpec {
        id: None,
        bound: b,
        source_id: e.source_id.clone(),
        caption: e.caption.clone(),
        width: b.w,
        height: b.h,
        size: e.size,
        rotate: e.rotate,
        locked_by_self: force_locked || e.locked_by_self,
        deck_role: override_role.or(e.deck_role),
        morph_key: e.morph_key.clone(),
      }))
    }
    EdgelessSlideElement::Shape(e) => Some(EdgelessSlideElementInput::Shape(EdgelessShapeSpec {
      id: None,
      bound: map_bound(e.bound),
      shape_type: e.shape_type.clone(),
      shape_style: e.shape_style.clone(),
      filled: e.filled,
      fill_color: e.fill_color.clone(),
      stroke_color: e.stroke_color.clone(),
      stroke_width: e.stroke_width,
      stroke_style: e.stroke_style.clone(),
      radius: e.radius,
      rotate: e.rotate,
      roughness: e.roughness,
      opacity: e.opacity,
      contour: e.contour.clone(),
      text: e.text.clone(),
      color: e.color.clone(),
      font_family: e.font_family.clone(),
      font_size: (e.font_size * avg_scale).clamp(6.0, 200.0),
      font_weight: e.font_weight.clone(),
      font_style: e.font_style.clone(),
      text_align: e.text_align.clone(),
      text_vertical_align: e.text_vertical_align.clone(),
      locked_by_self: force_locked || e.locked_by_self,
      deck_role: override_role.or(e.deck_role),
      morph_key: e.morph_key.clone(),
    })),
    EdgelessSlideElement::SurfaceText(e) => Some(EdgelessSlideElementInput::SurfaceText(EdgelessSurfaceTextSpec {
      id: None,
      bound: map_bound(e.bound),
      text: e.text.clone(),
      color: e.color.clone(),
      font_family: e.font_family.clone(),
      font_size: (e.font_size * avg_scale).clamp(6.0, 200.0),
      font_weight: e.font_weight.clone(),
      font_style: e.font_style.clone(),
      text_align: e.text_align.clone(),
      rotate: e.rotate,
      has_max_width: e.has_max_width,
      locked_by_self: force_locked || e.locked_by_self,
      deck_role: override_role.or(e.deck_role),
      morph_key: e.morph_key.clone(),
    })),
    EdgelessSlideElement::Connector(e) => Some(EdgelessSlideElementInput::Connector(EdgelessConnectorSpec {
      id: None,
      bound: map_bound(e.bound),
      mode: e.mode,
      stroke: e.stroke.clone(),
      stroke_width: e.stroke_width,
      stroke_style: e.stroke_style.clone(),
      rough: e.rough,
      front_endpoint_style: e.front_endpoint_style.clone(),
      rear_endpoint_style: e.rear_endpoint_style.clone(),
      source: map_endpoint(&e.source),
      target: map_endpoint(&e.target),
      locked_by_self: force_locked || e.locked_by_self,
      deck_role: override_role.or(e.deck_role),
      morph_key: e.morph_key.clone(),
    })),
    EdgelessSlideElement::Code(e) => Some(EdgelessSlideElementInput::Code(EdgelessCodeSpec {
      id: None,
      bound: map_bound(e.bound),
      code: e.code.clone(),
      language: e.language.clone(),
      wrap: e.wrap,
      caption: e.caption.clone(),
      preview: e.preview,
      line_number: e.line_number,
      rotate: e.rotate,
      locked_by_self: force_locked || e.locked_by_self,
      deck_role: override_role.or(e.deck_role),
      morph_key: e.morph_key.clone(),
    })),
    EdgelessSlideElement::Latex(e) => Some(EdgelessSlideElementInput::Latex(EdgelessLatexSpec {
      id: None,
      bound: map_bound(e.bound),
      latex: e.latex.clone(),
      scale: e.scale,
      rotate: e.rotate,
      locked_by_self: force_locked || e.locked_by_self,
      deck_role: override_role.or(e.deck_role),
      morph_key: e.morph_key.clone(),
    })),
    EdgelessSlideElement::Mermaid(e) => Some(EdgelessSlideElementInput::Mermaid(EdgelessMermaidSpec {
      id: None,
      bound: map_bound(e.bound),
      source: e.source.clone(),
      title: e.title.clone(),
      caption: e.caption.clone(),
      diagram_type: e.diagram_type.clone(),
      display_mode: e.display_mode.clone(),
      template_id: e.template_id.clone(),
      locked_by_self: force_locked || e.locked_by_self,
      deck_role: override_role.or(e.deck_role),
      morph_key: e.morph_key.clone(),
    })),
    EdgelessSlideElement::Bpmn(e) => Some(EdgelessSlideElementInput::Bpmn(EdgelessBpmnSpec {
      id: None,
      bound: map_bound(e.bound),
      title: e.title.clone(),
      caption: e.caption.clone(),
      xml: e.xml.clone(),
      selected_head: e.selected_head.clone(),
      locked_by_self: force_locked || e.locked_by_self,
      deck_role: override_role.or(e.deck_role),
      morph_key: e.morph_key.clone(),
    })),
    EdgelessSlideElement::Note(_) | EdgelessSlideElement::Group(_) => None,
  }
}

fn extract_placeholder_text_and_style(elem: &EdgelessSlideElement) -> Option<(String, SlotTypography)> {
  match elem {
    EdgelessSlideElement::EdgelessText(e) => {
      let mut text = String::new();
      let mut inferred_size = 20.0_f64;
      let mut inferred_bold = e.font_weight.eq_ignore_ascii_case("bold") || e.font_weight == "700";
      let mut inferred_color = e.color.clone();
      for block in &e.blocks {
        match block {
          EdgelessRichBlock::Paragraph { kind, segments, .. } => {
            if kind == "h1" {
              inferred_size = inferred_size.max(36.0);
            } else if kind == "h2" {
              inferred_size = inferred_size.max(28.0);
            } else if kind == "h3" {
              inferred_size = inferred_size.max(22.0);
            }
            for seg in segments {
              if !text.is_empty() && !seg.text.is_empty() {
                text.push(' ');
              }
              text.push_str(&seg.text);
              if let Some(sz) = seg.font_size {
                inferred_size = f64::from(sz);
              }
              if seg.bold {
                inferred_bold = true;
              }
              if let Some(c) = &seg.color {
                inferred_color = c.clone();
              }
            }
          }
          EdgelessRichBlock::List { segments, .. } => {
            for seg in segments {
              if !text.is_empty() && !seg.text.is_empty() {
                text.push(' ');
              }
              text.push_str(&seg.text);
              if let Some(sz) = seg.font_size {
                inferred_size = f64::from(sz);
              }
              if let Some(c) = &seg.color {
                inferred_color = c.clone();
              }
            }
          }
          EdgelessRichBlock::Table(_) => {}
        }
      }
      Some((
        text.trim().to_string(),
        SlotTypography {
          color: inferred_color,
          font_family: e.font_family.clone(),
          font_size: inferred_size,
          font_weight: if inferred_bold {
            "700".to_string()
          } else {
            e.font_weight.clone()
          },
          font_style: e.font_style.clone(),
          text_align: e.text_align.clone(),
        },
      ))
    }
    EdgelessSlideElement::SurfaceText(e) => Some((
      e.text.trim().to_string(),
      SlotTypography {
        color: e.color.clone(),
        font_family: e.font_family.clone(),
        font_size: e.font_size,
        font_weight: e.font_weight.clone(),
        font_style: e.font_style.clone(),
        text_align: e.text_align.clone(),
      },
    )),
    EdgelessSlideElement::Shape(e) => {
      let text = e.text.as_deref().unwrap_or("").trim().to_string();
      Some((
        text,
        SlotTypography {
          color: e.color.clone(),
          font_family: e.font_family.clone(),
          font_size: e.font_size,
          font_weight: e.font_weight.clone(),
          font_style: e.font_style.clone(),
          text_align: e.text_align.clone(),
        },
      ))
    }
    _ => None,
  }
}

fn compute_safe_zone(slide_w: f64, slide_h: f64, chrome_bounds: &[(DeckRole, EdgelessBound)]) -> LayoutSafeZone {
  let pad_x = (slide_w * 0.05).clamp(24.0, 64.0);
  let pad_y = (slide_h * 0.06).clamp(20.0, 48.0);
  let mut left = pad_x;
  let mut top = pad_y;
  let mut right = slide_w - pad_x;
  let mut bottom = slide_h - pad_y;

  for (role, b) in chrome_bounds {
    if *role == DeckRole::MasterBackdrop {
      continue;
    }
    let covers_width = b.w >= slide_w * 0.45;
    let covers_height = b.h >= slide_h * 0.45;
    // Top chrome strip
    if covers_width && b.y <= slide_h * 0.16 && b.h <= slide_h * 0.22 {
      top = top.max(b.y + b.h + 12.0);
    }
    // Bottom chrome strip or slide-number footer
    if (covers_width || *role == DeckRole::SlideNumber) && (b.y + b.h) >= slide_h * 0.78 && b.h <= slide_h * 0.22 {
      bottom = bottom.min((b.y - 10.0).max(top + 120.0));
    }
    // Left chrome rail
    if covers_height && b.x <= slide_w * 0.15 && b.w <= slide_w * 0.30 {
      left = left.max(b.x + b.w + 16.0);
    }
    // Right chrome rail
    if covers_height && (b.x + b.w) >= slide_w * 0.75 && b.w <= slide_w * 0.30 {
      right = right.min((b.x - 16.0).max(left + 180.0));
    }
  }

  let w = (right - left).max(slide_w * 0.45).min(slide_w - 24.0);
  let h = (bottom - top).max(slide_h * 0.45).min(slide_h - 24.0);
  LayoutSafeZone {
    x: left.clamp(12.0, (slide_w - w).max(12.0)).round(),
    y: top.clamp(12.0, (slide_h - h).max(12.0)).round(),
    w: w.round(),
    h: h.round(),
  }
}

fn default_typography_for_slot(kind: LayoutSlotKind, theme: &PresentationThemeDescriptor, bg: &str) -> SlotTypography {
  let bg_rgba = parse_hex_rgba(bg).unwrap_or(Rgba::rgb(0xFF, 0xFF, 0xFF));
  let fg_rgba = parse_hex_rgba(&theme.foreground).unwrap_or_else(|| pick_contrast_ink(bg_rgba));
  let safe_fg = ensure_contrast(fg_rgba, bg_rgba, WCAG_AA_TEXT_CONTRAST);
  let heading_font = theme
    .heading_font
    .clone()
    .filter(|f| !f.trim().is_empty())
    .unwrap_or_else(|| theme.primary_font.clone());
  match kind {
    LayoutSlotKind::Title => SlotTypography {
      color: rgba_to_hex(safe_fg),
      font_family: heading_font,
      font_size: 36.0,
      font_weight: "700".to_string(),
      font_style: "normal".to_string(),
      text_align: "left".to_string(),
    },
    LayoutSlotKind::Subtitle => SlotTypography {
      color: rgba_to_hex(safe_fg),
      font_family: theme.primary_font.clone(),
      font_size: 20.0,
      font_weight: "400".to_string(),
      font_style: "normal".to_string(),
      text_align: "left".to_string(),
    },
    _ => SlotTypography {
      color: rgba_to_hex(safe_fg),
      font_family: theme.primary_font.clone(),
      font_size: 16.0,
      font_weight: "400".to_string(),
      font_style: "normal".to_string(),
      text_align: "left".to_string(),
    },
  }
}

fn synthesize_default_slots(
  role: &str,
  safe: LayoutSafeZone,
  theme: &PresentationThemeDescriptor,
  bg: &str,
) -> Vec<LayoutPlaceholderSlot> {
  let title_h = (safe.h * 0.16).clamp(52.0, 88.0).round();
  let gap = 18.0;
  let content_y = (safe.y + title_h + gap).round();
  let content_h = (safe.h - title_h - gap).max(120.0).round();
  let col_w = ((safe.w - gap) * 0.5).max(160.0).round();

  let make = |kind: LayoutSlotKind, x: f64, y: f64, w: f64, h: f64| LayoutPlaceholderSlot {
    kind,
    x: x.round(),
    y: y.round(),
    w: w.max(80.0).round(),
    h: h.max(36.0).round(),
    typography: Some(default_typography_for_slot(kind, theme, bg)),
  };

  match role {
    "title" | "section" => {
      let mid_y = safe.y + safe.h * 0.28;
      vec![
        make(
          LayoutSlotKind::Title,
          safe.x,
          mid_y,
          safe.w,
          (safe.h * 0.24).clamp(64.0, 120.0),
        ),
        make(
          LayoutSlotKind::Subtitle,
          safe.x,
          mid_y + (safe.h * 0.26).clamp(72.0, 132.0),
          safe.w * 0.85,
          (safe.h * 0.16).clamp(44.0, 80.0),
        ),
      ]
    }
    "two-column" => vec![
      make(LayoutSlotKind::Title, safe.x, safe.y, safe.w, title_h),
      make(LayoutSlotKind::LeftColumn, safe.x, content_y, col_w, content_h),
      make(
        LayoutSlotKind::RightColumn,
        safe.x + col_w + gap,
        content_y,
        col_w,
        content_h,
      ),
    ],
    "media-text" => {
      let media_w = ((safe.w - gap) * 0.48).max(160.0).round();
      let text_w = (safe.w - gap - media_w).max(160.0).round();
      vec![
        make(LayoutSlotKind::Title, safe.x, safe.y, safe.w, title_h),
        make(LayoutSlotKind::Media, safe.x, content_y, media_w, content_h),
        make(
          LayoutSlotKind::Body,
          safe.x + media_w + gap,
          content_y,
          text_w,
          content_h,
        ),
      ]
    }
    "table" => vec![
      make(LayoutSlotKind::Title, safe.x, safe.y, safe.w, title_h),
      make(LayoutSlotKind::Table, safe.x, content_y, safe.w, content_h),
    ],
    "blank" => vec![make(LayoutSlotKind::Body, safe.x, safe.y, safe.w, safe.h)],
    _ => vec![
      make(LayoutSlotKind::Title, safe.x, safe.y, safe.w, title_h),
      make(LayoutSlotKind::Body, safe.x, content_y, safe.w, content_h),
    ],
  }
}

fn extract_loaded_layout(
  desc: &PresentationLayoutDescriptor,
  frame: &EdgelessFrameSnapshot,
  theme: &PresentationThemeDescriptor,
) -> LoadedTemplateLayout {
  let origin = (frame.bound.x, frame.bound.y);
  let mut underlay_layers = Vec::new();
  let mut overlay_layers = Vec::new();
  let mut chrome_bounds = Vec::new();
  let mut placeholder_candidates: Vec<(EdgelessBound, String, SlotTypography)> = Vec::new();

  for elem in &frame.elements {
    let local_bound = EdgelessBound::new(
      (elem.bound().x - origin.0).round(),
      (elem.bound().y - origin.1).round(),
      elem.bound().w.max(1.0).round(),
      elem.bound().h.max(1.0).round(),
    );
    match elem.deck_role() {
      Some(role @ (DeckRole::MasterBackdrop | DeckRole::MasterChrome)) => {
        chrome_bounds.push((role, local_bound));
        if let Some(input) = element_to_slide_local_input(elem, origin, 1.0, 1.0, true, Some(role)) {
          underlay_layers.push(input);
        }
      }
      Some(DeckRole::SlideNumber) => {
        chrome_bounds.push((DeckRole::SlideNumber, local_bound));
        if let Some(input) = element_to_slide_local_input(elem, origin, 1.0, 1.0, true, Some(DeckRole::SlideNumber)) {
          overlay_layers.push(input);
        }
      }
      None => {
        if let Some((text, typo)) = extract_placeholder_text_and_style(elem) {
          placeholder_candidates.push((local_bound, text, typo));
        }
      }
    }
  }

  let safe_zone = compute_safe_zone(frame.bound.w, frame.bound.h, &chrome_bounds);
  let slots = infer_layout_slots(&desc.role, safe_zone, &placeholder_candidates, theme, &frame.background);

  LoadedTemplateLayout {
    descriptor: desc.clone(),
    frame_bound: EdgelessBound::new(0.0, 0.0, frame.bound.w, frame.bound.h),
    background: frame.background.clone(),
    safe_zone,
    slots,
    underlay_layers,
    overlay_layers,
  }
}

fn fallback_loaded_layout(
  desc: &PresentationLayoutDescriptor,
  slide_size: &PresentationSlideSize,
  theme: &PresentationThemeDescriptor,
) -> LoadedTemplateLayout {
  let safe_zone = compute_safe_zone(slide_size.width, slide_size.height, &[]);
  let slots = synthesize_default_slots(&desc.role, safe_zone, theme, &theme.background);
  LoadedTemplateLayout {
    descriptor: desc.clone(),
    frame_bound: EdgelessBound::new(0.0, 0.0, slide_size.width, slide_size.height),
    background: theme.background.clone(),
    safe_zone,
    slots,
    underlay_layers: Vec::new(),
    overlay_layers: Vec::new(),
  }
}

fn infer_layout_slots(
  role: &str,
  safe_zone: LayoutSafeZone,
  candidates: &[(EdgelessBound, String, SlotTypography)],
  theme: &PresentationThemeDescriptor,
  bg: &str,
) -> Vec<LayoutPlaceholderSlot> {
  let mut sorted: Vec<&(EdgelessBound, String, SlotTypography)> = candidates.iter().collect();
  sorted.sort_by(|a, b| {
    a.0
      .y
      .partial_cmp(&b.0.y)
      .unwrap_or(std::cmp::Ordering::Equal)
      .then_with(|| a.0.x.partial_cmp(&b.0.x).unwrap_or(std::cmp::Ordering::Equal))
  });

  let defaults = synthesize_default_slots(role, safe_zone, theme, bg);
  if sorted.is_empty() {
    return defaults;
  }

  let make_slot = |kind: LayoutSlotKind, b: EdgelessBound, typo: SlotTypography| LayoutPlaceholderSlot {
    kind,
    x: b.x.round(),
    y: b.y.round(),
    w: b.w.max(80.0).round(),
    h: b.h.max(36.0).round(),
    typography: Some(typo),
  };

  let mut out: Vec<LayoutPlaceholderSlot> = Vec::new();
  match role {
    "title" | "section" => {
      // Pick the largest-font (or topmost) candidate as Title, second as Subtitle.
      let title_idx = sorted
        .iter()
        .enumerate()
        .find(|(_, (_, txt, _))| txt.eq_ignore_ascii_case("Slide Title"))
        .map(|(i, _)| i)
        .unwrap_or(0);
      let (tb, _, tt) = sorted[title_idx];
      out.push(make_slot(LayoutSlotKind::Title, *tb, tt.clone()));
      if let Some((sb, _, st)) = sorted.iter().enumerate().find(|(i, _)| *i != title_idx).map(|(_, c)| c) {
        out.push(make_slot(LayoutSlotKind::Subtitle, *sb, st.clone()));
      }
    }
    "two-column" => {
      let (tb, _, tt) = sorted[0];
      out.push(make_slot(LayoutSlotKind::Title, *tb, tt.clone()));
      let mut cols: Vec<_> = sorted.iter().skip(1).copied().collect();
      cols.sort_by(|a, b| a.0.x.partial_cmp(&b.0.x).unwrap_or(std::cmp::Ordering::Equal));
      if let Some((lb, _, lt)) = cols.first() {
        out.push(make_slot(LayoutSlotKind::LeftColumn, *lb, lt.clone()));
      }
      if let Some((rb, _, rt)) = cols.get(1) {
        out.push(make_slot(LayoutSlotKind::RightColumn, *rb, rt.clone()));
      }
    }
    "media-text" => {
      let (tb, _, tt) = sorted[0];
      out.push(make_slot(LayoutSlotKind::Title, *tb, tt.clone()));
      let mut bodies: Vec<_> = sorted.iter().skip(1).copied().collect();
      bodies.sort_by(|a, b| a.0.x.partial_cmp(&b.0.x).unwrap_or(std::cmp::Ordering::Equal));
      if bodies.len() >= 2 {
        let (mb, _, mt) = bodies[0];
        let (bb, _, bt) = bodies[1];
        out.push(make_slot(LayoutSlotKind::Media, *mb, mt.clone()));
        out.push(make_slot(LayoutSlotKind::Body, *bb, bt.clone()));
      } else if let Some((bb, _, bt)) = bodies.first() {
        // Split the single body region or place media on left, body on right.
        let gap = 18.0;
        let media_w = ((bb.w - gap) * 0.46).max(140.0).round();
        let text_w = (bb.w - gap - media_w).max(140.0).round();
        out.push(make_slot(
          LayoutSlotKind::Media,
          EdgelessBound::new(bb.x, bb.y, media_w, bb.h),
          bt.clone(),
        ));
        out.push(make_slot(
          LayoutSlotKind::Body,
          EdgelessBound::new(bb.x + media_w + gap, bb.y, text_w, bb.h),
          bt.clone(),
        ));
      }
    }
    "table" => {
      let (tb, _, tt) = sorted[0];
      out.push(make_slot(LayoutSlotKind::Title, *tb, tt.clone()));
      if let Some((bb, _, bt)) = sorted.get(1) {
        out.push(make_slot(LayoutSlotKind::Table, *bb, bt.clone()));
      }
    }
    "blank" => {
      // Blank layouts intentionally allow full-canvas authoring inside safe_zone.
    }
    _ => {
      let (tb, _, tt) = sorted[0];
      out.push(make_slot(LayoutSlotKind::Title, *tb, tt.clone()));
      if let Some((bb, _, bt)) = sorted.get(1) {
        out.push(make_slot(LayoutSlotKind::Body, *bb, bt.clone()));
      }
    }
  }

  // Ensure every canonical slot expected by the layout role is present (synthesizing missing
  // ones cleanly inside `safe_zone`).
  for fallback in defaults {
    if !out.iter().any(|s| s.kind == fallback.kind) {
      out.push(fallback);
    }
  }
  out
}

/// Converts canonical Markdown into `Vec<EdgelessRichBlock>` using the repository's authoritative
/// Markdown parser (`document_fragment_from_markdown`), optionally applying default ink color and size.
pub fn markdown_to_edgeless_rich_blocks(
  markdown: &str,
  default_color: Option<&str>,
  default_font_size: Option<f64>,
) -> AuthResult<Vec<EdgelessRichBlock>> {
  let trimmed = markdown.trim();
  if trimmed.is_empty() {
    return Ok(Vec::new());
  }
  let font_size_opt = default_font_size.map(font_size_u16);
  let fragment = document_fragment_from_markdown(trimmed)?;
  let mut out = Vec::new();
  for block in &fragment.blocks {
    convert_fragment_block(block, default_color, font_size_opt, &mut out);
  }
  if out.is_empty() {
    out.push(EdgelessRichBlock::Paragraph {
      kind: "text".to_string(),
      segments: vec![make_text_segment(
        trimmed.to_string(),
        false,
        false,
        default_color.map(str::to_string),
        font_size_opt,
      )],
      text_align: None,
    });
  }
  Ok(out)
}

fn convert_segments(
  segments: &[DocumentTextSegment],
  default_color: Option<&str>,
  default_font_size: Option<u16>,
) -> Vec<YjsTextSegment> {
  segments
    .iter()
    .map(|seg| {
      let mut out = YjsTextSegment::default();
      out.text = seg.text.clone();
      out.bold = seg.bold;
      out.italic = seg.italic;
      out.underline = seg.underline.unwrap_or(false);
      out.strike = seg.strike;
      out.code = seg.code;
      out.link = seg.link.clone();
      out.color = default_color.map(str::to_string);
      out.font_size = default_font_size;
      out
    })
    .collect()
}

fn convert_fragment_block(
  block: &DocumentFragmentBlock,
  default_color: Option<&str>,
  default_font_size: Option<u16>,
  out: &mut Vec<EdgelessRichBlock>,
) {
  match block {
    DocumentFragmentBlock::Paragraph { text, .. } => {
      out.push(EdgelessRichBlock::Paragraph {
        kind: "text".to_string(),
        segments: convert_segments(text, default_color, default_font_size),
        text_align: None,
      });
    }
    DocumentFragmentBlock::Heading { level, text, .. } => {
      let clamped = (*level).clamp(1, 6);
      out.push(EdgelessRichBlock::Paragraph {
        kind: format!("h{clamped}"),
        segments: convert_segments(text, default_color, default_font_size),
        text_align: None,
      });
    }
    DocumentFragmentBlock::Quote { text, .. } => {
      out.push(EdgelessRichBlock::Paragraph {
        kind: "quote".to_string(),
        segments: convert_segments(text, default_color, default_font_size),
        text_align: None,
      });
    }
    DocumentFragmentBlock::ListItem {
      list_kind,
      text,
      checked,
      children,
      ..
    } => {
      let mut child_blocks = Vec::new();
      for child in children {
        convert_fragment_block(child, default_color, default_font_size, &mut child_blocks);
      }
      let kind = match list_kind {
        DocumentListKind::Bulleted => "bulleted",
        DocumentListKind::Numbered => "numbered",
        DocumentListKind::Todo => "todo",
      };
      out.push(EdgelessRichBlock::List {
        kind: kind.to_string(),
        segments: convert_segments(text, default_color, default_font_size),
        checked: *checked,
        order: None,
        bullet_style: None,
        children: child_blocks,
      });
    }
    DocumentFragmentBlock::Table { header_rows, rows, .. } => {
      let table_rows = rows
        .iter()
        .map(|row| {
          row
            .iter()
            .map(|cell| EdgelessTableCellSpec {
              segments: convert_segments(cell, default_color, default_font_size),
              ..Default::default()
            })
            .collect()
        })
        .collect();
      out.push(EdgelessRichBlock::Table(EdgelessTableSpec {
        rows: table_rows,
        header_rows: header_rows.map(|v| v as u32),
        striped: Some(true),
        ..Default::default()
      }));
    }
    DocumentFragmentBlock::Code { text, .. } => {
      let mut seg = make_text_segment(
        text.clone(),
        false,
        false,
        default_color.map(str::to_string),
        default_font_size,
      );
      seg.code = true;
      out.push(EdgelessRichBlock::Paragraph {
        kind: "text".to_string(),
        segments: vec![seg],
        text_align: None,
      });
    }
    DocumentFragmentBlock::Callout {
      title, text, children, ..
    } => {
      if let Some(t) = title.as_deref().filter(|s| !s.trim().is_empty()) {
        out.push(EdgelessRichBlock::Paragraph {
          kind: "h3".to_string(),
          segments: vec![make_text_segment(
            t.to_string(),
            true,
            false,
            default_color.map(str::to_string),
            default_font_size,
          )],
          text_align: None,
        });
      }
      if !text.is_empty() {
        out.push(EdgelessRichBlock::Paragraph {
          kind: "quote".to_string(),
          segments: convert_segments(text, default_color, default_font_size),
          text_align: None,
        });
      }
      for child in children {
        convert_fragment_block(child, default_color, default_font_size, out);
      }
    }
    DocumentFragmentBlock::FootnoteDefinition { children, .. } => {
      for child in children {
        convert_fragment_block(child, default_color, default_font_size, out);
      }
    }
    DocumentFragmentBlock::Bookmark { url, title } => {
      let label = if title.trim().is_empty() {
        url.as_str()
      } else {
        title.as_str()
      };
      let mut seg = make_text_segment(
        label.to_string(),
        false,
        false,
        default_color.map(str::to_string),
        default_font_size,
      );
      seg.link = Some(url.clone());
      out.push(EdgelessRichBlock::Paragraph {
        kind: "text".to_string(),
        segments: vec![seg],
        text_align: None,
      });
    }
    DocumentFragmentBlock::Latex { latex, .. } => {
      let mut seg = make_text_segment(
        latex.clone(),
        false,
        false,
        default_color.map(str::to_string),
        default_font_size,
      );
      seg.code = true;
      out.push(EdgelessRichBlock::Paragraph {
        kind: "text".to_string(),
        segments: vec![seg],
        text_align: None,
      });
    }
    _ => {}
  }
}

fn add_slide_element_to_builder(
  builder: &mut EdgelessDocumentBuilder,
  frame_id: &str,
  frame_origin: (f64, f64),
  input: EdgelessSlideElementInput,
) {
  let shift_bound = |b: EdgelessBound| EdgelessBound::new(b.x + frame_origin.0, b.y + frame_origin.1, b.w, b.h);
  let shift_ep = |ep: EdgelessConnectorEndpoint| {
    if ep.id.is_some() {
      ep
    } else {
      EdgelessConnectorEndpoint {
        id: None,
        position: ep.position.map(|[x, y]| [x + frame_origin.0, y + frame_origin.1]),
      }
    }
  };

  match input {
    EdgelessSlideElementInput::EdgelessText(mut spec) => {
      spec.bound = shift_bound(spec.bound);
      builder.add_edgeless_text(Some(frame_id), spec);
    }
    EdgelessSlideElementInput::Image(mut spec) => {
      spec.bound = shift_bound(spec.bound);
      builder.add_image(Some(frame_id), spec);
    }
    EdgelessSlideElementInput::Shape(mut spec) => {
      spec.bound = shift_bound(spec.bound);
      builder.add_shape(Some(frame_id), spec);
    }
    EdgelessSlideElementInput::SurfaceText(mut spec) => {
      spec.bound = shift_bound(spec.bound);
      builder.add_surface_text(Some(frame_id), spec);
    }
    EdgelessSlideElementInput::Connector(mut spec) => {
      spec.source = shift_ep(spec.source);
      spec.target = shift_ep(spec.target);
      builder.add_connector(Some(frame_id), spec);
    }
    EdgelessSlideElementInput::Code(mut spec) => {
      spec.bound = shift_bound(spec.bound);
      builder.add_code(Some(frame_id), spec);
    }
    EdgelessSlideElementInput::Latex(mut spec) => {
      spec.bound = shift_bound(spec.bound);
      builder.add_latex(Some(frame_id), spec);
    }
    EdgelessSlideElementInput::Mermaid(mut spec) => {
      spec.bound = shift_bound(spec.bound);
      builder.add_mermaid(Some(frame_id), spec);
    }
    EdgelessSlideElementInput::Bpmn(mut spec) => {
      spec.bound = shift_bound(spec.bound);
      builder.add_bpmn(Some(frame_id), spec);
    }
  }
}

fn format_slide_number_overlay(
  mut input: EdgelessSlideElementInput,
  visible_index: Option<usize>,
  total_visible: usize,
) -> EdgelessSlideElementInput {
  let format_existing = |existing: &str| match visible_index {
    Some(idx) => format_slide_number_text(existing, idx, total_visible),
    None => String::new(),
  };

  match &mut input {
    EdgelessSlideElementInput::SurfaceText(spec) => {
      spec.text = format_existing(&spec.text);
      spec.deck_role = Some(DeckRole::SlideNumber);
      spec.locked_by_self = true;
    }
    EdgelessSlideElementInput::Shape(spec) => {
      let existing = spec.text.as_deref().unwrap_or("1");
      spec.text = Some(format_existing(existing));
      spec.deck_role = Some(DeckRole::SlideNumber);
      spec.locked_by_self = true;
    }
    EdgelessSlideElementInput::EdgelessText(spec) => {
      let existing: String = spec
        .blocks
        .iter()
        .flat_map(|b| match b {
          EdgelessRichBlock::Paragraph { segments, .. } | EdgelessRichBlock::List { segments, .. } => {
            segments.iter().map(|s| s.text.as_str()).collect::<Vec<_>>()
          }
          EdgelessRichBlock::Table(_) => Vec::new(),
        })
        .collect();
      let formatted = format_existing(&existing);
      let first_seg = spec.blocks.first().and_then(|b| match b {
        EdgelessRichBlock::Paragraph { segments, .. } | EdgelessRichBlock::List { segments, .. } => segments.first(),
        EdgelessRichBlock::Table(_) => None,
      });
      spec.blocks = vec![EdgelessRichBlock::Paragraph {
        kind: "text".to_string(),
        segments: vec![make_text_segment(
          formatted,
          first_seg.is_some_and(|s| s.bold),
          first_seg.is_some_and(|s| s.italic),
          first_seg.and_then(|s| s.color.clone()),
          first_seg.and_then(|s| s.font_size),
        )],
        text_align: Some(spec.text_align.clone()),
      }];
      spec.deck_role = Some(DeckRole::SlideNumber);
      spec.locked_by_self = true;
    }
    _ => {}
  }
  input
}

fn strip_user_deck_role(mut input: EdgelessSlideElementInput) -> EdgelessSlideElementInput {
  match &mut input {
    EdgelessSlideElementInput::EdgelessText(s) => {
      s.deck_role = None;
    }
    EdgelessSlideElementInput::Image(s) => {
      s.deck_role = None;
    }
    EdgelessSlideElementInput::Shape(s) => {
      s.deck_role = None;
    }
    EdgelessSlideElementInput::SurfaceText(s) => {
      s.deck_role = None;
    }
    EdgelessSlideElementInput::Connector(s) => {
      s.deck_role = None;
    }
    EdgelessSlideElementInput::Code(s) => {
      s.deck_role = None;
    }
    EdgelessSlideElementInput::Latex(s) => {
      s.deck_role = None;
    }
    EdgelessSlideElementInput::Mermaid(s) => {
      s.deck_role = None;
    }
    EdgelessSlideElementInput::Bpmn(s) => {
      s.deck_role = None;
    }
  }
  input
}

fn find_slot<'a>(
  slots: &'a [LayoutPlaceholderSlot],
  kind: LayoutSlotKind,
  fallback_zone: LayoutSafeZone,
  theme: &PresentationThemeDescriptor,
  bg: &str,
) -> LayoutPlaceholderSlot {
  if let Some(found) = slots.iter().find(|s| s.kind == kind) {
    return found.clone();
  }
  let defaults = synthesize_default_slots(
    match kind {
      LayoutSlotKind::LeftColumn | LayoutSlotKind::RightColumn => "two-column",
      LayoutSlotKind::Media => "media-text",
      LayoutSlotKind::Table => "table",
      LayoutSlotKind::Subtitle => "title",
      _ => "content",
    },
    fallback_zone,
    theme,
    bg,
  );
  defaults
    .into_iter()
    .find(|s| s.kind == kind)
    .unwrap_or(LayoutPlaceholderSlot {
      kind,
      x: fallback_zone.x,
      y: fallback_zone.y,
      w: fallback_zone.w,
      h: fallback_zone.h,
      typography: Some(default_typography_for_slot(kind, theme, bg)),
    })
}

fn build_text_slot_element(
  slot: &LayoutPlaceholderSlot,
  text: &str,
  paragraph_kind: &str,
  theme: &PresentationThemeDescriptor,
  bg: &str,
) -> EdgelessSlideElementInput {
  let typo = slot
    .typography
    .clone()
    .unwrap_or_else(|| default_typography_for_slot(slot.kind, theme, bg));
  let is_bold = typo.font_weight.eq_ignore_ascii_case("bold") || typo.font_weight == "700";
  let is_italic = typo.font_style.eq_ignore_ascii_case("italic");
  EdgelessSlideElementInput::EdgelessText(EdgelessTextSpec {
    id: None,
    bound: slot.bound(),
    blocks: vec![EdgelessRichBlock::Paragraph {
      kind: paragraph_kind.to_string(),
      segments: vec![make_text_segment(
        text.to_string(),
        is_bold,
        is_italic,
        Some(typo.color.clone()),
        Some(font_size_u16(typo.font_size)),
      )],
      text_align: Some(typo.text_align.clone()),
    }],
    color: typo.color,
    font_family: typo.font_family,
    font_style: typo.font_style,
    font_weight: typo.font_weight,
    text_align: typo.text_align,
    has_max_width: true,
    scale: 1.0,
    rotate: 0.0,
    locked_by_self: false,
    deck_role: None,
    morph_key: None,
  })
}

fn build_rich_slot_element(
  slot: &LayoutPlaceholderSlot,
  markdown: Option<&str>,
  blocks: Option<&[EdgelessRichBlock]>,
  theme: &PresentationThemeDescriptor,
  bg: &str,
) -> AuthResult<Option<EdgelessSlideElementInput>> {
  let typo = slot
    .typography
    .clone()
    .unwrap_or_else(|| default_typography_for_slot(slot.kind, theme, bg));
  let resolved_blocks = if let Some(structured) = blocks {
    structured.to_vec()
  } else if let Some(md) = markdown.filter(|s| !s.trim().is_empty()) {
    markdown_to_edgeless_rich_blocks(md, Some(&typo.color), Some(typo.font_size))?
  } else {
    return Ok(None);
  };
  if resolved_blocks.is_empty() {
    return Ok(None);
  }
  Ok(Some(EdgelessSlideElementInput::EdgelessText(EdgelessTextSpec {
    id: None,
    bound: slot.bound(),
    blocks: resolved_blocks,
    color: typo.color,
    font_family: typo.font_family,
    font_style: typo.font_style,
    font_weight: typo.font_weight,
    text_align: typo.text_align,
    has_max_width: true,
    scale: 1.0,
    rotate: 0.0,
    locked_by_self: false,
    deck_role: None,
    morph_key: None,
  })))
}

fn build_table_slot_element(
  slot: &LayoutPlaceholderSlot,
  table: &SlideTableSlot,
  theme: &PresentationThemeDescriptor,
  bg: &str,
) -> Option<EdgelessSlideElementInput> {
  let col_count = table
    .columns
    .len()
    .max(table.rows.iter().map(Vec::len).max().unwrap_or(0));
  if col_count == 0 {
    return None;
  }
  let typo = slot
    .typography
    .clone()
    .unwrap_or_else(|| default_typography_for_slot(LayoutSlotKind::Table, theme, bg));
  let mut rows: Vec<Vec<EdgelessTableCellSpec>> = Vec::new();
  if !table.columns.is_empty() {
    let header_cells = (0..col_count)
      .map(|c| {
        let label = table.columns.get(c).cloned().unwrap_or_default();
        EdgelessTableCellSpec {
          segments: vec![make_text_segment(
            label,
            true,
            false,
            Some(typo.color.clone()),
            Some(font_size_u16(typo.font_size.clamp(12.0, 18.0))),
          )],
          ..Default::default()
        }
      })
      .collect();
    rows.push(header_cells);
  }
  for data_row in &table.rows {
    let cells = (0..col_count)
      .map(|c| {
        let val = data_row.get(c).cloned().unwrap_or_default();
        EdgelessTableCellSpec {
          segments: vec![make_text_segment(
            val,
            false,
            false,
            Some(typo.color.clone()),
            Some(font_size_u16(typo.font_size.clamp(12.0, 18.0))),
          )],
          ..Default::default()
        }
      })
      .collect();
    rows.push(cells);
  }
  if rows.is_empty() {
    return None;
  }
  let col_w = (slot.w / col_count as f64).clamp(60.0, 480.0);
  let spec = EdgelessTableSpec {
    rows,
    row_backgrounds: Vec::new(),
    column_widths: vec![Some(col_w); col_count],
    column_alignments: vec![None; col_count],
    header_rows: Some(u32::from(table.header_row || !table.columns.is_empty())),
    header_column: Some(false),
    striped: Some(table.striped),
    appearance: None,
    density: None,
  };
  Some(EdgelessSlideElementInput::EdgelessText(EdgelessTextSpec {
    id: None,
    bound: slot.bound(),
    blocks: vec![EdgelessRichBlock::Table(spec)],
    color: typo.color,
    font_family: typo.font_family,
    font_style: typo.font_style,
    font_weight: typo.font_weight,
    text_align: "left".to_string(),
    has_max_width: true,
    scale: 1.0,
    rotate: 0.0,
    locked_by_self: false,
    deck_role: None,
    morph_key: None,
  }))
}

fn build_media_slot_element(slot: &LayoutPlaceholderSlot, media: &SlideMediaSlot) -> EdgelessSlideElementInput {
  let bound = fit_media_inside_slot(slot.bound(), media.width, media.height);
  EdgelessSlideElementInput::Image(EdgelessImageSpec {
    id: None,
    bound,
    source_id: media.blob_key.clone(),
    caption: media.caption.clone().unwrap_or_default(),
    width: bound.w,
    height: bound.h,
    size: -1,
    rotate: 0.0,
    locked_by_self: false,
    deck_role: None,
    morph_key: None,
  })
}

fn fit_media_inside_slot(slot: EdgelessBound, width: Option<u32>, height: Option<u32>) -> EdgelessBound {
  let (Some(w), Some(h)) = (width.filter(|v| *v > 0), height.filter(|v| *v > 0)) else {
    return slot;
  };
  let aspect = f64::from(w) / f64::from(h);
  let slot_aspect = slot.w / slot.h.max(1.0);
  let (fit_w, fit_h) = if aspect >= slot_aspect {
    (slot.w, (slot.w / aspect).min(slot.h))
  } else {
    ((slot.h * aspect).min(slot.w), slot.h)
  };
  let dx = (slot.w - fit_w) * 0.5;
  let dy = (slot.h - fit_h) * 0.5;
  EdgelessBound::new(
    (slot.x + dx).round(),
    (slot.y + dy).round(),
    fit_w.max(32.0).round(),
    fit_h.max(32.0).round(),
  )
}

fn populate_semantic_slide_elements(
  slide: &SlideSlotContent,
  layout_role: &str,
  slots: &[LayoutPlaceholderSlot],
  safe_zone: LayoutSafeZone,
  theme: &PresentationThemeDescriptor,
  background: &str,
) -> AuthResult<Vec<EdgelessSlideElementInput>> {
  let mut user_elements = Vec::new();

  if let Some(title) = slide.title.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
    let slot = find_slot(slots, LayoutSlotKind::Title, safe_zone, theme, background);
    let kind = if matches!(layout_role, "title" | "section") {
      "h1"
    } else {
      "h2"
    };
    user_elements.push(build_text_slot_element(&slot, title, kind, theme, background));
  }

  if let Some(subtitle) = slide.subtitle.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
    let slot = find_slot(slots, LayoutSlotKind::Subtitle, safe_zone, theme, background);
    user_elements.push(build_text_slot_element(&slot, subtitle, "text", theme, background));
  }

  if let Some(media) = &slide.media {
    let slot = find_slot(slots, LayoutSlotKind::Media, safe_zone, theme, background);
    user_elements.push(build_media_slot_element(&slot, media));
  }

  if let Some(table) = &slide.table {
    let slot = find_slot(slots, LayoutSlotKind::Table, safe_zone, theme, background);
    if let Some(el) = build_table_slot_element(&slot, table, theme, background) {
      user_elements.push(el);
    }
  }

  if slide.left_column_markdown.is_some() || slide.left_column_blocks.is_some() {
    let slot = find_slot(slots, LayoutSlotKind::LeftColumn, safe_zone, theme, background);
    if let Some(el) = build_rich_slot_element(
      &slot,
      slide.left_column_markdown.as_deref(),
      slide.left_column_blocks.as_deref(),
      theme,
      background,
    )? {
      user_elements.push(el);
    }
  }

  if slide.right_column_markdown.is_some() || slide.right_column_blocks.is_some() {
    let slot = find_slot(slots, LayoutSlotKind::RightColumn, safe_zone, theme, background);
    if let Some(el) = build_rich_slot_element(
      &slot,
      slide.right_column_markdown.as_deref(),
      slide.right_column_blocks.as_deref(),
      theme,
      background,
    )? {
      user_elements.push(el);
    }
  }

  if slide.body_markdown.is_some() || slide.body_blocks.is_some() {
    let slot = find_slot(slots, LayoutSlotKind::Body, safe_zone, theme, background);
    if let Some(el) = build_rich_slot_element(
      &slot,
      slide.body_markdown.as_deref(),
      slide.body_blocks.as_deref(),
      theme,
      background,
    )? {
      user_elements.push(el);
    }
  }

  for custom in &slide.elements {
    // User-supplied elements must never carry locked template chrome roles.
    user_elements.push(strip_user_deck_role(custom.clone()));
  }

  Ok(user_elements)
}

/// Materializes a complete fresh Edgeless presentation deck from a loaded template bundle and
/// semantic slide specifications.
///
/// - Stamps `deckRole` (`master-backdrop`, `master-chrome`, `slide-number`) ONLY on locked
///   template layers; user content elements always have `deckRole = None`.
/// - Normalizes `presentationDeckMeta.aspectRatio` strictly to `"16:9" | "4:3" | "custom"`.
/// - Synchronizes 1-based visible slide numbers across all non-hidden slides.
#[instrument(skip(template, slides), fields(slug = %template.slug, slide_specs = slides.len()))]
pub fn materialize_deck_from_template(
  template: &LoadedPresentationTemplate,
  title: &str,
  slides: &[SlideSlotContent],
  deterministic: bool,
) -> AuthResult<MaterializedTemplateDeck> {
  if slides.len() > MAX_MATERIALIZED_SLIDES {
    return Err(AuthError::InvalidInput(format!(
      "MIX_PRESENTATION_TOO_MANY_SLIDES: at most {MAX_MATERIALIZED_SLIDES} slides may be created in one request"
    )));
  }

  let clean_title = title.trim();
  let effective_title = if clean_title.is_empty() {
    template.manifest.title.clone()
  } else {
    clean_title.to_string()
  };

  let default_slides;
  let effective_slides: &[SlideSlotContent] = if slides.is_empty() {
    default_slides = vec![
      SlideSlotContent {
        layout: Some("title".to_string()),
        title: Some(effective_title.clone()),
        ..Default::default()
      },
      SlideSlotContent {
        layout: Some("content".to_string()),
        title: Some("Agenda".to_string()),
        ..Default::default()
      },
    ];
    &default_slides
  } else {
    slides
  };

  let mut builder = if deterministic {
    EdgelessDocumentBuilder::new_deterministic(&effective_title)
  } else {
    EdgelessDocumentBuilder::new(&effective_title)
  };
  let deck_meta = template.build_deck_meta();
  builder.set_presentation_deck_meta(&deck_meta);

  let total_visible = effective_slides.iter().filter(|s| !s.hidden).count();
  let mut visible_counter = 0_usize;
  let mut frame_ids = Vec::with_capacity(effective_slides.len());

  for (idx, slide) in effective_slides.iter().enumerate() {
    let layout = template.resolve_layout(slide.layout.as_deref(), idx);
    let slide_w = template.slide_size.width.max(100.0);
    let slide_h = template.slide_size.height.max(100.0);
    let frame_origin = ((idx as f64) * (slide_w + FRAME_HORIZONTAL_GAP), 0.0);
    let frame_bound = EdgelessBound::new(frame_origin.0, frame_origin.1, slide_w, slide_h);

    let frame_title = slide
      .frame_title
      .as_deref()
      .or(slide.title.as_deref())
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .map(str::to_string)
      .unwrap_or_else(|| format!("Slide {}", idx + 1));

    let background = slide
      .background
      .as_deref()
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .unwrap_or(&layout.background)
      .to_string();

    let notes = slide
      .notes
      .as_deref()
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .map(str::to_string);

    let frame_id = builder.add_frame(EdgelessFrameSpec {
      id: None,
      title: frame_title,
      bound: frame_bound,
      background: background.clone(),
      notes,
      hidden: slide.hidden,
      slide_layout: Some(layout.descriptor.id.clone()),
      transition: slide.transition.clone(),
      locked_by_self: false,
      deck_role: None,
      morph_key: slide.morph_key.clone(),
    });

    // 1. Locked master underlay layers (`master-backdrop`, `master-chrome`).
    for underlay in &layout.underlay_layers {
      add_slide_element_to_builder(&mut builder, &frame_id, frame_origin, underlay.clone());
    }

    // 2. Semantic user content placed inside layout slots/safe zone (untagged `deckRole = None`).
    let user_elements = populate_semantic_slide_elements(
      slide,
      &layout.descriptor.role,
      &layout.slots,
      layout.safe_zone,
      &template.theme,
      &background,
    )?;
    for elem in user_elements {
      add_slide_element_to_builder(&mut builder, &frame_id, frame_origin, elem);
    }

    // 3. Locked slide-number overlay synchronized to 1-based visible index.
    let visible_index = if slide.hidden {
      None
    } else {
      visible_counter += 1;
      Some(visible_counter)
    };
    for overlay in &layout.overlay_layers {
      let synced = format_slide_number_overlay(overlay.clone(), visible_index, total_visible);
      add_slide_element_to_builder(&mut builder, &frame_id, frame_origin, synced);
    }

    frame_ids.push(frame_id);
  }

  Ok(MaterializedTemplateDeck {
    title: effective_title,
    snapshot: builder.encode_update_v1(),
    assets: template.assets.clone(),
    slide_count: frame_ids.len(),
    frame_ids,
    deck_meta,
  })
}

/// Materializes a custom Edgeless presentation deck without binding a template bundle.
#[instrument(skip(spec), fields(slide_specs = spec.slides.len()))]
pub fn materialize_custom_deck(spec: &CustomDeckSpec, deterministic: bool) -> AuthResult<MaterializedTemplateDeck> {
  if spec.slides.len() > MAX_MATERIALIZED_SLIDES {
    return Err(AuthError::InvalidInput(format!(
      "MIX_PRESENTATION_TOO_MANY_SLIDES: at most {MAX_MATERIALIZED_SLIDES} slides may be created in one request"
    )));
  }

  let (default_w, default_h) = match spec.aspect_ratio.as_deref() {
    Some("4:3") => (960.0, 720.0),
    Some("16:10") => (960.0, 600.0),
    _ => (DEFAULT_SLIDE_WIDTH, DEFAULT_SLIDE_HEIGHT),
  };
  let slide_w = spec
    .slide_width
    .filter(|v| v.is_finite() && *v >= 200.0 && *v <= 4096.0)
    .unwrap_or(default_w);
  let slide_h = spec
    .slide_height
    .filter(|v| v.is_finite() && *v >= 200.0 && *v <= 4096.0)
    .unwrap_or(default_h);
  let aspect_ratio = normalize_aspect_ratio_strict(spec.aspect_ratio.as_deref(), Some((slide_w, slide_h)));

  let bg = spec
    .background
    .as_deref()
    .or_else(|| spec.theme.as_ref().and_then(|t| t.background_color.as_deref()))
    .unwrap_or("#ffffff")
    .to_string();
  let fg = spec
    .theme
    .as_ref()
    .and_then(|t| t.text_color.clone())
    .unwrap_or_else(|| {
      let bg_rgba = parse_hex_rgba(&bg).unwrap_or(Rgba::rgb(0xFF, 0xFF, 0xFF));
      rgba_to_hex(pick_contrast_ink(bg_rgba))
    });
  let accent = spec
    .theme
    .as_ref()
    .and_then(|t| t.accent_color.clone().or_else(|| t.primary_color.clone()))
    .unwrap_or_else(|| "#1f3a52".to_string());
  let body_font = spec
    .theme
    .as_ref()
    .and_then(|t| t.body_font.clone())
    .unwrap_or_else(|| "Inter".to_string());
  let heading_font = spec
    .theme
    .as_ref()
    .and_then(|t| t.heading_font.clone())
    .or_else(|| Some(body_font.clone()));

  let theme_desc = PresentationThemeDescriptor {
    primary_font: body_font.clone(),
    heading_font: heading_font.clone(),
    background: bg.clone(),
    foreground: fg.clone(),
    accent: accent.clone(),
    palette: vec![bg.clone(), fg.clone(), accent.clone()],
  };

  let deck_meta = PresentationDeckMeta {
    template_id: None,
    template_version: None,
    aspect_ratio: Some(aspect_ratio),
    slide_size: Some(PresentationDeckSlideSize {
      width: slide_w,
      height: slide_h,
    }),
    theme: Some(PresentationDeckTheme {
      primary_color: Some(accent.clone()),
      accent_color: Some(accent),
      background_color: Some(bg.clone()),
      text_color: Some(fg),
      heading_font,
      body_font: Some(body_font),
    }),
    default_transition: spec.default_transition.clone(),
  };

  let clean_title = spec.title.trim();
  let effective_title = if clean_title.is_empty() {
    "Untitled Presentation".to_string()
  } else {
    clean_title.to_string()
  };

  let default_slides;
  let effective_slides: &[SlideSlotContent] = if spec.slides.is_empty() {
    default_slides = vec![SlideSlotContent {
      layout: Some("title".to_string()),
      title: Some(effective_title.clone()),
      ..Default::default()
    }];
    &default_slides
  } else {
    &spec.slides
  };

  let mut builder = if deterministic {
    EdgelessDocumentBuilder::new_deterministic(&effective_title)
  } else {
    EdgelessDocumentBuilder::new(&effective_title)
  };
  builder.set_presentation_deck_meta(&deck_meta);

  let safe_zone = compute_safe_zone(slide_w, slide_h, &[]);
  let mut frame_ids = Vec::with_capacity(effective_slides.len());

  for (idx, slide) in effective_slides.iter().enumerate() {
    let role = slide
      .layout
      .as_deref()
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .unwrap_or(if idx == 0 { "title" } else { "content" });
    let frame_origin = ((idx as f64) * (slide_w + FRAME_HORIZONTAL_GAP), 0.0);
    let frame_bound = EdgelessBound::new(frame_origin.0, frame_origin.1, slide_w, slide_h);
    let slide_bg = slide
      .background
      .as_deref()
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .unwrap_or(&bg)
      .to_string();
    let frame_title = slide
      .frame_title
      .as_deref()
      .or(slide.title.as_deref())
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .map(str::to_string)
      .unwrap_or_else(|| format!("Slide {}", idx + 1));
    let notes = slide
      .notes
      .as_deref()
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .map(str::to_string);

    let frame_id = builder.add_frame(EdgelessFrameSpec {
      id: None,
      title: frame_title,
      bound: frame_bound,
      background: slide_bg.clone(),
      notes,
      hidden: slide.hidden,
      slide_layout: Some(role.to_string()),
      transition: slide.transition.clone(),
      locked_by_self: false,
      deck_role: None,
      morph_key: slide.morph_key.clone(),
    });

    let slots = synthesize_default_slots(role, safe_zone, &theme_desc, &slide_bg);
    let user_elements = populate_semantic_slide_elements(slide, role, &slots, safe_zone, &theme_desc, &slide_bg)?;
    for elem in user_elements {
      add_slide_element_to_builder(&mut builder, &frame_id, frame_origin, elem);
    }

    frame_ids.push(frame_id);
  }

  Ok(MaterializedTemplateDeck {
    title: effective_title,
    snapshot: builder.encode_update_v1(),
    assets: Vec::new(),
    slide_count: frame_ids.len(),
    frame_ids,
    deck_meta,
  })
}

fn rect_overlap_ratio(subject: EdgelessBound, cover: EdgelessBound) -> (f64, bool) {
  let area = (subject.w * subject.h).max(1.0);
  let x1 = subject.x.max(cover.x);
  let y1 = subject.y.max(cover.y);
  let x2 = (subject.x + subject.w).min(cover.x + cover.w);
  let y2 = (subject.y + subject.h).min(cover.y + cover.h);
  let inter_w = (x2 - x1).max(0.0);
  let inter_h = (y2 - y1).max(0.0);
  let ratio = (inter_w * inter_h) / area;
  let cx = subject.x + subject.w * 0.5;
  let cy = subject.y + subject.h * 0.5;
  let contains_center = cx >= cover.x && cx <= (cover.x + cover.w) && cy >= cover.y && cy <= (cover.y + cover.h);
  (ratio, contains_center)
}

fn effective_background_for_element(
  local_bound: EdgelessBound,
  slide_bg: Rgba,
  underlay_layers: &[EdgelessSlideElementInput],
) -> Rgba {
  let mut effective = slide_bg;
  for layer in underlay_layers {
    if let EdgelessSlideElementInput::Shape(shape) = layer
      && shape.filled
      && shape.opacity >= 0.75
      && let Some(fill) = parse_hex_rgba(&shape.fill_color)
    {
      let (ratio, contains_center) = rect_overlap_ratio(local_bound, shape.bound);
      if ratio >= 0.35 || (contains_center && ratio >= 0.20) {
        effective = fill;
      }
    }
  }
  effective
}

fn element_foreground_color(elem: &EdgelessSlideElement) -> Option<String> {
  match elem {
    EdgelessSlideElement::EdgelessText(e) => {
      // Check first explicit segment color before falling back to block color.
      for block in &e.blocks {
        match block {
          EdgelessRichBlock::Paragraph { segments, .. } | EdgelessRichBlock::List { segments, .. } => {
            if let Some(c) = segments.iter().find_map(|s| s.color.as_deref()) {
              return Some(c.to_string());
            }
          }
          EdgelessRichBlock::Table(_) => {}
        }
      }
      Some(e.color.clone())
    }
    EdgelessSlideElement::SurfaceText(e) => Some(e.color.clone()),
    EdgelessSlideElement::Shape(e) if e.text.as_deref().is_some_and(|t| !t.trim().is_empty()) => Some(e.color.clone()),
    _ => None,
  }
}

fn scale_layer_input(input: &EdgelessSlideElementInput, sx: f64, sy: f64) -> EdgelessSlideElementInput {
  if (sx - 1.0).abs() < 1e-4 && (sy - 1.0).abs() < 1e-4 {
    return input.clone();
  }
  let scale_b = |b: EdgelessBound| {
    EdgelessBound::new(
      (b.x * sx).round(),
      (b.y * sy).round(),
      (b.w * sx).max(1.0).round(),
      (b.h * sy).max(1.0).round(),
    )
  };
  let avg = ((sx + sy) * 0.5).clamp(0.25, 4.0);
  let mut cloned = input.clone();
  match &mut cloned {
    EdgelessSlideElementInput::EdgelessText(s) => s.bound = scale_b(s.bound),
    EdgelessSlideElementInput::Image(s) => {
      s.bound = scale_b(s.bound);
      s.width = s.bound.w;
      s.height = s.bound.h;
    }
    EdgelessSlideElementInput::Shape(s) => {
      s.bound = scale_b(s.bound);
      s.font_size = (s.font_size * avg).clamp(6.0, 200.0);
    }
    EdgelessSlideElementInput::SurfaceText(s) => {
      s.bound = scale_b(s.bound);
      s.font_size = (s.font_size * avg).clamp(6.0, 200.0);
    }
    EdgelessSlideElementInput::Connector(s) => {
      if s.source.id.is_none()
        && let Some([x, y]) = s.source.position
      {
        s.source.position = Some([(x * sx).round(), (y * sy).round()]);
      }
      if s.target.id.is_none()
        && let Some([x, y]) = s.target.position
      {
        s.target.position = Some([(x * sx).round(), (y * sy).round()]);
      }
    }
    EdgelessSlideElementInput::Code(s) => s.bound = scale_b(s.bound),
    EdgelessSlideElementInput::Latex(s) => s.bound = scale_b(s.bound),
    EdgelessSlideElementInput::Mermaid(s) => s.bound = scale_b(s.bound),
    EdgelessSlideElementInput::Bpmn(s) => s.bound = scale_b(s.bound),
  }
  cloned
}

/// Plans an atomic, lossless template switch over an existing decoded deck.
///
/// Matches `EdgelessFrameManager.applyPresentationTemplate`:
/// - Replaces ONLY `deckRole`-tagged layers (`master-backdrop`, `master-chrome`, `slide-number`),
/// - Preserves every user content element untouched in place,
/// - Adapts retained user text colors when WCAG AA contrast (`< 4.5`) drops across light/dark
///   surface changes (checking both slide background and opaque underlay chrome panels),
/// - Updates `presentationDeckMeta` and prepares 1-based visible `slide-number` layers.
#[instrument(skip(current_deck, template, layout_overrides), fields(slug = %template.slug, frames = current_deck.frames.len()))]
pub fn plan_apply_template(
  current_deck: &EdgelessDeckSnapshot,
  template: &LoadedPresentationTemplate,
  layout_overrides: Option<&BTreeMap<String, String>>,
) -> TemplateSlideLayerSpec {
  let deck_meta = template.build_deck_meta();
  let preferred_fg = parse_hex_rgba(&template.theme.foreground);

  let mut frame_updates = Vec::with_capacity(current_deck.frames.len());
  for (idx, frame) in current_deck.frames.iter().enumerate() {
    let requested_layout = layout_overrides
      .and_then(|map| map.get(&frame.id).map(String::as_str))
      .or(frame.slide_layout.as_deref());
    let layout = template.resolve_layout(requested_layout, idx);

    let sx = if layout.frame_bound.w > 1.0 {
      frame.bound.w / layout.frame_bound.w
    } else {
      1.0
    };
    let sy = if layout.frame_bound.h > 1.0 {
      frame.bound.h / layout.frame_bound.h
    } else {
      1.0
    };

    let new_underlay_elements: Vec<EdgelessSlideElementInput> = layout
      .underlay_layers
      .iter()
      .map(|layer| scale_layer_input(layer, sx, sy))
      .collect();
    let new_overlay_elements: Vec<EdgelessSlideElementInput> = layout
      .overlay_layers
      .iter()
      .map(|layer| scale_layer_input(layer, sx, sy))
      .collect();

    let target_bg = parse_hex_rgba(&layout.background).unwrap_or(Rgba::rgb(0xFF, 0xFF, 0xFF));
    let mut contrast_text_updates = Vec::new();
    for elem in &frame.elements {
      if elem.deck_role().is_some() {
        continue;
      }
      // If a shape has its own opaque fill color, its label sits on its own fill, not slide bg.
      if let EdgelessSlideElement::Shape(shape) = elem
        && shape.filled
        && shape.opacity >= 0.75
        && parse_hex_rgba(&shape.fill_color).is_some()
      {
        continue;
      }
      let Some(fg_hex) = element_foreground_color(elem) else {
        continue;
      };
      let Some(fg_rgba) = parse_hex_rgba(&fg_hex) else {
        continue;
      };
      let local_bound = EdgelessBound::new(
        elem.bound().x - frame.bound.x,
        elem.bound().y - frame.bound.y,
        elem.bound().w,
        elem.bound().h,
      );
      let effective_bg = effective_background_for_element(local_bound, target_bg, &new_underlay_elements);
      if contrast_ratio(fg_rgba, effective_bg) < WCAG_AA_TEXT_CONTRAST {
        let replacement = if let Some(theme_fg) = preferred_fg
          && contrast_ratio(theme_fg, effective_bg) >= WCAG_AA_TEXT_CONTRAST
        {
          theme_fg
        } else {
          ensure_contrast(pick_contrast_ink(effective_bg), effective_bg, WCAG_AA_TEXT_CONTRAST)
        };
        contrast_text_updates.push((elem.id().to_string(), rgba_to_hex(replacement)));
      }
    }

    frame_updates.push(TemplateFrameLayerUpdate {
      frame_id: frame.id.clone(),
      slide_layout: Some(layout.descriptor.id.clone()),
      background: Some(layout.background.clone()),
      new_underlay_elements,
      new_overlay_elements,
      contrast_text_updates,
    });
  }

  TemplateSlideLayerSpec {
    deck_meta,
    frame_updates,
  }
}

#[cfg(test)]
mod tests {
  use std::path::PathBuf;

  use yjs::edgeless::read_edgeless_deck;
  use yjs::edgeless_mutation::{EdgelessMutation, apply_edgeless_mutations_deterministic};

  use super::*;
  use crate::pptx::retheme::ThemeModeColors;

  const SHIPPED_BUNDLES: &[(&str, &str)] = &[
    ("myoxus-clean-16x9", "1.0.3.zip"),
    ("myoxus-executive-16x9", "1.0.3.zip"),
    ("myoxus-midnight-16x9", "1.0.1.zip"),
    ("myoxus-bold-brand-16x9", "1.0.1.zip"),
    ("myoxus-split-studio-16x9", "1.0.1.zip"),
  ];

  fn shipped_bundle_bytes(slug: &str, filename: &str) -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
      .join("../../templates/presentations")
      .join(slug)
      .join(filename);
    std::fs::read(&path).unwrap_or_else(|err| panic!("failed to read shipped bundle {}: {err}", path.display()))
  }

  fn custom_brand_palette() -> ThemePaletteInput {
    ThemePaletteInput {
      light: ThemeModeColors {
        paper: Rgba::rgb(0xFC, 0xFA, 0xF5),
        paper_deep: Rgba::rgb(0xF0, 0xEB, 0xDF),
        ink: Rgba::rgb(0x16, 0x1D, 0x26),
        ink_soft: Rgba::rgb(0x52, 0x5E, 0x6B),
        rule: Rgba::rgb(0xD8, 0xD2, 0xC4),
        accent_primary: Rgba::rgb(0x0D, 0x5C, 0x63),
        accent_secondary: Rgba::rgb(0xC8, 0x5A, 0x17),
      },
      dark: ThemeModeColors {
        paper: Rgba::rgb(0x0D, 0x15, 0x20),
        paper_deep: Rgba::rgb(0x18, 0x24, 0x33),
        ink: Rgba::rgb(0xF4, 0xF7, 0xFA),
        ink_soft: Rgba::rgb(0x9C, 0xAE, 0xC2),
        rule: Rgba::rgb(0x2A, 0x3A, 0x4E),
        accent_primary: Rgba::rgb(0x56, 0xC2, 0xCB),
        accent_secondary: Rgba::rgb(0xF2, 0xA6, 0x5A),
      },
      heading_font: "Inter".to_string(),
      body_font: "Inter".to_string(),
    }
  }

  #[test]
  fn all_five_shipped_starter_bundles_materialize_deterministically_with_semantic_slots() {
    let palette = custom_brand_palette();
    let limits = TemplateBundleZipLimits::default();
    let slides = vec![
      SlideSlotContent {
        layout: Some("title".to_string()),
        title: Some("Q4 Roadmap".to_string()),
        subtitle: Some("Product & Platform Milestones".to_string()),
        notes: Some("Welcome stakeholders.".to_string()),
        ..Default::default()
      },
      SlideSlotContent {
        layout: Some("content".to_string()),
        title: Some("Highlights".to_string()),
        body_markdown: Some("- Shipped **Presentation MCP**\n- Achieved 99.95% uptime".to_string()),
        ..Default::default()
      },
      SlideSlotContent {
        layout: Some("two-column".to_string()),
        title: Some("Comparison".to_string()),
        left_column_markdown: Some("Current state summary".to_string()),
        right_column_markdown: Some("Target architecture summary".to_string()),
        ..Default::default()
      },
      SlideSlotContent {
        layout: Some("table".to_string()),
        title: Some("Metrics".to_string()),
        table: Some(SlideTableSlot {
          columns: vec!["KPI".into(), "Target".into()],
          rows: vec![vec!["Latency".into(), "< 120ms".into()]],
          header_row: true,
          striped: true,
        }),
        ..Default::default()
      },
    ];

    for (slug, file) in SHIPPED_BUNDLES {
      let bytes = shipped_bundle_bytes(slug, file);
      let loaded = load_presentation_template(None, slug, &bytes, &palette, &[], limits)
        .unwrap_or_else(|err| panic!("failed to load {slug}: {err}"));
      assert!(loaded.theme_adaptive, "{slug} must be theme-adaptive");
      assert_eq!(loaded.aspect_ratio, "16:9", "{slug} aspect ratio must be normalized");
      assert!(loaded.layouts.len() >= 5, "{slug} should expose multiple layouts");

      let deck_a = materialize_deck_from_template(&loaded, "Roadmap Deck", &slides, true)
        .unwrap_or_else(|err| panic!("materialize {slug} (run A): {err}"));
      let deck_b = materialize_deck_from_template(&loaded, "Roadmap Deck", &slides, true)
        .unwrap_or_else(|err| panic!("materialize {slug} (run B): {err}"));
      assert_eq!(deck_a.slide_count, 4);
      assert_eq!(deck_a.frame_ids, deck_b.frame_ids);

      let parsed = read_edgeless_deck(&deck_a.snapshot).expect("read materialized deck");
      assert_eq!(parsed.frames.len(), 4);
      let meta = parsed.presentation_deck_meta.as_ref().expect("deck meta");
      assert_eq!(meta.template_id.as_deref(), Some(*slug));
      assert_eq!(meta.aspect_ratio.as_deref(), Some("16:9"));
      assert_eq!(parsed.frames[0].notes.as_deref(), Some("Welcome stakeholders."));
      assert!(parsed.frames[1].notes.is_none(), "empty notes must be omitted");

      // User content must NEVER carry deckRole, while master layers MUST remain locked.
      for frame in &parsed.frames {
        let user_count = frame.elements.iter().filter(|e| e.deck_role().is_none()).count();
        assert!(
          user_count >= 2,
          "{slug} slide '{}' should contain user content",
          frame.title
        );
        for elem in &frame.elements {
          if elem.deck_role().is_some() {
            let locked = match elem {
              EdgelessSlideElement::EdgelessText(e) => e.locked_by_self,
              EdgelessSlideElement::Image(e) => e.locked_by_self,
              EdgelessSlideElement::Shape(e) => e.locked_by_self,
              EdgelessSlideElement::SurfaceText(e) => e.locked_by_self,
              EdgelessSlideElement::Connector(e) => e.locked_by_self,
              _ => true,
            };
            assert!(locked, "{slug} master layer {} must stay locked", elem.id());
          }
        }
      }
    }
  }

  #[test]
  fn atomic_template_switch_light_to_midnight_preserves_user_content_and_adapts_contrast() {
    let palette = ThemePaletteInput::default();
    let limits = TemplateBundleZipLimits::default();
    let clean = load_presentation_template(
      None,
      "myoxus-clean-16x9",
      &shipped_bundle_bytes("myoxus-clean-16x9", "1.0.3.zip"),
      &palette,
      &[],
      limits,
    )
    .expect("load clean");
    let midnight = load_presentation_template(
      None,
      "myoxus-midnight-16x9",
      &shipped_bundle_bytes("myoxus-midnight-16x9", "1.0.1.zip"),
      &palette,
      &[],
      limits,
    )
    .expect("load midnight");

    let initial = materialize_deck_from_template(
      &clean,
      "Architecture Review",
      &[
        SlideSlotContent {
          layout: Some("title".to_string()),
          title: Some("System Architecture".to_string()),
          subtitle: Some("Zero-loss template switch".to_string()),
          ..Default::default()
        },
        SlideSlotContent {
          layout: Some("content".to_string()),
          title: Some("Design Goals".to_string()),
          body_markdown: Some("- Preserve every user element\n- Adapt dark ink on dark backgrounds".to_string()),
          ..Default::default()
        },
      ],
      true,
    )
    .expect("materialize clean deck");

    let before = read_edgeless_deck(&initial.snapshot).expect("read clean deck");
    let content_user_ids_before: Vec<String> = before.frames[1]
      .elements
      .iter()
      .filter(|e| e.deck_role().is_none())
      .map(|e| e.id().to_string())
      .collect();
    assert_eq!(content_user_ids_before.len(), 2);

    let layer_spec = plan_apply_template(&before, &midnight, None);
    assert_eq!(
      layer_spec.deck_meta.template_id.as_deref(),
      Some("myoxus-midnight-16x9")
    );
    assert!(
      !layer_spec.frame_updates[1].contrast_text_updates.is_empty(),
      "dark text from Clean content slide must adapt when switching to Midnight dark surface"
    );

    let patched =
      apply_edgeless_mutations_deterministic(&initial.snapshot, &[EdgelessMutation::ApplyTemplateLayers(layer_spec)])
        .expect("apply template layers");
    let merged = yjs::merge_updates(vec![initial.snapshot.clone(), patched.update]).expect("merge diff");
    let after = read_edgeless_deck(&merged).expect("read switched deck");

    assert_eq!(
      after
        .presentation_deck_meta
        .as_ref()
        .and_then(|m| m.template_id.as_deref()),
      Some("myoxus-midnight-16x9")
    );
    let content_user_ids_after: Vec<String> = after.frames[1]
      .elements
      .iter()
      .filter(|e| e.deck_role().is_none())
      .map(|e| e.id().to_string())
      .collect();
    assert_eq!(
      content_user_ids_before, content_user_ids_after,
      "user elements must be preserved with identical IDs across template switches"
    );

    let target_bg = parse_hex_rgba(&after.frames[1].background).expect("parse midnight slide bg");
    for elem in after.frames[1].elements.iter().filter(|e| e.deck_role().is_none()) {
      let fg_hex = element_foreground_color(elem).expect("text element color");
      let fg_rgba = parse_hex_rgba(&fg_hex).expect("parse adapted fg");
      let ratio = contrast_ratio(fg_rgba, target_bg);
      assert!(
        ratio >= WCAG_AA_TEXT_CONTRAST,
        "adapted color {fg_hex} against {} must satisfy WCAG AA (>= 4.5), got {ratio:.2}",
        after.frames[1].background
      );
    }
  }

  #[test]
  fn custom_16_10_deck_normalizes_aspect_ratio_to_custom_and_preserves_dimensions() {
    let deck = materialize_custom_deck(
      &CustomDeckSpec {
        title: "Widescreen 16:10".to_string(),
        aspect_ratio: Some("16:10".to_string()),
        slide_width: Some(960.0),
        slide_height: Some(600.0),
        background: Some("#ffffff".to_string()),
        theme: None,
        default_transition: None,
        slides: vec![SlideSlotContent {
          layout: Some("media-text".to_string()),
          title: Some("Product Shot".to_string()),
          body_markdown: Some("Clean summary beside verified image.".to_string()),
          media: Some(SlideMediaSlot {
            blob_key: "uploads/hero.png".to_string(),
            caption: Some("Hero".to_string()),
            width: Some(1600),
            height: Some(900),
          }),
          ..Default::default()
        }],
      },
      true,
    )
    .expect("materialize 16:10 custom deck");

    assert_eq!(deck.deck_meta.aspect_ratio.as_deref(), Some("custom"));
    let sz = deck.deck_meta.slide_size.as_ref().expect("slide size");
    assert_eq!((sz.width, sz.height), (960.0, 600.0));

    let parsed = read_edgeless_deck(&deck.snapshot).expect("read custom deck");
    assert_eq!(parsed.frames.len(), 1);
    assert_eq!(parsed.frames[0].bound.w, 960.0);
    assert_eq!(parsed.frames[0].bound.h, 600.0);
    assert!(
      parsed.frames[0]
        .elements
        .iter()
        .any(|e| matches!(e, EdgelessSlideElement::Image(img) if img.source_id == "uploads/hero.png"))
    );
  }
}
