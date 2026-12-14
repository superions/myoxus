// SPDX-License-Identifier: AGPL-3.0-or-later
//! Document conflict resolution (`BothModified`, `RenameVsRename`,
//! `RenameVsModify`, `DeleteVsModify`, `ModifyVsDelete`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use tracing::{info, instrument, warn};
use uuid::Uuid;

use myoxus_application::doc::DocService;
use myoxus_application::git_sync::backend::GitRepositoryPort;
use myoxus_application::git_sync::export::{self, GitSyncWriterScope, PathPlanDocument};
use myoxus_application::git_sync::hierarchy::{
  self, InboundOrganizerDocument, InboundOrganizerPlanInput, PreparedOrganizerPlan,
};
use myoxus_application::git_sync::projection;
use myoxus_application::git_sync::reconcile::ReconcileAction;
use myoxus_application::markdown::content_hash;
use myoxus_application::organizer::OrganizerService;
use myoxus_application::ports::BlobWriteRequest;
use myoxus_domain::git_sync::{
  ConflictResolution, ConflictType, GitSyncConflict, GitSyncProfile, GitSyncSourceFormat,
  allowed_resolutions_for_conflict,
};
use myoxus_infrastructure::doc::SqlxDocStore;
use myoxus_infrastructure::git_sync::{
  GitSyncStoreError, ResolvedDocumentBindingPatch, ResolvedDocumentBlobWrite, ResolvedDocumentConflictCommit,
  ResolvedDocumentSnapshotWrite, SqlxGitSyncStore,
};

use super::{ConflictResolutionContext, ConflictResolutionError, map_commit_error, prepare_git_repo_for_resolution};
use crate::git_sync_engine::codecs;

