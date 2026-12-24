// SPDX-License-Identifier: AGPL-3.0-or-later
//! Object storage, logging, telemetry, metrics, and branding configuration.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

/// Blob storage backend. Determines which opendal operator is used at startup.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum StorageBackend {
  /// Local filesystem storage. Use for development or single-node deployments where
  /// data loss on disk failure is acceptable.
  Local,
  /// Amazon S3 (or any S3-compatible service, e.g. MinIO).
  S3,
  /// Cloudflare R2 (S3-compatible, no egress fees).
  R2,
}

pub(super) fn default_storage_backend() -> StorageBackend {
  StorageBackend::Local
}

pub(super) fn default_signed_url_ttl_seconds() -> u64 {
  3600
}

pub(super) fn default_max_upload_mb() -> u64 {
  512 // 512 MiB
}

pub(super) fn default_multipart_threshold_mb() -> u64 {
  8 // 8 MiB
}

pub(super) fn default_multipart_part_size_bytes() -> u64 {
  5 * 1024 * 1024
}

pub(super) fn default_multipart_max_parts() -> u32 {
  10_000
}

pub(super) fn default_min_free_space_mb() -> u64 {
  0
}

pub(super) fn default_storage_io_timeout_seconds() -> u64 {
  15
}

pub(super) fn default_s3_max_retries() -> usize {
  3
}

pub(super) fn default_storage_gc_enabled() -> bool {
  false
}

pub(super) fn default_storage_gc_grace_period_hours() -> u64 {
  myoxus_application::blob_gc::DEFAULT_BLOB_GC_GRACE_PERIOD_HOURS
}

pub(super) fn default_storage_gc_batch_size() -> usize {
  myoxus_application::blob_gc::DEFAULT_BLOB_GC_BATCH_SIZE
}

/// Automated Mark-and-Sweep blob garbage collection configuration (`storage.gc.*`).
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct StorageGcConfig {
  /// Enable scheduled nightly `nightly.blobGc` reclamation. Defaults to `false`.
  #[serde(default = "default_storage_gc_enabled")]
  pub enabled: bool,
  /// Minimum grace period in hours before unreferenced, soft-deleted, stale multipart,
  /// or expired objects may be reclaimed. Defaults to `24`.
  #[serde(default = "default_storage_gc_grace_period_hours")]
  pub grace_period_hours: u64,
  /// Maximum objects/records reclaimed in a single GC sweep. Defaults to `500`.
  #[serde(default = "default_storage_gc_batch_size")]
  pub batch_size: usize,
}

impl Default for StorageGcConfig {
  fn default() -> Self {
    Self {
      enabled: default_storage_gc_enabled(),
      grace_period_hours: default_storage_gc_grace_period_hours(),
      batch_size: default_storage_gc_batch_size(),
    }
  }
}

pub(super) fn default_logging_level() -> String {
  // Sane per-module defaults: Myoxus crates at info, noisy dependencies at warn.
  // The full string is an EnvFilter directive — comma-separated module=level pairs.
  // Users can override via config or MYOXUS__LOGGING__LEVEL / RUST_LOG env vars.
  [
    "info",
    "sqlx::query=warn",
    "tungstenite=warn",
    "tokio_tungstenite=warn",
    "axum::serve=warn",
    "hyper=warn",
    "tower_http=warn",
    "h2=warn",
    "rustls=warn",
  ]
  .join(",")
}

