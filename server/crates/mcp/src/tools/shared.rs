// SPDX-License-Identifier: AGPL-3.0-or-later
//! Shared MCP observability, audit, idempotency, scope, parameter parsing, and authorization helpers.

use std::collections::BTreeMap;
use std::future::Future;
use std::time::Instant;

use base64::Engine;
use serde_json::{Value, json};
use tracing::{info, warn};
use uuid::Uuid;

use myoxus_application::audit::{AuditActor, AuditCategory, AuditEvent, AuditTarget};
use myoxus_application::auth::AuthError;
use myoxus_application::database::{DatabaseDefinitionService, DatabaseServices};
use myoxus_application::doc::{DocService, DocSpaceKind};
use myoxus_application::markdown::{AuthorizedMarkdownDocument, MarkdownReferenceLookup};
use myoxus_application::metrics::MetricsCategory;
use myoxus_application::permission::{AccessController, DocResource, WorkspaceResource};
use myoxus_application::workspace::WorkspaceService;
use myoxus_domain::database::{
  DatabaseCellValueData, DatabaseJsonConflictStrategy, DatabaseJsonImportMode, DatabaseJsonImportOptions,
};
use myoxus_domain::document_graph::DocumentGraphDirection;
use myoxus_domain::document_key::DocumentKey;
use myoxus_domain::ids::DatabaseFieldId;
use myoxus_domain::permission::{DocAction, WorkspaceAction};
use myoxus_domain::repositories::PageRequest;

use crate::auth::McpAuthContext;
use crate::idempotency::{
  BeginOutcome as IdempotencyBeginOutcome, Guard as McpIdempotencyGuard, Requirement as IdempotencyRequirement,
};
use crate::tool_registry::ToolDescriptor;

use super::blobs::sha256_hex;
use super::{DATABASE_READ_SCOPE, DATABASE_WRITE_SCOPE, McpToolState, document};

/// Delegated keys must recheck current status and role before mutation/replay.
pub(super) async fn require_active_global_admin(
  auth: &McpAuthContext,
  service: &myoxus_application::auth::AuthService,
  prefix: &'static str,
) -> Result<(), (i32, String)> {
  match service.get_user_by_id(auth.user_id).await {
    Ok(Some(user)) if user.is_admin && !user.disabled => Ok(()),
    Ok(_) => Err((
      -32003,
      format!("{prefix}_ADMIN_REQUIRED: active global administrator required"),
    )),
    Err(_) => Err((
      -32002,
      format!("{prefix}_ADMIN_CHECK_FAILED: administrator status could not be verified"),
    )),
  }
}

/// Build one bounded, read-authorized reference inventory without loading any
/// document body. Missing and inaccessible targets are deliberately absent.
pub(super) async fn authorized_markdown_references(
  state: &McpToolState,
  user_id: Uuid,
  workspace_id: Uuid,
) -> Result<MarkdownReferenceLookup, (i32, String)> {
  const LIMIT: i64 = 10_001;
  let docs = state
    .doc_service
    .list_workspace_docs(workspace_id, LIMIT, 0)
    .await
    .map_err(|_| (-32002, "MIX_MCP_DOCUMENT_REFERENCE_LOOKUP_FAILED".to_string()))?;
  if docs.len() == LIMIT as usize {
    return Err((-32002, "MIX_MCP_DOCUMENT_REFERENCE_LIMIT_EXCEEDED".to_string()));
  }
  let ids = docs.iter().map(|doc| doc.id).collect::<Vec<_>>();
  let readable = state
    .permission_service
    .readable_doc_ids(user_id, workspace_id, &ids)
    .await
    .map_err(|_| (-32003, "MIX_MCP_DOCUMENT_REFERENCE_LOOKUP_FORBIDDEN".to_string()))?;
  let documents = docs
    .into_iter()
    .filter(|doc| !doc.blocked && readable.contains(&doc.id))
    .map(|doc| AuthorizedMarkdownDocument {
      external_id: doc.external_id,
      title: doc.title,
    });
  let base_url = format!("{}/workspace/{workspace_id}", state.server_origin.trim_end_matches('/'));
  MarkdownReferenceLookup::new(&base_url, documents)
    .map_err(|_| (-32002, "MIX_MCP_DOCUMENT_REFERENCE_LOOKUP_FAILED".to_string()))
}

