// SPDX-License-Identifier: AGPL-3.0-or-later
//! Automated search latency and worker throughput load-profile baselines
//! (`docs/test/server/loadtest-baseline.md`).
//!
//! - `search_query_latency_profile_baseline` is owned by `server.search.integration`.
//! - `worker_throughput_profile_baseline` is owned by `server.worker.integration`.
//!
//! Both profiles run against the isolated test PostgreSQL/Valkey stack and
//! remove all seeded rows and Redis keys before asserting budgets.

use std::sync::Arc;
use std::time::Instant;

use chrono::Utc;
use myoxus_domain::entities::SearchDocument;
use myoxus_domain::repositories::{PageRequest, SearchPageRequest, SearchRepository, SearchSortBy, SortDirection};
use myoxus_infrastructure::search::SqlxSearchRepository;
use myoxus_infrastructure::tls::redis::{RedisConnector, RedisEndpoint};
use myoxus_worker::{JobOptions, RedisQueue, TerminalRetentionPolicy};
use redis::AsyncCommands;
use serde_json::json;
use sqlx::PgPool;
use tokio::sync::Semaphore;
use uuid::Uuid;

const SEARCH_DOC_COUNT: usize = 1_000;
const SEARCH_QUERY_COUNT: usize = 200;
const SEARCH_P95_BUDGET_MS: f64 = 200.0;

const WORKER_JOB_COUNT: usize = 1_000;
const WORKER_MAX_CONCURRENCY: usize = 64;
const WORKER_MIN_THROUGHPUT_JOBS_PER_SEC: f64 = 20.0;

fn test_database_url() -> String {
  std::env::var("TEST_DATABASE_URL")
    .or_else(|_| std::env::var("DATABASE_URL"))
    .unwrap_or_else(|_| "postgres://myoxus_test:myoxus_test@localhost:5434/myoxus_test".to_string())
}

fn test_redis_url() -> String {
  std::env::var("TEST_REDIS_URL").unwrap_or_else(|_| "redis://localhost:6380".to_string())
}

fn percentile_ms(sorted: &[f64], percentile: f64) -> f64 {
  if sorted.is_empty() {
    return 0.0;
  }
  let rank = ((percentile / 100.0) * (sorted.len() as f64)).ceil() as usize;
  let index = rank.saturating_sub(1).min(sorted.len() - 1);
  sorted[index]
}

async fn cleanup_search_workspace(pool: &PgPool, workspace_id: Uuid, user_id: Uuid) {
  sqlx::query("DELETE FROM search_content WHERE workspace_id = $1")
    .bind(workspace_id)
    .execute(pool)
    .await
    .expect("cleanup search_content rows");
  sqlx::query("DELETE FROM docs WHERE workspace_id = $1")
    .bind(workspace_id)
    .execute(pool)
    .await
    .expect("cleanup docs rows");
  sqlx::query("DELETE FROM workspaces WHERE id = $1")
    .bind(workspace_id)
    .execute(pool)
    .await
    .expect("cleanup workspace row");
  sqlx::query("DELETE FROM users WHERE id = $1")
    .bind(user_id)
    .execute(pool)
    .await
    .expect("cleanup user row");
}

async fn delete_redis_prefix(redis_url: &str, prefix: &str) {
  let connector =
    RedisConnector::new(RedisEndpoint::Direct(redis_url.to_string()), None).expect("build cleanup RedisConnector");
  let mut conn = connector
    .command_connection()
    .await
    .expect("connect Redis for load-profile cleanup");
  let pattern = format!("{prefix}:*");
  let keys: Vec<String> = redis::cmd("KEYS")
    .arg(&pattern)
    .query_async(&mut conn)
    .await
    .expect("list load-profile Redis keys");
  if !keys.is_empty() {
    let _removed: i64 = conn.del(&keys).await.expect("delete load-profile Redis keys");
  }
}

