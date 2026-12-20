// SPDX-FileCopyrightText: 2026 Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Headless CPU rasterization (`vello_cpu` via `deckcraft-render`) with pure-Rust lossless WebP encoding.

use std::collections::BTreeMap;
use std::io::Cursor;
use std::sync::{Arc, OnceLock};

use deckcraft_fonts::FontDb;
use deckcraft_geom::Xfrm;
use deckcraft_model::{Presentation, Shape, ShapeId, Slide, resolve};
use deckcraft_render::{Image, RenderOpts, render_layout, render_shape, render_slide};
use image::{ImageFormat, RgbaImage};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tracing::instrument;
use yjs::edgeless::{
  DeckRole, EdgelessBound, EdgelessDeckSnapshot, EdgelessFrameSnapshot, EdgelessRichBlock, EdgelessSlideElement,
};

use crate::docx::ConversionWarning;
use crate::pptx::export::{CapturedPptx, PptxExportBlob, PptxExportFonts, build_presentation_for_export};
use crate::template_registry::bundle::TemplateBundleZipLimits;

/// Maximum raster width in pixels (4K UHD cap).
pub const MAX_RASTER_WIDTH: u32 = 3840;
/// Maximum raster height in pixels (4K UHD cap).
pub const MAX_RASTER_HEIGHT: u32 = 2160;
/// Maximum total pixel count per rasterized surface (16 MP cap).
pub const MAX_RASTER_PIXELS: u64 = 16_000_000;
/// Default 2x retina scale for complex OOXML shape/chart fallbacks.
pub const DEFAULT_FALLBACK_SCALE: f64 = 2.0;
/// Default pixel width for presentation template cover and layout previews.
pub const DEFAULT_PREVIEW_WIDTH: u32 = 960;
/// Maximum pixel width permitted for MCP slide preview renders.
pub const MAX_MCP_PREVIEW_WIDTH: u32 = 1280;
/// Minimum pixel width permitted for MCP slide preview renders.
pub const MIN_MCP_PREVIEW_WIDTH: u32 = 160;
/// Maximum number of slides rendered in a single MCP `presentation_preview` call.
pub const MAX_MCP_PREVIEW_SLIDES: usize = 4;
/// Maximum cumulative encoded WebP byte size across one MCP `presentation_preview` call (4 MiB).
pub const MAX_MCP_PREVIEW_TOTAL_BYTES: usize = 4 * 1024 * 1024;
const MAX_DIAGNOSTICS_PER_SLIDE: usize = 64;

static MCP_PREVIEW_PERMITS: OnceLock<Arc<Semaphore>> = OnceLock::new();

const WEBP_MIME: &str = "image/webp";

/// Bounded rasterization and WebP encoding errors.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum RasterError {
  #[error("invalid raster dimensions {width}x{height}")]
  InvalidDimensions { width: u32, height: u32 },

  #[error("raster dimensions {width}x{height} exceed cap {max_width}x{max_height}")]
  DimensionsExceedCap {
    width: u32,
    height: u32,
    max_width: u32,
    max_height: u32,
  },

  #[error("raster pixel budget {pixels} exceeds cap {max_pixels}")]
  PixelBudgetExceeded { pixels: u64, max_pixels: u64 },

  #[error("slide index {index} out of bounds for presentation with {count} slides")]
  SlideOutOfBounds { index: usize, count: usize },

  #[error("master index {master_index} out of bounds for presentation with {count} masters")]
  MasterOutOfBounds { master_index: usize, count: usize },

  #[error("shape {shape_id} was not found on slide")]
  ShapeNotFound { shape_id: u32 },

  #[error("rasterizer returned an empty surface")]
  EmptyRender,

  #[error("failed to encode raster surface as WebP: {0}")]
  EncodeFailed(String),

  #[error("failed to build slide presentation model for preview: {0}")]
  ModelBuildFailed(String),

  #[error("preview selection must contain 1 to {max} slides (got {count})")]
  InvalidSlideSelection { count: usize, max: usize },

  #[error("encoded WebP preview total size {bytes} exceeds budget {max_bytes}")]
  PayloadTooLarge { bytes: usize, max_bytes: usize },
}

/// Lossless WebP raster output ready for blob persistence or template preview packaging.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RasterizedWebp {
  pub bytes: Vec<u8>,
  pub width: u32,
  pub height: u32,
  pub content_type: &'static str,
}

/// Lossless WebP raster output for a single complex shape together with its exact slide-space bounds
/// (matching the inflated rotated AABB used by `deckcraft_render::render_shape`).
#[derive(Debug, Clone, PartialEq)]
pub struct RasterizedShapeWebp {
  pub webp: RasterizedWebp,
  pub bounds_x: f64,
  pub bounds_y: f64,
  pub bounds_w: f64,
  pub bounds_h: f64,
}

/// Registers approved Myoxus server font bytes (TTF/OTF) in the isolated headless DeckCraft font database.
///
/// Duplicate faces are deduplicated inside `FontDb::add_font`, so repeated calls are safe.
pub fn register_approved_fonts(font_blobs: &[Vec<u8>]) {
  let db = FontDb::global();
  for bytes in font_blobs {
    if !bytes.is_empty() {
      let _ = db.add_font(bytes.clone());
    }
  }
}

