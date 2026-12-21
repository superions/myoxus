// SPDX-License-Identifier: AGPL-3.0-or-later
//! Lossless Attachment Page codec (`source_format = 'binary_document'`) for
//! standalone non-Markdown files synced through Git Sync (PDF, legacy Office,
//! spreadsheets, presentations in default/AttachmentPage mode, Audio, Video,
//! plain & structured text, standalone images, archives, and other binaries).
//!
//! Inbound creates a native Virgultum Attachment Page (`doc_kind = 'content'`)
//! with exact native embed properties matching `attachment-viewer`, extracts
//! bounded search text (<= 64 KiB) for searchable formats via the isolated
//! `SubprocessContextParser` (or bounded UTF-8 for plain/structured text), and
//! preserves companion user notes on in-place Git updates. Outbound resolves
//! the canonical bound attachment block fail-closed and pushes raw bytes back
//! to Git losslessly.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use bytes::Bytes;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tracing::{debug, warn};
use uuid::Uuid;

use myoxus_application::doc::{DocService, InitialDocumentProvenance, InitialDocumentProvenanceMode};
use myoxus_application::git_sync::backend::GitRepositoryPort;
use myoxus_application::git_sync::doc_reconcile_plan::{MyoxusDocState, SyncAction};
use myoxus_application::git_sync::file_reconcile::blob_key_for_content;
use myoxus_application::git_sync::finalization::PreparedDocumentUpsert;
use myoxus_application::git_sync::format_codec::{
  canonical_binary_document_hash_from_bytes, canonical_binary_document_hash_from_checksum, push_bounded_diagnostic,
};
use myoxus_application::git_sync::hierarchy::ResolvedInboundPlacement;
use myoxus_application::git_sync::reconcile::ReconcileAction;
use myoxus_application::markdown::{MaterializedMarkdownAsset, PreparedMarkdownAssetWrite};
use myoxus_application::mime_policy::{MimePolicyConfig, MimePolicyDecision, detect_mime, evaluate_policy};
use myoxus_application::ports::{BlobStoragePort, blob::BlobKey};
use myoxus_domain::git_sync::{
  GitSyncBinding, GitSyncConflict, GitSyncFileDiagnosticKind, GitSyncProfile, GitSyncSourceFormat,
};
use myoxus_infrastructure::doc::SqlxDocStore;
use myoxus_infrastructure::git_sync::{GitSyncStoreError, SqlxGitSyncStore};
use yjs::attachment_page::{
  AttachmentBlockSpec, build_attachment_page_yjs, patch_bound_attachment_in_yjs, resolve_bound_attachment_source_id,
};

use super::{
  EncodedOutboundDocument, GitSyncDocumentCodec, OutboundEncodeContext, ResolvedConflictBlob, ResolvedConflictPayload,
};
use crate::copilot_context_parser::{
  GIT_SYNC_SEARCH_TEXT_MAX_BYTES, GIT_SYNC_SEARCH_TEXT_TIMEOUT_MS, SubprocessContextParser,
  resolve_subprocess_executable, truncate_search_text,
};
use crate::git_sync_engine::conflicts::ConflictResolutionError;
use crate::git_sync_engine::executor::{PreparedDocumentAsset, PreparedMyoxusDocumentActions};
use crate::git_sync_engine::loader::{LoadedGitDocument, MAX_FILE_SIZE_BYTES};

pub struct BinaryDocumentCodec;

pub static BINARY_DOCUMENT_CODEC: BinaryDocumentCodec = BinaryDocumentCodec;

impl GitSyncDocumentCodec for BinaryDocumentCodec {
  fn source_format(&self) -> GitSyncSourceFormat {
    GitSyncSourceFormat::BinaryDocument
  }
}

/// Native Virgultum / `attachment-viewer` inline-embed configuration for one
/// standalone file synced as a `binary_document` Attachment Page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentEmbedConfig {
  pub mime: String,
  pub embed: bool,
  pub style: Option<&'static str>,
}

