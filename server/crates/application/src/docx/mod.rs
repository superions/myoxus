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

type ParagraphSegments = (Vec<YjsTextSegment>, Vec<(usize, String, String)>);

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
      .as_chunks::<2>()
      .0
      .iter()
      .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
      .collect();
    return std::borrow::Cow::Owned(String::from_utf16_lossy(&units));
  }
  if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
    let units: Vec<u16> = rest
      .as_chunks::<2>()
      .0
      .iter()
      .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
      .collect();
    return std::borrow::Cow::Owned(String::from_utf16_lossy(&units));
  }
  if bytes.len() >= 4 && bytes[0] == 0 && bytes[1] != 0 && bytes[2] == 0 {
    let units: Vec<u16> = bytes
      .as_chunks::<2>()
      .0
      .iter()
      .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
      .collect();
    return std::borrow::Cow::Owned(String::from_utf16_lossy(&units));
  }
  if bytes.len() >= 4 && bytes[0] != 0 && bytes[1] == 0 && bytes[3] == 0 {
    let units: Vec<u16> = bytes
      .as_chunks::<2>()
      .0
      .iter()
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
    InlineObject::Shape {
      float, story: Some(id), ..
    } if !float.hidden => {
      out.push(*id);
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
        | InlineObject::ControlEnd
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
  let cell = &row.cells[0];
  let is_native_callout = table.props.style.as_deref() == Some(CALLOUT_FRAME_STYLE)
    || matches!(
      cell.blocks.first().map(|b| &**b),
      Some(Block::Para(p)) if p.props.style.as_deref() == Some("MyoxusCallout")
    );
  let is_word_callout_box = !is_native_callout
    && cell
      .props
      .shading
      .is_some_and(|rgb| rgb != wordcraft_doc::Rgb(255, 255, 255))
    && table.props.borders.as_ref().is_some_and(|b| {
      b.left.is_some_and(|l| l.is_visible() && l.width >= 1.5) && b.right.is_none_or(|r| !r.is_visible())
    })
    && cell.blocks.iter().all(|b| matches!(&**b, Block::Para(_)));
  (is_native_callout || is_word_callout_box).then_some(cell)
}

fn is_dark_rgb(rgb: wordcraft_doc::Rgb) -> bool {
  let lin = |c: u8| {
    let v = f64::from(c) / 255.0;
    if v <= 0.03928 {
      v / 12.92
    } else {
      ((v + 0.055) / 1.055).powf(2.4)
    }
  };
  let lum = 0.2126 * lin(rgb.0) + 0.7152 * lin(rgb.1) + 0.0722 * lin(rgb.2);
  lum <= 0.179
}

fn is_monospace_font(font: &str) -> bool {
  let lower = font.trim().to_ascii_lowercase();
  matches!(
    lower.as_str(),
    "jetbrains mono"
      | "consolas"
      | "courier new"
      | "courier"
      | "menlo"
      | "monaco"
      | "fira code"
      | "fira mono"
      | "source code pro"
      | "dejavu sans mono"
      | "liberation mono"
      | "cascadia code"
      | "cascadia mono"
      | "sf mono"
      | "ubuntu mono"
      | "roboto mono"
      | "ibm plex mono"
      | "inconsolata"
      | "monospace"
  )
}

fn is_neutral_code_pill_shading(rgb: wordcraft_doc::Rgb) -> bool {
  matches!(
    rgb,
    wordcraft_doc::Rgb(228, 228, 231)
      | wordcraft_doc::Rgb(243, 244, 246)
      | wordcraft_doc::Rgb(244, 244, 245)
      | wordcraft_doc::Rgb(238, 238, 238)
      | wordcraft_doc::Rgb(240, 240, 240)
      | wordcraft_doc::Rgb(229, 231, 235)
      | wordcraft_doc::Rgb(245, 245, 245)
  )
}

fn map_imported_background_color(color: wordcraft_doc::Rgb) -> String {
  match color {
    wordcraft_doc::Rgb(255, 255, 0) | wordcraft_doc::Rgb(245, 255, 0) => "var(--myoxus-sem-text-marker-yellow)".into(),
    wordcraft_doc::Rgb(0, 255, 0) | wordcraft_doc::Rgb(99, 255, 0) => "var(--myoxus-sem-text-marker-green)".into(),
    wordcraft_doc::Rgb(255, 0, 255) | wordcraft_doc::Rgb(255, 79, 216) => "var(--myoxus-sem-text-marker-pink)".into(),
    wordcraft_doc::Rgb(0, 255, 255) | wordcraft_doc::Rgb(0, 223, 255) => "var(--myoxus-sem-text-marker-blue)".into(),
    wordcraft_doc::Rgb(255, 157, 0) => "var(--myoxus-sem-text-marker-orange)".into(),
    // Canonical Myoxus light-mode highlight tokens round-trip back to semantic CSS vars.
    wordcraft_doc::Rgb(254, 213, 213) => "var(--myoxus-text-highlight-red)".into(),
    wordcraft_doc::Rgb(254, 223, 187) => "var(--myoxus-text-highlight-orange)".into(),
    wordcraft_doc::Rgb(254, 243, 161) => "var(--myoxus-text-highlight-yellow)".into(),
    wordcraft_doc::Rgb(225, 250, 177) => "var(--myoxus-text-highlight-green)".into(),
    wordcraft_doc::Rgb(173, 248, 233) => "var(--myoxus-text-highlight-teal)".into(),
    wordcraft_doc::Rgb(204, 226, 254) => "var(--myoxus-text-highlight-blue)".into(),
    wordcraft_doc::Rgb(237, 221, 255) => "var(--myoxus-text-highlight-purple)".into(),
    wordcraft_doc::Rgb(234, 236, 239) => "var(--myoxus-text-highlight-grey)".into(),
    wordcraft_doc::Rgb(227, 226, 224) => "var(--myoxus-tag-gray)".into(),
    _ => format!("#{}", color.hex()),
  }
}

fn map_imported_table_cell_bg(color: wordcraft_doc::Rgb) -> Option<String> {
  if color == wordcraft_doc::Rgb(255, 255, 255) {
    return None;
  }
  Some(match color {
    wordcraft_doc::Rgb(254, 213, 213) => "--myoxus-text-highlight-red".into(),
    wordcraft_doc::Rgb(254, 223, 187) => "--myoxus-text-highlight-orange".into(),
    wordcraft_doc::Rgb(254, 243, 161) => "--myoxus-text-highlight-yellow".into(),
    wordcraft_doc::Rgb(225, 250, 177) => "--myoxus-text-highlight-green".into(),
    wordcraft_doc::Rgb(173, 248, 233) => "--myoxus-text-highlight-teal".into(),
    wordcraft_doc::Rgb(204, 226, 254) => "--myoxus-text-highlight-blue".into(),
    wordcraft_doc::Rgb(237, 221, 255) => "--myoxus-text-highlight-purple".into(),
    wordcraft_doc::Rgb(234, 236, 239) => "--myoxus-text-highlight-grey".into(),
    wordcraft_doc::Rgb(227, 226, 224) => "--myoxus-tag-gray".into(),
    _ => format!("#{}", color.hex()),
  })
}

fn map_imported_foreground_color(
  color: wordcraft_doc::props::TextColor,
  has_dark_bg: bool,
  is_link: bool,
) -> Option<String> {
  let wordcraft_doc::props::TextColor::Rgb(rgb) = color else {
    return None;
  };
  // Default black and Stuttgart light body ink stay theme-adaptive unless
  // paired with an explicit non-default paint.
  if matches!(rgb, wordcraft_doc::Rgb(0, 0, 0) | wordcraft_doc::Rgb(31, 35, 48)) {
    return None;
  }
  // White foreground is only legible on an explicit dark run/cell background.
  if rgb == wordcraft_doc::Rgb(255, 255, 255) {
    return has_dark_bg.then(|| "#ffffff".into());
  }
  // Standard link blue defers to Myoxus's mode-adaptive link token.
  if is_link
    && matches!(
      rgb,
      wordcraft_doc::Rgb(5, 99, 193)
        | wordcraft_doc::Rgb(0, 0, 255)
        | wordcraft_doc::Rgb(31, 58, 82)
        | wordcraft_doc::Rgb(33, 89, 211)
    )
  {
    return None;
  }
  Some(match rgb {
    wordcraft_doc::Rgb(198, 34, 34) => "var(--myoxus-text-highlight-foreground-red)".into(),
    wordcraft_doc::Rgb(211, 79, 11) => "var(--myoxus-text-highlight-foreground-orange)".into(),
    wordcraft_doc::Rgb(182, 124, 4) => "var(--myoxus-text-highlight-foreground-yellow)".into(),
    wordcraft_doc::Rgb(20, 147, 67) => "var(--myoxus-text-highlight-foreground-green)".into(),
    wordcraft_doc::Rgb(7, 130, 160) => "var(--myoxus-text-highlight-foreground-teal)".into(),
    wordcraft_doc::Rgb(33, 89, 211) => "var(--myoxus-text-highlight-foreground-blue)".into(),
    wordcraft_doc::Rgb(132, 46, 211) => "var(--myoxus-text-highlight-foreground-purple)".into(),
    wordcraft_doc::Rgb(122, 122, 122) => "var(--myoxus-text-highlight-foreground-grey)".into(),
    _ => format!("#{}", rgb.hex()),
  })
}

fn callout_color_name_from_rgb(rgb: wordcraft_doc::Rgb) -> &'static str {
  match rgb {
    wordcraft_doc::Rgb(254, 213, 213) | wordcraft_doc::Rgb(198, 34, 34) | wordcraft_doc::Rgb(244, 204, 204) => "red",
    wordcraft_doc::Rgb(254, 223, 187) | wordcraft_doc::Rgb(211, 79, 11) | wordcraft_doc::Rgb(252, 228, 214) => "orange",
    wordcraft_doc::Rgb(254, 243, 161) | wordcraft_doc::Rgb(182, 124, 4) | wordcraft_doc::Rgb(255, 242, 204) => "yellow",
    wordcraft_doc::Rgb(225, 250, 177) | wordcraft_doc::Rgb(20, 147, 67) | wordcraft_doc::Rgb(226, 239, 218) => "green",
    wordcraft_doc::Rgb(173, 248, 233) | wordcraft_doc::Rgb(7, 130, 160) | wordcraft_doc::Rgb(208, 224, 227) => "teal",
    wordcraft_doc::Rgb(204, 226, 254) | wordcraft_doc::Rgb(33, 89, 211) | wordcraft_doc::Rgb(217, 225, 242) => "blue",
    wordcraft_doc::Rgb(237, 221, 255) | wordcraft_doc::Rgb(132, 46, 211) | wordcraft_doc::Rgb(234, 209, 220) => {
      "purple"
    }
    wordcraft_doc::Rgb(227, 226, 224)
    | wordcraft_doc::Rgb(234, 236, 239)
    | wordcraft_doc::Rgb(243, 243, 245)
    | wordcraft_doc::Rgb(122, 122, 122) => "grey",
    _ => {
      let (r, g, b) = (f32::from(rgb.0), f32::from(rgb.1), f32::from(rgb.2));
      let max = r.max(g).max(b);
      let min = r.min(g).min(b);
      if max - min < 18.0 {
        return "grey";
      }
      let hue = if (max - r).abs() < f32::EPSILON {
        60.0 * (((g - b) / (max - min)).rem_euclid(6.0))
      } else if (max - g).abs() < f32::EPSILON {
        60.0 * (((b - r) / (max - min)) + 2.0)
      } else {
        60.0 * (((r - g) / (max - min)) + 4.0)
      };
      match hue {
        h if !(20.0..340.0).contains(&h) => "red",
        h if h < 45.0 => "orange",
        h if h < 75.0 => "yellow",
        h if h < 155.0 => "green",
        h if h < 195.0 => "teal",
        h if h < 255.0 => "blue",
        _ => "purple",
      }
    }
  }
}

