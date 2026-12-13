//! Legacy PowerPoint 97–2003 import (`.ppt`, `.pot`, `.pps`), written from Microsoft's public
//! Open Specifications: [MS-PPT] (the presentation records) and [MS-ODRAW] (the shapes and
//! pictures), on `craft-cfb` for the compound file ([MS-CFB]).
//!
//! [`import`] reads a presentation leniently into a [`craft_pptx::Presentation`]: unknown records
//! are skipped, damaged ones are left out, and every size, count and depth is bounded. The caller's
//! [`Defaults`] supply each master's layouts and placeholders, which the file's masters then
//! place and style. There is no `.ppt` writer.
//!
//! PowerPoint 95 files (a different record framing, learned from files PowerPoint 95 wrote) read
//! as far as their slide size, masters with their colour schemes, backgrounds, placeholder boxes
//! and text styles, and slides with their order, master, layout type, background, placeholders
//! and text boxes with formatted, anchored text, shapes and lines with their fill, line and
//! shadow, freeforms, groups and pictures, and their notes. Older formats aren't read: a compound
//! file in neither framing is refused as too old when its current user record has neither of
//! [MS-PPT]'s tokens and it has no edit record, and a file that isn't a compound file is not a
//! presentation.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeExamples;

mod blip;
mod convert;
mod doc;
mod draw;
mod geom;
mod ppt95;
mod record;
mod text;

use craft_cfb::{CompoundFile, Error as CfbError};
use craft_pptx::{Defaults, Presentation};

/// Name of the stream holding the presentation.
const DOCUMENT_STREAM: &str = "PowerPoint Document";

#[derive(Debug, thiserror::Error)]
pub enum PptError {
    #[error("not a PowerPoint 95 or 97-2003 presentation")]
    NotPpt,
    #[error("the presentation is password-protected")]
    Encrypted,
    #[error("the presentation is in a PowerPoint format older than PowerPoint 95")]
    TooOld,
    #[error("the presentation exceeds resource limits: {0}")]
    TooLarge(String),
    #[error("the presentation is damaged: {0}")]
    Damaged(String),
}

/// Resource limits enforced by [`import_checked_with_limits`].
///
/// Server deployments should use [`PptLimits::server`] to bound stream reads,
/// metafile inflation, slide/master counts, and shape trees fail-closed before
/// expensive conversion work runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PptLimits {
    pub max_file_bytes: usize,
    pub max_stream_bytes: usize,
    pub max_single_blip_bytes: usize,
    pub max_total_inflated_bytes: usize,
    pub max_slides: usize,
    pub max_masters: usize,
    pub max_shapes_per_slide: usize,
    pub max_total_shapes: usize,
}

impl PptLimits {
    /// Strict server-safe bounds matching Myoxus single-deck import budgets.
    pub const fn server() -> Self {
        Self {
            max_file_bytes: 100 * 1024 * 1024,
            max_stream_bytes: 64 * 1024 * 1024,
            max_single_blip_bytes: 16 * 1024 * 1024,
            max_total_inflated_bytes: 64 * 1024 * 1024,
            max_slides: 200,
            max_masters: 64,
            max_shapes_per_slide: 2_000,
            max_total_shapes: 15_000,
        }
    }
}

/// Does this look like a PowerPoint 95 or 97–2003 file (a compound file with a `PowerPoint
/// Document` stream)?
pub fn sniff(bytes: &[u8]) -> bool {
    craft_cfb::sniff(bytes) && CompoundFile::open(bytes).is_ok_and(|f| f.has_stream(DOCUMENT_STREAM))
}

/// Fast encryption check for PowerPoint 97–2003 binary files without converting slides or media.
pub fn is_encrypted(bytes: &[u8]) -> bool {
    if !craft_cfb::sniff(bytes) {
        return false;
    }
    let limits = craft_cfb::Limits { max_stream_size: 64 * 1024 * 1024, ..Default::default() };
    let Ok(file) = CompoundFile::open_with(bytes, limits) else {
        return false;
    };
    if !file.has_stream(DOCUMENT_STREAM) {
        return false;
    }
    let cap = (bytes.len() as u64).min(64 * 1024 * 1024);
    let current_user = file.read_path_capped("Current User", cap.min(64 * 1024)).unwrap_or_default();
    let stream = file.read_path_capped(DOCUMENT_STREAM, cap).unwrap_or_default();
    if ppt95::document(&stream).is_some() {
        return false;
    }
    doc::is_encrypted_streams(&current_user, &stream)
}