/// Validates target raster dimensions against the server's hard pixel and dimension budgets.
pub fn validate_raster_dimensions(width: u32, height: u32) -> Result<(u32, u32), RasterError> {
  if width == 0 || height == 0 {
    return Err(RasterError::InvalidDimensions { width, height });
  }
  if width > MAX_RASTER_WIDTH || height > MAX_RASTER_HEIGHT {
    return Err(RasterError::DimensionsExceedCap {
      width,
      height,
      max_width: MAX_RASTER_WIDTH,
      max_height: MAX_RASTER_HEIGHT,
    });
  }
  let pixels = u64::from(width) * u64::from(height);
  if pixels > MAX_RASTER_PIXELS {
    return Err(RasterError::PixelBudgetExceeded {
      pixels,
      max_pixels: MAX_RASTER_PIXELS,
    });
  }
  Ok((width, height))
}

fn checked_scaled_dimensions(width_pt: f64, height_pt: f64, scale: f64) -> Result<(u32, u32), RasterError> {
  if !width_pt.is_finite()
    || !height_pt.is_finite()
    || !scale.is_finite()
    || width_pt <= 0.0
    || height_pt <= 0.0
    || scale <= 0.0
  {
    return Err(RasterError::InvalidDimensions { width: 0, height: 0 });
  }
  let scaled_w = (width_pt * scale).round();
  let scaled_h = (height_pt * scale).round();
  if !scaled_w.is_finite()
    || !scaled_h.is_finite()
    || scaled_w < 1.0
    || scaled_h < 1.0
    || scaled_w > f64::from(u32::MAX)
    || scaled_h > f64::from(u32::MAX)
  {
    return Err(RasterError::DimensionsExceedCap {
      width: MAX_RASTER_WIDTH.saturating_add(1),
      height: MAX_RASTER_HEIGHT.saturating_add(1),
      max_width: MAX_RASTER_WIDTH,
      max_height: MAX_RASTER_HEIGHT,
    });
  }
  validate_raster_dimensions(scaled_w as u32, scaled_h as u32)
}

/// Encodes a premultiplied RGBA8 `deckcraft_render::Image` into pure-Rust lossless WebP.
pub fn encode_deckcraft_image_to_webp(image: &Image) -> Result<RasterizedWebp, RasterError> {
  let (width, height) = validate_raster_dimensions(image.width, image.height)?;
  let expected_len = (width as usize)
    .checked_mul(height as usize)
    .and_then(|px| px.checked_mul(4))
    .ok_or(RasterError::PixelBudgetExceeded {
      pixels: u64::from(width) * u64::from(height),
      max_pixels: MAX_RASTER_PIXELS,
    })?;
  if image.pixels.is_empty() {
    return Err(RasterError::EmptyRender);
  }
  let mut straight = image.to_straight();
  if straight.len() != expected_len {
    straight.resize(expected_len, 0);
  }
  let rgba = RgbaImage::from_raw(width, height, straight)
    .ok_or_else(|| RasterError::EncodeFailed("RGBA buffer size mismatch".to_string()))?;
  let mut out = Vec::new();
  rgba
    .write_to(&mut Cursor::new(&mut out), ImageFormat::WebP)
    .map_err(|err| RasterError::EncodeFailed(err.to_string()))?;
  Ok(RasterizedWebp {
    bytes: out,
    width,
    height,
    content_type: WEBP_MIME,
  })
}

/// Renders a single presentation slide with `vello_cpu` at `scale` pixels-per-point into lossless WebP.
#[instrument(skip(pres), fields(slide_index, scale, transparent_background))]
pub fn render_slide_webp(
  pres: &Presentation,
  slide_index: usize,
  scale: f64,
  transparent_background: bool,
) -> Result<RasterizedWebp, RasterError> {
  if slide_index >= pres.slides.len() {
    return Err(RasterError::SlideOutOfBounds {
      index: slide_index,
      count: pres.slides.len(),
    });
  }
  let (width, height) = checked_scaled_dimensions(pres.slide_size.width, pres.slide_size.height, scale)?;
  let opts = RenderOpts {
    scale,
    size: Some((width, height)),
    // Single-threaded vello_cpu avoids filter-effect multithreading hazards and keeps worker CPU bounded.
    threads: 0,
    transparent_background,
    ..Default::default()
  };
  let rendered = render_slide(pres, slide_index, &opts);
  encode_deckcraft_image_to_webp(&rendered)
}

