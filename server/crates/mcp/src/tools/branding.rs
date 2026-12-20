// SPDX-License-Identifier: AGPL-3.0-or-later
//! MCP Phase 6 workspace branding, theme catalog, document branding, and PDF
//! export settings tool handlers (`MCP-FC-23`).
//!
//! Tools implemented:
//! - `workspace_branding_get`       (`read:workspaces`, `WorkspaceAction::SettingsRead`)
//! - `workspace_theme_catalog_list` (`read:workspaces`, `WorkspaceAction::SettingsRead`)
//! - `document_branding_get`        (`read:workspaces`, `WorkspaceAction::SettingsRead`)
//! - `document_branding_update`     (`write:workspaces`, `WorkspaceAction::SettingsUpdate`, required `idempotency_key`)
//! - `pdf_export_settings_get`      (`read:workspaces`, `WorkspaceAction::SettingsRead`)
//! - `pdf_export_settings_update`   (`write:workspaces`, `WorkspaceAction::SettingsUpdate`, required `idempotency_key`)

use myoxus_application::mcp::phase6_ops::{DocumentBrandingUpdateInput, PdfExportSettingsUpdateInput};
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

fn normalize_hex_color(raw: &str, field: &str) -> Result<String, HandlerError> {
  let trimmed = raw.trim();
  if trimmed.len() != 7 || !trimmed.starts_with('#') || !trimmed[1..].chars().all(|c| c.is_ascii_hexdigit()) {
    return Err((
      -32602,
      format!("{field} must be a 7-character hex literal like #RRGGBB"),
    ));
  }
  Ok(trimmed.to_ascii_lowercase())
}

// ─── workspace_branding_get ──────────────────────────────────────────────────

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkspaceIdRequest {
  workspace_id: Uuid,
}

#[tracing::instrument(skip_all)]
pub(super) async fn workspace_branding_get(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "read:workspaces")?;
  let req: WorkspaceIdRequest = serde_json::from_value(params.clone())
    .map_err(|err| (-32602, format!("Invalid workspace_branding_get arguments: {err}")))?;

  check_workspace_membership(&state.workspace_service, auth.user_id, req.workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, req.workspace_id, WorkspaceAction::SettingsRead).await?;

  let svc = phase6_ops_service(state)?;
  let output = svc
    .workspace_branding_get(auth.user_id, req.workspace_id)
    .await
    .map_err(map_phase6_ops_error)?;
  let payload = serde_json::to_value(&output).map_err(|_| {
    (
      -32002,
      "workspace_branding_get response could not be serialized".to_string(),
    )
  })?;
  Ok(mcp_json_response(payload))
}

// ─── workspace_theme_catalog_list ────────────────────────────────────────────

#[tracing::instrument(skip_all)]
pub(super) async fn workspace_theme_catalog_list(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "read:workspaces")?;
  let req: WorkspaceIdRequest = serde_json::from_value(params.clone())
    .map_err(|err| (-32602, format!("Invalid workspace_theme_catalog_list arguments: {err}")))?;

  check_workspace_membership(&state.workspace_service, auth.user_id, req.workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, req.workspace_id, WorkspaceAction::SettingsRead).await?;

  let svc = phase6_ops_service(state)?;
  let output = svc
    .workspace_theme_catalog_list(auth.user_id, req.workspace_id)
    .await
    .map_err(map_phase6_ops_error)?;
  let payload = serde_json::to_value(&output).map_err(|_| {
    (
      -32002,
      "workspace_theme_catalog_list response could not be serialized".to_string(),
    )
  })?;
  Ok(mcp_json_response(payload))
}

// ─── document_branding_get ───────────────────────────────────────────────────

#[tracing::instrument(skip_all)]
pub(super) async fn document_branding_get(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "read:workspaces")?;
  let req: WorkspaceIdRequest = serde_json::from_value(params.clone())
    .map_err(|err| (-32602, format!("Invalid document_branding_get arguments: {err}")))?;

  check_workspace_membership(&state.workspace_service, auth.user_id, req.workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, req.workspace_id, WorkspaceAction::SettingsRead).await?;

  let svc = phase6_ops_service(state)?;
  let output = svc
    .document_branding_get(auth.user_id, req.workspace_id)
    .await
    .map_err(map_phase6_ops_error)?;
  let payload = serde_json::to_value(&output).map_err(|_| {
    (
      -32002,
      "document_branding_get response could not be serialized".to_string(),
    )
  })?;
  Ok(mcp_json_response(payload))
}

// ─── document_branding_update ────────────────────────────────────────────────

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct DocumentBrandingUpdateRequest {
  workspace_id: Uuid,
  #[serde(default)]
  footer_text: Option<String>,
  #[serde(default)]
  clear_footer_text: bool,
  #[serde(default)]
  color_policy: Option<String>,
  #[serde(default)]
  palette_key: Option<String>,
  #[serde(default)]
  primary_color: Option<String>,
  #[serde(default)]
  accent_color: Option<String>,
  #[serde(default)]
  clear_colors: bool,
  #[serde(rename = "idempotency_key")]
  _idempotency_key: String,
}

