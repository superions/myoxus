// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Authoritative `TextDocService` for native collaborative Text documents
//! (`DocEditorKind::TextDocument`).
//!
//! Enforces permission-first access control (before and after reads),
//! `StorageObjectNamespace::TextDocPackages` isolation, safe zero-copy vs
//! materialized duplication/instantiation without comment or protection leaks,
//! audited in-place password unlock in zeroized memory, and fail-closed
//! `.docx` materialization.

use std::collections::BTreeMap;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use craft_docx::{Flavor, PasswordCheck, WriteOptions};
use myoxus_domain::audit::{AuditActor, AuditCategory, AuditEvent, AuditTarget};
use myoxus_domain::entities::DocKind;
use myoxus_domain::permission::{DocAction, WorkspaceAction};
use myoxus_domain::text_doc::{
  TEXT_DOC_MAX_PACKAGE_BYTES, TextDocPackageFlavor, TextDocPackageRef, TextDocProtectedFlags,
};
use sha2::{Digest, Sha256};
use tracing::instrument;
use uuid::Uuid;
use zeroize::Zeroizing;

use super::comments::{build_doc_comment_content, extract_comment_plain_text, extract_imported_text_doc_comments};
use super::comments_overlay::{OverlayCommentRecord, PostgresTextDocCommentsOverlay};
use super::import::{
  TextDocImportDiagnostics, TextDocImportError, build_blank_text_document, clear_yjs_protection_settings,
  doc_has_comment_anchors, prepare_text_doc_import, reset_core_props_for_instantiation, settings_has_password_hash,
  strip_all_protection, strip_digital_signatures, strip_document_comments,
};
use super::materialize::{
  MaterializeTextDocOptions, MaterializedTextDoc, TextDocCommentsOverlay, TextDocMaterializeError,
  materialize_text_doc_bytes, materialize_text_doc_to_model,
};
use super::yjs_seed::{TextDocSeed, seed_text_doc_yjs};
use crate::audit::AuditRecorder;
use crate::auth::{AuthError, AuthResult, AuthStore};
use crate::comment::{CommentStore, NewComment};
use crate::doc::{DocService, PageLifecycleCommit};
use crate::docx::shared::{SharedOfficeLimits, inspect_ooxml_word_package, read_shared_ooxml_bounded};
use crate::mime_policy::MimePolicyConfig;
use crate::permission::{AccessController, DocResource, PermissionService, WorkspaceResource};
use crate::ports::blob::{BlobKey, TextDocPackageStoragePort};
use crate::ports::blob_service::{AttachmentBlobError, BlobService};
use myoxus_domain::entities::ExternalCommentAuthor;

/// Selects which package snapshot of a `TextDocument` to load.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextDocPackageSelection {
  Current,
  Original,
  History(i64),
}

/// Persisted `document_text_docs` + selected `document_text_doc_packages` record
/// loaded consistently in one database statement.
#[derive(Clone, Debug)]
pub struct TextDocStoredRecord {
  pub doc_id: Uuid,
  pub workspace_id: Uuid,
  pub title: String,
  pub doc_kind: DocKind,
  pub original_package_id: Uuid,
  pub head_package_id: Uuid,
  pub edited: bool,
  pub protected_flags: TextDocProtectedFlags,
  pub selected_package: TextDocPackageRef,
  pub sequence: i64,
  pub updated_at: DateTime<Utc>,
  pub has_postgres_comments: bool,
  pub history_snapshot: Option<Vec<u8>>,
  pub history_is_original: bool,
}

/// Payload persisted atomically when clearing `w:documentProtection` in place.
#[derive(Clone, Debug)]
pub struct TextDocProtectionUnlockWrite {
  pub expected_head_package_id: Uuid,
  pub expected_sequence: i64,
  pub package_id: Uuid,
  pub object_key: String,
  pub package_sha256: [u8; 32],
  pub package_bytes: u64,
  pub source_format: String,
  pub package_flavor: TextDocPackageFlavor,
  pub yjs_delta: Vec<u8>,
}

/// Committed result of an in-place protection password unlock.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextDocProtectionUnlockCommit {
  pub doc_id: Uuid,
  pub head_package_id: Uuid,
  pub sequence: i64,
}

/// Options for creating a new blank `TextDocument`.
#[derive(Clone, Debug)]
pub struct BlankTextDocOptions {
  pub title: String,
  pub folder_id: Option<String>,
  pub locale: Option<String>,
  pub body_font: Option<String>,
  pub heading_font: Option<String>,
  pub doc_kind: Option<DocKind>,
}

/// Request payload for uploading an Office word-processing file as a native `TextDocument`.
pub struct UploadTextDocRequest {
  pub filename: String,
  pub declared_mime: String,
  pub bytes: Vec<u8>,
  pub title: Option<String>,
  pub folder_id: Option<String>,
  pub password: Option<Zeroizing<String>>,
  pub doc_kind: Option<DocKind>,
}

/// Result returned when creating, uploading, promoting, duplicating, or instantiating a `TextDocument`.
#[derive(Clone, Debug)]
pub struct CreatedTextDoc {
  pub commit: PageLifecycleCommit,
  pub package_id: Uuid,
  pub object_key: String,
  pub package_flavor: TextDocPackageFlavor,
  pub protected_flags: TextDocProtectedFlags,
  pub diagnostics: TextDocImportDiagnostics,
}

/// Authoritative application service owning `TextDocument` creation, import,
/// promotion, duplication, "Edit copy", `.dotx` instantiation, audited in-place
/// password unlock, and fail-closed materialization.
#[derive(Clone)]
pub struct TextDocService {
  documents: Arc<DocService>,
  permission: Arc<PermissionService>,
  blobs: Arc<BlobService>,
  packages: Arc<dyn TextDocPackageStoragePort>,
  audit: AuditRecorder,
  comments: Option<(Arc<dyn CommentStore>, Arc<dyn AuthStore>)>,
}

impl TextDocService {
  pub fn new(
    documents: Arc<DocService>,
    permission: Arc<PermissionService>,
    blobs: Arc<BlobService>,
    packages: Arc<dyn TextDocPackageStoragePort>,
    audit: AuditRecorder,
  ) -> Self {
    Self {
      documents,
      permission,
      blobs,
      packages,
      audit,
      comments: None,
    }
  }

  /// Attach optional Postgres comment + profile stores so `.docx` imports ingest
  /// external comment threads and materialization overlays live Postgres comments.
  pub fn with_comments(mut self, comments: Arc<dyn CommentStore>, auth: Arc<dyn AuthStore>) -> Self {
    self.comments = Some((comments, auth));
    self
  }

  /// Access the underlying [`DocService`].
  pub fn documents(&self) -> &Arc<DocService> {
    &self.documents
  }

  /// Access the underlying [`PermissionService`].
  pub fn permission(&self) -> &Arc<PermissionService> {
    &self.permission
  }

  /// Access the underlying [`BlobService`].
  pub fn blobs(&self) -> &Arc<BlobService> {
    &self.blobs
  }

  /// Access the underlying [`TextDocPackageStoragePort`].
  pub fn packages(&self) -> &Arc<dyn TextDocPackageStoragePort> {
    &self.packages
  }

  /// Access the underlying [`AuditRecorder`].
  pub fn audit(&self) -> &AuditRecorder {
    &self.audit
  }

  /// Read a `TextDocument` record with permission-first and post-read ACL checks.
  #[instrument(skip_all, fields(workspace_id = %source.workspace_id, doc_id = %source.doc_id))]
  pub async fn read_record(
    &self,
    source: &DocResource,
    selection: TextDocPackageSelection,
  ) -> AuthResult<TextDocStoredRecord> {
    self.permission.assert(source, DocAction::Read).await?;
    let record = self
      .documents
      .load
      .text_doc_record(source.workspace_id, source.doc_id, selection)
      .await?;
    self.permission.assert(source, DocAction::Read).await?;
    Ok(record)
  }

  /// Read verified package bytes from `StorageObjectNamespace::TextDocPackages`,
  /// verifying SHA-256 integrity and size bounds.
  #[instrument(skip_all, fields(object_key = %package.object_key))]
  pub async fn read_verified_package_bytes(&self, package: &TextDocPackageRef) -> AuthResult<Vec<u8>> {
    let bytes = self
      .packages
      .get_package(&package.object_key)
      .await
      .map_err(|e| AuthError::Storage(format!("failed to read word doc package: {e}")))?;
    if bytes.is_empty()
      || (bytes.len() as u64) > TEXT_DOC_MAX_PACKAGE_BYTES
      || Sha256::digest(&bytes)[..] != package.package_sha256
    {
      return Err(AuthError::Storage(
        "stored word document package failed integrity check".into(),
      ));
    }
    Ok(bytes)
  }

