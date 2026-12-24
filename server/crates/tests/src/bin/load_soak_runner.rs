// SPDX-License-Identifier: AGPL-3.0-or-later
//! Reproducible end-to-end load & soak harness (`V1P2-23` .. `V1P2-26`).
//!
//! Extends [`sync_load_memory_probe`] into a full-stack runner exercising:
//! 1. 10,000+ document workspace search (`searchDocs`) and paginated listing
//!    (`workspace.docs`, `workspace.recentlyUpdatedDocs`);
//! 2. Concurrent multi-user Yjs WebSocket editing (`space:join`,
//!    `space:load-doc`, `space:push-doc-update`, `space:broadcast-doc-updates`)
//!    with periodic disconnect/reconnect waves;
//! 3. Server-backed Database view queries (`databaseView`, `databaseRows`,
//!    `databaseSearch`) and periodic concurrent Typst PDF export bursts
//!    (`exportPdf` -> `pdfExportJob` -> `/api/pdf-export/{id}/download`);
//! 4. Continuous RSS/VmHWM memory, CPU, `/ready`, and Prometheus `/metrics`
//!    sampling across host PIDs and Docker containers with linear RSS-slope
//!    leak detection.

use std::collections::BTreeMap;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use clap::Parser;
use futures_util::{SinkExt, StreamExt};
use jiff::Timestamp;
use myoxus_tests::sync_incident_fixture::SyncIncidentFixture;
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::sync::Mutex;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use uuid::Uuid;
use yrs::{Any, Array, Doc, Map, ReadTxn, Transact};

const SEED_CHUNK_SIZE: usize = 2_500;
const TOPICS: [&str; 10] = [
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
const DOMAINS: [&str; 5] = ["engineering", "operations", "finance", "product", "research"];

#[derive(Debug, Parser)]
#[command(
  name = "load_soak_runner",
  about = "Reproducible end-to-end load & soak harness for Myoxus server profiles"
)]
struct Args {
  /// Target API base URL(s), repeatable for multi-instance round-robin.
  #[arg(long = "base-url", default_values_t = vec!["http://127.0.0.1:3001".to_string()])]
  base_urls: Vec<String>,

  /// PostgreSQL URL for fast 10,000+ document bulk seeding and clean teardown.
  #[arg(long)]
  database_url: Option<String>,

  /// Existing user account email for `/api/auth/sign-in`.
  #[arg(long, default_value = "admin@myoxus.dev")]
  email: String,

  /// Existing user account password for `/api/auth/sign-in`.
  #[arg(long, default_value = "admin123")]
  password: String,

  /// Active workload duration in seconds.
  #[arg(long, default_value_t = 30)]
  duration_seconds: u64,

  /// Number of documents seeded into the isolated benchmark workspace.
  #[arg(long, default_value_t = 10_000)]
  doc_count: usize,

  /// Number of seeded Database rows for Database view query traffic.
  #[arg(long, default_value_t = 60)]
  db_row_count: usize,

  /// Concurrent HTTP search & paginated doc-listing worker tasks.
  #[arg(long, default_value_t = 2)]
  search_workers: usize,

  /// Concurrent WebSocket collaborative Yjs editing peers.
  #[arg(long, default_value_t = 4)]
  ws_peers: usize,

  /// Milliseconds between collaborative Yjs edits per WebSocket peer.
  #[arg(long, default_value_t = 500)]
  ws_edit_interval_ms: u64,

  /// Seconds between WebSocket disconnect/reconnect waves per peer.
  #[arg(long, default_value_t = 90)]
  ws_reconnect_seconds: u64,

  /// Concurrent Database view query worker tasks.
  #[arg(long, default_value_t = 1)]
  db_workers: usize,

  /// Seconds between concurrent Typst PDF export bursts (`0` disables PDF bursts).
  #[arg(long, default_value_t = 45)]
  pdf_burst_interval_seconds: u64,

  /// Concurrent Typst PDF exports launched per burst.
  #[arg(long, default_value_t = 2)]
  pdf_burst_size: usize,

  /// Delay in milliseconds between requests within each HTTP/DB worker loop.
  #[arg(long, default_value_t = 100)]
  request_pause_ms: u64,

  /// Interval in seconds between RSS/VmHWM/CPU/Prometheus samples.
  #[arg(long, default_value_t = 5)]
  sample_interval_seconds: u64,

  /// Host PID(s) to sample via `/proc/<pid>/status` (`VmRSS`/`VmHWM`).
  #[arg(long = "server-pid")]
  server_pids: Vec<u32>,

  /// Docker container name(s) to sample (`docker inspect` PID `/proc` + `docker stats`).
  #[arg(long = "docker-container")]
  docker_containers: Vec<String>,

  /// Keep the seeded benchmark workspace after exit instead of deleting it.
  #[arg(long, default_value_t = false)]
  no_cleanup: bool,

  /// Skip WebSocket collaborative editing workload.
  #[arg(long, default_value_t = false)]
  skip_ws: bool,

  /// Skip Database view query workload.
  #[arg(long, default_value_t = false)]
  skip_db: bool,

  /// Skip Typst PDF export burst workload.
  #[arg(long, default_value_t = false)]
  skip_pdf: bool,

  /// Emit a machine-readable JSON summary at the end of stdout.
  #[arg(long, default_value_t = false)]
  json_summary: bool,
}

#[derive(Default)]
struct LatencyRecorder {
  samples_ms: Mutex<Vec<f64>>,
  ok_count: AtomicU64,
  err_count: AtomicU64,
  extra_count: AtomicU64,
}

impl LatencyRecorder {
  async fn record_ok(&self, elapsed: Duration) {
    self.ok_count.fetch_add(1, Ordering::Relaxed);
    let mut guard = self.samples_ms.lock().await;
    // Cap in-memory vector during multi-hour soaks by reservoir-style thin sampling
    // above 120,000 samples while keeping exact counters.
    let ms = elapsed.as_secs_f64() * 1000.0;
    if guard.len() < 120_000 {
      guard.push(ms);
    } else {
      let total = self.ok_count.load(Ordering::Relaxed) as usize;
      let slot = total % guard.len();
      guard[slot] = ms;
    }
  }

  fn record_err(&self) {
    self.err_count.fetch_add(1, Ordering::Relaxed);
  }

  fn record_extra(&self, delta: u64) {
    self.extra_count.fetch_add(delta, Ordering::Relaxed);
  }

  async fn summarize(&self, duration_secs: f64) -> OpSummary {
    let mut values = self.samples_ms.lock().await.clone();
    values.sort_by(|a, b| a.total_cmp(b));
    let ok = self.ok_count.load(Ordering::Relaxed);
    let errors = self.err_count.load(Ordering::Relaxed);
    let extra = self.extra_count.load(Ordering::Relaxed);
    let mean_ms = if values.is_empty() {
      0.0
    } else {
      values.iter().sum::<f64>() / (values.len() as f64)
    };
    OpSummary {
      ok,
      errors,
      extra,
      ops_per_sec: (ok as f64) / duration_secs.max(0.001),
      p50_ms: percentile(&values, 50.0),
      p95_ms: percentile(&values, 95.0),
      p99_ms: percentile(&values, 99.0),
      max_ms: values.last().copied().unwrap_or(0.0),
      mean_ms,
    }
  }
}

#[derive(Debug, Clone, Serialize)]
struct OpSummary {
  ok: u64,
  errors: u64,
  extra: u64,
  ops_per_sec: f64,
  p50_ms: f64,
  p95_ms: f64,
  p99_ms: f64,
  max_ms: f64,
  mean_ms: f64,
}

