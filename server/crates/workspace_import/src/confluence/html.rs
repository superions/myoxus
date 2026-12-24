// SPDX-License-Identifier: AGPL-3.0-or-later
//! Streaming decoder for Confluence HTML Space Exports (`index.html`, per-page
//! `.html` files, and `attachments/<pageId>/...`).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::File;
use std::path::Path;

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use super::{
  MAX_XML_NESTING_DEPTH, collapse_whitespace, invalid, is_html_void_element, normalize_document_title,
  read_bounded_utf8_entry, sanitize_parent_hierarchy, stream_hash_zip_entry,
};
use crate::archive::{ArchiveEntry, percent_decode_utf8_fallback};
use crate::{
  DecodedAsset, DecodedDocument, DecodedDocumentContent, DecodedOmittedObjectCounts, DecodedWorkspace,
  DecodedWorkspaceTag, WorkspaceImportDiagnostic, WorkspaceImportDiagnosticCode, WorkspaceImportFormat,
  WorkspaceImportLimits,
};

const MAX_RETAINED_HTML_BODY_BYTES: u64 = 512 * 1024 * 1024;
const MAX_HTML_LABELS_PER_PAGE: usize = 1_024;

#[derive(Debug, Default)]
struct ParsedHtmlIndex {
  space_title: Option<String>,
  space_key: Option<String>,
  explicit_home_href: Option<String>,
  /// Ordered tree nodes: `(raw_relative_href, parent_raw_relative_href, link_title)`.
  tree_nodes: Vec<(String, Option<String>, String)>,
}

#[derive(Debug, Default)]
struct ParsedHtmlPageMeta {
  title: Option<String>,
  labels: Vec<String>,
  comment_count: usize,
}

#[derive(Default)]
struct IndexCaptureState {
  in_title: bool,
  title_text: String,
  heading_depth: usize,
  heading_text: String,
  in_th: bool,
  in_td: bool,
  cell_text: String,
  last_th_label: String,
  active_link_href: Option<String>,
  active_link_in_td: bool,
  active_link_text: String,
}

impl IndexCaptureState {
  fn push_text(&mut self, chunk: &str) {
    if self.in_title && self.title_text.len() < 1024 {
      self.title_text.push_str(chunk);
    }
    if self.heading_depth > 0 && self.heading_text.len() < 1024 {
      self.heading_text.push_str(chunk);
    }
    if (self.in_th || self.in_td) && self.cell_text.len() < 1024 {
      self.cell_text.push_str(chunk);
    }
    if self.active_link_href.is_some() && self.active_link_text.len() < 1024 {
      self.active_link_text.push_str(chunk);
    }
  }
}

