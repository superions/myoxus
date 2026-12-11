// SPDX-License-Identifier: AGPL-3.0-or-later

//! Consuming persistence contract for the durable XWS aggregate.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use bytes::Bytes;
use chrono::Utc;
use myoxus_application::auth::AuthError;
use myoxus_application::doc::{
  DocService, DocSpaceKind, DocUpdateStore, DocUpdateWrite, DocWriteTarget, ValidatedExternalYjsUpdate,
};
use myoxus_application::git_sync::export::{
  GitSyncManifest, GitSyncManifestDocument, GitSyncManifestFolder, GitSyncManifestOverview,
};
use myoxus_application::organizer::{CreateOrganizerFolder, CreateOrganizerLink, OrganizerLinkType, OrganizerService};
use myoxus_application::permission::{AccessController, PermissionService};
use myoxus_application::ports::{BlobStoragePort, BlobWriteRequest, PortError};
use myoxus_application::workspace::{UpdateWorkspace, WorkspaceName, WorkspaceStore};
use myoxus_application::workspace_content_operation::authorization::{
  WorkspaceContentAuthorizationOptions, WorkspaceContentAuthorizer, WorkspaceContentMemberRevision,
  WorkspaceContentOwnerPrincipal,
};
use myoxus_application::workspace_content_operation::control::WorkspaceContentGraphSourcePort;
use myoxus_application::workspace_content_operation::coordination::{
  WorkspaceContentClusterCoordinator, WorkspaceContentCoordinationError, WorkspaceContentCoordinationResult,
  WorkspaceContentQueuePort,
};
use myoxus_application::workspace_content_operation::dependencies::workspace_content_dependency_manifest;
use myoxus_application::workspace_content_operation::extract::{
  WorkspaceContentExtractContextPort, WorkspaceContentExtractRecoveryPort, WorkspaceContentExtractRecoveryService,
  WorkspaceContentExtractTargetService,
};
use myoxus_application::workspace_content_operation::link::{
  WorkspaceContentLinkExecutor, WorkspaceContentLinkPublicationBatch, WorkspaceContentLinkPublicationPort,
  WorkspaceContentLinkService,
};
use myoxus_application::workspace_content_operation::move_publication::{
  WorkspaceContentMovePublicationBatch, WorkspaceContentMovePublicationPort, WorkspaceContentMovePublicationService,
  WorkspaceContentMoveRevisionManifestPort, WorkspaceContentRecipientSnapshotPort,
};
use myoxus_application::workspace_content_operation::notification::WorkspaceContentNotificationOutboxPort;
use myoxus_application::workspace_content_operation::overview::{
  OVERVIEW_PREVIEW_PREFIX, WorkspaceContentOverviewSnapshot, WorkspaceContentOverviewState,
};
use myoxus_application::workspace_content_operation::preflight::{
  WorkspaceContentGraphBuilder, WorkspaceContentGraphInput, WorkspaceContentGraphReference,
  WorkspaceContentGraphResource, WorkspaceContentPreflightGraph, WorkspaceContentReferencePurpose,
  WorkspaceContentSelection,
};
use myoxus_application::workspace_content_operation::publication::{
  WorkspaceContentCopyPublicationBatch, WorkspaceContentCopyPublicationPort, WorkspaceContentCopyPublicationService,
  WorkspaceContentPublicationObject,
};
use myoxus_application::workspace_content_operation::reconcile::{
  TAG_SCHEMA_VERSION, WorkspaceContentDefinition, WorkspaceContentReconcileAction, WorkspaceContentReconcileEnvelope,
  WorkspaceContentReconcileSourcePort,
};
use myoxus_application::workspace_content_operation::redirect::WorkspaceContentRedirectService;
use myoxus_application::workspace_content_operation::worker::{
  WorkspaceContentSemanticExecutor, WorkspaceContentSemanticRecovery,
};
use myoxus_application::workspace_content_operation::{
  WorkspaceContentCompensationIntent, WorkspaceContentControlRepository, WorkspaceContentExecuteRequest,
  WorkspaceContentExecutionMembership, WorkspaceContentGitSyncCapture, WorkspaceContentGitSyncCapturePort,
  WorkspaceContentLinkIntent, WorkspaceContentLinkIntentRepository, WorkspaceContentOperationRepository,
  WorkspaceContentOperationRequest, WorkspaceContentOperationSelection, WorkspaceContentRecipientIntent,
  WorkspaceContentRedirect, WorkspaceContentRedirectRepository, WorkspaceContentStagingManifestRepository,
};
use myoxus_domain::database::DatabaseDefinitionRepository;
use myoxus_domain::database::DatabaseEditPrecondition;
use myoxus_domain::document_key::DocumentKey;
use myoxus_domain::entities::{OwnerPrincipalType, WorkspaceRole};
use myoxus_domain::git_sync::GitSyncProfile;
use myoxus_domain::workspace_content_operation::{
  RedactedWorkspaceContentError, WorkspaceContentBlocker, WorkspaceContentErrorCode, WorkspaceContentIdMapping,
  WorkspaceContentOperationKind, WorkspaceContentOperationRecord, WorkspaceContentOperationStatus,
  WorkspaceContentResourceKind, WorkspaceContentResourceRef, WorkspaceContentStagingEntry,
};
use myoxus_domain::workspace_overview::{
  OverviewOrderBy, OverviewRegisterPresentation, OverviewSettingsScope, WorkspaceOverviewSettingsPatch,
};
use myoxus_infrastructure::doc::SqlxDocStore;
use myoxus_infrastructure::storage::StorageAdapter;
use myoxus_infrastructure::workspace::SqlxWorkspaceStore;
use myoxus_infrastructure::workspace_content_operation::{
  PgWorkspaceContentAuthorizationSource, PgWorkspaceContentCopyPublicationRepository, PgWorkspaceContentGraphSource,
  PgWorkspaceContentMovePublicationRepository, PgWorkspaceContentOperationRepository,
  PgWorkspaceContentRedirectRepository,
};
use myoxus_infrastructure::workspace_database::PgDatabaseRepository;

