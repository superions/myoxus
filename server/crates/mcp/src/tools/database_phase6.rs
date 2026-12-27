// SPDX-License-Identifier: AGPL-3.0-or-later
//! MCP Phase 6 Database operational parity, Workspace Tasks, Task Recurrence,
//! Row Content Documents, Starter/Row Templates, and Row Reminders (`MCP-FC-20`).
//!
//! All new write tools enforce:
//! - Live scope + workspace/database/document ACL before execution AND replay
//! - Required `idempotency_key` via `begin_mcp_idempotency_with_payload`
//! - Bounded payload & response sizes
//! - Zero new scopes (reuses `read:databases`, `write:databases`, `read:templates`, `write:docs`)

use std::collections::{BTreeMap, HashMap, HashSet};
use std::str::FromStr;

use chrono::{DateTime, Utc};
use myoxus_application::database::editing::capture::{DatabaseTaskCaptureInput, ERR_CAPTURE_REQUEST_CONFLICT};
use myoxus_application::database::editing::templates::{CreateDatabaseRowTemplate, UpdateDatabaseRowTemplate};
use myoxus_application::database::{
  CreateDatabaseFromTemplate, CreateDatabaseProject, DatabaseRowGroupSummary, DatabaseServiceError, ERR_BULK_CONFLICT,
  ERR_CELL_CONFLICT, ERR_DATABASE_CONFLICT, ERR_FIELD_CONFLICT, ERR_FORBIDDEN, ERR_NOT_FOUND, ERR_REMINDER_NOT_FOUND,
  ERR_ROW_CONFLICT, ERR_ROW_TEMPLATE_FORBIDDEN, ERR_ROW_TEMPLATE_NOT_FOUND, ERR_STORAGE, ERR_VIEW_CONFLICT,
};
use myoxus_application::mcp::phase6_database::{
  RecurrenceRuleInputDto, TaskRecurrenceConfigureInput, TaskRecurrenceControlAction, TaskRecurrenceControlInput,
  TaskRecurrenceRecipeInputDto,
};
use myoxus_domain::database::{
  DatabaseBulkCellIntent, DatabaseBulkCellUpdate, DatabaseBulkPositionUpdate, DatabaseBulkRowPatch,
  DatabaseCsvImportOptions, DatabaseProjectOptionPreset, DatabaseProjectStructurePreset, DatabaseRowKind,
  DatabaseStarterTemplateCategory, DatabaseStatusGroup, DatabaseTaskDuePreset, DatabaseTaskLifecycle,
  DatabaseTaskMoveInput, DatabaseTaskMoveSelection, DatabaseTaskScope, DatabaseTaskSort, DatabaseTasksQuery,
};
use myoxus_domain::database_activity::{DatabaseActivityEventType, DatabaseActivityFilter};
use myoxus_domain::permission::{DocAction, WorkspaceAction};
use serde_json::{Value, json};
use uuid::Uuid;

use super::database::{bounded_schema_response, parse_optional_schedule_window, schema_arguments};
use super::database_assistants::{map_phase6_error, phase6_service};
use super::{
  McpAuthContext, McpToolState, assert_doc_permission, assert_workspace_permission, begin_mcp_idempotency_with_payload,
  bounded_integer, check_workspace_membership, database_services, finish_or_abort_mcp_write, mcp_json_response,
  mcp_result_nested_string, parse_mcp_cell_value, parse_mcp_cell_value_map, parse_mcp_import_content,
  parse_mcp_initial_cells, parse_optional_i64, parse_optional_string, parse_optional_string_patch, parse_optional_uuid,
  parse_uuid, preflight_database_write, require_mcp_database_scope, require_mcp_scope, required_string,
  resolve_doc_in_workspace, resolve_external_document_for_mcp, resolve_external_document_ids_for_mcp, sha256_hex,
  with_internal_document_identity,
};

type HandlerError = (i32, String);

const MAX_BULK_ROWS: usize = 500;
const MAX_BULK_PATCH_ROWS: usize = 200;
const MAX_BULK_PATCH_CELLS: usize = 1000;

fn map_db_error(error: DatabaseServiceError) -> HandlerError {
  let msg = format!("{}: {}", error.code, error.message);
  match error.code {
    ERR_NOT_FOUND | ERR_ROW_TEMPLATE_NOT_FOUND | ERR_REMINDER_NOT_FOUND => (-32004, msg),
    ERR_FORBIDDEN | ERR_ROW_TEMPLATE_FORBIDDEN => (-32003, msg),
    ERR_DATABASE_CONFLICT
    | ERR_ROW_CONFLICT
    | ERR_FIELD_CONFLICT
    | ERR_VIEW_CONFLICT
    | ERR_CELL_CONFLICT
    | ERR_BULK_CONFLICT
    | ERR_CAPTURE_REQUEST_CONFLICT => (-32010, msg),
    ERR_STORAGE => (-32002, msg),
    _ => (-32602, msg),
  }
}

// ─── Read Tools (8) ──────────────────────────────────────────────────────────

#[tracing::instrument(skip_all)]
pub(super) async fn row_groups_list(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_database_scope(auth, false)?;
  schema_arguments(
    params,
    &["database_id", "view_id", "search", "schedule_window", "locale"],
    state,
  )?;
  let services = database_services(state)?;
  let database_id = parse_uuid(params, "database_id")?;
  let view_id = parse_uuid(params, "view_id")?;
  let search = parse_optional_string(params, "search")?;
  let schedule_window = parse_optional_schedule_window(params)?;
  let locale = parse_optional_string(params, "locale")?;

  let groups = services
    .views
    .list_row_groups(
      auth.user_id,
      database_id,
      view_id,
      search,
      schedule_window,
      locale.as_deref(),
    )
    .await
    .map_err(map_db_error)?;
  let groups_json = groups.iter().map(project_row_group_summary).collect::<Vec<_>>();
  bounded_schema_response(
    json!({
      "databaseId": database_id,
      "viewId": view_id,
      "groups": groups_json,
    }),
    state,
    false,
  )
}

fn project_row_group_summary(group: &DatabaseRowGroupSummary) -> Value {
  json!({
    "key": group.key,
    "label": group.label,
    "rowCount": group.row_count,
    "groups": group.groups.iter().map(project_row_group_summary).collect::<Vec<_>>(),
  })
}

#[tracing::instrument(skip_all)]
pub(super) async fn progress_get(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_database_scope(auth, false)?;
  schema_arguments(params, &["database_id", "view_id"], state)?;
  let services = database_services(state)?;
  let database_id = parse_uuid(params, "database_id")?;
  let view_id = parse_uuid(params, "view_id")?;

  let summary = services
    .views
    .progress_summary(auth.user_id, database_id, view_id)
    .await
    .map_err(map_db_error)?;
  let groups = summary
    .groups
    .into_iter()
    .map(|g| {
      json!({
        "key": g.key,
        "label": g.label,
        "totalCount": g.total_count,
        "completedCount": g.completed_count,
        "incompleteCount": g.incomplete_count,
        "blockedCount": g.blocked_count,
        "overdueCount": g.overdue_count,
        "averageProgress": g.average_progress,
      })
    })
    .collect::<Vec<_>>();
  bounded_schema_response(
    json!({
      "databaseId": database_id,
      "progress": {
        "viewId": summary.view_id,
        "progressFieldId": summary.progress_field_id,
        "groupFieldId": summary.group_field_id,
        "totalCount": summary.total_count,
        "completedCount": summary.completed_count,
        "incompleteCount": summary.incomplete_count,
        "blockedCount": summary.blocked_count,
        "overdueCount": summary.overdue_count,
        "averageProgress": summary.average_progress,
        "groups": groups,
      },
    }),
    state,
    false,
  )
}

