// SPDX-License-Identifier: AGPL-3.0-or-later
//! PostgreSQL move-publication repository, revision/tag manifests, and move helpers.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use async_trait::async_trait;
use chrono::Utc;
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Postgres, Row, Transaction};
use tracing::{Instrument, error, instrument, warn};
use uuid::Uuid;

use myoxus_application::auth::{AuthError, AuthResult};
use myoxus_application::organizer::OrganizerSnapshot;
use myoxus_application::ports::{BlobStoragePort, PortError};
use myoxus_application::workspace_content_operation::authorization::WorkspaceContentMemberRevision;
use myoxus_application::workspace_content_operation::move_publication::{
  MOVE_TAG_MANIFEST_VERSION, WorkspaceContentMoveBlobRevision, WorkspaceContentMoveDatabaseRevision,
  WorkspaceContentMoveDocumentRevision, WorkspaceContentMoveOrganizerRevision, WorkspaceContentMovePublicationBatch,
  WorkspaceContentMovePublicationPort, WorkspaceContentMoveRevisionManifest, WorkspaceContentMoveRevisionManifestPort,
  WorkspaceContentMoveTagLineage, WorkspaceContentMoveTagManifest, WorkspaceContentMoveTagPosition,
  WorkspaceContentMoveWorkspaceRevision, WorkspaceContentRecipientSnapshot, WorkspaceContentRecipientSnapshotPort,
};
use myoxus_application::workspace_content_operation::publication::WorkspaceContentPublicationObject;
use myoxus_application::workspace_content_operation::{
  MAX_DIAGNOSTIC_INSTANCE_ID_BYTES, MAX_PREVIEW_REVISION_BYTES, WorkspaceContentOperationRequest,
  WorkspaceContentOperationSelection,
};
use myoxus_domain::workspace_content_operation::{
  WorkspaceContentErrorCode, WorkspaceContentIdMapping, WorkspaceContentOperationKind, WorkspaceContentOperationRecord,
  WorkspaceContentOperationStatus, WorkspaceContentResourceKind, WorkspaceContentResourceRef,
};
use myoxus_domain::workspace_tags::WorkspaceTag;

use crate::workspace_database::PgDatabaseRepository;
use crate::workspace_tags::PgWorkspaceTagRepository;

use super::copy_publication::append_copy_update;
use super::extract::verify_extract_target;
use super::operation_control::{
  PgWorkspaceContentOperationRepository, RECORD_COLUMNS, RECORD_SELECT, apply_operation_memberships,
  cleanup_operation_blob_keys, ensure_system_document, hash_values, make_resource, map_record,
  materialize_operation_blobs, operation_publication_receipt, parse_target_uuid,
  persist_materialization_cleanup_failure, port_error_kind, publication_database_error, publication_failure,
  publication_repository_error, publication_storage, publication_tag_error, publication_transaction_retry_cause,
  publish_operation_blob_catalog, publish_operation_overviews, verify_operation_blob_and_doc_quota,
  workspace_overview_state, workspace_role_name,
};
use super::redirect::{resolve_document_reference_in_tx, resolve_resource_reference_in_tx};
use super::{git_handoff, git_undo};

pub(super) fn move_recipient_snapshot_revision(
  source_workspace_id: Uuid,
  source_workspace_name: &str,
  recipients: &[(Uuid, String)],
) -> String {
  let mut digest = Sha256::new();
  digest.update(source_workspace_id.as_bytes());
  digest.update(source_workspace_name.as_bytes());
  for (user_id, role) in recipients {
    digest.update(user_id.as_bytes());
    digest.update([0]);
    digest.update(role.as_bytes());
    digest.update([0xff]);
  }
  hex::encode(digest.finalize())
}

/// Identity-preserving SQL/object-store publication boundary for Move.
pub struct PgWorkspaceContentMovePublicationRepository {
  pool: PgPool,
  database_templates: Arc<myoxus_application::database::DatabaseStarterTemplateCatalog>,
  capture_config: Option<crate::document_version::ConfigValuesReader>,
  storage: Arc<dyn BlobStoragePort>,
  default_workspace_quota_mb: u64,
}

impl PgWorkspaceContentMovePublicationRepository {
  pub fn new(
    pool: PgPool,
    storage: Arc<dyn BlobStoragePort>,
    database_templates: Arc<myoxus_application::database::DatabaseStarterTemplateCatalog>,
  ) -> Self {
    Self {
      pool,
      database_templates,
      capture_config: None,
      storage,
      default_workspace_quota_mb: 0,
    }
  }

  pub fn with_config_values_reader(mut self, reader: crate::document_version::ConfigValuesReader) -> Self {
    self.capture_config = Some(reader);
    self
  }

  pub fn with_quota_config(mut self, default_workspace_quota_mb: u64) -> Self {
    self.default_workspace_quota_mb = default_workspace_quota_mb;
    self
  }
}

#[async_trait]
impl WorkspaceContentRecipientSnapshotPort for PgWorkspaceContentOperationRepository {
  #[instrument(skip(self), fields(%source_workspace_id, %actor_id))]
  async fn recipient_snapshot(
    &self,
    source_workspace_id: Uuid,
    actor_id: Uuid,
  ) -> AuthResult<WorkspaceContentRecipientSnapshot> {
    let source_workspace_name: String =
      sqlx::query_scalar("SELECT name FROM workspaces WHERE id = $1 AND deleted_at IS NULL")
        .bind(source_workspace_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(Self::storage)?
        .ok_or_else(|| AuthError::NotFound(WorkspaceContentErrorCode::SourceWorkspaceMissing.as_str().to_string()))?;
    let rows = sqlx::query(
      "SELECT user_id, role
       FROM workspace_effective_roles
       WHERE workspace_id = $1
       ORDER BY user_id",
    )
    .bind(source_workspace_id)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::storage)?;
    let mut recipients = rows
      .into_iter()
      .map(|row| (row.get::<Uuid, _>("user_id"), row.get::<String, _>("role")))
      .collect::<Vec<_>>();
    if !recipients.iter().any(|(user_id, _)| *user_id == actor_id) {
      let actor_exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM users WHERE id = $1)")
        .bind(actor_id)
        .fetch_one(&self.pool)
        .await
        .map_err(Self::storage)?;
      if !actor_exists {
        return Err(AuthError::NotFound(
          WorkspaceContentErrorCode::TransferForbidden.as_str().to_string(),
        ));
      }
      recipients.push((actor_id, "Actor".to_string()));
      recipients.sort_by_key(|(user_id, _)| *user_id);
    }
    Ok(WorkspaceContentRecipientSnapshot {
      revision: move_recipient_snapshot_revision(source_workspace_id, &source_workspace_name, &recipients),
      source_workspace_name,
      recipient_ids: recipients.into_iter().map(|(user_id, _)| user_id).collect(),
    })
  }
}

#[async_trait]
impl WorkspaceContentMoveRevisionManifestPort for PgWorkspaceContentOperationRepository {
  #[instrument(skip(self, operation, mappings), fields(operation_id = %operation.id, resource_count = mappings.len()))]
  async fn prepare_move_revision_manifest(
    &self,
    operation: &WorkspaceContentOperationRecord,
    mappings: &[WorkspaceContentIdMapping],
  ) -> AuthResult<WorkspaceContentMoveRevisionManifest> {
    if !matches!(
      operation.kind,
      WorkspaceContentOperationKind::Move | WorkspaceContentOperationKind::ExtractFolder
    ) || operation.status != WorkspaceContentOperationStatus::Running
      || mappings.is_empty()
    {
      return Err(Self::invalid(WorkspaceContentErrorCode::InventoryInvalid.as_str()));
    }
    myoxus_application::workspace_content_operation::reject_tag_relocation_mappings(mappings)?;
    let mut tx = self.pool.begin().await.map_err(Self::storage)?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
      .execute(&mut *tx)
      .await
      .map_err(Self::storage)?;
    let mut manifest = capture_move_revision_manifest(&mut tx, operation, mappings, false).await?;
    let manifest_value = serde_json::to_value(&manifest)
      .map_err(|_| AuthError::Storage(WorkspaceContentErrorCode::EncodingFailed.as_str().to_string()))?;
    let manifest_hash = hash_values(std::slice::from_ref(&manifest_value))?;
    let inserted = sqlx::query(
      "INSERT INTO workspace_content_move_revision_manifests
         (operation_id, manifest, manifest_hash)
       VALUES ($1, $2, $3)
       ON CONFLICT (operation_id) DO NOTHING",
    )
    .bind(operation.id)
    .bind(&manifest_value)
    .bind(&manifest_hash)
    .execute(&mut *tx)
    .await
    .map_err(Self::storage)?
    .rows_affected()
      == 1;
    if !inserted {
      let row = sqlx::query(
        "SELECT manifest, manifest_hash
         FROM workspace_content_move_revision_manifests
         WHERE operation_id = $1",
      )
      .bind(operation.id)
      .fetch_one(&mut *tx)
      .await
      .map_err(Self::storage)?;
      let stored_value: serde_json::Value = row.get("manifest");
      let stored: WorkspaceContentMoveRevisionManifest = serde_json::from_value(stored_value)
        .map_err(|_| Self::invalid(WorkspaceContentErrorCode::InventoryInvalid.as_str()))?;
      // JSONB may reorder object keys. Re-encode the typed contract in the
      // same order used when persisting its hash, not PostgreSQL's wire order.
      let canonical_stored = serde_json::to_value(&stored)
        .map_err(|_| Self::invalid(WorkspaceContentErrorCode::InventoryInvalid.as_str()))?;
      align_legacy_overview_manifest(&mut manifest, &stored, operation.kind, mappings)?;
      if let Some(code) =
        diagnose_move_manifest_changes(operation.id, operation.kind, "revision_manifest", &manifest, &stored)
      {
        return Err(publication_failure(code));
      }
      if !row
        .get::<String, _>("manifest_hash")
        .eq_ignore_ascii_case(&hash_values(&[canonical_stored])?)
      {
        return Err(publication_failure(
          WorkspaceContentErrorCode::MoveRevisionManifestReplayChanged,
        ));
      }
      manifest = stored;
    }
    tx.commit().await.map_err(Self::storage)?;
    Ok(manifest)
  }
}

impl PgWorkspaceContentMovePublicationRepository {
  #[instrument(skip_all, fields(operation_id = %batch.operation.id))]
  async fn publish_move_in_phase(
    &self,
    batch: WorkspaceContentMovePublicationBatch,
    diagnostic_instance_id: &str,
    phase: &mut &'static str,
    cleanup_required: &mut bool,
  ) -> AuthResult<WorkspaceContentOperationRecord> {
    let is_extract = batch.operation.kind == WorkspaceContentOperationKind::ExtractFolder;
    for (invalid, code) in [
      (
        !matches!(
          batch.operation.kind,
          WorkspaceContentOperationKind::Move | WorkspaceContentOperationKind::ExtractFolder
        ),
        WorkspaceContentErrorCode::PublicationKindInvalid,
      ),
      (
        batch.operation.status != WorkspaceContentOperationStatus::Running,
        WorkspaceContentErrorCode::PublicationStateInvalid,
      ),
      (
        batch.mappings.is_empty(),
        WorkspaceContentErrorCode::PublicationMappingsEmpty,
      ),
      (
        is_extract != batch.extract_source_folder_id.is_some(),
        WorkspaceContentErrorCode::ExtractFolderBindingInvalid,
      ),
      (
        !is_extract && !batch.staging_entries.is_empty(),
        WorkspaceContentErrorCode::PublicationStagingUnexpected,
      ),
      (
        !PgWorkspaceContentOperationRepository::validate_text(diagnostic_instance_id, MAX_DIAGNOSTIC_INSTANCE_ID_BYTES),
        WorkspaceContentErrorCode::DiagnosticInstanceInvalid,
      ),
    ] {
      if invalid {
        return Err(AuthError::InvalidInput(code.as_str().into()));
      }
    }
    myoxus_application::workspace_content_operation::reject_collection_mappings(&batch.mappings)?;
    myoxus_application::workspace_content_operation::reject_tag_relocation_mappings(&batch.mappings)?;
    if batch
      .revision_manifest
      .tags
      .as_ref()
      .is_none_or(|tags| tags.version != MOVE_TAG_MANIFEST_VERSION)
    {
      return Err(publication_failure(
        WorkspaceContentErrorCode::MoveTagLineageRequiresAFreshPreview,
      ));
    }
    if batch.revision_manifest.reference_plans.as_ref().is_none_or(|plans| {
      plans.len() != batch.revision_manifest.documents.len() || plans.iter().any(|plan| plan.validate().is_err())
    }) || batch
      .revision_manifest
      .documents
      .iter()
      .any(|doc| doc.reference_source_sha256.is_none())
    {
      return Err(publication_failure(
        WorkspaceContentErrorCode::MoveReferencesRequireAFreshPreview,
      ));
    }
    let source_workspace_id = batch.operation.source_workspace_id;
    let target_workspace_id = batch
      .operation
      .target_workspace_id
      .ok_or_else(|| AuthError::InvalidInput(WorkspaceContentErrorCode::TargetWorkspaceMissing.as_str().to_string()))?;
    if source_workspace_id == target_workspace_id {
      return Err(AuthError::InvalidInput(
        WorkspaceContentErrorCode::DistinctWorkspacesRequired
          .as_str()
          .to_string(),
      ));
    }
    myoxus_application::workspace_content_operation::preflight::validate_private_materialization_mappings(
      batch.operation.id,
      batch.operation.kind,
      target_workspace_id,
      &batch.mappings,
    )?;
    validate_move_recipient_intents(&batch)?;

    let mut blob_proofs = Vec::new();
    let mut newly_written_blob_keys = BTreeSet::new();
    let materialization: AuthResult<()> = async {
    for (blob_index, mapping) in batch.mappings.iter().filter(|mapping| mapping.source.kind() == WorkspaceContentResourceKind::Blob).enumerate() {
      *phase = "source_read";
      let metadata = sqlx::query("SELECT size, mime, checksum FROM blobs WHERE workspace_id=$1 AND key=$2 AND deleted_at IS NULL AND status='completed'")
        .bind(source_workspace_id).bind(mapping.source.resource_id()).fetch_optional(&self.pool).await
        .map_err(PgWorkspaceContentOperationRepository::storage)?
        .ok_or_else(|| AuthError::NotFound(WorkspaceContentErrorCode::SourceBlobMissing.as_str().into()))?;
      let source_key = if is_extract {
        batch.staging_entries.iter().find(|entry| entry.resource == mapping.target)
          .ok_or_else(|| AuthError::InvalidInput(WorkspaceContentErrorCode::BlobStagingEntryMissing.as_str().into()))?.object_key().to_string()
      } else { format!("{source_workspace_id}/{}", mapping.source.resource_id()) };
      let source = self.storage.read_blob(&source_key).await.map_err(|error| match error {
        PortError::NotFound(_) => AuthError::NotFound(WorkspaceContentErrorCode::SourceBlobMissing.as_str().into()),
        error => publication_storage(error),
      })?;
      let sha256 = hex::encode(Sha256::digest(&source.data));
      if metadata.get::<i64,_>("size") != i64::try_from(source.data.len()).unwrap_or(-1)
        || metadata.get::<Option<String>,_>("checksum").as_deref().is_some_and(|hash|
          hash.len() == 64 && hash.bytes().all(|value| value.is_ascii_hexdigit()) && !hash.eq_ignore_ascii_case(&sha256))
        || (is_extract && batch.staging_entries.iter().find(|entry| entry.resource == mapping.target)
          .is_none_or(|entry| entry.size_bytes != source.data.len() as i64 || !entry.content_hash().eq_ignore_ascii_case(&sha256)))
      {
        return Err(AuthError::InvalidInput(WorkspaceContentErrorCode::BlobIntegrityMismatch.as_str().into()));
      }
      let object = WorkspaceContentPublicationObject::Blob {
        resource: mapping.target.clone(), bytes: source.data, content_type: metadata.get("mime"),
      };
      blob_proofs.extend(materialize_operation_blobs(
        &self.pool, self.storage.as_ref(), &batch.operation, std::slice::from_ref(&object), phase,
        blob_index, &mut newly_written_blob_keys,
      ).await?);
    }
    Ok(())
    }.await;
    if let Err(error) = materialization {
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
      }
      return Err(error);
    }

