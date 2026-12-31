// SPDX-License-Identifier: AGPL-3.0-or-later
//! [`DocUpdateStore`] implementation and transactional update/placement helpers for [`SqlxDocStore`].

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use async_trait::async_trait;
use sha2::{Digest, Sha256};
use sqlx::Row;
use tracing::{info, instrument, trace};
use uuid::Uuid;
use yrs::types::text::YChange;
use yrs::updates::decoder::DecodeLimits;
use yrs::{Any, Array, Doc, Map, OffsetKind, Options, Out, ReadTxn, StateVector, Text, Transact, Update};

use myoxus_application::auth::{AuthError, AuthResult};
use myoxus_application::doc::{
  DocContentMutationCommit, DocRevisionCheckedUpdateOutcome, DocUpdate, DocUpdatePersistenceOutcome,
  DocUpdatePersistenceResult, DocUpdateStore, DocUpdateWrite, DocWriteTarget, InitialDocumentProvenanceSource,
  PageLifecycleDelta, WordDocWriteMode, canonical_yjs_revision, resolve_initial_document_provenance,
};

use crate::document_metadata::initial_sync_audit::workspace_document_first_create_lock_key;
use crate::document_version::edit_capture_state::lock_key as workspace_document_lock_key;

use super::{MutationWriteError, SqlxDocStore, registration};

struct OrganizerIngressContext {
  write_source: &'static str,
  actor_user_id: Option<Uuid>,
  sync_operation_id: Option<Uuid>,
  client_kind: Option<&'static str>,
}

#[async_trait]
impl DocUpdateStore for SqlxDocStore {
  #[instrument(skip_all)]
  async fn bind_calc_range(
    &self,
    page: &myoxus_application::permission::DocResource,
    source: Uuid,
    revision: Uuid,
    selection: myoxus_application::xlsx::CalcRange,
  ) -> AuthResult<Uuid> {
    self.register_range(page, source, revision, selection).await
  }
  #[instrument(skip_all)]
  async fn commit_workbook(
    &self,
    source: &myoxus_application::permission::DocResource,
    write: myoxus_application::xlsx::WorkbookWrite,
  ) -> AuthResult<myoxus_application::xlsx::WorkbookCommit> {
    self.publish_workbook(source, write).await
  }
  /// Append one Yjs-v1 update to a document's update log.
  ///
  /// Sequence assignment and external-key resolution are server-owned. The
  /// sequence continues beyond a compacted snapshot because `load_full_doc`
  /// reads only updates above `doc_snapshots.last_sequence`. For userspace
  /// documents, `update.workspace_id` contains the owner UUID rather than a
  /// workspace UUID.
  #[instrument(skip_all)]
  async fn push_update(&self, update: DocUpdateWrite) -> AuthResult<DocUpdatePersistenceResult> {
    self.push_update_with_project_placement(update, None).await
  }
  #[instrument(skip_all)]
  async fn commit_project_placement(
    &self,
    update: DocUpdateWrite,
    ack: myoxus_application::workspace::ProjectPlacementAck,
  ) -> AuthResult<DocUpdatePersistenceResult> {
    self.push_update_with_project_placement(update, Some(ack)).await
  }

  #[instrument(skip_all)]
  async fn unlock_word_doc_protection(
    &self,
    workspace_id: Uuid,
    doc_id: Uuid,
    actor_user_id: Uuid,
    write: myoxus_application::word_doc::WordDocProtectionUnlockWrite,
  ) -> AuthResult<myoxus_application::word_doc::WordDocProtectionUnlockCommit> {
    self
      .unlock_word_doc_protection_in_tx(workspace_id, doc_id, actor_user_id, write)
      .await
  }

  #[instrument(skip(self, payload), fields(%workspace_id, %doc_id))]
  async fn push_revision_checked_update(
    &self,
    workspace_id: Uuid,
    doc_id: Uuid,
    expected_revision: &str,
    payload: Vec<u8>,
  ) -> AuthResult<DocRevisionCheckedUpdateOutcome> {
    if payload.is_empty() {
      return Err(AuthError::Storage(
        "revision-checked document update must not be empty".to_string(),
      ));
    }
    yjs::decode_update_v1(&payload).map_err(|_| AuthError::InvalidYjsUpdate)?;

    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    let mut locked_docs = BTreeSet::from([doc_id]);
    let pre_lock =
      Self::title_projection_lock_candidates_with_state_in_tx(&mut tx, workspace_id, doc_id, &payload).await?;
    locked_docs.extend(pre_lock.candidates);
    for locked_doc_id in locked_docs.iter().copied() {
      sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1)::bigint)")
        .bind(workspace_document_lock_key(workspace_id, locked_doc_id))
        .execute(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
    }

    let is_organizer = sqlx::query_scalar::<_, bool>(
      "SELECT COALESCE(external_id = $3, FALSE) FROM docs WHERE workspace_id = $1 AND id = $2 AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(workspace_id)
    .bind(doc_id)
    .bind(format!("db${workspace_id}$folders"))
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_db_err)?
    .ok_or_else(|| AuthError::NotFound("document".to_string()))?;

    Self::require_standard_page_in_tx(&mut tx, doc_id).await?;
    let post_lock_revision = Self::current_doc_revision_in_tx(&mut tx, workspace_id, doc_id).await?;
    let required = if pre_lock.revision == post_lock_revision {
      match pre_lock.yjs_summary.as_ref() {
        Some(summary) => Self::title_lock_candidates_from_sql_in_tx(&mut tx, workspace_id, doc_id, summary).await?,
        None => BTreeSet::new(),
      }
    } else {
      Self::title_projection_lock_candidates_in_tx(&mut tx, workspace_id, doc_id, &payload).await?
    };
    if !required.is_subset(&locked_docs) {
      tx.rollback().await.map_err(Self::map_db_err)?;
      return Box::pin(self.push_revision_checked_update(workspace_id, doc_id, expected_revision, payload)).await;
    }

    crate::document_metadata::reject_guide_content_write(&mut tx, doc_id).await?;
    let current = Self::load_full_doc_in_tx(&mut tx, workspace_id, doc_id).await?;
    let current_revision =
      canonical_yjs_revision(&current).map_err(|_| AuthError::Storage("persisted Yjs state is invalid".to_string()))?;
    if current_revision != expected_revision {
      tx.rollback().await.map_err(Self::map_db_err)?;
      return Ok(DocRevisionCheckedUpdateOutcome::Stale { current_revision });
    }
    let organizer_after_payload = if is_organizer {
      Some(
        Self::check_organizer_duplicates_in_tx(
          &mut tx,
          workspace_id,
          doc_id,
          &current,
          &payload,
          OrganizerIngressContext {
            write_source: "revision_checked",
            actor_user_id: None,
            sync_operation_id: None,
            client_kind: None,
          },
        )
        .await?,
      )
    } else {
      None
    };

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
    .bind(&payload)
    .fetch_one(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    sqlx::query("UPDATE docs SET sync_state_vector_v1 = NULL, updated_at = now() WHERE id = $1")
      .bind(doc_id)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
    crate::document_metadata::PgDocumentMetadataRepository::mark_named_version_dirty_in_tx(&mut tx, doc_id)
      .await
      .map_err(|error| AuthError::Storage(error.to_string()))?;
    Self::mark_edit_capture_dirty_in_tx(&mut tx, workspace_id, doc_id, sequence).await?;
    let accepted = PageLifecycleDelta {
      doc_id,
      sequence,
      delta: payload.clone(),
    };
    let mut updates = vec![accepted];
    if let Some(after_payload) = organizer_after_payload
      && let Some(overview_delta) = crate::workspace_overview::reconcile_organizer_overview_projection_in_tx(
        &mut tx,
        workspace_id,
        doc_id,
        Some(after_payload),
      )
      .await?
    {
      updates.push(overview_delta);
    }
    if let Some(root) = Self::project_leaf_title_in_tx(
      &mut tx,
      workspace_id,
      doc_id,
      chrono::Utc::now(),
      locked_docs.contains(&workspace_id),
    )
    .await?
    {
      updates.push(root);
    }
    Self::append_workspace_doc_broadcast_outbox(
      &mut tx,
      doc_id,
      workspace_id,
      None,
      "revision_checked_update",
      &updates,
    )
    .await?;
    tx.commit().await.map_err(Self::map_db_err)?;

    Ok(DocRevisionCheckedUpdateOutcome::Appended { sequence })
  }

  #[instrument(skip(self, mutation), fields(%workspace_id, %doc_id, operation = mutation.name()))]
  async fn mutate_content(
    &self,
    workspace_id: Uuid,
    doc_id: Uuid,
    actor_user_id: Option<Uuid>,
    mutation: yjs::DocumentMutation,
    capture_recovery_history: bool,
    expected_sequence: Option<i64>,
  ) -> AuthResult<DocContentMutationCommit> {
    // Retry only a PostgreSQL serialization abort. The fresh preview rediscovers
    // the title lock set and revalidates the caller's original text and revision.
    let mut retries = 2;
    loop {
      let result = self
        .mutate_content_once(
          workspace_id,
          doc_id,
          actor_user_id,
          &mutation,
          capture_recovery_history,
          expected_sequence,
        )
        .await;
      match result {
        Err(MutationWriteError::Serialization) if retries > 0 => retries -= 1,
        result => return result.map_err(Into::into),
      }
    }
  }

  /// Return updates with `sequence > after_sequence` in ascending order.
  ///
  /// Logical space scoping accepts a workspace UUID or authoritative userspace
  /// owner UUID; private binary rows retain their deployed workspace FK. `-1`
  /// returns the complete log from sequence zero. Ordering is required by merge.
  #[instrument(skip(self))]
  async fn get_updates_after(
    &self,
    workspace_id: Uuid,
    doc_id: Uuid,
    after_sequence: i64,
  ) -> AuthResult<Vec<DocUpdate>> {
    trace!(%workspace_id, %doc_id, after_sequence, "get_updates_after");
    // The exclusive comparison avoids replaying the caller's last sequence.
    let rows = sqlx::query(
      r#"
            SELECT workspace_id, doc_id, payload, sequence
            FROM doc_updates
            WHERE doc_id = $2 AND sequence > $3
              AND (workspace_id = $1 OR EXISTS (
                SELECT 1 FROM docs WHERE id = $2 AND userspace_owner_id = $1
              ))
            ORDER BY sequence ASC
            "#,
    )
    .bind(workspace_id)
    .bind(doc_id)
    .bind(after_sequence)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    let updates: Vec<DocUpdate> = rows
      .into_iter()
      .map(|row| DocUpdate {
        workspace_id: row.get("workspace_id"),
        doc_id: row.get("doc_id"),
        payload: row.get("payload"),
        sequence: row.get("sequence"),
        // The update log does not retain enough information to reconstruct the
        // space kind; persisted update reads use the workspace default.
        space_kind: myoxus_application::doc::DocSpaceKind::Workspace,
      })
      .collect();

    trace!(
      %workspace_id, %doc_id, after_sequence,
      result_count = updates.len(),
      total_bytes = updates.iter().map(|u| u.payload.len()).sum::<usize>(),
      "fetched doc updates"
    );

    Ok(updates)
  }

  /// Count pending, not-yet-compacted updates for one document.
  ///
  /// Used for monitoring and auto-compaction decisions. The document ID is
  /// indexed, keeping the count scoped to that document's update range.
  #[instrument(skip(self))]
  async fn count_pending_updates(&self, doc_id: Uuid) -> AuthResult<i64> {
    let row = sqlx::query("SELECT COUNT(*) as cnt FROM doc_updates WHERE doc_id = $1")
      .bind(doc_id)
      .fetch_one(&self.pool)
      .await
      .map_err(Self::map_db_err)?;
    Ok(row.get::<i64, _>("cnt"))
  }

  /// Count all pending updates across the instance.
  ///
  /// This unscoped monitoring metric may require a sequential scan on large
  /// installations. Do not call it from a request-critical path.
  #[instrument(skip(self))]
  async fn count_all_pending_updates(&self) -> AuthResult<i64> {
    let row = sqlx::query("SELECT COUNT(*) as cnt FROM doc_updates")
      .fetch_one(&self.pool)
      .await
      .map_err(Self::map_db_err)?;
    Ok(row.get::<i64, _>("cnt"))
  }

  /// Return the highest update sequence for a workspace document.
  ///
  /// The database aggregate avoids loading the update log into memory. A
  /// document without updates returns zero through `COALESCE`.
  #[instrument(skip(self))]
  async fn max_update_sequence(&self, workspace_id: Uuid, doc_id: Uuid) -> AuthResult<i64> {
    let row = sqlx::query(
      "SELECT COALESCE(MAX(sequence), 0) AS max_seq FROM doc_updates WHERE workspace_id = $1 AND doc_id = $2",
    )
    .bind(workspace_id)
    .bind(doc_id)
    .fetch_one(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    let max_seq: i64 = row.get("max_seq");
    trace!(%workspace_id, %doc_id, max_seq, "max_update_sequence");
    Ok(max_seq)
  }
}

impl SqlxDocStore {
  pub(super) async fn personal_storage_workspace(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    user_id: Uuid,
  ) -> AuthResult<Uuid> {
    sqlx::query_scalar("SELECT id FROM workspaces WHERE owner_user_id = $1 AND is_personal_workspace AND lifecycle_state = 'active' AND deleted_at IS NULL")
      .bind(user_id)
      .fetch_optional(&mut **tx)
      .await
      .map_err(Self::map_db_err)?
      .ok_or_else(|| AuthError::NotFound("personal workspace".into()))
  }

