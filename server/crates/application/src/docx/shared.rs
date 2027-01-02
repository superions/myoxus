// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Shared Office reading, zeroized password unlock, SVG sanitization, and
//! server font-catalog helpers shared between `application::docx` (Page import/export)
//! and `application::text_doc` (native collaborative Text documents).

use std::borrow::Cow;
use std::io::{Read, Seek};

use myoxus_domain::text_doc::TextDocPackageFlavor;
use zeroize::Zeroizing;

use super::vector_media::{MediaReject, PreviewVisuals};
use super::{ImportError, OfficeImportFormat};

/// Bounded resource limits for reading Office documents into [`craft_wordmodel::Document`].
#[derive(Debug, Clone, Copy)]
pub(crate) struct SharedOfficeLimits {
  pub max_part_bytes: u64,
  pub max_total_bytes: u64,
  pub max_xml_elements: usize,
  pub max_blocks: usize,
}

impl SharedOfficeLimits {
  /// Standard single-file import limits (`<= 100 MiB` package, `64 MiB` part, `192 MiB` total, `100k` blocks).
  pub(crate) const IMPORT: Self = Self {
    max_part_bytes: 64 * 1024 * 1024,
    max_total_bytes: 192 * 1024 * 1024,
    max_xml_elements: 2_000_000,
    max_blocks: 100_000,
  };
}

/// Maximum number of ZIP central-directory entries scanned during OOXML inspection.
const MAX_OOXML_INSPECT_ENTRIES: u64 = 20_000;
/// Maximum `[Content_Types].xml` bytes read during OOXML inspection.
pub(crate) const MAX_CONTENT_TYPES_INSPECT_BYTES: u64 = 256 * 1024;
/// Maximum `.rels` bytes read during OOXML inspection (large hyperlink/image docs easily exceed 64 KiB).
pub(crate) const MAX_RELS_INSPECT_BYTES: u64 = 1024 * 1024;
/// Maximum `word/settings.xml` bytes read during pre-parse inspection.
const MAX_SETTINGS_INSPECT_BYTES: u64 = 512 * 1024;
/// Maximum table columns considered when estimating expanded cell work during block-cap checks.
pub(crate) const MAX_IMPORT_TABLE_COLS: usize = 63;

/// WordprocessingML main-part classification derived from `[Content_Types].xml`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WordContentTypesKind {
  None,
  Document,
  MacroDocument,
  Template,
  MacroTemplate,
}

/// Structural classification of an OOXML WordprocessingML ZIP container.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OoxmlWordInspection {
  pub flavor: TextDocPackageFlavor,
  pub has_vba_project: bool,
  pub has_digital_signature: bool,
  pub has_write_protection: bool,
  pub has_mail_merge: bool,
  pub has_comments_part: bool,
}

/// Decode bounded XML bytes supporting UTF-8 as well as UTF-16LE/BE (with or
/// without BOM), as permitted by ECMA-376 Part 2 §9.1.4 and XML 1.0.
pub(crate) fn decode_xml_bytes_lossy(bytes: &[u8]) -> Cow<'_, str> {
  if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
    let units: Vec<u16> = rest
      .as_chunks::<2>()
      .0
      .iter()
      .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
      .collect();
    return Cow::Owned(String::from_utf16_lossy(&units));
  }
  if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
    let units: Vec<u16> = rest
      .as_chunks::<2>()
      .0
      .iter()
      .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
      .collect();
    return Cow::Owned(String::from_utf16_lossy(&units));
  }
  if bytes.len() >= 4 && bytes[0] == 0 && bytes[1] != 0 && bytes[2] == 0 {
    let units: Vec<u16> = bytes
      .as_chunks::<2>()
      .0
      .iter()
      .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
      .collect();
    return Cow::Owned(String::from_utf16_lossy(&units));
  }
  if bytes.len() >= 4 && bytes[0] != 0 && bytes[1] == 0 && bytes[3] == 0 {
    let units: Vec<u16> = bytes
      .as_chunks::<2>()
      .0
      .iter()
      .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
      .collect();
    return Cow::Owned(String::from_utf16_lossy(&units));
  }
  String::from_utf8_lossy(bytes)
}