pub(super) fn default_logging_max_files() -> usize {
  7
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum LogRotation {
  Never,
  Daily,
  Hourly,
}

pub(super) fn default_log_rotation() -> LogRotation {
  LogRotation::Daily
}

/// Blob (file/avatar/attachment) storage configuration.
/// Fields that are `None` are only required by specific backends (S3/R2 need `bucket`,
/// `access_key`, `secret_key`; `Local` needs `root`).
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct StorageConfig {
  /// Which storage backend to use. Defaults to `local`.
  #[serde(default = "default_storage_backend")]
  pub backend: StorageBackend,
  /// S3/R2 bucket name. Required for `s3` and `r2` backends.
  pub bucket: Option<String>,
  /// Custom S3-compatible endpoint URL. Leave `None` to use the AWS default.
  pub endpoint: Option<String>,
  /// AWS/R2 region (e.g. `us-east-1`). Required for `s3`.
  pub region: Option<String>,
  /// S3/R2 access key ID. Required for `s3` and `r2` backends.
  pub access_key: Option<String>,
  /// S3/R2 secret access key. Keep secret — never log or expose.
  pub secret_key: Option<String>,
  /// Filesystem root directory for the `local` backend.
  pub root: Option<String>,
  /// Optional path prefix applied to every object key, useful for multi-tenant buckets.
  pub prefix: Option<String>,
  /// Lifetime of signed (pre-signed) download URLs in seconds. Default 3600 (1 hour).
  #[serde(default = "default_signed_url_ttl_seconds")]
  pub signed_url_ttl_seconds: u64,
  /// Maximum permitted upload size in MB. Requests exceeding this are rejected at
  /// the HTTP layer before touching storage. Default 512 MiB.
  ///
  /// **Backwards compatibility**: Also accepts deprecated YAML key `maxUploadBytes`.
  /// If the deserialized value exceeds 1024, `apply_storage_mb_bytes_migration()`
  /// assumes it was specified in bytes and auto-converts to MB.
  #[serde(default = "default_max_upload_mb", alias = "maxUploadBytes")]
  pub max_upload_mb: u64,
  /// File size above which multipart upload is used instead of a single PUT. Default 8 MiB.
  ///
  /// **Backwards compatibility**: Also accepts deprecated YAML key `multipartThresholdBytes`.
  /// Values > 1024 are auto-converted from bytes to MB by the migration method.
  #[serde(default = "default_multipart_threshold_mb", alias = "multipartThresholdBytes")]
  pub multipart_threshold_mb: u64,
  /// Size of each multipart part in bytes. Must be ≥ 5 MiB for S3. Default 5 MiB.
  #[serde(default = "default_multipart_part_size_bytes")]
  pub multipart_part_size_bytes: u64,
  /// Maximum number of multipart parts. S3 allows up to 10 000. Default 10 000.
  #[serde(default = "default_multipart_max_parts")]
  pub multipart_max_parts: u32,
  /// Minimum free disk space in MB required before an upload is accepted on the
  /// `local` backend. `0` disables the check.
  ///
  /// **Backwards compatibility**: Also accepts deprecated YAML key `minFreeSpaceBytes`.
  /// Values > 1024 are auto-converted from bytes to MB by the migration method.
  #[serde(default = "default_min_free_space_mb", alias = "minFreeSpaceBytes")]
  pub min_free_space_mb: u64,
  /// Per-attempt I/O timeout for S3 operations in seconds.  Each read, write,
  /// or delete attempt is individually bounded by this duration.
  #[serde(default = "default_storage_io_timeout_seconds")]
  pub io_timeout_seconds: u64,
  /// Maximum number of retry attempts for each S3 operation before giving up. Default: 3.
  #[serde(default = "default_s3_max_retries")]
  pub s3_max_retries: usize,
  /// Default workspace storage quota in MB. 0 = unlimited (P37-A-03).
  /// Applied when the workspace has no explicit override.
  #[serde(default)]
  pub default_workspace_quota_mb: u64,
  /// Mark-and-Sweep blob garbage collection settings (`storage.gc.*`).
  #[serde(default)]
  pub gc: StorageGcConfig,
}

impl StorageConfig {
  /// Convert max_upload_mb to bytes (overflow-safe).
  pub fn max_upload_bytes(&self) -> u64 {
    self.max_upload_mb.saturating_mul(1_048_576)
  }

  /// Convert multipart_threshold_mb to bytes (overflow-safe).
  pub fn multipart_threshold_bytes(&self) -> u64 {
    self.multipart_threshold_mb.saturating_mul(1_048_576)
  }

  /// Convert min_free_space_mb to bytes (overflow-safe).
  pub fn min_free_space_bytes(&self) -> u64 {
    self.min_free_space_mb.saturating_mul(1_048_576)
  }
}

/// Structured log output configuration.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct LoggingConfig {
  /// Minimum log level as a `tracing` filter string (e.g. `"info"`, `"debug"`,
  /// `"myoxus_api=debug,warn"`). Defaults to `"info"`.
  #[serde(default = "default_logging_level")]
  pub level: String,
  /// If set, logs are also written to this file path in addition to stdout.
  /// Supports log rotation via `rotation`.
  pub file_path: Option<String>,
  /// How often to rotate the log file. Ignored when `file_path` is `None`.
  #[serde(default = "default_log_rotation")]
  pub rotation: LogRotation,
  /// Maximum number of rotated log files to keep on disk. Older files are deleted.
  #[serde(default = "default_logging_max_files")]
  pub max_files: usize,
  /// Maximum number of runtime log-level change history entries to keep.
  #[serde(default = "default_logging_max_history")]
  pub max_history: usize,
}

