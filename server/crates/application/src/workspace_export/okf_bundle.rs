// SPDX-License-Identifier: AGPL-3.0-or-later
//! Server-side Open Knowledge Format (OKF) v0.3 `.okf.zip` bundle export and
//! preview service.
//!
//! Produces pure OKF v0.3 archives (strictly without `myoxus-export-report.json`
//! inside the ZIP):
//! - Root `index.md` (`okf_version: "0.3"` + `x-myoxus-*` + optional root
//!   `doc_kind = 'overview'` prose + generated child list).
//! - Subfolder `<dir>/index.md` (strictly no frontmatter `E004` + optional
//!   folder `doc_kind = 'overview'` prose + generated child list).
//! - Concept `.md` files with OKF v0.3 + `x-myoxus-*` frontmatter,
//!   `MarkdownFootnotePolicy::Okf`, bundle-relative internal links, and
//!   `myoxus://{ws}/{external_id}` links for authorized out-of-scope docs.
//! - Optional root `log.md` (strictly no frontmatter `E006`, newest date first).
//! - Referenced assets only under `assets/...`.
//! - Self-checked against `myoxus_okf::validate_bundle` to populate preview and
//!   response-header summaries.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use chrono::Utc;
use myoxus_domain::entities::DocumentOkfStatus;
use myoxus_domain::repositories::DocumentVersionRepository;
use myoxus_domain::workspace_tags::WorkspaceTagRepository;
use myoxus_okf::{
  IndexEntry, OkfBundleFile, OkfBundleInput, OkfValidationReport, RootIndexInput, Severity, SubfolderIndexInput,
  is_vendor_key, relative_path, render_root_index, render_subfolder_index, rewrite_okf_path_fields, slugify,
  validate_bundle,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use uuid::Uuid;

use super::archive::{FinishedZipTempFile, StreamingZipBuilder};
use super::capture::{BlobLoadPolicy, CapturedWorkspaceExport, WorkspaceExportCapture};
use super::paths::{
  OkfDocPathInput, OkfPlannedLayout, OkfTextDocPathInput, plan_okf_bundle_paths, plan_okf_text_doc_paths,
};
use super::{ExportScope, WorkspaceExportError};
use crate::auth::AuthStore;
use crate::doc::DocService;
use crate::document_metadata::DocumentMetadataService;
use crate::document_metadata::okf::{
  OkfBundleProjectionOptions, OkfReadContext, enrich_sources, imported_declarations_from_meta, project_for_bundle,
};
use crate::markdown::{
  AuthorizedMarkdownBatchDocument, AuthorizedMarkdownDocument, MarkdownBatchReferenceInventory,
  MarkdownProjectionPolicy, MarkdownReferenceLookup, project_document_in_batch_with_images,
};
use crate::okf_log::{OkfLogDocumentInput, OkfLogOptions, collect_and_render_okf_log_md};
use crate::permission::PermissionService;
use crate::ports::blob_service::BlobService;
use crate::workspace::WorkspaceStore;
use crate::workspace_overview::WorkspaceOverviewStore;

/// Maximum validation findings returned in preview JSON payloads.
const MAX_PREVIEW_FINDINGS: usize = 100;

/// Standard OKF v0.3 concept frontmatter keys allowed without `x-` prefix.
const STANDARD_CONCEPT_KEYS: &[&str] = &[
  "type",
  "title",
  "description",
  "status",
  "tags",
  "resource",
  "stale_after",
  "superseded_by",
  "generated",
  "verified",
  "sources",
  "computation",
  "runtime",
  "parameters",
  "executor",
  "attester",
];

fn default_true() -> bool {
  true
}

/// Input options for OKF v0.3 bundle export and preview.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OkfBundleExportRequest {
  #[serde(default)]
  pub scope: ExportScope,
  #[serde(default)]
  pub include_log: bool,
  #[serde(default = "default_true")]
  pub include_lifecycle_fallback: bool,
  #[serde(default)]
  pub license: Option<String>,
  #[serde(default)]
  pub description: Option<String>,
}

impl Default for OkfBundleExportRequest {
  fn default() -> Self {
    Self {
      scope: ExportScope::default(),
      include_log: false,
      include_lifecycle_fallback: true,
      license: None,
      description: None,
    }
  }
}

