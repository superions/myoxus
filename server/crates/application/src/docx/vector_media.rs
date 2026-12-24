// SPDX-FileCopyrightText: 2026 Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Vector-first media normalization for imported Office documents.
//!
//! Vector artwork (`SVG`, `WMF`, `EMF`, `EMF+`, `PICT`) is preserved or converted
//! to sanitized `image/svg+xml` rather than rasterized to pixels. Only a legacy
//! metafile wrapping a single upright, unclipped bitmap with zero vector items is
//! unwrapped directly to `image/png`.

use std::{collections::HashMap, fmt::Write as _, io::Cursor, sync::Arc};

use base64::Engine as _;
use bytes::Bytes;
use craft_metafile::{Cap, ClipPath, HAlign, Item, Join, LineStyle, Picture, Seg, Tile, VAlign};
use image::{AnimationDecoder, ImageFormat, ImageReader};
use myoxus_public_render::{PreparedPreviewContext, PreviewPolicy};

/// Shared figure outlining context loaded per workspace on HTTP requests.
pub type PreviewVisuals = (Arc<PreparedPreviewContext>, PreviewPolicy);

/// Upper bound on raw SVG XML passed into the standalone sanitizer fallback when
/// no workspace [`PreviewPolicy`] is present.
const MAX_FALLBACK_SVG_INPUT_BYTES: usize = 4 * 1024 * 1024;
/// Upper bound on intermediate SVG XML emitted from a single parsed metafile
/// before passing through bounded `usvg` sanitization.
const MAX_EMITTED_METAFILE_SVG_BYTES: usize = 8 * 1024 * 1024;
/// Maximum number of XML prolog tokens (`<?xml ...?>`, comments, `<!DOCTYPE>`)
/// skipped while sniffing plain UTF-8 `<svg` payloads.
const MAX_SVG_PROLOG_STEPS: usize = 32;

/// Resource limits applied to every decoded or converted imported image.
#[derive(Debug, Clone, Copy)]
pub struct MediaLimits {
  pub max_image_width: u32,
  pub max_image_height: u32,
  pub max_decode_alloc: u64,
  pub max_asset_bytes: u64,
}

impl MediaLimits {
  pub fn from_max_asset_bytes(max_asset_bytes: u64) -> Self {
    Self {
      max_image_width: 8192,
      max_image_height: 8192,
      max_decode_alloc: 64 * 1024 * 1024,
      max_asset_bytes,
    }
  }

  fn image_limits(&self) -> image::Limits {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(self.max_image_width);
    limits.max_image_height = Some(self.max_image_height);
    limits.max_alloc = Some(self.max_decode_alloc);
    limits
  }
}

/// Validated, safe media bytes ready for hash-addressed blob storage or inline preview.
#[derive(Debug, Clone)]
pub struct NormalizedMedia {
  pub bytes: Bytes,
  pub mime: &'static str,
  pub ext: &'static str,
  pub warnings: Vec<&'static str>,
}

/// Rejection reason for media that cannot be safely normalized.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaReject {
  /// Recognized format that failed structural, security, or resource validation.
  Unreadable,
  /// Format not supported by the Office media pipeline.
  Unsupported,
}

/// Skips a `<!DOCTYPE ...>` declaration, including balanced `[ ... ]` internal DTD subsets
/// (while respecting quoted strings, XML comments, and processing instructions), returning
/// the remaining XML after the closing `>`.
pub(super) fn skip_doctype(rest: &str) -> Option<&str> {
  let bytes = rest.as_bytes();
  let mut i = 9usize; // after "<!doctype"
  let mut bracket_depth = 0usize;
  let mut quote: Option<u8> = None;
  while i < bytes.len() {
    let b = bytes[i];
    if let Some(q) = quote {
      if b == q {
        quote = None;
      }
      i += 1;
    } else if bytes[i..].starts_with(b"<!--") {
      let after = i + 4;
      let rel = rest.get(after..)?.find("-->")?;
      i = after + rel + 3;
    } else if bytes[i..].starts_with(b"<?") {
      let after = i + 2;
      let rel = rest.get(after..)?.find("?>")?;
      i = after + rel + 2;
    } else {
      match b {
        b'"' | b'\'' => quote = Some(b),
        b'[' => bracket_depth = bracket_depth.saturating_add(1),
        b']' => bracket_depth = bracket_depth.saturating_sub(1),
        b'>' if bracket_depth == 0 => return rest.get(i + 1..),
        _ => {}
      }
      i += 1;
    }
  }
  None
}

/// Find the end of an XML opening tag respecting quoted attribute values
/// (`"..."` / `'...'`) so literal `>` inside an attribute does not truncate the tag.
pub(super) fn extract_opening_tag_attrs(after_name: &str) -> Option<&str> {
  let bytes = after_name.as_bytes();
  let mut i = 0usize;
  let mut quote: Option<u8> = None;
  while i < bytes.len() {
    let b = bytes[i];
    if let Some(q) = quote {
      if b == q {
        quote = None;
      }
    } else if b == b'"' || b == b'\'' {
      quote = Some(b);
    } else if b == b'>' {
      return after_name.get(..i).map(|s| s.trim_end_matches('/'));
    }
    i += 1;
  }
  None
}

/// Look up an exact attribute name on a sliced XML opening tag's attribute region.
pub(super) fn find_xml_open_tag_attr<'a>(attrs: &'a str, target: &str) -> Result<Option<&'a str>, ()> {
  let bytes = attrs.as_bytes();
  let mut i = 0usize;
  let mut found: Option<&'a str> = None;
  while i < bytes.len() {
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
      i += 1;
    }
    if i >= bytes.len() {
      break;
    }
    let name_start = i;
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() && !matches!(bytes[i], b'=' | b'/' | b'>') {
      i += 1;
    }
    if i == name_start {
      return Err(());
    }
    let name = attrs.get(name_start..i).ok_or(())?;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
      i += 1;
    }
    if bytes.get(i) != Some(&b'=') {
      return Err(());
    }
    i += 1;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
      i += 1;
    }
    let Some(&q) = bytes.get(i).filter(|b| matches!(**b, b'"' | b'\'')) else {
      return Err(());
    };
    i += 1;
    let val_start = i;
    while i < bytes.len() && bytes[i] != q {
      i += 1;
    }
    if i >= bytes.len() {
      return Err(());
    }
    let val = attrs.get(val_start..i).ok_or(())?;
    i += 1;
    if name == target && found.is_none() {
      found = Some(val);
    }
  }
  Ok(found)
}

/// Returns true when `bytes` is a plain UTF-8 SVG document (after optional UTF-8
/// BOM, XML declaration, comments, and doctype). Gzipped SVGZ, binary data, and
/// XML documents bound to non-SVG namespaces return `false`.
pub fn is_plain_utf8_svg(bytes: &[u8]) -> bool {
  if bytes.is_empty() || bytes.starts_with(&[0x1f, 0x8b]) {
    return false;
  }
  let Ok(text) = std::str::from_utf8(bytes) else {
    return false;
  };
  let mut rest = text.trim_start_matches('\u{feff}');
  for _ in 0..MAX_SVG_PROLOG_STEPS {
    rest = rest.trim_start();
    if let Some(after) = rest.strip_prefix("<?") {
      let Some((_, tail)) = after.split_once("?>") else {
        return false;
      };
      rest = tail;
    } else if let Some(after) = rest.strip_prefix("<!--") {
      let Some((_, tail)) = after.split_once("-->") else {
        return false;
      };
      rest = tail;
    } else if rest
      .as_bytes()
      .get(..9)
      .is_some_and(|head| head.eq_ignore_ascii_case(b"<!doctype"))
    {
      let Some(tail) = skip_doctype(rest) else {
        return false;
      };
      rest = tail;
    } else {
      break;
    }
  }
  let rest = rest.trim_start();
  let Some(after_lt) = rest.strip_prefix('<') else {
    return false;
  };
  let name_end = after_lt
    .find(|c: char| c.is_ascii_whitespace() || matches!(c, '>' | '/'))
    .unwrap_or(0);
  if name_end == 0 {
    return false;
  }
  let tag_name = &after_lt[..name_end];
  let Some(attrs) = extract_opening_tag_attrs(&after_lt[name_end..]) else {
    return false;
  };
  if tag_name.eq_ignore_ascii_case("svg") {
    return match find_xml_open_tag_attr(attrs, "xmlns") {
      Ok(None) => true,
      Ok(Some(ns)) => ns.trim() == "http://www.w3.org/2000/svg",
      Err(()) => false,
    };
  }
  if let Some((prefix, local)) = tag_name.split_once(':')
    && !prefix.is_empty()
    && prefix
      .bytes()
      .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    && local.eq_ignore_ascii_case("svg")
  {
    let xmlns_attr = format!("xmlns:{prefix}");
    return matches!(
      find_xml_open_tag_attr(attrs, &xmlns_attr),
      Ok(Some(ns)) if ns.trim() == "http://www.w3.org/2000/svg"
    );
  }
  false
}