  /// Load workspace-stored image/SVG blobs referenced by `yjs_bytes` (only those
  /// owned by `workspace_id`, strictly without external network fetches), under
  /// bounded cumulative byte and blob-count caps, propagating real storage errors.
  pub async fn load_workspace_media_for_yjs(
    &self,
    workspace_id: Uuid,
    yjs_bytes: &[u8],
  ) -> AuthResult<BTreeMap<String, Arc<Vec<u8>>>> {
    const MAX_MEDIA_BLOBS: usize = 1_000;
    let max_total_bytes = SharedOfficeLimits::IMPORT.max_total_bytes;

    let mut media = BTreeMap::new();
    if yjs_bytes.is_empty() {
      return Ok(media);
    }
    let ydoc = yrs::Doc::new();
    let Ok(update) = yrs::Update::decode_v1_with_limits(
      yjs_bytes,
      &yrs::updates::decoder::DecodeLimits::default().with_reject_trailing_bytes(true),
    ) else {
      return Ok(media);
    };
    {
      use yrs::Transact;
      if ydoc.transact_mut().apply_update(update).is_err() {
        return Ok(media);
      }
    }
    let qualified_keys = yjs::document_blob_keys_from_doc(workspace_id, &ydoc).map_err(AuthError::Storage)?;
    let prefix = format!("{workspace_id}/");
    let mut cumulative_bytes = 0u64;
    for qualified in qualified_keys {
      let Some(rel_key) = qualified.strip_prefix(&prefix) else {
        continue;
      };
      if media.len() >= MAX_MEDIA_BLOBS {
        return Err(AuthError::InvalidInput(
          "word document references too many workspace media blobs".into(),
        ));
      }
      let remaining = max_total_bytes.saturating_sub(cumulative_bytes);
      if remaining == 0 {
        return Err(AuthError::InvalidInput(
          "word document workspace media exceeds total byte budget".into(),
        ));
      }
      let Ok(blob_key) = BlobKey::parse(rel_key) else {
        continue;
      };
      let per_blob_cap = remaining.min(TEXT_DOC_MAX_PACKAGE_BYTES);
      match self
        .blobs
        .read_attachment_blob_bounded(workspace_id, &blob_key, per_blob_cap)
        .await
      {
        Ok(content) => {
          cumulative_bytes = cumulative_bytes.saturating_add(content.data.len() as u64);
          media.insert(rel_key.to_string(), Arc::new(content.data.to_vec()));
        }
        Err(AttachmentBlobError::NotFound | AttachmentBlobError::DisallowedKey | AttachmentBlobError::Empty) => {}
        Err(AttachmentBlobError::TooLarge) => {
          return Err(AuthError::InvalidInput(
            "word document workspace media exceeds size budget".into(),
          ));
        }
        Err(AttachmentBlobError::Storage(err)) => return Err(err),
      }
    }
    Ok(media)
  }

  /// Create a blank native `TextDocument` configured with locale page size/margins,
  /// active Server Document Branding font, and locale BCP-47 proofing language.
  #[instrument(skip_all, fields(%workspace_id, %actor_user_id))]
  pub async fn create_blank(
    &self,
    workspace_id: Uuid,
    actor_user_id: Uuid,
    opts: BlankTextDocOptions,
  ) -> AuthResult<CreatedTextDoc> {
    self
      .create_blank_with_paragraphs(workspace_id, actor_user_id, opts, &[])
      .await
  }

  /// Create a blank native `TextDocument` seeded atomically with optional initial
  /// body paragraphs in one package write and one database commit.
  #[instrument(skip_all, fields(%workspace_id, %actor_user_id))]
  pub async fn create_blank_with_paragraphs(
    &self,
    workspace_id: Uuid,
    actor_user_id: Uuid,
    opts: BlankTextDocOptions,
    initial_paragraphs: &[String],
  ) -> AuthResult<CreatedTextDoc> {
    let ws = WorkspaceResource {
      workspace_id,
      user_id: actor_user_id,
    };
    self.permission.assert(&ws, WorkspaceAction::CreateDoc).await?;
    if opts.folder_id.is_some() {
      self.permission.assert(&ws, WorkspaceAction::OrganizeUpdate).await?;
    }

    let title = {
      let trimmed = opts.title.trim();
      if trimmed.is_empty() {
        "Untitled".to_string()
      } else {
        trimmed.to_string()
      }
    };
    let mut doc = build_blank_text_document(
      &title,
      opts.locale.as_deref(),
      opts.body_font.as_deref(),
      opts.heading_font.as_deref(),
    );
    if !initial_paragraphs.is_empty() {
      doc.body = initial_paragraphs
        .iter()
        .map(|text| {
          let mut para = craft_wordmodel::Paragraph::new();
          para.text = text.clone();
          if !para.text.is_empty() {
            para.runs.push(craft_wordmodel::Run {
              len: para.text.len(),
              props: Default::default(),
            });
          }
          craft_wordmodel::para_block(para)
        })
        .collect();
      doc.ensure_nonempty();
    }
    let docx_bytes = craft_docx::write_as_with_options(&doc, Flavor::Document, WriteOptions::default())
      .map_err(|e| AuthError::Storage(format!("failed to encode blank word document: {e}")))?;
    let seeded_yjs =
      seed_text_doc_yjs(&doc).map_err(|e| AuthError::Storage(format!("failed to seed blank word document: {e}")))?;

    let (object_key, package_sha256, package_bytes) = self
      .packages
      .put_package(&docx_bytes)
      .await
      .map_err(|e| AuthError::Storage(format!("failed to persist blank word doc package: {e}")))?;
    let package_id = Uuid::new_v4();
    let doc_id = Uuid::new_v4();
    let seed = TextDocSeed {
      package_id,
      object_key: object_key.clone(),
      package_sha256,
      package_bytes,
      source_format: "blank".to_string(),
      package_flavor: TextDocPackageFlavor::Docx,
      protected_flags: TextDocProtectedFlags::default(),
      seeded_yjs,
      folder_id: opts.folder_id,
    };

    match self
      .documents
      .page_lifecycle
      .create_text_doc(workspace_id, doc_id, actor_user_id, &title, opts.doc_kind, seed)
      .await
    {
      Ok(commit) => Ok(CreatedTextDoc {
        commit,
        package_id,
        object_key,
        package_flavor: TextDocPackageFlavor::Docx,
        protected_flags: TextDocProtectedFlags::default(),
        diagnostics: TextDocImportDiagnostics::default(),
      }),
      Err(err) => {
        let _ = self.packages.delete_package(&object_key).await;
        Err(err)
      }
    }
  }

