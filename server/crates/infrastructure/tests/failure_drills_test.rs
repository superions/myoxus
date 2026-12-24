// SPDX-License-Identifier: AGPL-3.0-or-later
//! Deterministic operational failure drills (`docs/test/server/failure-drills.md`).
//!
//! Owned by `server.operations.integration` and executed against the isolated
//! test PostgreSQL + Valkey stack. Every drill cleans up its own Redis keys,
//! temporary directories, and database connections before returning.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use myoxus_application::ports::{BlobStoragePort, BlobWriteRequest, PortError, RedisPort};
use myoxus_application::worker::WorkerQueuePolicy;
use myoxus_infrastructure::redis::RedisAdapter;
use myoxus_infrastructure::redis_lease::RedisLease;
use myoxus_infrastructure::storage::StorageAdapter;
use myoxus_infrastructure::tls::redis::{RedisConnector, RedisEndpoint};
use myoxus_worker::{JobOptions, QueueStats, RedisQueue, TerminalRetentionPolicy};
use redis::AsyncCommands;
use serde_json::json;
use sqlx::postgres::PgPoolOptions;
use uuid::Uuid;

fn test_redis_url() -> String {
  std::env::var("TEST_REDIS_URL").unwrap_or_else(|_| "redis://localhost:6380".to_string())
}

fn test_database_url() -> String {
  std::env::var("TEST_DATABASE_URL")
    .or_else(|_| std::env::var("DATABASE_URL"))
    .unwrap_or_else(|_| "postgres://myoxus_test:myoxus_test@localhost:5434/myoxus_test".to_string())
}

/// Queue backlog snapshot combining live [`QueueStats`] with the configured
/// [`WorkerQueuePolicy`] backpressure threshold.
#[derive(Debug, Clone, PartialEq, Eq)]
struct WorkerQueueSnapshot {
  queue: String,
  waiting: i64,
  active: i64,
  delayed: i64,
  backpressure: bool,
}

impl WorkerQueueSnapshot {
  fn from_stats(stats: &QueueStats, policy: &WorkerQueuePolicy) -> Self {
    let pending = stats.waiting.saturating_add(stats.delayed);
    Self {
      queue: stats.queue.clone(),
      waiting: stats.waiting,
      active: stats.active,
      delayed: stats.delayed,
      backpressure: pending >= policy.backpressure_pending_threshold,
    }
  }
}

async fn delete_redis_prefix(redis_url: &str, prefix: &str) {
  let connector =
    RedisConnector::new(RedisEndpoint::Direct(redis_url.to_string()), None).expect("build cleanup RedisConnector");
  let mut conn = connector
    .command_connection()
    .await
    .expect("connect Redis for drill cleanup");
  let pattern = format!("{prefix}:*");
  let keys: Vec<String> = redis::cmd("KEYS")
    .arg(&pattern)
    .query_async(&mut conn)
    .await
    .expect("list drill Redis keys for cleanup");
  if !keys.is_empty() {
    let _removed: i64 = conn.del(&keys).await.expect("delete drill Redis keys");
  }
}

#[tokio::test]
async fn drill_queue_stau_reports_backpressure() {
  let redis_url = test_redis_url();
  let prefix = format!("drill-stau-{}", Uuid::new_v4());
  let queue_name = "drill-backpressure";
  let queue = RedisQueue::new(&redis_url, &prefix).expect("construct RedisQueue");
  let policy = WorkerQueuePolicy {
    max_concurrency: 8,
    lease_seconds: 15,
    backpressure_pending_threshold: 25,
  };

  for idx in 0..30 {
    queue
      .enqueue(
        queue_name,
        "drill.backlog",
        json!({ "seq": idx }),
        JobOptions::default(),
      )
      .await
      .expect("enqueue backlog job");
  }

  let stats_under_load = queue
    .queue_stats(queue_name)
    .await
    .expect("read queue stats under backlog");
  let snapshot_under_load = WorkerQueueSnapshot::from_stats(&stats_under_load, &policy);

  let _emptied = queue.empty_queue(queue_name).await.expect("drain backlog queue");
  let stats_after_drain = queue
    .queue_stats(queue_name)
    .await
    .expect("read queue stats after drain");
  let snapshot_after_drain = WorkerQueueSnapshot::from_stats(&stats_after_drain, &policy);

  delete_redis_prefix(&redis_url, &prefix).await;

  assert_eq!(snapshot_under_load.queue, queue_name);
  assert_eq!(snapshot_under_load.waiting, 30);
  assert!(
    snapshot_under_load.backpressure,
    "backlog of {} jobs must trigger backpressure at threshold {}",
    snapshot_under_load.waiting, policy.backpressure_pending_threshold
  );
  assert!(
    stats_under_load.oldest_pending_age_seconds >= 0.0,
    "oldest pending lag must be non-negative"
  );
  assert_eq!(snapshot_after_drain.waiting, 0);
  assert!(
    !snapshot_after_drain.backpressure,
    "drained queue must clear backpressure"
  );
}

