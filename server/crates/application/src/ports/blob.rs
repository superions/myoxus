//! Blob-domain port types and the [`BlobStore`] trait.
//!
//! This module defines the DTOs and the higher-level `BlobStore` abstraction
//! used by blob application services.  The `BlobStore` operates on domain
//! entities (metadata records, multipart state, comment attachments) while the
//! lower-level [`super::BlobStoragePort`] handles raw byte I/O with the object
//! store.

use crate::auth::AuthResult;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use tracing::instrument;
use uuid::Uuid;

/// Lifecycle state of a blob upload.
///
/// New blobs start as `Pending` and progress to `Completed` once the bytes
/// land in the object store.  Failed uploads are recorded with `Failed` so
/// that garbage collection can reclaim any partial data.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum BlobStatus {
  /// The metadata record has been created but no bytes have been uploaded yet.
  Pending,
  /// A multipart upload is in progress.
  Uploading,
  /// All bytes have been written and the blob is readable.
  Completed,
  /// The upload was aborted or encountered a non-retryable error.
  Failed,
}

/// Metadata record for a stored binary blob.
///
/// This mirrors the `blobs` database row and is the primary DTO returned by
/// `BlobStore` methods.
#[derive(Debug, Clone)]
pub struct BlobMetadata {
  /// Primary key of the blob record.
  pub blob_id: Uuid,
  /// Workspace that owns this blob.
  pub workspace_id: Uuid,
  /// Object-store key (path) of the blob.
  pub key: String,
  /// Size in bytes.
  pub size: u64,
  /// MIME type.
  pub mime: String,
  /// Optional SHA-256 or other checksum hex string for integrity verification.
  pub checksum: Option<String>,
  /// Current upload lifecycle state.
  pub status: BlobStatus,
  /// Provider-issued multipart upload ID, present while status is `Uploading`.
  pub upload_id: Option<String>,
  /// When the blob metadata record was first created.
  pub created_at: chrono::DateTime<chrono::Utc>,
  /// When the blob metadata was last updated.
  pub updated_at: chrono::DateTime<chrono::Utc>,
  /// Soft-delete timestamp; `None` while the blob is live.
  pub deleted_at: Option<chrono::DateTime<chrono::Utc>>,
}

/// Storage projection required to download one authorized comment attachment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentAttachmentDownload {
  pub storage_key: String,
  pub mime_type: String,
  pub size_bytes: u64,
}

/// A single part that has been uploaded as part of a multipart blob upload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultipartUploadedPart {
  /// One-based part index.
  pub part_number: i32,
  /// ETag string returned by the object store for this part (used to complete
  /// the upload).
  pub etag: String,
}

/// Authoritative top-level object-storage namespace classification.
///
/// Every object key in the primary [`super::BlobStoragePort`] belongs to one of
/// these known namespaces (or [`Self::Unknown`], which orphan detection and GC
/// always preserve fail-closed).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StorageObjectNamespace {
  /// Workspace-scoped blobs (`{workspace_id}/{key}`, including `{workspace_id}/pdf-export/{blob_id}`).
  WorkspaceBlob,
  /// Multipart staging chunks (`{workspace_id}/multipart/{upload_id}/...` and `__multipart/{upload_id}/...`).
  MultipartStaging,
  /// Git-Sync staged uploads (`git-sync-staging/{profile_id}/{uuid}`).
  GitSyncStaging,
  /// Cross-workspace content operation staging (`workspace-content/{op_id}/...`).
  WorkspaceContentStaging,
  /// Workspace import archive staging (`workspace-import/{actor_id}/{import_id}`).
  WorkspaceImportStaging,
  /// Ephemeral startup probe objects (`startup-probe/{uuid}.txt`).
  StartupProbe,
  /// User avatars (`avatars/{key}`).
  Avatars,
  /// Copilot generated files (`copilot-output/{workspace_id}/{user_id}/{file_id}`) and legacy `copilot/` prefix.
  Copilot,
  /// Root-level `pdf-export/{blob_id}` objects (active exports live under `{workspace_id}/pdf-export/{blob_id}`).
  PdfExport,
  /// PDF branding assets (`pdf-brand/{workspace_id}/{op_id}/{asset_kind}`).
  PdfBrand,
  /// Uploaded PDF and custom fonts (`pdf-fonts/...`).
  PdfFonts,
  /// Uploaded ICC color profiles (`pdf-icc/...`).
  PdfIcc,
  /// Uploaded PDF template source files (`pdf-templates/...`).
  PdfTemplates,
  /// Template registry bundles, previews, and derived `.../layouts/*.webp` previews (`template-registry/...`).
  TemplateRegistry,
  /// Immutable TextDocument packages (`text-doc-packages/{object_id}`).
  TextDocPackages,
  /// Unrecognized prefix — fail-closed (never classified as orphan or deleted by GC).
  Unknown,
}

