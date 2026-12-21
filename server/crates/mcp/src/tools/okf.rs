// SPDX-License-Identifier: AGPL-3.0-or-later
//! Thin MCP adapters for full OKF v0.3 workflows (`MCP-FC-16`) plus compact
//! dual-projection text summaries for payload-heavy Phase 4 tools:
//! - `okf_bundle_validate`
//! - `okf_bundle_export`
//! - `okf_bundle_import`
//! - `okf_log_read`
//! - `okf_verification_record`

use chrono::{DateTime, NaiveDate, Utc};
use myoxus_application::mcp::phase4::{
  McpOkfBundleExportRequest, McpOkfBundleImportRequest, McpOkfBundleValidateRequest, McpOkfLogReadRequest,
  McpOkfVerificationRecordRequest, validate_okf_verification_input,
};
use myoxus_application::workspace_export::ExportScope;
use myoxus_domain::permission::{DocAction, WorkspaceAction};
use myoxus_domain::workspace_import::WorkspaceImportPlacementMode;
use serde_json::{Value, json};

use crate::auth::McpAuthContext;

use super::McpToolState;
use super::pages::{map_phase4_error, phase4_services};
use super::shared::{
  assert_doc_permission, assert_workspace_permission, begin_mcp_idempotency_with_payload, check_workspace_membership,
  finish_or_abort_mcp_write, mcp_json_response, parse_optional_string, parse_uuid, require_mcp_scope, required_string,
  resolve_doc_in_workspace, resolve_external_document_for_mcp, with_internal_document_identity,
};

fn parse_scope(params: &Value) -> Result<ExportScope, (i32, String)> {
  match parse_optional_string(params, "folder_id")? {
    Some(folder_id) => {
      if folder_id.len() > 256 {
        return Err((-32602, "folder_id exceeds 256 characters".to_string()));
      }
      Ok(ExportScope::Folder { folder_id })
    }
    None => Ok(ExportScope::Workspace),
  }
}

fn parse_bool_default(params: &Value, key: &str, default: bool) -> Result<bool, (i32, String)> {
  match params.get(key) {
    None | Some(Value::Null) => Ok(default),
    Some(Value::Bool(flag)) => Ok(*flag),
    Some(_) => Err((-32602, format!("{key} must be a boolean"))),
  }
}

#[tracing::instrument(skip_all)]
pub(super) async fn bundle_validate(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  require_mcp_scope(auth, "read:docs")?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let scope = parse_scope(params)?;
  let include_log = parse_bool_default(params, "include_log", false)?;
  let include_lifecycle_fallback = parse_bool_default(params, "include_lifecycle_fallback", true)?;
  let reference_date = match parse_optional_string(params, "reference_date")? {
    Some(raw) => NaiveDate::parse_from_str(&raw, "%Y-%m-%d")
      .map_err(|_| (-32602, "reference_date must use YYYY-MM-DD format".to_string()))?,
    None => Utc::now().date_naive(),
  };

  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::Read).await?;

  let result = phase4_services(state)?
    .okf_bundle_validate(McpOkfBundleValidateRequest {
      user_id: auth.user_id,
      workspace_id,
      scope,
      include_log,
      include_lifecycle_fallback,
      reference_date,
    })
    .await
    .map_err(map_phase4_error)?;

  let payload =
    serde_json::to_value(&result).map_err(|_| (-32002, "okf_bundle_validate serialization failed".to_string()))?;
  Ok(mcp_json_response(payload))
}

#[tracing::instrument(skip_all)]
pub(super) async fn bundle_export(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  require_mcp_scope(auth, "read:docs")?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let scope = parse_scope(params)?;
  let include_log = parse_bool_default(params, "include_log", false)?;
  let include_lifecycle_fallback = parse_bool_default(params, "include_lifecycle_fallback", true)?;
  let license = parse_optional_string(params, "license")?;
  let description = parse_optional_string(params, "description")?;
  let inline_base64 = parse_bool_default(params, "inline_base64", false)?;

  if let Some(lic) = license.as_deref()
    && lic.chars().count() > 256
  {
    return Err((-32602, "license exceeds 256 characters".to_string()));
  }
  if let Some(desc) = description.as_deref()
    && desc.chars().count() > 1000
  {
    return Err((-32602, "description exceeds 1000 characters".to_string()));
  }

  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::Read).await?;

  let exported = phase4_services(state)?
    .okf_bundle_export(McpOkfBundleExportRequest {
      user_id: auth.user_id,
      workspace_id,
      scope,
      include_log,
      include_lifecycle_fallback,
      license,
      description,
      inline_base64,
      max_inline_bytes: state.document_export_max_bytes,
    })
    .await
    .map_err(map_phase4_error)?;

  let download_url = format!(
    "{}{}",
    state.server_origin.trim_end_matches('/'),
    exported.download_path
  );

  Ok(mcp_json_response(json!({
    "workspaceId": exported.workspace_id,
    "scope": exported.scope,
    "filename": exported.filename,
    "mimeType": exported.mime_type,
    "sizeBytes": exported.size_bytes,
    "sha256": exported.sha256,
    "documentCount": exported.document_count,
    "overviewCount": exported.overview_count,
    "folderCount": exported.folder_count,
    "assetCount": exported.asset_count,
    "includeLog": exported.include_log,
    "validation": exported.validation,
    "downloadPath": exported.download_path,
    "downloadUrl": download_url,
    "downloadMethod": exported.download_method,
    "downloadRequestBody": exported.download_request_body,
    "authentication": "session_or_api_key",
    "apiKeyScope": "read:docs",
    "dataBase64": exported.data_base64,
    "inlineBase64Omitted": exported.inline_base64_omitted,
  })))
}

