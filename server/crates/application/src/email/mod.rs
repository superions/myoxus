// SPDX-FileCopyrightText: 2027 Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Hardened `.eml` (RFC 5322 / MIME) and `.msg` (Outlook OLE CFB) e-mail
//! parsing, sanitization, and shared preview/Yjs block mapping.
//!
//! Security & DoS guarantees:
//! - Hard upload size limit ([`MAX_EMAIL_UPLOAD_BYTES`] = 50 MiB).
//! - Hard nesting depth cap for forwarded messages ([`MAX_EMAIL_NESTING_DEPTH`] = 3).
//! - Hard attachment count cap ([`MAX_EMAIL_ATTACHMENTS`] = 50).
//! - External remote `<img src="http(s)://...">` tracking pixels are always
//!   blocked (`remote_images_blocked = true`); only local `cid:` inline images
//!   validated through [`crate::svg_sanitizer::sanitize_svg`] or bounded raster
//!   checks are retained.

pub mod blocks;
pub mod eml;
pub mod msg;
pub mod sanitize;
pub mod service;

use std::path::Path;

use serde::Serialize;
use thiserror::Error;

pub use blocks::{
  EmailBlock, EmailInline, EmailListItem, EmailPreviewAttachment, EmailPreviewDocument, EmailSkippedAttachment,
  EmailUploadedAttachment, EmailYjsBuildInput, build_email_page_yjs, build_email_preview_document,
};
pub use service::{
  EMAIL_DOCUMENT_TYPE_KEY, EmailFromBlobRequest, EmailImportError, EmailImportMode, EmailImportRequest,
  EmailImportService, EmailPreviewRequest, ImportedEmail,
};

use crate::mime_policy::{detect_mime, looks_like_rfc5322_email};

/// Maximum raw `.eml`/`.msg` upload payload size (50 MiB).
pub const MAX_EMAIL_UPLOAD_BYTES: usize = 50 * 1024 * 1024;
/// Maximum cumulative bytes extracted across all attachments and inline images (50 MiB).
pub const MAX_EMAIL_TOTAL_EXTRACTED_BYTES: usize = MAX_EMAIL_UPLOAD_BYTES;
/// Maximum recursion depth for forwarded `message/rfc822` or embedded `.msg` messages.
pub const MAX_EMAIL_NESTING_DEPTH: usize = 3;
/// Maximum total nested forwarded messages processed across all sibling branches.
pub const MAX_EMAIL_TOTAL_NESTED_MESSAGES: usize = 16;
/// Maximum total structured blocks emitted across main and forwarded bodies.
pub const MAX_EMAIL_TOTAL_BLOCKS: usize = 512;
/// Maximum number of extracted file attachments per e-mail.
pub const MAX_EMAIL_ATTACHMENTS: usize = 50;
/// Maximum number of sanitized local `cid:` inline images per e-mail.
pub const MAX_EMAIL_INLINE_IMAGES: usize = 32;
/// Maximum single extracted attachment size (25 MiB).
pub const MAX_EMAIL_SINGLE_ATTACHMENT_BYTES: usize = 25 * 1024 * 1024;
/// Maximum expanded byte size for MS-OXRTFCP compressed RTF bodies (4 MiB).
pub const MAX_EMAIL_RTF_EXPANDED_BYTES: usize = 4 * 1024 * 1024;
/// Maximum byte length of deterministic `extracted_search_text` (64 KiB,
/// matching PostgreSQL `chk_blobs_extracted_search_text_size`).
pub const MAX_EMAIL_SEARCH_TEXT_BYTES: usize = 64 * 1024;

/// Supported e-mail container formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmailFormat {
  Eml,
  Msg,
}

impl EmailFormat {
  #[must_use]
  pub const fn as_str(self) -> &'static str {
    match self {
      Self::Eml => "eml",
      Self::Msg => "msg",
    }
  }

  #[must_use]
  pub const fn mime(self) -> &'static str {
    match self {
      Self::Eml => "message/rfc822",
      Self::Msg => "application/vnd.ms-outlook",
    }
  }
}