fn canonical_callout_kind_from_header(line: &str) -> Option<&'static str> {
  let trimmed = line
    .trim()
    .trim_start_matches(|c: char| !c.is_ascii_alphanumeric())
    .trim();
  match trimmed.to_ascii_lowercase().as_str() {
    "warning" | "caution" | "attention" => Some("warning"),
    "danger" | "error" | "failure" | "fail" | "missing" | "bug" => Some("danger"),
    "tip" | "hint" | "important" => Some("tip"),
    "success" | "check" | "done" => Some("success"),
    "question" | "help" | "faq" => Some("question"),
    "info" | "todo" | "abstract" | "summary" | "tldr" => Some("info"),
    "example" => Some("example"),
    "quote" | "cite" => Some("quote"),
    "note" => Some("note"),
    _ => None,
  }
}

fn strip_synthetic_callout_icon<'s>(text: &'s str, synthetic_icon: Option<&str>) -> &'s str {
  let trimmed = text.trim();
  if let Some(icon) = synthetic_icon.filter(|i| !i.is_empty())
    && let Some(rest) = trimmed.strip_prefix(icon)
  {
    return rest.trim_start();
  }
  trimmed
}

/// Extract canonical Callout kind (or external Word box title) from a callout lead paragraph.
/// When `synthetic_icon` is present (from a Myoxus-exported `Callout icon: <label>` image),
/// strip that decorative prefix once so repeated Export -> Import cycles stay idempotent.
fn extract_callout_header(
  segments: &mut Vec<YjsTextSegment>,
  has_children: bool,
  synthetic_icon: Option<&str>,
) -> (&'static str, String) {
  let mut nl_pos: Option<(usize, usize)> = None;
  for (idx, seg) in segments.iter().enumerate() {
    if let Some(pos) = seg.text.find('\n') {
      nl_pos = Some((idx, pos));
      break;
    }
  }
  if let Some((seg_idx, byte_pos)) = nl_pos {
    let mut header_text = String::new();
    let mut all_header_bold_or_icon = true;
    for (idx, seg) in segments.iter().enumerate().take(seg_idx + 1) {
      let slice = if idx == seg_idx {
        &seg.text[..byte_pos]
      } else {
        &seg.text
      };
      header_text.push_str(slice);
      if slice.chars().any(|c| c.is_ascii_alphanumeric()) && !seg.bold {
        all_header_bold_or_icon = false;
      }
    }
    let clean_header = strip_synthetic_callout_icon(&header_text, synthetic_icon);
    if all_header_bold_or_icon && let Some(kind) = canonical_callout_kind_from_header(clean_header) {
      let rest = segments[seg_idx].text[byte_pos + 1..].to_string();
      segments.drain(0..seg_idx);
      if rest.is_empty() {
        segments.remove(0);
      } else {
        segments[0].text = rest;
      }
      return (kind, String::new());
    }
    return ("note", String::new());
  }
  // External Word 1x1 callout box or Myoxus-exported callout header: short bold title paragraph.
  if (has_children || synthetic_icon.is_some()) && !segments.is_empty() {
    let plain: String = segments.iter().map(|s| s.text.as_str()).collect();
    let clean_title = strip_synthetic_callout_icon(&plain, synthetic_icon);
    let all_bold = segments.iter().enumerate().all(|(idx, s)| {
      let text = if idx == 0 {
        strip_synthetic_callout_icon(&s.text, synthetic_icon)
      } else {
        s.text.as_str()
      };
      !text.chars().any(char::is_alphanumeric) || s.bold
    });
    if all_bold && !clean_title.is_empty() && clean_title.chars().count() <= 120 {
      if let Some(kind) = canonical_callout_kind_from_header(clean_title) {
        segments.clear();
        return (kind, String::new());
      }
      let title = clean_title.to_string();
      segments.clear();
      return ("note", title);
    }
  }
  ("note", String::new())
}

