// SPDX-License-Identifier: AGPL-3.0-or-later
//! MCP Phase 6 Git Sync operational read and manual-trigger tool handlers
//! (`MCP-FC-22`).
//!
//! Tools implemented:
//! - `git_sync_status`         (`read:workspaces`, `WorkspaceAction::SettingsRead`)
//! - `git_sync_runs_list`      (`read:workspaces`, `WorkspaceAction::SettingsRead`)
//! - `git_sync_bindings_list`  (`read:workspaces`, `WorkspaceAction::SettingsRead`)
//! - `git_sync_conflicts_list` (`read:workspaces`, `WorkspaceAction::SettingsRead`, plus per-doc `DocAction::Read` when `include_content = true`)
//! - `git_sync_trigger`        (`write:workspaces`, `WorkspaceAction::SettingsUpdate`, required `idempotency_key`)
//!
//! NOTE: `git_sync_conflict_resolve` is intentionally NOT implemented or
//! registered yet. It remains gated on `todo/git-sync-hardening-round2.md`
//! (`GSR-01`–`GSR-06`), which has not landed on `wip`.
//!
//! Security boundary: ZERO credentials, PAT tokens, passwords, SSH private
//! keys/passphrases, webhook secrets, or encrypted credential bytes are ever
//! accepted or returned by these tools.

use myoxus_application::mcp::phase6_ops::GitSyncDirectionInput;
use myoxus_domain::permission::WorkspaceAction;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::auth::McpAuthContext;

use super::xws::{HandlerError, map_phase6_ops_error, phase6_ops_service};
use super::{
  McpToolState, assert_workspace_permission, begin_mcp_idempotency_with_payload, check_workspace_membership,
  finish_or_abort_mcp_write, mcp_json_response, require_mcp_scope,
};

// ─── git_sync_status ─────────────────────────────────────────────────────────

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GitSyncStatusRequest {
  workspace_id: Uuid,
}

#[tracing::instrument(skip_all)]
pub(super) async fn git_sync_status(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "read:workspaces")?;
  let req: GitSyncStatusRequest = serde_json::from_value(params.clone())
    .map_err(|err| (-32602, format!("Invalid git_sync_status arguments: {err}")))?;

  check_workspace_membership(&state.workspace_service, auth.user_id, req.workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, req.workspace_id, WorkspaceAction::SettingsRead).await?;

  let svc = phase6_ops_service(state)?;
  let output = svc
    .git_sync_status(auth.user_id, req.workspace_id)
    .await
    .map_err(map_phase6_ops_error)?;
  let payload = serde_json::to_value(&output)
    .map_err(|_| (-32002, "git_sync_status response could not be serialized".to_string()))?;
  Ok(mcp_json_response(payload))
}

// ─── git_sync_runs_list ──────────────────────────────────────────────────────

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GitSyncRunsListRequest {
  workspace_id: Uuid,
  #[serde(default)]
  limit: Option<i64>,
}

#[tracing::instrument(skip_all)]
pub(super) async fn git_sync_runs_list(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "read:workspaces")?;
  let req: GitSyncRunsListRequest = serde_json::from_value(params.clone())
    .map_err(|err| (-32602, format!("Invalid git_sync_runs_list arguments: {err}")))?;
  let limit = req.limit.unwrap_or(20);
  if !(1..=100).contains(&limit) {
    return Err((-32602, "limit must be between 1 and 100".to_string()));
  }

  check_workspace_membership(&state.workspace_service, auth.user_id, req.workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, req.workspace_id, WorkspaceAction::SettingsRead).await?;

  let svc = phase6_ops_service(state)?;
  let output = svc
    .git_sync_runs_list(auth.user_id, req.workspace_id, limit)
    .await
    .map_err(map_phase6_ops_error)?;
  let payload = serde_json::to_value(&output).map_err(|_| {
    (
      -32002,
      "git_sync_runs_list response could not be serialized".to_string(),
    )
  })?;
  Ok(mcp_json_response(payload))
}

// ─── git_sync_bindings_list ──────────────────────────────────────────────────

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GitSyncBindingsListRequest {
  workspace_id: Uuid,
  #[serde(default)]
  include_tombstoned_files: bool,
  #[serde(default)]
  limit: Option<usize>,
  #[serde(default)]
  offset: Option<usize>,
}