#[derive(Debug, Clone, Serialize)]
struct MemoryPoint {
  elapsed_secs: f64,
  rss_mib: f64,
  vmhwm_mib: Option<f64>,
  docker_mem_mib: Option<f64>,
  cpu_percent: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
struct TargetMemorySummary {
  target: String,
  samples: usize,
  idle_rss_mib: f64,
  peak_rss_mib: f64,
  peak_vmhwm_mib: Option<f64>,
  peak_docker_mem_mib: Option<f64>,
  final_rss_mib: f64,
  second_half_slope_mib_per_hour: f64,
  max_cpu_percent: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
struct MetricsSummary {
  ready_checks_ok: u64,
  ready_checks_failed: u64,
  max_queue_lag_seconds: f64,
  max_db_pool_connections: f64,
  max_ws_connections: f64,
  in_process_yjs_probe_ms: f64,
  in_process_yjs_peak_rss_mib: f64,
}

#[derive(Debug, Clone, Serialize)]
struct HarnessSummary {
  started_at: String,
  finished_at: String,
  duration_seconds: f64,
  base_urls: Vec<String>,
  seeded_docs: usize,
  seeded_db_rows: usize,
  operations: BTreeMap<String, OpSummary>,
  memory: Vec<TargetMemorySummary>,
  metrics: MetricsSummary,
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
  if sorted.is_empty() {
    return 0.0;
  }
  let rank = ((p / 100.0) * (sorted.len() as f64)).ceil() as usize;
  let idx = rank.saturating_sub(1).min(sorted.len() - 1);
  sorted[idx]
}

fn linear_slope_mib_per_hour(points: &[MemoryPoint]) -> f64 {
  if points.len() < 4 {
    return 0.0;
  }
  let half = &points[points.len() / 2..];
  let n = half.len() as f64;
  let mean_x = half.iter().map(|p| p.elapsed_secs).sum::<f64>() / n;
  let mean_y = half.iter().map(|p| p.rss_mib).sum::<f64>() / n;
  let mut num = 0.0;
  let mut den = 0.0;
  for p in half {
    let dx = p.elapsed_secs - mean_x;
    num += dx * (p.rss_mib - mean_y);
    den += dx * dx;
  }
  if den <= f64::EPSILON { 0.0 } else { (num / den) * 3600.0 }
}

fn read_proc_status_kib(pid: Option<u32>, field: &str) -> Option<u64> {
  let path = match pid {
    Some(pid) => format!("/proc/{pid}/status"),
    None => "/proc/self/status".to_string(),
  };
  let status = match std::fs::read_to_string(path) {
    Ok(text) => text,
    Err(_) => return None,
  };
  let raw = status.lines().find_map(|line| line.strip_prefix(field))?.trim();
  let kib = raw.strip_suffix(" kB")?.trim();
  match kib.parse() {
    Ok(val) => Some(val),
    Err(_) => None,
  }
}

fn docker_container_pid(container: &str) -> Option<u32> {
  let output = match Command::new("docker")
    .args(["inspect", "--format", "{{.State.Pid}}", container])
    .output()
  {
    Ok(out) => out,
    Err(_) => return None,
  };
  if !output.status.success() {
    return None;
  }
  let pid: u32 = match String::from_utf8_lossy(&output.stdout).trim().parse() {
    Ok(pid) => pid,
    Err(_) => return None,
  };
  (pid > 0).then_some(pid)
}

fn parse_size_mib(raw: &str) -> Option<f64> {
  let trimmed = raw.trim();
  let (num_str, factor) = if let Some(v) = trimmed.strip_suffix("GiB") {
    (v, 1024.0)
  } else if let Some(v) = trimmed.strip_suffix("MiB") {
    (v, 1.0)
  } else if let Some(v) = trimmed.strip_suffix("KiB") {
    (v, 1.0 / 1024.0)
  } else if let Some(v) = trimmed.strip_suffix("GB") {
    (v, 1000.0 * 1000.0 / (1024.0 * 1024.0))
  } else if let Some(v) = trimmed.strip_suffix("MB") {
    (v, 1000.0 / 1024.0)
  } else if let Some(v) = trimmed.strip_suffix("kB") {
    (v, 1.0 / 1024.0)
  } else if let Some(v) = trimmed.strip_suffix('B') {
    (v, 1.0 / (1024.0 * 1024.0))
  } else {
    return None;
  };
  match num_str.trim().parse::<f64>() {
    Ok(n) => Some(n * factor),
    Err(_) => None,
  }
}

fn docker_stats_snapshot(containers: &[String]) -> BTreeMap<String, (Option<f64>, Option<f64>)> {
  let mut out = BTreeMap::new();
  if containers.is_empty() {
    return out;
  }
  let mut cmd = Command::new("docker");
  cmd.args([
    "stats",
    "--no-stream",
    "--format",
    "{{.Name}}|{{.MemUsage}}|{{.CPUPerc}}",
  ]);
  for c in containers {
    cmd.arg(c);
  }
  let Ok(output) = cmd.output() else {
    return out;
  };
  if !output.status.success() {
    return out;
  }
  for line in String::from_utf8_lossy(&output.stdout).lines() {
    let parts: Vec<&str> = line.split('|').collect();
    if parts.len() != 3 {
      continue;
    }
    let name = parts[0].trim().to_string();
    let mem_used = parts[1].split('/').next().and_then(parse_size_mib);
    let cpu = match parts[2].trim().trim_end_matches('%').parse::<f64>() {
      Ok(val) => Some(val),
      Err(_) => None,
    };
    out.insert(name, (mem_used, cpu));
  }
  out
}

fn sample_memory_targets(
  elapsed_secs: f64,
  server_pids: &[u32],
  docker_containers: &[String],
  history: &mut BTreeMap<String, Vec<MemoryPoint>>,
) {
  if let Some(rss_kib) = read_proc_status_kib(None, "VmRSS:") {
    let vmhwm_mib = read_proc_status_kib(None, "VmHWM:").map(|k| (k as f64) / 1024.0);
    history.entry("runner:self".to_string()).or_default().push(MemoryPoint {
      elapsed_secs,
      rss_mib: (rss_kib as f64) / 1024.0,
      vmhwm_mib,
      docker_mem_mib: None,
      cpu_percent: None,
    });
  }
  for &pid in server_pids {
    if let Some(rss_kib) = read_proc_status_kib(Some(pid), "VmRSS:") {
      let vmhwm_mib = read_proc_status_kib(Some(pid), "VmHWM:").map(|k| (k as f64) / 1024.0);
      history.entry(format!("pid:{pid}")).or_default().push(MemoryPoint {
        elapsed_secs,
        rss_mib: (rss_kib as f64) / 1024.0,
        vmhwm_mib,
        docker_mem_mib: None,
        cpu_percent: None,
      });
    }
  }
  let stats = docker_stats_snapshot(docker_containers);
  for container in docker_containers {
    let pid = docker_container_pid(container);
    let proc_rss = pid
      .and_then(|p| read_proc_status_kib(Some(p), "VmRSS:"))
      .map(|k| (k as f64) / 1024.0);
    let proc_hwm = pid
      .and_then(|p| read_proc_status_kib(Some(p), "VmHWM:"))
      .map(|k| (k as f64) / 1024.0);
    let (docker_mem, cpu_percent) = stats.get(container).copied().unwrap_or((None, None));
    let rss_mib = proc_rss.or(docker_mem).unwrap_or(0.0);
    history
      .entry(format!("docker:{container}"))
      .or_default()
      .push(MemoryPoint {
        elapsed_secs,
        rss_mib,
        vmhwm_mib: proc_hwm,
        docker_mem_mib: docker_mem,
        cpu_percent,
      });
  }
}

fn parse_prometheus_max(metrics_text: &str, metric_prefix: &str) -> Option<f64> {
  let mut max_val: Option<f64> = None;
  for line in metrics_text.lines() {
    if line.starts_with('#') || !line.starts_with(metric_prefix) {
      continue;
    }
    let Some(val_str) = line.split_whitespace().last() else {
      continue;
    };
    if let Ok(val) = val_str.parse::<f64>()
      && val.is_finite()
    {
      max_val = Some(match max_val {
        Some(prev) => prev.max(val),
        None => val,
      });
    }
  }
  max_val
}

async fn sign_in(client: &reqwest::Client, base_url: &str, email: &str, password: &str) -> Result<String, String> {
  let url = format!("{}/api/auth/sign-in", base_url.trim_end_matches('/'));
  let response = client
    .post(&url)
    .json(&json!({ "email": email, "password": password }))
    .send()
    .await
    .map_err(|e| format!("sign-in request to {url} failed: {e}"))?;
  let status = response.status();
  let cookies: Vec<String> = response
    .headers()
    .get_all(reqwest::header::SET_COOKIE)
    .iter()
    .filter_map(|v| match v.to_str() {
      Ok(text) => Some(text),
      Err(_) => None,
    })
    .filter_map(|raw| raw.split(';').next())
    .map(str::to_string)
    .collect();
  if !status.is_success() {
    let body = response.text().await.unwrap_or_default();
    return Err(format!("sign-in to {url} returned HTTP {status}: {body}"));
  }
  if cookies.is_empty() {
    return Err(format!("sign-in to {url} returned no Set-Cookie headers"));
  }
  Ok(cookies.join("; "))
}

async fn graphql_call(
  client: &reqwest::Client,
  base_url: &str,
  cookie: &str,
  query: &str,
  variables: Value,
) -> Result<Value, String> {
  let url = format!("{}/graphql", base_url.trim_end_matches('/'));
  let response = client
    .post(&url)
    .header(reqwest::header::COOKIE, cookie)
    .json(&json!({ "query": query, "variables": variables }))
    .send()
    .await
    .map_err(|e| format!("GraphQL transport error ({url}): {e}"))?;
  let status = response.status();
  let body: Value = response
    .json()
    .await
    .map_err(|e| format!("GraphQL JSON decode error ({url}, HTTP {status}): {e}"))?;
  if !status.is_success() {
    return Err(format!("GraphQL HTTP {status} on {url}: {body}"));
  }
  if let Some(errors) = body.get("errors").and_then(Value::as_array)
    && !errors.is_empty()
  {
    return Err(format!("GraphQL errors on {url}: {}", Value::Array(errors.clone())));
  }
  body
    .get("data")
    .cloned()
    .ok_or_else(|| format!("GraphQL response missing data on {url}: {body}"))
}

fn build_rich_pdf_page_yjs(title: &str, paragraphs: &[String]) -> Vec<u8> {
  let doc = Doc::new();
  let blocks = doc.get_or_insert_map("blocks");
  let mut txn = doc.transact_mut();

  blocks.insert(&mut txn, "page-1", yrs::MapPrelim::default());
  let page_map = match blocks.get(&txn, "page-1") {
    Some(yrs::Out::YMap(m)) => m,
    _ => panic!("page-1 missing"),
  };
  page_map.insert(&mut txn, "sys:flavour", "myoxus:page");
  page_map.insert(&mut txn, "sys:children", yrs::ArrayPrelim::default());
  page_map.insert(&mut txn, "prop:title", yrs::TextPrelim::new(title));
  let children = match page_map.get(&txn, "sys:children") {
    Some(yrs::Out::YArray(a)) => a,
    _ => panic!("sys:children missing"),
  };

  for (idx, paragraph) in paragraphs.iter().enumerate() {
    let id = format!("p-{idx}");
    children.push_back(&mut txn, Any::String(id.clone().into()));
    blocks.insert(&mut txn, id.as_str(), yrs::MapPrelim::default());
    let bmap = match blocks.get(&txn, id.as_str()) {
      Some(yrs::Out::YMap(m)) => m,
      _ => panic!("paragraph block missing"),
    };
    bmap.insert(&mut txn, "sys:flavour", "myoxus:paragraph");
    bmap.insert(&mut txn, "sys:children", yrs::ArrayPrelim::default());
    bmap.insert(&mut txn, "prop:text", yrs::TextPrelim::new(paragraph.as_str()));
  }

  drop(txn);
  doc.transact().encode_state_as_update_v1(&yrs::StateVector::default())
}

fn encode_peer_collab_edit_yjs(peer_doc: &Doc, peer_idx: usize, seq: u64) -> Vec<u8> {
  let before = peer_doc.transact().state_vector();
  let map = peer_doc.get_or_insert_map("bench_collab");
  let mut txn = peer_doc.transact_mut();
  map.insert(
    &mut txn,
    format!("p{peer_idx}_s{}", seq % 64),
    format!("peer-{peer_idx}-edit-{seq}"),
  );
  drop(txn);
  peer_doc.transact().encode_state_as_update_v1(&before)
}

fn http_to_ws_socketio_url(base_url: &str) -> Result<String, String> {
  let trimmed = base_url.trim_end_matches('/');
  let ws_base = if let Some(rest) = trimmed.strip_prefix("http://") {
    format!("ws://{rest}")
  } else if let Some(rest) = trimmed.strip_prefix("https://") {
    format!("wss://{rest}")
  } else {
    return Err(format!("unsupported base URL scheme: {base_url}"));
  };
  Ok(format!("{ws_base}/socket.io/?EIO=4&transport=websocket"))
}

struct SocketIoPeer {
  ws: tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
  next_ack_id: u64,
  broadcasts_received: u64,
}

impl SocketIoPeer {
  async fn connect(base_url: &str, cookie: &str) -> Result<Self, String> {
    let url = http_to_ws_socketio_url(base_url)?;
    let mut request = url
      .into_client_request()
      .map_err(|e| format!("build WS request failed: {e}"))?;
    request.headers_mut().insert(
      http::header::COOKIE,
      http::HeaderValue::from_str(cookie).map_err(|e| format!("invalid Cookie header: {e}"))?,
    );
    let (mut ws, _resp) = tokio::time::timeout(Duration::from_secs(10), tokio_tungstenite::connect_async(request))
      .await
      .map_err(|_| "WS connect timed out".to_string())?
      .map_err(|e| format!("WS connect error: {e}"))?;

    // Expect Engine.IO open packet (`0{...}`).
    let open_msg = tokio::time::timeout(Duration::from_secs(10), ws.next())
      .await
      .map_err(|_| "Engine.IO open timed out".to_string())?
      .ok_or_else(|| "WS closed before Engine.IO open".to_string())?
      .map_err(|e| format!("WS read open failed: {e}"))?;
    let open_text = open_msg.into_text().map_err(|e| format!("open non-text: {e}"))?;
    if !open_text.starts_with('0') {
      return Err(format!("unexpected Engine.IO open frame: {open_text}"));
    }

    // Send Socket.IO namespace connect (`40`).
    ws.send(WsMessage::Text("40".into()))
      .await
      .map_err(|e| format!("send Socket.IO connect failed: {e}"))?;

    // Wait for Socket.IO connect ack (`40{...}`).
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
      let remaining = deadline.saturating_duration_since(Instant::now());
      if remaining.is_zero() {
        return Err("Socket.IO connect ack timed out".to_string());
      }
      let frame = tokio::time::timeout(remaining, ws.next())
        .await
        .map_err(|_| "Socket.IO connect ack timed out".to_string())?
        .ok_or_else(|| "WS closed during Socket.IO connect".to_string())?
        .map_err(|e| format!("WS read connect ack failed: {e}"))?;
      if let WsMessage::Text(text) = frame {
        if text == "2" {
          let _ = ws.send(WsMessage::Text("3".into())).await;
        } else if text.starts_with("40") {
          break;
        }
      }
    }

