// SPDX-License-Identifier: AGPL-3.0-or-later
//! MCP workspace listing, page CRUD/search/projection, document graph, and folder/organizer handlers.

use std::collections::HashSet;

use base64::Engine;
use serde_json::{Value, json};
use uuid::Uuid;

use chrono::{DateTime, Utc};
use myoxus_application::auth::AuthError;
use myoxus_application::doc::{DocLoadCancellation, DocService, DocSpaceKind, PageLifecycleRepairMode};
use myoxus_application::mcp::phase4::{
  McpAdvancedSearchRequest, McpMetadataIndexQueryRequest, McpPhase4Error, McpPhase4Services, McpRagContextMatchRequest,
  McpSearchSortBy, McpSortDirection,
};
use myoxus_application::organizer::{
  CreateOrganizerFolder, CreateOrganizerLink, OrganizerError, OrganizerLinkType, OrganizerRow, OrganizerService,
  OrganizerSnapshotNode, UpdateOrganizerFolder, UpdateOrganizerLink,
};
use myoxus_application::workspace_content_operation::link::{WorkspaceContentLinkError, WorkspaceContentLinkService};
use myoxus_domain::document_graph::{
  DocumentGraphMetadataFilter, DocumentGraphPage, DocumentGraphQuery, DocumentGraphReadModel, DocumentGraphTargetState,
};
use myoxus_domain::document_key::DocumentKey;
use myoxus_domain::entities::{Doc, DocEditorKind, DocKind, DocListFilter, DocumentInventoryScope};
use myoxus_domain::permission::{DocAction, WorkspaceAction};

use crate::auth::McpAuthContext;

use super::shared::{
  assert_doc_permission, assert_workspace_permission, begin_mcp_idempotency, begin_optional_mcp_idempotency,
  begin_optional_mcp_idempotency_with_payload, check_workspace_membership, finish_or_abort_mcp_write, mcp_i64_param,
  mcp_json_response, optional_mcp_write, parse_graph_direction, parse_optional_string, parse_optional_uuid, parse_uuid,
  require_mcp_scope, required_string, resolve_doc_in_workspace, resolve_external_document_for_mcp,
  resolve_external_document_ids_for_mcp, with_internal_document_identity,
};
use super::{McpToolState, document};

// ─── Phase 4 shared adapter helpers ──────────────────────────────────────────

pub(super) fn phase4_services(state: &McpToolState) -> Result<&dyn McpPhase4Services, (i32, String)> {
  state.phase4_services.as_deref().ok_or_else(|| {
    (
      -32002,
      "Phase 4 search, metadata taxonomy, and OKF services are not enabled on this MCP server".to_string(),
    )
  })
}

pub(super) fn map_phase4_error(error: McpPhase4Error) -> (i32, String) {
  match error {
    McpPhase4Error::Forbidden(msg) => (-32003, msg),
    McpPhase4Error::NotFound(msg) => (-32004, msg),
    McpPhase4Error::InvalidInput(msg) => (-32602, msg),
    McpPhase4Error::Conflict(msg) => (-32009, msg),
    McpPhase4Error::TooLarge(msg) => (-32009, format!("RESULT_TOO_LARGE: {msg}")),
    McpPhase4Error::Unavailable(msg) | McpPhase4Error::Internal(msg) => (-32002, msg),
  }
}

fn parse_optional_bool(params: &Value, key: &str, default: bool) -> Result<bool, (i32, String)> {
  match params.get(key) {
    None | Some(Value::Null) => Ok(default),
    Some(Value::Bool(value)) => Ok(*value),
    Some(_) => Err((-32602, format!("{key} must be a boolean"))),
  }
}

fn parse_optional_bool_tri(params: &Value, key: &str) -> Result<Option<bool>, (i32, String)> {
  match params.get(key) {
    None | Some(Value::Null) => Ok(None),
    Some(Value::Bool(value)) => Ok(Some(*value)),
    Some(_) => Err((-32602, format!("{key} must be a boolean"))),
  }
}

fn parse_optional_string_vec(params: &Value, key: &str, max_items: usize) -> Result<Vec<String>, (i32, String)> {
  match params.get(key) {
    None | Some(Value::Null) => Ok(Vec::new()),
    Some(Value::Array(items)) => {
      if items.len() > max_items {
        return Err((-32602, format!("{key} must contain at most {max_items} items")));
      }
      items
        .iter()
        .map(|item| {
          item
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| (-32602, format!("{key} must contain non-empty strings")))
        })
        .collect()
    }
    Some(_) => Err((-32602, format!("{key} must be an array of strings"))),
  }
}

fn parse_optional_uuid_vec(params: &Value, key: &str, max_items: usize) -> Result<Vec<Uuid>, (i32, String)> {
  let raw = parse_optional_string_vec(params, key, max_items)?;
  raw
    .into_iter()
    .map(|value| Uuid::parse_str(&value).map_err(|_| (-32602, format!("{key} contains invalid UUID '{value}'"))))
    .collect()
}

fn parse_optional_doc_kinds(params: &Value, key: &str) -> Result<Vec<DocKind>, (i32, String)> {
  let raw = parse_optional_string_vec(params, key, 10)?;
  raw
    .into_iter()
    .map(|value| match value.as_str() {
      "content" => Ok(DocKind::Content),
      "overview" => Ok(DocKind::Overview),
      "database_row" => Ok(DocKind::DatabaseRow),
      "template" => Ok(DocKind::Template),
      "guide" => Ok(DocKind::Guide),
      _ => Err((
        -32602,
        format!("{key} entries must be one of: content, overview, database_row, template, guide"),
      )),
    })
    .collect()
}

fn parse_optional_rfc3339(params: &Value, key: &str) -> Result<Option<DateTime<Utc>>, (i32, String)> {
  match params.get(key) {
    None | Some(Value::Null) => Ok(None),
    Some(Value::String(raw)) => DateTime::parse_from_rfc3339(raw.trim())
      .map(|dt| Some(dt.with_timezone(&Utc)))
      .map_err(|_| (-32602, format!("{key} must be a valid RFC 3339 date-time"))),
    Some(_) => Err((-32602, format!("{key} must be an RFC 3339 string or null"))),
  }
}

fn parse_graph_metadata_filter(params: &Value) -> Result<Option<DocumentGraphMetadataFilter>, (i32, String)> {
  let Some(raw) = params.get("metadata_filter") else {
    return Ok(None);
  };
  if raw.is_null() {
    return Ok(None);
  }
  let obj = raw
    .as_object()
    .ok_or_else(|| (-32602, "metadata_filter must be an object".to_string()))?;
  for key in obj.keys() {
    if !matches!(key.as_str(), "statuses" | "document_types" | "classifications") {
      return Err((-32602, format!("unknown metadata_filter property: {key}")));
    }
  }
  let filter = DocumentGraphMetadataFilter {
    statuses: parse_optional_string_vec(raw, "statuses", 32)?,
    document_types: parse_optional_string_vec(raw, "document_types", 32)?,
    classifications: parse_optional_string_vec(raw, "classifications", 32)?,
  };
  if filter.statuses.is_empty() && filter.document_types.is_empty() && filter.classifications.is_empty() {
    Ok(None)
  } else {
    Ok(Some(filter))
  }
}

// ─── P10 Database / Graph / Template / Automation tools ─────────────────────

pub(super) async fn document_graph_read(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  require_mcp_scope(auth, "read:document_graph")?;
  let graph = state.document_graph_service.as_ref().ok_or_else(|| {
    (
      -32002,
      "Document Graph service is not enabled on this MCP server".to_string(),
    )
  })?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  let external_id = parse_optional_string(params, "external_id")?;
  let resolved_focus = match external_id {
    Some(external_id) => Some(resolve_external_document_for_mcp(&state.doc_service, workspace_id, &external_id).await?),
    None => None,
  };
  let doc_id = resolved_focus.as_ref().map(|resolved| resolved.internal_id);
  if let Some(focus_id) = doc_id {
    assert_doc_permission(state, auth.user_id, workspace_id, focus_id, DocAction::Read).await?;
  }
  let direction = parse_graph_direction(params)?;
  let page = DocumentGraphPage {
    first: mcp_i64_param(params, "limit", 50).clamp(1, 200),
    offset: mcp_i64_param(params, "offset", 0).max(0),
  };
  let include_occurrences = parse_optional_bool(params, "include_occurrences", false)?;
  let depth = match params.get("depth") {
    None | Some(Value::Null) => 1_u8,
    Some(value) => value
      .as_u64()
      .filter(|d| (1..=3).contains(d))
      .map(|d| d as u8)
      .ok_or_else(|| (-32602, "depth must be an integer between 1 and 3".to_string()))?,
  };
  let include_orphans = parse_optional_bool(params, "include_orphans", false)?;
  let metadata_filter = parse_graph_metadata_filter(params)?;
  let include_index_status = parse_optional_bool(params, "include_index_status", false)?;

  let model = graph
    .read_workspace_graph(
      auth.user_id,
      workspace_id,
      DocumentGraphQuery {
        focus_doc_id: doc_id,
        direction,
        page,
        metadata_filter,
        include_occurrences,
        depth,
        include_orphans,
      },
    )
    .await
    .map_err(|error| (-32002, format!("{}: {}", error.code, error.message)))?;
  let graph_json = document_graph_external_json(&state.doc_service, workspace_id, model).await?;
  if include_index_status {
    let (summary, doc_state) = graph
      .index_status(auth.user_id, workspace_id, doc_id)
      .await
      .map_err(|error| (-32002, format!("{}: {}", error.code, error.message)))?;
    let projected_doc_state = doc_state.map(|state_row| {
      json!({
        "externalId": resolved_focus.as_ref().map(|r| r.external_id.as_str()).unwrap_or(""),
        "sourceUpdatedAt": state_row.source_updated_at,
        "indexedAt": state_row.indexed_at,
        "queuedAt": state_row.queued_at,
        "startedAt": state_row.started_at,
        "failedAt": state_row.failed_at,
        "staleState": state_row.stale_state,
        "errorCode": state_row.error_code,
        "errorMessage": state_row.error_message,
        "attemptCount": state_row.attempt_count,
        "occurrenceCount": state_row.occurrence_count,
      })
    });
    return Ok(mcp_json_response(json!({
      "graph": graph_json,
      "indexStatus": {
        "summary": summary,
        "document": projected_doc_state,
      }
    })));
  }
  Ok(mcp_json_response(json!({ "graph": graph_json })))
}

