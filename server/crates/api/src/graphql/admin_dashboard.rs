// SPDX-License-Identifier: AGPL-3.0-or-later
//! Admin dashboard, cache-tuning, user-import, and admin-session helpers.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use async_graphql::{Context, Result};
use chrono::{DateTime, Utc};
use tracing::instrument;
use uuid::Uuid;

use myoxus_application::metrics::MetricsRecorder;

use super::dashboard_types::{
  AdminDashboardCacheMetricType, AdminDashboardCaptchaType, AdminDashboardDbPoolType, AdminDashboardInput,
  AdminDashboardMetricsPipelineType, AdminDashboardMinutePointType, AdminDashboardQueueMetricType,
  AdminDashboardQueueSummaryType, AdminDashboardRuntimeType, AdminDashboardTelemetryPipelineType, AdminDashboardType,
  AdminDashboardValueDayPointType, AdminSharedLinkTopItemType, TimeBucket, TimeWindowType,
};
use super::user_features::is_runtime_workspace_feature;
use super::workspace_types::{AdminWorkspaceOwnerType, AdminWorkspaceType};
use super::{
  AuthMethodCapabilityType, ImportUsersInput, ServerSetupFindingType, ServerSetupStatusType, UserImportFailedType,
  UserImportResultType, auth,
};

#[derive(async_graphql::InputObject)]
pub struct ListUserInput {
  pub features: Option<Vec<auth::FeatureType>>,
  pub first: Option<i32>,
  pub keyword: Option<String>,
  pub skip: Option<i32>,
}

#[derive(async_graphql::InputObject, Clone, Debug)]
pub struct UpdateAppConfigInput {
  pub module: String,
  pub key: String,
  // Missing or explicit GraphQL null clears nullable runtime settings such as
  // optional SMTP credentials. Validation rejects it for non-nullable keys.
  pub value: Option<serde_json::Value>,
}

#[derive(async_graphql::SimpleObject)]
pub struct AppConfigValidateResultType {
  pub module: String,
  pub key: String,
  pub value: serde_json::Value,
  pub valid: bool,
  pub error: Option<String>,
}

/// AF-PERF-D-03: Single hourly data point for the cache tuning history sparkline.
#[derive(async_graphql::SimpleObject, Clone, Debug)]
pub struct CacheTuningHistoryPoint {
  /// Start of the hourly bucket (UTC).
  pub bucket: DateTime<Utc>,
  /// Average hit rate in [0.0, 1.0] during this hour.
  pub hit_rate: f64,
  /// Recommended TTL in seconds at the end of this bucket.
  pub ttl_seconds: i32,
}

/// P84-J-26: Per-cache tuning status returned by `adminCacheTuningStatus`.
#[derive(async_graphql::SimpleObject, Clone, Debug)]
pub struct CacheTuningStatusType {
  /// Cache name (e.g. `"app_config"`, `"user_features"`).
  pub name: String,
  /// Current effective TTL in seconds (may have been updated by tuning cycles).
  pub current_ttl_seconds: i32,
  /// Average hit rate over the last 1 hour (from `cache_tuning_metrics`).
  /// `null` when no data is available yet.
  pub hit_rate_1h: Option<f64>,
  /// Average hit rate over the last 24 hours.
  pub hit_rate_24h: Option<f64>,
  /// Last tuning action taken (e.g. `"increased"`, `"decreased"`, `"unchanged"`, `"skipped"`).
  pub last_action: Option<String>,
  /// When the last tuning action was recorded.
  pub last_action_at: Option<DateTime<Utc>>,
  /// Whether a fixed admin override is active (`cache.{name}_fixed_ttl_seconds` is set).
  pub is_fixed_override: bool,
}

#[tracing::instrument(skip_all)]
pub async fn ensure_admin(ctx: &Context<'_>, _state: &Arc<crate::state::ApiState>) -> Result<()> {
  ensure_admin_snapshot(ctx, _state).await.map(|_| ())
}

