// SPDX-License-Identifier: AGPL-3.0-or-later
//! Admin workspace management, quota, member, feature, and reindex GraphQL resolvers.

use std::str::FromStr;
use std::sync::Arc;

use async_graphql::{Context, ID, Result};
use tracing::{debug, info, instrument, warn};
use uuid::Uuid;

use myoxus_application::workspace::QuotaUpdate;
use myoxus_domain::entities::WorkspaceRole as DomainWorkspaceRole;

use crate::graphql::workspace_types::AdminWorkspaceType;
use crate::state::ApiState;

use super::helpers::{
  ensure_admin, ensure_admin_user_id, graphql_workspace_role_to_domain, parse_uuid, resolve_audit_actor,
  workspace_role_string_to_domain,
};
use super::types::WorkspaceSearchResult;

pub(super) async fn admin_workspaces(
  ctx: &Context<'_>,
  filter: crate::graphql::workspace_types::ListWorkspaceInput,
) -> Result<Vec<AdminWorkspaceType>> {
  let state = ctx
    .data::<Arc<crate::state::ApiState>>()
    .map_err(|_| "ApiState missing")?;
  ensure_admin(ctx).await?;
  let admin_filter = myoxus_application::admin::AdminWorkspaceFilter {
    skip: i64::from(filter.skip.unwrap_or(0)),
    take: i64::from(filter.first.unwrap_or(20)).clamp(1, 100),
    query: filter.keyword.clone(),
    public: filter.public,
    enable_ai: filter.enable_ai,
    enable_sharing: filter.enable_sharing,
    enable_url_preview: filter.enable_url_preview,
    enable_doc_embedding: filter.enable_doc_embedding,
    is_personal: filter.is_personal,
    workspace_type: filter.workspace_type.map(|value| value.as_str().to_string()),
    member_count_min: filter.member_count_min.map(i64::from),
    member_count_max: filter.member_count_max.map(i64::from),
    git_sync_enabled: filter.git_sync_enabled,
    git_sync_last_status: filter
      .git_sync_last_status
      .map(crate::graphql::git_sync::map_run_status_to_domain)
      .map(|s| s.to_string()),
    order_by: filter.order_by.map(|o| format!("{:?}", o)),
  };
  let workspaces = state
    .admin()
    .list_workspaces(admin_filter)
    .await
    .map_err(|e| async_graphql::Error::new(e.to_string()))?;
  let mut out = Vec::with_capacity(workspaces.len());
  for ws in workspaces {
    out.push(crate::graphql::build_admin_workspace_compat(state, ws).await?);
  }
  Ok(out)
}

pub(super) async fn admin_workspaces_count(
  ctx: &Context<'_>,
  filter: crate::graphql::workspace_types::ListWorkspaceInput,
) -> Result<i64> {
  let state = ctx
    .data::<Arc<crate::state::ApiState>>()
    .map_err(|_| "ApiState missing")?;
  ensure_admin(ctx).await?;
  let count_filter = myoxus_application::admin::AdminWorkspaceFilter {
    skip: 0,
    take: 0,
    query: filter.keyword,
    public: filter.public,
    enable_ai: filter.enable_ai,
    enable_sharing: filter.enable_sharing,
    enable_url_preview: filter.enable_url_preview,
    enable_doc_embedding: filter.enable_doc_embedding,
    is_personal: filter.is_personal,
    workspace_type: filter.workspace_type.map(|value| value.as_str().to_string()),
    member_count_min: filter.member_count_min.map(i64::from),
    member_count_max: filter.member_count_max.map(i64::from),
    git_sync_enabled: filter.git_sync_enabled,
    git_sync_last_status: filter
      .git_sync_last_status
      .map(crate::graphql::git_sync::map_run_status_to_domain)
      .map(|s| s.to_string()),
    order_by: None,
  };
  state
    .admin()
    .count_workspaces(&count_filter)
    .await
    .map_err(|e| async_graphql::Error::new(e.to_string()))
}

