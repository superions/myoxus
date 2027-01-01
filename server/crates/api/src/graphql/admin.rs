//! GraphQL resolvers for admin-only workspace and user management.
//!
//! Exposes [`AdminRoot`] as a sub-root resolver nested under the main query
//! and mutation roots (accessed via `{ admin { ... } }`). Operations include
//! listing/creating/deleting workspaces and users, changing user roles, and
//! toggling feature flags — all gated behind an `is_admin` check on the
//! session user.
//!
//! Template registry operations, previously exposed through a separate
//! `templateRegistry { ... }` sub-root, are also unified under `admin { ... }`.

use async_graphql::{Context, ID, Object, Result, Upload};
use chrono::{DateTime, Utc};
use std::sync::Arc;
use tracing::{debug, info, instrument};
use uuid::Uuid;

use crate::config::OAuthCustomProviderConfig;
use crate::graphql::workspace_types::AdminWorkspaceType;
use crate::state::ApiState;

mod doc_metadata;
mod helpers;
mod logging;
mod organization;
mod queues_metrics;
mod saml;
mod scim;
mod shared_links;
mod storage_gc;
mod templates;
mod types;
mod users;
mod workspaces;

#[cfg(test)]
mod tests;

pub(crate) use helpers::resolve_audit_actor;
use helpers::*;
pub use saml::*;
pub use scim::*;
pub use storage_gc::*;
pub use types::*;

// ─── Admin Root ───────────────────────────────────────────────────────────────

/// Sub-root resolver for admin-only GraphQL queries and mutations.
///
/// All methods check [`AdminRoot::ensure_admin`] before executing.
/// The resolver is accessible via `{ admin { ... } }` on the main root.
pub struct AdminRoot;

#[Object]
impl AdminRoot {
  #[graphql(name = "gitTokenRotationProviders")]
  async fn git_token_rotation_providers(
    &self,
    ctx: &Context<'_>,
  ) -> Result<Vec<crate::graphql::git_sync::GitTokenRotationProviderType>> {
    queues_metrics::git_token_rotation_providers(ctx).await
  }

  #[graphql(name = "gitTokenRotationStatus")]
  async fn git_token_rotation_status(
    &self,
    ctx: &Context<'_>,
    profile_id: String,
  ) -> Result<Option<crate::graphql::git_sync::GitTokenRotationStatusType>> {
    queues_metrics::git_token_rotation_status(ctx, profile_id).await
  }

  #[graphql(name = "configureGitTokenRotation")]
  async fn configure_git_token_rotation(
    &self,
    ctx: &Context<'_>,
    input: crate::graphql::git_sync::ConfigureGitTokenRotationInput,
  ) -> Result<crate::graphql::git_sync::GitTokenRotationStatusType> {
    queues_metrics::configure_git_token_rotation(ctx, input).await
  }

  #[graphql(name = "runGitTokenRotationNow")]
  async fn run_git_token_rotation_now(
    &self,
    ctx: &Context<'_>,
    profile_id: String,
  ) -> Result<crate::graphql::git_sync::GitTokenRotationStatusType> {
    queues_metrics::run_git_token_rotation_now(ctx, profile_id).await
  }

  // ── Workspace queries (compat/rich) ────────────────────────────────────────

  /// List workspaces with full admin metadata (replaces flat-root `adminWorkspaces`).
  #[graphql(name = "adminWorkspaces")]
  async fn admin_workspaces(
    &self,
    ctx: &Context<'_>,
    filter: crate::graphql::workspace_types::ListWorkspaceInput,
  ) -> Result<Vec<AdminWorkspaceType>> {
    workspaces::admin_workspaces(ctx, filter).await
  }

  /// Count workspaces matching filter (replaces flat-root `adminWorkspacesCount`).
  #[graphql(name = "adminWorkspacesCount")]
  async fn admin_workspaces_count(
    &self,
    ctx: &Context<'_>,
    filter: crate::graphql::workspace_types::ListWorkspaceInput,
  ) -> Result<i64> {
    workspaces::admin_workspaces_count(ctx, filter).await
  }

