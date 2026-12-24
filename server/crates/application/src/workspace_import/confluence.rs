// SPDX-License-Identifier: AGPL-3.0-or-later
//! Redacted deterministic preview & materialization planner for Confluence
//! Space ZIP imports (HTML and XML storage exports).
//!
//! Raw archive paths, page titles, folder names, labels, and prepared Yjs
//! updates are excluded from persisted preview JSON (`#[serde(skip)]`) and
//! covered by SHA-256 content/metadata digests so `plan_fingerprint` remains
//! deterministic without leaking workspace content into the preview ledger.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use myoxus_domain::entities::DocKind;
use myoxus_domain::workspace_import::WorkspaceImportRecord;
use myoxus_domain::workspace_tags::{WorkspaceTag, WorkspaceTagColorRole};
use myoxus_workspace_import::{
  DecodedDocumentContent, DecodedWorkspace, DecodedWorkspaceTag, WorkspaceImportDiagnostic,
  WorkspaceImportDiagnosticCode, WorkspaceImportDiagnosticSeverity, WorkspaceImportLimits,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::confluence_body::{
  ConfluenceAssetTarget, ConfluenceBodyFormat, ConfluenceConversionIndex, ConfluencePageBodyMeta, ConfluencePageTarget,
  convert_confluence_body_with_index,
};
use super::target_id;
use crate::organizer::{ImportOrganizerDocLinkSpec, ImportOrganizerFolderSpec, ImportOrganizerPlacementInput};

const MAX_CONFLUENCE_FOLDER_NAME_CHARS: usize = 120;
const MAX_CONFLUENCE_PREVIEW_DIAGNOSTICS: usize = 100;

/// Deterministic, redacted plan for one Confluence page or blog post.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfluenceDocumentPlan {
  #[serde(skip)]
  pub(crate) source_id: String,
  pub target_document_id: Uuid,
  #[serde(skip)]
  pub(crate) display_title: String,
  pub parent_document_id: Option<Uuid>,
  pub organizer_folder_id: Option<Uuid>,
  pub doc_kind: DocKind,
  #[serde(skip)]
  pub(crate) order: String,
  pub created_at_ms: Option<i64>,
  #[serde(skip)]
  pub(crate) tags: Vec<String>,
  pub tag_hashes: Vec<String>,
  pub prepared_content_hash: String,
  /// Target blob keys referenced by this document (used during Apply to
  /// rebuild `myoxus:attachment` sizes only when SVG sanitization changes byte length).
  #[serde(skip)]
  pub(crate) referenced_asset_keys: Vec<String>,
  /// Rebuilt deterministically during Apply; omitted from persisted previews.
  #[serde(skip)]
  pub(crate) prepared_yjs: Vec<u8>,
}

impl PartialEq for ConfluenceDocumentPlan {
  fn eq(&self, other: &Self) -> bool {
    self.target_document_id == other.target_document_id
      && self.parent_document_id == other.parent_document_id
      && self.organizer_folder_id == other.organizer_folder_id
      && self.doc_kind == other.doc_kind
      && self.created_at_ms == other.created_at_ms
      && self.tag_hashes == other.tag_hashes
      && self.prepared_content_hash == other.prepared_content_hash
  }
}

impl Eq for ConfluenceDocumentPlan {}

/// Deterministic, redacted plan for one Confluence space attachment.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfluenceAssetPlan {
  #[serde(skip)]
  pub(crate) source_path: String,
  #[serde(skip)]
  pub(crate) alias_keys: Vec<String>,
  pub target_asset_id: Uuid,
  pub size_bytes: u64,
  pub content_hash: String,
  pub source_path_hash: String,
}

impl PartialEq for ConfluenceAssetPlan {
  fn eq(&self, other: &Self) -> bool {
    self.target_asset_id == other.target_asset_id
      && self.size_bytes == other.size_bytes
      && self.content_hash == other.content_hash
      && self.source_path_hash == other.source_path_hash
  }
}

impl Eq for ConfluenceAssetPlan {}

/// Deterministic, redacted Organizer folder representing a Confluence parent page.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfluenceFolderPlan {
  pub target_folder_id: Uuid,
  pub parent_folder_id: Option<Uuid>,
  #[serde(skip)]
  pub(crate) name: String,
  pub name_hash: String,
}

impl PartialEq for ConfluenceFolderPlan {
  fn eq(&self, other: &Self) -> bool {
    self.target_folder_id == other.target_folder_id
      && self.parent_folder_id == other.parent_folder_id
      && self.name_hash == other.name_hash
  }
}

impl Eq for ConfluenceFolderPlan {}

