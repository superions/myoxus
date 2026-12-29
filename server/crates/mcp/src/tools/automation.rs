// SPDX-License-Identifier: AGPL-3.0-or-later
//! Workspace Automation MCP tool handlers (`automation_list`, `automation_run_list`,
//! `automation_run_get`, `automation_dead_letter_list`, plus MCP-FC-21
//! `automation_get`, `automation_create`, and `automation_disable`).
//!
//! Inventory list reads exclude trigger/action payloads. Full automation detail
//! (`automation_get`, `automation_create`, `automation_disable`) strictly
//! redacts webhook signing secrets, URL credentials, and personal source
//! inputs through `redact_automation_detail`.

use std::sync::Arc;

use myoxus_application::mcp::phase6_calendar_automation::{
  McpPhase6CalAutoError, McpPhase6CalendarAutomationServices, redact_automation_detail,
};
use myoxus_application::workspace_automation::{
  self as application, WorkspaceAutomationService, WorkspaceAutomationServiceError,
};
use myoxus_domain::entities::WorkspaceRole;
use myoxus_domain::repositories::PageRequest;
use myoxus_domain::workspace_automation::{
  WorkspaceAutomation, WorkspaceAutomationActionConfig, WorkspaceAutomationActionDefinition,
  WorkspaceAutomationCellInput, WorkspaceAutomationRun, WorkspaceAutomationRunOrigin, WorkspaceAutomationTrigger,
  WorkspaceAutomationTriggerType,
};
use serde_json::{Value, json};
use uuid::Uuid;

use super::{
  McpAuthContext, McpToolState, begin_mcp_idempotency_with_payload, finish_or_abort_mcp_write, mcp_json_response,
  parse_mcp_cell_value, parse_optional_i64, parse_optional_uuid, parse_uuid, require_mcp_scope,
};

const MAX_AUTOMATION_NAME_LEN: usize = 256;
const MAX_AUTOMATION_DESCRIPTION_LEN: usize = 2048;
const MAX_AUTOMATION_ACTIONS: usize = 25;
const MAX_ACTION_CELLS: usize = 100;
const MAX_TEMPLATE_LEN: usize = 512;
const MAX_WEBHOOK_URL_LEN: usize = 2048;
const MAX_SECRET_REF_LEN: usize = 1024;

#[tracing::instrument(skip_all)]
pub(super) async fn read(
  name: &str,
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  require_mcp_scope(auth, "read:automations")?;
  let allowed = match name {
    "automation_list" | "automation_dead_letter_list" => &["workspace_id", "limit", "offset"][..],
    "automation_run_list" => &[
      "workspace_id",
      "automation_id",
      "include_dead_letter",
      "limit",
      "offset",
    ][..],
    "automation_run_get" => &["run_id"][..],
    _ => return Err((-32601, "Unknown automation read operation".into())),
  };
  let args = params
    .as_object()
    .ok_or_else(|| (-32602, "Expected automation arguments object".to_owned()))?;
  if args.keys().any(|key| !allowed.contains(&key.as_str()))
    || params.to_string().len() > state.document_export_max_bytes
  {
    return Err((-32602, "Unknown or oversized automation arguments".into()));
  }
  let service = automation_service(state)?;
  let output = if name == "automation_run_get" {
    json!({"run":safe_run(service.get_run(auth.user_id,parse_uuid(params,"run_id")?).await.map_err(read_error)?)})
  } else {
    let workspace = parse_uuid(params, "workspace_id")?;
    let limit = bounded_number(params, "limit", 50, 1, 200)?;
    let offset = bounded_number(params, "offset", 0, 0, i64::MAX - 200)?;
    // One lookahead item proves continuation; never expose a silently cut list.
    let page = PageRequest {
      limit: limit + 1,
      offset,
    };
    let mut items = if name == "automation_list" {
      service
        .list_automations(auth.user_id, workspace, page)
        .await
        .map_err(read_error)?
        .into_iter()
        .map(safe_automation)
        .collect::<Vec<_>>()
    } else {
      let runs = if name == "automation_dead_letter_list" {
        service
          .list_dead_letter_runs(auth.user_id, workspace, page)
          .await
          .map_err(read_error)?
      } else {
        let automation = parse_optional_uuid(params, "automation_id")?;
        if args.contains_key("automation_id") && automation.is_none() {
          return Err((-32602, "automation_id must be a UUID when supplied".into()));
        }
        let include = match params.get("include_dead_letter") {
          None => false,
          Some(Value::Bool(value)) => *value,
          _ => return Err((-32602, "include_dead_letter must be Boolean".into())),
        };
        service
          .list_runs(auth.user_id, workspace, automation, include, page)
          .await
          .map_err(read_error)?
      };
      runs.into_iter().map(safe_run).collect()
    };
    let more = items.len() > limit as usize;
    items.truncate(limit as usize);
    let mut output =
      json!({"offset":offset,"limit":limit,"has_more":more,"next_offset":if more{Some(offset+limit)}else{None}});
    output[if name == "automation_list" {
      "automations"
    } else {
      "runs"
    }] = json!(items);
    output
  };
  if output.to_string().len() > state.document_export_max_bytes {
    return Err((
      -32002,
      "Automation read exceeds the configured MCP response byte ceiling".into(),
    ));
  }
  Ok(mcp_json_response(output))
}