pub(super) fn decode_confluence_html_zip(
  zip_path: &Path,
  entries: Vec<ArchiveEntry>,
  unwrapped_root_dir: Option<String>,
  mut excluded_entries: usize,
  limits: WorkspaceImportLimits,
  effective_limits: crate::ArchiveLimits,
) -> Result<DecodedWorkspace, WorkspaceImportDiagnostic> {
  let file = File::open(zip_path).map_err(|_| invalid("Confluence space ZIP source cannot be opened"))?;
  let mut archive =
    zip::ZipArchive::new(file).map_err(|_| invalid("Confluence space source is not a valid ZIP archive"))?;

  let index_entry = entries
    .iter()
    .find(|entry| !entry.directory && entry.name.eq_ignore_ascii_case("index.html"))
    .cloned()
    .ok_or_else(|| invalid("Confluence HTML archive is missing index.html"))?;

  let max_doc = limits.max_document_bytes.min(effective_limits.max_entry_bytes);
  let index_bytes = read_bounded_utf8_entry(&mut archive, &index_entry, max_doc, "Confluence index.html")?;
  validate_html_safety(&index_bytes)?;
  let parsed_index = parse_confluence_index_html(&index_bytes);

  // Map lowercased page paths (excluding `attachments/` payloads!) to canonical
  // entry names for `index.html` tree matching.
  let mut html_path_by_lower: HashMap<String, String> = HashMap::new();
  for entry in &entries {
    if !entry.directory
      && !entry.name.eq_ignore_ascii_case("index.html")
      && !is_attachment_path(&entry.name)
      && is_html_path(&entry.name)
    {
      html_path_by_lower.insert(entry.name.to_ascii_lowercase(), entry.name.clone());
    }
  }

  let mut tree_info_by_path: HashMap<String, (Option<String>, String, usize)> = HashMap::new();
  let mut top_level_tree_pages: Vec<String> = Vec::new();
  for (order_idx, (raw_href, parent_raw, link_title)) in parsed_index.tree_nodes.into_iter().enumerate() {
    let Some(canonical_target) = resolve_html_href_to_entry(&raw_href, &html_path_by_lower) else {
      continue;
    };
    if tree_info_by_path.contains_key(&canonical_target) {
      continue;
    }
    let canonical_parent = parent_raw
      .as_deref()
      .and_then(|p| resolve_html_href_to_entry(p, &html_path_by_lower))
      .filter(|p| p != &canonical_target);
    if canonical_parent.is_none() {
      top_level_tree_pages.push(canonical_target.clone());
    }
    tree_info_by_path.insert(canonical_target, (canonical_parent, link_title, order_idx));
  }

  let space_title = parsed_index
    .space_title
    .as_deref()
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .map(ToOwned::to_owned)
    .or_else(|| {
      unwrapped_root_dir
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
    })
    .unwrap_or_else(|| "Confluence Space".to_string());

  let mut documents = Vec::new();
  let mut assets = Vec::new();
  let mut workspace_tags_by_lower: BTreeMap<String, DecodedWorkspaceTag> = BTreeMap::new();
  let mut total_asset_bytes = 0_u64;
  let mut total_retained_doc_bytes = 0_u64;
  let mut total_comments = 0_usize;

  for entry in &entries {
    if entry.directory || entry.name.eq_ignore_ascii_case("index.html") {
      continue;
    }

    // Attachments always stay binary/file assets regardless of extension
    // (`.html`, `.css`, `.js` inside `attachments/` are user attachments, never
    // Confluence pages or skin boilerplate).
    if is_attachment_path(&entry.name) {
      if assets.len() >= limits.max_assets {
        return Err(WorkspaceImportDiagnostic::blocking(
          WorkspaceImportDiagnosticCode::MixWorkspaceImportUploadLimit,
          "Confluence space archive exceeds the configured asset count limit",
        ));
      }
      let (actual_size, content_hash) = stream_hash_zip_entry(
        &mut archive,
        entry,
        effective_limits.max_entry_bytes,
        limits.max_asset_bytes,
        &mut total_asset_bytes,
      )?;
      assets.push(DecodedAsset {
        source_key: entry.name.clone(),
        size_bytes: actual_size,
        content_hash,
        alias_keys: Vec::new(),
      });
      continue;
    }

    if is_confluence_html_excluded_entry(&entry.name) {
      excluded_entries = excluded_entries.saturating_add(1);
      continue;
    }

    if is_html_path(&entry.name) {
      if documents.len() >= limits.max_documents {
        return Err(WorkspaceImportDiagnostic::blocking(
          WorkspaceImportDiagnosticCode::MixWorkspaceImportUploadLimit,
          "Confluence space archive exceeds the configured document limit",
        ));
      }
      if total_retained_doc_bytes.saturating_add(entry.size_bytes) > MAX_RETAINED_HTML_BODY_BYTES {
        return Err(WorkspaceImportDiagnostic::blocking(
          WorkspaceImportDiagnosticCode::MixWorkspaceImportArchiveLimit,
          "Confluence HTML space archive exceeds the retained document body byte limit",
        ));
      }
      let bytes = read_bounded_utf8_entry(&mut archive, entry, max_doc, "Confluence HTML document")?;
      total_retained_doc_bytes = total_retained_doc_bytes.saturating_add(bytes.len() as u64);
      if total_retained_doc_bytes > MAX_RETAINED_HTML_BODY_BYTES {
        return Err(WorkspaceImportDiagnostic::blocking(
          WorkspaceImportDiagnosticCode::MixWorkspaceImportArchiveLimit,
          "Confluence HTML space archive exceeds the retained document body byte limit",
        ));
      }
      validate_html_safety(&bytes)?;
      let meta = parse_confluence_page_html_meta(&bytes, &space_title, parsed_index.space_key.as_deref());
      total_comments = total_comments.saturating_add(meta.comment_count);

      let tree_entry = tree_info_by_path.get(&entry.name);
      let parent_source_id = tree_entry.and_then(|(parent, _, _)| parent.clone());
      let title = meta
        .title
        .filter(|t| !t.trim().is_empty())
        .or_else(|| {
          tree_entry
            .map(|(_, title, _)| title.clone())
            .filter(|t| !t.trim().is_empty())
        })
        .unwrap_or_else(|| title_from_confluence_html_filename(&entry.name));
      let order = match tree_entry {
        Some((_, _, idx)) => format!("t:{idx:010}:{}", entry.name),
        None => format!("z:{}", entry.name),
      };

      let mut doc_tags_set = BTreeSet::new();
      for label in meta.labels {
        let clean = label.trim();
        if clean.is_empty() {
          continue;
        }
        let lower = clean.to_ascii_lowercase();
        let canonical_name = workspace_tags_by_lower
          .entry(lower.clone())
          .or_insert_with(|| DecodedWorkspaceTag {
            id: format!("confluence-label:{lower}"),
            name: clean.to_string(),
            color_role: String::new(),
            description: None,
            archived: false,
            archived_at: None,
          })
          .name
          .clone();
        doc_tags_set.insert(canonical_name);
      }
      let doc_tags: Vec<String> = doc_tags_set.into_iter().collect();

      documents.push(DecodedDocument {
        source_id: entry.name.clone(),
        title: normalize_document_title(&title),
        mode: "page".to_string(),
        parent_source_id,
        order,
        created_at_ms: None,
        is_trashed: false,
        tags: doc_tags,
        content: DecodedDocumentContent::HtmlUtf8(bytes),
      });
    } else {
      if assets.len() >= limits.max_assets {
        return Err(WorkspaceImportDiagnostic::blocking(
          WorkspaceImportDiagnosticCode::MixWorkspaceImportUploadLimit,
          "Confluence space archive exceeds the configured asset count limit",
        ));
      }
      let (actual_size, content_hash) = stream_hash_zip_entry(
        &mut archive,
        entry,
        effective_limits.max_entry_bytes,
        limits.max_asset_bytes,
        &mut total_asset_bytes,
      )?;
      assets.push(DecodedAsset {
        source_key: entry.name.clone(),
        size_bytes: actual_size,
        content_hash,
        alias_keys: Vec::new(),
      });
    }
  }

  if documents.is_empty() {
    return Err(WorkspaceImportDiagnostic::blocking(
      WorkspaceImportDiagnosticCode::MixWorkspaceImportFormatUnsupported,
      "Confluence HTML space ZIP must contain at least one page HTML document",
    ));
  }

  documents.sort_by(|left, right| {
    left
      .order
      .cmp(&right.order)
      .then_with(|| left.source_id.cmp(&right.source_id))
  });
  assets.sort_by(|left, right| left.source_key.cmp(&right.source_key));

  let mut diagnostics = Vec::new();
  sanitize_parent_hierarchy(&mut documents, &mut diagnostics);

  let valid_doc_ids: HashSet<&str> = documents.iter().map(|d| d.source_id.as_str()).collect();
  let homepage_source_id = parsed_index
    .explicit_home_href
    .as_deref()
    .and_then(|href| resolve_html_href_to_entry(href, &html_path_by_lower))
    .filter(|id| valid_doc_ids.contains(id.as_str()))
    .or_else(|| {
      if top_level_tree_pages.len() == 1 && valid_doc_ids.contains(top_level_tree_pages[0].as_str()) {
        Some(top_level_tree_pages[0].clone())
      } else {
        None
      }
    });

  Ok(DecodedWorkspace {
    format: WorkspaceImportFormat::ConfluenceZip,
    title: space_title,
    workspace_tags: workspace_tags_by_lower.into_values().collect(),
    documents,
    assets,
    directories: Vec::new(),
    unwrapped_root_dir,
    homepage_source_id,
    space_key: parsed_index.space_key,
    omitted_counts: DecodedOmittedObjectCounts {
      comments: total_comments,
      excluded_entries,
      ..DecodedOmittedObjectCounts::default()
    },
    diagnostics,
  })
}

