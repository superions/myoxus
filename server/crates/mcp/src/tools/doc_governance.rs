// SPDX-License-Identifier: AGPL-3.0-or-later
//! MCP Phase 5 document governance, version lifecycle, trash & standalone
//! attachment-page tool handlers (`MCP-FC-17` & `MCP-FC-18` attachment page).
//!
//! Tools implemented:
//! - `doc_permissions_get`    (`read:docs`, `DocAction::Read`)
//! - `doc_access_update`      (`write:docs`, `DocAction::UsersManage`, required `idempotency_key`)
//! - `doc_version_diff`       (`read:docs`, `DocAction::Read`, enforces `LRN-20260501-DOCVER-DIFF-AUTH`)
//! - `doc_version_update`     (`write:docs`, `DocAction::Update`, required `idempotency_key`)
//! - `doc_version_delete`     (`write:docs`, `DocAction::Update`, required `idempotency_key`)
//! - `doc_history_capture`    (`write:docs`, `DocAction::Update`, required `idempotency_key`)
//! - `trash_list`             (`read:docs`, optionally `read:databases`)
//! - `doc_delete_permanently` (`write:docs`, `DocAction::Delete`, `confirm: true`, required `idempotency_key`)
//! - `attachment_page_create` (`write:docs`, `WorkspaceAction::CreateDoc` + `BlobsRead`, required `idempotency_key`)

use std::sync::Arc;

use myoxus_application::mcp::phase5::{
  AttachmentPageCreateInput, DocAccessGrantChange, DocAccessUpdateInput, DocVersionUpdateInput, McpPhase5Error,
  McpPhase5Services,
};
use myoxus_application::organizer::{CreateOrganizerLink, OrganizerLinkType};
use myoxus_domain::entities::{DocDefaultRole, DocRole};
use myoxus_domain::permission::{DocAction, WorkspaceAction};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::auth::McpAuthContext;

use super::doc_metadata::document_services;
use super::doc_version::{document_version_domain_json, document_version_head};
use super::{
  McpToolState, assert_doc_permission, assert_workspace_permission, begin_mcp_idempotency_with_payload,
  check_workspace_membership, finish_or_abort_mcp_write, folder, map_workspace_content_link_error, mcp_json_response,
  mcp_result_string, require_mcp_database_scope, require_mcp_scope, resolve_doc_in_workspace,
  resolve_external_document_for_mcp, with_internal_document_identity, workspace_content_link_service,
};

pub(super) type HandlerError = (i32, String);

pub(super) fn phase5_service(state: &McpToolState) -> Result<Arc<dyn McpPhase5Services>, HandlerError> {
  state.phase5_services.clone().ok_or_else(|| {
    (
      -32002,
      "Phase 5 MCP services are not configured on this server".to_string(),
    )
  })
}

pub(super) fn map_phase5_error(err: McpPhase5Error) -> HandlerError {
  match err {
    McpPhase5Error::InvalidInput(msg) => (-32602, msg),
    McpPhase5Error::Forbidden(msg) => (-32003, msg),
    McpPhase5Error::NotFound(msg) => (-32004, msg),
    McpPhase5Error::Conflict(msg) => (-32009, msg),
    McpPhase5Error::TooLarge(msg) => (-32009, format!("RESULT_TOO_LARGE: {msg}")),
    McpPhase5Error::Unavailable(msg) => (-32002, msg),
    McpPhase5Error::Internal(msg) => (-32002, msg),
  }
}

// ─── doc_permissions_get ──────────────────────────────────────────────────────

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DocPermissionsGetRequest {
  workspace_id: Uuid,
  external_id: String,
}

