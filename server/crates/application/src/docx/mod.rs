// SPDX-FileCopyrightText: 2026 Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Bounded multi-format Office conversion (`.docx`, `.doc`, `.odt`, `.fodt`, `.rtf`)
//! through the normal editable page, projection and blob owners.

pub use wordcraft_docx::FontToEmbed;

mod export;
pub use export::{
  ExportFonts, ExportTypography, ExportedDocx, ExportedOfficeFile, OfficeExportFormat, encode_export,
  encode_odt_export, resolve_export_assets, resolve_export_assets_with_ports,
};
pub mod preview;
pub use preview::{
  MAX_PREVIEW_BLOCKS, MAX_PREVIEW_MEDIA_BYTES, MAX_SINGLE_PREVIEW_IMAGE_BYTES, OfficePreviewBlock,
  OfficePreviewDocument, OfficePreviewFootnote, OfficePreviewInline, OfficePreviewListItem, prepare_office_preview,
};
pub mod vector_media;
pub use vector_media::PreviewVisuals;

use std::collections::{BTreeMap, BTreeSet};

use bytes::Bytes;
use myoxus_domain::entities::Doc;
use myoxus_public_render::PublicDocIr;
use serde::Serialize;
use sha2::{Digest, Sha256};
use uuid::Uuid;
use wordcraft_doc::{Block, Document, InlineObject, Paragraph, numbering::Counters, section::NumFormat};
use yjs::{YjsDocumentBuilder, YjsTextSegment};

use crate::{
  auth::AuthError,
  doc::DocService,
  ports::{blob::BlobStatus, blob_service::BlobService},
};

// Ordinary Word paragraph/table indentation carries the visible hierarchy of
// the two named semantic styles, not private roundtrip metadata.
const CALLOUT_FRAME_STYLE: &str = "MyoxusCalloutFrame";
const CONTENT_INDENT: f32 = 18.0;

mod math;
mod media;
pub use media::{NativeFallback, ReadableFallback, block_fallback_inventory, safe_external_reference};
mod references;
pub use references::{
  ExportReferencePresentation, NativeReference, ReadableReference, ReferenceTarget, block_reference_inventory,
  inline_reference_key,
};

pub struct CapturedDocx {
  pub ir: PublicDocIr,
  pub native_snapshot: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversionWarning {
  pub code: &'static str,
  pub count: usize,
}

#[derive(Debug)]
pub enum ImportError {
  Invalid,
  TooLarge,
  Empty,
  PasswordRequired,
  InvalidPassword,
  Conversion,
  Storage(AuthError),
}

/// Supported Office word-processing container formats decoded into the shared
/// `craft-wordmodel` -> `wordcraft_doc::Document` pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OfficeImportFormat {
  Docx,
  Doc,
  Odt,
  Fodt,
  Rtf,
}

impl OfficeImportFormat {
  /// Resolve the format declared by a filename extension (case-insensitive).
  pub fn from_filename(filename: &str) -> Option<Self> {
    let lower = filename.trim().to_ascii_lowercase();
    if lower.ends_with(".docx") {
      Some(Self::Docx)
    } else if lower.ends_with(".doc") {
      Some(Self::Doc)
    } else if lower.ends_with(".odt") {
      Some(Self::Odt)
    } else if lower.ends_with(".fodt") {
      Some(Self::Fodt)
    } else if lower.ends_with(".rtf") {
      Some(Self::Rtf)
    } else {
      None
    }
  }

  /// Returns true when `filename` ends with a supported Office import extension.
  pub fn is_supported_filename(filename: &str) -> bool {
    Self::from_filename(filename).is_some()
  }

  /// Strip this format's trailing extension from a basename for fallback titles.
  pub fn strip_extension<'a>(&self, basename: &'a str) -> &'a str {
    let suffix = match self {
      Self::Docx => ".docx",
      Self::Doc => ".doc",
      Self::Odt => ".odt",
      Self::Fodt => ".fodt",
      Self::Rtf => ".rtf",
    };
    let bytes = basename.as_bytes();
    if bytes.len() >= suffix.len() && bytes[bytes.len() - suffix.len()..].eq_ignore_ascii_case(suffix.as_bytes()) {
      &basename[..bytes.len() - suffix.len()]
    } else {
      basename
    }
  }

  /// Fail-closed magic-byte detection cross-checked against `filename`.
  ///
  /// Distinguishes ZIP-based OOXML (`.docx`) from ODF (`.odt`), OLE CFB
  /// encrypted OOXML (`.docx`) from Word 97-2003 (`.doc`), RTF (`{\rtf`),
  /// and flat OpenDocument XML (`<office:document`). When `filename` carries
  /// an extension, it must match the detected format.
  pub fn detect(bytes: &[u8], filename: &str) -> Option<Self> {
    const OLE_CFB_MAGIC: &[u8; 8] = &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
    let detected = if bytes.starts_with(b"PK\x03\x04") {
      detect_zip_office_format(bytes)?
    } else if bytes.starts_with(OLE_CFB_MAGIC) {
      if wordcraft_docx::is_encrypted(bytes) {
        Self::Docx
      } else if craft_cfb::CompoundFile::open(bytes)
        .ok()
        .is_some_and(|comp| comp.has_stream("WordDocument"))
      {
        Self::Doc
      } else {
        return None;
      }
    } else if craft_rtf::is_rtf(bytes) {
      Self::Rtf
    } else if is_flat_odt_xml(bytes) {
      Self::Fodt
    } else {
      return None;
    };

    let base = filename.rsplit(['/', '\\']).next().unwrap_or(filename).trim();
    if let Some(declared) = Self::from_filename(base) {
      (declared == detected).then_some(detected)
    } else if base.contains('.') {
      // Fail closed when the caller supplied a non-Office extension (e.g. `.pdf`).
      None
    } else {
      Some(detected)
    }
  }
}

fn is_odf_text_mime(mime: &str) -> bool {
  matches!(
    mime.trim(),
    "application/vnd.oasis.opendocument.text" | "application/vnd.oasis.opendocument.text-template"
  )
}

/// Decode bounded XML bytes supporting UTF-8 as well as UTF-16LE/BE (with or
/// without BOM), as permitted by ECMA-376 Part 2 §9.1.4 and XML 1.0.
fn decode_xml_bytes_lossy(bytes: &[u8]) -> std::borrow::Cow<'_, str> {
  if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
    let units: Vec<u16> = rest
      .chunks_exact(2)
      .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
      .collect();
    return std::borrow::Cow::Owned(String::from_utf16_lossy(&units));
  }
  if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
    let units: Vec<u16> = rest
      .chunks_exact(2)
      .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
      .collect();
    return std::borrow::Cow::Owned(String::from_utf16_lossy(&units));
  }
  if bytes.len() >= 4 && bytes[0] == 0 && bytes[1] != 0 && bytes[2] == 0 {
    let units: Vec<u16> = bytes
      .chunks_exact(2)
      .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
      .collect();
    return std::borrow::Cow::Owned(String::from_utf16_lossy(&units));
  }
  if bytes.len() >= 4 && bytes[0] != 0 && bytes[1] == 0 && bytes[3] == 0 {
    let units: Vec<u16> = bytes
      .chunks_exact(2)
      .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
      .collect();
    return std::borrow::Cow::Owned(String::from_utf16_lossy(&units));
  }
  String::from_utf8_lossy(bytes)
}

fn is_wordprocessingml_main_content_type(xml: &str) -> bool {
  let lower = xml.to_ascii_lowercase();
  lower.contains("application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml")
    || lower.contains("application/vnd.ms-word.document.macroenabled.main+xml")
    || lower.contains("application/vnd.openxmlformats-officedocument.wordprocessingml.template.main+xml")
    || lower.contains("application/vnd.ms-word.template.macroenabledtemplate.main+xml")
}

fn detect_zip_office_format(bytes: &[u8]) -> Option<OfficeImportFormat> {
  use std::io::Read;
  // Preflight ZIP central-directory entry count before ZipArchive allocates an index map.
  craft_odf::zip_guard::check(bytes, 20_000).ok()?;
  let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).ok()?;
  if let Ok(entry) = archive.by_name("mimetype") {
    let mut mime = String::new();
    let _ = entry.take(128).read_to_string(&mut mime);
    // Fail closed when an ODF archive explicitly declares a non-text mimetype (.ods/.odp/.odg).
    return is_odf_text_mime(&mime).then_some(OfficeImportFormat::Odt);
  }
  let mut content_types_name: Option<String> = None;
  let mut manifest_name: Option<String> = None;
  for name in archive.file_names().flatten() {
    let normalized = name.replace('\\', "/");
    let trimmed = normalized.trim_start_matches('/');
    if trimmed.eq_ignore_ascii_case("word/document.xml") {
      return Some(OfficeImportFormat::Docx);
    }
    if content_types_name.is_none() && trimmed.eq_ignore_ascii_case("[content_types].xml") {
      content_types_name = Some(name.into_owned());
    } else if manifest_name.is_none() && trimmed.eq_ignore_ascii_case("meta-inf/manifest.xml") {
      manifest_name = Some(name.into_owned());
    }
  }
  if let Some(ct_name) = content_types_name
    && let Ok(entry) = archive.by_name(&ct_name)
  {
    let mut buf = Vec::new();
    let _ = entry.take(64 * 1024).read_to_end(&mut buf);
    let xml = decode_xml_bytes_lossy(&buf);
    if is_wordprocessingml_main_content_type(&xml) {
      return Some(OfficeImportFormat::Docx);
    }
  }
  if let Some(m_name) = manifest_name
    && let Ok(manifest_entry) = archive.by_name(&m_name)
  {
    let mut buf = Vec::new();
    let _ = manifest_entry.take(1 << 20).read_to_end(&mut buf);
    let manifest = craft_odf::Manifest::parse(&buf);
    if manifest.media_type("/").is_some_and(is_odf_text_mime) {
      return Some(OfficeImportFormat::Odt);
    }
  }
  None
}

fn is_flat_odt_xml(bytes: &[u8]) -> bool {
  let prefix_len = bytes.len().min(8192);
  let text = match std::str::from_utf8(&bytes[..prefix_len]) {
    Ok(text) => text,
    Err(err) => {
      let valid = err.valid_up_to();
      if valid == 0 {
        return false;
      }
      match std::str::from_utf8(&bytes[..valid]) {
        Ok(text) => text,
        Err(_) => return false,
      }
    }
  };
  let mut rest = text.trim_start_matches('\u{feff}');
  for _ in 0..32 {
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
      let Some(tail) = vector_media::skip_doctype(rest) else {
        return false;
      };
      rest = tail;
    } else {
      break;
    }
  }
  let rest = rest.trim_start();
  let Some(after_tag) = rest.strip_prefix("<office:document") else {
    return false;
  };
  if !after_tag
    .as_bytes()
    .first()
    .is_some_and(|b| b.is_ascii_whitespace() || matches!(*b, b'>' | b'/'))
  {
    return false;
  }
  // Quote-safe, attribute-boundary-checked `office:mimetype` check (rejecting .fods/.fodp/.fodg).
  let Some(attrs) = vector_media::extract_opening_tag_attrs(after_tag) else {
    return false;
  };
  matches!(
    vector_media::find_xml_open_tag_attr(attrs, "office:mimetype"),
    Ok(Some(mime)) if is_odf_text_mime(mime)
  )
}

fn map_odf_error(message: String) -> ImportError {
  let lower = message.to_ascii_lowercase();
  if lower.contains("larger than") || lower.contains("too many") || lower.contains("limit") {
    ImportError::TooLarge
  } else {
    ImportError::Invalid
  }
}

const MAX_IMPORT_TABLE_COLS: usize = 63;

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

