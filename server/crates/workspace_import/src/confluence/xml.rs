// SPDX-License-Identifier: AGPL-3.0-or-later
//! Streaming decoder for Confluence XML Space Exports (`entities.xml` +
//! optional `exportDescriptor.properties`).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use super::{
  MAX_XML_NESTING_DEPTH, invalid, is_html_void_element, normalize_document_title, sanitize_parent_hierarchy,
  stream_hash_zip_entry,
};
use crate::archive::ArchiveEntry;
use crate::{
  DecodedAsset, DecodedDocument, DecodedDocumentContent, DecodedOmittedObjectCounts, DecodedWorkspace,
  DecodedWorkspaceTag, WorkspaceImportDiagnostic, WorkspaceImportDiagnosticCode, WorkspaceImportFormat,
  WorkspaceImportLimits,
};

/// Tight cap on IDs, keys, statuses, timestamps, and numeric fields in XML.
const MAX_ID_BYTES: usize = 256;
/// Cap on scalar display properties (`title`, `name`, `fileName`).
const MAX_SCALAR_PROPERTY_BYTES: usize = 16 * 1024;
/// Cap on `exportDescriptor.properties`.
const MAX_EXPORT_DESCRIPTOR_BYTES: u64 = 64 * 1024;
/// Hard count caps keeping streaming metadata memory bounded on adversarial XML.
const MAX_XML_SPACES: usize = 4_096;
const MAX_XML_LABELS: usize = 100_000;
const MAX_TRACKED_INACTIVE_IDS: usize = 500_000;
const MAX_PER_OBJECT_BODY_REFS: usize = 128;
/// Cap total retained UTF-8 document bodies in RAM during XML streaming.
const MAX_RETAINED_XML_BODY_BYTES: u64 = 512 * 1024 * 1024;
/// High-water shrink threshold for the reusable `quick-xml` event buffer.
const EVENT_BUF_SHRINK_THRESHOLD: usize = 256 * 1024;

#[derive(Debug, Default)]
struct XmlSpaceRecord {
  key: Option<String>,
  name: Option<String>,
  home_page_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum XmlContentKind {
  Page,
  BlogPost,
}

#[derive(Debug)]
struct XmlContentRecord {
  id: String,
  kind: XmlContentKind,
  title: String,
  parent_id: Option<String>,
  position: Option<i64>,
  created_at_ms: Option<i64>,
  posting_day: Option<String>,
  body_content_ids: Vec<String>,
  attachment_ids: Vec<String>,
}

#[derive(Debug)]
struct XmlBodyRecord {
  id: String,
  body_type: Option<i32>,
  body: String,
}

#[derive(Debug)]
struct XmlLabelRecord {
  name: String,
  namespace: String,
}

#[derive(Debug)]
struct XmlAttachmentRecord {
  id: String,
  container_id: Option<String>,
  filename: String,
  version: Option<u32>,
}

#[derive(Debug, Default)]
struct ActiveXmlObject {
  class_name: String,
  id: Option<String>,
  name: Option<String>,
  key: Option<String>,
  title: Option<String>,
  file_name: Option<String>,
  namespace: Option<String>,
  content_status: Option<String>,
  has_original_version: bool,
  position: Option<i64>,
  creation_date: Option<String>,
  posting_day: Option<String>,
  parent_id: Option<String>,
  home_page_id: Option<String>,
  body: Option<String>,
  body_type: Option<i32>,
  content_id: Option<String>,
  content_class: Option<String>,
  container_content_id: Option<String>,
  label_id: Option<String>,
  version: Option<u32>,
  body_content_ids: Vec<String>,
  attachment_ids: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum XmlPropTarget {
  ObjectId,
  Name,
  Key,
  Title,
  FileName,
  Namespace,
  ContentStatus,
  OriginalVersionId,
  Position,
  CreationDate,
  PostingDay,
  ParentId,
  HomePageId,
  Body,
  BodyType,
  ContentId,
  ContainerContentId,
  LabelId,
  Version,
  BodyContentCollectionId,
  AttachmentCollectionId,
  Ignored,
}

/// Reader wrapper that strictly enforces exact declared entry size and rejects
/// raw NUL (`0x00`) bytes while streaming `entities.xml`.
struct BoundedCountingReader<R> {
  inner: R,
  max_bytes: u64,
  bytes_read: u64,
  overflowed: bool,
  saw_nul: bool,
}

impl<R: Read> BoundedCountingReader<R> {
  fn new(inner: R, max_bytes: u64) -> Self {
    Self {
      inner,
      max_bytes,
      bytes_read: 0,
      overflowed: false,
      saw_nul: false,
    }
  }
}

impl<R: Read> Read for BoundedCountingReader<R> {
  fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
    if self.overflowed {
      return Err(std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        "archive entry exceeded declared byte size",
      ));
    }
    let remaining_plus_one = self.max_bytes.saturating_sub(self.bytes_read).saturating_add(1);
    let max_chunk = usize::try_from(remaining_plus_one).unwrap_or(buf.len()).min(buf.len());
    let read = self.inner.read(&mut buf[..max_chunk])?;
    self.bytes_read = self.bytes_read.saturating_add(read as u64);
    if self.bytes_read > self.max_bytes {
      self.overflowed = true;
      return Err(std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        "archive entry exceeded declared byte size",
      ));
    }
    if buf[..read].contains(&0) {
      self.saw_nul = true;
      return Err(std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        "XML stream contains NUL byte",
      ));
    }
    Ok(read)
  }
}

/// `BufRead` adapter capping bytes consumed by any single `quick-xml` event so
/// an adversarial 1 GiB comment, DOCTYPE, attribute, or CDATA token fails
/// closed before allocating unbounded RAM in `buf`.
struct EventBoundedBufReader<R> {
  inner: BufReader<R>,
  max_event_bytes: u64,
  event_bytes: u64,
}

impl<R: Read> EventBoundedBufReader<R> {
  fn new(inner: R, max_event_bytes: u64) -> Self {
    Self {
      inner: BufReader::with_capacity(64 * 1024, inner),
      max_event_bytes,
      event_bytes: 0,
    }
  }

  fn reset_event_budget(&mut self) {
    self.event_bytes = 0;
  }

  fn into_inner(self) -> R {
    self.inner.into_inner()
  }
}

impl<R: Read> Read for EventBoundedBufReader<R> {
  fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
    let read = self.inner.read(buf)?;
    self.event_bytes = self.event_bytes.saturating_add(read as u64);
    if self.event_bytes > self.max_event_bytes {
      return Err(std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        "XML event exceeded maximum allowed token byte size",
      ));
    }
    Ok(read)
  }
}

impl<R: Read> BufRead for EventBoundedBufReader<R> {
  fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
    if self.event_bytes > self.max_event_bytes {
      return Err(std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        "XML event exceeded maximum allowed token byte size",
      ));
    }
    self.inner.fill_buf()
  }

  fn consume(&mut self, amt: usize) {
    self.event_bytes = self.event_bytes.saturating_add(amt as u64);
    self.inner.consume(amt);
  }
}

struct XmlParseState {
  limits: WorkspaceImportLimits,
  max_retained_body_bytes: u64,
  max_body_entries: usize,
  max_labellings: usize,
  max_attachment_records: usize,
  spaces: Vec<XmlSpaceRecord>,
  active_contents: Vec<XmlContentRecord>,
  active_content_ids: HashSet<String>,
  inactive_content_ids: HashSet<String>,
  bodies_by_id: HashMap<String, XmlBodyRecord>,
  bodies_by_content: HashMap<String, Vec<String>>,
  total_retained_body_bytes: u64,
  labels: HashMap<String, XmlLabelRecord>,
  labellings: Vec<(String, String)>,
  active_attachments: Vec<XmlAttachmentRecord>,
}

