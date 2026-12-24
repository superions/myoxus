// SPDX-License-Identifier: AGPL-3.0-or-later
//! Application configuration loading and validation.
//!
//! [`AppConfig`] is the root configuration type. It is loaded by layering
//! YAML files (`default.yaml`, `${RUN_MODE}.yaml`, `local.yaml`) from the
//! `server/config/` directory and then applying `MYOXUS__*` environment
//! variable overrides. Sub-configs cover the database pool, Redis roles,
//! object storage, mail, OAuth providers, runtime auth policy defaults, and
//! feature flags.

use config::{Config, ConfigError};
use myoxus_contracts::effective_config::{CONFIG_REGISTRY, ConfigSourceSnapshot, validate_config_candidate};
pub use myoxus_contracts::oauth_config::{
  OAuthClaimsConfig, OAuthCustomProviderConfig, OAuthGroupMappingConfig, OAuthGroupMappingRuleConfig,
  OAuthMissingGroupsPolicy, OAuthProviderConfig, OAuthSimpleProviderConfig, OAuthUnknownGroupsPolicy,
};
use myoxus_contracts::runtime_config::{
  ServerConfigSources, load_server_config_sources, load_server_config_sources_for_candidate,
};
pub use myoxus_workspace_import::WorkspaceImportConfig;
use serde::{Deserialize, Serialize};
use std::{
  collections::{BTreeMap, HashMap},
  net::SocketAddr,
  path::Path,
  sync::{Mutex, OnceLock},
};

/// Buffer for warning messages emitted before the tracing subscriber is
/// initialized (e.g. during [`AppConfig::load`]).  Call
/// [`drain_startup_warnings`] once after `init_tracing` to re-emit them via
/// `tracing::warn!`.
static STARTUP_WARNINGS: OnceLock<Mutex<Vec<String>>> = OnceLock::new();

fn push_startup_warning(msg: impl Into<String>) {
  let lock = STARTUP_WARNINGS.get_or_init(|| Mutex::new(Vec::new()));
  if let Ok(mut v) = lock.lock() {
    v.push(msg.into());
  }
}

/// Drain all buffered pre-init warnings and emit them via `tracing::warn!`.
/// Call this exactly once, immediately after the tracing subscriber has been
/// registered.
pub fn drain_startup_warnings() {
  if let Some(lock) = STARTUP_WARNINGS.get()
    && let Ok(mut v) = lock.lock()
  {
    for msg in v.drain(..) {
      tracing::warn!("{}", msg);
    }
  }
}

mod auth;
mod compatibility;
mod copilot;
mod git_sync;
mod jobs_worker;
mod pdf_export;
mod publishing;
mod redis_cache;
mod storage_logging;
mod validation;

#[cfg(test)]
mod tests;

