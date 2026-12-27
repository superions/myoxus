//! Format detection and dispatch to the correct parser.
//!
//! The router inspects MIME type (via magic bytes) and filename extension to
//! determine the [`DocumentFormat`], then delegates to the appropriate parser
//! module.

use crate::error::{PipelineError, Result};
use crate::types::{DocumentFormat, ParsedDocument};

/// Detect document format from raw bytes and an optional filename.
///
/// Detection strategy (in order):
/// 1. Container and magic-byte sniffing (`infer`, OLE CFB, ZIP Office layouts,
///    RTF prefix, and Flat ODT XML).
/// 2. Filename extension matching.
/// 3. Valid UTF-8 fallback to [`DocumentFormat::PlainText`], otherwise
///    [`DocumentFormat::Unknown`].
pub fn detect_format(data: &[u8], filename: Option<&str>) -> DocumentFormat {
  let ext_lower = filename
    .and_then(|name| std::path::Path::new(name).extension())
    .and_then(|e| e.to_str())
    .map(str::to_ascii_lowercase);

  // 1a. Direct OLE Compound File Binary (`D0 CF 11 E0 A1 B1 1A E1`) sniffing.
  // `infer::get` does not reliably classify encrypted OOXML `.docx` containers
  // or every legacy `.doc` variant, so inspect the CFB directory before `infer`.
  const OLE_CFB_MAGIC: &[u8; 8] = b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1";
  let is_non_word_office_ext = matches!(
    ext_lower.as_deref(),
    Some("xlsx" | "xlsm" | "xlsb" | "xls" | "pptx" | "pptm" | "potx" | "ppt" | "ods" | "odp" | "odg")
  );
  if data.starts_with(OLE_CFB_MAGIC) {
    if is_non_word_office_ext {
      return DocumentFormat::Unknown;
    }
    #[cfg(feature = "docx")]
    if craft_docx::is_encrypted(data) {
      return DocumentFormat::Docx;
    }
    if ext_lower.as_deref() == Some("docx") {
      return DocumentFormat::Docx;
    }
    #[cfg(feature = "docx")]
    if craft_doc_binary::is_encrypted(data) || has_ole_word_document_stream(data) {
      return DocumentFormat::Doc;
    }
    if ext_lower.as_deref() == Some("doc") {
      return DocumentFormat::Doc;
    }
  }

  // 1b. Magic-byte detection via `infer`.
  if let Some(kind) = infer::get(data) {
    match kind.mime_type() {
      "application/pdf" => return DocumentFormat::Pdf,
      "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => {
        return DocumentFormat::Docx;
      }
      "application/vnd.oasis.opendocument.text" => return DocumentFormat::Odt,
      "application/msword" => {
        if is_non_word_office_ext {
          return DocumentFormat::Unknown;
        }
        #[cfg(feature = "docx")]
        if craft_docx::is_encrypted(data) {
          return DocumentFormat::Docx;
        }
        if ext_lower.as_deref() == Some("docx") {
          return DocumentFormat::Docx;
        }
        return DocumentFormat::Doc;
      }
      "application/zip" => {
        if is_non_word_office_ext {
          return DocumentFormat::Unknown;
        }
        if let Some(zip_format) = sniff_zip_office_format(data) {
          return zip_format;
        }
      }
      "application/rtf" | "text/rtf" => return DocumentFormat::Rtf,
      "text/html" => return DocumentFormat::Html,
      _ => {}
    }
  }

  // Fallback ZIP inspection in case `infer` did not recognize a ZIP container.
  if data.starts_with(b"PK\x03\x04") {
    if is_non_word_office_ext {
      return DocumentFormat::Unknown;
    }
    if let Some(zip_format) = sniff_zip_office_format(data) {
      return zip_format;
    }
  }

  // Direct RTF magic prefix (`{\rtf`) when `infer` does not classify it.
  if data
    .iter()
    .position(|b| !b.is_ascii_whitespace())
    .is_some_and(|start| data[start..].starts_with(br"{\rtf"))
  {
    return DocumentFormat::Rtf;
  }

  // Direct Flat OpenDocument Text XML (`.fodt`) sniffing without extension.
  if is_flat_odt_text_xml(data) {
    return DocumentFormat::Odt;
  }

  // 2. Extension-based detection
  if let Some(ext) = ext_lower.as_deref() {
    return match ext {
      "pdf" => DocumentFormat::Pdf,
      "docx" => DocumentFormat::Docx,
      "doc" => DocumentFormat::Doc,
      "odt" | "fodt" => DocumentFormat::Odt,
      "rtf" => DocumentFormat::Rtf,
      "html" | "htm" => DocumentFormat::Html,
      "md" | "markdown" => DocumentFormat::Markdown,
      "txt" => DocumentFormat::PlainText,
      // Source code extensions
      "rs" => DocumentFormat::SourceCode("rust".into()),
      "js" | "mjs" | "cjs" => DocumentFormat::SourceCode("javascript".into()),
      "ts" | "mts" | "cts" => DocumentFormat::SourceCode("typescript".into()),
      "tsx" => DocumentFormat::SourceCode("tsx".into()),
      "jsx" => DocumentFormat::SourceCode("jsx".into()),
      "py" | "pyi" => DocumentFormat::SourceCode("python".into()),
      "go" => DocumentFormat::SourceCode("go".into()),
      "c" | "h" => DocumentFormat::SourceCode("c".into()),
      "cpp" | "cc" | "cxx" | "hpp" | "hxx" | "hh" => DocumentFormat::SourceCode("cpp".into()),
      "java" => DocumentFormat::SourceCode("java".into()),
      "json" => DocumentFormat::PlainText,
      "yaml" | "yml" => DocumentFormat::PlainText,
      "toml" => DocumentFormat::PlainText,
      "xml" => DocumentFormat::PlainText,
      _ => DocumentFormat::Unknown,
    };
  }

  // 3. Check if it looks like valid UTF-8 text
  if std::str::from_utf8(data).is_ok() {
    return DocumentFormat::PlainText;
  }

  DocumentFormat::Unknown
}