  /// Upload and store an Office word-processing file (`<= 100 MiB`) as a native
  /// `TextDocument` in `StorageObjectNamespace::TextDocPackages`, enforcing live
  /// `MimePolicyConfig` both pre- and post-decryption.
  #[instrument(skip_all, fields(%workspace_id, %actor_user_id))]
  pub async fn upload(
    &self,
    workspace_id: Uuid,
    actor_user_id: Uuid,
    req: UploadTextDocRequest,
    mime_policy: &MimePolicyConfig,
  ) -> Result<CreatedTextDoc, TextDocServiceError> {
    let ws = WorkspaceResource {
      workspace_id,
      user_id: actor_user_id,
    };
    self.permission.assert(&ws, WorkspaceAction::CreateDoc).await?;
    if req.folder_id.is_some() {
      self.permission.assert(&ws, WorkspaceAction::OrganizeUpdate).await?;
    }

    let bytes = req.bytes;
    let filename = req.filename;
    let declared_mime = req.declared_mime;
    let title = req.title;
    let password = req.password;
    let policy = mime_policy.clone();
    let prepared = tokio::task::spawn_blocking(move || {
      prepare_text_doc_import(
        &bytes,
        &filename,
        &declared_mime,
        title.as_deref(),
        password.as_deref().map(String::as_str),
        &policy,
      )
    })
    .await
    .map_err(|_| AuthError::Storage("word document import worker failed".into()))??;

    let (object_key, package_sha256, package_bytes) =
      self
        .packages
        .put_package(&prepared.stored_package_bytes)
        .await
        .map_err(|e| AuthError::Storage(format!("failed to store uploaded word doc package: {e}")))?;

    let package_id = Uuid::new_v4();
    let doc_id = Uuid::new_v4();
    let seed = TextDocSeed {
      package_id,
      object_key: object_key.clone(),
      package_sha256,
      package_bytes,
      source_format: prepared.source_format,
      package_flavor: prepared.package_flavor,
      protected_flags: prepared.protected_flags.clone(),
      seeded_yjs: prepared.seeded_yjs,
      folder_id: req.folder_id,
    };

    match self
      .documents
      .page_lifecycle
      .create_text_doc(workspace_id, doc_id, actor_user_id, &prepared.title, req.doc_kind, seed)
      .await
    {
      Ok(commit) => {
        if let Err(err) = self
          .ingest_imported_comments(workspace_id, doc_id, actor_user_id, &prepared.document)
          .await
        {
          tracing::warn!(error = %err, %workspace_id, %doc_id, "failed to ingest imported docx comments");
        }
        Ok(CreatedTextDoc {
          commit,
          package_id,
          object_key,
          package_flavor: prepared.package_flavor,
          protected_flags: prepared.protected_flags,
          diagnostics: prepared.diagnostics,
        })
      }
      Err(err) => {
        let _ = self.packages.delete_package(&object_key).await;
        Err(err.into())
      }
    }
  }

  /// Promote a workspace attachment stored in `blobs` into a standalone native
  /// `TextDocument` backed by a fresh `text-doc-packages/{object_id}` object
  /// (isolating it from `blobs` overwrite, soft-delete, hard-delete, and ACL leaks).
  #[instrument(skip_all, fields(%workspace_id, %actor_user_id))]
  #[allow(clippy::too_many_arguments)]
  pub async fn promote_blob(
    &self,
    workspace_id: Uuid,
    actor_user_id: Uuid,
    blob_key: &str,
    filename: &str,
    declared_mime: &str,
    title: Option<String>,
    folder_id: Option<String>,
    password: Option<Zeroizing<String>>,
    source_doc_id: Option<Uuid>,
    mime_policy: &MimePolicyConfig,
  ) -> Result<CreatedTextDoc, TextDocServiceError> {
    let ws = WorkspaceResource {
      workspace_id,
      user_id: actor_user_id,
    };
    self.permission.assert(&ws, WorkspaceAction::CreateDoc).await?;
    self.permission.assert(&ws, WorkspaceAction::BlobsRead).await?;
    if folder_id.is_some() {
      self.permission.assert(&ws, WorkspaceAction::OrganizeUpdate).await?;
    }
    if let Some(doc_id) = source_doc_id {
      let src = DocResource {
        user_id: actor_user_id,
        workspace_id,
        doc_id,
      };
      self.permission.assert(&src, DocAction::Read).await?;
    }

    let key = BlobKey::parse(blob_key).map_err(|_| AuthError::InvalidInput("invalid blob key".into()))?;
    let content = self
      .blobs
      .read_attachment_blob_bounded(workspace_id, &key, TEXT_DOC_MAX_PACKAGE_BYTES)
      .await
      .map_err(|err| match err {
        AttachmentBlobError::DisallowedKey => {
          TextDocServiceError::Auth(AuthError::InvalidInput("disallowed attachment blob key".into()))
        }
        AttachmentBlobError::NotFound => TextDocServiceError::Auth(AuthError::NotFound("blob".into())),
        AttachmentBlobError::Empty => TextDocServiceError::Import(TextDocImportError::Empty),
        AttachmentBlobError::TooLarge => TextDocServiceError::Import(TextDocImportError::TooLarge),
        AttachmentBlobError::Storage(e) => TextDocServiceError::Auth(e),
      })?;

    // Re-check permissions after reading blob bytes.
    self.permission.assert(&ws, WorkspaceAction::BlobsRead).await?;
    if let Some(doc_id) = source_doc_id {
      let src = DocResource {
        user_id: actor_user_id,
        workspace_id,
        doc_id,
      };
      self.permission.assert(&src, DocAction::Read).await?;
    }

    if content.data.is_empty() {
      return Err(TextDocImportError::Empty.into());
    }
    if (content.data.len() as u64) > TEXT_DOC_MAX_PACKAGE_BYTES {
      return Err(TextDocImportError::TooLarge.into());
    }

    self
      .upload(
        workspace_id,
        actor_user_id,
        UploadTextDocRequest {
          filename: filename.to_string(),
          declared_mime: if declared_mime.trim().is_empty() {
            content.content_type.unwrap_or_default()
          } else {
            declared_mime.to_string()
          },
          bytes: content.data.to_vec(),
          title,
          folder_id,
          password,
          doc_kind: None,
        },
        mime_policy,
      )
      .await
  }

  /// Duplicate an existing `TextDocument` within the same workspace without comments.
  ///
  /// Reuses `object_key` zero-copy ONLY when:
  /// `edited == false && package_flavor == Docx && protected_flags.is_empty() && !has_package_comments && !core_props_reset_needed`.
  /// Otherwise materializes a fresh clean `.docx` (stripping comments) into a new
  /// `text-doc-packages/{object_id}` object.
  #[instrument(skip_all, fields(workspace_id = %source.workspace_id, doc_id = %source.doc_id))]
  pub async fn duplicate(
    &self,
    source: &DocResource,
    title: &str,
    folder_id: Option<String>,
    discard_unusable_mail_merge: bool,
  ) -> Result<CreatedTextDoc, TextDocServiceError> {
    self.permission.assert(source, DocAction::Duplicate).await?;
    let ws = WorkspaceResource {
      workspace_id: source.workspace_id,
      user_id: source.user_id,
    };
    self.permission.assert(&ws, WorkspaceAction::CreateDoc).await?;
    if folder_id.is_some() {
      self.permission.assert(&ws, WorkspaceAction::OrganizeUpdate).await?;
    }

    let record = self.read_record(source, TextDocPackageSelection::Current).await?;
    let pkg_bytes = self.read_verified_package_bytes(&record.selected_package).await?;
    let target_title = {
      let trimmed = title.trim();
      if trimmed.is_empty() {
        record.title.clone()
      } else {
        trimmed.to_string()
      }
    };

    let pkg_inspection = inspect_ooxml_word_package(&pkg_bytes);
    let pkg_doc = read_shared_ooxml_bounded(&pkg_bytes, None, SharedOfficeLimits::IMPORT)
      .map_err(|_| AuthError::Storage("failed to parse source word document package".into()))?;
    let has_package_comments = record.has_postgres_comments
      || !pkg_doc.comments.is_empty()
      || pkg_inspection.is_none_or(|i| i.has_comments_part)
      || doc_has_comment_anchors(&pkg_doc);
    let core_props_reset_needed =
      pkg_doc.core.title.trim() != target_title.trim() || record.doc_kind == DocKind::Template;

    let can_zero_copy = !record.edited
      && record.selected_package.package_flavor == TextDocPackageFlavor::Docx
      && record.protected_flags.is_empty()
      && !has_package_comments
      && !core_props_reset_needed;

    let package_id = Uuid::new_v4();
    let doc_id = Uuid::new_v4();

    if can_zero_copy {
      // Re-check Duplicate permission after reading source artifacts.
      self.permission.assert(source, DocAction::Duplicate).await?;
      let seeded_yjs = seed_text_doc_yjs(&pkg_doc).map_err(TextDocImportError::Seed)?;
      let seed = TextDocSeed {
        package_id,
        object_key: record.selected_package.object_key.clone(),
        package_sha256: record.selected_package.package_sha256,
        package_bytes: record.selected_package.package_bytes,
        source_format: record.selected_package.source_format.clone(),
        package_flavor: TextDocPackageFlavor::Docx,
        protected_flags: TextDocProtectedFlags::default(),
        seeded_yjs,
        folder_id,
      };
      let commit = self
        .documents
        .page_lifecycle
        .create_text_doc(source.workspace_id, doc_id, source.user_id, &target_title, None, seed)
        .await?;
      return Ok(CreatedTextDoc {
        commit,
        package_id,
        object_key: record.selected_package.object_key,
        package_flavor: TextDocPackageFlavor::Docx,
        protected_flags: TextDocProtectedFlags::default(),
        diagnostics: TextDocImportDiagnostics::default(),
      });
    }

    let mut clean_doc = if record.edited {
      let yjs_bytes = self
        .documents
        .load
        .load_full_doc(source.workspace_id, source.doc_id)
        .await?;
      let workspace_media = self
        .load_workspace_media_for_yjs(source.workspace_id, &yjs_bytes)
        .await?;
      let mut opts = MaterializeTextDocOptions {
        doc_title: &target_title,
        package_flavor: TextDocPackageFlavor::Docx,
        discard_unusable_mail_merge,
        active_package_bytes: Some(&pkg_bytes),
        active_package_password: None,
        workspace_media,
        comments_overlay: None,
      };
      let (doc, _) = materialize_text_doc_to_model(&yjs_bytes, &mut opts)?;
      doc
    } else {
      let mut doc = pkg_doc;
      doc.core.title = target_title.clone();
      doc
    };

    // Re-check Duplicate permission AFTER all source artifact reads (incl. Yjs + media).
    self.permission.assert(source, DocAction::Duplicate).await?;

    // Duplicates start without comments and preserve existing `w:writeProtection`
    // and `w:documentProtection` unless caller invokes `edit_copy`.
    strip_document_comments(&mut clean_doc);
    // Materializing a fresh `.docx` invalidates original XML signatures (strip only
    // signatures here, preserving `w:writeProtection` & `w:documentProtection`).
    if record.protected_flags.signed {
      strip_digital_signatures(&mut clean_doc);
    }
    if record.doc_kind == DocKind::Template {
      reset_core_props_for_instantiation(&mut clean_doc, &target_title);
    }

    let clean_flags = TextDocProtectedFlags {
      signed: false,
      write_protected: record.protected_flags.write_protected,
      edit_restriction: clean_doc
        .settings
        .protection
        .as_deref()
        .and_then(myoxus_domain::text_doc::TextDocEditProtection::from_ooxml),
      protect_formatting: clean_doc.settings.protect_formatting,
      has_password_hash: settings_has_password_hash(&clean_doc.settings.protect_hash),
    };

    self
      .persist_materialized_copy(
        source.workspace_id,
        source.user_id,
        &target_title,
        folder_id,
        None,
        &clean_doc,
        clean_flags,
        "docx",
        discard_unusable_mail_merge,
      )
      .await
  }

