//! Health, readiness, liveness, and server-info endpoint handlers.
//!
//! These handlers implement the Kubernetes-style probe protocol:
//!
//! - `GET /health` — always returns 200 with current uptime and stored
//!   startup-check snapshots (even when the server is not yet fully ready).
//! - `GET /ready` — returns 200 after startup completes, while not draining,
//!   and while cached live probes (`3s` TTL, `2s` per-dependency timeout) pass
//!   across PostgreSQL, mandatory Redis roles (`session`, `queue`, `lock`),
//!   and non-destructive storage reachability; 503 otherwise. Also preserves
//!   the immutable `additional_ca_trust` startup snapshot for Admin TLS
//!   inspection (Nginx owns `/health` for gateway liveness).
//! - `GET /live` — minimal liveness probe; returns 200 as long as the process
//!   is alive.  Does not consult startup checks or live dependencies.
//! - `GET /info` — server version, flavor, and initialisation state used by
//!   the web client to drive the initial-setup wizard.

use axum::{
  extract::State,
  http::StatusCode,
  response::{IntoResponse, Json},
};
use serde::Serialize;
use tracing::{debug, instrument, trace};

use myoxus_contracts::client_compatibility::ClientCompatibility;

use crate::state::ApiState;
use crate::state::StartupCheckSnapshot;

/// Myoxus server version reported by public runtime metadata endpoints.
///
/// Keep this derived from the crate metadata so `/info`, GraphQL and MCP cannot
/// drift from the version declared by the server workspace.
pub(crate) const MYOXUS_SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Response body returned by `GET /health`.
#[derive(Debug, Serialize)]
pub(crate) struct HealthResponse {
  /// Always `"ok"` — the process is alive.
  status: &'static str,
  /// Seconds since the server process started.
  uptime_seconds: u64,
  /// Latest startup check snapshots (database, Redis, storage, etc.).
  checks: Vec<StartupCheckSnapshot>,
}

/// Response body returned by `GET /ready` and `GET /live`.
#[derive(Debug, Serialize)]
pub(crate) struct ReadyResponse {
  /// `"ready"` when startup completed, not draining, and live dependency probes
  /// pass; `"not ready"` otherwise. For `/live` always `"live"`.
  pub(crate) status: &'static str,
  /// Readiness check entries (live probes plus the immutable `additional_ca_trust`
  /// startup snapshot when running, or startup checks prior to readiness);
  /// empty for `/live`.
  pub(crate) checks: Vec<StartupCheckSnapshot>,
}

/// Response body returned by `GET /info`.
#[derive(Debug, Serialize)]
pub(crate) struct InfoResponse {
  /// Myoxus server version string (e.g. `"x.y.z"`).
  version: &'static str,
  /// Server implementation identifier (always `"myoxus-rust"`).
  flavor: &'static str,
  /// Human-readable server description.
  description: &'static str,
  /// Public base URL as configured.
  base_url: String,
  /// Server name.
  name: String,
  /// `true` when at least one user account exists (setup wizard is done).
  initialized: bool,
  /// Non-blocking Server ↔ Desktop version compatibility floors.
  #[serde(rename = "clientCompatibility")]
  client_compatibility: ClientCompatibility,
}

/// `GET /health` — always returns 200 with uptime and startup-check results.
#[instrument(skip_all, level = "debug")]
pub(crate) async fn health(State(state): State<ApiState>) -> impl IntoResponse {
  trace!("health endpoint requested");
  let checks = state.startup_checks().await;
  Json(HealthResponse {
    status: "ok",
    uptime_seconds: state.uptime_seconds(),
    checks,
  })
}

/// `GET /ready` — returns 200 when startup completed, the process is not
/// draining, and live cached dependency probes (`3s` TTL, `2s` per-dependency
/// timeout) pass across PostgreSQL, mandatory Redis roles (`session`, `queue`,
/// `lock`), and non-destructive storage reachability; 503 otherwise.
///
/// Kubernetes and load-balancer readiness probes should point here.
#[instrument(skip_all, level = "debug")]
pub(crate) async fn ready(State(state): State<ApiState>) -> impl IntoResponse {
  trace!("ready endpoint requested");
  let mut snapshot = crate::startup_checks::evaluate_live_readiness(&state).await;
  // Preserve the immutable `additional_ca_trust` startup snapshot on `/ready`
  // because Nginx reserves `/health` for gateway liveness and Admin Security
  // reads the loaded CA trust snapshot from `/ready`. Keep `evaluate_live_readiness`
  // purely live-dependency-only so Prometheus dependency gauges stay clean.
  if state.is_ready()
    && !state.is_draining()
    && !snapshot.checks.iter().any(|check| check.name == "additional_ca_trust")
    && let Some(ca_trust_check) = state
      .startup_checks()
      .await
      .into_iter()
      .find(|check| check.name == "additional_ca_trust")
  {
    snapshot.checks.push(ca_trust_check);
  }
  let (code, status) = if snapshot.ready {
    (StatusCode::OK, "ready")
  } else {
    (StatusCode::SERVICE_UNAVAILABLE, "not ready")
  };
  (
    code,
    Json(ReadyResponse {
      status,
      checks: snapshot.checks,
    }),
  )
}

/// `GET /live` — minimal liveness probe; always returns 200 while the process
/// is running.  Does not check database or Redis connectivity.
#[instrument(skip_all, level = "debug")]
pub(crate) async fn live() -> impl IntoResponse {
  trace!("live endpoint requested");
  Json(ReadyResponse {
    status: "live",
    checks: Vec::new(),
  })
}

/// `GET /info` — returns server version, flavor, and whether initial setup is complete.
///
/// The web client uses the `initialized` field to decide whether to show the
/// first-run admin-account-creation wizard.
#[instrument(skip_all)]
pub(crate) async fn info_handler(State(state): State<ApiState>) -> impl IntoResponse {
  debug!("handling info request");
  let count = state.admin().count_users(None).await.unwrap_or(0);
  Json(InfoResponse {
    version: MYOXUS_SERVER_VERSION,
    flavor: "myoxus-rust",
    description: "Myoxus Server (Rust)",
    base_url: state.config.server.origin.clone(),
    name: "Myoxus Server".to_string(),
    initialized: count > 0,
    client_compatibility: ClientCompatibility::current(),
  })
}
