// SPDX-License-Identifier: AGPL-3.0-or-later
//! Transport-agnostic semantic Git-Sync conflict resolution.
//!
//! Resolving a conflict must change the next sync decision, not only the
//! `git_sync_conflicts.resolution` marker. This module owns the server-side
//! resolution logic without any GraphQL/HTTP transport dependency so GraphQL,
//! Admin, and CLI callers share one authoritative contract:
//! - Enforces server-authoritative [`allowed_resolutions_for_conflict`] /
//!   [`allowed_file_conflict_resolutions`] (`ManualMerge` is limited to
//!   non-`RenameVsRename` Markdown document conflicts).
//! - Stages any inbound blob objects before opening the database transaction
//!   and cleans up unreferenced newly staged objects if the DB commit fails.
//! - Commits snapshot, Organizer, binding, baseline, blob accounting, search
//!   text, and conflict resolution atomically in one PostgreSQL transaction via
//!   `SqlxGitSyncStore::commit_resolved_document_conflict` or
//!   `commit_resolved_file_conflict`, reusing the shared lock order
//!   (`git_sync_profiles FOR UPDATE` -> `db$<ws>$folders` first-create lock ->
//!   sorted `{workspace_root, organizer, leaf doc}` locks -> conflict row ->
//!   `docs FOR UPDATE`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use bytes::Bytes;
use sha2::{Digest, Sha256};
use thiserror::Error;
use tracing::{info, instrument};
use uuid::Uuid;

use myoxus_application::doc::DocService;
use myoxus_application::git_sync::backend::GitRepositoryPort;
use myoxus_application::git_sync::export::{self, GitSyncWriterScope, PathPlanDocument};
use myoxus_application::git_sync::file_reconcile::{blob_key_for_content, blob_key_for_repo_path};
use myoxus_application::git_sync::hierarchy::{
  self, InboundOrganizerDocument, InboundOrganizerPlanInput, PreparedOrganizerPlan,
};
use myoxus_application::git_sync::projection;
use myoxus_application::git_sync::reconcile::ReconcileAction;
use myoxus_application::markdown::content_hash;
use myoxus_application::organizer::OrganizerService;
use myoxus_application::ports::{BlobStoragePort, BlobWriteRequest};
use myoxus_domain::git_sync::{
  ConflictResolution, ConflictType, GitSyncConflict, GitSyncFileBaseline, GitSyncFileBinding, GitSyncFileConflict,
  GitSyncProfile, GitSyncSourceFormat, allowed_file_conflict_resolutions, allowed_resolutions_for_conflict,
};
use myoxus_infrastructure::doc::SqlxDocStore;
use myoxus_infrastructure::git_sync::{
  Git2Adapter, GitSyncStoreError, ResolvedDocumentBindingPatch, ResolvedDocumentBlobWrite,
  ResolvedDocumentConflictCommit, ResolvedDocumentSnapshotWrite, ResolvedFileConflictCommit, SqlxGitSyncStore,
};

use crate::config::AppConfig;

use super::{codecs, credential, policy::EffectiveGitSyncPolicy, repo};

/// Transport-agnostic error returned by Git-Sync conflict resolution.
#[derive(Debug, Error)]
pub enum ConflictResolutionError {
  #[error("{0} is already resolved")]
  AlreadyResolved(&'static str),
  #[error("{0}")]
  InvalidResolution(String),
  #[error("{0}")]
  Validation(String),
  #[error("{0}")]
  NotFound(String),
  #[error("{0}")]
  Git(String),
  #[error("{0}")]
  Storage(String),
}

/// Shared dependency bundle passed into document and file conflict resolution.
pub struct ConflictResolutionContext<'a> {
  pub store: &'a SqlxGitSyncStore,
  pub profile: &'a GitSyncProfile,
  pub resolved_by: Uuid,
  pub blob_storage: Option<&'a dyn BlobStoragePort>,
  pub config: Option<&'a AppConfig>,
  pub policy: Option<&'a EffectiveGitSyncPolicy>,
}

/// Apply a document conflict resolution and commit all side effects atomically
/// in one PostgreSQL transaction.
///
/// The baseline update is intentionally asymmetric:
/// - `GitWins` applies Git content (when content diverged) and/or Organizer
///   placement (for `RenameVsRename` / `RenameVsModify`), records exact Git
///   path/hash observations, and advances the normalized Myoxus baseline so the
///   next run converges cleanly.
/// - `ManualMerge` writes merged Markdown into Myoxus while retaining the old
///   Myoxus content baseline and updating observed Git hash/path so the next
///   run pushes the merged result to Git.
/// - `MyoxusWins` keeps Myoxus content/placement and advances observed Git
///   path/hash (and structural baseline for `RenameVsRename` / `RenameVsModify`)
///   so the next run pushes/moves Myoxus truth to Git cleanly.
/// - `Dismissed` only marks the conflict without hiding underlying divergence.
#[instrument(skip(ctx, conflict, merged_content), fields(conflict_id = %conflict.id, resolution = %resolution))]
pub async fn resolve_document_conflict(
  ctx: &ConflictResolutionContext<'_>,
  conflict: &GitSyncConflict,
  resolution: ConflictResolution,
  merged_content: Option<String>,
) -> Result<(), ConflictResolutionError> {
  let mut git_repo = None;
  let mut commit_oid = None;

  // Prepare the mirror only when GitWins must fetch raw Git bytes that are not
  // already captured inline on the conflict row (e.g. non-Markdown or missing
  // text payload).
  let needs_git_repo = resolution == ConflictResolution::GitWins
    && !matches!(conflict.conflict_type, ConflictType::RenameVsRename)
    && (conflict.source_format != GitSyncSourceFormat::Markdown || conflict.git_content.is_none());

  if needs_git_repo {
    if conflict.resolution != ConflictResolution::Open
      || !ctx
        .store
        .conflict_is_open(conflict.id, false)
        .await
        .map_err(|_| ConflictResolutionError::Storage("conflict state is unavailable".into()))?
    {
      return Err(ConflictResolutionError::AlreadyResolved("conflict"));
    }
    let config = ctx
      .config
      .ok_or_else(|| ConflictResolutionError::Validation("server config is required to read Git repository".into()))?;
    let policy = ctx
      .policy
      .ok_or_else(|| ConflictResolutionError::Validation("effective Git Sync policy is required".into()))?;
    let prepared = prepare_git_repo_for_resolution(ctx.store, ctx.profile, config, policy).await?;
    commit_oid = prepared.head_oid().await.ok();
    git_repo = Some(prepared);
  }

  let repo_ref = git_repo.as_ref().map(|r| r as &dyn GitRepositoryPort);
  resolve_document_conflict_with_prepared_git_repo(
    ctx,
    conflict,
    resolution,
    merged_content,
    repo_ref,
    commit_oid.as_deref(),
  )
  .await
}