fn shared_document_within_block_cap(doc: &craft_wordmodel::Document, max_blocks: usize) -> bool {
  // Allow modest headroom for table-cell paragraphs & secondary stories before Yjs mapping,
  // while rejecting multi-million-block bombs before `from_shared_model` runs.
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

pub(crate) fn decode_office_document(
  bytes: &[u8],
  filename: &str,
  password: Option<&str>,
  limits: OfficeDocumentLimits,
) -> Result<(OfficeImportFormat, Document), ImportError> {
  let format = OfficeImportFormat::detect(bytes, filename).ok_or(ImportError::Invalid)?;
  let max_part = limits.max_document_bytes;
  let max_total = limits.max_document_bytes.saturating_add(limits.max_asset_bytes);
  let max_xml_elements = limits.max_blocks.saturating_mul(20).clamp(100_000, 2_000_000);
  let max_doc_paragraphs = limits.max_blocks.saturating_mul(2).clamp(20_000, 200_000);
  let odt_limits = craft_odf::text::TextLimits {
    max_entry: max_part,
    max_total,
    max_xml_elements,
    max_blocks: max_doc_paragraphs,
  };
  let rtf_max_bytes = usize::try_from(max_total).unwrap_or(usize::MAX);

  let shared = match format {
    OfficeImportFormat::Docx => {
      wordcraft_docx::read_shared_with_limits(bytes, password, max_part, max_total, max_xml_elements).map_err(
        |error| match error {
          wordcraft_docx::DocxError::PasswordRequired => ImportError::PasswordRequired,
          wordcraft_docx::DocxError::WrongPassword => ImportError::InvalidPassword,
          wordcraft_docx::DocxError::Limit(_) => ImportError::TooLarge,
          _ => ImportError::Invalid,
        },
      )?
    }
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
        let Some(pw) = password else {
          return Err(ImportError::PasswordRequired);
        };
        let decrypted = craft_odf::text::decrypt(bytes, pw).map_err(|error| match error {
          craft_odf::text::CryptError::WrongPassword => ImportError::InvalidPassword,
          craft_odf::text::CryptError::Unsupported(_) => ImportError::Invalid,
        })?;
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
  let document = wordcraft_docx::from_shared_model(shared).map_err(|_| ImportError::Conversion)?;
  Ok((format, document))
}

impl From<AuthError> for ImportError {
  fn from(error: AuthError) -> Self {
    Self::Storage(error)
  }
}

struct Asset {
  bytes: Bytes,
  key: String,
  mime: &'static str,
  checksum: String,
}

pub struct PreparedDocx {
  pub(super) format: OfficeImportFormat,
  title: String,
  snapshot: Vec<u8>,
  assets: Vec<Asset>,
  pub warnings: Vec<ConversionWarning>,
}

impl PreparedDocx {
  pub fn format(&self) -> OfficeImportFormat {
    self.format
  }

  pub fn title(&self) -> &str {
    &self.title
  }

  pub fn snapshot(&self) -> &[u8] {
    &self.snapshot
  }

  /// Export extracted Office media assets as normalized workspace blob writes
  /// for callers that materialize blobs through an external saga (e.g. Git Sync).
  pub fn assets_as_prepared_writes(&self) -> Vec<crate::markdown::PreparedMarkdownAssetWrite> {
    self
      .assets
      .iter()
      .map(|asset| crate::markdown::PreparedMarkdownAssetWrite {
        metadata: crate::markdown::MaterializedMarkdownAsset {
          original_source: asset.key.clone(),
          blob_key: asset.key.clone(),
          mime: asset.mime.to_string(),
          size: asset.bytes.len(),
          checksum: asset.checksum.clone(),
        },
        bytes: asset.bytes.clone(),
      })
      .collect()
  }
}

/// Dedicated per-document resource caps so single-file Office imports and
/// read-only previews never inherit multi-gigabyte workspace-archive limits.
#[derive(Debug, Clone, Copy)]
pub(super) struct OfficeDocumentLimits {
  pub max_upload_bytes: u64,
  pub max_document_bytes: u64,
  pub max_assets: usize,
  pub max_asset_bytes: u64,
  pub max_blocks: usize,
}

impl OfficeDocumentLimits {
  pub(super) const IMPORT: Self = Self {
    max_upload_bytes: 100 * 1024 * 1024,
    max_document_bytes: 64 * 1024 * 1024,
    max_assets: 1_000,
    max_asset_bytes: 128 * 1024 * 1024,
    max_blocks: 100_000,
  };

  pub(super) const PREVIEW: Self = Self {
    max_upload_bytes: 100 * 1024 * 1024,
    max_document_bytes: 32 * 1024 * 1024,
    max_assets: 128,
    max_asset_bytes: 16 * 1024 * 1024,
    max_blocks: 20_000,
  };
}

pub struct ImportedDocx {
  pub doc: Doc,
  pub warnings: Vec<ConversionWarning>,
  /// Exact committed deltas for the transport's existing live publication path.
  pub sync_updates: crate::doc::CreatedPageSyncUpdates,
}

/// Pre-partitioned portable blocks prepared for insertion into an existing Page,
/// with `myoxus:page`, `myoxus:surface`, and `myoxus:note` shells stripped.
pub struct PreparedOfficeBlocks {
  title: String,
  content_root_ids: Vec<String>,
  footnote_definition_ids: Vec<String>,
  blocks: Vec<yjs::PortableSnapshotBlock>,
  assets: Vec<Asset>,
  warnings: Vec<ConversionWarning>,
}

impl PreparedOfficeBlocks {
  pub fn has_assets(&self) -> bool {
    !self.assets.is_empty()
  }
}

/// Materialized block payload ready to return to the client after hash-addressed
/// asset upload succeeds.
pub struct MaterializedOfficeBlocks {
  pub title: String,
  pub content_root_ids: Vec<String>,
  pub footnote_definition_ids: Vec<String>,
  pub blocks: Vec<yjs::PortableSnapshotBlock>,
  pub warnings: Vec<ConversionWarning>,
}

/// Capture export source directly from an already-loaded frozen Yjs snapshot
/// payload (used by Git Sync outbound `.docx`/`.odt` encoding to avoid TOCTOU
/// divergence from the snapshot hashed during planning).
pub fn capture_export_source_from_payload(
  workspace: Uuid,
  id: Uuid,
  title: &str,
  payload: &[u8],
) -> Result<CapturedDocx, ImportError> {
  let mut ir = crate::doc::content_projection::project_snapshot_for_export(workspace, id, title, payload)
    .map_err(|_| ImportError::Conversion)?;
  let native_snapshot = yjs::native_snapshot::document_to_export_snapshot(payload, &id.to_string(), title).ok();
  export::enrich_presentation(&mut ir, native_snapshot.as_ref());
  Ok(CapturedDocx { ir, native_snapshot })
}

/// Capture the committed head once and keep the native editing projection
/// attached to that same state. The DOCX encoder must not reload independently
/// or use the paginated structured response as its source of truth.
pub async fn capture_export_source(
  docs: &DocService,
  workspace: Uuid,
  document: &Doc,
) -> Result<CapturedDocx, ImportError> {
  let captured = docs
    .load
    .load_full_doc_with_revision_bounded(workspace, document.id, docs.snapshot_ingress_max_bytes())
    .await
    .map_err(|cause| match cause {
      AuthError::DocSyncPayloadTooLarge { .. } => ImportError::TooLarge,
      cause => ImportError::Storage(cause),
    })?;
  if captured.payload.len() > docs.snapshot_ingress_max_bytes() {
    return Err(ImportError::TooLarge);
  }
  let id = document.id;
  let title = document.title.clone();
  tokio::task::spawn_blocking(move || capture_export_source_from_payload(workspace, id, &title, &captured.payload))
    .await
    .map_err(|_| ImportError::Conversion)?
}

/// Parse completely before publishing a page. WordCraft may silently ignore
/// markup it does not understand; consumers must also show the general
/// best-effort notice, independently of the observed warnings here.
pub fn prepare_docx(bytes: &[u8], filename: &str) -> Result<PreparedDocx, ImportError> {
  prepare_office_with_visuals(bytes, filename, None, None)
}

/// Parse completely with an optional workspace figure outlining context so
/// imported vector SVGs and legacy metafiles (`WMF`/`EMF`/`EMF+`/`PICT`) have
/// text outlined using the workspace's approved font database.
pub fn prepare_docx_with_visuals(
  bytes: &[u8],
  filename: &str,
  visuals: Option<&PreviewVisuals>,
) -> Result<PreparedDocx, ImportError> {
  prepare_office_with_visuals(bytes, filename, None, visuals)
}

/// Parse any supported Office document (`.docx`, `.doc`, `.odt`, `.fodt`,
/// `.rtf`) with an optional ephemeral decryption password and workspace figure
/// outlining context through the single vector-first SVG media pipeline.
pub fn prepare_office_with_visuals(
  bytes: &[u8],
  filename: &str,
  password: Option<&str>,
  visuals: Option<&PreviewVisuals>,
) -> Result<PreparedDocx, ImportError> {
  prepare_office_with_limits(bytes, filename, password, visuals, OfficeDocumentLimits::IMPORT)
}

pub(super) fn prepare_office_with_limits(
  bytes: &[u8],
  filename: &str,
  password: Option<&str>,
  visuals: Option<&PreviewVisuals>,
  limits: OfficeDocumentLimits,
) -> Result<PreparedDocx, ImportError> {
  if bytes.is_empty() {
    return Err(ImportError::Invalid);
  }
  if bytes.len() as u64 > limits.max_upload_bytes {
    return Err(ImportError::TooLarge);
  }
  let (format, source) = decode_office_document(bytes, filename, password, limits)?;
  let fallback = filename
    .rsplit(['/', '\\'])
    .next()
    .unwrap_or(filename)
    .trim_end_matches([' ', '.']);
  let fallback = format.strip_extension(fallback).trim();
  let title = source.core.title.trim();
  let title = if title.is_empty() { fallback } else { title };
  let title = if title.is_empty() { "Untitled" } else { title };
  let clean_title = title.chars().filter(|c| !c.is_control()).take(255).collect::<String>();
  let title = clean_title.trim();
  let title = if title.is_empty() { "Untitled" } else { title };
  let mut mapper = Mapper::new(
    &source,
    title,
    limits.max_assets,
    limits.max_asset_bytes,
    limits.max_blocks,
    visuals,
  );
  if title != source.core.title.trim() && !source.core.title.trim().is_empty() {
    mapper.warn("title_normalized");
  }
  mapper.map_body()?;
  if mapper.usable == 0 {
    return Err(ImportError::Empty);
  }
  if mapper.builder.block_count() > limits.max_blocks {
    return Err(ImportError::TooLarge);
  }
  let snapshot = mapper.builder.encode();
  if snapshot.len() as u64 > limits.max_document_bytes {
    return Err(ImportError::TooLarge);
  }
  Ok(PreparedDocx {
    format,
    title: title.to_string(),
    snapshot,
    assets: mapper.assets.into_values().collect(),
    warnings: mapper
      .warnings
      .into_iter()
      .map(|(code, count)| ConversionWarning { code, count })
      .collect(),
  })
}

/// Parse an Office file into pre-partitioned portable snapshot blocks for
/// insertion into an existing Page. Wrapper shells (`myoxus:page`,
/// `myoxus:surface`, `myoxus:note`) are omitted and footnote definitions are
/// separated so clients can append them to the target Page's owning note root.
pub fn prepare_office_blocks(
  bytes: &[u8],
  filename: &str,
  visuals: Option<&PreviewVisuals>,
) -> Result<PreparedOfficeBlocks, ImportError> {
  prepare_office_blocks_with_password(bytes, filename, None, visuals)
}

/// Variant of [`prepare_office_blocks`] accepting an optional ephemeral
/// decryption password for password-protected `.docx`, `.doc`, or `.odt` files.
pub fn prepare_office_blocks_with_password(
  bytes: &[u8],
  filename: &str,
  password: Option<&str>,
  visuals: Option<&PreviewVisuals>,
) -> Result<PreparedOfficeBlocks, ImportError> {
  let prepared = prepare_office_with_visuals(bytes, filename, password, visuals)?;
  let snapshot_value = yjs::native_snapshot::document_to_snapshot(&prepared.snapshot, "office-blocks", &prepared.title)
    .map_err(|_| ImportError::Conversion)?;
  let blocks_value = snapshot_value.get("blocks").cloned().ok_or(ImportError::Conversion)?;
  let all_blocks: Vec<yjs::PortableSnapshotBlock> =
    serde_json::from_value(blocks_value).map_err(|_| ImportError::Conversion)?;
  let by_id: BTreeMap<String, yjs::PortableSnapshotBlock> =
    all_blocks.into_iter().map(|block| (block.id.clone(), block)).collect();

  let page = by_id
    .values()
    .find(|block| block.flavour == "myoxus:page")
    .ok_or(ImportError::Conversion)?;
  let mut content_root_ids = Vec::new();
  let mut footnote_definition_ids = Vec::new();
  for child_id in &page.children {
    let Some(note) = by_id.get(child_id).filter(|b| b.flavour == "myoxus:note") else {
      continue;
    };
    for note_child_id in &note.children {
      let Some(child) = by_id.get(note_child_id) else {
        continue;
      };
      if child.flavour == "myoxus:footnote-definition" {
        footnote_definition_ids.push(note_child_id.clone());
      } else {
        content_root_ids.push(note_child_id.clone());
      }
    }
  }
  if content_root_ids.is_empty() {
    return Err(ImportError::Empty);
  }

  fn collect_reachable(
    id: &str,
    by_id: &BTreeMap<String, yjs::PortableSnapshotBlock>,
    visited: &mut BTreeSet<String>,
    out: &mut Vec<yjs::PortableSnapshotBlock>,
  ) {
    if !visited.insert(id.to_string()) {
      return;
    }
    let Some(block) = by_id.get(id) else {
      return;
    };
    if matches!(block.flavour.as_str(), "myoxus:page" | "myoxus:surface" | "myoxus:note") {
      return;
    }
    out.push(block.clone());
    for child in &block.children {
      collect_reachable(child, by_id, visited, out);
    }
  }

  let mut visited = BTreeSet::new();
  let mut blocks = Vec::new();
  for id in content_root_ids.iter().chain(footnote_definition_ids.iter()) {
    collect_reachable(id, &by_id, &mut visited, &mut blocks);
  }

  Ok(PreparedOfficeBlocks {
    title: prepared.title,
    content_root_ids,
    footnote_definition_ids,
    blocks,
    assets: prepared.assets,
    warnings: prepared.warnings,
  })
}

/// Materialize immutable, hash-addressed media without deleting existing shared
/// bytes on publication failure. Shared by page-creating and block-extracting flows.
async fn materialize_import_assets(
  assets: Vec<Asset>,
  workspace: Uuid,
  blobs: &BlobService,
) -> Result<(), ImportError> {
  for asset in assets {
    if let Some(existing) = blobs.get_blob_metadata(workspace, &asset.key).await? {
      if existing.status != BlobStatus::Completed
        || existing.size != asset.bytes.len() as u64
        || existing.mime != asset.mime
        || existing.checksum.as_deref() != Some(asset.checksum.as_str())
      {
        return Err(ImportError::Storage(AuthError::InvalidInput(
          "import image conflicts with existing blob".into(),
        )));
      }
      continue;
    }
    blobs
      .upload_single_part_blob(
        workspace,
        &asset.key,
        asset.bytes,
        asset.mime,
        Some(asset.mime.into()),
        Some(&asset.checksum),
      )
      .await?;
  }
  Ok(())
}

/// Upload validated media for extracted Office blocks without creating a new Page.
pub async fn materialize_office_blocks(
  prepared: PreparedOfficeBlocks,
  workspace: Uuid,
  blobs: &BlobService,
) -> Result<MaterializedOfficeBlocks, ImportError> {
  materialize_import_assets(prepared.assets, workspace, blobs).await?;
  Ok(MaterializedOfficeBlocks {
    title: prepared.title,
    content_root_ids: prepared.content_root_ids,
    footnote_definition_ids: prepared.footnote_definition_ids,
    blocks: prepared.blocks,
    warnings: prepared.warnings,
  })
}

/// Materialize immutable, hash-addressed media without deleting existing shared
/// bytes on publication failure; only the lifecycle owner creates the page.
pub async fn publish_docx(
  prepared: PreparedDocx,
  workspace: Uuid,
  actor: Uuid,
  blobs: &BlobService,
  docs: &DocService,
) -> Result<ImportedDocx, ImportError> {
  if prepared.snapshot.len() > docs.snapshot_ingress_max_bytes() {
    return Err(ImportError::TooLarge);
  }
  materialize_import_assets(prepared.assets, workspace, blobs).await?;
  let (doc, sync_updates) = docs
    .create_page_from_snapshot_with_sync_updates(workspace, actor, Some(prepared.title), prepared.snapshot)
    .await?;
  Ok(ImportedDocx {
    doc,
    sync_updates,
    warnings: prepared.warnings,
  })
}

struct Mapper<'a> {
  source: &'a Document,
  builder: YjsDocumentBuilder,
  counters: Counters,
  assets: BTreeMap<String, Asset>,
  media_keys: BTreeMap<String, Result<String, vector_media::MediaReject>>,
  warnings: BTreeMap<&'static str, usize>,
  usable: usize,
  max_assets: usize,
  max_asset_bytes: u64,
  max_blocks: usize,
  table_cells: usize,
  asset_bytes: u64,
  visuals: Option<&'a PreviewVisuals>,
  notes: BTreeMap<u32, (String, String, yjs::footnote::FootnotePlacement)>,
  active_headers_footers: BTreeSet<u32>,
  referenced_textboxes: BTreeSet<u32>,
  current_note: Option<u32>,
  note_bookmarks: BTreeMap<String, u32>,
  content_indent: f32,
  source_bookmarks: BTreeMap<String, Option<String>>,
}

fn collect_visible_wordcraft_textboxes(object: &InlineObject, out: &mut Vec<u32>, depth: usize) {
  if depth > 16 {
    return;
  }
  match object {
    InlineObject::Shape { float, story, .. } if !float.hidden => {
      if let Some(id) = story {
        out.push(*id);
      }
    }
    InlineObject::Group { float, children, .. } if !float.hidden => {
      for child in children {
        collect_visible_wordcraft_textboxes(&child.obj, out, depth + 1);
      }
    }
    _ => {}
  }
}

fn is_non_displaying_word_field(instr: &str) -> bool {
  let trimmed = instr.trim_start();
  let end = trimmed.bytes().take_while(|b| b.is_ascii_alphabetic()).count();
  let keyword = &trimmed[..end];
  if let Some(next) = trimmed[end..].chars().next()
    && (next.is_alphanumeric() || matches!(next, '_' | '-'))
  {
    return false;
  }
  keyword.eq_ignore_ascii_case("ASK")
    || keyword.eq_ignore_ascii_case("SET")
    || keyword.eq_ignore_ascii_case("XE")
    || keyword.eq_ignore_ascii_case("TC")
    || keyword.eq_ignore_ascii_case("TA")
    || keyword.eq_ignore_ascii_case("RD")
    || keyword.eq_ignore_ascii_case("PRIVATE")
}

fn paragraph_has_visible_content(doc: &Document, para: &Paragraph) -> bool {
  if !visible_plain_text(doc, para).trim().is_empty() {
    return true;
  }
  let mut runs = para.run_ranges().peekable();
  let mut field_hidden_stack: Vec<bool> = Vec::new();
  for (offset, object) in para.objects_with_offsets() {
    match object {
      InlineObject::FieldStart { instr, .. } => {
        field_hidden_stack.push(is_non_displaying_word_field(instr));
        continue;
      }
      InlineObject::FieldEnd => {
        field_hidden_stack.pop();
        continue;
      }
      _ => {}
    }
    if field_hidden_stack.iter().any(|hidden| *hidden) {
      continue;
    }
    while runs.peek().is_some_and(|(range, _)| range.end <= offset) {
      runs.next();
    }
    let visible = runs
      .peek()
      .filter(|(range, _)| range.contains(&offset))
      .is_some_and(|(_, props)| {
        let resolved = doc.styles.resolve_char(para.props.style.as_deref(), props);
        resolved.del.is_none() && !resolved.hidden
      });
    if !visible {
      continue;
    }
    let is_structural_marker = matches!(
      object,
      InlineObject::BookmarkStart { .. }
        | InlineObject::BookmarkEnd { .. }
        | InlineObject::CommentStart { .. }
        | InlineObject::FieldStart { .. }
        | InlineObject::FieldEnd
        | InlineObject::ControlEnd { .. }
    ) || matches!(
      object,
      InlineObject::Field { instr, .. } if is_non_displaying_word_field(instr)
    ) || matches!(
      object,
      InlineObject::Image { float, .. }
        | InlineObject::Graphic { float, .. }
        | InlineObject::Shape { float, .. }
        | InlineObject::Group { float, .. }
        if float.hidden
    );
    if !is_structural_marker {
      return true;
    }
  }
  false
}

fn callout_frame_cell(table: &wordcraft_doc::Table) -> Option<&wordcraft_doc::Cell> {
  let mut visible_rows = table.rows.iter().filter(|row| row.props.del.is_none());
  let row = visible_rows.next()?;
  if visible_rows.next().is_some() || row.cells.len() != 1 {
    return None;
  }
  let is_callout = table.props.style.as_deref() == Some(CALLOUT_FRAME_STYLE)
    || matches!(
      row.cells[0].blocks.first().map(|b| &**b),
      Some(Block::Para(p)) if p.props.style.as_deref() == Some("MyoxusCallout")
    );
  is_callout.then_some(&row.cells[0])
}

fn visible_plain_text(doc: &Document, para: &Paragraph) -> String {
  let mut dropped: Vec<std::ops::Range<usize>> = para
    .run_ranges()
    .filter(|(_, props)| {
      let resolved = doc.styles.resolve_char(para.props.style.as_deref(), props);
      resolved.del.is_some() || resolved.hidden
    })
    .map(|(range, _)| range)
    .collect();
  let obj_len = wordcraft_doc::para::OBJ.len_utf8();
  let mut field_hidden_stack: Vec<bool> = Vec::new();
  let mut hidden_field_start: Option<usize> = None;
  for (offset, object) in para.objects_with_offsets() {
    match object {
      InlineObject::FieldStart { instr, .. } => {
        let was_hidden = field_hidden_stack.iter().any(|h| *h);
        let this_hidden = is_non_displaying_word_field(instr);
        field_hidden_stack.push(this_hidden);
        if !was_hidden && this_hidden {
          hidden_field_start = Some(offset);
        }
      }
      InlineObject::FieldEnd => {
        field_hidden_stack.pop();
        if !field_hidden_stack.iter().any(|h| *h)
          && let Some(start) = hidden_field_start.take()
        {
          dropped.push(start..offset.saturating_add(obj_len));
        }
      }
      InlineObject::Field { instr, .. } if is_non_displaying_word_field(instr) => {
        dropped.push(offset..offset.saturating_add(obj_len));
      }
      InlineObject::Image { float, .. }
      | InlineObject::Graphic { float, .. }
      | InlineObject::Shape { float, .. }
      | InlineObject::Group { float, .. }
        if float.hidden =>
      {
        dropped.push(offset..offset.saturating_add(obj_len));
      }
      _ => {}
    }
  }
  if let Some(start) = hidden_field_start {
    dropped.push(start..para.text.len());
  }
  para.text_without(&dropped)
}

impl<'a> Mapper<'a> {
  fn segment(text: &str, props: &wordcraft_doc::resolve::ResolvedChar) -> YjsTextSegment {
    let mut segment = YjsTextSegment::plain(text);
    segment.bold = props.bold;
    segment.italic = props.italic;
    segment.underline = props.underline != Default::default();
    segment.strike = props.strike;
    segment.background = props.highlight.or(props.shading).map(|color| match color {
      wordcraft_doc::Rgb(255, 255, 0) => "var(--myoxus-sem-text-marker-yellow)".into(),
      wordcraft_doc::Rgb(0, 255, 0) => "var(--myoxus-sem-text-marker-green)".into(),
      wordcraft_doc::Rgb(255, 0, 255) => "var(--myoxus-sem-text-marker-pink)".into(),
      wordcraft_doc::Rgb(0, 255, 255) => "var(--myoxus-sem-text-marker-blue)".into(),
      _ => format!("#{}", color.hex()),
    });
    segment.link = props
      .link
      .as_deref()
      .filter(|target| {
        target.starts_with('#')
          || url::Url::parse(target).is_ok_and(|url| matches!(url.scheme(), "https" | "http" | "mailto"))
      })
      .map(str::to_string);
    segment
  }

  fn new(
    source: &'a Document,
    title: &str,
    max_assets: usize,
    max_asset_bytes: u64,
    max_blocks: usize,
    visuals: Option<&'a PreviewVisuals>,
  ) -> Self {
    fn referenced(
      source: &Document,
      blocks: &[std::sync::Arc<Block>],
      ids: &mut BTreeSet<u32>,
      textboxes: &mut Vec<u32>,
      seen_textboxes: &mut BTreeSet<u32>,
      active: &mut Vec<String>,
      bookmarks: &mut BTreeMap<String, Option<u32>>,
    ) {
      for block in blocks {
        match &**block {
          Block::Para(paragraph) => {
            let mut runs = paragraph.run_ranges().peekable();
            let objects = paragraph.objects_with_offsets().collect::<Vec<_>>();
            let mut field_hidden_stack: Vec<bool> = Vec::new();
            for (position, (offset, object)) in objects.iter().copied().enumerate() {
              match object {
                InlineObject::FieldStart { instr, .. } => {
                  field_hidden_stack.push(is_non_displaying_word_field(instr));
                  continue;
                }
                InlineObject::FieldEnd => {
                  field_hidden_stack.pop();
                  continue;
                }
                _ => {}
              }
              if field_hidden_stack.iter().any(|hidden| *hidden) {
                continue;
              }
              while runs.peek().is_some_and(|(range, _)| range.end <= offset) {
                runs.next();
              }
              let visible = runs
                .peek()
                .filter(|(range, _)| range.contains(&offset))
                .is_some_and(|(_, props)| {
                  let props = source.styles.resolve_char(paragraph.props.style.as_deref(), props);
                  props.del.is_none() && !props.hidden
                });
              if !visible {
                continue;
              }
              let mut found_tb = Vec::new();
              collect_visible_wordcraft_textboxes(object, &mut found_tb, 0);
              for tb_id in found_tb {
                if seen_textboxes.insert(tb_id) {
                  textboxes.push(tb_id);
                }
              }
              match object {
                InlineObject::BookmarkStart { name } if active.len() < 256 => active.push(name.clone()),
                InlineObject::BookmarkEnd { name } => active.retain(|value| value != name),
                InlineObject::NoteRef { id, .. } => {
                  ids.insert(*id);
                  // Only a bookmark around the atomic note anchor is a note
                  // target. A whole paragraph containing a note remains an
                  // ordinary block bookmark, not a repeated-note alias.
                  if let (
                    Some((before, InlineObject::BookmarkStart { name })),
                    Some((after, InlineObject::BookmarkEnd { name: end })),
                  ) = (
                    position.checked_sub(1).and_then(|index| objects.get(index)),
                    objects.get(position + 1),
                  ) && name == end
                    && active.contains(name)
                    && *before + wordcraft_doc::para::OBJ.len_utf8() == offset
                    && offset + wordcraft_doc::para::OBJ.len_utf8() == *after
                  {
                    bookmarks
                      .entry(name.clone())
                      .and_modify(|value| {
                        if *value != Some(*id) {
                          *value = None;
                        }
                      })
                      .or_insert(Some(*id));
                  }
                }
                InlineObject::CommentEnd { id } => {
                  if let Some(comment) = source.comments.get(id) {
                    ids.insert(comment.part);
                  }
                }
                _ => {}
              }
            }
          }
          Block::Table(table) => {
            for row in table.rows.iter().filter(|row| row.props.del.is_none()) {
              for cell in &row.cells {
                referenced(source, &cell.blocks, ids, textboxes, seen_textboxes, active, bookmarks);
              }
            }
          }
        }
      }
    }
    let mut ids = BTreeSet::new();
    let mut pending_textboxes = Vec::new();
    let mut referenced_textboxes = BTreeSet::new();
    let mut bookmarks = BTreeMap::new();
    referenced(
      source,
      &source.body,
      &mut ids,
      &mut pending_textboxes,
      &mut referenced_textboxes,
      &mut Vec::new(),
      &mut bookmarks,
    );
    // Compute the header/footer parts that are actually active across the
    // document's sections (`title_page` / `even_odd_headers`), matching
    // `wordcraft_doc::Document::shown_stories` so dormant stories do not leak.
    let mut active_headers_footers = BTreeSet::new();
    let (mut headers, mut footers) = (
      wordcraft_doc::section::HeaderSet::default(),
      wordcraft_doc::section::HeaderSet::default(),
    );
    for (_, sec) in source.sections() {
      for (set, own) in [(&mut headers, &sec.headers), (&mut footers, &sec.footers)] {
        set.default = own.default.or(set.default);
        set.first = own.first.or(set.first);
        set.even = own.even.or(set.even);
        let first = set.first.filter(|_| sec.title_page);
        let even = set.even.filter(|_| source.settings.even_odd_headers);
        for id in [set.default, first, even].into_iter().flatten() {
          if source.parts.get(&id).is_some_and(|part| {
            matches!(
              part.kind,
              wordcraft_doc::PartKind::Header | wordcraft_doc::PartKind::Footer
            )
          }) {
            active_headers_footers.insert(id);
          }
        }
      }
    }
    // Also discover visible text boxes anchored inside active headers/footers,
    // referenced footnotes/endnotes/comments, and nested text boxes without
    // reserving footnote/comment definitions that secondary stories do not anchor.
    let mut secondary_ids = BTreeSet::new();
    let mut secondary_bookmarks = BTreeMap::new();
    for id in active_headers_footers.iter().chain(ids.iter()) {
      if let Some(part) = source.parts.get(id) {
        referenced(
          source,
          &part.blocks,
          &mut secondary_ids,
          &mut pending_textboxes,
          &mut referenced_textboxes,
          &mut Vec::new(),
          &mut secondary_bookmarks,
        );
      }
    }
    let mut tb_cursor = 0usize;
    while tb_cursor < pending_textboxes.len() {
      let tb_id = pending_textboxes[tb_cursor];
      tb_cursor += 1;
      if let Some(part) = source
        .parts
        .get(&tb_id)
        .filter(|part| matches!(part.kind, wordcraft_doc::PartKind::TextBox))
      {
        referenced(
          source,
          &part.blocks,
          &mut secondary_ids,
          &mut pending_textboxes,
          &mut referenced_textboxes,
          &mut Vec::new(),
          &mut secondary_bookmarks,
        );
      }
    }
    let mut builder = YjsDocumentBuilder::new(title);
    let notes = source
      .parts
      .iter()
      .filter_map(|(id, part)| {
        let placement = match part.kind {
          wordcraft_doc::PartKind::Footnote => yjs::footnote::FootnotePlacement::Footnote,
          wordcraft_doc::PartKind::Endnote => yjs::footnote::FootnotePlacement::Endnote,
          wordcraft_doc::PartKind::Comment => yjs::footnote::FootnotePlacement::Footnote,
          _ => return None,
        };
        if !ids.contains(id) {
          return None;
        }
        let label = format!("word-note-{id}");
        Some((*id, (builder.reserve_footnote_definition(&label), label, placement)))
      })
      .collect();
    Self {
      source,
      builder,
      counters: Counters::default(),
      assets: BTreeMap::new(),
      media_keys: BTreeMap::new(),
      warnings: BTreeMap::new(),
      usable: 0,
      max_assets,
      max_asset_bytes,
      max_blocks,
      table_cells: 0,
      asset_bytes: 0,
      visuals,
      notes,
      active_headers_footers,
      referenced_textboxes,
      current_note: None,
      note_bookmarks: bookmarks
        .into_iter()
        .filter_map(|(name, id)| id.map(|id| (name, id)))
        .collect(),
      content_indent: 0.0,
      source_bookmarks: BTreeMap::new(),
    }
  }

  fn check_block_budget(&self) -> Result<(), ImportError> {
    if self.builder.block_count() > self.max_blocks {
      return Err(ImportError::TooLarge);
    }
    Ok(())
  }

  fn warn(&mut self, code: &'static str) {
    *self.warnings.entry(code).or_default() += 1;
  }

  fn map_body(&mut self) -> Result<(), ImportError> {
    self.map_blocks(&self.source.body)?;
    let notes = self.notes.clone();
    for (word_id, (id, _, placement)) in notes {
      let part = &self.source.parts[&word_id];
      self
        .builder
        .begin_footnote_body(&id, placement)
        .map_err(|_| ImportError::Conversion)?;
      self.current_note = Some(word_id);
      let counters = std::mem::take(&mut self.counters);
      if part.kind == wordcraft_doc::PartKind::Comment {
        self.builder.push_paragraph(&[YjsTextSegment::plain("[Word comment]")]);
        self.warn("comment_note_normalized");
      }
      self.map_blocks(&part.blocks)?;
      self.counters = counters;
      self.current_note = None;
      self.builder.end_footnote_body();
      let options = self.source.note_options(
        &self.source.last_section,
        placement == yjs::footnote::FootnotePlacement::Endnote,
      );
      if part.kind != wordcraft_doc::PartKind::Comment
        && (options.num_fmt != NumFormat::Decimal
          || options.num_start != 1
          || options.num_restart != wordcraft_doc::section::NoteRestart::Continuous)
      {
        self.warn("note_numbering_normalized");
      }
    }
    self.map_secondary_stories()?;
    let targets = self
      .source_bookmarks
      .iter()
      .filter_map(|(name, id)| Some((name.clone(), id.clone()?)))
      .collect();
    let missing = self.builder.bind_local_bookmark_links(&targets);
    if missing > 0 {
      *self.warnings.entry("bookmark_target_normalized").or_default() += missing;
    }
    Ok(())
  }

  fn record_bookmarks(&mut self, block: &Block, target: &str) {
    match block {
      Block::Para(paragraph) => {
        for (_, object) in paragraph.objects_with_offsets() {
          if let InlineObject::BookmarkStart { name } = object
            && !self.note_bookmarks.contains_key(name)
          {
            self
              .source_bookmarks
              .entry(name.clone())
              .and_modify(|previous| {
                if previous.as_deref() != Some(target) {
                  *previous = None;
                }
              })
              .or_insert(Some(target.to_string()));
          }
        }
      }
      Block::Table(table) => {
        for child in table
          .rows
          .iter()
          .flat_map(|row| &row.cells)
          .flat_map(|cell| &cell.blocks)
        {
          self.record_bookmarks(child, target);
        }
      }
    }
  }

  fn map_blocks(&mut self, blocks: &[std::sync::Arc<Block>]) -> Result<(), ImportError> {
    self.map_nested_blocks(blocks, 0)
  }

  fn relative_depth(&self, indent: f32) -> usize {
    ((indent - self.content_indent).max(0.0) / CONTENT_INDENT)
      .round()
      .min(8.0) as usize
  }

  fn map_nested_blocks(&mut self, blocks: &[std::sync::Arc<Block>], depth: usize) -> Result<(), ImportError> {
    if depth > 64 {
      return Err(ImportError::TooLarge);
    }
    if blocks
      .iter()
      .any(|block| matches!(&**block, Block::Table(table) if callout_frame_cell(table).is_some()))
    {
      // Layout frames carry no data-table semantics. Restore the outer indent
      // before reusing the existing callout/code/list hierarchy decoder.
      let mut expanded = Vec::new();
      expand_callout_frames(blocks, 0.0, depth, &mut expanded)?;
      return self.map_nested_blocks(&expanded, depth + 1);
    }
    let mut index = 0;
    while index < blocks.len() {
      self.check_block_budget()?;
      let block = &blocks[index];
      // A normal Word Caption paired with an otherwise standalone image is
      // the visible form of that image's alternative/caption text. Collapse
      // only an exact, visible pair, never arbitrary duplicate prose.
      let paired_caption = match (&**block, blocks.get(index + 1).map(|block| &**block)) {
        (Block::Para(image), Some(Block::Para(caption)))
          if image.objects.len() == 1
            && image
              .text
              .chars()
              .all(|character| character == wordcraft_doc::para::OBJ || character.is_whitespace())
            && caption.props.style.as_deref() == Some("Caption")
            && caption.objects.is_empty()
            && image.runs.iter().all(|run| {
              let props = self
                .source
                .styles
                .resolve_char(image.props.style.as_deref(), &run.props);
              !props.hidden && props.del.is_none()
            })
            && caption.runs.iter().all(|run| {
              let props = self
                .source
                .styles
                .resolve_char(caption.props.style.as_deref(), &run.props);
              !props.hidden && props.del.is_none() && props.link.is_none()
            }) =>
        {
          matches!(&image.objects[0], InlineObject::Image { alt, float, .. } if !float.hidden && !alt.is_empty() && caption.final_text() == *alt)
        }
        _ => false,
      };
      if let Block::Para(paragraph) = &**block {
        let style = paragraph.props.style.as_deref().unwrap_or_default();
        let indent = block_indent(block);
        if style == "MyoxusCallout" {
          let (segments, images) = self.segments(paragraph)?;
          let parent = self
            .builder
            .parent_at_list_depth(self.relative_depth(indent))
            .map(str::to_owned);
          let id = self
            .builder
            .push_callout_under("note", "", false, true, parent.as_deref());
          self.record_bookmarks(block, &id);
          self.builder.set_container_body(&id, &segments);
          self.usable += usize::from(segments.iter().any(|segment| !segment.text.trim().is_empty()));
          let mut end = index + 1;
          while end < blocks.len() && block_indent(&blocks[end]) > indent {
            end += 1;
          }
          let outer = self.builder.enter_content_parent(id);
          let outer_indent = std::mem::replace(&mut self.content_indent, indent + CONTENT_INDENT);
          for (_, key, alt) in images {
            self.check_block_budget()?;
            self.builder.push_image(&key, &alt);
            self.usable += 1;
            self.warn("inline_image_structure_normalized");
          }
          let result = self.map_nested_blocks(&blocks[index + 1..end], depth + 1);
          self.content_indent = outer_indent;
          self.builder.restore_content_parent(outer);
          result?;
          index = end;
          continue;
        }
        if style == "MyoxusCode" {
          let (segments, images) = self.segments(paragraph)?;
          if !images.is_empty() {
            // Images are not literal code. Reuse the ordinary ordered native
            // text/image path rather than dropping a figure or retaining an
            // unreferenced imported blob behind a fake code placeholder.
            self.warn("code_structure_normalized");
            self.map_paragraph_content(paragraph, segments, images, None, false)?;
            if let Some(id) = self.builder.last_created_block_id() {
              self.record_bookmarks(block, &id);
            }
            index += 1;
            continue;
          }
          if segments.iter().any(|segment| {
            segment.bold || segment.italic || segment.strike || segment.underline || segment.link.is_some()
          }) {
            self.warn("code_inline_style_normalized");
          }
          let mut text = String::new();
          for segment in segments {
            if segment.footnote.is_some() {
              text.push_str("[Note]");
              self.warn("code_inline_object_normalized");
            } else {
              text.push_str(&segment.text);
            }
          }
          let mut end = index + 1;
          if let Some(numbering) = &paragraph.props.numbering {
            // A numbered code block uses one Word paragraph per source line.
            // Join only this numbering instance, never neighbouring code blocks.
            while let Some(next) = blocks.get(end).and_then(|block| match &**block {
              Block::Para(p)
                if p.props.style.as_deref() == Some("MyoxusCode") && p.props.numbering.as_ref() == Some(numbering) =>
              {
                Some(p)
              }
              _ => None,
            }) {
              let (segments, images) = self.segments(next)?;
              if !images.is_empty() {
                break;
              }
              text.push('\n');
              for segment in segments {
                text.push_str(&segment.text);
              }
              end += 1;
            }
          }
          let content_indent = if paragraph.props.numbering.is_some() {
            (indent - CONTENT_INDENT).max(0.0)
          } else {
            indent
          };
          let level = self.relative_depth(content_indent);
          if level == 0 {
            self.builder.push_code("plaintext", &text);
          } else {
            let parent = self.builder.parent_at_list_depth(level).map(str::to_owned);
            self.builder.push_code_under("plaintext", &text, parent.as_deref());
          }
          self.usable += usize::from(!text.trim().is_empty());
          if let Some(id) = self.builder.last_created_block_id() {
            self.record_bookmarks(block, &id);
          }
          index = end;
          continue;
        }
      }
      let previous_count = self.builder.block_count();
      match &**block {
        Block::Para(para) => self.map_paragraph(para)?,
        Block::Table(table) => {
          let mut rows = Vec::new();
          let mut table_images = Vec::new();
          let header_rows = table
            .rows
            .iter()
            .filter(|row| row.props.del.is_none())
            .take_while(|row| row.props.header)
            .count();
          let has_visible_rows = table.rows.iter().any(|row| row.props.del.is_none());
          if has_visible_rows
            && (table.props.borders.is_some()
              || table.props.cell_margins.is_some()
              || table.props.style.is_some()
              || table
                .rows
                .iter()
                .filter(|row| row.props.del.is_none())
                .flat_map(|row| &row.cells)
                .any(|cell| cell.props.shading.is_some()))
          {
            self.warn("table_style_normalized");
          }
          let mut merged = false;
          let mut grid_offsets = false;
          let max_table_cells = self.max_blocks.saturating_mul(2).clamp(10_000, 100_000);
          let mut max_cols = 0usize;
          for row in &table.rows {
            if row.props.del.is_some() {
              continue;
            }
            let first = row.first_grid().min(MAX_IMPORT_TABLE_COLS);
            let mut cells = vec![Vec::new(); first];
            grid_offsets |= row.first_grid() > 0 || row.grid_after() > 0;
            for cell in &row.cells {
              if cells.len() >= MAX_IMPORT_TABLE_COLS {
                grid_offsets = true;
                break;
              }
              merged |= cell.span() > 1 || cell.props.vmerge != wordcraft_doc::props::VMerge::None;
              let mut text = Vec::new();
              for block in &cell.blocks {
                if let Block::Para(p) = &**block {
                  if !text.is_empty() {
                    text.push(YjsTextSegment::plain("\n"));
                  }
                  let (paragraph, images) = self.segments(p)?;
                  if images.is_empty() {
                    text.extend(paragraph);
                  } else {
                    let mut seg_idx = 0usize;
                    text.reserve(paragraph.len() + images.len());
                    let mut paragraph = paragraph.into_iter();
                    for (position, key, alt) in images {
                      while seg_idx < position {
                        if let Some(seg) = paragraph.next() {
                          text.push(seg);
                        }
                        seg_idx += 1;
                      }
                      text.push(YjsTextSegment::plain(format!("[Image: {alt}]")));
                      table_images.push((key, alt));
                    }
                    text.extend(paragraph);
                  }
                } else {
                  self.warn("nested_table_omitted");
                }
              }
              cells.push(text);
              let extra_span = cell
                .span()
                .saturating_sub(1)
                .min(MAX_IMPORT_TABLE_COLS.saturating_sub(cells.len()));
              cells.extend(std::iter::repeat_n(Vec::new(), extra_span));
            }
            let after = row.grid_after().min(MAX_IMPORT_TABLE_COLS.saturating_sub(cells.len()));
            cells.extend(std::iter::repeat_n(Vec::new(), after));
            max_cols = max_cols.max(cells.len());
            if self
              .table_cells
              .saturating_add(rows.len().saturating_add(1).saturating_mul(max_cols))
              > max_table_cells
            {
              return Err(ImportError::TooLarge);
            }
            rows.push(cells);
          }
          self.table_cells = self.table_cells.saturating_add(rows.len().saturating_mul(max_cols));
          if merged {
            self.warn("merged_cells_normalized");
          }
          if grid_offsets {
            self.warn("table_grid_normalized");
          }
          if !rows.is_empty() {
            if rows.iter().any(|r| {
              r.iter()
                .flatten()
                .any(|s| !s.text.trim().is_empty() || s.latex.is_some() || s.footnote.is_some())
            }) {
              self.usable += 1;
            }
            let level = self.relative_depth(block_indent(block));
            if level == 0 {
              self.builder.push_table_with_header_rows(&rows, header_rows);
            } else {
              let parent = self.builder.parent_at_list_depth(level).map(str::to_owned);
              self
                .builder
                .push_table_under(&rows, &[], parent.as_deref(), Some(header_rows));
            }
            for (key, alt) in table_images {
              self.check_block_budget()?;
              self.builder.push_image(&key, &alt);
              self.usable += 1;
              self.warn("table_image_structure_normalized");
            }
          }
        }
      }
      if self.builder.block_count() > previous_count
        && let Some(id) = self.builder.last_created_block_id()
      {
        self.record_bookmarks(block, &id);
      }
      index += if paired_caption { 2 } else { 1 };
    }
    Ok(())
  }

  fn map_secondary_stories(&mut self) -> Result<(), ImportError> {
    // Secondary Word stories are not live Myoxus review/layout state. Retain
    // their readable text as ordinary, labelled page content instead.
    for (id, part) in &self.source.parts {
      if self.notes.contains_key(id) {
        continue;
      }
      // A deleted/hidden anchor or an orphan Word story must not resurrect its
      // note or text-box body as visible prose after accepting revisions.
      if matches!(
        part.kind,
        wordcraft_doc::PartKind::Footnote | wordcraft_doc::PartKind::Endnote | wordcraft_doc::PartKind::Comment
      ) {
        continue;
      }
      if matches!(
        part.kind,
        wordcraft_doc::PartKind::Header | wordcraft_doc::PartKind::Footer
      ) && !self.active_headers_footers.contains(id)
      {
        continue;
      }
      if matches!(part.kind, wordcraft_doc::PartKind::TextBox) && !self.referenced_textboxes.contains(id) {
        continue;
      }
      self.check_block_budget()?;
      let kind = match part.kind {
        wordcraft_doc::PartKind::Header => "header",
        wordcraft_doc::PartKind::Footer => "footer",
        wordcraft_doc::PartKind::Footnote => "footnote",
        wordcraft_doc::PartKind::Endnote => "endnote",
        wordcraft_doc::PartKind::Comment => "comment",
        wordcraft_doc::PartKind::TextBox => "text_box",
      };
      let mut lines = Vec::new();
      for block in &part.blocks {
        match &**block {
          Block::Para(p) => lines.push(visible_plain_text(self.source, p)),
          Block::Table(table) => {
            if table.rows.iter().any(|row| row.props.del.is_none()) {
              self.warn("secondary_table_normalized");
            }
            for row in table.rows.iter().filter(|row| row.props.del.is_none()) {
              let cells: Vec<String> = row
                .cells
                .iter()
                .map(|cell| {
                  cell
                    .blocks
                    .iter()
                    .filter_map(|block| {
                      if let Block::Para(p) = &**block {
                        let text = visible_plain_text(self.source, p);
                        (!text.trim().is_empty()).then_some(text)
                      } else {
                        None
                      }
                    })
                    .collect::<Vec<_>>()
                    .join(" ")
                })
                .collect();
              if cells.iter().any(|cell| !cell.trim().is_empty()) {
                lines.push(cells.join(" | "));
              }
            }
          }
        }
      }
      let body = lines
        .into_iter()
        .filter(|text| !text.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n");
      if !body.is_empty() {
        self
          .builder
          .push_paragraph(&[YjsTextSegment::plain(format!("[Word {kind}] {body}"))]);
        self.warn("secondary_story_normalized");
        self.usable += 1;
        self.check_block_budget()?;
      }
    }
    Ok(())
  }

  fn map_paragraph(&mut self, para: &Paragraph) -> Result<(), ImportError> {
    self.map_paragraph_inner(para, false)
  }

  fn map_paragraph_inner(&mut self, para: &Paragraph, suppress_heading: bool) -> Result<(), ImportError> {
    self.check_block_budget()?;
    // A display equation can share a source paragraph with surrounding prose.
    // Split using Wordcraft's rich paragraph operation, never plain text slicing.
    let mut displays = Vec::new();
    let mut runs = para.run_ranges().peekable();
    let mut field_hidden_stack: Vec<bool> = Vec::new();
    for (offset, object) in para.objects_with_offsets() {
      match object {
        InlineObject::FieldStart { instr, .. } => {
          field_hidden_stack.push(is_non_displaying_word_field(instr));
          continue;
        }
        InlineObject::FieldEnd => {
          field_hidden_stack.pop();
          continue;
        }
        _ => {}
      }
      if field_hidden_stack.iter().any(|hidden| *hidden) {
        continue;
      }
      if !matches!(object, InlineObject::Equation { display: true, .. }) {
        continue;
      }
      while runs.peek().is_some_and(|(range, _)| range.end <= offset) {
        runs.next();
      }
      if runs
        .peek()
        .filter(|(range, _)| range.contains(&offset))
        .is_some_and(|(_, props)| {
          let props = self.source.styles.resolve_char(para.props.style.as_deref(), props);
          !props.hidden && props.del.is_none()
        })
      {
        displays.push(offset);
      }
    }
    if !displays.is_empty() {
      if self.builder.block_count().saturating_add(displays.len()) > self.max_blocks {
        return Err(ImportError::TooLarge);
      }
      // Split from the back so each `split_off` moves only the trailing piece (O(N) total).
      let mut head = para.clone();
      let mut steps: Vec<(Paragraph, Paragraph)> = Vec::with_capacity(displays.len());
      for offset in displays.into_iter().rev() {
        let tail = head
          .split_off(offset + wordcraft_doc::para::OBJ.len_utf8())
          .map_err(|_| ImportError::Conversion)?;
        let equation = head.split_off(offset).map_err(|_| ImportError::Conversion)?;
        steps.push((equation, tail));
      }
      let suppress_repeated_list = |tail: &mut Paragraph| {
        tail.props.numbering = Some(wordcraft_doc::props::NumRef { num: 0, level: 0 });
        tail.props.outline_level = None;
      };
      let mut emitted_head = false;
      if paragraph_has_visible_content(self.source, &head) {
        self.map_paragraph_inner(&head, suppress_heading)?;
        emitted_head = true;
      }
      let level = self.relative_depth(para.props.indent_left.unwrap_or(0.0));
      for (equation, mut tail) in steps.into_iter().rev() {
        self.check_block_budget()?;
        let InlineObject::Equation { math, linear, .. } = equation.object_at(0).expect("split equation") else {
          return Err(ImportError::Conversion);
        };
        let source = math::equation_to_latex(math, linear);
        let parent = self.builder.parent_at_list_depth(level).map(str::to_owned);
        if let Some(source) = source {
          self.builder.push_latex_under(&source, parent.as_deref());
          self.usable += 1;
        } else if !linear.trim().is_empty() {
          self.builder.push_paragraph_under(
            &[YjsTextSegment::plain(format!("[Formula: {linear}]"))],
            parent.as_deref(),
          );
          self.warn("formula_structure_normalized");
          self.usable += 1;
        } else {
          self.warn("formula_omitted");
        }
        if paragraph_has_visible_content(self.source, &tail) {
          if emitted_head {
            suppress_repeated_list(&mut tail);
          }
          self.map_paragraph_inner(&tail, suppress_heading || emitted_head)?;
          emitted_head = true;
        }
      }
      return Ok(());
    }
    let checked = leading_checkbox(self.source, para);
    let (segments, images) = self.segments_with_task(para, checked.is_some())?;
    self.map_paragraph_content(para, segments, images, checked, suppress_heading)
  }

  fn map_paragraph_content(
    &mut self,
    para: &Paragraph,
    mut segments: Vec<YjsTextSegment>,
    mut images: Vec<(usize, String, String)>,
    checked: Option<bool>,
    suppress_heading: bool,
  ) -> Result<(), ImportError> {
    if checked.is_some() {
      let mut removed = 0usize;
      while let Some(first) = segments.get_mut(removed) {
        if first.latex.is_some() || first.footnote.is_some() {
          break;
        }
        first.text = first.text.trim_start().to_string();
        if !first.text.is_empty() {
          break;
        }
        removed += 1;
      }
      if removed > 0 {
        segments.drain(..removed);
        for (end, _, _) in &mut images {
          *end = end.saturating_sub(removed);
        }
      }
    }
    let resolved = self.source.styles.resolve_para(&para.props);
    let outline_level = (!suppress_heading).then_some(resolved.outline_level).flatten();
    let plain = segments
      .iter()
      .all(|segment| segment.text.trim().is_empty() && segment.latex.is_none() && segment.footnote.is_none());
    if plain
      && checked.is_none()
      && images.is_empty()
      && resolved.borders.as_ref().is_some_and(|borders| {
        borders.bottom.is_some_and(|border| border.is_visible())
          && borders.top.is_none()
          && borders.left.is_none()
          && borders.right.is_none()
      })
    {
      self.builder.push_divider();
      self.usable += 1;
      self.warn("border_divider_normalized");
      return Ok(());
    }
    if !plain || checked.is_some() {
      self.usable += 1;
    }
    if images.is_empty() {
      self.emit_text(
        &segments,
        resolved.numbering,
        outline_level,
        &resolved.style,
        checked,
        para.props.indent_left.unwrap_or(0.0),
      );
    } else {
      let mut start = 0;
      let mut emitted_primary = false;
      for (end, key, alt) in images {
        self.check_block_budget()?;
        let end = end.min(segments.len());
        if end > start {
          if !emitted_primary {
            self.emit_text(
              &segments[start..end],
              resolved.numbering,
              outline_level,
              &resolved.style,
              checked,
              para.props.indent_left.unwrap_or(0.0),
            );
            emitted_primary = true;
          } else {
            self.builder.push_paragraph(&segments[start..end]);
          }
        }
        self.builder.push_image(&key, &alt);
        self.usable += 1;
        start = end;
      }
      if start < segments.len() {
        if !emitted_primary {
          self.emit_text(
            &segments[start..],
            resolved.numbering,
            outline_level,
            &resolved.style,
            checked,
            para.props.indent_left.unwrap_or(0.0),
          );
          emitted_primary = true;
        } else {
          self.builder.push_paragraph(&segments[start..]);
        }
      }
      if !emitted_primary && checked.is_some() {
        self.emit_text(
          &[],
          resolved.numbering,
          outline_level,
          &resolved.style,
          checked,
          para.props.indent_left.unwrap_or(0.0),
        );
      }
      if !segments.is_empty() {
        self.warn("inline_image_structure_normalized");
      }
    }
    Ok(())
  }

  fn emit_text(
    &mut self,
    segments: &[YjsTextSegment],
    numbering: Option<wordcraft_doc::props::NumRef>,
    outline: Option<u8>,
    style: &str,
    checked: Option<bool>,
    indent: f32,
  ) {
    if let Some(checked) = checked {
      if numbering.is_some_and(|number| number.num != 0) {
        self.warn("task_numbering_normalized");
      }
      let level = numbering
        .filter(|n| n.num != 0)
        .map_or(self.relative_depth(indent), |number| number.level.min(8) as usize);
      self.builder.push_list_item(segments, false, level, Some(checked));
    } else if let Some(number) = numbering.filter(|n| n.num != 0) {
      if let Some((_, level)) = self
        .counters
        .next_label(&self.source.numbering, number.num, number.level)
      {
        if level.format == NumFormat::None {
          self.builder.push_paragraph(segments);
          return;
        }
        let ordered = level.format != NumFormat::Bullet;
        if ordered && level.format != NumFormat::Decimal {
          self.warn("numbering_style_normalized");
        }
        let order = ordered
          .then(|| {
            self
              .counters
              .values(&self.source.numbering, number.num)
              .map(|v| v[number.level.min(8) as usize] as u64)
          })
          .flatten();
        if number.level > 8 {
          self.warn("list_depth_normalized");
        }
        self
          .builder
          .push_list_item_with_order(segments, ordered, number.level.min(8) as usize, None, order);
      } else {
        self.builder.push_paragraph(segments);
      }
    } else if self.relative_depth(indent) > 0 {
      let parent = self
        .builder
        .parent_at_list_depth(self.relative_depth(indent))
        .map(str::to_owned);
      if matches!(style, "Quote" | "IntenseQuote") {
        self.builder.push_quote_under(segments, parent.as_deref());
      } else {
        self.builder.push_paragraph_typed_under(
          segments,
          outline.filter(|level| *level < 6).map(|level| level + 1),
          parent.as_deref(),
        );
      }
    } else if let Some(level) = outline.filter(|level| *level < 6) {
      self.builder.push_heading(level + 1, segments);
    } else if matches!(style, "Quote" | "IntenseQuote") {
      self.builder.push_quote(segments);
    } else {
      if outline.is_some_and(|level| level >= 6) {
        self.warn("heading_level_normalized");
      }
      self.builder.push_paragraph(segments);
    }
  }

  fn segments(&mut self, para: &Paragraph) -> Result<(Vec<YjsTextSegment>, Vec<(usize, String, String)>), ImportError> {
    self.segments_with_task(para, false)
  }

  fn segments_with_task(
    &mut self,
    para: &Paragraph,
    task: bool,
  ) -> Result<(Vec<YjsTextSegment>, Vec<(usize, String, String)>), ImportError> {
    let mut result = Vec::new();
    let mut pictures = Vec::new();
    let mut checkbox_depth = 0usize;
    let mut strip_note_ref_separator = false;
    let mut field_hidden_stack: Vec<bool> = Vec::new();
    let mut objects = para.objects_with_offsets().peekable();
    fn push_text_slice(
      slice: &str,
      resolved: &wordcraft_doc::resolve::ResolvedChar,
      strip_note_ref_separator: &mut bool,
      out: &mut Vec<YjsTextSegment>,
    ) {
      let mut text = slice;
      if *strip_note_ref_separator {
        *strip_note_ref_separator = false;
        if let Some(rest) = text.strip_prefix(' ').or_else(|| text.strip_prefix('\t')) {
          text = rest;
        }
      }
      if !text.is_empty() {
        out.push(Mapper::segment(text, resolved));
      }
    }
    for (range, props) in para.run_ranges() {
      let resolved = self.source.styles.resolve_char(para.props.style.as_deref(), props);
      if resolved.del.is_some() || resolved.hidden {
        while objects.peek().is_some_and(|(pos, _)| *pos < range.end) {
          if let Some((pos, obj)) = objects.next()
            && pos >= range.start
          {
            match obj {
              InlineObject::ControlStart { .. } if checkbox_depth > 0 => checkbox_depth += 1,
              InlineObject::ControlEnd if checkbox_depth > 0 => checkbox_depth -= 1,
              InlineObject::FieldStart { instr, .. } => {
                field_hidden_stack.push(is_non_displaying_word_field(instr));
              }
              InlineObject::FieldEnd => {
                field_hidden_stack.pop();
              }
              _ => {}
            }
          }
        }
        continue;
      }
      if resolved.link.as_ref().is_some_and(|link| {
        !link.starts_with('#')
          && !url::Url::parse(link).is_ok_and(|url| matches!(url.scheme(), "https" | "http" | "mailto"))
      }) {
        self.warn("link_destination_normalized");
      }
      let Some(text) = para.text.get(range.clone()) else {
        self.warn("invalid_run_omitted");
        continue;
      };
      let mut start = 0;
      for (offset, character) in text.char_indices() {
        if character != wordcraft_doc::para::OBJ {
          continue;
        }
        let in_hidden_field = field_hidden_stack.iter().any(|hidden| *hidden);
        if offset > start && checkbox_depth == 0 && !in_hidden_field {
          push_text_slice(
            &text[start..offset],
            &resolved,
            &mut strip_note_ref_separator,
            &mut result,
          );
        }
        let absolute = range.start + offset;
        while objects.peek().is_some_and(|(pos, _)| *pos < absolute) {
          objects.next();
        }
        let current_object = objects
          .peek()
          .filter(|(pos, _)| *pos == absolute)
          .map(|(_, object)| *object);
        if current_object.is_some() {
          objects.next();
        }
        if let Some(InlineObject::FieldStart { instr, .. }) = current_object {
          field_hidden_stack.push(is_non_displaying_word_field(instr));
          start = offset + character.len_utf8();
          continue;
        }
        if matches!(current_object, Some(InlineObject::FieldEnd)) {
          field_hidden_stack.pop();
          start = offset + character.len_utf8();
          continue;
        }
        if checkbox_depth > 0 || in_hidden_field {
          match current_object {
            Some(InlineObject::ControlStart { .. }) if checkbox_depth > 0 => checkbox_depth += 1,
            Some(InlineObject::ControlEnd) if checkbox_depth > 0 => checkbox_depth -= 1,
            _ => {}
          }
          start = offset + character.len_utf8();
          continue;
        }
        match current_object {
          Some(InlineObject::Image { alt, float, .. })
            if !float.hidden
              && para.props.style.as_deref() == Some("MyoxusCallout")
              && absolute == 0
              && alt.starts_with("Callout icon: ") =>
          {
            // Decorative callout art returns to readable inline text, never an
            // extra native image child that would change the content hierarchy.
            result.push(Self::segment(alt.trim_start_matches("Callout icon: "), &resolved));
            self.warn("callout_icon_normalized");
          }
          Some(InlineObject::BookmarkStart { .. } | InlineObject::BookmarkEnd { .. }) => {}
          Some(InlineObject::CommentEnd { id }) if self.current_note.is_none() => {
            if let Some((definition, label, _)) = self
              .source
              .comments
              .get(id)
              .and_then(|comment| self.notes.get(&comment.part))
            {
              let mut segment = YjsTextSegment::plain(" ");
              segment.footnote = Some(serde_json::json!({"label":label,"definitionId":definition}));
              result.push(segment);
            } else {
              self.warn("missing_comment_omitted");
            }
          }
          Some(InlineObject::Equation { math, linear, display }) => {
            if let Some(source) = math::equation_to_latex(math, linear) {
              let mut segment = YjsTextSegment::plain(" ");
              segment.latex = Some(source);
              result.push(segment);
              if *display {
                self.warn("formula_placement_normalized");
              }
            } else if !linear.trim().is_empty() {
              result.push(YjsTextSegment::plain(format!("[Formula: {linear}]")));
              self.warn("formula_structure_normalized");
            } else {
              self.warn("formula_omitted");
            }
          }
          Some(InlineObject::Field { instr, .. })
            if self.current_note.is_none()
              && note_field_target(instr)
                .and_then(|name| self.note_bookmarks.get(name))
                .is_some_and(|id| self.notes.contains_key(id)) =>
          {
            let id = self.note_bookmarks[note_field_target(instr).expect("matched note field")];
            let (definition, label, _) = &self.notes[&id];
            let mut segment = YjsTextSegment::plain(" ");
            segment.footnote = Some(serde_json::json!({"label": label, "definitionId": definition}));
            result.push(segment);
          }
          Some(InlineObject::NoteRef { id, kind, custom }) => {
            // Word writes the note's own number as a self-reference in its body.
            // It is decoration, not a second native anchor or a nested note.
            if self.current_note == Some(*id) {
              if result.is_empty() {
                strip_note_ref_separator = true;
              }
            } else if self.current_note.is_none() {
              if let Some((definition, label, _)) = self.notes.get(id).filter(|(_, _, placement)| {
                (*placement == yjs::footnote::FootnotePlacement::Footnote)
                  == (*kind == wordcraft_doc::para::NoteKind::Footnote)
              }) {
                let mut segment = YjsTextSegment::plain(" ");
                segment.footnote = Some(serde_json::json!({"label": label, "definitionId": definition}));
                result.push(segment);
                if !custom.is_empty() {
                  self.warn("note_numbering_normalized");
                }
              } else {
                result.push(YjsTextSegment::plain("[Note]"));
                self.warn("missing_note_normalized");
              }
            } else {
              result.push(YjsTextSegment::plain("[Note]"));
              self.warn("nested_note_normalized");
            }
          }
          Some(InlineObject::Image {
            media, alt, ole, float, ..
          }) => {
            if float.hidden {
              start = offset + character.len_utf8();
              continue;
            }
            if ole.is_some() {
              self.warn("embedded_object_normalized");
            }
            // Repeated drawing references reuse validated bytes or prior rejections.
            // Without caching rejections too, many anchors to one bad image would repeat full decodes.
            if let Some(cached) = self.media_keys.get(media) {
              match cached {
                Ok(key) => pictures.push((result.len(), key.clone(), alt.clone())),
                Err(vector_media::MediaReject::Unreadable) => {
                  if !alt.is_empty() {
                    result.push(YjsTextSegment::plain(format!("[Image: {alt}]")));
                  }
                  self.warn("unreadable_image_omitted");
                }
                Err(vector_media::MediaReject::Unsupported) => {
                  if !alt.is_empty() {
                    result.push(YjsTextSegment::plain(format!("[Image: {alt}]")));
                  }
                  self.warn("unsupported_image_omitted");
                }
              }
              start = offset + character.len_utf8();
              continue;
            }
            if let Some(bytes) = self.source.media.get(media) {
              let paired_svg = self
                .source
                .svg_images
                .get(media)
                .and_then(|svg_key| self.source.media.get(svg_key))
                .map(|svg_bytes| svg_bytes.as_slice());
              let media_limits = vector_media::MediaLimits::from_max_asset_bytes(self.max_asset_bytes);
              match vector_media::normalize_imported_media(bytes, paired_svg, self.visuals, &media_limits) {
                Ok(normalized) => {
                  for code in normalized.warnings {
                    self.warn(code);
                  }
                  let checksum = hex::encode(Sha256::digest(&normalized.bytes));
                  let key = format!("docx-import/{checksum}.{}", normalized.ext);
                  if !self.assets.contains_key(&key) {
                    self.asset_bytes = self
                      .asset_bytes
                      .checked_add(normalized.bytes.len() as u64)
                      .ok_or(ImportError::TooLarge)?;
                    if self.assets.len() >= self.max_assets || self.asset_bytes > self.max_asset_bytes {
                      return Err(ImportError::TooLarge);
                    }
                    self.assets.insert(
                      key.clone(),
                      Asset {
                        bytes: normalized.bytes,
                        key: key.clone(),
                        mime: normalized.mime,
                        checksum,
                      },
                    );
                  }
                  self.media_keys.insert(media.clone(), Ok(key.clone()));
                  pictures.push((result.len(), key, alt.clone()));
                }
                Err(reject @ vector_media::MediaReject::Unreadable) => {
                  self.media_keys.insert(media.clone(), Err(reject));
                  if !alt.is_empty() {
                    result.push(YjsTextSegment::plain(format!("[Image: {alt}]")));
                  }
                  self.warn("unreadable_image_omitted");
                }
                Err(reject @ vector_media::MediaReject::Unsupported) => {
                  self.media_keys.insert(media.clone(), Err(reject));
                  if !alt.is_empty() {
                    result.push(YjsTextSegment::plain(format!("[Image: {alt}]")));
                  }
                  self.warn("unsupported_image_omitted");
                }
              }
            } else {
              if !alt.is_empty() {
                result.push(YjsTextSegment::plain(format!("[Image: {alt}]")));
              }
              self.warn("missing_image_omitted");
            }
          }
          Some(InlineObject::Graphic { alt, float, .. }) => {
            if float.hidden {
              start = offset + character.len_utf8();
              continue;
            }
            if !alt.is_empty() {
              result.push(YjsTextSegment::plain(format!("[Diagram: {alt}]")));
            }
            self.warn("diagram_normalized");
          }
          Some(InlineObject::Shape { float, .. } | InlineObject::Group { float, .. }) if float.hidden => {}
          Some(InlineObject::ControlStart { control }) => {
            if let wordcraft_doc::ControlKind::CheckBox { checked, .. } = control.kind {
              if !task {
                result.push(YjsTextSegment::plain(if checked { "[x]" } else { "[ ]" }));
                self.warn("checkbox_normalized");
              }
              checkbox_depth = 1;
            }
          }
          Some(InlineObject::Field { instr, .. }) if is_non_displaying_word_field(instr) => {}
          Some(
            InlineObject::ControlEnd
            | InlineObject::CommentStart { .. }
            | InlineObject::CommentEnd { .. }
            | InlineObject::FieldStart { .. }
            | InlineObject::FieldEnd,
          ) => {}
          Some(other) => {
            let label = other.plain_text();
            if !label.is_empty() {
              result.push(YjsTextSegment::plain(label));
              self.warn("inline_object_normalized");
            } else {
              self.warn("inline_object_omitted");
            }
          }
          None => self.warn("missing_inline_object_omitted"),
        }
        start = offset + character.len_utf8();
      }
      if start < text.len() && checkbox_depth == 0 && !field_hidden_stack.iter().any(|hidden| *hidden) {
        push_text_slice(&text[start..], &resolved, &mut strip_note_ref_separator, &mut result);
      }
    }
    if checkbox_depth > 0 {
      self.warn("checkbox_body_omitted");
    }
    Ok((result, pictures))
  }
}

fn expand_callout_frames(
  blocks: &[std::sync::Arc<Block>],
  offset: f32,
  depth: usize,
  out: &mut Vec<std::sync::Arc<Block>>,
) -> Result<(), ImportError> {
  if depth > 64 {
    return Err(ImportError::TooLarge);
  }
  for block in blocks {
    if let Block::Table(table) = &**block
      && let Some(cell) = callout_frame_cell(table)
    {
      let mut content = cell.blocks.clone();
      // Rejoin the exported title/body pair before decoding native hierarchy.
      if let [first, second, ..] = content.as_slice()
        && let (Block::Para(header), Block::Para(body)) = (&**first, &**second)
        && header.props.style.as_deref() == Some("MyoxusCallout")
        && body.props.style.as_deref() == Some("MyoxusCallout")
      {
        let mut header = header.clone();
        header
          .insert_text(header.text.len(), "\n", &Default::default())
          .map_err(|_| ImportError::Conversion)?;
        header.append(body.clone());
        content.splice(0..2, [wordcraft_doc::para_block(header)]);
      }
      // ODT `craft-flow` tables drop `table.props.indent`; restore at least one
      // `CONTENT_INDENT` step on child tables (nested callouts or data tables)
      // inside a callout frame when their indent was lost to `0.0`.
      for child in content.iter_mut().skip(1) {
        if matches!(&**child, Block::Table(_))
          && block_indent(child) == 0.0
          && let Block::Table(t) = std::sync::Arc::make_mut(child)
        {
          t.props.indent = Some(CONTENT_INDENT);
        }
      }
      expand_callout_frames(&content, offset + block_indent(block), depth + 1, out)?;
    } else if offset != 0.0 {
      let mut moved = block.clone();
      let indent = block_indent(block) + offset;
      match std::sync::Arc::make_mut(&mut moved) {
        Block::Para(p) => p.props.indent_left = Some(indent),
        Block::Table(t) => t.props.indent = Some(indent),
      }
      out.push(moved);
    } else {
      out.push(block.clone());
    }
  }
  Ok(())
}

fn block_indent(block: &Block) -> f32 {
  let value = match block {
    Block::Para(paragraph) => paragraph.props.indent_left,
    Block::Table(table) => table.props.indent,
  }
  .unwrap_or(0.0);
  if value.is_finite() { value.max(0.0) } else { 0.0 }
}

/// Only a leading, balanced, single checkbox becomes a Task. Inline form
/// controls in prose/tables retain a labelled checked-state normalization.
fn leading_checkbox(source: &Document, paragraph: &Paragraph) -> Option<bool> {
  let (offset, object) = paragraph.objects_with_offsets().next()?;
  let InlineObject::ControlStart { control } = object else {
    return None;
  };
  let wordcraft_doc::ControlKind::CheckBox { checked, .. } = control.kind else {
    return None;
  };
  if !paragraph.text[..offset].trim().is_empty() {
    return None;
  }
  let (_, props) = paragraph.run_ranges().find(|(range, _)| range.contains(&offset))?;
  let props = source.styles.resolve_char(paragraph.props.style.as_deref(), props);
  if props.hidden || props.del.is_some() {
    return None;
  }
  if paragraph.objects.iter().filter(|object| matches!(object, InlineObject::ControlStart { control } if matches!(control.kind, wordcraft_doc::ControlKind::CheckBox { .. }))).count() != 1 { return None; }
  let mut depth = 0usize;
  for object in &paragraph.objects {
    match object {
      InlineObject::ControlStart { .. } => depth += 1,
      InlineObject::ControlEnd if depth > 0 => {
        depth -= 1;
        if depth == 0 {
          return Some(checked);
        }
      }
      _ => {}
    }
  }
  None
}

fn note_field_target(instruction: &str) -> Option<&str> {
  let mut words = instruction.split_ascii_whitespace();
  let kind = words.next()?;
  if !kind.eq_ignore_ascii_case("NOTEREF") && !kind.eq_ignore_ascii_case("REF") {
    return None;
  }
  let name = words.next()?.trim_matches('"');
  (!name.is_empty()
    && name
      .chars()
      .all(|character| character.is_alphanumeric() || character == '_'))
  .then_some(name)
}

#[cfg(test)]
mod tests {
  use super::*;
  use image::{DynamicImage, ImageFormat};
  use std::{io::Cursor, sync::Arc};
  use wordcraft_doc::{
    Cell, CharProps, Paragraph, Row, Table,
    numbering::ListKind,
    para_block,
    props::{Border, Borders, NumRef},
  };
  use yrs::{Doc as YDoc, Map, ReadTxn, Transact, Update, updates::decoder::Decode};

  #[test]
  fn imported_word_content_is_an_editable_page_with_the_original_title_and_number() {
    let mut document = Document::new();
    document.core.title = "Canonical title".into();
    let mut heading = Paragraph::with_text("Leading heading", CharProps::default()).styled("Heading1");
    heading
      .insert_text(
        heading.text.len(),
        " intact",
        &CharProps {
          bold: Some(true),
          underline: Some(wordcraft_doc::props::Underline::Single),
          ..Default::default()
        },
      )
      .unwrap();
    let num = Arc::make_mut(&mut document.numbering).add_list(ListKind::Numbered);
    Arc::make_mut(&mut document.numbering).abstracts[0].levels[0].start = 4;
    let mut item = Paragraph::with_text("Nested entry", CharProps::default());
    item.props.numbering = Some(NumRef { num, level: 0 });
    document.body = vec![para_block(heading), para_block(item)];
    let bytes = wordcraft_docx::write(&document).expect("write real Word package");
    let imported = prepare_docx(&bytes, "fallback.docx").expect("import Word document");
    assert_eq!(imported.title, "Canonical title");
    let extracted = yjs::extract_text_from_yjs(&imported.snapshot).expect("extract native page");
    assert_eq!(extracted.title.as_deref(), Some("Canonical title"));
    assert!(extracted.markdown.contains("Leading heading"));
    assert!(extracted.markdown.contains("intact"));
    assert!(extracted.markdown.contains("Nested entry"));
    let fragment = crate::doc::document_fragment_from_yjs(&imported.snapshot).expect("native fragment");
    assert!(matches!(
      fragment.blocks.first(),
      Some(crate::doc::DocumentFragmentBlock::Heading { level: 1, .. })
    ));
    assert!(matches!(
      fragment.blocks.get(1),
      Some(crate::doc::DocumentFragmentBlock::ListItem { .. })
    ));
    let ydoc = YDoc::new();
    ydoc
      .transact_mut()
      .apply_update(Update::decode_v1(&imported.snapshot).unwrap())
      .unwrap();
    let txn = ydoc.transact();
    let blocks = txn.get_map("blocks").unwrap();
    assert!(blocks.iter(&txn).any(|(_, block)| match block {
      yrs::Out::YMap(block) => matches!(block.get(&txn, "prop:order"), Some(yrs::Out::Any(yrs::Any::Number(value))) if value.as_f64() == Some(4.0)),
      _ => false,
    }));
    let exported = super::export::encode_test_snapshot(&imported.snapshot, &imported.assets);
    let word = wordcraft_docx::read(&exported.bytes).expect("exported package is readable Word");
    assert_eq!(word.core.title, "Canonical title");
    let Block::Para(heading) = &*word.body[0] else {
      panic!("heading paragraph");
    };
    assert_eq!(word.styles.resolve_para(&heading.props).outline_level, Some(0));
    assert!(
      heading
        .run_ranges()
        .any(|(_, props)| props.bold == Some(true) && props.underline == Some(wordcraft_doc::props::Underline::Single))
    );
    assert_eq!(
      word
        .styles
        .resolve_char(heading.props.style.as_deref(), &CharProps::default())
        .font,
      "Test Heading"
    );
    let Block::Para(item) = &*word.body[1] else {
      panic!("list paragraph");
    };
    let number = word.styles.resolve_para(&item.props).numbering.unwrap();
    let mut counters = Counters::default();
    assert_eq!(
      counters
        .next_label(&word.numbering, number.num, number.level)
        .unwrap()
        .0,
      "4."
    );
  }

  #[test]
  fn empty_or_non_word_input_is_not_a_successful_document() {
    assert!(matches!(
      prepare_docx(b"not a Word document", "wrong.docx"),
      Err(ImportError::Invalid)
    ));
    let blank = wordcraft_docx::write(&Document::new()).expect("write empty Word document");
    assert!(matches!(prepare_docx(&blank, "blank.docx"), Err(ImportError::Empty)));
  }

  #[test]
  fn local_word_notes_keep_rich_bodies_placement_and_repeated_anchor_identity() {
    let mut document = Document::new();
    document.core.title = "Local Word notes".into();
    document.settings.endnote_format = NumFormat::Decimal;
    let mut table = Table::default();
    let mut cell = Cell::empty();
    cell.blocks = vec![para_block(Paragraph::with_text(
      "Note table cell",
      CharProps {
        italic: Some(true),
        ..Default::default()
      },
    ))];
    table.rows.push(Row {
      cells: vec![cell],
      ..Default::default()
    });
    table.grid = vec![200.0];
    let note_list = Arc::make_mut(&mut document.numbering).add_list(ListKind::Bullet);
    let mut first_item = Paragraph::with_text("First note list item", CharProps::default());
    first_item.props.numbering = Some(NumRef {
      num: note_list,
      level: 0,
    });
    let mut second_item = Paragraph::with_text("Second note list item", CharProps::default());
    second_item.props.numbering = Some(NumRef {
      num: note_list,
      level: 0,
    });
    let foot = document.add_part(
      wordcraft_doc::PartKind::Footnote,
      vec![
        para_block(Paragraph::with_text(
          "Rich footnote body",
          CharProps {
            bold: Some(true),
            ..Default::default()
          },
        )),
        Arc::new(Block::Table(table)),
        para_block(first_item),
        para_block(second_item),
      ],
    );
    let end = document.add_part(
      wordcraft_doc::PartKind::Endnote,
      vec![para_block(Paragraph::with_text(
        "Linked endnote body",
        CharProps {
          link: Some("https://example.com/notes".into()),
          ..Default::default()
        },
      ))],
    );
    let hidden = document.add_part(
      wordcraft_doc::PartKind::Footnote,
      vec![para_block(Paragraph::with_text(
        "Hidden note must not reappear",
        CharProps::default(),
      ))],
    );
    let mut paragraph = Paragraph::with_text("Before notes ", CharProps::default());
    for (index, (id, kind)) in [
      (foot, wordcraft_doc::para::NoteKind::Footnote),
      (foot, wordcraft_doc::para::NoteKind::Footnote),
      (end, wordcraft_doc::para::NoteKind::Endnote),
    ]
    .into_iter()
    .enumerate()
    {
      if index == 0 {
        paragraph
          .insert_object(
            paragraph.text.len(),
            InlineObject::BookmarkStart {
              name: "SourceFootnote".into(),
            },
            &CharProps::default(),
          )
          .unwrap();
      }
      paragraph
        .insert_object(
          paragraph.text.len(),
          InlineObject::NoteRef {
            id,
            kind,
            custom: String::new(),
          },
          &CharProps::default(),
        )
        .unwrap();
      if index == 0 {
        paragraph
          .insert_object(
            paragraph.text.len(),
            InlineObject::BookmarkEnd {
              name: "SourceFootnote".into(),
            },
            &CharProps::default(),
          )
          .unwrap();
      }
      if index > 0 {
        paragraph
          .insert_text(paragraph.text.len(), " after ", &CharProps::default())
          .unwrap();
      }
    }
    paragraph
      .insert_object(
        paragraph.text.len(),
        InlineObject::Field {
          instr: "REF SourceFootnote \\h".into(),
          result: "1".into(),
          locked: false,
          dirty: false,
          code: false,
          form: String::new(),
        },
        &CharProps::default(),
      )
      .unwrap();
    paragraph
      .insert_object(
        paragraph.text.len(),
        InlineObject::NoteRef {
          id: hidden,
          kind: wordcraft_doc::para::NoteKind::Footnote,
          custom: String::new(),
        },
        &CharProps {
          hidden: Some(true),
          ..Default::default()
        },
      )
      .unwrap();
    document.body = vec![para_block(paragraph)];
    let imported = prepare_docx(&wordcraft_docx::write(&document).unwrap(), "notes.docx").unwrap();
    let native_notes = |snapshot: &[u8]| {
      let ir =
        crate::doc::content_projection::project_snapshot_for_export(Uuid::new_v4(), Uuid::new_v4(), "Notes", snapshot)
          .unwrap();
      let definitions = ir
        .document
        .blocks
        .iter()
        .filter_map(|block| match block {
          myoxus_public_render::Block::FootnoteDefinition {
            block_id,
            placement,
            number,
            ..
          } => Some((block_id.clone(), (*placement, *number))),
          _ => None,
        })
        .collect::<BTreeMap<_, _>>();
      let references = ir
        .native_text
        .values()
        .flat_map(|block| &block.fields)
        .flat_map(|field| &field.spans)
        .filter_map(|span| {
          Some((
            span.footnote.as_ref()?.definition_id.clone()?,
            span.text.as_ref().map_or(1, |text| text.chars().count()),
          ))
        })
        .fold(BTreeMap::new(), |mut counts, (id, count)| {
          *counts.entry(id).or_insert(0usize) += count;
          counts
        });
      assert_eq!(definitions.len(), 2);
      assert_eq!(references.len(), 2);
      for (id, count) in references {
        let (placement, number) = definitions[&id];
        assert_eq!(number, Some(1));
        assert_eq!(
          count,
          if placement == Some(yjs::footnote::FootnotePlacement::Footnote) {
            3
          } else {
            1
          }
        );
      }
    };
    native_notes(&imported.snapshot);
    let exported = super::export::encode_test_snapshot(&imported.snapshot, &imported.assets);
    assert!(
      !exported
        .warnings
        .iter()
        .any(|warning| warning.code.starts_with("footnote_"))
    );
    let word = wordcraft_docx::read(&exported.bytes).unwrap();
    assert_eq!(word.last_section.endnote_pr.num_fmt, Some(NumFormat::Decimal));
    assert_eq!(
      word
        .parts
        .values()
        .filter(|part| part.kind == wordcraft_doc::PartKind::Footnote)
        .count(),
      1
    );
    assert_eq!(
      word
        .parts
        .values()
        .filter(|part| part.kind == wordcraft_doc::PartKind::Endnote)
        .count(),
      1
    );
    let Block::Para(paragraph) = &*word.body[0] else {
      panic!("Main note anchors")
    };
    let refs = paragraph
      .objects
      .iter()
      .filter_map(|object| match object {
        InlineObject::NoteRef { id, kind, .. } => Some((*id, *kind)),
        _ => None,
      })
      .collect::<Vec<_>>();
    assert_eq!(refs.len(), 2);
    assert_ne!(refs[0], refs[1]);
    assert_eq!(paragraph.objects.iter().filter(|object| matches!(object, InlineObject::Field { instr, result, .. } if instr.starts_with("NOTEREF ") && result == "1")).count(), 2);
    let foot = &word.parts[&refs[0].0];
    let note_lists = foot
      .blocks
      .iter()
      .filter_map(|block| match &**block {
        Block::Para(paragraph) => paragraph.props.numbering,
        _ => None,
      })
      .collect::<Vec<_>>();
    assert_eq!(note_lists.len(), 2);
    assert!(note_lists.iter().all(|number| number.level == 0));
    let Block::Para(body) = &*foot.blocks[0] else {
      panic!("Rich note paragraph")
    };
    assert!(body.text.contains("Rich footnote body"));
    assert!(body.run_ranges().any(|(_, props)| props.bold == Some(true)));
    assert!(foot.blocks.iter().any(|block| matches!(&**block, Block::Table(table) if table.rows[0].cells[0].blocks.iter().any(|block| matches!(&**block, Block::Para(p) if p.text.contains("Note table cell"))))));
    let end = &word.parts[&refs[1].0];
    assert!(end.blocks.iter().any(|block| matches!(&**block, Block::Para(p) if p.run_ranges().any(|(_, props)| props.link.as_deref() == Some("https://example.com/notes")))));
    let again = prepare_docx(&exported.bytes, "again.docx").unwrap();
    native_notes(&again.snapshot);
    assert!(
      !yjs::extract_text_from_yjs(&again.snapshot)
        .unwrap()
        .markdown
        .contains("Hidden note must not reappear")
    );
  }

  #[test]
  fn named_word_styles_and_checkbox_controls_keep_native_body_hierarchy() {
    use myoxus_public_render::{Block as NativeBlock, PublicListKind};
    let mut builder = YjsDocumentBuilder::new("Structured bodies");
    builder.push_list_item(&[YjsTextSegment::plain("Checked task")], false, 0, Some(true));
    builder.push_list_item(&[YjsTextSegment::plain("Nested pending task")], false, 1, Some(false));
    builder.push_list_item(&[YjsTextSegment::plain("Sibling pending task")], false, 0, Some(false));
    let id = builder.push_callout_under("warning", "Warning title", true, true, None);
    let mut rich_body = YjsTextSegment::plain("Rich callout");
    rich_body.bold = true;
    builder.set_container_body(&id, &[rich_body]);
    let context = builder.enter_content_parent(id);
    let mut rich_child = YjsTextSegment::plain("First child");
    rich_child.italic = true;
    builder.push_paragraph(&[rich_child]);
    let code = "let x = 1;\n\tprintln!(\"{x}\");\n";
    builder.push_code("rust", code);
    let code_id = builder.last_created_block_id().unwrap();
    let nested = builder.push_callout_under("note", "", false, true, None);
    builder.set_container_body(&nested, &[YjsTextSegment::plain("Nested note")]);
    let nested_context = builder.enter_content_parent(nested.clone());
    builder.push_paragraph(&[YjsTextSegment::plain("Nested child")]);
    builder.restore_content_parent(nested_context);
    builder.push_table_with_header_rows(&[vec![vec![YjsTextSegment::plain("Cell under callout")]]], 0);
    builder.push_list_item(&[YjsTextSegment::plain("Callout task")], false, 0, Some(false));
    builder.push_paragraph(&[YjsTextSegment::plain("Last child")]);
    builder.restore_content_parent(context);
    builder.push_paragraph(&[YjsTextSegment::plain("After callout")]);
    let source = YDoc::new();
    let snapshot = {
      let mut txn = source.transact_mut();
      txn.apply_update(Update::decode_v1(&builder.encode()).unwrap()).unwrap();
      let blocks = txn.get_map("blocks").unwrap();
      let Some(yrs::Out::YMap(block)) = blocks.get(&txn, &code_id) else {
        panic!("Native code block")
      };
      block.insert(&mut txn, "prop:lineNumber", true);
      let Some(yrs::Out::YMap(block)) = blocks.get(&txn, &nested) else {
        panic!("Nested callout")
      };
      block.insert(
        &mut txn,
        "prop:icon",
        yrs::Any::from_json(r##"{"type":"myoxus-icon","name":"InformationIcon","color":"#000000"}"##).unwrap(),
      );
      txn.encode_state_as_update_v1(&yrs::StateVector::default())
    };
    let exported = super::export::encode_test_snapshot(&snapshot, &[]);
    assert!(
      exported
        .warnings
        .iter()
        .any(|warning| warning.code == "code_language_normalized")
    );
    assert!(
      exported
        .warnings
        .iter()
        .any(|warning| warning.code == "callout_variant_normalized")
    );
    let mut word = wordcraft_docx::read(&exported.bytes).unwrap();
    assert_eq!(
      word.styles.get("Normal").unwrap().para.line_spacing,
      Some(wordcraft_doc::props::LineSpacing::Multiple(1.0)),
      "Callout and prose lines inherit native Word single spacing"
    );
    let paragraphs = word
      .shown_stories()
      .into_iter()
      .flat_map(|story| word.para_paths(story).into_iter().map(move |path| (story, path)))
      .filter_map(|(story, path)| word.para(story, &path))
      .collect::<Vec<_>>();
    assert_eq!(paragraphs.iter().flat_map(|p| &p.objects)
      .filter(|object| matches!(object, InlineObject::ControlStart { control } if matches!(control.kind, wordcraft_doc::ControlKind::CheckBox { .. }))).count(), 4);
    let frame = word
      .body
      .iter()
      .find_map(|block| match &**block {
        Block::Table(t) if t.props.style.as_deref() == Some(CALLOUT_FRAME_STYLE) => Some(t),
        _ => None,
      })
      .expect("Callout layout frame");
    assert_eq!(frame.props.cell_margins, Some([6.0; 4]));
    let Block::Para(header) = &*frame.rows[0].cells[0].blocks[0] else {
      panic!("Callout title")
    };
    assert_eq!(header.props.keep_next, Some(true));
    assert!(
      header
        .runs
        .iter()
        .any(|run| run.props.position.is_some_and(|offset| (-3.0..=-1.0).contains(&offset))),
      "Inline icon ink is lowered to the header ink centre"
    );
    assert!(
      header
        .objects
        .iter()
        .any(|object| matches!(object, InlineObject::Image { .. }))
    );
    assert_eq!(
      word.svg_images.len(),
      2,
      "Emoji and named callout icons both retain SVG with a raster fallback"
    );
    for (raster, svg) in &word.svg_images {
      let bytes = &word.media[raster];
      let image = image::load_from_memory(bytes).unwrap();
      assert_eq!((image.width(), image.height()), (96, 96));
      assert!(std::str::from_utf8(&word.media[svg]).unwrap().starts_with("<svg"));
    }
    let code_lines = paragraphs
      .iter()
      .copied()
      .filter(|p| p.props.style.as_deref() == Some("MyoxusCode"))
      .collect::<Vec<_>>();
    assert!(code_lines.iter().all(|p| p.props.numbering.is_some()));
    assert_eq!(
      code_lines.iter().map(|p| p.final_text()).collect::<Vec<_>>().join("\n"),
      code
    );
    Arc::make_mut(&mut word.styles).styles.push(wordcraft_doc::Style {
      id: "ForeignCode".into(),
      name: "Foreign code style".into(),
      based_on: Some("MyoxusCode".into()),
      ..Default::default()
    });
    word.body.push(para_block(
      Paragraph::with_text("Ordinary custom style", CharProps::default()).styled("ForeignCode"),
    ));
    let imported = prepare_docx(&wordcraft_docx::write(&word).unwrap(), "structured.docx").unwrap();
    assert!(
      !imported
        .warnings
        .iter()
        .any(|warning| warning.code == "checkbox_normalized")
    );
    let ir = crate::doc::content_projection::project_snapshot_for_export(
      Uuid::new_v4(),
      Uuid::new_v4(),
      "Structured bodies",
      &imported.snapshot,
    )
    .unwrap();
    let NativeBlock::List { list, .. } = &ir.document.blocks[0] else {
      panic!("Tasks must stay a native list");
    };
    assert_eq!(list.kind, PublicListKind::Todo);
    assert_eq!(list.items.len(), 2);
    assert_eq!(list.items[0].todo_checked, Some(true));
    assert_eq!(list.items[1].todo_checked, Some(false));
    let NativeBlock::List { list: nested, .. } = &list.items[0].children[0] else {
      panic!("Nested native task");
    };
    assert_eq!(nested.items.len(), 1);
    assert_eq!(nested.items[0].todo_checked, Some(false));
    let NativeBlock::Callout { text, children, .. } = &ir.document.blocks[1] else {
      panic!("Native callout");
    };
    assert!(text.iter().any(|part| part.text == "Rich callout" && part.bold));
    assert!(text.iter().any(|part| part.text == "Warning title" && part.bold));
    assert_eq!(children.len(), 6);
    assert!(
      matches!(&children[0], NativeBlock::Paragraph { text, .. } if text.iter().any(|part| part.text == "First child" && part.italic))
    );
    assert!(matches!(&children[1], NativeBlock::Code { text, .. } if text == code));
    assert!(matches!(&children[2], NativeBlock::Callout { children, .. } if children.len() == 1));
    assert!(matches!(&children[3], NativeBlock::Table { rows, .. } if rows.len() == 1));
    assert!(matches!(&children[4], NativeBlock::List { list, .. } if list.items[0].todo_checked == Some(false)));
    assert!(
      matches!(&children[5], NativeBlock::Paragraph { text, .. } if text.iter().any(|part| part.text == "Last child"))
    );
    assert!(
      matches!(&ir.document.blocks[2], NativeBlock::Paragraph { text, .. } if text.iter().any(|part| part.text == "After callout"))
    );
    assert!(
      matches!(&ir.document.blocks[3], NativeBlock::Paragraph { text, .. } if text.iter().any(|part| part.text == "Ordinary custom style"))
    );
  }

  #[test]
  fn word_math_roundtrip_keeps_structure_placement_and_complete_limit_fallback() {
    use myoxus_public_render::Block as NativeBlock;
    let inline = r"\frac{x^{2}+1}{\sqrt{y}}";
    let display = r"\sum_{i=1}^{n} i=\frac{n(n+1)}{2}";
    let mut builder = YjsDocumentBuilder::new("Equations");
    let mut marker = YjsTextSegment::plain(" ");
    marker.latex = Some(inline.into());
    builder.push_paragraph(&[
      YjsTextSegment::plain("Before "),
      marker.clone(),
      marker,
      YjsTextSegment::plain(" after"),
    ]);
    builder.push_latex_under(display, None);
    let limited = format!("{}tail-not-to-be-truncated", "x".repeat(9000));
    builder.push_latex_under(&limited, None);
    let exported = super::export::encode_test_snapshot(&builder.encode(), &[]);
    assert_eq!(
      exported
        .warnings
        .iter()
        .find(|warning| warning.code == "formula_structure_normalized")
        .unwrap()
        .count,
      1
    );
    let word = wordcraft_docx::read(&exported.bytes).unwrap();
    let equations = word
      .body
      .iter()
      .filter_map(|block| match &**block {
        Block::Para(paragraph) => Some(paragraph),
        _ => None,
      })
      .flat_map(|paragraph| &paragraph.objects)
      .filter_map(|object| match object {
        InlineObject::Equation { math, display, .. } => Some((math, *display)),
        _ => None,
      })
      .collect::<Vec<_>>();
    assert_eq!(equations.len(), 3);
    assert_eq!(
      equations.iter().map(|(_, display)| *display).collect::<Vec<_>>(),
      vec![false, false, true]
    );
    assert_eq!(
      wordcraft_doc::math_latex::to_latex(&equations[0].0.nodes),
      wordcraft_doc::math_latex::to_latex(&math::from_latex(inline).unwrap().nodes)
    );
    let imported = prepare_docx(&exported.bytes, "equations.docx").unwrap();
    let ir = crate::doc::content_projection::project_snapshot_for_export(
      Uuid::new_v4(),
      Uuid::new_v4(),
      "Equations",
      &imported.snapshot,
    )
    .unwrap();
    assert!(
      matches!(&ir.document.blocks[1], NativeBlock::Code { native_latex: true, text, .. } if math::from_latex(text).unwrap().nodes == math::from_latex(display).unwrap().nodes)
    );
    let field = ir
      .native_text
      .values()
      .flat_map(|block| &block.fields)
      .find(|field| field.spans.iter().any(|span| span.latex.is_some()))
      .unwrap();
    assert_eq!(
      field
        .spans
        .iter()
        .filter(|span| span.latex.is_some())
        .map(|span| span.text.as_ref().unwrap().chars().count())
        .sum::<usize>(),
      2
    );
    assert!(field.spans.iter().any(|span| span.text.as_deref() == Some("Before ")));
    assert!(field.spans.iter().any(|span| span.text.as_deref() == Some(" after")));
    assert!(
      yjs::extract_text_from_yjs(&imported.snapshot)
        .unwrap()
        .markdown
        .contains(&limited)
    );
    assert!(math::from_latex(&format!("{}x{}", "\\sqrt{".repeat(30), "}".repeat(30))).is_none());

    // An ordinary Word display object may occur between rich text runs.
    let mut paragraph = Paragraph::with_text(
      "Prefix ",
      CharProps {
        bold: Some(true),
        ..Default::default()
      },
    );
    paragraph
      .insert_object(
        paragraph.text.len(),
        InlineObject::Equation {
          linear: "x^2".into(),
          display: true,
          math: math::from_latex("x^2").unwrap(),
        },
        &CharProps::default(),
      )
      .unwrap();
    paragraph
      .insert_text(paragraph.text.len(), " suffix", &CharProps::default())
      .unwrap();
    let mut document = Document::default();
    document.body = vec![para_block(paragraph)];
    let imported = prepare_docx(&wordcraft_docx::write(&document).unwrap(), "display-between-text.docx").unwrap();
    let ir = crate::doc::content_projection::project_snapshot_for_export(
      Uuid::new_v4(),
      Uuid::new_v4(),
      "Equations",
      &imported.snapshot,
    )
    .unwrap();
    assert!(
      matches!(&ir.document.blocks[0], NativeBlock::Paragraph { text, .. } if text.iter().any(|run| run.text == "Prefix " && run.bold))
    );
    assert!(matches!(
      &ir.document.blocks[1],
      NativeBlock::Code { native_latex: true, .. }
    ));
    assert!(
      matches!(&ir.document.blocks[2], NativeBlock::Paragraph { text, .. } if text.iter().any(|run| run.text == " suffix"))
    );
    let mut formula_only = Paragraph::new();
    formula_only
      .insert_object(
        0,
        InlineObject::Equation {
          linear: "x^2".into(),
          display: false,
          math: math::from_latex("x^2").unwrap(),
        },
        &CharProps::default(),
      )
      .unwrap();
    document.body = vec![para_block(formula_only)];
    assert!(prepare_docx(&wordcraft_docx::write(&document).unwrap(), "formula-only.docx").is_ok());
  }

  #[test]
  fn rich_annotations_and_word_comments_become_ordered_labelled_notes_without_threads() {
    let mut builder = YjsDocumentBuilder::new("Annotation bodies");
    let note = builder.reserve_footnote_definition("existing");
    let mut bold = YjsTextSegment::plain("Complete bold ");
    bold.annotation = Some("same-native-identity".into());
    bold.bold = true;
    let mut italic = YjsTextSegment::plain("and italic linked body");
    italic.annotation = bold.annotation.clone();
    italic.italic = true;
    italic.link = Some("https://example.org/source".into());
    let mut marker = YjsTextSegment::plain(" ");
    marker.footnote = Some(serde_json::json!({"label":"existing","definitionId":note}));
    let mut separated = YjsTextSegment::plain("Separated body");
    separated.annotation = bold.annotation.clone();
    builder.push_paragraph(&[
      YjsTextSegment::plain("Before "),
      bold,
      italic,
      YjsTextSegment::plain(" between "),
      marker.clone(),
      YjsTextSegment::plain(" repeated "),
      marker,
      separated,
      YjsTextSegment::plain(" after"),
    ]);
    builder
      .begin_footnote_body(&note, yjs::footnote::FootnotePlacement::Footnote)
      .unwrap();
    builder.push_paragraph(&[YjsTextSegment::plain("Existing ordinary footnote")]);
    builder.end_footnote_body();
    let exported = super::export::encode_test_snapshot(&builder.encode(), &[]);
    assert_eq!(
      exported
        .warnings
        .iter()
        .find(|warning| warning.code == "annotation_note_normalized")
        .unwrap()
        .count,
      2
    );
    let mut word = wordcraft_docx::read(&exported.bytes).unwrap();
    assert!(word.comments.is_empty());
    let Block::Para(paragraph) = &*word.body[0] else {
      panic!("Main paragraph");
    };
    assert!(!paragraph.final_text().contains("Complete bold"));
    let note_ids = paragraph
      .objects
      .iter()
      .filter_map(|object| match object {
        InlineObject::NoteRef { id, .. } => Some(*id),
        _ => None,
      })
      .collect::<Vec<_>>();
    assert_eq!(note_ids.len(), 3);
    assert!(paragraph.objects.iter().any(
      |object| matches!(object, InlineObject::Field {instr,result,..} if instr.starts_with("NOTEREF ") && result == "2")
    ));
    let body = &word.parts[&note_ids[0]];
    let Block::Para(body) = &*body.blocks[0] else {
      panic!("Rich note body");
    };
    assert_eq!(body.final_text(), "Complete bold and italic linked body");
    assert!(body.runs.iter().any(|run| run.props.bold == Some(true)));
    assert!(
      body
        .runs
        .iter()
        .any(|run| run.props.italic == Some(true) && run.props.link.as_deref() == Some("https://example.org/source"))
    );
    // Comment IDs and part IDs are separate namespaces; never assume equality.
    let part = word.add_part(
      wordcraft_doc::PartKind::Comment,
      vec![para_block(Paragraph::with_text(
        "Rich Word comment",
        CharProps {
          underline: Some(wordcraft_doc::props::Underline::Single),
          ..Default::default()
        },
      ))],
    );
    word.comments.insert(
      901,
      wordcraft_doc::Comment {
        part,
        author: "Historical author, not a user".into(),
        ..Default::default()
      },
    );
    let mut anchor = Paragraph::with_text("Commented text", CharProps::default());
    anchor
      .insert_object(0, InlineObject::CommentStart { id: 901 }, &CharProps::default())
      .unwrap();
    anchor
      .insert_object(
        anchor.text.len(),
        InlineObject::CommentEnd { id: 901 },
        &CharProps::default(),
      )
      .unwrap();
    word.body.push(para_block(anchor));
    let imported = prepare_docx(&wordcraft_docx::write(&word).unwrap(), "notes-and-comment.docx").unwrap();
    assert_eq!(
      imported
        .warnings
        .iter()
        .find(|warning| warning.code == "comment_note_normalized")
        .unwrap()
        .count,
      1
    );
    let ir = crate::doc::content_projection::project_snapshot_for_export(
      Uuid::new_v4(),
      Uuid::new_v4(),
      "Annotation bodies",
      &imported.snapshot,
    )
    .unwrap();
    let definitions = ir
      .native_text
      .values()
      .filter(|block| block.kind == "myoxus:footnote-definition")
      .count();
    assert_eq!(definitions, 4);
    let all = ir
      .native_text
      .values()
      .flat_map(|block| &block.fields)
      .flat_map(|field| &field.spans)
      .collect::<Vec<_>>();
    assert!(
      all
        .iter()
        .any(|span| span.text.as_deref() == Some("Complete bold ") && span.bold)
    );
    assert!(
      all
        .iter()
        .any(|span| span.text.as_deref() == Some("and italic linked body")
          && span.italic
          && span.link.as_deref() == Some("https://example.org/source"))
    );
    assert!(all.iter().any(|span| span.text.as_deref() == Some("[Word comment]")));
    assert!(
      all
        .iter()
        .any(|span| span.text.as_deref() == Some("Rich Word comment") && span.underline)
    );
    assert!(!all.iter().any(|span| {
      span
        .text
        .as_ref()
        .is_some_and(|text| text.contains("Historical author"))
        || span.annotation_id.is_some()
    }));
  }

  #[test]
  fn bookmark_links_bind_new_native_targets_and_reference_labels_require_admission() {
    let mut reference_builder = YjsDocumentBuilder::new("Reference inventory");
    reference_builder.push_bookmark("https://example.org", "Ordinary bookmark");
    let id = reference_builder.last_created_block_id().unwrap();
    let mut snapshot =
      yjs::native_snapshot::document_to_snapshot(&reference_builder.encode(), "source", "Reference inventory").unwrap();
    let block = snapshot["blocks"]
      .as_array_mut()
      .unwrap()
      .iter_mut()
      .find(|block| block["id"] == id)
      .unwrap();
    block["flavour"] = "myoxus:embed-linked-doc".into();
    block["props"] = serde_json::json!({"pageId":"readable","caption":"Authored embed alias"});
    let inventory = block_reference_inventory(&snapshot, Uuid::nil());
    assert!(matches!(&inventory[&id].target,Some(ReferenceTarget::Document{key,..}) if key=="readable"));
    assert_eq!(inventory[&id].alias.as_deref(), Some("Authored embed alias"));
    let mut word = Document::new();
    let mut jump = Paragraph::with_text(
      "Go to target",
      CharProps {
        link: Some("#SectionTarget".into()),
        ..Default::default()
      },
    );
    jump
      .insert_text(
        jump.text.len(),
        " and unresolved",
        &CharProps {
          link: Some("#MissingTarget".into()),
          ..Default::default()
        },
      )
      .unwrap();
    let mut target = Paragraph::with_text("Target heading", CharProps::default()).styled("Heading1");
    target
      .insert_object(
        0,
        InlineObject::BookmarkStart {
          name: "SectionTarget".into(),
        },
        &CharProps::default(),
      )
      .unwrap();
    target
      .insert_object(
        target.text.len(),
        InlineObject::BookmarkEnd {
          name: "SectionTarget".into(),
        },
        &CharProps::default(),
      )
      .unwrap();
    word.body = vec![para_block(jump), para_block(target)];
    let imported = prepare_docx(&wordcraft_docx::write(&word).unwrap(), "bookmarks.docx").unwrap();
    assert_eq!(
      imported
        .warnings
        .iter()
        .find(|warning| warning.code == "bookmark_target_normalized")
        .unwrap()
        .count,
      1
    );
    let ir = crate::doc::content_projection::project_snapshot_for_export(
      Uuid::new_v4(),
      Uuid::new_v4(),
      "Bookmarks",
      &imported.snapshot,
    )
    .unwrap();
    let target_id = ir
      .native_text
      .iter()
      .find(|(_, block)| {
        block.fields.iter().any(|field| {
          field
            .spans
            .iter()
            .any(|span| span.text.as_deref() == Some("Target heading"))
        })
      })
      .unwrap()
      .0;
    assert!(
      ir.native_text
        .values()
        .flat_map(|block| &block.fields)
        .flat_map(|field| &field.spans)
        .any(|span| span.link.as_deref() == Some(format!("?blockIds={target_id}").as_str()))
    );
    let exported = super::export::encode_test_snapshot(&imported.snapshot, &[]);
    let word = wordcraft_docx::read(&exported.bytes).unwrap();
    let Block::Para(jump) = &*word.body[0] else {
      panic!("Jump paragraph");
    };
    let link = jump.runs.iter().find_map(|run| run.props.link.as_deref()).unwrap();
    assert!(word.body.iter().any(|block|matches!(&**block,Block::Para(paragraph) if paragraph.objects.iter().any(|object|matches!(object,InlineObject::BookmarkStart{name} if format!("#{name}")==link)))));

    let mut builder = YjsDocumentBuilder::new("References");
    let mut presentation = ExportReferencePresentation::default();
    let mut spans = vec![YjsTextSegment::plain("Visible ")];
    for block in ["a", "b"] {
      let reference = yjs::MarkdownDocumentReference {
        page_id: "readable".into(),
        title: Some(format!("Alias {block}")),
        description: None,
        params: Some(serde_json::json!({"blockIds":[block]})),
      };
      presentation.documents.insert(
        inline_reference_key(&reference, None),
        ReadableReference {
          label: "Current authorized title".into(),
          url: format!("https://example.org/workspace/ws/readable?blockIds={block}"),
        },
      );
      let mut span = YjsTextSegment::plain(" ");
      span.reference = Some(reference);
      span.bold = true;
      spans.push(span.clone());
      spans.push(span);
    }
    let mut denied = YjsTextSegment::plain(" ");
    denied.reference = Some(yjs::MarkdownDocumentReference {
      page_id: "private-key".into(),
      title: Some("SECRET CACHED TITLE".into()),
      description: None,
      params: None,
    });
    denied.link = Some("https://example.org/SECRET-stale-target-key".into());
    spans.push(denied);
    let mut mention = YjsTextSegment::plain("\u{200b}");
    mention.mention = Some(yjs::NativeMemberMention {
      member: "readable-member".into(),
    });
    spans.push(mention);
    presentation
      .mentions
      .insert("readable-member".into(), "Visible Name".into());
    builder.push_paragraph(&spans);
    let output = super::export::encode_test_snapshot_with_references(&builder.encode(), &[], presentation);
    let word = wordcraft_docx::read(&output.bytes).unwrap();
    let Block::Para(paragraph) = &*word.body[0] else {
      panic!("References paragraph");
    };
    assert!(paragraph.final_text().contains("Alias aAlias aAlias bAlias b"));
    assert!(paragraph.final_text().contains("@Visible Name"));
    assert!(paragraph.final_text().contains("[Unavailable document]"));
    assert!(!paragraph.final_text().contains("SECRET") && !paragraph.final_text().contains("private-key"));
    assert!(
      !paragraph
        .runs
        .iter()
        .any(|run| run.props.link.as_ref().is_some_and(|link| link.contains("SECRET")))
    );
    assert!(paragraph.runs.iter().any(|run| run.props.bold == Some(true)
      && run.props.link.as_deref() == Some("https://example.org/workspace/ws/readable?blockIds=a")));
    assert!(
      paragraph
        .runs
        .iter()
        .any(|run| run.props.link.as_deref() == Some("https://example.org/workspace/ws/readable?blockIds=b"))
    );
  }

  #[test]
  fn real_word_image_bytes_are_preserved_and_inline_order_is_diagnosed() {
    let mut image = Cursor::new(Vec::new());
    DynamicImage::new_rgb8(2, 2)
      .write_to(&mut image, ImageFormat::Png)
      .unwrap();
    let png = image.into_inner();
    let mut document = Document::new();
    document.media.insert("sample.png".into(), Arc::new(png.clone()));
    let mut paragraph = Paragraph::with_text("before after", CharProps::default());
    paragraph
      .insert_object(
        7,
        InlineObject::Image {
          media: "sample.png".into(),
          w: 24.0,
          h: 24.0,
          alt: "sample figure".into(),
          float: Default::default(),
          crop: [0.0; 4],
          fx: Default::default(),
          ole: None,
        },
        &CharProps::default(),
      )
      .unwrap();
    paragraph
      .insert_object(
        paragraph.text.len(),
        InlineObject::Image {
          media: "sample.png".into(),
          w: 24.0,
          h: 24.0,
          alt: "repeated figure".into(),
          float: Default::default(),
          crop: [0.0; 4],
          fx: Default::default(),
          ole: None,
        },
        &CharProps::default(),
      )
      .unwrap();
    document.body = vec![para_block(paragraph)];
    let package = wordcraft_docx::write(&document).unwrap();
    let imported = prepare_docx(&package, "test.docx").unwrap();
    assert_eq!(imported.assets.len(), 1);
    assert_eq!(imported.assets[0].bytes.as_ref(), png);
    assert!(
      imported
        .warnings
        .iter()
        .any(|w| w.code == "inline_image_structure_normalized" && w.count == 1)
    );
    let fragment = crate::doc::document_fragment_from_yjs(&imported.snapshot).unwrap();
    assert!(
      matches!(&fragment.blocks[0], crate::doc::DocumentFragmentBlock::Paragraph { text, .. } if text.iter().any(|s| s.text.contains("before")))
    );
    assert!(matches!(
      &fragment.blocks[1],
      crate::doc::DocumentFragmentBlock::Image { .. }
    ));
    assert!(
      matches!(&fragment.blocks[2], crate::doc::DocumentFragmentBlock::Paragraph { text, .. } if text.iter().any(|s| s.text.contains("after")))
    );
    assert!(matches!(
      &fragment.blocks[3],
      crate::doc::DocumentFragmentBlock::Image { .. }
    ));
    let exported = super::export::encode_test_snapshot(&imported.snapshot, &imported.assets);
    let word = wordcraft_docx::read(&exported.bytes).expect("exported figures");
    assert_eq!(word.media.len(), 1, "repeated figures reuse media bytes");
    assert!(word.media.values().any(|bytes| bytes.as_ref() == &png));

    // Native table cells only hold attributed text: keep a labelled position
    // in the cell and materialize the binary as an adjacent editable figure.
    let mut table_document = Document::new();
    table_document.media.insert("sample.png".into(), Arc::new(png.clone()));
    let mut cell_text = Paragraph::with_text("label ", CharProps::default());
    cell_text
      .insert_object(
        cell_text.text.len(),
        InlineObject::Image {
          media: "sample.png".into(),
          w: 24.0,
          h: 24.0,
          alt: "cell figure".into(),
          float: Default::default(),
          crop: [0.0; 4],
          fx: Default::default(),
          ole: None,
        },
        &CharProps::default(),
      )
      .unwrap();
    let mut cell = Cell::empty();
    cell.blocks = vec![para_block(cell_text)];
    table_document.body = vec![Arc::new(Block::Table(Table {
      rows: vec![Row {
        cells: vec![cell],
        ..Default::default()
      }],
      ..Default::default()
    }))];
    let table_bytes = wordcraft_docx::write(&table_document).unwrap();
    let table_import = prepare_docx(&table_bytes, "table-image.docx").unwrap();
    assert_eq!(table_import.assets.len(), 1);
    assert_eq!(table_import.assets[0].bytes.as_ref(), png);
    assert!(
      table_import
        .warnings
        .iter()
        .any(|warning| warning.code == "table_image_structure_normalized")
    );
    let table_fragment = crate::doc::document_fragment_from_yjs(&table_import.snapshot).unwrap();
    assert!(
      matches!(&table_fragment.blocks[0], crate::doc::DocumentFragmentBlock::Table { rows, .. }
      if rows[0][0].iter().any(|segment| segment.text.contains("cell figure")))
    );
    assert!(matches!(
      &table_fragment.blocks[1],
      crate::doc::DocumentFragmentBlock::Image { .. }
    ));
  }

  #[test]
  fn word_merged_columns_keep_following_cells_in_their_original_grid_positions() {
    let mut document = Document::new();
    let mut merged = Cell::with_text("wide");
    merged.props.span = 2;
    let table = Table {
      grid: vec![80.0; 3],
      rows: vec![
        Row {
          props: wordcraft_doc::props::RowProps {
            header: true,
            ..Default::default()
          },
          cells: vec![Cell::with_text("one"), Cell::with_text("two"), Cell::with_text("three")],
          ..Default::default()
        },
        Row {
          cells: vec![merged, Cell::with_text("after")],
          ..Default::default()
        },
      ],
      ..Default::default()
    };
    document.body = vec![std::sync::Arc::new(Block::Table(table))];
    let bytes = wordcraft_docx::write(&document).expect("write table package");
    let imported = prepare_docx(&bytes, "table.docx").expect("read table package");
    assert!(
      imported
        .warnings
        .iter()
        .any(|warning| warning.code == "merged_cells_normalized")
    );
    let fragment = crate::doc::document_fragment_from_yjs(&imported.snapshot).unwrap();
    let crate::doc::DocumentFragmentBlock::Table { rows, .. } = &fragment.blocks[0] else {
      panic!("native editable table")
    };
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1].len(), 3);
    assert!(rows[1][0].iter().any(|segment| segment.text == "wide"));
    assert!(rows[1][1].is_empty());
    assert!(rows[1][2].iter().any(|segment| segment.text == "after"));
    let exported = super::export::encode_test_snapshot(&imported.snapshot, &imported.assets);
    let word = wordcraft_docx::read(&exported.bytes).unwrap();
    let Block::Table(table) = &*word.body[0] else {
      panic!("Word table, not a text placeholder");
    };
    assert!(table.rows[0].props.header);
    assert_eq!(table.rows[1].cells.len(), 3);
    assert!(matches!(&*table.rows[1].cells[2].blocks[0], Block::Para(paragraph) if paragraph.plain_text() == "after"));
  }

  #[test]
  fn bordered_word_rule_becomes_a_visible_native_divider() {
    let mut document = Document::new();
    let mut rule = Paragraph::new();
    rule.props.borders = Some(Borders {
      bottom: Some(Border::single(1.0)),
      ..Default::default()
    });
    document.body = vec![para_block(rule)];
    let bytes = wordcraft_docx::write(&document).unwrap();
    let imported = prepare_docx(&bytes, "divider.docx").expect("line is usable document content");
    assert!(
      imported
        .warnings
        .iter()
        .any(|warning| warning.code == "border_divider_normalized")
    );
    let fragment = crate::doc::document_fragment_from_yjs(&imported.snapshot).unwrap();
    assert!(matches!(fragment.blocks[0], crate::doc::DocumentFragmentBlock::Divider));
  }

  #[test]
  fn docx_import_prefers_paired_svg_strips_hostile_refs_and_roundtrips_with_svg_blip() {
    let visuals = super::vector_media::tests::test_preview_visuals();
    let mut png_buf = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(4, 4, image::Rgba([20, 80, 160, 255])))
      .write_to(&mut png_buf, image::ImageFormat::Png)
      .unwrap();
    let png = png_buf.into_inner();

    let temp = tempfile::Builder::new()
      .prefix("myoxus-docx-svg-exfil-")
      .tempdir_in(".")
      .unwrap();
    let secret = temp.path().join("local-secret.png");
    std::fs::write(&secret, &png).unwrap();
    let hostile_svg = format!(
      r##"<svg xmlns="http://www.w3.org/2000/svg" width="80" height="40"><script>alert(1)</script><rect width="80" height="40" fill="#225588" onclick="alert(2)"/><image href="{}" width="10" height="10"/></svg>"##,
      secret.canonicalize().unwrap().display()
    );

    let mut document = Document::new();
    let raster_key = document.add_media(png, "png");
    let svg_key = document.add_media(hostile_svg.into_bytes(), "svg");
    let paired_key = document.pair_svg(raster_key, svg_key);
    let mut para = Paragraph::new();
    para
      .insert_object(
        0,
        InlineObject::Image {
          media: paired_key,
          w: 80.0,
          h: 40.0,
          alt: "Company logo".into(),
          float: Default::default(),
          crop: [0.0; 4],
          fx: Default::default(),
          ole: None,
        },
        &wordcraft_doc::CharProps::default(),
      )
      .unwrap();
    document.body = vec![para_block(para)];
    let bytes = wordcraft_docx::write(&document).unwrap();

    let imported = prepare_docx_with_visuals(&bytes, "logo.docx", Some(&visuals)).unwrap();
    assert_eq!(imported.assets.len(), 1);
    assert_eq!(imported.assets[0].mime, "image/svg+xml");
    assert!(imported.assets[0].key.ends_with(".svg"));
    let stored_svg = std::str::from_utf8(&imported.assets[0].bytes).unwrap();
    assert!(stored_svg.contains("<path"), "vector geometry preserved: {stored_svg}");
    assert!(!stored_svg.contains("<script") && !stored_svg.contains("onclick"));
    assert!(
      !stored_svg.contains("<image"),
      "local href must be blocked: {stored_svg}"
    );

    // Export back to DOCX with visuals and verify valid OOXML + retained asvg:svgBlip.
    let exported = super::export::encode_test_snapshot_with_visuals(&imported.snapshot, &imported.assets, visuals);
    super::export::assert_valid_docx_package(&exported.bytes);
    let roundtripped = wordcraft_docx::read(&exported.bytes).unwrap();
    assert_eq!(
      roundtripped.svg_images.len(),
      1,
      "exported DOCX must retain asvg:svgBlip"
    );
  }

  #[test]
  fn docx_import_converts_emf_vectors_to_svg_unwraps_bitmap_wmf_and_accepts_extended_rasters() {
    let visuals = super::vector_media::tests::test_preview_visuals();
    let mut document = Document::new();
    let img = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(4, 4, image::Rgba([40, 120, 60, 255])));

    let add_image_para = |doc: &mut Document, bytes: Vec<u8>, ext: &str, alt: &str| {
      let media = doc.add_media(bytes, ext);
      let mut para = Paragraph::new();
      para
        .insert_object(
          0,
          InlineObject::Image {
            media,
            w: 60.0,
            h: 30.0,
            alt: alt.into(),
            float: Default::default(),
            crop: [0.0; 4],
            fx: Default::default(),
            ole: None,
          },
          &wordcraft_doc::CharProps::default(),
        )
        .unwrap();
      doc.body.push(para_block(para));
    };

    document.body.clear();
    add_image_para(
      &mut document,
      super::vector_media::tests::sample_emf_vector_with_text_and_clip(),
      "emf",
      "EMF vector",
    );
    add_image_para(
      &mut document,
      super::vector_media::tests::sample_wmf_single_bitmap(),
      "wmf",
      "WMF bitmap",
    );
    for (fmt, ext, alt) in [
      (image::ImageFormat::WebP, "webp", "WebP raster"),
      (image::ImageFormat::Gif, "gif", "GIF raster"),
      (image::ImageFormat::Bmp, "bmp", "BMP raster"),
      (image::ImageFormat::Tiff, "tiff", "TIFF raster"),
    ] {
      let mut buf = std::io::Cursor::new(Vec::new());
      img.write_to(&mut buf, fmt).unwrap();
      add_image_para(&mut document, buf.into_inner(), ext, alt);
    }

    let bytes = wordcraft_docx::write(&document).unwrap();
    let imported = prepare_docx_with_visuals(&bytes, "mixed-media.docx", Some(&visuals)).unwrap();

    assert!(
      imported
        .assets
        .iter()
        .any(|a| a.mime == "image/svg+xml" && std::str::from_utf8(&a.bytes).unwrap().contains("<path")),
      "EMF vector must be stored as sanitized SVG with vector <path>"
    );
    assert!(imported.assets.iter().any(|a| a.mime == "image/webp"));
    assert!(imported.assets.iter().any(|a| a.mime == "image/gif"));
    assert!(imported.assets.iter().any(|a| a.mime == "image/png"));
    assert!(
      imported
        .warnings
        .iter()
        .any(|w| w.code == "metafile_raster_unwrapped_normalized"),
      "single-bitmap WMF must emit metafile_raster_unwrapped_normalized"
    );
    assert!(
      !imported
        .warnings
        .iter()
        .any(|w| w.code == "unsupported_image_omitted" || w.code == "unreadable_image_omitted"),
      "all vector and extended raster media must import cleanly: {:?}",
      imported.warnings
    );
  }

  #[test]
  fn prepare_office_blocks_strips_page_shells_and_partitions_footnotes() {
    let mut document = Document::new();
    let mut body = Paragraph::with_text("Main body with footnote", wordcraft_doc::CharProps::default());
    let note_id = 1u32;
    body
      .insert_object(
        body.text.len(),
        InlineObject::NoteRef {
          id: note_id,
          kind: wordcraft_doc::para::NoteKind::Footnote,
          custom: String::new(),
        },
        &wordcraft_doc::CharProps::default(),
      )
      .unwrap();
    document.body = vec![para_block(body)];
    document.parts.insert(
      note_id,
      wordcraft_doc::Part {
        kind: wordcraft_doc::PartKind::Footnote,
        blocks: vec![para_block(Paragraph::with_text(
          "Footnote body text",
          wordcraft_doc::CharProps::default(),
        ))],
        body: Default::default(),
      },
    );
    let bytes = wordcraft_docx::write(&document).unwrap();
    let prepared = prepare_office_blocks(&bytes, "notes.docx", None).unwrap();
    assert!(!prepared.content_root_ids.is_empty());
    assert_eq!(prepared.footnote_definition_ids.len(), 1);
    assert!(
      prepared
        .blocks
        .iter()
        .all(|b| !matches!(b.flavour.as_str(), "myoxus:page" | "myoxus:surface" | "myoxus:note")),
      "wrapper shells must be omitted from extracted office blocks"
    );
    assert!(
      prepared
        .blocks
        .iter()
        .any(|b| b.id == prepared.footnote_definition_ids[0] && b.flavour == "myoxus:footnote-definition")
    );
  }

  fn snapshot_plain_text(prepared: &PreparedDocx) -> String {
    let ir = crate::doc::content_projection::project_snapshot_for_export(
      Uuid::nil(),
      Uuid::nil(),
      &prepared.title,
      &prepared.snapshot,
    )
    .expect("project snapshot");
    serde_json::to_string(&ir).expect("serialize ir")
  }

  fn encrypt_doc_xor_fixture(plain_doc_bytes: &[u8], pw: &[u8]) -> Vec<u8> {
    const PAD_ARRAY: [u8; 15] = [
      0xBB, 0xFF, 0xFF, 0xBA, 0xFF, 0xFF, 0xB9, 0x80, 0x00, 0xBE, 0x0F, 0x00, 0xBF, 0x0F, 0x00,
    ];
    const INITIAL_CODE: [u16; 15] = [
      0xE1F0, 0x1D0F, 0xCC9C, 0x84C0, 0x110C, 0x0E10, 0xF1CE, 0x313E, 0x1872, 0xE139, 0xD40F, 0x84F9, 0x280C, 0xA96A,
      0x4EC3,
    ];
    const XOR_MATRIX: [u16; 105] = [
      0xAEFC, 0x4DD9, 0x9BB2, 0x2745, 0x4E8A, 0x9D14, 0x2A09, 0x7B61, 0xF6C2, 0xFDA5, 0xEB6B, 0xC6F7, 0x9DCF, 0x2BBF,
      0x4563, 0x8AC6, 0x05AD, 0x0B5A, 0x16B4, 0x2D68, 0x5AD0, 0x0375, 0x06EA, 0x0DD4, 0x1BA8, 0x3750, 0x6EA0, 0xDD40,
      0xD849, 0xA0B3, 0x5147, 0xA28E, 0x553D, 0xAA7A, 0x44D5, 0x6F45, 0xDE8A, 0xAD35, 0x4A4B, 0x9496, 0x390D, 0x721A,
      0xEB23, 0xC667, 0x9CEF, 0x29FF, 0x53FE, 0xA7FC, 0x5FD9, 0x47D3, 0x8FA6, 0x0F6D, 0x1EDA, 0x3DB4, 0x7B68, 0xF6D0,
      0xB861, 0x60E3, 0xC1C6, 0x93AD, 0x377B, 0x6EF6, 0xDDEC, 0x45A0, 0x8B40, 0x06A1, 0x0D42, 0x1A84, 0x3508, 0x6A10,
      0xAA51, 0x4483, 0x8906, 0x022D, 0x045A, 0x08B4, 0x1168, 0x76B4, 0xED68, 0xCAF1, 0x85C3, 0x1BA7, 0x374E, 0x6E9C,
      0x3730, 0x6E60, 0xDCC0, 0xA9A1, 0x4363, 0x86C6, 0x1DAD, 0x3331, 0x6662, 0xCCC4, 0x89A9, 0x0373, 0x06E6, 0x0DCC,
      0x1021, 0x2042, 0x4084, 0x8108, 0x1231, 0x2462, 0x48C4,
    ];
    let mut key = INITIAL_CODE[pw.len() - 1];
    let mut current = 0x68i32;
    for &ch_in in pw.iter().rev() {
      let mut ch = ch_in;
      for _ in 0..7 {
        if ch & 0x40 != 0 {
          key ^= XOR_MATRIX[current as usize];
        }
        ch <<= 1;
        current -= 1;
      }
    }
    let mut verifier = 0u16;
    for &b in pw.iter().rev().chain(std::iter::once(&(pw.len() as u8))) {
      let i1 = u16::from(verifier & 0x4000 != 0);
      let i2 = verifier.wrapping_mul(2) & 0x7FFF;
      verifier = (i1 | i2) ^ u16::from(b);
    }
    verifier ^= 0xCE4B;
    let lkey = (u32::from(key) << 16) | u32::from(verifier);
    let (high, low) = ((key >> 8) as u8, key as u8);
    let mut arr = [0u8; 16];
    for (i, slot) in arr.iter_mut().enumerate() {
      *slot = pw
        .get(i)
        .copied()
        .unwrap_or_else(|| PAD_ARRAY.get(i.saturating_sub(pw.len())).copied().unwrap_or(0));
    }
    let (pairs, _) = arr.as_chunks_mut::<2>();
    for pair in pairs {
      pair[0] = (pair[0] ^ low).rotate_right(1);
      pair[1] = (pair[1] ^ high).rotate_right(1);
    }
    let comp = craft_cfb::CompoundFile::open(plain_doc_bytes).expect("open plain .doc CFB");
    let mut word = comp
      .read_path_capped("WordDocument", 1024 * 1024)
      .expect("WordDocument");
    let flags = u16::from_le_bytes([word[0x0A], word[0x0B]]) | 0x0100 | 0x8000;
    let table_name = if flags & 0x0200 != 0 { "1Table" } else { "0Table" };
    let mut table = comp.read_path_capped(table_name, 1024 * 1024).expect("table stream");
    word[0x0A..0x0C].copy_from_slice(&flags.to_le_bytes());
    word[0x0E..0x12].copy_from_slice(&lkey.to_le_bytes());
    for (data, skip) in [(&mut word, 68usize), (&mut table, 0usize)] {
      for (i, b) in data.iter_mut().enumerate().skip(skip) {
        if *b != 0 && *b ^ arr[i % 16] != 0 {
          *b ^= arr[i % 16];
        }
      }
    }
    let mut streams: Vec<(&str, Vec<u8>)> = vec![("WordDocument", word), (table_name, table)];
    if let Ok(mut data_stream) = comp.read_path_capped("Data", 1024 * 1024) {
      for (i, b) in data_stream.iter_mut().enumerate() {
        if *b != 0 && *b ^ arr[i % 16] != 0 {
          *b ^= arr[i % 16];
        }
      }
      streams.push(("Data", data_stream));
    }
    let refs: Vec<(&str, &[u8])> = streams.iter().map(|(n, d)| (*n, d.as_slice())).collect();
    craft_cfb::write_streams(craft_cfb::Version::V3, &refs).expect("write encrypted CFB")
  }

  #[test]
  fn multi_format_office_import_supports_doc_odt_fodt_rtf_and_vector_first_odt_svg() {
    // 1. `.doc` (Word 97-2003 binary)
    let mut doc_model = craft_wordmodel::Document::new();
    doc_model.core.title = "Legacy Binary Report".into();
    doc_model.body = vec![
      craft_wordmodel::Block::Para(craft_wordmodel::Paragraph::with_text(
        "Quarterly binary summary",
        craft_wordmodel::CharProps::default(),
      ))
      .into(),
      craft_wordmodel::Block::Para(craft_wordmodel::Paragraph::with_text(
        "Second paragraph in legacy Word format.",
        craft_wordmodel::CharProps::default(),
      ))
      .into(),
    ];
    let doc_bytes = craft_doc_binary::write(&doc_model).expect("write .doc");
    let doc_prepared = prepare_office_with_visuals(&doc_bytes, "legacy.doc", None, None).expect("import .doc");
    assert_eq!(doc_prepared.title, "Legacy Binary Report");
    assert!(snapshot_plain_text(&doc_prepared).contains("Quarterly binary summary"));

    // 2. `.odt` and `.fodt` via craft-odf
    let odt_bytes = craft_odf::text::export(&doc_model).expect("export .odt");
    let odt_prepared = prepare_office_with_visuals(&odt_bytes, "report.odt", None, None).expect("import .odt");
    assert!(snapshot_plain_text(&odt_prepared).contains("Quarterly binary summary"));

    let fodt_xml = craft_odf::text::export_flat(&doc_model).expect("export .fodt");
    let fodt_prepared = prepare_office_with_visuals(&fodt_xml, "report.fodt", None, None).expect("import .fodt");
    assert!(snapshot_plain_text(&fodt_prepared).contains("Second paragraph in legacy Word format."));

    // 3. `.odt` with LibreOffice-style <draw:frame> containing SVG + PNG fallback: SVG MUST win!
    let mut png_buf = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(4, 4, image::Rgb([10, 20, 30]))
      .write_to(&mut png_buf, image::ImageFormat::Png)
      .unwrap();
    let png_bytes = png_buf.into_inner();
    let hostile_svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="60" height="40" viewBox="0 0 60 40"><script>alert(1)</script><rect x="2" y="2" width="56" height="36" fill="#2563eb"/></svg>"##;
    let content_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
  xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"
  xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0"
  xmlns:svg="urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0"
  xmlns:xlink="http://www.w3.org/1999/xlink" office:version="1.3">
  <office:body><office:text>
    <text:p>Vector figure: <draw:frame draw:name="Chart" text:anchor-type="as-char" svg:width="1in" svg:height="0.75in"><draw:image xlink:href="Pictures/vector.svg" xlink:type="simple"/><draw:image xlink:href="Pictures/fallback.png" xlink:type="simple"/></draw:frame></text:p>
  </office:text></office:body>
</office:document-content>"#;
    let manifest_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0" manifest:version="1.3">
  <manifest:file-entry manifest:full-path="/" manifest:media-type="application/vnd.oasis.opendocument.text"/>
  <manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/>
  <manifest:file-entry manifest:full-path="Pictures/vector.svg" manifest:media-type="image/svg+xml"/>
  <manifest:file-entry manifest:full-path="Pictures/fallback.png" manifest:media-type="image/png"/>
</manifest:manifest>"#;
    let mut odt_svg_cursor = std::io::Cursor::new(Vec::new());
    {
      let mut zw = zip::ZipWriter::new(&mut odt_svg_cursor);
      let stored = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
      let deflated = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
      zw.start_file("mimetype", stored).unwrap();
      std::io::Write::write_all(&mut zw, b"application/vnd.oasis.opendocument.text").unwrap();
      zw.start_file("META-INF/manifest.xml", deflated).unwrap();
      std::io::Write::write_all(&mut zw, manifest_xml.as_bytes()).unwrap();
      zw.start_file("content.xml", deflated).unwrap();
      std::io::Write::write_all(&mut zw, content_xml.as_bytes()).unwrap();
      zw.start_file("Pictures/vector.svg", deflated).unwrap();
      std::io::Write::write_all(&mut zw, hostile_svg).unwrap();
      zw.start_file("Pictures/fallback.png", deflated).unwrap();
      std::io::Write::write_all(&mut zw, &png_bytes).unwrap();
      zw.finish().unwrap();
    }
    let odt_svg_prepared =
      prepare_office_with_visuals(&odt_svg_cursor.into_inner(), "diagram.odt", None, None).expect("import SVG ODT");
    assert_eq!(odt_svg_prepared.assets.len(), 1);
    assert_eq!(
      odt_svg_prepared.assets[0].mime, "image/svg+xml",
      "ODT <draw:frame> must preserve vector SVG over PNG fallback"
    );
    let sanitized_svg = std::str::from_utf8(&odt_svg_prepared.assets[0].bytes).unwrap();
    assert!(!sanitized_svg.contains("<script"));
    assert!(sanitized_svg.contains("<svg"));

    // 4. `.rtf` with non-ASCII codepage/Unicode + table + picture
    let png_hex: String = png_bytes.iter().map(|b| format!("{b:02x}")).collect();
    let rtf_payload = format!(
      r"{{\rtf1\ansi\ansicpg1252\deff0{{\fonttbl{{\f0 Helvetica;}}}}\pard Caf\'e9 \u8364?5\par\trowd\cellx2000\cellx4000\intbl Cell A\cell Cell B\cell\row\pard {{\pict\pngblip\picw4\pich4\picwgoal300\pichgoal300 {png_hex}}}\par}}"
    );
    let rtf_prepared =
      prepare_office_with_visuals(rtf_payload.as_bytes(), "memo.rtf", None, None).expect("import .rtf");
    let rtf_text = snapshot_plain_text(&rtf_prepared);
    assert!(rtf_text.contains("Café €5"), "RTF Unicode/codepage text: {rtf_text}");
    assert!(rtf_text.contains("Cell A") && rtf_text.contains("Cell B"));
    assert!(
      rtf_prepared.assets.iter().any(|a| a.mime == "image/png"),
      "RTF embedded picture must be extracted"
    );

    // 5. Fail-closed magic-byte / extension mismatch rejection
    assert!(matches!(
      prepare_office_with_visuals(rtf_payload.as_bytes(), "spoofed.docx", None, None),
      Err(ImportError::Invalid)
    ));
    assert!(matches!(
      prepare_office_with_visuals(b"not an office file", "fake.doc", None, None),
      Err(ImportError::Invalid)
    ));

    // 6. Fail-closed rejection of non-Word OOXML (.xlsx), ODF without mimetype (.ods),
    //    spaced non-text Flat ODF (.fods), and non-Word OLE CFB containers.
    let make_zip = |entries: &[(&str, &[u8])]| -> Vec<u8> {
      use std::io::Write as _;
      let mut buf = std::io::Cursor::new(Vec::new());
      {
        let mut w = zip::ZipWriter::new(&mut buf);
        for (name, bytes) in entries {
          w.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
          w.write_all(bytes).unwrap();
        }
        w.finish().unwrap();
      }
      buf.into_inner()
    };
    let xlsx = make_zip(&[
      ("[Content_Types].xml", b"<Types/>"),
      ("xl/workbook.xml", b"<workbook/>"),
    ]);
    assert_eq!(OfficeImportFormat::detect(&xlsx, "book"), None);
    assert_eq!(OfficeImportFormat::detect(&xlsx, "book.docx"), None);

    let ods_no_mime = make_zip(&[
      (
        "META-INF/manifest.xml",
        br#"<manifest:manifest><manifest:file-entry manifest:full-path="/" manifest:media-type="application/vnd.oasis.opendocument.spreadsheet"/><manifest:file-entry manifest:full-path="Object 1/" manifest:media-type="application/vnd.oasis.opendocument.text"/></manifest:manifest>"#,
      ),
      ("content.xml", b"<office:document-content/>"),
    ]);
    assert_eq!(OfficeImportFormat::detect(&ods_no_mime, "sheet"), None);
    assert_eq!(OfficeImportFormat::detect(&ods_no_mime, "sheet.odt"), None);

    // Case-insensitive OPC `Word/document.xml` and non-default main part in `[Content_Types].xml` are recognized as DOCX.
    let mixed_case_docx = make_zip(&[("Word/document.xml", b"<w:document/>")]);
    assert_eq!(
      OfficeImportFormat::detect(&mixed_case_docx, "case.docx"),
      Some(OfficeImportFormat::Docx)
    );
    let custom_main_docx = make_zip(&[
      (
        "[Content_Types].xml",
        br#"<Types><Override PartName="/word/document2.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#,
      ),
      ("word/document2.xml", b"<w:document/>"),
    ]);
    assert_eq!(
      OfficeImportFormat::detect(&custom_main_docx, "custom.docx"),
      Some(OfficeImportFormat::Docx)
    );

    // Encrypted ODT without `mimetype` whose `/` manifest entry appears past byte 8192 is still recognized.
    let mut long_manifest =
      String::from(r#"<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0">"#);
    for idx in 0..120 {
      long_manifest.push_str(&format!(
        r#"<manifest:file-entry manifest:full-path="Pictures/asset-{idx:04}.png" manifest:media-type="image/png"/>"#
      ));
    }
    long_manifest.push_str(
      r#"<manifest:file-entry manifest:full-path="/" manifest:media-type="application/vnd.oasis.opendocument.text"/></manifest:manifest>"#,
    );
    assert!(long_manifest.len() > 8192);
    let long_odt = make_zip(&[("META-INF/manifest.xml", long_manifest.as_bytes())]);
    assert_eq!(
      OfficeImportFormat::detect(&long_odt, "encrypted.odt"),
      Some(OfficeImportFormat::Odt)
    );

    let fods_spaced = br#"<office:document office:mimetype = "application/vnd.oasis.opendocument.spreadsheet"><office:body/></office:document>"#;
    assert_eq!(OfficeImportFormat::detect(fods_spaced, "sheet.fodt"), None);
    assert_eq!(
      OfficeImportFormat::detect(br#"<office:document><office:body/></office:document>"#, "raw.fodt"),
      None
    );
    // Quote-safe, attribute-boundary-checked `.fodt` detection: reject prefixed/embedded spoof
    // while accepting valid `.fodt` with `office:mimetype` after quoted `>` or `xmlns` containing it.
    let fods_spoof = br#"<office:document data-office:mimetype="application/vnd.oasis.opendocument.text" office:mimetype="application/vnd.oasis.opendocument.spreadsheet"><office:body/></office:document>"#;
    assert_eq!(OfficeImportFormat::detect(fods_spoof, "spoof"), None);
    let fodt_quoted_gt = br#"<office:document xmlns:x="urn:office:mimetype" x:note="a>b" office:mimetype="application/vnd.oasis.opendocument.text"><office:body/></office:document>"#;
    assert_eq!(
      OfficeImportFormat::detect(fodt_quoted_gt, "valid.fodt"),
      Some(OfficeImportFormat::Fodt)
    );

    // UTF-16LE `[Content_Types].xml` with non-default main part is still detected as DOCX.
    let utf16_ct_str = r#"<?xml version="1.0" encoding="UTF-16"?><Types><Override PartName="/word/main.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#;
    let mut utf16_ct = vec![0xFFu8, 0xFEu8];
    for unit in utf16_ct_str.encode_utf16() {
      utf16_ct.extend_from_slice(&unit.to_le_bytes());
    }
    let utf16_docx = make_zip(&[
      ("[Content_Types].xml", utf16_ct.as_slice()),
      ("word/main.xml", b"<w:document/>"),
    ]);
    assert_eq!(
      OfficeImportFormat::detect(&utf16_docx, "utf16.docx"),
      Some(OfficeImportFormat::Docx)
    );

    // Hidden runs (`w:vanish`) in secondary stories (Header/Footer/TextBox) must not leak on import.
    let mut sec_doc = craft_wordmodel::Document::new();
    sec_doc.body = vec![
      craft_wordmodel::Block::Para(craft_wordmodel::Paragraph::with_text(
        "Visible body",
        craft_wordmodel::CharProps::default(),
      ))
      .into(),
    ];
    let mut hdr_para = craft_wordmodel::Paragraph::with_text("VisibleHeader ", craft_wordmodel::CharProps::default());
    hdr_para.text.push_str("VanishedHeaderSecret");
    hdr_para.runs.push(craft_wordmodel::para::Run {
      len: "VanishedHeaderSecret".len(),
      props: craft_wordmodel::CharProps {
        hidden: Some(true),
        ..Default::default()
      },
    });
    sec_doc.parts.insert(
      1,
      craft_wordmodel::Part {
        kind: craft_wordmodel::PartKind::Header,
        blocks: vec![craft_wordmodel::Block::Para(hdr_para).into()],
        body: Default::default(),
      },
    );
    sec_doc.last_section.headers.default = Some(1);
    let sec_docx_bytes = wordcraft_docx::write(&wordcraft_docx::from_shared_model(sec_doc).unwrap()).unwrap();
    let prepared_sec = prepare_office_with_visuals(&sec_docx_bytes, "header.docx", None, None).unwrap();
    let sec_text = snapshot_plain_text(&prepared_sec);
    assert!(sec_text.contains("VisibleHeader"), "{sec_text}");
    assert!(!sec_text.contains("VanishedHeaderSecret"), "{sec_text}");

    // Compact XML bomb (> preview XML element budget) fails with `ImportError::TooLarge` before bridge.
    let mut bomb_xml =
      String::from(r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>"#);
    bomb_xml.push_str(&"<w:p/>".repeat(120_000));
    bomb_xml.push_str("</w:body></w:document>");
    let bomb_docx = make_zip(&[("word/document.xml", bomb_xml.as_bytes())]);
    assert!(matches!(
      prepare_office_with_limits(&bomb_docx, "bomb.docx", None, None, OfficeDocumentLimits::PREVIEW),
      Err(ImportError::TooLarge)
    ));

    let non_word_cfb =
      craft_cfb::write_streams(craft_cfb::Version::V3, &[("Workbook", b"xls-data".as_slice())]).unwrap();
    assert_eq!(OfficeImportFormat::detect(&non_word_cfb, "budget"), None);
    assert_eq!(OfficeImportFormat::detect(&non_word_cfb, "budget.doc"), None);
  }

  #[test]
  fn encrypted_docx_doc_and_odt_require_password_reject_wrong_and_unlock_with_right() {
    let secret_phrase = "Classified roadmap milestone 42";
    let pw = "correct-horse";

    // Encrypted `.docx` (OOXML Agile/Standard inside OLE CFB)
    let mut docx_doc = Document::new();
    docx_doc.core.title = "Locked DOCX".into();
    docx_doc.body = vec![para_block(Paragraph::with_text(
      secret_phrase,
      wordcraft_doc::CharProps::default(),
    ))];
    let plain_docx = wordcraft_docx::write(&docx_doc).unwrap();
    let locked_docx = wordcraft_docx::encrypt(&plain_docx, pw).unwrap();
    assert!(matches!(
      prepare_office_with_visuals(&locked_docx, "locked.docx", None, None),
      Err(ImportError::PasswordRequired)
    ));
    assert!(matches!(
      prepare_office_with_visuals(&locked_docx, "locked.docx", Some("wrong"), None),
      Err(ImportError::InvalidPassword)
    ));
    let unlocked_docx = prepare_office_with_visuals(&locked_docx, "locked.docx", Some(pw), None).expect("unlock .docx");
    assert!(snapshot_plain_text(&unlocked_docx).contains(secret_phrase));

    // Encrypted `.doc` (Word 97-2003 XOR obfuscation)
    let mut shared_doc = craft_wordmodel::Document::new();
    shared_doc.core.title = "Locked DOC".into();
    shared_doc.body = vec![
      craft_wordmodel::Block::Para(craft_wordmodel::Paragraph::with_text(
        secret_phrase,
        craft_wordmodel::CharProps::default(),
      ))
      .into(),
    ];
    let plain_doc = craft_doc_binary::write(&shared_doc).unwrap();
    let locked_doc = encrypt_doc_xor_fixture(&plain_doc, pw.as_bytes());
    assert!(matches!(
      prepare_office_with_visuals(&locked_doc, "locked.doc", None, None),
      Err(ImportError::PasswordRequired)
    ));
    assert!(matches!(
      prepare_office_with_visuals(&locked_doc, "locked.doc", Some("wrong"), None),
      Err(ImportError::InvalidPassword)
    ));
    let unlocked_doc = prepare_office_with_visuals(&locked_doc, "locked.doc", Some(pw), None).expect("unlock .doc");
    assert!(snapshot_plain_text(&unlocked_doc).contains(secret_phrase));

    // Encrypted `.odt` (ODF 1.3 AES-256-CBC + PBKDF2)
    let plain_odt = craft_odf::text::export(&shared_doc).unwrap();
    let locked_odt = craft_odf::text::encrypt(&plain_odt, pw).unwrap();
    assert!(matches!(
      prepare_office_with_visuals(&locked_odt, "locked.odt", None, None),
      Err(ImportError::PasswordRequired)
    ));
    assert!(matches!(
      prepare_office_with_visuals(&locked_odt, "locked.odt", Some("wrong"), None),
      Err(ImportError::InvalidPassword)
    ));
    let unlocked_odt = prepare_office_with_visuals(&locked_odt, "locked.odt", Some(pw), None).expect("unlock .odt");
    assert!(snapshot_plain_text(&unlocked_odt).contains(secret_phrase));
  }

  #[test]
  fn cycle6_bounds_fodt_parsing_display_equation_objects_and_secondary_story_hygiene() {
    // A6-8: Pre-allocation RTF block bomb fails closed with `ImportError::TooLarge`.
    let rtf_bomb = format!("{{\\rtf1\\ansi {}}}", "\\\n".repeat(50_000));
    assert!(matches!(
      prepare_office_with_limits(
        rtf_bomb.as_bytes(),
        "bomb.rtf",
        None,
        None,
        OfficeDocumentLimits::PREVIEW,
      ),
      Err(ImportError::TooLarge)
    ));

    // A6-9: RTF comment-range marker flood completes quickly in linear time.
    let rtf_comment_flood = format!(
      "{{\\rtf1\\ansi {{\\*\\annotation note}} {}Hello}}",
      "{\\*\\atrfstart 0}".repeat(5_000)
    );
    let prepared_rtf = prepare_office_with_limits(
      rtf_comment_flood.as_bytes(),
      "flood.rtf",
      None,
      None,
      OfficeDocumentLimits::PREVIEW,
    )
    .expect("linear RTF comment marker handling");
    assert!(snapshot_plain_text(&prepared_rtf).contains("Hello"));

    // A6-10: Compact ODT XML element/block bomb fails closed with `ImportError::TooLarge`.
    let odt_bomb_xml = format!(
      r#"<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"><office:body><office:text>{}</office:text></office:body></office:document-content>"#,
      "<text:p/>".repeat(60_000)
    );
    let mut odt_buf = std::io::Cursor::new(Vec::new());
    {
      use std::io::Write as _;
      let mut writer = zip::ZipWriter::new(&mut odt_buf);
      let stored = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
      writer.start_file("mimetype", stored).unwrap();
      writer.write_all(b"application/vnd.oasis.opendocument.text").unwrap();
      let deflated = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
      writer.start_file("content.xml", deflated).unwrap();
      writer.write_all(odt_bomb_xml.as_bytes()).unwrap();
      writer.finish().unwrap();
    }
    let odt_bomb = odt_buf.into_inner();
    assert!(matches!(
      prepare_office_with_limits(&odt_bomb, "bomb.odt", None, None, OfficeDocumentLimits::PREVIEW),
      Err(ImportError::TooLarge)
    ));

    // B6-4: Valid FODT with leading comment mentioning `<office:document>`, quoted `>` in an
    // attribute value, and single-quoted `office:mimetype` imports cleanly.
    let fodt = b"<!-- template for <office:document> -->\n<office:document xmlns:office=\"urn:oasis:names:tc:opendocument:xmlns:office:1.0\" xmlns:text=\"urn:oasis:names:tc:opendocument:xmlns:text:1.0\" xmlns:x=\"urn:example\" x:note=\"a>b\"\n\toffice:mimetype='application/vnd.oasis.opendocument.text'><office:body><office:text><text:p>Flat ODT survives</text:p></office:text></office:body></office:document>";
    let prepared_fodt = prepare_office_with_visuals(fodt, "note.fodt", None, None).expect("import quoted FODT");
    assert!(snapshot_plain_text(&prepared_fodt).contains("Flat ODT survives"));

    // B6-1 + B6-3: Display equation sharing a paragraph with a footnote preserves the footnote,
    // unreferenced/deleted TextBox stories do not leak, and hidden-only header tables do not emit `" | "`.
    let mut doc = craft_wordmodel::Document::new();
    let mut eq_para = craft_wordmodel::Paragraph::new();
    eq_para
      .insert_object(
        0,
        craft_wordmodel::InlineObject::Equation {
          math: craft_wordmodel::math::Math::default(),
          linear: "x^2 + y^2".into(),
          display: true,
        },
        &craft_wordmodel::CharProps::default(),
      )
      .unwrap();
    eq_para
      .insert_object(
        eq_para.text.len(),
        craft_wordmodel::InlineObject::NoteRef {
          id: 1,
          kind: craft_wordmodel::para::NoteKind::Footnote,
          custom: String::new(),
        },
        &craft_wordmodel::CharProps::default(),
      )
      .unwrap();
    doc.body = vec![craft_wordmodel::Block::Para(eq_para).into()];
    doc.parts.insert(
      1,
      craft_wordmodel::Part {
        kind: craft_wordmodel::PartKind::Footnote,
        blocks: vec![
          craft_wordmodel::Block::Para(craft_wordmodel::Paragraph::with_text(
            "Equation proof note",
            craft_wordmodel::CharProps::default(),
          ))
          .into(),
        ],
        body: Default::default(),
      },
    );
    // Unreferenced/orphan TextBox must not resurrect as visible prose.
    doc.parts.insert(
      2,
      craft_wordmodel::Part {
        kind: craft_wordmodel::PartKind::TextBox,
        blocks: vec![
          craft_wordmodel::Block::Para(craft_wordmodel::Paragraph::with_text(
            "DeletedTextBoxSecret",
            craft_wordmodel::CharProps::default(),
          ))
          .into(),
        ],
        body: Default::default(),
      },
    );
    // Header with a 2-column table whose cells contain only hidden text must not emit `" | "`.
    let hidden_props = craft_wordmodel::CharProps {
      hidden: Some(true),
      ..Default::default()
    };
    let mut hdr_table = craft_wordmodel::Table::new(1, 2, 468.0);
    hdr_table.rows[0].cells[0].blocks =
      vec![craft_wordmodel::Block::Para(craft_wordmodel::Paragraph::with_text("SecretA", hidden_props.clone())).into()];
    hdr_table.rows[0].cells[1].blocks =
      vec![craft_wordmodel::Block::Para(craft_wordmodel::Paragraph::with_text("SecretB", hidden_props)).into()];
    doc.parts.insert(
      3,
      craft_wordmodel::Part {
        kind: craft_wordmodel::PartKind::Header,
        blocks: vec![craft_wordmodel::Block::Table(hdr_table).into()],
        body: Default::default(),
      },
    );
    doc.last_section.headers.default = Some(3);
    let converted = wordcraft_docx::from_shared_model(doc).unwrap();
    let docx_bytes = wordcraft_docx::write(&converted).unwrap();
    let prepared = prepare_office_with_visuals(&docx_bytes, "eq-and-tb.docx", None, None).expect("import docx");
    let text = snapshot_plain_text(&prepared);
    assert!(text.contains("{x}^{2}+{y}^{2}"), "{text}");
    assert!(text.contains("Equation proof note"), "{text}");
    assert!(!text.contains("DeletedTextBoxSecret"), "{text}");
    assert!(!text.contains("[Word header]"), "{text}");
    assert!(!text.contains("SecretA"), "{text}");
  }

  #[test]
  fn cycle7_bounds_and_fidelity_checkbox_equation_hidden_media_and_stories() {
    // A7-6 / B7-2: Single-paragraph ODT with >400k `<text:span/>` exceeds `PREVIEW` `max_xml_elements` and fails closed.
    let odt_span_xml = format!(
      r#"<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"><office:body><office:text><text:p>{}ok</text:p></office:text></office:body></office:document-content>"#,
      "<text:span/>".repeat(450_000)
    );
    let mut odt_buf = std::io::Cursor::new(Vec::new());
    {
      use std::io::Write as _;
      let mut writer = zip::ZipWriter::new(&mut odt_buf);
      let stored = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
      writer.start_file("mimetype", stored).unwrap();
      writer.write_all(b"application/vnd.oasis.opendocument.text").unwrap();
      let deflated = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
      writer.start_file("content.xml", deflated).unwrap();
      writer.write_all(odt_span_xml.as_bytes()).unwrap();
      writer.finish().unwrap();
    }
    assert!(matches!(
      prepare_office_with_limits(
        &odt_buf.into_inner(),
        "span-bomb.odt",
        None,
        None,
        OfficeDocumentLimits::PREVIEW,
      ),
      Err(ImportError::TooLarge)
    ));

    // A7-7: Single-paragraph RTF inline amplification bomb (distinct formatted runs) fails closed with `TooLarge`.
    let rtf_inline_bomb = format!("{{\\rtf1\\ansi {}}}", "{\\b a}{\\i a}".repeat(300_000));
    assert!(matches!(
      prepare_office_with_limits(
        rtf_inline_bomb.as_bytes(),
        "inline-bomb.rtf",
        None,
        None,
        OfficeDocumentLimits::PREVIEW,
      ),
      Err(ImportError::TooLarge)
    ));

    // A7-8: DOCX with 25k inline bookmarks completes linearly (no O(N^2) `object_at` hang).
    let mut bm_doc = Document::new();
    let mut bm_para = Paragraph::new();
    for idx in 0..25_000usize {
      bm_para
        .insert_object(
          bm_para.text.len(),
          InlineObject::BookmarkStart {
            name: format!("b{idx}"),
          },
          &CharProps::default(),
        )
        .unwrap();
    }
    bm_para
      .insert_text(bm_para.text.len(), "Linear bookmark tail", &CharProps::default())
      .unwrap();
    bm_doc.body = vec![para_block(bm_para)];
    let bm_bytes = wordcraft_docx::write(&bm_doc).unwrap();
    let bm_prepared = prepare_docx(&bm_bytes, "bookmarks.docx").expect("linear bookmark import");
    assert!(snapshot_plain_text(&bm_prepared).contains("Linear bookmark tail"));

    // B7-1 + B7-4 + B7-6 + B7-7:
    // - Checkbox + inline image must not panic; checkbox + inline LaTeX preserves formula.
    // - Numbered list item with display equation + trailing text keeps numbering intact (1, 2).
    // - Hidden `Graphic` does not leak `[Diagram: ...]`, and hidden `Image` does not swallow `Caption`.
    // - TextBox inside referenced Footnote is preserved; inactive `first`/`even` header does not leak.
    let mut doc = Document::new();
    let mut png_bytes = Vec::new();
    DynamicImage::new_rgba8(2, 2)
      .write_to(&mut Cursor::new(&mut png_bytes), ImageFormat::Png)
      .unwrap();
    doc.media.insert("pic1.png".into(), png_bytes.into());

    // B7-1a: Checkbox + space + inline image
    let make_checkbox = |checked: bool| {
      Box::new(wordcraft_doc::control::ContentControl::new(
        wordcraft_doc::ControlKind::CheckBox {
          checked,
          checked_char: '☑',
          checked_font: String::new(),
          unchecked_char: '☐',
          unchecked_font: String::new(),
        },
      ))
    };
    let mut cb_img_para = Paragraph::new();
    cb_img_para
      .insert_object(
        0,
        InlineObject::ControlStart {
          control: make_checkbox(true),
        },
        &CharProps::default(),
      )
      .unwrap();
    cb_img_para
      .insert_object(cb_img_para.text.len(), InlineObject::ControlEnd, &CharProps::default())
      .unwrap();
    cb_img_para
      .insert_text(cb_img_para.text.len(), " ", &CharProps::default())
      .unwrap();
    cb_img_para
      .insert_object(
        cb_img_para.text.len(),
        InlineObject::Image {
          media: "pic1.png".into(),
          alt: "Task figure".into(),
          w: 20.0,
          h: 20.0,
          crop: [0.0; 4],
          fx: Default::default(),
          ole: None,
          float: Default::default(),
        },
        &CharProps::default(),
      )
      .unwrap();

    // B7-1b: Checkbox + space + inline LaTeX
    let mut cb_eq_para = Paragraph::new();
    cb_eq_para
      .insert_object(
        0,
        InlineObject::ControlStart {
          control: make_checkbox(false),
        },
        &CharProps::default(),
      )
      .unwrap();
    cb_eq_para
      .insert_object(cb_eq_para.text.len(), InlineObject::ControlEnd, &CharProps::default())
      .unwrap();
    cb_eq_para
      .insert_text(cb_eq_para.text.len(), " ", &CharProps::default())
      .unwrap();
    cb_eq_para
      .insert_object(
        cb_eq_para.text.len(),
        InlineObject::Equation {
          math: wordcraft_doc::math::Math::default(),
          linear: "a^2+b^2".into(),
          display: false,
        },
        &CharProps::default(),
      )
      .unwrap();

    // B7-4: Numbered list item 1 with display equation + trailing prose, then item 2
    let list_num = Arc::make_mut(&mut doc.numbering).add_list(ListKind::Numbered);
    let mut list_eq_para = Paragraph::with_text("Before eq ", CharProps::default());
    list_eq_para.props.numbering = Some(NumRef {
      num: list_num,
      level: 0,
    });
    list_eq_para
      .insert_object(
        list_eq_para.text.len(),
        InlineObject::Equation {
          math: wordcraft_doc::math::Math::default(),
          linear: "E=mc^2".into(),
          display: true,
        },
        &CharProps::default(),
      )
      .unwrap();
    list_eq_para
      .insert_text(list_eq_para.text.len(), " after eq", &CharProps::default())
      .unwrap();
    let mut list_next = Paragraph::with_text("Second numbered item", CharProps::default());
    list_next.props.numbering = Some(NumRef {
      num: list_num,
      level: 0,
    });

    // B7-6a: Hidden Graphic + visible anchor text
    let mut hidden_gfx_para = Paragraph::with_text("Visible neighbor", CharProps::default());
    let mut hidden_float = wordcraft_doc::para::Float::default();
    hidden_float.hidden = true;
    hidden_gfx_para
      .insert_object(
        hidden_gfx_para.text.len(),
        InlineObject::Graphic {
          w: 10.0,
          h: 10.0,
          alt: "HiddenDiagramSecret".into(),
          float: hidden_float.clone(),
          graphic: Arc::new(wordcraft_doc::graphic::Graphic::default()),
        },
        &CharProps::default(),
      )
      .unwrap();

    // B7-6b: Hidden Image followed by visible Caption with matching text
    let mut hidden_img_para = Paragraph::new();
    hidden_img_para
      .insert_object(
        0,
        InlineObject::Image {
          media: "pic1.png".into(),
          alt: "Preserved Caption Text".into(),
          w: 20.0,
          h: 20.0,
          crop: [0.0; 4],
          fx: Default::default(),
          ole: None,
          float: hidden_float,
        },
        &CharProps::default(),
      )
      .unwrap();
    let visible_caption = Paragraph::with_text("Preserved Caption Text", CharProps::default()).styled("Caption");

    // B7-7a: Footnote containing a visible Shape/TextBox
    let fn_tb_id = doc.add_part(
      wordcraft_doc::PartKind::TextBox,
      vec![para_block(Paragraph::with_text(
        "FootnoteTextBoxVisible",
        CharProps::default(),
      ))],
    );
    let mut fn_body_para = Paragraph::with_text("Footnote prose ", CharProps::default());
    fn_body_para
      .insert_object(
        fn_body_para.text.len(),
        InlineObject::Shape {
          kind: wordcraft_doc::para::ShapeKind::Rectangle,
          w: 100.0,
          h: 40.0,
          fill: None,
          stroke: None,
          stroke_width: 0.0,
          float: Default::default(),
          story: Some(fn_tb_id),
          freeform: None,
          effects: Default::default(),
          extra: Default::default(),
        },
        &CharProps::default(),
      )
      .unwrap();
    let fn_id = doc.add_part(wordcraft_doc::PartKind::Footnote, vec![para_block(fn_body_para)]);
    let mut fn_anchor_para = Paragraph::with_text("See note", CharProps::default());
    fn_anchor_para
      .insert_object(
        fn_anchor_para.text.len(),
        InlineObject::NoteRef {
          id: fn_id,
          kind: wordcraft_doc::para::NoteKind::Footnote,
          custom: String::new(),
        },
        &CharProps::default(),
      )
      .unwrap();

    // B7-7b: Inactive `first` and `even` headers (`title_page = false`, `even_odd_headers = false`)
    let first_hdr = doc.add_part(
      wordcraft_doc::PartKind::Header,
      vec![para_block(Paragraph::with_text(
        "DormantFirstHeaderSecret",
        CharProps::default(),
      ))],
    );
    let even_hdr = doc.add_part(
      wordcraft_doc::PartKind::Header,
      vec![para_block(Paragraph::with_text(
        "DormantEvenHeaderSecret",
        CharProps::default(),
      ))],
    );
    doc.last_section.title_page = false;
    doc.settings.even_odd_headers = false;
    doc.last_section.headers.first = Some(first_hdr);
    doc.last_section.headers.even = Some(even_hdr);

    doc.body = vec![
      para_block(cb_img_para),
      para_block(cb_eq_para),
      para_block(list_eq_para),
      para_block(list_next),
      para_block(hidden_gfx_para),
      para_block(hidden_img_para),
      para_block(visible_caption),
      para_block(fn_anchor_para),
    ];

    let mut mapper = Mapper::new(&doc, "Cycle7 Fidelity", 64, 8 * 1024 * 1024, 10_000, None);
    mapper.map_body().expect("map_body without panic");
    let snapshot = mapper.builder.encode();
    let extracted = yjs::extract_text_from_yjs(&snapshot).expect("extract text");
    assert!(
      extracted.markdown.contains("a^{2}+b^{2}") || extracted.markdown.contains("{a}^{2}+{b}^{2}"),
      "{}",
      extracted.markdown
    );
    assert!(
      extracted.markdown.contains("Preserved Caption Text"),
      "{}",
      extracted.markdown
    );
    assert!(
      !extracted.markdown.contains("HiddenDiagramSecret"),
      "{}",
      extracted.markdown
    );
    assert!(
      extracted.markdown.contains("FootnoteTextBoxVisible"),
      "{}",
      extracted.markdown
    );
    assert!(
      !extracted.markdown.contains("DormantFirstHeaderSecret"),
      "{}",
      extracted.markdown
    );
    assert!(
      !extracted.markdown.contains("DormantEvenHeaderSecret"),
      "{}",
      extracted.markdown
    );
    assert_eq!(mapper.assets.len(), 1, "checkbox inline image retained");

    // Verify B7-4: exactly TWO numbered list items (orders 1 and 2, NOT 3)
    let ydoc = YDoc::new();
    ydoc
      .transact_mut()
      .apply_update(Update::decode_v1(&snapshot).unwrap())
      .unwrap();
    let txn = ydoc.transact();
    let blocks = txn.get_map("blocks").unwrap();
    let mut numbered_orders: Vec<f64> = Vec::new();
    for (_, block) in blocks.iter(&txn) {
      if let yrs::Out::YMap(map) = block
        && matches!(map.get(&txn, "prop:type"), Some(yrs::Out::Any(yrs::Any::String(t))) if t.as_ref() == "numbered")
        && let Some(yrs::Out::Any(yrs::Any::Number(order))) = map.get(&txn, "prop:order")
        && let Some(value) = order.as_f64()
      {
        numbered_orders.push(value);
      }
    }
    numbered_orders.sort_by(|a, b| a.total_cmp(b));
    assert_eq!(numbered_orders, vec![1.0, 2.0]);

    // B7-6c: Deleted/hidden RTF footnote must not leak into imported document.
    let rtf_deleted_note =
      br"{\rtf1\ansi Keep{\deleted{\footnote DeletedRtfNoteSecret}}{\v{\footnote HiddenRtfNoteSecret}}.}";
    let rtf_prepared = prepare_office_with_visuals(rtf_deleted_note, "rev-note.rtf", None, None).expect("import rtf");
    let rtf_text = snapshot_plain_text(&rtf_prepared);
    assert!(rtf_text.contains("Keep"), "{rtf_text}");
    assert!(!rtf_text.contains("DeletedRtfNoteSecret"), "{rtf_text}");
    assert!(!rtf_text.contains("HiddenRtfNoteSecret"), "{rtf_text}");
  }

  #[test]
  fn cycle8_bounds_and_fidelity_checkbox_del_hidden_fields_ruby_rtf_odf_and_caption() {
    use std::io::Write as _;
    use wordcraft_doc::para::{InlineObject, Paragraph};
    use wordcraft_doc::props::CharProps;
    use wordcraft_doc::styles::{Style, StyleKind};
    use wordcraft_doc::{Document, Revision, RevisionKind};

    // B8-1(1) + B8-6 + B8-7 via Document + Mapper:
    let mut doc = Document::new();
    doc.revisions.push(Revision::new(RevisionKind::Delete, "Reviewer", ""));
    let mut hidden_heading_style = Style {
      id: "HiddenHeading".into(),
      name: "HiddenHeading".into(),
      kind: StyleKind::Paragraph,
      ..Default::default()
    };
    hidden_heading_style.para.outline_level = Some(0);
    hidden_heading_style.chr.hidden = Some(true);
    std::sync::Arc::make_mut(&mut doc.styles)
      .styles
      .push(hidden_heading_style);

    // 1. B8-1(1): Checkbox SDT whose closing ControlEnd sits inside a deleted run must NOT
    //    swallow the following visible task text.
    let mut cb_del_end = Paragraph::new();
    let cb_ctl = wordcraft_doc::control::ContentControl::new(wordcraft_doc::ControlKind::CheckBox {
      checked: true,
      checked_char: '☑',
      checked_font: String::new(),
      unchecked_char: '☐',
      unchecked_font: String::new(),
    });
    cb_del_end
      .insert_object(
        0,
        InlineObject::ControlStart {
          control: Box::new(cb_ctl),
        },
        &CharProps::default(),
      )
      .unwrap();
    let at = cb_del_end.text.len();
    cb_del_end
      .insert_text(
        at,
        "x",
        &CharProps {
          del: Some(0),
          ..Default::default()
        },
      )
      .unwrap();
    let at = cb_del_end.text.len();
    cb_del_end
      .insert_object(
        at,
        InlineObject::ControlEnd,
        &CharProps {
          del: Some(0),
          ..Default::default()
        },
      )
      .unwrap();
    let at = cb_del_end.text.len();
    cb_del_end
      .insert_text(at, " VisibleTaskAfterDeletedControlEnd", &CharProps::default())
      .unwrap();

    // 2. B8-6: Paragraph styled with a hidden heading style, visible head, display equation,
    //    and style-inherited hidden tail must keep the tail hidden after splitting.
    let mut split_hidden_heading = Paragraph::new();
    split_hidden_heading.props.style = Some("HiddenHeading".into());
    split_hidden_heading
      .insert_text(
        0,
        "VisibleHead",
        &CharProps {
          hidden: Some(false),
          ..Default::default()
        },
      )
      .unwrap();
    let at = split_hidden_heading.text.len();
    split_hidden_heading
      .insert_object(
        at,
        InlineObject::Equation {
          linear: "x+1".into(),
          display: true,
          math: Default::default(),
        },
        &CharProps {
          hidden: Some(false),
          ..Default::default()
        },
      )
      .unwrap();
    let at = split_hidden_heading.text.len();
    split_hidden_heading
      .insert_text(at, "StyleHiddenTailSecret", &CharProps::default())
      .unwrap();

    // 3. B8-7: Caption with a hyperlink matching image alt must NOT be collapsed.
    let mut img_bytes = Vec::new();
    image::RgbaImage::from_pixel(1, 1, image::Rgba([0, 0, 0, 255]))
      .write_to(&mut std::io::Cursor::new(&mut img_bytes), image::ImageFormat::Png)
      .unwrap();
    let media_key = doc.add_media(img_bytes, "png");
    let mut img_para = Paragraph::new();
    img_para
      .insert_object(
        0,
        InlineObject::Image {
          media: media_key,
          w: 40.0,
          h: 40.0,
          alt: "Linked Figure Caption".into(),
          float: Default::default(),
          crop: [0.0; 4],
          fx: Default::default(),
          ole: None,
        },
        &CharProps::default(),
      )
      .unwrap();
    let mut linked_caption = Paragraph::new();
    linked_caption.props.style = Some("Caption".into());
    linked_caption
      .insert_text(
        0,
        "Linked Figure Caption",
        &CharProps {
          link: Some("https://example.com/fig".into()),
          ..Default::default()
        },
      )
      .unwrap();

    doc.body = vec![
      para_block(cb_del_end),
      para_block(split_hidden_heading),
      para_block(img_para),
      para_block(linked_caption),
    ];

    let mut mapper = Mapper::new(&doc, "Cycle8 Fidelity", 64, 8 * 1024 * 1024, 10_000, None);
    mapper.map_body().expect("map_body");
    let snapshot = mapper.builder.encode();
    let extracted = yjs::extract_text_from_yjs(&snapshot).expect("extract text");
    assert!(
      extracted.markdown.contains("VisibleTaskAfterDeletedControlEnd"),
      "{}",
      extracted.markdown
    );
    assert!(extracted.markdown.contains("VisibleHead"), "{}", extracted.markdown);
    assert!(
      !extracted.markdown.contains("StyleHiddenTailSecret"),
      "{}",
      extracted.markdown
    );
    assert!(
      extracted.markdown.contains("https://example.com/fig"),
      "linked caption must not be collapsed: {}",
      extracted.markdown
    );

    // 4. B8-1(2) + B8-2: Raw OOXML DOCX with mixed-visibility field result + vanished ruby run +
    //    SDT with inner vanished text keeps visible text and drops vanished text.
    let mut docx_buf = std::io::Cursor::new(Vec::new());
    {
      let mut zip = zip::ZipWriter::new(&mut docx_buf);
      let opts = zip::write::SimpleFileOptions::default();
      zip.start_file("[Content_Types].xml", opts).unwrap();
      zip
        .write_all(
          br#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#,
        )
        .unwrap();
      zip.start_file("_rels/.rels", opts).unwrap();
      zip
        .write_all(
          br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#,
        )
        .unwrap();
      zip.start_file("word/document.xml", opts).unwrap();
      zip
        .write_all(
          br#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml">
  <w:body>
    <w:p>
      <w:r><w:fldChar w:fldCharType="begin"/></w:r>
      <w:r><w:instrText>REF foo</w:instrText></w:r>
      <w:r><w:fldChar w:fldCharType="separate"/></w:r>
      <w:r><w:t>VisibleField</w:t></w:r>
      <w:r><w:rPr><w:vanish/></w:rPr><w:t>HiddenFieldSecret</w:t></w:r>
      <w:r><w:fldChar w:fldCharType="end"/></w:r>
    </w:p>
    <w:p>
      <w:r><w:ruby><w:rt><w:r><w:rPr><w:vanish/></w:rPr><w:t>HiddenRtSecret</w:t></w:r><w:r><w:t>VisibleRt</w:t></w:r></w:rt><w:rubyBase><w:r><w:t>BaseText</w:t></w:r><w:r><w:rPr><w:vanish/></w:rPr><w:t>HiddenBaseSecret</w:t></w:r></w:rubyBase></w:ruby></w:r>
    </w:p>
    <w:p>
      <w:sdt><w:sdtPr><w14:checkbox><w14:checked w14:val="1"/></w14:checkbox></w:sdtPr><w:sdtContent><w:r><w:rPr><w:vanish/></w:rPr><w:t>X</w:t></w:r></w:sdtContent></w:sdt>
      <w:r><w:t>AfterVanishedCheckbox</w:t></w:r>
    </w:p>
  </w:body>
</w:document>"#,
        )
        .unwrap();
      zip.finish().unwrap();
    }
    let docx_prepared = prepare_office_with_visuals(&docx_buf.into_inner(), "mixed.docx", None, None).unwrap();
    let docx_text = snapshot_plain_text(&docx_prepared);
    assert!(docx_text.contains("VisibleField"), "{docx_text}");
    assert!(!docx_text.contains("HiddenFieldSecret"), "{docx_text}");
    assert!(docx_text.contains("BaseText"), "{docx_text}");
    assert!(!docx_text.contains("HiddenRtSecret"), "{docx_text}");
    assert!(!docx_text.contains("HiddenBaseSecret"), "{docx_text}");
    assert!(docx_text.contains("AfterVanishedCheckbox"), "{docx_text}");

    // 5. B8-4: ODF hidden section (`text:display="none"`) in header AND body hides text,
    //    annotations, and shapes.
    let fodt = br#"<?xml version="1.0" encoding="UTF-8"?>
<office:document xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
  xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0"
  xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"
  xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0"
  xmlns:svg="urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0"
  office:version="1.3" office:mimetype="application/vnd.oasis.opendocument.text">
  <office:master-styles>
    <style:master-page style:name="Standard">
      <style:header>
        <text:section text:name="HdrSec" text:display="none">
          <text:p>HiddenHeaderSectionSecret</text:p>
        </text:section>
        <text:p>VisibleHeader</text:p>
      </style:header>
    </style:master-page>
  </office:master-styles>
  <office:body>
    <office:text>
      <text:p>VisibleBody</text:p>
      <text:section text:name="BodySec" text:display="none">
        <text:p>HiddenBodyText<office:annotation><text:p>HiddenAnnotationSecret</text:p></office:annotation><draw:frame svg:width="40pt" svg:height="20pt"><draw:text-box><text:p>HiddenShapeTextSecret</text:p></draw:text-box></draw:frame></text:p>
      </text:section>
    </office:text>
  </office:body>
</office:document>"#;
    let fodt_prepared = prepare_office_with_visuals(fodt, "hidden-sec.fodt", None, None).unwrap();
    let fodt_text = snapshot_plain_text(&fodt_prepared);
    assert!(fodt_text.contains("VisibleBody"), "{fodt_text}");
    assert!(!fodt_text.contains("HiddenHeaderSectionSecret"), "{fodt_text}");
    assert!(!fodt_text.contains("HiddenBodyText"), "{fodt_text}");
    assert!(!fodt_text.contains("HiddenAnnotationSecret"), "{fodt_text}");
    assert!(!fodt_text.contains("HiddenShapeTextSecret"), "{fodt_text}");

    // 6. B8-5 / A8-5 / A8-9: RTF hidden/deleted pictures and hidden footnote ref do not leak.
    let rtf = br"{\rtf1\ansi Keep{\v{\*\shppict{\pict\pngblip 89504e470d0a1a0a0000000d49484452000000010000000108060000001f15c4890000000d49444154789c63000100000500010d0a2db40000000049454e44ae426082}}}{\v\chdate}.}";
    let rtf_prepared = prepare_office_with_visuals(rtf, "hidden-rtf.rtf", None, None).unwrap();
    let rtf_text = snapshot_plain_text(&rtf_prepared);
    assert!(rtf_text.contains("Keep"), "{rtf_text}");
    assert!(
      rtf_prepared.assets.is_empty(),
      "hidden RTF pict must not import as asset"
    );
  }

  #[test]
  fn cycle9_blocks_hidden_and_deleted_leaks_across_docx_odf_and_rtf() {
    use std::io::Write;

    // 1. DOCX: vanished OMML math, hidden nested group, ruby delText/char-style hidden,
    //    block SDT checkbox with vanished inner run, tracked-deleted table row (`w:trPr/w:del`),
    //    and deeply nested table fallback (> MAX_TABLE_DEPTH).
    let mut deep_tbl = String::from(
      r#"<w:tbl><w:tr><w:tc><w:p><w:r><w:t>DeepVisible</w:t></w:r><w:del w:id="9" w:author="A"><w:r><w:delText>DeepDelSecret</w:delText></w:r></w:del><w:r><w:rPr><w:vanish/></w:rPr><w:t>DeepVanishSecret</w:t></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText>DEEPINSTRSECRET</w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p></w:tc></w:tr></w:tbl>"#,
    );
    for _ in 0..25 {
      deep_tbl = format!("<w:tbl><w:tr><w:tc>{deep_tbl}</w:tc></w:tr></w:tbl>");
    }
    let mut docx_buf = std::io::Cursor::new(Vec::new());
    {
      let mut zip = zip::ZipWriter::new(&mut docx_buf);
      let opts = zip::write::SimpleFileOptions::default();
      zip.start_file("[Content_Types].xml", opts).unwrap();
      zip
        .write_all(
          br#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/></Types>"#,
        )
        .unwrap();
      zip.start_file("_rels/.rels", opts).unwrap();
      zip
        .write_all(
          br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#,
        )
        .unwrap();
      zip.start_file("word/_rels/document.xml.rels", opts).unwrap();
      zip
        .write_all(
          br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rIdStyles" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/></Relationships>"#,
        )
        .unwrap();
      zip.start_file("word/styles.xml", opts).unwrap();
      zip
        .write_all(
          br#"<?xml version="1.0" encoding="UTF-8"?><w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:style w:type="character" w:styleId="HideChar"><w:name w:val="HideChar"/><w:rPr><w:vanish/></w:rPr></w:style></w:styles>"#,
        )
        .unwrap();
      zip.start_file("word/document.xml", opts).unwrap();
      let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"
  xmlns:m="http://schemas.openxmlformats.org/officeDocument/2006/math"
  xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml"
  xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"
  xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"
  xmlns:wpg="http://schemas.microsoft.com/office/word/2010/wordprocessingGroup"
  xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape">
  <w:body>
    <w:p>
      <m:oMath>
        <m:r><m:t>x+1</m:t></m:r>
        <m:r><w:rPr><w:vanish/></w:rPr><m:t>HIDDEN_MATH_SECRET</m:t></m:r>
        <w:r><w:rPr><w:vanish/></w:rPr><w:t>HIDDEN_WMATH_SECRET</w:t></w:r>
      </m:oMath>
    </w:p>
    <w:p>
      <w:r><w:ruby><w:rt><w:r><w:rPr><w:rStyle w:val="HideChar"/></w:rPr><w:t>HiddenRubyCharSecret</w:t></w:r><w:r><w:delText>DeletedRubySecret</w:delText></w:r></w:rt><w:rubyBase><w:r><w:t>VisibleRubyBase</w:t></w:r></w:rubyBase></w:ruby></w:r>
    </w:p>
    <w:p>
      <w:r><w:drawing><wp:inline><wp:extent cx="914400" cy="457200"/><wp:docPr id="1" name="OuterGroup"/><a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingGroup"><wpg:wgp><wpg:cNvGrpSpPr/><wpg:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="457200"/><a:chOff x="0" y="0"/><a:chExt cx="914400" cy="457200"/></a:xfrm></wpg:grpSpPr><wpg:grpSp><wpg:cNvPr id="2" name="HiddenSubGroup" hidden="1"/><wpg:cNvGrpSpPr/><wpg:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="457200"/><a:chOff x="0" y="0"/><a:chExt cx="914400" cy="457200"/></a:xfrm></wpg:grpSpPr><wps:wsp><wps:cNvSpPr txBox="1"/><wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="457200"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr><wps:txbx><w:txbxContent><w:p><w:r><w:t>HiddenSubGroupSecret</w:t></w:r></w:p></w:txbxContent></wps:txbx></wps:wsp></wpg:grpSp></wpg:wgp></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
    </w:p>
    <w:sdt>
      <w:sdtPr><w14:checkbox><w14:checked w14:val="1"/></w14:checkbox></w:sdtPr>
      <w:sdtContent><w:p><w:r><w:rPr><w:vanish/></w:rPr><w:t>X</w:t></w:r><w:r><w:t>BlockSdtVisible</w:t></w:r></w:p></w:sdtContent>
    </w:sdt>
    <w:tbl>
      <w:tr><w:trPr><w:del w:id="5" w:author="A"/></w:trPr><w:tc><w:p><w:r><w:t>DeletedRowSecret</w:t></w:r></w:p></w:tc></w:tr>
      <w:tr><w:tc><w:p><w:r><w:t>KeptRowVisible</w:t></w:r></w:p></w:tc></w:tr>
    </w:tbl>
    {deep_tbl}
  </w:body>
</w:document>"#
      );
      zip.write_all(xml.as_bytes()).unwrap();
      zip.finish().unwrap();
    }
    let docx_bytes = docx_buf.into_inner();
    let docx_prepared = prepare_office_with_visuals(&docx_bytes, "cycle9.docx", None, None).unwrap();
    let docx_text = snapshot_plain_text(&docx_prepared);
    assert!(docx_text.contains("VisibleRubyBase"), "{docx_text}");
    assert!(docx_text.contains("KeptRowVisible"), "{docx_text}");
    assert!(
      docx_text.contains(r#""todoChecked":true"#),
      "block SDT checkbox must survive inner vanished run: {docx_text}"
    );
    // Verify deep nested table fallback (> MAX_TABLE_DEPTH) via `craft_docx::read` directly:
    // keeps `DeepVisible` while dropping deleted/vanished/field-instruction secrets.
    let raw_docx = wordcraft_docx::read(&docx_bytes).expect("wordcraft_docx::read");
    let raw_json = serde_json::to_string(&raw_docx).expect("serialize raw docx");
    assert!(raw_json.contains("DeepVisible"), "{raw_json}");
    for secret in [
      "HIDDEN_MATH_SECRET",
      "HIDDEN_WMATH_SECRET",
      "HiddenRubyCharSecret",
      "DeletedRubySecret",
      "HiddenSubGroupSecret",
      "DeletedRowSecret",
      "DeepDelSecret",
      "DeepVanishSecret",
      "DEEPINSTRSECRET",
    ] {
      assert!(!docx_text.contains(secret), "leaked {secret}: {docx_text}");
    }
    for deep_secret in ["DeepDelSecret", "DeepVanishSecret", "DEEPINSTRSECRET"] {
      assert!(!raw_json.contains(deep_secret), "leaked {deep_secret} in raw docx");
    }

    // 2. ODF: default-style `text:display="none"` with explicit `text:display="true"` visible
    //    override, `text:hidden-text`, `text:hidden-paragraph`, hidden-section loose drawing,
    //    and hidden/deleted ruby & placeholder.
    let fodt = br#"<?xml version="1.0" encoding="UTF-8"?>
<office:document xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
  xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0"
  xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"
  xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0"
  xmlns:svg="urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0"
  office:version="1.3" office:mimetype="application/vnd.oasis.opendocument.text">
  <office:styles>
    <style:default-style style:family="paragraph">
      <style:text-properties text:display="none"/>
    </style:default-style>
    <style:style style:name="ShowSpan" style:family="text">
      <style:text-properties text:display="true"/>
    </style:style>
    <style:style style:name="ShowPara" style:family="paragraph">
      <style:text-properties text:display="true"/>
    </style:style>
  </office:styles>
  <office:body>
    <office:text>
      <text:p>DefaultHiddenSecret<text:span text:style-name="ShowSpan">ExplicitlyShown</text:span></text:p>
      <text:p text:style-name="ShowPara"><text:hidden-text text:is-hidden="true" text:string-value="HiddenFieldSecret">HiddenFieldSecret</text:hidden-text>KeepPara</text:p>
      <text:p text:style-name="ShowPara"><text:hidden-paragraph text:is-hidden="true"/>HiddenParaWholeSecret</text:p>
      <text:section text:name="LooseHide" text:display="none">
        <draw:frame svg:width="40pt" svg:height="20pt"><draw:text-box><text:p>LooseSectionShapeSecret</text:p></draw:text-box></draw:frame>
      </text:section>
      <text:p><text:ruby><text:ruby-base>DefaultHiddenRubySecret</text:ruby-base><text:ruby-text>DefaultHiddenRtSecret</text:ruby-text></text:ruby><text:placeholder text:placeholder-type="text">DefaultHiddenPlaceholderSecret</text:placeholder></text:p>
    </office:text>
  </office:body>
</office:document>"#;
    let fodt_prepared = prepare_office_with_visuals(fodt, "cycle9.fodt", None, None).unwrap();
    let fodt_text = snapshot_plain_text(&fodt_prepared);
    assert!(fodt_text.contains("ExplicitlyShown"), "{fodt_text}");
    assert!(fodt_text.contains("KeepPara"), "{fodt_text}");
    for secret in [
      "DefaultHiddenSecret",
      "HiddenFieldSecret",
      "HiddenParaWholeSecret",
      "LooseSectionShapeSecret",
      "DefaultHiddenRubySecret",
      "DefaultHiddenRtSecret",
      "DefaultHiddenPlaceholderSecret",
    ] {
      assert!(!fodt_text.contains(secret), "leaked {secret}: {fodt_text}");
    }

    // 3. RTF: hidden `\shpgrp` and unsupported hidden `\shp` (`shapeType=75`, `fHidden=1`)
    //    must suppress `\shprslt` fallback text.
    let rtf = br"{\rtf1\ansi KeepRtf{\v{\shpgrp{\shprslt{\plain HiddenShpGrpSecret}}}}{\shp{\*\shpinst{\sp{\sn shapeType}{\sv 75}}{\sp{\sn fHidden}{\sv 1}}}{\shprslt{\plain HiddenShp75Secret}}}}";
    let rtf_prepared = prepare_office_with_visuals(rtf, "cycle9.rtf", None, None).unwrap();
    let rtf_text = snapshot_plain_text(&rtf_prepared);
    assert!(rtf_text.contains("KeepRtf"), "{rtf_text}");
    assert!(!rtf_text.contains("HiddenShpGrpSecret"), "{rtf_text}");
    assert!(!rtf_text.contains("HiddenShp75Secret"), "{rtf_text}");
  }

  #[test]
  fn cycle10_prevents_deleted_table_loop_and_closes_non_displaying_fields_math_style_odf_and_rtf_leaks() {
    use std::io::Write as _;
    // 1. DOCX: all-deleted table (F10-1, must terminate without hanging), deleted-row callout
    //    frame & textbox (F10-2), non-displaying SET/XE fields (F10-10), and OMML character
    //    style `w:vanish` (F10-11).
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opt = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    zip.start_file("[Content_Types].xml", opt).unwrap();
    zip
      .write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
  <Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>
</Types>"#,
      )
      .unwrap();
    zip.start_file("_rels/.rels", opt).unwrap();
    zip
      .write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
</Relationships>"#,
      )
      .unwrap();
    zip.start_file("word/_rels/document.xml.rels", opt).unwrap();
    zip
      .write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
</Relationships>"#,
      )
      .unwrap();
    zip.start_file("word/styles.xml", opt).unwrap();
    zip
      .write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:style w:type="character" w:styleId="HiddenMathChar">
    <w:name w:val="HiddenMathChar"/>
    <w:rPr><w:vanish/></w:rPr>
  </w:style>
</w:styles>"#,
      )
      .unwrap();
    zip.start_file("word/document.xml", opt).unwrap();
    zip
      .write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"
  xmlns:m="http://schemas.openxmlformats.org/officeDocument/2006/math">
  <w:body>
    <w:p><w:r><w:t>BeforeDeletedTable</w:t></w:r></w:p>
    <w:tbl>
      <w:tr><w:trPr><w:del w:id="1" w:author="A"/></w:trPr><w:tc><w:p><w:r><w:t>AllDeletedTableCellSecret</w:t></w:r></w:p></w:tc></w:tr>
    </w:tbl>
    <w:tbl>
      <w:tblPr><w:tblStyle w:val="MyoxusCalloutFrame"/></w:tblPr>
      <w:tr><w:trPr><w:del w:id="2" w:author="A"/></w:trPr><w:tc><w:p><w:pPr><w:pStyle w:val="MyoxusCallout"/></w:pPr><w:r><w:t>DeletedCalloutSecret</w:t></w:r></w:p></w:tc></w:tr>
    </w:tbl>
    <w:p>
      <w:r><w:fldChar w:fldCharType="begin"/></w:r>
      <w:r><w:instrText> SET secretVar 42 </w:instrText></w:r>
      <w:r><w:fldChar w:fldCharType="separate"/></w:r>
      <w:r><w:t>SetFieldSecretResult</w:t></w:r>
      <w:r><w:fldChar w:fldCharType="end"/></w:r>
      <w:r><w:t>AfterFields</w:t></w:r>
    </w:p>
    <w:p>
      <m:oMath>
        <m:r><w:rPr><w:rStyle w:val="HiddenMathChar"/></w:rPr><m:t>StyleVanishMathSecret</m:t></m:r>
        <m:r><w:rPr><w:rStyle w:val="HiddenMathChar"/><w:vanish w:val="0"/></w:rPr><m:t>ShownMathOverride</m:t></m:r>
      </m:oMath>
    </w:p>
  </w:body>
