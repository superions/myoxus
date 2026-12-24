// SPDX-License-Identifier: AGPL-3.0-or-later
//! Streaming Notion HTML and single-buffer ZIP table parser.
//!
//! Turns Notion HTML pages (or a single-database Notion ZIP upload) into
//! neutral [`NotionDocument`] structures without depending on Database domain
//! types or editor runtimes.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::Read;

use quick_xml::XmlVersion;
use quick_xml::events::{BytesStart, BytesText, Event};
use quick_xml::reader::Reader;
use tracing::{debug, instrument};
use uuid::Uuid;

use super::body::extract_page_title_and_body;
use super::{
  NotionDiagnostic, NotionDiagnosticCode, NotionDiagnosticSeverity, NotionDocument, NotionPageBody, NotionParseResult,
  NotionProperty, NotionPropertyKind, NotionRichTextInline, NotionRichTextMark, NotionRow, NotionSource,
  is_safe_external_href, is_safe_link_href,
};

/// Hard cap on the size of any single HTML file parsed by this module (8 MiB).
const MAX_HTML_BYTES: usize = 8 * 1024 * 1024;

/// Hard cap on cumulative uncompressed bytes read out of a single-buffer ZIP (512 MiB).
const MAX_ZIP_BYTES: usize = 512 * 1024 * 1024;

/// Hard cap on total entries inspected in a single-buffer Notion ZIP.
const MAX_ZIP_ENTRIES: usize = 20_000;

/// Hard cap on rows per parsed database, matching the CSV import row guard.
const MAX_ROWS_PER_DATABASE: usize = 50_000;

/// Hard cap on the size of any single asset entry materialized from a ZIP (64 MiB).
const MAX_ASSET_BYTES: usize = 64 * 1024 * 1024;

/// Hard cap on ZIP compression ratio (matching `WorkspaceImportLimits::default()`).
const MAX_ZIP_COMPRESSION_RATIO: u64 = 200;

/// POSIX file-type bitmask & symlink value in ZIP external attributes.
const ZIP_UNIX_FILE_TYPE_MASK: u32 = 0o170000;
const ZIP_UNIX_SYMLINK: u32 = 0o120000;

/// Hard cap on HTML element nesting tracked during table parsing.
const MAX_XML_NESTING_DEPTH: usize = 128;

/// Hard cap on text accumulated for any single `<title>`, `<th>`, or `<td>` cell (1 MiB).
const MAX_CELL_TEXT_BYTES: usize = 1024 * 1024;