/// Classify the exact native `prop:embed`, `prop:style`, and normalized
/// `prop:type` MIME for a standalone file according to Virgultum and
/// `attachment-viewer` contracts.
pub fn attachment_embed_config(repo_path: &str, detected_mime: &str) -> AttachmentEmbedConfig {
  let ext = file_extension_lower(repo_path);
  let mime_clean = detected_mime
    .split(';')
    .next()
    .unwrap_or(detected_mime)
    .trim()
    .to_ascii_lowercase();

  // 1. PDF and Office document inline preview (`PDFViewerEmbedded` / `OfficeAttachmentEmbedded`).
  if matches!(ext.as_deref(), Some("pdf" | "doc" | "rtf" | "fodt" | "docx" | "odt")) {
    let mime = match ext.as_deref() {
      Some("pdf") => "application/pdf".to_string(),
      Some("doc") => "application/msword".to_string(),
      Some("rtf") => "application/rtf".to_string(),
      Some("fodt") => "application/vnd.oasis.opendocument.text-flat-xml".to_string(),
      Some("docx") => "application/vnd.openxmlformats-officedocument.wordprocessingml.document".to_string(),
      Some("odt") => "application/vnd.oasis.opendocument.text".to_string(),
      _ => fallback_mime(&mime_clean),
    };
    return AttachmentEmbedConfig {
      mime,
      embed: true,
      style: Some("pdf"),
    };
  }

  // 2. Audio (`AudioBlockEmbedded` native `AudioPlayer` + transcription/summary controls).
  if mime_clean.starts_with("audio/")
    || matches!(
      ext.as_deref(),
      Some("mp3" | "wav" | "ogg" | "flac" | "m4a" | "aac" | "opus")
    )
  {
    let mime = if mime_clean.starts_with("audio/") {
      mime_clean
    } else {
      match ext.as_deref() {
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("ogg") => "audio/ogg",
        Some("flac") => "audio/flac",
        Some("m4a") => "audio/mp4",
        Some("aac") => "audio/aac",
        Some("opus") => "audio/opus",
        _ => "audio/mpeg",
      }
      .to_string()
    };
    return AttachmentEmbedConfig {
      mime,
      embed: true,
      style: None,
    };
  }

  // 3. Video (native `<video controls>` embed).
  if mime_clean.starts_with("video/") || matches!(ext.as_deref(), Some("mp4" | "webm" | "mov" | "ogv")) {
    let mime = if mime_clean.starts_with("video/") {
      mime_clean
    } else {
      match ext.as_deref() {
        Some("mp4") => "video/mp4",
        Some("webm") => "video/webm",
        Some("mov") => "video/quicktime",
        Some("ogv") => "video/ogg",
        _ => "video/mp4",
      }
      .to_string()
    };
    return AttachmentEmbedConfig {
      mime,
      embed: true,
      style: Some("video"),
    };
  }

  // 4. Plain and structured text (`TextAttachmentPreview`).
  if matches!(
    ext.as_deref(),
    Some("txt" | "csv" | "json" | "yaml" | "yml" | "xml" | "html" | "htm")
  ) {
    let mime = if !mime_clean.is_empty() && mime_clean != "application/octet-stream" {
      mime_clean
    } else {
      match ext.as_deref() {
        Some("txt") => "text/plain",
        Some("csv") => "text/csv",
        Some("json") => "application/json",
        Some("yaml" | "yml") => "application/yaml",
        Some("xml") => "application/xml",
        Some("html" | "htm") => "text/html",
        _ => "text/plain",
      }
      .to_string()
    };
    return AttachmentEmbedConfig {
      mime,
      embed: true,
      style: None,
    };
  }

  // 5. Spreadsheets, presentations (`.pptx` opens in Peek with
  // `PresentationAttachmentPreview` and a 1-click conversion CTA), standalone
  // images, archives, and all other binaries intentionally keep
  // `prop:embed = false` so inline embeds auto-expand only for PDF, Office
  // document, Audio, Video, and inert Text previews.
  AttachmentEmbedConfig {
    mime: fallback_mime(&mime_clean),
    embed: false,
    style: None,
  }
}

/// Whether `myoxus:image` fallback is allowed when resolving the bound
/// attachment block (for standalone image attachments converted in the editor
/// via `turnIntoImageBlock`).
pub fn allows_image_block_fallback(repo_path: &str) -> bool {
  matches!(
    file_extension_lower(repo_path).as_deref(),
    Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" | "avif" | "ico" | "tif" | "tiff")
  )
}

