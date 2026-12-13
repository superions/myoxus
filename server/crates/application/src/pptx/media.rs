// SPDX-FileCopyrightText: 2026 Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Bounded media validation, `srcRect` crop baking, and hash-addressed asset construction for PPTX import.

use std::io::Cursor;

use bytes::Bytes;
use image::{DynamicImage, GenericImageView, ImageFormat, ImageReader};
use sha2::{Digest, Sha256};

use crate::mime_policy::{MimeConfidence, detect_mime};
use crate::pptx::raster::{MAX_RASTER_HEIGHT, MAX_RASTER_PIXELS, MAX_RASTER_WIDTH, validate_raster_dimensions};

/// Rejection reasons when validating or normalizing an embedded PPTX picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaReject {
  Unreadable,
  Unsupported,
  TooLarge,
}

/// Validated and optionally cropped image bytes ready for hash-addressed blob storage.
#[derive(Debug, Clone)]
pub struct PreparedMedia {
  pub bytes: Bytes,
  pub mime: &'static str,
  pub ext: &'static str,
  pub width: u32,
  pub height: u32,
}

/// Hash-addressed PPTX import blob scheduled for `BlobService` materialization.
#[derive(Debug, Clone)]
pub struct PptxAsset {
  pub bytes: Bytes,
  pub key: String,
  pub mime: &'static str,
  pub checksum: String,
}

impl PptxAsset {
  pub fn from_bytes(bytes: Bytes, mime: &'static str, ext: &'static str) -> Self {
    let checksum = hex::encode(Sha256::digest(&bytes));
    let key = format!("pptx-import/{checksum}.{ext}");
    Self {
      bytes,
      key,
      mime,
      checksum,
    }
  }
}

/// Returns `true` when an embedded PowerPoint media item is vector/metafile artwork that should
/// go through `vello_cpu` WebP rasterization rather than raw raster upload.
pub fn is_vector_or_metafile_media(file_name: &str, declared_mime: &str, bytes: &[u8]) -> bool {
  let lower_mime = declared_mime.to_ascii_lowercase();
  if lower_mime.contains("svg")
    || lower_mime.contains("emf")
    || lower_mime.contains("wmf")
    || lower_mime.contains("pict")
  {
    return true;
  }
  let lower_name = file_name.to_ascii_lowercase();
  if lower_name.ends_with(".svg")
    || lower_name.ends_with(".emf")
    || lower_name.ends_with(".wmf")
    || lower_name.ends_with(".pict")
  {
    return true;
  }
  // Check raw XML `<svg` header for extensionless SVG parts.
  let prefix = bytes
    .get(..bytes.len().min(512))
    .and_then(|s| std::str::from_utf8(s).ok())
    .unwrap_or_default()
    .trim_start();
  prefix.starts_with("<svg") || (prefix.starts_with("<?xml") && prefix.contains("<svg"))
}