#[tracing::instrument(skip_all)]
pub(super) async fn activity_list(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_database_scope(auth, false)?;
  schema_arguments(
    params,
    &[
      "workspace_id",
      "database_id",
      "row_id",
      "actor_user_id",
      "event_types",
      "from",
      "to",
      "offset",
      "limit",
    ],
    state,
  )?;
  let services = database_services(state)?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let database_id = parse_optional_uuid(params, "database_id")?;
  let row_id = parse_optional_uuid(params, "row_id")?;
  let actor_user_id = parse_optional_uuid(params, "actor_user_id")?;
  let event_types = parse_activity_event_types(params)?;
  let from = parse_optional_rfc3339(params, "from")?;
  let to = parse_optional_rfc3339(params, "to")?;
  if let (Some(from), Some(to)) = (from, to)
    && from > to
  {
    return Err((-32602, "from must be less than or equal to to".into()));
  }
  let offset = bounded_integer(params, "offset", 0, 0, i32::MAX as i64)?;
  let limit = bounded_integer(params, "limit", 50, 1, 200)?;

  services
    .views
    .assert_workspace_read(auth.user_id, workspace_id)
    .await
    .map_err(map_db_error)?;
  if let Some(database_id) = database_id {
    let record = services
      .definition
      .get_database(auth.user_id, database_id)
      .await
      .map_err(map_db_error)?;
    if record.database.workspace_id != workspace_id {
      return Err((-32004, "MIX_DATABASE_NOT_FOUND: database not found".into()));
    }
  }

  let filter = DatabaseActivityFilter {
    workspace_id,
    database_id,
    row_id,
    actor_user_id,
    event_types,
    from,
    to,
  };
  let recorder = services.effects.activity_recorder();
  let entries = recorder
    .list(filter.clone(), offset, limit)
    .await
    .map_err(|err| (-32002, format!("Database activity list unavailable: {err}")))?;
  let total_count = recorder
    .count(filter)
    .await
    .map_err(|err| (-32002, format!("Database activity count unavailable: {err}")))?;
  let entries_json = entries
    .into_iter()
    .map(|entry| {
      json!({
        "id": entry.id,
        "workspaceId": entry.workspace_id,
        "databaseId": entry.database_id,
        "rowId": entry.row_id,
        "eventType": entry.event_type.as_str(),
        "actorUserId": entry.actor_user_id,
        "actorDisplayName": entry.actor_display_name,
        "payload": entry.payload,
        "createdAt": entry.created_at,
      })
    })
    .collect::<Vec<_>>();
  bounded_schema_response(
    json!({
      "workspaceId": workspace_id,
      "entries": entries_json,
      "totalCount": total_count,
      "offset": offset,
      "limit": limit,
    }),
    state,
    false,
  )
}

#[tracing::instrument(skip_all)]
pub(super) async fn csv_import_preview(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_database_scope(auth, false)?;
  schema_arguments(
    params,
    &[
      "workspace_id",
      "database_title",
      "content_text",
      "content_base64",
      "options",
    ],
    state,
  )?;
  let services = database_services(state)?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let database_title = required_string(params, "database_title")?;
  let content = parse_mcp_import_content(params)?;
  let options = parse_csv_import_options(params)?;

  let preview = services
    .import_export
    .preview_csv_import(auth.user_id, workspace_id, database_title, &content, options)
    .await
    .map_err(map_db_error)?;
  bounded_schema_response(
    json!({
      "workspaceId": workspace_id,
      "preview": preview,
    }),
    state,
    false,
  )
}

#[tracing::instrument(skip_all)]
pub(super) async fn starter_templates_list(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "read:templates")?;
  schema_arguments(params, &["workspace_id", "category"], state)?;
  let services = database_services(state)?;
  if let Some(workspace_id) = parse_optional_uuid(params, "workspace_id")? {
    services
      .views
      .assert_workspace_read(auth.user_id, workspace_id)
      .await
      .map_err(map_db_error)?;
  }
  let category_filter = match parse_optional_string(params, "category")? {
    None => None,
    Some(raw) => Some(
      DatabaseStarterTemplateCategory::from_str(&raw)
        .map_err(|_| (-32602, "category must be database or project".into()))?,
    ),
  };

  let summaries = services.definition.list_starter_templates().map_err(map_db_error)?;
  let templates = summaries
    .into_iter()
    .filter(|item| category_filter.is_none_or(|expected| item.category == expected))
    .map(|s| {
      json!({
        "id": s.id,
        "version": s.version,
        "digest": s.digest,
        "name": s.name,
        "nameKey": s.name_key,
        "description": s.description,
        "descriptionKey": s.description_key,
        "category": s.category.as_str(),
        "profileKind": s.profile_kind.as_str(),
        "defaultViewKinds": s.default_view_kinds,
        "sampleRowCount": s.sample_row_count,
        "defaultVariant": {
          "priority": s.default_variant.priority.as_str(),
          "complexity": s.default_variant.complexity.as_str(),
          "structure": s.default_variant.structure.as_str(),
        },
        "importMappings": s.import_mappings,
      })
    })
    .collect::<Vec<_>>();
  bounded_schema_response(json!({ "templates": templates }), state, false)
}

#[tracing::instrument(skip_all)]
pub(super) async fn workspace_tasks_list(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_database_scope(auth, false)?;
  schema_arguments(
    params,
    &[
      "workspace_id",
      "scope",
      "lifecycle",
      "sort",
      "project_ids",
      "assignee_id",
      "status_group",
      "due",
      "search",
      "blocked_only",
      "time_zone",
      "limit",
      "cursor",
    ],
    state,
  )?;
  let services = database_services(state)?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let scope = match parse_optional_string(params, "scope")?.as_deref() {
    None | Some("mine") => DatabaseTaskScope::Mine,
    Some("all") => DatabaseTaskScope::All,
    Some("following") => DatabaseTaskScope::Following,
    Some(_) => return Err((-32602, "scope must be mine, all, or following".into())),
  };
  let lifecycle = match parse_optional_string(params, "lifecycle")?.as_deref() {
    None | Some("open") => DatabaseTaskLifecycle::Open,
    Some("closed") => DatabaseTaskLifecycle::Closed,
    Some("all") => DatabaseTaskLifecycle::All,
    Some("trash") => DatabaseTaskLifecycle::Trash,
    Some(_) => return Err((-32602, "lifecycle must be open, closed, all, or trash".into())),
  };
  let sort = match parse_optional_string(params, "sort")?.as_deref() {
    None | Some("due") => DatabaseTaskSort::Due,
    Some("priority") => DatabaseTaskSort::Priority,
    Some("project") => DatabaseTaskSort::Project,
    Some("priority_project") | Some("priorityProject") => DatabaseTaskSort::PriorityProject,
    Some(_) => {
      return Err((
        -32602,
        "sort must be due, priority, project, or priority_project".into(),
      ));
    }
  };
  let project_ids = parse_optional_uuid_list(params, "project_ids", 500)?;
  let assignee_id = parse_optional_uuid(params, "assignee_id")?;
  let status_group = match params.get("status_group") {
    None | Some(Value::Null) => None,
    Some(value) => Some(
      serde_json::from_value::<DatabaseStatusGroup>(value.clone())
        .map_err(|_| (-32602, "invalid status_group".into()))?,
    ),
  };
  let due = match parse_optional_string(params, "due")?.as_deref() {
    None => None,
    Some("overdue") => Some(DatabaseTaskDuePreset::Overdue),
    Some("today") => Some(DatabaseTaskDuePreset::Today),
    Some("next_seven_days") | Some("nextSevenDays") => Some(DatabaseTaskDuePreset::NextSevenDays),
    Some("unscheduled") => Some(DatabaseTaskDuePreset::Unscheduled),
    Some(_) => {
      return Err((
        -32602,
        "due must be overdue, today, next_seven_days, or unscheduled".into(),
      ));
    }
  };
  let search = parse_optional_string(params, "search")?;
  let blocked_only = parse_optional_bool(params, "blocked_only", false)?;
  let time_zone = parse_optional_string(params, "time_zone")?.unwrap_or_else(|| "UTC".to_string());
  let limit = bounded_integer(params, "limit", 50, 1, 200)?;
  let cursor = parse_optional_string(params, "cursor")?;

  let page = services
    .views
    .list_workspace_tasks(
      auth.user_id,
      workspace_id,
      DatabaseTasksQuery {
        scope,
        lifecycle,
        sort,
        project_ids,
        assignee_id,
        status_group,
        due,
        search,
        blocked_only,
        time_zone,
      },
      Some(limit),
      cursor,
    )
    .await
    .map_err(map_db_error)?;
  let destinations = services
    .views
    .task_destinations(auth.user_id, workspace_id, 1, None)
    .await
    .map_err(map_db_error)?;
  let default_destination = destinations.default_destination.map(|dest| {
    json!({
      "databaseId": dest.database_id,
      "title": dest.title,
      "editRevision": dest.edit_revision,
      "schemaRevision": dest.managed_schema.schema_revision,
    })
  });
  bounded_schema_response(
    json!({
      "workspaceId": workspace_id,
      "defaultDestination": default_destination,
      "tasks": page.rows,
      "totalCount": page.total_count,
      "projectCount": page.project_count,
      "coverageComplete": page.coverage_complete,
      "statusOptions": page.status_options,
      "unavailableProjects": page.unavailable_projects,
      "nextCursor": page.next_cursor,
    }),
    state,
    false,
  )
}

#[tracing::instrument(skip_all)]
pub(super) async fn task_recurrence_list(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_database_scope(auth, false)?;
  schema_arguments(
    params,
    &["workspace_id", "series_id", "row_id", "after", "limit"],
    state,
  )?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let series_id = parse_optional_uuid(params, "series_id")?;
  let row_id = parse_optional_uuid(params, "row_id")?;
  let after = parse_optional_uuid(params, "after")?;
  let limit = bounded_integer(params, "limit", 20, 1, 50)? as u32;

  let items = phase6_service(state)?
    .task_recurrence_list(auth.user_id, workspace_id, series_id, row_id, after, limit)
    .await
    .map_err(map_phase6_error)?;
  bounded_schema_response(
    json!({
      "workspaceId": workspace_id,
      "series": items,
    }),
    state,
    false,
  )
}

