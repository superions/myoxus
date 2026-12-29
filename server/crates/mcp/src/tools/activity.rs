// SPDX-License-Identifier: AGPL-3.0-or-later
//! MCP Phase 6 user Inbox notifications, workspace recent activity, redacted
//! document audit feed, and read-only user preferences tool handlers
//! (`MCP-FC-23`).
//!
//! Tools implemented:
//! - `notification_list`              (`read:workspaces`, API-key owner Inbox Phases 1–2 only)
//! - `notification_mark_read`         (`write:workspaces`, API-key owner Inbox only, required `idempotency_key`)
//! - `notification_mark_all_read`     (`write:workspaces`, API-key owner Inbox only, required `idempotency_key`)
//! - `workspace_recent_activity_list` (`read:docs`, `WorkspaceAction::Read` + per-doc `DocAction::Read`)
//! - `doc_audit_list`                 (`read:docs`, `DocAction::Read`, redacted document-domain audit projection)
//! - `user_preferences_get`           (`read:workspaces`, API-key owner read-only preferences)
//!
//! NOTE: Locked Phase 3 of `todo/document-change-notifications.md`
//! (`DNOT-06`–`DNOT-07` contributor notifications) remains strictly excluded.

use chrono::{DateTime, Utc};
use myoxus_application::mcp::phase6_ops::{DocAuditListInput, NotificationListInput};
use myoxus_domain::permission::{DocAction, WorkspaceAction};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::auth::McpAuthContext;

use super::xws::{HandlerError, map_phase6_ops_error, phase6_ops_service};
use super::{
  McpToolState, assert_doc_permission, assert_workspace_permission, begin_mcp_idempotency_with_payload,
  check_workspace_membership, finish_or_abort_mcp_write, mcp_json_response, require_mcp_scope,
  resolve_doc_in_workspace, resolve_external_document_for_mcp, with_internal_document_identity,
};

/// Canonical Phases 1–2 notification types aligned with GraphQL
/// `NotificationTypeType`. Locked Phase 3 contributor notification types are
/// excluded.
fn normalize_notification_type_filter(raw: &str) -> Result<Vec<String>, HandlerError> {
  let normalized = raw.trim().to_ascii_lowercase();
  let mapped: &[&str] = match normalized.as_str() {
    "general" => &["general"],
    "mention" => &["mention"],
    "comment" => &["comment"],
    "comment_reply" | "commentreply" => &["comment_reply"],
    "invitation" | "invite" | "workspace_invitation" => &["invitation"],
    "invitation_accepted" | "invitationaccepted" => &["invitation_accepted"],
    "invitation_blocked" | "invitationblocked" => &["invitation_blocked"],
    "member_approval" | "memberapproval" => &["member_approval"],
    "member_approved" | "memberapproved" => &["member_approved"],
    "member_approval_declined" | "memberapprovaldeclined" => &["member_approval_declined"],
    "member_removed" | "memberremoved" => &["member_removed"],
    "role_changed" | "rolechanged" => &["role_changed"],
    "comment_mention" | "commentmention" => &["comment_mention"],
    "calendar_reminder" | "calendarreminder" => &["calendar_reminder"],
    "calendar_protocol_ready" | "calendarprotocolready" => &["calendar_protocol_ready"],
    "database_row_reminder" | "databaserowreminder" => &["database_row_reminder"],
    "database.row.assigned" | "database_row_assigned" | "databaserowassigned" => {
      &["database.row.assigned", "database_row_assigned"]
    }
    "database.task.changed" | "database_task_changed" | "databasetaskchanged" => &["database.task.changed"],
    "doc_shared" | "document_shared" | "documentshared" => &["doc_shared"],
    "workspace_content_moved" | "workspacecontentmoved" => &["workspace_content_moved"],
    "document_changed" | "documentchanged" => &["document_changed"],
    "document_review.requested" | "document_review_requested" | "documentreviewrequested" => {
      &["document_review.requested"]
    }
    "document_review.reminder" | "document_review_reminder" | "documentreviewreminder" => &["document_review.reminder"],
    "document_review.approved" | "document_review_approved" | "documentreviewapproved" => &["document_review.approved"],
    "document_review.changes_requested" | "document_review_changes_requested" | "documentreviewchangesrequested" => {
      &["document_review.changes_requested"]
    }
    "document_review.attention_required" | "document_review_attention_required" | "documentreviewattentionrequired" => {
      &["document_review.attention_required"]
    }
    _ => {
      return Err((-32602, format!("Unsupported notification type filter '{raw}'")));
    }
  };
  Ok(mapped.iter().map(|s| (*s).to_string()).collect())
}