fn infer_callout_presentation(para: &Paragraph) -> (Option<&'static str>, Option<&'static str>) {
  let fill = para
    .props
    .shading
    .filter(|rgb| *rgb != wordcraft_doc::Rgb(255, 255, 255));
  let borders = para.props.borders.as_ref();
  let left = borders.and_then(|b| b.left).filter(|l| l.is_visible());
  let all_four = borders.is_some_and(|b| {
    b.left.is_some_and(|l| l.is_visible())
      && b.top.is_some_and(|t| t.is_visible())
      && b.right.is_some_and(|r| r.is_visible())
      && b.bottom.is_some_and(|bt| bt.is_visible())
  });
  let border_color = left.and_then(|l| l.color);
  if all_four && fill.is_none() {
    let color = border_color.map(callout_color_name_from_rgb);
    return (color, Some("outline"));
  }
  if let Some(fill_rgb) = fill {
    let is_neutral_secondary = fill_rgb == wordcraft_doc::Rgb(243, 243, 245);
    if is_neutral_secondary && let Some(accent_rgb) = border_color {
      return (Some(callout_color_name_from_rgb(accent_rgb)), Some("accent"));
    }
    return (Some(callout_color_name_from_rgb(fill_rgb)), Some("soft"));
  }
  if let Some(accent_rgb) = border_color {
    return (Some(callout_color_name_from_rgb(accent_rgb)), Some("accent"));
  }
  (None, None)
}

