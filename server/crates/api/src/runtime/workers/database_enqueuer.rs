// SPDX-License-Identifier: AGPL-3.0-or-later
//! Redis-backed `DatabaseJobEnqueuer` implementation for API runtime workers.

// ─── Database Job Enqueuer (P-DB-25) ───────────────────────────────────────

/// P-DB-25: bridge between the Database services' queue-agnostic
/// `DatabaseJobEnqueuer` port and the concrete Redis-backed queue.
/// The application layer never depends on the worker crate, so this
/// adapter is the only place that knows how to build a `JobOptions`
/// from the typed `delay_ms` value.
pub struct RedisDatabaseJobEnqueuer {
  pub queue: myoxus_worker::RedisQueue,
}

impl RedisDatabaseJobEnqueuer {
  pub fn new(queue: myoxus_worker::RedisQueue) -> Self {
    Self { queue }
  }
}

#[async_trait::async_trait]
impl myoxus_application::database::DatabaseJobEnqueuer for RedisDatabaseJobEnqueuer {
  async fn enqueue(
    &self,
    queue: &str,
    job_name: &str,
    data: serde_json::Value,
    delay_ms: i64,
  ) -> Result<String, String> {
    use myoxus_worker::job::JobOptions;
    let opts = JobOptions {
      delay_ms: Some(delay_ms),
      max_attempts: 3,
      ..Default::default()
    };
    self
      .queue
      .enqueue(queue, job_name, data, opts)
      .await
      .map_err(|error| error.to_string())
  }
}
