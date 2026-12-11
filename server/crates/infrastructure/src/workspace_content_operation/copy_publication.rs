// SPDX-License-Identifier: AGPL-3.0-or-later
//! PostgreSQL copy-publication repository and copy document helpers.

use std::collections::BTreeSet;
use std::sync::Arc;

use async_trait::async_trait;
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Postgres, Transaction};
use tracing::{Instrument, error, instrument, warn};
use uuid::Uuid;

use myoxus_application::auth::{AuthError, AuthResult};
use myoxus_application::ports::BlobStoragePort;
use myoxus_application::workspace_content_operation::MAX_DIAGNOSTIC_INSTANCE_ID_BYTES;
use myoxus_application::workspace_content_operation::publication::{
  WorkspaceContentCopyPublicationBatch, WorkspaceContentCopyPublicationPort, WorkspaceContentPublicationObject,
};
use myoxus_application::workspace_content_operation::reconcile::WorkspaceContentReconcileAction;
use myoxus_domain::entities::{DocumentMetadataProjection, DocumentMetadataSource};
use myoxus_domain::workspace_content_operation::{
  WorkspaceContentErrorCode, WorkspaceContentOperationKind, WorkspaceContentOperationRecord,
  WorkspaceContentOperationStatus, WorkspaceContentResourceKind, WorkspaceContentResourceRef,
};

use crate::workspace_database::PgDatabaseRepository;
use crate::workspace_tags::PgWorkspaceTagRepository;

use super::move_publication::{load_full_move_doc, lock_reuse_target, materialize_operation_tag, parse_move_uuid};
use super::operation_control::{
  PgWorkspaceContentOperationRepository, RECORD_COLUMNS, RECORD_SELECT, apply_operation_memberships,
  cleanup_operation_blob_keys, ensure_system_document, map_record, materialize_operation_blobs,
  operation_publication_receipt, parse_target_uuid, persist_materialization_cleanup_failure, port_error_kind,
  publication_database_error, publication_failure, publication_tag_error, publish_operation_blob_catalog,
  publish_operation_overviews, verify_operation_blob_quota, verify_publication_manifest,
};

/// Singular SQL/object-store publication boundary for a staged XWS Copy.
///
/// Final blob bytes are prewritten under deterministic keys because object
/// storage cannot join a PostgreSQL transaction. They become product-visible
/// only when the matching `blobs` metadata row commits. Any pre-commit failure
/// removes only bytes created by this attempt; every canonical SQL row,
/// operation transition and durable fanout intent commits together.
pub struct PgWorkspaceContentCopyPublicationRepository {
  pool: PgPool,
  database_templates: Arc<myoxus_application::database::DatabaseStarterTemplateCatalog>,
  storage: Arc<dyn BlobStoragePort>,
  default_workspace_quota_mb: u64,
}

impl PgWorkspaceContentCopyPublicationRepository {
  pub fn new(
    pool: PgPool,
    storage: Arc<dyn BlobStoragePort>,
    database_templates: Arc<myoxus_application::database::DatabaseStarterTemplateCatalog>,
  ) -> Self {
    Self {
      pool,
      database_templates,
      storage,
      default_workspace_quota_mb: 0,
    }
  }

  pub fn with_quota_config(mut self, default_workspace_quota_mb: u64) -> Self {
    self.default_workspace_quota_mb = default_workspace_quota_mb;
    self
  }
}

