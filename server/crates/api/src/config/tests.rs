// SPDX-License-Identifier: AGPL-3.0-or-later
//! Unit tests for `AppConfig` loading, defaults, validation, and deprecation warnings.

use super::validation::validate_doc_ingress_config;
use super::*;
use myoxus_application::git_sync::{HttpsCertificatePolicy, SshHostKeyPolicy};
use myoxus_contracts::config_document::{ConfigDocumentFormat, decode_config_document, decode_typed_yaml_document};
use myoxus_pdf_export::ir::{DEFAULT_BODY_FONT_SCALE, DEFAULT_HEADING_FONT_SCALE};
use std::{
  collections::HashMap,
  fs,
  time::{SystemTime, UNIX_EPOCH},
};

#[test]
fn document_history_startup_normalizes_only_positive_legacy_intervals() {
  let legacy: DocHistoryConfig = decode_typed_yaml_document("interval: 30000\n").expect("legacy interval");
  assert!(legacy.enabled);
  assert_eq!(legacy.interval, 900_000);
  let explicit: DocHistoryConfig = decode_typed_yaml_document("interval: 1800000\n").expect("explicit interval");
  assert_eq!(explicit.interval, 1_800_000);
  assert!(decode_typed_yaml_document::<DocHistoryConfig>("interval: 0\n").is_err());
  assert!(decode_typed_yaml_document::<DocHistoryConfig>("interval: 86400001\n").is_err());
}

#[test]
fn oauth_provider_map_preserves_named_runtime_shapes_and_nested_aliases() {
  let oauth: OAuthConfig = serde_json::from_value(serde_json::json!({
    "providers": {
      "google": { "client_id": "google-id", "client_secret": "google-secret" },
      "oidc": {
        "clientId": "oidc-id",
        "clientSecret": "oidc-secret",
        "authUrl": "https://idp.example/authorize",
        "tokenUrl": "https://idp.example/token",
        "userinfoUrl": "https://idp.example/userinfo",
        "claims": { "email_verified": "EmailVerified" },
        "group_mapping": {
          "unknown_groups": "deny_login",
          "mappings": [{
            "provider_group": "Engineering/Admins",
            "target_unit_id": "00000000-0000-0000-0000-000000000001"
          }]
        }
      }
    }
  }))
  .expect("named provider shapes");

  let google = oauth.custom_provider("GOOGLE").expect("Google provider");
  assert_eq!(google.client_id, "google-id");
  assert!(google.auth_url.is_empty());
  assert_eq!(
    oauth.built_in_provider_credentials("google"),
    Some(("google-id", "google-secret"))
  );
  let oidc = oauth.custom_provider("oidc").expect("OIDC provider");
  assert_eq!(oidc.claims.email_verified.as_deref(), Some("EmailVerified"));
  assert_eq!(oidc.group_mapping.unknown_groups, OAuthUnknownGroupsPolicy::DenyLogin);
  assert_eq!(oidc.group_mapping.mappings[0].provider_group, "Engineering/Admins");
}

#[test]
fn oauth_provider_map_rejects_shape_mismatch_without_echoing_values() {
  let error = serde_json::from_value::<OAuthConfig>(serde_json::json!({
    "providers": {
      "github": { "clientId": ["credential-must-not-leak"], "clientSecret": "secret-must-not-leak" }
    }
  }))
  .unwrap_err()
  .to_string();

  assert!(error.contains("clientId"));
  assert!(!error.contains("credential-must-not-leak"));
  assert!(!error.contains("secret-must-not-leak"));
}

#[test]
fn startup_candidate_validates_overlay_before_database_precedence() {
  let candidate = myoxus_application::config_validation::PreparedConfigCandidate {
    database_overrides: HashMap::from([("server.port".to_string(), serde_json::json!(3001))]),
    runtime_overlay_yaml: Some("server:\n  port: hidden-invalid-value\n".to_string()),
  };
  let error =
    myoxus_application::config_validation::StartupConfigValidator::validate(&AppConfigStartupValidator, &candidate)
      .unwrap_err();

  assert!(error.contains("server.port") || error.contains("port"));
  assert!(!error.contains("hidden-invalid-value"));
}

#[test]
fn startup_snapshot_rejects_incoherent_copilot_reasoning_options() {
  let mut config = AppConfig::load().unwrap();
  config.copilot = CopilotConfig::default();
  let provider = config.copilot.providers.get_mut("openai").unwrap();
  provider.models = vec!["model.v1/path".into()];
  provider.model_options = serde_json::from_value(
    serde_json::json!({"model.v1/path":{"reasoning_control":{"type":"reasoning_effort","on":"high","off":"high"}}}),
  )
  .unwrap();
  assert!(config.validate_complete_candidate().is_err());
}

#[test]
fn client_version_default_preserves_the_yrs_027_rollout_boundary() {
  let config = ClientVersionControlConfig::default();
  assert!(config.enabled);
  assert_eq!(config.required_version, ">=0.41.5");
}

#[test]
fn pdf_font_scale_defaults_match_the_renderer_calibration() {
  let config = PdfExportConfig::default();

  assert_eq!(config.heading_font_scale, DEFAULT_HEADING_FONT_SCALE);
  assert_eq!(config.body_font_scale, DEFAULT_BODY_FONT_SCALE);
}

#[test]
fn doc_ingress_defaults_to_32_mib_and_converts_without_overflow() {
  let config = DocIngressConfig::default();
  assert_eq!(config.max_update_mb, 32);
  assert_eq!(config.max_update_bytes(), Some(32 * 1024 * 1024));
  assert_eq!(DocIngressConfig { max_update_mb: 0 }.max_update_bytes(), None);
  assert_eq!(
    DocIngressConfig {
      max_update_mb: u64::MAX
    }
    .max_update_bytes(),
    None
  );
}

#[test]
fn document_decoder_config_defaults_and_database_overrides_are_validated() {
  assert_eq!(DocConfig::default().decoder_concurrency, 8);
  let environment_value = config::Config::builder()
    .set_override("decoder_concurrency", "16")
    .unwrap()
    .build()
    .unwrap();
  assert_eq!(
    environment_value
      .try_deserialize::<DocConfig>()
      .unwrap()
      .decoder_concurrency,
    16
  );
  for source in [
    "decoder_concurrency: 1.5",
    "decoder_concurrency: -1",
    "decoder_concurrency: 0",
  ] {
    let candidate = config::Config::builder()
      .add_source(config::File::from_str(
        &serde_json::to_string(&decode_config_document(source, ConfigDocumentFormat::Yaml).unwrap()).unwrap(),
        config::FileFormat::Json,
      ))
      .build()
      .unwrap();
    assert!(
      candidate.try_deserialize::<DocConfig>().is_err(),
      "invalid source: {source}"
    );
  }
  assert_eq!(
    serde_json::from_value::<DocConfig>(serde_json::json!({}))
      .unwrap()
      .decoder_concurrency,
    8
  );
  let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config/default.yaml");
  let config: AppConfig = decode_typed_yaml_document(&fs::read_to_string(path).unwrap()).unwrap();
  for value in [serde_json::json!(8), serde_json::json!(16), serde_json::json!(32)] {
    let overridden = config
      .clone()
      .with_database_overrides(&HashMap::from([("doc.decoder_concurrency".to_string(), value.clone())]))
      .expect("positive decoder override");
    assert_eq!(overridden.doc.decoder_concurrency as u64, value.as_u64().unwrap());
  }
  for value in [
    serde_json::json!(0),
    serde_json::json!(-1),
    serde_json::json!(1.5),
    serde_json::json!(u64::MAX),
  ] {
    assert!(
      config
        .clone()
        .with_database_overrides(&HashMap::from([("doc.decoder_concurrency".to_string(), value),]))
        .is_err()
    );
  }
}

#[test]
fn doc_ingress_zero_and_overflow_are_startup_errors() {
  assert!(validate_doc_ingress_config(&DocIngressConfig { max_update_mb: 0 }).is_err());
  assert!(
    validate_doc_ingress_config(&DocIngressConfig {
      max_update_mb: u64::MAX
    })
    .is_err()
  );
}

#[test]
fn bundled_default_yaml_keeps_metrics_and_git_sync_enabled() {
  let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config/default.yaml");
  let raw =
    fs::read_to_string(&path).unwrap_or_else(|err| panic!("read bundled default config at {}: {err}", path.display()));

  let cfg: AppConfig = decode_typed_yaml_document(&raw).expect("bundled default.yaml parses as AppConfig");

  assert!(
    cfg.metrics.enabled,
    "server/config/default.yaml must enable metrics for new deployments"
  );
  assert!(
    cfg.git_sync.enabled,
    "server/config/default.yaml must enable git_sync for new deployments"
  );
  assert!(
    cfg.auth.reject_plus_aliases,
    "server/config/default.yaml must reject plus aliases by default for new deployments"
  );
  assert_eq!(
    cfg.cors.allowed_custom_headers,
    CorsConfig::default().allowed_custom_headers,
    "server/config/default.yaml must not drift from the native-client CORS header contract"
  );
}

#[test]
fn every_registered_path_exists_and_has_a_writer_valid_default() {
  let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config/default.yaml");
  let raw = fs::read_to_string(path).expect("read bundled config");
  let mut config: AppConfig = decode_typed_yaml_document(&raw).expect("parse bundled config");
  config.mail.fallback_smtp = Some(FallbackSmtpConfig {
    host: "smtp-fallback.example.test".to_string(),
    port: 587,
    name: None,
    username: None,
    password: None,
    transport: myoxus_infrastructure::mail::SmtpTransportMode::Starttls,
    verify_certificate: true,
    sender: "noreply@example.test".to_string(),
  });
  let mut serialized = serde_json::to_value(config).expect("serialize typed AppConfig");
  let simple_oauth_provider = serde_json::json!({
    "client_id": "client",
    "client_secret": "secret"
  });
  let custom_oauth_provider = serde_json::json!({
    "client_id": "client",
    "client_secret": "secret",
    "auth_url": "https://id.example.test/auth",
    "token_url": "https://id.example.test/token",
    "userinfo_url": "https://id.example.test/userinfo"
  });
  for provider in ["github", "google"] {
    serialized["oauth"]["providers"][provider] = simple_oauth_provider.clone();
  }
  for provider in ["apple", "oidc"] {
    serialized["oauth"]["providers"][provider] = custom_oauth_provider.clone();
  }
  serde_json::from_value::<AppConfig>(serialized.clone())
    .expect("dynamic provider samples remain valid typed AppConfig values");

  let mut missing = Vec::new();
  let mut invalid = Vec::new();
  for descriptor in myoxus_contracts::effective_config::CONFIG_REGISTRY {
    let mut value = &serialized;
    let mut found = true;
    for segment in descriptor.path.split('.') {
      let Some(next) = value.get(segment) else {
        missing.push(descriptor.path);
        found = false;
        break;
      };
      value = next;
    }
    if found
      && descriptor.database_writable()
      && let Err(error) = myoxus_infrastructure::app_config::validate_config_value(descriptor.path, value)
    {
      invalid.push(format!("{}: {error}", descriptor.path));
    }
  }
  assert!(
    missing.is_empty(),
    "registered paths are not exact typed AppConfig serde paths:\n{}",
    missing.join("\n")
  );
  assert!(
    invalid.is_empty(),
    "registered database-writable defaults violate the canonical writer contract:\n{}",
    invalid.join("\n")
  );
}