/// Parse a Notion export ZIP containing Notion HTML pages.
///
/// Finds every database page carrying `<table class="collection-content">`,
/// attaches matched row page bodies by normalized Notion page ID, and collects
/// non-HTML asset bytes within strict entry-count, per-entry, and cumulative
/// byte caps.
#[instrument(skip(content), fields(input_bytes = content.len()))]
pub fn parse_notion_zip(content: &[u8]) -> NotionParseResult {
  let mut diagnostics: Vec<NotionDiagnostic> = Vec::new();
  let cursor = std::io::Cursor::new(content);
  let mut archive = match zip::ZipArchive::new(cursor) {
    Ok(archive) => archive,
    Err(error) => {
      diagnostics.push(NotionDiagnostic::new(
        NotionDiagnosticCode::ZipParseFailed,
        NotionDiagnosticSeverity::Error,
        "$.archive",
        format!("Could not open ZIP archive: {error}"),
      ));
      return NotionParseResult {
        databases: Vec::new(),
        diagnostics,
        source: NotionSource::Zip,
        assets: BTreeMap::new(),
      };
    }
  };

  if archive.len() > MAX_ZIP_ENTRIES {
    diagnostics.push(NotionDiagnostic::new(
      NotionDiagnosticCode::Unsupported,
      NotionDiagnosticSeverity::Error,
      "$.archive",
      format!(
        "ZIP archive contains {} entries, exceeding limit {MAX_ZIP_ENTRIES}; import aborted",
        archive.len()
      ),
    ));
    return NotionParseResult {
      databases: Vec::new(),
      diagnostics,
      source: NotionSource::Zip,
      assets: BTreeMap::new(),
    };
  }

  match archive.has_overlapping_entries() {
    Ok(false) => {}
    Ok(true) => {
      diagnostics.push(NotionDiagnostic::new(
        NotionDiagnosticCode::Unsupported,
        NotionDiagnosticSeverity::Error,
        "$.archive",
        "ZIP archive contains overlapping or out-of-bounds entries; import aborted",
      ));
      return NotionParseResult {
        databases: Vec::new(),
        diagnostics,
        source: NotionSource::Zip,
        assets: BTreeMap::new(),
      };
    }
    Err(_) => {
      diagnostics.push(NotionDiagnostic::new(
        NotionDiagnosticCode::ZipParseFailed,
        NotionDiagnosticSeverity::Error,
        "$.archive",
        "Could not validate ZIP archive entry layout; import aborted",
      ));
      return NotionParseResult {
        databases: Vec::new(),
        diagnostics,
        source: NotionSource::Zip,
        assets: BTreeMap::new(),
      };
    }
  }

  let archive_len_u64 = (content.len() as u64).max(1);
  let mut total_bytes = 0usize;
  let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
  let mut assets: BTreeMap<String, Vec<u8>> = BTreeMap::new();
  for index in 0..archive.len() {
    let Ok(file) = archive.by_index(index) else {
      diagnostics.push(NotionDiagnostic::new(
        NotionDiagnosticCode::ZipParseFailed,
        NotionDiagnosticSeverity::Warning,
        format!("$.archive.entries[{index}]"),
        "Could not read ZIP entry",
      ));
      continue;
    };
    if file
      .unix_mode()
      .is_some_and(|mode| mode & ZIP_UNIX_FILE_TYPE_MASK == ZIP_UNIX_SYMLINK)
    {
      diagnostics.push(NotionDiagnostic::new(
        NotionDiagnosticCode::AssetRejected,
        NotionDiagnosticSeverity::Warning,
        format!("$.archive.entries[{index}]"),
        "Notion ZIP symlink entry was skipped",
      ));
      continue;
    }
    if (file.compressed_size() == 0 && file.size() > 0)
      || (file.compressed_size() > 0 && file.size() > file.compressed_size().saturating_mul(MAX_ZIP_COMPRESSION_RATIO))
    {
      diagnostics.push(NotionDiagnostic::new(
        NotionDiagnosticCode::Unsupported,
        NotionDiagnosticSeverity::Error,
        "$.archive",
        "ZIP entry exceeds the maximum allowed compression ratio; import aborted",
      ));
      return NotionParseResult {
        databases: Vec::new(),
        diagnostics,
        source: NotionSource::Zip,
        assets: BTreeMap::new(),
      };
    }
    let path = match file.name() {
      Ok(name) => name.into_owned(),
      Err(_) => {
        diagnostics.push(NotionDiagnostic::new(
          NotionDiagnosticCode::ZipParseFailed,
          NotionDiagnosticSeverity::Warning,
          format!("$.archive.entries[{index}]"),
          "Could not decode ZIP entry name",
        ));
        continue;
      }
    };
    if is_unsafe_zip_entry_path(&path) {
      diagnostics.push(NotionDiagnostic::new(
        NotionDiagnosticCode::AssetRejected,
        NotionDiagnosticSeverity::Warning,
        format!("$.archive.entries[{index}]"),
        "Notion ZIP entry has an unsafe path and was skipped",
      ));
      continue;
    }
    let declared_size = file.size();
    if !is_notion_html_path(&path) {
      let cap = declared_size.min(MAX_ASSET_BYTES as u64).saturating_add(1);
      let mut buffer = Vec::new();
      if let Err(error) = file.take(cap).read_to_end(&mut buffer) {
        diagnostics.push(NotionDiagnostic::new(
          NotionDiagnosticCode::AssetRejected,
          NotionDiagnosticSeverity::Warning,
          format!("$.archive.entries[{index}]"),
          format!("Could not read ZIP entry body for asset '{path}': {error}"),
        ));
        continue;
      }
      // Account decompressed bytes before per-asset rejection so many
      // oversized entries cannot bypass the cumulative archive byte cap.
      total_bytes = total_bytes.saturating_add(buffer.len());
      if total_bytes > MAX_ZIP_BYTES || (total_bytes as u64) > archive_len_u64.saturating_mul(MAX_ZIP_COMPRESSION_RATIO)
      {
        diagnostics.push(NotionDiagnostic::new(
          NotionDiagnosticCode::Unsupported,
          NotionDiagnosticSeverity::Error,
          "$.archive",
          format!("ZIP exceeds {MAX_ZIP_BYTES} bytes or allowed compression ratio; import aborted"),
        ));
        return NotionParseResult {
          databases: Vec::new(),
          diagnostics,
          source: NotionSource::Zip,
          assets: BTreeMap::new(),
        };
      }
      if buffer.len() > MAX_ASSET_BYTES || (buffer.len() as u64) != declared_size {
        diagnostics.push(NotionDiagnostic::new(
          NotionDiagnosticCode::AssetRejected,
          NotionDiagnosticSeverity::Warning,
          format!("$.archive.entries[{index}]"),
          format!("Notion ZIP asset '{path}' exceeds the per-asset cap of {MAX_ASSET_BYTES} bytes"),
        ));
        continue;
      }
      assets.insert(path, buffer);
      continue;
    }
    let cap = declared_size.min(MAX_HTML_BYTES as u64).saturating_add(1);
    let mut buffer = Vec::new();
    if let Err(error) = file.take(cap).read_to_end(&mut buffer) {
      diagnostics.push(NotionDiagnostic::new(
        NotionDiagnosticCode::ZipParseFailed,
        NotionDiagnosticSeverity::Warning,
        format!("$.archive.entries[{index}]"),
        format!("Could not read ZIP entry body: {error}"),
      ));
      continue;
    }
    total_bytes = total_bytes.saturating_add(buffer.len());
    if total_bytes > MAX_ZIP_BYTES || (total_bytes as u64) > archive_len_u64.saturating_mul(MAX_ZIP_COMPRESSION_RATIO) {
      diagnostics.push(NotionDiagnostic::new(
        NotionDiagnosticCode::Unsupported,
        NotionDiagnosticSeverity::Error,
        "$.archive",
        format!("ZIP exceeds {MAX_ZIP_BYTES} bytes or allowed compression ratio; import aborted"),
      ));
      return NotionParseResult {
        databases: Vec::new(),
        diagnostics,
        source: NotionSource::Zip,
        assets: BTreeMap::new(),
      };
    }
    if buffer.len() > MAX_HTML_BYTES || (buffer.len() as u64) != declared_size {
      diagnostics.push(NotionDiagnostic::new(
        NotionDiagnosticCode::Unsupported,
        NotionDiagnosticSeverity::Warning,
        format!("$.archive.entries[{path}]"),
        format!("Page exceeds {MAX_HTML_BYTES} bytes; skipping"),
      ));
      continue;
    }
    entries.push((path, buffer));
  }

  let mut page_titles: BTreeMap<String, String> = BTreeMap::new();
  let mut page_bodies: BTreeMap<String, Vec<NotionPageBody>> = BTreeMap::new();
  for (path, body) in &entries {
    let html = String::from_utf8_lossy(body);
    let page_id = derive_page_id_from_path(path);
    let (title, page_body) = extract_page_title_and_body(path, &html);
    if let Some(title) = title {
      page_titles.insert(page_id.clone(), title);
    }
    page_bodies.entry(page_id).or_default().push(page_body);
  }

  let mut databases: Vec<NotionDocument> = Vec::new();
  for (path, body) in &entries {
    let html = String::from_utf8_lossy(body);
    let page_id = derive_page_id_from_path(path);
    let (page_databases, title) = parse_notion_html_page(&html, &page_id, &page_titles, &mut diagnostics);
    if !page_databases.is_empty() {
      databases.extend(page_databases);
    } else if let Some(title) = title {
      page_titles.entry(page_id).or_insert(title);
    }
  }

  for database in &mut databases {
    for (row_index, row) in database.rows.iter_mut().enumerate() {
      let path = format!("$.database[{}].rows[{row_index}].pageBody", database.database_id);
      match page_bodies.get(row.page_id.as_str()).map(Vec::as_slice) {
        Some([body]) => row.page_body = Some(body.clone()),
        Some(entries) if entries.len() > 1 => diagnostics.push(NotionDiagnostic::new(
          NotionDiagnosticCode::PageBodyAmbiguous,
          NotionDiagnosticSeverity::Warning,
          path,
          format!(
            "{} archive entries resolve to normalized Page id '{}'; no body was attached",
            entries.len(),
            row.page_id
          ),
        )),
        _ => diagnostics.push(NotionDiagnostic::new(
          NotionDiagnosticCode::PageBodyMissing,
          NotionDiagnosticSeverity::Info,
          path,
          format!("No archive Page body matches normalized Page id '{}'", row.page_id),
        )),
      }
    }
  }

  if databases.is_empty() {
    diagnostics.push(NotionDiagnostic::new(
      NotionDiagnosticCode::Unsupported,
      NotionDiagnosticSeverity::Error,
      "$.archive",
      "Notion archive contained no database pages",
    ));
  }

  debug!(
    databases = databases.len(),
    diagnostics = diagnostics.len(),
    assets = assets.len(),
    entries = entries.len(),
    total_bytes,
    "notion zip parse complete"
  );
  NotionParseResult {
    databases,
    diagnostics,
    source: NotionSource::Zip,
    assets,
  }
}