impl StorageObjectNamespace {
  /// Classify a canonical relative object-storage key into its owning namespace.
  ///
  /// `copilot_storage_prefix` is the configured legacy Copilot storage prefix
  /// (default `"copilot/"`). Any unrecognized top-level prefix resolves to
  /// [`Self::Unknown`] so GC fails closed rather than deleting unknown operator data.
  pub fn classify(key: &str, copilot_storage_prefix: &str) -> Self {
    if key.starts_with("avatars/") {
      return Self::Avatars;
    }
    if key.starts_with("__multipart/") {
      return Self::MultipartStaging;
    }
    if key.starts_with("git-sync-staging/") {
      return Self::GitSyncStaging;
    }
    if key.starts_with("workspace-content/") {
      return Self::WorkspaceContentStaging;
    }
    if key.starts_with("workspace-import/") {
      return Self::WorkspaceImportStaging;
    }
    if key.starts_with("startup-probe/") {
      return Self::StartupProbe;
    }
    if key.starts_with("copilot-output/") {
      return Self::Copilot;
    }
    let trimmed_copilot = copilot_storage_prefix.trim_matches('/');
    if !trimmed_copilot.is_empty()
      && key
        .strip_prefix(trimmed_copilot)
        .is_some_and(|rest| rest.starts_with('/'))
    {
      return Self::Copilot;
    }
    if key.starts_with("pdf-export/") {
      return Self::PdfExport;
    }
    if key.starts_with("pdf-brand/") {
      return Self::PdfBrand;
    }
    if key.starts_with("pdf-fonts/") {
      return Self::PdfFonts;
    }
    if key.starts_with("pdf-icc/") {
      return Self::PdfIcc;
    }
    if key.starts_with("pdf-templates/") {
      return Self::PdfTemplates;
    }
    if key.starts_with("template-registry/") {
      return Self::TemplateRegistry;
    }
    if key.starts_with("text-doc-packages/") {
      return Self::TextDocPackages;
    }
    if let Some((first, rest)) = key.split_once('/')
      && !rest.is_empty()
      && Uuid::parse_str(first).is_ok()
    {
      if rest.starts_with("multipart/") {
        return Self::MultipartStaging;
      }
      return Self::WorkspaceBlob;
    }
    Self::Unknown
  }

  /// Stable snake_case identifier for metrics, logs, CLI, and Admin projections.
  pub const fn as_str(self) -> &'static str {
    match self {
      Self::WorkspaceBlob => "workspace_blob",
      Self::MultipartStaging => "multipart_staging",
      Self::GitSyncStaging => "git_sync_staging",
      Self::WorkspaceContentStaging => "workspace_content_staging",
      Self::WorkspaceImportStaging => "workspace_import_staging",
      Self::StartupProbe => "startup_probe",
      Self::Avatars => "avatars",
      Self::Copilot => "copilot",
      Self::PdfExport => "pdf_export",
      Self::PdfBrand => "pdf_brand",
      Self::PdfFonts => "pdf_fonts",
      Self::PdfIcc => "pdf_icc",
      Self::PdfTemplates => "pdf_templates",
      Self::TemplateRegistry => "template_registry",
      Self::TextDocPackages => "text_doc_packages",
      Self::Unknown => "unknown",
    }
  }
}

/// Fail-closed reference classification for a single object-storage key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageKeyReferenceStatus {
  /// Protected by at least one authoritative database reference.
  Referenced,
  /// Cannot be proven safe to delete (dirty global `document_blob_usage` fence
  /// or unrecognized object prefix).
  Fenced,
  /// Confirmed unreferenced across all authoritative database owners (subject
  /// to grace period and live transactional recheck before any deletion).
  Unreferenced,
}

/// Consistent point-in-time inventory of every authoritative object-storage
/// reference across PostgreSQL.
///
/// When `workspace_usage_fence_ready` is `false` (at least one row in
/// `document_blob_usage` has `dirty = true`), workspace-blob orphan detection
/// fails closed because an unprojected document may hold a cross-workspace
/// reference.
#[derive(Debug, Clone, Default)]
pub struct GlobalBlobReferenceSnapshot {
  /// `true` iff `NOT EXISTS (SELECT 1 FROM document_blob_usage WHERE dirty)`.
  pub workspace_usage_fence_ready: bool,
  /// Full relative object keys currently protected by an authoritative DB owner.
  pub live_storage_keys: HashSet<String>,
  /// Active multipart upload prefixes (`{workspace_id}/multipart/{upload_id}/`
  /// and `__multipart/{upload_id}/`).
  pub active_multipart_prefixes: HashSet<String>,
  /// Active cross-workspace content operation prefixes (`workspace-content/{op_id}/`).
  pub active_workspace_content_prefixes: HashSet<String>,
  /// Active workspace import staging prefixes (`workspace-import/{actor_id}/{import_id}/`).
  pub active_workspace_import_prefixes: HashSet<String>,
  /// Derived presentation layout preview prefixes (`template-registry/previews/.../layouts/`)
  /// protecting sibling `layouts/*.webp` previews for every live `template_revisions.preview_blob_id`.
  pub live_template_layout_prefixes: HashSet<String>,
  /// Count of distinct collected references per namespace (diagnostic summary).
  pub referenced_counts_by_namespace: BTreeMap<StorageObjectNamespace, usize>,
}