/// Prepare all inbound `binary_document` actions (`CreateInMyoxus`,
/// `PullToMyoxus`, `PullAndMoveInMyoxus`):
/// - Promotes raw file bytes via `prepared.document_assets` using
///   `git-sync/<profile_id>/objects/<sha256>`.
/// - Runs best-effort bounded search-text extraction (<= 64 KiB) via the
///   isolated `SubprocessContextParser` for `.pdf`/`.doc`/`.rtf`/`.fodt`/`.odt`/
///   `.docx`/`.html` or bounded UTF-8 for `.txt`/`.csv`/`.json`/`.yaml`/`.yml`/
///   `.xml`, never failing import on scanned or binary files.
/// - Builds a fresh Attachment Page on create, or patches ONLY the bound
///   attachment block metadata in-place on update so companion user notes are
///   never clobbered.
pub async fn prepare_inbound_binary_documents(
  pool: &PgPool,
  profile: &GitSyncProfile,
  bindings: &[GitSyncBinding],
  non_markdown_docs: &[LoadedGitDocument],
  resolved_placements: &HashMap<Uuid, ResolvedInboundPlacement>,
  prepared: &mut PreparedMyoxusDocumentActions,
) -> Result<(), String> {
  let doc_by_path: HashMap<&str, &LoadedGitDocument> = non_markdown_docs
    .iter()
    .map(|doc| (doc.repo_path.as_str(), doc))
    .collect();
  let binding_by_id: HashMap<Uuid, &GitSyncBinding> = bindings.iter().map(|b| (b.id, b)).collect();
  let doc_service = DocService::new(Arc::new(SqlxDocStore::new(pool.clone())));

  for action in &mut prepared.actions {
    if action.source_format != GitSyncSourceFormat::BinaryDocument {
      continue;
    }
    if !matches!(
      action.action,
      ReconcileAction::CreateInMyoxus | ReconcileAction::PullToMyoxus | ReconcileAction::PullAndMoveInMyoxus
    ) {
      continue;
    }

    let repo_path = action.repo_path.clone().ok_or_else(|| {
      format!(
        "inbound binary_document action {} has no repository path",
        action.doc_id
      )
    })?;
    let git_doc = doc_by_path
      .get(repo_path.as_str())
      .copied()
      .ok_or_else(|| format!("inbound binary_document file missing from working-tree scan: {repo_path}"))?;

    if git_doc.bytes.len() as u64 > MAX_FILE_SIZE_BYTES {
      push_bounded_diagnostic(
        &mut prepared.diagnostics,
        repo_path.clone(),
        GitSyncFileDiagnosticKind::SizeLimitExceeded,
        Some(git_doc.mime_result.effective_mime.clone()),
        "file exceeds maximum Git Sync attachment size limit",
      );
      prepared.quarantined_doc_ids.push(action.doc_id);
      action.action = ReconcileAction::SkippedByPolicy;
      action.supersedes_file_binding_id = None;
      continue;
    }

    let file_name = file_name_from_repo_path(&repo_path);
    let default_title = title_from_repo_path(&repo_path);
    let embed_cfg = attachment_embed_config(&repo_path, &git_doc.mime_result.effective_mime);
    let blob_key = blob_key_for_content(profile.id, &git_doc.content_hash);
    let byte_len = git_doc.bytes.len();
    let spec = AttachmentBlockSpec {
      source_id: &blob_key,
      name: &file_name,
      mime: &embed_cfg.mime,
      size: byte_len as i64,
      embed: embed_cfg.embed,
      style: embed_cfg.style,
    };

    let is_create = matches!(action.action, ReconcileAction::CreateInMyoxus);
    let (title, yjs_binary) = if is_create {
      let yjs = build_attachment_page_yjs(&default_title, &spec);
      (default_title, yjs)
    } else {
      let existing_binding = binding_by_id.get(&action.binding_id).copied();
      let expected_blob_key = existing_binding.and_then(|b| b.source_blob_key.as_deref());
      let allow_image = allows_image_block_fallback(
        existing_binding
          .map(|b| b.repo_path.as_str())
          .unwrap_or(repo_path.as_str()),
      );
      let existing_title = load_existing_doc_title(pool, profile.workspace_id, action.doc_id)
        .await
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| default_title.clone());
      let existing_snapshot = match doc_service
        .load
        .load_full_doc_with_revision_bounded(
          profile.workspace_id,
          action.doc_id,
          doc_service.snapshot_ingress_max_bytes(),
        )
        .await
      {
        Ok(state) => state.payload,
        Err(error) => {
          warn!(
            profile_id = %profile.id,
            doc_id = %action.doc_id,
            repo_path = %repo_path,
            error = %error,
            "git-sync: failed to load existing binary_document snapshot; quarantining inbound update"
          );
          push_bounded_diagnostic(
            &mut prepared.diagnostics,
            repo_path.clone(),
            GitSyncFileDiagnosticKind::ConversionFailed,
            Some(embed_cfg.mime.clone()),
            "Failed to load existing attachment page snapshot",
          );
          prepared.quarantined_doc_ids.push(action.doc_id);
          action.action = ReconcileAction::SkippedByPolicy;
          action.supersedes_file_binding_id = None;
          continue;
        }
      };
      match patch_bound_attachment_in_yjs(
        &existing_snapshot,
        expected_blob_key,
        allow_image,
        &existing_title,
        &spec,
      ) {
        Ok(patched) => (existing_title, patched),
        Err(error) => {
          warn!(
            profile_id = %profile.id,
            doc_id = %action.doc_id,
            repo_path = %repo_path,
            error = %error,
            "git-sync: failed to patch existing binary_document attachment block"
          );
          push_bounded_diagnostic(
            &mut prepared.diagnostics,
            repo_path.clone(),
            GitSyncFileDiagnosticKind::ConversionFailed,
            Some(embed_cfg.mime.clone()),
            &format!("failed to update attachment page: {error}"),
          );
          prepared.quarantined_doc_ids.push(action.doc_id);
          action.action = ReconcileAction::SkippedByPolicy;
          action.supersedes_file_binding_id = None;
          continue;
        }
      }
    };

    let extracted_search_text = extract_search_text_for_binary(&repo_path, &embed_cfg.mime, &git_doc.bytes).await;
    prepared.document_assets.push(PreparedDocumentAsset {
      repo_path: repo_path.clone(),
      asset: PreparedMarkdownAssetWrite {
        metadata: MaterializedMarkdownAsset {
          original_source: repo_path.clone(),
          blob_key: blob_key.clone(),
          mime: embed_cfg.mime.clone(),
          size: byte_len,
          checksum: git_doc.content_hash.clone(),
        },
        bytes: Bytes::from(git_doc.bytes.clone()),
      },
      extracted_search_text,
    });
    prepared.source_blob_keys.insert(action.doc_id, blob_key);
    prepared.imported_hashes.insert(
      action.doc_id,
      (git_doc.content_hash.clone(), git_doc.content_hash.clone()),
    );

    let organizer_folder_ids = resolved_placements
      .get(&action.doc_id)
      .map(|placement| placement.folder_ids.clone())
      .unwrap_or_default();
    prepared.upserts.push(PreparedDocumentUpsert {
      observed_at: chrono::DateTime::from_timestamp_micros(chrono::Utc::now().timestamp_micros())
        .expect("current server timestamp"),
      doc_id: action.doc_id,
      workspace_id: profile.workspace_id,
      expected_create: is_create,
      title,
      actor_user_id: profile.owner_id,
      payload: yjs_binary,
      organizer_folder_ids,
      provenance: InitialDocumentProvenance {
        idempotency_key: Some(format!(
          "git-sync-import:{}:{}:{}",
          profile.id, action.sync_id, action.doc_id
        )),
        client_family: Some("git-sync".to_string()),
        client_version: None,
        client_instance_id: Some(profile.id.to_string()),
        provenance_mode: InitialDocumentProvenanceMode::ExplicitImport,
        client_created_at: None,
        client_updated_at: None,
        client_created_by: None,
        client_updated_by: None,
        historical_user_mapping_id: None,
        source_property_doc_revision: Some(repo_path),
      },
    });
  }

  Ok(())
}