/// Parse a single Notion HTML page into zero or more [`NotionDocument`] tables
/// plus its optional `<title>`.
///
/// Tolerates HTML5 void elements (`<meta>`, `<br>`, `<hr>`, `<img>`, `<input>`,
/// `<link>`, etc.) without strict XML end-tag mismatch failures and keeps text
/// accumulation strictly linear in cell size.
pub fn parse_notion_html_page(
  html: &str,
  page_id: &str,
  page_titles: &BTreeMap<String, String>,
  diagnostics: &mut Vec<NotionDiagnostic>,
) -> (Vec<NotionDocument>, Option<String>) {
  let mut reader = Reader::from_str(html);
  // Whitespace-only nodes between inline marks carry real word boundaries in
  // Notion cells. HTML5 exports emit unclosed void tags (`<meta>`, `<br>`,
  // `<img>`), so disable strict XML end-tag checking and unwind explicitly.
  reader.config_mut().trim_text(false);
  reader.config_mut().check_end_names = false;
  let mut buf = Vec::new();

  let mut path_stack: Vec<String> = Vec::new();
  let mut class_stack: Vec<Option<String>> = Vec::new();
  let mut text_stack: Vec<String> = Vec::new();
  let mut overflow_depth: usize = 0;
  let mut page_title: Option<String> = None;

  let mut pending_databases: Vec<PendingDatabase> = Vec::new();
  let mut finalised_databases: Vec<NotionDocument> = Vec::new();

  loop {
    match reader.read_event_into(&mut buf) {
      Err(error) => {
        diagnostics.push(NotionDiagnostic::new(
          NotionDiagnosticCode::HtmlParseFailed,
          NotionDiagnosticSeverity::Error,
          format!("$.html[{page_id}]"),
          format!("HTML parse error at byte {}: {error}", reader.buffer_position()),
        ));
        break;
      }
      Ok(Event::Eof) => break,
      Ok(Event::Start(start)) => {
        let tag = String::from_utf8_lossy(start.name().as_ref()).to_ascii_lowercase();
        let class = read_class_attribute(&start);
        if is_html_void_tag(&tag) {
          handle_empty_element(
            &tag,
            class.as_deref(),
            &start,
            page_id,
            &page_title,
            &path_stack,
            page_titles,
            &mut pending_databases,
            &mut finalised_databases,
            diagnostics,
          );
          buf.clear();
          continue;
        }
        if path_stack.len() >= MAX_XML_NESTING_DEPTH {
          overflow_depth += 1;
          buf.clear();
          continue;
        }
        path_stack.push(tag.clone());
        class_stack.push(class.clone());
        text_stack.push(String::new());
        if tag == "table" && class.as_deref() == Some("collection-content") {
          if let Some(pending) = pending_databases.pop()
            && let Some(finalised) = pending.into_document(diagnostics)
          {
            finalised_databases.push(finalised);
          }
          let mut new_pending = PendingDatabase::new(page_id.to_string());
          if let Some(ref title) = page_title
            && new_pending.title.is_empty()
          {
            new_pending.title = title.clone();
          }
          pending_databases.push(new_pending);
        }
        if let Some(pending) = pending_databases.last_mut() {
          pending.handle_open(&tag, class.as_deref(), &start, &path_stack);
        }
      }
      Ok(Event::End(end)) => {
        let end_tag = String::from_utf8_lossy(end.name().as_ref()).to_ascii_lowercase();
        if is_html_void_tag(&end_tag) {
          buf.clear();
          continue;
        }
        if overflow_depth > 0 {
          overflow_depth -= 1;
          buf.clear();
          continue;
        }
        let Some(match_idx) = path_stack.iter().rposition(|open| open == &end_tag) else {
          buf.clear();
          continue;
        };
        while path_stack.len() > match_idx {
          let tag = path_stack.pop().unwrap_or_default();
          let class = class_stack.pop().unwrap_or_default();
          let text = text_stack.pop().unwrap_or_default();
          // Propagate child text upward strictly in O(cell_size) only while
          // inside a `<title>`, `<th>`, or `<td>` capture scope.
          if in_text_capture_scope(&path_stack)
            && let Some(parent_text) = text_stack.last_mut()
          {
            push_capped(parent_text, &text, MAX_CELL_TEXT_BYTES);
          }
          let closing_table =
            tag == "table" && class.as_deref() == Some("collection-content") && !pending_databases.is_empty();
          if let Some(pending) = pending_databases.last_mut() {
            pending.handle_close(&tag, class.as_deref(), &text, &path_stack, page_titles, diagnostics);
          }
          if closing_table
            && let Some(pending) = pending_databases.pop()
            && let Some(finalised) = pending.into_document(diagnostics)
          {
            finalised_databases.push(finalised);
          }
          if tag == "title" && page_title.is_none() {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
              page_title = Some(trimmed.to_string());
              if let Some(pending) = pending_databases.last_mut()
                && pending.title.is_empty()
              {
                pending.title = trimmed.to_string();
              }
            }
          }
        }
      }
      Ok(Event::Empty(start)) => {
        let tag = String::from_utf8_lossy(start.name().as_ref()).to_ascii_lowercase();
        let class = read_class_attribute(&start);
        handle_empty_element(
          &tag,
          class.as_deref(),
          &start,
          page_id,
          &page_title,
          &path_stack,
          page_titles,
          &mut pending_databases,
          &mut finalised_databases,
          diagnostics,
        );
      }
      Ok(Event::Text(text)) => {
        let chunk = decode_text(&text);
        if in_text_capture_scope(&path_stack)
          && let Some(top) = text_stack.last_mut()
        {
          push_capped(top, &chunk, MAX_CELL_TEXT_BYTES);
        }
        if let Some(pending) = pending_databases.last_mut() {
          pending.handle_text(&chunk);
        }
      }
      Ok(Event::CData(text)) => {
        let chunk = String::from_utf8_lossy(text.as_ref()).to_string();
        if in_text_capture_scope(&path_stack)
          && let Some(top) = text_stack.last_mut()
        {
          push_capped(top, &chunk, MAX_CELL_TEXT_BYTES);
        }
        if let Some(pending) = pending_databases.last_mut() {
          pending.handle_text(&chunk);
        }
      }
      Ok(Event::GeneralRef(reference)) => {
        let decoded = reference.decode().map(|value| value.into_owned()).unwrap_or_default();
        let chunk = reference
          .resolve_char_ref()
          .ok()
          .flatten()
          .map(|value| value.to_string())
          .or_else(|| quick_xml::escape::resolve_predefined_entity(&decoded).map(str::to_owned))
          .or_else(|| (decoded == "nbsp").then(|| "\u{00a0}".to_owned()))
          .unwrap_or_else(|| format!("&{decoded};"));
        if in_text_capture_scope(&path_stack)
          && let Some(top) = text_stack.last_mut()
        {
          push_capped(top, &chunk, MAX_CELL_TEXT_BYTES);
        }
        if let Some(pending) = pending_databases.last_mut() {
          pending.handle_text(&chunk);
        }
      }
      Ok(Event::Decl(_)) | Ok(Event::Comment(_)) | Ok(Event::PI(_)) | Ok(Event::DocType(_)) => {}
    }
    buf.clear();
  }

  for pending in pending_databases {
    if let Some(finalised) = pending.into_document(diagnostics) {
      finalised_databases.push(finalised);
    }
  }

  if finalised_databases.is_empty() && page_title.is_none() {
    let html_lower = html.to_ascii_lowercase();
    let looks_like_html = html_lower.contains("<html")
      || html_lower.contains("<body")
      || html_lower.contains("<table")
      || html_lower.contains("<!doctype");
    if !looks_like_html {
      diagnostics.push(NotionDiagnostic::new(
        NotionDiagnosticCode::HtmlParseFailed,
        NotionDiagnosticSeverity::Error,
        format!("$.html[{page_id}]"),
        "Entry does not contain a Notion database table; expected an HTML export page",
      ));
    }
  }

  (finalised_databases, page_title)
}

#[expect(
  clippy::too_many_arguments,
  reason = "shared Event::Empty and HTML5 void-element handler avoids duplicating PendingDatabase state transitions"
)]
fn handle_empty_element(
  tag: &str,
  class: Option<&str>,
  start: &BytesStart,
  page_id: &str,
  page_title: &Option<String>,
  path_stack: &[String],
  page_titles: &BTreeMap<String, String>,
  pending_databases: &mut Vec<PendingDatabase>,
  finalised_databases: &mut Vec<NotionDocument>,
  diagnostics: &mut Vec<NotionDiagnostic>,
) {
  if tag == "table" && class == Some("collection-content") {
    if let Some(pending) = pending_databases.pop()
      && let Some(finalised) = pending.into_document(diagnostics)
    {
      finalised_databases.push(finalised);
    }
    let mut new_pending = PendingDatabase::new(page_id.to_string());
    if let Some(title) = page_title
      && new_pending.title.is_empty()
    {
      new_pending.title = title.clone();
    }
    pending_databases.push(new_pending);
  }
  if let Some(pending) = pending_databases.last_mut() {
    pending.handle_open(tag, class, start, path_stack);
    pending.handle_close(tag, class, "", path_stack, page_titles, diagnostics);
  }
}

fn is_html_void_tag(tag: &str) -> bool {
  matches!(
    tag,
    "area"
      | "base"
      | "br"
      | "col"
      | "embed"
      | "hr"
      | "img"
      | "input"
      | "link"
      | "meta"
      | "param"
      | "source"
      | "track"
      | "wbr"
  )
}

fn in_text_capture_scope(path_stack: &[String]) -> bool {
  path_stack
    .iter()
    .any(|tag| matches!(tag.as_str(), "title" | "th" | "td"))
}

fn push_capped(target: &mut String, chunk: &str, max_bytes: usize) {
  if target.len() >= max_bytes || chunk.is_empty() {
    return;
  }
  let remaining = max_bytes - target.len();
  if chunk.len() <= remaining {
    target.push_str(chunk);
  } else {
    let mut cut = remaining;
    while cut > 0 && !chunk.is_char_boundary(cut) {
      cut -= 1;
    }
    target.push_str(&chunk[..cut]);
  }
}