pub use auth::{
  AdminI18nConfig, AuditConfig, AuditSiemRuntimeConfig, AuthConfig, CalendarConfig, CalendarWebhookConfig,
  CaptchaConfig, CleanupConfig, ClientConfig, ClientVersionControlConfig, CorsConfig, CryptoConfig, DatabaseConfig,
  DatabasesConfig, DocConfig, DocExperimentalConfig, DocHistoryConfig, DocIngressConfig, DocServiceConfig,
  DocumentGraphConfig, DocumentVersioningConfig, FallbackSmtpConfig, FlagsConfig, HttpConfig, I18nConfig,
  IndexerConfig, JournalConfig, MailConfig, McpConfig, McpOAuthConfig, OAuthConfig, PasswordRequirementsConfig,
  ServerConfig, TemplateRegistryConfig, TemplateRegistryZipLimitsConfig, TemplatesConfig, ThrottleConfig,
  ThrottlePoliciesConfig, ThrottlePolicyConfig, WebSocketConfig, WorkspaceAutomationConfig, WorkspaceConfig,
  resolve_password_reset_ttl_seconds,
};
pub use compatibility::{
  BillingPlan, BillingRecurring, BillingStatus, BillingVariant, CompatibilityBillingConfig,
  CompatibilityBillingLicenseConfig, CompatibilityBillingPortalConfig, CompatibilityBillingPricesConfig,
  CompatibilityBillingSubscriptionConfig, CompatibilityConfig, CompatibilityFeature, CompatibilityFeaturesConfig,
  CompatibilityQuotaConfig, QuotaPlan,
};
pub use copilot::{
  CopilotConfig, CopilotEmbeddingConfig, CopilotExaConfig, CopilotProviderConfig, CopilotProviderKind,
  CopilotUnsplashConfig, TranscriptionConfig,
};
pub use git_sync::{
  GitSyncPolicyConfig, MaterializedGitSyncCaBundle, load_global_ca_bundle, materialize_git_sync_https_ca_bundle,
  validate_git_sync_ca_bundle_relative_path,
};
pub use jobs_worker::{
  JobBackoffConfig, JobConfig, JobQueueDefaults, JobQueuePolicyConfig, JobQueuesConfig, JobRemoveOnFailConfig,
  JobWorkerDefaults, WorkerConfig, WorkerPollingConfig,
};
pub use pdf_export::{PdfExportConfig, PdfExportEdgelessSnapshotConfig, PdfExportLimitsConfig};
pub use publishing::{
  PreviewConfig, PublicPublishingConfig, PublicPublishingPagefindConfig, PublicPublishingSiteShellConfig,
  PublicPublishingSocialCardsConfig,
};
pub use redis_cache::{
  RedisConfig, RedisRole, RedisRoleConfig, RedisRolesConfig, RedisSentinelConfig, RedisSessionCacheConfig,
};
pub use storage_logging::{
  BrandingConfig, LogRotation, LoggingConfig, METRICS_CATEGORIES, MetricsConfig, OtlpTracingConfig, StorageBackend,
  StorageConfig, StorageGcConfig, TELEMETRY_CATEGORIES, TelemetryConfig, TracingConfig,
};