#[tracing::instrument(skip_all)]
pub(super) async fn row_reminder_list(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_database_scope(auth, false)?;
  schema_arguments(params, &["database_id", "row_id", "field_id"], state)?;
  let services = database_services(state)?;
  let database_id = parse_uuid(params, "database_id")?;
  let row_id = parse_uuid(params, "row_id")?;
  let field_id = parse_uuid(params, "field_id")?;

  let reminders = services
    .reminders
    .list_database_row_reminders(auth.user_id, database_id, row_id, field_id)
    .await
    .map_err(map_db_error)?;
  bounded_schema_response(
    json!({
      "databaseId": database_id,
      "rowId": row_id,
      "fieldId": field_id,
      "reminders": reminders,
    }),
    state,
    false,
  )
}

// ─── Write Tools (17, ALL require idempotency_key + live ACL preflight) ──────

#[tracing::instrument(skip_all)]
pub(super) async fn rows_bulk_update(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_database_scope(auth, true)?;
  crate::idempotency::validate_required_key(params)?;
  schema_arguments(params, &["database_id", "patches", "idempotency_key"], state)?;
  let services = database_services(state)?;
  let database_id = parse_uuid(params, "database_id")?;
  let (patches, expected_revisions) = parse_bulk_row_patches(params)?;
  preflight_database_write(state, &services.definition, auth.user_id, database_id).await?;

  let semantic = json!({
    "database_id": database_id,
    "patches": params.get("patches"),
  });
  let guard = match begin_mcp_idempotency_with_payload(
    "database_rows_bulk_update",
    params,
    Some(&semantic),
    auth,
    state,
  )
  .await?
  {
    Ok(guard) => guard,
    Err(replay) => return Ok(replay),
  };

  let result = async {
    let outcome = if expected_revisions.is_empty() {
      services
        .editing
        .bulk_apply_cell_patches(auth.user_id, database_id, &patches)
        .await
    } else {
      services
        .editing
        .bulk_apply_cell_patches_with_precondition(auth.user_id, database_id, &patches, &expected_revisions, false)
        .await
    }
    .map_err(map_db_error)?;
    bounded_schema_response(json!({ "databaseId": database_id, "result": outcome }), state, true)
  }
  .await;
  finish_or_abort_mcp_write(guard, state, auth, result).await
}

#[tracing::instrument(skip_all)]
pub(super) async fn rows_bulk_delete(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  rows_bulk_lifecycle(params, auth, state, false).await
}

#[tracing::instrument(skip_all)]
pub(super) async fn rows_bulk_restore(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  rows_bulk_lifecycle(params, auth, state, true).await
}

async fn rows_bulk_lifecycle(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
  restore: bool,
) -> Result<Value, HandlerError> {
  require_mcp_database_scope(auth, true)?;
  crate::idempotency::validate_required_key(params)?;
  schema_arguments(
    params,
    &["database_id", "row_ids", "expected_edit_revisions", "idempotency_key"],
    state,
  )?;
  let services = database_services(state)?;
  let database_id = parse_uuid(params, "database_id")?;
  let row_ids = parse_required_unique_uuids(params, "row_ids", MAX_BULK_ROWS)?;
  let expected_revisions = parse_optional_row_revisions(params, "expected_edit_revisions")?;
  preflight_database_write(state, &services.definition, auth.user_id, database_id).await?;

  let tool_name = if restore {
    "database_rows_bulk_restore"
  } else {
    "database_rows_bulk_delete"
  };
  let semantic = json!({
    "database_id": database_id,
    "row_ids": row_ids,
    "expected_edit_revisions": params.get("expected_edit_revisions"),
  });
  let guard = match begin_mcp_idempotency_with_payload(tool_name, params, Some(&semantic), auth, state).await? {
    Ok(guard) => guard,
    Err(replay) => return Ok(replay),
  };

  let result = async {
    let outcome = match (restore, expected_revisions.is_empty()) {
      (true, true) => {
        services
          .editing
          .bulk_restore_rows(auth.user_id, database_id, &row_ids)
          .await
      }
      (true, false) => {
        services
          .editing
          .bulk_restore_rows_with_precondition(auth.user_id, database_id, &row_ids, &expected_revisions, false)
          .await
      }
      (false, true) => {
        services
          .editing
          .bulk_delete_rows(auth.user_id, database_id, &row_ids)
          .await
      }
      (false, false) => {
        services
          .editing
          .bulk_delete_rows_with_precondition(auth.user_id, database_id, &row_ids, &expected_revisions, false)
          .await
      }
    }
    .map_err(map_db_error)?;
    let payload = if restore {
      json!({ "databaseId": database_id, "restored": true, "result": outcome })
    } else {
      json!({ "databaseId": database_id, "deleted": true, "result": outcome })
    };
    bounded_schema_response(payload, state, true)
  }
  .await;
  finish_or_abort_mcp_write(guard, state, auth, result).await
}

#[tracing::instrument(skip_all)]
pub(super) async fn row_reorder(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_database_scope(auth, true)?;
  crate::idempotency::validate_required_key(params)?;
  schema_arguments(
    params,
    &[
      "database_id",
      "row_id",
      "position",
      "expected_edit_revision",
      "positions",
      "expected_edit_revisions",
      "idempotency_key",
    ],
    state,
  )?;
  let services = database_services(state)?;
  let database_id = parse_uuid(params, "database_id")?;
  let single_row = parse_optional_uuid(params, "row_id")?;
  let single_position = parse_optional_i32(params, "position", 0)?;
  let expected_single_rev = parse_optional_positive_i64(params, "expected_edit_revision")?;
  let batch_positions = parse_optional_position_updates(params)?;
  let expected_batch_revs = parse_optional_row_revisions(params, "expected_edit_revisions")?;

  let is_single = single_row.is_some() || single_position.is_some();
  let is_batch = !batch_positions.is_empty();
  if is_single == is_batch {
    return Err((
      -32602,
      "Provide either (row_id and position) or non-empty positions, not both".into(),
    ));
  }
  if is_single && (single_row.is_none() || single_position.is_none()) {
    return Err((-32602, "Single-row reorder requires both row_id and position".into()));
  }

  preflight_database_write(state, &services.definition, auth.user_id, database_id).await?;

  let semantic = json!({
    "database_id": database_id,
    "row_id": single_row,
    "position": single_position,
    "expected_edit_revision": expected_single_rev,
    "positions": params.get("positions"),
    "expected_edit_revisions": params.get("expected_edit_revisions"),
  });
  let guard =
    match begin_mcp_idempotency_with_payload("database_row_reorder", params, Some(&semantic), auth, state).await? {
      Ok(guard) => guard,
      Err(replay) => return Ok(replay),
    };

  let result = async {
    if let (Some(row_id), Some(position)) = (single_row, single_position) {
      let row = services
        .editing
        .update_row_position_with_precondition(auth.user_id, database_id, row_id, position, expected_single_rev, false)
        .await
        .map_err(map_db_error)?;
      bounded_schema_response(
        json!({ "databaseId": database_id, "row": row, "result": Value::Null }),
        state,
        true,
      )
    } else {
      let outcome = if expected_batch_revs.is_empty() {
        services
          .editing
          .bulk_update_row_positions(auth.user_id, database_id, &batch_positions)
          .await
      } else {
        services
          .editing
          .bulk_update_row_positions_with_precondition(
            auth.user_id,
            database_id,
            &batch_positions,
            &expected_batch_revs,
            false,
          )
          .await
      }
      .map_err(map_db_error)?;
      bounded_schema_response(
        json!({ "databaseId": database_id, "row": Value::Null, "result": outcome }),
        state,
        true,
      )
    }
  }
  .await;
  finish_or_abort_mcp_write(guard, state, auth, result).await
}