#[tracing::instrument(skip_all)]
pub(super) async fn doc_permissions_get(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "read:docs")?;
  let req: DocPermissionsGetRequest = serde_json::from_value(params.clone())
    .map_err(|err| (-32602, format!("Invalid doc_permissions_get arguments: {err}")))?;
  check_workspace_membership(&state.workspace_service, auth.user_id, req.workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, req.workspace_id, WorkspaceAction::Read).await?;
  let resolved = resolve_external_document_for_mcp(&state.doc_service, req.workspace_id, &req.external_id).await?;
  resolve_doc_in_workspace(&state.doc_service, req.workspace_id, resolved.internal_id).await?;
  assert_doc_permission(
    state,
    auth.user_id,
    req.workspace_id,
    resolved.internal_id,
    DocAction::Read,
  )
  .await?;

  let svc = phase5_service(state)?;
  let output = svc
    .doc_permissions_get(
      auth.user_id,
      req.workspace_id,
      resolved.internal_id,
      &resolved.external_id,
    )
    .await
    .map_err(map_phase5_error)?;

  let payload = serde_json::to_value(&output).map_err(|_| {
    (
      -32002,
      "doc_permissions_get response could not be serialized".to_string(),
    )
  })?;
  Ok(with_internal_document_identity(
    mcp_json_response(payload),
    resolved.internal_id,
  ))
}

// ─── doc_access_update ────────────────────────────────────────────────────────

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct DocAccessGrantInput {
  user_id: Uuid,
  role: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct DocAccessUpdateRequest {
  workspace_id: Uuid,
  external_id: String,
  idempotency_key: String,
  #[serde(default)]
  default_role: Option<String>,
  #[serde(default)]
  grants: Vec<DocAccessGrantInput>,
  #[serde(default)]
  revoke_user_ids: Vec<Uuid>,
}

fn parse_grant_role(raw: &str) -> Result<DocRole, HandlerError> {
  match raw.trim().to_ascii_lowercase().as_str() {
    "reader" | "viewer" => Ok(DocRole::Reader),
    "commenter" => Ok(DocRole::Commenter),
    "editor" => Ok(DocRole::Editor),
    "manager" => Ok(DocRole::Manager),
    other => Err((
      -32602,
      format!("Unsupported document grant role '{other}'; expected Reader, Commenter, Editor, or Manager"),
    )),
  }
}

fn parse_default_role(raw: &str) -> Result<DocDefaultRole, HandlerError> {
  match raw.trim().to_ascii_lowercase().as_str() {
    "editor" => Ok(DocDefaultRole::Editor),
    "reader" | "viewer" => Ok(DocDefaultRole::Viewer),
    other => Err((
      -32602,
      format!("Unsupported document default_role '{other}'; expected Editor or Reader"),
    )),
  }
}

#[tracing::instrument(skip_all)]
pub(super) async fn doc_access_update(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "write:docs")?;
  let req: DocAccessUpdateRequest = serde_json::from_value(params.clone())
    .map_err(|err| (-32602, format!("Invalid doc_access_update arguments: {err}")))?;
  if req.default_role.is_none() && req.grants.is_empty() && req.revoke_user_ids.is_empty() {
    return Err((
      -32602,
      "At least one of default_role, grants, or revoke_user_ids is required".to_string(),
    ));
  }
  if req.grants.len() > 200 || req.revoke_user_ids.len() > 200 {
    return Err((
      -32602,
      "grants and revoke_user_ids may contain at most 200 entries each".to_string(),
    ));
  }

  let default_role = req.default_role.as_deref().map(parse_default_role).transpose()?;
  let mut parsed_grants = Vec::with_capacity(req.grants.len());
  for entry in &req.grants {
    parsed_grants.push(DocAccessGrantChange {
      user_id: entry.user_id,
      role: parse_grant_role(&entry.role)?,
    });
  }

  // Always authorize live before idempotency admission / replay.
  check_workspace_membership(&state.workspace_service, auth.user_id, req.workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, req.workspace_id, WorkspaceAction::Read).await?;
  let resolved = resolve_external_document_for_mcp(&state.doc_service, req.workspace_id, &req.external_id).await?;
  resolve_doc_in_workspace(&state.doc_service, req.workspace_id, resolved.internal_id).await?;
  assert_doc_permission(
    state,
    auth.user_id,
    req.workspace_id,
    resolved.internal_id,
    DocAction::UsersManage,
  )
  .await?;

  let mut semantic = serde_json::to_value(&req).map_err(|_| {
    (
      -32602,
      "doc_access_update arguments could not be normalized".to_string(),
    )
  })?;
  if let Some(obj) = semantic.as_object_mut() {
    obj.remove("idempotency_key");
    obj.insert("external_id".to_string(), json!(resolved.internal_id));
  }

  let guard =
    match begin_mcp_idempotency_with_payload("doc_access_update", params, Some(&semantic), auth, state).await? {
      Ok(guard) => guard,
      Err(response) => return Ok(response),
    };

  let svc = phase5_service(state)?;
  let input = DocAccessUpdateInput {
    default_role,
    grants: parsed_grants,
    revoke_user_ids: req.revoke_user_ids,
  };
  let outcome = async {
    let updated = svc
      .doc_access_update(
        auth.user_id,
        req.workspace_id,
        resolved.internal_id,
        &resolved.external_id,
        input,
      )
      .await
      .map_err(map_phase5_error)?;
    let payload = serde_json::to_value(&updated)
      .map_err(|_| (-32002, "doc_access_update response could not be serialized".to_string()))?;
    Ok(with_internal_document_identity(
      mcp_json_response(payload),
      resolved.internal_id,
    ))
  }
  .await;

  finish_or_abort_mcp_write(guard, state, auth, outcome).await
}

