// SPDX-License-Identifier: AGPL-3.0-or-later
//! Shared durable blob-promotion & rollback compensation saga for Git Sync.
//!
//! Used uniformly by [`super::files`], `codecs::office`, and
//! `codecs::binary_document` so every inbound binary or embedded Office media
//! blob is recorded in `git_sync_blob_promotions` before staging, verified
//! after immutable promotion, and rolled back reference-safely on any DB or
//! push failure.

use bytes::Bytes;
use tracing::{trace, warn};
use uuid::Uuid;

use myoxus_application::git_sync::file_reconcile::blob_key_for_content;
use myoxus_application::ports::{BlobStoragePort, BlobWriteRequest, PortError};
use myoxus_infrastructure::git_sync::SqlxGitSyncStore;

/// A blob successfully promoted from Git or decoded Office media into the
/// Myoxus workspace blob store under durable recovery tracking.
#[derive(Debug, Clone)]
pub struct PulledFile {
  /// Repository path (or logical media label) associated with this promotion.
  pub repo_path: String,
  /// Logical workspace blob key referenced by file bindings / Yjs blocks.
  pub blob_key: String,
  /// Physical workspace-scoped object storage key (`<workspace_id>/<blob_key>`).
  pub storage_key: String,
  /// SHA-256 hex digest of the promoted bytes.
  pub content_hash: String,
  /// Effective MIME type of the promoted bytes.
  pub mime_type: String,
  /// Size in bytes.
  pub size: u64,
  /// True when this run created the immutable final object and may remove it
  /// after a database rollback (subject to live reference recheck).
  pub newly_promoted: bool,
  /// Durable recovery ledger row ID when tracked in `git_sync_blob_promotions`
  /// (either run-scoped or conflict-resolution `run_id IS NULL`).
  pub promotion_id: Option<Uuid>,
  /// Temporary staging object retained until the PostgreSQL outcome is known.
  pub stage_key: Option<String>,
}

/// Typed input for durable content-addressed blob promotion.
pub struct BlobPromotionRequest<'a> {
  pub blob_storage: &'a dyn BlobStoragePort,
  pub workspace_id: Uuid,
  pub profile_id: Uuid,
  pub repo_path: &'a str,
  pub content_hash: &'a str,
  pub bytes: &'a [u8],
  pub mime_type: &'a str,
  /// Optional custom logical blob key (e.g. Office embedded media key).
  /// Defaults to `blob_key_for_content(profile_id, content_hash)`.
  pub blob_key_override: Option<&'a str>,
  /// Durable promotion ledger context: `(store, Some(run_id))` for sync runs,
  /// `(store, None)` for conflict-resolution blob promotions (`run_id IS NULL`).
  pub promotion_context: Option<(&'a SqlxGitSyncStore, Option<Uuid>)>,
}

