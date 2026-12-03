// SPDX-License-Identifier: AGPL-3.0-or-later
//! Live logging configuration, path validation, and disk-usage helpers.

use std::sync::Arc;

use async_graphql::Result;

use super::logging_types::{
  GqlLogChangeEntry, GqlLogDiskUsage, GqlLogLevel, GqlLogModuleLevel, GqlLogOutputConfig, GqlLogRotation,
  GqlLoggingConfig,
};

// Logging helper functions (P33-C)
// ---------------------------------------------------------------------------

/// Build a `GqlLogOutputConfig` from the server's logging config.
pub(super) fn build_log_output_config(cfg: &crate::config::LoggingConfig) -> GqlLogOutputConfig {
  let (path_valid, path_error) = if let Some(ref path) = cfg.file_path {
    validate_log_path(path)
  } else {
    (true, None)
  };

  GqlLogOutputConfig {
    file_path: cfg.file_path.clone(),
    rotation: match cfg.rotation {
      crate::config::LogRotation::Never => GqlLogRotation::Never,
      crate::config::LogRotation::Hourly => GqlLogRotation::Hourly,
      crate::config::LogRotation::Daily => GqlLogRotation::Daily,
    },
    max_files: cfg.max_files as i32,
    path_valid,
    path_error,
    requires_restart: false,
  }
}

/// Validate that a log file path's parent directory exists and is writable.
pub fn validate_log_path(path: &str) -> (bool, Option<String>) {
  let p = std::path::Path::new(path);
  let dir = p.parent().unwrap_or(std::path::Path::new("."));

  if !dir.exists() {
    return (false, Some(format!("directory does not exist: {}", dir.display())));
  }

  // Try to create and immediately remove a test file to check writability.
  let test_file = dir.join(".myoxus_log_path_test");
  match std::fs::File::create(&test_file) {
    Ok(_) => {
      let _ = std::fs::remove_file(&test_file);
      (true, None)
    }
    Err(e) => (false, Some(format!("directory not writable: {e}"))),
  }
}

/// Compute disk usage for the log directory.
pub(super) fn compute_log_disk_usage(file_path: Option<&str>) -> GqlLogDiskUsage {
  let Some(path) = file_path else {
    return GqlLogDiskUsage {
      total_bytes: 0,
      file_count: 0,
      free_bytes: 0,
    };
  };

  let dir = std::path::Path::new(path).parent().unwrap_or(std::path::Path::new("."));

  let mut total_bytes: i64 = 0;
  let mut file_count: i32 = 0;

  if let Ok(entries) = std::fs::read_dir(dir) {
    for entry in entries.flatten() {
      if let Ok(meta) = entry.metadata()
        && meta.is_file()
      {
        total_bytes += meta.len() as i64;
        file_count += 1;
      }
    }
  }

  // Try to get free space using statvfs on Unix.
  let free_bytes = get_free_space(dir);

  GqlLogDiskUsage {
    total_bytes,
    file_count,
    free_bytes,
  }
}

/// Get free disk space for a directory. Returns 0 on failure.
pub(super) fn get_free_space(dir: &std::path::Path) -> i64 {
  fs2::available_space(dir).map(|s| s as i64).unwrap_or(0)
}

/// Convert a `LogRotation` enum to its string representation.
pub fn rotation_to_string(r: &crate::config::LogRotation) -> String {
  match r {
    crate::config::LogRotation::Never => "NEVER".to_string(),
    crate::config::LogRotation::Daily => "DAILY".to_string(),
    crate::config::LogRotation::Hourly => "HOURLY".to_string(),
  }
}

/// Extract the logging config resolver body for use by the admin sub-root.
pub async fn resolve_logging_config(state: &Arc<crate::state::ApiState>) -> Result<GqlLoggingConfig> {
  let logging = state
    .logging()
    .ok_or_else(|| async_graphql::Error::new("logging service not available"))?;

  let levels = logging.current_levels().await;
  let modules: Vec<GqlLogModuleLevel> = levels
    .into_iter()
    .map(|l| GqlLogModuleLevel {
      group: l.group,
      display_name: l.display_name,
      level: l.current_level.to_string(),
      recommended_default: l.recommended_default.to_string(),
      description: l.description,
      high_volume_warning: l.high_volume_warning,
    })
    .collect();

  let history = logging.history().await;
  let recent_changes: Vec<GqlLogChangeEntry> = history
    .into_iter()
    .map(|e| GqlLogChangeEntry {
      timestamp: e.timestamp,
      group: e.group,
      previous_level: e.previous_level.to_string(),
      new_level: e.new_level.to_string(),
      changed_by: e.changed_by,
      auto_revert_at: e.auto_revert_at,
    })
    .collect();

  let configured = crate::graphql::admin_config::load_admin_config_json(state).await?;
  let configured_logging: crate::config::LoggingConfig = serde_json::from_value(
    configured
      .get("logging")
      .cloned()
      .unwrap_or_else(|| serde_json::json!({})),
  )
  .map_err(|error| async_graphql::Error::new(format!("invalid configured logging values: {error}")))?;
  let output = build_log_output_config(&configured_logging);
  let disk_usage = compute_log_disk_usage(configured_logging.file_path.as_deref());

  let available_levels = vec![
    GqlLogLevel::Trace,
    GqlLogLevel::Debug,
    GqlLogLevel::Info,
    GqlLogLevel::Warn,
    GqlLogLevel::Error,
  ];

  Ok(GqlLoggingConfig {
    modules,
    output,
    recent_changes,
    disk_usage,
    available_levels,
  })
}