pub(super) async fn document_graph_external_json(
  doc_service: &DocService,
  workspace_id: Uuid,
  model: DocumentGraphReadModel,
) -> Result<Value, (i32, String)> {
  let mut internal_ids = HashSet::new();
  internal_ids.extend(model.nodes.iter().filter_map(|node| node.doc_id));
  for edge in &model.edges {
    internal_ids.insert(edge.source_doc_id);
    if edge.target_state == DocumentGraphTargetState::Available {
      internal_ids.extend(edge.target_doc_id);
    }
    for occurrence in &edge.occurrences {
      internal_ids.insert(occurrence.source_doc_id);
      if occurrence.target_state == DocumentGraphTargetState::Available {
        internal_ids.extend(occurrence.target_doc_id);
      }
    }
  }
  internal_ids.extend(
    model
      .database_references
      .iter()
      .filter_map(|reference| reference.resolved_target_doc_id),
  );
  let internal_ids = internal_ids.into_iter().collect::<Vec<_>>();
  let external_ids = resolve_external_document_ids_for_mcp(doc_service, workspace_id, &internal_ids).await?;
  let required_external = |internal_id: Uuid| {
    external_ids.get(&internal_id).cloned().ok_or_else(|| {
      (
        -32002,
        "MIX_MCP_DOCUMENT_IDENTITY_INVARIANT: graph source identity projection is incomplete".to_string(),
      )
    })
  };
  let target_external = |internal_id: Option<Uuid>, raw: &str, state: DocumentGraphTargetState| {
    internal_id
      .map(|internal_id| match state {
        DocumentGraphTargetState::Available => required_external(internal_id),
        _ => Ok(
          external_ids
            .get(&internal_id)
            .cloned()
            .unwrap_or_else(|| raw.to_string()),
        ),
      })
      .transpose()
  };

  let nodes = model
    .nodes
    .into_iter()
    .map(|node| {
      Ok(json!({
        "externalId": node.doc_id.map(&required_external).transpose()?,
        "rawExternalId": node.raw_doc_id,
        "title": node.title,
        "documentType": node.document_type,
        "status": node.status,
        "classification": node.classification,
        "deleted": node.deleted,
        "redacted": node.redacted,
      }))
    })
    .collect::<Result<Vec<_>, (i32, String)>>()?;
  let edges = model
    .edges
    .into_iter()
    .map(|edge| {
      let redacted = edge.target_state == DocumentGraphTargetState::Redacted;
      let occurrences = if redacted {
        Vec::new()
      } else {
        edge
          .occurrences
          .into_iter()
          .map(|occurrence| {
            Ok(json!({
              "id": occurrence.id,
              "workspaceId": occurrence.workspace_id,
              "sourceExternalId": required_external(occurrence.source_doc_id)?,
              "sourceBlockId": occurrence.source_block_id,
              "sourceParentBlockId": occurrence.source_parent_block_id,
              "sourceParentFlavour": occurrence.source_parent_flavour,
              "rawTargetExternalId": occurrence.raw_target_doc_id,
              "targetExternalId": target_external(
                occurrence.target_doc_id,
                &occurrence.raw_target_doc_id,
                occurrence.target_state,
              )?,
              "linkKind": occurrence.link_kind,
              "paramsJson": occurrence.params_json,
              "paramsKey": occurrence.params_key,
              "markdownPreview": occurrence.markdown_preview,
              "targetState": occurrence.target_state,
              "extractedAt": occurrence.extracted_at,
              "sourceUpdatedAt": occurrence.source_updated_at,
              "createdAt": occurrence.created_at,
            }))
          })
          .collect::<Result<Vec<_>, (i32, String)>>()?
      };
      Ok(json!({
        "sourceExternalId": required_external(edge.source_doc_id)?,
        "targetExternalId": if redacted { None } else { target_external(edge.target_doc_id, &edge.raw_target_doc_id, edge.target_state)? },
        "rawTargetExternalId": edge.raw_target_doc_id,
        "targetState": edge.target_state,
        "linkKind": edge.link_kind,
        "occurrenceCount": edge.occurrence_count,
        "firstOccurrencePreview": if redacted { None } else { edge.first_occurrence_preview },
        "staleState": edge.stale_state,
        "occurrences": occurrences,
      }))
    })
    .collect::<Result<Vec<_>, (i32, String)>>()?;
  let database_references = model
    .database_references
    .into_iter()
    .map(|reference| {
      Ok(json!({
        "workspaceId": reference.workspace_id,
        "databaseId": reference.database_id,
        "databaseTitle": reference.database_title,
        "rowId": reference.row_id,
        "rowTitle": reference.row_title,
        "fieldId": reference.field_id,
        "fieldName": reference.field_name,
        "referenceKind": reference.reference_kind,
        "rawTargetExternalId": reference.raw_target_doc_id,
        "targetExternalId": reference.resolved_target_doc_id.map(&required_external).transpose()?,
        "refreshedAt": reference.refreshed_at,
      }))
    })
    .collect::<Result<Vec<_>, (i32, String)>>()?;
  Ok(json!({
    "nodes": nodes,
    "edges": edges,
    "databaseReferences": database_references,
    "indexSummary": model.index_summary,
  }))
}

// ─── list_workspaces ─────────────────────────────────────────────────────────

pub(super) async fn list_workspaces(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  if !auth.has_scope("read:workspaces") {
    return Err((-32003, "Scope 'read:workspaces' required".to_string()));
  }

  let limit = params.get("limit").and_then(|v| v.as_u64()).unwrap_or(50).min(200) as i64;

  let workspaces = state
    .workspace_service
    .list_workspaces(auth.user_id)
    .await
    .map_err(|e| (-32002, format!("Failed to list workspaces: {e}")))?;

  let items: Vec<Value> = workspaces
    .iter()
    .take(limit as usize)
    .map(|w| {
      json!({
        "id": w.id,
        "name": w.name,
        "public": w.public,
        "created_at": w.created_at.to_rfc3339()
      })
    })
    .collect();

  Ok(json!({
    "content": [{"type": "text", "text": serde_json::to_string_pretty(&json!({"workspaces": items})).unwrap_or_default()}]
  }))
}

// ─── list_pages ───────────────────────────────────────────────────────────────

use myoxus_application::workspace::resource_inventory::{
  DOCUMENT_CANDIDATE_BATCH as DOCUMENT_READ_CANDIDATE_BATCH,
  DOCUMENT_CANDIDATE_BUDGET as DOCUMENT_READ_CANDIDATE_BUDGET,
};

/// Intersect the current effective ACL with workspace-local live identities.
/// Search indexes and diagnostic projections are candidates, never authority.
pub(super) async fn readable_live_document_keys(
  state: &McpToolState,
  user_id: Uuid,
  workspace_id: Uuid,
  candidates: &[Uuid],
  scope: DocumentInventoryScope,
) -> Result<std::collections::HashMap<Uuid, String>, (i32, String)> {
  myoxus_application::workspace::resource_inventory::readable_live_document_keys(
    &state.doc_service,
    &state.permission_service,
    user_id,
    workspace_id,
    candidates,
    scope,
  )
  .await
  .map_err(|_| (-32002, "Document read authorization failed".to_string()))
}

