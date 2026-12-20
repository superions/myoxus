// SPDX-License-Identifier: AGPL-3.0-or-later
//! Pure Git-Sync document format contracts, canonical Myoxus content hashing
//! (`M_L`), and bounded scrubbed file-diagnostic helpers.
//!
//! Canonical hashes (`M_L`) are independent of random Yjs client IDs, random
//! block/element IDs, and wall-clock timestamps so Run 2 after an Office or
//! BinaryDocument import converges to an exact 0-commit no-op.

use std::collections::{BTreeMap, HashMap};

use myoxus_domain::git_sync::{GitSyncFileDiagnostic, GitSyncFileDiagnosticKind, GitSyncSourceFormat};
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use yjs::edgeless::{EdgelessDeckSnapshot, EdgelessSlideElement, read_edgeless_deck};

/// Hard cap on per-run diagnostics persisted in `git_sync_runs.file_diagnostics_json`.
pub const MAX_FILE_DIAGNOSTICS: usize = 200;

/// Maximum UTF-8 byte length of one scrubbed diagnostic message.
const MAX_DIAGNOSTIC_MESSAGE_BYTES: usize = 256;

/// Canonical filename extension preserved for outbound non-Markdown document
/// bindings when renamed or moved in Myoxus.
pub fn default_extension_for_source_format(format: GitSyncSourceFormat) -> Option<&'static str> {
  match format {
    GitSyncSourceFormat::Markdown => Some("md"),
    GitSyncSourceFormat::Docx => Some("docx"),
    GitSyncSourceFormat::Odt => Some("odt"),
    GitSyncSourceFormat::Pptx => Some("pptx"),
    GitSyncSourceFormat::BinaryDocument => None,
  }
}

/// Scrub a diagnostic message of control characters, embedded URL credentials,
/// host filesystem paths, and excessive payload length before persisting it in
/// `file_diagnostics_json`.
pub fn scrub_diagnostic_message(raw: &str) -> String {
  let mut collapsed = String::with_capacity(raw.len().min(MAX_DIAGNOSTIC_MESSAGE_BYTES));
  let mut prev_space = false;
  for ch in raw.chars() {
    if ch.is_control() {
      if !prev_space && !collapsed.is_empty() {
        collapsed.push(' ');
        prev_space = true;
      }
    } else if ch.is_whitespace() {
      if !prev_space && !collapsed.is_empty() {
        collapsed.push(' ');
        prev_space = true;
      }
    } else {
      collapsed.push(ch);
      prev_space = false;
    }
  }
  let trimmed = collapsed.trim();
  let redacted_urls = redact_embedded_url_credentials(trimmed);
  let redacted = redact_filesystem_paths(&redacted_urls);
  truncate_utf8(&redacted, MAX_DIAGNOSTIC_MESSAGE_BYTES)
}

/// Append one scrubbed [`GitSyncFileDiagnostic`] if `diagnostics.len() < MAX_FILE_DIAGNOSTICS`.
/// Returns `true` when appended and `false` when the 200-entry cap was reached.
pub fn push_bounded_diagnostic(
  diagnostics: &mut Vec<GitSyncFileDiagnostic>,
  repo_path: String,
  kind: GitSyncFileDiagnosticKind,
  detected_mime: Option<String>,
  message: impl AsRef<str>,
) -> bool {
  if diagnostics.len() >= MAX_FILE_DIAGNOSTICS {
    return false;
  }
  let clean_mime = detected_mime
    .map(|value| scrub_diagnostic_message(&value))
    .filter(|value| !value.is_empty());
  diagnostics.push(GitSyncFileDiagnostic {
    repo_path,
    kind,
    detected_mime: clean_mime,
    message: scrub_diagnostic_message(message.as_ref()),
  });
  true
}

/// Extend `target` with scrubbed diagnostics while strictly respecting
/// [`MAX_FILE_DIAGNOSTICS`].
pub fn extend_bounded_diagnostics(
  target: &mut Vec<GitSyncFileDiagnostic>,
  incoming: impl IntoIterator<Item = GitSyncFileDiagnostic>,
) {
  for entry in incoming {
    if !push_bounded_diagnostic(target, entry.repo_path, entry.kind, entry.detected_mime, &entry.message) {
      break;
    }
  }
}

