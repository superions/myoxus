// SPDX-License-Identifier: AGPL-3.0-or-later
//! MCP Phase 5 Office Hub, blob text extraction, PDF history/cancel & workspace
//! bundle export handlers (`MCP-FC-19`).
//!
//! Tools implemented:
//! - `document_import_office`  (`write:docs`, `WorkspaceAction::CreateDoc` + `BlobsRead`, required `idempotency_key`)
//! - `document_export_office`  (`read:docs`, `DocAction::Read`)
//! - `blob_extract_text`       (`read:docs`, `WorkspaceAction::BlobsRead`)
//! - `pdf_export_history_list` (`read:docs`, `DocAction::Read`)
//! - `pdf_export_cancel`       (`read:docs`, job requester or active admin, required `idempotency_key`)
//! - `workspace_export_bundle` (`read:docs`, `WorkspaceAction::Read`)

use myoxus_application::mcp::phase5::{
  BlobExtractTextInput, OfficeExportKind, OfficeImportInput, SelectionPageFormat, WorkspaceBundleFormat,
  WorkspaceExportBundleInput,
};
use myoxus_application::organizer::{CreateOrganizerLink, OrganizerLinkType};
use myoxus_domain::permission::{DocAction, WorkspaceAction};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::auth::McpAuthContext;

use super::doc_governance::{HandlerError, map_phase5_error, phase5_service};
use super::{
  McpToolState, assert_doc_permission, assert_workspace_permission, begin_mcp_idempotency_with_payload,
  check_workspace_membership, finish_or_abort_mcp_write, folder, map_workspace_content_link_error, mcp_json_response,
  mcp_result_string, require_mcp_scope, resolve_doc_in_workspace, resolve_external_document_for_mcp,
  with_internal_document_identity, workspace_content_link_service,
};

// ─── document_import_office ───────────────────────────────────────────────────

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DocumentImportOfficeRequest {
  workspace_id: Uuid,
  blob_key: String,
  #[serde(rename = "idempotency_key")]
  _idempotency_key: String,
  #[serde(default)]
  filename: Option<String>,
  #[serde(default)]
  title: Option<String>,
  #[serde(default)]
  password: Option<String>,
  #[serde(default)]
  folder_id: Option<String>,
  #[serde(default)]
  folder_path: Option<Vec<String>>,
}

#[tracing::instrument(skip_all)]
pub(super) async fn document_import_office(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "write:docs")?;
  let mut req: DocumentImportOfficeRequest = serde_json::from_value(params.clone())
    .map_err(|err| (-32602, format!("Invalid document_import_office arguments: {err}")))?;
  let blob_key = req.blob_key.trim().to_string();
  if blob_key.is_empty() {
    return Err((-32602, "blob_key must not be empty".to_string()));
  }
  if let Some(pw) = &req.password
    && pw.len() > 1024
  {
    return Err((-32602, "password exceeds maximum allowed length".to_string()));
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

  // Never serialize raw password into the replay semantic JSON; bind only a
  // digest of the password (when supplied) so retries remain deterministic
  // without retaining plaintext secrets in the idempotency payload.
  let password_digest = req
    .password
    .as_deref()
    .map(|pw| hex::encode(Sha256::digest(pw.as_bytes())));
  let semantic = json!({
    "workspace_id": req.workspace_id,
    "blob_key": blob_key,
    "filename": req.filename,
    "title": req.title,
    "password_sha256": password_digest,
    "folder_id": req.folder_id,
    "folder_path": req.folder_path,
  });

  let guard =
    match begin_mcp_idempotency_with_payload("document_import_office", params, Some(&semantic), auth, state).await? {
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
  let password = req.password.take().map(zeroize::Zeroizing::new);
  let input = OfficeImportInput {
    blob_key,
    filename: req.filename.and_then(|f| {
      let t = f.trim();
      (!t.is_empty()).then(|| t.to_string())
    }),
    title: req.title.and_then(|t| {
      let trimmed = t.trim();
      (!trimmed.is_empty()).then(|| trimmed.to_string())
    }),
    password,
  };

  let outcome = async {
    let imported = svc
      .document_import_office(auth.user_id, req.workspace_id, input)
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
            target_id: imported.external_id.clone(),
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
        "externalId": imported.external_id,
        "title": imported.title,
        "format": imported.format,
        "warnings": imported.warnings,
        "bestEffort": imported.best_effort,
        "folderId": placed_folder_id,
        "folderEntryId": folder_entry_id,
      })),
      imported.doc_id,
    ))
  }
  .await;

  finish_or_abort_mcp_write(guard, state, auth, outcome).await
}

// ─── document_export_office ───────────────────────────────────────────────────

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DocumentExportOfficeRequest {
  workspace_id: Uuid,
  external_id: String,
  format: OfficeExportKind,
  #[serde(default)]
  inline_base64: bool,
}

