//! Integration invariants for canonical document search content.

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{Duration, Utc};
use uuid::Uuid;

use myoxus_application::auth::AuthResult;
use myoxus_application::doc::DocService;
use myoxus_application::search::{SearchIndexJobPayload, SearchIndexerService};
use myoxus_application::worker::WorkQueuePort;
use myoxus_infrastructure::doc::SqlxDocStore;
use myoxus_infrastructure::search::SqlxSearchRepository;

use crate::helpers;

struct NullQueue;

#[async_trait]
impl WorkQueuePort for NullQueue {
  async fn add_job(
    &self,
    _queue: &str,
    _job_name: &str,
    _data: serde_json::Value,
    _max_attempts: Option<u32>,
    _delay_ms: Option<i64>,
  ) -> AuthResult<String> {
    Ok(Uuid::new_v4().to_string())
  }
}

async fn seed_document(pool: &sqlx::PgPool, prefix: &str) -> (Uuid, Uuid, Uuid) {
  let user_id = Uuid::new_v4();
  let workspace_id = Uuid::new_v4();
  let doc_id = Uuid::new_v4();
  sqlx::query("INSERT INTO users (id, email, name, status) VALUES ($1, $2, $3, 'active')")
    .bind(user_id)
    .bind(format!("{prefix}-{user_id}@example.test"))
    .bind(format!("{prefix} user"))
    .execute(pool)
    .await
    .expect("seed search-content user");
  sqlx::query("INSERT INTO workspaces (id, owner_user_id, name) VALUES ($1, $2, $3)")
    .bind(workspace_id)
    .bind(user_id)
    .bind(format!("{prefix} workspace"))
    .execute(pool)
    .await
    .expect("seed search-content workspace");
  sqlx::query(
    "INSERT INTO docs
       (id, workspace_id, external_id, title, is_workspace_root, created_by, updated_by)
     VALUES ($1, $2, $3, $4, false, $5, $5)",
  )
  .bind(doc_id)
  .bind(workspace_id)
  .bind(format!("external-{doc_id}"))
  .bind(format!("{prefix} title"))
  .bind(user_id)
  .execute(pool)
  .await
  .expect("seed search-content document");
  (user_id, workspace_id, doc_id)
}

async fn cleanup_document(pool: &sqlx::PgPool, user_id: Uuid, workspace_id: Uuid) {
  sqlx::query("DELETE FROM outbox_events WHERE event_type='doc_updated' AND payload->>'workspaceId'=$1")
    .bind(workspace_id.to_string())
    .execute(pool)
    .await
    .expect("clean owned search invalidations");
  sqlx::query("DELETE FROM search_reindex_runs WHERE workspace_id = $1")
    .bind(workspace_id)
    .execute(pool)
    .await
    .expect("clean search reindex runs");
  sqlx::query("DELETE FROM search_content WHERE workspace_id = $1")
    .bind(workspace_id)
    .execute(pool)
    .await
    .expect("clean search content");
  sqlx::query("DELETE FROM doc_updates WHERE workspace_id = $1")
    .bind(workspace_id)
    .execute(pool)
    .await
    .expect("clean document updates");
  sqlx::query("DELETE FROM docs WHERE workspace_id = $1")
    .bind(workspace_id)
    .execute(pool)
    .await
    .expect("clean documents");
  sqlx::query("DELETE FROM workspaces WHERE id = $1")
    .bind(workspace_id)
    .execute(pool)
    .await
    .expect("clean workspace");
  sqlx::query("DELETE FROM users WHERE id = $1")
    .bind(user_id)
    .execute(pool)
    .await
    .expect("clean user");
}

fn indexer(pool: &sqlx::PgPool) -> SearchIndexerService {
  SearchIndexerService::new(
    Arc::new(NullQueue),
    Arc::new(SqlxSearchRepository::new(pool.clone())),
    Arc::new(DocService::new(Arc::new(SqlxDocStore::new(pool.clone())))),
  )
}

/// Inventory cursors must not enqueue field reindexing. Real defaults still
/// refresh an as-yet unindexed document, but only in the affected workspace.
#[tokio::test]
async fn inv_search_field_refresh_respects_workspace_revision_kind_and_owner() {
  let pool = helpers::setup_pool().await;
  let mut tx = pool.begin().await.unwrap();
  let workspaces = [Uuid::new_v4(), Uuid::new_v4()];
  let docs = [Uuid::new_v4(), Uuid::new_v4()];
  for (&workspace, &doc) in workspaces.iter().zip(&docs) {
    sqlx::query("INSERT INTO workspaces(id,name) VALUES($1,'Field scope')")
      .bind(workspace)
      .execute(&mut *tx)
      .await
      .unwrap();
    sqlx::query("INSERT INTO docs(id,workspace_id,external_id,title) VALUES($1,$2,$1::uuid::text,'Pending index')")
      .bind(doc)
      .bind(workspace)
      .execute(&mut *tx)
      .await
      .unwrap();
  }
  let ids = docs.map(|doc| doc.to_string());
  let targets = "SELECT aggregate_id FROM outbox_events WHERE event_type='doc_updated'
    AND payload->>'fieldContextChanged'='true' AND aggregate_id=ANY($1) ORDER BY aggregate_id";
  for function in [
    "bump_workspace_document_metadata_index_revision",
    "bump_workspace_database_page_inventory_revision",
  ] {
    sqlx::query(sqlx::AssertSqlSafe(format!("SELECT {function}($1)")))
      .bind(workspaces[0])
      .execute(&mut *tx)
      .await
      .unwrap();
  }
  let inventory: Vec<String> = sqlx::query_scalar(targets)
    .bind(&ids[..])
    .fetch_all(&mut *tx)
    .await
    .unwrap();
  assert!(
    inventory.is_empty(),
    "inventory changes queued field refreshes: {inventory:?}"
  );
  sqlx::query("SELECT bump_workspace_document_metadata_epoch($1,'defaults')")
    .bind(workspaces[0])
    .execute(&mut *tx)
    .await
    .unwrap();
  let defaults: Vec<String> = sqlx::query_scalar(targets)
    .bind(&ids[..])
    .fetch_all(&mut *tx)
    .await
    .unwrap();
  assert_eq!(defaults, [ids[0].clone()]);
  tx.rollback().await.unwrap();
}