#[tracing::instrument(skip_all)]
pub(super) async fn row_content_doc_manage(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  // Dual-scope requirement: write:databases AND write:docs.
  require_mcp_database_scope(auth, true)?;
  require_mcp_scope(auth, "write:docs")?;
  crate::idempotency::validate_required_key(params)?;
  schema_arguments(
    params,
    &[
      "database_id",
      "row_id",
      "action",
      "external_id",
      "expected_edit_revision",
      "idempotency_key",
    ],
    state,
  )?;

  let services = database_services(state)?;
  let database_id = parse_uuid(params, "database_id")?;
  let row_id = parse_uuid(params, "row_id")?;
  let action = required_string(params, "action")?;
  if !matches!(action.as_str(), "create" | "attach" | "detach" | "promote") {
    return Err((-32602, "action must be create, attach, detach, or promote".into()));
  }
  let expected_edit_revision = parse_required_positive_i64(params, "expected_edit_revision")?;
  let external_id = parse_optional_string(params, "external_id")?;
  if action == "attach" && external_id.is_none() {
    return Err((-32602, "attach action requires external_id".into()));
  }
  if action != "attach" && external_id.is_some() {
    return Err((-32602, "external_id is only accepted when action is attach".into()));
  }

  // Live database & document ACL checks precede BOTH execution and replay.
  let database = services
    .definition
    .get_database(auth.user_id, database_id)
    .await
    .map_err(map_db_error)?;
  let workspace_id = database.database.workspace_id;
  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::CreateDoc).await?;
  let resolved_attach = if let Some(ext_id) = external_id.as_deref() {
    let resolved = resolve_external_document_for_mcp(&state.doc_service, workspace_id, ext_id).await?;
    resolve_doc_in_workspace(&state.doc_service, workspace_id, resolved.internal_id).await?;
    assert_doc_permission(state, auth.user_id, workspace_id, resolved.internal_id, DocAction::Read).await?;
    Some(resolved)
  } else {
    None
  };

  let semantic = json!({
    "database_id": database_id,
    "row_id": row_id,
    "action": action,
    "external_id": resolved_attach.as_ref().map(|r| &r.external_id),
    "expected_edit_revision": expected_edit_revision,
  });
  let guard =
    match begin_mcp_idempotency_with_payload("database_row_content_doc_manage", params, Some(&semantic), auth, state)
      .await?
    {
      Ok(guard) => guard,
      Err(replay) => return Ok(replay),
    };

  let result = async {
    let record = match action.as_str() {
      "create" => {
        if let Some(p6) = state.phase6_database_services.as_ref() {
          p6.create_row_content_document(auth.user_id, database_id, row_id, expected_edit_revision)
            .await
            .map_err(map_phase6_error)?
        } else {
          services
            .editing
            .create_row_content_document(auth.user_id, database_id, row_id, expected_edit_revision)
            .await
            .map_err(map_db_error)?
        }
      }
      "attach" => {
        let target = resolved_attach.expect("validated attach target");
        services
          .editing
          .attach_row_content_document(
            auth.user_id,
            database_id,
            row_id,
            target.internal_id,
            expected_edit_revision,
          )
          .await
          .map_err(map_db_error)?
      }
      "detach" => services
        .editing
        .detach_row_content_document(auth.user_id, database_id, row_id, expected_edit_revision)
        .await
        .map_err(map_db_error)?,
      "promote" => services
        .editing
        .promote_row_content_document(auth.user_id, database_id, row_id, expected_edit_revision)
        .await
        .map_err(map_db_error)?,
      _ => unreachable!("validated action"),
    };

    let content_doc_id = record.row.content_document_id;
    let content_external_id = if let Some(doc_id) = content_doc_id {
      resolve_external_document_ids_for_mcp(&state.doc_service, workspace_id, &[doc_id])
        .await?
        .remove(&doc_id)
    } else {
      None
    };

    let response = bounded_schema_response(
      json!({
        "databaseId": database_id,
        "rowId": row_id,
        "action": action,
        "contentExternalId": content_external_id,
        "ownsContentDoc": record.row.owns_content_doc,
        "row": record,
      }),
      state,
      true,
    )?;
    Ok(match content_doc_id {
      Some(doc_id) => with_internal_document_identity(response, doc_id),
      None => response,
    })
  }
  .await;
  finish_or_abort_mcp_write(guard, state, auth, result).await
}

#[tracing::instrument(skip_all)]
pub(super) async fn csv_import(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_database_scope(auth, true)?;
  crate::idempotency::validate_required_key(params)?;
  schema_arguments(
    params,
    &[
      "workspace_id",
      "database_title",
      "content_text",
      "content_base64",
      "options",
      "idempotency_key",
    ],
    state,
  )?;
  let services = database_services(state)?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let database_title = required_string(params, "database_title")?;
  let content = parse_mcp_import_content(params)?;
  let options = parse_csv_import_options(params)?;

  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::CreateDoc).await?;

  let semantic = json!({
    "workspace_id": workspace_id,
    "database_title": database_title,
    "content_sha256": sha256_hex(&content),
    "options": params.get("options"),
  });
  let guard =
    match begin_mcp_idempotency_with_payload("database_csv_import", params, Some(&semantic), auth, state).await? {
      Ok(guard) => guard,
      Err(replay) => return Ok(replay),
    };

  let result = services
    .import_export
    .import_csv(auth.user_id, workspace_id, database_title, &content, options)
    .await
    .map_err(map_db_error)
    .and_then(|res| bounded_schema_response(json!({ "workspaceId": workspace_id, "result": res }), state, true));
  finish_or_abort_mcp_write(guard, state, auth, result).await
}

#[tracing::instrument(skip_all)]
pub(super) async fn create_from_template(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_database_scope(auth, true)?;
  crate::idempotency::validate_required_key(params)?;
  schema_arguments(
    params,
    &[
      "workspace_id",
      "template_id",
      "title",
      "description",
      "include_sample_rows",
      "priority_preset",
      "complexity_preset",
      "structure_preset",
      "default_currency",
      "idempotency_key",
    ],
    state,
  )?;
  let services = database_services(state)?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let template_id = required_string(params, "template_id")?;
  let title = required_string(params, "title")?;
  let title = services
    .definition
    .validate_database_creation(auth.user_id, workspace_id, &title)
    .await
    .map_err(map_db_error)?;
  let description = parse_optional_string(params, "description")?;
  let include_sample_rows = parse_optional_bool(params, "include_sample_rows", false)?;
  let priority_preset = parse_option_preset(params, "priority_preset")?;
  let complexity_preset = parse_option_preset(params, "complexity_preset")?;
  let structure_preset = parse_structure_preset(params, "structure_preset")?;
  let default_currency = parse_optional_string(params, "default_currency")?.unwrap_or_else(|| "USD".to_string());

  let semantic = json!({
    "workspace_id": workspace_id,
    "template_id": template_id,
    "title": title,
    "description": description,
    "include_sample_rows": include_sample_rows,
    "priority_preset": priority_preset.as_str(),
    "complexity_preset": complexity_preset.as_str(),
    "structure_preset": structure_preset.as_str(),
    "default_currency": default_currency,
  });
  let guard =
    match begin_mcp_idempotency_with_payload("database_create_from_template", params, Some(&semantic), auth, state)
      .await?
    {
      Ok(guard) => guard,
      Err(replay) => {
        verify_replayed_database_in_workspace(services, auth.user_id, workspace_id, &replay).await?;
        return Ok(replay);
      }
    };

  let result = services
    .definition
    .create_database_from_template(
      auth.user_id,
      CreateDatabaseFromTemplate {
        workspace_id,
        template_id,
        title,
        description,
        include_sample_rows,
        priority_preset,
        complexity_preset,
        structure_preset,
        default_currency,
      },
    )
    .await
    .map_err(map_db_error)
    .and_then(|record| bounded_schema_response(json!({ "database": record }), state, true));
  finish_or_abort_mcp_write(guard, state, auth, result).await
}

#[tracing::instrument(skip_all)]
pub(super) async fn row_template_create(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_database_scope(auth, true)?;
  crate::idempotency::validate_required_key(params)?;
  schema_arguments(
    params,
    &[
      "database_id",
      "template_id",
      "name",
      "description",
      "row_kind",
      "position",
      "enabled",
      "is_default",
      "initial_cell_values",
      "idempotency_key",
    ],
    state,
  )?;
  let services = database_services(state)?;
  let registry = state.template_registry.as_ref().ok_or_else(|| {
    (
      -32002,
      "Template Registry is not enabled on this MCP server".to_string(),
    )
  })?;
  let database_id = parse_uuid(params, "database_id")?;
  let template_id = parse_uuid(params, "template_id")?;
  let name = required_string(params, "name")?;
  let description = parse_optional_string(params, "description")?;
  let row_kind = match parse_optional_string(params, "row_kind")? {
    None => DatabaseRowKind::Record,
    Some(raw) => DatabaseRowKind::from_str(&raw).map_err(|_| (-32602, "invalid row_kind".into()))?,
  };
  let position = parse_optional_i32(params, "position", 0)?;
  let enabled = parse_optional_bool(params, "enabled", true)?;
  let is_default = parse_optional_bool(params, "is_default", false)?;
  let initial_cell_values = parse_mcp_cell_value_map(params.get("initial_cell_values"))?;

  services
    .definition
    .validate_database_management(auth.user_id, database_id)
    .await
    .map_err(map_db_error)?;

  let semantic = json!({
    "database_id": database_id,
    "template_id": template_id,
    "name": name,
    "description": description,
    "row_kind": row_kind.as_str(),
    "position": position,
    "enabled": enabled,
    "is_default": is_default,
    "initial_cell_values": params.get("initial_cell_values"),
  });
  let guard =
    match begin_mcp_idempotency_with_payload("database_row_template_create", params, Some(&semantic), auth, state)
      .await?
    {
      Ok(guard) => guard,
      Err(replay) => return Ok(replay),
    };

  let result = services
    .editing
    .create_row_template(
      auth.user_id,
      CreateDatabaseRowTemplate {
        database_id,
        template_id,
        row_kind,
        name,
        description,
        position,
        enabled,
        is_default,
        initial_cell_values,
      },
      registry,
    )
    .await
    .map_err(map_db_error)
    .and_then(|binding| bounded_schema_response(json!({ "databaseId": database_id, "binding": binding }), state, true));
  finish_or_abort_mcp_write(guard, state, auth, result).await
}