pub(super) async fn list_pages(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  if !auth.has_scope("read:docs") {
    return Err((-32003, "Scope 'read:docs' required".to_string()));
  }

  let workspace_id = parse_uuid(params, "workspace_id")?;
  let limit = params.get("limit").and_then(|v| v.as_u64()).unwrap_or(50).clamp(1, 200) as usize;

  // Decode opaque cursor → offset (base64-encoded integer)
  let offset = match params.get("cursor").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
    Some(cursor) => {
      let decoded = base64::engine::general_purpose::STANDARD
        .decode(cursor)
        .map_err(|_| (-32602, "Invalid cursor".to_string()))?;
      let s = String::from_utf8(decoded).map_err(|_| (-32602, "Invalid cursor".to_string()))?;
      s.parse::<i64>().map_err(|_| (-32602, "Invalid cursor".to_string()))?
    }
    None => 0,
  };

  if offset < 0 {
    return Err((-32602, "Invalid cursor".to_string()));
  }

  let doc_kind = match params.get("doc_kind") {
    None | Some(Value::Null) => None,
    Some(Value::String(raw)) => match raw.as_str() {
      "content" => Some(DocKind::Content),
      "overview" => Some(DocKind::Overview),
      "database_row" => Some(DocKind::DatabaseRow),
      "template" => Some(DocKind::Template),
      "guide" => Some(DocKind::Guide),
      _ => {
        return Err((
          -32602,
          "doc_kind must be one of: content, overview, database_row, template, guide".to_string(),
        ));
      }
    },
    Some(_) => return Err((-32602, "doc_kind must be a string".to_string())),
  };
  let editor_kind = match params.get("editor_kind") {
    None | Some(Value::Null) => None,
    Some(Value::String(raw)) => Some(DocEditorKind::parse(raw).ok_or_else(|| {
      (
        -32602,
        "editor_kind must be standard, workbook, or text_document".to_string(),
      )
    })?),
    Some(_) => return Err((-32602, "editor_kind must be a string".to_string())),
  };
  let primary_mode = match params.get("primary_mode") {
    None | Some(Value::Null) => None,
    Some(Value::String(raw)) => match raw.as_str() {
      "page" | "edgeless" | "presentation" => Some(raw.clone()),
      _ => {
        return Err((
          -32602,
          "primary_mode must be page, edgeless, or presentation".to_string(),
        ));
      }
    },
    Some(_) => return Err((-32602, "primary_mode must be a string".to_string())),
  };
  let filter = DocListFilter {
    doc_kind,
    editor_kind,
    primary_mode,
  };

  let (docs, next_offset) =
    readable_document_page_filtered(state, auth, workspace_id, &filter, offset, limit, "").await?;
  let items = docs
    .into_iter()
    .map(|doc| {
      json!({
        "externalId": doc.external_id,
        "title": doc.title,
        "docKind": doc.doc_kind.as_str(),
        "editorKind": doc.editor_kind.as_str(),
        "primaryMode": doc.primary_mode,
        "created_at": doc.created_at.to_rfc3339(),
        "updated_at": doc.updated_at.to_rfc3339()
      })
    })
    .collect::<Vec<_>>();
  let next_cursor = next_offset.map(|offset| base64::engine::general_purpose::STANDARD.encode(offset.to_string()));
  let mut result = json!({"pages": items});
  if let Some(cursor) = next_cursor {
    result["next_cursor"] = json!(cursor);
  }
  Ok(json!({
    "content": [{"type": "text", "text": serde_json::to_string_pretty(&result).unwrap_or_default()}]
  }))
}

/// Shared candidate scan for page discovery and SDK argument completion. Offsets
/// count consumed candidates, never visible rows; no hidden identity is returned.
pub(crate) async fn readable_document_page(
  state: &McpToolState,
  auth: &McpAuthContext,
  workspace_id: Uuid,
  offset: i64,
  limit: usize,
  prefix: &str,
) -> Result<(Vec<Doc>, Option<i64>), (i32, String)> {
  readable_document_page_filtered(
    state,
    auth,
    workspace_id,
    &DocListFilter::default(),
    offset,
    limit,
    prefix,
  )
  .await
}

pub(crate) async fn readable_document_page_filtered(
  state: &McpToolState,
  auth: &McpAuthContext,
  workspace_id: Uuid,
  filter: &DocListFilter,
  offset: i64,
  limit: usize,
  prefix: &str,
) -> Result<(Vec<Doc>, Option<i64>), (i32, String)> {
  if !auth.has_scope("read:docs") {
    return Err((-32003, "Scope 'read:docs' required".to_string()));
  }
  // Verify workspace membership
  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  myoxus_application::workspace::resource_inventory::readable_document_page_filtered(
    &state.doc_service,
    &state.permission_service,
    auth.user_id,
    workspace_id,
    filter,
    offset,
    limit,
    prefix,
  )
  .await
  .map_err(|error| match error {
    myoxus_application::auth::AuthError::InvalidInput(_) => (-32602, "Invalid cursor".into()),
    _ => (-32002, "Document discovery is unavailable".to_string()),
  })
}

// ─── search_docs ──────────────────────────────────────────────────────────────

pub(super) async fn search_docs(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  if !auth.has_scope("read:docs") {
    return Err((-32003, "Scope 'read:docs' required".to_string()));
  }
  search_docs_for_user(params, auth.user_id, state).await
}

pub(super) async fn search_docs_for_user(
  params: &Value,
  user_id: Uuid,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let query = params.get("query").and_then(|v| v.as_str()).unwrap_or("").to_string();

  if query.len() > 500 {
    return Err((-32602, "query exceeds 500 characters".to_string()));
  }

  let limit = params.get("limit").and_then(|v| v.as_u64()).unwrap_or(10).clamp(1, 50) as usize;
  let language = params.get("language").and_then(|v| v.as_str()).map(|s| s.to_string());

  let use_semantic_search = parse_optional_bool(params, "use_semantic_search", false)?;
  let tags = parse_optional_string_vec(params, "tags", 20)?;
  let folder_id = parse_optional_string(params, "folder_id")?;
  let status_ids = parse_optional_uuid_vec(params, "status_ids", 20)?;
  let document_type_ids = parse_optional_uuid_vec(params, "document_type_ids", 20)?;
  let doc_kinds = parse_optional_doc_kinds(params, "doc_kinds")?;
  let editor_kind = match params.get("editor_kind") {
    None | Some(Value::Null) => None,
    Some(Value::String(raw)) => Some(DocEditorKind::parse(raw).ok_or_else(|| {
      (
        -32602,
        "editor_kind must be standard, workbook, or text_document".to_string(),
      )
    })?),
    Some(_) => return Err((-32602, "editor_kind must be a string".to_string())),
  };
  let primary_mode = match params.get("primary_mode") {
    None | Some(Value::Null) => None,
    Some(Value::String(raw)) => match raw.as_str() {
      "page" | "edgeless" | "presentation" => Some(raw.clone()),
      _ => {
        return Err((
          -32602,
          "primary_mode must be page, edgeless, or presentation".to_string(),
        ));
      }
    },
    Some(_) => return Err((-32602, "primary_mode must be a string".to_string())),
  };
  let sort_by = match params.get("sort_by") {
    None | Some(Value::Null) => None,
    Some(Value::String(raw)) => match raw.as_str() {
      "relevance" => Some(McpSearchSortBy::Relevance),
      "updated_at" => Some(McpSearchSortBy::UpdatedAt),
      _ => return Err((-32602, "sort_by must be relevance or updated_at".to_string())),
    },
    Some(_) => return Err((-32602, "sort_by must be a string".to_string())),
  };
  let sort_direction = match params.get("sort_direction") {
    None | Some(Value::Null) => None,
    Some(Value::String(raw)) => match raw.as_str() {
      "desc" => Some(McpSortDirection::Desc),
      "asc" => Some(McpSortDirection::Asc),
      _ => return Err((-32602, "sort_direction must be desc or asc".to_string())),
    },
    Some(_) => return Err((-32602, "sort_direction must be a string".to_string())),
  };
  let cursor = match params.get("cursor") {
    None | Some(Value::Null) => None,
    Some(Value::String(cursor)) => Some(cursor.as_str()),
    Some(_) => return Err((-32602, "cursor must be a string".to_string())),
  };

  let has_structured_filters = !tags.is_empty()
    || folder_id.is_some()
    || !status_ids.is_empty()
    || !document_type_ids.is_empty()
    || !doc_kinds.is_empty()
    || editor_kind.is_some()
    || primary_mode.is_some();
  let has_non_default_sort =
    matches!(sort_by, Some(McpSearchSortBy::UpdatedAt)) || matches!(sort_direction, Some(McpSortDirection::Asc));
  let parsed_operators = myoxus_application::search::parse_structured_search_query(&query);

  if query.trim().is_empty() && !has_structured_filters {
    return Err((-32602, "query must be non-empty".to_string()));
  }

  check_workspace_membership(&state.workspace_service, user_id, workspace_id).await?;

  // Preserve 100% existing SearchContinuation behavior for standard keyword searches.
  if !use_semantic_search && !has_structured_filters && !has_non_default_sort && !parsed_operators.has_operators() {
    let Some(search_repo) = &state.search_repository else {
      return Err((-32002, "Search is not configured on this server".to_string()));
    };

    use myoxus_application::search::{SEARCH_CANDIDATE_BATCH, SEARCH_CANDIDATE_BUDGET, SearchContinuation};
    let continuation = SearchContinuation::new(
      user_id,
      workspace_id,
      &query,
      language.as_deref(),
      &state.document_cursor_signing_key,
    );
    let offset = continuation
      .position(cursor)
      .map_err(|message| (-32602, message.to_string()))?;
    let mut position = offset;
    let mut items = Vec::new();
    let mut exhausted = false;
    // Leave the first authorized sentinel unconsumed. A scan-budget boundary
    // also yields continuation, even if this page has no visible results.
    'scan: while position - offset < SEARCH_CANDIDATE_BUDGET {
      let results = continuation
        .candidates(search_repo.as_ref(), position)
        .await
        .map_err(|_| (-32002, "Search failed".to_string()))?;
      let ids = results.iter().map(|doc| doc.doc_id).collect::<Vec<_>>();
      let readable = readable_live_document_keys(
        state,
        user_id,
        workspace_id,
        &ids,
        DocumentInventoryScope::SearchableContent,
      )
      .await?;
      for doc in &results {
        if let Some(external_id) = readable.get(&doc.doc_id) {
          if items.len() == limit {
            break 'scan;
          }
          // Authorization and live identities precede snippets and returned counts.
          items.push((doc.clone(), external_id.clone()));
        }
        position += 1;
      }
      if results.len() < SEARCH_CANDIDATE_BATCH as usize {
        exhausted = true;
        break;
      }
    }
    let next_cursor = (!exhausted).then(|| continuation.cursor(position));
    let enriched = myoxus_application::search::enrich_search_page(
      user_id,
      workspace_id,
      &items,
      &state.doc_service,
      &state.document_services,
      state.workspace_tag_service.as_deref(),
    )
    .await
    .map_err(|_| (-32002, "Search enrichment failed".to_string()))?;
    let items = items
      .into_iter()
      .zip(enriched)
      .map(|((doc, external_id), metadata)| {
        let mut item = json!({"externalId": external_id, "title": doc.title,
        "snippet": make_snippet(&doc.plain_text, &query, 200), "updated_at": doc.updated_at.to_rfc3339()});
        item.as_object_mut().expect("search item is an object").extend(
          serde_json::to_value(metadata)
            .expect("typed search metadata is serializable")
            .as_object()
            .expect("metadata is an object")
            .clone(),
        );
        item
      })
      .collect::<Vec<_>>();
    let text = serde_json::to_string_pretty(&json!({
      "results": items, "total_count": items.len(), "next_cursor": next_cursor, "exhausted": exhausted
    }))
    .map_err(|_| (-32002, "Search result serialization failed".to_string()))?;
    if text.len() > state.document_export_max_bytes {
      return Err((
        -32002,
        "Search result exceeds the configured output bound; use a smaller limit".to_string(),
      ));
    }
    return Ok(json!({"content": [{"type": "text", "text": text}]}));
  }

  let services = phase4_services(state)?;
  let outcome = services
    .advanced_search(McpAdvancedSearchRequest {
      user_id,
      workspace_id,
      query,
      language,
      use_semantic_search,
      tags,
      folder_id,
      status_ids,
      document_type_ids,
      doc_kinds,
      editor_kind,
      primary_mode,
      sort_by: sort_by.unwrap_or_default(),
      sort_direction: sort_direction.unwrap_or_default(),
      limit,
      cursor: cursor.map(str::to_owned),
    })
    .await
    .map_err(map_phase4_error)?;

  let enrich_pairs: Vec<_> = outcome
    .hits
    .iter()
    .map(|hit| (hit.doc.clone(), hit.external_id.clone()))
    .collect();
  let enriched = myoxus_application::search::enrich_search_page(
    user_id,
    workspace_id,
    &enrich_pairs,
    &state.doc_service,
    &state.document_services,
    state.workspace_tag_service.as_deref(),
  )
  .await
  .map_err(|_| (-32002, "Search enrichment failed".to_string()))?;

  let items = outcome
    .hits
    .into_iter()
    .zip(enriched)
    .map(|(hit, metadata)| {
      let mut item = json!({
        "externalId": hit.external_id,
        "title": hit.doc.title,
        "snippet": hit.snippet,
        "updated_at": hit.doc.updated_at.to_rfc3339()
      });
      item.as_object_mut().expect("search item is an object").extend(
        serde_json::to_value(metadata)
          .expect("typed search metadata is serializable")
          .as_object()
          .expect("metadata is an object")
          .clone(),
      );
      item
    })
    .collect::<Vec<_>>();

  let mut payload = json!({
    "results": items,
    "total_count": items.len(),
    "next_cursor": outcome.next_cursor,
    "exhausted": outcome.exhausted,
    "search_mode": outcome.search_mode,
    "semantic_applied": outcome.semantic_applied,
  });
  if let Some(reason) = outcome.semantic_fallback_reason {
    payload["semantic_fallback_reason"] = json!(reason);
  }
  let text =
    serde_json::to_string_pretty(&payload).map_err(|_| (-32002, "Search result serialization failed".to_string()))?;
  if text.len() > state.document_export_max_bytes {
    return Err((
      -32002,
      "Search result exceeds the configured output bound; use a smaller limit".to_string(),
    ));
  }
  Ok(json!({"content": [{"type": "text", "text": text}]}))
}