/// Compute the canonical Myoxus-side hash (`M_L`) for a `binary_document`
/// binding by resolving its bound attachment block fail-closed and returning
/// the referenced workspace blob's verified SHA-256 digest.
pub async fn compute_myoxus_binary_document_hash(
  pool: &PgPool,
  blob_storage: Option<&dyn BlobStoragePort>,
  workspace_id: Uuid,
  repo_path: &str,
  yjs_payload: &[u8],
  source_blob_key: Option<&str>,
) -> Result<String, String> {
  let allow_image = allows_image_block_fallback(repo_path);
  let resolved_key =
    resolve_bound_attachment_source_id(yjs_payload, source_blob_key, allow_image).map_err(|error| error.to_string())?;

  let store = SqlxGitSyncStore::new(pool.clone());
  let row = store
    .get_completed_blob_checksum(workspace_id, &resolved_key)
    .await
    .map_err(|error| {
      warn!(workspace_id = %workspace_id, blob_key = %resolved_key, %error, "git-sync: failed to load binary_document blob checksum");
      "referenced attachment blob checksum lookup failed".to_string()
    })?;

  let Some(checksum) = row else {
    return Err(format!(
      "referenced attachment blob '{resolved_key}' is missing or incomplete"
    ));
  };
  if let Some(checksum) = checksum.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
    return Ok(canonical_binary_document_hash_from_checksum(checksum));
  }

  let storage = blob_storage.ok_or_else(|| {
    format!("referenced attachment blob '{resolved_key}' has no stored checksum and blob storage is unavailable")
  })?;
  let bytes = read_workspace_blob_bytes(storage, workspace_id, &resolved_key).await?;
  Ok(canonical_binary_document_hash_from_bytes(&bytes))
}

