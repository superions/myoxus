// SPDX-FileCopyrightText: 2027 Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Hardened RFC 5322 / MIME `.eml` parser built on pure-Rust `mail-parser`.
//!
//! Supports RFC 2047 international headers (German umlauts, UTF-8, ISO-8859-1,
//! Windows-1252, multi-byte encodings), `multipart/alternative`,
//! `multipart/related` and `multipart/mixed` local `cid:` inline images,
//! `multipart/mixed` file attachments, and nested forwarded `message/rfc822`
//! parts capped strictly at [`MAX_EMAIL_NESTING_DEPTH`] and
//! [`MAX_EMAIL_TOTAL_NESTED_MESSAGES`].

use std::collections::{BTreeMap, BTreeSet};

use mail_parser::{AddressList, MessageParser, MessagePart, MessageRef, PartId, PartKind};

use crate::mime_policy::{detect_mime, looks_like_rfc5322_email};

use super::blocks::{EmailBlock, EmailInline, build_email_search_text, format_address_list};
use super::sanitize::{
  MAX_INLINE_IMAGE_BYTES, MAX_SANITIZED_BODY_BYTES, normalize_content_id, sanitize_html_to_blocks,
  sanitize_inline_image, sanitize_plain_text_to_blocks,
};
use super::{
  EmailAddress, EmailAttachment, EmailFormat, EmailInlineImage, EmailParseError, EmailWarning, MAX_EMAIL_ATTACHMENTS,
  MAX_EMAIL_INLINE_IMAGES, MAX_EMAIL_NESTING_DEPTH, MAX_EMAIL_SINGLE_ATTACHMENT_BYTES, MAX_EMAIL_TOTAL_BLOCKS,
  MAX_EMAIL_TOTAL_EXTRACTED_BYTES, MAX_EMAIL_TOTAL_NESTED_MESSAGES, MAX_EMAIL_UPLOAD_BYTES, ParsedEmail,
  sanitize_attachment_filename,
};

/// Maximum candidate `cid:` parts inspected per message scope before stopping.
const MAX_CANDIDATE_CID_PARTS_PER_MSG: usize = 128;