// ─── doc_version_diff ─────────────────────────────────────────────────────────

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DocVersionDiffRequest {
  workspace_id: Uuid,
  external_id: String,
  from_version_id: Uuid,
  #[serde(default)]
  to_version_id: Option<Uuid>,
  #[serde(default)]
  max_blocks: Option<usize>,
}

#[tracing::instrument(skip_all)]
pub(super) async fn doc_version_diff(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "read:docs")?;
  let req: DocVersionDiffRequest = serde_json::from_value(params.clone())
    .map_err(|err| (-32602, format!("Invalid doc_version_diff arguments: {err}")))?;
  let max_blocks = req.max_blocks.unwrap_or(200);
  if !(1..=500).contains(&max_blocks) {
    return Err((-32602, "max_blocks must be between 1 and 500".to_string()));
  }

  // LRN-20260501-DOCVER-DIFF-AUTH: Resolve and assert live DocAction::Read BEFORE
  // inspecting any document version row or snapshot bytes.
  check_workspace_membership(&state.workspace_service, auth.user_id, req.workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, req.workspace_id, WorkspaceAction::Read).await?;
  let resolved = resolve_external_document_for_mcp(&state.doc_service, req.workspace_id, &req.external_id).await?;
  resolve_doc_in_workspace(&state.doc_service, req.workspace_id, resolved.internal_id).await?;
  assert_doc_permission(
    state,
    auth.user_id,
    req.workspace_id,
    resolved.internal_id,
    DocAction::Read,
  )
  .await?;

  let svc = phase5_service(state)?;
  let diff = svc
    .doc_version_diff(
      auth.user_id,
      req.workspace_id,
      resolved.internal_id,
      &resolved.external_id,
      req.from_version_id,
      req.to_version_id,
      max_blocks,
    )
    .await
    .map_err(map_phase5_error)?;

  let payload = serde_json::to_value(&diff)
    .map_err(|_| (-32002, "doc_version_diff response could not be serialized".to_string()))?;
  Ok(with_internal_document_identity(
    mcp_json_response(payload),
    resolved.internal_id,
  ))
}