/// Check whether an OLE CFB container carries a root `WordDocument` stream
/// using the bounded `craft-cfb` reader.
#[cfg(feature = "docx")]
fn has_ole_word_document_stream(data: &[u8]) -> bool {
  craft_cfb::CompoundFile::open(data)
    .ok()
    .is_some_and(|comp| comp.has_stream("WordDocument"))
}

#[cfg(feature = "docx")]
fn is_odf_text_mime(mime: &str) -> bool {
  matches!(
    mime.trim(),
    "application/vnd.oasis.opendocument.text" | "application/vnd.oasis.opendocument.text-template"
  )
}

#[cfg(feature = "docx")]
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

#[cfg(feature = "docx")]
fn is_wordprocessingml_main_content_type(xml: &str) -> bool {
  let lower = xml.to_ascii_lowercase();
  lower.contains("application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml")
    || lower.contains("application/vnd.ms-word.document.macroenabled.main+xml")
    || lower.contains("application/vnd.openxmlformats-officedocument.wordprocessingml.template.main+xml")
    || lower.contains("application/vnd.ms-word.template.macroenabledtemplate.main+xml")
}

/// Bounded ZIP inspection for DOCX and ODT packages (supporting deflated
/// `mimetype`, case-insensitive OPC paths, non-default `[Content_Types].xml`
/// WordprocessingML main parts, parsed `META-INF/manifest.xml` root entries,
/// ZIP comments, ZIP64, and up to 20,000 entries when `docx` is enabled).
#[cfg(feature = "docx")]
fn sniff_zip_office_format(data: &[u8]) -> Option<DocumentFormat> {
  use std::io::Read as _;

  craft_odf::zip_guard::check(data, 20_000).ok()?;
  let mut archive = zip::ZipArchive::new(std::io::Cursor::new(data)).ok()?;

  if let Ok(mut entry) = archive.by_name("mimetype") {
    let mut buf = Vec::new();
    let _ = entry.by_ref().take(256).read_to_end(&mut buf);
    let mime = std::str::from_utf8(&buf).unwrap_or("").trim();
    if is_odf_text_mime(mime) {
      return Some(DocumentFormat::Odt);
    }
    // Explicit non-text ODF package (e.g. ODS/ODP/ODG) or other mimetype container — fail closed.
    return None;
  }

  let mut content_types_name: Option<String> = None;
  let mut manifest_name: Option<String> = None;
  for name in archive.file_names().flatten() {
    let normalized = name.replace('\\', "/");
    let trimmed = normalized.trim_start_matches('/');
    if trimmed.eq_ignore_ascii_case("word/document.xml") {
      return Some(DocumentFormat::Docx);
    }
    if content_types_name.is_none() && trimmed.eq_ignore_ascii_case("[content_types].xml") {
      content_types_name = Some(name.into_owned());
    } else if manifest_name.is_none() && trimmed.eq_ignore_ascii_case("meta-inf/manifest.xml") {
      manifest_name = Some(name.into_owned());
    }
  }
  if let Some(ct_name) = content_types_name
    && let Ok(mut entry) = archive.by_name(&ct_name)
  {
    let mut buf = Vec::new();
    let _ = entry.by_ref().take(64 * 1024).read_to_end(&mut buf);
    let xml = decode_xml_bytes_lossy(&buf);
    if is_wordprocessingml_main_content_type(&xml) {
      return Some(DocumentFormat::Docx);
    }
  }
  if let Some(m_name) = manifest_name
    && let Ok(mut manifest_entry) = archive.by_name(&m_name)
  {
    let mut buf = Vec::new();
    let _ = manifest_entry.by_ref().take(1 << 20).read_to_end(&mut buf);
    let manifest = craft_odf::Manifest::parse(&buf);
    if manifest.media_type("/").is_some_and(is_odf_text_mime) {
      return Some(DocumentFormat::Odt);
    }
  }
  None
}

