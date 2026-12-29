// SPDX-License-Identifier: AGPL-3.0-or-later
//! Thin MCP adapters for the existing calendar application services and the
//! Phase 6 calendar completeness port (`MCP-FC-21`).
//!
//! Input timestamps must carry an RFC 3339 offset. They are converted to the
//! UTC instants used by the application layer; the adapter never invents a
//! local timezone. Recurring-event `all`/`this` scopes map directly to
//! `NativeEventService`, and external provider events remain strictly read-only.

use std::collections::{HashMap, HashSet};
use std::num::NonZeroU32;
use std::sync::Arc;

use chrono::{DateTime, Duration, NaiveDate, NaiveDateTime, SubsecRound, Utc, Weekday};
use myoxus_application::auth::AuthError;
use myoxus_application::calendar::native::CalendarTimingControlError;
use myoxus_application::calendar::{DeleteScope, NativeCreateInput, ReminderInput, RsvpStatus, UpdateScope};
use myoxus_application::mcp::phase6_calendar_automation::{
  MAX_CALENDAR_ICS_IMPORT_BYTES, McpPhase6CalAutoError, McpPhase6CalendarAutomationServices,
};
use myoxus_domain::entities::{
  CalendarEvent, CalendarEventInstance, CalendarEventOrigin, CalendarEventParticipant, CalendarEventTag,
  CalendarReminder,
};
use myoxus_domain::permission::WorkspaceAction;
use myoxus_domain::repositories::{NativeEventReminderInput, NativeEventUpdate};
use myoxus_domain::scheduling::calendar::{CalendarTiming, CalendarTimingChange, CalendarTimingRule};
use myoxus_domain::scheduling::{AdmissionZone, MonthDay, RecurrenceRule, RecurrenceSelector, ScheduleValue};
use serde_json::{Value, json};
use uuid::Uuid;

use super::{
  McpAuthContext, McpCalendarServices, McpToolState, assert_workspace_permission, begin_mcp_idempotency,
  begin_mcp_idempotency_with_payload, finish_or_abort_mcp_write, mcp_json_response, parse_uuid, require_mcp_scope,
  resolve_external_document_for_mcp, resolve_external_document_ids_for_mcp,
};

const MAX_WINDOW_DAYS: i64 = 93;
const MAX_ICS_EXPORT_WINDOW_DAYS: i64 = 366;
const MAX_RESULTS: usize = 500;
const MAX_REMINDERS: usize = 20;
const MAX_FREE_BUSY_USERS: usize = 100;
const MAX_TAG_NAME_LEN: usize = 128;
const MAX_TAG_COLOR_LEN: usize = 32;

fn services(state: &McpToolState) -> Result<&McpCalendarServices, (i32, String)> {
  state.calendar.as_deref().ok_or_else(|| {
    (
      -32002,
      "MIX_MCP_CALENDAR_SERVICE_UNAVAILABLE: calendar services are not configured".to_string(),
    )
  })
}

fn phase6_services(state: &McpToolState) -> Result<Arc<dyn McpPhase6CalendarAutomationServices>, (i32, String)> {
  state.phase6_cal_auto_services.clone().ok_or_else(|| {
    (
      -32002,
      "MIX_MCP_CALENDAR_SERVICE_UNAVAILABLE: calendar Phase 6 services are not configured".to_string(),
    )
  })
}

fn reject_unknown_keys(params: &Value, allowed: &[&str], tool_name: &str) -> Result<(), (i32, String)> {
  let obj = params
    .as_object()
    .ok_or_else(|| (-32602, format!("{tool_name} arguments must be an object")))?;
  if let Some(key) = obj.keys().find(|k| !allowed.contains(&k.as_str())) {
    return Err((-32602, format!("Unknown parameter for {tool_name}: {key}")));
  }
  Ok(())
}

pub(super) async fn list(params: &Value, auth: &McpAuthContext, state: &McpToolState) -> Result<Value, (i32, String)> {
  let calendar = services(state)?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let (from, to) = parse_window(params)?;
  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::SettingsRead).await?;
  let events = calendar
    .calendar
    .list_workspace_events(workspace_id, from, to)
    .await
    .map_err(map_auth_error)?;
  ensure_bounded_result(events.len())?;
  let source_doc_ids = events
    .iter()
    .filter_map(|event| event.source_doc_id)
    .collect::<Vec<_>>();
  let source_external_ids =
    resolve_external_document_ids_for_mcp(&state.doc_service, workspace_id, &source_doc_ids).await?;
  Ok(mcp_json_response(json!({
    "workspaceId": workspace_id,
    "from": from,
    "to": to,
    "events": events.iter().map(|event| event_json(event, &source_external_ids)).collect::<Vec<_>>(),
  })))
}

pub(super) async fn check_conflicts(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  let calendar = services(state)?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let (from, to) = parse_window(params)?;
  let exclude_id = optional_uuid(params, "exclude_event_id")?;
  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::SettingsRead).await?;
  let conflicts = calendar
    .native_events
    .check_conflicts(workspace_id, from, to, exclude_id)
    .await
    .map_err(map_auth_error)?;
  ensure_bounded_result(conflicts.len())?;
  Ok(mcp_json_response(json!({
    "workspaceId": workspace_id,
    "from": from,
    "to": to,
    "conflicts": conflicts.iter().map(|event| json!({
      "eventId": event.event_id,
      "startsAt": event.starts_at,
      "endsAt": event.ends_at,
      "title": event.title,
    })).collect::<Vec<_>>(),
  })))
}

pub(super) async fn create(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  let calendar = services(state)?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::CreateDoc).await?;
  let starts_at = parse_timestamp(params, "starts_at")?;
  let ends_at = parse_timestamp(params, "ends_at")?;
  ensure_valid_range(starts_at, ends_at)?;
  let all_day = optional_bool(params, "all_day")?.unwrap_or(false);
  let recurrence = parse_recurrence(params, starts_at, all_day)?;
  let source_doc_id = match optional_string(params, "source_external_id")? {
    Some(external_id) => Some(
      resolve_external_document_for_mcp(&state.doc_service, workspace_id, &external_id)
        .await?
        .internal_id,
    ),
    None => None,
  };
  let input = NativeCreateInput {
    id: None,
    imported_recurrence: None,
    recurrence,
    title: optional_string(params, "title")?,
    description_delta: optional_json(params, "description_delta")?,
    location: None,
    starts_at,
    ends_at,
    all_day,
    all_members: optional_bool(params, "all_members")?.unwrap_or(false),
    tag_id: optional_uuid(params, "tag_id")?,
    source_doc_id,
    source_anchor: None,
    source_relation: None,
    source_occurrence_start: None,
    participants: None,
    reminders: parse_create_reminders(params)?,
  };
  let guard = match begin_mcp_idempotency("calendar_event_create", params, auth, state).await? {
    Ok(guard) => guard,
    Err(replay) => return Ok(replay),
  };
  let result = async {
    let event = calendar
      .native_events
      .create(workspace_id, auth.user_id, input)
      .await
      .map_err(map_auth_error)?;
    let source_doc_ids = event.source_doc_id.into_iter().collect::<Vec<_>>();
    let source_external_ids =
      resolve_external_document_ids_for_mcp(&state.doc_service, workspace_id, &source_doc_ids).await?;
    Ok(mcp_json_response(event_json(&event, &source_external_ids)))
  }
  .await;
  finish_or_abort_mcp_write(guard, state, auth, result).await
}