#[test]
fn workspace_import_defaults_and_global_limit_projection_match_the_locked_contract() {
  let config = WorkspaceImportConfig::default();
  assert_eq!(config.max_upload_bytes, 2_147_483_648);
  assert_eq!(config.max_expanded_bytes, 8_589_934_592);
  assert_eq!(config.max_archive_entries, 100_000);
  assert_eq!(config.max_entry_bytes, 2_147_483_648);
  assert_eq!(config.max_compression_ratio, 200);
  assert_eq!(config.max_sqlite_bytes, 2_147_483_648);
  assert_eq!(config.max_documents, 100_000);
  assert_eq!(config.max_blocks, 5_000_000);
  assert_eq!(config.max_databases, 10_000);
  assert_eq!(config.max_rows_per_database, 1_000_000);
  assert_eq!(config.max_cells_per_database, 20_000_000);
  assert_eq!(config.max_assets, 250_000);
  assert_eq!(config.max_asset_bytes, 6_442_450_944);
  assert_eq!(config.staging_retention_hours, 24);
  assert_eq!(config.job_timeout_seconds, 7_200);
  assert_eq!(config.worker_concurrency, 1);

  let storage: StorageConfig =
    decode_typed_yaml_document("backend: local\nmax_upload_mb: 64\n").expect("minimal storage config");
  let websocket: WebSocketConfig =
    decode_typed_yaml_document("max_http_buffer_size_mb: 32\n").expect("minimal WebSocket config");
  let databases = DatabasesConfig {
    max_fields_per_database: 17,
    max_views_per_database: 9,
    ..DatabasesConfig::default()
  };
  let limits = config.decoder_limits(
    storage.max_upload_bytes(),
    websocket.max_http_buffer_size(),
    databases.max_fields_per_database,
    databases.max_views_per_database,
  );
  assert_eq!(limits.max_upload_bytes, 64 * 1_048_576);
  assert_eq!(limits.max_entry_bytes, limits.max_upload_bytes);
  assert_eq!(limits.max_sqlite_bytes, limits.max_upload_bytes);
  assert_eq!(limits.max_document_bytes, 32 * 1_048_576);
  assert_eq!(limits.max_asset_bytes, config.max_asset_bytes);
  assert_eq!(limits.max_fields_per_database, 17);
  assert_eq!(limits.max_views_per_database, 9);
}

#[test]
fn workspace_import_config_rejects_zero_and_crossed_resource_limits() {
  let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config/default.yaml");
  let raw = fs::read_to_string(path).expect("read bundled config");
  let mut cfg: AppConfig = decode_typed_yaml_document(&raw).expect("parse bundled config");

  cfg.workspace.r#import.max_documents = 0;
  assert!(validate_tuning_parameters(&cfg).is_err());
  cfg.workspace.r#import = WorkspaceImportConfig::default();
  cfg.workspace.r#import.max_entry_bytes = cfg.workspace.r#import.max_expanded_bytes + 1;
  assert!(validate_tuning_parameters(&cfg).is_err());
  cfg.workspace.r#import = WorkspaceImportConfig::default();
  cfg.workspace.r#import.max_sqlite_bytes = cfg.workspace.r#import.max_upload_bytes + 1;
  assert!(validate_tuning_parameters(&cfg).is_err());
  cfg.workspace.r#import = WorkspaceImportConfig::default();
  cfg.workspace.r#import.max_asset_bytes = cfg.workspace.r#import.max_expanded_bytes + 1;
  assert!(validate_tuning_parameters(&cfg).is_err());
}

#[test]
fn auth_config_rejects_plus_aliases_by_default_and_allows_yaml_override() {
  let raw_without_auth = r#"
server:
  port: 3001
  host: "0.0.0.0"
  origin: "http://localhost:3001"
  session_ttl: 1296000
  session_ttr: 604800
database: { url: "postgres://localhost/a" }
redis: { url: "redis://localhost:6379", namespace: "myoxus" }
mail:
  sender: "noreply@test"
  smtp_port: 587
storage:
  backend: "local"
oauth:
  google_client_id: null
  google_client_secret: null
  github_client_id: null
  github_client_secret: null
"#;

  let default_cfg: AppConfig = decode_typed_yaml_document(raw_without_auth).expect("config without auth parses");
  assert!(
    default_cfg.auth.reject_plus_aliases,
    "missing auth.reject_plus_aliases must use the typed secure default"
  );
  assert_eq!(
    default_cfg.auth.password_reset_ttl_seconds,
    myoxus_application::auth::DEFAULT_PASSWORD_RESET_TTL_SECONDS
  );

  let raw_with_override =
    format!("{raw_without_auth}\nauth:\n  reject_plus_aliases: false\n  password_reset_ttl_seconds: 900\n");
  let override_cfg: AppConfig =
    decode_typed_yaml_document(&raw_with_override).expect("config with auth override parses");
  assert!(
    !override_cfg.auth.reject_plus_aliases,
    "explicit auth.reject_plus_aliases: false must remain a valid admin/operator override"
  );
  assert_eq!(override_cfg.auth.password_reset_ttl_seconds, 900);
}

#[test]
fn password_reset_ttl_resolves_restart_bound_database_override_with_strict_bounds() {
  let config = AppConfig::load().expect("test config");
  let mut overrides = HashMap::new();
  overrides.insert("auth.password_reset_ttl_seconds".to_string(), serde_json::json!(600));
  assert_eq!(
    resolve_password_reset_ttl_seconds(&config, &overrides).expect("valid override"),
    600
  );

  overrides.insert("auth.password_reset_ttl_seconds".to_string(), serde_json::json!(299));
  assert!(resolve_password_reset_ttl_seconds(&config, &overrides).is_err());
  overrides.insert("auth.password_reset_ttl_seconds".to_string(), serde_json::json!("1800"));
  assert!(resolve_password_reset_ttl_seconds(&config, &overrides).is_err());
}

#[test]
fn copilot_config_defaults_when_missing() {
  let raw = r#"
server:
  port: 3001
  host: "0.0.0.0"
  origin: "http://localhost:3001"
  session_ttl: 1296000
  session_ttr: 604800
database: { url: "postgres://localhost/a" }
redis: { url: "redis://localhost:6379", namespace: "myoxus" }
mail:
  sender: "noreply@test"
  smtp_port: 587
storage:
  backend: "local"
oauth:
  google_client_id: null
  google_client_secret: null
  github_client_id: null
  github_client_secret: null
"#;
  let cfg: AppConfig = decode_typed_yaml_document(raw).expect("config parse");
  assert_eq!(cfg.copilot.default_provider, "openai");
  assert!(cfg.copilot.providers.contains_key("openai"));
  assert!(cfg.copilot.providers.contains_key("local"));
  assert_eq!(cfg.copilot.request_timeout_ms, 30_000);
}

#[test]
fn copilot_config_parses_provider_overrides() {
  let raw = r#"
server:
  port: 3001
  host: "0.0.0.0"
  origin: "http://localhost:3001"
  session_ttl: 1296000
  session_ttr: 604800
database: { url: "postgres://localhost/a" }
redis: { url: "redis://localhost:6379", namespace: "myoxus" }
mail:
  sender: "noreply@test"
  smtp_port: 587
storage:
  backend: "local"
oauth:
  google_client_id: null
  google_client_secret: null
  github_client_id: null
  github_client_secret: null
copilot:
  default_provider: "custom"
  fallback_providers: ["openai"]
  request_timeout_ms: 45000
  providers:
    custom:
      enabled: true
      kind: custom
      endpoint: "https://llm.example/v1"
      api_key: "env:COPILOT_CUSTOM_API_KEY"
      models: ["my-model-1"]
      timeout_ms: 120000
"#;
  let cfg: AppConfig = decode_typed_yaml_document(raw).expect("config parse");
  assert_eq!(cfg.copilot.default_provider, "custom");
  assert_eq!(cfg.copilot.fallback_providers, vec!["openai".to_string()]);
  assert_eq!(cfg.copilot.request_timeout_ms, 45_000);
  let custom = cfg.copilot.providers.get("custom").expect("custom provider");
  assert!(custom.enabled);
  assert_eq!(custom.kind, CopilotProviderKind::Custom);
  assert_eq!(custom.timeout_ms, 120_000);
}

#[test]
fn redis_config_defaults_when_missing() {
  let raw = r#"
server:
  port: 3001
  host: "0.0.0.0"
  origin: "http://localhost:3001"
  session_ttl: 1296000
  session_ttr: 604800
database: { url: "postgres://localhost/a" }
mail:
  sender: "noreply@test"
  smtp_port: 587
storage:
  backend: "local"
oauth:
  google_client_id: null
  google_client_secret: null
  github_client_id: null
  github_client_secret: null
"#;
  let cfg: AppConfig = decode_typed_yaml_document(raw).expect("config parse");
  assert!(cfg.redis.url.is_none());
  assert_eq!(cfg.redis.namespace, "myoxus");
  assert_eq!(cfg.redis.role_namespace(RedisRole::Cache), "myoxus:cache");
  assert_eq!(cfg.redis.role_namespace(RedisRole::Session), "myoxus:session");
  assert_eq!(cfg.redis.role_namespace(RedisRole::Queue), "myoxus:queue");
  assert_eq!(cfg.redis.role_namespace(RedisRole::Socket), "myoxus:socket");
  assert_eq!(cfg.redis.role_namespace(RedisRole::Lock), "myoxus:lock");
  assert!(cfg.redis.session_cache.enabled);
  assert_eq!(cfg.redis.session_cache.ttl_seconds, 300);
  assert!(!cfg.redis.has_url());
}

#[test]
fn redis_session_cache_parses_override() {
  let raw = r#"
server:
  port: 3001
  host: "0.0.0.0"
  origin: "http://localhost:3001"
  session_ttl: 1296000
  session_ttr: 604800
database: { url: "postgres://localhost/a" }
redis:
  url: "redis://localhost:6379"
  namespace: "myoxus"
  session_cache:
    enabled: false
    ttl_seconds: 42
mail:
  sender: "noreply@test"
  smtp_port: 587
storage:
  backend: "local"
oauth:
  google_client_id: null
  google_client_secret: null
  github_client_id: null
  github_client_secret: null
"#;
  let cfg: AppConfig = decode_typed_yaml_document(raw).expect("config parse");
  assert!(!cfg.redis.session_cache.enabled);
  assert_eq!(cfg.redis.session_cache.ttl_seconds, 42);
}

