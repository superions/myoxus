// SPDX-License-Identifier: AGPL-3.0-or-later
//! Unified document codec registry for Git Sync (`Markdown`, `Docx`, `Odt`,
//! `Pptx`, and `BinaryDocument`).
//!
//! All `match source_format` dispatch across inbound import preparation,
//! canonical Myoxus-side hashing (`M_L`), outbound Git serialization, and
//! conflict payload materialization lives inside this module so `runner/`,
//! `executor/documents.rs`, `persist.rs`, and `conflicts/` remain
//! format-agnostic.

pub mod binary_document;
pub mod markdown;
pub mod office;

use std::collections::{BTreeMap, HashMap};

use bytes::Bytes;
use sqlx::PgPool;
use uuid::Uuid;

use myoxus_application::git_sync::backend::GitRepositoryPort;
use myoxus_application::git_sync::doc_reconcile_plan::{MyoxusDocState, SyncAction};
use myoxus_application::mime_policy::MimePolicyConfig;
use myoxus_application::ports::BlobStoragePort;
use myoxus_domain::git_sync::{GitSyncBinding, GitSyncConflict, GitSyncProfile, GitSyncSourceFormat};
use myoxus_infrastructure::git_sync::SqlxGitSyncStore;

use super::conflicts::ConflictResolutionError;
use super::executor::{PrepareMyoxusDocumentsInput, PreparedMyoxusDocumentActions};

/// Blob payload materialized during `GitWins` conflict resolution for non-Markdown
/// documents (embedded Office media or `binary_document` payload).
#[derive(Debug, Clone)]
pub struct ResolvedConflictBlob {
  pub original_source: String,
  pub blob_key: String,
  pub mime: String,
  pub size: usize,
  pub checksum: String,
  pub bytes: Bytes,
  pub extracted_search_text: Option<String>,
}

/// Prepared document snapshot and baselines returned by a codec during
/// conflict resolution (`GitWins` or `ManualMerge`).
#[derive(Debug, Clone)]
pub struct ResolvedConflictPayload {
  pub title: String,
  pub yjs_binary: Vec<u8>,
  /// Canonical Myoxus-side content baseline (`M_L`).
  pub baseline_content_hash: String,
  /// Independently observed Git-side hash (`M_G`).
  pub git_source_hash: String,
  /// Optional presentation mode override (e.g. `"presentation"` for `.pptx`).
  pub primary_mode: Option<String>,
  /// Updated bound blob key for `binary_document` bindings.
  pub source_blob_key: Option<String>,
  /// Extracted media or binary blobs to promote & reserve atomically.
  pub blobs: Vec<ResolvedConflictBlob>,
}

/// Shared runtime context passed into outbound document serialization.
pub struct OutboundEncodeContext<'a> {
  pub pool: &'a PgPool,
  pub blob_storage: &'a dyn BlobStoragePort,
  /// Frozen Yjs snapshots captured during Stage 2 planning for non-Markdown
  /// bindings so outbound serialization encodes the exact snapshot hashed in `M_L`.
  pub non_markdown_snapshots: &'a HashMap<Uuid, Vec<u8>>,
}

/// Serialized outbound Git file bytes together with the exact observed Git hash
/// (`M_G`) to persist on `git_sync_document_bindings.content_hash`.
#[derive(Debug, Clone)]
pub struct EncodedOutboundDocument {
  pub bytes: Vec<u8>,
  /// Exact Git-side hash (`M_G`): Markdown body hash for `.md`, raw file SHA-256
  /// for Office and `binary_document` files.
  pub git_source_hash: String,
  /// Optional updated `source_blob_key` when a `binary_document` attachment was
  /// replaced on the Myoxus page.
  pub source_blob_key_update: Option<String>,
  /// Optional `(blob_key, extracted_search_text)` backfilled when an outbound
  /// `binary_document` replaced its bound blob with a newly uploaded asset.
  pub extracted_search_text: Option<(String, String)>,
}

/// Unified format-codec capability contract implemented by each document codec.
///
/// Conflict resolution capabilities are NOT implemented per codec; they live
/// exclusively in `myoxus_domain::git_sync::allowed_resolutions_for_conflict`.
pub trait GitSyncDocumentCodec: Send + Sync {
  /// Primary storage format handled by this codec.
  fn source_format(&self) -> GitSyncSourceFormat;
}