  /// Create an unprotected, editable copy ("Edit copy") of a protected or signed
  /// `TextDocument`, stripping `_xmlsignatures/*`, `w:writeProtection`,
  /// `w:documentProtection`, and comments into a fresh `text-doc-packages/{object_id}`.
  #[instrument(skip_all, fields(workspace_id = %source.workspace_id, doc_id = %source.doc_id))]
  pub async fn edit_copy(
    &self,
    source: &DocResource,
    title: &str,
    folder_id: Option<String>,
    discard_unusable_mail_merge: bool,
  ) -> Result<CreatedTextDoc, TextDocServiceError> {
    self.permission.assert(source, DocAction::Duplicate).await?;
    let ws = WorkspaceResource {
      workspace_id: source.workspace_id,
      user_id: source.user_id,
    };
    self.permission.assert(&ws, WorkspaceAction::CreateDoc).await?;
    if folder_id.is_some() {
      self.permission.assert(&ws, WorkspaceAction::OrganizeUpdate).await?;
    }

    let record = self.read_record(source, TextDocPackageSelection::Current).await?;
    let pkg_bytes = self.read_verified_package_bytes(&record.selected_package).await?;
    let target_title = {
      let trimmed = title.trim();
      if trimmed.is_empty() {
        format!("{} (Copy)", record.title)
      } else {
        trimmed.to_string()
      }
    };

    let mut clean_doc = if record.edited {
      let yjs_bytes = self
        .documents
        .load
        .load_full_doc(source.workspace_id, source.doc_id)
        .await?;
      let workspace_media = self
        .load_workspace_media_for_yjs(source.workspace_id, &yjs_bytes)
        .await?;
      let mut opts = MaterializeTextDocOptions {
        doc_title: &target_title,
        package_flavor: TextDocPackageFlavor::Docx,
        discard_unusable_mail_merge,
        active_package_bytes: Some(&pkg_bytes),
        active_package_password: None,
        workspace_media,
        comments_overlay: None,
      };
      let (doc, _) = materialize_text_doc_to_model(&yjs_bytes, &mut opts)?;
      doc
    } else {
      let mut doc = read_shared_ooxml_bounded(&pkg_bytes, None, SharedOfficeLimits::IMPORT)
        .map_err(|_| AuthError::Storage("failed to parse source word document package".into()))?;
      doc.core.title = target_title.clone();
      doc
    };

    self.permission.assert(source, DocAction::Duplicate).await?;

    strip_all_protection(&mut clean_doc);
    strip_document_comments(&mut clean_doc);
    clean_doc.core.title = target_title.clone();

    self
      .persist_materialized_copy(
        source.workspace_id,
        source.user_id,
        &target_title,
        folder_id,
        None,
        &clean_doc,
        TextDocProtectedFlags::default(),
        "docx",
        discard_unusable_mail_merge,
      )
      .await
  }

  /// Instantiate a fresh editable `.docx` `DocKind::Content` `Textdokument`
  /// from a workspace `TextDocument` template (`WD-04d`), enforcing
  /// `DocAction::Read` and `WorkspaceAction::CreateDoc` without requiring
  /// `OrganizeUpdate` (callers manage Organizer placement separately).
  ///
  /// Reuses the immutable `object_key` zero-copy **only** when the source is
  /// unedited, `.docx`, unprotected, free of comments/comment anchors, and has
  /// default `CoreProps` matching `title`; otherwise materializes a fresh clean
  /// `.docx` into `TextDocPackages`.
  #[instrument(skip_all, fields(workspace_id = %source.workspace_id, doc_id = %source.doc_id))]
  pub async fn instantiate_workspace_template(
    &self,
    source: &DocResource,
    title: &str,
  ) -> Result<CreatedTextDoc, TextDocServiceError> {
    self.permission.assert(source, DocAction::Read).await?;
    let ws = WorkspaceResource {
      workspace_id: source.workspace_id,
      user_id: source.user_id,
    };
    self.permission.assert(&ws, WorkspaceAction::CreateDoc).await?;

    let record = self.read_record(source, TextDocPackageSelection::Current).await?;
    let pkg_bytes = self.read_verified_package_bytes(&record.selected_package).await?;
    let target_title = {
      let trimmed = title.trim();
      if trimmed.is_empty() {
        record.title.clone()
      } else {
        trimmed.to_string()
      }
    };

    let yjs_bytes = if record.edited {
      self
        .documents
        .load
        .load_full_doc(source.workspace_id, source.doc_id)
        .await?
    } else {
      Vec::new()
    };
    let workspace_media = if record.edited {
      self
        .load_workspace_media_for_yjs(source.workspace_id, &yjs_bytes)
        .await?
    } else {
      BTreeMap::new()
    };

    self.permission.assert(source, DocAction::Read).await?;

    let is_edited = record.edited;
    let package_flavor = record.selected_package.package_flavor;
    let protected_flags = record.protected_flags.clone();
    let title_for_worker = target_title.clone();
    let (prepared_doc, can_zero_copy, zero_copy_seed) = tokio::task::spawn_blocking(move || {
      let mut doc = if is_edited {
        let mut opts = MaterializeTextDocOptions {
          doc_title: &title_for_worker,
          package_flavor: TextDocPackageFlavor::Docx,
          discard_unusable_mail_merge: true,
          active_package_bytes: Some(&pkg_bytes),
          active_package_password: None,
          workspace_media,
          comments_overlay: None,
        };
        let (doc, _) = materialize_text_doc_to_model(&yjs_bytes, &mut opts)?;
        doc
      } else {
        read_shared_ooxml_bounded(&pkg_bytes, None, SharedOfficeLimits::IMPORT)
          .map_err(|_| AuthError::Storage("failed to parse template word package".into()))?
      };

      let has_comments = !doc.comments.is_empty()
        || doc_has_comment_anchors(&doc)
        || doc.parts.values().any(|p| p.kind == craft_wordmodel::PartKind::Comment);
      let has_protection = !protected_flags.is_empty()
        || doc.settings.protection.is_some()
        || doc.settings.protect_formatting
        || !doc.settings.protect_hash.is_empty();
      let has_mail_merge = !is_edited && inspect_ooxml_word_package(&pkg_bytes).is_some_and(|i| i.has_mail_merge);
      let expected_core = craft_wordmodel::CoreProps {
        title: title_for_worker.clone(),
        ..craft_wordmodel::CoreProps::default()
      };
      let core_props_reset_needed = doc.core != expected_core;

      let can_zero_copy = !is_edited
        && package_flavor == TextDocPackageFlavor::Docx
        && !has_protection
        && !has_comments
        && !has_mail_merge
        && !core_props_reset_needed;

      if can_zero_copy {
        let seeded_yjs = seed_text_doc_yjs(&doc).map_err(TextDocImportError::Seed)?;
        return Ok::<_, TextDocServiceError>((None, true, Some(seeded_yjs)));
      }

      strip_all_protection(&mut doc);
      strip_document_comments(&mut doc);
      reset_core_props_for_instantiation(&mut doc, &title_for_worker);
      Ok((Some(doc), false, None))
    })
    .await
    .map_err(|_| AuthError::Storage("word template instantiation worker failed".into()))??;

    if can_zero_copy && let Some(seeded_yjs) = zero_copy_seed {
      let package_id = Uuid::new_v4();
      let doc_id = Uuid::new_v4();
      let seed = TextDocSeed {
        package_id,
        object_key: record.selected_package.object_key.clone(),
        package_sha256: record.selected_package.package_sha256,
        package_bytes: record.selected_package.package_bytes,
        source_format: "docx".to_string(),
        package_flavor: TextDocPackageFlavor::Docx,
        protected_flags: TextDocProtectedFlags::default(),
        seeded_yjs,
        folder_id: None,
      };
      // Zero-copy reuse shares the template's immutable `object_key`, so do NOT
      // delete the object on DB failure.
      let commit = self
        .documents
        .page_lifecycle
        .create_text_doc(
          source.workspace_id,
          doc_id,
          source.user_id,
          &target_title,
          Some(DocKind::Content),
          seed,
        )
        .await?;
      return Ok(CreatedTextDoc {
        commit,
        package_id,
        object_key: record.selected_package.object_key,
        package_flavor: TextDocPackageFlavor::Docx,
        protected_flags: TextDocProtectedFlags::default(),
        diagnostics: TextDocImportDiagnostics::default(),
      });
    }

    let doc = prepared_doc.ok_or_else(|| AuthError::Storage("missing materialized template document".into()))?;
    self
      .persist_materialized_copy(
        source.workspace_id,
        source.user_id,
        &target_title,
        None,
        Some(DocKind::Content),
        &doc,
        TextDocProtectedFlags::default(),
        "docx",
        true,
      )
      .await
  }