/// Read a `.ppt` / `.pot` / `.pps` file. `defaults` gives the master each of the file's masters
/// starts from, and the one used when the file has none it can read.
pub fn import(bytes: &[u8], defaults: &dyn Defaults) -> Result<Presentation, PptError> {
    import_checked(bytes, defaults).map(|(p, _)| p)
}

/// [`import`], plus the slides the file lists but whose objects couldn't be found, so they are not
/// in the presentation; for a PowerPoint 95 file, the slides its DocumentAtom counts past those it
/// holds, by position.
pub fn import_checked(bytes: &[u8], defaults: &dyn Defaults) -> Result<(Presentation, Vec<String>), PptError> {
    let file = CompoundFile::open(bytes).map_err(|e| match e {
        CfbError::NotCfb => PptError::NotPpt,
        other => PptError::Damaged(other.to_string()),
    })?;
    // No stream is longer than the file holding it: a larger stated size is damage, refused
    // before anything is allocated for it.
    let cap = bytes.len() as u64;
    let stream = file.read_path_capped(DOCUMENT_STREAM, cap).map_err(|e| match e {
        CfbError::NotFound(_) => PptError::NotPpt,
        other => PptError::Damaged(other.to_string()),
    })?;
    // PowerPoint 95 writes one tree of 16-byte-header records; anything else takes the
    // PowerPoint 97 path, which refuses older formats as too old.
    if let Some(document) = ppt95::document(&stream) {
        let p = ppt95::convert(&document, defaults);
        let lost = ppt95::lost(&document);
        return Ok((p, lost));
    }
    let current_user = file.read_path_capped("Current User", cap).unwrap_or_default();
    // A damaged or missing picture stream costs the pictures, not the presentation.
    let pictures = file.read_path_capped("Pictures", cap).unwrap_or_default();
    let d = doc::read(&current_user, &stream)?;
    Ok((convert::convert(&d, &pictures, defaults), d.lost.clone()))
}

/// [`import_checked`], enforcing strict server-side [`PptLimits`] fail-closed before expensive
/// slide, shape, or metafile-inflation work runs.
pub fn import_checked_with_limits(bytes: &[u8], defaults: &dyn Defaults, limits: &PptLimits) -> Result<(Presentation, Vec<String>), PptError> {
    if bytes.len() > limits.max_file_bytes {
        return Err(PptError::TooLarge(format!("file size {} exceeds limit {}", bytes.len(), limits.max_file_bytes)));
    }
    let cfb_limits = craft_cfb::Limits { max_stream_size: limits.max_stream_bytes as u64, ..Default::default() };
    let file = CompoundFile::open_with(bytes, cfb_limits).map_err(|e| match e {
        CfbError::NotCfb => PptError::NotPpt,
        CfbError::LimitExceeded(s) => PptError::TooLarge(s),
        other => PptError::Damaged(other.to_string()),
    })?;
    let cap = (bytes.len() as u64).min(limits.max_stream_bytes as u64);
    let stream = file.read_path_capped(DOCUMENT_STREAM, cap).map_err(|e| match e {
        CfbError::NotFound(_) => PptError::NotPpt,
        CfbError::LimitExceeded(s) => PptError::TooLarge(s),
        other => PptError::Damaged(other.to_string()),
    })?;
    if let Some(document) = ppt95::document(&stream) {
        let p = ppt95::convert_with_limits(&document, defaults, limits)?;
        let lost = ppt95::lost_with_limit(&document, limits.max_slides);
        return Ok((p, lost));
    }
    let current_user = match file.read_path_capped("Current User", cap) {
        Ok(b) => b,
        Err(CfbError::LimitExceeded(s)) => return Err(PptError::TooLarge(s)),
        Err(_) => Vec::new(),
    };
    let pictures = match file.read_path_capped("Pictures", cap) {
        Ok(b) => b,
        Err(CfbError::LimitExceeded(s)) => return Err(PptError::TooLarge(s)),
        Err(_) => Vec::new(),
    };
    let d = doc::read_with_limits(&current_user, &stream, Some(limits))?;
    let pres = convert::convert_with_limits(&d, &pictures, defaults, Some(limits))?;
    Ok((pres, d.lost.clone()))
}

#[cfg(test)]
mod tests;
