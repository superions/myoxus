// SPDX-License-Identifier: AGPL-3.0-or-later
//! Admin Git token rotation, server info, and queue job inspection GraphQL resolvers.

use std::sync::Arc;

use async_graphql::{Context, Result};
use tracing::instrument;
use uuid::Uuid;

use crate::state::ApiState;

use super::helpers::ensure_admin;
use super::types::{AdminQueueJobsType, AdminServerInfoType};

pub(super) async fn git_token_rotation_providers(
  ctx: &Context<'_>,
) -> Result<Vec<crate::graphql::git_sync::GitTokenRotationProviderType>> {
  ensure_admin(ctx).await?;
  let state = ctx
    .data::<Arc<crate::state::ApiState>>()
    .map_err(|_| "ApiState missing")?;
  let service = state
    .git_token_rotation_service()
    .ok_or_else(|| async_graphql::Error::new("Git token rotation is not configured"))?;
  Ok(
    service
      .available_providers()
      .into_iter()
      .map(crate::graphql::git_sync::map_token_rotation_provider)
      .collect(),
  )
}

pub(super) async fn git_token_rotation_status(
  ctx: &Context<'_>,
  profile_id: String,
) -> Result<Option<crate::graphql::git_sync::GitTokenRotationStatusType>> {
  ensure_admin(ctx).await?;
  let state = ctx
    .data::<Arc<crate::state::ApiState>>()
    .map_err(|_| "ApiState missing")?;
  let profile_id = Uuid::parse_str(&profile_id).map_err(|_| async_graphql::Error::new("invalid profileId"))?;
  let service = state
    .git_token_rotation_service()
    .ok_or_else(|| async_graphql::Error::new("Git token rotation is not configured"))?;
  service
    .status(profile_id)
    .await
    .map(|status| status.map(crate::graphql::git_sync::map_token_rotation_status))
    .map_err(crate::graphql::git_sync::map_token_rotation_error)
}

pub(super) async fn configure_git_token_rotation(
  ctx: &Context<'_>,
  input: crate::graphql::git_sync::ConfigureGitTokenRotationInput,
) -> Result<crate::graphql::git_sync::GitTokenRotationStatusType> {
  ensure_admin(ctx).await?;
  let state = ctx
    .data::<Arc<crate::state::ApiState>>()
    .map_err(|_| "ApiState missing")?;
  let profile_id = Uuid::parse_str(&input.profile_id).map_err(|_| async_graphql::Error::new("invalid profileId"))?;
  let renew_before_days = u16::try_from(input.renew_before_days)
    .map_err(|_| async_graphql::Error::new("renewBeforeDays is outside the supported range"))?;
  let requested_lifetime_days = u16::try_from(input.requested_lifetime_days)
    .map_err(|_| async_graphql::Error::new("requestedLifetimeDays is outside the supported range"))?;
  let service = state
    .git_token_rotation_service()
    .ok_or_else(|| async_graphql::Error::new("Git token rotation is not configured"))?;
  service
    .configure(
      profile_id,
      myoxus_application::git_sync::GitTokenRotationConfiguration {
        provider: crate::graphql::git_sync::map_token_rotation_provider_to_application(input.provider),
        enabled: input.enabled,
        renew_before_days,
        requested_lifetime_days,
      },
    )
    .await
    .map(crate::graphql::git_sync::map_token_rotation_status)
    .map_err(crate::graphql::git_sync::map_token_rotation_error)
}

pub(super) async fn run_git_token_rotation_now(
  ctx: &Context<'_>,
  profile_id: String,
) -> Result<crate::graphql::git_sync::GitTokenRotationStatusType> {
  ensure_admin(ctx).await?;
  let state = ctx
    .data::<Arc<crate::state::ApiState>>()
    .map_err(|_| "ApiState missing")?;
  let profile_id = Uuid::parse_str(&profile_id).map_err(|_| async_graphql::Error::new("invalid profileId"))?;
  let service = state
    .git_token_rotation_service()
    .ok_or_else(|| async_graphql::Error::new("Git token rotation is not configured"))?;
  service
    .rotate(profile_id, chrono::Utc::now(), true)
    .await
    .map_err(crate::graphql::git_sync::map_token_rotation_error)?
    .map(crate::graphql::git_sync::map_token_rotation_status)
    .ok_or_else(|| {
      async_graphql::Error::new(
        "Git token rotation is not eligible (not configured, disabled, already attempted today, or requires manual intervention)",
      )
    })
}

#[instrument(skip(ctx), level = "debug")]
pub(super) async fn server_info(ctx: &Context<'_>) -> Result<AdminServerInfoType> {
  // Re-use the caching logic from the public server_config resolver.
  let base = crate::graphql::auth::QueryRoot.server_config(ctx).await?;
  // Extract admin fields from base before move
  let available_upgrade = base.available_upgrade.clone();
  let available_user_features = base.available_user_features.clone();
  let available_workspace_features = base.available_workspace_features.clone();
  Ok(AdminServerInfoType {
    base,
    available_upgrade,
    available_user_features,
    available_workspace_features,
  })
}

#[instrument(skip(ctx), level = "debug")]
pub(super) async fn queue_jobs(
  ctx: &Context<'_>,
  queue_name: String,
  status: String,
  cursor: i32,
  limit: i32,
) -> Result<AdminQueueJobsType> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  ensure_admin(ctx).await?;
  crate::admin_queue::queue_jobs(
    state.as_ref(),
    &queue_name,
    &status,
    i64::from(cursor),
    i64::from(limit),
  )
  .await
  .map(Into::into)
  .map_err(async_graphql::Error::new)
}