/// Normalized e-mail mailbox entry (display name + address).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EmailAddress {
  #[serde(skip_serializing_if = "Option::is_none")]
  pub name: Option<String>,
  pub address: String,
}

impl EmailAddress {
  #[must_use]
  pub fn display(&self) -> String {
    match (&self.name, self.address.is_empty()) {
      (Some(name), false) if !name.eq_ignore_ascii_case(&self.address) => {
        format!("{name} <{}>", self.address)
      }
      (Some(name), _) => name.clone(),
      (None, _) => self.address.clone(),
    }
  }
}

/// Sanitized local `cid:` inline image extracted from an e-mail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmailInlineImage {
  pub content_id: String,
  pub filename: String,
  pub mime: String,
  pub bytes: Vec<u8>,
}

/// Extracted file attachment from an e-mail (evaluated against workspace MIME
/// policy by the import service before persistence).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmailAttachment {
  pub filename: String,
  pub declared_mime: String,
  pub detected_mime: String,
  pub bytes: Vec<u8>,
  pub content_id: Option<String>,
}

/// Non-fatal parsing/sanitization diagnostic warning.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmailWarning {
  pub code: &'static str,
  pub count: usize,
}

/// Canonical parsed & sanitized e-mail representation shared between Yjs page
/// materialization and read-only preview projection.
#[derive(Debug, Clone)]
pub struct ParsedEmail {
  pub format: EmailFormat,
  pub subject: String,
  pub from: Vec<EmailAddress>,
  pub to: Vec<EmailAddress>,
  pub cc: Vec<EmailAddress>,
  pub date_iso: Option<String>,
  pub date_raw: Option<String>,
  pub message_id: Option<String>,
  pub body_blocks: Vec<EmailBlock>,
  pub inline_images: Vec<EmailInlineImage>,
  pub attachments: Vec<EmailAttachment>,
  pub remote_images_blocked: bool,
  pub remote_images_blocked_count: usize,
  pub truncated: bool,
  pub warnings: Vec<EmailWarning>,
  pub extracted_search_text: String,
}

/// Stable failure modes for bounded e-mail parsing.
#[derive(Debug, Error)]
pub enum EmailParseError {
  #[error("email payload exceeds maximum size limit")]
  TooLarge,
  #[error("email payload is empty")]
  EmptyMessage,
  #[error("unsupported or unrecognized email format")]
  UnsupportedFormat,
  #[error("invalid EML message: {0}")]
  InvalidEml(String),
  #[error("invalid Outlook MSG message: {0}")]
  InvalidMsg(String),
  #[error("rejected malformed OLE CFB container: {0}")]
  CfbRejected(String),
}

/// Detect whether raw bytes + filename represent a valid `.msg` (OLE CFB with
/// `__properties_version1.0`) or `.eml` (RFC 5322 header signature).
#[must_use]
pub fn detect_email_format(bytes: &[u8], filename: &str) -> Option<EmailFormat> {
  if bytes.is_empty() || bytes.len() > MAX_EMAIL_UPLOAD_BYTES {
    return None;
  }
  let detected = detect_mime(bytes, filename, "");
  match detected.effective_mime.as_str() {
    "application/vnd.ms-outlook" => Some(EmailFormat::Msg),
    "message/rfc822" => Some(EmailFormat::Eml),
    _ => {
      // Allow extensionless / generic-name RFC 5322 payloads when bytes clearly
      // carry valid RFC 5322 headers.
      if looks_like_rfc5322_email(bytes) {
        Some(EmailFormat::Eml)
      } else {
        None
      }
    }
  }
}