#[tracing::instrument(skip_all)]
pub(super) async fn row_template_update(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_database_scope(auth, true)?;
  crate::idempotency::validate_required_key(params)?;
  let args = schema_arguments(
    params,
    &[
      "database_id",
      "row_template_id",
      "expected_edit_revision",
      "name",
      "description",
      "position",
      "enabled",
      "is_default",
      "initial_cell_values",
      "idempotency_key",
    ],
    state,
  )?;
  let services = database_services(state)?;
  let registry = state.template_registry.as_ref().ok_or_else(|| {
    (
      -32002,
      "Template Registry is not enabled on this MCP server".to_string(),
    )
  })?;
  let database_id = parse_uuid(params, "database_id")?;
  let row_template_id = parse_uuid(params, "row_template_id")?;
  let expected_edit_revision = parse_required_positive_i64(params, "expected_edit_revision")?;
  let name = match params.get("name") {
    None => None,
    Some(Value::String(s)) => Some(s.clone()),
    Some(_) => return Err((-32602, "name must be a string".into())),
  };
  let description = parse_optional_string_patch(args, "description")?;
  let position = parse_optional_i32(params, "position", 0)?;
  let enabled = parse_optional_bool_opt(params, "enabled")?;
  let is_default = parse_optional_bool_opt(params, "is_default")?;
  let initial_cell_values = match params.get("initial_cell_values") {
    None => None,
    Some(val) => Some(parse_mcp_cell_value_map(Some(val))?),
  };

  services
    .definition
    .validate_database_management(auth.user_id, database_id)
    .await
    .map_err(map_db_error)?;

  let semantic = json!({
    "database_id": database_id,
    "row_template_id": row_template_id,
    "expected_edit_revision": expected_edit_revision,
    "name": name,
    "description": description,
    "description_provided": args.contains_key("description"),
    "position": position,
    "enabled": enabled,
    "is_default": is_default,
    "initial_cell_values": params.get("initial_cell_values"),
  });
  let guard =
    match begin_mcp_idempotency_with_payload("database_row_template_update", params, Some(&semantic), auth, state)
      .await?
    {
      Ok(guard) => guard,
      Err(replay) => return Ok(replay),
    };

  let result = async {
    let existing = services
      .editing
      .list_row_template_bindings(auth.user_id, database_id, registry)
      .await
      .map_err(map_db_error)?;
    if !existing.iter().any(|b| b.row_template.id == row_template_id) {
      return Err((
        -32004,
        "MIX_DATABASE_ROW_TEMPLATE_NOT_FOUND: row template not found".into(),
      ));
    }
    let binding = services
      .editing
      .update_row_template(
        auth.user_id,
        row_template_id,
        UpdateDatabaseRowTemplate {
          expected_edit_revision,
          name,
          description,
          position,
          enabled,
          is_default,
          initial_cell_values,
        },
        registry,
      )
      .await
      .map_err(map_db_error)?;
    bounded_schema_response(json!({ "databaseId": database_id, "binding": binding }), state, true)
  }
  .await;
  finish_or_abort_mcp_write(guard, state, auth, result).await
}

#[tracing::instrument(skip_all)]
pub(super) async fn row_template_delete(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_database_scope(auth, true)?;
  crate::idempotency::validate_required_key(params)?;
  schema_arguments(
    params,
    &[
      "database_id",
      "row_template_id",
      "expected_edit_revision",
      "idempotency_key",
    ],
    state,
  )?;
  let services = database_services(state)?;
  let database_id = parse_uuid(params, "database_id")?;
  let row_template_id = parse_uuid(params, "row_template_id")?;
  let expected_edit_revision = parse_required_positive_i64(params, "expected_edit_revision")?;

  services
    .definition
    .validate_database_management(auth.user_id, database_id)
    .await
    .map_err(map_db_error)?;

  let semantic = json!({
    "database_id": database_id,
    "row_template_id": row_template_id,
    "expected_edit_revision": expected_edit_revision,
  });
  let guard =
    match begin_mcp_idempotency_with_payload("database_row_template_delete", params, Some(&semantic), auth, state)
      .await?
    {
      Ok(guard) => guard,
      Err(replay) => return Ok(replay),
    };

  let result = async {
    if let Some(registry) = state.template_registry.as_ref() {
      let existing = services
        .editing
        .list_row_template_bindings(auth.user_id, database_id, registry)
        .await
        .map_err(map_db_error)?;
      if !existing.iter().any(|b| b.row_template.id == row_template_id) {
        return Err((
          -32004,
          "MIX_DATABASE_ROW_TEMPLATE_NOT_FOUND: row template not found".into(),
        ));
      }
    }
    services
      .editing
      .delete_row_template(auth.user_id, row_template_id, expected_edit_revision)
      .await
      .map_err(map_db_error)?;
    Ok(mcp_json_response(json!({
      "databaseId": database_id,
      "rowTemplateId": row_template_id,
      "deleted": true,
    })))
  }
  .await;
  finish_or_abort_mcp_write(guard, state, auth, result).await
}

#[tracing::instrument(skip_all)]
pub(super) async fn workspace_task_create_from_source(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_database_scope(auth, true)?;
  crate::idempotency::validate_required_key(params)?;
  schema_arguments(
    params,
    &[
      "workspace_id",
      "database_id",
      "request_id",
      "source_external_id",
      "block_id",
      "selection_anchor",
      "title",
      "initial_cells",
      "idempotency_key",
    ],
    state,
  )?;
  let services = database_services(state)?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let database_id = parse_uuid(params, "database_id")?;
  let request_id = parse_uuid(params, "request_id")?;
  let source_external_id = required_string(params, "source_external_id")?;
  let block_id = parse_optional_string(params, "block_id")?;
  let selection_anchor = parse_optional_string(params, "selection_anchor")?;
  let title = required_string(params, "title")?;
  let cells = parse_mcp_initial_cells(params)?;

  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::CreateDoc).await?;
  let resolved = resolve_external_document_for_mcp(&state.doc_service, workspace_id, &source_external_id).await?;
  resolve_doc_in_workspace(&state.doc_service, workspace_id, resolved.internal_id).await?;
  assert_doc_permission(state, auth.user_id, workspace_id, resolved.internal_id, DocAction::Read).await?;

  let semantic = json!({
    "workspace_id": workspace_id,
    "database_id": database_id,
    "request_id": request_id,
    "source_external_id": resolved.external_id,
    "block_id": block_id,
    "selection_anchor": selection_anchor,
    "title": title,
    "initial_cells": params.get("initial_cells"),
  });
  let guard = match begin_mcp_idempotency_with_payload(
    "workspace_task_create_from_source",
    params,
    Some(&semantic),
    auth,
    state,
  )
  .await?
  {
    Ok(guard) => guard,
    Err(replay) => return Ok(replay),
  };

  let result = services
    .editing
    .create_task_from_source(
      auth.user_id,
      DatabaseTaskCaptureInput {
        workspace_id,
        database_id,
        request_id,
        source_document_id: resolved.internal_id,
        source_external_id: resolved.external_id,
        block_id,
        selection_anchor,
        title,
        cells,
      },
    )
    .await
    .map_err(map_db_error)
    .and_then(|res| {
      bounded_schema_response(
        json!({
          "workspaceId": workspace_id,
          "databaseId": res.receipt.database_id,
          "rowId": res.receipt.row_id,
          "requestId": res.receipt.request_id,
          "editRevision": res.receipt.edit_revision,
          "replayed": res.replayed,
          "targetTrashed": res.target_trashed,
          "source": {
            "sourceWorkspaceId": res.receipt.source.source_workspace_id,
            "externalId": res.receipt.source.external_id,
            "blockId": res.receipt.source.block_id,
            "selectionAnchor": res.receipt.source.selection_anchor,
          },
          "row": res.record,
        }),
        state,
        true,
      )
    });
  finish_or_abort_mcp_write(guard, state, auth, result).await
}