    *phase = "publication";
    // Retry only PostgreSQL's transaction aborts, using the same admitted
    // manifest and materialized bytes. A changed content fence is never retried
    // or replaced by a later snapshot.
    let mut publication_attempt = 0;
    let publication = loop {
      publication_attempt += 1;
      let result = async {
        let mut tx = self
          .pool
          .begin()
          .await
          .map_err(PgWorkspaceContentOperationRepository::storage)?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL SERIALIZABLE")
          .execute(&mut *tx)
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
          let replay_matches: bool = if is_extract {
            sqlx::query_scalar(
              r#"
            SELECT EXISTS (
              SELECT 1
              FROM workspace_content_publications
              WHERE kind='extract_folder' AND operation_id = $1
                AND source_workspace_id = $2
                AND target_workspace_id = $3
                AND lower(manifest_hash) = lower($4)
                AND preview_revision IS NOT DISTINCT FROM $5
                AND resource_count = $6
                AND source_folder_id = $7
            )
            "#,
            )
            .bind(batch.operation.id)
            .bind(source_workspace_id)
            .bind(target_workspace_id)
            .bind(&batch.operation.manifest_hash)
            .bind(&batch.operation.preview_revision)
            .bind(i32::try_from(batch.mappings.len()).map_err(|_| {
              AuthError::InvalidInput(WorkspaceContentErrorCode::ResourceCountInvalid.as_str().to_string())
            })?)
            .bind(batch.extract_source_folder_id.as_deref())
            .fetch_one(&mut *tx)
            .await
            .map_err(PgWorkspaceContentOperationRepository::storage)?
          } else {
            sqlx::query_scalar(
              r#"
          SELECT EXISTS (
            SELECT 1
            FROM workspace_content_publications
            WHERE kind='move' AND operation_id = $1
              AND source_workspace_id = $2
              AND target_workspace_id = $3
              AND lower(manifest_hash) = lower($4)
              AND preview_revision IS NOT DISTINCT FROM $5
              AND resource_count = $6
          )
            "#,
            )
            .bind(batch.operation.id)
            .bind(source_workspace_id)
            .bind(target_workspace_id)
            .bind(&batch.operation.manifest_hash)
            .bind(&batch.operation.preview_revision)
            .bind(i32::try_from(batch.mappings.len()).map_err(|_| {
              AuthError::InvalidInput(WorkspaceContentErrorCode::ResourceCountInvalid.as_str().to_string())
            })?)
            .fetch_one(&mut *tx)
            .await
            .map_err(PgWorkspaceContentOperationRepository::storage)?
          };
          if replay_matches {
            verify_move_recipient_intents(&mut tx, &batch).await?;
            tx.commit()
              .await
              .map_err(PgWorkspaceContentOperationRepository::storage)?;
            return Ok(durable);
          }
        }
        if durable != batch.operation {
          return Err(publication_failure(WorkspaceContentErrorCode::MoveOperationRevisionChanged));
        }
        git_handoff::lock_profiles(&mut tx, &[source_workspace_id,target_workspace_id]).await?;
        // Writers lock each workspace's document set in UUID order. Take the
        // same scoped locks, including both roots, before manifest row locks.
        let mut document_locks=BTreeSet::from([(source_workspace_id,source_workspace_id),(target_workspace_id,target_workspace_id)]);
        for document in &batch.revision_manifest.documents {
          document_locks.insert((source_workspace_id,document.doc_id));
          document_locks.insert((target_workspace_id,document.doc_id));
          for workspace in sqlx::query_scalar::<_,Uuid>("SELECT workspace_id FROM document_edit_capture_state WHERE doc_id=$1")
            .bind(document.doc_id).fetch_all(&mut *tx).await.map_err(move_conflict)? {
            document_locks.insert((workspace,document.doc_id));
          }
        }
        // Organizer projections may update the existing system document too.
        for workspace in [source_workspace_id,target_workspace_id] {
          if let Some(id)=sqlx::query_scalar::<_,Uuid>("SELECT id FROM docs WHERE workspace_id=$1 AND external_id=$2")
            .bind(workspace).bind(format!("db${workspace}$folders")).fetch_optional(&mut *tx).await.map_err(move_conflict)? {
            document_locks.insert((workspace,id));
          }
        }
        for (workspace,doc) in document_locks {
          sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1)::bigint)")
            .bind(crate::document_version::edit_capture_state::lock_key(workspace,doc))
            .execute(&mut *tx).await.map_err(move_conflict)?;
        }
        verify_current_move_recipient_snapshot(&mut tx, &batch).await?;
        verify_move_manifest(&mut tx, &batch).await?;
        for (workspace_id, lifecycle_state) in [
          (source_workspace_id, "active"),
          (target_workspace_id, if is_extract { "extracting" } else { "active" }),
        ] {
          sqlx::query(
            "SELECT 1 FROM workspaces
            WHERE id = $1 AND deleted_at IS NULL AND lifecycle_state = $2
            FOR UPDATE",
          )
          .bind(workspace_id)
          .bind(lifecycle_state)
          .fetch_optional(&mut *tx)
          .await
          .map_err(PgWorkspaceContentOperationRepository::storage)?
          .ok_or_else(|| {
            AuthError::NotFound(
              WorkspaceContentErrorCode::PublicationWorkspaceMissing
                .as_str()
                .to_string(),
            )
          })?;
        }
        if is_extract {
          verify_extract_target(&mut tx, &batch).await?;
        }
        apply_operation_memberships(&mut tx, batch.operation.id, target_workspace_id).await?;
        // The workspace locks above establish active ownership (or this operation
        // alone provisions Extract). Apply its current activated sharing policy,
        // independently of preview and without upgrading a private document.
        let target_allows_public_sharing: bool =
          sqlx::query_scalar("SELECT public AND enable_sharing FROM workspaces WHERE id = $1")
            .bind(target_workspace_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(PgWorkspaceContentOperationRepository::storage)?;

        let tag_manifest = batch.revision_manifest.tags.as_ref()
          .ok_or_else(|| publication_failure(WorkspaceContentErrorCode::MoveTagLineageIsMissing))?;
        let mut used_tag_ids = tag_manifest.positions.iter().flat_map(|position| position.target_ids.iter().copied())
          .collect::<BTreeSet<_>>();
        if let Some(organizer) = &batch.organizer {
          for row in &organizer.target_rows {
            if row.row_type == "tag"
              && row.effective_target_workspace_id(target_workspace_id) == target_workspace_id {
              used_tag_ids.insert(parse_move_uuid(&row.data, "Tag")?);
            }
          }
        }
        let request_row = sqlx::query(
          "SELECT request, git_sync_undo_plan FROM workspace_content_operation_requests WHERE operation_id=$1",
        )
        .bind(batch.operation.id)
        .fetch_one(&mut *tx)
        .await
        .map_err(PgWorkspaceContentOperationRepository::storage)?;
        let request: serde_json::Value = request_row.get("request");
        let has_git_sync_undo_plan = request_row
          .get::<Option<serde_json::Value>, _>("git_sync_undo_plan")
          .is_some();
        let request: WorkspaceContentOperationRequest = serde_json::from_value(request)
          .map_err(|_| AuthError::InvalidInput(WorkspaceContentErrorCode::RequestInvalid.as_str().into()))?;
        if !is_extract && !has_git_sync_undo_plan {
          // Reject ordinary Moves before mutating docs or git_sync_bindings when
          // any moved document owns an active Git-Sync binding without a handoff.
          let moved_doc_ids = batch
            .revision_manifest
            .documents
            .iter()
            .map(|document| document.doc_id)
            .collect::<Vec<_>>();
          if !moved_doc_ids.is_empty() {
            let active_bindings = sqlx::query(
              "SELECT id, profile_id, doc_id
               FROM git_sync_document_bindings
               WHERE doc_id = ANY($1)
                 AND NOT tombstone
               FOR UPDATE",
            )
            .bind(&moved_doc_ids)
            .fetch_all(&mut *tx)
            .await
            .map_err(PgWorkspaceContentOperationRepository::storage)?;
            if !active_bindings.is_empty() {
              let binding_ids = active_bindings
                .iter()
                .map(|row| row.get::<Uuid, _>("id"))
                .collect::<Vec<_>>();
              let profile_ids = active_bindings
                .iter()
                .map(|row| row.get::<Uuid, _>("profile_id"))
                .collect::<BTreeSet<_>>();
              let doc_ids = active_bindings
                .iter()
                .map(|row| row.get::<Uuid, _>("doc_id"))
                .collect::<BTreeSet<_>>();
              tracing::warn!(
                operation_id = %batch.operation.id,
                %source_workspace_id,
                %target_workspace_id,
                ?profile_ids,
                ?binding_ids,
                ?doc_ids,
                "workspace_content.move_rejected_active_git_sync_bindings"
              );
              return Err(publication_failure(
                WorkspaceContentErrorCode::GitSyncHandoffUnavailable,
              ));
            }
          }
        }
        if let WorkspaceContentOperationSelection::Resources { resources } = request.selection {
          for resource in resources.iter().filter(|resource| resource.kind() == WorkspaceContentResourceKind::Tag) {
            if let Some(mapping) = batch.mappings.iter().find(|mapping| mapping.source == *resource) {
              used_tag_ids.insert(parse_move_uuid(mapping.target.resource_id(), "Tag")?);
            }
          }
        }
        for tag in tag_manifest.materializations.iter().filter(|tag| used_tag_ids.contains(&tag.id)) {
          materialize_operation_tag(&mut tx, tag, batch.operation.actor_id, false).await?;
        }

        for mapping in batch
          .mappings
          .iter()
          .filter(|mapping| mapping.source.kind() == WorkspaceContentResourceKind::Database)
        {
          let id = parse_move_uuid(mapping.source.resource_id(), "Database")?;
          let expected = batch
            .revision_manifest
            .databases
            .iter()
            .find(|revision| revision.resource == mapping.source)
            .ok_or_else(|| publication_failure(WorkspaceContentErrorCode::MoveDatabaseRevisionIsMissing))?;
          if mapping.target.resource_id() != mapping.source.resource_id() {
            return Err(AuthError::InvalidInput(
              WorkspaceContentErrorCode::DatabaseIdentityChanged.as_str().to_string(),
            ));
          }
          PgDatabaseRepository::move_workspace_content_database_owner(
            &mut tx, source_workspace_id, target_workspace_id, id,
            expected.parent_edit_revision, &expected.ownership_row_counts,
          ).await?;
        }

        // Relocate any soft-deleted owned `database_row` documents belonging to
        // moved databases so row ownership and `docs.workspace_id` never split
        // across workspaces (which would break restore/purge and source deletion).
        let mut moved_trashed_row_pages: Vec<(String, String, String)> = Vec::new();
        let moved_database_ids: Vec<Uuid> = batch
          .mappings
          .iter()
          .filter(|mapping| mapping.source.kind() == WorkspaceContentResourceKind::Database)
          .map(|mapping| parse_move_uuid(mapping.source.resource_id(), "Database"))
          .collect::<AuthResult<Vec<_>>>()?;
        if !moved_database_ids.is_empty() {
          let trashed_owned_docs: Vec<(Uuid, String, String)> = sqlx::query_as(
            "SELECT d.id, d.external_id, COALESCE(d.title, '')
               FROM workspace_database_rows r
               JOIN docs d ON d.id = r.doc_id
              WHERE r.database_id = ANY($1)
                AND r.owns_content_doc
                AND d.workspace_id = $2
                AND d.doc_kind = 'database_row'
                AND d.deleted_at IS NOT NULL
              ORDER BY d.id ASC
              FOR UPDATE OF d",
          )
          .bind(&moved_database_ids)
          .bind(source_workspace_id)
          .fetch_all(&mut *tx)
          .await
          .map_err(move_conflict)?;

          for (doc_id, source_ext_id, title) in trashed_owned_docs {
            let ext_conflict: bool = sqlx::query_scalar(
              "SELECT EXISTS(
                 SELECT 1 FROM docs
                 WHERE workspace_id = $1 AND external_id = $2 AND id <> $3
               )",
            )
            .bind(target_workspace_id)
            .bind(&source_ext_id)
            .bind(doc_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(move_conflict)?;
            let target_ext_id = if ext_conflict {
              doc_id.to_string()
            } else {
              source_ext_id.clone()
            };

            sqlx::query("DELETE FROM document_change_batches WHERE doc_id = $1")
              .bind(doc_id)
              .execute(&mut *tx)
              .await
              .map_err(move_conflict)?;
            sqlx::query("DELETE FROM workspace_tag_document_assignments WHERE workspace_id = $1 AND doc_id = $2")
              .bind(source_workspace_id)
              .bind(doc_id)
              .execute(&mut *tx)
              .await
              .map_err(move_conflict)?;
            sqlx::query("DELETE FROM public_asset_manifest WHERE workspace_id = $1 AND doc_id = $2")
              .bind(source_workspace_id)
              .bind(doc_id)
              .execute(&mut *tx)
              .await
              .map_err(move_conflict)?;
            sqlx::query("DELETE FROM document_blob_usage WHERE workspace_id = $1 AND doc_id = $2")
              .bind(source_workspace_id)
              .bind(doc_id)
              .execute(&mut *tx)
              .await
              .map_err(move_conflict)?;
            sqlx::query("DELETE FROM doc_preview_excerpts WHERE workspace_id = $1 AND doc_id = $2")
              .bind(source_workspace_id)
              .bind(doc_id)
              .execute(&mut *tx)
              .await
              .map_err(move_conflict)?;
            sqlx::query(
              "UPDATE docs
                  SET workspace_id = $2,
                      external_id = $3,
                      public_mode = NULL,
                      updated_at = now()
                WHERE id = $1 AND workspace_id = $4 AND doc_kind = 'database_row'",
            )
            .bind(doc_id)
            .bind(target_workspace_id)
            .bind(&target_ext_id)
            .bind(source_workspace_id)
            .execute(&mut *tx)
            .await
            .map_err(move_conflict)?;
            for (table, column, text_id) in MOVE_DOCUMENT_OWNERSHIP_TABLES {
              if *table == "workspace_tag_document_assignments" || *table == "public_asset_manifest" {
                continue;
              }
              let cast = if *text_id { "::text" } else { "" };
              sqlx::query(sqlx::AssertSqlSafe(format!(
                "UPDATE {table} SET workspace_id = $2
                 WHERE workspace_id = $1 AND {column} = $3{cast}"
              )))
              .bind(source_workspace_id)
              .bind(target_workspace_id)
              .bind(doc_id)
              .execute(&mut *tx)
              .await
              .map_err(move_conflict)?;
            }
            sqlx::query(
              "DELETE FROM page_registration_evidence
               WHERE (workspace_id = $1 AND doc_id = $3)
                  OR (workspace_id = $2 AND doc_id = $3)",
            )
            .bind(source_workspace_id)
            .bind(target_workspace_id)
            .bind(doc_id)
            .execute(&mut *tx)
            .await
            .map_err(move_conflict)?;
            sqlx::query(
              "INSERT INTO page_registration_evidence (workspace_id, external_id, doc_id, state)
               VALUES ($1, $2, $3, 'registered')
               ON CONFLICT (workspace_id, external_id) DO UPDATE SET doc_id = EXCLUDED.doc_id, state = 'registered'",
            )
            .bind(target_workspace_id)
            .bind(&target_ext_id)
            .bind(doc_id)
            .execute(&mut *tx)
            .await
            .map_err(move_conflict)?;
            moved_trashed_row_pages.push((source_ext_id, target_ext_id, title));
          }
        }

        let values=match &self.capture_config { Some(read)=>read().await, None=>HashMap::new() };
        let mut capture_policy=myoxus_application::document_version::GlobalEditCaptureSettings::default();
        capture_policy.enabled=values.get("doc.history.enabled").and_then(serde_json::Value::as_bool).unwrap_or(capture_policy.enabled);
        capture_policy.interval_ms=values.get("doc.history.interval").and_then(serde_json::Value::as_i64).unwrap_or(capture_policy.interval_ms);
        let mut moved_docs = Vec::new();
        let mut moved_overview_docs = Vec::new();
        let mut moved_pages = Vec::new();
        let mut doc_updates = Vec::new();
          let mut row_reference_mappings = Vec::new();
          for database in &batch.revision_manifest.databases {
            let source_database = parse_move_uuid(database.resource.resource_id(), "Database")?;
            let Some(target) = batch.mappings.iter().find(|item| item.source == database.resource) else { continue; };
            let target_database = parse_move_uuid(target.target.resource_id(), "Database")?;
            for row_id in PgDatabaseRepository::workspace_content_row_ids(&mut tx, source_database).await? {
              row_reference_mappings.push((
                yjs::DatabaseRowReference { workspace_id: source_workspace_id, database_id: source_database, row_id },
                yjs::DatabaseRowReference { workspace_id: target_workspace_id, database_id: target_database, row_id },
              ));
            }
          }

        for mapping in batch
          .mappings
          .iter()
          .filter(|mapping| mapping.source.kind() == WorkspaceContentResourceKind::Document)
        {
          let expected = batch
            .revision_manifest
            .documents
            .iter()
            .find(|revision| revision.resource == mapping.source)
            .ok_or_else(|| publication_failure(WorkspaceContentErrorCode::MoveDocumentRevisionIsMissing))?;
          let row = sqlx::query(
            "SELECT id, title, metadata_revision, doc_kind FROM docs
           WHERE workspace_id = $1 AND external_id = $2 AND deleted_at IS NULL
           FOR UPDATE",
          )
          .bind(source_workspace_id)
          .bind(mapping.source.resource_id())
          .fetch_optional(&mut *tx)
          .await
          .map_err(PgWorkspaceContentOperationRepository::storage)?
          .ok_or_else(|| AuthError::NotFound(WorkspaceContentErrorCode::SourceDocumentMissing.as_str().to_string()))?;
          let doc_id: Uuid = row.get("id");
          let title: String = row.get("title");
          let doc_kind = myoxus_domain::entities::DocKind::from_storage(row.get::<String, _>("doc_kind").as_str());
          let target_conflict: bool = sqlx::query_scalar(
            "SELECT EXISTS(
             SELECT 1 FROM docs
             WHERE workspace_id = $1 AND external_id = $2 AND id <> $3
           )",
          )
          .bind(target_workspace_id)
          .bind(mapping.target.resource_id())
          .bind(doc_id)
          .fetch_one(&mut *tx)
          .await
          .map_err(PgWorkspaceContentOperationRepository::storage)?;
          if target_conflict {
            return Err(AuthError::InvalidInput(
              WorkspaceContentErrorCode::TargetDocumentKeyConflict
                .as_str()
                .to_string(),
            ));
          }
          let deleted_assignments = sqlx::query("DELETE FROM workspace_tag_document_assignments WHERE workspace_id=$1 AND doc_id=$2")
            .bind(source_workspace_id).bind(doc_id).execute(&mut *tx).await
            .map_err(PgWorkspaceContentOperationRepository::storage)?.rows_affected();
          if expected.ownership_row_counts.get("workspace_tag_document_assignments").copied() != Some(deleted_assignments) {
            return Err(publication_failure(WorkspaceContentErrorCode::MoveDocumentClassificationsChanged));
          }
          // A move invalidates all pending source windows, including sealed
          // ones. Returning the same identity later must not replay old edits.
          sqlx::query("DELETE FROM document_change_batches WHERE doc_id = $1")
            .bind(doc_id)
            .execute(&mut *tx)
            .await
            .map_err(PgWorkspaceContentOperationRepository::storage)?;
          let moved = sqlx::query(
            "UPDATE docs
           SET workspace_id = $2,
               external_id = $3,
               public_mode = CASE WHEN $4 THEN public_mode ELSE NULL END,
               updated_at = now()
           WHERE id = $1 AND workspace_id = $5 AND metadata_revision = $6",
          )
          .bind(doc_id)
          .bind(target_workspace_id)
          .bind(mapping.target.resource_id())
          .bind(target_allows_public_sharing)
          .bind(source_workspace_id)
          // Extract moves the locked live row without rewriting its metadata.
          // Permission writes may advance its generic metadata freshness too.
          .bind(row.get::<i64, _>("metadata_revision"))
          .execute(&mut *tx)
          .await
          .map_err(move_conflict)?
          .rows_affected();
          if moved != 1 {
            return Err(publication_failure(WorkspaceContentErrorCode::MoveDocumentOwnershipChanged));
          }
          for (table, column, text_id) in MOVE_DOCUMENT_OWNERSHIP_TABLES {
            if *table == "workspace_tag_document_assignments" { continue; }
            let expected_count = expected
              .ownership_row_counts
              .get(*table)
              .copied()
              .ok_or_else(|| publication_failure(WorkspaceContentErrorCode::MoveDocumentChildCountIsMissing))?;
            let affected = if *table == "public_asset_manifest" && !target_allows_public_sharing {
              sqlx::query(sqlx::AssertSqlSafe(format!(
                "DELETE FROM {table} WHERE workspace_id = $1 AND {column} = $2"
              )))
              .bind(source_workspace_id)
              .bind(doc_id)
              .execute(&mut *tx)
              .await
              .map_err(move_conflict)?
              .rows_affected()
            } else {
              let cast = if *text_id { "::text" } else { "" };
              sqlx::query(sqlx::AssertSqlSafe(format!(
                "UPDATE {table} SET workspace_id = $2
               WHERE workspace_id = $1 AND {column} = $3{cast}"
              )))
              .bind(source_workspace_id)
              .bind(target_workspace_id)
              .bind(doc_id)
              .execute(&mut *tx)
              .await
              .map_err(move_conflict)?
              .rows_affected()
            };
            if affected != expected_count {
              return Err(publication_failure(WorkspaceContentErrorCode::MoveDocumentChildOwnershipChanged));
            }
          }
          // Moving the physical streams dirtied the destination usage ledger and
          // derived preview cache. Source entries can no longer be rebuilt in
          // the old workspace.
          sqlx::query("DELETE FROM document_blob_usage WHERE workspace_id=$1 AND doc_id=$2")
            .bind(source_workspace_id).bind(doc_id).execute(&mut *tx).await.map_err(move_conflict)?;
          sqlx::query("DELETE FROM doc_preview_excerpts WHERE workspace_id=$1 AND doc_id=$2")
            .bind(source_workspace_id).bind(doc_id).execute(&mut *tx).await.map_err(move_conflict)?;
          // Whole persisted-stream equality proves that the captured numeric
          // selectors are still bound, despite Any-map encoding order changes.
          let (snapshot, source_hash) = crate::doc::SqlxDocStore::load_reference_snapshot_in_tx(
            &mut tx, target_workspace_id, doc_id,
          ).await?;
          if expected.reference_source_sha256.as_deref() != Some(source_hash.as_str()) {
            return Err(publication_failure(WorkspaceContentErrorCode::MoveReferenceSourceChanged));
          }
          let mut reference_plan = batch.revision_manifest.reference_plans.as_ref()
            .and_then(|plans| plans.iter().find(|plan| plan.source == mapping.source))
            .ok_or_else(|| publication_failure(WorkspaceContentErrorCode::MoveReferencePlanIsMissing))?.clone();
          reference_plan.snapshot_sha256 = hex::encode(Sha256::digest(&snapshot));
          let rewritten = myoxus_application::workspace_content_operation::copy::apply_native_reference_plan(
            &snapshot, &reference_plan, myoxus_application::workspace_content_operation::copy::copy_rewrite_client_id(batch.operation.id, &mapping.target),
          )?;
          let row_rewritten = yjs::rewrite_database_row_references(&rewritten.full_state, &row_reference_mappings,
            ((myoxus_application::workspace_content_operation::copy::copy_rewrite_client_id(batch.operation.id, &mapping.target)+1) & ((1_u64 << 53)-1)).max(1))
            .map_err(|_| publication_failure(WorkspaceContentErrorCode::MoveReferenceSourceChanged))?;
          // Preserve a genuine no-op without encoding a historical delete set
          // into an extra persisted stream entry. Real changes share one delta.
          let incremental_update = if rewritten.incremental_update.is_empty() && row_rewritten.incremental_update.is_empty() {
            Vec::new()
          } else {
            yjs::get_missing_diff(&row_rewritten.full_state, &yjs::get_state_vector(&snapshot)
              .map_err(|_| publication_failure(WorkspaceContentErrorCode::MoveReferenceSourceChanged))?)
              .map_err(|_| publication_failure(WorkspaceContentErrorCode::MoveReferenceSourceChanged))?
          };
          let rewritten = yjs::NativeReferenceRewriteResult { incremental_update, full_state: row_rewritten.full_state };
          if !rewritten.incremental_update.is_empty() {
            let sequence=append_copy_update(&mut tx, doc_id, target_workspace_id, &rewritten.incremental_update).await?;
            crate::document_version::edit_capture_state::mark_dirty(&mut tx,target_workspace_id,doc_id,sequence).await.map_err(move_conflict)?;
            doc_updates.push((target_workspace_id,doc_id,sequence));
          }
          for attachment in sqlx::query("SELECT id,storage_key FROM comment_attachments WHERE workspace_id=$1 AND doc_id=$2 FOR UPDATE")
            .bind(target_workspace_id).bind(doc_id).fetch_all(&mut *tx).await.map_err(move_conflict)?
          {
            let source_key: String = attachment.get("storage_key");
            let blob = batch.mappings.iter().find(|item| item.source.kind()==WorkspaceContentResourceKind::Blob
              && item.source.workspace_id()==source_workspace_id && item.source.resource_id()==source_key)
              .ok_or_else(|| AuthError::InvalidInput(WorkspaceContentErrorCode::OwnedBlobMappingMissing.as_str().into()))?;
            sqlx::query("UPDATE comment_attachments SET storage_key=$2 WHERE id=$1")
              .bind(attachment.get::<Uuid,_>("id")).bind(blob.target.resource_id())
              .execute(&mut *tx).await.map_err(move_conflict)?;
          }
          crate::document_version::edit_capture_state::rebind(&mut tx,target_workspace_id,doc_id,&capture_policy,chrono::Utc::now())
            .await.map_err(move_conflict)?;
          moved_docs.push(doc_id);
          if doc_kind == myoxus_domain::entities::DocKind::Overview {
            moved_overview_docs.push(doc_id);
          }
          moved_pages.push((
            mapping.source.resource_id().to_string(),
            mapping.target.resource_id().to_string(),
            title,
            doc_kind.root_projection_kind(),
          ));
        }

        // WD-04e Step (a): ensure `workspace_storage_stats` rows exist for both
        // workspaces and lock both in sorted UUID order before quota checks.
        let mut locked_ws_ids = vec![source_workspace_id, target_workspace_id];
        locked_ws_ids.sort_unstable();
        locked_ws_ids.dedup();
        for ws_id in &locked_ws_ids {
          sqlx::query(
            "INSERT INTO workspace_storage_stats (workspace_id, snapshot_size, blob_size, updated_at)
             VALUES ($1, 0, 0, now())
             ON CONFLICT (workspace_id) DO NOTHING",
          )
          .bind(*ws_id)
          .execute(&mut *tx)
          .await
          .map_err(PgWorkspaceContentOperationRepository::storage)?;
        }
        sqlx::query(
          "SELECT w.id FROM workspaces w
           JOIN workspace_storage_stats s ON s.workspace_id = w.id
           WHERE w.id = ANY($1)
           ORDER BY w.id
           FOR UPDATE OF w, s",
        )
        .bind(&locked_ws_ids)
        .fetch_all(&mut *tx)
        .await
        .map_err(PgWorkspaceContentOperationRepository::storage)?;

        // WD-04e Step (b): compute target net-new unique TextDocument package
        // bytes excluding `moved_docs` so quota enforcement accounts for newly
        // arriving `text-doc-packages/*` objects without double-counting shared keys.
        let extra_doc_bytes: i64 = if moved_docs.is_empty() {
          0
        } else {
          sqlx::query_scalar(
            "SELECT COALESCE(SUM(pkg.package_bytes), 0)::BIGINT
             FROM (
               SELECT p.object_key, MAX(p.package_bytes) AS package_bytes
               FROM document_text_doc_packages p
               WHERE p.doc_id = ANY($1)
                 AND NOT EXISTS (
                   SELECT 1
                   FROM document_text_doc_packages p2
                   JOIN docs d2 ON d2.id = p2.doc_id
                   WHERE d2.workspace_id = $2
                     AND d2.id <> ALL($1)
                     AND p2.object_key = p.object_key
                 )
               GROUP BY p.object_key
             ) pkg",
          )
          .bind(&moved_docs)
          .bind(target_workspace_id)
          .fetch_one(&mut *tx)
          .await
          .map_err(PgWorkspaceContentOperationRepository::storage)?
        };
        let extra_doc_bytes = u64::try_from(extra_doc_bytes.max(0)).unwrap_or(0);

        // Remap `doc_history_blob_pins` strictly from per-history lineage decisions
        // (preserving `Decision::Keep` pins, remapping `Decision::Remap` pins, and
        // dropping `Decision::Omit`/`Decision::Unavailable` pins without mutating
        // immutable `document_text_doc_packages` or `doc_histories.snapshot` rows).
        if !moved_docs.is_empty() {
          use myoxus_application::workspace_content_operation::WorkspaceContentReferenceDecision as Decision;
          for lineage in &batch.revision_manifest.history_reference_lineage {
            if !moved_docs.contains(&lineage.doc_id) {
              continue;
            }
            let mut desired_pins: std::collections::BTreeSet<(Uuid, String)> = std::collections::BTreeSet::new();
            for occ in &lineage.plan.occurrences {
              let is_word_asset = matches!(
                occ.position,
                yjs::NativeReferencePosition::TextDocObjectBlob { .. }
                  | yjs::NativeReferencePosition::TextDocMetaSvg { .. }
              );
              if !is_word_asset {
                continue;
              }
              match &occ.decision {
                Decision::Keep { target } | Decision::Remap { target } => {
                  desired_pins.insert((target.workspace_id(), target.resource_id().to_string()));
                }
                Decision::Omit | Decision::Unavailable => {}
              }
            }
            sqlx::query("DELETE FROM doc_history_blob_pins WHERE doc_id = $1 AND history_id = $2")
              .bind(lineage.doc_id)
              .bind(lineage.history_id)
              .execute(&mut *tx)
              .await
              .map_err(move_conflict)?;
            for (pin_ws, pin_key) in desired_pins {
              sqlx::query(
                "INSERT INTO doc_history_blob_pins (doc_id, history_id, blob_workspace_id, blob_key)
                 VALUES ($1, $2, $3, $4)
                 ON CONFLICT DO NOTHING",
              )
              .bind(lineage.doc_id)
              .bind(lineage.history_id)
              .bind(pin_ws)
              .bind(pin_key)
              .execute(&mut *tx)
              .await
              .map_err(move_conflict)?;
            }
          }
        }

        verify_operation_blob_and_doc_quota(
          &mut tx,
          target_workspace_id,
          &blob_proofs,
          extra_doc_bytes,
          self.default_workspace_quota_mb,
        )
        .await?;
        publish_operation_blob_catalog(&mut tx, target_workspace_id, &blob_proofs).await?;

        publish_move_database_references(&mut tx, &batch).await?;
        publish_move_tag_positions(&mut tx, &batch.operation, tag_manifest).await?;

        if let Some(projection) = &batch.organizer {
          let source_doc_id = ensure_system_document(
            &mut tx,
            batch.operation.id,
            source_workspace_id,
            &format!("db${source_workspace_id}$folders"),
            batch.operation.actor_id,
          )
          .await?;
          let target_doc_id = ensure_system_document(
            &mut tx,
            batch.operation.id,
            target_workspace_id,
            &format!("db${target_workspace_id}$folders"),
            batch.operation.actor_id,
          )
          .await?;
          doc_updates.push((
            source_workspace_id,
            source_doc_id,
            append_copy_update(&mut tx, source_doc_id, source_workspace_id, &projection.source_update).await?,
          ));
          doc_updates.push((
            target_workspace_id,
            target_doc_id,
            append_copy_update(&mut tx, target_doc_id, target_workspace_id, &projection.target_update).await?,
          ));
        }

        if !moved_pages.is_empty() || !moved_trashed_row_pages.is_empty() {
          let source_root = load_full_move_doc(&mut tx, source_workspace_id, source_workspace_id).await?;
          let mut target_root = load_full_move_doc(&mut tx, target_workspace_id, target_workspace_id).await?;
          let mut source_page_ids = moved_pages
            .iter()
            .map(|(source_id, _, _, _)| source_id.clone())
            .collect::<Vec<_>>();
          source_page_ids.extend(moved_trashed_row_pages.iter().map(|(source_id, _, _)| source_id.clone()));
          let mut target_pages = moved_pages
            .iter()
            .map(|(_, target_id, title, kind)| (target_id.clone(), title.clone(), *kind))
            .collect::<Vec<_>>();
          target_pages.extend(
            moved_trashed_row_pages
              .iter()
              .map(|(_, target_id, title)| (target_id.clone(), title.clone(), Some("database_row"))),
          );
          let source_removal = yjs::remove_pages_from_root_doc(&source_root, &source_page_ids)
            .map_err(|_| AuthError::Storage(WorkspaceContentErrorCode::OrganizerDecode.as_str().to_string()))?;
          if !source_removal.update.is_empty() {
            doc_updates.push((
              source_workspace_id,
              source_workspace_id,
              append_copy_update(
                &mut tx,
                source_workspace_id,
                source_workspace_id,
                &source_removal.update,
              )
              .await?,
            ));
          }
          let mut target_update = yjs::add_pages_to_root_doc_with_kinds(std::slice::from_ref(&target_root), &target_pages)
            .map_err(|_| AuthError::Storage(WorkspaceContentErrorCode::OrganizerDecode.as_str().to_string()))?;
          if !moved_pages.is_empty() && target_update.is_empty() {
            return Err(publication_failure(WorkspaceContentErrorCode::MoveTargetPageDirectoryChanged));
          }
          if !moved_trashed_row_pages.is_empty() {
            if !target_update.is_empty() {
              target_root = yjs::merge_updates(vec![target_root, target_update.clone()])
                .map_err(|_| AuthError::Storage(WorkspaceContentErrorCode::OrganizerDecode.as_str().to_string()))?;
            }
            let mut trash_updates = Vec::new();
            if !target_update.is_empty() {
              trash_updates.push(target_update);
            }
            let now_ms = chrono::Utc::now().timestamp_millis();
            for (_, target_id, _) in &moved_trashed_row_pages {
              let trash_mutation = yjs::update_root_page_metadata(
                &target_root,
                target_id,
                None,
                Some(true),
                None,
                now_ms,
              )
              .map_err(|_| AuthError::Storage(WorkspaceContentErrorCode::OrganizerDecode.as_str().to_string()))?;
              if !trash_mutation.update.is_empty() {
                target_root = yjs::merge_updates(vec![target_root, trash_mutation.update.clone()])
                  .map_err(|_| AuthError::Storage(WorkspaceContentErrorCode::OrganizerDecode.as_str().to_string()))?;
                trash_updates.push(trash_mutation.update);
              }
            }
            target_update = if trash_updates.is_empty() {
              Vec::new()
            } else if trash_updates.len() == 1 {
              trash_updates.pop().unwrap_or_default()
            } else {
              yjs::merge_updates(trash_updates)
                .map_err(|_| AuthError::Storage(WorkspaceContentErrorCode::OrganizerDecode.as_str().to_string()))?
            };
          }
          if !target_update.is_empty() {
            doc_updates.push((
              target_workspace_id,
              target_workspace_id,
              append_copy_update(&mut tx, target_workspace_id, target_workspace_id, &target_update).await?,
            ));
          }
        }
        // Relocate/restore `workspace_overview_documents` bindings (promoting
        // extracted folder overview to target root `folder_id = NULL` on
        // Extract and restoring back to folder scope on Extract Undo) and emit
        // read-only projection deltas BEFORE the broadcast outbox loop below.
        let relocated_overviews = relocate_moved_overview_bindings(
          &mut tx,
          batch.operation.id,
          source_workspace_id,
          target_workspace_id,
          is_extract,
          batch.extract_source_folder_id.as_deref(),
          &batch.mappings,
          &moved_overview_docs,
        )
        .await?;
        if relocated_overviews > 0
          || myoxus_application::workspace_content_operation::overview::has_folder_mappings(&batch.mappings)
        {
          for ws_id in [source_workspace_id, target_workspace_id] {
            if let Some(delta) =
              crate::workspace_overview::reconcile_root_overview_projection_in_tx(&mut tx, ws_id, None).await?
            {
              doc_updates.push((ws_id, delta.doc_id, delta.sequence));
            }
            if let Some(org_id) = sqlx::query_scalar::<_, Uuid>(
              "SELECT id FROM docs WHERE workspace_id = $1 AND external_id = $2 AND deleted_at IS NULL",
            )
            .bind(ws_id)
            .bind(format!("db${ws_id}$folders"))
            .fetch_optional(&mut *tx)
            .await
            .map_err(PgWorkspaceContentOperationRepository::storage)?
              && let Some(delta) = crate::workspace_overview::reconcile_organizer_overview_projection_in_tx(
                &mut tx,
                ws_id,
                org_id,
                None,
              )
              .await?
            {
              doc_updates.push((ws_id, delta.doc_id, delta.sequence));
            }
          }
        }
        for (workspace_id, doc_id, sequence) in doc_updates {
          sqlx::query(
            "INSERT INTO outbox_events
             (id, aggregate_type, aggregate_id, event_type, payload, created_at)
           VALUES ($1, 'doc', $2, 'workspace_doc_broadcast', $3, now())
           ON CONFLICT (id) DO NOTHING",
          )
          .bind(Uuid::new_v5(
            &batch.operation.id,
            format!("workspace-doc-broadcast:{workspace_id}:{doc_id}:{sequence}").as_bytes(),
          ))
          .bind(doc_id.to_string())
          .bind(serde_json::json!({
            "workspaceId": workspace_id,
            "docId": doc_id,
            "sequence": sequence,
            "actorUserId": batch.operation.actor_id,
          }))
          .execute(&mut *tx)
          .await
          .map_err(PgWorkspaceContentOperationRepository::storage)?;
        }

        // Workspace identity is part of every resource reference. A Move needs
        // a redirect even when the resource-local id itself remains stable.
        for mapping in batch.mappings.iter().filter(|mapping| !matches!(mapping.source.kind(), WorkspaceContentResourceKind::Tag | WorkspaceContentResourceKind::Blob)) {
          insert_move_redirect(&mut tx, batch.operation.id, mapping).await?;
        }

        if is_extract {
          git_handoff::publish(&mut tx, &batch.operation, &batch.mappings).await?;
        } else {
          git_undo::publish(&mut tx,&batch.operation,&batch.mappings).await?;
        }
        publish_operation_overviews(&mut tx, &batch.operation, &batch.mappings,
          batch.revision_manifest.overview.as_ref(), batch.extract_source_folder_id.as_deref()).await?;
        if relocated_overviews > 0 {
          for ws_id in [source_workspace_id, target_workspace_id] {
            sqlx::query(
              "UPDATE workspaces SET overview_revision = overview_revision + 1, updated_at = now() WHERE id = $1",
            )
            .bind(ws_id)
            .execute(&mut *tx)
            .await
            .map_err(PgWorkspaceContentOperationRepository::storage)?;
          }
        }
        if is_extract {
          let activated = sqlx::query(
            "UPDATE workspaces
              SET lifecycle_state = 'active', lifecycle_owner_kind = NULL,
                  lifecycle_owner_id = NULL, updated_at = now()
            WHERE id = $1 AND lifecycle_state = 'extracting'
              AND lifecycle_owner_kind = 'workspace_content'
              AND lifecycle_owner_id = $2",
          )
          .bind(target_workspace_id)
          .bind(batch.operation.id)
          .execute(&mut *tx)
          .await
          .map_err(PgWorkspaceContentOperationRepository::storage)?
          .rows_affected();
          if activated != 1 {
            return Err(publication_failure(WorkspaceContentErrorCode::ExtractTargetActivationChanged));
          }
          let receipt = sqlx::query(
            "UPDATE workspace_content_extract_targets
              SET published_at = now()
            WHERE operation_id = $1 AND published_at IS NULL",
          )
          .bind(batch.operation.id)
          .execute(&mut *tx)
          .await
          .map_err(PgWorkspaceContentOperationRepository::storage)?
          .rows_affected();
          if receipt != 1 {
            return Err(publication_failure(WorkspaceContentErrorCode::ExtractTargetReceiptChanged));
          }
          for entry in &batch.staging_entries {
            let staged = sqlx::query(
              "UPDATE workspace_content_operation_staging
                SET publication_status = 'published'
              WHERE operation_id = $1 AND sequence = $2
                AND publication_status = 'staged'",
            )
            .bind(batch.operation.id)
            .bind(entry.sequence)
            .execute(&mut *tx)
            .await
            .map_err(PgWorkspaceContentOperationRepository::storage)?
            .rows_affected();
            if staged != 1 {
              return Err(publication_failure(WorkspaceContentErrorCode::ExtractBlobStagingStateChanged));
            }
          }
        }

        // WD-04e Step (c): recompute authoritative `snapshot_size` on BOTH
        // workspaces strictly AFTER `ExtractFolder` activates the target workspace.
        for ws_id in [source_workspace_id, target_workspace_id] {
          crate::doc::SqlxDocStore::recompute_workspace_snapshot_storage_stats_in_tx(&mut tx, ws_id).await?;
        }

        let mut resources = batch.mappings.iter()
          .filter(|mapping| mapping.target.kind() != WorkspaceContentResourceKind::Tag)
          .map(|mapping| mapping.target.clone()).collect::<Vec<_>>();
        resources.extend(used_tag_ids.iter().map(|id| make_resource(target_workspace_id, "tag".into(), id.to_string()))
          .collect::<AuthResult<Vec<_>>>()?);
        let source_resources = batch
          .mappings
          .iter()
          .filter(|mapping| mapping.source.kind() != WorkspaceContentResourceKind::Blob)
          .map(|mapping| mapping.source.clone())
          .collect::<Vec<_>>();
        for intent in &batch.recipient_intents {
          let visible_resource_kinds = intent
            .visible_resource_kinds
            .iter()
            .map(|kind| kind.as_str())
            .collect::<Vec<_>>();
          sqlx::query(
            "INSERT INTO workspace_content_operation_recipient_outbox
             (operation_id, recipient_id, event_kind, resource_count,
              visible_resource_kinds, recipient_snapshot_revision,
              source_workspace_id, source_workspace_name, actor_id, published_at)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, now())",
          )
          .bind(intent.operation_id)
          .bind(intent.recipient_id)
          .bind(&intent.event_kind)
          .bind(intent.resource_count)
          .bind(&visible_resource_kinds)
          .bind(&intent.recipient_snapshot_revision)
          .bind(intent.source_workspace_id)
          .bind(&intent.source_workspace_name)
          .bind(intent.actor_id)
          .execute(&mut *tx)
          .await
          .map_err(PgWorkspaceContentOperationRepository::storage)?;
        }
        sqlx::query(
          "INSERT INTO outbox_events
           (id, aggregate_type, aggregate_id, event_type, payload, created_at)
         VALUES ($1, 'workspace_content_operation', $2, 'workspace_content_published', $3, now())
         ON CONFLICT (id) DO NOTHING",
        )
        .bind(Uuid::new_v5(&batch.operation.id, b"workspace-content-published"))
        .bind(batch.operation.id.to_string())
        .bind(serde_json::json!({
          "operationId": batch.operation.id,
          "sourceWorkspaceId": source_workspace_id,
          "targetWorkspaceId": target_workspace_id,
          "sourceResources": source_resources,
          "resources": resources,
          "movedDocumentIds": moved_docs,
        }))
        .execute(&mut *tx)
        .await
        .map_err(PgWorkspaceContentOperationRepository::storage)?;
        if is_extract {
          sqlx::query(
            "INSERT INTO workspace_content_publications
             (kind, operation_id, source_workspace_id, target_workspace_id, source_folder_id,
              manifest_hash, preview_revision, resource_count, diagnostic_instance_id)
           VALUES ('extract_folder', $1, $2, $3, $4, $5, $6, $7, $8)",
          )
          .bind(batch.operation.id)
          .bind(source_workspace_id)
          .bind(target_workspace_id)
          .bind(batch.extract_source_folder_id.as_deref())
          .bind(&batch.operation.manifest_hash)
          .bind(&batch.operation.preview_revision)
          .bind(i32::try_from(batch.mappings.len()).map_err(|_| {
            AuthError::InvalidInput(WorkspaceContentErrorCode::ResourceCountInvalid.as_str().to_string())
          })?)
          .bind(diagnostic_instance_id)
          .execute(&mut *tx)
          .await
          .map_err(PgWorkspaceContentOperationRepository::storage)?;
        } else {
          sqlx::query(
            "INSERT INTO workspace_content_publications
           (kind, operation_id, source_workspace_id, target_workspace_id, manifest_hash,
            preview_revision, resource_count, diagnostic_instance_id)
           VALUES ('move', $1, $2, $3, $4, $5, $6, $7)",
          )
          .bind(batch.operation.id)
          .bind(source_workspace_id)
          .bind(target_workspace_id)
          .bind(&batch.operation.manifest_hash)
          .bind(&batch.operation.preview_revision)
          .bind(i32::try_from(batch.mappings.len()).map_err(|_| {
            AuthError::InvalidInput(WorkspaceContentErrorCode::ResourceCountInvalid.as_str().to_string())
          })?)
          .bind(diagnostic_instance_id)
          .execute(&mut *tx)
          .await
          .map_err(PgWorkspaceContentOperationRepository::storage)?;
        }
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
        .ok_or_else(|| {
          AuthError::InvalidInput(
            WorkspaceContentErrorCode::PublicationTerminalConflict
              .as_str()
              .to_string(),
          )
        })?;
        let published = map_record(&row)?;
        tx.commit()
          .await
          .map_err(PgWorkspaceContentOperationRepository::storage)?;
        Ok(published)
      }
    .instrument(tracing::info_span!("workspace_content.phase", operation_id = %batch.operation.id, operation_kind = batch.operation.kind.as_str(), phase = "publication", publication_attempt))
      .await;
      if publication_attempt < 3
        && let Some(cause) = result.as_ref().err().and_then(publication_transaction_retry_cause)
      {
        warn!(operation_id = %batch.operation.id, phase = "publication", publication_attempt,
          cause = cause.as_str(),
          "workspace_content.publication_transaction_retry");
        continue;
      }
      break result;
    };

    let published = match publication {
      Ok(record) => record,
      Err(error) => {
        let cause = match &error {
          AuthError::InvalidInput(message) => WorkspaceContentErrorCode::parse(message).map(|code| code.as_str()),
          _ => None,
        };
        error!(operation_id = %batch.operation.id, phase = "publication", cause, "workspace_content.publication_aborted");
        match operation_publication_receipt(&self.pool, batch.operation.id).await {
          Ok(Some(record)) => return Ok(record),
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
    if is_extract {
      for entry in &batch.staging_entries {
        let status = match self.storage.delete_blob(entry.object_key()).await {
          Ok(()) => "deleted",
          Err(error) => {
            warn!(
              operation_id = %batch.operation.id,
              staging_sequence = entry.sequence,
              error_kind = port_error_kind(&error),
              "published Extract staging cleanup remains retryable"
            );
            "cleanup_required"
          }
        };
        sqlx::query(
          "UPDATE workspace_content_operation_staging
              SET publication_status = $3
            WHERE operation_id = $1 AND sequence = $2",
        )
        .bind(batch.operation.id)
        .bind(entry.sequence)
        .bind(status)
        .execute(&self.pool)
        .await
        .map_err(PgWorkspaceContentOperationRepository::storage)?;
      }
    }
    Ok(published)
  }
}

#[async_trait]
impl WorkspaceContentMovePublicationPort for PgWorkspaceContentMovePublicationRepository {
  async fn publish_move(
    &self,
    batch: WorkspaceContentMovePublicationBatch,
    diagnostic_instance_id: &str,
  ) -> myoxus_application::workspace_content_operation::WorkspaceContentExecutionResult<WorkspaceContentOperationRecord>
  {
    // Keep the original dependency failure and the last reached boundary;
    // the private helper remains the sole materialization/SQL implementation.
    let mut phase = "typed_plan";
    let mut cleanup_required = false;
    let operation_id = batch.operation.id;
    let result = self
      .publish_move_in_phase(batch, diagnostic_instance_id, &mut phase, &mut cleanup_required)
      .await;
    match result {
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

pub(super) fn validate_move_recipient_intents(batch: &WorkspaceContentMovePublicationBatch) -> AuthResult<()> {
  if batch.recipient_intents.is_empty() {
    return Err(AuthError::InvalidInput(
      WorkspaceContentErrorCode::RecipientsEmpty.as_str().to_string(),
    ));
  }
  let revision = &batch.recipient_intents[0].recipient_snapshot_revision;
  let source_workspace_name = &batch.recipient_intents[0].source_workspace_name;
  let mapped_kinds = batch
    .mappings
    .iter()
    .map(|mapping| mapping.source.kind())
    .collect::<BTreeSet<_>>();
  let expected_event_kind = "workspace_content_moved";
  let mut recipients = BTreeSet::new();
  for intent in &batch.recipient_intents {
    let mut kinds = intent.visible_resource_kinds.clone();
    kinds.sort();
    kinds.dedup();
    if intent.operation_id != batch.operation.id
      || intent.source_workspace_id != batch.operation.source_workspace_id
      || intent.source_workspace_name != *source_workspace_name
      || intent.actor_id != batch.operation.actor_id
      || intent.event_kind != expected_event_kind
    {
      return Err(AuthError::InvalidInput(
        WorkspaceContentErrorCode::RecipientBindingInvalid.as_str().into(),
      ));
    }
    if intent.resource_count < 0
      || usize::try_from(intent.resource_count)
        .map(|count| count > batch.mappings.len())
        .unwrap_or(true)
      || (intent.resource_count == 0) != kinds.is_empty()
    {
      return Err(AuthError::InvalidInput(
        WorkspaceContentErrorCode::RecipientCountInvalid.as_str().into(),
      ));
    }
    if kinds != intent.visible_resource_kinds || !kinds.iter().all(|kind| mapped_kinds.contains(kind)) {
      return Err(AuthError::InvalidInput(
        WorkspaceContentErrorCode::RecipientKindsInvalid.as_str().into(),
      ));
    }
    if intent.recipient_snapshot_revision != *revision
      || !PgWorkspaceContentOperationRepository::validate_text(revision, MAX_PREVIEW_REVISION_BYTES)
    {
      return Err(AuthError::InvalidInput(
        WorkspaceContentErrorCode::RecipientRevisionInvalid.as_str().into(),
      ));
    }
    if !recipients.insert(intent.recipient_id) {
      return Err(AuthError::InvalidInput(
        WorkspaceContentErrorCode::RecipientDuplicate.as_str().into(),
      ));
    }
  }
  if !recipients.contains(&batch.operation.actor_id) {
    return Err(AuthError::InvalidInput(
      WorkspaceContentErrorCode::RecipientActorMissing.as_str().to_string(),
    ));
  }
  Ok(())
}

pub(super) async fn verify_move_recipient_intents(
  tx: &mut Transaction<'_, Postgres>,
  batch: &WorkspaceContentMovePublicationBatch,
) -> AuthResult<()> {
  let count: i64 = sqlx::query_scalar(
    "SELECT count(*) FROM workspace_content_operation_recipient_outbox
     WHERE operation_id = $1 AND event_kind = $2",
  )
  .bind(batch.operation.id)
  .bind("workspace_content_moved")
  .fetch_one(&mut **tx)
  .await
  .map_err(PgWorkspaceContentOperationRepository::storage)?;
  if usize::try_from(count) != Ok(batch.recipient_intents.len()) {
    return Err(AuthError::InvalidInput(
      WorkspaceContentErrorCode::RecipientReplayConflict.as_str().to_string(),
    ));
  }
  for intent in &batch.recipient_intents {
    let visible_resource_kinds = intent
      .visible_resource_kinds
      .iter()
      .map(|kind| kind.as_str())
      .collect::<Vec<_>>();
    let exact: bool = sqlx::query_scalar(
      "SELECT EXISTS(
         SELECT 1 FROM workspace_content_operation_recipient_outbox
         WHERE operation_id = $1 AND recipient_id = $2
           AND event_kind = $3 AND resource_count = $4
           AND visible_resource_kinds = $5
           AND recipient_snapshot_revision = $6
       )",
    )
    .bind(intent.operation_id)
    .bind(intent.recipient_id)
    .bind(&intent.event_kind)
    .bind(intent.resource_count)
    .bind(&visible_resource_kinds)
    .bind(&intent.recipient_snapshot_revision)
    .fetch_one(&mut **tx)
    .await
    .map_err(PgWorkspaceContentOperationRepository::storage)?;
    if !exact {
      return Err(AuthError::InvalidInput(
        WorkspaceContentErrorCode::RecipientReplayConflict.as_str().to_string(),
      ));
    }
  }
  Ok(())
}

pub(super) async fn verify_current_move_recipient_snapshot(
  tx: &mut Transaction<'_, Postgres>,
  batch: &WorkspaceContentMovePublicationBatch,
) -> AuthResult<()> {
  if batch.operation.kind == WorkspaceContentOperationKind::ExtractFolder {
    // The receipt, not changing source membership, owns Extract recipients.
    let value: serde_json::Value =
      sqlx::query_scalar("SELECT membership_snapshot FROM workspace_content_extract_targets WHERE operation_id = $1")
        .bind(batch.operation.id)
        .fetch_one(&mut **tx)
        .await
        .map_err(PgWorkspaceContentOperationRepository::storage)?;
    let members: Vec<WorkspaceContentMemberRevision> = serde_json::from_value(value)
      .map_err(|_| publication_failure(WorkspaceContentErrorCode::ExtractMembershipSnapshotIsInvalid))?;
    let mut recipients = members
      .into_iter()
      .map(|member| (member.user_id, workspace_role_name(member.role).to_string()))
      .collect::<Vec<_>>();
    if !recipients.iter().any(|(id, _)| *id == batch.operation.actor_id) {
      recipients.push((batch.operation.actor_id, "Actor".to_string()));
    }
    recipients.sort_by_key(|(id, _)| *id);
    let intent = &batch.recipient_intents[0];
    let expected = recipients.iter().map(|(id, _)| *id).collect::<BTreeSet<_>>();
    let actual = batch
      .recipient_intents
      .iter()
      .map(|intent| intent.recipient_id)
      .collect::<BTreeSet<_>>();
    if actual != expected
      || intent.recipient_snapshot_revision
        != move_recipient_snapshot_revision(
          batch.operation.source_workspace_id,
          &intent.source_workspace_name,
          &recipients,
        )
    {
      return Err(publication_failure(
        WorkspaceContentErrorCode::ExtractRecipientSnapshotChanged,
      ));
    }
    return Ok(());
  }
  let rows = sqlx::query(
    "SELECT user_id, role
     FROM workspace_effective_roles
     WHERE workspace_id = $1
     ORDER BY user_id",
  )
  .bind(batch.operation.source_workspace_id)
  .fetch_all(&mut **tx)
  .await
  .map_err(PgWorkspaceContentOperationRepository::storage)?;
  let mut recipients = rows
    .into_iter()
    .map(|row| (row.get::<Uuid, _>("user_id"), row.get::<String, _>("role")))
    .collect::<Vec<_>>();
  if !recipients
    .iter()
    .any(|(user_id, _)| *user_id == batch.operation.actor_id)
  {
    recipients.push((batch.operation.actor_id, "Actor".to_string()));
    recipients.sort_by_key(|(user_id, _)| *user_id);
  }
  // Role changes cannot revoke an admitted operation. Recipient IDs still
  // fence concurrent joins/leaves so no current source member is omitted.
  let expected_recipients = batch
    .recipient_intents
    .iter()
    .map(|intent| intent.recipient_id)
    .collect::<BTreeSet<_>>();
  let actual_recipients = recipients
    .into_iter()
    .map(|(user_id, _)| user_id)
    .collect::<BTreeSet<_>>();
  if actual_recipients != expected_recipients {
    return Err(publication_failure(
      WorkspaceContentErrorCode::MoveRecipientSnapshotChanged,
    ));
  }
  Ok(())
}

pub(super) async fn verify_move_manifest(
  tx: &mut Transaction<'_, Postgres>,
  batch: &WorkspaceContentMovePublicationBatch,
) -> AuthResult<()> {
  let rows = sqlx::query(
    "SELECT source_workspace_id, source_kind, source_id,
            target_workspace_id, target_kind, target_id
     FROM workspace_content_operation_mappings
     WHERE operation_id = $1
     ORDER BY source_workspace_id, source_kind, source_id
     FOR UPDATE",
  )
  .bind(batch.operation.id)
  .fetch_all(&mut **tx)
  .await
  .map_err(PgWorkspaceContentOperationRepository::storage)?;
  let mut durable = rows
    .into_iter()
    .map(|row| {
      WorkspaceContentIdMapping::new(
        make_resource(
          row.get("source_workspace_id"),
          row.get("source_kind"),
          row.get("source_id"),
        )?,
        make_resource(
          row.get("target_workspace_id"),
          row.get("target_kind"),
          row.get("target_id"),
        )?,
      )
      .map_err(|_| AuthError::Storage(WorkspaceContentErrorCode::MappingPlanInvalid.as_str().to_string()))
    })
    .collect::<AuthResult<Vec<_>>>()?;
  durable.sort_by(|left, right| left.source.cmp(&right.source));
  let mut expected = batch.mappings.clone();
  expected.sort_by(|left, right| left.source.cmp(&right.source));
  if durable != expected {
    return Err(publication_failure(WorkspaceContentErrorCode::MoveMappingChanged));
  }
  let expected_manifest = serde_json::to_value(&batch.revision_manifest)
    .map_err(|_| AuthError::Storage(WorkspaceContentErrorCode::EncodingFailed.as_str().to_string()))?;
  let expected_hash = hash_values(std::slice::from_ref(&expected_manifest))?;
  let persisted_manifest: Option<(serde_json::Value, String)> = sqlx::query_as(
    "SELECT manifest, manifest_hash
     FROM workspace_content_move_revision_manifests
     WHERE operation_id = $1
     FOR UPDATE",
  )
  .bind(batch.operation.id)
  .fetch_optional(&mut **tx)
  .await
  .map_err(PgWorkspaceContentOperationRepository::storage)?;
  if persisted_manifest
    .as_ref()
    .is_none_or(|(manifest, hash)| manifest != &expected_manifest || !hash.eq_ignore_ascii_case(&expected_hash))
  {
    return Err(publication_failure(
      WorkspaceContentErrorCode::MovePersistedRevisionManifestChanged,
    ));
  }
  let mut current = capture_move_revision_manifest(tx, &batch.operation, &batch.mappings, true).await?;
  align_legacy_overview_manifest(
    &mut current,
    &batch.revision_manifest,
    batch.operation.kind,
    &batch.mappings,
  )?;
  if let Some(code) = diagnose_move_manifest_changes(
    batch.operation.id,
    batch.operation.kind,
    "publication",
    &current,
    &batch.revision_manifest,
  ) {
    return Err(publication_failure(code));
  }
  Ok(())
}

/// A deployed manifest without overview facts cannot absorb later settings.
/// Deployed V1 manifests without non-null `introduction` bindings also align
/// cleanly against post-cutover V2 snapshots while preserving byte-identical V1
/// hash verification on the stored receipt.
pub(super) fn align_legacy_overview_manifest(
  current: &mut WorkspaceContentMoveRevisionManifest,
  stored: &WorkspaceContentMoveRevisionManifest,
  kind: WorkspaceContentOperationKind,
  mappings: &[WorkspaceContentIdMapping],
) -> AuthResult<()> {
  if stored.overview.is_none() {
    if current
      .overview
      .as_ref()
      .is_some_and(|overview| !overview.affected_settings_empty(kind, mappings))
    {
      return Err(publication_failure(WorkspaceContentErrorCode::PreflightStale));
    }
    current.overview = None;
    return Ok(());
  }
  if let (Some(current_overview), Some(stored_overview)) = (current.overview.as_mut(), stored.overview.as_ref()) {
    align_v1_v2_overview_settings(&mut current_overview.source.settings, &stored_overview.source.settings);
    if let (Some(cur_target), Some(stored_target)) = (current_overview.target.as_mut(), stored_overview.target.as_ref())
    {
      align_v1_v2_overview_settings(&mut cur_target.settings, &stored_target.settings);
    }
  }
  Ok(())
}

fn align_v1_v2_overview_settings(
  current: &mut myoxus_application::workspace_content_operation::overview::PersistedMoveOverviewSettings,
  stored: &myoxus_application::workspace_content_operation::overview::PersistedMoveOverviewSettings,
) {
  use myoxus_application::workspace_content_operation::overview::PersistedMoveOverviewSettings;
  if matches!(stored, PersistedMoveOverviewSettings::V1(_))
    && matches!(current, PersistedMoveOverviewSettings::V2(_))
    && !stored.has_legacy_introduction()
    && current.semantically_matches_v2(stored)
  {
    *current = stored.clone();
  }
}

pub(super) fn normalized_move_manifests(
  kind: WorkspaceContentOperationKind,
  left: &WorkspaceContentMoveRevisionManifest,
  right: &WorkspaceContentMoveRevisionManifest,
) -> (
  WorkspaceContentMoveRevisionManifest,
  WorkspaceContentMoveRevisionManifest,
) {
  let mut current = left.clone();
  let mut expected = right.clone();
  // The raw snapshot/tail proof, not noncanonical Any-map serialization,
  // owns offset freshness. All typed occurrences still compare exactly.
  if current.documents.iter().zip(&expected.documents).all(|(left, right)| {
    left.resource == right.resource
      && left.reference_source_sha256.is_some()
      && left.reference_source_sha256 == right.reference_source_sha256
  }) {
    for manifest in [&mut current, &mut expected] {
      if let Some(plans) = &mut manifest.reference_plans {
        for plan in plans {
          plan.snapshot_sha256.clear();
        }
      }
    }
  }
  if matches!(
    kind,
    WorkspaceContentOperationKind::Move | WorkspaceContentOperationKind::ExtractFolder
  ) {
    // Identity-preserving transfer retains live grants and metadata on the same document IDs.
    // Generic metadata freshness includes permission-write timestamps, so it
    // is not a content fence. Sequence and ownership counts still protect
    // the transferred bytes and workspace-qualified children.
    // Keep persisted manifests unchanged, including deployed-version records.
    for manifest in [&mut current, &mut expected] {
      for document in &mut manifest.documents {
        document.acl_hash.clear();
        document.metadata_hash.clear();
        document.metadata_revision = 0;
        // Deployed manifests may include view counters. They describe source
        // workspace usage, not transferable content or ownership freshness.
        document.ownership_row_counts.remove("workspace_doc_view_daily");
        // Older plans counted regenerable HTML copies, which no longer exist after migration 1113.
        document.ownership_row_counts.remove("public_render_artifacts");
        // An empty retired child cannot make a deployed move plan stale.
        // Plans that observed actual legacy rows must obtain fresh evidence.
        for retired in ["ai_workspace_doc_embeddings", "ai_workspace_ignored_docs"] {
          if document.ownership_row_counts.get(retired) == Some(&0) {
            document.ownership_row_counts.remove(retired);
          }
        }
      }
      manifest.workspaces.clear();
    }
  }
  (current, expected)
}

/// Diagnose each failed fence separately. Compare the same normalized evidence
/// as publication; log only component names and SQL identities, never payloads
/// or hashes. The first concrete cause is durable, every cause is logged.
pub(super) fn diagnose_move_manifest_changes(
  operation_id: Uuid,
  kind: WorkspaceContentOperationKind,
  phase: &str,
  left: &WorkspaceContentMoveRevisionManifest,
  right: &WorkspaceContentMoveRevisionManifest,
) -> Option<WorkspaceContentErrorCode> {
  let (current, expected) = normalized_move_manifests(kind, left, right);
  let mut first = None;
  let mut changed = |code: WorkspaceContentErrorCode, component: &str, resource_id: Option<Uuid>| {
    error!(%operation_id, phase, cause = code.as_str(), reason = code.safe_message(),
      component, resource_id = ?resource_id, "workspace_content.manifest_condition_failed");
    first.get_or_insert(code);
  };
  if current.overview != expected.overview {
    changed(WorkspaceContentErrorCode::PreflightStale, "workspace_overview", None);
  }
  if current
    .documents
    .iter()
    .map(|document| document.doc_id)
    .collect::<Vec<_>>()
    != expected
      .documents
      .iter()
      .map(|document| document.doc_id)
      .collect::<Vec<_>>()
  {
    changed(
      WorkspaceContentErrorCode::MoveDocumentIdentityChanged,
      "document_inventory",
      None,
    );
  }
  let documents_by_id = current
    .documents
    .iter()
    .map(|document| (document.doc_id, document))
    .collect::<BTreeMap<_, _>>();
  // Inventory changes must not compare two different documents and falsely
  // diagnose their differing payloads as concurrent content edits.
  for planned in &expected.documents {
    let Some(actual) = documents_by_id.get(&planned.doc_id) else {
      changed(
        WorkspaceContentErrorCode::MoveDocumentIdentityChanged,
        "document_missing",
        Some(planned.doc_id),
      );
      continue;
    };
    if actual.resource != planned.resource {
      changed(
        WorkspaceContentErrorCode::MoveDocumentIdentityChanged,
        "document_identity",
        Some(planned.doc_id),
      );
    }
    if actual.content_sequence != planned.content_sequence || actual.content_hash != planned.content_hash {
      changed(
        WorkspaceContentErrorCode::MoveContentRevisionChanged,
        "document_content",
        Some(planned.doc_id),
      );
    }
    if actual.reference_source_sha256 != planned.reference_source_sha256 {
      changed(
        WorkspaceContentErrorCode::NativeReferenceSnapshotChanged,
        "reference_snapshot",
        Some(planned.doc_id),
      );
    }
    if actual.metadata_revision != planned.metadata_revision || actual.metadata_hash != planned.metadata_hash {
      changed(
        WorkspaceContentErrorCode::MoveDocumentMetadataChanged,
        "document_metadata_revision",
        Some(planned.doc_id),
      );
    }
    if actual.acl_hash != planned.acl_hash {
      changed(
        WorkspaceContentErrorCode::MoveDocumentAclChanged,
        "document_acl",
        Some(planned.doc_id),
      );
    }
    for table in actual
      .ownership_row_counts
      .keys()
      .chain(planned.ownership_row_counts.keys())
      .collect::<BTreeSet<_>>()
    {
      if actual.ownership_row_counts.get(table) != planned.ownership_row_counts.get(table) {
        changed(
          WorkspaceContentErrorCode::MoveRelatedRowsChanged,
          table,
          Some(planned.doc_id),
        );
      }
    }
  }
  for (different, code, component) in [
    (
      current.blobs != expected.blobs,
      WorkspaceContentErrorCode::MoveBlobMetadataChanged,
      "blob_metadata",
    ),
    (
      current.organizer_roots != expected.organizer_roots,
      WorkspaceContentErrorCode::MoveWorkspaceRootChanged,
      "organizer_roots",
    ),
    (
      current.databases != expected.databases,
      WorkspaceContentErrorCode::MoveDatabaseContentChanged,
      "database_content",
    ),
    (
      current.workspaces != expected.workspaces,
      WorkspaceContentErrorCode::MoveWorkspacePolicyChanged,
      "workspace_policy",
    ),
    (
      current.tags != expected.tags,
      WorkspaceContentErrorCode::MoveTagPlanChanged,
      "tag_plan",
    ),
    (
      current.reference_plans != expected.reference_plans,
      WorkspaceContentErrorCode::MoveNativeReferencePlanChanged,
      "native_reference_plan",
    ),
    (
      current.history_reference_lineage != expected.history_reference_lineage,
      WorkspaceContentErrorCode::MoveHistoryReferencesChanged,
      "history_reference_lineage",
    ),
    (
      current.organizer_reference_decisions != expected.organizer_reference_decisions
        || current.organizer_reference_revision != expected.organizer_reference_revision,
      WorkspaceContentErrorCode::MoveOrganizerReferencesChanged,
      "organizer_references",
    ),
    (
      current.undo_extract_folder_id != expected.undo_extract_folder_id,
      WorkspaceContentErrorCode::MoveUndoFolderChanged,
      "undo_folder",
    ),
  ] {
    if different {
      changed(code, component, None);
    }
  }
  debug_assert_eq!(first.is_none(), current == expected);
  first
}

pub(super) const MOVE_DOCUMENT_OWNERSHIP_TABLES: &[(&str, &str, bool)] = &[
  ("doc_updates", "doc_id", false),
  ("doc_histories", "doc_id", false),
  ("doc_snapshots", "doc_id", false),
  ("comments", "doc_id", false),
  ("comment_attachments", "doc_id", false),
  ("document_initial_sync_audit", "doc_id", false),
  ("document_version", "doc_id", false),
  ("document_graph_index_state", "doc_id", false),
  ("search_content", "doc_id", false),
  ("copilot_sessions", "doc_id", false),
  ("git_sync_bindings", "doc_id", false),
  ("pdf_export_jobs", "doc_id", false),
  ("pdf_export_render_audit", "doc_id", false),
  ("public_asset_manifest", "doc_id", false),
  ("workspace_tag_document_assignments", "doc_id", false),
  ("document_graph_occurrences", "source_doc_id", false),
];

pub(crate) const MOVE_DATABASE_OWNERSHIP_TABLES: &[&str] = &[
  "workspace_database_row_templates",
  "database_activity_events",
  "workspace_database_row_search",
  "database_import_jobs",
  "database_row_reminders",
  "database_document_references",
];

pub(super) const MOVE_DATABASE_CORE_CHILD_TABLES: &[&str] = &[
  "workspace_database_fields",
  "workspace_database_views",
  "workspace_database_rows",
  "workspace_database_cell_values",
];

pub(super) async fn ownership_row_counts(
  tx: &mut Transaction<'_, Postgres>,
  workspace_id: Uuid,
  doc_id: Uuid,
  publication_lock: bool,
) -> AuthResult<std::collections::BTreeMap<String, u64>> {
  let mut counts = std::collections::BTreeMap::new();
  for (table, column, text_id) in MOVE_DOCUMENT_OWNERSHIP_TABLES {
    let cast = if *text_id { "::text" } else { "" };
    let count: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
      "SELECT count(*) FROM {table} WHERE workspace_id = $1 AND {column} = $2{cast}"
    )))
    .bind(workspace_id)
    .bind(doc_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(|error| move_revision_database_error(error, publication_lock))?;
    counts.insert(
      (*table).to_string(),
      u64::try_from(count)
        .map_err(|_| AuthError::Storage(WorkspaceContentErrorCode::ResourceCountInvalid.as_str().to_string()))?,
    );
  }
  Ok(counts)
}

pub(super) async fn database_ownership_row_counts(
  tx: &mut Transaction<'_, Postgres>,
  workspace_id: Uuid,
  database_id: Uuid,
  publication_lock: bool,
) -> AuthResult<std::collections::BTreeMap<String, u64>> {
  let mut counts = std::collections::BTreeMap::new();
  for table in MOVE_DATABASE_OWNERSHIP_TABLES {
    let count: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
      "SELECT count(*) FROM {table} WHERE workspace_id = $1 AND database_id = $2"
    )))
    .bind(workspace_id)
    .bind(database_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(|error| move_revision_database_error(error, publication_lock))?;
    counts.insert(
      (*table).to_string(),
      u64::try_from(count)
        .map_err(|_| AuthError::Storage(WorkspaceContentErrorCode::ResourceCountInvalid.as_str().to_string()))?,
    );
  }
  Ok(counts)
}