/// Serializable validation finding included in `/preview` responses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OkfBundleValidationFinding {
  pub code: String,
  pub severity: String,
  pub path: String,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub line: Option<usize>,
  pub message: String,
}

/// Compact validation summary derived from `myoxus_okf::validate_bundle`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OkfBundleValidationSummary {
  pub error_count: usize,
  pub warning_count: usize,
  pub info_count: usize,
  pub findings: Vec<OkfBundleValidationFinding>,
}

/// Summary metadata emitted in HTTP `x-myoxus-okf-*` headers and CLI JSON.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OkfBundleExportSummary {
  pub workspace_id: Uuid,
  pub scope: ExportScope,
  pub filename: String,
  pub document_count: usize,
  pub overview_count: usize,
  pub folder_count: usize,
  pub asset_count: usize,
  pub include_log: bool,
  pub validation: OkfBundleValidationSummary,
}

/// Response payload returned by `POST /api/workspaces/{id}/export/okf-bundle/preview`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OkfBundleExportPreview {
  pub workspace_id: Uuid,
  pub scope: ExportScope,
  pub scope_title: String,
  pub filename: String,
  pub document_count: usize,
  pub overview_count: usize,
  pub folder_count: usize,
  pub asset_count: usize,
  pub external_link_count: usize,
  pub include_log: bool,
  pub include_lifecycle_fallback: bool,
  pub estimated_uncompressed_bytes: usize,
  pub validation: OkfBundleValidationSummary,
}

/// Completed `.okf.zip` artifact stored in a streaming-ready `NamedTempFile`.
#[derive(Debug)]
pub struct OkfBundleExportArtifact {
  pub filename: String,
  pub archive: FinishedZipTempFile,
  pub summary: OkfBundleExportSummary,
}

/// Authoritative application service for OKF v0.3 bundle export and preview.
#[derive(Clone)]
pub struct OkfBundleExportService {
  capture: WorkspaceExportCapture,
  overviews: Arc<dyn WorkspaceOverviewStore>,
  version_repo: Option<Arc<dyn DocumentVersionRepository>>,
  auth_store: Option<Arc<dyn AuthStore>>,
}

impl OkfBundleExportService {
  pub fn new(
    permissions: Arc<PermissionService>,
    workspaces: Arc<dyn WorkspaceStore>,
    documents: DocService,
    metadata: Arc<DocumentMetadataService>,
    tags: Arc<dyn WorkspaceTagRepository>,
    blobs: Arc<BlobService>,
    overviews: Arc<dyn WorkspaceOverviewStore>,
  ) -> Self {
    Self {
      capture: WorkspaceExportCapture::new(permissions, workspaces, documents, metadata, tags, blobs),
      overviews,
      version_repo: None,
      auth_store: None,
    }
  }

  pub fn with_version_repo(mut self, repo: Arc<dyn DocumentVersionRepository>) -> Self {
    self.version_repo = Some(repo);
    self
  }

  pub fn with_auth_store(mut self, auth: Arc<dyn AuthStore>) -> Self {
    self.auth_store = Some(auth);
    self
  }

  /// Attach the authoritative `TextDocService` for native `.docx` OKF bundle export (`WD-04c`).
  pub fn with_text_docs(mut self, text_docs: Arc<crate::text_doc::TextDocService>) -> Self {
    self.capture = self.capture.with_text_docs(text_docs);
    self
  }