pub(super) async fn orphaned_workspaces(
  ctx: &Context<'_>,
  skip: Option<i32>,
  take: Option<i32>,
) -> Result<Vec<AdminWorkspaceType>> {
  let state = ctx
    .data::<Arc<crate::state::ApiState>>()
    .map_err(|_| "ApiState missing")?;
  ensure_admin(ctx).await?;
  let skip = skip.unwrap_or(0).max(0) as i64;
  let take = take.unwrap_or(20).clamp(1, 100) as i64;
  let workspaces = state
    .workspace()
    .list_orphaned(skip, take)
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;
  let mut result = Vec::with_capacity(workspaces.len());
  for ws in workspaces {
    result.push(crate::graphql::build_admin_workspace_compat(state, ws).await?);
  }
  Ok(result)
}

#[instrument(skip(ctx))]
pub(super) async fn admin_workspace_quota_details(
  ctx: &Context<'_>,
  workspace_id: async_graphql::ID,
) -> Result<Option<crate::graphql::workspace_types::WorkspaceQuotaDetailsType>> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  ensure_admin(ctx).await?;

  let wid =
    uuid::Uuid::parse_str(workspace_id.as_str()).map_err(|_| async_graphql::Error::new("invalid workspace id"))?;
  let Some(pool) = state.metrics_pool() else {
    return Ok(None);
  };

  let snap = myoxus_infrastructure::quota_resolver::resolve_workspace_quota_full(
    &pool,
    wid,
    state.config.storage.default_workspace_quota_mb,
  )
  .await;

  let Some(snap) = snap else {
    debug!(%wid, "adminWorkspaceQuotaDetails: workspace not found or DB error — returning null");
    return Ok(None);
  };

  let source = myoxus_application::quota::QuotaSource::resolve(snap.workspace_override_bytes, snap.config_default_mb);

  debug!(
    workspace_id = %wid,
    effective_bytes = snap.effective_bytes,
    used_bytes = snap.used_bytes(),
    ?source,
    "adminWorkspaceQuotaDetails: snapshot resolved"
  );

  Ok(Some(crate::graphql::workspace_types::WorkspaceQuotaDetailsType {
    workspace_override_bytes: snap.workspace_override_bytes,
    config_default_mb: snap.config_default_mb as i64,
    effective_bytes: snap.effective_bytes,
    used_bytes: snap.used_bytes(),
    source: source.into(),
  }))
}

#[instrument(skip(ctx))]
pub(super) async fn admin_search_workspaces(
  ctx: &Context<'_>,
  query: String,
  ou_id: Option<ID>,
  exclude_unit_id: Option<ID>,
  limit: Option<i32>,
) -> Result<Vec<WorkspaceSearchResult>> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  ensure_admin(ctx).await?;

  let parsed_ou = match ou_id.as_ref() {
    Some(raw) => {
      Some(Uuid::from_str(raw.as_str()).map_err(|_| async_graphql::Error::new("invalid organization_unit id"))?)
    }
    None => None,
  };
  let parsed_exclude_ou = match exclude_unit_id.as_ref() {
    Some(raw) => {
      Some(Uuid::from_str(raw.as_str()).map_err(|_| async_graphql::Error::new("invalid organization_unit id"))?)
    }
    None => None,
  };
  if parsed_ou.is_some() && parsed_exclude_ou.is_some() {
    return Err(async_graphql::Error::new(
      "ouId and excludeUnitId are mutually exclusive",
    ));
  }
  let take = limit.unwrap_or(20).clamp(1, 50) as i64;

  let rows = state
    .admin()
    .search_workspaces(query.as_str(), parsed_ou, parsed_exclude_ou, take)
    .await
    .map_err(|e| async_graphql::Error::new(e.to_string()))?;

  debug!(
    count = rows.len(),
    take,
    ?parsed_ou,
    ?parsed_exclude_ou,
    "adminSearchWorkspaces: returning hits"
  );

  Ok(
    rows
      .into_iter()
      .map(|r| WorkspaceSearchResult {
        id: ID(r.id.to_string()),
        name: r.name,
        owner_user_id: r.owner_user_id.map(|u| ID(u.to_string())),
        owner_email: r.owner_email,
        linked_ou_ids: r.linked_ou_ids.into_iter().map(|u| ID(u.to_string())).collect(),
      })
      .collect(),
  )
}