/// Testable core for document conflict resolution accepting an already prepared
/// [`GitRepositoryPort`].
#[instrument(skip(ctx, conflict, merged_content, git_repo), fields(conflict_id = %conflict.id, resolution = %resolution))]
pub async fn resolve_document_conflict_with_prepared_git_repo(
  ctx: &ConflictResolutionContext<'_>,
  conflict: &GitSyncConflict,
  resolution: ConflictResolution,
  merged_content: Option<String>,
  git_repo: Option<&dyn GitRepositoryPort>,
  commit_oid: Option<&str>,
) -> Result<(), ConflictResolutionError> {
  if conflict.resolution != ConflictResolution::Open
    || !ctx
      .store
      .conflict_is_open(conflict.id, false)
      .await
      .map_err(|_| ConflictResolutionError::Storage("conflict state is unavailable".into()))?
  {
    return Err(ConflictResolutionError::AlreadyResolved("conflict"));
  }

  let binding = match conflict.binding_id {
    Some(binding_id) => Some(
      ctx
        .store
        .get_binding(binding_id)
        .await
        .map_err(|e| ConflictResolutionError::Storage(format!("failed to load conflict binding: {e}")))?,
    ),
    None => None,
  };
  let effective_source_format = binding
    .as_ref()
    .map(|value| value.source_format)
    .unwrap_or(conflict.source_format);

  if resolution == ConflictResolution::Open {
    return Err(ConflictResolutionError::InvalidResolution(
      "Open is not a valid resolution target".into(),
    ));
  }
  let allowed = allowed_resolutions_for_conflict(effective_source_format, conflict.conflict_type);
  if !allowed.contains(&resolution) {
    return Err(ConflictResolutionError::InvalidResolution(format!(
      "{resolution} is not allowed for {} ({}) conflicts",
      conflict.conflict_type,
      effective_source_format.as_str()
    )));
  }

  let target_git_path = conflict
    .git_repo_path
    .as_deref()
    .filter(|p| !p.trim().is_empty())
    .unwrap_or(conflict.repo_path.as_str());
  let is_structural = matches!(
    conflict.conflict_type,
    ConflictType::RenameVsRename | ConflictType::RenameVsModify
  );

  match resolution {
    ConflictResolution::Open => unreachable!("rejected above"),
    ConflictResolution::Dismissed => {
      ctx
        .store
        .commit_resolved_document_conflict(ResolvedDocumentConflictCommit {
          workspace_id: ctx.profile.workspace_id,
          profile_id: ctx.profile.id,
          conflict_id: conflict.id,
          doc_id: conflict.doc_id,
          resolution,
          resolved_by: ctx.resolved_by,
          snapshot: None,
          blobs: Vec::new(),
          organizer_plan: None,
          binding_patch: None,
        })
        .await
        .map_err(map_commit_error)?;
      info!(doc_id = %conflict.doc_id, "git-sync conflict dismissed without side effects");
      Ok(())
    }
    ConflictResolution::GitWins => {
      let mut resolved_payload: Option<codecs::ResolvedConflictPayload> = None;
      if conflict.conflict_type != ConflictType::RenameVsRename {
        resolved_payload = Some(
          codecs::prepare_conflict_git_wins(
            effective_source_format,
            ctx.store,
            ctx.blob_storage,
            ctx.profile,
            conflict,
            target_git_path,
            git_repo,
          )
          .await?,
        );
      }

      let current_doc = load_workspace_doc_projection(ctx.store, ctx.profile.workspace_id, conflict.doc_id).await?;
      let effective_title = resolved_payload
        .as_ref()
        .map(|payload| payload.title.as_str())
        .or_else(|| current_doc.as_ref().map(|doc| doc.title.as_str()))
        .unwrap_or("Git Sync Conflict Resolution");

      let mut organizer_plan: Option<PreparedOrganizerPlan> = None;
      let mut resolved_baseline_myoxus_path = binding.as_ref().and_then(|value| value.baseline_myoxus_path.clone());
      let title_changed = resolved_payload
        .as_ref()
        .is_some_and(|payload| current_doc.as_ref().is_some_and(|doc| doc.title != payload.title));
      if is_structural {
        let (org_plan, planned_myoxus_path) = plan_conflict_organizer_move(
          ctx.store,
          ctx.profile,
          conflict.doc_id,
          binding.as_ref().map(|b| b.id).unwrap_or_else(Uuid::nil),
          current_doc
            .as_ref()
            .and_then(|doc| doc.external_id.as_deref())
            .unwrap_or(&conflict.doc_id.to_string()),
          effective_title,
          target_git_path,
        )
        .await?;
        organizer_plan = org_plan;
        resolved_baseline_myoxus_path = Some(planned_myoxus_path);
      } else if title_changed {
        resolved_baseline_myoxus_path = Some(
          compute_conflict_baseline_myoxus_path(
            ctx.store,
            ctx.profile,
            conflict.doc_id,
            effective_title,
            target_git_path,
            None,
            &HashMap::new(),
          )
          .await?,
        );
      }

      let binding_patch = binding.as_ref().map(|existing| {
        let git_source_hash = resolved_payload
          .as_ref()
          .map(|payload| payload.git_source_hash.clone())
          .or_else(|| conflict.git_hash.clone())
          .or_else(|| existing.content_hash.clone());
        let baseline_content_hash = resolved_payload
          .as_ref()
          .map(|payload| payload.baseline_content_hash.clone());
        let source_blob_key = resolved_payload
          .as_ref()
          .and_then(|payload| payload.source_blob_key.clone())
          .or_else(|| existing.source_blob_key.clone());
        ResolvedDocumentBindingPatch {
          binding_id: existing.id,
          repo_path: target_git_path.to_string(),
          baseline_repo_path: Some(target_git_path.to_string()),
          baseline_myoxus_path: resolved_baseline_myoxus_path.clone(),
          content_hash: git_source_hash,
          structure_hash: Some(projection::structure_hash(target_git_path, effective_title)),
          source_blob_key,
          baseline_content_hash,
          baseline_commit_oid: commit_oid
            .map(ToOwned::to_owned)
            .or_else(|| existing.last_commit_oid.clone()),
        }
      });

      // Stage & verify any extracted Office media or binary_document blobs
      // before committing the PostgreSQL transaction, rolling back newly
      // promoted objects reference-safely if the transaction fails.
      let mut promoted_conflict_blobs = Vec::new();
      if let Some(payload) = resolved_payload.as_ref()
        && !payload.blobs.is_empty()
      {
        let blob_storage = ctx.blob_storage.ok_or_else(|| {
          ConflictResolutionError::Storage("blob storage is required to materialize conflict media blobs".into())
        })?;
        let mut seen_keys = HashSet::new();
        for blob in &payload.blobs {
          if !seen_keys.insert(blob.blob_key.as_str()) {
            continue;
          }
          match super::executor::blob_saga::promote_blob_durable(super::executor::blob_saga::BlobPromotionRequest {
            blob_storage,
            workspace_id: ctx.profile.workspace_id,
            profile_id: ctx.profile.id,
            repo_path: target_git_path,
            content_hash: &blob.checksum,
            bytes: &blob.bytes,
            mime_type: &blob.mime,
            blob_key_override: Some(&blob.blob_key),
            promotion_context: None,
          })
          .await
          {
            Ok(promoted) => promoted_conflict_blobs.push(promoted),
            Err(error) => {
              for prior in promoted_conflict_blobs.iter().filter(|item| item.newly_promoted) {
                let _ = ctx
                  .store
                  .cleanup_unreferenced_blob_object(blob_storage, &prior.storage_key)
                  .await;
              }
              return Err(ConflictResolutionError::Storage(format!(
                "materialize conflict media blob {}: {error}",
                blob.blob_key
              )));
            }
          }
        }
      }

      let commit_blobs: Vec<ResolvedDocumentBlobWrite<'_>> = resolved_payload
        .as_ref()
        .map(|payload| {
          let mut seen = HashSet::new();
          payload
            .blobs
            .iter()
            .filter(|blob| seen.insert(blob.blob_key.as_str()))
            .map(|blob| ResolvedDocumentBlobWrite {
              original_source: blob.original_source.as_str(),
              blob_key: blob.blob_key.as_str(),
              mime: blob.mime.as_str(),
              size: blob.size,
              checksum: blob.checksum.as_str(),
              extracted_search_text: blob.extracted_search_text.as_deref(),
            })
            .collect()
        })
        .unwrap_or_default();

      let snapshot_write = resolved_payload.as_ref().map(|payload| ResolvedDocumentSnapshotWrite {
        title: payload.title.as_str(),
        payload: payload.yjs_binary.as_slice(),
        primary_mode: payload.primary_mode.as_deref(),
      });

      if let Err(commit_err) = ctx
        .store
        .commit_resolved_document_conflict(ResolvedDocumentConflictCommit {
          workspace_id: ctx.profile.workspace_id,
          profile_id: ctx.profile.id,
          conflict_id: conflict.id,
          doc_id: conflict.doc_id,
          resolution,
          resolved_by: ctx.resolved_by,
          snapshot: snapshot_write,
          blobs: commit_blobs,
          organizer_plan: organizer_plan.as_ref(),
          binding_patch,
        })
        .await
      {
        if let Some(blob_storage) = ctx.blob_storage {
          for promoted in promoted_conflict_blobs.iter().filter(|item| item.newly_promoted) {
            let _ = ctx
              .store
              .cleanup_unreferenced_blob_object(blob_storage, &promoted.storage_key)
              .await;
          }
        }
        return Err(map_commit_error(commit_err));
      }
      // Once the SQL transaction committed (`blobs.deleted_at IS NULL`), no GC
      // worker can purge these objects; if concurrent GC removed a previously
      // soft-deleted object in the brief window before commit, restore it now.
      if let (Some(payload), Some(blob_storage)) = (resolved_payload.as_ref(), ctx.blob_storage) {
        for blob in &payload.blobs {
          if let Ok(parsed) = myoxus_application::ports::blob::BlobKey::parse(&blob.blob_key) {
            let storage_key = parsed.storage_key(ctx.profile.workspace_id);
            if matches!(
              blob_storage.read_blob_bounded(&storage_key, 1).await,
              Err(myoxus_application::ports::PortError::NotFound(_))
            ) {
              let _ = blob_storage
                .write_blob(BlobWriteRequest {
                  key: storage_key,
                  content_type: Some(blob.mime.clone()),
                  body: blob.bytes.clone(),
                })
                .await;
            }
          }
        }
      }
      info!(doc_id = %conflict.doc_id, "git-sync conflict resolved atomically with Git truth");
      Ok(())
    }
    ConflictResolution::ManualMerge => {
      let merged = merged_content
        .as_deref()
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| {
          ConflictResolutionError::Validation("mergedContent is required for ManualMerge resolution".into())
        })?;
      let resolved_payload =
        codecs::prepare_conflict_manual_merge(effective_source_format, ctx.store, ctx.profile, target_git_path, merged)
          .await?;
      let git_hash = conflict
        .git_hash
        .clone()
        .or_else(|| {
          conflict
            .git_content
            .as_deref()
            .map(|content| content_hash(&export::split_markdown_file(content).1))
        })
        .or_else(|| binding.as_ref().and_then(|b| b.content_hash.clone()));

      let binding_patch = binding.as_ref().map(|existing| {
        let baseline_myoxus_path = if is_structural {
          Some(target_git_path.to_string())
        } else {
          existing.baseline_myoxus_path.clone()
        };
        ResolvedDocumentBindingPatch {
          binding_id: existing.id,
          repo_path: target_git_path.to_string(),
          baseline_repo_path: Some(target_git_path.to_string()),
          baseline_myoxus_path,
          content_hash: git_hash.clone(),
          structure_hash: existing.structure_hash.clone(),
          source_blob_key: existing.source_blob_key.clone(),
          baseline_content_hash: None,
          baseline_commit_oid: None,
        }
      });

      ctx
        .store
        .commit_resolved_document_conflict(ResolvedDocumentConflictCommit {
          workspace_id: ctx.profile.workspace_id,
          profile_id: ctx.profile.id,
          conflict_id: conflict.id,
          doc_id: conflict.doc_id,
          resolution,
          resolved_by: ctx.resolved_by,
          snapshot: Some(ResolvedDocumentSnapshotWrite {
            title: &resolved_payload.title,
            payload: &resolved_payload.yjs_binary,
            primary_mode: resolved_payload.primary_mode.as_deref(),
          }),
          blobs: Vec::new(),
          organizer_plan: None,
          binding_patch,
        })
        .await
        .map_err(map_commit_error)?;
      info!(doc_id = %conflict.doc_id, "git-sync conflict resolved atomically with manual merge");
      Ok(())
    }
    ConflictResolution::MyoxusWins => {
      if !is_structural
        && effective_source_format == GitSyncSourceFormat::Markdown
        && conflict.myoxus_content.is_none()
        && conflict.myoxus_hash.is_none()
      {
        return Err(ConflictResolutionError::Validation(
          "myoxus content is required for MyoxusWins resolution".into(),
        ));
      }
      let git_hash = conflict
        .git_hash
        .clone()
        .or_else(|| {
          conflict
            .git_content
            .as_deref()
            .map(|content| content_hash(&export::split_markdown_file(content).1))
        })
        .or_else(|| binding.as_ref().and_then(|b| b.content_hash.clone()));

      let binding_patch = binding.as_ref().map(|existing| {
        // For structural conflicts, record `target_git_path` as both observed
        // Git path and `baseline_myoxus_path` so the next run sees
        // `git_moved == false` and `myoxus_moved == true` (whenever Myoxus's
        // current Organizer path differs) and cleanly moves/overwrites Git
        // while retiring `target_git_path`.
        let baseline_myoxus_path = if is_structural {
          Some(target_git_path.to_string())
        } else {
          existing.baseline_myoxus_path.clone()
        };
        ResolvedDocumentBindingPatch {
          binding_id: existing.id,
          repo_path: target_git_path.to_string(),
          baseline_repo_path: Some(target_git_path.to_string()),
          baseline_myoxus_path,
          content_hash: git_hash.clone(),
          structure_hash: existing.structure_hash.clone(),
          source_blob_key: existing.source_blob_key.clone(),
          baseline_content_hash: None,
          baseline_commit_oid: None,
        }
      });

      ctx
        .store
        .commit_resolved_document_conflict(ResolvedDocumentConflictCommit {
          workspace_id: ctx.profile.workspace_id,
          profile_id: ctx.profile.id,
          conflict_id: conflict.id,
          doc_id: conflict.doc_id,
          resolution,
          resolved_by: ctx.resolved_by,
          snapshot: None,
          blobs: Vec::new(),
          organizer_plan: None,
          binding_patch,
        })
        .await
        .map_err(map_commit_error)?;
      info!(doc_id = %conflict.doc_id, "git-sync conflict resolved atomically with Myoxus truth");
      Ok(())
    }
  }
}