impl PgWorkspaceContentCopyPublicationRepository {
  #[instrument(skip_all, fields(operation_id = %batch.operation.id))]
  async fn publish_copy_in_phase(
    &self,
    batch: WorkspaceContentCopyPublicationBatch,
    diagnostic_instance_id: &str,
    phase: &mut &'static str,
    cleanup_required: &mut bool,
  ) -> AuthResult<WorkspaceContentOperationRecord> {
    if batch.operation.kind != WorkspaceContentOperationKind::Copy
      || batch.operation.status != WorkspaceContentOperationStatus::Running
      || !PgWorkspaceContentOperationRepository::validate_text(diagnostic_instance_id, MAX_DIAGNOSTIC_INSTANCE_ID_BYTES)
      || batch.objects.is_empty()
    {
      return Err(AuthError::InvalidInput(
        WorkspaceContentErrorCode::PublicationStateInvalid.as_str().to_string(),
      ));
    }
    myoxus_application::workspace_content_operation::reject_collection_mappings(&batch.mappings)?;
    let target_workspace_id = batch
      .operation
      .target_workspace_id
      .ok_or_else(|| AuthError::InvalidInput(WorkspaceContentErrorCode::TargetWorkspaceMissing.as_str().to_string()))?;

    let mut newly_written_blob_keys = BTreeSet::new();
    let blob_proofs = match materialize_operation_blobs(
      &self.pool,
      self.storage.as_ref(),
      &batch.operation,
      &batch.objects,
      phase,
      0,
      &mut newly_written_blob_keys,
    )
    .await
    {
      Ok(proofs) => proofs,
      Err(error) => {
        if cleanup_operation_blob_keys(
          &self.pool,
          self.storage.as_ref(),
          batch.operation.id,
          &newly_written_blob_keys,
        )
        .await
        .is_err()
        {
          *cleanup_required = true;
          error!(operation_id = %batch.operation.id, phase = "compensation", cause = WorkspaceContentErrorCode::BlobCompensationFailed.as_str(), "workspace_content.compensation_failed");
        }
        return Err(error);
      }
    };

    *phase = "publication";
    let publication = async {
      let mut tx = self
        .pool
        .begin()
        .await
        .map_err(PgWorkspaceContentOperationRepository::storage)?;
      PgDatabaseRepository::capture_catalog_admission(&mut tx, &self.database_templates)
        .await.map_err(publication_database_error)?;
      let row = sqlx::query(sqlx::AssertSqlSafe(format!("{RECORD_SELECT} WHERE id = $1 FOR UPDATE")))
        .bind(batch.operation.id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(PgWorkspaceContentOperationRepository::storage)?
        .ok_or_else(|| AuthError::NotFound(WorkspaceContentErrorCode::OperationMissing.as_str().to_string()))?;
      let durable = map_record(&row)?;
      if durable.status == WorkspaceContentOperationStatus::Succeeded {
        let replay_matches: bool =
          sqlx::query_scalar(
            r#"
          SELECT EXISTS (
            SELECT 1
            FROM workspace_content_publications
            WHERE kind='copy' AND operation_id = $1
              AND target_workspace_id = $2
              AND lower(manifest_hash) = lower($3)
              AND preview_revision IS NOT DISTINCT FROM $4
              AND resource_count = $5
          )
          "#,
          )
          .bind(batch.operation.id)
          .bind(target_workspace_id)
          .bind(&batch.operation.manifest_hash)
          .bind(&batch.operation.preview_revision)
          .bind(i32::try_from(batch.objects.len()).map_err(|_| {
            AuthError::InvalidInput(WorkspaceContentErrorCode::ResourceCountInvalid.as_str().to_string())
          })?)
          .fetch_one(&mut *tx)
          .await
          .map_err(PgWorkspaceContentOperationRepository::storage)?;
        if replay_matches {
          tx.commit()
            .await
            .map_err(PgWorkspaceContentOperationRepository::storage)?;
          return Ok(durable);
        }
      }
      if durable != batch.operation {
        return Err(AuthError::InvalidInput(
          WorkspaceContentErrorCode::PublicationTerminalConflict.as_str().to_string(),
        ));
      }
      verify_publication_manifest(&mut tx, &batch).await?;
      verify_operation_blob_quota(&mut tx, target_workspace_id, &blob_proofs, self.default_workspace_quota_mb).await?;
      apply_operation_memberships(&mut tx, batch.operation.id, target_workspace_id).await?;

      for object in &batch.objects {
        if let WorkspaceContentPublicationObject::Reconciled { resource, envelope } = object {
          match (resource.kind(), envelope.action) {
            (WorkspaceContentResourceKind::Tag, action) => {
              let mut tag = envelope.source_tag()?;
              tag.id = parse_target_uuid(resource, "Tag")?;
              tag.workspace_id = target_workspace_id;
              tag.name = envelope.target_name.clone();
              materialize_operation_tag(&mut tx, &tag, batch.operation.actor_id,
                action == WorkspaceContentReconcileAction::Reuse).await?;
            }
            (WorkspaceContentResourceKind::Database, WorkspaceContentReconcileAction::Reuse) => {
              lock_reuse_target(&mut tx, resource).await?;
            }
            _ => {
              return Err(AuthError::InvalidInput(
                WorkspaceContentErrorCode::SelectedResourceUnsupported.as_str().to_string(),
              ));
            }
          }
        }
      }

      let mut tag_assignments = Vec::new();
      let mut doc_updates = Vec::new();
      for object in &batch.objects {
        let WorkspaceContentPublicationObject::Document {
          resource,
          internal_doc_id,
          title,
          yjs_update,
          metadata,
          tag_ids,
        } = object
        else {
          continue;
        };
        if resource.workspace_id() != target_workspace_id {
          return Err(AuthError::InvalidInput(
            WorkspaceContentErrorCode::MappingPlanInvalid.as_str().to_string(),
          ));
        }
        let projection: DocumentMetadataProjection = serde_json::from_value(metadata.clone()).map_err(|_| {
          AuthError::InvalidInput(WorkspaceContentErrorCode::DocumentMetadataInvalid.as_str().to_string())
        })?;
        if projection.doc_id != *internal_doc_id || projection.workspace_id != target_workspace_id {
          return Err(AuthError::InvalidInput(
            WorkspaceContentErrorCode::DocumentMetadataInvalid.as_str().to_string(),
          ));
        }
        insert_copy_document(
          &mut tx,
          target_workspace_id,
          batch.operation.actor_id,
          resource.resource_id(),
          *internal_doc_id,
          title,
          yjs_update,
          &projection,
        )
        .await?;
        tag_assignments.push((*internal_doc_id, tag_ids.clone()));
        doc_updates.push((*internal_doc_id, 1_i64));
      }

      for (doc_id, tag_ids) in tag_assignments {
        // These references are carried by the verified source snapshot. Retain
        // archived source assignments while checking mapped target identities
        // under catalog locks in the existing publication transaction.
        PgWorkspaceTagRepository::validate_references_in_tx(&mut tx, target_workspace_id, &tag_ids, &tag_ids)
          .await
          .map_err(publication_tag_error)?;
        for (position, tag_id) in tag_ids.iter().enumerate() {
          PgWorkspaceTagRepository::insert_document_assignment_in_tx(
            &mut tx,
            target_workspace_id,
            doc_id,
            *tag_id,
            i32::try_from(position)
              .map_err(|_| AuthError::InvalidInput(WorkspaceContentErrorCode::ResourceCountInvalid.as_str().into()))?,
            Some(batch.operation.actor_id),
          )
          .await
          .map_err(PgWorkspaceContentOperationRepository::storage)?;
        }
      }

      for object in &batch.objects {
        match object {
          WorkspaceContentPublicationObject::Database {
resource,
            envelope,
            bundle,
          } if envelope.action == WorkspaceContentReconcileAction::Create => {
            if resource.workspace_id() != target_workspace_id {
              return Err(AuthError::InvalidInput(
                WorkspaceContentErrorCode::DatabaseSnapshotInvalid.as_str().to_string(),
              ));
            }
            let source_database_id = if bundle.database.managed_installation.is_some() {
              Some(parse_move_uuid(envelope.source.resource_id(), "Database")?)
            } else { None };
            PgDatabaseRepository::publish_workspace_content_database_identity(
              &mut tx, envelope.source.workspace_id(), source_database_id, bundle,
            ).await?;
          }
          WorkspaceContentPublicationObject::Database {
resource, envelope, .. }
            if envelope.action == WorkspaceContentReconcileAction::Reuse =>
          {
            lock_reuse_target(&mut tx, resource).await?;
          }
          WorkspaceContentPublicationObject::Organizer { update, .. } => {
            let key = format!("db${target_workspace_id}$folders");
            let doc_id = ensure_system_document(
              &mut tx,
              batch.operation.id,
              target_workspace_id,
              &key,
              batch.operation.actor_id,
            )
            .await?;
            let sequence = append_copy_update(&mut tx, doc_id, target_workspace_id, update).await?;
            doc_updates.push((doc_id, sequence));
          }
          _ => {}
        }
      }

      // Browser discovery and route resolution read meta.pages, not SQL docs.
      // Publish the directory in the same transaction as content and broadcast
      // it through the existing outbox before reporting Copy as successful.
      let copied_pages = batch
        .objects
        .iter()
        .filter_map(|object| match object {
          WorkspaceContentPublicationObject::Document { resource, title, .. } => {
            Some((resource.resource_id().to_string(), title.clone()))
          }
          _ => None,
        })
        .collect::<Vec<_>>();
      if !copied_pages.is_empty() {
        let target_root = load_full_move_doc(&mut tx, target_workspace_id, target_workspace_id).await?;
        let update = yjs::add_pages_to_root_doc(&[target_root], &copied_pages)
          .map_err(|_| AuthError::Storage(WorkspaceContentErrorCode::OrganizerDecode.as_str().to_string()))?;
        if update.is_empty() {
          return Err(publication_failure(WorkspaceContentErrorCode::CopyTargetPageDirectoryChanged));
        }
        let sequence = append_copy_update(&mut tx, target_workspace_id, target_workspace_id, &update).await?;
        doc_updates.push((target_workspace_id, sequence));
      }

      for object in &batch.objects {
        if let WorkspaceContentPublicationObject::Database {
envelope, bundle, .. } = object
          && envelope.action == WorkspaceContentReconcileAction::Create {
          PgDatabaseRepository::publish_workspace_content_database_contents(
            &mut tx, target_workspace_id, batch.operation.actor_id, bundle,
          ).await?;
        }
      }

      publish_operation_overviews(&mut tx, &batch.operation, &batch.mappings, None, None).await?;
      publish_operation_blob_catalog(&mut tx, target_workspace_id, &blob_proofs).await?;

      for (doc_id, sequence) in &doc_updates {
        sqlx::query(
          r#"
          INSERT INTO outbox_events
            (id, aggregate_type, aggregate_id, event_type, payload, created_at)
          VALUES ($1, 'doc', $2, 'workspace_doc_broadcast', $3, now())
          ON CONFLICT (id) DO NOTHING
          "#,
        )
        .bind(Uuid::new_v5(
          &batch.operation.id,
          format!("workspace-doc-broadcast:{doc_id}:{sequence}").as_bytes(),
        ))
        .bind(doc_id.to_string())
        .bind(serde_json::json!({
          "workspaceId": target_workspace_id,
          "docId": doc_id,
          "sequence": sequence,
          "actorUserId": batch.operation.actor_id,
        }))
        .execute(&mut *tx)
        .await
        .map_err(PgWorkspaceContentOperationRepository::storage)?;
      }
      let resources = publication_resources(&batch);
      sqlx::query(
        r#"
        INSERT INTO outbox_events
          (id, aggregate_type, aggregate_id, event_type, payload, created_at)
        VALUES ($1, 'workspace_content_operation', $2, 'workspace_content_published', $3, now())
        ON CONFLICT (id) DO NOTHING
        "#,
      )
      .bind(Uuid::new_v5(&batch.operation.id, b"workspace-content-published"))
      .bind(batch.operation.id.to_string())
      .bind(serde_json::json!({
        "operationId": batch.operation.id,
        "targetWorkspaceId": target_workspace_id,
        "resources": resources,
      }))
      .execute(&mut *tx)
      .await
      .map_err(PgWorkspaceContentOperationRepository::storage)?;

      sqlx::query(
        r#"
        INSERT INTO workspace_content_publications
          (kind, operation_id, target_workspace_id, manifest_hash, preview_revision,
           resource_count, diagnostic_instance_id)
        VALUES ('copy', $1, $2, $3, $4, $5, $6)
        "#,
      )
      .bind(batch.operation.id)
      .bind(target_workspace_id)
      .bind(&batch.operation.manifest_hash)
      .bind(&batch.operation.preview_revision)
      .bind(
        i32::try_from(batch.objects.len())
          .map_err(|_| AuthError::InvalidInput(WorkspaceContentErrorCode::ResourceCountInvalid.as_str().to_string()))?,
      )
      .bind(diagnostic_instance_id)
      .execute(&mut *tx)
      .await
      .map_err(PgWorkspaceContentOperationRepository::storage)?;
      sqlx::query(
        "UPDATE workspace_content_operation_staging
         SET publication_status = 'published'
         WHERE operation_id = $1 AND publication_status = 'staged'",
      )
      .bind(batch.operation.id)
      .execute(&mut *tx)
      .await
      .map_err(PgWorkspaceContentOperationRepository::storage)?;
      let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE workspace_content_operations
         SET status = 'succeeded', diagnostic_instance_id = $2,
             error_code = NULL, error_message = NULL, error_phase = NULL, updated_at = now()
         WHERE id = $1 AND status = 'running'
         RETURNING {RECORD_COLUMNS}"
      )))
      .bind(batch.operation.id)
      .bind(diagnostic_instance_id)
      .fetch_optional(&mut *tx)
      .await
      .map_err(PgWorkspaceContentOperationRepository::storage)?
      .ok_or_else(|| publication_failure(WorkspaceContentErrorCode::PublicationTerminalConflict))?;
      let published = map_record(&row)?;
      tx.commit()
        .await
        .map_err(PgWorkspaceContentOperationRepository::storage)?;
      Ok(published)
    }
    .instrument(tracing::info_span!("workspace_content.phase", operation_id = %batch.operation.id, operation_kind = batch.operation.kind.as_str(), phase = "publication"))
    .await;

    let published = match publication {
      Ok(record) => record,
      Err(error) => {
        // Commit transport failure is not proof of rollback. Locking the
        // operation row waits for the authoritative transaction outcome.
        match operation_publication_receipt(&self.pool, batch.operation.id).await {
          Ok(Some(committed)) => return Ok(committed),
          Ok(None) => {}
          Err(receipt_error) => {
            myoxus_application::workspace_content_operation::record_operation_failure(
              batch.operation.id,
              Some(batch.operation.kind),
              "publication_receipt",
              &receipt_error,
            );
            *cleanup_required = true;
            return Err(error);
          }
        }
        // Compensation may itself fail. Record the originating publication
        // cause before attempting it, not only the later cleanup failure.
        let cause = match &error {
          AuthError::InvalidInput(message) => WorkspaceContentErrorCode::parse(message).map(|code| code.as_str()),
          _ => None,
        };
        error!(operation_id = %batch.operation.id, phase = "publication", cause, "workspace_content.publication_aborted");
        if let Err(cleanup_error) = cleanup_operation_blob_keys(
          &self.pool,
          self.storage.as_ref(),
          batch.operation.id,
          &newly_written_blob_keys,
        )
        .await
        {
          *cleanup_required = true;
          myoxus_application::workspace_content_operation::record_operation_failure(
            batch.operation.id,
            Some(batch.operation.kind),
            "compensation",
            &cleanup_error,
          );
        }
        return Err(error);
      }
    };

    // Staging cleanup is deliberately post-commit. Failure cannot roll back or
    // hide the canonical publication and remains explicitly retryable.
    for entry in &batch.staging_entries {
      match self.storage.delete_blob(entry.object_key()).await {
        Ok(()) => {
          if let Err(error) = sqlx::query(
            "UPDATE workspace_content_operation_staging
             SET publication_status = 'deleted'
             WHERE operation_id = $1 AND sequence = $2 AND publication_status = 'published'",
          )
          .bind(batch.operation.id)
          .bind(entry.sequence)
          .execute(&self.pool)
          .await
          {
            let _ = PgWorkspaceContentOperationRepository::storage(error);
            warn!(
              operation_id = %batch.operation.id,
              staging_sequence = entry.sequence,
              phase = "staging_cleanup_persistence",
              "workspace content staging object was deleted but cleanup state could not be persisted"
            );
          }
        }
        Err(delete_error) => {
          if let Err(status_error) = sqlx::query(
            "UPDATE workspace_content_operation_staging
             SET publication_status = 'cleanup_required'
             WHERE operation_id = $1 AND sequence = $2 AND publication_status = 'published'",
          )
          .bind(batch.operation.id)
          .bind(entry.sequence)
          .execute(&self.pool)
          .await
          {
            let _ = PgWorkspaceContentOperationRepository::storage(status_error);
            warn!(
              operation_id = %batch.operation.id,
              staging_sequence = entry.sequence,
              phase = "staging_cleanup",
              error_kind = port_error_kind(&delete_error),
              "workspace content staging cleanup and retry-state persistence failed"
            );
          } else {
            warn!(
              operation_id = %batch.operation.id,
              staging_sequence = entry.sequence,
              phase = "staging_cleanup",
              error_kind = port_error_kind(&delete_error),
              "workspace content staging cleanup remains retryable"
            );
          }
        }
      }
    }
    Ok(published)
  }
}