/// Apply a document conflict resolution and commit all side effects atomically
/// in one PostgreSQL transaction.
///
/// The baseline update is intentionally asymmetric:
/// - `GitWins` applies Git content (when content diverged), restores trashed
///   docs (`DeleteVsModify`), or soft-deletes the Myoxus doc and tombstones the
///   binding (`ModifyVsDelete`), updates Organizer placement where needed, and
///   advances baselines so the next run converges cleanly.
/// - `ManualMerge` writes merged Markdown into Myoxus, advances both
///   `content_hash` and `baseline_content_hash` to `git_hash` (so merging even
///   back to the prior baseline still pushes via `PushToGit`), restores
///   Organizer placement on `DeleteVsModify`, or clears the baseline on
///   `ModifyVsDelete` so the next run pushes via `CreateInGit`.
/// - `MyoxusWins` keeps Myoxus content/placement (or deletion on
///   `DeleteVsModify` with a non-NULL baseline so the next run executes
///   `DeleteInGit`, or clears the baseline on `ModifyVsDelete` so the next run
///   executes `CreateInGit`) and advances observed Git path/hash so the next
///   run converges cleanly.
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

  // Determine the authoritative source format from the live binding (when one
  // exists) before acquiring locks or dialing Git, and skip Git preparation
  // when Git deleted the file (`ModifyVsDelete`) or only Organizer paths
  // diverged (`RenameVsRename`).
  let effective_source_format = match conflict.binding_id {
    Some(binding_id) => match ctx.store.get_binding(binding_id).await {
      Ok(binding) => binding.source_format,
      Err(GitSyncStoreError::NotFound) => conflict.source_format,
      Err(error) => {
        return Err(ConflictResolutionError::Storage(format!(
          "failed to load conflict binding: {error}"
        )));
      }
    },
    None => conflict.source_format,
  };
  let needs_git_repo = resolution == ConflictResolution::GitWins
    && !matches!(
      conflict.conflict_type,
      ConflictType::RenameVsRename | ConflictType::ModifyVsDelete
    )
    && (effective_source_format != GitSyncSourceFormat::Markdown || conflict.git_content.is_none());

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
    let locks = ctx.locks.ok_or_else(|| {
      ConflictResolutionError::Validation("Git Sync profile locks are required to prepare mirror".into())
    })?;
    let lock_redis = ctx.lock_redis.ok_or_else(|| {
      ConflictResolutionError::Validation("Git Sync lock Redis adapter is required to prepare mirror".into())
    })?;
    let prepared = prepare_git_repo_for_resolution(ctx.store, ctx.profile, config, policy, locks, lock_redis).await?;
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
          trash_document: false,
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
      if conflict.conflict_type == ConflictType::ModifyVsDelete {
        let external_id =
          resolve_document_external_id_any_state(ctx.store, ctx.profile.workspace_id, conflict.doc_id).await?;
        let organizer_plan = plan_conflict_organizer_delete(
          ctx.store,
          ctx.profile,
          conflict.doc_id,
          binding.as_ref().map(|b| b.id).unwrap_or_else(Uuid::nil),
          &external_id,
        )
        .await?;
        let binding_patch = binding.as_ref().map(|existing| ResolvedDocumentBindingPatch {
          binding_id: existing.id,
          repo_path: existing.repo_path.clone(),
          baseline_repo_path: existing.baseline_repo_path.clone(),
          baseline_myoxus_path: existing.baseline_myoxus_path.clone(),
          content_hash: existing.content_hash.clone(),
          structure_hash: existing.structure_hash.clone(),
          source_blob_key: existing.source_blob_key.clone(),
          baseline_content_hash: None,
          baseline_commit_oid: None,
          clear_baseline: false,
          tombstone_binding: true,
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
            trash_document: true,
            blobs: Vec::new(),
            organizer_plan: organizer_plan.as_ref(),
            binding_patch,
          })
          .await
          .map_err(map_commit_error)?;
        info!(
          doc_id = %conflict.doc_id,
          "git-sync ModifyVsDelete conflict resolved atomically with Git deletion"
        );
        return Ok(());
      }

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
      if is_structural || conflict.conflict_type == ConflictType::DeleteVsModify {
        let external_id = match current_doc.as_ref().and_then(|doc| doc.external_id.clone()) {
          Some(ext) => ext,
          None => resolve_document_external_id_any_state(ctx.store, ctx.profile.workspace_id, conflict.doc_id).await?,
        };
        let (org_plan, planned_myoxus_path) = plan_conflict_organizer_move(
          ctx.store,
          ctx.profile,
          conflict.doc_id,
          binding.as_ref().map(|b| b.id).unwrap_or_else(Uuid::nil),
          &external_id,
          effective_title,
          target_git_path,
          effective_source_format,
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
            effective_source_format,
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
          clear_baseline: false,
          tombstone_binding: false,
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
          match crate::git_sync_engine::executor::blob_saga::promote_blob_durable(
            crate::git_sync_engine::executor::blob_saga::BlobPromotionRequest {
              blob_storage,
              workspace_id: ctx.profile.workspace_id,
              profile_id: ctx.profile.id,
              repo_path: target_git_path,
              content_hash: &blob.checksum,
              bytes: &blob.bytes,
              mime_type: &blob.mime,
              blob_key_override: Some(&blob.blob_key),
              promotion_context: None,
            },
          )
          .await
          {
            Ok(promoted) => promoted_conflict_blobs.push(promoted),
            Err(error) => {
              if let Err(cleanup_err) = crate::git_sync_engine::executor::blob_saga::cleanup_uncommitted_file_objects(
                blob_storage,
                &promoted_conflict_blobs,
                Some(ctx.store),
              )
              .await
              {
                warn!(
                  conflict_id = %conflict.id,
                  error = %cleanup_err,
                  "failed to clean up promoted conflict media blobs after partial staging failure"
                );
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
          trash_document: false,
          blobs: commit_blobs,
          organizer_plan: organizer_plan.as_ref(),
          binding_patch,
        })
        .await
      {
        if let Some(blob_storage) = ctx.blob_storage
          && !promoted_conflict_blobs.is_empty()
          && let Err(cleanup_err) = crate::git_sync_engine::executor::blob_saga::cleanup_uncommitted_file_objects(
            blob_storage,
            &promoted_conflict_blobs,
            Some(ctx.store),
          )
          .await
        {
          warn!(
            conflict_id = %conflict.id,
            error = %cleanup_err,
            "failed to roll back newly promoted conflict media blobs after DB commit failure"
          );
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
            ) && let Err(restore_err) = blob_storage
              .write_blob(BlobWriteRequest {
                key: storage_key.clone(),
                content_type: Some(blob.mime.clone()),
                body: blob.bytes.clone(),
              })
              .await
            {
              warn!(
                conflict_id = %conflict.id,
                storage_key = %storage_key,
                error = %restore_err,
                "failed to restore conflict media blob after post-commit GC race check"
              );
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
        .as_deref()
        .filter(|hash| !hash.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| {
          conflict
            .git_content
            .as_deref()
            .map(|content| content_hash(&export::split_markdown_file(content).1))
        })
        .or_else(|| binding.as_ref().and_then(|b| b.content_hash.clone()));

      let mut organizer_plan: Option<PreparedOrganizerPlan> = None;
      let mut delete_vs_modify_baseline_myoxus_path: Option<String> = None;
      if conflict.conflict_type == ConflictType::DeleteVsModify {
        let external_id =
          resolve_document_external_id_any_state(ctx.store, ctx.profile.workspace_id, conflict.doc_id).await?;
        let (org_plan, planned_myoxus_path) = plan_conflict_organizer_move(
          ctx.store,
          ctx.profile,
          conflict.doc_id,
          binding.as_ref().map(|b| b.id).unwrap_or_else(Uuid::nil),
          &external_id,
          &resolved_payload.title,
          target_git_path,
          effective_source_format,
        )
        .await?;
        organizer_plan = org_plan;
        delete_vs_modify_baseline_myoxus_path = Some(planned_myoxus_path);
      }

      let binding_patch = binding.as_ref().map(|existing| {
        if conflict.conflict_type == ConflictType::ModifyVsDelete {
          // Clear baseline so the next sync reconciles `(myoxus=true, git=false,
          // baseline=None)` -> `CreateInGit` and pushes the merged file cleanly.
          ResolvedDocumentBindingPatch {
            binding_id: existing.id,
            repo_path: existing.repo_path.clone(),
            baseline_repo_path: existing.baseline_repo_path.clone(),
            baseline_myoxus_path: existing.baseline_myoxus_path.clone(),
            content_hash: existing.content_hash.clone(),
            structure_hash: existing.structure_hash.clone(),
            source_blob_key: existing.source_blob_key.clone(),
            baseline_content_hash: None,
            baseline_commit_oid: None,
            clear_baseline: true,
            tombstone_binding: false,
          }
        } else {
          let baseline_myoxus_path = if conflict.conflict_type == ConflictType::DeleteVsModify {
            delete_vs_modify_baseline_myoxus_path.clone()
          } else if is_structural {
            Some(target_git_path.to_string())
          } else {
            existing.baseline_myoxus_path.clone()
          };
          let structure_hash = if conflict.conflict_type == ConflictType::DeleteVsModify {
            Some(projection::structure_hash(target_git_path, &resolved_payload.title))
          } else {
            existing.structure_hash.clone()
          };
          // Advance both `content_hash` (`M_G`) and `baseline_content_hash`
          // (`M_L`) to `git_hash` so even merging back to the exact prior
          // baseline text produces `myoxus_changed = (merged != git_hash)` ->
          // `PushToGit` (or `NoChange` when merged matches Git).
          ResolvedDocumentBindingPatch {
            binding_id: existing.id,
            repo_path: target_git_path.to_string(),
            baseline_repo_path: Some(target_git_path.to_string()),
            baseline_myoxus_path,
            content_hash: git_hash.clone(),
            structure_hash,
            source_blob_key: existing.source_blob_key.clone(),
            baseline_content_hash: git_hash.clone(),
            baseline_commit_oid: commit_oid
              .map(ToOwned::to_owned)
              .or_else(|| existing.last_commit_oid.clone()),
            clear_baseline: false,
            tombstone_binding: false,
          }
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
          trash_document: false,
          blobs: Vec::new(),
          organizer_plan: organizer_plan.as_ref(),
          binding_patch,
        })
        .await
        .map_err(map_commit_error)?;
      info!(doc_id = %conflict.doc_id, "git-sync conflict resolved atomically with manual merge");
      Ok(())
    }
    ConflictResolution::MyoxusWins => {
      if conflict.conflict_type == ConflictType::ModifyVsDelete {
        if effective_source_format == GitSyncSourceFormat::Markdown
          && conflict.myoxus_content.is_none()
          && conflict.myoxus_hash.is_none()
        {
          return Err(ConflictResolutionError::Validation(
            "myoxus content is required for MyoxusWins resolution".into(),
          ));
        }
        let binding_patch = binding.as_ref().map(|existing| ResolvedDocumentBindingPatch {
          binding_id: existing.id,
          repo_path: existing.repo_path.clone(),
          baseline_repo_path: existing.baseline_repo_path.clone(),
          baseline_myoxus_path: existing.baseline_myoxus_path.clone(),
          content_hash: existing.content_hash.clone(),
          structure_hash: existing.structure_hash.clone(),
          source_blob_key: existing.source_blob_key.clone(),
          baseline_content_hash: None,
          baseline_commit_oid: None,
          clear_baseline: true,
          tombstone_binding: false,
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
            trash_document: false,
            blobs: Vec::new(),
            organizer_plan: None,
            binding_patch,
          })
          .await
          .map_err(map_commit_error)?;
        info!(
          doc_id = %conflict.doc_id,
          "git-sync ModifyVsDelete conflict resolved atomically with Myoxus truth"
        );
        return Ok(());
      }

      if conflict.conflict_type == ConflictType::DeleteVsModify {
        let git_hash = conflict
          .git_hash
          .as_deref()
          .filter(|hash| !hash.is_empty())
          .map(ToOwned::to_owned)
          .or_else(|| {
            conflict
              .git_content
              .as_deref()
              .map(|content| content_hash(&export::split_markdown_file(content).1))
          })
          .ok_or_else(|| {
            ConflictResolutionError::Validation("git hash is required for DeleteVsModify MyoxusWins resolution".into())
          })?;
        let existing_baseline_hash = match binding.as_ref() {
          Some(existing) => ctx
            .store
            .get_baseline(existing.id)
            .await
            .map_err(|e| ConflictResolutionError::Storage(format!("failed to load conflict baseline: {e}")))?
            .map(|baseline| baseline.content_hash)
            .filter(|hash| !hash.is_empty()),
          None => None,
        };
        let binding_patch = binding.as_ref().map(|existing| ResolvedDocumentBindingPatch {
          binding_id: existing.id,
          repo_path: target_git_path.to_string(),
          baseline_repo_path: Some(target_git_path.to_string()),
          baseline_myoxus_path: existing.baseline_myoxus_path.clone(),
          content_hash: Some(git_hash.clone()),
          structure_hash: existing.structure_hash.clone(),
          source_blob_key: existing.source_blob_key.clone(),
          // Always ensure a non-NULL baseline so the next run sees
          // `(myoxus=false, git=true, baseline=Some, git_changed=false)` ->
          // `DeleteInGit` instead of resurrecting the doc via `CreateInMyoxus`.
          baseline_content_hash: existing_baseline_hash.clone().or_else(|| Some(git_hash.clone())),
          baseline_commit_oid: commit_oid
            .map(ToOwned::to_owned)
            .or_else(|| existing.last_commit_oid.clone()),
          clear_baseline: false,
          tombstone_binding: false,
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
            trash_document: false,
            blobs: Vec::new(),
            organizer_plan: None,
            binding_patch,
          })
          .await
          .map_err(map_commit_error)?;
        info!(
          doc_id = %conflict.doc_id,
          "git-sync DeleteVsModify conflict resolved atomically with Myoxus deletion"
        );
        return Ok(());
      }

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
        .as_deref()
        .filter(|hash| !hash.is_empty())
        .map(ToOwned::to_owned)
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
          clear_baseline: false,
          tombstone_binding: false,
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
          trash_document: false,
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

async fn resolve_document_external_id_any_state(
  store: &SqlxGitSyncStore,
  workspace_id: Uuid,
  doc_id: Uuid,
) -> Result<String, ConflictResolutionError> {
  Ok(
    store
      .get_document_external_id_any_state(workspace_id, doc_id)
      .await
      .map_err(|e| ConflictResolutionError::Storage(format!("failed to load document external_id: {e}")))?
      .filter(|value| !value.trim().is_empty())
      .unwrap_or_else(|| doc_id.to_string()),
  )
}

/// Plan a single-document Organizer doc-link removal for `ModifyVsDelete` +
/// `GitWins`, preserving populated folders via `partial_has_more: true` and
/// `previous_manifest: None`.
async fn plan_conflict_organizer_delete(
  store: &SqlxGitSyncStore,
  profile: &GitSyncProfile,
  doc_id: Uuid,
  binding_id: Uuid,
  external_id: &str,
) -> Result<Option<PreparedOrganizerPlan>, ConflictResolutionError> {
  let doc_service = DocService::new(Arc::new(SqlxDocStore::new(store.pool())));
  let organizer_snapshot = OrganizerService::new(doc_service)
    .snapshot(profile.workspace_id)
    .await
    .map_err(|e| ConflictResolutionError::Storage(format!("failed to load Organizer snapshot: {e}")))?;

  let inbound = [InboundOrganizerDocument {
    doc_id,
    binding_id,
    external_id: external_id.to_string(),
    action: ReconcileAction::DeleteInMyoxus,
    repo_path: None,
  }];
  let empty_overviews = HashSet::new();
  let empty_scope = GitSyncWriterScope::new(Vec::new());
  let output = hierarchy::plan_inbound_organizer_mutations(&InboundOrganizerPlanInput {
    workspace_id: profile.workspace_id,
    root_path: &profile.root_path,
    organizer_snapshot: &organizer_snapshot,
    previous_manifest: None,
    documents: &inbound,
    surviving_git_paths: &[],
    non_empty_overview_folder_ids: &empty_overviews,
    writer_scope: &empty_scope,
    // Conflict resolution must never prune unrelated Organizer folders.
    partial_has_more: true,
  });
  Ok((!output.plan.is_empty()).then_some(output.plan))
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
#[allow(clippy::too_many_arguments)]
async fn plan_conflict_organizer_move(
  store: &SqlxGitSyncStore,
  profile: &GitSyncProfile,
  doc_id: Uuid,
  binding_id: Uuid,
  external_id: &str,
  title: &str,
  target_git_path: &str,
  target_source_format: GitSyncSourceFormat,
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
    target_source_format,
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
#[allow(clippy::too_many_arguments)]
async fn compute_conflict_baseline_myoxus_path(
  store: &SqlxGitSyncStore,
  profile: &GitSyncProfile,
  target_doc_id: Uuid,
  effective_title: &str,
  target_git_path: &str,
  target_source_format: GitSyncSourceFormat,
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

  let folder_repo_dirs = hierarchy::derive_folder_repo_dirs_from_bindings(
    &profile.root_path,
    &organizer_snapshot,
    &doc_ids_by_external,
    &active_bindings,
    extra_folder_repo_dirs,
  );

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
    let source_format = if doc.id == target_doc_id {
      target_source_format
    } else {
      binding_by_doc
        .get(&doc.id)
        .map(|b| b.source_format)
        .unwrap_or(GitSyncSourceFormat::Markdown)
    };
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
    path_inputs.push(PathPlanDocument {
      doc_id: target_doc_id,
      title: effective_title.to_string(),
      folder_ids: f_ids,
      folder_names: f_names,
      existing_repo_path: Some(target_git_path.to_string()),
      source_format: target_source_format,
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