fn is_attachment_path(path: &str) -> bool {
  path.len() > b"attachments/".len() && path.as_bytes()[..b"attachments/".len()].eq_ignore_ascii_case(b"attachments/")
}

fn is_html_path(path: &str) -> bool {
  let lower = path.to_ascii_lowercase();
  lower.ends_with(".html") || lower.ends_with(".htm")
}

fn is_confluence_html_excluded_entry(path: &str) -> bool {
  let lower = path.to_ascii_lowercase();
  lower.starts_with("styles/")
    || lower.starts_with("images/icons/")
    || lower.starts_with("images/border/")
    || lower.ends_with(".css")
    || lower.ends_with(".js")
    || lower == "favicon.ico"
}

fn configure_lenient_html_reader(reader: &mut Reader<&[u8]>) {
  let cfg = reader.config_mut();
  cfg.check_end_names = false;
  cfg.allow_dangling_amp = true;
  cfg.allow_unmatched_ends = true;
  cfg.expand_empty_elements = false;
}

/// Validate Confluence HTML safety using a streaming `quick-xml` scan:
/// - Rejects any `<!DOCTYPE ...>` carrying an internal subset, `ENTITY`,
///   `SYSTEM`, or non-HTML5 declaration (only bare `<!DOCTYPE html>` is allowed).
/// - Enforces element nesting depth `<= MAX_XML_NESTING_DEPTH` (100), handling
///   standard HTML void elements and optional end-tag auto-closing cleanly.
fn validate_html_safety(bytes: &[u8]) -> Result<(), WorkspaceImportDiagnostic> {
  let mut reader = Reader::from_reader(bytes);
  configure_lenient_html_reader(&mut reader);

  let mut buf = Vec::with_capacity(4 * 1024);
  let mut open_tags: Vec<String> = Vec::new();

  loop {
    buf.clear();
    match reader.read_event_into(&mut buf) {
      Ok(Event::Eof) => break,
      Ok(Event::DocType(ref dt)) => {
        let text = String::from_utf8_lossy(dt.as_ref());
        if !text.trim().eq_ignore_ascii_case("html") {
          return Err(invalid(
            "Confluence HTML document contains an unsupported or unsafe DOCTYPE declaration",
          ));
        }
      }
      Ok(Event::Start(ref start)) => {
        let tag = String::from_utf8_lossy(start.name().as_ref()).to_ascii_lowercase();
        if is_html_void_element(&tag) {
          if open_tags.len().saturating_add(1) > MAX_XML_NESTING_DEPTH {
            return Err(invalid("Confluence HTML exceeds maximum element nesting depth"));
          }
          continue;
        }
        while let Some(top) = open_tags.last() {
          let auto_close = matches!(
            (top.as_str(), tag.as_str()),
            (
              "p",
              "p"
                | "div"
                | "h1"
                | "h2"
                | "h3"
                | "h4"
                | "h5"
                | "h6"
                | "ul"
                | "ol"
                | "table"
                | "hr"
                | "blockquote"
                | "pre"
                | "section"
                | "article"
                | "header"
                | "footer"
                | "nav"
                | "aside"
                | "main"
                | "dl"
                | "figure"
            ) | ("li", "li")
              | ("dt", "dt" | "dd")
              | ("dd", "dt" | "dd")
              | ("td" | "th", "td" | "th" | "tr")
              | ("tr", "tr")
              | ("option", "option")
          );
          if auto_close {
            open_tags.pop();
          } else {
            break;
          }
        }
        open_tags.push(tag);
        if open_tags.len() > MAX_XML_NESTING_DEPTH {
          return Err(invalid("Confluence HTML exceeds maximum element nesting depth"));
        }
      }
      Ok(Event::Empty(_)) => {
        if open_tags.len().saturating_add(1) > MAX_XML_NESTING_DEPTH {
          return Err(invalid("Confluence HTML exceeds maximum element nesting depth"));
        }
      }
      Ok(Event::End(ref end)) => {
        let tag = String::from_utf8_lossy(end.name().as_ref()).to_ascii_lowercase();
        if let Some(pos) = open_tags.iter().rposition(|open| open == &tag) {
          open_tags.truncate(pos);
        }
      }
      Ok(_) => {}
      Err(_) => {
        return Err(invalid("Confluence HTML document could not be tokenized safely"));
      }
    }
  }
  Ok(())
}