/// Snapshot and delta jobs must update the single canonical row and rebuild
/// its persisted `simple` search vector.
#[tokio::test]
async fn inv_search_content_snapshot_delta_and_delete_lifecycle() {
  let pool = helpers::setup_pool().await;
  let (user_id, workspace_id, doc_id) = seed_document(&pool, "search-lifecycle").await;
  let indexer = indexer(&pool);

  indexer
    .process_payload(SearchIndexJobPayload::Snapshot {
      workspace_id,
      doc_id,
      title: "Quartz launch".to_string(),
      plain_text: "initial meadow".to_string(),
    })
    .await
    .expect("snapshot indexing must succeed");
  let snapshot: (String, String, bool) = sqlx::query_as(
    "SELECT title, plain_text,
            search_vector @@ plainto_tsquery('simple', 'quartz meadow')
       FROM search_content
      WHERE workspace_id = $1 AND doc_id = $2",
  )
  .bind(workspace_id)
  .bind(doc_id)
  .fetch_one(&pool)
  .await
  .expect("read snapshot search content");
  assert_eq!(
    snapshot,
    ("Quartz launch".to_string(), "initial meadow".to_string(), true)
  );

  indexer
    .process_payload(SearchIndexJobPayload::Delta {
      workspace_id,
      doc_id,
      title: Some("Amber launch".to_string()),
      append_plain_text: Some(" lantern".to_string()),
      replace_plain_text: None,
    })
    .await
    .expect("append delta indexing must succeed");
  let appended: (String, String, bool) = sqlx::query_as(
    "SELECT title, plain_text,
            search_vector @@ plainto_tsquery('simple', 'amber lantern')
       FROM search_content
      WHERE workspace_id = $1 AND doc_id = $2",
  )
  .bind(workspace_id)
  .bind(doc_id)
  .fetch_one(&pool)
  .await
  .expect("read appended search content");
  assert_eq!(
    appended,
    ("Amber launch".to_string(), "initial meadow lantern".to_string(), true)
  );

  indexer
    .process_payload(SearchIndexJobPayload::Delta {
      workspace_id,
      doc_id,
      title: None,
      append_plain_text: Some(" ignored append".to_string()),
      replace_plain_text: Some("replacement cobalt".to_string()),
    })
    .await
    .expect("replacement delta indexing must succeed");
  let replaced: (String, bool, bool) = sqlx::query_as(
    "SELECT plain_text,
            search_vector @@ plainto_tsquery('simple', 'cobalt'),
            search_vector @@ plainto_tsquery('simple', 'meadow')
       FROM search_content
      WHERE workspace_id = $1 AND doc_id = $2",
  )
  .bind(workspace_id)
  .bind(doc_id)
  .fetch_one(&pool)
  .await
  .expect("read replaced search content");
  assert_eq!(replaced, ("replacement cobalt".to_string(), true, false));

  indexer
    .process_payload(SearchIndexJobPayload::DeleteDoc { workspace_id, doc_id })
    .await
    .expect("document search delete must succeed");
  let remains: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM search_content WHERE workspace_id = $1 AND doc_id = $2")
    .bind(workspace_id)
    .bind(doc_id)
    .fetch_one(&pool)
    .await
    .expect("count deleted search content");
  assert_eq!(remains, 0);

  cleanup_document(&pool, user_id, workspace_id).await;
}

/// The list-snippet owner performs one bounded search projection read and
/// keeps asynchronous absence distinct from authoritative empty content.
#[tokio::test]
async fn inv_document_snippet_batch_is_bounded_and_normalized() {
  let pool = helpers::setup_pool().await;
  let (user_id, workspace_id, doc_id) = seed_document(&pool, "snippet-batch").await;
  let indexer = indexer(&pool);

  indexer
    .process_payload(SearchIndexJobPayload::Snapshot {
      workspace_id,
      doc_id,
      title: "  Quartz\n\tlaunch  ".to_string(),
      plain_text: " meadow   lantern ".to_string(),
    })
    .await
    .expect("seed snippet search projection");

  let snippets = indexer
    .read_document_snippets(workspace_id, &[doc_id, doc_id])
    .await
    .expect("read unique snippet batch");
  assert_eq!(snippets.len(), 1, "duplicate IDs must share one projection");
  assert_eq!(snippets[0].doc_id, doc_id);
  assert_eq!(snippets[0].text.as_deref(), Some("meadow lantern"));

  let oversized = (0..101).map(|_| Uuid::new_v4()).collect::<Vec<_>>();
  assert!(
    indexer.read_document_snippets(workspace_id, &oversized).await.is_err(),
    "more than 100 unique IDs must fail before repository access"
  );

  cleanup_document(&pool, user_id, workspace_id).await;
}

/// A deferred snapshot reloads merged Yjs state and replaces stale relational
/// content rather than merely refreshing document metadata.
#[tokio::test]
async fn inv_deferred_snapshot_extracts_current_yjs_body() {
  let (_, pool, _, state) = helpers::setup_app_with_state().await;
  let (user_id, workspace_id, doc_id) = seed_document(&pool, "deferred-search").await;
  use futures_util::FutureExt;
  let outcome = std::panic::AssertUnwindSafe(async {
  let mut builder = yjs::YjsDocumentBuilder::new("Deferred snapshot title");
  builder.push_paragraph(&[yjs::YjsTextSegment::plain(
    "cobalt meadow lantern appears only in the current document body",
  )]);
  use yrs::{Map, ReadTxn, Text, Transact, updates::decoder::Decode};
  let native = yrs::Doc::new();
  let payload = {
    let blocks = native.get_or_insert_map("blocks");
    let mut txn = native.transact_mut();
    txn
      .apply_update(yrs::Update::decode_v1(&builder.encode()).unwrap())
      .unwrap();
    let text = blocks
      .iter(&txn)
      .find_map(|(_, value)| {
        let yrs::Out::YMap(block) = value else { return None };
        match block.get(&txn, "prop:text") {
          Some(yrs::Out::YText(text)) => Some(text),
          _ => None,
        }
      })
      .unwrap();
    for descriptor in [
      serde_json::json!({"type":"metadata","id":"author","key":"createdBy","format":"name"}),
      serde_json::json!({"type":"metadata","id":"number","key":"documentNumber","format":"text"}),
      serde_json::json!({"type":"input","id":"input","definition":{"kind":"text","label":"Answer","required":true,"default":"Unwanted default"},"value":"Literal {{native-answer}}"}),
      serde_json::json!({"type":"input","id":"selection","definition":{"kind":"single-select","label":"Decision","required":false,"options":[{"id":"kept","label":"Retained decision"}]},"value":"kept"}),
    ] {
      let at = text.len(&txn);
      text.insert_with_attributes(&mut txn, at, " ", Default::default());
      text.insert_with_attributes(
        &mut txn,
        at + 1,
        " ",
        yrs::types::Attrs::from([(
          "documentField".into(),
          yrs::Any::from_json(&descriptor.to_string()).unwrap(),
        )]),
      );
    }
    txn.encode_state_as_update_v1(&Default::default())
  };
  sqlx::query("UPDATE docs SET document_number='SEARCH-FIELD-01', metadata_revision=metadata_revision+1 WHERE id=$1")
    .bind(doc_id)
    .execute(&pool)
    .await
    .unwrap();
  sqlx::query("INSERT INTO doc_updates (doc_id, workspace_id, payload, sequence) VALUES ($1, $2, $3, 1)")
    .bind(doc_id)
    .bind(workspace_id)
    .bind(&payload)
    .execute(&pool)
    .await
    .expect("seed deferred-search Yjs update");

  let indexer = indexer(&pool).with_field_source(Arc::new(state));
  indexer
    .process_payload(SearchIndexJobPayload::DeferredSnapshot { workspace_id, doc_id })
    .await
    .expect("deferred snapshot indexing must succeed");
  let indexed: (String, String, bool) = sqlx::query_as(
    "SELECT title, plain_text,
            search_vector @@ plainto_tsquery('simple', 'cobalt lantern')
       FROM search_content WHERE workspace_id = $1 AND doc_id = $2",
  )
  .bind(workspace_id)
  .bind(doc_id)
  .fetch_one(&pool)
  .await
  .expect("deferred snapshot must create canonical search content");
  assert_eq!(indexed.0, "Deferred snapshot title");
  assert!(
    indexed.1.contains("cobalt meadow lantern"),
    "indexed body: {}",
    indexed.1
  );
  assert!(indexed.2);
  for text in [
    "deferred-search user",
    "SEARCH-FIELD-01",
    "Literal {{native-answer}}",
    "Retained decision",
  ] {
    assert!(
      indexed.1.contains(text),
      "indexed field text is missing {text}: {}",
      indexed.1
    );
  }
  assert!(!indexed.1.contains("Unwanted default"));
  // A missing context cannot replace a useful index with native atom spaces.
  assert!(
    self::indexer(&pool)
      .process_payload(SearchIndexJobPayload::DeferredSnapshot { workspace_id, doc_id })
      .await
      .is_err()
  );
  let retained: String = sqlx::query_scalar("SELECT plain_text FROM search_content WHERE doc_id=$1")
    .bind(doc_id)
    .fetch_one(&pool)
    .await
    .unwrap();
  assert_eq!(retained, indexed.1);
  sqlx::query("UPDATE users SET name='Search author renamed' WHERE id=$1")
    .bind(user_id)
    .execute(&pool)
    .await
    .unwrap();
  sqlx::query("UPDATE docs SET document_number='SEARCH-FIELD-02', metadata_revision=metadata_revision+1 WHERE id=$1")
    .bind(doc_id)
    .execute(&pool)
    .await
    .unwrap();
  indexer
    .process_payload(SearchIndexJobPayload::DeferredSnapshot { workspace_id, doc_id })
    .await
    .unwrap();
  let refreshed: (String, bool) = sqlx::query_as(
    "SELECT plain_text, search_vector @@ plainto_tsquery('simple', 'renamed') FROM search_content WHERE doc_id=$1",
  )
  .bind(doc_id)
  .fetch_one(&pool)
  .await
  .unwrap();
  assert!(refreshed.0.contains("Search author renamed") && refreshed.0.contains("SEARCH-FIELD-02") && refreshed.1);
  assert!(!refreshed.0.contains("SEARCH-FIELD-01") && !refreshed.0.contains("deferred-search user"));
  let stored: Vec<u8> = sqlx::query_scalar("SELECT payload FROM doc_updates WHERE doc_id=$1")
    .bind(doc_id)
    .fetch_one(&pool)
    .await
    .unwrap();
  assert_eq!(
    stored, payload,
    "indexing must not persist display text into the live source"
  );
  }).catch_unwind().await;
  cleanup_document(&pool, user_id, workspace_id).await;
  if let Err(panic) = outcome {
    std::panic::resume_unwind(panic);
  }
}