/// Parse and sanitize an `.eml` or `.msg` payload into a [`ParsedEmail`].
pub fn parse_email(bytes: &[u8], filename: &str) -> Result<ParsedEmail, EmailParseError> {
  if bytes.is_empty() {
    return Err(EmailParseError::EmptyMessage);
  }
  if bytes.len() > MAX_EMAIL_UPLOAD_BYTES {
    return Err(EmailParseError::TooLarge);
  }
  let format = detect_email_format(bytes, filename).ok_or(EmailParseError::UnsupportedFormat)?;
  match format {
    EmailFormat::Eml => eml::parse_eml(bytes),
    EmailFormat::Msg => msg::parse_msg(bytes),
  }
}

/// Strip directory traversal segments and control characters from an untrusted
/// attachment filename, preserving Unicode filenames (including German umlauts).
pub(crate) fn sanitize_attachment_filename(raw: &str) -> String {
  let leaf = raw.rsplit(['/', '\\']).next().unwrap_or_default().trim();
  let cleaned: String = leaf
    .chars()
    .filter(|c| !c.is_control() && !matches!(c, '/' | '\\' | '\0'))
    .take(180)
    .collect();
  let trimmed = cleaned.trim().trim_matches('.');
  if trimmed.is_empty() {
    "attachment.bin".to_string()
  } else {
    trimmed.to_string()
  }
}