pub(super) async fn update(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  let calendar = services(state)?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let event_id = parse_uuid(params, "event_id")?;
  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::CreateDoc).await?;
  let scope = parse_update_scope(params)?;
  let source_doc_id = if !params
    .as_object()
    .is_some_and(|object| object.contains_key("source_external_id"))
  {
    None
  } else {
    match optional_string(params, "source_external_id")? {
      Some(external_id) => Some(Some(
        resolve_external_document_for_mcp(&state.doc_service, workspace_id, &external_id)
          .await?
          .internal_id,
      )),
      None => Some(None),
    }
  };
  let update = NativeEventUpdate {
    recurrence: None,
    title: optional_string_patch(params, "title")?,
    description_delta: optional_json_patch(params, "description_delta")?,
    location: None,
    starts_at: optional_timestamp(params, "starts_at")?,
    ends_at: optional_timestamp(params, "ends_at")?,
    all_day: optional_bool(params, "all_day")?,
    all_members: optional_bool(params, "all_members")?,
    tag_id: optional_uuid_patch(params, "tag_id")?,
    source_doc_id,
    source_anchor: None,
    source_relation: None,
    actor_id: Some(auth.user_id),
    participants: None,
    reminders: parse_update_reminders(params)?,
  };
  ensure_update_present(&update)?;
  let guard = match begin_mcp_idempotency("calendar_event_update", params, auth, state).await? {
    Ok(guard) => guard,
    Err(replay) => return Ok(replay),
  };
  let result = async {
    assert_native_event(calendar, event_id, workspace_id).await?;
    let event = calendar
      .native_events
      .update(event_id, workspace_id, auth.user_id, scope, update)
      .await
      .map_err(map_auth_error)?;
    let source_doc_ids = event.source_doc_id.into_iter().collect::<Vec<_>>();
    let source_external_ids =
      resolve_external_document_ids_for_mcp(&state.doc_service, workspace_id, &source_doc_ids).await?;
    Ok(mcp_json_response(event_json(&event, &source_external_ids)))
  }
  .await;
  finish_or_abort_mcp_write(guard, state, auth, result).await
}

pub(super) async fn delete(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  let calendar = services(state)?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let event_id = parse_uuid(params, "event_id")?;
  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::CreateDoc).await?;
  let scope = parse_delete_scope(params)?;
  let guard = match begin_mcp_idempotency("calendar_event_delete", params, auth, state).await? {
    Ok(guard) => guard,
    Err(replay) => return Ok(replay),
  };
  let result = async {
    assert_native_event(calendar, event_id, workspace_id).await?;
    calendar
      .native_events
      .delete(event_id, workspace_id, auth.user_id, scope)
      .await
      .map_err(map_auth_error)?;
    Ok(mcp_json_response(json!({ "deleted": true, "id": event_id })))
  }
  .await;
  finish_or_abort_mcp_write(guard, state, auth, result).await
}

// ─── MCP-FC-21: Calendar Completeness Tools ──────────────────────────────────

#[tracing::instrument(skip_all)]
pub(super) async fn get(params: &Value, auth: &McpAuthContext, state: &McpToolState) -> Result<Value, (i32, String)> {
  require_mcp_scope(auth, "read:calendar")?;
  reject_unknown_keys(
    params,
    &[
      "workspace_id",
      "event_id",
      "include_instances",
      "instances_from",
      "instances_to",
    ],
    "calendar_event_get",
  )?;
  let calendar = services(state)?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let event_id = parse_uuid(params, "event_id")?;
  let include_instances = optional_bool(params, "include_instances")?.unwrap_or(false);
  let instance_window = if include_instances {
    let from = parse_timestamp(params, "instances_from")?;
    let to = parse_timestamp(params, "instances_to")?;
    ensure_valid_range(from, to)?;
    if to - from > Duration::days(MAX_WINDOW_DAYS) {
      return Err((
        -32602,
        format!("calendar instances window must not exceed {MAX_WINDOW_DAYS} days"),
      ));
    }
    Some((from, to))
  } else {
    if params.get("instances_from").is_some_and(|v| !v.is_null())
      || params.get("instances_to").is_some_and(|v| !v.is_null())
    {
      return Err((
        -32602,
        "instances_from and instances_to require include_instances=true".to_string(),
      ));
    }
    None
  };

  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::SettingsRead).await?;

  let event = calendar
    .calendar
    .get_event(event_id)
    .await
    .map_err(map_auth_error)?
    .filter(|event| event.workspace_id == Some(workspace_id))
    .ok_or_else(|| (-32004, "CALENDAR_EVENT_NOT_FOUND: calendar event not found".to_string()))?;

  let source_doc_ids = event.source_doc_id.into_iter().collect::<Vec<_>>();
  let source_external_ids =
    resolve_external_document_ids_for_mcp(&state.doc_service, workspace_id, &source_doc_ids).await?;
  let timing = calendar.calendar.recurrence(event.id).await.map_err(map_auth_error)?;
  let instances = if let Some((from, to)) = instance_window {
    let loaded = calendar
      .calendar
      .list_event_instances(event.id, from, to)
      .await
      .map_err(map_auth_error)?;
    ensure_bounded_result(loaded.len())?;
    loaded
  } else {
    Vec::new()
  };

  Ok(mcp_json_response(detailed_event_json(
    &event,
    workspace_id,
    &source_external_ids,
    timing.as_ref(),
    &instances,
  )))
}

#[tracing::instrument(skip_all)]
pub(super) async fn free_busy(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  require_mcp_scope(auth, "read:calendar")?;
  reject_unknown_keys(
    params,
    &["workspace_id", "from", "to", "user_ids"],
    "calendar_free_busy",
  )?;
  let calendar = services(state)?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let (from, to) = parse_window(params)?;
  let user_ids = parse_optional_uuid_array(params, "user_ids", MAX_FREE_BUSY_USERS)?;
  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::SettingsRead).await?;

  let instances = calendar
    .calendar
    .free_busy(workspace_id, from, to)
    .await
    .map_err(map_auth_error)?;
  ensure_bounded_result(instances.len())?;

  let busy_periods: Vec<Value> = instances
    .into_iter()
    .map(|inst| {
      json!({
        "start": inst.instance_start,
        "end": inst.instance_end,
      })
    })
    .collect();
  let users: Vec<Value> = user_ids
    .into_iter()
    .map(|uid| {
      json!({
        "userId": uid,
        "busyPeriods": busy_periods,
      })
    })
    .collect();

  Ok(mcp_json_response(json!({
    "workspaceId": workspace_id,
    "from": from,
    "to": to,
    "busyPeriods": busy_periods,
    "users": users,
  })))
}