impl XmlParseState {
  fn new(limits: WorkspaceImportLimits, effective_max_expanded: u64) -> Self {
    Self {
      limits,
      max_retained_body_bytes: effective_max_expanded.min(MAX_RETAINED_XML_BODY_BYTES),
      max_body_entries: limits.max_documents.saturating_mul(4).max(1_024),
      max_labellings: limits.max_documents.saturating_mul(64).max(100_000),
      max_attachment_records: limits.max_assets.saturating_mul(2).max(1_024),
      spaces: Vec::new(),
      active_contents: Vec::new(),
      active_content_ids: HashSet::new(),
      inactive_content_ids: HashSet::new(),
      bodies_by_id: HashMap::new(),
      bodies_by_content: HashMap::new(),
      total_retained_body_bytes: 0,
      labels: HashMap::new(),
      labellings: Vec::new(),
      active_attachments: Vec::new(),
    }
  }

  fn finalize_object(
    &mut self,
    obj: ActiveXmlObject,
    omitted_counts: &mut DecodedOmittedObjectCounts,
  ) -> Result<(), WorkspaceImportDiagnostic> {
    match obj.class_name.as_str() {
      "Space" => {
        if self.spaces.len() >= MAX_XML_SPACES {
          return Err(WorkspaceImportDiagnostic::blocking(
            WorkspaceImportDiagnosticCode::MixWorkspaceImportArchiveLimit,
            "Confluence XML archive exceeds maximum space record count",
          ));
        }
        self.spaces.push(XmlSpaceRecord {
          key: obj.key.map(|v| v.trim().to_string()).filter(|v| !v.is_empty()),
          name: obj.name.map(|v| v.trim().to_string()).filter(|v| !v.is_empty()),
          home_page_id: obj.home_page_id.map(|v| v.trim().to_string()).filter(|v| !v.is_empty()),
        });
      }
      "Page" | "BlogPost" => {
        let Some(id) = obj.id.map(|v| v.trim().to_string()).filter(|v| !v.is_empty()) else {
          return Ok(());
        };
        let is_current = obj
          .content_status
          .as_deref()
          .map(str::trim)
          .is_some_and(|status| status.eq_ignore_ascii_case("current"));
        if !is_current || obj.has_original_version {
          omitted_counts.activity_and_history = omitted_counts.activity_and_history.saturating_add(1);
          if self.inactive_content_ids.len() < MAX_TRACKED_INACTIVE_IDS {
            self.inactive_content_ids.insert(id.clone());
          }
          if let Some(body_ids) = self.bodies_by_content.remove(&id) {
            for body_id in body_ids {
              if let Some(removed) = self.bodies_by_id.remove(&body_id) {
                self.total_retained_body_bytes =
                  self.total_retained_body_bytes.saturating_sub(removed.body.len() as u64);
              }
            }
          }
          return Ok(());
        }
        if self.active_contents.len() >= self.limits.max_documents {
          return Err(WorkspaceImportDiagnostic::blocking(
            WorkspaceImportDiagnosticCode::MixWorkspaceImportUploadLimit,
            "Confluence space archive exceeds the configured document limit",
          ));
        }
        if !self.active_content_ids.insert(id.clone()) {
          return Err(WorkspaceImportDiagnostic::blocking(
            WorkspaceImportDiagnosticCode::MixWorkspaceImportDocumentInvalid,
            "Confluence XML archive contains duplicate active document identities",
          ));
        }
        let kind = if obj.class_name == "BlogPost" {
          XmlContentKind::BlogPost
        } else {
          XmlContentKind::Page
        };
        self.active_contents.push(XmlContentRecord {
          id,
          kind,
          title: obj.title.unwrap_or_default(),
          parent_id: obj.parent_id.map(|v| v.trim().to_string()).filter(|v| !v.is_empty()),
          position: obj.position,
          created_at_ms: obj.creation_date.as_deref().and_then(parse_confluence_timestamp_ms),
          posting_day: obj.posting_day.map(|v| v.trim().to_string()).filter(|v| !v.is_empty()),
          body_content_ids: obj.body_content_ids,
          attachment_ids: obj.attachment_ids,
        });
      }
      "BodyContent" => {
        let Some(body_id) = obj.id.map(|v| v.trim().to_string()).filter(|v| !v.is_empty()) else {
          return Ok(());
        };
        let content_class = obj.content_class.as_deref().unwrap_or("");
        if !content_class.is_empty() && !matches!(content_class, "Page" | "BlogPost") {
          return Ok(());
        }
        let content_id = obj.content_id.map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        if let Some(cid) = content_id.as_deref()
          && self.inactive_content_ids.contains(cid)
        {
          return Ok(());
        }
        let replacing_len = self
          .bodies_by_id
          .get(&body_id)
          .map(|existing| existing.body.len() as u64);
        if replacing_len.is_none() && self.bodies_by_id.len() >= self.max_body_entries {
          return Err(WorkspaceImportDiagnostic::blocking(
            WorkspaceImportDiagnosticCode::MixWorkspaceImportArchiveLimit,
            "Confluence XML archive exceeds maximum BodyContent record count",
          ));
        }
        let body = obj.body.unwrap_or_default();
        let new_total = self
          .total_retained_body_bytes
          .saturating_sub(replacing_len.unwrap_or(0))
          .saturating_add(body.len() as u64);
        if new_total > self.max_retained_body_bytes {
          return Err(WorkspaceImportDiagnostic::blocking(
            WorkspaceImportDiagnosticCode::MixWorkspaceImportArchiveLimit,
            "Confluence XML document bodies exceed the configured expanded byte limit",
          ));
        }
        if let Some(cid) = content_id {
          if !self.bodies_by_content.contains_key(&cid) && self.bodies_by_content.len() >= self.max_body_entries {
            return Err(WorkspaceImportDiagnostic::blocking(
              WorkspaceImportDiagnosticCode::MixWorkspaceImportArchiveLimit,
              "Confluence XML archive exceeds maximum BodyContent owner count",
            ));
          }
          let entry = self.bodies_by_content.entry(cid).or_default();
          if !entry.contains(&body_id) && entry.len() < MAX_PER_OBJECT_BODY_REFS {
            entry.push(body_id.clone());
          }
        }
        self.total_retained_body_bytes = new_total;
        self.bodies_by_id.insert(
          body_id.clone(),
          XmlBodyRecord {
            id: body_id,
            body_type: obj.body_type,
            body,
          },
        );
      }
      "Comment" => {
        if obj.has_original_version {
          omitted_counts.activity_and_history = omitted_counts.activity_and_history.saturating_add(1);
        } else {
          omitted_counts.comments = omitted_counts.comments.saturating_add(1);
        }
      }
      "Draft" => {
        omitted_counts.activity_and_history = omitted_counts.activity_and_history.saturating_add(1);
      }
      "Label" => {
        if let (Some(id), Some(name)) = (
          obj.id.map(|v| v.trim().to_string()).filter(|v| !v.is_empty()),
          obj.name.map(|v| v.trim().to_string()).filter(|v| !v.is_empty()),
        ) {
          if !self.labels.contains_key(&id) && self.labels.len() >= MAX_XML_LABELS {
            return Err(WorkspaceImportDiagnostic::blocking(
              WorkspaceImportDiagnosticCode::MixWorkspaceImportArchiveLimit,
              "Confluence XML archive exceeds maximum Label record count",
            ));
          }
          let namespace = obj.namespace.unwrap_or_else(|| "global".to_string());
          self.labels.insert(id, XmlLabelRecord { name, namespace });
        }
      }
      "Labelling" => {
        if let (Some(label_id), Some(content_id)) = (
          obj.label_id.map(|v| v.trim().to_string()).filter(|v| !v.is_empty()),
          obj.content_id.map(|v| v.trim().to_string()).filter(|v| !v.is_empty()),
        ) {
          if self.labellings.len() >= self.max_labellings {
            return Err(WorkspaceImportDiagnostic::blocking(
              WorkspaceImportDiagnosticCode::MixWorkspaceImportArchiveLimit,
              "Confluence XML archive exceeds maximum Labelling record count",
            ));
          }
          self.labellings.push((label_id, content_id));
        }
      }
      "Attachment" => {
        let Some(id) = obj.id.map(|v| v.trim().to_string()).filter(|v| !v.is_empty()) else {
          return Ok(());
        };
        let status_ok = obj
          .content_status
          .as_deref()
          .map(str::trim)
          .is_none_or(|status| status.is_empty() || status.eq_ignore_ascii_case("current"));
        if !status_ok || obj.has_original_version {
          omitted_counts.activity_and_history = omitted_counts.activity_and_history.saturating_add(1);
          return Ok(());
        }
        if self.active_attachments.len() >= self.max_attachment_records {
          return Err(WorkspaceImportDiagnostic::blocking(
            WorkspaceImportDiagnosticCode::MixWorkspaceImportUploadLimit,
            "Confluence XML archive exceeds maximum Attachment record count",
          ));
        }
        let filename = obj
          .file_name
          .as_deref()
          .map(str::trim)
          .filter(|s| !s.is_empty())
          .or_else(|| obj.title.as_deref().map(str::trim).filter(|s| !s.is_empty()))
          .unwrap_or_default()
          .to_string();
        let container_id = obj
          .container_content_id
          .as_deref()
          .map(str::trim)
          .filter(|s| !s.is_empty())
          .or_else(|| obj.content_id.as_deref().map(str::trim).filter(|s| !s.is_empty()))
          .map(ToOwned::to_owned);
        self.active_attachments.push(XmlAttachmentRecord {
          id,
          container_id,
          filename,
          version: obj.version,
        });
      }
      "SpacePermission" | "ContentPermission" => {
        omitted_counts.sharing_and_publications = omitted_counts.sharing_and_publications.saturating_add(1);
      }
      "ConfluenceUserImpl" | "UserMapping" => {
        omitted_counts.memberships = omitted_counts.memberships.saturating_add(1);
      }
      _ => {}
    }
    Ok(())
  }
}