/// Incremental reindex must use the paired current Yjs materialization, even
/// when only the ordered update tail is newer than its cursor. A successful
/// projection replaces both stale summary stores atomically.
#[tokio::test]
async fn inv_reindex_projects_update_only_yjs_into_search_and_metadata() {
  let pool = helpers::setup_pool().await;
  let (user_id, workspace_id, doc_id) = seed_document(&pool, "reindex-current-yjs").await;
  let old_time = Utc::now() - Duration::hours(2);
  let cursor = Utc::now() - Duration::minutes(5);

  let mut builder = yjs::YjsDocumentBuilder::new("Current projected title");
  builder.push_paragraph(&[yjs::YjsTextSegment::plain("snapshot amber body")]);
  let snapshot = builder.encode_state();
  let snapshot_vector = builder.state_vector();
  builder.push_paragraph(&[yjs::YjsTextSegment::plain("update-only cobalt tail")]);
  let tail = builder.encode_diff(&snapshot_vector);

  sqlx::query(
    "INSERT INTO doc_snapshots (doc_id, workspace_id, payload, last_sequence, updated_at)
     VALUES ($1, $2, $3, 1, $4)",
  )
  .bind(doc_id)
  .bind(workspace_id)
  .bind(snapshot)
  .bind(old_time)
  .execute(&pool)
  .await
  .expect("seed old compacted snapshot");
  sqlx::query(
    "INSERT INTO doc_updates (doc_id, workspace_id, payload, sequence, server_timestamp)
     VALUES ($1, $2, $3, 2, now())",
  )
  .bind(doc_id)
  .bind(workspace_id)
  .bind(tail)
  .execute(&pool)
  .await
  .expect("seed update-only current content");
  sqlx::query(
    "UPDATE docs
        SET title = 'stale relational title',
            meta = jsonb_build_object('plain_text', 'stale metadata body'),
            updated_at = $3
      WHERE workspace_id = $1 AND id = $2",
  )
  .bind(workspace_id)
  .bind(doc_id)
  .bind(old_time)
  .execute(&pool)
  .await
  .expect("seed stale relational projection");
  sqlx::query(
    "INSERT INTO search_content (workspace_id, doc_id, title, plain_text, updated_at)
     VALUES ($1, $2, 'stale search title', 'stale search body', $3)",
  )
  .bind(workspace_id)
  .bind(doc_id)
  .bind(old_time)
  .execute(&pool)
  .await
  .expect("seed stale search projection");

  let indexer = indexer(&pool);
  let run_id = indexer
    .start_incremental_reindex(Some(workspace_id), cursor, 10)
    .await
    .expect("start incremental reindex");
  indexer
    .process_payload(SearchIndexJobPayload::Reindex { run_id, batch_size: 10 })
    .await
    .expect("process current Yjs reindex");

  let projected: (String, String, String) = sqlx::query_as(
    "SELECT search.title, search.plain_text, docs.meta->>'plain_text'
       FROM search_content search
       JOIN docs ON docs.workspace_id = search.workspace_id AND docs.id = search.doc_id
      WHERE search.workspace_id = $1 AND search.doc_id = $2",
  )
  .bind(workspace_id)
  .bind(doc_id)
  .fetch_one(&pool)
  .await
  .expect("read converged summary projections");
  assert_eq!(projected.0, "Current projected title");
  assert!(projected.1.contains("snapshot amber body"), "body: {}", projected.1);
  assert!(projected.1.contains("update-only cobalt tail"), "body: {}", projected.1);
  assert!(!projected.1.contains("stale"), "body: {}", projected.1);
  assert_eq!(projected.2, projected.1);

  cleanup_document(&pool, user_id, workspace_id).await;
}

/// Workspace deletion is scoped: it removes every canonical row in the target
/// workspace without touching another workspace.
#[tokio::test]
async fn inv_search_content_workspace_delete_is_scoped() {
  let pool = helpers::setup_pool().await;
  let (user_a, workspace_a, doc_a) = seed_document(&pool, "search-delete-a").await;
  let (user_b, workspace_b, doc_b) = seed_document(&pool, "search-delete-b").await;
  let indexer = indexer(&pool);
  for (workspace_id, doc_id, title) in [
    (workspace_a, doc_a, "workspace alpha"),
    (workspace_b, doc_b, "workspace beta"),
  ] {
    indexer
      .process_payload(SearchIndexJobPayload::Snapshot {
        workspace_id,
        doc_id,
        title: title.to_string(),
        plain_text: "search body".to_string(),
      })
      .await
      .expect("seed canonical search content");
  }

  indexer
    .process_payload(SearchIndexJobPayload::DeleteWorkspace {
      workspace_id: workspace_a,
    })
    .await
    .expect("workspace search delete must succeed");
  let counts: (i64, i64) = sqlx::query_as(
    "SELECT
       COUNT(*) FILTER (WHERE workspace_id = $1),
       COUNT(*) FILTER (WHERE workspace_id = $2)
     FROM search_content
     WHERE workspace_id IN ($1, $2)",
  )
  .bind(workspace_a)
  .bind(workspace_b)
  .fetch_one(&pool)
  .await
  .expect("count workspace-scoped search content");
  assert_eq!(counts, (0, 1));

  cleanup_document(&pool, user_a, workspace_a).await;
  cleanup_document(&pool, user_b, workspace_b).await;
}

