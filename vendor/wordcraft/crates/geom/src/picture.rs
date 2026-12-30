//! Decoding a picture within a memory budget. Every crate that decodes a document's or the
//! clipboard's pictures goes through [`probe`] (or [`probe_dib`]): the header gives the format and
//! size, and the decode is refused before anything is allocated when its peak would pass the
//! budget. The peak counts what a decoder holds beside its output (a progressive JPEG's
//! coefficients, #3644), and a picture whose decoder can't be held to a budget is not decoded at
//! all (a TIFF with JPEG strips, #3645).

use std::borrow::Cow;
use std::io::Cursor;

use image::{DynamicImage, ImageDecoder, ImageError, ImageFormat, ImageReader, Limits};

/// Why a picture isn't decoded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Not a raster picture WordCraft decodes (a metafile, SVG or other bytes).
    NotAPicture,
    /// A kind of picture that is never decoded, because its decoder can't be held to a budget.
    Unsupported(&'static str),
    /// Decoding would exceed the memory budget or size arithmetic overflowed.
    TooLarge { width: u32, height: u32 },
    /// The header or data is damaged, or the decoder rejects the input.
    Broken(String),
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refusal::NotAPicture => f.write_str("not a supported picture (PNG, JPEG, GIF, WebP, BMP or TIFF)"),
            Refusal::Unsupported(what) => f.write_str(what),
            Refusal::TooLarge { width, height } => write!(f, "the picture is too large ({width} × {height} pixels)"),
            Refusal::Broken(why) => write!(f, "the picture is damaged ({why})"),
        }
    }
}

impl std::error::Error for Refusal {}

fn broken(e: impl std::fmt::Display) -> Refusal {
    Refusal::Broken(e.to_string())
}

fn supported_format(format: ImageFormat) -> Option<ImageFormat> {
    match format {
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Gif | ImageFormat::WebP | ImageFormat::Bmp | ImageFormat::Tiff => Some(format),
        _ => None,
    }
}

fn image_limits(max_width: Option<u32>, max_height: Option<u32>, max_bytes: u64) -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = max_width;
    limits.max_image_height = max_height;
    limits.max_alloc = Some(max_bytes);
    limits
}

/// Encode `img` as PNG via `image`.
pub fn encode_png(img: &DynamicImage) -> Result<Vec<u8>, String> {
    encode_format(img, ImageFormat::Png)
}

/// Encode `img` in `format` via `image`.
pub fn encode_format(img: &DynamicImage, format: ImageFormat) -> Result<Vec<u8>, String> {
    if supported_format(format).is_none() {
        return Err(format!("unsupported format: {format:?}"));
    }
    let mut out = Vec::new();
    img.write_to(&mut Cursor::new(&mut out), format).map_err(|e| e.to_string())?;
    Ok(out)
}

/// Decode a raster image from memory using `image` with default limits.
pub fn decode_memory(bytes: &[u8]) -> Result<DynamicImage, Refusal> {
    let format = guess_format(bytes).ok_or(Refusal::NotAPicture)?;
    if format == ImageFormat::Tiff && !tiff_compression(bytes).is_some_and(|c| TIFF_COMPRESSIONS.contains(&c)) {
        return Err(Refusal::Unsupported("TIFF pictures with JPEG or an unknown compression can't be read"));
    }
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(image_limits(None, None, crate::MAX_DECODED_BYTES));
    reader.decode().map_err(broken)
}

/// Encode tightly-packed RGB8 pixels as JPEG at `quality` (1..=100) via `image`.
pub fn encode_jpeg(rgb: &[u8], width: u32, height: u32, quality: u8) -> Result<Vec<u8>, String> {
    let expected = usize::try_from(width)
        .ok()
        .and_then(|w| usize::try_from(height).ok().and_then(|h| w.checked_mul(h)?.checked_mul(3)));
    if expected != Some(rgb.len()) {
        return Err("RGB buffer size mismatch".into());
    }
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality.clamp(1, 100))
        .encode(rgb, width, height, image::ExtendedColorType::Rgb8)
        .map_err(|e| e.to_string())?;
    Ok(out)
}

/// Read `(width, height)` from a raster image header without decoding pixels.
pub fn dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let format = guess_format(bytes)?;
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(image_limits(None, None, crate::MAX_DECODED_BYTES));
    reader.into_dimensions().ok().filter(|&(w, h)| w > 0 && h > 0)
}