/// Deterministic canonical Myoxus-side content hash (`M_L`) for `.docx` / `.odt`
/// document bindings, computed over canonical [`myoxus_public_render::PublicDocIr`]
/// plus referenced workspace blob checksums.
///
/// Independent of random Yjs client IDs, random block IDs, workspace/doc UUIDs,
/// and timestamps.
pub fn canonical_doc_ir_hash(
  yjs_payload: &[u8],
  fallback_title: &str,
  blob_checksums: &BTreeMap<String, String>,
) -> Result<String, String> {
  let ir =
    myoxus_public_render::document_from_yjs_for_editing(Uuid::nil(), Uuid::nil(), fallback_title, "", yjs_payload)?;
  let mut doc_value = serde_json::to_value(&ir.document).map_err(|error| format!("serialize PublicDocIr: {error}"))?;
  normalize_public_doc_value(&mut doc_value, blob_checksums);

  let mut asset_keys = std::collections::BTreeSet::new();
  if let Ok(refs) = yjs::extract_portable_asset_references(yjs_payload) {
    for asset in refs {
      asset_keys.insert(asset.source_key);
    }
  }
  for candidate in myoxus_public_render::resolve_asset_candidates(&ir) {
    asset_keys.insert(candidate.blob_key);
  }
  let mut resolved_assets = Vec::with_capacity(asset_keys.len());
  for key in asset_keys {
    let digest_or_key = blob_checksums
      .get(&key)
      .map(|checksum| format!("sha256:{}", checksum.to_ascii_lowercase()))
      .unwrap_or_else(|| format!("raw:{key}"));
    resolved_assets.push(digest_or_key);
  }
  resolved_assets.sort();

  let mut hasher = Sha256::new();
  hasher.update(b"myoxus-git-sync-doc-ir-v1\0");
  hash_canonical_json(&mut hasher, &doc_value);
  hasher.update(b"\0assets\0");
  for asset in resolved_assets {
    hasher.update((asset.len() as u64).to_be_bytes());
    hasher.update(asset.as_bytes());
  }
  Ok(hex::encode(hasher.finalize()))
}

/// Deterministic canonical Myoxus-side content hash (`M_L`) for `.pptx`
/// Edgeless presentation bindings, computed over canonical
/// [`EdgelessDeckSnapshot`] plus referenced workspace blob checksums.
///
/// Normalizes random `surface_id`, frame/element IDs (via deterministic
/// positional remapping that preserves group/connector topology), sorted child
/// ID lists, `-0.0` floats, and referenced blob checksums.
pub fn canonical_edgeless_deck_hash(
  yjs_payload: &[u8],
  blob_checksums: &BTreeMap<String, String>,
) -> Result<String, String> {
  let mut deck = read_edgeless_deck(yjs_payload).map_err(|error| format!("decode Edgeless deck: {error}"))?;
  let referenced_keys = crate::pptx::export::collect_referenced_blob_keys(&deck);

  normalize_edgeless_deck(&mut deck, blob_checksums);
  let mut deck_value =
    serde_json::to_value(&deck).map_err(|error| format!("serialize EdgelessDeckSnapshot: {error}"))?;
  normalize_json_numbers(&mut deck_value);

  let mut resolved_assets = Vec::with_capacity(referenced_keys.len());
  for key in referenced_keys {
    let digest_or_key = blob_checksums
      .get(&key)
      .map(|checksum| format!("sha256:{}", checksum.to_ascii_lowercase()))
      .unwrap_or_else(|| format!("raw:{key}"));
    resolved_assets.push(digest_or_key);
  }
  resolved_assets.sort();

  let mut hasher = Sha256::new();
  hasher.update(b"myoxus-git-sync-edgeless-deck-v1\0");
  hash_canonical_json(&mut hasher, &deck_value);
  hasher.update(b"\0assets\0");
  for asset in resolved_assets {
    hasher.update((asset.len() as u64).to_be_bytes());
    hasher.update(asset.as_bytes());
  }
  Ok(hex::encode(hasher.finalize()))
}

