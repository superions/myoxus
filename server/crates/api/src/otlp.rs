// SPDX-License-Identifier: AGPL-3.0-or-later
//! Optional OpenTelemetry (OTLP/HTTP) distributed tracing exporter and W3C
//! HTTP trace-context extraction.
//!
//! Export is disabled by default (`tracing.otlp.enabled = false`) and configured
//! strictly via `FileOnly` YAML/ENV settings so `init_tracing` runs before
//! PostgreSQL connects. The HTTP transport reuses [`myoxus_infrastructure::tls::build_http_client`]
//! (`reqwest` + `rustls` + `aws_lc_rs` + startup `additional_ca`) without adding
//! `tonic`, OpenSSL, or a second TLS stack.

use std::time::Duration;

use async_trait::async_trait;
use axum::http::HeaderMap;
use bytes::{Bytes, BytesMut};
use opentelemetry::Context;
use opentelemetry::trace::TracerProvider as _;
use opentelemetry_http::{HeaderExtractor, HttpClient, HttpError, Request, Response, ResponseBodyTooLarge};
use opentelemetry_otlp::{Protocol, SpanExporter, WithExportConfig as _, WithHttpConfig as _};
use opentelemetry_sdk::Resource;
use opentelemetry_sdk::propagation::TraceContextPropagator;
pub use opentelemetry_sdk::trace::SdkTracerProvider;
use opentelemetry_sdk::trace::{Sampler, Tracer};

use crate::config::OtlpTracingConfig;

const OTLP_HTTP_TIMEOUT: Duration = Duration::from_secs(10);
const OTLP_MAX_RESPONSE_BODY_BYTES: usize = 4 * 1024 * 1024;
const OTLP_TRACER_SCOPE: &str = "myoxus-api";

/// [`HttpClient`] implementation delegating OTLP/HTTP requests through the
/// server's shared `rustls` + `aws_lc_rs` + `additional_ca` `reqwest::Client`.
///
/// `opentelemetry_sdk`'s `BatchSpanProcessor` drives export futures from its
/// own dedicated OS thread via `futures_executor::block_on`. Capturing the
/// caller's Tokio [`tokio::runtime::Handle`] and spawning each HTTP request
/// onto it ensures `reqwest` always executes inside an active Tokio reactor.
#[derive(Clone, Debug)]
struct ReqwestOtlpHttpClient {
  client: reqwest::Client,
  runtime: tokio::runtime::Handle,
}

impl ReqwestOtlpHttpClient {
  fn new(additional_ca: Option<&myoxus_infrastructure::tls::ValidatedCaBundle>) -> Result<Self, String> {
    let runtime = tokio::runtime::Handle::try_current()
      .map_err(|_| "OTLP HTTP exporter requires an active Tokio runtime".to_string())?;
    let builder = reqwest::Client::builder().timeout(OTLP_HTTP_TIMEOUT);
    let client = myoxus_infrastructure::tls::build_http_client(builder, additional_ca)?;
    Ok(Self { client, runtime })
  }
}

#[async_trait]
impl HttpClient for ReqwestOtlpHttpClient {
  async fn send_bytes(&self, request: Request<Bytes>) -> Result<Response<Bytes>, HttpError> {
    let client = self.client.clone();
    self
      .runtime
      .spawn(async move {
        let reqwest_request: reqwest::Request = request.try_into()?;
        let mut response = client.execute(reqwest_request).await?;
        let capacity = response
          .content_length()
          .unwrap_or(0)
          .min(OTLP_MAX_RESPONSE_BODY_BYTES as u64) as usize;
        let mut body = BytesMut::with_capacity(capacity);
        let status = response.status();
        let headers = std::mem::take(response.headers_mut());

        while let Some(chunk) = response.chunk().await? {
          if body.len().saturating_add(chunk.len()) > OTLP_MAX_RESPONSE_BODY_BYTES {
            return Err(Box::new(ResponseBodyTooLarge::new()) as HttpError);
          }
          body.extend_from_slice(&chunk);
        }

        let mut http_response = Response::builder().status(status).body(body.freeze())?;
        *http_response.headers_mut() = headers;
        Ok(http_response)
      })
      .await
      .map_err(|error| Box::new(error) as HttpError)?
  }
}