/// Guess the raster [`ImageFormat`] from magic bytes.
pub fn guess_format(bytes: &[u8]) -> Option<ImageFormat> {
    image::guess_format(bytes).ok().and_then(supported_format)
}

/// Whether a raster picture's header indicates an alpha channel.
pub fn header_has_alpha(bytes: &[u8]) -> bool {
    probe(bytes).is_ok_and(|p| p.has_alpha())
}

/// What a picture's header says: its format, its size and the memory decoding it takes. Reading
/// it allocates no pixels.
#[derive(Clone, Debug)]
pub struct Probe<'a> {
    bytes: Cow<'a, [u8]>,
    pub format: ImageFormat,
    pub width: u32,
    pub height: u32,
    peak: u64,
    alpha: bool,
}

/// TIFF compressions decoded within the caller's limits: none, CCITT Group 4, LZW, Deflate (both
/// codes) and `PackBits`. The `tiff` crate decodes a JPEG strip (7) with a decoder of its own and
/// default limits, whatever size the TIFF declares, so such a TIFF is not decoded (#3645).
const TIFF_COMPRESSIONS: [u16; 6] = [1, 4, 5, 8, 32946, 32773];

/// Read a picture's header: PNG, JPEG, GIF, WebP, BMP or TIFF.
///
/// # Errors
///
/// Returns `Refusal::NotAPicture` for an unsupported format, `Refusal::Unsupported` for a TIFF
/// whose compression cannot be read or budgeted (including truncation that prevents reading
/// its compression metadata), `Refusal::TooLarge`
/// on size arithmetic overflow, and `Refusal::Broken` for other header or inspection errors,
/// including TIFF errors after compression metadata is accepted.
pub fn probe(bytes: &[u8]) -> Result<Probe<'_>, Refusal> {
    let format = guess_format(bytes).ok_or(Refusal::NotAPicture)?;
    if format == ImageFormat::Tiff && !tiff_compression(bytes).is_some_and(|c| TIFF_COMPRESSIONS.contains(&c)) {
        return Err(Refusal::Unsupported("TIFF pictures with JPEG or an unknown compression can't be read"));
    }
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(image_limits(None, None, crate::MAX_DECODED_BYTES));
    let decoder = reader.into_decoder().map_err(|e| match e {
        ImageError::Limits(_) => Refusal::TooLarge { width: 0, height: 0 },
        other => broken(other),
    })?;
    let (width, height) = decoder.dimensions();
    let color = decoder.color_type();
    let native = u64::from(color.bytes_per_pixel().max(1));
    let alpha = color.has_alpha();
    let held = if format == ImageFormat::Jpeg { jpeg_worst_case_coefficients(bytes) } else { 0 };
    let (width, height, peak) = sized(width, height, native, held)?;
    Ok(Probe { bytes: Cow::Borrowed(bytes), format, width, height, peak, alpha })
}

/// Read a DIB's header: a BMP without its 14-byte file header, as the Windows clipboard holds
/// one (`CF_DIB`, `CF_DIBV5`).
///
/// # Errors
///
/// Returns `Refusal::Broken` for an invalid DIB header and `Refusal::TooLarge` on size arithmetic
/// overflow.
pub fn probe_dib(dib: Vec<u8>) -> Result<Probe<'static>, Refusal> {
    let bmp = dib_to_bmp(&dib)?;
    let mut reader = ImageReader::with_format(Cursor::new(&bmp), ImageFormat::Bmp);
    reader.limits(image_limits(None, None, crate::MAX_DECODED_BYTES));
    let decoder = reader.into_decoder().map_err(|e| match e {
        ImageError::Limits(_) => {
            let (width, height) = dib_header_dims(&dib).unwrap_or((0, 0));
            Refusal::TooLarge { width, height }
        }
        other => broken(other),
    })?;
    let (width, height) = decoder.dimensions();
    let color = decoder.color_type();
    drop(decoder);
    let native = u64::from(color.bytes_per_pixel().max(1));
    let alpha = color.has_alpha();
    let (width, height, peak) = sized(width, height, native, 0)?;
    Ok(Probe { bytes: Cow::Owned(bmp), format: ImageFormat::Bmp, width, height, peak, alpha })
}