pub(super) fn decode_confluence_xml_zip(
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

  let entities_entry = entries
    .iter()
    .find(|entry| !entry.directory && entry.name.eq_ignore_ascii_case("entities.xml"))
    .cloned()
    .ok_or_else(|| invalid("Confluence XML archive is missing entities.xml"))?;

  let descriptor_space_key = if let Some(desc_entry) = entries
    .iter()
    .find(|entry| !entry.directory && entry.name.eq_ignore_ascii_case("exportDescriptor.properties"))
  {
    read_export_descriptor_space_key(&mut archive, desc_entry, effective_limits.max_entry_bytes)?
  } else {
    None
  };

  let mut omitted_counts = DecodedOmittedObjectCounts {
    excluded_entries,
    ..DecodedOmittedObjectCounts::default()
  };

  let mut state = parse_entities_xml_streaming(
    &mut archive,
    &entities_entry,
    limits,
    effective_limits,
    &mut omitted_counts,
  )?;

  let selected_space = select_xml_space(&state.spaces, descriptor_space_key.as_deref());
  let space_key = selected_space
    .and_then(|space| space.key.clone())
    .or(descriptor_space_key);
  let workspace_title = selected_space
    .and_then(|space| space.name.clone())
    .filter(|name| !name.trim().is_empty())
    .or_else(|| {
      space_key
        .as_deref()
        .filter(|k| !k.trim().is_empty())
        .map(|k| format!("Confluence Space {k}"))
    })
    .unwrap_or_else(|| "Confluence Space".to_string());

  if state.active_contents.is_empty() {
    return Err(WorkspaceImportDiagnostic::blocking(
      WorkspaceImportDiagnosticCode::MixWorkspaceImportFormatUnsupported,
      "Confluence XML archive contains no active current Page or BlogPost entities",
    ));
  }

  // Only emit global workspace tags attached to active imported Pages/BlogPosts,
  // and canonicalize tag casing uniformly across `workspace_tags` and `doc.tags`.
  let mut workspace_tags_by_lower: BTreeMap<String, DecodedWorkspaceTag> = BTreeMap::new();
  let mut labels_by_content: HashMap<String, BTreeSet<String>> = HashMap::new();
  for (label_id, content_id) in &state.labellings {
    if !state.active_content_ids.contains(content_id) {
      continue;
    }
    let Some(label) = state.labels.get(label_id) else {
      continue;
    };
    if !is_global_confluence_label_namespace(&label.namespace) {
      continue;
    }
    let clean_name = label.name.trim();
    if clean_name.is_empty() {
      continue;
    }
    let lower = clean_name.to_ascii_lowercase();
    let canonical_name = workspace_tags_by_lower
      .entry(lower)
      .or_insert_with(|| DecodedWorkspaceTag {
        id: format!("confluence-label:{label_id}"),
        name: clean_name.to_string(),
        color_role: String::new(),
        description: None,
        archived: false,
        archived_at: None,
      })
      .name
      .clone();
    labels_by_content
      .entry(content_id.clone())
      .or_default()
      .insert(canonical_name);
  }

  let mut diagnostics = Vec::new();
  let mut legacy_wiki_body_count = 0_usize;
  let mut unsupported_body_type_count = 0_usize;
  let mut documents = Vec::with_capacity(state.active_contents.len());

  for content in &state.active_contents {
    let selected_body = select_body_for_content(content, &state.bodies_by_id, &state.bodies_by_content);
    let xhtml_bytes = match selected_body {
      None => Vec::new(),
      Some(body) => match body.body_type {
        None | Some(2) => {
          validate_confluence_xhtml_body_safety(body.body.as_bytes())?;
          body.body.as_bytes().to_vec()
        }
        Some(0) => {
          legacy_wiki_body_count = legacy_wiki_body_count.saturating_add(1);
          wrap_plain_text_as_escaped_xhtml(&body.body).into_bytes()
        }
        Some(_) => {
          unsupported_body_type_count = unsupported_body_type_count.saturating_add(1);
          wrap_plain_text_as_escaped_xhtml(&body.body).into_bytes()
        }
      },
    };

    let order = match content.kind {
      XmlContentKind::Page => {
        let pos = content.position.unwrap_or(i64::MAX).max(0);
        format!("p:{pos:019}:{}:{}", content.title.to_ascii_lowercase(), content.id)
      }
      XmlContentKind::BlogPost => {
        let day = content.posting_day.as_deref().unwrap_or("00000000");
        format!("b:{day}:{}:{}", content.title.to_ascii_lowercase(), content.id)
      }
    };

    let tags: Vec<String> = labels_by_content
      .remove(&content.id)
      .map(|set| set.into_iter().collect())
      .unwrap_or_default();

    documents.push(DecodedDocument {
      source_id: content.id.clone(),
      title: normalize_document_title(&content.title),
      mode: "page".to_string(),
      parent_source_id: content.parent_id.clone(),
      order,
      created_at_ms: content.created_at_ms,
      is_trashed: false,
      tags,
      content: DecodedDocumentContent::ConfluenceXhtmlUtf8(xhtml_bytes),
    });
  }

  if legacy_wiki_body_count > 0 {
    diagnostics.push(WorkspaceImportDiagnostic::informational(
      WorkspaceImportDiagnosticCode::MixWorkspaceImportVaultContentNormalized,
      format!(
        "{legacy_wiki_body_count} Confluence document(s) used legacy Wiki markup (bodyType=0) and were preserved as plain text fallback"
      ),
    ));
  }
  if unsupported_body_type_count > 0 {
    diagnostics.push(WorkspaceImportDiagnostic::informational(
      WorkspaceImportDiagnosticCode::MixWorkspaceImportVaultContentNormalized,
      format!(
        "{unsupported_body_type_count} Confluence document(s) used an unsupported bodyType and were preserved as plain text fallback"
      ),
    ));
  }

  documents.sort_by(|left, right| {
    left
      .order
      .cmp(&right.order)
      .then_with(|| left.source_id.cmp(&right.source_id))
  });
  sanitize_parent_hierarchy(&mut documents, &mut diagnostics);

  let homepage_source_id = selected_space
    .and_then(|space| space.home_page_id.as_ref())
    .filter(|home_id| state.active_content_ids.contains(home_id.as_str()))
    .cloned();

  let mut owner_by_attachment_id: HashMap<String, String> = HashMap::new();
  for content in &state.active_contents {
    for att_id in &content.attachment_ids {
      owner_by_attachment_id
        .entry(att_id.clone())
        .or_insert_with(|| content.id.clone());
    }
  }

  let mut entry_by_lower_path: HashMap<String, &ArchiveEntry> = HashMap::new();
  let mut server_dc_versions: HashMap<(String, String), Vec<(u32, &ArchiveEntry)>> = HashMap::new();
  let mut attachment_archive_entries = 0_usize;

  for entry in &entries {
    if entry.directory {
      continue;
    }
    if entry.name.eq_ignore_ascii_case("entities.xml") || entry.name.eq_ignore_ascii_case("exportDescriptor.properties")
    {
      continue;
    }
    let lower = entry.name.to_ascii_lowercase();
    if lower.starts_with("attachments/") {
      attachment_archive_entries = attachment_archive_entries.saturating_add(1);
      entry_by_lower_path.insert(lower, entry);
      let parts: Vec<&str> = entry.name.split('/').collect();
      if parts.len() == 4
        && parts[0].eq_ignore_ascii_case("attachments")
        && let Ok(ver) = parts[3].parse::<u32>()
      {
        server_dc_versions
          .entry((parts[1].to_ascii_lowercase(), parts[2].to_ascii_lowercase()))
          .or_default()
          .push((ver, entry));
      }
    } else {
      excluded_entries = excluded_entries.saturating_add(1);
    }
  }
  omitted_counts.excluded_entries = excluded_entries;

  // Sort attachments deterministically (highest version, then highest numeric ID)
  // so logical filename aliases have one unambiguous canonical owner.
  state.active_attachments.sort_by(|left, right| {
    right
      .version
      .unwrap_or(0)
      .cmp(&left.version.unwrap_or(0))
      .then_with(|| {
        let l_num = left.id.parse::<u64>().unwrap_or(0);
        let r_num = right.id.parse::<u64>().unwrap_or(0);
        r_num.cmp(&l_num).then_with(|| right.id.cmp(&left.id))
      })
  });

  let mut matched_archive_paths: HashSet<String> = HashSet::new();
  let mut claimed_aliases_lower: HashSet<String> = HashSet::new();
  let mut assets_by_source_key: BTreeMap<String, DecodedAsset> = BTreeMap::new();
  let mut total_asset_bytes = 0_u64;

  for att in &state.active_attachments {
    let container_id = att
      .container_id
      .as_deref()
      .or_else(|| owner_by_attachment_id.get(&att.id).map(String::as_str));
    let Some(container_id) = container_id else {
      omitted_counts.activity_and_history = omitted_counts.activity_and_history.saturating_add(1);
      continue;
    };
    if !state.active_content_ids.contains(container_id) {
      omitted_counts.activity_and_history = omitted_counts.activity_and_history.saturating_add(1);
      continue;
    }

    let Some(archive_entry) =
      resolve_confluence_xml_attachment_entry(container_id, att, &entry_by_lower_path, &server_dc_versions)
    else {
      continue;
    };

    claimed_aliases_lower.insert(archive_entry.name.to_ascii_lowercase());
    let logical_alias = sanitize_attachment_filename(&att.filename)
      .map(|clean_name| format!("attachments/{container_id}/{clean_name}"))
      .filter(|alias| alias != &archive_entry.name)
      .filter(|alias| !entry_by_lower_path.contains_key(&alias.to_ascii_lowercase()))
      .filter(|alias| claimed_aliases_lower.insert(alias.to_ascii_lowercase()));

    if let Some(existing) = assets_by_source_key.get_mut(&archive_entry.name) {
      if let Some(alias) = logical_alias {
        existing.alias_keys.push(alias);
      }
      continue;
    }

    if assets_by_source_key.len() >= limits.max_assets {
      return Err(WorkspaceImportDiagnostic::blocking(
        WorkspaceImportDiagnosticCode::MixWorkspaceImportUploadLimit,
        "Confluence space archive exceeds the configured asset count limit",
      ));
    }
    let (actual_size, content_hash) = stream_hash_zip_entry(
      &mut archive,
      archive_entry,
      effective_limits.max_entry_bytes,
      limits.max_asset_bytes,
      &mut total_asset_bytes,
    )?;

    matched_archive_paths.insert(archive_entry.name.clone());
    assets_by_source_key.insert(
      archive_entry.name.clone(),
      DecodedAsset {
        source_key: archive_entry.name.clone(),
        size_bytes: actual_size,
        content_hash,
        alias_keys: logical_alias.into_iter().collect(),
      },
    );
  }

  let unreferenced_attachment_files = attachment_archive_entries.saturating_sub(matched_archive_paths.len());
  if unreferenced_attachment_files > 0 {
    omitted_counts.activity_and_history = omitted_counts
      .activity_and_history
      .saturating_add(unreferenced_attachment_files);
  }

  let assets: Vec<DecodedAsset> = assets_by_source_key
    .into_values()
    .map(|mut asset| {
      asset.alias_keys.sort();
      asset
    })
    .collect();

  Ok(DecodedWorkspace {
    format: WorkspaceImportFormat::ConfluenceZip,
    title: workspace_title,
    workspace_tags: workspace_tags_by_lower.into_values().collect(),
    documents,
    assets,
    directories: Vec::new(),
    unwrapped_root_dir,
    homepage_source_id,
    space_key,
    omitted_counts,
    diagnostics,
  })
}