fn bounded_fit_scale(width_pt: f64, height_pt: f64, requested_scale: f64) -> Result<(f64, u32, u32), RasterError> {
  if !width_pt.is_finite()
    || !height_pt.is_finite()
    || !requested_scale.is_finite()
    || width_pt <= 0.0
    || height_pt <= 0.0
    || requested_scale <= 0.0
  {
    return Err(RasterError::InvalidDimensions { width: 0, height: 0 });
  }
  let max_scale_w = f64::from(MAX_RASTER_WIDTH) / width_pt;
  let max_scale_h = f64::from(MAX_RASTER_HEIGHT) / height_pt;
  let max_scale_px = (MAX_RASTER_PIXELS as f64 / (width_pt * height_pt)).sqrt();
  let mut scale = requested_scale.min(max_scale_w).min(max_scale_h).min(max_scale_px);
  if !scale.is_finite() || scale <= 0.0 {
    return Err(RasterError::InvalidDimensions { width: 0, height: 0 });
  }
  // Guard IEEE-754 `.ceil()` overshoot (used internally by `deckcraft_render::render_shape`)
  // so boundary scales never exceed `MAX_RASTER_WIDTH`, `MAX_RASTER_HEIGHT`, or `MAX_RASTER_PIXELS`.
  while scale > 0.0 {
    let ceil_w = (width_pt * scale).ceil();
    let ceil_h = (height_pt * scale).ceil();
    if ceil_w.is_finite()
      && ceil_h.is_finite()
      && ceil_w <= f64::from(MAX_RASTER_WIDTH)
      && ceil_h <= f64::from(MAX_RASTER_HEIGHT)
      && (ceil_w as u64).saturating_mul(ceil_h as u64) <= MAX_RASTER_PIXELS
    {
      break;
    }
    scale = scale.next_down();
  }
  let (width, height) = checked_scaled_dimensions(width_pt, height_pt, scale)?;
  Ok((scale, width, height))
}

/// Renders a slide fitted cleanly to `target_width` pixels while preserving the deck's aspect ratio
/// and clamping tall/extreme aspect ratios within the server's hard pixel caps.
#[instrument(skip(pres), fields(slide_index, target_width))]
pub fn render_slide_fit_webp(
  pres: &Presentation,
  slide_index: usize,
  target_width: u32,
) -> Result<RasterizedWebp, RasterError> {
  if target_width == 0
    || pres.slide_size.width <= 0.0
    || !pres.slide_size.width.is_finite()
    || pres.slide_size.height <= 0.0
    || !pres.slide_size.height.is_finite()
  {
    return Err(RasterError::InvalidDimensions {
      width: target_width,
      height: 0,
    });
  }
  let requested_scale = f64::from(target_width) / pres.slide_size.width;
  let (scale, _, _) = bounded_fit_scale(pres.slide_size.width, pres.slide_size.height, requested_scale)?;
  render_slide_webp(pres, slide_index, scale, false)
}

/// Renders a Slide Master or Slide Layout preview fitted cleanly to `target_width` pixels into lossless WebP.
#[instrument(skip(pres), fields(master_index, layout_index, target_width))]
pub fn render_layout_fit_webp(
  pres: &Presentation,
  master_index: usize,
  layout_index: Option<usize>,
  target_width: u32,
) -> Result<RasterizedWebp, RasterError> {
  if master_index >= pres.masters.len() {
    return Err(RasterError::MasterOutOfBounds {
      master_index,
      count: pres.masters.len(),
    });
  }
  if target_width == 0
    || pres.slide_size.width <= 0.0
    || !pres.slide_size.width.is_finite()
    || pres.slide_size.height <= 0.0
    || !pres.slide_size.height.is_finite()
  {
    return Err(RasterError::InvalidDimensions {
      width: target_width,
      height: 0,
    });
  }
  let requested_scale = f64::from(target_width) / pres.slide_size.width;
  let (scale, width, height) = bounded_fit_scale(pres.slide_size.width, pres.slide_size.height, requested_scale)?;
  let opts = RenderOpts {
    scale,
    size: Some((width, height)),
    threads: 0,
    ..Default::default()
  };
  let rendered = render_layout(pres, master_index, layout_index, &opts);
  encode_deckcraft_image_to_webp(&rendered)
}

/// Renders a single complex shape (chart, SmartArt, 3D/gradient freeform) onto a transparent WebP surface.
#[instrument(skip(pres, slide), fields(shape_id = shape_id.0, scale))]
pub fn render_shape_webp(
  pres: &Presentation,
  slide: &Slide,
  shape_id: ShapeId,
  scale: f64,
) -> Result<RasterizedWebp, RasterError> {
  if !scale.is_finite() || scale <= 0.0 {
    return Err(RasterError::InvalidDimensions { width: 0, height: 0 });
  }
  let rctx = resolve::Ctx::for_slide(pres, slide).ok_or(RasterError::ShapeNotFound { shape_id: shape_id.0 })?;
  let shape = slide
    .shape(shape_id)
    .ok_or(RasterError::ShapeNotFound { shape_id: shape_id.0 })?;
  let bounds = resolve::xfrm(&rctx, shape).bounds().inflate(8.0, 8.0);
  if !bounds.width().is_finite() || !bounds.height().is_finite() || bounds.width() <= 0.0 || bounds.height() <= 0.0 {
    return Err(RasterError::InvalidDimensions { width: 0, height: 0 });
  }
  let (effective_scale, _, _) = bounded_fit_scale(bounds.width(), bounds.height(), scale)?;

  let rendered = render_shape(pres, slide, shape_id, effective_scale).ok_or(RasterError::EmptyRender)?;
  encode_deckcraft_image_to_webp(&rendered)
}

