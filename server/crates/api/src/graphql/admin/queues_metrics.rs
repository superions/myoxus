// SPDX-License-Identifier: AGPL-3.0-or-later
//! Admin Git token rotation, server info, and queue job inspection GraphQL resolvers.

use std::sync::Arc;

use async_graphql::{Context, Result};
use tracing::instrument;
use uuid::Uuid;

use crate::state::ApiState;

use super::helpers::ensure_admin;
use super::storage_gc::{AdminBlobGcReportType, AdminBlobGcStatusType};
use super::types::{
  AdminMetricsFlushResultType, AdminMetricsStatusType, AdminQueueJobsType, AdminQueueMutationResultType,
  AdminQueueStatusType, AdminServerInfoType, AdminTelemetryFlushResultType, AdminTelemetryStatusType, ServerDirectory,
};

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
  // Re-use the canonical cached server_config projection directly.
  let base = crate::graphql::auth::queries::resolve_server_config(ctx).await?;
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

// Merged into `AdminRoot` via `MergedObject`.
#[derive(Default)]
pub(super) struct AdminOpsRoot;

#[async_graphql::Object]
impl AdminOpsRoot {
  #[graphql(name = "gitTokenRotationProviders")]
  async fn git_token_rotation_providers(
    &self,
    ctx: &Context<'_>,
  ) -> Result<Vec<crate::graphql::git_sync::GitTokenRotationProviderType>> {
    self::git_token_rotation_providers(ctx).await
  }

  #[graphql(name = "gitTokenRotationStatus")]
  async fn git_token_rotation_status(
    &self,
    ctx: &Context<'_>,
    profile_id: String,
  ) -> Result<Option<crate::graphql::git_sync::GitTokenRotationStatusType>> {
    self::git_token_rotation_status(ctx, profile_id).await
  }

  #[graphql(name = "configureGitTokenRotation")]
  async fn configure_git_token_rotation(
    &self,
    ctx: &Context<'_>,
    input: crate::graphql::git_sync::ConfigureGitTokenRotationInput,
  ) -> Result<crate::graphql::git_sync::GitTokenRotationStatusType> {
    self::configure_git_token_rotation(ctx, input).await
  }

  #[graphql(name = "runGitTokenRotationNow")]
  async fn run_git_token_rotation_now(
    &self,
    ctx: &Context<'_>,
    profile_id: String,
  ) -> Result<crate::graphql::git_sync::GitTokenRotationStatusType> {
    self::run_git_token_rotation_now(ctx, profile_id).await
  }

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
    self::server_info(ctx).await
  }

  /// Metrics runtime state for the System > Metrics admin tab.
  #[graphql(name = "metricsStatus")]
  #[instrument(skip(self, ctx), level = "debug")]
  async fn metrics_status(&self, ctx: &Context<'_>) -> Result<AdminMetricsStatusType> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    super::helpers::ensure_admin(ctx).await?;
    crate::admin_runtime_status::metrics_status_snapshot(state.as_ref())
      .await
      .try_into()
  }

  /// Trigger an immediate metrics flush in the running API process.
  #[graphql(name = "flushMetrics")]
  #[instrument(skip(self, ctx), level = "debug")]
  async fn flush_metrics(&self, ctx: &Context<'_>) -> Result<AdminMetricsFlushResultType> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    super::helpers::ensure_admin(ctx).await?;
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
    super::helpers::ensure_admin(ctx).await?;
    crate::admin_runtime_status::telemetry_status_snapshot(state.as_ref())
      .await
      .try_into()
  }

  /// Trigger an immediate telemetry flush in the running API process.
  #[graphql(name = "flushTelemetry")]
  #[instrument(skip(self, ctx), level = "debug")]
  async fn flush_telemetry(&self, ctx: &Context<'_>) -> Result<AdminTelemetryFlushResultType> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    super::helpers::ensure_admin(ctx).await?;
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
    super::helpers::ensure_admin(ctx).await?;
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
    self::queue_jobs(ctx, queue_name, status, cursor, limit).await
  }

  /// Pause one queue.
  #[graphql(name = "pauseQueue")]
  #[instrument(skip(self, ctx), level = "debug")]
  async fn pause_queue(&self, ctx: &Context<'_>, queue_name: String) -> Result<AdminQueueMutationResultType> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    super::helpers::ensure_admin(ctx).await?;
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
    super::helpers::ensure_admin(ctx).await?;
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
    super::helpers::ensure_admin(ctx).await?;
    Ok(crate::admin_queue::pause_all_queues(state.as_ref()).await.into())
  }

  /// Resume every known queue.
  #[graphql(name = "resumeAllQueues")]
  #[instrument(skip(self, ctx), level = "debug")]
  async fn resume_all_queues(&self, ctx: &Context<'_>) -> Result<AdminQueueMutationResultType> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    super::helpers::ensure_admin(ctx).await?;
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
    super::helpers::ensure_admin(ctx).await?;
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
    super::helpers::ensure_admin(ctx).await?;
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
    super::helpers::ensure_admin(ctx).await?;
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
    super::helpers::ensure_admin(ctx).await?;
    crate::admin_queue::promote_job(state.as_ref(), &queue_name, &job_id)
      .await
      .map(Into::into)
      .map_err(async_graphql::Error::new)
  }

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
    super::helpers::ensure_admin(ctx).await?;
    crate::graphql::resolve_admin_dashboard(state, input).await
  }

  /// Returns disk usage information for all server-managed directories.
  ///
  /// Each entry contains the path, whether it exists on the server filesystem,
  /// and current size/free-space metrics.  I/O is performed in blocking threads
  /// via `myoxus_infrastructure::disk` so this is safe under the async runtime.
  #[graphql(name = "serverDirectories")]
  pub async fn server_directories(&self, ctx: &Context<'_>) -> Result<Vec<ServerDirectory>> {
    super::logging::server_directories(ctx).await
  }

  /// Read-only Blob GC status, effective policy, current orphan breakdown by namespace,
  /// and most recent audited run summary.
  #[graphql(name = "blobGcStatus")]
  pub async fn blob_gc_status(&self, ctx: &Context<'_>) -> Result<AdminBlobGcStatusType> {
    super::storage_gc::blob_gc_status(ctx).await
  }

  /// Audited dry-run preview of Mark-and-Sweep Blob GC without deleting storage bytes or DB rows.
  #[graphql(name = "dryRunBlobGc")]
  pub async fn dry_run_blob_gc(
    &self,
    ctx: &Context<'_>,
    grace_period_hours: Option<i32>,
    batch_size: Option<i32>,
  ) -> Result<AdminBlobGcReportType> {
    super::storage_gc::dry_run_blob_gc(ctx, grace_period_hours, batch_size).await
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
    super::storage_gc::run_blob_gc(ctx, confirm, grace_period_hours, batch_size).await
  }
}