fn parse_entities_xml_streaming(
  archive: &mut zip::ZipArchive<File>,
  entities_entry: &ArchiveEntry,
  limits: WorkspaceImportLimits,
  effective_limits: crate::ArchiveLimits,
  omitted_counts: &mut DecodedOmittedObjectCounts,
) -> Result<XmlParseState, WorkspaceImportDiagnostic> {
  if entities_entry.size_bytes > effective_limits.max_entry_bytes {
    return Err(WorkspaceImportDiagnostic::blocking(
      WorkspaceImportDiagnosticCode::MixWorkspaceImportArchiveLimit,
      "Confluence entities.xml exceeds the configured entry byte limit",
    ));
  }

  let max_doc = limits.max_document_bytes.min(effective_limits.max_entry_bytes);
  let max_event_bytes = max_doc.saturating_add(64 * 1024);
  let source = archive
    .by_name(&entities_entry.archive_name)
    .map_err(|_| invalid("Confluence entities.xml cannot be opened"))?;
  let counting = BoundedCountingReader::new(source, entities_entry.size_bytes);
  let bounded = EventBoundedBufReader::new(counting, max_event_bytes);
  let mut reader = Reader::from_reader(bounded);
  reader.config_mut().check_end_names = true;
  reader.config_mut().expand_empty_elements = false;

  let mut state = XmlParseState::new(limits, effective_limits.max_expanded_bytes);
  let max_obj_attachment_refs = limits.max_assets.min(100_000);

  let mut buf = Vec::with_capacity(8 * 1024);
  let mut depth = 0_usize;
  let mut current_obj: Option<ActiveXmlObject> = None;
  let mut prop_target = XmlPropTarget::Ignored;
  let mut prop_depth = 0_usize;
  let mut current_collection: Option<String> = None;
  let mut prop_text = String::new();
  let mut prop_cap = MAX_ID_BYTES;
  let mut capture_text = false;

  loop {
    buf.clear();
    if buf.capacity() > EVENT_BUF_SHRINK_THRESHOLD {
      buf.shrink_to(64 * 1024);
    }
    reader.get_mut().reset_event_budget();
    match reader.read_event_into(&mut buf) {
      Ok(Event::Eof) => break,
      Ok(Event::DocType(_)) => {
        return Err(invalid("Confluence XML archive must not contain DOCTYPE declarations"));
      }
      Ok(Event::Start(ref start)) => {
        depth = depth.saturating_add(1);
        if depth > MAX_XML_NESTING_DEPTH {
          return Err(invalid("Confluence XML exceeds maximum element nesting depth"));
        }
        let decoder = reader.decoder();
        validate_xml_attributes(start, decoder)?;
        let qname = start.name();
        let tag = local_tag_name(qname.as_ref())?;
        if depth == 2 && tag == "object" {
          let class_name = read_xml_attr(start, "class", decoder)?.unwrap_or_default();
          current_obj = Some(ActiveXmlObject {
            class_name,
            ..ActiveXmlObject::default()
          });
          prop_target = XmlPropTarget::Ignored;
          current_collection = None;
          capture_text = false;
        } else if let Some(obj) = current_obj.as_mut() {
          if depth == 3 && tag == "id" {
            prop_target = XmlPropTarget::ObjectId;
            prop_depth = 3;
            prop_text.clear();
            prop_cap = MAX_ID_BYTES;
            capture_text = true;
          } else if depth == 3 && tag == "property" {
            let prop_name = read_xml_attr(start, "name", decoder)?.unwrap_or_default();
            let prop_class = read_xml_attr(start, "class", decoder)?;
            prop_depth = 3;
            prop_text.clear();
            prop_cap = MAX_ID_BYTES;
            capture_text = false;
            prop_target = match (obj.class_name.as_str(), prop_name.as_str()) {
              ("Space" | "Label", "name") => {
                capture_text = true;
                prop_cap = MAX_SCALAR_PROPERTY_BYTES;
                XmlPropTarget::Name
              }
              ("Space", "key") => {
                capture_text = true;
                XmlPropTarget::Key
              }
              ("Space", "homePage") => XmlPropTarget::HomePageId,
              ("Page" | "BlogPost" | "Attachment", "title") => {
                capture_text = true;
                prop_cap = MAX_SCALAR_PROPERTY_BYTES;
                XmlPropTarget::Title
              }
              ("Page" | "BlogPost" | "Comment" | "Attachment", "contentStatus") => {
                capture_text = true;
                XmlPropTarget::ContentStatus
              }
              ("Page" | "BlogPost" | "Comment" | "Attachment", "originalVersion") => XmlPropTarget::OriginalVersionId,
              ("Page", "position") => {
                capture_text = true;
                XmlPropTarget::Position
              }
              ("Page" | "BlogPost", "creationDate") => {
                capture_text = true;
                XmlPropTarget::CreationDate
              }
              ("BlogPost", "postingDay") => {
                capture_text = true;
                XmlPropTarget::PostingDay
              }
              ("Page", "parent") => XmlPropTarget::ParentId,
              ("BodyContent", "body") => {
                capture_text = true;
                prop_cap = usize::try_from(max_doc).unwrap_or(usize::MAX);
                XmlPropTarget::Body
              }
              ("BodyContent", "bodyType") => {
                capture_text = true;
                XmlPropTarget::BodyType
              }
              ("BodyContent", "content") => {
                obj.content_class = prop_class;
                XmlPropTarget::ContentId
              }
              ("Label", "namespace") => {
                capture_text = true;
                XmlPropTarget::Namespace
              }
              ("Labelling", "label") => XmlPropTarget::LabelId,
              ("Labelling", "content") => XmlPropTarget::ContentId,
              ("Attachment", "fileName") => {
                capture_text = true;
                prop_cap = MAX_SCALAR_PROPERTY_BYTES;
                XmlPropTarget::FileName
              }
              ("Attachment", "version") => {
                capture_text = true;
                XmlPropTarget::Version
              }
              ("Attachment", "containerContent") => XmlPropTarget::ContainerContentId,
              ("Attachment", "content") => XmlPropTarget::ContentId,
              _ => XmlPropTarget::Ignored,
            };
          } else if depth == 3 && tag == "collection" {
            let coll_name = read_xml_attr(start, "name", decoder)?.unwrap_or_default();
            if matches!(obj.class_name.as_str(), "Page" | "BlogPost")
              && matches!(coll_name.as_str(), "bodyContents" | "attachments")
            {
              current_collection = Some(coll_name);
            } else {
              current_collection = None;
            }
          } else if depth == 4
            && tag == "id"
            && prop_depth == 3
            && matches!(
              prop_target,
              XmlPropTarget::HomePageId
                | XmlPropTarget::OriginalVersionId
                | XmlPropTarget::ParentId
                | XmlPropTarget::ContentId
                | XmlPropTarget::ContainerContentId
                | XmlPropTarget::LabelId
            )
          {
            prop_text.clear();
            prop_cap = MAX_ID_BYTES;
            capture_text = true;
          } else if depth == 5 && tag == "id" && current_collection.is_some() {
            prop_target = match current_collection.as_deref() {
              Some("bodyContents") => XmlPropTarget::BodyContentCollectionId,
              Some("attachments") => XmlPropTarget::AttachmentCollectionId,
              _ => XmlPropTarget::Ignored,
            };
            prop_text.clear();
            prop_cap = MAX_ID_BYTES;
            capture_text = true;
          }
        }
      }
      Ok(Event::Empty(ref empty)) => {
        if depth.saturating_add(1) > MAX_XML_NESTING_DEPTH {
          return Err(invalid("Confluence XML exceeds maximum element nesting depth"));
        }
        let decoder = reader.decoder();
        validate_xml_attributes(empty, decoder)?;
        let qname = empty.name();
        let tag = local_tag_name(qname.as_ref())?;
        if depth == 1 && tag == "object" {
          let class_name = read_xml_attr(empty, "class", decoder)?.unwrap_or_default();
          record_empty_omitted_object(&class_name, omitted_counts);
        }
      }
      Ok(Event::Text(ref text)) => {
        if capture_text {
          let chunk = std::str::from_utf8(text.as_ref()).map_err(|_| {
            WorkspaceImportDiagnostic::blocking(
              WorkspaceImportDiagnosticCode::MixWorkspaceImportDocumentInvalid,
              "Confluence entities.xml contains invalid UTF-8 text",
            )
          })?;
          append_xml_property_chunk(&mut prop_text, chunk, prop_cap, prop_target == XmlPropTarget::Body)?;
        }
      }
      Ok(Event::CData(ref cdata)) => {
        if capture_text {
          let chunk = std::str::from_utf8(cdata.as_ref()).map_err(|_| {
            WorkspaceImportDiagnostic::blocking(
              WorkspaceImportDiagnosticCode::MixWorkspaceImportDocumentInvalid,
              "Confluence entities.xml contains invalid UTF-8 CDATA",
            )
          })?;
          append_xml_property_chunk(&mut prop_text, chunk, prop_cap, prop_target == XmlPropTarget::Body)?;
        }
      }
      Ok(Event::GeneralRef(ref reference)) => {
        let resolved = resolve_strict_xml_general_ref(reference)?;
        if capture_text {
          append_xml_property_chunk(&mut prop_text, &resolved, prop_cap, prop_target == XmlPropTarget::Body)?;
        }
      }
      Ok(Event::End(ref end)) => {
        let qname = end.name();
        let tag = local_tag_name(qname.as_ref())?;
        if let Some(obj) = current_obj.as_mut() {
          if capture_text
            && ((depth == 3 && matches!(tag, "id" | "property"))
              || (depth == 4 && tag == "id")
              || (depth == 5 && tag == "id"))
          {
            apply_xml_property_value(obj, prop_target, &prop_text, max_obj_attachment_refs);
            prop_text.clear();
            if prop_text.capacity() > EVENT_BUF_SHRINK_THRESHOLD {
              prop_text.shrink_to(64 * 1024);
            }
            capture_text = false;
            if depth >= 4 {
              prop_target = XmlPropTarget::Ignored;
            }
          }
          if depth == 3 && tag == "property" {
            prop_target = XmlPropTarget::Ignored;
            prop_depth = 0;
          } else if depth == 3 && tag == "collection" {
            current_collection = None;
          } else if depth == 2 && tag == "object" {
            let finished = current_obj.take().expect("active XML object");
            state.finalize_object(finished, omitted_counts)?;
          }
        }
        depth = depth.saturating_sub(1);
      }
      Ok(Event::Decl(_)) | Ok(Event::Comment(_)) | Ok(Event::PI(_)) => {}
      Err(_) => {
        if reader.get_ref().inner.get_ref().saw_nul {
          return Err(invalid("Confluence entities.xml contains NUL bytes"));
        }
        return Err(invalid(
          "Confluence entities.xml is malformed or exceeded declared entry bounds",
        ));
      }
    }
  }

  if depth != 0 {
    return Err(invalid("Confluence entities.xml contains unclosed XML elements"));
  }

  let counting = reader.into_inner().into_inner();
  if counting.overflowed || counting.bytes_read != entities_entry.size_bytes {
    return Err(invalid(
      "Confluence entities.xml size does not match declared archive metadata",
    ));
  }

  state
    .bodies_by_content
    .retain(|content_id, _| state.active_content_ids.contains(content_id));
  let referenced_body_ids: HashSet<String> = state
    .active_contents
    .iter()
    .flat_map(|c| c.body_content_ids.iter().cloned())
    .chain(state.bodies_by_content.values().flat_map(|ids| ids.iter().cloned()))
    .collect();
  state
    .bodies_by_id
    .retain(|body_id, _| referenced_body_ids.contains(body_id));

  Ok(state)
}