fn is_unsafe_zip_entry_path(path: &str) -> bool {
  path.is_empty()
    || path.ends_with('/')
    || path.starts_with('/')
    || path.contains("..")
    || path.contains('\\')
    || path.chars().any(char::is_control)
}

fn read_class_attribute(start: &BytesStart) -> Option<String> {
  for attribute in start.attributes().flatten() {
    if attribute.key.as_ref() == b"class" {
      return attribute
        .normalized_value(XmlVersion::Implicit1_0)
        .ok()
        .map(|cow| cow.into_owned());
    }
  }
  None
}

fn decode_text(text: &BytesText) -> String {
  text.html_content().map(|cow| cow.into_owned()).unwrap_or_default()
}

fn is_notion_html_path(path: &str) -> bool {
  let lowered = path.to_ascii_lowercase();
  lowered.ends_with(".html") || lowered.ends_with(".htm")
}

pub(crate) fn is_notion_page_path(path: &str) -> bool {
  let lowered = path.to_ascii_lowercase();
  lowered.ends_with(".html") || lowered.ends_with(".htm") || lowered.ends_with(".md") || lowered.ends_with(".markdown")
}

/// Derive a deterministic normalized Notion page/database identifier from an
/// archive path such as `Folder/My Tasks abc123def45678901234567890abcdef.html`
/// or `Teams/Core Team 8888888888888888888888888888888a.md`.
///
/// Prefers Notion's trailing 32-character hexadecimal token (or hyphenated
/// 36-char UUID normalized to 32-hex lowercase), falls back to an
/// ASCII-alphanumeric slug of the extension- and `_all`-stripped leaf name,
/// and uses deterministic UUIDv5 when the slug is empty.
pub fn derive_page_id_from_path(path: &str) -> String {
  let trimmed = path.trim_end_matches('/');
  let leaf = trimmed.rsplit('/').next().unwrap_or(trimmed);
  let lower = leaf.to_ascii_lowercase();
  let without_ext = [".markdown", ".html", ".htm", ".csv", ".md"]
    .into_iter()
    .find_map(|ext| lower.ends_with(ext).then(|| &leaf[..leaf.len() - ext.len()]))
    .unwrap_or(leaf);
  let without_all =
    if without_ext.len() >= 4 && without_ext.as_bytes()[without_ext.len() - 4..].eq_ignore_ascii_case(b"_all") {
      &without_ext[..without_ext.len() - 4]
    } else {
      without_ext
    };
  for token in without_all.split_whitespace().rev() {
    if token.len() == 32 && token.bytes().all(|b| b.is_ascii_hexdigit()) {
      return token.to_ascii_lowercase();
    }
    if is_hyphenated_uuid(token) {
      return token.replace('-', "").to_ascii_lowercase();
    }
  }
  let slug = without_all
    .chars()
    .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' })
    .collect::<String>();
  if slug.is_empty() {
    Uuid::new_v5(&Uuid::NAMESPACE_OID, format!("notion-path:{path}").as_bytes())
      .simple()
      .to_string()
  } else {
    slug
  }
}

pub(crate) fn is_hyphenated_uuid(value: &str) -> bool {
  let bytes = value.as_bytes();
  if bytes.len() != 36 {
    return false;
  }
  for (idx, &b) in bytes.iter().enumerate() {
    if matches!(idx, 8 | 13 | 18 | 23) {
      if b != b'-' {
        return false;
      }
    } else if !b.is_ascii_hexdigit() {
      return false;
    }
  }
  true
}

// ─────────────────────────────────────────────────────────────────────
// PendingDatabase: state machine for parsing one Notion database table.
// ─────────────────────────────────────────────────────────────────────

struct PendingDatabase {
  database_id: String,
  title: String,
  description: Option<String>,
  properties: Vec<NotionProperty>,
  rows: Vec<NotionRow>,
  truncated_rows: usize,
  current_row: Option<PendingRow>,
  current_cell_index: Option<usize>,
  current_cell_saw_file_element: bool,
  current_cell_seen_refs: HashSet<String>,
  row_depth: usize,
  header_parsed: bool,
  path_stack: Vec<String>,
  active_rich_text_marks: Vec<NotionRichTextMark>,
}

#[derive(Debug, Default)]
struct PendingRow {
  page_id: String,
  page_id_candidates: BTreeSet<String>,
  title: String,
  icon: Option<String>,
  cover_url: Option<String>,
  cells: Vec<NotionProperty>,
}

impl PendingDatabase {
  fn new(database_id: String) -> Self {
    Self {
      database_id,
      title: String::new(),
      description: None,
      properties: Vec::new(),
      rows: Vec::new(),
      truncated_rows: 0,
      current_row: None,
      current_cell_index: None,
      current_cell_saw_file_element: false,
      current_cell_seen_refs: HashSet::new(),
      row_depth: 0,
      header_parsed: false,
      path_stack: Vec::new(),
      active_rich_text_marks: Vec::new(),
    }
  }

  fn handle_open(&mut self, tag: &str, class: Option<&str>, start: &BytesStart, path_stack: &[String]) {
    self.path_stack.push(tag.to_string());
    if tag == "tr" {
      self.row_depth += 1;
      if self.header_parsed && self.row_depth == 1 && self.current_row.is_none() {
        if self.rows.len() < MAX_ROWS_PER_DATABASE {
          self.current_row = Some(PendingRow::default());
        } else {
          self.truncated_rows = self.truncated_rows.saturating_add(1);
        }
        self.current_cell_index = None;
      }
      return;
    }
    if tag == "td" || tag == "th" {
      if !self.header_parsed {
        let name = column_display_name(start);
        let kind = read_property_type(start);
        let property = NotionProperty {
          name,
          kind,
          raw_text: None,
          rich_text: Vec::new(),
          rich_text_lossy: false,
          select_options: Vec::new(),
          date_start: None,
          date_end: None,
          number: None,
          checkbox: None,
          relation_targets: Vec::new(),
          rollup_aggregate: None,
          file_paths: Vec::new(),
          url: None,
          email: None,
          phone: None,
          people: Vec::new(),
          tags: Vec::new(),
        };
        self.properties.push(property);
        self.current_cell_index = Some(self.properties.len() - 1);
      } else if self.current_row.is_some() {
        let column_index = self.current_cell_index.map(|value| value + 1).unwrap_or(0);
        self.current_cell_index = Some(column_index);
        self.current_cell_saw_file_element = false;
        self.current_cell_seen_refs.clear();
        if let Some(row) = self.current_row.as_mut() {
          while row.cells.len() <= column_index {
            row
              .cells
              .push(blank_property_for_index(self.properties.len(), row.cells.len()));
          }
          if let Some(header_kind) = self.properties.get(column_index).map(|property| property.kind) {
            row.cells[column_index].kind = header_kind;
          }
        }
      }
    }
    if tag == "a"
      && let (Some(row), Some(column_index)) = (self.current_row.as_mut(), self.current_cell_index)
      && let Some(column_kind) = self.properties.get(column_index).map(|property| property.kind)
    {
      match column_kind {
        NotionPropertyKind::Title => {
          if let Some(page_id) = notion_archive_page_id(start) {
            row.page_id_candidates.insert(page_id);
          }
        }
        NotionPropertyKind::Relation => {
          if let Some(page_id) = notion_archive_page_id(start)
            && let Some(cell) = row.cells.get_mut(column_index)
            && self.current_cell_seen_refs.insert(page_id.clone())
          {
            cell.relation_targets.push(page_id);
          }
        }
        NotionPropertyKind::Files => {
          self.current_cell_saw_file_element = true;
          if let Some(asset_path) = notion_cell_asset_href(start)
            && let Some(cell) = row.cells.get_mut(column_index)
            && self.current_cell_seen_refs.insert(asset_path.clone())
          {
            cell.file_paths.push(asset_path);
          }
        }
        _ => {}
      }
    }
    if tag == "img"
      && let (Some(row), Some(column_index)) = (self.current_row.as_mut(), self.current_cell_index)
      && self
        .properties
        .get(column_index)
        .is_some_and(|property| property.kind == NotionPropertyKind::Files)
    {
      self.current_cell_saw_file_element = true;
      if let Some(asset_path) = notion_cell_img_src(start)
        && let Some(cell) = row.cells.get_mut(column_index)
        && self.current_cell_seen_refs.insert(asset_path.clone())
      {
        cell.file_paths.push(asset_path);
      }
    }
    if self.current_rich_text_property().is_some() {
      if tag == "br" {
        if let Some(property) = self.current_rich_text_property() {
          property.rich_text.push(NotionRichTextInline::HardBreak);
        }
      } else if let Some(mark) = notion_rich_text_mark(tag, start) {
        self.active_rich_text_marks.push(mark);
      } else if (notion_rich_text_unsupported_format_tag(tag) || (tag == "a" && notion_link_href(start).is_some()))
        && let Some(property) = self.current_rich_text_property()
      {
        property.rich_text_lossy = true;
      }
    }
    let _ = class;
    let _ = path_stack;
  }