/// Complete redacted target plan for a Confluence Space ZIP import.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfluenceWorkspacePlan {
  pub documents: Vec<ConfluenceDocumentPlan>,
  pub assets: Vec<ConfluenceAssetPlan>,
  pub folders: Vec<ConfluenceFolderPlan>,
  pub root_overview_doc_id: Option<Uuid>,
  #[serde(default)]
  pub diagnostics: Vec<WorkspaceImportDiagnostic>,
  #[serde(skip)]
  pub(crate) labels: Vec<DecodedWorkspaceTag>,
}

impl PartialEq for ConfluenceWorkspacePlan {
  fn eq(&self, other: &Self) -> bool {
    self.documents == other.documents
      && self.assets == other.assets
      && self.folders == other.folders
      && self.root_overview_doc_id == other.root_overview_doc_id
      && self.diagnostics == other.diagnostics
  }
}

impl Eq for ConfluenceWorkspacePlan {}

/// Build the deterministic Confluence workspace plan shared by Preview and Apply.
pub(super) fn plan_confluence_workspace(
  record: &WorkspaceImportRecord,
  decoded: &DecodedWorkspace,
  limits: WorkspaceImportLimits,
) -> Result<ConfluenceWorkspacePlan, WorkspaceImportDiagnostic> {
  let mut diagnostics = Vec::new();
  let mut informational_count = 0_usize;
  let mut omitted_informational_count = 0_usize;

  // 1. Metadata-only deduplicated asset plans (zero binary bytes in RAM).
  let assets: Vec<ConfluenceAssetPlan> = decoded
    .assets
    .iter()
    .map(|asset| {
      let mut path_hasher = Sha256::new();
      path_hasher.update(asset.source_key.as_bytes());
      let mut sorted_aliases = asset.alias_keys.clone();
      sorted_aliases.sort();
      for alias in &sorted_aliases {
        path_hasher.update([0]);
        path_hasher.update(alias.as_bytes());
      }
      ConfluenceAssetPlan {
        source_path: asset.source_key.clone(),
        alias_keys: asset.alias_keys.clone(),
        target_asset_id: target_id(record.id, "asset-blob", &asset.content_hash),
        size_bytes: asset.size_bytes,
        content_hash: asset.content_hash.clone(),
        source_path_hash: hex::encode(path_hasher.finalize()),
      }
    })
    .collect();

  let asset_targets: Vec<ConfluenceAssetTarget> = assets
    .iter()
    .map(|asset| ConfluenceAssetTarget {
      source_key: asset.source_path.clone(),
      target_blob_key: asset.target_asset_id.to_string(),
      alias_keys: asset.alias_keys.clone(),
      size_bytes: asset.size_bytes,
    })
    .collect();
  let blob_key_by_source_key: HashMap<String, String> = asset_targets
    .iter()
    .map(|target| (target.source_key.clone(), target.target_blob_key.clone()))
    .collect();

  // 2. Deterministic document IDs, homepage identification, and lookup table.
  let doc_ids: HashMap<&str, Uuid> = decoded
    .documents
    .iter()
    .map(|doc| (doc.source_id.as_str(), target_id(record.id, "document", &doc.source_id)))
    .collect();
  let homepage_source_id = decoded
    .homepage_source_id
    .as_deref()
    .filter(|home| doc_ids.contains_key(*home));
  let root_overview_doc_id = homepage_source_id.and_then(|home| doc_ids.get(home).copied());

  let page_targets: Vec<ConfluencePageTarget> = decoded
    .documents
    .iter()
    .map(|doc| ConfluencePageTarget {
      source_id: doc.source_id.clone(),
      target_doc_id: doc_ids[doc.source_id.as_str()].to_string(),
      title: doc.title.clone(),
      parent_source_id: doc.parent_source_id.clone(),
    })
    .collect();

  // 3. Normalize Confluence labels cleanly for `workspace_tags::transfer::plan_import`.
  let (labels, label_id_by_lower, dropped_invalid_labels) = build_normalized_confluence_labels(decoded);
  if dropped_invalid_labels > 0 {
    push_bounded_diagnostic(
      &mut diagnostics,
      &mut informational_count,
      &mut omitted_informational_count,
      WorkspaceImportDiagnostic::informational(
        WorkspaceImportDiagnosticCode::MixWorkspaceImportVaultContentNormalized,
        format!("{dropped_invalid_labels} Confluence label(s) could not be normalized and were omitted"),
      ),
    );
  }

  // 4. Plan Organizer folder hierarchy mirroring Confluence's page tree.
  //    The Space homepage maps to the workspace root overview (`folder_id = NULL`),
  //    so its direct children live at root; every non-homepage page with at least
  //    one non-homepage child page owns a topologically ordered Organizer folder.
  let (folders, folder_id_by_source) = build_confluence_folder_hierarchy(record.id, decoded, homepage_source_id);

  // Prebuild lookup maps once in O(P + A) instead of per page.
  let conversion_index = ConfluenceConversionIndex::new(page_targets, asset_targets);

  // 5. Convert every Confluence page/blog body into Virgultum Yjs.
  let mut documents = Vec::with_capacity(decoded.documents.len());
  let mut total_blocks = 0_usize;

  for doc in &decoded.documents {
    let target_document_id = doc_ids[doc.source_id.as_str()];
    let (format, raw_bytes) = match &doc.content {
      DecodedDocumentContent::ConfluenceXhtmlUtf8(bytes) => (ConfluenceBodyFormat::XhtmlStorage, bytes.as_slice()),
      DecodedDocumentContent::HtmlUtf8(bytes) => (ConfluenceBodyFormat::HtmlExport, bytes.as_slice()),
      _ => {
        return Err(WorkspaceImportDiagnostic::blocking(
          WorkspaceImportDiagnosticCode::MixWorkspaceImportDocumentInvalid,
          "Confluence workspace archive contained an unexpected document content type",
        ));
      }
    };
    let source_text = std::str::from_utf8(raw_bytes).map_err(|_| {
      WorkspaceImportDiagnostic::blocking(
        WorkspaceImportDiagnosticCode::MixWorkspaceImportDocumentInvalid,
        "Confluence document is not valid UTF-8",
      )
    })?;

    let conversion = convert_confluence_body_with_index(
      source_text,
      &ConfluencePageBodyMeta {
        source_id: &doc.source_id,
        title: &doc.title,
        parent_source_id: doc.parent_source_id.as_deref(),
        local_space_key: decoded.space_key.as_deref(),
        format,
      },
      &conversion_index,
    );
    total_blocks = total_blocks.saturating_add(conversion.block_count);
    for mut diag in conversion.diagnostics {
      if let Some(ctx) = diag.context.as_mut() {
        // Never leak raw archive filenames (e.g. HTML page names) into persisted
        // preview JSON; bind diagnostics to the deterministic target document UUID.
        ctx.source_document_id = Some(target_document_id.to_string());
        ctx.source_path = None;
      }
      push_bounded_diagnostic(
        &mut diagnostics,
        &mut informational_count,
        &mut omitted_informational_count,
        diag,
      );
    }

    let doc_kind = if homepage_source_id == Some(doc.source_id.as_str()) {
      DocKind::Overview
    } else {
      DocKind::Content
    };
    let parent_document_id = doc
      .parent_source_id
      .as_deref()
      .and_then(|parent| doc_ids.get(parent).copied());
    let organizer_folder_id = if doc_kind == DocKind::Overview {
      None
    } else {
      doc
        .parent_source_id
        .as_deref()
        .and_then(|parent| folder_id_by_source.get(parent).copied())
    };

    let mut tag_id_set: BTreeSet<String> = BTreeSet::new();
    for raw_tag in &doc.tags {
      let key = raw_tag.trim().to_lowercase();
      if let Some(tag_id) = label_id_by_lower.get(&key) {
        tag_id_set.insert(tag_id.clone());
      }
    }
    let tag_ids: Vec<String> = tag_id_set.into_iter().collect();
    let tag_hashes = tag_ids.iter().map(|id| sha256_hex(id.as_bytes())).collect();

    let prepared_content_hash = deterministic_confluence_page_hash(
      &doc.source_id,
      &doc.title,
      doc_kind,
      &doc.order,
      raw_bytes,
      &conversion.referenced_asset_keys,
      conversion.rewritten_internal_links,
      conversion.block_count,
    );

    let referenced_asset_keys: Vec<String> = conversion
      .referenced_asset_keys
      .iter()
      .filter_map(|source_key| blob_key_by_source_key.get(source_key.as_str()).cloned())
      .collect();

    documents.push(ConfluenceDocumentPlan {
      source_id: doc.source_id.clone(),
      target_document_id,
      display_title: doc.title.clone(),
      parent_document_id,
      organizer_folder_id,
      doc_kind,
      order: doc.order.clone(),
      created_at_ms: doc.created_at_ms,
      tags: tag_ids,
      tag_hashes,
      prepared_content_hash,
      referenced_asset_keys,
      prepared_yjs: conversion.update,
    });
  }

  if omitted_informational_count > 0 {
    diagnostics.push(WorkspaceImportDiagnostic::informational(
      WorkspaceImportDiagnosticCode::MixWorkspaceImportVaultContentNormalized,
      format!(
        "{omitted_informational_count} additional Confluence content normalization diagnostic(s) omitted from preview summary"
      ),
    ));
  }

  if total_blocks > limits.max_blocks {
    diagnostics.push(WorkspaceImportDiagnostic::blocking(
      WorkspaceImportDiagnosticCode::MixWorkspaceImportUploadLimit,
      "Confluence space import exceeds the configured total block limit",
    ));
  }

  Ok(ConfluenceWorkspacePlan {
    documents,
    assets,
    folders,
    root_overview_doc_id,
    diagnostics,
    labels,
  })
}