/// Defense-in-depth scan on inner CDATA XHTML storage payloads: rejects any
/// embedded `<!DOCTYPE ...>` declaration, raw NUL bytes, or element nesting
/// exceeding `MAX_XML_NESTING_DEPTH` before crossing the decoder boundary.
fn validate_confluence_xhtml_body_safety(bytes: &[u8]) -> Result<(), WorkspaceImportDiagnostic> {
  if bytes.contains(&0) {
    return Err(invalid("Confluence XHTML body contains NUL bytes"));
  }
  let mut reader = Reader::from_reader(bytes);
  reader.config_mut().check_end_names = false;
  reader.config_mut().allow_dangling_amp = true;
  reader.config_mut().allow_unmatched_ends = true;
  reader.config_mut().expand_empty_elements = false;

  let mut buf = Vec::with_capacity(2 * 1024);
  let mut depth = 0_usize;
  loop {
    buf.clear();
    match reader.read_event_into(&mut buf) {
      Ok(Event::Eof) => break,
      Ok(Event::DocType(_)) => {
        return Err(invalid("Confluence XHTML body must not contain DOCTYPE declarations"));
      }
      Ok(Event::Start(ref start)) => {
        let tag = String::from_utf8_lossy(start.name().as_ref()).to_ascii_lowercase();
        if is_html_void_element(&tag) {
          if depth.saturating_add(1) > MAX_XML_NESTING_DEPTH {
            return Err(invalid("Confluence XHTML body exceeds maximum element nesting depth"));
          }
          continue;
        }
        depth = depth.saturating_add(1);
        if depth > MAX_XML_NESTING_DEPTH {
          return Err(invalid("Confluence XHTML body exceeds maximum element nesting depth"));
        }
      }
      Ok(Event::Empty(_)) => {
        if depth.saturating_add(1) > MAX_XML_NESTING_DEPTH {
          return Err(invalid("Confluence XHTML body exceeds maximum element nesting depth"));
        }
      }
      Ok(Event::End(_)) => {
        depth = depth.saturating_sub(1);
      }
      Ok(_) => {}
      Err(_) => {
        return Err(invalid("Confluence XHTML body could not be tokenized safely"));
      }
    }
  }
  Ok(())
}