pub(super) fn default_logging_max_history() -> usize {
  20
}

impl Default for LoggingConfig {
  fn default() -> Self {
    Self {
      level: default_logging_level(),
      file_path: None,
      rotation: default_log_rotation(),
      max_files: default_logging_max_files(),
      max_history: default_logging_max_history(),
    }
  }
}

pub(super) fn default_otlp_protocol() -> String {
  "http/protobuf".to_string()
}

pub(super) fn default_otlp_sample_ratio() -> f64 {
  1.0
}

pub(super) fn default_otlp_service_name() -> String {
  "myoxus-api".to_string()
}

/// Distributed tracing configuration (`tracing.*`).
///
/// Strictly separated from DSGVO client product analytics (`telemetry.*`) and
/// enforced as `FileOnly` because the global tracing subscriber initializes
/// before PostgreSQL connects.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct TracingConfig {
  /// Optional OpenTelemetry OTLP/HTTP trace export settings (`tracing.otlp.*`).
  #[serde(default)]
  pub otlp: OtlpTracingConfig,
}

/// Optional OpenTelemetry OTLP/HTTP trace export configuration (`tracing.otlp.*`).
#[derive(Clone, Deserialize, Serialize)]
pub struct OtlpTracingConfig {
  /// Master switch. Disabled (`false`) by default — zero network calls or
  /// OpenTelemetry layer overhead when disabled.
  #[serde(default)]
  pub enabled: bool,
  /// OTLP/HTTP collector endpoint (e.g. `http://otel-collector:4318` or
  /// `https://collector.internal:4318/v1/traces`). Required when `enabled = true`.
  #[serde(default)]
  pub endpoint: String,
  /// OTLP wire protocol over HTTP (`"http/protobuf"` or `"http/json"`).
  #[serde(default = "default_otlp_protocol")]
  pub protocol: String,
  /// Head-based parent-respecting sampling ratio in `0.0..=1.0`.
  #[serde(default = "default_otlp_sample_ratio")]
  pub sample_ratio: f64,
  /// OpenTelemetry `service.name` resource attribute.
  #[serde(default = "default_otlp_service_name")]
  pub service_name: String,
  /// Optional HTTP headers attached to OTLP export requests (e.g. collector auth).
  /// Redacted in `Debug` output and marked `sensitive: true` in `CONFIG_REGISTRY`.
  #[serde(default)]
  pub headers: HashMap<String, String>,
}

impl Default for OtlpTracingConfig {
  fn default() -> Self {
    Self {
      enabled: false,
      endpoint: String::new(),
      protocol: default_otlp_protocol(),
      sample_ratio: default_otlp_sample_ratio(),
      service_name: default_otlp_service_name(),
      headers: HashMap::new(),
    }
  }
}

impl std::fmt::Debug for OtlpTracingConfig {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("OtlpTracingConfig")
      .field("enabled", &self.enabled)
      .field("endpoint", &self.endpoint)
      .field("protocol", &self.protocol)
      .field("sample_ratio", &self.sample_ratio)
      .field("service_name", &self.service_name)
      .field("headers", &format!("[REDACTED ({} entries)]", self.headers.len()))
      .finish()
  }
}

pub(super) fn default_telemetry_enabled() -> bool {
  true
}

pub(super) fn default_telemetry_dedupe_ttl() -> u64 {
  1
}

pub(super) fn default_telemetry_dedupe_max() -> u64 {
  100_000
}

pub(super) fn default_telemetry_batch_max() -> u32 {
  500
}

pub(super) fn default_telemetry_flush_interval() -> u64 {
  60
}

pub(super) fn default_telemetry_retention_raw_days() -> u32 {
  14
}

pub(super) fn default_telemetry_retention_daily_days() -> u32 {
  90
}

pub(super) fn default_telemetry_ingest_rate_limit() -> u32 {
  600
}

/// Canonical category names. Keep in sync with the admin GUI toggle grid,
/// `docs/dev/server/telemetry.md` §Category-Model, and
/// `application::telemetry::models::Category`.
pub const TELEMETRY_CATEGORIES: &[&str] = &["page_view", "doc_op", "error", "auth", "admin_action", "ai_interaction"];