/// Strip XML comments (`<!-- ... -->`) so comment text cannot forge content types
/// or trigger false-positive protection flags. Unterminated comments fail closed
/// by returning `None`.
pub(crate) fn strip_xml_comments(xml: &str) -> Option<String> {
  let mut out = String::with_capacity(xml.len());
  let mut rest = xml;
  while let Some(start) = rest.find("<!--") {
    out.push_str(&rest[..start]);
    let after = &rest[start + 4..];
    let end = after.find("-->")?;
    rest = &after[end + 3..];
  }
  out.push_str(rest);
  Some(out)
}

/// Read one ZIP entry strictly bounded by both `compressed_size()` and
/// `max_bytes`. Returns `None` (fail closed) if the entry cannot be opened,
/// exceeds the compressed cap, or decompresses to more than `max_bytes`.
pub(crate) fn read_zip_entry_strict<R: Read + Seek>(
  archive: &mut zip::ZipArchive<R>,
  name: &str,
  max_bytes: u64,
) -> Option<Vec<u8>> {
  let mut entry = archive.by_name(name).ok()?;
  if entry.compressed_size() > max_bytes.saturating_mul(2) {
    return None;
  }
  let mut buf = Vec::new();
  Read::take(&mut entry, max_bytes.saturating_add(1))
    .read_to_end(&mut buf)
    .ok()?;
  if (buf.len() as u64) > max_bytes {
    return None;
  }
  Some(buf)
}

/// Classify WordprocessingML main-part content types and VBA project content types
/// from `[Content_Types].xml`, checking macro-enabled types strictly before
/// macro-free types and stripping XML comments first.
///
/// Returns `None` if `[Content_Types].xml` has malformed/unterminated XML comments.
pub(crate) fn inspect_content_types_xml(bytes: &[u8]) -> Option<(WordContentTypesKind, bool)> {
  let xml = decode_xml_bytes_lossy(bytes);
  let cleaned = strip_xml_comments(&xml)?;
  let lower = cleaned.to_ascii_lowercase();
  let has_vba_ct = lower.contains("application/vnd.ms-office.vbaproject");
  let word_kind = if lower.contains("application/vnd.ms-word.template.macroenabledtemplate.main+xml") {
    WordContentTypesKind::MacroTemplate
  } else if lower.contains("application/vnd.ms-word.document.macroenabled.main+xml") {
    WordContentTypesKind::MacroDocument
  } else if lower.contains("application/vnd.openxmlformats-officedocument.wordprocessingml.template.main+xml") {
    WordContentTypesKind::Template
  } else if lower.contains("application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml") {
    WordContentTypesKind::Document
  } else {
    WordContentTypesKind::None
  };
  Some((word_kind, has_vba_ct))
}

/// Returns `true` when `[Content_Types].xml` declares any of the 4 WordprocessingML main parts.
pub(crate) fn is_wordprocessingml_main_content_type(xml: &str) -> bool {
  let Some(cleaned) = strip_xml_comments(xml) else {
    return false;
  };
  let lower = cleaned.to_ascii_lowercase();
  lower.contains("application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml")
    || lower.contains("application/vnd.ms-word.document.macroenabled.main+xml")
    || lower.contains("application/vnd.openxmlformats-officedocument.wordprocessingml.template.main+xml")
    || lower.contains("application/vnd.ms-word.template.macroenabledtemplate.main+xml")
}