#[instrument(skip(ctx))]
pub(super) async fn add_workspace_member(
  ctx: &Context<'_>,
  workspace_id: ID,
  user_id: ID,
  role: Option<String>,
) -> Result<crate::graphql::auth::WorkspaceMemberType> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  let admin_id = ensure_admin_user_id(ctx).await?;
  let ws_id = parse_uuid(&workspace_id)?;
  let uid = parse_uuid(&user_id)?;

  let user_exists = state
    .auth()
    .get_user_by_id(uid)
    .await
    .map_err(crate::graphql::utils::map_gql_error)?
    .is_some();
  if !user_exists {
    return Err(async_graphql::Error::new("user not found"));
  }

  let ws_role = workspace_role_string_to_domain(role.as_deref())?;
  state
    .workspace()
    .add_member_direct(ws_id, uid, ws_role, admin_id)
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;
  info!(
    admin_id = %admin_id,
    workspace_id = %ws_id,
    user_id = %uid,
    role = ?ws_role,
    "workspace member added via admin mutation"
  );

  let member = state
    .workspace()
    .get_member(ws_id, uid)
    .await
    .map_err(crate::graphql::utils::map_gql_error)?
    .ok_or_else(|| async_graphql::Error::new("workspace member sync failed"))?;

  {
    use myoxus_domain::audit::{AuditCategory, AuditEvent, AuditTarget};
    let actor = resolve_audit_actor(ctx).await;
    state
      .audit_recorder()
      .record(AuditEvent::mutation(
        "workspace.member.add",
        AuditCategory::Workspace,
        Some(AuditTarget::entity("workspace", ws_id, None)),
        actor,
        None,
        Some(serde_json::json!({"userId": uid, "role": format!("{:?}", member.role)})),
      ))
      .await;
  }

  Ok(crate::graphql::auth::WorkspaceMemberType::from_model(member))
}

#[instrument(skip(ctx))]
pub(super) async fn admin_update_workspace_member_role(
  ctx: &Context<'_>,
  workspace_id: ID,
  user_id: ID,
  role: crate::graphql::auth::WorkspaceRole,
) -> Result<bool> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  let admin_id = ensure_admin_user_id(ctx).await?;
  let ws_id = parse_uuid(&workspace_id)?;
  let uid = parse_uuid(&user_id)?;
  let next_role = graphql_workspace_role_to_domain(role)?;
  let before = state
    .workspace()
    .get_member(ws_id, uid)
    .await
    .map_err(crate::graphql::utils::map_gql_error)?
    .ok_or_else(|| async_graphql::Error::new("workspace member not found"))?;
  if before.role == DomainWorkspaceRole::Owner {
    return Err(async_graphql::Error::new(
      "workspace owner changes must use reassignWorkspaceOwner",
    ));
  }

  state
    .workspace()
    .update_member_role(ws_id, uid, next_role)
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;
  info!(
    admin_id = %admin_id,
    workspace_id = %ws_id,
    user_id = %uid,
    old_role = ?before.role,
    new_role = ?next_role,
    "workspace member role updated via admin workspace drawer"
  );

  {
    use myoxus_domain::audit::{AuditCategory, AuditEvent, AuditTarget};
    let actor = resolve_audit_actor(ctx).await;
    state
      .audit_recorder()
      .record(AuditEvent::mutation(
        "workspace.member.role-change",
        AuditCategory::Workspace,
        Some(AuditTarget::entity("workspace", ws_id, None)),
        actor,
        Some(serde_json::json!({"userId": uid, "role": format!("{:?}", before.role)})),
        Some(serde_json::json!({"userId": uid, "role": format!("{:?}", next_role)})),
      ))
      .await;
  }

  Ok(true)
}

#[instrument(skip(ctx))]
pub(super) async fn admin_remove_workspace_member(ctx: &Context<'_>, workspace_id: ID, user_id: ID) -> Result<bool> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  let admin_id = ensure_admin_user_id(ctx).await?;
  let ws_id = parse_uuid(&workspace_id)?;
  let uid = parse_uuid(&user_id)?;

  if admin_id == uid {
    return Err(async_graphql::Error::new(
      "admins cannot remove themselves from a workspace",
    ));
  }

  let before = state
    .workspace()
    .get_member(ws_id, uid)
    .await
    .map_err(crate::graphql::utils::map_gql_error)?
    .ok_or_else(|| async_graphql::Error::new("workspace member not found"))?;
  if before.role == DomainWorkspaceRole::Owner {
    return Err(async_graphql::Error::new(
      "workspace owner must be reassigned before removal",
    ));
  }

  state
    .workspace()
    .revoke_member(ws_id, uid)
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;
  info!(
    admin_id = %admin_id,
    workspace_id = %ws_id,
    user_id = %uid,
    old_role = ?before.role,
    "workspace member removed via admin workspace drawer"
  );

  {
    use myoxus_domain::audit::{AuditCategory, AuditEvent, AuditTarget};
    let actor = resolve_audit_actor(ctx).await;
    state
      .audit_recorder()
      .record(AuditEvent::mutation(
        "workspace.member.remove",
        AuditCategory::Workspace,
        Some(AuditTarget::entity("workspace", ws_id, None)),
        actor,
        Some(serde_json::json!({"userId": uid, "role": format!("{:?}", before.role)})),
        None,
      ))
      .await;
  }

  Ok(true)
}

