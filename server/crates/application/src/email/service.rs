// SPDX-FileCopyrightText: 2027 Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Authoritative application service for e-mail (`.eml` / `.msg`) import,
//! blob-to-page conversion, and read-only preview projection.
//!
//! Enforces workspace/document ACLs, workspace MIME policy (failing closed on
//! blocked source messages while recording per-attachment skip diagnostics so
//! safe body import succeeds), storage quota, atomic `PageLifecycleService`
//! publication with exclusive per-import blob rollback on failure, `email`
//! business document type assignment (`document_type_source = 'document'`),
//! and atomic `blobs.extracted_search_text` persistence.

use std::collections::BTreeMap;

use bytes::Bytes;
use myoxus_domain::entities::{Doc, DocumentMetadataPatch};
use myoxus_domain::permission::{DocAction, WorkspaceAction};
use sha2::{Digest, Sha256};
use thiserror::Error;
use tracing::{instrument, warn};
use uuid::Uuid;

use crate::auth::AuthError;
use crate::doc::{CreatedPageSyncUpdates, DocService};
use crate::document_metadata::DocumentMetadataService;
use crate::document_metadata_policy::DocumentMetadataPolicyService;
use crate::docx::ConversionWarning;
use crate::mime_policy::{
  MimeConfidence, MimeDetectionResult, MimePolicyConfig, MimePolicyDecision, detect_mime, evaluate_policy,
};
use crate::organizer::{OrganizerError, OrganizerService, resolve_organizer_folder_id};
use crate::permission::{AccessController, DocResource, PermissionService, WorkspaceResource};
use crate::ports::blob::BlobKey;
use crate::ports::blob_service::{AttachmentBlobError, BlobService};

use super::blocks::{
  EmailPreviewDocument, EmailSkippedAttachment, EmailUploadedAttachment, EmailYjsBuildInput, build_email_page_yjs,
  build_email_preview_document,
};
use super::{
  EmailFormat, EmailParseError, MAX_EMAIL_UPLOAD_BYTES, ParsedEmail, fallback_email_title, parse_email,
  sanitize_attachment_filename,
};

/// Canonical key in `public.document_type_definition` seeded by migration 1157.
pub const EMAIL_DOCUMENT_TYPE_KEY: &str = "email";

/// Materialization mode for imported e-mails.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum EmailImportMode {
  /// Structured editable Virgultum page (header summary, sanitized body blocks,
  /// inline images, extracted attachments, and lossless original `.eml`/`.msg`).
  #[default]
  Page,
  /// Lossless Attachment Page (`myoxus:attachment` block with `embed: true`,
  /// `style: "email"`).
  AttachmentPage,
}

impl EmailImportMode {
  /// Parse REST `mode` field (`"page"` or `"attachment_page"`).
  pub fn parse(raw: &str) -> Option<Self> {
    match raw.trim().to_ascii_lowercase().as_str() {
      "page" => Some(Self::Page),
      "attachment_page" => Some(Self::AttachmentPage),
      _ => None,
    }
  }
}

/// Request payload for direct upload (`POST /docs/import/email`).
pub struct EmailImportRequest {
  pub filename: String,
  pub declared_mime: Option<String>,
  pub bytes: Vec<u8>,
  pub folder_id: Option<String>,
  pub mode: EmailImportMode,
}

/// Request payload for converting an existing workspace blob
/// (`POST /docs/import/email/from-blob`).
pub struct EmailFromBlobRequest {
  pub blob_key: String,
  pub filename: String,
  pub folder_id: Option<String>,
  pub mode: EmailImportMode,
  pub source_doc_id: Option<Uuid>,
}

/// Request payload for read-only preview (`POST /docs/email-preview`).
pub struct EmailPreviewRequest {
  pub blob_key: String,
  pub filename: String,
  pub source_doc_id: Option<Uuid>,
}