/// Canonical `M_L` hash for a `binary_document` binding from its raw blob bytes.
pub fn canonical_binary_document_hash_from_bytes(bytes: &[u8]) -> String {
  hex::encode(Sha256::digest(bytes))
}

/// Canonical `M_L` hash for a `binary_document` binding from a verified SHA-256
/// hex blob checksum stored in `blobs.checksum`.
pub fn canonical_binary_document_hash_from_checksum(checksum: &str) -> String {
  checksum.trim().to_ascii_lowercase()
}

fn normalize_public_doc_value(value: &mut Value, blob_checksums: &BTreeMap<String, String>) {
  match value {
    Value::Object(map) => {
      map.remove("block_id");
      map.remove("blockId");
      map.remove("workspace_id");
      map.remove("doc_id");
      map.remove("public_mode");
      map.remove("metadata_badges");
      for (key, child) in map.iter_mut() {
        if matches!(
          key.as_str(),
          "source" | "source_id" | "sourceId" | "blob_key" | "blobKey"
        ) && let Some(raw) = child.as_str()
          && let Some(checksum) = blob_checksums.get(raw)
        {
          *child = Value::String(format!("blob-sha256:{}", checksum.to_ascii_lowercase()));
          continue;
        }
        normalize_public_doc_value(child, blob_checksums);
      }
    }
    Value::Array(items) => {
      for item in items {
        normalize_public_doc_value(item, blob_checksums);
      }
    }
    _ => {}
  }
}

fn normalize_edgeless_deck(deck: &mut EdgelessDeckSnapshot, blob_checksums: &BTreeMap<String, String>) {
  deck.surface_id = None;

  let mut id_map: HashMap<String, String> = HashMap::new();
  for (idx, frame) in deck.frames.iter().enumerate() {
    id_map.insert(frame.id.clone(), format!("frame:{idx}"));
  }
  let mut el_counter = 0usize;
  for frame in &deck.frames {
    for el in &frame.elements {
      id_map.entry(el.id().to_string()).or_insert_with(|| {
        let label = format!("el:{el_counter}");
        el_counter += 1;
        label
      });
    }
  }
  for el in &deck.unframed_elements {
    id_map.entry(el.id().to_string()).or_insert_with(|| {
      let label = format!("el:{el_counter}");
      el_counter += 1;
      label
    });
  }

  let remap = |raw: &str| id_map.get(raw).cloned().unwrap_or_else(|| raw.to_string());

  for (frame_idx, frame) in deck.frames.iter_mut().enumerate() {
    frame.id = remap(&frame.id);
    frame.index = format!("f:{frame_idx}");
    if frame.presentation_index.is_some() {
      frame.presentation_index = Some(format!("p:{frame_idx}"));
    }
    for child_id in &mut frame.explicit_child_ids {
      *child_id = remap(child_id);
    }
    frame.explicit_child_ids.sort();
    for (el_idx, el) in frame.elements.iter_mut().enumerate() {
      normalize_edgeless_element(el, &format!("z:{el_idx}"), &remap, blob_checksums);
    }
  }
  for (el_idx, el) in deck.unframed_elements.iter_mut().enumerate() {
    normalize_edgeless_element(el, &format!("u:{el_idx}"), &remap, blob_checksums);
  }
}