struct ExtractBranchFixture(WorkspaceContentGitSyncCapture);

#[async_trait]
impl WorkspaceContentGitSyncCapturePort for ExtractBranchFixture {
  async fn capture(
    &self,
    _actor_id: Uuid,
    _profile: &GitSyncProfile,
    _folder_id: &str,
    _paths: &[String],
  ) -> myoxus_application::auth::AuthResult<Option<WorkspaceContentGitSyncCapture>> {
    Ok(Some(self.0.clone()))
  }
}
use sha2::{Digest, Sha256};
use sqlx::Row;
use tower::ServiceExt;
use uuid::Uuid;

use crate::helpers;

/// Pause one completed object write so another publication can commit before
/// the first transaction fails and compensates its private materialization.
struct InterleavedPublicationStorage {
  inner: Arc<StorageAdapter>,
  paused_key: String,
  written: tokio::sync::Notify,
  resume: tokio::sync::Notify,
  reject_deletes: bool,
}

#[async_trait]
impl BlobStoragePort for InterleavedPublicationStorage {
  async fn write_blob(&self, req: BlobWriteRequest) -> myoxus_application::ports::PortResult<()> {
    let pause = req.key == self.paused_key;
    self.inner.write_blob(req).await?;
    if pause {
      self.written.notify_one();
      self.resume.notified().await;
    }
    Ok(())
  }
  async fn read_blob(
    &self,
    key: &str,
  ) -> myoxus_application::ports::PortResult<myoxus_application::ports::BlobReadResponse> {
    self.inner.read_blob(key).await
  }
  async fn delete_blob(&self, key: &str) -> myoxus_application::ports::PortResult<()> {
    if self.reject_deletes {
      return Err(PortError::Transport("test deletion failure".into()));
    }
    self.inner.delete_blob(key).await
  }
  async fn put_avatar(
    &self,
    key: &str,
    data: Bytes,
    content_type: &str,
  ) -> myoxus_application::ports::PortResult<String> {
    self.inner.put_avatar(key, data, content_type).await
  }
  async fn get_avatar(
    &self,
    key: &str,
  ) -> myoxus_application::ports::PortResult<myoxus_application::ports::BlobReadResponse> {
    self.inner.get_avatar(key).await
  }
  async fn delete_avatar(&self, key: &str) -> myoxus_application::ports::PortResult<()> {
    self.inner.delete_avatar(key).await
  }
  async fn create_multipart_upload(
    &self,
    req: myoxus_application::ports::MultipartCreateRequest,
  ) -> myoxus_application::ports::PortResult<myoxus_application::ports::MultipartCreateResponse> {
    self.inner.create_multipart_upload(req).await
  }
  async fn create_multipart_part_url(
    &self,
    req: myoxus_application::ports::MultipartPartUrlRequest,
  ) -> myoxus_application::ports::PortResult<myoxus_application::ports::MultipartPartUrlResponse> {
    self.inner.create_multipart_part_url(req).await
  }
  async fn complete_multipart_upload(
    &self,
    req: myoxus_application::ports::MultipartCompleteRequest,
  ) -> myoxus_application::ports::PortResult<()> {
    self.inner.complete_multipart_upload(req).await
  }
  async fn abort_multipart_upload(&self, upload_id: Uuid) -> myoxus_application::ports::PortResult<()> {
    self.inner.abort_multipart_upload(upload_id).await
  }
}