/// Serialize one outbound `binary_document` by reading the raw bytes of its
/// resolved bound attachment blob from workspace object storage without loss.
pub async fn encode_outbound_binary_document(
  ctx: &OutboundEncodeContext<'_>,
  action: &SyncAction,
  doc: &MyoxusDocState,
  profile: &GitSyncProfile,
  existing_binding: Option<&GitSyncBinding>,
) -> Result<EncodedOutboundDocument, String> {
  let yjs_payload = match ctx.non_markdown_snapshots.get(&doc.doc_id) {
    Some(snapshot) => snapshot.clone(),
    None => {
      let doc_service = DocService::new(Arc::new(SqlxDocStore::new(ctx.pool.clone())));
      doc_service
        .load
        .load_full_doc_with_revision_bounded(
          profile.workspace_id,
          doc.doc_id,
          doc_service.snapshot_ingress_max_bytes(),
        )
        .await
        .map(|state| state.payload)
        .map_err(|error| format!("load binary_document snapshot {}: {error}", doc.doc_id))?
    }
  };
  let target_path = action
    .repo_path
    .as_deref()
    .or_else(|| existing_binding.map(|b| b.repo_path.as_str()))
    .or(doc.planned_repo_path.as_deref())
    .unwrap_or_default();
  let allow_image = allows_image_block_fallback(existing_binding.map(|b| b.repo_path.as_str()).unwrap_or(target_path));
  let expected_key = existing_binding.and_then(|b| b.source_blob_key.as_deref());
  let resolved_key = resolve_bound_attachment_source_id(&yjs_payload, expected_key, allow_image)
    .map_err(|error| format!("resolve outbound binary_document {}: {error}", doc.doc_id))?;

  // Verify the referenced blob is an active completed object owned by this
  // workspace BEFORE touching object storage (defense-in-depth against
  // TOCTOU deletion or cross-workspace key injection).
  let blob_meta = SqlxGitSyncStore::new(ctx.pool.clone())
    .get_completed_blob_search_text_and_mime(profile.workspace_id, &resolved_key)
    .await
    .map_err(|error| format!("inspect outbound binary_document blob metadata: {error}"))?;
  let Some((existing_search_text, mime)) = blob_meta else {
    return Err(format!(
      "referenced outbound attachment blob '{resolved_key}' is missing or incomplete in workspace"
    ));
  };

  let bytes = read_workspace_blob_bytes(ctx.blob_storage, profile.workspace_id, &resolved_key).await?;
  let git_source_hash = hex::encode(Sha256::digest(&bytes));
  if let Some(expected_ml) = doc.content_hash.as_deref().filter(|h| !h.is_empty())
    && canonical_binary_document_hash_from_bytes(&bytes) != expected_ml
  {
    return Err(format!(
      "outbound binary_document {} blob bytes changed between planning and export",
      doc.doc_id
    ));
  }

  // Populate `blobs.extracted_search_text` if the user replaced the attachment
  // with a newly uploaded blob that has not yet been text-extracted.
  let extracted_search_text = if existing_search_text.is_none() {
    extract_search_text_for_binary(target_path, &mime, &bytes)
      .await
      .map(|text| (resolved_key.clone(), text))
  } else {
    None
  };

  debug!(
    doc_id = %doc.doc_id,
    blob_key = %resolved_key,
    byte_len = bytes.len(),
    "encoded outbound binary_document losslessly"
  );

  Ok(EncodedOutboundDocument {
    bytes,
    git_source_hash,
    source_blob_key_update: Some(resolved_key),
    extracted_search_text,
  })
}