/// Successful e-mail import outcome ready for transport serialization and live
/// Socket.IO publication.
pub struct ImportedEmail {
  pub doc: Doc,
  pub sync_updates: CreatedPageSyncUpdates,
  pub warnings: Vec<ConversionWarning>,
  pub attachments_imported: usize,
  pub attachments_skipped: usize,
  pub skipped_attachments: Vec<EmailSkippedAttachment>,
  pub remote_images_blocked: bool,
  pub remote_images_blocked_count: usize,
}

/// Typed failure modes for [`EmailImportService`].
#[derive(Debug, Error)]
pub enum EmailImportError {
  #[error("email payload exceeds the 50 MiB limit")]
  TooLarge,
  #[error("email payload is empty")]
  Empty,
  #[error("unsupported or unrecognized email file")]
  InvalidFormat,
  #[error("email could not be parsed: {0}")]
  ParseFailed(String),
  #[error("email blocked by workspace MIME policy: {0}")]
  MimePolicyDenied(String),
  #[error("target folder is unavailable")]
  InvalidFolder,
  #[error("disallowed or invalid attachment blob key")]
  InvalidBlobKey,
  #[error("attachment blob not found")]
  BlobNotFound,
  #[error(transparent)]
  Auth(#[from] AuthError),
}

impl From<EmailParseError> for EmailImportError {
  fn from(err: EmailParseError) -> Self {
    match err {
      EmailParseError::TooLarge => Self::TooLarge,
      EmailParseError::EmptyMessage => Self::Empty,
      EmailParseError::UnsupportedFormat => Self::InvalidFormat,
      EmailParseError::InvalidEml(msg) | EmailParseError::InvalidMsg(msg) | EmailParseError::CfbRejected(msg) => {
        Self::ParseFailed(msg)
      }
    }
  }
}

impl From<AttachmentBlobError> for EmailImportError {
  fn from(err: AttachmentBlobError) -> Self {
    match err {
      AttachmentBlobError::DisallowedKey => Self::InvalidBlobKey,
      AttachmentBlobError::NotFound => Self::BlobNotFound,
      AttachmentBlobError::Empty => Self::Empty,
      AttachmentBlobError::TooLarge => Self::TooLarge,
      AttachmentBlobError::Storage(auth_err) => Self::Auth(auth_err),
    }
  }
}

/// Borrowed application service orchestrating e-mail import and preview.
pub struct EmailImportService<'a> {
  pub docs: &'a DocService,
  pub blobs: &'a BlobService,
  pub permission: &'a PermissionService,
  pub metadata: Option<&'a DocumentMetadataService>,
  pub metadata_policy: Option<&'a DocumentMetadataPolicyService>,
}

struct PlannedBlob {
  key: String,
  checksum: String,
  mime: String,
  bytes: Bytes,
  extracted_search_text: Option<String>,
}