/// Minimal pure-Rust fallback ZIP sniff when compiled without the `docx` feature.
#[cfg(not(feature = "docx"))]
fn sniff_zip_office_format(data: &[u8]) -> Option<DocumentFormat> {
  const ODT_MIME: &[u8] = b"application/vnd.oasis.opendocument.text";
  const MAX_CD_ENTRIES: usize = 2048;

  if data.len() < 22 {
    return None;
  }
  let search_start = data.len().saturating_sub(65_535 + 22);
  let eocd_pos = (search_start..=data.len() - 22).rev().find(|&pos| {
    if &data[pos..pos + 4] != b"PK\x05\x06" {
      return false;
    }
    let comment_len = u16::from_le_bytes([data[pos + 20], data[pos + 21]]) as usize;
    pos + 22 + comment_len == data.len()
  })?;
  let cd_size = u32::from_le_bytes([
    data[eocd_pos + 12],
    data[eocd_pos + 13],
    data[eocd_pos + 14],
    data[eocd_pos + 15],
  ]) as usize;
  let cd_offset = u32::from_le_bytes([
    data[eocd_pos + 16],
    data[eocd_pos + 17],
    data[eocd_pos + 18],
    data[eocd_pos + 19],
  ]) as usize;
  let cd_end = cd_offset.checked_add(cd_size)?;
  if cd_end > data.len() {
    return None;
  }

  let mut cursor = cd_offset;
  let mut entries = 0usize;
  let mut saw_word_document = false;
  let mut stored_mimetype: Option<&[u8]> = None;

  while cursor + 46 <= cd_end && entries < MAX_CD_ENTRIES {
    if &data[cursor..cursor + 4] != b"PK\x01\x02" {
      break;
    }
    let compression = u16::from_le_bytes([data[cursor + 10], data[cursor + 11]]);
    let comp_size = u32::from_le_bytes([
      data[cursor + 20],
      data[cursor + 21],
      data[cursor + 22],
      data[cursor + 23],
    ]) as usize;
    let name_len = u16::from_le_bytes([data[cursor + 28], data[cursor + 29]]) as usize;
    let extra_len = u16::from_le_bytes([data[cursor + 30], data[cursor + 31]]) as usize;
    let comment_len = u16::from_le_bytes([data[cursor + 32], data[cursor + 33]]) as usize;
    let local_off = u32::from_le_bytes([
      data[cursor + 42],
      data[cursor + 43],
      data[cursor + 44],
      data[cursor + 45],
    ]) as usize;
    let name_start = cursor + 46;
    let name_end = name_start.checked_add(name_len)?;
    let next = name_end.checked_add(extra_len)?.checked_add(comment_len)?;
    if next > cd_end {
      break;
    }
    let name = &data[name_start..name_end];
    let trimmed_name = name.strip_prefix(b"/").unwrap_or(name);
    if trimmed_name.eq_ignore_ascii_case(b"word/document.xml") {
      saw_word_document = true;
    } else if name == b"mimetype"
      && compression == 0
      && comp_size <= 256
      && local_off + 30 <= data.len()
      && &data[local_off..local_off + 4] == b"PK\x03\x04"
    {
      let l_name_len = u16::from_le_bytes([data[local_off + 26], data[local_off + 27]]) as usize;
      let l_extra_len = u16::from_le_bytes([data[local_off + 28], data[local_off + 29]]) as usize;
      if let Some(d_start) = local_off
        .checked_add(30)
        .and_then(|v| v.checked_add(l_name_len))
        .and_then(|v| v.checked_add(l_extra_len))
        && let Some(d_end) = d_start.checked_add(comp_size)
        && d_end <= data.len()
      {
        stored_mimetype = Some(data[d_start..d_end].trim_ascii());
      }
    }
    cursor = next;
    entries += 1;
  }

  if saw_word_document {
    return Some(DocumentFormat::Docx);
  }
  if let Some(mime) = stored_mimetype
    && (mime == ODT_MIME || mime == b"application/vnd.oasis.opendocument.text-template")
  {
    return Some(DocumentFormat::Odt);
  }
  None
}