/// Materialize Git binary bytes during `GitWins` conflict resolution for a
/// `binary_document` binding, enforcing the live Admin `mime_policy` before
/// staging or writing DB state, preserving companion user notes on the page
/// (falling back to a fresh Attachment Page ONLY on `AuthError::NotFound` so
/// transient DB/IO/decode/size errors never overwrite user notes), and
/// persisting freshly detected `mime_type` + bounded `extracted_search_text`.
pub async fn prepare_conflict_git_wins(
  store: &SqlxGitSyncStore,
  _blob_storage: Option<&dyn BlobStoragePort>,
  profile: &GitSyncProfile,
  conflict: &GitSyncConflict,
  target_git_path: &str,
  git_repo: Option<&dyn GitRepositoryPort>,
  mime_policy: &MimePolicyConfig,
) -> Result<ResolvedConflictPayload, ConflictResolutionError> {
  let repo = git_repo.ok_or_else(|| {
    ConflictResolutionError::Validation(
      "prepared Git repository is required to resolve binary_document GitWins conflict".into(),
    )
  })?;
  let bytes = repo
    .read_file_bounded(target_git_path, MAX_FILE_SIZE_BYTES)
    .await
    .map_err(|error| ConflictResolutionError::Git(format!("read Git file {target_git_path}: {error}")))?;

  let file_name = file_name_from_repo_path(target_git_path);
  let detected = detect_mime(&bytes, &file_name, "");
  match evaluate_policy(&detected, mime_policy) {
    MimePolicyDecision::Allow => {}
    MimePolicyDecision::Warn { reason } => {
      warn!(
        conflict_id = %conflict.id,
        repo_path = %target_git_path,
        effective_mime = %detected.effective_mime,
        reason = %reason,
        "git-sync binary_document conflict GitWins admitted under warn MIME policy"
      );
    }
    MimePolicyDecision::Deny { reason } => {
      return Err(ConflictResolutionError::Validation(reason));
    }
  }

  let git_source_hash = hex::encode(Sha256::digest(&bytes));
  let embed_cfg = attachment_embed_config(target_git_path, &detected.effective_mime);
  let persisted_mime = detected.effective_mime;
  let blob_key = blob_key_for_content(profile.id, &git_source_hash);
  let default_title = title_from_repo_path(target_git_path);

  let existing_binding = match conflict.binding_id {
    Some(binding_id) => match store.get_binding(binding_id).await {
      Ok(binding) => Some(binding),
      Err(GitSyncStoreError::NotFound) => None,
      Err(error) => {
        return Err(ConflictResolutionError::Storage(format!(
          "failed to load conflict binding: {error}"
        )));
      }
    },
    None => None,
  };
  let expected_blob_key = existing_binding.as_ref().and_then(|b| b.source_blob_key.as_deref());
  let allow_image = allows_image_block_fallback(
    existing_binding
      .as_ref()
      .map(|b| b.repo_path.as_str())
      .unwrap_or(target_git_path),
  );

  let pool = store.pool();
  let title = load_existing_doc_title(&pool, profile.workspace_id, conflict.doc_id)
    .await
    .filter(|t| !t.trim().is_empty())
    .unwrap_or(default_title);

  let spec = AttachmentBlockSpec {
    source_id: &blob_key,
    name: &file_name,
    mime: &persisted_mime,
    size: bytes.len() as i64,
    embed: embed_cfg.embed,
    style: embed_cfg.style,
  };

  let doc_service = DocService::new(Arc::new(SqlxDocStore::new(pool.clone())));
  let yjs_binary = match doc_service
    .load
    .load_full_doc_with_revision_bounded(
      profile.workspace_id,
      conflict.doc_id,
      doc_service.snapshot_ingress_max_bytes(),
    )
    .await
  {
    Ok(state) => patch_bound_attachment_in_yjs(&state.payload, expected_blob_key, allow_image, &title, &spec)
      .map_err(|error| ConflictResolutionError::Storage(format!("patch attachment page on GitWins: {error}")))?,
    Err(myoxus_application::auth::AuthError::NotFound(_)) => build_attachment_page_yjs(&title, &spec),
    Err(error) => {
      return Err(ConflictResolutionError::Storage(format!(
        "load existing attachment page snapshot on GitWins: {error}"
      )));
    }
  };

  let extracted_search_text = extract_search_text_for_binary(target_git_path, &persisted_mime, &bytes).await;
  let blob_len = bytes.len();

  Ok(ResolvedConflictPayload {
    title,
    yjs_binary,
    baseline_content_hash: git_source_hash.clone(),
    git_source_hash: git_source_hash.clone(),
    primary_mode: None,
    source_blob_key: Some(blob_key.clone()),
    blobs: vec![ResolvedConflictBlob {
      original_source: target_git_path.to_string(),
      blob_key,
      mime: persisted_mime,
      size: blob_len,
      checksum: git_source_hash,
      bytes: Bytes::from(bytes),
      extracted_search_text,
    }],
  })
}