/// Stage bytes, promote to the immutable workspace-scoped blob key, verify the
/// promoted bytes, and return rollback ownership to the caller.
pub async fn promote_blob_durable(req: BlobPromotionRequest<'_>) -> Result<PulledFile, String> {
  let BlobPromotionRequest {
    blob_storage,
    workspace_id,
    profile_id,
    repo_path,
    content_hash,
    bytes,
    mime_type,
    blob_key_override,
    promotion_context,
  } = req;

  let blob_key = blob_key_override
    .map(ToOwned::to_owned)
    .unwrap_or_else(|| blob_key_for_content(profile_id, content_hash));
  let storage_key = myoxus_application::ports::blob::BlobKey::parse(&blob_key)?.storage_key(workspace_id);
  let stage_key = format!("git-sync-staging/{profile_id}/{}", Uuid::new_v4());
  let promotion_id = promotion_context.map(|_| Uuid::new_v4());
  let size = bytes.len() as u64;

  if let (Some((store, run_id)), Some(promotion_id)) = (promotion_context, promotion_id) {
    store
      .create_blob_promotion(promotion_id, run_id, profile_id, workspace_id, &stage_key, &storage_key)
      .await
      .map_err(|error| format!("record blob promotion for {repo_path}: {error}"))?;
  }

  trace!(
    repo_path = repo_path,
    blob_key = %blob_key,
    content_hash = content_hash,
    mime_type = mime_type,
    size = size,
    "staging git file bytes before immutable promotion"
  );

  if let Err(error) = blob_storage
    .write_blob(BlobWriteRequest {
      key: stage_key.clone(),
      content_type: Some(mime_type.to_string()),
      body: Bytes::copy_from_slice(bytes),
    })
    .await
  {
    rollback_blob_promotion(
      blob_storage,
      promotion_context.map(|value| value.0),
      promotion_id,
      &stage_key,
      &storage_key,
      false,
    )
    .await?;
    return Err(format!("stage blob for {repo_path} (key={stage_key}): {error}"));
  }

  let newly_promoted = match blob_storage.read_blob(&storage_key).await {
    Ok(existing) if existing.data.as_ref() == bytes => false,
    Ok(_) => {
      rollback_blob_promotion(
        blob_storage,
        promotion_context.map(|value| value.0),
        promotion_id,
        &stage_key,
        &storage_key,
        false,
      )
      .await?;
      return Err(format!("immutable blob collision for {repo_path} (key={blob_key})"));
    }
    Err(PortError::NotFound(_)) => {
      if let Err(error) = blob_storage
        .write_blob(BlobWriteRequest {
          key: storage_key.clone(),
          content_type: Some(mime_type.to_string()),
          body: Bytes::copy_from_slice(bytes),
        })
        .await
      {
        rollback_blob_promotion(
          blob_storage,
          promotion_context.map(|value| value.0),
          promotion_id,
          &stage_key,
          &storage_key,
          true,
        )
        .await?;
        return Err(format!("promote blob for {repo_path} (key={blob_key}): {error}"));
      }
      true
    }
    Err(error) => {
      rollback_blob_promotion(
        blob_storage,
        promotion_context.map(|value| value.0),
        promotion_id,
        &stage_key,
        &storage_key,
        false,
      )
      .await?;
      return Err(format!(
        "inspect immutable blob for {repo_path} (key={blob_key}): {error}"
      ));
    }
  };

  let promoted = match blob_storage.read_blob(&storage_key).await {
    Ok(promoted) => promoted,
    Err(error) => {
      rollback_blob_promotion(
        blob_storage,
        promotion_context.map(|value| value.0),
        promotion_id,
        &stage_key,
        &storage_key,
        newly_promoted,
      )
      .await?;
      return Err(format!(
        "verify promoted blob for {repo_path} (key={blob_key}): {error}"
      ));
    }
  };

  if promoted.data.as_ref() != bytes {
    rollback_blob_promotion(
      blob_storage,
      promotion_context.map(|value| value.0),
      promotion_id,
      &stage_key,
      &storage_key,
      newly_promoted,
    )
    .await?;
    return Err(format!("promoted blob verification mismatch for {repo_path}"));
  }

  if let (Some((store, _)), Some(promotion_id)) = (promotion_context, promotion_id) {
    if let Err(error) = store.mark_blob_promotion_prepared(promotion_id, newly_promoted).await {
      rollback_blob_promotion(
        blob_storage,
        Some(store),
        Some(promotion_id),
        &stage_key,
        &storage_key,
        newly_promoted,
      )
      .await?;
      return Err(format!("mark blob promotion prepared for {repo_path}: {error}"));
    }
  } else if let Err(error) = blob_storage.delete_blob(&stage_key).await {
    if newly_promoted {
      blob_storage
        .delete_blob(&storage_key)
        .await
        .map_err(|cleanup| format!("remove promoted blob after stage cleanup failure: {cleanup}"))?;
    }
    return Err(format!("remove staged blob for {repo_path} (key={stage_key}): {error}"));
  }

  Ok(PulledFile {
    repo_path: repo_path.to_string(),
    blob_key,
    storage_key,
    content_hash: content_hash.to_string(),
    mime_type: mime_type.to_string(),
    size,
    newly_promoted,
    promotion_id,
    stage_key: promotion_id.map(|_| stage_key),
  })
}

/// Complete the durable blob-promotion saga after PostgreSQL finalization has a
/// proven outcome.
///
/// For committed outcomes (`committed == true`), removes temporary stage
/// objects first and then deletes ledger rows guarded by `db_committed = true`.
/// For rolled-back outcomes (`committed == false`), removes temporary stage
/// objects first and then atomically reclaims every tracked promotion row via
/// [`SqlxGitSyncStore::reclaim_uncommitted_blob_promotion`] (even when
/// in-memory `file.newly_promoted == false`, because sibling rollback/recovery
/// may have transferred ownership in PostgreSQL). Any failure leaves the
/// ledger row intact for periodic crash recovery.
pub async fn cleanup_file_promotions(
  store: &SqlxGitSyncStore,
  blob_storage: &dyn BlobStoragePort,
  pulled: &[PulledFile],
  committed: bool,
) -> Result<(), String> {
  if committed {
    cleanup_committed_file_stages(blob_storage, pulled).await?;
    let promotion_ids = pulled.iter().filter_map(|file| file.promotion_id).collect::<Vec<_>>();
    let deleted = store
      .delete_committed_blob_promotion_records(&promotion_ids)
      .await
      .map_err(|error| format!("delete committed blob promotion ledger: {error}"))?;
    if deleted != promotion_ids.len() as u64 {
      return Err(format!(
        "deleted {deleted} of {} committed blob promotion ledger rows",
        promotion_ids.len()
      ));
    }
    return Ok(());
  }

  let mut failures = Vec::new();
  for file in pulled {
    let mut stage_cleaned = true;
    if let Some(stage_key) = &file.stage_key {
      match blob_storage.delete_blob(stage_key).await {
        Ok(()) | Err(PortError::NotFound(_)) => {}
        Err(error) => {
          warn!(%stage_key, %error, "failed to clean uncommitted Git-Sync stage");
          failures.push(format!("{stage_key}: {error}"));
          stage_cleaned = false;
        }
      }
    }
    if !stage_cleaned {
      continue;
    }
    if let Some(promotion_id) = file.promotion_id {
      match store
        .reclaim_uncommitted_blob_promotion(blob_storage, promotion_id, &file.storage_key)
        .await
      {
        Ok(
          myoxus_infrastructure::git_sync::ReclaimBlobPromotionOutcome::Reclaimed
          | myoxus_infrastructure::git_sync::ReclaimBlobPromotionOutcome::AlreadyCommitted,
        ) => {}
        Ok(myoxus_infrastructure::git_sync::ReclaimBlobPromotionOutcome::Missing) => {
          if file.newly_promoted
            && let Err(error) = store
              .cleanup_unreferenced_blob_object(blob_storage, &file.storage_key, None)
              .await
          {
            warn!(
              blob_key = %file.blob_key,
              %promotion_id,
              %error,
              "failed to clean unreferenced Git-Sync blob after missing promotion ledger row"
            );
            failures.push(format!("{}: {error}", file.blob_key));
          }
        }
        Err(error) => {
          warn!(
            blob_key = %file.blob_key,
            %promotion_id,
            %error,
            "failed to reclaim uncommitted Git-Sync blob promotion"
          );
          failures.push(format!("{}: {error}", file.blob_key));
        }
      }
    } else if file.newly_promoted
      && let Err(error) = store
        .cleanup_unreferenced_blob_object(blob_storage, &file.storage_key, None)
        .await
    {
      warn!(blob_key = %file.blob_key, %error, "failed to clean uncommitted immutable Git-Sync blob");
      failures.push(format!("{}: {error}", file.blob_key));
    }
  }
  if failures.is_empty() {
    Ok(())
  } else {
    Err(format!(
      "failed to clean {} uncommitted blob promotion(s)",
      failures.len()
    ))
  }
}

