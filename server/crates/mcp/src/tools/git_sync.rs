// SPDX-License-Identifier: AGPL-3.0-or-later
//! MCP Phase 6 Git Sync operational read, manual-trigger, and conflict
//! resolution tool handlers (`MCP-FC-22`).
//!
//! Tools implemented:
//! - `git_sync_status`           (`read:workspaces`, `WorkspaceAction::SettingsRead`)
//! - `git_sync_runs_list`        (`read:workspaces`, `WorkspaceAction::SettingsRead`)
//! - `git_sync_bindings_list`    (`read:workspaces`, `WorkspaceAction::SettingsRead`)
//! - `git_sync_conflicts_list`   (`read:workspaces`, `WorkspaceAction::SettingsRead`, plus per-doc `DocAction::Read` when `include_content = true`)
//! - `git_sync_trigger`          (`write:workspaces`, `WorkspaceAction::SettingsUpdate`, required `idempotency_key`)
//! - `git_sync_conflict_resolve` (`write:workspaces`, `WorkspaceAction::SettingsUpdate`, plus `write:docs` and live `DocAction::Delete` / `DocAction::Update` when mutating document content, required `idempotency_key`)
//!
//! Security boundary: ZERO credentials, PAT tokens, passwords, SSH private
//! keys/passphrases, webhook secrets, or encrypted credential bytes are ever
//! accepted or returned by these tools.

use myoxus_application::mcp::phase6_ops::{
  GitSyncConflictKindInput, GitSyncConflictResolutionInput, GitSyncConflictResolveInput, GitSyncDirectionInput,
  MAX_GIT_SYNC_MANUAL_MERGE_BYTES,
};
use myoxus_domain::permission::{DocAction, WorkspaceAction};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::auth::McpAuthContext;