/// Static codec handle returned by [`codec_for`].
pub fn codec_for(source_format: GitSyncSourceFormat) -> &'static dyn GitSyncDocumentCodec {
  match source_format {
    GitSyncSourceFormat::Markdown => &markdown::MARKDOWN_CODEC,
    GitSyncSourceFormat::Docx => &office::DOCX_CODEC,
    GitSyncSourceFormat::Odt => &office::ODT_CODEC,
    GitSyncSourceFormat::Pptx => &office::PPTX_CODEC,
    GitSyncSourceFormat::BinaryDocument => &binary_document::BINARY_DOCUMENT_CODEC,
  }
}

/// Resolve the authoritative [`GitSyncSourceFormat`] for an outbound or
/// inbound document action without hardcoding `Markdown` at callers.
pub fn source_format_for_action(
  action: &SyncAction,
  binding_map: &HashMap<Uuid, &GitSyncBinding>,
) -> GitSyncSourceFormat {
  binding_map
    .get(&action.binding_id)
    .map(|binding| binding.source_format)
    .unwrap_or(action.source_format)
}

/// Prepare all inbound Myoxus document actions (`Markdown`, `Docx`, `Odt`,
/// `Pptx`, `BinaryDocument`) through the unified codec registry.
pub async fn prepare_inbound_documents(
  pool: &PgPool,
  input: PrepareMyoxusDocumentsInput<'_>,
) -> Result<PreparedMyoxusDocumentActions, String> {
  let profile = input.profile;
  let bindings = input.bindings;
  let non_markdown_docs = input.non_markdown_docs;
  let blob_storage = input.blob_storage;
  let resolved_placements = input.resolved_placements;

  let mut prepared = markdown::prepare_inbound_markdown_documents(pool, input).await?;
  office::prepare_inbound_office_documents(
    pool,
    blob_storage,
    profile,
    non_markdown_docs,
    resolved_placements,
    &mut prepared,
  )
  .await?;
  binary_document::prepare_inbound_binary_documents(
    pool,
    profile,
    bindings,
    non_markdown_docs,
    resolved_placements,
    &mut prepared,
  )
  .await?;
  Ok(prepared)
}

/// Compute the canonical Myoxus-side content hash (`M_L`) for a non-Markdown
/// document binding (`Docx`, `Odt`, `Pptx`, `BinaryDocument`).
#[allow(clippy::too_many_arguments)]
pub async fn compute_myoxus_content_hash(
  pool: &PgPool,
  blob_storage: Option<&dyn BlobStoragePort>,
  workspace_id: Uuid,
  source_format: GitSyncSourceFormat,
  repo_path: &str,
  title: &str,
  yjs_payload: &[u8],
  source_blob_key: Option<&str>,
) -> Result<String, String> {
  match source_format {
    GitSyncSourceFormat::Docx | GitSyncSourceFormat::Odt | GitSyncSourceFormat::Pptx => {
      office::compute_myoxus_office_hash(pool, workspace_id, source_format, title, yjs_payload).await
    }
    GitSyncSourceFormat::BinaryDocument => {
      binary_document::compute_myoxus_binary_document_hash(
        pool,
        blob_storage,
        workspace_id,
        repo_path,
        yjs_payload,
        source_blob_key,
      )
      .await
    }
    GitSyncSourceFormat::Markdown => {
      Err("compute_myoxus_content_hash is only for non-Markdown document bindings".to_string())
    }
  }
}