#[tracing::instrument(skip_all)]
pub(super) async fn bundle_import(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  require_mcp_scope(auth, "write:docs")?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let blob_key = required_string(params, "blob_key")?;
  let dry_run = parse_bool_default(params, "dry_run", true)?;
  let target_folder_id = parse_optional_string(params, "target_folder_id")?;
  if let Some(fid) = target_folder_id.as_deref()
    && fid.len() > 256
  {
    return Err((-32602, "target_folder_id exceeds 256 characters".to_string()));
  }
  let placement_mode = match params.get("placement_mode") {
    None | Some(Value::Null) => WorkspaceImportPlacementMode::NewSubfolder,
    Some(Value::String(raw)) => match raw.as_str() {
      "new_subfolder" => WorkspaceImportPlacementMode::NewSubfolder,
      "direct" => WorkspaceImportPlacementMode::Direct,
      _ => {
        return Err((-32602, "placement_mode must be new_subfolder or direct".to_string()));
      }
    },
    Some(_) => return Err((-32602, "placement_mode must be a string".to_string())),
  };

  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::CreateDoc).await?;
  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::BlobsRead).await?;
  if placement_mode == WorkspaceImportPlacementMode::NewSubfolder || target_folder_id.is_some() {
    assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::OrganizeUpdate).await?;
  }

  let semantic = json!({
    "workspace_id": workspace_id,
    "blob_key": blob_key,
    "dry_run": dry_run,
    "target_folder_id": target_folder_id,
    "placement_mode": placement_mode.as_str(),
  });

  let guard =
    match begin_mcp_idempotency_with_payload("okf_bundle_import", params, Some(&semantic), auth, state).await? {
      Ok(guard) => guard,
      Err(response) => return Ok(response),
    };

  let services = phase4_services(state)?;
  let outcome = async {
    let result = services
      .okf_bundle_import(McpOkfBundleImportRequest {
        user_id: auth.user_id,
        workspace_id,
        blob_key,
        dry_run,
        target_folder_id,
        placement_mode,
      })
      .await
      .map_err(map_phase4_error)?;
    let payload =
      serde_json::to_value(&result).map_err(|_| (-32002, "okf_bundle_import serialization failed".to_string()))?;
    Ok(mcp_json_response(payload))
  }
  .await;

  finish_or_abort_mcp_write(guard, state, auth, outcome).await
}

#[tracing::instrument(skip_all)]
pub(super) async fn log_read(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  require_mcp_scope(auth, "read:docs")?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let scope = parse_scope(params)?;
  let include_lifecycle_fallback = parse_bool_default(params, "include_lifecycle_fallback", true)?;
  let limit = match params.get("limit") {
    None | Some(Value::Null) => 100_usize,
    Some(value) => value
      .as_u64()
      .filter(|v| (1..=500).contains(v))
      .map(|v| v as usize)
      .ok_or_else(|| (-32602, "limit must be an integer between 1 and 500".to_string()))?,
  };

  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::Read).await?;

  let result = phase4_services(state)?
    .okf_log_read(McpOkfLogReadRequest {
      user_id: auth.user_id,
      workspace_id,
      scope,
      include_lifecycle_fallback,
      limit,
    })
    .await
    .map_err(map_phase4_error)?;

  let payload = serde_json::to_value(&result).map_err(|_| (-32002, "okf_log_read serialization failed".to_string()))?;
  if serde_json::to_vec(&payload)
    .map_err(|_| (-32002, "okf_log_read serialization failed".to_string()))?
    .len()
    > state.document_export_max_bytes
  {
    return Err((
      -32009,
      "RESULT_TOO_LARGE: okf_log_read output exceeds configured bound; use a smaller limit".to_string(),
    ));
  }
  Ok(mcp_json_response(payload))
}