/// Build an O(N) `ImportOrganizerPlacementInput` for `crate::organizer::project_import_placement`.
pub(super) fn build_organizer_placement_input(
  import_id: Uuid,
  plan: &ConfluenceWorkspacePlan,
) -> ImportOrganizerPlacementInput {
  let folders = plan
    .folders
    .iter()
    .map(|folder| ImportOrganizerFolderSpec {
      id: folder.target_folder_id.to_string(),
      parent_id: folder.parent_folder_id.map(|id| id.to_string()),
      name: folder.name.clone(),
      overview_doc_external_id: None,
    })
    .collect();
  let links = plan
    .documents
    .iter()
    .filter(|doc| doc.doc_kind == DocKind::Content)
    .filter_map(|doc| {
      let folder_id = doc.organizer_folder_id?;
      Some(ImportOrganizerDocLinkSpec {
        entry_id: target_id(import_id, "confluence-organizer-link", &doc.source_id).to_string(),
        folder_id: folder_id.to_string(),
        doc_external_id: doc.target_document_id.to_string(),
      })
    })
    .collect();
  ImportOrganizerPlacementInput {
    target_folder_id: None,
    folders,
    links,
    existing_folder_overview: None,
  }
}

/// Prebuilt O(N + M) lookup context shared across documents that need Yjs
/// re-conversion during Apply because SVG sanitization changed the persisted
/// byte length of a referenced attachment.
pub(super) struct ConfluenceRebuildContext<'a> {
  local_space_key: Option<&'a str>,
  decoded_by_source_id: HashMap<&'a str, &'a myoxus_workspace_import::DecodedDocument>,
  conversion_index: ConfluenceConversionIndex,
}