/// Apply a file conflict resolution and commit binding, baseline, and conflict
/// marker atomically in one PostgreSQL transaction.
#[instrument(skip(ctx, conflict), fields(conflict_id = %conflict.id, resolution = %resolution))]
pub async fn resolve_file_conflict(
  ctx: &ConflictResolutionContext<'_>,
  conflict: &GitSyncFileConflict,
  resolution: ConflictResolution,
) -> Result<(), ConflictResolutionError> {
  if !ctx
    .store
    .conflict_is_open(conflict.id, true)
    .await
    .map_err(|_| ConflictResolutionError::Storage("file conflict state is unavailable".into()))?
  {
    return Err(ConflictResolutionError::AlreadyResolved("file conflict"));
  }
  let mut git_repo = None;
  let mut commit_oid = None;
  if resolution == ConflictResolution::GitWins {
    let config = ctx.config.ok_or_else(|| {
      ConflictResolutionError::Validation("server config is required for GitWins file resolution".into())
    })?;
    let policy = ctx
      .policy
      .ok_or_else(|| ConflictResolutionError::Validation("effective Git Sync policy is required".into()))?;
    let prepared = prepare_git_repo_for_resolution(ctx.store, ctx.profile, config, policy).await?;
    commit_oid = prepared.head_oid().await.ok();
    git_repo = Some(prepared);
  }

  let repo_ref = git_repo.as_ref().map(|repo| repo as &dyn GitRepositoryPort);
  resolve_file_conflict_with_prepared_git_repo(ctx, conflict, resolution, repo_ref, commit_oid.as_deref()).await
}