impl GlobalBlobReferenceSnapshot {
  /// Classify a single physical object key against this consistent snapshot.
  pub fn classify_key(
    &self,
    key: &str,
    copilot_storage_prefix: &str,
  ) -> (StorageObjectNamespace, StorageKeyReferenceStatus) {
    let namespace = StorageObjectNamespace::classify(key, copilot_storage_prefix);
    let status = match namespace {
      StorageObjectNamespace::Unknown => StorageKeyReferenceStatus::Fenced,
      StorageObjectNamespace::WorkspaceBlob => {
        if !self.workspace_usage_fence_ready {
          StorageKeyReferenceStatus::Fenced
        } else if self.live_storage_keys.contains(key) {
          StorageKeyReferenceStatus::Referenced
        } else {
          StorageKeyReferenceStatus::Unreferenced
        }
      }
      StorageObjectNamespace::MultipartStaging => {
        if self
          .active_multipart_prefixes
          .iter()
          .any(|prefix| key.starts_with(prefix))
        {
          StorageKeyReferenceStatus::Referenced
        } else {
          StorageKeyReferenceStatus::Unreferenced
        }
      }
      StorageObjectNamespace::WorkspaceContentStaging => {
        if self.live_storage_keys.contains(key)
          || self
            .active_workspace_content_prefixes
            .iter()
            .any(|prefix| key.starts_with(prefix))
        {
          StorageKeyReferenceStatus::Referenced
        } else {
          StorageKeyReferenceStatus::Unreferenced
        }
      }
      StorageObjectNamespace::WorkspaceImportStaging => {
        if self.live_storage_keys.contains(key)
          || self
            .active_workspace_import_prefixes
            .iter()
            .any(|prefix| key.starts_with(prefix))
        {
          StorageKeyReferenceStatus::Referenced
        } else {
          StorageKeyReferenceStatus::Unreferenced
        }
      }
      StorageObjectNamespace::TemplateRegistry => {
        if self.live_storage_keys.contains(key)
          || self
            .live_template_layout_prefixes
            .iter()
            .any(|prefix| key.starts_with(prefix))
        {
          StorageKeyReferenceStatus::Referenced
        } else {
          StorageKeyReferenceStatus::Unreferenced
        }
      }
      StorageObjectNamespace::StartupProbe => StorageKeyReferenceStatus::Unreferenced,
      StorageObjectNamespace::GitSyncStaging
      | StorageObjectNamespace::Avatars
      | StorageObjectNamespace::Copilot
      | StorageObjectNamespace::PdfExport
      | StorageObjectNamespace::PdfBrand
      | StorageObjectNamespace::PdfFonts
      | StorageObjectNamespace::PdfIcc
      | StorageObjectNamespace::PdfTemplates
      | StorageObjectNamespace::TextDocPackages => {
        if self.live_storage_keys.contains(key) {
          StorageKeyReferenceStatus::Referenced
        } else {
          StorageKeyReferenceStatus::Unreferenced
        }
      }
    };
    (namespace, status)
  }
}

/// Read-only port exposing the authoritative global object-storage reference
/// inventory across PostgreSQL.
///
/// Implementations must collect all references and evaluate the global
/// `document_blob_usage` dirty fence inside one consistent read-only snapshot,
/// and enforce canonical lock order (`workspace_storage_stats FOR UPDATE` before
/// `blobs` / `git_sync_blob_promotions`) during live single-key verification.
#[async_trait]
pub trait BlobReferenceInventoryPort: Send + Sync {
  /// Capture a consistent point-in-time inventory of every live object-storage
  /// reference across workspaces and global namespaces.
  async fn collect_global_references(&self, copilot_storage_prefix: &str) -> AuthResult<GlobalBlobReferenceSnapshot>;

  /// Perform a live, fail-closed reference verification for one object key
  /// immediately prior to GC deletion.
  async fn check_storage_key_status(
    &self,
    storage_key: &str,
    copilot_storage_prefix: &str,
  ) -> AuthResult<StorageKeyReferenceStatus>;
}

/// A soft-deleted blob that is eligible for object-store garbage collection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobGcCandidate {
  /// Workspace that owns the blob.
  pub workspace_id: Uuid,
  /// Object-store key to delete.
  pub key: String,
  /// When the blob was soft-deleted (used to enforce a grace period).
  pub deleted_at: DateTime<Utc>,
}

/// A validated, canonicalised blob object-store key.
///
/// Construction via [`BlobKey::parse`] enforces the path restrictions that
/// prevent path-traversal and other injection attacks against the object store.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct BlobKey(String);