/// Search publication is durable even when Redis accepts a job but its reply
/// is lost. Technical and stale-owner events never project ordinary content.
#[tokio::test]
async fn inv_native_document_search_outbox_retries_without_opening_a_page() {
  use futures_util::FutureExt;
  use myoxus_application::auth::AuthError;
  use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
  };

  #[derive(Default)]
  struct Queue {
    lose_reply: AtomicBool,
    payloads: Mutex<Vec<serde_json::Value>>,
  }
  #[async_trait]
  impl WorkQueuePort for Queue {
    async fn add_job(
      &self,
      queue: &str,
      job: &str,
      data: serde_json::Value,
      _: Option<u32>,
      _: Option<i64>,
    ) -> AuthResult<String> {
      assert_eq!((queue, job), ("indexer", "indexer.indexDoc"));
      self.payloads.lock().unwrap().push(data);
      if self.lose_reply.swap(false, Ordering::SeqCst) {
        return Err(AuthError::Storage("injected lost enqueue reply".into()));
      }
      Ok(Uuid::new_v4().to_string())
    }
  }
  let (_, pool, _, state) = helpers::setup_app_with_state().await;
  let (user, workspace, doc) = seed_document(&pool, "native-search-outbox").await;
  let schema_id = Uuid::new_v4();
  let status_id = Uuid::new_v4();
  let queue = Arc::new(Queue::default());
  let repository = myoxus_infrastructure::outbox::SqlxOutboxRepository::new(pool.clone());
  let indexer = SearchIndexerService::new(
    queue.clone(),
    Arc::new(SqlxSearchRepository::new(pool.clone())),
    Arc::new(DocService::new(Arc::new(SqlxDocStore::new(pool.clone())))),
  )
  .with_field_source(Arc::new(state));
  let mut events: Vec<Uuid> = Vec::new();
  let result = std::panic::AssertUnwindSafe(async {
    sqlx::query("INSERT INTO document_status_schema(id,key,label,complexity) VALUES($1,$2,'Search fixture','custom')")
      .bind(schema_id).bind(format!("search-{schema_id}")).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO document_status_value(id,schema_id,key,label) VALUES($1,$2,'initial','Original search status')")
      .bind(status_id).bind(schema_id).execute(&pool).await.unwrap();
    sqlx::query("UPDATE docs SET status_id=$2, document_number='OUTBOX-01', metadata_updated_at=now() WHERE id=$1")
      .bind(doc).bind(status_id).execute(&pool).await.unwrap();
    let blocks:Vec<yjs::PortableSnapshotBlock> = serde_json::from_value(serde_json::json!([
      {"id":"page","flavour":"myoxus:page","children":["note"],"props":{"title":"Unopened native working copy"}},
      {"id":"note","flavour":"myoxus:note","children":["p"]},
      {"id":"p","flavour":"myoxus:paragraph","props":{"text":{"$virgultum:internal:text$":true,"delta":[
        {"insert":"durable cobalt body before any editor opens; "},
        {"insert":" ","attributes":{"documentField":{"type":"metadata","id":"author","key":"createdBy","format":"name"}}},
        {"insert":" / "},
        {"insert":" ","attributes":{"documentField":{"type":"metadata","id":"number","key":"documentNumber","format":"text"}}},
        {"insert":" / "},
        {"insert":" ","attributes":{"documentField":{"type":"metadata","id":"status","key":"status","format":"text"}}}
      ]}}}
    ])).unwrap();
    let source=yjs::snapshot_blocks_to_yjs(&blocks).unwrap();
    sqlx::query("INSERT INTO doc_updates(doc_id,workspace_id,payload,sequence) VALUES($1,$2,$3,1)")
      .bind(doc).bind(workspace).bind(&source).execute(&pool).await.unwrap();
    let event = Uuid::new_v4();
    events.push(event);
    sqlx::query("INSERT INTO outbox_events(id,aggregate_type,aggregate_id,event_type,payload) VALUES($1,'doc',$2,'doc_updated',$3)")
      .bind(event).bind(doc.to_string()).bind(serde_json::json!({"docId":doc,"workspaceId":workspace})).execute(&pool).await.unwrap();
    queue.lose_reply.store(true, Ordering::SeqCst);
    assert!(repository.process_document_search_update(event, &indexer).await.is_err());
    let pending: bool = sqlx::query_scalar("SELECT processed_at IS NULL FROM outbox_events WHERE id=$1")
      .bind(event).fetch_one(&pool).await.unwrap();
    assert!(pending, "an uncertain enqueue must retain durable search intent");
    repository.process_document_search_update(event, &indexer).await.unwrap();
    repository.process_document_search_update(event, &indexer).await.unwrap();
    let payloads = queue.payloads.lock().unwrap().clone();
    assert_eq!(payloads.len(),2, "acknowledged events cannot enqueue again");
    for payload in payloads {
      assert_eq!(payload,serde_json::json!({"workspaceId":workspace.to_string(),"docId":doc.to_string(),"kind":"deferred"}));
      indexer.process_payload(SearchIndexJobPayload::DeferredSnapshot{workspace_id:workspace,doc_id:doc}).await.unwrap();
    }
    let indexed: (i64,bool) = sqlx::query_as("SELECT COUNT(*),bool_and(search_vector @@ plainto_tsquery('simple','durable cobalt')) FROM search_content WHERE workspace_id=$1 AND doc_id=$2")
      .bind(workspace).bind(doc).fetch_one(&pool).await.unwrap();
    assert_eq!(indexed,(1,true), "replay must index one complete unopened working copy");

    let marked:bool=sqlx::query_scalar("SELECT has_document_fields FROM search_content WHERE doc_id=$1")
      .bind(doc).fetch_one(&pool).await.unwrap();
    assert!(marked, "only a successful complete native projection establishes field dependencies");
    // All three dependency owners enqueue the same durable native-search event,
    // without Yjs writes or opening a page. Startup reuses this path too.
    sqlx::query("UPDATE users SET name='Outbox author renamed' WHERE id=$1").bind(user).execute(&pool).await.unwrap();
    sqlx::query("UPDATE docs SET document_number='OUTBOX-02', metadata_updated_at=now() WHERE id=$1")
      .bind(doc).execute(&pool).await.unwrap();
    sqlx::query("UPDATE document_status_value SET label='Current search status' WHERE id=$1")
      .bind(status_id).execute(&pool).await.unwrap();
    assert!(SqlxSearchRepository::new(pool.clone()).enqueue_field_refresh().await.unwrap()>=1);
    let generated:Vec<Uuid>=sqlx::query_scalar("SELECT id FROM outbox_events WHERE event_type='doc_updated' AND payload->>'docId'=$1 AND payload->>'fieldContextChanged'='true' AND processed_at IS NULL")
      .bind(doc.to_string()).fetch_all(&pool).await.unwrap();
    assert!(generated.len()>=4, "metadata, profile, catalog and startup must each retain a committed refresh intent");
    let before=queue.payloads.lock().unwrap().len();
    queue.lose_reply.store(true, Ordering::SeqCst);
    assert!(repository.process_document_search_update(generated[0],&indexer).await.is_err());
    let pending:i64=sqlx::query_scalar("SELECT count(*) FROM outbox_events WHERE id=ANY($1) AND processed_at IS NULL")
      .bind(&generated).fetch_one(&pool).await.unwrap();
    assert_eq!(pending,generated.len() as i64);
    for event in &generated { repository.process_document_search_update(*event,&indexer).await.unwrap(); }
    assert_eq!(queue.payloads.lock().unwrap().len()-before,2,"one uncertain delivery and one acknowledged retry cover the committed field changes");
    events.extend(generated);
    let payloads=queue.payloads.lock().unwrap().clone();
    for _ in &payloads[2..] {
      indexer.process_payload(SearchIndexJobPayload::DeferredSnapshot{workspace_id:workspace,doc_id:doc}).await.unwrap();
    }
    let refreshed:String=sqlx::query_scalar("SELECT plain_text FROM search_content WHERE doc_id=$1")
      .bind(doc).fetch_one(&pool).await.unwrap();
    for value in ["Outbox author renamed","OUTBOX-02","Current search status"] {
      assert!(refreshed.contains(value),"outbox-driven output is missing {value}: {refreshed}");
    }
    let retained:Vec<u8>=sqlx::query_scalar("SELECT payload FROM doc_updates WHERE doc_id=$1")
      .bind(doc).fetch_one(&pool).await.unwrap();
    assert_eq!(retained,source,"dependency refresh cannot write display values into native content");
    // Persisted formatting overrides use the same event owner, but a rolled-back
    // change cannot leave refresh intent outside its business transaction.
    let mut transaction=pool.begin().await.unwrap();
    sqlx::query("INSERT INTO app_configs(id,value) VALUES('i18n.default_locale','\"fr\"'::jsonb) ON CONFLICT(id) DO UPDATE SET value=CASE WHEN app_configs.value='\"fr\"'::jsonb THEN '\"en\"'::jsonb ELSE EXCLUDED.value END")
      .execute(&mut *transaction).await.unwrap();
    let formatting:i64=sqlx::query_scalar("SELECT count(*) FROM outbox_events WHERE event_type='doc_updated' AND payload->>'docId'=$1 AND processed_at IS NULL")
      .bind(doc.to_string()).fetch_one(&mut *transaction).await.unwrap();
    assert!(formatting>0);
    transaction.rollback().await.unwrap();
    let pending:i64=sqlx::query_scalar("SELECT count(*) FROM outbox_events WHERE event_type='doc_updated' AND payload->>'docId'=$1 AND processed_at IS NULL")
      .bind(doc.to_string()).fetch_one(&pool).await.unwrap();
    assert_eq!(pending,0,"a formatting rollback leaves no refresh intent");
    use yrs::{Map,ReadTxn,Text,Transact,updates::decoder::Decode};
    let native=yrs::Doc::new();
    let blocks=native.get_or_insert_map("blocks");
    let removed={
      let mut txn=native.transact_mut();
      txn.apply_update(yrs::Update::decode_v1(&source).unwrap()).unwrap();
      let before=txn.state_vector();
      let yrs::Out::YMap(block)=blocks.get(&txn,"p").unwrap() else {panic!("paragraph")};
      let yrs::Out::YText(text)=block.get(&txn,"prop:text").unwrap() else {panic!("native text")};
      let length=text.len(&txn);
      text.format(&mut txn,0,length,yrs::types::Attrs::from([("documentField".into(),yrs::Any::Null)]));
      txn.encode_state_as_update_v1(&before)
    };
    sqlx::query("INSERT INTO doc_updates(doc_id,workspace_id,payload,sequence) VALUES($1,$2,$3,2)")
      .bind(doc).bind(workspace).bind(removed).execute(&pool).await.unwrap();
    indexer.process_payload(SearchIndexJobPayload::DeferredSnapshot{workspace_id:workspace,doc_id:doc}).await.unwrap();
    sqlx::query("UPDATE users SET name='Field-free author' WHERE id=$1").bind(user).execute(&pool).await.unwrap();
    let dependencies:(bool,i64)=sqlx::query_as("SELECT has_document_fields,(SELECT count(*) FROM outbox_events WHERE event_type='doc_updated' AND payload->>'docId'=$1 AND processed_at IS NULL) FROM search_content WHERE doc_id=$2")
      .bind(doc.to_string()).bind(doc).fetch_one(&pool).await.unwrap();
    assert_eq!(dependencies,(false,0),"current field removal ends dependency refresh without a field registry");
    let added={
      let mut txn=native.transact_mut();
      let before=txn.state_vector();
      let yrs::Out::YMap(block)=blocks.get(&txn,"p").unwrap() else {panic!("paragraph")};
      let yrs::Out::YText(text)=block.get(&txn,"prop:text").unwrap() else {panic!("native text")};
      let at=text.len(&txn);
      let field=serde_json::json!({"type":"metadata","id":"new-author","key":"createdBy","format":"name"});
      text.insert_with_attributes(&mut txn,at," ",yrs::types::Attrs::from([("documentField".into(),yrs::Any::from_json(&field.to_string()).unwrap())]));
      txn.encode_state_as_update_v1(&before)
    };
    sqlx::query("INSERT INTO doc_updates(doc_id,workspace_id,payload,sequence) VALUES($1,$2,$3,3)")
      .bind(doc).bind(workspace).bind(added).execute(&pool).await.unwrap();
    sqlx::query("UPDATE users SET name='First-field race repaired' WHERE id=$1").bind(user).execute(&pool).await.unwrap();
    let raced:Vec<Uuid>=sqlx::query_scalar("SELECT id FROM outbox_events WHERE event_type='doc_updated' AND payload->>'docId'=$1 AND processed_at IS NULL")
      .bind(doc.to_string()).fetch_all(&pool).await.unwrap();
    assert!(!raced.is_empty(),"a field-free bit at an older source revision cannot suppress a first-field invalidation");
    for event in &raced {repository.process_document_search_update(*event,&indexer).await.unwrap();}
    events.extend(raced);
    indexer.process_payload(SearchIndexJobPayload::DeferredSnapshot{workspace_id:workspace,doc_id:doc}).await.unwrap();
    let repaired:(bool,Option<i64>,String)=sqlx::query_as("SELECT has_document_fields,field_source_revision,plain_text FROM search_content WHERE doc_id=$1")
      .bind(doc).fetch_one(&pool).await.unwrap();
    assert!(repaired.0 && repaired.1==Some(3) && repaired.2.contains("First-field race repaired"));
    let delivered=queue.payloads.lock().unwrap().len();
    let folders_sys_id = Uuid::new_v4();
    sqlx::query("INSERT INTO docs(id,workspace_id,external_id,title,doc_kind,created_by,updated_by) VALUES($1,$2,$3,'Folders','system',$4,$4)")
      .bind(folders_sys_id).bind(workspace).bind(format!("db${workspace}$folders")).bind(user).execute(&pool).await.unwrap();
    let userdata_sys_id = Uuid::new_v4();
    sqlx::query("INSERT INTO docs(id,workspace_id,external_id,title,doc_kind,created_by,updated_by) VALUES($1,$2,$3,'Userdata','system',$4,$4)")
      .bind(userdata_sys_id).bind(workspace).bind(format!("userdata${user}")).bind(user).execute(&pool).await.unwrap();
    for (target_doc, event_workspace) in [
      (folders_sys_id, workspace),
      (userdata_sys_id, workspace),
      // Last case is a stale event naming a different workspace, not a new
      // authority to index the document's current owner's content.
      (doc, Uuid::new_v4()),
    ] {
      let event = Uuid::new_v4(); events.push(event);
      sqlx::query("INSERT INTO outbox_events(id,aggregate_type,aggregate_id,event_type,payload) VALUES($1,'doc',$2,'doc_updated',$3)")
        .bind(event).bind(target_doc.to_string()).bind(serde_json::json!({"docId":target_doc,"workspaceId":event_workspace})).execute(&pool).await.unwrap();
      repository.process_document_search_update(event, &indexer).await.unwrap();
      let processed: bool = sqlx::query_scalar("SELECT processed_at IS NOT NULL FROM outbox_events WHERE id=$1")
        .bind(event).fetch_one(&pool).await.unwrap();
      assert!(processed);
      assert_eq!(queue.payloads.lock().unwrap().len(),delivered,"technical or stale events must not enqueue");
    }
  }).catch_unwind().await;
  sqlx::query("DELETE FROM outbox_events WHERE id=ANY($1)")
    .bind(&events)
    .execute(&pool)
    .await
    .expect("clean owned search events");
  cleanup_document(&pool, user, workspace).await;
  sqlx::query("DELETE FROM document_status_value WHERE id=$1")
    .bind(status_id)
    .execute(&pool)
    .await
    .unwrap();
  sqlx::query("DELETE FROM document_status_schema WHERE id=$1")
    .bind(schema_id)
    .execute(&pool)
    .await
    .unwrap();
  if let Err(panic) = result {
    std::panic::resume_unwind(panic);
  }
}