fn parse_confluence_index_html(bytes: &[u8]) -> ParsedHtmlIndex {
  let mut result = ParsedHtmlIndex::default();
  let mut reader = Reader::from_reader(bytes);
  configure_lenient_html_reader(&mut reader);

  let mut buf = Vec::with_capacity(4 * 1024);
  let mut capture = IndexCaptureState::default();
  let mut ignored_section_depth = 0_usize;
  let mut nav_depth = 0_usize;
  let mut li_stack: Vec<Option<String>> = Vec::new();

  loop {
    buf.clear();
    match reader.read_event_into(&mut buf) {
      Ok(Event::Eof) | Err(_) => break,
      Ok(Event::Start(ref start)) => {
        let decoder = reader.decoder();
        let tag = String::from_utf8_lossy(start.name().as_ref()).to_ascii_lowercase();
        let id = read_html_attr_lossy(start, "id", decoder);
        let class = read_html_attr_lossy(start, "class", decoder);
        let is_void = is_html_void_element(&tag);

        if ignored_section_depth > 0 {
          if !is_void {
            ignored_section_depth += 1;
          }
          continue;
        }
        if id.as_deref().is_some_and(|v| {
          v.eq_ignore_ascii_case("breadcrumb-section")
            || v.eq_ignore_ascii_case("footer")
            || v.eq_ignore_ascii_case("header")
        }) || class
          .as_deref()
          .is_some_and(|c| has_html_class(c, "breadcrumbs") || has_html_class(c, "footer-body"))
        {
          if !is_void {
            ignored_section_depth = 1;
          }
          continue;
        }

        if capture.heading_depth > 0 && !is_void {
          capture.heading_depth += 1;
        } else if (tag == "h1" || id.as_deref() == Some("title-text") || id.as_deref() == Some("title-heading"))
          && result.space_title.is_none()
          && !is_void
        {
          capture.heading_depth = 1;
          capture.heading_text.clear();
        } else if tag == "title" {
          capture.in_title = true;
          capture.title_text.clear();
        }

        if tag == "th" {
          capture.in_th = true;
          capture.cell_text.clear();
        } else if tag == "td" {
          capture.in_td = true;
          capture.cell_text.clear();
        } else if tag == "ul" && !capture.in_td {
          nav_depth += 1;
        } else if tag == "li" && nav_depth > 0 && !capture.in_td {
          li_stack.push(None);
        } else if tag == "a"
          && let Some(href) = read_html_attr_lossy(start, "href", decoder)
          && let Some(normalized) = sanitize_raw_relative_html_href(&href)
        {
          capture.active_link_href = Some(normalized);
          capture.active_link_in_td = capture.in_td;
          capture.active_link_text.clear();
        }
      }
      Ok(Event::Text(ref text)) => {
        capture.push_text(&String::from_utf8_lossy(text.as_ref()));
      }
      Ok(Event::GeneralRef(ref r)) => {
        capture.push_text(&resolve_html_general_ref_lossy(r));
      }
      Ok(Event::End(ref end)) => {
        let tag = String::from_utf8_lossy(end.name().as_ref()).to_ascii_lowercase();
        let is_void = is_html_void_element(&tag);

        if ignored_section_depth > 0 {
          if !is_void {
            ignored_section_depth = ignored_section_depth.saturating_sub(1);
          }
          continue;
        }

        if capture.heading_depth > 0 && !is_void {
          capture.heading_depth -= 1;
          if capture.heading_depth == 0 {
            let collapsed = collapse_whitespace(&capture.heading_text);
            let clean = strip_confluence_title_suffix(&collapsed);
            if !clean.is_empty() && result.space_title.is_none() {
              result.space_title = Some(clean.to_string());
            }
          }
        }

        if tag == "title" {
          capture.in_title = false;
          let collapsed = collapse_whitespace(&capture.title_text);
          let clean = strip_confluence_title_suffix(&collapsed);
          if !clean.is_empty() && result.space_title.is_none() {
            result.space_title = Some(clean.to_string());
          }
        } else if tag == "th" {
          capture.in_th = false;
          capture.last_th_label = collapse_whitespace(&capture.cell_text).to_ascii_lowercase();
        } else if tag == "td" {
          capture.in_td = false;
          let val = collapse_whitespace(&capture.cell_text);
          if !val.is_empty() {
            if matches!(capture.last_th_label.as_str(), "key" | "space key") && result.space_key.is_none() {
              result.space_key = Some(val);
            } else if matches!(capture.last_th_label.as_str(), "name" | "space name") {
              result.space_title = Some(val);
            }
          }
          capture.last_th_label.clear();
        } else if tag == "a" {
          if let Some(href) = capture.active_link_href.take() {
            if capture.active_link_in_td && matches!(capture.last_th_label.as_str(), "home" | "home page" | "homepage")
            {
              result.explicit_home_href = Some(href);
            } else if nav_depth > 0 && !capture.in_td && !li_stack.is_empty() {
              let current_slot = li_stack.last_mut().expect("non-empty li_stack");
              if current_slot.is_none() {
                let parent = li_stack[..li_stack.len().saturating_sub(1)]
                  .iter()
                  .rev()
                  .find_map(|entry| entry.clone());
                let label = collapse_whitespace(&capture.active_link_text);
                result.tree_nodes.push((href.clone(), parent, label));
                *li_stack.last_mut().expect("non-empty li_stack") = Some(href);
              }
            }
          }
          capture.active_link_in_td = false;
          capture.active_link_text.clear();
        } else if tag == "li" && nav_depth > 0 && !capture.in_td {
          li_stack.pop();
        } else if tag == "ul" && nav_depth > 0 && !capture.in_td {
          nav_depth = nav_depth.saturating_sub(1);
        }
      }
      Ok(_) => {}
    }
  }
  result
}