#[instrument(skip(ctx))]
pub(super) async fn delete_workspace(ctx: &Context<'_>, id: ID) -> Result<bool> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  ensure_admin(ctx).await?;
  let workspace_id = Uuid::parse_str(id.as_str()).map_err(|_| "Invalid workspace ID")?;

  // Snapshot workspace name for audit before CASCADE DELETE removes the row.
  let ws_name: Option<String> = state
    .admin()
    .get_workspace(workspace_id)
    .await
    .ok()
    .flatten()
    .map(|w| w.name);

  // P100-SRV-A: Collect blob keys BEFORE the CASCADE DELETE wipes the blobs table.
  let blob_keys = state
    .blob()
    .list_all_workspace_blob_keys(workspace_id)
    .await
    .unwrap_or_default();
  let blob_count = blob_keys.len();

  state
    .admin()
    .delete_workspace(workspace_id)
    .await
    .map_err(|e| async_graphql::Error::new(e.to_string()))?;

  info!(workspace_id = %workspace_id, blob_count, "workspace deleted via admin panel");
  // P113-AUDIT: record workspace.delete event
  {
    use myoxus_domain::audit::{AuditCategory, AuditEvent, AuditTarget};
    let actor = resolve_audit_actor(ctx).await;
    state
      .audit_recorder()
      .record(AuditEvent::mutation(
        "workspace.delete",
        AuditCategory::Workspace,
        Some(AuditTarget::entity("workspace", workspace_id, ws_name.clone())),
        actor,
        Some(serde_json::json!({"workspaceId": workspace_id.to_string(), "name": ws_name, "blobCount": blob_count})),
        None,
      ))
      .await;
  }

  // Enqueue async blob file cleanup job so OpenDAL files are deleted even after
  // the blobs table rows are gone via CASCADE.
  if blob_count > 0
    && let Some(queue) = state.redis_queue()
  {
    let payload = serde_json::json!({
      "workspaceId": workspace_id.to_string(),
      "blobKeys": blob_keys,
    });
    if let Err(e) = queue
      .enqueue(
        "workspace",
        "workspace.cleanupBlobs",
        payload,
        myoxus_worker::JobOptions::default(),
      )
      .await
    {
      tracing::warn!(
        workspace_id = %workspace_id,
        blob_count,
        error = %e,
        "failed to enqueue workspace.cleanupBlobs job — blob files may be orphaned"
      );
    } else {
      tracing::debug!(workspace_id = %workspace_id, blob_count, "workspace.cleanupBlobs job enqueued");
    }
  }

  Ok(true)
}

