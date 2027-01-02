// SPDX-License-Identifier: AGPL-3.0-or-later
//! [`DocHistoryStore`] implementation for [`SqlxDocStore`].

use async_trait::async_trait;
use futures_util::TryStreamExt;
use sha2::{Digest, Sha256};
use sqlx::Row;
use tracing::instrument;
use uuid::Uuid;

use myoxus_application::auth::{AuthError, AuthResult};
use myoxus_application::doc::{DocHistoryEntry, DocHistoryMetadataEntry, DocHistoryStore};

use crate::document_version::edit_capture_state::lock_key as workspace_document_lock_key;

use super::{
  ContentChange, HISTORY_SERIALIZATION_CONFLICT, SqlxDocStore, history_capture_lock_error,
  is_history_serialization_conflict, is_serialization_failure, map_history_metadata, reference_lineage,
};

#[async_trait]
impl DocHistoryStore for SqlxDocStore {
  #[instrument(skip(self), fields(%workspace_id, %doc_id, history_id))]
  async fn read_history_comparison(
    &self,
    workspace_id: Uuid,
    doc_id: Uuid,
    history_id: i64,
    max_input_bytes: usize,
  ) -> AuthResult<myoxus_application::doc::history::DocHistoryComparisonRead> {
    let too_large = || AuthError::DocSyncPayloadTooLarge {
      max_bytes: max_input_bytes,
    };
    let sql_limit = i64::try_from(max_input_bytes).map_err(|_| too_large())?;
    let mut tx = self.begin_history_metadata_read(workspace_id, doc_id).await?;
    // CASE bounds allocation before transferring a potentially oversized row.
    let history = sqlx::query(
      "SELECT CASE WHEN octet_length(snapshot) <= $4 THEN snapshot END AS payload
       FROM doc_histories WHERE id=$1 AND workspace_id=$2 AND doc_id=$3",
    )
    .bind(history_id)
    .bind(workspace_id)
    .bind(doc_id)
    .bind(sql_limit)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_db_err)?
    .ok_or_else(|| AuthError::NotFound("document history".into()))?;
    let history_snapshot: Vec<u8> = history.get::<Option<Vec<u8>>, _>("payload").ok_or_else(too_large)?;
    let text_doc = Self::is_text_doc_in_tx(&mut tx, doc_id).await?;
    let history_snapshot = if text_doc {
      history_snapshot
    } else {
      reference_lineage::project_snapshot_in_tx(&mut tx, history_id, doc_id, workspace_id, &history_snapshot).await?
    };
    if history_snapshot.len() > max_input_bytes {
      return Err(too_large());
    }
    let snapshot = sqlx::query(
      "SELECT last_sequence, CASE WHEN octet_length(payload) <= $3 THEN payload END AS payload
       FROM doc_snapshots WHERE workspace_id=$1 AND doc_id=$2",
    )
    .bind(workspace_id)
    .bind(doc_id)
    .bind(sql_limit)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    let (mut parts, last_sequence, mut input_bytes) = if let Some(row) = snapshot {
      let payload = row.get::<Option<Vec<u8>>, _>("payload").ok_or_else(too_large)?;
      let size = payload.len();
      (
        if payload.is_empty() { Vec::new() } else { vec![payload] },
        row.get::<i64, _>("last_sequence"),
        size,
      )
    } else {
      (Vec::new(), -1, 0)
    };
    let mut current_revision = last_sequence.max(0);
    {
      // The byte ceiling also needs a row-work bound for empty/legacy updates.
      let mut tail = sqlx::query(
        "SELECT sequence, CASE WHEN octet_length(payload) <= $4 THEN payload END AS payload
         FROM doc_updates WHERE workspace_id=$1 AND doc_id=$2 AND sequence > $3
         ORDER BY sequence ASC LIMIT 10001",
      )
      .bind(workspace_id)
      .bind(doc_id)
      .bind(last_sequence)
      .bind(sql_limit)
      .fetch(&mut *tx);
      let mut count = 0;
      while let Some(row) = tail.try_next().await.map_err(Self::map_db_err)? {
        count += 1;
        if count > 10_000 {
          return Err(AuthError::InvalidInput(
            "history comparison exceeds its update-tail work limit; compact the document before retrying".into(),
          ));
        }
        let payload = row.get::<Option<Vec<u8>>, _>("payload").ok_or_else(too_large)?;
        input_bytes = input_bytes
          .checked_add(payload.len())
          .filter(|size| *size <= max_input_bytes)
          .ok_or_else(too_large)?;
        current_revision = current_revision.max(row.get("sequence"));
        parts.push(payload);
      }
    }
    let current_snapshot = Self::merge_doc_parts(parts)?;
    if current_snapshot.len() > max_input_bytes {
      return Err(too_large());
    }
    let read_at = sqlx::query_scalar("SELECT transaction_timestamp()")
      .fetch_one(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
    tx.commit().await.map_err(Self::map_db_err)?;
    Ok(myoxus_application::doc::history::DocHistoryComparisonRead {
      history_id,
      history_snapshot,
      current_snapshot,
      current_revision,
      read_at,
    })
  }
  async fn history_revision(&self, workspace_id: Uuid, doc_id: Uuid) -> AuthResult<i64> {
    sqlx::query_scalar(
      "SELECT GREATEST(
      COALESCE((SELECT MAX(sequence) FROM doc_updates WHERE workspace_id=$1 AND doc_id=$2), 0),
      COALESCE((SELECT last_sequence FROM doc_snapshots WHERE workspace_id=$1 AND doc_id=$2), 0))",
    )
    .bind(workspace_id)
    .bind(doc_id)
    .fetch_one(&self.pool)
    .await
    .map_err(Self::map_db_err)
  }
  #[instrument(skip(self, request), fields(workspace_id = %request.workspace_id, doc_id = %request.doc_id, history_id = request.history_id))]
  async fn restore_history(
    &self,
    request: myoxus_application::doc::history::HistoryRestoreRequest,
  ) -> Result<
    myoxus_application::doc::history::HistoryRestoreCommit,
    myoxus_application::doc::history::HistoryCaptureError,
  > {
    use crate::document_version::PgDocumentVersionRepository;
    use myoxus_application::doc::history::{HistoryCapture, HistoryRestoreCommit};
    use myoxus_domain::audit::{AuditCategory, AuditEvent, AuditTarget};

    // Retry the full repeatable-read restore transaction when a competing
    // storage/document writer triggers SQLSTATE 40001 on row lock or commit.
    for attempt in 0..5 {
      let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
      sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
        .execute(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
      let attempt_request = myoxus_application::doc::history::HistoryRestoreRequest {
        workspace_id: request.workspace_id,
        doc_id: request.doc_id,
        history_id: request.history_id,
        expected_sequence: request.expected_sequence,
        actor: request.actor.clone(),
        named: request.named.clone(),
      };
      let attempt_outcome: Result<(HistoryRestoreCommit, bool), myoxus_application::doc::history::HistoryCaptureError> =
        async {
          let request = attempt_request;
    Self::lock_page_lifecycle_documents(&mut tx, request.workspace_id, request.doc_id).await?;
    let snapshot: Vec<u8> = sqlx::query_scalar(
      "SELECT snapshot FROM doc_histories WHERE id = $1 AND doc_id = $2 AND workspace_id = $3 FOR SHARE",
    )
    .bind(request.history_id)
    .bind(request.doc_id)
    .bind(request.workspace_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(history_capture_lock_error)?
    .ok_or(myoxus_application::doc::history::HistoryCaptureError::StaleEntry)?;
    let snapshot = reference_lineage::project_snapshot_in_tx(
      &mut tx,
      request.history_id,
      request.doc_id,
      request.workspace_id,
      &snapshot,
    )
    .await?;
    let workbook = Self::is_workbook_in_tx(&mut tx, request.doc_id).await?;
    let text_doc = if workbook {
      false
    } else {
      Self::is_text_doc_in_tx(&mut tx, request.doc_id).await?
    };
    // History is immutable; only the detached restore target is reactivated.
    // Never substitute today's facts for an older uncaptured field. Skip
    // Virgultum document_fields validation for non-Page editors (Workbook/TextDocument).
    let snapshot = if !workbook
      && !text_doc
      && snapshot
        .windows(yjs::document_field::FIELD_ATTRIBUTE.len())
        .any(|bytes| bytes == yjs::document_field::FIELD_ATTRIBUTE.as_bytes())
    {
      myoxus_application::document_fields::validate_snapshot(&snapshot).map_err(AuthError::from)?;
      myoxus_application::document_fields::output::historical_snapshot(&snapshot)
        .map_err(|_| AuthError::InvalidInput("historical field values unavailable".into()))?;
      yjs::document_field::content::reactivate_capture(&snapshot)
        .map_err(|_| AuthError::InvalidInput("historical field values unavailable".into()))?
        .state
    } else {
      snapshot
    };
    let source_audit = if let Some((source_id, _)) = &request.named {
      let row = sqlx::query(
        "SELECT label, description, created_by, created_at, is_pinned FROM document_version WHERE id = $1 AND doc_id = $2 AND workspace_id = $3 AND doc_history_id = $4 FOR SHARE",
      ).bind(source_id).bind(request.doc_id).bind(request.workspace_id).bind(request.history_id)
        .fetch_optional(&mut *tx).await.map_err(history_capture_lock_error)?
        .ok_or_else(|| AuthError::NotFound("source version".into()))?;
      serde_json::json!({
        "id": source_id, "label": row.get::<String, _>("label"),
        "description": row.get::<Option<String>, _>("description"),
        "createdBy": row.get::<Uuid, _>("created_by"),
        "createdAt": row.get::<chrono::DateTime<chrono::Utc>, _>("created_at").to_rfc3339(),
        "isPinned": row.get::<bool, _>("is_pinned"),
        "docHistoryId": request.history_id, "docId": request.doc_id, "workspaceId": request.workspace_id,
      })
    } else {
      serde_json::json!({"docHistoryId": request.history_id, "docId": request.doc_id, "workspaceId": request.workspace_id})
    };
    let (sequence, recovery_history_id) = if workbook {
      self.restore_workbook_in_tx(&mut tx, &request).await?
    } else if text_doc {
      self.restore_text_doc_in_tx(&mut tx, &request, &snapshot).await?
    } else {
      let applied = self
        .mutate_content_in_tx(
          &mut tx,
          request.workspace_id,
          request.doc_id,
          request.actor.user_id,
          ContentChange::Snapshot(&snapshot),
          true,
          request.expected_sequence,
          true,
        )
        .await
        .map_err(super::history_mutation_error)?;
      let recovery_history_id = applied
        .recovery_history_id
        .ok_or_else(|| AuthError::Storage("restore recovery snapshot missing".into()))?;
      (applied.sequence, recovery_history_id)
    };
    let committed_at = chrono::Utc::now();
    let source_version_id = request.named.as_ref().map(|(id, _)| *id);
    let source_label = source_audit.get("label").and_then(serde_json::Value::as_str);
    let version = if let Some((source_id, capture)) = request.named {
      let provenance = myoxus_application::doc::history::HistoryCaptureProvenance {
        origin: myoxus_application::doc::history::DocHistoryOrigin::from_version_event(capture.event),
        actor_id: Some(capture.actor_id),
      };
      let HistoryCapture::Version(version) = self
        .capture_history_in_tx(&mut tx, request.workspace_id, request.doc_id, provenance, Some(capture))
        .await?
      else {
        return Err(AuthError::Storage("restore version missing".into()).into());
      };
      PgDocumentVersionRepository::create_relation_in_tx(
        &mut tx,
        &myoxus_domain::entities::DocumentVersionRelation {
          id: Uuid::new_v4(),
          from_version_id: version.id,
          to_version_id: source_id,
          relation: "restored_from".into(),
          created_by: request.actor.user_id,
          created_at: committed_at,
          metadata: serde_json::json!({}),
        },
      )
      .await?;
      Some(*version)
    } else {
      crate::document_metadata::PgDocumentMetadataRepository::mark_content_restored_in_tx(
        &mut tx,
        request.doc_id,
        request.actor.user_id,
      )
      .await?;
      None
    };
    let event = AuditEvent::mutation(
      if version.is_some() {
        "document_version.restore"
      } else {
        "document.restore"
      },
      if version.is_some() {
        AuditCategory::DocumentVersion
      } else {
        AuditCategory::Document
      },
      Some(match &version {
        Some(version) => AuditTarget::entity("document_version", version.id, Some(version.label.clone())),
        None => AuditTarget::entity("document", request.doc_id, None),
      }),
      request.actor,
      Some(source_audit.clone()),
      Some(
        serde_json::json!({"docId": request.doc_id, "workspaceId": request.workspace_id,
        "sourceHistoryId": request.history_id, "sourceVersionId": source_version_id, "sourceLabel": source_label,
        "versionId": version.as_ref().map(|v| v.id), "sequence": sequence,
        "recoveryHistoryId": recovery_history_id,
        "id": version.as_ref().map(|v| v.id), "label": version.as_ref().map(|v| &v.label),
        "description": version.as_ref().and_then(|v| v.description.as_ref()),
        "createdBy": version.as_ref().map(|v| v.created_by),
        "createdAt": version.as_ref().map(|v| v.created_at.to_rfc3339()),
        "isPinned": version.as_ref().map(|v| v.is_pinned),
        "docHistoryId": version.as_ref().map(|v| v.doc_history_id)}),
      ),
    );
    crate::audit::PgAuditLogStore::record_in_tx(&mut tx, &event)
      .await
      .map_err(|error| AuthError::Storage(error.to_string()))?;
    let committed = HistoryRestoreCommit {
      sequence,
      recovery_history_id,
      version,
      committed_at,
    };
    crate::mcp_idempotency::commit_document_write(
      &mut tx,
      myoxus_application::mcp::McpDocumentWriteCommit::HistoryRestore(&committed),
    )
    .await
    .map_err(super::history_mutation_error)?;
    Ok((committed, workbook || text_doc))
        }
        .await;

      match attempt_outcome {
        Ok((committed, invalidate_quota)) => {
          if let Err(error) = tx.commit().await {
            if attempt < 4 && is_serialization_failure(&error) {
              tokio::time::sleep(std::time::Duration::from_millis(15 * (attempt as u64 + 1))).await;
              continue;
            }
            return Err(history_capture_lock_error(error));
          }
          if invalidate_quota && let Some(cache) = &self.quota_cache {
            cache.invalidate_usage(request.workspace_id).await;
          }
          return Ok(committed);
        }
        Err(error) if attempt < 4 && is_history_serialization_conflict(&error) => {
          tx.rollback().await.map_err(Self::map_db_err)?;
          tokio::time::sleep(std::time::Duration::from_millis(15 * (attempt as u64 + 1))).await;
        }
        Err(error) => return Err(error),
      }
    }
    unreachable!("history restore retry loop always returns")
  }
  #[instrument(skip(self, request), fields(workspace_id = %request.workspace_id, doc_id = %request.doc_id, request_key = %request.idempotency.request_key))]
  async fn save_history(
    &self,
    request: myoxus_application::doc::history::HistorySaveRequest,
  ) -> Result<myoxus_application::doc::history::HistorySaveCommit, myoxus_application::doc::history::HistoryCaptureError>
  {
    use crate::document_version::PgDocumentVersionRepository;
    use myoxus_application::doc::history::{HistoryCapture, HistoryCaptureError, HistorySaveCommit};

    if request.provenance.actor_id != Some(request.idempotency.actor_id) {
      return Err(AuthError::InvalidInput("history capture actor mismatch".into()).into());
    }
    // A repeatable-read snapshot can predate a competing document lock holder.
    // Retry the complete transaction, including replay admission, not the read
    // inside the stale snapshot; reservations and history roll back together.
    for attempt in 0..5 {
      let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
      sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
        .execute(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
      sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1)::bigint)")
        .bind(workspace_document_lock_key(request.workspace_id, request.doc_id))
        .execute(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
      let existing = sqlx::query(
        "SELECT request_fingerprint, history_id, version_id
       FROM document_history_capture_request
       WHERE actor_id = $1 AND workspace_id = $2 AND doc_id = $3 AND request_key = $4
       FOR UPDATE",
      )
      .bind(request.idempotency.actor_id)
      .bind(request.workspace_id)
      .bind(request.doc_id)
      .bind(request.idempotency.request_key)
      .fetch_optional(&mut *tx)
      .await;
      let existing = match existing {
        Err(error) if attempt < 4 && is_serialization_failure(&error) => {
          tx.rollback().await.map_err(Self::map_db_err)?;
          tokio::time::sleep(std::time::Duration::from_millis(15 * (attempt as u64 + 1))).await;
          continue;
        }
        result => result.map_err(history_capture_lock_error)?,
      };
      if let Some(row) = existing {
        if row.get::<Vec<u8>, _>("request_fingerprint") != request.idempotency.fingerprint {
          return Err(HistoryCaptureError::IdempotencyConflict);
        }
        let history_id = row.get::<i64, _>("history_id");
        let capture = if let Some(version_id) = row.get::<Option<Uuid>, _>("version_id") {
          let version = PgDocumentVersionRepository::get_in_tx(&mut tx, version_id)
            .await?
            .ok_or(HistoryCaptureError::StaleEntry)?;
          HistoryCapture::Version(Box::new(version))
        } else {
          HistoryCapture::Snapshot(history_id)
        };
        if let Err(error) = tx.commit().await {
          if attempt < 4 && is_serialization_failure(&error) {
            tokio::time::sleep(std::time::Duration::from_millis(15 * (attempt as u64 + 1))).await;
            continue;
          }
          return Err(history_capture_lock_error(error));
        }
        return Ok(HistorySaveCommit {
          capture,
          replayed: true,
        });
      }

      let capture = match self
        .capture_history_in_tx(
          &mut tx,
          request.workspace_id,
          request.doc_id,
          request.provenance,
          request.named.clone(),
        )
        .await
      {
        Err(error) if attempt < 4 && is_history_serialization_conflict(&error) => {
          tx.rollback().await.map_err(Self::map_db_err)?;
          tokio::time::sleep(std::time::Duration::from_millis(15 * (attempt as u64 + 1))).await;
          continue;
        }
        result => result?,
      };
      let (history_id, version_id) = match &capture {
        HistoryCapture::Snapshot(history_id) => (*history_id, None),
        HistoryCapture::Version(version) => (version.doc_history_id, Some(version.id)),
        HistoryCapture::Unchanged => {
          return Err(AuthError::Storage("explicit history save unexpectedly skipped".into()).into());
        }
      };
      let inserted = sqlx::query(
        "INSERT INTO document_history_capture_request
         (actor_id, workspace_id, doc_id, request_key, request_fingerprint, history_id, version_id)
       VALUES ($1, $2, $3, $4, $5, $6, $7)",
      )
      .bind(request.idempotency.actor_id)
      .bind(request.workspace_id)
      .bind(request.doc_id)
      .bind(request.idempotency.request_key)
      .bind(&request.idempotency.fingerprint)
      .bind(history_id)
      .bind(version_id)
      .execute(&mut *tx)
      .await;
      if let Err(error) = inserted {
        let code = error.as_database_error().and_then(|error| error.code());
        if attempt < 4 && matches!(code.as_deref(), Some("40001" | "23505")) {
          tx.rollback().await.map_err(Self::map_db_err)?;
          tokio::time::sleep(std::time::Duration::from_millis(15 * (attempt as u64 + 1))).await;
          continue;
        }
        if matches!(code.as_deref(), Some("23505")) {
          return Err(myoxus_domain::repositories::RepositoryError::Conflict(HISTORY_SERIALIZATION_CONFLICT).into());
        }
        return Err(history_capture_lock_error(error));
      }
      if let Err(error) = tx.commit().await {
        if attempt < 4 && is_serialization_failure(&error) {
          tokio::time::sleep(std::time::Duration::from_millis(15 * (attempt as u64 + 1))).await;
          continue;
        }
        return Err(history_capture_lock_error(error));
      }
      return Ok(HistorySaveCommit {
        capture,
        replayed: false,
      });
    }
    unreachable!("the last history attempt returns its result")
  }

  #[instrument(skip(self), fields(%workspace_id, %doc_id, %request_key))]
  async fn find_captured_version(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    doc_id: Uuid,
    request_key: Uuid,
  ) -> Result<Option<myoxus_domain::entities::DocumentVersion>, myoxus_application::doc::history::HistoryCaptureError>
  {
    use crate::document_version::PgDocumentVersionRepository;
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    let version_id: Option<Uuid> = sqlx::query_scalar(
      "SELECT version_id
       FROM document_history_capture_request
       WHERE actor_id = $1 AND workspace_id = $2 AND doc_id = $3 AND request_key = $4",
    )
    .bind(actor_id)
    .bind(workspace_id)
    .bind(doc_id)
    .bind(request_key)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_db_err)?
    .flatten();
    let version = match version_id {
      Some(id) => PgDocumentVersionRepository::get_in_tx(&mut tx, id).await?,
      None => None,
    };
    tx.commit().await.map_err(Self::map_db_err)?;
    Ok(version)
  }

  #[instrument(skip(self, request), fields(workspace_id = %request.workspace_id, doc_id = %request.doc_id, history_id = request.history_id))]
  async fn name_history(
    &self,
    request: myoxus_application::doc::history::HistoryNameRequest,
  ) -> Result<myoxus_application::doc::history::HistoryNameCommit, myoxus_application::doc::history::HistoryCaptureError>
  {
    use crate::document_version::PgDocumentVersionRepository;
    use myoxus_application::doc::history::{HistoryCaptureError, HistoryNameCommit};
    use myoxus_domain::entities::{DocumentVersion, DocumentVersionCreateInput};

    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1)::bigint)")
      .bind(workspace_document_lock_key(request.workspace_id, request.doc_id))
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
    sqlx::query_scalar::<_, i32>(
      "SELECT 1 FROM docs WHERE id = $1 AND workspace_id = $2 AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(request.doc_id)
    .bind(request.workspace_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_db_err)?
    .ok_or_else(|| AuthError::NotFound("document".into()))?;
    let (snapshot, workbook_hash, text_doc_package_id, text_doc_is_original): (
      Vec<u8>,
      Option<Vec<u8>>,
      Option<Uuid>,
      bool,
    ) = sqlx::query_as(
      "SELECT snapshot, workbook_content_hash(doc_id, workbook_revision_id, workbook_linked_sheets),
              text_doc_package_id, text_doc_is_original
       FROM doc_histories
       WHERE id = $1 AND workspace_id = $2 AND doc_id = $3 FOR UPDATE",
    )
    .bind(request.history_id)
    .bind(request.workspace_id)
    .bind(request.doc_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_db_err)?
    .ok_or(HistoryCaptureError::StaleEntry)?;

    let mut current_ids: Vec<Uuid> = sqlx::query_scalar(
      "SELECT id FROM document_version WHERE workspace_id = $1 AND doc_id = $2 AND doc_history_id = $3
       ORDER BY id FOR UPDATE",
    )
    .bind(request.workspace_id)
    .bind(request.doc_id)
    .bind(request.history_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    current_ids.sort_unstable();
    let counter = match &request.named.label.counter_key {
      Some(key) => Some(PgDocumentVersionRepository::next_counter_in_tx(&mut tx, request.doc_id, key).await?),
      None => None,
    };
    let label = request.named.label.render(counter)?;
    let matching_id: Option<Uuid> = sqlx::query_scalar(
      "SELECT id FROM document_version
       WHERE workspace_id = $1 AND doc_id = $2 AND doc_history_id = $3
         AND label = $4 AND description IS NOT DISTINCT FROM $5
         AND created_by = $6 AND event = $7 AND kind = $8
       ORDER BY created_at, id LIMIT 1",
    )
    .bind(request.workspace_id)
    .bind(request.doc_id)
    .bind(request.history_id)
    .bind(&label.label)
    .bind(&request.named.description)
    .bind(request.named.actor_id)
    .bind(request.named.event.as_str())
    .bind(request.named.kind.as_str())
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    if let Some(version_id) = matching_id {
      let version = PgDocumentVersionRepository::get_in_tx(&mut tx, version_id)
        .await?
        .ok_or(HistoryCaptureError::StaleEntry)?;
      tx.commit().await.map_err(Self::map_db_err)?;
      return Ok(HistoryNameCommit {
        version,
        replayed: true,
      });
    }
    let mut expected_ids = request.expected_version_ids;
    expected_ids.sort_unstable();
    expected_ids.dedup();
    if expected_ids != current_ids {
      return Err(HistoryCaptureError::ReferenceConflict);
    }

    let named_at = chrono::Utc::now();
    let mut version = DocumentVersion::new_for_create(DocumentVersionCreateInput {
      id: Uuid::new_v4(),
      doc_id: request.doc_id,
      workspace_id: request.workspace_id,
      doc_history_id: request.history_id,
      label: label.label,
      description: request.named.description,
      event: request.named.event,
      kind: request.named.kind,
      created_by: request.named.actor_id,
      created_at: named_at,
      is_pinned: false,
      is_protected: false,
      policy_id: label.policy_id,
      policy_snapshot: serde_json::json!({}),
      content_hash: Some(hex::encode(if let Some(wb_hash) = workbook_hash {
        wb_hash
      } else if let Some(pkg_id) = text_doc_package_id {
        Self::text_doc_history_content_hash(pkg_id, text_doc_is_original, &snapshot)
      } else {
        Sha256::digest(&snapshot).to_vec()
      })),
      metadata: serde_json::json!({}),
    });
    if label.counter_key.as_deref() == Some("seq") {
      version.version_no = label.counter_value;
    }
    let version = PgDocumentVersionRepository::create_in_tx(&mut tx, &version).await?;
    tx.commit().await.map_err(Self::map_db_err)?;
    Ok(HistoryNameCommit {
      version,
      replayed: false,
    })
  }

  #[instrument(skip(self, named), fields(%workspace_id, %doc_id, named = named.is_some()))]
  async fn capture_history(
    &self,
    workspace_id: Uuid,
    doc_id: Uuid,
    provenance: myoxus_application::doc::history::HistoryCaptureProvenance,
    named: Option<myoxus_application::doc::history::NamedHistoryCapture>,
  ) -> Result<myoxus_application::doc::history::HistoryCapture, myoxus_application::doc::history::HistoryCaptureError>
  {
    for attempt in 0..5 {
      let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
      sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
        .execute(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
      let result = match self
        .capture_history_in_tx(&mut tx, workspace_id, doc_id, provenance, named.clone())
        .await
      {
        Err(error) if attempt < 4 && is_history_serialization_conflict(&error) => {
          tx.rollback().await.map_err(Self::map_db_err)?;
          tokio::time::sleep(std::time::Duration::from_millis(15 * (attempt as u64 + 1))).await;
          continue;
        }
        result => result?,
      };
      if let Err(error) = tx.commit().await {
        if attempt < 4 && is_serialization_failure(&error) {
          tokio::time::sleep(std::time::Duration::from_millis(15 * (attempt as u64 + 1))).await;
          continue;
        }
        return Err(history_capture_lock_error(error));
      }
      return Ok(result);
    }
    unreachable!("the last history attempt returns its result")
  }

  async fn list_history_before(
    &self,
    workspace_id: Uuid,
    doc_id: Uuid,
    before: Option<chrono::DateTime<chrono::Utc>>,
    before_id: Option<i64>,
    take: i64,
  ) -> AuthResult<Vec<DocHistoryMetadataEntry>> {
    self
      .list_history_before_filtered(workspace_id, doc_id, before, before_id, take, false)
      .await
  }

  async fn list_history_before_filtered(
    &self,
    workspace_id: Uuid,
    doc_id: Uuid,
    before: Option<chrono::DateTime<chrono::Utc>>,
    before_id: Option<i64>,
    take: i64,
    named_only: bool,
  ) -> AuthResult<Vec<DocHistoryMetadataEntry>> {
    let mut tx = self.begin_history_metadata_read(workspace_id, doc_id).await?;
    let rows = sqlx::query(
      "SELECT h.id, h.doc_id, h.workspace_id, h.created_at,
              h.origin, h.actor_id, u.name AS actor_name, u.avatar_key AS actor_avatar_key
       FROM doc_histories h
       JOIN docs d ON d.id=h.doc_id AND d.workspace_id=h.workspace_id
       LEFT JOIN users u ON u.id=h.actor_id
       WHERE h.doc_id=$1 AND h.workspace_id=$2
         AND (NOT $6::boolean OR EXISTS (
           SELECT 1 FROM document_version v
           WHERE v.doc_id=h.doc_id AND v.workspace_id=h.workspace_id AND v.doc_history_id=h.id
         ))
         AND ($3::timestamptz IS NULL OR h.created_at<$3
           OR (h.created_at=$3 AND $4::bigint IS NOT NULL AND h.id<$4))
       ORDER BY h.created_at DESC,h.id DESC LIMIT $5",
    )
    .bind(doc_id)
    .bind(workspace_id)
    .bind(before)
    .bind(before_id)
    .bind(take)
    .bind(named_only)
    .fetch_all(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    let entries = rows.iter().map(map_history_metadata).collect::<AuthResult<Vec<_>>>()?;
    tx.commit().await.map_err(Self::map_db_err)?;
    Ok(entries)
  }
  /// Store a history snapshot for rollback purposes.  Returns the new history
  /// entry ID.
  #[instrument(skip(self, snapshot))]
  async fn create_history_entry(&self, doc_id: Uuid, workspace_id: Uuid, snapshot: Vec<u8>) -> AuthResult<i64> {
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    Self::lock_page_lifecycle_document_set(&mut tx, workspace_id, &[doc_id]).await?;
    Self::require_standard_page_in_tx(&mut tx, doc_id).await?;
    let row = sqlx::query(
      r#"
            INSERT INTO doc_histories (doc_id, workspace_id, snapshot, reference_workspace_id)
            VALUES ($1, $2, $3, $2)
            RETURNING id
            "#,
    )
    .bind(doc_id)
    .bind(workspace_id)
    .bind(&snapshot)
    .fetch_one(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    let history_id = row.get("id");
    Self::capture_history_calc_embeds_in_tx(&mut tx, workspace_id, doc_id, history_id, &snapshot)
      .await
      .map_err(Self::map_db_err)?;
    crate::history_git_sync::record_history_capture(&mut tx, workspace_id, history_id)
      .await
      .map_err(Self::map_db_err)?;
    tx.commit().await.map_err(Self::map_db_err)?;
    Ok(history_id)
  }

  /// Metadata-only offset pagination for trusted server consumers.
  #[instrument(skip(self))]
  async fn list_history(
    &self,
    workspace_id: Uuid,
    doc_id: Uuid,
    skip: i64,
    take: i64,
  ) -> AuthResult<Vec<DocHistoryMetadataEntry>> {
    let mut tx = self.begin_history_metadata_read(workspace_id, doc_id).await?;
    let rows = sqlx::query(
      "SELECT h.id,h.doc_id,h.workspace_id,h.created_at,h.origin,h.actor_id,
              u.name AS actor_name,u.avatar_key AS actor_avatar_key
       FROM doc_histories h
       JOIN docs d ON d.id=h.doc_id AND d.workspace_id=h.workspace_id
       LEFT JOIN users u ON u.id=h.actor_id
       WHERE h.doc_id=$1 AND h.workspace_id=$2
       ORDER BY h.created_at DESC,h.id DESC LIMIT $3 OFFSET $4",
    )
    .bind(doc_id)
    .bind(workspace_id)
    .bind(take)
    .bind(skip)
    .fetch_all(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    let entries = rows.iter().map(map_history_metadata).collect::<AuthResult<Vec<_>>>()?;
    tx.commit().await.map_err(Self::map_db_err)?;
    Ok(entries)
  }

  #[instrument(skip(self))]
  async fn get_history_metadata(
    &self,
    workspace_id: Uuid,
    doc_id: Uuid,
    history_id: i64,
  ) -> AuthResult<Option<DocHistoryMetadataEntry>> {
    let mut tx = self.begin_history_metadata_read(workspace_id, doc_id).await?;
    let row = sqlx::query(
      "SELECT h.id,h.doc_id,h.workspace_id,h.created_at,h.origin,h.actor_id,
              u.name AS actor_name,u.avatar_key AS actor_avatar_key
       FROM doc_histories h
       JOIN docs d ON d.id=h.doc_id AND d.workspace_id=h.workspace_id
       LEFT JOIN users u ON u.id=h.actor_id
       WHERE h.id=$1 AND h.doc_id=$2 AND h.workspace_id=$3",
    )
    .bind(history_id)
    .bind(doc_id)
    .bind(workspace_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    let entry = row.as_ref().map(map_history_metadata).transpose()?;
    tx.commit().await.map_err(Self::map_db_err)?;
    Ok(entry)
  }

  /// Fetch a single history entry (including its binary snapshot) by ID.
  #[instrument(skip(self))]
  async fn get_history_entry(&self, history_id: i64) -> AuthResult<Option<DocHistoryEntry>> {
    let row = sqlx::query(
      r#"
            SELECT h.id, h.doc_id, h.workspace_id, h.snapshot, h.created_at,
                   h.origin, h.actor_id, u.name AS actor_name, u.avatar_key AS actor_avatar_key
            FROM doc_histories h
            LEFT JOIN users u ON u.id = h.actor_id
            WHERE h.id = $1
            "#,
    )
    .bind(history_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    match row {
      Some(row) => Ok(self.project_history_rows(vec![row]).await?.pop()),
      None => Ok(None),
    }
  }

  #[instrument(skip(self))]
  async fn find_history_at_or_before(
    &self,
    workspace_id: Uuid,
    doc_id: Uuid,
    timestamp: chrono::DateTime<chrono::Utc>,
  ) -> AuthResult<Option<DocHistoryEntry>> {
    let row = sqlx::query(
      r#"SELECT h.id, h.doc_id, h.workspace_id, h.snapshot, h.created_at,
                h.origin, h.actor_id, u.name AS actor_name, u.avatar_key AS actor_avatar_key
         FROM doc_histories h
         LEFT JOIN users u ON u.id = h.actor_id
         WHERE h.workspace_id = $1 AND h.doc_id = $2 AND h.created_at <= $3
         ORDER BY h.created_at DESC, h.id DESC
         LIMIT 1"#,
    )
    .bind(workspace_id)
    .bind(doc_id)
    .bind(timestamp)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    match row {
      Some(row) => Ok(self.project_history_rows(vec![row]).await?.pop()),
      None => Ok(None),
    }
  }

  #[instrument(skip(self))]
  async fn delete_history_entry(&self, history_id: i64) -> AuthResult<bool> {
    loop {
      let Some((workspace_id, doc_id)): Option<(Uuid, Uuid)> =
        sqlx::query_as("SELECT workspace_id, doc_id FROM doc_histories WHERE id = $1")
          .bind(history_id)
          .fetch_optional(&self.pool)
          .await
          .map_err(Self::map_db_err)?
      else {
        return Ok(false);
      };

      let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
      // Canonical lock order: per-doc advisory lock -> workspace_storage_stats FOR UPDATE -> DELETE.
      sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1)::bigint)")
        .bind(workspace_document_lock_key(workspace_id, doc_id))
        .execute(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
      Self::lock_storage_in_tx(&mut tx, workspace_id).await?;

      let removed = sqlx::query_as::<_, (Uuid, bool)>(
        "WITH pins AS (
           SELECT EXISTS(SELECT 1 FROM doc_history_calc_embeds WHERE history_id = $1) AS has_calc
         )
         DELETE FROM doc_histories
         WHERE id = $1 AND workspace_id = $2
         RETURNING workspace_id,
                   workbook_revision_id IS NOT NULL
                   OR text_doc_package_id IS NOT NULL
                   OR (SELECT has_calc FROM pins)",
      )
      .bind(history_id)
      .bind(workspace_id)
      .fetch_optional(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;

      if let Some((removed_workspace_id, invalidate_quota)) = removed {
        tx.commit().await.map_err(Self::map_db_err)?;
        // Releasing the last pin may have refunded package bytes in this statement.
        if invalidate_quota && let Some(cache) = &self.quota_cache {
          cache.invalidate_usage(removed_workspace_id).await;
        }
        return Ok(true);
      }

      tx.rollback().await.map_err(Self::map_db_err)?;
      // Retry if a Cross-Workspace Move concurrently changed `workspace_id`.
      let current: Option<(Uuid, Uuid)> =
        sqlx::query_as("SELECT workspace_id, doc_id FROM doc_histories WHERE id = $1")
          .bind(history_id)
          .fetch_optional(&self.pool)
          .await
          .map_err(Self::map_db_err)?;
      match current {
        Some((new_workspace_id, _)) if new_workspace_id != workspace_id => continue,
        _ => return Ok(false),
      }
    }
  }
}