pub(super) async fn capture_database_child_revisions(
  tx: &mut Transaction<'_, Postgres>,
  workspace_id: Uuid,
  database_id: Uuid,
  lock: bool,
) -> AuthResult<Vec<serde_json::Value>> {
  let lock_clause = if lock { " FOR UPDATE" } else { "" };
  let mut revisions = Vec::new();
  for (table, workspace_qualified) in MOVE_DATABASE_CORE_CHILD_TABLES
    .iter()
    .map(|table| (*table, false))
    .chain(MOVE_DATABASE_OWNERSHIP_TABLES.iter().map(|table| (*table, true)))
  {
    let workspace_predicate = if workspace_qualified {
      "workspace_id = $2 AND "
    } else {
      ""
    };
    let sql = format!(
      "SELECT to_jsonb(child) AS child
       FROM {table} child
       WHERE {workspace_predicate}database_id = $1
       ORDER BY to_jsonb(child)::text{lock_clause}"
    );
    let query = sqlx::query(sqlx::AssertSqlSafe(sql.as_str())).bind(database_id);
    let rows = if workspace_qualified {
      query.bind(workspace_id).fetch_all(&mut **tx).await
    } else {
      query.fetch_all(&mut **tx).await
    }
    .map_err(|error| move_revision_database_error(error, lock))?;
    revisions.extend(rows.into_iter().map(|row| {
      serde_json::json!({
        "table": table,
        "row": row.get::<serde_json::Value, _>("child"),
      })
    }));
  }
  Ok(revisions)
}