fn parse_confluence_page_html_meta(bytes: &[u8], space_title: &str, space_key: Option<&str>) -> ParsedHtmlPageMeta {
  let mut meta = ParsedHtmlPageMeta::default();
  let mut reader = Reader::from_reader(bytes);
  configure_lenient_html_reader(&mut reader);

  let mut buf = Vec::with_capacity(4 * 1024);
  let mut doc_title_fallback: Option<String> = None;
  let mut h1_fallback: Option<String> = None;
  let mut title_span_value: Option<String> = None;

  let mut in_title_tag = false;
  let mut in_h1_tag = false;
  let mut title_span_depth = 0_usize;
  let mut label_list_depth = 0_usize;
  let mut label_item_depth = 0_usize;
  let mut comments_section_depth = 0_usize;
  let mut active_comment_depth = 0_usize;

  let mut current_text = String::new();
  let mut current_label_text = String::new();

  loop {
    buf.clear();
    match reader.read_event_into(&mut buf) {
      Ok(Event::Eof) | Err(_) => break,
      Ok(Event::Start(ref start)) => {
        let decoder = reader.decoder();
        let tag = String::from_utf8_lossy(start.name().as_ref()).to_ascii_lowercase();
        let id = read_html_attr_lossy(start, "id", decoder);
        let class = read_html_attr_lossy(start, "class", decoder);
        let rel = read_html_attr_lossy(start, "rel", decoder);
        let is_void = is_html_void_element(&tag);

        if title_span_depth > 0 && !is_void {
          title_span_depth += 1;
        } else if id.as_deref() == Some("title-text") && title_span_value.is_none() && !is_void {
          title_span_depth = 1;
          current_text.clear();
        } else if tag == "title" && doc_title_fallback.is_none() {
          in_title_tag = true;
          current_text.clear();
        } else if tag == "h1" && h1_fallback.is_none() {
          in_h1_tag = true;
          current_text.clear();
        }

        if label_list_depth > 0 {
          if !is_void {
            label_list_depth += 1;
          }
          if label_item_depth > 0 {
            if !is_void {
              label_item_depth += 1;
            }
          } else if ((tag == "li"
            && class
              .as_deref()
              .is_some_and(|c| has_html_class(c, "aui-label") || has_html_class(c, "label")))
            || (tag == "a"
              && (class
                .as_deref()
                .is_some_and(|c| has_html_class(c, "aui-label-split-main"))
                || rel.as_deref().is_some_and(|r| r.eq_ignore_ascii_case("tag"))))
            || (tag == "span" && class.as_deref().is_some_and(|c| has_html_class(c, "label"))))
            && !is_void
          {
            label_item_depth = 1;
            current_label_text.clear();
          }
        } else if (class
          .as_deref()
          .is_some_and(|c| has_html_class(c, "label-list") || has_html_class(c, "labels-content"))
          || id.as_deref() == Some("labels-section"))
          && !is_void
        {
          label_list_depth = 1;
        } else if tag == "a" && rel.as_deref().is_some_and(|r| r.eq_ignore_ascii_case("tag")) && !is_void {
          label_item_depth = 1;
          current_label_text.clear();
        }

        if comments_section_depth > 0 {
          if !is_void {
            comments_section_depth += 1;
          }
          if active_comment_depth > 0 {
            if !is_void {
              active_comment_depth += 1;
            }
          } else {
            let is_comment_node = id.as_deref().is_some_and(|v| {
              v.strip_prefix("comment-")
                .is_some_and(|suffix| !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()))
            }) || class.as_deref().is_some_and(|c| has_html_class(c, "comment"));
            if is_comment_node {
              meta.comment_count = meta.comment_count.saturating_add(1);
              if !is_void {
                active_comment_depth = 1;
              }
            }
          }
        } else if id.as_deref() == Some("comments-section") && !is_void {
          comments_section_depth = 1;
        }
      }
      Ok(Event::Text(ref text)) => {
        let chunk = String::from_utf8_lossy(text.as_ref());
        if (title_span_depth > 0 || in_title_tag || in_h1_tag) && current_text.len() < 1024 {
          current_text.push_str(&chunk);
        }
        if label_item_depth > 0 && current_label_text.len() < 256 {
          current_label_text.push_str(&chunk);
        }
      }
      Ok(Event::GeneralRef(ref r)) => {
        let chunk = resolve_html_general_ref_lossy(r);
        if (title_span_depth > 0 || in_title_tag || in_h1_tag) && current_text.len() < 1024 {
          current_text.push_str(&chunk);
        }
        if label_item_depth > 0 && current_label_text.len() < 256 {
          current_label_text.push_str(&chunk);
        }
      }
      Ok(Event::End(ref end)) => {
        let tag = String::from_utf8_lossy(end.name().as_ref()).to_ascii_lowercase();
        let is_void = is_html_void_element(&tag);

        if title_span_depth > 0 && !is_void {
          title_span_depth -= 1;
          if title_span_depth == 0 {
            let cleaned =
              strip_space_prefix_from_page_title(&collapse_whitespace(&current_text), space_title, space_key);
            if !cleaned.is_empty() {
              title_span_value = Some(cleaned);
            }
            current_text.clear();
          }
        } else if in_title_tag && tag == "title" {
          in_title_tag = false;
          let cleaned = strip_space_prefix_from_page_title(
            strip_confluence_title_suffix(&collapse_whitespace(&current_text)),
            space_title,
            space_key,
          );
          if !cleaned.is_empty() {
            doc_title_fallback = Some(cleaned);
          }
          current_text.clear();
        } else if in_h1_tag && tag == "h1" {
          in_h1_tag = false;
          let cleaned = strip_space_prefix_from_page_title(&collapse_whitespace(&current_text), space_title, space_key);
          if !cleaned.is_empty() {
            h1_fallback = Some(cleaned);
          }
          current_text.clear();
        }

        if label_item_depth > 0 && !is_void {
          label_item_depth -= 1;
          if label_item_depth == 0 {
            let cleaned = collapse_whitespace(&current_label_text);
            if !cleaned.is_empty() && meta.labels.len() < MAX_HTML_LABELS_PER_PAGE {
              meta.labels.push(cleaned);
            }
            current_label_text.clear();
          }
        }
        if label_list_depth > 0 && !is_void {
          label_list_depth -= 1;
        }
        if active_comment_depth > 0 && !is_void {
          active_comment_depth -= 1;
        }
        if comments_section_depth > 0 && !is_void {
          comments_section_depth -= 1;
        }
      }
      Ok(_) => {}
    }
  }

  meta.title = title_span_value.or(h1_fallback).or(doc_title_fallback);
  meta
}

