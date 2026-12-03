// SPDX-License-Identifier: AGPL-3.0-or-later
//! Admin user listing, search, creation, update, and feature-flag GraphQL resolvers.

use std::sync::Arc;

use async_graphql::{Context, ID, Result};
use chrono::{DateTime, Utc};
use tracing::{debug, instrument};
use uuid::Uuid;

use crate::state::ApiState;

use super::helpers::{ensure_admin, resolve_audit_actor};
use super::types::UserSearchResult;

pub(super) async fn users_list(
  ctx: &Context<'_>,
  filter: crate::graphql::ListUserInput,
) -> Result<Vec<crate::graphql::auth::UserType>> {
  let state = ctx
    .data::<Arc<crate::state::ApiState>>()
    .map_err(|_| "ApiState missing")?;
  ensure_admin(ctx).await?;
  let skip = i64::from(filter.skip.unwrap_or(0)).max(0) as usize;
  let take = i64::from(filter.first.unwrap_or(20)).clamp(1, 100) as usize;
  if filter.features.as_ref().is_some_and(|v| !v.is_empty()) {
    let users = crate::graphql::list_users_with_feature_filter(state, filter.keyword, filter.features).await?;
    return Ok(
      users
        .into_iter()
        .skip(skip)
        .take(take)
        .map(crate::graphql::auth::UserType::from)
        .collect(),
    );
  }
  let users = state
    .admin_users()
    .list(skip as i64, take as i64, filter.keyword)
    .await
    .map_err(|e| async_graphql::Error::new(e.to_string()))?;
  Ok(users.into_iter().map(crate::graphql::auth::UserType::from).collect())
}

#[instrument(skip(ctx))]
pub(super) async fn admin_search_users(
  ctx: &Context<'_>,
  query: String,
  features: Option<Vec<String>>,
  exclude_unit_id: Option<ID>,
  limit: Option<i32>,
) -> Result<Vec<UserSearchResult>> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  ensure_admin(ctx).await?;

  let take = limit.unwrap_or(20).clamp(1, 50) as i64;
  let feature_slice = features.as_deref();

  let mut rows = state
    .admin()
    .search_users(query.as_str(), feature_slice, take)
    .await
    .map_err(|e| async_graphql::Error::new(e.to_string()))?;

  if let Some(unit_id) = exclude_unit_id.as_ref() {
    let unit_uuid =
      uuid::Uuid::parse_str(unit_id.as_str()).map_err(|_| async_graphql::Error::new("invalid organization_unit id"))?;
    let members_repo = state
      .organization_unit_member_repo()
      .ok_or_else(|| async_graphql::Error::new("organization_unit_member repo not configured"))?;
    let members = members_repo
      .list_members(unit_uuid, None)
      .await
      .map_err(|e| async_graphql::Error::new(e.to_string()))?;
    let existing: std::collections::HashSet<uuid::Uuid> = members.into_iter().map(|member| member.user_id).collect();
    rows.retain(|row| !existing.contains(&row.id));
  }

  debug!(
    count = rows.len(),
    take,
    ?feature_slice,
    exclude_unit = ?exclude_unit_id,
    "adminSearchUsers: returning hits"
  );

  Ok(
    rows
      .into_iter()
      .map(|r| UserSearchResult {
        id: ID(r.id.to_string()),
        email: r.email,
        name: r.name,
        features: r.features,
        is_admin: r.is_admin,
        disabled: r.disabled,
      })
      .collect(),
  )
}

#[instrument(skip(ctx))]
pub(super) async fn user_last_login_at(ctx: &Context<'_>, user_id: ID) -> Result<Option<DateTime<Utc>>> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  ensure_admin(ctx).await?;
  let parsed_user_id =
    Uuid::parse_str(user_id.as_str()).map_err(|e| async_graphql::Error::new(format!("invalid userId: {e}")))?;
  let last_login = state
    .auth()
    .last_login_at(parsed_user_id)
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;

  debug!(
    %parsed_user_id,
    has_last_login = last_login.is_some(),
    "userLastLoginAt: resolved last login timestamp"
  );

  Ok(last_login)
}