pub(super) async fn capture_doc_content_revision(
  tx: &mut Transaction<'_, Postgres>,
  workspace_id: Uuid,
  doc_id: Uuid,
  publication_lock: bool,
) -> AuthResult<(i64, String)> {
  let rows = sqlx::query(
    "SELECT sequence, payload
     FROM doc_updates
     WHERE workspace_id = $1 AND doc_id = $2
     ORDER BY sequence
     FOR UPDATE",
  )
  .bind(workspace_id)
  .bind(doc_id)
  .fetch_all(&mut **tx)
  .await
  .map_err(|error| move_revision_database_error(error, publication_lock))?;
  let mut digest = Sha256::new();
  let mut sequence = 0_i64;
  for row in rows {
    sequence = row.get("sequence");
    digest.update(sequence.to_be_bytes());
    digest.update(row.get::<Vec<u8>, _>("payload"));
  }
  Ok((sequence, hex::encode(digest.finalize())))
}

/// Materialize a prepared classification in the existing content transaction.
/// Existing rows always win metadata; archive/delete cannot race its SHARE lock.
pub(super) async fn materialize_operation_tag(
  tx: &mut Transaction<'_, Postgres>,
  prepared: &WorkspaceTag,
  actor_id: Uuid,
  must_exist: bool,
) -> AuthResult<()> {
  if PgWorkspaceTagRepository::is_retired_id_in_tx(tx, prepared.workspace_id, &prepared.id.to_string())
    .await
    .map_err(publication_repository_error)?
  {
    return Err(publication_failure(
      WorkspaceContentErrorCode::PreparedTagIdentityWasRetired,
    ));
  }
  let existing = sqlx::query(sqlx::AssertSqlSafe(format!(
    "{} WHERE id=$1 FOR SHARE",
    PgWorkspaceTagRepository::SELECT_TAG
  )))
  .bind(prepared.id)
  .fetch_optional(&mut **tx)
  .await
  .map_err(PgWorkspaceContentOperationRepository::storage)?;
  if let Some(existing) = existing {
    let target = PgWorkspaceTagRepository::row_to_tag(&existing)
      .map_err(|_| AuthError::InvalidInput(WorkspaceContentErrorCode::SourceTagInvalid.as_str().into()))?;
    if target.workspace_id != prepared.workspace_id
      || !myoxus_application::workspace_content_operation::preflight::tag_target_is_reusable(
        &prepared.name,
        prepared.archived_at.is_some(),
        &target.name,
        target.archived_at.is_some(),
      )
    {
      return Err(publication_failure(
        WorkspaceContentErrorCode::PreparedTagIsNoLongerReusable,
      ));
    }
  } else {
    if must_exist {
      return Err(AuthError::InvalidInput(
        WorkspaceContentErrorCode::TargetDefinitionMissing.as_str().into(),
      ));
    }
    let mut tag = prepared.clone();
    let slug = WorkspaceTag::slug_base(&tag.name)
      .map_err(|_| AuthError::InvalidInput(WorkspaceContentErrorCode::SourceTagInvalid.as_str().into()))?;
    tag.created_by = Some(actor_id);
    tag.updated_by = Some(actor_id);
    tag.created_at = Utc::now();
    tag.updated_at = tag.created_at;
    for _ in 0..10_000 {
      tag.slug = PgWorkspaceTagRepository::available_slug_in_tx(tx, tag.workspace_id, &slug)
        .await
        .map_err(publication_repository_error)?;
      if PgWorkspaceTagRepository::insert_transfer_tag_in_tx(tx, &tag)
        .await
        .map_err(PgWorkspaceContentOperationRepository::storage)?
        .is_some()
      {
        return Ok(());
      }
      // A Read Committed Copy can see a concurrent winner after DO NOTHING.
      // A Serializable Move instead reaches the existing SQL retry path.
      if let Some(row) = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{} WHERE id=$1 FOR SHARE",
        PgWorkspaceTagRepository::SELECT_TAG
      )))
      .bind(tag.id)
      .fetch_optional(&mut **tx)
      .await
      .map_err(PgWorkspaceContentOperationRepository::storage)?
      {
        let existing = PgWorkspaceTagRepository::row_to_tag(&row)
          .map_err(|_| AuthError::InvalidInput(WorkspaceContentErrorCode::SourceTagInvalid.as_str().into()))?;
        if existing.workspace_id == tag.workspace_id
          && myoxus_application::workspace_content_operation::preflight::tag_target_is_reusable(
            &tag.name,
            tag.archived_at.is_some(),
            &existing.name,
            existing.archived_at.is_some(),
          )
        {
          return Ok(());
        }
        return Err(publication_failure(
          WorkspaceContentErrorCode::ConcurrentTagIdentityIsNotReusable,
        ));
      }
    }
    return Err(AuthError::InvalidInput(
      WorkspaceContentErrorCode::DatabaseUniqueConstraint.as_str().into(),
    ));
  }
  Ok(())
}