  /// Instantiate a clean editable `.docx` `TextDocument` from an existing
  /// workspace `.dotx` / `.dotm` or template `TextDocument`, resetting `CoreProps`
  /// and stripping comments/protection into a fresh `text-doc-packages/{object_id}`.
  #[instrument(skip_all, fields(workspace_id = %source.workspace_id, doc_id = %source.doc_id))]
  pub async fn instantiate_dotx(
    &self,
    source: &DocResource,
    title: &str,
    folder_id: Option<String>,
  ) -> Result<CreatedTextDoc, TextDocServiceError> {
    self.permission.assert(source, DocAction::Read).await?;
    let ws = WorkspaceResource {
      workspace_id: source.workspace_id,
      user_id: source.user_id,
    };
    self.permission.assert(&ws, WorkspaceAction::CreateDoc).await?;
    if folder_id.is_some() {
      self.permission.assert(&ws, WorkspaceAction::OrganizeUpdate).await?;
    }

    let record = self.read_record(source, TextDocPackageSelection::Current).await?;
    let pkg_bytes = self.read_verified_package_bytes(&record.selected_package).await?;
    let target_title = {
      let trimmed = title.trim();
      if trimmed.is_empty() {
        record.title.clone()
      } else {
        trimmed.to_string()
      }
    };

    let mut doc = if record.edited {
      let yjs_bytes = self
        .documents
        .load
        .load_full_doc(source.workspace_id, source.doc_id)
        .await?;
      let workspace_media = self
        .load_workspace_media_for_yjs(source.workspace_id, &yjs_bytes)
        .await?;
      let mut opts = MaterializeTextDocOptions {
        doc_title: &target_title,
        package_flavor: TextDocPackageFlavor::Docx,
        discard_unusable_mail_merge: true,
        active_package_bytes: Some(&pkg_bytes),
        active_package_password: None,
        workspace_media,
        comments_overlay: None,
      };
      let (doc, _) = materialize_text_doc_to_model(&yjs_bytes, &mut opts)?;
      doc
    } else {
      read_shared_ooxml_bounded(&pkg_bytes, None, SharedOfficeLimits::IMPORT)
        .map_err(|_| AuthError::Storage("failed to parse template word package".into()))?
    };

    self.permission.assert(source, DocAction::Read).await?;

    strip_all_protection(&mut doc);
    strip_document_comments(&mut doc);
    reset_core_props_for_instantiation(&mut doc, &target_title);

    self
      .persist_materialized_copy(
        source.workspace_id,
        source.user_id,
        &target_title,
        folder_id,
        Some(DocKind::Content),
        &doc,
        TextDocProtectedFlags::default(),
        "docx",
        true,
      )
      .await
  }

  /// Instantiate a clean editable `.docx` directly from uploaded `.dotx`/`.dotm`
  /// template bytes (subject to live `MimePolicyConfig`).
  #[instrument(skip_all, fields(%workspace_id, %actor_user_id))]
  pub async fn instantiate_dotx_bytes(
    &self,
    workspace_id: Uuid,
    actor_user_id: Uuid,
    req: UploadTextDocRequest,
    mime_policy: &MimePolicyConfig,
  ) -> Result<CreatedTextDoc, TextDocServiceError> {
    let ws = WorkspaceResource {
      workspace_id,
      user_id: actor_user_id,
    };
    self.permission.assert(&ws, WorkspaceAction::CreateDoc).await?;
    if req.folder_id.is_some() {
      self.permission.assert(&ws, WorkspaceAction::OrganizeUpdate).await?;
    }

    let bytes = req.bytes;
    let filename = req.filename;
    let declared_mime = req.declared_mime;
    let title = req.title;
    let password = req.password;
    let policy = mime_policy.clone();
    let prepared = tokio::task::spawn_blocking(move || {
      prepare_text_doc_import(
        &bytes,
        &filename,
        &declared_mime,
        title.as_deref(),
        password.as_deref().map(String::as_str),
        &policy,
      )
    })
    .await
    .map_err(|_| AuthError::Storage("word document import worker failed".into()))??;

    if !matches!(
      prepared.package_flavor,
      TextDocPackageFlavor::Dotx | TextDocPackageFlavor::Dotm
    ) {
      return Err(TextDocImportError::Invalid.into());
    }

    let mut doc = prepared.document;
    strip_all_protection(&mut doc);
    strip_document_comments(&mut doc);
    reset_core_props_for_instantiation(&mut doc, &prepared.title);

    self
      .persist_materialized_copy(
        workspace_id,
        actor_user_id,
        &prepared.title,
        req.folder_id,
        Some(DocKind::Content),
        &doc,
        TextDocProtectedFlags::default(),
        "docx",
        true,
      )
      .await
  }