fn resource(
  workspace_id: Uuid,
  kind: WorkspaceContentResourceKind,
  id: impl Into<String>,
) -> WorkspaceContentResourceRef {
  WorkspaceContentResourceRef::new(workspace_id, kind, id).expect("valid workspace-qualified test resource")
}

async fn seed_organizer_root(pool: &sqlx::PgPool, workspace_id: Uuid, actor_id: Uuid) {
  sqlx::query(
    "INSERT INTO docs (id, workspace_id, title, is_workspace_root, doc_kind, created_by, updated_by)
     VALUES ($1, $1, 'Workspace root', true, 'system', $2, $2)",
  )
  .bind(workspace_id)
  .bind(actor_id)
  .execute(pool)
  .await
  .expect("seed workspace organizer root");
  sqlx::query(
    "INSERT INTO doc_updates (doc_id, workspace_id, payload, sequence)
     VALUES ($1, $1, $2, 1)",
  )
  .bind(workspace_id)
  .bind(yjs::create_initial_workspace_doc("Workspace root"))
  .execute(pool)
  .await
  .expect("seed workspace organizer root update");
}

fn operation(
  id: Uuid,
  idempotency_id: Uuid,
  actor_id: Uuid,
  source_workspace_id: Uuid,
  target_workspace_id: Uuid,
  manifest_hash: &str,
) -> WorkspaceContentOperationRecord {
  let now = Utc::now();
  WorkspaceContentOperationRecord {
    id,
    idempotency_id,
    actor_id,
    kind: WorkspaceContentOperationKind::Copy,
    source_workspace_id,
    target_workspace_id: Some(target_workspace_id),
    status: WorkspaceContentOperationStatus::Draft,
    preview_revision: None,
    manifest_hash: manifest_hash.to_string(),
    error: None,
    diagnostic_instance_id: None,
    created_at: now,
    updated_at: now,
  }
}