/// Best-effort bounded search-text extraction (<= 64 KiB).
///
/// - `.pdf`, `.doc`, `.rtf`, `.fodt`, `.odt`, `.docx`, `.html` run inside the
///   resource-limited `SubprocessContextParser` child process so untrusted
///   document parsing never blocks or crashes the API/worker process.
/// - `.txt`, `.csv`, `.json`, `.yaml`, `.yml`, `.xml` extract bounded UTF-8
///   directly in-memory without spawning a subprocess.
/// - All other formats (media, scanned/empty PDFs, spreadsheets, archives,
///   binary blobs) return `None` without failing sync.
pub async fn extract_search_text_for_binary(repo_path: &str, effective_mime: &str, bytes: &[u8]) -> Option<String> {
  if bytes.is_empty() || bytes.len() as u64 > MAX_FILE_SIZE_BYTES {
    return None;
  }
  let ext = file_extension_lower(repo_path);
  let subprocess_mime = match ext.as_deref() {
    Some("pdf") => Some("application/pdf"),
    Some("doc") => Some("application/msword"),
    Some("rtf") => Some("application/rtf"),
    Some("fodt") => Some("application/vnd.oasis.opendocument.text-flat-xml"),
    Some("odt") => Some("application/vnd.oasis.opendocument.text"),
    Some("docx") => Some("application/vnd.openxmlformats-officedocument.wordprocessingml.document"),
    Some("html" | "htm") => Some("text/html"),
    _ => match effective_mime
      .split(';')
      .next()
      .unwrap_or("")
      .trim()
      .to_ascii_lowercase()
      .as_str()
    {
      "application/pdf" => Some("application/pdf"),
      "application/msword" => Some("application/msword"),
      "application/rtf" | "text/rtf" => Some("application/rtf"),
      "application/vnd.oasis.opendocument.text-flat-xml" => Some("application/vnd.oasis.opendocument.text-flat-xml"),
      "application/vnd.oasis.opendocument.text" => Some("application/vnd.oasis.opendocument.text"),
      "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => {
        Some("application/vnd.openxmlformats-officedocument.wordprocessingml.document")
      }
      "text/html" => Some("text/html"),
      _ => None,
    },
  };

  if let Some(parser_mime) = subprocess_mime {
    let executable = resolve_subprocess_executable()?;
    let parser = SubprocessContextParser { executable };
    return parser
      .extract_bounded_search_text(
        bytes,
        parser_mime,
        MAX_FILE_SIZE_BYTES,
        GIT_SYNC_SEARCH_TEXT_MAX_BYTES,
        GIT_SYNC_SEARCH_TEXT_TIMEOUT_MS,
      )
      .await;
  }

  if matches!(ext.as_deref(), Some("txt" | "csv" | "json" | "yaml" | "yml" | "xml")) {
    return extract_bounded_utf8_text(bytes, GIT_SYNC_SEARCH_TEXT_MAX_BYTES);
  }

  None
}

fn extract_bounded_utf8_text(bytes: &[u8], max_bytes: usize) -> Option<String> {
  if bytes.is_empty() || max_bytes == 0 {
    return None;
  }
  // Read at most `max_bytes + 4` bytes so a multi-byte UTF-8 sequence straddling
  // `max_bytes` can be decoded cleanly before truncation.
  let prefix = &bytes[..bytes.len().min(max_bytes.saturating_add(4))];
  let valid = match std::str::from_utf8(prefix) {
    Ok(text) => text,
    Err(err) => {
      let valid_up_to = err.valid_up_to();
      if valid_up_to == 0 {
        return None;
      }
      std::str::from_utf8(&prefix[..valid_up_to]).ok()?
    }
  };
  let stripped = valid.strip_prefix('\u{feff}').unwrap_or(valid);
  truncate_search_text(stripped, max_bytes)
}