  fn current_rich_text_property(&mut self) -> Option<&mut NotionProperty> {
    let index = self.current_cell_index?;
    let property = self.current_row.as_mut()?.cells.get_mut(index)?;
    (property.kind == NotionPropertyKind::RichText).then_some(property)
  }

  fn handle_text(&mut self, text: &str) {
    if text.is_empty() || !self.path_stack.iter().any(|tag| tag == "td") {
      return;
    }
    let marks = self.active_rich_text_marks.clone();
    let Some(property) = self.current_rich_text_property() else {
      return;
    };
    if let Some(NotionRichTextInline::Text {
      text: previous,
      marks: previous_marks,
    }) = property.rich_text.last_mut()
      && *previous_marks == marks
    {
      push_capped(previous, text, MAX_CELL_TEXT_BYTES);
      return;
    }
    let mut clipped = String::new();
    push_capped(&mut clipped, text, MAX_CELL_TEXT_BYTES);
    property
      .rich_text
      .push(NotionRichTextInline::Text { text: clipped, marks });
  }

  fn handle_close(
    &mut self,
    tag: &str,
    class: Option<&str>,
    text: &str,
    path_stack: &[String],
    page_titles: &BTreeMap<String, String>,
    diagnostics: &mut Vec<NotionDiagnostic>,
  ) {
    self.path_stack.pop();
    if notion_rich_text_mark_tag(tag) {
      self
        .active_rich_text_marks
        .iter()
        .rposition(|mark| notion_rich_text_mark_matches_tag(mark, tag))
        .map(|index| self.active_rich_text_marks.remove(index));
    }
    if tag == "tr" {
      self.row_depth = self.row_depth.saturating_sub(1);
      if self.row_depth == 0 {
        if !self.header_parsed {
          self.header_parsed = true;
        } else if let Some(row) = self.current_row.take() {
          self.rows.push(PendingRow::into_row(
            row,
            &self.database_id,
            self.rows.len(),
            diagnostics,
          ));
        }
        self.current_cell_index = None;
        self.active_rich_text_marks.clear();
      }
      return;
    }
    if tag == "td" {
      if self.header_parsed
        && let Some(row) = self.current_row.as_mut()
      {
        let column_index = self.current_cell_index.unwrap_or(0);
        if column_index < self.properties.len() {
          let kind = self.properties[column_index].kind;
          let target = &mut row.cells[column_index];
          if target.kind != kind {
            target.kind = kind;
          }
          target.raw_text = Some(text.to_string());
          apply_cell_value(
            target,
            text,
            path_stack,
            page_titles,
            self.current_cell_saw_file_element,
            diagnostics,
          );
        }
      }
      self.current_cell_saw_file_element = false;
      self.current_cell_seen_refs.clear();
      self.active_rich_text_marks.clear();
      return;
    }
    if tag == "th" {
      if let Some(property) = self.properties.last_mut() {
        let trimmed = text.trim();
        if !trimmed.is_empty() && property.name.is_empty() {
          property.name = trimmed.to_string();
        }
      }
      return;
    }
    let _ = class;
  }

  fn into_document(mut self, diagnostics: &mut Vec<NotionDiagnostic>) -> Option<NotionDocument> {
    if !self.header_parsed {
      diagnostics.push(NotionDiagnostic::new(
        NotionDiagnosticCode::HtmlInvalid,
        NotionDiagnosticSeverity::Warning,
        format!("$.database[{}]", self.database_id),
        "Notion table had no header row; cannot determine columns",
      ));
      return None;
    }
    if self.properties.is_empty() {
      diagnostics.push(NotionDiagnostic::new(
        NotionDiagnosticCode::HtmlInvalid,
        NotionDiagnosticSeverity::Warning,
        format!("$.database[{}]", self.database_id),
        "Notion table had no columns",
      ));
      return None;
    }
    if self.truncated_rows > 0 {
      diagnostics.push(NotionDiagnostic::new(
        NotionDiagnosticCode::Unsupported,
        NotionDiagnosticSeverity::Warning,
        format!("$.database[{}]", self.title),
        format!(
          "Database contains {} rows; truncated to {MAX_ROWS_PER_DATABASE}",
          self.rows.len().saturating_add(self.truncated_rows)
        ),
      ));
    }
    let title_count = self
      .properties
      .iter()
      .filter(|p| p.kind == NotionPropertyKind::Title)
      .count();
    if title_count == 0 {
      diagnostics.push(NotionDiagnostic::new(
        NotionDiagnosticCode::PropertyDowngraded,
        NotionDiagnosticSeverity::Warning,
        format!("$.database[{}]", self.database_id),
        "Notion database had no title column; first column promoted to title",
      ));
      if let Some(first) = self.properties.first_mut() {
        first.kind = NotionPropertyKind::Title;
      }
    } else if title_count > 1 {
      let mut first_seen = false;
      for property in self.properties.iter_mut() {
        if property.kind == NotionPropertyKind::Title {
          if first_seen {
            property.kind = NotionPropertyKind::RichText;
          } else {
            first_seen = true;
          }
        }
      }
    }
    Some(NotionDocument {
      database_id: self.database_id,
      title: if self.title.is_empty() {
        "Untitled Notion database".to_string()
      } else {
        self.title
      },
      description: self.description,
      properties: self.properties,
      rows: self.rows,
    })
  }
}

impl PendingRow {
  fn into_row(mut self, database_id: &str, row_index: usize, diagnostics: &mut Vec<NotionDiagnostic>) -> NotionRow {
    self.page_id = match self.page_id_candidates.len() {
      1 => self.page_id_candidates.pop_first().unwrap_or_default(),
      0 => self.page_id,
      count => {
        diagnostics.push(NotionDiagnostic::new(
          NotionDiagnosticCode::PageBodyAmbiguous,
          NotionDiagnosticSeverity::Warning,
          format!("$.database[{database_id}].rows[{row_index}].pageId"),
          format!("Title cell contains {count} different archive Page links; no body was attached"),
        ));
        String::new()
      }
    };
    let title = if self.title.trim().is_empty() {
      self
        .cells
        .iter()
        .find_map(|cell| cell.raw_text.clone().filter(|t| !t.trim().is_empty()))
        .unwrap_or_else(|| self.page_id.chars().take(12).collect::<String>())
    } else {
      self.title
    };
    NotionRow {
      page_id: self.page_id,
      title,
      icon: self.icon,
      cover_url: self.cover_url,
      page_body: None,
      properties: self.cells,
    }
  }
}

