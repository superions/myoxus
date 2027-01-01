// SPDX-License-Identifier: AGPL-3.0-or-later
//! MCP template suggestions, workspace template reconcile, PDF template listing, and automation run control handlers.

use serde_json::{Value, json};

use myoxus_application::template_registry::suggestions::{TemplateSuggestionRequest, TemplateSuggestionSurface};
use myoxus_domain::workspace_automation::WorkspaceAutomationRun;

use crate::auth::McpAuthContext;

use super::McpToolState;
use super::shared::{
  begin_mcp_idempotency, check_workspace_membership, finish_or_abort_mcp_write, mcp_i64_param, mcp_json_response,
  parse_optional_string, parse_optional_uuid, parse_uuid, require_mcp_scope, required_string,
  resolve_external_document_for_mcp,
};

pub(super) async fn template_suggestions(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  require_mcp_scope(auth, "read:templates")?;
  let suggestions = state.template_suggestions.as_ref().ok_or_else(|| {
    (
      -32002,
      "Template Suggestions service is not enabled on this MCP server".to_string(),
    )
  })?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  let current_doc_id = match parse_optional_string(params, "current_external_id")? {
    Some(external_id) => Some(
      resolve_external_document_for_mcp(&state.doc_service, workspace_id, &external_id)
        .await?
        .internal_id,
    ),
    None => None,
  };
  let request = TemplateSuggestionRequest {
    workspace_id,
    user_id: Some(auth.user_id),
    surface: parse_template_surface(params)?,
    locale: params
      .get("locale")
      .and_then(Value::as_str)
      .unwrap_or("en")
      .trim()
      .to_string(),
    client_version: mcp_i64_param(params, "client_version", 1).max(0) as u32,
    document_type_id: parse_optional_uuid(params, "document_type_id")?,
    status_id: parse_optional_uuid(params, "status_id")?,
    classification_id: parse_optional_uuid(params, "classification_id")?,
    mode: parse_optional_string(params, "mode")?,
    collection_id: parse_optional_uuid(params, "collection_id")?,
    current_doc_id,
    first: Some(mcp_i64_param(params, "first", 8).clamp(1, 20) as usize),
    after: parse_optional_string(params, "after")?,
    library: None,
  };
  let result = suggestions
    .suggest(request)
    .await
    .map_err(|error| (-32002, format!("{}: {}", error.code(), error)))?;
  Ok(mcp_json_response(json!({
    "items": result.items.into_iter().map(template_suggestion_item_json).collect::<Vec<_>>(),
    "emptyDocumentAllowed": result.empty_document_allowed,
    "reconcileRequired": result.reconcile_required,
    "stale": result.stale,
    "hasNextPage": result.has_next_page,
    "endCursor": result.end_cursor,
  })))
}

pub(super) async fn automation_run_retry(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  require_mcp_scope(auth, "write:automations")?;
  crate::idempotency::validate_required_key(params)?;
  let service = state.workspace_automation_service.as_ref().ok_or_else(|| {
    (
      -32002,
      "Workspace Automation service is not enabled on this MCP server".to_string(),
    )
  })?;
  let run_id = parse_uuid(params, "run_id")?;
  service
    .authorize_run_retry(auth.user_id, run_id)
    .await
    .map_err(|error| (-32002, format!("{}: {}", error.code, error.message)))?;
  let guard = match begin_mcp_idempotency("automation_run_retry", params, auth, state).await? {
    Ok(guard) => guard,
    Err(response) => return Ok(response),
  };
  let result = async {
    let outcome = service
      .retry_run(auth.user_id, run_id)
      .await
      .map_err(|error| (-32002, format!("{}: {}", error.code, error.message)))?;
    Ok(mcp_json_response(json!({
      "run": automation_run_json(outcome.run),
      "jobId": outcome.job_id
    })))
  }
  .await;
  finish_or_abort_mcp_write(guard, state, auth, result).await
}

/// Authorization is repeated before idempotent replay as well as the native stop.
pub(super) async fn automation_run_stop(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  require_mcp_scope(auth, "write:automations")?;
  crate::idempotency::validate_required_key(params)?;
  let service = state.workspace_automation_service.as_ref().ok_or_else(|| {
    (
      -32002,
      "Workspace Automation service is not enabled on this MCP server".to_string(),
    )
  })?;
  let run_id = parse_uuid(params, "run_id")?;
  service
    .authorize_run_stop(auth.user_id, run_id)
    .await
    .map_err(|error| (-32002, format!("{}: {}", error.code, error.message)))?;
  let guard = match begin_mcp_idempotency("automation_run_stop", params, auth, state).await? {
    Ok(guard) => guard,
    Err(response) => return Ok(response),
  };
  let result = service
    .stop_run(auth.user_id, run_id)
    .await
    .map(|run| mcp_json_response(json!({"run":automation_run_json(run)})))
    .map_err(|error| (-32002, format!("{}: {}", error.code, error.message)));
  finish_or_abort_mcp_write(guard, state, auth, result).await
}

