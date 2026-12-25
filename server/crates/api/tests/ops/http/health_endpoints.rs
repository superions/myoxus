//! Integration tests for health, readiness, and liveness endpoints.
use axum::{body::Body, http::Request};
use http_body_util::BodyExt;
use myoxus_api::{build_router_for_integration_tests as build_router, config::AppConfig, state::ApiState};
use serde_json::Value;
use tower::ServiceExt;

fn test_state() -> ApiState {
  let mut config = AppConfig::load().expect("config");
  config.metrics.enabled = true;
  let state = ApiState::new(config);
  state.set_ready(true);
  state
}

#[tokio::test]
async fn partial_state_is_not_ready() {
  let state = ApiState::new(AppConfig::load().expect("config"));
  let app = build_router(state);
  let response = app
    .oneshot(
      Request::builder()
        .uri("/ready")
        .body(Body::empty())
        .expect("HTTP request failed"),
    )
    .await
    .expect("HTTP request failed");

  assert_eq!(response.status(), 503);
  let body = response.into_body().collect().await.expect("collect body").to_bytes();
  let payload: Value = serde_json::from_slice(&body).expect("JSON parse");
  assert_eq!(payload["status"], "not ready");
}

#[tokio::test]
async fn health_ready_live_and_metrics_are_exposed() {
  let app = build_router(test_state());

  let health = app
    .clone()
    .oneshot(
      Request::builder()
        .uri("/health")
        .body(Body::empty())
        .expect("HTTP request failed"),
    )
    .await
    .expect("HTTP request failed");
  assert_eq!(health.status(), 200);
  let health_body = health.into_body().collect().await.expect("collect body").to_bytes();
  let health_payload: Value = serde_json::from_slice(&health_body).expect("JSON parse");
  assert_eq!(health_payload["status"], "ok");
  assert!(health_payload["checks"].is_array());

  let ready = app
    .clone()
    .oneshot(
      Request::builder()
        .uri("/ready")
        .body(Body::empty())
        .expect("HTTP request failed"),
    )
    .await
    .expect("HTTP request failed");
  assert_eq!(ready.status(), 200);
  let ready_body = ready.into_body().collect().await.expect("collect body").to_bytes();
  let ready_payload: Value = serde_json::from_slice(&ready_body).expect("JSON parse");
  assert_eq!(ready_payload["status"], "ready");
  assert!(ready_payload["checks"].is_array());

  let live = app
    .clone()
    .oneshot(
      Request::builder()
        .uri("/live")
        .body(Body::empty())
        .expect("HTTP request failed"),
    )
    .await
    .expect("HTTP request failed");
  assert_eq!(live.status(), 200);
  let live_body = live.into_body().collect().await.expect("collect body").to_bytes();
  let live_payload: Value = serde_json::from_slice(&live_body).expect("JSON parse");
  assert_eq!(live_payload["status"], "live");
  assert!(
    live_payload["checks"]
      .as_array()
      .expect("expected JSON field")
      .is_empty()
  );

  let metrics = app
    .oneshot(
      Request::builder()
        .uri("/metrics")
        .body(Body::empty())
        .expect("HTTP request failed"),
    )
    .await
    .expect("HTTP request failed");
  assert_eq!(metrics.status(), 200);
  let body = metrics.into_body().collect().await.expect("collect body").to_bytes();
  let payload = String::from_utf8(body.to_vec()).expect("JSON parse");
  assert!(payload.contains("requests_total"));

  // `metrics.enabled` controls business-event recording. It must never hide
  // the process-health exporter used by infrastructure monitoring.
  let mut disabled_config = AppConfig::load().expect("config");
  disabled_config.metrics.enabled = false;
  let disabled_metrics = build_router(ApiState::new(disabled_config))
    .oneshot(
      Request::builder()
        .uri("/metrics/prometheus")
        .body(Body::empty())
        .expect("HTTP request failed"),
    )
    .await
    .expect("HTTP request failed");
  assert_eq!(disabled_metrics.status(), 200);
  let disabled_body = disabled_metrics
    .into_body()
    .collect()
    .await
    .expect("collect body")
    .to_bytes();
  let disabled_payload = String::from_utf8(disabled_body.to_vec()).expect("Prometheus text");
  assert!(disabled_payload.contains("myoxus_requests_total"));
}