/// Parse an RFC 5322 / MIME `.eml` payload under strict DoS and security bounds.
pub(crate) fn parse_eml(bytes: &[u8]) -> Result<ParsedEmail, EmailParseError> {
  if bytes.is_empty() {
    return Err(EmailParseError::EmptyMessage);
  }
  if bytes.len() > MAX_EMAIL_UPLOAD_BYTES {
    return Err(EmailParseError::TooLarge);
  }
  if !looks_like_rfc5322_email(bytes) {
    return Err(EmailParseError::InvalidEml(
      "input does not contain a valid RFC 5322 header block".to_string(),
    ));
  }

  let parsed = MessageParser::new()
    .parse(bytes)
    .ok_or_else(|| EmailParseError::InvalidEml("failed to parse RFC 5322 message".to_string()))?;

  let mut state = EmlAccum::default();
  let root = parsed.root();

  let subject = clean_header_text(root.subject().unwrap_or_default());
  let from = extract_addresses(root.from());
  let to = extract_addresses(root.to());
  let cc = extract_addresses(root.cc());
  let date_iso = root.date().filter(|d| d.is_valid()).map(|d| d.to_rfc3339());
  let message_id = root.message_id().map(clean_header_text).filter(|s| !s.is_empty());

  extract_message_content(root, 0, &mut state);

  let warnings = state
    .warnings
    .into_iter()
    .map(|(code, count)| EmailWarning { code, count })
    .collect();

  let mut result = ParsedEmail {
    format: EmailFormat::Eml,
    subject,
    from,
    to,
    cc,
    date_iso,
    date_raw: None,
    message_id,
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
struct EmlAccum {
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

impl EmlAccum {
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

fn extract_message_content(msg: MessageRef<'_>, depth: usize, state: &mut EmlAccum) {
  let msg_seq = state.message_seq;
  state.message_seq = state.message_seq.saturating_add(1);

  // Collect direct leaf parts belonging to THIS message scope (not recursing
  // into nested `message/rfc822` parts, which are handled separately below).
  let mut scope_parts: Vec<MessagePart<'_>> = Vec::new();
  let mut seen_ids: BTreeSet<PartId> = BTreeSet::new();
  for part in msg.parts() {
    if matches!(part.kind(), PartKind::Multipart) {
      continue;
    }
    if seen_ids.insert(part.id()) {
      scope_parts.push(part);
    }
  }

  // 1. Collect candidate local `cid:` inline images across BOTH `multipart/related`
  //    and `multipart/mixed` inline media parts (e.g. Apple Mail / Thunderbird),
  //    bounded strictly against remaining cumulative extracted-byte budget.
  let mut candidate_cids: BTreeMap<String, (Option<String>, String, Vec<u8>)> = BTreeMap::new();
  let mut candidate_bytes = 0usize;
  let candidate_budget = MAX_EMAIL_TOTAL_EXTRACTED_BYTES.saturating_sub(state.total_extracted_bytes);
  let mut cid_set = BTreeSet::new();
  let mut cid_scanned = 0usize;
  for part in &scope_parts {
    if part.is_message() || matches!(part.kind(), PartKind::Text | PartKind::Html) {
      continue;
    }
    let Some(raw_cid) = part.content_id() else {
      continue;
    };
    let Some(cid) = normalize_content_id(raw_cid) else {
      continue;
    };
    if cid_scanned >= MAX_CANDIDATE_CID_PARTS_PER_MSG || candidate_cids.len() >= MAX_EMAIL_INLINE_IMAGES {
      break;
    }
    if candidate_cids.contains_key(&cid) {
      continue;
    }
    cid_scanned += 1;
    // O(1) encoded-size preflight prevents allocating huge malformed Base64 bodies.
    if part.raw_body().len() > MAX_INLINE_IMAGE_BYTES.saturating_mul(2) {
      state.warn("inline_image_skipped_oversized");
      continue;
    }
    let raw_bytes = part.decoded();
    if raw_bytes.len() > MAX_INLINE_IMAGE_BYTES {
      state.warn("inline_image_skipped_oversized");
      continue;
    }
    let declared_mime = part_mime_string(part);
    let clean_name = part.attachment_name().map(sanitize_attachment_filename);
    // Pass `""` when no filename exists so a synthetic extension never overrides
    // `declared_mime = "image/svg+xml"`.
    if let Some((clean_mime, clean_bytes)) =
      sanitize_inline_image(raw_bytes.as_ref(), &declared_mime, clean_name.as_deref().unwrap_or(""))
    {
      if candidate_bytes.saturating_add(clean_bytes.len()) > candidate_budget {
        state.truncated = true;
        state.warn("extracted_bytes_limit_exceeded");
        break;
      }
      candidate_bytes += clean_bytes.len();
      cid_set.insert(cid.clone());
      candidate_cids.insert(cid, (clean_name, clean_mime, clean_bytes));
    }
  }

  // 2. Render body: ONLY send true `PartKind::Html` parts through HTML sanitizer.
  //    `mail-parser` 1.1 includes `PartKind::Text` stand-ins in `html_body()`
  //    for plain-text-only messages, so filtering by `PartKind` prevents
  //    corrupting plain-text paragraphs, quotes, and `<email@host>` text.
  let html_combined = collect_text_parts(
    msg.html_body().filter(|p| matches!(p.kind(), PartKind::Html)),
    &mut state.truncated,
  );
  let mut referenced_cids = BTreeSet::new();
  let mut body_emitted = false;
  let remaining_blocks = state.remaining_blocks();
  if remaining_blocks > 0 && !html_combined.trim().is_empty() {
    let mut sanitized = sanitize_html_to_blocks(&html_combined, &cid_set, remaining_blocks);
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
  if !body_emitted && state.remaining_blocks() > 0 {
    let plain_combined = collect_text_parts(
      msg.text_body().filter(|p| matches!(p.kind(), PartKind::Text)),
      &mut state.truncated,
    );
    if !plain_combined.trim().is_empty() {
      let sanitized = sanitize_plain_text_to_blocks(&plain_combined, state.remaining_blocks());
      state.truncated |= sanitized.truncated;
      state.total_blocks += sanitized.emitted_blocks;
      state.body_blocks.extend(sanitized.blocks);
    }
  }

  // Retain only sanitized inline images actually referenced in this message's HTML.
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
    if let Some((opt_name, mime, bytes)) = candidate_cids.remove(raw_cid) {
      if state.total_extracted_bytes.saturating_add(bytes.len()) > MAX_EMAIL_TOTAL_EXTRACTED_BYTES {
        state.truncated = true;
        state.warn("extracted_bytes_limit_exceeded");
        break;
      }
      state.total_extracted_bytes += bytes.len();
      let filename =
        opt_name.unwrap_or_else(|| sanitize_attachment_filename(&format!("{raw_cid}.{}", ext_for_inline_mime(&mime))));
      state.inline_cids_added.insert(scoped_cid.clone());
      state.inline_images.push(EmailInlineImage {
        content_id: scoped_cid,
        filename,
        mime,
        bytes,
      });
    }
  }
  // Free unreferenced candidate buffers before recursing into nested messages.
  drop(candidate_cids);

  // 3. Process file attachments (including non-CID inline media in `multipart/mixed`)
  //    and nested forwarded `message/rfc822` parts.
  let mut attachment_seq = 0usize;
  for part in &scope_parts {
    if part.is_message() {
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
      if let Some(nested) = part.nested() {
        state.nested_messages_processed += 1;
        push_forwarded_header_blocks(nested, state);
        extract_message_content(nested, depth + 1, state);
      }
      continue;
    }

    // Skip primary text/html body parts that are not explicit attachments.
    if !part.is_attachment() && matches!(part.kind(), PartKind::Text | PartKind::Html) {
      continue;
    }

    // Skip parts already embedded inline via `cid:` in this message.
    if let Some(cid) = part.content_id().and_then(normalize_content_id)
      && referenced_cids.contains(&cid)
    {
      continue;
    }

    if state.attachments.len() >= MAX_EMAIL_ATTACHMENTS {
      state.truncated = true;
      state.warn("attachment_limit_exceeded");
      continue;
    }
    if part.raw_body().len() > MAX_EMAIL_SINGLE_ATTACHMENT_BYTES.saturating_mul(2) {
      state.truncated = true;
      state.warn("attachment_oversized_skipped");
      continue;
    }

    let payload = part.decoded();
    if payload.len() > MAX_EMAIL_SINGLE_ATTACHMENT_BYTES {
      state.truncated = true;
      state.warn("attachment_oversized_skipped");
      continue;
    }
    if state.total_extracted_bytes.saturating_add(payload.len()) > MAX_EMAIL_TOTAL_EXTRACTED_BYTES {
      state.truncated = true;
      state.warn("extracted_bytes_limit_exceeded");
      continue;
    }

    attachment_seq += 1;
    let declared_mime = part_mime_string(part);
    let raw_name = part
      .attachment_name()
      .map(str::to_string)
      .unwrap_or_else(|| format!("attachment-{attachment_seq}.bin"));
    let filename = sanitize_attachment_filename(&raw_name);
    let detected = detect_mime(payload.as_ref(), &filename, &declared_mime);
    let content_id = part.content_id().and_then(normalize_content_id);

    state.total_extracted_bytes += payload.len();
    state.attachments.push(EmailAttachment {
      filename,
      declared_mime,
      detected_mime: detected.effective_mime,
      bytes: payload.into_owned(),
      content_id,
    });
  }
}

pub(crate) fn scoped_content_id(msg_seq: usize, cid: &str) -> String {
  if msg_seq == 0 {
    cid.to_string()
  } else {
    format!("m{msg_seq}:{cid}")
  }
}

pub(crate) fn scope_inline_image_cids(blocks: &mut [EmailBlock], msg_seq: usize) {
  for block in blocks {
    match block {
      EmailBlock::InlineImage { content_id, .. } => {
        *content_id = scoped_content_id(msg_seq, content_id);
      }
      EmailBlock::List { items, .. } => {
        for item in items {
          scope_inline_image_cids(&mut item.children, msg_seq);
        }
      }
      _ => {}
    }
  }
}

pub(crate) fn ext_for_inline_mime(mime: &str) -> &'static str {
  match mime {
    "image/png" => "png",
    "image/jpeg" => "jpg",
    "image/gif" => "gif",
    "image/webp" => "webp",
    "image/svg+xml" => "svg",
    _ => "bin",
  }
}

fn push_forwarded_header_blocks(nested: MessageRef<'_>, state: &mut EmlAccum) {
  state.push_meta_block(EmailBlock::Divider);
  let subject = clean_header_text(nested.subject().unwrap_or_default());
  let title = if subject.is_empty() {
    "Forwarded message".to_string()
  } else {
    format!("Forwarded message: {subject}")
  };
  state.push_meta_block(EmailBlock::Heading {
    level: 3,
    text: vec![EmailInline::plain(title)],
  });

  let from = extract_addresses(nested.from());
  let to = extract_addresses(nested.to());
  let date = nested.date().filter(|d| d.is_valid()).map(|d| d.to_rfc3339());
  let mut meta_parts = Vec::new();
  if !from.is_empty() {
    meta_parts.push(format!("From: {}", format_address_list(&from)));
  }
  if !to.is_empty() {
    meta_parts.push(format!("To: {}", format_address_list(&to)));
  }
  if let Some(d) = date {
    meta_parts.push(format!("Date: {d}"));
  }
  if !meta_parts.is_empty() {
    state.push_meta_block(EmailBlock::Quote {
      text: vec![EmailInline::plain(meta_parts.join(" | "))],
    });
  }
}

fn collect_text_parts<'m>(parts: impl Iterator<Item = MessagePart<'m>>, truncated: &mut bool) -> String {
  let mut combined = String::new();
  for part in parts {
    let remaining = MAX_SANITIZED_BODY_BYTES.saturating_sub(combined.len());
    if remaining == 0 {
      *truncated = true;
      break;
    }
    // Request `remaining + 1` bytes so exceeding the cap is reliably detected.
    let Some(text) = part.text_prefix_bytes(remaining.saturating_add(1)) else {
      continue;
    };
    if !combined.is_empty() && !text.is_empty() {
      combined.push('\n');
    }
    let avail = MAX_SANITIZED_BODY_BYTES.saturating_sub(combined.len());
    if text.len() > avail {
      let mut cut = avail;
      while cut > 0 && !text.is_char_boundary(cut) {
        cut -= 1;
      }
      combined.push_str(&text[..cut]);
      *truncated = true;
      break;
    }
    combined.push_str(&text);
  }
  combined
}

pub(crate) fn extract_addresses(list: Option<AddressList<'_>>) -> Vec<EmailAddress> {
  let Some(list) = list else {
    return Vec::new();
  };
  list
    .mailboxes()
    .take(100)
    .filter_map(|mb| {
      let addr = mb.address().map(clean_header_text).unwrap_or_default();
      let name = mb.name().map(clean_header_text).filter(|s| !s.is_empty());
      if addr.is_empty() && name.is_none() {
        return None;
      }
      Some(EmailAddress { name, address: addr })
    })
    .collect()
}

fn part_mime_string(part: &MessagePart<'_>) -> String {
  match part.content_type() {
    Some(ct) => match ct.subtype() {
      Some(sub) if !sub.is_empty() => format!("{}/{}", ct.ctype(), sub),
      _ => ct.ctype().to_string(),
    },
    None => "application/octet-stream".to_string(),
  }
}

pub(crate) fn clean_header_text(raw: &str) -> String {
  raw
    .chars()
    .map(|c| if c == '\r' || c == '\n' || c == '\t' { ' ' } else { c })
    .filter(|c| !c.is_control())
    .collect::<String>()
    .split_whitespace()
    .collect::<Vec<_>>()
    .join(" ")
}