</w:document>"#,
      )
      .unwrap();
    let docx_bytes = zip.finish().unwrap().into_inner();
    let docx_prepared = prepare_office_with_visuals(&docx_bytes, "cycle10.docx", None, None).unwrap();
    let docx_text = snapshot_plain_text(&docx_prepared);
    assert!(docx_text.contains("BeforeDeletedTable"), "{docx_text}");
    assert!(docx_text.contains("AfterFields"), "{docx_text}");
    assert!(docx_text.contains("ShownMathOverride"), "{docx_text}");
    for secret in [
      "AllDeletedTableCellSecret",
      "DeletedCalloutSecret",
      "SetFieldSecretResult",
      "StyleVanishMathSecret",
    ] {
      assert!(!docx_text.contains(secret), "leaked {secret}: {docx_text}");
    }

    // 2. ODF: nested named `<text:span>` inside hidden named style must stay hidden (F10-3),
    //    and explicitly visible `<text:ruby>` inside hidden paragraph must remain visible (F10-4).
    let fodt = br#"<?xml version="1.0" encoding="UTF-8"?>
<office:document xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
  xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0"
  xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"
  office:version="1.3" office:mimetype="application/vnd.oasis.opendocument.text">
  <office:styles>
    <style:style style:name="HiddenNamed" style:family="text">
      <style:text-properties text:display="none"/>
    </style:style>
    <style:style style:name="BoldNamed" style:family="text">
      <style:text-properties fo:font-weight="bold"/>
    </style:style>
    <style:style style:name="HiddenPara" style:family="paragraph">
      <style:text-properties text:display="none"/>
    </style:style>
    <style:style style:name="ShowRuby" style:family="text">
      <style:text-properties text:display="true"/>
    </style:style>
  </office:styles>
  <office:body>
    <office:text>
      <text:p>VisibleLead <text:span text:style-name="HiddenNamed"><text:span text:style-name="BoldNamed">NestedNamedHiddenSecret</text:span></text:span></text:p>
      <text:p text:style-name="HiddenPara">HiddenParaLead<text:ruby><text:ruby-base><text:span text:style-name="ShowRuby">VisibleRubyBase</text:span></text:ruby-base><text:ruby-text><text:span text:style-name="ShowRuby">VisibleRubyRt</text:span></text:ruby-text></text:ruby></text:p>
    </office:text>
  </office:body>