fn notion_archive_page_id(start: &BytesStart) -> Option<String> {
  let href = notion_link_href(start)?;
  let trimmed = href.trim();
  if !is_safe_link_href(trimmed) || is_safe_external_href(trimmed) || trimmed.starts_with('#') {
    return None;
  }
  let path = trimmed.split(['?', '#']).next().unwrap_or_default();
  if !is_notion_page_path(path) {
    return None;
  }
  let decoded = urlencoding::decode(path).ok()?;
  if decoded.contains('\\') || decoded.chars().any(char::is_control) {
    return None;
  }
  Some(derive_page_id_from_path(&decoded))
}

fn notion_cell_asset_href(start: &BytesStart) -> Option<String> {
  let href = notion_link_href(start)?;
  normalize_relative_asset_href(&href)
}

fn notion_cell_img_src(start: &BytesStart) -> Option<String> {
  let src = start
    .attributes()
    .flatten()
    .find(|attribute| attribute.key.as_ref() == b"src")
    .and_then(|attribute| attribute.normalized_value(XmlVersion::Implicit1_0).ok())
    .map(|value| value.into_owned())?;
  normalize_relative_asset_href(&src)
}

fn normalize_relative_asset_href(raw: &str) -> Option<String> {
  let trimmed = raw.trim();
  if !is_safe_link_href(trimmed) || is_safe_external_href(trimmed) || trimmed.starts_with('#') {
    return None;
  }
  let path = trimmed.split(['?', '#']).next().unwrap_or_default();
  let decoded = urlencoding::decode(path).ok()?.into_owned();
  if decoded.contains('\\') || decoded.chars().any(char::is_control) {
    return None;
  }
  let clean = decoded.trim().trim_start_matches("./");
  if clean.is_empty() || clean.starts_with('/') || clean.split('/').any(|segment| segment == "..") {
    return None;
  }
  Some(clean.to_string())
}

fn blank_property_for_index(_total: usize, index: usize) -> NotionProperty {
  NotionProperty {
    name: format!("Column {index}"),
    kind: if index == 0 {
      NotionPropertyKind::Title
    } else {
      NotionPropertyKind::RichText
    },
    raw_text: None,
    rich_text: Vec::new(),
    rich_text_lossy: false,
    select_options: Vec::new(),
    date_start: None,
    date_end: None,
    number: None,
    checkbox: None,
    relation_targets: Vec::new(),
    rollup_aggregate: None,
    file_paths: Vec::new(),
    url: None,
    email: None,
    phone: None,
    people: Vec::new(),
    tags: Vec::new(),
  }
}

fn notion_rich_text_mark(tag: &str, start: &BytesStart) -> Option<NotionRichTextMark> {
  match tag {
    "strong" | "b" => Some(NotionRichTextMark::Bold),
    "em" | "i" => Some(NotionRichTextMark::Italic),
    "s" | "del" | "strike" => Some(NotionRichTextMark::Strike),
    "code" => Some(NotionRichTextMark::Code),
    "a" => notion_link_href(start)
      .filter(|href| is_safe_external_href(href))
      .map(|href| NotionRichTextMark::Link {
        href: href.trim().to_string(),
      }),
    _ => None,
  }
}

fn notion_link_href(start: &BytesStart) -> Option<String> {
  start
    .attributes()
    .flatten()
    .find(|attribute| attribute.key.as_ref() == b"href")
    .and_then(|attribute| attribute.normalized_value(XmlVersion::Implicit1_0).ok())
    .map(|href| href.into_owned())
}

fn notion_rich_text_unsupported_format_tag(tag: &str) -> bool {
  matches!(tag, "u" | "mark" | "sub" | "sup")
}

fn notion_rich_text_mark_tag(tag: &str) -> bool {
  matches!(tag, "strong" | "b" | "em" | "i" | "s" | "del" | "strike" | "code" | "a")
}

fn notion_rich_text_mark_matches_tag(mark: &NotionRichTextMark, tag: &str) -> bool {
  matches!(
    (mark, tag),
    (NotionRichTextMark::Bold, "strong" | "b")
      | (NotionRichTextMark::Italic, "em" | "i")
      | (NotionRichTextMark::Strike, "s" | "del" | "strike")
      | (NotionRichTextMark::Code, "code")
      | (NotionRichTextMark::Link { .. }, "a")
  )
}

fn column_display_name(start: &BytesStart) -> String {
  for attribute in start.attributes().flatten() {
    if attribute.key.as_ref() == b"data-property-name" {
      return attribute
        .normalized_value(XmlVersion::Implicit1_0)
        .ok()
        .map(|cow| cow.into_owned())
        .unwrap_or_default();
    }
  }
  String::new()
}

fn read_property_type(start: &BytesStart) -> NotionPropertyKind {
  for attribute in start.attributes().flatten() {
    if attribute.key.as_ref() == b"data-property-type"
      && let Ok(decoded) = attribute.normalized_value(XmlVersion::Implicit1_0)
    {
      return notion_kind_from_str(&decoded);
    }
  }
  NotionPropertyKind::RichText
}

fn notion_kind_from_str(value: &str) -> NotionPropertyKind {
  match value {
    "title" => NotionPropertyKind::Title,
    "rich_text" => NotionPropertyKind::RichText,
    "number" => NotionPropertyKind::Number,
    "checkbox" => NotionPropertyKind::Checkbox,
    "select" => NotionPropertyKind::Select,
    "multi_select" => NotionPropertyKind::MultiSelect,
    "status" => NotionPropertyKind::Status,
    "date" => NotionPropertyKind::Date,
    "date_time" | "datetime" => NotionPropertyKind::DateTime,
    "url" => NotionPropertyKind::Url,
    "email" => NotionPropertyKind::Email,
    "phone_number" => NotionPropertyKind::Phone,
    "people" | "person" => NotionPropertyKind::People,
    "files" | "files_v2" => NotionPropertyKind::Files,
    "relation" => NotionPropertyKind::Relation,
    "rollup" => NotionPropertyKind::Rollup,
    "formula" => NotionPropertyKind::Formula,
    "verification" => NotionPropertyKind::Verification,
    "created_time" => NotionPropertyKind::CreatedTime,
    "created_by" => NotionPropertyKind::CreatedBy,
    "last_edited_time" => NotionPropertyKind::LastEditedTime,
    "last_edited_by" => NotionPropertyKind::LastEditedBy,
    _ => NotionPropertyKind::RichText,
  }
}