/// Persist the API-owned request state required by publication repositories.
///
/// Publication tests call the repository boundary directly, so they must
/// provide the same request that the control service stores before preview.
/// The membership snapshot is persisted separately after the operation enters
/// `Previewed`, matching the repository state machine.
async fn store_operation_request(
  repository: &PgWorkspaceContentOperationRepository,
  operation: &WorkspaceContentOperationRecord,
  mappings: &[WorkspaceContentIdMapping],
  origin_operation_id: Option<Uuid>,
) {
  let target_workspace_id = operation
    .target_workspace_id
    .expect("Copy and Move fixtures require a target workspace");
  repository
    .store_request(
      operation.id,
      &WorkspaceContentOperationRequest {
        kind: operation.kind,
        source_workspace_id: operation.source_workspace_id,
        target_workspace_id,
        selection: WorkspaceContentOperationSelection::Resources {
          resources: mappings
            .iter()
            .filter(|mapping| {
              origin_operation_id.is_none() || mapping.source.kind() != WorkspaceContentResourceKind::Tag
            })
            .map(|mapping| mapping.source.clone())
            .collect(),
        },
        copy_document_acl: false,
        extract_workspace_name: None,
        git_sync_choice: None,
        link_entry_id: None,
        link_parent_id: None,
        link_index: None,
      },
      origin_operation_id,
    )
    .await
    .expect("store workspace content execution request");
}

fn recipient_intent(
  operation: &WorkspaceContentOperationRecord,
  snapshot: &myoxus_application::workspace_content_operation::move_publication::WorkspaceContentRecipientSnapshot,
  recipient_id: Uuid,
  resource_count: i32,
  visible_resource_kinds: Vec<WorkspaceContentResourceKind>,
) -> WorkspaceContentRecipientIntent {
  WorkspaceContentRecipientIntent {
    operation_id: operation.id,
    recipient_id,
    event_kind: "workspace_content_moved".to_string(),
    source_workspace_id: operation.source_workspace_id,
    source_workspace_name: snapshot.source_workspace_name.clone(),
    actor_id: operation.actor_id,
    resource_count,
    visible_resource_kinds,
    recipient_snapshot_revision: snapshot.revision.clone(),
  }
}

struct NoReuseReconcileSource;

#[async_trait]
impl WorkspaceContentReconcileSourcePort for NoReuseReconcileSource {
  async fn load(
    &self,
    _actor_id: Uuid,
    _resource: &WorkspaceContentResourceRef,
  ) -> Result<Option<WorkspaceContentDefinition>, AuthError> {
    panic!("Document-only Copy publication must not read reconcile resources")
  }

  async fn catalog(
    &self,
    _actor_id: Uuid,
    _workspace_id: Uuid,
    _kind: WorkspaceContentResourceKind,
  ) -> Result<Vec<WorkspaceContentDefinition>, AuthError> {
    panic!("Document-only Copy publication must not read reconcile catalogs")
  }
}

#[derive(Default)]
struct RecordingCopyPublisher {
  batches: Mutex<Vec<WorkspaceContentCopyPublicationBatch>>,
}

#[async_trait]
impl WorkspaceContentCopyPublicationPort for RecordingCopyPublisher {
  async fn publish_copy(
    &self,
    mut batch: WorkspaceContentCopyPublicationBatch,
    _diagnostic_instance_id: &str,
  ) -> myoxus_application::workspace_content_operation::WorkspaceContentExecutionResult<WorkspaceContentOperationRecord>
  {
    batch.operation.status = WorkspaceContentOperationStatus::Succeeded;
    let result = batch.operation.clone();
    self.batches.lock().expect("recording publisher lock").push(batch);
    Ok(result)
  }
}

struct RecordingQueue {
  fail: bool,
  wakes: Mutex<Vec<Uuid>>,
}

#[async_trait]
impl WorkspaceContentQueuePort for RecordingQueue {
  async fn wake(&self, operation_id: Uuid) -> WorkspaceContentCoordinationResult<()> {
    self.wakes.lock().expect("recording queue lock").push(operation_id);
    if self.fail {
      Err(WorkspaceContentCoordinationError::unavailable("queue"))
    } else {
      Ok(())
    }
  }
  async fn wake_git(&self, operation_id: Uuid) -> WorkspaceContentCoordinationResult<()> {
    self.wake(operation_id).await
  }
}

