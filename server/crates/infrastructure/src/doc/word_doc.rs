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

  /// Consistently load `document_word_docs` + selected `document_word_doc_packages`
  /// row (and optional history snapshot when `selection == History(id)`).
  pub(super) async fn load_word_doc_record(
    &self,
    workspace_id: Uuid,
    doc_id: Uuid,
    selection: myoxus_application::word_doc::WordDocPackageSelection,
  ) -> AuthResult<Option<myoxus_application::word_doc::WordDocStoredRecord>> {
    use myoxus_application::word_doc::{WordDocPackageSelection, WordDocStoredRecord};
    use myoxus_domain::entities::DocKind;
    use myoxus_domain::word_doc::{WordDocPackageFlavor, WordDocPackageRef};
    use sqlx::Row;

    let history_id = match selection {
      WordDocPackageSelection::History(id) => Some(id),
      WordDocPackageSelection::Current | WordDocPackageSelection::Original => None,
    };
    let select_original = matches!(selection, WordDocPackageSelection::Original);

    let row = sqlx::query(
      "SELECT
         d.id AS doc_id,
         d.workspace_id,
         d.title,
         d.doc_kind::text AS doc_kind,
         wd.original_package_id,
         wd.head_package_id,
         wd.edited,
         wd.protected_flags,
         wd.updated_at,
         p.package_id,
         p.object_key,
         p.package_sha256,
         p.package_bytes,
         p.source_format,
         p.package_flavor,
         p.created_at AS package_created_at,
         GREATEST(
           COALESCE((SELECT last_sequence FROM doc_snapshots WHERE workspace_id = d.workspace_id AND doc_id = d.id), 0),
           COALESCE((SELECT MAX(sequence) FROM doc_updates WHERE workspace_id = d.workspace_id AND doc_id = d.id), 0)
         ) AS sequence,
         EXISTS(SELECT 1 FROM comments c WHERE c.doc_id = d.id AND c.deleted_at IS NULL) AS has_postgres_comments,
         h.snapshot AS history_snapshot,
         COALESCE(h.word_doc_is_original, false) AS history_is_original
       FROM docs d
       JOIN document_word_docs wd ON wd.doc_id = d.id
       LEFT JOIN doc_histories h
         ON $3::bigint IS NOT NULL
        AND h.id = $3
        AND h.doc_id = d.id
        AND h.workspace_id = d.workspace_id
       JOIN document_word_doc_packages p
         ON p.doc_id = d.id
        AND p.package_id = CASE
          WHEN $3::bigint IS NOT NULL THEN h.word_doc_package_id
          WHEN $4 THEN wd.original_package_id
          ELSE wd.head_package_id
        END
       WHERE d.workspace_id = $1
         AND d.id = $2
         AND d.deleted_at IS NULL
         AND NOT d.blocked
         AND d.doc_kind <> 'system'",
    )
    .bind(workspace_id)
    .bind(doc_id)
    .bind(history_id)
    .bind(select_original)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    let Some(row) = row else {
      return Ok(None);
    };

    let doc_kind_raw: String = row.try_get("doc_kind").map_err(Self::map_db_err)?;
    let doc_kind =
      DocKind::parse(&doc_kind_raw).ok_or_else(|| AuthError::Storage(format!("unknown doc_kind: {doc_kind_raw}")))?;
    let protected_flags_val: serde_json::Value = row.try_get("protected_flags").map_err(Self::map_db_err)?;
    let protected_flags: WordDocProtectedFlags = serde_json::from_value(protected_flags_val)
      .map_err(|_| AuthError::Storage("invalid word document protection flags".into()))?;
    let sha_vec: Vec<u8> = row.try_get("package_sha256").map_err(Self::map_db_err)?;
    let package_sha256: [u8; 32] = sha_vec
      .try_into()
      .map_err(|_| AuthError::Storage("invalid word document package digest".into()))?;
    let package_bytes_i64: i64 = row.try_get("package_bytes").map_err(Self::map_db_err)?;
    let package_bytes = u64::try_from(package_bytes_i64)
      .map_err(|_| AuthError::Storage("negative word document package bytes".into()))?;
    let flavor_raw: String = row.try_get("package_flavor").map_err(Self::map_db_err)?;
    let package_flavor = WordDocPackageFlavor::from_str_or_ext(&flavor_raw)
      .ok_or_else(|| AuthError::Storage(format!("invalid word document package flavor: {flavor_raw}")))?;

    Ok(Some(WordDocStoredRecord {
      doc_id: row.try_get("doc_id").map_err(Self::map_db_err)?,
      workspace_id: row.try_get("workspace_id").map_err(Self::map_db_err)?,
      title: row.try_get("title").map_err(Self::map_db_err)?,
      doc_kind,
      original_package_id: row.try_get("original_package_id").map_err(Self::map_db_err)?,
      head_package_id: row.try_get("head_package_id").map_err(Self::map_db_err)?,
      edited: row.try_get("edited").map_err(Self::map_db_err)?,
      protected_flags,
      selected_package: WordDocPackageRef {
        doc_id,
        package_id: row.try_get("package_id").map_err(Self::map_db_err)?,
        object_key: row.try_get("object_key").map_err(Self::map_db_err)?,
        package_sha256,
        package_bytes,
        source_format: row.try_get("source_format").map_err(Self::map_db_err)?,
        package_flavor,
        created_at: row.try_get("package_created_at").map_err(Self::map_db_err)?,
      },
      sequence: row.try_get("sequence").map_err(Self::map_db_err)?,
      updated_at: row.try_get("updated_at").map_err(Self::map_db_err)?,
      has_postgres_comments: row.try_get("has_postgres_comments").map_err(Self::map_db_err)?,
      history_snapshot: row.try_get("history_snapshot").map_err(Self::map_db_err)?,
      history_is_original: row.try_get("history_is_original").map_err(Self::map_db_err)?,
    }))
  }

  /// Atomically clear `w:documentProtection` on `document_word_docs` under
  /// canonical lock order (`workspace_storage_stats FOR UPDATE` BEFORE
  /// `document_word_docs FOR UPDATE`), inserting the unlocked head package row,
  /// appending the Yjs settings delta, and emitting live broadcast/doc-updated outbox events.
  pub(super) async fn unlock_word_doc_protection_in_tx(
    &self,
    workspace_id: Uuid,
    doc_id: Uuid,
    actor_user_id: Uuid,
    write: myoxus_application::word_doc::WordDocProtectionUnlockWrite,
  ) -> AuthResult<myoxus_application::word_doc::WordDocProtectionUnlockCommit> {
    use myoxus_application::word_doc::WordDocProtectionUnlockCommit;

    WordDocPackageStore::validate_package_key(&write.object_key)
      .map_err(|error| AuthError::InvalidInput(error.to_string()))?;
    if write.package_bytes == 0 || write.package_bytes > WORD_DOC_MAX_PACKAGE_BYTES {
      return Err(AuthError::InvalidInput(
        "word document package size must be between 1 and 104857600 bytes".into(),
      ));
    }

    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;

    // Acquire per-doc advisory lock + canonical `workspace_storage_stats FOR UPDATE`
    // BEFORE locking `document_word_docs` (whose `head_package_id` UPDATE trigger
    // invokes `release_word_doc_package`).
    Self::lock_page_lifecycle_document_set(&mut tx, workspace_id, &[doc_id]).await?;
    Self::lock_storage_in_tx(&mut tx, workspace_id).await?;

    let row: Option<(Uuid, serde_json::Value)> = sqlx::query_as(
      "SELECT wd.head_package_id, wd.protected_flags
       FROM docs d
       JOIN document_word_docs wd ON wd.doc_id = d.id
       WHERE d.workspace_id = $1
         AND d.id = $2
         AND d.deleted_at IS NULL
         AND NOT d.blocked
         AND d.doc_kind <> 'system'
       FOR UPDATE OF d, wd",
    )
    .bind(workspace_id)
    .bind(doc_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;

    let Some((current_head_package_id, flags_json)) = row else {
      return Err(AuthError::NotFound("word document".into()));
    };

    crate::document_metadata::reject_guide_content_write_locked(&mut tx, doc_id)
      .await
      .map_err(AuthError::from)?;

    let flags: WordDocProtectedFlags = serde_json::from_value(flags_json)
      .map_err(|_| AuthError::Storage("invalid word document protection flags".into()))?;
    if flags.signed || flags.write_protected {
      return Err(AuthError::InvalidInput("WORD_DOC_CANNOT_UNLOCK_SIGNED_IN_PLACE".into()));
    }
    if flags.is_empty() {
      return Err(AuthError::InvalidInput("WORD_DOC_NOT_PROTECTED".into()));
    }

    // Optimistic concurrency guard: prevent TOCTOU / Yjs LWW resurrection of
    // `w:documentProtection` if another writer mutated the document concurrently.
    let current_sequence: i64 = sqlx::query_scalar(
      "SELECT GREATEST(
         COALESCE((SELECT MAX(sequence) FROM doc_updates WHERE workspace_id = $1 AND doc_id = $2), 0),
         COALESCE((SELECT last_sequence FROM doc_snapshots WHERE workspace_id = $1 AND doc_id = $2), 0)
       )",
    )
    .bind(workspace_id)
    .bind(doc_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    if current_head_package_id != write.expected_head_package_id || current_sequence != write.expected_sequence {
      return Err(AuthError::InvalidInput("WORD_DOC_CONCURRENT_MODIFICATION".into()));
    }

    let already_referenced: bool = sqlx::query_scalar(
      "SELECT EXISTS(
         SELECT 1
         FROM document_word_doc_packages p
         JOIN docs d ON d.id = p.doc_id
         WHERE d.workspace_id = $1 AND p.object_key = $2
       )",
    )
    .bind(workspace_id)
    .bind(&write.object_key)
    .fetch_one(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    let charge_bytes = if already_referenced { 0 } else { write.package_bytes };
    self.reserve_word_doc_bytes(&mut tx, workspace_id, charge_bytes).await?;

    let now = chrono::Utc::now();
    let package_bytes = i64::try_from(write.package_bytes)
      .map_err(|_| AuthError::InvalidInput("word document package size exceeds i64".into()))?;
    sqlx::query(
      "INSERT INTO document_word_doc_packages (
         doc_id, package_id, object_key, package_sha256, package_bytes, source_format, package_flavor, created_at
       )
       VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(doc_id)
    .bind(write.package_id)
    .bind(&write.object_key)
    .bind(write.package_sha256.as_slice())
    .bind(package_bytes)
    .bind(&write.source_format)
    .bind(write.package_flavor.as_str())
    .bind(now)
    .execute(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;

    sqlx::query(
      "UPDATE document_word_docs
       SET head_package_id = $2,
           edited = true,
           protected_flags = '{}'::jsonb,
           updated_at = $3
       WHERE doc_id = $1",
    )
    .bind(doc_id)
    .bind(write.package_id)
    .bind(now)
    .execute(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;

    let sequence: i64 = if !write.yjs_delta.is_empty() {
      let current = Self::load_full_doc_in_tx(&mut tx, workspace_id, doc_id).await?;
      let merged = yjs::merge_updates(vec![current, write.yjs_delta.clone()])
        .map_err(|_| AuthError::Storage("unlocked word document Yjs state is invalid".into()))?;
      yjs::word_doc_guard::validate_word_doc_bytes(&merged)
        .map_err(|e| AuthError::InvalidInput(format!("unlocked word document Yjs state is invalid: {e}")))?;

      let seq = current_sequence + 1;
      sqlx::query(
        "INSERT INTO doc_updates (doc_id, workspace_id, payload, sequence)
         VALUES ($1, $2, $3, $4)",
      )
      .bind(doc_id)
      .bind(workspace_id)
      .bind(&write.yjs_delta)
      .bind(seq)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;

      sqlx::query(
        "UPDATE docs
         SET sync_state_vector_v1 = NULL,
             updated_by = $2,
             updated_at = $3
         WHERE id = $1",
      )
      .bind(doc_id)
      .bind(actor_user_id)
      .bind(now)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;

      let accepted = PageLifecycleDelta {
        doc_id,
        sequence: seq,
        delta: write.yjs_delta,
      };
      Self::append_workspace_doc_broadcast_outbox(
        &mut tx,
        doc_id,
        workspace_id,
        Some(actor_user_id),
        "unlock_word_doc_protection",
        &[accepted],
      )
      .await?;
      seq
    } else {
      sqlx::query(
        "UPDATE docs
         SET updated_by = $2,
             updated_at = $3
         WHERE id = $1",
      )
      .bind(doc_id)
      .bind(actor_user_id)
      .bind(now)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
      current_sequence
    };

    crate::document_metadata::PgDocumentMetadataRepository::mark_named_version_dirty_in_tx(&mut tx, doc_id)
      .await
      .map_err(Self::map_db_err)?;
    edit_capture_state::mark_dirty(&mut tx, workspace_id, doc_id, sequence)
      .await
      .map_err(Self::map_db_err)?;

    Self::append_doc_updated_outbox(&mut tx, doc_id, workspace_id).await?;
    tx.commit().await.map_err(Self::map_db_err)?;
    if let Some(cache) = &self.quota_cache {
      cache.invalidate_usage(workspace_id).await;
    }

    Ok(WordDocProtectionUnlockCommit {
      doc_id,
      head_package_id: write.package_id,
      sequence,
    })
  }
}