pub(super) async fn publish_move_tag_positions(
  tx: &mut Transaction<'_, Postgres>,
  operation: &WorkspaceContentOperationRecord,
  tags: &WorkspaceContentMoveTagManifest,
) -> AuthResult<()> {
  let workspace_id = operation
    .target_workspace_id
    .ok_or_else(|| AuthError::InvalidInput(WorkspaceContentErrorCode::TargetWorkspaceMissing.as_str().into()))?;
  let mut views = BTreeMap::new();
  for lineage in &tags.positions {
    // Explicit transfer is the historical-write exception used by portable
    // imports. Ordinary manual assignment still rejects archived new values.
    PgWorkspaceTagRepository::validate_references_in_tx(tx, workspace_id, &lineage.target_ids, &lineage.target_ids)
      .await
      .map_err(publication_tag_error)?;
    match &lineage.position {
      WorkspaceContentMoveTagPosition::Document { doc_id } => {
        for (position, id) in lineage.target_ids.iter().enumerate() {
          PgWorkspaceTagRepository::insert_document_assignment_in_tx(
            tx,
            workspace_id,
            *doc_id,
            *id,
            i32::try_from(position)
              .map_err(|_| AuthError::InvalidInput(WorkspaceContentErrorCode::MappingPlanInvalid.as_str().into()))?,
            Some(operation.actor_id),
          )
          .await
          .map_err(PgWorkspaceContentOperationRepository::storage)?;
        }
      }
      WorkspaceContentMoveTagPosition::Cell {
        database_id,
        row_id,
        field_id,
      } => {
        if lineage.source_ids == lineage.target_ids {
          continue;
        }
        PgDatabaseRepository::publish_workspace_content_tag_cell(
          tx,
          *database_id,
          *row_id,
          *field_id,
          &lineage.target_ids,
        )
        .await?;
      }
      WorkspaceContentMoveTagPosition::Template {
        database_id,
        template_id,
        field_id,
      } => {
        if lineage.source_ids == lineage.target_ids {
          continue;
        }
        PgDatabaseRepository::publish_workspace_content_tag_template(
          tx,
          workspace_id,
          *database_id,
          *template_id,
          *field_id,
          &lineage.target_ids,
        )
        .await?;
      }
      WorkspaceContentMoveTagPosition::Filter {
        database_id,
        view_id,
        path,
      } => {
        let key = (*database_id, *view_id);
        if let std::collections::btree_map::Entry::Vacant(e) = views.entry(key) {
          let config = PgDatabaseRepository::workspace_content_view_for_update(tx, *database_id, *view_id).await?;
          e.insert(config);
        }
        let config = views.get_mut(&key).expect("view loaded above");
        let value = config
          .pointer_mut(&format!("{path}/value"))
          .ok_or_else(|| publication_failure(WorkspaceContentErrorCode::MovedTagPredicateDisappeared))?;
        *value = filter_operand(&lineage.target_ids, value)?;
      }
    }
  }
  for ((database_id, view_id), config) in views {
    let expected = tags
      .positions
      .iter()
      .find(|lineage| {
        matches!(lineage.position,
      WorkspaceContentMoveTagPosition::Filter { database_id: d, view_id: v, .. } if d==database_id && v==view_id)
      })
      .expect("a mutated view has a predicate lineage");
    if !hash_values(std::slice::from_ref(&config))?.eq_ignore_ascii_case(&expected.container_hash) {
      return Err(publication_failure(
        WorkspaceContentErrorCode::MovedTagFilterContainerChanged,
      ));
    }
    PgDatabaseRepository::publish_workspace_content_view_tags(tx, database_id, view_id, &config).await?;
  }
  Ok(())
}

