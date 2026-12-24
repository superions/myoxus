// SPDX-License-Identifier: AGPL-3.0-or-later
//! Startup and live-reload configuration validation and secret redaction helpers.

use std::collections::HashMap;

use config::ConfigError;

use myoxus_application::git_sync::HttpsCertificatePolicy;
use myoxus_contracts::config_document::{ConfigDocumentFormat, decode_config_document};

use super::AppConfig;
use super::auth::{DocIngressConfig, resolve_password_reset_ttl_seconds};
use super::git_sync::validate_git_sync_ca_bundle_relative_path;

pub(super) fn sanitize_candidate_validation_error(
  error: ConfigError,
  candidate: &myoxus_application::config_validation::PreparedConfigCandidate,
) -> String {
  fn collect_strings(value: &serde_json::Value, strings: &mut Vec<String>) {
    match value {
      serde_json::Value::String(value) if !value.is_empty() => strings.push(value.clone()),
      serde_json::Value::Array(values) => values.iter().for_each(|value| collect_strings(value, strings)),
      serde_json::Value::Object(values) => values.values().for_each(|value| collect_strings(value, strings)),
      _ => {}
    }
  }

  let mut message = error.to_string();
  let mut supplied_strings = Vec::new();
  candidate
    .database_overrides
    .values()
    .for_each(|value| collect_strings(value, &mut supplied_strings));
  if let Some(overlay) = candidate.runtime_overlay_yaml.as_deref()
    && let Ok(value) = decode_config_document(overlay, ConfigDocumentFormat::Yaml)
  {
    collect_strings(&value, &mut supplied_strings);
  }
  supplied_strings.sort_by_key(|value| std::cmp::Reverse(value.len()));
  supplied_strings.dedup();
  for value in supplied_strings {
    message = message.replace(&value, "[redacted]");
  }
  redact_double_quoted_values(&message)
}

pub(super) fn redact_double_quoted_values(message: &str) -> String {
  let mut redacted = String::with_capacity(message.len());
  let mut quoted = false;
  for character in message.chars() {
    if character == '"' {
      if quoted {
        redacted.push_str("[redacted]\"");
      } else {
        redacted.push('"');
      }
      quoted = !quoted;
    } else if !quoted {
      redacted.push(character);
    }
  }
  if quoted {
    redacted.push_str("[redacted]");
  }
  redacted
}

pub(super) fn set_serialized_config_path(
  root: &mut serde_json::Value,
  path: &str,
  value: serde_json::Value,
) -> Result<(), ConfigError> {
  let mut segments = path.split('.').peekable();
  let mut current = root;
  while let Some(segment) = segments.next() {
    if segments.peek().is_none() {
      let object = current
        .as_object_mut()
        .ok_or_else(|| ConfigError::Message(format!("configuration parent for `{path}` is not an object")))?;
      // Registered map entries such as `oauth.providers.oidc` may be absent
      // from the file baseline. The final typed deserialization below remains
      // authoritative and rejects a value that does not match the map value.
      object.insert(segment.to_string(), value);
      return Ok(());
    }
    current = current.get_mut(segment).ok_or_else(|| {
      ConfigError::Message(format!(
        "configuration descriptor `{path}` has no typed AppConfig field"
      ))
    })?;
  }
  Err(ConfigError::Message("configuration path must not be empty".to_string()))
}

pub(super) fn serialized_config_value_at_path<'a>(
  root: &'a serde_json::Value,
  path: &str,
) -> Option<&'a serde_json::Value> {
  path.split('.').try_fold(root, |value, segment| value.get(segment))
}