</office:document>"#;
    let fodt_prepared = prepare_office_with_visuals(fodt, "cycle10.fodt", None, None).unwrap();
    let fodt_text = snapshot_plain_text(&fodt_prepared);
    assert!(fodt_text.contains("VisibleLead"), "{fodt_text}");
    assert!(fodt_text.contains("VisibleRubyBase"), "{fodt_text}");
    assert!(!fodt_text.contains("NestedNamedHiddenSecret"), "{fodt_text}");
    assert!(!fodt_text.contains("HiddenParaLead"), "{fodt_text}");

    // 3. RTF: `\shpgrp` with `fHidden=1` in `\shpinst` (F10-8), `\pict` inside `\fldinst` (F10-9),
    //    and non-displaying `SET`/`XE` `\fldrslt` (F10-10).
    let rtf = br"{\rtf1\ansi KeepRtf10{\shpgrp{\*\shpinst{\sp{\sn fHidden}{\sv 1}}}{\shp{\shprslt{\plain HiddenGroupChildSecret}}}}{\field{\*\fldinst SET secret 1}{\fldrslt RtfSetFieldSecret}}{\field{\*\fldinst XE secret}{\fldrslt RtfXeFieldSecret}}{\field{\*\fldinst HYPERLINK {\pict\pngblip 89504e470d0a1a0a0000000d49484452}}{\fldrslt LinkLabel}}}";
    let rtf_prepared = prepare_office_with_visuals(rtf, "cycle10.rtf", None, None).unwrap();
    let rtf_text = snapshot_plain_text(&rtf_prepared);
    assert!(rtf_text.contains("KeepRtf10"), "{rtf_text}");
    assert!(rtf_text.contains("LinkLabel"), "{rtf_text}");
    assert!(
      rtf_prepared.assets.is_empty(),
      "pict inside fldinst must not emit asset"
    );
    for secret in ["HiddenGroupChildSecret", "RtfSetFieldSecret", "RtfXeFieldSecret"] {
      assert!(!rtf_text.contains(secret), "leaked {secret}: {rtf_text}");
    }
  }

  #[test]
  fn cycle11_closes_spilled_nested_omml_odf_and_rtf_field_and_hidden_edge_leaks() {
    use std::io::Write as _;

    // 1. DOCX:
    //    - F11-1/S11-4: Display equation inside range-emitted `SET` field + trailing text.
    //    - F11-2/S11-5: Multi-paragraph spilled `PRIVATE` / `SET` field.
    //    - F11-3: Nested `<w:fldSimple w:instr="SET ...">` inside outer `REF` field result.
    //    - F11-4: `<w:fldSimple w:instr="SET ...">` inside OMML `<m:oMath>`.
    //    - F11-5: Visible `<m:r>` with non-vanished `w:rStyle` when `Normal` sets `w:vanish`.
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opt = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    zip.start_file("[Content_Types].xml", opt).unwrap();
    zip
      .write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
  <Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>
</Types>"#,
      )
      .unwrap();
    zip.start_file("_rels/.rels", opt).unwrap();
    zip
      .write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