fn record_empty_omitted_object(class_name: &str, omitted_counts: &mut DecodedOmittedObjectCounts) {
  match class_name {
    "Comment" => omitted_counts.comments = omitted_counts.comments.saturating_add(1),
    "SpacePermission" | "ContentPermission" => {
      omitted_counts.sharing_and_publications = omitted_counts.sharing_and_publications.saturating_add(1);
    }
    "ConfluenceUserImpl" | "UserMapping" => {
      omitted_counts.memberships = omitted_counts.memberships.saturating_add(1);
    }
    "Draft" => {
      omitted_counts.activity_and_history = omitted_counts.activity_and_history.saturating_add(1);
    }
    _ => {}
  }
}

fn apply_xml_property_value(
  obj: &mut ActiveXmlObject,
  target: XmlPropTarget,
  raw: &str,
  max_obj_attachment_refs: usize,
) {
  let trimmed = raw.trim();
  match target {
    XmlPropTarget::ObjectId => {
      if !trimmed.is_empty() {
        obj.id = Some(trimmed.to_string());
      }
    }
    XmlPropTarget::Name => obj.name = Some(raw.to_string()),
    XmlPropTarget::Key => obj.key = Some(trimmed.to_string()),
    XmlPropTarget::Title => obj.title = Some(raw.to_string()),
    XmlPropTarget::FileName => obj.file_name = Some(raw.to_string()),
    XmlPropTarget::Namespace => obj.namespace = Some(trimmed.to_string()),
    XmlPropTarget::ContentStatus => obj.content_status = Some(trimmed.to_string()),
    XmlPropTarget::OriginalVersionId => {
      if !trimmed.is_empty() {
        obj.has_original_version = true;
      }
    }
    XmlPropTarget::Position => {
      if let Ok(parsed) = trimmed.parse::<i64>() {
        obj.position = Some(parsed);
      }
    }
    XmlPropTarget::CreationDate => {
      if !trimmed.is_empty() {
        obj.creation_date = Some(trimmed.to_string());
      }
    }
    XmlPropTarget::PostingDay => {
      if !trimmed.is_empty() {
        obj.posting_day = Some(trimmed.to_string());
      }
    }
    XmlPropTarget::ParentId => {
      if !trimmed.is_empty() {
        obj.parent_id = Some(trimmed.to_string());
      }
    }
    XmlPropTarget::HomePageId => {
      if !trimmed.is_empty() {
        obj.home_page_id = Some(trimmed.to_string());
      }
    }
    XmlPropTarget::Body => obj.body = Some(raw.to_string()),
    XmlPropTarget::BodyType => {
      if let Ok(parsed) = trimmed.parse::<i32>() {
        obj.body_type = Some(parsed);
      } else if trimmed.eq_ignore_ascii_case("xhtml") {
        obj.body_type = Some(2);
      } else if trimmed.eq_ignore_ascii_case("wiki") {
        obj.body_type = Some(0);
      } else if !trimmed.is_empty() {
        obj.body_type = Some(-1);
      }
    }
    XmlPropTarget::ContentId => {
      if !trimmed.is_empty() {
        obj.content_id = Some(trimmed.to_string());
      }
    }
    XmlPropTarget::ContainerContentId => {
      if !trimmed.is_empty() {
        obj.container_content_id = Some(trimmed.to_string());
      }
    }
    XmlPropTarget::LabelId => {
      if !trimmed.is_empty() {
        obj.label_id = Some(trimmed.to_string());
      }
    }
    XmlPropTarget::Version => {
      if let Ok(parsed) = trimmed.parse::<u32>() {
        obj.version = Some(parsed);
      }
    }
    XmlPropTarget::BodyContentCollectionId => {
      if !trimmed.is_empty() && obj.body_content_ids.len() < MAX_PER_OBJECT_BODY_REFS {
        obj.body_content_ids.push(trimmed.to_string());
      }
    }
    XmlPropTarget::AttachmentCollectionId => {
      if !trimmed.is_empty() && obj.attachment_ids.len() < max_obj_attachment_refs {
        obj.attachment_ids.push(trimmed.to_string());
      }
    }
    XmlPropTarget::Ignored => {}
  }
}