// ─── MCP-FC-21: Automation Get, Create & Disable ─────────────────────────────

#[tracing::instrument(skip_all)]
pub(super) async fn get(params: &Value, auth: &McpAuthContext, state: &McpToolState) -> Result<Value, (i32, String)> {
  require_mcp_scope(auth, "read:automations")?;
  let args = params
    .as_object()
    .ok_or_else(|| (-32602, "Expected automation_get arguments object".to_owned()))?;
  let allowed = ["automation_id", "workspace_id"];
  if args.keys().any(|key| !allowed.contains(&key.as_str()))
    || params.to_string().len() > state.document_export_max_bytes
  {
    return Err((-32602, "Unknown or oversized automation_get arguments".into()));
  }

  let _ = automation_service(state)?;
  let phase6 = phase6_services(state)?;
  let automation_id = parse_uuid(params, "automation_id")?;
  let workspace_id = parse_optional_uuid(params, "workspace_id")?;

  let detail = phase6
    .automation_get(auth.user_id, workspace_id, automation_id)
    .await
    .map_err(map_phase6_error)?;

  let output = json!({ "automation": detail });
  if output.to_string().len() > state.document_export_max_bytes {
    return Err((
      -32002,
      "Automation read exceeds the configured MCP response byte ceiling".into(),
    ));
  }
  Ok(mcp_json_response(output))
}

#[tracing::instrument(skip_all)]
pub(super) async fn create(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  require_mcp_scope(auth, "write:automations")?;
  crate::idempotency::validate_required_key(params)?;
  let args = params
    .as_object()
    .ok_or_else(|| (-32602, "Expected automation_create arguments object".to_owned()))?;
  let allowed = [
    "workspace_id",
    "name",
    "description",
    "trigger",
    "actions",
    "idempotency_key",
  ];
  if args.keys().any(|key| !allowed.contains(&key.as_str()))
    || params.to_string().len() > state.document_export_max_bytes
  {
    return Err((-32602, "Unknown or oversized automation_create arguments".into()));
  }

  let service = automation_service(state)?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let name = required_trimmed_string(params, "name", MAX_AUTOMATION_NAME_LEN)?;
  let description = optional_trimmed_string(params, "description", MAX_AUTOMATION_DESCRIPTION_LEN)?;
  let trigger = parse_trigger(params.get("trigger"))?;
  let actions = parse_actions(params.get("actions"))?;

  // Re-verify live Workspace Manager ACL before execution AND before replay.
  assert_workspace_manager_acl(state, auth.user_id, workspace_id).await?;

  let semantic = json!({
    "workspace_id": workspace_id,
    "name": name,
    "description": description,
    "trigger": trigger,
    "actions": actions,
  });
  let guard =
    match begin_mcp_idempotency_with_payload("automation_create", params, Some(&semantic), auth, state).await? {
      Ok(guard) => guard,
      Err(replay) => return Ok(replay),
    };

  let result = async {
    let created = service
      .create_automation(auth.user_id, workspace_id, name, description, trigger, actions)
      .await
      .map_err(write_error)?;
    let detail = redact_automation_detail(created);
    let output = json!({ "automation": detail });
    if output.to_string().len() > state.document_export_max_bytes {
      return Err((
        -32002,
        "Automation response exceeds the configured MCP response byte ceiling".into(),
      ));
    }
    Ok(mcp_json_response(output))
  }
  .await;
  finish_or_abort_mcp_write(guard, state, auth, result).await
}