#[tracing::instrument(skip_all)]
pub(super) async fn rsvp_update(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  require_mcp_scope(auth, "write:calendar")?;
  crate::idempotency::validate_required_key(params)?;
  reject_unknown_keys(
    params,
    &["workspace_id", "event_id", "status", "idempotency_key"],
    "calendar_event_rsvp_update",
  )?;
  let calendar = services(state)?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let event_id = parse_uuid(params, "event_id")?;
  let (rsvp_status, canonical_status) = parse_rsvp_status(params)?;

  // Always verify live workspace membership, workspace binding, native-only
  // boundary, and participant membership before execution AND before replay.
  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::Read).await?;
  let existing = load_native_event(calendar, event_id, workspace_id).await?;
  if !existing
    .participants
    .iter()
    .any(|participant| participant.user_id == Some(auth.user_id))
  {
    return Err((
      -32003,
      "CALENDAR_PERMISSION_DENIED: caller is not a participant on this calendar event".to_string(),
    ));
  }

  let semantic = json!({
    "workspace_id": workspace_id,
    "event_id": event_id,
    "status": canonical_status,
  });
  let guard =
    match begin_mcp_idempotency_with_payload("calendar_event_rsvp_update", params, Some(&semantic), auth, state).await?
    {
      Ok(guard) => guard,
      Err(replay) => return Ok(replay),
    };

  let result = async {
    let updated = calendar
      .calendar
      .update_rsvp(event_id, auth.user_id, rsvp_status)
      .await
      .map_err(map_auth_error)?;
    Ok(mcp_json_response(json!({
      "eventId": updated.id,
      "workspaceId": workspace_id,
      "userId": auth.user_id,
      "status": canonical_status,
      "responseStatus": rsvp_status.as_partstat(),
      "updatedAt": updated.updated_at,
      "participants": participants_json(&updated.participants),
    })))
  }
  .await;
  finish_or_abort_mcp_write(guard, state, auth, result).await
}

#[tracing::instrument(skip_all)]
pub(super) async fn series_list(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  require_mcp_scope(auth, "read:calendar")?;
  reject_unknown_keys(params, &["workspace_id"], "calendar_series_list")?;
  let calendar = services(state)?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::SettingsRead).await?;

  let events = calendar
    .calendar
    .workspace_calendar_series(workspace_id)
    .await
    .map_err(map_auth_error)?;
  ensure_bounded_result(events.len())?;

  let source_doc_ids = events
    .iter()
    .filter_map(|event| event.source_doc_id)
    .collect::<Vec<_>>();
  let source_external_ids =
    resolve_external_document_ids_for_mcp(&state.doc_service, workspace_id, &source_doc_ids).await?;

  let mut series = Vec::with_capacity(events.len());
  for event in &events {
    let timing = calendar.calendar.recurrence(event.id).await.map_err(map_auth_error)?;
    series.push(json!({
      "id": event.id,
      "origin": event.origin,
      "workspaceId": workspace_id,
      "startsAt": event.starts_at,
      "endsAt": event.ends_at,
      "title": event.title,
      "description": event.description,
      "location": event.location,
      "allDay": event.all_day,
      "allMembers": event.all_members,
      "tagId": event.tag_id,
      "sourceExternalId": event.source_doc_id.and_then(|doc_id| source_external_ids.get(&doc_id)),
      "updatedAt": event.updated_at,
      "recurrence": timing.as_ref().map(recurrence_json),
    }));
  }

  Ok(mcp_json_response(json!({
    "workspaceId": workspace_id,
    "series": series,
  })))
}

#[tracing::instrument(skip_all)]
pub(super) async fn recurrence_control(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  require_mcp_scope(auth, "write:calendar")?;
  crate::idempotency::validate_required_key(params)?;
  reject_unknown_keys(
    params,
    &[
      "workspace_id",
      "event_id",
      "expected_revision",
      "action",
      "idempotency_key",
    ],
    "calendar_recurrence_control",
  )?;
  let calendar = services(state)?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let event_id = parse_uuid(params, "event_id")?;
  let expected_revision = params
    .get("expected_revision")
    .and_then(Value::as_i64)
    .filter(|rev| *rev >= 1)
    .ok_or_else(|| (-32602, "expected_revision must be a positive integer".to_string()))?;
  let (change, action_str) = parse_recurrence_action(params)?;

  // Live ACL + native-only check before idempotency admission AND before replay.
  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::CreateDoc).await?;
  let existing = load_native_event(calendar, event_id, workspace_id).await?;
  if existing.recurrence_parent_id.is_some() {
    return Err((
      -32602,
      "calendar_recurrence_control requires a recurring master event, not an occurrence override".to_string(),
    ));
  }

  let semantic = json!({
    "workspace_id": workspace_id,
    "event_id": event_id,
    "expected_revision": expected_revision,
    "action": action_str,
  });
  let guard =
    match begin_mcp_idempotency_with_payload("calendar_recurrence_control", params, Some(&semantic), auth, state)
      .await?
    {
      Ok(guard) => guard,
      Err(replay) => return Ok(replay),
    };

  let result = async {
    let updated = calendar
      .native_events
      .control_recurrence(event_id, workspace_id, auth.user_id, expected_revision, change)
      .await
      .map_err(|err| match err {
        CalendarTimingControlError::Conflict => (
          -32009,
          "MIX_RECURRENCE_CONFLICT: calendar recurrence revision changed; reload before retrying".to_string(),
        ),
        CalendarTimingControlError::Auth(auth_err) => map_auth_error(auth_err),
      })?;
    let timing = calendar.calendar.recurrence(updated.id).await.map_err(map_auth_error)?;
    let source_doc_ids = updated.source_doc_id.into_iter().collect::<Vec<_>>();
    let source_external_ids =
      resolve_external_document_ids_for_mcp(&state.doc_service, workspace_id, &source_doc_ids).await?;
    Ok(mcp_json_response(json!({
      "workspaceId": workspace_id,
      "eventId": updated.id,
      "action": action_str,
      "event": event_json(&updated, &source_external_ids),
      "recurrence": timing.as_ref().map(recurrence_json),
    })))
  }
  .await;
  finish_or_abort_mcp_write(guard, state, auth, result).await
}

#[tracing::instrument(skip_all)]
pub(super) async fn tags_list(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  require_mcp_scope(auth, "read:calendar")?;
  reject_unknown_keys(params, &["workspace_id"], "calendar_event_tags_list")?;
  let calendar = services(state)?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::SettingsRead).await?;

  let tags = calendar
    .calendar
    .list_event_tags(workspace_id)
    .await
    .map_err(map_auth_error)?;
  ensure_bounded_result(tags.len())?;

  Ok(mcp_json_response(json!({
    "workspaceId": workspace_id,
    "tags": tags.iter().map(tag_json).collect::<Vec<_>>(),
  })))
}

