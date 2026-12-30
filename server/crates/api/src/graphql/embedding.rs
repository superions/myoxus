// SPDX-License-Identifier: AGPL-3.0-or-later
//! Workspace embedding status, ignored-doc, and workspace-file GraphQL types and sub-resolvers.

use std::sync::Arc;

use async_graphql::{Context, Result, Upload};
use chrono::{DateTime, Utc};

use myoxus_application::permission::AccessController;

use super::admin_dashboard::ensure_authenticated_snapshot;
use super::auth;
use super::copilot_context::ContextEmbedStatusType;
use super::copilot_helpers::{persist_workspace_file, persist_workspace_ignored_docs};

#[derive(async_graphql::SimpleObject, Clone)]
#[graphql(name = "ContextWorkspaceEmbeddingStatus")]
pub struct ContextWorkspaceEmbeddingStatusType {
  pub embedded: i64,
  pub total: i64,
  pub available: bool,
  pub status: ContextEmbedStatusType,
  pub error: Option<String>,
  /// Whether native full-text workspace search (`search_docs`) is available on this server.
  pub native_search_available: bool,
}

/// Workspace embedding resolver container — returned by `workspace { embedding { ... } }`.
///
/// Provides sub-resolvers for files, ignoredDocs, and allIgnoredDocs.
pub struct WorkspaceEmbeddingType {
  pub workspace_id: uuid::Uuid,
}

/// A single ignored doc entry with metadata.
#[derive(async_graphql::SimpleObject, Clone)]
#[graphql(name = "CopilotIgnoredDocNode")]
pub struct CopilotIgnoredDocNode {
  #[graphql(name = "docId")]
  pub doc_id: String,
  #[graphql(name = "createdAt")]
  pub created_at: Option<DateTime<Utc>>,
  #[graphql(name = "docCreatedAt")]
  pub doc_created_at: Option<DateTime<Utc>>,
  #[graphql(name = "docUpdatedAt")]
  pub doc_updated_at: Option<DateTime<Utc>>,
  pub title: Option<String>,
  #[graphql(name = "createdBy")]
  pub created_by: Option<String>,
  #[graphql(name = "createdByAvatar")]
  pub created_by_avatar: Option<String>,
  #[graphql(name = "updatedBy")]
  pub updated_by: Option<String>,
}

/// Edge wrapper for paginated ignored doc results.
#[derive(async_graphql::SimpleObject, Clone)]
#[graphql(name = "CopilotIgnoredDocEdge")]
pub struct CopilotIgnoredDocEdge {
  pub node: CopilotIgnoredDocNode,
}

/// Relay-style paginated ignored docs.
#[derive(async_graphql::SimpleObject, Clone)]
#[graphql(name = "PaginatedCopilotIgnoredDocs")]
pub struct PaginatedCopilotIgnoredDocsType {
  #[graphql(name = "totalCount")]
  pub total_count: i32,
  #[graphql(name = "pageInfo")]
  pub page_info: auth::PageInfoType,
  pub edges: Vec<CopilotIgnoredDocEdge>,
}

/// Minimal ignored doc entry for allIgnoredDocs.
#[derive(async_graphql::SimpleObject, Clone)]
#[graphql(name = "CopilotIgnoredDocBasic")]
pub struct CopilotIgnoredDocBasic {
  #[graphql(name = "docId")]
  pub doc_id: String,
  #[graphql(name = "createdAt")]
  pub created_at: Option<DateTime<Utc>>,
}

/// Edge wrapper for paginated workspace file results.
#[derive(async_graphql::SimpleObject, Clone)]
#[graphql(name = "CopilotWorkspaceFileEdge")]
pub struct CopilotWorkspaceFileEdge {
  pub node: CopilotWorkspaceFileType,
}

/// Relay-style paginated workspace files.
#[derive(async_graphql::SimpleObject, Clone)]
#[graphql(name = "PaginatedCopilotWorkspaceFiles")]
pub struct PaginatedCopilotWorkspaceFilesType {
  #[graphql(name = "totalCount")]
  pub total_count: i32,
  #[graphql(name = "pageInfo")]
  pub page_info: auth::PageInfoType,
  pub edges: Vec<CopilotWorkspaceFileEdge>,
}