impl<'a> ConfluenceRebuildContext<'a> {
  pub(super) fn new(
    decoded: &'a DecodedWorkspace,
    plan: &'a ConfluenceWorkspacePlan,
    size_overrides: &HashMap<String, u64>,
  ) -> Self {
    let decoded_by_source_id: HashMap<&'a str, &'a myoxus_workspace_import::DecodedDocument> = decoded
      .documents
      .iter()
      .map(|doc| (doc.source_id.as_str(), doc))
      .collect();
    let page_targets: Vec<ConfluencePageTarget> = plan
      .documents
      .iter()
      .map(|entry| ConfluencePageTarget {
        source_id: entry.source_id.clone(),
        target_doc_id: entry.target_document_id.to_string(),
        title: entry.display_title.clone(),
        parent_source_id: decoded_by_source_id
          .get(entry.source_id.as_str())
          .and_then(|d| d.parent_source_id.clone()),
      })
      .collect();
    let asset_targets: Vec<ConfluenceAssetTarget> = plan
      .assets
      .iter()
      .map(|asset| {
        let blob_key = asset.target_asset_id.to_string();
        let size_bytes = size_overrides.get(&blob_key).copied().unwrap_or(asset.size_bytes);
        ConfluenceAssetTarget {
          source_key: asset.source_path.clone(),
          target_blob_key: blob_key,
          alias_keys: asset.alias_keys.clone(),
          size_bytes,
        }
      })
      .collect();
    let conversion_index = ConfluenceConversionIndex::new(page_targets, asset_targets);
    Self {
      local_space_key: decoded.space_key.as_deref(),
      decoded_by_source_id,
      conversion_index,
    }
  }