pub(super) fn mapped_tag_ids(ids: &[Uuid], mappings: &BTreeMap<Uuid, Uuid>) -> AuthResult<Vec<Uuid>> {
  let mut seen = BTreeSet::new();
  ids
    .iter()
    .map(|id| {
      mappings
        .get(id)
        .copied()
        .ok_or_else(|| publication_failure(WorkspaceContentErrorCode::OwnedTagClassificationChanged))
    })
    .collect::<AuthResult<Vec<_>>>()
    .map(|mut ids| {
      ids.retain(|id| seen.insert(*id));
      ids
    })
}

pub(super) fn tag_cell_ids(value: serde_json::Value) -> AuthResult<Vec<Uuid>> {
  use myoxus_domain::database::{DatabaseCellValueData, DatabaseFieldType};
  if value.is_null() {
    return Ok(Vec::new());
  }
  match crate::workspace_database::PgDatabaseRepository::map_cell_value_from_json(DatabaseFieldType::Tags, value) {
    Ok(DatabaseCellValueData::Tags(ids)) => Ok(ids),
    _ => Err(AuthError::InvalidInput(
      WorkspaceContentErrorCode::DatabaseSnapshotInvalid.as_str().into(),
    )),
  }
}

pub(super) fn filter_operand(ids: &[Uuid], previous: &serde_json::Value) -> AuthResult<serde_json::Value> {
  use myoxus_domain::database::DatabaseFilterValue;
  let value: DatabaseFilterValue = serde_json::from_value(previous.clone())
    .map_err(|_| AuthError::InvalidInput(WorkspaceContentErrorCode::DatabaseSnapshotInvalid.as_str().into()))?;
  let operand = match value {
    DatabaseFilterValue::OptionId(_) if ids.len() == 1 => serde_json::json!(ids[0]),
    DatabaseFilterValue::Ids(_) => serde_json::json!(ids),
    _ => {
      return Err(AuthError::InvalidInput(
        WorkspaceContentErrorCode::DatabaseSnapshotInvalid.as_str().into(),
      ));
    }
  };
  let mut mapped = previous.clone();
  let value = mapped
    .get_mut("value")
    .ok_or_else(|| AuthError::InvalidInput(WorkspaceContentErrorCode::DatabaseSnapshotInvalid.as_str().into()))?;
  *value = operand;
  Ok(mapped)
}

pub(super) fn same_filter_container(
  left: &WorkspaceContentMoveTagPosition,
  right: &WorkspaceContentMoveTagPosition,
) -> bool {
  matches!((left, right),
    (WorkspaceContentMoveTagPosition::Filter { database_id: ld, view_id: lv, .. },
     WorkspaceContentMoveTagPosition::Filter { database_id: rd, view_id: rv, .. }) if ld == rd && lv == rv)
}

