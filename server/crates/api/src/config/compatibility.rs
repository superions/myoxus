// SPDX-License-Identifier: AGPL-3.0-or-later
//! Compatibility quota defaults and feature-flag configuration.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use config::ConfigError;
use serde::{Deserialize, Serialize};

use myoxus_contracts::config_document::decode_typed_yaml_document;

use super::push_startup_warning;

/// Neutral non-plan quota label reported alongside real storage limits and usage.
pub const NEUTRAL_QUOTA_LABEL: &str = "Standard";

pub(super) fn default_quota_blob_limit() -> i32 {
  i32::MAX
}

pub(super) fn default_quota_storage_quota() -> i64 {
  i64::MAX
}

pub(super) fn default_quota_history_period() -> i32 {
  i32::MAX
}

pub(super) fn default_quota_member_limit() -> i32 {
  i32::MAX
}

pub(super) fn default_quota_copilot_limit() -> i64 {
  i64::MAX
}

pub(super) fn default_quota_copilot_used() -> i64 {
  0
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CompatibilityQuotaConfig {
  #[serde(default = "default_quota_blob_limit")]
  pub blob_limit: i32,
  #[serde(default = "default_quota_storage_quota")]
  pub storage_quota: i64,
  #[serde(default = "default_quota_history_period")]
  pub history_period: i32,
  #[serde(default = "default_quota_member_limit")]
  pub member_limit: i32,
  #[serde(default = "default_quota_copilot_limit")]
  pub copilot_limit: i64,
  #[serde(default = "default_quota_copilot_used")]
  pub copilot_used: i64,
}

impl Default for CompatibilityQuotaConfig {
  fn default() -> Self {
    Self {
      blob_limit: default_quota_blob_limit(),
      storage_quota: default_quota_storage_quota(),
      history_period: default_quota_history_period(),
      member_limit: default_quota_member_limit(),
      copilot_limit: default_quota_copilot_limit(),
      copilot_used: default_quota_copilot_used(),
    }
  }
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq, Hash)]
pub enum CompatibilityFeature {
  #[serde(rename = "AIEarlyAccess", alias = "ai_early_access")]
  AIEarlyAccess,
  #[serde(rename = "Admin", alias = "admin")]
  Admin,
  #[serde(rename = "EarlyAccess", alias = "early_access")]
  EarlyAccess,
  #[serde(rename = "UnlimitedCopilot", alias = "unlimited_copilot")]
  UnlimitedCopilot,
  /// Read-only compatibility label for an active OU manager membership.
  #[serde(rename = "Manager", alias = "manager")]
  Manager,
}

pub(super) fn default_compat_user_features_file() -> String {
  "features.user.yaml".to_string()
}

pub(super) fn default_compat_workspace_features_file() -> String {
  "features.workspace.yaml".to_string()
}

pub(super) fn default_compat_user_features() -> Vec<CompatibilityFeature> {
  Vec::new()
}

pub(super) fn default_compat_workspace_features() -> Vec<CompatibilityFeature> {
  Vec::new()
}

pub(super) fn dedup_compat_features(features: &mut Vec<CompatibilityFeature>) {
  let mut seen = HashSet::new();
  features.retain(|feature| seen.insert(*feature));
}

pub(super) fn is_allowed_static_feature(feature: CompatibilityFeature) -> bool {
  !matches!(feature, CompatibilityFeature::Admin)
}

pub(super) fn strip_unsupported_static_features(features: &mut Vec<CompatibilityFeature>) {
  let removed = features
    .iter()
    .copied()
    .filter(|feature| !is_allowed_static_feature(*feature))
    .collect::<Vec<_>>();
  features.retain(|feature| is_allowed_static_feature(*feature));
  if !removed.is_empty() {
    push_startup_warning(format!(
      "ignored unsupported static compatibility features: {:?}",
      removed
    ));
  }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CompatibilityFeaturesConfig {
  #[serde(default = "default_compat_user_features_file")]
  pub user_file: String,
  #[serde(default = "default_compat_workspace_features_file")]
  pub workspace_file: String,
  #[serde(default = "default_compat_user_features")]
  pub user: Vec<CompatibilityFeature>,
  #[serde(default = "default_compat_workspace_features")]
  pub workspace: Vec<CompatibilityFeature>,
}

impl Default for CompatibilityFeaturesConfig {
  fn default() -> Self {
    Self {
      user_file: default_compat_user_features_file(),
      workspace_file: default_compat_workspace_features_file(),
      user: default_compat_user_features(),
      workspace: default_compat_workspace_features(),
    }
  }
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct CompatibilityConfig {
  #[serde(default)]
  pub quota: CompatibilityQuotaConfig,
  #[serde(default)]
  pub features: CompatibilityFeaturesConfig,
}

#[derive(Debug, Deserialize, Serialize)]
pub(super) struct CompatibilityFeaturesFile {
  #[serde(default)]
  features: Vec<CompatibilityFeature>,
}

pub(super) fn load_features_file(
  base_path: &Path,
  path_or_name: &str,
  fallback: Vec<CompatibilityFeature>,
) -> Result<Vec<CompatibilityFeature>, ConfigError> {
  if path_or_name.trim().is_empty() {
    let mut fallback = fallback;
    dedup_compat_features(&mut fallback);
    strip_unsupported_static_features(&mut fallback);
    return Ok(fallback);
  }

  let path = if Path::new(path_or_name).is_absolute() {
    PathBuf::from(path_or_name)
  } else {
    base_path.join(path_or_name)
  };

  let file_content = fs::read_to_string(&path).map_err(|e| {
    ConfigError::Message(format!(
      "failed to read compatibility features file {}: {e}",
      path.display()
    ))
  })?;
  let mut parsed: CompatibilityFeaturesFile = decode_typed_yaml_document(&file_content).map_err(|e| {
    ConfigError::Message(format!(
      "failed to parse compatibility features file {}: {e}",
      path.display()
    ))
  })?;

  dedup_compat_features(&mut parsed.features);
  strip_unsupported_static_features(&mut parsed.features);
  Ok(parsed.features)
}