#[derive(async_graphql::SimpleObject, Clone)]
#[graphql(name = "CopilotWorkspaceFile")]
pub struct CopilotWorkspaceFileType {
  #[graphql(name = "fileId")]
  pub id: String,
  pub blob_id: String,
  #[graphql(name = "fileName")]
  pub name: String,
  pub mime_type: String,
  /// File creation timestamp in UTC.
  pub created_at: DateTime<Utc>,
  /// File size in bytes (default 0).
  pub size: i64,
  /// Workspace ID that owns this file.
  pub workspace_id: String,
}

// ─── WorkspaceEmbeddingType sub-resolvers ────────────────────────────────────

#[async_graphql::Object(name = "WorkspaceEmbeddingType")]
impl WorkspaceEmbeddingType {
  async fn files(
    &self,
    ctx: &Context<'_>,
    pagination: Option<auth::PaginationInputType>,
  ) -> Result<PaginatedCopilotWorkspaceFilesType> {
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| "Internal error")?;
    let empty = PaginatedCopilotWorkspaceFilesType {
      total_count: 0,
      page_info: auth::PageInfoType {
        has_next_page: false,
        has_previous_page: false,
        end_cursor: None,
        start_cursor: None,
      },
      edges: Vec::new(),
    };
    let Some(workspace_state) = state
      .copilot()
      .get_workspace_state(self.workspace_id)
      .await
      .map_err(crate::graphql::utils::map_gql_error)?
    else {
      return Ok(empty);
    };
    let files = workspace_state
      .metadata
      .get("workspaceFiles")
      .and_then(|v| v.as_array())
      .cloned()
      .unwrap_or_default();
    let total_count = files.len() as i32;
    let pagination = pagination.unwrap_or_default();
    let skip = pagination.offset.unwrap_or(0).max(0) as usize;
    let take = pagination.first.unwrap_or(20).clamp(1, 100) as usize;
    let page: Vec<CopilotWorkspaceFileType> = files
      .into_iter()
      .skip(skip)
      .take(take)
      .filter_map(|f| {
        let created_at_str = f.get("createdAt")?.as_str()?;
        let created_at = DateTime::parse_from_rfc3339(created_at_str).ok()?.with_timezone(&Utc);
        Some(CopilotWorkspaceFileType {
          id: f.get("id")?.as_str()?.to_string(),
          blob_id: f.get("blobId")?.as_str()?.to_string(),
          name: f.get("name")?.as_str()?.to_string(),
          mime_type: f
            .get("mimeType")
            .and_then(|v| v.as_str())
            .unwrap_or("application/octet-stream")
            .to_string(),
          created_at,
          size: f.get("size").and_then(|v| v.as_i64()).unwrap_or(0),
          workspace_id: f.get("workspaceId")?.as_str()?.to_string(),
        })
      })
      .collect();
    let has_next_page = (skip + take) < total_count as usize;
    Ok(PaginatedCopilotWorkspaceFilesType {
      total_count,
      page_info: auth::PageInfoType {
        has_next_page,
        has_previous_page: skip > 0,
        end_cursor: None,
        start_cursor: None,
      },
      edges: page.into_iter().map(|node| CopilotWorkspaceFileEdge { node }).collect(),
    })
  }

  #[graphql(name = "ignoredDocs")]
  async fn ignored_docs(
    &self,
    ctx: &Context<'_>,
    pagination: Option<auth::PaginationInputType>,
  ) -> Result<PaginatedCopilotIgnoredDocsType> {
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| "Internal error")?;
    let workspace_state = state
      .copilot()
      .get_workspace_state(self.workspace_id)
      .await
      .map_err(crate::graphql::utils::map_gql_error)?;
    let all_entries = workspace_state
      .map(|workspace_state| ignored_doc_entries(&workspace_state))
      .unwrap_or_default();
    let total_count = all_entries.len() as i32;
    let pagination = pagination.unwrap_or_default();
    let skip = pagination.offset.unwrap_or(0).max(0) as usize;
    let take = pagination.first.unwrap_or(20).clamp(1, 100) as usize;
    let page = all_entries.into_iter().skip(skip).take(take).collect::<Vec<_>>();
    let has_next_page = (skip + take) < total_count as usize;
    let end_cursor = if page.is_empty() {
      None
    } else {
      Some(format!("{}", skip + page.len()))
    };
    let edges = page
      .into_iter()
      .map(|(doc_id, created_at)| CopilotIgnoredDocEdge {
        node: CopilotIgnoredDocNode {
          doc_id,
          created_at,
          doc_created_at: None,
          doc_updated_at: None,
          title: None,
          created_by: None,
          created_by_avatar: None,
          updated_by: None,
        },
      })
      .collect();
    Ok(PaginatedCopilotIgnoredDocsType {
      total_count,
      page_info: auth::PageInfoType {
        has_next_page,
        has_previous_page: skip > 0,
        end_cursor,
        start_cursor: if skip > 0 { Some(format!("{}", skip)) } else { None },
      },
      edges,
    })
  }

  #[graphql(name = "allIgnoredDocs")]
  async fn all_ignored_docs(&self, ctx: &Context<'_>) -> Result<Vec<CopilotIgnoredDocBasic>> {
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| "Internal error")?;
    let workspace_state = state
      .copilot()
      .get_workspace_state(self.workspace_id)
      .await
      .map_err(crate::graphql::utils::map_gql_error)?;
    Ok(
      workspace_state
        .map(|workspace_state| {
          ignored_doc_entries(&workspace_state)
            .into_iter()
            .map(|(doc_id, created_at)| CopilotIgnoredDocBasic { doc_id, created_at })
            .collect()
        })
        .unwrap_or_default(),
    )
  }
}