fn normalize_edgeless_element(
  el: &mut EdgelessSlideElement,
  canonical_index: &str,
  remap: &dyn Fn(&str) -> String,
  blob_checksums: &BTreeMap<String, String>,
) {
  match el {
    EdgelessSlideElement::EdgelessText(item) => {
      item.id = remap(&item.id);
      item.index = canonical_index.to_string();
    }
    EdgelessSlideElement::Image(item) => {
      item.id = remap(&item.id);
      item.index = canonical_index.to_string();
      if let Some(checksum) = blob_checksums.get(&item.source_id) {
        item.source_id = format!("blob-sha256:{}", checksum.to_ascii_lowercase());
      }
    }
    EdgelessSlideElement::Note(item) => {
      item.id = remap(&item.id);
      item.index = canonical_index.to_string();
    }
    EdgelessSlideElement::Shape(item) => {
      item.id = remap(&item.id);
      item.index = canonical_index.to_string();
    }
    EdgelessSlideElement::SurfaceText(item) => {
      item.id = remap(&item.id);
      item.index = canonical_index.to_string();
    }
    EdgelessSlideElement::Connector(item) => {
      item.id = remap(&item.id);
      item.index = canonical_index.to_string();
      if let Some(id) = item.source.id.as_deref() {
        item.source.id = Some(remap(id));
      }
      if let Some(id) = item.target.id.as_deref() {
        item.target.id = Some(remap(id));
      }
    }
    EdgelessSlideElement::Group(item) => {
      item.id = remap(&item.id);
      item.index = canonical_index.to_string();
      for child_id in &mut item.child_ids {
        *child_id = remap(child_id);
      }
      item.child_ids.sort();
    }
    EdgelessSlideElement::Code(item) => {
      item.id = remap(&item.id);
      item.index = canonical_index.to_string();
    }
    EdgelessSlideElement::Latex(item) => {
      item.id = remap(&item.id);
      item.index = canonical_index.to_string();
    }
    EdgelessSlideElement::Mermaid(item) => {
      item.id = remap(&item.id);
      item.index = canonical_index.to_string();
    }
    EdgelessSlideElement::Bpmn(item) => {
      item.id = remap(&item.id);
      item.index = canonical_index.to_string();
    }
  }
}

fn normalize_json_numbers(value: &mut Value) {
  match value {
    Value::Number(num) => {
      if let Some(f) = num.as_f64()
        && f == 0.0
      {
        *value = Value::from(0.0_f64);
      }
    }
    Value::Array(items) => {
      for item in items {
        normalize_json_numbers(item);
      }
    }
    Value::Object(map) => {
      for child in map.values_mut() {
        normalize_json_numbers(child);
      }
    }
    _ => {}
  }
}

fn hash_canonical_json(hasher: &mut Sha256, value: &Value) {
  match value {
    Value::Null => hasher.update(b"n"),
    Value::Bool(b) => hasher.update(if *b { b"t" } else { b"f" }),
    Value::Number(num) => {
      let s = num.to_string();
      hasher.update(b"d");
      hasher.update((s.len() as u64).to_be_bytes());
      hasher.update(s.as_bytes());
    }
    Value::String(s) => {
      hasher.update(b"s");
      hasher.update((s.len() as u64).to_be_bytes());
      hasher.update(s.as_bytes());
    }
    Value::Array(items) => {
      hasher.update(b"[");
      hasher.update((items.len() as u64).to_be_bytes());
      for item in items {
        hash_canonical_json(hasher, item);
      }
      hasher.update(b"]");
    }
    Value::Object(map) => {
      let mut keys: Vec<&String> = map.keys().collect();
      keys.sort();
      hasher.update(b"{");
      hasher.update((keys.len() as u64).to_be_bytes());
      for key in keys {
        hasher.update((key.len() as u64).to_be_bytes());
        hasher.update(key.as_bytes());
        hash_canonical_json(hasher, &map[key]);
      }
      hasher.update(b"}");
    }
  }
}

fn redact_embedded_url_credentials(input: &str) -> String {
  let mut out = String::with_capacity(input.len());
  let mut rest = input;
  while let Some(idx) = rest.find("://") {
    let (before, after_scheme) = rest.split_at(idx + 3);
    out.push_str(before);
    let token_end = after_scheme
      .find(|ch: char| ch.is_whitespace() || matches!(ch, '"' | '\'' | ')' | '>' | ']'))
      .unwrap_or(after_scheme.len());
    let (token, tail) = after_scheme.split_at(token_end);
    let authority_end = token.find(['/', '?', '#']).unwrap_or(token.len());
    let (authority, path_part) = token.split_at(authority_end);
    if let Some((_, host_part)) = authority.rsplit_once('@') {
      out.push_str("[REDACTED]@");
      out.push_str(host_part);
      out.push_str(path_part);
    } else {
      out.push_str(token);
    }
    rest = tail;
  }
  out.push_str(rest);
  out
}