/// Inspect a bounded `.rels` XML part for VBA project or digital signature
/// relationship types (`relationships/vbaproject`, `digital-signature/`).
pub(crate) fn inspect_rels_xml(bytes: &[u8]) -> Option<(bool, bool)> {
  let xml = decode_xml_bytes_lossy(bytes);
  let cleaned = strip_xml_comments(&xml)?;
  let lower = cleaned.to_ascii_lowercase();
  let has_vba_rel = lower.contains("relationships/vbaproject");
  let has_sig_rel = lower.contains("digital-signature/origin") || lower.contains("digital-signature/signature");
  Some((has_vba_rel, has_sig_rel))
}

/// Check XML bytes (typically `word/settings.xml` or `wordcraft:settings.orig`)
/// for an actual `<writeProtection` / `<prefix:writeProtection` element (any
/// namespace prefix, ignoring XML comments) and `<mailMerge` element.
pub(crate) fn inspect_settings_xml_flags(bytes: &[u8]) -> Option<(bool, bool)> {
  let xml = decode_xml_bytes_lossy(bytes);
  let cleaned = strip_xml_comments(&xml)?;
  let has_write_prot = xml_has_element_local_name(&cleaned, "writeProtection");
  let has_mail_merge = xml_has_element_local_name(&cleaned, "mailMerge");
  Some((has_write_prot, has_mail_merge))
}

/// Match an XML opening/empty tag whose local name equals `local_name`
/// (case-insensitively), accepting both unprefixed `<writeProtection` and any
/// prefixed `<w:writeProtection` / `<w0:writeProtection`, verified at tag-name boundary.
fn xml_has_element_local_name(xml: &str, local_name: &str) -> bool {
  let target = local_name.to_ascii_lowercase();
  let bytes = xml.as_bytes();
  let mut i = 0usize;
  while i < bytes.len() {
    if bytes[i] == b'<' {
      let start = i + 1;
      if start < bytes.len() && !matches!(bytes[start], b'/' | b'!' | b'?') {
        let mut end = start;
        while end < bytes.len() && !bytes[end].is_ascii_whitespace() && !matches!(bytes[end], b'>' | b'/') {
          end += 1;
        }
        if end > start
          && let Ok(tag) = std::str::from_utf8(&bytes[start..end])
        {
          let local = tag.rsplit_once(':').map_or(tag, |(_, l)| l);
          if local.eq_ignore_ascii_case(&target) {
            return true;
          }
        }
        i = end;
        continue;
      }
    }
    i += 1;
  }
  false
}