pub(super) async fn capture_move_tag_manifest(
  tx: &mut Transaction<'_, Postgres>,
  operation: &WorkspaceContentOperationRecord,
  mappings: &[WorkspaceContentIdMapping],
  documents: &[WorkspaceContentMoveDocumentRevision],
  lock: bool,
) -> AuthResult<WorkspaceContentMoveTagManifest> {
  use myoxus_application::workspace_content_operation::preflight::tag_target_is_reusable;
  use myoxus_domain::database::DatabaseViewConfig;
  let target_workspace_id = operation
    .target_workspace_id
    .ok_or_else(|| AuthError::InvalidInput(WorkspaceContentErrorCode::TargetWorkspaceMissing.as_str().into()))?;
  let lock_clause = if lock { " FOR SHARE" } else { "" };
  let tag_map = mappings
    .iter()
    .filter(|mapping| mapping.source.kind() == WorkspaceContentResourceKind::Tag)
    .map(|mapping| {
      Ok((
        parse_move_uuid(mapping.source.resource_id(), "Tag")?,
        parse_move_uuid(mapping.target.resource_id(), "Tag")?,
      ))
    })
    .collect::<AuthResult<BTreeMap<_, _>>>()?;
  let source_rows = sqlx::query(sqlx::AssertSqlSafe(format!(
    "{} WHERE workspace_id=$1 AND id=ANY($2) ORDER BY id{lock_clause}",
    PgWorkspaceTagRepository::SELECT_TAG
  )))
  .bind(operation.source_workspace_id)
  .bind(tag_map.keys().copied().collect::<Vec<_>>())
  .fetch_all(&mut **tx)
  .await
  .map_err(PgWorkspaceContentOperationRepository::storage)?;
  let mut definitions = source_rows
    .iter()
    .map(PgWorkspaceTagRepository::row_to_tag)
    .collect::<Result<Vec<_>, _>>()
    .map_err(|_| AuthError::InvalidInput(WorkspaceContentErrorCode::SourceTagInvalid.as_str().into()))?;
  if definitions.len() != tag_map.len() {
    return Err(AuthError::NotFound(
      WorkspaceContentErrorCode::SourceTagMissing.as_str().into(),
    ));
  }
  let target_rows = sqlx::query(sqlx::AssertSqlSafe(format!(
    "{} WHERE workspace_id=$1 ORDER BY id{lock_clause}",
    PgWorkspaceTagRepository::SELECT_TAG
  )))
  .bind(target_workspace_id)
  .fetch_all(&mut **tx)
  .await
  .map_err(PgWorkspaceContentOperationRepository::storage)?;
  let mut catalog = target_rows
    .iter()
    .map(PgWorkspaceTagRepository::row_to_tag)
    .collect::<Result<Vec<_>, _>>()
    .map_err(|_| AuthError::InvalidInput(WorkspaceContentErrorCode::SourceTagInvalid.as_str().into()))?;
  let retired = sqlx::query_scalar::<_, String>(
    "SELECT external_id FROM workspace_tag_identities WHERE workspace_id=$1 AND retired_at IS NOT NULL",
  )
  .bind(target_workspace_id)
  .fetch_all(&mut **tx)
  .await
  .map_err(PgWorkspaceContentOperationRepository::storage)?
  .into_iter()
  .collect::<BTreeSet<_>>();
  let mut materializations = BTreeMap::new();
  definitions.sort_by_key(|tag| (tag.archived_at.is_some(), tag.id));
  for source in &definitions {
    let id = tag_map[&source.id];
    if retired.contains(&id.to_string()) {
      return Err(publication_failure(
        WorkspaceContentErrorCode::PlannedTagIdentityWasRetired,
      ));
    }
    if let Some(target) = catalog.iter().find(|tag| tag.id == id)
      && !tag_target_is_reusable(
        &source.name,
        source.archived_at.is_some(),
        &target.name,
        target.archived_at.is_some(),
      )
    {
      return Err(publication_failure(
        WorkspaceContentErrorCode::PlannedTagIsNoLongerReusable,
      ));
    }
    if let std::collections::btree_map::Entry::Vacant(entry) = materializations.entry(id) {
      let mut tag = source.clone();
      tag.id = id;
      tag.workspace_id = target_workspace_id;
      tag.name = WorkspaceTag::normalize_name(&tag.name)
        .map_err(|_| AuthError::InvalidInput(WorkspaceContentErrorCode::SourceTagInvalid.as_str().into()))?;
      if !catalog.iter().any(|target| target.id == id) {
        catalog.push(tag.clone());
      }
      entry.insert(tag);
    }
  }
  definitions.sort_by_key(|tag| tag.id);
  let mut positions = Vec::new();
  for document in documents {
    let ids = sqlx::query_scalar::<_, Uuid>(sqlx::AssertSqlSafe(format!(
      "SELECT tag_id FROM workspace_tag_document_assignments WHERE workspace_id=$1 AND doc_id=$2 ORDER BY position{lock_clause}")))
      .bind(operation.source_workspace_id).bind(document.doc_id).fetch_all(&mut **tx).await
      .map_err(PgWorkspaceContentOperationRepository::storage)?;
    positions.push(WorkspaceContentMoveTagLineage {
      position: WorkspaceContentMoveTagPosition::Document {
        doc_id: document.doc_id,
      },
      target_ids: mapped_tag_ids(&ids, &tag_map)?,
      source_ids: ids,
      container_hash: String::new(),
      context_hash: String::new(),
    });
  }
  // IDs are internal SQL identities. Only typed Tags fields enter the lineage.
  let mut view_configs = BTreeMap::new();
  for mapping in mappings
    .iter()
    .filter(|mapping| mapping.source.kind() == WorkspaceContentResourceKind::Database)
  {
    let database_id = parse_move_uuid(mapping.source.resource_id(), "Database")?;
    let fields = sqlx::query_scalar::<_, Uuid>(
      "SELECT id FROM workspace_database_fields WHERE database_id=$1 AND field_type='tags'",
    )
    .bind(database_id)
    .fetch_all(&mut **tx)
    .await
    .map_err(PgWorkspaceContentOperationRepository::storage)?
    .into_iter()
    .collect::<std::collections::HashSet<_>>();
    for row in sqlx::query(
      "SELECT c.row_id,c.field_id,c.value_json FROM workspace_database_cell_values c
       JOIN workspace_database_fields f ON f.id=c.field_id AND f.field_type='tags'
       JOIN workspace_database_rows r ON r.id=c.row_id AND r.deleted_at IS NULL
       WHERE c.database_id=$1 ORDER BY c.row_id,c.field_id",
    )
    .bind(database_id)
    .fetch_all(&mut **tx)
    .await
    .map_err(PgWorkspaceContentOperationRepository::storage)?
    {
      let ids = tag_cell_ids(row.get("value_json"))?;
      positions.push(WorkspaceContentMoveTagLineage {
        position: WorkspaceContentMoveTagPosition::Cell {
          database_id,
          row_id: row.get("row_id"),
          field_id: row.get("field_id"),
        },
        target_ids: mapped_tag_ids(&ids, &tag_map)?,
        source_ids: ids,
        container_hash: String::new(),
        context_hash: String::new(),
      });
    }
    for row in sqlx::query(
      "SELECT t.id, f.id AS field_id, t.initial_cell_values_json -> f.id::text AS value
       FROM workspace_database_row_templates t
       JOIN workspace_database_fields f ON f.database_id=t.database_id AND f.field_type='tags'
       WHERE t.database_id=$1 AND t.initial_cell_values_json ? f.id::text ORDER BY t.id,f.id",
    )
    .bind(database_id)
    .fetch_all(&mut **tx)
    .await
    .map_err(PgWorkspaceContentOperationRepository::storage)?
    {
      let ids = tag_cell_ids(row.get("value"))?;
      positions.push(WorkspaceContentMoveTagLineage {
        position: WorkspaceContentMoveTagPosition::Template {
          database_id,
          template_id: row.get("id"),
          field_id: row.get("field_id"),
        },
        target_ids: mapped_tag_ids(&ids, &tag_map)?,
        source_ids: ids,
        container_hash: String::new(),
        context_hash: String::new(),
      });
    }
    for row in sqlx::query("SELECT id, config_json FROM workspace_database_views WHERE database_id=$1 ORDER BY id")
      .bind(database_id)
      .fetch_all(&mut **tx)
      .await
      .map_err(PgWorkspaceContentOperationRepository::storage)?
    {
      let view_id: Uuid = row.get("id");
      let raw: serde_json::Value = row.get("config_json");
      let mut config: DatabaseViewConfig = serde_json::from_value(raw.clone())
        .map_err(|_| AuthError::InvalidInput(WorkspaceContentErrorCode::DatabaseSnapshotInvalid.as_str().into()))?;
      let container_hash = hash_values(std::slice::from_ref(&raw))?;
      let mut failure = None;
      myoxus_domain::database::rewrite_workspace_content_view_tags(&mut config, &fields, |path, context, ids| {
        match mapped_tag_ids(ids, &tag_map) {
          Ok(target_ids) => {
            positions.push(WorkspaceContentMoveTagLineage {
              position: WorkspaceContentMoveTagPosition::Filter {
                database_id,
                view_id,
                path: path.into(),
              },
              source_ids: ids.to_vec(),
              target_ids,
              container_hash: container_hash.clone(),
              context_hash: context.into(),
            });
          }
          Err(error) => failure = Some(error),
        }
        Ok(ids.to_vec())
      })
      .map_err(|_| {
        error!(
          dependency_code = "MIX_DATABASE_JSON_INVALID",
          cause = WorkspaceContentErrorCode::DatabaseSnapshotInvalid.as_str(),
          "workspace_content.database_view_invalid"
        );
        AuthError::InvalidInput(WorkspaceContentErrorCode::DatabaseSnapshotInvalid.as_str().into())
      })?;
      if let Some(error) = failure {
        return Err(error);
      }
      view_configs.insert((database_id, view_id), raw);
    }
  }
  let origin_id: Option<Uuid> =
    sqlx::query_scalar("SELECT origin_operation_id FROM workspace_content_operation_requests WHERE operation_id=$1")
      .bind(operation.id)
      .fetch_one(&mut **tx)
      .await
      .map_err(PgWorkspaceContentOperationRepository::storage)?;
  if let Some(origin_id) = origin_id {
    let origin_row = sqlx::query(
      "SELECT m.manifest,m.manifest_hash FROM workspace_content_move_revision_manifests m
       JOIN workspace_content_operations o ON o.id=m.operation_id AND o.status='succeeded'
       WHERE m.operation_id=$1 AND o.source_workspace_id=$2 AND o.target_workspace_id=$3
       AND EXISTS(SELECT 1 FROM workspace_content_publications p WHERE p.kind IN ('move','extract_folder') AND p.operation_id=o.id AND p.manifest_hash=o.manifest_hash)")
      .bind(origin_id).bind(target_workspace_id).bind(operation.source_workspace_id)
      .fetch_optional(&mut **tx).await.map_err(PgWorkspaceContentOperationRepository::storage)?
      .ok_or_else(|| publication_failure(WorkspaceContentErrorCode::UndoHasNoCommittedOriginReceipt))?;
    let origin: WorkspaceContentMoveRevisionManifest = serde_json::from_value(origin_row.get("manifest"))
      .map_err(|_| AuthError::InvalidInput(WorkspaceContentErrorCode::StagingManifestInvalid.as_str().into()))?;
    let origin_value = serde_json::to_value(&origin)
      .map_err(|_| AuthError::Storage(WorkspaceContentErrorCode::EncodingFailed.as_str().into()))?;
    if !origin_row
      .get::<String, _>("manifest_hash")
      .eq_ignore_ascii_case(&hash_values(&[origin_value])?)
    {
      return Err(publication_failure(
        WorkspaceContentErrorCode::UndoOriginLineageHashChanged,
      ));
    }
    let origin = origin
      .tags
      .filter(|tags| tags.version == MOVE_TAG_MANIFEST_VERSION)
      .ok_or_else(|| publication_failure(WorkspaceContentErrorCode::UndoTagLineageRequiresAFreshPreview))?;
    let current_positions = positions.clone();
    for position in &mut positions {
      let exact = origin.positions.iter().find(|old| {
        old.position == position.position
          && old.target_ids == position.source_ids
          && old.context_hash == position.context_hash
          && (position.container_hash.is_empty() || old.container_hash == position.container_hash)
      });
      // When a view was edited, restore only a uniquely identifiable unchanged
      // typed rule. Ambiguous duplicate predicates never use guessed offsets.
      let unique = if exact.is_none() && !position.container_hash.is_empty() {
        let matches = |candidate: &&WorkspaceContentMoveTagLineage| {
          same_filter_container(&candidate.position, &position.position)
            && candidate.context_hash == position.context_hash
            && candidate.target_ids == position.source_ids
        };
        let candidates = origin.positions.iter().filter(matches).collect::<Vec<_>>();
        let current_count = current_positions
          .iter()
          .filter(|candidate| {
            same_filter_container(&candidate.position, &position.position)
              && candidate.context_hash == position.context_hash
              && candidate.source_ids == position.source_ids
          })
          .count();
        (candidates.len() == 1 && current_count == 1).then(|| candidates[0])
      } else {
        None
      };
      if let Some(old) = exact.or(unique) {
        let mut restored = Vec::new();
        for id in &old.source_ids {
          let resolved = if catalog.iter().any(|tag| tag.id == *id) {
            *id
          } else {
            let definition = origin.definitions.iter().find(|tag| tag.id == *id).ok_or_else(|| {
              AuthError::InvalidInput(WorkspaceContentErrorCode::StagingManifestInvalid.as_str().into())
            })?;
            if let Some(target) = catalog
              .iter()
              .filter(|target| {
                tag_target_is_reusable(
                  &definition.name,
                  definition.archived_at.is_some(),
                  &target.name,
                  target.archived_at.is_some(),
                )
              })
              .min_by_key(|target| (target.archived_at.is_some(), target.id))
            {
              target.id
            } else {
              let mut allocated = None;
              for suffix in 0..10_000 {
                let id = Uuid::new_v5(&operation.id, format!("undo-tag:{}:{suffix}", definition.id).as_bytes());
                if retired.contains(&id.to_string()) || catalog.iter().any(|tag| tag.id == id) {
                  continue;
                }
                let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM workspace_tags WHERE id=$1)")
                  .bind(id)
                  .fetch_one(&mut **tx)
                  .await
                  .map_err(PgWorkspaceContentOperationRepository::storage)?;
                if !exists {
                  allocated = Some(id);
                  break;
                }
              }
              let id = allocated.ok_or_else(|| {
                AuthError::InvalidInput(WorkspaceContentErrorCode::MappingPlanInvalid.as_str().into())
              })?;
              let mut tag = definition.clone();
              tag.id = id;
              tag.workspace_id = target_workspace_id;
              materializations.insert(id, tag.clone());
              catalog.push(tag);
              id
            }
          };
          if !restored.contains(&resolved) {
            restored.push(resolved);
          }
        }
        position.target_ids = restored;
      }
    }
  }
  // Bind each published filter offset to the exact transferred representation.
  // Preserve unknown config properties: only verified typed operands are changed.
  for ((database_id, view_id), mut raw) in view_configs {
    for position in positions.iter().filter(|position| {
      matches!(position.position,
      WorkspaceContentMoveTagPosition::Filter { database_id: d, view_id: v, .. } if d == database_id && v == view_id)
    }) {
      let WorkspaceContentMoveTagPosition::Filter { path, .. } = &position.position else {
        unreachable!()
      };
      let value = raw
        .pointer_mut(&format!("{path}/value"))
        .ok_or_else(|| AuthError::InvalidInput(WorkspaceContentErrorCode::DatabaseSnapshotInvalid.as_str().into()))?;
      *value = filter_operand(&position.target_ids, value)?;
    }
    let hash = hash_values(&[raw])?;
    for position in positions.iter_mut().filter(|position| {
      matches!(position.position,
      WorkspaceContentMoveTagPosition::Filter { database_id: d, view_id: v, .. } if d == database_id && v == view_id)
    }) {
      position.container_hash = hash.clone();
    }
  }
  positions.sort_by(|left, right| left.position.cmp(&right.position));
  Ok(WorkspaceContentMoveTagManifest {
    version: MOVE_TAG_MANIFEST_VERSION,
    definitions,
    materializations: materializations.into_values().collect(),
    positions,
  })
}

pub(super) async fn capture_move_revision_manifest(
  tx: &mut Transaction<'_, Postgres>,
  operation: &WorkspaceContentOperationRecord,
  mappings: &[WorkspaceContentIdMapping],
  lock: bool,
) -> AuthResult<WorkspaceContentMoveRevisionManifest> {
  let lock_clause = if lock { " FOR UPDATE" } else { "" };
  let mut documents = Vec::new();
  let mut reference_plans = Vec::new();
  let mut history_reference_lineage = Vec::new();
  for mapping in mappings
    .iter()
    .filter(|mapping| mapping.source.kind() == WorkspaceContentResourceKind::Document)
  {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
      "SELECT id, metadata_revision, to_jsonb(docs) AS metadata
       FROM docs
       WHERE workspace_id = $1 AND external_id = $2 AND deleted_at IS NULL{lock_clause}"
    )))
    .bind(mapping.source.workspace_id())
    .bind(mapping.source.resource_id())
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| move_revision_database_error(error, lock))?
    .ok_or_else(|| AuthError::NotFound(WorkspaceContentErrorCode::SourceDocumentMissing.as_str().to_string()))?;
    let doc_id: Uuid = row.get("id");
    let (content_sequence, content_hash) =
      capture_doc_content_revision(tx, mapping.source.workspace_id(), doc_id, lock).await?;
    if lock {
      sqlx::query("SELECT user_id FROM doc_user_permissions WHERE doc_id = $1 ORDER BY user_id FOR UPDATE")
        .bind(doc_id)
        .fetch_all(&mut **tx)
        .await
        .map_err(|error| move_revision_database_error(error, lock))?;
    }
    let acl_rows = sqlx::query(
      "SELECT user_id, role
         FROM doc_user_permissions
        WHERE doc_id = $1
        ORDER BY user_id, role",
    )
    .bind(doc_id)
    .fetch_all(&mut **tx)
    .await
    .map_err(|error| move_revision_database_error(error, lock))?
    .into_iter()
    .map(|row| {
      serde_json::json!({
        "userId": row.get::<Uuid, _>("user_id"),
        "role": row.get::<String, _>("role"),
      })
    })
    .collect::<Vec<_>>();
    let (snapshot, reference_source_sha256) =
      crate::doc::SqlxDocStore::load_reference_snapshot_in_tx(tx, mapping.source.workspace_id(), doc_id).await?;
    let mut exists = BTreeMap::new();
    for target in myoxus_application::workspace_content_operation::copy::native_document_reference_targets(
      &mapping.source,
      &snapshot,
    )? {
      let canonical = resolve_document_reference_in_tx(tx, &target).await?;
      exists.insert(target, canonical);
    }
    reference_plans.push(
      myoxus_application::workspace_content_operation::copy::prepare_native_reference_plan_with_resolver(
        &mapping.source,
        &snapshot,
        mappings,
        false,
        |target| std::future::ready(Ok(exists.get(&target).cloned().flatten())),
      )
      .await?,
    );
    history_reference_lineage
      .extend(crate::doc::reference_lineage::capture_in_tx(tx, doc_id, &mapping.source, mappings).await?);
    documents.push(WorkspaceContentMoveDocumentRevision {
      resource: mapping.source.clone(),
      doc_id,
      content_sequence,
      content_hash,
      reference_source_sha256: Some(reference_source_sha256),
      metadata_revision: row.get("metadata_revision"),
      metadata_hash: hash_values(&[row.get("metadata")])?,
      acl_hash: hash_values(&acl_rows)?,
      ownership_row_counts: ownership_row_counts(tx, mapping.source.workspace_id(), doc_id, lock).await?,
    });
  }

  let mut blobs = Vec::new();
  for mapping in mappings
    .iter()
    .filter(|mapping| mapping.source.kind() == WorkspaceContentResourceKind::Blob)
  {
    let metadata: serde_json::Value = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
      "SELECT to_jsonb(blobs) FROM blobs
       WHERE workspace_id = $1 AND key = $2 AND deleted_at IS NULL{lock_clause}"
    )))
    .bind(mapping.source.workspace_id())
    .bind(mapping.source.resource_id())
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| move_revision_database_error(error, lock))?
    .ok_or_else(|| AuthError::NotFound(WorkspaceContentErrorCode::SourceBlobMissing.as_str().to_string()))?;
    blobs.push(WorkspaceContentMoveBlobRevision {
      resource: mapping.source.clone(),
      metadata_hash: hash_values(&[metadata])?,
    });
  }

  // Reuse the coherent transaction-local document reader and canonical Organizer
  // codec. Only contained placements are bound; unrelated rows stay out of the fence.
  let folder_doc_id: Option<Uuid> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
    "SELECT id FROM docs WHERE workspace_id=$1 AND external_id=$2 AND deleted_at IS NULL{lock_clause}"
  )))
  .bind(operation.source_workspace_id)
  .bind(format!("db${}$folders", operation.source_workspace_id))
  .fetch_optional(&mut **tx)
  .await
  .map_err(|error| move_revision_database_error(error, lock))?;
  let source_organizer_bytes = match folder_doc_id {
    Some(id) => {
      crate::doc::SqlxDocStore::load_reference_snapshot_in_tx(tx, operation.source_workspace_id, id)
        .await?
        .0
    }
    None => Vec::new(),
  };
  let source_organizer = OrganizerSnapshot::from_update(operation.source_workspace_id, &source_organizer_bytes)
    .map_err(myoxus_application::workspace_content_operation::organizer_failure)?;
  let mut organizer_targets = BTreeMap::new();
  for row in source_organizer.contained_resource_rows(mappings) {
    if let Some(resource) = row
      .resource_reference(operation.source_workspace_id)
      .map_err(myoxus_application::workspace_content_operation::organizer_failure)?
    {
      let target = resolve_resource_reference_in_tx(tx, &resource).await?;
      organizer_targets.insert(resource, target);
    }
  }
  let organizer_reference_decisions =
    myoxus_application::workspace_content_operation::organizer_stage::prepare_organizer_reference_decisions(
      &source_organizer,
      mappings,
      |resource| {
        std::future::ready(
          organizer_targets
            .get(&resource)
            .cloned()
            .ok_or_else(|| AuthError::Storage(WorkspaceContentErrorCode::InventoryInvalid.as_str().into())),
        )
      },
    )
    .await?;
  let organizer_reference_revision = source_organizer.contained_reference_revision(mappings);
  let mut organizer_roots = Vec::new();
  let mut workspace_ids = [
    operation.source_workspace_id,
    operation
      .target_workspace_id
      .ok_or_else(|| AuthError::InvalidInput(WorkspaceContentErrorCode::TargetWorkspaceMissing.as_str().to_string()))?,
  ];
  workspace_ids.sort();
  for workspace_id in workspace_ids {
    sqlx::query(sqlx::AssertSqlSafe(format!(
      "SELECT id FROM docs
       WHERE workspace_id = $1 AND id = $1 AND is_workspace_root AND deleted_at IS NULL{lock_clause}"
    )))
    .bind(workspace_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| move_revision_database_error(error, lock))?
    .ok_or_else(|| AuthError::NotFound(WorkspaceContentErrorCode::SourceRootMissing.as_str().to_string()))?;
    let (content_sequence, content_hash) = capture_doc_content_revision(tx, workspace_id, workspace_id, lock).await?;
    organizer_roots.push(WorkspaceContentMoveOrganizerRevision {
      workspace_id,
      content_sequence,
      content_hash,
    });
  }

  let mut databases = Vec::new();
  for mapping in mappings
    .iter()
    .filter(|mapping| mapping.source.kind() == WorkspaceContentResourceKind::Database)
  {
    let database_id = parse_move_uuid(mapping.source.resource_id(), "Database")?;
    let parent_edit_revision: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
      "SELECT edit_revision FROM workspace_databases
       WHERE workspace_id = $1 AND id = $2 AND deleted_at IS NULL{lock_clause}"
    )))
    .bind(mapping.source.workspace_id())
    .bind(database_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| move_revision_database_error(error, lock))?
    .ok_or_else(|| AuthError::NotFound(WorkspaceContentErrorCode::SourceDatabaseMissing.as_str().to_string()))?;
    let child_rows = capture_database_child_revisions(tx, mapping.source.workspace_id(), database_id, lock).await?;
    databases.push(WorkspaceContentMoveDatabaseRevision {
      resource: mapping.source.clone(),
      parent_edit_revision,
      child_revision_hash: hash_values(&child_rows)?,
      ownership_row_counts: database_ownership_row_counts(tx, mapping.source.workspace_id(), database_id, lock).await?,
    });
  }

  let mut workspaces = Vec::new();
  let mut overview_states = BTreeMap::new();
  for workspace_id in workspace_ids {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
      "SELECT id, owner_principal_type::text AS owner_principal_type,
              owner_principal_id, overview_settings, overview_revision, to_jsonb(workspaces) AS policy
       FROM workspaces WHERE id = $1 AND deleted_at IS NULL{lock_clause}"
    )))
    .bind(workspace_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| move_revision_database_error(error, lock))?
    .ok_or_else(|| {
      AuthError::NotFound(
        WorkspaceContentErrorCode::PublicationWorkspaceMissing
          .as_str()
          .to_string(),
      )
    })?;
    let membership_rows = sqlx::query(sqlx::AssertSqlSafe(format!(
      "SELECT to_jsonb(membership) AS membership
       FROM workspace_memberships membership
       WHERE workspace_id = $1
       ORDER BY user_id{lock_clause}"
    )))
    .bind(workspace_id)
    .fetch_all(&mut **tx)
    .await
    .map_err(|error| move_revision_database_error(error, lock))?
    .into_iter()
    .map(|row| row.get("membership"))
    .collect::<Vec<serde_json::Value>>();
    if myoxus_application::workspace_content_operation::overview::has_folder_mappings(mappings) {
      overview_states.insert(workspace_id, workspace_overview_state(&row, workspace_id)?);
    }
    workspaces.push(WorkspaceContentMoveWorkspaceRevision {
      workspace_id,
      owner_principal_type: row.get("owner_principal_type"),
      owner_principal_id: row.get("owner_principal_id"),
      policy_hash: hash_values(&[row.get("policy")])?,
      membership_hash: hash_values(&membership_rows)?,
    });
  }

  documents.sort_by(|left, right| left.resource.cmp(&right.resource));
  blobs.sort_by(|left, right| left.resource.cmp(&right.resource));
  databases.sort_by(|left, right| left.resource.cmp(&right.resource));
  let tags = capture_move_tag_manifest(tx, operation, mappings, &documents, lock).await?;
  let origin = sqlx::query(
    "SELECT o.kind, o.manifest_hash, t.source_folder_id, t.source_workspace_id,
            t.target_workspace_id, t.published_at, p.manifest_hash AS publication_hash
       FROM workspace_content_operation_requests r
       JOIN workspace_content_operations o ON o.id=r.origin_operation_id
       LEFT JOIN workspace_content_extract_targets t ON t.operation_id=o.id
       LEFT JOIN workspace_content_publications p ON p.kind='extract_folder' AND p.operation_id=o.id
      WHERE r.operation_id=$1",
  )
  .bind(operation.id)
  .fetch_optional(&mut **tx)
  .await
  .map_err(PgWorkspaceContentOperationRepository::storage)?;
  let undo_extract_folder_id =
    if let Some(origin) = origin.filter(|row| row.get::<String, _>("kind") == "extract_folder") {
      let folder: Option<String> = origin.get("source_folder_id");
      if folder.as_ref().is_none_or(|folder| {
        !mappings.iter().any(|mapping| {
          mapping.target.kind() == WorkspaceContentResourceKind::Folder && mapping.target.resource_id() == folder
        })
      }) || origin.get::<Option<Uuid>, _>("source_workspace_id") != operation.target_workspace_id
        || origin.get::<Option<Uuid>, _>("target_workspace_id") != Some(operation.source_workspace_id)
        || origin.get::<Option<chrono::DateTime<Utc>>, _>("published_at").is_none()
        || origin.get::<Option<String>, _>("publication_hash").as_deref()
          != Some(origin.get::<String, _>("manifest_hash").as_str())
      {
        return Err(publication_failure(
          WorkspaceContentErrorCode::UndoExtractHasNoMatchingPublishedFolderReceipt,
        ));
      }
      folder
    } else {
      None
    };
  let overview = if myoxus_application::workspace_content_operation::overview::has_folder_mappings(mappings) {
    let target_workspace_id = operation
      .target_workspace_id
      .ok_or_else(|| publication_failure(WorkspaceContentErrorCode::TargetWorkspaceMissing))?;
    Some(
      myoxus_application::workspace_content_operation::overview::WorkspaceContentOverviewSnapshot {
        source: overview_states
          .remove(&operation.source_workspace_id)
          .ok_or_else(|| publication_failure(WorkspaceContentErrorCode::PublicationWorkspaceMissing))?,
        target: Some(
          overview_states
            .remove(&target_workspace_id)
            .ok_or_else(|| publication_failure(WorkspaceContentErrorCode::PublicationWorkspaceMissing))?,
        ),
        extracted_folder_id: if operation.kind == WorkspaceContentOperationKind::ExtractFolder {
          Some(
            sqlx::query_scalar("SELECT source_folder_id FROM workspace_content_extract_targets WHERE operation_id=$1")
              .bind(operation.id)
              .fetch_one(&mut **tx)
              .await
              .map_err(PgWorkspaceContentOperationRepository::storage)?,
          )
        } else {
          None
        },
      },
    )
  } else {
    None
  };
  Ok(WorkspaceContentMoveRevisionManifest {
    overview,
    organizer_reference_decisions: Some(organizer_reference_decisions),
    organizer_reference_revision: Some(organizer_reference_revision),
    reference_plans: Some(reference_plans),
    history_reference_lineage,
    tags: Some(tags),
    undo_extract_folder_id,
    documents,
    blobs,
    organizer_roots,
    databases,
    workspaces,
  })
}