/// Wrap a raw DIB (`BITMAPCOREHEADER` or `BITMAPINFOHEADER`+) with a 14-byte `BITMAPFILEHEADER`.
fn dib_to_bmp(dib: &[u8]) -> Result<Vec<u8>, Refusal> {
    let bi_size = dib
        .get(0..4)
        .and_then(|s| <[u8; 4]>::try_from(s).ok())
        .map(u32::from_le_bytes)
        .ok_or_else(|| Refusal::Broken("its DIB header is truncated".into()))?;
    if bi_size != 12 && !(40..=1024).contains(&bi_size) {
        return Err(Refusal::Broken("its DIB header can't be read".into()));
    }
    let bpp = if bi_size == 12 {
        dib.get(10..12).and_then(|s| <[u8; 2]>::try_from(s).ok()).map(u16::from_le_bytes).unwrap_or(0)
    } else {
        dib.get(14..16).and_then(|s| <[u8; 2]>::try_from(s).ok()).map(u16::from_le_bytes).unwrap_or(0)
    };
    let clr_used = if bi_size >= 40 {
        dib.get(32..36).and_then(|s| <[u8; 4]>::try_from(s).ok()).map(u32::from_le_bytes).unwrap_or(0)
    } else {
        0
    };
    let palette_entries = if clr_used > 0 {
        clr_used.min(256)
    } else if bpp > 0 && bpp <= 8 {
        1u32.checked_shl(u32::from(bpp)).unwrap_or(0)
    } else {
        0
    };
    let entry_size = if bi_size == 12 { 3u32 } else { 4u32 };
    let pixel_offset = 14u32
        .checked_add(bi_size)
        .and_then(|v| v.checked_add(palette_entries.saturating_mul(entry_size)))
        .ok_or_else(|| {
            let (width, height) = dib_header_dims(dib).unwrap_or((0, 0));
            Refusal::TooLarge { width, height }
        })?;
    let total_len = 14usize.checked_add(dib.len()).and_then(|v| u32::try_from(v).ok()).ok_or_else(|| {
        let (width, height) = dib_header_dims(dib).unwrap_or((0, 0));
        Refusal::TooLarge { width, height }
    })?;
    let mut bmp = Vec::with_capacity(14 + dib.len());
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&total_len.to_le_bytes());
    bmp.extend_from_slice(&0u32.to_le_bytes());
    bmp.extend_from_slice(&pixel_offset.to_le_bytes());
    bmp.extend_from_slice(dib);
    Ok(bmp)
}

fn dib_header_dims(dib: &[u8]) -> Option<(u32, u32)> {
    let bi_size = u32::from_le_bytes(dib.get(0..4)?.try_into().ok()?);
    if bi_size == 12 {
        let w = u16::from_le_bytes(dib.get(4..6)?.try_into().ok()?);
        let h = u16::from_le_bytes(dib.get(6..8)?.try_into().ok()?);
        Some((u32::from(w), u32::from(h)))
    } else if bi_size >= 40 {
        let w = i32::from_le_bytes(dib.get(4..8)?.try_into().ok()?);
        let h = i32::from_le_bytes(dib.get(8..12)?.try_into().ok()?);
        Some((u32::try_from(w).ok()?, h.unsigned_abs()))
    } else {
        None
    }
}

/// A `width` × `height` picture of `native` bytes a pixel, with its peak (see [`peak_bytes`]).
fn sized(width: u32, height: u32, native: u64, held: u64) -> Result<(u32, u32, u64), Refusal> {
    if width == 0 || height == 0 {
        return Err(Refusal::Broken("it has no pixels".into()));
    }
    let peak = peak_bytes(width, height, native, held).ok_or(Refusal::TooLarge { width, height })?;
    Ok((width, height, peak))
}

impl Probe<'_> {
    /// Bytes decoding takes at its peak.
    pub fn peak_bytes(&self) -> u64 {
        self.peak
    }

    /// Whether the picture has transparency, from its header.
    pub fn has_alpha(&self) -> bool {
        self.alpha
    }

    /// Whether decoding fits `budget` bytes.
    pub fn fits(&self, budget: u64) -> bool {
        self.peak <= budget
    }

    /// Decode, refused before anything is allocated when the peak would pass `budget` bytes. The
    /// decoder is held to the header's size and to `budget` as well.
    ///
    /// # Errors
    ///
    /// Returns `Refusal::TooLarge` when the picture does not fit `budget` or the decoder
    /// exceeds its limits, and `Refusal::Broken` for other decoding errors.
    pub fn decode(&self, budget: u64) -> Result<DynamicImage, Refusal> {
        if !self.fits(budget) {
            return Err(Refusal::TooLarge { width: self.width, height: self.height });
        }
        let mut reader = ImageReader::with_format(Cursor::new(&*self.bytes), self.format);
        reader.limits(image_limits(Some(self.width), Some(self.height), budget));
        reader.decode().map_err(|e| match e {
            ImageError::Limits(_) => Refusal::TooLarge { width: self.width, height: self.height },
            other => broken(other),
        })
    }
}