</Relationships>"#,
      )
      .unwrap();
    zip.start_file("word/_rels/document.xml.rels", opt).unwrap();
    zip
      .write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
</Relationships>"#,
      )
      .unwrap();
    zip.start_file("word/styles.xml", opt).unwrap();
    zip
      .write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
    <w:name w:val="Normal"/>
    <w:rPr><w:vanish/></w:rPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="VisiblePara">
    <w:name w:val="VisiblePara"/>
    <w:basedOn w:val="Normal"/>
    <w:rPr><w:vanish w:val="0"/></w:rPr>
  </w:style>
  <w:style w:type="character" w:styleId="BoldOnlyChar">
    <w:name w:val="BoldOnlyChar"/>
    <w:rPr><w:b/></w:rPr>
  </w:style>
</w:styles>"#,
      )
      .unwrap();
    zip.start_file("word/document.xml", opt).unwrap();
    zip
      .write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"
  xmlns:m="http://schemas.openxmlformats.org/officeDocument/2006/math">
  <w:body>
    <w:p>
      <w:pPr><w:pStyle w:val="VisiblePara"/></w:pPr>
      <w:r><w:fldChar w:fldCharType="begin"/></w:r>
      <w:r><w:instrText>SET eqSecret 1</w:instrText></w:r>
      <w:r><w:fldChar w:fldCharType="separate"/></w:r>
      <w:ins w:id="1" w:author="A"><m:oMathPara><m:oMath><m:r><m:t>DisplayEqSecret11</m:t></m:r></m:oMath></m:oMathPara></w:ins>
      <w:r><w:t>AfterEqSecret11</w:t></w:r>
      <w:r><w:fldChar w:fldCharType="end"/></w:r>
      <w:r><w:t>VisibleAfterEq</w:t></w:r>
    </w:p>
    <w:p>
      <w:pPr><w:pStyle w:val="VisiblePara"/></w:pPr>
      <w:r><w:fldChar w:fldCharType="begin"/></w:r>
      <w:r><w:instrText>PRIVATE</w:instrText></w:r>
      <w:r><w:fldChar w:fldCharType="separate"/></w:r>
      <w:r><w:t>SpilledSecretP1</w:t></w:r>
    </w:p>
    <w:p>
      <w:pPr><w:pStyle w:val="VisiblePara"/></w:pPr>
      <w:r><w:t>SpilledSecretP2</w:t></w:r>
      <w:r><w:fldChar w:fldCharType="end"/></w:r>
      <w:r><w:t>VisibleAfterSpill</w:t></w:r>
    </w:p>
    <w:p>
      <w:pPr><w:pStyle w:val="VisiblePara"/></w:pPr>
      <w:r><w:fldChar w:fldCharType="begin"/></w:r>
      <w:r><w:instrText>REF outerBookmark</w:instrText></w:r>
      <w:r><w:fldChar w:fldCharType="separate"/></w:r>
      <w:r><w:t>OuterRefVisible </w:t></w:r>
      <w:fldSimple w:instr="SET inner 1"><w:r><w:t>NestedFldSimpleSecret</w:t></w:r></w:fldSimple>
      <w:r><w:fldChar w:fldCharType="end"/></w:r>
    </w:p>
    <w:p>
      <w:pPr><w:pStyle w:val="VisiblePara"/></w:pPr>
      <m:oMath>
        <m:r><w:rPr><w:rStyle w:val="BoldOnlyChar"/></w:rPr><m:t>VisibleMathBoldChar</m:t></m:r>
        <w:fldSimple w:instr="SET ommlSec 1"><m:r><m:t>OmmlFldSimpleSecret</m:t></m:r></w:fldSimple>
      </m:oMath>
    </w:p>
  </w:body>