// ─── doc_version_update ───────────────────────────────────────────────────────

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct DocVersionUpdateRequest {
  workspace_id: Uuid,
  external_id: String,
  version_id: Uuid,
  idempotency_key: String,
  #[serde(default)]
  label: Option<String>,
  #[serde(default)]
  description: Option<String>,
  #[serde(default)]
  clear_description: bool,
  #[serde(default)]
  pinned: Option<bool>,
}

#[tracing::instrument(skip_all)]
pub(super) async fn doc_version_update(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "write:docs")?;
  let req: DocVersionUpdateRequest = serde_json::from_value(params.clone())
    .map_err(|err| (-32602, format!("Invalid doc_version_update arguments: {err}")))?;
  if req.label.is_none() && req.description.is_none() && !req.clear_description && req.pinned.is_none() {
    return Err((
      -32602,
      "At least one of label, description, clear_description, or pinned is required".to_string(),
    ));
  }
  if req.clear_description && req.description.is_some() {
    return Err((
      -32602,
      "description and clear_description cannot be supplied together".to_string(),
    ));
  }
  let sanitized_label = if let Some(raw) = &req.label {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 160 {
      return Err((-32602, "label must contain between 1 and 160 bytes".to_string()));
    }
    Some(trimmed.to_string())
  } else {
    None
  };
  let sanitized_description = if req.clear_description {
    Some(None)
  } else if let Some(raw) = &req.description {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
      Some(None)
    } else {
      Some(Some(trimmed.chars().take(2048).collect::<String>()))
    }
  } else {
    None
  };

  check_workspace_membership(&state.workspace_service, auth.user_id, req.workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, req.workspace_id, WorkspaceAction::Read).await?;
  let resolved = resolve_external_document_for_mcp(&state.doc_service, req.workspace_id, &req.external_id).await?;
  resolve_doc_in_workspace(&state.doc_service, req.workspace_id, resolved.internal_id).await?;
  assert_doc_permission(
    state,
    auth.user_id,
    req.workspace_id,
    resolved.internal_id,
    DocAction::Update,
  )
  .await?;

  let mut semantic = serde_json::to_value(&req).map_err(|_| {
    (
      -32602,
      "doc_version_update arguments could not be normalized".to_string(),
    )
  })?;
  if let Some(obj) = semantic.as_object_mut() {
    obj.remove("idempotency_key");
    obj.insert("external_id".to_string(), json!(resolved.internal_id));
  }

  let guard =
    match begin_mcp_idempotency_with_payload("doc_version_update", params, Some(&semantic), auth, state).await? {
      Ok(guard) => guard,
      Err(response) => return Ok(response),
    };

  let svc = phase5_service(state)?;
  let input = DocVersionUpdateInput {
    label: sanitized_label,
    description: sanitized_description,
    pinned: req.pinned,
  };
  let outcome = async {
    let updated = svc
      .doc_version_update(
        auth.user_id,
        req.workspace_id,
        resolved.internal_id,
        req.version_id,
        input,
      )
      .await
      .map_err(map_phase5_error)?;
    let policy = document_services(state)
      .policy(resolved.internal_id, req.workspace_id)
      .await
      .map_err(|e| (-32002, format!("doc_version_update metadata head failed: {e}")))?;
    let head = document_version_head(&policy)?;
    let version = document_version_domain_json(&updated, head, &resolved.external_id);
    Ok(with_internal_document_identity(
      mcp_json_response(json!({ "version": version })),
      resolved.internal_id,
    ))
  }
  .await;

  finish_or_abort_mcp_write(guard, state, auth, outcome).await
}

// ─── doc_version_delete ───────────────────────────────────────────────────────

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct DocVersionDeleteRequest {
  workspace_id: Uuid,
  external_id: String,
  version_id: Uuid,
  idempotency_key: String,
}