  /// Re-convert one Confluence document in O(1) context lookup time so
  /// `myoxus:attachment` `prop:size` matches `blobs.size`.
  pub(super) fn rebuild_document_yjs(
    &self,
    planned: &ConfluenceDocumentPlan,
  ) -> Result<Vec<u8>, WorkspaceImportDiagnostic> {
    let doc = self
      .decoded_by_source_id
      .get(planned.source_id.as_str())
      .copied()
      .ok_or_else(|| {
        WorkspaceImportDiagnostic::blocking(
          WorkspaceImportDiagnosticCode::MixWorkspaceImportDocumentInvalid,
          "Confluence document missing while updating sanitized attachment sizes",
        )
      })?;
    let (format, raw_bytes) = match &doc.content {
      DecodedDocumentContent::ConfluenceXhtmlUtf8(bytes) => (ConfluenceBodyFormat::XhtmlStorage, bytes.as_slice()),
      DecodedDocumentContent::HtmlUtf8(bytes) => (ConfluenceBodyFormat::HtmlExport, bytes.as_slice()),
      _ => {
        return Err(WorkspaceImportDiagnostic::blocking(
          WorkspaceImportDiagnosticCode::MixWorkspaceImportDocumentInvalid,
          "Confluence document has unexpected content type",
        ));
      }
    };
    let source_text = std::str::from_utf8(raw_bytes).map_err(|_| {
      WorkspaceImportDiagnostic::blocking(
        WorkspaceImportDiagnosticCode::MixWorkspaceImportDocumentInvalid,
        "Confluence document is not valid UTF-8",
      )
    })?;
    let conversion = convert_confluence_body_with_index(
      source_text,
      &ConfluencePageBodyMeta {
        source_id: &doc.source_id,
        title: &doc.title,
        parent_source_id: doc.parent_source_id.as_deref(),
        local_space_key: self.local_space_key,
        format,
      },
      &self.conversion_index,
    );
    Ok(conversion.update)
  }
}

fn push_bounded_diagnostic(
  diagnostics: &mut Vec<WorkspaceImportDiagnostic>,
  informational_count: &mut usize,
  omitted_informational_count: &mut usize,
  diag: WorkspaceImportDiagnostic,
) {
  if diag.severity == WorkspaceImportDiagnosticSeverity::Blocking {
    diagnostics.push(diag);
  } else if *informational_count < MAX_CONFLUENCE_PREVIEW_DIAGNOSTICS {
    *informational_count += 1;
    diagnostics.push(diag);
  } else {
    *omitted_informational_count = omitted_informational_count.saturating_add(1);
  }
}

fn build_normalized_confluence_labels(
  decoded: &DecodedWorkspace,
) -> (Vec<DecodedWorkspaceTag>, HashMap<String, String>, usize) {
  let mut by_norm_lower: BTreeMap<String, DecodedWorkspaceTag> = BTreeMap::new();
  let mut id_by_raw_lower: HashMap<String, String> = HashMap::new();
  let mut seen_raw_lower: HashSet<String> = HashSet::new();
  let mut dropped = 0_usize;

  let all_raw_names = decoded
    .workspace_tags
    .iter()
    .map(|t| t.name.as_str())
    .chain(decoded.documents.iter().flat_map(|d| d.tags.iter().map(String::as_str)));

  for raw in all_raw_names {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
      continue;
    }
    let raw_lower = trimmed.to_lowercase();
    if !seen_raw_lower.insert(raw_lower.clone()) {
      continue;
    }
    let Ok(normalized_name) = WorkspaceTag::normalize_name(trimmed) else {
      dropped = dropped.saturating_add(1);
      continue;
    };
    if WorkspaceTag::slug_base(&normalized_name).is_err() {
      dropped = dropped.saturating_add(1);
      continue;
    }
    let norm_lower = normalized_name.to_lowercase();
    let tag_id = by_norm_lower
      .entry(norm_lower.clone())
      .or_insert_with(|| DecodedWorkspaceTag {
        id: format!("confluence-label:{}", sha256_hex(norm_lower.as_bytes())),
        name: normalized_name,
        color_role: WorkspaceTagColorRole::Grey.as_str().to_string(),
        description: None,
        archived: false,
        archived_at: None,
      })
      .id
      .clone();
    id_by_raw_lower.insert(raw_lower, tag_id);
  }

  (by_norm_lower.into_values().collect(), id_by_raw_lower, dropped)
}

