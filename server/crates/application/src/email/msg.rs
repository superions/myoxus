// SPDX-FileCopyrightText: 2027 Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Hardened Outlook `.msg` (MS-OXMSG) parser built directly on vendored
//! `craft-cfb`, `wordcraft_doc::cfb_guard`, and `craft-rtf`.
//!
//! Extracts Unicode (`001F`) and ANSI (`001E`, codepage-decoded) MAPI message
//! properties, FILETIME timestamps (`PR_CLIENT_SUBMIT_TIME` /
//! `PR_MESSAGE_DELIVERY_TIME`), `PR_TRANSPORT_MESSAGE_HEADERS` (`0x007D`)
//! fallback headers, recipients (`__recip_version1.0_*` with proper MAPI
//! bitmasking so flagged BCC entries never leak into `To:`), HTML /
//! MS-OXRTFEX `\fromhtml1` HTML-in-RTF / LZFu-compressed RTF (MS-OXRTFCP) /
//! plaintext bodies, attachments (`__attach_version1.0_*` read lazily under
//! cumulative byte & count budgets), and nested embedded `.msg` messages capped
//! at [`MAX_EMAIL_NESTING_DEPTH`] and [`MAX_EMAIL_TOTAL_NESTED_MESSAGES`].

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Duration, TimeZone, Utc};
use craft_cfb::{CompoundFile, EntryKind, Limits};
use craft_rtf::{TextDecoder, Token, Tokens};
use mail_parser::MessageParser;

use crate::mime_policy::detect_mime;

use super::blocks::{EmailBlock, EmailInline, build_email_search_text, format_address_list};
use super::eml::{
  clean_header_text, ext_for_inline_mime, extract_addresses, scope_inline_image_cids, scoped_content_id,
};
use super::sanitize::{
  MAX_INLINE_IMAGE_BYTES, MAX_SANITIZED_BODY_BYTES, convert_rtf_document_to_blocks, normalize_content_id,
  sanitize_html_to_blocks, sanitize_inline_image, sanitize_plain_text_to_blocks,
};
use super::{
  EmailAddress, EmailAttachment, EmailFormat, EmailInlineImage, EmailParseError, EmailWarning, MAX_EMAIL_ATTACHMENTS,
  MAX_EMAIL_INLINE_IMAGES, MAX_EMAIL_NESTING_DEPTH, MAX_EMAIL_RTF_EXPANDED_BYTES, MAX_EMAIL_SINGLE_ATTACHMENT_BYTES,
  MAX_EMAIL_TOTAL_BLOCKS, MAX_EMAIL_TOTAL_EXTRACTED_BYTES, MAX_EMAIL_TOTAL_NESTED_MESSAGES, MAX_EMAIL_UPLOAD_BYTES,
  ParsedEmail, sanitize_attachment_filename,
};

/// Maximum directory entries admitted in a single `.msg` CFB container.
const MAX_MSG_DIR_ENTRIES: usize = 65_536;
/// Maximum attachment storages inspected per message scope.
const MAX_ATTACH_STORAGES_SCAN: usize = 512;
/// Maximum property stream bytes read for a single MAPI fixed property table.
const MAX_PROPS_STREAM_BYTES: u64 = 1024 * 1024;
/// Maximum string property bytes read for a single header field (64 KiB).
const MAX_HEADER_PROP_BYTES: u64 = 64 * 1024;
/// Maximum `PR_TRANSPORT_MESSAGE_HEADERS` bytes inspected for fallback headers.
const MAX_TRANSPORT_HEADERS_BYTES: usize = 64 * 1024;

/// MS-OXRTFCP §2.1.3.1.1 initial 207-byte LZFu dictionary.
const LZFU_INIT_DICT: &[u8] = b"{\\rtf1\\ansi\\mac\\deff0\\deftab720{\\fonttbl;}{\\f0\\fnil \\froman \\fswiss \\fmodern \\fscript \\fdecor MS Sans SerifSymbolArialTimes New RomanCourier{\\colortbl\\red0\\green0\\blue0\r\n\\par \\pard\\plain\\f0\\fs20\\b\\i\\u\\tab\\tx";
const LZFU_MAGIC_COMPRESSED: u32 = 0x7546_5A4C; // "LZFu"
const LZFU_MAGIC_UNCOMPRESSED: u32 = 0x414C_454D; // "MELA"

/// Parse an Outlook `.msg` CFB container under strict CFB-bomb, RTF-expansion,
/// cumulative-byte, attachment-count, and nesting-depth bounds.
pub(crate) fn parse_msg(bytes: &[u8]) -> Result<ParsedEmail, EmailParseError> {
  if bytes.is_empty() {
    return Err(EmailParseError::EmptyMessage);
  }
  if bytes.len() > MAX_EMAIL_UPLOAD_BYTES {
    return Err(EmailParseError::TooLarge);
  }
  if !craft_cfb::sniff(bytes) {
    return Err(EmailParseError::InvalidMsg(
      "input is not an OLE Compound File Binary container".to_string(),
    ));
  }
  wordcraft_doc::cfb_guard::check(bytes).map_err(|e| EmailParseError::CfbRejected(e.to_string()))?;

  let cfb = CompoundFile::open_with(
    bytes,
    Limits {
      max_stream_size: MAX_EMAIL_UPLOAD_BYTES as u64,
      max_dir_entries: MAX_MSG_DIR_ENTRIES,
    },
  )
  .map_err(|e| EmailParseError::InvalidMsg(e.to_string()))?;

  let has_valid_props = cfb
    .find("__properties_version1.0")
    .ok()
    .and_then(|id| cfb.entry(id))
    .is_some_and(|e| e.kind == EntryKind::Stream && e.size >= 32);
  if !has_valid_props {
    return Err(EmailParseError::InvalidMsg(
      "missing valid Outlook MAPI root stream __properties_version1.0".to_string(),
    ));
  }

  let mut state = MsgAccum::default();
  let top_headers = parse_msg_storage(&cfb, 0, true, 0, &mut state);

  let warnings = state
    .warnings
    .into_iter()
    .map(|(code, count)| EmailWarning { code, count })
    .collect();

  let mut result = ParsedEmail {
    format: EmailFormat::Msg,
    subject: top_headers.subject,
    from: top_headers.from,
    to: top_headers.to,
    cc: top_headers.cc,
    date_iso: top_headers.date_iso,
    date_raw: None,
    message_id: top_headers.message_id,
    body_blocks: state.body_blocks,
    inline_images: state.inline_images,
    attachments: state.attachments,
    remote_images_blocked: state.remote_images_blocked_count > 0,
    remote_images_blocked_count: state.remote_images_blocked_count,
    truncated: state.truncated,
    warnings,
    extracted_search_text: String::new(),
  };
  result.extracted_search_text = build_email_search_text(&result);
  Ok(result)
}