// Pending-window fixtures contain only transient identifiers and sequence facts.
async fn seed_pending_document_change(pool: &sqlx::PgPool, workspace: Uuid, doc: Uuid, actor: Uuid) -> Uuid {
  let batch = Uuid::new_v4();
  sqlx::query("INSERT INTO document_change_batches(id,doc_id,workspace_id,started_at,last_changed_at,due_at,first_sequence,last_sequence) VALUES($1,$2,$3,now(),now(),now()+interval '10 minutes',1,1)")
    .bind(batch).bind(doc).bind(workspace).execute(pool).await.expect("seed pending change window");
  sqlx::query(
    "INSERT INTO document_change_batch_actors(batch_id,user_id,first_sequence,last_sequence) VALUES($1,$2,1,1)",
  )
  .bind(batch)
  .bind(actor)
  .execute(pool)
  .await
  .expect("seed pending actor");
  batch
}

/// Fixture setup uses the same revision-checked row writer as the product.
async fn configure_overview(
  pool: &sqlx::PgPool,
  workspace_id: Uuid,
  mut patch: WorkspaceOverviewSettingsPatch,
) -> myoxus_domain::entities::Workspace {
  let store = SqlxWorkspaceStore::new(pool.clone(), crate::helpers::database_starter_catalog());
  let current = store.get_workspace(workspace_id).await.unwrap().unwrap();
  patch.expected_revision = current.overview_revision;
  store
    .update_workspace(
      workspace_id,
      UpdateWorkspace {
        overview: Some(patch),
        ..Default::default()
      },
    )
    .await
    .expect("configure overview through its current native writer")
}

fn overview_columns(key: &str) -> OverviewRegisterPresentation {
  OverviewRegisterPresentation {
    selection: Default::default(),
    display_properties: vec!["system:title".into(), format!("system:{key}")],
    order_by: OverviewOrderBy {
      property_type: "system".into(),
      key: key.into(),
      desc: false,
    },
  }
}