pub(super) fn default_telemetry_categories() -> HashMap<String, bool> {
  TELEMETRY_CATEGORIES.iter().map(|c| ((*c).to_string(), true)).collect()
}

pub(super) fn default_telemetry_sampling_rates() -> HashMap<String, f32> {
  TELEMETRY_CATEGORIES
    .iter()
    .map(|c| ((*c).to_string(), 1.0_f32))
    .collect()
}

/// Telemetry ingest & retention configuration.
///
/// Design invariants (enforced by tests — see `docs/dev/server/telemetry.md`):
/// - `INV-TEL-03`: `enabled=false` → ingest returns 503.
/// - `INV-TEL-04`: no IPs, e-mails, or names are persisted.
/// - `INV-TEL-05`: user deletion cascades to `telemetry_events.user_id`.
///
/// All GA4 forwarding has been removed (P-Telemetry-A, 2026-04-18): Myoxus
/// is self-hosted, DSGVO-first — no third-party telemetry endpoints.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct TelemetryConfig {
  /// Master switch. When `false` ingest short-circuits with 503 and no event
  /// is persisted; the HotBuffer, dedupe store, and worker jobs stay idle.
  #[serde(default = "default_telemetry_enabled")]
  pub enabled: bool,

  /// CORS allow-list for the `/api/telemetry/collect` endpoint. Any origin
  /// outside this list is rejected at the CORS layer (before the handler).
  /// An empty list falls back to the global `cors.allowed_origins` set.
  #[serde(default, alias = "allowed_origin")]
  pub allowed_origins: Vec<String>,

  /// TTL for the Redis SETNX dedupe key `telemetry:dedupe:<event_id>`.
  /// One hour is enough to cover retry storms and client reconnects without
  /// bloating the key space.
  #[serde(default = "default_telemetry_dedupe_ttl")]
  pub dedupe_ttl_hours: u64,

  /// Maximum distinct event-ids the dedupe layer tracks in memory before
  /// falling back to a cold-check round-trip.
  #[serde(default = "default_telemetry_dedupe_max")]
  pub dedupe_max_entries: u64,

  /// HotBuffer flush threshold. When the buffer crosses this size the
  /// worker flushes immediately instead of waiting for the next tick.
  #[serde(default = "default_telemetry_batch_max")]
  pub batch_max_events: u32,

  /// Cadence of the scheduled flush (`TelemetryFlushJob`). Lower values
  /// shorten the loss window on shutdown at the cost of more DB round-trips.
  #[serde(default = "default_telemetry_flush_interval")]
  pub flush_interval_seconds: u64,

  /// Raw-event retention. The retention job deletes rows older than this.
  /// Keep it short — raw events may still contain indirect identifiers
  /// even after PII stripping.
  #[serde(default = "default_telemetry_retention_raw_days")]
  pub retention_raw_days: u32,

  /// Daily-rollup retention. Rollups have no `user_id`, so this can be
  /// kept longer without DSGVO concern.
  #[serde(default = "default_telemetry_retention_daily_days")]
  pub retention_daily_days: u32,

  /// Per-category enablement. Keys must be one of [`TELEMETRY_CATEGORIES`].
  /// An unknown category is silently dropped *without* flipping to the
  /// default-allow path — add it to the const first.
  #[serde(default = "default_telemetry_categories")]
  pub categories: HashMap<String, bool>,

  /// Per-category sampling rate in `0.0..=1.0`. The filter keeps an event
  /// with probability `rate`; a value outside bounds is clamped.
  #[serde(default = "default_telemetry_sampling_rates")]
  pub sampling_rates: HashMap<String, f32>,

  /// Per-IP DoS throttle on `/api/telemetry/collect`. Independent of auth
  /// rate-limits and `throttle.enabled`, so a logged-in flood still hits this
  /// gate. Counts requests (one batch is one request) in fixed UTC minute
  /// windows. Values below one are clamped to one. Takes effect on restart.
  #[serde(default = "default_telemetry_ingest_rate_limit")]
  pub ingest_rate_limit_per_ip_per_min: u32,
}

impl Default for TelemetryConfig {
  fn default() -> Self {
    Self {
      enabled: default_telemetry_enabled(),
      allowed_origins: Vec::new(),
      dedupe_ttl_hours: default_telemetry_dedupe_ttl(),
      dedupe_max_entries: default_telemetry_dedupe_max(),
      batch_max_events: default_telemetry_batch_max(),
      flush_interval_seconds: default_telemetry_flush_interval(),
      retention_raw_days: default_telemetry_retention_raw_days(),
      retention_daily_days: default_telemetry_retention_daily_days(),
      categories: default_telemetry_categories(),
      sampling_rates: default_telemetry_sampling_rates(),
      ingest_rate_limit_per_ip_per_min: default_telemetry_ingest_rate_limit(),
    }
  }
}