/// [`probe`], then [`Probe::decode`] within `budget` bytes.
///
/// # Errors
///
/// Returns the probing or decoding `Refusal`; see [`probe`] and [`Probe::decode`].
pub fn decode(bytes: &[u8], budget: u64) -> Result<DynamicImage, Refusal> {
    probe(bytes)?.decode(budget)
}

/// Why a picture can't be drawn, as strict export reports it (#6005).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrawFailure {
    /// A picture format we know, but it doesn't decode (damaged, truncated, too large).
    Undecodable,
    /// Bytes that are not a picture format we draw.
    UnsupportedFormat,
}

impl DrawFailure {
    /// The words reports use.
    pub fn label(self) -> &'static str {
        match self {
            DrawFailure::Undecodable => "undecodable",
            DrawFailure::UnsupportedFormat => "unsupported format",
        }
    }
}

impl From<&Refusal> for DrawFailure {
    fn from(r: &Refusal) -> Self {
        match r {
            Refusal::NotAPicture | Refusal::Unsupported(_) => DrawFailure::UnsupportedFormat,
            Refusal::TooLarge { .. } | Refusal::Broken(_) => DrawFailure::Undecodable,
        }
    }
}

/// Decode a raster picture for drawing: the one decision the PDF export, the raster renderer and
/// strict export's check all take. The decoder is held to `max_side` pixels a side and the header
/// is charged against `budget` bytes before anything is allocated. A picture with no pixels or a
/// side past `max_side` is refused.
pub fn decode_for_drawing(bytes: &[u8], budget: u64, max_side: u32) -> Result<DynamicImage, Refusal> {
    let p = probe(bytes)?;
    if p.width > max_side || p.height > max_side {
        return Err(Refusal::Broken("it has no pixels or a side past the limit".into()));
    }
    if !p.fits(budget) {
        return Err(Refusal::TooLarge { width: p.width, height: p.height });
    }
    let mut reader = ImageReader::with_format(Cursor::new(bytes), p.format);
    reader.limits(image_limits(Some(max_side), Some(max_side), budget));
    let img = reader.decode().map_err(|e| match e {
        ImageError::Limits(_) => Refusal::TooLarge { width: p.width, height: p.height },
        other => broken(other),
    })?;
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 || w > max_side || h > max_side {
        return Err(Refusal::Broken("it has no pixels or a side past the limit".into()));
    }
    Ok(img)
}

/// Largest page-background picture the page raster draws, in pixels (hostile files).
pub const MAX_BACKGROUND_PIXELS: u64 = 64 * 1024 * 1024;

/// The pixel size of a page-background picture the page raster draws (Design > Page Color > Fill
/// Effects), or None when it leaves the background out: not a raster picture it can read (a
/// metafile is not) or one with no pixels or more than [`MAX_BACKGROUND_PIXELS`]. The raster and
/// the strict check both ask this, so they can't drift.
pub fn background_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let (w, h) = dimensions(bytes)?;
    (w > 0 && h > 0 && u64::from(w) * u64::from(h) <= MAX_BACKGROUND_PIXELS).then_some((w, h))
}

/// Whether a raster picture decodes for drawing, by the rule the exporters use ([`probe`] within
/// [`crate::MAX_DECODED_BYTES`], then [`decode_for_drawing`] with `max_side`).
pub fn check_for_drawing(bytes: &[u8], max_side: u32) -> Result<(), DrawFailure> {
    let fail = |r: Refusal| DrawFailure::from(&r);
    if !probe(bytes).map_err(fail)?.fits(crate::MAX_DECODED_BYTES) {
        return Err(DrawFailure::Undecodable);
    }
    decode_for_drawing(bytes, crate::MAX_DECODED_BYTES, max_side).map(|_| ()).map_err(fail)
}

