// SPDX-License-Identifier: AGPL-3.0-or-later
//! Shared authorized workspace/folder-subtree capture for workspace exports.
//!
//! Enforces:
//! - Strict `ExportScope::Workspace` or `ExportScope::Folder { folder_id }`
//!   filtering over `OrdinaryContent` (`doc_kind = 'content'`) and (for OKF)
//!   `OverviewIntro` (`doc_kind = 'overview'`).
//! - Fail-closed `403` authorization (`WorkspaceAction::Read`,
//!   `WorkspaceAction::BlobsList`, `WorkspaceAction::BlobsRead` when required,
//!   and `assert_documents_readable` over every captured in-scope document and
//!   overview), double-checked immediately before archive bytes are released.
//! - Zero blob downloads during `/preview` (`BlobLoadPolicy::None`) and
//!   referenced-only blob downloads during OKF export
//!   (`BlobLoadPolicy::ReferencedOnly`).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use chrono::{DateTime, Utc};
use myoxus_domain::document_key::DocumentKey;
use myoxus_domain::entities::{
  Doc, DocEditorKind, DocKind, DocumentMetadataFieldValue, DocumentMetadataProjection, DocumentMetadataSource,
};
use myoxus_domain::permission::WorkspaceAction;
use myoxus_domain::workspace_tags::{WorkspaceTag, WorkspaceTagDocumentAssignment, WorkspaceTagRepository};
use uuid::Uuid;

use super::paths::preferred_document_path;
use super::{ExportScope, MAX_EXPORT_BLOBS, MAX_EXPORT_DOCUMENTS, MAX_EXPORT_UNCOMPRESSED_BYTES, WorkspaceExportError};
use crate::auth::AuthError;
use crate::doc::DocService;
use crate::document_metadata::{DocumentMetadataProjectionMode, DocumentMetadataService};
use crate::git_sync::export::GitSyncManifestFolder;
use crate::git_sync::projection::{self, DocumentOrganizerPlacement};
use crate::markdown::AuthorizedMarkdownDocument;
use crate::organizer::OrganizerService;
use crate::permission::{AccessController, PermissionService, WorkspaceResource};
use crate::ports::blob::BlobMetadata;
use crate::ports::blob_service::BlobService;
use crate::workspace::WorkspaceStore;
use crate::workspace_overview::WorkspaceOverviewStore;

/// Controls which workspace blobs are downloaded during capture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlobLoadPolicy {
  /// Preview mode: validate blob existence & size metadata with **zero**
  /// object-storage downloads.
  None,
  /// OKF export mode: download **only** blobs referenced by captured in-scope
  /// documents and overviews.
  ReferencedOnly,
  /// Obsidian Vault export mode: download workspace blobs so unreferenced
  /// assets can be packed into `.myoxus-recovery/sources.zip`.
  AllWorkspace,
}

/// Captured snapshot of one in-scope `doc_kind = 'content'` document.
pub struct CapturedContentDocument {
  pub id: Uuid,
  pub external_id: String,
  pub title: String,
  pub meta: serde_json::Value,
  pub created_at: DateTime<Utc>,
  pub updated_at: DateTime<Utc>,
  pub created_by: Option<Uuid>,
  pub updated_by: Option<Uuid>,
  pub metadata: DocumentMetadataProjection,
  pub canonical_properties: BTreeMap<String, serde_json::Value>,
  pub canonical_property_keys: BTreeSet<String>,
  pub canonical_tags: Vec<WorkspaceTag>,
  pub canonical_tag_names: Vec<String>,
  pub payload: Vec<u8>,
  pub editor_kind: DocEditorKind,
  pub package_bytes: Option<Vec<u8>>,
  pub text_doc_extension: Option<&'static str>,
  pub text_doc_package_size_bytes: u64,
  pub placement: DocumentOrganizerPlacement,
  pub preferred_path: String,
}

/// Captured snapshot of one in-scope `doc_kind = 'overview'` document bound to
/// either the workspace root (`folder_id: None`) or an in-scope folder.
pub struct CapturedOverviewDocument {
  pub id: Uuid,
  pub external_id: String,
  pub folder_id: Option<String>,
  pub title: String,
  pub payload: Vec<u8>,
}