/// Testable core for file conflict resolution accepting an already prepared
/// [`GitRepositoryPort`].
#[instrument(skip(ctx, conflict, git_repo), fields(conflict_id = %conflict.id, resolution = %resolution))]
pub async fn resolve_file_conflict_with_prepared_git_repo(
  ctx: &ConflictResolutionContext<'_>,
  conflict: &GitSyncFileConflict,
  resolution: ConflictResolution,
  git_repo: Option<&dyn GitRepositoryPort>,
  commit_oid: Option<&str>,
) -> Result<(), ConflictResolutionError> {
  if conflict.resolution != ConflictResolution::Open
    || !ctx
      .store
      .conflict_is_open(conflict.id, true)
      .await
      .map_err(|_| ConflictResolutionError::Storage("file conflict state is unavailable".into()))?
  {
    return Err(ConflictResolutionError::AlreadyResolved("file conflict"));
  }

  if resolution == ConflictResolution::Open {
    return Err(ConflictResolutionError::InvalidResolution(
      "Open is not a valid file resolution target".into(),
    ));
  }
  if !allowed_file_conflict_resolutions().contains(&resolution) {
    return Err(ConflictResolutionError::InvalidResolution(format!(
      "{resolution} is not valid for file conflicts"
    )));
  }

  match resolution {
    ConflictResolution::Open | ConflictResolution::ManualMerge => unreachable!("rejected above"),
    ConflictResolution::Dismissed => {
      ctx
        .store
        .commit_resolved_file_conflict(ResolvedFileConflictCommit {
          workspace_id: ctx.profile.workspace_id,
          profile_id: ctx.profile.id,
          conflict_id: conflict.id,
          resolution,
          resolved_by: ctx.resolved_by,
          binding: None,
          baseline: None,
          register_blob_metadata: false,
        })
        .await
        .map_err(map_commit_error)?;
      info!(repo_path = %conflict.repo_path, "git-sync file conflict dismissed without side effects");
      Ok(())
    }
    ConflictResolution::MyoxusWins => {
      let mut binding = require_file_binding(ctx.store, conflict).await?;
      let myoxus_hash = conflict
        .myoxus_hash
        .as_deref()
        .filter(|hash| !hash.is_empty())
        .ok_or_else(|| {
          ConflictResolutionError::Validation("myoxus hash is required for MyoxusWins file resolution".into())
        })?;
      let git_hash = conflict
        .git_hash
        .as_deref()
        .filter(|hash| !hash.is_empty())
        .ok_or_else(|| {
          ConflictResolutionError::Validation("git hash is required for MyoxusWins file resolution".into())
        })?;

      binding.content_hash = myoxus_hash.to_string();
      binding.tombstoned = false;
      let baseline = GitSyncFileBaseline {
        id: Uuid::new_v4(),
        profile_id: ctx.profile.id,
        blob_key: binding.blob_key.clone(),
        content_hash: git_hash.to_string(),
        commit_oid: commit_oid.map(ToOwned::to_owned),
        synced_at: chrono::Utc::now(),
      };
      ctx
        .store
        .commit_resolved_file_conflict(ResolvedFileConflictCommit {
          workspace_id: ctx.profile.workspace_id,
          profile_id: ctx.profile.id,
          conflict_id: conflict.id,
          resolution,
          resolved_by: ctx.resolved_by,
          binding: Some(binding.clone()),
          baseline: Some(baseline),
          register_blob_metadata: false,
        })
        .await
        .map_err(map_commit_error)?;
      info!(repo_path = %conflict.repo_path, blob_key = %binding.blob_key, "git-sync file conflict resolved atomically with Myoxus blob");
      Ok(())
    }
    ConflictResolution::GitWins => {
      let blob_storage = ctx.blob_storage.ok_or_else(|| {
        ConflictResolutionError::Validation("blob storage is required for GitWins file resolution".into())
      })?;
      let git_repo = git_repo.ok_or_else(|| {
        ConflictResolutionError::Validation("prepared git repository is required for GitWins file resolution".into())
      })?;
      let bytes = git_repo
        .read_file_bounded(&conflict.repo_path, super::loader::MAX_FILE_SIZE_BYTES)
        .await
        .map_err(|e| ConflictResolutionError::Git(format!("failed to read Git file for resolution: {e}")))?;
      let content_hash = conflict
        .git_hash
        .clone()
        .filter(|hash| !hash.is_empty())
        .unwrap_or_else(|| sha256_hex(&bytes));
      let existing_binding = load_file_binding_for_conflict(ctx.store, conflict).await?;
      let blob_key = conflict
        .blob_key
        .clone()
        .filter(|value| !value.is_empty())
        .or_else(|| existing_binding.as_ref().map(|binding| binding.blob_key.clone()))
        .unwrap_or_else(|| blob_key_for_repo_path(ctx.profile.id, &conflict.repo_path));
      let mime_type = existing_binding
        .as_ref()
        .map(|binding| binding.mime_type.clone())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| {
          myoxus_application::mime_policy::detect_mime(&bytes, &conflict.repo_path, "application/octet-stream")
            .effective_mime
        });

      let existing_referenced = ctx
        .store
        .blob_key_is_referenced(ctx.profile.workspace_id, &blob_key)
        .await
        .unwrap_or(true);
      let wrote_fresh_object = !existing_referenced
        && existing_binding
          .as_ref()
          .is_none_or(|binding| binding.blob_key != blob_key);

      blob_storage
        .write_blob(BlobWriteRequest {
          key: blob_key.clone(),
          content_type: Some(mime_type.clone()),
          body: Bytes::copy_from_slice(&bytes),
        })
        .await
        .map_err(|e| {
          ConflictResolutionError::Storage(format!("failed to write resolved Git file into blob storage: {e}"))
        })?;

      let is_content_addressed = blob_key == blob_key_for_content(ctx.profile.id, &content_hash);
      let binding = existing_binding
        .map(|mut binding| {
          binding.blob_key = blob_key.clone();
          binding.content_hash = content_hash.clone();
          binding.mime_type = mime_type.clone();
          binding.file_size = bytes.len() as i64;
          binding.tombstoned = false;
          binding
        })
        .unwrap_or_else(|| GitSyncFileBinding {
          id: Uuid::new_v4(),
          profile_id: ctx.profile.id,
          workspace_id: ctx.profile.workspace_id,
          blob_key: blob_key.clone(),
          repo_path: conflict.repo_path.clone(),
          content_hash: content_hash.clone(),
          mime_type: mime_type.clone(),
          file_size: bytes.len() as i64,
          tombstoned: false,
          created_at: chrono::Utc::now(),
          updated_at: chrono::Utc::now(),
        });
      let baseline = GitSyncFileBaseline {
        id: Uuid::new_v4(),
        profile_id: ctx.profile.id,
        blob_key: blob_key.clone(),
        content_hash: content_hash.clone(),
        commit_oid: commit_oid.map(ToOwned::to_owned),
        synced_at: chrono::Utc::now(),
      };
      if let Err(err) = ctx
        .store
        .commit_resolved_file_conflict(ResolvedFileConflictCommit {
          workspace_id: ctx.profile.workspace_id,
          profile_id: ctx.profile.id,
          conflict_id: conflict.id,
          resolution,
          resolved_by: ctx.resolved_by,
          binding: Some(binding),
          baseline: Some(baseline),
          register_blob_metadata: is_content_addressed,
        })
        .await
      {
        if wrote_fresh_object
          && let Err(cleanup_err) = ctx
            .store
            .cleanup_unreferenced_blob_object(blob_storage, &blob_key)
            .await
        {
          tracing::warn!(
            blob_key = %blob_key,
            error = %cleanup_err,
            "failed to roll back newly uploaded blob after file conflict commit failure"
          );
        }
        return Err(map_commit_error(err));
      }
      info!(repo_path = %conflict.repo_path, blob_key = %blob_key, "git-sync file conflict resolved atomically with Git bytes");
      Ok(())
    }
  }
}