// ─── Phase 4: Metadata Index Query, RAG Context Match & Unlinked Mentions ───

pub(super) async fn document_metadata_index_query(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  require_mcp_scope(auth, "read:docs")?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::Read).await?;

  let doc_kinds = parse_optional_doc_kinds(params, "doc_kinds")?;
  let editor_kind = match params.get("editor_kind") {
    None | Some(Value::Null) => None,
    Some(Value::String(raw)) => Some(DocEditorKind::parse(raw).ok_or_else(|| {
      (
        -32602,
        "editor_kind must be standard, workbook, or text_document".to_string(),
      )
    })?),
    Some(_) => return Err((-32602, "editor_kind must be a string".to_string())),
  };
  let is_workbook = parse_optional_bool_tri(params, "is_workbook")?;
  let is_template = parse_optional_bool_tri(params, "is_template")?;
  let primary_mode = match params.get("primary_mode") {
    None | Some(Value::Null) => None,
    Some(Value::String(raw)) => match raw.as_str() {
      "page" | "edgeless" | "presentation" => Some(raw.clone()),
      _ => {
        return Err((
          -32602,
          "primary_mode must be page, edgeless, or presentation".to_string(),
        ));
      }
    },
    Some(_) => return Err((-32602, "primary_mode must be a string".to_string())),
  };
  let document_type_ids = parse_optional_uuid_vec(params, "document_type_ids", 50)?;
  let status_ids = parse_optional_uuid_vec(params, "status_ids", 50)?;
  let classification_ids = parse_optional_uuid_vec(params, "classification_ids", 50)?;
  let tag_ids = parse_optional_uuid_vec(params, "tag_ids", 50)?;
  let review_due_before = parse_optional_rfc3339(params, "review_due_before")?;
  let review_due_after = parse_optional_rfc3339(params, "review_due_after")?;
  let valid_until_before = parse_optional_rfc3339(params, "valid_until_before")?;
  let valid_until_after = parse_optional_rfc3339(params, "valid_until_after")?;
  let limit = match params.get("limit") {
    None | Some(Value::Null) => 50_usize,
    Some(value) => value
      .as_u64()
      .filter(|v| (1..=200).contains(v))
      .map(|v| v as usize)
      .ok_or_else(|| (-32602, "limit must be an integer between 1 and 200".to_string()))?,
  };
  let cursor = parse_optional_string(params, "cursor")?;

  let result = phase4_services(state)?
    .query_metadata_index(McpMetadataIndexQueryRequest {
      user_id: auth.user_id,
      workspace_id,
      doc_kinds,
      editor_kind,
      is_workbook,
      is_template,
      primary_mode,
      document_type_ids,
      status_ids,
      classification_ids,
      tag_ids,
      review_due_before,
      review_due_after,
      valid_until_before,
      valid_until_after,
      limit,
      cursor,
    })
    .await
    .map_err(map_phase4_error)?;

  let payload = serde_json::to_value(&result)
    .map_err(|_| (-32002, "document_metadata_index_query serialization failed".to_string()))?;
  if serde_json::to_vec(&payload)
    .map_err(|_| (-32002, "document_metadata_index_query serialization failed".to_string()))?
    .len()
    > state.document_export_max_bytes
  {
    return Err((
      -32009,
      "RESULT_TOO_LARGE: metadata index page exceeds output bound; use a smaller limit".to_string(),
    ));
  }
  Ok(mcp_json_response(payload))
}

pub(super) async fn rag_context_match(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  require_mcp_scope(auth, "read:docs")?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let query = required_string(params, "query")?;
  if query.chars().count() > 1000 {
    return Err((-32602, "query exceeds 1000 characters".to_string()));
  }
  let include_docs = parse_optional_bool(params, "include_docs", true)?;
  let include_files = parse_optional_bool(params, "include_files", false)?;
  if !include_docs && !include_files {
    return Err((
      -32602,
      "at least one of include_docs or include_files must be true".to_string(),
    ));
  }
  let doc_external_ids = parse_optional_string_vec(params, "doc_external_ids", 50)?;
  let file_ids = parse_optional_string_vec(params, "file_ids", 50)?;
  let limit = match params.get("limit") {
    None | Some(Value::Null) => 10_i32,
    Some(value) => value
      .as_i64()
      .filter(|v| (1..=50).contains(v))
      .map(|v| v as i32)
      .ok_or_else(|| (-32602, "limit must be an integer between 1 and 50".to_string()))?,
  };
  let threshold = match params.get("threshold") {
    None | Some(Value::Null) => None,
    Some(value) => {
      let num = value
        .as_f64()
        .filter(|n| n.is_finite() && (0.0..=2.0).contains(n))
        .ok_or_else(|| {
          (
            -32602,
            "threshold must be a finite number between 0.0 and 2.0".to_string(),
          )
        })?;
      Some(num)
    }
  };

  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::Read).await?;

  let result = phase4_services(state)?
    .rag_context_match(McpRagContextMatchRequest {
      user_id: auth.user_id,
      workspace_id,
      query,
      include_docs,
      include_files,
      doc_external_ids,
      file_ids,
      limit,
      threshold,
    })
    .await
    .map_err(map_phase4_error)?;

  let payload =
    serde_json::to_value(&result).map_err(|_| (-32002, "rag_context_match serialization failed".to_string()))?;
  if serde_json::to_vec(&payload)
    .map_err(|_| (-32002, "rag_context_match serialization failed".to_string()))?
    .len()
    > state.document_export_max_bytes
  {
    return Err((
      -32009,
      "RESULT_TOO_LARGE: rag_context_match payload exceeds output bound; use a smaller limit".to_string(),
    ));
  }
  Ok(mcp_json_response(payload))
}