  /// Build an authorized preview of an OKF v0.3 bundle with **zero** blob
  /// downloads, running full path planning, OKF projection, and
  /// `myoxus_okf::validate_bundle`.
  #[tracing::instrument(skip(self, request), fields(%actor_id, %workspace_id))]
  pub async fn preview(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    request: OkfBundleExportRequest,
  ) -> Result<OkfBundleExportPreview, WorkspaceExportError> {
    let captured = self
      .capture
      .capture(
        actor_id,
        workspace_id,
        request.scope.clone(),
        Some(self.overviews.as_ref()),
        true,
        BlobLoadPolicy::None,
      )
      .await?;

    let built = self.build_bundle_files(actor_id, &captured, &request).await?;
    let asset_bytes: usize = captured
      .referenced_blob_keys
      .iter()
      .filter_map(|key| captured.blob_metadata.get(key))
      .try_fold(0_usize, |acc, meta| {
        acc
          .checked_add(usize::try_from(meta.size).unwrap_or(usize::MAX))
          .ok_or(WorkspaceExportError::OutputLimit)
      })?;
    let text_doc_bytes: usize = captured
      .documents
      .iter()
      .filter(|doc| doc.editor_kind == myoxus_domain::entities::DocEditorKind::TextDocument)
      .try_fold(0_usize, |acc, doc| {
        acc
          .checked_add(usize::try_from(doc.text_doc_package_size_bytes).unwrap_or(usize::MAX))
          .ok_or(WorkspaceExportError::OutputLimit)
      })?;
    let markdown_bytes: usize = built.markdown_files.values().try_fold(0_usize, |acc, content| {
      acc.checked_add(content.len()).ok_or(WorkspaceExportError::OutputLimit)
    })?;
    let estimated_uncompressed_bytes = markdown_bytes
      .checked_add(asset_bytes)
      .and_then(|total| total.checked_add(text_doc_bytes))
      .ok_or(WorkspaceExportError::OutputLimit)?;
    if estimated_uncompressed_bytes > super::MAX_EXPORT_UNCOMPRESSED_BYTES {
      return Err(WorkspaceExportError::OutputLimit);
    }

    self
      .capture
      .reverify_before_release(actor_id, workspace_id, true, &captured.in_scope_acl_doc_ids)
      .await?;

    let external_link_prefix = format!("](myoxus://{workspace_id}/");
    let external_link_count: usize = built
      .markdown_files
      .values()
      .map(|content| content.matches(&external_link_prefix).count())
      .sum();

    Ok(OkfBundleExportPreview {
      workspace_id,
      scope: captured.scope,
      scope_title: built.scope_title,
      filename: built.filename,
      document_count: captured.documents.len(),
      overview_count: captured.overviews.len(),
      folder_count: built.folder_count,
      asset_count: captured.referenced_blob_keys.len() + built.layout.text_doc_paths.len(),
      external_link_count,
      include_log: request.include_log,
      include_lifecycle_fallback: request.include_lifecycle_fallback,
      estimated_uncompressed_bytes,
      validation: built.validation,
    })
  }

  /// Export an authorized workspace or folder subtree as a pure `.okf.zip`
  /// archive streamed directly to a `NamedTempFile`.
  #[tracing::instrument(skip(self, request), fields(%actor_id, %workspace_id))]
  pub async fn export(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    request: OkfBundleExportRequest,
  ) -> Result<OkfBundleExportArtifact, WorkspaceExportError> {
    let captured = self
      .capture
      .capture(
        actor_id,
        workspace_id,
        request.scope.clone(),
        Some(self.overviews.as_ref()),
        true,
        BlobLoadPolicy::ReferencedOnly,
      )
      .await?;

    let built = self.build_bundle_files(actor_id, &captured, &request).await?;

    // Stream Markdown files and referenced assets directly into a NamedTempFile ZIP.
    // Pure OKF v0.3 bundle: strictly NO `myoxus-export-report.json` inside the archive.
    let mut zip_builder = StreamingZipBuilder::new()?;
    for (path, content) in &built.markdown_files {
      zip_builder.add_file(path, content.as_bytes())?;
    }
    let mut sorted_assets: Vec<(&String, &String)> = built.layout.asset_paths.iter().collect();
    sorted_assets.sort_by(|a, b| a.1.cmp(b.1));
    for (blob_key, asset_path) in sorted_assets {
      let bytes = captured
        .blob_bytes
        .get(blob_key)
        .ok_or_else(|| WorkspaceExportError::MissingContent(format!("blob {blob_key}")))?;
      zip_builder.add_file(asset_path, bytes)?;
    }
    let mut sorted_text_docs: Vec<_> = built.layout.text_doc_paths.iter().collect();
    sorted_text_docs.sort_by(|a, b| a.1.cmp(b.1));
    let docs_by_id: HashMap<Uuid, &_> = captured.documents.iter().map(|doc| (doc.id, doc)).collect();
    for (doc_id, asset_path) in sorted_text_docs {
      let bytes = docs_by_id
        .get(doc_id)
        .and_then(|doc| doc.package_bytes.as_deref())
        .ok_or_else(|| WorkspaceExportError::MissingContent(format!("word document {doc_id}")))?;
      zip_builder.add_file(asset_path, bytes)?;
    }
    let archive = zip_builder.finish()?;

    // Double-check authorization immediately before releasing archive bytes.
    self
      .capture
      .reverify_before_release(actor_id, workspace_id, true, &captured.in_scope_acl_doc_ids)
      .await?;

    let summary = OkfBundleExportSummary {
      workspace_id,
      scope: captured.scope,
      filename: built.filename.clone(),
      document_count: captured.documents.len(),
      overview_count: captured.overviews.len(),
      folder_count: built.folder_count,
      asset_count: captured.referenced_blob_keys.len() + built.layout.text_doc_paths.len(),
      include_log: request.include_log,
      validation: built.validation,
    };
    Ok(OkfBundleExportArtifact {
      filename: built.filename,
      archive,
      summary,
    })
  }