#[tokio::test]
async fn drill_deadlock_like_lease_recovers_after_timeout() {
  let redis_url = test_redis_url();
  let run_id = Uuid::new_v4();

  // 1. Distributed Redis lease: a stuck/dropped worker whose key expires after
  // TTL allows a second worker to claim exclusive ownership without manual repair.
  let lease_prefix = format!("drill-lease-{run_id}");
  let redis: Arc<dyn RedisPort> =
    Arc::new(RedisAdapter::new(&redis_url, &lease_prefix).expect("construct RedisAdapter"));
  let lease_key = "critical-section";
  let acquired = redis
    .setnx_string(lease_key, "stalled-worker-a", Some(1))
    .await
    .expect("worker A acquires raw TTL lease");
  assert!(acquired, "worker A must acquire initial lease");

  let contended = RedisLease::acquire(Arc::clone(&redis), lease_key.to_string(), 5)
    .await
    .expect("worker B checks contended lease");
  assert!(
    contended.is_none(),
    "worker B must not claim lease while worker A still holds it"
  );

  // Wait past the 1s TTL so the stalled lease expires naturally.
  tokio::time::sleep(Duration::from_millis(1_250)).await;

  let recovered_lease = RedisLease::acquire(Arc::clone(&redis), lease_key.to_string(), 5)
    .await
    .expect("worker B acquires lease after timeout")
    .expect("worker B must claim expired lease");
  assert!(recovered_lease.is_owned());
  drop(recovered_lease);
  tokio::time::sleep(Duration::from_millis(50)).await;
  delete_redis_prefix(&redis_url, &lease_prefix).await;

  // 2. Worker queue stalled-job lease recovery: worker A dequeues a job and
  // stops heartbeating; stall detector + atomic recovery re-queue it so worker B
  // claims and completes the same job.
  let queue_prefix = format!("drill-stalled-job-{run_id}");
  let queue_name = "drill-recovery";
  let queue = RedisQueue::new(&redis_url, &queue_prefix).expect("construct RedisQueue");
  let job_id = queue
    .enqueue(
      queue_name,
      "drill.recover",
      json!({ "token": run_id.to_string() }),
      JobOptions {
        max_attempts: 3,
        ..JobOptions::default()
      },
    )
    .await
    .expect("enqueue recoverable job");

  let worker_a_job = queue
    .dequeue(queue_name, 1)
    .await
    .expect("worker A dequeue")
    .expect("worker A must receive enqueued job");
  assert_eq!(worker_a_job.id, job_id);

  // Worker A stalls past the short stall threshold without sending heartbeats.
  tokio::time::sleep(Duration::from_millis(150)).await;
  let stalled_ids = queue.check_stalled(queue_name, 50).await.expect("detect stalled jobs");
  assert_eq!(
    stalled_ids,
    vec![job_id.clone()],
    "stalled active job must be detected after stall timeout"
  );

  queue
    .recover_stalled_job(queue_name, &job_id, TerminalRetentionPolicy::default())
    .await
    .expect("recover stalled job back to wait list");

  let worker_b_job = queue
    .dequeue(queue_name, 1)
    .await
    .expect("worker B dequeue")
    .expect("worker B must claim recovered job");
  assert_eq!(worker_b_job.id, job_id);
  queue
    .ack(
      queue_name,
      &worker_b_job.id,
      Some(json!({ "recovered": true })),
      TerminalRetentionPolicy {
        remove_on_complete: false,
        ..TerminalRetentionPolicy::default()
      },
    )
    .await
    .expect("worker B ack recovered job");

  let final_stats = queue.queue_stats(queue_name).await.expect("final queue stats");
  delete_redis_prefix(&redis_url, &queue_prefix).await;

  assert_eq!(final_stats.active, 0);
  assert_eq!(final_stats.waiting, 0);
  assert_eq!(final_stats.completed, 1);
}