pub(super) async fn document_unlinked_mentions(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  require_mcp_scope(auth, "read:docs")?;
  require_mcp_scope(auth, "read:document_graph")?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let external_id = required_string(params, "external_id")?;
  let limit = match params.get("limit") {
    None | Some(Value::Null) => 25_usize,
    Some(value) => value
      .as_u64()
      .filter(|v| (1..=50).contains(v))
      .map(|v| v as usize)
      .ok_or_else(|| (-32602, "limit must be an integer between 1 and 50".to_string()))?,
  };

  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::Read).await?;
  let resolved = resolve_external_document_for_mcp(&state.doc_service, workspace_id, &external_id).await?;
  resolve_doc_in_workspace(&state.doc_service, workspace_id, resolved.internal_id).await?;
  assert_doc_permission(state, auth.user_id, workspace_id, resolved.internal_id, DocAction::Read).await?;

  let result = phase4_services(state)?
    .unlinked_mentions(auth.user_id, workspace_id, resolved.internal_id, limit)
    .await
    .map_err(map_phase4_error)?;

  let payload = serde_json::to_value(&result)
    .map_err(|_| (-32002, "document_unlinked_mentions serialization failed".to_string()))?;
  Ok(mcp_json_response(payload))
}

/// Build a context snippet around `query` in `text`, capped at `max_len` chars.
///
/// All slicing uses `char_indices()` to guarantee UTF-8 safety — no panics
/// on multi-byte characters (MCP-RV-04).
pub(super) fn make_snippet(text: &str, query: &str, max_len: usize) -> String {
  /// Return the byte index of the n-th char (or text.len() if past end).
  fn char_byte_offset(s: &str, char_idx: usize) -> usize {
    s.char_indices().nth(char_idx).map(|(i, _)| i).unwrap_or(s.len())
  }

  /// Truncate `s` to at most `n` chars, UTF-8 safe.
  fn truncate_chars(s: &str, n: usize) -> &str {
    let byte_end = char_byte_offset(s, n);
    &s[..byte_end]
  }

  let char_count = text.chars().count();
  let lower_text = text.to_lowercase();
  let lower_query = query.to_lowercase();

  if let Some(byte_pos) = lower_text.find(&lower_query) {
    // Convert byte position in lowercased string to char position in original
    let char_pos = lower_text[..byte_pos].chars().count();
    let context_before = 50;
    let context_after = 150;
    let start_char = char_pos.saturating_sub(context_before);
    let end_char = (char_pos + query.chars().count() + context_after).min(char_count);
    let start_byte = char_byte_offset(text, start_char);
    let end_byte = char_byte_offset(text, end_char);
    let snippet = &text[start_byte..end_byte];
    let snippet_chars = snippet.chars().count();
    if snippet_chars <= max_len {
      snippet.to_string()
    } else {
      format!("{}...", truncate_chars(snippet, max_len.saturating_sub(3)))
    }
  } else if char_count <= max_len {
    text.to_string()
  } else {
    format!("{}...", truncate_chars(text, max_len.saturating_sub(3)))
  }
}

// ─── create_page ──────────────────────────────────────────────────────────────

pub(super) async fn create_page(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  if !auth.has_scope("write:docs") {
    return Err((-32003, "Scope 'write:docs' required".to_string()));
  }

  let workspace_id = parse_uuid(params, "workspace_id")?;
  let title = params
    .get("title")
    .and_then(|v| v.as_str())
    .unwrap_or("")
    .trim()
    .to_string();

  if title.is_empty() {
    return Err((-32602, "title must be non-empty".to_string()));
  }

  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::CreateDoc).await?;
  let (initial_content, diagnostics) = if params.get("fragment").is_some() || params.get("content_markdown").is_some() {
    let (fragment, diagnostics) =
      document::parse_fragment_with_diagnostics(params, true, workspace_id, auth, state).await?;
    ((!fragment.blocks.is_empty()).then_some(fragment), diagnostics)
  } else {
    if params.get("strict_loss").is_some_and(|value| !value.is_boolean()) {
      return Err((-32602, "strict_loss must be a boolean".into()));
    }
    (None, myoxus_application::doc::DocumentFragmentDiagnostics::default())
  };
  let semantic_payload = json!({
    "workspaceId": workspace_id,
    "title": title,
    "initialContent": initial_content,
  });
  let guard =
    match begin_optional_mcp_idempotency_with_payload("create_page", params, Some(&semantic_payload), auth, state)
      .await?
    {
      Ok(guard) => guard,
      Err(response) => return Ok(response),
    };
  let result = guard
    .document_write_with_response(auth, document::fragment_response_builder(params, &diagnostics), async {
      let committed = state
        .doc_service
        .create_page_lifecycle(workspace_id, auth.user_id, Some(title.clone()), initial_content)
        .await
        .map_err(map_page_lifecycle_error)?;
      let leaf_sequence = committed.leaf.as_ref().map(|delta| delta.sequence).ok_or_else(|| {
        (
          -32002,
          "MIX_MCP_PAGE_LIFECYCLE_INVALID: create omitted leaf sequence".to_string(),
        )
      })?;

      let doc_id = committed.document.id;
      Ok(with_internal_document_identity(
        mcp_json_response(document::with_fragment_diagnostics(
          json!({
            "externalId": committed.document.external_id,
            "title": title,
            "created_at": committed.committed_at.to_rfc3339(),
            "leaf_sequence": leaf_sequence,
            "root_sequence": committed.workspace_root.sequence,
          }),
          &diagnostics,
        )),
        doc_id,
      ))
    })
    .await;
  finish_or_abort_mcp_write(guard, state, auth, result).await
}

// ─── delete_page ──────────────────────────────────────────────────────────────

pub(super) async fn delete_page(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  if !auth.has_scope("write:docs") {
    return Err((-32003, "Scope 'write:docs' required".to_string()));
  }

  let workspace_id = parse_uuid(params, "workspace_id")?;
  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  let external_id = required_string(params, "external_id")?;
  let resolved = resolve_external_document_for_mcp(&state.doc_service, workspace_id, &external_id).await?;
  let doc_id = resolved.internal_id;

  // Replays still revalidate workspace ownership and ACL, but must not require
  // the pre-trash state after the first successful mutation.
  let document = state
    .doc_service
    .get_metadata_including_deleted(doc_id)
    .await
    .map_err(map_page_lifecycle_error)?
    .filter(|document| document.workspace_id == Some(workspace_id) && document.doc_kind != DocKind::System)
    .ok_or_else(|| (-32004, "Document not found in workspace".to_string()))?;
  if !document.doc_kind.allows_user_trash() {
    return Err((
      -32003,
      "MIX_MCP_DOCUMENT_FORBIDDEN: lifecycle action forbidden".to_string(),
    ));
  }
  assert_doc_permission(state, auth.user_id, workspace_id, doc_id, DocAction::Trash).await?;
  let guard = match begin_optional_mcp_idempotency("delete_page", params, auth, state).await? {
    Ok(guard) => guard,
    Err(response) => return Ok(response),
  };
  let result = guard
    .document_write(auth, params, async {
      let committed = state
        .doc_service
        .trash_page(workspace_id, doc_id, auth.user_id)
        .await
        .map_err(map_page_lifecycle_error)?;

      Ok(with_internal_document_identity(
        mcp_json_response(json!({
          "externalId": resolved.external_id,
          "deleted_at": committed.committed_at.to_rfc3339(),
          "root_sequence": committed.workspace_root.sequence,
        })),
        doc_id,
      ))
    })
    .await;
  finish_or_abort_mcp_write(guard, state, auth, result).await
}

// ─── restore_page ────────────────────────────────────────────────────────────