/// Operation-local capture shared by Obsidian Vault and OKF v0.3 exporters.
pub struct CapturedWorkspaceExport {
  pub workspace_id: Uuid,
  pub workspace_name: String,
  pub scope: ExportScope,
  pub scope_root_folder: Option<GitSyncManifestFolder>,
  pub folders: Vec<GitSyncManifestFolder>,
  pub documents: Vec<CapturedContentDocument>,
  pub overviews: Vec<CapturedOverviewDocument>,
  /// Authorized `doc_kind = 'content'` documents in the same workspace that sit
  /// outside `ExportScope::Folder` (for `myoxus://` links; never unreadable docs).
  pub out_of_scope_authorized: Vec<AuthorizedMarkdownDocument>,
  pub referenced_blob_keys: BTreeSet<String>,
  /// Internal image blob keys owned by `TextDocument` records. Kept strictly
  /// separate from `referenced_blob_keys` so they never emit as loose assets
  /// or leak into `.myoxus-recovery/sources.zip`.
  pub text_doc_blob_keys: BTreeSet<String>,
  pub blob_metadata: BTreeMap<String, BlobMetadata>,
  pub blob_bytes: BTreeMap<String, Vec<u8>>,
  /// Every in-scope content + overview document ID that must be re-verified
  /// readable immediately before archive bytes are released.
  pub in_scope_acl_doc_ids: Vec<Uuid>,
}

/// Shared authorized capture owner for workspace exports.
#[derive(Clone)]
pub struct WorkspaceExportCapture {
  pub(crate) permissions: Arc<PermissionService>,
  pub(crate) workspaces: Arc<dyn WorkspaceStore>,
  pub(crate) documents: DocService,
  pub(crate) metadata: Arc<DocumentMetadataService>,
  pub(crate) tags: Arc<dyn WorkspaceTagRepository>,
  pub(crate) blobs: Arc<BlobService>,
  pub(crate) text_docs: Option<Arc<crate::text_doc::TextDocService>>,
}

impl WorkspaceExportCapture {
  pub fn new(
    permissions: Arc<PermissionService>,
    workspaces: Arc<dyn WorkspaceStore>,
    documents: DocService,
    metadata: Arc<DocumentMetadataService>,
    tags: Arc<dyn WorkspaceTagRepository>,
    blobs: Arc<BlobService>,
  ) -> Self {
    Self {
      permissions,
      workspaces,
      documents,
      metadata,
      tags,
      blobs,
      text_docs: None,
    }
  }

  /// Attach the authoritative `TextDocService` used by Wave 2 `.docx` workspace
  /// export flows (`WD-04c`).
  pub fn with_text_docs(mut self, text_docs: Arc<crate::text_doc::TextDocService>) -> Self {
    self.text_docs = Some(text_docs);
    self
  }

  /// Access the attached `TextDocService` when configured.
  pub fn text_docs(&self) -> Option<&Arc<crate::text_doc::TextDocService>> {
    self.text_docs.as_ref()
  }

  /// Assert workspace-level permissions required for export.
  pub async fn assert_workspace_permissions(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    require_blobs_read: bool,
  ) -> Result<(), WorkspaceExportError> {
    let resource = WorkspaceResource {
      user_id: actor_id,
      workspace_id,
    };
    self.permissions.assert(&resource, WorkspaceAction::Read).await?;
    self.permissions.assert(&resource, WorkspaceAction::BlobsList).await?;
    if require_blobs_read {
      self.permissions.assert(&resource, WorkspaceAction::BlobsRead).await?;
    }
    Ok(())
  }

  /// Fail-closed `403` check ensuring every unique document ID in `doc_ids` is
  /// currently readable by `actor_id`.
  pub async fn assert_documents_readable_from_ids(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    doc_ids: &[Uuid],
  ) -> Result<(), WorkspaceExportError> {
    if doc_ids.is_empty() {
      return Ok(());
    }
    let mut unique = Vec::with_capacity(doc_ids.len());
    let mut seen = HashSet::with_capacity(doc_ids.len());
    for &id in doc_ids {
      if seen.insert(id) {
        unique.push(id);
      }
    }
    let readable = self
      .permissions
      .readable_doc_ids(actor_id, workspace_id, &unique)
      .await?;
    if readable.len() != unique.len() {
      return Err(WorkspaceExportError::Authorization(AuthError::ActionForbidden));
    }
    Ok(())
  }