/// Normalize one imported Office image enforcing the vector-first SVG invariant.
///
/// Order of preference:
/// 1. `paired_svg_bytes` (e.g., OOXML `asvg:svgBlip`) → sanitized `image/svg+xml`;
///    falls back to `primary_bytes` with `vector_image_fallback_normalized` if malformed.
/// 2. Direct plain UTF-8 `<svg` in `primary_bytes` → sanitized `image/svg+xml`.
/// 3. Legacy metafiles (`WMF`, `EMF`, `EMF+`, `PICT`) → sanitized `image/svg+xml`
///    (unwrapping exclusively a single upright, unclipped bitmap with zero vector items to `image/png`).
/// 4. Raster images (`PNG`, `JPEG`, `WebP`, `GIF`, `BMP`, `TIFF`) validated under strict decode limits.
pub fn normalize_imported_media(
  primary_bytes: &[u8],
  paired_svg_bytes: Option<&[u8]>,
  visuals: Option<&PreviewVisuals>,
  limits: &MediaLimits,
) -> Result<NormalizedMedia, MediaReject> {
  if let Some(svg_raw) = paired_svg_bytes {
    if is_plain_utf8_svg(svg_raw)
      && let Ok((sanitized, used_fallback_fonts)) = sanitize_vector_svg(svg_raw, visuals, limits.max_asset_bytes)
    {
      let warnings = if used_fallback_fonts {
        vec!["vector_image_partially_normalized"]
      } else {
        Vec::new()
      };
      return Ok(NormalizedMedia {
        bytes: Bytes::from(sanitized),
        mime: "image/svg+xml",
        ext: "svg",
        warnings,
      });
    }
    // Malformed paired SVG: fall back explicitly to the validated primary asset.
    let mut fallback = normalize_primary_media(primary_bytes, visuals, limits).map_err(|_| MediaReject::Unreadable)?;
    fallback.warnings.push("vector_image_fallback_normalized");
    return Ok(fallback);
  }

  normalize_primary_media(primary_bytes, visuals, limits)
}

fn normalize_primary_media(
  bytes: &[u8],
  visuals: Option<&PreviewVisuals>,
  limits: &MediaLimits,
) -> Result<NormalizedMedia, MediaReject> {
  if bytes.is_empty() {
    return Err(MediaReject::Unreadable);
  }

  if is_plain_utf8_svg(bytes) {
    let (sanitized, used_fallback_fonts) = sanitize_vector_svg(bytes, visuals, limits.max_asset_bytes)?;
    let warnings = if used_fallback_fonts {
      vec!["vector_image_partially_normalized"]
    } else {
      Vec::new()
    };
    return Ok(NormalizedMedia {
      bytes: Bytes::from(sanitized),
      mime: "image/svg+xml",
      ext: "svg",
      warnings,
    });
  }

  if craft_metafile::is_metafile(bytes) {
    let picture = craft_metafile::parse(bytes).map_err(|_| MediaReject::Unreadable)?;
    return normalize_metafile_picture(&picture, visuals, limits);
  }

  // Strongly-anchored raster formats MUST run before `is_pict` because QuickDraw PICT v1
  // headers sit at byte offset 512 and can collide with compressed raster payloads.
  if let Ok(format) = image::guess_format(bytes)
    && matches!(
      format,
      ImageFormat::Png
        | ImageFormat::Jpeg
        | ImageFormat::WebP
        | ImageFormat::Gif
        | ImageFormat::Bmp
        | ImageFormat::Tiff
    )
  {
    return normalize_raster_media(bytes, limits);
  }

  if craft_metafile::is_pict(bytes) {
    let picture = craft_metafile::parse_pict(bytes).map_err(|_| MediaReject::Unreadable)?;
    return normalize_metafile_picture(&picture, visuals, limits);
  }

  normalize_raster_media(bytes, limits)
}

/// Sanitize untrusted or emitted SVG XML.
///
/// Returns `(sanitized_bytes, used_fallback_fonts_for_text)`. When `visuals` is
/// loaded (standard HTTP import/preview path), uses `PreparedPreviewContext::outline_svg`
/// so `<text>` becomes self-contained glyph `<path>` outlines with the workspace's
/// approved fontdb and strict path/size caps. Without `visuals` (isolated unit tests
/// or font-load fallback), falls back to `crate::svg_sanitizer::sanitize_svg`, which
/// outlines `<text>` using bundled fallback `Inter` fonts and signals partial
/// normalization whenever workspace-configured fonts were unavailable for text nodes.
/// Both paths explicitly disable `usvg::ImageHrefResolver::resolve_string` (`None`),
/// blocking local filesystem and external URL reads (LRN-20261011-SVG-RESOURCE-DIRECTORY-IS-NOT-A-SANDBOX).
fn sanitize_vector_svg(
  svg_bytes: &[u8],
  visuals: Option<&PreviewVisuals>,
  max_asset_bytes: u64,
) -> Result<(Vec<u8>, bool), MediaReject> {
  if let Some((context, policy)) = visuals {
    let outlined = context
      .outline_svg(svg_bytes, policy)
      .map_err(|_| MediaReject::Unreadable)?;
    if outlined.is_empty() || outlined.len() as u64 > max_asset_bytes {
      return Err(MediaReject::Unreadable);
    }
    return Ok((outlined, false));
  }

  let input_cap = (max_asset_bytes as usize).min(MAX_FALLBACK_SVG_INPUT_BYTES);
  if svg_bytes.is_empty() || svg_bytes.len() > input_cap {
    return Err(MediaReject::Unreadable);
  }
  let had_text = std::str::from_utf8(svg_bytes).ok().is_some_and(|s| {
    let lower = s.to_ascii_lowercase();
    let has_tag = |needle: &str| {
      lower.match_indices(needle).any(|(pos, _)| {
        lower
          .as_bytes()
          .get(pos + needle.len())
          .is_some_and(|b| b.is_ascii_whitespace() || matches!(b, b'>' | b'/'))
      })
    };
    has_tag("<text") || has_tag(":text")
  });
  let sanitized = crate::svg_sanitizer::sanitize_svg(svg_bytes).map_err(|_| MediaReject::Unreadable)?;
  if sanitized.bytes.is_empty() || sanitized.bytes.len() as u64 > max_asset_bytes {
    return Err(MediaReject::Unreadable);
  }
  Ok((sanitized.bytes, had_text))
}