/// Alias for `ensure_admin` used by the `admin` sub-module.
pub async fn ensure_admin_fn(ctx: &Context<'_>, state: &Arc<crate::state::ApiState>) -> Result<()> {
  ensure_admin(ctx, state).await
}

pub async fn ensure_admin_snapshot_fn(
  ctx: &Context<'_>,
  state: &Arc<crate::state::ApiState>,
) -> Result<myoxus_application::auth::SessionSnapshot> {
  ensure_admin_snapshot(ctx, state).await
}

pub(super) async fn ensure_admin_snapshot(
  ctx: &Context<'_>,
  _state: &Arc<crate::state::ApiState>,
) -> Result<myoxus_application::auth::SessionSnapshot> {
  let (_, snapshot) = crate::graphql::utils::require_session(ctx).await?;
  if !snapshot.user.is_admin {
    return Err(crate::graphql::utils::map_gql_error(
      myoxus_application::auth::AuthError::ActionForbidden,
    ));
  }
  Ok(snapshot)
}

pub(super) async fn ensure_authenticated_snapshot(
  ctx: &Context<'_>,
  _state: &Arc<crate::state::ApiState>,
) -> Result<myoxus_application::auth::SessionSnapshot> {
  let (_, snapshot) = crate::graphql::utils::require_session(ctx).await?;
  Ok(snapshot)
}

// ---------------------------------------------------------------------------

pub async fn build_admin_workspace_compat(
  state: &Arc<crate::state::ApiState>,
  ws: myoxus_domain::entities::Workspace,
) -> Result<AdminWorkspaceType> {
  let owner = state
    .workspace()
    .get_owner(ws.id)
    .await
    .map_err(crate::graphql::utils::map_gql_error)?
    .map(|owner| AdminWorkspaceOwnerType {
      id: owner.id.to_string(),
      email: owner.email,
      name: owner.name,
      avatar_url: owner.avatar_url,
    });
  let ws_features = state
    .config
    .compat
    .features
    .workspace
    .iter()
    .copied()
    .filter(|f| is_runtime_workspace_feature(*f))
    .map(auth::FeatureType::from)
    .collect::<Vec<_>>();
  let (
    storage_quota_bytes,
    owner_principal_type,
    owner_principal_id,
    owner_principal_name,
    git_sync_profile_id,
    git_sync_trigger_mode,
    git_sync_next_scheduled_at,
    git_sync_last_status,
    git_sync_last_run_at,
  ) = {
    let details = state
      .admin()
      .workspace_details(ws.id)
      .await
      .map_err(|error| async_graphql::Error::new(format!("workspace owner projection query failed: {error}")))?;
    if let Some(details) = details {
      (
        details.storage_quota_bytes,
        details.owner_principal_type,
        details.owner_principal_id.map(|id| id.to_string()),
        details.owner_principal_name,
        details.git_sync_profile_id.map(|id| id.to_string()),
        details.git_sync_trigger_mode,
        details.git_sync_next_scheduled_at,
        details.git_sync_last_status,
        details.git_sync_last_run_at,
      )
    } else {
      (
        None,
        if ws.owner_user_id.is_some() { "user" } else { "system" }.to_string(),
        ws.owner_user_id.map(|id| id.to_string()),
        None,
        None,
        None,
        None,
        None,
        None,
      )
    }
  };
  let rotation = if let (Some(service), Some(profile_id)) = (
    state.git_token_rotation_service(),
    git_sync_profile_id
      .as_deref()
      .and_then(|profile_id| Uuid::parse_str(profile_id).ok()),
  ) {
    service
      .status(profile_id)
      .await
      .map_err(|error| async_graphql::Error::new(error.to_string()))?
  } else {
    None
  };
  Ok(AdminWorkspaceType {
    id: ws.id.to_string(),
    name: Some(ws.name),
    public: ws.public,
    created_at: ws.created_at,
    enable_ai: ws.enable_ai,
    enable_sharing: ws.enable_sharing,
    enable_url_preview: ws.enable_url_preview,
    enable_doc_embedding: ws.enable_doc_embedding,
    owner,
    owner_principal_type,
    owner_principal_id,
    owner_principal_name,
    features: ws_features,
    storage_quota_bytes,
    git_sync_profile_id,
    git_sync_trigger_mode,
    git_sync_next_scheduled_at,
    git_sync_last_status,
    git_sync_last_run_at,
    git_sync_token_rotation_provider: rotation
      .as_ref()
      .map(|status| crate::graphql::git_sync::map_token_rotation_provider(status.provider)),
    git_sync_token_rotation_enabled: rotation.as_ref().map(|status| status.enabled),
    git_sync_token_rotation_state: rotation
      .map(|status| crate::graphql::git_sync::map_token_rotation_state(status.state)),
  })
}