#[tracing::instrument(skip_all)]
pub(super) async fn document_branding_update(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "write:workspaces")?;
  let req: DocumentBrandingUpdateRequest = serde_json::from_value(params.clone())
    .map_err(|err| (-32602, format!("Invalid document_branding_update arguments: {err}")))?;

  if req.footer_text.is_some() && req.clear_footer_text {
    return Err((
      -32602,
      "footer_text and clear_footer_text cannot be supplied together".to_string(),
    ));
  }
  let has_custom_colors = req.primary_color.is_some() || req.accent_color.is_some() || req.clear_colors;
  let has_policy = req.color_policy.is_some() || req.palette_key.is_some();
  if has_custom_colors && has_policy {
    return Err((
      -32602,
      "color_policy/palette_key and custom primary_color/accent_color/clear_colors cannot be supplied together"
        .to_string(),
    ));
  }
  if req.clear_colors && (req.primary_color.is_some() || req.accent_color.is_some()) {
    return Err((
      -32602,
      "clear_colors cannot be combined with primary_color or accent_color".to_string(),
    ));
  }
  if req.primary_color.is_some() != req.accent_color.is_some() {
    return Err((
      -32602,
      "document branding colors must provide both primary_color and accent_color or set clear_colors=true".to_string(),
    ));
  }

  let footer_text = if req.clear_footer_text {
    Some(None)
  } else if let Some(text) = req.footer_text {
    let trimmed = text.trim().to_string();
    if trimmed.len() > 1024 {
      return Err((-32602, "footer_text must be at most 1024 characters".to_string()));
    }
    Some(if trimmed.is_empty() { None } else { Some(trimmed) })
  } else {
    None
  };

  let (color_policy, palette_key) = match (req.color_policy, req.palette_key) {
    (None, None) => (None, None),
    (Some(policy), palette) => {
      let policy = policy.trim().to_ascii_lowercase();
      if !matches!(policy.as_str(), "theme_palette" | "plain") {
        return Err((-32602, "color_policy must be 'theme_palette' or 'plain'".to_string()));
      }
      let palette_key = match palette {
        Some(key) => {
          let trimmed = key.trim().to_string();
          if trimmed.is_empty() {
            return Err((-32602, "palette_key must not be empty".to_string()));
          }
          trimmed
        }
        None if policy == "plain" => "plain".to_string(),
        None => {
          return Err((
            -32602,
            "palette_key is required when color_policy is 'theme_palette'".to_string(),
          ));
        }
      };
      (Some(policy), Some(palette_key))
    }
    (None, Some(_)) => {
      return Err((
        -32602,
        "color_policy must be provided alongside palette_key".to_string(),
      ));
    }
  };

  let primary_color = req
    .primary_color
    .as_deref()
    .map(|v| normalize_hex_color(v, "primary_color"))
    .transpose()?;
  let accent_color = req
    .accent_color
    .as_deref()
    .map(|v| normalize_hex_color(v, "accent_color"))
    .transpose()?;

  if footer_text.is_none() && color_policy.is_none() && primary_color.is_none() && !req.clear_colors {
    return Err((
      -32602,
      "At least one document branding field must be supplied".to_string(),
    ));
  }

  // Live ACL BEFORE idempotency admission/replay.
  check_workspace_membership(&state.workspace_service, auth.user_id, req.workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, req.workspace_id, WorkspaceAction::SettingsUpdate).await?;

  let semantic = json!({
    "workspace_id": req.workspace_id,
    "footer_text": footer_text,
    "color_policy": color_policy,
    "palette_key": palette_key,
    "primary_color": primary_color,
    "accent_color": accent_color,
    "clear_colors": req.clear_colors,
  });
  let guard =
    match begin_mcp_idempotency_with_payload("document_branding_update", params, Some(&semantic), auth, state).await? {
      Ok(guard) => guard,
      Err(response) => return Ok(response),
    };

  let svc = phase6_ops_service(state)?;
  let input = DocumentBrandingUpdateInput {
    footer_text,
    color_policy,
    palette_key,
    primary_color,
    accent_color,
    clear_colors: req.clear_colors,
  };
  let outcome = async {
    let updated = svc
      .document_branding_update(auth.user_id, auth.key_id, req.workspace_id, input)
      .await
      .map_err(map_phase6_ops_error)?;
    let payload = serde_json::to_value(&updated).map_err(|_| {
      (
        -32002,
        "document_branding_update response could not be serialized".to_string(),
      )
    })?;
    Ok(mcp_json_response(payload))
  }
  .await;

  finish_or_abort_mcp_write(guard, state, auth, outcome).await
}

// ─── pdf_export_settings_get ─────────────────────────────────────────────────

