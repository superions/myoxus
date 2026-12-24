use myoxus_domain::database::DatabaseReminderRepository;
use myoxus_domain::database::{
  DatabaseDefinitionRepository, DatabaseEditingRepository, DatabaseImportExportRepository,
  DatabaseProjectionRepository, DatabaseViewRepository,
};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::panic::{AssertUnwindSafe, resume_unwind};
use std::path::Path;
use std::sync::{
  Arc,
  atomic::{AtomicBool, AtomicUsize, Ordering},
};

use axum::{body::Body, http::Request};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use chrono::Utc;
use futures_util::{FutureExt, future::join_all};
use http_body_util::BodyExt;
use myoxus_api::database_worker::DatabaseQueueHandler;
use myoxus_application::auth::{AuthStore, InMemoryAuthStore};
use myoxus_application::database::{
  DatabaseJobEnqueuer, DatabaseLimits, DatabaseRowReminderDispatchEnvelope, DatabaseServices,
};
use myoxus_application::doc::{DocService, DocSpaceKind};
use myoxus_application::notification::{NotificationListRequest, NotificationService};
use myoxus_application::permission::PermissionService;
use myoxus_application::template_registry::TemplateRegistryStore as _;
use myoxus_domain::database::{
  DATABASE_SNAPSHOT_SCHEMA_VERSION, Database, DatabaseCellValueData, DatabaseCsvImportOptions, DatabaseDateTimeValue,
  DatabaseField, DatabaseFieldConfig, DatabaseFieldRole, DatabaseFieldType, DatabaseImportJobStatus, DatabaseRowKind,
  DatabaseRowRecord, DatabaseRowReminder, DatabaseRowReminderStatus, DatabaseRowTemplate, DatabaseRowsQuery,
  DatabaseTableViewConfig, DatabaseView, DatabaseViewConfig, DatabaseViewKind, DatabaseViewRole,
};
use myoxus_domain::document_graph::{DocumentGraphLinkKind, DocumentGraphOccurrence, DocumentGraphTargetState};
use myoxus_domain::entities::SearchDocument;
use myoxus_domain::repositories::{DocumentGraphRepository, SearchRepository};
use myoxus_domain::template_registry::{
  InstanceState, ProvisioningMode, RevisionState, SelectionMode, TemplateCatalogEntry, TemplateRevision,
  TemplateSource, TemplateStatus, WorkspaceTemplateInstance, WorkspaceTemplatePolicy,
};
use myoxus_infrastructure::doc::SqlxDocStore;
use myoxus_infrastructure::document_graph::PgDocumentGraphRepository;
use myoxus_infrastructure::search::SqlxSearchRepository;
use myoxus_infrastructure::template_registry::SqlxTemplateRegistryStore;
use myoxus_infrastructure::workspace_database::PgDatabaseRepository;
use myoxus_worker::{Job, JobError, JobHandler, JobOptions, RedisQueue};
use myoxus_workspace_import::{DecodedDocumentContent, WorkspaceDecoder, WorkspaceImportLimits};
use redis::AsyncCommands;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;
use tracing::{Subscriber, span::Attributes};
use tracing_subscriber::{layer::Context, prelude::*};
use uuid::Uuid;

use crate::helpers;

#[path = "managed_tasks_contract.rs"]
mod managed_tasks_contract;

#[derive(Clone)]
struct DatabaseRedisQueue {
  queue: RedisQueue,
}

#[derive(Clone, Default)]
struct DatabaseAggregateLoadCounter {
  enabled: Arc<AtomicBool>,
  calls: Arc<AtomicUsize>,
}

impl<S> tracing_subscriber::Layer<S> for DatabaseAggregateLoadCounter
where
  S: Subscriber,
{
  fn on_new_span(&self, attrs: &Attributes<'_>, _id: &tracing::span::Id, _context: Context<'_, S>) {
    if self.enabled.load(Ordering::Relaxed) && attrs.metadata().name() == "get_record_with_lifecycle" {
      self.calls.fetch_add(1, Ordering::Relaxed);
    }
  }
}