/// Extract the cache tuning status resolver body for use by the admin sub-root.
pub async fn resolve_admin_cache_tuning_status(
  state: &Arc<crate::state::ApiState>,
) -> Result<Vec<CacheTuningStatusType>> {
  let cache = &state.query_cache;
  let config = &state.config.cache;
  let effective = state.effective_config().await;
  let db_fixed_keys = effective
    .overrides
    .overrides
    .keys()
    .filter(|path| path.starts_with("cache.") && path.ends_with("_fixed_ttl_seconds"))
    .cloned()
    .collect::<std::collections::HashSet<_>>();

  let mut results = Vec::with_capacity(4);
  for (name, ttl_atomic) in cache.all_current_ttls() {
    let current_ttl = ttl_atomic.load(std::sync::atomic::Ordering::Acquire) as i32;
    let yaml_fixed = match name {
      "server_config" => config.server_config_fixed_ttl_seconds.is_some(),
      "user_features" => config.user_features_fixed_ttl_seconds.is_some(),
      "throttle_config" => config.throttle_config_fixed_ttl_seconds.is_some(),
      "ws_settings" => config.ws_settings_fixed_ttl_seconds.is_some(),
      _ => false,
    };
    let db_config_key = match name {
      "server_config" => "cache.server_config_fixed_ttl_seconds",
      "user_features" => "cache.user_features_fixed_ttl_seconds",
      "throttle_config" => "cache.throttle_config_fixed_ttl_seconds",
      "ws_settings" => "cache.ws_settings_fixed_ttl_seconds",
      _ => "",
    };
    let db_fixed = !db_config_key.is_empty() && db_fixed_keys.contains(db_config_key);
    let is_fixed_override = yaml_fixed || db_fixed;

    let tuning = state.metrics().cache_tuning_snapshot(name).await.unwrap_or_default();

    results.push(CacheTuningStatusType {
      name: name.to_string(),
      current_ttl_seconds: current_ttl,
      hit_rate_1h: tuning.hit_rate_1h,
      hit_rate_24h: tuning.hit_rate_24h,
      last_action: tuning.last_action,
      last_action_at: tuning.last_action_at,
      is_fixed_override,
    });
  }
  // P104-B/P104-C: Doc-Cache entries — tunable caches read current TTL from atomics,
  // non-tunable ones from config. Hit rates come from cache_tuning_metrics if available.
  let redis_cfg = &state.config.redis;
  let cache_cfg = &state.config.cache;

  // Tunable doc-caches: TTL from atomic (live), hit rates from metrics table.
  let tunable: &[(&str, bool)] = &[
    ("doc_snapshot", redis_cfg.doc_snapshot_cache_enabled),
    ("doc_metadata", redis_cfg.doc_metadata_cache_enabled),
    (
      "doc_metadata_projection",
      redis_cfg.doc_metadata_projection_cache_enabled,
    ),
    ("doc_timestamps", redis_cfg.doc_timestamps_cache_enabled),
  ];

  let tuning_handles = state.doc_cache_tuning();
  let tunable_ttls: [u64; 4] = if let Some(h) = tuning_handles {
    use std::sync::atomic::Ordering;
    [
      h.snapshot_ttl.load(Ordering::Acquire),
      h.metadata_ttl.load(Ordering::Acquire),
      h.metadata_projection_ttl.load(Ordering::Acquire),
      h.timestamps_ttl.load(Ordering::Acquire),
    ]
  } else {
    [
      redis_cfg.cache_ttl_doc_snapshot_seconds,
      redis_cfg.cache_ttl_doc_metadata_seconds,
      redis_cfg.cache_ttl_doc_metadata_projection_seconds,
      redis_cfg.cache_ttl_doc_timestamps_seconds,
    ]
  };
  let fixed_overrides: [Option<u64>; 4] = [
    cache_cfg.doc_snapshot_fixed_ttl_seconds,
    cache_cfg.doc_metadata_fixed_ttl_seconds,
    cache_cfg.doc_metadata_projection_fixed_ttl_seconds,
    cache_cfg.doc_timestamps_fixed_ttl_seconds,
  ];

  for (i, (name, enabled)) in tunable.iter().enumerate() {
    // Query last hit rates from cache_tuning_metrics if pool is available.
    let tuning = state.metrics().cache_tuning_snapshot(name).await.unwrap_or_default();
    let current_ttl = tunable_ttls[i];
    let is_fixed = fixed_overrides[i].is_some();
    results.push(CacheTuningStatusType {
      name: name.to_string(),
      current_ttl_seconds: if *enabled { current_ttl as i32 } else { -1 },
      hit_rate_1h: tuning.hit_rate_1h.filter(|value| !value.is_nan()),
      hit_rate_24h: tuning.hit_rate_24h.filter(|value| !value.is_nan()),
      last_action: tuning.last_action,
      last_action_at: tuning.last_action_at,
      is_fixed_override: is_fixed,
    });
  }

  // Non-tunable doc-caches (view_dedup, compaction_lock): static config only.
  let non_tunable: &[(&str, bool, u64)] = &[
    ("doc_view_dedup", redis_cfg.doc_view_dedup_enabled, 0),
    (
      "doc_compaction_lock",
      redis_cfg.compaction_lock_enabled,
      redis_cfg.compaction_lock_ttl_seconds,
    ),
  ];
  for (name, enabled, ttl) in non_tunable {
    results.push(CacheTuningStatusType {
      name: name.to_string(),
      current_ttl_seconds: if *enabled { *ttl as i32 } else { -1 },
      hit_rate_1h: None,
      hit_rate_24h: None,
      last_action: Some(if *enabled {
        "enabled".to_string()
      } else {
        "disabled".to_string()
      }),
      last_action_at: None,
      is_fixed_override: true,
    });
  }

  tracing::debug!(caches = results.len(), "adminCacheTuningStatus: returned status");
  Ok(results)
}

