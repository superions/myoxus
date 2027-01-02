// SPDX-License-Identifier: AGPL-3.0-or-later
//! Admin user listing, search, creation, update, and feature-flag GraphQL resolvers.

use std::sync::Arc;

use async_graphql::{Context, ID, Result};
use chrono::{DateTime, Utc};
use tracing::{debug, instrument};
use uuid::Uuid;

use crate::state::ApiState;

use super::helpers::{ensure_admin, resolve_audit_actor};
use super::saml::{AdminSamlDiagnosticResult, AdminSamlMetadataImportResult};
use super::scim::{AdminScimToken, AdminScimTokenSecret};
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

// Merged into `AdminRoot` via `MergedObject`.
#[derive(Default)]
pub(super) struct AdminUsersRoot;

#[async_graphql::Object]
impl AdminUsersRoot {
  /// List users with rich filter (replaces flat-root `users` admin version).
  #[graphql(name = "users")]
  async fn users_list(
    &self,
    ctx: &Context<'_>,
    filter: crate::graphql::ListUserInput,
  ) -> Result<Vec<crate::graphql::auth::UserType>> {
    self::users_list(ctx, filter).await
  }

  /// Count users matching filter (replaces flat-root `usersCount` admin version).
  #[graphql(name = "usersCount")]
  async fn users_count_filter(&self, ctx: &Context<'_>, filter: crate::graphql::ListUserInput) -> Result<i64> {
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| "ApiState missing")?;
    super::helpers::ensure_admin(ctx).await?;
    if let Some(features) = filter.features
      && !features.is_empty()
    {
      let users = crate::graphql::list_users_with_feature_filter(state, filter.keyword, Some(features)).await?;
      return Ok(users.len() as i64);
    }
    state
      .admin_users()
      .count(filter.keyword)
      .await
      .map_err(|e| async_graphql::Error::new(e.to_string()))
  }

  /// Find a user by email (replaces flat-root `userByEmail`).
  #[graphql(name = "userByEmail")]
  async fn user_by_email(&self, ctx: &Context<'_>, email: String) -> Result<Option<crate::graphql::auth::UserType>> {
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| "ApiState missing")?;
    let snapshot = crate::graphql::ensure_admin_snapshot_fn(ctx, state).await?;
    let user = state
      .admin_users()
      .get_by_email_for_requester(&email, snapshot.user.id)
      .await
      .map_err(crate::graphql::utils::map_gql_error)?;
    Ok(user.map(crate::graphql::auth::UserType::from))
  }

  /// Find a user by ID (replaces flat-root `userById`).
  #[graphql(name = "userById")]
  async fn user_by_id(&self, ctx: &Context<'_>, id: String) -> Result<crate::graphql::auth::UserType> {
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| "ApiState missing")?;
    super::helpers::ensure_admin(ctx).await?;
    let user_id = uuid::Uuid::parse_str(&id).map_err(|_| async_graphql::Error::new("invalid user id"))?;
    let user = state
      .admin_users()
      .get_by_id(user_id)
      .await
      .map_err(crate::graphql::utils::map_gql_error)?
      .ok_or_else(|| async_graphql::Error::new("user not found"))?;
    Ok(crate::graphql::auth::UserType::from(user))
  }

  /// Search users by email or name (substring, case-insensitive).
  ///
  /// Powers the admin user-picker (`P-AR-0-S02`). When `features` is set
  /// to a non-empty list, only users that have ALL of the listed
  /// user-features active are returned. `excludeUnitId` removes existing
  /// members of that OU before returning the list, so admin pickers cannot
  /// offer duplicate assignments. `limit` is clamped to `[1, 50]` (default 20).
  ///
  /// Returns `id`, `email`, `name`, `features`, `isAdmin`, `disabled`.
  #[graphql(name = "adminSearchUsers")]
  async fn admin_search_users(
    &self,
    ctx: &Context<'_>,
    query: String,
    features: Option<Vec<String>>,
    exclude_unit_id: Option<ID>,
    limit: Option<i32>,
  ) -> Result<Vec<UserSearchResult>> {
    self::admin_search_users(ctx, query, features, exclude_unit_id, limit).await
  }

  /// Last known login timestamp for one user, derived from the auth session
  /// table. This intentionally stays read-only and admin-scoped because the
  /// Organization members tab only needs stale-login diagnostics.
  #[graphql(name = "userLastLoginAt")]
  async fn user_last_login_at(&self, ctx: &Context<'_>, user_id: ID) -> Result<Option<DateTime<Utc>>> {
    self::user_last_login_at(ctx, user_id).await
  }

  /// Set/unset admin privilege for a user.
  #[instrument(skip(self, ctx))]
  async fn set_user_admin(&self, ctx: &Context<'_>, user_id: ID, is_admin: bool) -> Result<bool> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    super::helpers::ensure_admin(ctx).await?;
    let user_uuid = Uuid::parse_str(user_id.as_str()).map_err(|_| "Invalid user ID")?;
    state
      .admin_users()
      .set_admin(user_uuid, is_admin, resolve_audit_actor(ctx).await, "graphql")
      .await
      .map_err(crate::graphql::utils::map_gql_error)?;
    Ok(true)
  }

  /// Create a user (replaces flat-root `createUser`).
  #[graphql(name = "createUser")]
  async fn create_user(
    &self,
    ctx: &Context<'_>,
    input: crate::graphql::CreateUserInput,
  ) -> Result<crate::graphql::auth::UserType> {
    self::create_user(ctx, input).await
  }

  /// Update a user (replaces flat-root `updateUser`).
  #[graphql(name = "updateUser")]
  async fn update_user(
    &self,
    ctx: &Context<'_>,
    id: String,
    input: crate::graphql::ManageUserInput,
  ) -> Result<crate::graphql::auth::UserType> {
    self::update_user(ctx, id, input).await
  }

  /// Delete a user (replaces flat-root `deleteUser`).
  #[graphql(name = "deleteUser")]
  #[instrument(skip(self, ctx))]
  async fn delete_user(&self, ctx: &Context<'_>, id: String) -> Result<crate::graphql::auth::DeleteAccount> {
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| "ApiState missing")?;
    super::helpers::ensure_admin(ctx).await?;
    let user_id = uuid::Uuid::parse_str(&id).map_err(|_| async_graphql::Error::new("invalid user id"))?;
    state
      .admin_users()
      .delete(user_id, resolve_audit_actor(ctx).await, "graphql")
      .await
      .map_err(crate::graphql::utils::map_gql_error)?;
    Ok(crate::graphql::auth::DeleteAccount { success: true })
  }

  /// Ban a user (replaces flat-root `banUser`).
  ///
  /// Delegates to the atomic auth suspension use-case; the resolver never
  /// composes user/session/API-key writes itself.
  #[graphql(name = "banUser")]
  #[instrument(skip(self, ctx))]
  async fn ban_user(&self, ctx: &Context<'_>, id: String) -> Result<crate::graphql::auth::UserType> {
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| "ApiState missing")?;
    super::helpers::ensure_admin(ctx).await?;
    let user_id = uuid::Uuid::parse_str(&id).map_err(|_| async_graphql::Error::new("invalid user id"))?;
    let actor = resolve_audit_actor(ctx).await;
    let user = state
      .admin_users()
      .suspend(user_id, actor, "graphql")
      .await
      .map_err(crate::graphql::utils::map_gql_error)?;
    Ok(crate::graphql::auth::UserType::from(user))
  }

  /// Enable a user (replaces flat-root `enableUser`).
  ///
  /// The shared owner changes status without restoring revoked credentials.
  #[graphql(name = "enableUser")]
  #[instrument(skip(self, ctx))]
  async fn enable_user(&self, ctx: &Context<'_>, id: String) -> Result<crate::graphql::auth::UserType> {
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| "ApiState missing")?;
    super::helpers::ensure_admin(ctx).await?;
    let user_id = uuid::Uuid::parse_str(&id).map_err(|_| async_graphql::Error::new("invalid user id"))?;
    let actor = resolve_audit_actor(ctx).await;
    let user = state
      .admin_users()
      .enable(user_id, actor, "graphql")
      .await
      .map_err(crate::graphql::utils::map_gql_error)?;
    Ok(crate::graphql::auth::UserType::from(user))
  }

  /// Import multiple users (replaces flat-root `importUsers`).
  #[graphql(name = "importUsers")]
  async fn import_users(
    &self,
    ctx: &Context<'_>,
    input: crate::graphql::ImportUsersInput,
  ) -> Result<Vec<crate::graphql::UserImportResultType>> {
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| "ApiState missing")?;
    super::helpers::ensure_admin(ctx).await?;
    crate::graphql::perform_import_users(state, input).await
  }

  /// Update user features/roles (replaces flat-root `updateUserFeatures`).
  #[graphql(name = "updateUserFeatures")]
  async fn update_user_features(
    &self,
    ctx: &Context<'_>,
    id: String,
    features: Vec<crate::graphql::auth::FeatureType>,
  ) -> Result<Vec<crate::graphql::auth::FeatureType>> {
    self::update_user_features(ctx, id, features).await
  }

  /// Create a change-password URL for a user (replaces flat-root `createChangePasswordUrl`).
  #[graphql(name = "createChangePasswordUrl")]
  async fn create_change_password_url(
    &self,
    ctx: &Context<'_>,
    callback_url: Option<String>,
    user_id: String,
  ) -> Result<String> {
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| "ApiState missing")?;
    super::helpers::ensure_admin(ctx).await?;
    let user_uuid = uuid::Uuid::parse_str(&user_id).map_err(|_| async_graphql::Error::new("invalid user id"))?;
    let server_origin = state.effective_config().await.server_origin();
    let actor = resolve_audit_actor(ctx).await;
    state
      .admin_users()
      .reset_link(user_uuid, &server_origin, callback_url.as_deref(), actor, "graphql")
      .await
      .map(|link| link.url)
      .map_err(crate::graphql::utils::map_gql_error)
  }

  /// Import SAML 2.0 IdP metadata from an uploaded XML document or HTTPS metadata URL.
  #[graphql(name = "importSamlIdpMetadata")]
  async fn import_saml_idp_metadata(
    &self,
    ctx: &Context<'_>,
    xml: Option<String>,
    url: Option<String>,
  ) -> Result<AdminSamlMetadataImportResult> {
    super::saml::import_saml_idp_metadata(ctx, xml, url).await
  }

  /// Run non-mutating SAML 2.0 SP diagnostics (config, certificates, SP keypair, metadata URL, OU mappings).
  #[graphql(name = "testSamlProvider")]
  async fn test_saml_provider(
    &self,
    ctx: &Context<'_>,
    config: Option<serde_json::Value>,
  ) -> Result<AdminSamlDiagnosticResult> {
    super::saml::test_saml_provider(ctx, config).await
  }

  /// List SCIM 2.0 bearer tokens (redacted metadata only; raw secrets are never returned).
  #[graphql(name = "scimTokens")]
  async fn scim_tokens(&self, ctx: &Context<'_>) -> Result<Vec<AdminScimToken>> {
    super::scim::list_scim_tokens(ctx).await
  }

  /// Create a new hashed SCIM 2.0 bearer token; plaintext secret is returned strictly once.
  #[graphql(name = "createScimToken")]
  async fn create_scim_token(&self, ctx: &Context<'_>, label: String) -> Result<AdminScimTokenSecret> {
    super::scim::create_scim_token(ctx, label).await
  }

  /// Rotate an existing SCIM 2.0 bearer token, revoking the previous secret and issuing a replacement.
  #[graphql(name = "rotateScimToken")]
  async fn rotate_scim_token(&self, ctx: &Context<'_>, id: ID) -> Result<AdminScimTokenSecret> {
    super::scim::rotate_scim_token(ctx, id).await
  }

  /// Revoke an active SCIM 2.0 bearer token immediately.
  #[graphql(name = "revokeScimToken")]
  async fn revoke_scim_token(&self, ctx: &Context<'_>, id: ID) -> Result<AdminScimToken> {
    super::scim::revoke_scim_token(ctx, id).await
  }
}