use compatibility::{load_features_file, strip_unsupported_static_features};
#[cfg(test)]
use git_sync::{resolve_git_sync_ca_bundle_below_root, validate_git_sync_ca_bundle};
use validation::{
  sanitize_candidate_validation_error, serialized_config_value_at_path, set_serialized_config_path,
  validate_doc_service_endpoint, validate_tuning_parameters,
};

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct AppConfig {
  /// Sanitized startup-source provenance shared by Admin/runtime projections.
  /// It is populated by [`AppConfig::load`] and never deserialized from YAML.
  #[serde(skip)]
  pub source_snapshot: ConfigSourceSnapshot,
  /// Immutable bootstrap trust injected before network composition. Never
  /// deserialize or reload it from effective configuration or database rows.
  #[serde(skip)]
  pub additional_ca: Option<myoxus_infrastructure::tls::ValidatedCaBundle>,
  pub server: ServerConfig,
  pub database: DatabaseConfig,
  #[serde(default)]
  pub redis: RedisConfig,
  #[serde(default)]
  pub crypto: CryptoConfig,
  #[serde(default)]
  pub throttle: ThrottleConfig,
  #[serde(default)]
  pub auth: AuthConfig,
  pub mail: MailConfig,
  #[serde(default)]
  pub templates: TemplatesConfig,
  pub storage: StorageConfig,
  #[serde(default)]
  pub doc: DocConfig,
  #[serde(default)]
  pub doc_service: DocServiceConfig,
  #[serde(default)]
  pub client: ClientConfig,
  #[serde(default)]
  pub i18n: I18nConfig,
  #[serde(default)]
  pub admin_i18n: AdminI18nConfig,
  pub oauth: OAuthConfig,
  #[serde(default)]
  pub copilot: CopilotConfig,
  #[serde(default)]
  pub transcription: TranscriptionConfig,
  #[serde(default)]
  pub calendar: CalendarConfig,
  #[serde(default)]
  pub job: JobConfig,
  #[serde(default)]
  pub worker: WorkerConfig,
  #[serde(default)]
  pub logging: LoggingConfig,
  #[serde(default)]
  pub tracing: TracingConfig,
  #[serde(default)]
  pub public_publishing: PublicPublishingConfig,
  #[serde(default)]
  pub preview: PreviewConfig,
  #[serde(default)]
  pub compat: CompatibilityConfig,
  #[serde(default)]
  pub mcp: McpConfig,
  #[serde(default)]
  pub indexer: IndexerConfig,
  #[serde(default)]
  pub captcha: CaptchaConfig,
  #[serde(default)]
  pub telemetry: TelemetryConfig,
  #[serde(default)]
  pub websocket: WebSocketConfig,
  #[serde(default)]
  pub flags: FlagsConfig,
  #[serde(default)]
  pub cleanup: CleanupConfig,
  #[serde(default)]
  pub audit: AuditConfig,
  #[serde(default)]
  pub document_versioning: DocumentVersioningConfig,
  #[serde(default)]
  pub metrics: MetricsConfig,
  #[serde(default)]
  pub branding: BrandingConfig,
  #[serde(default)]
  pub git_sync: GitSyncPolicyConfig,
  #[serde(default)]
  pub tls: myoxus_contracts::runtime_config::TlsConfig,
  #[serde(default)]
  pub journal: JournalConfig,
  #[serde(default)]
  pub databases: DatabasesConfig,
  #[serde(default)]
  pub workspace: WorkspaceConfig,
  #[serde(default)]
  pub workspace_automation: WorkspaceAutomationConfig,
  #[serde(default)]
  pub document_graph: DocumentGraphConfig,
  #[serde(default)]
  pub cors: CorsConfig,
  #[serde(default)]
  pub http: HttpConfig,
  #[serde(default)]
  pub template_registry: TemplateRegistryConfig,
  #[serde(default)]
  pub pdf_export: PdfExportConfig,
  #[serde(default)]
  pub cache: crate::cache::CacheConfig,
}

/// Emit a startup warning for each deprecated telemetry key still present
/// in YAML/ENV. The key is silently dropped by serde (unknown to the new
/// struct shape), so without this warning operators would never notice.
///
/// Deprecated in P-Telemetry-A (2026-04-18) — GA4 forwarding removed.
fn warn_deprecated_telemetry_keys(cfg: &Config) {
  for key in &["telemetry.ga4_measurement_id", "telemetry.ga4_api_secret"] {
    if cfg.get::<Option<serde_json::Value>>(key).ok().flatten().is_some() {
      push_startup_warning(format!(
        "[config] deprecated key `{}` is ignored — GA4 forwarding was removed \
         in P-Telemetry-A (2026-04-18). Remove it from your YAML/ENV. See \
         docs/dev/server/telemetry.md for the replacement DSGVO-compliant pipeline.",
        key
      ));
    }
  }
  // `telemetry.allowed_origin` (singular) is renamed to `allowed_origins`.
  // Kept as a serde alias, so it still works, but warn on the old name so
  // it can eventually be cleaned up.
  if cfg
    .get::<Option<serde_json::Value>>("telemetry.allowed_origin")
    .ok()
    .flatten()
    .is_some()
  {
    push_startup_warning(
      "[config] `telemetry.allowed_origin` is deprecated — rename to \
       `telemetry.allowed_origins` (the old name is still accepted as an \
       alias, but will be removed in a future release).",
    );
  }
}