#[test]
fn redis_roles_parse_url_and_namespace_overrides() {
  let raw = r#"
server:
  port: 3001
  host: "0.0.0.0"
  origin: "http://localhost:3001"
  session_ttl: 1296000
  session_ttr: 604800
database: { url: "postgres://localhost/a" }
redis:
  enabled: true
  namespace: "myoxus"
  roles:
    session:
      url: "redis://localhost:6380/2"
      namespace: "myoxus-session"
    lock:
      namespace: "myoxus-lock"
mail:
  sender: "noreply@test"
  smtp_port: 587
storage:
  backend: "local"
oauth:
  google_client_id: null
  google_client_secret: null
  github_client_id: null
  github_client_secret: null
"#;
  let cfg: AppConfig = decode_typed_yaml_document(raw).expect("config parse");
  assert_eq!(
    cfg.redis.role_url(RedisRole::Session),
    Some("redis://localhost:6380/2".to_string())
  );
  assert_eq!(cfg.redis.role_namespace(RedisRole::Session), "myoxus-session");
  assert_eq!(cfg.redis.role_namespace(RedisRole::Lock), "myoxus-lock");
  assert_eq!(cfg.redis.role_namespace(RedisRole::Queue), "myoxus:queue");
  // Redis namespace resolution works correctly regardless of per-role URL overrides
  assert_eq!(cfg.redis.role_namespace(RedisRole::Queue), "myoxus:queue");
}

#[test]
fn storage_config_min_free_space_defaults_to_zero() {
  let raw = r#"
server:
  port: 3001
  host: "0.0.0.0"
  origin: "http://localhost:3001"
  session_ttl: 1296000
  session_ttr: 604800
database: { url: "postgres://localhost/a" }
mail:
  sender: "noreply@test"
  smtp_port: 587
storage:
  backend: "local"
oauth:
  google_client_id: null
  google_client_secret: null
  github_client_id: null
  github_client_secret: null
"#;
  let cfg: AppConfig = decode_typed_yaml_document(raw).expect("config parse");
  assert_eq!(cfg.storage.min_free_space_mb, 0);
  assert_eq!(cfg.storage.min_free_space_bytes(), 0);
}

#[test]
fn storage_config_parses_min_free_space_override() {
  let raw = r#"
server:
  port: 3001
  host: "0.0.0.0"
  origin: "http://localhost:3001"
  session_ttl: 1296000
  session_ttr: 604800
database: { url: "postgres://localhost/a" }
mail:
  sender: "noreply@test"
  smtp_port: 587
storage:
  backend: "local"
  min_free_space_mb: 1
oauth:
  google_client_id: null
  google_client_secret: null
  github_client_id: null
  github_client_secret: null
"#;
  let cfg: AppConfig = decode_typed_yaml_document(raw).expect("config parse");
  assert_eq!(cfg.storage.min_free_space_mb, 1);
  assert_eq!(cfg.storage.min_free_space_bytes(), 1_048_576);
}

#[test]
fn logging_config_defaults_when_missing() {
  let raw = r#"
server:
  port: 3001
  host: "0.0.0.0"
  origin: "http://localhost:3001"
  session_ttl: 1296000
  session_ttr: 604800
database: { url: "postgres://localhost/a" }
mail:
  sender: "noreply@test"
  smtp_port: 587
storage:
  backend: "local"
oauth:
  google_client_id: null
  google_client_secret: null
  github_client_id: null
  github_client_secret: null
"#;
  let cfg: AppConfig = decode_typed_yaml_document(raw).expect("config parse");
  // Default includes per-module directives (noisy deps at warn)
  assert!(
    cfg.logging.level.starts_with("info"),
    "level must start with 'info', got: {}",
    cfg.logging.level
  );
  assert!(
    cfg.logging.level.contains("sqlx::query=warn"),
    "level must suppress sqlx at warn"
  );
  assert_eq!(cfg.logging.rotation, LogRotation::Daily);
  assert_eq!(cfg.logging.max_files, 7);
  assert!(cfg.logging.file_path.is_none());
}

#[test]
fn logging_config_parses_file_and_rotation() {
  let raw = r#"
server:
  port: 3001
  host: "0.0.0.0"
  origin: "http://localhost:3001"
  session_ttl: 1296000
  session_ttr: 604800
database: { url: "postgres://localhost/a" }
mail:
  sender: "noreply@test"
  smtp_port: 587
storage:
  backend: "local"
oauth:
  google_client_id: null
  google_client_secret: null
  github_client_id: null
  github_client_secret: null
logging:
  level: "debug"
  file_path: "./logs/myoxus.log"
  rotation: "hourly"
  max_files: 12
"#;
  let cfg: AppConfig = decode_typed_yaml_document(raw).expect("config parse");
  assert_eq!(cfg.logging.level, "debug");
  assert_eq!(cfg.logging.rotation, LogRotation::Hourly);
  assert_eq!(cfg.logging.max_files, 12);
  assert_eq!(cfg.logging.file_path.as_deref(), Some("./logs/myoxus.log"));
}

#[test]
fn compat_config_defaults_to_pro_quota_plan() {
  let raw = r#"
server:
  port: 3001
  host: "0.0.0.0"
  origin: "http://localhost:3001"
  session_ttl: 1296000
  session_ttr: 604800
database: { url: "postgres://localhost/a" }
mail:
  sender: "noreply@test"
  smtp_port: 587
storage:
  backend: "local"
oauth:
  google_client_id: null
  google_client_secret: null
  github_client_id: null
  github_client_secret: null
"#;
  let cfg: AppConfig = decode_typed_yaml_document(raw).expect("config parse");
  assert_eq!(cfg.compat.quota_plan, QuotaPlan::Pro);
  assert_eq!(cfg.compat.quota.blob_limit, i32::MAX);
  assert_eq!(cfg.compat.quota.storage_quota, i64::MAX);
  assert_eq!(cfg.compat.quota.history_period, i32::MAX);
  assert_eq!(cfg.compat.quota.member_limit, i32::MAX);
  assert_eq!(cfg.compat.quota.copilot_limit, i64::MAX);
  assert_eq!(cfg.compat.quota.copilot_used, 0);
  assert_eq!(cfg.compat.billing.plan, BillingPlan::SelfHostedTeam);
  assert_eq!(cfg.compat.billing.recurring, BillingRecurring::Lifetime);
  assert_eq!(cfg.compat.billing.subscription.default_status, BillingStatus::Active);
  assert_eq!(cfg.compat.billing.subscription.cancel_status, BillingStatus::Canceled);
  assert!(
    cfg.compat.features.user.is_empty(),
    "static default user features must not reintroduce plan or quota flags"
  );
  assert!(
    cfg.compat.features.workspace.is_empty(),
    "static default workspace features must not reintroduce plan or quota flags"
  );
}

#[test]
fn compat_config_parses_quota_plan_override() {
  let raw = r#"
server:
  port: 3001
  host: "0.0.0.0"
  origin: "http://localhost:3001"
  session_ttl: 1296000
  session_ttr: 604800
database: { url: "postgres://localhost/a" }
mail:
  sender: "noreply@test"
  smtp_port: 587
storage:
  backend: "local"
oauth:
  google_client_id: null
  google_client_secret: null
  github_client_id: null
  github_client_secret: null
compat:
  quota_plan: "unlimited"
  quota:
    blob_limit: 2048
    storage_quota: 999999
    history_period: 365
    member_limit: 500
    copilot_limit: 4200
    copilot_used: 7
"#;
  let cfg: AppConfig = decode_typed_yaml_document(raw).expect("config parse");
  assert_eq!(cfg.compat.quota_plan, QuotaPlan::Unlimited);
  assert_eq!(cfg.compat.quota.blob_limit, 2048);
  assert_eq!(cfg.compat.quota.storage_quota, 999999);
  assert_eq!(cfg.compat.quota.history_period, 365);
  assert_eq!(cfg.compat.quota.member_limit, 500);
  assert_eq!(cfg.compat.quota.copilot_limit, 4200);
  assert_eq!(cfg.compat.quota.copilot_used, 7);
}

#[test]
fn compat_config_parses_billing_override() {
  let raw = r#"
server:
  port: 3001
  host: "0.0.0.0"
  origin: "http://localhost:3001"
  session_ttl: 1296000
  session_ttr: 604800
database: { url: "postgres://localhost/a" }
mail:
  sender: "noreply@test"
  smtp_port: 587
storage:
  backend: "local"
oauth:
  google_client_id: null
  google_client_secret: null
  github_client_id: null
  github_client_secret: null
compat:
  billing:
    plan: "pro"
    recurring: "yearly"
    currency: "EUR"
    prices:
      type: "custom"
      amount: 1999
      yearly_amount: 999
      lifetime_amount: 29999
    subscription:
      id: "cfg-sub"
      default_status: "paused"
      cancel_status: "canceled"
      variant: "ea"
    license:
      quantity: 42
      recurring: "monthly"
      variant: "ea"
    portal:
      checkout_path: "/checkout"
      customer_portal_path: "/portal"
"#;
  let cfg: AppConfig = decode_typed_yaml_document(raw).expect("config parse");
  assert_eq!(cfg.compat.billing.plan, BillingPlan::Pro);
  assert_eq!(cfg.compat.billing.recurring, BillingRecurring::Yearly);
  assert_eq!(cfg.compat.billing.currency, "EUR");
  assert_eq!(cfg.compat.billing.prices.type_name, "custom");
  assert_eq!(cfg.compat.billing.prices.amount, Some(1999));
  assert_eq!(cfg.compat.billing.subscription.id, "cfg-sub");
  assert_eq!(cfg.compat.billing.subscription.default_status, BillingStatus::Paused);
  assert_eq!(cfg.compat.billing.license.quantity, 42);
  assert_eq!(cfg.compat.billing.license.recurring, BillingRecurring::Monthly);
  assert_eq!(cfg.compat.billing.portal.checkout_path, "/checkout");
  assert_eq!(cfg.compat.billing.portal.customer_portal_path, "/portal");
}

#[test]
fn load_features_file_parses_yaml_features() {
  let ts = SystemTime::now()
    .duration_since(UNIX_EPOCH)
    .expect("time went backwards")
    .as_nanos();
  let dir = std::env::temp_dir().join(format!("myoxus-config-test-{ts}"));
  fs::create_dir_all(&dir).expect("create temp dir");
  let file_path = dir.join("features.user.yaml");
  fs::write(
    &file_path,
    r#"
features:
  - ProPlan
  - UnlimitedWorkspace
  - UnlimitedCopilot
  - ProPlan
  - EarlyAccess
"#,
  )
  .expect("write test file");
  let parsed =
    load_features_file(&dir, "features.user.yaml", vec![CompatibilityFeature::FreePlan]).expect("parse file");
  assert_eq!(
    parsed,
    vec![
      CompatibilityFeature::UnlimitedCopilot,
      CompatibilityFeature::EarlyAccess
    ]
  );
  let _ = fs::remove_dir_all(&dir);
}