#[derive(Default)]
struct MsgAccum {
  body_blocks: Vec<EmailBlock>,
  total_blocks: usize,
  inline_images: Vec<EmailInlineImage>,
  inline_cids_added: BTreeSet<String>,
  attachments: Vec<EmailAttachment>,
  total_extracted_bytes: usize,
  nested_messages_processed: usize,
  message_seq: usize,
  remote_images_blocked_count: usize,
  truncated: bool,
  warnings: BTreeMap<&'static str, usize>,
}

impl MsgAccum {
  fn warn(&mut self, code: &'static str) {
    *self.warnings.entry(code).or_default() += 1;
  }

  fn remaining_blocks(&self) -> usize {
    MAX_EMAIL_TOTAL_BLOCKS.saturating_sub(self.total_blocks)
  }

  fn push_meta_block(&mut self, block: EmailBlock) {
    if self.total_blocks >= MAX_EMAIL_TOTAL_BLOCKS {
      self.truncated = true;
      return;
    }
    self.total_blocks += 1;
    self.body_blocks.push(block);
  }
}

#[derive(Default)]
struct MsgHeaderMeta {
  subject: String,
  from: Vec<EmailAddress>,
  to: Vec<EmailAddress>,
  cc: Vec<EmailAddress>,
  date_iso: Option<String>,
  message_id: Option<String>,
}