fn build_confluence_folder_hierarchy<'a>(
  import_id: Uuid,
  decoded: &'a DecodedWorkspace,
  homepage_source_id: Option<&str>,
) -> (Vec<ConfluenceFolderPlan>, HashMap<&'a str, Uuid>) {
  let doc_by_id: HashMap<&str, &myoxus_workspace_import::DecodedDocument> = decoded
    .documents
    .iter()
    .map(|doc| (doc.source_id.as_str(), doc))
    .collect();

  // Identify every non-homepage page that has at least one non-homepage child page.
  let mut folder_owners: HashSet<&str> = HashSet::new();
  for doc in &decoded.documents {
    if homepage_source_id == Some(doc.source_id.as_str()) {
      continue;
    }
    if let Some(parent_id) = doc.parent_source_id.as_deref()
      && homepage_source_id != Some(parent_id)
      && doc_by_id.contains_key(parent_id)
    {
      folder_owners.insert(parent_id);
    }
  }

  if folder_owners.is_empty() {
    return (Vec::new(), HashMap::new());
  }

  // Ensure every non-homepage ancestor of a folder owner also has a folder so
  // nested folder parent chains are never broken (O(N): stops at already-inserted ancestors).
  let initial_owners: Vec<&str> = folder_owners.iter().copied().collect();
  for owner in initial_owners {
    let mut current = doc_by_id.get(owner).and_then(|doc| doc.parent_source_id.as_deref());
    let mut guard = 0_usize;
    while let Some(ancestor) = current {
      guard += 1;
      if guard > decoded.documents.len() || homepage_source_id == Some(ancestor) {
        break;
      }
      if !doc_by_id.contains_key(ancestor) || !folder_owners.insert(ancestor) {
        break;
      }
      current = doc_by_id.get(ancestor).and_then(|doc| doc.parent_source_id.as_deref());
    }
  }

  let folder_id_by_source: HashMap<&str, Uuid> = folder_owners
    .iter()
    .map(|&source_id| (source_id, target_id(import_id, "confluence-folder", source_id)))
    .collect();

  // Compute tree depth in O(N) via memoization for topological parent-before-child ordering.
  let mut depth_memo: HashMap<&str, usize> = HashMap::with_capacity(folder_owners.len());
  let mut chain: Vec<&str> = Vec::new();
  for &source_id in &folder_owners {
    if depth_memo.contains_key(source_id) {
      continue;
    }
    chain.clear();
    let mut cur = source_id;
    let base_depth = loop {
      if let Some(&known) = depth_memo.get(cur) {
        break known;
      }
      if chain.len() >= folder_owners.len() {
        break 0;
      }
      chain.push(cur);
      let next = doc_by_id
        .get(cur)
        .and_then(|doc| doc.parent_source_id.as_deref())
        .filter(|parent| folder_id_by_source.contains_key(*parent));
      match next {
        Some(parent) => cur = parent,
        None => break 0,
      }
    };
    let mut d = base_depth;
    for &node in chain.iter().rev() {
      let node_depth = if Some(node) == doc_by_id.get(node).and_then(|doc| doc.parent_source_id.as_deref()) {
        0
      } else if doc_by_id
        .get(node)
        .and_then(|doc| doc.parent_source_id.as_deref())
        .is_some_and(|parent| folder_id_by_source.contains_key(parent))
      {
        d.saturating_add(1)
      } else {
        0
      };
      depth_memo.insert(node, node_depth);
      d = node_depth;
    }
  }

  let mut ranked: Vec<(usize, &str, &str)> = folder_owners
    .iter()
    .map(|&source_id| {
      let depth = depth_memo.get(source_id).copied().unwrap_or(0);
      let order = doc_by_id.get(source_id).map_or("", |d| d.order.as_str());
      (depth, order, source_id)
    })
    .collect();
  ranked.sort_by(|left, right| {
    left
      .0
      .cmp(&right.0)
      .then_with(|| left.1.cmp(right.1))
      .then_with(|| left.2.cmp(right.2))
  });

  let folders = ranked
    .into_iter()
    .map(|(_, _, source_id)| {
      let doc = doc_by_id[source_id];
      let parent_folder_id = doc
        .parent_source_id
        .as_deref()
        .and_then(|parent| folder_id_by_source.get(parent).copied());
      let name = sanitize_confluence_folder_name(&doc.title);
      let mut hasher = Sha256::new();
      hasher.update(source_id.as_bytes());
      hasher.update([0]);
      hasher.update(name.as_bytes());
      ConfluenceFolderPlan {
        target_folder_id: folder_id_by_source[source_id],
        parent_folder_id,
        name,
        name_hash: hex::encode(hasher.finalize()),
      }
    })
    .collect();

  (folders, folder_id_by_source)
}

fn sanitize_confluence_folder_name(raw: &str) -> String {
  let cleaned: String = raw
    .chars()
    .filter(|ch| !ch.is_control())
    .map(|ch| if ch == '/' || ch == '\\' { ' ' } else { ch })
    .collect();
  let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
  let truncated: String = collapsed.chars().take(MAX_CONFLUENCE_FOLDER_NAME_CHARS).collect();
  let final_name = truncated.trim();
  if final_name.is_empty() {
    "Untitled folder".to_string()
  } else {
    final_name.to_string()
  }
}

