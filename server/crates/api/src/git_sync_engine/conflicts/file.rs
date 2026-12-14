// SPDX-License-Identifier: AGPL-3.0-or-later
//! File-object conflict resolution (`GitWins`, `MyoxusWins`, `Dismissed`) with
//! workspace-scoped content-addressed blob promotion and atomic rollback.

use bytes::Bytes;
use tracing::{info, instrument, warn};
use uuid::Uuid;

use myoxus_application::git_sync::backend::GitRepositoryPort;
use myoxus_application::git_sync::file_reconcile::blob_key_for_content;
use myoxus_application::ports::BlobWriteRequest;
use myoxus_domain::git_sync::{
  ConflictResolution, GitSyncFileBaseline, GitSyncFileBinding, GitSyncFileConflict, allowed_file_conflict_resolutions,
};
use myoxus_infrastructure::git_sync::{ResolvedFileConflictCommit, SqlxGitSyncStore};

use super::{
  ConflictResolutionContext, ConflictResolutionError, map_commit_error, prepare_git_repo_for_resolution, sha256_hex,
};

/// Apply a file conflict resolution and commit binding, baseline, and conflict
/// marker atomically in one PostgreSQL transaction.
#[instrument(skip(ctx, conflict), fields(conflict_id = %conflict.id, resolution = %resolution))]
pub async fn resolve_file_conflict(
  ctx: &ConflictResolutionContext<'_>,
  conflict: &GitSyncFileConflict,
  resolution: ConflictResolution,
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
  let mut git_repo = None;
  let mut commit_oid = None;
  if resolution == ConflictResolution::GitWins {
    let config = ctx.config.ok_or_else(|| {
      ConflictResolutionError::Validation("server config is required for GitWins file resolution".into())
    })?;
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
        .read_file_bounded(&conflict.repo_path, crate::git_sync_engine::loader::MAX_FILE_SIZE_BYTES)
        .await
        .map_err(|e| ConflictResolutionError::Git(format!("failed to read Git file for resolution: {e}")))?;
      // Always compute the authoritative hash directly from fetched Git bytes
      // and derive a fresh content-addressed key rather than trusting a
      // potentially stale conflict row or recycling the old Myoxus blob key.
      let content_hash = sha256_hex(&bytes);
      let blob_key = blob_key_for_content(ctx.profile.id, &content_hash);
      let existing_binding = load_file_binding_for_conflict(ctx.store, conflict).await?;
      let mime_type = existing_binding
        .as_ref()
        .map(|binding| binding.mime_type.clone())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| {
          myoxus_application::mime_policy::detect_mime(&bytes, &conflict.repo_path, "application/octet-stream")
            .effective_mime
        });

      let promoted = crate::git_sync_engine::executor::blob_saga::promote_blob_durable(
        crate::git_sync_engine::executor::blob_saga::BlobPromotionRequest {
          blob_storage,
          workspace_id: ctx.profile.workspace_id,
          profile_id: ctx.profile.id,
          repo_path: &conflict.repo_path,
          content_hash: &content_hash,
          bytes: &bytes,
          mime_type: &mime_type,
          blob_key_override: Some(&blob_key),
          promotion_context: None,
        },
      )
      .await
      .map_err(|error| {
        ConflictResolutionError::Storage(format!(
          "failed to stage and promote resolved Git file into blob storage: {error}"
        ))
      })?;

      let binding = existing_binding
        .map(|mut binding| {
          binding.blob_key = promoted.blob_key.clone();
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
          blob_key: promoted.blob_key.clone(),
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
        blob_key: promoted.blob_key.clone(),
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
          register_blob_metadata: true,
        })
        .await
      {
        if let Err(cleanup_err) = crate::git_sync_engine::executor::blob_saga::cleanup_uncommitted_file_objects(
          blob_storage,
          std::slice::from_ref(&promoted),
          Some(ctx.store),
        )
        .await
        {
          warn!(
            conflict_id = %conflict.id,
            blob_key = %promoted.blob_key,
            error = %cleanup_err,
            "failed to roll back newly promoted blob after file conflict commit failure"
          );
        }
        return Err(map_commit_error(err));
      }
      // Guard against the brief GC window where a previously soft-deleted
      // content-addressed object could be purged before `blobs.deleted_at` was
      // cleared by the committed SQL transaction.
      if matches!(
        blob_storage.read_blob_bounded(&promoted.storage_key, 1).await,
        Err(myoxus_application::ports::PortError::NotFound(_))
      ) && let Err(restore_err) = blob_storage
        .write_blob(BlobWriteRequest {
          key: promoted.storage_key.clone(),
          content_type: Some(mime_type),
          body: Bytes::copy_from_slice(&bytes),
        })
        .await
      {
        warn!(
          conflict_id = %conflict.id,
          storage_key = %promoted.storage_key,
          error = %restore_err,
          "failed to restore resolved file blob after post-commit GC race check"
        );
      }
      info!(repo_path = %conflict.repo_path, blob_key = %promoted.blob_key, "git-sync file conflict resolved atomically with Git bytes");
      Ok(())
    }
  }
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