/// Inspect a decrypted OOXML WordprocessingML ZIP container for package flavor,
/// macro project presence (via part name, `[Content_Types].xml`, and `.rels`),
/// XML digital signatures, `w:writeProtection`, `w:mailMerge`, and comment parts.
///
/// Fails closed (`None`) on malformed ZIP, duplicate case-variant `[Content_Types].xml`
/// or `_rels/.rels`, or oversized/unreadable metadata XML entries.
pub(crate) fn inspect_ooxml_word_package(bytes: &[u8]) -> Option<OoxmlWordInspection> {
  craft_odf::zip_guard::check(bytes, MAX_OOXML_INSPECT_ENTRIES).ok()?;
  let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).ok()?;
  if (archive.len() as u64) > MAX_OOXML_INSPECT_ENTRIES {
    return None;
  }

  let mut content_types_names: Vec<String> = Vec::new();
  let mut root_rels_names: Vec<String> = Vec::new();
  let mut doc_rels_names: Vec<String> = Vec::new();
  let mut other_word_rels_names: Vec<String> = Vec::new();
  let mut settings_names: Vec<String> = Vec::new();
  let mut has_text_doc = false;
  let mut has_vba_entry = false;
  let mut has_sig_entry = false;
  let mut has_comments_part = false;

  for name in archive.file_names().flatten() {
    let normalized = name.replace('\\', "/");
    let trimmed = normalized.trim_start_matches('/');
    let lower = trimmed.to_ascii_lowercase();
    if lower == "word/document.xml" {
      has_text_doc = true;
    } else if lower == "[content_types].xml" {
      content_types_names.push(name.into_owned());
    } else if lower == "_rels/.rels" {
      root_rels_names.push(name.into_owned());
    } else if lower == "word/_rels/document.xml.rels" {
      doc_rels_names.push(name.into_owned());
    } else if lower.starts_with("word/_rels/") && lower.ends_with(".rels") {
      if other_word_rels_names.len() < 32 {
        other_word_rels_names.push(name.into_owned());
      }
    } else if lower == "word/settings.xml" {
      settings_names.push(name.into_owned());
    } else if lower == "vbaproject.bin" || lower.ends_with("/vbaproject.bin") {
      has_vba_entry = true;
    } else if lower.starts_with("_xmlsignatures/") {
      has_sig_entry = true;
    } else if lower.starts_with("word/comments") && lower.ends_with(".xml") {
      has_comments_part = true;
    }
  }

  // Fail closed on duplicate case-variant `[Content_Types].xml`, `_rels/.rels`,
  // `word/_rels/document.xml.rels`, or `word/settings.xml`.
  if content_types_names.len() > 1 || root_rels_names.len() > 1 || doc_rels_names.len() > 1 || settings_names.len() > 1
  {
    return None;
  }

  let (word_ct_kind, ct_has_vba) = if let Some(ct_name) = content_types_names.first() {
    let buf = read_zip_entry_strict(&mut archive, ct_name, MAX_CONTENT_TYPES_INSPECT_BYTES)?;
    inspect_content_types_xml(&buf)?
  } else {
    (WordContentTypesKind::None, false)
  };

  let mut rels_has_vba = false;
  let mut rels_has_sig = false;
  for rels_name in root_rels_names
    .iter()
    .chain(doc_rels_names.iter())
    .chain(other_word_rels_names.iter())
  {
    let buf = read_zip_entry_strict(&mut archive, rels_name, MAX_RELS_INSPECT_BYTES)?;
    let (vba, sig) = inspect_rels_xml(&buf)?;
    rels_has_vba |= vba;
    rels_has_sig |= sig;
  }

  let has_vba_project = has_vba_entry || ct_has_vba || rels_has_vba;

  // Priority order matches `mime_policy.rs`: macro-enabled strictly before macro-free.
  let flavor = match word_ct_kind {
    WordContentTypesKind::MacroTemplate => TextDocPackageFlavor::Dotm,
    WordContentTypesKind::MacroDocument => TextDocPackageFlavor::Docm,
    WordContentTypesKind::Template => {
      if has_vba_project {
        TextDocPackageFlavor::Dotm
      } else {
        TextDocPackageFlavor::Dotx
      }
    }
    WordContentTypesKind::Document => {
      if has_vba_project {
        TextDocPackageFlavor::Docm
      } else {
        TextDocPackageFlavor::Docx
      }
    }
    WordContentTypesKind::None if has_text_doc => {
      if has_vba_project {
        TextDocPackageFlavor::Docm
      } else {
        TextDocPackageFlavor::Docx
      }
    }
    WordContentTypesKind::None => return None,
  };

  let (has_write_protection, has_mail_merge) = if let Some(s_name) = settings_names.first() {
    let buf = read_zip_entry_strict(&mut archive, s_name, MAX_SETTINGS_INSPECT_BYTES)?;
    inspect_settings_xml_flags(&buf)?
  } else {
    (false, false)
  };

  Some(OoxmlWordInspection {
    flavor,
    has_vba_project,
    has_digital_signature: has_sig_entry || rels_has_sig,
    has_write_protection,
    has_mail_merge,
    has_comments_part,
  })
}

/// Decrypt an encrypted OOXML container into a zeroized buffer.
#[tracing::instrument(skip_all)]
pub(crate) fn decrypt_ooxml_zeroized(bytes: &[u8], password: Option<&str>) -> Result<Zeroizing<Vec<u8>>, ImportError> {
  craft_docx::decrypt(bytes, password)
    .map(Zeroizing::new)
    .map_err(map_craft_docx_error)
}