  /// Permanently unlock `w:documentProtection` in place after verifying the
  /// Restrict-Editing password in zeroized memory via `craft_docx::check_protection_password`.
  ///
  /// Requires `DocAction::Update`, preserves canonical lock order
  /// (`workspace_storage_stats FOR UPDATE` before `document_text_docs`), clears
  /// `protected_flags` + `Settings.protection` in SQL, head package, and live
  /// Yjs, and records a durable audit event via [`AuditRecorder`].
  #[instrument(skip_all)]
  pub async fn unlock_protection(
    &self,
    source: &DocResource,
    password: Zeroizing<String>,
  ) -> Result<TextDocProtectionUnlockCommit, TextDocServiceError> {
    self.permission.assert(source, DocAction::Update).await?;

    let record = self.read_record(source, TextDocPackageSelection::Current).await?;
    if record.protected_flags.signed || record.protected_flags.write_protected {
      return Err(AuthError::InvalidInput("WORD_DOC_CANNOT_UNLOCK_SIGNED_IN_PLACE".into()).into());
    }
    if record.protected_flags.is_empty() {
      return Err(AuthError::InvalidInput("WORD_DOC_NOT_PROTECTED".into()).into());
    }

    let pkg_bytes = self.read_verified_package_bytes(&record.selected_package).await?;
    let pkg_doc = read_shared_ooxml_bounded(&pkg_bytes, None, SharedOfficeLimits::IMPORT)
      .map_err(|_| AuthError::Storage("failed to parse protected word document package".into()))?;

    match craft_docx::check_protection_password(&pkg_doc.settings.protect_hash, &password) {
      PasswordCheck::Correct | PasswordCheck::NoPassword => {}
      PasswordCheck::Incorrect => {
        return Err(TextDocImportError::InvalidPassword.into());
      }
      PasswordCheck::Unsupported => {
        return Err(AuthError::InvalidInput("WORD_DOC_UNSUPPORTED_PROTECTION_HASH".into()).into());
      }
    }

    let current_yjs = self
      .documents
      .load
      .load_full_doc(source.workspace_id, source.doc_id)
      .await?;

    let mut unlocked_doc = if record.edited {
      let workspace_media = self
        .load_workspace_media_for_yjs(source.workspace_id, &current_yjs)
        .await?;
      let mut opts = MaterializeTextDocOptions {
        doc_title: &record.title,
        package_flavor: record.selected_package.package_flavor,
        discard_unusable_mail_merge: true,
        active_package_bytes: Some(&pkg_bytes),
        active_package_password: None,
        workspace_media,
        comments_overlay: None,
      };
      let (doc, _) = materialize_text_doc_to_model(&current_yjs, &mut opts)?;
      doc
    } else {
      pkg_doc
    };

    unlocked_doc.settings.protection = None;
    unlocked_doc.settings.protect_formatting = false;
    unlocked_doc.settings.protect_hash.clear();

    let flavor = match record.selected_package.package_flavor {
      TextDocPackageFlavor::Docx => Flavor::Document,
      TextDocPackageFlavor::Docm => Flavor::MacroDocument,
      TextDocPackageFlavor::Dotx => Flavor::Template,
      TextDocPackageFlavor::Dotm => Flavor::MacroTemplate,
    };
    let unlocked_bytes = craft_docx::write_as_with_options(
      &unlocked_doc,
      flavor,
      WriteOptions {
        discard_unusable_mail_merge: true,
      },
    )
    .map_err(|e| TextDocImportError::Conversion(e.to_string()))?;
    if unlocked_bytes.is_empty() || (unlocked_bytes.len() as u64) > TEXT_DOC_MAX_PACKAGE_BYTES {
      return Err(TextDocImportError::TooLarge.into());
    }

    let yjs_delta = clear_yjs_protection_settings(&current_yjs)?;

    // Re-check Update permission immediately before committing.
    self.permission.assert(source, DocAction::Update).await?;

    let (object_key, package_sha256, package_bytes) = self
      .packages
      .put_package(&unlocked_bytes)
      .await
      .map_err(|e| AuthError::Storage(format!("failed to store unlocked word package: {e}")))?;

    let write = TextDocProtectionUnlockWrite {
      expected_head_package_id: record.head_package_id,
      expected_sequence: record.sequence,
      package_id: Uuid::new_v4(),
      object_key: object_key.clone(),
      package_sha256,
      package_bytes,
      source_format: record.selected_package.source_format.clone(),
      package_flavor: record.selected_package.package_flavor,
      yjs_delta,
    };

    let commit = match self
      .documents
      .store()
      .unlock_text_doc_protection(source.workspace_id, source.doc_id, source.user_id, write)
      .await
    {
      Ok(commit) => commit,
      Err(err) => {
        let _ = self.packages.delete_package(&object_key).await;
        return Err(err.into());
      }
    };

    self
      .audit
      .record(AuditEvent::mutation(
        "text_doc.protection_unlocked",
        AuditCategory::Document,
        Some(AuditTarget::entity(
          "document",
          source.doc_id,
          Some(record.title.clone()),
        )),
        AuditActor::user(source.user_id, None),
        None,
        Some(serde_json::json!({
          "workspaceId": source.workspace_id,
          "headPackageId": commit.head_package_id,
          "sequence": commit.sequence,
        })),
      ))
      .await;

    Ok(commit)
  }

  /// Materialize the current or historical `TextDocument` bytes for download or
  /// export. When `selection == Original` (or `Current && !edited`, or
  /// `History` with `history_is_original == true`), returns the exact active
  /// immutable package bytes with 100 % byte identity.
  #[instrument(skip_all, fields(workspace_id = %source.workspace_id, doc_id = %source.doc_id))]
  pub async fn export_package_bytes(
    &self,
    source: &DocResource,
    selection: TextDocPackageSelection,
    discard_unusable_mail_merge: bool,
    comments_overlay: Option<Box<dyn TextDocCommentsOverlay + Send>>,
  ) -> Result<(TextDocStoredRecord, Vec<u8>), TextDocServiceError> {
    let record = self.read_record(source, selection).await?;
    let pkg_bytes = self.read_verified_package_bytes(&record.selected_package).await?;

    let return_raw = match selection {
      TextDocPackageSelection::Original => true,
      TextDocPackageSelection::Current => !record.edited && self.comments.is_none(),
      TextDocPackageSelection::History(_) => record.history_is_original,
    };
    if return_raw {
      self.permission.assert(source, DocAction::Read).await?;
      return Ok((record, pkg_bytes));
    }

    // For unedited `Current` docs with Postgres comment store attached, overlay
    // Postgres comments onto the raw package only when package comments or live
    // Postgres comments exist (preserving raw byte identity when neither exists).
    if selection == TextDocPackageSelection::Current && !record.edited {
      let (overlay, has_pg_comments) = match comments_overlay {
        Some(o) => (Some(o), true),
        None => match self.build_comments_overlay(source.doc_id, true).await? {
          Some((o, has_rows)) => (Some(o), has_rows),
          None => (None, false),
        },
      };
      self.permission.assert(source, DocAction::Read).await?;
      let title = record.title.clone();
      let pkg_flavor = record.selected_package.package_flavor;
      let bytes = tokio::task::spawn_blocking(move || {
        let mut doc = read_shared_ooxml_bounded(&pkg_bytes, None, SharedOfficeLimits::IMPORT)
          .map_err(|_| AuthError::Storage("failed to read stored word package".into()))?;
        let has_pkg_comments = !doc.comments.is_empty();
        if !has_pkg_comments && !has_pg_comments {
          return Ok::<_, TextDocServiceError>(pkg_bytes);
        }
        doc.core.title = title;
        if let Some(mut ov) = overlay {
          ov.apply(&mut doc)?;
        }
        let flavor = match pkg_flavor {
          TextDocPackageFlavor::Docx => Flavor::Document,
          TextDocPackageFlavor::Docm => Flavor::MacroDocument,
          TextDocPackageFlavor::Dotx => Flavor::Template,
          TextDocPackageFlavor::Dotm => Flavor::MacroTemplate,
        };
        let encoded = craft_docx::write_as_with_options(
          &doc,
          flavor,
          WriteOptions {
            discard_unusable_mail_merge,
          },
        )
        .map_err(|err| match err {
          craft_docx::DocxError::MailMerge(reason) => {
            TextDocServiceError::Materialize(TextDocMaterializeError::MailMerge(reason))
          }
          other => TextDocServiceError::Import(TextDocImportError::Conversion(other.to_string())),
        })?;
        Ok::<_, TextDocServiceError>(encoded)
      })
      .await
      .map_err(|_| AuthError::Storage("word document export worker failed".into()))??;
      self.permission.assert(source, DocAction::Read).await?;
      return Ok((record, bytes));
    }

    let auto_overlay = if comments_overlay.is_none() {
      self.build_comments_overlay(source.doc_id, false).await?.map(|(o, _)| o)
    } else {
      None
    };
    let mut comments_overlay = comments_overlay.or(auto_overlay);

    let yjs_bytes = match selection {
      TextDocPackageSelection::History(_) => record
        .history_snapshot
        .clone()
        .ok_or_else(|| AuthError::NotFound("history snapshot".into()))?,
      TextDocPackageSelection::Current | TextDocPackageSelection::Original => {
        self
          .documents
          .load
          .load_full_doc(source.workspace_id, source.doc_id)
          .await?
      }
    };
    let workspace_media = self
      .load_workspace_media_for_yjs(source.workspace_id, &yjs_bytes)
      .await?;
    self.permission.assert(source, DocAction::Read).await?;
    let title = record.title.clone();
    let package_flavor = record.selected_package.package_flavor;
    let materialized: MaterializedTextDoc = tokio::task::spawn_blocking(move || {
      let overlay = comments_overlay
        .as_deref_mut()
        .map(|c| c as &mut dyn TextDocCommentsOverlay);
      let mut opts = MaterializeTextDocOptions {
        doc_title: &title,
        package_flavor,
        discard_unusable_mail_merge,
        active_package_bytes: Some(&pkg_bytes),
        active_package_password: None,
        workspace_media,
        comments_overlay: overlay,
      };
      materialize_text_doc_bytes(&yjs_bytes, &mut opts)
    })
    .await
    .map_err(|_| AuthError::Storage("word document export worker failed".into()))??;
    self.permission.assert(source, DocAction::Read).await?;
    Ok((record, materialized.docx_bytes))
  }