pub(super) async fn record_tool_observability(
  descriptor: &ToolDescriptor,
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
  started: Instant,
  result: &Result<Value, (i32, String)>,
) {
  let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
  let access = descriptor.access.as_str();
  let replayed = result.as_ref().is_ok_and(crate::idempotency::is_replay);
  let outcome = if replayed {
    "replayed"
  } else if result.is_ok() {
    "success"
  } else {
    "error"
  };
  let target_type = descriptor.target_type;
  let normalized_tool = descriptor.name.as_str();

  state.metrics_service.record(
    MetricsCategory::Mcp,
    "tool_call",
    &[("tool", normalized_tool), ("outcome", outcome), ("access", access)],
  );
  state.metrics_service.record_with(
    MetricsCategory::Mcp,
    "tool_latency_ms_total",
    metric_labels(&[("tool", normalized_tool), ("outcome", outcome), ("access", access)]),
    elapsed_ms,
  );
  state.metrics_service.record(
    MetricsCategory::Mcp,
    "tool_latency_observations",
    &[("tool", normalized_tool), ("outcome", outcome), ("access", access)],
  );
  let lifecycle_operation = match normalized_tool {
    "create_page" | "document_import" => Some("create"),
    "delete_page" => Some("trash"),
    "restore_page" => Some("restore"),
    "doc_patch" if params.get("operation").and_then(Value::as_str) == Some("update_title") => Some("rename"),
    _ => None,
  };
  if let Some(operation) = lifecycle_operation {
    state.metrics_service.record(
      MetricsCategory::Mcp,
      "page_lifecycle_tool_total",
      &[
        ("tool", normalized_tool),
        ("operation", operation),
        ("outcome", outcome),
      ],
    );
  }

  match result {
    Ok(value) => {
      info!(
        tool = normalized_tool,
        outcome,
        access,
        target_type,
        duration_ms = elapsed_ms,
        "MCP tool call completed"
      );
      if access == "write" {
        state.metrics_service.record(
          MetricsCategory::Mcp,
          "write",
          &[
            ("tool", normalized_tool),
            ("target_type", target_type),
            ("outcome", outcome),
          ],
        );
        if !replayed && should_record_write_mutation(descriptor, value) {
          record_mcp_write_audit(descriptor, params, value, auth, state, "success", None).await;
        }
      }
    }
    Err((code, message)) => {
      let error_kind = mcp_error_kind(*code, message);
      let is_authorization_denial = matches!(error_kind, "scope_denied" | "permission_denied");
      if is_authorization_denial {
        state.metrics_service.record(
          MetricsCategory::Mcp,
          "permission_denied",
          &[("tool", normalized_tool), ("target_type", target_type)],
        );
      }
      if error_kind == "scope_denied" {
        state.metrics_service.record(
          MetricsCategory::Mcp,
          "scope_denied",
          &[("tool", normalized_tool), ("required_scope", descriptor.required_scope)],
        );
      }
      if access == "write" && is_authorization_denial {
        state.metrics_service.record(
          MetricsCategory::Mcp,
          "write",
          &[
            ("tool", normalized_tool),
            ("target_type", target_type),
            ("outcome", "denied"),
          ],
        );
        record_mcp_write_audit(
          descriptor,
          params,
          &Value::Null,
          auth,
          state,
          "denied",
          Some(error_kind),
        )
        .await;
      }
      warn!(
        tool = normalized_tool,
        code,
        error_kind,
        access,
        target_type,
        duration_ms = elapsed_ms,
        "MCP tool call failed"
      );
    }
  }
}

pub(super) fn should_record_write_mutation(descriptor: &ToolDescriptor, result: &Value) -> bool {
  if descriptor.name != "page_projection_repair" {
    return true;
  }
  mcp_result_payload(result)
    .and_then(|payload| payload.get("changed").and_then(Value::as_bool))
    .unwrap_or(false)
}

pub(super) fn metric_labels(labels: &[(&str, &str)]) -> serde_json::Map<String, Value> {
  labels
    .iter()
    .map(|(key, value)| ((*key).to_string(), Value::String((*value).to_string())))
    .collect()
}

pub(super) fn mcp_error_kind(code: i32, message: &str) -> &'static str {
  if code == -32003 && message.contains("Scope") {
    "scope_denied"
  } else if code == -32003 {
    "permission_denied"
  } else if code == -32602 {
    "validation"
  } else if code == -32004 {
    "not_found"
  } else {
    "other"
  }
}

pub(super) async fn record_mcp_write_audit(
  descriptor: &ToolDescriptor,
  params: &Value,
  result: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
  outcome: &'static str,
  error_kind: Option<&'static str>,
) {
  let tool_name = descriptor.name.as_str();
  let event_key = if outcome == "denied" {
    "mcp.permission.denied"
  } else if let Some(event_key) = descriptor.audit_event {
    event_key
  } else {
    return;
  };
  let target_type = descriptor.target_type;
  let target_id = mcp_audit_target_id(tool_name, params, result);
  let target = target_id.map(|id| AuditTarget {
    target_type: target_type.to_string(),
    target_id: id,
    target_label: None,
  });
  let mut metadata = serde_json::Map::new();
  metadata.insert("api_key_id".to_string(), json!(auth.key_id.to_string()));
  metadata.insert("tool_name".to_string(), json!(descriptor.name));
  metadata.insert("scope".to_string(), json!(descriptor.required_scope));
  metadata.insert("outcome".to_string(), json!(outcome));
  metadata.insert("target_type".to_string(), json!(target_type));
  if let Some(workspace_id) =
    mcp_param_string(params, "workspace_id").or_else(|| mcp_result_string(result, "workspaceId"))
  {
    metadata.insert("workspace_id".to_string(), json!(workspace_id));
  }
  if let Some(doc_id) = result.get("_mcpInternalDocumentId").and_then(Value::as_str) {
    metadata.insert("doc_id".to_string(), json!(doc_id));
  }
  if let Some(folder_id) = mcp_param_string(params, "folder_id")
    .or_else(|| mcp_result_string(result, "folderId"))
    .or_else(|| mcp_result_string(result, "deletedFolderId"))
  {
    metadata.insert("folder_id".to_string(), json!(folder_id));
  }
  if let Some(entry_id) = mcp_param_string(params, "entry_id")
    .or_else(|| mcp_result_string(result, "entryId"))
    .or_else(|| mcp_result_nested_string(result, &["entry", "id"]))
  {
    metadata.insert("entry_id".to_string(), json!(entry_id));
  }
  if let Some(database_id) = mcp_param_string(params, "database_id") {
    metadata.insert("database_id".to_string(), json!(database_id));
  }
  if let Some(row_id) = mcp_param_string(params, "row_id") {
    metadata.insert("row_id".to_string(), json!(row_id));
  }
  if target_type == "blob"
    && let Some(key) = mcp_param_string(params, "key")
  {
    metadata.insert("blob_key_sha256".to_string(), json!(sha256_hex(key.as_bytes())));
  }
  if let Some(error_kind) = error_kind {
    metadata.insert("error_kind".to_string(), json!(error_kind));
  }
  metadata.insert("payload_size_bytes".to_string(), json!(params.to_string().len()));

  let actor = AuditActor::api_key(auth.user_id, auth.key_id);
  if tool_name == "user_delete"
    && outcome == "success"
    && mcp_param_string(params, "user_id").is_some_and(|id| id.parse::<Uuid>() == Ok(auth.user_id))
  {
    // The retained identity permits historical attribution, never credentials
    // or receipt recreation. No old email belongs in this deletion event.
    metadata.insert("actor_user_id".into(), json!(auth.user_id));
  }
  state
    .audit_recorder
    .record(
      AuditEvent::mutation(event_key, AuditCategory::Mcp, target, actor, None, None)
        .with_metadata(Value::Object(metadata)),
    )
    .await;
}