</w:document>"#,
      )
      .unwrap();
    let docx_bytes = zip.finish().unwrap().into_inner();
    let docx_prepared = prepare_office_with_visuals(&docx_bytes, "cycle11.docx", None, None).unwrap();
    let docx_text = snapshot_plain_text(&docx_prepared);
    for expected in [
      "VisibleAfterEq",
      "VisibleAfterSpill",
      "OuterRefVisible",
      "VisibleMathBoldChar",
    ] {
      assert!(docx_text.contains(expected), "missing {expected}: {docx_text}");
    }
    for secret in [
      "DisplayEqSecret11",
      "AfterEqSecret11",
      "SpilledSecretP1",
      "SpilledSecretP2",
      "NestedFldSimpleSecret",
      "OmmlFldSimpleSecret",
    ] {
      assert!(!docx_text.contains(secret), "leaked {secret}: {docx_text}");
    }

    // 2. ODF:
    //    - F11-9/S11-8: `<text:variable-set text:display="none">` (including invalid-ident name)
    //      and `<text:user-field-get text:display="none">`.
    //    - F11-10: Visible named `<text:span>` wrapping styling-only named `<text:span>` inside
    //      hidden paragraph remains visible.
    //    - F11-11: `<text:date>` inside hidden `<text:section text:display="none">` is hidden.
    let fodt = br#"<?xml version="1.0" encoding="UTF-8"?>