  /// Enforce canonical Organizer link uniqueness under the document transaction
  /// lock so Browser CRDT sync, MCP, imports, and concurrent server mutations
  /// cannot introduce same-folder or cross-folder duplicates.
  ///
  /// Returns the merged post-update Organizer bytes so callers can piggyback
  /// read-only `overviewDocId` spoof reconciliation without reloading from SQL.
  async fn check_organizer_duplicates_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
    doc_id: Uuid,
    before_payload: &[u8],
    incoming_payload: &[u8],
    context: OrganizerIngressContext,
  ) -> AuthResult<Vec<u8>> {
    let mut after_payload = if before_payload.is_empty() {
      incoming_payload.to_vec()
    } else {
      yjs::merge_updates(vec![before_payload.to_vec(), incoming_payload.to_vec()]).map_err(|error| {
        tracing::warn!(
          %workspace_id,
          %doc_id,
          write_source = context.write_source,
          actor_user_id = ?context.actor_user_id,
          sync_operation_id = ?context.sync_operation_id,
          client_kind = ?context.client_kind,
          payload_bytes = incoming_payload.len(),
          error = %error,
          "organizer.ingress_merge_failed"
        );
        AuthError::InvalidYjsUpdate
      })?
    };
    let retired_keys = Self::permanently_deleted_organizer_keys_in_tx(tx, workspace_id).await?;
    if !retired_keys.is_empty() {
      match myoxus_application::organizer::remove_document_links(
        &after_payload,
        workspace_id,
        workspace_id,
        &retired_keys,
      ) {
        Ok(removal) if !removal.update.is_empty() => {
          after_payload = yjs::merge_updates(vec![after_payload, removal.update]).map_err(|error| {
            tracing::error!(
              %workspace_id,
              %doc_id,
              write_source = context.write_source,
              error = %error,
              "organizer.ingress_retirement_normalize_failed"
            );
            AuthError::Storage("failed to normalize organizer update".into())
          })?;
        }
        Ok(_) => {}
        Err(error) => {
          tracing::warn!(
            %workspace_id,
            %doc_id,
            write_source = context.write_source,
            error_kind = error.diagnostic_kind(),
            error = %error,
            "organizer.ingress_retirement_scan_failed"
          );
        }
      }
    }
    match myoxus_application::organizer::detect_introduced_duplicate_links(workspace_id, before_payload, &after_payload)
    {
      Ok(None) => Ok(after_payload),
      Ok(Some(duplicate)) => {
        tracing::warn!(
          %workspace_id,
          %doc_id,
          write_source = context.write_source,
          actor_user_id = ?context.actor_user_id,
          sync_operation_id = ?context.sync_operation_id,
          client_kind = ?context.client_kind,
          payload_bytes = incoming_payload.len(),
          error_kind = "duplicate_resource",
          link_type = duplicate.link_type.as_str(),
          target_workspace_id = %duplicate.target_workspace_id,
          target_id = %duplicate.target_id,
          entry_ids = ?duplicate.entry_ids,
          parent_ids = ?duplicate.parent_ids,
          "organizer.duplicate_link_rejected"
        );
        Err(AuthError::InvalidInput(duplicate.error_message()))
      }
      Err(myoxus_application::organizer::OrganizerError::Decode) => {
        tracing::warn!(
          %workspace_id,
          %doc_id,
          write_source = context.write_source,
          actor_user_id = ?context.actor_user_id,
          sync_operation_id = ?context.sync_operation_id,
          client_kind = ?context.client_kind,
          payload_bytes = incoming_payload.len(),
          "organizer.ingress_decode_failed"
        );
        Err(AuthError::InvalidYjsUpdate)
      }
      Err(error) => {
        tracing::error!(
          %workspace_id,
          %doc_id,
          write_source = context.write_source,
          actor_user_id = ?context.actor_user_id,
          sync_operation_id = ?context.sync_operation_id,
          client_kind = ?context.client_kind,
          error_kind = error.diagnostic_kind(),
          diagnostic = %error.diagnostic_summary(workspace_id),
          "organizer.ingress_validation_failed"
        );
        Err(AuthError::Storage(error.diagnostic_summary(workspace_id)))
      }
    }
  }