pub(super) fn mcp_audit_target_id(tool_name: &str, params: &Value, result: &Value) -> Option<String> {
  match tool_name {
    "database_create" => mcp_result_nested_string(result, &["database", "database", "id"]),
    "database_assistant_stop" => mcp_result_nested_string(result, &["setup", "reservedDatabaseId"]),
    "database_view_create" => mcp_result_nested_string(result, &["view", "id"]),
    "database_view_update" | "database_view_delete" => mcp_param_string(params, "view_id"),
    "database_view_reorder" => mcp_param_string(params, "database_id"),
    "database_field_create" => mcp_result_nested_string(result, &["field", "id"]),
    "database_field_update" | "database_field_delete" => mcp_param_string(params, "field_id"),
    "database_field_reorder" => mcp_param_string(params, "database_id"),
    "database_update" | "database_trash" | "database_restore" | "database_delete_permanently" => {
      mcp_param_string(params, "database_id")
    }
    "comment_create" => mcp_result_string(result, "commentId"),
    "comment_update" | "comment_set_resolved" | "comment_delete" | "comment_thread_mark_read" => {
      mcp_param_string(params, "comment_id")
    }
    "user_create" => mcp_result_string(result, "id"),
    "user_update" | "user_suspend" | "user_enable" | "user_reset_link" | "user_set_admin" | "user_delete" => {
      mcp_param_string(params, "user_id")
    }
    "workspace_create" => mcp_result_string(result, "id"),
    "workspace_owner_transfer"
    | "workspace_management_unit_set"
    | "workspace_member_invite"
    | "workspace_invite_link_create"
    | "workspace_invite_link_revoke"
    | "workspace_member_add"
    | "workspace_member_set_role"
    | "workspace_member_remove"
    | "workspace_delete"
    | "workspace_restore"
    | "workspace_update"
    | "okf_bundle_import" => mcp_param_string(params, "workspace_id"),
    "create_page"
    | "document_import"
    | "document_image_insert"
    | "document_reference_insert"
    | "document_template_create"
    | "document_template_instantiate"
    | "document_template_mark"
    | "document_template_unmark"
    | "presentation_create"
    | "presentation_patch"
    | "presentation_import_pptx"
    | "text_doc_create"
    | "text_doc_edit"
    | "workbook_create"
    | "workbook_edit"
    | "workbook_import"
    | "workbook_duplicate"
    | "workbook_calc_table_insert"
    | "doc_custom_properties_update"
    | "doc_review_planning_configure"
    | "okf_verification_record"
    | "doc_access_update"
    | "doc_history_capture"
    | "doc_delete_permanently"
    | "attachment_page_create"
    | "document_import_office"
    | "comment_threads_mark_all_read" => result
      .get("_mcpInternalDocumentId")
      .and_then(Value::as_str)
      .map(ToOwned::to_owned),
    "doc_version_update" | "doc_version_delete" => mcp_param_string(params, "version_id"),
    "pdf_export_cancel" => mcp_param_string(params, "job_id"),
    // Phase 6 (MCP-FC-20): Databases, Tasks, Recurrence, Reminders & Assistants
    "database_create_from_template" | "project_create" => {
      mcp_result_nested_string(result, &["database", "database", "id"])
    }
    "database_csv_import" => mcp_result_nested_string(result, &["result", "database", "database", "id"]),
    "database_rows_bulk_update"
    | "database_rows_bulk_delete"
    | "database_rows_bulk_restore"
    | "database_row_reorder" => mcp_param_string(params, "database_id"),
    "database_row_content_doc_manage" | "database_row_reminder_set" => mcp_param_string(params, "row_id"),
    "database_row_reminder_delete" => mcp_param_string(params, "reminder_id"),
    "database_row_template_create" => mcp_result_nested_string(result, &["binding", "rowTemplate", "id"]),
    "database_row_template_update" | "database_row_template_delete" => mcp_param_string(params, "row_template_id"),
    "workspace_task_create_from_source" => mcp_result_string(result, "rowId"),
    "workspace_task_move" => mcp_param_string(params, "target_database_id"),
    "task_recurrence_configure" => mcp_result_nested_string(result, &["series", "id"]),
    "task_recurrence_control" => mcp_param_string(params, "series_id"),
    "database_assistant_execute" => mcp_param_string(params, "run_id")
      .or_else(|| mcp_param_string(params, "request_id"))
      .or_else(|| mcp_param_string(params, "workspace_id")),
    // Phase 6 (MCP-FC-21): Calendar & Automations
    "calendar_event_rsvp_update" | "calendar_recurrence_control" => mcp_param_string(params, "event_id"),
    "calendar_event_tag_manage" => mcp_param_string(params, "tag_id").or_else(|| mcp_result_string(result, "tagId")),
    "calendar_ics_import" => mcp_param_string(params, "workspace_id"),
    "automation_create" => mcp_result_nested_string(result, &["automation", "id"]),
    "automation_disable" => mcp_param_string(params, "automation_id"),
    // Phase 6 (MCP-FC-22 & MCP-FC-23): XWS, Git Sync, Inbox, Branding & Transcription
    "workspace_content_op_execute" => mcp_param_string(params, "operation_id"),
    "workspace_content_op_undo" => {
      mcp_result_nested_string(result, &["operation", "id"]).or_else(|| mcp_param_string(params, "origin_operation_id"))
    }
    "git_sync_trigger" | "document_branding_update" | "pdf_export_settings_update" => {
      mcp_param_string(params, "workspace_id")
    }
    "git_sync_conflict_resolve" => mcp_param_string(params, "conflict_id"),
    "notification_mark_read" => mcp_param_string(params, "notification_id"),
    "notification_mark_all_read" => Some("inbox".to_string()),
    "transcription_submit" => mcp_result_string(result, "jobId"),
    "folder_create" => mcp_result_nested_string(result, &["folder", "id"]),
    "folder_path_ensure" => mcp_result_string(result, "folderId"),
    "folder_entry_place" => mcp_result_string(result, "entryId"),
    "folder_entry_create" => mcp_result_nested_string(result, &["entry", "id"]),
    "doc_version_create" => mcp_result_nested_string(result, &["version", "id"]),
    "pdf_export_create" | "pdf_export_get" => mcp_result_string(result, "jobId"),
    "folder_update" | "folder_delete" => mcp_param_string(params, "folder_id"),
    "folder_overview_get" | "folder_overview_create" | "folder_overview_delete" => {
      mcp_param_string(params, "folder_id").or_else(|| Some("workspace_root".to_string()))
    }
    "folder_entry_update" | "folder_entry_delete" => mcp_param_string(params, "entry_id"),
    "blob_upload" => mcp_result_nested_string(result, &["blob", "id"]),
    "document_asset_upload_prepare" => mcp_result_string(result, "assetRef"),
    "database_row_create" | "database_row_from_template" => {
      mcp_result_nested_string(result, &["row", "row", "id"]).or_else(|| mcp_param_string(params, "database_id"))
    }
    "database_json_export"
    | "database_json_import_preview"
    | "database_json_import"
    | "database_notion_export"
    | "database_notion_import_preview"
    | "database_notion_import" => mcp_param_string(params, "database_id"),
    "database_cell_update" | "database_row_update" | "database_row_delete" | "database_row_restore" => {
      mcp_param_string(params, "row_id")
    }
    "organization_unit_member_add"
    | "organization_unit_member_set_role"
    | "organization_unit_member_remove"
    | "organization_unit_create"
    | "organization_unit_update"
    | "organization_unit_move"
    | "organization_unit_set_status"
    | "organization_unit_delete_permanent" => mcp_param_string(params, "unit_id"),
    "calendar_event_create" => mcp_result_string(result, "id"),
    "calendar_event_update" | "calendar_event_delete" => mcp_param_string(params, "event_id"),
    "workspace_tag_create" => mcp_result_string(result, "id"),
    "workspace_tag_rename"
    | "workspace_tag_recolor"
    | "workspace_tag_description_update"
    | "workspace_tag_archive"
    | "workspace_tag_restore"
    | "workspace_tag_delete_permanently" => mcp_param_string(params, "tag_id"),
    "document_tags_set" => mcp_param_string(params, "external_id"),
    "automation_run_retry" | "automation_run_stop" => mcp_param_string(params, "run_id"),
    "update_doc"
    | "doc_patch"
    | "delete_page"
    | "restore_page"
    | "doc_publication_set"
    | "doc_metadata_transition"
    | "doc_metadata_update" => result
      .get("_mcpInternalDocumentId")
      .and_then(Value::as_str)
      .map(ToOwned::to_owned),
    "page_projection_repair" => mcp_param_string(params, "external_doc_id"),
    _ => None,
  }
}