fn parse_msg_storage(
  cfb: &CompoundFile<'_>,
  storage_id: usize,
  is_root: bool,
  depth: usize,
  state: &mut MsgAccum,
) -> MsgHeaderMeta {
  let msg_seq = state.message_seq;
  state.message_seq = state.message_seq.saturating_add(1);

  // 1. Read fixed-length properties (`__properties_version1.0`).
  let header_skip = if is_root { 32 } else { 24 };
  let fixed = read_fixed_props(cfb, storage_id, header_skip);
  let explicit_codepage = fixed
    .get(&0x3FDE)
    .or_else(|| fixed.get(&0x3FFD))
    .map(|&v| (v & 0xFFFF) as u16)
    .filter(|&cp| cp != 0);

  // 2. Extract core header fields with `PR_TRANSPORT_MESSAGE_HEADERS` (0x007D)
  //    fallback for Exchange X.500 addresses, Date, and Message-ID.
  let mut subject = read_mapi_string(cfb, storage_id, 0x0037, explicit_codepage, MAX_HEADER_PROP_BYTES)
    .map(|s| clean_single_line(&s))
    .unwrap_or_default();

  let sender_name = read_mapi_string(cfb, storage_id, 0x0C1A, explicit_codepage, MAX_HEADER_PROP_BYTES)
    .or_else(|| read_mapi_string(cfb, storage_id, 0x0042, explicit_codepage, MAX_HEADER_PROP_BYTES))
    .map(|s| clean_single_line(&s))
    .filter(|s| !s.is_empty());
  let sender_email = read_mapi_string(cfb, storage_id, 0x5D01, explicit_codepage, MAX_HEADER_PROP_BYTES)
    .or_else(|| read_mapi_string(cfb, storage_id, 0x5D02, explicit_codepage, MAX_HEADER_PROP_BYTES))
    .or_else(|| read_mapi_string(cfb, storage_id, 0x0C1F, explicit_codepage, MAX_HEADER_PROP_BYTES))
    .or_else(|| read_mapi_string(cfb, storage_id, 0x0065, explicit_codepage, MAX_HEADER_PROP_BYTES))
    .map(|s| clean_single_line(&s))
    .filter(|s| !s.is_empty());

  let mut from = Vec::new();
  if sender_name.is_some() || sender_email.is_some() {
    from.push(EmailAddress {
      name: sender_name,
      address: sender_email.unwrap_or_default(),
    });
  }

  let (mut to, mut cc) = extract_recipients(cfb, storage_id, explicit_codepage);
  if to.is_empty()
    && let Some(display_to) = read_mapi_string(cfb, storage_id, 0x0E04, explicit_codepage, MAX_HEADER_PROP_BYTES)
  {
    to = split_display_recipients(&display_to);
  }
  if cc.is_empty()
    && let Some(display_cc) = read_mapi_string(cfb, storage_id, 0x0E03, explicit_codepage, MAX_HEADER_PROP_BYTES)
  {
    cc = split_display_recipients(&display_cc);
  }

  // PR_CLIENT_SUBMIT_TIME (0x0039) or PR_MESSAGE_DELIVERY_TIME (0x0E06) FILETIME.
  let mut date_iso = fixed
    .get(&0x0039)
    .or_else(|| fixed.get(&0x0E06))
    .and_then(|&ft| filetime_to_rfc3339(ft));

  let mut message_id = read_mapi_string(cfb, storage_id, 0x1035, explicit_codepage, MAX_HEADER_PROP_BYTES)
    .map(|s| clean_single_line(&s).trim_matches(['<', '>']).to_string())
    .filter(|s| !s.is_empty());

  let from_needs_smtp = from.is_empty() || from.iter().all(|a| !a.address.contains('@'));
  let to_needs_smtp = to.is_empty() || to.iter().all(|a| !a.address.contains('@'));
  let cc_needs_smtp = !cc.is_empty() && cc.iter().all(|a| !a.address.contains('@'));
  if (from_needs_smtp
    || to_needs_smtp
    || cc_needs_smtp
    || date_iso.is_none()
    || message_id.is_none()
    || subject.is_empty())
    && let Some((raw_headers, _)) =
      read_mapi_string_prefix(cfb, storage_id, 0x007D, explicit_codepage, MAX_TRANSPORT_HEADERS_BYTES)
    && let Some(hdr_msg) = MessageParser::new().parse_headers(raw_headers.as_bytes())
  {
    let hdr_root = hdr_msg.root();
    if from_needs_smtp {
      let hdr_from = extract_addresses(hdr_root.from());
      if !hdr_from.is_empty() {
        from = hdr_from;
      }
    }
    if to_needs_smtp {
      let hdr_to = extract_addresses(hdr_root.to());
      if !hdr_to.is_empty() {
        to = hdr_to;
      }
    }
    if cc.is_empty() || cc_needs_smtp {
      let hdr_cc = extract_addresses(hdr_root.cc());
      if !hdr_cc.is_empty() {
        cc = hdr_cc;
      }
    }
    if date_iso.is_none() {
      date_iso = hdr_root.date().filter(|d| d.is_valid()).map(|d| d.to_rfc3339());
    }
    if message_id.is_none() {
      message_id = hdr_root.message_id().map(clean_header_text).filter(|s| !s.is_empty());
    }
    if subject.is_empty()
      && let Some(s) = hdr_root.subject()
    {
      subject = clean_header_text(s);
    }
  }

  let meta = MsgHeaderMeta {
    subject,
    from,
    to,
    cc,
    date_iso,
    message_id,
  };

  if !is_root {
    state.push_meta_block(EmailBlock::Divider);
    let title = if meta.subject.is_empty() {
      "Forwarded message".to_string()
    } else {
      format!("Forwarded message: {}", meta.subject)
    };
    state.push_meta_block(EmailBlock::Heading {
      level: 3,
      text: vec![EmailInline::plain(title)],
    });
    let mut parts = Vec::new();
    if !meta.from.is_empty() {
      parts.push(format!("From: {}", format_address_list(&meta.from)));
    }
    if !meta.to.is_empty() {
      parts.push(format!("To: {}", format_address_list(&meta.to)));
    }
    if let Some(d) = &meta.date_iso {
      parts.push(format!("Date: {d}"));
    }
    if !parts.is_empty() {
      state.push_meta_block(EmailBlock::Quote {
        text: vec![EmailInline::plain(parts.join(" | "))],
      });
    }
  }

  // 3. Index attachment sub-storages lazily (DO NOT eagerly read non-`cid:`
  //    payloads into RAM before enforcing `MAX_EMAIL_ATTACHMENTS` and
  //    `MAX_EMAIL_TOTAL_EXTRACTED_BYTES` — defends against shared-sector CFB
  //    memory-amplification bombs).
  let attach_storages = list_prefixed_storages(cfb, storage_id, "__attach_version1.0_");
  if attach_storages.len() > MAX_ATTACH_STORAGES_SCAN {
    state.truncated = true;
    state.warn("attachment_limit_exceeded");
  }

  let mut candidate_cids: BTreeMap<String, (Option<String>, String, Vec<u8>)> = BTreeMap::new();
  let mut candidate_bytes = 0usize;
  let candidate_budget = MAX_EMAIL_TOTAL_EXTRACTED_BYTES.saturating_sub(state.total_extracted_bytes);
  let mut cid_set = BTreeSet::new();
  let mut descriptors: Vec<MsgAttachmentDescriptor> = Vec::new();

  for (idx, attach_id) in attach_storages.into_iter().take(MAX_ATTACH_STORAGES_SCAN).enumerate() {
    if let Some(embedded_id) = find_child_ci(cfb, attach_id, "__substg1.0_3701000D")
      && cfb.entry(embedded_id).is_some_and(|e| e.kind == EntryKind::Storage)
    {
      descriptors.push(MsgAttachmentDescriptor::EmbeddedMsg(embedded_id));
      continue;
    }

    let opt_name = read_mapi_string(cfb, attach_id, 0x3707, explicit_codepage, MAX_HEADER_PROP_BYTES)
      .or_else(|| read_mapi_string(cfb, attach_id, 0x3704, explicit_codepage, MAX_HEADER_PROP_BYTES))
      .or_else(|| read_mapi_string(cfb, attach_id, 0x3001, explicit_codepage, MAX_HEADER_PROP_BYTES))
      .map(|s| sanitize_attachment_filename(&s));
    let filename = opt_name
      .clone()
      .unwrap_or_else(|| format!("attachment-{}.bin", idx + 1));
    let declared_mime = read_mapi_string(cfb, attach_id, 0x370E, explicit_codepage, MAX_HEADER_PROP_BYTES)
      .map(|s| clean_single_line(&s))
      .filter(|s| !s.is_empty())
      .unwrap_or_else(|| "application/octet-stream".to_string());
    let content_id = read_mapi_string(cfb, attach_id, 0x3712, explicit_codepage, MAX_HEADER_PROP_BYTES)
      .and_then(|s| normalize_content_id(&s));

    let Some(data_stream_id) = find_child_ci(cfb, attach_id, "__substg1.0_37010102") else {
      continue;
    };
    let stream_size = cfb.entry(data_stream_id).map(|e| e.size).unwrap_or(0);

    // Only eagerly read small local `cid:` inline image candidates in pass 1,
    // strictly bounded against the remaining cumulative extracted-byte budget.
    if let Some(cid) = &content_id
      && !candidate_cids.contains_key(cid)
      && candidate_cids.len() < MAX_EMAIL_INLINE_IMAGES
      && stream_size > 0
      && stream_size <= MAX_INLINE_IMAGE_BYTES as u64
    {
      let remaining_candidate_budget = candidate_budget.saturating_sub(candidate_bytes);
      if stream_size as usize > remaining_candidate_budget {
        state.truncated = true;
        state.warn("extracted_bytes_limit_exceeded");
      } else if let Ok(payload) = cfb.read_capped(data_stream_id, MAX_INLINE_IMAGE_BYTES as u64)
        && let Some((clean_mime, clean_bytes)) =
          sanitize_inline_image(&payload, &declared_mime, opt_name.as_deref().unwrap_or(""))
      {
        if clean_bytes.len() <= remaining_candidate_budget {
          candidate_bytes += clean_bytes.len();
          cid_set.insert(cid.clone());
          candidate_cids.insert(cid.clone(), (opt_name, clean_mime, clean_bytes));
        } else {
          state.truncated = true;
          state.warn("extracted_bytes_limit_exceeded");
        }
      }
    }

    descriptors.push(MsgAttachmentDescriptor::File {
      data_stream_id,
      stream_size,
      filename,
      declared_mime,
      content_id,
    });
  }

  // 4. Extract body in preference order:
  //    PR_BODY_HTML (0x1013) -> PR_RTF_COMPRESSED (0x1009, supporting both
  //    MS-OXRTFEX `\fromhtml1` HTML-in-RTF and native RTF) -> PR_BODY (0x1000).
  let mut referenced_cids = BTreeSet::new();
  let mut body_emitted = false;

  if state.remaining_blocks() > 0
    && let Some((html, body_truncated)) = read_mapi_html_body(cfb, storage_id, explicit_codepage)
  {
    if body_truncated {
      state.truncated = true;
      state.warn("body_truncated");
    }
    if !html.trim().is_empty() {
      let mut sanitized = sanitize_html_to_blocks(&html, &cid_set, state.remaining_blocks());
      state.remote_images_blocked_count += sanitized.remote_images_blocked_count;
      state.truncated |= sanitized.truncated;
      referenced_cids = sanitized.referenced_cids;
      if !sanitized.blocks.is_empty() {
        if msg_seq > 0 {
          scope_inline_image_cids(&mut sanitized.blocks, msg_seq);
        }
        state.total_blocks += sanitized.emitted_blocks;
        state.body_blocks.extend(sanitized.blocks);
        body_emitted = true;
      }
    }
  }

  if !body_emitted
    && state.remaining_blocks() > 0
    && let Some((rtf_comp, comp_truncated)) =
      read_mapi_binary_prefix(cfb, storage_id, 0x1009, MAX_EMAIL_RTF_EXPANDED_BYTES)
  {
    if comp_truncated {
      state.truncated = true;
      state.warn("rtf_body_truncated");
    }
    match decompress_oxrtfcp(&rtf_comp, MAX_EMAIL_RTF_EXPANDED_BYTES) {
      Ok((rtf_bytes, was_truncated)) => {
        state.truncated |= was_truncated;
        if let Some((encap_html, html_trunc)) = extract_html_from_rtf(&rtf_bytes, MAX_SANITIZED_BODY_BYTES) {
          state.truncated |= html_trunc;
          let mut sanitized = sanitize_html_to_blocks(&encap_html, &cid_set, state.remaining_blocks());
          state.remote_images_blocked_count += sanitized.remote_images_blocked_count;
          state.truncated |= sanitized.truncated;
          referenced_cids = sanitized.referenced_cids;
          if !sanitized.blocks.is_empty() {
            if msg_seq > 0 {
              scope_inline_image_cids(&mut sanitized.blocks, msg_seq);
            }
            state.total_blocks += sanitized.emitted_blocks;
            state.body_blocks.extend(sanitized.blocks);
            body_emitted = true;
          }
        }
        if !body_emitted && let Ok(rtf_doc) = craft_rtf::read(&rtf_bytes) {
          let converted = convert_rtf_document_to_blocks(&rtf_doc, state.remaining_blocks());
          state.truncated |= converted.truncated;
          if !converted.blocks.is_empty() {
            state.total_blocks += converted.emitted_blocks;
            state.body_blocks.extend(converted.blocks);
            body_emitted = true;
          }
        }
      }
      Err(_) => {
        state.warn("rtf_body_decompress_failed");
      }
    }
  }

  if !body_emitted
    && state.remaining_blocks() > 0
    && let Some((plain, body_truncated)) =
      read_mapi_string_prefix(cfb, storage_id, 0x1000, explicit_codepage, MAX_SANITIZED_BODY_BYTES)
  {
    if body_truncated {
      state.truncated = true;
      state.warn("body_truncated");
    }
    if !plain.trim().is_empty() {
      let sanitized = sanitize_plain_text_to_blocks(&plain, state.remaining_blocks());
      state.truncated |= sanitized.truncated;
      state.total_blocks += sanitized.emitted_blocks;
      state.body_blocks.extend(sanitized.blocks);
    }
  }

  // Retain only referenced inline images within cumulative byte & count caps.
  for raw_cid in &referenced_cids {
    if state.inline_images.len() >= MAX_EMAIL_INLINE_IMAGES {
      state.truncated = true;
      state.warn("inline_image_limit_exceeded");
      break;
    }
    let scoped_cid = scoped_content_id(msg_seq, raw_cid);
    if state.inline_cids_added.contains(&scoped_cid) {
      continue;
    }
    if let Some((opt_name, mime, img_bytes)) = candidate_cids.remove(raw_cid) {
      if state.total_extracted_bytes.saturating_add(img_bytes.len()) > MAX_EMAIL_TOTAL_EXTRACTED_BYTES {
        state.truncated = true;
        state.warn("extracted_bytes_limit_exceeded");
        break;
      }
      state.total_extracted_bytes += img_bytes.len();
      let filename =
        opt_name.unwrap_or_else(|| sanitize_attachment_filename(&format!("{raw_cid}.{}", ext_for_inline_mime(&mime))));
      state.inline_cids_added.insert(scoped_cid.clone());
      state.inline_images.push(EmailInlineImage {
        content_id: scoped_cid,
        filename,
        mime,
        bytes: img_bytes,
      });
    }
  }
  // Free unreferenced candidate buffers before recursing into embedded `.msg` storages.
  drop(candidate_cids);

  // 5. Lazily read non-referenced attachments & recurse into embedded `.msg`
  //    storages under strict cumulative count, byte, breadth, and depth bounds.
  for desc in descriptors {
    match desc {
      MsgAttachmentDescriptor::EmbeddedMsg(sub_storage_id) => {
        if depth >= MAX_EMAIL_NESTING_DEPTH {
          state.truncated = true;
          state.warn("nested_message_depth_exceeded");
          continue;
        }
        if state.nested_messages_processed >= MAX_EMAIL_TOTAL_NESTED_MESSAGES {
          state.truncated = true;
          state.warn("nested_message_count_exceeded");
          continue;
        }
        state.nested_messages_processed += 1;
        parse_msg_storage(cfb, sub_storage_id, false, depth + 1, state);
      }
      MsgAttachmentDescriptor::File {
        data_stream_id,
        stream_size,
        filename,
        declared_mime,
        content_id,
      } => {
        if let Some(cid) = &content_id
          && referenced_cids.contains(cid)
        {
          continue;
        }
        if state.attachments.len() >= MAX_EMAIL_ATTACHMENTS {
          state.truncated = true;
          state.warn("attachment_limit_exceeded");
          continue;
        }
        if stream_size > MAX_EMAIL_SINGLE_ATTACHMENT_BYTES as u64 {
          state.truncated = true;
          state.warn("attachment_oversized_skipped");
          continue;
        }
        let Ok(size_usize) = usize::try_from(stream_size) else {
          state.truncated = true;
          state.warn("attachment_oversized_skipped");
          continue;
        };
        if state.total_extracted_bytes.saturating_add(size_usize) > MAX_EMAIL_TOTAL_EXTRACTED_BYTES {
          state.truncated = true;
          state.warn("extracted_bytes_limit_exceeded");
          continue;
        }
        let Ok(payload) = cfb.read_capped(data_stream_id, MAX_EMAIL_SINGLE_ATTACHMENT_BYTES as u64) else {
          state.warn("attachment_read_failed");
          continue;
        };
        if state.total_extracted_bytes.saturating_add(payload.len()) > MAX_EMAIL_TOTAL_EXTRACTED_BYTES {
          state.truncated = true;
          state.warn("extracted_bytes_limit_exceeded");
          continue;
        }
        let detected = detect_mime(&payload, &filename, &declared_mime);
        state.total_extracted_bytes += payload.len();
        state.attachments.push(EmailAttachment {
          filename,
          declared_mime,
          detected_mime: detected.effective_mime,
          bytes: payload,
          content_id,
        });
      }
    }
  }

  meta
}

