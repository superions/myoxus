//! MIME detection + policy enforcement for uploads and git-sync.
//!
//! Detection strategy (in order of confidence):
//! 1. Magic bytes via `infer` (primary — content-based)
//! 2. Extension fallback via `mime_guess` (secondary — name-based)
//! 3. Declared MIME from client (lowest confidence)
//! 4. Unknown falls back to `application/octet-stream`
//!
//! Policy enforcement: Blocklist > Allowlist. Modes: strict (deny) or warn (allow+log).

use std::fmt;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// Result of MIME type detection for a file.
#[derive(Debug, Clone)]
pub struct MimeDetectionResult {
  /// The MIME type declared by the client/caller (may be empty).
  pub declared_mime: String,
  /// The MIME type detected by content analysis.
  pub detected_mime: String,
  /// The effective MIME type used for policy evaluation (best available).
  pub effective_mime: String,
  /// Confidence level of the detection.
  pub confidence: MimeConfidence,
}

/// How confident we are in the detected MIME type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MimeConfidence {
  /// Detected via magic bytes (highest confidence).
  MagicBytes,
  /// Inferred from file extension.
  Extension,
  /// Fell back to the client-declared MIME type.
  Declared,
  /// Could not determine — defaulted to application/octet-stream.
  Unknown,
}

impl fmt::Display for MimeConfidence {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    match self {
      Self::MagicBytes => f.write_str("magic_bytes"),
      Self::Extension => f.write_str("extension"),
      Self::Declared => f.write_str("declared"),
      Self::Unknown => f.write_str("unknown"),
    }
  }
}

/// Policy decision after evaluating a MIME type against allow/block lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MimePolicyDecision {
  /// The MIME type is allowed.
  Allow,
  /// The MIME type is denied (strict mode). Contains the reason.
  Deny { reason: String },
  /// The MIME type is questionable but allowed with a warning (warn mode). Contains the reason.
  Warn { reason: String },
}

/// Configuration for MIME policy enforcement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MimePolicyConfig {
  /// Allowed MIME types. Supports wildcards like "image/*".
  pub allowlist: Vec<String>,
  /// Blocked MIME types. Takes priority over allowlist.
  pub blocklist: Vec<String>,
  /// Enforcement mode.
  pub mode: MimeValidationMode,
}

/// MIME validation enforcement mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MimeValidationMode {
  /// Deny files that fail policy checks.
  Strict,
  /// Allow files that fail policy checks but emit a warning log.
  Warn,
}

impl MimeValidationMode {
  /// Parse from string. Returns `None` for invalid values.
  pub fn parse_mode(s: &str) -> Option<Self> {
    match s {
      "strict" => Some(Self::Strict),
      "warn" => Some(Self::Warn),
      _ => None,
    }
  }
}

impl fmt::Display for MimeValidationMode {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    match self {
      Self::Strict => f.write_str("strict"),
      Self::Warn => f.write_str("warn"),
    }
  }
}

const FALLBACK_MIME: &str = "application/octet-stream";

/// Maximum number of central-directory entries inspected during ZIP container
/// MIME refinement before failing closed to `application/zip`.
const MAX_ZIP_REFINE_ENTRIES: u64 = 20_000;

/// Maximum OLE CFB file size read during path-based MIME refinement so
/// multi-GB files are never buffered into RAM.
const MAX_OLE_CFB_PATH_INSPECT_BYTES: u64 = 16 * 1024 * 1024;

/// Returns `true` when `mime` names a macro-enabled OOXML Office format (`*.macroEnabled.12`).
#[must_use]
pub fn is_macro_enabled_office_mime(mime: &str) -> bool {
  matches!(
    mime.trim().to_ascii_lowercase().as_str(),
    "application/vnd.ms-word.document.macroenabled.12"
      | "application/vnd.ms-word.template.macroenabled.12"
      | "application/vnd.ms-excel.sheet.macroenabled.12"
      | "application/vnd.ms-excel.template.macroenabled.12"
      | "application/vnd.ms-powerpoint.presentation.macroenabled.12"
      | "application/vnd.ms-powerpoint.template.macroenabled.12"
  )
}

