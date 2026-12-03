// SPDX-License-Identifier: AGPL-3.0-or-later
//! Compatibility quota, feature flags, and legacy billing schema configuration.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use config::ConfigError;
use serde::{Deserialize, Serialize};

use myoxus_contracts::config_document::decode_typed_yaml_document;

use super::push_startup_warning;

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum QuotaPlan {
  Free,
  Pro,
  LifetimePro,
  Unlimited,
}

impl QuotaPlan {
  pub fn display_name(&self) -> &'static str {
    match self {
      Self::Free => "Free",
      Self::Pro => "Pro",
      Self::LifetimePro => "Lifetime Pro",
      Self::Unlimited => "Unlimited",
    }
  }
}

pub(super) fn default_quota_plan() -> QuotaPlan {
  QuotaPlan::Pro
}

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
  #[serde(rename = "FreePlan", alias = "free_plan")]
  FreePlan,
  #[serde(rename = "LifetimeProPlan", alias = "lifetime_pro_plan")]
  LifetimeProPlan,
  #[serde(rename = "ProPlan", alias = "pro_plan")]
  ProPlan,
  #[serde(rename = "TeamPlan", alias = "team_plan")]
  TeamPlan,
  #[serde(rename = "UnlimitedCopilot", alias = "unlimited_copilot")]
  UnlimitedCopilot,
  #[serde(rename = "UnlimitedWorkspace", alias = "unlimited_workspace")]
  UnlimitedWorkspace,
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
  !matches!(
    feature,
    CompatibilityFeature::Admin
      | CompatibilityFeature::FreePlan
      | CompatibilityFeature::LifetimeProPlan
      | CompatibilityFeature::ProPlan
      | CompatibilityFeature::TeamPlan
      | CompatibilityFeature::UnlimitedWorkspace
  )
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

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BillingPlan {
  #[serde(rename = "ai")]
  AI,
  Enterprise,
  Free,
  Pro,
  SelfHosted,
  SelfHostedTeam,
  Team,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BillingRecurring {
  Lifetime,
  Monthly,
  Yearly,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BillingStatus {
  Active,
  Canceled,
  Incomplete,
  IncompleteExpired,
  PastDue,
  Paused,
  Trialing,
  Unpaid,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BillingVariant {
  #[serde(rename = "ea")]
  EA,
  Onetime,
}

pub(super) fn default_billing_plan() -> BillingPlan {
  BillingPlan::SelfHostedTeam
}

pub(super) fn default_billing_recurring() -> BillingRecurring {
  BillingRecurring::Lifetime
}

pub(super) fn default_billing_currency() -> String {
  "USD".to_string()
}

pub(super) fn default_billing_price_type() -> String {
  "default".to_string()
}

pub(super) fn default_billing_subscription_id() -> String {
  "neutral".to_string()
}

pub(super) fn default_billing_active_status() -> BillingStatus {
  BillingStatus::Active
}

pub(super) fn default_billing_canceled_status() -> BillingStatus {
  BillingStatus::Canceled
}

pub(super) fn default_billing_license_quantity() -> i32 {
  i32::MAX
}

pub(super) fn default_billing_license_variant() -> Option<BillingVariant> {
  Some(BillingVariant::Onetime)
}

pub(super) fn default_billing_checkout_path() -> String {
  "/billing/neutral-checkout".to_string()
}

pub(super) fn default_billing_customer_portal_path() -> String {
  "/billing/portal".to_string()
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CompatibilityBillingPricesConfig {
  #[serde(default = "default_billing_price_type", rename = "type")]
  pub type_name: String,
  #[serde(default)]
  pub amount: Option<i32>,
  #[serde(default)]
  pub yearly_amount: Option<i32>,
  #[serde(default)]
  pub lifetime_amount: Option<i32>,
}

impl Default for CompatibilityBillingPricesConfig {
  fn default() -> Self {
    Self {
      type_name: default_billing_price_type(),
      amount: Some(0),
      yearly_amount: Some(0),
      lifetime_amount: Some(0),
    }
  }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CompatibilityBillingSubscriptionConfig {
  #[serde(default = "default_billing_subscription_id")]
  pub id: String,
  #[serde(default = "default_billing_active_status")]
  pub default_status: BillingStatus,
  #[serde(default = "default_billing_canceled_status")]
  pub cancel_status: BillingStatus,
  #[serde(default = "default_billing_license_variant")]
  pub variant: Option<BillingVariant>,
}

impl Default for CompatibilityBillingSubscriptionConfig {
  fn default() -> Self {
    Self {
      id: default_billing_subscription_id(),
      default_status: default_billing_active_status(),
      cancel_status: default_billing_canceled_status(),
      variant: default_billing_license_variant(),
    }
  }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CompatibilityBillingLicenseConfig {
  #[serde(default = "default_billing_license_quantity")]
  pub quantity: i32,
  #[serde(default = "default_billing_recurring")]
  pub recurring: BillingRecurring,
  #[serde(default = "default_billing_license_variant")]
  pub variant: Option<BillingVariant>,
}

impl Default for CompatibilityBillingLicenseConfig {
  fn default() -> Self {
    Self {
      quantity: default_billing_license_quantity(),
      recurring: default_billing_recurring(),
      variant: default_billing_license_variant(),
    }
  }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CompatibilityBillingPortalConfig {
  #[serde(default = "default_billing_checkout_path")]
  pub checkout_path: String,
  #[serde(default = "default_billing_customer_portal_path")]
  pub customer_portal_path: String,
}

impl Default for CompatibilityBillingPortalConfig {
  fn default() -> Self {
    Self {
      checkout_path: default_billing_checkout_path(),
      customer_portal_path: default_billing_customer_portal_path(),
    }
  }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CompatibilityBillingConfig {
  #[serde(default = "default_billing_plan")]
  pub plan: BillingPlan,
  #[serde(default = "default_billing_recurring")]
  pub recurring: BillingRecurring,
  #[serde(default = "default_billing_currency")]
  pub currency: String,
  #[serde(default)]
  pub prices: CompatibilityBillingPricesConfig,
  #[serde(default)]
  pub subscription: CompatibilityBillingSubscriptionConfig,
  #[serde(default)]
  pub license: CompatibilityBillingLicenseConfig,
  #[serde(default)]
  pub portal: CompatibilityBillingPortalConfig,
}

impl Default for CompatibilityBillingConfig {
  fn default() -> Self {
    Self {
      plan: default_billing_plan(),
      recurring: default_billing_recurring(),
      currency: default_billing_currency(),
      prices: CompatibilityBillingPricesConfig::default(),
      subscription: CompatibilityBillingSubscriptionConfig::default(),
      license: CompatibilityBillingLicenseConfig::default(),
      portal: CompatibilityBillingPortalConfig::default(),
    }
  }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CompatibilityConfig {
  #[serde(default = "default_quota_plan")]
  pub quota_plan: QuotaPlan,
  #[serde(default)]
  pub quota: CompatibilityQuotaConfig,
  #[serde(default)]
  pub billing: CompatibilityBillingConfig,
  #[serde(default)]
  pub features: CompatibilityFeaturesConfig,
}

impl Default for CompatibilityConfig {
  fn default() -> Self {
    Self {
      quota_plan: default_quota_plan(),
      quota: CompatibilityQuotaConfig::default(),
      billing: CompatibilityBillingConfig::default(),
      features: CompatibilityFeaturesConfig::default(),
    }
  }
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