#[tracing::instrument(skip_all)]
pub(super) async fn tag_manage(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  require_mcp_scope(auth, "write:calendar")?;
  crate::idempotency::validate_required_key(params)?;
  reject_unknown_keys(
    params,
    &["workspace_id", "action", "tag_id", "name", "color", "idempotency_key"],
    "calendar_event_tag_manage",
  )?;
  let calendar = services(state)?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let action = params
    .get("action")
    .and_then(Value::as_str)
    .ok_or_else(|| (-32602, "Missing required parameter: action".to_string()))?;
  let tag_id = optional_uuid(params, "tag_id")?;
  let name = parse_optional_bounded_text(params, "name", MAX_TAG_NAME_LEN)?;
  let color = parse_optional_bounded_text(params, "color", MAX_TAG_COLOR_LEN)?;

  match action {
    "create" => {
      if tag_id.is_some() {
        return Err((
          -32602,
          "tag_id must not be provided when action is 'create'".to_string(),
        ));
      }
      if name.is_none() || color.is_none() {
        return Err((
          -32602,
          "name and color are required when action is 'create'".to_string(),
        ));
      }
    }
    "update" => {
      if tag_id.is_none() {
        return Err((-32602, "tag_id is required when action is 'update'".to_string()));
      }
      if name.is_none() && color.is_none() {
        return Err((
          -32602,
          "at least one of name or color is required when action is 'update'".to_string(),
        ));
      }
    }
    "delete" => {
      if tag_id.is_none() {
        return Err((-32602, "tag_id is required when action is 'delete'".to_string()));
      }
      if name.is_some() || color.is_some() {
        return Err((
          -32602,
          "name and color must not be provided when action is 'delete'".to_string(),
        ));
      }
    }
    _ => {
      return Err((
        -32602,
        "action must be one of 'create', 'update', or 'delete'".to_string(),
      ));
    }
  }

  // Matches GraphQL createEventTag / updateEventTag / deleteEventTag ACL.
  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::SettingsUpdate).await?;

  let semantic = json!({
    "workspace_id": workspace_id,
    "action": action,
    "tag_id": tag_id,
    "name": name,
    "color": color,
  });
  let guard = match begin_mcp_idempotency_with_payload(
    "calendar_event_tag_manage",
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
    match action {
      "create" => {
        let created = calendar
          .calendar
          .insert_event_tag(
            workspace_id,
            name.as_deref().expect("validated create name"),
            color.as_deref().expect("validated create color"),
          )
          .await
          .map_err(map_tag_auth_error)?;
        Ok(mcp_json_response(json!({
          "workspaceId": workspace_id,
          "action": "create",
          "tagId": created.id,
          "deleted": false,
          "tag": tag_json(&created),
        })))
      }
      "update" => {
        let target_tag_id = tag_id.expect("validated update tag_id");
        let updated = calendar
          .calendar
          .update_event_tag(target_tag_id, workspace_id, name.as_deref(), color.as_deref())
          .await
          .map_err(map_tag_auth_error)?;
        Ok(mcp_json_response(json!({
          "workspaceId": workspace_id,
          "action": "update",
          "tagId": updated.id,
          "deleted": false,
          "tag": tag_json(&updated),
        })))
      }
      "delete" => {
        let target_tag_id = tag_id.expect("validated delete tag_id");
        let exists = calendar
          .calendar
          .list_event_tags(workspace_id)
          .await
          .map_err(map_tag_auth_error)?
          .into_iter()
          .any(|tag| tag.id == target_tag_id);
        if !exists {
          return Err((
            -32004,
            "CALENDAR_TAG_NOT_FOUND: calendar event tag not found".to_string(),
          ));
        }
        calendar
          .calendar
          .delete_event_tag(target_tag_id, workspace_id)
          .await
          .map_err(map_tag_auth_error)?;
        Ok(mcp_json_response(json!({
          "workspaceId": workspace_id,
          "action": "delete",
          "tagId": target_tag_id,
          "deleted": true,
          "tag": Value::Null,
        })))
      }
      _ => unreachable!("action validated above"),
    }
  }
  .await;
  finish_or_abort_mcp_write(guard, state, auth, result).await
}

#[tracing::instrument(skip_all)]
pub(super) async fn ics_export(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  require_mcp_scope(auth, "read:calendar")?;
  reject_unknown_keys(params, &["workspace_id", "from", "to"], "calendar_ics_export")?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let from = parse_timestamp(params, "from")?;
  let to = parse_timestamp(params, "to")?;
  if to <= from {
    return Err((
      -32602,
      "calendar ICS export `to` timestamp must be strictly after `from`".to_string(),
    ));
  }
  if to - from > Duration::days(MAX_ICS_EXPORT_WINDOW_DAYS) {
    return Err((
      -32602,
      format!("calendar ICS export window must not exceed {MAX_ICS_EXPORT_WINDOW_DAYS} days"),
    ));
  }
  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::SettingsRead).await?;

  let phase6 = phase6_services(state)?;
  let exported = phase6
    .calendar_ics_export(auth.user_id, workspace_id, from, to)
    .await
    .map_err(map_phase6_error)?;

  if exported.byte_size > state.document_export_max_bytes {
    return Err((
      -32009,
      format!(
        "RESULT_TOO_LARGE: exported ICS payload ({} bytes) exceeds the configured MCP response byte ceiling; narrow the time window",
        exported.byte_size
      ),
    ));
  }

  let payload = serde_json::to_value(&exported).map_err(|_| {
    (
      -32002,
      "calendar_ics_export response could not be serialized".to_string(),
    )
  })?;
  Ok(mcp_json_response(payload))
}

#[tracing::instrument(skip_all)]
pub(super) async fn ics_import(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  require_mcp_scope(auth, "write:calendar")?;
  crate::idempotency::validate_required_key(params)?;
  reject_unknown_keys(
    params,
    &["workspace_id", "ics_body", "idempotency_key"],
    "calendar_ics_import",
  )?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let ics_body = params
    .get("ics_body")
    .and_then(Value::as_str)
    .filter(|body| !body.trim().is_empty())
    .ok_or_else(|| (-32602, "Missing required non-empty parameter: ics_body".to_string()))?;
  if ics_body.len() > MAX_CALENDAR_ICS_IMPORT_BYTES {
    return Err((
      -32009,
      format!("RESULT_TOO_LARGE: ics_body exceeds maximum allowed size ({MAX_CALENDAR_ICS_IMPORT_BYTES} bytes)"),
    ));
  }

  // Matches GraphQL importWorkspaceCalendarIcs ACL; checked before idempotency
  // admission AND before replay.
  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::SettingsUpdate).await?;

  let semantic = json!({
    "workspace_id": workspace_id,
    "ics_body": ics_body,
  });
  let guard =
    match begin_mcp_idempotency_with_payload("calendar_ics_import", params, Some(&semantic), auth, state).await? {
      Ok(guard) => guard,
      Err(replay) => return Ok(replay),
    };

  let phase6 = phase6_services(state)?;
  let result = async {
    let imported = phase6
      .calendar_ics_import(auth.user_id, workspace_id, ics_body)
      .await
      .map_err(map_phase6_error)?;
    let payload = serde_json::to_value(&imported).map_err(|_| {
      (
        -32002,
        "calendar_ics_import response could not be serialized".to_string(),
      )
    })?;
    Ok(mcp_json_response(payload))
  }
  .await;
  finish_or_abort_mcp_write(guard, state, auth, result).await
}