impl BlobKey {
  /// Parse and validate a raw key string.
  ///
  /// Returns `Err` if the key is empty, contains `..` segments, starts or
  /// ends with `/`, uses `\` as a separator, or contains any empty path
  /// segment.
  #[instrument]
  pub fn parse(raw: &str) -> Result<Self, String> {
    let key = raw.trim();
    if key.is_empty() {
      return Err("blob key must not be empty".to_string());
    }
    if key.contains('\\') || key.starts_with('/') || key.ends_with('/') || key.contains("..") {
      return Err("blob key contains invalid path segments".to_string());
    }
    if key.split('/').any(|segment| segment.is_empty() || segment == ".") {
      return Err("blob key contains invalid separators".to_string());
    }
    Ok(Self(key.to_string()))
  }

  /// Return the validated key string as a `&str`.
  pub fn as_str(&self) -> &str {
    &self.0
  }

  /// Physical object key used by normal workspace blob reads and writes.
  /// Metadata and document references keep the workspace-relative key.
  pub fn storage_key(&self, workspace_id: Uuid) -> String {
    format!("{workspace_id}/{}", self.0)
  }
}

/// Typed object-storage port for immutable `TextDocument` packages stored under
/// `StorageObjectNamespace::TextDocPackages` (`text-doc-packages/{object_id}`).
#[async_trait]
pub trait TextDocPackageStoragePort: Send + Sync {
  /// Store an immutable Word package under a fresh `text-doc-packages/{object_id}`
  /// key, returning `(object_key, sha256, package_bytes)`.
  async fn put_package(
    &self,
    bytes: &[u8],
  ) -> Result<(String, [u8; 32], u64), myoxus_domain::repositories::RepositoryError>;
  /// Download an immutable Word package by its `text-doc-packages/{object_id}` key.
  async fn get_package(&self, object_key: &str) -> Result<Vec<u8>, myoxus_domain::repositories::RepositoryError>;
  /// Delete an unreferenced Word package object idempotently.
  async fn delete_package(&self, object_key: &str) -> Result<(), myoxus_domain::repositories::RepositoryError>;
}

/// In-memory [`TextDocPackageStoragePort`] implementation for isolated unit tests.
#[derive(Debug, Default)]
pub struct InMemoryTextDocPackageStore {
  objects: std::sync::Mutex<std::collections::HashMap<String, Vec<u8>>>,
}

impl InMemoryTextDocPackageStore {
  pub fn new() -> Self {
    Self::default()
  }

  /// Return the number of stored package objects.
  pub fn len(&self) -> usize {
    self.objects.lock().map(|g| g.len()).unwrap_or(0)
  }

  pub fn is_empty(&self) -> bool {
    self.len() == 0
  }

  pub fn contains_key(&self, key: &str) -> bool {
    self.objects.lock().map(|g| g.contains_key(key)).unwrap_or(false)
  }
}

#[async_trait]
impl TextDocPackageStoragePort for InMemoryTextDocPackageStore {
  async fn put_package(
    &self,
    bytes: &[u8],
  ) -> Result<(String, [u8; 32], u64), myoxus_domain::repositories::RepositoryError> {
    use myoxus_domain::repositories::RepositoryError;
    use myoxus_domain::text_doc::TEXT_DOC_MAX_PACKAGE_BYTES;
    use sha2::{Digest, Sha256};

    let size = u64::try_from(bytes.len())
      .map_err(|_| RepositoryError::Validation("word document package exceeds byte limit".into()))?;
    if size == 0 || size > TEXT_DOC_MAX_PACKAGE_BYTES {
      return Err(RepositoryError::Validation(
        "word document package size must be between 1 and 104857600 bytes".into(),
      ));
    }
    let sha256: [u8; 32] = Sha256::digest(bytes).into();
    let key = format!("text-doc-packages/{}", Uuid::new_v4());
    let mut guard = self
      .objects
      .lock()
      .map_err(|_| RepositoryError::Storage("word doc package store mutex poisoned".into()))?;
    guard.insert(key.clone(), bytes.to_vec());
    Ok((key, sha256, size))
  }

  async fn get_package(&self, object_key: &str) -> Result<Vec<u8>, myoxus_domain::repositories::RepositoryError> {
    use myoxus_domain::repositories::RepositoryError;
    let guard = self
      .objects
      .lock()
      .map_err(|_| RepositoryError::Storage("word doc package store mutex poisoned".into()))?;
    guard
      .get(object_key)
      .cloned()
      .ok_or(RepositoryError::NotFound("text_doc_package"))
  }

  async fn delete_package(&self, object_key: &str) -> Result<(), myoxus_domain::repositories::RepositoryError> {
    use myoxus_domain::repositories::RepositoryError;
    let mut guard = self
      .objects
      .lock()
      .map_err(|_| RepositoryError::Storage("word doc package store mutex poisoned".into()))?;
    guard.remove(object_key);
    Ok(())
  }
}