/// API-RV-09c: Validate a `doc_service.endpoint` value at startup to prevent
/// SSRF and accidental credential leakage via cookie forwarding.
///
/// Rules:
/// 1. `None` or empty/whitespace → OK (local mode, no proxy).
/// 2. HTTPS endpoints → allowed.
/// 3. Plain HTTP → only `localhost` / `127.0.0.1` (dev use).
/// 4. Cloud metadata endpoints (169.254.169.254, metadata.google.internal,
///    etc.) → always rejected regardless of scheme.
pub(super) fn validate_doc_service_endpoint(endpoint: Option<&str>) -> Result<(), ConfigError> {
  let endpoint = match endpoint {
    Some(ep) if !ep.trim().is_empty() => ep.trim(),
    _ => return Ok(()),
  };

  // Block cloud metadata / link-local destinations (SSRF targets).
  const BLOCKED_HOSTS: &[&str] = &[
    "169.254.169.254",
    "metadata.google.internal",
    "metadata.goog",
    "100.100.100.200", // Alibaba Cloud metadata
  ];
  let lower = endpoint.to_ascii_lowercase();
  for blocked in BLOCKED_HOSTS {
    if lower.contains(blocked) {
      return Err(ConfigError::Message(format!(
        "doc_service.endpoint points to blocked metadata service ({blocked}): \
         this is a security risk (SSRF). Remove or change the endpoint."
      )));
    }
  }

  // Scheme validation
  let is_https = lower.starts_with("https://");
  let is_localhost_http = lower.starts_with("http://localhost") || lower.starts_with("http://127.0.0.1");

  if !is_https && !is_localhost_http {
    return Err(ConfigError::Message(format!(
      "doc_service.endpoint must use HTTPS (or http://localhost for dev). \
       Got: {endpoint}"
    )));
  }

  tracing::info!(endpoint, "doc_service.endpoint validated (API-RV-09c)");
  Ok(())
}