/// Warn when operators still use the pre-P-DB-01 Database config names.
///
/// Serde aliases keep existing deployments bootable, but the emitted runtime
/// config, Admin config registry, queue names and worker jobs use the canonical
/// `database`/`databases` naming. Keeping this warning beside the existing
/// startup-warning path makes YAML and environment drift visible without
/// inventing a second config deprecation system.
fn warn_deprecated_database_config_keys(cfg: &Config) {
  for (deprecated, replacement) in [
    ("database", "databases"),
    ("database", "databases"),
    ("job.queues.workspace-database", "job.queues.database"),
    (
      "worker.polling.database_projection_interval_ms",
      "worker.polling.database_projection_interval_ms",
    ),
  ] {
    if cfg
      .get::<Option<serde_json::Value>>(deprecated)
      .ok()
      .flatten()
      .is_some()
    {
      push_startup_warning(format!(
        "[config] `{deprecated}` is deprecated — rename to `{replacement}`. \
         The old key is accepted as an alias during the P-DB-01 Database naming transition."
      ));
    }
  }
}

impl AppConfig {
  pub fn load() -> Result<Self, ConfigError> {
    let sources = load_server_config_sources()?;
    Self::from_loaded_sources(sources, true)
  }

  /// Resolves configured values for the next startup without applying runtime
  /// changes or performing startup-owned writes (for example secret bootstrap).
  pub(crate) fn configured_baseline() -> Result<Self, ConfigError> {
    Self::from_loaded_sources(load_server_config_sources()?, false)
  }