#[tracing::instrument(skip_all)]
pub(super) async fn workspace_task_move(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_database_scope(auth, true)?;
  crate::idempotency::validate_required_key(params)?;
  schema_arguments(
    params,
    &[
      "workspace_id",
      "source_database_id",
      "target_database_id",
      "source_edit_revision",
      "target_edit_revision",
      "source_schema_revision",
      "target_schema_revision",
      "selection",
      "phase_row_id",
      "milestone_row_id",
      "dry_run",
      "idempotency_key",
    ],
    state,
  )?;
  let services = database_services(state)?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let source_database_id = parse_uuid(params, "source_database_id")?;
  let target_database_id = parse_uuid(params, "target_database_id")?;
  let source_edit_revision = parse_required_positive_i64(params, "source_edit_revision")?;
  let target_edit_revision = parse_required_positive_i64(params, "target_edit_revision")?;
  let source_schema_revision = parse_required_positive_i64(params, "source_schema_revision")?;
  let target_schema_revision = parse_required_positive_i64(params, "target_schema_revision")?;
  let selection = parse_task_move_selection(params)?;
  let phase_row_id = parse_optional_uuid(params, "phase_row_id")?;
  let milestone_row_id = parse_optional_uuid(params, "milestone_row_id")?;
  let dry_run = parse_optional_bool(params, "dry_run", false)?;

  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::CreateDoc).await?;

  let move_input = DatabaseTaskMoveInput {
    source_edit_revision,
    target_edit_revision,
    workspace_id,
    source_database_id,
    target_database_id,
    source_schema_revision,
    target_schema_revision,
    selection,
    phase_row_id,
    milestone_row_id,
  };
  let semantic = json!({
    "input": move_input,
    "dry_run": dry_run,
  });
  let guard =
    match begin_mcp_idempotency_with_payload("workspace_task_move", params, Some(&semantic), auth, state).await? {
      Ok(guard) => guard,
      Err(replay) => return Ok(replay),
    };

  let result = async {
    if dry_run {
      let preview = services
        .editing
        .prepare_task_move(auth.user_id, move_input)
        .await
        .map_err(map_db_error)?;
      bounded_schema_response(
        json!({ "dryRun": true, "preview": preview, "result": Value::Null }),
        state,
        true,
      )
    } else {
      let moved = services
        .editing
        .move_tasks(auth.user_id, move_input)
        .await
        .map_err(map_db_error)?;
      bounded_schema_response(
        json!({ "dryRun": false, "preview": Value::Null, "result": moved }),
        state,
        true,
      )
    }
  }
  .await;
  finish_or_abort_mcp_write(guard, state, auth, result).await
}

#[tracing::instrument(skip_all)]
pub(super) async fn project_create(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_database_scope(auth, true)?;
  crate::idempotency::validate_required_key(params)?;
  schema_arguments(
    params,
    &[
      "workspace_id",
      "title",
      "description",
      "priority_preset",
      "complexity_preset",
      "structure_preset",
      "default_currency",
      "idempotency_key",
    ],
    state,
  )?;
  let services = database_services(state)?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let title = required_string(params, "title")?;
  let title = services
    .definition
    .validate_database_creation(auth.user_id, workspace_id, &title)
    .await
    .map_err(map_db_error)?;
  let description = parse_optional_string(params, "description")?;
  let priority_preset = parse_option_preset(params, "priority_preset")?;
  let complexity_preset = parse_option_preset(params, "complexity_preset")?;
  let structure_preset = parse_structure_preset(params, "structure_preset")?;
  let default_currency = parse_optional_string(params, "default_currency")?.unwrap_or_else(|| "USD".to_string());

  let semantic = json!({
    "workspace_id": workspace_id,
    "title": title,
    "description": description,
    "priority_preset": priority_preset.as_str(),
    "complexity_preset": complexity_preset.as_str(),
    "structure_preset": structure_preset.as_str(),
    "default_currency": default_currency,
  });
  let guard = match begin_mcp_idempotency_with_payload("project_create", params, Some(&semantic), auth, state).await? {
    Ok(guard) => guard,
    Err(replay) => {
      verify_replayed_database_in_workspace(services, auth.user_id, workspace_id, &replay).await?;
      return Ok(replay);
    }
  };

  let result = services
    .definition
    .create_project(
      auth.user_id,
      CreateDatabaseProject {
        workspace_id,
        title,
        description,
        priority_preset,
        complexity_preset,
        structure_preset,
        default_currency,
      },
    )
    .await
    .map_err(map_db_error)
    .and_then(|record| bounded_schema_response(json!({ "database": record }), state, true));
  finish_or_abort_mcp_write(guard, state, auth, result).await
}

#[tracing::instrument(skip_all)]
pub(super) async fn task_recurrence_configure(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_database_scope(auth, true)?;
  crate::idempotency::validate_required_key(params)?;
  schema_arguments(
    params,
    &[
      "workspace_id",
      "database_id",
      "row_id",
      "expected_row_revision",
      "expected_due_revision",
      "rule",
      "recipe",
      "idempotency_key",
    ],
    state,
  )?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let database_id = parse_uuid(params, "database_id")?;
  let row_id = parse_uuid(params, "row_id")?;
  let expected_row_revision = parse_required_positive_i64(params, "expected_row_revision")?;
  let expected_due_revision = params
    .get("expected_due_revision")
    .and_then(Value::as_i64)
    .filter(|v| *v >= 0)
    .ok_or_else(|| (-32602, "expected_due_revision must be a non-negative integer".into()))?;
  let rule: RecurrenceRuleInputDto = serde_json::from_value(params.get("rule").cloned().unwrap_or(Value::Null))
    .map_err(|err| (-32602, format!("invalid recurrence rule: {err}")))?;
  let recipe: TaskRecurrenceRecipeInputDto =
    serde_json::from_value(params.get("recipe").cloned().unwrap_or(Value::Null))
      .map_err(|err| (-32602, format!("invalid recurrence recipe: {err}")))?;

  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::CreateDoc).await?;

  let semantic = json!({
    "workspace_id": workspace_id,
    "database_id": database_id,
    "row_id": row_id,
    "expected_row_revision": expected_row_revision,
    "expected_due_revision": expected_due_revision,
    "rule": rule,
    "recipe": recipe,
  });
  let guard = match begin_mcp_idempotency_with_payload(
    "task_recurrence_configure",
    params,
    Some(&semantic),
    auth,
    state,
  )
  .await?
  {
    Ok(guard) => guard,
    Err(replay) => return Ok(replay),
  };

  let result = phase6_service(state)?
    .task_recurrence_configure(
      auth.user_id,
      TaskRecurrenceConfigureInput {
        workspace_id,
        database_id,
        row_id,
        expected_row_revision,
        expected_due_revision,
        rule,
        recipe,
      },
    )
    .await
    .map_err(map_phase6_error)
    .and_then(|series| bounded_schema_response(json!({ "series": series }), state, true));
  finish_or_abort_mcp_write(guard, state, auth, result).await
}

#[tracing::instrument(skip_all)]
pub(super) async fn task_recurrence_control(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_database_scope(auth, true)?;
  crate::idempotency::validate_required_key(params)?;
  schema_arguments(
    params,
    &[
      "workspace_id",
      "series_id",
      "expected_revision",
      "action",
      "member_id",
      "expected_row_revision",
      "expected_status_revision",
      "idempotency_key",
    ],
    state,
  )?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let series_id = parse_uuid(params, "series_id")?;
  let expected_revision = parse_required_positive_i64(params, "expected_revision")?;
  let action_name = required_string(params, "action")?;
  let action = match action_name.as_str() {
    "pause" => TaskRecurrenceControlAction::Pause,
    "resume" => TaskRecurrenceControlAction::Resume,
    "end" => TaskRecurrenceControlAction::End,
    "skip" => {
      let member_id = parse_uuid(params, "member_id")?;
      let expected_row_revision = parse_required_positive_i64(params, "expected_row_revision")?;
      let expected_status_revision = params
        .get("expected_status_revision")
        .and_then(Value::as_i64)
        .filter(|v| *v >= 0)
        .ok_or_else(|| (-32602, "expected_status_revision must be a non-negative integer".into()))?;
      TaskRecurrenceControlAction::Skip {
        member_id,
        expected_row_revision,
        expected_status_revision,
      }
    }
    _ => return Err((-32602, "action must be pause, resume, skip, or end".into())),
  };
  if action_name != "skip"
    && (params.get("member_id").is_some_and(|v| !v.is_null())
      || params.get("expected_row_revision").is_some_and(|v| !v.is_null())
      || params.get("expected_status_revision").is_some_and(|v| !v.is_null()))
  {
    return Err((
      -32602,
      "member_id, expected_row_revision, and expected_status_revision are only valid for action=skip".into(),
    ));
  }

  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::CreateDoc).await?;

  let semantic = json!({
    "workspace_id": workspace_id,
    "series_id": series_id,
    "expected_revision": expected_revision,
    "action": action_name,
    "member_id": params.get("member_id"),
    "expected_row_revision": params.get("expected_row_revision"),
    "expected_status_revision": params.get("expected_status_revision"),
  });
  let guard =
    match begin_mcp_idempotency_with_payload("task_recurrence_control", params, Some(&semantic), auth, state).await? {
      Ok(guard) => guard,
      Err(replay) => return Ok(replay),
    };

  let result = phase6_service(state)?
    .task_recurrence_control(
      auth.user_id,
      TaskRecurrenceControlInput {
        workspace_id,
        series_id,
        expected_revision,
        action,
      },
    )
    .await
    .map_err(map_phase6_error)
    .and_then(|series| bounded_schema_response(json!({ "action": action_name, "series": series }), state, true));
  finish_or_abort_mcp_write(guard, state, auth, result).await
}