const VALID_DOC_AUDIT_GROUPS: &[&str] = &[
  "document_lifecycle",
  "metadata_policy",
  "status_schema",
  "status_transition",
  "document_type",
  "version_policy",
  "workspace_settings",
  "document_metadata",
  "document_version",
  "pdf_export",
];

// ─── notification_list ───────────────────────────────────────────────────────

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NotificationListRequest {
  #[serde(default)]
  first: Option<i64>,
  #[serde(default)]
  offset: Option<i64>,
  #[serde(default)]
  after: Option<String>,
  #[serde(default)]
  include_read: bool,
  #[serde(default)]
  types: Option<Vec<String>>,
}

#[tracing::instrument(skip_all)]
pub(super) async fn notification_list(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "read:workspaces")?;
  let req: NotificationListRequest = serde_json::from_value(params.clone())
    .map_err(|err| (-32602, format!("Invalid notification_list arguments: {err}")))?;

  if let Some(first) = req.first
    && !(1..=100).contains(&first)
  {
    return Err((-32602, "first must be between 1 and 100".to_string()));
  }
  if let Some(offset) = req.offset
    && offset < 0
  {
    return Err((-32602, "offset must be non-negative".to_string()));
  }
  let notification_types = match req.types {
    None => None,
    Some(list) if list.is_empty() => {
      return Err((
        -32602,
        "types filter must contain at least one notification type".to_string(),
      ));
    }
    Some(list) => {
      let mut mapped = Vec::new();
      for item in list {
        mapped.extend(normalize_notification_type_filter(&item)?);
      }
      Some(mapped)
    }
  };

  let svc = phase6_ops_service(state)?;
  // Strictly scoped to `auth.user_id` — never accepts an arbitrary user_id.
  let output = svc
    .notification_list(
      auth.user_id,
      NotificationListInput {
        first: req.first,
        offset: req.offset,
        after: req.after.and_then(|c| {
          let t = c.trim();
          (!t.is_empty()).then(|| t.to_string())
        }),
        include_read: req.include_read,
        notification_types,
      },
    )
    .await
    .map_err(map_phase6_ops_error)?;
  let payload = serde_json::to_value(&output)
    .map_err(|_| (-32002, "notification_list response could not be serialized".to_string()))?;
  Ok(mcp_json_response(payload))
}

// ─── notification_mark_read ──────────────────────────────────────────────────

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct NotificationMarkReadRequest {
  notification_id: Uuid,
  #[serde(rename = "idempotency_key")]
  _idempotency_key: String,
}

#[tracing::instrument(skip_all)]
pub(super) async fn notification_mark_read(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "write:workspaces")?;
  let req: NotificationMarkReadRequest = serde_json::from_value(params.clone())
    .map_err(|err| (-32602, format!("Invalid notification_mark_read arguments: {err}")))?;

  let svc = phase6_ops_service(state)?;
  let semantic = json!({
    "user_id": auth.user_id,
    "notification_id": req.notification_id,
  });
  let guard =
    match begin_mcp_idempotency_with_payload("notification_mark_read", params, Some(&semantic), auth, state).await? {
      Ok(guard) => guard,
      Err(response) => return Ok(response),
    };

  let outcome = async {
    // Strictly scoped to `auth.user_id` — cannot mark another user's inbox row.
    let updated = svc
      .notification_mark_read(auth.user_id, req.notification_id)
      .await
      .map_err(map_phase6_ops_error)?;
    let payload = serde_json::to_value(&updated).map_err(|_| {
      (
        -32002,
        "notification_mark_read response could not be serialized".to_string(),
      )
    })?;
    Ok(mcp_json_response(payload))
  }
  .await;

  finish_or_abort_mcp_write(guard, state, auth, outcome).await
}