#[tracing::instrument(skip_all)]
pub(super) async fn accounts_list(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  require_mcp_scope(auth, "read:calendar")?;
  reject_unknown_keys(params, &[], "calendar_accounts_list")?;
  let phase6 = phase6_services(state)?;
  let accounts = phase6
    .calendar_accounts_list(auth.user_id)
    .await
    .map_err(map_phase6_error)?;
  Ok(mcp_json_response(json!({ "accounts": accounts })))
}

// ─── Helpers ─────────────────────────────────────────────────────────────────

async fn load_native_event(
  services: &McpCalendarServices,
  event_id: Uuid,
  workspace_id: Uuid,
) -> Result<CalendarEvent, (i32, String)> {
  let event = services
    .calendar
    .get_event(event_id)
    .await
    .map_err(map_auth_error)?
    .ok_or_else(|| (-32004, "CALENDAR_EVENT_NOT_FOUND: calendar event not found".to_string()))?;
  if event.workspace_id != Some(workspace_id) {
    return Err((-32004, "CALENDAR_EVENT_NOT_FOUND: calendar event not found".to_string()));
  }
  if event.origin != CalendarEventOrigin::Native {
    return Err((
      -32003,
      "CALENDAR_EVENT_READ_ONLY: external calendar events cannot be changed through MCP".to_string(),
    ));
  }
  Ok(event)
}

async fn assert_native_event(
  services: &McpCalendarServices,
  event_id: Uuid,
  workspace_id: Uuid,
) -> Result<(), (i32, String)> {
  load_native_event(services, event_id, workspace_id).await.map(|_| ())
}

fn parse_window(params: &Value) -> Result<(DateTime<Utc>, DateTime<Utc>), (i32, String)> {
  let from = parse_timestamp(params, "from")?;
  let to = parse_timestamp(params, "to")?;
  ensure_valid_range(from, to)?;
  if to - from > Duration::days(MAX_WINDOW_DAYS) {
    return Err((
      -32602,
      format!("calendar window must not exceed {MAX_WINDOW_DAYS} days"),
    ));
  }
  Ok((from, to))
}

fn ensure_valid_range(from: DateTime<Utc>, to: DateTime<Utc>) -> Result<(), (i32, String)> {
  if to < from {
    return Err((
      -32602,
      "calendar end timestamp must not precede start timestamp".to_string(),
    ));
  }
  Ok(())
}

fn ensure_bounded_result(count: usize) -> Result<(), (i32, String)> {
  if count > MAX_RESULTS {
    return Err((
      -32009,
      format!("RESULT_TOO_LARGE: {count} events match; request a smaller time window"),
    ));
  }
  Ok(())
}

fn parse_timestamp(params: &Value, key: &str) -> Result<DateTime<Utc>, (i32, String)> {
  let value = params
    .get(key)
    .and_then(Value::as_str)
    .ok_or_else(|| (-32602, format!("Missing required RFC 3339 timestamp: {key}")))?;
  DateTime::parse_from_rfc3339(value)
    .map(|timestamp| timestamp.with_timezone(&Utc))
    .map_err(|_| (-32602, format!("{key} must be an RFC 3339 timestamp with an offset")))
}

fn optional_timestamp(params: &Value, key: &str) -> Result<Option<DateTime<Utc>>, (i32, String)> {
  if params.get(key).is_none() {
    return Ok(None);
  }
  parse_timestamp(params, key).map(Some)
}

fn optional_uuid(params: &Value, key: &str) -> Result<Option<Uuid>, (i32, String)> {
  match params.get(key) {
    None | Some(Value::Null) => Ok(None),
    Some(Value::String(value)) => Uuid::parse_str(value)
      .map(Some)
      .map_err(|_| (-32602, format!("{key} must be a valid UUID or null"))),
    Some(_) => Err((-32602, format!("{key} must be a UUID string or null"))),
  }
}

fn parse_optional_uuid_array(params: &Value, key: &str, max_items: usize) -> Result<Vec<Uuid>, (i32, String)> {
  let Some(value) = params.get(key) else {
    return Ok(Vec::new());
  };
  if value.is_null() {
    return Ok(Vec::new());
  }
  let items = value
    .as_array()
    .ok_or_else(|| (-32602, format!("{key} must be an array of UUIDs")))?;
  if items.len() > max_items {
    return Err((-32602, format!("{key} must contain at most {max_items} entries")));
  }
  items
    .iter()
    .map(|item| {
      item
        .as_str()
        .and_then(|raw| Uuid::parse_str(raw).ok())
        .ok_or_else(|| (-32602, format!("each entry in {key} must be a valid UUID")))
    })
    .collect()
}

fn optional_uuid_patch(params: &Value, key: &str) -> Result<Option<Option<Uuid>>, (i32, String)> {
  if !params.as_object().is_some_and(|object| object.contains_key(key)) {
    return Ok(None);
  }
  optional_uuid(params, key).map(Some)
}

fn optional_string(params: &Value, key: &str) -> Result<Option<String>, (i32, String)> {
  match params.get(key) {
    None | Some(Value::Null) => Ok(None),
    Some(Value::String(value)) if value.len() <= 1024 => Ok(Some(value.clone())),
    Some(Value::String(_)) => Err((-32602, format!("{key} must not exceed 1024 characters"))),
    Some(_) => Err((-32602, format!("{key} must be a string or null"))),
  }
}

fn parse_optional_bounded_text(params: &Value, key: &str, max_len: usize) -> Result<Option<String>, (i32, String)> {
  match params.get(key) {
    None | Some(Value::Null) => Ok(None),
    Some(Value::String(value)) => {
      let trimmed = value.trim();
      if trimmed.is_empty() {
        return Err((-32602, format!("{key} must not be empty")));
      }
      if trimmed.len() > max_len {
        return Err((-32602, format!("{key} must not exceed {max_len} characters")));
      }
      Ok(Some(trimmed.to_string()))
    }
    Some(_) => Err((-32602, format!("{key} must be a string or null"))),
  }
}

fn optional_string_patch(params: &Value, key: &str) -> Result<Option<Option<String>>, (i32, String)> {
  if !params.as_object().is_some_and(|object| object.contains_key(key)) {
    return Ok(None);
  }
  optional_string(params, key).map(Some)
}

fn optional_json(params: &Value, key: &str) -> Result<Option<Value>, (i32, String)> {
  match params.get(key) {
    None | Some(Value::Null) => Ok(None),
    Some(value @ (Value::Object(_) | Value::Array(_))) => Ok(Some(value.clone())),
    Some(_) => Err((-32602, format!("{key} must be an object, array or null"))),
  }
}