#[test]
fn load_features_file_keeps_empty_feature_files_empty() {
  let ts = SystemTime::now()
    .duration_since(UNIX_EPOCH)
    .expect("time went backwards")
    .as_nanos();
  let dir = std::env::temp_dir().join(format!("myoxus-config-test-empty-{ts}"));
  fs::create_dir_all(&dir).expect("create temp dir");
  fs::write(dir.join("features.workspace.yaml"), "features: []").expect("write test file");
  let parsed = load_features_file(
    &dir,
    "features.workspace.yaml",
    vec![CompatibilityFeature::TeamPlan, CompatibilityFeature::TeamPlan],
  )
  .expect("parse file");
  assert!(
    parsed.is_empty(),
    "an explicit empty static feature file is the neutral product default"
  );
  let _ = fs::remove_dir_all(&dir);
}

#[test]
fn load_features_file_strips_admin_from_static_sets() {
  let ts = SystemTime::now()
    .duration_since(UNIX_EPOCH)
    .expect("time went backwards")
    .as_nanos();
  let dir = std::env::temp_dir().join(format!("myoxus-config-test-admin-{ts}"));
  fs::create_dir_all(&dir).expect("create temp dir");
  fs::write(
    dir.join("features.user.yaml"),
    r#"
features:
  - Admin
  - ProPlan
  - UnlimitedCopilot
  - Manager
"#,
  )
  .expect("write test file");
  let parsed = load_features_file(
    &dir,
    "features.user.yaml",
    vec![CompatibilityFeature::Admin, CompatibilityFeature::ProPlan],
  )
  .expect("parse file");
  assert_eq!(
    parsed,
    vec![CompatibilityFeature::UnlimitedCopilot, CompatibilityFeature::Manager]
  );
  let _ = fs::remove_dir_all(&dir);
}

// --- API-RV-09c: doc_service.endpoint startup validation ---

/// Helper: validate a doc_service endpoint value.
fn validate_endpoint(endpoint: Option<&str>) -> Result<(), ConfigError> {
  super::validate_doc_service_endpoint(endpoint)
}

#[test]
fn doc_service_endpoint_none_is_ok() {
  assert!(validate_endpoint(None).is_ok());
}

#[test]
fn doc_service_endpoint_empty_is_ok() {
  assert!(validate_endpoint(Some("")).is_ok());
  assert!(validate_endpoint(Some("  ")).is_ok());
}

#[test]
fn doc_service_endpoint_https_is_ok() {
  assert!(validate_endpoint(Some("https://doc.example.com")).is_ok());
  assert!(validate_endpoint(Some("https://10.0.0.5:8443/docs")).is_ok());
}

#[test]
fn doc_service_endpoint_localhost_http_is_ok() {
  assert!(validate_endpoint(Some("http://localhost:3000")).is_ok());
  assert!(validate_endpoint(Some("http://127.0.0.1:3000")).is_ok());
}

#[test]
fn doc_service_endpoint_plain_http_rejected() {
  let err = validate_endpoint(Some("http://doc.internal:3000")).unwrap_err();
  let msg = err.to_string();
  assert!(msg.contains("must use HTTPS"), "unexpected error: {msg}");
}

#[test]
fn doc_service_endpoint_aws_metadata_rejected() {
  let err = validate_endpoint(Some("http://169.254.169.254/latest/meta-data/")).unwrap_err();
  let msg = err.to_string();
  assert!(msg.contains("blocked metadata service"), "unexpected error: {msg}");
}

#[test]
fn doc_service_endpoint_gcp_metadata_rejected() {
  let err = validate_endpoint(Some("http://metadata.google.internal/computeMetadata/v1/")).unwrap_err();
  let msg = err.to_string();
  assert!(msg.contains("blocked metadata service"), "unexpected error: {msg}");
}

#[test]
fn doc_service_endpoint_metadata_blocked_even_with_https() {
  // HTTPS to a metadata endpoint is still suspicious/blocked
  let err = validate_endpoint(Some("https://169.254.169.254/")).unwrap_err();
  assert!(err.to_string().contains("blocked metadata service"));
}

#[test]
fn doc_service_endpoint_alibaba_metadata_rejected() {
  let err = validate_endpoint(Some("http://100.100.100.200/latest/meta-data/")).unwrap_err();
  assert!(err.to_string().contains("blocked metadata service"));
}

// ── P34-B-03: Tuning parameter validation ───────────────────────────

/// Build a minimal AppConfig with defaults overridden for specific tuning
/// fields. Only `validate_tuning_parameters` reads these fields, so
/// everything else can use dummy values.
fn make_tuning_cfg(
  broadcast_cap: usize,
  io_timeout: u64,
  proxy_timeout: u64,
  doc_maint_ms: u64,
  indexer_ms: u64,
  database_projection_ms: u64,
) -> AppConfig {
  // Parse the minimum valid YAML and then patch the tuning fields.
  let yaml = r#"
server:
  host: "127.0.0.1"
  port: 3001
  origin: "http://localhost:3010"
  session_ttl: 86400
  session_ttr: 3600
database:
  url: "postgres://localhost/test"
mail:
  sender: "noreply@test.local"
  smtp_port: 587
storage:
  backend: local
oauth:
  providers: {}
"#;
  let s = config::Config::builder()
    .add_source(config::File::from_str(
      &serde_json::to_string(&decode_config_document(yaml, ConfigDocumentFormat::Yaml).expect("decode test config"))
        .expect("serialize test config"),
      config::FileFormat::Json,
    ))
    .build()
    .expect("build test config");
  let mut cfg: AppConfig = s.try_deserialize().expect("deserialize test config");
  cfg.websocket.broadcast_channel_capacity = broadcast_cap;
  cfg.storage.io_timeout_seconds = io_timeout;
  cfg.http.proxy_timeout_seconds = proxy_timeout;
  cfg.worker.polling.doc_maintenance_interval_ms = doc_maint_ms;
  cfg.worker.polling.indexer_auto_index_interval_ms = indexer_ms;
  cfg.worker.polling.database_projection_interval_ms = database_projection_ms;
  cfg
}

#[test]
fn tuning_defaults_pass_validation() {
  let cfg = make_tuning_cfg(4096, 15, 10, 120_000, 30_000, 30_000);
  assert!(super::validate_tuning_parameters(&cfg).is_ok());
}

#[test]
fn tuning_broadcast_capacity_below_16_rejected() {
  let cfg = make_tuning_cfg(15, 15, 10, 120_000, 30_000, 30_000);
  let err = super::validate_tuning_parameters(&cfg).unwrap_err();
  assert!(err.to_string().contains("broadcast_channel_capacity"), "{err}");
}

#[test]
fn tuning_broadcast_capacity_16_accepted() {
  let cfg = make_tuning_cfg(16, 15, 10, 120_000, 30_000, 30_000);
  assert!(super::validate_tuning_parameters(&cfg).is_ok());
}

#[test]
fn tuning_io_timeout_zero_rejected() {
  let cfg = make_tuning_cfg(4096, 0, 10, 120_000, 30_000, 30_000);
  let err = super::validate_tuning_parameters(&cfg).unwrap_err();
  assert!(err.to_string().contains("io_timeout_seconds"), "{err}");
}

#[test]
fn tuning_proxy_timeout_zero_rejected() {
  let cfg = make_tuning_cfg(4096, 15, 0, 120_000, 30_000, 30_000);
  let err = super::validate_tuning_parameters(&cfg).unwrap_err();
  assert!(err.to_string().contains("proxy_timeout_seconds"), "{err}");
}

#[test]
fn tuning_doc_maintenance_below_5s_rejected() {
  let cfg = make_tuning_cfg(4096, 15, 10, 4999, 30_000, 30_000);
  let err = super::validate_tuning_parameters(&cfg).unwrap_err();
  assert!(err.to_string().contains("doc_maintenance_interval_ms"), "{err}");
}

#[test]
fn tuning_indexer_interval_below_5s_rejected() {
  let cfg = make_tuning_cfg(4096, 15, 10, 120_000, 4999, 30_000);
  let err = super::validate_tuning_parameters(&cfg).unwrap_err();
  assert!(err.to_string().contains("indexer_auto_index_interval_ms"), "{err}");
}

#[test]
fn tuning_database_projection_interval_below_5s_rejected() {
  let cfg = make_tuning_cfg(4096, 15, 10, 120_000, 30_000, 4999);
  let err = super::validate_tuning_parameters(&cfg).unwrap_err();
  assert!(err.to_string().contains("database_projection_interval_ms"), "{err}");
}

#[test]
fn tuning_minimum_accepted_values() {
  // All fields at their absolute minimum accepted values
  let cfg = make_tuning_cfg(16, 1, 1, 5000, 5000, 5000);
  assert!(super::validate_tuning_parameters(&cfg).is_ok());
}

#[test]
fn database_operational_config_accepts_canonical_yaml() {
  #[derive(Deserialize, Serialize)]
  struct Wrapper {
    #[serde(default)]
    job: JobConfig,
    #[serde(default)]
    worker: WorkerConfig,
    #[serde(default)]
    databases: DatabasesConfig,
  }

  let canonical_yaml = r#"
job:
  queues:
    database:
      concurrency: 7
worker:
  polling:
    database_projection_interval_ms: 6000
databases:
  max_fields_per_database: 77
"#;
  let canonical: Wrapper = decode_typed_yaml_document(canonical_yaml).expect("canonical database YAML parses");
  assert_eq!(canonical.job.queues.database.concurrency, 7);
  assert_eq!(canonical.worker.polling.database_projection_interval_ms, 6000);
  assert_eq!(canonical.databases.max_fields_per_database, 77);
}