/// Domain-level blob persistence and business-logic port.
///
/// Unlike [`super::BlobStoragePort`] (which deals with raw bytes), this trait
/// manages metadata rows, multipart upload bookkeeping, comment attachment
/// linking, and garbage-collection helpers.
#[async_trait]
pub trait BlobStore: Send + Sync {
  /// Insert a new blob metadata record with status [`BlobStatus::Pending`].
  async fn create_blob_metadata(
    &self,
    workspace_id: Uuid,
    key: &BlobKey,
    size: u64,
    mime: &str,
    checksum: Option<&str>,
  ) -> AuthResult<BlobMetadata>;
  /// Register metadata for bytes already committed by a trusted server-side
  /// producer. The row is immediately readable and therefore starts in the
  /// completed state.
  async fn register_completed_blob_metadata(
    &self,
    workspace_id: Uuid,
    key: &BlobKey,
    size: u64,
    mime: &str,
  ) -> AuthResult<()>;
  /// Retrieve the metadata for a workspace blob by key, or `None` if not
  /// found.
  async fn get_blob_metadata(&self, workspace_id: Uuid, key: &BlobKey) -> AuthResult<Option<BlobMetadata>>;
  /// Batch-fetch non-deleted blob metadata rows for `keys` in one query to
  /// prevent N+1 lookups during preview excerpt freshness checks.
  async fn get_blob_metadata_bulk(
    &self,
    workspace_id: Uuid,
    keys: &[BlobKey],
  ) -> AuthResult<std::collections::HashMap<String, BlobMetadata>> {
    let mut result = std::collections::HashMap::with_capacity(keys.len());
    for key in keys {
      if let Some(meta) = self.get_blob_metadata(workspace_id, key).await? {
        result.insert(key.as_str().to_string(), meta);
      }
    }
    Ok(result)
  }
  /// Update the upload lifecycle status of a blob.
  async fn update_blob_status(&self, workspace_id: Uuid, key: &BlobKey, status: BlobStatus) -> AuthResult<()>;
  /// Atomically transition an in-flight (`pending` / `uploading`) blob upload
  /// to `completed` and persist bounded `extracted_search_text` (`<= 65536`
  /// UTF-8 bytes) in the same SQL statement. Fails closed if the row is absent
  /// or no longer in-flight.
  async fn complete_blob_upload_with_search_text(
    &self,
    workspace_id: Uuid,
    key: &BlobKey,
    extracted_search_text: Option<&str>,
  ) -> AuthResult<()> {
    let _ = extracted_search_text;
    self.update_blob_status(workspace_id, key, BlobStatus::Completed).await
  }
  /// Backfill bounded `extracted_search_text` on an already-`completed` blob
  /// without mutating `status` (safe for `from-blob` flows).
  async fn set_completed_blob_search_text(
    &self,
    workspace_id: Uuid,
    key: &BlobKey,
    extracted_search_text: &str,
  ) -> AuthResult<()> {
    let _ = (workspace_id, key, extracted_search_text);
    Ok(())
  }
  /// Persist the provider-issued multipart upload ID for tracking purposes.
  async fn set_upload_id(&self, workspace_id: Uuid, key: &BlobKey, upload_id: &str) -> AuthResult<()>;
  /// Hard-delete the metadata record for a blob (used on upload abort).
  async fn delete_blob_metadata(&self, workspace_id: Uuid, key: &BlobKey) -> AuthResult<()>;
  /// Record that a part has been uploaded (upsert by part number).
  async fn upsert_multipart_part(
    &self,
    workspace_id: Uuid,
    key: &BlobKey,
    upload_id: &str,
    part_number: i32,
    etag: &str,
  ) -> AuthResult<()>;
  /// Return all uploaded parts for a multipart session, ordered by part
  /// number.
  async fn list_multipart_parts(
    &self,
    workspace_id: Uuid,
    key: &BlobKey,
    upload_id: &str,
  ) -> AuthResult<Vec<MultipartUploadedPart>>;
  /// Remove all part tracking records for a multipart session (called after
  /// completion or abort).
  async fn clear_multipart_parts(&self, workspace_id: Uuid, key: &BlobKey, upload_id: &str) -> AuthResult<()>;
  /// Create a `comment_attachments` row linking a blob key to a workspace /
  /// document.  Called before a comment is posted so the attachment can be
  /// validated.
  async fn bind_comment_attachment(
    &self,
    workspace_id: Uuid,
    doc_id: Uuid,
    key: &BlobKey,
    mime: &str,
    size: u64,
    created_by: Uuid,
  ) -> AuthResult<()>;
  /// Associate a previously bound comment attachment with a specific comment
  /// ID.  Returns `true` if the attachment was updated, `false` if not found.
  async fn attach_comment_attachment_to_comment(
    &self,
    workspace_id: Uuid,
    doc_id: Uuid,
    comment_id: Uuid,
    key: &BlobKey,
    user_id: Uuid,
  ) -> AuthResult<bool>;
  /// Resolve attachment storage metadata within its workspace/document scope.
  async fn get_comment_attachment_download(
    &self,
    workspace_id: Uuid,
    doc_id: Uuid,
    key: &BlobKey,
  ) -> AuthResult<Option<CommentAttachmentDownload>>;
  /// Soft-delete a blob by setting `deleted_at`.  Returns `true` if the blob
  /// was found and marked deleted.
  async fn soft_delete_blob_metadata(&self, workspace_id: Uuid, key: &BlobKey, when: DateTime<Utc>)
  -> AuthResult<bool>;
  /// Remove the metadata record entirely from the database (called by GC after
  /// the object-store object has been removed).  Returns `true` if a row was
  /// deleted.
  async fn hard_delete_blob_metadata(&self, workspace_id: Uuid, key: &BlobKey) -> AuthResult<bool>;
  /// Atomically purge one soft-deleted blob (metadata + storage object),
  /// serialized against concurrent workspace storage accounting and Git-Sync
  /// blob revival / promotion so active or reviving objects are never deleted.
  async fn purge_deleted_blob_atomically(
    &self,
    storage: &dyn super::BlobStoragePort,
    workspace_id: Uuid,
    key: &BlobKey,
  ) -> AuthResult<bool> {
    let storage_key = key.storage_key(workspace_id);
    if storage.delete_blob(&storage_key).await.is_err() {
      return Ok(false);
    }
    self.hard_delete_blob_metadata(workspace_id, key).await
  }
  /// Return blobs whose `deleted_at` is older than `deleted_before`, up to
  /// `limit` results.  Used by the GC worker to find objects to purge.
  async fn list_retention_gc_candidates(
    &self,
    deleted_before: DateTime<Utc>,
    limit: i64,
  ) -> AuthResult<Vec<BlobGcCandidate>>;
  /// List blobs for a workspace.  Pass `include_deleted = true` to include
  /// soft-deleted entries.
  async fn list_workspace_blobs(
    &self,
    workspace_id: Uuid,
    limit: i64,
    offset: i64,
    include_deleted: bool,
  ) -> AuthResult<Vec<BlobMetadata>>;
  /// Begin an explicit removal only if the current usage snapshot permits it.
  /// Dropping the reservation rolls back the metadata removal on object-store failure.
  async fn reserve_unused_removal(&self, _workspace: Uuid, _key: &BlobKey) -> AuthResult<Box<dyn ReservedBlobRemoval>> {
    Err(crate::auth::AuthError::Storage(
      "blob usage projection unavailable".into(),
    ))
  }
  /// Begin a hard-delete removal serialized under `workspace_storage_stats FOR UPDATE`,
  /// rejecting any blob pinned in `doc_history_blob_pins` before external storage delete.
  ///
  /// Returns `Ok(None)` by default so unit test mocks fall back to `hard_delete_blob`.
  async fn reserve_hard_delete_removal(
    &self,
    _workspace: Uuid,
    _key: &BlobKey,
  ) -> AuthResult<Option<Box<dyn ReservedBlobRemoval>>> {
    Ok(None)
  }
  /// `None` means document coverage is incomplete, never an empty inventory.
  async fn unused_blob_page(
    &self,
    _workspace: Uuid,
    _offset: i64,
    _limit: i64,
    _keys: Option<&[String]>,
  ) -> AuthResult<Option<(i64, Vec<BlobMetadata>)>> {
    Err(crate::auth::AuthError::Storage(
      "blob usage projection unavailable".into(),
    ))
  }
  /// Return every object-store key that must be removed with a workspace.
  /// This administrative projection is intentionally not paginated.
  async fn list_workspace_blob_keys_for_deletion(&self, workspace_id: Uuid) -> AuthResult<Vec<String>>;
  /// Return the total byte count of all blobs in a workspace.  Pass
  /// `include_deleted = true` to include soft-deleted blobs in the sum.
  async fn sum_workspace_blob_size(&self, workspace_id: Uuid, include_deleted: bool) -> AuthResult<u64>;
  /// Return active blob bytes across all active workspaces linked to a user.
  async fn sum_user_workspace_blob_size(&self, _user_id: Uuid) -> AuthResult<u64> {
    Ok(0)
  }
  /// Remove both the object-store object and the metadata row for a blob.
  /// Returns `true` if anything was removed.
  async fn hard_delete_blob(&self, workspace_id: Uuid, key: &BlobKey) -> AuthResult<bool>;
  /// Soft-delete all blobs in a workspace whose `deleted_at` is before
  /// `deleted_before`, then return them as [`BlobGcCandidate`] entries so the
  /// caller can remove the corresponding object-store objects.
  async fn release_deleted_blobs_in_workspace(
    &self,
    workspace_id: Uuid,
    deleted_before: DateTime<Utc>,
    limit: i64,
  ) -> AuthResult<Vec<BlobGcCandidate>>;
}