  #[instrument(skip_all)]
  async fn push_update_with_project_placement(
    &self,
    update: DocUpdateWrite,
    ack: Option<myoxus_application::workspace::ProjectPlacementAck>,
  ) -> AuthResult<DocUpdatePersistenceResult> {
    use myoxus_application::doc::DocSpaceKind;

    let mut update = update;
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    if let Some(ack) = &ack {
      let contextual = ack.operation == myoxus_application::workspace::StarterOperation::PrepareDocuments
        || matches!(
          ack.admission,
          myoxus_application::workspace::StarterDocumentAdmission::WorkspaceSetup
        );
      if contextual != ack.automation_effect.is_some() {
        return Err(AuthError::InvalidInput(
          "context placement requires its native execution fence".into(),
        ));
      }
    }
    if let Some((ack, fence)) = ack
      .as_ref()
      .and_then(|ack| ack.automation_effect.as_ref().map(|fence| (ack, fence)))
    {
      let stage = Self::context_placement_stage(&mut tx, fence, &ack.stage).await?;
      crate::workflow_runtime::effects::lock_context_receipt_effect(
        &mut tx,
        fence,
        &stage,
        ack.actor_id,
        ack.workspace_id,
        ack.request_id,
        &ack.fingerprint,
        None,
      )
      .await
      .map_err(|error| AuthError::Storage(error.to_string()))?;
    }
    let mut project = if let Some(ack) = &ack {
      use myoxus_application::workspace::*;
      let expected_key = format!("db${}$folders", ack.workspace_id);
      if update.workspace_id != ack.workspace_id
        || update.actor_user_id != Some(ack.actor_id)
        || !matches!(&update.target, DocWriteTarget::External(key) if key.as_str() == expected_key)
        || !matches!(update.space_kind, DocSpaceKind::Workspace)
      {
        return Err(AuthError::InvalidInput("invalid Project placement target".into()));
      }
      crate::workspace::SqlxWorkspaceStore::project_authority(
        &mut tx,
        ack.actor_id,
        ack.workspace_id,
        myoxus_domain::permission::WorkspaceAction::CreateDoc,
      )
      .await?;
      if ack.automation_effect.is_none() {
        crate::workspace::SqlxWorkspaceStore::project_request_lock(
          &mut tx,
          ack.actor_id,
          ack.operation,
          ack.request_id,
        )
        .await?;
      }
      let receipt = crate::workspace::SqlxWorkspaceStore::document_receipt(
        &mut tx,
        ack.actor_id,
        ack.operation,
        ack.workspace_id,
        ack.request_id,
        Some(&ack.fingerprint),
      )
      .await
      .map_err(|error| match error {
        ProjectStarterError::Auth(error) => error,
        _ => AuthError::InvalidInput("accepted Project request changed".into()),
      })?
      .ok_or_else(|| AuthError::InvalidInput("accepted Project request unavailable".into()))?;
      let valid_stage = match &ack.stage {
        ProjectPlacementStage::Folder => !receipt.progress.folder_ready,
        ProjectPlacementStage::NativeLink { component_id } => {
          let already:bool=sqlx::query_scalar("SELECT setup_progress->'results' ? $3 FROM workspace_starter_applications WHERE actor_id=$1 AND operation='create_workspace' AND request_id=$2")
            .bind(ack.actor_id).bind(ack.request_id).bind(component_id).fetch_one(&mut *tx).await.map_err(Self::map_db_err)?;
          receipt.progress.folder_ready
            && !already
            && matches!(&receipt.origin,StarterDocumentOrigin::WorkspaceSetup{links} if links.contains_key(component_id))
        }
        ProjectPlacementStage::Document { component_id } => {
          receipt.progress.folder_ready
            && receipt
              .progress
              .documents
              .get(component_id)
              .is_some_and(|result| !result.placed)
        }
        ProjectPlacementStage::CompleteDocuments => {
          matches!(&receipt.origin, StarterDocumentOrigin::TaskContainer(_))
            && receipt.progress.folder_ready
            && receipt.ids.iter().all(|ids| {
              receipt
                .progress
                .documents
                .get(&ids.component_id)
                .is_some_and(|doc| doc.placed)
            })
        }
        ProjectPlacementStage::Project => {
          matches!(&receipt.origin, StarterDocumentOrigin::Project { .. })
            && receipt.progress.folder_ready
            && receipt.ids.iter().all(|ids| {
              receipt
                .progress
                .documents
                .get(&ids.component_id)
                .is_some_and(|result| result.placed)
            })
        }
      };
      if receipt.state != ProjectStarterState::Accepted
        || (matches!(&receipt.origin, StarterDocumentOrigin::Project { .. }) && !receipt.progress.project_created)
        || receipt.progress.placement_complete
        || !valid_stage
      {
        return Err(AuthError::InvalidInput("Project placement frontier changed".into()));
      }
      crate::workspace::SqlxWorkspaceStore::document_admission_fence(&mut tx, &receipt, &ack.admission).await?;
      if matches!(&receipt.origin, StarterDocumentOrigin::TaskContainer(_))
        && receipt
          .ids
          .iter()
          .any(|ids| !receipt.progress.documents.contains_key(&ids.component_id))
      {
        crate::workspace::SqlxWorkspaceStore::document_people(&mut tx, &receipt).await?;
      }
      Some(receipt)
    } else {
      None
    };
    let ws_id = match update.space_kind {
      DocSpaceKind::Workspace => update.workspace_id,
      DocSpaceKind::Userspace => Self::personal_storage_workspace(&mut tx, update.workspace_id).await?,
    };

    let (requested_internal_id, external_id) = match &update.target {
      DocWriteTarget::Internal(doc_id) => (*doc_id, doc_id.to_string()),
      DocWriteTarget::External(document_key) => (Uuid::new_v4(), document_key.as_str().to_string()),
    };
    // Resolution, optional materialization, and the first update must be one
    // transaction. The advisory lock serializes concurrent first writers for
    // the same workspace-local key; without it, both could observe no row and
    // split document identity from update persistence.
    let lock_key = match update.space_kind {
      DocSpaceKind::Workspace => workspace_document_first_create_lock_key(ws_id, &external_id),
      DocSpaceKind::Userspace => format!("doc-first-create:userspace:{}:{external_id}", update.workspace_id),
    };
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1)::bigint)")
      .bind(lock_key)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;

    let existing_doc_id = match (&update.target, &update.space_kind) {
      (DocWriteTarget::Internal(doc_id), DocSpaceKind::Workspace) => {
        sqlx::query_scalar::<_, Uuid>("SELECT id FROM docs WHERE workspace_id = $1 AND id = $2")
          .bind(update.workspace_id)
          .bind(doc_id)
          .fetch_optional(&mut *tx)
          .await
      }
      (DocWriteTarget::Internal(doc_id), DocSpaceKind::Userspace) => {
        sqlx::query_scalar::<_, Uuid>("SELECT id FROM docs WHERE userspace_owner_id = $1 AND id = $2")
          .bind(update.workspace_id)
          .bind(doc_id)
          .fetch_optional(&mut *tx)
          .await
      }
      (DocWriteTarget::External(_), DocSpaceKind::Workspace) => {
        sqlx::query_scalar::<_, Uuid>("SELECT id FROM docs WHERE workspace_id = $1 AND external_id = $2")
          .bind(update.workspace_id)
          .bind(&external_id)
          .fetch_optional(&mut *tx)
          .await
      }
      (DocWriteTarget::External(_), DocSpaceKind::Userspace) => {
        sqlx::query_scalar::<_, Uuid>("SELECT id FROM docs WHERE userspace_owner_id = $1 AND external_id = $2")
          .bind(update.workspace_id)
          .bind(&external_id)
          .fetch_optional(&mut *tx)
          .await
      }
    }
    .map_err(Self::map_db_err)?;
    if existing_doc_id.is_none()
      && matches!(&update.target, DocWriteTarget::External(_))
      && matches!(update.space_kind, DocSpaceKind::Workspace)
    {
      // A browser may still flush an update through its old workspace socket
      // after an atomic Move. The durable redirect is the source tombstone for
      // opaque client keys; accepting that write would recreate a second
      // document in the source workspace under a fresh internal UUID.
      let moved_from_source: bool = sqlx::query_scalar(
        "SELECT EXISTS(
           SELECT 1 FROM workspace_content_operation_redirects
           WHERE source_workspace_id = $1
             AND source_kind = 'document'
             AND source_id = $2
         )",
      )
      .bind(ws_id)
      .bind(&external_id)
      .fetch_one(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
      if moved_from_source {
        return Err(AuthError::NotFound("document".to_string()));
      }
    }
    if existing_doc_id.is_none() && matches!(&update.target, DocWriteTarget::Internal(_)) {
      // Internal UUIDs are global document identities. A missing row in the
      // requested space may be a legitimate first push, but an identity that
      // already belongs to another space must never be rematerialized. This
      // also closes the stale-source write path after a document Move.
      let identity_exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM docs WHERE id = $1)")
        .bind(requested_internal_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
      if identity_exists {
        return Err(AuthError::NotFound("document".to_string()));
      }
    }
    let auto_created_doc = existing_doc_id.is_none();
    let doc_id = existing_doc_id.unwrap_or(requested_internal_id);
    let mut is_organizer = external_id == format!("db${ws_id}$folders");

    let (mut registration_request, mut prior_registration) = if matches!(update.space_kind, DocSpaceKind::Workspace)
      && matches!(&update.target, DocWriteTarget::External(_))
      && doc_id != ws_id
    {
      Self::registration_request(&mut tx, ws_id, &external_id, existing_doc_id).await?
    } else {
      (Default::default(), None)
    };
    let mut registration_needed = !matches!(
      registration_request,
      yjs::page_registration::PageRegistrationRequest::None
    );

    // Determine the bounded set of projection locks before taking any
    // document lock. A body-only leaf update therefore keeps its single leaf
    // lock, while a title change or stale root title adds only the affected
    // root/leaf identities.
    let mut locked_docs = BTreeSet::from([doc_id]);
    if let Some(receipt) = &project {
      locked_docs.insert(ws_id);
      locked_docs.extend(receipt.progress.documents.values().map(|document| document.doc_id));
    }
    let mut pre_lock_revision: Option<(Option<i64>, Option<i64>)> = None;
    let mut preloaded_root_state: Option<Vec<u8>> = None;
    let mut pre_lock_yjs_summary: Option<super::TitleLockYjsSummary> = None;
    if matches!(update.space_kind, DocSpaceKind::Workspace) {
      let resolution =
        Self::title_projection_lock_candidates_with_state_in_tx(&mut tx, ws_id, doc_id, &update.payload).await?;
      locked_docs.extend(resolution.candidates);
      pre_lock_revision = Some(resolution.revision);
      preloaded_root_state = resolution.projected_root;
      pre_lock_yjs_summary = resolution.yjs_summary;
    }
    if registration_needed && doc_id != ws_id {
      locked_docs.insert(ws_id);
    }
    for locked_doc_id in locked_docs.iter().copied() {
      sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1)::bigint)")
        .bind(workspace_document_lock_key(update.workspace_id, locked_doc_id))
        .execute(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
    }
    if let Some(receipt) = &project {
      // The complete root/result/Organizer advisory set above is acquired in
      // native lifecycle order before live identity and blocked-state checks.
      for result in receipt.progress.documents.values() {
        let row = sqlx::query("SELECT external_id FROM docs WHERE id=$1 AND workspace_id=$2 AND deleted_at IS NULL AND blocked=FALSE AND NOT is_workspace_root FOR SHARE")
          .bind(result.doc_id).bind(ws_id).fetch_optional(&mut *tx).await.map_err(Self::map_db_err)?;
        if !row.is_some_and(|row| row.get::<String, _>("external_id") == result.external_id) {
          return Err(AuthError::InvalidInput(
            "acknowledged Project document unavailable".into(),
          ));
        }
      }
    }
    if auto_created_doc
      && matches!(update.space_kind, DocSpaceKind::Workspace)
      && matches!(&update.target, DocWriteTarget::Internal(_))
    {
      let retired: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM page_registration_evidence WHERE workspace_id = $1 AND doc_id = $2)",
      )
      .bind(ws_id)
      .bind(doc_id)
      .fetch_one(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
      if retired {
        return Err(AuthError::NotFound("document".into()));
      }
    }
    if update.word_doc_write_mode == WordDocWriteMode::CommentAnchor
      && (auto_created_doc
        || !matches!(update.space_kind, DocSpaceKind::Workspace)
        || !matches!(&update.target, DocWriteTarget::Internal(_)))
    {
      return Err(AuthError::InvalidInput(
        "CommentAnchor writes require an existing workspace WordDocument internal target".into(),
      ));
    }

    let mut word_doc_flags: Option<myoxus_domain::word_doc::WordDocProtectedFlags> = None;
    let mut preloaded_current_doc: Option<Vec<u8>> = None;

    if !auto_created_doc && matches!(update.space_kind, DocSpaceKind::Workspace) {
      // Revalidate ownership after the canonical document lock. A Move may
      // have committed after target resolution but before this write reached
      // persistence; row locking makes that race end as a missing source
      // document instead of appending an update under the old workspace.
      is_organizer = sqlx::query_scalar::<_, bool>(
        "SELECT COALESCE(external_id = $3, FALSE) FROM docs
         WHERE id = $1 AND workspace_id = $2 AND deleted_at IS NULL
         FOR UPDATE",
      )
      .bind(doc_id)
      .bind(ws_id)
      .bind(format!("db${ws_id}$folders"))
      .fetch_optional(&mut *tx)
      .await
      .map_err(Self::map_db_err)?
      .ok_or_else(|| AuthError::NotFound("document".to_string()))?;

      Self::require_yjs_sync_leaf_in_tx(&mut tx, doc_id).await?;

      word_doc_flags = sqlx::query_scalar::<_, serde_json::Value>(
        "SELECT protected_flags FROM document_word_docs WHERE doc_id = $1 FOR UPDATE",
      )
      .bind(doc_id)
      .fetch_optional(&mut *tx)
      .await
      .map_err(Self::map_db_err)?
      .map(serde_json::from_value)
      .transpose()
      .map_err(|_| AuthError::Storage("invalid word document protection flags".into()))?;

      if update.word_doc_write_mode == WordDocWriteMode::CommentAnchor && word_doc_flags.is_none() {
        return Err(AuthError::InvalidInput(
          "CommentAnchor writes require an existing workspace WordDocument".into(),
        ));
      }
      if let Some(flags) = &word_doc_flags {
        match update.word_doc_write_mode {
          WordDocWriteMode::BodyMutate if flags.blocks_body_mutate() => {
            return Err(AuthError::InvalidInput("WORD_DOC_PROTECTED_READ_ONLY".into()));
          }
          WordDocWriteMode::CommentAnchor if !flags.allows_comment_anchor() => {
            return Err(AuthError::InvalidInput("WORD_DOC_PROTECTED_READ_ONLY".into()));
          }
          _ => {}
        }
      }
      // State may have advanced between the unlocked candidate read and the
      // canonical locks. Check the target document's sequence first: if Yjs
      // state is unchanged, revalidate against fresh SQL rows using the
      // already-parsed Yjs summary (avoiding a second full load/merge); if Yjs
      // advanced concurrently, fall back to a full candidate reload.
      let post_lock_revision = Self::current_doc_revision_in_tx(&mut tx, ws_id, doc_id).await?;
      let required = if pre_lock_revision == Some(post_lock_revision) {
        match pre_lock_yjs_summary.as_ref() {
          Some(summary) => Self::title_lock_candidates_from_sql_in_tx(&mut tx, ws_id, doc_id, summary).await?,
          None => BTreeSet::new(),
        }
      } else {
        let refreshed =
          Self::title_projection_lock_candidates_with_state_in_tx(&mut tx, ws_id, doc_id, &update.payload).await?;
        preloaded_root_state = refreshed.projected_root;
        refreshed.candidates
      };
      if !required.is_subset(&locked_docs) {
        tx.rollback().await.map_err(Self::map_db_err)?;
        return Box::pin(self.push_update_with_project_placement(update, ack)).await;
      }
    }

    if doc_id == ws_id
      && matches!(update.space_kind, DocSpaceKind::Workspace)
      && matches!(&update.target, DocWriteTarget::External(_))
    {
      // Refresh after both advisory and SQL row locks: first registration,
      // deletion or Move may have committed while this delivery was waiting.
      (registration_request, prior_registration) =
        Self::registration_request(&mut tx, ws_id, &external_id, existing_doc_id).await?;
      registration_needed = !matches!(
        registration_request,
        yjs::page_registration::PageRegistrationRequest::None
      );
    }

    if !auto_created_doc && matches!(update.space_kind, DocSpaceKind::Workspace) {
      // Line 604 already locked `docs(id = doc_id) FOR UPDATE` in this tx.
      crate::document_metadata::reject_guide_content_write_locked(&mut tx, doc_id).await?;
    }
    if let Some(expected_rev) = update.expected_revision.as_deref() {
      let current = if auto_created_doc {
        Vec::new()
      } else {
        Self::load_full_doc_in_tx(&mut tx, ws_id, doc_id).await?
      };
      let current_revision = canonical_yjs_revision(&current)
        .map_err(|_| AuthError::Storage("persisted Yjs state is invalid".to_string()))?;
      if current_revision != expected_rev {
        return Err(AuthError::InvalidInput(format!(
          "MIX_DOCUMENT_MUTATION_CONFLICT: expected revision {expected_rev}, current revision {current_revision}"
        )));
      }
      preloaded_current_doc = Some(current);
    }

    let mut preloaded_organizer_before: Option<Vec<u8>> = None;
    if let Some(ack) = &ack {
      let current = Self::load_full_doc_in_tx(&mut tx, ws_id, doc_id).await?;
      let snapshot = myoxus_application::organizer::OrganizerSnapshot::from_update(ws_id, &current)
        .map_err(|_| AuthError::Storage("invalid canonical Organizer".into()))?;
      if snapshot.content_revision() != ack.organizer_revision {
        return Err(AuthError::InvalidInput("Project Organizer revision changed".into()));
      }
      preloaded_organizer_before = Some(current);
    }
    let validated_external_update = match &update.target {
      DocWriteTarget::External(_) => Some(
        update
          .validated_external_update
          .take()
          .ok_or(AuthError::InvalidYjsUpdate)?,
      ),
      DocWriteTarget::Internal(_) => {
        if update.validated_external_update.is_some() {
          return Err(AuthError::Storage(
            "internal document update carried external validation state".to_string(),
          ));
        }
        None
      }
    };
    let payload_sha256 = validated_external_update
      .as_ref()
      .map(|_| Sha256::digest(&update.payload).to_vec());

    if let Some(digest) = payload_sha256.as_deref()
      && !auto_created_doc
    {
      let exact_replay: bool = sqlx::query_scalar(
        "SELECT EXISTS(
           SELECT 1 FROM doc_updates WHERE doc_id = $1 AND payload_sha256 = $2
         )",
      )
      .bind(doc_id)
      .bind(digest)
      .fetch_one(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
      if exact_replay {
        trace!(
          workspace_id = %update.workspace_id,
          %doc_id,
          sync_operation_id = ?update.sync_operation_id,
          outcome = DocUpdatePersistenceOutcome::ExactReplay.as_str(),
          "document update classified without persistence"
        );
        if let (Some(ack), Some(receipt)) = (&ack, project.as_mut()) {
          Self::acknowledge_project_placement(&mut tx, doc_id, ack, receipt).await?;
        }
        tx.commit().await.map_err(Self::map_db_err)?;
        return Ok(DocUpdatePersistenceResult {
          doc_id,
          auto_created_doc: false,
          outcome: DocUpdatePersistenceOutcome::ExactReplay,
          page_registration: prior_registration,
        });
      }
    }

    // External replay classification is completed before provenance audit
    // writes. A CRDT no-op on an existing document therefore has no durable
    // side effects. The first accepted push still materializes an unknown key,
    // including the protocol's empty `[0, 0]` bootstrap update.
    let mut registration_projection = Default::default();
    let is_external_write = validated_external_update.is_some();
    let next_state_vector = if let Some(validated) = validated_external_update {
      let (decoded, max_materialization_bytes) = validated.into_parts();
      let current_state_vector = if auto_created_doc {
        Some(yjs::empty_state_vector_v1())
      } else {
        sqlx::query_scalar::<_, Option<Vec<u8>>>("SELECT sync_state_vector_v1 FROM docs WHERE id = $1")
          .bind(doc_id)
          .fetch_one(&mut *tx)
          .await
          .map_err(Self::map_db_err)?
      };
      let classified = Self::classify_external_candidate(
        &mut tx,
        ws_id,
        doc_id,
        decoded,
        current_state_vector,
        max_materialization_bytes,
        registration_request,
      )
      .await?;
      if classified.is_crdt_noop && !auto_created_doc {
        let page_registration = if registration_needed {
          Self::finish_page_registration(
            &mut tx,
            ws_id,
            doc_id,
            &external_id,
            update.actor_user_id,
            prior_registration,
            classified.registration,
            classified.state_vector.is_some(),
          )
          .await?
        } else {
          prior_registration
        };
        trace!(
          workspace_id = %update.workspace_id,
          %doc_id,
          sync_operation_id = ?update.sync_operation_id,
          outcome = DocUpdatePersistenceOutcome::CrdtNoop.as_str(),
          "document update classified without persistence"
        );
        if let (Some(ack), Some(receipt)) = (&ack, project.as_mut()) {
          Self::acknowledge_project_placement(&mut tx, doc_id, ack, receipt).await?;
        }
        tx.commit().await.map_err(Self::map_db_err)?;
        return Ok(DocUpdatePersistenceResult {
          doc_id,
          auto_created_doc: false,
          outcome: DocUpdatePersistenceOutcome::CrdtNoop,
          page_registration,
        });
      }
      registration_projection = classified.registration;
      classified.state_vector
    } else {
      // Internal server-authored updates do not cross the external decoder.
      // Invalidate the acceleration value atomically so the next external
      // write reconstructs it from snapshot and tail.
      None
    };

    if let Some(flags) = &word_doc_flags {
      let current_bytes = match preloaded_current_doc.take() {
        Some(bytes) => bytes,
        None => Self::load_full_doc_in_tx(&mut tx, ws_id, doc_id).await?,
      };
      if !is_external_write && (update.payload.is_empty() || word_doc_delta_is_noop(&current_bytes, &update.payload)?) {
        if let (Some(ack), Some(receipt)) = (&ack, project.as_mut()) {
          Self::acknowledge_project_placement(&mut tx, doc_id, ack, receipt).await?;
        }
        tx.commit().await.map_err(Self::map_db_err)?;
        return Ok(DocUpdatePersistenceResult {
          doc_id,
          auto_created_doc: false,
          outcome: DocUpdatePersistenceOutcome::CrdtNoop,
          page_registration: prior_registration,
        });
      }
      yjs::word_doc_guard::validate_word_doc_update(
        &current_bytes,
        &update.payload,
        matches!(update.word_doc_write_mode, WordDocWriteMode::CommentAnchor),
      )
      .map_err(map_word_doc_guard_error)?;
      if flags.requires_tracked_changes() && matches!(update.word_doc_write_mode, WordDocWriteMode::BodyMutate) {
        enforce_word_doc_tracked_changes(&current_bytes, &update.payload)?;
      }
    }

    let organizer_after_payload = if is_organizer && matches!(update.space_kind, DocSpaceKind::Workspace) {
      let before_payload = match preloaded_organizer_before {
        Some(before) => before,
        None if auto_created_doc => Vec::new(),
        None => Self::load_full_doc_in_tx(&mut tx, ws_id, doc_id).await?,
      };
      Some(
        Self::check_organizer_duplicates_in_tx(
          &mut tx,
          ws_id,
          doc_id,
          &before_payload,
          &update.payload,
          OrganizerIngressContext {
            write_source: if is_external_write {
              "external_crdt"
            } else {
              "internal_server"
            },
            actor_user_id: update.actor_user_id,
            sync_operation_id: update.sync_operation_id,
            client_kind: update.connection_context.as_ref().map(|ctx| ctx.client_kind.as_str()),
          },
        )
        .await?,
      )
    } else {
      None
    };

    let received_at_server = chrono::Utc::now();
    let (effective_client_format, effective_client_capabilities, effective_initial_provenance) = match update.space_kind
    {
      DocSpaceKind::Workspace => (
        update.client_format.as_deref(),
        update.client_capabilities.as_deref(),
        update.initial_provenance.as_ref(),
      ),
      DocSpaceKind::Userspace => (None, None, None),
    };
    let mut resolved = resolve_initial_document_provenance(
      ws_id,
      doc_id,
      update.actor_user_id,
      InitialDocumentProvenanceSource::ClientSync,
      effective_client_format,
      effective_client_capabilities,
      effective_initial_provenance,
      received_at_server,
    );
    let accepted_client_instance = resolved
      .normalized_provenance
      .get("clientInstanceId")
      .and_then(serde_json::Value::as_str)
      .map(str::to_owned);
    if let serde_json::Value::Object(fields) = &mut resolved.normalized_provenance {
      fields.insert(
        "connectionClientKind".to_string(),
        update
          .connection_context
          .as_ref()
          .map(|context| serde_json::Value::String(context.client_kind.as_str().to_string()))
          .unwrap_or(serde_json::Value::Null),
      );
    }
    let resolved_provenance_mode = match resolved.provenance_mode {
      myoxus_application::doc::ResolvedInitialDocumentProvenanceMode::ServerObservedFirstSync => {
        "server_observed_first_sync"
      }
      myoxus_application::doc::ResolvedInitialDocumentProvenanceMode::OfflineSync => "offline_sync",
      myoxus_application::doc::ResolvedInitialDocumentProvenanceMode::ExplicitImport => "explicit_import",
    };

    if auto_created_doc {
      if matches!(update.space_kind, DocSpaceKind::Workspace) && registration::normal_page(ws_id, &external_id) {
        info!(%ws_id, %doc_id, outcome = "first_leaf", "page registration received content");
      }
      // `docs` rows are content/ownership facts. Workspace documents and
      // userspace documents intentionally materialize through different owner
      // columns; visible page order/parentage for workspace pages is projected
      // from the workspace root Yjs `meta.pages`, not inferred from a Git-Sync
      // binding or from the raw presence of this row.
      match update.space_kind {
        DocSpaceKind::Workspace => {
          sqlx::query(
            r#"INSERT INTO docs (
                 id, workspace_id, external_id, is_workspace_root, created_by, updated_by, created_at, updated_at
               )
               VALUES ($1, $2, $3, $4, $5, $6, $7, $8)"#,
          )
          .bind(doc_id)
          .bind(update.workspace_id)
          .bind(&external_id)
          .bind(doc_id == ws_id)
          .bind(resolved.applied_created_by)
          .bind(resolved.applied_updated_by)
          .bind(resolved.applied_created_at)
          .bind(resolved.applied_updated_at)
          .execute(&mut *tx)
          .await
          .map_err(Self::map_db_err)?;
        }
        DocSpaceKind::Userspace => {
          sqlx::query(
            r#"INSERT INTO docs (
                 id, userspace_owner_id, external_id, created_by, updated_by, created_at, updated_at
               )
               VALUES ($1, $2, $3, $4, $5, $6, $7)"#,
          )
          .bind(doc_id)
          .bind(update.workspace_id)
          .bind(&external_id)
          .bind(resolved.applied_created_by)
          .bind(resolved.applied_updated_by)
          .bind(resolved.applied_created_at)
          .bind(resolved.applied_updated_at)
          .execute(&mut *tx)
          .await
          .map_err(Self::map_db_err)?;
        }
      }

      let raw_provenance = serde_json::to_value(&update.initial_provenance).unwrap_or(serde_json::Value::Null);
      sqlx::query(
        r#"INSERT INTO document_initial_sync_audit (
             doc_id, workspace_id, actor_user_id, client_instance_id, source_property_doc_revision,
             idempotency_key, provenance_mode, received_at_server, resolution_kind, decision_code,
             raw_provenance, normalized_provenance, applied_created_at, applied_updated_at,
             applied_created_by, applied_updated_by, rejected_fields
           )
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8,'created',$9,$10,$11,$12,$13,$14,$15,$16)"#,
      )
      .bind(doc_id)
      .bind(ws_id)
      .bind(update.actor_user_id)
      .bind(accepted_client_instance.as_deref())
      .bind(
        update
          .initial_provenance
          .as_ref()
          .and_then(|p| p.source_property_doc_revision.as_deref()),
      )
      .bind(&resolved.idempotency_key)
      .bind(resolved_provenance_mode)
      .bind(resolved.received_at_server)
      .bind(&resolved.decision_code)
      .bind(raw_provenance)
      .bind(&resolved.normalized_provenance)
      .bind(resolved.applied_created_at)
      .bind(resolved.applied_updated_at)
      .bind(resolved.applied_created_by)
      .bind(resolved.applied_updated_by)
      .bind(&resolved.rejected_fields)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
    } else {
      if let Some(provenance) = &update.initial_provenance {
        let raw_provenance = serde_json::to_value(provenance).unwrap_or(serde_json::Value::Null);
        let mut normalized_provenance = resolved.normalized_provenance.clone();
        if let serde_json::Value::Object(fields) = &mut normalized_provenance {
          fields.insert("existingDocument".to_string(), serde_json::Value::Bool(true));
        }
        sqlx::query(
          r#"INSERT INTO document_initial_sync_audit (
               doc_id, workspace_id, actor_user_id, client_instance_id, source_property_doc_revision,
               idempotency_key, provenance_mode, received_at_server, resolution_kind, decision_code,
               raw_provenance, normalized_provenance, rejected_fields
             )
             VALUES ($1,$2,$3,$4,$5,$6,$7,now(),'ignored_existing_document','document_already_exists',$8,$9,$10)
             ON CONFLICT (doc_id, idempotency_key) DO NOTHING"#,
        )
        .bind(doc_id)
        .bind(ws_id)
        .bind(update.actor_user_id)
        .bind(accepted_client_instance.as_deref())
        .bind(provenance.source_property_doc_revision.as_deref())
        .bind(&resolved.idempotency_key)
        .bind(resolved_provenance_mode)
        .bind(raw_provenance.clone())
        .bind(normalized_provenance)
        .bind(&resolved.rejected_fields)
        .execute(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
      }
    }

    let row = sqlx::query(
      r#"
      INSERT INTO doc_updates (doc_id, workspace_id, payload, sequence, payload_sha256)
      VALUES ($1, $2, $3,
        GREATEST(
          COALESCE((SELECT MAX(sequence) FROM doc_updates WHERE doc_id = $1 AND (workspace_id = $2 OR $5)), 0),
          COALESCE((SELECT last_sequence FROM doc_snapshots WHERE doc_id = $1 AND (workspace_id = $2 OR $5)), 0)
        ) + 1,
        $4
      )
      RETURNING sequence
      "#,
    )
    .bind(doc_id)
    .bind(ws_id)
    .bind(&update.payload)
    .bind(payload_sha256.as_deref())
    // Private identity, locks and sequence are owner-scoped even when its
    // physical workspace changes; a durable ACK must stay above the snapshot.
    .bind(matches!(update.space_kind, DocSpaceKind::Userspace))
    .fetch_one(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    let assigned_sequence: i64 = row.get("sequence");
    sqlx::query("UPDATE docs SET sync_state_vector_v1 = $2 WHERE id = $1")
      .bind(doc_id)
      .bind(next_state_vector.as_deref())
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
    if word_doc_flags.is_some() {
      sqlx::query("UPDATE document_word_docs SET edited = true, updated_at = now() WHERE doc_id = $1")
        .bind(doc_id)
        .execute(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
    }
    crate::document_metadata::PgDocumentMetadataRepository::mark_named_version_dirty_in_tx(&mut tx, doc_id)
      .await
      .map_err(|error| AuthError::Storage(error.to_string()))?;
    if matches!(update.space_kind, DocSpaceKind::Workspace) {
      let eligible = Self::mark_edit_capture_dirty_in_tx(&mut tx, ws_id, doc_id, assigned_sequence).await?;
      // Only authenticated normal sync edits enter the business window.
      // Registration and replay/no-op returns precede this persisted path;
      // internal maintenance/import writes retain their separate authority.
      if eligible
        && !auto_created_doc
        && !registration_needed
        && matches!(&update.target, DocWriteTarget::External(_))
        && let Some(actor) = update.actor_user_id
      {
        crate::notification::document_change::accumulate_in_tx(
          &mut tx,
          ws_id,
          doc_id,
          actor,
          assigned_sequence,
          chrono::Utc::now(),
        )
        .await
        .map_err(Self::map_db_err)?;
      }
    }
    let page_registration = if registration_needed {
      Self::finish_page_registration(
        &mut tx,
        ws_id,
        doc_id,
        &external_id,
        update.actor_user_id,
        prior_registration,
        registration_projection,
        next_state_vector.is_some(),
      )
      .await?
    } else {
      prior_registration
    };
    if matches!(update.space_kind, DocSpaceKind::Workspace) {
      let accepted = PageLifecycleDelta {
        doc_id,
        sequence: assigned_sequence,
        delta: update.payload.clone(),
      };
      let mut broadcast_updates = vec![accepted];
      if is_organizer {
        // Offline deliveries can introduce previously unseen links after a
        // permanent delete. Normalize them against durable deletion evidence
        // in this same commit; absence, trash or Move are not deletion proof.
        let mut organizer_state = organizer_after_payload;
        if let Some(delta) = Self::retire_deleted_organizer_links_in_tx(&mut tx, ws_id, doc_id).await? {
          organizer_state = None;
          broadcast_updates.push(delta);
        }
        // Piggyback read-only `overviewDocId` spoof reconciliation and local
        // overview doc-link stripping onto Organizer ingress in the same commit.
        if let Some(overview_delta) = crate::workspace_overview::reconcile_organizer_overview_projection_in_tx(
          &mut tx,
          ws_id,
          doc_id,
          organizer_state,
        )
        .await?
        {
          broadcast_updates.push(overview_delta);
        }
      }
      let committed_at = chrono::Utc::now();
      if doc_id == ws_id {
        // Reuse the merged post-update root bytes when the document existed
        // before the lock check and `finish_page_registration` did not append
        // additional root lifecycle deltas in this transaction.
        let reusable_root = if registration_needed || auto_created_doc {
          None
        } else {
          preloaded_root_state
        };
        broadcast_updates
          .extend(Self::project_root_metadata_in_tx(&mut tx, ws_id, &locked_docs, committed_at, reusable_root).await?);
      } else if let Some(root_delta) =
        Self::project_leaf_title_in_tx(&mut tx, ws_id, doc_id, committed_at, locked_docs.contains(&ws_id)).await?
      {
        broadcast_updates.push(root_delta);
      }
      Self::append_workspace_doc_broadcast_outbox(
        &mut tx,
        doc_id,
        ws_id,
        update.actor_user_id,
        "doc_update",
        &broadcast_updates,
      )
      .await?;
    }
    if let (Some(ack), Some(receipt)) = (&ack, project.as_mut()) {
      Self::acknowledge_project_placement(&mut tx, doc_id, ack, receipt).await?;
    }
    tx.commit().await.map_err(Self::map_db_err)?;
    trace!(
      workspace_id = %update.workspace_id, doc_id = %doc_id, sync_operation_id = ?update.sync_operation_id,
      payload_size = update.payload.len(),
      assigned_sequence,
      "update pushed to store"
    );
    Ok(DocUpdatePersistenceResult {
      doc_id,
      auto_created_doc,
      outcome: DocUpdatePersistenceOutcome::Persisted,
      page_registration,
    })
  }
}

