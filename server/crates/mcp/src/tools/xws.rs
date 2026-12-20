// SPDX-License-Identifier: AGPL-3.0-or-later
//! MCP Phase 6 Cross-Workspace Content Operations (XWS) tool handlers
//! (`MCP-FC-22`).
//!
//! Tools implemented:
//! - `workspace_content_op_preflight` (`read:docs`, live source/dest workspace & doc ACLs)
//! - `workspace_content_op_execute`   (`write:docs`, live source/dest workspace & doc ACLs, required `idempotency_key`)
//! - `workspace_content_op_status`    (`read:docs`, actor-scoped operation status)
//! - `workspace_content_op_undo`      (`write:docs`, live source/dest workspace & doc ACLs, required `idempotency_key`)

use std::sync::Arc;

use myoxus_application::mcp::phase6_ops::{
  MAX_XWS_SELECTION_RESOURCES, McpPhase6OpsError, McpPhase6OpsServices, XwsConfirmationInput, XwsExecuteInput,
  XwsGitSyncChoice, XwsOperationKind, XwsPreflightInput, XwsResourceInput, XwsUndoInput,
};
use myoxus_domain::permission::WorkspaceAction;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::auth::McpAuthContext;

use super::{
  McpToolState, assert_workspace_permission, begin_mcp_idempotency_with_payload, check_workspace_membership,
  finish_or_abort_mcp_write, mcp_json_response, require_mcp_scope,
};

pub(super) type HandlerError = (i32, String);

pub(super) fn phase6_ops_service(state: &McpToolState) -> Result<Arc<dyn McpPhase6OpsServices>, HandlerError> {
  state.phase6_ops_services.clone().ok_or_else(|| {
    (
      -32002,
      "Phase 6 operational MCP services are not configured on this server".to_string(),
    )
  })
}

pub(super) fn map_phase6_ops_error(err: McpPhase6OpsError) -> HandlerError {
  match err {
    McpPhase6OpsError::InvalidInput(msg) => (-32602, msg),
    McpPhase6OpsError::Forbidden(msg) => (-32003, msg),
    McpPhase6OpsError::NotFound(msg) => (-32004, msg),
    McpPhase6OpsError::Conflict(msg) => (-32009, msg),
    McpPhase6OpsError::TooLarge(msg) => (-32009, format!("RESULT_TOO_LARGE: {msg}")),
    McpPhase6OpsError::Unavailable(msg) => (-32002, msg),
    McpPhase6OpsError::Internal(msg) => (-32002, msg),
  }
}

fn validate_confirmations(confirmations: &[XwsConfirmationInput]) -> Result<(), HandlerError> {
  if confirmations.len() > MAX_XWS_SELECTION_RESOURCES {
    return Err((
      -32602,
      format!("confirmations may contain at most {MAX_XWS_SELECTION_RESOURCES} entries"),
    ));
  }
  for confirmation in confirmations {
    match confirmation {
      XwsConfirmationInput::AddTargetMember { role, .. } => {
        if role.trim().is_empty() {
          return Err((-32602, "confirmation role must not be empty".to_string()));
        }
      }
      XwsConfirmationInput::CopyDocumentAcl { id, .. } => {
        if id.trim().is_empty() {
          return Err((-32602, "confirmation resource id must not be empty".to_string()));
        }
      }
    }
  }
  Ok(())
}

// ─── workspace_content_op_preflight ──────────────────────────────────────────

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct XwsPreflightRequest {
  kind: XwsOperationKind,
  source_workspace_id: Uuid,
  #[serde(default)]
  target_workspace_id: Option<Uuid>,
  #[serde(default)]
  resources: Option<Vec<XwsResourceInput>>,
  #[serde(default)]
  folder_id: Option<String>,
  #[serde(default)]
  copy_document_acl: bool,
  #[serde(default)]
  extract_workspace_name: Option<String>,
  #[serde(default)]
  git_sync_choice: Option<XwsGitSyncChoice>,
  #[serde(default)]
  link_entry_id: Option<String>,
  #[serde(default)]
  link_parent_id: Option<String>,
  #[serde(default)]
  link_index: Option<String>,
  #[serde(default)]
  idempotency_id: Option<Uuid>,
}