/// Inspect an opened ZIP archive's central directory (and small `mimetype` /
/// `[Content_Types].xml` / `word/_rels/*.rels` entries) to classify OOXML,
/// template, macro-enabled OOXML, and ODF containers strictly by content structure.
///
/// Fails closed to `"application/zip"` when `[Content_Types].xml` is duplicated
/// (case-insensitively), exceeds the bounded read limit, or cannot be parsed.
fn refine_zip_archive_mime<R: Read + Seek>(archive: &mut zip::ZipArchive<R>) -> String {
  use crate::docx::shared::{
    MAX_CONTENT_TYPES_INSPECT_BYTES, MAX_RELS_INSPECT_BYTES, WordContentTypesKind, inspect_content_types_xml,
    inspect_rels_xml, read_zip_entry_strict,
  };

  if (archive.len() as u64) > MAX_ZIP_REFINE_ENTRIES {
    return "application/zip".to_string();
  }
  let mut content_types_entries: Vec<String> = Vec::new();
  let mut doc_rels_entries: Vec<String> = Vec::new();
  let mut other_word_rels_entries: Vec<String> = Vec::new();
  let mut has_word_doc = false;
  let mut has_ppt_pres = false;
  let mut has_xl_workbook = false;
  let mut has_vba_macro = false;
  let mut has_odf_mimetype = false;
  for name in archive.file_names().take(MAX_ZIP_REFINE_ENTRIES as usize).flatten() {
    let lower = name.as_ref().replace('\\', "/").to_ascii_lowercase();
    let trimmed = lower.trim_start_matches('/');
    if trimmed == "[content_types].xml" {
      content_types_entries.push(name.into_owned());
    } else if trimmed == "word/document.xml" {
      has_word_doc = true;
    } else if trimmed == "word/_rels/document.xml.rels" {
      doc_rels_entries.push(name.into_owned());
    } else if trimmed.starts_with("word/_rels/") && trimmed.ends_with(".rels") {
      if other_word_rels_entries.len() < 32 {
        other_word_rels_entries.push(name.into_owned());
      }
    } else if trimmed == "ppt/presentation.xml" {
      has_ppt_pres = true;
    } else if trimmed == "xl/workbook.xml" {
      has_xl_workbook = true;
    } else if trimmed == "mimetype" {
      has_odf_mimetype = true;
    } else if trimmed.ends_with("/vbaproject.bin") || trimmed == "vbaproject.bin" {
      has_vba_macro = true;
    }
  }
  if content_types_entries.len() > 1 || doc_rels_entries.len() > 1 {
    // Fail closed on duplicate case-variant `[Content_Types].xml` or `word/_rels/document.xml.rels`.
    return "application/zip".to_string();
  }
  if let Some(ct_name) = content_types_entries.first() {
    let Some(ct_buf) = read_zip_entry_strict(archive, ct_name, MAX_CONTENT_TYPES_INSPECT_BYTES) else {
      return "application/zip".to_string();
    };
    let Some((word_ct_kind, ct_has_vba)) = inspect_content_types_xml(&ct_buf) else {
      return "application/zip".to_string();
    };
    let mut rels_has_vba = false;
    for rels_name in doc_rels_entries.iter().chain(other_word_rels_entries.iter()) {
      let Some(rels_buf) = read_zip_entry_strict(archive, rels_name, MAX_RELS_INSPECT_BYTES) else {
        return "application/zip".to_string();
      };
      let Some((vba, _)) = inspect_rels_xml(&rels_buf) else {
        return "application/zip".to_string();
      };
      rels_has_vba |= vba;
    }
    let has_macro = has_vba_macro || ct_has_vba || rels_has_vba;

    match word_ct_kind {
      WordContentTypesKind::MacroTemplate => {
        return "application/vnd.ms-word.template.macroEnabled.12".to_string();
      }
      WordContentTypesKind::MacroDocument => {
        return "application/vnd.ms-word.document.macroEnabled.12".to_string();
      }
      WordContentTypesKind::Template => {
        return if has_macro {
          "application/vnd.ms-word.template.macroEnabled.12"
        } else {
          "application/vnd.openxmlformats-officedocument.wordprocessingml.template"
        }
        .to_string();
      }
      WordContentTypesKind::Document => {
        return if has_macro {
          "application/vnd.ms-word.document.macroEnabled.12"
        } else {
          "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
        }
        .to_string();
      }
      WordContentTypesKind::None => {}
    }
    if has_word_doc {
      return if has_macro {
        "application/vnd.ms-word.document.macroEnabled.12"
      } else {
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
      }
      .to_string();
    }
    if has_ppt_pres {
      return if has_macro {
        "application/vnd.ms-powerpoint.presentation.macroEnabled.12"
      } else {
        "application/vnd.openxmlformats-officedocument.presentationml.presentation"
      }
      .to_string();
    }
    if has_xl_workbook {
      return if has_macro {
        "application/vnd.ms-excel.sheet.macroEnabled.12"
      } else {
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
      }
      .to_string();
    }
  }
  if has_odf_mimetype
    && let Ok(mut entry) = archive.by_name("mimetype")
    && entry.size() <= 256
    && entry.compressed_size() <= 1024
  {
    let mut buf = Vec::with_capacity(entry.size() as usize);
    if Read::read_to_end(&mut Read::take(&mut entry, 256), &mut buf).is_ok()
      && let Ok(text) = std::str::from_utf8(&buf)
    {
      match text.trim() {
        "application/vnd.oasis.opendocument.text" => {
          return "application/vnd.oasis.opendocument.text".to_string();
        }
        "application/vnd.oasis.opendocument.spreadsheet" => {
          return "application/vnd.oasis.opendocument.spreadsheet".to_string();
        }
        "application/vnd.oasis.opendocument.presentation" => {
          return "application/vnd.oasis.opendocument.presentation".to_string();
        }
        _ => {}
      }
    }
  }
  "application/zip".to_string()
}

/// Read up to `cap` bytes from `reader`, looping across short reads until
/// either `cap` bytes have been read or EOF is reached.
fn read_exact_up_to<R: Read>(reader: &mut R, cap: usize) -> std::io::Result<Vec<u8>> {
  let mut buf = Vec::with_capacity(cap.min(8 * 1024));
  let mut chunk = [0_u8; 8 * 1024];
  while buf.len() < cap {
    let want = (cap - buf.len()).min(chunk.len());
    let read = reader.read(&mut chunk[..want])?;
    if read == 0 {
      break;
    }
    buf.extend_from_slice(&chunk[..read]);
  }
  Ok(buf)
}

/// Refine generic container magic-byte detections (`application/zip` and
/// `text/xml`) into specific Office/ODF/SVG MIME types using bounded
/// content-only structural inspection.
///
/// - Preflights ZIP central-directory entry count via `craft_odf::zip_guard`
///   before `ZipArchive::new` allocates its index map.
/// - Requires the exact OOXML main part (`word/document.xml`,
///   `ppt/presentation.xml`, `xl/workbook.xml`) and separates macro-bearing
///   archives (`*vbaProject.bin`) into `*.macroEnabled.12` MIME types so
///   plain ZIPs or macro-enabled `.docm`/`.xlsm`/`.pptm` never masquerade as
///   macro-free Office documents.
/// - Never trusts filename extensions to override magic-byte detections.
fn refine_container_mime(bytes: &[u8], detected: &str) -> String {
  match detected {
    "application/zip"
    | "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
    | "application/vnd.openxmlformats-officedocument.wordprocessingml.template"
    | "application/vnd.ms-word.document.macroEnabled.12"
    | "application/vnd.ms-word.template.macroEnabled.12"
    | "application/vnd.openxmlformats-officedocument.presentationml.presentation"
    | "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
    | "application/vnd.oasis.opendocument.text"
    | "application/vnd.oasis.opendocument.spreadsheet"
    | "application/vnd.oasis.opendocument.presentation" => {
      if craft_odf::zip_guard::check(bytes, MAX_ZIP_REFINE_ENTRIES).is_err() {
        return "application/zip".to_string();
      }
      if let Ok(mut archive) = zip::ZipArchive::new(std::io::Cursor::new(bytes)) {
        return refine_zip_archive_mime(&mut archive);
      }
      "application/zip".to_string()
    }
    "application/x-ole-storage" | "application/msword" => "application/x-ole-storage".to_string(),
    "text/xml" => {
      let prefix_len = bytes.len().min(4096);
      let prefix = String::from_utf8_lossy(&bytes[..prefix_len]).to_ascii_lowercase();
      if prefix.contains("<office:document") && prefix.contains("application/vnd.oasis.opendocument.text") {
        "application/vnd.oasis.opendocument.text-flat-xml".to_string()
      } else if prefix.contains("<svg") || prefix.contains("http://www.w3.org/2000/svg") {
        "image/svg+xml".to_string()
      } else {
        detected.to_string()
      }
    }
    _ => detected.to_string(),
  }
}

/// OLE Compound File Binary (MS-CFB) 8-byte signature.
const OLE_CFB_MAGIC: &[u8; 8] = &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];

/// Maximum `EncryptionInfo` header prefix read during MIME classification.
const MAX_ENCRYPTION_INFO_INSPECT_BYTES: u64 = 64 * 1024;

/// Verify that an OLE CFB container carries both a non-empty `EncryptedPackage`
/// stream and a structurally valid MS-OFFCRYPTO `EncryptionInfo` stream header
/// (Standard 2.2/3.2/4.2, Extensible 3.3/4.3, or Agile 4.4 with `<encryption`).
///
/// This blocks arbitrary OLE containers that merely add a dummy empty
/// `EncryptedPackage` stream from spoofing an allowed OOXML MIME type.
pub fn is_valid_encrypted_ooxml_cfb(bytes: &[u8]) -> bool {
  if !bytes.starts_with(OLE_CFB_MAGIC) || wordcraft_doc::cfb_guard::check(bytes).is_err() {
    return false;
  }
  let Ok(cfb) = craft_cfb::CompoundFile::open(bytes) else {
    return false;
  };
  is_valid_encrypted_ooxml_in_cfb(&cfb)
}

