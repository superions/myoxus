// SPDX-License-Identifier: AGPL-3.0-or-later
//! Non-Markdown file pipeline execution (`FileReconcileAction`).
//!
//! Inbound blob pulls delegate to the shared durable saga in [`super::blob_saga`].

use sha2::{Digest, Sha256};
use tracing::{info, instrument, trace, warn};
use uuid::Uuid;

use myoxus_application::git_sync::backend::GitRepositoryPort;
use myoxus_application::git_sync::file_reconcile::FileReconcileAction;
use myoxus_application::ports::{BlobStoragePort, PortError};
use myoxus_domain::git_sync::ConflictType;
use myoxus_infrastructure::git_sync::SqlxGitSyncStore;

use super::blob_saga::{BlobPromotionRequest, PulledFile, promote_blob_durable};

/// A file successfully pushed from the Myoxus blob store to Git.
#[derive(Debug, Clone)]
pub struct PushedFile {
  pub repo_path: String,
  pub blob_key: String,
  pub content_hash: String,
}

/// A file conflict detected during reconciliation.
#[derive(Debug, Clone)]
pub struct FileConflict {
  pub repo_path: String,
  pub conflict_type: ConflictType,
  pub git_hash: String,
  pub myoxus_hash: String,
  pub baseline_hash: String,
}

/// An error that occurred while executing a single file action.
#[derive(Debug, Clone)]
pub struct FileExecutionError {
  pub repo_path: String,
  pub action: String,
  pub message: String,
}