#[tracing::instrument(skip_all)]
pub(super) async fn doc_version_delete(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "write:docs")?;
  let req: DocVersionDeleteRequest = serde_json::from_value(params.clone())
    .map_err(|err| (-32602, format!("Invalid doc_version_delete arguments: {err}")))?;

  check_workspace_membership(&state.workspace_service, auth.user_id, req.workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, req.workspace_id, WorkspaceAction::Read).await?;
  let resolved = resolve_external_document_for_mcp(&state.doc_service, req.workspace_id, &req.external_id).await?;
  resolve_doc_in_workspace(&state.doc_service, req.workspace_id, resolved.internal_id).await?;
  assert_doc_permission(
    state,
    auth.user_id,
    req.workspace_id,
    resolved.internal_id,
    DocAction::Update,
  )
  .await?;

  let mut semantic = serde_json::to_value(&req).map_err(|_| {
    (
      -32602,
      "doc_version_delete arguments could not be normalized".to_string(),
    )
  })?;
  if let Some(obj) = semantic.as_object_mut() {
    obj.remove("idempotency_key");
    obj.insert("external_id".to_string(), json!(resolved.internal_id));
  }

  let guard =
    match begin_mcp_idempotency_with_payload("doc_version_delete", params, Some(&semantic), auth, state).await? {
      Ok(guard) => guard,
      Err(response) => return Ok(response),
    };

  let svc = phase5_service(state)?;
  let outcome = async {
    let deleted = svc
      .doc_version_delete(auth.user_id, req.workspace_id, resolved.internal_id, req.version_id)
      .await
      .map_err(map_phase5_error)?;
    Ok(with_internal_document_identity(
      mcp_json_response(json!({
        "workspaceId": req.workspace_id,
        "externalId": resolved.external_id,
        "versionId": req.version_id,
        "deleted": deleted,
      })),
      resolved.internal_id,
    ))
  }
  .await;

  finish_or_abort_mcp_write(guard, state, auth, outcome).await
}

// ─── doc_history_capture ──────────────────────────────────────────────────────

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct DocHistoryCaptureRequest {
  workspace_id: Uuid,
  external_id: String,
  idempotency_key: String,
  #[serde(default)]
  name: Option<String>,
  #[serde(default)]
  description: Option<String>,
}

#[tracing::instrument(skip_all)]
pub(super) async fn doc_history_capture(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "write:docs")?;
  let req: DocHistoryCaptureRequest = serde_json::from_value(params.clone())
    .map_err(|err| (-32602, format!("Invalid doc_history_capture arguments: {err}")))?;
  let sanitized_name = if let Some(raw) = &req.name {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 160 {
      return Err((
        -32602,
        "name must contain between 1 and 160 bytes when provided".to_string(),
      ));
    }
    Some(trimmed.to_string())
  } else {
    None
  };
  let sanitized_description = req.description.as_deref().and_then(|raw| {
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| trimmed.chars().take(2048).collect::<String>())
  });

  check_workspace_membership(&state.workspace_service, auth.user_id, req.workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, req.workspace_id, WorkspaceAction::Read).await?;
  let resolved = resolve_external_document_for_mcp(&state.doc_service, req.workspace_id, &req.external_id).await?;
  resolve_doc_in_workspace(&state.doc_service, req.workspace_id, resolved.internal_id).await?;
  assert_doc_permission(
    state,
    auth.user_id,
    req.workspace_id,
    resolved.internal_id,
    DocAction::Update,
  )
  .await?;

  let mut semantic = serde_json::to_value(&req).map_err(|_| {
    (
      -32602,
      "doc_history_capture arguments could not be normalized".to_string(),
    )
  })?;
  if let Some(obj) = semantic.as_object_mut() {
    obj.remove("idempotency_key");
    obj.insert("external_id".to_string(), json!(resolved.internal_id));
  }

  let guard =
    match begin_mcp_idempotency_with_payload("doc_history_capture", params, Some(&semantic), auth, state).await? {
      Ok(guard) => guard,
      Err(response) => return Ok(response),
    };

  let request_key = Uuid::new_v5(
    &auth.key_id,
    format!(
      "myoxus:doc-history-capture:{}:{}:{}",
      req.workspace_id, resolved.internal_id, req.idempotency_key
    )
    .as_bytes(),
  );
  let svc = phase5_service(state)?;
  let outcome = async {
    let saved = svc
      .doc_history_capture(
        auth.user_id,
        req.workspace_id,
        resolved.internal_id,
        request_key,
        sanitized_name,
        sanitized_description,
      )
      .await
      .map_err(map_phase5_error)?;
    let version_json = if let Some(version) = &saved.version {
      let policy = document_services(state)
        .policy(resolved.internal_id, req.workspace_id)
        .await
        .map_err(|e| (-32002, format!("doc_history_capture metadata head failed: {e}")))?;
      let head = document_version_head(&policy)?;
      Some(document_version_domain_json(version, head, &resolved.external_id))
    } else {
      None
    };
    Ok(with_internal_document_identity(
      mcp_json_response(json!({
        "workspaceId": req.workspace_id,
        "externalId": resolved.external_id,
        "historyId": saved.history_id,
        "replayed": saved.replayed,
        "version": version_json,
      })),
      resolved.internal_id,
    ))
  }
  .await;

  finish_or_abort_mcp_write(guard, state, auth, outcome).await
}