  fn from_loaded_sources(sources: ServerConfigSources, startup_effects: bool) -> Result<Self, ConfigError> {
    if startup_effects && sources.defaulted_run_mode {
      // SC-L-03: Log when using default RUN_MODE so operators notice missing config.
      // Tracing is not yet initialized here; buffer the message for later emission.
      push_startup_warning("[config] RUN_MODE not set, defaulting to 'development'");
    }
    let base_path = sources.base_path;
    let source_snapshot = sources.source_snapshot;
    let s = sources.config;
    // config's integer deserializer truncates floats. Validate these source
    // values first; ENV supplies decimal strings, YAML supplies JSON numbers.
    for path in [
      "websocket.eio_ping_interval_seconds",
      "websocket.eio_ping_timeout_seconds",
    ] {
      match s.get::<serde_json::Value>(path) {
        Ok(value) => {
          let seconds = value.as_u64().or_else(|| {
            value
              .as_str()
              .filter(|value| !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()))
              .and_then(|value| value.parse::<u64>().ok())
          });
          if seconds.is_none_or(|seconds| seconds == 0) {
            return Err(ConfigError::Message(format!(
              "{path} must be positive integral seconds"
            )));
          }
        }
        Err(ConfigError::NotFound(_)) => {} // The typed field default still applies.
        Err(error) => return Err(error),
      }
    }
    if startup_effects {
      warn_deprecated_telemetry_keys(&s);
      warn_deprecated_database_config_keys(&s);
    }
    if startup_effects && s.get::<serde_json::Value>("copilot.transcription_model").is_ok() {
      push_startup_warning(
        "[config] copilot.transcription_model is deprecated; use transcription.model. This alias does not enable transcription or select a speech endpoint.",
      );
    }
    for descriptor in CONFIG_REGISTRY.iter().filter(|field| {
      field.path.starts_with("transcription.")
        && field.value_type == myoxus_contracts::effective_config::ConfigValueType::Number
    }) {
      if let Ok(value) = s.get::<serde_json::Value>(descriptor.path) {
        let integer = value
          .as_u64()
          .or_else(|| value.as_str().and_then(|value| value.parse::<u64>().ok()));
        if integer.is_none() {
          return Err(ConfigError::Message(format!(
            "{} must be a positive integer",
            descriptor.path
          )));
        }
      }
    }
    let mut cfg: Self = s.try_deserialize()?;
    cfg.source_snapshot = source_snapshot;
    cfg.apply_storage_mb_bytes_migration();
    cfg.load_compat_feature_files(&base_path)?;
    cfg.validate_transcription_config()?;
    cfg.validate_doc_service_endpoint()?;
    cfg.validate_tuning_parameters()?;
    if !(64 * 1024..=64 * 1024 * 1024).contains(&cfg.mcp.document_export_max_bytes) {
      return Err(ConfigError::Message(
        "mcp.documentExportMaxBytes must be between 65536 and 67108864".to_string(),
      ));
    }
    let generated_captcha_key = if startup_effects {
      cfg.bootstrap_captcha_hmac_key()
    } else if cfg.captcha.enabled && cfg.captcha.hmac_key.trim().is_empty() {
      // Real startup materializes a random key before validation. Candidate
      // validation uses a process-local placeholder to exercise the identical
      // typed contract without writing a mirror or consuming randomness.
      cfg.captcha.hmac_key = "candidate-validation-placeholder".to_string();
      false
    } else {
      false
    };
    cfg.validate_captcha_config()?;
    cfg.validate_complete_candidate()?;
    if generated_captcha_key {
      // Publication follows validation of the complete typed configuration.
      // This startup-owned safety net therefore cannot make an overlay visible
      // before the candidate that contains it has passed the startup contract.
      cfg.persist_generated_captcha_hmac_key();
    }
    if startup_effects {
      cfg.warn_default_crypto_key();
    }
    Ok(cfg)
  }

  /// Applies validated database rows at their exact serde paths and rebuilds
  /// the typed startup configuration. Infrastructure connection settings have
  /// already been consumed before this point; every subsequently constructed
  /// service receives this single final snapshot.
  pub fn with_database_overrides(self, overrides: &HashMap<String, serde_json::Value>) -> Result<Self, ConfigError> {
    let source_snapshot = self.source_snapshot.clone();
    let additional_ca = self.additional_ca.clone();
    // The webhook secret is deliberately excluded from every serialized
    // configuration projection. Preserve the trusted YAML/ENV value while
    // rebuilding the public, database-overridable portion of the snapshot.
    let git_sync_webhook_secret = self.git_sync.webhook_secret.clone();
    let mut value = serde_json::to_value(&self)
      .map_err(|error| ConfigError::Message(format!("failed to project typed configuration: {error}")))?;
    for (path, override_value) in overrides {
      if path == "tls.additional_ca_bundle_path" {
        return Err(ConfigError::Message(
          "tls.additional_ca_bundle_path cannot be authored by a database override".to_string(),
        ));
      }
      if path.starts_with("tracing.otlp.") || path.starts_with("redis.sentinel.") {
        return Err(ConfigError::Message(format!(
          "{path} is FileOnly and cannot be authored by a database override"
        )));
      }
      set_serialized_config_path(&mut value, path, override_value.clone())?;
    }
    let mut config: Self = serde_json::from_value(value)
      .map_err(|error| ConfigError::Message(format!("invalid database configuration override: {error}")))?;
    config.source_snapshot = source_snapshot;
    config.additional_ca = additional_ca;
    config.git_sync.webhook_secret = git_sync_webhook_secret;
    config.validate_transcription_config()?;
    config.validate_doc_service_endpoint()?;
    config.validate_tuning_parameters()?;
    config.validate_captcha_config()?;
    config.validate_complete_candidate()?;
    Ok(config)
  }

  /// Validate the shared speech endpoint contract before startup or live publication.
  fn validate_transcription_config(&self) -> Result<(), ConfigError> {
    if !self.transcription.endpoint.is_empty() {
      myoxus_infrastructure::transcription::validate_endpoint(&self.transcription.endpoint)
        .map_err(|message| ConfigError::Message(format!("transcription.endpoint: {message}")))?;
    }
    if self.transcription.model.len() > 256 || self.transcription.model.chars().any(char::is_control) {
      return Err(ConfigError::Message(
        "transcription.model must be at most 256 characters without control characters".into(),
      ));
    }
    if self
      .transcription
      .language
      .as_ref()
      .is_some_and(|value| value.len() > 64 || value.chars().any(char::is_control))
    {
      return Err(ConfigError::Message(
        "transcription.language must be at most 64 characters without control characters".into(),
      ));
    }
    if self
      .transcription
      .api_key
      .as_ref()
      .is_some_and(|value| value.len() > 16_384 || value.chars().any(char::is_control))
    {
      return Err(ConfigError::Message(
        "transcription.api_key must be a valid protected header value".into(),
      ));
    }
    Ok(())
  }

  /// Validates invariants that span multiple registry paths against the final
  /// typed snapshot. This runs both before infrastructure startup and after
  /// database overrides are projected, so out-of-band rows cannot bypass the
  /// same candidate contract enforced by public writers.
  fn validate_complete_candidate(&self) -> Result<(), ConfigError> {
    let serialized = serde_json::to_value(self)
      .map_err(|error| ConfigError::Message(format!("failed to validate typed configuration: {error}")))?;
    let values = CONFIG_REGISTRY
      .iter()
      .filter_map(|descriptor| {
        serialized_config_value_at_path(&serialized, descriptor.path)
          .cloned()
          .map(|value| (descriptor.path.to_string(), value))
      })
      .collect::<BTreeMap<_, _>>();
    validate_config_candidate(&values).map_err(ConfigError::Message)
  }

  /// P-Captcha-A2 / INV-CAPTCHA-08: Safety-net — if captcha is enabled but no
  /// `hmac_key` was provided, generate a cryptographically-strong 32-byte key
  /// (hex-encoded). The caller validates the complete candidate before invoking
  /// the separate persistence step, so the safety net never publishes a key as
  /// part of an otherwise invalid startup overlay.
  fn bootstrap_captcha_hmac_key(&mut self) -> bool {
    if !self.captcha.enabled || !self.captcha.hmac_key.trim().is_empty() {
      return false;
    }
    use rand::RngCore;
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    let key = hex::encode(bytes);
    self.captcha.hmac_key = key;
    true
  }

  /// Mirror a generated key only after the complete startup candidate passed.
  /// When writeback is disabled or fails, startup keeps the validated in-memory
  /// key and reports the operator-visible durability warning below.
  fn persist_generated_captcha_hmac_key(&self) {
    let writeback = myoxus_infrastructure::app_config::try_writeback(&[(
      "captcha.hmac_key".to_string(),
      serde_json::Value::String(self.captcha.hmac_key.clone()),
    )]);
    match writeback {
      myoxus_infrastructure::app_config::WritebackOutcome::Written => push_startup_warning(
        "[captcha] no hmac_key configured — generated a fresh 32-byte key and \
         persisted it to the configured runtime overlay",
      ),
      myoxus_infrastructure::app_config::WritebackOutcome::Unchanged => {}
      myoxus_infrastructure::app_config::WritebackOutcome::Disabled => push_startup_warning(
        "[captcha] no hmac_key configured — generated a fresh 32-byte key \
         in memory only (runtime config writeback is disabled). Set captcha.hmac_key in \
         config or via MYOXUS__CAPTCHA__HMAC_KEY to avoid regenerating on \
         every restart (would invalidate outstanding challenges)",
      ),
      myoxus_infrastructure::app_config::WritebackOutcome::Failed => push_startup_warning(
        "[captcha] CONFIG_WRITEBACK_FAILED — generated a fresh 32-byte key in \
         memory, but the configured runtime overlay could not be updated",
      ),
    }
  }

  /// INV-CAPTCHA-01: `captcha.hmac_key` is mandatory when `captcha.enabled = true`.
  /// INV-CAPTCHA-07 (algo-whitelist): `captcha.algorithm` must be one of the
  /// supported PoW algorithms.
  fn validate_captcha_config(&self) -> Result<(), ConfigError> {
    if !self.captcha.enabled {
      return Ok(());
    }
    if self.captcha.hmac_key.trim().is_empty() {
      return Err(ConfigError::Message(
        "captcha.enabled = true but captcha.hmac_key is empty — set MYOXUS__CAPTCHA__HMAC_KEY \
         (generate via `openssl rand -hex 32`) or disable captcha"
          .to_string(),
      ));
    }
    const ALLOWED_ALGOS: &[&str] = &["SHA-256", "SHA-384", "SHA-512"];
    if !ALLOWED_ALGOS.contains(&self.captcha.algorithm.as_str()) {
      return Err(ConfigError::Message(format!(
        "captcha.algorithm = {:?} is invalid; expected one of {:?}",
        self.captcha.algorithm, ALLOWED_ALGOS
      )));
    }
    if self.captcha.challenge_expires_seconds == 0 {
      return Err(ConfigError::Message(
        "captcha.challenge_expires_seconds must be > 0".to_string(),
      ));
    }
    if self.captcha.max_number == 0 {
      return Err(ConfigError::Message("captcha.max_number must be > 0".to_string()));
    }
    if self.captcha.honeypot_field_name.trim().is_empty() {
      return Err(ConfigError::Message(
        "captcha.honeypot_field_name must not be empty".to_string(),
      ));
    }
    Ok(())
  }

  pub fn bind_addr(&self) -> SocketAddr {
    format!("{}:{}", self.server.host, self.server.port)
      .parse()
      .expect("Invalid bind address")
  }

  fn load_compat_feature_files(&mut self, base_path: &Path) -> Result<(), ConfigError> {
    let user_features = load_features_file(
      base_path,
      &self.compat.features.user_file,
      self.compat.features.user.clone(),
    )?;
    let workspace_features = load_features_file(
      base_path,
      &self.compat.features.workspace_file,
      self.compat.features.workspace.clone(),
    )?;
    self.compat.features.user = user_features;
    self.compat.features.workspace = workspace_features;
    strip_unsupported_static_features(&mut self.compat.features.user);
    strip_unsupported_static_features(&mut self.compat.features.workspace);
    Ok(())
  }

  /// API-RV-09c: Validate `doc_service.endpoint` at startup.
  fn validate_doc_service_endpoint(&self) -> Result<(), ConfigError> {
    validate_doc_service_endpoint(self.doc_service.endpoint.as_deref())
  }

  /// P34-B-03: Validate tuning parameters at startup.
  ///
  /// - Zero timeouts are always fatal (ERROR + reject).
  /// - Values below recommended minimums produce WARN but are accepted.
  fn validate_tuning_parameters(&self) -> Result<(), ConfigError> {
    validate_tuning_parameters(self)
  }

  /// SC-C-03: Warn loudly if the default crypto key is still in use.
  ///
  /// Does NOT refuse to start (would break dev setups) — just emits a WARN.
  fn warn_default_crypto_key(&self) {
    if self.crypto.private_key == "myoxus-change-me-private-key" {
      tracing::warn!("SECURITY: Using default crypto key. Set a unique key in config before production deployment.");
    }
  }

  /// P91-CFG-E-R02: Log storage config MB/Bytes migration status.
  ///
  /// Detect and auto-convert legacy byte-based config values to MB.
  ///
  /// With `#[serde(alias = "…")]` on the MB fields, old YAML keys like
  /// `maxUploadBytes: 536870912` deserialize directly into `max_upload_mb`
  /// — but with the raw byte value.  This method applies a heuristic:
  /// Detect and fix MB fields that actually contain byte values due to serde
  /// aliases (e.g. `maxUploadBytes` → `max_upload_mb`).
  ///
  /// **How it works:**
  /// 1. Serde aliases like `maxUploadBytes` deserialize the raw bytes value
  ///    directly into the `_mb` field (e.g. `max_upload_mb = 10_485_760`).
  /// 2. This method detects suspiciously large values (> 1024) and
  ///    auto-converts them by dividing by 1 048 576 (1 MiB).
  /// 3. Edge cases: values 1025–1 048 575 are ambiguous but treated as bytes
  ///    because no sane MB-based setting would exceed 1 TB.
  /// 4. The minimum output is always 1 MB (never 0) to prevent silent
  ///    zero-configs from integer division truncation.
  ///
  /// Also covers `websocket.max_http_buffer_size_mb` (alias `maxHttpBufferSize`).
  ///
  /// The database side of the Bytes→MB migration is handled separately by
  /// canonical byte-based configuration schema.
  fn apply_storage_mb_bytes_migration(&mut self) {
    const BYTES_TO_MB: u64 = 1_048_576;
    // Values above this threshold are almost certainly bytes, not MB.
    // 1024 MB = 1 GB — a reasonable upper bound for any MB-based setting.
    const THRESHOLD: u64 = 1024;

    // ── StorageConfig fields ──────────────────────────────────────────
    if self.storage.max_upload_mb > THRESHOLD {
      let old = self.storage.max_upload_mb;
      self.storage.max_upload_mb = (old / BYTES_TO_MB).max(1);
      tracing::warn!(
        key = "storage.maxUploadMb",
        old_value = %old,
        new_mb = %self.storage.max_upload_mb,
        "Value looks like bytes, auto-converting to MB. Please update your YAML to use MB-based keys."
      );
    }

    if self.storage.multipart_threshold_mb > THRESHOLD {
      let old = self.storage.multipart_threshold_mb;
      self.storage.multipart_threshold_mb = (old / BYTES_TO_MB).max(1);
      tracing::warn!(
        key = "storage.multipartThresholdMb",
        old_value = %old,
        new_mb = %self.storage.multipart_threshold_mb,
        "Value looks like bytes, auto-converting to MB. Please update your YAML to use MB-based keys."
      );
    }

    if self.storage.min_free_space_mb > THRESHOLD {
      let old = self.storage.min_free_space_mb;
      self.storage.min_free_space_mb = (old / BYTES_TO_MB).max(1);
      tracing::warn!(
        key = "storage.minFreeSpaceMb",
        old_value = %old,
        new_mb = %self.storage.min_free_space_mb,
        "Value looks like bytes, auto-converting to MB. Please update your YAML to use MB-based keys."
      );
    }

    // ── WebSocketConfig field ─────────────────────────────────────────
    if self.websocket.max_http_buffer_size_mb > THRESHOLD {
      let old = self.websocket.max_http_buffer_size_mb;
      self.websocket.max_http_buffer_size_mb = (old / BYTES_TO_MB).max(1);
      tracing::warn!(
        key = "websocket.maxHttpBufferSizeMb",
        old_value = %old,
        new_mb = %self.websocket.max_http_buffer_size_mb,
        "Value looks like bytes, auto-converting to MB. Please update your YAML to use MB-based keys."
      );
    }

    // ── BrandingConfig field ──────────────────────────────────────────
    if self.branding.max_upload_mb > THRESHOLD {
      let old = self.branding.max_upload_mb;
      self.branding.max_upload_mb = (old / BYTES_TO_MB).max(1);
      tracing::warn!(
        key = "branding.maxUploadMb",
        old_value = %old,
        new_mb = %self.branding.max_upload_mb,
        "Value looks like bytes, auto-converting to MB. Please update your YAML to use MB-based key `max_upload_mb`."
      );
    }

    tracing::info!("[config] Storage MB/Bytes migration check complete (P91-CFG-G)");
  }
}

/// API-owned implementation of the narrow startup-validation port used by all
/// configuration writers. The startup schema remains in this module; lower
/// layers receive only success or a sanitized diagnostic.
#[derive(Clone, Copy, Debug, Default)]
pub struct AppConfigStartupValidator;

impl myoxus_application::config_validation::StartupConfigValidator for AppConfigStartupValidator {
  fn validate(&self, candidate: &myoxus_application::config_validation::PreparedConfigCandidate) -> Result<(), String> {
    let sanitize = |error: ConfigError| sanitize_candidate_validation_error(error, candidate);
    let sources =
      load_server_config_sources_for_candidate(candidate.runtime_overlay_yaml.as_deref()).map_err(&sanitize)?;
    let config = AppConfig::from_loaded_sources(sources, false).map_err(&sanitize)?;
    config
      .with_database_overrides(&candidate.database_overrides)
      .map(|_| ())
      .map_err(sanitize)
  }
}