fn legacy_database_fixture_update(name: &str) -> Vec<u8> {
  let decoded = WorkspaceDecoder::new(WorkspaceImportLimits::default())
    .decode_path(
      Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../workspace_import/tests/fixtures")
        .join(name),
    )
    .expect("decode canonical legacy workspace fixture");
  decoded
    .documents
    .into_iter()
    .find_map(|document| {
      let update = match document.content {
        DecodedDocumentContent::YjsV1(update) => update,
        DecodedDocumentContent::SnapshotBlocks(blocks) => {
          yjs::snapshot_blocks_to_yjs(&blocks).expect("encode fixture snapshot blocks")
        }
        DecodedDocumentContent::MarkdownUtf8(_)
        | DecodedDocumentContent::HtmlUtf8(_)
        | DecodedDocumentContent::CsvUtf8(_)
        | DecodedDocumentContent::ConfluenceXhtmlUtf8(_) => return None,
      };
      let blocks =
        yjs::extract_legacy_database_blocks(&update).expect("inspect canonical fixture for legacy Database blocks");
      (!blocks.is_empty()).then_some(update)
    })
    .expect("fixture document with a legacy Database")
}

async fn persist_legacy_database_document(
  pool: &PgPool,
  workspace_id: Uuid,
  actor_id: Uuid,
  title: &str,
  update: Vec<u8>,
) -> Uuid {
  let document_id = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO docs (id, external_id, workspace_id, title, is_workspace_root, created_by, updated_by) \
     VALUES ($1, $1::text, $2, $3, false, $4, $4)",
  )
  .bind(document_id)
  .bind(workspace_id)
  .bind(title)
  .bind(actor_id)
  .execute(pool)
  .await
  .expect("persist legacy migration document metadata");
  DocService::new(Arc::new(SqlxDocStore::new(pool.clone())))
    .push_update_raw(workspace_id, document_id, update, DocSpaceKind::Workspace)
    .await
    .expect("persist legacy migration document state");
  document_id
}

struct NoReminderWorkflow;
#[async_trait::async_trait]
impl myoxus_application::workspace_automation::runtime::WorkspaceAutomationNativeExecutor for NoReminderWorkflow {
  async fn synchronize_status(
    &self,
    _status: myoxus_application::workspace_automation::runtime::AutomationRuntimeStatus,
  ) -> myoxus_application::workspace_automation::runtime::RuntimeResult<()> {
    panic!("reminders cannot run workflows")
  }
  async fn execute(
    &self,
    _invocation: myoxus_application::workspace_automation::runtime::AutomationEffectInvocation,
  ) -> myoxus_application::workspace_automation::WorkspaceAutomationResult<
    myoxus_application::workspace_automation::runtime::AutomationEffectResult,
  > {
    panic!("reminders cannot run workflows")
  }
}

fn reminder_scheduler(
  pool: &PgPool,
  repo: Arc<PgDatabaseRepository>,
) -> myoxus_infrastructure::scheduling::PgSchedulingRepository {
  let runtime = Arc::new(
    myoxus_infrastructure::workflow_runtime::GlirulusWorkspaceAutomationRuntime::new(
      pool.clone(),
      Arc::new(NoReminderWorkflow),
    ),
  );
  myoxus_infrastructure::scheduling::PgSchedulingRepository::new(pool.clone(), runtime)
    .with_database_reminders(repo, myoxus_application::database::DatabaseMutationEffects::disabled())
}

async fn handoff_reminders(pool: &PgPool, queue: &RedisQueue, workspace: Uuid) -> Result<usize, JobError> {
  use myoxus_domain::repositories::OutboxRepository;
  let outbox = myoxus_infrastructure::outbox::SqlxOutboxRepository::new(pool.clone());
  let intents:Vec<(Uuid,Value)>=sqlx::query_as("SELECT id,payload FROM outbox_events WHERE event_type='database_reminder_due' AND processed_at IS NULL AND payload->'dispatch'->>'workspaceId'=$1 ORDER BY created_at,id")
    .bind(workspace.to_string()).fetch_all(pool).await.expect("native committed reminder handoffs");
  let count = intents.len();
  for (id, payload) in intents {
    // Exercise the production stable-ID handoff twice before acknowledging:
    // an enqueue ACK can be lost independently of the SQL outbox receipt.
    for _ in 0..2 {
      myoxus_api::database_reminder_notification::enqueue_database_row_reminder_intent(
        pool,
        queue,
        id,
        payload.clone(),
      )
      .await?;
    }
    outbox
      .mark_event_processed(id, Utc::now())
      .await
      .expect("native reminder outbox ACK");
  }
  Ok(count)
}