/// Validates and optionally crops an embedded raster picture from a `.pptx`/`.potx` archive.
///
/// - Enforces `max_asset_bytes` and pixel/dimension caps before decoding full RGBA buffers.
/// - Validates MIME through `crate::mime_policy::detect_mime`.
/// - Bakes `srcRect` crops (`[left, top, right, bottom]` fractions) on the server using `image`.
/// - Encodes alpha-bearing cropped assets (and normalized BMP/TIFF inputs) as pure-Rust lossless
///   **WebP (`image/webp`)** so transparency is preserved compactly.
pub fn prepare_picture_media(
  bytes: &[u8],
  file_name: &str,
  declared_mime: &str,
  crop: [f64; 4],
  max_asset_bytes: u64,
) -> Result<PreparedMedia, MediaReject> {
  if bytes.is_empty() {
    return Err(MediaReject::Unreadable);
  }
  if bytes.len() as u64 > max_asset_bytes {
    return Err(MediaReject::TooLarge);
  }

  let detected = detect_mime(bytes, file_name, declared_mime);
  // Require magic-bytes confirmation or an explicitly safe raster MIME; reject SVG/HTML/active payloads.
  let effective_mime = detected.effective_mime.to_ascii_lowercase();
  let canonical = match effective_mime.as_str() {
    "image/png" => Some(("image/png", "png", ImageFormat::Png, true)),
    "image/jpeg" | "image/jpg" => Some(("image/jpeg", "jpg", ImageFormat::Jpeg, true)),
    "image/webp" => Some(("image/webp", "webp", ImageFormat::WebP, true)),
    "image/gif" => Some(("image/gif", "gif", ImageFormat::Gif, true)),
    "image/bmp" | "image/x-ms-bmp" => Some(("image/webp", "webp", ImageFormat::Bmp, false)),
    "image/tiff" => Some(("image/webp", "webp", ImageFormat::Tiff, false)),
    _ => None,
  };
  let Some((pass_mime, pass_ext, format, passthrough_ok)) = canonical else {
    return Err(MediaReject::Unsupported);
  };
  if detected.confidence != MimeConfidence::MagicBytes && matches!(format, ImageFormat::Bmp | ImageFormat::Tiff) {
    return Err(MediaReject::Unsupported);
  }

  let reader = ImageReader::with_format(Cursor::new(bytes), format);
  let (width, height) = reader.into_dimensions().map_err(|_| MediaReject::Unreadable)?;
  validate_raster_dimensions(width, height).map_err(|_| MediaReject::TooLarge)?;

  let needs_crop = has_active_crop(crop);
  if !needs_crop && passthrough_ok {
    return Ok(PreparedMedia {
      bytes: Bytes::copy_from_slice(bytes),
      mime: pass_mime,
      ext: pass_ext,
      width,
      height,
    });
  }

  let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
  let mut limits = image::Limits::default();
  limits.max_image_width = Some(MAX_RASTER_WIDTH);
  limits.max_image_height = Some(MAX_RASTER_HEIGHT);
  limits.max_alloc = Some(MAX_RASTER_PIXELS.saturating_mul(8));
  reader.limits(limits);
  let decoded = reader.decode().map_err(|_| MediaReject::Unreadable)?;

  let processed = if needs_crop { crop_image(decoded, crop) } else { decoded };
  let (out_w, out_h) = processed.dimensions();
  validate_raster_dimensions(out_w, out_h).map_err(|_| MediaReject::TooLarge)?;

  let has_alpha = processed.color().has_alpha();
  let (encoded, out_mime, out_ext) = if has_alpha || format != ImageFormat::Jpeg {
    let mut out = Vec::new();
    processed
      .to_rgba8()
      .write_to(&mut Cursor::new(&mut out), ImageFormat::WebP)
      .map_err(|_| MediaReject::Unreadable)?;
    (out, "image/webp", "webp")
  } else {
    let mut out = Vec::new();
    processed
      .to_rgb8()
      .write_to(&mut Cursor::new(&mut out), ImageFormat::Jpeg)
      .map_err(|_| MediaReject::Unreadable)?;
    (out, "image/jpeg", "jpg")
  };

  if encoded.len() as u64 > max_asset_bytes {
    return Err(MediaReject::TooLarge);
  }

  Ok(PreparedMedia {
    bytes: Bytes::from(encoded),
    mime: out_mime,
    ext: out_ext,
    width: out_w,
    height: out_h,
  })
}

pub fn has_active_crop(crop: [f64; 4]) -> bool {
  crop.iter().any(|v| v.is_finite() && *v > 1e-4)
}

fn crop_image(img: DynamicImage, crop: [f64; 4]) -> DynamicImage {
  let (w, h) = img.dimensions();
  if w <= 1 || h <= 1 {
    return img;
  }
  let left = crop[0].clamp(0.0, 0.99);
  let top = crop[1].clamp(0.0, 0.99);
  let right = crop[2].clamp(0.0, 0.99 - left);
  let bottom = crop[3].clamp(0.0, 0.99 - top);

  let x = ((f64::from(w) * left).round() as u32).min(w.saturating_sub(1));
  let y = ((f64::from(h) * top).round() as u32).min(h.saturating_sub(1));
  let max_w = w.saturating_sub(x).max(1);
  let max_h = h.saturating_sub(y).max(1);
  let crop_w = ((f64::from(w) * (1.0 - left - right)).round() as u32).clamp(1, max_w);
  let crop_h = ((f64::from(h) * (1.0 - top - bottom)).round() as u32).clamp(1, max_h);

  img.crop_imm(x, y, crop_w, crop_h)
}

/// Permits only web (`http`, `https`) and `mailto` hyperlinks without embedded credentials.
pub fn safe_hyperlink_url(raw: &str) -> Option<String> {
  let trimmed = raw.trim();
  let parsed = url::Url::parse(trimmed).ok()?;
  match parsed.scheme() {
    "http" | "https" => {
      if parsed.username().is_empty() && parsed.password().is_none() {
        Some(parsed.to_string())
      } else {
        None
      }
    }
    "mailto" => Some(parsed.to_string()),
    _ => None,
  }
}