fn is_valid_encrypted_ooxml_in_cfb(cfb: &craft_cfb::CompoundFile<'_>) -> bool {
  if !cfb.has_stream("EncryptedPackage") || !cfb.has_stream("EncryptionInfo") {
    return false;
  }
  // MS-OFFCRYPTO §2.3.4.15: EncryptedPackage begins with an 8-byte unencrypted size.
  let has_valid_package_size = cfb
    .find("EncryptedPackage")
    .ok()
    .and_then(|id| cfb.entry(id))
    .is_some_and(|entry| entry.size >= 8);
  if !has_valid_package_size {
    return false;
  }
  let Ok(info) = cfb.read_path_capped("EncryptionInfo", MAX_ENCRYPTION_INFO_INSPECT_BYTES) else {
    return false;
  };
  if info.len() < 12 {
    return false;
  }
  let version_major = u16::from_le_bytes([info[0], info[1]]);
  let version_minor = u16::from_le_bytes([info[2], info[3]]);
  match (version_major, version_minor) {
    // Agile Encryption (MS-OFFCRYPTO §2.3.4.10): 4.4, flags=0x40, XML `<encryption ...>`
    (4, 4) => {
      let flags = u32::from_le_bytes([info[4], info[5], info[6], info[7]]);
      flags == 0x40
        && std::str::from_utf8(&info[8..])
          .ok()
          .is_some_and(|xml| xml.contains("<encryption"))
    }
    // Standard Encryption (§2.3.4.5): 2.2 / 3.2 / 4.2
    (2..=4, 2) => true,
    // Extensible Encryption (§2.3.4.7): 3.3 / 4.3
    (3..=4, 3) => true,
    _ => false,
  }
}

/// Bounded OLE CFB container MIME detection executed *before* `infer::get` so
/// untrusted CFB files never invoke `infer`'s unbounded `cfb` parser and cannot
/// spoof MIME types via Root Entry CLSIDs alone.
fn refine_ole_cfb_mime(bytes: &[u8], file_name: &str) -> String {
  if wordcraft_doc::cfb_guard::check(bytes).is_err() {
    return "application/x-ole-storage".to_string();
  }
  let Ok(cfb) = craft_cfb::CompoundFile::open(bytes) else {
    return "application/x-ole-storage".to_string();
  };
  if is_valid_encrypted_ooxml_in_cfb(&cfb) {
    let ext = Path::new(file_name)
      .extension()
      .and_then(|e| e.to_str())
      .map(str::to_ascii_lowercase);
    return match ext.as_deref() {
      Some("docx") => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
      Some("dotx") => "application/vnd.openxmlformats-officedocument.wordprocessingml.template",
      Some("docm") => "application/vnd.ms-word.document.macroEnabled.12",
      Some("dotm") => "application/vnd.ms-word.template.macroEnabled.12",
      Some("pptx") => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
      Some("xlsx") => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
      _ => "application/x-ole-storage",
    }
    .to_string();
  }
  if cfb.has_stream("WordDocument") {
    return "application/msword".to_string();
  }
  if cfb.has_stream("Workbook") || cfb.has_stream("Book") {
    return "application/vnd.ms-excel".to_string();
  }
  if cfb.has_stream("PowerPoint Document") {
    return "application/vnd.ms-powerpoint".to_string();
  }
  "application/x-ole-storage".to_string()
}

/// Detect the MIME type of file content using multiple strategies.
///
/// Strategy priority:
/// 1. Bounded OLE CFB inspection (prior to `infer` to avoid unbounded CFB FAT parsing
///    and Root CLSID spoofing) and magic bytes analysis via `infer`
/// 2. Extension-based guess via `mime_guess`
/// 3. Declared MIME from the caller
/// 4. Fallback to `application/octet-stream`
///
/// The `effective_mime` field contains the best available type for policy evaluation.
pub fn detect_mime(bytes: &[u8], file_name: &str, declared_mime: &str) -> MimeDetectionResult {
  // Strategy 1a: bounded OLE CFB detection before `infer::get`
  if bytes.starts_with(OLE_CFB_MAGIC) {
    let detected = refine_ole_cfb_mime(bytes, file_name);
    tracing::trace!(
      file_name = file_name,
      detected_mime = %detected,
      declared_mime = declared_mime,
      confidence = "magic_bytes",
      "MIME detected via bounded OLE CFB inspection"
    );
    return MimeDetectionResult {
      declared_mime: declared_mime.to_string(),
      detected_mime: detected.clone(),
      effective_mime: detected,
      confidence: MimeConfidence::MagicBytes,
    };
  }

  // Strategy 1b: magic bytes (with bounded content-only container refinement)
  if let Some(kind) = infer::get(bytes) {
    let detected = refine_container_mime(bytes, kind.mime_type());
    tracing::trace!(
      file_name = file_name,
      detected_mime = %detected,
      declared_mime = declared_mime,
      confidence = "magic_bytes",
      "MIME detected via magic bytes"
    );
    return MimeDetectionResult {
      declared_mime: declared_mime.to_string(),
      detected_mime: detected.clone(),
      effective_mime: detected,
      confidence: MimeConfidence::MagicBytes,
    };
  }

  // Strategy 2: extension-based guess
  let extension_guess = mime_guess::from_path(Path::new(file_name)).first();
  if let Some(guessed) = extension_guess {
    let guessed_str = guessed.as_ref().to_string();
    tracing::trace!(
      file_name = file_name,
      detected_mime = %guessed_str,
      declared_mime = declared_mime,
      confidence = "extension",
      "MIME detected via file extension"
    );
    return MimeDetectionResult {
      declared_mime: declared_mime.to_string(),
      detected_mime: guessed_str.clone(),
      effective_mime: guessed_str,
      confidence: MimeConfidence::Extension,
    };
  }
  if let Some(structured) = guess_known_structured_text_mime(bytes, file_name) {
    let guessed_str = structured.to_string();
    tracing::trace!(
      file_name = file_name,
      detected_mime = %guessed_str,
      declared_mime = declared_mime,
      confidence = "extension",
      "MIME detected via known structured text extension"
    );
    return MimeDetectionResult {
      declared_mime: declared_mime.to_string(),
      detected_mime: guessed_str.clone(),
      effective_mime: guessed_str,
      confidence: MimeConfidence::Extension,
    };
  }

  // Strategy 3: use declared MIME if non-empty and parseable
  let declared_trimmed = declared_mime.trim();
  if !declared_trimmed.is_empty() && declared_trimmed.parse::<mime::Mime>().is_ok() {
    tracing::trace!(
      file_name = file_name,
      declared_mime = declared_trimmed,
      confidence = "declared",
      "MIME using declared value (no magic bytes or extension match)"
    );
    return MimeDetectionResult {
      declared_mime: declared_trimmed.to_string(),
      detected_mime: String::new(),
      effective_mime: declared_trimmed.to_string(),
      confidence: MimeConfidence::Declared,
    };
  }

  // Strategy 4: unknown
  tracing::trace!(
    file_name = file_name,
    declared_mime = declared_mime,
    confidence = "unknown",
    fallback = FALLBACK_MIME,
    "MIME type unknown, falling back to application/octet-stream"
  );
  MimeDetectionResult {
    declared_mime: declared_mime.to_string(),
    detected_mime: String::new(),
    effective_mime: FALLBACK_MIME.to_string(),
    confidence: MimeConfidence::Unknown,
  }
}