#[tokio::test]
async fn drill_storage_down_path_returns_transport_error() {
  let tmp = tempfile::tempdir().expect("create tempdir");
  // Place a regular file where the storage root directory is expected so both
  // root and unprivileged users deterministically hit an OS transport error
  // (`ENOTDIR`) when attempting to write or probe beneath it.
  let blocked_root = tmp.path().join("blocked-root-file");
  std::fs::write(&blocked_root, b"not-a-directory").expect("create regular blocker file");

  let adapter = StorageAdapter::new_fs(blocked_root.to_str().expect("utf8 path"))
    .expect("StorageAdapter::new_fs initializes operator lazily");

  let write_err = adapter
    .write_blob(BlobWriteRequest {
      key: "workspace/drill-outage.bin".to_string(),
      content_type: Some("application/octet-stream".to_string()),
      body: Bytes::from_static(b"must-fail-closed"),
    })
    .await
    .expect_err("write to unavailable storage root must fail");

  assert!(
    matches!(write_err, PortError::Transport(_)),
    "expected PortError::Transport on unavailable storage target, got: {write_err:?}"
  );

  let probe_err = adapter
    .probe_readiness()
    .await
    .expect_err("readiness probe against unavailable storage target must fail");
  assert!(
    matches!(probe_err, PortError::Transport(_)),
    "expected PortError::Transport from probe_readiness on unavailable target, got: {probe_err:?}"
  );
}

#[tokio::test]
async fn drill_live_readiness_dependency_outage_recovers() {
  // 1. PostgreSQL readiness probe: healthy -> closed pool fails -> fresh pool recovers.
  let db_url = test_database_url();
  let pool = PgPoolOptions::new()
    .max_connections(2)
    .connect(&db_url)
    .await
    .expect("connect test postgres");
  let ping: i64 = sqlx::query_scalar("SELECT 1::bigint")
    .fetch_one(&pool)
    .await
    .expect("initial postgres readiness ping");
  assert_eq!(ping, 1);

  pool.close().await;
  assert!(
    sqlx::query_scalar::<_, i64>("SELECT 1::bigint")
      .fetch_one(&pool)
      .await
      .is_err(),
    "closed postgres pool must fail readiness probe"
  );

  let recovered_pool = PgPoolOptions::new()
    .max_connections(2)
    .connect(&db_url)
    .await
    .expect("reconnect test postgres");
  let recovered_ping: i64 = sqlx::query_scalar("SELECT 1::bigint")
    .fetch_one(&recovered_pool)
    .await
    .expect("recovered postgres readiness ping");
  assert_eq!(recovered_ping, 1);
  recovered_pool.close().await;

  // 2. Valkey readiness probe: unreachable endpoint fails -> live Valkey succeeds.
  let down_redis = RedisAdapter::new("redis://127.0.0.1:1", "drill-down").expect("build down RedisAdapter");
  assert!(
    down_redis.ping().await.is_err(),
    "unreachable Redis endpoint must fail readiness ping"
  );
  let live_redis = RedisAdapter::new(&test_redis_url(), "drill-live").expect("build live RedisAdapter");
  live_redis
    .ping()
    .await
    .expect("live test Valkey must pass readiness ping");

  // 3. Storage readiness probe: healthy directory -> removed directory fails -> restored recovers.
  let tmp = tempfile::tempdir().expect("create tempdir");
  let storage_root = tmp.path().join("storage-root");
  std::fs::create_dir_all(&storage_root).expect("create storage root");
  let storage = StorageAdapter::new_fs(storage_root.to_str().expect("utf8 path")).expect("create Fs StorageAdapter");

  storage
    .probe_readiness()
    .await
    .expect("initial storage readiness probe must pass");

  std::fs::remove_dir_all(&storage_root).expect("remove storage root to simulate unmount/outage");
  assert!(
    storage.probe_readiness().await.is_err(),
    "missing storage root must fail readiness probe"
  );

  std::fs::create_dir_all(&storage_root).expect("restore storage root");
  storage
    .probe_readiness()
    .await
    .expect("restored storage root must pass readiness probe");
}