  /// Load a `craft_wordmodel::Document` representing the requested selection
  /// (ready for layout, PNG page preview, or WordCraft PDF export), executing
  /// CPU-heavy OOXML parsing and Yjs materialization off the async runtime.
  #[instrument(skip_all, fields(workspace_id = %source.workspace_id, doc_id = %source.doc_id))]
  pub async fn load_word_model(
    &self,
    source: &DocResource,
    selection: TextDocPackageSelection,
    comments_overlay: Option<Box<dyn TextDocCommentsOverlay + Send>>,
  ) -> Result<(TextDocStoredRecord, craft_wordmodel::Document), TextDocServiceError> {
    let record = self.read_record(source, selection).await?;
    let load_raw = match selection {
      TextDocPackageSelection::Original => true,
      TextDocPackageSelection::Current => !record.edited,
      TextDocPackageSelection::History(_) => record.history_is_original,
    };
    let yjs_bytes = if load_raw {
      Vec::new()
    } else {
      match selection {
        TextDocPackageSelection::History(_) => record
          .history_snapshot
          .clone()
          .ok_or_else(|| AuthError::NotFound("history snapshot".into()))?,
        TextDocPackageSelection::Current | TextDocPackageSelection::Original => {
          self
            .documents
            .load
            .load_full_doc(source.workspace_id, source.doc_id)
            .await?
        }
      }
    };
    let doc = self
      .load_word_model_from_snapshot(source, &record, load_raw, yjs_bytes, comments_overlay)
      .await?;
    Ok((record, doc))
  }

  /// Read a `TextDocument` record for a **pre-authorized public route** (`WD-04f`).
  /// Callers MUST verify `PublicService::decide_document` before calling and again
  /// before releasing rendered bytes.
  #[instrument(skip_all, fields(%workspace_id, %doc_id))]
  pub async fn read_record_for_verified_public_doc(
    &self,
    workspace_id: Uuid,
    doc_id: Uuid,
  ) -> AuthResult<TextDocStoredRecord> {
    self
      .documents
      .load
      .text_doc_record(workspace_id, doc_id, TextDocPackageSelection::Current)
      .await
  }

  /// Build a clean, comment-free `craft_wordmodel::Document` for a **pre-authorized
  /// public route** (`WD-04f`) from an already-captured `(record, yjs_bytes)` snapshot.
  /// Callers MUST verify `PublicService::decide_document` pre- and post-render.
  #[instrument(skip_all, fields(%workspace_id, %doc_id))]
  pub async fn load_word_model_for_verified_public_doc(
    &self,
    workspace_id: Uuid,
    doc_id: Uuid,
    record: &TextDocStoredRecord,
    yjs_bytes: Vec<u8>,
  ) -> Result<craft_wordmodel::Document, TextDocServiceError> {
    let pkg_bytes = self.read_verified_package_bytes(&record.selected_package).await?;
    let title = record.title.clone();
    let load_raw = !record.edited;

    if load_raw {
      let doc = tokio::task::spawn_blocking(move || {
        let mut doc = read_shared_ooxml_bounded(&pkg_bytes, None, SharedOfficeLimits::IMPORT)
          .map_err(|_| AuthError::Storage("failed to read stored word package".into()))?;
        strip_document_comments(&mut doc);
        reset_core_props_for_instantiation(&mut doc, &title);
        doc.settings.remove_personal_info = true;
        Ok::<_, AuthError>(doc)
      })
      .await
      .map_err(|_| AuthError::Storage("public word document decode worker failed".into()))??;
      return Ok(doc);
    }

    let workspace_media = self.load_workspace_media_for_yjs(workspace_id, &yjs_bytes).await?;
    let package_flavor = record.selected_package.package_flavor;
    let doc = tokio::task::spawn_blocking(move || {
      let mut opts = MaterializeTextDocOptions {
        doc_title: &title,
        package_flavor,
        discard_unusable_mail_merge: true,
        active_package_bytes: Some(&pkg_bytes),
        active_package_password: None,
        workspace_media,
        comments_overlay: None,
      };
      let (mut doc, _) = materialize_text_doc_to_model(&yjs_bytes, &mut opts)?;
      strip_document_comments(&mut doc);
      reset_core_props_for_instantiation(&mut doc, &title);
      doc.settings.remove_personal_info = true;
      Ok::<_, TextDocMaterializeError>(doc)
    })
    .await
    .map_err(|_| AuthError::Storage("public word document materialize worker failed".into()))??;
    Ok(doc)
  }

  /// Build a `craft_wordmodel::Document` from an already-captured `(record, yjs_bytes)`
  /// snapshot (eliminating double DB reads and TOCTOU cache-key drift in preview
  /// endpoints), offloading OOXML decode and Yjs materialization via `spawn_blocking`.
  #[instrument(skip_all, fields(workspace_id = %source.workspace_id, doc_id = %source.doc_id))]
  pub async fn load_word_model_from_snapshot(
    &self,
    source: &DocResource,
    record: &TextDocStoredRecord,
    load_raw: bool,
    yjs_bytes: Vec<u8>,
    comments_overlay: Option<Box<dyn TextDocCommentsOverlay + Send>>,
  ) -> Result<craft_wordmodel::Document, TextDocServiceError> {
    let auto_overlay = if comments_overlay.is_none() {
      self
        .build_comments_overlay(source.doc_id, load_raw)
        .await?
        .map(|(o, _)| o)
    } else {
      None
    };
    let mut comments_overlay = comments_overlay.or(auto_overlay);

    let pkg_bytes = self.read_verified_package_bytes(&record.selected_package).await?;
    let title = record.title.clone();

    if load_raw {
      self.permission.assert(source, DocAction::Read).await?;
      let doc = tokio::task::spawn_blocking(move || {
        let mut doc = read_shared_ooxml_bounded(&pkg_bytes, None, SharedOfficeLimits::IMPORT)
          .map_err(|_| AuthError::Storage("failed to read stored word package".into()))?;
        // Single-truth title for PDF/preview even while `edited = false`.
        doc.core.title = title;
        if let Some(overlay) = comments_overlay.as_deref_mut() {
          overlay
            .apply(&mut doc)
            .map_err(|e| AuthError::Storage(format!("failed to overlay comments: {e}")))?;
        }
        Ok::<_, AuthError>(doc)
      })
      .await
      .map_err(|_| AuthError::Storage("word document decode worker failed".into()))??;
      return Ok(doc);
    }

    let workspace_media = self
      .load_workspace_media_for_yjs(source.workspace_id, &yjs_bytes)
      .await?;
    self.permission.assert(source, DocAction::Read).await?;
    let package_flavor = record.selected_package.package_flavor;
    let doc = tokio::task::spawn_blocking(move || {
      let overlay = comments_overlay
        .as_deref_mut()
        .map(|c| c as &mut dyn TextDocCommentsOverlay);
      let mut opts = MaterializeTextDocOptions {
        doc_title: &title,
        package_flavor,
        discard_unusable_mail_merge: true,
        active_package_bytes: Some(&pkg_bytes),
        active_package_password: None,
        workspace_media,
        comments_overlay: overlay,
      };
      let (doc, _) = materialize_text_doc_to_model(&yjs_bytes, &mut opts)?;
      Ok::<_, TextDocMaterializeError>(doc)
    })
    .await
    .map_err(|_| AuthError::Storage("word document materialize worker failed".into()))??;
    Ok(doc)
  }

