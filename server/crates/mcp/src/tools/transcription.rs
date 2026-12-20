// SPDX-License-Identifier: AGPL-3.0-or-later
//! MCP Phase 6 audio transcription tool handlers (`MCP-FC-23`).
//!
//! Both tools are gated behind the dedicated `ToolService::Transcription`
//! (`McpToolState::transcription_services`) capability so they are completely
//! omitted from `tools/list` when STT is unconfigured or disabled and fail
//! closed if invoked directly.
//!
//! Tools implemented:
//! - `transcription_submit`     (`write:docs`, `WorkspaceAction::Transcription` + `BlobsRead` + `CreateDoc`, required `idempotency_key`)
//! - `transcription_status_get` (`read:docs`, `WorkspaceAction::Transcription`, strictly owner-scoped)

use std::sync::Arc;

use myoxus_application::mcp::phase6_ops::McpTranscriptionServices;
use myoxus_domain::permission::WorkspaceAction;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::auth::McpAuthContext;

use super::xws::{HandlerError, map_phase6_ops_error};
use super::{
  McpToolState, assert_workspace_permission, begin_mcp_idempotency_with_payload, check_workspace_membership,
  finish_or_abort_mcp_write, mcp_json_response, require_mcp_scope,
};

fn transcription_service(state: &McpToolState) -> Result<Arc<dyn McpTranscriptionServices>, HandlerError> {
  state.transcription_services.clone().ok_or_else(|| {
    (
      -32002,
      "Audio transcription is not configured or enabled on this server".to_string(),
    )
  })
}

// ─── transcription_submit ────────────────────────────────────────────────────

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct TranscriptionSubmitRequest {
  workspace_id: Uuid,
  blob_key: String,
  #[serde(rename = "idempotency_key")]
  _idempotency_key: String,
}

#[tracing::instrument(skip_all)]
pub(super) async fn transcription_submit(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "write:docs")?;
  let svc = transcription_service(state)?;
  let req: TranscriptionSubmitRequest = serde_json::from_value(params.clone())
    .map_err(|err| (-32602, format!("Invalid transcription_submit arguments: {err}")))?;
  let blob_key = req.blob_key.trim().to_string();
  if blob_key.is_empty() || blob_key.len() > 512 {
    return Err((-32602, "blob_key must be between 1 and 512 characters".to_string()));
  }

  // Live workspace & STT permission enforcement BEFORE idempotency admission/replay.
  check_workspace_membership(&state.workspace_service, auth.user_id, req.workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, req.workspace_id, WorkspaceAction::Transcription).await?;
  assert_workspace_permission(state, auth.user_id, req.workspace_id, WorkspaceAction::BlobsRead).await?;
  assert_workspace_permission(state, auth.user_id, req.workspace_id, WorkspaceAction::CreateDoc).await?;

  let semantic = json!({
    "workspace_id": req.workspace_id,
    "blob_key": blob_key,
  });
  let guard =
    match begin_mcp_idempotency_with_payload("transcription_submit", params, Some(&semantic), auth, state).await? {
      Ok(guard) => guard,
      Err(response) => return Ok(response),
    };

  let outcome = async {
    let submitted = svc
      .transcription_submit(auth.user_id, req.workspace_id, &blob_key)
      .await
      .map_err(map_phase6_ops_error)?;
    let payload = serde_json::to_value(&submitted).map_err(|_| {
      (
        -32002,
        "transcription_submit response could not be serialized".to_string(),
      )
    })?;
    Ok(mcp_json_response(payload))
  }
  .await;

  finish_or_abort_mcp_write(guard, state, auth, outcome).await
}

// ─── transcription_status_get ────────────────────────────────────────────────

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TranscriptionStatusGetRequest {
  workspace_id: Uuid,
  #[serde(default)]
  job_id: Option<Uuid>,
  #[serde(default)]
  blob_key: Option<String>,
}

#[tracing::instrument(skip_all)]
pub(super) async fn transcription_status_get(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "read:docs")?;
  let svc = transcription_service(state)?;
  let req: TranscriptionStatusGetRequest = serde_json::from_value(params.clone())
    .map_err(|err| (-32602, format!("Invalid transcription_status_get arguments: {err}")))?;

  let blob_key = req.blob_key.and_then(|k| {
    let trimmed = k.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
  });
  if let Some(key) = &blob_key
    && key.len() > 512
  {
    return Err((-32602, "blob_key must be at most 512 characters".to_string()));
  }
  if req.job_id.is_none() && blob_key.is_none() {
    return Err((-32602, "At least one of job_id or blob_key is required".to_string()));
  }

  check_workspace_membership(&state.workspace_service, auth.user_id, req.workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, req.workspace_id, WorkspaceAction::Transcription).await?;

  let output = svc
    .transcription_status_get(auth.user_id, req.workspace_id, req.job_id, blob_key.as_deref())
    .await
    .map_err(map_phase6_ops_error)?;
  let payload = serde_json::to_value(&output).map_err(|_| {
    (
      -32002,
      "transcription_status_get response could not be serialized".to_string(),
    )
  })?;
  Ok(mcp_json_response(payload))
}
