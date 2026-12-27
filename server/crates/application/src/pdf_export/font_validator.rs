// SPDX-License-Identifier: AGPL-3.0-or-later
//! Font binary validator for PDF-Export V2 (`P-PDF-TPL-FONT-01-{02,03}`).
//!
//! Sniffs the magic bytes of an uploaded font binary, rejects webfont
//! containers (WOFF/WOFF2), parses the OS/2 + `name` tables via
//! Skrifa, and auto-detects the license from the `name` table (id 13
//! "License Description" + id 14 "License URL").
//!
//! The output is a [`FontMetadata`] consumed by the `uploadPdfFont` GraphQL
//! mutation — it carries the family/style/weight/license fields needed to
//! persist a `pdf_fonts` row.

use myoxus_domain::entities::PdfFontLicense;
use skrifa::FontRef;
use skrifa::raw::{
  ReadError, TableProvider,
  tables::name::{Name, NameId},
  types::Version16Dot16,
};

/// PDF-hotpath font container detected from the file's magic bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FontContainer {
  /// Raw SFNT (TrueType / OpenType). Magic: `0x00010000`, `OTTO`, or `true`.
  Sfnt,
}

impl FontContainer {
  /// Suggested file extension for this container, used when constructing
  /// blob storage keys.
  pub fn extension(self) -> &'static str {
    match self {
      Self::Sfnt => "ttf",
    }
  }
}

/// Successfully validated and parsed font metadata.
#[derive(Debug, Clone)]
pub struct FontMetadata {
  /// Container format detected from the input bytes.
  pub container: FontContainer,
  /// Typographic family name (`name` table id 16, falling back to id 1).
  pub family_name: String,
  /// Typographic subfamily / style (`name` table id 17, falling back to id 2).
  pub style: String,
  /// CSS-style weight in [1, 1000], read from the OS/2 `usWeightClass` field.
  pub weight: u16,
  /// License auto-detected from the `name` table. `None` means no
  /// recognisable hint was found and the admin must pick one explicitly when
  /// approving.
  pub detected_license: Option<PdfFontLicense>,
  /// Raw license-description text (`name` table id 13), if present. Stored
  /// for audit / display purposes.
  pub license_description: Option<String>,
  /// License URL (`name` table id 14), if present.
  pub license_url: Option<String>,
}