/// Shared mirror preparation helper for both document and file conflict
/// resolutions that must inspect raw Git bytes.
#[instrument(skip_all, fields(profile_id = %profile.id))]
pub(crate) async fn prepare_git_repo_for_resolution(
  store: &SqlxGitSyncStore,
  profile: &GitSyncProfile,
  config: &AppConfig,
  effective_policy: &EffectiveGitSyncPolicy,
) -> Result<Git2Adapter, ConflictResolutionError> {
  let credential_id = profile
    .credential_id
    .ok_or_else(|| ConflictResolutionError::Validation("git sync profile has no credential configured".into()))?;
  let encrypted = store
    .get_credential_encrypted_data(credential_id)
    .await
    .map_err(|e| ConflictResolutionError::Storage(format!("failed to load git sync credential: {e}")))?;
  let cred_json = credential::decrypt(&config.crypto.private_key, &encrypted)
    .map_err(|e| ConflictResolutionError::Storage(e.to_string()))?;
  let auth = credential::build_auth(profile.id, profile.auth_method, &cred_json)
    .map_err(|e| ConflictResolutionError::Validation(e.to_string()))?;

  let repo_base_dir = std::path::PathBuf::from(&config.git_sync.repo_base_dir);
  let effective_mirror_limit_mb = match profile.max_mirror_storage_mb {
    Some(limit) if limit >= 0 => limit as u64,
    Some(limit) => {
      return Err(ConflictResolutionError::Validation(format!(
        "invalid max_mirror_storage_mb override: {limit}"
      )));
    }
    None => config.git_sync.max_mirror_storage_mb,
  };
  if let Err(msg) = myoxus_infrastructure::disk::preflight_check(
    &repo_base_dir,
    effective_mirror_limit_mb,
    config.git_sync.min_free_disk_mb,
  )
  .await
  {
    return Err(ConflictResolutionError::Storage(msg));
  }

  let ssh_host_key_policy = effective_policy.ssh_host_key_policy;
  let https_certificate_policy = effective_policy.https_certificate_policy;
  let allowed_hosts = effective_policy.allowed_hosts.iter().cloned().collect::<Vec<_>>();
  let git_repo = Git2Adapter::with_config(
    config.git_sync.network_timeout_secs,
    config.git_sync.local_timeout_secs,
    config.git_sync.clone_depth,
  )
  .with_ssh_host_key_policy(store.pool(), ssh_host_key_policy, "conflict_resolution", None)
  .with_https_certificate_policy(https_certificate_policy, allowed_hosts);
  repo::prepare(&git_repo, profile, &auth, &repo_base_dir, None, &|_| Ok(()))
    .await
    .map_err(|e| ConflictResolutionError::Git(e.to_string()))?;
  Ok(git_repo)
}