#[tracing::instrument(skip_all)]
pub(super) async fn document_export_office(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "read:docs")?;
  let req: DocumentExportOfficeRequest = serde_json::from_value(params.clone())
    .map_err(|err| (-32602, format!("Invalid document_export_office arguments: {err}")))?;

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
  let exported = svc
    .document_export_office(
      auth.user_id,
      req.workspace_id,
      resolved.internal_id,
      &resolved.external_id,
      req.format,
      req.inline_base64,
    )
    .await
    .map_err(map_phase5_error)?;

  let download_url = format!(
    "{}{}",
    state.server_origin.trim_end_matches('/'),
    exported.download_path
  );
  Ok(with_internal_document_identity(
    mcp_json_response(json!({
      "workspaceId": exported.workspace_id,
      "externalId": exported.external_id,
      "format": exported.format,
      "filename": exported.filename,
      "mimeType": exported.mime_type,
      "sizeBytes": exported.size_bytes,
      "sha256": exported.sha256,
      "warnings": exported.warnings,
      "downloadPath": exported.download_path,
      "downloadUrl": download_url,
      "downloadMethod": "POST",
      "authentication": "session_or_api_key",
      "apiKeyScope": "read:docs",
      "dataBase64": exported.data_base64,
      "inlineBase64Omitted": exported.inline_base64_omitted,
    })),
    resolved.internal_id,
  ))
}

// ─── blob_extract_text ────────────────────────────────────────────────────────

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BlobExtractTextRequest {
  workspace_id: Uuid,
  key: String,
  #[serde(default)]
  filename: Option<String>,
  #[serde(default)]
  chunk_offset: Option<usize>,
  #[serde(default)]
  chunk_limit: Option<usize>,
  #[serde(default)]
  max_chars: Option<usize>,
}

#[tracing::instrument(skip_all)]
pub(super) async fn blob_extract_text(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "read:docs")?;
  let req: BlobExtractTextRequest = serde_json::from_value(params.clone())
    .map_err(|err| (-32602, format!("Invalid blob_extract_text arguments: {err}")))?;
  let key = req.key.trim().to_string();
  if key.is_empty() {
    return Err((-32602, "key must not be empty".to_string()));
  }
  let chunk_offset = req.chunk_offset.unwrap_or(0);
  let chunk_limit = req.chunk_limit.unwrap_or(20);
  if !(1..=100).contains(&chunk_limit) {
    return Err((-32602, "chunk_limit must be between 1 and 100".to_string()));
  }
  let max_chars = req.max_chars.unwrap_or(32_768);
  if !(256..=262_144).contains(&max_chars) {
    return Err((-32602, "max_chars must be between 256 and 262144".to_string()));
  }

  check_workspace_membership(&state.workspace_service, auth.user_id, req.workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, req.workspace_id, WorkspaceAction::Read).await?;
  assert_workspace_permission(state, auth.user_id, req.workspace_id, WorkspaceAction::BlobsRead).await?;

  let svc = phase5_service(state)?;
  let extracted = svc
    .blob_extract_text(
      auth.user_id,
      req.workspace_id,
      BlobExtractTextInput {
        key,
        filename: req.filename.and_then(|f| {
          let t = f.trim();
          (!t.is_empty()).then(|| t.to_string())
        }),
        chunk_offset,
        chunk_limit,
        max_chars,
      },
    )
    .await
    .map_err(map_phase5_error)?;

  let payload = serde_json::to_value(&extracted)
    .map_err(|_| (-32002, "blob_extract_text response could not be serialized".to_string()))?;
  Ok(mcp_json_response(payload))
}

// ─── pdf_export_history_list ──────────────────────────────────────────────────

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PdfExportHistoryListRequest {
  workspace_id: Uuid,
  external_id: String,
  #[serde(default)]
  limit: Option<usize>,
}

#[tracing::instrument(skip_all)]
pub(super) async fn pdf_export_history_list(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "read:docs")?;
  let req: PdfExportHistoryListRequest = serde_json::from_value(params.clone())
    .map_err(|err| (-32602, format!("Invalid pdf_export_history_list arguments: {err}")))?;
  let limit = req.limit.unwrap_or(20);
  if !(1..=100).contains(&limit) {
    return Err((-32602, "limit must be between 1 and 100".to_string()));
  }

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
  let jobs = svc
    .pdf_export_history_list(
      auth.user_id,
      req.workspace_id,
      resolved.internal_id,
      &resolved.external_id,
      limit,
    )
    .await
    .map_err(map_phase5_error)?;

  Ok(with_internal_document_identity(
    mcp_json_response(json!({
      "workspaceId": req.workspace_id,
      "externalId": resolved.external_id,
      "jobs": jobs,
    })),
    resolved.internal_id,
  ))
}

