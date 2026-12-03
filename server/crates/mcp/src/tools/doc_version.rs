// SPDX-License-Identifier: AGPL-3.0-or-later
//! MCP document version list/create handlers and version domain projection helpers.

use serde_json::{Value, json};
use uuid::Uuid;

use myoxus_application::document_version::DocumentVersionCreateRequest;
use myoxus_domain::entities::DocumentVersion;
use myoxus_domain::permission::DocAction;

use crate::auth::McpAuthContext;

use super::McpToolState;
use super::doc_metadata::document_services;
use super::shared::{
  assert_doc_permission, check_workspace_membership, optional_mcp_write, parse_uuid, required_string,
  resolve_doc_in_workspace, resolve_external_document_for_mcp, with_internal_document_identity,
};

// ─── Document-version tools ─────────────────────────────────────────────────

pub(super) async fn doc_version_list(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  if !auth.has_scope("read:docs") {
    return Err((-32003, "Scope 'read:docs' required".to_string()));
  }
  let services = document_services(state);
  let workspace_id = parse_uuid(params, "workspace_id")?;
  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  let external_id = required_string(params, "external_id")?;
  let resolved = resolve_external_document_for_mcp(&state.doc_service, workspace_id, &external_id).await?;
  let doc_id = resolved.internal_id;
  resolve_doc_in_workspace(&state.doc_service, workspace_id, doc_id).await?;

  assert_doc_permission(state, auth.user_id, workspace_id, doc_id, DocAction::Read).await?;
  let policy = services
    .policy(doc_id, workspace_id)
    .await
    .map_err(|e| (-32002, format!("doc_version_list metadata head failed: {e}")))?;
  let version_head = document_version_head(&policy)?;
  let rows = services
    .list_versions(doc_id)
    .await
    .map_err(|e| (-32002, format!("doc_version_list failed: {e}")))?;

  let versions = rows
    .iter()
    .map(|version| document_version_domain_json(version, version_head, &resolved.external_id))
    .collect::<Vec<_>>();
  Ok(json!({
    "content": [{"type": "text", "text": serde_json::to_string_pretty(&json!({
      "externalId": resolved.external_id,
      "versions": versions,
    })).unwrap_or_default()}]
  }))
}

pub(super) async fn doc_version_create(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  if !auth.has_scope("write:docs") {
    return Err((-32003, "Scope 'write:docs' required".to_string()));
  }
  let services = document_services(state);
  let label = sanitize_doc_version_label(params)?;
  let description = sanitize_doc_version_description(params);
  let workspace_id = parse_uuid(params, "workspace_id")?;
  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  let external_id = required_string(params, "external_id")?;
  let resolved = resolve_external_document_for_mcp(&state.doc_service, workspace_id, &external_id).await?;
  let doc_id = resolved.internal_id;
  resolve_doc_in_workspace(&state.doc_service, workspace_id, doc_id).await?;
  assert_doc_permission(state, auth.user_id, workspace_id, doc_id, DocAction::Update).await?;

  optional_mcp_write("doc_version_create", params, auth, state, async {
    let version = services
      .create_version(DocumentVersionCreateRequest::manual(
        doc_id,
        workspace_id,
        auth.user_id,
        Some(label),
        description,
      ))
      .await
      .map_err(|e| (-32002, format!("doc_version_create failed: {e}")))?;
    let policy = services
      .policy(doc_id, workspace_id)
      .await
      .map_err(|e| (-32002, format!("doc_version_create metadata head failed: {e}")))?;
    let version_head = document_version_head(&policy)?;
    let version = document_version_domain_json(&version, version_head, &resolved.external_id);
    Ok(with_internal_document_identity(
      json!({
        "content": [{"type": "text", "text": serde_json::to_string_pretty(&json!({
          "version": version,
        })).unwrap_or_default()}]
      }),
      doc_id,
    ))
  })
  .await
}

pub(super) fn sanitize_doc_version_label(params: &Value) -> Result<String, (i32, String)> {
  let label = params
    .get("label")
    .and_then(|value| value.as_str())
    .ok_or_else(|| (-32602, "Missing required parameter: label".to_string()))?
    .trim();
  if label.is_empty() {
    return Err((-32602, "label must not be empty".to_string()));
  }
  if label.len() > 160 {
    return Err((-32602, "label must be at most 160 bytes".to_string()));
  }
  Ok(label.to_string())
}

pub(super) fn sanitize_doc_version_description(params: &Value) -> Option<String> {
  params
    .get("description")
    .and_then(|value| value.as_str())
    .and_then(|raw| {
      let trimmed = raw.trim();
      if trimmed.is_empty() {
        None
      } else {
        Some(trimmed.chars().take(2048).collect::<String>())
      }
    })
}

#[derive(Debug, Clone, Copy)]
pub(super) struct DocumentVersionHead {
  current_version_id: Option<Uuid>,
  dirty_since_current_version: bool,
}

pub(super) fn document_version_domain_json(
  version: &DocumentVersion,
  version_head: DocumentVersionHead,
  external_id: &str,
) -> Value {
  let current_version_id = version_head.current_version_id;
  json!({
    "id": version.id.to_string(),
    "externalId": external_id,
    "workspaceId": version.workspace_id.to_string(),
    "docHistoryId": version.doc_history_id,
    "versionNo": version.version_no,
    "label": version.label,
    "description": version.description,
    "event": version.event.as_str(),
    "kind": version.kind.as_str(),
    "createdBy": version.created_by.to_string(),
    "createdAt": version.created_at.to_rfc3339(),
    "isPinned": version.is_pinned,
    "isProtected": version.is_protected,
    "currentVersionId": current_version_id.map(|id| id.to_string()),
    "isCurrentDocumentVersion": current_version_id == Some(version.id),
    "dirtySinceCurrentVersion": version_head.dirty_since_current_version,
  })
}

pub(super) fn document_version_head(
  policy: &myoxus_application::document_metadata_policy::DocumentMetadataEffectivePolicy,
) -> Result<DocumentVersionHead, (i32, String)> {
  let state = policy
    .state
    .as_ref()
    .ok_or_else(|| (-32004, "Document metadata state is unavailable".to_string()))?;
  Ok(DocumentVersionHead {
    current_version_id: state.current_version_id,
    dirty_since_current_version: state.dirty_since_current_version,
  })
}