pub(super) async fn create_user(
  ctx: &Context<'_>,
  input: crate::graphql::CreateUserInput,
) -> Result<crate::graphql::auth::UserType> {
  let state = ctx
    .data::<Arc<crate::state::ApiState>>()
    .map_err(|_| "ApiState missing")?;
  ensure_admin(ctx).await?;
  let actor = resolve_audit_actor(ctx).await;
  let user = state
    .admin_users()
    .create(
      &input.email,
      input.name.as_deref(),
      input.password.as_deref(),
      actor,
      "graphql",
    )
    .await
    .map_err(|error| match error {
      myoxus_application::admin::AdminUserCreationError::DuplicateEmail => {
        async_graphql::Error::new("email already used")
      }
      myoxus_application::admin::AdminUserCreationError::Auth(myoxus_application::auth::AuthError::InvalidEmail) => {
        async_graphql::Error::new("invalid email")
      }
      myoxus_application::admin::AdminUserCreationError::Auth(error) => crate::graphql::utils::map_gql_error(error),
      error => crate::graphql::utils::map_gql_error(myoxus_application::auth::AuthError::Storage(error.to_string())),
    })?;

  Ok(crate::graphql::auth::UserType::from(user))
}

pub(super) async fn update_user(
  ctx: &Context<'_>,
  id: String,
  input: crate::graphql::ManageUserInput,
) -> Result<crate::graphql::auth::UserType> {
  let state = ctx
    .data::<Arc<crate::state::ApiState>>()
    .map_err(|_| "ApiState missing")?;
  ensure_admin(ctx).await?;
  let user_id = uuid::Uuid::parse_str(&id).map_err(|_| async_graphql::Error::new("invalid user id"))?;
  let update = myoxus_application::auth::UpdateAuthUser {
    name: input.name.map(Some),
    email: input.email,
    avatar_url: None,
  };
  let actor = resolve_audit_actor(ctx).await;
  let user = state
    .admin_users()
    .update(user_id, update, actor, "graphql")
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;
  Ok(crate::graphql::auth::UserType::from(user))
}

pub(super) async fn update_user_features(
  ctx: &Context<'_>,
  id: String,
  features: Vec<crate::graphql::auth::FeatureType>,
) -> Result<Vec<crate::graphql::auth::FeatureType>> {
  let state = ctx
    .data::<Arc<crate::state::ApiState>>()
    .map_err(|_| "ApiState missing")?;
  ensure_admin(ctx).await?;
  let user_id = uuid::Uuid::parse_str(&id).map_err(|_| async_graphql::Error::new("invalid user id"))?;
  let user_exists = state
    .auth()
    .get_user_by_id(user_id)
    .await
    .map_err(crate::graphql::utils::map_gql_error)?
    .is_some();
  if !user_exists {
    return Err(async_graphql::Error::new("user not found"));
  }
  let wants_admin = features.contains(&crate::graphql::auth::FeatureType::Admin);
  state
    .admin_users()
    .set_admin(user_id, wants_admin, resolve_audit_actor(ctx).await, "graphql-features")
    .await
    .map_err(|e| async_graphql::Error::new(e.to_string()))?;
  let wants_unlimited_copilot = features.contains(&crate::graphql::auth::FeatureType::UnlimitedCopilot);
  crate::graphql::persist_user_feature_override(
    state,
    user_id,
    crate::graphql::USER_FEATURE_UNLIMITED_COPILOT,
    wants_unlimited_copilot,
  )
  .await?;
  state.invalidate_user_feature_cache_l2(user_id).await;
  tracing::info!(cache_name = "user_features", reason = "updateUserFeatures", %user_id, "cache invalidated (L1+L2+PubSub)");
  // P113-AUDIT: record feature.updateUser event
  {
    use myoxus_domain::audit::{AuditCategory, AuditEvent, AuditTarget};
    let actor = resolve_audit_actor(ctx).await;
    let feature_names: Vec<String> = features.iter().map(|f| format!("{f:?}")).collect();
    state
      .audit_recorder()
      .record(AuditEvent::mutation(
        "feature.updateUser",
        AuditCategory::Feature,
        Some(AuditTarget::entity("user", user_id, None)),
        actor,
        None,
        Some(serde_json::json!({ "userId": user_id.to_string(), "features": feature_names })),
      ))
      .await;
  }
  Ok(features)
}