    Ok(Self {
      ws,
      next_ack_id: 1,
      broadcasts_received: 0,
    })
  }

  async fn emit_ack(&mut self, event: &str, payload: Value) -> Result<Value, String> {
    let ack_id = self.next_ack_id;
    self.next_ack_id += 1;
    let body = serde_json::to_string(&json!([event, payload])).map_err(|e| format!("encode event failed: {e}"))?;
    let frame = format!("42{ack_id}{body}");
    self
      .ws
      .send(WsMessage::Text(frame.into()))
      .await
      .map_err(|e| format!("send {event} failed: {e}"))?;

    let ack_prefix = format!("43{ack_id}");
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
      let remaining = deadline.saturating_duration_since(Instant::now());
      if remaining.is_zero() {
        return Err(format!("ack timed out for {event} (id={ack_id})"));
      }
      let msg = tokio::time::timeout(remaining, self.ws.next())
        .await
        .map_err(|_| format!("ack timed out for {event} (id={ack_id})"))?
        .ok_or_else(|| format!("WS closed while waiting for {event} ack"))?
        .map_err(|e| format!("WS read error waiting for {event}: {e}"))?;
      match msg {
        WsMessage::Text(text) => {
          if text == "2" {
            let _ = self.ws.send(WsMessage::Text("3".into())).await;
          } else if let Some(rest) = text.strip_prefix(&ack_prefix) {
            let parsed: Value = serde_json::from_str(rest).map_err(|e| format!("decode {event} ack failed: {e}"))?;
            return Ok(parsed.get(0).cloned().unwrap_or(parsed));
          } else if text.starts_with("42") && text.contains("space:broadcast-doc-updates") {
            self.broadcasts_received += 1;
          }
        }
        WsMessage::Ping(bytes) => {
          let _ = self.ws.send(WsMessage::Pong(bytes)).await;
        }
        WsMessage::Close(_) => return Err(format!("WS peer closed while awaiting {event}")),
        _ => {}
      }
    }
  }

