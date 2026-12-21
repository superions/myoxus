// SPDX-License-Identifier: AGPL-3.0-or-later
//! File-object conflict resolution (`GitWins`, `MyoxusWins`, `Dismissed`)
//! across `BothModified`, `ModifyVsDelete`, and `DeleteVsModify` with live MIME
//! policy enforcement on `GitWins`, workspace-scoped content-addressed blob
//! promotion under the durable `git_sync_blob_promotions` ledger
//! (`run_id IS NULL`), atomic per-path baseline updates/deletes, and rollback.

use std::path::Path;

use tracing::{info, instrument, warn};
use uuid::Uuid;

use myoxus_application::git_sync::backend::GitRepositoryPort;
use myoxus_application::git_sync::file_reconcile::blob_key_for_content;
use myoxus_application::mime_policy::{MimePolicyDecision, detect_mime, evaluate_policy};
use myoxus_domain::git_sync::{
  ConflictResolution, ConflictType, GitSyncFileBaseline, GitSyncFileBinding, GitSyncFileConflict,
  allowed_file_conflict_resolutions,
};
use myoxus_infrastructure::git_sync::{Git2Adapter, GitSyncStoreError, ResolvedFileConflictCommit, SqlxGitSyncStore};

use super::{
  ConflictResolutionContext, ConflictResolutionError, map_commit_error, prepare_git_repo_for_resolution,
  prepare_resolution_mirror_with_backend, resolve_conflict_mime_policy, sha256_hex,
};

enum OwnedGitRepo<R> {
  Injected(R),
  Native(Git2Adapter),
}

