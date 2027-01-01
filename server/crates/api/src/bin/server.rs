// SPDX-License-Identifier: AGPL-3.0-or-later
//! `myoxus-api` server binary entry point.
//!
//! Reads layered configuration (YAML files + `MYOXUS__*` env overrides), sets up
//! structured logging with optional log-file rotation, runs startup checks
//! (database connectivity, blob-storage readiness), applies SQLx migrations, and
//! starts the Axum HTTP server. Graceful shutdown is handled via `tokio::signal`.

use myoxus_api::runtime::{
  AuditSiemQueueHandler, CalDavSyncQueueHandler, CalendarQueueHandler, CopilotQueueHandler, DocQueueHandler,
  GitSyncQueueHandler, GoogleCalendarSyncQueueHandler, IndexerQueueHandler, NightlyQueueHandler,
  NotificationQueueHandler, RedisDatabaseJobEnqueuer, TemplateRegistryQueueHandler, WorkspaceQueueHandler,
  build_llm_provider_registry, run_git_sync_pending_dispatcher, run_outbox_processor,
  run_workspace_content_queue_reconciler,
};
use myoxus_api::work_queue::RedisQueueAdapter;
use std::ffi::OsStr;
use std::path::Path;
use std::sync::Arc;

use chrono::Utc;
use myoxus_api::config::{AppConfig, LogRotation, RedisRole, StorageBackend, drain_startup_warnings};
use myoxus_api::startup_checks::{
  StartupCheckCategory, StartupCheckError, check_search_content_first_boot, verify_blob_storage_readiness,
  verify_database_readiness, verify_local_storage_free_space, verify_local_storage_path_readiness,
  verify_redis_readiness, verify_search_content_readiness,
};
use myoxus_api::state::{ApiState, StartupCheckSnapshot};
use myoxus_api::websocket::redis_adapter::RedisWsAdapter;
use myoxus_api::websocket::{SocketCalendarBroadcast, SocketReminderPort};
use myoxus_api::workspace_content_coordination::RedisWorkspaceContentQueueAdapter;
use myoxus_application::admin::AdminService;
use myoxus_application::api_key::ApiKeyService;
use myoxus_application::auth::AuthService;
use myoxus_application::calendar::{CalendarReminderDispatcher, CalendarService, NativeEventService};
use myoxus_application::comment::{AuthStoreCommentAdapter, CommentService};
use myoxus_application::database::{
  DatabaseLimits, DatabaseMutationEffects, DatabaseServiceDependencies, DatabaseServices,
};
use myoxus_application::doc::{DocCachePort, DocService};
use myoxus_application::document_graph::{DocumentGraphLimits, DocumentGraphService};
use myoxus_application::notification::NotificationService;
use myoxus_application::ports::{DistributedLockPort, MailPort, RedisPort};
use myoxus_application::search::SearchIndexerService;
use myoxus_application::worker::WorkQueuePort;
use myoxus_application::workspace::WorkspaceService;
use myoxus_application::workspace_automation::{WorkspaceAutomationLimits, WorkspaceAutomationService};
use myoxus_application::workspace_content_operation::authorization::WorkspaceContentAuthorizer;
use myoxus_application::workspace_content_operation::control::WorkspaceContentControlService;
use myoxus_application::workspace_content_operation::coordination::{
  WorkspaceContentCacheInvalidationPort, WorkspaceContentClusterCoordinator, WorkspaceContentRealtimePort,
};
use myoxus_application::workspace_content_operation::copy::{
  WorkspaceContentCopyExecutor, WorkspaceContentCopySourceService,
};
use myoxus_application::workspace_content_operation::extract::WorkspaceContentExtractRecoveryService;
use myoxus_application::workspace_content_operation::link::{
  WorkspaceContentLinkExecutor, WorkspaceContentLinkService,
};
use myoxus_application::workspace_content_operation::move_publication::WorkspaceContentMovePublicationService;
use myoxus_application::workspace_content_operation::organizer_stage::WorkspaceContentOrganizerStageExecutor;
use myoxus_application::workspace_content_operation::publication::{
  WorkspaceContentCopyPublicationService, WorkspaceContentOrganizerRevisionService,
};
use myoxus_application::workspace_content_operation::reconcile::{
  WorkspaceContentReconcileExecutor, WorkspaceContentReconcileSourceService,
};
use myoxus_application::workspace_content_operation::redirect::WorkspaceContentRedirectService;
use myoxus_application::workspace_content_operation::worker::WorkspaceContentWorkerService;
use myoxus_domain::workspace_content_operation::WorkspaceContentOperationKind;
use myoxus_infrastructure::admin::SqlxAdminStore;
use myoxus_infrastructure::api_key::SqlxApiKeyStore;
use myoxus_infrastructure::auth::SqlxAuthStore;
use myoxus_infrastructure::calendar::SqlxCalendarRepository;
use myoxus_infrastructure::comment::SqlxCommentRepository;
use myoxus_infrastructure::doc::SqlxDocStore;
use myoxus_infrastructure::doc_cache::{DocCache, RedisDocCacheConfig};
use myoxus_infrastructure::mail::{LogMailAdapter, SmtpMailAdapter};
use myoxus_infrastructure::notification::SqlxNotificationRepository;
use myoxus_infrastructure::outbox::SqlxOutboxEventPublisher;
use myoxus_infrastructure::search::SqlxSearchRepository;
use myoxus_infrastructure::storage::{S3StorageConfig, StorageAdapter};
use myoxus_infrastructure::workspace::SqlxWorkspaceStore;
use myoxus_infrastructure::workspace_content_operation::{
  PgWorkspaceContentAuthorizationSource, PgWorkspaceContentCopyPublicationRepository, PgWorkspaceContentGraphSource,
  PgWorkspaceContentMovePublicationRepository, PgWorkspaceContentOperationRepository,
  PgWorkspaceContentRedirectRepository,
};
use myoxus_worker::{
  JobConfigSnapshot, WorkerRuntime,
  config::{QueueConfig, RuntimeConfig},
};
use sqlx::postgres::PgPoolOptions;
use tokio::net::TcpListener;
use tokio::sync::watch;
use tracing::{debug, error, info, instrument, trace, warn};
use tracing_subscriber::{layer::SubscriberExt, reload, util::SubscriberInitExt};

const API_WORKER_THREAD_STACK_SIZE: usize = 8 * 1024 * 1024;

fn bundled_static_fonts_path() -> std::path::PathBuf {
  let relative = std::path::PathBuf::from("static/fonts");
  if relative.is_dir() {
    return relative;
  }
  let manifest_relative = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
    .parent()
    .and_then(|path| path.parent())
    .map(|server_root| server_root.join("static/fonts"));
  match manifest_relative {
    Some(path) if path.is_dir() => path,
    _ => relative,
  }
}

type TracingHandles = (
  myoxus_api::logging::ReloadFn,
  Option<tracing_appender::non_blocking::WorkerGuard>,
  Option<myoxus_api::otlp::SdkTracerProvider>,
);

/// Initialise the global tracing subscriber.
///
/// Returns `(reload_fn, guard, otlp_provider)` where `guard` is `Some` when a
/// file sink is active and `otlp_provider` is `Some` when `tracing.otlp.enabled`
/// is `true`. Both handles **must** be kept alive for the duration of the
/// program; shutting down `otlp_provider` after worker joins flushes pending
/// span batches cleanly.
#[instrument(skip(config))]
fn init_tracing(config: &AppConfig) -> Result<TracingHandles, Box<dyn std::error::Error>> {
  let filter_str = std::env::var("RUST_LOG")
    .ok()
    .filter(|s| !s.is_empty())
    .unwrap_or_else(|| config.logging.level.clone());
  let env_filter = tracing_subscriber::EnvFilter::new(&filter_str);
  let stdout_layer = tracing_subscriber::fmt::layer();
  let otlp_provider = myoxus_api::otlp::build_otlp_tracer_provider(&config.tracing.otlp, config.additional_ca.as_ref())
    .map_err(|error| format!("failed to initialize OTLP tracing: {error}"))?;

  if let Some(path) = &config.logging.file_path {
    let log_path = Path::new(path);
    let directory = log_path
      .parent()
      .filter(|p| !p.as_os_str().is_empty())
      .unwrap_or(Path::new("."));
    std::fs::create_dir_all(directory)?;
    let stem = log_path
      .file_stem()
      .and_then(OsStr::to_str)
      .ok_or("logging.file_path must include a valid filename stem")?;
    let ext = log_path.extension().and_then(OsStr::to_str).unwrap_or("log");

    // Use the builder API so the filename becomes `{stem}.{date}.{ext}` (e.g.
    // `myoxus.2026-03-30.log`), which always ends with `.{ext}` regardless of
    // rotation mode.  The builder also handles automatic pruning via
    // `max_log_files`, replacing the old `prune_rotated_logs` startup pass.
    let rotation = match config.logging.rotation {
      LogRotation::Daily => tracing_appender::rolling::Rotation::DAILY,
      LogRotation::Hourly => tracing_appender::rolling::Rotation::HOURLY,
      LogRotation::Never => tracing_appender::rolling::Rotation::NEVER,
    };
    let max_files = if config.logging.rotation != LogRotation::Never {
      config.logging.max_files
    } else {
      0 // never-rotation: no pruning
    };
    let file_appender = tracing_appender::rolling::RollingFileAppender::builder()
      .rotation(rotation)
      .filename_prefix(stem)
      .filename_suffix(ext)
      .max_log_files(max_files)
      .build(directory)
      .map_err(|e| format!("failed to create rolling file appender: {e}"))?;

    let (non_blocking, guard) = tracing_appender::non_blocking(file_appender);
    let file_layer = tracing_subscriber::fmt::layer()
      .with_ansi(false)
      .with_writer(non_blocking);

    let (filter_layer, reload_handle) = reload::Layer::new(env_filter);
    let otlp_layer = otlp_provider
      .as_ref()
      .map(|provider| tracing_opentelemetry::layer().with_tracer(myoxus_api::otlp::tracer(provider)));
    tracing_subscriber::registry()
      .with(filter_layer)
      .with(stdout_layer)
      .with(file_layer)
      .with(otlp_layer)
      .init();
    info!(
      log_dir = %directory.display(),
      log_stem = stem,
      rotation = ?config.logging.rotation,
      max_files = config.logging.max_files,
      otlp_enabled = otlp_provider.is_some(),
      "logging initialized with console and rolling-file sink (reload enabled)"
    );
    let reload_fn: myoxus_api::logging::ReloadFn = Arc::new(move |filter_str: &str| {
      let new_filter = tracing_subscriber::EnvFilter::new(filter_str);
      reload_handle
        .reload(new_filter)
        .map_err(|e| format!("failed to reload EnvFilter: {e}"))
    });
    return Ok((reload_fn, Some(guard), otlp_provider));
  }

  let (filter_layer, reload_handle) = reload::Layer::new(env_filter);
  let otlp_layer = otlp_provider
    .as_ref()
    .map(|provider| tracing_opentelemetry::layer().with_tracer(myoxus_api::otlp::tracer(provider)));
  tracing_subscriber::registry()
    .with(filter_layer)
    .with(stdout_layer)
    .with(otlp_layer)
    .init();
  info!(
    otlp_enabled = otlp_provider.is_some(),
    "logging initialized with console sink (reload enabled)"
  );
  let reload_fn: myoxus_api::logging::ReloadFn = Arc::new(move |filter_str: &str| {
    let new_filter = tracing_subscriber::EnvFilter::new(filter_str);
    reload_handle
      .reload(new_filter)
      .map_err(|e| format!("failed to reload EnvFilter: {e}"))
  });
  Ok((reload_fn, None, otlp_provider))
}

#[instrument(skip(checks, detail))]
fn push_startup_check(
  checks: &mut Vec<StartupCheckSnapshot>,
  name: String,
  category: StartupCheckCategory,
  code: String,
  detail: impl Into<String>,
) {
  trace!("recording startup check snapshot");
  checks.push(StartupCheckSnapshot {
    name,
    status: "pass".to_string(),
    category,
    code,
    detail: detail.into(),
    checked_at: Utc::now(),
  });
}

#[instrument(skip(err))]
fn log_startup_failure(check_name: &str, err: &StartupCheckError) {
  error!(
    check_name,
    code = err.code(),
    category = ?err.category(),
    error = %err,
    "startup check failed"
  );
}

async fn shutdown_signal() {
  #[cfg(unix)]
  {
    use tokio::signal::unix::{SignalKind, signal};
    let mut terminate = signal(SignalKind::terminate()).expect("static: install SIGTERM signal handler");
    tokio::select! {
      _ = tokio::signal::ctrl_c() => {},
      _ = terminate.recv() => {},
    }
  }
  #[cfg(not(unix))]
  {
    tokio::signal::ctrl_c()
      .await
      .expect("static: install shutdown signal handler");
  }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
  if std::env::args().nth(1).as_deref() == Some(myoxus_api::copilot_context_parser::PARSE_ARGUMENT) {
    return myoxus_api::copilot_context_parser::parse_child();
  }
  if std::env::args().nth(1).as_deref() == Some(myoxus_api::copilot_context_parser::SEARCH_TEXT_PARSE_ARGUMENT) {
    return myoxus_api::copilot_context_parser::parse_search_text_child();
  }
  myoxus_infrastructure::tls::initialize_crypto_provider();
  let mut config = AppConfig::load()?;
  let additional_ca = myoxus_api::config::load_global_ca_bundle(&config)?;
  config.additional_ca = additional_ca.clone();
  if let Some(bundle) = &additional_ca {
    myoxus_infrastructure::git_sync::ca_bundle::initialize(bundle)?;
  }
  tokio::runtime::Builder::new_multi_thread()
    .thread_name("myoxus-api")
    .thread_stack_size(API_WORKER_THREAD_STACK_SIZE)
    .enable_all()
    .build()?
    .block_on(run(config, additional_ca))
}