async fn rollback_blob_promotion(
  blob_storage: &dyn BlobStoragePort,
  store: Option<&SqlxGitSyncStore>,
  promotion_id: Option<Uuid>,
  stage_key: &str,
  storage_key: &str,
  may_have_written_final: bool,
) -> Result<(), String> {
  let mut failures = Vec::new();
  match blob_storage.delete_blob(stage_key).await {
    Ok(()) | Err(PortError::NotFound(_)) => {}
    Err(error) => {
      failures.push(format!("{stage_key}: {error}"));
    }
  }
  match (store, promotion_id) {
    (Some(store), Some(promotion_id)) => {
      if failures.is_empty() {
        if !may_have_written_final {
          // Preserve pre-existing unreferenced storage objects when this
          // attempt never wrote `storage_key`, while retaining any `true`
          // ownership already transferred by a sibling rollback/recovery.
          // Treat `NotFound` as already removed so we never mask the original
          // staging/read failure.
          match store.mark_blob_promotion_prepared(promotion_id, false).await {
            Ok(()) | Err(myoxus_infrastructure::git_sync::GitSyncStoreError::NotFound) => {}
            Err(error) => failures.push(format!("promotion ledger {promotion_id}: {error}")),
          }
        }
        if failures.is_empty() {
          match store
            .reclaim_uncommitted_blob_promotion(blob_storage, promotion_id, storage_key)
            .await
          {
            Ok(
              myoxus_infrastructure::git_sync::ReclaimBlobPromotionOutcome::Reclaimed
              | myoxus_infrastructure::git_sync::ReclaimBlobPromotionOutcome::AlreadyCommitted,
            ) => {}
            Ok(myoxus_infrastructure::git_sync::ReclaimBlobPromotionOutcome::Missing) => {
              if may_have_written_final
                && let Err(error) = store
                  .cleanup_unreferenced_blob_object(blob_storage, storage_key, None)
                  .await
              {
                failures.push(format!("{storage_key}: {error}"));
              }
            }
            Err(error) => failures.push(format!("{storage_key}: {error}")),
          }
        }
      }
    }
    (Some(store), None) => {
      if may_have_written_final
        && let Err(error) = store
          .cleanup_unreferenced_blob_object(blob_storage, storage_key, None)
          .await
      {
        failures.push(format!("{storage_key}: {error}"));
      }
    }
    (None, _) => {
      if may_have_written_final {
        match blob_storage.delete_blob(storage_key).await {
          Ok(()) | Err(PortError::NotFound(_)) => {}
          Err(error) => failures.push(format!("{storage_key}: {error}")),
        }
      }
    }
  }
  if failures.is_empty() {
    Ok(())
  } else {
    Err(format!("blob promotion cleanup failed: {}", failures.join("; ")))
  }
}

async fn cleanup_committed_file_stages(
  blob_storage: &dyn BlobStoragePort,
  pulled: &[PulledFile],
) -> Result<(), String> {
  let mut failures = Vec::new();
  for file in pulled {
    if let Some(stage_key) = &file.stage_key {
      match blob_storage.delete_blob(stage_key).await {
        Ok(()) | Err(PortError::NotFound(_)) => {}
        Err(error) => failures.push(format!("{stage_key}: {error}")),
      }
    }
  }
  if failures.is_empty() {
    Ok(())
  } else {
    Err(format!("failed to clean {} committed blob stage(s)", failures.len()))
  }
}