  /// Get a single workspace by ID with full admin metadata (replaces flat-root `adminWorkspace`).
  #[graphql(name = "adminWorkspace")]
  async fn admin_workspace(&self, ctx: &Context<'_>, id: String) -> Result<Option<AdminWorkspaceType>> {
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| "ApiState missing")?;
    self.ensure_admin(ctx).await?;
    let workspace_id = uuid::Uuid::parse_str(&id).map_err(|_| async_graphql::Error::new("invalid workspace id"))?;
    let Some(ws) = state
      .admin()
      .get_workspace(workspace_id)
      .await
      .map_err(|e| async_graphql::Error::new(e.to_string()))?
    else {
      return Ok(None);
    };
    Ok(Some(crate::graphql::build_admin_workspace_compat(state, ws).await?))
  }

  /// List orphaned workspaces (owner deleted) (replaces flat-root `orphanedWorkspaces`).
  #[graphql(name = "orphanedWorkspaces")]
  async fn orphaned_workspaces(
    &self,
    ctx: &Context<'_>,
    skip: Option<i32>,
    take: Option<i32>,
  ) -> Result<Vec<AdminWorkspaceType>> {
    workspaces::orphaned_workspaces(ctx, skip, take).await
  }

  /// Count orphaned workspaces (replaces flat-root `orphanedWorkspacesCount`).
  #[graphql(name = "orphanedWorkspacesCount")]
  async fn orphaned_workspaces_count(&self, ctx: &Context<'_>) -> Result<i32> {
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| "ApiState missing")?;
    self.ensure_admin(ctx).await?;
    let count = state
      .workspace()
      .count_orphaned()
      .await
      .map_err(crate::graphql::utils::map_gql_error)?;
    Ok(count as i32)
  }

  /// List all shared/published docs (replaces flat-root `adminAllSharedLinks`).
  #[graphql(name = "adminAllSharedLinks")]
  async fn admin_all_shared_links(
    &self,
    ctx: &Context<'_>,
    pagination: crate::graphql::auth::PaginationInputType,
    filter: Option<crate::graphql::AdminAllSharedLinksFilterInput>,
  ) -> Result<crate::graphql::PaginatedAdminAllSharedLinkType> {
    shared_links::admin_all_shared_links(ctx, pagination, filter).await
  }

  /// List users with rich filter (replaces flat-root `users` admin version).
  #[graphql(name = "users")]
  async fn users_list(
    &self,
    ctx: &Context<'_>,
    filter: crate::graphql::ListUserInput,
  ) -> Result<Vec<crate::graphql::auth::UserType>> {
    users::users_list(ctx, filter).await
  }

  /// Count users matching filter (replaces flat-root `usersCount` admin version).
  #[graphql(name = "usersCount")]
  async fn users_count_filter(&self, ctx: &Context<'_>, filter: crate::graphql::ListUserInput) -> Result<i64> {
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| "ApiState missing")?;
    self.ensure_admin(ctx).await?;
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
    self.ensure_admin(ctx).await?;
    let user_id = uuid::Uuid::parse_str(&id).map_err(|_| async_graphql::Error::new("invalid user id"))?;
    let user = state
      .admin_users()
      .get_by_id(user_id)
      .await
      .map_err(crate::graphql::utils::map_gql_error)?
      .ok_or_else(|| async_graphql::Error::new("user not found"))?;
    Ok(crate::graphql::auth::UserType::from(user))
  }

  // ── Config queries ────────────────────────────────────────────────────────

  /// Admin config schema (replaces flat-root `adminConfigSchema`).
  #[graphql(name = "adminConfigSchema")]
  async fn admin_config_schema(
    &self,
    ctx: &Context<'_>,
  ) -> Result<crate::graphql::admin_config::AdminConfigSnapshotType> {
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| "ApiState missing")?;
    self.ensure_admin(ctx).await?;
    // Schema defaults must remain independent from runtime database overlays.
    // A partial or pre-upgrade values response can therefore recover a newly
    // introduced field from the startup-owned descriptor projection, while
    // `adminConfigValues` continues to carry the current effective DB value.
    let config = crate::graphql::config::typed_app_config_json(state);
    crate::graphql::admin_config::attach_effective_config_fields(
      state,
      crate::graphql::admin_config::build_admin_config_schema_snapshot(&config),
    )
    .await
  }

  /// Admin config values (replaces flat-root `adminConfigValues`).
  #[graphql(name = "adminConfigValues")]
  async fn admin_config_values(
    &self,
    ctx: &Context<'_>,
  ) -> Result<crate::graphql::admin_config::AdminConfigSnapshotType> {
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| "ApiState missing")?;
    self.ensure_admin(ctx).await?;
    // The shared app-config cache also serves sparse effective-config
    // projections and therefore cannot represent this complete Admin
    // contract. Always compose startup values with canonical DB overrides at
    // this boundary so stale or partial cache entries cannot become fake
    // modules and disable the entire settings surface.
    let config = crate::graphql::admin_config::load_admin_config_json(state).await?;
    let snapshot = crate::graphql::admin_config::build_admin_config_values_snapshot(&config);
    crate::graphql::admin_config::attach_effective_config_fields(state, snapshot).await
  }

  /// Read the saved effective directory only. No draft URL/credential inputs,
  /// provider side effects, membership mutation or login dependency.
  #[tracing::instrument(skip_all)]
  async fn oidc_group_directory(&self, ctx: &Context<'_>) -> Result<AdminOidcGroupDirectory> {
    organization::oidc_group_directory(ctx).await
  }

  /// Inspect current CA file bytes and the separately loaded startup snapshot.
  async fn admin_ca_bundle_status(&self, ctx: &Context<'_>) -> Result<super::admin_config::AdminCaBundleStatus> {
    self.ensure_admin(ctx).await?;
    let state = ctx.data::<Arc<ApiState>>()?;
    super::admin_config::ca_bundle_status(state).await
  }

  /// Validate and atomically apply additional trust. This never reloads running transports.
  async fn admin_apply_ca_bundle(
    &self,
    ctx: &Context<'_>,
    file: Upload,
  ) -> Result<super::admin_config::AdminCaBundleStatus> {
    organization::admin_apply_ca_bundle(ctx, file).await
  }

  async fn admin_restore_ca_bundle(&self, ctx: &Context<'_>) -> Result<super::admin_config::AdminCaBundleStatus> {
    self.ensure_admin(ctx).await?;
    let state = ctx.data::<Arc<ApiState>>()?;
    super::admin_config::manage_ca_bundle(
      ctx,
      state,
      myoxus_infrastructure::tls::bundle_management::BundleAction::Restore,
      "config.tls.ca.restore",
    )
    .await
  }

  async fn admin_remove_ca_bundle(&self, ctx: &Context<'_>) -> Result<super::admin_config::AdminCaBundleStatus> {
    self.ensure_admin(ctx).await?;
    let state = ctx.data::<Arc<ApiState>>()?;
    super::admin_config::manage_ca_bundle(
      ctx,
      state,
      myoxus_infrastructure::tls::bundle_management::BundleAction::Remove,
      "config.tls.ca.remove",
    )
    .await
  }

  /// Server-owned theme/font/branding catalog. Admin-only.
  #[graphql(name = "themeCatalog")]
  async fn theme_catalog(&self, ctx: &Context<'_>) -> Result<crate::graphql::branding::ThemeCatalogType> {
    crate::graphql::branding::BrandingAdminQueryRoot
      .theme_catalog(ctx)
      .await
  }

  /// Effective theme profile for global scope or a workspace override.
  /// Admin-only.
  #[graphql(name = "effectiveThemeProfile")]
  async fn effective_theme_profile(
    &self,
    ctx: &Context<'_>,
    workspace_id: Option<ID>,
  ) -> Result<crate::graphql::branding::ThemeProfileType> {
    crate::graphql::branding::BrandingAdminQueryRoot
      .effective_theme_profile(ctx, workspace_id)
      .await
  }

  /// Global app/server brand assets for shell, auth, setup and favicon usage.
  /// Admin-only authoring surface; public runtime projection is exposed
  /// separately so unauthenticated shells do not depend on AdminRoot.
  #[graphql(name = "appServerBranding")]
  async fn app_server_branding(&self, ctx: &Context<'_>) -> Result<crate::graphql::branding::AppServerBrandingType> {
    crate::graphql::branding::BrandingAdminQueryRoot
      .app_server_branding(ctx)
      .await
  }

  /// Global organisation identity. This is intentionally not workspace
  /// overrideable; document branding may consume it but must not redefine it.
  #[graphql(name = "organizationIdentity")]
  async fn organization_identity(
    &self,
    ctx: &Context<'_>,
  ) -> Result<crate::graphql::branding::OrganizationIdentityType> {
    crate::graphql::branding::BrandingAdminQueryRoot
      .organization_identity(ctx)
      .await
  }

  /// Set the global or workspace-specific effective theme.
  /// Admin-only and backed by `theme_profiles`, not `app_configs`.
  #[graphql(name = "setThemeProfile")]
  async fn set_theme_profile(
    &self,
    ctx: &Context<'_>,
    input: crate::graphql::branding::SetThemeProfileInput,
  ) -> Result<crate::graphql::branding::ThemeProfileType> {
    crate::graphql::branding::BrandingAdminMutationRoot
      .set_theme_profile(ctx, input)
      .await
  }

  /// Update typography styles through the typed Theme DB model.
  /// Admin-only and clone-on-write for locked system presets.
  #[graphql(name = "setTypographyStyles")]
  async fn set_typography_styles(
    &self,
    ctx: &Context<'_>,
    input: crate::graphql::branding::SetTypographyStylesInput,
  ) -> Result<crate::graphql::branding::ThemeProfileType> {
    crate::graphql::branding::BrandingAdminMutationRoot
      .set_typography_styles(ctx, input)
      .await
  }

  /// Update color schema values through the typed Theme DB model.
  /// Admin-only and clone-on-write for locked system presets.
  #[graphql(name = "setColorSchemaValues")]
  async fn set_color_schema_values(
    &self,
    ctx: &Context<'_>,
    input: crate::graphql::branding::SetColorSchemaValuesInput,
  ) -> Result<crate::graphql::branding::ThemeProfileType> {
    crate::graphql::branding::BrandingAdminMutationRoot
      .set_color_schema_values(ctx, input)
      .await
  }

  /// Remove the workspace-specific theme profile so the workspace inherits
  /// the current global profile again. Admin-only.
  #[graphql(name = "resetWorkspaceThemeProfile")]
  async fn reset_workspace_theme_profile(
    &self,
    ctx: &Context<'_>,
    input: crate::graphql::branding::ResetWorkspaceThemeProfileInput,
  ) -> Result<crate::graphql::branding::ThemeProfileType> {
    crate::graphql::branding::BrandingAdminMutationRoot
      .reset_workspace_theme_profile(ctx, input)
      .await
  }

  /// Update global organisation identity. This is not workspace-overridable
  /// and does not own the product/server display name.
  #[graphql(name = "updateOrganizationIdentity")]
  async fn update_organization_identity(
    &self,
    ctx: &Context<'_>,
    input: crate::graphql::branding::UpdateOrganizationIdentityInput,
  ) -> Result<crate::graphql::branding::OrganizationIdentityType> {
    crate::graphql::branding::BrandingAdminMutationRoot
      .update_organization_identity(ctx, input)
      .await
  }

  /// Update global app/server brand asset references. Binary upload remains
  /// the REST transport; this mutation only selects already-persisted assets.
  #[graphql(name = "updateAppServerBranding")]
  async fn update_app_server_branding(
    &self,
    ctx: &Context<'_>,
    input: crate::graphql::branding::UpdateAppServerBrandingInput,
  ) -> Result<crate::graphql::branding::AppServerBrandingType> {
    crate::graphql::branding::BrandingAdminMutationRoot
      .update_app_server_branding(ctx, input)
      .await
  }

  /// Validate config updates (replaces flat-root `validateAppConfig`).
  #[graphql(name = "validateAppConfig")]
  async fn validate_app_config(
    &self,
    ctx: &Context<'_>,
    updates: Vec<crate::graphql::UpdateAppConfigInput>,
  ) -> Result<Vec<crate::graphql::AppConfigValidateResultType>> {
    let _state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| "ApiState missing")?;
    self.ensure_admin(ctx).await?;
    Ok(
      updates
        .into_iter()
        .map(crate::graphql::config::validate_update)
        .collect(),
    )
  }

  /// Cache tuning status (replaces flat-root `adminCacheTuningStatus`).
  #[graphql(name = "adminCacheTuningStatus")]
  async fn admin_cache_tuning_status(&self, ctx: &Context<'_>) -> Result<Vec<crate::graphql::CacheTuningStatusType>> {
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| "ApiState missing")?;
    self.ensure_admin(ctx).await?;
    crate::graphql::resolve_admin_cache_tuning_status(state).await
  }

  /// Cache tuning history (replaces flat-root `adminCacheTuningHistory`).
  #[graphql(name = "adminCacheTuningHistory")]
  async fn admin_cache_tuning_history(
    &self,
    ctx: &Context<'_>,
    cache_name: String,
    hours: Option<i32>,
  ) -> Result<Vec<crate::graphql::CacheTuningHistoryPoint>> {
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| "ApiState missing")?;
    self.ensure_admin(ctx).await?;
    crate::graphql::resolve_admin_cache_tuning_history(state, cache_name, hours).await
  }

  // ── Logging queries ───────────────────────────────────────────────────────

  /// Admin logging config (replaces flat-root `loggingConfig`).
  #[graphql(name = "loggingConfig")]
  async fn logging_config(&self, ctx: &Context<'_>) -> Result<crate::graphql::GqlLoggingConfig> {
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| "ApiState missing")?;
    self.ensure_admin(ctx).await?;
    crate::graphql::resolve_logging_config(state).await
  }

  // ── Storage quota ─────────────────────────────────────────────────────────

  /// Storage quota config (replaces flat-root `storageQuotaConfig`).
  #[graphql(name = "storageQuotaConfig")]
  async fn storage_quota_config(
    &self,
    ctx: &Context<'_>,
  ) -> Result<crate::graphql::workspace_types::StorageQuotaConfigType> {
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| "ApiState missing")?;
    self.ensure_admin(ctx).await?;
    Ok(crate::graphql::workspace_types::StorageQuotaConfigType {
      default_workspace_quota_mb: state.config.storage.default_workspace_quota_mb as i32,
    })
  }

  // ── Workspace quota details ───────────────────────────────────────────────

  /// Full quota breakdown for a single workspace (admin inspector).
  ///
  /// Returns the raw values at every level of the 4-level priority hierarchy
  /// alongside the resolved effective quota and current usage.  Returns `null`
  /// if the workspace does not exist or the DB is unavailable.
  #[graphql(name = "adminWorkspaceQuotaDetails")]
  async fn admin_workspace_quota_details(
    &self,
    ctx: &Context<'_>,
    workspace_id: async_graphql::ID,
  ) -> Result<Option<crate::graphql::workspace_types::WorkspaceQuotaDetailsType>> {
    workspaces::admin_workspace_quota_details(ctx, workspace_id).await
  }

  // ── Server info (admin-authenticated) ────────────────────────────────────

  /// Server info — same data as the public `serverConfig` query, exposed under
  /// `admin { serverInfo }` for the admin frontend bootstrap.
  ///
  /// **Not gated behind admin auth.** The admin frontend's `RootRoutes` calls
  /// this on every page load (including the unauthenticated `/auth` page) to
  /// determine whether the server is initialised. Adding `ensure_admin` here
  /// breaks the login bootstrap — the React tree throws "authentication
  /// required" before the auth form can render. The fields returned are
  /// identical to the public `serverConfig` query (P95-API-03's intent to
  /// hide `availableUpgrade`/`availableUserFeatures`/`availableWorkspaceFeatures`
  /// from the public endpoint was never actually wired up — the `#[graphql(skip)]`
  /// attributes are absent from `ServerConfigType`), so gating this resolver
  /// provides zero additional confidentiality.
  #[graphql(name = "serverInfo")]
  async fn server_info(&self, ctx: &Context<'_>) -> Result<AdminServerInfoType> {
    queues_metrics::server_info(ctx).await
  }

  /// Metrics runtime state for the System > Metrics admin tab.
  #[graphql(name = "metricsStatus")]
  #[instrument(skip(self, ctx), level = "debug")]
  async fn metrics_status(&self, ctx: &Context<'_>) -> Result<AdminMetricsStatusType> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    self.ensure_admin(ctx).await?;
    crate::admin_runtime_status::metrics_status_snapshot(state.as_ref())
      .await
      .try_into()
  }

  /// Trigger an immediate metrics flush in the running API process.
  #[graphql(name = "flushMetrics")]
  #[instrument(skip(self, ctx), level = "debug")]
  async fn flush_metrics(&self, ctx: &Context<'_>) -> Result<AdminMetricsFlushResultType> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    self.ensure_admin(ctx).await?;
    let result = crate::admin_runtime_status::flush_metrics_now(state.as_ref())
      .await
      .map_err(async_graphql::Error::new)?;
    result.try_into()
  }

  /// Telemetry runtime state for the System > Telemetry admin tab.
  #[graphql(name = "telemetryStatus")]
  #[instrument(skip(self, ctx), level = "debug")]
  async fn telemetry_status(&self, ctx: &Context<'_>) -> Result<AdminTelemetryStatusType> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    self.ensure_admin(ctx).await?;
    crate::admin_runtime_status::telemetry_status_snapshot(state.as_ref())
      .await
      .try_into()
  }

  /// Trigger an immediate telemetry flush in the running API process.
  #[graphql(name = "flushTelemetry")]
  #[instrument(skip(self, ctx), level = "debug")]
  async fn flush_telemetry(&self, ctx: &Context<'_>) -> Result<AdminTelemetryFlushResultType> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    self.ensure_admin(ctx).await?;
    let result = crate::admin_runtime_status::flush_telemetry_now(state.as_ref())
      .await
      .map_err(async_graphql::Error::new)?;
    result.try_into()
  }

  /// Queue runtime state for the Admin Queue page.
  #[graphql(name = "queueStatus")]
  #[instrument(skip(self, ctx), level = "debug")]
  async fn queue_status(&self, ctx: &Context<'_>) -> Result<AdminQueueStatusType> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    self.ensure_admin(ctx).await?;
    Ok(crate::admin_queue::queue_status_snapshot(state.as_ref()).await.into())
  }

  /// Paginated jobs for one queue/status.
  #[graphql(name = "queueJobs")]
  async fn queue_jobs(
    &self,
    ctx: &Context<'_>,
    queue_name: String,
    status: String,
    cursor: i32,
    limit: i32,
  ) -> Result<AdminQueueJobsType> {
    queues_metrics::queue_jobs(ctx, queue_name, status, cursor, limit).await
  }

  /// Pause one queue.
  #[graphql(name = "pauseQueue")]
  #[instrument(skip(self, ctx), level = "debug")]
  async fn pause_queue(&self, ctx: &Context<'_>, queue_name: String) -> Result<AdminQueueMutationResultType> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    self.ensure_admin(ctx).await?;
    crate::admin_queue::pause_queue(state.as_ref(), &queue_name)
      .await
      .map(Into::into)
      .map_err(async_graphql::Error::new)
  }

  /// Resume one queue.
  #[graphql(name = "resumeQueue")]
  #[instrument(skip(self, ctx), level = "debug")]
  async fn resume_queue(&self, ctx: &Context<'_>, queue_name: String) -> Result<AdminQueueMutationResultType> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    self.ensure_admin(ctx).await?;
    crate::admin_queue::resume_queue(state.as_ref(), &queue_name)
      .await
      .map(Into::into)
      .map_err(async_graphql::Error::new)
  }

  /// Pause every known queue.
  #[graphql(name = "pauseAllQueues")]
  #[instrument(skip(self, ctx), level = "debug")]
  async fn pause_all_queues(&self, ctx: &Context<'_>) -> Result<AdminQueueMutationResultType> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    self.ensure_admin(ctx).await?;
    Ok(crate::admin_queue::pause_all_queues(state.as_ref()).await.into())
  }

  /// Resume every known queue.
  #[graphql(name = "resumeAllQueues")]
  #[instrument(skip(self, ctx), level = "debug")]
  async fn resume_all_queues(&self, ctx: &Context<'_>) -> Result<AdminQueueMutationResultType> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    self.ensure_admin(ctx).await?;
    Ok(crate::admin_queue::resume_all_queues(state.as_ref()).await.into())
  }

  /// Clean completed/failed jobs for one queue.
  #[graphql(name = "cleanQueue")]
  #[instrument(skip(self, ctx), level = "debug")]
  async fn clean_queue(
    &self,
    ctx: &Context<'_>,
    queue_name: String,
    status: String,
    #[graphql(default = 3600000)] grace_period_ms: i32,
  ) -> Result<AdminQueueMutationResultType> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    self.ensure_admin(ctx).await?;
    crate::admin_queue::clean_queue(state.as_ref(), &queue_name, &status, i64::from(grace_period_ms))
      .await
      .map(Into::into)
      .map_err(async_graphql::Error::new)
  }

  /// Empty waiting and delayed jobs for one queue.
  #[graphql(name = "emptyQueue")]
  #[instrument(skip(self, ctx), level = "debug")]
  async fn empty_queue(&self, ctx: &Context<'_>, queue_name: String) -> Result<AdminQueueMutationResultType> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    self.ensure_admin(ctx).await?;
    crate::admin_queue::empty_queue(state.as_ref(), &queue_name)
      .await
      .map(Into::into)
      .map_err(async_graphql::Error::new)
  }

  /// Retry a failed job.
  #[graphql(name = "retryJob")]
  #[instrument(skip(self, ctx), level = "debug")]
  async fn retry_job(
    &self,
    ctx: &Context<'_>,
    queue_name: String,
    job_id: String,
  ) -> Result<AdminQueueMutationResultType> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    self.ensure_admin(ctx).await?;
    crate::admin_queue::retry_job(state.as_ref(), &queue_name, &job_id)
      .await
      .map(Into::into)
      .map_err(async_graphql::Error::new)
  }

  /// Promote a delayed job.
  #[graphql(name = "promoteJob")]
  #[instrument(skip(self, ctx), level = "debug")]
  async fn promote_job(
    &self,
    ctx: &Context<'_>,
    queue_name: String,
    job_id: String,
  ) -> Result<AdminQueueMutationResultType> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    self.ensure_admin(ctx).await?;
    crate::admin_queue::promote_job(state.as_ref(), &queue_name, &job_id)
      .await
      .map(Into::into)
      .map_err(async_graphql::Error::new)
  }

  // ── PDF export admin surface ─────────────────────────────────────────────

  /// Admin-only render-job list for the PDF Export diagnostics tab.
  ///
  /// The user-facing PDF export lifecycle remains on the public root
  /// (`exportPdf`, `pdfExportJob`, `documentPdfExportHistory`) because regular
  /// workspace members start and poll their own jobs. Operator diagnostics and
  /// configuration data live here so the admin frontend has one auth/cache
  /// contract for business data.
  #[graphql(name = "pdfExportJobs")]
  #[instrument(skip(self, ctx), level = "debug")]
  async fn pdf_export_jobs(
    &self,
    ctx: &Context<'_>,
    filter: Option<crate::graphql::pdf_export::AdminPdfExportJobsFilterInput>,
  ) -> Result<Vec<crate::graphql::pdf_export::PdfExportAdminJobType>> {
    crate::graphql::pdf_export::PdfExportQueryRoot
      .admin_pdf_export_jobs(ctx, filter)
      .await
  }

  /// Render an admin-side template preview PDF with representative document content.
  #[graphql(name = "pdfTemplatePreviewPdf")]
  #[instrument(skip(self, ctx), level = "debug")]
  async fn pdf_template_preview_pdf(
    &self,
    ctx: &Context<'_>,
    template_id: String,
    locale: Option<String>,
  ) -> Result<String> {
    crate::graphql::pdf_export::PdfExportQueryRoot
      .pdf_template_preview_pdf(ctx, template_id, locale, None)
      .await
  }

  /// List all ICC color profiles configured for PDF export. Admin-only.
  #[graphql(name = "pdfIccProfiles")]
  async fn pdf_icc_profiles(&self, ctx: &Context<'_>) -> Result<Vec<crate::graphql::pdf_icc::PdfIccProfileType_>> {
    crate::graphql::pdf_icc::PdfIccQueryRoot.pdf_icc_profiles(ctx).await
  }

  /// Fetch a single ICC color profile by id. Admin-only.
  #[graphql(name = "pdfIccProfile")]
  async fn pdf_icc_profile(
    &self,
    ctx: &Context<'_>,
    id: ID,
  ) -> Result<Option<crate::graphql::pdf_icc::PdfIccProfileType_>> {
    crate::graphql::pdf_icc::PdfIccQueryRoot.pdf_icc_profile(ctx, id).await
  }

  /// List fonts in the PDF export font library, optionally filtered by
  /// license status. Admin-only.
  #[graphql(name = "pdfFonts")]
  async fn pdf_fonts(
    &self,
    ctx: &Context<'_>,
    status: Option<crate::graphql::pdf_font::PdfFontLicenseStatusEnum>,
  ) -> Result<Vec<crate::graphql::pdf_font::PdfFontType>> {
    crate::graphql::pdf_font::PdfFontQueryRoot.pdf_fonts(ctx, status).await
  }

  /// Fetch a single font by id. Admin-only.
  #[graphql(name = "pdfFont")]
  async fn pdf_font(&self, ctx: &Context<'_>, id: ID) -> Result<Option<crate::graphql::pdf_font::PdfFontType>> {
    crate::graphql::pdf_font::PdfFontQueryRoot.pdf_font(ctx, id).await
  }

  /// List all PDF template assignments for a workspace. Admin-only.
  #[graphql(name = "pdfWorkspaceAssignments")]
  async fn pdf_workspace_assignments(
    &self,
    ctx: &Context<'_>,
    workspace_id: ID,
  ) -> Result<Vec<crate::graphql::pdf_workspace::PdfWorkspaceTemplateAssignmentType>> {
    crate::graphql::pdf_workspace::PdfWorkspaceAdminQueryRoot
      .pdf_workspace_assignments(ctx, workspace_id)
      .await
  }

  /// List every workspace that currently has `templateId` assigned.
  /// Admin-only.
  #[graphql(name = "pdfTemplateAssignedWorkspaces")]
  async fn pdf_template_assigned_workspaces(
    &self,
    ctx: &Context<'_>,
    template_id: ID,
  ) -> Result<Vec<crate::graphql::pdf_workspace::PdfWorkspaceTemplateAssignmentType>> {
    crate::graphql::pdf_workspace::PdfWorkspaceAdminQueryRoot
      .pdf_template_assigned_workspaces(ctx, template_id)
      .await
  }

  /// Document-branding profile (including audit fields) for one workspace.
  /// Admin-only.
  #[graphql(name = "documentBrandingProfile")]
  async fn document_branding_profile(
    &self,
    ctx: &Context<'_>,
    workspace_id: ID,
  ) -> Result<crate::graphql::pdf_workspace::DocumentBrandingProfileType> {
    crate::graphql::pdf_workspace::PdfWorkspaceBrandAdminQueryRoot
      .document_branding_profile(ctx, workspace_id)
      .await
  }

  /// Document-safe color palettes for the workspace's effective theme.
  /// Admin-only.
  #[graphql(name = "documentBrandColorPalettes")]
  async fn document_brand_color_palettes(
    &self,
    ctx: &Context<'_>,
    workspace_id: ID,
  ) -> Result<Vec<crate::graphql::pdf_workspace::DocumentBrandColorPaletteType>> {
    crate::graphql::pdf_workspace::PdfWorkspaceBrandAdminQueryRoot
      .document_brand_color_palettes(ctx, workspace_id)
      .await
  }

  /// PDF export settings for one workspace. Admin-only.
  #[graphql(name = "pdfExportSettings")]
  async fn pdf_export_settings(
    &self,
    ctx: &Context<'_>,
    workspace_id: ID,
  ) -> Result<crate::graphql::pdf_workspace::PdfExportSettings> {
    crate::graphql::pdf_workspace::PdfWorkspaceBrandAdminQueryRoot
      .pdf_export_settings(ctx, workspace_id)
      .await
  }

  /// List every registered PDF template. Admin-only.
  #[graphql(name = "pdfTemplates")]
  async fn pdf_templates(
    &self,
    ctx: &Context<'_>,
    #[graphql(default = false)] include_deleted: bool,
  ) -> Result<Vec<crate::graphql::pdf_template_admin::PdfTemplateAdminType>> {
    crate::graphql::pdf_template_admin::PdfTemplateAdminQueryRoot
      .pdf_templates(ctx, include_deleted)
      .await
  }

  /// Fetch a single PDF template by id. Admin-only.
  #[graphql(name = "pdfTemplate")]
  async fn pdf_template(
    &self,
    ctx: &Context<'_>,
    id: ID,
  ) -> Result<Option<crate::graphql::pdf_template_admin::PdfTemplateAdminType>> {
    crate::graphql::pdf_template_admin::PdfTemplateAdminQueryRoot
      .pdf_template(ctx, id)
      .await
  }

  /// List every bundle file row for a PDF template. Admin-only.
  #[graphql(name = "pdfTemplateFiles")]
  async fn pdf_template_files(
    &self,
    ctx: &Context<'_>,
    template_id: ID,
  ) -> Result<Vec<crate::graphql::pdf_template_admin::PdfTemplateFileType>> {
    crate::graphql::pdf_template_admin::PdfTemplateAdminQueryRoot
      .pdf_template_files(ctx, template_id)
      .await
  }

  /// Cancel a queued PDF export job from the admin diagnostics view.
  #[graphql(name = "cancelPdfExportJob")]
  #[instrument(skip(self, ctx), level = "debug")]
  async fn cancel_pdf_export_job(&self, ctx: &Context<'_>, job_id: String) -> Result<bool> {
    self.ensure_admin(ctx).await?;
    crate::graphql::pdf_export::PdfExportMutationRoot
      .cancel_pdf_export_job(ctx, job_id)
      .await
  }

  /// Upload a new ICC color profile for PDF export. Admin-only.
  #[graphql(name = "uploadIccProfile")]
  #[instrument(skip(self, ctx, file), level = "debug")]
  async fn upload_icc_profile(
    &self,
    ctx: &Context<'_>,
    name: String,
    profile_type: crate::graphql::pdf_icc::PdfIccProfileTypeEnum,
    file: Upload,
  ) -> Result<crate::graphql::pdf_icc::PdfIccProfileType_> {
    crate::graphql::pdf_icc::PdfIccMutationRoot
      .upload_icc_profile(ctx, name, profile_type, file)
      .await
  }

  /// Delete an ICC color profile by id. Admin-only.
  #[graphql(name = "deleteIccProfile")]
  async fn delete_icc_profile(&self, ctx: &Context<'_>, id: ID) -> Result<bool> {
    crate::graphql::pdf_icc::PdfIccMutationRoot
      .delete_icc_profile(ctx, id)
      .await
  }

  /// Upload a new font to the PDF export font library. Admin-only.
  #[graphql(name = "uploadPdfFont")]
  #[instrument(skip(self, ctx, file), level = "debug")]
  async fn upload_pdf_font(
    &self,
    ctx: &Context<'_>,
    file: Upload,
    license: Option<String>,
  ) -> Result<crate::graphql::pdf_font::PdfFontType> {
    crate::graphql::pdf_font::PdfFontMutationRoot
      .upload_pdf_font(ctx, file, license)
      .await
  }

  /// Approve a font for use in PDF exports. Admin-only.
  #[graphql(name = "approvePdfFont")]
  async fn approve_pdf_font(&self, ctx: &Context<'_>, id: ID) -> Result<crate::graphql::pdf_font::PdfFontType> {
    crate::graphql::pdf_font::PdfFontMutationRoot
      .approve_pdf_font(ctx, id)
      .await
  }

  /// Reject a font for use in PDF exports. Admin-only.
  #[graphql(name = "rejectPdfFont")]
  async fn reject_pdf_font(
    &self,
    ctx: &Context<'_>,
    id: ID,
    reason: String,
  ) -> Result<crate::graphql::pdf_font::PdfFontType> {
    crate::graphql::pdf_font::PdfFontMutationRoot
      .reject_pdf_font(ctx, id, reason)
      .await
  }

  /// Delete a font from the library. Admin-only.
  #[graphql(name = "deletePdfFont")]
  async fn delete_pdf_font(&self, ctx: &Context<'_>, id: ID) -> Result<bool> {
    crate::graphql::pdf_font::PdfFontMutationRoot
      .delete_pdf_font(ctx, id)
      .await
  }

  /// Grant a workspace access to a PDF template. Admin-only.
  #[graphql(name = "assignPdfTemplateToWorkspace")]
  async fn assign_pdf_template_to_workspace(
    &self,
    ctx: &Context<'_>,
    workspace_id: ID,
    template_id: ID,
  ) -> Result<crate::graphql::pdf_workspace::PdfWorkspaceTemplateAssignmentType> {
    crate::graphql::pdf_workspace::PdfWorkspaceAdminMutationRoot
      .assign_pdf_template_to_workspace(ctx, workspace_id, template_id)
      .await
  }

  /// Revoke a workspace's access to a PDF template. Admin-only.
  #[graphql(name = "unassignPdfTemplateFromWorkspace")]
  async fn unassign_pdf_template_from_workspace(
    &self,
    ctx: &Context<'_>,
    workspace_id: ID,
    template_id: ID,
  ) -> Result<bool> {
    crate::graphql::pdf_workspace::PdfWorkspaceAdminMutationRoot
      .unassign_pdf_template_from_workspace(ctx, workspace_id, template_id)
      .await
  }

  /// Set a workspace's default PDF template. Admin-only.
  #[graphql(name = "setWorkspaceDefaultPdfTemplate")]
  async fn set_workspace_default_pdf_template(
    &self,
    ctx: &Context<'_>,
    workspace_id: ID,
    template_id: ID,
  ) -> Result<crate::graphql::pdf_workspace::PdfExportSettings> {
    crate::graphql::pdf_workspace::PdfWorkspaceAdminMutationRoot
      .set_workspace_default_pdf_template(ctx, workspace_id, template_id)
      .await
  }

  /// Upload a document-branding logo (PNG or SVG). Admin-only.
  #[graphql(name = "uploadDocumentBrandLogo")]
  #[instrument(skip(self, ctx, file), level = "debug")]
  async fn upload_document_brand_logo(
    &self,
    ctx: &Context<'_>,
    workspace_id: ID,
    kind: crate::graphql::pdf_workspace::BrandLogoKind,
    file: Upload,
  ) -> Result<crate::graphql::pdf_workspace::DocumentBrandingProfileType> {
    crate::graphql::pdf_workspace::PdfWorkspaceBrandAdminMutationRoot
      .upload_document_brand_logo(ctx, workspace_id, kind, file)
      .await
  }

  /// Clear a document-branding logo slot. Admin-only.
  #[graphql(name = "deleteDocumentBrandLogo")]
  async fn delete_document_brand_logo(
    &self,
    ctx: &Context<'_>,
    workspace_id: ID,
    kind: crate::graphql::pdf_workspace::BrandLogoKind,
  ) -> Result<crate::graphql::pdf_workspace::DocumentBrandingProfileType> {
    crate::graphql::pdf_workspace::PdfWorkspaceBrandAdminMutationRoot
      .delete_document_brand_logo(ctx, workspace_id, kind)
      .await
  }

  /// Reset workspace document branding to global inheritance. Admin-only.
  #[graphql(name = "resetWorkspaceDocumentBranding")]
  async fn reset_workspace_document_branding(
    &self,
    ctx: &Context<'_>,
    workspace_id: ID,
  ) -> Result<crate::graphql::pdf_workspace::DocumentBrandingProfileType> {
    crate::graphql::pdf_workspace::PdfWorkspaceBrandAdminMutationRoot
      .reset_workspace_document_branding(ctx, workspace_id)
      .await
  }

  /// Update document-facing branding text. Admin-only.
  #[graphql(name = "updateDocumentBrandingText")]
  async fn update_document_branding_text(
    &self,
    ctx: &Context<'_>,
    workspace_id: ID,
    footer_text: Option<String>,
  ) -> Result<crate::graphql::pdf_workspace::DocumentBrandingProfileType> {
    crate::graphql::pdf_workspace::PdfWorkspaceBrandAdminMutationRoot
      .update_document_branding_text(ctx, workspace_id, footer_text)
      .await
  }

  /// Update document branding colors. Admin-only.
  #[graphql(name = "updateDocumentBrandingColors")]
  async fn update_document_branding_colors(
    &self,
    ctx: &Context<'_>,
    workspace_id: ID,
    primary: Option<String>,
    accent: Option<String>,
  ) -> Result<crate::graphql::pdf_workspace::DocumentBrandingProfileType> {
    crate::graphql::pdf_workspace::PdfWorkspaceBrandAdminMutationRoot
      .update_document_branding_colors(ctx, workspace_id, primary, accent)
      .await
  }

  /// Select a server-owned document colour policy. Admin-only.
  #[graphql(name = "setDocumentBrandingColorPolicy")]
  async fn set_document_branding_color_policy(
    &self,
    ctx: &Context<'_>,
    workspace_id: ID,
    policy: crate::graphql::pdf_workspace::DocumentBrandColorPolicy,
    palette_key: String,
  ) -> Result<crate::graphql::pdf_workspace::DocumentBrandingProfileType> {
    crate::graphql::pdf_workspace::PdfWorkspaceBrandAdminMutationRoot
      .set_document_branding_color_policy(ctx, workspace_id, policy, palette_key)
      .await
  }

  /// Update workspace-default render parameters. Admin-only.
  #[graphql(name = "updatePdfExportSettings")]
  #[allow(clippy::too_many_arguments)]
  async fn update_pdf_export_settings(
    &self,
    ctx: &Context<'_>,
    workspace_id: ID,
    paper_size: Option<String>,
    locale: Option<String>,
    color_profile: Option<String>,
    image_quality: Option<String>,
    ligatures_enabled: Option<bool>,
  ) -> Result<crate::graphql::pdf_workspace::PdfExportSettings> {
    crate::graphql::pdf_workspace::PdfWorkspaceBrandAdminMutationRoot
      .update_pdf_export_settings(
        ctx,
        workspace_id,
        paper_size,
        locale,
        color_profile,
        image_quality,
        ligatures_enabled,
      )
      .await
  }

  /// Upload a new PDF template bundle. Admin-only.
  #[graphql(name = "uploadPdfTemplate")]
  #[instrument(skip(self, ctx, manifest, file_paths, files), level = "debug")]
  async fn upload_pdf_template(
    &self,
    ctx: &Context<'_>,
    manifest: serde_json::Value,
    file_paths: Vec<String>,
    files: Vec<Upload>,
    rights_confirmed: bool,
  ) -> Result<crate::graphql::pdf_template_admin::PdfTemplateAdminType> {
    crate::graphql::pdf_template_admin::PdfTemplateAdminMutationRoot
      .upload_pdf_template(ctx, manifest, file_paths, files, rights_confirmed)
      .await
  }

  /// Atomically replace an administrator-owned PDF template bundle.
  #[graphql(name = "replacePdfTemplateBundle")]
  #[instrument(skip(self, ctx, manifest, file_paths, files), level = "debug")]
  async fn replace_pdf_template_bundle(
    &self,
    ctx: &Context<'_>,
    id: ID,
    manifest: serde_json::Value,
    file_paths: Vec<String>,
    files: Vec<Upload>,
    rights_confirmed: bool,
  ) -> Result<crate::graphql::pdf_template_admin::PdfTemplateAdminType> {
    crate::graphql::pdf_template_admin::PdfTemplateAdminMutationRoot
      .replace_pdf_template_bundle(ctx, id, manifest, file_paths, files, rights_confirmed)
      .await
  }

  /// Soft-delete a PDF template. Admin-only.
  #[graphql(name = "deletePdfTemplate")]
  async fn delete_pdf_template(&self, ctx: &Context<'_>, id: ID) -> Result<bool> {
    crate::graphql::pdf_template_admin::PdfTemplateAdminMutationRoot
      .delete_pdf_template(ctx, id)
      .await
  }

  /// Update display metadata of an existing PDF template. Admin-only.
  #[graphql(name = "updatePdfTemplateMetadata")]
  async fn update_pdf_template_metadata(
    &self,
    ctx: &Context<'_>,
    id: ID,
    name: Option<String>,
    description: Option<String>,
  ) -> Result<crate::graphql::pdf_template_admin::PdfTemplateAdminType> {
    crate::graphql::pdf_template_admin::PdfTemplateAdminMutationRoot
      .update_pdf_template_metadata(ctx, id, name, description)
      .await
  }

  // ── Mail & Standard HTML sparse template slot overrides (UT10-04) ────────

  /// List every editable template slot diagnostic for `mail` or standard `html` pages. Admin-only.
  #[graphql(name = "templateSlotOverrides")]
  async fn template_slot_overrides(
    &self,
    ctx: &Context<'_>,
    scope: crate::graphql::template_slot_overrides::TemplateSlotScopeGql,
  ) -> Result<Vec<crate::graphql::template_slot_overrides::TemplateSlotDiagnosticType>> {
    self.ensure_admin(ctx).await?;
    crate::graphql::template_slot_overrides::TemplateSlotOverridesRoot
      .template_slot_overrides(ctx, scope)
      .await
  }

  /// Fetch system default, effective merged, and raw override UTF-8 contents for one editable slot. Admin-only.
  #[graphql(name = "templateSlotContent")]
  async fn template_slot_content(
    &self,
    ctx: &Context<'_>,
    scope: crate::graphql::template_slot_overrides::TemplateSlotScopeGql,
    slot_path: String,
  ) -> Result<crate::graphql::template_slot_overrides::TemplateSlotContentType> {
    self.ensure_admin(ctx).await?;
    crate::graphql::template_slot_overrides::TemplateSlotOverridesRoot
      .template_slot_content(ctx, scope, slot_path)
      .await
  }

  /// Strictly validate and persist a single Mail or Standard HTML sparse slot override
  /// (auto-deleting when equivalent to the system default). Admin-only.
  #[graphql(name = "upsertTemplateSlotOverride")]
  async fn upsert_template_slot_override(
    &self,
    ctx: &Context<'_>,
    scope: crate::graphql::template_slot_overrides::TemplateSlotScopeGql,
    slot_path: String,
    content: String,
  ) -> Result<crate::graphql::template_slot_overrides::TemplateSlotDiagnosticType> {
    self.ensure_admin(ctx).await?;
    crate::graphql::template_slot_overrides::TemplateSlotOverridesRoot
      .upsert_template_slot_override(ctx, scope, slot_path, content)
      .await
  }

  /// Transactionally import a sparse `.zip` archive of Mail or Standard HTML slot overrides. Admin-only.
  #[graphql(name = "importTemplateSlotOverridesZip")]
  async fn import_template_slot_overrides_zip(
    &self,
    ctx: &Context<'_>,
    scope: crate::graphql::template_slot_overrides::TemplateSlotScopeGql,
    file: Upload,
  ) -> Result<crate::graphql::template_slot_overrides::TemplateSlotZipImportResultType> {
    self.ensure_admin(ctx).await?;
    crate::graphql::template_slot_overrides::TemplateSlotOverridesRoot
      .import_template_slot_overrides_zip(ctx, scope, file)
      .await
  }

  /// Reset one Mail or Standard HTML template slot override back to the release system default. Admin-only.
  #[graphql(name = "resetTemplateSlotOverride")]
  async fn reset_template_slot_override(
    &self,
    ctx: &Context<'_>,
    scope: crate::graphql::template_slot_overrides::TemplateSlotScopeGql,
    slot_path: String,
  ) -> Result<crate::graphql::template_slot_overrides::TemplateSlotDiagnosticType> {
    self.ensure_admin(ctx).await?;
    crate::graphql::template_slot_overrides::TemplateSlotOverridesRoot
      .reset_template_slot_override(ctx, scope, slot_path)
      .await
  }

  /// Reset all Mail or Standard HTML template slot overrides for a scope back to system defaults. Admin-only.
  #[graphql(name = "resetAllTemplateSlotOverrides")]
  async fn reset_all_template_slot_overrides(
    &self,
    ctx: &Context<'_>,
    scope: crate::graphql::template_slot_overrides::TemplateSlotScopeGql,
  ) -> Result<i32> {
    self.ensure_admin(ctx).await?;
    crate::graphql::template_slot_overrides::TemplateSlotOverridesRoot
      .reset_all_template_slot_overrides(ctx, scope)
      .await
  }

  /// Compile and render a live deterministic sample preview for an editable Mail slot without persisting. Admin-only.
  #[graphql(name = "previewMailTemplateSlot")]
  async fn preview_mail_template_slot(
    &self,
    ctx: &Context<'_>,
    slot_path: String,
    draft_content: Option<String>,
    locale: Option<String>,
  ) -> Result<crate::graphql::template_slot_overrides::MailTemplateSlotPreviewType> {
    self.ensure_admin(ctx).await?;
    crate::graphql::template_slot_overrides::TemplateSlotOverridesRoot
      .preview_mail_template_slot(ctx, slot_path, draft_content, locale)
      .await
  }

  /// Render a draft or effective Mail template slot and send a live test email to the current admin. Admin-only.
  #[graphql(name = "sendMailTemplateSlotTest")]
  async fn send_mail_template_slot_test(
    &self,
    ctx: &Context<'_>,
    slot_path: String,
    draft_content: Option<String>,
    locale: Option<String>,
  ) -> Result<bool> {
    self.ensure_admin(ctx).await?;
    crate::graphql::template_slot_overrides::TemplateSlotOverridesRoot
      .send_mail_template_slot_test(ctx, slot_path, draft_content, locale)
      .await
  }

  /// Compile and render a live deterministic sample preview for a standard HTML slot without persisting. Admin-only.
  #[graphql(name = "previewHtmlTemplateSlot")]
  async fn preview_html_template_slot(
    &self,
    ctx: &Context<'_>,
    slot_path: String,
    draft_content: Option<String>,
    locale: Option<String>,
  ) -> Result<crate::graphql::template_slot_overrides::HtmlTemplateSlotPreviewType> {
    self.ensure_admin(ctx).await?;
    crate::graphql::template_slot_overrides::TemplateSlotOverridesRoot
      .preview_html_template_slot(ctx, slot_path, draft_content, locale)
      .await
  }

  // ── Document-versioning admin defaults ───────────────────────────────────

  /// Global document-versioning defaults, used only when a document has no
  /// explicit settings row and its workspace has no override for a field.
  #[graphql(name = "documentVersioningDefaults")]
  #[instrument(skip(self, ctx))]
  async fn document_versioning_defaults(&self, ctx: &Context<'_>) -> Result<AdminDocumentVersioningDefaultsType> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    self.ensure_admin(ctx).await?;
    let defaults = load_document_versioning_defaults(state).await?;
    debug!(?defaults, "admin document-versioning defaults loaded");
    Ok(defaults)
  }

  /// Workspace override matrix for document-versioning defaults.
  ///
  /// Null override fields mean the workspace currently inherits the global
  /// default. Effective fields are materialised so the UI can show the actual
  /// runtime policy without duplicating inheritance rules.
  #[graphql(name = "documentVersioningWorkspaceSettings")]
  async fn document_versioning_workspace_settings(
    &self,
    ctx: &Context<'_>,
  ) -> Result<Vec<AdminDocumentVersioningWorkspaceSettingsType>> {
    doc_metadata::document_versioning_workspace_settings(ctx).await
  }

  /// Replace the Admin-owned workspace overrides without changing Web-owned
  /// edit-capture fields or non-PDF event triggers.
  #[graphql(name = "updateDocumentVersioningWorkspaceSettings")]
  async fn update_document_versioning_workspace_settings(
    &self,
    ctx: &Context<'_>,
    input: AdminUpdateDocumentVersioningWorkspaceSettingsInput,
  ) -> Result<AdminDocumentVersioningWorkspaceSettingsType> {
    doc_metadata::update_document_versioning_workspace_settings(ctx, input).await
  }

  // ── Canonical document metadata (admin-global policy) ──────────────────

  #[graphql(name = "documentMetadataFieldDefinitions")]
  #[instrument(skip(self, ctx))]
  async fn admin_document_metadata_field_definitions(
    &self,
    ctx: &Context<'_>,
  ) -> Result<Vec<crate::graphql::document_metadata_policy::DocumentMetadataFieldDefinitionType>> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    self.ensure_admin(ctx).await?;
    Ok(
      require_document_metadata_policy_repo_admin(state)?
        .list_metadata_field_definitions()
        .await
        .map_err(map_document_metadata_policy_repo_error)?
        .into_iter()
        .map(Into::into)
        .collect(),
    )
  }

  #[graphql(name = "documentMetadataValueDefinitions")]
  #[instrument(skip(self, ctx))]
  async fn admin_document_metadata_value_definitions(
    &self,
    ctx: &Context<'_>,
    field_key: String,
  ) -> Result<Vec<crate::graphql::document_metadata_policy::DocumentMetadataValueDefinitionType>> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    self.ensure_admin(ctx).await?;
    Ok(
      require_document_metadata_policy_repo_admin(state)?
        .list_metadata_value_definitions(&field_key)
        .await
        .map_err(map_document_metadata_policy_repo_error)?
        .into_iter()
        .map(Into::into)
        .collect(),
    )
  }

  #[graphql(name = "documentStatusSchemas")]
  #[instrument(skip(self, ctx))]
  async fn admin_document_status_schemas(
    &self,
    ctx: &Context<'_>,
  ) -> Result<Vec<crate::graphql::document_metadata_policy::DocumentStatusSchemaType>> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    self.ensure_admin(ctx).await?;
    Ok(
      require_document_metadata_policy_repo_admin(state)?
        .list_status_schemas()
        .await
        .map_err(map_document_metadata_policy_repo_error)?
        .into_iter()
        .map(Into::into)
        .collect(),
    )
  }

  #[graphql(name = "documentStatusValues")]
  #[instrument(skip(self, ctx))]
  async fn admin_document_status_values(
    &self,
    ctx: &Context<'_>,
    schema_key: String,
  ) -> Result<Vec<crate::graphql::document_metadata_policy::DocumentStatusValueType>> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    self.ensure_admin(ctx).await?;
    Ok(
      require_document_metadata_policy_repo_admin(state)?
        .list_status_values(&schema_key)
        .await
        .map_err(map_document_metadata_policy_repo_error)?
        .into_iter()
        .map(Into::into)
        .collect(),
    )
  }

  #[graphql(name = "documentTypes")]
  #[instrument(skip(self, ctx))]
  async fn admin_document_types(
    &self,
    ctx: &Context<'_>,
  ) -> Result<Vec<crate::graphql::document_metadata_policy::DocumentTypeDefinitionType>> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    self.ensure_admin(ctx).await?;
    Ok(
      require_document_metadata_policy_repo_admin(state)?
        .list_document_types()
        .await
        .map_err(map_document_metadata_policy_repo_error)?
        .into_iter()
        .map(Into::into)
        .collect(),
    )
  }

  #[graphql(name = "documentRuntimeOverview")]
  #[instrument(skip(self, ctx))]
  async fn admin_document_runtime_overview(&self, ctx: &Context<'_>) -> Result<AdminDocumentRuntimeOverviewType> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    self.ensure_admin(ctx).await?;
    let overview = require_document_metadata_policy_repo_admin(state)?
      .document_runtime_overview()
      .await
      .map_err(map_document_metadata_policy_repo_error)?;
    debug!(
      total_documents = overview.total_documents,
      "loaded admin document runtime overview"
    );
    Ok(overview.into())
  }

  #[graphql(name = "documentVersionPolicies")]
  #[instrument(skip(self, ctx))]
  async fn admin_document_version_policies(
    &self,
    ctx: &Context<'_>,
  ) -> Result<Vec<crate::graphql::document_version::DocumentVersionPolicyType>> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    self.ensure_admin(ctx).await?;
    let repo = state
      .document_version_repo()
      .ok_or_else(|| async_graphql::Error::new("document version repository is not configured on this server"))?;
    Ok(
      repo
        .list_policies()
        .await
        .map_err(|error| async_graphql::Error::new(error.to_string()))?
        .into_iter()
        .map(Into::into)
        .collect(),
    )
  }

  #[graphql(name = "updateDocumentMetadataFieldDefinition")]
  async fn update_document_metadata_field_definition(
    &self,
    ctx: &Context<'_>,
    input: AdminUpdateDocumentMetadataFieldDefinitionInput,
  ) -> Result<crate::graphql::document_metadata_policy::DocumentMetadataFieldDefinitionType> {
    doc_metadata::update_document_metadata_field_definition(ctx, input).await
  }

  #[graphql(name = "upsertDocumentMetadataValueDefinition")]
  async fn upsert_document_metadata_value_definition(
    &self,
    ctx: &Context<'_>,
    input: AdminUpsertDocumentMetadataValueDefinitionInput,
  ) -> Result<crate::graphql::document_metadata_policy::DocumentMetadataValueDefinitionType> {
    doc_metadata::upsert_document_metadata_value_definition(ctx, input).await
  }

  #[graphql(name = "upsertDocumentStatusSchema")]
  async fn upsert_document_status_schema(
    &self,
    ctx: &Context<'_>,
    input: AdminUpsertDocumentStatusSchemaInput,
  ) -> Result<crate::graphql::document_metadata_policy::DocumentStatusSchemaType> {
    doc_metadata::upsert_document_status_schema(ctx, input).await
  }

  #[graphql(name = "upsertDocumentStatusValue")]
  async fn upsert_document_status_value(
    &self,
    ctx: &Context<'_>,
    input: AdminUpsertDocumentStatusValueInput,
  ) -> Result<crate::graphql::document_metadata_policy::DocumentStatusValueType> {
    doc_metadata::upsert_document_status_value(ctx, input).await
  }

  #[graphql(name = "upsertDocumentStatusTransition")]
  async fn upsert_document_status_transition(
    &self,
    ctx: &Context<'_>,
    input: AdminUpsertDocumentStatusTransitionInput,
  ) -> Result<crate::graphql::document_metadata_policy::DocumentStatusTransitionType> {
    doc_metadata::upsert_document_status_transition(ctx, input).await
  }

  #[graphql(name = "upsertDocumentType")]
  async fn upsert_document_type(
    &self,
    ctx: &Context<'_>,
    input: AdminUpsertDocumentTypeInput,
  ) -> Result<crate::graphql::document_metadata_policy::DocumentTypeDefinitionType> {
    doc_metadata::upsert_document_type(ctx, input).await
  }

  #[graphql(name = "upsertDocumentVersionPolicy")]
  async fn upsert_document_version_policy(
    &self,
    ctx: &Context<'_>,
    input: AdminUpsertDocumentVersionPolicyInput,
  ) -> Result<crate::graphql::document_version::DocumentVersionPolicyType> {
    doc_metadata::upsert_document_version_policy(ctx, input).await
  }

  // ── Unified admin audit log ───────────────────────────────────────────────

  /// Redacted operator projection for one XWS operation discovered through
  /// the audit stream.
  #[graphql(name = "workspaceContentOperationStatus")]
  #[instrument(skip(self, ctx))]
  async fn workspace_content_operation_status(
    &self,
    ctx: &Context<'_>,
    operation_id: Uuid,
  ) -> Result<crate::graphql::auth::WorkspaceContentOperationType> {
    self.ensure_admin(ctx).await?;
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    let service = state
      .workspace_content_control_service()
      .ok_or_else(|| async_graphql::Error::new("workspace content operations are unavailable"))?;
    let projection = service
      .operator_status(operation_id)
      .await
      .map_err(crate::graphql::utils::map_gql_error)?;
    Ok(crate::graphql::auth::WorkspaceContentOperationType::from_projection(
      projection,
    ))
  }

  /// Resume the durable semantic step for an operator-reviewed
  /// `cleanup_required` operation.
  #[graphql(name = "resumeWorkspaceContentCleanup")]
  #[instrument(skip(self, ctx))]
  async fn resume_workspace_content_cleanup(
    &self,
    ctx: &Context<'_>,
    operation_id: Uuid,
  ) -> Result<crate::graphql::auth::WorkspaceContentOperationType> {
    let operator_id = self.ensure_admin_user_id(ctx).await?;
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    state
      .workspace_content_control_service()
      .ok_or_else(|| async_graphql::Error::new("workspace content operations are unavailable"))?
      .resume_cleanup(operation_id, operator_id)
      .await
      .map(|record| crate::graphql::auth::WorkspaceContentOperationType::from_record(record, None))
      .map_err(crate::graphql::utils::map_gql_error)
  }

  /// Retry removal of operation-owned staging after a cancelled operation.
  #[graphql(name = "cleanupCancelledWorkspaceContentOperation")]
  #[instrument(skip(self, ctx))]
  async fn cleanup_cancelled_workspace_content_operation(
    &self,
    ctx: &Context<'_>,
    operation_id: Uuid,
  ) -> Result<crate::graphql::auth::WorkspaceContentOperationType> {
    let operator_id = self.ensure_admin_user_id(ctx).await?;
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    state
      .workspace_content_control_service()
      .ok_or_else(|| async_graphql::Error::new("workspace content operations are unavailable"))?
      .cleanup_cancelled(operation_id, operator_id)
      .await
      .map(|record| crate::graphql::auth::WorkspaceContentOperationType::from_record(record, None))
      .map_err(crate::graphql::utils::map_gql_error)
  }

  /// Unified admin audit log — lists events across all admin mutation categories.
  ///
  /// Supports filtering by `category`, `actorUserId`, `targetType`, `targetId`,
  /// `eventKeyPrefix`, and time range (`from` / `to`).  Results are ordered
  /// newest-first.
  #[graphql(name = "adminAuditLog")]
  async fn admin_audit_log(
    &self,
    ctx: &Context<'_>,
    filter: Option<crate::graphql::audit_types::AuditLogFilterInput>,
    #[graphql(default = 50)] limit: i32,
    #[graphql(default = 0)] offset: i32,
  ) -> Result<Vec<crate::graphql::audit_types::AdminAuditLogEntryType>> {
    logging::admin_audit_log(ctx, filter, limit, offset).await
  }

  /// Count matching admin audit log entries (for pagination).
  #[graphql(name = "adminAuditLogCount")]
  #[instrument(skip(self, ctx))]
  async fn admin_audit_log_count(
    &self,
    ctx: &Context<'_>,
    filter: Option<crate::graphql::audit_types::AuditLogFilterInput>,
  ) -> Result<i64> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    self.ensure_admin(ctx).await?;

    let domain_filter = filter.as_ref().map(|f| f.to_domain()).transpose()?.unwrap_or_default();
    state
      .audit_recorder()
      .count(domain_filter)
      .await
      .map_err(|e| async_graphql::Error::new(e.to_string()))
  }

  /// Document-domain audit projection for the Admin Documents module.
  ///
  /// This is intentionally narrower than `adminAuditLog`: "all groups" means
  /// all document-related evidence, never the complete global audit stream.
  #[graphql(name = "adminDocumentAuditLog")]
  #[instrument(skip(self, ctx, filter))]
  async fn admin_document_audit_log(
    &self,
    ctx: &Context<'_>,
    filter: Option<crate::graphql::document_audit::AdminDocumentAuditFilterInput>,
    #[graphql(default = 50)] limit: i32,
    #[graphql(default = 0)] offset: i32,
  ) -> Result<Vec<crate::graphql::document_audit::AdminDocumentAuditEntryType>> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    self.ensure_admin(ctx).await?;
    crate::graphql::document_audit::list_document_audit(
      state,
      filter.unwrap_or_default(),
      offset.max(0) as i64,
      limit.clamp(1, 500) as i64,
    )
    .await
  }

  /// Count document-domain audit evidence for the Admin Documents module.
  #[graphql(name = "adminDocumentAuditLogCount")]
  #[instrument(skip(self, ctx, filter))]
  async fn admin_document_audit_log_count(
    &self,
    ctx: &Context<'_>,
    filter: Option<crate::graphql::document_audit::AdminDocumentAuditFilterInput>,
  ) -> Result<i64> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    self.ensure_admin(ctx).await?;
    crate::graphql::document_audit::count_document_audit(state, filter.unwrap_or_default()).await
  }

  // ── Workspace search (P-AR-0-S03) ─────────────────────────────────────────

  /// Search workspaces by name (substring, case-insensitive).
  ///
  /// Powers the admin workspace-picker (`P-AR-0-S03`). When `ouId` is set,
  /// only workspaces linked to that OU are returned. When `excludeUnitId` is
  /// set, workspaces already linked to that OU are removed so add-pickers
  /// cannot offer duplicate links. `ouId` and `excludeUnitId` are mutually
  /// exclusive. `limit` is clamped to `[1, 50]` (default 20).
  ///
  /// Returns `id`, `name`, `ownerUserId`, `ownerEmail` (snapshot), and the
  /// full set of `linkedOuIds`.
  #[graphql(name = "adminSearchWorkspaces")]
  async fn admin_search_workspaces(
    &self,
    ctx: &Context<'_>,
    query: String,
    ou_id: Option<ID>,
    exclude_unit_id: Option<ID>,
    limit: Option<i32>,
  ) -> Result<Vec<WorkspaceSearchResult>> {
    workspaces::admin_search_workspaces(ctx, query, ou_id, exclude_unit_id, limit).await
  }

  // ── User search (P-AR-0-S02) ──────────────────────────────────────────────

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
    users::admin_search_users(ctx, query, features, exclude_unit_id, limit).await
  }

  // ── User OU memberships (P-AR-2-S02) ──────────────────────────────────────

  /// List all OU memberships for a single user.
  ///
  /// Powers the admin user-detail panel (`P-AR-2-S02`). Returns one row
  /// per `(unit, user)` membership including the OU snapshot (id, name,
  /// slug), the role within the OU, the membership source (manual / sync
  /// origin) and the join timestamp. Rows are ordered by OU name ASC.
  /// Empty list when the user has no memberships.
  #[graphql(name = "userOrganizationMemberships")]
  async fn user_organization_memberships(
    &self,
    ctx: &Context<'_>,
    user_id: ID,
  ) -> Result<Vec<UserOrganizationMembershipResult>> {
    organization::user_organization_memberships(ctx, user_id).await
  }

  /// Last known login timestamp for one user, derived from the auth session
  /// table. This intentionally stays read-only and admin-scoped because the
  /// Organization members tab only needs stale-login diagnostics.
  #[graphql(name = "userLastLoginAt")]
  async fn user_last_login_at(&self, ctx: &Context<'_>, user_id: ID) -> Result<Option<DateTime<Utc>>> {
    users::user_last_login_at(ctx, user_id).await
  }

  // ── Config changelog (legacy alias — backed by admin_audit_log) ───────────

  /// Configuration changelog.
  ///
  /// **Deprecated** — use `adminAuditLog(filter: { category: "config" })` instead.
  /// This resolver is kept for backwards compatibility with the existing admin UI.
  /// Internally it reads from `admin_audit_log` filtered to `category = "config"`.
  #[instrument(skip(self, ctx))]
  async fn config_changelog(
    &self,
    ctx: &Context<'_>,
    #[graphql(default = 50)] limit: i32,
    #[graphql(default = 0)] offset: i32,
  ) -> Result<Vec<crate::graphql::admin_config::ConfigChangelogEntryType>> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    self.ensure_admin(ctx).await?;
    crate::graphql::admin_config::load_config_changelog(state, Some(limit), Some(offset)).await
  }

  // ── Admin dashboard ───────────────────────────────────────────────────────

  /// Admin dashboard metrics (replaces flat-root `adminDashboard`).
  #[graphql(name = "adminDashboard")]
  async fn admin_dashboard(
    &self,
    ctx: &Context<'_>,
    input: Option<crate::graphql::AdminDashboardInput>,
  ) -> Result<crate::graphql::AdminDashboardType> {
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| "ApiState missing")?;
    self.ensure_admin(ctx).await?;
    crate::graphql::resolve_admin_dashboard(state, input).await
  }

  // ── Template registry queries ─────────────────────────────────────────────

  /// Read native workspace templates without importing or materializing sources.
  #[graphql(name = "workspaceTemplateSources")]
  async fn workspace_template_sources(
    &self,
    ctx: &Context<'_>,
    workspace_id: ID,
    #[graphql(default = 0)] skip: i32,
    #[graphql(default = 50)] take: i32,
  ) -> Result<crate::graphql::template_registry::WorkspaceTemplateSourcePageType> {
    templates::workspace_template_sources(ctx, workspace_id, skip, take).await
  }

  /// List template catalog entries (replaces `templateRegistry { templateCatalog(...) }`).
  #[graphql(name = "templateCatalog")]
  async fn template_catalog(
    &self,
    ctx: &Context<'_>,
    #[graphql(default = 0)] skip: i64,
    #[graphql(default = 20)] take: i64,
    status: Option<crate::graphql::template_registry::TemplateStatusType>,
    kind: Option<String>,
  ) -> Result<Vec<crate::graphql::template_registry::TemplateCatalogEntryType>> {
    templates::template_catalog(ctx, skip, take, status, kind).await
  }

  /// Count template catalog entries (replaces `templateRegistry { templateCatalogCount(...) }`).
  #[graphql(name = "templateCatalogCount")]
  async fn template_catalog_count(
    &self,
    ctx: &Context<'_>,
    status: Option<crate::graphql::template_registry::TemplateStatusType>,
    kind: Option<String>,
  ) -> Result<i64> {
    templates::template_catalog_count(ctx, status, kind).await
  }

  /// List revisions for a template (replaces `templateRegistry { templateRevisions(...) }`).
  #[graphql(name = "templateRevisions")]
  async fn template_revisions(
    &self,
    ctx: &Context<'_>,
    template_id: ID,
    #[graphql(default = 0)] skip: i64,
    #[graphql(default = 20)] take: i64,
  ) -> Result<Vec<crate::graphql::template_registry::TemplateRevisionType>> {
    templates::template_revisions(ctx, template_id, skip, take).await
  }

  /// List template assignments for a workspace (replaces `templateRegistry { templateAssignments(...) }`).
  #[graphql(name = "templateAssignments")]
  async fn template_assignments(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    #[graphql(default = 0)] skip: i64,
    #[graphql(default = 20)] take: i64,
  ) -> Result<Vec<crate::graphql::template_registry::WorkspaceTemplatePolicyType>> {
    templates::template_assignments(ctx, workspace_id, skip, take).await
  }

  /// List template instances for a workspace (replaces `templateRegistry { workspaceTemplateInstances(...) }`).
  #[graphql(name = "workspaceTemplateInstances")]
  async fn workspace_template_instances(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
  ) -> Result<Vec<crate::graphql::template_registry::WorkspaceTemplateInstanceType>> {
    templates::workspace_template_instances(ctx, workspace_id).await
  }

  /// List template jobs (replaces `templateRegistry { templateJobs(...) }`).
  #[graphql(name = "templateJobs")]
  async fn template_jobs(
    &self,
    ctx: &Context<'_>,
    #[graphql(default = 0)] skip: i64,
    #[graphql(default = 40)] take: i64,
  ) -> Result<Vec<crate::graphql::template_registry::TemplateJobType>> {
    templates::template_jobs(ctx, skip, take).await
  }

  /// List all template default policies (admin only).
  ///
  /// Returns every configured template default policy. Used by the
  /// Default-Policies admin tab (P125-TPL-A-06).
  #[graphql(name = "templateDefaultPolicies")]
  #[instrument(skip(self, ctx))]
  async fn template_default_policies(
    &self,
    ctx: &Context<'_>,
  ) -> Result<Vec<crate::graphql::template_registry::TemplateDefaultPolicyType>> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    self.ensure_admin(ctx).await?;
    let Some(service) = crate::graphql::template_registry::optional_template_registry(state).await else {
      return Ok(vec![]);
    };
    let policies = service
      .list_default_policies()
      .await
      .map_err(crate::graphql::utils::map_gql_error)?;
    info!(count = policies.len(), "template default policies listed via GraphQL");
    Ok(policies.into_iter().map(|p| p.into()).collect())
  }

  // ── Server directories ────────────────────────────────────────────────────

  /// Returns disk usage information for all server-managed directories.
  ///
  /// Each entry contains the path, whether it exists on the server filesystem,
  /// and current size/free-space metrics.  I/O is performed in blocking threads
  /// via `myoxus_infrastructure::disk` so this is safe under the async runtime.
  #[graphql(name = "serverDirectories")]
  pub async fn server_directories(&self, ctx: &Context<'_>) -> Result<Vec<ServerDirectory>> {
    logging::server_directories(ctx).await
  }

  // ── Storage Blob GC ───────────────────────────────────────────────────────

  /// Read-only Blob GC status, effective policy, current orphan breakdown by namespace,
  /// and most recent audited run summary.
  #[graphql(name = "blobGcStatus")]
  pub async fn blob_gc_status(&self, ctx: &Context<'_>) -> Result<AdminBlobGcStatusType> {
    storage_gc::blob_gc_status(ctx).await
  }

  /// Audited dry-run preview of Mark-and-Sweep Blob GC without deleting storage bytes or DB rows.
  #[graphql(name = "dryRunBlobGc")]
  pub async fn dry_run_blob_gc(
    &self,
    ctx: &Context<'_>,
    grace_period_hours: Option<i32>,
    batch_size: Option<i32>,
  ) -> Result<AdminBlobGcReportType> {
    storage_gc::dry_run_blob_gc(ctx, grace_period_hours, batch_size).await
  }

  /// Audited, explicitly confirmed execution of Mark-and-Sweep Blob GC (bytes deleted before DB metadata).
  #[graphql(name = "runBlobGc")]
  pub async fn run_blob_gc(
    &self,
    ctx: &Context<'_>,
    confirm: bool,
    grace_period_hours: Option<i32>,
    batch_size: Option<i32>,
  ) -> Result<AdminBlobGcReportType> {
    storage_gc::run_blob_gc(ctx, confirm, grace_period_hours, batch_size).await
  }

  // ─────────────────────────────────────────────────────────────────────────
  // MUTATIONS
  // ─────────────────────────────────────────────────────────────────────────

  // ── User mutations ────────────────────────────────────────────────────────

  /// Set/unset admin privilege for a user.
  #[instrument(skip(self, ctx))]
  async fn set_user_admin(&self, ctx: &Context<'_>, user_id: ID, is_admin: bool) -> Result<bool> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    self.ensure_admin(ctx).await?;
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
    users::create_user(ctx, input).await
  }

  /// Update a user (replaces flat-root `updateUser`).
  #[graphql(name = "updateUser")]
  async fn update_user(
    &self,
    ctx: &Context<'_>,
    id: String,
    input: crate::graphql::ManageUserInput,
  ) -> Result<crate::graphql::auth::UserType> {
    users::update_user(ctx, id, input).await
  }

  /// Delete a user (replaces flat-root `deleteUser`).
  #[graphql(name = "deleteUser")]
  #[instrument(skip(self, ctx))]
  async fn delete_user(&self, ctx: &Context<'_>, id: String) -> Result<crate::graphql::auth::DeleteAccount> {
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| "ApiState missing")?;
    self.ensure_admin(ctx).await?;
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
    self.ensure_admin(ctx).await?;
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
    self.ensure_admin(ctx).await?;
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
    self.ensure_admin(ctx).await?;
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
    users::update_user_features(ctx, id, features).await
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
    self.ensure_admin(ctx).await?;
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

  // ── Workspace mutations ───────────────────────────────────────────────────

  /// Add a user to a workspace directly with `Accepted` status (admin bypass — no invite flow).
  ///
  /// Owner changes remain a separate operation.
  #[graphql(name = "addWorkspaceMember")]
  async fn add_workspace_member(
    &self,
    ctx: &Context<'_>,
    workspace_id: ID,
    user_id: ID,
    role: Option<String>,
  ) -> Result<crate::graphql::auth::WorkspaceMemberType> {
    workspaces::add_workspace_member(ctx, workspace_id, user_id, role).await
  }

  /// Change a workspace member role from the admin surface.
  ///
  /// This is deliberately workspace-centric: the admin frontend only knows the
  /// workspace currently displayed in the drawer.
  #[graphql(name = "adminUpdateWorkspaceMemberRole")]
  async fn admin_update_workspace_member_role(
    &self,
    ctx: &Context<'_>,
    workspace_id: ID,
    user_id: ID,
    role: crate::graphql::auth::WorkspaceRole,
  ) -> Result<bool> {
    workspaces::admin_update_workspace_member_role(ctx, workspace_id, user_id, role).await
  }

  /// Remove a workspace member from the admin surface.
  ///
  /// Owners must be reassigned before they can disappear.
  #[graphql(name = "adminRemoveWorkspaceMember")]
  async fn admin_remove_workspace_member(&self, ctx: &Context<'_>, workspace_id: ID, user_id: ID) -> Result<bool> {
    workspaces::admin_remove_workspace_member(ctx, workspace_id, user_id).await
  }

  /// Reassign workspace ownership to another user (admin-only).
  #[graphql(name = "reassignWorkspaceOwner")]
  #[instrument(skip(self, ctx))]
  async fn reassign_workspace_owner(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    new_owner_id: String,
  ) -> Result<bool> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    self.ensure_admin(ctx).await?;
    let ws_id = Uuid::parse_str(&workspace_id).map_err(|_| async_graphql::Error::new("invalid workspace id"))?;
    let owner_id = Uuid::parse_str(&new_owner_id).map_err(|_| async_graphql::Error::new("invalid user id"))?;
    state
      .workspace()
      .reassign_owner(ws_id, owner_id)
      .await
      .map_err(crate::graphql::utils::map_gql_error)?;
    info!(workspace_id = %ws_id, new_owner_id = %owner_id, "workspace owner reassigned via admin panel");
    Ok(true)
  }

  /// Delete a workspace.
  async fn delete_workspace(&self, ctx: &Context<'_>, id: ID) -> Result<bool> {
    workspaces::delete_workspace(ctx, id).await
  }

  /// Update workspace metadata (replaces flat-root `adminUpdateWorkspace`).
  ///
  /// P112-QUOTA-C-05: Supports `storageQuotaMb` (primary, MB units) +
  /// `clearStorageQuota` flag with tri-state semantics that correctly handles
  /// clearing the override back to NULL.  The deprecated `storageQuotaBytes`
  /// field remains functional for backwards compatibility.
  ///
  /// A-04: Delegates persistence to the workspace service (Application layer)
  /// instead of executing raw SQL in the API resolver.
  #[graphql(name = "adminUpdateWorkspace")]
  async fn admin_update_workspace(
    &self,
    ctx: &Context<'_>,
    input: crate::graphql::workspace_types::AdminUpdateWorkspaceInput,
  ) -> Result<AdminWorkspaceType> {
    workspaces::admin_update_workspace(ctx, input).await
  }

  /// Add a feature to a workspace (replaces flat-root `addWorkspaceFeature`).
  #[graphql(name = "addWorkspaceFeature")]
  async fn add_workspace_feature(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    feature: crate::graphql::auth::FeatureType,
  ) -> Result<bool> {
    workspaces::add_workspace_feature(ctx, workspace_id, feature).await
  }

  /// Remove a feature from a workspace (replaces flat-root `removeWorkspaceFeature`).
  #[graphql(name = "removeWorkspaceFeature")]
  async fn remove_workspace_feature(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    feature: crate::graphql::auth::FeatureType,
  ) -> Result<bool> {
    workspaces::remove_workspace_feature(ctx, workspace_id, feature).await
  }

  // ── Search/reindex mutations ───────────────────────────────────────────────

  /// Trigger search reindex for a workspace (replaces flat-root `triggerWorkspaceReindex`).
  #[graphql(name = "triggerWorkspaceReindex")]
  async fn trigger_workspace_reindex(&self, ctx: &Context<'_>, workspace_id: ID) -> Result<bool> {
    workspaces::trigger_workspace_reindex(ctx, workspace_id).await
  }

  /// Trigger a full search reindex (replaces flat-root `triggerFullReindex`).
  #[graphql(name = "triggerFullReindex")]
  async fn trigger_full_reindex(&self, ctx: &Context<'_>) -> Result<bool> {
    workspaces::trigger_full_reindex(ctx).await
  }

  /// Clean up search embeddings for deleted (trashed) documents.
  ///
  /// Removes stale entries from `search_content` for docs whose `deleted_at`
  /// is set in the `docs` table.
  #[graphql(name = "triggerCleanupTrashedDocEmbeddings")]
  #[instrument(skip(self, ctx), level = "debug")]
  async fn trigger_cleanup_trashed_doc_embeddings(&self, ctx: &Context<'_>) -> Result<i32> {
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| "ApiState missing")?;
    self.ensure_admin(ctx).await?;
    let search = state
      .search_repository()
      .ok_or_else(|| async_graphql::Error::new("search repository not configured"))?;
    let deleted = search
      .cleanup_trashed_documents()
      .await
      .map_err(|error| async_graphql::Error::new(format!("failed to clean search content: {error}")))?;

    info!(deleted, "cleaned up trashed document search content");
    Ok(deleted as i32)
  }

  // ── Config mutations ──────────────────────────────────────────────────────

  async fn transcription_status(
    &self,
    ctx: &Context<'_>,
  ) -> Result<crate::graphql::transcription::AdminTranscriptionStatusType> {
    self.ensure_admin(ctx).await?;
    let state = ctx.data::<Arc<crate::state::ApiState>>()?;
    Ok(crate::graphql::transcription::admin_status(state).await)
  }

  /// Checks only saved configuration. No caller-selected endpoint or credential
  /// can make this privileged server operation probe a different destination.
  async fn check_transcription_connection(
    &self,
    ctx: &Context<'_>,
  ) -> Result<crate::graphql::transcription::AdminTranscriptionConnectionCheckType> {
    self.ensure_admin(ctx).await?;
    let state = ctx.data::<Arc<crate::state::ApiState>>()?;
    let service = state
      .transcription_service()
      .await
      .map_err(|error| async_graphql::Error::new(error.to_string()))?;
    Ok(service.check_connection().await.into())
  }

  /// Update admin config (replaces flat-root `adminUpdateConfig`).
  #[graphql(name = "adminUpdateConfig")]
  async fn admin_update_config(
    &self,
    ctx: &Context<'_>,
    updates: Vec<crate::graphql::UpdateAppConfigInput>,
  ) -> Result<crate::graphql::admin_config::AdminConfigUpdateResultType> {
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| "ApiState missing")?;
    let snapshot = crate::graphql::ensure_admin_snapshot_fn(ctx, state).await?;
    crate::graphql::admin_config::admin_update_config_result(state, snapshot.user.id, updates).await
  }

  /// Send a test email (replaces flat-root `sendTestEmail`).
  #[graphql(name = "sendTestEmail")]
  async fn send_test_email(&self, ctx: &Context<'_>, config: serde_json::Value) -> Result<bool> {
    logging::send_test_email(ctx, config).await
  }

  /// Test a generic OIDC provider config without returning secrets or raw claims.
  #[graphql(name = "testOidcProvider")]
  async fn test_oidc_provider(
    &self,
    ctx: &Context<'_>,
    config: serde_json::Value,
    #[graphql(name = "sampleClaims")] sample_claims: Option<serde_json::Value>,
  ) -> Result<AdminOidcProviderTestResult> {
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| "ApiState missing")?;
    let snapshot = crate::graphql::ensure_admin_snapshot_fn(ctx, state).await?;
    let provider_config: OAuthCustomProviderConfig = myoxus_contracts::oauth_config::decode_oauth_provider(config)
      .map_err(|error| async_graphql::Error::new(format!("invalid OIDC provider config: {error}")))?;
    tracing::info!(
      admin_user_id = %snapshot.user.id,
      "admin OIDC provider diagnostic test requested"
    );
    Ok(test_oidc_provider_config(provider_config, sample_claims, state.config.additional_ca.as_ref()).await)
  }

  /// Import SAML 2.0 IdP metadata from an uploaded XML document or HTTPS metadata URL.
  #[graphql(name = "importSamlIdpMetadata")]
  async fn import_saml_idp_metadata(
    &self,
    ctx: &Context<'_>,
    xml: Option<String>,
    url: Option<String>,
  ) -> Result<AdminSamlMetadataImportResult> {
    saml::import_saml_idp_metadata(ctx, xml, url).await
  }

  /// Run non-mutating SAML 2.0 SP diagnostics (config, certificates, SP keypair, metadata URL, OU mappings).
  #[graphql(name = "testSamlProvider")]
  async fn test_saml_provider(
    &self,
    ctx: &Context<'_>,
    config: Option<serde_json::Value>,
  ) -> Result<AdminSamlDiagnosticResult> {
    saml::test_saml_provider(ctx, config).await
  }

  /// List SCIM 2.0 bearer tokens (redacted metadata only; raw secrets are never returned).
  #[graphql(name = "scimTokens")]
  async fn scim_tokens(&self, ctx: &Context<'_>) -> Result<Vec<AdminScimToken>> {
    scim::list_scim_tokens(ctx).await
  }

  /// Create a new hashed SCIM 2.0 bearer token; plaintext secret is returned strictly once.
  #[graphql(name = "createScimToken")]
  async fn create_scim_token(&self, ctx: &Context<'_>, label: String) -> Result<AdminScimTokenSecret> {
    scim::create_scim_token(ctx, label).await
  }

  /// Rotate an existing SCIM 2.0 bearer token, revoking the previous secret and issuing a replacement.
  #[graphql(name = "rotateScimToken")]
  async fn rotate_scim_token(&self, ctx: &Context<'_>, id: ID) -> Result<AdminScimTokenSecret> {
    scim::rotate_scim_token(ctx, id).await
  }

  /// Revoke an active SCIM 2.0 bearer token immediately.
  #[graphql(name = "revokeScimToken")]
  async fn revoke_scim_token(&self, ctx: &Context<'_>, id: ID) -> Result<AdminScimToken> {
    scim::revoke_scim_token(ctx, id).await
  }

  /// Probe chat, tool-calling, and vision capabilities of one Copilot provider/model.
  #[graphql(name = "testCopilotProvider")]
  async fn test_copilot_provider(
    &self,
    ctx: &Context<'_>,
    input: AdminCopilotProviderTestInput,
  ) -> Result<AdminCopilotProviderTestResult> {
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| "ApiState missing")?;
    let snapshot = crate::graphql::ensure_admin_snapshot_fn(ctx, state).await?;
    tracing::info!(
      admin_user_id = %snapshot.user.id,
      provider_id = %input.provider_id,
      model = %input.model,
      "admin copilot provider capability test requested"
    );
    test_copilot_provider_capabilities(state, input).await
  }

  // ── Logging mutations ─────────────────────────────────────────────────────

  /// Update log module level (replaces flat-root `updateLogModuleLevel`).
  #[graphql(name = "updateLogModuleLevel")]
  async fn update_log_module_level(
    &self,
    ctx: &Context<'_>,
    input: crate::graphql::UpdateLogModuleLevelInput,
  ) -> Result<crate::graphql::GqlLogModuleLevel> {
    logging::update_log_module_level(ctx, input).await
  }

  /// Reset all log levels (replaces flat-root `resetLogLevels`).
  #[graphql(name = "resetLogLevels")]
  async fn reset_log_levels(&self, ctx: &Context<'_>) -> Result<Vec<crate::graphql::GqlLogModuleLevel>> {
    logging::reset_log_levels(ctx).await
  }

  /// Apply a log preset (replaces flat-root `applyLogPreset`).
  #[graphql(name = "applyLogPreset")]
  async fn apply_log_preset(
    &self,
    ctx: &Context<'_>,
    preset: String,
  ) -> Result<Vec<crate::graphql::GqlLogModuleLevel>> {
    logging::apply_log_preset(ctx, preset).await
  }

  /// Update log output config (replaces flat-root `updateLogOutput`).
  #[graphql(name = "updateLogOutput")]
  async fn update_log_output(
    &self,
    ctx: &Context<'_>,
    input: crate::graphql::UpdateLogOutputInput,
  ) -> Result<crate::graphql::GqlLogOutputConfig> {
    logging::update_log_output(ctx, input).await
  }

  // ── Template registry mutations ───────────────────────────────────────────

  /// Import a template bundle (replaces `templateRegistry { importTemplate(...) }`).
  #[graphql(name = "importTemplate")]
  async fn import_template(
    &self,
    ctx: &Context<'_>,
    file: Upload,
  ) -> Result<crate::graphql::template_registry::TemplateImportResultType> {
    templates::import_template(ctx, file).await
  }

  /// Publish a template revision (replaces `templateRegistry { publishRevision(...) }`).
  #[graphql(name = "publishRevision")]
  async fn publish_revision(
    &self,
    ctx: &Context<'_>,
    revision_id: ID,
  ) -> Result<crate::graphql::template_registry::TemplateRevisionType> {
    templates::publish_revision(ctx, revision_id).await
  }

  /// Assign a template to a workspace (replaces `templateRegistry { assignTemplateToWorkspace(...) }`).
  #[graphql(name = "assignTemplateToWorkspace")]
  async fn assign_template_to_workspace(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    template_id: ID,
    selection_mode: crate::graphql::template_registry::SelectionModeType,
    selected_revision_id: Option<ID>,
    provisioning_mode: crate::graphql::template_registry::ProvisioningModeType,
  ) -> Result<crate::graphql::template_registry::WorkspaceTemplatePolicyType> {
    templates::assign_template_to_workspace(
      ctx,
      workspace_id,
      template_id,
      selection_mode,
      selected_revision_id,
      provisioning_mode,
    )
    .await
  }

  /// Apply a selected usable revision to an existing manual-update assignment.
  #[graphql(name = "applyTemplateManualUpdate")]
  async fn apply_template_manual_update(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    template_id: ID,
    revision_id: ID,
  ) -> Result<crate::graphql::template_registry::WorkspaceTemplateInstanceType> {
    templates::apply_template_manual_update(ctx, workspace_id, template_id, revision_id).await
  }

  /// Remove a template assignment (replaces `templateRegistry { removeTemplateAssignment(...) }`).
  #[graphql(name = "removeTemplateAssignment")]
  async fn remove_template_assignment(&self, ctx: &Context<'_>, policy_id: ID) -> Result<bool> {
    templates::remove_template_assignment(ctx, policy_id).await
  }

  /// Trigger template reconcile for a workspace (replaces `templateRegistry { triggerReconcile(...) }`).
  #[graphql(name = "triggerReconcile")]
  async fn trigger_reconcile(&self, ctx: &Context<'_>, workspace_id: String) -> Result<bool> {
    templates::trigger_reconcile(ctx, workspace_id).await
  }

  /// Retire a template assignment (replaces `templateRegistry { retireTemplateAssignment(...) }`).
  #[graphql(name = "retireTemplateAssignment")]
  async fn retire_template_assignment(&self, ctx: &Context<'_>, policy_id: ID) -> Result<bool> {
    templates::retire_template_assignment(ctx, policy_id).await
  }

  /// Archive a template (replaces `templateRegistry { archiveTemplate(...) }`).
  #[graphql(name = "archiveTemplate")]
  async fn archive_template(
    &self,
    ctx: &Context<'_>,
    template_id: ID,
  ) -> Result<crate::graphql::template_registry::TemplateCatalogEntryType> {
    templates::archive_template(ctx, template_id).await
  }

  /// Disable a template (replaces `templateRegistry { disableTemplate(...) }`).
  #[graphql(name = "disableTemplate")]
  async fn disable_template(
    &self,
    ctx: &Context<'_>,
    template_id: ID,
  ) -> Result<crate::graphql::template_registry::TemplateCatalogEntryType> {
    templates::disable_template(ctx, template_id).await
  }

  /// Enable a template (replaces `templateRegistry { enableTemplate(...) }`).
  #[graphql(name = "enableTemplate")]
  async fn enable_template(
    &self,
    ctx: &Context<'_>,
    template_id: ID,
  ) -> Result<crate::graphql::template_registry::TemplateCatalogEntryType> {
    templates::enable_template(ctx, template_id).await
  }

  /// Export a revision's metadata (replaces `templateRegistry { exportRevision(...) }`).
  #[graphql(name = "exportRevision")]
  async fn export_revision(
    &self,
    ctx: &Context<'_>,
    revision_id: ID,
  ) -> Result<crate::graphql::template_registry::TemplateRevisionType> {
    templates::export_revision(ctx, revision_id).await
  }

  /// Trigger drift scan for a workspace (replaces `templateRegistry { triggerDriftScan(...) }`).
  #[graphql(name = "triggerDriftScan")]
  async fn trigger_drift_scan(&self, ctx: &Context<'_>, workspace_id: String) -> Result<bool> {
    templates::trigger_drift_scan(ctx, workspace_id).await
  }

  // ── P103-B-04: Doc cache flush mutations ──────────────────────────────────

  /// Flush the doc snapshot Redis cache.
  ///
  /// Deletes all `doc_snapshot:*` keys in Redis. Returns the number of
  /// deleted keys (or 0 when the cache is not configured). Requires admin.
  #[graphql(name = "adminFlushDocSnapshotCache")]
  async fn admin_flush_doc_snapshot_cache(&self, ctx: &Context<'_>) -> Result<i32> {
    doc_metadata::admin_flush_doc_snapshot_cache(ctx).await
  }

  /// Flush the doc metadata Redis cache.
  ///
  /// Deletes all `doc_meta:*` keys in Redis. Returns the number of deleted
  /// keys. Requires admin.
  #[graphql(name = "adminFlushDocMetadataCache")]
  async fn admin_flush_doc_metadata_cache(&self, ctx: &Context<'_>) -> Result<i32> {
    doc_metadata::admin_flush_doc_metadata_cache(ctx).await
  }

  /// Flush the canonical document metadata projection Redis cache.
  ///
  /// Deletes all `doc_metadata_projection:*` keys in Redis. Returns the number
  /// of deleted keys. Requires admin.
  #[graphql(name = "adminFlushDocMetadataProjectionCache")]
  async fn admin_flush_doc_metadata_projection_cache(&self, ctx: &Context<'_>) -> Result<i32> {
    doc_metadata::admin_flush_doc_metadata_projection_cache(ctx).await
  }

  /// Flush all doc Redis caches (snapshot, metadata, timestamps, compaction
  /// locks). Returns the total number of deleted keys. Requires admin.
  #[graphql(name = "adminFlushAllDocCaches")]
  async fn admin_flush_all_doc_caches(&self, ctx: &Context<'_>) -> Result<i32> {
    doc_metadata::admin_flush_all_doc_caches(ctx).await
  }

  // ─── Builtin Template Bridge admin mutations (P125-TPL-S-04) ────────────

  /// Bump the builder_version of a builtin template slug.
  ///
  /// The shared owner commits one increment and attempts a reconcile hint.
  /// Returns the current version and target count, not delivery acknowledgements.
  #[graphql(name = "bumpBuilderVersion")]
  async fn bump_builder_version(
    &self,
    ctx: &Context<'_>,
    slug: String,
  ) -> Result<crate::graphql::template_registry::BumpBuilderVersionResult> {
    templates::bump_builder_version(ctx, slug).await
  }

  /// Set a template default policy (admin only).
  ///
  /// Creates or updates the template catalog policy that drives
  /// automatic seeding of new workspaces.
  #[graphql(name = "setTemplateDefaultPolicy")]
  async fn set_template_default_policy(
    &self,
    ctx: &Context<'_>,
    input: crate::graphql::template_registry::SetTemplateDefaultPolicyInput,
  ) -> Result<bool> {
    templates::set_template_default_policy(ctx, input).await
  }

  /// Set a per-workspace builtin-template override from the admin surface.
  ///
  /// The workspace-facing mutation is intentionally not used by the
  /// adminfrontend: operator actions must run through the AdminRoot auth
  /// contract and must not depend on the admin user being a member of the
  /// target workspace.
  #[graphql(name = "setWorkspaceTemplateOverride")]
  async fn set_workspace_template_override(
    &self,
    ctx: &Context<'_>,
    input: crate::graphql::template_registry::SetWorkspaceTemplateOverrideInput,
  ) -> Result<bool> {
    templates::set_workspace_template_override(ctx, input).await
  }

  /// Update category/tags of a builtin template (admin only).
  ///
  /// Title/description/slug are locked for builtins — only category and tags
  /// are writable (§6.4 of the design doc).
  #[graphql(name = "updateBuiltinTemplateMetadata")]
  #[instrument(skip(self, ctx))]
  async fn update_builtin_template_metadata(
    &self,
    ctx: &Context<'_>,
    template_id: ID,
    category: Option<String>,
    tags: Option<Vec<String>>,
  ) -> Result<crate::graphql::template_registry::TemplateCatalogEntryType> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    let user_id = self.ensure_admin_user_id(ctx).await?;
    let service = crate::graphql::template_registry::require_template_registry(state).await?;
    let tid = Uuid::parse_str(template_id.as_str()).map_err(|_| "invalid template_id")?;
    let entry = service
      .update_builtin_metadata(tid, category, tags, Some(user_id))
      .await
      .map_err(crate::graphql::utils::map_gql_error)?;
    Ok(self::templates::catalog_entry_type_with_kind(service, entry).await)
  }

  // ── Organization (admin surface) ───────────────────────────────────────────
  // All methods delegate to the dedicated `OrganizationQueryRoot` /
  // `OrganizationMutationRoot` implementations in
  // `crate::graphql::organization`. They are mounted here so the admin sub-
  // root remains the single GraphQL entry-point for the organization
  // management surface (§Paket D of `docs/dev/server/organization-management.md`).

  async fn organization(&self, ctx: &Context<'_>) -> Result<crate::graphql::organization::OrganizationType> {
    crate::graphql::organization::OrganizationQueryRoot
      .organization(ctx)
      .await
  }

  async fn organization_units(
    &self,
    ctx: &Context<'_>,
    status: Option<crate::graphql::organization::OrganizationUnitStatusEnum>,
  ) -> Result<Vec<crate::graphql::organization::OrganizationUnitTypeOutput>> {
    crate::graphql::organization::OrganizationQueryRoot
      .organization_units(ctx, status)
      .await
  }

  async fn organization_unit(
    &self,
    ctx: &Context<'_>,
    id: ID,
  ) -> Result<Option<crate::graphql::organization::OrganizationUnitTypeOutput>> {
    crate::graphql::organization::OrganizationQueryRoot
      .organization_unit(ctx, id)
      .await
  }

  async fn organization_unit_types(
    &self,
    ctx: &Context<'_>,
    include_inactive: Option<bool>,
  ) -> Result<Vec<crate::graphql::organization::OrganizationUnitTypeType>> {
    crate::graphql::organization::OrganizationQueryRoot
      .organization_unit_types(ctx, include_inactive)
      .await
  }

  async fn organization_unit_members(
    &self,
    ctx: &Context<'_>,
    unit_id: ID,
    role: Option<crate::graphql::organization::OrganizationUnitRoleEnum>,
  ) -> Result<Vec<crate::graphql::organization::OrganizationUnitMemberType>> {
    crate::graphql::organization::OrganizationQueryRoot
      .organization_unit_members(ctx, unit_id, role)
      .await
  }

  async fn organization_unit_workspaces(
    &self,
    ctx: &Context<'_>,
    unit_id: ID,
  ) -> Result<Vec<crate::graphql::organization::OrganizationUnitWorkspaceType>> {
    crate::graphql::organization::OrganizationQueryRoot
      .organization_unit_workspaces(ctx, unit_id)
      .await
  }

  async fn workspace_organization_unit_workspaces(
    &self,
    ctx: &Context<'_>,
    workspace_id: ID,
  ) -> Result<Vec<crate::graphql::organization::OrganizationUnitWorkspaceType>> {
    crate::graphql::organization::OrganizationQueryRoot
      .workspace_organization_unit_workspaces(ctx, workspace_id)
      .await
  }

  async fn organization_policy(
    &self,
    ctx: &Context<'_>,
  ) -> Result<crate::graphql::organization::OrganizationPolicyType> {
    crate::graphql::organization::OrganizationQueryRoot
      .organization_policy(ctx)
      .await
  }

  async fn organization_project_requests(
    &self,
    ctx: &Context<'_>,
    status: Option<crate::graphql::organization::ProjectRequestStatusEnum>,
  ) -> Result<Vec<crate::graphql::organization::OrganizationProjectRequestType>> {
    crate::graphql::organization::OrganizationQueryRoot
      .organization_project_requests(ctx, status)
      .await
  }

  async fn update_organization(
    &self,
    ctx: &Context<'_>,
    input: crate::graphql::organization::UpdateOrganizationInput,
  ) -> Result<crate::graphql::organization::OrganizationType> {
    crate::graphql::organization::OrganizationMutationRoot
      .update_organization(ctx, input)
      .await
  }

  async fn upsert_organization_unit_type(
    &self,
    ctx: &Context<'_>,
    input: crate::graphql::organization::UpsertOrganizationUnitTypeInput,
  ) -> Result<crate::graphql::organization::OrganizationUnitTypeType> {
    crate::graphql::organization::OrganizationMutationRoot
      .upsert_organization_unit_type(ctx, input)
      .await
  }

  async fn deactivate_organization_unit_type(&self, ctx: &Context<'_>, id: ID) -> Result<bool> {
    crate::graphql::organization::OrganizationMutationRoot
      .deactivate_organization_unit_type(ctx, id)
      .await
  }

  async fn upsert_organization_unit(
    &self,
    ctx: &Context<'_>,
    input: crate::graphql::organization::UpsertOrganizationUnitInput,
  ) -> Result<crate::graphql::organization::OrganizationUnitTypeOutput> {
    crate::graphql::organization::OrganizationMutationRoot
      .upsert_organization_unit(ctx, input)
      .await
  }

  async fn set_organization_unit_parent(
    &self,
    ctx: &Context<'_>,
    unit_id: ID,
    parent_unit_id: Option<ID>,
  ) -> Result<bool> {
    crate::graphql::organization::OrganizationMutationRoot
      .set_organization_unit_parent(ctx, unit_id, parent_unit_id)
      .await
  }

  async fn deactivate_organization_unit(&self, ctx: &Context<'_>, id: ID) -> Result<bool> {
    crate::graphql::organization::OrganizationMutationRoot
      .deactivate_organization_unit(ctx, id)
      .await
  }

  async fn set_organization_unit_status(
    &self,
    ctx: &Context<'_>,
    id: ID,
    status: crate::graphql::organization::OrganizationUnitStatusEnum,
  ) -> Result<crate::graphql::organization::OrganizationUnitTypeOutput> {
    crate::graphql::organization::OrganizationMutationRoot
      .set_organization_unit_status(ctx, id, status)
      .await
  }

  async fn organization_unit_deletion_preview(
    &self,
    ctx: &Context<'_>,
    id: ID,
  ) -> Result<crate::graphql::organization_lifecycle::OrganizationUnitDeletionPreviewType> {
    crate::graphql::organization::OrganizationMutationRoot
      .organization_unit_deletion_preview(ctx, id)
      .await
  }

  async fn delete_organization_unit_permanently(
    &self,
    ctx: &Context<'_>,
    id: ID,
    confirmed_name: String,
    preview_revision: DateTime<Utc>,
  ) -> Result<bool> {
    crate::graphql::organization::OrganizationMutationRoot
      .delete_organization_unit_permanently(ctx, id, confirmed_name, preview_revision)
      .await
  }

  async fn update_organization_policy(
    &self,
    ctx: &Context<'_>,
    input: crate::graphql::organization::UpdateOrganizationPolicyInput,
  ) -> Result<crate::graphql::organization::OrganizationPolicyType> {
    crate::graphql::organization::OrganizationMutationRoot
      .update_organization_policy(ctx, input)
      .await
  }

  async fn set_user_manager_feature(&self, ctx: &Context<'_>, user_id: ID, enabled: bool) -> Result<bool> {
    crate::graphql::organization::OrganizationMutationRoot
      .set_user_manager_feature(ctx, user_id, enabled)
      .await
  }

  async fn assign_organization_manager(
    &self,
    ctx: &Context<'_>,
    input: crate::graphql::organization::AssignOrganizationManagerInput,
  ) -> Result<crate::graphql::organization::OrganizationUnitMemberType> {
    crate::graphql::organization::OrganizationMutationRoot
      .assign_organization_manager(ctx, input)
      .await
  }

  async fn unassign_organization_manager(&self, ctx: &Context<'_>, unit_id: ID, user_id: ID) -> Result<bool> {
    crate::graphql::organization::OrganizationMutationRoot
      .unassign_organization_manager(ctx, unit_id, user_id)
      .await
  }

  async fn assign_organization_unit_workspace(
    &self,
    ctx: &Context<'_>,
    input: crate::graphql::organization::AssignOrganizationUnitWorkspaceInput,
  ) -> Result<bool> {
    crate::graphql::organization::OrganizationMutationRoot
      .assign_organization_unit_workspace(ctx, input)
      .await
  }

  async fn unassign_organization_unit_workspace(
    &self,
    ctx: &Context<'_>,
    unit_id: ID,
    workspace_id: ID,
    relationship: crate::graphql::organization::OrganizationUnitWorkspaceRelationshipEnum,
  ) -> Result<bool> {
    crate::graphql::organization::OrganizationMutationRoot
      .unassign_organization_unit_workspace(ctx, unit_id, workspace_id, relationship)
      .await
  }

  async fn decide_organization_project_request(
    &self,
    ctx: &Context<'_>,
    id: ID,
    new_status: crate::graphql::organization::ProjectRequestStatusEnum,
  ) -> Result<bool> {
    crate::graphql::organization::OrganizationMutationRoot
      .decide_organization_project_request(ctx, id, new_status)
      .await
  }

  // ── Organization Import / Export ───────────────────────────────────────────

  async fn organization_export(
    &self,
    ctx: &Context<'_>,
  ) -> Result<crate::graphql::organization::OrganizationExportType> {
    crate::graphql::organization::OrganizationImportExportRoot
      .organization_export(ctx)
      .await
  }

  async fn organization_import_dry_run(
    &self,
    ctx: &Context<'_>,
    input: crate::graphql::organization::OrganizationImportInput,
  ) -> Result<crate::graphql::organization::OrganizationImportPreviewType> {
    crate::graphql::organization::OrganizationImportExportRoot
      .organization_import_dry_run(ctx, input)
      .await
  }

  async fn organization_import_apply(
    &self,
    ctx: &Context<'_>,
    input: crate::graphql::organization::OrganizationImportInput,
  ) -> Result<crate::graphql::organization::OrganizationImportPreviewType> {
    crate::graphql::organization::OrganizationImportExportRoot
      .organization_import_apply(ctx, input)
      .await
  }
}

impl AdminRoot {
  /// Verify that the session user is an admin; return `ActionForbidden` otherwise.
  pub async fn ensure_admin(&self, ctx: &Context<'_>) -> Result<()> {
    helpers::ensure_admin(ctx).await
  }

  /// Verify admin and return user ID.
  async fn ensure_admin_user_id(&self, ctx: &Context<'_>) -> Result<Uuid> {
    helpers::ensure_admin_user_id(ctx).await
  }
}