fn is_windows_abs_path(token: &str) -> bool {
  let bytes = token.as_bytes();
  bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && (bytes[2] == b'\\' || bytes[2] == b'/')
}

fn is_unix_abs_path(token: &str) -> bool {
  token.starts_with('/') && token.len() > 1 && token[1..].contains('/')
}

fn is_file_uri(token: &str) -> bool {
  token
    .as_bytes()
    .get(..7)
    .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"file://"))
}

fn is_host_path_value(token: &str) -> bool {
  is_file_uri(token) || (!token.contains("://") && (is_unix_abs_path(token) || is_windows_abs_path(token)))
}

fn redact_filesystem_paths(input: &str) -> String {
  let mut parts = Vec::new();
  for word in input.split(' ') {
    let lead_len = word
      .bytes()
      .take_while(|b| matches!(b, b'(' | b'[' | b'{' | b'"' | b'\'' | b'`' | b'<'))
      .count();
    let rest = &word[lead_len..];
    let trail_len = rest
      .bytes()
      .rev()
      .take_while(|b| {
        matches!(
          b,
          b')' | b']' | b'}' | b'"' | b'\'' | b'`' | b'>' | b',' | b';' | b':' | b'.'
        )
      })
      .count();
    let core_end = rest.len().saturating_sub(trail_len);
    let prefix = &word[..lead_len];
    let core = &rest[..core_end];
    let suffix = &rest[core_end..];

    if is_host_path_value(core) {
      parts.push(format!("{prefix}[REDACTED_PATH]{suffix}"));
    } else if let Some((lhs, rhs)) = core.split_once('=')
      && !lhs.contains("://")
    {
      let rhs_lead_len = rhs
        .bytes()
        .take_while(|b| matches!(b, b'(' | b'[' | b'{' | b'"' | b'\'' | b'`' | b'<'))
        .count();
      let rhs_prefix = &rhs[..rhs_lead_len];
      let rhs_value = &rhs[rhs_lead_len..];
      if is_host_path_value(rhs_value) {
        parts.push(format!("{prefix}{lhs}={rhs_prefix}[REDACTED_PATH]{suffix}"));
      } else {
        parts.push(word.to_string());
      }
    } else {
      parts.push(word.to_string());
    }
  }
  parts.join(" ")
}

fn truncate_utf8(input: &str, max_bytes: usize) -> String {
  if input.len() <= max_bytes {
    return input.to_string();
  }
  let mut end = max_bytes;
  while end > 0 && !input.is_char_boundary(end) {
    end -= 1;
  }
  input[..end].to_string()
}

#[cfg(test)]
mod tests {
  use super::*;
  use yjs::edgeless::{EdgelessBound, EdgelessDocumentBuilder, EdgelessFrameSpec, EdgelessImageSpec, EdgelessTextSpec};
  use yjs::{YjsDocumentBuilder, YjsTextSegment};