async fn load_workspace_doc_projection(
  store: &SqlxGitSyncStore,
  workspace_id: Uuid,
  doc_id: Uuid,
) -> Result<Option<myoxus_infrastructure::git_sync::store::GitSyncDocumentProjection>, ConflictResolutionError> {
  let projections = store
    .list_document_projections(workspace_id)
    .await
    .map_err(|e| ConflictResolutionError::Storage(format!("failed to load workspace document inventory: {e}")))?;
  Ok(projections.into_iter().find(|doc| doc.id == doc_id))
}

/// Plan a single-document Organizer placement move to match `target_git_path`
/// for `GitWins` structural conflict resolution, returning the optional
/// Organizer mutation plan and the normalized `baseline_myoxus_path` for the
/// resolved document.
async fn plan_conflict_organizer_move(
  store: &SqlxGitSyncStore,
  profile: &GitSyncProfile,
  doc_id: Uuid,
  binding_id: Uuid,
  external_id: &str,
  title: &str,
  target_git_path: &str,
) -> Result<(Option<PreparedOrganizerPlan>, String), ConflictResolutionError> {
  let doc_service = DocService::new(Arc::new(SqlxDocStore::new(store.pool())));
  let organizer_snapshot = OrganizerService::new(doc_service)
    .snapshot(profile.workspace_id)
    .await
    .map_err(|e| ConflictResolutionError::Storage(format!("failed to load Organizer snapshot: {e}")))?;

  let inbound = [InboundOrganizerDocument {
    doc_id,
    binding_id,
    external_id: external_id.to_string(),
    action: ReconcileAction::MoveInMyoxus,
    repo_path: Some(target_git_path.to_string()),
  }];
  let empty_overviews = HashSet::new();
  let empty_scope = GitSyncWriterScope::new(Vec::new());
  let output = hierarchy::plan_inbound_organizer_mutations(&InboundOrganizerPlanInput {
    workspace_id: profile.workspace_id,
    root_path: &profile.root_path,
    organizer_snapshot: &organizer_snapshot,
    previous_manifest: None,
    documents: &inbound,
    surviving_git_paths: &[target_git_path.to_string()],
    non_empty_overview_folder_ids: &empty_overviews,
    writer_scope: &empty_scope,
    // Conflict resolution must never prune unrelated Organizer folders.
    partial_has_more: true,
  });
  if let Some(failure) = output.ambiguous_documents.first() {
    return Err(ConflictResolutionError::Validation(failure.message.clone()));
  }
  let resolved_placement = output
    .resolved_placements
    .get(&doc_id)
    .map(|placement| (placement.folder_ids.clone(), placement.folder_names.clone()))
    .unwrap_or_default();
  let folder_repo_dirs: HashMap<String, String> = output
    .plan
    .folder_repo_dirs
    .iter()
    .map(|(k, v)| (k.clone(), v.clone()))
    .collect();
  let normalized_myoxus_path = compute_conflict_baseline_myoxus_path(
    store,
    profile,
    doc_id,
    title,
    target_git_path,
    Some(resolved_placement),
    &folder_repo_dirs,
  )
  .await?;
  let plan = (!output.plan.is_empty()).then_some(output.plan);
  Ok((plan, normalized_myoxus_path))
}