async fn admit_and_handoff_reminders(
  scheduler: &myoxus_infrastructure::scheduling::PgSchedulingRepository,
  pool: &PgPool,
  queue: &RedisQueue,
  workspace: Uuid,
) -> usize {
  scheduler
    .dispatch_due(Utc::now(), 50)
    .await
    .expect("shared native reminder admission");
  handoff_reminders(pool, queue, workspace)
    .await
    .expect("native reminder handoff")
}

#[async_trait::async_trait]
impl DatabaseJobEnqueuer for DatabaseRedisQueue {
  async fn enqueue(&self, queue: &str, job_name: &str, data: Value, delay_ms: i64) -> Result<String, String> {
    self
      .queue
      .enqueue(
        queue,
        job_name,
        data,
        JobOptions {
          delay_ms: (delay_ms > 0).then_some(delay_ms),
          max_attempts: 3,
          ..Default::default()
        },
      )
      .await
      .map_err(|error| error.to_string())
  }
}

/// Admit intentional content-only SQL fixtures against the same immutable sources
/// as native writers. This does not grant managed definition/lifecycle bypasses.
async fn execute_catalog_pinned_content_fixture<'q>(
  pool: &PgPool,
  query: sqlx::query::Query<'q, sqlx::Postgres, sqlx::postgres::PgArguments>,
) -> Result<sqlx::postgres::PgQueryResult, sqlx::Error> {
  let mut tx = pool.begin().await?;
  pin_catalog_content_fixture(&mut tx).await?;
  let result = query.execute(&mut *tx).await?;
  tx.commit().await?;
  Ok(result)
}

async fn pin_catalog_content_fixture(tx: &mut sqlx::Transaction<'_, sqlx::Postgres>) -> Result<(), sqlx::Error> {
  sqlx::query("SELECT set_config('myoxus.admitted_database_sources',$1,true)")
    .bind(
      serde_json::to_string(&crate::helpers::database_starter_catalog().admitted_sources())
        .expect("validated fixture catalog"),
    )
    .execute(&mut **tx)
    .await?;
  Ok(())
}

fn gql_data<'a>(response: &'a Value, path: &[&str]) -> &'a Value {
  if let Some(errors) = response.get("errors") {
    panic!("unexpected GraphQL errors: {errors:#}");
  }
  let mut cursor = response.get("data").expect("GraphQL response must include data");
  for segment in path {
    cursor = cursor
      .get(*segment)
      .unwrap_or_else(|| panic!("missing GraphQL data segment {segment} in {response:#}"));
  }
  cursor
}

fn gql_errors(response: &Value) -> Vec<Value> {
  response
    .get("errors")
    .and_then(|errors| errors.as_array())
    .cloned()
    .unwrap_or_default()
}

fn assert_database_conflict(response: &Value, expected_code: &str) -> Value {
  let errors = gql_errors(response);
  assert_eq!(
    errors.len(),
    1,
    "expected exactly one {expected_code} error: {response:#}"
  );
  let extensions = &errors[0]["extensions"];
  assert_eq!(
    extensions["code"], expected_code,
    "unexpected conflict family: {response:#}"
  );
  serde_json::from_str(
    extensions["latestState"]
      .as_str()
      .expect("database conflict must expose JSON latestState"),
  )
  .expect("database latestState must be valid JSON")
}

// Always clean these persisted Database fixtures, then propagate the original
// assertion panic. Cleanup completion is asserted instead of trusting a helper
// that also serves older best-effort fixtures.
async fn finish_database_fixture(
  pool: &sqlx::PgPool,
  user_ids: &[Uuid],
  body: Result<(), Box<dyn std::any::Any + Send>>,
) {
  helpers::cleanup_users(pool, user_ids).await;
  let remaining: i64 = sqlx::query_scalar("SELECT count(*) FROM users WHERE id = ANY($1)")
    .bind(user_ids)
    .fetch_one(pool)
    .await
    .expect("Database fixture cleanup readback");
  assert_eq!(
    remaining, 0,
    "Database fixture users must be removed even after an assertion panic"
  );
  let workspaces: i64 = sqlx::query_scalar("SELECT count(*) FROM workspaces WHERE owner_user_id = ANY($1)")
    .bind(user_ids)
    .fetch_one(pool)
    .await
    .expect("Database fixture workspace cleanup readback");
  assert_eq!(
    workspaces, 0,
    "Database fixture workspaces must be removed even after an assertion panic"
  );
  if let Err(panic) = body {
    resume_unwind(panic);
  }
}