// ─── pdf_template_list ───────────────────────────────────────────────────────

/// MCP tool: list PDF-Export V2 templates assigned to the workspace.
///
/// Read-only. Returns the same view as the
/// `availablePdfTemplates(workspaceId)` GraphQL query — slug, name,
/// version, schema_version, capabilities JSON, and the `is_default`
/// flag pulled from the workspace assignment row. Soft-deleted /
/// orphan-assignment templates are silently skipped (the GraphQL
/// surface does the same).
///
/// Authz: caller must be a workspace member with `read:workspaces`
/// scope. Non-members get `-32003 Forbidden`.
///
/// `P-PDF-TPL-27-01` + `P-PDF-TPL-27-03`.
pub(super) async fn pdf_template_list(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  if !auth.has_scope("read:workspaces") {
    return Err((-32003, "Scope 'read:workspaces' required".to_string()));
  }
  let workspace_id = parse_uuid(params, "workspace_id")?;

  // Membership check first — non-members never see the templates.
  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;

  let (Some(template_repo), Some(assignment_repo)) =
    (state.pdf_template_repo.as_ref(), state.pdf_assignment_repo.as_ref())
  else {
    return Ok(json!({
      "content": [{"type": "text", "text": "PDF template registry is not enabled on this server."}]
    }));
  };

  let assignments = assignment_repo
    .list_for_workspace(workspace_id)
    .await
    .map_err(|e| (-32002, format!("pdf_template_list: list_for_workspace failed: {e}")))?;

  let mut items: Vec<Value> = Vec::with_capacity(assignments.len());
  for assignment in &assignments {
    let Some(tpl) = template_repo
      .get_by_id(assignment.template_id)
      .await
      .map_err(|e| (-32002, format!("pdf_template_list: get_by_id failed: {e}")))?
    else {
      // Orphan assignment: silently skip — same as the GraphQL
      // surface (templates are softly deleted out from under
      // assignment rows in some cleanup flows).
      tracing::debug!(template_id = %assignment.template_id, "pdf_template_list: skipping orphan assignment");
      continue;
    };
    if tpl.deleted_at.is_some()
      || !myoxus_application::pdf_export::is_pdf_template_manifest_engine_compatible(&tpl.manifest)
    {
      continue;
    }
    let capabilities = tpl
      .manifest
      .get("capabilities")
      .cloned()
      .unwrap_or_else(|| serde_json::Value::Object(Default::default()));
    items.push(json!({
      "id": tpl.id.to_string(),
      "slug": tpl.slug,
      "name": tpl.name,
      "version": tpl.version,
      "schemaVersion": tpl.schema_version,
      "capabilities": capabilities,
      "isDefault": assignment.is_default,
    }));
  }

  Ok(json!({
    "content": [{"type": "text", "text": serde_json::to_string_pretty(&json!({
      "workspaceId": workspace_id.to_string(),
      "templates": items,
    })).unwrap_or_default()}]
  }))
}

// ─── Template tools (P125-TPL-S-10) ──────────────────────────────────────────

pub(super) async fn template_list_for_workspace(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  if !auth.has_scope("read:workspaces") {
    return Err((-32003, "Scope 'read:workspaces' required".to_string()));
  }
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let locale = params
    .get("locale")
    .and_then(|v| v.as_str())
    .unwrap_or("en")
    .to_string();

  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;

  let Some(tpl) = &state.template_registry else {
    return Ok(json!({ "content": [{"type": "text", "text": "Template registry is not enabled."}] }));
  };

  let entries = tpl
    .query_builtin_reconcile_slugs(workspace_id, &locale)
    .await
    .map_err(|e| (-32002, format!("template_list_for_workspace failed: {e}")))?;

  let items: Vec<Value> = entries
    .iter()
    .map(|e| {
      let needs_rebuild = e
        .current_instance
        .as_ref()
        .map(|i| i.applied_hash.as_deref() != Some(e.expected_hash.as_str()))
        .unwrap_or(true);
      json!({
        "slug": e.slug,
        "builderVersion": e.builder_version,
        "expectedHash": e.expected_hash,
        "hasInstance": e.current_instance.is_some(),
        "needsRebuild": needs_rebuild,
        "provisioningMode": format!("{:?}", e.provisioning_mode),
      })
    })
    .collect();

  Ok(json!({
    "content": [{"type": "text", "text": serde_json::to_string_pretty(&json!({
      "workspaceId": workspace_id,
      "locale": locale,
      "templates": items,
    })).unwrap_or_default()}]
  }))
}