/// Compute the full-workspace normalized `baseline_myoxus_path` for a resolved
/// document taking sibling title collisions, active file bindings, and active
/// folder directory spellings into account so the next sync never sees a false
/// `myoxus_moved = true`.
async fn compute_conflict_baseline_myoxus_path(
  store: &SqlxGitSyncStore,
  profile: &GitSyncProfile,
  target_doc_id: Uuid,
  effective_title: &str,
  target_git_path: &str,
  override_placement: Option<(Vec<String>, Vec<String>)>,
  extra_folder_repo_dirs: &HashMap<String, String>,
) -> Result<String, ConflictResolutionError> {
  let projections = store
    .list_document_projections(profile.workspace_id)
    .await
    .map_err(|e| ConflictResolutionError::Storage(format!("failed to load workspace document inventory: {e}")))?;
  let active_bindings = store
    .get_bindings_by_profile(profile.id)
    .await
    .map_err(|e| ConflictResolutionError::Storage(format!("failed to load document bindings: {e}")))?;
  let file_bindings = store
    .get_file_bindings_by_profile(profile.id)
    .await
    .map_err(|e| ConflictResolutionError::Storage(format!("failed to load file bindings: {e}")))?;
  let doc_service = DocService::new(Arc::new(SqlxDocStore::new(store.pool())));
  let organizer_snapshot = OrganizerService::new(doc_service)
    .snapshot(profile.workspace_id)
    .await
    .map_err(|e| ConflictResolutionError::Storage(format!("failed to load Organizer snapshot: {e}")))?;

  let mut doc_ids_by_external = HashMap::with_capacity(projections.len());
  for doc in &projections {
    if let Some(ext) = doc.external_id.as_deref() {
      doc_ids_by_external.insert(ext.to_string(), doc.id);
    }
    doc_ids_by_external.insert(doc.id.to_string(), doc.id);
  }
  let org_proj = projection::project_organizer(&organizer_snapshot, &doc_ids_by_external);

  let binding_by_doc: HashMap<Uuid, &myoxus_domain::git_sync::GitSyncBinding> = active_bindings
    .iter()
    .filter(|b| !b.tombstone)
    .map(|b| (b.doc_id, b))
    .collect();

  let mut folder_repo_dirs = extra_folder_repo_dirs.clone();
  for doc in &projections {
    let Some(binding) = binding_by_doc.get(&doc.id) else {
      continue;
    };
    let Some(placement) = org_proj.documents.get(&doc.id) else {
      continue;
    };
    let dir_segments = hierarchy::relative_parent_dir_segments(&profile.root_path, &binding.repo_path);
    if dir_segments.len() == placement.folder_ids.len()
      && dir_segments.len() == placement.folder_names.len()
      && dir_segments
        .iter()
        .zip(placement.folder_names.iter())
        .all(|(seg, name)| export::title_to_slug(seg) == export::title_to_slug(name))
    {
      let mut prefix = Vec::with_capacity(dir_segments.len());
      for (folder_id, seg) in placement.folder_ids.iter().zip(dir_segments.iter()) {
        prefix.push(seg.clone());
        folder_repo_dirs
          .entry(folder_id.clone())
          .or_insert_with(|| prefix.join("/"));
      }
    }
  }

  let mut occupied = BTreeMap::new();
  for fb in file_bindings.iter().filter(|fb| !fb.tombstoned) {
    occupied.insert(fb.repo_path.clone(), format!("file:{}", fb.id));
  }

  let mut path_inputs = Vec::with_capacity(projections.len());
  let mut saw_target = false;
  for doc in &projections {
    let (folder_ids, folder_names, title, existing_repo_path) = if doc.id == target_doc_id {
      saw_target = true;
      let (f_ids, f_names) = override_placement.clone().unwrap_or_else(|| {
        org_proj
          .documents
          .get(&doc.id)
          .map(|p| (p.folder_ids.clone(), p.folder_names.clone()))
          .unwrap_or_default()
      });
      (
        f_ids,
        f_names,
        effective_title.to_string(),
        Some(target_git_path.to_string()),
      )
    } else {
      let (f_ids, f_names) = org_proj
        .documents
        .get(&doc.id)
        .map(|p| (p.folder_ids.clone(), p.folder_names.clone()))
        .unwrap_or_default();
      (
        f_ids,
        f_names,
        doc.title.clone(),
        binding_by_doc.get(&doc.id).map(|b| b.repo_path.clone()),
      )
    };
    let source_format = binding_by_doc
      .get(&doc.id)
      .map(|b| b.source_format)
      .unwrap_or(GitSyncSourceFormat::Markdown);
    path_inputs.push(PathPlanDocument {
      doc_id: doc.id,
      title,
      folder_ids,
      folder_names,
      existing_repo_path,
      source_format,
    });
  }
  if !saw_target {
    let (f_ids, f_names) = override_placement.unwrap_or_default();
    let source_format = binding_by_doc
      .get(&target_doc_id)
      .map(|b| b.source_format)
      .unwrap_or(GitSyncSourceFormat::Markdown);
    path_inputs.push(PathPlanDocument {
      doc_id: target_doc_id,
      title: effective_title.to_string(),
      folder_ids: f_ids,
      folder_names: f_names,
      existing_repo_path: Some(target_git_path.to_string()),
      source_format,
    });
  }

  let planned =
    export::plan_document_paths_with_folder_dirs(&profile.root_path, &path_inputs, &folder_repo_dirs, &occupied)
      .map_err(|e| ConflictResolutionError::Validation(e.to_string()))?;
  Ok(
    planned
      .into_iter()
      .find(|entry| entry.doc_id == target_doc_id)
      .map(|entry| entry.repo_path.into_inner())
      .unwrap_or_else(|| target_git_path.to_string()),
  )
}

