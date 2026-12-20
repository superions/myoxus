// SPDX-License-Identifier: AGPL-3.0-or-later
//! MCP Phase 5 diagram validation and curated diagram template catalog handlers (`MCP-FC-18`).
//!
//! Tools implemented:
//! - `diagram_mermaid_validate` (`read:docs`)
//! - `diagram_template_list`    (`read:workspaces`)
//! - `diagram_template_get`     (`read:workspaces`)

use myoxus_application::mcp::phase5::{DiagramTemplateGetInput, DiagramTemplateListFilter};
use serde::Deserialize;
use serde_json::Value;
use uuid::Uuid;

use crate::auth::McpAuthContext;

use super::doc_governance::{HandlerError, map_phase5_error, phase5_service};
use super::{McpToolState, check_workspace_membership, mcp_json_response, require_mcp_scope};

const MAX_MERMAID_SOURCE_BYTES: usize = 512 * 1024;

// ─── diagram_mermaid_validate ─────────────────────────────────────────────────

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MermaidValidateRequest {
  source: String,
  #[serde(default)]
  diagram_id: Option<String>,
  #[serde(default)]
  include_svg: bool,
}

#[tracing::instrument(skip_all)]
pub(super) async fn mermaid_validate(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "read:docs")?;
  let req: MermaidValidateRequest = serde_json::from_value(params.clone())
    .map_err(|err| (-32602, format!("Invalid diagram_mermaid_validate arguments: {err}")))?;
  if req.source.trim().is_empty() {
    return Err((-32602, "source must not be empty".to_string()));
  }
  if req.source.len() > MAX_MERMAID_SOURCE_BYTES {
    return Err((
      -32602,
      format!("source exceeds maximum allowed size of {MAX_MERMAID_SOURCE_BYTES} bytes"),
    ));
  }
  if let Some(id) = req.diagram_id.as_deref()
    && (id.trim().is_empty() || id.len() > 128)
  {
    return Err((
      -32602,
      "diagram_id must contain 1 to 128 characters when provided".to_string(),
    ));
  }

  let svc = phase5_service(state)?;
  let output = svc
    .mermaid_validate(&req.source, req.diagram_id.as_deref(), req.include_svg)
    .await
    .map_err(map_phase5_error)?;

  let payload = serde_json::to_value(&output).map_err(|_| {
    (
      -32002,
      "diagram_mermaid_validate response could not be serialized".to_string(),
    )
  })?;
  Ok(mcp_json_response(payload))
}

// ─── diagram_template_list ────────────────────────────────────────────────────

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DiagramTemplateListRequest {
  workspace_id: Uuid,
  #[serde(default)]
  format: Option<String>,
  #[serde(default)]
  diagram_type: Option<String>,
  #[serde(default)]
  category: Option<String>,
  #[serde(default)]
  complexity: Option<String>,
  #[serde(default)]
  locale: Option<String>,
}

#[tracing::instrument(skip_all)]
pub(super) async fn template_list(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "read:workspaces")?;
  let req: DiagramTemplateListRequest = serde_json::from_value(params.clone())
    .map_err(|err| (-32602, format!("Invalid diagram_template_list arguments: {err}")))?;
  if let Some(format) = req.format.as_deref()
    && !matches!(format.trim().to_ascii_lowercase().as_str(), "mermaid" | "bpmn")
  {
    return Err((-32602, "format must be 'mermaid' or 'bpmn'".to_string()));
  }
  if let Some(category) = req.category.as_deref()
    && !matches!(
      category.trim().to_ascii_lowercase().as_str(),
      "processes" | "software" | "planning" | "data"
    )
  {
    return Err((
      -32602,
      "category must be 'processes', 'software', 'planning', or 'data'".to_string(),
    ));
  }
  if let Some(complexity) = req.complexity.as_deref()
    && !matches!(complexity.trim().to_ascii_lowercase().as_str(), "starter" | "advanced")
  {
    return Err((-32602, "complexity must be 'starter' or 'advanced'".to_string()));
  }

  check_workspace_membership(&state.workspace_service, auth.user_id, req.workspace_id).await?;
  state
    .permission_service
    .assert_template_catalog_read(auth.user_id, req.workspace_id)
    .await
    .map_err(|_| {
      (
        -32003,
        "Permission denied: template catalog read access required".to_string(),
      )
    })?;

  let svc = phase5_service(state)?;
  let output = svc
    .diagram_template_list(
      auth.user_id,
      req.workspace_id,
      DiagramTemplateListFilter {
        format: req.format,
        diagram_type: req.diagram_type,
        category: req.category,
        complexity: req.complexity,
        locale: req.locale,
      },
    )
    .await
    .map_err(map_phase5_error)?;

  let payload = serde_json::to_value(&output).map_err(|_| {
    (
      -32002,
      "diagram_template_list response could not be serialized".to_string(),
    )
  })?;
  Ok(mcp_json_response(payload))
}

// ─── diagram_template_get ─────────────────────────────────────────────────────

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DiagramTemplateGetRequest {
  workspace_id: Uuid,
  revision_id: Uuid,
  template_id: String,
  #[serde(default)]
  locale: Option<String>,
  #[serde(default)]
  include_preview_svg: bool,
}

#[tracing::instrument(skip_all)]
pub(super) async fn template_get(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "read:workspaces")?;
  let req: DiagramTemplateGetRequest = serde_json::from_value(params.clone())
    .map_err(|err| (-32602, format!("Invalid diagram_template_get arguments: {err}")))?;
  let template_id = req.template_id.trim().to_string();
  if template_id.is_empty() || template_id.len() > 128 {
    return Err((-32602, "template_id must contain 1 to 128 characters".to_string()));
  }

  check_workspace_membership(&state.workspace_service, auth.user_id, req.workspace_id).await?;
  state
    .permission_service
    .assert_template_catalog_read(auth.user_id, req.workspace_id)
    .await
    .map_err(|_| {
      (
        -32003,
        "Permission denied: template catalog read access required".to_string(),
      )
    })?;

  let svc = phase5_service(state)?;
  let output = svc
    .diagram_template_get(
      auth.user_id,
      req.workspace_id,
      DiagramTemplateGetInput {
        revision_id: req.revision_id,
        template_id,
        locale: req.locale,
        include_preview_svg: req.include_preview_svg,
      },
    )
    .await
    .map_err(map_phase5_error)?;

  let payload = serde_json::to_value(&output).map_err(|_| {
    (
      -32002,
      "diagram_template_get response could not be serialized".to_string(),
    )
  })?;
  Ok(mcp_json_response(payload))
}