/// Bytes decoding a `width` × `height` picture holds at its peak: the decoder's output (`native`
/// bytes a pixel) beside what the decoder keeps while it decodes (`held`), then the output beside
/// its RGBA8 conversion, then that beside a premultiplied copy. None on overflow.
fn peak_bytes(width: u32, height: u32, native: u64, held: u64) -> Option<u64> {
    let pixels = u64::from(width).checked_mul(u64::from(height))?;
    let decoding = pixels.checked_mul(native)?.checked_add(held)?;
    let converting = pixels.checked_mul(native.checked_add(4)?)?;
    let premultiplying = pixels.checked_mul(8)?;
    Some(decoding.max(converting).max(premultiplying))
}

/// Estimate coefficient memory held by a progressive JPEG (SOF2), 0 for baseline JPEGs (#3644).
fn jpeg_worst_case_coefficients(bytes: &[u8]) -> u64 {
    let mut i = 2usize;
    if !bytes.starts_with(&[0xFF, 0xD8]) {
        return 0;
    }
    while i + 3 < bytes.len() {
        while i < bytes.len() && bytes[i] != 0xFF {
            i += 1;
        }
        while i < bytes.len() && bytes[i] == 0xFF {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let marker = bytes[i];
        i += 1;
        if marker == 0xD9 || marker == 0xDA {
            break;
        }
        if matches!(marker, 0x00 | 0x01 | 0xD0..=0xD8) {
            continue;
        }
        let Some(len_bytes) = bytes.get(i..i + 2) else { break };
        let seg_len = usize::from(u16::from_be_bytes([len_bytes[0], len_bytes[1]]));
        if seg_len < 2 || i + seg_len > bytes.len() {
            break;
        }
        if marker == 0xC2 && seg_len >= 8 {
            let h = u64::from(u16::from_be_bytes([bytes[i + 3], bytes[i + 4]]));
            let w = u64::from(u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]));
            let comps = u64::from(bytes[i + 7].clamp(1, 4));
            return w.saturating_mul(h).saturating_mul(comps).saturating_mul(2);
        }
        i += seg_len;
    }
    0
}

/// The compression of a classic TIFF's first image (the one the image crate decodes): 1 when the
/// tag is missing. None when the header can't be read, or when the tag appears more than once:
/// the decoder keeps the last copy, so a harmless first one must not hide a JPEG one after it.
fn tiff_compression(bytes: &[u8]) -> Option<u16> {
    if bytes.len() < 8 {
        return None;
    }
    let le = match &bytes[..4] {
        b"II*\0" => true,
        b"MM\0*" => false,
        _ => return None,
    };
    let read_u16 = |off: usize| -> Option<u16> {
        let s: [u8; 2] = bytes.get(off..off + 2)?.try_into().ok()?;
        Some(if le { u16::from_le_bytes(s) } else { u16::from_be_bytes(s) })
    };
    let read_u32 = |off: usize| -> Option<u32> {
        let s: [u8; 4] = bytes.get(off..off + 4)?.try_into().ok()?;
        Some(if le { u32::from_le_bytes(s) } else { u32::from_be_bytes(s) })
    };
    let ifd0 = usize::try_from(read_u32(4)?).ok()?;
    let count = usize::from(read_u16(ifd0)?).min(4096);
    let mut found: Option<u16> = None;
    for idx in 0..count {
        let entry = ifd0.checked_add(2)?.checked_add(idx.checked_mul(12)?)?;
        let tag = read_u16(entry)?;
        if tag == 259 {
            if found.is_some() {
                return None;
            }
            let ty = read_u16(entry + 2)?;
            let val_count = read_u32(entry + 4)?;
            if ty != 3 || val_count != 1 {
                return None;
            }
            found = Some(read_u16(entry + 8)?);
        }
    }
    Some(found.unwrap_or(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drawing_check_tells_unsupported_from_undecodable() {
        let png = encode_png(&DynamicImage::ImageRgba8(image::RgbaImage::new(4, 4))).unwrap();
        assert_eq!(check_for_drawing(&png, 100), Ok(()));
        assert_eq!(check_for_drawing(b"junk", 100), Err(DrawFailure::UnsupportedFormat));
        assert_eq!(check_for_drawing(&png[..png.len() - 20], 100), Err(DrawFailure::Undecodable));
    }
}