async fn read_workspace_blob_bytes(
  storage: &dyn BlobStoragePort,
  workspace_id: Uuid,
  blob_key: &str,
) -> Result<Vec<u8>, String> {
  let storage_key = BlobKey::parse(blob_key)
    .map_err(|error| {
      warn!(workspace_id = %workspace_id, blob_key, %error, "git-sync: invalid workspace blob key");
      "referenced attachment blob key is invalid".to_string()
    })?
    .storage_key(workspace_id);
  let blob = storage
    .read_blob_bounded(&storage_key, MAX_FILE_SIZE_BYTES)
    .await
    .map_err(|error| {
      warn!(workspace_id = %workspace_id, blob_key, %error, "git-sync: failed to read workspace blob bytes");
      "referenced attachment blob could not be read from storage".to_string()
    })?;
  Ok(blob.data.to_vec())
}

async fn load_existing_doc_title(pool: &PgPool, workspace_id: Uuid, doc_id: Uuid) -> Option<String> {
  SqlxGitSyncStore::new(pool.clone())
    .get_active_document_title(workspace_id, doc_id)
    .await
    .ok()
    .flatten()
}

fn file_extension_lower(repo_path: &str) -> Option<String> {
  Path::new(repo_path)
    .extension()
    .and_then(|ext| ext.to_str())
    .map(str::to_ascii_lowercase)
}

fn file_name_from_repo_path(repo_path: &str) -> String {
  Path::new(repo_path)
    .file_name()
    .and_then(|name| name.to_str())
    .filter(|name| !name.is_empty())
    .unwrap_or("attachment")
    .to_string()
}

fn title_from_repo_path(repo_path: &str) -> String {
  Path::new(repo_path)
    .file_stem()
    .and_then(|stem| stem.to_str())
    .map(str::trim)
    .filter(|stem| !stem.is_empty())
    .unwrap_or("Attachment")
    .to_string()
}

fn fallback_mime(mime_clean: &str) -> String {
  if mime_clean.is_empty() {
    "application/octet-stream".to_string()
  } else {
    mime_clean.to_string()
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn embed_matrix_matches_native_virgultum_viewers() {
    let pdf = attachment_embed_config("content/docs/report.pdf", "application/pdf");
    assert!(pdf.embed);
    assert_eq!(pdf.style, Some("pdf"));
    assert_eq!(pdf.mime, "application/pdf");

    for ext in ["doc", "rtf", "fodt", "docx", "odt"] {
      let cfg = attachment_embed_config(&format!("content/a.{ext}"), "application/octet-stream");
      assert!(cfg.embed, "{ext} must embed inline");
      assert_eq!(cfg.style, Some("pdf"), "{ext} must use pdf/office viewer style");
    }

    let mp3 = attachment_embed_config("content/audio/interview.mp3", "application/octet-stream");
    assert!(mp3.embed);
    assert_eq!(mp3.style, None);
    assert!(mp3.mime.starts_with("audio/"));

    let mp4 = attachment_embed_config("content/video/demo.mp4", "application/octet-stream");
    assert!(mp4.embed);
    assert_eq!(mp4.style, Some("video"));
    assert!(mp4.mime.starts_with("video/"));

    for ext in ["txt", "csv", "json", "yaml", "yml", "xml", "html"] {
      let cfg = attachment_embed_config(&format!("content/data.{ext}"), "application/octet-stream");
      assert!(cfg.embed, "{ext} text file must embed inline");
      assert_eq!(cfg.style, None);
    }

    for ext in ["xlsx", "xls", "ods", "ppt", "odp", "pptx", "png", "zip", "bin"] {
      let cfg = attachment_embed_config(&format!("content/file.{ext}"), "application/octet-stream");
      assert!(!cfg.embed, "{ext} must render as clean attachment card (embed=false)");
      assert_eq!(cfg.style, None);
    }
  }

  #[test]
  fn bounded_utf8_text_strips_bom_nul_and_truncates_utf8_safely() {
    let input = format!("\u{feff}Hello\0World {}", "ä".repeat(40_000));
    let out = extract_bounded_utf8_text(input.as_bytes(), 100).unwrap();
    assert!(out.len() <= 100);
    assert!(!out.contains('\0'));
    assert!(out.starts_with("Hello World"));
  }
}