pub(super) fn parse_move_uuid(value: &str, _kind: &str) -> AuthResult<Uuid> {
  Uuid::parse_str(value)
    .map_err(|_| AuthError::InvalidInput(WorkspaceContentErrorCode::MappingPlanInvalid.as_str().into()))
}

pub(crate) fn move_conflict(error: sqlx::Error) -> AuthError {
  // PostgreSQL error details can include conflicting row values. SQLSTATE
  // retains the failure category without copying document or resource data.
  let database_code = error
    .as_database_error()
    .and_then(|error| error.code())
    .map(|code| code.into_owned());
  let constraint = error.as_database_error().and_then(|error| error.constraint());
  let table = error.as_database_error().and_then(|error| error.table());
  let code = match (database_code.as_deref(), constraint) {
    (Some("23503"), Some("workspace_tag_document_assignments_workspace_id_tag_id_fkey")) => {
      WorkspaceContentErrorCode::TagAssignmentConstraint
    }
    (Some("23503"), _) => WorkspaceContentErrorCode::DatabaseForeignKeyConstraint,
    (Some("23505"), _) => WorkspaceContentErrorCode::DatabaseUniqueConstraint,
    (Some("23514"), _) => WorkspaceContentErrorCode::DatabaseCheckConstraint,
    (Some("23502"), _) => WorkspaceContentErrorCode::DatabaseNotNullConstraint,
    (Some("40001"), _) => WorkspaceContentErrorCode::PublicationSerializationConflict,
    (Some("40P01"), _) => WorkspaceContentErrorCode::PublicationDeadlock,
    _ => {
      error!(
        database_code,
        database_error_kind = "sqlx",
        "workspace_content.database_unavailable"
      );
      return PgWorkspaceContentOperationRepository::storage(error);
    }
  };
  // PostgreSQL DETAIL contains row values. Schema-owned names and SQLSTATE
  // identify the precise violated condition without copying that payload.
  error!(
    database_code,
    constraint,
    table,
    cause = code.as_str(),
    "workspace_content.publication_constraint_failed"
  );
  AuthError::InvalidInput(code.as_str().into())
}

pub(super) fn move_revision_database_error(error: sqlx::Error, publication_lock: bool) -> AuthError {
  let is_serialization_failure = error
    .as_database_error()
    .and_then(|database_error| database_error.code())
    .is_some_and(|code| code == "40001");
  if publication_lock && is_serialization_failure {
    move_conflict(error)
  } else {
    PgWorkspaceContentOperationRepository::storage(error)
  }
}

pub(super) async fn insert_move_redirect(
  tx: &mut Transaction<'_, Postgres>,
  operation_id: Uuid,
  mapping: &WorkspaceContentIdMapping,
) -> AuthResult<()> {
  // The transaction proved ownership of this departing live address. A later
  // departure after Undo must replace its prior hop, not leave a redirect cycle.
  sqlx::query(
    "INSERT INTO workspace_content_operation_redirects
       (operation_id, source_workspace_id, source_kind, source_id,
        target_workspace_id, target_kind, target_id)
     VALUES ($1, $2, $3, $4, $5, $6, $7)
     ON CONFLICT (source_workspace_id, source_kind, source_id) DO UPDATE
       SET operation_id = EXCLUDED.operation_id,
           target_workspace_id = EXCLUDED.target_workspace_id,
           target_kind = EXCLUDED.target_kind,
           target_id = EXCLUDED.target_id,
           created_at = now()",
  )
  .bind(operation_id)
  .bind(mapping.source.workspace_id())
  .bind(mapping.source.kind().as_str())
  .bind(mapping.source.resource_id())
  .bind(mapping.target.workspace_id())
  .bind(mapping.target.kind().as_str())
  .bind(mapping.target.resource_id())
  .execute(&mut **tx)
  .await
  .map_err(PgWorkspaceContentOperationRepository::storage)?;
  Ok(())
}

/// Rewrite canonical typed values only. SQL identities and relational/nested
/// identities remain unchanged; the existing reference projection is rebuilt
/// inside the publication transaction after every moved Doc owns its target.
pub(super) async fn publish_move_database_references(
  tx: &mut Transaction<'_, Postgres>,
  batch: &WorkspaceContentMovePublicationBatch,
) -> AuthResult<()> {
  use crate::workspace_database::PgDatabaseRepository;
  let target_workspace_id = batch
    .operation
    .target_workspace_id
    .ok_or_else(|| publication_failure(WorkspaceContentErrorCode::MoveTargetMissing))?;
  let blobs = batch
    .mappings
    .iter()
    .filter(|mapping| mapping.source.kind() == WorkspaceContentResourceKind::Blob)
    .map(|mapping| {
      (
        mapping.source.resource_id().to_string(),
        mapping.target.resource_id().to_string(),
      )
    })
    .collect::<std::collections::HashMap<_, _>>();
  let documents = batch
    .revision_manifest
    .documents
    .iter()
    .map(|doc| (doc.doc_id, doc.doc_id))
    .collect::<std::collections::HashMap<_, _>>();
  let source_documents = batch
    .revision_manifest
    .documents
    .iter()
    .filter_map(|document| {
      batch
        .mappings
        .iter()
        .find(|mapping| mapping.source == document.resource)
        .map(|mapping| {
          (
            document.doc_id,
            mapping.source.resource_id().to_string(),
            mapping.target.resource_id().to_string(),
          )
        })
    })
    .collect::<Vec<_>>();
  for database in &batch.revision_manifest.databases {
    let id = parse_move_uuid(database.resource.resource_id(), "Database")?;
    PgDatabaseRepository::publish_workspace_content_database_references(
      tx,
      batch.operation.source_workspace_id,
      target_workspace_id,
      id,
      &source_documents,
      &documents,
      &blobs,
    )
    .await?;
  }
  Ok(())
}

pub(super) async fn load_full_move_doc(
  tx: &mut Transaction<'_, Postgres>,
  workspace_id: Uuid,
  doc_id: Uuid,
) -> AuthResult<Vec<u8>> {
  let snapshot =
    sqlx::query("SELECT payload, last_sequence FROM doc_snapshots WHERE workspace_id = $1 AND doc_id = $2")
      .bind(workspace_id)
      .bind(doc_id)
      .fetch_optional(&mut **tx)
      .await
      .map_err(PgWorkspaceContentOperationRepository::storage)?;
  let (snapshot_payload, last_sequence) = snapshot
    .map(|row| (row.get::<Vec<u8>, _>("payload"), row.get::<i64, _>("last_sequence")))
    .unwrap_or_else(|| (Vec::new(), -1));
  let tail = sqlx::query_scalar::<_, Vec<u8>>(
    "SELECT payload FROM doc_updates
     WHERE workspace_id = $1 AND doc_id = $2 AND sequence > $3
     ORDER BY sequence",
  )
  .bind(workspace_id)
  .bind(doc_id)
  .bind(last_sequence)
  .fetch_all(&mut **tx)
  .await
  .map_err(PgWorkspaceContentOperationRepository::storage)?;
  let mut updates = Vec::with_capacity(tail.len() + usize::from(!snapshot_payload.is_empty()));
  if !snapshot_payload.is_empty() {
    updates.push(snapshot_payload);
  }
  updates.extend(tail);
  match updates.len() {
    0 => Ok(Vec::new()),
    1 => Ok(updates.pop().unwrap_or_default()),
    _ => yjs::merge_updates(updates)
      .map_err(|_| AuthError::Storage(WorkspaceContentErrorCode::DocumentSnapshotInvalid.as_str().to_string())),
  }
}

pub(super) async fn lock_reuse_target(
  tx: &mut Transaction<'_, Postgres>,
  resource: &WorkspaceContentResourceRef,
) -> AuthResult<()> {
  let found = match resource.kind() {
    WorkspaceContentResourceKind::Tag => {
      let id = parse_target_uuid(resource, "Tag")?;
      sqlx::query_scalar::<_, i32>("SELECT 1 FROM workspace_tags WHERE workspace_id = $1 AND id = $2 FOR UPDATE")
        .bind(resource.workspace_id())
        .bind(id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(PgWorkspaceContentOperationRepository::storage)?
        .is_some()
    }
    WorkspaceContentResourceKind::Database => {
      let id = parse_target_uuid(resource, "Database")?;
      sqlx::query_scalar::<_, i32>(
        "SELECT 1 FROM workspace_databases
         WHERE workspace_id = $1 AND id = $2 AND deleted_at IS NULL
         FOR UPDATE",
      )
      .bind(resource.workspace_id())
      .bind(id)
      .fetch_optional(&mut **tx)
      .await
      .map_err(PgWorkspaceContentOperationRepository::storage)?
      .is_some()
    }
    _ => true,
  };
  if found {
    Ok(())
  } else {
    Err(AuthError::InvalidInput(
      WorkspaceContentErrorCode::TargetDefinitionMissing.as_str().to_string(),
    ))
  }
}

/// Relocate/restore `workspace_overview_documents` rows for moved `doc_kind = 'overview'`
/// documents inside the Move/Extract/Undo publication transaction.
///
/// - ExtractFolder: promotes the extracted folder's overview to target workspace
///   root (`folder_id = NULL`) and remaps descendant folder overviews.
/// - Undo of ExtractFolder: restores the extracted workspace's root overview
///   (`folder_id = NULL`) back to the original source folder (`Some(orig_folder_id)`).
/// - Normal Move / Move Undo: remaps `folder_id` via the folder `mappings`.
#[expect(
  clippy::too_many_arguments,
  reason = "transactional relocation keeps source/target workspace, extract scope, and moved overview identities explicit"
)]
async fn relocate_moved_overview_bindings(
  tx: &mut Transaction<'_, Postgres>,
  operation_id: Uuid,
  source_workspace_id: Uuid,
  target_workspace_id: Uuid,
  is_extract: bool,
  extract_source_folder_id: Option<&str>,
  mappings: &[WorkspaceContentIdMapping],
  moved_overview_docs: &[Uuid],
) -> AuthResult<usize> {
  if moved_overview_docs.is_empty() {
    return Ok(0);
  }

  let folder_map: std::collections::HashMap<&str, &str> = mappings
    .iter()
    .filter(|mapping| {
      mapping.source.kind() == WorkspaceContentResourceKind::Folder
        && mapping.source.workspace_id() == source_workspace_id
        && mapping.target.workspace_id() == target_workspace_id
    })
    .map(|mapping| (mapping.source.resource_id(), mapping.target.resource_id()))
    .collect();

  // When this Move is an Undo of an ExtractFolder, look up the original source
  // folder ID so the extracted workspace's root overview (`folder_id IS NULL`)
  // restores cleanly to that folder scope.
  let undo_extract_target_folder_id: Option<String> = if !is_extract {
    sqlx::query_scalar(
      "SELECT e.source_folder_id
       FROM workspace_content_operation_requests r
       JOIN workspace_content_extract_targets e ON e.operation_id = r.origin_operation_id
       WHERE r.operation_id = $1
         AND e.source_workspace_id = $2
         AND e.target_workspace_id = $3",
    )
    .bind(operation_id)
    .bind(target_workspace_id)
    .bind(source_workspace_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(PgWorkspaceContentOperationRepository::storage)?
  } else {
    None
  };

  let rows = sqlx::query(
    "SELECT doc_id, folder_id
     FROM workspace_overview_documents
     WHERE workspace_id = $1
       AND doc_id = ANY($2)
       AND folder_deleted_at IS NULL
     FOR UPDATE",
  )
  .bind(source_workspace_id)
  .bind(moved_overview_docs)
  .fetch_all(&mut **tx)
  .await
  .map_err(PgWorkspaceContentOperationRepository::storage)?;

  if rows.len() != moved_overview_docs.len() {
    return Err(publication_failure(WorkspaceContentErrorCode::PreflightStale));
  }

  let mut relocated = 0usize;
  for row in rows {
    let doc_id: Uuid = row.get("doc_id");
    let old_folder_id: Option<String> = row.get("folder_id");
    let new_folder_id: Option<String> = if is_extract && old_folder_id.as_deref() == extract_source_folder_id {
      None
    } else if old_folder_id.is_none() {
      let restored = undo_extract_target_folder_id
        .clone()
        .ok_or_else(|| publication_failure(WorkspaceContentErrorCode::PreflightStale))?;
      Some(restored)
    } else if let Some(src_fid) = old_folder_id.as_deref() {
      let target_fid = folder_map
        .get(src_fid)
        .copied()
        .ok_or_else(|| publication_failure(WorkspaceContentErrorCode::PreflightStale))?;
      Some(target_fid.to_string())
    } else {
      return Err(publication_failure(WorkspaceContentErrorCode::PreflightStale));
    };

    let target_occupied: bool = sqlx::query_scalar(
      "SELECT EXISTS(
         SELECT 1
         FROM workspace_overview_documents
         WHERE workspace_id = $1
           AND folder_id IS NOT DISTINCT FROM $2
           AND folder_deleted_at IS NULL
       )",
    )
    .bind(target_workspace_id)
    .bind(&new_folder_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(PgWorkspaceContentOperationRepository::storage)?;
    if target_occupied {
      return Err(publication_failure(WorkspaceContentErrorCode::PreflightStale));
    }

    let updated = sqlx::query(
      "UPDATE workspace_overview_documents
       SET workspace_id = $2, folder_id = $3, updated_at = now()
       WHERE workspace_id = $1
         AND doc_id = $4
         AND folder_deleted_at IS NULL",
    )
    .bind(source_workspace_id)
    .bind(target_workspace_id)
    .bind(&new_folder_id)
    .bind(doc_id)
    .execute(&mut **tx)
    .await
    .map_err(move_conflict)?
    .rows_affected();
    if updated != 1 {
      return Err(publication_failure(WorkspaceContentErrorCode::PreflightStale));
    }
    relocated += 1;
  }

  Ok(relocated)
}