/// /health returns uptime_seconds as a non-negative integer.
#[tokio::test]
async fn health_contains_uptime_seconds() {
  let app = build_router(test_state());
  let resp = app
    .oneshot(
      Request::builder()
        .uri("/health")
        .body(Body::empty())
        .expect("HTTP request failed"),
    )
    .await
    .expect("HTTP request failed");
  let body = resp.into_body().collect().await.expect("collect body").to_bytes();
  let json: Value = serde_json::from_slice(&body).expect("JSON parse");
  assert!(json["uptime_seconds"].as_u64().is_some());
}

/// /ready status field is "ready" (distinct from /health "ok").
#[tokio::test]
async fn ready_status_differs_from_health() {
  let app = build_router(test_state());
  let h = app
    .clone()
    .oneshot(
      Request::builder()
        .uri("/health")
        .body(Body::empty())
        .expect("HTTP request failed"),
    )
    .await
    .expect("HTTP request failed");
  let h_body = h.into_body().collect().await.expect("collect body").to_bytes();
  let h_json: Value = serde_json::from_slice(&h_body).expect("JSON parse");
  let r = app
    .oneshot(
      Request::builder()
        .uri("/ready")
        .body(Body::empty())
        .expect("HTTP request failed"),
    )
    .await
    .expect("HTTP request failed");
  let r_body = r.into_body().collect().await.expect("collect body").to_bytes();
  let r_json: Value = serde_json::from_slice(&r_body).expect("JSON parse");
  assert_eq!(h_json["status"], "ok");
  assert_eq!(r_json["status"], "ready");
}

/// /metrics returns JSON with all expected top-level fields.
#[tokio::test]
async fn metrics_json_shape() {
  let app = build_router(test_state());
  let resp = app
    .oneshot(
      Request::builder()
        .uri("/metrics")
        .body(Body::empty())
        .expect("HTTP request failed"),
    )
    .await
    .expect("HTTP request failed");
  assert_eq!(resp.status(), 200);
  let body = resp.into_body().collect().await.expect("collect body").to_bytes();
  let json: Value = serde_json::from_slice(&body).expect("JSON parse");
  assert!(
    json["process_uptime_seconds"].as_u64().is_some(),
    "process_uptime_seconds must be present as u64, got: {}",
    json["process_uptime_seconds"]
  );
  assert!(
    json["requests_total"].as_u64().is_some(),
    "requests_total must be present as u64, got: {}",
    json["requests_total"]
  );
  assert!(
    json["requests_error_total"].as_u64().is_some(),
    "requests_error_total must be present as u64, got: {}",
    json["requests_error_total"]
  );
  assert!(
    json["request_error_rate"].as_f64().is_some_and(|v| v >= 0.0),
    "request_error_rate must be a non-negative f64, got: {}",
    json["request_error_rate"]
  );
  assert!(
    json["request_throughput_rps"].as_f64().is_some_and(|v| v >= 0.0),
    "request_throughput_rps must be a non-negative f64, got: {}",
    json["request_throughput_rps"]
  );
  assert!(
    json["request_latency_avg_ms"].as_f64().is_some_and(|v| v >= 0.0),
    "request_latency_avg_ms must be a non-negative f64, got: {}",
    json["request_latency_avg_ms"]
  );
  assert!(
    json["request_latency_max_ms"].as_f64().is_some_and(|v| v >= 0.0),
    "request_latency_max_ms must be a non-negative f64, got: {}",
    json["request_latency_max_ms"]
  );
  assert!(json["worker_queues"].is_array(), "worker_queues must be an array");
}