/// Result of executing a batch of file reconcile actions.
#[derive(Debug, Default)]
pub struct FileExecutionResult {
  pub pulled: Vec<PulledFile>,
  pub pushed: Vec<PushedFile>,
  pub deleted_git: Vec<String>,
  pub deleted_myoxus: Vec<String>,
  pub deleted_myoxus_paths: Vec<String>,
  pub conflicts: Vec<FileConflict>,
  pub errors: Vec<FileExecutionError>,
  pub git_changed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileExecutionPhase {
  GitBeforeCommit,
  MyoxusBeforeCommit,
}

/// Execute only file actions that mutate the Git working tree (must run before
/// `commit_and_push`).
#[instrument(skip_all)]
pub async fn execute_file_git_actions(
  actions: &[FileReconcileAction],
  git_repo: &dyn GitRepositoryPort,
  blob_storage: &dyn BlobStoragePort,
  workspace_id: Uuid,
  profile_id: Uuid,
) -> FileExecutionResult {
  execute_file_actions_for_phase(
    actions,
    git_repo,
    blob_storage,
    workspace_id,
    profile_id,
    FileExecutionPhase::GitBeforeCommit,
    None,
  )
  .await
}

/// Prepare Myoxus blob mutations before the remote can move, using the shared
/// durable `git_sync_blob_promotions` saga.
#[instrument(skip_all)]
pub async fn execute_file_myoxus_actions_durable(
  actions: &[FileReconcileAction],
  git_repo: &dyn GitRepositoryPort,
  blob_storage: &dyn BlobStoragePort,
  workspace_id: Uuid,
  profile_id: Uuid,
  store: &SqlxGitSyncStore,
  run_id: Uuid,
) -> FileExecutionResult {
  execute_file_actions_for_phase(
    actions,
    git_repo,
    blob_storage,
    workspace_id,
    profile_id,
    FileExecutionPhase::MyoxusBeforeCommit,
    Some((store, Some(run_id))),
  )
  .await
}

async fn execute_file_actions_for_phase(
  actions: &[FileReconcileAction],
  git_repo: &dyn GitRepositoryPort,
  blob_storage: &dyn BlobStoragePort,
  workspace_id: Uuid,
  profile_id: Uuid,
  phase: FileExecutionPhase,
  promotion_context: Option<(&SqlxGitSyncStore, Option<Uuid>)>,
) -> FileExecutionResult {
  let mut result = FileExecutionResult::default();
  let mut promoted_by_blob_key: std::collections::HashMap<String, PulledFile> = std::collections::HashMap::new();

  for action in actions {
    match action {
      FileReconcileAction::PullToMyoxus {
        repo_path,
        content_hash,
        bytes,
        mime_type,
      } => {
        if phase != FileExecutionPhase::MyoxusBeforeCommit {
          continue;
        }
        let blob_key = myoxus_application::git_sync::file_reconcile::blob_key_for_content(profile_id, content_hash);
        if let Some(existing) = promoted_by_blob_key.get(&blob_key) {
          result.pulled.push(PulledFile {
            repo_path: repo_path.clone(),
            blob_key: existing.blob_key.clone(),
            storage_key: existing.storage_key.clone(),
            content_hash: content_hash.clone(),
            mime_type: mime_type.clone(),
            size: bytes.len() as u64,
            newly_promoted: false,
            promotion_id: None,
            stage_key: None,
          });
          continue;
        }
        match promote_blob_durable(BlobPromotionRequest {
          blob_storage,
          workspace_id,
          profile_id,
          repo_path,
          content_hash,
          bytes,
          mime_type,
          blob_key_override: None,
          promotion_context,
        })
        .await
        {
          Ok(pulled) => {
            info!(
              repo_path = %pulled.repo_path,
              blob_key = %pulled.blob_key,
              size = pulled.size,
              mime = %pulled.mime_type,
              "file pulled from git to blob store"
            );
            promoted_by_blob_key.insert(pulled.blob_key.clone(), pulled.clone());
            result.pulled.push(pulled);
          }
          Err(msg) => {
            warn!(repo_path = %repo_path, error = %msg, "file pull to myoxus failed");
            result.errors.push(FileExecutionError {
              repo_path: repo_path.clone(),
              action: "PullToMyoxus".to_string(),
              message: msg,
            });
          }
        }
      }

      FileReconcileAction::PushToGit {
        repo_path,
        blob_key,
        content_hash,
      } => {
        if phase != FileExecutionPhase::GitBeforeCommit {
          continue;
        }
        match execute_file_push_to_git(git_repo, blob_storage, workspace_id, repo_path, blob_key, content_hash).await {
          Ok(()) => {
            info!(repo_path = %repo_path, blob_key = %blob_key, "file pushed from blob store to git");
            result.pushed.push(PushedFile {
              repo_path: repo_path.clone(),
              blob_key: blob_key.clone(),
              content_hash: content_hash.clone(),
            });
            result.git_changed = true;
          }
          Err(msg) => {
            warn!(repo_path = %repo_path, blob_key = %blob_key, error = %msg, "file push to git failed");
            result.errors.push(FileExecutionError {
              repo_path: repo_path.clone(),
              action: "PushToGit".to_string(),
              message: msg,
            });
          }
        }
      }

      FileReconcileAction::DeleteFromGit { repo_path, .. } => {
        if phase != FileExecutionPhase::GitBeforeCommit {
          continue;
        }
        match git_repo.delete_file(repo_path).await {
          Ok(()) => {
            info!(repo_path = %repo_path, "file deleted from git");
            result.deleted_git.push(repo_path.clone());
            result.git_changed = true;
          }
          Err(e) => {
            warn!(repo_path = %repo_path, error = %e, "file delete from git failed");
            result.errors.push(FileExecutionError {
              repo_path: repo_path.clone(),
              action: "DeleteFromGit".to_string(),
              message: format!("delete_file: {e}"),
            });
          }
        }
      }

      FileReconcileAction::DeleteFromMyoxus { repo_path, blob_key } => {
        if phase != FileExecutionPhase::MyoxusBeforeCommit {
          continue;
        }
        result.deleted_myoxus.push(blob_key.clone());
        result.deleted_myoxus_paths.push(repo_path.clone());
      }

      FileReconcileAction::Conflict {
        repo_path,
        conflict_type,
        git_hash,
        myoxus_hash,
        baseline_hash,
      } => {
        if phase != FileExecutionPhase::MyoxusBeforeCommit {
          continue;
        }
        info!(
          repo_path = %repo_path,
          conflict_type = %conflict_type,
          git_hash = %git_hash,
          myoxus_hash = %myoxus_hash,
          baseline_hash = %baseline_hash,
          "file conflict detected — requires manual resolution"
        );
        result.conflicts.push(FileConflict {
          repo_path: repo_path.clone(),
          conflict_type: *conflict_type,
          git_hash: git_hash.clone(),
          myoxus_hash: myoxus_hash.clone(),
          baseline_hash: baseline_hash.clone(),
        });
      }

      FileReconcileAction::NoChange { repo_path } => {
        trace!(repo_path = %repo_path, "file unchanged — no action");
      }
    }
  }

  info!(
    pulled = result.pulled.len(),
    pushed = result.pushed.len(),
    deleted_git = result.deleted_git.len(),
    deleted_myoxus = result.deleted_myoxus.len(),
    conflicts = result.conflicts.len(),
    errors = result.errors.len(),
    git_changed = result.git_changed,
    phase = ?phase,
    "file action batch completed"
  );

  result
}

async fn execute_file_push_to_git(
  git_repo: &dyn GitRepositoryPort,
  blob_storage: &dyn BlobStoragePort,
  workspace_id: Uuid,
  repo_path: &str,
  blob_key: &str,
  content_hash: &str,
) -> Result<(), String> {
  trace!(
    repo_path = repo_path,
    blob_key = blob_key,
    "reading blob bytes for push to git"
  );

  let key = myoxus_application::ports::blob::BlobKey::parse(blob_key)?.storage_key(workspace_id);
  let read_resp = match blob_storage.read_blob(&key).await {
    Ok(response) => response,
    Err(PortError::NotFound(_)) => blob_storage
      .read_blob(blob_key)
      .await
      .map_err(|error| format!("legacy Git blob read: {error}"))?,
    Err(error) => return Err(format!("workspace Git blob read: {error}")),
  };
  if hex::encode(Sha256::digest(&read_resp.data)) != content_hash {
    return Err("Git blob checksum changed before delivery".into());
  }

  trace!(
    repo_path = repo_path,
    blob_key = blob_key,
    size = read_resp.data.len(),
    "writing blob bytes to git working tree"
  );

  git_repo
    .write_file(repo_path, &read_resp.data)
    .await
    .map_err(|e| format!("write_file({repo_path}): {e}"))?;

  Ok(())
}