pub(super) fn mcp_param_string(params: &Value, key: &str) -> Option<String> {
  params.get(key).and_then(Value::as_str).map(ToOwned::to_owned)
}

pub(super) fn mcp_result_payload(result: &Value) -> Option<Value> {
  let text = result.get("content")?.as_array()?.first()?.get("text")?.as_str()?;
  serde_json::from_str(text).ok()
}

pub(super) fn mcp_result_string(result: &Value, key: &str) -> Option<String> {
  mcp_result_payload(result)?.get(key)?.as_str().map(ToOwned::to_owned)
}

pub(super) fn mcp_result_nested_string(result: &Value, path: &[&str]) -> Option<String> {
  let mut current = mcp_result_payload(result)?;
  for key in path {
    current = current.get(*key)?.clone();
  }
  current.as_str().map(ToOwned::to_owned)
}

pub(super) async fn begin_mcp_idempotency(
  tool_name: &str,
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Result<McpIdempotencyGuard, Value>, (i32, String)> {
  begin_mcp_idempotency_with_payload(tool_name, params, None, auth, state).await
}

pub(super) async fn begin_mcp_idempotency_with_payload(
  tool_name: &str,
  params: &Value,
  semantic_payload: Option<&Value>,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Result<McpIdempotencyGuard, Value>, (i32, String)> {
  match crate::idempotency::begin(
    IdempotencyRequirement::Required,
    tool_name,
    params,
    semantic_payload,
    auth,
    &state.idempotency,
  )
  .await?
  {
    IdempotencyBeginOutcome::Execute(guard) => Ok(Ok(guard)),
    IdempotencyBeginOutcome::Replay(response) => Ok(Err(response)),
  }
}

pub(super) async fn begin_optional_mcp_idempotency(
  tool_name: &str,
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Result<McpIdempotencyGuard, Value>, (i32, String)> {
  begin_optional_mcp_idempotency_with_payload(tool_name, params, None, auth, state).await
}

pub(super) async fn begin_optional_mcp_idempotency_with_payload(
  tool_name: &str,
  params: &Value,
  semantic_payload: Option<&Value>,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Result<McpIdempotencyGuard, Value>, (i32, String)> {
  if params.get("idempotency_key").is_none() {
    return Ok(Ok(McpIdempotencyGuard::Bypass));
  }
  match crate::idempotency::begin(
    IdempotencyRequirement::Optional,
    tool_name,
    params,
    semantic_payload,
    auth,
    &state.idempotency,
  )
  .await?
  {
    IdempotencyBeginOutcome::Execute(guard) => Ok(Ok(guard)),
    IdempotencyBeginOutcome::Replay(response) => Ok(Err(response)),
  }
}

pub(super) fn mcp_json_response(payload: Value) -> Value {
  json!({
    "content": [{"type": "text", "text": serde_json::to_string_pretty(&payload).unwrap_or_default()}]
  })
}

pub(crate) fn with_internal_document_identity(mut response: Value, doc_id: Uuid) -> Value {
  if let Some(object) = response.as_object_mut() {
    object.insert("_mcpInternalDocumentId".to_string(), json!(doc_id));
  }
  response
}

// ─── Helpers ──────────────────────────────────────────────────────────────────

pub(super) fn bounded_integer(
  params: &Value,
  key: &str,
  default: i64,
  min: i64,
  max: i64,
) -> Result<i64, (i32, String)> {
  match params.get(key) {
    None => Ok(default),
    Some(value) => value
      .as_i64()
      .filter(|value| (min..=max).contains(value))
      .ok_or_else(|| (-32602, format!("{key} must be an integer between {min} and {max}"))),
  }
}

pub(super) fn parse_uuid(params: &Value, key: &str) -> Result<Uuid, (i32, String)> {
  let s = params
    .get(key)
    .and_then(|v| v.as_str())
    .ok_or_else(|| (-32602, format!("Missing required parameter: {key}")))?;
  Uuid::parse_str(s).map_err(|_| (-32602, format!("Invalid UUID for parameter: {key}")))
}

pub(super) fn required_string(params: &Value, key: &str) -> Result<String, (i32, String)> {
  params
    .get(key)
    .and_then(Value::as_str)
    .map(str::trim)
    .filter(|value| !value.is_empty())
    .map(ToOwned::to_owned)
    .ok_or_else(|| (-32602, format!("Missing required parameter: {key}")))
}

pub(super) fn parse_optional_string(params: &Value, key: &str) -> Result<Option<String>, (i32, String)> {
  match params.get(key) {
    None | Some(Value::Null) => Ok(None),
    Some(Value::String(value)) => {
      let trimmed = value.trim();
      Ok((!trimmed.is_empty()).then(|| trimmed.to_string()))
    }
    Some(_) => Err((-32602, format!("{key} must be a string or null"))),
  }
}

pub(super) fn parse_optional_i64(params: &Value, key: &str) -> Result<Option<i64>, (i32, String)> {
  match params.get(key) {
    None | Some(Value::Null) => Ok(None),
    Some(value) => value
      .as_i64()
      .map(Some)
      .ok_or_else(|| (-32602, format!("{key} must be an integer"))),
  }
}

pub(super) fn parse_optional_uuid(params: &Value, key: &str) -> Result<Option<Uuid>, (i32, String)> {
  match parse_optional_string(params, key)? {
    Some(value) => Uuid::parse_str(&value)
      .map(Some)
      .map_err(|_| (-32602, format!("Invalid UUID for parameter: {key}"))),
    None => Ok(None),
  }
}

/// Decode the import payload passed as either `content_base64` or
/// `content_text`. The base64 form is the canonical one for binary
/// payloads (Notion ZIP); the text form is a convenience for UTF-8
/// JSON snapshots used in tests and inline scripting.
pub(super) fn parse_mcp_import_content(params: &Value) -> Result<Vec<u8>, (i32, String)> {
  let base64_value = params.get("content_base64").and_then(Value::as_str);
  let text_value = params.get("content_text").and_then(Value::as_str);
  match (base64_value, text_value) {
    (Some(b64), _) => {
      let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64.as_bytes())
        .map_err(|_| (-32602, "contentBase64 must be valid standard base64".to_string()))?;
      if bytes.is_empty() {
        return Err((-32602, "contentBase64 must not decode to an empty payload".to_string()));
      }
      Ok(bytes)
    }
    (None, Some(text)) => {
      if text.is_empty() {
        return Err((-32602, "contentText must not be empty".to_string()));
      }
      Ok(text.as_bytes().to_vec())
    }
    (None, None) => Err((-32602, "Either contentBase64 or contentText is required".to_string())),
  }
}

pub(super) fn parse_mcp_import_mode(
  params: &Value,
  key: &str,
  default: DatabaseJsonImportMode,
) -> DatabaseJsonImportMode {
  match params.get(key).and_then(Value::as_str) {
    Some("replace") => DatabaseJsonImportMode::Replace,
    Some("merge") => DatabaseJsonImportMode::Merge,
    Some("create") | None => default,
    Some(other) => {
      // Unknown mode → fall back to the default rather than failing the
      // whole request. The service still validates the mode shape.
      let _ = other;
      default
    }
  }
}

pub(super) fn parse_mcp_conflict_strategy(
  params: &Value,
  key: &str,
  default: DatabaseJsonConflictStrategy,
) -> DatabaseJsonConflictStrategy {
  match params.get(key).and_then(Value::as_str) {
    Some("rename") => DatabaseJsonConflictStrategy::Rename,
    Some("overwrite") => DatabaseJsonConflictStrategy::Overwrite,
    Some("abort") | None => default,
    Some(other) => {
      let _ = other;
      default
    }
  }
}

pub(super) fn build_mcp_import_options(params: &Value, default_workspace_id: Uuid) -> DatabaseJsonImportOptions {
  DatabaseJsonImportOptions {
    mode: parse_mcp_import_mode(params, "mode", DatabaseJsonImportMode::Create),
    conflict_strategy: parse_mcp_conflict_strategy(params, "conflict_strategy", DatabaseJsonConflictStrategy::Abort),
    target_workspace_id: parse_optional_uuid(params, "target_workspace_id")
      .ok()
      .flatten()
      .or(Some(default_workspace_id)),
    target_database_id: parse_optional_uuid(params, "target_database_id").ok().flatten(),
    dry_run: params.get("dry_run").and_then(Value::as_bool).unwrap_or(false),
    field_mapping: Default::default(),
    confirm_destructive: params
      .get("confirm_destructive")
      .and_then(Value::as_bool)
      .unwrap_or(false),
  }
}

pub(super) fn mcp_i64_param(params: &Value, key: &str, default: i64) -> i64 {
  params.get(key).and_then(Value::as_i64).unwrap_or(default)
}

pub(super) fn mcp_page(params: &Value, default_limit: i64, max_limit: i64) -> Result<PageRequest, (i32, String)> {
  Ok(PageRequest {
    limit: parse_optional_i64(params, "limit")?
      .unwrap_or(default_limit)
      .clamp(1, max_limit),
    offset: parse_optional_i64(params, "offset")?.unwrap_or(0).max(0),
  })
}

pub(super) fn require_mcp_scope(auth: &McpAuthContext, scope: &'static str) -> Result<(), (i32, String)> {
  if auth.has_scope(scope) {
    Ok(())
  } else {
    Err((-32003, format!("Scope '{scope}' required")))
  }
}

pub(super) fn require_mcp_database_scope(auth: &McpAuthContext, write: bool) -> Result<(), (i32, String)> {
  let canonical = if write {
    DATABASE_WRITE_SCOPE
  } else {
    DATABASE_READ_SCOPE
  };
  if auth.has_scope(canonical) {
    Ok(())
  } else {
    Err((-32003, format!("Scope '{canonical}' required")))
  }
}

pub(super) fn database_services(state: &McpToolState) -> Result<&DatabaseServices, (i32, String)> {
  state.database_services.as_deref().ok_or_else(|| {
    (
      -32002,
      "Database capabilities are not enabled on this MCP server".to_string(),
    )
  })
}

pub(super) async fn preflight_database_write(
  state: &McpToolState,
  service: &DatabaseDefinitionService,
  actor_id: Uuid,
  database_id: Uuid,
) -> Result<(), (i32, String)> {
  let record = service
    .get_database(actor_id, database_id)
    .await
    .map_err(mcp_database_error)?;
  assert_workspace_permission(
    state,
    actor_id,
    record.database.workspace_id,
    WorkspaceAction::CreateDoc,
  )
  .await
}

pub(super) fn mcp_database_error(error: myoxus_application::database::DatabaseServiceError) -> (i32, String) {
  match error.code {
    myoxus_application::database::ERR_NOT_FOUND | myoxus_application::database::ERR_ROW_TEMPLATE_NOT_FOUND => {
      (-32004, format!("{}: {}", error.code, error.message))
    }
    myoxus_application::database::ERR_FORBIDDEN | myoxus_application::database::ERR_ROW_TEMPLATE_FORBIDDEN => {
      (-32003, format!("{}: {}", error.code, error.message))
    }
    _ => (-32002, format!("{}: {}", error.code, error.message)),
  }
}

pub(super) async fn finish_or_abort_mcp_write(
  guard: McpIdempotencyGuard,
  state: &McpToolState,
  _auth: &McpAuthContext,
  result: Result<Value, (i32, String)>,
) -> Result<Value, (i32, String)> {
  crate::idempotency::finish_or_abort(guard, &state.idempotency, result).await
}

/// Construct a bounded committed outcome inside the canonical transaction.
/// Optional content projection can fail or be interrupted without losing the
/// proof of the write. Recovery never reads a newer document revision.
pub(crate) fn document_replay_response(
  params: &Value,
  outcome: myoxus_application::mcp::McpDocumentWriteCommit<'_>,
) -> myoxus_application::auth::AuthResult<Value> {
  use myoxus_application::doc::{MutationReadbackStatus, MutationReadbackUnavailableReason, PageLifecycleKind};
  use myoxus_application::mcp::McpDocumentWriteCommit;
  let (doc_id, payload) = match outcome {
    McpDocumentWriteCommit::Content { commit, operation } => {
      let affected = document::affected_block_ids(params, commit);
      let mut payload = json!({
        "externalId": params.get("external_id").and_then(Value::as_str).map(str::trim), "operation": operation,
        "sequence": commit.sequence, "revision": commit.sequence,
        "affectedBlockIds": affected, "updatedBlocks": [],
        "readback": MutationReadbackStatus::Unavailable { reason: MutationReadbackUnavailableReason::ProjectionFailed },
        "insertedBlockIds": commit.inserted_block_ids, "removedBlockIds": commit.removed_block_ids,
      });
      if operation == "replace_all" {
        payload["recoveryHistoryId"] = json!(commit.recovery_history_id);
      }
      (commit.doc_id, payload)
    }
    McpDocumentWriteCommit::Lifecycle(commit) => {
      let id = &commit.document.external_id;
      let timestamp = commit.committed_at.to_rfc3339();
      let payload = match commit.kind {
        PageLifecycleKind::Create => json!({
          "externalId": id, "title": commit.document.title, "created_at": timestamp,
          "leaf_sequence": commit.leaf.as_ref().map(|leaf| leaf.sequence), "root_sequence": commit.workspace_root.sequence,
        }),
        PageLifecycleKind::Rename => json!({
          "externalId": id, "operation": "update_title", "revision": commit.leaf.as_ref().map(|leaf| leaf.sequence),
          "affectedBlockIds": [], "leafSequence": commit.leaf.as_ref().map(|leaf| leaf.sequence),
          "rootSequence": commit.workspace_root.sequence, "updatedAt": timestamp,
        }),
        PageLifecycleKind::Trash => {
          json!({"externalId": id, "deleted_at": timestamp, "root_sequence": commit.workspace_root.sequence})
        }
        PageLifecycleKind::Restore => {
          json!({"externalId": id, "restored_at": timestamp, "root_sequence": commit.workspace_root.sequence})
        }
      };
      (commit.document.id, payload)
    }
    McpDocumentWriteCommit::HistoryRestore(_) | McpDocumentWriteCommit::PdfExport(_) => {
      return Err(AuthError::InvalidInput("unexpected restore receipt owner".into()));
    }
  };
  Ok(with_internal_document_identity(mcp_json_response(payload), doc_id))
}

pub(super) async fn optional_mcp_write<F>(
  tool_name: &str,
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
  operation: F,
) -> Result<Value, (i32, String)>
where
  F: Future<Output = Result<Value, (i32, String)>>,
{
  let guard = match begin_optional_mcp_idempotency(tool_name, params, auth, state).await? {
    Ok(guard) => guard,
    Err(response) => return Ok(response),
  };
  finish_or_abort_mcp_write(guard, state, auth, operation.await).await
}

pub(super) fn parse_mcp_cell_value(value: Option<&Value>) -> Result<DatabaseCellValueData, (i32, String)> {
  let value = value.ok_or_else(|| (-32602, "Missing required parameter: value".to_string()))?;
  serde_json::from_value(value.clone()).map_err(|error| (-32602, format!("invalid cell value: {error}")))
}

pub(super) fn parse_mcp_initial_cells(
  params: &Value,
) -> Result<Vec<(DatabaseFieldId, DatabaseCellValueData)>, (i32, String)> {
  let Some(value) = params.get("initial_cells") else {
    return Ok(Vec::new());
  };
  let cells = value
    .as_array()
    .ok_or_else(|| (-32602, "initial_cells must be an array".to_string()))?;
  let mut parsed = Vec::with_capacity(cells.len());
  for cell in cells {
    let field_id = parse_uuid(cell, "field_id")?;
    let value = parse_mcp_cell_value(cell.get("value"))?;
    parsed.push((field_id, value));
  }
  Ok(parsed)
}

pub(super) fn parse_mcp_cell_value_map(
  value: Option<&Value>,
) -> Result<BTreeMap<DatabaseFieldId, DatabaseCellValueData>, (i32, String)> {
  let Some(value) = value else {
    return Ok(BTreeMap::new());
  };
  let object = value
    .as_object()
    .ok_or_else(|| (-32602, "override_cell_values must be an object".to_string()))?;
  let mut parsed = BTreeMap::new();
  for (field_id, cell_value) in object {
    let field_id =
      Uuid::parse_str(field_id).map_err(|_| (-32602, "override_cell_values contains invalid field id".to_string()))?;
    parsed.insert(field_id, parse_mcp_cell_value(Some(cell_value))?);
  }
  Ok(parsed)
}

pub(super) fn parse_graph_direction(params: &Value) -> Result<DocumentGraphDirection, (i32, String)> {
  match params.get("direction").and_then(Value::as_str).unwrap_or("both") {
    "incoming" => Ok(DocumentGraphDirection::Incoming),
    "outgoing" => Ok(DocumentGraphDirection::Outgoing),
    "both" => Ok(DocumentGraphDirection::Both),
    _ => Err((-32602, "direction must be incoming, outgoing or both".to_string())),
  }
}

pub(super) async fn check_workspace_membership(
  workspace_service: &WorkspaceService,
  user_id: Uuid,
  workspace_id: Uuid,
) -> Result<(), (i32, String)> {
  let workspaces = workspace_service
    .list_workspaces(user_id)
    .await
    .map_err(|e| (-32002, format!("Failed to check workspace access: {e}")))?;

  if !workspaces.iter().any(|w| w.id == workspace_id) {
    return Err((-32003, "Permission denied: not a member of this workspace".to_string()));
  }

  Ok(())
}

pub(super) async fn assert_workspace_permission(
  state: &McpToolState,
  user_id: Uuid,
  workspace_id: Uuid,
  action: WorkspaceAction,
) -> Result<(), (i32, String)> {
  // Keep the scope and membership errors distinct from fine-grained ACL
  // denial: MCP clients can surface "missing token scope" separately from
  // "your workspace role cannot perform this write".
  state
    .permission_service
    .assert(&WorkspaceResource { user_id, workspace_id }, action)
    .await
    .map_err(|_| {
      (
        -32003,
        format!("Permission denied: workspace action {action:?} required"),
      )
    })
}

pub(super) async fn assert_doc_permission(
  state: &McpToolState,
  user_id: Uuid,
  workspace_id: Uuid,
  doc_id: Uuid,
  action: DocAction,
) -> Result<(), (i32, String)> {
  state
    .permission_service
    .assert(
      &DocResource {
        user_id,
        workspace_id,
        doc_id,
      },
      action,
    )
    .await
    .map_err(|_| {
      (
        -32003,
        format!("Permission denied: document action {action:?} required"),
      )
    })
}

#[derive(Debug, Clone)]
pub(crate) struct ResolvedExternalDocument {
  pub external_id: String,
  pub internal_id: Uuid,
}

/// Resolve one actor-facing document key after workspace authorization.
///
/// Only this MCP adapter boundary holds both identities. Downstream services,
/// permissions, persistence, jobs and audit owners receive the internal UUID.
pub(crate) async fn resolve_external_document_for_mcp(
  doc_service: &DocService,
  workspace_id: Uuid,
  external_id: &str,
) -> Result<ResolvedExternalDocument, (i32, String)> {
  let document_key = DocumentKey::parse(external_id.to_string()).map_err(|error| (-32602, error))?;
  let internal_id = doc_service
    .resolve_document_key(workspace_id, DocSpaceKind::Workspace, &document_key)
    .await
    .map_err(|error| (-32002, format!("Failed to resolve document key: {error}")))?
    .ok_or_else(|| (-32004, "Document not found".to_string()))?;
  Ok(ResolvedExternalDocument {
    external_id: document_key.into_string(),
    internal_id,
  })
}

pub(crate) async fn resolve_external_document_ids_for_mcp(
  doc_service: &DocService,
  workspace_id: Uuid,
  internal_ids: &[Uuid],
) -> Result<std::collections::HashMap<Uuid, String>, (i32, String)> {
  let external_ids = doc_service
    .resolve_external_doc_ids(workspace_id, internal_ids)
    .await
    .map_err(|error| (-32002, format!("Failed to project document keys: {error}")))?;
  Ok(external_ids)
}

/// MCP-RV-01a: Verify that a doc actually belongs to the claimed workspace.
///
/// Loads doc metadata and checks `doc.workspace_id == workspace_id`.
/// Returns the doc metadata on success.
pub(super) async fn resolve_doc_in_workspace(
  doc_service: &DocService,
  workspace_id: Uuid,
  doc_id: Uuid,
) -> Result<myoxus_domain::entities::Doc, (i32, String)> {
  let doc_meta = doc_service
    .get_doc_metadata(doc_id)
    .await
    .map_err(|e| (-32002, format!("Failed to load doc: {e}")))?
    .ok_or_else(|| (-32004, "Document not found".to_string()))?;

  if doc_meta.deleted_at.is_some() {
    return Err((-32004, "Document has been deleted".to_string()));
  }

  if doc_meta.workspace_id != Some(workspace_id)
    || doc_meta.blocked
    || doc_meta.is_workspace_root
    || doc_meta.doc_kind == myoxus_domain::entities::DocKind::System
  {
    // SECURITY: do not disclose cross-workspace, blocked, or internal system docs
    return Err((-32004, "Document not found".to_string()));
  }

  Ok(doc_meta)
}