#[tracing::instrument(skip_all)]
pub(super) async fn verification_record(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  require_mcp_scope(auth, "write:docs")?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let external_id = required_string(params, "external_id")?;
  let verified_at_param = parse_optional_string(params, "verified_at")?;
  let verified_by_param = parse_optional_string(params, "verified_by")?;
  let method = required_string(params, "method")?;
  let evidence = parse_optional_string(params, "evidence")?;
  let next_review_at = match parse_optional_string(params, "next_review_at")? {
    Some(raw) => Some(
      DateTime::parse_from_rfc3339(&raw)
        .map(|dt| dt.with_timezone(&Utc))
        .map_err(|_| (-32602, "next_review_at must be a valid RFC 3339 date-time".to_string()))?,
    ),
    None => None,
  };

  // Validate syntax before checking idempotency so invalid payloads fail immediately
  // without consuming a key. Preserve raw optional `verified_at_param` inside the
  // semantic hash so retries with omitted `verified_at` replay deterministically.
  let attestation = validate_okf_verification_input(
    verified_at_param.as_deref(),
    verified_by_param.as_deref(),
    auth.user_id,
    &method,
    evidence.as_deref(),
  )
  .map_err(map_phase4_error)?;

  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  let resolved = resolve_external_document_for_mcp(&state.doc_service, workspace_id, &external_id).await?;
  let doc_id = resolved.internal_id;
  resolve_doc_in_workspace(&state.doc_service, workspace_id, doc_id).await?;
  assert_doc_permission(state, auth.user_id, workspace_id, doc_id, DocAction::PropertiesUpdate).await?;

  let semantic = json!({
    "workspace_id": workspace_id,
    "external_id": resolved.external_id,
    "verified_at": verified_at_param,
    "verified_by": verified_by_param,
    "method": method,
    "evidence": evidence,
    "next_review_at": next_review_at,
  });

  let guard =
    match begin_mcp_idempotency_with_payload("okf_verification_record", params, Some(&semantic), auth, state).await? {
      Ok(guard) => guard,
      Err(response) => return Ok(response),
    };

  let services = phase4_services(state)?;
  let outcome = async {
    let result = services
      .okf_verification_record(McpOkfVerificationRecordRequest {
        user_id: auth.user_id,
        workspace_id,
        doc_id,
        attestation,
        next_review_at,
      })
      .await
      .map_err(map_phase4_error)?;
    let payload = serde_json::to_value(&result)
      .map_err(|_| (-32002, "okf_verification_record serialization failed".to_string()))?;
    Ok(with_internal_document_identity(mcp_json_response(payload), doc_id))
  }
  .await;

  finish_or_abort_mcp_write(guard, state, auth, outcome).await
}

/// Concise human-readable text summaries for payload-heavy Phase 4 dual-projection tools
/// (`document_metadata_catalog_get`, `document_metadata_index_query`, `okf_bundle_validate`).
pub(super) fn summary(tool_name: &str, value: &Value) -> String {
  match tool_name {
    "document_metadata_catalog_get" => {
      let types = value
        .get("documentTypes")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
      let schemas = value
        .get("statusSchemas")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
      let statuses = value
        .get("statusValues")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
      let transitions = value
        .get("statusTransitions")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
      let fields = value
        .get("fieldDefinitions")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
      let values = value
        .get("valueDefinitions")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
      format!(
        "Metadata catalog: {types} document type(s), {schemas} status schema(s) ({statuses} status value(s), {transitions} transition(s)), {fields} field definition(s), {values} taxonomy value(s)."
      )
    }
    "document_metadata_index_query" => {
      let returned = value.get("items").and_then(Value::as_array).map(Vec::len).unwrap_or(0);
      let total = value.get("totalMatched").and_then(Value::as_u64).unwrap_or(0);
      let exhausted = value.get("exhausted").and_then(Value::as_bool).unwrap_or(true);
      let more = if exhausted { "complete" } else { "more pages available" };
      format!("Metadata index query: returned {returned} of {total} matched document(s) ({more}).")
    }
    "okf_bundle_validate" => {
      let title = value.get("scopeTitle").and_then(Value::as_str).unwrap_or("Workspace");
      let status = value
        .get("conformanceStatus")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
      let errors = value
        .pointer("/validation/errorCount")
        .and_then(Value::as_u64)
        .unwrap_or(0);
      let warnings = value
        .pointer("/validation/warningCount")
        .and_then(Value::as_u64)
        .unwrap_or(0);
      let concepts = value
        .pointer("/conceptInventory/totalConcepts")
        .and_then(Value::as_u64)
        .unwrap_or(0);
      let stale = value
        .pointer("/conceptInventory/staleCount")
        .and_then(Value::as_u64)
        .unwrap_or(0);
      let deprecated = value
        .pointer("/conceptInventory/deprecatedCount")
        .and_then(Value::as_u64)
        .unwrap_or(0);
      let unverified = value
        .pointer("/conceptInventory/unverifiedCount")
        .and_then(Value::as_u64)
        .unwrap_or(0);
      format!(
        "OKF v0.3 validation for '{title}': {status} ({errors} error(s), {warnings} warning(s)); {concepts} concept(s) ({stale} stale, {deprecated} deprecated, {unverified} unverified)."
      )
    }
    _ => format!("{tool_name} completed"),
  }
}