#[async_trait]
impl WorkspaceContentCopyPublicationPort for PgWorkspaceContentCopyPublicationRepository {
  async fn publish_copy(
    &self,
    batch: WorkspaceContentCopyPublicationBatch,
    diagnostic_instance_id: &str,
  ) -> myoxus_application::workspace_content_operation::WorkspaceContentExecutionResult<WorkspaceContentOperationRecord>
  {
    // Keep the original dependency failure and the last reached boundary;
    // the private helper remains the sole materialization/SQL implementation.
    let mut phase = "typed_plan";
    let mut cleanup_required = false;
    let operation_id = batch.operation.id;
    match self
      .publish_copy_in_phase(batch, diagnostic_instance_id, &mut phase, &mut cleanup_required)
      .await
    {
      Ok(record) => Ok(record),
      Err(error) => {
        let failure =
          myoxus_application::workspace_content_operation::WorkspaceContentExecutionError::at_phase(error, phase);
        if cleanup_required {
          persist_materialization_cleanup_failure(&self.pool, operation_id, &failure.failure).await;
        }
        Err(failure)
      }
    }
  }
}

#[expect(
  clippy::too_many_arguments,
  reason = "the transactional insert keeps copied identity and projection values explicit"
)]
pub(super) async fn insert_copy_document(
  tx: &mut Transaction<'_, Postgres>,
  workspace_id: Uuid,
  actor_id: Uuid,
  external_id: &str,
  doc_id: Uuid,
  title: &str,
  yjs_update: &[u8],
  projection: &DocumentMetadataProjection,
) -> AuthResult<()> {
  let field = |key: &str| {
    projection
      .fields
      .iter()
      .find(|field| field.key == key && field.source == DocumentMetadataSource::Document)
  };
  let reference = |key: &str| {
    field(key)
      .and_then(|field| field.reference.as_ref())
      .map(|value| value.id)
  };
  let timestamp = |key: &str| field(key).and_then(|field| field.timestamp_value);
  let text = |key: &str| field(key).and_then(|field| field.text_value.clone());
  let responsible_user_id = field("responsible").and_then(|field| field.user_id);
  if let Some(user_id) = responsible_user_id {
    let valid: bool = sqlx::query_scalar("SELECT document_metadata_is_valid_responsible_user($1, $2)")
      .bind(workspace_id)
      .bind(user_id)
      .fetch_one(&mut **tx)
      .await
      .map_err(PgWorkspaceContentOperationRepository::storage)?;
    if !valid {
      return Err(AuthError::InvalidInput(
        WorkspaceContentErrorCode::OwnershipUnsupported.as_str().to_string(),
      ));
    }
  }
  // Preserve explicit technical `doc_kind`, except user copies of read-only
  // `guide` introductions become editable ordinary `content` documents.
  let copied_doc_kind = match projection.doc_kind {
    myoxus_domain::entities::DocKind::Guide => myoxus_domain::entities::DocKind::Content,
    other => other,
  };
  sqlx::query(
    r#"
    INSERT INTO docs (
      id, external_id, workspace_id, title, is_workspace_root, doc_kind, default_role,
      created_by, updated_by, created_at, updated_at,
      status_id, document_type_id, classification_id, retention_policy_id,
      language_id, responsible_user_id, document_number, review_due_at,
      valid_from, valid_until, journal_date, metadata_revision,
      metadata_updated_at, metadata_updated_by,
      status_source, document_type_source, classification_source,
      retention_policy_source, language_source, responsible_source
    )
    VALUES (
      $1, $2, $3, $4, false, $23, 'viewer',
      $5, $5, now(), now(),
      $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, 1,
      now(), $5,
      $17, $18, $19, $20, $21, $22
    )
    "#,
  )
  .bind(doc_id)
  .bind(external_id)
  .bind(workspace_id)
  .bind(title)
  .bind(actor_id)
  .bind(reference("status"))
  .bind(reference("documentType"))
  .bind(reference("classification"))
  .bind(reference("retentionPolicy"))
  .bind(reference("language"))
  .bind(responsible_user_id)
  .bind(text("documentNumber"))
  .bind(timestamp("reviewDueAt"))
  .bind(timestamp("validFrom"))
  .bind(timestamp("validUntil"))
  .bind(projection.journal.journal_date)
  .bind(metadata_source(field("status")))
  .bind(metadata_source(field("documentType")))
  .bind(metadata_source(field("classification")))
  .bind(metadata_source(field("retentionPolicy")))
  .bind(metadata_source(field("language")))
  .bind(metadata_source(field("responsible")))
  .bind(copied_doc_kind.as_str())
  .execute(&mut **tx)
  .await
  .map_err(PgWorkspaceContentOperationRepository::storage)?;

  let payload_hash = Sha256::digest(yjs_update).to_vec();
  sqlx::query(
    "INSERT INTO doc_updates (doc_id, workspace_id, payload, sequence, payload_sha256)
     VALUES ($1, $2, $3, 1, $4)",
  )
  .bind(doc_id)
  .bind(workspace_id)
  .bind(yjs_update)
  .bind(payload_hash)
  .execute(&mut **tx)
  .await
  .map_err(PgWorkspaceContentOperationRepository::storage)?;
  sqlx::query("INSERT INTO doc_user_permissions (user_id, doc_id, role) VALUES ($1, $2, 'Owner')")
    .bind(actor_id)
    .bind(doc_id)
    .execute(&mut **tx)
    .await
    .map_err(PgWorkspaceContentOperationRepository::storage)?;

  for audience in projection
    .audience
    .iter()
    .filter(|audience| audience.source == DocumentMetadataSource::Document)
  {
    sqlx::query(
      "INSERT INTO doc_audience_assignment
         (doc_id, audience_id, source, assigned_by)
       VALUES ($1, $2, 'document', $3)",
    )
    .bind(doc_id)
    .bind(audience.value.id)
    .bind(actor_id)
    .execute(&mut **tx)
    .await
    .map_err(PgWorkspaceContentOperationRepository::storage)?;
  }
  if copied_doc_kind == myoxus_domain::entities::DocKind::Template
    && let Some(template) = &projection.template
  {
    // Workspace template instances are source-owned. A copied document keeps
    // its global template/revision provenance but must not point back into the
    // source workspace's managed instance.
    let state = if template.instance_id.is_some() {
      "detached"
    } else {
      template.state.as_str()
    };
    sqlx::query(
      r#"
      INSERT INTO document_template_state
        (doc_id, template_id, revision_id, instance_id, state, source, updated_by)
      VALUES ($1, $2, $3, $4, $5, 'document', $6)
      "#,
    )
    .bind(doc_id)
    .bind(template.template_id)
    .bind(template.revision_id)
    .bind(Option::<Uuid>::None)
    .bind(state)
    .bind(actor_id)
    .execute(&mut **tx)
    .await
    .map_err(PgWorkspaceContentOperationRepository::storage)?;
  }
  if let Some(presentation) = &projection.presentation {
    sqlx::query(
      r#"
      INSERT INTO document_presentation_state
        (doc_id, primary_mode, page_width, edgeless_color_theme, updated_by)
      VALUES ($1, $2, $3, $4, $5)
      "#,
    )
    .bind(doc_id)
    .bind(&presentation.primary_mode)
    .bind(&presentation.page_width)
    .bind(&presentation.edgeless_color_theme)
    .bind(actor_id)
    .execute(&mut **tx)
    .await
    .map_err(PgWorkspaceContentOperationRepository::storage)?;
  }
  if let Some(integration_type) = projection
    .integration
    .as_ref()
    .and_then(|integration| integration.integration_type.as_deref())
  {
    sqlx::query(
      "INSERT INTO document_integration_state
         (doc_id, integration_type, updated_by)
       VALUES ($1, $2, $3)",
    )
    .bind(doc_id)
    .bind(integration_type)
    .bind(actor_id)
    .execute(&mut **tx)
    .await
    .map_err(PgWorkspaceContentOperationRepository::storage)?;
  }
  Ok(())
}

