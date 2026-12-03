// SPDX-License-Identifier: AGPL-3.0-or-later
//! Admin audit log, server directory, test-email, and live logging-configuration GraphQL resolvers.

use std::str::FromStr;
use std::sync::Arc;

use async_graphql::{Context, Result};
use tracing::{debug, instrument};

use crate::state::ApiState;

use super::helpers::{collect_directory_info, ensure_admin, persist_logging_config, resolve_audit_actor};
use super::types::ServerDirectory;

#[instrument(skip(ctx))]
pub(super) async fn admin_audit_log(
  ctx: &Context<'_>,
  filter: Option<crate::graphql::audit_types::AuditLogFilterInput>,
  limit: i32,
  offset: i32,
) -> Result<Vec<crate::graphql::audit_types::AdminAuditLogEntryType>> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  ensure_admin(ctx).await?;

  let domain_filter = filter.as_ref().map(|f| f.to_domain()).transpose()?.unwrap_or_default();
  let take = limit.clamp(1, 500) as i64;
  let skip = offset.max(0) as i64;

  let entries = state
    .audit_recorder()
    .list(domain_filter, skip, take)
    .await
    .map_err(|e| async_graphql::Error::new(e.to_string()))?;

  debug!(count = entries.len(), skip, take, "adminAuditLog: listed entries");

  Ok(
    entries
      .into_iter()
      .map(crate::graphql::audit_types::AdminAuditLogEntryType::from)
      .collect(),
  )
}

#[instrument(skip(ctx))]
pub(super) async fn server_directories(ctx: &Context<'_>) -> Result<Vec<ServerDirectory>> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  ensure_admin(ctx).await?;

  let config = &state.config;
  let mut dirs: Vec<ServerDirectory> = Vec::new();

  // Blob storage root (optional in config — skipped when not set)
  if let Some(ref root) = config.storage.root {
    dirs.push(collect_directory_info("Blob Storage", root).await);
  }

  // Log directory (parent of the log file path, if configured)
  if let Some(ref log_file) = config.logging.file_path
    && let Some(log_dir) = std::path::Path::new(log_file)
      .parent()
      .filter(|p| !p.as_os_str().is_empty())
  {
    dirs.push(collect_directory_info("Logs", log_dir).await);
  }

  // Git-Sync repository base directory
  dirs.push(collect_directory_info("Git Sync", &config.git_sync.repo_base_dir).await);

  debug!(count = dirs.len(), "collected server directory info");
  Ok(dirs)
}

pub(super) async fn send_test_email(ctx: &Context<'_>, config: serde_json::Value) -> Result<bool> {
  let state = ctx
    .data::<Arc<crate::state::ApiState>>()
    .map_err(|_| "ApiState missing")?;
  let snapshot = crate::graphql::ensure_admin_snapshot_fn(ctx, state).await?;
  let smtp = crate::graphql::config::parse_smtp_test_config(config, state.config.mail.sender.clone())?;
  let preferences = state
    .auth()
    .store
    .get_user_preferences(snapshot.user.id)
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;
  let locale = preferences
    .values
    .resolve(&myoxus_application::auth::UserPreferenceDefaults {
      locale: state.config.i18n.default_locale.clone(),
      ..Default::default()
    })
    .locale;
  let effective = state.effective_config().await;
  let renderer = state
    .services
    .mail_template_renderer
    .clone()
    .ok_or_else(|| async_graphql::Error::new("Startup mail template catalog is unavailable"))?;
  crate::graphql::config::send_test_email_with_templates(
    &smtp,
    &snapshot.user.email,
    state.config.additional_ca.as_ref(),
    renderer,
    &locale,
    &effective.server_origin(),
  )
  .await?;
  Ok(true)
}