async fn gql_csv_upload(
  app: &axum::Router,
  session_id: Uuid,
  operations: Value,
  file_name: &str,
  content: &[u8],
) -> Value {
  let boundary = "X-BOUNDARY-WORKSPACE-DATABASE-CSV";
  let map = json!({ "0": ["variables.file"] }).to_string();
  let mut body = Vec::new();
  body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
  body.extend_from_slice(b"Content-Disposition: form-data; name=\"operations\"\r\n\r\n");
  body.extend_from_slice(operations.to_string().as_bytes());
  body.extend_from_slice(b"\r\n");
  body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
  body.extend_from_slice(b"Content-Disposition: form-data; name=\"map\"\r\n\r\n");
  body.extend_from_slice(map.as_bytes());
  body.extend_from_slice(b"\r\n");
  body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
  body
    .extend_from_slice(format!("Content-Disposition: form-data; name=\"0\"; filename=\"{file_name}\"\r\n").as_bytes());
  body.extend_from_slice(b"Content-Type: text/csv\r\n\r\n");
  body.extend_from_slice(content);
  body.extend_from_slice(b"\r\n");
  body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());

  let response = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/graphql")
        .header("content-type", format!("multipart/form-data; boundary={boundary}"))
        .header("cookie", format!("affine_session={session_id}"))
        .body(Body::from(body))
        .expect("multipart workspace database CSV request"),
    )
    .await
    .expect("multipart workspace database CSV response");
  let bytes = response
    .into_body()
    .collect()
    .await
    .expect("multipart workspace database CSV body")
    .to_bytes();
  serde_json::from_slice(&bytes).expect("multipart workspace database CSV JSON")
}

async fn gql_json_upload(
  app: &axum::Router,
  session_id: Uuid,
  operations: Value,
  file_name: &str,
  content: &[u8],
) -> Value {
  let boundary = "X-BOUNDARY-DATABASE-JSON-SNAPSHOT";
  let map = json!({ "0": ["variables.file"] }).to_string();
  let mut body = Vec::new();
  body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
  body.extend_from_slice(b"Content-Disposition: form-data; name=\"operations\"\r\n\r\n");
  body.extend_from_slice(operations.to_string().as_bytes());
  body.extend_from_slice(b"\r\n");
  body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
  body.extend_from_slice(b"Content-Disposition: form-data; name=\"map\"\r\n\r\n");
  body.extend_from_slice(map.as_bytes());
  body.extend_from_slice(b"\r\n");
  body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
  body
    .extend_from_slice(format!("Content-Disposition: form-data; name=\"0\"; filename=\"{file_name}\"\r\n").as_bytes());
  body.extend_from_slice(b"Content-Type: application/json\r\n\r\n");
  body.extend_from_slice(content);
  body.extend_from_slice(b"\r\n");
  body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());

  let response = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/graphql")
        .header("content-type", format!("multipart/form-data; boundary={boundary}"))
        .header("cookie", format!("affine_session={session_id}"))
        .body(Body::from(body))
        .expect("multipart database JSON request"),
    )
    .await
    .expect("multipart database JSON response");
  let bytes = response
    .into_body()
    .collect()
    .await
    .expect("multipart database JSON body")
    .to_bytes();
  serde_json::from_slice(&bytes).expect("multipart database JSON response body")
}

async fn upsert_search_doc(pool: &sqlx::PgPool, workspace_id: Uuid, doc_id: Uuid, title: &str, plain_text: &str) {
  let repo = SqlxSearchRepository::new(pool.clone());
  SearchRepository::upsert_search_doc(
    &repo,
    &SearchDocument {
      doc_id,
      plain_text: plain_text.to_string(),
      workspace_tags: Vec::new(),
      search_vector: None,
      title: title.to_string(),
      updated_at: Utc::now(),
      workspace_id,
    },
  )
  .await
  .expect("P8 search document upsert");
}