fn select_xml_space<'a>(
  spaces: &'a [XmlSpaceRecord],
  descriptor_space_key: Option<&str>,
) -> Option<&'a XmlSpaceRecord> {
  if let Some(wanted) = descriptor_space_key
    && let Some(found) = spaces
      .iter()
      .find(|space| space.key.as_deref().is_some_and(|key| key.eq_ignore_ascii_case(wanted)))
  {
    return Some(found);
  }
  spaces.first()
}

fn select_body_for_content<'a>(
  content: &XmlContentRecord,
  bodies_by_id: &'a HashMap<String, XmlBodyRecord>,
  bodies_by_content: &HashMap<String, Vec<String>>,
) -> Option<&'a XmlBodyRecord> {
  let mut candidate_ids: Vec<&str> = content.body_content_ids.iter().map(String::as_str).collect();
  if let Some(reverse_ids) = bodies_by_content.get(&content.id) {
    for id in reverse_ids {
      if !candidate_ids.contains(&id.as_str()) {
        candidate_ids.push(id.as_str());
      }
    }
  }
  let mut candidates: Vec<&XmlBodyRecord> = candidate_ids
    .into_iter()
    .filter_map(|id| bodies_by_id.get(id))
    .collect();
  if candidates.is_empty() {
    return None;
  }
  candidates.sort_by(|left, right| {
    let rank = |bt: Option<i32>| match bt {
      Some(2) => 2_u8,
      None => 1_u8,
      Some(_) => 0_u8,
    };
    rank(right.body_type).cmp(&rank(left.body_type)).then_with(|| {
      let l_num = left.id.parse::<u64>().unwrap_or(0);
      let r_num = right.id.parse::<u64>().unwrap_or(0);
      r_num.cmp(&l_num).then_with(|| right.id.cmp(&left.id))
    })
  });
  candidates.into_iter().next()
}

fn resolve_confluence_xml_attachment_entry<'a>(
  container_id: &str,
  att: &XmlAttachmentRecord,
  entry_by_lower_path: &HashMap<String, &'a ArchiveEntry>,
  server_dc_versions: &HashMap<(String, String), Vec<(u32, &'a ArchiveEntry)>>,
) -> Option<&'a ArchiveEntry> {
  let cid_lower = container_id.to_ascii_lowercase();
  let aid_lower = att.id.to_ascii_lowercase();

  if let Some(version) = att.version {
    let key = format!("attachments/{cid_lower}/{aid_lower}/{version}");
    if let Some(entry) = entry_by_lower_path.get(&key) {
      return Some(*entry);
    }
  }

  let cloud_key = format!("attachments/{cid_lower}/{aid_lower}");
  if let Some(entry) = entry_by_lower_path.get(&cloud_key) {
    return Some(*entry);
  }

  if let Some(versions) = server_dc_versions.get(&(cid_lower.clone(), aid_lower))
    && let Some((_, entry)) = versions.iter().max_by_key(|(ver, _)| *ver)
  {
    return Some(*entry);
  }

  if let Some(clean) = sanitize_attachment_filename(&att.filename) {
    let direct_key = format!("attachments/{cid_lower}/{}", clean.to_ascii_lowercase());
    if let Some(entry) = entry_by_lower_path.get(&direct_key) {
      return Some(*entry);
    }
  }

  None
}

fn read_export_descriptor_space_key(
  archive: &mut zip::ZipArchive<File>,
  entry: &ArchiveEntry,
  max_entry_bytes: u64,
) -> Result<Option<String>, WorkspaceImportDiagnostic> {
  let cap = MAX_EXPORT_DESCRIPTOR_BYTES.min(max_entry_bytes);
  if entry.size_bytes > cap {
    return Err(WorkspaceImportDiagnostic::blocking(
      WorkspaceImportDiagnosticCode::MixWorkspaceImportArchiveLimit,
      "Confluence exportDescriptor.properties exceeds the allowed metadata byte limit",
    ));
  }
  let mut source = archive
    .by_name(&entry.archive_name)
    .map_err(|_| invalid("Confluence exportDescriptor.properties cannot be opened"))?;
  let mut bytes = Vec::with_capacity(usize::try_from(entry.size_bytes).unwrap_or(0));
  (&mut source)
    .take(entry.size_bytes.saturating_add(1))
    .read_to_end(&mut bytes)
    .map_err(|_| invalid("Confluence exportDescriptor.properties cannot be read"))?;
  if bytes.len() as u64 != entry.size_bytes {
    return Err(invalid(
      "Confluence exportDescriptor.properties size does not match declared archive metadata",
    ));
  }
  if bytes.contains(&0) {
    return Err(invalid("Confluence exportDescriptor.properties contains NUL bytes"));
  }
  let text =
    std::str::from_utf8(&bytes).map_err(|_| invalid("Confluence exportDescriptor.properties is not valid UTF-8"))?;
  for raw_line in text.lines() {
    let line = raw_line.trim();
    if line.is_empty() || line.starts_with('#') || line.starts_with('!') {
      continue;
    }
    let split = line.split_once('=').or_else(|| line.split_once(':'));
    if let Some((key, value)) = split
      && key.trim().eq_ignore_ascii_case("spaceKey")
    {
      let clean = value.trim();
      if !clean.is_empty() && clean.len() <= MAX_ID_BYTES {
        return Ok(Some(clean.to_string()));
      }
    }
  }
  Ok(None)
}

fn is_global_confluence_label_namespace(namespace: &str) -> bool {
  let trimmed = namespace.trim();
  trimmed.is_empty() || trimmed.eq_ignore_ascii_case("global")
}