pub(super) async fn restore_page(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  if !auth.has_scope("write:docs") {
    return Err((-32003, "Scope 'write:docs' required".to_string()));
  }
  let workspace_id = parse_uuid(params, "workspace_id")?;
  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  let external_id = required_string(params, "external_id")?;
  let resolved = resolve_external_document_for_mcp(&state.doc_service, workspace_id, &external_id).await?;
  let doc_id = resolved.internal_id;
  let document = state
    .doc_service
    .get_metadata_including_deleted(doc_id)
    .await
    .map_err(map_page_lifecycle_error)?
    .filter(|document| document.workspace_id == Some(workspace_id) && document.doc_kind != DocKind::System)
    .ok_or_else(|| (-32004, "Document not found in workspace".to_string()))?;
  if !document.doc_kind.allows_user_trash() {
    return Err((
      -32003,
      "MIX_MCP_DOCUMENT_FORBIDDEN: lifecycle action forbidden".to_string(),
    ));
  }
  assert_doc_permission(state, auth.user_id, workspace_id, doc_id, DocAction::Restore).await?;
  let guard = match begin_optional_mcp_idempotency("restore_page", params, auth, state).await? {
    Ok(guard) => guard,
    Err(response) => return Ok(response),
  };
  let result = guard
    .document_write(auth, params, async {
      let committed = state
        .doc_service
        .restore_page(workspace_id, doc_id, auth.user_id)
        .await
        .map_err(map_page_lifecycle_error)?;
      Ok(with_internal_document_identity(
        mcp_json_response(json!({
          "externalId": resolved.external_id,
          "restored_at": committed.committed_at.to_rfc3339(),
          "root_sequence": committed.workspace_root.sequence,
        })),
        doc_id,
      ))
    })
    .await;
  finish_or_abort_mcp_write(guard, state, auth, result).await
}

// ─── bounded page projection inspection / exact repair ─────────────────────

pub(super) async fn page_projection_scan(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let cursor = params.get("cursor").and_then(Value::as_str);
  let limit = params
    .get("limit")
    .map(|value| {
      value
        .as_u64()
        .and_then(|value| u16::try_from(value).ok())
        .ok_or_else(|| (-32602, "limit must be an integer in 1..=200".to_string()))
    })
    .transpose()?;
  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  let limit = limit.unwrap_or(50);
  if !(1..=200).contains(&limit) {
    return Err((-32602, "limit must be an integer in 1..=200".to_string()));
  }
  let mut cursor = cursor.map(str::to_string);
  let mut filtered_any = false;
  for _ in 0..(DOCUMENT_READ_CANDIDATE_BUDGET / DOCUMENT_READ_CANDIDATE_BATCH) {
    let mut result = state
      .doc_service
      .page_lifecycle_repair
      .scan(
        workspace_id,
        cursor.as_deref(),
        Some(200),
        DocLoadCancellation::default(),
      )
      .await
      .map_err(map_page_lifecycle_error)?;
    let mut identities = std::collections::HashMap::new();
    for item in &result.items {
      // Orphans have no live document authority. They remain available to the
      // trusted repair owner, not a workspace member's document-read endpoint.
      if item.sql_present
        && let Some(external) = &item.external_doc_id
      {
        let key = DocumentKey::parse(external.clone()).map_err(|error| (-32002, error))?;
        if let Some(id) = state
          .doc_service
          .resolve_document_key(workspace_id, DocSpaceKind::Workspace, &key)
          .await
          .map_err(map_page_lifecycle_error)?
        {
          identities.insert(external.clone(), id);
        }
      }
    }
    let ids = identities.values().copied().collect::<Vec<_>>();
    let readable = readable_live_document_keys(
      state,
      auth.user_id,
      workspace_id,
      &ids,
      DocumentInventoryScope::PageProjection,
    )
    .await?;
    let visible = |item: &myoxus_application::doc::PageProjectionPresenceEvidence| {
      item
        .external_doc_id
        .as_ref()
        .and_then(|key| identities.get(key))
        .is_some_and(|id| readable.contains_key(id))
    };
    let selected = result
      .items
      .iter()
      .enumerate()
      .filter(|(_, item)| visible(item))
      .take(usize::from(limit))
      .map(|(index, _)| index)
      .collect::<Vec<_>>();
    filtered_any |= result.items.iter().any(|item| !visible(item));
    if let Some(last) = selected.last().copied() {
      if last + 1 < result.items.len() {
        // End the underlying cursor on an authorized key. Returning the
        // unfiltered page cursor could disclose a denied key when decoded.
        result = state
          .doc_service
          .page_lifecycle_repair
          .scan(
            workspace_id,
            cursor.as_deref(),
            Some((last + 1) as u16),
            DocLoadCancellation::default(),
          )
          .await
          .map_err(map_page_lifecycle_error)?;
      }
      result.items.retain(visible);
      result.healthy &= !filtered_any;
      return Ok(mcp_json_response(serde_json::to_value(result).map_err(|_| {
        (-32002, "MIX_MCP_PAGE_PROJECTION_SERIALIZATION_FAILED".to_string())
      })?));
    }
    if result.next_cursor.is_none() {
      result.items.clear();
      result.healthy &= !filtered_any;
      return Ok(mcp_json_response(serde_json::to_value(result).map_err(|_| {
        (-32002, "MIX_MCP_PAGE_PROJECTION_SERIALIZATION_FAILED".to_string())
      })?));
    }
    cursor = result.next_cursor;
  }
  Err((
    -32002,
    "MIX_MCP_DOCUMENT_SCAN_LIMIT: use paginated list_pages and page_projection_inspect".to_string(),
  ))
}

pub(super) async fn page_projection_inspect(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let external_doc_id = required_string(params, "external_doc_id")?;
  DocumentKey::parse(external_doc_id.clone()).map_err(|error| (-32602, error))?;
  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  let resolved = resolve_external_document_for_mcp(&state.doc_service, workspace_id, &external_doc_id).await?;
  resolve_doc_in_workspace(&state.doc_service, workspace_id, resolved.internal_id).await?;
  assert_doc_permission(state, auth.user_id, workspace_id, resolved.internal_id, DocAction::Read).await?;
  let result = state
    .doc_service
    .page_lifecycle_repair
    .inspect(workspace_id, &external_doc_id, DocLoadCancellation::default())
    .await
    .map_err(map_page_lifecycle_error)?;
  Ok(mcp_json_response(serde_json::to_value(result).map_err(|_| {
    (-32002, "MIX_MCP_PAGE_PROJECTION_SERIALIZATION_FAILED".to_string())
  })?))
}

pub(super) async fn page_projection_repair(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let external_doc_id = required_string(params, "external_doc_id")?;
  let document_key = DocumentKey::parse(external_doc_id.clone()).map_err(|error| (-32602, error))?;
  let fingerprint = required_string(params, "fingerprint")?;
  let mode = match params.get("mode").and_then(Value::as_str).unwrap_or("dry_run") {
    "dry_run" => PageLifecycleRepairMode::DryRun,
    "apply" => PageLifecycleRepairMode::Apply,
    _ => return Err((-32602, "mode must be dry_run or apply".to_string())),
  };

  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::CreateDoc).await?;
  if let Some(doc_id) = state
    .doc_service
    .resolve_document_key(workspace_id, DocSpaceKind::Workspace, &document_key)
    .await
    .map_err(map_page_lifecycle_error)?
  {
    assert_doc_permission(state, auth.user_id, workspace_id, doc_id, DocAction::Update).await?;
  }
  let guard = match begin_mcp_idempotency("page_projection_repair", params, auth, state).await? {
    Ok(guard) => guard,
    Err(response) => return Ok(response),
  };
  let result = async {
    let repair = state
      .doc_service
      .page_lifecycle_repair
      .repair_exact(
        workspace_id,
        &external_doc_id,
        auth.user_id,
        &fingerprint,
        mode,
        DocLoadCancellation::default(),
      )
      .await
      .map_err(map_page_lifecycle_error)?;
    Ok(mcp_json_response(serde_json::to_value(repair).map_err(|_| {
      (-32002, "MIX_MCP_PAGE_REPAIR_SERIALIZATION_FAILED".to_string())
    })?))
  }
  .await;
  finish_or_abort_mcp_write(guard, state, auth, result).await
}

pub(crate) fn map_page_lifecycle_error(error: AuthError) -> (i32, String) {
  match error {
    AuthError::InvalidInput(code) => (-32602, code),
    AuthError::NotFound(_) => (-32004, "MIX_MCP_DOCUMENT_NOT_FOUND: document not found".to_string()),
    AuthError::ActionForbidden => (
      -32003,
      "MIX_MCP_DOCUMENT_FORBIDDEN: lifecycle action forbidden".to_string(),
    ),
    _ => (
      -32002,
      "MIX_MCP_PAGE_LIFECYCLE_FAILED: page lifecycle operation failed".to_string(),
    ),
  }
}

// ─── Organizer folder tools ─────────────────────────────────────────────────
//
// Folder rows are the workspace's document placement structure, not a separate
// administrative resource. Reading them follows ordinary workspace Read;
// changing them follows the same CreateDoc capability that lets an editor add
// and place documents. Target resources keep their own ACL checks in the
// application-owned link service below.

pub(super) async fn folder_list(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  if !auth.has_scope("read:docs") {
    return Err((-32003, "Scope 'read:docs' required".to_string()));
  }

  let workspace_id = parse_uuid(params, "workspace_id")?;
  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::Read).await?;
  let parent_filter = parse_optional_string(params, "parent_id")?;
  let snapshot = organizer_service(state)
    .snapshot(workspace_id)
    .await
    .map_err(map_organizer_error)?;
  let folders = flatten_organizer_rows(&snapshot.roots)
    .into_iter()
    .filter(|record| record.is_folder())
    .filter(|record| match &parent_filter {
      Some(parent_id) => record.parent_id.as_deref() == Some(parent_id.as_str()),
      None if params.get("parent_id").is_some_and(Value::is_null) => record.parent_id.is_none(),
      None => true,
    })
    .map(folder_json)
    .collect::<Vec<_>>();

  Ok(json!({
    "content": [{"type": "text", "text": serde_json::to_string_pretty(&json!({
      "workspaceId": workspace_id.to_string(),
      "revision": snapshot.revision,
      "folders": folders,
    })).unwrap_or_default()}]
  }))
}