/// Extract the cache tuning history resolver body for use by the admin sub-root.
pub async fn resolve_admin_cache_tuning_history(
  state: &Arc<crate::state::ApiState>,
  cache_name: String,
  hours: Option<i32>,
) -> Result<Vec<CacheTuningHistoryPoint>> {
  let hours = hours.unwrap_or(24).clamp(1, 168) as i64;
  let rows = state
    .metrics()
    .cache_tuning_history(&cache_name, hours)
    .await
    .unwrap_or_default();
  Ok(
    rows
      .into_iter()
      .map(|row| CacheTuningHistoryPoint {
        bucket: row.bucket,
        hit_rate: row.hit_rate,
        ttl_seconds: row.ttl_seconds,
      })
      .collect(),
  )
}

/// Extract the admin dashboard resolver body for use by the admin sub-root.
/// Caller must have already verified admin access before calling this function.
pub async fn resolve_admin_dashboard(
  state: &Arc<crate::state::ApiState>,
  input: Option<AdminDashboardInput>,
) -> Result<AdminDashboardType> {
  let now = Utc::now();
  let input = input.unwrap_or_default();
  let sync_hours = input.sync_history_hours.unwrap_or(30).clamp(1, 168) as i64;
  let storage_days = input.storage_history_days.unwrap_or(30).clamp(1, 365) as i64;
  let timezone = input.timezone.unwrap_or_else(|| "UTC".to_string());

  let sync_window = TimeWindowType {
    from: now - chrono::Duration::hours(sync_hours),
    to: now,
    timezone: timezone.clone(),
    bucket: TimeBucket::Minute,
    requested_size: sync_hours as i32 * 60,
    effective_size: sync_hours as i32 * 60,
  };
  let storage_window = TimeWindowType {
    from: now - chrono::Duration::days(storage_days),
    to: now,
    timezone: timezone.clone(),
    bucket: TimeBucket::Day,
    requested_size: storage_days as i32,
    effective_size: storage_days as i32,
  };

  let pool = state.metrics_pool();
  let requests_total = state.request_count();
  let requests_error_total = state.request_error_count();
  let uptime_seconds = state.uptime_seconds();
  let runtime = AdminDashboardRuntimeType {
    process_uptime_seconds: uptime_seconds.min(i64::MAX as u64) as i64,
    requests_total: requests_total.min(i64::MAX as u64) as i64,
    requests_error_total: requests_error_total.min(i64::MAX as u64) as i64,
    request_error_rate: if requests_total == 0 {
      0.0
    } else {
      requests_error_total as f64 / requests_total as f64
    },
    request_throughput_rps: if uptime_seconds == 0 {
      0.0
    } else {
      requests_total as f64 / uptime_seconds as f64
    },
    request_latency_avg_ms: if requests_total == 0 {
      0.0
    } else {
      (state.request_latency_total_micros() as f64 / requests_total as f64) / 1000.0
    },
    request_latency_max_ms: state.request_latency_max_micros() as f64 / 1000.0,
  };

  let queue_metrics = crate::handlers::metrics::collect_worker_queue_metrics(state)
    .await
    .unwrap_or_default();
  let queue_summary = AdminDashboardQueueSummaryType {
    pending_ready_total: queue_metrics.iter().map(|q| q.pending_ready).sum(),
    failed_total: queue_metrics.iter().map(|q| q.failed).sum(),
    queues: queue_metrics
      .into_iter()
      .map(|q| AdminDashboardQueueMetricType {
        queue: q.queue,
        pending_ready: q.pending_ready,
        failed: q.failed,
        dead_letter: q.dead_letter,
        queue_lag_seconds: q.queue_lag_seconds,
      })
      .collect(),
  };

  let metrics_service = state.metrics();
  let effective_config = state.effective_config().await;
  let metrics_counters = metrics_service.recorder().counters();
  let metrics_last_flush_at = metrics_service
    .last_flush_unix_secs()
    .and_then(|s| DateTime::<Utc>::from_timestamp(s as i64, 0));
  let metrics_persisted_24h = metrics_service
    .count_recent(Utc::now() - chrono::Duration::hours(24))
    .await
    .ok()
    .map(|n| n.min(i64::MAX as u64) as i64);
  let metrics_daily_rollups_7d = metrics_service
    .count_daily_since(
      (Utc::now() - chrono::Duration::days(7))
        .date_naive()
        .max(chrono::NaiveDate::from_ymd_opt(1970, 1, 1).unwrap()),
    )
    .await
    .ok()
    .map(|n| n.min(i64::MAX as u64) as i64);
  let metrics_pipeline = AdminDashboardMetricsPipelineType {
    enabled: effective_config
      .bool("metrics.enabled")
      .unwrap_or(state.config_file_baseline.metrics.enabled),
    prometheus_enabled: effective_config
      .bool("metrics.prometheus_enabled")
      .unwrap_or(state.config_file_baseline.metrics.prometheus_enabled),
    persistence_enabled: state.config.metrics.persistence_enabled,
    active_series: metrics_service.active_series().min(i64::MAX as usize) as i64,
    persisted_24h: metrics_persisted_24h,
    daily_rollups_7d: metrics_daily_rollups_7d,
    last_flush_at: metrics_last_flush_at,
    last_flush_count: metrics_service.last_flush_count().min(i64::MAX as u64) as i64,
    flush_interval_seconds: state.config.metrics.flush_interval_seconds.min(i64::MAX as u64) as i64,
    offered_total: metrics_counters
      .offered_total
      .load(Ordering::Relaxed)
      .min(i64::MAX as u64) as i64,
    accepted_total: metrics_counters
      .accepted_total
      .load(Ordering::Relaxed)
      .min(i64::MAX as u64) as i64,
    rejected_disabled_total: metrics_counters
      .rejected_disabled_total
      .load(Ordering::Relaxed)
      .min(i64::MAX as u64) as i64,
    cardinality_drops_total: metrics_counters
      .cardinality_drops_total
      .load(Ordering::Relaxed)
      .min(i64::MAX as u64) as i64,
  };

  let telemetry_service = state.telemetry();
  let telemetry_counters = telemetry_service.counters();
  let telemetry_offered = telemetry_counters.offered_total.load(Ordering::Relaxed);
  let telemetry_duplicates = telemetry_counters.rejected_duplicate_total.load(Ordering::Relaxed);
  let telemetry_pipeline = AdminDashboardTelemetryPipelineType {
    enabled: state.config.telemetry.enabled,
    hot_buffer_len: telemetry_service.buffer_len().await.min(i64::MAX as usize) as i64,
    persisted_24h: telemetry_service
      .persisted_since(Utc::now() - chrono::Duration::hours(24))
      .await
      .ok()
      .map(|n| n.min(i64::MAX as u64) as i64),
    daily_rollups_7d: telemetry_service
      .daily_rollups_since((Utc::now() - chrono::Duration::days(7)).date_naive())
      .await
      .ok()
      .map(|n| n.min(i64::MAX as u64) as i64),
    last_flush_at: telemetry_service
      .last_flush_unix_secs()
      .and_then(|s| DateTime::<Utc>::from_timestamp(s as i64, 0)),
    last_flush_count: telemetry_service.last_flush_count().min(i64::MAX as u64) as i64,
    offered_total: telemetry_offered.min(i64::MAX as u64) as i64,
    accepted_total: telemetry_counters
      .accepted_total
      .load(Ordering::Relaxed)
      .min(i64::MAX as u64) as i64,
    rejected_total: [
      telemetry_counters.rejected_disabled_total.load(Ordering::Relaxed),
      telemetry_counters.rejected_category_total.load(Ordering::Relaxed),
      telemetry_counters.rejected_sampled_total.load(Ordering::Relaxed),
      telemetry_counters.rejected_duplicate_total.load(Ordering::Relaxed),
      telemetry_counters.rejected_invalid_total.load(Ordering::Relaxed),
    ]
    .into_iter()
    .sum::<u64>()
    .min(i64::MAX as u64) as i64,
    buffer_overflow_total: telemetry_counters
      .buffer_overflow_total
      .load(Ordering::Relaxed)
      .min(i64::MAX as u64) as i64,
    dedupe_hit_rate: if telemetry_offered == 0 {
      0.0
    } else {
      (telemetry_duplicates as f64 / telemetry_offered as f64).clamp(0.0, 1.0)
    },
  };

  let captcha = AdminDashboardCaptchaType {
    enabled: state.config.captcha.enabled,
    hmac_key_configured: !state.config.captcha.hmac_key.trim().is_empty(),
    verified_total: state.captcha_verified_count().min(i64::MAX as u64) as i64,
    rejected_total: state.captcha_rejected_count().min(i64::MAX as u64) as i64,
    honeypot_total: state.captcha_honeypot_count().min(i64::MAX as u64) as i64,
  };

  let cache_entry_counts: HashMap<&'static str, u64> = state.query_cache.all_entry_counts().into_iter().collect();
  let cache_metrics = state
    .query_cache
    .all_metrics()
    .into_iter()
    .map(|m| AdminDashboardCacheMetricType {
      name: m.name.to_string(),
      hits_total: m.hits_total().min(i64::MAX as u64) as i64,
      misses_total: m.misses_total().min(i64::MAX as u64) as i64,
      hit_rate: m.hit_rate(),
      invalidations_local_total: m.invalidations_local_total().min(i64::MAX as u64) as i64,
      invalidations_remote_total: m.invalidations_remote_total().min(i64::MAX as u64) as i64,
      entry_count: cache_entry_counts
        .get(m.name)
        .copied()
        .unwrap_or(0)
        .min(i64::MAX as u64) as i64,
    })
    .collect();

  let projection = state
    .admin()
    .dashboard_projection(sync_hours as i32, storage_days as i32)
    .await
    .unwrap_or_default();
  let sync_active_users = projection.sync_active_users as i32;
  let copilot_conversations = state.copilot().count_active_sessions().await.unwrap_or(0);
  let workspace_storage_bytes = projection.workspace_storage_bytes;
  let blob_storage_bytes = projection.blob_storage_bytes;
  let sync_active_users_timeline = projection
    .sync_active_users_timeline
    .into_iter()
    .map(|(minute, active_users)| AdminDashboardMinutePointType { minute, active_users })
    .collect();
  let workspace_storage_history = projection
    .workspace_storage_history
    .into_iter()
    .map(|(date, value)| AdminDashboardValueDayPointType { date, value })
    .collect();
  let blob_storage_history = projection
    .blob_storage_history
    .into_iter()
    .map(|(date, value)| AdminDashboardValueDayPointType { date, value })
    .collect();
  let top_shared_links = projection
    .top_shared_links
    .into_iter()
    .map(|link| {
      let workspace_id = link.workspace_id.to_string();
      let share_url = format!(
        "{}/public/{}/{}",
        state.config.server.origin.trim_end_matches('/'),
        workspace_id,
        link.doc_id
      );
      AdminSharedLinkTopItemType {
        workspace_id,
        doc_id: link.doc_id,
        title: (!link.title.is_empty()).then_some(link.title),
        share_url,
        published_at: link.published_at,
        views: link.total_views,
        unique_views: link.unique_views,
        guest_views: link.guest_views,
        last_accessed_at: link.last_viewed_at.or(link.published_at),
      }
    })
    .collect();
  let db_pool = if let Some(pool) = &pool {
    let pool_size = pool.size() as i64;
    let pool_idle = pool.num_idle() as i64;
    Some(AdminDashboardDbPoolType {
      active: pool_size.saturating_sub(pool_idle),
      idle: pool_idle,
      max: pool_size,
      user_count: state.admin().count_users(None).await.ok(),
      workspace_count: state
        .admin()
        .count_workspaces(&myoxus_application::admin::AdminWorkspaceFilter::default())
        .await
        .ok(),
    })
  } else {
    None
  };

  Ok(AdminDashboardType {
    sync_active_users,
    sync_active_users_timeline,
    sync_window,
    copilot_conversations,
    workspace_storage_bytes,
    blob_storage_bytes,
    workspace_storage_history,
    blob_storage_history,
    storage_window: storage_window.clone(),
    top_shared_links,
    top_shared_links_window: storage_window,
    runtime,
    queue_summary,
    metrics_pipeline,
    telemetry_pipeline,
    captcha,
    db_pool,
    cache_metrics,
    generated_at: now,
  })
}