// ─── trash_list ───────────────────────────────────────────────────────────────

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TrashListRequest {
  workspace_id: Uuid,
  #[serde(default)]
  limit: Option<usize>,
  #[serde(default)]
  include_databases: bool,
}

#[tracing::instrument(skip_all)]
pub(super) async fn trash_list(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "read:docs")?;
  let req: TrashListRequest =
    serde_json::from_value(params.clone()).map_err(|err| (-32602, format!("Invalid trash_list arguments: {err}")))?;
  if req.include_databases {
    require_mcp_database_scope(auth, false)?;
  }
  let limit = req.limit.unwrap_or(50);
  if !(1..=200).contains(&limit) {
    return Err((-32602, "limit must be between 1 and 200".to_string()));
  }

  check_workspace_membership(&state.workspace_service, auth.user_id, req.workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, req.workspace_id, WorkspaceAction::Read).await?;

  let svc = phase5_service(state)?;
  let output = svc
    .trash_list(auth.user_id, req.workspace_id, limit, req.include_databases)
    .await
    .map_err(map_phase5_error)?;

  let payload =
    serde_json::to_value(&output).map_err(|_| (-32002, "trash_list response could not be serialized".to_string()))?;
  Ok(mcp_json_response(payload))
}

// ─── doc_delete_permanently ───────────────────────────────────────────────────

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct DocDeletePermanentlyRequest {
  workspace_id: Uuid,
  external_id: String,
  confirm: bool,
  expected_external_id: String,
  idempotency_key: String,
}