/// Recognize well-known JSON-backed knowledge-base extensions omitted from
/// `mime_guess` (Obsidian JSON Canvas `.canvas`, Excalidraw `.excalidraw`)
/// only after verifying that the inspected byte prefix is NUL-free UTF-8 text
/// starting with a JSON object or array delimiter (after optional UTF-8 BOM).
fn guess_known_structured_text_mime(bytes: &[u8], file_name: &str) -> Option<&'static str> {
  let ext = Path::new(file_name).extension()?.to_str()?;
  if !ext.eq_ignore_ascii_case("canvas") && !ext.eq_ignore_ascii_case("excalidraw") {
    return None;
  }
  if bytes.is_empty() || bytes.contains(&0) {
    return None;
  }
  // `detect_mime_from_path` passes an 8 KiB prefix that may split a multi-byte
  // UTF-8 scalar at the tail; accept valid UTF-8 up to that trailing boundary.
  let text = match std::str::from_utf8(bytes) {
    Ok(s) => s,
    Err(err) if err.error_len().is_none() => std::str::from_utf8(&bytes[..err.valid_up_to()]).ok()?,
    Err(_) => return None,
  };
  let trimmed = text.trim_start_matches('\u{feff}').trim_start();
  if trimmed.starts_with('{') || trimmed.starts_with('[') {
    Some("application/json")
  } else {
    None
  }
}

/// Detect the MIME type of a file on disk without buffering arbitrary multi-GB
/// payloads into RAM.
///
/// Reads an 8 KiB prefix for magic bytes and extension fallback, refines
/// ZIP-based Office/ODF containers (`PK\x03\x04`) directly over the seekable
/// file handle (after EOCD entry-count preflight), and inspects OLE CFB files
/// up to [`MAX_OLE_CFB_PATH_INSPECT_BYTES`].
pub fn detect_mime_from_path(
  path: &Path,
  file_name: &str,
  declared_mime: &str,
) -> std::io::Result<MimeDetectionResult> {
  let mut file = std::fs::File::open(path)?;
  let prefix = read_exact_up_to(&mut file, 8 * 1024)?;

  if prefix.starts_with(OLE_CFB_MAGIC) {
    let file_len = file.metadata()?.len();
    let detected = if file_len <= MAX_OLE_CFB_PATH_INSPECT_BYTES {
      file.seek(SeekFrom::Start(0))?;
      let bytes = read_exact_up_to(&mut file, file_len as usize)?;
      refine_ole_cfb_mime(&bytes, file_name)
    } else {
      "application/x-ole-storage".to_string()
    };
    return Ok(MimeDetectionResult {
      declared_mime: declared_mime.to_string(),
      detected_mime: detected.clone(),
      effective_mime: detected,
      confidence: MimeConfidence::MagicBytes,
    });
  }

  if let Some(kind) = infer::get(&prefix) {
    let detected = match kind.mime_type() {
      "application/zip"
      | "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
      | "application/vnd.openxmlformats-officedocument.wordprocessingml.template"
      | "application/vnd.ms-word.document.macroEnabled.12"
      | "application/vnd.ms-word.template.macroEnabled.12"
      | "application/vnd.openxmlformats-officedocument.presentationml.presentation"
      | "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
      | "application/vnd.oasis.opendocument.text"
      | "application/vnd.oasis.opendocument.spreadsheet"
      | "application/vnd.oasis.opendocument.presentation" => {
        if craft_zip::check_entry_count_seekable(&mut file, MAX_ZIP_REFINE_ENTRIES).is_ok()
          && file.seek(SeekFrom::Start(0)).is_ok()
          && let Ok(mut archive) = zip::ZipArchive::new(file)
        {
          refine_zip_archive_mime(&mut archive)
        } else {
          "application/zip".to_string()
        }
      }
      other => refine_container_mime(&prefix, other),
    };
    return Ok(MimeDetectionResult {
      declared_mime: declared_mime.to_string(),
      detected_mime: detected.clone(),
      effective_mime: detected,
      confidence: MimeConfidence::MagicBytes,
    });
  }

  Ok(detect_mime(&prefix, file_name, declared_mime))
}

/// Evaluate a detected MIME type against the policy configuration.
///
/// Evaluation order:
/// 1. If `effective_mime` matches any blocklist entry -> deny/warn (blocklist wins)
/// 2. If allowlist is empty -> allow (no restrictions)
/// 3. If `effective_mime` matches any allowlist entry -> allow
/// 4. Otherwise -> deny/warn depending on mode
pub fn evaluate_policy(detection: &MimeDetectionResult, config: &MimePolicyConfig) -> MimePolicyDecision {
  let effective = &detection.effective_mime;

  // Step 1: check blocklist (takes priority)
  if mime_matches_list(effective, &config.blocklist) {
    let reason = format!(
      "MIME type '{}' is blocklisted (confidence: {})",
      effective, detection.confidence
    );
    tracing::warn!(
      effective_mime = %effective,
      confidence = %detection.confidence,
      file_declared_mime = %detection.declared_mime,
      mode = %config.mode,
      "MIME policy: type is blocklisted"
    );
    return match config.mode {
      MimeValidationMode::Strict => MimePolicyDecision::Deny { reason },
      MimeValidationMode::Warn => MimePolicyDecision::Warn { reason },
    };
  }

  // Step 2: empty allowlist = no restrictions
  if config.allowlist.is_empty() {
    tracing::trace!(
      effective_mime = %effective,
      "MIME policy: allowlist empty, allowing all types"
    );
    return MimePolicyDecision::Allow;
  }

  // Step 3: check allowlist
  if mime_matches_list(effective, &config.allowlist) {
    tracing::trace!(
      effective_mime = %effective,
      confidence = %detection.confidence,
      "MIME policy: type is on allowlist"
    );
    return MimePolicyDecision::Allow;
  }

  // Step 4: not on allowlist
  let reason = format!(
    "MIME type '{}' is not on the allowlist (confidence: {})",
    effective, detection.confidence
  );
  tracing::warn!(
    effective_mime = %effective,
    confidence = %detection.confidence,
    file_declared_mime = %detection.declared_mime,
    mode = %config.mode,
    "MIME policy: type not on allowlist"
  );
  match config.mode {
    MimeValidationMode::Strict => MimePolicyDecision::Deny { reason },
    MimeValidationMode::Warn => MimePolicyDecision::Warn { reason },
  }
}