impl SqlxDocStore {
  async fn context_placement_stage(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    fence: &myoxus_domain::workspace_automation::AutomationEffectFence,
    expected: &myoxus_application::workspace::ProjectPlacementStage,
  ) -> AuthResult<myoxus_domain::workspace_automation::ContextDocumentWorkflowStage> {
    use myoxus_application::workspace::ProjectPlacementStage as Placement;
    use myoxus_domain::workspace_automation::{AcceptedAutomationRun, ContextDocumentWorkflowStage as Stage};
    let row=sqlx::query("SELECT r.accepted_json,a.position FROM workspace_automation_runs r JOIN workspace_automation_actions a ON a.run_id=r.id WHERE r.id=$1 AND a.id=$2")
      .bind(fence.run_id).bind(fence.action_id).fetch_one(&mut **tx).await.map_err(Self::map_db_err)?;
    let run: AcceptedAutomationRun = serde_json::from_value(row.try_get("accepted_json").map_err(Self::map_db_err)?)
      .map_err(|_| AuthError::InvalidInput("context workflow unavailable".into()))?;
    let position: i32 = row.try_get("position").map_err(Self::map_db_err)?;
    let stage = run
      .definition
      .workflow
      .and_then(|workflow| {
        usize::try_from(position)
          .ok()
          .and_then(|position| workflow.stages.get(position).cloned())
      })
      .ok_or_else(|| AuthError::InvalidInput("context workflow stage unavailable".into()))?;
    if !matches!(
      (&stage, expected),
      (Stage::Folder, Placement::Folder) | (Stage::Complete, Placement::CompleteDocuments)
    ) && !matches!((&stage,expected),(Stage::PlaceDocument{component,..},Placement::Document{component_id}) | (Stage::PlaceNativeLink{component},Placement::NativeLink{component_id}) if component==component_id)
    {
      return Err(AuthError::InvalidInput("context placement stage mismatch".into()));
    }
    Ok(stage)
  }

  async fn acknowledge_project_placement(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    organizer_id: Uuid,
    ack: &myoxus_application::workspace::ProjectPlacementAck,
    receipt: &mut myoxus_application::workspace::StarterDocumentReceipt,
  ) -> AuthResult<()> {
    let payload = Self::load_full_doc_in_tx(tx, ack.workspace_id, organizer_id).await?;
    myoxus_application::organizer::verify_document_starter_placement(&payload, receipt, &ack.stage)
      .map_err(|_| AuthError::InvalidInput("Project placement projection mismatch".into()))?;
    use myoxus_application::workspace::ProjectPlacementStage;
    match &ack.stage {
      ProjectPlacementStage::Folder => receipt.progress.folder_ready = true,
      ProjectPlacementStage::NativeLink { component_id } => {
        let myoxus_application::workspace::StarterDocumentOrigin::WorkspaceSetup { links } = &receipt.origin else {
          return Err(AuthError::InvalidInput("Workspace link receipt mismatch".into()));
        };
        let link = links
          .get(component_id)
          .ok_or_else(|| AuthError::InvalidInput("Workspace link result unavailable".into()))?;
        if let myoxus_domain::workspace_automation::WorkspaceSetupResult::Document { document_id } = &link.target {
          receipt
            .progress
            .documents
            .values_mut()
            .find(|document| document.doc_id == *document_id)
            .ok_or_else(|| AuthError::InvalidInput("Workspace document result unavailable".into()))?
            .placed = true;
        }
        let result = myoxus_domain::workspace_automation::WorkspaceSetupResult::NativeLink {
          component_id: component_id.clone(),
          entry_id: link.entry_id.clone(),
        };
        sqlx::query("UPDATE workspace_starter_applications SET setup_progress=jsonb_set(setup_progress,ARRAY['results',$3],$4,true) WHERE actor_id=$1 AND operation='create_workspace' AND request_id=$2 AND project_state='accepted'")
          .bind(ack.actor_id).bind(ack.request_id).bind(component_id).bind(serde_json::to_value(result).map_err(|error|AuthError::Storage(error.to_string()))?).execute(&mut **tx).await.map_err(Self::map_db_err)?;
      }
      ProjectPlacementStage::Document { component_id } => {
        receipt
          .progress
          .documents
          .get_mut(component_id)
          .ok_or_else(|| AuthError::InvalidInput("Project document frontier changed".into()))?
          .placed = true
      }
      ProjectPlacementStage::Project | ProjectPlacementStage::CompleteDocuments => {
        receipt.progress.placement_complete = true
      }
    }
    let state = if receipt.progress.placement_complete {
      "complete"
    } else {
      "accepted"
    };
    let result = sqlx::query("UPDATE workspace_starter_applications SET project_progress=$3,project_state=$4 WHERE actor_id=$1 AND operation=$5 AND request_id=$2 AND project_state='accepted'")
      .bind(ack.actor_id).bind(ack.request_id).bind(serde_json::to_value(&receipt.progress).map_err(|error| AuthError::Storage(error.to_string()))?).bind(state).bind(ack.operation.as_str())
      .execute(&mut **tx).await.map_err(Self::map_db_err)?;
    if result.rows_affected() != 1 {
      return Err(AuthError::InvalidInput("Project placement frontier changed".into()));
    }
    if let Some(fence) = &ack.automation_effect {
      let stage = Self::context_placement_stage(tx, fence, &ack.stage).await?;
      crate::workflow_runtime::effects::acknowledge_context_effect(tx, fence, &stage)
        .await
        .map_err(|error| AuthError::Storage(error.to_string()))?;
    }
    Ok(())
  }
}

fn map_word_doc_guard_error(error: yjs::WordDocGuardError) -> AuthError {
  match error {
    yjs::WordDocGuardError::ExceedsMaxBytes => AuthError::UpdateTooLarge {
      max_bytes: yjs::WORD_DOC_MAX_UPDATE_BYTES,
    },
    yjs::WordDocGuardError::InvalidUpdate => AuthError::InvalidYjsUpdate,
    other => AuthError::InvalidInput(other.to_string()),
  }
}

fn word_doc_strict_limits() -> DecodeLimits {
  DecodeLimits::default().with_reject_trailing_bytes(true)
}

fn new_word_utf16_doc() -> Doc {
  Doc::with_options(Options {
    offset_kind: OffsetKind::Utf16,
    ..Default::default()
  })
}