/// Serialize one outbound Myoxus document (`CreateInGit` / `PushToGit`) to raw
/// repository file bytes by dispatching on its [`GitSyncSourceFormat`].
pub async fn encode_outbound_document_bytes(
  ctx: &OutboundEncodeContext<'_>,
  source_format: GitSyncSourceFormat,
  action: &SyncAction,
  doc: &MyoxusDocState,
  profile: &GitSyncProfile,
  existing_binding: Option<&GitSyncBinding>,
) -> Result<EncodedOutboundDocument, String> {
  match source_format {
    GitSyncSourceFormat::Markdown => {
      let bytes = markdown::encode_outbound_markdown(action, doc, profile)?;
      let git_source_hash = doc
        .content_hash
        .clone()
        .ok_or_else(|| format!("outbound Markdown document {} missing content_hash", action.doc_id))?;
      Ok(EncodedOutboundDocument {
        bytes,
        git_source_hash,
        source_blob_key_update: None,
        extracted_search_text: None,
      })
    }
    GitSyncSourceFormat::Docx | GitSyncSourceFormat::Odt | GitSyncSourceFormat::Pptx => {
      office::encode_outbound_office(ctx, source_format, action, doc, profile).await
    }
    GitSyncSourceFormat::BinaryDocument => {
      binary_document::encode_outbound_binary_document(ctx, action, doc, profile, existing_binding).await
    }
  }
}

/// Materialize the winning Git payload during `GitWins` conflict resolution by
/// dispatching strictly on `source_format` (independent of any later profile
/// mode changes), enforcing the live Admin `mime_policy` on non-Markdown byte
/// ingestion before staging blobs or modifying database state.
#[allow(clippy::too_many_arguments)]
pub async fn prepare_conflict_git_wins(
  source_format: GitSyncSourceFormat,
  store: &SqlxGitSyncStore,
  blob_storage: Option<&dyn BlobStoragePort>,
  profile: &GitSyncProfile,
  conflict: &GitSyncConflict,
  target_git_path: &str,
  git_repo: Option<&dyn GitRepositoryPort>,
  mime_policy: &MimePolicyConfig,
) -> Result<ResolvedConflictPayload, ConflictResolutionError> {
  match source_format {
    GitSyncSourceFormat::Markdown => {
      markdown::prepare_conflict_git_wins(store, profile, conflict, target_git_path, git_repo).await
    }
    GitSyncSourceFormat::Docx | GitSyncSourceFormat::Odt | GitSyncSourceFormat::Pptx => {
      office::prepare_conflict_git_wins(
        source_format,
        store,
        blob_storage,
        profile,
        conflict,
        target_git_path,
        git_repo,
        mime_policy,
      )
      .await
    }
    GitSyncSourceFormat::BinaryDocument => {
      binary_document::prepare_conflict_git_wins(
        store,
        blob_storage,
        profile,
        conflict,
        target_git_path,
        git_repo,
        mime_policy,
      )
      .await
    }
  }
}

/// Materialize a manually merged payload during `ManualMerge` conflict
/// resolution. Only [`GitSyncSourceFormat::Markdown`] permits `ManualMerge`.
pub async fn prepare_conflict_manual_merge(
  source_format: GitSyncSourceFormat,
  store: &SqlxGitSyncStore,
  profile: &GitSyncProfile,
  target_git_path: &str,
  merged_content: &str,
) -> Result<ResolvedConflictPayload, ConflictResolutionError> {
  match source_format {
    GitSyncSourceFormat::Markdown => {
      markdown::prepare_conflict_manual_merge(store, profile, target_git_path, merged_content).await
    }
    other => Err(ConflictResolutionError::InvalidResolution(format!(
      "ManualMerge is not supported for {} conflicts",
      other.as_str()
    ))),
  }
}

/// Batch-load verified completed workspace blob checksums (`blob_key -> sha256`)
/// for canonical `M_L` hashing across Office and BinaryDocument codecs.
pub(super) async fn load_workspace_blob_checksums(
  pool: &PgPool,
  workspace_id: Uuid,
  keys: &[String],
) -> Result<BTreeMap<String, String>, String> {
  SqlxGitSyncStore::new(pool.clone())
    .load_completed_blob_checksums(workspace_id, keys)
    .await
    .map_err(|error| {
      tracing::warn!(workspace_id = %workspace_id, %error, "git-sync: failed to load workspace blob checksums");
      "workspace blob checksum lookup failed".to_string()
    })
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn codec_registry_dispatches_every_source_format() {
    for format in [
      GitSyncSourceFormat::Markdown,
      GitSyncSourceFormat::Docx,
      GitSyncSourceFormat::Odt,
      GitSyncSourceFormat::Pptx,
      GitSyncSourceFormat::BinaryDocument,
    ] {
      assert_eq!(codec_for(format).source_format(), format);
    }
  }
}