fn apply_cell_value(
  target: &mut NotionProperty,
  text: &str,
  _path_stack: &[String],
  page_titles: &BTreeMap<String, String>,
  saw_file_element: bool,
  diagnostics: &mut Vec<NotionDiagnostic>,
) {
  let trimmed = text.trim();
  if trimmed.is_empty() && target.relation_targets.is_empty() && target.file_paths.is_empty() {
    return;
  }
  match target.kind {
    NotionPropertyKind::Number if target.number.is_none() => {
      target.number = trimmed.parse::<f64>().ok();
    }
    NotionPropertyKind::Checkbox if target.checkbox.is_none() => {
      target.checkbox = Some(matches!(
        trimmed.to_ascii_lowercase().as_str(),
        "true" | "yes" | "1" | "checked"
      ));
    }
    NotionPropertyKind::Select | NotionPropertyKind::Status
      if !trimmed.is_empty() && !target.select_options.iter().any(|opt| opt == trimmed) =>
    {
      target.select_options.push(trimmed.to_string());
    }
    NotionPropertyKind::MultiSelect => {
      let mut seen: HashSet<&str> = target.select_options.iter().map(String::as_str).collect();
      let mut added = Vec::new();
      for chunk in trimmed.split(',') {
        let part = chunk.trim();
        if part.is_empty() {
          continue;
        }
        if seen.insert(part) {
          added.push(part.to_string());
        }
      }
      target.select_options.extend(added);
    }
    NotionPropertyKind::Date | NotionPropertyKind::DateTime => {
      if target.date_start.is_none() && !trimmed.is_empty() {
        target.date_start = Some(trimmed.to_string());
      } else if target.date_end.is_none()
        && !trimmed.is_empty()
        && trimmed != target.date_start.as_deref().unwrap_or("")
      {
        target.date_end = Some(trimmed.to_string());
      }
    }
    NotionPropertyKind::Url if target.url.is_none() && !trimmed.is_empty() => {
      target.url = Some(trimmed.to_string());
    }
    NotionPropertyKind::Email if target.email.is_none() && !trimmed.is_empty() => {
      target.email = Some(trimmed.to_string());
    }
    NotionPropertyKind::Phone if target.phone.is_none() && !trimmed.is_empty() => {
      target.phone = Some(trimmed.to_string());
    }
    NotionPropertyKind::People => {
      let mut seen: HashSet<&str> = target.people.iter().map(String::as_str).collect();
      let mut added = Vec::new();
      for chunk in trimmed.split(',') {
        let part = chunk.trim();
        if part.is_empty() {
          continue;
        }
        if seen.insert(part) {
          added.push(part.to_string());
        }
      }
      target.people.extend(added);
    }
    NotionPropertyKind::Files => {
      if target.file_paths.is_empty() && !saw_file_element {
        let mut seen: HashSet<String> = HashSet::new();
        for chunk in trimmed.split(',') {
          let part = chunk.trim();
          if part.is_empty() {
            continue;
          }
          let validated = if is_safe_external_href(part) {
            Some(part.to_string())
          } else {
            normalize_relative_asset_href(part)
          };
          if let Some(clean) = validated
            && seen.insert(clean.clone())
          {
            target.file_paths.push(clean);
          }
        }
      }
    }
    NotionPropertyKind::Relation => {
      if target.relation_targets.is_empty() && !trimmed.is_empty() {
        target.relation_targets.push(trimmed.to_ascii_lowercase());
      }
      for page_id in &target.relation_targets {
        if !page_titles.contains_key(page_id) {
          diagnostics.push(NotionDiagnostic::new(
            NotionDiagnosticCode::DroppedPageMention,
            NotionDiagnosticSeverity::Warning,
            format!("$.database.rows[{}].relation", target.name),
            format!("Relation target page '{page_id}' is not part of the import"),
          ));
        }
      }
    }
    NotionPropertyKind::Rollup if target.rollup_aggregate.is_none() && !trimmed.is_empty() => {
      target.rollup_aggregate = Some(trimmed.to_string());
    }
    NotionPropertyKind::Verification
    | NotionPropertyKind::CreatedTime
    | NotionPropertyKind::CreatedBy
    | NotionPropertyKind::LastEditedTime
    | NotionPropertyKind::LastEditedBy => {
      diagnostics.push(NotionDiagnostic::new(
        NotionDiagnosticCode::DroppedVerificationStatus,
        NotionDiagnosticSeverity::Info,
        format!("$.database.rows[{}].{}", target.name, tag_of_kind(target.kind)),
        format!(
          "Notion '{}' property is informational and was not imported",
          tag_of_kind(target.kind)
        ),
      ));
    }
    _ => {}
  }
}

fn tag_of_kind(kind: NotionPropertyKind) -> &'static str {
  match kind {
    NotionPropertyKind::Verification => "verification",
    NotionPropertyKind::CreatedTime => "created_time",
    NotionPropertyKind::CreatedBy => "created_by",
    NotionPropertyKind::LastEditedTime => "last_edited_time",
    NotionPropertyKind::LastEditedBy => "last_edited_by",
    _ => "unknown",
  }
}