  /// Re-verify workspace and per-document read authorization immediately before
  /// releasing preview metadata or archive bytes.
  pub async fn reverify_before_release(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    require_blobs_read: bool,
    in_scope_doc_ids: &[Uuid],
  ) -> Result<(), WorkspaceExportError> {
    self
      .assert_workspace_permissions(actor_id, workspace_id, require_blobs_read)
      .await?;
    self
      .assert_documents_readable_from_ids(actor_id, workspace_id, in_scope_doc_ids)
      .await
  }

  /// Capture one authorized workspace or folder-subtree snapshot.
  #[tracing::instrument(skip(self, overviews), fields(%actor_id, %workspace_id))]
  pub async fn capture(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    scope: ExportScope,
    overviews: Option<&dyn WorkspaceOverviewStore>,
    require_blobs_read: bool,
    blob_policy: BlobLoadPolicy,
  ) -> Result<CapturedWorkspaceExport, WorkspaceExportError> {
    self
      .assert_workspace_permissions(actor_id, workspace_id, require_blobs_read)
      .await?;
    let workspace = self
      .workspaces
      .get_workspace(workspace_id)
      .await?
      .ok_or(WorkspaceExportError::WorkspaceNotFound)?;

    let all_docs = self
      .documents
      .list_content_docs_in_workspace(workspace_id, MAX_EXPORT_DOCUMENTS + 1)
      .await?;
    if all_docs.len() as i64 > MAX_EXPORT_DOCUMENTS {
      return Err(WorkspaceExportError::InventoryLimit);
    }
    let live_content_docs: Vec<Doc> = all_docs
      .into_iter()
      .filter(|document| {
        !document.is_workspace_root
          && !document.blocked
          && document.deleted_at.is_none()
          && document.doc_kind == DocKind::Content
          && document.editor_kind != DocEditorKind::Workbook
      })
      .collect();

    let organizer = OrganizerService::new(self.documents.clone())
      .snapshot(workspace_id)
      .await
      .map_err(|_| WorkspaceExportError::MissingContent("Organizer snapshot".into()))?;
    let document_ids_by_external_key: HashMap<String, Uuid> = live_content_docs
      .iter()
      .map(|document| (document.external_id.clone(), document.id))
      .collect();
    let organizer_projection = projection::project_organizer(&organizer, &document_ids_by_external_key);

    // Filter folders & content documents strictly to `scope`.
    let (scope_root_folder, scoped_folders, in_scope_docs, out_of_scope_docs, scoped_folder_ids) = match &scope {
      ExportScope::Workspace => {
        let folder_ids: HashSet<String> = organizer_projection
          .folders
          .iter()
          .map(|folder| folder.organizer_id.clone())
          .collect();
        (
          None,
          organizer_projection.folders.clone(),
          live_content_docs,
          Vec::new(),
          folder_ids,
        )
      }
      ExportScope::Folder { folder_id } => {
        let root_folder = organizer_projection
          .folders
          .iter()
          .find(|folder| folder.organizer_id == *folder_id)
          .cloned()
          .ok_or_else(|| WorkspaceExportError::FolderNotFound(folder_id.clone()))?;
        let subtree_folders: Vec<GitSyncManifestFolder> = organizer_projection
          .folders
          .iter()
          .filter(|folder| folder.organizer_path.iter().any(|id| id == folder_id))
          .cloned()
          .collect();
        let subtree_ids: HashSet<String> = subtree_folders
          .iter()
          .map(|folder| folder.organizer_id.clone())
          .collect();

        let mut in_scope = Vec::new();
        let mut out_of_scope = Vec::new();
        for doc in live_content_docs {
          let in_subtree = organizer_projection
            .documents
            .get(&doc.id)
            .is_some_and(|placement| placement.folder_ids.iter().any(|id| id == folder_id));
          if in_subtree {
            in_scope.push(doc);
          } else {
            out_of_scope.push(doc);
          }
        }
        (Some(root_folder), subtree_folders, in_scope, out_of_scope, subtree_ids)
      }
    };

    // Capture in-scope `OverviewIntro` (`doc_kind = 'overview'`) bindings when
    // requested by OKF export.
    let mut in_scope_overview_docs: Vec<(Option<String>, Doc)> = Vec::new();
    if let Some(overview_store) = overviews {
      let bindings = overview_store.list_live_overviews(workspace_id).await?;
      let scoped_bindings: Vec<_> = bindings
        .into_iter()
        .filter(|binding| match &scope {
          ExportScope::Workspace => binding
            .folder_id
            .as_deref()
            .is_none_or(|fid| scoped_folder_ids.contains(fid)),
          ExportScope::Folder { .. } => binding
            .folder_id
            .as_deref()
            .is_some_and(|fid| scoped_folder_ids.contains(fid)),
        })
        .collect();
      if !scoped_bindings.is_empty() {
        let overview_ids: Vec<Uuid> = scoped_bindings.iter().map(|b| b.doc_id).collect();
        let overview_rows = self.documents.get_metadata_batch(&overview_ids).await?;
        for binding in scoped_bindings {
          if let Some(doc) = overview_rows.get(&binding.doc_id)
            && doc.workspace_id == Some(workspace_id)
            && !doc.blocked
            && doc.deleted_at.is_none()
            && doc.doc_kind == DocKind::Overview
          {
            in_scope_overview_docs.push((binding.folder_id, doc.clone()));
          }
        }
      }
    }

    // Fail-closed pre-capture ACL check across ALL in-scope content + overview docs.
    let mut in_scope_acl_doc_ids: Vec<Uuid> = Vec::with_capacity(in_scope_docs.len() + in_scope_overview_docs.len());
    in_scope_acl_doc_ids.extend(in_scope_docs.iter().map(|doc| doc.id));
    in_scope_acl_doc_ids.extend(in_scope_overview_docs.iter().map(|(_, doc)| doc.id));
    self
      .assert_documents_readable_from_ids(actor_id, workspace_id, &in_scope_acl_doc_ids)
      .await?;

    // Resolve readable out-of-scope docs for `myoxus://` links (non-failing:
    // unreadable out-of-scope docs are simply omitted so they never leak).
    let out_of_scope_authorized = if out_of_scope_docs.is_empty() {
      Vec::new()
    } else {
      let out_ids: Vec<Uuid> = out_of_scope_docs.iter().map(|doc| doc.id).collect();
      let readable_out = self
        .permissions
        .readable_doc_ids(actor_id, workspace_id, &out_ids)
        .await?;
      out_of_scope_docs
        .into_iter()
        .filter(|doc| readable_out.contains(&doc.id))
        .map(|doc| AuthorizedMarkdownDocument {
          external_id: doc.external_id,
          title: doc.title,
        })
        .collect()
    };

    // Inspect workspace blob metadata (never downloading yet).
    let blobs = self
      .blobs
      .list_workspace_blobs(workspace_id, MAX_EXPORT_BLOBS + 1, 0, false)
      .await?;
    if blobs.len() as i64 > MAX_EXPORT_BLOBS {
      return Err(WorkspaceExportError::InventoryLimit);
    }
    let blob_metadata: BTreeMap<String, BlobMetadata> =
      blobs.into_iter().map(|blob| (blob.key.clone(), blob)).collect();

    // Load current tags for in-scope content docs.
    let document_keys = in_scope_docs
      .iter()
      .map(|document| DocumentKey::parse(&document.external_id))
      .collect::<Result<Vec<_>, _>>()
      .map_err(|_| WorkspaceExportError::Projection)?;
    let (tag_catalog, tag_assignments) = if document_keys.is_empty() {
      (Vec::new(), Vec::new())
    } else {
      self
        .tags
        .export_tags(workspace_id, &document_keys, MAX_EXPORT_UNCOMPRESSED_BYTES as u64)
        .await
        .map_err(|_| WorkspaceExportError::MissingContent("document tags".into()))?
    };
    let tags_by_document = current_tags_by_document(&document_keys, tag_catalog, tag_assignments)?;

    // Capture Yjs payloads & metadata for every in-scope content document.
    let mut captured_docs = Vec::with_capacity(in_scope_docs.len());
    let mut referenced_blob_keys = BTreeSet::new();
    let mut text_doc_blob_keys = BTreeSet::new();
    let mut text_doc_bytes_total: u64 = 0;
    for document in in_scope_docs {
      let mut payload = Vec::new();
      let mut package_bytes = None;
      let mut text_doc_extension = None;
      let mut text_doc_package_size_bytes = 0u64;

      if document.editor_kind == DocEditorKind::TextDocument {
        let Some(text_docs) = self.text_docs.as_ref() else {
          return Err(WorkspaceExportError::MissingContent("TextDocService".into()));
        };
        let source = crate::permission::DocResource {
          user_id: actor_id,
          workspace_id,
          doc_id: document.id,
        };
        if blob_policy == BlobLoadPolicy::None {
          // Preview mode: inspect metadata only — zero package or blob downloads.
          let record = text_docs
            .read_record(&source, crate::text_doc::TextDocPackageSelection::Current)
            .await
            .map_err(WorkspaceExportError::Authorization)?;
          text_doc_extension = Some(record.selected_package.package_flavor.extension());
          text_doc_package_size_bytes = record.selected_package.package_bytes;
        } else {
          // Export mode: return exact active package bytes when `edited = false`,
          // or materialized `.docx` when `edited = true`. Keep mail-merge
          // handling fail-closed (`discard_unusable_mail_merge = false`), matching
          // selection ZIP export.
          let (record, bytes) = text_docs
            .export_package_bytes(&source, crate::text_doc::TextDocPackageSelection::Current, false, None)
            .await
            .map_err(|err| map_text_doc_export_error(err, document.id))?;
          text_doc_extension = Some(record.selected_package.package_flavor.extension());
          text_doc_package_size_bytes = bytes.len() as u64;
          package_bytes = Some(bytes);
        }
        text_doc_bytes_total = text_doc_bytes_total
          .checked_add(text_doc_package_size_bytes)
          .ok_or(WorkspaceExportError::OutputLimit)?;
        if text_doc_bytes_total > MAX_EXPORT_UNCOMPRESSED_BYTES as u64 {
          return Err(WorkspaceExportError::OutputLimit);
        }
        // Track TextDoc internal image blob keys in `text_doc_blob_keys` (never
        // `referenced_blob_keys`) so they stay excluded from loose assets and
        // `.myoxus-recovery/sources.zip`. Normalize workspace-qualified keys
        // returned by `yjs::document_blob_keys` strictly for `workspace_id`.
        let word_yjs = self.documents.load_full_doc(workspace_id, document.id).await?;
        if !word_yjs.is_empty() {
          let ws_prefix = format!("{workspace_id}/");
          let keys = yjs::document_blob_keys(workspace_id, &word_yjs).map_err(|_| WorkspaceExportError::Projection)?;
          for qualified in keys {
            if let Some(relative_key) = qualified.strip_prefix(&ws_prefix)
              && !relative_key.is_empty()
            {
              text_doc_blob_keys.insert(relative_key.to_owned());
            }
          }
        }
      } else {
        payload = self.documents.load_full_doc(workspace_id, document.id).await?;
        if payload.is_empty() {
          return Err(WorkspaceExportError::MissingContent(format!(
            "document {}",
            document.id
          )));
        }
        for reference in
          yjs::extract_portable_asset_references(&payload).map_err(|_| WorkspaceExportError::Projection)?
        {
          referenced_blob_keys.insert(reference.source_key);
        }
        // Also capture bundle assets referenced exclusively in retained OKF
        // frontmatter resource fields (`myoxus://{workspace_id}/blob/{key}`).
        let okf_decls = crate::doc::custom_properties::read_imported_okf_declarations(&document.meta);
        let ws_blob_prefix = format!("myoxus://{workspace_id}/blob/");
        for (_, target) in myoxus_okf::collect_okf_path_fields(&okf_decls) {
          if let Some(blob_key) = target.strip_prefix(&ws_blob_prefix)
            && !blob_key.is_empty()
            && blob_metadata.contains_key(blob_key)
          {
            referenced_blob_keys.insert(blob_key.to_owned());
          }
        }
      }
      let placement = organizer_projection
        .documents
        .get(&document.id)
        .cloned()
        .unwrap_or_default();
      let preferred_path = if document.editor_kind == DocEditorKind::TextDocument {
        let ext = text_doc_extension.unwrap_or("docx");
        let stem = super::paths::strip_office_extension(&document.title, ext);
        let filename = format!("{}.{}", super::paths::portable_segment(stem), ext);
        if placement.organizer_entry_id.is_some() {
          let mut segments = placement
            .folder_names
            .iter()
            .map(|name| super::paths::portable_segment(name))
            .collect::<Vec<_>>();
          segments.push(filename);
          segments.join("/")
        } else {
          filename
        }
      } else {
        preferred_document_path(
          &document.meta,
          &document.title,
          placement
            .organizer_entry_id
            .is_some()
            .then_some(placement.folder_names.as_slice()),
        )
      };
      let metadata = self
        .metadata
        .get_projection(document.id, workspace_id, DocumentMetadataProjectionMode::MyoxusNative)
        .await
        .map_err(|_| WorkspaceExportError::MissingContent(format!("document metadata {}", document.id)))?;
      let canonical_tags = tags_by_document.get(&document.external_id).cloned().unwrap_or_default();
      let canonical_tag_names = canonical_tags.iter().map(|tag| tag.name.clone()).collect();
      let (canonical_properties, canonical_property_keys) = canonical_metadata_properties(&metadata);
      captured_docs.push(CapturedContentDocument {
        id: document.id,
        external_id: document.external_id,
        title: document.title,
        meta: document.meta,
        created_at: document.created_at,
        updated_at: document.updated_at,
        created_by: document.created_by,
        updated_by: document.updated_by,
        metadata,
        canonical_properties,
        canonical_property_keys,
        canonical_tags,
        canonical_tag_names,
        payload,
        editor_kind: document.editor_kind,
        package_bytes,
        text_doc_extension,
        text_doc_package_size_bytes,
        placement,
        preferred_path,
      });
    }

    // Capture Yjs payloads for every in-scope overview document.
    let mut captured_overviews = Vec::with_capacity(in_scope_overview_docs.len());
    for (folder_id, doc) in in_scope_overview_docs {
      let payload = self.documents.load_full_doc(workspace_id, doc.id).await?;
      if !payload.is_empty() && payload.as_slice() != [0, 0] {
        for reference in
          yjs::extract_portable_asset_references(&payload).map_err(|_| WorkspaceExportError::Projection)?
        {
          referenced_blob_keys.insert(reference.source_key);
        }
      }
      captured_overviews.push(CapturedOverviewDocument {
        id: doc.id,
        external_id: doc.external_id,
        folder_id,
        title: doc.title,
        payload,
      });
    }

    // Validate referenced blob existence and combined export budget (TextDocs + blobs).
    let mut referenced_bytes_total: u64 = 0;
    for key in &referenced_blob_keys {
      let Some(meta) = blob_metadata.get(key) else {
        return Err(WorkspaceExportError::MissingContent(format!("blob {key}")));
      };
      referenced_bytes_total = referenced_bytes_total
        .checked_add(meta.size)
        .ok_or(WorkspaceExportError::OutputLimit)?;
      if referenced_bytes_total
        .checked_add(text_doc_bytes_total)
        .is_none_or(|total| total > MAX_EXPORT_UNCOMPRESSED_BYTES as u64)
      {
        return Err(WorkspaceExportError::OutputLimit);
      }
    }
    if blob_policy == BlobLoadPolicy::AllWorkspace {
      let exportable_blob_bytes = blob_metadata
        .iter()
        .filter(|(key, _)| !text_doc_blob_keys.contains(*key) || referenced_blob_keys.contains(*key))
        .try_fold(0_u64, |total, (_, blob)| {
          total.checked_add(blob.size).ok_or(WorkspaceExportError::OutputLimit)
        })?;
      if exportable_blob_bytes
        .checked_add(text_doc_bytes_total)
        .is_none_or(|total| total > MAX_EXPORT_UNCOMPRESSED_BYTES as u64)
      {
        return Err(WorkspaceExportError::OutputLimit);
      }
    }

    // Download blob bytes strictly according to `blob_policy`.
    let mut blob_bytes = BTreeMap::new();
    match blob_policy {
      BlobLoadPolicy::None => {
        // Preview mode performs ZERO object-storage blob downloads.
      }
      BlobLoadPolicy::ReferencedOnly => {
        for key in &referenced_blob_keys {
          let meta = &blob_metadata[key];
          let bytes = self.blobs.get_blob(workspace_id, key).await?.data.to_vec();
          if bytes.len() != meta.size as usize {
            return Err(WorkspaceExportError::MissingContent(format!("blob {key} size")));
          }
          blob_bytes.insert(key.clone(), bytes);
        }
      }
      BlobLoadPolicy::AllWorkspace => {
        for (key, meta) in &blob_metadata {
          if text_doc_blob_keys.contains(key) && !referenced_blob_keys.contains(key) {
            continue;
          }
          let bytes = self.blobs.get_blob(workspace_id, key).await?.data.to_vec();
          if bytes.len() != meta.size as usize {
            return Err(WorkspaceExportError::MissingContent(format!("blob {key} size")));
          }
          blob_bytes.insert(key.clone(), bytes);
        }
      }
    }

    Ok(CapturedWorkspaceExport {
      workspace_id,
      workspace_name: workspace.name,
      scope,
      scope_root_folder,
      folders: scoped_folders,
      documents: captured_docs,
      overviews: captured_overviews,
      out_of_scope_authorized,
      referenced_blob_keys,
      text_doc_blob_keys,
      blob_metadata,
      blob_bytes,
      in_scope_acl_doc_ids,
    })
  }
}