#[allow(clippy::too_many_arguments)]
fn deterministic_confluence_page_hash(
  source_id: &str,
  display_title: &str,
  doc_kind: DocKind,
  order: &str,
  raw_source: &[u8],
  referenced_assets: &[String],
  rewritten_internal_links: usize,
  block_count: usize,
) -> String {
  let mut hasher = Sha256::new();
  hasher.update(source_id.as_bytes());
  hasher.update([0]);
  hasher.update(display_title.as_bytes());
  hasher.update([0]);
  hasher.update(doc_kind.as_str().as_bytes());
  hasher.update([0]);
  hasher.update(order.as_bytes());
  hasher.update([0]);
  hasher.update(raw_source);
  hasher.update([0]);
  for key in referenced_assets {
    hasher.update(key.as_bytes());
    hasher.update([0]);
  }
  hasher.update((rewritten_internal_links as u64).to_le_bytes());
  hasher.update((block_count as u64).to_le_bytes());
  hex::encode(hasher.finalize())
}

fn sha256_hex(bytes: &[u8]) -> String {
  hex::encode(Sha256::digest(bytes))
}

#[cfg(test)]
mod tests {
  use std::path::Path;

  use chrono::Utc;
  use myoxus_domain::workspace_import::{
    WorkspaceImportPlacementMode, WorkspaceImportStatus, WorkspaceImportTargetMode,
  };
  use myoxus_workspace_import::{DecodedDocument, DecodedOmittedObjectCounts, WorkspaceDecoder, WorkspaceImportFormat};

  use super::*;

  fn dummy_record() -> WorkspaceImportRecord {
    let now = Utc::now();
    let id = Uuid::parse_str("00000000-0000-4000-8000-000000000042").unwrap();
    WorkspaceImportRecord {
      id,
      actor_id: Uuid::parse_str("00000000-0000-4000-8000-000000000001").unwrap(),
      status: WorkspaceImportStatus::Staged,
      selected_format: "confluence_zip".to_string(),
      target_mode: WorkspaceImportTargetMode::NewWorkspace,
      target_workspace_id: None,
      target_folder_id: None,
      placement_mode: WorkspaceImportPlacementMode::NewSubfolder,
      staging_object_key: format!("workspace-import/test/{id}"),
      source_hash: "a".repeat(64),
      source_size_bytes: 1024,
      config_fingerprint: "b".repeat(64),
      queued_operation: None,
      progress_stage: None,
      progress_current: 0,
      progress_total: 0,
      cancel_requested: false,
      preview: None,
      error_code: None,
      error_message: None,
      created_at: now,
      updated_at: now,
      expires_at: now,
    }
  }

  #[test]
  fn html_and_xml_confluence_plans_are_deterministic_strictly_redacted_and_map_homepage_overview() {
    let fixtures_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../workspace_import/tests/fixtures");
    let decoder = WorkspaceDecoder::new(WorkspaceImportLimits::default());
    let record = dummy_record();

    for (fixture_name, expected_folder_name, forbidden_title) in [
      (
        "confluence-space-html-valid.zip",
        "Architecture Overview",
        "Engineering Home",
      ),
      ("confluence-space-xml-valid.zip", "Incident Runbook", "Operations Home"),
    ] {
      let decoded = decoder
        .decode_path_as(
          fixtures_dir.join(fixture_name),
          Some(WorkspaceImportFormat::ConfluenceZip),
        )
        .expect("decode fixture");

      let plan1 = plan_confluence_workspace(&record, &decoded, WorkspaceImportLimits::default())
        .expect("plan confluence workspace #1");
      let plan2 = plan_confluence_workspace(&record, &decoded, WorkspaceImportLimits::default())
        .expect("plan confluence workspace #2");
      assert_eq!(plan1, plan2, "{fixture_name}: plan must be deterministic");

      // Homepage maps explicitly to DocKind::Overview and `root_overview_doc_id`.
      let root_ov = plan1.root_overview_doc_id.expect("declared homepage overview");
      let ov_doc = plan1
        .documents
        .iter()
        .find(|d| d.target_document_id == root_ov)
        .expect("overview doc in plan");
      assert_eq!(ov_doc.doc_kind, DocKind::Overview);
      assert_eq!(ov_doc.organizer_folder_id, None);
      assert_eq!(
        plan1
          .documents
          .iter()
          .filter(|d| d.doc_kind == DocKind::Overview)
          .count(),
        1
      );

      // Canonical `tag.grey` color role prevents spurious normalization diagnostics.
      assert!(
        plan1
          .labels
          .iter()
          .all(|label| label.color_role == WorkspaceTagColorRole::Grey.as_str())
      );

      // Organizer folder mirrors the nested parent page cleanly.
      assert_eq!(plan1.folders.len(), 1);
      assert_eq!(plan1.folders[0].name, expected_folder_name);
      assert_eq!(plan1.folders[0].parent_folder_id, None);
      assert!(
        plan1
          .documents
          .iter()
          .any(|d| d.organizer_folder_id == Some(plan1.folders[0].target_folder_id))
      );

      // Serialized persisted preview JSON must NEVER leak raw titles, paths, or label names.
      let serialized = serde_json::to_string(&plan1).expect("serialize plan");
      assert!(!serialized.contains(forbidden_title));
      assert!(!serialized.contains(expected_folder_name));
      assert!(!serialized.contains("Architecture-Overview_1002.html"));
      assert!(!serialized.contains("attachments/"));
      assert!(!serialized.contains("preparedYjs"));
    }
  }