fn optional_json_patch(params: &Value, key: &str) -> Result<Option<Option<Value>>, (i32, String)> {
  if !params.as_object().is_some_and(|object| object.contains_key(key)) {
    return Ok(None);
  }
  optional_json(params, key).map(Some)
}

fn optional_bool(params: &Value, key: &str) -> Result<Option<bool>, (i32, String)> {
  match params.get(key) {
    None => Ok(None),
    Some(Value::Bool(value)) => Ok(Some(*value)),
    Some(_) => Err((-32602, format!("{key} must be a boolean"))),
  }
}

fn parse_schedule_value(value: &Value, field: &str) -> Result<ScheduleValue, (i32, String)> {
  let obj = value
    .as_object()
    .ok_or_else(|| (-32602, format!("recurrence.{field} must be an object")))?;
  if obj.keys().any(|k| !matches!(k.as_str(), "date" | "local_date_time")) {
    return Err((
      -32602,
      format!("recurrence.{field} may only contain 'date' or 'local_date_time'"),
    ));
  }
  let date = obj.get("date").filter(|v| !v.is_null());
  let local = obj.get("local_date_time").filter(|v| !v.is_null());
  match (date, local) {
    (Some(Value::String(raw)), None) => NaiveDate::parse_from_str(raw, "%Y-%m-%d")
      .map(ScheduleValue::Date)
      .map_err(|_| (-32602, format!("recurrence.{field}.date must be YYYY-MM-DD"))),
    (None, Some(Value::String(raw))) => raw
      .parse::<NaiveDateTime>()
      .map(ScheduleValue::LocalDateTime)
      .map_err(|_| {
        (
          -32602,
          format!("recurrence.{field}.local_date_time must be a civil YYYY-MM-DDTHH:MM:SS timestamp without offset"),
        )
      }),
    _ => Err((
      -32602,
      format!("recurrence.{field} must specify exactly one of 'date' or 'local_date_time'"),
    )),
  }
}

fn parse_weekday(raw: &str) -> Result<Weekday, (i32, String)> {
  match raw.trim().to_ascii_lowercase().as_str() {
    "monday" => Ok(Weekday::Mon),
    "tuesday" => Ok(Weekday::Tue),
    "wednesday" => Ok(Weekday::Wed),
    "thursday" => Ok(Weekday::Thu),
    "friday" => Ok(Weekday::Fri),
    "saturday" => Ok(Weekday::Sat),
    "sunday" => Ok(Weekday::Sun),
    other => Err((
      -32602,
      format!("Unsupported recurrence weekday '{other}'; expected monday..sunday"),
    )),
  }
}

fn parse_recurrence(
  params: &Value,
  starts_at: DateTime<Utc>,
  all_day: bool,
) -> Result<Option<RecurrenceRule>, (i32, String)> {
  let Some(value) = params.get("recurrence") else {
    return Ok(None);
  };
  if value.is_null() {
    return Ok(None);
  }
  let obj = value
    .as_object()
    .ok_or_else(|| (-32602, "recurrence must be an object or null".to_string()))?;
  if let Some(unknown) = obj.keys().find(|key| {
    !matches!(
      key.as_str(),
      "frequency" | "interval" | "zone" | "start" | "end" | "weekdays" | "day" | "last_day" | "month"
    )
  }) {
    return Err((-32602, format!("Unknown recurrence parameter: {unknown}")));
  }

  let frequency = obj
    .get("frequency")
    .and_then(Value::as_str)
    .ok_or_else(|| (-32602, "recurrence.frequency is required".to_string()))?
    .trim()
    .to_ascii_lowercase();

  let interval_raw = match obj.get("interval") {
    None | Some(Value::Null) => 1i64,
    Some(v) => v
      .as_i64()
      .ok_or_else(|| (-32602, "recurrence.interval must be an integer".to_string()))?,
  };
  if !(1..=1000).contains(&interval_raw) {
    return Err((-32602, "recurrence.interval must be between 1 and 1000".to_string()));
  }
  let interval = NonZeroU32::new(interval_raw as u32).expect("validated positive interval");

  let zone_str = match obj.get("zone") {
    None | Some(Value::Null) => "UTC".to_string(),
    Some(Value::String(z)) if !z.trim().is_empty() && z.len() <= 128 => z.trim().to_string(),
    Some(_) => {
      return Err((
        -32602,
        "recurrence.zone must be a valid IANA timezone string".to_string(),
      ));
    }
  };
  let zone = AdmissionZone::try_from(zone_str)
    .map_err(|_| (-32602, "recurrence.zone must be a valid IANA timezone".to_string()))?;

  let start = match obj.get("start") {
    None | Some(Value::Null) => {
      if all_day {
        ScheduleValue::Date(starts_at.date_naive())
      } else {
        ScheduleValue::LocalDateTime(starts_at.with_timezone(&zone.timezone()).naive_local().trunc_subsecs(6))
      }
    }
    Some(raw) => parse_schedule_value(raw, "start")?,
  };

  let end = match obj.get("end") {
    None | Some(Value::Null) => None,
    Some(raw) => Some(parse_schedule_value(raw, "end")?),
  };

  let weekdays = match obj.get("weekdays") {
    None | Some(Value::Null) => Vec::new(),
    Some(Value::Array(items)) => {
      let mut parsed = Vec::with_capacity(items.len());
      let mut seen = HashSet::new();
      for item in items {
        let raw = item
          .as_str()
          .ok_or_else(|| (-32602, "recurrence.weekdays entries must be strings".to_string()))?;
        let wd = parse_weekday(raw)?;
        if !seen.insert(wd) {
          return Err((-32602, "recurrence.weekdays must not contain duplicates".to_string()));
        }
        parsed.push(wd);
      }
      parsed
    }
    Some(_) => return Err((-32602, "recurrence.weekdays must be an array".to_string())),
  };

  let day = match obj.get("day") {
    None | Some(Value::Null) => None,
    Some(v) => {
      let n = v
        .as_i64()
        .filter(|n| (1..=31).contains(n))
        .ok_or_else(|| (-32602, "recurrence.day must be an integer between 1 and 31".to_string()))?;
      Some(n as u32)
    }
  };
  let last_day = match obj.get("last_day") {
    None | Some(Value::Null) => false,
    Some(Value::Bool(b)) => *b,
    Some(_) => return Err((-32602, "recurrence.last_day must be a boolean".to_string())),
  };
  let month = match obj.get("month") {
    None | Some(Value::Null) => None,
    Some(v) => {
      let n = v.as_i64().filter(|n| (1..=12).contains(n)).ok_or_else(|| {
        (
          -32602,
          "recurrence.month must be an integer between 1 and 12".to_string(),
        )
      })?;
      Some(n as u32)
    }
  };

  let selector = match frequency.as_str() {
    "daily" if weekdays.is_empty() && day.is_none() && !last_day && month.is_none() => RecurrenceSelector::Daily,
    "weekly" if !weekdays.is_empty() && day.is_none() && !last_day && month.is_none() => {
      RecurrenceSelector::Weekly { weekdays }
    }
    "monthly" if weekdays.is_empty() && month.is_none() && (last_day != day.is_some()) => RecurrenceSelector::Monthly {
      day: if last_day {
        MonthDay::Last
      } else {
        MonthDay::Day(day.expect("validated monthly day"))
      },
    },
    "yearly" if weekdays.is_empty() && !last_day && month.is_some() && day.is_some() => RecurrenceSelector::Yearly {
      month: month.expect("validated yearly month"),
      day: day.expect("validated yearly day"),
    },
    _ => {
      return Err((
        -32602,
        "invalid recurrence selector combination for frequency".to_string(),
      ));
    }
  };

  let rule = myoxus_domain::scheduling::calendar::canonical_rule(RecurrenceRule {
    selector,
    interval,
    start,
    end,
    zone,
  });
  myoxus_domain::scheduling::calendar::validate_native_rule(&rule, starts_at, all_day).map_err(|_| {
    (
      -32602,
      "recurrence start, end, selector, and date kind must be valid and match the native event".to_string(),
    )
  })?;
  Ok(Some(rule))
}