async fn seed_graph_occurrence(pool: &sqlx::PgPool, workspace_id: Uuid, source_doc_id: Uuid, target_doc_id: Uuid) {
  let repo = PgDocumentGraphRepository::new(pool.clone());
  DocumentGraphRepository::replace_doc_occurrences(
    &repo,
    workspace_id,
    source_doc_id,
    Some(Utc::now()),
    vec![DocumentGraphOccurrence {
      target_workspace_id: Some(workspace_id),
      source_position: serde_json::Value::Null,
      created_at: Utc::now(),
      extracted_at: Utc::now(),
      id: Uuid::new_v4(),
      link_kind: DocumentGraphLinkKind::InlineReference,
      markdown_preview: "Linked from imported CSV database row".to_string(),
      params_json: json!({ "source": "p8-hardening" }),
      params_key: "p8-hardening".to_string(),
      raw_target_doc_id: target_doc_id.to_string(),
      source_block_id: "p8-hardening-block".to_string(),
      source_doc_id,
      source_parent_block_id: None,
      source_parent_flavour: None,
      source_updated_at: Some(Utc::now()),
      target_doc_id: Some(target_doc_id),
      target_state: DocumentGraphTargetState::Available,
      workspace_id,
    }],
  )
  .await
  .expect("P8 document graph occurrence seed");
}

async fn seed_usable_template(
  pool: &sqlx::PgPool,
  workspace_id: Uuid,
  template_doc_id: Uuid,
  slug: &str,
  title: &str,
) -> Uuid {
  let store = SqlxTemplateRegistryStore::new(pool.clone());
  let template_id = Uuid::new_v4();
  let revision_id = Uuid::new_v4();
  let now = Utc::now();
  store
    .create_catalog_entry(&TemplateCatalogEntry {
      archived_at: None,
      builder_version: None,
      category: Some("project".to_string()),
      created_at: now,
      description: Some("P8 hardening template".to_string()),
      id: template_id,
      min_client_version: 0,
      slug: slug.to_string(),
      source: TemplateSource::Bundle,
      status: TemplateStatus::Active,
      tags: Vec::new(),
      title: title.to_string(),
      updated_at: now,
    })
    .await
    .expect("P8 template catalog seed");
  store
    .create_revision(&TemplateRevision {
      bundle_blob_id: None,
      checksum: None,
      created_at: now,
      created_by: None,
      detected_format: "snapshot".to_string(),
      error_catalog_version: "p8-test".to_string(),
      id: revision_id,
      ignored_entries_count: 0,
      manifest: None,
      normalization_warnings: Vec::new(),
      normalizer_version: "p8-test".to_string(),
      preview_blob_id: None,
      published_at: Some(now),
      release_notes: None,
      source_format: "snapshot".to_string(),
      state: RevisionState::Published,
      template_id,
      version: "1.0.0".to_string(),
    })
    .await
    .expect("P8 template revision seed");
  store
    .create_policy(&WorkspaceTemplatePolicy {
      created_at: now,
      id: Uuid::new_v4(),
      is_enabled: true,
      provisioning_mode: ProvisioningMode::SeedOnce,
      selected_revision_id: None,
      selection_mode: SelectionMode::Published,
      template_id,
      updated_at: now,
      workspace_id,
    })
    .await
    .expect("P8 template policy seed");
  store
    .create_instance(&WorkspaceTemplateInstance {
      id: Uuid::new_v4(),
      workspace_id,
      template_id,
      revision_id,
      workspace_doc_id: Some(template_doc_id),
      workspace_doc_key: Some(template_doc_id.to_string()),
      state: InstanceState::Ok,
      last_applied_hash: None,
      current_hash: None,
      last_synced_at: Some(now),
      detached_at: None,
      retired_at: None,
      last_error_code: None,
      last_error_message: None,
      expected_hash: None,
      locale_hash: None,
    })
    .await
    .expect("P8 template instance seed");
  template_id
}

#[path = "graphql_database_test/bulk_operations_pdb26.rs"]
mod bulk_operations_pdb26;
#[path = "graphql_database_test/crud_and_lifecycle.rs"]
mod crud_and_lifecycle;
#[path = "graphql_database_test/csv_import_export_pdb27.rs"]
mod csv_import_export_pdb27;
#[path = "graphql_database_test/field_types.rs"]
mod field_types;
#[path = "graphql_database_test/json_snapshot_pdb28.rs"]
mod json_snapshot_pdb28;
#[path = "graphql_database_test/notion_and_preconditions_pdb29.rs"]
mod notion_and_preconditions_pdb29;
#[path = "graphql_database_test/projects.rs"]
mod projects;
#[path = "graphql_database_test/reminders_and_schedules.rs"]
mod reminders_and_schedules;
#[path = "graphql_database_test/search_and_filters_pdb25.rs"]
mod search_and_filters_pdb25;
#[path = "graphql_database_test/views_and_personal_state.rs"]
mod views_and_personal_state;