fn wrap_plain_text_as_escaped_xhtml(raw: &str) -> String {
  let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
  let mut out = String::new();
  for paragraph in normalized.split("\n\n") {
    let trimmed = paragraph.trim();
    if trimmed.is_empty() {
      continue;
    }
    out.push_str("<p>");
    for (idx, line) in trimmed.split('\n').enumerate() {
      if idx > 0 {
        out.push_str("<br/>");
      }
      push_xml_escaped(&mut out, line);
    }
    out.push_str("</p>");
  }
  if out.is_empty() && !normalized.trim().is_empty() {
    out.push_str("<p>");
    push_xml_escaped(&mut out, normalized.trim());
    out.push_str("</p>");
  }
  out
}

fn push_xml_escaped(out: &mut String, text: &str) {
  for ch in text.chars() {
    match ch {
      '&' => out.push_str("&amp;"),
      '<' => out.push_str("&lt;"),
      '>' => out.push_str("&gt;"),
      '"' => out.push_str("&quot;"),
      '\'' => out.push_str("&apos;"),
      '\0' => {}
      other => out.push(other),
    }
  }
}

/// Parse Hibernate/Confluence UTC timestamps (`YYYY-MM-DD HH:MM:SS[.fff]`) into
/// Unix milliseconds with strict year range checking (`1900..=9999`) so
/// untrusted input can never trigger integer overflow.
fn parse_confluence_timestamp_ms(raw: &str) -> Option<i64> {
  let trimmed = raw.trim();
  let (date_part, time_part) = trimmed.split_once(' ').or_else(|| trimmed.split_once('T'))?;
  let mut date_iter = date_part.split('-');
  let year: i64 = date_iter.next()?.parse().ok()?;
  let month: u32 = date_iter.next()?.parse().ok()?;
  let day: u32 = date_iter.next()?.parse().ok()?;
  if date_iter.next().is_some()
    || !(1900..=9999).contains(&year)
    || !(1..=12).contains(&month)
    || !(1..=31).contains(&day)
  {
    return None;
  }
  let time_clean = time_part.trim_end_matches('Z');
  let (hms, frac) = match time_clean.split_once('.') {
    Some((hms, frac)) => (hms, Some(frac)),
    None => (time_clean, None),
  };
  let mut hms_iter = hms.split(':');
  let hour: i64 = hms_iter.next()?.parse().ok()?;
  let minute: i64 = hms_iter.next()?.parse().ok()?;
  let second: i64 = hms_iter.next()?.parse().ok()?;
  if hms_iter.next().is_some()
    || !(0..=23).contains(&hour)
    || !(0..=59).contains(&minute)
    || !(0..=59).contains(&second)
  {
    return None;
  }
  let millis: i64 = match frac {
    None => 0,
    Some(f) => {
      let digits: String = f.chars().take_while(|c| c.is_ascii_digit()).take(3).collect();
      if digits.is_empty() {
        0
      } else {
        let val: i64 = digits.parse().ok()?;
        match digits.len() {
          1 => val * 100,
          2 => val * 10,
          _ => val,
        }
      }
    }
  };
  let days = days_from_civil(year, month, day)?;
  days
    .checked_mul(86_400)?
    .checked_add(hour * 3_600 + minute * 60 + second)?
    .checked_mul(1_000)?
    .checked_add(millis)
}

fn days_from_civil(year: i64, month: u32, day: u32) -> Option<i64> {
  if !(1900..=9999).contains(&year) {
    return None;
  }
  let max_day = match month {
    1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
    4 | 6 | 9 | 11 => 30,
    2 => {
      let leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
      if leap { 29 } else { 28 }
    }
    _ => return None,
  };
  if day == 0 || day > max_day {
    return None;
  }
  let y = year - i64::from(month <= 2);
  let era = y.div_euclid(400);
  let yoe = y - era * 400;
  let m = i64::from(month);
  let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(day) - 1;
  let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
  Some(era * 146_097 + doe - 719_468)
}

fn local_tag_name(raw: &[u8]) -> Result<&str, WorkspaceImportDiagnostic> {
  if raw.contains(&0) {
    return Err(invalid("Confluence XML tag name contains NUL byte"));
  }
  let name = std::str::from_utf8(raw).map_err(|_| invalid("Confluence XML tag name is not valid UTF-8"))?;
  Ok(name.rsplit_once(':').map_or(name, |(_, local)| local))
}

fn validate_xml_attributes(
  start: &BytesStart<'_>,
  decoder: quick_xml::Decoder,
) -> Result<(), WorkspaceImportDiagnostic> {
  for attr in start.attributes() {
    let attr = attr.map_err(|_| invalid("Confluence XML contains malformed attribute syntax"))?;
    let _ = local_tag_name(attr.key.as_ref())?;
    let val = attr
      .decoded_and_normalized_value(quick_xml::XmlVersion::Explicit1_0, decoder)
      .map_err(|_| invalid("Confluence XML attribute contains invalid or unsupported entity reference"))?;
    if val.as_bytes().contains(&0) {
      return Err(invalid("Confluence XML attribute contains NUL byte"));
    }
  }
  Ok(())
}

fn read_xml_attr(
  start: &BytesStart<'_>,
  wanted: &str,
  decoder: quick_xml::Decoder,
) -> Result<Option<String>, WorkspaceImportDiagnostic> {
  for attr in start.attributes() {
    let attr = attr.map_err(|_| invalid("Confluence XML contains malformed attribute syntax"))?;
    let key = local_tag_name(attr.key.as_ref())?;
    if key == wanted {
      let val = attr
        .decoded_and_normalized_value(quick_xml::XmlVersion::Explicit1_0, decoder)
        .map_err(|_| invalid("Confluence XML attribute contains invalid or unsupported entity reference"))?;
      return Ok(Some(val.into_owned()));
    }
  }
  Ok(None)
}

fn resolve_strict_xml_general_ref(
  reference: &quick_xml::events::BytesRef<'_>,
) -> Result<String, WorkspaceImportDiagnostic> {
  let raw: &[u8] = reference.as_ref();
  if raw.starts_with(b"#") {
    match reference.resolve_char_ref() {
      Ok(Some(ch)) if ch != '\0' => return Ok(ch.to_string()),
      _ => {
        return Err(invalid(
          "Confluence XML archive contains an invalid numeric character reference",
        ));
      }
    }
  }
  let name = std::str::from_utf8(raw).map_err(|_| invalid("Confluence XML entity reference is not valid UTF-8"))?;
  match quick_xml::escape::resolve_predefined_entity(name) {
    Some(resolved) => Ok(resolved.to_string()),
    None => Err(invalid("Confluence XML archive contains unsupported entity reference")),
  }
}

fn append_xml_property_chunk(
  target: &mut String,
  chunk: &str,
  cap: usize,
  is_body: bool,
) -> Result<(), WorkspaceImportDiagnostic> {
  if target.len().saturating_add(chunk.len()) > cap {
    return Err(if is_body {
      WorkspaceImportDiagnostic::blocking(
        WorkspaceImportDiagnosticCode::MixWorkspaceImportDocumentInvalid,
        "Confluence XML document body exceeds the configured document byte limit",
      )
    } else {
      invalid("Confluence XML metadata property exceeds allowed byte limit")
    });
  }
  target.push_str(chunk);
  Ok(())
}

fn sanitize_attachment_filename(raw: &str) -> Option<String> {
  let trimmed = raw.trim();
  if trimmed.is_empty()
    || trimmed == "."
    || trimmed == ".."
    || trimmed.contains('/')
    || trimmed.contains('\\')
    || trimmed.bytes().any(|b| b < 0x20 || b == 0x7f)
  {
    return None;
  }
  Some(trimmed.to_string())
}