mod live_readiness_tests {
  use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
  };
  use std::time::Duration;

  use async_trait::async_trait;
  use axum::{body::Body, http::Request};
  use bytes::Bytes;
  use http_body_util::BodyExt;
  use myoxus_api::{
    build_router_for_integration_tests as build_router,
    config::AppConfig,
    startup_checks::StartupCheckCategory,
    state::{ApiState, StartupCheckSnapshot},
  };
  use myoxus_application::ports::{
    BlobReadResponse, BlobStoragePort, BlobWriteRequest, MultipartCompleteRequest, MultipartCreateRequest,
    MultipartCreateResponse, MultipartPartUrlRequest, MultipartPartUrlResponse, PortError, PortResult, RedisPort,
  };
  use serde_json::Value;
  use tower::ServiceExt;

  struct ToggleRedisPort {
    healthy: Arc<AtomicBool>,
    ping_count: Arc<AtomicUsize>,
    delay: Duration,
  }

  impl ToggleRedisPort {
    fn new(healthy: Arc<AtomicBool>, ping_count: Arc<AtomicUsize>, delay: Duration) -> Self {
      Self {
        healthy,
        ping_count,
        delay,
      }
    }
  }

  #[async_trait]
  impl RedisPort for ToggleRedisPort {
    async fn get_string(&self, _key: &str) -> PortResult<Option<String>> {
      Ok(None)
    }

    async fn set_string(&self, _key: &str, _value: &str, _ttl_seconds: Option<u64>) -> PortResult<()> {
      Ok(())
    }

    async fn delete_key(&self, _key: &str) -> PortResult<()> {
      Ok(())
    }

    async fn ping(&self) -> PortResult<()> {
      if !self.delay.is_zero() {
        tokio::time::sleep(self.delay).await;
      }
      self.ping_count.fetch_add(1, Ordering::SeqCst);
      if self.healthy.load(Ordering::SeqCst) {
        Ok(())
      } else {
        Err(PortError::Transport("simulated redis role outage".to_string()))
      }
    }
  }

  struct ToggleStoragePort {
    healthy: Arc<AtomicBool>,
  }

  #[async_trait]
  impl BlobStoragePort for ToggleStoragePort {
    async fn write_blob(&self, _req: BlobWriteRequest) -> PortResult<()> {
      Ok(())
    }
    async fn read_blob(&self, _key: &str) -> PortResult<BlobReadResponse> {
      Err(PortError::NotFound("unused".to_string()))
    }
    async fn delete_blob(&self, _key: &str) -> PortResult<()> {
      Ok(())
    }
    async fn probe_readiness(&self) -> PortResult<()> {
      if self.healthy.load(Ordering::SeqCst) {
        Ok(())
      } else {
        Err(PortError::Transport("simulated storage outage".to_string()))
      }
    }
    async fn put_avatar(&self, _key: &str, _data: Bytes, _content_type: &str) -> PortResult<String> {
      Err(PortError::InvalidInput("unused".to_string()))
    }
    async fn get_avatar(&self, _key: &str) -> PortResult<BlobReadResponse> {
      Err(PortError::NotFound("unused".to_string()))
    }
    async fn delete_avatar(&self, _key: &str) -> PortResult<()> {
      Ok(())
    }
    async fn create_multipart_upload(&self, _req: MultipartCreateRequest) -> PortResult<MultipartCreateResponse> {
      Err(PortError::InvalidInput("unused".to_string()))
    }
    async fn create_multipart_part_url(&self, _req: MultipartPartUrlRequest) -> PortResult<MultipartPartUrlResponse> {
      Err(PortError::InvalidInput("unused".to_string()))
    }
    async fn complete_multipart_upload(&self, _req: MultipartCompleteRequest) -> PortResult<()> {
      Err(PortError::InvalidInput("unused".to_string()))
    }
    async fn abort_multipart_upload(&self, _upload_id: uuid::Uuid) -> PortResult<()> {
      Err(PortError::InvalidInput("unused".to_string()))
    }
  }

  async fn get_json(app: &axum::Router, uri: &str) -> (u16, Value) {
    let resp = app
      .clone()
      .oneshot(
        Request::builder()
          .uri(uri)
          .body(Body::empty())
          .expect("build probe request"),
      )
      .await
      .expect("execute probe request");
    let status = resp.status().as_u16();
    let body = resp.into_body().collect().await.expect("collect body").to_bytes();
    let json: Value = serde_json::from_slice(&body).expect("parse probe json");
    (status, json)
  }

  #[tokio::test]
  async fn ready_reflects_live_redis_and_storage_outages_and_recovery_and_immediate_drain() {
    let session_healthy = Arc::new(AtomicBool::new(true));
    let lock_healthy = Arc::new(AtomicBool::new(true));
    let storage_healthy = Arc::new(AtomicBool::new(true));
    let session_pings = Arc::new(AtomicUsize::new(0));
    let lock_pings = Arc::new(AtomicUsize::new(0));

    let mut config = AppConfig::load().expect("config");
    config.metrics.enabled = true;
    let state = ApiState::new(config)
      .with_redis_port(Arc::new(ToggleRedisPort::new(
        session_healthy.clone(),
        session_pings.clone(),
        Duration::ZERO,
      )))
      .with_lock_redis(Arc::new(ToggleRedisPort::new(
        lock_healthy.clone(),
        lock_pings.clone(),
        Duration::ZERO,
      )))
      .with_storage(Arc::new(ToggleStoragePort {
        healthy: storage_healthy.clone(),
      }));
    state
      .set_startup_checks(vec![StartupCheckSnapshot {
        name: "additional_ca_trust".to_string(),
        status: "pass".to_string(),
        category: StartupCheckCategory::Config,
        code: "tls_bootstrap_loaded".to_string(),
        detail: r#"{"source":null,"source_key":null,"additional_ca_count":0,"legacy_git_ca_count":0,"snapshot_id":"library-public-roots","restart_required":true}"#.to_string(),
        checked_at: chrono::Utc::now(),
      }])
      .await;
    state.set_ready(true);
    let draining = state.draining_handle();
    let state_for_cache = state.clone();
    let app = build_router(state);

    // 1. Healthy baseline preserves immutable `additional_ca_trust` on `/ready`
    //    (used by Admin Security behind Nginx) without polluting Prometheus gauges.
    let (status, body) = get_json(&app, "/ready").await;
    assert_eq!(status, 200);
    assert_eq!(body["status"], "ready");
    assert!(
      body["checks"]
        .as_array()
        .expect("checks array")
        .iter()
        .any(|c| c["name"] == "additional_ca_trust" && c["code"] == "tls_bootstrap_loaded"),
      "expected additional_ca_trust startup snapshot on /ready: {body}"
    );
    let prom_resp = app
      .clone()
      .oneshot(
        Request::builder()
          .uri("/metrics/prometheus")
          .body(Body::empty())
          .expect("build prometheus request"),
      )
      .await
      .expect("execute prometheus request");
    assert_eq!(prom_resp.status(), 200);
    let prom_body = String::from_utf8(
      prom_resp
        .into_body()
        .collect()
        .await
        .expect("collect prometheus body")
        .to_bytes()
        .to_vec(),
    )
    .expect("utf8 prometheus body");
    assert!(
      prom_body.contains("myoxus_readiness_dependency_up{dependency=\"redis_session\"} 1"),
      "expected live dependency gauge in prometheus output"
    );
    assert!(
      !prom_body.contains("dependency=\"additional_ca_trust\""),
      "additional_ca_trust must not pollute live readiness dependency gauges: {prom_body}"
    );

    // 2. Mandatory Redis session drop -> 503, then recovery -> 200.
    session_healthy.store(false, Ordering::SeqCst);
    state_for_cache.invalidate_readiness_cache().await;
    let (status, body) = get_json(&app, "/ready").await;
    assert_eq!(status, 503);
    assert_eq!(body["status"], "not ready");
    assert!(
      body["checks"]
        .as_array()
        .expect("checks array")
        .iter()
        .any(|c| c["name"] == "redis_session" && c["status"] == "fail"),
      "expected failing redis_session check: {body}"
    );
    session_healthy.store(true, Ordering::SeqCst);
    state_for_cache.invalidate_readiness_cache().await;
    let (status, _) = get_json(&app, "/ready").await;
    assert_eq!(status, 200);

    // 3. Mandatory Redis lock drop -> 503, then recovery -> 200.
    lock_healthy.store(false, Ordering::SeqCst);
    state_for_cache.invalidate_readiness_cache().await;
    let (status, body) = get_json(&app, "/ready").await;
    assert_eq!(status, 503);
    assert!(
      body["checks"]
        .as_array()
        .expect("checks array")
        .iter()
        .any(|c| c["name"] == "redis_lock" && c["status"] == "fail"),
      "expected failing redis_lock check: {body}"
    );
    lock_healthy.store(true, Ordering::SeqCst);
    state_for_cache.invalidate_readiness_cache().await;
    let (status, _) = get_json(&app, "/ready").await;
    assert_eq!(status, 200);

    // 4. Storage drop -> 503, then recovery -> 200.
    storage_healthy.store(false, Ordering::SeqCst);
    state_for_cache.invalidate_readiness_cache().await;
    let (status, body) = get_json(&app, "/ready").await;
    assert_eq!(status, 503);
    assert!(
      body["checks"]
        .as_array()
        .expect("checks array")
        .iter()
        .any(|c| c["name"] == "storage" && c["status"] == "fail"),
      "expected failing storage check: {body}"
    );
    storage_healthy.store(true, Ordering::SeqCst);
    state_for_cache.invalidate_readiness_cache().await;
    let (status, _) = get_json(&app, "/ready").await;
    assert_eq!(status, 200);

    // 5. Immediate drain signaling bypasses the warm 3s cache while /live stays 200.
    draining.store(true, Ordering::SeqCst);
    let (ready_status, ready_body) = get_json(&app, "/ready").await;
    assert_eq!(ready_status, 503);
    assert_eq!(ready_body["status"], "not ready");
    assert_eq!(ready_body["checks"].as_array().expect("checks array").len(), 1);
    assert_eq!(ready_body["checks"][0]["code"], "process_draining");

    let (live_status, live_body) = get_json(&app, "/live").await;
    assert_eq!(live_status, 200);
    assert_eq!(live_body["status"], "live");
  }

  #[tokio::test]
  async fn ready_coalesces_concurrent_scrapes_within_cache_ttl() {
    let healthy = Arc::new(AtomicBool::new(true));
    let session_pings = Arc::new(AtomicUsize::new(0));
    let lock_pings = Arc::new(AtomicUsize::new(0));

    let state = ApiState::new(AppConfig::load().expect("config"))
      .with_redis_port(Arc::new(ToggleRedisPort::new(
        healthy.clone(),
        session_pings.clone(),
        Duration::from_millis(40),
      )))
      .with_lock_redis(Arc::new(ToggleRedisPort::new(
        healthy.clone(),
        lock_pings.clone(),
        Duration::from_millis(40),
      )));
    state.set_ready(true);
    let app = build_router(state);

    let futs = (0..16).map(|_| get_json(&app, "/ready"));
    let results = futures_util::future::join_all(futs).await;
    for (status, body) in results {
      assert_eq!(status, 200);
      assert_eq!(body["status"], "ready");
    }
    assert_eq!(
      session_pings.load(Ordering::SeqCst),
      1,
      "concurrent /ready scrapes must coalesce into one single-flight probe"
    );
    assert_eq!(
      lock_pings.load(Ordering::SeqCst),
      1,
      "concurrent /ready scrapes must coalesce lock pings"
    );
  }

  #[tokio::test]
  async fn ready_detects_postgres_outage_post_startup_and_recovers() {
    let db_url = std::env::var("TEST_DATABASE_URL")
      .unwrap_or_else(|_| "postgres://myoxus_test:myoxus_test@localhost:5434/myoxus_test".to_string());
    let pool = sqlx::postgres::PgPoolOptions::new()
      .max_connections(2)
      .connect(&db_url)
      .await
      .expect("connect test postgres for live readiness probe");

    let state = ApiState::new(AppConfig::load().expect("config")).with_metrics_pool(pool.clone());
    state.set_ready(true);
    let state_handle = state.clone();
    let app = build_router(state);

    let (status, body) = get_json(&app, "/ready").await;
    assert_eq!(status, 200);
    assert!(
      body["checks"]
        .as_array()
        .expect("checks array")
        .iter()
        .any(|c| c["name"] == "database" && c["status"] == "pass"),
      "expected passing database check: {body}"
    );

    // Simulate PostgreSQL connection pool loss post-startup.
    pool.close().await;
    state_handle.invalidate_readiness_cache().await;
    let (status, body) = get_json(&app, "/ready").await;
    assert_eq!(status, 503);
    assert_eq!(body["status"], "not ready");
    assert!(
      body["checks"]
        .as_array()
        .expect("checks array")
        .iter()
        .any(|c| c["name"] == "database" && c["status"] == "fail" && c["code"] == "db_connectivity_failed"),
      "expected failing database check after pool close: {body}"
    );

    // Verify recovery against a healthy PostgreSQL pool.
    let recovered_pool = sqlx::postgres::PgPoolOptions::new()
      .max_connections(2)
      .connect(&db_url)
      .await
      .expect("reconnect test postgres");
    let recovered_state = ApiState::new(AppConfig::load().expect("config")).with_metrics_pool(recovered_pool.clone());
    recovered_state.set_ready(true);
    let recovered_app = build_router(recovered_state);
    let (status, body) = get_json(&recovered_app, "/ready").await;
    assert_eq!(status, 200);
    assert_eq!(body["status"], "ready");
    recovered_pool.close().await;
  }
}