pub(super) async fn update_log_module_level(
  ctx: &Context<'_>,
  input: crate::graphql::UpdateLogModuleLevelInput,
) -> Result<crate::graphql::GqlLogModuleLevel> {
  let state = ctx
    .data::<Arc<crate::state::ApiState>>()
    .map_err(|_| "ApiState missing")?;
  let snapshot = crate::graphql::ensure_admin_snapshot_fn(ctx, state).await?;
  let logging = state
    .logging()
    .ok_or_else(|| async_graphql::Error::new("logging service not available"))?;
  let level = crate::logging::LogLevel::from_str(&input.level).map_err(async_graphql::Error::new)?;
  let auto_revert = input.auto_revert_minutes.map(|m| m.max(0) as u32);
  let previous_level = logging
    .current_level(&input.group)
    .await
    .map_err(async_graphql::Error::new)?;
  let info_level = logging
    .update_level(&input.group, level, &snapshot.user.email, auto_revert)
    .await
    .map_err(async_graphql::Error::new)?;
  if let Some(mins) = auto_revert
    && mins > 0
  {
    logging.spawn_auto_revert(input.group.clone(), mins, previous_level);
  } else {
    persist_logging_config(
      state,
      snapshot.user.id,
      vec![myoxus_infrastructure::app_config::ConfigMutation::Set {
        path: "logging.level".to_string(),
        value: serde_json::Value::String(logging.build_env_filter_string().await),
      }],
    )
    .await?;
  }
  // P113-AUDIT: record logging.updateLevel event
  {
    use myoxus_domain::audit::{AuditCategory, AuditEvent};
    let actor = resolve_audit_actor(ctx).await;
    state
      .audit_recorder()
      .record(AuditEvent::mutation(
        "logging.updateLevel",
        AuditCategory::Logging,
        None,
        actor,
        None,
        Some(serde_json::json!({
          "group": input.group,
          "level": input.level,
          "autoRevertMinutes": input.auto_revert_minutes,
        })),
      ))
      .await;
  }
  Ok(crate::graphql::GqlLogModuleLevel {
    group: info_level.group,
    display_name: info_level.display_name,
    level: info_level.current_level.to_string(),
    recommended_default: info_level.recommended_default.to_string(),
    description: info_level.description,
    high_volume_warning: info_level.high_volume_warning,
  })
}

pub(super) async fn reset_log_levels(ctx: &Context<'_>) -> Result<Vec<crate::graphql::GqlLogModuleLevel>> {
  let state = ctx
    .data::<Arc<crate::state::ApiState>>()
    .map_err(|_| "ApiState missing")?;
  let snapshot = crate::graphql::ensure_admin_snapshot_fn(ctx, state).await?;
  let logging = state
    .logging()
    .ok_or_else(|| async_graphql::Error::new("logging service not available"))?;
  logging
    .reset_all(&snapshot.user.email)
    .await
    .map_err(async_graphql::Error::new)?;
  persist_logging_config(
    state,
    snapshot.user.id,
    vec![myoxus_infrastructure::app_config::ConfigMutation::Set {
      path: "logging.level".to_string(),
      value: serde_json::Value::String(logging.build_env_filter_string().await),
    }],
  )
  .await?;
  // P113-AUDIT: record logging.resetAll event
  {
    use myoxus_domain::audit::{AuditCategory, AuditEvent};
    let actor = resolve_audit_actor(ctx).await;
    state
      .audit_recorder()
      .record(AuditEvent::mutation(
        "logging.resetAll",
        AuditCategory::Logging,
        None,
        actor,
        None,
        None,
      ))
      .await;
  }
  let levels = logging.current_levels().await;
  Ok(
    levels
      .into_iter()
      .map(|l| crate::graphql::GqlLogModuleLevel {
        group: l.group,
        display_name: l.display_name,
        level: l.current_level.to_string(),
        recommended_default: l.recommended_default.to_string(),
        description: l.description,
        high_volume_warning: l.high_volume_warning,
      })
      .collect(),
  )
}