async fn require_file_binding(
  store: &SqlxGitSyncStore,
  conflict: &GitSyncFileConflict,
) -> Result<GitSyncFileBinding, ConflictResolutionError> {
  load_file_binding_for_conflict(store, conflict)
    .await?
    .ok_or_else(|| ConflictResolutionError::NotFound("myoxus file binding is required for this file resolution".into()))
}

async fn load_file_binding_for_conflict(
  store: &SqlxGitSyncStore,
  conflict: &GitSyncFileConflict,
) -> Result<Option<GitSyncFileBinding>, ConflictResolutionError> {
  if let Some(binding_id) = conflict.binding_id {
    return store
      .get_file_binding(binding_id)
      .await
      .map(Some)
      .map_err(|e| ConflictResolutionError::Storage(format!("failed to load file binding: {e}")));
  }
  store
    .get_file_binding_by_profile_path(conflict.profile_id, &conflict.repo_path)
    .await
    .map_err(|e| ConflictResolutionError::Storage(format!("failed to load file binding: {e}")))
}

fn map_commit_error(error: GitSyncStoreError) -> ConflictResolutionError {
  match error {
    GitSyncStoreError::NotFound => ConflictResolutionError::AlreadyResolved("conflict"),
    GitSyncStoreError::Validation(message) => ConflictResolutionError::Validation(message),
    other => ConflictResolutionError::Storage(format!("failed to commit conflict resolution: {other}")),
  }
}

fn sha256_hex(bytes: &[u8]) -> String {
  let mut hasher = Sha256::new();
  hasher.update(bytes);
  hex::encode(hasher.finalize())
}