enum MsgAttachmentDescriptor {
  EmbeddedMsg(usize),
  File {
    data_stream_id: usize,
    stream_size: u64,
    filename: String,
    declared_mime: String,
    content_id: Option<String>,
  },
}

fn find_child_ci(cfb: &CompoundFile<'_>, parent_id: usize, name: &str) -> Option<usize> {
  cfb.child(parent_id, name)
}

fn list_prefixed_storages(cfb: &CompoundFile<'_>, parent_id: usize, prefix: &str) -> Vec<usize> {
  let Some(parent) = cfb.entry(parent_id) else {
    return Vec::new();
  };
  let prefix_lower = prefix.to_ascii_lowercase();
  let mut matched: Vec<(String, usize)> = parent
    .children
    .iter()
    .copied()
    .filter_map(|id| {
      let entry = cfb.entry(id)?;
      if entry.kind == EntryKind::Storage && entry.name.to_ascii_lowercase().starts_with(&prefix_lower) {
        Some((entry.name.to_ascii_lowercase(), id))
      } else {
        None
      }
    })
    .collect();
  matched.sort_by(|a, b| a.0.cmp(&b.0));
  matched.into_iter().map(|(_, id)| id).collect()
}

fn read_fixed_props(cfb: &CompoundFile<'_>, storage_id: usize, header_bytes: usize) -> BTreeMap<u16, u64> {
  let mut map = BTreeMap::new();
  let Some(stream_id) = find_child_ci(cfb, storage_id, "__properties_version1.0") else {
    return map;
  };
  let Ok(data) = cfb.read_capped(stream_id, MAX_PROPS_STREAM_BYTES) else {
    return map;
  };
  if data.len() < header_bytes {
    return map;
  }
  let entries = &data[header_bytes..];
  for chunk in entries.as_chunks::<16>().0 {
    let prop_type = u16::from_le_bytes([chunk[0], chunk[1]]);
    let prop_id = u16::from_le_bytes([chunk[2], chunk[3]]);
    if matches!(prop_type, 0x0003 | 0x000B | 0x0014 | 0x0040) {
      let val = u64::from_le_bytes([
        chunk[8], chunk[9], chunk[10], chunk[11], chunk[12], chunk[13], chunk[14], chunk[15],
      ]);
      map.insert(prop_id, val);
    }
  }
  map
}

