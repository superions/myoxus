// SPDX-License-Identifier: AGPL-3.0-or-later
//! Existing Redis queue adapter and thin [`myoxus_worker::RedisConnectionFactory`]
//! bridge shared by API and CLI composition.

use std::sync::Arc;

use myoxus_infrastructure::tls::redis::RedisConnector;

/// Thin newtype bridging `myoxus_infrastructure`'s centralized [`RedisConnector`]
/// to `myoxus_worker`'s narrow [`myoxus_worker::RedisConnectionFactory`] trait
/// without introducing a `myoxus-infrastructure` dependency in `myoxus-worker`.
pub struct ConnectorRedisConnectionFactory(pub Arc<RedisConnector>);

#[async_trait::async_trait]
impl myoxus_worker::RedisConnectionFactory for ConnectorRedisConnectionFactory {
  async fn command_connection(&self) -> redis::RedisResult<redis::aio::ConnectionManager> {
    self.0.command_connection().await
  }

  async fn on_command_error(&self, error: &redis::RedisError) {
    self.0.notify_connection_error(error).await;
  }

  async fn verify_primary_role(&self, conn: &mut redis::aio::ConnectionManager) -> redis::RedisResult<()> {
    self.0.verify_primary_role(conn).await
  }
}

/// Construct a [`myoxus_worker::RedisQueue`] backed by a centralized
/// [`RedisConnector`] (direct single-endpoint or Sentinel HA).
pub fn queue_from_connector(connector: Arc<RedisConnector>, prefix: impl Into<String>) -> myoxus_worker::RedisQueue {
  myoxus_worker::RedisQueue::from_connection_factory(Arc::new(ConnectorRedisConnectionFactory(connector)), prefix)
}

pub struct RedisQueueAdapter {
  pub queue: myoxus_worker::RedisQueue,
}

#[async_trait::async_trait]
impl myoxus_application::worker::WorkQueuePort for RedisQueueAdapter {
  async fn add_job(
    &self,
    queue: &str,
    job_name: &str,
    data: serde_json::Value,
    max_attempts: Option<u32>,
    delay_ms: Option<i64>,
  ) -> myoxus_application::auth::AuthResult<String> {
    let opts = myoxus_worker::job::JobOptions {
      delay_ms,
      max_attempts: max_attempts.unwrap_or(3) as i32,
      ..Default::default()
    };
    self
      .queue
      .enqueue(queue, job_name, data, opts)
      .await
      .map_err(|error| myoxus_application::auth::AuthError::Storage(error.to_string()))
  }
}
