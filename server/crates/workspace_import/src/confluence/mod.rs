// SPDX-License-Identifier: AGPL-3.0-or-later
//! Pure streaming decoder for Atlassian Confluence Space ZIP exports.
//!
//! Supports both official Confluence Space export flavors without buffering
//! whole XML dumps or binary attachments in RAM:
//! - **Confluence XML Space Export ZIP** (`xml.rs`): optional
//!   `exportDescriptor.properties` plus streaming `entities.xml` parsed strictly
//!   with `quick-xml` (zero DOCTYPE/DTD/XXE entity expansion, per-event byte
//!   bounds, NUL-byte rejection, and element nesting cap `<= 100`).
//! - **Confluence HTML Space Export ZIP** (`html.rs`): `index.html` space
//!   metadata and nested page tree, per-page `.html` files, and
//!   `attachments/<pageId>/...` assets.
//!
//! Handles both flat ZIPs and single-level wrapper ZIPs via
//! [`crate::archive::open_or_unwrap_depth1_zip`] under one shared archive
//! budget. Semantic XHTML/HTML -> Yjs conversion, workspace planning, and
//! materialization remain strictly in `myoxus-application`.

mod html;
mod xml;

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::Read;
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::archive::{ArchiveEntry, normalize_bundle_entries, open_or_unwrap_depth1_zip};
use crate::{
  DecodedDocument, DecodedWorkspace, WorkspaceImportDiagnostic, WorkspaceImportDiagnosticCode, WorkspaceImportLimits,
};

/// Hard cap on XML/HTML element nesting depth enforced before any deep
/// recursion or memory amplification can occur.
pub(super) const MAX_XML_NESTING_DEPTH: usize = 100;