/// Reasons a font upload can be rejected.
#[derive(Debug, thiserror::Error)]
pub enum FontValidationError {
  /// The byte slice is empty.
  #[error("empty font binary")]
  Empty,
  /// The leading bytes do not match any supported container.
  #[error("unrecognised font format (magic bytes: {0})")]
  UnknownFormat(String),
  /// Webfont containers are valid for browsers but forbidden in the PDF path.
  #[error("{0} is not supported for PDF export; upload TTF or OTF")]
  UnsupportedWebFont(&'static str),
  /// A required SFNT table is missing or malformed.
  #[error("invalid font binary: {0}")]
  InvalidSfnt(String),
  /// OS/2 weight class was outside the legal CSS range [1, 1000].
  #[error("invalid weight class {0} (must be 1..=1000)")]
  InvalidWeight(u16),
  /// Required `name` table entries (family, style) were absent or empty.
  #[error("font is missing required name table entries: {0}")]
  MissingNameEntries(&'static str),
}

/// Inspect the leading bytes and decide which container format we have.
fn sniff_container(bytes: &[u8]) -> Result<FontContainer, FontValidationError> {
  if bytes.len() < 4 {
    return Err(FontValidationError::UnknownFormat(format!(
      "{} bytes is too short to contain a magic number",
      bytes.len()
    )));
  }
  let magic = &bytes[..4];
  match magic {
    // SFNT (TrueType): version 1.0 stored big-endian.
    [0x00, 0x01, 0x00, 0x00] => Ok(FontContainer::Sfnt),
    // SFNT (TrueType, legacy Apple): "true".
    b"true" => Ok(FontContainer::Sfnt),
    // SFNT (OpenType / CFF): "OTTO".
    b"OTTO" => Ok(FontContainer::Sfnt),
    // SFNT (TrueType collection — not supported, single-font only).
    b"ttcf" => Err(FontValidationError::UnknownFormat(
      "TrueType collections (.ttc) are not supported — upload a single-font file".to_owned(),
    )),
    // WOFF/WOFF2 are browser webfont containers. Typst/PDF hotpath only
    // accepts raw SFNT TTF/OTF bytes so uploads fail before persistence.
    b"wOFF" => Err(FontValidationError::UnsupportedWebFont("WOFF")),
    b"wOF2" => Err(FontValidationError::UnsupportedWebFont("WOFF2")),
    other => {
      let printable: String = other
        .iter()
        .map(|b| {
          if b.is_ascii_graphic() {
            (*b as char).to_string()
          } else {
            format!("\\x{:02X}", b)
          }
        })
        .collect();
      Err(FontValidationError::UnknownFormat(printable))
    }
  }
}

/// Skrifa reads tables lazily. Validate the required face data even when a
/// consumer only needs the names or embedding permissions.
pub(crate) fn checked_face(bytes: &[u8]) -> Result<FontRef<'_>, ReadError> {
  let face = FontRef::new(bytes)?;
  let head = face.head()?;
  face.hhea()?;
  let maxp = face.maxp()?;
  if !(16..=16384).contains(&head.units_per_em())
    || !matches!(head.index_to_loc_format(), 0 | 1)
    || !matches!(
      maxp.version(),
      Version16Dot16::VERSION_0_5 | Version16Dot16::VERSION_1_0
    )
    || maxp.num_glyphs() == 0
  {
    return Err(ReadError::MalformedData("invalid head or maxp table"));
  }
  Ok(face)
}

/// Prefer Windows en-US to the first Unicode or Windows symbol/BMP record.
/// Decode strictly so malformed UTF-16 cannot contribute a license hint.
fn name_table_string(names: &Name<'_>, target_id: NameId) -> Option<String> {
  let data = names.string_data().as_bytes();
  let mut fallback = None;
  for record in names.name_record() {
    if record.name_id() != target_id || !matches!((record.platform_id(), record.encoding_id()), (0, _) | (3, 0 | 1)) {
      continue;
    }
    let english = record.platform_id() == 3 && record.language_id() == 0x0409;
    if (!english && fallback.is_some()) || record.length() == 0 || !record.length().is_multiple_of(2) {
      continue;
    }
    let start = record.string_offset().to_u32() as usize;
    let Some(bytes) = data.get(start..start + usize::from(record.length())) else {
      continue;
    };
    let units = bytes
      .as_chunks::<2>()
      .0
      .iter()
      .map(|pair| u16::from_be_bytes([pair[0], pair[1]]));
    let Ok(text) = char::decode_utf16(units).collect::<Result<String, _>>() else {
      continue;
    };
    if english {
      return Some(text);
    }
    fallback = Some(text);
  }
  fallback
}

/// Match license keywords with case-insensitive substring search. Order
/// matters — more specific identifiers (e.g. "OFL-1.1") take precedence over
/// generic ones ("MIT").
fn detect_license_from_text(text: &str) -> Option<PdfFontLicense> {
  let lower = text.to_lowercase();
  // SIL Open Font License — single most common open-font license.
  if lower.contains("open font license") || lower.contains("ofl-1.1") || lower.contains("ofl 1.1") {
    return Some(PdfFontLicense::Ofl11);
  }
  if lower.contains("apache license") || lower.contains("apache-2.0") || lower.contains("apache 2.0") {
    return Some(PdfFontLicense::Apache20);
  }
  // GPL must be checked before MIT because some licenses include "MIT" in
  // attribution boilerplate but are GPL.
  if lower.contains("gnu general public license") || lower.contains("gpl") {
    return Some(PdfFontLicense::Gpl);
  }
  if lower.contains("mit license") || lower.contains("mit-0") || lower.contains("mit/x11") {
    return Some(PdfFontLicense::Mit);
  }
  None
}

/// Validate raw font bytes uploaded by an admin.
///
/// Performs all checks needed to safely persist a `pdf_fonts` row:
///
/// 1. Empty-input rejection.
/// 2. Container sniffing (TTF/OTF only; WOFF/WOFF2 fail closed).
/// 3. Parsing of OS/2 + `name` tables via Skrifa.
/// 4. License auto-detection from `name` table id 13/14.
pub fn validate_font_bytes(bytes: &[u8]) -> Result<FontMetadata, FontValidationError> {
  if bytes.is_empty() {
    return Err(FontValidationError::Empty);
  }

  let container = sniff_container(bytes)?;
  let face = checked_face(bytes).map_err(|e| FontValidationError::InvalidSfnt(e.to_string()))?;
  let names = face
    .name()
    .map_err(|_| FontValidationError::MissingNameEntries("missing name table"))?;
  // Version 1 inserts language tag records between the name records and their strings.
  if names.version() > 1 || usize::from(names.storage_offset()) < names.lang_tag_record_byte_range().end {
    return Err(FontValidationError::InvalidSfnt("invalid name table".to_owned()));
  }

  // Family: prefer the typographic family name (id 16); fall back to the
  // legacy compatible-family (id 1). One of the two is always populated for
  // any conformant font.
  let family_name = name_table_string(&names, NameId::TYPOGRAPHIC_FAMILY_NAME)
    .or_else(|| name_table_string(&names, NameId::FAMILY_NAME))
    .ok_or(FontValidationError::MissingNameEntries(
      "missing family name (name table id 1 or 16)",
    ))?;

  // Style: prefer typographic subfamily (id 17), fall back to subfamily (id 2).
  let style = name_table_string(&names, NameId::TYPOGRAPHIC_SUBFAMILY_NAME)
    .or_else(|| name_table_string(&names, NameId::SUBFAMILY_NAME))
    .unwrap_or_else(|| "Regular".to_owned());

  let weight = face.os2().map_or(400, |os2| os2.us_weight_class());
  if !(1..=1000).contains(&weight) {
    return Err(FontValidationError::InvalidWeight(weight));
  }

  let license_description = name_table_string(&names, NameId::LICENSE_DESCRIPTION);
  let license_url = name_table_string(&names, NameId::LICENSE_URL);

  let detected_license = license_description
    .as_deref()
    .and_then(detect_license_from_text)
    .or_else(|| license_url.as_deref().and_then(detect_license_from_text));

  Ok(FontMetadata {
    container,
    family_name,
    style,
    weight,
    detected_license,
    license_description,
    license_url,
  })
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn empty_input_is_rejected() {
    let err = validate_font_bytes(&[]).unwrap_err();
    assert!(matches!(err, FontValidationError::Empty), "got: {err:?}");
  }

  #[test]
  fn random_bytes_are_rejected_with_unknown_format() {
    let mut bytes = vec![0u8; 64];
    bytes[0] = 0x42;
    bytes[1] = 0x43;
    bytes[2] = 0x44;
    bytes[3] = 0x45;
    let err = validate_font_bytes(&bytes).unwrap_err();
    assert!(matches!(err, FontValidationError::UnknownFormat(_)), "got: {err:?}");
  }

  #[test]
  fn truncated_input_is_rejected() {
    let err = validate_font_bytes(b"OT").unwrap_err();
    assert!(
      matches!(err, FontValidationError::UnknownFormat(_)),
      "fewer than 4 bytes must fail container sniffing, got: {err:?}"
    );
  }

  #[test]
  fn ttc_collection_rejected_explicitly() {
    let mut bytes = b"ttcf".to_vec();
    bytes.extend_from_slice(&[0u8; 64]);
    let err = validate_font_bytes(&bytes).unwrap_err();
    match err {
      FontValidationError::UnknownFormat(msg) => assert!(
        msg.contains("collection") || msg.contains("ttc"),
        "ttc rejection must mention collections: {msg}"
      ),
      other => panic!("expected UnknownFormat, got: {other:?}"),
    }
  }

  #[test]
  fn woff1_rejected_with_clear_message() {
    let mut bytes = b"wOFF".to_vec();
    bytes.extend_from_slice(&[0u8; 60]);
    let err = validate_font_bytes(&bytes).unwrap_err();
    match err {
      FontValidationError::UnsupportedWebFont(format) => {
        assert_eq!(format, "WOFF");
      }
      other => panic!("expected UnsupportedWebFont for WOFF1, got: {other:?}"),
    }
  }

  #[test]
  fn real_inter_woff2_rejected_with_clear_message() {
    let err = validate_font_bytes(include_bytes!("../../../../static/fonts/inter-regular-latin.woff2")).unwrap_err();
    match err {
      FontValidationError::UnsupportedWebFont(format) => {
        assert_eq!(format, "WOFF2");
        assert!(err.to_string().contains("upload TTF or OTF"));
      }
      other => panic!("expected UnsupportedWebFont for WOFF2, got: {other:?}"),
    }
  }

  #[test]
  fn detect_license_recognises_ofl_keyword() {
    let lic = detect_license_from_text("This font is licensed under the SIL Open Font License, Version 1.1.").unwrap();
    assert!(matches!(lic, PdfFontLicense::Ofl11));
  }

  #[test]
  fn detect_license_recognises_apache_keyword() {
    let lic = detect_license_from_text("Licensed under the Apache License, Version 2.0").unwrap();
    assert!(matches!(lic, PdfFontLicense::Apache20));
  }

  #[test]
  fn detect_license_recognises_mit_keyword() {
    let lic = detect_license_from_text("Released under the MIT License.").unwrap();
    assert!(matches!(lic, PdfFontLicense::Mit));
  }

  #[test]
  fn detect_license_returns_none_for_proprietary_text() {
    assert!(detect_license_from_text("All rights reserved. Commercial license required.").is_none());
  }

  #[test]
  fn typographic_names_weight_and_license_require_a_valid_face() {
    let fixture =
      std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../static/fonts/ibm-plex-mono-semibold-italic.ttf");
    let mut bytes = std::fs::read(fixture).unwrap();
    let metadata = validate_font_bytes(&bytes).unwrap();
    // The legacy name records instead split the face at "SemiBold" / "Italic".
    assert_eq!(metadata.family_name, "IBM Plex Mono");
    assert_eq!(metadata.style, "SemiBold Italic");
    assert_eq!(metadata.weight, 600);
    assert_eq!(metadata.detected_license, Some(PdfFontLicense::Ofl11));
    assert_eq!(metadata.license_url.as_deref(), Some("http://scripts.sil.org/OFL"));

    // Preserve all metadata but corrupt unitsPerEm in the otherwise valid head.
    let head = FontRef::new(&bytes)
      .unwrap()
      .table_directory()
      .table_records()
      .iter()
      .find(|table| table.tag() == skrifa::Tag::new(b"head"))
      .unwrap()
      .offset() as usize;
    bytes[head + 18..head + 20].fill(0);
    assert!(matches!(
      validate_font_bytes(&bytes),
      Err(FontValidationError::InvalidSfnt(_))
    ));
  }
}