/// Renders an arbitrary shape (including grouped children with transformed coordinates, master chrome,
/// or layout shapes) onto a transparent WebP surface and returns its exact slide-space bounds.
///
/// `owner` selects the active color-map scope so master/layout shapes do not inherit slide-level
/// `p:clrMapOvr` overrides.
#[instrument(skip(pres, slide, shape, owner), fields(shape_id = shape.id.0, scale))]
pub fn render_standalone_shape_webp(
  pres: &Presentation,
  slide: &Slide,
  shape: &Shape,
  resolved_xfrm: Xfrm,
  owner: resolve::Owner,
  scale: f64,
) -> Result<RasterizedShapeWebp, RasterError> {
  if !scale.is_finite() || scale <= 0.0 {
    return Err(RasterError::InvalidDimensions { width: 0, height: 0 });
  }
  let mut cloned = shape.clone();
  cloned.id = ShapeId(1);
  cloned.xfrm = Some(resolved_xfrm);
  let color_map = match owner {
    resolve::Owner::Slide => slide.color_map.clone(),
    resolve::Owner::Layout => None,
    resolve::Owner::Master => pres.master_for(slide).map(|(master, _)| master.color_map.clone()),
  };
  let synthetic_slide = Slide {
    id: slide.id,
    layout: slide.layout,
    background: slide.background.clone(),
    color_map,
    show_master_shapes: false,
    shapes: vec![cloned],
    ..Default::default()
  };
  let rctx =
    resolve::Ctx::for_slide(pres, &synthetic_slide).ok_or(RasterError::ShapeNotFound { shape_id: shape.id.0 })?;
  let target = &synthetic_slide.shapes[0];
  let bounds = resolve::xfrm(&rctx, target).bounds().inflate(8.0, 8.0);
  if !bounds.width().is_finite() || !bounds.height().is_finite() || bounds.width() <= 0.0 || bounds.height() <= 0.0 {
    return Err(RasterError::InvalidDimensions { width: 0, height: 0 });
  }
  let (effective_scale, _, _) = bounded_fit_scale(bounds.width(), bounds.height(), scale)?;

  let rendered = render_shape(pres, &synthetic_slide, target.id, effective_scale).ok_or(RasterError::EmptyRender)?;
  let webp = encode_deckcraft_image_to_webp(&rendered)?;
  let origin = bounds.origin();
  Ok(RasterizedShapeWebp {
    webp,
    bounds_x: origin.x,
    bounds_y: origin.y,
    bounds_w: bounds.width(),
    bounds_h: bounds.height(),
  })
}

/// Acquires a bounded concurrency permit for CPU-intensive MCP slide preview rendering.
pub fn try_acquire_mcp_preview_permit() -> Option<OwnedSemaphorePermit> {
  let sem = MCP_PREVIEW_PERMITS.get_or_init(|| Arc::new(Semaphore::new(2)));
  sem.clone().try_acquire_owned().ok()
}

/// Machine-readable diagnostic categories produced by [`analyze_slide_layout`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SlideDiagnosticKind {
  OutOfFrame,
  ElementOverlap,
  TextOverflowRisk,
  MissingBlobReference,
}

/// Severity classification for a slide layout diagnostic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SlideDiagnosticSeverity {
  Warning,
  Error,
}

/// Single actionable layout diagnostic for an element (or element pair) on a slide.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlideLayoutDiagnostic {
  pub kind: SlideDiagnosticKind,
  pub severity: SlideDiagnosticSeverity,
  pub element_id: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub related_element_id: Option<String>,
  pub message: String,
}

/// Bounded layout quality diagnostics for a single slide.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlideDiagnosticsReport {
  pub diagnostics: Vec<SlideLayoutDiagnostic>,
  pub truncated: bool,
}

/// Rendered slide WebP preview paired with its structured layout diagnostics.
#[derive(Debug, Clone)]
pub struct PreviewRenderedSlide {
  /// 1-based slide index in deck presentation order.
  pub slide_number: usize,
  pub frame_id: String,
  pub title: String,
  pub hidden: bool,
  pub webp: RasterizedWebp,
  pub diagnostics: SlideDiagnosticsReport,
}

fn is_content_overlap_candidate(elem: &EdgelessSlideElement) -> bool {
  if matches!(
    elem.deck_role(),
    Some(DeckRole::MasterBackdrop | DeckRole::MasterChrome)
  ) {
    return false;
  }
  match elem {
    EdgelessSlideElement::Connector(_) | EdgelessSlideElement::Group(_) => false,
    // Treat plain border/card shapes with no text as container backgrounds rather than colliding text/media.
    EdgelessSlideElement::Shape(s) if s.text.as_deref().map(str::trim).unwrap_or("").is_empty() => false,
    _ => true,
  }
}