/// Decrypt an encrypted ODT container into a zeroized buffer.
#[tracing::instrument(skip_all)]
pub(crate) fn decrypt_odt_zeroized(bytes: &[u8], password: Option<&str>) -> Result<Zeroizing<Vec<u8>>, ImportError> {
  let Some(pw) = password else {
    return Err(ImportError::PasswordRequired);
  };
  craft_odf::text::decrypt(bytes, pw)
    .map(Zeroizing::new)
    .map_err(|error| match error {
      craft_odf::text::CryptError::WrongPassword => ImportError::InvalidPassword,
      craft_odf::text::CryptError::Unsupported(_) => ImportError::Invalid,
    })
}

pub(crate) fn map_craft_docx_error(error: craft_docx::DocxError) -> ImportError {
  match error {
    craft_docx::DocxError::PasswordRequired => ImportError::PasswordRequired,
    craft_docx::DocxError::WrongPassword => ImportError::InvalidPassword,
    craft_docx::DocxError::Limit(_) => ImportError::TooLarge,
    _ => ImportError::Invalid,
  }
}

fn map_odf_error(message: String) -> ImportError {
  let lower = message.to_ascii_lowercase();
  if lower.contains("larger than") || lower.contains("too many") || lower.contains("limit") {
    ImportError::TooLarge
  } else {
    ImportError::Invalid
  }
}

fn count_shared_blocks_bounded(
  blocks: &[std::sync::Arc<craft_wordmodel::Block>],
  cap: usize,
  count: &mut usize,
) -> bool {
  for block in blocks {
    *count = count.saturating_add(1);
    if *count > cap {
      return false;
    }
    if let craft_wordmodel::Block::Table(table) = block.as_ref() {
      let max_cols = table
        .rows
        .iter()
        .map(|row| {
          let span_sum: usize = row.cells.iter().map(|cell| cell.span()).sum();
          row
            .first_grid()
            .saturating_add(span_sum)
            .saturating_add(row.grid_after())
        })
        .max()
        .unwrap_or(0)
        .min(MAX_IMPORT_TABLE_COLS);
      let expanded_cells = table.rows.len().saturating_mul(max_cols);
      *count = count.saturating_add(expanded_cells);
      if *count > cap {
        return false;
      }
      for row in &table.rows {
        for cell in &row.cells {
          if !count_shared_blocks_bounded(&cell.blocks, cap, count) {
            return false;
          }
        }
      }
    }
  }
  true
}

/// Enforce the cumulative block + expanded-cell budget on a decoded [`craft_wordmodel::Document`].
pub(crate) fn shared_document_within_block_cap(doc: &craft_wordmodel::Document, max_blocks: usize) -> bool {
  let cap = max_blocks.saturating_mul(2).max(1_000);
  let mut count = 0usize;
  if !count_shared_blocks_bounded(&doc.body, cap, &mut count) {
    return false;
  }
  for part in doc.parts.values() {
    if !count_shared_blocks_bounded(&part.blocks, cap, &mut count) {
      return false;
    }
  }
  true
}

/// Read an OOXML Word package (`.docx`, `.docm`, `.dotx`, `.dotm`, encrypted or plain)
/// directly into [`craft_wordmodel::Document`] under bounded part, total, XML-element,
/// and block limits.
#[tracing::instrument(skip_all)]
pub(crate) fn read_shared_ooxml_bounded(
  bytes: &[u8],
  password: Option<&str>,
  limits: SharedOfficeLimits,
) -> Result<craft_wordmodel::Document, ImportError> {
  let doc = craft_docx::read_with_limits(
    bytes,
    password,
    limits.max_part_bytes,
    limits.max_total_bytes,
    limits.max_xml_elements,
  )
  .map_err(map_craft_docx_error)?;
  if !shared_document_within_block_cap(&doc, limits.max_blocks) {
    return Err(ImportError::TooLarge);
  }
  Ok(doc)
}