fn read_stream_prefix(
  cfb: &CompoundFile<'_>,
  stream_id: usize,
  max_bytes: usize,
  even_align: bool,
) -> Option<(Vec<u8>, bool)> {
  let entry = cfb.entry(stream_id)?;
  if entry.kind != EntryKind::Stream {
    return None;
  }
  let truncated = entry.size > max_bytes as u64;
  let mut take = entry.size.min(max_bytes as u64);
  if even_align {
    take &= !1;
  }
  let mut buf = Vec::with_capacity((take as usize).min(64 * 1024));
  cfb.copy_stream_range(stream_id, 0, take, &mut buf).ok()?;
  Some((buf, truncated))
}

fn read_mapi_string(
  cfb: &CompoundFile<'_>,
  storage_id: usize,
  prop_id: u16,
  explicit_codepage: Option<u16>,
  max_bytes: u64,
) -> Option<String> {
  let unicode_name = format!("__substg1.0_{prop_id:04X}001F");
  if let Some(stream_id) = find_child_ci(cfb, storage_id, &unicode_name)
    && let Ok(bytes) = cfb.read_capped(stream_id, max_bytes)
  {
    return Some(decode_utf16le(&bytes));
  }
  let ansi_name = format!("__substg1.0_{prop_id:04X}001E");
  if let Some(stream_id) = find_child_ci(cfb, storage_id, &ansi_name)
    && let Ok(bytes) = cfb.read_capped(stream_id, max_bytes)
  {
    return Some(decode_ansi_bytes(&bytes, explicit_codepage));
  }
  None
}

fn read_mapi_string_prefix(
  cfb: &CompoundFile<'_>,
  storage_id: usize,
  prop_id: u16,
  explicit_codepage: Option<u16>,
  max_bytes: usize,
) -> Option<(String, bool)> {
  let unicode_name = format!("__substg1.0_{prop_id:04X}001F");
  if let Some(stream_id) = find_child_ci(cfb, storage_id, &unicode_name)
    && let Some((bytes, trunc)) = read_stream_prefix(cfb, stream_id, max_bytes.saturating_mul(2), true)
  {
    return Some((decode_utf16le(&bytes), trunc));
  }
  let ansi_name = format!("__substg1.0_{prop_id:04X}001E");
  if let Some(stream_id) = find_child_ci(cfb, storage_id, &ansi_name)
    && let Some((bytes, trunc)) = read_stream_prefix(cfb, stream_id, max_bytes, false)
  {
    return Some((decode_ansi_bytes(&bytes, explicit_codepage), trunc));
  }
  None
}

fn read_mapi_binary_prefix(
  cfb: &CompoundFile<'_>,
  storage_id: usize,
  prop_id: u16,
  max_bytes: usize,
) -> Option<(Vec<u8>, bool)> {
  let name = format!("__substg1.0_{prop_id:04X}0102");
  let stream_id = find_child_ci(cfb, storage_id, &name)?;
  read_stream_prefix(cfb, stream_id, max_bytes, false)
}

fn read_mapi_html_body(
  cfb: &CompoundFile<'_>,
  storage_id: usize,
  explicit_codepage: Option<u16>,
) -> Option<(String, bool)> {
  if let Some(res) = read_mapi_string_prefix(cfb, storage_id, 0x1013, explicit_codepage, MAX_SANITIZED_BODY_BYTES) {
    return Some(res);
  }
  let (bin, trunc) = read_mapi_binary_prefix(cfb, storage_id, 0x1013, MAX_SANITIZED_BODY_BYTES)?;
  Some((decode_ansi_bytes(&bin, explicit_codepage), trunc))
}

fn extract_recipients(
  cfb: &CompoundFile<'_>,
  storage_id: usize,
  explicit_codepage: Option<u16>,
) -> (Vec<EmailAddress>, Vec<EmailAddress>) {
  let mut to = Vec::new();
  let mut cc = Vec::new();
  for recip_id in list_prefixed_storages(cfb, storage_id, "__recip_version1.0_")
    .into_iter()
    .take(100)
  {
    let fixed = read_fixed_props(cfb, recip_id, 8);
    // Mask MAPI_P1 (0x10000000) / MAPI_SUBMITTED (0x80000000) flag bits so
    // flagged BCC entries (`0x10000003`) never leak into visible `To:`.
    let recip_type = fixed.get(&0x0C15).map(|&v| (v as u32) & 0x0FFF_FFFF).unwrap_or(1);
    let name = read_mapi_string(cfb, recip_id, 0x3001, explicit_codepage, MAX_HEADER_PROP_BYTES)
      .map(|s| clean_single_line(&s))
      .filter(|s| !s.is_empty());
    let address = read_mapi_string(cfb, recip_id, 0x39FE, explicit_codepage, MAX_HEADER_PROP_BYTES)
      .or_else(|| read_mapi_string(cfb, recip_id, 0x3003, explicit_codepage, MAX_HEADER_PROP_BYTES))
      .map(|s| clean_single_line(&s))
      .unwrap_or_default();
    if name.is_none() && address.is_empty() {
      continue;
    }
    let entry = EmailAddress { name, address };
    match recip_type {
      1 => to.push(entry),
      2 => cc.push(entry),
      _ => {} // MAPI_ORIG (0) and MAPI_BCC (3) omitted from visible headers
    }
  }
  (to, cc)
}