fn parse_rsvp_status(params: &Value) -> Result<(RsvpStatus, &'static str), (i32, String)> {
  let raw = params
    .get("status")
    .and_then(Value::as_str)
    .ok_or_else(|| (-32602, "Missing required parameter: status".to_string()))?;
  match raw.trim().to_ascii_lowercase().as_str() {
    "accepted" => Ok((RsvpStatus::Accepted, "accepted")),
    "declined" => Ok((RsvpStatus::Declined, "declined")),
    "tentative" => Ok((RsvpStatus::Tentative, "tentative")),
    "needs_action" | "needs-action" | "needsaction" => Ok((RsvpStatus::NeedsAction, "needs_action")),
    _ => Err((
      -32602,
      "status must be one of 'accepted', 'declined', 'tentative', or 'needs_action'".to_string(),
    )),
  }
}

fn parse_recurrence_action(params: &Value) -> Result<(CalendarTimingChange, &'static str), (i32, String)> {
  let raw = params
    .get("action")
    .and_then(Value::as_str)
    .ok_or_else(|| (-32602, "Missing required parameter: action".to_string()))?;
  match raw.trim().to_ascii_lowercase().as_str() {
    "pause" => Ok((CalendarTimingChange::Pause, "pause")),
    "resume" => Ok((CalendarTimingChange::Resume, "resume")),
    "end" => Ok((CalendarTimingChange::End, "end")),
    _ => Err((-32602, "action must be one of 'pause', 'resume', or 'end'".to_string())),
  }
}

fn parse_create_reminders(params: &Value) -> Result<Option<Vec<ReminderInput>>, (i32, String)> {
  Ok(parse_reminders(params)?.map(|values| {
    values
      .into_iter()
      .map(|value| ReminderInput {
        minutes_before: value.minutes_before,
        channel: value.channel,
      })
      .collect()
  }))
}

fn parse_update_reminders(params: &Value) -> Result<Option<Vec<NativeEventReminderInput>>, (i32, String)> {
  parse_reminders(params)
}

fn parse_reminders(params: &Value) -> Result<Option<Vec<NativeEventReminderInput>>, (i32, String)> {
  let Some(value) = params.get("reminders") else {
    return Ok(None);
  };
  if value.is_null() {
    return Ok(Some(Vec::new()));
  }
  let values = value
    .as_array()
    .ok_or_else(|| (-32602, "reminders must be an array or null".to_string()))?;
  if values.len() > MAX_REMINDERS {
    return Err((
      -32602,
      format!("reminders must contain at most {MAX_REMINDERS} entries"),
    ));
  }
  values
    .iter()
    .map(|value| {
      let object = value
        .as_object()
        .ok_or_else(|| (-32602, "each reminder must be an object".to_string()))?;
      if object
        .keys()
        .any(|key| !matches!(key.as_str(), "minutes_before" | "channel"))
      {
        return Err((
          -32602,
          "reminder objects may only contain minutes_before and channel".to_string(),
        ));
      }
      let minutes_before = object
        .get("minutes_before")
        .and_then(Value::as_i64)
        .filter(|value| *value >= 0 && *value <= i32::MAX as i64)
        .ok_or_else(|| {
          (
            -32602,
            "reminder minutes_before must be a non-negative integer".to_string(),
          )
        })? as i32;
      let channel = object.get("channel").and_then(Value::as_str).unwrap_or("in_app");
      if !matches!(channel, "in_app" | "email" | "push") {
        return Err((-32602, "reminder channel must be in_app, email or push".to_string()));
      }
      Ok(NativeEventReminderInput {
        minutes_before,
        channel: channel.to_string(),
      })
    })
    .collect::<Result<Vec<_>, _>>()
    .map(Some)
}

fn parse_update_scope(params: &Value) -> Result<UpdateScope, (i32, String)> {
  match params.get("scope").and_then(Value::as_str).unwrap_or("all") {
    "all" => Ok(UpdateScope::All),
    "this" => Ok(UpdateScope::This {
      instance_start: parse_timestamp(params, "instance_start")?,
    }),
    _ => Err((-32602, "scope must be all or this".to_string())),
  }
}

fn parse_delete_scope(params: &Value) -> Result<DeleteScope, (i32, String)> {
  match params.get("scope").and_then(Value::as_str).unwrap_or("all") {
    "all" => Ok(DeleteScope::All),
    "this" => Ok(DeleteScope::This {
      instance_start: parse_timestamp(params, "instance_start")?,
    }),
    _ => Err((-32602, "scope must be all or this".to_string())),
  }
}

fn ensure_update_present(update: &NativeEventUpdate) -> Result<(), (i32, String)> {
  if update.title.is_none()
    && update.description_delta.is_none()
    && update.location.is_none()
    && update.starts_at.is_none()
    && update.ends_at.is_none()
    && update.all_day.is_none()
    && update.all_members.is_none()
    && update.tag_id.is_none()
    && update.source_doc_id.is_none()
    && update.participants.is_none()
    && update.reminders.is_none()
  {
    return Err((
      -32602,
      "calendar update must contain at least one mutable field".to_string(),
    ));
  }
  Ok(())
}

fn event_json(event: &CalendarEvent, source_external_ids: &HashMap<Uuid, String>) -> Value {
  json!({
    "id": event.id,
    "origin": event.origin,
    "workspaceId": event.workspace_id,
    "startsAt": event.starts_at,
    "endsAt": event.ends_at,
    "title": event.title,
    "description": event.description,
    "location": event.location,
    "allDay": event.all_day,
    "allMembers": event.all_members,
    "tagId": event.tag_id,
    "sourceExternalId": event.source_doc_id.and_then(|doc_id| source_external_ids.get(&doc_id)),
    "recurrenceParentId": event.recurrence_parent_id,
    "updatedAt": event.updated_at,
  })
}

fn participants_json(participants: &[CalendarEventParticipant]) -> Vec<Value> {
  participants
    .iter()
    .map(|p| {
      json!({
        "id": p.id,
        "userId": p.user_id,
        "email": p.email,
        "displayName": p.display_name,
        "responseStatus": p.response_status,
        "isOrganizer": p.is_organizer,
      })
    })
    .collect()
}