#[instrument(skip_all)]
pub(super) async fn admin_update_workspace(
  ctx: &Context<'_>,
  input: crate::graphql::workspace_types::AdminUpdateWorkspaceInput,
) -> Result<AdminWorkspaceType> {
  let state = ctx
    .data::<Arc<crate::state::ApiState>>()
    .map_err(|_| "ApiState missing")?;
  ensure_admin(ctx).await?;

  // --- Input validation (P112-QUOTA-C-05) ---
  if let Some(mb) = input.storage_quota_mb
    && mb < 0
  {
    return Err(async_graphql::Error::new("storageQuotaMb must be >= 0"));
  }
  if let Some(quota) = input.storage_quota_bytes
    && quota < 0
  {
    return Err(async_graphql::Error::new(
      "storageQuotaBytes must be >= 0 (use 0 for unlimited, null to inherit)",
    ));
  }
  if input.clear_storage_quota == Some(true) && input.storage_quota_mb.is_some() {
    warn!(
      workspace_id = %input.id,
      "adminUpdateWorkspace: clearStorageQuota=true and storageQuotaMb both set; clear takes precedence"
    );
  }

  let workspace_id = uuid::Uuid::parse_str(&input.id).map_err(|_| async_graphql::Error::new("invalid workspace id"))?;

  // --- Resolve storage quota tri-state ---
  // MB field has priority over deprecated bytes field.
  let storage_quota_update = if input.storage_quota_mb.is_some() || input.clear_storage_quota.is_some() {
    QuotaUpdate::from_gql_inputs(input.storage_quota_mb, input.clear_storage_quota)
  } else {
    QuotaUpdate::from_bytes(input.storage_quota_bytes)
  };

  debug!(
    %workspace_id,
    ?storage_quota_update,
    name = ?input.name,
    "adminUpdateWorkspace: applying update via workspace service"
  );

  let publication_boundary_changed = input.public.is_some() || input.enable_sharing.is_some();

  // A-04: delegate to workspace service — no raw SQL in the API layer.
  let update = myoxus_application::workspace::UpdateWorkspace {
    name: input
      .name
      .as_deref()
      .map(myoxus_application::workspace::WorkspaceName::parse)
      .transpose()
      .map_err(|error| {
        crate::graphql::utils::map_gql_error(myoxus_application::auth::AuthError::InvalidInput(error.to_string()))
      })?,
    description: None,
    avatar_key: input.avatar_key,
    public: input.public,
    enable_ai: input.enable_ai,
    enable_sharing: input.enable_sharing,
    enable_url_preview: input.enable_url_preview,
    enable_doc_embedding: input.enable_doc_embedding,
    ou_member_role: None,
    storage_quota_update: storage_quota_update.clone(),
    overview: None,
  };

  state
    .workspace()
    .update_workspace(workspace_id, update)
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;

  if publication_boundary_changed && let Err(error) = state.public_repository().invalidate_workspace(workspace_id).await
  {
    warn!(%workspace_id, %error, "admin workspace publication asset manifest invalidation failed");
  }

  // Invalidate blob quota cache so next upload sees the new limit immediately.
  if !storage_quota_update.is_unchanged() {
    state.invalidate_workspace_quota_cache(workspace_id).await;
    info!(
      cache_name = "quota",
      reason = "adminUpdateWorkspace",
      %workspace_id,
      "quota cache invalidated after workspace storage quota change"
    );
  }

  let ws = state
    .admin()
    .get_workspace(workspace_id)
    .await
    .map_err(|e| async_graphql::Error::new(e.to_string()))?
    .ok_or_else(|| async_graphql::Error::new("workspace not found"))?;
  // P113-AUDIT: record workspace.update event
  {
    use myoxus_domain::audit::{AuditCategory, AuditEvent, AuditTarget};
    let actor = resolve_audit_actor(ctx).await;
    let ws_label = Some(ws.name.clone());
    state
      .audit_recorder()
      .record(AuditEvent::mutation(
        "workspace.update",
        AuditCategory::Workspace,
        Some(AuditTarget::entity("workspace", workspace_id, ws_label)),
        actor,
        None,
        Some(serde_json::json!({"storageQuotaUpdate": format!("{:?}", storage_quota_update)})),
      ))
      .await;
  }
  crate::graphql::build_admin_workspace_compat(state, ws).await
}

pub(super) async fn add_workspace_feature(
  ctx: &Context<'_>,
  workspace_id: String,
  feature: crate::graphql::auth::FeatureType,
) -> Result<bool> {
  let result =
    crate::graphql::copilot_helpers::update_workspace_feature(ctx, workspace_id.clone(), feature, true).await?;
  // P113-AUDIT: record feature.addWorkspace event
  {
    use myoxus_domain::audit::{AuditCategory, AuditEvent, AuditTarget};
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    let actor = resolve_audit_actor(ctx).await;
    if let Ok(ws_id) = Uuid::parse_str(&workspace_id) {
      state
        .audit_recorder()
        .record(AuditEvent::mutation(
          "feature.addWorkspace",
          AuditCategory::Feature,
          Some(AuditTarget::entity("workspace", ws_id, None)),
          actor,
          None,
          Some(serde_json::json!({ "workspaceId": workspace_id, "feature": format!("{feature:?}") })),
        ))
        .await;
    }
  }
  Ok(result)
}

