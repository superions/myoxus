// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Transactional persistence, history pinning, and restore helpers for
//! native collaborative Text documents (`WordDocument`).

use myoxus_application::{
  auth::{AuthError, AuthResult},
  doc::PageLifecycleDelta,
  permission::DocResource,
  word_doc::WordDocSeed,
};
use myoxus_domain::{
  permission::DocAction,
  word_doc::{WORD_DOC_MAX_PACKAGE_BYTES, WordDocProtectedFlags},
};
use sha2::{Digest, Sha256};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;
use yrs::Transact;
use yrs::updates::decoder::Decode;

use super::SqlxDocStore;
use crate::document_version::edit_capture_state;
use crate::storage::WordDocPackageStore;

impl SqlxDocStore {
  /// Returns `true` when `doc_id` is bound to `document_word_docs`.
  pub(crate) async fn is_word_doc_in_tx(tx: &mut Transaction<'_, Postgres>, doc_id: Uuid) -> AuthResult<bool> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM document_word_docs WHERE doc_id = $1)")
      .bind(doc_id)
      .fetch_one(&mut **tx)
      .await
      .map_err(Self::map_db_err)
  }

  /// Require a standard Virgultum page leaf (rejecting both `Workbook` and `WordDocument`).
  pub(super) async fn require_standard_page_in_tx(tx: &mut Transaction<'_, Postgres>, doc_id: Uuid) -> AuthResult<()> {
    let (is_workbook, is_word_doc): (bool, bool) = sqlx::query_as(
      "SELECT
         EXISTS(SELECT 1 FROM document_workbooks WHERE doc_id = $1),
         EXISTS(SELECT 1 FROM document_word_docs WHERE doc_id = $1)",
    )
    .bind(doc_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(Self::map_db_err)?;
    if is_workbook {
      return Err(AuthError::InvalidInput("MIX_WORKBOOK_COMMAND_REQUIRED".into()));
    }
    if is_word_doc {
      return Err(AuthError::InvalidInput("MIX_WORD_DOC_COMMAND_REQUIRED".into()));
    }
    Ok(())
  }

  /// Require a Yjs-syncable leaf (`Standard` or `WordDocument`, rejecting `Workbook`).
  pub(super) async fn require_yjs_sync_leaf_in_tx(tx: &mut Transaction<'_, Postgres>, doc_id: Uuid) -> AuthResult<()> {
    if Self::is_workbook_in_tx(tx, doc_id).await? {
      return Err(AuthError::InvalidInput("MIX_WORKBOOK_COMMAND_REQUIRED".into()));
    }
    Ok(())
  }

  /// Require a non-workbook document (allowing `Standard` and `WordDocument`
  /// so background snapshot compaction never stalls).
  pub(super) async fn require_non_workbook_in_tx(tx: &mut Transaction<'_, Postgres>, doc_id: Uuid) -> AuthResult<()> {
    if Self::is_workbook_in_tx(tx, doc_id).await? {
      return Err(AuthError::InvalidInput("MIX_WORKBOOK_COMMAND_REQUIRED".into()));
    }
    Ok(())
  }

  /// Persist initial `document_word_docs` + `document_word_doc_packages` rows
  /// under canonical lock order (`workspace_storage_stats FOR UPDATE` first),
  /// charging `snapshot_size` only when `object_key` is not already referenced
  /// inside `workspace_id`.
  pub(super) async fn insert_word_doc_in_tx(
    &self,
    tx: &mut Transaction<'_, Postgres>,
    workspace_id: Uuid,
    doc_id: Uuid,
    seed: &WordDocSeed,
    created_at: chrono::DateTime<chrono::Utc>,
  ) -> AuthResult<()> {
    WordDocPackageStore::validate_package_key(&seed.object_key)
      .map_err(|error| AuthError::InvalidInput(error.to_string()))?;
    if seed.package_bytes == 0 || seed.package_bytes > WORD_DOC_MAX_PACKAGE_BYTES {
      return Err(AuthError::InvalidInput(
        "word document package size must be between 1 and 104857600 bytes".into(),
      ));
    }
    yjs::word_doc_guard::validate_word_doc_bytes(&seed.seeded_yjs.initial_yjs_update)
      .map_err(|error| AuthError::InvalidInput(format!("invalid word document Yjs seed: {error}")))?;

    Self::lock_storage_in_tx(tx, workspace_id).await?;

    let already_referenced: bool = sqlx::query_scalar(
      "SELECT EXISTS(
         SELECT 1
         FROM document_word_doc_packages p
         JOIN docs d ON d.id = p.doc_id
         WHERE d.workspace_id = $1 AND p.object_key = $2
       )",
    )
    .bind(workspace_id)
    .bind(&seed.object_key)
    .fetch_one(&mut **tx)
    .await
    .map_err(Self::map_db_err)?;

    let charge_bytes = if already_referenced { 0 } else { seed.package_bytes };
    self.reserve_word_doc_bytes(tx, workspace_id, charge_bytes).await?;

    let protected_flags = serde_json::to_value(&seed.protected_flags)
      .map_err(|error| AuthError::Storage(format!("failed to serialize word protection flags: {error}")))?;

    sqlx::query(
      "INSERT INTO document_word_docs (
         doc_id, original_package_id, head_package_id, edited, protected_flags, created_at, updated_at
       )
       VALUES ($1, $2, $2, false, $3, $4, $4)",
    )
    .bind(doc_id)
    .bind(seed.package_id)
    .bind(protected_flags)
    .bind(created_at)
    .execute(&mut **tx)
    .await
    .map_err(Self::map_db_err)?;