#[tracing::instrument(skip_all)]
pub(super) async fn disable(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  require_mcp_scope(auth, "write:automations")?;
  crate::idempotency::validate_required_key(params)?;
  let args = params
    .as_object()
    .ok_or_else(|| (-32602, "Expected automation_disable arguments object".to_owned()))?;
  let allowed = ["automation_id", "workspace_id", "idempotency_key"];
  if args.keys().any(|key| !allowed.contains(&key.as_str()))
    || params.to_string().len() > state.document_export_max_bytes
  {
    return Err((-32602, "Unknown or oversized automation_disable arguments".into()));
  }

  let service = automation_service(state)?;
  let phase6 = phase6_services(state)?;
  let automation_id = parse_uuid(params, "automation_id")?;
  let workspace_id = parse_optional_uuid(params, "workspace_id")?;

  // Re-verify live Workspace Manager ACL on the owning workspace before
  // execution AND before idempotent replay.
  let owning_workspace_id = phase6
    .automation_authorize_manage(auth.user_id, workspace_id, automation_id)
    .await
    .map_err(map_phase6_error)?;

  let semantic = json!({
    "automation_id": automation_id,
    "workspace_id": owning_workspace_id,
  });
  let guard =
    match begin_mcp_idempotency_with_payload("automation_disable", params, Some(&semantic), auth, state).await? {
      Ok(guard) => guard,
      Err(replay) => return Ok(replay),
    };

  let result = async {
    let disabled = service
      .disable_automation(auth.user_id, automation_id)
      .await
      .map_err(write_error)?;
    let detail = redact_automation_detail(disabled);
    Ok(mcp_json_response(json!({ "automation": detail })))
  }
  .await;
  finish_or_abort_mcp_write(guard, state, auth, result).await
}

// ─── Helpers ─────────────────────────────────────────────────────────────────

fn automation_service(state: &McpToolState) -> Result<&WorkspaceAutomationService, (i32, String)> {
  state
    .workspace_automation_service
    .as_deref()
    .ok_or_else(|| (-32002, "Workspace Automation capability is unavailable".to_owned()))
}

fn phase6_services(state: &McpToolState) -> Result<Arc<dyn McpPhase6CalendarAutomationServices>, (i32, String)> {
  state.phase6_cal_auto_services.clone().ok_or_else(|| {
    (
      -32002,
      "Workspace Automation Phase 6 capability is unavailable".to_owned(),
    )
  })
}

async fn assert_workspace_manager_acl(
  state: &McpToolState,
  user_id: Uuid,
  workspace_id: Uuid,
) -> Result<(), (i32, String)> {
  let role = state
    .permission_service
    .get_effective_workspace_role(user_id, workspace_id)
    .await
    .map_err(|_| {
      (
        -32003,
        "MIX_AUTOMATION_FORBIDDEN: workspace automation mutation requires workspace manager permissions".to_owned(),
      )
    })?
    .unwrap_or(WorkspaceRole::External);

  if role >= WorkspaceRole::Manager {
    Ok(())
  } else {
    Err((
      -32003,
      "MIX_AUTOMATION_FORBIDDEN: workspace automation mutation requires workspace manager permissions".to_owned(),
    ))
  }
}

fn required_trimmed_string(params: &Value, key: &str, max_len: usize) -> Result<String, (i32, String)> {
  let raw = params
    .get(key)
    .and_then(Value::as_str)
    .ok_or_else(|| (-32602, format!("Missing required parameter: {key}")))?;
  let trimmed = raw.trim();
  if trimmed.is_empty() {
    return Err((-32602, format!("{key} must not be empty")));
  }
  if trimmed.len() > max_len {
    return Err((-32602, format!("{key} must not exceed {max_len} characters")));
  }
  Ok(trimmed.to_string())
}

fn optional_trimmed_string(params: &Value, key: &str, max_len: usize) -> Result<Option<String>, (i32, String)> {
  match params.get(key) {
    None | Some(Value::Null) => Ok(None),
    Some(Value::String(raw)) => {
      let trimmed = raw.trim();
      if trimmed.is_empty() {
        return Ok(None);
      }
      if trimmed.len() > max_len {
        return Err((-32602, format!("{key} must not exceed {max_len} characters")));
      }
      Ok(Some(trimmed.to_string()))
    }
    Some(_) => Err((-32602, format!("{key} must be a string or null"))),
  }
}