#[async_trait]
pub trait ReservedBlobRemoval: Send {
  fn had_row(&self) -> bool {
    true
  }
  async fn commit(self: Box<Self>) -> AuthResult<()>;
}

// ─── Null Store (for ApiState::new() and tests that don't exercise blobs) ────

/// No-op [`BlobStore`] that returns empty results for reads and succeeds
/// silently for writes.  Used as the default in `ApiState::new()` so that
/// no real database connection is required.
pub struct NullBlobStore;

#[async_trait]
impl BlobStore for NullBlobStore {
  async fn create_blob_metadata(
    &self,
    _workspace_id: Uuid,
    _key: &BlobKey,
    _size: u64,
    _mime: &str,
    _checksum: Option<&str>,
  ) -> AuthResult<BlobMetadata> {
    Err(crate::auth::AuthError::Storage("NullBlobStore: not connected".into()))
  }
  async fn register_completed_blob_metadata(
    &self,
    _workspace_id: Uuid,
    _key: &BlobKey,
    _size: u64,
    _mime: &str,
  ) -> AuthResult<()> {
    Ok(())
  }
  async fn get_blob_metadata(&self, _workspace_id: Uuid, _key: &BlobKey) -> AuthResult<Option<BlobMetadata>> {
    Ok(None)
  }
  async fn update_blob_status(&self, _workspace_id: Uuid, _key: &BlobKey, _status: BlobStatus) -> AuthResult<()> {
    Ok(())
  }
  async fn set_upload_id(&self, _workspace_id: Uuid, _key: &BlobKey, _upload_id: &str) -> AuthResult<()> {
    Ok(())
  }
  async fn delete_blob_metadata(&self, _workspace_id: Uuid, _key: &BlobKey) -> AuthResult<()> {
    Ok(())
  }
  async fn upsert_multipart_part(
    &self,
    _workspace_id: Uuid,
    _key: &BlobKey,
    _upload_id: &str,
    _part_number: i32,
    _etag: &str,
  ) -> AuthResult<()> {
    Ok(())
  }
  async fn list_multipart_parts(
    &self,
    _workspace_id: Uuid,
    _key: &BlobKey,
    _upload_id: &str,
  ) -> AuthResult<Vec<MultipartUploadedPart>> {
    Ok(vec![])
  }
  async fn clear_multipart_parts(&self, _workspace_id: Uuid, _key: &BlobKey, _upload_id: &str) -> AuthResult<()> {
    Ok(())
  }
  async fn bind_comment_attachment(
    &self,
    _workspace_id: Uuid,
    _doc_id: Uuid,
    _key: &BlobKey,
    _mime: &str,
    _size: u64,
    _created_by: Uuid,
  ) -> AuthResult<()> {
    Ok(())
  }
  async fn attach_comment_attachment_to_comment(
    &self,
    _workspace_id: Uuid,
    _doc_id: Uuid,
    _comment_id: Uuid,
    _key: &BlobKey,
    _user_id: Uuid,
  ) -> AuthResult<bool> {
    Ok(false)
  }
  async fn get_comment_attachment_download(
    &self,
    _workspace_id: Uuid,
    _doc_id: Uuid,
    _key: &BlobKey,
  ) -> AuthResult<Option<CommentAttachmentDownload>> {
    Ok(None)
  }
  async fn soft_delete_blob_metadata(
    &self,
    _workspace_id: Uuid,
    _key: &BlobKey,
    _when: DateTime<Utc>,
  ) -> AuthResult<bool> {
    Ok(false)
  }
  async fn hard_delete_blob_metadata(&self, _workspace_id: Uuid, _key: &BlobKey) -> AuthResult<bool> {
    Ok(false)
  }
  async fn list_retention_gc_candidates(
    &self,
    _deleted_before: DateTime<Utc>,
    _limit: i64,
  ) -> AuthResult<Vec<BlobGcCandidate>> {
    Ok(vec![])
  }
  async fn list_workspace_blobs(
    &self,
    _workspace_id: Uuid,
    _limit: i64,
    _offset: i64,
    _include_deleted: bool,
  ) -> AuthResult<Vec<BlobMetadata>> {
    Ok(vec![])
  }
  async fn list_workspace_blob_keys_for_deletion(&self, _workspace_id: Uuid) -> AuthResult<Vec<String>> {
    Ok(vec![])
  }
  async fn sum_workspace_blob_size(&self, _workspace_id: Uuid, _include_deleted: bool) -> AuthResult<u64> {
    Ok(0)
  }
  async fn hard_delete_blob(&self, _workspace_id: Uuid, _key: &BlobKey) -> AuthResult<bool> {
    Ok(false)
  }
  async fn release_deleted_blobs_in_workspace(
    &self,
    _workspace_id: Uuid,
    _deleted_before: DateTime<Utc>,
    _limit: i64,
  ) -> AuthResult<Vec<BlobGcCandidate>> {
    Ok(vec![])
  }
}