fn reminders_json(reminders: &[CalendarReminder]) -> Vec<Value> {
  reminders
    .iter()
    .map(|r| {
      json!({
        "id": r.id,
        "channel": r.channel,
        "minutesBefore": r.minutes_before,
        "scheduledFor": r.scheduled_for,
        "deliveredAt": r.delivered_at,
      })
    })
    .collect()
}

fn instances_json(event: &CalendarEvent, instances: &[CalendarEventInstance]) -> Vec<Value> {
  instances
    .iter()
    .map(|inst| {
      let override_title = inst
        .override_payload
        .as_ref()
        .and_then(|p| p.get("title"))
        .and_then(Value::as_str);
      let override_description = inst
        .override_payload
        .as_ref()
        .and_then(|p| p.get("description"))
        .and_then(Value::as_str);
      let override_location = inst
        .override_payload
        .as_ref()
        .and_then(|p| p.get("location"))
        .and_then(Value::as_str);
      json!({
        "id": inst.id,
        "eventId": inst.event_id,
        "instanceStart": inst.instance_start,
        "instanceEnd": inst.instance_end,
        "isOverride": inst.is_override,
        "isCancelled": inst.is_cancelled,
        "title": override_title.or(event.title.as_deref()),
        "description": override_description.or(event.description.as_deref()),
        "location": override_location.or(event.location.as_deref()),
      })
    })
    .collect()
}

fn schedule_value_json(value: ScheduleValue) -> Value {
  match value {
    ScheduleValue::Date(date) => json!({
      "date": date.to_string(),
      "localDateTime": Value::Null,
    }),
    ScheduleValue::LocalDateTime(local) => json!({
      "date": Value::Null,
      "localDateTime": local.format("%Y-%m-%dT%H:%M:%S%.f").to_string(),
    }),
  }
}

fn weekday_label(day: Weekday) -> &'static str {
  match day {
    Weekday::Mon => "monday",
    Weekday::Tue => "tuesday",
    Weekday::Wed => "wednesday",
    Weekday::Thu => "thursday",
    Weekday::Fri => "friday",
    Weekday::Sat => "saturday",
    Weekday::Sun => "sunday",
  }
}

fn recurrence_rule_json(rule: &RecurrenceRule) -> Value {
  let zone: String = rule.zone.into();
  let date_only = matches!(rule.start, ScheduleValue::Date(_));
  let (frequency, weekdays, day, last_day, month) = match &rule.selector {
    RecurrenceSelector::Daily => ("daily", Vec::new(), None, false, None),
    RecurrenceSelector::Weekly { weekdays } => (
      "weekly",
      weekdays.iter().copied().map(weekday_label).collect(),
      None,
      false,
      None,
    ),
    RecurrenceSelector::Monthly { day } => match day {
      MonthDay::Day(d) => ("monthly", Vec::new(), Some(*d), false, None),
      MonthDay::Last => ("monthly", Vec::new(), None, true, None),
    },
    RecurrenceSelector::Yearly { month, day } => ("yearly", Vec::new(), Some(*day), false, Some(*month)),
  };
  json!({
    "frequency": frequency,
    "interval": rule.interval.get(),
    "zone": zone,
    "dateOnly": date_only,
    "start": schedule_value_json(rule.start),
    "end": rule.end.map(schedule_value_json),
    "weekdays": weekdays,
    "day": day,
    "lastDay": last_day,
    "month": month,
  })
}

fn recurrence_json(timing: &CalendarTiming) -> Value {
  let zone: String = timing.zone.into();
  let (rule, source_rrule) = match &timing.rule {
    Some(CalendarTimingRule::Fixed { rule }) => (Some(recurrence_rule_json(rule)), None),
    Some(CalendarTimingRule::ImportedCalendar { rrule, .. }) => (None, Some(rrule.as_str())),
    None => (None, None),
  };
  let read_only = rule.is_none();
  json!({
    "id": timing.id,
    "revision": timing.revision,
    "zone": zone,
    "lifecycle": timing.lifecycle,
    "endsBefore": timing.ends_before,
    "pausedAt": timing.paused_at,
    "readOnly": read_only,
    "rule": rule,
    "sourceRrule": source_rrule,
    "unsupportedReason": timing.blocked_reason,
  })
}

fn detailed_event_json(
  event: &CalendarEvent,
  workspace_id: Uuid,
  source_external_ids: &HashMap<Uuid, String>,
  timing: Option<&CalendarTiming>,
  instances: &[CalendarEventInstance],
) -> Value {
  let recurrence_id = event.payload["recurrenceId"]
    .as_str()
    .and_then(|raw| myoxus_application::calendar::projection::original_key(raw).ok());
  json!({
    "id": event.id,
    "origin": event.origin,
    "workspaceId": workspace_id,
    "startsAt": event.starts_at,
    "endsAt": event.ends_at,
    "title": event.title,
    "description": event.description,
    "descriptionDelta": event.description_delta,
    "location": event.location,
    "allDay": event.all_day,
    "allMembers": event.all_members,
    "tagId": event.tag_id,
    "sourceExternalId": event.source_doc_id.and_then(|doc_id| source_external_ids.get(&doc_id)),
    "recurrenceParentId": event.recurrence_parent_id,
    "recurrenceId": recurrence_id,
    "updatedAt": event.updated_at,
    "participants": participants_json(&event.participants),
    "reminders": reminders_json(&event.reminders),
    "recurrence": timing.map(recurrence_json),
    "instances": instances_json(event, instances),
  })
}

fn tag_json(tag: &CalendarEventTag) -> Value {
  json!({
    "id": tag.id,
    "workspaceId": tag.workspace_id,
    "name": tag.name,
    "color": tag.color,
    "createdAt": tag.created_at,
    "updatedAt": tag.updated_at,
  })
}

fn map_auth_error(error: AuthError) -> (i32, String) {
  match error {
    AuthError::NotFound(_) => (-32004, "CALENDAR_EVENT_NOT_FOUND: calendar event not found".to_string()),
    AuthError::ActionForbidden => (
      -32003,
      "CALENDAR_PERMISSION_DENIED: calendar action is not allowed".to_string(),
    ),
    AuthError::InvalidInput(message) if message.starts_with("RESULT_TOO_LARGE:") => (-32009, message),
    AuthError::InvalidInput(message) => (-32602, message),
    AuthError::Storage(_) => (
      -32002,
      "MIX_MCP_CALENDAR_SERVICE_FAILED: calendar operation failed".to_string(),
    ),
    _ => (
      -32002,
      "MIX_MCP_CALENDAR_SERVICE_FAILED: calendar operation failed".to_string(),
    ),
  }
}

fn map_tag_auth_error(error: AuthError) -> (i32, String) {
  match error {
    AuthError::NotFound(_) => (
      -32004,
      "CALENDAR_TAG_NOT_FOUND: calendar event tag not found".to_string(),
    ),
    other => map_auth_error(other),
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