/// P34-B-03: Validate tuning parameters at startup.
///
/// Fatal (ERROR + reject config): zero timeouts, broadcast capacity below 16.
/// Warning: values below recommended minimums (accepted but logged).
pub(super) fn validate_tuning_parameters(cfg: &AppConfig) -> Result<(), ConfigError> {
  // ── Fatal: truly invalid values ───────────────────────────────────────

  validate_doc_ingress_config(&cfg.doc.ingress)?;

  resolve_password_reset_ttl_seconds(cfg, &HashMap::new())?;

  cfg
    .auth
    .saml
    .validate_complete()
    .map_err(|error| ConfigError::Message(error.to_string()))?;

  validate_otlp_tracing_config(&cfg.tracing.otlp)?;
  validate_redis_sentinel_configs(&cfg.redis)?;

  if cfg.websocket.broadcast_channel_capacity < 16 {
    return Err(ConfigError::Message(format!(
      "websocket.broadcast_channel_capacity must be >= 16, got {}",
      cfg.websocket.broadcast_channel_capacity
    )));
  }

  if !(1..=100).contains(&cfg.websocket.max_connections_per_second_per_client) {
    return Err(ConfigError::Message(format!(
      "websocket.max_connections_per_second_per_client must be between 1 and 100, got {}",
      cfg.websocket.max_connections_per_second_per_client
    )));
  }

  if cfg.storage.io_timeout_seconds == 0 {
    return Err(ConfigError::Message(
      "storage.io_timeout_seconds must be >= 1 (cannot be zero)".to_string(),
    ));
  }

  if !(1..=8_760).contains(&cfg.storage.gc.grace_period_hours) {
    return Err(ConfigError::Message(format!(
      "storage.gc.grace_period_hours must be between 1 and 8760, got {}",
      cfg.storage.gc.grace_period_hours
    )));
  }

  if !(1..=10_000).contains(&cfg.storage.gc.batch_size) {
    return Err(ConfigError::Message(format!(
      "storage.gc.batch_size must be between 1 and 10000, got {}",
      cfg.storage.gc.batch_size
    )));
  }

  if cfg.http.proxy_timeout_seconds == 0 {
    return Err(ConfigError::Message(
      "http.proxy_timeout_seconds must be >= 1 (cannot be zero)".to_string(),
    ));
  }

  if cfg.worker.polling.doc_maintenance_interval_ms < 5000 {
    return Err(ConfigError::Message(format!(
      "worker.polling.doc_maintenance_interval_ms must be >= 5000 (5s minimum), got {}",
      cfg.worker.polling.doc_maintenance_interval_ms
    )));
  }

  if cfg.worker.polling.indexer_auto_index_interval_ms < 5000 {
    return Err(ConfigError::Message(format!(
      "worker.polling.indexer_auto_index_interval_ms must be >= 5000 (5s minimum), got {}",
      cfg.worker.polling.indexer_auto_index_interval_ms
    )));
  }

  if cfg.worker.polling.document_graph_reindex_interval_ms < 5000 {
    return Err(ConfigError::Message(format!(
      "worker.polling.document_graph_reindex_interval_ms must be >= 5000 (5s minimum), got {}",
      cfg.worker.polling.document_graph_reindex_interval_ms
    )));
  }

  if cfg.worker.polling.database_projection_interval_ms < 5000 {
    return Err(ConfigError::Message(format!(
      "worker.polling.database_projection_interval_ms must be >= 5000 (5s minimum), got {}",
      cfg.worker.polling.database_projection_interval_ms
    )));
  }

  if !(1..=20).contains(&cfg.databases.max_reminders_per_user_per_cell) {
    return Err(ConfigError::Message(format!(
      "databases.max_reminders_per_user_per_cell must be between 1 and 20, got {}",
      cfg.databases.max_reminders_per_user_per_cell
    )));
  }
  if !(0..=5_256_000).contains(&cfg.databases.max_reminder_offset_minutes) {
    return Err(ConfigError::Message(format!(
      "databases.max_reminder_offset_minutes must be between 0 and 5256000, got {}",
      cfg.databases.max_reminder_offset_minutes
    )));
  }

  let workspace_import = cfg.workspace.r#import;
  if workspace_import.max_upload_bytes == 0
    || workspace_import.max_expanded_bytes == 0
    || workspace_import.max_archive_entries == 0
    || workspace_import.max_entry_bytes == 0
    || workspace_import.max_compression_ratio == 0
    || workspace_import.max_sqlite_bytes == 0
    || workspace_import.max_documents == 0
    || workspace_import.max_blocks == 0
    || workspace_import.max_databases == 0
    || workspace_import.max_rows_per_database == 0
    || workspace_import.max_cells_per_database == 0
    || workspace_import.max_assets == 0
    || workspace_import.max_asset_bytes == 0
    || workspace_import.staging_retention_hours == 0
    || workspace_import.job_timeout_seconds == 0
    || workspace_import.worker_concurrency == 0
  {
    return Err(ConfigError::Message(
      "workspace.import limits, retention, timeout and worker concurrency must be positive".to_string(),
    ));
  }
  if workspace_import.max_entry_bytes > workspace_import.max_expanded_bytes {
    return Err(ConfigError::Message(
      "workspace.import.max_entry_bytes must not exceed max_expanded_bytes".to_string(),
    ));
  }
  if workspace_import.max_sqlite_bytes > workspace_import.max_upload_bytes {
    return Err(ConfigError::Message(
      "workspace.import.max_sqlite_bytes must not exceed max_upload_bytes".to_string(),
    ));
  }
  if workspace_import.max_asset_bytes > workspace_import.max_expanded_bytes {
    return Err(ConfigError::Message(
      "workspace.import.max_asset_bytes must not exceed max_expanded_bytes".to_string(),
    ));
  }

  if cfg.document_graph.max_graph_nodes == 0
    || cfg.document_graph.max_graph_edges == 0
    || cfg.document_graph.max_occurrences_per_edge == 0
    || cfg.document_graph.max_reindex_batch <= 0
    || cfg.document_graph.max_catch_up_workspaces <= 0
    || cfg.document_graph.preview_max_chars == 0
    || cfg.document_graph.stale_after_seconds <= 0
    || cfg.document_graph.enqueue_delay_ms < 0
    || cfg.document_graph.max_reindex_attempts <= 0
  {
    return Err(ConfigError::Message(
      "document_graph limits must be positive and enqueue_delay_ms must be >= 0".to_string(),
    ));
  }

  if cfg.workspace_automation.max_actions_per_run == 0
    || cfg.workspace_automation.max_runs_per_minute <= 0
    || cfg.workspace_automation.webhook_timeout_seconds == 0
    || cfg.workspace_automation.max_retry_attempts <= 0
  {
    return Err(ConfigError::Message(
      "workspace_automation limits must be positive".to_string(),
    ));
  }

  // ── P36-A: Git sync config validation ────────────────────────────────

  if !(1..=30).contains(&cfg.git_sync.retention_days) {
    return Err(ConfigError::Message(
      "git_sync.retention_days must be an integer in 1..=30".into(),
    ));
  }

  if cfg.git_sync.network_timeout_secs == 0 {
    return Err(ConfigError::Message(
      "git_sync.network_timeout_secs must be >= 1 (cannot be zero)".to_string(),
    ));
  }

  if cfg.git_sync.local_timeout_secs == 0 {
    return Err(ConfigError::Message(
      "git_sync.local_timeout_secs must be >= 1 (cannot be zero)".to_string(),
    ));
  }

  if cfg.git_sync.clone_depth == 0 {
    return Err(ConfigError::Message(
      "git_sync.clone_depth must be >= 1 (cannot be zero)".to_string(),
    ));
  }

  if cfg.git_sync.commit_author_name.trim().is_empty() {
    return Err(ConfigError::Message(
      "git_sync.commit_author_name must not be empty".to_string(),
    ));
  }

  if cfg.git_sync.commit_author_email.trim().is_empty() {
    return Err(ConfigError::Message(
      "git_sync.commit_author_email must not be empty".to_string(),
    ));
  }

  if cfg.git_sync.parallel_conversion_threshold == 0 {
    return Err(ConfigError::Message(
      "git_sync.parallel_conversion_threshold must be >= 1 (cannot be zero)".to_string(),
    ));
  }

  if !matches!(cfg.git_sync.mime_validation_mode.as_str(), "strict" | "warn") {
    return Err(ConfigError::Message(format!(
      "git_sync.mime_validation_mode must be \"strict\" or \"warn\", got \"{}\"",
      cfg.git_sync.mime_validation_mode
    )));
  }

  if cfg.git_sync.https_certificate_policy == HttpsCertificatePolicy::InsecureNoVerify
    && cfg.git_sync.allowed_hosts.iter().all(|host| host.trim().is_empty())
  {
    return Err(ConfigError::Message(
      "git_sync.https_certificate_policy = \"insecure_no_verify\" requires at least one explicit git_sync.allowed_hosts entry"
        .to_string(),
    ));
  }

  if let Some(path) = cfg.git_sync.https_ca_bundle_path.as_deref() {
    validate_git_sync_ca_bundle_relative_path(path).map_err(ConfigError::Message)?;
  }
  if let Some(path) = cfg.tls.additional_ca_bundle_path.as_deref() {
    myoxus_infrastructure::tls::validate_relative_path(path).map_err(ConfigError::Message)?;
  }

  if cfg.git_sync.webhook_allowed
    && cfg
      .git_sync
      .webhook_secret
      .as_deref()
      .is_none_or(|secret| secret.trim().is_empty())
  {
    return Err(ConfigError::Message(
      "git_sync.webhook_allowed = true requires git_sync.webhook_secret to be set via YAML/ENV".to_string(),
    ));
  }

  // ROB-26: lock TTL must be a sane positive value AND must cover the
  // maximum-conceivable sync wall-clock. Reject zero (instant expiry =
  // no lock) and warn on values smaller than `network_timeout_secs`
  // (the lock would expire while a single fetch/push call is still
  // in-flight). Hard-cap at one hour because anything longer is
  // almost certainly a misconfiguration — long-running syncs should
  // be solved by a heartbeat refresh, not by an extreme TTL.
  if cfg.git_sync.lock_ttl_seconds == 0 {
    return Err(ConfigError::Message(
      "git_sync.lock_ttl_seconds must be >= 1 (cannot be zero — lock would expire instantly)".to_string(),
    ));
  }
  if cfg.git_sync.lock_ttl_seconds > 3600 {
    return Err(ConfigError::Message(format!(
      "git_sync.lock_ttl_seconds = {} exceeds 3600s (1h) — long-running syncs should use \
       a heartbeat refresh instead of an extreme TTL",
      cfg.git_sync.lock_ttl_seconds
    )));
  }

  // ── Warnings: unusual but accepted values ─────────────────────────────

  if cfg.storage.io_timeout_seconds < 5 {
    tracing::warn!(
      io_timeout_seconds = cfg.storage.io_timeout_seconds,
      "storage.io_timeout_seconds is below recommended minimum of 5s — S3 operations may time out under load"
    );
  }

  if cfg.http.proxy_timeout_seconds < 5 {
    tracing::warn!(
      proxy_timeout_seconds = cfg.http.proxy_timeout_seconds,
      "http.proxy_timeout_seconds is below recommended minimum of 5s — proxy requests may time out prematurely"
    );
  }

  if cfg.websocket.broadcast_channel_capacity < 256 {
    tracing::warn!(
      broadcast_channel_capacity = cfg.websocket.broadcast_channel_capacity,
      "websocket.broadcast_channel_capacity is below recommended 256 — may drop messages under burst load"
    );
  }

  tracing::info!("tuning parameters validated (P34-B-03)");
  Ok(())
}