fn map_text_doc_export_error(err: crate::text_doc::TextDocServiceError, doc_id: Uuid) -> WorkspaceExportError {
  match err {
    crate::text_doc::TextDocServiceError::Auth(auth_err) => WorkspaceExportError::Authorization(auth_err),
    crate::text_doc::TextDocServiceError::Materialize(crate::text_doc::TextDocMaterializeError::ExceedsMaxBytes) => {
      WorkspaceExportError::OutputLimit
    }
    crate::text_doc::TextDocServiceError::Materialize(err) => {
      WorkspaceExportError::MissingContent(format!("word document {doc_id}: {err}"))
    }
    crate::text_doc::TextDocServiceError::Import(err) => {
      WorkspaceExportError::MissingContent(format!("word document {doc_id}: {err}"))
    }
  }
}

/// Resolve current SQL tag assignments before YAML projection. Imported
/// frontmatter is only provenance: an empty current assignment must therefore
/// remove stale `tags`, not revive it from the original vault metadata.
fn current_tags_by_document(
  document_keys: &[DocumentKey],
  catalog: Vec<WorkspaceTag>,
  assignments: Vec<WorkspaceTagDocumentAssignment>,
) -> Result<HashMap<String, Vec<WorkspaceTag>>, WorkspaceExportError> {
  if assignments.len() != document_keys.len() {
    return Err(WorkspaceExportError::MissingContent("document tags".into()));
  }
  let catalog_by_id: HashMap<Uuid, WorkspaceTag> = catalog.into_iter().map(|tag| (tag.id, tag)).collect();
  let expected = document_keys.iter().map(DocumentKey::as_str).collect::<BTreeSet<_>>();
  let mut result = HashMap::with_capacity(assignments.len());
  for assignment in assignments {
    if !expected.contains(assignment.external_id.as_str()) || result.contains_key(&assignment.external_id) {
      return Err(WorkspaceExportError::MissingContent("document tags".into()));
    }
    let tags = assignment
      .tag_ids
      .into_iter()
      .map(|id| {
        catalog_by_id
          .get(&id)
          .cloned()
          .ok_or_else(|| WorkspaceExportError::MissingContent("document tag".into()))
      })
      .collect::<Result<Vec<_>, _>>()?;
    result.insert(assignment.external_id, tags);
  }
  Ok(result)
}

