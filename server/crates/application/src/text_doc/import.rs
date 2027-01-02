// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Bounded native Word document import, MIME-policy enforcement (pre- and
//! post-decryption), OOXML protection/signature inspection, blank creation, and
//! clean stripping helpers for Duplicate / "Edit copy" / `.dotx` instantiation.

use std::sync::Arc;

use craft_docx::{Flavor, WriteOptions};
use craft_wordmodel::para::{InlineObject, OBJ};
use craft_wordmodel::section::SectionProps;
use craft_wordmodel::{Block, CoreProps, Document, Paragraph, PartKind};
use myoxus_domain::text_doc::{
  TEXT_DOC_MAX_PACKAGE_BYTES, TextDocEditProtection, TextDocPackageFlavor, TextDocProtectedFlags,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use yrs::updates::decoder::DecodeLimits;
use yrs::{Doc, Map as _, OffsetKind, Options, Out, ReadTxn, Transact, Update};

use super::revisions_write::yjs_out_to_json_value;
use super::yjs_schema::{WORD_DOC_ROOT_KEY, json_to_yrs_any, meta_keys, root_keys};
use super::yjs_seed::{SeededTextDocYjs, TextDocSeedError, seed_text_doc_yjs};
use crate::docx::shared::{
  SharedOfficeLimits, decode_shared_office_model, decrypt_ooxml_zeroized, inspect_ooxml_word_package,
  inspect_settings_xml_flags, read_shared_ooxml_bounded, resolve_server_document_fonts,
};
use crate::docx::{ImportError, OfficeImportFormat};
use crate::mime_policy::{
  MimePolicyConfig, MimePolicyDecision, detect_mime, evaluate_policy, is_macro_enabled_office_mime,
};

/// Supported Office word-processing upload formats for native `TextDocument`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextDocImportFormat {
  Docx,
  Docm,
  Dotx,
  Dotm,
  Doc,
  Odt,
  Fodt,
  Rtf,
}

impl TextDocImportFormat {
  /// Stable source-format tag stored in `document_text_doc_packages.source_format`.
  #[must_use]
  pub const fn as_str(self) -> &'static str {
    match self {
      Self::Docx => "docx",
      Self::Docm => "docm",
      Self::Dotx => "dotx",
      Self::Dotm => "dotm",
      Self::Doc => "doc",
      Self::Odt => "odt",
      Self::Fodt => "fodt",
      Self::Rtf => "rtf",
    }
  }

  /// Resolve format from filename extension (case-insensitive).
  #[must_use]
  pub fn from_filename(filename: &str) -> Option<Self> {
    let lower = filename.trim().to_ascii_lowercase();
    if lower.ends_with(".docx") {
      Some(Self::Docx)
    } else if lower.ends_with(".docm") {
      Some(Self::Docm)
    } else if lower.ends_with(".dotx") {
      Some(Self::Dotx)
    } else if lower.ends_with(".dotm") {
      Some(Self::Dotm)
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

  /// Strip this format's trailing extension from `basename` for fallback titles.
  #[must_use]
  pub fn strip_extension(self, basename: &str) -> &str {
    let suffix = match self {
      Self::Docx => ".docx",
      Self::Docm => ".docm",
      Self::Dotx => ".dotx",
      Self::Dotm => ".dotm",
      Self::Doc => ".doc",
      Self::Odt => ".odt",
      Self::Fodt => ".fodt",
      Self::Rtf => ".rtf",
    };
    let bytes = basename.as_bytes();
    if bytes.len() >= suffix.len() && bytes[bytes.len() - suffix.len()..].eq_ignore_ascii_case(suffix.as_bytes()) {
      &basename[..basename.len() - suffix.len()]
    } else {
      basename
    }
  }

  /// Whether this format is already an OOXML WordprocessingML container.
  #[must_use]
  pub const fn is_ooxml(self) -> bool {
    matches!(self, Self::Docx | Self::Docm | Self::Dotx | Self::Dotm)
  }

  /// Whether this format is macro-enabled by extension/flavor.
  #[must_use]
  pub const fn is_macro_enabled(self) -> bool {
    matches!(self, Self::Docm | Self::Dotm)
  }
}

/// Non-fatal diagnostics captured when importing an Office text document.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextDocImportDiagnostics {
  /// Original document contained `w:mailMerge` settings.
  pub has_mail_merge: bool,
  /// Original document had `w:removePersonalInformation` enabled.
  pub remove_personal_info: bool,
  /// Original document had `w:removeDateAndTime` enabled.
  pub remove_date_time: bool,
  /// Original package was password-encrypted and decrypted ephemerally during upload.
  pub was_encrypted: bool,
  /// Non-OOXML source format converted into canonical `.docx` (e.g. `"doc"`, `"odt"`, `"fodt"`, `"rtf"`).
  #[serde(skip_serializing_if = "Option::is_none")]
  pub converted_from_format: Option<String>,
}

/// Prepared native TextDocument upload ready for object storage and atomic lifecycle creation.
pub struct PreparedTextDocImport {
  pub title: String,
  pub stored_package_bytes: Vec<u8>,
  pub source_format: String,
  pub package_flavor: TextDocPackageFlavor,
  pub protected_flags: TextDocProtectedFlags,
  pub diagnostics: TextDocImportDiagnostics,
  pub document: Document,
  pub seeded_yjs: SeededTextDocYjs,
}