  async fn drain_incoming(&mut self, window: Duration) {
    let deadline = Instant::now() + window;
    loop {
      let remaining = deadline.saturating_duration_since(Instant::now());
      if remaining.is_zero() {
        break;
      }
      match tokio::time::timeout(remaining, self.ws.next()).await {
        Ok(Some(Ok(WsMessage::Text(text)))) => {
          if text == "2" {
            let _ = self.ws.send(WsMessage::Text("3".into())).await;
          } else if text.starts_with("42") && text.contains("space:broadcast-doc-updates") {
            self.broadcasts_received += 1;
          }
        }
        Ok(Some(Ok(WsMessage::Ping(bytes)))) => {
          let _ = self.ws.send(WsMessage::Pong(bytes)).await;
        }
        _ => break,
      }
    }
  }

  async fn close(mut self) {
    let _ = self.ws.close(None).await;
  }
}

async fn bulk_seed_documents(pool: &PgPool, workspace_id: Uuid, user_id: Uuid, count: usize) -> Result<(), String> {
  if count == 0 {
    return Ok(());
  }
  let mut seeded = 0usize;
  while seeded < count {
    let batch = (count - seeded).min(SEED_CHUNK_SIZE);
    let mut doc_ids = Vec::with_capacity(batch);
    let mut titles = Vec::with_capacity(batch);
    let mut bodies = Vec::with_capacity(batch);
    for offset in 0..batch {
      let idx = seeded + offset;
      let topic = TOPICS[idx % TOPICS.len()];
      let domain = DOMAINS[(idx / TOPICS.len()) % DOMAINS.len()];
      let folder = format!("folder-{:02}", idx % 25);
      doc_ids.push(Uuid::new_v4());
      titles.push(format!("{topic} {domain} {folder} spec #{idx:05}"));
      bodies.push(format!(
        "Benchmark document {idx:05} in {folder} covering {topic} workflows for {domain} engineering, \
         observability baselines, backup integrity, and multi-instance failover resilience."
      ));
    }
    sqlx::query(
      r#"INSERT INTO docs (id, workspace_id, title, is_workspace_root, created_by, updated_by, meta)
         SELECT d_id, $1, d_title, false, $2, $2, jsonb_build_object('plain_text', d_body)
         FROM UNNEST($3::uuid[], $4::text[], $5::text[]) AS t(d_id, d_title, d_body)"#,
    )
    .bind(workspace_id)
    .bind(user_id)
    .bind(&doc_ids)
    .bind(&titles)
    .bind(&bodies)
    .execute(pool)
    .await
    .map_err(|e| format!("bulk insert docs failed at {seeded}: {e}"))?;

    sqlx::query(
      r#"INSERT INTO search_content
           (workspace_id, doc_id, title, plain_text, workspace_tags, search_vector, updated_at, has_document_fields)
         SELECT $1, d_id, d_title, d_body, '[]'::jsonb,
                to_tsvector('simple', d_title || ' ' || d_body || ' []'),
                NOW(), false
         FROM UNNEST($2::uuid[], $3::text[], $4::text[]) AS t(d_id, d_title, d_body)"#,
    )
    .bind(workspace_id)
    .bind(&doc_ids)
    .bind(&titles)
    .bind(&bodies)
    .execute(pool)
    .await
    .map_err(|e| format!("bulk insert search_content failed at {seeded}: {e}"))?;

    seeded += batch;
  }
  Ok(())
}

async fn cleanup_workspace_db(pool: &PgPool, workspace_id: Uuid) -> Result<(), String> {
  sqlx::query("DELETE FROM workspaces WHERE id = $1")
    .bind(workspace_id)
    .execute(pool)
    .await
    .map_err(|e| format!("cleanup benchmark workspace {workspace_id} failed: {e}"))?;
  Ok(())
}