fn parse_trigger(value: Option<&Value>) -> Result<WorkspaceAutomationTrigger, (i32, String)> {
  let obj = value
    .and_then(Value::as_object)
    .ok_or_else(|| (-32602, "Missing required object parameter: trigger".to_owned()))?;
  if let Some(unknown) = obj.keys().find(|key| {
    !matches!(
      key.as_str(),
      "trigger_type" | "database_id" | "field_id" | "select_option_id"
    )
  }) {
    return Err((-32602, format!("Unknown automation trigger parameter: {unknown}")));
  }
  let trigger_val = Value::Object(obj.clone());
  let trigger_type_str = trigger_val
    .get("trigger_type")
    .and_then(Value::as_str)
    .ok_or_else(|| (-32602, "trigger.trigger_type is required".to_owned()))?;
  let trigger_type = trigger_type_str
    .trim()
    .to_ascii_lowercase()
    .parse::<WorkspaceAutomationTriggerType>()
    .map_err(|()| {
      (
        -32602,
        "trigger.trigger_type must be one of row_created, row_updated, relation_changed, or status_select_changed"
          .to_owned(),
      )
    })?;
  let database_id = parse_uuid(&trigger_val, "database_id")?;
  let field_id = parse_optional_uuid(&trigger_val, "field_id")?;
  let select_option_id = optional_trimmed_string(&trigger_val, "select_option_id", 256)?;
  Ok(WorkspaceAutomationTrigger {
    trigger_type,
    database_id,
    field_id,
    select_option_id,
  })
}

fn parse_actions(value: Option<&Value>) -> Result<Vec<WorkspaceAutomationActionDefinition>, (i32, String)> {
  let items = value
    .and_then(Value::as_array)
    .ok_or_else(|| (-32602, "Missing required array parameter: actions".to_owned()))?;
  if items.is_empty() {
    return Err((-32602, "actions must contain at least one action".to_owned()));
  }
  if items.len() > MAX_AUTOMATION_ACTIONS {
    return Err((
      -32602,
      format!("actions must contain at most {MAX_AUTOMATION_ACTIONS} entries"),
    ));
  }
  let mut parsed = Vec::with_capacity(items.len());
  for (index, item) in items.iter().enumerate() {
    let obj = item
      .as_object()
      .ok_or_else(|| (-32602, "each automation action must be an object".to_owned()))?;
    if let Some(unknown) = obj.keys().find(|key| !matches!(key.as_str(), "position" | "config")) {
      return Err((-32602, format!("Unknown automation action parameter: {unknown}")));
    }
    let position = match obj.get("position") {
      None => index as i32,
      Some(val) => {
        let pos = val
          .as_i64()
          .ok_or_else(|| (-32602, "action.position must be an integer".to_owned()))?;
        if pos != index as i64 {
          return Err((
            -32602,
            "automation actions must have contiguous 0-based positions".to_owned(),
          ));
        }
        pos as i32
      }
    };
    let config_val = obj
      .get("config")
      .ok_or_else(|| (-32602, "action.config is required".to_owned()))?;
    let config = parse_action_config(config_val)?;
    parsed.push(WorkspaceAutomationActionDefinition { position, config });
  }
  Ok(parsed)
}