/// Normalize an OTLP/HTTP traces endpoint URL.
///
/// If the operator configured a base collector URL (`http://collector:4318` or
/// `http://collector:4318/`), appends the standard `/v1/traces` signal path.
/// Explicit non-root paths (e.g. `https://ingest.example/otlp/v1/traces`) are
/// preserved verbatim.
pub fn resolve_otlp_traces_endpoint(raw: &str) -> Result<String, String> {
  let trimmed = raw.trim();
  let mut parsed =
    reqwest::Url::parse(trimmed).map_err(|error| format!("tracing.otlp.endpoint is not a valid URL: {error}"))?;
  if !matches!(parsed.scheme(), "http" | "https") {
    return Err(format!(
      "tracing.otlp.endpoint must use http:// or https://, got \"{}\"",
      parsed.scheme()
    ));
  }
  if parsed.host_str().is_none() {
    return Err("tracing.otlp.endpoint must include a host".to_string());
  }
  if !parsed.username().is_empty() || parsed.password().is_some() {
    return Err(
      "tracing.otlp.endpoint must not embed credentials; pass authentication via tracing.otlp.headers".to_string(),
    );
  }
  if parsed.path().is_empty() || parsed.path() == "/" {
    parsed.set_path("/v1/traces");
  }
  Ok(parsed.into())
}

/// Build and register an optional OTLP/HTTP [`SdkTracerProvider`].
///
/// Returns `Ok(None)` immediately when `config.enabled` is `false`, ensuring
/// zero network calls, zero background exporter tasks, and zero OpenTelemetry
/// layer overhead in the default configuration.
pub fn build_otlp_tracer_provider(
  config: &OtlpTracingConfig,
  additional_ca: Option<&myoxus_infrastructure::tls::ValidatedCaBundle>,
) -> Result<Option<SdkTracerProvider>, String> {
  if !config.enabled {
    return Ok(None);
  }

  let protocol = match config.protocol.as_str() {
    "http/protobuf" => Protocol::HttpBinary,
    "http/json" => Protocol::HttpJson,
    other => {
      return Err(format!(
        "tracing.otlp.protocol must be \"http/protobuf\" or \"http/json\", got \"{other}\""
      ));
    }
  };

  let endpoint = resolve_otlp_traces_endpoint(&config.endpoint)?;
  let http_client = ReqwestOtlpHttpClient::new(additional_ca)?;

  let exporter = SpanExporter::builder()
    .with_http()
    .with_http_client(http_client)
    .with_protocol(protocol)
    .with_endpoint(endpoint)
    .with_headers(config.headers.clone())
    .with_timeout(OTLP_HTTP_TIMEOUT)
    .build()
    .map_err(|error| format!("failed to initialize OTLP span exporter: {error}"))?;

  let service_name = config.service_name.trim();
  if service_name.is_empty() {
    return Err("tracing.otlp.service_name must not be empty".to_string());
  }

  let resource = Resource::builder().with_service_name(service_name.to_string()).build();
  let sampler = Sampler::ParentBased(Box::new(Sampler::TraceIdRatioBased(config.sample_ratio)));

  let provider = SdkTracerProvider::builder()
    .with_batch_exporter(exporter)
    .with_resource(resource)
    .with_sampler(sampler)
    .build();

  opentelemetry::global::set_text_map_propagator(TraceContextPropagator::new());
  opentelemetry::global::set_tracer_provider(provider.clone());

  Ok(Some(provider))
}