  async fn ingest_imported_comments(
    &self,
    workspace_id: Uuid,
    doc_id: Uuid,
    actor_user_id: Uuid,
    doc: &craft_wordmodel::Document,
  ) -> Result<(), AuthError> {
    let Some((comment_store, _)) = &self.comments else {
      return Ok(());
    };
    let imported = extract_imported_text_doc_comments(doc);
    if imported.is_empty() {
      return Ok(());
    }
    let mut durable_to_uuid: std::collections::HashMap<String, Uuid> =
      std::collections::HashMap::with_capacity(imported.len());
    for entry in imported {
      let parent_comment_id = entry
        .parent_text_doc_durable_id
        .as_deref()
        .and_then(|pid| durable_to_uuid.get(pid).copied());
      let now = entry
        .date_utc
        .as_deref()
        .and_then(|raw| chrono::DateTime::parse_from_rfc3339(raw).ok())
        .map(|dt| dt.with_timezone(&chrono::Utc))
        .unwrap_or_else(chrono::Utc::now);
      let body = build_doc_comment_content(&entry.body_text, None);
      let external_author = ExternalCommentAuthor {
        name: entry.external_author,
        initials: entry.author_initials,
        email: None,
        source: Some("docx".to_owned()),
      };
      let created = comment_store
        .create_comment(NewComment {
          workspace_id,
          doc_id,
          parent_comment_id,
          author_id: None,
          external_author: Some(external_author),
          text_doc_durable_id: Some(entry.text_doc_durable_id.clone()),
          body,
          now,
          notification_intents: Vec::new(),
        })
        .await?;
      if entry.resolved {
        comment_store
          .set_comment_resolved(created.id, true, actor_user_id, now)
          .await?;
      }
      durable_to_uuid.insert(entry.text_doc_durable_id, created.id);
    }
    Ok(())
  }

  async fn build_comments_overlay(
    &self,
    doc_id: Uuid,
    for_raw_package: bool,
  ) -> Result<Option<(Box<dyn TextDocCommentsOverlay + Send>, bool)>, AuthError> {
    let Some((comment_store, auth_store)) = self.comments.as_ref() else {
      return Ok(None);
    };
    let mut all_comments = Vec::new();
    let mut skip = 0i64;
    loop {
      let page = comment_store.list_comments(doc_id, None, skip, 200, None).await?;
      if page.is_empty() {
        break;
      }
      skip += page.len() as i64;
      for root in page {
        let root_id = root.id;
        all_comments.push(root);
        let mut reply_skip = 0i64;
        loop {
          let replies = comment_store
            .list_comments(doc_id, Some(root_id), reply_skip, 200, None)
            .await?;
          if replies.is_empty() {
            break;
          }
          reply_skip += replies.len() as i64;
          all_comments.extend(replies);
        }
      }
    }
    if all_comments.is_empty() {
      // Still return an empty overlay so deleted package comments stay suppressed.
      let overlay = if for_raw_package {
        PostgresTextDocCommentsOverlay::for_raw_package(Vec::new())
      } else {
        PostgresTextDocCommentsOverlay::new(Vec::new())
      };
      return Ok(Some((Box::new(overlay), false)));
    }
    let mut author_ids: Vec<Uuid> = all_comments.iter().filter_map(|c| c.author_id).collect();
    author_ids.sort_unstable();
    author_ids.dedup();
    let profiles = auth_store.get_historical_profiles(&author_ids).await?;

    let mut records = Vec::with_capacity(all_comments.len());
    for comment in all_comments {
      let (author_name, author_initials) = match comment.author_id {
        Some(uid) => {
          let name = profiles
            .get(&uid)
            .and_then(|p| p.name.clone().or_else(|| Some(p.email.clone())))
            .unwrap_or_else(|| "Myoxus User".to_owned());
          let initials = name
            .split_whitespace()
            .filter_map(|w| w.chars().next())
            .take(2)
            .collect::<String>()
            .to_uppercase();
          (name, initials)
        }
        None => {
          let name = comment
            .external_author
            .as_ref()
            .map(|a| a.name.clone())
            .unwrap_or_else(|| "External Author".to_owned());
          let initials = comment
            .external_author
            .as_ref()
            .and_then(|a| a.initials.clone())
            .unwrap_or_default();
          (name, initials)
        }
      };
      let quote = if comment.parent_comment_id.is_none() {
        comment_store.get_comment_anchor(comment.id).await?.and_then(|v| {
          v.get("quote")
            .and_then(serde_json::Value::as_str)
            .map(ToOwned::to_owned)
        })
      } else {
        None
      };
      records.push(OverlayCommentRecord {
        id: comment.id,
        parent_id: comment.parent_comment_id,
        text_doc_durable_id: comment.text_doc_durable_id,
        author_name,
        author_initials,
        created_at_iso: comment.created_at.to_rfc3339(),
        resolved: comment.resolved,
        body_text: extract_comment_plain_text(&comment.body),
        quote,
      });
    }
    let overlay = if for_raw_package {
      PostgresTextDocCommentsOverlay::for_raw_package(records)
    } else {
      PostgresTextDocCommentsOverlay::new(records)
    };
    Ok(Some((Box::new(overlay), true)))
  }

  #[allow(clippy::too_many_arguments)]
  async fn persist_materialized_copy(
    &self,
    workspace_id: Uuid,
    actor_user_id: Uuid,
    title: &str,
    folder_id: Option<String>,
    doc_kind: Option<DocKind>,
    doc: &craft_wordmodel::Document,
    mut protected_flags: TextDocProtectedFlags,
    source_format: &str,
    discard_unusable_mail_merge: bool,
  ) -> Result<CreatedTextDoc, TextDocServiceError> {
    let docx_bytes = craft_docx::write_as_with_options(
      doc,
      Flavor::Document,
      WriteOptions {
        discard_unusable_mail_merge,
      },
    )
    .map_err(|err| match err {
      craft_docx::DocxError::MailMerge(reason) => {
        TextDocServiceError::Materialize(TextDocMaterializeError::MailMerge(reason))
      }
      other => TextDocServiceError::Import(TextDocImportError::Conversion(other.to_string())),
    })?;
    if docx_bytes.is_empty() || (docx_bytes.len() as u64) > TEXT_DOC_MAX_PACKAGE_BYTES {
      return Err(TextDocImportError::TooLarge.into());
    }
    // Verify `write_protected` against the actual serialized `.docx` bytes so
    // SQL `protected_flags` and the persisted package can never diverge.
    if protected_flags.write_protected {
      protected_flags.write_protected = inspect_ooxml_word_package(&docx_bytes).is_some_and(|i| i.has_write_protection);
    }
    let seeded_yjs = seed_text_doc_yjs(doc).map_err(TextDocImportError::Seed)?;

    let (object_key, package_sha256, package_bytes) = self
      .packages
      .put_package(&docx_bytes)
      .await
      .map_err(|e| AuthError::Storage(format!("failed to persist materialized word package: {e}")))?;

    let package_id = Uuid::new_v4();
    let doc_id = Uuid::new_v4();
    let seed = TextDocSeed {
      package_id,
      object_key: object_key.clone(),
      package_sha256,
      package_bytes,
      source_format: source_format.to_string(),
      package_flavor: TextDocPackageFlavor::Docx,
      protected_flags: protected_flags.clone(),
      seeded_yjs,
      folder_id,
    };

    match self
      .documents
      .page_lifecycle
      .create_text_doc(workspace_id, doc_id, actor_user_id, title, doc_kind, seed)
      .await
    {
      Ok(commit) => Ok(CreatedTextDoc {
        commit,
        package_id,
        object_key,
        package_flavor: TextDocPackageFlavor::Docx,
        protected_flags,
        diagnostics: TextDocImportDiagnostics::default(),
      }),
      Err(err) => {
        let _ = self.packages.delete_package(&object_key).await;
        Err(err.into())
      }
    }
  }
}

/// Top-level error returned by [`TextDocService`] flows.
#[derive(Debug, thiserror::Error)]
pub enum TextDocServiceError {
  #[error(transparent)]
  Auth(#[from] AuthError),
  #[error(transparent)]
  Import(#[from] TextDocImportError),
  #[error(transparent)]
  Materialize(#[from] TextDocMaterializeError),
}