pub(super) async fn folder_create(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  if !auth.has_scope("write:docs") {
    return Err((-32003, "Scope 'write:docs' required".to_string()));
  }

  let workspace_id = parse_uuid(params, "workspace_id")?;
  let name = sanitize_folder_name(params)?;
  let parent_id = parse_optional_string(params, "parent_id")?;
  let index = parse_optional_string(params, "index")?;

  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::CreateDoc).await?;

  optional_mcp_write("folder_create", params, auth, state, async {
    let folder_id = Uuid::new_v4().to_string();
    let folder = organizer_service(state)
      .create_folder(
        workspace_id,
        CreateOrganizerFolder {
          id: folder_id.clone(),
          parent_id: parent_id.clone(),
          name,
          index: index.clone(),
        },
      )
      .await
      .map_err(map_organizer_error)?;

    Ok(json!({
      "content": [{"type": "text", "text": serde_json::to_string_pretty(&json!({
        "workspaceId": workspace_id.to_string(),
        "folder": folder_json(folder),
      })).unwrap_or_default()}]
    }))
  })
  .await
}

pub(super) async fn folder_update(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  if !auth.has_scope("write:docs") {
    return Err((-32003, "Scope 'write:docs' required".to_string()));
  }

  let workspace_id = parse_uuid(params, "workspace_id")?;
  let folder_id = required_string(params, "folder_id")?;
  let name = optional_sanitized_folder_name(params)?;
  let parent_id = parse_optional_string(params, "parent_id")?;
  let has_parent_update = params.get("parent_id").is_some();
  let index = parse_optional_string(params, "index")?;
  if name.is_none() && !has_parent_update && index.is_none() {
    return Err((
      -32602,
      "folder_update requires at least one of name, parent_id or index".to_string(),
    ));
  }

  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::CreateDoc).await?;

  optional_mcp_write("folder_update", params, auth, state, async {
    let updated = organizer_service(state)
      .update_folder(
        workspace_id,
        &folder_id,
        UpdateOrganizerFolder {
          name,
          parent_id: has_parent_update.then_some(parent_id),
          index,
        },
      )
      .await
      .map_err(map_organizer_error)?;

    Ok(json!({
      "content": [{"type": "text", "text": serde_json::to_string_pretty(&json!({
        "workspaceId": workspace_id.to_string(),
        "folder": folder_json(updated),
      })).unwrap_or_default()}]
    }))
  })
  .await
}

pub(super) async fn folder_delete(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  if !auth.has_scope("write:docs") {
    return Err((-32003, "Scope 'write:docs' required".to_string()));
  }

  let workspace_id = parse_uuid(params, "workspace_id")?;
  let folder_id = required_string(params, "folder_id")?;
  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::OrganizeUpdate).await?;

  optional_mcp_write("folder_delete", params, auth, state, async {
    let deleted_ids = if let Some(lifecycle) = &state.workspace_overview_lifecycle {
      lifecycle
        .delete_folder(auth.user_id, workspace_id, &folder_id)
        .await
        .map_err(map_overview_auth_error)?
        .deleted_ids
    } else {
      organizer_service(state)
        .delete_folder(workspace_id, &folder_id)
        .await
        .map_err(map_organizer_error)?
    };

    Ok(json!({
      "content": [{"type": "text", "text": serde_json::to_string_pretty(&json!({
        "workspaceId": workspace_id.to_string(),
        "deletedFolderId": folder_id,
        "deletedIds": deleted_ids,
      })).unwrap_or_default()}]
    }))
  })
  .await
}

fn map_overview_auth_error(error: myoxus_application::auth::AuthError) -> (i32, String) {
  match error {
    myoxus_application::auth::AuthError::ActionForbidden => {
      (-32003, "Forbidden: insufficient workspace permissions".to_string())
    }
    myoxus_application::auth::AuthError::NotFound(resource) => (-32004, format!("Not found: {resource}")),
    myoxus_application::auth::AuthError::InvalidInput(msg) => (-32602, msg),
    other => (-32002, other.to_string()),
  }
}

fn overview_document_json(document: &myoxus_application::workspace_overview::OverviewDocument) -> Value {
  json!({
    "docId": document.doc_id.to_string(),
    "externalId": document.reference.resource_id(),
    "title": document.title,
    "published": document.public_mode.is_some(),
    "canEdit": document.can_edit,
    "updatedAt": document.updated_at.to_rfc3339(),
  })
}

pub(super) async fn folder_overview_get(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  if !auth.has_scope("read:docs") {
    return Err((-32003, "Scope 'read:docs' required".to_string()));
  }
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let folder_id = parse_optional_string(params, "folder_id")?;
  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::Read).await?;

  let lifecycle = state
    .workspace_overview_lifecycle
    .as_ref()
    .ok_or_else(|| (-32002, "Workspace overview lifecycle service unavailable".to_string()))?;
  let overview = lifecycle
    .get_overview(auth.user_id, workspace_id, folder_id.as_deref())
    .await
    .map_err(map_overview_auth_error)?;

  Ok(json!({
    "content": [{"type": "text", "text": serde_json::to_string_pretty(&json!({
      "workspaceId": workspace_id.to_string(),
      "folderId": folder_id,
      "hasOverview": overview.is_some(),
      "overview": overview.as_ref().map(overview_document_json),
    })).unwrap_or_default()}]
  }))
}

pub(super) async fn folder_overview_create(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  if !auth.has_scope("write:docs") {
    return Err((-32003, "Scope 'write:docs' required".to_string()));
  }
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let folder_id = parse_optional_string(params, "folder_id")?;
  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  let required_action = if folder_id.is_some() {
    WorkspaceAction::OrganizeUpdate
  } else {
    WorkspaceAction::SettingsUpdate
  };
  assert_workspace_permission(state, auth.user_id, workspace_id, required_action).await?;

  let lifecycle = state
    .workspace_overview_lifecycle
    .as_ref()
    .ok_or_else(|| (-32002, "Workspace overview lifecycle service unavailable".to_string()))?;

  optional_mcp_write("folder_overview_create", params, auth, state, async {
    let (overview, overview_revision) = lifecycle
      .create_overview_document(auth.user_id, workspace_id, folder_id.as_deref())
      .await
      .map_err(map_overview_auth_error)?;

    Ok(json!({
      "content": [{"type": "text", "text": serde_json::to_string_pretty(&json!({
        "workspaceId": workspace_id.to_string(),
        "folderId": folder_id,
        "overview": overview_document_json(&overview),
        "overviewRevision": overview_revision,
      })).unwrap_or_default()}]
    }))
  })
  .await
}

pub(super) async fn folder_overview_delete(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  if !auth.has_scope("write:docs") {
    return Err((-32003, "Scope 'write:docs' required".to_string()));
  }
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let folder_id = parse_optional_string(params, "folder_id")?;
  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  let required_action = if folder_id.is_some() {
    WorkspaceAction::OrganizeUpdate
  } else {
    WorkspaceAction::SettingsUpdate
  };
  assert_workspace_permission(state, auth.user_id, workspace_id, required_action).await?;

  let lifecycle = state
    .workspace_overview_lifecycle
    .as_ref()
    .ok_or_else(|| (-32002, "Workspace overview lifecycle service unavailable".to_string()))?;

  optional_mcp_write("folder_overview_delete", params, auth, state, async {
    let deleted = lifecycle
      .delete_overview_document(auth.user_id, workspace_id, folder_id.as_deref())
      .await
      .map_err(map_overview_auth_error)?;

    Ok(json!({
      "content": [{"type": "text", "text": serde_json::to_string_pretty(&json!({
        "workspaceId": workspace_id.to_string(),
        "folderId": folder_id,
        "deleted": true,
        "deletedDocId": deleted.deleted_doc_id.to_string(),
        "deletedExternalId": deleted.deleted_doc_external_id,
        "overviewRevision": deleted.overview_revision,
      })).unwrap_or_default()}]
    }))
  })
  .await
}

pub(super) async fn folder_entry_list(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  if !auth.has_scope("read:docs") {
    return Err((-32003, "Scope 'read:docs' required".to_string()));
  }

  let workspace_id = parse_uuid(params, "workspace_id")?;
  let parent_filter = parse_optional_string(params, "parent_id")?;
  let target_type_filter = parse_optional_folder_entry_type(params, "target_type")?;
  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::Read).await?;

  let (revision, entries) = workspace_content_link_service(state)
    .visible_links(auth.user_id, workspace_id)
    .await
    .map_err(map_workspace_content_link_error)?;
  let entries = entries
    .into_iter()
    .filter(|record| match &parent_filter {
      Some(parent_id) => record.parent_id.as_deref() == Some(parent_id.as_str()),
      None => true,
    })
    .filter(|record| match &target_type_filter {
      Some(target_type) => record.row_type == target_type.as_str(),
      None => true,
    })
    .map(entry_json)
    .collect::<Vec<_>>();

  Ok(json!({
    "content": [{"type": "text", "text": serde_json::to_string_pretty(&json!({
      "workspaceId": workspace_id.to_string(),
      "revision": revision,
      "entries": entries,
    })).unwrap_or_default()}]
  }))
}

