// SPDX-License-Identifier: AGPL-3.0-or-later
//! Stage 4 (Remote Commit & Atomic Finalization): commit/push with remote-ref
//! verification, single-transaction `commit_post_push`, lost-ack recovery and
//! reconciliation-required markers, committed blob stage cleanup, and status
//! cache invalidation.

use std::sync::Arc;

use tracing::{error, warn};

use myoxus_application::git_sync::reconcile::ReconcileAction;
use myoxus_application::git_sync::remote_commit::{self, RemoteCommitError};
use myoxus_domain::git_sync::{PartialSessionStatus, RunStatus};
use myoxus_infrastructure::git_sync::{GitSyncNativeOwnership, GitSyncStoreError};

use super::super::{error::SyncError, executor, repo};
use super::execution::ExecutedSyncWork;
use super::{
  RunnerServices, invalidate_git_status_cache, persist_attempt_error, persist_post_push_failure, repository_guard_error,
};

/// Stage 4: commit and push with authenticated remote-ref verification, execute
/// single-transaction `commit_post_push` (handling lost acknowledgements and
/// reconciliation-required flags), clean committed blob staging objects, and
/// invalidate the profile status cache.
pub(super) async fn commit_and_finalize(
  services: &RunnerServices<'_>,
  work: ExecutedSyncWork,
  repository_guard: &Arc<GitSyncNativeOwnership>,
) -> Result<serde_json::Value, SyncError> {
  let ExecutedSyncWork {
    mut ctx,
    doc_actions,
    partial_batch,
    docs_created,
    docs_updated,
    docs_deleted,
    doc_conflicts_found,
    git_ok,
    git_fail,
    git_changed,
    files_pushed,
    files_pulled,
    new_binding_count,
    tombstoned,
    version_links_created,
    file_counters,
    file_git_exec_result,
    file_myoxus_exec_result,
    all_promoted_blobs,
    projection_metrics,
    used_fresh_document_graph,
    finalization_draft,
  } = work;

  let store = &services.store;
  let git_repo = services.git_repo;
  let blob_storage = services.blob_storage;
  let config = services.config;
  let profile_id = ctx.profile.id;
  let run_id = ctx.run.id;

  let docs_pushed = doc_actions
    .iter()
    .filter(|a| {
      matches!(
        a.action,
        ReconcileAction::PushToGit | ReconcileAction::CreateInGit | ReconcileAction::DeleteInGit
      )
    })
    .count() as u32;
  let docs_pulled = doc_actions
    .iter()
    .filter(|a| {
      matches!(
        a.action,
        ReconcileAction::PullToMyoxus
          | ReconcileAction::CreateInMyoxus
          | ReconcileAction::MoveInMyoxus
          | ReconcileAction::PullAndMoveInMyoxus
      )
    })
    .count() as u32;
  let trailers = remote_commit::CommitTrailers {
    workspace_id: ctx.profile.workspace_id,
    run_id,
    profile_id,
    direction: ctx.run.direction.to_string(),
    docs_pushed,
    docs_pulled,
    files_pushed,
    files_pulled,
  };

  // Setup stashes are local preparation state. Dispose of them before push so
  // normal post-push completion performs no filesystem operation.
  repo::drop_stashes(git_repo).await;
  repository_guard
    .ensure_owned()
    .await
    .map_err(|error| repository_guard_error(error, profile_id))?;

  let push_receipt = if git_changed {
    match remote_commit::commit_and_push(
      git_repo,
      &ctx.profile,
      &ctx.auth,
      &config.commit_author_name,
      &config.commit_author_email,
      config.push_max_retries,
      &trailers,
    )
    .await
    {
      Ok(oid) => oid,
      Err(remote_error) => {
        let e = match remote_error {
          RemoteCommitError::Git { context, source } => SyncError::from_git_error(source, context, "commit_and_push"),
          RemoteCommitError::Retryable(message) => SyncError::Retryable {
            message,
            profile_id,
            phase: "commit_and_push",
          },
          RemoteCommitError::OutcomeUnknown { message, intended_oid } => SyncError::RemoteOutcomeUnknown {
            message,
            profile_id,
            intended_oid,
            phase: "commit_and_push",
          },
        };
        if matches!(e, SyncError::RemoteOutcomeUnknown { .. }) {
          error!(
            run_id = %run_id,
            profile_id = %profile_id,
            error = %e,
            "remote push outcome is unknown; retaining Running state for authenticated reconciliation"
          );
          return Err(e);
        }
        // Push failed — no DB changes made, working tree is reset by commit_and_push.
        if let Err(cleanup_error) =
          executor::cleanup_file_promotions(store, blob_storage, &all_promoted_blobs, false).await
        {
          warn!(
            run_id = %run_id,
            %cleanup_error,
            "uncommitted Git-Sync blob promotions remain in durable recovery ledger after push failure"
          );
        }
        persist_attempt_error(store, &mut ctx.run, &ctx.queue_job_id, &e, doc_conflicts_found).await?;
        return Err(e);
      }
    }
  } else {
    None
  };

  let commit_oid = push_receipt.as_ref().map(|receipt| receipt.observed_remote_oid.clone());
  repository_guard
    .ensure_owned()
    .await
    .map_err(|error| repository_guard_error(error, profile_id))?;
  let final_remote_oid = commit_oid.clone().unwrap_or_else(|| ctx.source_remote_oid.clone());
  let plan = match finalization_draft.bind_remote_oid(final_remote_oid.clone()) {
    Ok(plan) => plan,
    Err(reason) => {
      let error = SyncError::permanent(reason, profile_id, "bind_remote_oid");
      persist_post_push_failure(
        store,
        &mut ctx.run,
        &ctx.queue_job_id,
        &error,
        doc_conflicts_found,
        commit_oid.as_deref(),
      )
      .await?;
      return Err(error);
    }
  };

  let (conflicts_created, file_conflicts_created);
  match store.commit_post_push(&plan).await {
    Ok(finalized) => {
      conflicts_created = finalized.document_conflicts_created;
      file_conflicts_created = finalized.file_conflicts_created;
      ctx.run = finalized.run;
    }
    Err(GitSyncStoreError::CommitOutcomeUnknown {
      message,
      document_conflicts_created,
      file_conflicts_created: created_files,
      ..
    }) => match store.get_run(run_id).await {
      Ok(persisted)
        if persisted.status == RunStatus::Completed
          && persisted.job_id.as_deref() == Some(ctx.queue_job_id.as_str())
          && persisted.commit_after.as_deref() == Some(final_remote_oid.as_str())
          && persisted.observed_remote_oid.as_deref() == Some(final_remote_oid.as_str()) =>
      {
        warn!(
          run_id = %run_id,
          %message,
          "post-push commit acknowledgement was lost; committed run state proves success"
        );
        ctx.run = persisted;
        conflicts_created = document_conflicts_created;
        file_conflicts_created = created_files;
      }
      Ok(persisted) if persisted.status == RunStatus::Running => {
        let failure_message = format!(
          "post-push commit acknowledgement failed and a fresh read proves the run is still Running: {message}"
        );
        let finalization_error = SyncError::permanent(failure_message, profile_id, "finalize_transaction");
        persist_post_push_failure(
          store,
          &mut ctx.run,
          &ctx.queue_job_id,
          &finalization_error,
          doc_conflicts_found,
          commit_oid.as_deref(),
        )
        .await?;
        return Err(finalization_error);
      }
      Ok(persisted) => {
        return Err(SyncError::permanent(
          format!(
            "post-push commit outcome conflicts with persisted run status {} after: {message}",
            persisted.status
          ),
          profile_id,
          "finalize_transaction_unknown",
        ));
      }
      Err(read_error) => {
        return Err(SyncError::permanent(
          format!(
            "post-push commit outcome remains unknown; retained promoted objects because run truth could not be read after {message}: {read_error}"
          ),
          profile_id,
          "finalize_transaction_unknown",
        ));
      }
    },
    Err(error) => {
      if commit_oid.is_none() {
        // Pure inbound pull: the remote did not move, so immediately clean up
        // uncommitted promoted/staged blobs rather than leaving them orphaned
        // until periodic recovery.
        if let Err(cleanup_error) =
          executor::cleanup_file_promotions(store, blob_storage, &all_promoted_blobs, false).await
        {
          warn!(
            run_id = %run_id,
            %cleanup_error,
            "uncommitted Git-Sync blob promotions remain in durable recovery ledger after non-push rollback"
          );
        }
      }
      // When `commit_oid.is_some()`, the verified remote has moved: retain the
      // durable promotion ledger and prepared objects for reconciliation/recovery
      // instead of erasing evidence.
      let message = format!("post-push database transaction rolled back: {error}");
      let finalization_error = SyncError::permanent(message, profile_id, "finalize_transaction");
      persist_post_push_failure(
        store,
        &mut ctx.run,
        &ctx.queue_job_id,
        &finalization_error,
        doc_conflicts_found,
        commit_oid.as_deref(),
      )
      .await?;
      return Err(finalization_error);
    }
  }

  if let Err(cleanup_error) = executor::cleanup_file_promotions(store, blob_storage, &all_promoted_blobs, true).await {
    warn!(
      run_id = %run_id,
      %cleanup_error,
      "committed Git-Sync blob stages remain in the durable recovery ledger"
    );
  }
  let mx_ok = doc_actions
    .iter()
    .filter(|action| {
      matches!(
        action.action,
        ReconcileAction::CreateInMyoxus
          | ReconcileAction::PullToMyoxus
          | ReconcileAction::MoveInMyoxus
          | ReconcileAction::PullAndMoveInMyoxus
          | ReconcileAction::DeleteInMyoxus
      )
    })
    .count() as i32;
  let mx_fail = 0;
  let file_execution_errors = 0usize;

  invalidate_git_status_cache(config, ctx.profile.workspace_id).await;
  let partial_session_after = match store.get_latest_partial_session(profile_id).await {
    Ok(session) => session,
    Err(error) => {
      warn!(
        run_id = %run_id,
        profile_id = %profile_id,
        %error,
        "completed run persisted, but latest partial-session status could not be reloaded for the response"
      );
      None
    }
  };
  let partial_status_session = partial_session_after.as_ref().or(partial_batch.session.as_ref());
  let partial_has_more = partial_status_session
    .map(|session| session.status == PartialSessionStatus::Open)
    .unwrap_or(false);

  let partial_session_json = partial_status_session.map(|session| {
    serde_json::json!({
      "id": session.id.to_string(),
      "status": session.status.to_string(),
      "totalItems": session.total_items,
      "processedItems": session.processed_items,
      "failedItems": session.failed_items,
    })
  });

  Ok(serde_json::json!({
    "runId": run_id.to_string(),
    "status": ctx.run.status.to_string(),
    "docsCreated": docs_created,
    "docsUpdated": docs_updated,
    "docsDeleted": docs_deleted,
    "foldersSynced": ctx.run.folders_synced,
    "conflictsFound": doc_conflicts_found,
    "commitOid": commit_oid,
    "gitActionsOk": git_ok,
    "gitActionsFailed": git_fail,
    "myoxusActionsOk": mx_ok,
    "myoxusActionsFailed": mx_fail,
    "newBindings": new_binding_count,
    "tombstonedBindings": tombstoned,
    "conflictsCreated": conflicts_created,
    "fileConflictsCreated": file_conflicts_created,
    "filesPulled": file_counters.pulled,
    "filesPushed": file_counters.pushed,
    "filesDeleted": file_counters.deleted,
    "filesConflicted": file_counters.conflicted,
    "filesDenied": file_counters.denied,
    "fileErrors": file_counters.errors,
    "fileExecPulled": file_myoxus_exec_result.pulled.len(),
    "fileExecPushed": file_git_exec_result.pushed.len(),
    "fileExecDeletedGit": file_git_exec_result.deleted_git.len(),
    "fileExecDeletedMyoxus": file_myoxus_exec_result.deleted_myoxus.len(),
    "fileExecErrors": file_execution_errors,
    "versionLinksCreated": version_links_created,
    "projectedDocumentPayloads": projection_metrics.payload_reads,
    "documentProjectionConcurrency": projection_metrics.worker_concurrency,
    "documentReferenceInventories": projection_metrics.reference_inventory_builds,
    "documentGraphDependenciesUsed": used_fresh_document_graph,
    "partial": partial_batch.is_active(),
    "partialHasMore": partial_has_more,
    "partialSelectedItems": partial_batch.selected_items.len(),
    "partialSession": partial_session_json,
  }))
}