#[tracing::instrument(skip_all)]
pub(super) async fn git_sync_bindings_list(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "read:workspaces")?;
  let req: GitSyncBindingsListRequest = serde_json::from_value(params.clone())
    .map_err(|err| (-32602, format!("Invalid git_sync_bindings_list arguments: {err}")))?;
  let limit = req.limit.unwrap_or(200);
  if !(1..=500).contains(&limit) {
    return Err((-32602, "limit must be between 1 and 500".to_string()));
  }
  let offset = req.offset.unwrap_or(0);

  check_workspace_membership(&state.workspace_service, auth.user_id, req.workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, req.workspace_id, WorkspaceAction::SettingsRead).await?;

  let svc = phase6_ops_service(state)?;
  let output = svc
    .git_sync_bindings_list(
      auth.user_id,
      req.workspace_id,
      req.include_tombstoned_files,
      limit,
      offset,
    )
    .await
    .map_err(map_phase6_ops_error)?;
  let payload = serde_json::to_value(&output).map_err(|_| {
    (
      -32002,
      "git_sync_bindings_list response could not be serialized".to_string(),
    )
  })?;
  Ok(mcp_json_response(payload))
}

// ─── git_sync_conflicts_list ─────────────────────────────────────────────────

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GitSyncConflictsListRequest {
  workspace_id: Uuid,
  #[serde(default)]
  include_resolved: bool,
  #[serde(default)]
  include_content: bool,
}

#[tracing::instrument(skip_all)]
pub(super) async fn git_sync_conflicts_list(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "read:workspaces")?;
  let req: GitSyncConflictsListRequest = serde_json::from_value(params.clone())
    .map_err(|err| (-32602, format!("Invalid git_sync_conflicts_list arguments: {err}")))?;

  check_workspace_membership(&state.workspace_service, auth.user_id, req.workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, req.workspace_id, WorkspaceAction::SettingsRead).await?;

  let svc = phase6_ops_service(state)?;
  let output = svc
    .git_sync_conflicts_list(
      auth.user_id,
      req.workspace_id,
      req.include_resolved,
      req.include_content,
    )
    .await
    .map_err(map_phase6_ops_error)?;
  let payload = serde_json::to_value(&output).map_err(|_| {
    (
      -32002,
      "git_sync_conflicts_list response could not be serialized".to_string(),
    )
  })?;
  Ok(mcp_json_response(payload))
}

// ─── git_sync_trigger ────────────────────────────────────────────────────────

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct GitSyncTriggerRequest {
  workspace_id: Uuid,
  #[serde(default)]
  direction: Option<GitSyncDirectionInput>,
  #[serde(rename = "idempotency_key")]
  _idempotency_key: String,
}

#[tracing::instrument(skip_all)]
pub(super) async fn git_sync_trigger(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "write:workspaces")?;
  let req: GitSyncTriggerRequest = serde_json::from_value(params.clone())
    .map_err(|err| (-32602, format!("Invalid git_sync_trigger arguments: {err}")))?;

  // Live workspace membership & SettingsUpdate ACL BEFORE idempotency admission/replay.
  check_workspace_membership(&state.workspace_service, auth.user_id, req.workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, req.workspace_id, WorkspaceAction::SettingsUpdate).await?;

  let semantic = json!({
    "workspace_id": req.workspace_id,
    "direction": req.direction,
  });
  let guard = match begin_mcp_idempotency_with_payload("git_sync_trigger", params, Some(&semantic), auth, state).await?
  {
    Ok(guard) => guard,
    Err(response) => return Ok(response),
  };

  let svc = phase6_ops_service(state)?;
  let outcome = async {
    let triggered = svc
      .git_sync_trigger(auth.user_id, req.workspace_id, req.direction)
      .await
      .map_err(map_phase6_ops_error)?;
    let payload = serde_json::to_value(&triggered)
      .map_err(|_| (-32002, "git_sync_trigger response could not be serialized".to_string()))?;
    Ok(mcp_json_response(payload))
  }
  .await;

  finish_or_abort_mcp_write(guard, state, auth, outcome).await
}
