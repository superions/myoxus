// SPDX-FileCopyrightText: 2026 Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Headless CPU rasterization (`vello_cpu` via `deckcraft-render`) with pure-Rust lossless WebP encoding.

use std::io::Cursor;

use deckcraft_fonts::FontDb;
use deckcraft_geom::Xfrm;
use deckcraft_model::{Presentation, Shape, ShapeId, Slide, resolve};
use deckcraft_render::{Image, RenderOpts, render_layout, render_shape, render_slide};
use image::{ImageFormat, RgbaImage};
use thiserror::Error;
use tracing::instrument;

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
}