// ─── notification_mark_all_read ──────────────────────────────────────────────

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct NotificationMarkAllReadRequest {
  #[serde(rename = "idempotency_key")]
  _idempotency_key: String,
}

#[tracing::instrument(skip_all)]
pub(super) async fn notification_mark_all_read(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "write:workspaces")?;
  let _req: NotificationMarkAllReadRequest = serde_json::from_value(params.clone())
    .map_err(|err| (-32602, format!("Invalid notification_mark_all_read arguments: {err}")))?;

  let svc = phase6_ops_service(state)?;
  let semantic = json!({ "user_id": auth.user_id });
  let guard =
    match begin_mcp_idempotency_with_payload("notification_mark_all_read", params, Some(&semantic), auth, state).await?
    {
      Ok(guard) => guard,
      Err(response) => return Ok(response),
    };

  let outcome = async {
    let updated = svc
      .notification_mark_all_read(auth.user_id)
      .await
      .map_err(map_phase6_ops_error)?;
    let payload = serde_json::to_value(&updated).map_err(|_| {
      (
        -32002,
        "notification_mark_all_read response could not be serialized".to_string(),
      )
    })?;
    Ok(mcp_json_response(payload))
  }
  .await;

  finish_or_abort_mcp_write(guard, state, auth, outcome).await
}

// ─── workspace_recent_activity_list ──────────────────────────────────────────

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkspaceRecentActivityListRequest {
  workspace_id: Uuid,
  #[serde(default)]
  limit: Option<i64>,
  #[serde(default)]
  offset: Option<i64>,
  #[serde(default)]
  include_last_accessed_members: bool,
  #[serde(default)]
  member_limit_per_doc: Option<i64>,
}

#[tracing::instrument(skip_all)]
pub(super) async fn workspace_recent_activity_list(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "read:docs")?;
  let req: WorkspaceRecentActivityListRequest = serde_json::from_value(params.clone()).map_err(|err| {
    (
      -32602,
      format!("Invalid workspace_recent_activity_list arguments: {err}"),
    )
  })?;
  let limit = req.limit.unwrap_or(20);
  if !(1..=100).contains(&limit) {
    return Err((-32602, "limit must be between 1 and 100".to_string()));
  }
  let offset = req.offset.unwrap_or(0);
  if offset < 0 {
    return Err((-32602, "offset must be non-negative".to_string()));
  }
  let member_limit_per_doc = req.member_limit_per_doc.unwrap_or(5);
  if !(1..=20).contains(&member_limit_per_doc) {
    return Err((-32602, "member_limit_per_doc must be between 1 and 20".to_string()));
  }

  check_workspace_membership(&state.workspace_service, auth.user_id, req.workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, req.workspace_id, WorkspaceAction::Read).await?;

  let svc = phase6_ops_service(state)?;
  let output = svc
    .workspace_recent_activity_list(
      auth.user_id,
      req.workspace_id,
      limit,
      offset,
      req.include_last_accessed_members,
      member_limit_per_doc,
    )
    .await
    .map_err(map_phase6_ops_error)?;
  let payload = serde_json::to_value(&output).map_err(|_| {
    (
      -32002,
      "workspace_recent_activity_list response could not be serialized".to_string(),
    )
  })?;
  Ok(mcp_json_response(payload))
}