#[cfg(test)]
mod tests {
  use super::{BlobKey, GlobalBlobReferenceSnapshot, StorageKeyReferenceStatus, StorageObjectNamespace};
  use uuid::Uuid;

  #[test]
  fn blob_key_parser_accepts_canonical_keys() {
    assert!(BlobKey::parse("hello.txt").is_ok());
    assert!(BlobKey::parse("workspace/a/b/c.bin").is_ok());
  }

  #[test]
  fn blob_key_parser_rejects_path_tricks_and_empty_values() {
    assert!(BlobKey::parse("").is_err());
    assert!(BlobKey::parse("   ").is_err());
    assert!(BlobKey::parse("../secret").is_err());
    assert!(BlobKey::parse("/abs/path").is_err());
    assert!(BlobKey::parse("a//b").is_err());
    assert!(BlobKey::parse("a/./b").is_err());
    assert!(BlobKey::parse("a\\b").is_err());
  }

  #[test]
  fn storage_namespace_classification_covers_all_known_prefixes_and_fails_closed() {
    let ws = Uuid::new_v4();
    assert_eq!(
      StorageObjectNamespace::classify(&format!("{ws}/attachments/a.png"), "copilot/"),
      StorageObjectNamespace::WorkspaceBlob
    );
    assert_eq!(
      StorageObjectNamespace::classify(&format!("{ws}/pdf-export/{}", Uuid::new_v4()), "copilot/"),
      StorageObjectNamespace::WorkspaceBlob
    );
    assert_eq!(
      StorageObjectNamespace::classify(&format!("{ws}/multipart/u1/00001"), "copilot/"),
      StorageObjectNamespace::MultipartStaging
    );
    assert_eq!(
      StorageObjectNamespace::classify("__multipart/u1/00001", "copilot/"),
      StorageObjectNamespace::MultipartStaging
    );
    assert_eq!(
      StorageObjectNamespace::classify("git-sync-staging/p1/u1", "copilot/"),
      StorageObjectNamespace::GitSyncStaging
    );
    assert_eq!(
      StorageObjectNamespace::classify("workspace-content/op1/objects/abc", "copilot/"),
      StorageObjectNamespace::WorkspaceContentStaging
    );
    assert_eq!(
      StorageObjectNamespace::classify("workspace-import/actor1/imp1", "copilot/"),
      StorageObjectNamespace::WorkspaceImportStaging
    );
    assert_eq!(
      StorageObjectNamespace::classify("startup-probe/probe.txt", "copilot/"),
      StorageObjectNamespace::StartupProbe
    );
    assert_eq!(
      StorageObjectNamespace::classify("avatars/u1.png", "copilot/"),
      StorageObjectNamespace::Avatars
    );
    assert_eq!(
      StorageObjectNamespace::classify("copilot-output/ws/u/f", "copilot/"),
      StorageObjectNamespace::Copilot
    );
    assert_eq!(
      StorageObjectNamespace::classify("copilot/legacy-file", "copilot/"),
      StorageObjectNamespace::Copilot
    );
    assert_eq!(
      StorageObjectNamespace::classify("pdf-export/1234", "copilot/"),
      StorageObjectNamespace::PdfExport
    );
    assert_eq!(
      StorageObjectNamespace::classify("pdf-brand/ws/op/logo", "copilot/"),
      StorageObjectNamespace::PdfBrand
    );
    assert_eq!(
      StorageObjectNamespace::classify("pdf-fonts/op/sha.ttf", "copilot/"),
      StorageObjectNamespace::PdfFonts
    );
    assert_eq!(
      StorageObjectNamespace::classify("pdf-icc/op/sha.icc", "copilot/"),
      StorageObjectNamespace::PdfIcc
    );
    assert_eq!(
      StorageObjectNamespace::classify("pdf-templates/tpl/main.typ", "copilot/"),
      StorageObjectNamespace::PdfTemplates
    );
    assert_eq!(
      StorageObjectNamespace::classify(
        "template-registry/previews/deck/1.0.0/abc/layouts/two-column.webp",
        "copilot/"
      ),
      StorageObjectNamespace::TemplateRegistry
    );
    assert_eq!(
      StorageObjectNamespace::classify("text-doc-packages/00000000-0000-0000-0000-000000000001", "copilot/"),
      StorageObjectNamespace::TextDocPackages
    );
    assert_eq!(
      StorageObjectNamespace::classify("custom-untracked/file.bin", "copilot/"),
      StorageObjectNamespace::Unknown
    );
  }

  #[test]
  fn dirty_fence_protects_workspace_blobs_and_unknown_prefixes_fail_closed() {
    let ws = Uuid::new_v4();
    let mut snapshot = GlobalBlobReferenceSnapshot {
      workspace_usage_fence_ready: false,
      ..Default::default()
    };
    snapshot
      .live_template_layout_prefixes
      .insert("template-registry/previews/deck/1.0.0/abc/layouts/".to_string());

    assert_eq!(
      snapshot.classify_key(&format!("{ws}/unreferenced.bin"), "copilot/"),
      (StorageObjectNamespace::WorkspaceBlob, StorageKeyReferenceStatus::Fenced)
    );
    assert_eq!(
      snapshot.classify_key("custom-operator-dir/keep.bin", "copilot/"),
      (StorageObjectNamespace::Unknown, StorageKeyReferenceStatus::Fenced)
    );
    assert_eq!(
      snapshot.classify_key(
        "template-registry/previews/deck/1.0.0/abc/layouts/title.webp",
        "copilot/"
      ),
      (
        StorageObjectNamespace::TemplateRegistry,
        StorageKeyReferenceStatus::Referenced
      )
    );
  }
}