fn normalize_metafile_picture(
  picture: &Picture,
  visuals: Option<&PreviewVisuals>,
  limits: &MediaLimits,
) -> Result<NormalizedMedia, MediaReject> {
  if !picture.width.is_finite()
    || !picture.height.is_finite()
    || picture.width <= 0.0
    || picture.height <= 0.0
    || picture.items.is_empty()
  {
    return Err(MediaReject::Unreadable);
  }

  let mut partial = picture.skipped_records > 0
    || picture.truncated
    || picture.dropped_images > 0
    || picture.ignored_clips > 0
    || picture.unplayed_raster_ops > 0;

  // Single-bitmap unwrap exception: only when the metafile has exclusively one
  // upright, unclipped bitmap filling the full viewport with matching aspect ratio
  // and zero vector primitives (Path/Pattern/Text). Cropped, marginalized, rotated,
  // or anisotropically stretched bitmaps stay in SVG to preserve exact geometry.
  if picture.items.len() == 1
    && let Item::Bitmap {
      transform,
      width,
      height,
      rgba,
      region,
      clips,
      ..
    } = &picture.items[0]
    && region.is_none()
    && clips.is_empty()
    && is_unwrappable_full_frame_bitmap(*transform, *width, *height, picture.width, picture.height)
  {
    let png = encode_rgba_png(*width, *height, rgba, limits)?;
    if png.len() as u64 > limits.max_asset_bytes {
      return Err(MediaReject::Unreadable);
    }
    let mut warnings = vec!["metafile_raster_unwrapped_normalized"];
    if partial {
      warnings.push("vector_image_partially_normalized");
    }
    return Ok(NormalizedMedia {
      bytes: Bytes::from(png),
      mime: "image/png",
      ext: "png",
      warnings,
    });
  }

  let (raw_svg, emission_partial) = emit_metafile_svg(picture, limits)?;
  partial |= emission_partial;
  let (sanitized, used_fallback_fonts) = sanitize_vector_svg(raw_svg.as_bytes(), visuals, limits.max_asset_bytes)?;
  partial |= used_fallback_fonts;

  let mut warnings = Vec::new();
  if partial {
    warnings.push("vector_image_partially_normalized");
  }
  Ok(NormalizedMedia {
    bytes: Bytes::from(sanitized),
    mime: "image/svg+xml",
    ext: "svg",
    warnings,
  })
}

fn is_upright_affine(t: [f64; 6]) -> bool {
  t.iter().all(|v| v.is_finite()) && t[0] > 0.0 && t[3] > 0.0 && t[1].abs() <= 1e-4 * t[0] && t[2].abs() <= 1e-4 * t[3]
}

fn is_unwrappable_full_frame_bitmap(t: [f64; 6], width: u32, height: u32, pic_w: f32, pic_h: f32) -> bool {
  if !is_upright_affine(t) || width == 0 || height == 0 {
    return false;
  }
  let pw = f64::from(pic_w);
  let ph = f64::from(pic_h);
  let tol_x = (pw * 0.01).max(0.5);
  let tol_y = (ph * 0.01).max(0.5);
  let fills_viewport =
    t[4].abs() <= tol_x && t[5].abs() <= tol_y && (t[0] - pw).abs() <= tol_x && (t[3] - ph).abs() <= tol_y;
  if !fills_viewport {
    return false;
  }
  let placed_aspect = t[0] / t[3];
  let pixel_aspect = f64::from(width) / f64::from(height);
  ((placed_aspect / pixel_aspect) - 1.0).abs() <= 0.02
}

fn encode_rgba_png(width: u32, height: u32, rgba: &[u8], limits: &MediaLimits) -> Result<Vec<u8>, MediaReject> {
  if width == 0 || height == 0 || width > limits.max_image_width || height > limits.max_image_height {
    return Err(MediaReject::Unreadable);
  }
  let expected = (width as usize)
    .checked_mul(height as usize)
    .and_then(|px| px.checked_mul(4))
    .ok_or(MediaReject::Unreadable)?;
  if expected as u64 > limits.max_decode_alloc || rgba.len() != expected {
    return Err(MediaReject::Unreadable);
  }
  let image = image::RgbaImage::from_raw(width, height, rgba.to_vec()).ok_or(MediaReject::Unreadable)?;
  let mut out = Cursor::new(Vec::new());
  image::DynamicImage::ImageRgba8(image)
    .write_to(&mut out, ImageFormat::Png)
    .map_err(|_| MediaReject::Unreadable)?;
  Ok(out.into_inner())
}