    let package_bytes = i64::try_from(seed.package_bytes)
      .map_err(|_| AuthError::InvalidInput("word document package size exceeds i64".into()))?;
    sqlx::query(
      "INSERT INTO document_word_doc_packages (
         doc_id, package_id, object_key, package_sha256, package_bytes, source_format, package_flavor, created_at
       )
       VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(doc_id)
    .bind(seed.package_id)
    .bind(&seed.object_key)
    .bind(seed.package_sha256.as_slice())
    .bind(package_bytes)
    .bind(&seed.source_format)
    .bind(seed.package_flavor.as_str())
    .bind(created_at)
    .execute(&mut **tx)
    .await
    .map_err(Self::map_db_err)?;

    Ok(())
  }

  /// Caller must hold `workspace_storage_stats FOR UPDATE` via [`Self::lock_storage_in_tx`].
  async fn reserve_word_doc_bytes(
    &self,
    tx: &mut Transaction<'_, Postgres>,
    workspace_id: Uuid,
    write_bytes: u64,
  ) -> AuthResult<()> {
    let (override_bytes, used): (Option<i64>, i64) = sqlx::query_as(
      "SELECT w.storage_quota_bytes, s.snapshot_size + s.blob_size
       FROM workspaces w
       JOIN workspace_storage_stats s ON s.workspace_id = w.id
       WHERE w.id = $1 AND w.lifecycle_state = 'active' AND w.deleted_at IS NULL",
    )
    .bind(workspace_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(Self::map_db_err)?
    .ok_or_else(|| AuthError::NotFound("workspace".into()))?;

    if write_bytes == 0 {
      return Ok(());
    }

    let quota_bytes = myoxus_application::quota::effective_quota_bytes(override_bytes, self.default_workspace_quota_mb);
    let current_bytes = used.max(0) as u64;
    if quota_bytes > 0 && current_bytes.saturating_add(write_bytes) > quota_bytes {
      return Err(AuthError::StorageQuotaExceeded {
        workspace_id,
        current_bytes,
        write_bytes,
        quota_bytes,
      });
    }

    let delta = i64::try_from(write_bytes)
      .map_err(|_| AuthError::InvalidInput("word document package size exceeds i64".into()))?;
    sqlx::query(
      "UPDATE workspace_storage_stats
       SET snapshot_size = snapshot_size + $2, updated_at = now()
       WHERE workspace_id = $1",
    )
    .bind(workspace_id)
    .bind(delta)
    .execute(&mut **tx)
    .await
    .map_err(Self::map_db_err)?;

    Ok(())
  }

  /// Return `(head_package_id, word_doc_is_original)` for history capture.
  pub(crate) async fn word_doc_capture_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    doc_id: Uuid,
  ) -> Result<Option<(Uuid, bool)>, sqlx::Error> {
    sqlx::query_as("SELECT head_package_id, NOT edited FROM document_word_docs WHERE doc_id = $1")
      .bind(doc_id)
      .fetch_optional(&mut **tx)
      .await
  }

  /// Deterministic history content digest binding `(package_id, is_original, snapshot)`
  /// identically across `capture_history_in_tx`, `PgDocumentEditCaptureRepository`,
  /// and `name_history`.
  pub(crate) fn word_doc_history_content_hash(package_id: Uuid, is_original: bool, snapshot: &[u8]) -> Vec<u8> {
    let mut hasher = Sha256::new();
    hasher.update(b"myoxus.word-doc.history-content-hash.v1:");
    hasher.update(package_id.as_bytes());
    hasher.update([u8::from(is_original)]);
    hasher.update(Sha256::digest(snapshot));
    hasher.finalize().to_vec()
  }

  /// Pin every workspace-qualified image/SVG blob key referenced in `snapshot`
  /// into `doc_history_blob_pins` so Blob GC, `unused.sql`, soft-delete, and
  /// hard-delete preserve historical WordDocument assets.
  pub(crate) async fn capture_history_blob_pins_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    workspace_id: Uuid,
    doc_id: Uuid,
    history_id: i64,
    snapshot: &[u8],
  ) -> AuthResult<()> {
    if snapshot.is_empty() {
      return Ok(());
    }
    let ydoc = yrs::Doc::new();
    let update = yrs::Update::decode_v1(snapshot)
      .map_err(|_| AuthError::Storage("persisted word document history snapshot is invalid".into()))?;
    {
      let mut ytx = ydoc.transact_mut();
      ytx
        .apply_update(update)
        .map_err(|_| AuthError::Storage("persisted word document history snapshot could not be applied".into()))?;
    }
    let qualified_keys = yjs::document_blob_keys_from_doc(workspace_id, &ydoc).map_err(AuthError::Storage)?;
    for qualified in qualified_keys {
      let Some((ws_raw, rel_key)) = qualified.split_once('/') else {
        continue;
      };
      let Ok(blob_workspace_id) = Uuid::parse_str(ws_raw) else {
        continue;
      };
      let rel_key = rel_key.trim();
      if rel_key.is_empty() {
        continue;
      }
      sqlx::query(
        "INSERT INTO doc_history_blob_pins (doc_id, history_id, blob_workspace_id, blob_key)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (history_id, blob_workspace_id, blob_key) DO NOTHING",
      )
      .bind(doc_id)
      .bind(history_id)
      .bind(blob_workspace_id)
      .bind(rel_key)
      .execute(&mut **tx)
      .await
      .map_err(Self::map_db_err)?;
    }
    Ok(())
  }

  /// Restore a `WordDocument` history snapshot atomically under canonical lock order
  /// (`workspace_storage_stats FOR UPDATE` before `document_word_docs`), restoring
  /// `head_package_id`, `edited = !target.word_doc_is_original`, and Yjs snapshot
  /// via `yjs::restore_document_snapshot`, while rejecting protected documents.
  pub(super) async fn lock_storage_for_history_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    workspace_id: Uuid,
  ) -> Result<(), myoxus_application::doc::history::HistoryCaptureError> {
    sqlx::query(
      "INSERT INTO workspace_storage_stats (workspace_id,snapshot_size,blob_size)
      SELECT id,0,0 FROM workspaces WHERE id=$1 ON CONFLICT(workspace_id) DO NOTHING",
    )
    .bind(workspace_id)
    .execute(&mut **tx)
    .await
    .map_err(super::history_capture_lock_error)?;
    sqlx::query("SELECT workspace_id FROM workspace_storage_stats WHERE workspace_id=$1 FOR UPDATE")
      .bind(workspace_id)
      .execute(&mut **tx)
      .await
      .map_err(super::history_capture_lock_error)?;
    Ok(())
  }

  pub(super) async fn restore_word_doc_in_tx(
    &self,
    tx: &mut Transaction<'_, Postgres>,
    request: &myoxus_application::doc::history::HistoryRestoreRequest,
    target_snapshot: &[u8],
  ) -> Result<(i64, i64), myoxus_application::doc::history::HistoryCaptureError> {
    use myoxus_application::doc::history::{
      DocHistoryOrigin, HistoryCapture, HistoryCaptureError, HistoryCaptureProvenance,
    };

    let (workspace_id, doc_id) = (request.workspace_id, request.doc_id);
    // Canonical lock order: acquire `workspace_storage_stats FOR UPDATE` before
    // locking `document_word_docs` (whose `head_package_id` UPDATE trigger calls
    // `release_word_doc_package`).
    Self::lock_storage_for_history_in_tx(tx, workspace_id).await?;

    let row: Option<(serde_json::Value, Option<Uuid>, bool, Option<Uuid>)> = sqlx::query_as(
      "SELECT wd.protected_flags, h.word_doc_package_id, h.word_doc_is_original, p.package_id
       FROM docs d
       JOIN document_word_docs wd ON wd.doc_id = d.id
       JOIN doc_histories h ON h.doc_id = d.id AND h.workspace_id = d.workspace_id
       LEFT JOIN document_word_doc_packages p ON p.doc_id = d.id AND p.package_id = h.word_doc_package_id
       WHERE d.workspace_id = $1
         AND d.id = $2
         AND h.id = $3
         AND NOT d.blocked
         AND d.deleted_at IS NULL
         AND d.doc_kind <> 'system'
       FOR UPDATE OF d, wd",
    )
    .bind(workspace_id)
    .bind(doc_id)
    .bind(request.history_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(super::history_capture_lock_error)?;

    let Some((protected_flags_json, target_package_id, target_is_original, verified_package_id)) = row else {
      return Err(HistoryCaptureError::StaleEntry);
    };

    // Enforce DocAction::Restore BEFORE checking protected_flags so unauthorized
    // actors cannot probe document protection flags via restore errors.
    if let Some(actor) = request.actor.user_id {
      Self::check_workbook_access_for_history(
        tx,
        &DocResource {
          user_id: actor,
          workspace_id,
          doc_id,
        },
        DocAction::Restore,
      )
      .await?;
    }

    let protected_flags: WordDocProtectedFlags = serde_json::from_value(protected_flags_json)
      .map_err(|_| AuthError::Storage("invalid word document protection flags".into()))?;
    if !protected_flags.is_empty() {
      return Err(AuthError::InvalidInput("WORD_DOC_PROTECTED_READ_ONLY".into()).into());
    }

    let (Some(target_package_id), Some(_)) = (target_package_id, verified_package_id) else {
      return Err(AuthError::Storage("word document history entry has no pinned package".into()).into());
    };

    crate::document_metadata::reject_guide_content_write_locked(tx, doc_id)
      .await
      .map_err(AuthError::from)?;
    Self::check_content_revision_in_tx(tx, workspace_id, doc_id, request.expected_sequence).await?;

    yjs::word_doc_guard::validate_word_doc_bytes(target_snapshot)
      .map_err(|error| AuthError::InvalidInput(format!("invalid word document history snapshot: {error}")))?;

    // Capture recovery snapshot (and pin the pre-restore head_package_id + blobs)
    // BEFORE advancing `head_package_id` or mutating Yjs state.
    let HistoryCapture::Snapshot(recovery_history_id) = self
      .capture_history_in_tx(
        tx,
        workspace_id,
        doc_id,
        HistoryCaptureProvenance {
          origin: DocHistoryOrigin::Recovery,
          actor_id: request.actor.user_id,
        },
        None,
      )
      .await?
    else {
      return Err(AuthError::Storage("word document recovery capture missing".into()).into());
    };

    let current = Self::load_full_doc_in_tx(tx, workspace_id, doc_id).await?;
    let delta = yjs::restore_document_snapshot(&current, target_snapshot)
      .map_err(|error| AuthError::InvalidInput(error.to_string()))?;
    let restored_state = yjs::merge_updates(vec![current.clone(), delta.clone()])
      .map_err(|_| AuthError::Storage("restored word document Yjs state is invalid".into()))?;
    yjs::word_doc_guard::validate_word_doc_bytes(&restored_state)
      .map_err(|error| AuthError::InvalidInput(format!("restored word document Yjs state is invalid: {error}")))?;

    let unchanged_restore = target_snapshot == current.as_slice();

    sqlx::query(
      "UPDATE document_word_docs
       SET head_package_id = $2,
           edited = $3,
           updated_at = now()
       WHERE doc_id = $1",
    )
    .bind(doc_id)
    .bind(target_package_id)
    .bind(!target_is_original)
    .execute(&mut **tx)
    .await
    .map_err(super::history_capture_lock_error)?;

    let sequence: i64 = sqlx::query_scalar(
      "INSERT INTO doc_updates (doc_id, workspace_id, payload, sequence)
       VALUES ($1, $2, $3,
         GREATEST(
           COALESCE((SELECT MAX(sequence) FROM doc_updates WHERE workspace_id = $2 AND doc_id = $1), 0),
           COALESCE((SELECT last_sequence FROM doc_snapshots WHERE workspace_id = $2 AND doc_id = $1), 0)
         ) + 1)
       RETURNING sequence",
    )
    .bind(doc_id)
    .bind(workspace_id)
    .bind(&delta)
    .fetch_one(&mut **tx)
    .await
    .map_err(super::history_capture_lock_error)?;

    sqlx::query(
      "UPDATE docs
       SET sync_state_vector_v1 = NULL,
           updated_by = COALESCE($2, updated_by),
           updated_at = now()
       WHERE id = $1",
    )
    .bind(doc_id)
    .bind(request.actor.user_id)
    .execute(&mut **tx)
    .await
    .map_err(super::history_capture_lock_error)?;

    let eligible = edit_capture_state::mark_dirty(tx, workspace_id, doc_id, sequence)
      .await
      .map_err(super::history_capture_lock_error)?;
    if eligible
      && !unchanged_restore
      && restored_state != current
      && let Some(actor_id) = request.actor.user_id
    {
      crate::notification::document_change::accumulate_in_tx(
        tx,
        workspace_id,
        doc_id,
        actor_id,
        sequence,
        chrono::Utc::now(),
      )
      .await
      .map_err(super::history_capture_lock_error)?;
    }

    let accepted = PageLifecycleDelta {
      doc_id,
      sequence,
      delta,
    };
    Self::append_workspace_doc_broadcast_outbox(
      tx,
      doc_id,
      workspace_id,
      request.actor.user_id,
      "restore_snapshot",
      &[accepted],
    )
    .await
    .map_err(super::history_mutation_error)?;
    Self::append_doc_updated_outbox(tx, doc_id, workspace_id).await?;

    Ok((sequence, recovery_history_id))
  }
}