/// Typed error returned during native TextDocument import preparation.
#[derive(Debug, Error)]
pub enum TextDocImportError {
  #[error("word document upload is empty")]
  Empty,
  #[error("word document upload exceeds maximum size limit (100 MiB)")]
  TooLarge,
  #[error("unsupported or invalid Office word document")]
  Invalid,
  #[error("MIME policy rejected upload: {0}")]
  MimePolicyDenied(String),
  #[error("macro-enabled Word packages require explicit admin MIME allowlisting: {0}")]
  MacroNotAllowed(String),
  #[error("password is required to open this encrypted Word document")]
  PasswordRequired,
  #[error("incorrect password for Word document")]
  InvalidPassword,
  #[error("failed to convert Office document to Word package: {0}")]
  Conversion(String),
  #[error("failed to seed collaborative Word state: {0}")]
  Seed(#[from] TextDocSeedError),
}

fn map_import_error(err: ImportError) -> TextDocImportError {
  match err {
    ImportError::Empty => TextDocImportError::Empty,
    ImportError::TooLarge => TextDocImportError::TooLarge,
    ImportError::PasswordRequired => TextDocImportError::PasswordRequired,
    ImportError::InvalidPassword => TextDocImportError::InvalidPassword,
    ImportError::Conversion => TextDocImportError::Conversion("document conversion failed".into()),
    ImportError::Invalid | ImportError::Storage(_) => TextDocImportError::Invalid,
  }
}

/// Enforce live `MimePolicyConfig` on `bytes`.
///
/// Macro-enabled Office containers (`*.macroEnabled.12` or `force_macro = true`)
/// require **`MimePolicyDecision::Allow` strictly** (rejecting BOTH `Deny` AND
/// `Warn`) so default `mode = "warn"` deployments never admit VBA macros unless
/// explicitly allowlisted by an administrator.
///
/// When `force_macro` is `true` and content detection classified the payload as a
/// macro-free MIME, `effective_mime` is upgraded to the matching macro-enabled
/// MIME (`*.macroEnabled.12`) **before** evaluating policy so `Allow` on macro-free
/// `.docx`/`.dotx` can never bypass macro policy.
pub(crate) fn enforce_text_doc_mime_policy(
  bytes: &[u8],
  filename: &str,
  declared_mime: &str,
  policy: &MimePolicyConfig,
  force_macro: bool,
  is_template: bool,
) -> Result<(), TextDocImportError> {
  let mut detection = detect_mime(bytes, filename, declared_mime);
  let is_macro = force_macro || is_macro_enabled_office_mime(&detection.effective_mime);
  if force_macro && !is_macro_enabled_office_mime(&detection.effective_mime) {
    let upgraded = if is_template
      || detection
        .effective_mime
        .eq_ignore_ascii_case("application/vnd.openxmlformats-officedocument.wordprocessingml.template")
    {
      "application/vnd.ms-word.template.macroEnabled.12"
    } else {
      "application/vnd.ms-word.document.macroEnabled.12"
    };
    detection.effective_mime = upgraded.to_string();
  }
  match evaluate_policy(&detection, policy) {
    MimePolicyDecision::Allow => Ok(()),
    MimePolicyDecision::Warn { reason } => {
      if is_macro {
        Err(TextDocImportError::MacroNotAllowed(reason))
      } else {
        Ok(())
      }
    }
    MimePolicyDecision::Deny { reason } => {
      if is_macro {
        Err(TextDocImportError::MacroNotAllowed(reason))
      } else {
        Err(TextDocImportError::MimePolicyDenied(reason))
      }
    }
  }
}

/// Detect the incoming Word upload format by content magic/structure and verify
/// any supplied filename extension matches (fail-closed).
fn detect_incoming_format(bytes: &[u8], filename: &str) -> Result<(TextDocImportFormat, bool), TextDocImportError> {
  const OLE_CFB_MAGIC: &[u8; 8] = &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
  let base = filename.rsplit(['/', '\\']).next().unwrap_or(filename).trim();
  let declared = TextDocImportFormat::from_filename(base);
  if declared.is_none() && base.contains('.') {
    return Err(TextDocImportError::Invalid);
  }

  if bytes.starts_with(b"PK\x03\x04") {
    if let Some(inspection) = inspect_ooxml_word_package(bytes) {
      let detected = match inspection.flavor {
        TextDocPackageFlavor::Docx => TextDocImportFormat::Docx,
        TextDocPackageFlavor::Docm => TextDocImportFormat::Docm,
        TextDocPackageFlavor::Dotx => TextDocImportFormat::Dotx,
        TextDocPackageFlavor::Dotm => TextDocImportFormat::Dotm,
      };
      // Any OOXML extension matches an OOXML container (actual flavor & macro
      // gating are always decided by content inspection, never the filename).
      if let Some(ext) = declared
        && !ext.is_ooxml()
      {
        return Err(TextDocImportError::Invalid);
      }
      return Ok((detected, false));
    }
    if matches!(OfficeImportFormat::detect(bytes, base), Some(OfficeImportFormat::Odt)) {
      return Ok((TextDocImportFormat::Odt, false));
    }
    return Err(TextDocImportError::Invalid);
  }

  if bytes.starts_with(OLE_CFB_MAGIC) {
    if craft_docx::is_encrypted(bytes) {
      // Encrypted OOXML container: require an OOXML extension or no extension.
      let format = match declared {
        Some(ext) if ext.is_ooxml() => ext,
        None => TextDocImportFormat::Docx,
        Some(_) => return Err(TextDocImportError::Invalid),
      };
      return Ok((format, true));
    }
    if matches!(OfficeImportFormat::detect(bytes, base), Some(OfficeImportFormat::Doc)) {
      return Ok((TextDocImportFormat::Doc, false));
    }
    return Err(TextDocImportError::Invalid);
  }

  match OfficeImportFormat::detect(bytes, base) {
    Some(OfficeImportFormat::Rtf) => Ok((TextDocImportFormat::Rtf, false)),
    Some(OfficeImportFormat::Fodt) => Ok((TextDocImportFormat::Fodt, false)),
    _ => Err(TextDocImportError::Invalid),
  }
}

/// Derive a clean display title from explicit title, `CoreProps.title`, filename,
/// or `"Untitled"`.
pub(crate) fn derive_text_doc_title(
  explicit_title: Option<&str>,
  core_title: &str,
  filename: &str,
  format: TextDocImportFormat,
) -> String {
  if let Some(explicit) = explicit_title.map(str::trim).filter(|s| !s.is_empty()) {
    return explicit.to_string();
  }
  let core = core_title.trim();
  if !core.is_empty() {
    return core.to_string();
  }
  let base = filename.rsplit(['/', '\\']).next().unwrap_or(filename).trim();
  let stripped = format.strip_extension(base).trim();
  if !stripped.is_empty() {
    return stripped.to_string();
  }
  "Untitled".to_string()
}

/// Prepare an untrusted Office text upload (`<= 100 MiB`) for native `TextDocument`
/// storage: enforces live `MimePolicyConfig` both pre- and post-decryption,
/// inspects protection/signatures/mail-merge flags, converts legacy `.doc`/`.odt`/
/// `.fodt`/`.rtf` into canonical `.docx`, and seeds `myoxus:word-doc` Yjs state.
#[tracing::instrument(skip_all)]
pub fn prepare_text_doc_import(
  bytes: &[u8],
  filename: &str,
  declared_mime: &str,
  explicit_title: Option<&str>,
  password: Option<&str>,
  mime_policy: &MimePolicyConfig,
) -> Result<PreparedTextDocImport, TextDocImportError> {
  if bytes.is_empty() {
    return Err(TextDocImportError::Empty);
  }
  if (bytes.len() as u64) > TEXT_DOC_MAX_PACKAGE_BYTES {
    return Err(TextDocImportError::TooLarge);
  }

  let (detected_format, is_encrypted_ooxml) = detect_incoming_format(bytes, filename)?;

  // Gate 1: pre-decryption MIME policy check (macro containers strictly require Allow).
  enforce_text_doc_mime_policy(
    bytes,
    filename,
    declared_mime,
    mime_policy,
    detected_format.is_macro_enabled(),
    matches!(detected_format, TextDocImportFormat::Dotx | TextDocImportFormat::Dotm),
  )?;

  if detected_format.is_ooxml() {
    let decrypted_guard = if is_encrypted_ooxml {
      Some(decrypt_ooxml_zeroized(bytes, password).map_err(map_import_error)?)
    } else {
      None
    };
    let ooxml_bytes: &[u8] = decrypted_guard.as_deref().map_or(bytes, Vec::as_slice);
    if ooxml_bytes.is_empty() || (ooxml_bytes.len() as u64) > TEXT_DOC_MAX_PACKAGE_BYTES {
      return Err(TextDocImportError::TooLarge);
    }

    let inspection = inspect_ooxml_word_package(ooxml_bytes).ok_or(TextDocImportError::Invalid)?;
    let mut package_flavor = inspection.flavor;
    let is_macro = inspection.has_vba_project || package_flavor.allows_macros();

    // Gate 2: post-decryption MIME policy check on decrypted package bytes so an
    // encrypted `.docm` renamed `.docx` can never smuggle `word/vbaProject.bin` past policy.
    if is_encrypted_ooxml {
      enforce_text_doc_mime_policy(
        ooxml_bytes,
        filename,
        declared_mime,
        mime_policy,
        is_macro,
        package_flavor.is_template(),
      )?;
    } else if is_macro {
      // Defense in depth: re-verify strict Allow whenever content inspection found VBA/macro flavor.
      enforce_text_doc_mime_policy(
        ooxml_bytes,
        filename,
        declared_mime,
        mime_policy,
        true,
        package_flavor.is_template(),
      )?;
    }

    let doc = read_shared_ooxml_bounded(ooxml_bytes, None, SharedOfficeLimits::IMPORT).map_err(map_import_error)?;

    // Gate 3 (authoritative post-parse): catch arbitrary-named `rt::VBA_PROJECT`
    // targets loaded by `craft_docx` into `doc.passthrough["word/vbaProject.bin"]`.
    let parsed_has_vba = doc.passthrough.contains_key("word/vbaProject.bin")
      || doc.passthrough.contains_key("wordcraft:vbaProject.related");
    if parsed_has_vba {
      package_flavor = match package_flavor {
        TextDocPackageFlavor::Docx => TextDocPackageFlavor::Docm,
        TextDocPackageFlavor::Dotx => TextDocPackageFlavor::Dotm,
        other => other,
      };
      enforce_text_doc_mime_policy(
        ooxml_bytes,
        filename,
        declared_mime,
        mime_policy,
        true,
        package_flavor.is_template(),
      )?;
    }

    // Authoritatively cross-check `w:writeProtection` and `digital-signature` on
    // `craft_docx`-resolved `passthrough` entries (handling non-default `rt::SETTINGS`
    // paths and non-`w:` XML prefixes without comment false positives).
    let (settings_write_prot, settings_mail_merge) = doc
      .passthrough
      .get("wordcraft:settings.orig")
      .and_then(|raw| inspect_settings_xml_flags(raw))
      .unwrap_or((false, false));
    let passthrough_signed = doc.passthrough.get("wordcraft:unmodelled.roots").is_some_and(|raw| {
      let lower = String::from_utf8_lossy(raw).to_ascii_lowercase();
      lower.contains("digital-signature") || lower.contains("_xmlsignatures/")
    });

    let protected_flags = TextDocProtectedFlags {
      signed: inspection.has_digital_signature || passthrough_signed,
      write_protected: inspection.has_write_protection || settings_write_prot,
      edit_restriction: doc
        .settings
        .protection
        .as_deref()
        .and_then(TextDocEditProtection::from_ooxml),
      protect_formatting: doc.settings.protect_formatting,
      has_password_hash: settings_has_password_hash(&doc.settings.protect_hash),
    };
    let diagnostics = TextDocImportDiagnostics {
      has_mail_merge: inspection.has_mail_merge
        || settings_mail_merge
        || doc.passthrough.contains_key("wordcraft:settings.mailMerge.rels"),
      remove_personal_info: doc.settings.remove_personal_info,
      remove_date_time: doc.settings.remove_date_time,
      was_encrypted: is_encrypted_ooxml,
      converted_from_format: None,
    };
    let title = derive_text_doc_title(explicit_title, &doc.core.title, filename, detected_format);
    let seeded_yjs = seed_text_doc_yjs(&doc)?;

    return Ok(PreparedTextDocImport {
      title,
      stored_package_bytes: ooxml_bytes.to_vec(),
      source_format: package_flavor.as_str().to_string(),
      package_flavor,
      protected_flags,
      diagnostics,
      document: doc,
      seeded_yjs,
    });
  }

  // Non-OOXML Office formats (`.doc`, `.odt`, `.fodt`, `.rtf`) are decoded via
  // vendored `craft-*` into `craft_wordmodel::Document` and written to a clean
  // canonical `.docx` package.
  let was_encrypted = match detected_format {
    TextDocImportFormat::Odt => craft_odf::text::is_encrypted(bytes),
    TextDocImportFormat::Doc => craft_doc_binary::is_encrypted(bytes),
    _ => false,
  };
  let office_fmt = match detected_format {
    TextDocImportFormat::Doc => OfficeImportFormat::Doc,
    TextDocImportFormat::Odt => OfficeImportFormat::Odt,
    TextDocImportFormat::Fodt => OfficeImportFormat::Fodt,
    TextDocImportFormat::Rtf => OfficeImportFormat::Rtf,
    _ => return Err(TextDocImportError::Invalid),
  };

  let mut doc =
    decode_shared_office_model(bytes, office_fmt, password, SharedOfficeLimits::IMPORT).map_err(map_import_error)?;
  let title = derive_text_doc_title(explicit_title, &doc.core.title, filename, detected_format);
  doc.core.title = title.clone();
  doc.ensure_nonempty();

  let docx_bytes = craft_docx::write_as_with_options(
    &doc,
    Flavor::Document,
    WriteOptions {
      discard_unusable_mail_merge: true,
    },
  )
  .map_err(|e| TextDocImportError::Conversion(e.to_string()))?;
  if docx_bytes.is_empty() || (docx_bytes.len() as u64) > TEXT_DOC_MAX_PACKAGE_BYTES {
    return Err(TextDocImportError::TooLarge);
  }

  let protected_flags = TextDocProtectedFlags {
    signed: false,
    write_protected: false,
    edit_restriction: doc
      .settings
      .protection
      .as_deref()
      .and_then(TextDocEditProtection::from_ooxml),
    protect_formatting: doc.settings.protect_formatting,
    has_password_hash: settings_has_password_hash(&doc.settings.protect_hash),
  };
  let diagnostics = TextDocImportDiagnostics {
    has_mail_merge: false,
    remove_personal_info: doc.settings.remove_personal_info,
    remove_date_time: doc.settings.remove_date_time,
    was_encrypted,
    converted_from_format: Some(detected_format.as_str().to_string()),
  };
  let seeded_yjs = seed_text_doc_yjs(&doc)?;

  Ok(PreparedTextDocImport {
    title,
    stored_package_bytes: docx_bytes,
    source_format: detected_format.as_str().to_string(),
    package_flavor: TextDocPackageFlavor::Docx,
    protected_flags,
    diagnostics,
    document: doc,
    seeded_yjs,
  })
}

/// Returns `true` when `protect_hash` carries an actual OOXML password hash
/// attribute (`w:hashValue` or `w:hash`), matching `craft_docx::check_protection_password`.
pub(crate) fn settings_has_password_hash(protect_hash: &[(String, String)]) -> bool {
  protect_hash
    .iter()
    .any(|(k, v)| matches!(k.as_str(), "w:hashValue" | "w:hash") && !v.trim().is_empty())
}

/// Returns `true` when any paragraph in `doc` carries `CommentStart`/`CommentEnd` anchors.
pub(crate) fn doc_has_comment_anchors(doc: &Document) -> bool {
  fn blocks_have_anchors(blocks: &[Arc<Block>]) -> bool {
    blocks.iter().any(|block| match block.as_ref() {
      Block::Para(p) => p
        .objects
        .iter()
        .any(|o| matches!(o, InlineObject::CommentStart { .. } | InlineObject::CommentEnd { .. })),
      Block::Table(t) => t
        .rows
        .iter()
        .any(|r| r.cells.iter().any(|c| blocks_have_anchors(&c.blocks))),
    })
  }
  blocks_have_anchors(&doc.body) || doc.parts.values().any(|p| blocks_have_anchors(&p.blocks))
}

/// Normalize a locale tag into a BCP-47 proofing language (`de-DE`, `fr-FR`,
/// `es-ES`, `en-US`, `zh-Hans-CN`, etc.) and determine whether US Letter (`en-US`)
/// or ISO A4 (`de`/`fr`/`es`/metric) defaults apply.
pub(crate) fn resolve_blank_locale_defaults(locale: Option<&str>) -> (String, bool) {
  let raw = locale.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("en-US");
  let normalized = raw.replace('_', "-");
  let lower = normalized.to_ascii_lowercase();
  let bcp47 = match lower.as_str() {
    "de" => "de-DE".to_string(),
    "fr" => "fr-FR".to_string(),
    "es" => "es-ES".to_string(),
    "en" => "en-US".to_string(),
    _ => {
      let mut parts = normalized.split('-').filter(|p| !p.is_empty());
      let mut formatted = Vec::new();
      if let Some(lang) = parts.next() {
        formatted.push(lang.to_ascii_lowercase());
      }
      for subtag in parts {
        if subtag.len() == 4 && subtag.bytes().all(|b| b.is_ascii_alphabetic()) {
          // ISO 15924 script subtag (e.g. `Hans`, `Latn`): TitleCase.
          let mut chars = subtag.chars();
          let mut s = String::with_capacity(4);
          if let Some(first) = chars.next() {
            s.push(first.to_ascii_uppercase());
          }
          for ch in chars {
            s.push(ch.to_ascii_lowercase());
          }
          formatted.push(s);
        } else if (subtag.len() == 2 && subtag.bytes().all(|b| b.is_ascii_alphabetic()))
          || (subtag.len() == 3 && subtag.bytes().all(|b| b.is_ascii_digit()))
        {
          // ISO 3166-1 / UN M.49 region subtag: UPPERCASE.
          formatted.push(subtag.to_ascii_uppercase());
        } else {
          formatted.push(subtag.to_ascii_lowercase());
        }
      }
      if formatted.is_empty() {
        "en-US".to_string()
      } else {
        formatted.join("-")
      }
    }
  };
  let bcp47_lower = bcp47.to_ascii_lowercase();
  let use_us_letter = bcp47_lower == "en-us" || bcp47_lower.starts_with("en-us-");
  (bcp47, use_us_letter)
}

/// Build a clean blank [`craft_wordmodel::Document`] honoring actor/workspace
/// locale (A4 `210×297 mm` + `2.5 cm` margins for `de`/`fr`/`es`/metric;
/// US Letter `8.5×11 in` + `1 in` margins for `en-US`), active Server Document
/// Branding fonts, and locale BCP-47 proofing language.
pub fn build_blank_text_document(
  title: &str,
  locale: Option<&str>,
  body_font: Option<&str>,
  heading_font: Option<&str>,
) -> Document {
  let (bcp47_lang, use_us_letter) = resolve_blank_locale_defaults(locale);
  let (body_family, heading_family) = resolve_server_document_fonts(body_font, heading_font);

  let mut doc = Document::new();
  doc.core.title = title.trim().to_string();
  doc.settings.minor_font = body_family.clone();
  doc.settings.major_font = heading_family;

  let mut section = SectionProps::default();
  if use_us_letter {
    // US Letter: 8.5 x 11 in (612 x 792 pt), 1 in (72 pt) margins.
    section.page_w = 612.0;
    section.page_h = 792.0;
    section.margin_top = 72.0;
    section.margin_bottom = 72.0;
    section.margin_left = 72.0;
    section.margin_right = 72.0;
  } else {
    // ISO A4: 210 x 297 mm (595.28 x 841.89 pt), 2.5 cm (70.87 pt) margins.
    section.page_w = 595.28;
    section.page_h = 841.89;
    section.margin_top = 70.87;
    section.margin_bottom = 70.87;
    section.margin_left = 70.87;
    section.margin_right = 70.87;
  }
  doc.last_section = section;

  let styles = Arc::make_mut(&mut doc.styles);
  styles.default_chr.font = Some(body_family);
  styles.default_chr.lang = Some(bcp47_lang);

  doc.ensure_nonempty();
  doc
}

/// Remove all comment definitions, comment parts, and `CommentStart` /
/// `CommentEnd` inline anchors from `doc` cleanly while keeping `Paragraph`
/// text, runs, and remaining inline objects synchronized.
pub fn strip_document_comments(doc: &mut Document) {
  doc.comments.clear();
  doc.parts.retain(|_, part| part.kind != PartKind::Comment);
  strip_comments_from_blocks(&mut doc.body);
  for part in doc.parts.values_mut() {
    strip_comments_from_blocks(&mut part.blocks);
  }
}

fn strip_comments_from_blocks(blocks: &mut [Arc<Block>]) {
  for block in blocks.iter_mut() {
    match Arc::make_mut(block) {
      Block::Para(para) => strip_comments_from_paragraph(para),
      Block::Table(table) => {
        for row in &mut table.rows {
          for cell in &mut row.cells {
            strip_comments_from_blocks(&mut cell.blocks);
          }
        }
      }
    }
  }
}

fn strip_comments_from_paragraph(para: &mut Paragraph) {
  if !para
    .objects
    .iter()
    .any(|obj| matches!(obj, InlineObject::CommentStart { .. } | InlineObject::CommentEnd { .. }))
  {
    return;
  }
  let mut remove_offsets = Vec::new();
  let mut obj_idx = 0usize;
  for (byte_idx, ch) in para.text.char_indices() {
    if ch == OBJ {
      if let Some(obj) = para.objects.get(obj_idx)
        && matches!(obj, InlineObject::CommentStart { .. } | InlineObject::CommentEnd { .. })
      {
        remove_offsets.push(byte_idx);
      }
      obj_idx += 1;
    }
  }
  for off in remove_offsets.into_iter().rev() {
    let _ = para.delete(off, off + OBJ.len_utf8());
  }
}

/// Remove `_xmlsignatures/*` parts, `digital-signature` package relationships,
/// and the full transitive closure of any signature-related parts from
/// `doc.passthrough` (`wordcraft:unmodelled.roots`, `wordcraft:embedded.parts`,
/// `wordcraft:vbaProject.related`, and raw part entries) so an `"Edit copy"`
/// produces a completely unsigned `.docx`.
pub fn strip_digital_signatures(doc: &mut Document) {
  const UNMODELLED_ROOTS: &str = "wordcraft:unmodelled.roots";
  const EMBEDDED_PARTS: &str = "wordcraft:embedded.parts";
  const VBA_RELATED: &str = "wordcraft:vbaProject.related";

  let is_sig_path = |path: &str| {
    let normalized = path.replace('\\', "/");
    let lower = normalized.trim_start_matches('/').to_ascii_lowercase();
    lower.starts_with("_xmlsignatures/")
  };
  let is_sig_rel = |kind: &str| {
    let lower = kind.to_ascii_lowercase();
    lower.contains("digital-signature") || lower.contains("vbaprojectsignature")
  };

  // 1. Seed removed parts from `UNMODELLED_ROOTS`, `EMBEDDED_PARTS`, and raw keys.
  let mut removed_parts = std::collections::HashSet::<String>::new();
  for key in doc.passthrough.keys() {
    if is_sig_path(key) {
      removed_parts.insert(key.clone());
    }
  }

  let mut kept_unmodelled = String::new();
  if let Some(raw_roots) = doc.passthrough.get(UNMODELLED_ROOTS).cloned() {
    for line in String::from_utf8_lossy(&raw_roots).lines() {
      let fields: Vec<&str> = line.split('\t').collect();
      if let [_, kind, target] = fields.as_slice()
        && (is_sig_rel(kind) || is_sig_path(target))
      {
        removed_parts.insert((*target).to_string());
        continue;
      }
      if !line.is_empty() {
        kept_unmodelled.push_str(line);
        kept_unmodelled.push('\n');
      }
    }
    if kept_unmodelled.is_empty() {
      doc.passthrough.remove(UNMODELLED_ROOTS);
    } else {
      doc
        .passthrough
        .insert(UNMODELLED_ROOTS.into(), Arc::new(kept_unmodelled.into_bytes()));
    }
  }

  // 2. Parse `EMBEDDED_PARTS` and compute full transitive closure over `R` edges
  //    (handles signature origins placed outside `_xmlsignatures/` and respects
  //    `EmbeddedManifest::to_bytes()` writing all `P` lines before `R` lines).
  if let Some(raw_manifest) = doc.passthrough.get(EMBEDDED_PARTS).cloned() {
    let text = String::from_utf8_lossy(&raw_manifest);
    let lines: Vec<&str> = text.lines().collect();
    let mut adj: std::collections::HashMap<&str, Vec<&str>> = std::collections::HashMap::new();
    for line in &lines {
      let fields: Vec<&str> = line.split('\t').collect();
      if let ["R", part, _, kind, target, mode] = fields.as_slice() {
        if *mode == "I" {
          adj.entry(*part).or_default().push(*target);
        }
        if is_sig_rel(kind) || is_sig_path(part) || is_sig_path(target) {
          if is_sig_path(part) {
            removed_parts.insert((*part).to_string());
          }
          if *mode == "I" {
            removed_parts.insert((*target).to_string());
          }
        }
      }
    }
    let mut queue: std::collections::VecDeque<String> = removed_parts.iter().cloned().collect();
    while let Some(curr) = queue.pop_front() {
      if let Some(nexts) = adj.get(curr.as_str()) {
        for next in nexts {
          if removed_parts.insert((*next).to_string()) {
            queue.push_back((*next).to_string());
          }
        }
      }
    }

    let mut kept_lines = String::new();
    for line in lines {
      let fields: Vec<&str> = line.split('\t').collect();
      let drop_line = match fields.as_slice() {
        ["P", part, _] => is_sig_path(part) || removed_parts.contains(*part),
        ["R", part, _, kind, target, _] => {
          is_sig_path(part)
            || removed_parts.contains(*part)
            || is_sig_rel(kind)
            || is_sig_path(target)
            || removed_parts.contains(*target)
        }
        _ => false,
      };
      if !drop_line && !line.is_empty() {
        kept_lines.push_str(line);
        kept_lines.push('\n');
      }
    }
    if kept_lines.is_empty() {
      doc.passthrough.remove(EMBEDDED_PARTS);
    } else {
      doc
        .passthrough
        .insert(EMBEDDED_PARTS.into(), Arc::new(kept_lines.into_bytes()));
    }
  }

  // 3. Also prune any digital-signature entries in `wordcraft:vbaProject.related`
  //    (3-column TSV format: `relationship_type\tpart_name\tcontent_type`).
  if let Some(raw_vba) = doc.passthrough.get(VBA_RELATED).cloned() {
    let mut kept = String::new();
    for line in String::from_utf8_lossy(&raw_vba).lines() {
      let fields: Vec<&str> = line.split('\t').collect();
      let drop_line = match fields.as_slice() {
        [kind, path, ct] => {
          let is_sig = is_sig_rel(kind)
            || ct.to_ascii_lowercase().contains("vbaprojectsignature")
            || is_sig_path(path)
            || removed_parts.contains(*path);
          if is_sig {
            removed_parts.insert((*path).to_string());
          }
          is_sig
        }
        _ => false,
      };
      if !drop_line && !line.is_empty() {
        kept.push_str(line);
        kept.push('\n');
      }
    }
    if kept.is_empty() {
      doc.passthrough.remove(VBA_RELATED);
    } else {
      doc.passthrough.insert(VBA_RELATED.into(), Arc::new(kept.into_bytes()));
    }
  }

  doc
    .passthrough
    .retain(|key, _| !is_sig_path(key) && !removed_parts.contains(key));
}

/// Strip digital signatures, `w:writeProtection`, and `w:documentProtection`
/// from `doc` for `"Edit copy"` or clean template instantiation.
pub fn strip_all_protection(doc: &mut Document) {
  strip_digital_signatures(doc);
  let _ = craft_docx::strip_write_protection(doc);
  doc.settings.protection = None;
  doc.settings.protect_formatting = false;
  doc.settings.protect_hash.clear();
}

/// Reset `CoreProps` for clean `.dotx` / workspace template instantiation,
/// preserving only the requested target document title.
pub fn reset_core_props_for_instantiation(doc: &mut Document, target_title: &str) {
  doc.core = CoreProps::default();
  doc.core.title = target_title.trim().to_string();
}

/// Build a minimal Yjs v1 delta over `current_yjs` clearing `protection`,
/// `protectFormatting`, and `protectHash` inside `myoxus:word-doc.meta.settings`.
pub fn clear_yjs_protection_settings(current_yjs: &[u8]) -> Result<Vec<u8>, TextDocImportError> {
  let ydoc = Doc::with_options(Options {
    offset_kind: OffsetKind::Utf16,
    ..Default::default()
  });
  if !current_yjs.is_empty() {
    let update = Update::decode_v1_with_limits(current_yjs, &DecodeLimits::default().with_reject_trailing_bytes(true))
      .map_err(|e| TextDocImportError::Conversion(format!("invalid current word Yjs: {e}")))?;
    let mut txn = ydoc.transact_mut();
    txn
      .apply_update(update)
      .map_err(|e| TextDocImportError::Conversion(format!("failed to apply current word Yjs: {e}")))?;
  }

  let before_sv = ydoc.transact().state_vector();
  let mut changed = false;
  {
    let mut txn = ydoc.transact_mut();
    let Some(root) = txn.get_map(WORD_DOC_ROOT_KEY) else {
      return Err(TextDocImportError::Conversion("missing myoxus:word-doc root".into()));
    };
    let Some(Out::YMap(meta_map)) = root.get(&txn, root_keys::META) else {
      return Err(TextDocImportError::Conversion(
        "missing myoxus:word-doc meta map".into(),
      ));
    };
    if let Some(settings_out) = meta_map.get(&txn, meta_keys::SETTINGS) {
      let mut settings_json = yjs_out_to_json_value(settings_out, &txn);
      if let Some(obj) = settings_json.as_object_mut() {
        changed |= obj.remove("protection").is_some_and(|v| !v.is_null());
        changed |= obj
          .remove("protectFormatting")
          .is_some_and(|v| v.as_bool() != Some(false) && !v.is_null());
        changed |= obj
          .remove("protectHash")
          .is_some_and(|v| !v.is_null() && !v.as_array().is_some_and(Vec::is_empty));
      }
      if changed {
        let any = json_to_yrs_any(&settings_json)
          .map_err(|e| TextDocImportError::Conversion(format!("failed to encode unlocked settings: {e}")))?;
        meta_map.insert(&mut txn, meta_keys::SETTINGS, any);
      }
    }
  }
  if !changed {
    return Ok(Vec::new());
  }
  let delta = ydoc.transact().encode_diff_v1(&before_sv);
  Ok(delta)
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::mime_policy::MimeValidationMode;
  use std::io::Write;

  fn strict_default_policy() -> MimePolicyConfig {
    MimePolicyConfig {
      allowlist: vec![
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document".into(),
        "application/vnd.openxmlformats-officedocument.wordprocessingml.template".into(),
        "application/msword".into(),
        "application/vnd.oasis.opendocument.text".into(),
        "application/vnd.oasis.opendocument.text-flat-xml".into(),
        "application/rtf".into(),
        "text/rtf".into(),
      ],
      blocklist: vec![],
      mode: MimeValidationMode::Strict,
    }
  }

  fn warn_default_policy() -> MimePolicyConfig {
    MimePolicyConfig {
      mode: MimeValidationMode::Warn,
      ..strict_default_policy()
    }
  }

  fn make_sample_docx(flavor: Flavor) -> Vec<u8> {
    let mut doc = build_blank_text_document("Quarterly Report", Some("de-DE"), Some("Inter"), Some("Inter"));
    doc.body = vec![craft_wordmodel::para_block(Paragraph::with_text(
      "Hello WordCraft Studio",
      Default::default(),
    ))];
    craft_docx::write_as_with_options(&doc, flavor, WriteOptions::default()).expect("write sample docx")
  }

  fn inject_zip_entries(docx_bytes: &[u8], extras: &[(&str, &[u8])]) -> Vec<u8> {
    let mut src = zip::ZipArchive::new(std::io::Cursor::new(docx_bytes)).expect("open zip");
    let mut out = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default();
    let replace_names: std::collections::HashSet<&str> = extras.iter().map(|(n, _)| *n).collect();
    for i in 0..src.len() {
      let mut entry = src.by_index(i).expect("entry");
      let name = entry.name().expect("entry name").into_owned();
      if replace_names.contains(name.as_str()) {
        continue;
      }
      let mut buf = Vec::new();
      std::io::Read::read_to_end(&mut entry, &mut buf).expect("read");
      out.start_file(&name, opts).expect("start");
      out.write_all(&buf).expect("write");
    }
    for (name, body) in extras {
      out.start_file(*name, opts).expect("start extra");
      out.write_all(body).expect("write extra");
    }
    out.finish().expect("finish").into_inner()
  }

  #[test]
  fn blank_document_uses_locale_paper_size_margins_and_branding_font() {
    let de = build_blank_text_document("Bericht", Some("de"), Some("Source Serif 4"), Some("Inter"));
    assert_eq!(de.core.title, "Bericht");
    assert!((de.last_section.page_w - 595.28).abs() < 0.01);
    assert!((de.last_section.page_h - 841.89).abs() < 0.01);
    assert!((de.last_section.margin_left - 70.87).abs() < 0.01);
    assert_eq!(de.settings.minor_font, "Source Serif 4");
    assert_eq!(de.settings.major_font, "Inter");
    assert_eq!(de.styles.default_chr.lang.as_deref(), Some("de-DE"));

    let us = build_blank_text_document("Report", Some("en-US"), None, None);
    assert!((us.last_section.page_w - 612.0).abs() < 0.01);
    assert!((us.last_section.page_h - 792.0).abs() < 0.01);
    assert!((us.last_section.margin_left - 72.0).abs() < 0.01);
    assert_eq!(us.settings.minor_font, "Inter");
    assert_eq!(us.styles.default_chr.lang.as_deref(), Some("en-US"));
  }

  #[test]
  fn macro_enabled_and_encrypted_smuggled_docm_rejected_even_in_warn_mode() {
    let docm_raw = make_sample_docx(Flavor::MacroDocument);
    let docm_with_vba = inject_zip_entries(&docm_raw, &[("word/vbaProject.bin", b"FAKE_VBA")]);

    // Default warn-mode policy MUST reject macro packages (requires strict Allow).
    let warn_policy = warn_default_policy();
    let err = prepare_text_doc_import(&docm_with_vba, "macros.docm", "", None, None, &warn_policy)
      .err()
      .expect("macro package must be rejected in warn mode");
    assert!(matches!(err, TextDocImportError::MacroNotAllowed(_)));

    // Encrypted .docm renamed to .docx MUST be caught AFTER decryption and rejected.
    let encrypted_smuggled =
      craft_docx::encrypt_with_spin_count(&docm_with_vba, "secret123", 100).expect("encrypt docm");
    let smuggled_err = prepare_text_doc_import(
      &encrypted_smuggled,
      "innocent.docx",
      "",
      None,
      Some("secret123"),
      &warn_policy,
    )
    .err()
    .expect("encrypted smuggled docm must be rejected after decryption");
    assert!(matches!(smuggled_err, TextDocImportError::MacroNotAllowed(_)));

    // When admin explicitly allowlists macroEnabled.12, both plain and encrypted succeed.
    let mut allowed = strict_default_policy();
    allowed
      .allowlist
      .push("application/vnd.ms-word.document.macroEnabled.12".into());
    let ok = prepare_text_doc_import(
      &encrypted_smuggled,
      "innocent.docx",
      "",
      None,
      Some("secret123"),
      &allowed,
    )
    .expect("explicitly allowlisted encrypted docm succeeds");
    assert_eq!(ok.package_flavor, TextDocPackageFlavor::Docm);
    assert!(ok.diagnostics.was_encrypted);
  }

  #[test]
  fn encrypted_docx_enforces_password_required_and_wrong_password() {
    let plain = make_sample_docx(Flavor::Document);
    let enc = craft_docx::encrypt_with_spin_count(&plain, "topsecret", 100).expect("encrypt");
    let policy = strict_default_policy();

    let missing = prepare_text_doc_import(&enc, "locked.docx", "", None, None, &policy)
      .err()
      .expect("missing password");
    assert!(matches!(missing, TextDocImportError::PasswordRequired));

    let wrong = prepare_text_doc_import(&enc, "locked.docx", "", None, Some("nope"), &policy)
      .err()
      .expect("wrong password");
    assert!(matches!(wrong, TextDocImportError::InvalidPassword));

    let ok = prepare_text_doc_import(&enc, "locked.docx", "", None, Some("topsecret"), &policy)
      .expect("correct password decrypts cleanly");
    assert_eq!(ok.package_flavor, TextDocPackageFlavor::Docx);
    assert!(ok.diagnostics.was_encrypted);
  }

  #[test]
  fn detects_signatures_write_protection_and_strips_cleanly_for_edit_copy() {
    let mut doc = build_blank_text_document("Signed Contract", Some("en-US"), None, None);
    doc.settings.protection = Some("readOnly".into());
    doc.settings.protect_formatting = true;
    doc.settings.protect_hash = craft_docx::protection_hash("unlock-pass", 100).expect("hash");
    let comment_part = craft_wordmodel::Part {
      kind: PartKind::Comment,
      blocks: vec![craft_wordmodel::para_block(Paragraph::with_text(
        "Review comment",
        Default::default(),
      ))],
      body: Default::default(),
    };
    doc.parts.insert(10, comment_part);
    doc.comments.insert(
      1,
      craft_wordmodel::Comment {
        author: "Alice".into(),
        initials: "A".into(),
        date: "2026-12-31T00:00:00Z".into(),
        part: 10,
        parent: None,
        resolved: false,
        durable_id: None,
        date_utc: None,
      },
    );
    let mut para = Paragraph::with_text("Signed body", Default::default());
    para.text.insert(0, OBJ);
    para.runs.insert(
      0,
      craft_wordmodel::Run {
        len: OBJ.len_utf8(),
        props: Default::default(),
      },
    );
    para.objects.push(InlineObject::CommentStart { id: 1 });
    doc.body = vec![craft_wordmodel::para_block(para)];

    let base_bytes = craft_docx::write_as_with_options(&doc, Flavor::Document, WriteOptions::default()).expect("write");
    let signed_bytes = inject_zip_entries(
      &base_bytes,
      &[
        (
          "_rels/.rels",
          br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/package/2006/relationships/digital-signature/origin" Target="_xmlsignatures/origin.sigs"/>
</Relationships>"#,
        ),
        ("_xmlsignatures/origin.sigs", b""),
        ("_xmlsignatures/sig1.xml", b"<Signature/>"),
      ],
    );

    let policy = strict_default_policy();
    let prepared = prepare_text_doc_import(&signed_bytes, "signed.docx", "", None, None, &policy).expect("import");
    assert!(prepared.protected_flags.signed);
    assert_eq!(
      prepared.protected_flags.edit_restriction,
      Some(TextDocEditProtection::ReadOnly)
    );
    assert!(prepared.protected_flags.protect_formatting);
    assert!(prepared.protected_flags.has_password_hash);

    // Strip protection + comments (as Edit Copy does) and verify clean re-import.
    let mut copy_doc = prepared.document;
    strip_all_protection(&mut copy_doc);
    strip_document_comments(&mut copy_doc);
    let clean_bytes =
      craft_docx::write_as_with_options(&copy_doc, Flavor::Document, WriteOptions::default()).expect("write copy");
    let reimported =
      prepare_text_doc_import(&clean_bytes, "copy.docx", "", None, None, &policy).expect("reimport clean copy");
    assert!(reimported.protected_flags.is_empty());
    assert!(reimported.document.comments.is_empty());
    assert_eq!(
      reimported
        .document
        .body
        .first()
        .and_then(|b| match b.as_ref() {
          Block::Para(p) => Some(p.plain_text()),
          _ => None,
        })
        .as_deref(),
      Some("Signed body")
    );
  }

  #[test]
  fn rtf_and_fodt_convert_to_canonical_docx_packages() {
    let policy = strict_default_policy();
    let rtf = br"{\rtf1\ansi Hello from RTF!}";
    let from_rtf =
      prepare_text_doc_import(rtf, "memo.rtf", "application/rtf", None, None, &policy).expect("RTF import succeeds");
    assert_eq!(from_rtf.package_flavor, TextDocPackageFlavor::Docx);
    assert_eq!(from_rtf.source_format, "rtf");
    assert_eq!(from_rtf.diagnostics.converted_from_format.as_deref(), Some("rtf"));
    assert_eq!(from_rtf.title, "memo");
    assert!(from_rtf.stored_package_bytes.starts_with(b"PK\x03\x04"));
  }

  #[test]
  fn rejects_arbitrary_named_vba_rel_oversized_and_duplicate_content_types() {
    let warn_policy = warn_default_policy();
    let base_docx = make_sample_docx(Flavor::Document);

    // 1. Arbitrary-named `rt::VBA_PROJECT` target (`word/macros.bin`) with macro-free
    //    content types must still be caught and rejected in warn mode.
    let smuggled_rel = inject_zip_entries(
      &base_docx,
      &[
        (
          "word/_rels/document.xml.rels",
          br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId99" Type="http://schemas.microsoft.com/office/2006/relationships/vbaProject" Target="macros.bin"/>
</Relationships>"#,
        ),
        ("word/macros.bin", b"FAKE_VBA"),
      ],
    );
    let err = prepare_text_doc_import(&smuggled_rel, "clean.docx", "", None, None, &warn_policy)
      .err()
      .expect("arbitrary-named VBA rel must be rejected");
    assert!(matches!(err, TextDocImportError::MacroNotAllowed(_)));

    // 2. Oversized (>256 KiB) `[Content_Types].xml` must fail closed (never fall through to docx).
    let padded_ct = format!(
      "<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><!-- {} --><Override PartName=\"/word/document.xml\" ContentType=\"application/vnd.ms-word.document.macroEnabled.main+xml\"/></Types>",
      "x".repeat(260 * 1024)
    );
    let oversized_ct = inject_zip_entries(&base_docx, &[("[Content_Types].xml", padded_ct.as_bytes())]);
    assert!(prepare_text_doc_import(&oversized_ct, "padded.docx", "", None, None, &warn_policy).is_err());

    // 3. Duplicate case-variant `[Content_Types].xml` fails closed.
    let mut dup_zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default();
    for (name, body) in [
      (
        "[Content_Types].xml",
        br#"<Types><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#.as_slice(),
      ),
      (
        "[content_types].xml",
        br#"<Types><Override PartName="/word/document.xml" ContentType="application/vnd.ms-word.document.macroEnabled.main+xml"/></Types>"#.as_slice(),
      ),
      ("word/document.xml", b"<w:document/>".as_slice()),
    ] {
      dup_zip.start_file(name, opts).unwrap();
      dup_zip.write_all(body).unwrap();
    }
    let dup_bytes = dup_zip.finish().unwrap().into_inner();
    assert!(prepare_text_doc_import(&dup_bytes, "dup.docx", "", None, None, &warn_policy).is_err());
  }

  #[test]
  fn detects_utf16_content_types_write_protection_transitive_sigs_and_locale_subtags() {
    let policy = strict_default_policy();
    // 1. UTF-16LE `[Content_Types].xml` declaring `.dotx` template main part.
    let dotx = make_sample_docx(Flavor::Template);
    let utf16_str = "<?xml version=\"1.0\" encoding=\"UTF-16\"?><Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/word/document.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.template.main+xml\"/></Types>";
    let mut utf16_bytes = vec![0xFFu8, 0xFE];
    for u in utf16_str.encode_utf16() {
      utf16_bytes.extend_from_slice(&u.to_le_bytes());
    }
    let utf16_dotx = inject_zip_entries(&dotx, &[("[Content_Types].xml", &utf16_bytes)]);
    let prepared = prepare_text_doc_import(&utf16_dotx, "letter.dotx", "", None, None, &policy)
      .expect("UTF-16LE dotx parses cleanly");
    assert_eq!(prepared.package_flavor, TextDocPackageFlavor::Dotx);

    // 2. `w:writeProtection` detected (and XML comment ignored) + stripped cleanly.
    let base_docx = make_sample_docx(Flavor::Document);
    let commented_settings = br#"<?xml version="1.0" encoding="UTF-8"?><w:settings xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><!-- <w:writeProtection w:recommended="1"/> --></w:settings>"#;
    let commented_docx = inject_zip_entries(&base_docx, &[("word/settings.xml", commented_settings)]);
    let c_prep = prepare_text_doc_import(&commented_docx, "comment.docx", "", None, None, &policy).unwrap();
    assert!(!c_prep.protected_flags.write_protected);

    let wp_settings = br#"<?xml version="1.0" encoding="UTF-8"?><w:settings xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:writeProtection w:recommended="1"/></w:settings>"#;
    let wp_docx = inject_zip_entries(&base_docx, &[("word/settings.xml", wp_settings)]);
    let mut wp_prep = prepare_text_doc_import(&wp_docx, "wp.docx", "", None, None, &policy).unwrap();
    assert!(wp_prep.protected_flags.write_protected);
    strip_all_protection(&mut wp_prep.document);
    let wp_stripped_bytes =
      craft_docx::write_as_with_options(&wp_prep.document, Flavor::Document, WriteOptions::default()).unwrap();
    let wp_reimported = prepare_text_doc_import(&wp_stripped_bytes, "wp-clean.docx", "", None, None, &policy).unwrap();
    assert!(!wp_reimported.protected_flags.write_protected);

    // 3. Transitive signature removal outside `_xmlsignatures/` when `P` precedes `R`
    //    plus 3-column `wordcraft:vbaProject.related` signature pruning.
    let mut sig_doc = build_blank_text_document("Sig", Some("en"), None, None);
    sig_doc.passthrough.insert(
      "wordcraft:unmodelled.roots".into(),
      Arc::new(
        b"P\thttp://schemas.openxmlformats.org/package/2006/relationships/digital-signature/origin\tsigs/origin.sigs\n"
          .to_vec(),
      ),
    );
    sig_doc.passthrough.insert(
      "wordcraft:embedded.parts".into(),
      Arc::new(
        b"P\tsigs/sig1.xml\tapplication/xml\nP\tsigs/origin.sigs\tapplication/xml\nR\tsigs/origin.sigs\trId1\thttp://schemas.openxmlformats.org/package/2006/relationships/digital-signature/signature\tsigs/sig1.xml\tI\n"
          .to_vec(),
      ),
    );
    sig_doc.passthrough.insert(
      "wordcraft:vbaProject.related".into(),
      Arc::new(b"http://schemas.microsoft.com/office/2006/relationships/vbaProjectSignature\tword/vbaProjectSignature.bin\tapplication/vnd.ms-office.vbaProjectSignature\n".to_vec()),
    );
    sig_doc
      .passthrough
      .insert("sigs/origin.sigs".into(), Arc::new(b"orig".to_vec()));
    sig_doc
      .passthrough
      .insert("sigs/sig1.xml".into(), Arc::new(b"sig".to_vec()));
    sig_doc
      .passthrough
      .insert("word/vbaProjectSignature.bin".into(), Arc::new(b"vbasig".to_vec()));
    strip_digital_signatures(&mut sig_doc);
    assert!(!sig_doc.passthrough.contains_key("sigs/origin.sigs"));
    assert!(!sig_doc.passthrough.contains_key("sigs/sig1.xml"));
    assert!(!sig_doc.passthrough.contains_key("wordcraft:embedded.parts"));
    assert!(!sig_doc.passthrough.contains_key("word/vbaProjectSignature.bin"));
    assert!(!sig_doc.passthrough.contains_key("wordcraft:vbaProject.related"));

    // 4. `clear_yjs_protection_settings` returns empty Vec (not `[0, 0]`) on unprotected doc.
    let unprotected_yjs = seed_text_doc_yjs(&sig_doc).unwrap();
    let noop_delta = clear_yjs_protection_settings(&unprotected_yjs.initial_yjs_update).unwrap();
    assert!(noop_delta.is_empty());

    // 5. Locale defaults consistency (`"en"` -> Letter, `"zh-hans-cn"` -> `"zh-Hans-CN"` A4).
    assert_eq!(resolve_blank_locale_defaults(Some("en")), ("en-US".into(), true));
    assert_eq!(
      resolve_blank_locale_defaults(Some("zh-hans-cn")),
      ("zh-Hans-CN".into(), false)
    );
  }
}