#[test]
fn database_config_pool_defaults() {
  // When only `url` is specified, pool options must default to safe production values.
  // This is a regression guard for LRN-20260311-098: bare PgPool::connect() used SQLx
  // default of 10 connections, causing pool exhaustion under worker + WS load.
  let cfg: DatabaseConfig = decode_typed_yaml_document(r#"url: "postgres://localhost/test""#).expect("parse");
  assert_eq!(cfg.max_connections, 50, "default pool size should be 50");
  assert_eq!(cfg.min_connections, 2);
  assert_eq!(
    cfg.acquire_timeout_seconds, 5,
    "acquire_timeout must be short to fail-fast WebSocket ACK handlers"
  );
}

#[test]
fn database_config_pool_overrideable() {
  let cfg: DatabaseConfig = decode_typed_yaml_document(
    r#"
url: "postgres://localhost/test"
max_connections: 100
min_connections: 5
acquire_timeout_seconds: 10
"#,
  )
  .expect("parse");
  assert_eq!(cfg.max_connections, 100);
  assert_eq!(cfg.min_connections, 5);
  assert_eq!(cfg.acquire_timeout_seconds, 10);
}

/// P32-D-04: WebSocket maxHttpBufferSize defaults to 100 MB (104857600)
/// when the `websocket` section is present but `max_http_buffer_size_mb` is
/// omitted. This is the serde field default, matching the value in
/// `default.yaml`. The old socketioxide library default was only 100 KB.
#[test]
fn websocket_max_http_buffer_size_defaults_to_100mb() {
  let raw = r#"
server:
  port: 3001
  host: "0.0.0.0"
  origin: "http://localhost:3001"
  session_ttl: 1296000
  session_ttr: 604800
database: { url: "postgres://localhost/a" }
mail:
  sender: "noreply@test"
  smtp_port: 587
storage:
  backend: "local"
oauth:
  google_client_id: null
  google_client_secret: null
  github_client_id: null
  github_client_secret: null
websocket:
  transports: ["websocket", "polling"]
"#;
  let cfg: AppConfig = decode_typed_yaml_document(raw).expect("config parse");
  // Must be 100 MB = 104857600, NOT the old socketioxide default of 100 KB
  assert_eq!(
    cfg.websocket.max_http_buffer_size(),
    104_857_600,
    "maxHttpBufferSize must default to 100 MB (104857600 bytes)"
  );
  // Sanity: must exceed the old default that caused large-doc failures
  assert!(
    cfg.websocket.max_http_buffer_size() > 102_400,
    "maxHttpBufferSize must be larger than the old 100 KB default"
  );
}

/// P32-D-04: WebSocket maxHttpBufferSize respects explicit override.
#[test]
fn websocket_max_http_buffer_size_parses_override() {
  let raw = r#"
server:
  port: 3001
  host: "0.0.0.0"
  origin: "http://localhost:3001"
  session_ttl: 1296000
  session_ttr: 604800
database: { url: "postgres://localhost/a" }
mail:
  sender: "noreply@test"
  smtp_port: 587
storage:
  backend: "local"
oauth:
  google_client_id: null
  google_client_secret: null
  github_client_id: null
  github_client_secret: null
websocket:
  max_http_buffer_size_mb: 200
"#;
  let cfg: AppConfig = decode_typed_yaml_document(raw).expect("config parse");
  assert_eq!(
    cfg.websocket.max_http_buffer_size(),
    209_715_200,
    "maxHttpBufferSize must respect explicit 200 MB override"
  );
}

#[test]
fn websocket_connection_admission_defaults_to_ten_and_rejects_invalid_bounds() {
  let defaults = WebSocketConfig::default();
  assert_eq!(defaults.max_connections_per_second_per_client, 10);

  let parsed: WebSocketConfig =
    decode_typed_yaml_document("transports: [websocket]\n").expect("minimal WebSocket config");
  assert_eq!(parsed.max_connections_per_second_per_client, 10);

  let mut cfg = make_tuning_cfg(4096, 15, 10, 120_000, 30_000, 30_000);
  cfg.websocket.max_connections_per_second_per_client = 0;
  assert!(validate_tuning_parameters(&cfg).is_err());
  cfg.websocket.max_connections_per_second_per_client = 101;
  assert!(validate_tuning_parameters(&cfg).is_err());
  cfg.websocket.max_connections_per_second_per_client = 100;
  assert!(validate_tuning_parameters(&cfg).is_ok());
}

// ── P36-D-01: Git Sync config defaults ──────────────────────────────

#[test]
fn git_sync_defaults_are_correct() {
  let cfg = GitSyncPolicyConfig::default();
  assert!(cfg.enabled);
  assert_eq!(cfg.retention_days, 7);
  assert_eq!(cfg.network_timeout_secs, 120);
  assert_eq!(cfg.local_timeout_secs, 30);
  assert_eq!(cfg.max_docs_per_sync, 0); // unlimited
  assert_eq!(cfg.clone_depth, 1);
  assert_eq!(cfg.push_max_retries, 1);
  assert_eq!(cfg.commit_author_name, "Myoxus Sync");
  assert_eq!(cfg.commit_author_email, "sync@myoxus.local");
  assert_eq!(cfg.parallel_conversion_threshold, 10);
  assert_eq!(cfg.max_mirror_storage_mb, 1024);
  assert_eq!(cfg.min_free_disk_mb, 500);
  assert_eq!(cfg.default_branch, "main");
  assert_eq!(cfg.ssh_host_key_policy, SshHostKeyPolicy::AcceptNew);
  assert_eq!(cfg.https_certificate_policy, HttpsCertificatePolicy::Strict);
  assert_eq!(cfg.https_ca_bundle_path, None);
}

#[test]
fn git_sync_yaml_overrides_work() {
  let raw = r#"
server:
  port: 3001
  host: "0.0.0.0"
  origin: "http://localhost:3001"
  session_ttl: 1296000
  session_ttr: 604800
database: { url: "postgres://localhost/a" }
mail:
  sender: "noreply@test"
  smtp_port: 587
storage:
  backend: "local"
oauth:
  google_client_id: null
  google_client_secret: null
  github_client_id: null
  github_client_secret: null
websocket:
  transports: ["websocket", "polling"]
git_sync:
  enabled: false
  retention_days: 14
  clone_depth: 5
  push_max_retries: 3
  commit_author_name: "Custom Bot"
  commit_author_email: "bot@example.com"
  max_mirror_storage_mb: 2048
  min_free_disk_mb: 100
  network_timeout_secs: 60
  parallel_conversion_threshold: 20
  ssh_host_key_policy: "strict"
  https_certificate_policy: "insecure_no_verify"
  https_ca_bundle_path: "git-sync/company-ca.pem"
  allowed_hosts: ["git.example.test"]
"#;
  let cfg: AppConfig = decode_typed_yaml_document(raw).expect("config parse");
  assert!(!cfg.git_sync.enabled);
  assert_eq!(cfg.git_sync.retention_days, 14);
  assert_eq!(cfg.git_sync.clone_depth, 5);
  assert_eq!(cfg.git_sync.push_max_retries, 3);
  assert_eq!(cfg.git_sync.commit_author_name, "Custom Bot");
  assert_eq!(cfg.git_sync.commit_author_email, "bot@example.com");
  assert_eq!(cfg.git_sync.max_mirror_storage_mb, 2048);
  assert_eq!(cfg.git_sync.min_free_disk_mb, 100);
  assert_eq!(cfg.git_sync.network_timeout_secs, 60);
  assert_eq!(cfg.git_sync.parallel_conversion_threshold, 20);
  assert_eq!(cfg.git_sync.ssh_host_key_policy, SshHostKeyPolicy::Strict);
  assert_eq!(
    cfg.git_sync.https_certificate_policy,
    HttpsCertificatePolicy::InsecureNoVerify
  );
  assert_eq!(
    cfg.git_sync.https_ca_bundle_path.as_deref(),
    Some("git-sync/company-ca.pem")
  );
}

// ── P36-D-02: Git Sync validation tests ─────────────────────────────

/// Helper: build a valid GitSyncPolicyConfig and override one field for testing.
fn git_sync_with<F: FnOnce(&mut GitSyncPolicyConfig)>(f: F) -> GitSyncPolicyConfig {
  let mut cfg = GitSyncPolicyConfig::default();
  f(&mut cfg);
  cfg
}

#[test]
fn git_sync_validation_rejects_zero_network_timeout() {
  let mut cfg = make_tuning_cfg(4096, 15, 10, 120_000, 30_000, 30_000);
  cfg.git_sync = git_sync_with(|gs| gs.network_timeout_secs = 0);
  let result = validate_tuning_parameters(&cfg);
  assert!(result.is_err());
  assert!(result.unwrap_err().to_string().contains("network_timeout_secs"));
}

#[test]
fn git_sync_retention_rejects_an_off_mode_and_out_of_range_startup_values() {
  let mut cfg = make_tuning_cfg(4096, 15, 10, 120_000, 30_000, 30_000);
  for days in [0, 31] {
    cfg.git_sync.retention_days = days;
    assert!(
      validate_tuning_parameters(&cfg)
        .unwrap_err()
        .to_string()
        .contains("git_sync.retention_days")
    );
  }
  for days in [1, 30] {
    cfg.git_sync.retention_days = days;
    assert!(validate_tuning_parameters(&cfg).is_ok());
  }
  assert!(decode_typed_yaml_document::<GitSyncPolicyConfig>("retention_days: 1.5").is_err());
}

#[test]
fn git_sync_validation_rejects_insecure_https_without_allowed_host() {
  let mut cfg = make_tuning_cfg(4096, 15, 10, 120_000, 30_000, 30_000);
  cfg.git_sync = git_sync_with(|gs| {
    gs.https_certificate_policy = HttpsCertificatePolicy::InsecureNoVerify;
    gs.allowed_hosts.clear();
  });
  let error = validate_tuning_parameters(&cfg).expect_err("empty host allowlist must fail closed");
  assert!(error.to_string().contains("allowed_hosts"));
}

#[test]
fn git_sync_validation_accepts_insecure_https_for_explicit_allowed_host() {
  let mut cfg = make_tuning_cfg(4096, 15, 10, 120_000, 30_000, 30_000);
  cfg.git_sync = git_sync_with(|gs| {
    gs.https_certificate_policy = HttpsCertificatePolicy::InsecureNoVerify;
    gs.allowed_hosts = vec!["git.example.test".to_string()];
  });
  validate_tuning_parameters(&cfg).expect("explicit host allowlist should permit the policy");
}

#[test]
fn git_sync_ca_bundle_path_rejects_absolute_and_parent_paths() {
  assert!(validate_git_sync_ca_bundle_relative_path("git-sync/company-ca.pem").is_ok());
  assert!(validate_git_sync_ca_bundle_relative_path("").is_ok());
  assert!(validate_git_sync_ca_bundle_relative_path("/etc/ssl/company.pem").is_err());
  assert!(validate_git_sync_ca_bundle_relative_path("../company.pem").is_err());
}

fn test_certificate_pem(is_ca: bool, not_before: i64, not_after: i64) -> Vec<u8> {
  use openssl::asn1::{Asn1Integer, Asn1Time};
  use openssl::bn::BigNum;
  use openssl::ec::{EcGroup, EcKey};
  use openssl::hash::MessageDigest;
  use openssl::nid::Nid;
  use openssl::pkey::PKey;
  use openssl::x509::extension::{BasicConstraints, KeyUsage};
  use openssl::x509::{X509Builder, X509NameBuilder};

  let group = EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).expect("test curve");
  let key = PKey::from_ec_key(EcKey::generate(&group).expect("test EC key")).expect("test key");
  let mut name = X509NameBuilder::new().expect("test subject");
  name
    .append_entry_by_text(
      "CN",
      if is_ca {
        "Git-Sync test CA"
      } else {
        "Git-Sync test leaf"
      },
    )
    .expect("test common name");
  let name = name.build();
  let serial = Asn1Integer::from_bn(&BigNum::from_u32(if is_ca { 1 } else { 2 }).expect("test serial"))
    .expect("test serial integer");
  let mut certificate = X509Builder::new().expect("test certificate");
  certificate.set_version(2).expect("test version");
  certificate.set_serial_number(&serial).expect("test serial");
  certificate.set_subject_name(&name).expect("test subject");
  certificate.set_issuer_name(&name).expect("test issuer");
  certificate.set_pubkey(&key).expect("test public key");
  certificate
    .set_not_before(Asn1Time::from_unix(not_before).expect("test not-before").as_ref())
    .expect("set test not-before");
  certificate
    .set_not_after(Asn1Time::from_unix(not_after).expect("test not-after").as_ref())
    .expect("set test not-after");
  let mut constraints = BasicConstraints::new();
  constraints.critical();
  if is_ca {
    constraints.ca();
  }
  certificate
    .append_extension(constraints.build().expect("test basic constraints"))
    .expect("append test basic constraints");
  let mut key_usage = KeyUsage::new();
  key_usage.critical();
  if is_ca {
    key_usage.key_cert_sign().crl_sign();
  } else {
    key_usage.digital_signature();
  }
  certificate
    .append_extension(key_usage.build().expect("test key usage"))
    .expect("append test key usage");
  certificate
    .sign(&key, MessageDigest::sha256())
    .expect("sign test certificate");
  certificate.build().to_pem().expect("test PEM")
}