fn align_to_str(align: wordcraft_doc::props::Align) -> Option<&'static str> {
  match align {
    wordcraft_doc::props::Align::Center => Some("center"),
    wordcraft_doc::props::Align::Right => Some("right"),
    wordcraft_doc::props::Align::Justify | wordcraft_doc::props::Align::Distribute => Some("justify"),
    wordcraft_doc::props::Align::Left => None,
  }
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
  clean_word_break_controls(&para.text_without(&dropped)).into_owned()
}

/// Remove Word layout break control characters (`COLUMN_BREAK` U+000E, `PAGE_BREAK` U+000C)
/// so they never surface as stray tofu/control glyphs in native text. If a break sits
/// strictly between visible non-whitespace text within the same run, normalize it to `\n`.
fn clean_word_break_controls(text: &str) -> std::borrow::Cow<'_, str> {
  let is_break = |ch: char| ch == wordcraft_doc::para::COLUMN_BREAK || ch == wordcraft_doc::para::PAGE_BREAK;
  if !text.chars().any(is_break) {
    return std::borrow::Cow::Borrowed(text);
  }
  let trimmed = text.trim_matches(is_break);
  let mut out = String::with_capacity(trimmed.len());
  let mut pending_break = false;
  for ch in trimmed.chars() {
    if is_break(ch) {
      pending_break = !out.is_empty();
    } else {
      if pending_break {
        if !out.ends_with('\n') && !ch.is_whitespace() {
          out.push('\n');
        }
        pending_break = false;
      }
      out.push(ch);
    }
  }
  std::borrow::Cow::Owned(out)
}