/// Parse a single Notion HTML buffer (not wrapped in a ZIP).
#[instrument(skip(content), fields(input_bytes = content.len()))]
pub fn parse_notion_html(content: &[u8]) -> NotionParseResult {
  if content.len() > MAX_HTML_BYTES {
    let diagnostics = vec![NotionDiagnostic::new(
      NotionDiagnosticCode::Unsupported,
      NotionDiagnosticSeverity::Error,
      "$.html",
      format!("HTML exceeds {MAX_HTML_BYTES} bytes; import aborted"),
    )];
    return NotionParseResult {
      databases: Vec::new(),
      diagnostics,
      source: NotionSource::Html,
      assets: BTreeMap::new(),
    };
  }
  let html = String::from_utf8_lossy(content);
  let page_id = derive_page_id_from_path("inline.html");
  let mut diagnostics: Vec<NotionDiagnostic> = Vec::new();
  let page_titles: BTreeMap<String, String> = BTreeMap::new();
  let (databases, _title) = parse_notion_html_page(&html, &page_id, &page_titles, &mut diagnostics);
  if databases.is_empty() {
    diagnostics.push(NotionDiagnostic::new(
      NotionDiagnosticCode::Unsupported,
      NotionDiagnosticSeverity::Error,
      "$.html",
      "Notion HTML did not contain a database table",
    ));
  }
  debug!(
    databases = databases.len(),
    diagnostics = diagnostics.len(),
    "notion html parse complete"
  );
  NotionParseResult {
    databases,
    diagnostics,
    source: NotionSource::Html,
    assets: BTreeMap::new(),
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn zip_entries(entries: &[(&str, &str)]) -> Vec<u8> {
    use std::io::Write;

    let mut bytes = Vec::new();
    {
      let cursor = std::io::Cursor::new(&mut bytes);
      let mut archive = zip::ZipWriter::new(cursor);
      let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
      for (path, content) in entries {
        archive.start_file(*path, options).expect("start entry");
        archive.write_all(content.as_bytes()).expect("write entry");
      }
      archive.finish().expect("finish archive");
    }
    bytes
  }

  #[test]
  fn derive_page_id_picks_trailing_hex_across_html_md_and_csv() {
    assert_eq!(
      derive_page_id_from_path("My Tasks abc123def45678901234567890abcdef.html"),
      "abc123def45678901234567890abcdef"
    );
    assert_eq!(
      derive_page_id_from_path("Teams/Core Team 8888888888888888888888888888888a.md"),
      "8888888888888888888888888888888a"
    );
    assert_eq!(
      derive_page_id_from_path("Sprint Tracker 77777777777777777777777777777777_all.csv"),
      "77777777777777777777777777777777"
    );
    assert_eq!(
      derive_page_id_from_path("Tasks.csv"),
      derive_page_id_from_path("Tasks_all.csv")
    );
    assert_eq!(derive_page_id_from_path(".html"), derive_page_id_from_path(".html"));
  }

  #[test]
  fn derive_page_id_falls_back_to_slug() {
    let id = derive_page_id_from_path("Folder/My Tasks.html");
    assert_eq!(id, "My_Tasks");
  }

  #[test]
  fn notion_kind_round_trip() {
    assert_eq!(notion_kind_from_str("title"), NotionPropertyKind::Title);
    assert_eq!(notion_kind_from_str("multi_select"), NotionPropertyKind::MultiSelect);
    assert_eq!(notion_kind_from_str("nonsense"), NotionPropertyKind::RichText);
  }

  #[test]
  fn html5_void_elements_and_fixture_tables_parse_cleanly() {
    // Mirrors the exact HTML5 header (`<meta charset="utf-8">`) and void tags
    // (`<br>`, `<img>`, `<hr>`) emitted by official Notion HTML exports and
    // `notion-workspace-html-valid.zip`.
    let html = r#"<!doctype html><html><head><meta charset="utf-8"><link rel="stylesheet" href="x.css"><title>Roadmap Tasks</title></head><body>
      <article class="page sans"><header><h1 class="page-title">Roadmap Tasks</h1></header><div class="page-body">
      <table class="collection-content"><thead><tr>
        <th data-property-name="Name" data-property-type="title">Name</th>
        <th data-property-name="Notes" data-property-type="rich_text">Notes</th>
        <th data-property-name="Team" data-property-type="relation">Team</th>
        <th data-property-name="Files" data-property-type="files">Files</th>
      </tr></thead><tbody><tr>
        <td><a href="Roadmap%20Tasks/Ship%203333333333333333333333333333333a.html">Ship</a></td>
        <td>Line 1<br>Line 2</td>
        <td><a href="Teams/Platform%204444444444444444444444444444444a.html">Platform</a></td>
        <td><img src="Product%20Handbook/diagram.png"><a href="Product%20Handbook/spec.pdf">spec.pdf</a></td>
      </tr></tbody></table></div></article></body></html>"#;
    let parsed = parse_notion_html(html.as_bytes());
    assert!(
      parsed
        .diagnostics
        .iter()
        .all(|d| d.severity != NotionDiagnosticSeverity::Error),
      "HTML5 void tags must not trigger HtmlParseFailed: {:?}",
      parsed.diagnostics
    );
    assert_eq!(parsed.databases.len(), 1);
    let db = &parsed.databases[0];
    assert_eq!(db.title, "Roadmap Tasks");
    let row = &db.rows[0];
    assert_eq!(row.page_id, "3333333333333333333333333333333a");
    assert!(
      row.properties[1]
        .rich_text
        .iter()
        .any(|part| matches!(part, NotionRichTextInline::HardBreak))
    );
    assert_eq!(
      row.properties[2].relation_targets,
      vec!["4444444444444444444444444444444a".to_string()]
    );
    assert_eq!(
      row.properties[3].file_paths,
      vec![
        "Product Handbook/diagram.png".to_string(),
        "Product Handbook/spec.pdf".to_string()
      ]
    );
  }

  #[test]
  fn html_cell_asset_href_rejects_traversal_and_unsafe_schemes() {
    let html = r#"<html><head><title>Sec</title></head><body><table class="collection-content">
      <thead><tr>
        <th data-property-name="Name" data-property-type="title">Name</th>
        <th data-property-name="Files" data-property-type="files">Files</th>
      </tr></thead><tbody>
      <tr>
        <td><a href="  https://evil.test/Task%2011111111111111111111111111111111.html">Row 1</a></td>
        <td><a href="vbscript:evil">x</a><a href="../../etc/passwd">../../etc/passwd</a><a href="file:///etc/passwd">z</a></td>
      </tr>
      <tr>
        <td>Row 2</td>
        <td>../../etc/passwd, javascript:alert(1), assets/safe.png</td>
      </tr>
      </tbody></table></body></html>"#;
    let parsed = parse_notion_html(html.as_bytes());
    let row0 = &parsed.databases[0].rows[0];
    assert!(row0.page_id.is_empty(), "external URL must not extract archive page_id");
    assert!(
      row0.properties[1].file_paths.is_empty(),
      "rejected anchor/img file links must not fall back to anchor text: {:?}",
      row0.properties[1].file_paths
    );
    let row1 = &parsed.databases[0].rows[1];
    assert_eq!(
      row1.properties[1].file_paths,
      vec!["assets/safe.png".to_string()],
      "plain-text Files fallback must still validate paths and drop traversal/unsafe schemes"
    );
  }

  #[test]
  fn deeply_nested_html_does_not_oom_or_panic() {
    let depth = 500;
    let mut html = String::from("<html><head><title>Deep</title></head><body>");
    for _ in 0..depth {
      html.push_str("<div>");
    }
    html.push_str("payload");
    for _ in 0..depth {
      html.push_str("</div>");
    }
    html.push_str(
      r#"<table class="collection-content"><thead><tr><th data-property-name="Name" data-property-type="title">Name</th></tr></thead><tbody><tr><td>OK</td></tr></tbody></table></body></html>"#,
    );
    let parsed = parse_notion_html(html.as_bytes());
    assert_eq!(parsed.databases.len(), 1);
    assert_eq!(parsed.databases[0].rows[0].title, "OK");
  }

  #[test]
  fn zip_row_body_matches_archive_link_id_independent_of_entry_order() {
    let page_id = "11111111111111111111111111111111";
    let database = format!(
      r#"<html><head><title>Tasks</title></head><body><table class="collection-content">
      <thead><tr><th data-property-name="Name" data-property-type="title">Name</th></tr></thead>
      <tbody><tr><td><a href="Task%20{page_id}.html">Task</a></td></tr></tbody></table></body></html>"#
    );
    let page =
      "<html><head><title>Task</title></head><body><h1 class=\"page-title\">Task</h1><p>Body</p></body></html>";
    let page_path = format!("Task {page_id}.html");
    let archive = zip_entries(&[
      (page_path.as_str(), page),
      ("Tasks aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.html", &database),
    ]);

    let parsed = parse_notion_zip(&archive);
    let row = &parsed.databases[0].rows[0];
    assert_eq!(row.page_id, page_id);
    assert_eq!(
      row.page_body.as_ref().map(|body| body.html_fragment.as_str()),
      Some("<p>Body</p>")
    );
    assert!(!parsed.diagnostics.iter().any(|diagnostic| {
      matches!(
        diagnostic.code.as_str(),
        "MIX_DATABASE_NOTION_PAGE_BODY_MISSING" | "MIX_DATABASE_NOTION_PAGE_BODY_AMBIGUOUS"
      )
    }));
  }

  #[test]
  fn duplicate_normalized_page_ids_are_ambiguous_and_never_title_matched() {
    let page_id = "22222222222222222222222222222222";
    let database = format!(
      r#"<html><head><title>Tasks</title></head><body><table class="collection-content">
      <thead><tr><th data-property-name="Name" data-property-type="title">Name</th></tr></thead>
      <tbody><tr><td><a href="Task%20{page_id}.html">Task</a></td></tr></tbody></table></body></html>"#
    );
    let first_page_path = format!("Folder A/Task {page_id}.html");
    let second_page_path = format!("Folder B/Task {page_id}.html");
    let archive = zip_entries(&[
      ("Tasks aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.html", &database),
      (first_page_path.as_str(), "<html><body><p>A</p></body></html>"),
      (second_page_path.as_str(), "<html><body><p>B</p></body></html>"),
    ]);

    let parsed = parse_notion_zip(&archive);
    assert!(parsed.databases[0].rows[0].page_body.is_none());
    assert!(
      parsed
        .diagnostics
        .iter()
        .any(|diagnostic| diagnostic.code == NotionDiagnosticCode::PageBodyAmbiguous.as_str())
    );
  }

  #[test]
  fn parse_single_database_table() {
    let html = r#"
      <html>
        <head><title>My Tasks</title></head>
        <body>
          <table class="collection-content">
            <thead>
              <tr>
                <th data-property-name="Name" data-property-type="title">Name</th>
                <th data-property-name="Done" data-property-type="checkbox">Done</th>
              </tr>
            </thead>
            <tbody>
              <tr>
                <td>Write spec</td>
                <td>true</td>
              </tr>
              <tr>
                <td>Send for review</td>
                <td>false</td>
              </tr>
            </tbody>
          </table>
        </body>
      </html>
    "#;
    let result = parse_notion_html(html.as_bytes());
    assert_eq!(result.source, NotionSource::Html);
    assert_eq!(result.databases.len(), 1);
    let db = &result.databases[0];
    assert_eq!(db.title, "My Tasks");
    assert_eq!(db.properties.len(), 2);
    assert_eq!(db.properties[0].kind, NotionPropertyKind::Title);
    assert_eq!(db.properties[1].kind, NotionPropertyKind::Checkbox);
    assert_eq!(db.rows.len(), 2);
    assert_eq!(db.rows[0].title, "Write spec");
    assert_eq!(db.rows[0].properties[0].raw_text.as_deref(), Some("Write spec"));
    assert_eq!(db.rows[0].properties[1].checkbox, Some(true));
    assert_eq!(db.rows[1].properties[1].checkbox, Some(false));
  }

  #[test]
  fn parse_html_without_table_emits_diagnostic() {
    let html = "<html><body><p>Not a database</p></body></html>";
    let result = parse_notion_html(html.as_bytes());
    assert!(result.databases.is_empty());
    assert!(
      result
        .diagnostics
        .iter()
        .any(|d| d.code == NotionDiagnosticCode::Unsupported.as_str())
    );
  }
}