  #[test]
  fn doc_ir_canonical_hash_is_invariant_to_yjs_client_id_and_blob_keys() {
    let mut doc_a = YjsDocumentBuilder::new("Quarterly Report");
    doc_a.push_heading(1, &[YjsTextSegment::plain("Summary")]);
    doc_a.push_paragraph(&[YjsTextSegment::plain("Revenue grew 18%.")]);
    doc_a.push_image("blob-a", "chart.png");
    let bytes_a = doc_a.encode();

    let mut doc_b = YjsDocumentBuilder::new("Quarterly Report");
    doc_b.push_heading(1, &[YjsTextSegment::plain("Summary")]);
    doc_b.push_paragraph(&[YjsTextSegment::plain("Revenue grew 18%.")]);
    doc_b.push_image("blob-b", "chart.png");
    let bytes_b = doc_b.encode();
    assert_ne!(bytes_a, bytes_b, "independent Yjs docs have distinct random IDs");

    let checksums_a = BTreeMap::from([("blob-a".to_string(), "deadbeef".to_string())]);
    let checksums_b = BTreeMap::from([("blob-b".to_string(), "DEADBEEF".to_string())]);

    let hash_a = canonical_doc_ir_hash(&bytes_a, "Fallback", &checksums_a).expect("hash a");
    let hash_b = canonical_doc_ir_hash(&bytes_b, "Fallback", &checksums_b).expect("hash b");
    assert_eq!(hash_a, hash_b);

    // Changing either text or referenced blob checksum changes M_L.
    let checksums_changed = BTreeMap::from([("blob-b".to_string(), "cafebabe".to_string())]);
    let hash_changed_blob = canonical_doc_ir_hash(&bytes_b, "Fallback", &checksums_changed).expect("hash blob");
    assert_ne!(hash_a, hash_changed_blob);

    let mut doc_c = YjsDocumentBuilder::new("Quarterly Report");
    doc_c.push_heading(1, &[YjsTextSegment::plain("Summary")]);
    doc_c.push_paragraph(&[YjsTextSegment::plain("Revenue grew 19%.")]);
    doc_c.push_image("blob-a", "chart.png");
    let hash_c = canonical_doc_ir_hash(&doc_c.encode(), "Fallback", &checksums_a).expect("hash c");
    assert_ne!(hash_a, hash_c);
  }

  #[test]
  fn edgeless_deck_canonical_hash_is_invariant_to_random_ids_and_detects_edits() {
    let build_deck = |title: &str, slide_text: &str, img_key: &str| {
      let mut builder = EdgelessDocumentBuilder::new(title);
      let frame_id = builder.add_frame(EdgelessFrameSpec {
        id: None,
        title: "Slide 1".into(),
        bound: EdgelessBound::new(0.0, 0.0, 960.0, 540.0),
        background: "#ffffff".into(),
        notes: Some("Speaker note".into()),
        hidden: false,
        slide_layout: None,
        transition: None,
        locked_by_self: false,
        deck_role: None,
        morph_key: None,
      });
      builder.add_edgeless_text(
        Some(&frame_id),
        EdgelessTextSpec {
          id: None,
          bound: EdgelessBound::new(40.0, 40.0, 400.0, 80.0),
          blocks: vec![yjs::edgeless::EdgelessRichBlock::Paragraph {
            kind: "text".into(),
            segments: vec![YjsTextSegment::plain(slide_text)],
            text_align: None,
          }],
          ..EdgelessTextSpec::default()
        },
      );
      builder.add_image(
        Some(&frame_id),
        EdgelessImageSpec {
          id: None,
          bound: EdgelessBound::new(480.0, 40.0, 320.0, 240.0),
          source_id: img_key.into(),
          caption: "Figure".into(),
          width: 320.0,
          height: 240.0,
          size: 1024,
          rotate: 0.0,
          locked_by_self: false,
          deck_role: None,
          morph_key: None,
        },
      );
      builder.encode_update_v1()
    };

    let bytes_a = build_deck("Deck", "Hello Slides", "img-a");
    let bytes_b = build_deck("Deck", "Hello Slides", "img-b");
    let checksums_a = BTreeMap::from([("img-a".to_string(), "112233".to_string())]);
    let checksums_b = BTreeMap::from([("img-b".to_string(), "112233".to_string())]);

    let hash_a = canonical_edgeless_deck_hash(&bytes_a, &checksums_a).expect("deck hash a");
    let hash_b = canonical_edgeless_deck_hash(&bytes_b, &checksums_b).expect("deck hash b");
    assert_eq!(hash_a, hash_b);

    let bytes_edited = build_deck("Deck", "Updated Slides", "img-a");
    let hash_edited = canonical_edgeless_deck_hash(&bytes_edited, &checksums_a).expect("deck hash edited");
    assert_ne!(hash_a, hash_edited);
  }

  #[test]
  fn binary_document_hash_matches_sha256_bytes_and_checksum() {
    let payload = b"%PDF-1.7\nhello";
    let h1 = canonical_binary_document_hash_from_bytes(payload);
    let h2 = canonical_binary_document_hash_from_checksum(&h1.to_uppercase());
    assert_eq!(h1, h2);
    assert_eq!(h1.len(), 64);
  }