async fn prepared_move_batch(
  pool: &sqlx::PgPool,
  repository: &PgWorkspaceContentOperationRepository,
  actor_id: Uuid,
  source_workspace_id: Uuid,
  target_workspace_id: Uuid,
  mut mappings: Vec<WorkspaceContentIdMapping>,
  origin_operation_id: Option<Uuid>,
) -> WorkspaceContentMovePublicationBatch {
  let mut record = operation(
    Uuid::new_v4(),
    Uuid::new_v4(),
    actor_id,
    source_workspace_id,
    target_workspace_id,
    &hex::encode(Sha256::digest(Uuid::new_v4().as_bytes())),
  );
  record.kind = WorkspaceContentOperationKind::Move;
  if mappings
    .iter()
    .any(|mapping| mapping.source.kind() == WorkspaceContentResourceKind::Folder)
  {
    // Authorization hash checks have their own native authorizer coverage;
    // this fixture enters at the trusted, already-accepted SQL boundary.
    let store = SqlxWorkspaceStore::new(pool.clone(), crate::helpers::database_starter_catalog());
    let source = store.get_workspace(source_workspace_id).await.unwrap().unwrap();
    let target = store.get_workspace(target_workspace_id).await.unwrap().unwrap();
    record.preview_revision = Some(
      WorkspaceContentOverviewSnapshot {
        source: WorkspaceContentOverviewState {
          workspace_id: source_workspace_id,
          revision: source.overview_revision,
          settings: source.overview_settings,
        },
        target: Some(WorkspaceContentOverviewState {
          workspace_id: target_workspace_id,
          revision: target.overview_revision,
          settings: target.overview_settings,
        }),
        extracted_folder_id: None,
      }
      .accepted_revision(&"a".repeat(64)),
    );
  }
  for mapping in &mut mappings {
    if mapping.source.kind() == WorkspaceContentResourceKind::Blob {
      let key = Uuid::new_v5(
        &record.id,
        format!(
          "{}:{}:blob:{}:1",
          source_workspace_id,
          target_workspace_id,
          mapping.source.resource_id()
        )
        .as_bytes(),
      );
      mapping.target = resource(target_workspace_id, WorkspaceContentResourceKind::Blob, key.to_string());
    }
  }
  repository.create_or_get(record.clone()).await.expect("create Move");
  store_operation_request(repository, &record, &mappings, origin_operation_id).await;
  repository
    .store_manifest(record.id, &record.manifest_hash, &mappings, &[])
    .await
    .expect("store Move manifest");
  for (from, to, diagnostic_instance_id) in [
    (
      WorkspaceContentOperationStatus::Draft,
      WorkspaceContentOperationStatus::Previewed,
      None,
    ),
    (
      WorkspaceContentOperationStatus::Previewed,
      WorkspaceContentOperationStatus::Queued,
      None,
    ),
    (
      WorkspaceContentOperationStatus::Queued,
      WorkspaceContentOperationStatus::Running,
      Some("move-snapshot-test"),
    ),
  ] {
    record = repository
      .transition(record.id, from, to, None, diagnostic_instance_id)
      .await
      .expect("advance Move snapshot operation");
    if to == WorkspaceContentOperationStatus::Previewed {
      repository
        .store_execution_memberships(record.id, &[])
        .await
        .expect("store empty Move membership plan");
    }
  }
  let recipients = repository
    .recipient_snapshot(source_workspace_id, actor_id)
    .await
    .expect("capture Move recipient snapshot");
  let resource_kinds = mappings
    .iter()
    .map(|mapping| mapping.source.kind())
    .collect::<BTreeSet<_>>()
    .into_iter()
    .collect::<Vec<_>>();
  let recipient_intents = recipients
    .recipient_ids
    .iter()
    .copied()
    .map(|recipient_id| {
      recipient_intent(
        &record,
        &recipients,
        recipient_id,
        mappings.len() as i32,
        resource_kinds.clone(),
      )
    })
    .collect();
  let revision_manifest = repository
    .prepare_move_revision_manifest(&record, &mappings)
    .await
    .expect("prepare complete Move revision manifest");
  WorkspaceContentMovePublicationBatch {
    operation: record,
    mappings,
    revision_manifest,
    organizer: None,
    recipient_intents,
    extract_source_folder_id: None,
    staging_entries: Vec::new(),
  }
}

fn membership_graph(source_workspace_id: Uuid, target_workspace_id: Uuid) -> WorkspaceContentPreflightGraph {
  let resource = resource(
    source_workspace_id,
    WorkspaceContentResourceKind::Document,
    "membership-impact-doc",
  );
  WorkspaceContentGraphBuilder
    .build(WorkspaceContentGraphInput {
      operation_id: Uuid::nil(),
      kind: WorkspaceContentOperationKind::Move,
      source_workspace_id,
      target_workspace_id,
      selection: WorkspaceContentSelection::Resources(vec![resource.clone()]),
      resources: vec![WorkspaceContentGraphResource {
        database_system_role: None,
        resource,
        permission_resource_id: Some(Uuid::new_v4()),
        revision: "membership-impact-content".to_string(),
        display_name: None,
        schema_revision: None,
        persistence_relations: vec!["docs".to_string()],
        publicly_shared: false,
        tag_archived: false,
      }],
      references: Vec::new(),
      target_definitions: Vec::new(),
      target_resource_ids: Vec::new(),
      mapping_overrides: Vec::new(),
    })
    .expect("valid membership impact graph")
}

fn is_invalid_input(result: Result<impl Sized, AuthError>) -> bool {
  matches!(result, Err(AuthError::InvalidInput(_)))
}