fn read_html_attr_lossy(start: &BytesStart<'_>, wanted: &str, decoder: quick_xml::Decoder) -> Option<String> {
  for attr in start.attributes().flatten() {
    let key = String::from_utf8_lossy(attr.key.as_ref());
    if key.eq_ignore_ascii_case(wanted) {
      let value = attr
        .decoded_and_normalized_value(quick_xml::XmlVersion::Implicit1_0, decoder)
        .map(|v| v.into_owned())
        .unwrap_or_else(|_| String::from_utf8_lossy(&attr.value).into_owned());
      return Some(value);
    }
  }
  None
}

fn has_html_class(class_attr: &str, expected: &str) -> bool {
  class_attr
    .split_ascii_whitespace()
    .any(|token| token.eq_ignore_ascii_case(expected))
}

fn resolve_html_general_ref_lossy(reference: &quick_xml::events::BytesRef<'_>) -> String {
  if let Ok(Some(ch)) = reference.resolve_char_ref() {
    if ch != '\0' {
      return ch.to_string();
    }
    return String::new();
  }
  let name = String::from_utf8_lossy(reference.as_ref());
  if let Some(resolved) = quick_xml::escape::resolve_predefined_entity(&name) {
    return resolved.to_string();
  }
  match name.as_ref() {
    "nbsp" => "\u{00a0}".to_string(),
    "ndash" => "\u{2013}".to_string(),
    "mdash" => "\u{2014}".to_string(),
    _ => format!("&{name};"),
  }
}

