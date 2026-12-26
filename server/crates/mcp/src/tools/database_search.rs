// SPDX-License-Identifier: AGPL-3.0-or-later
//! Thin MCP adapter for `database_search` (`MCP-FC-14`):
//! full-text search across databases and rows in a workspace via `DatabaseServices`,
//! enforcing `read:databases`, workspace membership, active database visibility,
//! and bounded output size.

use std::collections::HashMap;

use myoxus_domain::database::{DatabaseInventoryFilter, DatabaseLifecycleFilter, DatabaseSearchFilter};
use myoxus_domain::permission::WorkspaceAction;
use myoxus_domain::repositories::PageRequest;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::auth::McpAuthContext;

use super::McpToolState;
use super::shared::{
  assert_workspace_permission, check_workspace_membership, database_services, mcp_database_error, mcp_json_response,
  parse_optional_i64, parse_optional_uuid, parse_uuid, require_mcp_database_scope, required_string,
};

#[tracing::instrument(skip_all)]
pub(super) async fn search(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  require_mcp_database_scope(auth, false)?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let query = required_string(params, "query")?;
  if query.chars().count() > 200 {
    return Err((-32602, "query exceeds 200 characters".to_string()));
  }
  let database_id = parse_optional_uuid(params, "database_id")?;
  let include_databases = match params.get("include_databases") {
    None | Some(Value::Null) => true,
    Some(Value::Bool(flag)) => *flag,
    Some(_) => return Err((-32602, "include_databases must be a boolean".to_string())),
  };
  let limit = match parse_optional_i64(params, "limit")? {
    None => 50_i64,
    Some(value) if (1..=200).contains(&value) => value,
    Some(_) => return Err((-32602, "limit must be an integer between 1 and 200".to_string())),
  };
  let offset = match parse_optional_i64(params, "offset")? {
    None => 0_i64,
    Some(value) if value >= 0 => value,
    Some(_) => return Err((-32602, "offset must be a non-negative integer".to_string())),
  };

  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::Read).await?;

  let services = database_services(state)?;

  // Validate scoped database belongs to this workspace and is active.
  if let Some(target_db_id) = database_id {
    let record = services
      .definition
      .get_database(auth.user_id, target_db_id)
      .await
      .map_err(mcp_database_error)?;
    if record.database.workspace_id != workspace_id || record.database.deleted_at.is_some() {
      return Err((-32004, "Database not found in workspace".to_string()));
    }
  }

  // Load active databases in the workspace for authoritative ACL visibility and title enrichment.
  let active_databases = services
    .views
    .list_databases(
      auth.user_id,
      workspace_id,
      PageRequest { limit: 500, offset: 0 },
      DatabaseInventoryFilter {
        search: None,
        database_ids: database_id.map(|id| vec![id]),
        lifecycle: DatabaseLifecycleFilter::Active,
        ..Default::default()
      },
    )
    .await
    .map_err(mcp_database_error)?;
  let active_titles: HashMap<Uuid, String> = active_databases.iter().map(|db| (db.id, db.title.clone())).collect();

  let matched_databases: Vec<Value> = if include_databases {
    let matching = services
      .views
      .list_databases(
        auth.user_id,
        workspace_id,
        PageRequest {
          limit: limit.min(50),
          offset: 0,
        },
        DatabaseInventoryFilter {
          search: Some(query.clone()),
          database_ids: database_id.map(|id| vec![id]),
          lifecycle: DatabaseLifecycleFilter::Active,
          ..Default::default()
        },
      )
      .await
      .map_err(mcp_database_error)?;
    matching
      .into_iter()
      .map(|db| {
        json!({
          "databaseId": db.id.to_string(),
          "title": db.title,
          "description": db.description,
          "rowCount": db.row_count,
          "fieldCount": db.field_count,
          "updatedAt": db.updated_at.to_rfc3339(),
        })
      })
      .collect()
  } else {
    Vec::new()
  };

  let raw_hits = services
    .projection
    .search_rows(DatabaseSearchFilter {
      workspace_id,
      database_id,
      query: query.clone(),
      first: Some(limit),
      offset: Some(offset),
      after: None,
    })
    .await
    .map_err(mcp_database_error)?;

  let matched_rows: Vec<Value> = raw_hits
    .into_iter()
    .filter_map(|hit| {
      let db_title = active_titles.get(&hit.database_id)?;
      Some(json!({
        "rowId": hit.row_id.to_string(),
        "databaseId": hit.database_id.to_string(),
        "databaseTitle": db_title,
        "title": hit.title,
        "snippet": hit.snippet,
        "hasContentDocument": hit.has_content_document,
        "updatedAt": hit.updated_at.to_rfc3339(),
      }))
    })
    .collect();

  let payload = json!({
    "workspaceId": workspace_id.to_string(),
    "query": query,
    "databases": matched_databases,
    "rows": matched_rows,
    "totalDatabases": matched_databases.len(),
    "totalRows": matched_rows.len(),
    "offset": offset,
    "limit": limit,
  });

  if serde_json::to_vec(&payload)
    .map_err(|_| (-32002, "database_search serialization failed".to_string()))?
    .len()
    > state.document_export_max_bytes
  {
    return Err((
      -32009,
      "RESULT_TOO_LARGE: database_search response exceeds output bound; use a smaller limit".to_string(),
    ));
  }

  Ok(mcp_json_response(payload))
}