impl TelemetryConfig {
  /// Returns `true` if `category` is both in `categories` AND enabled.
  /// Unknown categories are considered disabled (fail-closed).
  pub fn category_enabled(&self, category: &str) -> bool {
    self.categories.get(category).copied().unwrap_or(false)
  }

  /// Clamped sampling rate for `category`. Unknown categories return `0.0`
  /// (fail-closed — matches `category_enabled`).
  pub fn sampling_rate(&self, category: &str) -> f32 {
    self
      .sampling_rates
      .get(category)
      .copied()
      .map(|v| v.clamp(0.0, 1.0))
      .unwrap_or(0.0)
  }
}

pub(super) fn default_metrics_enabled() -> bool {
  true
}

pub(super) fn default_metrics_prometheus_enabled() -> bool {
  true
}

pub(super) fn default_metrics_persistence_enabled() -> bool {
  true
}

pub(super) fn default_metrics_flush_interval() -> u64 {
  60
}

pub(super) fn default_metrics_retention_raw_days() -> u32 {
  7
}

pub(super) fn default_metrics_retention_daily_days() -> u32 {
  365
}

pub(super) fn default_metrics_label_workspace_id_enabled() -> bool {
  false
}

pub(super) fn default_metrics_cardinality_limit_per_metric() -> u32 {
  10_000
}

/// Canonical business-metric category names.  Keep in sync with the admin GUI
/// toggle grid, `docs/dev/server/metrics.md` §Category-Model, and the event
/// hooks in each service.  Adding a new category here is a two-step change
/// (const + hooks) — the config loader uses this slice for default maps.
pub const METRICS_CATEGORIES: &[&str] = &["auth", "workspace", "doc", "collab", "ai", "pdf_export", "mcp"];

pub(super) fn default_metrics_categories() -> HashMap<String, bool> {
  METRICS_CATEGORIES.iter().map(|c| ((*c).to_string(), true)).collect()
}

/// Persistent business-metrics configuration.
///
/// Design invariants (enforced by tests — see `docs/dev/server/metrics.md`):
/// - `INV-MET-01`: disabled category → business-hook is a no-op.
/// - `INV-MET-02`: existing Prometheus metric names are never renamed.
/// - `INV-MET-06`: cardinality limit is hard-enforced — excess series are
///   dropped and counted in `myoxus_metrics_cardinality_drops_total`.
/// - `INV-MET-07`: `enabled=false` does not affect the process-level
///   `/metrics/prometheus` surface (infrastructure counters always scrape).
///
/// This config is the twin of `TelemetryConfig` but for aggregate counters
/// (no per-event rows, no PII concern).  Business hooks live in the service
/// layer (auth/workspace/doc/collab/ai) and respect the category toggle.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct MetricsConfig {
  /// Master switch. When `false` every business-hook is a no-op and the
  /// flush worker idles.  Process-level Prometheus counters keep scraping.
  #[serde(default = "default_metrics_enabled")]
  pub enabled: bool,

  /// Expose business counters on `/metrics/prometheus`.  Decoupled from
  /// `enabled` so an operator can keep the DB pipeline running while
  /// hiding scrape data (e.g. during a noisy rollout).
  #[serde(default = "default_metrics_prometheus_enabled")]
  pub prometheus_enabled: bool,

  /// Persist recorder snapshots to `metrics_raw` / `metrics_daily`.  Turn
  /// off to run Prometheus-only without the DB tables.
  #[serde(default = "default_metrics_persistence_enabled")]
  pub persistence_enabled: bool,

  /// Cadence of the scheduled flush (`MetricsFlushJob`).  Same trade-off as
  /// telemetry — lower = shorter loss window, more DB writes.
  #[serde(default = "default_metrics_flush_interval")]
  pub flush_interval_seconds: u64,

  /// Raw-metric retention.  Minute-granularity rows age out fast — weekly
  /// trends live in the daily rollups.
  #[serde(default = "default_metrics_retention_raw_days")]
  pub retention_raw_days: u32,

  /// Daily-rollup retention.  A year keeps YoY comparisons useful without
  /// unbounded growth.  Set to `0` to disable daily-rollup pruning.
  #[serde(default = "default_metrics_retention_daily_days")]
  pub retention_daily_days: u32,

  /// Per-category enablement.  Keys must be one of [`METRICS_CATEGORIES`].
  /// Unknown keys are silently treated as disabled (fail-closed).
  #[serde(default = "default_metrics_categories")]
  pub categories: HashMap<String, bool>,

  /// When `true` business hooks may add a `workspace_id` label.  Off by
  /// default — in large deployments this blows past the cardinality limit.
  #[serde(default = "default_metrics_label_workspace_id_enabled")]
  pub label_workspace_id_enabled: bool,

  /// Hard upper bound on distinct label-combinations per metric name.
  /// Beyond this the recorder drops the sample and increments a
  /// `myoxus_metrics_cardinality_drops_total` counter so operators see it
  /// on the Prometheus side (INV-MET-06).
  #[serde(default = "default_metrics_cardinality_limit_per_metric")]
  pub cardinality_limit_per_metric: u32,
}