fn emit_metafile_svg(picture: &Picture, limits: &MediaLimits) -> Result<(String, bool), MediaReject> {
  let max_svg_bytes = (limits.max_asset_bytes as usize)
    .saturating_mul(2)
    .clamp(64 * 1024, MAX_EMITTED_METAFILE_SVG_BYTES);

  let mut defs = String::new();
  let mut body = String::new();
  #[derive(Clone, Copy)]
  enum PatternReg {
    Id(usize),
    Invalid,
    BudgetExceeded,
  }

  let mut pattern_ids: HashMap<usize, PatternReg> = HashMap::new();
  let mut next_pattern_id = 0usize;
  let mut clip_ids: HashMap<usize, usize> = HashMap::new();
  let mut region_counter: usize = 0;
  let mut partial = false;
  let mut rendered_items: usize = 0;
  let hairline_width = (picture.width.hypot(picture.height) * 0.001).clamp(0.25, 1.0);

  let mut register_clip = |clip: &Arc<ClipPath>, defs: &mut String, budget: usize| -> ClipReg {
    let ptr = Arc::as_ptr(clip) as usize;
    if let Some(&id) = clip_ids.get(&ptr) {
      return ClipReg::Id(id);
    }
    let Some(d) = format_segs(&clip.segs, budget) else {
      return ClipReg::BudgetExceeded;
    };
    if d.is_empty() {
      return ClipReg::Empty;
    }
    if d.len() + 64 > budget {
      return ClipReg::BudgetExceeded;
    }
    let id = clip_ids.len() + 1;
    clip_ids.insert(ptr, id);
    let rule = if clip.even_odd { "evenodd" } else { "nonzero" };
    let _ = write!(
      defs,
      r#"<clipPath id="c{id}"><path d="{d}" clip-rule="{rule}"/></clipPath>"#
    );
    ClipReg::Id(id)
  };

  let mut register_region = |rects: &[[f32; 4]], defs: &mut String, budget: usize| -> ClipReg {
    let mut inner = String::new();
    for &[x0, y0, x1, y1] in rects {
      if ![x0, y0, x1, y1].iter().all(|v| v.is_finite()) {
        continue;
      }
      let (rx, ry) = (x0.min(x1), y0.min(y1));
      let (rw, rh) = ((x1 - x0).abs(), (y1 - y0).abs());
      if rw > 0.0 && rh > 0.0 {
        if inner.len() + 96 > budget {
          return ClipReg::BudgetExceeded;
        }
        let _ = write!(
          inner,
          r#"<rect x="{}" y="{}" width="{}" height="{}"/>"#,
          fmt_f32(rx),
          fmt_f32(ry),
          fmt_f32(rw),
          fmt_f32(rh)
        );
      }
    }
    if inner.is_empty() {
      return ClipReg::Empty;
    }
    region_counter += 1;
    let id = region_counter;
    let _ = write!(defs, r#"<clipPath id="r{id}">{inner}</clipPath>"#);
    ClipReg::Id(id)
  };

  let mut register_pattern = |tile: &Arc<Tile>, defs: &mut String, budget: usize| -> PatternReg {
    let ptr = Arc::as_ptr(tile) as usize;
    if let Some(&cached) = pattern_ids.get(&ptr) {
      return cached;
    }
    let tw = tile.width as f32 * tile.cell[0].abs();
    let th = tile.height as f32 * tile.cell[1].abs();
    if !tw.is_finite() || !th.is_finite() || tw <= 0.0 || th <= 0.0 {
      pattern_ids.insert(ptr, PatternReg::Invalid);
      return PatternReg::Invalid;
    }
    let Ok(png) = encode_rgba_png(tile.width, tile.height, &tile.rgba, limits) else {
      pattern_ids.insert(ptr, PatternReg::Invalid);
      return PatternReg::Invalid;
    };
    let encoded_est = png.len().saturating_mul(4) / 3 + 256;
    if encoded_est > budget {
      pattern_ids.insert(ptr, PatternReg::BudgetExceeded);
      return PatternReg::BudgetExceeded;
    }
    let b64 = base64::engine::general_purpose::STANDARD.encode(png);
    let ox = if tile.origin[0].is_finite() {
      tile.origin[0]
    } else {
      0.0
    };
    let oy = if tile.origin[1].is_finite() {
      tile.origin[1]
    } else {
      0.0
    };
    next_pattern_id += 1;
    let id = next_pattern_id;
    pattern_ids.insert(ptr, PatternReg::Id(id));
    let _ = write!(
      defs,
      r#"<pattern id="p{id}" patternUnits="userSpaceOnUse" x="{}" y="{}" width="{}" height="{}"><image href="data:image/png;base64,{b64}" width="{}" height="{}" preserveAspectRatio="none"/></pattern>"#,
      fmt_f32(ox),
      fmt_f32(oy),
      fmt_f32(tw),
      fmt_f32(th),
      fmt_f32(tw),
      fmt_f32(th),
    );
    PatternReg::Id(id)
  };

  for item in &picture.items {
    let used = defs.len().saturating_add(body.len());
    if used >= max_svg_bytes {
      partial = true;
      break;
    }
    let remaining = max_svg_bytes - used;
    match item {
      Item::Path {
        segs,
        fill,
        stroke,
        line,
        even_odd,
        region,
        clips,
      } => {
        let Some(d) = format_segs(segs, remaining) else {
          partial = true;
          break;
        };
        if d.is_empty() || (fill.is_none() && stroke.is_none()) {
          continue;
        }
        let clip_budget = max_svg_bytes.saturating_sub(defs.len() + body.len() + d.len());
        let open_groups = match open_clip_groups(
          &mut body,
          region.as_deref(),
          None,
          clips,
          &mut defs,
          clip_budget,
          &mut register_region,
          &mut register_clip,
        ) {
          ClipOpen::Groups(n) => n,
          ClipOpen::ClippedAway => continue,
          ClipOpen::BudgetExceeded => {
            partial = true;
            break;
          }
        };
        let _ = write!(body, r#"<path d="{d}""#);
        if let Some(rgba) = *fill {
          write_color_attr(&mut body, "fill", "fill-opacity", rgba);
          if *even_odd {
            body.push_str(r#" fill-rule="evenodd""#);
          }
        } else {
          body.push_str(r#" fill="none""#);
        }
        if let Some((rgba, width)) = *stroke
          && width.is_finite()
          && width >= 0.0
        {
          let effective_width = if width == 0.0 { hairline_width } else { width };
          write_color_attr(&mut body, "stroke", "stroke-opacity", rgba);
          write_stroke_style(&mut body, effective_width, line);
        }
        body.push_str("/>");
        close_groups(&mut body, open_groups);
        rendered_items += 1;
      }
      Item::Pattern {
        segs,
        even_odd,
        tile,
        region,
        clips,
      } => {
        let Some(d) = format_segs(segs, remaining) else {
          partial = true;
          break;
        };
        if d.is_empty() {
          continue;
        }
        let pat_budget = max_svg_bytes.saturating_sub(defs.len() + body.len() + d.len());
        let pid = match register_pattern(tile, &mut defs, pat_budget) {
          PatternReg::Id(id) => id,
          PatternReg::Invalid => {
            partial = true;
            continue;
          }
          PatternReg::BudgetExceeded => {
            partial = true;
            break;
          }
        };
        let clip_budget = max_svg_bytes.saturating_sub(defs.len() + body.len() + d.len());
        let open_groups = match open_clip_groups(
          &mut body,
          region.as_deref(),
          None,
          clips,
          &mut defs,
          clip_budget,
          &mut register_region,
          &mut register_clip,
        ) {
          ClipOpen::Groups(n) => n,
          ClipOpen::ClippedAway => continue,
          ClipOpen::BudgetExceeded => {
            partial = true;
            break;
          }
        };
        let rule = if *even_odd { "evenodd" } else { "nonzero" };
        let _ = write!(body, r#"<path d="{d}" fill="url(#p{pid})" fill-rule="{rule}"/>"#);
        close_groups(&mut body, open_groups);
        rendered_items += 1;
      }
      Item::Bitmap {
        transform,
        width,
        height,
        rgba,
        region,
        clips,
        ..
      } => {
        if !transform.iter().all(|v| v.is_finite()) {
          partial = true;
          continue;
        }
        let Ok(png) = encode_rgba_png(*width, *height, rgba, limits) else {
          partial = true;
          continue;
        };
        if png.len().saturating_mul(4) / 3 + 256 > remaining {
          partial = true;
          break;
        }
        let b64 = base64::engine::general_purpose::STANDARD.encode(png);
        let clip_budget = max_svg_bytes.saturating_sub(defs.len() + body.len() + b64.len());
        let open_groups = match open_clip_groups(
          &mut body,
          region.as_deref(),
          None,
          clips,
          &mut defs,
          clip_budget,
          &mut register_region,
          &mut register_clip,
        ) {
          ClipOpen::Groups(n) => n,
          ClipOpen::ClippedAway => continue,
          ClipOpen::BudgetExceeded => {
            partial = true;
            break;
          }
        };
        let _ = write!(
          body,
          r#"<image href="data:image/png;base64,{b64}" width="1" height="1" preserveAspectRatio="none" transform="matrix({} {} {} {} {} {})"/>"#,
          fmt_f64(transform[0]),
          fmt_f64(transform[1]),
          fmt_f64(transform[2]),
          fmt_f64(transform[3]),
          fmt_f64(transform[4]),
          fmt_f64(transform[5]),
        );
        close_groups(&mut body, open_groups);
        rendered_items += 1;
      }
      Item::Text(t) => {
        if t.text.is_empty() || !t.transform.iter().all(|v| v.is_finite()) {
          continue;
        }
        let open_groups = match open_clip_groups(
          &mut body,
          t.region.as_deref(),
          t.clip,
          &t.clips,
          &mut defs,
          remaining,
          &mut register_region,
          &mut register_clip,
        ) {
          ClipOpen::Groups(n) => n,
          ClipOpen::ClippedAway => continue,
          ClipOpen::BudgetExceeded => {
            partial = true;
            break;
          }
        };
        let raw_h = t.font.height.abs();
        let font_size = if raw_h.is_finite() && raw_h > 0.0 {
          if t.font.height < 0.0 { raw_h } else { raw_h * 0.85 }
        } else {
          12.0
        };
        let baseline_y = match t.v_align {
          VAlign::Baseline => 0.0,
          VAlign::Top => font_size * 0.85,
          VAlign::Bottom => -font_size * 0.2,
        };
        let anchor = match t.h_align {
          HAlign::Left => "start",
          HAlign::Center => "middle",
          HAlign::Right => "end",
        };
        let family_attr = css_font_family(&t.font.family);
        let _ = write!(
          body,
          r#"<text x="0" y="{}" font-family="{family_attr}" font-size="{}" text-anchor="{anchor}""#,
          fmt_f32(baseline_y),
          fmt_f32(font_size),
        );
        if t.font.weight >= 600 {
          body.push_str(r#" font-weight="bold""#);
        }
        if t.font.italic {
          body.push_str(r#" font-style="italic""#);
        }
        match (t.font.underline, t.font.strike) {
          (true, true) => body.push_str(r#" text-decoration="underline line-through""#),
          (true, false) => body.push_str(r#" text-decoration="underline""#),
          (false, true) => body.push_str(r#" text-decoration="line-through""#),
          (false, false) => {}
        }
        write_color_attr(&mut body, "fill", "fill-opacity", t.color);
        let _ = write!(
          body,
          r#" transform="matrix({} {} {} {} {} {})" xml:space="preserve">"#,
          fmt_f64(t.transform[0]),
          fmt_f64(t.transform[1]),
          fmt_f64(t.transform[2]),
          fmt_f64(t.transform[3]),
          fmt_f64(t.transform[4]),
          fmt_f64(t.transform[5]),
        );
        push_xml_escaped(&mut body, &t.text);
        body.push_str("</text>");
        close_groups(&mut body, open_groups);
        rendered_items += 1;
      }
    }
  }

  if rendered_items == 0 {
    return Err(MediaReject::Unreadable);
  }

  let w = fmt_f32(picture.width);
  let h = fmt_f32(picture.height);
  let mut svg = String::with_capacity(defs.len() + body.len() + 128);
  let _ = write!(
    svg,
    r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}">"#
  );
  if !defs.is_empty() {
    svg.push_str("<defs>");
    svg.push_str(&defs);
    svg.push_str("</defs>");
  }
  svg.push_str(&body);
  svg.push_str("</svg>");
  Ok((svg, partial))
}

enum ClipReg {
  Id(usize),
  Empty,
  BudgetExceeded,
}

enum ClipOpen {
  Groups(usize),
  ClippedAway,
  BudgetExceeded,
}

#[allow(clippy::too_many_arguments)]
fn open_clip_groups<FR, FC>(
  body: &mut String,
  region: Option<&[[f32; 4]]>,
  extra_rect: Option<[f32; 4]>,
  clips: &[Arc<ClipPath>],
  defs: &mut String,
  mut budget: usize,
  register_region: &mut FR,
  register_clip: &mut FC,
) -> ClipOpen
where
  FR: FnMut(&[[f32; 4]], &mut String, usize) -> ClipReg,
  FC: FnMut(&Arc<ClipPath>, &mut String, usize) -> ClipReg,
{
  let mut pending_attrs: Vec<String> = Vec::new();
  if let Some(rects) = region {
    let before = defs.len();
    match register_region(rects, defs, budget) {
      ClipReg::Id(rid) => {
        budget = budget.saturating_sub(defs.len().saturating_sub(before));
        pending_attrs.push(format!("r{rid}"));
      }
      ClipReg::Empty => return ClipOpen::ClippedAway,
      ClipReg::BudgetExceeded => return ClipOpen::BudgetExceeded,
    }
  }
  if let Some(rect) = extra_rect {
    let before = defs.len();
    match register_region(&[rect], defs, budget) {
      ClipReg::Id(rid) => {
        budget = budget.saturating_sub(defs.len().saturating_sub(before));
        pending_attrs.push(format!("r{rid}"));
      }
      ClipReg::Empty => return ClipOpen::ClippedAway,
      ClipReg::BudgetExceeded => return ClipOpen::BudgetExceeded,
    }
  }
  for clip in clips {
    let before = defs.len();
    match register_clip(clip, defs, budget) {
      ClipReg::Id(cid) => {
        budget = budget.saturating_sub(defs.len().saturating_sub(before));
        pending_attrs.push(format!("c{cid}"));
      }
      ClipReg::Empty => return ClipOpen::ClippedAway,
      ClipReg::BudgetExceeded => return ClipOpen::BudgetExceeded,
    }
  }
  for attr in &pending_attrs {
    let _ = write!(body, r#"<g clip-path="url(#{attr})">"#);
  }
  ClipOpen::Groups(pending_attrs.len())
}

fn close_groups(body: &mut String, count: usize) {
  for _ in 0..count {
    body.push_str("</g>");
  }
}

fn format_segs(segs: &[Seg], max_bytes: usize) -> Option<String> {
  let mut d = String::new();
  for seg in segs {
    if d.len() + 64 > max_bytes {
      return None;
    }
    match *seg {
      Seg::Move(x, y) if x.is_finite() && y.is_finite() => {
        if !d.is_empty() {
          d.push(' ');
        }
        let _ = write!(d, "M {} {}", fmt_f32(x), fmt_f32(y));
      }
      Seg::Line(x, y) if x.is_finite() && y.is_finite() => {
        if !d.is_empty() {
          d.push(' ');
        }
        let _ = write!(d, "L {} {}", fmt_f32(x), fmt_f32(y));
      }
      Seg::Cubic(x1, y1, x2, y2, x, y) if [x1, y1, x2, y2, x, y].iter().all(|v| v.is_finite()) => {
        if !d.is_empty() {
          d.push(' ');
        }
        let _ = write!(
          d,
          "C {} {} {} {} {} {}",
          fmt_f32(x1),
          fmt_f32(y1),
          fmt_f32(x2),
          fmt_f32(y2),
          fmt_f32(x),
          fmt_f32(y)
        );
      }
      Seg::Close => {
        if !d.is_empty() {
          d.push_str(" Z");
        }
      }
      _ => {}
    }
  }
  Some(d)
}

fn write_color_attr(out: &mut String, color_attr: &str, opacity_attr: &str, rgba: [u8; 4]) {
  let _ = write!(
    out,
    r##" {color_attr}="#{:02x}{:02x}{:02x}""##,
    rgba[0], rgba[1], rgba[2]
  );
  if rgba[3] < 255 {
    let alpha = f32::from(rgba[3]) / 255.0;
    let _ = write!(out, r#" {opacity_attr}="{}""#, fmt_f32(alpha));
  }
}

fn write_stroke_style(out: &mut String, width: f32, line: &LineStyle) {
  let _ = write!(out, r#" stroke-width="{}""#, fmt_f32(width));
  let cap = match line.cap {
    Cap::Round => "round",
    Cap::Square => "square",
    Cap::Flat => "butt",
  };
  let join = match line.join {
    Join::Round => "round",
    Join::Bevel => "bevel",
    Join::Miter => "miter",
  };
  let _ = write!(out, r#" stroke-linecap="{cap}" stroke-linejoin="{join}""#);
  if line.join == Join::Miter && line.miter_limit.is_finite() && line.miter_limit > 0.0 {
    let _ = write!(out, r#" stroke-miterlimit="{}""#, fmt_f32(line.miter_limit));
  }
  if !line.dash.is_empty() {
    let dashes: Vec<String> = line
      .dash
      .iter()
      .copied()
      .filter(|v| v.is_finite() && *v >= 0.0)
      .map(fmt_f32)
      .collect();
    if !dashes.is_empty() {
      let _ = write!(out, r#" stroke-dasharray="{}""#, dashes.join(" "));
    }
  }
}

fn css_font_family(gdi_family: &str) -> String {
  let lower = gdi_family.trim().to_ascii_lowercase();
  let generic = if lower.contains("mono")
    || lower.contains("courier")
    || lower.contains("consolas")
    || lower.contains("menlo")
    || lower.contains("monaco")
    || lower.contains("fixed")
    || lower.contains("terminal")
  {
    "monospace"
  } else if lower.contains("serif") && !lower.contains("sans")
    || lower.contains("times")
    || lower.contains("georgia")
    || lower.contains("cambria")
    || lower.contains("garamond")
    || lower.contains("palatino")
    || lower.contains("book")
    || lower.contains("baskerville")
  {
    "serif"
  } else {
    "sans-serif"
  };

  let sanitized: String = gdi_family
    .trim()
    .chars()
    .filter(|c| c.is_alphanumeric() || matches!(*c, ' ' | '-' | '_'))
    .take(64)
    .collect();
  if sanitized.is_empty() {
    generic.to_string()
  } else {
    format!("'{sanitized}', {generic}")
  }
}

fn push_xml_escaped(out: &mut String, text: &str) {
  for ch in text.chars() {
    match ch {
      '&' => out.push_str("&amp;"),
      '<' => out.push_str("&lt;"),
      '>' => out.push_str("&gt;"),
      '"' => out.push_str("&quot;"),
      '\'' => out.push_str("&#39;"),
      c if c.is_control() && !matches!(c, '\t' | '\n' | '\r') => {}
      c => out.push(c),
    }
  }
}

fn fmt_f32(v: f32) -> String {
  if !v.is_finite() || v.abs() < 1e-6 {
    return "0".into();
  }
  let s = format!("{v:.3}");
  trim_decimal_zeros(s)
}

fn fmt_f64(v: f64) -> String {
  if !v.is_finite() || v.abs() < 1e-9 {
    return "0".into();
  }
  let s = format!("{v:.4}");
  trim_decimal_zeros(s)
}

fn trim_decimal_zeros(mut s: String) -> String {
  if s.contains('.') {
    while s.ends_with('0') {
      s.pop();
    }
    if s.ends_with('.') {
      s.pop();
    }
  }
  if s == "-0" { "0".into() } else { s }
}

fn normalize_raster_media(bytes: &[u8], limits: &MediaLimits) -> Result<NormalizedMedia, MediaReject> {
  let Ok(format) = image::guess_format(bytes) else {
    return Err(MediaReject::Unsupported);
  };
  let (native_mime, native_ext, transcode_to_png) = match format {
    ImageFormat::Png => ("image/png", "png", false),
    ImageFormat::Jpeg => ("image/jpeg", "jpg", false),
    ImageFormat::WebP => ("image/webp", "webp", false),
    ImageFormat::Gif => ("image/gif", "gif", false),
    ImageFormat::Bmp | ImageFormat::Tiff => ("image/png", "png", true),
    _ => return Err(MediaReject::Unsupported),
  };

  if format == ImageFormat::WebP {
    let max_pixels = limits.max_decode_alloc / 4;
    let Some((ww, wh)) = myoxus_public_render::preview::validate_webp_dimensions(bytes, max_pixels) else {
      return Err(MediaReject::Unreadable);
    };
    let Ok((rw, rh)) = ImageReader::with_format(Cursor::new(bytes), format).into_dimensions() else {
      return Err(MediaReject::Unreadable);
    };
    if ww != rw || wh != rh || ww > limits.max_image_width || wh > limits.max_image_height {
      return Err(MediaReject::Unreadable);
    }
  }

  let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
  reader.limits(limits.image_limits());
  let decoded = reader.decode().map_err(|_| MediaReject::Unreadable)?;

  if format == ImageFormat::Gif
    && let Ok(mut gif) = image::codecs::gif::GifDecoder::new(Cursor::new(bytes))
    && image::ImageDecoder::set_limits(&mut gif, limits.image_limits()).is_ok()
  {
    let mut frames = gif.into_frames().take(2);
    let first = frames.next();
    let second = frames.next();
    if let (Some(Ok(first_frame)), Some(Ok(_))) = (first, second) {
      let mut png = Cursor::new(Vec::new());
      image::DynamicImage::ImageRgba8(first_frame.into_buffer())
        .write_to(&mut png, ImageFormat::Png)
        .map_err(|_| MediaReject::Unreadable)?;
      let png = png.into_inner();
      if png.len() as u64 > limits.max_asset_bytes {
        return Err(MediaReject::Unreadable);
      }
      return Ok(NormalizedMedia {
        bytes: Bytes::from(png),
        mime: "image/png",
        ext: "png",
        warnings: vec!["animated_image_normalized"],
      });
    }
  }

  if transcode_to_png {
    let mut png = Cursor::new(Vec::new());
    decoded
      .write_to(&mut png, ImageFormat::Png)
      .map_err(|_| MediaReject::Unreadable)?;
    let png = png.into_inner();
    if png.len() as u64 > limits.max_asset_bytes {
      return Err(MediaReject::Unreadable);
    }
    return Ok(NormalizedMedia {
      bytes: Bytes::from(png),
      mime: "image/png",
      ext: "png",
      warnings: Vec::new(),
    });
  }

  if bytes.len() as u64 > limits.max_asset_bytes {
    return Err(MediaReject::Unreadable);
  }
  Ok(NormalizedMedia {
    bytes: Bytes::copy_from_slice(bytes),
    mime: native_mime,
    ext: native_ext,
    warnings: Vec::new(),
  })
}

#[cfg(test)]
pub(super) mod tests {
  use super::*;
  use myoxus_public_render::{PreviewFont, PreviewProjectionLimits, PreviewTheme};

  pub(crate) fn test_preview_visuals() -> PreviewVisuals {
    let font = include_bytes!("../../../../static/fonts/inter-vf.ttf");
    let policy = PreviewPolicy {
      projection: PreviewProjectionLimits {
        max_input_bytes: 1_000_000,
        max_source_blocks: 100,
        max_projected_blocks: 30,
        max_text_chars: 4_000,
        max_depth: 16,
        max_table_rows: 8,
        max_table_columns: 8,
        max_visuals: 8,
      },
      max_font_bytes: font.len() + 1,
      max_media_bytes: 2_000_000,
      max_decoded_image_pixels: 4_000_000,
      max_svg_input_bytes: 2_000_000,
      max_mermaid_source_bytes: 20_000,
      max_mermaid_elements: 500,
      max_outlined_paths: 20_000,
      max_output_svg_bytes: 4_000_000,
      max_png_pixels: 4_000_000,
    };
    let context = PreparedPreviewContext::prepare(
      "test-vector-media",
      PreviewTheme {
        background: "#ffffff".into(),
        surface: "#eeeeee".into(),
        text: "#222222".into(),
        muted: "#555555".into(),
        border: "#777777".into(),
        accent: "#336699".into(),
        body_font_family: "Inter".into(),
        heading_font_family: "Inter".into(),
        mono_font_family: "Inter".into(),
      },
      vec![PreviewFont { bytes: font.to_vec() }],
      &policy,
    )
    .expect("bundled test font must prepare preview context");
    (Arc::new(context), policy)
  }

  fn wrec(func: u16, params: &[u8]) -> Vec<u8> {
    let mut p = params.to_vec();
    if !p.len().is_multiple_of(2) {
      p.push(0);
    }
    let words = ((6 + p.len()) / 2) as u32;
    let mut v = words.to_le_bytes().to_vec();
    v.extend(func.to_le_bytes());
    v.extend(p);
    v
  }

  fn build_wmf(records: &[Vec<u8>], placeable: [i16; 4]) -> Vec<u8> {
    let body: Vec<u8> = records.concat();
    let eof = wrec(0, &[]);
    let mut f = Vec::new();
    f.extend(0x9AC6_CDD7u32.to_le_bytes());
    f.extend(0u16.to_le_bytes());
    for v in placeable {
      f.extend(v.to_le_bytes());
    }
    f.extend(1440u16.to_le_bytes());
    f.extend(0u32.to_le_bytes());
    f.extend(0u16.to_le_bytes());
    let total = (f.len() + 18 + body.len() + eof.len()) / 2;
    f.extend(1u16.to_le_bytes());
    f.extend(9u16.to_le_bytes());
    f.extend(0x300u16.to_le_bytes());
    f.extend((total as u32).to_le_bytes());
    f.extend(16u16.to_le_bytes());
    f.extend(0u32.to_le_bytes());
    f.extend(0u16.to_le_bytes());
    f.extend(body);
    f.extend(eof);
    f
  }

  fn erec(typ: u32, payload: &[u8]) -> Vec<u8> {
    let mut p = payload.to_vec();
    while !p.len().is_multiple_of(4) {
      p.push(0);
    }
    let mut v = typ.to_le_bytes().to_vec();
    v.extend(((8 + p.len()) as u32).to_le_bytes());
    v.extend(p);
    v
  }

  pub(crate) fn sample_emf_vector_with_text_and_clip() -> Vec<u8> {
    // IntersectClipRect(5, 5, 195, 95) -> EMR_INTERSECTCLIPRECT (30)
    let mut clip = Vec::new();
    for v in [5i32, 5, 195, 95] {
      clip.extend(v.to_le_bytes());
    }
    // CreateBrushIndirect(0=BS_SOLID, RGB(0x22,0x66,0xaa)) -> EMR_CREATEBRUSHINDIRECT (39)
    let mut brush = Vec::new();
    brush.extend(1u32.to_le_bytes()); // ihBrush = 1
    brush.extend(0u32.to_le_bytes()); // BS_SOLID
    brush.extend(0x00AA_6622u32.to_le_bytes()); // COLORREF (BGR)
    brush.extend(0u32.to_le_bytes());
    // SelectObject(1) -> EMR_SELECTOBJECT (37)
    let select_brush = 1u32.to_le_bytes().to_vec();
    // Rectangle(10, 10, 190, 90) -> EMR_RECTANGLE (43)
    let mut rect = Vec::new();
    for v in [10i32, 10, 190, 90] {
      rect.extend(v.to_le_bytes());
    }
    // ExtTextOutW("OK" at (30, 50)) -> EMR_EXTTEXTOUTW (84)
    let units: [u16; 2] = [b'O' as u16, b'K' as u16];
    let mut text = Vec::new();
    for v in [0i32, 0, 200, 100] {
      text.extend(v.to_le_bytes()); // rclBounds
    }
    text.extend(1u32.to_le_bytes()); // GM_COMPATIBLE
    text.extend(1.0f32.to_le_bytes()); // exScale
    text.extend(1.0f32.to_le_bytes()); // eyScale
    // EmrText header (starts at byte offset 36 of record payload -> 44 from record start)
    text.extend(30i32.to_le_bytes()); // ptlReference.x
    text.extend(50i32.to_le_bytes()); // ptlReference.y
    text.extend((units.len() as u32).to_le_bytes()); // nChars
    text.extend(76u32.to_le_bytes()); // offString (8 rec hdr + 28 pre + 40 EmrText)
    text.extend(0u32.to_le_bytes()); // fOptions
    for v in [0i32, 0, 0, 0] {
      text.extend(v.to_le_bytes()); // rcl
    }
    text.extend(0u32.to_le_bytes()); // offDx
    for u in units {
      text.extend(u.to_le_bytes());
    }

    let records = vec![
      erec(30, &clip),
      erec(39, &brush),
      erec(37, &select_brush),
      erec(43, &rect),
      erec(84, &text),
    ];
    let body: Vec<u8> = records.concat();
    let eof = erec(14, &[0; 12]);
    let total = 88 + body.len() + eof.len();
    let mut h = vec![0u8; 88];
    h[0..4].copy_from_slice(&1u32.to_le_bytes());
    h[4..8].copy_from_slice(&88u32.to_le_bytes());
    for (i, v) in [0i32, 0, 200, 100].iter().enumerate() {
      h[8 + i * 4..12 + i * 4].copy_from_slice(&v.to_le_bytes());
    }
    // Frame in 0.01 mm (50 mm x 25 mm)
    for (i, v) in [0i32, 0, 5000, 2500].iter().enumerate() {
      h[24 + i * 4..28 + i * 4].copy_from_slice(&v.to_le_bytes());
    }
    h[40..44].copy_from_slice(&0x464D_4520u32.to_le_bytes());
    h[44..48].copy_from_slice(&0x0001_0000u32.to_le_bytes());
    h[48..52].copy_from_slice(&(total as u32).to_le_bytes());
    h[52..56].copy_from_slice(&((records.len() + 1) as u32).to_le_bytes());
    h[56..58].copy_from_slice(&4u16.to_le_bytes());
    h[72..76].copy_from_slice(&1000i32.to_le_bytes());
    h[76..80].copy_from_slice(&500i32.to_le_bytes());
    h[80..84].copy_from_slice(&250i32.to_le_bytes());
    h[84..88].copy_from_slice(&125i32.to_le_bytes());
    let mut out = h;
    out.extend(body);
    out.extend(eof);
    out
  }

  pub(crate) fn sample_wmf_single_bitmap() -> Vec<u8> {
    // 2x2 24-bit bottom-up DIB
    let mut dib = Vec::new();
    dib.extend(40u32.to_le_bytes());
    dib.extend(2i32.to_le_bytes());
    dib.extend(2i32.to_le_bytes());
    dib.extend(1u16.to_le_bytes());
    dib.extend(24u16.to_le_bytes());
    dib.extend(0u32.to_le_bytes());
    dib.extend(16u32.to_le_bytes());
    dib.extend(0i32.to_le_bytes());
    dib.extend(0i32.to_le_bytes());
    dib.extend(0u32.to_le_bytes());
    dib.extend(0u32.to_le_bytes());
    dib.extend([255u8, 0, 0, 0, 255, 0, 0, 0]);
    dib.extend([0u8, 0, 255, 255, 255, 255, 0, 0]);

    // META_STRETCHDIB (0x0F43): rop(u32), usage(u16), srcH, srcW, srcY, srcX, dstH, dstW, dstY, dstX, dib
    let mut params = Vec::new();
    params.extend(0x00CC_0020u32.to_le_bytes()); // SRCCOPY
    params.extend(0u16.to_le_bytes());
    for v in [2i16, 2, 0, 0, 100, 100, 0, 0] {
      params.extend(v.to_le_bytes());
    }
    params.extend(dib);
    build_wmf(&[wrec(0x0F43, &params)], [0, 0, 100, 100])
  }

  fn tiny_png() -> Vec<u8> {
    let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([20, 80, 160, 255]));
    let mut out = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(img)
      .write_to(&mut out, ImageFormat::Png)
      .unwrap();
    out.into_inner()
  }

  #[test]
  fn svg_sniffing_admits_utf8_xml_and_rejects_gzip() {
    assert!(is_plain_utf8_svg(br#"<svg xmlns="http://www.w3.org/2000/svg"/>"#));
    assert!(is_plain_utf8_svg(
      b"\xEF\xBB\xBF<?xml version=\"1.0\"?><!-- c --><svg xmlns=\"http://www.w3.org/2000/svg\"/>"
    ));
    assert!(is_plain_utf8_svg(
      br#"<!DOCTYPE svg [<!-- ]> -->]><svg xmlns="http://www.w3.org/2000/svg"/>"#
    ));
    assert!(is_plain_utf8_svg(
      br#"<ns0:svg xmlns:ns0="http://www.w3.org/2000/svg" width="10" height="10"><ns0:rect width="10" height="10"/></ns0:svg>"#
    ));
    assert!(!is_plain_utf8_svg(
      br#"<ns0:svg xmlns:ns0="http://example.invalid/other"/>"#
    ));
    assert!(!is_plain_utf8_svg(&[0x1f, 0x8b, 0x08, 0x00]));
    assert!(!is_plain_utf8_svg(&tiny_png()));

    // Namespace-prefixed `<svg:text>` without outline context triggers text fallback warning.
    let prefixed_text_svg = br#"<svg:svg xmlns:svg="http://www.w3.org/2000/svg" width="20" height="10"><svg:text x="1" y="8">Hi</svg:text><svg:rect width="10" height="10"/></svg:svg>"#;
    let limits = MediaLimits::from_max_asset_bytes(4 * 1024 * 1024);
    let normalized = normalize_imported_media(prefixed_text_svg, None, None, &limits).expect("prefixed svg normalizes");
    assert!(
      normalized.warnings.contains(&"vector_image_partially_normalized"),
      "namespace-prefixed <svg:text> must report partial normalization when outline context is absent: {:?}",
      normalized.warnings
    );
  }

  #[test]
  fn emf_vector_with_text_and_clip_converts_to_outlined_svg_never_png() {
    let visuals = test_preview_visuals();
    let emf = sample_emf_vector_with_text_and_clip();
    assert!(craft_metafile::is_metafile(&emf));
    let limits = MediaLimits::from_max_asset_bytes(4 * 1024 * 1024);
    let normalized = normalize_imported_media(&emf, None, Some(&visuals), &limits).expect("EMF must normalize");
    assert_eq!(normalized.mime, "image/svg+xml");
    assert_eq!(normalized.ext, "svg");
    let svg = std::str::from_utf8(&normalized.bytes).unwrap();
    assert!(svg.contains("<svg"), "{svg}");
    assert!(
      svg.contains("<path"),
      "vector geometry and outlined text must produce <path>: {svg}"
    );
    assert!(
      !svg.contains("<text"),
      "text must be outlined by PreparedPreviewContext: {svg}"
    );
    assert!(!svg.contains("<image"), "pure vector EMF must not be rasterized: {svg}");
  }

  #[test]
  fn single_bitmap_wmf_unwraps_to_png_with_explicit_diagnostic() {
    let wmf = sample_wmf_single_bitmap();
    assert!(craft_metafile::is_metafile(&wmf));
    let limits = MediaLimits::from_max_asset_bytes(4 * 1024 * 1024);
    let normalized = normalize_imported_media(&wmf, None, None, &limits).expect("single-bitmap WMF must unwrap");
    assert_eq!(normalized.mime, "image/png");
    assert_eq!(normalized.ext, "png");
    assert!(normalized.warnings.contains(&"metafile_raster_unwrapped_normalized"));
    assert_eq!(image::guess_format(&normalized.bytes).unwrap(), ImageFormat::Png);
  }

  #[test]
  fn raster_formats_webp_gif_bmp_tiff_normalize_cleanly() {
    let limits = MediaLimits::from_max_asset_bytes(4 * 1024 * 1024);
    let img = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(4, 3, image::Rgba([10, 120, 200, 255])));

    for (fmt, expected_mime, expected_ext) in [
      (ImageFormat::WebP, "image/webp", "webp"),
      (ImageFormat::Gif, "image/gif", "gif"),
      (ImageFormat::Bmp, "image/png", "png"),
      (ImageFormat::Tiff, "image/png", "png"),
    ] {
      let mut buf = Cursor::new(Vec::new());
      img.write_to(&mut buf, fmt).unwrap();
      let res = normalize_imported_media(&buf.into_inner(), None, None, &limits).expect("raster format must normalize");
      assert_eq!(res.mime, expected_mime, "format {fmt:?}");
      assert_eq!(res.ext, expected_ext, "format {fmt:?}");
      assert!(res.warnings.is_empty(), "single-frame {fmt:?} should have no warnings");
    }

    // Multi-frame GIF normalizes to first-frame PNG with animated_image_normalized.
    let mut anim_buf = Vec::new();
    {
      let mut enc = image::codecs::gif::GifEncoder::new(&mut anim_buf);
      let f1 = image::Frame::new(image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, 255])));
      let f2 = image::Frame::new(image::RgbaImage::from_pixel(2, 2, image::Rgba([0, 255, 0, 255])));
      enc.encode_frames([f1, f2]).unwrap();
    }
    let res = normalize_imported_media(&anim_buf, None, None, &limits).expect("animated GIF must normalize");
    assert_eq!(res.mime, "image/png");
    assert_eq!(res.ext, "png");
    assert_eq!(res.warnings, vec!["animated_image_normalized"]);
  }

  #[test]
  fn paired_svg_wins_over_raster_and_blocks_local_file_exfiltration() {
    let visuals = test_preview_visuals();
    let limits = MediaLimits::from_max_asset_bytes(4 * 1024 * 1024);
    let png = tiny_png();
    let temp = tempfile::Builder::new()
      .prefix("myoxus-svg-exfil-")
      .tempdir_in(".")
      .unwrap();
    let secret_path = temp.path().join("secret.png");
    std::fs::write(&secret_path, &png).unwrap();
    let hostile_svg = format!(
      r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="40" height="20"><script>alert(1)</script><rect width="40" height="20" fill="#224466" onload="alert(2)"/><image href="{}" width="10" height="10"/></svg>"##,
      secret_path.canonicalize().unwrap().display()
    );
    let normalized =
      normalize_imported_media(&png, Some(hostile_svg.as_bytes()), Some(&visuals), &limits).expect("SVG must sanitize");
    assert_eq!(normalized.mime, "image/svg+xml");
    assert_eq!(normalized.ext, "svg");
    let out = std::str::from_utf8(&normalized.bytes).unwrap();
    assert!(!out.contains("<script") && !out.contains("onload") && !out.contains("alert"));
    assert!(!out.contains("<image"), "local file href must never be embedded: {out}");
    assert!(out.contains("<path"), "safe vector geometry must survive: {out}");

    // Malformed paired SVG falls back cleanly to valid PNG with diagnostic.
    let fallback = normalize_imported_media(&png, Some(b"<svg><broken"), Some(&visuals), &limits)
      .expect("malformed paired SVG must fall back to valid PNG");
    assert_eq!(fallback.mime, "image/png");
    assert_eq!(fallback.warnings, vec!["vector_image_fallback_normalized"]);
  }

  #[test]
  fn svg_sniff_is_utf8_safe_with_internal_dtd_and_never_hijacks_rasters_as_pict() {
    // Multibyte UTF-8 characters near the prolog must never slice across char boundaries.
    let utf8_prolog =
      "<!-- äöüß € — --><!DOCTYPE svg [<!ENTITY a '1'>]><svg xmlns='http://www.w3.org/2000/svg' width='4' height='4'/>";
    assert!(is_plain_utf8_svg(utf8_prolog.as_bytes()));
    assert!(!is_plain_utf8_svg("äöü<!doc".as_bytes()));

    // Non-SVG namespaces and malformed opening-tag attributes must be rejected while
    // prefixed SVG with quoted `>` in attributes is accepted.
    assert!(!is_plain_utf8_svg(
      br#"<svg xmlns="http://example.invalid/other" width="4" height="4"/>"#
    ));
    assert!(!is_plain_utf8_svg(
      br#"<svg:svg xmlns:svg="http://example.invalid/other" width="4" height="4"/>"#
    ));
    assert!(!is_plain_utf8_svg(br#"<svg / xmlns="http://example.invalid/other"/>"#));
    assert!(is_plain_utf8_svg(
      br#"<ns0:svg title="a>b" xmlns:ns0="http://www.w3.org/2000/svg" width="4" height="4"/>"#
    ));

    // A PNG whose bytes happen to pass PICT heuristics must still normalize as PNG.
    let png = tiny_png();
    let limits = MediaLimits::from_max_asset_bytes(4 * 1024 * 1024);
    let normalized = normalize_imported_media(&png, None, None, &limits).expect("PNG must remain PNG");
    assert_eq!(normalized.mime, "image/png");
    assert!(normalized.warnings.is_empty());
  }

  #[test]
  fn metafile_hairline_empty_clip_and_cropped_bitmap_stay_faithful_svg() {
    use craft_metafile::{Item, LineStyle, Picture, Seg};

    let limits = MediaLimits::from_max_asset_bytes(4 * 1024 * 1024);

    // Hairline stroke (width 0.0) renders with visible positive stroke-width;
    // an item clipped by an empty region is skipped instead of drawn unclipped.
    let pic = Picture {
      width: 100.0,
      height: 50.0,
      items: vec![
        Item::Path {
          segs: vec![Seg::Move(0.0, 10.0), Seg::Line(100.0, 10.0)],
          fill: None,
          even_odd: false,
          stroke: Some(([10, 20, 30, 255], 0.0)),
          line: LineStyle::default(),
          region: None,
          clips: Vec::new(),
        },
        Item::Path {
          segs: vec![Seg::Move(0.0, 20.0), Seg::Line(100.0, 20.0)],
          fill: Some([255, 0, 0, 255]),
          even_odd: false,
          stroke: None,
          line: LineStyle::default(),
          region: Some(Vec::new()),
          clips: Vec::new(),
        },
      ],
      ..Default::default()
    };
    let (svg, _) = emit_metafile_svg(&pic, &limits).expect("emit_metafile_svg");
    assert!(
      svg.contains("stroke-width="),
      "hairline must emit positive stroke-width: {svg}"
    );
    assert!(
      !svg.contains("#ff0000"),
      "item clipped to empty region must be omitted: {svg}"
    );

    // Rotated, inset/cropped, or aspect-mismatched single bitmaps must NOT unwrap into raw PNG.
    assert!(!is_unwrappable_full_frame_bitmap(
      [0.0, 100.0, -100.0, 0.0, 100.0, 0.0],
      2,
      2,
      100.0,
      100.0,
    ));
    assert!(!is_unwrappable_full_frame_bitmap(
      [50.0, 0.0, 0.0, 50.0, 25.0, 25.0],
      2,
      2,
      100.0,
      100.0,
    ));
    assert!(!is_unwrappable_full_frame_bitmap(
      [100.0, 0.0, 0.0, 50.0, 0.0, 0.0],
      2,
      2,
      100.0,
      50.0,
    ));
    assert!(is_unwrappable_full_frame_bitmap(
      [100.0, 0.0, 0.0, 100.0, 0.0, 0.0],
      2,
      2,
      100.0,
      100.0,
    ));
  }
}