pub(super) fn ignored_doc_entries(
  workspace_state: &myoxus_domain::entities::CopilotWorkspaceState,
) -> Vec<(String, Option<DateTime<Utc>>)> {
  let created_at_by_doc = workspace_state
    .metadata
    .get("ignoredDocCreatedAt")
    .and_then(serde_json::Value::as_object);
  workspace_state
    .ignored_doc_ids
    .iter()
    .map(|doc_id| {
      let doc_id = doc_id.to_string();
      let created_at = created_at_by_doc
        .and_then(|timestamps| timestamps.get(&doc_id))
        .and_then(serde_json::Value::as_str)
        .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
        .map(|value| value.with_timezone(&Utc));
      (doc_id, created_at)
    })
    .collect()
}

pub(super) async fn query_workspace_embedding_status(
  ctx: &Context<'_>,
  workspace_id: String,
) -> Result<ContextWorkspaceEmbeddingStatusType> {
  let state = ctx
    .data::<Arc<crate::state::ApiState>>()
    .map_err(|_| async_graphql::Error::new("ApiState missing"))?;
  let snapshot = ensure_authenticated_snapshot(ctx, state).await?;
  let workspace_uuid =
    uuid::Uuid::parse_str(&workspace_id).map_err(|_| async_graphql::Error::new("invalid workspace id"))?;
  state
    .permission_service()
    .assert(
      &myoxus_application::permission::WorkspaceResource {
        user_id: snapshot.user.id,
        workspace_id: workspace_uuid,
      },
      myoxus_domain::permission::WorkspaceAction::Copilot,
    )
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;

  let (copilot_cfg, _, embedding_provider) = state.copilot_snapshot().await;
  let index = state
    .copilot_embedding_repo()
    .ok_or_else(|| async_graphql::Error::new("embedding repository unavailable"))?
    .workspace_index_status(
      workspace_uuid,
      &copilot_cfg.embedding.model,
      copilot_cfg.embedding.dimensions,
    )
    .await
    .map_err(|_| async_graphql::Error::new("embedding status unavailable"))?;
  let configured = embedding_provider.is_some();
  let status = if !configured {
    ContextEmbedStatusType::Failed
  } else if index.processing {
    ContextEmbedStatusType::Processing
  } else if index.failed || index.total == 0 || index.embedded < index.total {
    ContextEmbedStatusType::Failed
  } else {
    ContextEmbedStatusType::Finished
  };
  Ok(ContextWorkspaceEmbeddingStatusType {
    embedded: index.embedded,
    total: index.total,
    available: configured && index.embedded > 0,
    status,
    error: if !configured {
      Some("EMBEDDING_UNCONFIGURED".into())
    } else if status == ContextEmbedStatusType::Failed {
      Some("EMBEDDING_INDEX_UNAVAILABLE".into())
    } else {
      None
    },
    native_search_available: state.search_repository().is_some(),
  })
}