#[test]
fn ca_snapshot_survives_replacement_and_cleans_up_after_last_owner() {
  myoxus_infrastructure::tls::initialize_crypto_provider();
  let now = chrono::Utc::now().timestamp();
  let root = tempfile::tempdir().expect("CA fixture root");
  let original = test_certificate_pem(true, now - 60, now + 3600);
  std::fs::write(root.path().join("ca.pem"), &original).expect("CA fixture");
  let bundle = myoxus_infrastructure::tls::load_bundle(root.path(), "ca.pem")
    .unwrap()
    .unwrap();
  let held = bundle.clone();
  let materialized = bundle.materialized_path().to_path_buf();
  assert_eq!(std::fs::read(&materialized).unwrap(), original);
  std::fs::write(root.path().join("ca.pem"), "invalid replacement").unwrap();
  assert!(myoxus_infrastructure::tls::load_bundle(root.path(), "ca.pem").is_err());
  assert_eq!(bundle.pem(), original);
  assert_eq!(std::fs::read(&materialized).unwrap(), original);
  assert!(
    myoxus_infrastructure::tls::add_reqwest_roots(reqwest::Client::builder(), &bundle)
      .unwrap()
      .build()
      .is_ok()
  );
  drop(bundle);
  assert!(materialized.exists());
  drop(held);
  assert!(!materialized.exists());
}

#[test]
fn git_sync_ca_bundle_validation_accepts_only_current_ca_certificates() {
  let now = chrono::Utc::now().timestamp();
  let root = tempfile::tempdir().expect("CA fixture root");
  let valid = root.path().join("valid.pem");
  std::fs::write(&valid, test_certificate_pem(true, now - 60, now + 3600)).expect("valid CA fixture");
  assert_eq!(validate_git_sync_ca_bundle(&valid).expect("valid CA bundle"), 1);

  let leaf = root.path().join("leaf.pem");
  std::fs::write(&leaf, test_certificate_pem(false, now - 60, now + 3600)).expect("leaf fixture");
  let leaf_error = validate_git_sync_ca_bundle(&leaf).expect_err("leaf must not become a trust anchor");
  assert!(leaf_error.to_string().contains("not a CA certificate"));

  let expired = root.path().join("expired.pem");
  std::fs::write(&expired, test_certificate_pem(true, now - 3600, now - 60)).expect("expired CA fixture");
  let expired_error = validate_git_sync_ca_bundle(&expired).expect_err("expired CA must fail startup");
  assert!(expired_error.to_string().contains("not currently valid"));
}

#[test]
fn git_sync_ca_bundle_validation_rejects_empty_malformed_and_non_certificate_pem() {
  let root = tempfile::tempdir().expect("CA fixture root");
  let empty = root.path().join("empty.pem");
  std::fs::write(&empty, []).expect("empty fixture");
  assert!(
    validate_git_sync_ca_bundle(&empty)
      .expect_err("empty bundle")
      .to_string()
      .contains("empty")
  );

  let malformed = root.path().join("malformed.pem");
  std::fs::write(&malformed, "-----BEGIN CERTIFICATE-----\nnot-base64\n").expect("malformed fixture");
  assert!(
    validate_git_sync_ca_bundle(&malformed)
      .expect_err("malformed bundle")
      .to_string()
      .contains("malformed")
  );

  let private_key = root.path().join("private-key.pem");
  let key = openssl::pkey::PKey::from_ec_key(
    openssl::ec::EcKey::generate(
      &openssl::ec::EcGroup::from_curve_name(openssl::nid::Nid::X9_62_PRIME256V1).expect("test curve"),
    )
    .expect("test key"),
  )
  .expect("test PKey");
  std::fs::write(
    &private_key,
    key.private_key_to_pem_pkcs8().expect("test private-key PEM"),
  )
  .expect("private-key fixture");
  let key_error = validate_git_sync_ca_bundle(&private_key).expect_err("private key must be rejected");
  assert!(key_error.to_string().contains("not a CERTIFICATE block"));
}

#[test]
fn git_sync_ca_bundle_resolution_stays_below_runtime_config_root() {
  let root = tempfile::tempdir().expect("runtime config root");
  let bundle_dir = root.path().join("git-sync");
  std::fs::create_dir(&bundle_dir).expect("bundle directory");
  let bundle = bundle_dir.join("company-ca.pem");
  std::fs::write(&bundle, "test bundle").expect("bundle");

  assert_eq!(
    resolve_git_sync_ca_bundle_below_root(root.path(), "git-sync/company-ca.pem").expect("safe bundle"),
    bundle.canonicalize().expect("canonical bundle")
  );
  assert!(resolve_git_sync_ca_bundle_below_root(root.path(), "git-sync/missing.pem").is_err());

  #[cfg(unix)]
  {
    let outside = tempfile::NamedTempFile::new().expect("outside bundle");
    std::os::unix::fs::symlink(outside.path(), bundle_dir.join("escaped.pem")).expect("symlink");
    assert!(resolve_git_sync_ca_bundle_below_root(root.path(), "git-sync/escaped.pem").is_err());
  }
}

#[test]
fn git_sync_validation_rejects_zero_local_timeout() {
  let mut cfg = make_tuning_cfg(4096, 15, 10, 120_000, 30_000, 30_000);
  cfg.git_sync = git_sync_with(|gs| gs.local_timeout_secs = 0);
  let result = validate_tuning_parameters(&cfg);
  assert!(result.is_err());
  assert!(result.unwrap_err().to_string().contains("local_timeout_secs"));
}

#[test]
fn git_sync_validation_rejects_zero_clone_depth() {
  let mut cfg = make_tuning_cfg(4096, 15, 10, 120_000, 30_000, 30_000);
  cfg.git_sync = git_sync_with(|gs| gs.clone_depth = 0);
  let result = validate_tuning_parameters(&cfg);
  assert!(result.is_err());
  assert!(result.unwrap_err().to_string().contains("clone_depth"));
}

#[test]
fn git_sync_validation_rejects_empty_author_name() {
  let mut cfg = make_tuning_cfg(4096, 15, 10, 120_000, 30_000, 30_000);
  cfg.git_sync = git_sync_with(|gs| gs.commit_author_name = "  ".to_string());
  let result = validate_tuning_parameters(&cfg);
  assert!(result.is_err());
  assert!(result.unwrap_err().to_string().contains("commit_author_name"));
}

#[test]
fn git_sync_validation_rejects_empty_author_email() {
  let mut cfg = make_tuning_cfg(4096, 15, 10, 120_000, 30_000, 30_000);
  cfg.git_sync = git_sync_with(|gs| gs.commit_author_email = String::new());
  let result = validate_tuning_parameters(&cfg);
  assert!(result.is_err());
  assert!(result.unwrap_err().to_string().contains("commit_author_email"));
}

#[test]
fn git_sync_validation_rejects_zero_parallel_threshold() {
  let mut cfg = make_tuning_cfg(4096, 15, 10, 120_000, 30_000, 30_000);
  cfg.git_sync = git_sync_with(|gs| gs.parallel_conversion_threshold = 0);
  let result = validate_tuning_parameters(&cfg);
  assert!(result.is_err());
  assert!(
    result
      .unwrap_err()
      .to_string()
      .contains("parallel_conversion_threshold")
  );
}

#[test]
fn git_sync_validation_accepts_valid_defaults() {
  let cfg = make_tuning_cfg(4096, 15, 10, 120_000, 30_000, 30_000);
  let result = validate_tuning_parameters(&cfg);
  assert!(result.is_ok(), "default config must pass validation: {result:?}");
}

#[test]
fn git_sync_validation_requires_secret_when_webhooks_are_enabled() {
  let mut cfg = make_tuning_cfg(4096, 15, 10, 120_000, 30_000, 30_000);
  cfg.git_sync = git_sync_with(|gs| {
    gs.webhook_allowed = true;
    gs.webhook_secret = None;
  });
  let err = validate_tuning_parameters(&cfg).unwrap_err().to_string();
  assert!(err.contains("webhook_secret"), "got: {err}");

  cfg.git_sync.webhook_secret = Some("secret".to_string());
  assert!(validate_tuning_parameters(&cfg).is_ok());
}

// --- M-JOB-A1: JobConfig typed struct tests ---

#[test]
fn job_queue_defaults_match_legacy_json_shape() {
  let defaults = JobQueueDefaults::default();
  let json = serde_json::to_value(&defaults).expect("serialize");
  assert_eq!(json["attempts"], 5);
  assert_eq!(json["backoff"]["type"], "exponential");
  assert_eq!(json["backoff"]["delay"], 1000);
  assert_eq!(json["removeOnComplete"], true);
  assert_eq!(json["removeOnFail"]["age"], 86400);
  assert_eq!(json["removeOnFail"]["count"], 500);
}

#[test]
fn job_worker_defaults_has_poll_timeout() {
  let defaults = JobWorkerDefaults::default();
  assert_eq!(defaults.poll_timeout_seconds, 5);
  let json = serde_json::to_value(&defaults).expect("serialize");
  assert_eq!(json["pollTimeoutSeconds"], 5);
}