/// Split MAPI `PR_DISPLAY_TO`/`PR_DISPLAY_CC` outside double quotes on `;`
/// first (MS-OXOMSG §2.2.1.7), falling back to unquoted `,` only when no `;`
/// exists so `"Müller, Jürgen" <j@example.de>` stays intact.
fn split_display_recipients(raw: &str) -> Vec<EmailAddress> {
  let has_unquoted_semi = split_outside_quotes(raw, ';').len() > 1;
  let delimiter = if has_unquoted_semi { ';' } else { ',' };
  split_outside_quotes(raw, delimiter)
    .into_iter()
    .map(|s| clean_single_line(&s))
    .filter(|s| !s.is_empty())
    .take(100)
    .filter_map(|entry| {
      if let (Some(lt), Some(gt)) = (entry.find('<'), entry.rfind('>'))
        && lt < gt
      {
        let name = entry[..lt].trim().trim_matches('"').trim().to_string();
        let addr = entry[lt + 1..gt].trim().to_string();
        if name.is_empty() && addr.is_empty() {
          return None;
        }
        return Some(EmailAddress {
          name: (!name.is_empty()).then_some(name),
          address: addr,
        });
      }
      if entry.contains('@') {
        Some(EmailAddress {
          name: None,
          address: entry,
        })
      } else {
        let stripped = entry.trim_matches('"').trim().to_string();
        if stripped.is_empty() {
          return None;
        }
        Some(EmailAddress {
          name: Some(stripped),
          address: String::new(),
        })
      }
    })
    .collect()
}

fn split_outside_quotes(raw: &str, delim: char) -> Vec<String> {
  let mut parts = Vec::new();
  let mut cur = String::new();
  let mut in_quotes = false;
  let mut escaped = false;
  for ch in raw.chars() {
    if escaped {
      cur.push(ch);
      escaped = false;
      continue;
    }
    if ch == '\\' && in_quotes {
      cur.push(ch);
      escaped = true;
      continue;
    }
    if ch == '"' {
      in_quotes = !in_quotes;
      cur.push(ch);
      continue;
    }
    if ch == delim && !in_quotes {
      parts.push(std::mem::take(&mut cur));
    } else {
      cur.push(ch);
    }
  }
  parts.push(cur);
  parts
}

fn decode_utf16le(bytes: &[u8]) -> String {
  let mut units: Vec<u16> = bytes
    .as_chunks::<2>()
    .0
    .iter()
    .map(|&pair| u16::from_le_bytes(pair))
    .collect();
  while units.last() == Some(&0) {
    units.pop();
  }
  String::from_utf16_lossy(&units)
}

fn decode_ansi_bytes(bytes: &[u8], explicit_codepage: Option<u16>) -> String {
  let trimmed = match bytes.iter().rposition(|&b| b != 0) {
    Some(last) => &bytes[..=last],
    None => return String::new(),
  };
  if let Some(cp) = explicit_codepage {
    if cp == 65001 {
      return String::from_utf8_lossy(trimmed).into_owned();
    }
    if let Some(label) = craft_rtf::codepage::multibyte_encoding_name(cp)
      && let Some(charset) = mail_parser::Charset::from_label(label.as_bytes())
    {
      return charset.decode(trimmed).into_owned();
    }
    if craft_rtf::codepage::is_byte_code_page(cp) {
      return trimmed
        .iter()
        .map(|&b| craft_rtf::codepage::code_page_byte(cp, b))
        .collect();
    }
  }
  if let Ok(utf8) = std::str::from_utf8(trimmed) {
    return utf8.to_string();
  }
  trimmed.iter().map(|&b| craft_rtf::codepage::cp1252(b)).collect()
}

/// Convert a Windows FILETIME (100-nanosecond ticks since 1601-01-01T00:00:00Z)
/// to an RFC 3339 UTC timestamp string.
fn filetime_to_rfc3339(filetime: u64) -> Option<String> {
  if filetime == 0 {
    return None;
  }
  const EPOCH_DIFF_SECS: i64 = 11_644_473_600;
  let total_secs = i64::try_from(filetime / 10_000_000).ok()?;
  let unix_secs = total_secs.checked_sub(EPOCH_DIFF_SECS)?;
  if !(0..=7_258_118_400).contains(&unix_secs) {
    return None;
  }
  let dt: DateTime<Utc> = Utc.timestamp_opt(0, 0).single()? + Duration::seconds(unix_secs);
  Some(dt.to_rfc3339())
}

fn clean_single_line(raw: &str) -> String {
  raw
    .chars()
    .map(|c| if c == '\r' || c == '\n' || c == '\t' { ' ' } else { c })
    .filter(|c| !c.is_control())
    .collect::<String>()
    .split_whitespace()
    .collect::<Vec<_>>()
    .join(" ")
}

/// Streaming UTF-8 + `craft_rtf::TextDecoder` wrapper with strict output cap
/// for MS-OXRTFEX `\fromhtml1` de-encapsulation.
struct RtfHtmlDecoder {
  text: TextDecoder,
  utf8_pending: Vec<u8>,
}

impl RtfHtmlDecoder {
  fn new() -> Self {
    Self {
      text: TextDecoder::new(),
      utf8_pending: Vec::new(),
    }
  }

  fn push_str_capped(out: &mut String, s: &str, max_bytes: usize, truncated: &mut bool) {
    if out.len().saturating_add(s.len()) <= max_bytes {
      out.push_str(s);
      return;
    }
    let remaining = max_bytes.saturating_sub(out.len());
    let mut cut = remaining.min(s.len());
    while cut > 0 && !s.is_char_boundary(cut) {
      cut -= 1;
    }
    out.push_str(&s[..cut]);
    *truncated = true;
  }

  fn flush_utf8(&mut self, out: &mut String, max_bytes: usize, truncated: &mut bool) {
    if self.utf8_pending.is_empty() {
      return;
    }
    let pending = std::mem::take(&mut self.utf8_pending);
    let lossy = String::from_utf8_lossy(&pending);
    Self::push_str_capped(out, &lossy, max_bytes, truncated);
  }

  fn decode_utf8_slice(&mut self, bytes: &[u8], out: &mut String, max_bytes: usize, truncated: &mut bool) {
    const CHUNK: usize = 4096;
    for chunk in bytes.chunks(CHUNK) {
      if *truncated {
        break;
      }
      self.utf8_pending.extend_from_slice(chunk);
      loop {
        match std::str::from_utf8(&self.utf8_pending) {
          Ok(valid) => {
            Self::push_str_capped(out, valid, max_bytes, truncated);
            self.utf8_pending.clear();
            break;
          }
          Err(err) => {
            let valid_up_to = err.valid_up_to();
            if valid_up_to > 0
              && let Ok(prefix) = std::str::from_utf8(&self.utf8_pending[..valid_up_to])
            {
              Self::push_str_capped(out, prefix, max_bytes, truncated);
            }
            match err.error_len() {
              Some(bad_len) => {
                Self::push_str_capped(out, "\u{FFFD}", max_bytes, truncated);
                self.utf8_pending.drain(..valid_up_to + bad_len);
              }
              None => {
                if valid_up_to > 0 {
                  self.utf8_pending.drain(..valid_up_to);
                }
                break;
              }
            }
            if *truncated {
              self.utf8_pending.clear();
              break;
            }
          }
        }
      }
    }
  }