fn skip_xml_doctype(rest: &str) -> Option<&str> {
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

/// Shared bounded prolog-skipping sniff for Flat OpenDocument Text (`.fodt`)
/// XML used by both format detection (`router.rs`) and ODF dispatch (`docx.rs`).
pub(crate) fn is_flat_odt_text_xml(data: &[u8]) -> bool {
  if data.starts_with(b"PK\x03\x04") {
    return false;
  }
  let prefix_len = data.len().min(8192);
  let text = match std::str::from_utf8(&data[..prefix_len]) {
    Ok(text) => text,
    Err(err) => {
      let valid = err.valid_up_to();
      if valid == 0 {
        return false;
      }
      std::str::from_utf8(&data[..valid]).unwrap_or("")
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
      .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"<!doctype"))
    {
      let Some(tail) = skip_xml_doctype(rest) else {
        return false;
      };
      rest = tail;
    } else {
      break;
    }
  }
  fn extract_xml_opening_tag_attrs(after_name: &str) -> Option<&str> {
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

  fn find_xml_open_tag_attr<'a>(attrs: &'a str, target: &str) -> std::result::Result<Option<&'a str>, ()> {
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

  let rest = rest.trim_start();
  let Some(after) = rest.strip_prefix("<office:document") else {
    return false;
  };
  let valid_tag_boundary = after
    .as_bytes()
    .first()
    .is_some_and(|b| b.is_ascii_whitespace() || *b == b'>' || *b == b'/');
  if !valid_tag_boundary {
    return false;
  }
  let Some(attrs) = extract_xml_opening_tag_attrs(after) else {
    return false;
  };
  matches!(
    find_xml_open_tag_attr(attrs, "office:mimetype"),
    Ok(Some(mime))
      if matches!(
        mime.trim(),
        "application/vnd.oasis.opendocument.text" | "application/vnd.oasis.opendocument.text-template"
      )
  )
}

/// Parse a document by detecting its format and dispatching to the appropriate
/// parser.
///
/// # Arguments
/// * `data` — raw document bytes
/// * `filename` — optional original filename (used for format detection and
///   metadata)
pub fn parse(data: &[u8], filename: Option<&str>) -> Result<ParsedDocument> {
  let format = detect_format(data, filename);
  tracing::info!(format = %format, filename = ?filename, "routing document to parser");

  match &format {
    #[cfg(feature = "pdf")]
    DocumentFormat::Pdf => crate::pdf::parse_pdf(data),

    #[cfg(not(feature = "pdf"))]
    DocumentFormat::Pdf => Err(PipelineError::UnsupportedFormat(
      "PDF support requires the 'pdf' feature".into(),
    )),

    #[cfg(feature = "code")]
    DocumentFormat::SourceCode(_) => crate::code::parse_source_code(data, filename.unwrap_or("unknown")),

    #[cfg(not(feature = "code"))]
    DocumentFormat::SourceCode(_) => Err(PipelineError::UnsupportedFormat(
      "source code support requires the 'code' feature".into(),
    )),

    #[cfg(feature = "docx")]
    DocumentFormat::Docx | DocumentFormat::Doc | DocumentFormat::Odt | DocumentFormat::Rtf => {
      crate::docx::parse_office(data, format)
    }

    #[cfg(not(feature = "docx"))]
    DocumentFormat::Docx | DocumentFormat::Doc | DocumentFormat::Odt | DocumentFormat::Rtf => Err(
      PipelineError::UnsupportedFormat("Office document support requires the 'docx' feature".into()),
    ),

    #[cfg(feature = "html")]
    DocumentFormat::Html => crate::html::parse_html(data, None),

    #[cfg(not(feature = "html"))]
    DocumentFormat::Html => Err(PipelineError::UnsupportedFormat(
      "HTML support requires the 'html' feature".into(),
    )),

    DocumentFormat::PlainText | DocumentFormat::Markdown | DocumentFormat::Unknown => {
      parse_plain_text(data, filename, format)
    }
  }
}