async fn assert_dependency_manifest_matches_schema(pool: &sqlx::PgPool) {
  let schema_relations = sqlx::query_scalar::<_, String>(
    r#"
    WITH RECURSIVE seeds(table_oid, table_name) AS (
      SELECT c.oid, c.relname::text
      FROM pg_class c
      JOIN pg_namespace n ON n.oid = c.relnamespace
      WHERE n.nspname = 'public'
        AND c.relname IN (
          'workspaces',
          'docs',
          'workspace_databases',
          'blobs',
          'notifications',
          'admin_audit_log'
        )
      UNION
      SELECT c.oid, c.relname::text
      FROM pg_class c
      JOIN pg_namespace n ON n.oid = c.relnamespace
      JOIN information_schema.columns col
        ON col.table_schema = n.nspname
       AND col.table_name = c.relname
      WHERE n.nspname = 'public'
        AND (
          col.column_name IN (
            'workspace_id',
            'doc_id',
            'database_id',
            'blob_id',
            'blob_key'
          )
          OR col.column_name LIKE '%\_workspace\_id' ESCAPE '\'
          OR col.column_name LIKE '%\_doc\_id' ESCAPE '\'
          OR col.column_name LIKE '%\_database\_id' ESCAPE '\'
          OR col.column_name LIKE '%\_blob\_id' ESCAPE '\'
          OR col.column_name LIKE '%\_blob\_key' ESCAPE '\'
        )
    ),
    owned(table_oid, table_name) AS (
      SELECT table_oid, table_name FROM seeds
      UNION
      SELECT child.oid, child.relname::text
      FROM owned parent
      JOIN pg_constraint fk
        ON fk.contype = 'f'
       AND fk.confrelid = parent.table_oid
      JOIN pg_class child ON child.oid = fk.conrelid
      JOIN pg_namespace n ON n.oid = child.relnamespace
      WHERE n.nspname = 'public'
    )
    SELECT table_name
    FROM owned
    ORDER BY table_name
    "#,
  )
  .fetch_all(pool)
  .await
  .expect("derive live workspace content ownership graph");
  let schema_relations = schema_relations.into_iter().collect::<BTreeSet<_>>();
  let manifest_relations = workspace_content_dependency_manifest()
    .expect("dependency manifest is disjoint")
    .keys()
    .map(|relation| (*relation).to_string())
    .collect::<BTreeSet<_>>();
  assert_eq!(
    manifest_relations, schema_relations,
    "every live workspace/document/Database/blob relation must have exactly one explicit dependency class"
  );
}

#[path = "workspace_content_operation_persistence_test/copy.rs"]
mod copy;
#[path = "workspace_content_operation_persistence_test/extract.rs"]
mod extract;
#[path = "workspace_content_operation_persistence_test/move_op.rs"]
mod move_op;
#[path = "workspace_content_operation_persistence_test/preflight.rs"]
mod preflight;
#[path = "workspace_content_operation_persistence_test/redirects_and_links.rs"]
mod redirects_and_links;
#[path = "workspace_content_operation_persistence_test/workspace_deletion.rs"]
mod workspace_deletion;

// Retain both quick-smoke entrypoints at top level so api-standard-filters.json
// keeps its 2-segment `module::test_name` filter contract.
#[test]
fn folder_preflight_reconciles_organizer_targets_for_move_and_extract() {
  preflight::run_folder_preflight_reconciles_organizer_targets_for_move_and_extract();
}

// Global outbox claims must not consume another fixture's pending intents or
// leases. SQLx owns the database; reconnect inside the existing large-stack runtime.
#[sqlx::test(migrations = false)]
async fn durable_workspace_content_state_is_atomic_bounded_and_idempotent(pool: sqlx::PgPool) {
  preflight::run_durable_workspace_content_state_is_atomic_bounded_and_idempotent(pool).await;
}
