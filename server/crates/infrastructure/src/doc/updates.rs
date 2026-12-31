// SPDX-License-Identifier: AGPL-3.0-or-later
//! [`DocUpdateStore`] implementation and transactional update/placement helpers for [`SqlxDocStore`].

use std::collections::BTreeSet;

use async_trait::async_trait;
use sha2::{Digest, Sha256};
use sqlx::Row;
use tracing::{info, instrument, trace};
use uuid::Uuid;

use myoxus_application::auth::{AuthError, AuthResult};
use myoxus_application::doc::{
  DocContentMutationCommit, DocRevisionCheckedUpdateOutcome, DocUpdate, DocUpdatePersistenceOutcome,
  DocUpdatePersistenceResult, DocUpdateStore, DocUpdateWrite, DocWriteTarget, InitialDocumentProvenanceSource,
  PageLifecycleDelta, canonical_yjs_revision, resolve_initial_document_provenance,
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