#[tokio::test]
async fn search_query_latency_profile_baseline() {
  let pool = PgPool::connect(&test_database_url())
    .await
    .expect("connect test postgres");
  myoxus_infrastructure::migrations::run(&pool)
    .await
    .expect("run migrations");

  let user_id = Uuid::new_v4();
  let workspace_id = Uuid::new_v4();
  let now = Utc::now();

  sqlx::query("INSERT INTO users (id, email, name, status) VALUES ($1, $2, $3, 'active')")
    .bind(user_id)
    .bind(format!("load-search-{user_id}@example.test"))
    .bind("Load Profile Search User")
    .execute(&pool)
    .await
    .expect("seed user");
  sqlx::query("INSERT INTO workspaces (id, owner_user_id, name) VALUES ($1, $2, $3)")
    .bind(workspace_id)
    .bind(user_id)
    .bind("Load Profile Search Workspace")
    .execute(&pool)
    .await
    .expect("seed workspace");

  let topics = [
    "architecture",
    "incident",
    "migration",
    "quarterly",
    "security",
    "telemetry",
    "sentinel",
    "workflow",
    "compliance",
    "capacity",
  ];
  let domains = ["engineering", "operations", "finance", "product", "research"];

  let mut doc_ids = Vec::with_capacity(SEARCH_DOC_COUNT);
  let mut titles = Vec::with_capacity(SEARCH_DOC_COUNT);
  let mut bodies = Vec::with_capacity(SEARCH_DOC_COUNT);
  for idx in 0..SEARCH_DOC_COUNT {
    let topic = topics[idx % topics.len()];
    let domain = domains[(idx / topics.len()) % domains.len()];
    doc_ids.push(Uuid::new_v4());
    titles.push(format!("{topic} {domain} runbook #{idx:04}"));
    bodies.push(format!(
      "Document {idx:04} covers {topic} procedures for {domain} teams, including latency budgets, \
       replication checks, backup verification, and postmortem actions."
    ));
  }

  // Bulk-seed 999 documents via UNNEST and index the final document through
  // `SqlxSearchRepository::upsert_search_doc` so both the production write path
  // and the full 1,000-doc corpus are exercised within a fast CI envelope.
  let bulk_len = SEARCH_DOC_COUNT - 1;
  sqlx::query(
    r#"INSERT INTO docs (id, workspace_id, title, is_workspace_root, created_by, updated_by, meta)
       SELECT d_id, $1, d_title, false, $2, $2, jsonb_build_object('plain_text', d_body)
       FROM UNNEST($3::uuid[], $4::text[], $5::text[]) AS t(d_id, d_title, d_body)"#,
  )
  .bind(workspace_id)
  .bind(user_id)
  .bind(&doc_ids[..bulk_len])
  .bind(&titles[..bulk_len])
  .bind(&bodies[..bulk_len])
  .execute(&pool)
  .await
  .expect("bulk seed docs");

  sqlx::query(
    r#"INSERT INTO search_content
         (workspace_id, doc_id, title, plain_text, workspace_tags, search_vector, updated_at, has_document_fields)
       SELECT $1, d_id, d_title, d_body, '[]'::jsonb,
              to_tsvector('simple', d_title || ' ' || d_body || ' []'),
              $2, false
       FROM UNNEST($3::uuid[], $4::text[], $5::text[]) AS t(d_id, d_title, d_body)"#,
  )
  .bind(workspace_id)
  .bind(now)
  .bind(&doc_ids[..bulk_len])
  .bind(&titles[..bulk_len])
  .bind(&bodies[..bulk_len])
  .execute(&pool)
  .await
  .expect("bulk seed search_content");

  let last_idx = SEARCH_DOC_COUNT - 1;
  sqlx::query(
    "INSERT INTO docs (id, workspace_id, title, is_workspace_root, created_by, updated_by) VALUES ($1, $2, $3, false, $4, $4)",
  )
  .bind(doc_ids[last_idx])
  .bind(workspace_id)
  .bind(&titles[last_idx])
  .bind(user_id)
  .execute(&pool)
  .await
  .expect("seed final doc");

  let repo = SqlxSearchRepository::new(pool.clone());
  repo
    .upsert_search_doc(&SearchDocument {
      workspace_id,
      doc_id: doc_ids[last_idx],
      title: titles[last_idx].clone(),
      plain_text: bodies[last_idx].clone(),
      workspace_tags: Vec::new(),
      search_vector: None,
      updated_at: now,
    })
    .await
    .expect("upsert final search document");

  // Warm the planner/index statistics on the freshly seeded workspace.
  let _warmup = repo
    .search_docs(SearchPageRequest {
      workspace_id,
      query: "architecture engineering".to_string(),
      language: Some("en".to_string()),
      page: PageRequest { limit: 20, offset: 0 },
      sort_by: SearchSortBy::Relevance,
      sort_direction: SortDirection::Desc,
    })
    .await
    .expect("warmup search");

  let mut latencies_ms = Vec::with_capacity(SEARCH_QUERY_COUNT);
  let mut empty_results = 0usize;
  for query_idx in 0..SEARCH_QUERY_COUNT {
    let topic = topics[query_idx % topics.len()];
    let domain = domains[(query_idx / topics.len()) % domains.len()];
    let query = format!("{topic} {domain}");
    let started = Instant::now();
    let hits = repo
      .search_docs(SearchPageRequest {
        workspace_id,
        query,
        language: Some("en".to_string()),
        page: PageRequest { limit: 20, offset: 0 },
        sort_by: SearchSortBy::Relevance,
        sort_direction: SortDirection::Desc,
      })
      .await
      .expect("execute profile search query");
    latencies_ms.push(started.elapsed().as_secs_f64() * 1000.0);
    if hits.is_empty() {
      empty_results += 1;
    }
  }

  cleanup_search_workspace(&pool, workspace_id, user_id).await;
  pool.close().await;

  latencies_ms.sort_by(|a, b| a.total_cmp(b));
  let p50 = percentile_ms(&latencies_ms, 50.0);
  let p95 = percentile_ms(&latencies_ms, 95.0);
  let p99 = percentile_ms(&latencies_ms, 99.0);
  eprintln!(
    "search_query_latency_profile_baseline docs={SEARCH_DOC_COUNT} queries={SEARCH_QUERY_COUNT} \
     p50_ms={p50:.2} p95_ms={p95:.2} p99_ms={p99:.2} budget_p95_ms={SEARCH_P95_BUDGET_MS:.1}"
  );

  assert_eq!(empty_results, 0, "every seeded workspace-scoped query must return hits");
  assert!(
    p95 < SEARCH_P95_BUDGET_MS,
    "search p95 latency {p95:.2} ms exceeded baseline budget {SEARCH_P95_BUDGET_MS:.1} ms (p50={p50:.2} ms, p99={p99:.2} ms)"
  );
}