pub(super) fn is_html_void_element(tag: &str) -> bool {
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

pub(crate) fn decode_confluence_zip(
  path: &Path,
  limits: WorkspaceImportLimits,
) -> Result<DecodedWorkspace, WorkspaceImportDiagnostic> {
  let resolved = open_or_unwrap_depth1_zip(path, limits.archive()).map_err(|error| error.diagnostic())?;
  let effective_limits = resolved.limits();
  let (entries, unwrapped_root_dir, excluded_entries) =
    normalize_bundle_entries(resolved.index().entries.clone()).map_err(|error| error.diagnostic())?;

  let has_entities_xml = entries
    .iter()
    .any(|entry| !entry.directory && entry.name.eq_ignore_ascii_case("entities.xml"));
  let has_index_html = entries
    .iter()
    .any(|entry| !entry.directory && entry.name.eq_ignore_ascii_case("index.html"));

  if has_entities_xml {
    xml::decode_confluence_xml_zip(
      resolved.path(),
      entries,
      unwrapped_root_dir,
      excluded_entries,
      limits,
      effective_limits,
    )
  } else if has_index_html {
    html::decode_confluence_html_zip(
      resolved.path(),
      entries,
      unwrapped_root_dir,
      excluded_entries,
      limits,
      effective_limits,
    )
  } else {
    Err(WorkspaceImportDiagnostic::blocking(
      WorkspaceImportDiagnosticCode::MixWorkspaceImportFormatUnsupported,
      "Confluence space ZIP must contain either entities.xml or index.html",
    ))
  }
}

/// Ensure every `parent_source_id` points to an existing decoded document and
/// that the resulting parent chain is strictly acyclic in O(N) time using
/// 3-state DFS marking (`0 = unvisited`, `1 = visiting`, `2 = verified`).
pub(super) fn sanitize_parent_hierarchy(
  documents: &mut [DecodedDocument],
  diagnostics: &mut Vec<WorkspaceImportDiagnostic>,
) {
  let valid_ids: HashSet<String> = documents.iter().map(|d| d.source_id.clone()).collect();
  let mut orphan_count = 0_usize;
  let mut cycle_breaks = 0_usize;

  for doc in documents.iter_mut() {
    if let Some(parent_id) = doc.parent_source_id.as_deref() {
      if parent_id == doc.source_id {
        doc.parent_source_id = None;
        cycle_breaks = cycle_breaks.saturating_add(1);
      } else if !valid_ids.contains(parent_id) {
        doc.parent_source_id = None;
        orphan_count = orphan_count.saturating_add(1);
      }
    }
  }

  let id_to_idx: HashMap<String, usize> = documents
    .iter()
    .enumerate()
    .map(|(idx, d)| (d.source_id.clone(), idx))
    .collect();
  let mut state = vec![0_u8; documents.len()];
  let mut path = Vec::new();

  for start_idx in 0..documents.len() {
    if state[start_idx] != 0 {
      continue;
    }
    path.clear();
    let mut current = start_idx;
    loop {
      state[current] = 1;
      path.push(current);
      let Some(parent_id) = documents[current].parent_source_id.as_deref() else {
        break;
      };
      let Some(&next_idx) = id_to_idx.get(parent_id) else {
        documents[current].parent_source_id = None;
        orphan_count = orphan_count.saturating_add(1);
        break;
      };
      match state[next_idx] {
        0 => current = next_idx,
        1 => {
          // `current -> next_idx` closes a cycle; break that edge cleanly.
          documents[current].parent_source_id = None;
          cycle_breaks = cycle_breaks.saturating_add(1);
          break;
        }
        _ => break,
      }
    }
    for &idx in &path {
      state[idx] = 2;
    }
  }

  if orphan_count > 0 {
    diagnostics.push(WorkspaceImportDiagnostic::informational(
      WorkspaceImportDiagnosticCode::MixWorkspaceImportVaultContentNormalized,
      format!(
        "{orphan_count} Confluence page(s) referenced a missing or excluded parent and were promoted to the space root"
      ),
    ));
  }
  if cycle_breaks > 0 {
    diagnostics.push(WorkspaceImportDiagnostic::informational(
      WorkspaceImportDiagnosticCode::MixWorkspaceImportVaultContentNormalized,
      format!("{cycle_breaks} cyclic Confluence page parent reference(s) were broken and promoted to the space root"),
    ));
  }
}

pub(super) fn read_bounded_utf8_entry(
  archive: &mut zip::ZipArchive<File>,
  entry: &ArchiveEntry,
  max_doc_bytes: u64,
  label: &str,
) -> Result<Vec<u8>, WorkspaceImportDiagnostic> {
  if entry.size_bytes > max_doc_bytes {
    return Err(WorkspaceImportDiagnostic::blocking(
      WorkspaceImportDiagnosticCode::MixWorkspaceImportDocumentInvalid,
      format!("{label} exceeds the configured document byte limit"),
    ));
  }
  let mut source = archive
    .by_name(&entry.archive_name)
    .map_err(|_| invalid("Confluence archive document entry cannot be opened"))?;
  let cap = entry.size_bytes.min(max_doc_bytes).saturating_add(1);
  let mut bytes = Vec::with_capacity(usize::try_from(entry.size_bytes.min(1024 * 1024)).unwrap_or(0));
  (&mut source)
    .take(cap)
    .read_to_end(&mut bytes)
    .map_err(|_| invalid("Confluence archive document entry cannot be read"))?;
  if bytes.len() as u64 > max_doc_bytes {
    return Err(WorkspaceImportDiagnostic::blocking(
      WorkspaceImportDiagnosticCode::MixWorkspaceImportDocumentInvalid,
      format!("{label} exceeds the configured document byte limit"),
    ));
  }
  if bytes.len() as u64 != entry.size_bytes {
    return Err(invalid(
      "Confluence document size does not match declared archive metadata",
    ));
  }
  if bytes.contains(&0) {
    return Err(WorkspaceImportDiagnostic::blocking(
      WorkspaceImportDiagnosticCode::MixWorkspaceImportDocumentInvalid,
      format!("{label} contains NUL bytes"),
    ));
  }
  std::str::from_utf8(&bytes).map_err(|_| {
    WorkspaceImportDiagnostic::blocking(
      WorkspaceImportDiagnosticCode::MixWorkspaceImportDocumentInvalid,
      format!("{label} is not valid UTF-8"),
    )
  })?;
  Ok(bytes)
}

pub(super) fn stream_hash_zip_entry(
  archive: &mut zip::ZipArchive<File>,
  entry: &ArchiveEntry,
  max_entry_bytes: u64,
  max_total_asset_bytes: u64,
  total_asset_bytes: &mut u64,
) -> Result<(u64, String), WorkspaceImportDiagnostic> {
  if entry.size_bytes > max_entry_bytes {
    return Err(WorkspaceImportDiagnostic::blocking(
      WorkspaceImportDiagnosticCode::MixWorkspaceImportArchiveLimit,
      "Confluence attachment exceeds the configured entry byte limit",
    ));
  }
  if total_asset_bytes.saturating_add(entry.size_bytes) > max_total_asset_bytes {
    return Err(WorkspaceImportDiagnostic::blocking(
      WorkspaceImportDiagnosticCode::MixWorkspaceImportUploadLimit,
      "Confluence space archive exceeds the configured total asset byte limit",
    ));
  }
  let mut source = archive
    .by_name(&entry.archive_name)
    .map_err(|_| invalid("Confluence attachment entry cannot be opened"))?;
  let max_asset = entry.size_bytes.min(max_entry_bytes);
  let mut limited = (&mut source).take(max_asset.saturating_add(1));
  let mut hasher = Sha256::new();
  let mut buffer = [0_u8; 64 * 1024];
  let mut actual_size = 0_u64;
  loop {
    let read = limited
      .read(&mut buffer)
      .map_err(|_| invalid("Confluence attachment entry cannot be read"))?;
    if read == 0 {
      break;
    }
    actual_size = actual_size.saturating_add(read as u64);
    if actual_size > max_asset {
      return Err(invalid(
        "Confluence attachment size does not match declared archive metadata",
      ));
    }
    hasher.update(&buffer[..read]);
  }
  if actual_size != entry.size_bytes {
    return Err(invalid(
      "Confluence attachment size does not match declared archive metadata",
    ));
  }
  *total_asset_bytes = total_asset_bytes.saturating_add(actual_size);
  if *total_asset_bytes > max_total_asset_bytes {
    return Err(WorkspaceImportDiagnostic::blocking(
      WorkspaceImportDiagnosticCode::MixWorkspaceImportUploadLimit,
      "Confluence space archive exceeds the configured total asset byte limit",
    ));
  }
  Ok((actual_size, hex::encode(hasher.finalize())))
}

pub(super) fn normalize_document_title(raw: &str) -> String {
  let collapsed = collapse_whitespace(raw);
  if collapsed.is_empty() {
    "Untitled".to_string()
  } else {
    collapsed
  }
}

pub(super) fn collapse_whitespace(raw: &str) -> String {
  raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(super) fn invalid(message: &'static str) -> WorkspaceImportDiagnostic {
  WorkspaceImportDiagnostic::blocking(WorkspaceImportDiagnosticCode::MixWorkspaceImportArchiveInvalid, message)
}

#[cfg(test)]
mod tests {
  use std::collections::HashSet;
  use std::io::{Cursor, Write};
  use std::path::{Path, PathBuf};

  use zip::write::SimpleFileOptions;

  use crate::{
    DecodedDocumentContent, WorkspaceDecoder, WorkspaceImportDiagnosticCode, WorkspaceImportFormat,
    WorkspaceImportLimits,
  };

  fn build_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    {
      let mut writer = zip::ZipWriter::new(&mut cursor);
      let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
      for (name, bytes) in entries {
        writer.start_file(*name, opts).expect("start zip entry");
        writer.write_all(bytes).expect("write zip bytes");
      }
      writer.finish().expect("finish zip");
    }
    cursor.into_inner()
  }

  fn write_temp(bytes: &[u8]) -> tempfile::NamedTempFile {
    let mut file = tempfile::NamedTempFile::new().expect("temp file");
    file.write_all(bytes).expect("write temp file");
    file.flush().expect("flush temp file");
    file
  }

  fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
  }

  #[test]
  fn decodes_confluence_html_space_fixture_tree_labels_comments_and_assets() {
    let decoder = WorkspaceDecoder::new(WorkspaceImportLimits::default());
    let path = fixture("confluence-space-html-valid.zip");
    let decoded = decoder
      .decode_path_as(&path, Some(WorkspaceImportFormat::ConfluenceZip))
      .expect("decode synthetic Confluence HTML Space ZIP fixture");

    assert_eq!(decoded.format, WorkspaceImportFormat::ConfluenceZip);
    assert_eq!(decoded.title, "Engineering Space");
    assert_eq!(decoded.space_key.as_deref(), Some("ENG"));
    assert_eq!(decoded.unwrapped_root_dir.as_deref(), Some("ENG"));
    assert_eq!(decoded.documents.len(), 4);
    assert_eq!(decoded.assets.len(), 2);
    assert_eq!(decoded.omitted_counts.comments, 2);
    assert!(decoded.omitted_counts.excluded_entries >= 2);
    assert_eq!(
      decoded.homepage_source_id.as_deref(),
      Some("Engineering-Home_1001.html")
    );

    let home = decoded
      .documents
      .iter()
      .find(|d| d.source_id == "Engineering-Home_1001.html")
      .expect("Engineering Home page");
    assert_eq!(home.title, "Engineering Home");
    assert_eq!(home.parent_source_id, None);
    assert_eq!(home.tags, vec!["handbook"]);
    assert!(matches!(home.content, DecodedDocumentContent::HtmlUtf8(_)));

    let arch = decoded
      .documents
      .iter()
      .find(|d| d.source_id == "Architecture-Overview_1002.html")
      .expect("Architecture Overview page");
    assert_eq!(arch.title, "Architecture Overview");
    assert_eq!(arch.parent_source_id.as_deref(), Some("Engineering-Home_1001.html"));
    assert_eq!(arch.tags, vec!["architecture", "handbook"]);

    let storage = decoded
      .documents
      .iter()
      .find(|d| d.source_id == "Storage-Engine_1003.html")
      .expect("Storage Engine grandchild page");
    assert_eq!(
      storage.parent_source_id.as_deref(),
      Some("Architecture-Overview_1002.html")
    );

    let checklist = decoded
      .documents
      .iter()
      .find(|d| d.source_id == "Release-Checklist_1004.html")
      .expect("Release Checklist page");
    assert_eq!(
      checklist.parent_source_id.as_deref(),
      Some("Engineering-Home_1001.html")
    );

    let tag_names: Vec<&str> = decoded.workspace_tags.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(tag_names, vec!["architecture", "handbook"]);

    let dest = tempfile::tempdir().expect("asset dest");
    let keys: HashSet<String> = decoded.assets.iter().map(|a| a.source_key.clone()).collect();
    let extracted = decoder
      .extract_validated_assets_as(&path, Some(WorkspaceImportFormat::ConfluenceZip), dest.path(), &keys)
      .expect("extract Confluence HTML assets");
    assert_eq!(extracted.len(), 2);
  }

  #[test]
  fn decodes_confluence_xml_space_fixture_pages_blogposts_labels_server_dc_and_cloud_attachments() {
    let decoder = WorkspaceDecoder::new(WorkspaceImportLimits::default());
    let path = fixture("confluence-space-xml-valid.zip");
    let decoded = decoder
      .decode_path_as(&path, Some(WorkspaceImportFormat::ConfluenceZip))
      .expect("decode synthetic Confluence XML Space ZIP fixture");

    assert_eq!(decoded.format, WorkspaceImportFormat::ConfluenceZip);
    assert_eq!(decoded.title, "Operations Space");
    assert_eq!(decoded.space_key.as_deref(), Some("OPS"));
    assert_eq!(decoded.homepage_source_id.as_deref(), Some("2001"));
    assert_eq!(decoded.documents.len(), 4);
    assert_eq!(decoded.omitted_counts.comments, 1);
    assert_eq!(decoded.omitted_counts.memberships, 1);
    assert_eq!(decoded.omitted_counts.sharing_and_publications, 1);
    assert!(decoded.omitted_counts.activity_and_history >= 4);

    let home = decoded.documents.iter().find(|d| d.source_id == "2001").expect("home");
    assert_eq!(home.title, "Operations Home");
    assert_eq!(home.parent_source_id, None);
    assert!(home.created_at_ms.is_some());
    assert!(matches!(home.content, DecodedDocumentContent::ConfluenceXhtmlUtf8(_)));

    let runbook = decoded
      .documents
      .iter()
      .find(|d| d.source_id == "2002")
      .expect("runbook");
    assert_eq!(runbook.parent_source_id.as_deref(), Some("2001"));
    assert_eq!(runbook.tags, vec!["runbook"]);

    let failover = decoded
      .documents
      .iter()
      .find(|d| d.source_id == "2003")
      .expect("failover");
    assert_eq!(failover.parent_source_id.as_deref(), Some("2002"));
    assert_eq!(failover.tags, vec!["runbook"]);

    let blog = decoded
      .documents
      .iter()
      .find(|d| d.source_id == "2004")
      .expect("blog post");
    assert_eq!(blog.title, "Q1 Reliability Update");
    assert_eq!(blog.parent_source_id, None);
    assert_eq!(blog.tags, vec!["reliability"]);

    let tag_names: Vec<&str> = decoded.workspace_tags.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(tag_names, vec!["reliability", "runbook"]);

    assert_eq!(decoded.assets.len(), 2);
    let server_dc = decoded
      .assets
      .iter()
      .find(|a| a.source_key == "attachments/2002/4001/2")
      .expect("Server/DC versioned attachment");
    assert_eq!(server_dc.alias_keys, vec!["attachments/2002/topology.png"]);

    let cloud = decoded
      .assets
      .iter()
      .find(|a| a.source_key == "attachments/2002/4002")
      .expect("Cloud unversioned attachment");
    assert_eq!(cloud.alias_keys, vec!["attachments/2002/checklist.txt"]);

    let dest = tempfile::tempdir().expect("asset dest");
    let keys: HashSet<String> = decoded.assets.iter().map(|a| a.source_key.clone()).collect();
    let extracted = decoder
      .extract_validated_assets_as(&path, Some(WorkspaceImportFormat::ConfluenceZip), dest.path(), &keys)
      .expect("extract Confluence XML assets");
    assert_eq!(extracted.len(), 2);
    for asset in &decoded.assets {
      let item = extracted
        .iter()
        .find(|e| e.source_key == asset.source_key)
        .expect("matching extracted asset");
      assert_eq!(item.size_bytes, asset.size_bytes);
      assert_eq!(item.content_hash, asset.content_hash);
    }
  }

  #[test]
  fn xml_decoder_handles_cycles_orphans_self_loop_legacy_wiki_ordering_and_metadata_edge_cases() {
    let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<hibernate-generic>
  <object class="Space" package="com.atlassian.confluence.spaces">
    <id name="id">10</id>
    <property name="key"><![CDATA[CYC]]></property>
    <property name="name"><![CDATA[Cycle & Legacy Space]]></property>
  </object>
  <!-- BodyContent appearing BEFORE its Page (active + later evicted historical) -->
  <object class="BodyContent" package="com.atlassian.confluence.core">
    <id name="id">300</id>
    <property name="body"><![CDATA[<p>Body before page<br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br><br></p>]]></property>
    <property name="content" class="Page"><id name="id">101</id></property>
    <property name="bodyType">2</property>
  </object>
  <object class="BodyContent" package="com.atlassian.confluence.core">
    <id name="id">309</id>
    <property name="body"><![CDATA[<p>Deleted page body evicted</p>]]></property>
    <property name="content" class="Page"><id name="id">199</id></property>
    <property name="bodyType">2</property>
  </object>
  <object class="Page" package="com.atlassian.confluence.pages">
    <id name="id">101</id>
    <property name="title"><![CDATA[Node A]]></property>
    <property name="contentStatus"><![CDATA[current]]></property>
    <property name="originalVersion"/>
    <property name="creationDate">-9223372036854775808-01-01 00:00:00</property>
    <property name="parent" class="Page"><id name="id">102</id></property>
  </object>
  <object class="Page" package="com.atlassian.confluence.pages">
    <id name="id">102</id>
    <property name="title"><![CDATA[Node B]]></property>
    <property name="contentStatus"><![CDATA[current]]></property>
    <property name="originalVersion"></property>
    <property name="creationDate">1000000000000000-01-01 00:00:00</property>
    <property name="parent" class="Page"><id name="id">101</id></property>
  </object>
  <object class="Page" package="com.atlassian.confluence.pages">
    <id name="id">103</id>
    <property name="title"><![CDATA[Orphan Legacy Page]]></property>
    <property name="contentStatus"><![CDATA[current]]></property>
    <property name="parent" class="Page"><id name="id">9999</id></property>
  </object>
  <object class="Page" package="com.atlassian.confluence.pages">
    <id name="id">104</id>
    <property name="title"><![CDATA[Self Loop Page]]></property>
    <property name="contentStatus"><![CDATA[current]]></property>
    <property name="parent" class="Page"><id name="id">104</id></property>
  </object>
  <object class="Page" package="com.atlassian.confluence.pages">
    <id name="id">199</id>
    <property name="title"><![CDATA[Deleted Page]]></property>
    <property name="contentStatus"><![CDATA[deleted]]></property>
  </object>
  <object class="BodyContent" package="com.atlassian.confluence.core">
    <id name="id">301</id>
    <property name="body"><![CDATA[h1. Legacy <script>alert(1)</script> Wiki

Second line with & symbols.]]></property>
    <property name="content" class="Page"><id name="id">103</id></property>
    <property name="bodyType">0</property>
  </object>
  <object class="BodyContent" package="com.atlassian.confluence.core">
    <id name="id">304</id>
    <property name="body"><![CDATA[Unknown body type <raw>]]></property>
    <property name="content" class="Page"><id name="id">104</id></property>
    <property name="bodyType">CUSTOM_LEGACY</property>
  </object>
  <!-- Labels: case-dedup on active page + deleted-only label excluded from workspace_tags -->
  <object class="Label" package="com.atlassian.confluence.labels">
    <id name="id">601</id><property name="name">Runbook</property><property name="namespace">global</property>
  </object>
  <object class="Label" package="com.atlassian.confluence.labels">
    <id name="id">602</id><property name="name">runbook</property><property name="namespace">global</property>
  </object>
  <object class="Label" package="com.atlassian.confluence.labels">
    <id name="id">603</id><property name="name">deleted-only</property><property name="namespace">global</property>
  </object>
  <object class="Labelling" package="com.atlassian.confluence.labels">
    <id name="id">611</id><property name="label" class="Label"><id name="id">601</id></property><property name="content" class="Page"><id name="id">101</id></property>
  </object>
  <object class="Labelling" package="com.atlassian.confluence.labels">
    <id name="id">612</id><property name="label" class="Label"><id name="id">602</id></property><property name="content" class="Page"><id name="id">101</id></property>
  </object>
  <object class="Labelling" package="com.atlassian.confluence.labels">
    <id name="id">613</id><property name="label" class="Label"><id name="id">603</id></property><property name="content" class="Page"><id name="id">199</id></property>
  </object>
  <!-- Attachment with empty fileName falling back to title + traversal filename sanitized + old version omitted -->
  <object class="Attachment" package="com.atlassian.confluence.pages">
    <id name="id">401</id>
    <property name="fileName"></property>
    <property name="title"><![CDATA[fallback.txt]]></property>
    <property name="version">1</property>
    <property name="contentStatus">current</property>
    <property name="containerContent" class="Page"><id name="id">101</id></property>
  </object>
  <object class="Attachment" package="com.atlassian.confluence.pages">
    <id name="id">402</id>
    <property name="fileName"><![CDATA[../escape.txt]]></property>
    <property name="version">1</property>
    <property name="contentStatus">current</property>
    <property name="containerContent" class="Page"><id name="id">101</id></property>
  </object>
  <object class="Attachment" package="com.atlassian.confluence.pages">
    <id name="id">403</id>
    <property name="title"><![CDATA[old.txt]]></property>
    <property name="version">1</property>
    <property name="contentStatus">current</property>
    <property name="originalVersion" class="Attachment"><id name="id">401</id></property>
    <property name="containerContent" class="Page"><id name="id">101</id></property>
  </object>
</hibernate-generic>"#;

    let file = write_temp(&build_zip(&[
      ("entities.xml", xml.as_bytes()),
      ("attachments/101/401", b"hello"),
      ("attachments/101/402", b"safe-bytes"),
    ]));
    let decoder = WorkspaceDecoder::new(WorkspaceImportLimits::default());
    let decoded = decoder
      .decode_path_as(file.path(), Some(WorkspaceImportFormat::ConfluenceZip))
      .expect("edge cases decode cleanly with diagnostics");

    assert_eq!(decoded.documents.len(), 4);
    let doc_a = decoded.documents.iter().find(|d| d.source_id == "101").unwrap();
    let doc_b = decoded.documents.iter().find(|d| d.source_id == "102").unwrap();
    assert_eq!(doc_a.created_at_ms, None);
    assert_eq!(doc_b.created_at_ms, None);
    assert!(doc_a.parent_source_id.is_none() || doc_b.parent_source_id.is_none());
    assert_eq!(doc_a.tags, vec!["Runbook"]);
    assert_eq!(decoded.workspace_tags.len(), 1);
    assert_eq!(decoded.workspace_tags[0].name, "Runbook");
    let DecodedDocumentContent::ConfluenceXhtmlUtf8(ref body_a) = doc_a.content else {
      panic!("expected xhtml");
    };
    assert!(
      std::str::from_utf8(body_a)
        .unwrap()
        .starts_with("<p>Body before page<br>")
    );

    let orphan = decoded.documents.iter().find(|d| d.source_id == "103").unwrap();
    assert_eq!(orphan.parent_source_id, None);
    let DecodedDocumentContent::ConfluenceXhtmlUtf8(ref xhtml) = orphan.content else {
      panic!("expected escaped XHTML fallback");
    };
    let text = std::str::from_utf8(xhtml).unwrap();
    assert!(text.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
    assert!(!text.contains("<script>"));

    let self_loop = decoded.documents.iter().find(|d| d.source_id == "104").unwrap();
    assert_eq!(self_loop.parent_source_id, None);
    let DecodedDocumentContent::ConfluenceXhtmlUtf8(ref unknown_bt) = self_loop.content else {
      panic!("expected escaped fallback for non-numeric bodyType");
    };
    assert!(std::str::from_utf8(unknown_bt).unwrap().contains("&lt;raw&gt;"));

    let fallback_att = decoded
      .assets
      .iter()
      .find(|a| a.source_key == "attachments/101/401")
      .expect("attachment with empty fileName resolved via title");
    assert_eq!(fallback_att.alias_keys, vec!["attachments/101/fallback.txt"]);

    let traversal_att = decoded
      .assets
      .iter()
      .find(|a| a.source_key == "attachments/101/402")
      .expect("traversal filename attachment kept without unsafe alias");
    assert!(traversal_att.alias_keys.is_empty());

    assert!(decoded.diagnostics.iter().any(|d| d.message.contains("bodyType=0")));
    assert!(
      decoded
        .diagnostics
        .iter()
        .any(|d| d.message.contains("2 cyclic Confluence page parent"))
    );
    assert!(
      decoded
        .diagnostics
        .iter()
        .any(|d| d.message.contains("1 Confluence page(s) referenced a missing"))
    );
  }

  #[test]
  fn html_decoder_handles_raw_ampersands_stray_tags_attachments_comments_and_depth1_wrapping() {
    let index = br#"<!DOCTYPE html>
<html>
<head><title>R&D Space - Confluence</title></head>
<body>
  <div id="breadcrumb-section"><ul><li><a href="Orphan_99.html">Ignored breadcrumb</a></li></ul></div>
  <table>
    <tr><th>Name</th><td>R&D Space</td></tr>
    <tr><th>Key</th><td>RD</td></tr>
    <tr><th>Home</th><td><a href="Home%20v1..v2_1.html">Home</a></td></tr>
    <tr><th>Description</th><td><ul><li><a href="Child_2.html">Ignored table list</a></li></ul></td></tr>
  </table>
  <ul>
    <li>
      <a href="Home%20v1..v2_1.html">Home</a>
      <ul><li><a href="Child_2.html">Child</a></li></ul>
    </li>
    <li><a href="Child_2.html">Duplicate child link ignored</a></li>
  </ul>
</body>
</html>"#;
    let home = br#"<!DOCTYPE html>
<html><body>
  <span id="title-text">R&D Space : Home &amp; Overview</span>
  <h2 id="comment-1">Not a comment outside section</h2>
  <p>Raw R&D text with stray closing tag</p></p>
  <ul class="label-list"><li class="aui-label"><a class="aui-label-split-main">Ops</a></li></ul>
  <div id="comments-section">
    <div id="comment-10" class="comment"><div class="comment">Nested body</div></div>
    <div id="comment-">Empty suffix ignored</div>
  </div>
</body></html>"#;
    let child = br#"<!DOCTYPE html>
<html><body>
  <span id="title-text">RD : Child</span>
  <ul class="label-list"><li class="aui-label"><a class="aui-label-split-main">ops</a></li></ul>
</body></html>"#;
    let orphan = br#"<!DOCTYPE html><html><body><h1>Orphan</h1></body></html>"#;

    let inner = build_zip(&[
      ("index.html", index.as_slice()),
      ("Home v1..v2_1.html", home.as_slice()),
      ("Child_2.html", child.as_slice()),
      ("Größere_Änderung_3.html", orphan.as_slice()),
      ("Orphan_99.html", orphan.as_slice()),
      (
        "attachments/1/report.html",
        b"<html><body>attached report</body></html>",
      ),
      ("attachments/1/snippet.css", b"body { color: red; }"),
      ("styles/site.css", b"body {}"),
    ]);
    let outer = build_zip(&[("Confluence-export.zip", &inner)]);
    let file = write_temp(&outer);
    let decoder = WorkspaceDecoder::new(WorkspaceImportLimits::default());
    let decoded = decoder
      .decode_path_as(file.path(), Some(WorkspaceImportFormat::ConfluenceZip))
      .expect("depth-1 wrapped HTML space with raw & and HTML attachments decodes cleanly");

    assert_eq!(decoded.title, "R&D Space");
    assert_eq!(decoded.space_key.as_deref(), Some("RD"));
    assert_eq!(decoded.homepage_source_id.as_deref(), Some("Home v1..v2_1.html"));
    // Attached report.html must NOT become a workspace page; multi-byte UTF-8
    // filename crossing byte 12 (`Größere_Änderung_3.html`) decodes safely!
    assert_eq!(decoded.documents.len(), 4);
    assert_eq!(decoded.omitted_counts.comments, 1);
    assert_eq!(decoded.omitted_counts.excluded_entries, 1);
    // Both attachments/1/report.html and attachments/1/snippet.css preserved as assets.
    let asset_keys: Vec<&str> = decoded.assets.iter().map(|a| a.source_key.as_str()).collect();
    assert_eq!(
      asset_keys,
      vec!["attachments/1/report.html", "attachments/1/snippet.css"]
    );

    // Label casing is canonicalized consistently across workspace_tags and all doc.tags
    // (`Child_2.html` precedes `Home v1..v2_1.html` in normalized archive order).
    assert_eq!(decoded.workspace_tags.len(), 1);
    assert_eq!(decoded.workspace_tags[0].name, "ops");
    let home_doc = decoded
      .documents
      .iter()
      .find(|d| d.source_id == "Home v1..v2_1.html")
      .unwrap();
    let child_doc = decoded
      .documents
      .iter()
      .find(|d| d.source_id == "Child_2.html")
      .unwrap();
    assert_eq!(child_doc.parent_source_id.as_deref(), Some("Home v1..v2_1.html"));
    assert_eq!(home_doc.tags, vec!["ops"]);
    assert_eq!(child_doc.tags, vec!["ops"]);

    // Verify single-pass depth-1 asset extraction succeeds.
    let dest = tempfile::tempdir().expect("dest");
    let keys: HashSet<String> = decoded.assets.iter().map(|a| a.source_key.clone()).collect();
    let extracted = decoder
      .extract_validated_assets_as(
        file.path(),
        Some(WorkspaceImportFormat::ConfluenceZip),
        dest.path(),
        &keys,
      )
      .expect("extract depth-1 Confluence assets");
    assert_eq!(extracted.len(), 2);
  }

  #[test]
  fn xml_and_html_decoders_reject_security_and_limit_violations_fail_closed() {
    let decoder = WorkspaceDecoder::new(WorkspaceImportLimits::default());

    // 1. XML DOCTYPE / XXE
    let xxe_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE foo [ <!ENTITY xxe SYSTEM "file:///etc/passwd"> ]>
<hibernate-generic>
  <object class="Page"><id name="id">1</id><property name="title">&xxe;</property><property name="contentStatus">current</property></object>
</hibernate-generic>"#;
    let xxe_file = write_temp(&build_zip(&[("entities.xml", xxe_xml.as_bytes())]));
    assert_eq!(
      decoder
        .decode_path_as(xxe_file.path(), Some(WorkspaceImportFormat::ConfluenceZip))
        .expect_err("XXE DOCTYPE must fail closed")
        .code,
      WorkspaceImportDiagnosticCode::MixWorkspaceImportArchiveInvalid
    );

    // 2. XML custom entity in text AND in attribute
    for payload in [
      r#"<hibernate-generic><object class="Page"><id name="id">1</id><property name="title">&lol;</property><property name="contentStatus">current</property></object></hibernate-generic>"#,
      r#"<hibernate-generic><object class="&xxe;"><id name="id">1</id></object></hibernate-generic>"#,
    ] {
      let f = write_temp(&build_zip(&[("entities.xml", payload.as_bytes())]));
      assert_eq!(
        decoder
          .decode_path_as(f.path(), Some(WorkspaceImportFormat::ConfluenceZip))
          .expect_err("custom entity must fail closed")
          .code,
        WorkspaceImportDiagnosticCode::MixWorkspaceImportArchiveInvalid
      );
    }

    // 3. Raw NUL byte in XML and HTML
    let nul_xml = write_temp(&build_zip(&[(
      "entities.xml",
      b"<hibernate-generic><object class=\"Page\"><id name=\"id\">1</id><property name=\"title\">a\0b</property><property name=\"contentStatus\">current</property></object></hibernate-generic>",
    )]));
    assert_eq!(
      decoder
        .decode_path_as(nul_xml.path(), Some(WorkspaceImportFormat::ConfluenceZip))
        .expect_err("XML NUL byte must fail closed")
        .code,
      WorkspaceImportDiagnosticCode::MixWorkspaceImportArchiveInvalid
    );
    let nul_html = write_temp(&build_zip(&[
      (
        "index.html",
        b"<!DOCTYPE html><html><body><a href=\"P.html\">P</a></body></html>",
      ),
      ("P.html", b"<!DOCTYPE html><html><body>a\0b</body></html>"),
    ]));
    assert_eq!(
      decoder
        .decode_path_as(nul_html.path(), Some(WorkspaceImportFormat::ConfluenceZip))
        .expect_err("HTML NUL byte must fail closed")
        .code,
      WorkspaceImportDiagnosticCode::MixWorkspaceImportDocumentInvalid
    );

    // 4. Truncated unclosed XML at EOF
    let truncated_xml = write_temp(&build_zip(&[(
      "entities.xml",
      b"<hibernate-generic><object class=\"Page\"><id name=\"id\">1</id><property name=\"contentStatus\">current</property></object>",
    )]));
    assert_eq!(
      decoder
        .decode_path_as(truncated_xml.path(), Some(WorkspaceImportFormat::ConfluenceZip))
        .expect_err("truncated XML must fail closed")
        .code,
      WorkspaceImportDiagnosticCode::MixWorkspaceImportArchiveInvalid
    );

    // 5. XML & inner CDATA nesting > 100 and inner CDATA DOCTYPE
    let mut deep_xml = String::from("<?xml version=\"1.0\"?><hibernate-generic>");
    for _ in 0..105 {
      deep_xml.push_str("<x>");
    }
    for _ in 0..105 {
      deep_xml.push_str("</x>");
    }
    deep_xml.push_str("</hibernate-generic>");
    let deep_xml_file = write_temp(&build_zip(&[("entities.xml", deep_xml.as_bytes())]));
    assert_eq!(
      decoder
        .decode_path_as(deep_xml_file.path(), Some(WorkspaceImportFormat::ConfluenceZip))
        .expect_err("deep XML nesting > 100 must fail closed")
        .code,
      WorkspaceImportDiagnosticCode::MixWorkspaceImportArchiveInvalid
    );

    let cdata_doctype_xml = r#"<hibernate-generic>
      <object class="Page"><id name="id">1</id><property name="title">T</property><property name="contentStatus">current</property></object>
      <object class="BodyContent"><id name="id">2</id><property name="content" class="Page"><id name="id">1</id></property><property name="bodyType">2</property><property name="body"><![CDATA[<!DOCTYPE foo><p>hi</p>]]></property></object>
    </hibernate-generic>"#;
    let cdata_doctype_file = write_temp(&build_zip(&[("entities.xml", cdata_doctype_xml.as_bytes())]));
    assert_eq!(
      decoder
        .decode_path_as(cdata_doctype_file.path(), Some(WorkspaceImportFormat::ConfluenceZip))
        .expect_err("CDATA DOCTYPE must fail closed")
        .code,
      WorkspaceImportDiagnosticCode::MixWorkspaceImportArchiveInvalid
    );

    // 6. HTML DOCTYPE internal subset & nesting > 100
    let xxe_html_file = write_temp(&build_zip(&[
      (
        "index.html",
        b"<!DOCTYPE html [ <!ENTITY xxe SYSTEM \"file:///etc/passwd\"> ]><html><body></body></html>",
      ),
      ("Page_1.html", b"<!DOCTYPE html><html><body><p>ok</p></body></html>"),
    ]));
    assert_eq!(
      decoder
        .decode_path_as(xxe_html_file.path(), Some(WorkspaceImportFormat::ConfluenceZip))
        .expect_err("HTML DOCTYPE internal subset must fail closed")
        .code,
      WorkspaceImportDiagnosticCode::MixWorkspaceImportArchiveInvalid
    );

    let mut deep_html = String::from("<!DOCTYPE html><html><body>");
    for _ in 0..105 {
      deep_html.push_str("<div>");
    }
    deep_html.push_str("deep");
    for _ in 0..105 {
      deep_html.push_str("</div>");
    }
    deep_html.push_str("</body></html>");
    let deep_html_file = write_temp(&build_zip(&[
      (
        "index.html",
        b"<!DOCTYPE html><html><body><ul><li><a href=\"Page_1.html\">P</a></li></ul></body></html>",
      ),
      ("Page_1.html", deep_html.as_bytes()),
    ]));
    assert_eq!(
      decoder
        .decode_path_as(deep_html_file.path(), Some(WorkspaceImportFormat::ConfluenceZip))
        .expect_err("deep HTML nesting > 100 must fail closed")
        .code,
      WorkspaceImportDiagnosticCode::MixWorkspaceImportArchiveInvalid
    );

    // 7. Depth-2 nested ZIP and tight body/asset limits fail closed
    let lvl2 = build_zip(&[("index.html", b"<!DOCTYPE html><html></html>"), ("P.html", b"<p>a</p>")]);
    let lvl1 = build_zip(&[("inner.zip", &lvl2)]);
    let lvl0 = build_zip(&[("outer.zip", &lvl1)]);
    let depth2_file = write_temp(&lvl0);
    assert_eq!(
      decoder
        .decode_path_as(depth2_file.path(), Some(WorkspaceImportFormat::ConfluenceZip))
        .expect_err("depth-2 Confluence ZIP must fail closed")
        .code,
      WorkspaceImportDiagnosticCode::MixWorkspaceImportArchiveInvalid
    );

    let tight = WorkspaceDecoder::new(WorkspaceImportLimits {
      max_document_bytes: 32,
      max_assets: 1,
      ..WorkspaceImportLimits::default()
    });
    let big_body = write_temp(&build_zip(&[(
      "entities.xml",
      format!(
        "<hibernate-generic><object class=\"Page\"><id name=\"id\">1</id><property name=\"title\">T</property><property name=\"contentStatus\">current</property></object><object class=\"BodyContent\"><id name=\"id\">2</id><property name=\"content\" class=\"Page\"><id name=\"id\">1</id></property><property name=\"bodyType\">2</property><property name=\"body\">{}</property></object></hibernate-generic>",
        "a".repeat(128)
      )
      .as_bytes(),
    )]));
    assert_eq!(
      tight
        .decode_path_as(big_body.path(), Some(WorkspaceImportFormat::ConfluenceZip))
        .expect_err("oversized XML body must fail closed")
        .code,
      WorkspaceImportDiagnosticCode::MixWorkspaceImportDocumentInvalid
    );
  }
}
