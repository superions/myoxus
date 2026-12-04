//! Integration tests for the transactional outbox repository (enqueue, claim, ack).
use chrono::{Duration, Utc};
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use myoxus_domain::entities::{OutboxEvent, OutboxEventType};
use myoxus_domain::repositories::{OutboxRepository, PageRequest};
use myoxus_infrastructure::outbox::SqlxOutboxRepository;

async fn setup_pool() -> PgPool {
  let database_url =
    std::env::var("DATABASE_URL").unwrap_or_else(|_| "postgres://myoxus:myoxus@localhost:5432/myoxus".to_string());
  let pool = PgPool::connect(&database_url)
    .await
    .expect("postgres must be reachable for outbox repository tests");
  myoxus_infrastructure::migrations::run(&pool)
    .await
    .expect("migrations must succeed");
  pool
}

#[tokio::test]
async fn outbox_repository_enforces_taxonomy_and_processing_flow() {
  let pool = setup_pool().await;
  let repo = SqlxOutboxRepository::new(pool.clone());
  let now = Utc::now();

  let created = repo
    .enqueue_event(&OutboxEvent {
      id: Uuid::new_v4(),
      aggregate_type: "comment".to_string(),
      aggregate_id: Uuid::new_v4().to_string(),
      event_type: OutboxEventType::CommentReply,
      payload: json!({"commentId":"c1","replyId":"r1"}),
      created_at: now,
      processed_at: None,
    })
    .await
    .expect("outbox enqueue should succeed");
  assert_eq!(created.event_type, OutboxEventType::CommentReply);

  let pending = repo
    .list_unprocessed_events(PageRequest { limit: 20, offset: 0 })
    .await
    .expect("list pending events");
  assert!(pending.iter().any(|event| event.id == created.id));

  repo
    .mark_event_processed(created.id, now + Duration::seconds(1))
    .await
    .expect("mark processed should succeed");

  let pending_after = repo
    .list_unprocessed_events(PageRequest { limit: 20, offset: 0 })
    .await
    .expect("list pending events after processing");
  assert!(
    pending_after.iter().all(|event| event.id != created.id),
    "processed outbox event must not appear in pending query"
  );

  // Verify `mcp_api_key_created` rows (emitted by manual keys and MCP OAuth grants)
  // round-trip through enqueue, unprocessed listing, and processed acknowledgement.
  let api_key_id = Uuid::new_v4();
  let key_event = repo
    .enqueue_event(&OutboxEvent {
      id: Uuid::new_v4(),
      aggregate_type: "mcp_api_key".to_string(),
      aggregate_id: api_key_id.to_string(),
      event_type: OutboxEventType::McpApiKeyCreated,
      payload: json!({
        "apiKeyId": api_key_id,
        "userId": Uuid::new_v4(),
        "name": "Codex",
        "scopes": ["read:workspaces", "read:docs"],
        "createdAt": now.to_rfc3339(),
      }),
      created_at: now,
      processed_at: None,
    })
    .await
    .expect("mcp_api_key_created outbox enqueue should succeed");
  assert_eq!(key_event.event_type, OutboxEventType::McpApiKeyCreated);

  let pending_key = repo
    .list_unprocessed_events(PageRequest { limit: 100, offset: 0 })
    .await
    .expect("list pending events must decode mcp_api_key_created rows");
  assert!(
    pending_key
      .iter()
      .any(|event| event.id == key_event.id && event.event_type == OutboxEventType::McpApiKeyCreated)
  );

  repo
    .mark_event_processed(key_event.id, now + Duration::seconds(1))
    .await
    .expect("mark mcp_api_key_created processed should succeed");

  sqlx::query("DELETE FROM outbox_events WHERE id = ANY($1)")
    .bind(vec![created.id, key_event.id])
    .execute(&pool)
    .await
    .expect("cleanup test outbox rows");
}