pub(super) async fn remove_workspace_feature(
  ctx: &Context<'_>,
  workspace_id: String,
  feature: crate::graphql::auth::FeatureType,
) -> Result<bool> {
  let result =
    crate::graphql::copilot_helpers::update_workspace_feature(ctx, workspace_id.clone(), feature, false).await?;
  // P113-AUDIT: record feature.removeWorkspace event
  {
    use myoxus_domain::audit::{AuditCategory, AuditEvent, AuditTarget};
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    let actor = resolve_audit_actor(ctx).await;
    if let Ok(ws_id) = Uuid::parse_str(&workspace_id) {
      state
        .audit_recorder()
        .record(AuditEvent::mutation(
          "feature.removeWorkspace",
          AuditCategory::Feature,
          Some(AuditTarget::entity("workspace", ws_id, None)),
          actor,
          None,
          Some(serde_json::json!({ "workspaceId": workspace_id, "feature": format!("{feature:?}") })),
        ))
        .await;
    }
  }
  Ok(result)
}

#[instrument(skip(ctx))]
pub(super) async fn trigger_workspace_reindex(ctx: &Context<'_>, workspace_id: ID) -> Result<bool> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  ensure_admin(ctx).await?;
  let ws_uuid =
    Uuid::parse_str(workspace_id.as_str()).map_err(|_| async_graphql::Error::new("Invalid workspace ID"))?;
  let indexer = state
    .search_indexer()
    .ok_or_else(|| async_graphql::Error::new("search indexer is not configured"))?;
  let run_id = indexer
    .start_full_reindex(Some(ws_uuid), 50)
    .await
    .map_err(|e| async_graphql::Error::new(format!("failed to enqueue reindex: {e}")))?;
  let database_service = state
    .database_services()
    .ok_or_else(|| async_graphql::Error::new("database service is not configured"))?;
  let mut offset = 0;
  loop {
    let databases = database_service
      .views
      .list_database_scopes(
        Some(ws_uuid),
        myoxus_domain::repositories::PageRequest { limit: 200, offset },
      )
      .await
      .map_err(|error| async_graphql::Error::new(format!("failed to enumerate Databases for reindex: {error}")))?;
    if databases.is_empty() {
      break;
    }
    for (_, database_id) in &databases {
      database_service
        .projection
        .enqueue_reindex_search(ws_uuid, *database_id)
        .await
        .map_err(|error| async_graphql::Error::new(format!("failed to enqueue Database reindex: {error}")))?;
    }
    if databases.len() < 200 {
      break;
    }
    offset += databases.len() as i64;
  }
  info!(workspace_id = %ws_uuid, %run_id, "workspace reindex triggered via admin panel");
  Ok(true)
}

#[instrument(skip(ctx))]
pub(super) async fn trigger_full_reindex(ctx: &Context<'_>) -> Result<bool> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  ensure_admin(ctx).await?;
  let indexer = state
    .search_indexer()
    .ok_or_else(|| async_graphql::Error::new("search indexer is not configured"))?;
  let run_id = indexer
    .start_full_reindex(None, 50)
    .await
    .map_err(|e| async_graphql::Error::new(format!("failed to enqueue reindex: {e}")))?;
  let database_service = state
    .database_services()
    .ok_or_else(|| async_graphql::Error::new("database service is not configured"))?;
  let mut offset = 0;
  loop {
    let databases = database_service
      .views
      .list_database_scopes(None, myoxus_domain::repositories::PageRequest { limit: 500, offset })
      .await
      .map_err(|error| async_graphql::Error::new(format!("failed to enumerate Databases for full reindex: {error}")))?;
    if databases.is_empty() {
      break;
    }
    for (workspace_id, database_id) in &databases {
      database_service
        .projection
        .enqueue_reindex_search(*workspace_id, *database_id)
        .await
        .map_err(|error| async_graphql::Error::new(format!("failed to enqueue Database reindex: {error}")))?;
    }
    if databases.len() < 500 {
      break;
    }
    offset += databases.len() as i64;
  }
  info!(%run_id, "global search reindex triggered via admin panel");
  Ok(true)
}