/// Extract the import_users resolver body for use by the admin sub-root.
pub async fn perform_import_users(
  state: &Arc<crate::state::ApiState>,
  input: ImportUsersInput,
) -> Result<Vec<UserImportResultType>> {
  let valid_emails: Vec<String> = input
    .users
    .iter()
    .filter_map(|item| {
      let e = item.email.trim().to_lowercase();
      if !e.is_empty() && e.contains('@') {
        Some(e)
      } else {
        None
      }
    })
    .collect();
  let existing_emails = state
    .auth()
    .store
    .get_existing_emails(&valid_emails)
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;

  let mut out = Vec::with_capacity(input.users.len());
  for item in input.users {
    let email = item.email.trim().to_lowercase();
    if email.is_empty() || !email.contains('@') {
      out.push(UserImportResultType::Failed(UserImportFailedType {
        email: item.email,
        error: "invalid email".to_string(),
      }));
      continue;
    }
    if existing_emails.contains(&email) {
      out.push(UserImportResultType::Failed(UserImportFailedType {
        email: email.clone(),
        error: "email already used".to_string(),
      }));
      continue;
    }
    let password = item.password.filter(|password| !password.is_empty());
    if let Some(password) = password.as_deref()
      && let Err(error) = state.auth().validate_password(password).await
    {
      out.push(UserImportResultType::Failed(UserImportFailedType {
        email: email.clone(),
        error: error.to_string(),
      }));
      continue;
    }
    match state
      .auth()
      .store
      .fulfill_user(&email, item.name.as_deref(), None)
      .await
    {
      Ok(user) => {
        if let Err(err) = state
          .workspace()
          .ensure_personal_workspace(user.id, item.name.as_deref())
          .await
        {
          out.push(UserImportResultType::Failed(UserImportFailedType {
            email: email.clone(),
            error: format!("user created but workspace provisioning failed: {err}"),
          }));
          continue;
        }
        if let Some(password) = password.as_deref() {
          state
            .auth()
            .set_user_password(user.id, password)
            .await
            .map_err(crate::graphql::utils::map_gql_error)?;
        }
        let user = state
          .auth()
          .get_user_by_id(user.id)
          .await
          .map_err(crate::graphql::utils::map_gql_error)?
          .ok_or_else(|| async_graphql::Error::new("user not found"))?;
        out.push(UserImportResultType::User(auth::UserType::from(user)));
      }
      Err(err) => out.push(UserImportResultType::Failed(UserImportFailedType {
        email,
        error: err.to_string(),
      })),
    }
  }
  Ok(out)
}