pub(super) async fn apply_log_preset(
  ctx: &Context<'_>,
  preset: String,
) -> Result<Vec<crate::graphql::GqlLogModuleLevel>> {
  let state = ctx
    .data::<Arc<crate::state::ApiState>>()
    .map_err(|_| "ApiState missing")?;
  let snapshot = crate::graphql::ensure_admin_snapshot_fn(ctx, state).await?;
  let logging = state
    .logging()
    .ok_or_else(|| async_graphql::Error::new("logging service not available"))?;
  logging
    .apply_preset(&preset, &snapshot.user.email)
    .await
    .map_err(async_graphql::Error::new)?;
  persist_logging_config(
    state,
    snapshot.user.id,
    vec![myoxus_infrastructure::app_config::ConfigMutation::Set {
      path: "logging.level".to_string(),
      value: serde_json::Value::String(logging.build_env_filter_string().await),
    }],
  )
  .await?;
  // P113-AUDIT: record logging.applyPreset event
  {
    use myoxus_domain::audit::{AuditCategory, AuditEvent};
    let actor = resolve_audit_actor(ctx).await;
    state
      .audit_recorder()
      .record(AuditEvent::mutation(
        "logging.applyPreset",
        AuditCategory::Logging,
        None,
        actor,
        None,
        Some(serde_json::json!({ "preset": preset })),
      ))
      .await;
  }
  let levels = logging.current_levels().await;
  Ok(
    levels
      .into_iter()
      .map(|l| crate::graphql::GqlLogModuleLevel {
        group: l.group,
        display_name: l.display_name,
        level: l.current_level.to_string(),
        recommended_default: l.recommended_default.to_string(),
        description: l.description,
        high_volume_warning: l.high_volume_warning,
      })
      .collect(),
  )
}

pub(super) async fn update_log_output(
  ctx: &Context<'_>,
  input: crate::graphql::UpdateLogOutputInput,
) -> Result<crate::graphql::GqlLogOutputConfig> {
  let state = ctx
    .data::<Arc<crate::state::ApiState>>()
    .map_err(|_| "ApiState missing")?;
  let snapshot = crate::graphql::ensure_admin_snapshot_fn(ctx, state).await?;
  let configured = crate::graphql::admin_config::load_admin_config_json(state).await?;
  let logging_config = configured.get("logging").cloned().unwrap_or_default();
  let file_path = input.file_path.or_else(|| {
    logging_config
      .get("file_path")
      .and_then(serde_json::Value::as_str)
      .map(ToOwned::to_owned)
  });
  let rotation_str = input
    .rotation
    .unwrap_or_else(|| {
      logging_config
        .get("rotation")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("daily")
        .to_string()
    })
    .to_ascii_lowercase();
  let max_files = input.max_files.unwrap_or_else(|| {
    logging_config
      .get("max_files")
      .and_then(serde_json::Value::as_i64)
      .and_then(|value| i32::try_from(value).ok())
      .unwrap_or(state.config.logging.max_files as i32)
  });
  let (path_valid, path_error) = if let Some(ref path) = file_path {
    crate::graphql::validate_log_path(path)
  } else {
    (true, None)
  };
  if path_valid {
    let mut mutations = vec![
      myoxus_infrastructure::app_config::ConfigMutation::Set {
        path: "logging.rotation".to_string(),
        value: serde_json::Value::String(rotation_str.clone()),
      },
      myoxus_infrastructure::app_config::ConfigMutation::Set {
        path: "logging.max_files".to_string(),
        value: serde_json::json!(max_files),
      },
    ];
    mutations.push(myoxus_infrastructure::app_config::ConfigMutation::Set {
      path: "logging.file_path".to_string(),
      value: file_path
        .as_ref()
        .map_or(serde_json::Value::Null, |path| serde_json::Value::String(path.clone())),
    });
    persist_logging_config(state, snapshot.user.id, mutations).await?;
  }
  let rotation_gql = match rotation_str.as_str() {
    "hourly" => crate::graphql::GqlLogRotation::Hourly,
    "daily" => crate::graphql::GqlLogRotation::Daily,
    "weekly" => crate::graphql::GqlLogRotation::Weekly,
    _ => crate::graphql::GqlLogRotation::Never,
  };
  // P113-AUDIT: record logging.updateOutput event
  {
    use myoxus_domain::audit::{AuditCategory, AuditEvent};
    let actor = resolve_audit_actor(ctx).await;
    state
      .audit_recorder()
      .record(AuditEvent::mutation(
        "logging.updateOutput",
        AuditCategory::Logging,
        None,
        actor,
        None,
        Some(serde_json::json!({
          "filePath": file_path.as_deref(),
          "rotation": rotation_str.as_str(),
          "maxFiles": max_files,
        })),
      ))
      .await;
  }
  Ok(crate::graphql::GqlLogOutputConfig {
    file_path,
    rotation: rotation_gql,
    max_files,
    path_valid,
    path_error,
    requires_restart: true,
  })
}