fn estimate_text_overflow_height(elem: &EdgelessSlideElement) -> Option<(f64, f64)> {
  match elem {
    EdgelessSlideElement::EdgelessText(e) => {
      let avail_w = (e.bound.w / e.scale.max(0.25)).max(24.0);
      let mut total_h = 0.0_f64;
      for block in &e.blocks {
        match block {
          EdgelessRichBlock::Paragraph { kind, segments, .. } => {
            let text: String = segments.iter().map(|s| s.text.as_str()).collect();
            let base_fs = segments
              .iter()
              .filter_map(|s| s.font_size.map(f64::from))
              .fold(0.0_f64, f64::max);
            let fs = if base_fs > 0.0 {
              base_fs
            } else {
              match kind.as_str() {
                "h1" => 36.0,
                "h2" => 28.0,
                "h3" => 22.0,
                _ => 16.0,
              }
            };
            let chars_per_line = (avail_w / (fs * 0.56)).max(6.0);
            let lines: f64 = text
              .split('\n')
              .map(|line| ((line.chars().count().max(1) as f64) / chars_per_line).ceil())
              .sum();
            total_h += lines * fs * 1.32 + fs * 0.35;
          }
          EdgelessRichBlock::List { segments, children, .. } => {
            let text: String = segments.iter().map(|s| s.text.as_str()).collect();
            let fs = segments
              .iter()
              .filter_map(|s| s.font_size.map(f64::from))
              .fold(0.0_f64, f64::max)
              .max(15.0);
            let chars_per_line = ((avail_w - 24.0).max(24.0) / (fs * 0.56)).max(6.0);
            let lines = ((text.chars().count().max(1) as f64) / chars_per_line).ceil();
            total_h += lines * fs * 1.32 + fs * 0.25 + (children.len() as f64) * fs * 1.35;
          }
          EdgelessRichBlock::Table(tbl) => {
            total_h += (tbl.rows.len() as f64) * 28.0 + 16.0;
          }
        }
      }
      Some((total_h * e.scale.max(0.25), e.bound.h))
    }
    EdgelessSlideElement::SurfaceText(e) => {
      if e.text.trim().is_empty() {
        return None;
      }
      let fs = e.font_size.max(8.0);
      let chars_per_line = (e.bound.w.max(24.0) / (fs * 0.56)).max(6.0);
      let lines: f64 = e
        .text
        .split('\n')
        .map(|line| ((line.chars().count().max(1) as f64) / chars_per_line).ceil())
        .sum();
      Some((lines * fs * 1.3, e.bound.h))
    }
    EdgelessSlideElement::Shape(e) => {
      let text = e.text.as_deref().map(str::trim).filter(|s| !s.is_empty())?;
      let fs = e.font_size.max(8.0);
      let inner_w = (e.bound.w - 16.0).max(24.0);
      let chars_per_line = (inner_w / (fs * 0.56)).max(5.0);
      let lines: f64 = text
        .split('\n')
        .map(|line| ((line.chars().count().max(1) as f64) / chars_per_line).ceil())
        .sum();
      Some((lines * fs * 1.3 + 12.0, e.bound.h))
    }
    _ => None,
  }
}

/// Runs fast, deterministic slide-layout checks (out-of-frame bounds, element overlaps,
/// text-box overflow risk, and missing image blob references).
pub fn analyze_slide_layout(
  frame: &EdgelessFrameSnapshot,
  resolved_blobs: &BTreeMap<String, PptxExportBlob>,
) -> SlideDiagnosticsReport {
  let mut diagnostics = Vec::new();
  let mut truncated = false;
  let mut push = |diag: SlideLayoutDiagnostic| {
    if diagnostics.len() >= MAX_DIAGNOSTICS_PER_SLIDE {
      truncated = true;
    } else {
      diagnostics.push(diag);
    }
  };

  let mut local_candidates: Vec<(&str, EdgelessBound)> = Vec::new();
  let margin = 4.0_f64;

  for elem in &frame.elements {
    let b = elem.bound();
    let local = EdgelessBound::new(b.x - frame.bound.x, b.y - frame.bound.y, b.w, b.h);

    // 1. Out-of-frame check (skip full-bleed master-backdrop layers).
    if elem.deck_role() != Some(DeckRole::MasterBackdrop)
      && !matches!(
        elem,
        EdgelessSlideElement::Connector(_) | EdgelessSlideElement::Group(_)
      )
      && (local.x < -margin
        || local.y < -margin
        || (local.x + local.w) > frame.bound.w + margin
        || (local.y + local.h) > frame.bound.h + margin)
    {
      push(SlideLayoutDiagnostic {
        kind: SlideDiagnosticKind::OutOfFrame,
        severity: SlideDiagnosticSeverity::Warning,
        element_id: elem.id().to_string(),
        related_element_id: None,
        message: format!(
          "Element extends outside slide bounds ({:.0}x{:.0}): local [{:.0}, {:.0}, {:.0}, {:.0}]",
          frame.bound.w, frame.bound.h, local.x, local.y, local.w, local.h
        ),
      });
    }

    // 2. Missing image blob reference check.
    if let EdgelessSlideElement::Image(img) = elem {
      let key = img.source_id.trim();
      if key.is_empty() || !resolved_blobs.contains_key(key) {
        push(SlideLayoutDiagnostic {
          kind: SlideDiagnosticKind::MissingBlobReference,
          severity: SlideDiagnosticSeverity::Error,
          element_id: img.id.clone(),
          related_element_id: None,
          message: format!("Image element references unavailable workspace blob '{key}'"),
        });
      }
    }

    // 3. Text overflow risk heuristic.
    if elem.deck_role().is_none()
      && let Some((est_h, box_h)) = estimate_text_overflow_height(elem)
      && est_h > box_h * 1.15
      && (est_h - box_h) >= 16.0
    {
      push(SlideLayoutDiagnostic {
        kind: SlideDiagnosticKind::TextOverflowRisk,
        severity: SlideDiagnosticSeverity::Warning,
        element_id: elem.id().to_string(),
        related_element_id: None,
        message: format!(
          "Text content likely overflows element height (estimated {:.0}pt vs box {:.0}pt)",
          est_h, box_h
        ),
      });
    }

    if is_content_overlap_candidate(elem) {
      local_candidates.push((elem.id(), local));
    }
  }

  // 4. Pairwise content overlap check (ignore negligible sliver touches < 15% of smaller box).
  for i in 0..local_candidates.len() {
    let (id_a, a) = local_candidates[i];
    let area_a = (a.w * a.h).max(1.0);
    for &(id_b, b) in local_candidates.iter().skip(i + 1) {
      let x1 = a.x.max(b.x);
      let y1 = a.y.max(b.y);
      let x2 = (a.x + a.w).min(b.x + b.w);
      let y2 = (a.y + a.h).min(b.y + b.h);
      let inter_w = (x2 - x1).max(0.0);
      let inter_h = (y2 - y1).max(0.0);
      if inter_w <= 2.0 || inter_h <= 2.0 {
        continue;
      }
      let inter_area = inter_w * inter_h;
      let min_area = area_a.min((b.w * b.h).max(1.0));
      if inter_area / min_area >= 0.15 {
        push(SlideLayoutDiagnostic {
          kind: SlideDiagnosticKind::ElementOverlap,
          severity: SlideDiagnosticSeverity::Warning,
          element_id: id_a.to_string(),
          related_element_id: Some(id_b.to_string()),
          message: format!(
            "Elements '{id_a}' and '{id_b}' overlap ({:.0}% of smaller element area)",
            (inter_area / min_area) * 100.0
          ),
        });
      }
    }
  }

  SlideDiagnosticsReport { diagnostics, truncated }
}