  #[test]
  fn diagnostics_are_capped_at_200_and_scrubbed_of_controls_and_credentials() {
    let mut diags = Vec::new();
    for i in 0..250 {
      let pushed = push_bounded_diagnostic(
        &mut diags,
        format!("content/file-{i}.bin"),
        GitSyncFileDiagnosticKind::MimeDenied,
        Some("application/x-msdownload\r\n".into()),
        format!("blocked https://alice:super-secret@git.example.org/repo.git\n\tline {i}"),
      );
      assert_eq!(pushed, i < MAX_FILE_DIAGNOSTICS);
    }
    assert_eq!(diags.len(), MAX_FILE_DIAGNOSTICS);
    assert_eq!(diags[0].detected_mime.as_deref(), Some("application/x-msdownload"));
    assert!(!diags[0].message.contains("super-secret"));
    assert!(!diags[0].message.contains('\n'));
    assert!(diags[0].message.contains("https://[REDACTED]@git.example.org/repo.git"));
  }

  #[test]
  fn diagnostics_scrub_host_filesystem_paths_while_preserving_repo_paths_and_mimes() {
    let raw_paths = "storage error (root: /opt/myoxus/data/blobs, path=\"/var/lib/myoxus/x\", quoted='/srv/secret/file', win=\"C:\\Users\\admin\\secret.pdf\")";
    let scrubbed_paths = scrub_diagnostic_message(raw_paths);
    assert!(!scrubbed_paths.contains("/opt/myoxus"), "{scrubbed_paths}");
    assert!(!scrubbed_paths.contains("/var/lib/myoxus"), "{scrubbed_paths}");
    assert!(!scrubbed_paths.contains("/srv/secret"), "{scrubbed_paths}");
    assert!(!scrubbed_paths.contains("C:\\Users\\admin"), "{scrubbed_paths}");
    assert!(scrubbed_paths.contains("[REDACTED_PATH]"), "{scrubbed_paths}");

    let raw_uris_and_utf8 = "failed on résumé.docx and reportä.pdf (uri=\"file:///etc/hosts\", raw=file:///opt/myoxus/store, \"file:///tmp/x\") for content/Team/Report.pdf (application/vnd.openxmlformats-officedocument.wordprocessingml.document) from https://git.example/repo.git?ref=main";
    let redacted = redact_filesystem_paths(raw_uris_and_utf8);
    assert!(!redacted.contains("/etc/hosts"), "{redacted}");
    assert!(!redacted.contains("/opt/myoxus"), "{redacted}");
    assert!(!redacted.contains("/tmp/x"), "{redacted}");
    assert!(!redacted.contains("file://"), "{redacted}");
    assert!(redacted.contains("résumé.docx"), "{redacted}");
    assert!(redacted.contains("reportä.pdf"), "{redacted}");
    assert!(redacted.contains("content/Team/Report.pdf"), "{redacted}");
    assert!(
      redacted.contains("application/vnd.openxmlformats-officedocument.wordprocessingml.document"),
      "{redacted}"
    );
    assert!(redacted.contains("https://git.example/repo.git?ref=main"), "{redacted}");

    let scrubbed_utf8 = scrub_diagnostic_message(
      "failed on résumé.docx (uri=\"file:///etc/hosts\") for content/Team/Report.pdf (application/pdf) from https://git.example/repo.git?ref=main",
    );
    assert!(!scrubbed_utf8.contains("file://"), "{scrubbed_utf8}");
    assert!(!scrubbed_utf8.contains("/etc/hosts"), "{scrubbed_utf8}");
    assert!(scrubbed_utf8.contains("résumé.docx"), "{scrubbed_utf8}");
    assert!(scrubbed_utf8.contains("content/Team/Report.pdf"), "{scrubbed_utf8}");
    assert!(scrubbed_utf8.contains("application/pdf"), "{scrubbed_utf8}");
    assert!(
      scrubbed_utf8.contains("https://git.example/repo.git?ref=main"),
      "{scrubbed_utf8}"
    );
  }
}