fn parse_action_config(value: &Value) -> Result<WorkspaceAutomationActionConfig, (i32, String)> {
  let obj = value
    .as_object()
    .ok_or_else(|| (-32602, "action.config must be an object".to_owned()))?;
  let kind = obj
    .get("kind")
    .and_then(Value::as_str)
    .ok_or_else(|| (-32602, "action.config.kind is required".to_owned()))?;
  match kind {
    "create_row" => {
      if let Some(unknown) = obj
        .keys()
        .find(|key| !matches!(key.as_str(), "kind" | "database_id" | "title_template" | "cells"))
      {
        return Err((-32602, format!("Unknown create_row config parameter: {unknown}")));
      }
      let database_id = parse_uuid(value, "database_id")?;
      let title_template = optional_trimmed_string(value, "title_template", MAX_TEMPLATE_LEN)?;
      let cells = match obj.get("cells") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => {
          if items.len() > MAX_ACTION_CELLS {
            return Err((
              -32602,
              format!("create_row cells must contain at most {MAX_ACTION_CELLS} entries"),
            ));
          }
          let mut parsed_cells = Vec::with_capacity(items.len());
          for cell in items {
            let cell_obj = cell
              .as_object()
              .ok_or_else(|| (-32602, "each create_row cell must be an object".to_owned()))?;
            if cell_obj.keys().any(|k| !matches!(k.as_str(), "field_id" | "value")) {
              return Err((
                -32602,
                "create_row cell objects may only contain field_id and value".to_owned(),
              ));
            }
            let field_id = parse_uuid(cell, "field_id")?;
            let cell_value = parse_mcp_cell_value(cell.get("value"))?;
            parsed_cells.push(WorkspaceAutomationCellInput {
              field_id,
              value: cell_value,
            });
          }
          parsed_cells
        }
        Some(_) => return Err((-32602, "create_row cells must be an array".to_owned())),
      };
      Ok(WorkspaceAutomationActionConfig::CreateRow {
        database_id,
        title_template,
        cells,
      })
    }
    "update_cell" => {
      if let Some(unknown) = obj
        .keys()
        .find(|key| !matches!(key.as_str(), "kind" | "row_id" | "field_id" | "value"))
      {
        return Err((-32602, format!("Unknown update_cell config parameter: {unknown}")));
      }
      let row_id = parse_uuid(value, "row_id")?;
      let field_id = parse_uuid(value, "field_id")?;
      let cell_value = parse_mcp_cell_value(value.get("value"))?;
      Ok(WorkspaceAutomationActionConfig::UpdateCell {
        row_id,
        field_id,
        value: cell_value,
      })
    }
    "create_linked_document" => {
      if let Some(unknown) = obj
        .keys()
        .find(|key| !matches!(key.as_str(), "kind" | "title_template" | "relation_field_id"))
      {
        return Err((
          -32602,
          format!("Unknown create_linked_document config parameter: {unknown}"),
        ));
      }
      let title_template = required_trimmed_string(value, "title_template", MAX_TEMPLATE_LEN)?;
      let relation_field_id = parse_optional_uuid(value, "relation_field_id")?;
      Ok(WorkspaceAutomationActionConfig::CreateLinkedDocument {
        title_template,
        relation_field_id,
        source: None,
      })
    }
    "notify_webhook" => {
      if let Some(unknown) = obj
        .keys()
        .find(|key| !matches!(key.as_str(), "kind" | "url" | "secret_ref"))
      {
        return Err((-32602, format!("Unknown notify_webhook config parameter: {unknown}")));
      }
      let url = required_trimmed_string(value, "url", MAX_WEBHOOK_URL_LEN)?;
      let parsed_url =
        url::Url::parse(&url).map_err(|_| (-32602, "notify_webhook url must be a valid URL".to_owned()))?;
      if !matches!(parsed_url.scheme(), "http" | "https") {
        return Err((-32602, "notify_webhook url must use http or https scheme".to_owned()));
      }
      let secret_ref = optional_trimmed_string(value, "secret_ref", MAX_SECRET_REF_LEN)?;
      Ok(WorkspaceAutomationActionConfig::NotifyWebhook { url, secret_ref })
    }
    _ => Err((
      -32602,
      "action.config.kind must be one of create_row, update_cell, create_linked_document, or notify_webhook".to_owned(),
    )),
  }
}

fn bounded_number(params: &Value, key: &str, default: i64, min: i64, max: i64) -> Result<i64, (i32, String)> {
  let value = parse_optional_i64(params, key)?.unwrap_or(default);
  if params.get(key).is_some_and(Value::is_null) || !(min..=max).contains(&value) {
    return Err((-32602, format!("{key} is outside its integer bounds")));
  }
  Ok(value)
}

fn read_error(error: WorkspaceAutomationServiceError) -> (i32, String) {
  match error.code {
    application::ERR_AUTOMATION_FORBIDDEN => (
      -32003,
      "MIX_AUTOMATION_FORBIDDEN: Workspace Automation read is forbidden".into(),
    ),
    application::ERR_AUTOMATION_NOT_FOUND => (-32004, "MIX_AUTOMATION_NOT_FOUND: Automation run not found".into()),
    _ => (-32002, "Workspace Automation capability is unavailable".into()),
  }
}