<office:document xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
  xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0"
  xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"
  xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0"
  office:version="1.3" office:mimetype="application/vnd.oasis.opendocument.text">
  <office:styles>
    <style:style style:name="HiddenPara" style:family="paragraph">
      <style:text-properties text:display="none"/>
    </style:style>
    <style:style style:name="ShowNamed" style:family="text">
      <style:text-properties text:display="true"/>
    </style:style>
    <style:style style:name="BoldNamed" style:family="text">
      <style:text-properties fo:font-weight="bold"/>
    </style:style>
  </office:styles>
  <office:body>
    <office:text>
      <text:p>VisibleOdfLead <text:variable-set text:name="My Secret Var" text:display="none">VarSetSecret11</text:variable-set><text:user-field-get text:name="u1" text:display="none">UserFieldSecret11</text:user-field-get></text:p>
      <text:p text:style-name="HiddenPara">HiddenLead11<text:span text:style-name="ShowNamed"><text:span text:style-name="BoldNamed">VisibleNestedSpan11</text:span></text:span></text:p>
      <text:section text:name="HideDateSec" text:display="none">
        <text:p><text:date>HiddenSectionDateSecret11</text:date></text:p>
      </text:section>
    </office:text>
  </office:body>
</office:document>"#;
    let fodt_prepared = prepare_office_with_visuals(fodt, "cycle11.fodt", None, None).unwrap();
    let fodt_text = snapshot_plain_text(&fodt_prepared);
    assert!(fodt_text.contains("VisibleOdfLead"), "{fodt_text}");
    assert!(fodt_text.contains("VisibleNestedSpan11"), "{fodt_text}");
    for secret in [
      "VarSetSecret11",
      "UserFieldSecret11",
      "HiddenLead11",
      "HiddenSectionDateSecret11",
    ] {
      assert!(!fodt_text.contains(secret), "leaked {secret}: {fodt_text}");
    }

    // 3. RTF:
    //    - S11-7: `\fldpriv` and leading-whitespace-padded `\fldinst` suppress `\fldrslt`.
    //    - F11-12: `{\*\annotation}`, `{\footnote}`, and `\chpgn` inside hidden `\shpgrp` do not leak.
    let ws_pad = " ".repeat(70_000);
    let rtf = format!(
      r"{{\rtf1\ansi KeepRtf11{{\field\fldpriv{{\*\fldinst PRIVDATA}}{{\fldrslt RtfFldPrivSecret11}}}}{{\field{{\*\fldinst {ws_pad}SET padded 1}}{{\fldrslt RtfPaddedSetSecret11}}}}{{\shpgrp{{\*\shpinst{{\sp{{\sn fHidden}}{{\sv 1}}}}}}{{\shp{{\*\shpinst{{\sp{{\sn shapeType}}{{\sv 202}}}}{{\shptxt HiddenNoteAnchor{{\footnote HiddenShapeFootnoteSecret11}}{{\*\annotation HiddenShapeCommentSecret11}}\chpgn}}}}}}}}}}"
    );
    let rtf_prepared = prepare_office_with_visuals(rtf.as_bytes(), "cycle11.rtf", None, None).unwrap();
    let rtf_text = snapshot_plain_text(&rtf_prepared);
    assert!(rtf_text.contains("KeepRtf11"), "{rtf_text}");
    for secret in [
      "RtfFldPrivSecret11",
      "RtfPaddedSetSecret11",
      "HiddenNoteAnchor",
      "HiddenShapeFootnoteSecret11",
      "HiddenShapeCommentSecret11",
    ] {
      assert!(!rtf_text.contains(secret), "leaked {secret}: {rtf_text}");
    }
  }
}