pub(super) fn metadata_source(field: Option<&myoxus_domain::entities::DocumentMetadataFieldValue>) -> &'static str {
  field
    .map(|field| field.source.as_storage())
    .unwrap_or(DocumentMetadataSource::Fallback.as_storage())
}

pub(super) async fn append_copy_update(
  tx: &mut Transaction<'_, Postgres>,
  doc_id: Uuid,
  workspace_id: Uuid,
  update: &[u8],
) -> AuthResult<i64> {
  let payload_hash = Sha256::digest(update).to_vec();
  let sequence = sqlx::query_scalar(
    r#"
    INSERT INTO doc_updates (doc_id, workspace_id, payload, sequence, payload_sha256)
    VALUES (
      $1, $2, $3,
      GREATEST(
        COALESCE((SELECT MAX(sequence) FROM doc_updates WHERE workspace_id = $2 AND doc_id = $1), 0),
        COALESCE((SELECT last_sequence FROM doc_snapshots WHERE workspace_id = $2 AND doc_id = $1), 0)
      ) + 1,
      $4
    )
    RETURNING sequence
    "#,
  )
  .bind(doc_id)
  .bind(workspace_id)
  .bind(update)
  .bind(payload_hash)
  .fetch_one(&mut **tx)
  .await
  .map_err(PgWorkspaceContentOperationRepository::storage)?;
  sqlx::query("UPDATE docs SET sync_state_vector_v1 = NULL WHERE id = $1 AND workspace_id = $2")
    .bind(doc_id)
    .bind(workspace_id)
    .execute(&mut **tx)
    .await
    .map_err(PgWorkspaceContentOperationRepository::storage)?;
  Ok(sequence)
}

pub(super) fn publication_resources(batch: &WorkspaceContentCopyPublicationBatch) -> Vec<WorkspaceContentResourceRef> {
  let mut resources = BTreeSet::new();
  for mapping in &batch.mappings {
    resources.insert(mapping.source.clone());
    resources.insert(mapping.target.clone());
  }
  resources.into_iter().collect()
}