impl Default for MetricsConfig {
  fn default() -> Self {
    Self {
      enabled: default_metrics_enabled(),
      prometheus_enabled: default_metrics_prometheus_enabled(),
      persistence_enabled: default_metrics_persistence_enabled(),
      flush_interval_seconds: default_metrics_flush_interval(),
      retention_raw_days: default_metrics_retention_raw_days(),
      retention_daily_days: default_metrics_retention_daily_days(),
      categories: default_metrics_categories(),
      label_workspace_id_enabled: default_metrics_label_workspace_id_enabled(),
      cardinality_limit_per_metric: default_metrics_cardinality_limit_per_metric(),
    }
  }
}

impl MetricsConfig {
  /// Returns `true` if `category` is both in `categories` AND enabled.
  /// Unknown categories are considered disabled (fail-closed).
  pub fn category_enabled(&self, category: &str) -> bool {
    self.categories.get(category).copied().unwrap_or(false)
  }
}

// ─── Branding ───────────────────────────────────────────────────────────────

pub(super) fn default_accent_primary() -> String {
  "#1E96EB".to_string()
}

pub(super) fn default_accent_secondary() -> String {
  "#0A6DCA".to_string()
}

pub(super) fn default_logo_url() -> String {
  "/style/logo.svg".to_string()
}

pub(super) fn default_branding_style_dir() -> String {
  "./client-style".to_string()
}

pub(super) fn default_branding_max_upload_mb() -> u64 {
  1 // 1 MB
}

/// Runtime branding configuration: accent colours, logo/product-mark asset
/// URLs, and upload constraints.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct BrandingConfig {
  /// Primary accent colour (CSS hex, e.g. `#1E96EB`).
  #[serde(default = "default_accent_primary")]
  pub accent_primary: String,
  /// Secondary accent colour (CSS hex, e.g. `#0A6DCA`).
  #[serde(default = "default_accent_secondary")]
  pub accent_secondary: String,
  /// Primary accent colour for dark mode (defaults to `accent_primary` if empty).
  #[serde(default)]
  pub accent_primary_dark: String,
  /// Secondary accent colour for dark mode (defaults to `accent_secondary` if empty).
  #[serde(default)]
  pub accent_secondary_dark: String,
  /// URL path to the logo SVG (relative, served by Nginx).
  #[serde(default = "default_logo_url")]
  pub logo_url: String,
  /// URL path to the product-mark SVG (optional).
  #[serde(default)]
  pub product_mark_url: String,
  /// Filesystem directory where uploaded branding assets are written.
  #[serde(default = "default_branding_style_dir")]
  pub style_dir: String,
  /// Maximum upload size in MB for branding assets.
  #[serde(default = "default_branding_max_upload_mb", alias = "max_upload_bytes")]
  pub max_upload_mb: u64,
  // Theme, typography and editor font choices are stored in the server-owned
  // branding tables seeded by `myoxus_infrastructure::branding`.
}

impl Default for BrandingConfig {
  fn default() -> Self {
    Self {
      accent_primary: default_accent_primary(),
      accent_secondary: default_accent_secondary(),
      accent_primary_dark: String::new(),
      accent_secondary_dark: String::new(),
      logo_url: default_logo_url(),
      product_mark_url: String::new(),
      style_dir: default_branding_style_dir(),
      max_upload_mb: default_branding_max_upload_mb(),
    }
  }
}