/// Fallback parser: treats the input as plain UTF-8 text and produces a single
/// chunk.
fn parse_plain_text(data: &[u8], filename: Option<&str>, format: DocumentFormat) -> Result<ParsedDocument> {
  let text = std::str::from_utf8(data).map_err(|e| PipelineError::ParseError(format!("invalid UTF-8: {e}")))?;

  if text.trim().is_empty() {
    return Err(PipelineError::NoContent);
  }

  let chunk = crate::types::TextChunk {
    content: text.to_string(),
    index: 0,
    start_offset: Some(0),
    end_offset: Some(text.len()),
    token_count: None,
    chunk_type: crate::types::ChunkType::Text,
  };

  Ok(ParsedDocument {
    title: filename.map(String::from),
    text: text.to_string(),
    chunks: vec![chunk],
    metadata: std::collections::HashMap::new(),
    language: None,
    format,
    page_count: None,
  })
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn detect_pdf_by_magic_bytes() {
    // PDF magic bytes: %PDF-
    let data = b"%PDF-1.4 fake content";
    assert_eq!(detect_format(data, None), DocumentFormat::Pdf);
  }

  #[test]
  fn detect_pdf_by_extension() {
    let data = b"not actually pdf bytes";
    assert_eq!(detect_format(data, Some("report.pdf")), DocumentFormat::Pdf);
  }

  #[test]
  fn detect_rust_by_extension() {
    let data = b"fn main() {}";
    assert_eq!(
      detect_format(data, Some("main.rs")),
      DocumentFormat::SourceCode("rust".into())
    );
  }

  #[test]
  fn detect_markdown_by_extension() {
    let data = b"# Hello";
    assert_eq!(detect_format(data, Some("README.md")), DocumentFormat::Markdown);
  }

  #[test]
  fn fallback_utf8_to_plain_text() {
    let data = b"just some text without a filename";
    assert_eq!(detect_format(data, None), DocumentFormat::PlainText);
  }

  #[test]
  fn fallback_binary_to_unknown() {
    let data: &[u8] = &[0xFF, 0xFE, 0x00, 0x01, 0x80, 0x90, 0xA0];
    assert_eq!(detect_format(data, None), DocumentFormat::Unknown);
  }

  #[test]
  fn parse_plain_text_produces_single_chunk() {
    let data = b"Hello, world!";
    let doc = parse(data, Some("hello.txt")).unwrap();
    assert_eq!(doc.format, DocumentFormat::PlainText);
    assert_eq!(doc.chunks.len(), 1);
    assert_eq!(doc.chunks[0].content, "Hello, world!");
    assert_eq!(doc.title, Some("hello.txt".into()));
  }

  #[test]
  fn parse_empty_text_returns_no_content() {
    let data = b"   ";
    let result = parse(data, Some("empty.txt"));
    assert!(matches!(result, Err(PipelineError::NoContent)));
  }

  #[test]
  fn detect_office_formats_by_extension_and_magic() {
    assert_eq!(detect_format(b"stub", Some("legacy.doc")), DocumentFormat::Doc);
    assert_eq!(detect_format(b"stub", Some("report.odt")), DocumentFormat::Odt);
    assert_eq!(detect_format(b"stub", Some("report.fodt")), DocumentFormat::Odt);
    assert_eq!(detect_format(b"stub", Some("memo.rtf")), DocumentFormat::Rtf);
    assert_eq!(
      detect_format(br"{\rtf1\ansi\pard Hello\par}", None),
      DocumentFormat::Rtf
    );
  }

  #[cfg(feature = "docx")]
  #[test]
  fn sniffing_fails_closed_for_non_word_office_containers_and_handles_deflated_odt() {
    use std::io::Write as _;

    let make_zip = |entries: &[(&str, &[u8], zip::CompressionMethod)]| -> Vec<u8> {
      let mut buf = std::io::Cursor::new(Vec::new());
      {
        let mut w = zip::ZipWriter::new(&mut buf);
        for (name, bytes, method) in entries {
          let opt = zip::write::SimpleFileOptions::default().compression_method(*method);
          w.start_file(*name, opt).unwrap();
          w.write_all(bytes).unwrap();
        }
        w.finish().unwrap();
      }
      buf.into_inner()
    };

    // Deflated `.ods` must never be misclassified as ODT.
    let ods = make_zip(&[
      (
        "mimetype",
        b"application/vnd.oasis.opendocument.spreadsheet",
        zip::CompressionMethod::Deflated,
      ),
      (
        "content.xml",
        b"<office:document-content/>",
        zip::CompressionMethod::Deflated,
      ),
    ]);
    assert_eq!(detect_format(&ods, None), DocumentFormat::Unknown);
    assert_eq!(detect_format(&ods, Some("sheet.ods")), DocumentFormat::Unknown);

    // Deflated `.odt` mimetype is still recognized as ODT.
    let odt = make_zip(&[
      (
        "mimetype",
        b"application/vnd.oasis.opendocument.text",
        zip::CompressionMethod::Deflated,
      ),
      (
        "content.xml",
        b"<office:document-content/>",
        zip::CompressionMethod::Deflated,
      ),
    ]);
    assert_eq!(detect_format(&odt, None), DocumentFormat::Odt);

    // ODS without `mimetype` that embeds an ODF text sub-object (`Object 1/`) must fail closed.
    let ods_embedded_text = make_zip(&[
      (
        "META-INF/manifest.xml",
        br#"<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0"><manifest:file-entry manifest:full-path="/" manifest:media-type="application/vnd.oasis.opendocument.spreadsheet"/><manifest:file-entry manifest:full-path="Object 1/" manifest:media-type="application/vnd.oasis.opendocument.text"/></manifest:manifest>"#,
        zip::CompressionMethod::Deflated,
      ),
      ("content.xml", b"<office:document-content/>", zip::CompressionMethod::Deflated),
    ]);
    assert_eq!(detect_format(&ods_embedded_text, None), DocumentFormat::Unknown);

    // Case-insensitive `Word/document.xml` and `[Content_Types].xml` non-default main part detect as DOCX.
    let mixed_docx = make_zip(&[("Word/document.xml", b"<w:document/>", zip::CompressionMethod::Deflated)]);
    assert_eq!(detect_format(&mixed_docx, None), DocumentFormat::Docx);
    let custom_docx = make_zip(&[
      (
        "[Content_Types].xml",
        br#"<Types><Override PartName="/word/document2.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#,
        zip::CompressionMethod::Deflated,
      ),
      ("word/document2.xml", b"<w:document/>", zip::CompressionMethod::Deflated),
    ]);
    assert_eq!(detect_format(&custom_docx, None), DocumentFormat::Docx);

    // Explicit non-Word spreadsheet/presentation extensions fail closed.
    assert_eq!(
      detect_format(b"PK\x03\x04stub", Some("book.xlsx")),
      DocumentFormat::Unknown
    );
    assert_eq!(detect_format(b"stub", Some("deck.pptx")), DocumentFormat::Unknown);
    assert_eq!(detect_format(b"stub", Some("legacy.xls")), DocumentFormat::Unknown);

    // XML comment containing a fake `<office:document ...>` must not trigger FODT detection.
    let fake_fodt = b"<?xml version=\"1.0\"?><!-- <office:document office:mimetype=\"application/vnd.oasis.opendocument.text\"> --><root/>";
    assert_eq!(detect_format(fake_fodt, None), DocumentFormat::PlainText);

    // Quote-safe `.fodt` sniffing and UTF-16 `[Content_Types].xml` detection.
    let fods_spoof = br#"<office:document data-office:mimetype="application/vnd.oasis.opendocument.text" office:mimetype="application/vnd.oasis.opendocument.spreadsheet"><office:body/></office:document>"#;
    assert_eq!(detect_format(fods_spoof, None), DocumentFormat::PlainText);
    let fodt_quoted = br#"<office:document xmlns:x="urn:office:mimetype" x:note="a>b" office:mimetype="application/vnd.oasis.opendocument.text"><office:body/></office:document>"#;
    assert_eq!(detect_format(fodt_quoted, None), DocumentFormat::Odt);

    let utf16_ct_str = r#"<?xml version="1.0" encoding="UTF-16"?><Types><Override PartName="/word/main.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#;
    let mut utf16_ct = vec![0xFFu8, 0xFEu8];
    for unit in utf16_ct_str.encode_utf16() {
      utf16_ct.extend_from_slice(&unit.to_le_bytes());
    }
    let utf16_docx = make_zip(&[
      (
        "[Content_Types].xml",
        utf16_ct.as_slice(),
        zip::CompressionMethod::Deflated,
      ),
      ("word/main.xml", b"<w:document/>", zip::CompressionMethod::Deflated),
    ]);
    assert_eq!(detect_format(&utf16_docx, None), DocumentFormat::Docx);
  }
}