// ─── doc_audit_list ──────────────────────────────────────────────────────────

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DocAuditListRequest {
  workspace_id: Uuid,
  external_id: String,
  #[serde(default)]
  groups: Option<Vec<String>>,
  #[serde(default)]
  event_key_prefix: Option<String>,
  #[serde(default)]
  from: Option<String>,
  #[serde(default)]
  to: Option<String>,
  #[serde(default)]
  limit: Option<i64>,
  #[serde(default)]
  offset: Option<i64>,
}

fn parse_optional_rfc3339(raw: Option<String>, field: &str) -> Result<Option<DateTime<Utc>>, HandlerError> {
  let Some(value) = raw else {
    return Ok(None);
  };
  let trimmed = value.trim();
  if trimmed.is_empty() {
    return Ok(None);
  }
  DateTime::parse_from_rfc3339(trimmed)
    .map(|dt| Some(dt.with_timezone(&Utc)))
    .map_err(|_| (-32602, format!("{field} must be a valid RFC3339 timestamp")))
}

#[tracing::instrument(skip_all)]
pub(super) async fn doc_audit_list(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "read:docs")?;
  let req: DocAuditListRequest = serde_json::from_value(params.clone())
    .map_err(|err| (-32602, format!("Invalid doc_audit_list arguments: {err}")))?;
  let limit = req.limit.unwrap_or(50);
  if !(1..=200).contains(&limit) {
    return Err((-32602, "limit must be between 1 and 200".to_string()));
  }
  let offset = req.offset.unwrap_or(0);
  if offset < 0 {
    return Err((-32602, "offset must be non-negative".to_string()));
  }
  let groups = match req.groups {
    None => None,
    Some(list) if list.is_empty() => None,
    Some(list) => {
      let mut normalized = Vec::with_capacity(list.len());
      for group in list {
        let key = group.trim().to_ascii_lowercase();
        if !VALID_DOC_AUDIT_GROUPS.contains(&key.as_str()) {
          return Err((-32602, format!("Unsupported document audit group '{group}'")));
        }
        normalized.push(key);
      }
      Some(normalized)
    }
  };
  let event_key_prefix = match req.event_key_prefix {
    None => None,
    Some(prefix) => {
      let trimmed = prefix.trim();
      if trimmed.is_empty() {
        None
      } else if trimmed.len() > 160 {
        return Err((-32602, "event_key_prefix must be at most 160 characters".to_string()));
      } else {
        Some(trimmed.to_string())
      }
    }
  };
  let from = parse_optional_rfc3339(req.from, "from")?;
  let to = parse_optional_rfc3339(req.to, "to")?;

  // Enforce workspace membership + live DocAction::Read before querying the
  // document-domain audit projection.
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

  let svc = phase6_ops_service(state)?;
  let output = svc
    .doc_audit_list(
      auth.user_id,
      req.workspace_id,
      resolved.internal_id,
      &resolved.external_id,
      DocAuditListInput {
        groups,
        event_key_prefix,
        from,
        to,
        limit,
        offset,
      },
    )
    .await
    .map_err(map_phase6_ops_error)?;
  let payload = serde_json::to_value(&output)
    .map_err(|_| (-32002, "doc_audit_list response could not be serialized".to_string()))?;
  Ok(with_internal_document_identity(
    mcp_json_response(payload),
    resolved.internal_id,
  ))
}

// ─── user_preferences_get ────────────────────────────────────────────────────

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UserPreferencesGetRequest {}

#[tracing::instrument(skip_all)]
pub(super) async fn user_preferences_get(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "read:workspaces")?;
  let _req: UserPreferencesGetRequest = serde_json::from_value(params.clone())
    .map_err(|err| (-32602, format!("Invalid user_preferences_get arguments: {err}")))?;

  let svc = phase6_ops_service(state)?;
  // Strictly scoped to `auth.user_id` — read-only.
  let output = svc
    .user_preferences_get(auth.user_id)
    .await
    .map_err(map_phase6_ops_error)?;
  let payload = serde_json::to_value(&output).map_err(|_| {
    (
      -32002,
      "user_preferences_get response could not be serialized".to_string(),
    )
  })?;
  Ok(mcp_json_response(payload))
}