/// Check if a MIME type matches any pattern in the list.
/// Supports exact matches and wildcard patterns like "image/*".
fn mime_matches_list(mime_type: &str, patterns: &[String]) -> bool {
  for pattern in patterns {
    if mime_matches_pattern(mime_type, pattern) {
      return true;
    }
  }
  false
}

/// Check if a MIME type matches a single pattern.
/// Supports:
/// - Exact match: "image/png" matches "image/png"
/// - Wildcard subtype: "image/*" matches "image/png", "image/jpeg", etc.
/// - Full wildcard: "*/*" matches anything
fn mime_matches_pattern(mime_type: &str, pattern: &str) -> bool {
  // Exact match (case-insensitive)
  if mime_type.eq_ignore_ascii_case(pattern) {
    return true;
  }

  // Wildcard match: split both into type/subtype
  let Some((pattern_type, pattern_subtype)) = pattern.split_once('/') else {
    return false;
  };
  let Some((mime_type_part, _mime_subtype)) = mime_type.split_once('/') else {
    return false;
  };

  // "*/*" matches everything
  if pattern_type == "*" && pattern_subtype == "*" {
    return true;
  }

  // "type/*" matches any subtype of the given type
  if pattern_subtype == "*" && mime_type_part.eq_ignore_ascii_case(pattern_type) {
    return true;
  }

  false
}

#[cfg(test)]
mod tests {
  use super::*;

  // ── Detection tests ─────────────────────────────────────────────────

  #[test]
  fn detect_png_by_magic_bytes() {
    // Minimal PNG header: 8-byte signature
    let png_header = [
      0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    ];
    let result = detect_mime(&png_header, "test.png", "");
    assert_eq!(result.effective_mime, "image/png");
    assert_eq!(result.confidence, MimeConfidence::MagicBytes);
  }

  #[test]
  fn detect_by_extension_when_no_magic() {
    let result = detect_mime(b"not-magic-bytes", "document.md", "");
    assert_eq!(result.effective_mime, "text/markdown");
    assert_eq!(result.confidence, MimeConfidence::Extension);
  }

  #[test]
  fn detect_falls_back_to_declared() {
    let result = detect_mime(b"random data", "noext", "text/plain");
    assert_eq!(result.effective_mime, "text/plain");
    assert_eq!(result.confidence, MimeConfidence::Declared);
  }

  #[test]
  fn detect_unknown_when_nothing_matches() {
    let result = detect_mime(b"random data", "noext", "");
    assert_eq!(result.effective_mime, "application/octet-stream");
    assert_eq!(result.confidence, MimeConfidence::Unknown);
  }

  #[test]
  fn detect_ignores_invalid_declared_mime() {
    let result = detect_mime(b"random data", "noext", "not-a-valid-mime");
    assert_eq!(result.effective_mime, "application/octet-stream");
    assert_eq!(result.confidence, MimeConfidence::Unknown);
  }

  // ── Pattern matching tests ──────────────────────────────────────────

  #[test]
  fn exact_mime_match() {
    assert!(mime_matches_pattern("image/png", "image/png"));
    assert!(!mime_matches_pattern("image/png", "image/jpeg"));
  }

  #[test]
  fn wildcard_subtype_match() {
    assert!(mime_matches_pattern("image/png", "image/*"));
    assert!(mime_matches_pattern("image/jpeg", "image/*"));
    assert!(!mime_matches_pattern("text/plain", "image/*"));
  }

  #[test]
  fn full_wildcard_match() {
    assert!(mime_matches_pattern("image/png", "*/*"));
    assert!(mime_matches_pattern("application/json", "*/*"));
  }

  #[test]
  fn case_insensitive_match() {
    assert!(mime_matches_pattern("Image/PNG", "image/png"));
    assert!(mime_matches_pattern("image/png", "Image/*"));
  }

  // ── Policy tests ────────────────────────────────────────────────────

  fn make_detection(effective: &str) -> MimeDetectionResult {
    MimeDetectionResult {
      declared_mime: String::new(),
      detected_mime: effective.to_string(),
      effective_mime: effective.to_string(),
      confidence: MimeConfidence::MagicBytes,
    }
  }

  #[test]
  fn policy_allow_on_allowlist() {
    let config = MimePolicyConfig {
      allowlist: vec!["image/png".into(), "text/plain".into()],
      blocklist: vec![],
      mode: MimeValidationMode::Strict,
    };
    let detection = make_detection("image/png");
    assert_eq!(evaluate_policy(&detection, &config), MimePolicyDecision::Allow);
  }

  #[test]
  fn policy_deny_not_on_allowlist_strict() {
    let config = MimePolicyConfig {
      allowlist: vec!["image/png".into()],
      blocklist: vec![],
      mode: MimeValidationMode::Strict,
    };
    let detection = make_detection("application/exe");
    assert!(matches!(
      evaluate_policy(&detection, &config),
      MimePolicyDecision::Deny { .. }
    ));
  }

  #[test]
  fn policy_warn_not_on_allowlist_warn_mode() {
    let config = MimePolicyConfig {
      allowlist: vec!["image/png".into()],
      blocklist: vec![],
      mode: MimeValidationMode::Warn,
    };
    let detection = make_detection("application/exe");
    assert!(matches!(
      evaluate_policy(&detection, &config),
      MimePolicyDecision::Warn { .. }
    ));
  }

  #[test]
  fn policy_blocklist_overrides_allowlist() {
    let config = MimePolicyConfig {
      allowlist: vec!["image/*".into()],
      blocklist: vec!["image/svg+xml".into()],
      mode: MimeValidationMode::Strict,
    };
    let detection = make_detection("image/svg+xml");
    assert!(matches!(
      evaluate_policy(&detection, &config),
      MimePolicyDecision::Deny { .. }
    ));
  }

  #[test]
  fn policy_empty_allowlist_allows_all() {
    let config = MimePolicyConfig {
      allowlist: vec![],
      blocklist: vec![],
      mode: MimeValidationMode::Strict,
    };
    let detection = make_detection("anything/goes");
    assert_eq!(evaluate_policy(&detection, &config), MimePolicyDecision::Allow);
  }

  #[test]
  fn policy_wildcard_allowlist() {
    let config = MimePolicyConfig {
      allowlist: vec!["image/*".into(), "text/*".into()],
      blocklist: vec![],
      mode: MimeValidationMode::Strict,
    };
    assert_eq!(
      evaluate_policy(&make_detection("image/webp"), &config),
      MimePolicyDecision::Allow
    );
    assert_eq!(
      evaluate_policy(&make_detection("text/markdown"), &config),
      MimePolicyDecision::Allow
    );
    assert!(matches!(
      evaluate_policy(&make_detection("application/zip"), &config),
      MimePolicyDecision::Deny { .. }
    ));
  }