#[tracing::instrument(skip_all)]
pub(super) async fn row_reminder_set(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_database_scope(auth, true)?;
  crate::idempotency::validate_required_key(params)?;
  schema_arguments(
    params,
    &["database_id", "row_id", "field_id", "offset_minutes", "idempotency_key"],
    state,
  )?;
  let services = database_services(state)?;
  let database_id = parse_uuid(params, "database_id")?;
  let row_id = parse_uuid(params, "row_id")?;
  let field_id = parse_uuid(params, "field_id")?;
  let offset_minutes = params
    .get("offset_minutes")
    .and_then(Value::as_i64)
    .filter(|v| *v >= 0)
    .ok_or_else(|| (-32602, "offset_minutes must be a non-negative integer".into()))?;

  // Verify live database read ACL before execution AND replay.
  services
    .definition
    .get_database(auth.user_id, database_id)
    .await
    .map_err(map_db_error)?;

  let semantic = json!({
    "database_id": database_id,
    "row_id": row_id,
    "field_id": field_id,
    "offset_minutes": offset_minutes,
  });
  let guard = match begin_mcp_idempotency_with_payload(
    "database_row_reminder_set",
    params,
    Some(&semantic),
    auth,
    state,
  )
  .await?
  {
    Ok(guard) => guard,
    Err(replay) => return Ok(replay),
  };

  let result = services
    .reminders
    .set_database_row_reminder(auth.user_id, database_id, row_id, field_id, offset_minutes)
    .await
    .map_err(map_db_error)
    .and_then(|reminder| bounded_schema_response(json!({ "reminder": reminder }), state, true));
  finish_or_abort_mcp_write(guard, state, auth, result).await
}

#[tracing::instrument(skip_all)]
pub(super) async fn row_reminder_delete(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_database_scope(auth, true)?;
  crate::idempotency::validate_required_key(params)?;
  schema_arguments(params, &["database_id", "reminder_id", "idempotency_key"], state)?;
  let services = database_services(state)?;
  let database_id = parse_uuid(params, "database_id")?;
  let reminder_id = parse_uuid(params, "reminder_id")?;

  // Verify live database read ACL before execution AND replay.
  services
    .definition
    .get_database(auth.user_id, database_id)
    .await
    .map_err(map_db_error)?;

  let semantic = json!({
    "database_id": database_id,
    "reminder_id": reminder_id,
  });
  let guard =
    match begin_mcp_idempotency_with_payload("database_row_reminder_delete", params, Some(&semantic), auth, state)
      .await?
    {
      Ok(guard) => guard,
      Err(replay) => return Ok(replay),
    };

  let result = services
    .reminders
    .delete_database_row_reminder(auth.user_id, database_id, reminder_id)
    .await
    .map_err(map_db_error)
    .map(|()| {
      mcp_json_response(json!({
        "databaseId": database_id,
        "reminderId": reminder_id,
        "deleted": true,
      }))
    });
  finish_or_abort_mcp_write(guard, state, auth, result).await
}

// ─── Parsing & Replay Helpers ────────────────────────────────────────────────

async fn verify_replayed_database_in_workspace(
  services: &myoxus_application::database::DatabaseServices,
  user_id: Uuid,
  workspace_id: Uuid,
  replay: &Value,
) -> Result<(), HandlerError> {
  let id = mcp_result_nested_string(replay, &["database", "database", "id"])
    .and_then(|id| id.parse::<Uuid>().ok())
    .ok_or_else(|| (-32002, "created Database readback unavailable".into()))?;
  let current = services
    .definition
    .get_database(user_id, id)
    .await
    .map_err(map_db_error)?;
  if current.database.workspace_id != workspace_id {
    return Err((-32004, "created Database no longer belongs to this workspace".into()));
  }
  Ok(())
}

fn parse_activity_event_types(params: &Value) -> Result<Vec<DatabaseActivityEventType>, HandlerError> {
  let Some(value) = params.get("event_types") else {
    return Ok(Vec::new());
  };
  if value.is_null() {
    return Ok(Vec::new());
  }
  let arr = value
    .as_array()
    .ok_or_else(|| (-32602, "event_types must be an array of strings".into()))?;
  if arr.len() > 32 {
    return Err((-32602, "event_types may contain at most 32 entries".into()));
  }
  let mut parsed = Vec::with_capacity(arr.len());
  for item in arr {
    let raw = item
      .as_str()
      .ok_or_else(|| (-32602, "event_types entries must be strings".into()))?;
    let event = DatabaseActivityEventType::from_str(raw)
      .or_else(|()| serde_json::from_value::<DatabaseActivityEventType>(Value::String(raw.to_string())).map_err(|_| ()))
      .map_err(|()| (-32602, format!("Unknown database activity event_type: {raw}")))?;
    parsed.push(event);
  }
  Ok(parsed)
}

fn parse_optional_rfc3339(params: &Value, key: &str) -> Result<Option<DateTime<Utc>>, HandlerError> {
  let Some(raw) = parse_optional_string(params, key)? else {
    return Ok(None);
  };
  DateTime::parse_from_rfc3339(&raw)
    .map(|dt| Some(dt.with_timezone(&Utc)))
    .map_err(|_| (-32602, format!("{key} must be a valid RFC-3339 timestamp")))
}

fn parse_csv_import_options(params: &Value) -> Result<DatabaseCsvImportOptions, HandlerError> {
  match params.get("options") {
    None | Some(Value::Null) => Ok(DatabaseCsvImportOptions::default()),
    Some(value) => {
      serde_json::from_value(value.clone()).map_err(|err| (-32602, format!("invalid CSV import options: {err}")))
    }
  }
}

fn parse_optional_uuid_list(params: &Value, key: &str, max: usize) -> Result<Vec<Uuid>, HandlerError> {
  let Some(value) = params.get(key) else {
    return Ok(Vec::new());
  };
  if value.is_null() {
    return Ok(Vec::new());
  }
  let arr = value
    .as_array()
    .ok_or_else(|| (-32602, format!("{key} must be an array of UUIDs")))?;
  if arr.len() > max {
    return Err((-32602, format!("{key} may contain at most {max} entries")));
  }
  arr
    .iter()
    .map(|item| {
      item
        .as_str()
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(|| (-32602, format!("{key} must contain valid UUIDs")))
    })
    .collect()
}

fn parse_required_unique_uuids(params: &Value, key: &str, max: usize) -> Result<Vec<Uuid>, HandlerError> {
  let arr = params
    .get(key)
    .and_then(Value::as_array)
    .ok_or_else(|| (-32602, format!("{key} must be a non-empty array of UUIDs")))?;
  if arr.is_empty() || arr.len() > max {
    return Err((-32602, format!("{key} must contain between 1 and {max} entries")));
  }
  let mut seen = HashSet::with_capacity(arr.len());
  let mut out = Vec::with_capacity(arr.len());
  for item in arr {
    let id = item
      .as_str()
      .and_then(|s| Uuid::parse_str(s).ok())
      .ok_or_else(|| (-32602, format!("{key} must contain valid UUIDs")))?;
    if !seen.insert(id) {
      return Err((-32602, format!("{key} contains duplicate UUID {id}")));
    }
    out.push(id);
  }
  Ok(out)
}

fn parse_optional_row_revisions(params: &Value, key: &str) -> Result<HashMap<Uuid, i64>, HandlerError> {
  let Some(value) = params.get(key) else {
    return Ok(HashMap::new());
  };
  if value.is_null() {
    return Ok(HashMap::new());
  }
  let map = value.as_object().ok_or_else(|| {
    (
      -32602,
      format!("{key} must be an object mapping row UUIDs to positive integers"),
    )
  })?;
  if map.len() > MAX_BULK_ROWS {
    return Err((-32602, format!("{key} exceeds maximum {MAX_BULK_ROWS} entries")));
  }
  let mut out = HashMap::with_capacity(map.len());
  for (raw_id, raw_rev) in map {
    let row_id = Uuid::parse_str(raw_id).map_err(|_| (-32602, format!("{key} contains invalid UUID")))?;
    let rev = raw_rev
      .as_i64()
      .filter(|v| *v >= 1)
      .ok_or_else(|| (-32602, format!("{key} values must be positive integers")))?;
    out.insert(row_id, rev);
  }
  Ok(out)
}

type ParsedBulkRowPatches = (Vec<DatabaseBulkRowPatch>, HashMap<(Uuid, Uuid), i64>);