fn write_error(error: WorkspaceAutomationServiceError) -> (i32, String) {
  match error.code {
    application::ERR_AUTOMATION_FORBIDDEN => (-32003, format!("{}: {}", error.code, error.message)),
    application::ERR_AUTOMATION_NOT_FOUND => (-32004, format!("{}: {}", error.code, error.message)),
    application::ERR_AUTOMATION_TRIGGER_INVALID | application::ERR_AUTOMATION_ACTION_INVALID => {
      (-32602, format!("{}: {}", error.code, error.message))
    }
    application::ERR_AUTOMATION_IDEMPOTENCY_CONFLICT | application::ERR_AUTOMATION_RATE_LIMITED => {
      (-32009, format!("{}: {}", error.code, error.message))
    }
    _ => (-32002, "Workspace Automation capability is unavailable".into()),
  }
}

fn map_phase6_error(error: McpPhase6CalAutoError) -> (i32, String) {
  match error {
    McpPhase6CalAutoError::InvalidInput(msg) => (-32602, msg),
    McpPhase6CalAutoError::Forbidden(msg) => (-32003, msg),
    McpPhase6CalAutoError::NotFound(msg) => (-32004, msg),
    McpPhase6CalAutoError::Conflict(msg) => (-32009, msg),
    McpPhase6CalAutoError::TooLarge(msg) if msg.starts_with("RESULT_TOO_LARGE:") => (-32009, msg),
    McpPhase6CalAutoError::TooLarge(msg) => (-32009, format!("RESULT_TOO_LARGE: {msg}")),
    McpPhase6CalAutoError::Unavailable(msg) | McpPhase6CalAutoError::Internal(msg) => (-32002, msg),
  }
}

fn safe_automation(automation: WorkspaceAutomation) -> Value {
  json!({"id":automation.id,"workspaceId":automation.workspace_id,"name":automation.name,"status":automation.status.as_str(),
    "triggerType":automation.trigger.trigger_type.as_str(),"databaseId":automation.trigger.database_id,"fieldId":automation.trigger.field_id,
    "actionTypes":automation.actions.iter().map(|action|action.config.action_type().as_str()).collect::<Vec<_>>(),
    "createdBy":automation.created_by,"updatedBy":automation.updated_by,"createdAt":automation.created_at,"updatedAt":automation.updated_at})
}

/// Error messages may contain webhook URLs or action content. Keep known public
/// codes and a static summary; unknown persisted strings are never echoed.
fn safe_run(run: WorkspaceAutomationRun) -> Value {
  let (code, summary) = application::safe_error_projection(&run);
  let (origin, request_id) = match &run.origin {
    WorkspaceAutomationRunOrigin::Rule => ("rule", None),
    WorkspaceAutomationRunOrigin::RecurringTask { .. } => ("recurring_task", None),
    WorkspaceAutomationRunOrigin::CalendarProtocol { .. } => ("calendar_protocol", None),
    WorkspaceAutomationRunOrigin::WorkspaceSetup { request_id, .. } => ("workspace_setup", Some(*request_id)),
    WorkspaceAutomationRunOrigin::ConfirmedContextDocuments { request_id, .. } => {
      ("confirmed_request", Some(*request_id))
    }
    WorkspaceAutomationRunOrigin::TaskMaintenance { request_id, .. } => ("task_maintenance", Some(*request_id)),
    WorkspaceAutomationRunOrigin::TaskHandover { request_id, .. } => ("task_handover", Some(*request_id)),
    WorkspaceAutomationRunOrigin::DocumentReview { request_id, .. } => ("document_review", Some(*request_id)),
  };
  json!({"id":run.id,"automationId":run.automation_id,"workspaceId":run.workspace_id,"jobId":run.job_id,
    "origin":origin,"requestId":request_id,
    "triggerType":run.trigger_type.map(|kind|kind.as_str()),"status":run.status.as_str(),"attemptCount":run.attempt_count,
    "errorCode":code,"errorSummary":summary,"deadLetter":run.dead_letter,"queuedAt":run.queued_at,"startedAt":run.started_at,"finishedAt":run.finished_at})
}