  #[test]
  fn validation_mode_from_str() {
    assert_eq!(
      MimeValidationMode::parse_mode("strict"),
      Some(MimeValidationMode::Strict)
    );
    assert_eq!(MimeValidationMode::parse_mode("warn"), Some(MimeValidationMode::Warn));
    assert_eq!(MimeValidationMode::parse_mode("invalid"), None);
  }

  #[test]
  fn detect_refines_ooxml_and_odf_zip_containers_without_extension_spoofing() {
    use std::io::Write;
    let build_zip = |entries: &[(&str, &[u8])]| {
      let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
      let opts = zip::write::SimpleFileOptions::default();
      for (name, body) in entries {
        zip.start_file(*name, opts).unwrap();
        zip.write_all(body).unwrap();
      }
      zip.finish().unwrap().into_inner()
    };
    let docx = build_zip(&[
      ("[Content_Types].xml", b"<Types/>"),
      ("word/document.xml", b"<w:document/>"),
    ]);
    assert_eq!(
      detect_mime(&docx, "spec.docx", "").effective_mime,
      "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
    );
    let pptx = build_zip(&[
      ("[Content_Types].xml", b"<Types/>"),
      ("ppt/presentation.xml", b"<p:presentation/>"),
    ]);
    assert_eq!(
      detect_mime(&pptx, "deck.pptx", "").effective_mime,
      "application/vnd.openxmlformats-officedocument.presentationml.presentation"
    );
    let odt = build_zip(&[("mimetype", b"application/vnd.oasis.opendocument.text")]);
    assert_eq!(
      detect_mime(&odt, "doc.odt", "").effective_mime,
      "application/vnd.oasis.opendocument.text"
    );
    // Plain ZIP renamed to `.docx` or lacking `word/document.xml` must stay `application/zip`.
    let fake_docx = build_zip(&[("readme.txt", b"not an office file")]);
    assert_eq!(
      detect_mime(&fake_docx, "fake.docx", "").effective_mime,
      "application/zip"
    );
    let loose_word_zip = build_zip(&[("[Content_Types].xml", b"<Types/>"), ("word/other.xml", b"<x/>")]);
    assert_eq!(
      detect_mime(&loose_word_zip, "loose.docx", "").effective_mime,
      "application/zip"
    );
    // Macro-enabled `.docm` (both 3-entry and real 4+-entry archives where
    // `infer::get` returns `.docx` directly) must never classify as macro-free `.docx`.
    let docm = build_zip(&[
      ("[Content_Types].xml", b"<Types/>"),
      ("_rels/.rels", b"<Relationships/>"),
      ("word/document.xml", b"<w:document/>"),
      ("word/vbaProject.bin", b"VBA"),
    ]);
    assert_eq!(
      detect_mime(&docm, "macro.docx", "").effective_mime,
      "application/vnd.ms-word.document.macroEnabled.12"
    );
    // Backslash-separated `word\vbaProject.bin` must also classify as macro-enabled.
    let backslash_docm = build_zip(&[
      ("[Content_Types].xml", b"<Types/>"),
      ("word/document.xml", b"<w:document/>"),
      ("word\\vbaProject.bin", b"VBA"),
    ]);
    assert_eq!(
      detect_mime(&backslash_docm, "macro-bs.docx", "").effective_mime,
      "application/vnd.ms-word.document.macroEnabled.12"
    );
    // `[Content_Types].xml` macro main-part and template main-part detection
    // even when no `vbaProject.bin` entry is present.
    let ct_macro_docm = build_zip(&[
      (
        "[Content_Types].xml",
        br#"<Types><Override PartName="/word/document.xml" ContentType="application/vnd.ms-word.document.macroEnabled.main+xml"/></Types>"#,
      ),
      ("word/document.xml", b"<w:document/>"),
    ]);
    assert_eq!(
      detect_mime(&ct_macro_docm, "renamed.docx", "").effective_mime,
      "application/vnd.ms-word.document.macroEnabled.12"
    );
    let ct_dotx = build_zip(&[
      (
        "[Content_Types].xml",
        br#"<Types><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.template.main+xml"/></Types>"#,
      ),
      ("word/document.xml", b"<w:document/>"),
    ]);
    assert_eq!(
      detect_mime(&ct_dotx, "template.dotx", "").effective_mime,
      "application/vnd.openxmlformats-officedocument.wordprocessingml.template"
    );
    let ct_dotm = build_zip(&[
      (
        "[Content_Types].xml",
        br#"<Types><Override PartName="/word/document.xml" ContentType="application/vnd.ms-word.template.macroEnabledTemplate.main+xml"/></Types>"#,
      ),
      ("word/document.xml", b"<w:document/>"),
    ]);
    assert_eq!(
      detect_mime(&ct_dotm, "template.dotx", "").effective_mime,
      "application/vnd.ms-word.template.macroEnabled.12"
    );
    assert!(is_macro_enabled_office_mime(
      "application/vnd.ms-word.document.macroEnabled.12"
    ));
    assert!(is_macro_enabled_office_mime(
      "application/vnd.ms-word.template.macroEnabled.12"
    ));
    assert!(!is_macro_enabled_office_mime(
      "application/vnd.openxmlformats-officedocument.wordprocessingml.template"
    ));
    // Truncated/malformed ZIP with 35-byte `PK\x03\x04...word/` prefix must fail
    // closed to `application/zip`, never macro-free `.docx`.
    let mut forged_prefix = b"PK\x03\x04".to_vec();
    forged_prefix.extend_from_slice(&[0u8; 26]);
    forged_prefix.extend_from_slice(b"word/document.xml");
    assert_eq!(
      detect_mime(&forged_prefix, "forged.docx", "").effective_mime,
      "application/zip"
    );
    // Stored-mimetype ODF container (where `infer::get` returns ODT directly),
    // forged 77-byte ODF prefix, and stored-mimetype + OOXML vbaProject.bin polyglot:
    let build_stored_zip = |entries: &[(&str, &[u8])]| {
      let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
      let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
      for (name, body) in entries {
        zip.start_file(*name, opts).unwrap();
        zip.write_all(body).unwrap();
      }
      zip.finish().unwrap().into_inner()
    };
    let stored_odt = build_stored_zip(&[
      ("mimetype", b"application/vnd.oasis.opendocument.text"),
      ("content.xml", b"<office:document-content/>"),
    ]);
    assert_eq!(
      detect_mime(&stored_odt, "real.odt", "").effective_mime,
      "application/vnd.oasis.opendocument.text"
    );
    let mut forged_odf_prefix = vec![0u8; 0x32];
    forged_odf_prefix[..4].copy_from_slice(b"PK\x03\x04");
    forged_odf_prefix[0x1E..0x26].copy_from_slice(b"mimetype");
    forged_odf_prefix.extend_from_slice(b"vnd.oasis.opendocument.text");
    assert_eq!(
      detect_mime(&forged_odf_prefix, "forged.odt", "").effective_mime,
      "application/zip"
    );
    let polyglot_docm = build_stored_zip(&[
      ("mimetype", b"application/vnd.oasis.opendocument.text"),
      ("[Content_Types].xml", b"<Types/>"),
      ("word/document.xml", b"<w:document/>"),
      ("word/vbaProject.bin", b"VBA"),
    ]);
    assert_eq!(
      detect_mime(&polyglot_docm, "polyglot.odt", "").effective_mime,
      "application/vnd.ms-word.document.macroEnabled.12"
    );
    // 4+-entry loose ZIP with `word/` prefix but no `word/document.xml` must stay `application/zip`.
    let loose_four = build_zip(&[
      ("[Content_Types].xml", b"<Types/>"),
      ("_rels/.rels", b"<Relationships/>"),
      ("word/a.xml", b"<a/>"),
      ("word/b.xml", b"<b/>"),
    ]);
    assert_eq!(
      detect_mime(&loose_four, "loose4.docx", "").effective_mime,
      "application/zip"
    );
    // XML detection is content-only: arbitrary XML renamed `.svg` stays `text/xml`,
    // while real SVG XML renamed `.xml` classifies as `image/svg+xml`.
    assert_eq!(
      detect_mime(b"<?xml version=\"1.0\"?><root/>", "spoof.svg", "").effective_mime,
      "text/xml"
    );
    assert_eq!(
      detect_mime(
        b"<?xml version=\"1.0\"?><svg xmlns=\"http://www.w3.org/2000/svg\"/>",
        "icon.xml",
        ""
      )
      .effective_mime,
      "image/svg+xml"
    );
    assert_eq!(
      detect_mime(
        b"<?xml version=\"1.0\"?><office:document office:mimetype=\"application/vnd.oasis.opendocument.text\"/>",
        "flat.xml",
        ""
      )
      .effective_mime,
      "application/vnd.oasis.opendocument.text-flat-xml"
    );
  }