/// Obtain the scoped OpenTelemetry tracer used by `tracing-opentelemetry`.
pub fn tracer(provider: &SdkTracerProvider) -> Tracer {
  provider.tracer(OTLP_TRACER_SCOPE)
}

/// Extract incoming W3C `traceparent` / `tracestate` context from HTTP headers.
///
/// Only trace-propagation headers are inspected; cookies, authorization headers,
/// and query strings are never read.
pub fn extract_http_parent_context(headers: &HeaderMap) -> Context {
  opentelemetry::global::get_text_map_propagator(|propagator| propagator.extract(&HeaderExtractor(headers)))
}

/// Flush pending OTLP batches and shut down the background exporter cleanly.
pub fn shutdown_tracer_provider(provider: SdkTracerProvider) {
  if let Err(error) = provider.shutdown() {
    tracing::warn!(%error, "OTLP tracer provider shutdown reported an error");
  }
}

#[cfg(test)]
mod tests {
  use std::collections::HashMap;
  use std::sync::{Arc, Mutex};

  use axum::body::Body;
  use axum::extract::State;
  use axum::http::{HeaderMap, Request, StatusCode};
  use axum::routing::{get, post};
  use axum::{Router, middleware};
  use tokio::net::TcpListener;
  use tower::ServiceExt as _;
  use tracing::Instrument as _;
  use tracing::instrument::WithSubscriber as _;
  use tracing_subscriber::layer::SubscriberExt as _;

  use super::*;
  use crate::config::{AppConfig, OtlpTracingConfig};
  use crate::handlers::middleware::logger_middleware;
  use crate::state::ApiState;

  #[test]
  fn disabled_otlp_builds_no_provider_and_performs_no_network_calls() {
    let config = OtlpTracingConfig {
      enabled: false,
      endpoint: "http://127.0.0.1:1/v1/traces".to_string(),
      ..OtlpTracingConfig::default()
    };
    let provider = build_otlp_tracer_provider(&config, None).expect("disabled OTLP config must succeed");
    assert!(provider.is_none());
  }

  #[test]
  fn otlp_config_debug_redacts_headers() {
    let mut headers = HashMap::new();
    headers.insert(
      "Authorization".to_string(),
      "Bearer SUPER_SECRET_OTLP_TOKEN".to_string(),
    );
    let config = OtlpTracingConfig {
      enabled: true,
      endpoint: "https://collector.internal:4318".to_string(),
      headers,
      ..OtlpTracingConfig::default()
    };
    let formatted = format!("{config:?}");
    assert!(
      formatted.contains("[REDACTED (1 entries)]"),
      "Debug representation must show redacted summary: {formatted}"
    );
    assert!(
      !formatted.contains("SUPER_SECRET_OTLP_TOKEN"),
      "Debug representation must never leak OTLP header secrets: {formatted}"
    );
  }

  #[test]
  fn resolve_endpoint_appends_v1_traces_only_for_root_urls() {
    assert_eq!(
      resolve_otlp_traces_endpoint("http://collector:4318").expect("base URL"),
      "http://collector:4318/v1/traces"
    );
    assert_eq!(
      resolve_otlp_traces_endpoint("https://collector.example:4318/").expect("root slash URL"),
      "https://collector.example:4318/v1/traces"
    );
    assert_eq!(
      resolve_otlp_traces_endpoint("https://collector.example/otlp/custom/traces").expect("explicit path URL"),
      "https://collector.example/otlp/custom/traces"
    );
    assert!(resolve_otlp_traces_endpoint("https://user:pass@collector.example:4318").is_err());
    assert!(resolve_otlp_traces_endpoint("ftp://collector.example:4318").is_err());
  }