fn run_in_process_yjs_probe() -> (f64, f64) {
  let fixture = SyncIncidentFixture::generate();
  fixture.assert_contract();
  let client_state = yjs::get_state_vector(&fixture.root_snapshot).expect("fixture snapshot state vector");
  let started = Instant::now();
  let result = yjs::materialize_diff_v1(
    std::iter::once(&fixture.root_snapshot).chain(fixture.root_tail_updates.iter()),
    Some(&client_state),
    8 * 1024 * 1024,
    || false,
  )
  .expect("in-process Yjs incident fixture materializes");
  let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
  drop(result);
  let peak_rss_mib = read_proc_status_kib(None, "VmHWM:")
    .map(|k| (k as f64) / 1024.0)
    .unwrap_or(0.0);
  (elapsed_ms, peak_rss_mib)
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
  let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
  let args = Args::parse();
  let started_at = Timestamp::now().to_string();
  let client = reqwest::Client::builder()
    .timeout(Duration::from_secs(30))
    .pool_max_idle_per_host(32)
    .build()?;

  // 0. Run in-process Yjs materialization probe inherited from sync_load_memory_probe.
  let (in_process_yjs_probe_ms, in_process_yjs_peak_rss_mib) = run_in_process_yjs_probe();

  // 1. Authenticate against every target API node.
  let cookie = sign_in(&client, &args.base_urls[0], &args.email, &args.password).await?;
  let me = graphql_call(
    &client,
    &args.base_urls[0],
    &cookie,
    "query { currentUser { id email } }",
    json!({}),
  )
  .await?;
  let user_id_str = me["currentUser"]["id"]
    .as_str()
    .ok_or("currentUser.id missing")?
    .to_string();
  let user_id = Uuid::parse_str(&user_id_str)?;
  for node in args.base_urls.iter().skip(1) {
    let _check = graphql_call(&client, node, &cookie, "query { currentUser { id } }", json!({})).await?;
  }

  // 2. Create an isolated benchmark workspace via GraphQL.
  let run_tag = Uuid::new_v4().simple().to_string();
  let created_ws = graphql_call(
    &client,
    &args.base_urls[0],
    &cookie,
    "mutation { createWorkspace { id } }",
    json!({}),
  )
  .await?;
  let workspace_id_str = created_ws["createWorkspace"]["id"]
    .as_str()
    .ok_or("createWorkspace.id missing")?
    .to_string();
  let workspace_id = Uuid::parse_str(&workspace_id_str)?;
  eprintln!(
    "==> load_soak_runner: workspace={workspace_id} nodes={:?} duration={}s docs={}",
    args.base_urls, args.duration_seconds, args.doc_count
  );

  // 3. Optional PostgreSQL bulk seed of 10,000+ searchable documents.
  let db_pool = if let Some(ref db_url) = args.database_url {
    let pool = PgPool::connect(db_url).await?;
    let seed_started = Instant::now();
    bulk_seed_documents(&pool, workspace_id, user_id, args.doc_count).await?;
    eprintln!(
      "==> seeded {} searchable documents in {:.2}s",
      args.doc_count,
      seed_started.elapsed().as_secs_f64()
    );
    Some(pool)
  } else {
    None
  };

  // 4. Create a Database + seed rows for Database view queries.
  let (database_id, database_view_id) = if !args.skip_db {
    let db_res = graphql_call(
      &client,
      &args.base_urls[0],
      &cookie,
      "mutation CreateDb($input: CreateDatabaseInput!) { createDatabase(input: $input) { database { id } views { id } } }",
      json!({ "input": { "workspaceId": workspace_id_str, "title": format!("Bench DB {}", &run_tag[..6]) } }),
    )
    .await?;
    let db_id = db_res["createDatabase"]["database"]["id"]
      .as_str()
      .ok_or("createDatabase.database.id missing")?
      .to_string();
    let view_id = db_res["createDatabase"]["views"][0]["id"]
      .as_str()
      .ok_or("createDatabase.views[0].id missing")?
      .to_string();
    for idx in 0..args.db_row_count {
      let topic = TOPICS[idx % TOPICS.len()];
      let _row = graphql_call(
        &client,
        &args.base_urls[0],
        &cookie,
        "mutation CreateRow($input: CreateDatabaseRowInput!) { createDatabaseRow(input: $input) { row { id } } }",
        json!({ "input": { "databaseId": db_id, "title": format!("Benchmark item {idx:03} ({topic})") } }),
      )
      .await?;
    }
    eprintln!(
      "==> seeded database {db_id} (view {view_id}) with {} rows",
      args.db_row_count
    );
    (Some(db_id), Some(view_id))
  } else {
    (None, None)
  };

  // 5. Seed real Virgultum/Yjs documents for collaborative WS editing and PDF export bursts.
  let pdf_doc_count = args.pdf_burst_size.max(4);
  let mut pdf_doc_ids = Vec::with_capacity(pdf_doc_count);
  let collab_doc_ids = vec![Uuid::new_v4().to_string(), Uuid::new_v4().to_string()];
  if !args.skip_pdf || !args.skip_ws {
    let mut seeder_peer = SocketIoPeer::connect(&args.base_urls[0], &cookie).await?;
    let space = json!({
      "client": "storage",
      "clientFormat": "myoxus-native",
      "clientCapabilities": "document-metadata,sync",
      "clientVersion": "0.42.23",
      "spaceType": "workspace",
      "spaceId": workspace_id_str,
    });
    let joined = seeder_peer.emit_ack("space:join", space.clone()).await?;
    if joined["data"]["success"] != Value::Bool(true) {
      return Err(format!("seeder space:join failed: {joined}").into());
    }
    for idx in 0..pdf_doc_count {
      let doc_id = Uuid::new_v4().to_string();
      let paragraphs: Vec<String> = (0..12)
        .map(|p| {
          format!(
            "Section {p} of benchmark export document {idx}: sustained Typst compilation validates \
             theme typography, bounded memory, and concurrent worker scheduling."
          )
        })
        .collect();
      let yjs_bytes = build_rich_pdf_page_yjs(&format!("Benchmark PDF Document {idx}"), &paragraphs);
      let push = seeder_peer
        .emit_ack(
          "space:push-doc-update",
          json!({
            "spaceType": "workspace",
            "spaceId": workspace_id_str,
            "docId": doc_id,
            "update": BASE64_STANDARD.encode(&yjs_bytes),
          }),
        )
        .await?;
      if push["data"]["accepted"] != Value::Bool(true) {
        return Err(format!("seed PDF doc push failed: {push}").into());
      }
      pdf_doc_ids.push(doc_id);
    }
    for doc_id in &collab_doc_ids {
      let seed_doc = Doc::new();
      let yjs_bytes = encode_peer_collab_edit_yjs(&seed_doc, 0, 0);
      let push = seeder_peer
        .emit_ack(
          "space:push-doc-update",
          json!({
            "spaceType": "workspace",
            "spaceId": workspace_id_str,
            "docId": doc_id,
            "update": BASE64_STANDARD.encode(&yjs_bytes),
          }),
        )
        .await?;
      if push["data"]["accepted"] != Value::Bool(true) {
        return Err(format!("seed collab doc push failed: {push}").into());
      }
    }
    seeder_peer.close().await;
    eprintln!(
      "==> seeded {} PDF docs and {} collaborative Yjs docs",
      pdf_doc_ids.len(),
      collab_doc_ids.len()
    );
  }

  // 6. Capture idle memory baseline before starting active traffic.
  let memory_history = Arc::new(Mutex::new(BTreeMap::<String, Vec<MemoryPoint>>::new()));
  {
    let mut guard = memory_history.lock().await;
    sample_memory_targets(0.0, &args.server_pids, &args.docker_containers, &mut guard);
  }

  let stop = Arc::new(AtomicBool::new(false));
  let search_rec = Arc::new(LatencyRecorder::default());
  let list_docs_rec = Arc::new(LatencyRecorder::default());
  let recent_docs_rec = Arc::new(LatencyRecorder::default());
  let db_view_rec = Arc::new(LatencyRecorder::default());
  let ws_push_rec = Arc::new(LatencyRecorder::default());
  let ws_reconnect_rec = Arc::new(LatencyRecorder::default());
  let pdf_export_rec = Arc::new(LatencyRecorder::default());

  let ready_ok = Arc::new(AtomicU64::new(0));
  let ready_fail = Arc::new(AtomicU64::new(0));
  let max_queue_lag = Arc::new(Mutex::new(0.0_f64));
  let max_db_pool = Arc::new(Mutex::new(0.0_f64));
  let max_ws_conns = Arc::new(Mutex::new(0.0_f64));

  let run_started = Instant::now();
  let mut handles = Vec::new();

  // Sampler task: continuous RSS/VmHWM + Docker stats + `/ready` + `/metrics`.
  {
    let stop = Arc::clone(&stop);
    let client = client.clone();
    let base_urls = args.base_urls.clone();
    let server_pids = args.server_pids.clone();
    let docker_containers = args.docker_containers.clone();
    let memory_history = Arc::clone(&memory_history);
    let ready_ok = Arc::clone(&ready_ok);
    let ready_fail = Arc::clone(&ready_fail);
    let max_queue_lag = Arc::clone(&max_queue_lag);
    let max_db_pool = Arc::clone(&max_db_pool);
    let max_ws_conns = Arc::clone(&max_ws_conns);
    let interval = Duration::from_secs(args.sample_interval_seconds.max(1));
    handles.push(tokio::spawn(async move {
      let mut ticker = tokio::time::interval(interval);
      ticker.tick().await;
      while !stop.load(Ordering::Relaxed) {
        ticker.tick().await;
        if stop.load(Ordering::Relaxed) {
          break;
        }
        let elapsed_secs = run_started.elapsed().as_secs_f64();
        {
          let mut guard = memory_history.lock().await;
          sample_memory_targets(elapsed_secs, &server_pids, &docker_containers, &mut guard);
        }
        for node in &base_urls {
          let ready_url = format!("{}/ready", node.trim_end_matches('/'));
          match client.get(&ready_url).timeout(Duration::from_secs(5)).send().await {
            Ok(resp) if resp.status().is_success() => {
              ready_ok.fetch_add(1, Ordering::Relaxed);
            }
            _ => {
              ready_fail.fetch_add(1, Ordering::Relaxed);
            }
          }
          let metrics_url = format!("{}/metrics/prometheus", node.trim_end_matches('/'));
          if let Ok(resp) = client.get(&metrics_url).timeout(Duration::from_secs(5)).send().await
            && resp.status().is_success()
            && let Ok(text) = resp.text().await
          {
            if let Some(lag) = parse_prometheus_max(&text, "myoxus_worker_queue_lag_seconds") {
              let mut guard = max_queue_lag.lock().await;
              *guard = guard.max(lag);
            }
            if let Some(conns) = parse_prometheus_max(&text, "myoxus_db_pool_connections{state=\"active\"}") {
              let mut guard = max_db_pool.lock().await;
              *guard = guard.max(conns);
            }
            if let Some(ws) = parse_prometheus_max(&text, "myoxus_ws_") {
              let mut guard = max_ws_conns.lock().await;
              *guard = guard.max(ws);
            }
          }
        }
      }
    }));
  }

  // Workload 1: 10,000+ document workspace search & doc listing workers.
  for worker_idx in 0..args.search_workers {
    let stop = Arc::clone(&stop);
    let client = client.clone();
    let base_urls = args.base_urls.clone();
    let cookie = cookie.clone();
    let workspace_id_str = workspace_id_str.clone();
    let search_rec = Arc::clone(&search_rec);
    let list_docs_rec = Arc::clone(&list_docs_rec);
    let recent_docs_rec = Arc::clone(&recent_docs_rec);
    let pause = Duration::from_millis(args.request_pause_ms);
    handles.push(tokio::spawn(async move {
      let mut iter = 0usize;
      while !stop.load(Ordering::Relaxed) {
        let node = &base_urls[(worker_idx + iter) % base_urls.len()];
        let topic = TOPICS[(worker_idx + iter) % TOPICS.len()];
        let domain = DOMAINS[(iter / TOPICS.len()) % DOMAINS.len()];
        let op = iter % 4;
        if op == 0 || op == 1 {
          let started = Instant::now();
          let res = graphql_call(
            &client,
            node,
            &cookie,
            "query SearchDocs($workspaceId: String!, $query: String!) { \
               searchDocs(workspaceId: $workspaceId, query: $query, take: 20) { docId title } \
             }",
            json!({ "workspaceId": workspace_id_str, "query": format!("{topic} {domain}") }),
          )
          .await;
          match res {
            Ok(_) => search_rec.record_ok(started.elapsed()).await,
            Err(err) => {
              eprintln!("[search-worker-{worker_idx}] search error: {err}");
              search_rec.record_err();
            }
          }
        } else if op == 2 {
          let offset = ((iter * 25) % 200) as i32;
          let started = Instant::now();
          let res = graphql_call(
            &client,
            node,
            &cookie,
            "query ListDocs($id: String!, $offset: Int!) { \
               workspace(id: $id) { docs(pagination: { first: 50, offset: $offset }) { totalCount edges { node { id title } } } } \
             }",
            json!({ "id": workspace_id_str, "offset": offset }),
          )
          .await;
          match res {
            Ok(_) => list_docs_rec.record_ok(started.elapsed()).await,
            Err(err) => {
              eprintln!("[search-worker-{worker_idx}] docs list error: {err}");
              list_docs_rec.record_err();
            }
          }
        } else {
          let started = Instant::now();
          let res = graphql_call(
            &client,
            node,
            &cookie,
            "query RecentDocs($id: String!) { \
               workspace(id: $id) { recentlyUpdatedDocs(pagination: { first: 20, offset: 0 }) { totalCount edges { node { id title } } } } \
             }",
            json!({ "id": workspace_id_str }),
          )
          .await;
          match res {
            Ok(_) => recent_docs_rec.record_ok(started.elapsed()).await,
            Err(err) => {
              eprintln!("[search-worker-{worker_idx}] recentlyUpdatedDocs error: {err}");
              recent_docs_rec.record_err();
            }
          }
        }
        iter += 1;
        if !pause.is_zero() {
          tokio::time::sleep(pause).await;
        }
      }
    }));
  }

  // Workload 2: Concurrent multi-user Yjs WebSocket editing & reconnect waves.
  if !args.skip_ws && args.ws_peers > 0 {
    for peer_idx in 0..args.ws_peers {
      let stop = Arc::clone(&stop);
      let base_urls = args.base_urls.clone();
      let cookie = cookie.clone();
      let workspace_id_str = workspace_id_str.clone();
      let doc_id = collab_doc_ids[peer_idx % collab_doc_ids.len()].clone();
      let ws_push_rec = Arc::clone(&ws_push_rec);
      let ws_reconnect_rec = Arc::clone(&ws_reconnect_rec);
      let edit_interval = Duration::from_millis(args.ws_edit_interval_ms.max(50));
      let reconnect_every = Duration::from_secs(args.ws_reconnect_seconds.max(10));
      handles.push(tokio::spawn(async move {
        let mut wave = 0usize;
        let mut seq = 1u64;
        // One stable Yjs client ID per peer (matching real Web/Electron clients)
        // so long soak runs emit realistic incremental CRDT deltas rather than
        // tens of thousands of synthetic single-use client IDs.
        let peer_doc = Doc::new();
        // Stagger peer reconnect waves so peers do not disconnect identically.
        let initial_offset = Duration::from_secs((peer_idx as u64 * 7) % args.ws_reconnect_seconds.max(10));
        while !stop.load(Ordering::Relaxed) {
          let node = &base_urls[(peer_idx + wave) % base_urls.len()];
          let connect_started = Instant::now();
          let peer_res = SocketIoPeer::connect(node, &cookie).await;
          let mut peer = match peer_res {
            Ok(p) => p,
            Err(err) => {
              eprintln!("[ws-peer-{peer_idx}] connect failed: {err}");
              ws_reconnect_rec.record_err();
              tokio::time::sleep(Duration::from_secs(1)).await;
              wave += 1;
              continue;
            }
          };
          let joined = peer
            .emit_ack(
              "space:join",
              json!({
                "client": "storage",
                "clientFormat": "myoxus-native",
                "clientCapabilities": "document-metadata,sync",
                "clientVersion": "0.42.23",
                "spaceType": "workspace",
                "spaceId": workspace_id_str,
              }),
            )
            .await;
          if joined
            .as_ref()
            .map(|v| v["data"]["success"] == Value::Bool(true))
            .unwrap_or(false)
          {
            let loaded = peer
              .emit_ack(
                "space:load-doc",
                json!({
                  "spaceType": "workspace",
                  "spaceId": workspace_id_str,
                  "docId": doc_id,
                }),
              )
              .await;
            if loaded.is_ok() {
              ws_reconnect_rec.record_ok(connect_started.elapsed()).await;
            } else {
              eprintln!("[ws-peer-{peer_idx}] load-doc failed: {:?}", loaded.err());
              ws_reconnect_rec.record_err();
              peer.close().await;
              tokio::time::sleep(Duration::from_secs(1)).await;
              wave += 1;
              continue;
            }
          } else {
            eprintln!("[ws-peer-{peer_idx}] space:join failed: {joined:?}");
            ws_reconnect_rec.record_err();
            peer.close().await;
            tokio::time::sleep(Duration::from_secs(1)).await;
            wave += 1;
            continue;
          }

          let wave_limit = if wave == 0 {
            reconnect_every
              .saturating_sub(initial_offset)
              .max(Duration::from_secs(5))
          } else {
            reconnect_every
          };
          let wave_deadline = Instant::now() + wave_limit;
          while !stop.load(Ordering::Relaxed) && Instant::now() < wave_deadline {
            let update = encode_peer_collab_edit_yjs(&peer_doc, peer_idx, seq);
            seq += 1;
            let started = Instant::now();
            match peer
              .emit_ack(
                "space:push-doc-update",
                json!({
                  "spaceType": "workspace",
                  "spaceId": workspace_id_str,
                  "docId": doc_id,
                  "update": BASE64_STANDARD.encode(&update),
                }),
              )
              .await
            {
              Ok(ack) if ack["data"]["accepted"] == Value::Bool(true) => {
                ws_push_rec.record_ok(started.elapsed()).await;
              }
              other => {
                eprintln!("[ws-peer-{peer_idx}] push failed: {other:?}");
                ws_push_rec.record_err();
                break;
              }
            }
            peer.drain_incoming(edit_interval).await;
          }
          ws_push_rec.record_extra(peer.broadcasts_received);
          peer.close().await;
          wave += 1;
        }
      }));
    }
  }

  // Workload 3a: Database view queries.
  if let (Some(db_id), Some(view_id)) = (database_id, database_view_id) {
    for worker_idx in 0..args.db_workers {
      let stop = Arc::clone(&stop);
      let client = client.clone();
      let base_urls = args.base_urls.clone();
      let cookie = cookie.clone();
      let workspace_id_str = workspace_id_str.clone();
      let db_id = db_id.clone();
      let view_id = view_id.clone();
      let db_view_rec = Arc::clone(&db_view_rec);
      let pause = Duration::from_millis(args.request_pause_ms.max(50));
      handles.push(tokio::spawn(async move {
        let mut iter = 0usize;
        while !stop.load(Ordering::Relaxed) {
          let node = &base_urls[(worker_idx + iter) % base_urls.len()];
          let topic = TOPICS[iter % TOPICS.len()];
          let started = Instant::now();
          let res = graphql_call(
            &client,
            node,
            &cookie,
            "query DbView($ws: String!, $db: ID!, $view: ID!, $search: String) { \
               workspace(id: $ws) { \
                 databaseView(databaseId: $db, viewId: $view) { id name viewKind } \
                 databaseRows(databaseId: $db, viewId: $view, first: 50, offset: 0, search: $search) { totalCount rows { row { id title } } } \
               } \
             }",
            json!({
              "ws": workspace_id_str,
              "db": db_id,
              "view": view_id,
              "search": if iter % 2 == 0 { Value::Null } else { Value::String(topic.to_string()) },
            }),
          )
          .await;
          match res {
            Ok(_) => db_view_rec.record_ok(started.elapsed()).await,
            Err(err) => {
              eprintln!("[db-worker-{worker_idx}] databaseView error: {err}");
              db_view_rec.record_err();
            }
          }
          iter += 1;
          tokio::time::sleep(pause).await;
        }
      }));
    }
  }

  // Workload 3b: Periodic concurrent Typst PDF export bursts.
  if !args.skip_pdf && args.pdf_burst_interval_seconds > 0 && args.pdf_burst_size > 0 && !pdf_doc_ids.is_empty() {
    let stop = Arc::clone(&stop);
    let client = client.clone();
    let base_urls = args.base_urls.clone();
    let cookie = cookie.clone();
    let workspace_id_str = workspace_id_str.clone();
    let pdf_doc_ids = pdf_doc_ids.clone();
    let pdf_export_rec = Arc::clone(&pdf_export_rec);
    let burst_size = args.pdf_burst_size;
    let burst_interval = Duration::from_secs(args.pdf_burst_interval_seconds);
    handles.push(tokio::spawn(async move {
      let mut burst_idx = 0usize;
      while !stop.load(Ordering::Relaxed) {
        let mut burst_handles = Vec::with_capacity(burst_size);
        let paper_sizes = ["A4", "Letter", "A5", "A3"];
        let orientations = ["portrait", "landscape"];
        for slot in 0..burst_size {
          let client = client.clone();
          let node = base_urls[(burst_idx + slot) % base_urls.len()].clone();
          let cookie = cookie.clone();
          let workspace_id_str = workspace_id_str.clone();
          let doc_id = pdf_doc_ids[(burst_idx * burst_size + slot) % pdf_doc_ids.len()].clone();
          let paper = paper_sizes[(burst_idx + slot) % paper_sizes.len()].to_string();
          let orient = orientations[(burst_idx / 2 + slot) % orientations.len()].to_string();
          let pdf_export_rec = Arc::clone(&pdf_export_rec);
          let stop = Arc::clone(&stop);
          burst_handles.push(tokio::spawn(async move {
            let started = Instant::now();
            let export_res = graphql_call(
              &client,
              &node,
              &cookie,
              "mutation ExportPdf($input: PdfExportInputV2Input!) { \
                 exportPdf(input: $input) { id status downloadUrl errorClass errorDetail pageCount } \
               }",
              json!({
                "input": {
                  "workspaceId": workspace_id_str,
                  "docId": doc_id,
                  "templateId": "default",
                  "paperSize": paper,
                  "orientation": orient,
                  "typedInputs": {
                    "title": format!("Benchmark PDF Document {burst_idx}-{slot}")
                  },
                }
              }),
            )
            .await;
            let job = match export_res {
              Ok(data) => data["exportPdf"].clone(),
              Err(err) => {
                eprintln!("[pdf-burst-{burst_idx}:{slot}] exportPdf failed: {err}");
                pdf_export_rec.record_err();
                return;
              }
            };
            let job_id = job["id"].as_str().unwrap_or_default().to_string();
            let mut status = job["status"].as_str().unwrap_or_default().to_ascii_lowercase();
            let mut download_url = job["downloadUrl"].as_str().map(str::to_string);

            let poll_deadline = Instant::now() + Duration::from_secs(90);
            while (status == "queued" || status == "running")
              && Instant::now() < poll_deadline
              && !stop.load(Ordering::Relaxed)
            {
              tokio::time::sleep(Duration::from_millis(250)).await;
              match graphql_call(
                &client,
                &node,
                &cookie,
                "query PollPdf($jobId: String!) { \
                   pdfExportJob(jobId: $jobId) { id status downloadUrl errorClass errorDetail pageCount } \
                 }",
                json!({ "jobId": job_id }),
              )
              .await
              {
                Ok(data) => {
                  let polled = &data["pdfExportJob"];
                  status = polled["status"].as_str().unwrap_or_default().to_ascii_lowercase();
                  download_url = polled["downloadUrl"].as_str().map(str::to_string);
                }
                Err(err) => {
                  eprintln!("[pdf-burst-{burst_idx}:{slot}] poll failed: {err}");
                  pdf_export_rec.record_err();
                  return;
                }
              }
            }

            if status != "done" {
              eprintln!("[pdf-burst-{burst_idx}:{slot}] terminal status={status} job={job_id}");
              pdf_export_rec.record_err();
              return;
            }
            let Some(dl_path) = download_url else {
              eprintln!("[pdf-burst-{burst_idx}:{slot}] missing downloadUrl for done job {job_id}");
              pdf_export_rec.record_err();
              return;
            };
            let dl_url = format!("{}{}", node.trim_end_matches('/'), dl_path);
            match client
              .get(&dl_url)
              .header(reqwest::header::COOKIE, &cookie)
              .send()
              .await
            {
              Ok(resp) if resp.status().is_success() => match resp.bytes().await {
                Ok(bytes) if bytes.starts_with(b"%PDF-") => {
                  pdf_export_rec.record_extra(bytes.len() as u64);
                  pdf_export_rec.record_ok(started.elapsed()).await;
                }
                other => {
                  eprintln!("[pdf-burst-{burst_idx}:{slot}] invalid PDF payload: {other:?}");
                  pdf_export_rec.record_err();
                }
              },
              other => {
                eprintln!("[pdf-burst-{burst_idx}:{slot}] download failed: {other:?}");
                pdf_export_rec.record_err();
              }
            }
          }));
        }
        for handle in burst_handles {
          let _ = handle.await;
        }
        burst_idx += 1;
        // Wait for the next burst interval in small increments so shutdown is prompt.
        let wait_deadline = Instant::now() + burst_interval;
        while !stop.load(Ordering::Relaxed) && Instant::now() < wait_deadline {
          tokio::time::sleep(Duration::from_millis(500)).await;
        }
      }
    }));
  }

  // Run for configured duration with periodic progress heartbeat.
  let duration = Duration::from_secs(args.duration_seconds.max(1));
  let end_time = run_started + duration;
  let mut last_progress = Instant::now();
  while Instant::now() < end_time {
    let remaining = end_time.saturating_duration_since(Instant::now());
    tokio::time::sleep(remaining.min(Duration::from_secs(5))).await;
    if last_progress.elapsed() >= Duration::from_secs(60) {
      eprintln!(
        "==> progress elapsed={:.0}s/{}s search_ok={} docs_ok={} db_ok={} ws_ok={} pdf_ok={} ready_fail={}",
        run_started.elapsed().as_secs_f64(),
        args.duration_seconds,
        search_rec.ok_count.load(Ordering::Relaxed),
        list_docs_rec.ok_count.load(Ordering::Relaxed),
        db_view_rec.ok_count.load(Ordering::Relaxed),
        ws_push_rec.ok_count.load(Ordering::Relaxed),
        pdf_export_rec.ok_count.load(Ordering::Relaxed),
        ready_fail.load(Ordering::Relaxed),
      );
      last_progress = Instant::now();
    }
  }

  stop.store(true, Ordering::Relaxed);
  for handle in handles {
    let _ = tokio::time::timeout(Duration::from_secs(20), handle).await;
  }
  let actual_duration = run_started.elapsed().as_secs_f64();

  // Final memory sample after traffic ceases.
  {
    let mut guard = memory_history.lock().await;
    sample_memory_targets(actual_duration, &args.server_pids, &args.docker_containers, &mut guard);
  }

  // Clean up benchmark workspace if DB connection was provided.
  if let Some(pool) = db_pool {
    if !args.no_cleanup {
      cleanup_workspace_db(&pool, workspace_id).await?;
      eprintln!("==> cleaned up benchmark workspace {workspace_id}");
    }
    pool.close().await;
  }

  let mut operations = BTreeMap::new();
  operations.insert("search_docs".to_string(), search_rec.summarize(actual_duration).await);
  operations.insert("list_docs".to_string(), list_docs_rec.summarize(actual_duration).await);
  operations.insert(
    "recent_docs".to_string(),
    recent_docs_rec.summarize(actual_duration).await,
  );
  operations.insert(
    "database_view".to_string(),
    db_view_rec.summarize(actual_duration).await,
  );
  operations.insert("ws_yjs_push".to_string(), ws_push_rec.summarize(actual_duration).await);
  operations.insert(
    "ws_reconnect".to_string(),
    ws_reconnect_rec.summarize(actual_duration).await,
  );
  operations.insert(
    "pdf_export".to_string(),
    pdf_export_rec.summarize(actual_duration).await,
  );

  let mem_guard = memory_history.lock().await;
  let memory: Vec<TargetMemorySummary> = mem_guard
    .iter()
    .map(|(target, points)| {
      let idle_rss_mib = points.first().map(|p| p.rss_mib).unwrap_or(0.0);
      let final_rss_mib = points.last().map(|p| p.rss_mib).unwrap_or(0.0);
      let peak_rss_mib = points.iter().map(|p| p.rss_mib).fold(0.0_f64, f64::max);
      let peak_vmhwm_mib = points.iter().filter_map(|p| p.vmhwm_mib).reduce(f64::max);
      let peak_docker_mem_mib = points.iter().filter_map(|p| p.docker_mem_mib).reduce(f64::max);
      let max_cpu_percent = points.iter().filter_map(|p| p.cpu_percent).reduce(f64::max);
      TargetMemorySummary {
        target: target.clone(),
        samples: points.len(),
        idle_rss_mib,
        peak_rss_mib,
        peak_vmhwm_mib,
        peak_docker_mem_mib,
        final_rss_mib,
        second_half_slope_mib_per_hour: linear_slope_mib_per_hour(points),
        max_cpu_percent,
      }
    })
    .collect();

  let summary = HarnessSummary {
    started_at,
    finished_at: Timestamp::now().to_string(),
    duration_seconds: actual_duration,
    base_urls: args.base_urls.clone(),
    seeded_docs: if args.database_url.is_some() { args.doc_count } else { 0 },
    seeded_db_rows: if args.skip_db { 0 } else { args.db_row_count },
    operations,
    memory,
    metrics: MetricsSummary {
      ready_checks_ok: ready_ok.load(Ordering::Relaxed),
      ready_checks_failed: ready_fail.load(Ordering::Relaxed),
      max_queue_lag_seconds: *max_queue_lag.lock().await,
      max_db_pool_connections: *max_db_pool.lock().await,
      max_ws_connections: *max_ws_conns.lock().await,
      in_process_yjs_probe_ms,
      in_process_yjs_peak_rss_mib,
    },
  };

  println!("=== Load/Soak Summary ({:.1}s) ===", summary.duration_seconds);
  for (op, stats) in &summary.operations {
    if stats.ok == 0 && stats.errors == 0 {
      continue;
    }
    println!(
      "  {op:<15} ok={:<6} err={:<4} ops/s={:<7.2} p50={:<7.1}ms p95={:<7.1}ms p99={:<7.1}ms max={:<7.1}ms extra={}",
      stats.ok, stats.errors, stats.ops_per_sec, stats.p50_ms, stats.p95_ms, stats.p99_ms, stats.max_ms, stats.extra
    );
  }
  for mem in &summary.memory {
    println!(
      "  mem {:<24} samples={:<4} idle={:<6.1}MiB peak_rss={:<6.1}MiB peak_hwm={:<6}MiB docker_peak={:<6}MiB final={:<6.1}MiB slope={:+.2}MiB/h cpu_max={}",
      mem.target,
      mem.samples,
      mem.idle_rss_mib,
      mem.peak_rss_mib,
      mem
        .peak_vmhwm_mib
        .map(|v| format!("{v:.1}"))
        .unwrap_or_else(|| "-".to_string()),
      mem
        .peak_docker_mem_mib
        .map(|v| format!("{v:.1}"))
        .unwrap_or_else(|| "-".to_string()),
      mem.final_rss_mib,
      mem.second_half_slope_mib_per_hour,
      mem
        .max_cpu_percent
        .map(|v| format!("{v:.1}%"))
        .unwrap_or_else(|| "-".to_string()),
    );
  }
  println!(
    "  metrics ready_ok={} ready_fail={} max_queue_lag={:.3}s max_db_pool={:.0} max_ws={:.0} yjs_probe={:.1}ms/{:.1}MiB",
    summary.metrics.ready_checks_ok,
    summary.metrics.ready_checks_failed,
    summary.metrics.max_queue_lag_seconds,
    summary.metrics.max_db_pool_connections,
    summary.metrics.max_ws_connections,
    summary.metrics.in_process_yjs_probe_ms,
    summary.metrics.in_process_yjs_peak_rss_mib,
  );
  if args.json_summary {
    println!("JSON_SUMMARY={}", serde_json::to_string(&summary)?);
  }

  let total_errors: u64 = summary.operations.values().map(|o| o.errors).sum();
  if total_errors > 0 || summary.metrics.ready_checks_failed > 0 {
    return Err(
      format!(
        "load/soak run observed errors: op_errors={total_errors} ready_failures={}",
        summary.metrics.ready_checks_failed
      )
      .into(),
    );
  }
  Ok(())
}