impl EmailImportService<'_> {
  /// Import an uploaded `.eml` or `.msg` byte payload into a new workspace document.
  #[instrument(skip_all)]
  pub async fn import_bytes(
    &self,
    workspace_id: Uuid,
    actor_user_id: Uuid,
    request: EmailImportRequest,
    mime_policy: &MimePolicyConfig,
  ) -> Result<ImportedEmail, EmailImportError> {
    let ws = WorkspaceResource {
      user_id: actor_user_id,
      workspace_id,
    };
    self.permission.assert(&ws, WorkspaceAction::CreateDoc).await?;
    self.permission.assert(&ws, WorkspaceAction::BlobsWrite).await?;
    if request.folder_id.is_some() {
      self.permission.assert(&ws, WorkspaceAction::OrganizeUpdate).await?;
    }

    self
      .import_validated_bytes(
        workspace_id,
        actor_user_id,
        request.filename,
        request.declared_mime,
        request.bytes,
        request.folder_id,
        request.mode,
        None,
        mime_policy,
      )
      .await
  }

  /// Convert an existing workspace `.eml` or `.msg` attachment blob into a new
  /// workspace document while reusing the existing original blob losslessly.
  #[instrument(skip_all)]
  pub async fn import_from_blob(
    &self,
    workspace_id: Uuid,
    actor_user_id: Uuid,
    request: EmailFromBlobRequest,
    mime_policy: &MimePolicyConfig,
  ) -> Result<ImportedEmail, EmailImportError> {
    let ws = WorkspaceResource {
      user_id: actor_user_id,
      workspace_id,
    };
    self.permission.assert(&ws, WorkspaceAction::CreateDoc).await?;
    self.permission.assert(&ws, WorkspaceAction::BlobsRead).await?;
    self.permission.assert(&ws, WorkspaceAction::BlobsWrite).await?;
    if request.folder_id.is_some() {
      self.permission.assert(&ws, WorkspaceAction::OrganizeUpdate).await?;
    }
    if let Some(doc_id) = request.source_doc_id {
      let src = DocResource {
        user_id: actor_user_id,
        workspace_id,
        doc_id,
      };
      self.permission.assert(&src, DocAction::Read).await?;
    }

    let blob_key = BlobKey::parse(&request.blob_key).map_err(|_| EmailImportError::InvalidBlobKey)?;
    if BlobService::is_disallowed_attachment_blob_key(&blob_key) {
      return Err(EmailImportError::InvalidBlobKey);
    }

    let blob = self
      .blobs
      .read_attachment_blob_bounded(workspace_id, &blob_key, MAX_EMAIL_UPLOAD_BYTES as u64)
      .await?;

    // Re-check read permissions after blob I/O to prevent TOCTOU escalation.
    self.permission.assert(&ws, WorkspaceAction::BlobsRead).await?;
    if let Some(doc_id) = request.source_doc_id {
      let src = DocResource {
        user_id: actor_user_id,
        workspace_id,
        doc_id,
      };
      self.permission.assert(&src, DocAction::Read).await?;
    }

    self
      .import_validated_bytes(
        workspace_id,
        actor_user_id,
        request.filename,
        blob.content_type,
        blob.data.to_vec(),
        request.folder_id,
        request.mode,
        Some(blob_key.as_str().to_string()),
        mime_policy,
      )
      .await
  }

  /// Build a bounded, zero-mutation read-only [`EmailPreviewDocument`] for an
  /// existing workspace `.eml` or `.msg` attachment blob.
  #[instrument(skip_all)]
  pub async fn preview_from_blob(
    &self,
    workspace_id: Uuid,
    actor_user_id: Uuid,
    request: EmailPreviewRequest,
  ) -> Result<EmailPreviewDocument, EmailImportError> {
    let ws = WorkspaceResource {
      user_id: actor_user_id,
      workspace_id,
    };
    self.permission.assert(&ws, WorkspaceAction::BlobsRead).await?;
    if let Some(doc_id) = request.source_doc_id {
      let src = DocResource {
        user_id: actor_user_id,
        workspace_id,
        doc_id,
      };
      self.permission.assert(&src, DocAction::Read).await?;
    }

    let blob_key = BlobKey::parse(&request.blob_key).map_err(|_| EmailImportError::InvalidBlobKey)?;
    if BlobService::is_disallowed_attachment_blob_key(&blob_key) {
      return Err(EmailImportError::InvalidBlobKey);
    }

    let blob = self
      .blobs
      .read_attachment_blob_bounded(workspace_id, &blob_key, MAX_EMAIL_UPLOAD_BYTES as u64)
      .await?;

    // Re-check read permissions after blob I/O.
    self.permission.assert(&ws, WorkspaceAction::BlobsRead).await?;
    if let Some(doc_id) = request.source_doc_id {
      let src = DocResource {
        user_id: actor_user_id,
        workspace_id,
        doc_id,
      };
      self.permission.assert(&src, DocAction::Read).await?;
    }

    let bytes = blob.data;
    if bytes.is_empty() {
      return Err(EmailImportError::Empty);
    }
    if bytes.len() > MAX_EMAIL_UPLOAD_BYTES {
      return Err(EmailImportError::TooLarge);
    }
    let filename = request.filename;
    let fallback_title = fallback_email_title(&filename);
    let parsed = tokio::task::spawn_blocking(move || parse_email(&bytes, &filename))
      .await
      .map_err(|_| EmailImportError::ParseFailed("email preview worker panicked".into()))??;

    Ok(build_email_preview_document(&parsed, &fallback_title))
  }

  #[allow(clippy::too_many_arguments)]
  async fn import_validated_bytes(
    &self,
    workspace_id: Uuid,
    actor_user_id: Uuid,
    filename: String,
    declared_mime: Option<String>,
    bytes: Vec<u8>,
    folder_id: Option<String>,
    mode: EmailImportMode,
    existing_original_blob_key: Option<String>,
    mime_policy: &MimePolicyConfig,
  ) -> Result<ImportedEmail, EmailImportError> {
    if bytes.is_empty() {
      return Err(EmailImportError::Empty);
    }
    if bytes.len() > MAX_EMAIL_UPLOAD_BYTES {
      return Err(EmailImportError::TooLarge);
    }

    // Enforce workspace MIME policy on the original e-mail container before parsing.
    let declared = declared_mime.as_deref().unwrap_or("");
    let container_detection = detect_mime(&bytes, &filename, declared);
    if let MimePolicyDecision::Deny { reason } = evaluate_policy(&container_detection, mime_policy) {
      return Err(EmailImportError::MimePolicyDenied(reason));
    }

    // Validate target folder strictly before uploading any blobs so invalid
    // folders never leave orphaned objects. `PageLifecycleCommand::Create` still
    // re-verifies atomically under the Organizer lock.
    if let Some(target_folder_id) = folder_id.as_deref() {
      let snapshot = OrganizerService::new(self.docs.clone())
        .snapshot(workspace_id)
        .await
        .map_err(|err| match err {
          OrganizerError::Storage => {
            EmailImportError::Auth(AuthError::Storage("failed to load workspace organizer".into()))
          }
          _ => EmailImportError::InvalidFolder,
        })?;
      let valid_folder =
        resolve_organizer_folder_id(&snapshot, target_folder_id).is_some_and(|folder| !folder.path.is_empty());
      if !valid_folder {
        return Err(EmailImportError::InvalidFolder);
      }
    }

    // Parse & sanitize off the async worker pool.
    let parse_filename = filename.clone();
    let parse_bytes = bytes.clone();
    let parsed: ParsedEmail = tokio::task::spawn_blocking(move || parse_email(&parse_bytes, &parse_filename))
      .await
      .map_err(|_| EmailImportError::ParseFailed("email parser worker panicked".into()))??;

    // Also enforce MIME policy against the detected canonical container MIME
    // (covers extensionless `.eml` sniffed by RFC 5322 headers).
    let canonical_container = canonical_mime_detection(parsed.format.mime());
    if let MimePolicyDecision::Deny { reason } = evaluate_policy(&canonical_container, mime_policy) {
      return Err(EmailImportError::MimePolicyDenied(reason));
    }

    let title = resolve_page_title(&parsed, &filename);
    let original_filename = normalized_original_filename(&filename, parsed.format);
    let original_mime = parsed.format.mime().to_string();
    let original_size = i64::try_from(bytes.len()).map_err(|_| EmailImportError::TooLarge)?;

    // Fresh per-import namespace guarantees newly created blobs are exclusively
    // owned by this unpublished import until `PageLifecycleService` commits:
    // zero concurrent-import key collisions, zero quota double-counting on
    // `ON CONFLICT`, and exact rollback via `hard_delete_blob`.
    let import_id = Uuid::new_v4().simple().to_string();

    let mut planned_blobs: Vec<PlannedBlob> = Vec::new();
    let mut inline_image_blobs: BTreeMap<String, String> = BTreeMap::new();
    let mut uploaded_attachments: Vec<EmailUploadedAttachment> = Vec::new();
    let mut skipped_attachments: Vec<EmailSkippedAttachment> = Vec::new();
    let mut extra_warnings: BTreeMap<&'static str, usize> = BTreeMap::new();

    // 1. Original lossless `.eml`/`.msg` blob (reused when importing from-blob).
    let original_blob_key = if let Some(existing_key) = existing_original_blob_key.clone() {
      existing_key
    } else {
      let checksum = sha256_hex(&bytes);
      let key = format!("email-{import_id}-orig.{}", parsed.format.as_str());
      planned_blobs.push(PlannedBlob {
        key: key.clone(),
        checksum,
        mime: original_mime.clone(),
        bytes: Bytes::from(bytes),
        extracted_search_text: Some(parsed.extracted_search_text.clone()),
      });
      key
    };

    // 2. Inline images and extracted attachments (only materialized in `Page` mode).
    if mode == EmailImportMode::Page {
      for (idx, img) in parsed.inline_images.iter().enumerate() {
        // Evaluate BOTH content/filename detection AND the canonical sanitized
        // MIME type (`img.mime`) so an inline SVG disguised with a `.png`
        // filename cannot bypass `image/svg+xml` blocklists or allowlists.
        let det = detect_mime(&img.bytes, &img.filename, &img.mime);
        let canonical_img = canonical_mime_detection(&img.mime);
        if matches!(evaluate_policy(&det, mime_policy), MimePolicyDecision::Deny { .. })
          || matches!(
            evaluate_policy(&canonical_img, mime_policy),
            MimePolicyDecision::Deny { .. }
          )
        {
          *extra_warnings.entry("inline_image_blocked_by_mime_policy").or_default() += 1;
          continue;
        }
        let checksum = sha256_hex(&img.bytes);
        let ext = extension_for_mime(&img.mime);
        let key = format!("email-{import_id}-img-{idx}.{ext}");
        inline_image_blobs.insert(img.content_id.clone(), key.clone());
        planned_blobs.push(PlannedBlob {
          key,
          checksum,
          mime: img.mime.clone(),
          bytes: Bytes::from(img.bytes.clone()),
          extracted_search_text: None,
        });
      }

      for (idx, att) in parsed.attachments.iter().enumerate() {
        let det = detect_mime(&att.bytes, &att.filename, &att.declared_mime);
        let effective_mime = if det.effective_mime.is_empty() {
          att.detected_mime.clone()
        } else {
          det.effective_mime.clone()
        };
        let canonical_att = canonical_mime_detection(&effective_mime);
        if let MimePolicyDecision::Deny { reason } = evaluate_policy(&det, mime_policy) {
          skipped_attachments.push(EmailSkippedAttachment {
            filename: att.filename.clone(),
            mime: effective_mime,
            reason,
          });
          *extra_warnings.entry("attachment_blocked_by_mime_policy").or_default() += 1;
          continue;
        }
        if let MimePolicyDecision::Deny { reason } = evaluate_policy(&canonical_att, mime_policy) {
          skipped_attachments.push(EmailSkippedAttachment {
            filename: att.filename.clone(),
            mime: effective_mime,
            reason,
          });
          *extra_warnings.entry("attachment_blocked_by_mime_policy").or_default() += 1;
          continue;
        }
        let checksum = sha256_hex(&att.bytes);
        let key = format!("email-{import_id}-att-{idx}");
        let size = i64::try_from(att.bytes.len()).map_err(|_| EmailImportError::TooLarge)?;
        uploaded_attachments.push(EmailUploadedAttachment {
          blob_key: key.clone(),
          filename: att.filename.clone(),
          mime: effective_mime.clone(),
          size,
        });
        planned_blobs.push(PlannedBlob {
          key,
          checksum,
          mime: effective_mime,
          bytes: Bytes::from(att.bytes.clone()),
          extracted_search_text: None,
        });
      }
    }

    // 3. Build Yjs snapshot BEFORE uploading so snapshot ingress limit failures
    //    never consume quota or write blobs.
    let snapshot = match mode {
      EmailImportMode::Page => build_email_page_yjs(
        &parsed,
        &EmailYjsBuildInput {
          title: title.clone(),
          inline_image_blobs,
          uploaded_attachments: uploaded_attachments.clone(),
          skipped_attachments: skipped_attachments.clone(),
          original_blob_key: original_blob_key.clone(),
          original_filename: original_filename.clone(),
          original_mime: original_mime.clone(),
          original_size,
        },
      ),
      EmailImportMode::AttachmentPage => {
        let spec = yjs::attachment_page::AttachmentBlockSpec {
          source_id: &original_blob_key,
          name: &original_filename,
          mime: &original_mime,
          size: original_size,
          embed: true,
          style: Some("email"),
        };
        yjs::attachment_page::build_attachment_page_yjs(&title, &spec)
      }
    };

    if snapshot.len() > self.docs.snapshot_ingress_max_bytes() {
      return Err(EmailImportError::TooLarge);
    }

    // 4. Upload exclusive per-import blobs. Every newly uploaded blob is
    //    rolled back atomically (storage bytes + DB row + `blob_size` stats)
    //    if any later upload or `PageLifecycleService` commit fails.
    let mut newly_uploaded_keys: Vec<String> = Vec::new();
    let upload_result: Result<(), EmailImportError> = async {
      for planned in planned_blobs {
        let key_for_cleanup = planned.key.clone();
        if let Err(err) = self
          .blobs
          .upload_single_part_blob_with_search_text(
            workspace_id,
            &planned.key,
            planned.bytes,
            &planned.mime,
            Some(planned.mime.clone()),
            Some(&planned.checksum),
            planned.extracted_search_text.as_deref(),
          )
          .await
        {
          // If metadata creation succeeded before object-store write or
          // completion failed, hard-delete the exclusive `'failed'` staging row
          // and restore `workspace_storage_stats.blob_size`.
          if !matches!(err, AuthError::StorageQuotaExceeded { .. }) {
            let _ = self.blobs.hard_delete_blob(workspace_id, &key_for_cleanup).await;
          }
          return Err(EmailImportError::Auth(err));
        }
        newly_uploaded_keys.push(key_for_cleanup);
      }
      Ok(())
    }
    .await;

    if let Err(err) = upload_result {
      self
        .cleanup_newly_uploaded_blobs(workspace_id, &newly_uploaded_keys)
        .await;
      return Err(err);
    }

    // When converting an existing attachment blob (`from-blob`), backfill
    // `blobs.extracted_search_text` BEFORE committing the page (strictly
    // guarded by `status = 'completed'`) so a live search worker claiming the
    // freshly enqueued page never observes `extracted_search_text IS NULL`.
    if let Some(existing_key) = existing_original_blob_key.as_deref()
      && let Err(err) = self
        .blobs
        .set_completed_blob_search_text(workspace_id, existing_key, &parsed.extracted_search_text)
        .await
    {
      warn!(%workspace_id, error = %err, "failed to backfill extracted_search_text on reused email blob");
    }

    // 5. Commit page atomically via `PageLifecycleService::create_from_snapshot_with_id_in_folder`
    //    (delegated through `DocService::create_page_from_snapshot_in_folder_with_sync_updates`).
    let (doc, sync_updates) = match self
      .docs
      .create_page_from_snapshot_in_folder_with_sync_updates(
        workspace_id,
        actor_user_id,
        Some(title),
        snapshot,
        folder_id,
      )
      .await
    {
      Ok(committed) => committed,
      Err(err) => {
        self
          .cleanup_newly_uploaded_blobs(workspace_id, &newly_uploaded_keys)
          .await;
        return Err(match err {
          AuthError::InvalidInput(ref msg) if msg == "MIX_WORKBOOK_DESTINATION_UNAVAILABLE" => {
            EmailImportError::InvalidFolder
          }
          other => EmailImportError::Auth(other),
        });
      }
    };

    // 6. Assign the seeded `email` business document type (`document_type_source = 'document'`)
    //    if it is active; if an operator deactivated it, preserve the lifecycle default.
    self
      .assign_email_document_type(workspace_id, doc.id, actor_user_id)
      .await;

    let mut warning_counts: BTreeMap<&'static str, usize> = BTreeMap::new();
    for w in &parsed.warnings {
      *warning_counts.entry(w.code).or_default() += w.count;
    }
    for (code, count) in extra_warnings {
      *warning_counts.entry(code).or_default() += count;
    }
    let warnings = warning_counts
      .into_iter()
      .map(|(code, count)| ConversionWarning { code, count })
      .collect();

    Ok(ImportedEmail {
      doc,
      sync_updates,
      warnings,
      attachments_imported: uploaded_attachments.len(),
      attachments_skipped: skipped_attachments.len(),
      skipped_attachments,
      remote_images_blocked: parsed.remote_images_blocked,
      remote_images_blocked_count: parsed.remote_images_blocked_count,
    })
  }

  async fn assign_email_document_type(&self, workspace_id: Uuid, doc_id: Uuid, actor_user_id: Uuid) {
    let (Some(metadata), Some(policy)) = (self.metadata, self.metadata_policy) else {
      return;
    };
    let email_type_id = match policy
      .resolve_active_document_type_id_by_key(EMAIL_DOCUMENT_TYPE_KEY)
      .await
    {
      Ok(Some(id)) => id,
      Ok(None) => return,
      Err(err) => {
        warn!(%workspace_id, %doc_id, error = %err, "failed to look up active email document type");
        return;
      }
    };
    let patch = DocumentMetadataPatch {
      document_type_id: Some(Some(email_type_id)),
      ..Default::default()
    };
    if let Err(err) = metadata.set_metadata(doc_id, actor_user_id, patch).await {
      warn!(%workspace_id, %doc_id, error = %err, "failed to assign email business document type");
    }
  }

  async fn cleanup_newly_uploaded_blobs(&self, workspace_id: Uuid, keys: &[String]) {
    // Keys in `keys` belong exclusively to this unpublished `import_id`, so
    // `hard_delete_blob` removes object bytes, deletes the `blobs` row, and
    // atomically decrements `workspace_storage_stats.blob_size` without being
    // blocked by unrelated `document_blob_usage.dirty` rows.
    for key in keys.iter().rev() {
      if let Err(err) = self.blobs.hard_delete_blob(workspace_id, key).await {
        warn!(%workspace_id, key = %key, error = %err, "failed to roll back newly uploaded email blob");
      }
    }
  }
}