pub(super) async fn template_request_reconcile(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  if !auth.has_scope("read:workspaces") {
    return Err((-32003, "Scope 'read:workspaces' required".to_string()));
  }
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let locale = params
    .get("locale")
    .and_then(|v| v.as_str())
    .unwrap_or("en")
    .to_string();

  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;

  let Some(tpl) = &state.template_registry else {
    return Ok(json!({ "content": [{"type": "text", "text": "Template registry is not enabled."}] }));
  };

  let entries = tpl
    .query_builtin_reconcile_slugs(workspace_id, &locale)
    .await
    .map_err(|e| (-32002, format!("query_builtin_reconcile_slugs failed: {e}")))?;

  let stale_count = entries
    .iter()
    .filter(|e| {
      e.current_instance
        .as_ref()
        .map(|i| i.applied_hash.as_deref() != Some(e.expected_hash.as_str()))
        .unwrap_or(true)
    })
    .count();

  Ok(json!({
    "content": [{"type": "text", "text": serde_json::to_string_pretty(&json!({
      "workspaceId": workspace_id,
      "locale": locale,
      "totalTemplates": entries.len(),
      "staleOrMissing": stale_count,
      "message": if stale_count > 0 {
        format!(
          "{stale_count} builtin template instance(s) are missing or stale; this read-only diagnostic made no changes."
        )
      } else {
        "No builtin template instance is missing or stale; this read-only diagnostic made no changes.".to_string()
      }
    })).unwrap_or_default()}]
  }))
}

pub(super) fn parse_template_surface(params: &Value) -> Result<TemplateSuggestionSurface, (i32, String)> {
  match required_string(params, "surface")?.as_str() {
    "sidebar_new_page" | "sidebarNewPage" => Ok(TemplateSuggestionSurface::SidebarNewPage),
    "all_pages_new_page" | "allPagesNewPage" => Ok(TemplateSuggestionSurface::AllPagesNewPage),
    "collection_new_page" | "collectionNewPage" => Ok(TemplateSuggestionSurface::CollectionNewPage),
    "database_row_template" | "databaseRowTemplate" => Ok(TemplateSuggestionSurface::DatabaseRowTemplate),
    "starter_bar" | "starterBar" => Ok(TemplateSuggestionSurface::StarterBar),
    "journal_onboarding" | "journalOnboarding" => Ok(TemplateSuggestionSurface::JournalOnboarding),
    "journal_sidebar_footer" | "journalSidebarFooter" => Ok(TemplateSuggestionSurface::JournalSidebarFooter),
    _ => Err((-32602, "unsupported template suggestion surface".to_string())),
  }
}

pub(super) fn template_suggestion_item_json(
  item: myoxus_application::template_registry::suggestions::TemplateSuggestionItem,
) -> Value {
  json!({
    "templateId": item.template_id,
    "templateDocId": item.template_doc_id,
    "slug": item.slug,
    "title": item.title,
    "description": item.description,
    "category": item.category,
    "tags": item.tags,
    "score": item.score,
    "reasons": item.reasons.into_iter().map(|reason| format!("{reason:?}")).collect::<Vec<_>>(),
    "instanceState": item.instance_state,
    "available": item.available,
  })
}

pub(super) fn automation_run_json(run: WorkspaceAutomationRun) -> Value {
  use myoxus_domain::workspace_automation::WorkspaceAutomationRunOrigin;
  let (code, summary) = myoxus_application::workspace_automation::safe_error_projection(&run);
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
  // Preserve routing facts; accepted inputs and stored error bodies are private.
  let event = run.trigger_event.as_ref().map(|event| {
    json!({
      "workspaceId":run.workspace_id,"databaseId":event.database_id,"rowId":event.row_id,
      "triggerType":event.trigger_type,"fieldId":event.field_id,"occurredAt":event.occurred_at
    })
  });
  json!({
    "id":run.id,"automationId":run.automation_id,"workspaceId":run.workspace_id,
    "origin":origin,"requestId":request_id,
    "triggerType":run.trigger_type.map(|kind|kind.as_str()),"triggerEvent":event,
    "status":run.status.as_str(),"attemptCount":run.attempt_count,
    "errorCode":code,"errorMessage":summary,"deadLetter":run.dead_letter,
    "queuedAt":run.queued_at,"startedAt":run.started_at,"finishedAt":run.finished_at,
  })
}