#[tokio::test]
async fn search_index_lifecycle_outbox_reconciliation_and_race_guards() {
  use futures_util::FutureExt;
  use myoxus_api::runtime::workers::indexer::IndexerQueueHandler;
  use myoxus_application::doc::DocService;
  use myoxus_application::search::{SearchIndexJobPayload, SearchIndexerService};
  use myoxus_application::worker::WorkQueuePort;
  use myoxus_domain::entities::SearchDocument;
  use myoxus_domain::repositories::SearchRepository;
  use myoxus_infrastructure::doc::SqlxDocStore;
  use myoxus_infrastructure::outbox::SqlxOutboxRepository;
  use myoxus_infrastructure::search::SqlxSearchRepository;
  use myoxus_worker::{Job, JobHandler, JobOptions};
  use std::sync::{Arc, Mutex};

  #[derive(Default)]
  struct RecordingQueue {
    jobs: Mutex<Vec<(String, String, serde_json::Value)>>,
  }

  #[async_trait::async_trait]
  impl WorkQueuePort for RecordingQueue {
    async fn add_job(
      &self,
      queue: &str,
      job: &str,
      data: serde_json::Value,
      _: Option<u32>,
      _: Option<i64>,
    ) -> myoxus_application::auth::AuthResult<String> {
      self
        .jobs
        .lock()
        .unwrap()
        .push((queue.to_string(), job.to_string(), data));
      Ok(Uuid::new_v4().to_string())
    }
  }

  let (_, pool, _, state) = helpers::setup_app_with_state().await;
  let (user, workspace, doc_live) = seed_document(&pool, "reconcile-live").await;
  let doc_trashed_a = Uuid::new_v4();
  let doc_trashed_b = Uuid::new_v4();
  let doc_restored = Uuid::new_v4();
  for (id, title) in [
    (doc_trashed_a, "Trashed A"),
    (doc_trashed_b, "Trashed B"),
    (doc_restored, "Restored Doc"),
  ] {
    sqlx::query(
      "INSERT INTO docs (id, workspace_id, external_id, title, is_workspace_root, created_by, updated_by)
       VALUES ($1, $2, $3, $4, false, $5, $5)",
    )
    .bind(id)
    .bind(workspace)
    .bind(id.to_string())
    .bind(title)
    .bind(user)
    .execute(&pool)
    .await
    .expect("seed extra docs");
  }

  let queue = Arc::new(RecordingQueue::default());
  let search_repo = Arc::new(SqlxSearchRepository::new(pool.clone()));
  let doc_service = Arc::new(DocService::new(Arc::new(SqlxDocStore::new(pool.clone()))));
  let outbox_repo = SqlxOutboxRepository::new(pool.clone());
  let indexer = Arc::new(
    SearchIndexerService::new(queue.clone(), search_repo.clone(), doc_service.clone())
      .with_field_source(Arc::new(state)),
  );
  let mut events: Vec<Uuid> = Vec::new();

  let outcome = std::panic::AssertUnwindSafe(async {
    // Index all four docs first.
    for (id, title) in [
      (doc_live, "Live Doc"),
      (doc_trashed_a, "Trashed A"),
      (doc_trashed_b, "Trashed B"),
      (doc_restored, "Restored Doc"),
    ] {
      SearchRepository::upsert_search_doc(
        search_repo.as_ref(),
        &SearchDocument {
          workspace_id: workspace,
          doc_id: id,
          title: title.to_string(),
          plain_text: format!("body for {title}"),
          workspace_tags: Vec::new(),
          search_vector: None,
          updated_at: chrono::Utc::now(),
        },
      )
      .await
      .expect("seed search_content");
    }

    // 1. Soft-delete doc_trashed_a -> durable outbox event enqueues indexer.deleteDoc.
    doc_service
      .soft_delete_doc(doc_trashed_a)
      .await
      .expect("soft delete doc_trashed_a");
    let outbox_ids: Vec<Uuid> = sqlx::query_scalar(
      "SELECT id FROM outbox_events WHERE event_type = 'doc_updated' AND payload->>'docId' = $1 AND processed_at IS NULL",
    )
    .bind(doc_trashed_a.to_string())
    .fetch_all(&pool)
    .await
    .expect("read soft-delete outbox event");
    assert_eq!(outbox_ids.len(), 1, "soft_delete_doc must record a durable doc_updated outbox event");
    events.extend(&outbox_ids);
    outbox_repo
      .process_document_search_update(outbox_ids[0], indexer.as_ref())
      .await
      .expect("process soft-delete outbox event");
    {
      let expected_doc_id = doc_trashed_a.to_string();
      let jobs = queue.jobs.lock().unwrap();
      assert!(
        jobs.iter().any(|(q, name, data)| {
          q == "indexer"
            && name == "indexer.deleteDoc"
            && data["docId"].as_str() == Some(expected_doc_id.as_str())
        }),
        "outbox must enqueue indexer.deleteDoc for trashed doc with search_content: {jobs:?}"
      );
    }

    // 2. Delayed Snapshot / Delta / DeferredSnapshot after trash must NOT re-insert doc_trashed_a
    //    and DeferredSnapshot must clean up its stale search_content row.
    indexer
      .process_payload(SearchIndexJobPayload::Snapshot {
        workspace_id: workspace,
        doc_id: doc_trashed_a,
        title: "Stale Snapshot".to_string(),
        plain_text: "must not reappear".to_string(),
      })
      .await
      .expect("delayed snapshot after trash must succeed cleanly without re-inserting");
    let remaining_a: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM search_content WHERE doc_id = $1")
      .bind(doc_trashed_a)
      .fetch_one(&pool)
      .await
      .unwrap();
    assert_eq!(remaining_a, 0, "delayed snapshot after trash must clean stale index and not re-insert");

    // Re-seed stale row to also verify DeferredSnapshot cleans up on missing active metadata.
    sqlx::query(
      "INSERT INTO search_content (workspace_id, doc_id, title, plain_text, workspace_tags, search_vector, updated_at)
       VALUES ($1, $2, 'Stale', 'stale body', '[]'::jsonb, to_tsvector('simple', 'stale'), now())",
    )
    .bind(workspace)
    .bind(doc_trashed_a)
    .execute(&pool)
    .await
    .unwrap();
    indexer
      .process_payload(SearchIndexJobPayload::DeferredSnapshot {
        workspace_id: workspace,
        doc_id: doc_trashed_a,
      })
      .await
      .expect("deferred snapshot on trashed doc must clean stale row");
    let remaining_a_after_deferred: i64 =
      sqlx::query_scalar("SELECT COUNT(*) FROM search_content WHERE doc_id = $1")
        .bind(doc_trashed_a)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(remaining_a_after_deferred, 0, "deferred snapshot must delete stale search_content for trashed doc");

    // 3. Delayed lifecycle DeleteDocIfInactive after concurrent restore must NOT wipe active doc_restored.
    indexer
      .process_payload(SearchIndexJobPayload::DeleteDocIfInactive {
        workspace_id: workspace,
        doc_id: doc_restored,
      })
      .await
      .expect("delayed deleteDoc on live restored doc must be safe");
    let restored_present: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM search_content WHERE doc_id = $1")
      .bind(doc_restored)
      .fetch_one(&pool)
      .await
      .unwrap();
    assert_eq!(restored_present, 1, "delayed deleteDoc must preserve active/restored document index");

    // 4. Pre-existing stale row without new outbox event: periodic `indexer.autoIndexWorkspaces`
    //    cleans it in bounded batches, updates reconciliation stats, is idempotent, and leaves `docs` intact.
    sqlx::query("UPDATE docs SET deleted_at = now() WHERE id = $1")
      .bind(doc_trashed_b)
      .execute(&pool)
      .await
      .unwrap();
    let handler = IndexerQueueHandler {
      search_indexer: indexer.clone(),
    };
    let auto_job = Job {
      id: "auto-reconcile-1".to_string(),
      name: "indexer.autoIndexWorkspaces".to_string(),
      data: serde_json::json!({ "reconcileBatchSize": 50 }),
      opts: JobOptions::default(),
      timestamp: chrono::Utc::now().timestamp_millis(),
      attempts_made: 0,
      finished_on: None,
      failed_reason: None,
      heartbeat: None,
      return_value: None,
      trace_context: None,
    };
    handler
      .process(&auto_job)
      .await
      .expect("periodic autoIndexWorkspaces reconciliation must succeed");
    // Repeat to prove idempotency.
    handler
      .process(&auto_job)
      .await
      .expect("repeated reconciliation must be idempotent");

    let stale_b: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM search_content WHERE doc_id = $1")
      .bind(doc_trashed_b)
      .fetch_one(&pool)
      .await
      .unwrap();
    assert_eq!(stale_b, 0, "periodic reconciliation must remove stale search_content for trashed doc");
    let docs_row_preserved: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM docs WHERE id = $1 AND deleted_at IS NOT NULL")
      .bind(doc_trashed_b)
      .fetch_one(&pool)
      .await
      .unwrap();
    assert_eq!(docs_row_preserved, 1, "reconciliation must only remove derived search_content, never canonical docs");
    let live_preserved: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM search_content WHERE doc_id = $1")
      .bind(doc_live)
      .fetch_one(&pool)
      .await
      .unwrap();
    assert_eq!(live_preserved, 1, "reconciliation must preserve live document search_content");

    let stats = indexer.reconciliation_stats();
    assert!(stats.last_success_at.is_some(), "reconciliation must record last_success_at");
    assert!(stats.total_removed >= 1, "reconciliation stats must reflect removed rows: {stats:?}");
    assert_eq!(stats.total_errors, 0);
  })
  .catch_unwind()
  .await;

  sqlx::query("DELETE FROM outbox_events WHERE id = ANY($1)")
    .bind(&events)
    .execute(&pool)
    .await
    .expect("clean search reconciliation outbox events");
  cleanup_document(&pool, user, workspace).await;
  if let Err(panic) = outcome {
    std::panic::resume_unwind(panic);
  }
}

