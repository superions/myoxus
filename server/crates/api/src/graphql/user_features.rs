// SPDX-License-Identifier: AGPL-3.0-or-later
//! User and workspace compatibility feature-flag resolution and filtering helpers.

use std::collections::HashMap;
use std::sync::Arc;

use async_graphql::Result;

use super::{auth, utils};

pub const USER_FEATURE_UNLIMITED_COPILOT: &str = "unlimited_copilot";
/// `user_features.feature_name` value for the global Manager capability.
/// Together with an `organization_unit_member` membership whose role is
/// `manager`, this enables Manager actions. See learning
/// `LRN-20260502-ORG-A-01`.
pub const USER_FEATURE_MANAGER: &str = "manager";

#[derive(Default, Clone, Copy)]
pub(crate) struct UserFeatureOverrides {
  pub(crate) unlimited_copilot: Option<bool>,
}

pub(super) fn default_user_feature_set(state: &crate::state::ApiState) -> Vec<auth::FeatureType> {
  state
    .config
    .compat
    .features
    .user
    .iter()
    .copied()
    .filter(|feature| is_runtime_user_feature(*feature))
    .map(auth::FeatureType::from)
    .collect::<Vec<_>>()
}

pub(super) fn is_runtime_user_feature(feature: crate::config::CompatibilityFeature) -> bool {
  !matches!(
    feature,
    crate::config::CompatibilityFeature::Admin
      | crate::config::CompatibilityFeature::Manager
      | crate::config::CompatibilityFeature::FreePlan
      | crate::config::CompatibilityFeature::LifetimeProPlan
      | crate::config::CompatibilityFeature::ProPlan
      | crate::config::CompatibilityFeature::TeamPlan
      | crate::config::CompatibilityFeature::UnlimitedWorkspace
  )
}

pub(super) fn is_runtime_workspace_feature(feature: crate::config::CompatibilityFeature) -> bool {
  !matches!(
    feature,
    crate::config::CompatibilityFeature::Admin
      | crate::config::CompatibilityFeature::Manager
      | crate::config::CompatibilityFeature::FreePlan
      | crate::config::CompatibilityFeature::LifetimeProPlan
      | crate::config::CompatibilityFeature::ProPlan
      | crate::config::CompatibilityFeature::TeamPlan
      | crate::config::CompatibilityFeature::UnlimitedWorkspace
  )
}

pub(super) fn has_effective_feature(
  is_admin: bool,
  defaults: &[auth::FeatureType],
  overrides: UserFeatureOverrides,
  feature: auth::FeatureType,
) -> bool {
  match feature {
    auth::FeatureType::Admin => is_admin,
    auth::FeatureType::UnlimitedCopilot => overrides
      .unlimited_copilot
      .unwrap_or_else(|| defaults.contains(&auth::FeatureType::UnlimitedCopilot)),
    _ => defaults.contains(&feature),
  }
}

pub(super) async fn load_user_feature_overrides(
  state: &crate::state::ApiState,
  user_ids: &[uuid::Uuid],
) -> Result<HashMap<uuid::Uuid, UserFeatureOverrides>> {
  state
    .auth()
    .user_feature_overrides(user_ids, USER_FEATURE_UNLIMITED_COPILOT)
    .await
    .map(|overrides| {
      overrides
        .into_iter()
        .map(|(user_id, activated)| {
          (
            user_id,
            UserFeatureOverrides {
              unlimited_copilot: Some(activated),
            },
          )
        })
        .collect()
    })
    .map_err(crate::graphql::utils::map_gql_error)
}

pub async fn persist_user_feature_override(
  state: &crate::state::ApiState,
  user_id: uuid::Uuid,
  feature_name: &str,
  activated: bool,
) -> Result<()> {
  state
    .auth()
    .set_user_feature_override(user_id, feature_name, activated, "admin panel")
    .await
    .map_err(crate::graphql::utils::map_gql_error)
}

pub async fn list_users_with_feature_filter(
  state: &Arc<crate::state::ApiState>,
  keyword: Option<String>,
  features: Option<Vec<auth::FeatureType>>,
) -> Result<Vec<myoxus_domain::entities::User>> {
  let default_user_features = default_user_feature_set(state);
  let features = features.unwrap_or_default();
  if features.is_empty() {
    return state
      .admin()
      .list_users(0, 10_000, keyword)
      .await
      .map_err(|e| async_graphql::Error::new(e.to_string()));
  }

  let mut offset = 0_i64;
  let mut matched = Vec::new();
  loop {
    let batch = state
      .admin()
      .list_users(offset, 500, keyword.clone())
      .await
      .map_err(|e| async_graphql::Error::new(e.to_string()))?;
    if batch.is_empty() {
      break;
    }
    matched.extend(batch);
    offset += 500;
  }

  let user_ids = matched.iter().map(|user| user.id).collect::<Vec<_>>();
  let overrides_by_user = load_user_feature_overrides(state, &user_ids).await?;
  // Manager is a role-derived compatibility filter, independent of feature defaults.
  let needs_manager = features.contains(&auth::FeatureType::Manager);
  let managers = if needs_manager {
    state
      .auth()
      .user_feature_overrides(&user_ids, USER_FEATURE_MANAGER)
      .await
      .map_err(utils::map_gql_error)?
  } else {
    HashMap::new()
  };
  let features: Vec<_> = features
    .into_iter()
    .filter(|f| *f != auth::FeatureType::Manager)
    .collect();

  Ok(
    matched
      .into_iter()
      .filter(|user| {
        let overrides = overrides_by_user
          .get(&user.id)
          .copied()
          .unwrap_or_else(UserFeatureOverrides::default);
        (!needs_manager || managers.contains_key(&user.id))
          && user_matches_features(user.is_admin, &default_user_features, overrides, &features)
      })
      .collect(),
  )
}

pub(super) fn user_matches_features(
  is_admin: bool,
  default_features: &[auth::FeatureType],
  overrides: UserFeatureOverrides,
  required: &[auth::FeatureType],
) -> bool {
  required
    .iter()
    .all(|feature| has_effective_feature(is_admin, default_features, overrides, *feature))
}