fn parse_bulk_row_patches(params: &Value) -> Result<ParsedBulkRowPatches, HandlerError> {
  let arr = params
    .get("patches")
    .and_then(Value::as_array)
    .ok_or_else(|| (-32602, "patches must be a non-empty array".into()))?;
  if arr.is_empty() || arr.len() > MAX_BULK_PATCH_ROWS {
    return Err((
      -32602,
      format!("patches must contain between 1 and {MAX_BULK_PATCH_ROWS} rows"),
    ));
  }
  let mut out = Vec::with_capacity(arr.len());
  let mut expected = HashMap::new();
  let mut seen_rows = HashSet::with_capacity(arr.len());
  let mut total_cells = 0usize;
  for item in arr {
    let obj = item
      .as_object()
      .ok_or_else(|| (-32602, "each patch must be an object".into()))?;
    if obj.keys().any(|k| !matches!(k.as_str(), "row_id" | "cells")) {
      return Err((-32602, "patch entries accept only row_id and cells".into()));
    }
    let row_id = parse_uuid(item, "row_id")?;
    if !seen_rows.insert(row_id) {
      return Err((-32602, format!("duplicate row_id {row_id} in patches")));
    }
    let cells_arr = item
      .get("cells")
      .and_then(Value::as_array)
      .ok_or_else(|| (-32602, "patch.cells must be a non-empty array".into()))?;
    if cells_arr.is_empty() {
      return Err((-32602, "patch.cells must not be empty".into()));
    }
    total_cells += cells_arr.len();
    if total_cells > MAX_BULK_PATCH_CELLS {
      return Err((
        -32602,
        format!("bulk update exceeds maximum {MAX_BULK_PATCH_CELLS} cell updates"),
      ));
    }
    let mut cells = Vec::with_capacity(cells_arr.len());
    for cell in cells_arr {
      let cell_obj = cell
        .as_object()
        .ok_or_else(|| (-32602, "each cell patch must be an object".into()))?;
      if cell_obj
        .keys()
        .any(|k| !matches!(k.as_str(), "field_id" | "value" | "clear" | "expected_edit_revision"))
      {
        return Err((
          -32602,
          "cell patch supports only field_id, value, clear, and expected_edit_revision".into(),
        ));
      }
      let field_id = parse_uuid(cell, "field_id")?;
      let clear = parse_optional_bool(cell, "clear", false)?;
      if let Some(rev) = parse_optional_i64(cell, "expected_edit_revision")? {
        if rev < 0 {
          return Err((-32602, "expected_edit_revision must be non-negative".into()));
        }
        expected.insert((row_id, field_id), rev);
      }
      let intent = if clear {
        if cell.get("value").is_some_and(|v| !v.is_null()) {
          return Err((-32602, "cell patch cannot set both value and clear=true".into()));
        }
        DatabaseBulkCellIntent::Clear
      } else {
        DatabaseBulkCellIntent::Set(parse_mcp_cell_value(cell.get("value"))?)
      };
      cells.push(DatabaseBulkCellUpdate { field_id, intent });
    }
    out.push(DatabaseBulkRowPatch { row_id, cells });
  }
  Ok((out, expected))
}

fn parse_optional_position_updates(params: &Value) -> Result<Vec<DatabaseBulkPositionUpdate>, HandlerError> {
  let Some(value) = params.get("positions") else {
    return Ok(Vec::new());
  };
  if value.is_null() {
    return Ok(Vec::new());
  }
  let arr = value
    .as_array()
    .ok_or_else(|| (-32602, "positions must be an array".into()))?;
  if arr.len() > MAX_BULK_ROWS {
    return Err((-32602, format!("positions may contain at most {MAX_BULK_ROWS} entries")));
  }
  let mut out = Vec::with_capacity(arr.len());
  let mut seen = HashSet::with_capacity(arr.len());
  for item in arr {
    let obj = item
      .as_object()
      .ok_or_else(|| (-32602, "each position entry must be an object".into()))?;
    if obj.keys().any(|k| !matches!(k.as_str(), "row_id" | "position")) {
      return Err((-32602, "position entry accepts only row_id and position".into()));
    }
    let row_id = parse_uuid(item, "row_id")?;
    if !seen.insert(row_id) {
      return Err((-32602, format!("duplicate row_id {row_id} in positions")));
    }
    let position = parse_optional_i32(item, "position", 0)?
      .ok_or_else(|| (-32602, "position entry requires non-negative integer position".into()))?;
    out.push(DatabaseBulkPositionUpdate { row_id, position });
  }
  Ok(out)
}

fn parse_task_move_selection(params: &Value) -> Result<Vec<DatabaseTaskMoveSelection>, HandlerError> {
  let arr = params
    .get("selection")
    .and_then(Value::as_array)
    .ok_or_else(|| (-32602, "selection must be a non-empty array".into()))?;
  if arr.is_empty() || arr.len() > 64 {
    return Err((-32602, "selection must contain between 1 and 64 tasks".into()));
  }
  let mut out = Vec::with_capacity(arr.len());
  let mut seen = HashSet::with_capacity(arr.len());
  for item in arr {
    let obj = item
      .as_object()
      .ok_or_else(|| (-32602, "selection item must be an object".into()))?;
    if obj
      .keys()
      .any(|k| !matches!(k.as_str(), "row_id" | "expected_edit_revision" | "cell_revisions"))
    {
      return Err((
        -32602,
        "selection item accepts only row_id, expected_edit_revision, and cell_revisions".into(),
      ));
    }
    let row_id = parse_uuid(item, "row_id")?;
    if !seen.insert(row_id) {
      return Err((-32602, format!("duplicate row_id {row_id} in selection")));
    }
    let expected_edit_revision = parse_required_positive_i64(item, "expected_edit_revision")?;
    let mut cell_revisions = BTreeMap::new();
    if let Some(revs) = item.get("cell_revisions")
      && !revs.is_null()
    {
      let map = revs
        .as_object()
        .ok_or_else(|| (-32602, "cell_revisions must be an object".into()))?;
      for (field_raw, rev_raw) in map {
        let field_id = Uuid::parse_str(field_raw).map_err(|_| (-32602, "invalid UUID in cell_revisions".into()))?;
        let rev = rev_raw
          .as_i64()
          .filter(|v| *v >= 0)
          .ok_or_else(|| (-32602, "cell_revisions values must be non-negative integers".into()))?;
        cell_revisions.insert(field_id, rev);
      }
    }
    out.push(DatabaseTaskMoveSelection {
      row_id,
      expected_edit_revision,
      cell_revisions,
    });
  }
  Ok(out)
}

fn parse_option_preset(params: &Value, key: &str) -> Result<DatabaseProjectOptionPreset, HandlerError> {
  match parse_optional_string(params, key)?.as_deref() {
    None | Some("threeStep") | Some("three_step") => Ok(DatabaseProjectOptionPreset::ThreeStep),
    Some("fiveStep") | Some("five_step") => Ok(DatabaseProjectOptionPreset::FiveStep),
    Some(_) => Err((-32602, format!("{key} must be threeStep or fiveStep"))),
  }
}

fn parse_structure_preset(params: &Value, key: &str) -> Result<DatabaseProjectStructurePreset, HandlerError> {
  match parse_optional_string(params, key)?.as_deref() {
    None | Some("tasks_only") => Ok(DatabaseProjectStructurePreset::TasksOnly),
    Some("phases") => Ok(DatabaseProjectStructurePreset::Phases),
    Some("milestones") => Ok(DatabaseProjectStructurePreset::Milestones),
    Some("phases_and_milestones") => Ok(DatabaseProjectStructurePreset::PhasesAndMilestones),
    Some(_) => Err((
      -32602,
      format!("{key} must be tasks_only, phases, milestones, or phases_and_milestones"),
    )),
  }
}

fn parse_optional_bool(params: &Value, key: &str, default: bool) -> Result<bool, HandlerError> {
  match params.get(key) {
    None | Some(Value::Null) => Ok(default),
    Some(Value::Bool(v)) => Ok(*v),
    Some(_) => Err((-32602, format!("{key} must be a boolean"))),
  }
}

fn parse_optional_bool_opt(params: &Value, key: &str) -> Result<Option<bool>, HandlerError> {
  match params.get(key) {
    None | Some(Value::Null) => Ok(None),
    Some(Value::Bool(v)) => Ok(Some(*v)),
    Some(_) => Err((-32602, format!("{key} must be a boolean"))),
  }
}

fn parse_optional_i32(params: &Value, key: &str, min: i32) -> Result<Option<i32>, HandlerError> {
  match params.get(key) {
    None | Some(Value::Null) => Ok(None),
    Some(val) => {
      let n = val
        .as_i64()
        .and_then(|v| i32::try_from(v).ok())
        .filter(|v| *v >= min)
        .ok_or_else(|| (-32602, format!("{key} must be an integer >= {min}")))?;
      Ok(Some(n))
    }
  }
}

fn parse_optional_positive_i64(params: &Value, key: &str) -> Result<Option<i64>, HandlerError> {
  match params.get(key) {
    None | Some(Value::Null) => Ok(None),
    Some(val) => val
      .as_i64()
      .filter(|v| *v >= 1)
      .map(Some)
      .ok_or_else(|| (-32602, format!("{key} must be a positive integer"))),
  }
}

fn parse_required_positive_i64(params: &Value, key: &str) -> Result<i64, HandlerError> {
  params
    .get(key)
    .and_then(Value::as_i64)
    .filter(|v| *v >= 1)
    .ok_or_else(|| (-32602, format!("{key} must be a positive integer")))
}