fn sanitize_raw_relative_html_href(raw: &str) -> Option<String> {
  let trimmed = raw.trim();
  if trimmed.is_empty()
    || trimmed.starts_with('#')
    || trimmed.starts_with('/')
    || trimmed.contains('\\')
    || trimmed.contains("://")
    || trimmed.to_ascii_lowercase().starts_with("mailto:")
    || trimmed.to_ascii_lowercase().starts_with("javascript:")
  {
    return None;
  }
  let without_frag = trimmed.split('#').next().unwrap_or(trimmed);
  let without_query = without_frag.split('?').next().unwrap_or(without_frag);
  let normalized = normalize_clean_relative_path(without_query)?;
  if normalized.eq_ignore_ascii_case("index.html") || !is_html_path(&normalized) {
    return None;
  }
  Some(normalized)
}

fn resolve_html_href_to_entry(raw_href: &str, html_path_by_lower: &HashMap<String, String>) -> Option<String> {
  if let Some(found) = html_path_by_lower.get(&raw_href.to_ascii_lowercase()) {
    return Some(found.clone());
  }
  let decoded = percent_decode_utf8_fallback(raw_href);
  let clean_decoded = normalize_clean_relative_path(&decoded)?;
  html_path_by_lower.get(&clean_decoded.to_ascii_lowercase()).cloned()
}