/// Decode any supported Office word-processing format into [`craft_wordmodel::Document`]
/// under bounded limits and zeroized password decryption.
#[tracing::instrument(skip_all)]
pub(crate) fn decode_shared_office_model(
  bytes: &[u8],
  format: OfficeImportFormat,
  password: Option<&str>,
  limits: SharedOfficeLimits,
) -> Result<craft_wordmodel::Document, ImportError> {
  let max_doc_paragraphs = limits.max_blocks.saturating_mul(2).clamp(20_000, 200_000);
  let odt_limits = craft_odf::text::TextLimits {
    max_entry: limits.max_part_bytes,
    max_total: limits.max_total_bytes,
    max_xml_elements: limits.max_xml_elements,
    max_blocks: max_doc_paragraphs,
  };
  let rtf_max_bytes = usize::try_from(limits.max_total_bytes).unwrap_or(usize::MAX);

  let shared = match format {
    OfficeImportFormat::Docx => craft_docx::read_with_limits(
      bytes,
      password,
      limits.max_part_bytes,
      limits.max_total_bytes,
      limits.max_xml_elements,
    )
    .map_err(map_craft_docx_error)?,
    OfficeImportFormat::Doc => {
      craft_doc_binary::read_limited(bytes, password, max_doc_paragraphs).map_err(|error| match error {
        craft_doc_binary::DocbinError::PasswordRequired => ImportError::PasswordRequired,
        craft_doc_binary::DocbinError::WrongPassword => ImportError::InvalidPassword,
        craft_doc_binary::DocbinError::Limit(_) => ImportError::TooLarge,
        _ => ImportError::Invalid,
      })?
    }
    OfficeImportFormat::Odt => {
      if craft_odf::text::is_encrypted(bytes) {
        let decrypted = decrypt_odt_zeroized(bytes, password)?;
        craft_odf::text::import_with_limits(&decrypted, odt_limits).map_err(map_odf_error)?
      } else {
        craft_odf::text::import_with_limits(bytes, odt_limits).map_err(map_odf_error)?
      }
    }
    OfficeImportFormat::Fodt => craft_odf::text::import_flat_with_limits(bytes, odt_limits).map_err(map_odf_error)?,
    OfficeImportFormat::Rtf => {
      craft_rtf::doc::import_with_limits(bytes, max_doc_paragraphs, rtf_max_bytes).map_err(map_odf_error)?
    }
  };
  if !shared_document_within_block_cap(&shared, limits.max_blocks) {
    return Err(ImportError::TooLarge);
  }
  Ok(shared)
}

/// Sanitize an SVG payload using the shared `usvg`-backed Office sanitizer
/// (blocking all external `<image>` / `<use>` references via `ImageHrefResolver::resolve_string = None`).
pub fn sanitize_office_svg(
  svg_bytes: &[u8],
  visuals: Option<&PreviewVisuals>,
  max_asset_bytes: u64,
) -> Result<(Vec<u8>, bool), MediaReject> {
  super::vector_media::sanitize_vector_svg(svg_bytes, visuals, max_asset_bytes)
}

/// Resolve canonical `(body, heading)` server font family names for blank Word
/// documents, falling back to Myoxus's bundled baseline server font (`Inter`)
/// when no branding font is configured.
pub fn resolve_server_document_fonts(body_font: Option<&str>, heading_font: Option<&str>) -> (String, String) {
  let body = body_font
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .unwrap_or("Inter")
    .to_string();
  let heading = heading_font
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .unwrap_or(body.as_str())
    .to_string();
  (body, heading)
}

/// Register approved central server font binaries into the isolated
/// `wordcraft-fonts` catalog (used by both WordCraft layout and shared Office rendering).
pub fn register_server_catalog_fonts(font_blobs: &[Vec<u8>]) -> usize {
  crate::text_doc::layout::register_approved_server_fonts(font_blobs)
}