#[tracing::instrument(skip_all)]
pub(super) async fn workspace_content_op_preflight(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "read:docs")?;
  let req: XwsPreflightRequest = serde_json::from_value(params.clone()).map_err(|err| {
    (
      -32602,
      format!("Invalid workspace_content_op_preflight arguments: {err}"),
    )
  })?;

  if req.resources.is_some() == req.folder_id.is_some() {
    return Err((
      -32602,
      "Exactly one of resources or folder_id must be supplied".to_string(),
    ));
  }
  if let Some(resources) = &req.resources {
    if resources.is_empty() || resources.len() > MAX_XWS_SELECTION_RESOURCES {
      return Err((
        -32602,
        format!("resources must contain between 1 and {MAX_XWS_SELECTION_RESOURCES} items"),
      ));
    }
    if resources.iter().any(|r| r.id.trim().is_empty()) {
      return Err((-32602, "resource id must not be empty".to_string()));
    }
  }
  if let Some(folder_id) = &req.folder_id
    && folder_id.trim().is_empty()
  {
    return Err((-32602, "folder_id must not be empty".to_string()));
  }

  match (req.kind, req.target_workspace_id) {
    (XwsOperationKind::ExtractFolder, Some(_)) => {
      return Err((
        -32602,
        "target_workspace_id must be omitted for extract_folder operations".to_string(),
      ));
    }
    (XwsOperationKind::Copy | XwsOperationKind::Move | XwsOperationKind::Link, None) => {
      return Err((
        -32602,
        format!("target_workspace_id is required for {} operations", req.kind.as_str()),
      ));
    }
    (XwsOperationKind::Copy | XwsOperationKind::Move | XwsOperationKind::Link, Some(target_ws))
      if target_ws == req.source_workspace_id =>
    {
      return Err((
        -32602,
        "source_workspace_id and target_workspace_id must be distinct workspaces".to_string(),
      ));
    }
    _ => {}
  }

  // Enforce live workspace membership & read ACLs on source (and target when
  // supplied) before invoking the authoritative XWS control service, which
  // further enforces full dual-workspace transfer and per-document ACLs.
  check_workspace_membership(&state.workspace_service, auth.user_id, req.source_workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, req.source_workspace_id, WorkspaceAction::Read).await?;
  if let Some(target_ws) = req.target_workspace_id {
    check_workspace_membership(&state.workspace_service, auth.user_id, target_ws).await?;
    assert_workspace_permission(state, auth.user_id, target_ws, WorkspaceAction::Read).await?;
  }

  let svc = phase6_ops_service(state)?;
  let input = XwsPreflightInput {
    idempotency_id: req.idempotency_id.unwrap_or_else(Uuid::new_v4),
    kind: req.kind,
    source_workspace_id: req.source_workspace_id,
    target_workspace_id: req.target_workspace_id,
    resources: req.resources,
    folder_id: req.folder_id.map(|f| f.trim().to_string()),
    copy_document_acl: req.copy_document_acl,
    extract_workspace_name: req.extract_workspace_name,
    git_sync_choice: req.git_sync_choice,
    link_entry_id: req.link_entry_id,
    link_parent_id: req.link_parent_id,
    link_index: req.link_index,
  };
  let output = svc
    .xws_preflight(auth.user_id, input)
    .await
    .map_err(map_phase6_ops_error)?;
  let payload = serde_json::to_value(&output).map_err(|_| {
    (
      -32002,
      "workspace_content_op_preflight response could not be serialized".to_string(),
    )
  })?;
  Ok(mcp_json_response(payload))
}

// ─── workspace_content_op_execute ────────────────────────────────────────────

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct XwsExecuteRequest {
  operation_id: Uuid,
  revision: String,
  #[serde(default)]
  confirmations: Vec<XwsConfirmationInput>,
  idempotency_key: String,
}

#[tracing::instrument(skip_all)]
pub(super) async fn workspace_content_op_execute(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "write:docs")?;
  let req: XwsExecuteRequest = serde_json::from_value(params.clone())
    .map_err(|err| (-32602, format!("Invalid workspace_content_op_execute arguments: {err}")))?;
  let revision = req.revision.trim().to_string();
  if revision.is_empty() {
    return Err((-32602, "revision must not be empty".to_string()));
  }
  validate_confirmations(&req.confirmations)?;

  // Live ownership & dual-workspace ACL check BEFORE idempotency admission/replay.
  let svc = phase6_ops_service(state)?;
  let current = svc
    .xws_status(auth.user_id, req.operation_id)
    .await
    .map_err(map_phase6_ops_error)?;
  check_workspace_membership(&state.workspace_service, auth.user_id, current.source_workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, current.source_workspace_id, WorkspaceAction::Read).await?;
  if let Some(target_ws) = current.target_workspace_id
    && current.kind != "extract_folder"
  {
    check_workspace_membership(&state.workspace_service, auth.user_id, target_ws).await?;
    assert_workspace_permission(state, auth.user_id, target_ws, WorkspaceAction::Read).await?;
  }

  let semantic = json!({
    "operation_id": req.operation_id,
    "revision": revision,
    "confirmations": req.confirmations,
  });
  let guard =
    match begin_mcp_idempotency_with_payload("workspace_content_op_execute", params, Some(&semantic), auth, state)
      .await?
    {
      Ok(guard) => guard,
      Err(response) => return Ok(response),
    };

  let input = XwsExecuteInput {
    operation_id: req.operation_id,
    revision,
    confirmations: req.confirmations,
  };
  let outcome = async {
    let executed = svc
      .xws_execute(auth.user_id, input)
      .await
      .map_err(map_phase6_ops_error)?;
    let payload = serde_json::to_value(&executed).map_err(|_| {
      (
        -32002,
        "workspace_content_op_execute response could not be serialized".to_string(),
      )
    })?;
    Ok(mcp_json_response(payload))
  }
  .await;

  finish_or_abort_mcp_write(guard, state, auth, outcome).await
}