/// Renders 1–4 selected slides from an [`EdgelessDeckSnapshot`] directly into bounded WebP
/// previews via `deckcraft-render` (`vello_cpu`) without a `.pptx` ZIP roundtrip, returning
/// both raster images and structured slide layout diagnostics.
#[instrument(
  skip(deck, blobs, fonts, approved_font_bytes, master_potx),
  fields(slide_count = deck.frames.len(), selected = slide_indices.len(), requested_width = ?max_width)
)]
#[allow(clippy::too_many_arguments)]
pub fn render_edgeless_slides_preview_webp(
  deck: EdgelessDeckSnapshot,
  title: String,
  slide_indices: &[usize],
  max_width: Option<u32>,
  max_total_bytes: usize,
  blobs: &BTreeMap<String, PptxExportBlob>,
  fonts: &PptxExportFonts,
  approved_font_bytes: &[Vec<u8>],
  master_potx: Option<&[u8]>,
  zip_limits: Option<TemplateBundleZipLimits>,
) -> Result<(Vec<PreviewRenderedSlide>, Vec<ConversionWarning>), RasterError> {
  if slide_indices.is_empty() || slide_indices.len() > MAX_MCP_PREVIEW_SLIDES {
    return Err(RasterError::InvalidSlideSelection {
      count: slide_indices.len(),
      max: MAX_MCP_PREVIEW_SLIDES,
    });
  }
  for &idx in slide_indices {
    if idx >= deck.frames.len() {
      return Err(RasterError::SlideOutOfBounds {
        index: idx,
        count: deck.frames.len(),
      });
    }
  }

  let target_width = max_width
    .unwrap_or(DEFAULT_PREVIEW_WIDTH)
    .clamp(MIN_MCP_PREVIEW_WIDTH, MAX_MCP_PREVIEW_WIDTH);
  let byte_cap = max_total_bytes.clamp(64 * 1024, MAX_MCP_PREVIEW_TOTAL_BYTES);

  if !approved_font_bytes.is_empty() {
    register_approved_fonts(approved_font_bytes);
  }

  let slide_meta: Vec<(usize, String, String, bool, SlideDiagnosticsReport)> = slide_indices
    .iter()
    .map(|&idx| {
      let frame = &deck.frames[idx];
      let diag = analyze_slide_layout(frame, blobs);
      (idx, frame.id.clone(), frame.title.clone(), frame.hidden, diag)
    })
    .collect();

  let captured = CapturedPptx { title, deck };
  let (pres, _resolved_title, warnings) =
    build_presentation_for_export(&captured, blobs, fonts, master_potx, zip_limits)
      .map_err(|err| RasterError::ModelBuildFailed(err.to_string()))?;

  // Attempt at requested width first; if cumulative WebP payload exceeds byte_cap, step down
  // proportionally once to guarantee bounded response delivery when possible.
  let mut attempt_width = target_width;
  for attempt in 0..2 {
    let mut rendered_slides = Vec::with_capacity(slide_meta.len());
    let mut total_bytes = 0_usize;
    for (idx, frame_id, frame_title, hidden, diag) in &slide_meta {
      let webp = render_slide_fit_webp(&pres, *idx, attempt_width)?;
      total_bytes = total_bytes.saturating_add(webp.bytes.len());
      rendered_slides.push(PreviewRenderedSlide {
        slide_number: idx + 1,
        frame_id: frame_id.clone(),
        title: frame_title.clone(),
        hidden: *hidden,
        webp,
        diagnostics: diag.clone(),
      });
    }
    if total_bytes <= byte_cap {
      return Ok((rendered_slides, warnings));
    }
    if attempt == 0 && attempt_width > 480 {
      let ratio = (byte_cap as f64 / total_bytes as f64).sqrt().clamp(0.4, 0.8);
      attempt_width = ((f64::from(attempt_width) * ratio).round() as u32).clamp(320, attempt_width - 1);
      continue;
    }
    return Err(RasterError::PayloadTooLarge {
      bytes: total_bytes,
      max_bytes: byte_cap,
    });
  }

  unreachable!("preview render loop returns within 2 attempts")
}