#[tracing::instrument(skip_all)]
pub(super) async fn pdf_export_settings_get(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "read:workspaces")?;
  let req: WorkspaceIdRequest = serde_json::from_value(params.clone())
    .map_err(|err| (-32602, format!("Invalid pdf_export_settings_get arguments: {err}")))?;

  check_workspace_membership(&state.workspace_service, auth.user_id, req.workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, req.workspace_id, WorkspaceAction::SettingsRead).await?;

  let svc = phase6_ops_service(state)?;
  let output = svc
    .pdf_export_settings_get(auth.user_id, req.workspace_id)
    .await
    .map_err(map_phase6_ops_error)?;
  let payload = serde_json::to_value(&output).map_err(|_| {
    (
      -32002,
      "pdf_export_settings_get response could not be serialized".to_string(),
    )
  })?;
  Ok(mcp_json_response(payload))
}

// ─── pdf_export_settings_update ──────────────────────────────────────────────

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct PdfExportSettingsUpdateRequest {
  workspace_id: Uuid,
  #[serde(default)]
  default_template_id: Option<Uuid>,
  #[serde(default)]
  paper_size: Option<String>,
  #[serde(default)]
  locale: Option<String>,
  #[serde(default)]
  color_profile: Option<String>,
  #[serde(default)]
  image_quality: Option<String>,
  #[serde(default)]
  ligatures_enabled: Option<bool>,
  #[serde(rename = "idempotency_key")]
  _idempotency_key: String,
}

#[tracing::instrument(skip_all)]
pub(super) async fn pdf_export_settings_update(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "write:workspaces")?;
  let req: PdfExportSettingsUpdateRequest = serde_json::from_value(params.clone())
    .map_err(|err| (-32602, format!("Invalid pdf_export_settings_update arguments: {err}")))?;

  let paper_size = match req.paper_size {
    None => None,
    Some(v) => {
      let trimmed = v.trim().to_string();
      if !matches!(trimmed.as_str(), "A4" | "Letter" | "A3" | "A5") {
        return Err((-32602, "paper_size must be one of A4|Letter|A3|A5".to_string()));
      }
      Some(trimmed)
    }
  };
  let locale = match req.locale {
    None => None,
    Some(v) => {
      let trimmed = v.trim().to_string();
      if trimmed.is_empty() || trimmed.len() > 64 {
        return Err((-32602, "locale must be between 1 and 64 characters".to_string()));
      }
      Some(trimmed)
    }
  };
  let color_profile = match req.color_profile {
    None => None,
    Some(v) => {
      let trimmed = v.trim().to_string();
      if !matches!(trimmed.as_str(), "sRGB" | "CMYK_FOGRA39" | "CMYK_SWOP") {
        return Err((
          -32602,
          "color_profile must be one of sRGB|CMYK_FOGRA39|CMYK_SWOP".to_string(),
        ));
      }
      Some(trimmed)
    }
  };
  let image_quality = match req.image_quality {
    None => None,
    Some(v) => {
      let trimmed = v.trim().to_string();
      if !matches!(trimmed.as_str(), "low" | "med" | "high" | "lossless") {
        return Err((-32602, "image_quality must be one of low|med|high|lossless".to_string()));
      }
      Some(trimmed)
    }
  };

  if req.default_template_id.is_none()
    && paper_size.is_none()
    && locale.is_none()
    && color_profile.is_none()
    && image_quality.is_none()
    && req.ligatures_enabled.is_none()
  {
    return Err((
      -32602,
      "At least one PDF export setting field must be supplied".to_string(),
    ));
  }

  // Live ACL BEFORE idempotency admission/replay.
  check_workspace_membership(&state.workspace_service, auth.user_id, req.workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, req.workspace_id, WorkspaceAction::SettingsUpdate).await?;

  let semantic = json!({
    "workspace_id": req.workspace_id,
    "default_template_id": req.default_template_id,
    "paper_size": paper_size,
    "locale": locale,
    "color_profile": color_profile,
    "image_quality": image_quality,
    "ligatures_enabled": req.ligatures_enabled,
  });
  let guard =
    match begin_mcp_idempotency_with_payload("pdf_export_settings_update", params, Some(&semantic), auth, state).await?
    {
      Ok(guard) => guard,
      Err(response) => return Ok(response),
    };

  let svc = phase6_ops_service(state)?;
  let input = PdfExportSettingsUpdateInput {
    default_template_id: req.default_template_id,
    paper_size,
    locale,
    color_profile,
    image_quality,
    ligatures_enabled: req.ligatures_enabled,
  };
  let outcome = async {
    let updated = svc
      .pdf_export_settings_update(auth.user_id, auth.key_id, req.workspace_id, input)
      .await
      .map_err(map_phase6_ops_error)?;
    let payload = serde_json::to_value(&updated).map_err(|_| {
      (
        -32002,
        "pdf_export_settings_update response could not be serialized".to_string(),
      )
    })?;
    Ok(mcp_json_response(payload))
  }
  .await;

  finish_or_abort_mcp_write(guard, state, auth, outcome).await
}