#[tracing::instrument(skip_all)]
pub(super) async fn doc_delete_permanently(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "write:docs")?;
  let req: DocDeletePermanentlyRequest = serde_json::from_value(params.clone())
    .map_err(|err| (-32602, format!("Invalid doc_delete_permanently arguments: {err}")))?;
  if !req.confirm {
    return Err((
      -32602,
      "MIX_MCP_PERMANENT_DELETE_CONFIRMATION_REQUIRED: confirm must be true".to_string(),
    ));
  }
  let external_id = req.external_id.trim().to_string();
  let expected_external_id = req.expected_external_id.trim().to_string();
  if external_id.is_empty() || external_id != expected_external_id {
    return Err((
      -32602,
      "MIX_MCP_PERMANENT_DELETE_TARGET_MISMATCH: expected_external_id must exactly match external_id".to_string(),
    ));
  }

  // Always check live workspace membership & read access first.
  check_workspace_membership(&state.workspace_service, auth.user_id, req.workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, req.workspace_id, WorkspaceAction::Read).await?;

  // Resolve document if still present (including trashed documents, since
  // `doc_delete_permanently` specifically purges already-trashed documents).
  // A purged document may be replayed by the same API key using its original
  // idempotency key (matching database_delete_permanently).
  let resolved = match resolve_external_document_for_mcp(&state.doc_service, req.workspace_id, &external_id).await {
    Ok(doc) => {
      let doc_meta = state
        .doc_service
        .get_metadata_including_deleted(doc.internal_id)
        .await
        .map_err(|e| (-32002, format!("Failed to load doc: {e}")))?
        .ok_or_else(|| (-32004, "Document not found".to_string()))?;
      if doc_meta.workspace_id != Some(req.workspace_id)
        || doc_meta.blocked
        || doc_meta.is_workspace_root
        || doc_meta.doc_kind == myoxus_domain::entities::DocKind::System
      {
        return Err((-32004, "Document not found".to_string()));
      }
      assert_doc_permission(
        state,
        auth.user_id,
        req.workspace_id,
        doc.internal_id,
        DocAction::Delete,
      )
      .await?;
      Some(doc)
    }
    Err((-32004, _)) => None,
    Err(err) => return Err(err),
  };

  let semantic = json!({
    "workspace_id": req.workspace_id,
    "external_id": resolved.as_ref().map(|d| d.external_id.as_str()).unwrap_or(external_id.as_str()),
    "confirm": true,
    "expected_external_id": expected_external_id,
  });

  let guard =
    match begin_mcp_idempotency_with_payload("doc_delete_permanently", params, Some(&semantic), auth, state).await? {
      Ok(guard) => guard,
      Err(response) => {
        if resolved.is_none() {
          let receipt_ws = mcp_result_string(&response, "workspaceId").and_then(|v| Uuid::parse_str(&v).ok());
          let receipt_ext = mcp_result_string(&response, "externalId");
          if receipt_ws != Some(req.workspace_id) || receipt_ext.as_deref() != Some(external_id.as_str()) {
            return Err((-32004, "Document not found".to_string()));
          }
        }
        return Ok(response);
      }
    };

  let svc = phase5_service(state)?;
  let outcome = async {
    let Some(doc) = resolved else {
      return Err((-32004, "Document not found".to_string()));
    };
    let deleted = svc
      .doc_delete_permanently(auth.user_id, req.workspace_id, &doc.external_id)
      .await
      .map_err(map_phase5_error)?;
    let response = mcp_json_response(json!({
      "workspaceId": deleted.workspace_id,
      "externalId": deleted.external_id,
      "status": deleted.status,
      "deleted": deleted.deleted,
      "rootMetaRemoved": deleted.root_meta_removed,
      "reason": deleted.reason,
    }));
    Ok(with_internal_document_identity(
      response,
      deleted.internal_doc_id.unwrap_or(doc.internal_id),
    ))
  }
  .await;

  finish_or_abort_mcp_write(guard, state, auth, outcome).await
}

// ─── attachment_page_create ───────────────────────────────────────────────────

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct AttachmentPageCreateRequest {
  workspace_id: Uuid,
  blob_key: String,
  idempotency_key: String,
  #[serde(default)]
  title: Option<String>,
  #[serde(default)]
  name: Option<String>,
  #[serde(default)]
  embed: bool,
  #[serde(default)]
  style: Option<String>,
  #[serde(default)]
  folder_id: Option<String>,
  #[serde(default)]
  folder_path: Option<Vec<String>>,
}