// ─── workspace_content_op_status ─────────────────────────────────────────────

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct XwsStatusRequest {
  operation_id: Uuid,
}

#[tracing::instrument(skip_all)]
pub(super) async fn workspace_content_op_status(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "read:docs")?;
  let req: XwsStatusRequest = serde_json::from_value(params.clone())
    .map_err(|err| (-32602, format!("Invalid workspace_content_op_status arguments: {err}")))?;

  let svc = phase6_ops_service(state)?;
  let output = svc
    .xws_status(auth.user_id, req.operation_id)
    .await
    .map_err(map_phase6_ops_error)?;
  let payload = serde_json::to_value(&output).map_err(|_| {
    (
      -32002,
      "workspace_content_op_status response could not be serialized".to_string(),
    )
  })?;
  Ok(mcp_json_response(payload))
}

// ─── workspace_content_op_undo ───────────────────────────────────────────────

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct XwsUndoRequest {
  origin_operation_id: Uuid,
  #[serde(default)]
  execute: bool,
  #[serde(default)]
  confirmations: Vec<XwsConfirmationInput>,
  idempotency_key: String,
}

#[tracing::instrument(skip_all)]
pub(super) async fn workspace_content_op_undo(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "write:docs")?;
  let req: XwsUndoRequest = serde_json::from_value(params.clone())
    .map_err(|err| (-32602, format!("Invalid workspace_content_op_undo arguments: {err}")))?;
  validate_confirmations(&req.confirmations)?;

  // Live ownership & dual-workspace ACL check BEFORE idempotency admission/replay.
  let svc = phase6_ops_service(state)?;
  let origin = svc
    .xws_status(auth.user_id, req.origin_operation_id)
    .await
    .map_err(map_phase6_ops_error)?;
  check_workspace_membership(&state.workspace_service, auth.user_id, origin.source_workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, origin.source_workspace_id, WorkspaceAction::Read).await?;
  if let Some(target_ws) = origin.target_workspace_id {
    check_workspace_membership(&state.workspace_service, auth.user_id, target_ws).await?;
    assert_workspace_permission(state, auth.user_id, target_ws, WorkspaceAction::Read).await?;
  }

  let semantic = json!({
    "origin_operation_id": req.origin_operation_id,
    "execute": req.execute,
    "confirmations": req.confirmations,
  });
  let guard = match begin_mcp_idempotency_with_payload(
    "workspace_content_op_undo",
    params,
    Some(&semantic),
    auth,
    state,
  )
  .await?
  {
    Ok(guard) => guard,
    Err(response) => return Ok(response),
  };

  let undo_idempotency_id = Uuid::new_v5(
    &Uuid::NAMESPACE_OID,
    format!(
      "mcp:xws:undo:{}:{}:{}",
      auth.key_id, req.origin_operation_id, req.idempotency_key
    )
    .as_bytes(),
  );
  let input = XwsUndoInput {
    origin_operation_id: req.origin_operation_id,
    undo_idempotency_id,
    execute: req.execute,
    confirmations: req.confirmations,
  };
  let outcome = async {
    let undone = svc.xws_undo(auth.user_id, input).await.map_err(map_phase6_ops_error)?;
    let payload = serde_json::to_value(&undone).map_err(|_| {
      (
        -32002,
        "workspace_content_op_undo response could not be serialized".to_string(),
      )
    })?;
    Ok(mcp_json_response(payload))
  }
  .await;

  finish_or_abort_mcp_write(guard, state, auth, outcome).await
}