#[cfg(test)]
mod tests {
  use std::sync::Arc;

  use deckcraft_color::SchemeSlot;
  use deckcraft_geom::Xfrm;
  use deckcraft_model::{Presentation, Shape, ShapeId, ShapeStyle};
  use image::ImageFormat;

  use super::*;

  fn sample_presentation() -> (Presentation, ShapeId) {
    let mut pres = Presentation::default();
    let shape_id = ShapeId(42);
    let slide = Arc::make_mut(&mut pres.slides[0]);
    slide.shapes.push(Shape {
      id: shape_id,
      xfrm: Some(Xfrm::new(40.0, 40.0, 220.0, 140.0)),
      style: Some(ShapeStyle::accent(SchemeSlot::Accent1)),
      ..Default::default()
    });
    (pres, shape_id)
  }

  #[test]
  fn minimal_slide_renders_to_valid_webp_with_expected_dimensions() {
    let (pres, _) = sample_presentation();
    let webp = render_slide_webp(&pres, 0, 0.5, false).expect("slide should render to lossless WebP");

    assert_eq!(webp.content_type, "image/webp");
    assert_eq!(webp.width, 480);
    assert_eq!(webp.height, 270);
    assert!(webp.bytes.len() > 12);
    assert_eq!(&webp.bytes[0..4], b"RIFF");
    assert_eq!(&webp.bytes[8..12], b"WEBP");

    let decoded = image::load_from_memory_with_format(&webp.bytes, ImageFormat::WebP)
      .expect("rendered WebP must decode cleanly")
      .to_rgba8();
    assert_eq!(decoded.dimensions(), (480, 270));
    // Shape interior at (40..260, 40..180) * 0.5 => (75, 55) must not remain plain white.
    assert_ne!(decoded.get_pixel(75, 55).0, [255, 255, 255, 255]);
  }

  #[test]
  fn render_shape_webp_produces_transparent_webp() {
    let (pres, shape_id) = sample_presentation();
    let webp = render_shape_webp(&pres, &pres.slides[0], shape_id, 1.0).expect("shape should render to WebP");

    assert_eq!(webp.content_type, "image/webp");
    assert_eq!(&webp.bytes[0..4], b"RIFF");
    assert_eq!(&webp.bytes[8..12], b"WEBP");
    let decoded = image::load_from_memory_with_format(&webp.bytes, ImageFormat::WebP)
      .expect("shape WebP must decode cleanly")
      .to_rgba8();
    assert_eq!(decoded.dimensions(), (webp.width, webp.height));
    // Corner pixel lies inside the 8pt transparent padding margin.
    assert_eq!(decoded.get_pixel(0, 0).0[3], 0);
  }

  #[test]
  fn oversized_dimensions_are_rejected_before_rendering() {
    assert_eq!(
      validate_raster_dimensions(0, 100),
      Err(RasterError::InvalidDimensions { width: 0, height: 100 })
    );
    assert_eq!(
      validate_raster_dimensions(MAX_RASTER_WIDTH + 1, 1080),
      Err(RasterError::DimensionsExceedCap {
        width: MAX_RASTER_WIDTH + 1,
        height: 1080,
        max_width: MAX_RASTER_WIDTH,
        max_height: MAX_RASTER_HEIGHT,
      })
    );
    assert_eq!(
      validate_raster_dimensions(3840, MAX_RASTER_HEIGHT + 1),
      Err(RasterError::DimensionsExceedCap {
        width: 3840,
        height: MAX_RASTER_HEIGHT + 1,
        max_width: MAX_RASTER_WIDTH,
        max_height: MAX_RASTER_HEIGHT,
      })
    );

    let (pres, _) = sample_presentation();
    let err = render_slide_webp(&pres, 0, 10.0, false).expect_err("oversized scale must be rejected");
    assert!(matches!(
      err,
      RasterError::DimensionsExceedCap { .. } | RasterError::PixelBudgetExceeded { .. }
    ));
  }