#[tokio::test]
async fn worker_throughput_profile_baseline() {
  let redis_url = test_redis_url();
  let prefix = format!("load-worker-{}", Uuid::new_v4());
  let queue_name = "load-profile-throughput";
  let queue = Arc::new(RedisQueue::new(&redis_url, &prefix).expect("construct RedisQueue"));
  let concurrency = Arc::new(Semaphore::new(WORKER_MAX_CONCURRENCY));

  // Enqueue 1,000 jobs first so the timed lease-and-complete window measures
  // real concurrent worker dequeue + ack throughput at max_concurrency=64.
  let mut enqueue_handles = Vec::with_capacity(WORKER_JOB_COUNT);
  for seq in 0..WORKER_JOB_COUNT {
    let q = Arc::clone(&queue);
    let permit = Arc::clone(&concurrency)
      .acquire_owned()
      .await
      .expect("acquire enqueue semaphore");
    enqueue_handles.push(tokio::spawn(async move {
      let _permit = permit;
      q.enqueue(queue_name, "load.profile", json!({ "seq": seq }), JobOptions::default())
        .await
        .expect("enqueue profile job");
    }));
  }
  for handle in enqueue_handles {
    handle.await.expect("enqueue task panicked");
  }

  let started = Instant::now();
  let mut worker_handles = Vec::with_capacity(WORKER_JOB_COUNT);
  for _ in 0..WORKER_JOB_COUNT {
    let q = Arc::clone(&queue);
    let permit = Arc::clone(&concurrency)
      .acquire_owned()
      .await
      .expect("acquire worker semaphore");
    worker_handles.push(tokio::spawn(async move {
      let _permit = permit;
      let job = q
        .dequeue(queue_name, 5)
        .await
        .expect("dequeue profile job")
        .expect("expected pending profile job");
      q.ack(
        queue_name,
        &job.id,
        Some(json!({ "ok": true })),
        TerminalRetentionPolicy {
          remove_on_complete: false,
          ..TerminalRetentionPolicy::default()
        },
      )
      .await
      .expect("ack profile job");
    }));
  }
  for handle in worker_handles {
    handle.await.expect("worker task panicked");
  }
  let elapsed = started.elapsed();

  let stats = queue.queue_stats(queue_name).await.expect("read final queue stats");
  delete_redis_prefix(&redis_url, &prefix).await;

  let elapsed_secs = elapsed.as_secs_f64().max(0.001);
  let throughput = (WORKER_JOB_COUNT as f64) / elapsed_secs;
  eprintln!(
    "worker_throughput_profile_baseline jobs={WORKER_JOB_COUNT} max_concurrency={WORKER_MAX_CONCURRENCY} \
     elapsed_ms={} throughput_jobs_per_sec={throughput:.1} min_budget={WORKER_MIN_THROUGHPUT_JOBS_PER_SEC:.1}",
    elapsed.as_millis()
  );

  assert_eq!(stats.completed, WORKER_JOB_COUNT as i64);
  assert_eq!(stats.waiting, 0);
  assert_eq!(stats.active, 0);
  assert!(
    throughput > WORKER_MIN_THROUGHPUT_JOBS_PER_SEC,
    "worker throughput {throughput:.1} jobs/s fell below baseline budget {WORKER_MIN_THROUGHPUT_JOBS_PER_SEC:.1} jobs/s"
  );
}