async fn run(
  mut config: AppConfig,
  additional_ca: Option<myoxus_infrastructure::tls::ValidatedCaBundle>,
) -> Result<(), Box<dyn std::error::Error>> {
  // `_log_guard` keeps the non-blocking file-appender writer thread alive.
  // `otlp_provider` is flushed and shut down explicitly after worker joins.
  let (reload_fn, _log_guard, otlp_provider) = init_tracing(&config)?;
  // Emit any warnings that were buffered before the tracing subscriber was ready.
  drain_startup_warnings();

  // Build the LoggingService from config and the reload handle.
  let logging_service = {
    use myoxus_api::logging::{LogLevel, LoggingService};
    use std::collections::HashMap;
    use std::str::FromStr as _;
    let global_level =
      LogLevel::from_str(config.logging.level.split(',').next().unwrap_or("info")).unwrap_or(LogLevel::Info);
    // No per-module config overrides yet — all groups use recommended defaults.
    let config_modules: HashMap<String, String> = HashMap::new();
    Arc::new(LoggingService::new_with_max_history(
      &config_modules,
      global_level,
      reload_fn,
      config.logging.max_history,
    ))
  };

  // STRUCT-09: Reject well-known placeholder private key in production
  let run_mode = std::env::var("RUN_MODE").unwrap_or_else(|_| "development".into());
  if config.crypto.private_key == "myoxus-change-me-private-key" {
    if run_mode == "production" {
      error!(
        "FATAL: crypto.private_key is set to the default placeholder. Set MYOXUS__CRYPTO__PRIVATE_KEY to a unique secret before running in production."
      );
      return Err("insecure default crypto.private_key in production".into());
    }
    warn!(
      "crypto.private_key is set to the default placeholder — acceptable for development, but MUST be changed for production"
    );
  }

  let mut startup_checks: Vec<StartupCheckSnapshot> = Vec::new();
  info!(
    max_connections = config.database.max_connections,
    min_connections = config.database.min_connections,
    acquire_timeout_seconds = config.database.acquire_timeout_seconds,
    "connecting to postgres with pool options"
  );
  let pool = PgPoolOptions::new()
    .max_connections(config.database.max_connections)
    .min_connections(config.database.min_connections)
    .acquire_timeout(std::time::Duration::from_secs(config.database.acquire_timeout_seconds))
    .connect_with(myoxus_infrastructure::tls::postgres::connect_options(
      &config.database.url,
      config.additional_ca.as_ref(),
    )?)
    .await?;

  // Run database migrations before any readiness checks
  info!("applying database migrations");
  myoxus_infrastructure::migrations::run(&pool).await.map_err(|e| {
    error!(error = %e, "database migration failed");
    Box::new(e) as Box<dyn std::error::Error>
  })?;
  info!("database migrations applied successfully");

  // Run synchronous, idempotent Stage-2 doc_kind/overview/database_row cutover
  // under a global PostgreSQL advisory lock before startup checks, workers, or
  // HTTP/WS ingress begin.
  info!("running synchronous doc_kind Stage-2 cutover");
  myoxus_infrastructure::doc_kind_cutover::run_stage2_cutover(&pool)
    .await
    .map_err(|e| {
      error!(error = %e, "doc_kind Stage-2 cutover failed");
      Box::new(e) as Box<dyn std::error::Error>
    })?;
  info!("doc_kind Stage-2 cutover verified complete");
  let reminder_roots = myoxus_infrastructure::scheduling::reminders::initialize(&pool).await?;
  info!(reminder_roots, "Calendar reminder timing initialized before workers");

  // Infrastructure bootstrap uses the file/ENV snapshot. Once PostgreSQL is
  // reachable, all registered DB overrides are applied once and deserialized
  // back into the final typed AppConfig before business services are built.
  let file_config = config.clone();
  let startup_app_config_values = myoxus_infrastructure::app_config::load_validated_app_config_values(&pool).await?;
  config = config.with_database_overrides(&startup_app_config_values)?;
  // Resolve once from the merged startup snapshot. Live saves never reload catalogs.
  let configured_root = std::path::Path::new(&config.templates.root_dir);
  let template_root = if configured_root.is_absolute() {
    configured_root.to_path_buf()
  } else {
    std::env::current_dir()?.join(configured_root)
  };
  // The executable-owned expectation must match the single mounted pointer
  // before any Registry publication, managed reconciliation or traffic starts.
  let feature_sources = Arc::new(myoxus_infrastructure::feature_bundles::capture_feature_source_set(
    &template_root,
    &myoxus_infrastructure::feature_bundles::packaged_feature_release_manifest()?,
  )?);
  let database_starter_catalog = Arc::new(feature_sources.resolved.databases.clone());
  let assistant_package_catalog = Arc::new(feature_sources.resolved.assistants.clone());
  let instance_id = uuid::Uuid::new_v4();
  let base_html_catalog = Arc::new(
    myoxus_infrastructure::feature_bundles::capture_html_catalog_from_root(&template_root.join("html"))
      .map_err(|error| format!("HTML template catalog: {error}"))?,
  );
  let html_overlay_catalog = Arc::new(
    myoxus_infrastructure::template_slot_override::OverlayHtmlCatalog::new(base_html_catalog, instance_id)
      .map_err(|error| format!("HTML template overlay catalog: {error}"))?,
  );
  html_overlay_catalog
    .reload_from_db(&pool)
    .await
    .map_err(|error| format!("HTML template slot overrides reload: {error}"))?;
  let base_mail_catalog = Arc::new(
    myoxus_infrastructure::feature_bundles::capture_mail_catalog_from_root(&template_root.join("mail"))
      .map_err(|error| format!("mail template catalog: {error}"))?,
  );
  let mail_overlay_catalog = Arc::new(
    myoxus_infrastructure::template_slot_override::OverlayMailCatalog::new(base_mail_catalog, instance_id)
      .map_err(|error| format!("mail template overlay catalog: {error}"))?,
  );
  mail_overlay_catalog
    .reload_from_db(&pool)
    .await
    .map_err(|error| format!("mail template slot overrides reload: {error}"))?;
  let config_overrides = Arc::new(tokio::sync::RwLock::new(
    myoxus_api::config_reload::ConfigOverrides::from_sources(&file_config, &startup_app_config_values),
  ));
  logging_service
    .apply_canonical_filter(&config.logging.level)
    .await
    .map_err(|error| format!("failed to apply canonical startup logging.level: {error}"))?;
  info!(
    override_count = startup_app_config_values.len(),
    "materialized canonical database configuration overrides"
  );

  let git_sync_ca_bundle = if config.tls.additional_ca_bundle_path.is_some() {
    additional_ca.clone()
  } else {
    myoxus_api::config::materialize_git_sync_https_ca_bundle(&config)?
  };
  if let Some(bundle) = &git_sync_ca_bundle {
    info!(
      canonical_path = %bundle.canonical_path.display(),
      certificate_count = bundle.certificate_count,
      snapshot_id = %bundle.snapshot_id,
      source = if config.tls.additional_ca_bundle_path.is_some() {
        "bootstrap_file_env"
      } else {
        "legacy_git_only_migration_required"
      },
      policy = "additional_ca_plus_system_roots",
      restart_required = true,
      "materialized restart-bound Git-Sync HTTPS CA bundle"
    );
  }
  let trust_source = config.source_snapshot.resolve(
    myoxus_contracts::effective_config::find_descriptor("tls.additional_ca_bundle_path")
      .expect("registered TLS setting"),
    &std::collections::HashMap::new(),
  )?;
  push_startup_check(
    &mut startup_checks,
    "additional_ca_trust".to_string(),
    StartupCheckCategory::Config,
    if config.tls.additional_ca_bundle_path.is_none() && startup_app_config_values.contains_key("git_sync.https_ca_bundle_path") {
      "tls_legacy_git_migration_required"
    } else {
      "tls_bootstrap_loaded"
    }
    .to_string(),
    serde_json::json!({
      "source": trust_source.winning_source,
      "source_key": trust_source.winning_key,
      "additional_ca_count": additional_ca.as_ref().map_or(0, |bundle| bundle.certificate_count),
      "legacy_git_ca_count": if config.tls.additional_ca_bundle_path.is_none() { git_sync_ca_bundle.as_ref().map_or(0, |bundle| bundle.certificate_count) } else { 0 },
      "snapshot_id": additional_ca.as_ref().map_or("library-public-roots", |bundle| bundle.snapshot_id.as_str()),
      "restart_required": true,
      "transport_cutover_complete": false
    })
    .to_string(),
  );
  let git_token_rotation_service = Arc::new(myoxus_application::git_sync::GitTokenRotationService::new(
    Arc::new(myoxus_infrastructure::git_sync::SqlxGitSyncStore::new(pool.clone())),
    Arc::new(myoxus_infrastructure::git_sync::GitSyncTokenCredentialCodec::new(
      config.crypto.private_key.clone(),
    )),
    vec![Arc::new(
      myoxus_infrastructure::git_sync::GitLabTokenRotationAdapter::new(
        std::time::Duration::from_secs(config.git_sync.network_timeout_secs),
        git_sync_ca_bundle.as_ref(),
      )?,
    )],
  ));
  let password_reset_ttl_seconds = config.auth.password_reset_ttl_seconds;
  info!(
    password_reset_ttl_seconds,
    source = if startup_app_config_values.contains_key("auth.password_reset_ttl_seconds") {
      "database_override"
    } else {
      "server_config"
    },
    "materialized restart-bound password-reset policy"
  );

  // P-THEME-DB-SRV-02/03: materialize the server-owned theme, typography and
  // font catalog before readiness so runtime projections can rely on DB rows
  // instead of client-side presets or ad-hoc app_configs branding JSON.
  match myoxus_infrastructure::branding::seed_system_theme_branding(&pool).await {
    Ok(stats) if stats.total_rows_materialized() == 0 => debug!("P-THEME-DB: theme branding catalog already seeded"),
    Ok(stats) => info!(
      font_families = stats.font_families,
      font_assets = stats.font_assets,
      color_schemas = stats.color_schemas,
      color_values = stats.color_values,
      typography_sets = stats.typography_sets,
      typography_styles = stats.typography_styles,
      themes = stats.themes,
      global_profile_created = stats.global_profile_created,
      "P-THEME-DB: theme branding catalog seeded"
    ),
    Err(err) => {
      error!(error = %err, "P-THEME-DB: failed to seed theme branding catalog");
      return Err(format!("failed to seed theme branding catalog: {err}").into());
    }
  }

  match myoxus_infrastructure::document_metadata::sync_document_default_language_from_locale(
    &pool,
    &config.i18n.default_locale,
    &myoxus_api::config::AppConfigStartupValidator,
  )
  .await
  {
    Ok(stats) => info!(
      configured_locale = %stats.configured_locale,
      resolved_language = %stats.resolved_language_key,
      organization_defaults_updated = stats.organization_defaults_updated,
      "document metadata default language synchronized from server i18n config"
    ),
    Err(err) => {
      error!(error = %err, "failed to synchronize document metadata default language");
      return Err(format!("failed to synchronize document metadata default language: {err}").into());
    }
  }

  if let Err(err) = verify_database_readiness(&pool).await {
    log_startup_failure("database_readiness", &err);
    return Err(Box::new(err) as Box<dyn std::error::Error>);
  }
  push_startup_check(
    &mut startup_checks,
    "database_readiness".to_string(),
    StartupCheckCategory::Permissions,
    "database_readiness_passed".to_string(),
    "database connectivity, schema, and privileges verified",
  );
  // The check is intentionally unconditional (not gated on `indexer.enabled`):
  //   - The `search_content` table is always created by migrations and is
  //     expected to exist regardless of whether indexing is active.
  //   - The "indexer" is not a remote/external service — it is backed entirely
  //     by PostgreSQL FTS + pgvector (no separate process, no remote socket).
  //     Its readiness is therefore equivalent to database readiness.
  //   - `indexer.enabled` only controls whether new indexing jobs are enqueued;
  //     it does NOT mean canonical search content is absent.
  //
  // Conscious decision: no separate indexer-specific connectivity check is
  // needed at startup. The DB readiness check above already covers the
  // infrastructure. See `docs/dev/server/production-readiness.md` for the
  // architectural rationale.
  if let Err(err) = verify_search_content_readiness(&pool).await {
    log_startup_failure("search_content_readiness", &err);
    return Err(Box::new(err) as Box<dyn std::error::Error>);
  }
  push_startup_check(
    &mut startup_checks,
    "search_content_readiness".to_string(),
    StartupCheckCategory::Permissions,
    "search_content_readiness_passed".to_string(),
    "search_content table and FTS operators verified",
  );
  let redis_adapters = match verify_redis_readiness(&config.redis, config.additional_ca.as_ref()).await {
    Ok(adapters) => adapters,
    Err(err) => {
      log_startup_failure("redis_readiness", &err);
      return Err(Box::new(err) as Box<dyn std::error::Error>);
    }
  };

  // Reuse the startup-owned `instance_id` created before catalog setup so
  // every cluster adapter (template overlays, cache bus, WebSocket fan-out)
  // shares one self-skip identity.
  let cache_adapter = redis_adapters.cache.map(Arc::new);
  if let Some(ref cache_redis) = cache_adapter {
    html_overlay_catalog.attach_redis(cache_redis.clone());
    mail_overlay_catalog.attach_redis(cache_redis.clone());
  }
  let session_adapter: Arc<dyn RedisPort> = Arc::new(redis_adapters.session);
  let queue_connector = redis_adapters.queue.connector().clone();
  let queue_namespace = config.redis.role_namespace(RedisRole::Queue);
  let socket_adapter = redis_adapters.socket.map(Arc::new);
  let socket_enabled = socket_adapter.is_some();
  let redis_ws_adapter = socket_adapter
    .as_ref()
    .map(|adapter| Arc::new(RedisWsAdapter::new(instance_id, adapter.clone())));
  let lock_adapter = Arc::new(redis_adapters.lock);
  let lock_redis: Arc<dyn RedisPort> = lock_adapter.clone();
  let distributed_lock_adapter: Arc<dyn DistributedLockPort> = lock_adapter;

  push_startup_check(
    &mut startup_checks,
    "redis_readiness".to_string(),
    StartupCheckCategory::Network,
    "redis_readiness_passed".to_string(),
    "redis enabled and reachable for cache/session/queue/socket/lock profiles",
  );
  info!(
    cache_namespace = %config.redis.role_namespace(RedisRole::Cache),
    cache_enabled = cache_adapter.is_some(),
    session_namespace = %config.redis.role_namespace(RedisRole::Session),
    queue_namespace = %queue_namespace,
    socket_namespace = %config.redis.role_namespace(RedisRole::Socket),
    socket_enabled,
    lock_namespace = %config.redis.role_namespace(RedisRole::Lock),
    "redis role profiles initialized"
  );

  let (redis_port, distributed_lock): (Arc<dyn RedisPort>, Arc<dyn DistributedLockPort>) =
    (session_adapter, distributed_lock_adapter);
  let store = Arc::new(SqlxAuthStore::from_pool(pool.clone()));
  let workspace_store = Arc::new(SqlxWorkspaceStore::new(pool.clone(), database_starter_catalog.clone()));
  let admin_store = Arc::new(SqlxAdminStore::new(pool.clone()));
  // Build the document and blob stores with the canonical workspace quota
  // hierarchy. When a Redis cache
  // adapter is available, `.with_quota_cache()` avoids a DB round-trip on every
  // write by caching the resolved quota and usage in Redis.
  let default_ws_quota_mb = config.storage.default_workspace_quota_mb;

  let doc_store_inner = SqlxDocStore::new(pool.clone())
    .with_field_capture_default_locale(config.i18n.default_locale.clone())
    .with_database_templates(database_starter_catalog.clone())
    .with_quota_config(default_ws_quota_mb);
  // Finish references left by permanent deletions in older releases. This is
  // automatic, idempotent deletion catch-up, never restoration or a manual task.
  if doc_store_inner.purge_legacy_deleted_organizer_links().await.is_err() {
    tracing::error!(
      phase = "permanent_delete_cleanup",
      cause = "DOC_DELETE_ORGANIZER_INVENTORY_FAILED",
      "document_delete.organizer_startup_cleanup_failed"
    );
  }
  let blob_store_inner =
    myoxus_infrastructure::blob::SqlxBlobStore::new(pool.clone()).with_quota_config(default_ws_quota_mb);

  // Wire the quota Redis cache if the cache Redis role is configured.
  let (doc_store_inner, blob_store_inner) = if let Some(cache) = cache_adapter.as_ref() {
    let redis_port: Arc<dyn myoxus_application::ports::RedisPort> = cache.clone();
    let quota_cache = Arc::new(myoxus_infrastructure::quota_cache::QuotaCache::with_all_ttls(
      redis_port,
      &config.redis.namespace,
      config.redis.cache_ttl_quota_seconds,
      config.redis.cache_ttl_usage_seconds,
      config.redis.cache_ttl_git_status_seconds,
    ));
    info!(
      "P112-QUOTA: QuotaCache wired into doc_store + blob_store \
       (quota_ttl={}s usage_ttl={}s)",
      config.redis.cache_ttl_quota_seconds, config.redis.cache_ttl_usage_seconds,
    );
    (
      doc_store_inner.with_quota_cache(quota_cache.clone()),
      blob_store_inner.with_quota_cache(quota_cache),
    )
  } else {
    info!("P112-QUOTA: no cache Redis — QuotaCache dormant, quota resolved from DB on every write");
    (doc_store_inner, blob_store_inner)
  };

  let doc_store = Arc::new(doc_store_inner);
  let comment_store = Arc::new(SqlxCommentRepository::new(pool.clone()));
  let notification_store = Arc::new(SqlxNotificationRepository::new(pool.clone()));
  let blob_store = Arc::new(blob_store_inner);
  let outbox_events = Arc::new(SqlxOutboxEventPublisher::new(pool.clone()));

  let mailer: Arc<dyn MailPort> = if config.mail.smtp_host.is_some() {
    Arc::new(
      SmtpMailAdapter::with_provider(
        config.mail.clone().into_adapter_config(),
        config.additional_ca.clone(),
        mail_overlay_catalog.clone(),
      )
      .with_rendering_config(config.server.origin.clone(), config.i18n.default_locale.clone()),
    )
  } else {
    Arc::new(LogMailAdapter)
  };

  let storage_adapter: Arc<StorageAdapter> = match config.storage.backend {
    StorageBackend::S3 | StorageBackend::R2 => {
      let bucket = config
        .storage
        .bucket
        .as_deref()
        .ok_or("storage.bucket is required for s3/r2 backend")?;
      info!(
          backend = ?config.storage.backend,
          bucket,
          prefix = ?config.storage.prefix,
          endpoint = ?config.storage.endpoint,
          signed_url_ttl_seconds = config.storage.signed_url_ttl_seconds,
          "initializing object storage backend"
      );
      Arc::new(StorageAdapter::new_s3(
        S3StorageConfig {
          bucket,
          prefix: config.storage.prefix.as_deref(),
          endpoint: config.storage.endpoint.as_deref(),
          region: config.storage.region.as_deref(),
          access_key: config.storage.access_key.as_deref(),
          secret_key: config.storage.secret_key.as_deref(),
          io_timeout_seconds: Some(config.storage.io_timeout_seconds),
          max_retries: Some(config.storage.s3_max_retries),
        },
        config.additional_ca.as_ref(),
      )?)
    }
    StorageBackend::Local => {
      let root = config.storage.root.as_deref().unwrap_or("./storage");
      if let Err(err) = verify_local_storage_path_readiness(root) {
        log_startup_failure("local_storage_path_readiness", &err);
        return Err(Box::new(err) as Box<dyn std::error::Error>);
      }
      push_startup_check(
        &mut startup_checks,
        "local_storage_path_readiness".to_string(),
        StartupCheckCategory::Permissions,
        "local_storage_path_ready".to_string(),
        format!("local storage root validated: {root}"),
      );
      if let Err(err) = verify_local_storage_free_space(root, config.storage.min_free_space_bytes()) {
        log_startup_failure("local_storage_free_space", &err);
        return Err(Box::new(err) as Box<dyn std::error::Error>);
      }
      push_startup_check(
        &mut startup_checks,
        "local_storage_free_space".to_string(),
        StartupCheckCategory::Storage,
        "local_storage_free_space_ok".to_string(),
        format!(
          "free space threshold satisfied: {} MB",
          config.storage.min_free_space_mb
        ),
      );
      info!(
          backend = ?config.storage.backend,
          root,
          min_free_space_mb = config.storage.min_free_space_mb,
          signed_url_ttl_seconds = config.storage.signed_url_ttl_seconds,
          "initializing local filesystem storage backend"
      );
      Arc::new(StorageAdapter::new_fs(root)?)
    }
  };
  // Snapshot the opendal operator for typed sub-stores (PDF blob store) before
  // we upcast the adapter to the BlobStoragePort trait object.
  let storage_operator = storage_adapter.operator();
  let storage: Arc<dyn myoxus_application::ports::BlobStoragePort> = storage_adapter.clone();
  if let Err(err) = verify_blob_storage_readiness(storage.as_ref()).await {
    log_startup_failure("blob_storage_readiness", &err);
    return Err(Box::new(err) as Box<dyn std::error::Error>);
  }
  push_startup_check(
    &mut startup_checks,
    "blob_storage_readiness".to_string(),
    StartupCheckCategory::Storage,
    "blob_storage_probe_ok".to_string(),
    "blob write/read/delete probe succeeded",
  );

  let auth_service = AuthService::new_with_token_ttls(
    store.clone(),
    mailer.clone(),
    storage.clone(),
    config.server.session_ttl,
    config.server.session_ttr,
    config.server.magic_link_ttl_seconds,
    password_reset_ttl_seconds,
  )?
  .with_mail_defaults(myoxus_application::auth::UserPreferenceDefaults {
    locale: config.i18n.default_locale.clone(),
    ..Default::default()
  })
  .with_password_policy_provider(Arc::new(myoxus_api::config_reload::RuntimePasswordPolicyProvider::new(
    config.auth.password_requirements.clone(),
    config_overrides.clone(),
  )))
  .with_session_revocation_observer(Arc::new(myoxus_api::websocket::WebsocketSessionRevocationObserver))
  .with_session_revocation_effects(Arc::new(
    myoxus_infrastructure::cache_invalidation::RedisSessionRevocationEffects::new(cache_adapter.clone(), instance_id),
  ));
  let workspace_service = WorkspaceService::new_with_events(workspace_store.clone(), outbox_events.clone());
  let admin_service = AdminService::new(admin_store);
  // P103-D-01: Wire DocCache into DocService so all P102-CACHE caches are
  // active in production. Gracefully skipped when the cache Redis role is not
  // configured (single-instance / dev deployments without Redis).
  let doc_cache_config = RedisDocCacheConfig {
    snapshot_enabled: config.redis.doc_snapshot_cache_enabled,
    snapshot_ttl: config.redis.cache_ttl_doc_snapshot_seconds,
    snapshot_max_size_bytes: (config.redis.doc_snapshot_cache_max_size_mb as usize) * 1024 * 1024,
    metadata_enabled: config.redis.doc_metadata_cache_enabled,
    metadata_ttl: config.redis.cache_ttl_doc_metadata_seconds,
    metadata_projection_enabled: config.redis.doc_metadata_projection_cache_enabled,
    metadata_projection_ttl: config.redis.cache_ttl_doc_metadata_projection_seconds,
    document_metadata_index_enabled: config.redis.document_metadata_index_cache_enabled,
    document_metadata_index_ttl: config.redis.cache_ttl_document_metadata_index_seconds,
    document_metadata_index_max_size_bytes: (config.redis.document_metadata_index_cache_max_size_mb as usize)
      * 1024
      * 1024,
    view_dedup_enabled: config.redis.doc_view_dedup_enabled,
    compaction_lock_enabled: config.redis.compaction_lock_enabled,
    compaction_lock_ttl: config.redis.compaction_lock_ttl_seconds,
    timestamps_enabled: config.redis.doc_timestamps_cache_enabled,
    timestamps_ttl: config.redis.cache_ttl_doc_timestamps_seconds,
    timestamps_max_docs: config.redis.doc_timestamps_cache_max_docs as usize,
  };
  // P0-04: create the existing server-wide metrics service before DocService
  // so rejected external Yjs ingress is recorded in the same recorder and
  // persistence pipeline as every other collaboration metric.
  let metrics_service = {
    let metrics_cfg = &config.metrics;
    let policy = myoxus_application::metrics::MetricsPolicy {
      enabled: metrics_cfg.enabled,
      categories: metrics_cfg.categories.clone(),
      label_workspace_id_enabled: metrics_cfg.label_workspace_id_enabled,
      cardinality_limit_per_metric: metrics_cfg.cardinality_limit_per_metric,
    };
    let recorder = std::sync::Arc::new(myoxus_application::metrics::InMemoryMetricsRecorder::new(policy));
    let repo: std::sync::Arc<dyn myoxus_domain::metrics::MetricsRepository> =
      std::sync::Arc::new(myoxus_infrastructure::metrics::SqlxMetricsRepository::new(pool.clone()));
    std::sync::Arc::new(myoxus_application::metrics::MetricsService::new(recorder, repo))
  };
  let doc_service = DocService::new_with_decoder_concurrency(doc_store, config.doc.decoder_concurrency)
    .expect("validated doc.decoder_concurrency must fit the decoder gate")
    .with_compaction_thresholds(
      config.redis.compaction_threshold_default as usize,
      config.redis.compaction_threshold_root_doc as usize,
    )
    .with_external_update_ingress_max_bytes(
      config
        .doc
        .ingress
        .max_update_bytes()
        .expect("validated doc.ingress.max_update_mb must fit usize and be non-zero"),
    )
    .with_metrics_service(metrics_service.clone());
  let (doc_service, doc_cache_tuning_handles, doc_metadata_projection_cache) = if let Some(cache_redis) =
    cache_adapter.as_ref()
  {
    let redis_port: Arc<dyn myoxus_application::ports::RedisPort> = cache_redis.clone();
    let doc_cache = Arc::new(DocCache::new(redis_port, "myoxus", &doc_cache_config));
    let tuning_handles = doc_cache.tuning_handles();
    let projection_cache: Arc<dyn DocCachePort> = doc_cache.clone();
    info!(
      "P103-D-01: DocCache wired into DocService (snapshot/metadata/metadata_projection/view_dedup/compaction_lock/timestamps)"
    );
    info!("P104-C: DocCacheTuningHandles extracted for auto-tuning and admin TTL overrides");
    (
      doc_service.with_doc_cache(doc_cache),
      Some(tuning_handles),
      Some(projection_cache),
    )
  } else {
    warn!("P103-D-01: cache Redis not configured — DocCache dormant, all caches disabled");
    (doc_service, None, None)
  };
  let permission_service = Arc::new(myoxus_application::permission::PermissionService::new(
    auth_service.store.clone(),
  ));
  let database_repo = Arc::new(myoxus_infrastructure::workspace_database::PgDatabaseRepository::new(
    pool.clone(),
    database_starter_catalog.clone(),
  ));
  let notification_projector = myoxus_application::notification::mail::NotificationMailProjector::new(store.clone())
    .with_mail_defaults(myoxus_application::auth::UserPreferenceDefaults {
      locale: config.i18n.default_locale.clone(),
      ..Default::default()
    })
    .with_services(
      workspace_service.clone(),
      doc_service.clone(),
      permission_service.clone(),
    )
    .with_database_repository(database_repo.clone(), database_repo.clone());
  let notification_service = Arc::new(NotificationService::new_with_email(
    notification_store,
    mailer.clone(),
    notification_projector,
    config.mail.enable_notification_emails
      && config
        .mail
        .smtp_host
        .as_deref()
        .is_some_and(|host| !host.trim().is_empty()),
  ));
  // P-DB-24: keep an extra handle so the database service can be wired with
  // the same notification service after the rest of `with_services_and_comment`
  // consumes the primary `notification_service` reference.
  let notification_service_for_db = notification_service.clone();
  let auth_adapter = Arc::new(AuthStoreCommentAdapter::new_with_permission_service(
    auth_service.store.clone(),
    permission_service.clone(),
  ));
  let comment_service = Arc::new(CommentService::new_with_mentions(
    comment_store,
    auth_adapter.clone(),
    auth_adapter,
  ));
  let blob_service = Arc::new(myoxus_application::ports::blob_service::BlobService::new(
    blob_store.clone(),
    storage.clone(),
    config.server.origin.clone(),
  ));
  let search_repository = Arc::new(SqlxSearchRepository::new(pool.clone()));
  // Run the startup field-search backfill asynchronously so server readiness
  // is not blocked after an upgrade when many documents need field refresh.
  {
    let startup_search_repository = search_repository.clone();
    tokio::spawn(async move {
      match startup_search_repository.enqueue_field_refresh().await {
        Ok(enqueued) => {
          info!(enqueued, "startup document field search refresh check completed");
        }
        Err(error) => {
          warn!(error = %error, "startup document field search refresh check failed");
        }
      }
    });
  }
  let calendar_repository = Arc::new(SqlxCalendarRepository::new(pool.clone()));
  let calendar_service = Arc::new(CalendarService::new(calendar_repository.clone()));
  let calendar_mail_dispatcher = myoxus_application::calendar::mail::CalendarSchedulingMailDispatcher::new(
    calendar_repository.clone(),
    store.clone(),
    workspace_store.clone(),
    mailer.clone(),
    config.mail.enable_notification_emails,
    config.mail.sender.clone(),
    myoxus_infrastructure::caldav::ical_serializer::calendar_event_to_scheduling,
    myoxus_infrastructure::caldav::ical_serializer::normalize_scheduling_mailbox,
  )
  .with_mail_defaults(myoxus_application::auth::UserPreferenceDefaults {
    locale: config.i18n.default_locale.clone(),
    ..Default::default()
  });

  let native_event_auth_store = auth_service.store.clone();

  let api_key_service = ApiKeyService::new(std::sync::Arc::new(SqlxApiKeyStore::new(pool.clone())));

  // Build the LLM provider registry from copilot config.
  let (llm_provider_registry, _default_model) = build_llm_provider_registry(&config);

  // Git-Sync runners, maintenance, extract metadata, and GraphQL conflict
  // resolution share the same process-local exclusion; Redis (`RedisRole::Lock`)
  // remains the distributed ownership layer.
  let git_sync_locks = myoxus_api::git_sync_engine::locking::new_locks();

  let word_doc_package_store: Arc<dyn myoxus_application::ports::blob::WordDocPackageStoragePort> = Arc::new(
    myoxus_infrastructure::storage::WordDocPackageStore::new(storage_adapter.operator()),
  );
  let state = ApiState::with_services_comment_and_permission(
    config.clone(),
    auth_service,
    workspace_service,
    admin_service,
    doc_service,
    comment_service,
    notification_service,
    blob_service,
    storage,
    permission_service,
  )
  .with_word_doc_package_store(word_doc_package_store)
  .with_mail_overlay_catalog(mail_overlay_catalog.clone())
  .with_html_overlay_catalog(html_overlay_catalog.clone())
  .with_instance_id(instance_id)
  .with_search_repository(search_repository.clone())
  .with_calendar_service(calendar_service)
  .with_metrics_pool(pool.clone())
  .with_config_overrides_handle(config_overrides)
  .with_config_file_baseline(file_config.clone())
  .with_redis_port(redis_port.clone())
  .with_lock_redis(lock_redis.clone())
  .with_git_sync_locks(git_sync_locks.clone())
  .with_telemetry_service({
    // P-Telemetry-B: production ingest service — Postgres repo + Redis
    // dedupe store.  The `redis_port` handle is shared with the cache/lock
    // layer so dedupe entries land under the same Redis instance.
    let repo = std::sync::Arc::new(myoxus_infrastructure::telemetry::SqlxTelemetryRepository::new(
      pool.clone(),
    ));
    let dedupe = std::sync::Arc::new(myoxus_infrastructure::telemetry::RedisTelemetryDedupeStore::new(
      redis_port.clone(),
    ));
    std::sync::Arc::new(myoxus_application::telemetry::TelemetryIngestService::new(repo, dedupe))
  })
  .with_metrics_service(metrics_service)
  .with_distributed_lock(distributed_lock)
  .with_api_key_service(api_key_service)
  .with_git_token_rotation_service(git_token_rotation_service.clone())
  .with_llm_provider_registry(llm_provider_registry)
  .with_logging(logging_service);
  let native_event_service = Arc::new(
    NativeEventService::new(calendar_repository.clone(), native_event_auth_store).with_broadcast(Arc::new(
      SocketCalendarBroadcast::new(redis_ws_adapter.clone(), state.socket_io.clone()),
    )),
  );
  let state = state.with_native_event_service(native_event_service);

  let database_limits = DatabaseLimits {
    max_fields_per_database: config.databases.max_fields_per_database,
    max_views_per_database: config.databases.max_views_per_database,
    default_rows_per_page: config.databases.default_rows_per_page,
    max_rows_per_page: config.databases.max_rows_per_page,
    max_cell_text_bytes: config.databases.max_cell_text_bytes,
    csv_max_bytes: config.databases.csv_max_bytes,
    csv_max_rows: config.databases.csv_max_rows,
    csv_max_columns: config.databases.csv_max_columns,
    csv_sample_rows_for_type_inference: config.databases.csv_sample_rows_for_type_inference,
    notion_max_bytes: config.databases.notion_max_bytes,
    max_reminders_per_user_per_cell: config.databases.max_reminders_per_user_per_cell,
    max_reminder_offset_minutes: config.databases.max_reminder_offset_minutes,
    ..DatabaseLimits::default()
  };
  let database_doc_service = state.doc().clone();
  let database_permission_service = state.permission_service();
  let workspace_tag_repo: Arc<dyn myoxus_domain::workspace_tags::WorkspaceTagRepository> =
    Arc::new(myoxus_infrastructure::workspace_tags::PgWorkspaceTagRepository::new(
      pool.clone(),
      database_starter_catalog.clone(),
    ));
  let database_change_notifications: Arc<
    dyn myoxus_application::ports::database_change::DatabaseChangeNotificationPort,
  > = Arc::new(myoxus_api::websocket::SocketDatabaseBroadcast::new(
    redis_ws_adapter.clone(),
  ));
  let workspace_tag_service = Arc::new(
    myoxus_application::workspace_tags::WorkspaceTagService::new(
      workspace_tag_repo.clone(),
      database_permission_service.clone(),
    )
    .with_post_commit_effects(
      database_doc_service.doc_cache().cloned(),
      database_change_notifications.clone(),
    ),
  );
  let state = state.with_workspace_tag_service(workspace_tag_service.clone());

  // SC-M-01: Wire the Redis socket adapter for cross-instance WebSocket state.
  // The default redis.url also supplies this role. A missing role-specific
  // adapter disables cross-instance socket coordination, not Redis itself.
  let state = if let Some(ws_adapter) = redis_ws_adapter {
    info!("SC-M-01: Redis WebSocket adapter enabled for cross-instance coordination");
    state.with_redis_ws_adapter(ws_adapter)
  } else {
    info!("SC-M-01: Redis Socket role not configured; cross-instance socket coordination unavailable");
    state
  };
  // P84-I: Wire the cache invalidation bus for cross-instance cache sync.
  // Uses the cache Redis adapter. If no cache adapter is configured,
  // invalidation remains local-only (single-instance deployment).
  let state = if let Some(adapter) = cache_adapter.as_ref() {
    let bus = Arc::new(myoxus_api::cache_bus::CacheInvalidationBus::new(
      instance_id,
      adapter.clone(),
    ));
    info!(%instance_id, "P84-I: CacheInvalidationBus enabled for cross-instance cache sync");
    // P84-I-II: Also wire the cache Redis adapter for three-tier caching (L2).
    let adapter_port: Arc<dyn myoxus_application::ports::RedisPort> = adapter.clone();
    info!("P84-I-II: Redis L2 cache layer enabled for three-tier caching");
    state.with_cache_bus(bus).with_cache_redis(adapter_port)
  } else {
    info!("P84-I: No cache Redis adapter — cache invalidation is local-only, L2 cache disabled");
    state
  };

  // Always create the template registry service so it can be enabled at
  // runtime via the admin GUI (app_configs DB toggle) without server restart.
  // The enabled/disabled check happens at handler time, not at startup.
  let template_store = Arc::new(myoxus_infrastructure::template_registry::SqlxTemplateRegistryStore::new(pool.clone()));
  let template_zip_limits = myoxus_application::template_registry::TemplateRegistryZipLimits {
    max_entries: config.template_registry.zip_limits.max_entries,
    max_total_uncompressed_size_mb: config.template_registry.zip_limits.max_total_uncompressed_size_mb,
    max_entry_uncompressed_size_mb: config.template_registry.zip_limits.max_entry_uncompressed_size_mb,
    max_compression_ratio: config.template_registry.zip_limits.max_compression_ratio,
    max_path_length: config.template_registry.zip_limits.max_path_length,
  };
  let mut template_service = myoxus_application::template_registry::TemplateRegistryService::new(template_store)
    .with_materialization(state.doc().clone(), state.storage().clone())
    .with_asset_materialization(state.blob_service())
    .with_telemetry(state.telemetry_arc())
    .with_zip_limits(template_zip_limits);
  if let Some(adapter) = socket_adapter {
    template_service = template_service.with_builder_notifications(Arc::new(
      myoxus_infrastructure::redis::workspace_broadcast::RedisTemplateBuilderNotifications(adapter),
    ));
  }
  info!(
    config_enabled = state.config.template_registry.enabled,
    zip_max_entries = template_zip_limits.max_entries,
    zip_max_total_uncompressed_size_mb = template_zip_limits.max_total_uncompressed_size_mb,
    zip_max_entry_uncompressed_size_mb = template_zip_limits.max_entry_uncompressed_size_mb,
    zip_max_compression_ratio = template_zip_limits.max_compression_ratio,
    zip_max_path_length = template_zip_limits.max_path_length,
    "template registry service created (runtime-toggleable via admin settings)"
  );
  let state = state
    .with_template_registry_service(template_service.clone())
    .with_feature_sources(feature_sources.clone());

  // P113-AUDIT: Wire the real PgAuditLogStore-backed recorder once the DB pool is available.
  let state = {
    let audit_store = myoxus_infrastructure::audit::PgAuditLogStore::new(pool.clone());
    let recorder = myoxus_application::audit::AuditRecorder::new(std::sync::Arc::new(audit_store));
    state.with_audit_recorder(recorder)
  };

  // P-DB-24: wire the Postgres-backed database activity recorder.
  let state = {
    let activity_store: Arc<dyn myoxus_domain::database_activity::DatabaseActivityStore> = Arc::new(
      myoxus_infrastructure::database_activity::PgDatabaseActivityStore::new(pool.clone()),
    );
    let recorder = myoxus_application::database::activity::DatabaseActivityRecorder::new(activity_store);
    state.with_database_activity_recorder(recorder)
  };

  // Paket-D: Wire the seven SQLx-backed organisation repositories and the
  // two aggregate services (`OrganizationPermissionService`,
  // `ProjectRequestService`) so the GraphQL resolvers in
  // `crate::graphql::organization` can run.
  let state = {
    let organization_repo: Arc<dyn myoxus_domain::repositories::OrganizationRepository> = Arc::new(
      myoxus_infrastructure::organization::PgOrganizationRepository::new(pool.clone()),
    );
    let organization_unit_type_repo: Arc<dyn myoxus_domain::repositories::OrganizationUnitTypeRepository> =
      Arc::new(myoxus_infrastructure::organization::PgOrganizationUnitTypeRepository::new(pool.clone()));
    let organization_unit_repo: Arc<dyn myoxus_domain::repositories::OrganizationUnitRepository> = Arc::new(
      myoxus_infrastructure::organization::PgOrganizationUnitRepository::new(pool.clone()),
    );
    let organization_unit_member_repo: Arc<dyn myoxus_domain::repositories::OrganizationUnitMemberRepository> =
      Arc::new(myoxus_infrastructure::organization::PgOrganizationUnitMemberRepository::new(pool.clone()));
    let organization_unit_workspace_repo: Arc<dyn myoxus_domain::repositories::OrganizationUnitWorkspaceRepository> =
      Arc::new(myoxus_infrastructure::organization::PgOrganizationUnitWorkspaceRepository::new(pool.clone()));
    let organization_policy_repo: Arc<dyn myoxus_domain::repositories::OrganizationPolicyRepository> =
      Arc::new(myoxus_infrastructure::organization::PgOrganizationPolicyRepository::new(pool.clone()));
    let organization_project_request_repo: Arc<dyn myoxus_domain::repositories::OrganizationProjectRequestRepository> =
      Arc::new(myoxus_infrastructure::organization::PgOrganizationProjectRequestRepository::new(pool.clone()));
    let organization_unit_lifecycle_repo: Arc<dyn myoxus_domain::repositories::OrganizationUnitLifecycleRepository> =
      Arc::new(
        myoxus_infrastructure::organization::PgOrganizationUnitLifecycleRepository::new(
          pool.clone(),
          serde_json::to_value(&state.config.oauth.providers).unwrap_or_else(|_| serde_json::json!({})),
        )
        .with_startup_saml_group_mapping(state.config.auth.saml.group_mapping.clone()),
      );
    let organization_unit_lifecycle_service =
      Arc::new(myoxus_application::organization::OrganizationUnitLifecycleService::new(
        organization_unit_lifecycle_repo,
        state.audit_recorder().clone(),
      ));

    let (permission_service, project_request_service, import_export_service) = myoxus_api::organization::build_services(
      pool.clone(),
      organization_repo.clone(),
      organization_unit_type_repo.clone(),
      organization_unit_member_repo.clone(),
      organization_unit_repo.clone(),
      organization_unit_workspace_repo.clone(),
      organization_policy_repo.clone(),
      organization_project_request_repo.clone(),
    );

    info!("organization repositories and services wired");

    state
      .with_organization_template_context_service(Arc::new(
        myoxus_application::organization::OrganizationTemplateContextService::new(
          workspace_store.clone(),
          organization_repo.clone(),
          organization_unit_workspace_repo.clone(),
          organization_unit_repo.clone(),
        ),
      ))
      .with_organization_repo(organization_repo)
      .with_organization_unit_type_repo(organization_unit_type_repo)
      .with_organization_unit_repo(organization_unit_repo)
      .with_organization_unit_member_repo(organization_unit_member_repo)
      .with_organization_unit_workspace_repo(organization_unit_workspace_repo)
      .with_organization_policy_repo(organization_policy_repo)
      .with_organization_project_request_repo(organization_project_request_repo)
      .with_organization_permission_service(permission_service)
      .with_organization_project_request_service(project_request_service)
      .with_organization_import_export_service(import_export_service)
      .with_organization_unit_lifecycle_service(organization_unit_lifecycle_service)
      .with_oidc_group_directory(Arc::new(
        myoxus_infrastructure::organization::HttpOidcGroupDirectory::new(additional_ca.as_ref())?,
      ))
  };

  // P104-C: Attach DocCache tuning handles for runtime TTL overrides and auto-tuning.
  let state = if let Some(handles) = doc_cache_tuning_handles {
    state.with_doc_cache_tuning(handles)
  } else {
    state
  };
  state.set_startup_checks(startup_checks).await;
  info!("core dependency checks passed; continuing startup reconciliation");

  // Build the Redis queue and adapter via the centralized RedisConnector so
  // both direct single-endpoint and Sentinel HA topologies share failover.
  let redis_worker_queue = myoxus_api::work_queue::queue_from_connector(
    queue_connector.clone(),
    format!("bull:{}", queue_namespace.trim_end_matches(":queue")),
  );
  // Normal SQL startup already transferred pending native reminders. No queue
  // worker or replacement timing admission may start before retiring this scan.
  let retired_calendar_scans = redis_worker_queue.retire_calendar_reminder_enqueue_tick().await?;
  info!(retired_calendar_scans, "retired pending Calendar enqueue scans");
  let retired_database_scans = redis_worker_queue.retire_database_reminder_fire_tick().await?;
  let retired_git_ticks = redis_worker_queue.retire_git_sync_schedule_tick().await?;
  tracing::info!(retired_git_ticks, "retired native Git scheduling tick");
  info!(retired_database_scans, "retired pending Database reminder timing ticks");
  let mut registered_startup = myoxus_infrastructure::scheduling::registered_import::RegisteredStartup::acquire(
    &pool,
    queue_connector,
    format!("bull:{}", queue_namespace.trim_end_matches(":queue")),
  )
  .await?;
  let imported = registered_startup.import_pending(chrono::Utc::now()).await?;
  info!(
    retained = imported.retained,
    deduplicated = imported.deduplicated,
    "registered native repeat slots transferred"
  );
  // Database background work and reminder delivery share the canonical Redis
  // queue. Wire the service only after this handle exists; reading it from
  // ApiState earlier would always observe the pre-queue construction state.
  let database_job_enqueuer: Arc<dyn myoxus_application::database::DatabaseJobEnqueuer> =
    Arc::new(RedisDatabaseJobEnqueuer::new(redis_worker_queue.clone()));
  let redis_queue_adapter: Arc<dyn WorkQueuePort> = Arc::new(RedisQueueAdapter {
    queue: redis_worker_queue.clone(),
  });
  template_service.set_reconcile_queue(redis_queue_adapter.clone())?;
  // Publication and delivery use the existing Registry scheduler once its Queue
  // is wired, still before workers or incoming traffic can consume the release.
  let document_registration = myoxus_application::feature_bundle::register_feature_document_sources(
    &template_service,
    &feature_sources.bundles,
    &feature_sources.resolved.active,
  )
  .await?;
  info!(
    registered_versions = document_registration.registered_versions,
    current = document_registration.selection.current.len(),
    operator_current_preserved = document_registration.selection.operator_current_preserved.len(),
    scheduled_workspaces = document_registration.scheduled_workspaces,
    "Feature document sources admitted through native Registry"
  );
  // PostgreSQL owns XWS state and Redis Queue carries content-free wake-ups.
  // The regular runtime supplies Queue, Cache, and Socket Redis roles. Cache
  // and Socket remain post-commit transports, so a transient transport failure
  // leaves the durable outbox pending instead of rolling publication back.
  let workspace_content_operation_repository = Arc::new(PgWorkspaceContentOperationRepository::new(
    pool.clone(),
    database_starter_catalog.clone(),
  ));
  let workspace_content_cluster_coordinator = Arc::new(WorkspaceContentClusterCoordinator::new(
    workspace_content_operation_repository.clone(),
    Arc::new(RedisWorkspaceContentQueueAdapter::new(redis_worker_queue.clone())),
    state
      .cache_bus()
      .cloned()
      .map(|port| port as Arc<dyn WorkspaceContentCacheInvalidationPort>),
    state
      .redis_ws_adapter()
      .cloned()
      .map(|port| port as Arc<dyn WorkspaceContentRealtimePort>),
  ));
  let cache_fanout = state.cache_bus().is_some();
  let realtime_fanout = state.redis_ws_adapter().is_some();
  if cache_fanout && realtime_fanout {
    info!("XWS durable queue recovery and Redis post-commit fanout wired");
  } else {
    warn!(
      cache_fanout,
      realtime_fanout, "XWS durable queue recovery wired with deferred post-commit fanout"
    );
  }
  let workspace_content_authorization_source = PgWorkspaceContentAuthorizationSource::new(pool.clone());
  let workspace_content_authorizer = Arc::new(WorkspaceContentAuthorizer::new(
    state.permission_service(),
    workspace_content_authorization_source.clone(),
  ));
  let workspace_content_control_service = Arc::new(WorkspaceContentControlService::new(
    workspace_content_operation_repository.clone(),
    workspace_content_operation_repository.clone(),
    workspace_content_operation_repository.clone(),
    workspace_content_operation_repository.clone(),
    Arc::new(
      PgWorkspaceContentGraphSource::new(pool.clone(), state.doc().clone()).with_git_capture(Arc::new(
        myoxus_api::git_sync_engine::extract_capture::ExtractGitCapture::new(state.clone()),
      )),
    ),
    workspace_content_authorizer,
    workspace_content_cluster_coordinator.clone(),
    workspace_content_operation_repository.clone(),
    state.storage().clone(),
    state.audit_recorder().clone(),
  ));
  let workspace_content_reference_repository = Arc::new(PgWorkspaceContentRedirectRepository::new(
    pool.clone(),
    state.doc().clone(),
  ));
  let workspace_content_redirect_service = Arc::new(WorkspaceContentRedirectService::new(
    workspace_content_reference_repository.clone(),
    state.permission_service(),
    state.doc().clone(),
  ));
  let state = state
    .with_workspace_content_cluster_coordinator(workspace_content_cluster_coordinator.clone())
    .with_workspace_content_control_service(workspace_content_control_service)
    .with_workspace_content_redirect_service(workspace_content_redirect_service);

  // PDF-Export V2: wire the ICC profile repository, font library repository
  // and a typed PDF blob store on top of the same opendal backend used by
  // general blob storage. All are mandatory for the admin `pdfIccProfiles*`
  // and `pdfFonts*` GraphQL surfaces; without them the resolvers reject calls
  // with a clear "not configured" error.
  let pdf_icc_repo: Arc<dyn myoxus_domain::repositories::PdfIccProfileRepository> = Arc::new(
    myoxus_infrastructure::pdf_export::PgPdfIccProfileRepository::new(pool.clone()),
  );
  let pdf_font_repo: Arc<dyn myoxus_domain::repositories::PdfFontRepository> = Arc::new(
    myoxus_infrastructure::pdf_export::PgPdfFontRepository::new(pool.clone()),
  );
  let pdf_blob_store = Arc::new(myoxus_infrastructure::pdf_export::PdfBlobStore::new(
    storage_operator.clone(),
  ));
  // Workspace-scoped PDF surfaces need the template registry, the
  // per-workspace assignment table, and the split document-branding/PDF
  // settings adapter. All three are mandatory for `availablePdfTemplates`,
  // `documentBrandingProfile` and `pdfExportSettings`.
  let pdf_template_repo: Arc<dyn myoxus_domain::repositories::PdfTemplateRepository> = Arc::new(
    myoxus_infrastructure::pdf_export::PgPdfTemplateRepository::new(pool.clone()),
  );
  let pdf_assignment_repo: Arc<dyn myoxus_domain::repositories::PdfWorkspaceTemplateAssignmentRepository> =
    Arc::new(myoxus_infrastructure::pdf_export::PgPdfWorkspaceTemplateAssignmentRepository::new(pool.clone()));
  let pdf_brand_repo: Arc<dyn myoxus_domain::repositories::PdfWorkspaceBrandAssetRepository> =
    Arc::new(myoxus_infrastructure::pdf_export::PgPdfWorkspaceBrandAssetRepository::new(pool.clone()));
  // P-PDF-TPL-AUDIT-01: render-audit repo. Required in production so the
  // synchronous "render only with audit" guarantee holds — without it the
  // mutation logs a `warn!` and proceeds (legacy / test paths).
  let pdf_render_audit_repo: Arc<dyn myoxus_domain::repositories::PdfExportRenderAuditRepository> =
    Arc::new(myoxus_infrastructure::pdf_export::PgPdfExportRenderAuditRepository::new(pool.clone()));
  // P-DOC-VER-02: workspace-facing document-version picker/settings need the
  // label rows and per-doc opt-in settings wired before GraphQL starts.
  let document_version_repo: Arc<dyn myoxus_domain::repositories::DocumentVersionRepository> =
    Arc::new(myoxus_infrastructure::document_version::PgDocumentVersionRepository::new(pool.clone()));
  let document_version_config = state.config_overrides.clone();
  let capture_enabled = config.doc.history.enabled;
  let capture_interval = i64::try_from(config.doc.history.interval).unwrap_or(i64::MAX);
  let document_version_config_reader: myoxus_infrastructure::document_version::ConfigValuesReader =
    Arc::new(move || {
      let config = document_version_config.clone();
      Box::pin(async move {
        let mut values = config.read().await.overrides.clone();
        values
          .entry("doc.history.enabled".into())
          .or_insert(serde_json::json!(capture_enabled));
        values
          .entry("doc.history.interval".into())
          .or_insert(serde_json::json!(capture_interval));
        values
      })
    });
  let document_version_settings_repo: Arc<dyn myoxus_domain::repositories::DocumentVersioningSettingsRepository> =
    Arc::new(
      myoxus_infrastructure::document_version::PgDocumentVersioningSettingsRepository::new(pool.clone())
        .with_config_values_reader(document_version_config_reader.clone()),
    );
  let document_edit_capture_service = myoxus_application::document_version::DocumentEditCaptureService::new(Arc::new(
    myoxus_infrastructure::document_version::PgDocumentEditCaptureRepository::new(pool.clone())
      .with_field_capture_default_locale(config.i18n.default_locale.clone()),
  ));
  let document_metadata_policy_repo: Arc<dyn myoxus_domain::repositories::DocumentMetadataPolicyRepository> =
    Arc::new(myoxus_infrastructure::document_metadata_policy::PgDocumentMetadataPolicyRepository::new(pool.clone()));
  let mut document_metadata_policy_service =
    myoxus_application::document_metadata_policy::DocumentMetadataPolicyService::new(
      document_metadata_policy_repo.clone(),
    );
  if let Some(cache) = doc_metadata_projection_cache.clone() {
    document_metadata_policy_service = document_metadata_policy_service.with_index_cache(cache);
  }
  let document_metadata_repo =
    Arc::new(myoxus_infrastructure::document_metadata::PgDocumentMetadataRepository::new(pool.clone()));
  let mut document_metadata_service =
    myoxus_application::document_metadata::DocumentMetadataService::new(document_metadata_repo.clone());
  if let Some(cache) = doc_metadata_projection_cache.clone() {
    document_metadata_service = document_metadata_service.with_projection_cache(cache);
  }
  let document_graph_repo: Arc<dyn myoxus_domain::repositories::DocumentGraphRepository> = Arc::new(
    myoxus_infrastructure::document_graph::PgDocumentGraphRepository::new(pool.clone()),
  );
  let document_graph_limits = DocumentGraphLimits {
    max_graph_nodes: config.document_graph.max_graph_nodes,
    max_graph_edges: config.document_graph.max_graph_edges,
    max_occurrences_per_edge: config.document_graph.max_occurrences_per_edge,
    max_reindex_batch: config.document_graph.max_reindex_batch,
    max_catch_up_workspaces: config.document_graph.max_catch_up_workspaces,
    preview_max_chars: config.document_graph.preview_max_chars,
    stale_after_seconds: config.document_graph.stale_after_seconds,
    enqueue_delay_ms: config.document_graph.enqueue_delay_ms,
    max_reindex_attempts: config.document_graph.max_reindex_attempts,
  };
  let document_graph_service = Arc::new(DocumentGraphService::new(
    document_graph_repo,
    Arc::new(state.doc().clone()),
    state.permission_service(),
    Arc::new(document_metadata_service.clone()),
    Some(database_repo.clone()),
    Some(database_repo.clone()),
    Some(redis_queue_adapter.clone()),
    document_graph_limits,
  ));
  state
    .doc()
    .set_document_graph_index_hook(document_graph_service.clone())
    .await;

  // Construct the Database subsystem only after every production collaborator
  // exists. No request can observe a service with late or partial wiring.
  let database_effects = DatabaseMutationEffects::new(
    state
      .database_activity_recorder()
      .unwrap_or_else(myoxus_application::database::activity::DatabaseActivityRecorder::noop),
    Arc::new(state.audit_recorder().clone()),
    notification_service_for_db,
    database_change_notifications,
  );
  let mut database_dependencies = DatabaseServiceDependencies::disabled()
    .with_effects(database_effects.clone())
    .with_blob_service(state.blob_service())
    .with_template_registry(template_service.clone())
    .with_job_queue(database_job_enqueuer)
    .with_workspace_tags(workspace_tag_service);
  if let Some(cache) = doc_metadata_projection_cache {
    database_dependencies = database_dependencies.with_page_inventory_cache(cache);
  }
  let database_services = Arc::new(DatabaseServices::new(
    database_repo.clone(),
    database_doc_service,
    database_permission_service,
    database_limits.clone(),
    workspace_store.clone(),
    database_starter_catalog.clone(),
    database_dependencies,
  ));

  // Catalog admission precedes this per-Database pass. A failed instance must
  // not prevent unrelated workspaces from serving their ready Task containers.
  let managed_report = database_services.definition.initialize_managed_databases().await?;
  info!(
    ready = managed_report.ready,
    unavailable = managed_report.unavailable,
    defaults_ensured = managed_report.defaults_ensured,
    "managed Database startup pass completed"
  );
  for (database_id, reason) in managed_report.failures {
    warn!(%database_id, reason_code = %reason, "managed Database remains unavailable");
  }
  let mut assistant_packages = myoxus_application::workspace::assistant_packages::AssistantPackageService::new(
    assistant_package_catalog,
    database_starter_catalog.clone(),
    database_services.definition.clone(),
    database_services.views.clone(),
    workspace_store.clone(),
    state.config.i18n.default_currency.clone(),
    state.config.i18n.default_locale.clone(),
  )
  .with_context_workflows_enabled(config.workspace_automation.enabled);
  if let Some(documents) = state.document_template_service() {
    assistant_packages = assistant_packages.with_project_placement(documents.clone());
    if let Some(registry) = state.template_registry() {
      assistant_packages = assistant_packages.with_document_components(documents, Arc::new(registry.clone()));
    }
  }
  let assistant_packages = Arc::new(assistant_packages);
  let workspace_automation_repo: Arc<dyn myoxus_domain::repositories::WorkspaceAutomationRepository> = Arc::new(
    myoxus_infrastructure::workspace_automation::PgWorkspaceAutomationRepository::new(pool.clone())
      .with_database_templates(database_starter_catalog.clone()),
  );
  let workspace_automation_webhook = Arc::new(
    myoxus_infrastructure::workspace_automation::ReqwestWorkspaceAutomationWebhookClient::new_ssrf_safe(
      config.additional_ca.as_ref(),
    )
    .expect("workspace automation webhook SSRF client must initialize"),
  );
  let workspace_automation_service = WorkspaceAutomationService::new(
    workspace_automation_repo,
    database_repo.clone(),
    database_repo.clone(),
    state.doc().clone(),
    state.permission_service(),
    state.audit_recorder().clone(),
    Some(redis_queue_adapter.clone()),
    Some(workspace_automation_webhook),
    WorkspaceAutomationLimits {
      enabled: config.workspace_automation.enabled,
      max_actions_per_run: config.workspace_automation.max_actions_per_run,
      max_runs_per_minute: config.workspace_automation.max_runs_per_minute,
      webhook_timeout_seconds: config.workspace_automation.webhook_timeout_seconds,
      max_retry_attempts: config.workspace_automation.max_retry_attempts,
    },
    database_services.editing.clone(),
  )
  .with_context_documents(
    workspace_store.clone(),
    assistant_packages.clone(),
    Arc::new(state.auth().clone()),
  )
  .with_document_review_preflight(
    document_metadata_policy_service.clone(),
    Arc::new(document_metadata_service.clone()),
    Some(state.comment().clone()),
  )
  .with_document_review_automations(
    document_metadata_policy_service.clone(),
    myoxus_application::document_metadata_policy::DocumentStatusTransitionService::with_versioning(
      document_metadata_policy_repo.clone(),
      Arc::new(state.doc().clone()),
      document_version_repo.clone(),
      document_metadata_service.clone(),
    )
    .with_audit_recorder(state.audit_recorder().clone()),
    myoxus_application::document_version::DocumentVersionCreateService::new(
      Arc::new(state.doc().clone()),
      document_version_repo.clone(),
    ),
    document_version_repo.clone(),
    document_metadata_repo.clone(),
  );
  let workspace_automation_service = if let Some(meeting_protocols) = state.meeting_protocol_service() {
    workspace_automation_service.with_calendar_protocols(meeting_protocols)
  } else {
    workspace_automation_service
  };
  let workspace_automation_runtime = Arc::new(
    myoxus_infrastructure::workflow_runtime::GlirulusWorkspaceAutomationRuntime::new(
      pool.clone(),
      workspace_automation_service.native_executor(),
    )
    .with_database_templates(database_starter_catalog.clone())
    .with_optional_automations_enabled(config.workspace_automation.enabled),
  );
  workspace_automation_runtime.readiness().await?;
  let workspace_automation_service =
    Arc::new(workspace_automation_service.with_runtime(workspace_automation_runtime.clone()));
  let task_recurrence = Arc::new(myoxus_application::recurrence::TaskRecurrenceService::new(
    Arc::new(myoxus_infrastructure::recurrence::PgTaskRecurrenceRepository::new(
      pool.clone(),
      database_repo.clone(),
    )),
    database_services.editing.clone(),
  ));
  document_metadata_service = document_metadata_service.with_review_planning(
    myoxus_application::document_metadata::review::ReviewPlanningCapabilities {
      repo: document_metadata_repo,
      packages: assistant_packages.clone(),
      automations: workspace_automation_service.clone(),
      auth: Arc::new(state.auth().clone()),
      defaults: myoxus_application::auth::UserPreferenceDefaults {
        locale: config.i18n.default_locale.clone(),
        ..Default::default()
      },
    },
  );
  let scheduling = Arc::new(
    myoxus_infrastructure::scheduling::PgSchedulingRepository::new(pool.clone(), workspace_automation_runtime.clone())
      .with_task_source(task_recurrence.clone())
      .with_database_reminders(database_repo.clone(), database_effects)
      .with_git_rotation_providers(git_token_rotation_service.available_providers())
      .with_git_policy(Arc::new(
        myoxus_api::git_sync_engine::scheduler::SharedGitPolicySource::new(state.clone()),
      ))
      .with_document_review_source(Arc::new(document_metadata_service.clone())),
  );
  let state = state
    .with_database_services(database_services.clone())
    .with_task_recurrence_service(task_recurrence)
    .with_assistant_packages(assistant_packages);

  let word_doc_service = state.word_doc_service();
  let workspace_import_repository: Arc<dyn myoxus_application::workspace_import::WorkspaceImportRepository> = Arc::new(
    myoxus_infrastructure::workspace_import::PgWorkspaceImportRepository::new(pool.clone())
      .with_quota_config(default_ws_quota_mb),
  );
  let workspace_export_service = Arc::new(
    myoxus_application::workspace_export::ObsidianVaultExportService::new(
      state.permission_service(),
      workspace_store.clone(),
      state.doc().clone(),
      Arc::new(document_metadata_service.clone()),
      workspace_tag_repo.clone(),
      state.blob_service(),
      Arc::new(myoxus_infrastructure::workspace_import::PgWorkspaceImportRepository::new(pool.clone())),
    )
    .with_word_docs(word_doc_service.clone()),
  );
  let okf_bundle_export_service = Arc::new(
    myoxus_application::workspace_export::OkfBundleExportService::new(
      state.permission_service(),
      workspace_store.clone(),
      state.doc().clone(),
      Arc::new(document_metadata_service.clone()),
      workspace_tag_repo,
      state.blob_service(),
      Arc::new(myoxus_infrastructure::workspace_overview::SqlxWorkspaceOverviewStore::new(pool.clone())),
    )
    .with_version_repo(document_version_repo.clone())
    .with_auth_store(Arc::new(SqlxAuthStore::from_pool(pool.clone())))
    .with_word_docs(word_doc_service),
  );
  let workspace_import_policy: Arc<dyn myoxus_application::workspace_import::WorkspaceImportPolicyProvider> = Arc::new(
    myoxus_api::workspace_import::ApiWorkspaceImportPolicyProvider::new(config.clone(), state.config_overrides.clone()),
  );
  let mut workspace_import_service_inner = myoxus_application::workspace_import::WorkspaceImportService::new(
    workspace_import_repository,
    state.storage().clone(),
    state.blob_service(),
    workspace_store,
    state.doc().clone(),
    database_services.import_export.clone(),
    redis_queue_adapter.clone(),
    workspace_import_policy,
  )
  .with_permissions(state.permission_service())
  .with_quota_invalidator(Arc::new(myoxus_infrastructure::quota_cache::QuotaCache::new(
    state.redis_port(),
    &state.config.redis.namespace,
  )));
  if let Some(tag_service) = state.workspace_tag_service() {
    workspace_import_service_inner = workspace_import_service_inner.with_tags(tag_service);
  }
  let workspace_import_service = Arc::new(workspace_import_service_inner);
  workspace_import_service.set_metrics_service(state.metrics_arc());

  let blob_gc_service = Arc::new(myoxus_application::blob_gc::BlobGcService::new(
    Arc::new(myoxus_infrastructure::blob::SqlxBlobReferenceInventory::new(
      pool.clone(),
    )),
    Arc::new(myoxus_infrastructure::blob::SqlxBlobGcRepository::new(pool.clone())),
    state.storage().clone(),
    state.audit_recorder().clone(),
  ));

  let saml_service = Arc::new(myoxus_application::auth::SamlService::new(
    state.auth().store.clone(),
    state.redis_port(),
  ));
  let mfa_service = Arc::new(myoxus_application::auth::MfaService::new(
    Arc::new(myoxus_infrastructure::auth::SqlxMfaStore::new(
      pool.clone(),
      config.crypto.private_key.clone(),
    )),
    state.redis_port(),
  ));
  let webauthn_service = Arc::new(myoxus_application::auth::WebAuthnService::new(
    Arc::new(myoxus_infrastructure::auth::SqlxWebAuthnCredentialStore::new(
      pool.clone(),
    )),
    state.redis_port(),
  ));
  let scim_service = Arc::new(myoxus_application::scim::ScimProvisioningService::new(
    Arc::new(myoxus_infrastructure::scim::SqlxScimStore::new(pool.clone())),
    state.admin_users(),
    state
      .organization_repo()
      .expect("organization repository must be wired before SCIM service"),
    state
      .organization_unit_type_repo()
      .expect("organization unit type repository must be wired before SCIM service"),
    state
      .organization_unit_repo()
      .expect("organization unit repository must be wired before SCIM service"),
    state
      .organization_unit_lifecycle_service()
      .expect("organization unit lifecycle service must be wired before SCIM service")
      .as_ref()
      .clone(),
    state
      .organization_unit_member_repo()
      .expect("organization unit member repository must be wired before SCIM service"),
    state.audit_recorder().clone(),
  ));

  // Capture the immutable in-memory system PDF template catalog up front so
  // API state validation, startup reconciliation, and the worker registry all
  // share the exact same snapshot.
  let pdf_system_catalog = std::sync::Arc::new(
    myoxus_infrastructure::feature_bundles::capture_pdf_catalog_from_root(&template_root.join("pdf"))
      .map_err(|error| format!("failed to capture bundled PDF templates: {error}"))?,
  );

  let state = state
    .with_blob_gc_service(blob_gc_service.clone())
    .with_saml_service(saml_service)
    .with_mfa_service(mfa_service)
    .with_webauthn_service(webauthn_service)
    .with_scim_service(scim_service)
    .with_redis_queue(redis_worker_queue.clone())
    .with_pdf_icc_repo(pdf_icc_repo.clone())
    .with_pdf_font_repo(pdf_font_repo.clone())
    .with_pdf_blob_store(pdf_blob_store.clone())
    .with_pdf_template_repo(pdf_template_repo.clone())
    .with_pdf_system_catalog(pdf_system_catalog.clone())
    .with_pdf_assignment_repo(pdf_assignment_repo)
    .with_pdf_brand_repo(pdf_brand_repo)
    .with_pdf_render_audit_repo(pdf_render_audit_repo)
    .with_document_version_repo(document_version_repo.clone())
    .with_document_version_settings_repo(document_version_settings_repo.clone())
    .with_document_metadata_policy_repo(document_metadata_policy_repo)
    .with_document_metadata_policy_service(document_metadata_policy_service)
    .with_document_graph_service(document_graph_service.clone())
    .with_workspace_automation_service(workspace_automation_service.clone())
    .with_workspace_import_service(workspace_import_service.clone())
    .with_workspace_export_service(workspace_export_service)
    .with_okf_bundle_export_service(okf_bundle_export_service)
    .with_document_metadata_service(document_metadata_service);

  // Capture the fully wired field owners without an indexer self-reference.
  // The cloned state still shares live formatting overrides and repositories.
  let search_indexer = Arc::new(
    SearchIndexerService::new(
      redis_queue_adapter.clone(),
      search_repository,
      Arc::new(state.doc().clone()),
    )
    .with_field_source(Arc::new(state.clone())),
  );
  let state = state.with_search_indexer(search_indexer.clone());

  if let Err(error) = state.validate_production_composition() {
    error!(
      missing_capabilities = ?error.missing_capabilities(),
      "production API composition is incomplete; aborting before workers start"
    );
    return Err(error.into());
  }

  // P-PDF-TPL-COLOR-01-06: idempotently seed all bundled RGB/CMYK system ICC
  // profiles so every fresh deployment ships with the full built-in color
  // palette. Failures are logged and swallowed — admins can always upload
  // profiles manually if a seed slips through.
  match myoxus_infrastructure::pdf_export::seed_system_icc_profiles(pdf_icc_repo, pdf_blob_store.clone()).await {
    Ok(0) => debug!("P-PDF-TPL-COLOR-01-06: bundled ICC profiles already present"),
    Ok(n) => info!(inserted = n, "P-PDF-TPL-COLOR-01-06: bundled ICC profiles seeded"),
    Err(e) => warn!(error = %e, "P-PDF-TPL-COLOR-01-06: failed to seed bundled ICC profiles (non-fatal)"),
  }

  // PDF templates are executable renderer inputs. Reconcile lightweight
  // `pdf_templates` metadata rows (zero system DB/blob files) and verify
  // engine compatibility before accepting HTTP traffic. System templates fail
  // closed; incompatible custom Admin uploads degrade fail-safe with warnings
  // and durable audit events.
  let reconciled = myoxus_infrastructure::pdf_export::reconcile_system_pdf_templates(
    pdf_template_repo.clone(),
    &pool,
    &pdf_system_catalog,
  )
  .await
  .map_err(|error| format!("failed to reconcile bundled PDF templates: {error}"))?;
  if reconciled == 0 {
    debug!("bundled PDF templates already present");
  } else {
    info!(changed = reconciled, "bundled PDF templates reconciled");
  }
  let engine_report = myoxus_infrastructure::pdf_export::verify_active_pdf_template_engines(&pool)
    .await
    .map_err(|error| format!("PDF template engine compatibility check failed: {error}"))?;
  if !engine_report.incompatible_admin_templates.is_empty() {
    warn!(
      count = engine_report.incompatible_admin_templates.len(),
      "startup completed with incompatible custom PDF templates in fail-safe mode; inspect Admin -> Templates -> PDF or run `myoxus-cli pdf templates migrate-engine`"
    );
  }
  match myoxus_infrastructure::pdf_export::ensure_default_pdf_template_assignments(&pool).await {
    Ok(0) => debug!("all active workspaces already have the default PDF template assigned"),
    Ok(n) => info!(assigned = n, "assigned the default PDF template to existing workspaces"),
    Err(e) => warn!(error = %e, "failed to repair default PDF template workspace assignments"),
  }

  // P84-H-19: Cache warmup pre-populates retained query caches before the
  // server starts accepting requests. Failures remain non-fatal.

  // If canonical search content is empty but active docs exist, enqueue a
  // full reindex so first boot cannot leave search permanently empty.
  match check_search_content_first_boot(&pool).await {
    Ok(true) => {
      info!("search_content is empty, triggering first-boot full reindex");
      match search_indexer.start_full_reindex(None, 50).await {
        Ok(run_id) => info!(%run_id, "first-boot search reindex enqueued"),
        Err(e) => warn!(error = %e, "failed to enqueue first-boot search reindex (non-fatal)"),
      }
    }
    Ok(false) => {
      debug!("search_content first-boot check passed, no reindex needed");
    }
    Err(e) => {
      warn!(error = %e, "search_content first-boot check failed (non-fatal)");
    }
  }

  let calendar_dispatcher = Arc::new(
    CalendarReminderDispatcher::new(calendar_repository.clone(), store.clone())
      .with_mail_defaults(myoxus_application::auth::UserPreferenceDefaults {
        locale: config.i18n.default_locale.clone(),
        ..Default::default()
      })
      .with_notification_service(Arc::new(state.notification().clone()))
      .with_mailer(mailer.clone())
      .with_socket_port(Arc::new(SocketReminderPort(state.redis_ws_adapter().cloned()))),
  );
  let (shutdown_tx, shutdown_rx) = watch::channel(false);

  // Redis-based WorkerRuntime for BullMQ-compatible queues. Workers receive
  // one startup-materialized snapshot because all `job.*` descriptors are
  // explicitly restart-bound in the canonical registry.
  let initial_job_config = JobConfigSnapshot {
    max_attempts: config.job.queue.attempts as i32,
    poll_timeout_seconds: config.job.worker.poll_timeout_seconds,
    remove_on_complete: config.job.queue.remove_on_complete,
    remove_on_fail_age_seconds: config.job.queue.remove_on_fail.age,
    remove_on_fail_count: config.job.queue.remove_on_fail.count,
    ..JobConfigSnapshot::default()
  };
  let (_job_config_tx, job_config_rx) = watch::channel(initial_job_config);
  let global_runtime_config = RuntimeConfig {
    poll_timeout_seconds: config.job.worker.poll_timeout_seconds,
    ..RuntimeConfig::default()
  };
  struct PgDocKindCutoverGuard(sqlx::PgPool);

  #[async_trait::async_trait]
  impl myoxus_worker::SchedulerCutoverGuard for PgDocKindCutoverGuard {
    async fn verify_cutover_ready(&self) -> Result<(), String> {
      myoxus_infrastructure::doc_kind_cutover::assert_stage2_cutover_complete(&self.0)
        .await
        .map_err(|error| error.to_string())
    }
  }

  let mut redis_worker_runtime =
    WorkerRuntime::new(redis_worker_queue.clone(), global_runtime_config, shutdown_rx.clone())
      .with_config_watch(job_config_rx)
      .with_cutover_guard(Arc::new(PgDocKindCutoverGuard(pool.clone())));

  // Notification queue: processes sendInvitation, sendComment, sendMail, etc.
  let notification_service_for_worker = Arc::new(state.notification().clone());
  redis_worker_runtime.register(
    NotificationQueueHandler {
      database_repository: database_repo.clone(),
      calendar_mail_dispatcher,
      notification_service: notification_service_for_worker,
      notification_adapter: state.redis_ws_adapter().cloned(),
      mail: mailer.clone(),
      auth_store: state.auth().store.clone(),
      state: state.clone(),
      database_pool: pool.clone(),
      database_reminders: state.database_services().map(|services| services.reminders.clone()),
    },
    QueueConfig {
      concurrency: config.job.queues.notification.concurrency as usize,
      max_attempts: 3,
      ..Default::default()
    },
  );

  // Doc queue: mergePendingDocUpdates, findEmptySummaryDocs, reconcileWorkspaceOverviews, etc.
  let doc_service_for_worker = state.doc().clone();
  redis_worker_runtime.register(
    DocQueueHandler {
      pool: pool.clone(),
      doc_service: Arc::new(doc_service_for_worker),
      queue: redis_worker_queue.clone(),
      edit_capture_service: document_edit_capture_service.clone(),
      config: Arc::new(config.clone()),
      config_overrides: state.config_overrides.clone(),
    },
    QueueConfig {
      concurrency: config.job.queues.doc.concurrency as usize,
      max_attempts: 5,
      ..Default::default()
    },
  );

  // Reuse the shared `git_sync_locks` map already wired onto `ApiState`.

  // Nightly cleanup queue.
  redis_worker_runtime.register(
    NightlyQueueHandler {
      pool: pool.clone(),
      config: Arc::new(config.clone()),
      config_overrides: state.config_overrides.clone(),
      blob_storage: state.storage().clone(),
      doc_service: Arc::new(state.doc().clone()),
      document_version_repo: document_version_repo.clone(),
      document_version_settings_repo: document_version_settings_repo.clone(),
      audit_recorder: state.audit_recorder().clone(),
      workspace_import_service: workspace_import_service.clone(),
      pdf_export_cleanup: Arc::new(myoxus_application::pdf_export::cleanup::PdfExportCleanupService::new(
        state.pdf_export_jobs(),
        blob_store.clone(),
        state.storage().clone(),
      )),
      retention: myoxus_application::maintenance::RetentionService::new(Arc::new(
        myoxus_infrastructure::maintenance::SqlxRetentionRepository::new(pool.clone()),
      )),
      blob_maintenance: blob_store.clone(),
      blob_gc_service: blob_gc_service.clone(),
      copilot_service: state.copilot(),
      git_sync_locks: git_sync_locks.clone(),
      git_sync_lock_redis: lock_redis.clone(),
    },
    QueueConfig {
      concurrency: config.job.queues.nightly.concurrency as usize,
      max_attempts: 3,
      ..Default::default()
    },
  );

  // Workspace queue: blob cleanup after workspace deletion (P100-SRV-A).
  redis_worker_runtime.register(
    WorkspaceQueueHandler {
      blob_storage: state.storage().clone(),
      blob_maintenance: blob_store.clone(),
    },
    QueueConfig {
      concurrency: 2,
      max_attempts: 3,
      ..Default::default()
    },
  );

  // Telemetry queue (P-Telemetry-C): processes flush/rollup/retention jobs.
  // Concurrency = 1 because flush drains a shared hot buffer and the
  // repository serializes rollup/retention across instances.
  redis_worker_runtime.register(
    myoxus_api::telemetry_worker::TelemetryQueueHandler {
      service: state.telemetry_arc(),
      flush_batch_max: config.telemetry.batch_max_events,
      retention_raw_days: config.telemetry.retention_raw_days,
      retention_daily_days: config.telemetry.retention_daily_days,
    },
    QueueConfig {
      concurrency: 1,
      max_attempts: 3,
      ..Default::default()
    },
  );

  // Metrics queue (P-Metrics-D): business-metrics flush/rollup/retention.
  // Concurrency 1 — shared recorder snapshot + advisory-locked rollup/retention.
  redis_worker_runtime.register(
    myoxus_api::metrics_worker::MetricsQueueHandler {
      service: state.metrics_arc(),
      pool: pool.clone(),
      persistence_enabled: config.metrics.persistence_enabled,
      retention_raw_days: config.metrics.retention_raw_days,
      retention_daily_days: config.metrics.retention_daily_days,
    },
    QueueConfig {
      concurrency: 1,
      max_attempts: 3,
      ..Default::default()
    },
  );

  // Copilot queue: title generation, embedding jobs, session cleanup.
  let copilot_service_for_worker = state.copilot();
  let (copilot_provider_registry, copilot_default_model) = build_llm_provider_registry(&config);
  let embedding_repo =
    Arc::new(myoxus_infrastructure::copilot::embedding_store::SqlxCopilotEmbeddingRepository::new(pool.clone()));
  redis_worker_runtime.register(
    CopilotQueueHandler {
      copilot_service: copilot_service_for_worker,
      provider_registry: copilot_provider_registry,
      transcription_state: state.clone(),
      copilot_config: config.copilot.clone(),
      default_model: copilot_default_model,
      queue: redis_worker_queue.clone(),
      embedding_repo,
      doc_service: Arc::new(state.doc().clone()),
      blob_service: state.blob_service(),
    },
    QueueConfig {
      concurrency: config.job.queues.copilot.concurrency as usize,
      max_attempts: 5,
      ..Default::default()
    },
  );

  // Indexer queue: routes indexDoc / autoIndexWorkspaces to SearchIndexerService.
  redis_worker_runtime.register(
    IndexerQueueHandler {
      search_indexer: search_indexer.clone(),
    },
    QueueConfig {
      concurrency: config.job.queues.indexer.concurrency as usize,
      max_attempts: 8,
      ..Default::default()
    },
  );

  redis_worker_runtime.register(
    myoxus_api::document_graph_worker::DocumentGraphQueueHandler::new(document_graph_service.clone()),
    QueueConfig {
      concurrency: config.job.queues.document_graph.concurrency as usize,
      max_attempts: config.document_graph.max_reindex_attempts.max(1),
      ..Default::default()
    },
  );

  let has_database_worker = state.database_services().is_some();
  if let Some(database_services) = state.database_services() {
    redis_worker_runtime.register(
      myoxus_api::database_worker::DatabaseQueueHandler::new(
        database_services.projection.clone(),
        database_services.import_export.clone(),
      ),
      QueueConfig {
        concurrency: config.job.queues.database.concurrency as usize,
        max_attempts: 3,
        ..Default::default()
      },
    );
  }

  redis_worker_runtime.register(
    myoxus_api::workspace_import::WorkspaceImportQueueHandler::new(workspace_import_service.clone()),
    QueueConfig {
      concurrency: config.workspace.r#import.worker_concurrency.max(1),
      max_attempts: 3,
      ..Default::default()
    },
  );

  let workspace_content_worker =
    WorkspaceContentWorkerService::new(workspace_content_operation_repository.clone(), instance_id)
      .with_queue(Arc::new(RedisWorkspaceContentQueueAdapter::new(
        redis_worker_queue.clone(),
      )))
      .with_git_metadata_executor(Arc::new(
        myoxus_api::git_sync_engine::extract_metadata::ExtractGitMetadata::new(
          state.clone(),
          workspace_content_operation_repository.clone(),
          git_sync_locks.clone(),
        ),
      ));
  let link_service = WorkspaceContentLinkService::new(state.doc().clone(), state.permission_service())
    .with_database_definition(state.database_services().map(|services| services.definition.clone()))
    .with_workspace_tag_service(state.workspace_tag_service());
  let workspace_content_worker = workspace_content_worker.with_semantic_executor(
    WorkspaceContentOperationKind::Link,
    Arc::new(WorkspaceContentLinkExecutor::new(
      workspace_content_operation_repository.clone(),
      workspace_content_operation_repository.clone(),
      link_service,
      workspace_content_operation_repository.clone(),
      instance_id,
    )),
  );
  let workspace_content_worker =
    if let (Some(document_metadata_service), Some(database_services), Some(workspace_tag_service)) = (
      state.document_metadata_service(),
      state.database_services(),
      state.workspace_tag_service(),
    ) {
      let copy_source = Arc::new(
        WorkspaceContentCopySourceService::new(
          state.doc().clone(),
          state.blob_service(),
          state.permission_service(),
          document_metadata_service,
        )
        .with_word_docs(state.word_doc_service())
        .with_workspace_tags(workspace_tag_service.clone())
        .with_reference_repository(workspace_content_reference_repository.clone()),
      );
      let reconcile_source = Arc::new(WorkspaceContentReconcileSourceService::new(
        Some(database_services.definition.clone()),
        Some(database_services.import_export.clone()),
        Some(workspace_tag_service),
      ));
      let organizer_stage = Arc::new(WorkspaceContentOrganizerStageExecutor::new(
        workspace_content_operation_repository.clone(),
        workspace_content_operation_repository.clone(),
        state.doc().clone(),
        state.permission_service(),
        state.storage().clone(),
        workspace_content_reference_repository.clone(),
      ));
      let publication = Arc::new(
        WorkspaceContentCopyPublicationService::new(
          workspace_content_operation_repository.clone(),
          workspace_content_operation_repository.clone(),
          reconcile_source.clone(),
          state.storage().clone(),
          Arc::new(
            PgWorkspaceContentCopyPublicationRepository::new(
              pool.clone(),
              state.storage().clone(),
              database_starter_catalog.clone(),
            )
            .with_quota_config(default_ws_quota_mb),
          ),
        )
        .with_databases(database_services.import_export.clone())
        .with_organizer(
          organizer_stage,
          Arc::new(WorkspaceContentOrganizerRevisionService::new(state.doc().clone())),
        ),
      );
      let workspace_content_worker = workspace_content_worker.with_semantic_executor(
        WorkspaceContentOperationKind::Copy,
        Arc::new(
          WorkspaceContentCopyExecutor::new(
            workspace_content_operation_repository.clone(),
            workspace_content_operation_repository.clone(),
            copy_source,
            state.storage().clone(),
          )
          .with_reconciler(Arc::new(WorkspaceContentReconcileExecutor::new(
            workspace_content_operation_repository.clone(),
            workspace_content_operation_repository.clone(),
            reconcile_source,
            state.storage().clone(),
          )))
          .with_publication(publication, instance_id.to_string()),
        ),
      );
      let transfer_publication = Arc::new(
        WorkspaceContentMovePublicationService::new(
          workspace_content_operation_repository.clone(),
          workspace_content_operation_repository.clone(),
          state.permission_service(),
          workspace_content_operation_repository.clone(),
          workspace_content_operation_repository.clone(),
          state.doc().clone(),
          Arc::new(
            PgWorkspaceContentMovePublicationRepository::new(
              pool.clone(),
              state.storage().clone(),
              database_starter_catalog.clone(),
            )
            .with_config_values_reader(document_version_config_reader.clone())
            .with_quota_config(default_ws_quota_mb),
          ),
          instance_id.to_string(),
        )
        .with_extract(workspace_content_operation_repository.clone(), state.storage().clone()),
      );
      workspace_content_worker
        .with_semantic_executor(WorkspaceContentOperationKind::Move, transfer_publication.clone())
        .with_semantic_executor(WorkspaceContentOperationKind::ExtractFolder, transfer_publication)
        .with_recovery_handler(
          WorkspaceContentOperationKind::ExtractFolder,
          Arc::new(WorkspaceContentExtractRecoveryService::new(
            workspace_content_operation_repository.clone(),
            workspace_content_operation_repository.clone(),
            state.storage().clone(),
            instance_id.to_string(),
          )),
        )
    } else {
      // Copy and Move remain queued for a correctly configured worker; claiming
      // either without every canonical publication dependency would permit loss.
      workspace_content_worker
    };
  redis_worker_runtime.register(
    myoxus_api::workspace_content_worker::WorkspaceContentQueueHandler::new(Arc::new(workspace_content_worker))
      .with_audit_recorder(state.audit_recorder().clone()),
    QueueConfig {
      concurrency: config.job.queues.workspace_content_operation.concurrency as usize,
      max_attempts: 3,
      ..Default::default()
    },
  );

  if let Some(workspace_automation_service) = state.workspace_automation_service() {
    redis_worker_runtime.register(
      myoxus_api::workspace_automation_worker::WorkspaceAutomationQueueHandler::new(workspace_automation_service),
      QueueConfig {
        concurrency: config.job.queues.workspace_automation.concurrency as usize,
        max_attempts: 5,
        ..Default::default()
      },
    );
  }

  // Calendar reminder queue: processes and enqueues calendar reminders,
  // and retries deferred write-back operations (P90-CAL-F-05).
  let calendar_service_for_worker = Arc::new(CalendarService::new(calendar_repository.clone()));
  redis_worker_runtime.register(
    CalendarQueueHandler {
      dispatcher: calendar_dispatcher.clone(),
      calendar_service: calendar_service_for_worker,
    },
    QueueConfig {
      concurrency: config.job.queues.calendar_reminder.concurrency as usize,
      max_attempts: 8,
      ..Default::default()
    },
  );

  // CalDAV sync queue: pulls events from remote CalDAV servers and upserts locally.
  {
    use myoxus_infrastructure::caldav::sync::{CalDavSyncService, PlaintextCredentialDecryptor};
    let caldav_sync_svc = Arc::new(CalDavSyncService::new(
      Arc::new(myoxus_infrastructure::calendar::SqlxCalendarRepository::new(
        pool.clone(),
      )),
      Arc::new(PlaintextCredentialDecryptor),
      lock_redis.clone(),
      7,  // lookback_days
      90, // lookahead_days
      config.additional_ca.clone(),
    ));
    redis_worker_runtime.register(
      CalDavSyncQueueHandler { svc: caldav_sync_svc },
      QueueConfig {
        concurrency: config.job.queues.caldav_sync.concurrency as usize,
        max_attempts: 3,
        ..Default::default()
      },
    );
  }

  // Google Calendar sync queue: pulls events from Google Calendar API and upserts locally.
  // Only registered when Google OAuth credentials are configured.
  let has_google_calendar_worker = config.oauth.built_in_provider_credentials("google").is_some();
  let mut has_google_channel_renewal = false;
  if let Some((google_client_id, google_client_secret)) = config.oauth.built_in_provider_credentials("google") {
    let google_client_id = google_client_id.to_string();
    let google_client_secret = google_client_secret.to_string();
    use myoxus_infrastructure::caldav::sync::PlaintextCredentialDecryptor as GcalDecryptor;
    use myoxus_infrastructure::google_calendar::{GoogleCalendarSyncService, GoogleChannelRenewalService};
    let gcal_repo = Arc::new(myoxus_infrastructure::calendar::SqlxCalendarRepository::new(
      pool.clone(),
    ));
    let gcal_sync_svc = Arc::new(GoogleCalendarSyncService::new(
      gcal_repo.clone(),
      Arc::new(GcalDecryptor),
      lock_redis.clone(),
      google_client_id.clone(),
      google_client_secret.clone(),
      7,  // lookback_days
      90, // lookahead_days
      config.additional_ca.clone(),
    ));
    // Build the channel renewal service only when a webhook base URL is set.
    let gcal_renewal_svc = config
      .calendar
      .google_webhook
      .webhook_base_url
      .as_ref()
      .map(|base_url| {
        Arc::new(
          GoogleChannelRenewalService::new(
            gcal_repo,
            Arc::new(GcalDecryptor),
            google_client_id,
            google_client_secret,
            base_url.clone(),
            config.additional_ca.clone(),
          )
          .with_webhook_secret(config.calendar.google_webhook.token.clone()),
        )
      });
    has_google_channel_renewal = gcal_renewal_svc.is_some();
    redis_worker_runtime.register(
      GoogleCalendarSyncQueueHandler {
        svc: gcal_sync_svc,
        renewal_svc: gcal_renewal_svc,
      },
      QueueConfig {
        concurrency: config.job.queues.google_calendar_sync.concurrency as usize,
        max_attempts: 3,
        ..Default::default()
      },
    );
    info!("google-calendar-sync queue handler registered");
  } else {
    info!("google-calendar-sync queue handler skipped (no Google OAuth credentials configured)");
  }

  // Git Sync queue: runs sync jobs triggered by triggerGitSync or polling.
  let git_sync_runner_config = myoxus_api::git_sync_engine::runner::RunnerConfig {
    overview_service: state.workspace_overview_service(),
    repo_base_dir: std::path::PathBuf::from(&config.git_sync.repo_base_dir),
    server_origin: config.server.origin.clone(),
    static_policy: config.git_sync.clone(),
    config_overrides: state.config_overrides.clone(),
    crypto_key: config.crypto.private_key.clone(),
    network_timeout_secs: config.git_sync.network_timeout_secs,
    local_timeout_secs: config.git_sync.local_timeout_secs,
    max_docs_per_sync: config.git_sync.max_docs_per_sync,
    clone_depth: config.git_sync.clone_depth,
    push_max_retries: config.git_sync.push_max_retries,
    commit_author_name: config.git_sync.commit_author_name.clone(),
    commit_author_email: config.git_sync.commit_author_email.clone(),
    parallel_conversion_threshold: config.git_sync.parallel_conversion_threshold,
    max_mirror_storage_mb: config.git_sync.max_mirror_storage_mb,
    min_free_disk_mb: config.git_sync.min_free_disk_mb,
    lock_ttl_seconds: config.git_sync.lock_ttl_seconds,
    lock_redis: lock_redis.clone(),
    cache_redis: cache_adapter
      .as_ref()
      .map(|adapter| adapter.clone() as Arc<dyn RedisPort>)
      .unwrap_or_else(|| state.redis_port()),
    redis_namespace: config.redis.namespace.clone(),
    mime_allowlist_admin: config.git_sync.mime_allowlist_admin.clone(),
    mime_blocklist_admin: config.git_sync.mime_blocklist_admin.clone(),
    mime_validation_mode: config.git_sync.mime_validation_mode.clone(),
  };
  myoxus_api::git_sync_engine::runner::reconcile_stale_running_runs(
    &pool,
    &git_sync_runner_config,
    &git_sync_locks,
    state.storage().as_ref(),
  )
  .await;
  {
    let reconciliation_pool = pool.clone();
    let reconciliation_config = git_sync_runner_config.clone();
    let reconciliation_locks = git_sync_locks.clone();
    let reconciliation_storage = state.storage().clone();
    tokio::spawn(async move {
      let interval_seconds = reconciliation_config
        .lock_ttl_seconds
        .max(reconciliation_config.network_timeout_secs)
        .max(60);
      let mut interval = tokio::time::interval(std::time::Duration::from_secs(interval_seconds));
      interval.tick().await;
      loop {
        interval.tick().await;
        myoxus_api::git_sync_engine::runner::reconcile_stale_running_runs(
          &reconciliation_pool,
          &reconciliation_config,
          &reconciliation_locks,
          reconciliation_storage.as_ref(),
        )
        .await;
      }
    });
  }
  redis_worker_runtime.register(
    GitSyncQueueHandler {
      pool: pool.clone(),
      runner_config: git_sync_runner_config.clone(),
      locks: git_sync_locks,
      blob_storage: state.storage().clone(),
      token_rotation: git_token_rotation_service,
    },
    QueueConfig {
      concurrency: config.job.queues.git_sync.concurrency as usize,
      max_attempts: 3,
      // QUEUE-ROB-03: Git-sync jobs can take minutes (clone/push), so use a
      // longer stall threshold to avoid false stall detection.
      stall_interval_ms: config.git_sync.network_timeout_secs * 1000 + 30_000,
      ..Default::default()
    },
  );

  // Template Registry queue: always registered so it can be enabled at
  // runtime via admin settings.  The handler checks the enabled flag
  // before processing each job.
  redis_worker_runtime.register(
    TemplateRegistryQueueHandler {
      registry: template_service.clone(),
      pool: pool.clone(),
      queue: redis_worker_queue.clone(),
      config_overrides: state.config_overrides.clone(),
      default_enabled: config.template_registry.enabled,
      default_drift_scan_enabled: config.template_registry.drift_scan_enabled,
    },
    QueueConfig {
      concurrency: config.job.queues.template_registry.concurrency as usize,
      max_attempts: 3,
      ..Default::default()
    },
  );
  info!("template-registry queue handler registered (runtime-toggleable)");

  // pdf-export queue: renders Yjs docs to PDF via the myoxus-pdf-export pipeline.
  // The handler writes PDF bytes to opendal storage via a thin adapter that
  // delegates to ApiState::storage() (the production BlobStoragePort).
  let pdf_blob_writer: std::sync::Arc<dyn myoxus_worker::PdfBlobWriter> =
    std::sync::Arc::new(myoxus_api::pdf_export_adapter::PdfExportBlobWriterAdapter {
      storage: state.storage().clone(),
    });
  // P-PDF-TPL-FONT-01-06: Worker reads approved-license fonts via
  // BlobStoragePort, materializes to a tempdir, and feeds the path into
  // TypstWorld extra_font_dirs.
  let pdf_font_reader: std::sync::Arc<dyn myoxus_worker::PdfFontReader> =
    std::sync::Arc::new(myoxus_api::pdf_export_adapter::PdfExportFontReaderAdapter {
      storage: state.storage().clone(),
    });
  let pdf_asset_reader: std::sync::Arc<dyn myoxus_worker::PdfAssetReader> =
    std::sync::Arc::new(myoxus_api::pdf_export_adapter::PdfExportAssetReaderAdapter {
      storage: state.storage().clone(),
    });
  let pdf_limits = myoxus_worker::PdfExportLimits {
    max_input_blocks: config.pdf_export.limits.max_input_blocks as usize,
    max_pages: config.pdf_export.limits.max_pages as usize,
    render_timeout: std::time::Duration::from_secs(config.pdf_export.limits.render_timeout_seconds),
    max_memory_mb: config.pdf_export.limits.max_memory_mb,
    snapshot_limits: config.pdf_export.edgeless_snapshot_limits(),
  };
  // P6: PDF export observability — adapter that funnels worker render
  // outcomes into the shared MetricsService (category `pdf_export`).
  let pdf_metrics: std::sync::Arc<dyn myoxus_worker::PdfExportMetrics> = std::sync::Arc::new(
    myoxus_api::pdf_export_adapter::PdfExportMetricsAdapter::new(state.metrics_arc()),
  );
  let verapdf_client =
    myoxus_api::pdf_export_adapter::build_verapdf_client(&config.pdf_export, config.additional_ca.as_ref())?;
  // P-PDF-TPL-13: V2 template registry for the async render path. The
  // worker handler resolves `template_id` (slug or UUID) through this
  // registry to materialise the bundle bytes; without it the worker
  // can't render. Same components as the GraphQL admin surface.
  let pdf_worker_registry: std::sync::Arc<dyn myoxus_pdf_export::template_v2::PdfTemplateRegistry> =
    std::sync::Arc::new(
      myoxus_infrastructure::pdf_export::PgPdfTemplateRegistry::new(
        pool.clone(),
        pdf_template_repo.clone(),
        pdf_blob_store.clone(),
      )
      .with_system_catalog(pdf_system_catalog.clone()),
    );
  redis_worker_runtime.register(
    myoxus_worker::PdfExportJobHandler {
      job_store: state.pdf_export_jobs(),
      doc_service: Arc::new(state.doc().clone()),
      blob_service: state.blob_service(),
      font_repository: state
        .pdf_font_repo()
        .expect("production PDF worker requires the PDF font repository"),
      static_path: bundled_static_fonts_path(),
      blob_writer: pdf_blob_writer,
      font_reader: Some(pdf_font_reader),
      asset_reader: Some(pdf_asset_reader),
      limits: pdf_limits,
      limits_provider: Some(Arc::new(
        myoxus_api::pdf_export_adapter::PdfExportLimitsProviderAdapter {
          state: Arc::new(state.clone()),
        },
      )),
      metrics: pdf_metrics,
      template_registry: pdf_worker_registry,
      verapdf_client,
    },
    QueueConfig {
      concurrency: config.job.queues.pdf_export.concurrency as usize,
      max_attempts: 3,
      ..Default::default()
    },
  );
  info!(
    max_input_blocks = pdf_limits.max_input_blocks,
    max_pages = pdf_limits.max_pages,
    render_timeout_s = pdf_limits.render_timeout.as_secs(),
    "pdf-export queue handler registered"
  );

  let audit_siem_sink = Arc::new(
    myoxus_infrastructure::audit::HttpAuditSiemSink::new(config.additional_ca.as_ref())
      .map_err(|err| format!("failed to build SIEM webhook HTTP sink: {err}"))?,
  );
  redis_worker_runtime.register(
    AuditSiemQueueHandler {
      config: Arc::new(config.clone()),
      config_overrides: state.config_overrides.clone(),
      sink: audit_siem_sink,
    },
    QueueConfig {
      concurrency: 2,
      max_attempts: 5,
      ..Default::default()
    },
  );
  info!("audit-siem queue handler registered");

  // A registered queue must be visible and manageable through AdminRoot.
  let registered_queues: Vec<&str> = redis_worker_runtime.queue_names().collect();
  for &queue_name in &registered_queues {
    if !myoxus_api::admin_queue::ADMIN_QUEUE_NAMES.contains(&queue_name) {
      return Err(format!("registered worker queue {queue_name} is missing from Admin queue inventory").into());
    }
  }
  let registered_workers = myoxus_api::registered_workers::build_registered_workers(
    &config,
    myoxus_api::registered_workers::RegisteredWorkerAvailability {
      database: has_database_worker,
      google_calendar_sync: has_google_calendar_worker,
      google_channel_renewal: has_google_channel_renewal,
    },
  );
  myoxus_api::registered_workers::ensure_registered_worker_queues(&registered_workers, registered_queues)?;
  let count = registered_startup
    .register(registered_workers, chrono::Utc::now())
    .await?;
  registered_startup.finish().await?;
  info!(count, "shared registered-worker schedules initialized");

  // No queue worker, delayed promotion or shared admission starts before the
  // stopped-owner transfer, Stage-2 cutover verification, and full registration
  // have completed under one lock.
  redis_worker_runtime
    .verify_cutover_ready()
    .await
    .map_err(|reason| std::io::Error::other(format!("worker Stage-2 cutover guard failed: {reason}")))?;
  workspace_automation_runtime.start().await?;
  let mut redis_worker_handles = redis_worker_runtime.spawn();
  if let Some(ref cache_redis) = cache_adapter {
    let (slot_sub_handle, _slot_sub_ready) =
      myoxus_infrastructure::template_slot_override::start_template_slot_override_subscriber(
        pool.clone(),
        html_overlay_catalog.clone(),
        mail_overlay_catalog.clone(),
        cache_redis.clone(),
        instance_id,
        shutdown_rx.clone(),
      );
    redis_worker_handles.push(slot_sub_handle);
  }
  let mut automation_shutdown = shutdown_rx.clone();
  redis_worker_handles.push(tokio::spawn(async move {
    while !*automation_shutdown.borrow() {
      if automation_shutdown.changed().await.is_err() {
        break;
      }
    }
    if workspace_automation_runtime
      .shutdown(std::time::Duration::from_secs(30))
      .await
      .is_err()
    {
      tracing::error!("workspace automation runtime did not shut down cleanly");
    }
  }));
  let config_overrides = state.config_overrides.clone();
  redis_worker_handles.push(tokio::spawn(myoxus_api::config_reload::run_config_reload_loop(
    pool.clone(),
    Arc::new(file_config.clone()),
    config_overrides,
    state.transcription_runtime.clone(),
    state.copilot_runtime.clone(),
    state.logging().cloned(),
    state.metrics_arc(),
    shutdown_rx.clone(),
    myoxus_api::config_reload::DEFAULT_RELOAD_INTERVAL,
  )));

  // Git-Sync dispatch is independent from ingress. PostgreSQL Pending rows are
  // durable intent and are replayed idempotently after Redis/process recovery.
  redis_worker_handles.push(tokio::spawn(run_git_sync_pending_dispatcher(
    pool.clone(),
    redis_worker_queue.clone(),
    git_sync_runner_config.clone(),
    shutdown_rx.clone(),
  )));

  // Outbox processor: polls outbox_events and enqueues notification jobs.
  redis_worker_handles.push(tokio::spawn(run_outbox_processor(
    pool.clone(),
    redis_worker_queue.clone(),
    state.clone(),
    workspace_content_operation_repository.clone(),
    scheduling,
    shutdown_rx.clone(),
  )));
  redis_worker_handles.push(tokio::spawn(run_workspace_content_queue_reconciler(
    workspace_content_cluster_coordinator,
    shutdown_rx.clone(),
  )));

  redis_worker_handles.push(tokio::spawn(myoxus_api::admin_queue::run_queue_history_sampler(
    redis_worker_queue.clone(),
    shutdown_rx.clone(),
  )));

  // P84-H-21: Cache hit-rate monitor — logs warnings when hit rate drops
  // below 50% for any cache with >100 lookups.  Runs every 5 minutes.
  redis_worker_handles.push(tokio::spawn(myoxus_api::cache::run_cache_hit_rate_monitor(
    state.query_cache.clone(),
    std::time::Duration::from_secs(300),
    shutdown_rx.clone(),
  )));

  // P84-I: Start the cache invalidation Pub/Sub subscriber (if cache Redis is configured).
  // `RedisAdapter::open_pubsub()` opens a dedicated Pub/Sub connection against
  // the current primary (re-resolving via Sentinel on every reconnect).
  if state.cache_bus.is_some()
    && let Some(cache_adapter) = cache_adapter.as_ref()
  {
    let (config_refresh_tx, mut config_refresh_rx) = tokio::sync::mpsc::unbounded_channel();
    let refresh_state = state.clone();
    redis_worker_handles.push(tokio::spawn(async move {
      while config_refresh_rx.recv().await.is_some() {
        if let Err(error) = refresh_state.refresh_config_overrides().await {
          warn!(%error, "failed to refresh configuration after Redis invalidation");
        }
      }
    }));
    let (sub_handle, _ready) = myoxus_api::cache_bus::CacheInvalidationBus::start_subscriber(
      state.query_cache.clone(),
      cache_adapter.clone(),
      instance_id,
      Some(config_refresh_tx),
    );
    redis_worker_handles.push(sub_handle);
    info!("P84-I: cache invalidation subscriber started");
  }

  // P84-J: Apply last daily TTL recommendations from DB (P84-J-19).
  myoxus_api::cache_tuning::apply_startup_ttl_recommendations(&state.query_cache, state.metrics_arc().as_ref()).await;

  // P84-J / P104-B: Start hourly and daily cache TTL tuning background tasks.
  // Doc-cache tuning handles are passed when a cache Redis adapter is configured.
  redis_worker_handles.push(myoxus_api::cache_tuning::start_hourly_tuner(
    state.query_cache.clone(),
    config.cache.clone(),
    state.metrics_arc(),
    state.doc_cache_tuning().cloned(),
  ));
  redis_worker_handles.push(myoxus_api::cache_tuning::start_daily_tuner(
    state.query_cache.clone(),
    config.cache.clone(),
    state.metrics_arc(),
    state.doc_cache_tuning().cloned(),
  ));

  // Capture telemetry, metrics, and immediate drain handles before `state` is
  // moved into the router so `GET /ready` flips to `503` immediately on signal.
  let telemetry_for_shutdown = state.telemetry_arc();
  let telemetry_batch_max_for_shutdown = config.telemetry.batch_max_events;
  let metrics_for_shutdown = state.metrics_arc();
  let draining_for_shutdown = state.draining_handle();

  state.set_ready(true);
  let app = myoxus_api::build_router(state)?;

  let listener = TcpListener::bind(&config.bind_addr()).await?;
  tracing::info!(bind_addr = %config.bind_addr(), "listening");
  let shutdown_tx_for_server = shutdown_tx.clone();
  axum::serve(listener, app)
    .with_graceful_shutdown(async move {
      shutdown_signal().await;
      draining_for_shutdown.store(true, std::sync::atomic::Ordering::SeqCst);
      tracing::info!("shutdown signal received; readiness probe switched to draining");
      let cancelled_doc_loads = myoxus_api::websocket::cancel_all_doc_loads_for_shutdown();
      tracing::info!(cancelled_doc_loads, "cancelled in-flight document loads for shutdown");
      if shutdown_tx_for_server.send(true).is_err() {
        tracing::warn!("shutdown signal: no receivers");
      }
    })
    .await?;

  // Drain the telemetry and metrics buffers after HTTP shutdown while their
  // service-owned PostgreSQL handles are still alive.
  myoxus_api::telemetry_worker::flush_on_shutdown(&telemetry_for_shutdown, telemetry_batch_max_for_shutdown).await;
  myoxus_api::metrics_worker::flush_on_shutdown(&metrics_for_shutdown, config.metrics.persistence_enabled).await;

  if shutdown_tx.send(true).is_err() {
    tracing::warn!("shutdown signal: no receivers");
  }
  let shutdown_timeout = std::time::Duration::from_secs(config.server.shutdown_timeout_seconds);
  for handle in redis_worker_handles.drain(..) {
    match tokio::time::timeout(shutdown_timeout, handle).await {
      Err(_) => tracing::warn!(
        timeout_s = shutdown_timeout.as_secs(),
        "worker did not shut down within timeout"
      ),
      Ok(Err(e)) => tracing::warn!(error = %e, "worker task panicked during shutdown"),
      Ok(Ok(())) => {}
    }
  }

  if let Some(provider) = otlp_provider {
    let _ = tokio::task::spawn_blocking(move || {
      myoxus_api::otlp::shutdown_tracer_provider(provider);
    })
    .await;
  }

  Ok(())
}
