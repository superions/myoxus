// SPDX-License-Identifier: AGPL-3.0-or-later
//! Admin GraphQL configuration, CA-bundle, logging, cache-tuning, and provider-test root (`AdminConfigRoot`).

use std::sync::Arc;

use async_graphql::{Context, Object, Result, Upload};
use tracing::instrument;

use crate::config::OAuthCustomProviderConfig;
use crate::state::ApiState;

use super::helpers::{test_copilot_provider_capabilities, test_oidc_provider_config};
use super::types::{AdminCopilotProviderTestInput, AdminCopilotProviderTestResult, AdminOidcProviderTestResult};

// Merged into `AdminRoot` via `MergedObject`.
#[derive(Default)]
pub(super) struct AdminConfigRoot;

#[Object]
impl AdminConfigRoot {
  /// Admin config schema (replaces flat-root `adminConfigSchema`).
  #[graphql(name = "adminConfigSchema")]
  async fn admin_config_schema(
    &self,
    ctx: &Context<'_>,
  ) -> Result<crate::graphql::admin_config::AdminConfigSnapshotType> {
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| "ApiState missing")?;
    super::helpers::ensure_admin(ctx).await?;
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
    super::helpers::ensure_admin(ctx).await?;
    // The shared app-config cache also serves sparse effective-config
    // projections and therefore cannot represent this complete Admin
    // contract. Always compose startup values with canonical DB overrides at
    // this boundary so stale or partial cache entries cannot become fake
    // modules and disable the entire settings surface.
    let config = crate::graphql::admin_config::load_admin_config_json(state).await?;
    let snapshot = crate::graphql::admin_config::build_admin_config_values_snapshot(&config);
    crate::graphql::admin_config::attach_effective_config_fields(state, snapshot).await
  }

  /// Inspect current CA file bytes and the separately loaded startup snapshot.
  async fn admin_ca_bundle_status(
    &self,
    ctx: &Context<'_>,
  ) -> Result<crate::graphql::admin_config::AdminCaBundleStatus> {
    super::helpers::ensure_admin(ctx).await?;
    let state = ctx.data::<Arc<ApiState>>()?;
    crate::graphql::admin_config::ca_bundle_status(state).await
  }

  /// Validate and atomically apply additional trust. This never reloads running transports.
  async fn admin_apply_ca_bundle(
    &self,
    ctx: &Context<'_>,
    file: Upload,
  ) -> Result<crate::graphql::admin_config::AdminCaBundleStatus> {
    super::organization::admin_apply_ca_bundle(ctx, file).await
  }

  async fn admin_restore_ca_bundle(
    &self,
    ctx: &Context<'_>,
  ) -> Result<crate::graphql::admin_config::AdminCaBundleStatus> {
    super::helpers::ensure_admin(ctx).await?;
    let state = ctx.data::<Arc<ApiState>>()?;
    crate::graphql::admin_config::manage_ca_bundle(
      ctx,
      state,
      myoxus_infrastructure::tls::bundle_management::BundleAction::Restore,
      "config.tls.ca.restore",
    )
    .await
  }

  async fn admin_remove_ca_bundle(
    &self,
    ctx: &Context<'_>,
  ) -> Result<crate::graphql::admin_config::AdminCaBundleStatus> {
    super::helpers::ensure_admin(ctx).await?;
    let state = ctx.data::<Arc<ApiState>>()?;
    crate::graphql::admin_config::manage_ca_bundle(
      ctx,
      state,
      myoxus_infrastructure::tls::bundle_management::BundleAction::Remove,
      "config.tls.ca.remove",
    )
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
    super::helpers::ensure_admin(ctx).await?;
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
    super::helpers::ensure_admin(ctx).await?;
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
    super::helpers::ensure_admin(ctx).await?;
    crate::graphql::resolve_admin_cache_tuning_history(state, cache_name, hours).await
  }

  /// Admin logging config (replaces flat-root `loggingConfig`).
  #[graphql(name = "loggingConfig")]
  async fn logging_config(&self, ctx: &Context<'_>) -> Result<crate::graphql::GqlLoggingConfig> {
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| "ApiState missing")?;
    super::helpers::ensure_admin(ctx).await?;
    crate::graphql::resolve_logging_config(state).await
  }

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
    super::helpers::ensure_admin(ctx).await?;
    crate::graphql::admin_config::load_config_changelog(state, Some(limit), Some(offset)).await
  }

  async fn transcription_status(
    &self,
    ctx: &Context<'_>,
  ) -> Result<crate::graphql::transcription::AdminTranscriptionStatusType> {
    super::helpers::ensure_admin(ctx).await?;
    let state = ctx.data::<Arc<crate::state::ApiState>>()?;
    Ok(crate::graphql::transcription::admin_status(state).await)
  }

  /// Checks only saved configuration. No caller-selected endpoint or credential
  /// can make this privileged server operation probe a different destination.
  async fn check_transcription_connection(
    &self,
    ctx: &Context<'_>,
  ) -> Result<crate::graphql::transcription::AdminTranscriptionConnectionCheckType> {
    super::helpers::ensure_admin(ctx).await?;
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
    super::logging::send_test_email(ctx, config).await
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

  /// Update log module level (replaces flat-root `updateLogModuleLevel`).
  #[graphql(name = "updateLogModuleLevel")]
  async fn update_log_module_level(
    &self,
    ctx: &Context<'_>,
    input: crate::graphql::UpdateLogModuleLevelInput,
  ) -> Result<crate::graphql::GqlLogModuleLevel> {
    super::logging::update_log_module_level(ctx, input).await
  }

  /// Reset all log levels (replaces flat-root `resetLogLevels`).
  #[graphql(name = "resetLogLevels")]
  async fn reset_log_levels(&self, ctx: &Context<'_>) -> Result<Vec<crate::graphql::GqlLogModuleLevel>> {
    super::logging::reset_log_levels(ctx).await
  }

  /// Apply a log preset (replaces flat-root `applyLogPreset`).
  #[graphql(name = "applyLogPreset")]
  async fn apply_log_preset(
    &self,
    ctx: &Context<'_>,
    preset: String,
  ) -> Result<Vec<crate::graphql::GqlLogModuleLevel>> {
    super::logging::apply_log_preset(ctx, preset).await
  }

  /// Update log output config (replaces flat-root `updateLogOutput`).
  #[graphql(name = "updateLogOutput")]
  async fn update_log_output(
    &self,
    ctx: &Context<'_>,
    input: crate::graphql::UpdateLogOutputInput,
  ) -> Result<crate::graphql::GqlLogOutputConfig> {
    super::logging::update_log_output(ctx, input).await
  }
}