  #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
  async fn otlp_enabled_exports_correlated_http_worker_and_pdf_spans_to_local_collector() {
    #[derive(Clone, Default)]
    struct CollectorState {
      payloads: Arc<Mutex<Vec<(String, String)>>>,
    }

    async fn ingest_traces(State(collector): State<CollectorState>, headers: HeaderMap, body: Bytes) -> StatusCode {
      let auth_header = headers
        .get("x-otlp-test-auth")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
      let body_text = String::from_utf8(body.to_vec()).expect("OTLP JSON body must be UTF-8");
      collector
        .payloads
        .lock()
        .expect("collector lock")
        .push((auth_header, body_text));
      StatusCode::OK
    }

    let collector_state = CollectorState::default();
    let collector_router = Router::new()
      .route("/v1/traces", post(ingest_traces))
      .with_state(collector_state.clone());
    let listener = TcpListener::bind("127.0.0.1:0")
      .await
      .expect("bind local OTLP collector");
    let collector_addr = listener.local_addr().expect("collector local addr");
    let collector_task = tokio::spawn(async move {
      let _ = axum::serve(listener, collector_router).await;
    });

    let mut headers = HashMap::new();
    headers.insert("x-otlp-test-auth".to_string(), "myoxus-otlp-test-token".to_string());
    let config = OtlpTracingConfig {
      enabled: true,
      endpoint: format!("http://{collector_addr}"),
      protocol: "http/json".to_string(),
      sample_ratio: 1.0,
      service_name: "myoxus-otlp-test".to_string(),
      headers,
    };

    let provider = build_otlp_tracer_provider(&config, None)
      .expect("build OTLP provider")
      .expect("enabled OTLP provider");
    let otel_layer = tracing_opentelemetry::layer().with_tracer(tracer(&provider));
    let dispatch = tracing::Dispatch::new(tracing_subscriber::registry().with(otel_layer));

    let incoming_trace_id = "4bf92f3577b34da6a3ce929d0e0e4736";
    let incoming_parent_span_id = "00f067aa0ba902b7";
    let traceparent = format!("00-{incoming_trace_id}-{incoming_parent_span_id}-01");

    let captured_carrier: Arc<Mutex<Option<std::collections::BTreeMap<String, String>>>> = Arc::new(Mutex::new(None));
    let captured_for_handler = captured_carrier.clone();

    let api_state = Arc::new(ApiState::new(AppConfig::load().expect("load test config")));
    let app = Router::new()
      .route(
        "/api/otlp-test-export",
        get(move || {
          let captured = captured_for_handler.clone();
          async move {
            let carrier = myoxus_worker::trace_context::capture_current_trace_context();
            *captured.lock().expect("carrier lock") = carrier;
            StatusCode::ACCEPTED
          }
        }),
      )
      .layer(middleware::from_fn_with_state(api_state, logger_middleware))
      .layer(middleware::from_fn(crate::request_id::attach_request_id));

    let response = app
      .oneshot(
        Request::builder()
          .uri("/api/otlp-test-export?token=SECRET_QUERY_SENTINEL")
          .header("traceparent", &traceparent)
          .header("authorization", "Bearer SECRET_BEARER_SENTINEL")
          .header("cookie", "myoxus_session=SECRET_COOKIE_SENTINEL")
          .body(Body::empty())
          .expect("build HTTP request"),
      )
      .with_subscriber(dispatch.clone())
      .await
      .expect("HTTP request execution");
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    let expected_request_id = response
      .headers()
      .get("x-request-id")
      .expect("x-request-id header")
      .to_str()
      .expect("utf-8 request_id")
      .to_string();

    let job_trace_context = captured_carrier
      .lock()
      .expect("carrier lock")
      .clone()
      .expect("HTTP request span must inject W3C trace_context for queued job");
    assert!(
      job_trace_context
        .get("traceparent")
        .is_some_and(|value| value.contains(incoming_trace_id)),
      "captured job trace_context must carry incoming trace_id: {job_trace_context:?}"
    );

    // Simulate asynchronous worker dequeue in an unrelated task with no parent
    // tracing span on the stack: only `job.trace_context` bridges the boundary.
    async move {
      let worker_span = tracing::info_span!(
        "worker.job",
        queue = "pdf-export",
        job_id = "42",
        job_name = "pdf-export",
        attempt = 1i32
      );
      myoxus_worker::trace_context::attach_job_parent_context(&worker_span, Some(&job_trace_context));
      async move {
        let compiler_span = tracing::info_span!(
          "pdf.compiler.run",
          max_pages = 500usize,
          timeout_secs = 120u64,
          max_memory_mb = 512u32
        );
        async move {
          tracing::debug!("simulated pdf compiler invocation");
        }
        .instrument(compiler_span)
        .await;
      }
      .instrument(worker_span)
      .await;
    }
    .with_subscriber(dispatch)
    .await;

    // `SdkTracerProvider::shutdown()` performs synchronous flush of the batch
    // exporter to our local collector before returning.
    tokio::task::spawn_blocking(move || provider.shutdown())
      .await
      .expect("shutdown join")
      .expect("OTLP provider shutdown must succeed");

    collector_task.abort();

    let received = collector_state.payloads.lock().expect("collector lock").clone();
    assert!(
      !received.is_empty(),
      "local OTLP collector must receive at least one exported trace batch"
    );

    let mut all_spans = Vec::new();
    let mut service_name_seen = false;
    let mut combined_body = String::new();
    for (auth_header, body) in &received {
      assert_eq!(
        auth_header, "myoxus-otlp-test-token",
        "OTLP export requests must include configured headers"
      );
      combined_body.push_str(body);
      let json: serde_json::Value = serde_json::from_str(body).expect("valid OTLP JSON payload");
      for resource_span in json["resourceSpans"].as_array().expect("resourceSpans array") {
        if let Some(attrs) = resource_span["resource"]["attributes"].as_array() {
          for attr in attrs {
            if attr["key"] == "service.name" && attr["value"]["stringValue"] == "myoxus-otlp-test" {
              service_name_seen = true;
            }
          }
        }
        for scope_span in resource_span["scopeSpans"].as_array().expect("scopeSpans array") {
          for span in scope_span["spans"].as_array().expect("spans array") {
            all_spans.push(span.clone());
          }
        }
      }
    }

    assert!(service_name_seen, "OTLP resource must advertise service.name");
    for forbidden in [
      "SECRET_QUERY_SENTINEL",
      "SECRET_BEARER_SENTINEL",
      "SECRET_COOKIE_SENTINEL",
    ] {
      assert!(
        !combined_body.contains(forbidden),
        "exported OTLP spans must never include credential sentinel {forbidden}"
      );
    }

    let find_span = |name: &str| {
      all_spans
        .iter()
        .find(|span| span["name"].as_str() == Some(name))
        .unwrap_or_else(|| panic!("expected span `{name}` in exported OTLP payload: {all_spans:?}"))
        .clone()
    };

    let http_span = find_span("request");
    let worker_span = find_span("worker.job");
    let pdf_span = find_span("pdf.compiler.run");

    assert_eq!(http_span["traceId"].as_str(), Some(incoming_trace_id));
    assert_eq!(worker_span["traceId"].as_str(), Some(incoming_trace_id));
    assert_eq!(pdf_span["traceId"].as_str(), Some(incoming_trace_id));

    assert_eq!(http_span["parentSpanId"].as_str(), Some(incoming_parent_span_id));
    assert_eq!(worker_span["parentSpanId"].as_str(), http_span["spanId"].as_str());
    assert_eq!(pdf_span["parentSpanId"].as_str(), worker_span["spanId"].as_str());

    let request_id_attr = http_span["attributes"]
      .as_array()
      .expect("request span attributes")
      .iter()
      .find(|attr| attr["key"] == "request_id")
      .and_then(|attr| attr["value"]["stringValue"].as_str());
    assert_eq!(
      request_id_attr,
      Some(expected_request_id.as_str()),
      "HTTP request span must correlate with x-request-id"
    );
  }
}