  #[test]
  fn unicode_labels_homepage_parent_orphan_guard_and_diagnostic_cap_behave_cleanly() {
    let record = dummy_record();
    // Build a synthetic space with:
    // - a non-root homepage whose parent has NO other children (must NOT create an empty orphan folder!)
    // - Unicode case-variant labels (`Überblick` / `überblick`) + repeated invalid label (`!!!`)
    // - 115 unsupported macros to verify bounded preview diagnostic cap (`<= 100` + 1 overflow summary).
    let mut noisy_body = String::new();
    for idx in 0..115 {
      noisy_body.push_str(&format!(
        r#"<ac:structured-macro ac:name="vendor-widget-{idx}"><ac:rich-text-body><p>w{idx}</p></ac:rich-text-body></ac:structured-macro>"#
      ));
    }
    let decoded = DecodedWorkspace {
      format: WorkspaceImportFormat::ConfluenceZip,
      title: "Edge Space".to_string(),
      space_key: Some("EDGE".to_string()),
      homepage_source_id: Some("2".to_string()),
      documents: vec![
        DecodedDocument {
          source_id: "1".to_string(),
          title: "Parent Of Homepage".to_string(),
          mode: "page".to_string(),
          parent_source_id: None,
          order: "0001".to_string(),
          created_at_ms: None,
          is_trashed: false,
          tags: vec!["Überblick".to_string(), "!!!".to_string()],
          content: DecodedDocumentContent::ConfluenceXhtmlUtf8(b"<p>Parent</p>".to_vec()),
        },
        DecodedDocument {
          source_id: "2".to_string(),
          title: "Nested Homepage".to_string(),
          mode: "page".to_string(),
          parent_source_id: Some("1".to_string()),
          order: "0002".to_string(),
          created_at_ms: None,
          is_trashed: false,
          tags: vec!["überblick".to_string(), "!!!".to_string()],
          content: DecodedDocumentContent::ConfluenceXhtmlUtf8(noisy_body.into_bytes()),
        },
      ],
      assets: Vec::new(),
      directories: Vec::new(),
      workspace_tags: vec![DecodedWorkspaceTag {
        id: "raw-invalid".to_string(),
        name: "!!!".to_string(),
        color_role: "tag.grey".to_string(),
        description: None,
        archived: false,
        archived_at: None,
      }],
      omitted_counts: DecodedOmittedObjectCounts::default(),
      diagnostics: Vec::new(),
      unwrapped_root_dir: None,
    };

    let plan = plan_confluence_workspace(&record, &decoded, WorkspaceImportLimits::default()).expect("plan edge space");
    assert!(
      plan.folders.is_empty(),
      "parent whose only child is the Space homepage must not create an empty orphan folder"
    );
    assert_eq!(plan.labels.len(), 1, "Unicode case variants must fold into one label");
    assert_eq!(plan.labels[0].color_role, WorkspaceTagColorRole::Grey.as_str());
    assert!(
      plan
        .diagnostics
        .iter()
        .any(|d| d.message.starts_with("1 Confluence label(s) could not be normalized")),
      "repeated invalid label must be counted once: {:?}",
      plan.diagnostics
    );
    assert_eq!(
      plan.diagnostics.len(),
      MAX_CONFLUENCE_PREVIEW_DIAGNOSTICS + 1,
      "informational diagnostics must be capped to {MAX_CONFLUENCE_PREVIEW_DIAGNOSTICS} + 1 overflow summary"
    );
    assert!(
      plan
        .diagnostics
        .last()
        .unwrap()
        .message
        .contains("16 additional Confluence content normalization diagnostic(s) omitted")
    );
  }
}