#[test]
fn job_queue_defaults_roundtrip_preserves_values() {
  let original = JobQueueDefaults {
    attempts: 10,
    backoff: JobBackoffConfig {
      backoff_type: "fixed".to_string(),
      delay: 2000,
    },
    remove_on_complete: false,
    remove_on_fail: JobRemoveOnFailConfig { age: 3600, count: 100 },
  };
  let json = serde_json::to_value(&original).expect("serialize");
  let restored: JobQueueDefaults = serde_json::from_value(json.clone()).expect("deserialize");
  assert_eq!(restored.attempts, 10);
  assert_eq!(restored.backoff.backoff_type, "fixed");
  assert_eq!(restored.backoff.delay, 2000);
  assert!(!restored.remove_on_complete);
  assert_eq!(restored.remove_on_fail.age, 3600);
  assert_eq!(restored.remove_on_fail.count, 100);
  // Verify camelCase keys in JSON
  assert!(json.get("removeOnComplete").is_some(), "must use camelCase key");
  assert!(json.get("removeOnFail").is_some(), "must use camelCase key");
  assert!(
    json["backoff"].get("type").is_some(),
    "backoff must use 'type' not 'backoff_type'"
  );
}

#[test]
fn job_config_yaml_deserialization_matches_default_yaml() {
  let yaml = r#"
job:
  queue:
    attempts: 5
    backoff:
      type: "exponential"
      delay: 1000
    removeOnComplete: true
    removeOnFail:
      age: 86400
      count: 500
  worker:
    pollTimeoutSeconds: 5
  queues:
    copilot:
      concurrency: 2
    doc:
      concurrency: 1
    indexer:
      concurrency: 3
    notification:
      concurrency: 4
    nightly:
      concurrency: 1
    calendar-reminder:
      concurrency: 2
    git-sync:
      concurrency: 1
    template-registry:
      concurrency: 1
"#;

  #[derive(Deserialize, Serialize)]
  struct Wrapper {
    job: JobConfig,
  }
  let cfg: Wrapper = decode_typed_yaml_document(yaml).expect("YAML parse");
  assert_eq!(cfg.job.queue.attempts, 5);
  assert_eq!(cfg.job.queue.backoff.backoff_type, "exponential");
  assert_eq!(cfg.job.queue.backoff.delay, 1000);
  assert!(cfg.job.queue.remove_on_complete);
  assert_eq!(cfg.job.queue.remove_on_fail.age, 86400);
  assert_eq!(cfg.job.queue.remove_on_fail.count, 500);
  assert_eq!(cfg.job.worker.poll_timeout_seconds, 5);
  assert_eq!(cfg.job.queues.copilot.concurrency, 2);
  assert_eq!(cfg.job.queues.doc.concurrency, 1);
  assert_eq!(cfg.job.queues.indexer.concurrency, 3);
  assert_eq!(cfg.job.queues.notification.concurrency, 4);
  assert_eq!(cfg.job.queues.nightly.concurrency, 1);
  assert_eq!(cfg.job.queues.calendar_reminder.concurrency, 2);
  assert_eq!(cfg.job.queues.git_sync.concurrency, 1);
  assert_eq!(cfg.job.queues.template_registry.concurrency, 1);
  assert_eq!(cfg.job.queues.database.concurrency, 1);
  assert_eq!(cfg.job.queues.workspace_content_operation.concurrency, 1);
}

#[test]
fn job_worker_poll_timeout_override() {
  let yaml = r#"
job:
  worker:
    pollTimeoutSeconds: 10
  queue: {}
"#;
  #[derive(Deserialize, Serialize)]
  struct Wrapper {
    job: JobConfig,
  }
  let cfg: Wrapper = decode_typed_yaml_document(yaml).expect("YAML parse");
  assert_eq!(cfg.job.worker.poll_timeout_seconds, 10);
}

// ── P-Captcha-A: INV-CAPTCHA-01 start-check ─────────────────────────────

fn minimal_cfg_with_captcha(c: CaptchaConfig) -> AppConfig {
  let raw = r#"
server:
  port: 3001
  host: "0.0.0.0"
  origin: "http://localhost:3001"
  session_ttl: 1296000
  session_ttr: 604800
database: { url: "postgres://localhost/a" }
redis: { url: "redis://localhost:6379", namespace: "myoxus" }
mail:
  sender: "noreply@test"
  smtp_port: 587
storage:
  backend: "local"
oauth:
  google_client_id: null
  google_client_secret: null
  github_client_id: null
  github_client_secret: null
"#;
  let mut cfg: AppConfig = decode_typed_yaml_document(raw).expect("cfg parse");
  cfg.captcha = c;
  cfg
}

#[test]
fn captcha_disabled_passes_validation() {
  let cfg = minimal_cfg_with_captcha(CaptchaConfig::default());
  assert!(cfg.validate_captcha_config().is_ok());
}

#[test]
fn database_overrides_reject_cross_field_drift_before_runtime_projection() {
  let cfg = minimal_cfg_with_captcha(CaptchaConfig::default());
  let overrides = HashMap::from([
    (
      "workspace.import.max_entry_bytes".to_string(),
      serde_json::json!(8_388_608),
    ),
    (
      "workspace.import.max_expanded_bytes".to_string(),
      serde_json::json!(4_194_304),
    ),
  ]);

  let error = cfg
    .with_database_overrides(&overrides)
    .expect_err("entry limit above expanded limit must reject the complete candidate");
  assert!(
    error
      .to_string()
      .contains("workspace.import.max_entry_bytes must not exceed max_expanded_bytes")
  );
}

#[test]
fn database_overrides_preserve_yaml_only_git_sync_webhook_secret() {
  let mut cfg = minimal_cfg_with_captcha(CaptchaConfig::default());
  cfg.git_sync.enabled = true;
  cfg.git_sync.webhook_allowed = true;
  cfg.git_sync.webhook_secret = Some("yaml-only-webhook-secret".to_string());

  let projected = cfg
    .with_database_overrides(&HashMap::from([(
      "git_sync.enabled".to_string(),
      serde_json::json!(true),
    )]))
    .expect("database projection must retain the non-serializable webhook secret");

  assert_eq!(
    projected.git_sync.webhook_secret.as_deref(),
    Some("yaml-only-webhook-secret")
  );
  assert!(projected.git_sync.webhook_allowed);
}

#[test]
fn git_sync_file_handling_policy_defaults_and_mime_allowlist_expansion() {
  let cfg = minimal_cfg_with_captcha(CaptchaConfig::default());
  assert_eq!(
    cfg.git_sync.default_office_sync_mode,
    myoxus_domain::git_sync::OfficeSyncMode::ConvertDocumentsOnly
  );
  assert_eq!(
    cfg.git_sync.default_standalone_file_mode,
    myoxus_domain::git_sync::StandaloneFileMode::AttachmentPages
  );
  assert!(cfg.git_sync.allow_workspace_file_handling_override);
  for required in [
    "application/vnd.ms-excel",
    "application/vnd.oasis.opendocument.text-flat-xml",
    "application/vnd.oasis.opendocument.spreadsheet",
    "application/vnd.oasis.opendocument.presentation",
    "application/vnd.ms-powerpoint",
    "text/csv",
    "application/xml",
    "text/xml",
    "text/html",
    "application/vnd.openxmlformats-officedocument.wordprocessingml.template",
    "audio/mpeg",
    "audio/wav",
    "audio/ogg",
    "audio/mp4",
    "audio/flac",
    "audio/webm",
    "audio/aac",
    "audio/opus",
    "image/gif",
    "video/mp4",
    "video/webm",
    "video/quicktime",
    "video/ogg",
  ] {
    assert!(
      cfg.git_sync.mime_allowlist_admin.iter().any(|item| item == required),
      "expected expanded default MIME allowlist to contain {required}"
    );
  }
  let projected = cfg
    .with_database_overrides(&HashMap::from([
      (
        "git_sync.default_office_sync_mode".to_string(),
        serde_json::json!("convert_all"),
      ),
      (
        "git_sync.default_standalone_file_mode".to_string(),
        serde_json::json!("documents_only"),
      ),
      (
        "git_sync.allow_workspace_file_handling_override".to_string(),
        serde_json::json!(false),
      ),
    ]))
    .expect("database overrides apply to git_sync file handling policy");
  assert_eq!(
    projected.git_sync.default_office_sync_mode,
    myoxus_domain::git_sync::OfficeSyncMode::ConvertAll
  );
  assert_eq!(
    projected.git_sync.default_standalone_file_mode,
    myoxus_domain::git_sync::StandaloneFileMode::DocumentsOnly
  );
  assert!(!projected.git_sync.allow_workspace_file_handling_override);
}

#[test]
fn captcha_enabled_without_hmac_key_fails() {
  let cfg = minimal_cfg_with_captcha(CaptchaConfig {
    enabled: true,
    hmac_key: String::new(),
    ..Default::default()
  });
  let err = cfg.validate_captcha_config().unwrap_err().to_string();
  assert!(err.contains("hmac_key is empty"), "got: {err}");
}

#[test]
fn captcha_enabled_with_whitespace_hmac_key_fails() {
  let cfg = minimal_cfg_with_captcha(CaptchaConfig {
    enabled: true,
    hmac_key: "   ".to_string(),
    ..Default::default()
  });
  assert!(cfg.validate_captcha_config().is_err());
}

#[test]
fn captcha_enabled_with_hmac_key_passes() {
  let cfg = minimal_cfg_with_captcha(CaptchaConfig {
    enabled: true,
    hmac_key: "a".repeat(64),
    ..Default::default()
  });
  assert!(cfg.validate_captcha_config().is_ok());
}

#[test]
fn captcha_rejects_unknown_algorithm() {
  let cfg = minimal_cfg_with_captcha(CaptchaConfig {
    enabled: true,
    hmac_key: "a".repeat(64),
    algorithm: "Argon2id".to_string(), // only JS/Go support it
    ..Default::default()
  });
  let err = cfg.validate_captcha_config().unwrap_err().to_string();
  assert!(err.contains("algorithm"), "got: {err}");
}

#[test]
fn captcha_rejects_zero_expiration() {
  let cfg = minimal_cfg_with_captcha(CaptchaConfig {
    enabled: true,
    hmac_key: "a".repeat(64),
    challenge_expires_seconds: 0,
    ..Default::default()
  });
  assert!(cfg.validate_captcha_config().is_err());
}

#[test]
fn captcha_rejects_empty_honeypot_name() {
  let cfg = minimal_cfg_with_captcha(CaptchaConfig {
    enabled: true,
    hmac_key: "a".repeat(64),
    honeypot_field_name: String::new(),
    ..Default::default()
  });
  assert!(cfg.validate_captcha_config().is_err());
}