#[tracing::instrument(skip_all)]
pub(super) async fn attachment_page_create(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "write:docs")?;
  let req: AttachmentPageCreateRequest = serde_json::from_value(params.clone())
    .map_err(|err| (-32602, format!("Invalid attachment_page_create arguments: {err}")))?;
  let blob_key = req.blob_key.trim().to_string();
  if blob_key.is_empty() {
    return Err((-32602, "blob_key must not be empty".to_string()));
  }
  if let Some(style) = req.style.as_deref()
    && !matches!(style, "horizontalThin" | "cubeThick")
  {
    return Err((-32602, "style must be 'horizontalThin' or 'cubeThick'".to_string()));
  }
  if req.folder_id.is_some() && req.folder_path.is_some() {
    return Err((
      -32602,
      "folder_id and folder_path cannot be supplied together".to_string(),
    ));
  }

  check_workspace_membership(&state.workspace_service, auth.user_id, req.workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, req.workspace_id, WorkspaceAction::CreateDoc).await?;
  assert_workspace_permission(state, auth.user_id, req.workspace_id, WorkspaceAction::BlobsRead).await?;

  let destination = if req.folder_id.is_some() || req.folder_path.is_some() {
    folder::validate_destination_selector(req.folder_id.as_deref(), req.folder_path.as_deref())?;
    assert_workspace_permission(state, auth.user_id, req.workspace_id, WorkspaceAction::OrganizeUpdate).await?;
    Some(
      folder::resolve_existing_destination(
        state,
        req.workspace_id,
        req.folder_id.as_deref(),
        req.folder_path.as_deref(),
      )
      .await?,
    )
  } else {
    None
  };

  let mut semantic = serde_json::to_value(&req).map_err(|_| {
    (
      -32602,
      "attachment_page_create arguments could not be normalized".to_string(),
    )
  })?;
  if let Some(obj) = semantic.as_object_mut() {
    obj.remove("idempotency_key");
  }

  let guard =
    match begin_mcp_idempotency_with_payload("attachment_page_create", params, Some(&semantic), auth, state).await? {
      Ok(guard) => guard,
      Err(response) => {
        if let Some(doc_id) = response
          .get("_mcpInternalDocumentId")
          .and_then(Value::as_str)
          .and_then(|v| Uuid::parse_str(v).ok())
        {
          assert_doc_permission(state, auth.user_id, req.workspace_id, doc_id, DocAction::Read).await?;
        }
        return Ok(response);
      }
    };

  let svc = phase5_service(state)?;
  let input = AttachmentPageCreateInput {
    blob_key,
    title: req.title.and_then(|v| {
      let t = v.trim();
      (!t.is_empty()).then(|| t.to_string())
    }),
    name: req.name.and_then(|v| {
      let t = v.trim();
      (!t.is_empty()).then(|| t.to_string())
    }),
    embed: req.embed,
    style: req.style,
  };

  let outcome = async {
    let created = svc
      .attachment_page_create(auth.user_id, req.workspace_id, input)
      .await
      .map_err(map_phase5_error)?;

    let mut placed_folder_id: Option<String> = None;
    let mut folder_entry_id: Option<String> = None;
    if let Some(dest) = destination {
      let links = workspace_content_link_service(state);
      let entry = links
        .create(
          auth.user_id,
          req.workspace_id,
          CreateOrganizerLink {
            id: Uuid::new_v4().to_string(),
            parent_id: dest.folder_id.clone(),
            link_type: OrganizerLinkType::Doc,
            target_id: created.external_id.clone(),
            target_workspace_id: None,
            index: None,
          },
        )
        .await
        .map_err(map_workspace_content_link_error)?;
      placed_folder_id = Some(dest.folder_id);
      folder_entry_id = Some(entry.id);
    }

    Ok(with_internal_document_identity(
      mcp_json_response(json!({
        "workspaceId": req.workspace_id,
        "externalId": created.external_id,
        "title": created.title,
        "blobKey": created.blob_key,
        "filename": created.filename,
        "mimeType": created.mime_type,
        "sizeBytes": created.size_bytes,
        "folderId": placed_folder_id,
        "folderEntryId": folder_entry_id,
      })),
      created.doc_id,
    ))
  }
  .await;

  finish_or_abort_mcp_write(guard, state, auth, outcome).await
}