fn normalize_clean_relative_path(raw: &str) -> Option<String> {
  if raw.starts_with('/') || raw.contains('\\') || raw.bytes().any(|b| b == 0) {
    return None;
  }
  let mut segments = Vec::new();
  for seg in raw.split('/') {
    if seg.is_empty() || seg == "." {
      continue;
    }
    if seg == ".." {
      return None;
    }
    segments.push(seg);
  }
  if segments.is_empty() {
    None
  } else {
    Some(segments.join("/"))
  }
}

fn strip_confluence_title_suffix(raw: &str) -> &str {
  raw
    .strip_suffix(" - Confluence")
    .or_else(|| raw.strip_suffix(" - Atlassian Confluence"))
    .unwrap_or(raw)
    .trim()
}

fn strip_space_prefix_from_page_title(raw: &str, space_title: &str, space_key: Option<&str>) -> String {
  let trimmed = raw.trim();
  for prefix_base in std::iter::once(space_title).chain(space_key) {
    let p = prefix_base.trim();
    if p.is_empty() {
      continue;
    }
    for sep in [" : ", ": ", " - "] {
      let full_prefix = format!("{p}{sep}");
      if let Some(rest) = trimmed.strip_prefix(&full_prefix) {
        let rest_trimmed = rest.trim();
        if !rest_trimmed.is_empty() {
          return rest_trimmed.to_string();
        }
      }
    }
  }
  trimmed.to_string()
}

fn title_from_confluence_html_filename(path: &str) -> String {
  let leaf = path.rsplit('/').next().unwrap_or(path);
  let lower = leaf.to_ascii_lowercase();
  let stem = if lower.ends_with(".html") {
    &leaf[..leaf.len() - 5]
  } else if lower.ends_with(".htm") {
    &leaf[..leaf.len() - 4]
  } else {
    leaf
  };
  let decoded = percent_decode_utf8_fallback(stem);
  let without_id = match decoded.rsplit_once('_') {
    Some((prefix, digits))
      if !prefix.is_empty() && !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) =>
    {
      prefix
    }
    _ => decoded.as_str(),
  };
  let cleaned = without_id.replace('-', " ");
  normalize_document_title(&cleaned)
}