  fn group(&mut self, out: &mut String, max_bytes: usize, truncated: &mut bool) {
    self.flush_utf8(out, max_bytes, truncated);
    let mut tmp = String::new();
    self.text.group(&mut tmp);
    if !tmp.is_empty() {
      Self::push_str_capped(out, &tmp, max_bytes, truncated);
    }
  }

  fn finish(&mut self, out: &mut String, max_bytes: usize, truncated: &mut bool) {
    self.flush_utf8(out, max_bytes, truncated);
    let mut tmp = String::new();
    self.text.finish(&mut tmp);
    if !tmp.is_empty() {
      Self::push_str_capped(out, &tmp, max_bytes, truncated);
    }
  }

  fn skip(&mut self) -> bool {
    self.text.skip()
  }

  fn unicode(&mut self, param: i32, uc: usize, out: &mut String, max_bytes: usize, truncated: &mut bool) {
    self.flush_utf8(out, max_bytes, truncated);
    let mut tmp = String::new();
    self.text.unicode(param, uc, &mut tmp);
    if !tmp.is_empty() {
      Self::push_str_capped(out, &tmp, max_bytes, truncated);
    }
  }

  fn push_char(&mut self, ch: char, out: &mut String, max_bytes: usize, truncated: &mut bool) {
    self.flush_utf8(out, max_bytes, truncated);
    let mut tmp = String::new();
    self.text.char(ch, &mut tmp);
    if !tmp.is_empty() {
      Self::push_str_capped(out, &tmp, max_bytes, truncated);
    }
  }

  fn byte(&mut self, b: u8, cp: u16, out: &mut String, max_bytes: usize, truncated: &mut bool) {
    if cp == 65001 {
      if !self.text.skip() {
        let mut flush_mb = String::new();
        self.text.finish(&mut flush_mb);
        if !flush_mb.is_empty() {
          Self::push_str_capped(out, &flush_mb, max_bytes, truncated);
        }
        self.decode_utf8_slice(&[b], out, max_bytes, truncated);
      }
      return;
    }
    self.flush_utf8(out, max_bytes, truncated);
    let mut tmp = String::new();
    self.text.byte(b, cp, &mut tmp);
    if !tmp.is_empty() {
      Self::push_str_capped(out, &tmp, max_bytes, truncated);
    }
  }

  fn bytes(&mut self, slice: &[u8], cp: u16, out: &mut String, max_bytes: usize, truncated: &mut bool) {
    if cp == 65001 {
      let mut idx = 0usize;
      while idx < slice.len() && self.text.skip() {
        idx += 1;
      }
      if idx < slice.len() {
        let mut flush_mb = String::new();
        self.text.finish(&mut flush_mb);
        if !flush_mb.is_empty() {
          Self::push_str_capped(out, &flush_mb, max_bytes, truncated);
        }
        self.decode_utf8_slice(&slice[idx..], out, max_bytes, truncated);
      }
      return;
    }
    self.flush_utf8(out, max_bytes, truncated);
    for chunk in slice.chunks(4096) {
      if *truncated {
        break;
      }
      let mut tmp = String::new();
      self.text.bytes(chunk, cp, &mut tmp);
      if !tmp.is_empty() {
        Self::push_str_capped(out, &tmp, max_bytes, truncated);
      }
    }
  }
}