  #[test]
  fn detect_ole_cfb_blocks_spoofed_clsid_and_dummy_encrypted_package_and_scopes_ooxml_extensions() {
    // 1. Arbitrary OLE CFB container with only an empty `EncryptedPackage` stream
    //    and no `EncryptionInfo` must stay `application/x-ole-storage`.
    let dummy_enc = craft_cfb::write_streams(craft_cfb::Version::V3, &[("EncryptedPackage", &[])]).unwrap();
    assert_eq!(
      detect_mime(&dummy_enc, "sneaky.docx", "").effective_mime,
      "application/x-ole-storage"
    );

    // 2. Spoofed Root Entry Word CLSID without a real `WordDocument` stream must
    //    stay `application/x-ole-storage` (never trusted via `infer::get`).
    let mut spoof_builder = craft_cfb::Writer::new(craft_cfb::Version::V3);
    let word_clsid: [u8; 16] = [
      0x06, 0x09, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46,
    ];
    spoof_builder.set_clsid(craft_cfb::Writer::ROOT, word_clsid);
    spoof_builder
      .stream(craft_cfb::Writer::ROOT, "Payload", b"not-word".to_vec())
      .unwrap();
    let spoofed_clsid = spoof_builder.finish();
    assert_eq!(
      detect_mime(&spoofed_clsid, "spoof.doc", "").effective_mime,
      "application/x-ole-storage"
    );

    // 3. Genuine `WordDocument` stream classifies as `application/msword`.
    let real_doc = craft_cfb::write_streams(craft_cfb::Version::V3, &[("WordDocument", b"word-stream")]).unwrap();
    assert_eq!(
      detect_mime(&real_doc, "legacy.doc", "").effective_mime,
      "application/msword"
    );

    // 4. Structurally valid Agile encrypted OOXML maps strictly by matching OOXML extension.
    let mut agile_info = Vec::new();
    agile_info.extend_from_slice(&4u16.to_le_bytes());
    agile_info.extend_from_slice(&4u16.to_le_bytes());
    agile_info.extend_from_slice(&0x40u32.to_le_bytes());
    agile_info.extend_from_slice(b"<encryption xmlns=\"http://schemas.microsoft.com/office/2006/encryption\"/>");
    let valid_enc = craft_cfb::write_streams(
      craft_cfb::Version::V3,
      &[
        ("EncryptionInfo", agile_info.as_slice()),
        ("EncryptedPackage", &[0u8; 24]),
      ],
    )
    .unwrap();
    assert_eq!(
      detect_mime(&valid_enc, "secret.docx", "").effective_mime,
      "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
    );
    assert_eq!(
      detect_mime(&valid_enc, "secret.dotx", "").effective_mime,
      "application/vnd.openxmlformats-officedocument.wordprocessingml.template"
    );
    assert_eq!(
      detect_mime(&valid_enc, "secret.docm", "").effective_mime,
      "application/vnd.ms-word.document.macroEnabled.12"
    );
    assert_eq!(
      detect_mime(&valid_enc, "secret.dotm", "").effective_mime,
      "application/vnd.ms-word.template.macroEnabled.12"
    );
    assert_eq!(
      detect_mime(&valid_enc, "secret.pptx", "").effective_mime,
      "application/vnd.openxmlformats-officedocument.presentationml.presentation"
    );
    assert_eq!(
      detect_mime(&valid_enc, "secret.xlsx", "").effective_mime,
      "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
    );
    assert_eq!(
      detect_mime(&valid_enc, "secret.bin", "").effective_mime,
      "application/x-ole-storage"
    );
  }