// ── P-Captcha-A2: INV-CAPTCHA-08 auto-gen safety-net ────────────────────

#[test]
fn bootstrap_generates_hmac_key_when_enabled_and_empty() {
  let mut cfg = minimal_cfg_with_captcha(CaptchaConfig {
    enabled: true,
    hmac_key: String::new(),
    ..Default::default()
  });
  cfg.bootstrap_captcha_hmac_key();
  assert_eq!(
    cfg.captcha.hmac_key.len(),
    64,
    "expected 32 bytes hex-encoded (64 chars), got {}",
    cfg.captcha.hmac_key.len()
  );
  assert!(
    cfg.captcha.hmac_key.chars().all(|c| c.is_ascii_hexdigit()),
    "expected hex key, got: {}",
    cfg.captcha.hmac_key
  );
  assert!(cfg.validate_captcha_config().is_ok());
}

#[test]
fn bootstrap_is_noop_when_hmac_key_already_set() {
  let preset = "deadbeef".repeat(8);
  let mut cfg = minimal_cfg_with_captcha(CaptchaConfig {
    enabled: true,
    hmac_key: preset.clone(),
    ..Default::default()
  });
  cfg.bootstrap_captcha_hmac_key();
  assert_eq!(cfg.captcha.hmac_key, preset);
}

#[test]
fn bootstrap_is_noop_when_captcha_disabled() {
  let mut cfg = minimal_cfg_with_captcha(CaptchaConfig {
    enabled: false,
    hmac_key: String::new(),
    ..Default::default()
  });
  cfg.bootstrap_captcha_hmac_key();
  assert!(
    cfg.captcha.hmac_key.is_empty(),
    "disabled captcha should never auto-generate a key"
  );
}

// ─── P-Telemetry-A: TelemetryConfig parsing & helpers ──────────────────

#[test]
fn telemetry_config_defaults_match_spec() {
  let cfg = TelemetryConfig::default();
  assert!(cfg.enabled);
  assert_eq!(cfg.dedupe_ttl_hours, 1);
  assert_eq!(cfg.dedupe_max_entries, 100_000);
  assert_eq!(cfg.batch_max_events, 500);
  assert_eq!(cfg.flush_interval_seconds, 60);
  assert_eq!(cfg.retention_raw_days, 14);
  assert_eq!(cfg.retention_daily_days, 90);
  assert_eq!(cfg.ingest_rate_limit_per_ip_per_min, 600);
  // All canonical categories enabled with full sampling.
  for c in TELEMETRY_CATEGORIES {
    assert!(cfg.category_enabled(c), "default category {c} should be enabled");
    assert_eq!(cfg.sampling_rate(c), 1.0);
  }
}

#[test]
fn telemetry_category_unknown_is_fail_closed() {
  let cfg = TelemetryConfig::default();
  assert!(
    !cfg.category_enabled("nonexistent_category"),
    "unknown category must be rejected (fail-closed per INV-TEL-02)"
  );
  assert_eq!(cfg.sampling_rate("nonexistent_category"), 0.0);
}

#[test]
fn telemetry_sampling_rate_clamped() {
  let mut cfg = TelemetryConfig::default();
  cfg.sampling_rates.insert("page_view".into(), 2.5);
  cfg.sampling_rates.insert("doc_op".into(), -0.5);
  assert_eq!(cfg.sampling_rate("page_view"), 1.0);
  assert_eq!(cfg.sampling_rate("doc_op"), 0.0);
}

#[test]
fn telemetry_config_accepts_legacy_allowed_origin_alias() {
  // Old YAML field name must still deserialize (soft-removal path).
  let raw = r#"
enabled: true
allowed_origin:
  - "https://legacy.example"
"#;
  let cfg: TelemetryConfig = decode_typed_yaml_document(raw).expect("legacy alias parses");
  assert_eq!(cfg.allowed_origins, vec!["https://legacy.example".to_string()]);
}

#[test]
fn telemetry_config_ignores_removed_ga4_fields() {
  // Unknown GA4 fields on an otherwise-valid config must not crash parsing.
  let raw = r#"
enabled: true
ga4_measurement_id: "G-XXX"
ga4_api_secret: "shh"
"#;
  let cfg: TelemetryConfig = decode_typed_yaml_document(raw).expect("GA4 fields ignored, not rejected");
  assert!(cfg.enabled);
  // A deprecation warning is emitted at AppConfig::load() via
  // warn_deprecated_telemetry_keys — that path is not reachable from a bare
  // TelemetryConfig parse, but the warn_* helper is exercised in an
  // integration test (see compat_rest_endpoints.rs).
}

#[test]
fn otlp_tracing_defaults_and_file_only_enforcement() {
  let cfg = AppConfig::load().expect("default AppConfig must load");
  assert!(!cfg.tracing.otlp.enabled);
  assert_eq!(cfg.tracing.otlp.protocol, "http/protobuf");
  assert_eq!(cfg.tracing.otlp.sample_ratio, 1.0);
  assert_eq!(cfg.tracing.otlp.service_name, "myoxus-api");
  assert!(cfg.tracing.otlp.headers.is_empty());

  for path in [
    "tracing.otlp.enabled",
    "tracing.otlp.endpoint",
    "tracing.otlp.headers",
    "tracing.otlp.protocol",
    "tracing.otlp.sample_ratio",
    "tracing.otlp.service_name",
  ] {
    let descriptor = myoxus_contracts::effective_config::find_descriptor(path)
      .unwrap_or_else(|| panic!("missing CONFIG_REGISTRY descriptor for {path}"));
    assert_eq!(
      descriptor.write_policy,
      myoxus_contracts::effective_config::ConfigWritePolicy::FileOnly,
      "{path} must be FileOnly"
    );
    assert!(descriptor.restart_required, "{path} must require restart");
    assert_eq!(
      descriptor.sensitive,
      path == "tracing.otlp.headers",
      "only tracing.otlp.headers should be marked sensitive"
    );
  }

  let err = cfg
    .clone()
    .with_database_overrides(&HashMap::from([(
      "tracing.otlp.enabled".to_string(),
      serde_json::json!(true),
    )]))
    .expect_err("database override on FileOnly tracing.otlp.enabled must fail");
  assert!(
    err.to_string().contains("FileOnly"),
    "expected FileOnly rejection, got: {err}"
  );

  let mut invalid_missing_endpoint = cfg.clone();
  invalid_missing_endpoint.tracing.otlp.enabled = true;
  assert!(
    invalid_missing_endpoint.validate_tuning_parameters().is_err(),
    "enabled OTLP without endpoint must be rejected"
  );

  let mut invalid_protocol = cfg.clone();
  invalid_protocol.tracing.otlp.protocol = "grpc".to_string();
  assert!(
    invalid_protocol.validate_tuning_parameters().is_err(),
    "unsupported OTLP protocol must be rejected"
  );

  let mut invalid_ratio = cfg.clone();
  invalid_ratio.tracing.otlp.sample_ratio = 1.5;
  assert!(
    invalid_ratio.validate_tuning_parameters().is_err(),
    "out-of-range OTLP sample_ratio must be rejected"
  );

  let mut valid_enabled = cfg;
  valid_enabled.tracing.otlp.enabled = true;
  valid_enabled.tracing.otlp.endpoint = "https://otel-collector.internal:4318".to_string();
  valid_enabled.tracing.otlp.protocol = "http/json".to_string();
  valid_enabled.tracing.otlp.sample_ratio = 0.25;
  valid_enabled
    .validate_tuning_parameters()
    .expect("valid enabled OTLP config must pass");
}

#[test]
fn redis_sentinel_config_defaults_precedence_and_file_only_enforcement() {
  let cfg = AppConfig::load().expect("default AppConfig must load");
  assert!(!cfg.redis.sentinel.is_configured());
  assert!(matches!(
    cfg.redis.role_endpoint(RedisRole::Session),
    Some(myoxus_infrastructure::tls::redis::RedisEndpoint::Direct(_))
  ));

  for path in [
    "redis.sentinel.db",
    "redis.sentinel.master_name",
    "redis.sentinel.nodes",
    "redis.sentinel.password",
    "redis.sentinel.sentinel_password",
    "redis.sentinel.sentinel_username",
    "redis.sentinel.tls",
    "redis.sentinel.username",
  ] {
    let descriptor = myoxus_contracts::effective_config::find_descriptor(path)
      .unwrap_or_else(|| panic!("missing CONFIG_REGISTRY descriptor for {path}"));
    assert_eq!(
      descriptor.write_policy,
      myoxus_contracts::effective_config::ConfigWritePolicy::FileOnly,
      "{path} must be FileOnly"
    );
    assert!(descriptor.restart_required, "{path} must require restart");
  }

  let db_err = cfg
    .clone()
    .with_database_overrides(&HashMap::from([(
      "redis.sentinel.master_name".to_string(),
      serde_json::json!("mymaster"),
    )]))
    .expect_err("database override on FileOnly redis.sentinel.master_name must fail");
  assert!(db_err.to_string().contains("FileOnly"), "got: {db_err}");

  // Comma-separated ENV representation for `nodes` must deserialize cleanly.
  let sentinel_from_csv: RedisSentinelConfig = serde_json::from_value(serde_json::json!({
    "master_name": "mymaster",
    "nodes": "redis://sentinel-1:26379, redis://sentinel-2:26379 , redis://sentinel-3:26379",
    "db": 0,
    "tls": false
  }))
  .expect("comma-separated sentinel nodes must parse");
  assert_eq!(
    sentinel_from_csv.nodes,
    vec![
      "redis://sentinel-1:26379".to_string(),
      "redis://sentinel-2:26379".to_string(),
      "redis://sentinel-3:26379".to_string(),
    ]
  );

  // Role-level URL overrides global Sentinel; global Sentinel overrides global URL.
  let mut mixed = cfg.clone();
  mixed.redis.sentinel = sentinel_from_csv;
  mixed.redis.roles.cache.url = Some("redis://cache-direct:6379".to_string());
  assert!(matches!(
    mixed.redis.role_endpoint(RedisRole::Session),
    Some(myoxus_infrastructure::tls::redis::RedisEndpoint::Sentinel(_))
  ));
  assert!(matches!(
    mixed.redis.role_endpoint(RedisRole::Cache),
    Some(myoxus_infrastructure::tls::redis::RedisEndpoint::Direct(url)) if url == "redis://cache-direct:6379"
  ));
  mixed
    .validate_tuning_parameters()
    .expect("valid Sentinel config must pass validation");

  // Incomplete Sentinel config (master_name without nodes) must fail validation.
  let mut incomplete = cfg;
  incomplete.redis.sentinel.master_name = Some("mymaster".to_string());
  assert!(
    incomplete.validate_tuning_parameters().is_err(),
    "sentinel config missing nodes must be rejected"
  );
}