pub(super) fn validate_doc_ingress_config(config: &DocIngressConfig) -> Result<(), ConfigError> {
  if config.max_update_bytes().is_none() {
    return Err(ConfigError::Message(format!(
      "doc.ingress.max_update_mb must be greater than zero and fit the host usize, got {}",
      config.max_update_mb
    )));
  }
  Ok(())
}

pub(super) fn validate_otlp_tracing_config(config: &super::OtlpTracingConfig) -> Result<(), ConfigError> {
  if !matches!(config.protocol.as_str(), "http/protobuf" | "http/json") {
    return Err(ConfigError::Message(format!(
      "tracing.otlp.protocol must be \"http/protobuf\" or \"http/json\", got \"{}\"",
      config.protocol
    )));
  }

  if !config.sample_ratio.is_finite() || !(0.0..=1.0).contains(&config.sample_ratio) {
    return Err(ConfigError::Message(format!(
      "tracing.otlp.sample_ratio must be a finite number in 0.0..=1.0, got {}",
      config.sample_ratio
    )));
  }

  for (name, value) in &config.headers {
    if name.trim().is_empty()
      || name.chars().any(|ch| ch.is_control() || ch == ':')
      || value.chars().any(char::is_control)
    {
      return Err(ConfigError::Message(
        "tracing.otlp.headers contains an invalid HTTP header name or value".to_string(),
      ));
    }
  }

  let endpoint = config.endpoint.trim();
  if config.enabled && endpoint.is_empty() {
    return Err(ConfigError::Message(
      "tracing.otlp.endpoint must be set when tracing.otlp.enabled is true".to_string(),
    ));
  }
  if !endpoint.is_empty() {
    let parsed = reqwest::Url::parse(endpoint)
      .map_err(|error| ConfigError::Message(format!("tracing.otlp.endpoint is not a valid URL: {error}")))?;
    if !matches!(parsed.scheme(), "http" | "https") {
      return Err(ConfigError::Message(format!(
        "tracing.otlp.endpoint must use http:// or https://, got scheme \"{}\"",
        parsed.scheme()
      )));
    }
    if parsed.host_str().is_none() {
      return Err(ConfigError::Message(
        "tracing.otlp.endpoint must include a host".to_string(),
      ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
      return Err(ConfigError::Message(
        "tracing.otlp.endpoint must not embed credentials; pass authentication via tracing.otlp.headers".to_string(),
      ));
    }
  }

  if config.enabled && (config.service_name.trim().is_empty() || config.service_name.chars().any(char::is_control)) {
    return Err(ConfigError::Message(
      "tracing.otlp.service_name must be a non-empty string without control characters".to_string(),
    ));
  }

  Ok(())
}

pub(super) fn validate_redis_sentinel_configs(redis: &super::RedisConfig) -> Result<(), ConfigError> {
  fn validate_one(prefix: &str, cfg: &super::RedisSentinelConfig) -> Result<(), ConfigError> {
    if !cfg.is_configured() {
      return Ok(());
    }
    let Some(endpoint) = cfg.to_endpoint() else {
      return Err(ConfigError::Message(format!(
        "{prefix} requires both master_name and at least one node URL"
      )));
    };
    myoxus_infrastructure::tls::redis::RedisConnector::new(
      myoxus_infrastructure::tls::redis::RedisEndpoint::Sentinel(endpoint),
      None,
    )
    .map_err(|error| ConfigError::Message(format!("{prefix}: {error}")))?;
    Ok(())
  }

  validate_one("redis.sentinel", &redis.sentinel)?;
  for (role_name, role_cfg) in [
    ("cache", &redis.roles.cache),
    ("session", &redis.roles.session),
    ("queue", &redis.roles.queue),
    ("socket", &redis.roles.socket),
    ("lock", &redis.roles.lock),
  ] {
    if let Some(sentinel) = &role_cfg.sentinel {
      validate_one(&format!("redis.roles.{role_name}.sentinel"), sentinel)?;
    }
  }
  Ok(())
}