pub(super) async fn update_workspace_embedding_ignored_docs(
  ctx: &Context<'_>,
  workspace_id: String,
  add: Option<Vec<String>>,
  remove: Option<Vec<String>>,
) -> Result<i32> {
  let state = ctx
    .data::<Arc<crate::state::ApiState>>()
    .map_err(|_| async_graphql::Error::new("ApiState missing"))?;
  let snapshot = ensure_authenticated_snapshot(ctx, state).await?;
  let workspace_uuid =
    uuid::Uuid::parse_str(&workspace_id).map_err(|_| async_graphql::Error::new("invalid workspace id"))?;
  state
    .permission_service()
    .assert(
      &myoxus_application::permission::WorkspaceResource {
        user_id: snapshot.user.id,
        workspace_id: workspace_uuid,
      },
      myoxus_domain::permission::WorkspaceAction::SettingsUpdate,
    )
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;

  let mut set: std::collections::BTreeSet<String> = state
    .copilot()
    .get_workspace_state(workspace_uuid)
    .await
    .map_err(crate::graphql::utils::map_gql_error)?
    .map(|state| state.ignored_doc_ids.into_iter().map(|id| id.to_string()).collect())
    .unwrap_or_default();
  for doc_id in add.unwrap_or_default() {
    set.insert(doc_id);
  }
  for doc_id in remove.unwrap_or_default() {
    set.remove(&doc_id);
  }
  persist_workspace_ignored_docs(state, workspace_uuid, &set).await?;
  Ok(set.len() as i32)
}

pub(super) async fn queue_workspace_embedding(
  ctx: &Context<'_>,
  workspace_id: String,
  doc_id: Vec<String>,
) -> Result<bool> {
  let state = ctx
    .data::<Arc<crate::state::ApiState>>()
    .map_err(|_| async_graphql::Error::new("ApiState missing"))?;
  let snapshot = ensure_authenticated_snapshot(ctx, state).await?;
  let workspace_uuid =
    uuid::Uuid::parse_str(&workspace_id).map_err(|_| async_graphql::Error::new("invalid workspace id"))?;
  state
    .permission_service()
    .assert(
      &myoxus_application::permission::WorkspaceResource {
        user_id: snapshot.user.id,
        workspace_id: workspace_uuid,
      },
      myoxus_domain::permission::WorkspaceAction::Copilot,
    )
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;
  let explicit = !doc_id.is_empty();
  let mut ids = Vec::new();
  if explicit {
    for reference in doc_id {
      let id = crate::graphql::utils::resolve_doc_id(state, workspace_uuid, &reference).await?;
      auth::assert_copilot_doc_access(state, snapshot.user.id, workspace_uuid, id).await?;
      if !ids.contains(&id) {
        ids.push(id);
      }
    }
  } else {
    ids = state
      .doc()
      .list_content_docs_in_workspace(workspace_uuid, i64::MAX)
      .await
      .map_err(crate::graphql::utils::map_gql_error)?
      .into_iter()
      .filter(myoxus_application::copilot::embedding::is_embedding_document)
      .map(|doc| doc.id)
      .collect();
    let readable = state
      .permission_service()
      .readable_doc_ids(snapshot.user.id, workspace_uuid, &ids)
      .await
      .map_err(crate::graphql::utils::map_gql_error)?;
    ids.retain(|id| readable.contains(id));
  }
  let indexer = state
    .embedding_indexer()
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;
  for id in ids {
    indexer
      .queue_source(
        workspace_uuid,
        Some(snapshot.user.id),
        myoxus_domain::entities::CopilotEmbeddingSourceType::Doc,
        id.to_string(),
      )
      .await
      .map_err(crate::graphql::utils::map_gql_error)?;
  }
  Ok(true)
}

pub(super) async fn add_workspace_embedding_files(
  ctx: &Context<'_>,
  workspace_id: String,
  blob: Upload,
) -> Result<CopilotWorkspaceFileType> {
  let upload = blob
    .value(ctx)
    .map_err(|e| async_graphql::Error::new(format!("invalid upload: {e}")))?;
  let file_id = uuid::Uuid::new_v4().to_string();
  let item = CopilotWorkspaceFileType {
    id: file_id.clone(),
    blob_id: file_id,
    name: upload.filename,
    mime_type: upload
      .content_type
      .clone()
      .unwrap_or_else(|| "application/octet-stream".to_string()),
    created_at: Utc::now(),
    size: 0,
    workspace_id: workspace_id.clone(),
  };
  persist_workspace_file(ctx, workspace_id, item.clone(), true).await?;
  Ok(item)
}