/// Workspace `guide` documents belong to `SearchableContent`: snapshot indexing
/// admits them alongside `content`, FTS queries return them, `DeleteDocIfInactive`
/// and periodic reconciliation preserve them, while `template`, `overview`,
/// `system`, and `internal` remain excluded and purged if stale.
#[tokio::test]
async fn inv_search_content_admits_guide_and_excludes_non_searchable_kinds() {
  use futures_util::FutureExt;
  use myoxus_domain::entities::SearchDocument;
  use myoxus_domain::repositories::{PageRequest, SearchPageRequest, SearchRepository, SearchSortBy, SortDirection};

  let pool = helpers::setup_pool().await;
  let (user, workspace, content_doc) = seed_document(&pool, "guide-search-scope").await;
  let guide_doc = Uuid::new_v4();
  let template_doc = Uuid::new_v4();
  let overview_doc = Uuid::new_v4();
  let system_doc = Uuid::new_v4();
  let internal_doc = Uuid::new_v4();
  let token = format!("guidetoken{}", Uuid::new_v4().simple());

  let outcome = std::panic::AssertUnwindSafe(async {
    for (doc_id, kind) in [
      (guide_doc, "guide"),
      (template_doc, "template"),
      (overview_doc, "overview"),
      (system_doc, "system"),
      (internal_doc, "internal"),
    ] {
      let mut tx = pool.begin().await.expect("begin doc_kind seed tx");
      if kind == "template" {
        sqlx::query(
          "INSERT INTO docs
             (id, workspace_id, external_id, title, is_workspace_root, created_by, updated_by)
           VALUES ($1, $2, $3, $4, false, $5, $5)",
        )
        .bind(doc_id)
        .bind(workspace)
        .bind(format!("ext-{kind}-{doc_id}"))
        .bind(format!("Doc {kind}"))
        .bind(user)
        .execute(&mut *tx)
        .await
        .expect("insert template doc");
        sqlx::query("INSERT INTO document_template_state (doc_id, state, source) VALUES ($1, 'managed', 'document')")
          .bind(doc_id)
          .execute(&mut *tx)
          .await
          .expect("insert template state");
        sqlx::query("UPDATE docs SET doc_kind = 'template' WHERE id = $1")
          .bind(doc_id)
          .execute(&mut *tx)
          .await
          .expect("classify template doc_kind");
      } else {
        if kind == "guide" {
          sqlx::query("SET LOCAL myoxus.guide_classification_write = 'on'")
            .execute(&mut *tx)
            .await
            .expect("enable guide classification context");
        }
        let external_id = if kind == "system" {
          format!("db$system-{doc_id}")
        } else {
          format!("ext-{kind}-{doc_id}")
        };
        sqlx::query(
          "INSERT INTO docs
             (id, workspace_id, external_id, title, is_workspace_root, doc_kind, created_by, updated_by)
           VALUES ($1, $2, $3, $4, false, $5, $6, $6)",
        )
        .bind(doc_id)
        .bind(workspace)
        .bind(external_id)
        .bind(format!("Doc {kind}"))
        .bind(kind)
        .bind(user)
        .execute(&mut *tx)
        .await
        .expect("insert classified doc");
      }
      tx.commit().await.expect("commit doc_kind seed tx");
    }

    let indexer = indexer(&pool);
    for (doc_id, label) in [
      (content_doc, "content"),
      (guide_doc, "guide"),
      (template_doc, "template"),
      (overview_doc, "overview"),
      (system_doc, "system"),
      (internal_doc, "internal"),
    ] {
      indexer
        .process_payload(SearchIndexJobPayload::Snapshot {
          workspace_id: workspace,
          doc_id,
          title: format!("{label} handbook"),
          plain_text: format!("{token} {label} body"),
        })
        .await
        .expect("snapshot indexing must complete");
    }

    let indexed_ids: Vec<Uuid> =
      sqlx::query_scalar("SELECT doc_id FROM search_content WHERE workspace_id = $1 ORDER BY doc_id")
        .bind(workspace)
        .fetch_all(&pool)
        .await
        .expect("read indexed search_content ids");
    let mut expected = vec![content_doc, guide_doc];
    expected.sort();
    assert_eq!(
      indexed_ids, expected,
      "only content and guide docs may be indexed into search_content"
    );

    let repo = SqlxSearchRepository::new(pool.clone());
    let hits = repo
      .search_docs(SearchPageRequest {
        query: token.clone(),
        language: None,
        sort_by: SearchSortBy::Relevance,
        sort_direction: SortDirection::Desc,
        workspace_id: workspace,
        page: PageRequest { limit: 20, offset: 0 },
      })
      .await
      .expect("search_docs query must succeed");
    let mut hit_ids: Vec<Uuid> = hits.into_iter().map(|doc| doc.doc_id).collect();
    hit_ids.sort();
    assert_eq!(
      hit_ids, expected,
      "FTS search must return both content and guide documents"
    );

    // Delayed DeleteDocIfInactive must preserve live guide search_content.
    indexer
      .process_payload(SearchIndexJobPayload::DeleteDocIfInactive {
        workspace_id: workspace,
        doc_id: guide_doc,
      })
      .await
      .expect("deleteDocIfInactive on live guide doc must succeed");

    // Seed stale search_content rows for non-searchable kinds and verify periodic
    // reconciliation removes only those while preserving content and guide.
    for (doc_id, kind) in [
      (template_doc, "template"),
      (overview_doc, "overview"),
      (system_doc, "system"),
      (internal_doc, "internal"),
    ] {
      sqlx::query(
        "INSERT INTO search_content
           (workspace_id, doc_id, title, plain_text, workspace_tags, search_vector, updated_at)
         VALUES ($1, $2, $3, $4, '[]'::jsonb, to_tsvector('simple', $4), now())",
      )
      .bind(workspace)
      .bind(doc_id)
      .bind(format!("stale {kind}"))
      .bind(format!("{token} stale {kind}"))
      .execute(&pool)
      .await
      .expect("seed stale non-searchable row");
    }

    let batch = indexer
      .reconcile_stale_search_content(50)
      .await
      .expect("reconcile stale search content");
    assert!(
      batch.removed >= 4,
      "reconciliation must remove stale template/overview/system/internal rows: {batch:?}"
    );

    let remaining_ids: Vec<Uuid> =
      sqlx::query_scalar("SELECT doc_id FROM search_content WHERE workspace_id = $1 ORDER BY doc_id")
        .bind(workspace)
        .fetch_all(&pool)
        .await
        .expect("read remaining search_content ids after reconciliation");
    assert_eq!(
      remaining_ids, expected,
      "reconciliation must preserve live content and guide rows while purging excluded kinds"
    );

    // Verify DeferredSnapshot (used by outbox live edits and workspace reindex)
    // indexes live `guide` docs while rejecting & purging non-searchable kinds.
    sqlx::query("DELETE FROM search_content WHERE workspace_id = $1 AND doc_id = $2")
      .bind(workspace)
      .bind(guide_doc)
      .execute(&pool)
      .await
      .expect("clear guide search_content before DeferredSnapshot test");
    let mut guide_builder = yjs::YjsDocumentBuilder::new("Deferred Guide Handbook");
    guide_builder.push_paragraph(&[yjs::YjsTextSegment::plain(&format!("{token} deferred guide paragraph"))]);
    let guide_payload = guide_builder.encode();
    sqlx::query("INSERT INTO doc_updates (doc_id, workspace_id, payload, sequence) VALUES ($1, $2, $3, 1)")
      .bind(guide_doc)
      .bind(workspace)
      .bind(&guide_payload)
      .execute(&pool)
      .await
      .expect("seed guide Yjs update");
    indexer
      .process_payload(SearchIndexJobPayload::DeferredSnapshot {
        workspace_id: workspace,
        doc_id: guide_doc,
      })
      .await
      .expect("DeferredSnapshot must index live guide document");
    let deferred_guide = repo
      .list_search_docs_by_ids(workspace, &[guide_doc])
      .await
      .expect("list deferred guide search doc");
    assert_eq!(
      deferred_guide.len(),
      1,
      "DeferredSnapshot must insert guide search_content"
    );
    assert!(
      deferred_guide[0].plain_text.contains("deferred guide paragraph"),
      "DeferredSnapshot must extract live guide body: {:?}",
      deferred_guide[0].plain_text
    );

    // DeferredSnapshot for excluded kinds must not insert and must clean stale rows.
    for (doc_id, kind) in [
      (template_doc, "template"),
      (overview_doc, "overview"),
      (system_doc, "system"),
      (internal_doc, "internal"),
    ] {
      sqlx::query(
        "INSERT INTO search_content
           (workspace_id, doc_id, title, plain_text, workspace_tags, search_vector, updated_at)
         VALUES ($1, $2, $3, $4, '[]'::jsonb, to_tsvector('simple', $4), now())",
      )
      .bind(workspace)
      .bind(doc_id)
      .bind(format!("deferred stale {kind}"))
      .bind(format!("{token} deferred stale {kind}"))
      .execute(&pool)
      .await
      .expect("seed stale row before DeferredSnapshot");
      indexer
        .process_payload(SearchIndexJobPayload::DeferredSnapshot {
          workspace_id: workspace,
          doc_id,
        })
        .await
        .expect("DeferredSnapshot on excluded kind must succeed and purge stale row");
    }
    let after_deferred_ids: Vec<Uuid> =
      sqlx::query_scalar("SELECT doc_id FROM search_content WHERE workspace_id = $1 ORDER BY doc_id")
        .bind(workspace)
        .fetch_all(&pool)
        .await
        .expect("read search_content ids after DeferredSnapshot");
    assert_eq!(
      after_deferred_ids, expected,
      "DeferredSnapshot must keep only content and guide rows"
    );

    // Verify upsert_search_doc keeps guide indexable directly as well.
    let guide_update = SearchDocument {
      workspace_id: workspace,
      doc_id: guide_doc,
      title: "Updated Guide".to_string(),
      plain_text: format!("{token} updated guide text"),
      workspace_tags: Vec::new(),
      search_vector: None,
      updated_at: Utc::now(),
    };
    repo
      .upsert_search_doc(&guide_update)
      .await
      .expect("upsert guide search doc");
    let fetched = repo
      .list_search_docs_by_ids(workspace, &[guide_doc])
      .await
      .expect("list guide search doc by id");
    assert_eq!(fetched.len(), 1);
    assert_eq!(fetched[0].title, guide_update.title);
  })
  .catch_unwind()
  .await;

  cleanup_document(&pool, user, workspace).await;
  if let Err(panic) = outcome {
    std::panic::resume_unwind(panic);
  }
}