  async fn build_bundle_files(
    &self,
    actor_id: Uuid,
    captured: &CapturedWorkspaceExport,
    request: &OkfBundleExportRequest,
  ) -> Result<BuiltOkfBundle, WorkspaceExportError> {
    let scope_root_folder_id = captured
      .scope_root_folder
      .as_ref()
      .map(|folder| folder.organizer_id.as_str());
    let scope_title = captured
      .scope_root_folder
      .as_ref()
      .map(|folder| folder.name.clone())
      .unwrap_or_else(|| captured.workspace_name.clone());
    let filename = format!("{}.okf.zip", slugify(&scope_title));

    let markdown_docs: Vec<_> = captured
      .documents
      .iter()
      .filter(|doc| doc.editor_kind != myoxus_domain::entities::DocEditorKind::TextDocument)
      .collect();
    let text_docs: Vec<_> = captured
      .documents
      .iter()
      .filter(|doc| doc.editor_kind == myoxus_domain::entities::DocEditorKind::TextDocument)
      .collect();

    let doc_path_inputs: Vec<OkfDocPathInput> = markdown_docs
      .iter()
      .map(|doc| {
        let parent_folder_id = doc
          .placement
          .folder_ids
          .last()
          .filter(|fid| {
            scope_root_folder_id == Some(fid.as_str())
              || captured.folders.iter().any(|folder| folder.organizer_id == **fid)
          })
          .cloned();
        OkfDocPathInput {
          doc_id: doc.id,
          external_id: doc.external_id.clone(),
          title: doc.title.clone(),
          parent_folder_id,
        }
      })
      .collect();

    let mut layout = plan_okf_bundle_paths(
      scope_root_folder_id,
      &captured.folders,
      &doc_path_inputs,
      &captured.referenced_blob_keys,
      &captured.blob_metadata,
    )?;

    let text_doc_inputs: Vec<OkfTextDocPathInput> = text_docs
      .iter()
      .map(|doc| {
        let parent_folder_id = doc
          .placement
          .folder_ids
          .last()
          .filter(|fid| {
            scope_root_folder_id == Some(fid.as_str())
              || captured.folders.iter().any(|folder| folder.organizer_id == **fid)
          })
          .cloned();
        OkfTextDocPathInput {
          doc_id: doc.id,
          external_id: doc.external_id.clone(),
          title: doc.title.clone(),
          extension: doc.text_doc_extension.unwrap_or("docx"),
          parent_folder_id,
        }
      })
      .collect();
    plan_okf_text_doc_paths(&mut layout, &text_doc_inputs)?;

    // Build `MarkdownBatchReferenceInventory::new_myoxus_uri` over in-scope
    // concept documents + authorized out-of-scope documents, plus include
    // overview documents as source-path entries so overview prose resolves
    // relative links to in-scope concept files cleanly.
    let mut batch_docs: Vec<AuthorizedMarkdownBatchDocument> = markdown_docs
      .iter()
      .map(|doc| AuthorizedMarkdownBatchDocument {
        external_id: doc.external_id.clone(),
        title: doc.title.clone(),
        path: layout.doc_paths[&doc.id].clone(),
      })
      .collect();

    let mut overview_paths: HashMap<Uuid, String> = HashMap::new();
    for overview in &captured.overviews {
      let index_path = match overview.folder_id.as_deref() {
        None => "index.md".to_string(),
        Some(fid) if scope_root_folder_id == Some(fid) => "index.md".to_string(),
        Some(fid) => match layout.folder_dirs.get(fid) {
          Some(dir) if !dir.is_empty() => format!("{dir}/index.md"),
          _ => "index.md".to_string(),
        },
      };
      overview_paths.insert(overview.id, index_path.clone());
      batch_docs.push(AuthorizedMarkdownBatchDocument {
        external_id: overview.external_id.clone(),
        title: overview.title.clone(),
        path: index_path,
      });
    }

    let mut all_snapshots: HashMap<String, Vec<u8>> = markdown_docs
      .iter()
      .map(|doc| (doc.external_id.clone(), doc.payload.clone()))
      .collect();
    for overview in &captured.overviews {
      all_snapshots.insert(overview.external_id.clone(), overview.payload.clone());
    }

    let prepared_refs = MarkdownBatchReferenceInventory::new_myoxus_uri(
      captured.workspace_id,
      captured.out_of_scope_authorized.clone(),
      batch_docs,
    )
    .and_then(|inv| inv.prepare_export_snapshots(all_snapshots))
    .map_err(|_| WorkspaceExportError::Projection)?;

    // Build lookup maps for rewriting internal `myoxus://` OKF path fields
    // (`sources[].resource`, `superseded_by`, etc.) into bundle-relative paths.
    let in_scope_by_external_id: HashMap<&str, &str> = markdown_docs
      .iter()
      .map(|doc| (doc.external_id.as_str(), layout.doc_paths[&doc.id].as_str()))
      .collect();
    let myoxus_single_lookup = MarkdownReferenceLookup::new_myoxus_uri(
      captured.workspace_id,
      markdown_docs
        .iter()
        .map(|doc| AuthorizedMarkdownDocument {
          external_id: doc.external_id.clone(),
          title: doc.title.clone(),
        })
        .chain(captured.out_of_scope_authorized.iter().cloned()),
    )
    .map_err(|_| WorkspaceExportError::Projection)?;

    let okf_md_policy = MarkdownProjectionPolicy {
      omit_insecure_external_images: false,
      footnote_policy: yjs::MarkdownFootnotePolicy::Okf,
    };

    let mut markdown_files: BTreeMap<String, String> = BTreeMap::new();
    let mut doc_descriptions: HashMap<Uuid, Option<String>> = HashMap::new();
    let mut log_inputs: Vec<OkfLogDocumentInput> = Vec::with_capacity(markdown_docs.len());

    // 1. Project every in-scope concept document.
    for doc in &markdown_docs {
      let doc_path = &layout.doc_paths[&doc.id];
      let lookup = prepared_refs
        .references
        .for_source(doc_path)
        .map_err(|_| WorkspaceExportError::Projection)?;
      let projected = project_document_in_batch_with_images(
        &prepared_refs.snapshots[&doc.external_id],
        &doc.title,
        okf_md_policy,
        &lookup,
        &|source| {
          layout
            .asset_paths
            .get(source)
            .and_then(|target| lookup.resolve_export_asset_path(target))
        },
      )
      .map_err(|_| WorkspaceExportError::Projection)?;

      let status_mapping: Option<DocumentOkfStatus> = doc
        .metadata
        .fields
        .iter()
        .find(|field| field.key == "status")
        .and_then(|field| field.text_value.as_ref())
        .and_then(|value| serde_json::from_value(Value::String(value.clone())).ok());

      // Keep only standard OKF v0.3 concept keys and `x-*` vendor extension
      // keys from retained imports so legacy non-vendor keys do not emit W113.
      let mut imported_properties = imported_declarations_from_meta(&doc.meta);
      imported_properties.retain(|key, _| STANDARD_CONCEPT_KEYS.contains(&key.as_str()) || is_vendor_key(key));

      let current_version_label = match &self.version_repo {
        Some(repo) => repo
          .list_for_doc(doc.id)
          .await
          .ok()
          .and_then(|versions| versions.into_iter().last().map(|v| v.label)),
        None => None,
      };

      let ctx = OkfReadContext {
        workspace_id: captured.workspace_id,
        external_id: doc.external_id.clone(),
        title: doc.title.clone(),
        imported_properties,
        metadata: doc.metadata.clone(),
        status_mapping,
        tags: doc.canonical_tags.clone(),
        markdown_references: Some(myoxus_single_lookup.clone()),
      };
      let excerpt = markdown_opening_excerpt(&projected.markdown, &doc.title);
      let mut okf = project_for_bundle(
        &ctx,
        excerpt,
        &projected.citations,
        &OkfBundleProjectionOptions { current_version_label },
      );
      enrich_sources(
        &mut okf,
        actor_id,
        &self.capture.documents,
        &self.capture.permissions,
        self.capture.metadata.as_ref(),
        Some((captured.workspace_id, &myoxus_single_lookup)),
        Some(&self.capture.blobs),
      )
      .await;

      // Rewrite internal `myoxus://{ws}/...` OKF path fields targeting in-scope
      // documents or exported assets into portable bundle-relative paths.
      let ws_prefix = format!("myoxus://{}/", captured.workspace_id);
      let ws_blob_prefix = format!("myoxus://{}/blob/", captured.workspace_id);
      rewrite_okf_path_fields(&mut okf.frontmatter, |_field, target| {
        if let Some(blob_key) = target.strip_prefix(&ws_blob_prefix) {
          return layout
            .asset_paths
            .get(blob_key)
            .map(|asset_path| relative_path(doc_path, asset_path));
        }
        if let Some(ext_id) = target.strip_prefix(&ws_prefix) {
          let decoded = urlencoding::decode(ext_id).ok();
          let lookup_key = decoded.as_deref().unwrap_or(ext_id);
          if let Some(target_doc_path) = in_scope_by_external_id.get(lookup_key) {
            return Some(relative_path(doc_path, target_doc_path));
          }
          // Out-of-scope authorized URI stays percent-encoded `myoxus://...`.
          return Some(format!(
            "myoxus://{}/{}",
            captured.workspace_id,
            urlencoding::encode(lookup_key)
          ));
        }
        None
      });

      let description = okf
        .frontmatter
        .get("description")
        .and_then(Value::as_str)
        .map(str::to_owned);
      doc_descriptions.insert(doc.id, description);

      let composed = okf
        .markdown(&projected.markdown)
        .map_err(|_| WorkspaceExportError::Projection)?;
      markdown_files.insert(doc_path.clone(), composed);

      log_inputs.push(OkfLogDocumentInput {
        doc_id: doc.id,
        title: doc.title.clone(),
        rel_path: doc_path.clone(),
        created_at: doc.created_at,
        updated_at: doc.updated_at,
        created_by: doc.created_by,
        updated_by: doc.updated_by,
      });
    }

    // 2. Project overview prose (`doc_kind = 'overview'`) per scope slot.
    let mut overview_prose_by_slot: HashMap<Option<String>, String> = HashMap::new();
    for overview in &captured.overviews {
      let index_path = &overview_paths[&overview.id];
      let lookup = prepared_refs
        .references
        .for_source(index_path)
        .map_err(|_| WorkspaceExportError::Projection)?;
      let projected = project_document_in_batch_with_images(
        &prepared_refs.snapshots[&overview.external_id],
        &overview.title,
        okf_md_policy,
        &lookup,
        &|source| {
          layout
            .asset_paths
            .get(source)
            .and_then(|target| lookup.resolve_export_asset_path(target))
        },
      )
      .map_err(|_| WorkspaceExportError::Projection)?;
      let trimmed = projected.markdown.trim();
      if !trimmed.is_empty() {
        let slot_key = match overview.folder_id.as_deref() {
          None => None,
          Some(fid) if scope_root_folder_id == Some(fid) => None,
          Some(fid) => Some(fid.to_string()),
        };
        overview_prose_by_slot.insert(slot_key, trimmed.to_string());
      }
    }

    // Helper: direct child entries (`IndexEntry`) for one directory (`dir_path`).
    let folder_by_id: HashMap<&str, &crate::git_sync::export::GitSyncManifestFolder> =
      captured.folders.iter().map(|f| (f.organizer_id.as_str(), f)).collect();

    let build_index_entries = |parent_folder_slot: Option<&str>, current_index_path: &str| -> Vec<IndexEntry> {
      let mut entries = Vec::new();
      // Immediate child folders first, sorted by planned path.
      let mut child_folders: Vec<&str> = layout
        .subfolder_order
        .iter()
        .map(String::as_str)
        .filter(|fid| {
          let folder = folder_by_id[fid];
          match parent_folder_slot {
            None => {
              folder.parent_organizer_id.is_none() || folder.parent_organizer_id.as_deref() == scope_root_folder_id
            }
            Some(pid) => folder.parent_organizer_id.as_deref() == Some(pid),
          }
        })
        .collect();
      child_folders.sort_by(|a, b| layout.folder_dirs[*a].cmp(&layout.folder_dirs[*b]));
      for fid in child_folders {
        let folder = folder_by_id[fid];
        let target_index = format!("{}/index.md", layout.folder_dirs[fid]);
        entries.push(IndexEntry {
          title: folder.name.clone(),
          rel_path: relative_path(current_index_path, &target_index),
          description: None,
          is_folder: true,
        });
      }

      // Direct child concept documents + TextDocument assets sorted by planned path.
      let mut child_docs: Vec<_> = captured
        .documents
        .iter()
        .filter(|doc| {
          let doc_parent = doc
            .placement
            .folder_ids
            .last()
            .filter(|fid| {
              scope_root_folder_id == Some(fid.as_str())
                || captured.folders.iter().any(|folder| folder.organizer_id == **fid)
            })
            .map(String::as_str);
          match parent_folder_slot {
            None => doc_parent.is_none() || doc_parent == scope_root_folder_id,
            Some(pid) => doc_parent == Some(pid),
          }
        })
        .collect();
      child_docs.sort_by(|a, b| {
        let path_a = layout
          .doc_paths
          .get(&a.id)
          .or_else(|| layout.text_doc_paths.get(&a.id))
          .map(String::as_str)
          .unwrap_or("");
        let path_b = layout
          .doc_paths
          .get(&b.id)
          .or_else(|| layout.text_doc_paths.get(&b.id))
          .map(String::as_str)
          .unwrap_or("");
        path_a.cmp(path_b)
      });
      for doc in child_docs {
        let Some(target_path) = layout
          .doc_paths
          .get(&doc.id)
          .or_else(|| layout.text_doc_paths.get(&doc.id))
        else {
          continue;
        };
        entries.push(IndexEntry {
          title: doc.title.clone(),
          rel_path: relative_path(current_index_path, target_path),
          description: doc_descriptions.get(&doc.id).cloned().flatten(),
          is_folder: false,
        });
      }
      entries
    };

    // 3. Emit subfolder `<dir>/index.md` files (strictly NO YAML frontmatter `E004`).
    for fid in &layout.subfolder_order {
      let folder = folder_by_id[fid.as_str()];
      let dir = &layout.folder_dirs[fid];
      let index_path = format!("{dir}/index.md");
      let entries = build_index_entries(Some(fid.as_str()), &index_path);
      let rendered = render_subfolder_index(&SubfolderIndexInput {
        title: folder.name.clone(),
        overview_prose: overview_prose_by_slot.get(&Some(fid.clone())).cloned(),
        entries,
      });
      markdown_files.insert(index_path, rendered);
    }

    // 4. Emit root `index.md` (`okf_version: "0.3"` + `x-myoxus-*` vendor keys).
    let mut root_extra = Map::new();
    root_extra.insert(
      "x-myoxus-workspace-id".into(),
      Value::String(captured.workspace_id.to_string()),
    );
    let scope_value = match &captured.scope {
      ExportScope::Workspace => "workspace".to_string(),
      ExportScope::Folder { folder_id } => format!("folder:{folder_id}"),
    };
    root_extra.insert("x-myoxus-scope".into(), Value::String(scope_value));
    root_extra.insert("x-myoxus-exported-at".into(), Value::String(Utc::now().to_rfc3339()));

    let root_entries = build_index_entries(None, "index.md");
    let root_index = render_root_index(&RootIndexInput {
      title: scope_title.clone(),
      description: request
        .description
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned),
      license: request
        .license
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned),
      overview_prose: overview_prose_by_slot.get(&None).cloned(),
      extra_frontmatter: root_extra,
      entries: root_entries,
    })
    .map_err(|_| WorkspaceExportError::Projection)?;
    markdown_files.insert("index.md".to_string(), root_index);

    // 5. Optional root `log.md` (strictly NO YAML frontmatter `E006`).
    if request.include_log {
      let log_md = collect_and_render_okf_log_md(
        &log_inputs,
        self.version_repo.as_deref(),
        self.auth_store.as_deref(),
        OkfLogOptions {
          include_unversioned_fallback: request.include_lifecycle_fallback,
          ..OkfLogOptions::default()
        },
      )
      .await;
      markdown_files.insert("log.md".to_string(), log_md);
    }

    // 6. Validate the generated bundle via `myoxus_okf::validate_bundle`.
    let mut asset_paths: Vec<String> = layout.asset_paths.values().cloned().collect();
    asset_paths.extend(layout.text_doc_paths.values().cloned());
    let bundle_input = OkfBundleInput {
      markdown_files: markdown_files
        .iter()
        .map(|(path, content)| OkfBundleFile {
          path: path.clone(),
          content: content.clone(),
        })
        .collect(),
      asset_paths,
    };
    let report = validate_bundle(&bundle_input);
    let validation = summarize_validation(&report);
    let folder_count = layout.subfolder_order.len();

    Ok(BuiltOkfBundle {
      scope_title,
      filename,
      folder_count,
      layout,
      markdown_files,
      validation,
    })
  }
}