  #[test]
  fn detect_mime_from_path_refines_large_ooxml_docm_odf_and_ole_files_beyond_8kib() {
    use std::io::Write;
    let build_zip = |entries: &[(&str, &[u8])]| {
      let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
      let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
      for (name, body) in entries {
        zip.start_file(*name, opts).unwrap();
        zip.write_all(body).unwrap();
      }
      zip.finish().unwrap().into_inner()
    };
    let large_padding = vec![b'A'; 32 * 1024];

    // >8 KiB macro-free .docx must refine to OOXML Word, not `application/zip`.
    let large_docx = build_zip(&[
      ("word/media/pad.bin", &large_padding),
      ("[Content_Types].xml", b"<Types/>"),
      ("word/document.xml", b"<w:document/>"),
    ]);
    let mut docx_file = tempfile::NamedTempFile::new().unwrap();
    docx_file.write_all(&large_docx).unwrap();
    assert_eq!(
      detect_mime_from_path(docx_file.path(), "report.docx", "")
        .unwrap()
        .effective_mime,
      "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
    );

    // >8 KiB macro-enabled .docm must refine to macroEnabled.12, never `application/zip`.
    let large_docm = build_zip(&[
      ("word/media/pad.bin", &large_padding),
      ("[Content_Types].xml", b"<Types/>"),
      ("word/document.xml", b"<w:document/>"),
      ("word/vbaProject.bin", b"VBA"),
    ]);
    let mut docm_file = tempfile::NamedTempFile::new().unwrap();
    docm_file.write_all(&large_docm).unwrap();
    assert_eq!(
      detect_mime_from_path(docm_file.path(), "macro.docx", "")
        .unwrap()
        .effective_mime,
      "application/vnd.ms-word.document.macroEnabled.12"
    );

    // >8 KiB .odt refines to ODF text.
    let large_odt = build_zip(&[
      ("mimetype", b"application/vnd.oasis.opendocument.text"),
      ("Pictures/pad.bin", &large_padding),
    ]);
    let mut odt_file = tempfile::NamedTempFile::new().unwrap();
    odt_file.write_all(&large_odt).unwrap();
    assert_eq!(
      detect_mime_from_path(odt_file.path(), "memo.odt", "")
        .unwrap()
        .effective_mime,
      "application/vnd.oasis.opendocument.text"
    );

    // >8 KiB OLE CFB Word document refines to `application/msword`.
    let large_ole = craft_cfb::write_streams(
      craft_cfb::Version::V3,
      &[("Padding", &large_padding), ("WordDocument", b"word-stream")],
    )
    .unwrap();
    let mut ole_file = tempfile::NamedTempFile::new().unwrap();
    ole_file.write_all(&large_ole).unwrap();
    assert_eq!(
      detect_mime_from_path(ole_file.path(), "legacy.doc", "")
        .unwrap()
        .effective_mime,
      "application/msword"
    );

    // Crafted ZIP64 EOCD declaring millions of entries (via `cd_size = 0xFFFFFFFF`
    // sentinel + appended fake 1-entry trailing EOCD) must fail closed in
    // `craft_zip::check_entry_count_seekable` to `application/zip` without OOM.
    let mut bomb_bytes = Vec::new();
    // Minimal local file header (`PK\x03\x04`) so `infer::get` detects ZIP.
    bomb_bytes.extend_from_slice(b"PK\x03\x04");
    bomb_bytes.extend_from_slice(&[0_u8; 26]);
    let z64_offset = bomb_bytes.len() as u64;
    // ZIP64 EOCD declaring 1,000,000 entries.
    bomb_bytes.extend_from_slice(&[0x50, 0x4B, 0x06, 0x06]);
    bomb_bytes.extend_from_slice(&44_u64.to_le_bytes()); // remaining size
    bomb_bytes.extend_from_slice(&45_u16.to_le_bytes()); // version made by
    bomb_bytes.extend_from_slice(&45_u16.to_le_bytes()); // version needed
    bomb_bytes.extend_from_slice(&0_u32.to_le_bytes()); // disk number
    bomb_bytes.extend_from_slice(&0_u32.to_le_bytes()); // cd start disk
    bomb_bytes.extend_from_slice(&1_000_000_u64.to_le_bytes()); // entries on disk
    bomb_bytes.extend_from_slice(&1_000_000_u64.to_le_bytes()); // total entries
    bomb_bytes.extend_from_slice(&0_u64.to_le_bytes()); // cd size
    bomb_bytes.extend_from_slice(&0_u64.to_le_bytes()); // cd offset
    // ZIP64 EOCD Locator pointing to `z64_offset`.
    bomb_bytes.extend_from_slice(&[0x50, 0x4B, 0x06, 0x07]);
    bomb_bytes.extend_from_slice(&0_u32.to_le_bytes());
    bomb_bytes.extend_from_slice(&z64_offset.to_le_bytes());
    bomb_bytes.extend_from_slice(&1_u32.to_le_bytes());
    // Real EOCD using `cd_size = 0xFFFFFFFF` sentinel while keeping entry count = 1.
    bomb_bytes.extend_from_slice(&[0x50, 0x4B, 0x05, 0x06]);
    bomb_bytes.extend_from_slice(&0_u16.to_le_bytes());
    bomb_bytes.extend_from_slice(&0_u16.to_le_bytes());
    bomb_bytes.extend_from_slice(&1_u16.to_le_bytes());
    bomb_bytes.extend_from_slice(&1_u16.to_le_bytes());
    bomb_bytes.extend_from_slice(&0xFFFF_FFFF_u32.to_le_bytes()); // ZIP64 sentinel
    bomb_bytes.extend_from_slice(&0_u32.to_le_bytes());
    bomb_bytes.extend_from_slice(&22_u16.to_le_bytes()); // comment wraps fake EOCD
    // Trailing fake 1-entry EOCD with comment_len = 0.
    bomb_bytes.extend_from_slice(&[0x50, 0x4B, 0x05, 0x06]);
    bomb_bytes.extend_from_slice(&[0_u8; 4]);
    bomb_bytes.extend_from_slice(&1_u16.to_le_bytes());
    bomb_bytes.extend_from_slice(&1_u16.to_le_bytes());
    bomb_bytes.extend_from_slice(&[0_u8; 10]);

    let mut bomb_file = tempfile::NamedTempFile::new().unwrap();
    bomb_file.write_all(&bomb_bytes).unwrap();
    assert_eq!(
      detect_mime_from_path(bomb_file.path(), "bomb.docx", "")
        .unwrap()
        .effective_mime,
      "application/zip"
    );
  }

  #[test]
  fn detects_obsidian_canvas_json_while_failing_closed_on_spoofed_canvas() {
    let valid_canvas = detect_mime(br#"{"nodes":[],"edges":[]}"#, "Board.canvas", "");
    assert_eq!(valid_canvas.effective_mime, "application/json");
    assert_eq!(valid_canvas.confidence, MimeConfidence::Extension);

    let bom_excalidraw = detect_mime("\u{feff}{\"type\":\"excalidraw\"}".as_bytes(), "Sketch.excalidraw", "");
    assert_eq!(bom_excalidraw.effective_mime, "application/json");

    // HTML/script, non-JSON text, or binary payloads renamed to `.canvas`
    // must NOT be classified as `application/json`.
    let html_spoof = detect_mime(b"<script>alert(1)</script>", "evil.canvas", "");
    assert_eq!(html_spoof.effective_mime, "text/html");
    assert_eq!(html_spoof.confidence, MimeConfidence::MagicBytes);

    let plain_spoof = detect_mime(b"not json at all", "plain.canvas", "");
    assert_eq!(plain_spoof.effective_mime, "application/octet-stream");
    assert_eq!(plain_spoof.confidence, MimeConfidence::Unknown);

    let binary_spoof = detect_mime(b"{\"a\":1}\0binary", "nul.canvas", "");
    assert_eq!(binary_spoof.effective_mime, "application/octet-stream");
    assert_eq!(binary_spoof.confidence, MimeConfidence::Unknown);

    // Truncated multi-byte UTF-8 at an 8 KiB prefix tail still detects cleanly.
    let mut prefix = b"{\"text\":\"".to_vec();
    prefix.extend_from_slice("€".as_bytes());
    prefix.pop(); // simulate 8 KiB cut mid-UTF-8 char
    let truncated_utf8 = detect_mime(&prefix, "large.canvas", "");
    assert_eq!(truncated_utf8.effective_mime, "application/json");
  }
}