/// De-encapsulate HTML from Outlook MS-OXRTFEX `\fromhtml1` RTF payloads using
/// `craft_rtf::Tokens` + `craft_rtf::TextDecoder`, bounded strictly at
/// `max_output_bytes`.
///
/// Unwraps `{\*\htmltagN ...}` destinations (never escaping an enclosing ignored
/// destination), skips `{\*\mhtmltagN ...}` rewritten duplicates per MS-OXRTFEX,
/// emits regular non-`\htmlrtf` body runs, skips `\htmlrtf ... \htmlrtf0` RTF-only
/// fallback sections, and decodes UTF-8 (`\ansicpg65001`), East-Asian multibyte
/// charsets, single-byte codepages, and `\uN` UTF-16 surrogate pairs.
pub(crate) fn extract_html_from_rtf(rtf: &[u8], max_output_bytes: usize) -> Option<(String, bool)> {
  let head = &rtf[..rtf.len().min(1024)];
  if !head.windows(9).any(|w| w == b"\\fromhtml") {
    return None;
  }

  #[derive(Clone, Copy)]
  struct GroupState {
    in_htmltag: bool,
    ignored_dest: bool,
    in_htmlrtf: bool,
    uc_skip: usize,
  }

  let mut stack: Vec<GroupState> = vec![GroupState {
    in_htmltag: false,
    ignored_dest: false,
    in_htmlrtf: false,
    uc_skip: 1,
  }];
  let mut decoder = RtfHtmlDecoder::new();
  let mut codepage: u16 = 1252;
  let mut saw_fromhtml1 = false;
  let mut saw_star = false;
  let mut out = String::new();
  let mut truncated = false;

  for token in Tokens::new(rtf) {
    if truncated {
      break;
    }
    match token {
      Token::Open => {
        saw_star = false;
        decoder.group(&mut out, max_output_bytes, &mut truncated);
        let top = *stack.last().unwrap_or(&GroupState {
          in_htmltag: false,
          ignored_dest: false,
          in_htmlrtf: false,
          uc_skip: 1,
        });
        if stack.len() < craft_rtf::MAX_GROUPS {
          stack.push(top);
        } else {
          truncated = true;
        }
      }
      Token::Close => {
        saw_star = false;
        decoder.group(&mut out, max_output_bytes, &mut truncated);
        if stack.len() > 1 {
          stack.pop();
        }
      }
      Token::Star => {
        saw_star = true;
      }
      Token::Word { name, param } => {
        let was_star = std::mem::take(&mut saw_star);
        let Some(cur) = stack.last_mut() else {
          continue;
        };
        let emitting = !cur.ignored_dest && (!cur.in_htmlrtf || cur.in_htmltag);
        match name {
          "fromhtml" => {
            if param == Some(0) {
              return None;
            }
            saw_fromhtml1 = true;
          }
          "ansicpg" => {
            if let Some(p) = param
              && let Ok(cp) = u16::try_from(p)
            {
              codepage = cp;
            }
          }
          "uc" => {
            if let Some(p) = param {
              cur.uc_skip = p.clamp(0, 16) as usize;
            }
          }
          "htmltag" => {
            // Only activate htmltag inside non-ignored destinations (never escape
            // an enclosing `{\*\mhtmltag...}` or `{\fonttbl...}` skip group).
            if !cur.ignored_dest {
              cur.in_htmltag = true;
            }
          }
          "htmlrtf" => {
            // `\htmlrtf` or `\htmlrtf1` suppresses RTF fallback until `\htmlrtf0`.
            cur.in_htmlrtf = param.unwrap_or(1) != 0;
          }
          // Non-starred RTF destinations skipped per `craft_rtf::read::SKIP`, plus
          // `mhtmltag` (MS-OXRTFEX rewritten duplicate paired with `htmltag`).
          "mhtmltag" | "fonttbl" | "colortbl" | "stylesheet" | "info" | "pict" | "object" | "header" | "headerl"
          | "headerr" | "headerf" | "footer" | "footerl" | "footerr" | "footerf" | "footnote" | "listtable"
          | "listoverridetable" | "rsidtbl" | "generator" | "themedata" | "colorschememapping" | "latentstyles"
          | "datastore" | "xmlnstbl" | "fldinst" | "revtbl" | "filetbl" | "annotation" | "bkmkstart" | "bkmkend"
          | "listtext" | "pntext" | "pntxta" | "pntxtb" => {
            cur.ignored_dest = true;
          }
          "par" | "line" => {
            if emitting && !decoder.skip() {
              decoder.push_char('\n', &mut out, max_output_bytes, &mut truncated);
            }
          }
          "tab" => {
            if emitting && !decoder.skip() {
              decoder.push_char('\t', &mut out, max_output_bytes, &mut truncated);
            }
          }
          "u" => {
            if emitting && let Some(raw_u) = param {
              decoder.unicode(raw_u, cur.uc_skip, &mut out, max_output_bytes, &mut truncated);
            }
          }
          _ => {
            if was_star {
              cur.ignored_dest = true;
            } else if emitting {
              // Consume one `\uN` fallback slot for character-producing control words.
              let special_char = match name {
                "emdash" => Some('\u{2014}'),
                "endash" => Some('\u{2013}'),
                "lquote" => Some('\u{2018}'),
                "rquote" => Some('\u{2019}'),
                "ldblquote" => Some('\u{201C}'),
                "rdblquote" => Some('\u{201D}'),
                _ => None,
              };
              if let Some(ch) = special_char
                && !decoder.skip()
              {
                decoder.push_char(ch, &mut out, max_output_bytes, &mut truncated);
              }
            }
          }
        }
      }
      Token::Hex(b) => {
        saw_star = false;
        let Some(cur) = stack.last() else {
          continue;
        };
        if cur.ignored_dest || (cur.in_htmlrtf && !cur.in_htmltag) {
          continue;
        }
        decoder.byte(b, codepage, &mut out, max_output_bytes, &mut truncated);
      }
      Token::Symbol(b) => {
        saw_star = false;
        let Some(cur) = stack.last() else {
          continue;
        };
        if cur.ignored_dest || (cur.in_htmlrtf && !cur.in_htmltag) {
          continue;
        }
        if decoder.skip() {
          continue;
        }
        match b {
          b'{' | b'}' | b'\\' => decoder.push_char(b as char, &mut out, max_output_bytes, &mut truncated),
          b'~' => decoder.push_char('\u{00A0}', &mut out, max_output_bytes, &mut truncated),
          b'_' => decoder.push_char('\u{2011}', &mut out, max_output_bytes, &mut truncated),
          b'\r' | b'\n' => decoder.push_char('\n', &mut out, max_output_bytes, &mut truncated),
          _ => {}
        }
      }
      Token::Text(bytes) => {
        saw_star = false;
        let Some(cur) = stack.last() else {
          continue;
        };
        if cur.ignored_dest || (cur.in_htmlrtf && !cur.in_htmltag) {
          continue;
        }
        decoder.bytes(bytes, codepage, &mut out, max_output_bytes, &mut truncated);
      }
      Token::Bin(_) => {
        saw_star = false;
      }
    }
  }

  decoder.finish(&mut out, max_output_bytes, &mut truncated);

  if !saw_fromhtml1 || out.trim().is_empty() {
    None
  } else {
    Some((out, truncated))
  }
}

/// Decompress MS-OXRTFCP (`PR_RTF_COMPRESSED`) bytes with a strict output cap
/// defending against LZFu compression bombs.
pub(crate) fn decompress_oxrtfcp(data: &[u8], max_output_bytes: usize) -> Result<(Vec<u8>, bool), &'static str> {
  if data.len() < 16 {
    return Err("compressed RTF header truncated");
  }
  let comp_size = u32::from_le_bytes([data[0], data[1], data[2], data[3]]) as usize;
  let raw_size = u32::from_le_bytes([data[4], data[5], data[6], data[7]]) as usize;
  let magic = u32::from_le_bytes([data[8], data[9], data[10], data[11]]);

  let payload_end = comp_size.saturating_add(4).min(data.len());
  if payload_end < 16 {
    return Err("invalid compressed RTF length");
  }
  let payload = &data[16..payload_end];

  match magic {
    LZFU_MAGIC_UNCOMPRESSED => {
      let target = raw_size.min(payload.len());
      let truncated = target > max_output_bytes;
      let len = target.min(max_output_bytes);
      Ok((payload[..len].to_vec(), truncated))
    }
    LZFU_MAGIC_COMPRESSED => {
      let mut dict = [0_u8; 4096];
      let init_len = LZFU_INIT_DICT.len();
      dict[..init_len].copy_from_slice(LZFU_INIT_DICT);
      let mut write_pos = init_len;

      let cap = raw_size.min(max_output_bytes);
      let mut out = Vec::with_capacity(cap.min(64 * 1024));
      let mut truncated = raw_size > max_output_bytes;
      let mut pos = 0usize;

      'outer: while pos < payload.len() && out.len() < cap {
        let flags = payload[pos];
        pos += 1;
        for bit in 0..8 {
          if pos >= payload.len() || out.len() >= cap {
            break 'outer;
          }
          if (flags & (1 << bit)) != 0 {
            if pos + 2 > payload.len() {
              break 'outer;
            }
            let hi = payload[pos] as usize;
            let lo = payload[pos + 1] as usize;
            pos += 2;
            let offset = (hi << 4) | (lo >> 4);
            let length = (lo & 0x0F) + 2;
            if offset == write_pos {
              break 'outer;
            }
            for step in 0..length {
              if out.len() >= max_output_bytes {
                truncated = true;
                break 'outer;
              }
              let byte = dict[(offset + step) & 0x0FFF];
              dict[write_pos] = byte;
              write_pos = (write_pos + 1) & 0x0FFF;
              out.push(byte);
            }
          } else {
            if out.len() >= max_output_bytes {
              truncated = true;
              break 'outer;
            }
            let byte = payload[pos];
            pos += 1;
            dict[write_pos] = byte;
            write_pos = (write_pos + 1) & 0x0FFF;
            out.push(byte);
          }
        }
      }

      Ok((out, truncated))
    }
    _ => Err("unsupported RTF compression magic"),
  }
}