pub(super) async fn folder_entry_create(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  if !auth.has_scope("write:docs") {
    return Err((-32003, "Scope 'write:docs' required".to_string()));
  }

  let workspace_id = parse_uuid(params, "workspace_id")?;
  let parent_id = required_string(params, "parent_id")?;
  let target_type = parse_required_folder_entry_type(params, "target_type")?;
  let target_id = required_string(params, "target_id")?;
  let target_workspace_id = parse_optional_uuid(params, "target_workspace_id")?;
  let index = parse_optional_string(params, "index")?;

  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;

  optional_mcp_write("folder_entry_create", params, auth, state, async {
    let entry_id = Uuid::new_v4().to_string();
    let entry = workspace_content_link_service(state)
      .create(
        auth.user_id,
        workspace_id,
        CreateOrganizerLink {
          id: entry_id.clone(),
          parent_id,
          link_type: target_type,
          target_id,
          target_workspace_id,
          index,
        },
      )
      .await
      .map_err(map_workspace_content_link_error)?;

    Ok(json!({
      "content": [{"type": "text", "text": serde_json::to_string_pretty(&json!({
        "workspaceId": workspace_id.to_string(),
        "entry": entry_json(entry),
      })).unwrap_or_default()}]
    }))
  })
  .await
}

pub(super) async fn folder_entry_update(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  if !auth.has_scope("write:docs") {
    return Err((-32003, "Scope 'write:docs' required".to_string()));
  }

  let workspace_id = parse_uuid(params, "workspace_id")?;
  let entry_id = required_string(params, "entry_id")?;
  let parent_id = parse_optional_string(params, "parent_id")?;
  let has_parent_update = params.get("parent_id").is_some();
  let target_type = parse_optional_folder_entry_type(params, "target_type")?;
  let target_id = parse_optional_string(params, "target_id")?;
  let target_workspace_id = if params.get("target_workspace_id").is_some() {
    Some(parse_optional_uuid(params, "target_workspace_id")?)
  } else {
    None
  };
  let index = parse_optional_string(params, "index")?;
  if !has_parent_update
    && target_type.is_none()
    && target_id.is_none()
    && target_workspace_id.is_none()
    && index.is_none()
  {
    return Err((
      -32602,
      "folder_entry_update requires at least one mutable field".to_string(),
    ));
  }

  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;

  optional_mcp_write("folder_entry_update", params, auth, state, async {
    if has_parent_update && parent_id.is_none() {
      return Err((-32602, "folder entries cannot be moved to the root".to_string()));
    }
    let updated = workspace_content_link_service(state)
      .update(
        auth.user_id,
        workspace_id,
        &entry_id,
        UpdateOrganizerLink {
          parent_id: has_parent_update.then_some(parent_id).flatten(),
          link_type: target_type,
          target_id,
          target_workspace_id,
          index,
        },
      )
      .await
      .map_err(map_workspace_content_link_error)?;

    Ok(json!({
      "content": [{"type": "text", "text": serde_json::to_string_pretty(&json!({
        "workspaceId": workspace_id.to_string(),
        "entry": entry_json(updated),
      })).unwrap_or_default()}]
    }))
  })
  .await
}

pub(super) async fn folder_entry_delete(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  if !auth.has_scope("write:docs") {
    return Err((-32003, "Scope 'write:docs' required".to_string()));
  }

  let workspace_id = parse_uuid(params, "workspace_id")?;
  let entry_id = required_string(params, "entry_id")?;
  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;

  optional_mcp_write("folder_entry_delete", params, auth, state, async {
    workspace_content_link_service(state)
      .delete(auth.user_id, workspace_id, &entry_id)
      .await
      .map_err(map_workspace_content_link_error)?;

    Ok(json!({
      "content": [{"type": "text", "text": serde_json::to_string_pretty(&json!({
        "workspaceId": workspace_id.to_string(),
        "deletedEntryId": entry_id,
      })).unwrap_or_default()}]
    }))
  })
  .await
}

pub(super) fn sanitize_folder_name(params: &Value) -> Result<String, (i32, String)> {
  let name = required_string(params, "name")?;
  validate_folder_name(name)
}

pub(super) fn optional_sanitized_folder_name(params: &Value) -> Result<Option<String>, (i32, String)> {
  if params.get("name").is_none() {
    return Ok(None);
  }
  let name = required_string(params, "name")?;
  validate_folder_name(name).map(Some)
}

pub(super) fn validate_folder_name(name: String) -> Result<String, (i32, String)> {
  if name.chars().count() > 256 {
    return Err((-32602, "folder name must be at most 256 characters".to_string()));
  }
  Ok(name)
}

pub(super) fn parse_required_folder_entry_type(params: &Value, key: &str) -> Result<OrganizerLinkType, (i32, String)> {
  let value = required_string(params, key)?;
  validate_folder_entry_type(value)
}

pub(super) fn parse_optional_folder_entry_type(
  params: &Value,
  key: &str,
) -> Result<Option<OrganizerLinkType>, (i32, String)> {
  match parse_optional_string(params, key)? {
    Some(value) => validate_folder_entry_type(value).map(Some),
    None => Ok(None),
  }
}

pub(super) fn validate_folder_entry_type(value: String) -> Result<OrganizerLinkType, (i32, String)> {
  OrganizerLinkType::parse(&value).map_err(map_organizer_error)
}

pub(super) fn organizer_service(state: &McpToolState) -> OrganizerService<DocService> {
  OrganizerService::new(state.doc_service.clone())
}

pub(crate) fn workspace_content_link_service(state: &McpToolState) -> WorkspaceContentLinkService {
  WorkspaceContentLinkService::new(state.doc_service.clone(), state.permission_service.clone())
    .with_database_definition(
      state
        .database_services
        .as_ref()
        .map(|services| services.definition.clone()),
    )
    .with_workspace_tag_service(state.workspace_tag_service.clone())
}

pub(super) fn map_workspace_content_link_error(error: WorkspaceContentLinkError) -> (i32, String) {
  match error {
    WorkspaceContentLinkError::DeniedOrMissing => (-32004, "Organizer link target was not found".to_string()),
    WorkspaceContentLinkError::DependencyUnavailable => {
      (-32002, "Organizer link dependency is unavailable".to_string())
    }
    WorkspaceContentLinkError::Organizer(error) => map_organizer_error(error),
  }
}

pub(super) fn flatten_organizer_rows(nodes: &[OrganizerSnapshotNode]) -> Vec<OrganizerRow> {
  let mut rows = Vec::new();
  let mut stack = nodes.iter().rev().collect::<Vec<_>>();
  while let Some(node) = stack.pop() {
    rows.push(node.row.clone());
    stack.extend(node.children.iter().rev());
  }
  rows
}

pub(super) fn folder_json(row: OrganizerRow) -> Value {
  json!({
    "id": row.id,
    "parentId": row.parent_id,
    "name": row.data,
    "type": row.row_type,
    "index": row.index,
  })
}

pub(super) fn entry_json(row: OrganizerRow) -> Value {
  json!({
    "id": row.id,
    "parentId": row.parent_id,
    "targetType": row.row_type,
    "targetId": row.data,
    "targetWorkspaceId": row.target_workspace_id,
    "index": row.index,
  })
}

pub(super) fn map_organizer_error(error: OrganizerError) -> (i32, String) {
  let code = match &error {
    OrganizerError::FolderNotFound(_) | OrganizerError::EntryNotFound(_) => -32004,
    OrganizerError::Storage | OrganizerError::Decode | OrganizerError::InvalidDocumentKey => -32002,
    OrganizerError::MalformedRow(_)
    | OrganizerError::BrokenParent(_)
    | OrganizerError::Cycle(_)
    | OrganizerError::DuplicateResource { .. }
    | OrganizerError::InvalidRepairSelection(_)
    | OrganizerError::InvalidFolderName
    | OrganizerError::UnsupportedLinkType
    | OrganizerError::InvalidTarget
    | OrganizerError::InvalidWorkspaceTarget
    | OrganizerError::EntryAtRoot
    | OrganizerError::EmptyMutation
    | OrganizerError::InvalidOrderKey => -32602,
    OrganizerError::ReindexRequired | OrganizerError::RepairConflict { .. } => -32009,
    OrganizerError::StaleRevision { .. } => -32010,
  };
  let entry_ids = error.affected_entry_ids();
  if matches!(
    error,
    OrganizerError::Storage | OrganizerError::Decode | OrganizerError::InvalidDocumentKey
  ) {
    tracing::error!(
      jsonrpc_code = code,
      error_kind = error.diagnostic_kind(),
      ?entry_ids,
      error = %error,
      "mcp.organizer_operation_failed"
    );
  } else {
    tracing::warn!(
      jsonrpc_code = code,
      error_kind = error.diagnostic_kind(),
      ?entry_ids,
      error = %error,
      "mcp.organizer_operation_failed"
    );
  }
  (code, error.to_string())
}