struct BuiltOkfBundle {
  scope_title: String,
  filename: String,
  folder_count: usize,
  layout: OkfPlannedLayout,
  markdown_files: BTreeMap<String, String>,
  validation: OkfBundleValidationSummary,
}

fn summarize_validation(report: &OkfValidationReport) -> OkfBundleValidationSummary {
  OkfBundleValidationSummary {
    error_count: report.error_count,
    warning_count: report.warning_count,
    info_count: report.info_count,
    findings: report
      .findings
      .iter()
      .take(MAX_PREVIEW_FINDINGS)
      .map(|finding| OkfBundleValidationFinding {
        code: finding.code.clone(),
        severity: match finding.severity {
          Severity::Error => "error".to_string(),
          Severity::Warning => "warning".to_string(),
          Severity::Info => "info".to_string(),
        },
        path: finding.path.clone(),
        line: finding.line,
        message: finding.message.clone(),
      })
      .collect(),
  }
}

/// Extract a bounded single-line plain-text opening excerpt from projected
/// Markdown body when no explicit `description` was imported.
fn markdown_opening_excerpt(markdown: &str, title: &str) -> Option<String> {
  use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

  let mut text = String::new();
  let mut in_heading = false;
  let mut in_code = false;
  let mut in_footnote = false;
  for event in Parser::new_ext(markdown, Options::ENABLE_FOOTNOTES | Options::ENABLE_TABLES) {
    match event {
      Event::Start(Tag::Heading { .. }) => in_heading = true,
      Event::End(TagEnd::Heading(_)) => in_heading = false,
      Event::Start(Tag::CodeBlock(_)) => in_code = true,
      Event::End(TagEnd::CodeBlock) => in_code = false,
      Event::Start(Tag::FootnoteDefinition(_)) => in_footnote = true,
      Event::End(TagEnd::FootnoteDefinition) => in_footnote = false,
      Event::Text(value) if !in_heading && !in_code && !in_footnote => {
        if !text.is_empty() && !text.ends_with(' ') {
          text.push(' ');
        }
        text.push_str(&value);
        if text.len() >= 220 {
          break;
        }
      }
      Event::SoftBreak | Event::HardBreak
        if !in_heading && !in_code && !in_footnote && !text.is_empty() && !text.ends_with(' ') =>
      {
        text.push(' ');
      }
      _ => {}
    }
  }
  let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
  if collapsed.is_empty() || collapsed.eq_ignore_ascii_case(title.trim()) {
    return None;
  }
  let mut out: String = collapsed.chars().take(200).collect();
  if collapsed.chars().count() > 200 {
    out.push('…');
  }
  Some(out)
}