fn word_doc_delta_is_noop(current_bytes: &[u8], delta_bytes: &[u8]) -> AuthResult<bool> {
  let doc = new_word_utf16_doc();
  if !current_bytes.is_empty() {
    let base = Update::decode_v1_with_limits(current_bytes, &word_doc_strict_limits())
      .map_err(|_| AuthError::Storage("persisted word document Yjs state is invalid".into()))?;
    doc
      .transact_mut()
      .apply_update(base)
      .map_err(|_| AuthError::Storage("persisted word document Yjs state could not be applied".into()))?;
  }
  let (sv_before, encoded_before) = {
    let txn = doc.transact();
    (
      txn.state_vector(),
      txn.encode_state_as_update_v1(&StateVector::default()),
    )
  };
  let inc =
    Update::decode_v1_with_limits(delta_bytes, &word_doc_strict_limits()).map_err(|_| AuthError::InvalidYjsUpdate)?;
  {
    let mut txn = doc.transact_mut();
    txn.apply_update(inc).map_err(|_| AuthError::InvalidYjsUpdate)?;
  }
  let (sv_after, encoded_after) = {
    let txn = doc.transact();
    (
      txn.state_vector(),
      txn.encode_state_as_update_v1(&StateVector::default()),
    )
  };
  Ok(sv_after == sv_before && encoded_after == encoded_before)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct RevKindCounts {
  ins: usize,
  del: usize,
  fmt: usize,
  num: usize,
}

impl RevKindCounts {
  fn add_ins(&mut self, weight: usize) {
    self.ins = self.ins.saturating_add(weight);
  }
  fn add_del(&mut self, weight: usize) {
    self.del = self.del.saturating_add(weight);
  }
  fn add_fmt(&mut self, weight: usize) {
    self.fmt = self.fmt.saturating_add(weight);
  }
  fn add_num(&mut self, weight: usize) {
    self.num = self.num.saturating_add(weight);
  }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ParaSnapshot {
  block_id: String,
  order: String,
  props: Option<serde_json::Map<String, serde_json::Value>>,
  mark: Option<serde_json::Map<String, serde_json::Value>>,
  section: Option<serde_json::Map<String, serde_json::Value>>,
  uninserted_atoms: Vec<(String, serde_json::Value)>,
  ins_atoms_by_rev: BTreeMap<String, Vec<(String, Option<serde_json::Value>)>>,
  ins_embed_obj_ids: BTreeSet<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct TableRowSnapshot {
  order: String,
  props: Option<serde_json::Map<String, serde_json::Value>>,
  controls: Option<serde_json::Value>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct TableCellSnapshot {
  row_id: Option<String>,
  start_col_id: Option<String>,
  end_col_id: Option<String>,
  vmerge: Option<String>,
  story_id: Option<String>,
  props: Option<serde_json::Map<String, serde_json::Value>>,
  controls: Option<serde_json::Value>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct TableSnapshot {
  block_id: String,
  order: String,
  props: Option<serde_json::Map<String, serde_json::Value>>,
  controls: Option<serde_json::Value>,
  grid_cols: BTreeMap<String, serde_json::Value>,
  rows: BTreeMap<String, TableRowSnapshot>,
  cells: BTreeMap<String, TableCellSnapshot>,
}

#[derive(Clone, Debug, Default)]
struct StorySnapshot {
  kind: String,
  part_body: Option<serde_json::Value>,
  paras: Vec<ParaSnapshot>,
  tables: BTreeMap<String, TableSnapshot>,
}

#[derive(Default)]
struct TrackedChangesDocState {
  track_changes: bool,
  protection_str: Option<String>,
  protection_tuple: (
    Option<serde_json::Value>,
    Option<serde_json::Value>,
    Option<serde_json::Value>,
  ),
  other_settings: BTreeMap<String, serde_json::Value>,
  other_meta: BTreeMap<String, serde_json::Value>,
  svg_images: BTreeMap<String, serde_json::Value>,
  last_section: Option<serde_json::Map<String, serde_json::Value>>,
  styles_other: BTreeMap<String, serde_json::Value>,
  styles_list: Vec<serde_json::Map<String, serde_json::Value>>,
  revisions: BTreeMap<String, serde_json::Value>,
  objects: BTreeMap<String, serde_json::Value>,
  stories: BTreeMap<String, StorySnapshot>,
  rev_counts: HashMap<String, RevKindCounts>,
  referenced_rev_ids: BTreeSet<String>,
}

fn yrs_any_to_json(any: &Any) -> serde_json::Value {
  match any {
    Any::Null | Any::Undefined => serde_json::Value::Null,
    Any::Bool(b) => serde_json::Value::Bool(*b),
    Any::Number(n) => n
      .as_i64()
      .map(|i| serde_json::Value::Number(i.into()))
      .or_else(|| {
        n.as_f64()
          .and_then(serde_json::Number::from_f64)
          .map(serde_json::Value::Number)
      })
      .unwrap_or(serde_json::Value::Null),
    Any::BigInt(i) => serde_json::Value::Number((*i).into()),
    Any::String(s) => serde_json::Value::String(s.to_string()),
    Any::Buffer(b) => serde_json::Value::Array(b.iter().map(|byte| serde_json::Value::from(*byte)).collect()),
    Any::Array(items) => serde_json::Value::Array(items.iter().map(yrs_any_to_json).collect()),
    Any::Map(map) => {
      let mut entries: Vec<_> = map.iter().collect();
      entries.sort_by(|a, b| a.0.cmp(b.0));
      let mut obj = serde_json::Map::new();
      for (k, v) in entries {
        obj.insert(k.clone(), yrs_any_to_json(v));
      }
      serde_json::Value::Object(obj)
    }
  }
}

fn yrs_out_to_json<T: ReadTxn>(out: Out, txn: &T) -> serde_json::Value {
  match out {
    Out::Any(any) => yrs_any_to_json(&any),
    Out::YMap(map) => {
      let mut entries: Vec<_> = map.iter(txn).collect();
      entries.sort_by(|a, b| a.0.cmp(b.0));
      let mut obj = serde_json::Map::new();
      for (k, v) in entries {
        obj.insert(k.to_string(), yrs_out_to_json(v, txn));
      }
      serde_json::Value::Object(obj)
    }
    Out::YArray(arr) => serde_json::Value::Array(arr.iter(txn).map(|v| yrs_out_to_json(v, txn)).collect()),
    Out::YText(text) => serde_json::Value::Array(
      text
        .diff(txn, YChange::identity)
        .into_iter()
        .map(|chunk| {
          let attrs = chunk
            .attributes
            .map(|attrs| {
              let mut entries: Vec<_> = attrs.iter().collect();
              entries.sort_by(|a, b| a.0.cmp(b.0));
              serde_json::Value::Object(
                entries
                  .into_iter()
                  .map(|(k, v)| (k.to_string(), yrs_any_to_json(v)))
                  .collect(),
              )
            })
            .unwrap_or(serde_json::Value::Null);
          serde_json::json!({
            "insert": yrs_out_to_json(chunk.insert, txn),
            "attrs": attrs,
          })
        })
        .collect(),
    ),
    _ => serde_json::Value::Null,
  }
}

fn json_map_opt(val: serde_json::Value) -> Option<serde_json::Map<String, serde_json::Value>> {
  match val {
    serde_json::Value::Object(map) if !map.is_empty() => Some(map),
    _ => None,
  }
}

fn non_empty_str_field(map: Option<&serde_json::Map<String, serde_json::Value>>, key: &str) -> Option<String> {
  map
    .and_then(|m| m.get(key))
    .and_then(serde_json::Value::as_str)
    .filter(|s| !s.is_empty())
    .map(str::to_string)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PropChangeTuple {
  rev: String,
  old: serde_json::Map<String, serde_json::Value>,
}

fn read_prop_change_from_map(
  map: Option<&serde_json::Map<String, serde_json::Value>>,
  key: &str,
) -> Option<PropChangeTuple> {
  let obj = map.and_then(|m| m.get(key)).and_then(serde_json::Value::as_object)?;
  let rev = obj
    .get("rev")
    .and_then(serde_json::Value::as_str)
    .filter(|s| !s.is_empty())?
    .to_string();
  let old = obj
    .get("old")
    .and_then(serde_json::Value::as_object)
    .cloned()
    .unwrap_or_default();
  Some(PropChangeTuple { rev, old })
}

fn read_num_change_from_map(
  map: Option<&serde_json::Map<String, serde_json::Value>>,
) -> Option<(String, Option<String>)> {
  let obj = map
    .and_then(|m| m.get("numChange"))
    .and_then(serde_json::Value::as_object)?;
  let rev = obj
    .get("rev")
    .and_then(serde_json::Value::as_str)
    .filter(|s| !s.is_empty())?
    .to_string();
  let original = obj
    .get("original")
    .and_then(serde_json::Value::as_str)
    .map(str::to_string);
  Some((rev, original))
}

fn formatting_only_map(
  map: Option<&serde_json::Map<String, serde_json::Value>>,
  excluded: &[&str],
) -> serde_json::Map<String, serde_json::Value> {
  let mut out = serde_json::Map::new();
  let Some(map) = map else {
    return out;
  };
  for (k, v) in map {
    if excluded.contains(&k.as_str()) || v.is_null() {
      continue;
    }
    out.insert(k.clone(), v.clone());
  }
  out
}

fn count_prop_map_revisions(
  map: Option<&serde_json::Map<String, serde_json::Value>>,
  has_ins: bool,
  has_del: bool,
  has_num_change: bool,
  weight: usize,
  state: &mut TrackedChangesDocState,
) {
  if has_ins && let Some(rev) = non_empty_str_field(map, "ins") {
    state.referenced_rev_ids.insert(rev.clone());
    state.rev_counts.entry(rev).or_default().add_ins(weight);
  }
  if has_del && let Some(rev) = non_empty_str_field(map, "del") {
    state.referenced_rev_ids.insert(rev.clone());
    state.rev_counts.entry(rev).or_default().add_del(weight);
  }
  if let Some(fmt) = read_prop_change_from_map(map, "fmtChange") {
    state.referenced_rev_ids.insert(fmt.rev.clone());
    state.rev_counts.entry(fmt.rev).or_default().add_fmt(weight);
  }
  if has_num_change && let Some((rev, _)) = read_num_change_from_map(map) {
    state.referenced_rev_ids.insert(rev.clone());
    state.rev_counts.entry(rev).or_default().add_num(weight);
  }
}

fn canonical_char_props_for_uninserted(
  attrs: Option<&serde_json::Map<String, serde_json::Value>>,
) -> serde_json::Value {
  let mut out = if let Some(fmt) = read_prop_change_from_map(attrs, "fmtChange") {
    formatting_only_map(
      Some(&fmt.old),
      &["ins", "del", "fmtChange", "link", "linkTooltip", "linkHistory"],
    )
  } else {
    formatting_only_map(
      attrs,
      &["ins", "del", "fmtChange", "link", "linkTooltip", "linkHistory"],
    )
  };
  if let Some(attrs) = attrs {
    for link_key in ["link", "linkTooltip", "linkHistory"] {
      if let Some(val) = attrs.get(link_key)
        && !val.is_null()
      {
        out.insert(link_key.to_string(), val.clone());
      }
    }
  }
  serde_json::Value::Object(out)
}

fn capture_tracked_changes_state(doc: &Doc) -> TrackedChangesDocState {
  let txn = doc.transact();
  let mut state = TrackedChangesDocState::default();
  let Some(root) = txn.get_map(yjs::WORD_DOC_ROOT_KEY) else {
    return state;
  };

  if let Some(Out::YMap(meta)) = root.get(&txn, "meta") {
    for (meta_key, meta_out) in meta.iter(&txn) {
      match meta_key {
        "settings" => {
          let settings_json = yrs_out_to_json(meta_out, &txn);
          if let Some(obj) = settings_json.as_object() {
            state.track_changes = obj
              .get("trackChanges")
              .and_then(serde_json::Value::as_bool)
              .unwrap_or(false);
            state.protection_str = obj
              .get("protection")
              .and_then(serde_json::Value::as_str)
              .map(str::to_string);
            state.protection_tuple = (
              obj.get("protection").cloned(),
              obj.get("protectFormatting").cloned(),
              obj.get("protectHash").cloned(),
            );
            for (k, v) in obj {
              if k != "trackChanges" {
                state.other_settings.insert(k.clone(), v.clone());
              }
            }
          }
        }
        "lastSection" => {
          let last_section = json_map_opt(yrs_out_to_json(meta_out, &txn));
          count_prop_map_revisions(last_section.as_ref(), false, false, false, 1, &mut state);
          state.last_section = last_section;
        }
        "styles" => {
          let styles_json = yrs_out_to_json(meta_out, &txn);
          if let Some(obj) = styles_json.as_object() {
            for (k, v) in obj {
              if k == "styles" {
                if let Some(items) = v.as_array() {
                  for item in items {
                    if let Some(st_map) = item.as_object() {
                      if let Some(p_chg) = read_prop_change_from_map(Some(st_map), "paraChange") {
                        state.referenced_rev_ids.insert(p_chg.rev.clone());
                        state.rev_counts.entry(p_chg.rev).or_default().add_fmt(1);
                      }
                      if let Some(c_chg) = read_prop_change_from_map(Some(st_map), "chrChange") {
                        state.referenced_rev_ids.insert(c_chg.rev.clone());
                        state.rev_counts.entry(c_chg.rev).or_default().add_fmt(1);
                      }
                      state.styles_list.push(st_map.clone());
                    }
                  }
                }
              } else {
                state.styles_other.insert(k.clone(), v.clone());
              }
            }
          }
        }
        "svgImages" => {
          if let serde_json::Value::Object(map) = yrs_out_to_json(meta_out, &txn) {
            for (k, v) in map {
              state.svg_images.insert(k, v);
            }
          }
        }
        other => {
          state
            .other_meta
            .insert(other.to_string(), yrs_out_to_json(meta_out, &txn));
        }
      }
    }
  }

  if let Some(Out::YMap(revisions)) = root.get(&txn, "revisions") {
    for (rev_id, rev_out) in revisions.iter(&txn) {
      state
        .revisions
        .insert(rev_id.to_string(), yrs_out_to_json(rev_out, &txn));
    }
  }

  let mut comment_obj_ids: BTreeSet<String> = BTreeSet::new();
  if let Some(Out::YMap(objects)) = root.get(&txn, "objects") {
    for (obj_id, obj_out) in objects.iter(&txn) {
      let json = yrs_out_to_json(obj_out, &txn);
      if let Some(kind) = json
        .as_object()
        .and_then(|m| m.get("type"))
        .and_then(serde_json::Value::as_str)
        && matches!(kind, "commentStart" | "commentEnd")
      {
        comment_obj_ids.insert(obj_id.to_string());
      }
      state.objects.insert(obj_id.to_string(), json);
    }
  }

  if let Some(Out::YMap(stories)) = root.get(&txn, "stories") {
    for (story_id, story_out) in stories.iter(&txn) {
      let Out::YMap(story_map) = story_out else {
        continue;
      };
      let mut story_snap = StorySnapshot {
        kind: match story_map.get(&txn, "kind") {
          Some(Out::Any(Any::String(k))) => k.to_string(),
          _ => String::new(),
        },
        part_body: story_map.get(&txn, "partBody").map(|v| yrs_out_to_json(v, &txn)),
        paras: Vec::new(),
        tables: BTreeMap::new(),
      };
      let Some(Out::YMap(blocks)) = story_map.get(&txn, "blocks") else {
        state.stories.insert(story_id.to_string(), story_snap);
        continue;
      };

      let mut raw_paras: Vec<ParaSnapshot> = Vec::new();
      for (block_id, block_out) in blocks.iter(&txn) {
        let Out::YMap(block_map) = block_out else {
          continue;
        };
        let order = match block_map.get(&txn, "order") {
          Some(Out::Any(Any::String(ord))) => ord.to_string(),
          _ => String::new(),
        };
        let kind = match block_map.get(&txn, "kind") {
          Some(Out::Any(Any::String(k))) => k.to_string(),
          _ => String::new(),
        };

        if kind == "table" {
          let props = block_map
            .get(&txn, "props")
            .and_then(|v| json_map_opt(yrs_out_to_json(v, &txn)));
          count_prop_map_revisions(props.as_ref(), false, false, false, 1, &mut state);
          let controls = block_map.get(&txn, "controls").map(|v| yrs_out_to_json(v, &txn));

          let mut grid_cols = BTreeMap::new();
          if let Some(Out::YMap(gcols)) = block_map.get(&txn, "gridCols") {
            for (cid, cout) in gcols.iter(&txn) {
              grid_cols.insert(cid.to_string(), yrs_out_to_json(cout, &txn));
            }
          }

          let mut rows = BTreeMap::new();
          if let Some(Out::YMap(rmap)) = block_map.get(&txn, "rows") {
            for (rid, rout) in rmap.iter(&txn) {
              let rjson = yrs_out_to_json(rout, &txn);
              let robj = rjson.as_object();
              let r_order = robj
                .and_then(|m| m.get("order"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .to_string();
              let r_props = robj.and_then(|m| m.get("props")).cloned().and_then(json_map_opt);
              count_prop_map_revisions(r_props.as_ref(), false, true, false, 1, &mut state);
              let r_controls = robj.and_then(|m| m.get("controls")).cloned();
              rows.insert(
                rid.to_string(),
                TableRowSnapshot {
                  order: r_order,
                  props: r_props,
                  controls: r_controls,
                },
              );
            }
          }

          let mut cells = BTreeMap::new();
          if let Some(Out::YMap(cmap)) = block_map.get(&txn, "cells") {
            for (ckey, cout) in cmap.iter(&txn) {
              let cjson = yrs_out_to_json(cout, &txn);
              let cobj = cjson.as_object();
              let get_s = |k: &str| {
                cobj
                  .and_then(|m| m.get(k))
                  .and_then(serde_json::Value::as_str)
                  .map(str::to_string)
              };
              let c_props = cobj.and_then(|m| m.get("props")).cloned().and_then(json_map_opt);
              count_prop_map_revisions(c_props.as_ref(), false, false, false, 1, &mut state);
              let c_controls = cobj.and_then(|m| m.get("controls")).cloned();
              cells.insert(
                ckey.to_string(),
                TableCellSnapshot {
                  row_id: get_s("rowId"),
                  start_col_id: get_s("startColId"),
                  end_col_id: get_s("endColId"),
                  vmerge: get_s("vmerge"),
                  story_id: get_s("storyId"),
                  props: c_props,
                  controls: c_controls,
                },
              );
            }
          }

          story_snap.tables.insert(
            block_id.to_string(),
            TableSnapshot {
              block_id: block_id.to_string(),
              order,
              props,
              controls,
              grid_cols,
              rows,
              cells,
            },
          );
          continue;
        }

        if kind != "para" {
          continue;
        }
        let props = block_map
          .get(&txn, "props")
          .and_then(|v| json_map_opt(yrs_out_to_json(v, &txn)));
        let mark = block_map
          .get(&txn, "mark")
          .and_then(|v| json_map_opt(yrs_out_to_json(v, &txn)));
        let section = block_map
          .get(&txn, "section")
          .and_then(|v| json_map_opt(yrs_out_to_json(v, &txn)));
        count_prop_map_revisions(props.as_ref(), true, true, true, 1, &mut state);
        count_prop_map_revisions(mark.as_ref(), true, true, false, 1, &mut state);
        count_prop_map_revisions(section.as_ref(), false, false, false, 1, &mut state);

        let mut uninserted_atoms = Vec::new();
        let mut ins_atoms_by_rev: BTreeMap<String, Vec<(String, Option<serde_json::Value>)>> = BTreeMap::new();
        let mut ins_embed_obj_ids = BTreeSet::new();

        if let Some(Out::YText(text)) = block_map.get(&txn, "text") {
          for chunk in text.diff(&txn, YChange::identity) {
            let attrs_map = chunk.attributes.as_ref().map(|attrs| {
              let mut obj = serde_json::Map::new();
              for (k, v) in attrs.iter() {
                obj.insert(k.to_string(), yrs_any_to_json(v));
              }
              obj
            });
            let unit_len = match &chunk.insert {
              Out::Any(Any::String(s)) => s.encode_utf16().count().max(1),
              _ => 1,
            };
            count_prop_map_revisions(attrs_map.as_ref(), true, true, false, unit_len, &mut state);

            let ins_rev = non_empty_str_field(attrs_map.as_ref(), "ins");
            let fmt_old = read_prop_change_from_map(attrs_map.as_ref(), "fmtChange")
              .map(|f| serde_json::Value::Object(formatting_only_map(Some(&f.old), &["ins", "del", "fmtChange"])));

            if let Some(rev) = ins_rev {
              match chunk.insert {
                Out::Any(Any::String(s)) => {
                  let entry = ins_atoms_by_rev.entry(rev).or_default();
                  for ch in s.chars() {
                    entry.push((format!("c:{ch}"), fmt_old.clone()));
                  }
                }
                Out::Any(Any::Map(embed)) => {
                  if let Some(Any::String(obj_id)) = embed.get("objId") {
                    ins_embed_obj_ids.insert(obj_id.to_string());
                  }
                  ins_atoms_by_rev
                    .entry(rev)
                    .or_default()
                    .push((format!("e:{}", yrs_any_to_json(&Any::Map(embed))), fmt_old));
                }
                other => {
                  ins_atoms_by_rev
                    .entry(rev)
                    .or_default()
                    .push((format!("o:{}", yrs_out_to_json(other, &txn)), fmt_old));
                }
              }
              continue;
            }

            let canonical_props = canonical_char_props_for_uninserted(attrs_map.as_ref());
            match chunk.insert {
              Out::Any(Any::String(s)) => {
                for ch in s.chars() {
                  uninserted_atoms.push((format!("c:{ch}"), canonical_props.clone()));
                }
              }
              Out::Any(Any::Map(embed)) => {
                if let Some(Any::String(obj_id)) = embed.get("objId")
                  && comment_obj_ids.contains(obj_id.as_ref())
                {
                  continue;
                }
                uninserted_atoms.push((format!("e:{}", yrs_any_to_json(&Any::Map(embed))), canonical_props));
              }
              other => {
                uninserted_atoms.push((format!("o:{}", yrs_out_to_json(other, &txn)), canonical_props));
              }
            }
          }
        }

        raw_paras.push(ParaSnapshot {
          block_id: block_id.to_string(),
          order,
          props,
          mark,
          section,
          uninserted_atoms,
          ins_atoms_by_rev,
          ins_embed_obj_ids,
        });
      }

      raw_paras.sort_by(|a, b| a.order.cmp(&b.order).then_with(|| a.block_id.cmp(&b.block_id)));
      story_snap.paras = raw_paras;
      state.stories.insert(story_id.to_string(), story_snap);
    }
  }
  state
}

fn check_tracked_props(
  before: Option<&serde_json::Map<String, serde_json::Value>>,
  after: Option<&serde_json::Map<String, serde_json::Value>>,
  excluded: &[&str],
  allow_ins: bool,
  allow_del: bool,
  check_num_change: bool,
  after_revisions: &BTreeMap<String, serde_json::Value>,
) -> bool {
  if !allow_ins && non_empty_str_field(after, "ins").is_some() && non_empty_str_field(before, "ins").is_none() {
    return false;
  }
  if let Some(b_ins) = non_empty_str_field(before, "ins")
    && non_empty_str_field(after, "ins").as_deref() != Some(b_ins.as_str())
  {
    return false;
  }
  if !allow_del && non_empty_str_field(after, "del").is_some() && non_empty_str_field(before, "del").is_none() {
    return false;
  }
  if let Some(b_del) = non_empty_str_field(before, "del")
    && non_empty_str_field(after, "del").as_deref() != Some(b_del.as_str())
  {
    return false;
  }

  let before_fmt_props = formatting_only_map(before, excluded);
  let after_fmt_props = formatting_only_map(after, excluded);
  let before_fmt = read_prop_change_from_map(before, "fmtChange");
  let after_fmt = read_prop_change_from_map(after, "fmtChange");

  match (before_fmt, after_fmt) {
    (Some(b_f), Some(a_f)) => {
      if a_f.old != b_f.old || !after_revisions.contains_key(&a_f.rev) {
        return false;
      }
    }
    (Some(_), None) => return false,
    (None, Some(a_f)) => {
      if a_f.old != before_fmt_props || !after_revisions.contains_key(&a_f.rev) {
        return false;
      }
    }
    (None, None) => {
      if after_fmt_props != before_fmt_props {
        return false;
      }
    }
  }

  if check_num_change {
    let before_num_val = before.and_then(|m| m.get("num")).filter(|v| !v.is_null());
    let after_num_val = after.and_then(|m| m.get("num")).filter(|v| !v.is_null());
    let before_num = read_num_change_from_map(before);
    let after_num = read_num_change_from_map(after);
    match (before_num, after_num) {
      (Some((_, b_orig)), Some((a_rev, a_orig))) => {
        if a_orig != b_orig || !after_revisions.contains_key(&a_rev) {
          return false;
        }
      }
      (Some(_), None) => return false,
      (None, Some((a_rev, _))) => {
        if !after_revisions.contains_key(&a_rev) {
          return false;
        }
      }
      (None, None) => {
        if after_num_val != before_num_val {
          return false;
        }
      }
    }
  }

  true
}

fn check_styles_tracked(before: &TrackedChangesDocState, after: &TrackedChangesDocState) -> bool {
  if after.styles_other != before.styles_other {
    return false;
  }
  let before_by_id: HashMap<&str, &serde_json::Map<String, serde_json::Value>> = before
    .styles_list
    .iter()
    .filter_map(|st| st.get("id").and_then(serde_json::Value::as_str).map(|id| (id, st)))
    .collect();
  if before.styles_list.len() != before_by_id.len() && after.styles_list != before.styles_list {
    return false;
  }
  let after_by_id: HashMap<&str, &serde_json::Map<String, serde_json::Value>> = after
    .styles_list
    .iter()
    .filter_map(|st| st.get("id").and_then(serde_json::Value::as_str).map(|id| (id, st)))
    .collect();

  for (id, b_st) in &before_by_id {
    let Some(a_st) = after_by_id.get(id) else {
      return false;
    };
    let strip_style = |m: &serde_json::Map<String, serde_json::Value>| -> serde_json::Map<String, serde_json::Value> {
      m.iter()
        .filter(|(k, _)| !matches!(k.as_str(), "para" | "paraChange" | "chr" | "chrChange"))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
    };
    if strip_style(a_st) != strip_style(b_st) {
      return false;
    }

    for (val_key, chg_key) in [("para", "paraChange"), ("chr", "chrChange")] {
      let b_val = b_st
        .get(val_key)
        .and_then(serde_json::Value::as_object)
        .cloned()
        .unwrap_or_default();
      let a_val = a_st
        .get(val_key)
        .and_then(serde_json::Value::as_object)
        .cloned()
        .unwrap_or_default();
      let b_chg = read_prop_change_from_map(Some(b_st), chg_key);
      let a_chg = read_prop_change_from_map(Some(a_st), chg_key);
      match (b_chg, a_chg) {
        (Some(b_c), Some(a_c)) => {
          if a_c.old != b_c.old || !after.revisions.contains_key(&a_c.rev) {
            return false;
          }
        }
        (Some(_), None) => return false,
        (None, Some(a_c)) => {
          if a_c.old != b_val || !after.revisions.contains_key(&a_c.rev) {
            return false;
          }
        }
        (None, None) => {
          if a_val != b_val {
            return false;
          }
        }
      }
    }
  }
  true
}

fn is_subsequence<T: PartialEq>(needle: &[T], haystack: &[T]) -> bool {
  if needle.is_empty() {
    return true;
  }
  let mut ni = 0usize;
  for item in haystack {
    if *item == needle[ni] {
      ni += 1;
      if ni == needle.len() {
        return true;
      }
    }
  }
  false
}

fn check_story_tracked(
  before: &StorySnapshot,
  after: &StorySnapshot,
  after_revisions: &BTreeMap<String, serde_json::Value>,
) -> bool {
  if !before.kind.is_empty() && after.kind != before.kind {
    return false;
  }
  if before.part_body != after.part_body {
    return false;
  }

  // 1. Tables: existing tables/gridCols/rows/cells cannot vanish; formatting edits require fmtChange.
  for (table_id, b_tbl) in &before.tables {
    let Some(a_tbl) = after.tables.get(table_id) else {
      return false;
    };
    if a_tbl.controls != b_tbl.controls || a_tbl.grid_cols != b_tbl.grid_cols {
      return false;
    }
    if !check_tracked_props(
      b_tbl.props.as_ref(),
      a_tbl.props.as_ref(),
      &["fmtChange"],
      false,
      false,
      false,
      after_revisions,
    ) {
      return false;
    }
    for (row_id, b_row) in &b_tbl.rows {
      let Some(a_row) = a_tbl.rows.get(row_id) else {
        return false;
      };
      if a_row.order != b_row.order || a_row.controls != b_row.controls {
        return false;
      }
      if !check_tracked_props(
        b_row.props.as_ref(),
        a_row.props.as_ref(),
        &["ins", "del", "fmtChange"],
        true,
        true,
        false,
        after_revisions,
      ) {
        return false;
      }
    }
    for (cell_key, b_cell) in &b_tbl.cells {
      let Some(a_cell) = a_tbl.cells.get(cell_key) else {
        return false;
      };
      if a_cell.row_id != b_cell.row_id
        || a_cell.start_col_id != b_cell.start_col_id
        || a_cell.end_col_id != b_cell.end_col_id
        || a_cell.vmerge != b_cell.vmerge
        || a_cell.story_id != b_cell.story_id
        || a_cell.controls != b_cell.controls
      {
        return false;
      }
      if !check_tracked_props(
        b_cell.props.as_ref(),
        a_cell.props.as_ref(),
        &["fmtChange"],
        false,
        false,
        false,
        after_revisions,
      ) {
        return false;
      }
    }
  }

  // 2. Story-level ordered uninserted atoms & formatting invariant (supports trackedSplitParagraph).
  let mut before_uninserted: Vec<&(String, serde_json::Value)> = Vec::new();
  for p in &before.paras {
    before_uninserted.extend(p.uninserted_atoms.iter());
  }
  let mut after_uninserted: Vec<&(String, serde_json::Value)> = Vec::new();
  for p in &after.paras {
    after_uninserted.extend(p.uninserted_atoms.iter());
  }
  if before_uninserted != after_uninserted {
    return false;
  }

  // 3. Prior-commit `ins = revId` runs: every pre-existing inserted atom & fmtChange.old must stay intact
  // (appending more text under the same revId for typing bursts stays valid, swapping/deleting fails).
  let mut before_ins_by_rev: BTreeMap<&str, Vec<&(String, Option<serde_json::Value>)>> = BTreeMap::new();
  for p in &before.paras {
    for (rev, atoms) in &p.ins_atoms_by_rev {
      before_ins_by_rev.entry(rev.as_str()).or_default().extend(atoms.iter());
    }
  }
  let mut after_ins_by_rev: BTreeMap<&str, Vec<&(String, Option<serde_json::Value>)>> = BTreeMap::new();
  for p in &after.paras {
    for (rev, atoms) in &p.ins_atoms_by_rev {
      after_ins_by_rev.entry(rev.as_str()).or_default().extend(atoms.iter());
    }
  }
  for (rev, b_atoms) in &before_ins_by_rev {
    let Some(a_atoms) = after_ins_by_rev.get(rev) else {
      return false;
    };
    let b_plain: Vec<&str> = b_atoms.iter().map(|(atom, _)| atom.as_str()).collect();
    let a_plain: Vec<&str> = a_atoms.iter().map(|(atom, _)| atom.as_str()).collect();
    if !is_subsequence(&b_plain, &a_plain) {
      return false;
    }
    let b_fmt: Vec<(&str, &serde_json::Value)> = b_atoms
      .iter()
      .filter_map(|(atom, fmt)| fmt.as_ref().map(|f| (atom.as_str(), f)))
      .collect();
    let a_fmt: Vec<(&str, &serde_json::Value)> = a_atoms
      .iter()
      .filter_map(|(atom, fmt)| fmt.as_ref().map(|f| (atom.as_str(), f)))
      .collect();
    if !is_subsequence(&b_fmt, &a_fmt) {
      return false;
    }
  }

  // 4. Paragraph structural boundary check (physical deletion forbidden; new paragraphs require mark.ins
  // or a valid trackedSplitParagraph suffix inheriting the preceding block's original mark/section).
  let before_para_ids: HashSet<&str> = before.paras.iter().map(|p| p.block_id.as_str()).collect();
  let after_para_pos: HashMap<&str, usize> = after
    .paras
    .iter()
    .enumerate()
    .map(|(i, p)| (p.block_id.as_str(), i))
    .collect();

  // Every before paragraph must survive in the same story and retain relative order.
  let mut prev_pos: Option<usize> = None;
  let mut surviving_indices = Vec::with_capacity(before.paras.len());
  for b_para in &before.paras {
    let Some(&pos) = after_para_pos.get(b_para.block_id.as_str()) else {
      return false;
    };
    if let Some(prev) = prev_pos
      && pos <= prev
    {
      return false;
    }
    prev_pos = Some(pos);
    surviving_indices.push(pos);
  }

  let check_inserted_para = |p: &ParaSnapshot| -> bool {
    let Some(ins_rev) = non_empty_str_field(p.mark.as_ref(), "ins") else {
      return false;
    };
    after_revisions.contains_key(&ins_rev)
      && non_empty_str_field(p.mark.as_ref(), "del").is_none()
      && p.section.is_none()
      && p.uninserted_atoms.is_empty()
  };

  let first_surviving = surviving_indices.first().copied().unwrap_or(after.paras.len());
  for new_p in &after.paras[..first_surviving] {
    if before_para_ids.contains(new_p.block_id.as_str()) || !check_inserted_para(new_p) {
      return false;
    }
  }

  for (idx, b_para) in before.paras.iter().enumerate() {
    let start = surviving_indices[idx];
    let end = if idx + 1 < surviving_indices.len() {
      surviving_indices[idx + 1]
    } else {
      after.paras.len()
    };
    let left_after = &after.paras[start];
    let new_between = &after.paras[start + 1..end];
    let had_mark_ins = non_empty_str_field(b_para.mark.as_ref(), "ins").is_some();

    if new_between.is_empty() {
      if !check_tracked_props(
        b_para.props.as_ref(),
        left_after.props.as_ref(),
        &["ins", "del", "fmtChange", "numChange"],
        true,
        true,
        true,
        after_revisions,
      ) || !check_tracked_props(
        b_para.mark.as_ref(),
        left_after.mark.as_ref(),
        &["ins", "del", "fmtChange"],
        true,
        true,
        false,
        after_revisions,
      ) || !check_tracked_props(
        b_para.section.as_ref(),
        left_after.section.as_ref(),
        &["fmtChange"],
        false,
        false,
        false,
        after_revisions,
      ) {
        return false;
      }
      continue;
    }

    // Group contains new paragraphs immediately following `b_para`: allow either pure
    // `trackedInsertParagraph` entries OR a `trackedSplitParagraph` split suffix at `split_idx`
    // where `left_after..split_idx` all carry `mark.ins` and `split_idx` inherits `b_para`'s
    // original `props`, `mark`, and `section`.
    let group_mark_ins_count = std::iter::once(left_after)
      .chain(new_between.iter())
      .filter(|p| non_empty_str_field(p.mark.as_ref(), "ins").is_some_and(|rev| after_revisions.contains_key(&rev)))
      .count();
    let min_mark_ins = usize::from(had_mark_ins) + new_between.len();

    let mut group_valid = false;
    // Option A: No split (`left_after` keeps `b_para` identity, every `new_between` is an inserted para).
    if check_tracked_props(
      b_para.props.as_ref(),
      left_after.props.as_ref(),
      &["ins", "del", "fmtChange", "numChange"],
      true,
      true,
      true,
      after_revisions,
    ) && check_tracked_props(
      b_para.mark.as_ref(),
      left_after.mark.as_ref(),
      &["ins", "del", "fmtChange"],
      true,
      true,
      false,
      after_revisions,
    ) && check_tracked_props(
      b_para.section.as_ref(),
      left_after.section.as_ref(),
      &["fmtChange"],
      false,
      false,
      false,
      after_revisions,
    ) && new_between.iter().all(check_inserted_para)
    {
      group_valid = true;
    }

    // Option B: `trackedSplitParagraph` at `split_idx` inside `new_between` (requires `mark.ins` count boost).
    if !group_valid && group_mark_ins_count >= min_mark_ins {
      for split_idx in 0..new_between.len() {
        let tail_owner = &new_between[split_idx];
        let prefixes_ok = std::iter::once(left_after)
          .chain(new_between[..split_idx].iter())
          .all(|p| {
            let has_valid_ins =
              non_empty_str_field(p.mark.as_ref(), "ins").is_some_and(|rev| after_revisions.contains_key(&rev));
            let mark_fmt_ok = check_tracked_props(
              Some(&formatting_only_map(b_para.mark.as_ref(), &["ins", "del", "fmtChange"])),
              Some(&formatting_only_map(p.mark.as_ref(), &["ins", "del", "fmtChange"])),
              &["ins", "del", "fmtChange"],
              true,
              false,
              false,
              after_revisions,
            );
            let props_ok = check_tracked_props(
              b_para.props.as_ref(),
              p.props.as_ref(),
              &["ins", "del", "fmtChange", "numChange"],
              true,
              true,
              true,
              after_revisions,
            );
            has_valid_ins && p.section.is_none() && mark_fmt_ok && props_ok
          });
        let tail_ok = check_tracked_props(
          b_para.props.as_ref(),
          tail_owner.props.as_ref(),
          &["ins", "del", "fmtChange", "numChange"],
          true,
          true,
          true,
          after_revisions,
        ) && check_tracked_props(
          b_para.mark.as_ref(),
          tail_owner.mark.as_ref(),
          &["ins", "del", "fmtChange"],
          true,
          true,
          false,
          after_revisions,
        ) && check_tracked_props(
          b_para.section.as_ref(),
          tail_owner.section.as_ref(),
          &["fmtChange"],
          false,
          false,
          false,
          after_revisions,
        );
        let trailing_ok = new_between[split_idx + 1..].iter().all(check_inserted_para);
        if prefixes_ok && tail_ok && trailing_ok {
          group_valid = true;
          break;
        }
      }
    }

    if !group_valid {
      return false;
    }
  }

  true
}

fn enforce_word_doc_tracked_changes(before_bytes: &[u8], delta_bytes: &[u8]) -> AuthResult<()> {
  let doc = new_word_utf16_doc();
  if !before_bytes.is_empty() {
    let base = Update::decode_v1_with_limits(before_bytes, &word_doc_strict_limits())
      .map_err(|_| AuthError::Storage("persisted word document Yjs state is invalid".into()))?;
    doc
      .transact_mut()
      .apply_update(base)
      .map_err(|_| AuthError::Storage("persisted word document Yjs state could not be applied".into()))?;
  }
  let before = capture_tracked_changes_state(&doc);

  let inc =
    Update::decode_v1_with_limits(delta_bytes, &word_doc_strict_limits()).map_err(|_| AuthError::InvalidYjsUpdate)?;
  doc
    .transact_mut()
    .apply_update(inc)
    .map_err(|_| AuthError::InvalidYjsUpdate)?;
  let after = capture_tracked_changes_state(&doc);

  let reject = || AuthError::InvalidInput("WORD_DOC_PROTECTED_READ_ONLY".into());

  // 1. Settings / protection enforcement (matching `shouldTrackChanges` in track-changes.ts:
  // `protection === "trackedChanges"` enforces tracking even when `trackChanges === false`,
  // while turning `trackChanges` off when previously true or mutating protection fields is forbidden).
  if !(after.track_changes || after.protection_str.as_deref() == Some("trackedChanges"))
    || (before.track_changes && !after.track_changes)
    || after.protection_tuple != before.protection_tuple
    || after.other_settings != before.other_settings
    || after.other_meta != before.other_meta
  {
    return Err(reject());
  }
  for (svg_key, before_ptr) in &before.svg_images {
    if after.svg_images.get(svg_key) != Some(before_ptr) {
      return Err(reject());
    }
  }

  // 2. Last section & styles tracked-formatting contracts.
  if !check_tracked_props(
    before.last_section.as_ref(),
    after.last_section.as_ref(),
    &["fmtChange"],
    false,
    false,
    false,
    &after.revisions,
  ) || !check_styles_tracked(&before, &after)
  {
    return Err(reject());
  }

  // 3. Revision registry & all 8 target kinds' revision counts cannot be dropped or altered.
  for (rev_id, before_meta) in &before.revisions {
    if after.revisions.get(rev_id) != Some(before_meta) {
      return Err(reject());
    }
  }
  for rev_id in &after.referenced_rev_ids {
    if !after.revisions.contains_key(rev_id) {
      return Err(reject());
    }
  }
  for (rev_id, b_cnt) in &before.rev_counts {
    let a_cnt = after.rev_counts.get(rev_id).cloned().unwrap_or_default();
    if a_cnt.ins < b_cnt.ins || a_cnt.del < b_cnt.del || a_cnt.fmt < b_cnt.fmt || a_cnt.num < b_cnt.num {
      return Err(reject());
    }
  }

  // 4. Existing inline objects cannot vanish or be mutated; new non-comment objects require `ins` embeds.
  for (obj_id, before_obj) in &before.objects {
    if after.objects.get(obj_id) != Some(before_obj) {
      return Err(reject());
    }
  }
  let mut all_ins_embed_ids = BTreeSet::new();
  for story in after.stories.values() {
    for para in &story.paras {
      all_ins_embed_ids.extend(para.ins_embed_obj_ids.iter().cloned());
    }
  }
  for (obj_id, after_obj) in &after.objects {
    if before.objects.contains_key(obj_id) {
      continue;
    }
    let is_comment = after_obj
      .as_object()
      .and_then(|m| m.get("type"))
      .and_then(serde_json::Value::as_str)
      .is_some_and(|t| matches!(t, "commentStart" | "commentEnd"));
    if !is_comment && !all_ins_embed_ids.contains(obj_id) {
      return Err(reject());
    }
  }

  // 5. Stories (pre-existing stories cannot vanish; all stories obey tracked invariants).
  let empty_story = StorySnapshot::default();
  for story_id in before.stories.keys() {
    if !after.stories.contains_key(story_id) {
      return Err(reject());
    }
  }
  for (story_id, after_story) in &after.stories {
    let before_story = before.stories.get(story_id).unwrap_or(&empty_story);
    if !check_story_tracked(before_story, after_story, &after.revisions) {
      return Err(reject());
    }
  }

  Ok(())
}

#[cfg(test)]
mod word_doc_tracked_changes_tests {
  use super::*;
  use std::sync::Arc;
  use yrs::types::Delta;
  use yrs::{In, MapPrelim, TextPrelim};

  fn seed_tracked_doc(track_changes_flag: bool) -> (Doc, Vec<u8>) {
    let doc = new_word_utf16_doc();
    {
      let root = doc.get_or_insert_map(yjs::WORD_DOC_ROOT_KEY);
      let mut txn = doc.transact_mut();
      root.insert(&mut txn, "schemaVersion", Any::from(1.0));
      let meta = root.insert(&mut txn, "meta", MapPrelim::default());
      meta.insert(
        &mut txn,
        "settings",
        Any::Map(Arc::new(HashMap::from([
          ("trackChanges".to_string(), Any::Bool(track_changes_flag)),
          ("protection".to_string(), Any::String("trackedChanges".into())),
        ]))),
      );
      meta.insert(
        &mut txn,
        "styles",
        Any::Map(Arc::new(HashMap::from([(
          "styles".to_string(),
          Any::Array(
            vec![Any::Map(Arc::new(HashMap::from([
              ("id".to_string(), Any::String("Normal".into())),
              (
                "chr".to_string(),
                Any::Map(Arc::new(HashMap::from([("size".to_string(), Any::from(11.0))]))),
              ),
            ])))]
            .into(),
          ),
        )]))),
      );

      let revisions = root.insert(&mut txn, "revisions", MapPrelim::default());
      revisions.insert(
        &mut txn,
        "rev-1",
        Any::Map(Arc::new(HashMap::from([
          ("kind".to_string(), Any::String("insert".into())),
          ("author".to_string(), Any::String("Alice".into())),
          ("date".to_string(), Any::String("2026-12-31T10:00:00Z".into())),
        ]))),
      );
      root.insert(&mut txn, "objects", MapPrelim::default());
      let stories = root.insert(&mut txn, "stories", MapPrelim::default());
      let body = stories.insert(&mut txn, "body", MapPrelim::default());
      body.insert(&mut txn, "kind", Any::String("body".into()));
      let blocks = body.insert(&mut txn, "blocks", MapPrelim::default());

      let p1 = blocks.insert(&mut txn, "p1", MapPrelim::default());
      p1.insert(&mut txn, "order", Any::String("a0".into()));
      p1.insert(&mut txn, "kind", Any::String("para".into()));
      p1.insert(
        &mut txn,
        "section",
        Any::Map(Arc::new(HashMap::from([("pageWidth".to_string(), Any::from(612.0))]))),
      );
      let t1 = p1.insert(&mut txn, "text", TextPrelim::new(""));
      t1.apply_delta(
        &mut txn,
        vec![
          Delta::Inserted(In::Any(Any::String("Hello World".into())), None),
          Delta::Inserted(
            In::Any(Any::String("!".into())),
            Some(Box::new(HashMap::from([(
              Arc::from("ins"),
              Any::String("rev-1".into()),
            )]))),
          ),
        ],
      );

      let cell_story = stories.insert(&mut txn, "cell:c1", MapPrelim::default());
      cell_story.insert(&mut txn, "kind", Any::String("cell".into()));
      let c_blocks = cell_story.insert(&mut txn, "blocks", MapPrelim::default());
      let cp = c_blocks.insert(&mut txn, "cp1", MapPrelim::default());
      cp.insert(&mut txn, "order", Any::String("a0".into()));
      cp.insert(&mut txn, "kind", Any::String("para".into()));
      cp.insert(&mut txn, "text", TextPrelim::new("CellText"));

      let tbl = blocks.insert(&mut txn, "tbl-1", MapPrelim::default());
      tbl.insert(&mut txn, "order", Any::String("a1".into()));
      tbl.insert(&mut txn, "kind", Any::String("table".into()));
      let gcols = tbl.insert(&mut txn, "gridCols", MapPrelim::default());
      gcols.insert(
        &mut txn,
        "col-1",
        Any::Map(Arc::new(HashMap::from([(
          "order".to_string(),
          Any::String("a0".into()),
        )]))),
      );
      let rows = tbl.insert(&mut txn, "rows", MapPrelim::default());
      let r1 = rows.insert(&mut txn, "row-1", MapPrelim::default());
      r1.insert(&mut txn, "order", Any::String("a0".into()));
      let cells = tbl.insert(&mut txn, "cells", MapPrelim::default());
      let c1 = cells.insert(&mut txn, "row-1:col-1", MapPrelim::default());
      c1.insert(&mut txn, "rowId", Any::String("row-1".into()));
      c1.insert(&mut txn, "startColId", Any::String("col-1".into()));
      c1.insert(&mut txn, "endColId", Any::String("col-1".into()));
      c1.insert(&mut txn, "vmerge", Any::String("none".into()));
      c1.insert(&mut txn, "storyId", Any::String("cell:c1".into()));
    }
    let bytes = doc.transact().encode_state_as_update_v1(&StateVector::default());
    (doc, bytes)
  }

  fn encode_delta(doc: &Doc, sv_before: &StateVector) -> Vec<u8> {
    doc.transact().encode_state_as_update_v1(sv_before)
  }

  #[test]
  fn tracked_changes_allows_split_paragraph_and_protection_without_track_changes_flag() {
    let (doc, base_bytes) = seed_tracked_doc(false);
    let sv = doc.transact().state_vector();
    {
      let root = doc.get_or_insert_map(yjs::WORD_DOC_ROOT_KEY);
      let mut txn = doc.transact_mut();
      let Some(Out::YMap(revisions)) = root.get(&txn, "revisions") else {
        unreachable!()
      };
      revisions.insert(
        &mut txn,
        "rev-split",
        Any::Map(Arc::new(HashMap::from([
          ("kind".to_string(), Any::String("insert".into())),
          ("author".to_string(), Any::String("Alice".into())),
          ("date".to_string(), Any::String("2026-12-31T10:05:00Z".into())),
        ]))),
      );
      let Some(Out::YMap(stories)) = root.get(&txn, "stories") else {
        unreachable!()
      };
      let Some(Out::YMap(body)) = stories.get(&txn, "body") else {
        unreachable!()
      };
      let Some(Out::YMap(blocks)) = body.get(&txn, "blocks") else {
        unreachable!()
      };
      let Some(Out::YMap(p1)) = blocks.get(&txn, "p1") else {
        unreachable!()
      };
      let Some(Out::YText(t1)) = p1.get(&txn, "text") else {
        unreachable!()
      };
      // Mirror trackedSplitParagraph at offset 5 ("Hello" / " World!"):
      t1.remove_range(&mut txn, 5, 7);
      p1.remove(&mut txn, "section");
      p1.insert(
        &mut txn,
        "mark",
        Any::Map(Arc::new(HashMap::from([(
          "ins".to_string(),
          Any::String("rev-split".into()),
        )]))),
      );

      let p2 = blocks.insert(&mut txn, "p2", MapPrelim::default());
      p2.insert(&mut txn, "order", Any::String("a0V".into()));
      p2.insert(&mut txn, "kind", Any::String("para".into()));
      p2.insert(
        &mut txn,
        "section",
        Any::Map(Arc::new(HashMap::from([("pageWidth".to_string(), Any::from(612.0))]))),
      );
      let t2 = p2.insert(&mut txn, "text", TextPrelim::new(""));
      t2.apply_delta(
        &mut txn,
        vec![
          Delta::Inserted(In::Any(Any::String(" World".into())), None),
          Delta::Inserted(
            In::Any(Any::String("!".into())),
            Some(Box::new(HashMap::from([(
              Arc::from("ins"),
              Any::String("rev-1".into()),
            )]))),
          ),
        ],
      );
    }
    let delta = encode_delta(&doc, &sv);
    enforce_word_doc_tracked_changes(&base_bytes, &delta)
      .expect("trackedSplitParagraph must succeed even when trackChanges=false");
  }

  #[test]
  fn tracked_changes_allows_typing_burst_and_tracked_cell_and_style_fmt() {
    let (doc, base_bytes) = seed_tracked_doc(true);
    let sv = doc.transact().state_vector();
    {
      let root = doc.get_or_insert_map(yjs::WORD_DOC_ROOT_KEY);
      let mut txn = doc.transact_mut();
      let Some(Out::YMap(revisions)) = root.get(&txn, "revisions") else {
        unreachable!()
      };
      revisions.insert(
        &mut txn,
        "rev-fmt",
        Any::Map(Arc::new(HashMap::from([
          ("kind".to_string(), Any::String("format".into())),
          ("author".to_string(), Any::String("Alice".into())),
          ("date".to_string(), Any::String("2026-12-31T10:05:00Z".into())),
        ]))),
      );
      let Some(Out::YMap(stories)) = root.get(&txn, "stories") else {
        unreachable!()
      };
      let Some(Out::YMap(body)) = stories.get(&txn, "body") else {
        unreachable!()
      };
      let Some(Out::YMap(blocks)) = body.get(&txn, "blocks") else {
        unreachable!()
      };
      let Some(Out::YMap(p1)) = blocks.get(&txn, "p1") else {
        unreachable!()
      };
      let Some(Out::YText(t1)) = p1.get(&txn, "text") else {
        unreachable!()
      };
      // Reuse `rev-1` to append more inserted text (`!` -> `!more`).
      t1.insert_with_attributes(
        &mut txn,
        12,
        "more",
        HashMap::from([(Arc::from("ins"), Any::String("rev-1".into()))]),
      );
      // Tracked cell format with fmtChange.
      let Some(Out::YMap(tbl)) = blocks.get(&txn, "tbl-1") else {
        unreachable!()
      };
      let Some(Out::YMap(cells)) = tbl.get(&txn, "cells") else {
        unreachable!()
      };
      let Some(Out::YMap(c1)) = cells.get(&txn, "row-1:col-1") else {
        unreachable!()
      };
      c1.insert(
        &mut txn,
        "props",
        Any::Map(Arc::new(HashMap::from([
          ("shading".to_string(), Any::String("FFEECC".into())),
          (
            "fmtChange".to_string(),
            Any::Map(Arc::new(HashMap::from([
              ("rev".to_string(), Any::String("rev-fmt".into())),
              ("old".to_string(), Any::Map(Arc::new(HashMap::new()))),
            ]))),
          ),
        ]))),
      );
    }
    let delta = encode_delta(&doc, &sv);
    enforce_word_doc_tracked_changes(&base_bytes, &delta).expect("typing burst + tracked cell format must succeed");
  }

  #[test]
  fn tracked_changes_blocks_bypass_surfaces() {
    // 1. Silent physical deletion of table row.
    {
      let (doc, base_bytes) = seed_tracked_doc(true);
      let sv = doc.transact().state_vector();
      {
        let root = doc.get_or_insert_map(yjs::WORD_DOC_ROOT_KEY);
        let mut txn = doc.transact_mut();
        let Some(Out::YMap(stories)) = root.get(&txn, "stories") else {
          unreachable!()
        };
        let Some(Out::YMap(body)) = stories.get(&txn, "body") else {
          unreachable!()
        };
        let Some(Out::YMap(blocks)) = body.get(&txn, "blocks") else {
          unreachable!()
        };
        let Some(Out::YMap(tbl)) = blocks.get(&txn, "tbl-1") else {
          unreachable!()
        };
        let Some(Out::YMap(rows)) = tbl.get(&txn, "rows") else {
          unreachable!()
        };
        rows.remove(&mut txn, "row-1");
      }
      assert!(enforce_word_doc_tracked_changes(&base_bytes, &encode_delta(&doc, &sv)).is_err());
    }

    // 2. Unattributed cell formatting without fmtChange.
    {
      let (doc, base_bytes) = seed_tracked_doc(true);
      let sv = doc.transact().state_vector();
      {
        let root = doc.get_or_insert_map(yjs::WORD_DOC_ROOT_KEY);
        let mut txn = doc.transact_mut();
        let Some(Out::YMap(stories)) = root.get(&txn, "stories") else {
          unreachable!()
        };
        let Some(Out::YMap(body)) = stories.get(&txn, "body") else {
          unreachable!()
        };
        let Some(Out::YMap(blocks)) = body.get(&txn, "blocks") else {
          unreachable!()
        };
        let Some(Out::YMap(tbl)) = blocks.get(&txn, "tbl-1") else {
          unreachable!()
        };
        let Some(Out::YMap(cells)) = tbl.get(&txn, "cells") else {
          unreachable!()
        };
        let Some(Out::YMap(c1)) = cells.get(&txn, "row-1:col-1") else {
          unreachable!()
        };
        c1.insert(
          &mut txn,
          "props",
          Any::Map(Arc::new(HashMap::from([(
            "shading".to_string(),
            Any::String("FF0000".into()),
          )]))),
        );
      }
      assert!(enforce_word_doc_tracked_changes(&base_bytes, &encode_delta(&doc, &sv)).is_err());
    }

    // 3. Unattributed run formatting without fmtChange.
    {
      let (doc, base_bytes) = seed_tracked_doc(true);
      let sv = doc.transact().state_vector();
      {
        let root = doc.get_or_insert_map(yjs::WORD_DOC_ROOT_KEY);
        let mut txn = doc.transact_mut();
        let Some(Out::YMap(stories)) = root.get(&txn, "stories") else {
          unreachable!()
        };
        let Some(Out::YMap(body)) = stories.get(&txn, "body") else {
          unreachable!()
        };
        let Some(Out::YMap(blocks)) = body.get(&txn, "blocks") else {
          unreachable!()
        };
        let Some(Out::YMap(p1)) = blocks.get(&txn, "p1") else {
          unreachable!()
        };
        let Some(Out::YText(t1)) = p1.get(&txn, "text") else {
          unreachable!()
        };
        t1.format(&mut txn, 0, 5, HashMap::from([(Arc::from("bold"), Any::Bool(true))]));
      }
      assert!(enforce_word_doc_tracked_changes(&base_bytes, &encode_delta(&doc, &sv)).is_err());
    }

    // 4. Unattributed style edit in meta.styles without chrChange.
    {
      let (doc, base_bytes) = seed_tracked_doc(true);
      let sv = doc.transact().state_vector();
      {
        let root = doc.get_or_insert_map(yjs::WORD_DOC_ROOT_KEY);
        let mut txn = doc.transact_mut();
        let Some(Out::YMap(meta)) = root.get(&txn, "meta") else {
          unreachable!()
        };
        meta.insert(
          &mut txn,
          "styles",
          Any::Map(Arc::new(HashMap::from([(
            "styles".to_string(),
            Any::Array(
              vec![Any::Map(Arc::new(HashMap::from([
                ("id".to_string(), Any::String("Normal".into())),
                (
                  "chr".to_string(),
                  Any::Map(Arc::new(HashMap::from([("size".to_string(), Any::from(24.0))]))),
                ),
              ])))]
              .into(),
            ),
          )]))),
        );
      }
      assert!(enforce_word_doc_tracked_changes(&base_bytes, &encode_delta(&doc, &sv)).is_err());
    }

    // 5. Swapping text inside an existing `rev-1` `ins` run without creating a new ins/del.
    {
      let (doc, base_bytes) = seed_tracked_doc(true);
      let sv = doc.transact().state_vector();
      {
        let root = doc.get_or_insert_map(yjs::WORD_DOC_ROOT_KEY);
        let mut txn = doc.transact_mut();
        let Some(Out::YMap(stories)) = root.get(&txn, "stories") else {
          unreachable!()
        };
        let Some(Out::YMap(body)) = stories.get(&txn, "body") else {
          unreachable!()
        };
        let Some(Out::YMap(blocks)) = body.get(&txn, "blocks") else {
          unreachable!()
        };
        let Some(Out::YMap(p1)) = blocks.get(&txn, "p1") else {
          unreachable!()
        };
        let Some(Out::YText(t1)) = p1.get(&txn, "text") else {
          unreachable!()
        };
        t1.remove_range(&mut txn, 11, 1);
        t1.insert_with_attributes(
          &mut txn,
          11,
          "?",
          HashMap::from([(Arc::from("ins"), Any::String("rev-1".into()))]),
        );
      }
      assert!(enforce_word_doc_tracked_changes(&base_bytes, &encode_delta(&doc, &sv)).is_err());
    }

    // 6. Turning `trackChanges` from true -> false.
    {
      let (doc, base_bytes) = seed_tracked_doc(true);
      let sv = doc.transact().state_vector();
      {
        let root = doc.get_or_insert_map(yjs::WORD_DOC_ROOT_KEY);
        let mut txn = doc.transact_mut();
        let Some(Out::YMap(meta)) = root.get(&txn, "meta") else {
          unreachable!()
        };
        meta.insert(
          &mut txn,
          "settings",
          Any::Map(Arc::new(HashMap::from([
            ("trackChanges".to_string(), Any::Bool(false)),
            ("protection".to_string(), Any::String("trackedChanges".into())),
          ]))),
        );
      }
      assert!(enforce_word_doc_tracked_changes(&base_bytes, &encode_delta(&doc, &sv)).is_err());
    }
  }
}