use super::xws::{HandlerError, map_phase6_ops_error, phase6_ops_service};
use super::{
  McpToolState, assert_doc_permission, assert_workspace_permission, begin_mcp_idempotency_with_payload,
  check_workspace_membership, finish_or_abort_mcp_write, mcp_json_response, require_mcp_scope, sha256_hex,
  with_internal_document_identity,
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

// ─── git_sync_conflict_resolve ───────────────────────────────────────────────

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct GitSyncConflictResolveRequest {
  workspace_id: Uuid,
  conflict_id: Uuid,
  conflict_kind: GitSyncConflictKindInput,
  resolution: GitSyncConflictResolutionInput,
  #[serde(default)]
  merged_content: Option<String>,
  #[serde(rename = "idempotency_key")]
  _idempotency_key: String,
}

/// Exact live document permission required for Git Sync conflict resolution,
/// mirroring `api/src/graphql/git_sync_helpers.rs`.
fn required_doc_action_for_conflict_resolve(
  conflict_kind: GitSyncConflictKindInput,
  conflict_type: &str,
  resolution: GitSyncConflictResolutionInput,
) -> Option<DocAction> {
  if conflict_kind != GitSyncConflictKindInput::Document {
    return None;
  }
  if conflict_type == "ModifyVsDelete" && resolution == GitSyncConflictResolutionInput::GitWins {
    Some(DocAction::Delete)
  } else if matches!(
    resolution,
    GitSyncConflictResolutionInput::GitWins | GitSyncConflictResolutionInput::ManualMerge
  ) {
    Some(DocAction::Update)
  } else {
    None
  }
}

#[tracing::instrument(skip_all)]
pub(super) async fn git_sync_conflict_resolve(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  // Layer 1 (primary scope): every Git Sync conflict resolution requires write:workspaces.
  require_mcp_scope(auth, "write:workspaces")?;
  let req: GitSyncConflictResolveRequest = serde_json::from_value(params.clone())
    .map_err(|err| (-32602, format!("Invalid git_sync_conflict_resolve arguments: {err}")))?;

  // Layer 1 (conditional secondary scope): document resolutions that mutate
  // Myoxus document state additionally require write:docs BEFORE any lookup.
  if req.conflict_kind == GitSyncConflictKindInput::Document
    && matches!(
      req.resolution,
      GitSyncConflictResolutionInput::GitWins | GitSyncConflictResolutionInput::ManualMerge
    )
  {
    require_mcp_scope(auth, "write:docs")?;
  }

  // Input sanity checks before database/ACL queries.
  match req.conflict_kind {
    GitSyncConflictKindInput::File => {
      if req.resolution == GitSyncConflictResolutionInput::ManualMerge {
        return Err((-32602, "ManualMerge is not supported for file conflicts".to_string()));
      }
      if req.merged_content.is_some() {
        return Err((
          -32602,
          "merged_content is only supported for ManualMerge document conflict resolution".to_string(),
        ));
      }
    }
    GitSyncConflictKindInput::Document => {
      if req.resolution == GitSyncConflictResolutionInput::ManualMerge {
        let Some(merged) = req.merged_content.as_deref() else {
          return Err((
            -32602,
            "merged_content is required when resolution is ManualMerge".to_string(),
          ));
        };
        if merged.trim().is_empty() {
          return Err((
            -32602,
            "merged_content must not be empty or whitespace-only".to_string(),
          ));
        }
        if merged.len() > MAX_GIT_SYNC_MANUAL_MERGE_BYTES {
          return Err((
            -32602,
            format!("merged_content exceeds maximum size of {MAX_GIT_SYNC_MANUAL_MERGE_BYTES} bytes"),
          ));
        }
      } else if req.merged_content.is_some() {
        return Err((
          -32602,
          "merged_content is only accepted when resolution is ManualMerge".to_string(),
        ));
      }
    }
  }

  // Layer 2: Live workspace membership, SettingsUpdate, conflict workspace
  // ownership, and exact document ACL BEFORE idempotency admission/replay.
  check_workspace_membership(&state.workspace_service, auth.user_id, req.workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, req.workspace_id, WorkspaceAction::SettingsUpdate).await?;

  let svc = phase6_ops_service(state)?;
  let target = svc
    .git_sync_conflict_authz_target(req.workspace_id, req.conflict_id, req.conflict_kind)
    .await
    .map_err(map_phase6_ops_error)?;

  if let Some(doc_action) =
    required_doc_action_for_conflict_resolve(req.conflict_kind, &target.conflict_type, req.resolution)
  {
    let doc_id = target.doc_id.ok_or_else(|| {
      (
        -32002,
        "Document conflict authorization target is missing doc_id".to_string(),
      )
    })?;
    assert_doc_permission(state, auth.user_id, req.workspace_id, doc_id, doc_action).await?;
  }

  let merged_content_sha256 = req
    .merged_content
    .as_deref()
    .map(|content| sha256_hex(content.as_bytes()));
  let semantic = json!({
    "workspace_id": req.workspace_id,
    "conflict_id": req.conflict_id,
    "conflict_kind": req.conflict_kind.as_str(),
    "resolution": req.resolution.as_str(),
    "merged_content_sha256": merged_content_sha256,
  });
  let guard = match begin_mcp_idempotency_with_payload(
    "git_sync_conflict_resolve",
    params,
    Some(&semantic),
    auth,
    state,
  )
  .await?
  {
    Ok(guard) => guard,
    Err(response) => {
      return Ok(match target.doc_id {
        Some(doc_id) => with_internal_document_identity(response, doc_id),
        None => response,
      });
    }
  };

  let input = GitSyncConflictResolveInput {
    workspace_id: req.workspace_id,
    conflict_id: req.conflict_id,
    conflict_kind: req.conflict_kind,
    resolution: req.resolution,
    merged_content: req.merged_content,
  };
  let outcome = async {
    let resolved = svc
      .git_sync_conflict_resolve(auth.user_id, input)
      .await
      .map_err(map_phase6_ops_error)?;
    let payload = serde_json::to_value(&resolved).map_err(|_| {
      (
        -32002,
        "git_sync_conflict_resolve response could not be serialized".to_string(),
      )
    })?;
    let response = mcp_json_response(payload);
    Ok(match target.doc_id {
      Some(doc_id) => with_internal_document_identity(response, doc_id),
      None => response,
    })
  }
  .await;

  finish_or_abort_mcp_write(guard, state, auth, outcome).await
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn doc_action_mapping_matches_authoritative_graphql_acl_contract() {
    assert_eq!(
      required_doc_action_for_conflict_resolve(
        GitSyncConflictKindInput::Document,
        "ModifyVsDelete",
        GitSyncConflictResolutionInput::GitWins,
      ),
      Some(DocAction::Delete)
    );
    for conflict_type in ["BothModified", "DeleteVsModify", "RenameVsRename", "RenameVsModify"] {
      assert_eq!(
        required_doc_action_for_conflict_resolve(
          GitSyncConflictKindInput::Document,
          conflict_type,
          GitSyncConflictResolutionInput::GitWins,
        ),
        Some(DocAction::Update)
      );
    }
    for conflict_type in [
      "BothModified",
      "DeleteVsModify",
      "ModifyVsDelete",
      "RenameVsRename",
      "RenameVsModify",
    ] {
      assert_eq!(
        required_doc_action_for_conflict_resolve(
          GitSyncConflictKindInput::Document,
          conflict_type,
          GitSyncConflictResolutionInput::ManualMerge,
        ),
        Some(DocAction::Update)
      );
      assert_eq!(
        required_doc_action_for_conflict_resolve(
          GitSyncConflictKindInput::Document,
          conflict_type,
          GitSyncConflictResolutionInput::MyoxusWins,
        ),
        None
      );
      assert_eq!(
        required_doc_action_for_conflict_resolve(
          GitSyncConflictKindInput::Document,
          conflict_type,
          GitSyncConflictResolutionInput::Dismissed,
        ),
        None
      );
      for resolution in [
        GitSyncConflictResolutionInput::MyoxusWins,
        GitSyncConflictResolutionInput::GitWins,
        GitSyncConflictResolutionInput::ManualMerge,
        GitSyncConflictResolutionInput::Dismissed,
      ] {
        assert_eq!(
          required_doc_action_for_conflict_resolve(GitSyncConflictKindInput::File, conflict_type, resolution),
          None
        );
      }
    }
  }
}