impl<'a> Mapper<'a> {
  fn body_default_pt(&self) -> f32 {
    let size = self
      .source
      .styles
      .resolve_char(Some("Normal"), &wordcraft_doc::props::CharProps::default())
      .size;
    if size.is_finite() && size > 0.0 { size } else { 11.0 }
  }

  fn segment(
    text: &str,
    props: &wordcraft_doc::resolve::ResolvedChar,
    is_code_block: bool,
    suppress_font_size: bool,
    body_default_pt: f32,
    container_has_dark_bg: bool,
  ) -> YjsTextSegment {
    let display_text = if props.caps && !is_code_block {
      std::borrow::Cow::Owned(text.to_uppercase())
    } else {
      std::borrow::Cow::Borrowed(text)
    };
    let mut segment = YjsTextSegment::plain(display_text.as_ref());
    segment.bold = props.bold;
    segment.italic = props.italic;
    segment.underline = props.underline != Default::default();
    segment.strike = props.strike;
    match props.vert_align {
      wordcraft_doc::props::VertAlign::Superscript => segment.superscript = true,
      wordcraft_doc::props::VertAlign::Subscript => segment.subscript = true,
      _ => {}
    }
    let inline_code = !is_code_block && is_monospace_font(&props.font);
    if inline_code {
      segment.code = true;
    }
    if !suppress_font_size
      && !is_code_block
      && !inline_code
      && props.size.is_finite()
      && (props.size - body_default_pt).abs() > 0.5
    {
      segment.font_size = Some((f64::from(props.size) * 96.0 / 72.0).round().clamp(8.0, 96.0) as u16);
    }
    let bg_rgb = props.highlight.or_else(|| {
      props
        .shading
        .filter(|rgb| !inline_code || !is_neutral_code_pill_shading(*rgb))
    });
    segment.background = bg_rgb.map(map_imported_background_color);
    segment.link = props
      .link
      .as_deref()
      .filter(|target| {
        target.starts_with('#')
          || url::Url::parse(target).is_ok_and(|url| matches!(url.scheme(), "https" | "http" | "mailto"))
      })
      .map(str::to_string);
    let has_dark_bg = container_has_dark_bg || bg_rgb.is_some_and(is_dark_rgb);
    if !inline_code {
      segment.color = map_imported_foreground_color(props.color, has_dark_bg, segment.link.is_some());
    }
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
    let multi_col_sections = self
      .source
      .sections()
      .into_iter()
      .filter(|(_, section)| section.columns.count > 1)
      .count();
    for _ in 0..multi_col_sections {
      self.warn("multi_column_normalized");
    }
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
      if placement == yjs::footnote::FootnotePlacement::Endnote
        && part.kind != wordcraft_doc::PartKind::Comment
        && options.num_fmt == NumFormat::LowerRoman
      {
        self
          .builder
          .set_footnote_number_style(&id, yjs::footnote::EndnoteNumberStyle::LowerRoman);
      }
      let supported_num_fmt = options.num_fmt == NumFormat::Decimal
        || (placement == yjs::footnote::FootnotePlacement::Endnote && options.num_fmt == NumFormat::LowerRoman);
      if part.kind != wordcraft_doc::PartKind::Comment
        && (!supported_num_fmt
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
          let synthetic_icon = paragraph
            .objects_with_offsets()
            .next()
            .and_then(|(offset, obj)| match obj {
              InlineObject::Image { alt, float, .. }
                if offset == 0 && !float.hidden && alt.starts_with("Callout icon: ") =>
              {
                Some(alt.trim_start_matches("Callout icon: "))
              }
              _ => None,
            });
          let (mut segments, images) = self.segments(paragraph)?;
          let mut end = index + 1;
          while end < blocks.len() && block_indent(&blocks[end]) > indent {
            end += 1;
          }
          let has_children = end > index + 1;
          let (callout_kind, callout_title) = extract_callout_header(&mut segments, has_children, synthetic_icon);
          let parent = self
            .builder
            .parent_at_list_depth(self.relative_depth(indent))
            .map(str::to_owned);
          let id = self
            .builder
            .push_callout_under(callout_kind, &callout_title, false, true, parent.as_deref());
          let (callout_bg, callout_appearance) = infer_callout_presentation(paragraph);
          self
            .builder
            .set_callout_presentation(&id, callout_bg, callout_appearance);
          self.record_bookmarks(block, &id);
          if !segments.is_empty() {
            self.builder.set_container_body(&id, &segments);
          }
          self.usable +=
            usize::from(!callout_title.is_empty() || segments.iter().any(|segment| !segment.text.trim().is_empty()));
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
          let mut rows: Vec<Vec<Vec<YjsTextSegment>>> = Vec::new();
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
          let mut malformed_merge = false;
          let mut grid_offsets = false;
          let max_table_cells = self.max_blocks.saturating_mul(2).clamp(10_000, 100_000);
          let mut max_cols = 0usize;
          let mut cell_backgrounds: Vec<(usize, usize, String)> = Vec::new();
          let mut col_align_votes: Vec<[usize; 3]> = Vec::new();
          // Track active vertical merge anchors by grid column: `(anchor_row, anchor_col, anchor_colspan)`.
          let mut active_vmerge: Vec<Option<(usize, usize, usize)>> = Vec::new();
          let mut span_anchors: BTreeMap<(usize, usize), (usize, usize)> = BTreeMap::new();
          for row in &table.rows {
            if row.props.del.is_some() {
              continue;
            }
            let row_idx = rows.len();
            let first = row.first_grid().min(MAX_IMPORT_TABLE_COLS);
            let mut cells = vec![Vec::new(); first];
            grid_offsets |= row.first_grid() > 0 || row.grid_after() > 0;
            for slot in active_vmerge.iter_mut().take(first) {
              *slot = None;
            }
            for cell in &row.cells {
              if cells.len() >= MAX_IMPORT_TABLE_COLS {
                grid_offsets = true;
                break;
              }
              let col_idx = cells.len();
              let raw_span = cell.span().max(1);
              let cs = raw_span.min(MAX_IMPORT_TABLE_COLS.saturating_sub(col_idx)).max(1);
              if raw_span > cs {
                malformed_merge = true;
              }
              if active_vmerge.len() < col_idx + cs {
                active_vmerge.resize(col_idx + cs, None);
              }
              let cell_dark = cell.props.shading.is_some_and(is_dark_rgb);
              let mut text = Vec::new();
              for block in &cell.blocks {
                if let Block::Para(p) = &**block {
                  if cs == 1 {
                    if col_idx >= col_align_votes.len() {
                      col_align_votes.resize(col_idx + 1, [0; 3]);
                    }
                    match self.source.styles.resolve_para(&p.props).align {
                      wordcraft_doc::props::Align::Center => col_align_votes[col_idx][1] += 1,
                      wordcraft_doc::props::Align::Right => col_align_votes[col_idx][2] += 1,
                      _ => col_align_votes[col_idx][0] += 1,
                    }
                  }
                  if !text.is_empty() {
                    text.push(YjsTextSegment::plain("\n"));
                  }
                  let (paragraph, images) = self.segments_in_context(p, false, cell_dark)?;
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

              match cell.props.vmerge {
                wordcraft_doc::props::VMerge::Continue => {
                  let matching_anchor = active_vmerge[col_idx].filter(|&(ar, ac, acs)| {
                    ac == col_idx
                      && acs == cs
                      && !(header_rows > 0 && ar < header_rows && row_idx >= header_rows)
                      && (col_idx..col_idx + cs).all(|c| active_vmerge[c] == Some((ar, ac, acs)))
                  });
                  if let Some((ar, ac, _)) = matching_anchor {
                    if let Some(entry) = span_anchors.get_mut(&(ar, ac)) {
                      entry.1 += 1;
                    }
                    if text
                      .iter()
                      .any(|s| !s.text.trim().is_empty() || s.latex.is_some() || s.footnote.is_some())
                      && let Some(anchor_cell) = rows.get_mut(ar).and_then(|r| r.get_mut(ac))
                    {
                      if !anchor_cell.is_empty() {
                        anchor_cell.push(YjsTextSegment::plain("\n"));
                      }
                      anchor_cell.extend(text);
                    }
                    cells.extend(std::iter::repeat_n(Vec::new(), cs));
                  } else {
                    malformed_merge = true;
                    for slot in &mut active_vmerge[col_idx..col_idx + cs] {
                      *slot = None;
                    }
                    if let Some(bg_rgb) = cell.props.shading
                      && let Some(mapped) = map_imported_table_cell_bg(bg_rgb)
                    {
                      cell_backgrounds.push((row_idx, col_idx, mapped));
                    }
                    if cs > 1 {
                      span_anchors.insert((row_idx, col_idx), (cs, 1));
                    }
                    cells.push(text);
                    cells.extend(std::iter::repeat_n(Vec::new(), cs.saturating_sub(1)));
                  }
                }
                wordcraft_doc::props::VMerge::Restart => {
                  if let Some(bg_rgb) = cell.props.shading
                    && let Some(mapped) = map_imported_table_cell_bg(bg_rgb)
                  {
                    cell_backgrounds.push((row_idx, col_idx, mapped));
                  }
                  span_anchors.insert((row_idx, col_idx), (cs, 1));
                  for slot in &mut active_vmerge[col_idx..col_idx + cs] {
                    *slot = Some((row_idx, col_idx, cs));
                  }
                  cells.push(text);
                  cells.extend(std::iter::repeat_n(Vec::new(), cs.saturating_sub(1)));
                }
                wordcraft_doc::props::VMerge::None => {
                  for slot in &mut active_vmerge[col_idx..col_idx + cs] {
                    *slot = None;
                  }
                  if let Some(bg_rgb) = cell.props.shading
                    && let Some(mapped) = map_imported_table_cell_bg(bg_rgb)
                  {
                    cell_backgrounds.push((row_idx, col_idx, mapped));
                  }
                  if cs > 1 {
                    span_anchors.insert((row_idx, col_idx), (cs, 1));
                  }
                  cells.push(text);
                  cells.extend(std::iter::repeat_n(Vec::new(), cs.saturating_sub(1)));
                }
              }
            }
            for slot in active_vmerge.iter_mut().skip(cells.len()) {
              *slot = None;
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
          let cell_spans: Vec<yjs::TableCellSpan> = span_anchors
            .into_iter()
            .filter_map(|((row, column), (colspan, rowspan))| {
              (colspan > 1 || rowspan > 1).then_some(yjs::TableCellSpan {
                row,
                column,
                colspan,
                rowspan,
              })
            })
            .collect();
          if malformed_merge {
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
            let alignments: Vec<Option<String>> = col_align_votes
              .into_iter()
              .map(|[left, center, right]| {
                if center > left && center >= right {
                  Some("center".to_string())
                } else if right > left && right > center {
                  Some("right".to_string())
                } else {
                  None
                }
              })
              .collect();
            let level = self.relative_depth(block_indent(block));
            let table_id = if level == 0 {
              self
                .builder
                .push_table_under(&rows, &alignments, None, Some(header_rows))
            } else {
              let parent = self.builder.parent_at_list_depth(level).map(str::to_owned);
              self
                .builder
                .push_table_under(&rows, &alignments, parent.as_deref(), Some(header_rows))
            };
            if let Some(table_id) = table_id {
              self.builder.set_table_cell_backgrounds(&table_id, &cell_backgrounds);
              self.builder.set_table_cell_spans(&table_id, &cell_spans);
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
        &resolved,
        outline_level,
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
              &resolved,
              outline_level,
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
            &resolved,
            outline_level,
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
          &resolved,
          outline_level,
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
    resolved: &wordcraft_doc::resolve::ResolvedPara,
    outline: Option<u8>,
    checked: Option<bool>,
    indent: f32,
  ) {
    let numbering = resolved.numbering;
    let style = resolved.style.as_str();
    let align = resolved.align;
    let apply_align = |builder: &mut YjsDocumentBuilder| {
      if let Some(align_str) = align_to_str(align)
        && let Some(id) = builder.last_created_block_id()
      {
        builder.set_block_text_align(&id, align_str);
      }
    };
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
          apply_align(&mut self.builder);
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
        apply_align(&mut self.builder);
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
      apply_align(&mut self.builder);
    } else if let Some(level) = outline.filter(|level| *level < 6) {
      self.builder.push_heading(level + 1, segments);
      apply_align(&mut self.builder);
    } else if matches!(style, "Quote" | "IntenseQuote") {
      self.builder.push_quote(segments);
      apply_align(&mut self.builder);
    } else {
      if outline.is_some_and(|level| level >= 6) {
        self.warn("heading_level_normalized");
      }
      self.builder.push_paragraph(segments);
      apply_align(&mut self.builder);
    }
  }

  fn segments(&mut self, para: &Paragraph) -> Result<ParagraphSegments, ImportError> {
    self.segments_in_context(para, false, false)
  }

  fn segments_with_task(&mut self, para: &Paragraph, task: bool) -> Result<ParagraphSegments, ImportError> {
    self.segments_in_context(para, task, false)
  }

  fn segments_in_context(
    &mut self,
    para: &Paragraph,
    task: bool,
    container_has_dark_bg: bool,
  ) -> Result<ParagraphSegments, ImportError> {
    let mut result = Vec::new();
    let mut pictures = Vec::new();
    let mut checkbox_depth = 0usize;
    let mut strip_note_ref_separator = false;
    let mut field_hidden_stack: Vec<bool> = Vec::new();
    let mut objects = para.objects_with_offsets().peekable();
    let is_code_block = para.props.style.as_deref() == Some("MyoxusCode");
    let resolved_para = self.source.styles.resolve_para(&para.props);
    let suppress_font_size = is_code_block
      || resolved_para.outline_level.is_some()
      || para.props.style.as_deref().is_some_and(|s| {
        s.eq_ignore_ascii_case("Title") || s.eq_ignore_ascii_case("Subtitle") || s.eq_ignore_ascii_case("Caption")
      });
    let body_default_pt = self.body_default_pt();
    let para_dark_bg = container_has_dark_bg || para.props.shading.is_some_and(is_dark_rgb);
    #[allow(clippy::too_many_arguments)]
    fn push_text_slice(
      slice: &str,
      resolved: &wordcraft_doc::resolve::ResolvedChar,
      is_code_block: bool,
      suppress_font_size: bool,
      body_default_pt: f32,
      para_dark_bg: bool,
      strip_note_ref_separator: &mut bool,
      out: &mut Vec<YjsTextSegment>,
    ) {
      let cleaned = clean_word_break_controls(slice);
      let mut text = cleaned.as_ref();
      if *strip_note_ref_separator {
        *strip_note_ref_separator = false;
        if let Some(rest) = text.strip_prefix(' ').or_else(|| text.strip_prefix('\t')) {
          text = rest;
        }
      }
      if !text.is_empty() {
        out.push(Mapper::segment(
          text,
          resolved,
          is_code_block,
          suppress_font_size,
          body_default_pt,
          para_dark_bg,
        ));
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
            is_code_block,
            suppress_font_size,
            body_default_pt,
            para_dark_bg,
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
            result.push(Self::segment(
              alt.trim_start_matches("Callout icon: "),
              &resolved,
              false,
              true,
              body_default_pt,
              para_dark_bg,
            ));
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
        push_text_slice(
          &text[start..],
          &resolved,
          is_code_block,
          suppress_font_size,
          body_default_pt,
          para_dark_bg,
          &mut strip_note_ref_separator,
          &mut result,
        );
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
      let is_native_callout = table.props.style.as_deref() == Some(CALLOUT_FRAME_STYLE)
        || matches!(
          content.first().map(|b| &**b),
          Some(Block::Para(p)) if p.props.style.as_deref() == Some("MyoxusCallout")
        );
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
      // Preserve callout frame fill & border metadata on the lead MyoxusCallout
      // paragraph so round-trip and Word shaded callout boxes keep their visual role.
      if let Some(first) = content.first_mut()
        && let Block::Para(header) = std::sync::Arc::make_mut(first)
      {
        if !is_native_callout {
          header.props.style = Some("MyoxusCallout".into());
        }
        if header.props.shading.is_none() {
          header.props.shading = cell.props.shading;
        }
        if header.props.borders.is_none() {
          header.props.borders = table.props.borders;
        }
      }
      // For Word 1x1 callout boxes, subsequent paragraphs inside the box are
      // children of the callout rather than sibling root paragraphs.
      if !is_native_callout {
        for child in content.iter_mut().skip(1) {
          if let Block::Para(p) = std::sync::Arc::make_mut(child)
            && p.props.indent_left.unwrap_or(0.0) == 0.0
          {
            p.props.indent_left = Some(CONTENT_INDENT);
          }
        }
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
mod tests;