// ─── pdf_export_cancel ────────────────────────────────────────────────────────

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct PdfExportCancelRequest {
  job_id: Uuid,
  #[serde(rename = "idempotency_key")]
  _idempotency_key: String,
}

#[tracing::instrument(skip_all)]
pub(super) async fn pdf_export_cancel(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "read:docs")?;
  let req: PdfExportCancelRequest = serde_json::from_value(params.clone())
    .map_err(|err| (-32602, format!("Invalid pdf_export_cancel arguments: {err}")))?;

  let semantic = json!({ "job_id": req.job_id });
  let guard =
    match begin_mcp_idempotency_with_payload("pdf_export_cancel", params, Some(&semantic), auth, state).await? {
      Ok(guard) => guard,
      Err(response) => {
        if let Some(ws_id) = mcp_result_string(&response, "workspaceId").and_then(|v| Uuid::parse_str(&v).ok()) {
          let is_active_admin = match &state.users {
            Some(users) => matches!(
              users.auth.get_user_by_id(auth.user_id).await,
              Ok(Some(u)) if u.is_admin && !u.disabled
            ),
            None => false,
          };
          if !is_active_admin {
            check_workspace_membership(&state.workspace_service, auth.user_id, ws_id).await?;
            assert_workspace_permission(state, auth.user_id, ws_id, WorkspaceAction::Read).await?;
          }
        }
        return Ok(response);
      }
    };

  let svc = phase5_service(state)?;
  let outcome = async {
    let cancelled = svc
      .pdf_export_cancel(auth.user_id, auth.key_id, req.job_id)
      .await
      .map_err(map_phase5_error)?;
    let payload = serde_json::to_value(&cancelled)
      .map_err(|_| (-32002, "pdf_export_cancel response could not be serialized".to_string()))?;
    Ok(mcp_json_response(payload))
  }
  .await;

  finish_or_abort_mcp_write(guard, state, auth, outcome).await
}

// ─── workspace_export_bundle ──────────────────────────────────────────────────

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkspaceExportBundleRequest {
  workspace_id: Uuid,
  format: WorkspaceBundleFormat,
  #[serde(default)]
  external_ids: Vec<String>,
  #[serde(default)]
  page_format: Option<SelectionPageFormat>,
  #[serde(default)]
  inline_base64: bool,
}

#[tracing::instrument(skip_all)]
pub(super) async fn workspace_export_bundle(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "read:docs")?;
  let req: WorkspaceExportBundleRequest = serde_json::from_value(params.clone())
    .map_err(|err| (-32602, format!("Invalid workspace_export_bundle arguments: {err}")))?;

  match req.format {
    WorkspaceBundleFormat::ObsidianVault => {
      if !req.external_ids.is_empty() {
        return Err((
          -32602,
          "external_ids is only supported when format is 'selection'".to_string(),
        ));
      }
      if req.page_format.is_some() {
        return Err((
          -32602,
          "page_format is only supported when format is 'selection'".to_string(),
        ));
      }
    }
    WorkspaceBundleFormat::Selection => {
      if req.external_ids.is_empty() {
        return Err((
          -32602,
          "external_ids must be a non-empty array when format is 'selection'".to_string(),
        ));
      }
      if req.external_ids.len() > 200 {
        return Err((-32602, "external_ids may contain at most 200 documents".to_string()));
      }
      if req.external_ids.iter().any(|id| id.trim().is_empty()) {
        return Err((-32602, "external_ids must not contain empty document keys".to_string()));
      }
    }
  }

  check_workspace_membership(&state.workspace_service, auth.user_id, req.workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, req.workspace_id, WorkspaceAction::Read).await?;

  let svc = phase5_service(state)?;
  let exported = svc
    .workspace_export_bundle(
      auth.user_id,
      req.workspace_id,
      WorkspaceExportBundleInput {
        format: req.format,
        external_ids: req.external_ids.into_iter().map(|s| s.trim().to_string()).collect(),
        page_format: req.page_format.unwrap_or_default(),
        inline_base64: req.inline_base64,
      },
    )
    .await
    .map_err(map_phase5_error)?;

  let download_url = format!(
    "{}{}",
    state.server_origin.trim_end_matches('/'),
    exported.download_path
  );
  Ok(mcp_json_response(json!({
    "workspaceId": exported.workspace_id,
    "format": exported.format,
    "filename": exported.filename,
    "mimeType": exported.mime_type,
    "sizeBytes": exported.size_bytes,
    "sha256": exported.sha256,
    "warningCount": exported.warning_count,
    "documentCount": exported.document_count,
    "downloadPath": exported.download_path,
    "downloadUrl": download_url,
    "downloadMethod": exported.download_method,
    "downloadBody": exported.download_body,
    "authentication": "session_or_api_key",
    "apiKeyScope": "read:docs",
    "dataBase64": exported.data_base64,
    "inlineBase64Omitted": exported.inline_base64_omitted,
  })))
}