fn canonical_metadata_properties(
  projection: &DocumentMetadataProjection,
) -> (BTreeMap<String, serde_json::Value>, BTreeSet<String>) {
  let document_fields = projection
    .fields
    .iter()
    .filter(|field| field.source == DocumentMetadataSource::Document)
    .filter(|field| canonical_metadata_key(&field.key));
  let mut values = BTreeMap::new();
  let mut keys = BTreeSet::new();
  for field in document_fields {
    keys.insert(field.key.clone());
    if let Some(value) = canonical_metadata_property(field) {
      values.insert(field.key.clone(), value);
    }
  }
  (values, keys)
}

fn canonical_metadata_key(key: &str) -> bool {
  matches!(
    key,
    "status"
      | "documentType"
      | "classification"
      | "retentionPolicy"
      | "language"
      | "documentNumber"
      | "reviewDueAt"
      | "validFrom"
      | "validUntil"
  )
}

fn canonical_metadata_property(field: &DocumentMetadataFieldValue) -> Option<serde_json::Value> {
  match field.key.as_str() {
    "status" | "documentType" | "classification" | "retentionPolicy" | "language" => field
      .reference
      .as_ref()
      .map(|reference| serde_json::Value::String(reference.key.clone())),
    "documentNumber" => field
      .text_value
      .as_ref()
      .filter(|value| !value.is_empty())
      .cloned()
      .map(serde_json::Value::String),
    "reviewDueAt" | "validFrom" | "validUntil" => field
      .timestamp_value
      .map(|value| serde_json::Value::String(value.to_rfc3339())),
    _ => None,
  }
}