/// Derive a clean fallback title from an uploaded e-mail filename when the
/// `Subject` header is absent or empty. Strips both `/` and `\` path
/// separators, control characters, and caps length at 255 characters.
#[must_use]
pub fn fallback_email_title(filename: &str) -> String {
  let leaf = filename.rsplit(['/', '\\']).next().unwrap_or_default().trim();
  let stem = Path::new(leaf).file_stem().and_then(|s| s.to_str()).unwrap_or(leaf);
  let cleaned: String = stem
    .chars()
    .filter(|c| !c.is_control() && !matches!(c, '/' | '\\' | '\0'))
    .take(255)
    .collect::<String>()
    .trim()
    .to_string();
  if cleaned.is_empty() {
    "E-Mail".to_string()
  } else {
    cleaned
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::docx::preview::OfficePreviewBlock;
  use base64::{Engine as _, engine::general_purpose::STANDARD};
  use std::collections::BTreeMap;

  /// Minimal valid 1x1 transparent PNG payload for inline `cid:` image tests.
  fn tiny_png() -> Vec<u8> {
    let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([0x22, 0x66, 0xAA, 0xFF]));
    let mut buf = Vec::new();
    let mut cursor = std::io::Cursor::new(&mut buf);
    img
      .write_to(&mut cursor, image::ImageFormat::Png)
      .expect("encode tiny png");
    buf
  }

  #[test]
  fn parses_multipart_eml_with_german_umlauts_cid_image_and_blocks_tracking_pixel() {
    let png_b64 = STANDARD.encode(tiny_png());
    let pdf_b64 = STANDARD.encode(b"%PDF-1.4\n%test\n%%EOF\n");
    let raw = format!(
      "From: =?UTF-8?Q?J=C3=BCrgen_M=C3=BCller?= <juergen@example.de>\r\n\
       To: =?UTF-8?Q?K=C3=A4the_Gro=C3=9F?= <kaethe@example.de>\r\n\
       CC: team@example.de\r\n\
       Subject: =?UTF-8?Q?Pr=C3=BCfbericht_f=C3=BCr_Q1?=\r\n\
       Date: Fri, 01 Jan 2027 11:30:00 +0100\r\n\
       Message-ID: <msg-umlaut-1@example.de>\r\n\
       MIME-Version: 1.0\r\n\
       Content-Type: multipart/mixed; boundary=\"MIX\"\r\n\
       \r\n\
       --MIX\r\n\
       Content-Type: multipart/related; boundary=\"REL\"\r\n\
       \r\n\
       --REL\r\n\
       Content-Type: text/html; charset=\"utf-8\"\r\n\
       \r\n\
       <html><head><script>alert(1)</script><style>body{{background:url(https://tracker.invalid/bg.png)}}</style></head>\
       <body><h1>Prüfbericht</h1>\
       <p>Hallo <b>Käthe</b>, siehe <a href=\"https://myoxus.example/docs\">Doku</a>, \
       <a href=\"https://user:pass@phish.invalid/login\">phish</a> und \
       <a href=\"javascript:alert(2)\">böse</a>.</p>\
       <img src=\"Cid:logo-1%40example.de\" alt=\"Firmenlogo\"/>\
       <img src=\"abcü\" alt=\"non-ascii-src\"/>\
       <img src=\"https://tracker.example/pixel.gif\" alt=\"track\"/>\
       </body></html>\r\n\
       --REL\r\n\
       Content-Type: image/png; name=\"logo.png\"\r\n\
       Content-Transfer-Encoding: base64\r\n\
       Content-ID: <logo-1@example.de>\r\n\
       Content-Disposition: inline; filename=\"logo.png\"\r\n\
       \r\n\
       {png_b64}\r\n\
       --REL--\r\n\
       --MIX\r\n\
       Content-Type: application/pdf; name=\"bericht.pdf\"\r\n\
       Content-Transfer-Encoding: base64\r\n\
       Content-Disposition: attachment; filename=\"bericht.pdf\"\r\n\
       \r\n\
       {pdf_b64}\r\n\
       --MIX--\r\n"
    );

    let parsed = parse_email(raw.as_bytes(), "pruefbericht.eml").expect("parse multipart eml");
    assert_eq!(parsed.format, EmailFormat::Eml);
    assert_eq!(parsed.subject, "Prüfbericht für Q1");
    assert_eq!(parsed.from[0].name.as_deref(), Some("Jürgen Müller"));
    assert_eq!(parsed.from[0].address, "juergen@example.de");
    assert_eq!(parsed.to[0].name.as_deref(), Some("Käthe Groß"));
    assert_eq!(parsed.cc[0].address, "team@example.de");
    assert_eq!(parsed.message_id.as_deref(), Some("msg-umlaut-1@example.de"));
    assert!(parsed.remote_images_blocked);
    // Counts both `<style>` remote background URL and `<img src="https://tracker.example/...">`.
    assert!(parsed.remote_images_blocked_count >= 2);

    // Inline CID image retained & referenced; not duplicated in downloadable attachments.
    assert_eq!(parsed.inline_images.len(), 1);
    assert_eq!(parsed.inline_images[0].content_id, "logo-1@example.de");
    assert_eq!(parsed.inline_images[0].mime, "image/png");
    assert_eq!(parsed.attachments.len(), 1);
    assert_eq!(parsed.attachments[0].filename, "bericht.pdf");
    assert_eq!(parsed.attachments[0].detected_mime, "application/pdf");

    // Verify preview projection: safe https link kept, javascript: link stripped,
    // script stripped, inline CID image materialized as data:image/png, no remote URLs.
    let preview = build_email_preview_document(&parsed, "fallback");
    assert!(preview.remote_images_blocked);
    let json = serde_json::to_string(&preview).expect("serialize preview");
    assert!(!json.contains("alert(1)"));
    assert!(!json.contains("javascript:"));
    assert!(!json.contains("phish.invalid"));
    assert!(!json.contains("tracker.example"));
    assert!(json.contains("https://myoxus.example/docs"));
    assert!(
      preview
        .blocks
        .iter()
        .any(|b| matches!(b, OfficePreviewBlock::Image { mime, data_uri, .. } if mime == "image/png" && data_uri.starts_with("data:image/png;base64,")))
    );

    // Deterministic search text includes umlaut headers, body prose, and attachment filename.
    assert!(parsed.extracted_search_text.contains("Prüfbericht für Q1"));
    assert!(parsed.extracted_search_text.contains("Jürgen Müller"));
    assert!(parsed.extracted_search_text.contains("bericht.pdf"));

    // Verify Yjs page generation produces valid snapshot containing inline image + attachments.
    let mut inline_blobs = BTreeMap::new();
    inline_blobs.insert("logo-1@example.de".to_string(), "ws/blob-logo".to_string());
    let yjs_bytes = build_email_page_yjs(
      &parsed,
      &EmailYjsBuildInput {
        title: parsed.subject.clone(),
        inline_image_blobs: inline_blobs,
        uploaded_attachments: vec![EmailUploadedAttachment {
          blob_key: "ws/blob-pdf".to_string(),
          filename: "bericht.pdf".to_string(),
          mime: "application/pdf".to_string(),
          size: parsed.attachments[0].bytes.len() as i64,
        }],
        skipped_attachments: Vec::new(),
        original_blob_key: "ws/blob-eml".to_string(),
        original_filename: "pruefbericht.eml".to_string(),
        original_mime: "message/rfc822".to_string(),
        original_size: raw.len() as i64,
      },
    );
    assert!(!yjs_bytes.is_empty());
    let snap = yjs::native_snapshot::document_to_snapshot(&yjs_bytes, "doc-1", &parsed.subject).expect("snapshot");
    let snap_str = serde_json::to_string(&snap).expect("snap json");
    assert!(snap_str.contains("ws/blob-logo"));
    assert!(snap_str.contains("ws/blob-pdf"));
    assert!(snap_str.contains("ws/blob-eml"));
  }

  #[test]
  fn enforces_nested_forwarded_eml_depth_cap() {
    // Build 5 nested `message/rfc822` layers (exceeds MAX_EMAIL_NESTING_DEPTH = 3).
    let mut inner = "From: d5@example.org\r\nSubject: Depth 5\r\n\r\nDeepest level 5 body\r\n".to_string();
    for lvl in (1..=4).rev() {
      let bnd = format!("BND{lvl}");
      inner = format!(
        "From: d{lvl}@example.org\r\n\
         Subject: Depth {lvl}\r\n\
         MIME-Version: 1.0\r\n\
         Content-Type: multipart/mixed; boundary=\"{bnd}\"\r\n\
         \r\n\
         --{bnd}\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\
         \r\n\
         Level {lvl} prose\r\n\
         --{bnd}\r\n\
         Content-Type: message/rfc822\r\n\
         \r\n\
         {inner}\r\n\
         --{bnd}--\r\n"
      );
    }

    let parsed = parse_email(inner.as_bytes(), "nested.eml").expect("parse nested eml");
    assert!(parsed.truncated);
    assert!(
      parsed
        .warnings
        .iter()
        .any(|w| w.code == "nested_message_depth_exceeded")
    );
    assert!(parsed.extracted_search_text.contains("Level 1 prose"));
    assert!(parsed.extracted_search_text.contains("Level 4 prose"));
    assert!(!parsed.extracted_search_text.contains("Deepest level 5 body"));
  }

  #[test]
  fn parses_outlook_msg_cfb_with_rtf_body_and_attachment_and_rejects_malformed_cfb() {
    // Helper to encode UTF-16LE MAPI string streams.
    let utf16 = |s: &str| -> Vec<u8> {
      s.encode_utf16()
        .chain(std::iter::once(0))
        .flat_map(u16::to_le_bytes)
        .collect()
    };

    // Build uncompressed MS-OXRTFCP ("MELA") payload carrying formatted RTF.
    let rtf_raw = br"{\rtf1\ansi\pard\outlinelevel0 Protokoll {\b Wichtig} f\'fcr M\'e4rz\par}";
    let mut rtf_stream = Vec::new();
    rtf_stream.extend_from_slice(&((rtf_raw.len() + 12) as u32).to_le_bytes()); // comp_size
    rtf_stream.extend_from_slice(&(rtf_raw.len() as u32).to_le_bytes()); // raw_size
    rtf_stream.extend_from_slice(&0x414C_454D_u32.to_le_bytes()); // "MELA"
    rtf_stream.extend_from_slice(&0_u32.to_le_bytes()); // crc
    rtf_stream.extend_from_slice(rtf_raw);

    // Root `__properties_version1.0`: 32-byte header + PR_CLIENT_SUBMIT_TIME (0x0039, type 0x0040).
    // 2027-01-01T12:00:00Z -> unix 1798804800 -> FILETIME (1798804800 + 11644473600) * 10_000_000.
    let filetime: u64 = (1_798_804_800_u64 + 11_644_473_600_u64) * 10_000_000;
    let mut root_props = vec![0_u8; 32];
    root_props.extend_from_slice(&0x0040_u16.to_le_bytes());
    root_props.extend_from_slice(&0x0039_u16.to_le_bytes());
    root_props.extend_from_slice(&0x0000_0006_u32.to_le_bytes());
    root_props.extend_from_slice(&filetime.to_le_bytes());

    let subj = utf16("Outlook Rückmeldung");
    let sender_name = utf16("Sabine Weber");
    let sender_smtp = utf16("sabine@example.de");
    let disp_to = utf16("Projektteam <team@example.de>");
    let msg_id = utf16("<outlook-msg-1@example.de>");
    let att_name = utf16("Notizen.txt");
    let att_mime = utf16("text/plain");
    let att_data = b"Hallo aus dem Outlook-Anhang".to_vec();

    let msg_bytes = craft_cfb::write_streams(
      craft_cfb::Version::V3,
      &[
        ("__properties_version1.0", root_props.as_slice()),
        ("__substg1.0_0037001F", subj.as_slice()),
        ("__substg1.0_0C1A001F", sender_name.as_slice()),
        ("__substg1.0_5D01001F", sender_smtp.as_slice()),
        ("__substg1.0_0E04001F", disp_to.as_slice()),
        ("__substg1.0_1035001F", msg_id.as_slice()),
        ("__substg1.0_10090102", rtf_stream.as_slice()),
        (
          "__attach_version1.0_#00000000/__substg1.0_3707001F",
          att_name.as_slice(),
        ),
        (
          "__attach_version1.0_#00000000/__substg1.0_370E001F",
          att_mime.as_slice(),
        ),
        (
          "__attach_version1.0_#00000000/__substg1.0_37010102",
          att_data.as_slice(),
        ),
      ],
    )
    .expect("build synthetic msg cfb");

    let parsed = parse_email(&msg_bytes, "rueckmeldung.msg").expect("parse msg");
    assert_eq!(parsed.format, EmailFormat::Msg);
    assert_eq!(parsed.subject, "Outlook Rückmeldung");
    assert_eq!(parsed.from[0].name.as_deref(), Some("Sabine Weber"));
    assert_eq!(parsed.from[0].address, "sabine@example.de");
    assert_eq!(parsed.to[0].address, "team@example.de");
    assert_eq!(parsed.date_iso.as_deref(), Some("2027-01-01T12:00:00+00:00"));
    assert_eq!(parsed.message_id.as_deref(), Some("outlook-msg-1@example.de"));
    assert!(parsed.extracted_search_text.contains("Protokoll Wichtig für März"));
    assert_eq!(parsed.attachments.len(), 1);
    assert_eq!(parsed.attachments[0].filename, "Notizen.txt");
    assert_eq!(parsed.attachments[0].bytes, att_data);

    // Spoofed CFB without `__properties_version1.0` must be rejected.
    let spoof_cfb =
      craft_cfb::write_streams(craft_cfb::Version::V3, &[("WordDocument", b"not an email")]).expect("spoof cfb");
    assert!(matches!(
      parse_email(&spoof_cfb, "spoof.msg"),
      Err(EmailParseError::UnsupportedFormat)
    ));

    // Truncated / malformed CFB header must be rejected fail-closed.
    let mut malformed = vec![0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
    malformed.extend_from_slice(&[0xFF; 64]);
    assert!(parse_email(&malformed, "broken.msg").is_err());
  }

  #[test]
  fn handles_plaintext_eml_deep_html_table_and_outlook_fromhtml1_with_bcc_masking() {
    // 1. Plain-text-only `.eml` must NOT route through HTML sanitizer (preserves
    //    paragraphs, `> ` quotes, `<alice@example.de>`, and literal `<script>` text).
    let plain_eml = b"From: Alice <alice@example.de>\r\n\
      To: Bob <bob@example.de>\r\n\
      Subject: Plaintext Check\r\n\
      Date: Fri, 01 Jan 2027 09:00:00 +0100\r\n\
      \r\n\
      Reply to <alice@example.de> about <script> tag literal.\r\n\
      \r\n\
      > Quoted original line\r\n";
    let parsed_plain = parse_email(plain_eml, "plain.eml").expect("parse plain eml");
    assert_eq!(parsed_plain.body_blocks.len(), 2);
    assert!(matches!(&parsed_plain.body_blocks[1], EmailBlock::Quote { .. }));
    assert!(parsed_plain.extracted_search_text.contains("<alice@example.de>"));
    assert!(parsed_plain.extracted_search_text.contains("<script>"));

    // 2. Deeply nested HTML inside a table must never overflow the stack.
    let mut deep_html = String::from(
      "From: a@example.de\r\nSubject: Deep\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<table><tr><td>",
    );
    for _ in 0..5000 {
      deep_html.push_str("<div>");
    }
    deep_html.push_str("SafeLeaf");
    for _ in 0..5000 {
      deep_html.push_str("</div>");
    }
    deep_html.push_str("</td></tr></table>");
    let parsed_deep = parse_email(deep_html.as_bytes(), "deep.eml").expect("parse deep html without stack overflow");
    assert!(parsed_deep.truncated);

    // 3. Outlook `.msg` with `\fromhtml1` HTML-in-RTF, flagged BCC (`0x10000003`)
    //    not leaking into `To:`, quoted `"Müller, Jürgen"` display recipient,
    //    and `PR_TRANSPORT_MESSAGE_HEADERS` fallback.
    let utf16 = |s: &str| -> Vec<u8> {
      s.encode_utf16()
        .chain(std::iter::once(0))
        .flat_map(u16::to_le_bytes)
        .collect()
    };
    let fromhtml_rtf = br"{\rtf1\ansi\ansicpg65001\fromhtml1{\*\htmltag64 <p>}Gr\'c3\'bc\'c3\'9fe \u-10179?\u-8704? {\*\htmltag84 <a href='https://ok.example'>}{\*\mhtmltag84 <a href='https://dup.invalid'>DUP_MHTML}Link{\*\htmltag92 </a>}{\htmlrtf  IGNORED_RTF_FALLBACK\htmlrtf0}{\*\htmltag72 </p>}{\*\htmltag84 <img src='https://pixel.invalid/t.gif'>}}";
    let mut rtf_stream = Vec::new();
    rtf_stream.extend_from_slice(&((fromhtml_rtf.len() + 12) as u32).to_le_bytes());
    rtf_stream.extend_from_slice(&(fromhtml_rtf.len() as u32).to_le_bytes());
    rtf_stream.extend_from_slice(&0x414C_454D_u32.to_le_bytes()); // "MELA"
    rtf_stream.extend_from_slice(&0_u32.to_le_bytes());
    rtf_stream.extend_from_slice(fromhtml_rtf);

    let root_props = vec![0_u8; 32];
    let mut recip_bcc_props = vec![0_u8; 8];
    recip_bcc_props.extend_from_slice(&0x0003_u16.to_le_bytes()); // PtypInteger32
    recip_bcc_props.extend_from_slice(&0x0C15_u16.to_le_bytes()); // PR_RECIPIENT_TYPE
    recip_bcc_props.extend_from_slice(&0x0000_0006_u32.to_le_bytes());
    recip_bcc_props.extend_from_slice(&(0x1000_0003_u64).to_le_bytes()); // MAPI_P1 | MAPI_BCC

    let subj = utf16("HTML-in-RTF Test");
    let x500_from = utf16("/O=EXCHANGELABS/CN=RECIPIENTS/CN=JANE");
    let disp_to = utf16("\"Müller, Jürgen\" <juergen@example.de>");
    let bcc_addr = utf16("secret-bcc@example.de");
    let transport_hdrs = utf16(
      "From: Jane Doe <jane@example.de>\r\nDate: Fri, 01 Jan 2027 14:00:00 +0000\r\nMessage-ID: <hdr-fallback@example.de>\r\n",
    );

    let msg_bytes = craft_cfb::write_streams(
      craft_cfb::Version::V3,
      &[
        ("__properties_version1.0", root_props.as_slice()),
        ("__substg1.0_0037001F", subj.as_slice()),
        ("__substg1.0_0C1F001F", x500_from.as_slice()),
        ("__substg1.0_0E04001F", disp_to.as_slice()),
        ("__substg1.0_007D001F", transport_hdrs.as_slice()),
        ("__substg1.0_10090102", rtf_stream.as_slice()),
        (
          "__recip_version1.0_#00000000/__properties_version1.0",
          recip_bcc_props.as_slice(),
        ),
        ("__recip_version1.0_#00000000/__substg1.0_39FE001F", bcc_addr.as_slice()),
      ],
    )
    .expect("build fromhtml msg");

    let parsed_msg = parse_email(&msg_bytes, "fromhtml.msg").expect("parse fromhtml msg");
    assert_eq!(parsed_msg.from[0].address, "jane@example.de");
    assert_eq!(parsed_msg.to.len(), 1);
    assert_eq!(parsed_msg.to[0].name.as_deref(), Some("Müller, Jürgen"));
    assert_eq!(parsed_msg.to[0].address, "juergen@example.de");
    assert!(!parsed_msg.to.iter().any(|r| r.address.contains("secret-bcc")));
    assert_eq!(parsed_msg.message_id.as_deref(), Some("hdr-fallback@example.de"));
    assert!(parsed_msg.remote_images_blocked);
    assert!(parsed_msg.extracted_search_text.contains("Grüße \u{1F600} Link"));
    assert!(!parsed_msg.extracted_search_text.contains("DUP_MHTML"));
    assert!(!parsed_msg.extracted_search_text.contains("IGNORED_RTF_FALLBACK"));
    assert!(parsed_msg.extracted_search_text.len() <= MAX_EMAIL_SEARCH_TEXT_BYTES);
    assert!(msg::extract_html_from_rtf(br"{\rtf1\ansi\fromhtml0{\*\htmltag64 <p>}No}", 1024).is_none());

    // 4. `<ul><li>` image flood respects `MAX_EMAIL_TOTAL_BLOCKS` and traversal `Content-ID`
    //    fallback filenames are sanitized without path separators.
    let mut img_flood_html = String::from("<ul><li>Item ");
    for _ in 0..600 {
      img_flood_html.push_str("<img src=\"cid:../../etc/passwd\" alt=\"x\">");
    }
    img_flood_html.push_str("</li></ul>");
    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+ip1sAAAAASUVORK5CYII=";
    let traversal_eml = format!(
      "From: a@example.de\r\nSubject: Traversal\r\nMIME-Version: 1.0\r\n\
       Content-Type: multipart/related; boundary=\"b99\"\r\n\r\n\
       --b99\r\nContent-Type: text/html; charset=utf-8\r\n\r\n{img_flood_html}\r\n\
       --b99\r\nContent-Type: image/png\r\nContent-Transfer-Encoding: base64\r\nContent-ID: <../../etc/passwd>\r\n\r\n{png_b64}\r\n\
       --b99--\r\n"
    );
    let parsed_trav = parse_email(traversal_eml.as_bytes(), "trav.eml").expect("parse traversal eml");
    assert!(parsed_trav.truncated);
    if let Some(EmailBlock::List { items, .. }) = parsed_trav.body_blocks.first() {
      assert!(items[0].children.len() < MAX_EMAIL_TOTAL_BLOCKS);
    } else {
      panic!("expected list block");
    }
    assert_eq!(parsed_trav.inline_images.len(), 1);
    assert!(!parsed_trav.inline_images[0].filename.contains('/'));
    assert!(!parsed_trav.inline_images[0].filename.contains(".."));
  }
}