impl<R: GitRepositoryPort> OwnedGitRepo<R> {
  fn as_port(&self) -> &dyn GitRepositoryPort {
    match self {
      Self::Injected(repo) => repo,
      Self::Native(repo) => repo,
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
  resolve_file_conflict_inner(ctx, conflict, resolution, None::<Git2Adapter>).await
}

/// Execute file conflict resolution using an injected owned
/// [`GitRepositoryPort`].
///
/// Production calls [`resolve_file_conflict`], which constructs the single
/// supported [`Git2Adapter`]. Real `libgit2` integration tests use this seam
/// (analogous to `runner::run_sync_with_git_repo`) to keep `https://` profile
/// URLs while exercising the full policy/rotation/lock/mirror stack and
/// dropping `ConflictOperationOwnership` identically to [`Git2Adapter`].
#[instrument(skip(ctx, conflict, git_repo), fields(conflict_id = %conflict.id, resolution = %resolution))]
pub async fn resolve_file_conflict_with_backend<R: GitRepositoryPort>(
  ctx: &ConflictResolutionContext<'_>,
  conflict: &GitSyncFileConflict,
  resolution: ConflictResolution,
  git_repo: R,
) -> Result<(), ConflictResolutionError> {
  resolve_file_conflict_inner(ctx, conflict, resolution, Some(git_repo)).await
}

async fn resolve_file_conflict_inner<R: GitRepositoryPort>(
  ctx: &ConflictResolutionContext<'_>,
  conflict: &GitSyncFileConflict,
  resolution: ConflictResolution,
  injected_git_repo: Option<R>,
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
  let mut owned_git_repo: Option<OwnedGitRepo<R>> = None;
  let mut commit_oid = None;
  if resolution == ConflictResolution::GitWins && conflict.conflict_type != ConflictType::ModifyVsDelete {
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
    let prepared = match injected_git_repo {
      Some(repo) => {
        prepare_resolution_mirror_with_backend(&repo, ctx.store, ctx.profile, config, policy, locks, lock_redis)
          .await?;
        OwnedGitRepo::Injected(repo)
      }
      None => OwnedGitRepo::Native(
        prepare_git_repo_for_resolution(ctx.store, ctx.profile, config, policy, locks, lock_redis).await?,
      ),
    };
    commit_oid = prepared.as_port().head_oid().await.ok();
    owned_git_repo = Some(prepared);
  }

  let repo_ref = owned_git_repo.as_ref().map(OwnedGitRepo::as_port);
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
          delete_baseline_repo_path: None,
          register_blob_metadata: false,
          promotion_ids: Vec::new(),
        })
        .await
        .map_err(map_commit_error)?;
      info!(repo_path = %conflict.repo_path, "git-sync file conflict dismissed without side effects");
      Ok(())
    }
    ConflictResolution::MyoxusWins => {
      if conflict.conflict_type == ConflictType::ModifyVsDelete {
        let mut binding = require_file_binding(ctx.store, conflict).await?;
        let myoxus_hash = conflict
          .myoxus_hash
          .as_deref()
          .filter(|hash| !hash.is_empty())
          .ok_or_else(|| {
            ConflictResolutionError::Validation("myoxus hash is required for MyoxusWins file resolution".into())
          })?;
        binding.content_hash = myoxus_hash.to_string();
        binding.tombstoned = false;
        ctx
          .store
          .commit_resolved_file_conflict(ResolvedFileConflictCommit {
            workspace_id: ctx.profile.workspace_id,
            profile_id: ctx.profile.id,
            conflict_id: conflict.id,
            resolution,
            resolved_by: ctx.resolved_by,
            binding: Some(binding.clone()),
            baseline: None,
            delete_baseline_repo_path: Some(conflict.repo_path.clone()),
            register_blob_metadata: false,
            promotion_ids: Vec::new(),
          })
          .await
          .map_err(map_commit_error)?;
        info!(
          repo_path = %conflict.repo_path,
          blob_key = %binding.blob_key,
          "git-sync ModifyVsDelete file conflict resolved atomically with Myoxus blob"
        );
        return Ok(());
      }

      if conflict.conflict_type == ConflictType::DeleteVsModify {
        let git_hash = conflict
          .git_hash
          .as_deref()
          .filter(|hash| !hash.is_empty())
          .ok_or_else(|| {
            ConflictResolutionError::Validation("git hash is required for MyoxusWins file resolution".into())
          })?;
        let existing_binding = load_file_binding_for_conflict(ctx.store, conflict).await?;
        let binding = existing_binding.map(|mut binding| {
          binding.tombstoned = true;
          binding
        });
        let baseline_blob_key = binding
          .as_ref()
          .map(|value| value.blob_key.clone())
          .or_else(|| conflict.blob_key.clone().filter(|key| !key.is_empty()))
          .unwrap_or_else(|| blob_key_for_content(ctx.profile.id, git_hash));
        let baseline = GitSyncFileBaseline {
          id: Uuid::new_v4(),
          profile_id: ctx.profile.id,
          blob_key: baseline_blob_key,
          repo_path: conflict.repo_path.clone(),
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
            binding,
            baseline: Some(baseline),
            delete_baseline_repo_path: None,
            register_blob_metadata: false,
            promotion_ids: Vec::new(),
          })
          .await
          .map_err(map_commit_error)?;
        info!(
          repo_path = %conflict.repo_path,
          "git-sync DeleteVsModify file conflict resolved atomically with Myoxus deletion"
        );
        return Ok(());
      }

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
        repo_path: binding.repo_path.clone(),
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
          delete_baseline_repo_path: None,
          register_blob_metadata: false,
          promotion_ids: Vec::new(),
        })
        .await
        .map_err(map_commit_error)?;
      info!(repo_path = %conflict.repo_path, blob_key = %binding.blob_key, "git-sync file conflict resolved atomically with Myoxus blob");
      Ok(())
    }
    ConflictResolution::GitWins => {
      if conflict.conflict_type == ConflictType::ModifyVsDelete {
        let existing_binding = load_file_binding_for_conflict(ctx.store, conflict).await?;
        let binding = existing_binding.map(|mut binding| {
          binding.tombstoned = true;
          binding
        });
        ctx
          .store
          .commit_resolved_file_conflict(ResolvedFileConflictCommit {
            workspace_id: ctx.profile.workspace_id,
            profile_id: ctx.profile.id,
            conflict_id: conflict.id,
            resolution,
            resolved_by: ctx.resolved_by,
            binding,
            baseline: None,
            delete_baseline_repo_path: Some(conflict.repo_path.clone()),
            register_blob_metadata: false,
            promotion_ids: Vec::new(),
          })
          .await
          .map_err(map_commit_error)?;
        info!(
          repo_path = %conflict.repo_path,
          "git-sync ModifyVsDelete file conflict resolved atomically with Git deletion"
        );
        return Ok(());
      }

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

      // Always re-detect MIME from the fetched Git bytes and enforce the live
      // Admin MIME policy BEFORE staging/promoting blobs or writing DB state.
      let mime_policy = resolve_conflict_mime_policy(ctx);
      let file_name = Path::new(&conflict.repo_path)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or(conflict.repo_path.as_str());
      let detected = detect_mime(&bytes, file_name, "");
      match evaluate_policy(&detected, &mime_policy) {
        MimePolicyDecision::Allow => {}
        MimePolicyDecision::Warn { reason } => {
          warn!(
            conflict_id = %conflict.id,
            repo_path = %conflict.repo_path,
            effective_mime = %detected.effective_mime,
            reason = %reason,
            "git-sync file conflict GitWins admitted under warn MIME policy"
          );
        }
        MimePolicyDecision::Deny { reason } => {
          return Err(ConflictResolutionError::Validation(reason));
        }
      }
      let mime_type = detected.effective_mime;

      // Always compute the authoritative hash directly from fetched Git bytes
      // and derive a fresh content-addressed key rather than trusting a
      // potentially stale conflict row or recycling the old Myoxus blob key.
      let content_hash = sha256_hex(&bytes);
      let blob_key = blob_key_for_content(ctx.profile.id, &content_hash);
      let existing_binding = load_file_binding_for_conflict(ctx.store, conflict).await?;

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
          promotion_context: Some((ctx.store, None)),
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
        repo_path: binding.repo_path.clone(),
        content_hash: content_hash.clone(),
        commit_oid: commit_oid.map(ToOwned::to_owned),
        synced_at: chrono::Utc::now(),
      };
      let promotion_ids: Vec<Uuid> = promoted.promotion_id.into_iter().collect();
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
          delete_baseline_repo_path: None,
          register_blob_metadata: true,
          promotion_ids,
        })
        .await
      {
        if let Err(cleanup_err) = crate::git_sync_engine::executor::cleanup_file_promotions(
          ctx.store,
          blob_storage,
          std::slice::from_ref(&promoted),
          false,
        )
        .await
        {
          warn!(
            conflict_id = %conflict.id,
            blob_key = %promoted.blob_key,
            error = %cleanup_err,
            "failed to roll back newly promoted blob after file conflict commit failure; durable recovery ledger retained"
          );
        }
        return Err(map_commit_error(err));
      }
      if let Err(cleanup_err) = crate::git_sync_engine::executor::cleanup_file_promotions(
        ctx.store,
        blob_storage,
        std::slice::from_ref(&promoted),
        true,
      )
      .await
      {
        warn!(
          conflict_id = %conflict.id,
          blob_key = %promoted.blob_key,
          error = %cleanup_err,
          "committed file conflict blob stage remains in durable recovery ledger"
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
    return match store.get_file_binding(binding_id).await {
      Ok(binding) => Ok(Some(binding)),
      Err(GitSyncStoreError::NotFound) => Ok(None),
      Err(e) => Err(ConflictResolutionError::Storage(format!(
        "failed to load file binding: {e}"
      ))),
    };
  }
  store
    .get_file_binding_by_profile_path(conflict.profile_id, &conflict.repo_path)
    .await
    .map_err(|e| ConflictResolutionError::Storage(format!("failed to load file binding: {e}")))
}