fn canonical_mime_detection(mime: &str) -> MimeDetectionResult {
  let normalized = mime.trim().to_ascii_lowercase();
  MimeDetectionResult {
    declared_mime: normalized.clone(),
    detected_mime: normalized.clone(),
    effective_mime: normalized,
    confidence: MimeConfidence::MagicBytes,
  }
}

fn resolve_page_title(parsed: &ParsedEmail, filename: &str) -> String {
  let clean_subject: String = parsed
    .subject
    .chars()
    .filter(|c| !c.is_control())
    .take(255)
    .collect::<String>()
    .trim()
    .to_string();
  if !clean_subject.is_empty() {
    clean_subject
  } else {
    fallback_email_title(filename)
  }
}

fn normalized_original_filename(raw: &str, format: EmailFormat) -> String {
  let sanitized = sanitize_attachment_filename(raw);
  let ext = format.as_str();
  let expected_suffix = format!(".{ext}");
  if sanitized.to_ascii_lowercase().ends_with(&expected_suffix) {
    sanitized
  } else if sanitized == "attachment.bin" {
    format!("message.{ext}")
  } else {
    format!("{sanitized}.{ext}")
  }
}

fn extension_for_mime(mime: &str) -> &'static str {
  match mime {
    "image/png" => "png",
    "image/jpeg" => "jpg",
    "image/gif" => "gif",
    "image/webp" => "webp",
    "image/svg+xml" => "svg",
    _ => "bin",
  }
}

fn sha256_hex(bytes: &[u8]) -> String {
  hex::encode(Sha256::digest(bytes))
}