  #[test]
  fn layout_diagnostics_detects_out_of_frame_overlap_overflow_and_missing_blob() {
    use yjs::YjsTextSegment;
    use yjs::edgeless::{
      EdgelessDocumentBuilder, EdgelessFrameSpec, EdgelessImageSpec, EdgelessSurfaceTextSpec, EdgelessTextSpec,
      read_edgeless_deck,
    };

    let mut builder = EdgelessDocumentBuilder::new_deterministic("Diagnostics Deck");
    let fid = builder.add_frame(EdgelessFrameSpec {
      title: "Slide 1".into(),
      bound: EdgelessBound::new(0.0, 0.0, 960.0, 540.0),
      ..Default::default()
    });
    // Out-of-frame element
    builder.add_surface_text(
      Some(&fid),
      EdgelessSurfaceTextSpec {
        bound: EdgelessBound::new(880.0, 40.0, 200.0, 48.0),
        text: "Clipped right".into(),
        ..Default::default()
      },
    );
    // Two overlapping elements + text overflow risk
    let mut long_seg = YjsTextSegment::default();
    long_seg.text = "This is a deliberately very long paragraph packed into a tiny 40pt tall text box to trigger the bounded overflow detector cleanly.".into();
    long_seg.font_size = Some(20);
    builder.add_edgeless_text(
      Some(&fid),
      EdgelessTextSpec {
        bound: EdgelessBound::new(60.0, 100.0, 220.0, 40.0),
        blocks: vec![EdgelessRichBlock::Paragraph {
          kind: "text".into(),
          segments: vec![long_seg],
          text_align: None,
        }],
        ..Default::default()
      },
    );
    builder.add_surface_text(
      Some(&fid),
      EdgelessSurfaceTextSpec {
        bound: EdgelessBound::new(80.0, 105.0, 200.0, 40.0),
        text: "Overlapping label".into(),
        ..Default::default()
      },
    );
    // Missing blob reference
    builder.add_image(
      Some(&fid),
      EdgelessImageSpec {
        bound: EdgelessBound::new(400.0, 200.0, 200.0, 150.0),
        source_id: "missing/blob.png".into(),
        ..Default::default()
      },
    );

    let snapshot = builder.encode_update_v1();
    let deck = read_edgeless_deck(&snapshot).expect("read deck");
    let report = analyze_slide_layout(&deck.frames[0], &BTreeMap::new());
    let kinds: Vec<SlideDiagnosticKind> = report.diagnostics.iter().map(|d| d.kind).collect();

    assert!(
      kinds.contains(&SlideDiagnosticKind::OutOfFrame),
      "expected OutOfFrame in {kinds:?}"
    );
    assert!(
      kinds.contains(&SlideDiagnosticKind::ElementOverlap),
      "expected ElementOverlap in {kinds:?}"
    );
    assert!(
      kinds.contains(&SlideDiagnosticKind::TextOverflowRisk),
      "expected TextOverflowRisk in {kinds:?}"
    );
    assert!(
      kinds.contains(&SlideDiagnosticKind::MissingBlobReference),
      "expected MissingBlobReference in {kinds:?}"
    );
  }

  #[test]
  fn render_edgeless_slides_preview_webp_produces_bounded_webp_and_diagnostics() {
    use yjs::edgeless::{EdgelessDocumentBuilder, EdgelessFrameSpec, EdgelessSurfaceTextSpec, read_edgeless_deck};

    let mut builder = EdgelessDocumentBuilder::new_deterministic("Preview Deck");
    let fid = builder.add_frame(EdgelessFrameSpec {
      title: "Cover".into(),
      bound: EdgelessBound::new(0.0, 0.0, 960.0, 540.0),
      background: "#1f3a52".into(),
      ..Default::default()
    });
    builder.add_surface_text(
      Some(&fid),
      EdgelessSurfaceTextSpec {
        bound: EdgelessBound::new(60.0, 180.0, 600.0, 80.0),
        text: "Hello WebP Preview".into(),
        color: "#ffffff".into(),
        font_size: 36.0,
        ..Default::default()
      },
    );
    let deck = read_edgeless_deck(&builder.encode_update_v1()).expect("read deck");
    let (slides, _warnings) = render_edgeless_slides_preview_webp(
      deck,
      "Preview Deck".into(),
      &[0],
      Some(2048), // exceeds MAX_MCP_PREVIEW_WIDTH, must clamp to 1280
      MAX_MCP_PREVIEW_TOTAL_BYTES,
      &BTreeMap::new(),
      &PptxExportFonts::default(),
      &[],
      None,
      None,
    )
    .expect("preview should render");

    assert_eq!(slides.len(), 1);
    assert_eq!(slides[0].slide_number, 1);
    assert_eq!(slides[0].webp.content_type, "image/webp");
    assert_eq!(slides[0].webp.width, MAX_MCP_PREVIEW_WIDTH);
    assert_eq!(&slides[0].webp.bytes[0..4], b"RIFF");
    assert_eq!(&slides[0].webp.bytes[8..12], b"WEBP");
    assert!(slides[0].diagnostics.diagnostics.is_empty());
  }
}