#[instrument(skip(ctx), level = "debug")]
pub(super) async fn server_setup_status(ctx: &Context<'_>) -> Result<ServerSetupStatusType> {
  let (state, _) = crate::graphql::utils::require_session_allow_unverified(ctx).await?;

  let status = crate::graphql::config::check_server_setup_status(&state).await?;
  let missing_critical = status
    .findings
    .iter()
    .filter(|finding| finding.severity == crate::graphql::config::ServerSetupFindingSeverity::Critical)
    .map(|finding| finding.code.to_string())
    .collect();
  let warnings = status
    .findings
    .iter()
    .filter(|finding| finding.severity == crate::graphql::config::ServerSetupFindingSeverity::Warning)
    .map(|finding| finding.code.to_string())
    .collect();
  Ok(ServerSetupStatusType {
    setup_completed: status.setup_completed,
    operational_ready: status.operational_ready,
    bootstrap_available: status.auth_capabilities.bootstrap_available,
    auth_methods: status
      .auth_capabilities
      .methods
      .iter()
      .map(|method| AuthMethodCapabilityType {
        method: method.method.as_str().to_string(),
        supported: method.supported,
        usable: method.usable,
        reason_code: method.reason_code.map(|reason| reason.as_str().to_string()),
      })
      .collect(),
    findings: status
      .findings
      .iter()
      .map(|finding| ServerSetupFindingType {
        code: finding.code.to_string(),
        severity: finding.severity.as_str().to_string(),
      })
      .collect(),
    is_configured: status.setup_completed,
    missing_critical,
    warnings,
  })
}
