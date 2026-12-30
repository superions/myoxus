// SPDX-License-Identifier: AGPL-3.0-or-later
//! Copilot context types, sub-resolvers, and item-ingestion helpers.

use std::sync::Arc;

use async_graphql::{Context, ErrorExtensions, Result, Upload};
use serde_json::json;

use myoxus_application::permission::AccessController;

use super::admin_dashboard::ensure_authenticated_snapshot;
use super::auth;
use super::copilot_helpers::fetch_transcription_job_for_owner;

/// Copilot context with sub-fields for items (blobs, docs, files, tags, collections).
///
/// Maps to `CopilotContext` in the GraphQL schema, returned by
/// `copilot { contexts(...) }`.
pub struct CopilotContextType {
  pub id: String,
  pub workspace_id: Option<String>,
  pub name: String,
  pub created_at: i64,
}

/// Match result for vector/embedding search.
#[derive(async_graphql::SimpleObject, Clone)]
#[graphql(name = "CopilotContextMatchedDoc")]
pub struct CopilotContextMatchedDocType {
  pub doc_id: String,
  pub content: String,
  /// Chunk index from the embedding record.
  pub chunk: i32,
  /// Cosine distance exposed as `distance` for client compatibility.
  #[graphql(name = "distance")]
  pub score: f64,
}

/// Match result for file search.
#[derive(async_graphql::SimpleObject, Clone)]
#[graphql(name = "CopilotContextMatchedFile")]
pub struct CopilotContextMatchedFileType {
  pub file_id: String,
  pub content: String,
  /// Original blob ID from the file record.
  pub blob_id: String,
  /// File name from the file record.
  pub name: String,
  /// MIME type from the file record.
  pub mime_type: String,
  /// Chunk index from the embedding record.
  pub chunk: i32,
  /// Cosine distance exposed as `distance` for client compatibility.
  #[graphql(name = "distance")]
  pub score: f64,
}

#[derive(async_graphql::SimpleObject, Clone)]
#[graphql(name = "CopilotContextBlob")]
pub struct CopilotContextBlobType {
  pub id: String,
  pub created_at: i64,
  pub status: Option<ContextEmbedStatusType>,
}

#[derive(async_graphql::SimpleObject, Clone)]
#[graphql(name = "CopilotContextDoc")]
pub struct CopilotContextDocType {
  pub id: String,
  pub created_at: i64,
  pub status: Option<ContextEmbedStatusType>,
}

#[derive(async_graphql::SimpleObject, Clone)]
#[graphql(name = "CopilotContextCategory")]
pub struct CopilotContextCategoryType {
  pub id: String,
  pub created_at: i64,
  #[graphql(name = "type")]
  pub category_type: String,
  pub docs: Vec<CopilotContextDocType>,
}

#[derive(async_graphql::SimpleObject, Clone)]
#[graphql(name = "CopilotContextFile")]
pub struct CopilotContextFileType {
  pub id: String,
  pub blob_id: String,
  pub name: String,
  pub mime_type: String,
  pub chunk_size: i64,
  pub created_at: i64,
  pub status: ContextEmbedStatusType,
  pub error: Option<String>,
}

#[derive(async_graphql::SimpleObject, Clone)]
#[graphql(name = "TranscriptionItemType")]
pub struct TranscriptionItemType {
  pub start: String,
  pub end: String,
  pub speaker: String,
  pub transcription: String,
}

#[derive(async_graphql::Enum, Copy, Clone, Eq, PartialEq)]
#[graphql(name = "AiJobStatus", rename_items = "PascalCase")]
pub enum AiJobStatusType {
  Failed,
  Finished,
  Pending,
  Running,
}

#[derive(async_graphql::Enum, Copy, Clone, Eq, PartialEq)]
#[graphql(name = "ContextEmbedStatus")]
pub enum ContextEmbedStatusType {
  #[graphql(name = "failed")]
  Failed,
  #[graphql(name = "finished")]
  Finished,
  #[graphql(name = "processing")]
  Processing,
}

/// Provider timing and speakers remain unknown when absent.
#[derive(async_graphql::SimpleObject, Clone)]
#[graphql(name = "TranscriptionSegmentType")]
pub struct TranscriptionSegmentType {
  pub text: String,
  pub start_seconds: Option<f64>,
  pub end_seconds: Option<f64>,
  pub speaker: Option<String>,
}

#[derive(async_graphql::SimpleObject, Clone)]
#[graphql(name = "TranscriptionResultType", complex)]
pub struct TranscriptionResultType {
  pub id: String,
  pub status: AiJobStatusType,
  /// Existing durable job failure; no client-specific error classification.
  pub error_message: Option<String>,
  pub title: Option<String>,
  pub summary: Option<String>,
  pub actions: Option<String>,
  pub transcription: Option<Vec<TranscriptionItemType>>,
  pub text: Option<String>,
  pub segments: Option<Vec<TranscriptionSegmentType>>,
}

#[derive(async_graphql::InputObject, Clone)]
pub struct AddContextBlobInput {
  pub context_id: String,
  pub blob_id: String,
}

#[derive(async_graphql::InputObject, Clone)]
pub struct AddContextDocInput {
  pub context_id: String,
  pub doc_id: String,
}

#[derive(async_graphql::InputObject, Clone)]
pub struct AddContextCategoryInput {
  pub context_id: String,
  pub category_id: String,
  #[graphql(name = "type")]
  pub category_type: String,
  pub docs: Option<Vec<String>>,
}

#[derive(async_graphql::InputObject, Clone)]
pub struct AddContextFileInput {
  pub context_id: String,
}

#[derive(async_graphql::InputObject, Clone)]
pub struct RemoveContextBlobInput {
  pub context_id: String,
  pub blob_id: String,
}

#[derive(async_graphql::InputObject, Clone)]
pub struct RemoveContextDocInput {
  pub context_id: String,
  pub doc_id: String,
}

#[derive(async_graphql::InputObject, Clone)]
pub struct RemoveContextCategoryInput {
  pub context_id: String,
  pub category_id: String,
  #[graphql(name = "type")]
  pub category_type: String,
}

#[derive(async_graphql::InputObject, Clone)]
pub struct RemoveContextFileInput {
  pub context_id: String,
  pub file_id: String,
}

#[derive(async_graphql::InputObject, Clone)]
pub struct ForkChatSessionInput {
  pub session_id: String,
  pub doc_id: String,
  pub workspace_id: String,
  pub latest_message_id: Option<String>,
}

pub(super) fn copilot_item_type_from_key(item_type: &str) -> myoxus_domain::entities::CopilotContextItemType {
  match item_type {
    "doc" => myoxus_domain::entities::CopilotContextItemType::Doc,
    "file" => myoxus_domain::entities::CopilotContextItemType::File,
    "blob" => myoxus_domain::entities::CopilotContextItemType::Blob,
    "category" => myoxus_domain::entities::CopilotContextItemType::Category,
    "tag" => myoxus_domain::entities::CopilotContextItemType::Tag,
    "collection" => myoxus_domain::entities::CopilotContextItemType::Collection,
    "workspace" => myoxus_domain::entities::CopilotContextItemType::Workspace,
    _ => myoxus_domain::entities::CopilotContextItemType::Unknown,
  }
}

pub(super) async fn add_copilot_context_item(
  ctx: &Context<'_>,
  context_id: &str,
  item_type: &str,
  item_ref: &str,
  metadata: serde_json::Value,
) -> Result<i64> {
  let state = ctx
    .data::<Arc<crate::state::ApiState>>()
    .map_err(|_| async_graphql::Error::new("ApiState missing"))?;
  let snapshot = ensure_authenticated_snapshot(ctx, state).await?;
  let context_uuid = uuid::Uuid::parse_str(context_id).map_err(|_| async_graphql::Error::new("invalid context id"))?;
  let context = ensure_context_owned(state, snapshot.user.id, context_uuid, None, true)
    .await?
    .ok_or_else(|| async_graphql::Error::new("context not found"))?;
  let workspace_id = context
    .workspace_id
    .ok_or_else(|| crate::graphql::utils::map_gql_error(myoxus_application::auth::AuthError::ActionForbidden))?;
  let mut doc_refs = Vec::new();
  if item_type == "doc" {
    doc_refs.push(item_ref);
  }
  if let Some(docs) = metadata.get("docs").and_then(serde_json::Value::as_array) {
    doc_refs.extend(docs.iter().filter_map(serde_json::Value::as_str));
  }
  for doc_ref in doc_refs {
    let doc_id = crate::graphql::utils::resolve_doc_id(state, workspace_id, doc_ref).await?;
    auth::assert_copilot_doc_access(state, snapshot.user.id, workspace_id, doc_id).await?;
  }

  let item = state
    .copilot()
    .add_context_item(
      context_uuid,
      copilot_item_type_from_key(item_type),
      item_ref.to_string(),
      metadata,
    )
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;
  Ok(item.created_at.timestamp_millis())
}

pub(super) async fn remove_copilot_context_item(
  ctx: &Context<'_>,
  context_id: &str,
  item_type: &str,
  item_ref: &str,
) -> Result<bool> {
  let state = ctx
    .data::<Arc<crate::state::ApiState>>()
    .map_err(|_| async_graphql::Error::new("ApiState missing"))?;
  let snapshot = ensure_authenticated_snapshot(ctx, state).await?;
  let context_uuid = uuid::Uuid::parse_str(context_id).map_err(|_| async_graphql::Error::new("invalid context id"))?;
  if ensure_context_owned(state, snapshot.user.id, context_uuid, None, false)
    .await?
    .is_none()
  {
    return Ok(false);
  }
  state
    .copilot()
    .remove_context_item(context_uuid, copilot_item_type_from_key(item_type), item_ref)
    .await
    .map_err(crate::graphql::utils::map_gql_error)
}

pub(super) async fn ensure_context_owned(
  state: &Arc<crate::state::ApiState>,
  user_id: uuid::Uuid,
  context_id: uuid::Uuid,
  requested_workspace: Option<uuid::Uuid>,
  require_exists: bool,
) -> Result<Option<myoxus_domain::entities::CopilotContext>> {
  let context = state
    .copilot()
    .get_context(context_id)
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;
  if context.as_ref().is_some_and(|context| {
    context.user_id != user_id || requested_workspace.is_some_and(|workspace| context.workspace_id != Some(workspace))
  }) {
    return Err(crate::graphql::utils::map_gql_error(
      myoxus_application::auth::AuthError::ActionForbidden,
    ));
  }
  if context.is_none() && require_exists {
    return Err(async_graphql::Error::new("context not found"));
  }
  if let Some(context) = &context {
    let workspace_id = context
      .workspace_id
      .ok_or_else(|| crate::graphql::utils::map_gql_error(myoxus_application::auth::AuthError::ActionForbidden))?;
    auth::assert_copilot_workspace_access(state, user_id, workspace_id, "copilot.context").await?;
    if let Some(session_id) = context.metadata.get("sessionId").and_then(serde_json::Value::as_str) {
      let session_id =
        uuid::Uuid::parse_str(session_id).map_err(|_| async_graphql::Error::new("invalid context session"))?;
      let session = state
        .copilot()
        .get_session(session_id)
        .await
        .map_err(crate::graphql::utils::map_gql_error)?;
      if session.workspace_id != Some(workspace_id) {
        return Err(crate::graphql::utils::map_gql_error(
          myoxus_application::auth::AuthError::ActionForbidden,
        ));
      }
      auth::assert_copilot_session_access(state, user_id, &session, "copilot.context").await?;
    }
  }
  Ok(context)
}

/// Authorize the stored context before loading any attachment/document metadata.
pub(super) async fn load_copilot_context_items(
  ctx: &Context<'_>,
  context_id: &str,
) -> Result<Vec<myoxus_domain::entities::CopilotContextItem>> {
  let (state, snapshot) = crate::graphql::utils::require_session(ctx).await?;
  let id = uuid::Uuid::parse_str(context_id).map_err(|_| async_graphql::Error::new("invalid context id"))?;
  ensure_context_owned(&state, snapshot.user.id, id, None, true).await?;
  state
    .copilot()
    .list_context_items(id)
    .await
    .map_err(crate::graphql::utils::map_gql_error)
}

/// Direct document readiness is not an embedding job. Check current access and
/// canonical materialization so an explicit readable source can terminate polling.
pub(super) async fn copilot_doc_context_status(
  state: &Arc<crate::state::ApiState>,
  user_id: uuid::Uuid,
  workspace_id: Option<uuid::Uuid>,
  doc_ref: &str,
) -> ContextEmbedStatusType {
  let result = async {
    let workspace_id = workspace_id.ok_or_else(|| async_graphql::Error::new("context workspace unavailable"))?;
    let doc_id = crate::graphql::utils::resolve_doc_id(state, workspace_id, doc_ref).await?;
    auth::assert_copilot_doc_access(state, user_id, workspace_id, doc_id).await?;
    myoxus_application::copilot::context_prompt::materialize_selected_document(
      state.doc(),
      workspace_id,
      doc_id,
      state.config.mcp.document_export_max_bytes,
    )
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;
    Ok::<_, async_graphql::Error>(())
  }
  .await;
  match result {
    Ok(()) => ContextEmbedStatusType::Finished,
    Err(_) => ContextEmbedStatusType::Failed,
  }
}

// ─── CopilotContextType sub-resolvers ────────────────────────────────────────

pub(super) fn project_copilot_context_file(
  item: &myoxus_domain::entities::CopilotContextItem,
) -> CopilotContextFileType {
  let status = context_ingestion_status(item);
  CopilotContextFileType {
    id: item.item_ref.clone(),
    blob_id: item.metadata["blobId"].as_str().unwrap_or_default().into(),
    name: item.metadata["name"].as_str().unwrap_or_default().into(),
    mime_type: item.metadata["mimeType"]
      .as_str()
      .unwrap_or("application/octet-stream")
      .into(),
    chunk_size: item.metadata["chunkSize"].as_i64().unwrap_or(0),
    created_at: item.created_at.timestamp_millis(),
    status,
    error: (status == ContextEmbedStatusType::Failed).then(|| {
      item.metadata["error"]
        .as_str()
        .unwrap_or("CONTEXT_INPUT_UNAVAILABLE")
        .to_owned()
    }),
  }
}

pub(super) fn context_ingestion_status(item: &myoxus_domain::entities::CopilotContextItem) -> ContextEmbedStatusType {
  match item.metadata["ingestStatus"].as_str() {
    Some("queued" | "running") => ContextEmbedStatusType::Processing,
    Some("finished")
      if item.metadata["text"]
        .as_str()
        .is_some_and(|text| !text.trim().is_empty()) =>
    {
      ContextEmbedStatusType::Finished
    }
    _ => ContextEmbedStatusType::Failed,
  }
}

pub(super) async fn current_context_file_status(
  state: &crate::state::ApiState,
  workspace: Option<uuid::Uuid>,
  mut item: myoxus_domain::entities::CopilotContextItem,
) -> Result<myoxus_domain::entities::CopilotContextItem> {
  let blob = if let (Some(workspace), Some(blob)) = (workspace, item.metadata["blobId"].as_str()) {
    state
      .blob()
      .get_blob_metadata(workspace, blob)
      .await
      .map_err(crate::graphql::utils::map_gql_error)?
  } else {
    None
  };
  if blob.is_none_or(|blob| {
    blob.deleted_at.is_some() || blob.status != myoxus_application::ports::blob::BlobStatus::Completed
  }) {
    item.metadata["ingestStatus"] = json!("failed");
    item.metadata["error"] = json!("CONTEXT_INPUT_UNAVAILABLE");
  }
  Ok(item)
}

#[async_graphql::Object(name = "CopilotContext")]
impl CopilotContextType {
  async fn id(&self) -> &str {
    &self.id
  }
  async fn name(&self) -> &str {
    &self.name
  }
  #[graphql(name = "workspaceId")]
  async fn workspace_id(&self) -> &Option<String> {
    &self.workspace_id
  }
  #[graphql(name = "createdAt")]
  async fn created_at(&self) -> i64 {
    self.created_at
  }

  async fn blobs(&self, ctx: &Context<'_>) -> Result<Vec<CopilotContextBlobType>> {
    let items = load_copilot_context_items(ctx, &self.id).await?;
    let (state, _) = crate::graphql::utils::require_session(ctx).await?;
    let workspace = self
      .workspace_id
      .as_deref()
      .and_then(|id| uuid::Uuid::parse_str(id).ok());
    let mut result = Vec::new();
    for item in items
      .into_iter()
      .filter(|item| item.item_type == myoxus_domain::entities::CopilotContextItemType::Blob)
    {
      let item = current_context_file_status(&state, workspace, item).await?;
      result.push(CopilotContextBlobType {
        id: item.item_ref.clone(),
        created_at: item.created_at.timestamp_millis(),
        status: Some(context_ingestion_status(&item)),
      });
    }
    Ok(result)
  }

  async fn docs(&self, ctx: &Context<'_>) -> Result<Vec<CopilotContextDocType>> {
    let items = load_context_items_by_type(ctx, &self.id, "doc").await?;
    let (state, snapshot) = crate::graphql::utils::require_session(ctx).await?;
    let workspace_id = self
      .workspace_id
      .as_deref()
      .and_then(|id| uuid::Uuid::parse_str(id).ok());
    let mut docs = Vec::with_capacity(items.len());
    for (item_ref, created_at) in items {
      let status = copilot_doc_context_status(&state, snapshot.user.id, workspace_id, &item_ref).await;
      docs.push(CopilotContextDocType {
        id: item_ref,
        created_at,
        status: Some(status),
      });
    }
    Ok(docs)
  }

  async fn files(&self, ctx: &Context<'_>) -> Result<Vec<CopilotContextFileType>> {
    let items = load_copilot_context_items(ctx, &self.id).await?;
    let (state, _) = crate::graphql::utils::require_session(ctx).await?;
    let workspace = self
      .workspace_id
      .as_deref()
      .and_then(|id| uuid::Uuid::parse_str(id).ok());
    let mut result = Vec::new();
    for item in items
      .into_iter()
      .filter(|item| item.item_type == myoxus_domain::entities::CopilotContextItemType::File)
    {
      result.push(project_copilot_context_file(
        &current_context_file_status(&state, workspace, item).await?,
      ));
    }
    Ok(result)
  }

  async fn tags(&self, ctx: &Context<'_>) -> Result<Vec<CopilotContextCategoryType>> {
    let items = load_copilot_context_items(ctx, &self.id).await?;
    Ok(
      items
        .into_iter()
        .filter(|item| item.item_type == myoxus_domain::entities::CopilotContextItemType::Tag)
        .map(|item| CopilotContextCategoryType {
          id: item.item_ref,
          created_at: item.created_at.timestamp_millis(),
          category_type: item
            .metadata
            .get("type")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("tag")
            .to_string(),
          docs: vec![],
        })
        .collect(),
    )
  }

  async fn collections(&self, ctx: &Context<'_>) -> Result<Vec<CopilotContextCategoryType>> {
    let items = load_copilot_context_items(ctx, &self.id).await?;
    Ok(
      items
        .into_iter()
        .filter(|item| item.item_type == myoxus_domain::entities::CopilotContextItemType::Collection)
        .map(|item| CopilotContextCategoryType {
          id: item.item_ref,
          created_at: item.created_at.timestamp_millis(),
          category_type: item
            .metadata
            .get("type")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("collection")
            .to_string(),
          docs: vec![],
        })
        .collect(),
    )
  }

  /// Search workspace file embeddings by semantic similarity.
  ///
  /// Query the productive index through the shared configured embedding port.
  /// Only finished, selected source identities are eligible; unavailable
  /// retrieval is an explicit error, not a successful empty search.
  #[graphql(name = "matchFiles")]
  #[tracing::instrument(skip_all, fields(context_id = %self.id))]
  async fn match_files(
    &self,
    ctx: &Context<'_>,
    content: String,
    limit: Option<i32>,
    scoped_threshold: Option<f64>,
    threshold: Option<f64>,
  ) -> Result<Vec<CopilotContextMatchedFileType>> {
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| async_graphql::Error::new("ApiState missing"))?;

    let snapshot = ensure_authenticated_snapshot(ctx, state).await?;
    let workspace_id = self
      .workspace_id
      .as_deref()
      .and_then(|id| uuid::Uuid::parse_str(id).ok())
      .ok_or_else(|| async_graphql::Error::new("no workspace_id on context"))?;
    let context_id = uuid::Uuid::parse_str(&self.id).map_err(|_| async_graphql::Error::new("invalid context id"))?;
    ensure_context_owned(state, snapshot.user.id, context_id, Some(workspace_id), true).await?;
    let selected_items = load_copilot_context_items(ctx, &self.id)
      .await?
      .into_iter()
      .filter(|item| {
        matches!(
          item.item_type,
          myoxus_domain::entities::CopilotContextItemType::File | myoxus_domain::entities::CopilotContextItemType::Blob
        ) && item.metadata["ingestStatus"] == "finished"
      })
      .collect::<Vec<_>>();
    let selected_files = selected_items
      .iter()
      .flat_map(|item| {
        let mut ids = vec![item.item_ref.clone()];
        if let Some(blob) = item.metadata["blobId"].as_str() {
          ids.push(blob.to_string());
        }
        ids
      })
      .collect::<std::collections::HashSet<_>>();

    if selected_files.is_empty() {
      return Ok(Vec::new());
    }
    let copilot_cfg = state.effective_copilot_config().await;
    let embedding_repo = state.copilot_embedding_repo().ok_or_else(retrieval_unavailable_error)?;
    if !embedding_repo
      .has_indexed_file_sources(
        workspace_id,
        &copilot_cfg.embedding.model,
        copilot_cfg.embedding.dimensions,
        &selected_files.iter().cloned().collect::<Vec<_>>(),
      )
      .await
      .map_err(|_| retrieval_unavailable_error())?
    {
      return Err(retrieval_unavailable_error());
    }
    let embedding = state
      .embed_copilot_query(&content)
      .await
      .map_err(|_| retrieval_unavailable_error())?;

    let limit = limit.unwrap_or(5).clamp(1, 100);

    tracing::debug!(
      scoped_threshold = ?scoped_threshold,
      threshold = ?threshold,
      "matchFiles: filtering with thresholds"
    );

    let rows = embedding_repo
      .similarity_search_workspace_files(
        workspace_id,
        &embedding,
        limit,
        scoped_threshold.or(threshold),
        &copilot_cfg.embedding.model,
        &selected_files.iter().cloned().collect::<Vec<_>>(),
      )
      .await
      .map_err(|e| {
        tracing::error!(error = %e, "matchFiles: pgvector query failed");
        async_graphql::Error::new(format!("embedding query error: {e}"))
      })?;

    tracing::info!(workspace_id = %workspace_id, results = rows.len(), "matchFiles: query complete");

    Ok(
      rows
        .into_iter()
        .filter_map(|row| {
          let item = selected_items
            .iter()
            .find(|item| item.item_ref == row.file_id || item.metadata["blobId"].as_str() == row.blob_id.as_deref())?;
          Some(CopilotContextMatchedFileType {
            file_id: item.item_ref.clone(),
            content: row.content,
            blob_id: row.blob_id.unwrap_or_else(|| row.file_id.clone()),
            name: item.metadata["name"].as_str().unwrap_or(&row.name).into(),
            mime_type: row.mime_type,
            chunk: row.chunk,
            // Cosine distance (0=identical, 2=opposite) — client expects raw distance
            score: row.distance,
          })
        })
        .collect(),
    )
  }

  /// Search workspace document embeddings by semantic similarity.
  ///
  /// Search the productive document index for the configured embedding model;
  /// current selection, ignored documents and live ACLs still bound results.
  #[graphql(name = "matchWorkspaceDocs")]
  #[tracing::instrument(skip_all, fields(context_id = %self.id))]
  async fn match_workspace_docs(
    &self,
    ctx: &Context<'_>,
    content: String,
    limit: Option<i32>,
    scoped_threshold: Option<f64>,
    threshold: Option<f64>,
  ) -> Result<Vec<CopilotContextMatchedDocType>> {
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| async_graphql::Error::new("ApiState missing"))?;

    let snapshot = ensure_authenticated_snapshot(ctx, state).await?;
    let workspace_uuid = self
      .workspace_id
      .as_deref()
      .and_then(|id| uuid::Uuid::parse_str(id).ok())
      .ok_or_else(|| async_graphql::Error::new("no workspace_id on context"))?;
    let context_id = uuid::Uuid::parse_str(&self.id).map_err(|_| async_graphql::Error::new("invalid context id"))?;
    ensure_context_owned(state, snapshot.user.id, context_id, Some(workspace_uuid), true).await?;
    let items = load_copilot_context_items(ctx, &self.id).await?;
    let mut scope = std::collections::HashSet::new();
    for item in &items {
      let mut refs = Vec::new();
      if item.item_type == myoxus_domain::entities::CopilotContextItemType::Doc {
        refs.push(item.item_ref.as_str());
      }
      if let Some(docs) = item.metadata.get("docs").and_then(serde_json::Value::as_array) {
        refs.extend(docs.iter().filter_map(serde_json::Value::as_str));
      }
      for id in refs {
        let id = crate::graphql::utils::resolve_doc_id(state, workspace_uuid, id).await?;
        auth::assert_copilot_doc_access(state, snapshot.user.id, workspace_uuid, id).await?;
        scope.insert(id);
      }
    }
    let ignored = state
      .copilot()
      .get_workspace_state(workspace_uuid)
      .await
      .map_err(crate::graphql::utils::map_gql_error)?
      .map(|state| state.ignored_doc_ids)
      .unwrap_or_default();

    let copilot_cfg = state.effective_copilot_config().await;
    let embedding_repo = state.copilot_embedding_repo().ok_or_else(retrieval_unavailable_error)?;
    let index = embedding_repo
      .workspace_index_status(
        workspace_uuid,
        &copilot_cfg.embedding.model,
        copilot_cfg.embedding.dimensions,
      )
      .await
      .map_err(|_| retrieval_unavailable_error())?;
    if index.embedded == 0 {
      return Err(retrieval_unavailable_error());
    }
    let embedding = state
      .embed_copilot_query(&content)
      .await
      .map_err(|_| retrieval_unavailable_error())?;

    let limit = limit.unwrap_or(5).clamp(1, 100);

    tracing::debug!(
      scoped_threshold = ?scoped_threshold,
      threshold = ?threshold,
      "matchWorkspaceDocs: filtering with thresholds"
    );

    let rows = embedding_repo
      .similarity_search_workspace_docs(
        workspace_uuid,
        &embedding,
        limit,
        if scope.is_empty() {
          threshold
        } else {
          scoped_threshold.or(threshold)
        },
        &copilot_cfg.embedding.model,
        &scope.iter().copied().collect::<Vec<_>>(),
      )
      .await
      .map_err(|e| {
        tracing::error!(error = %e, "matchWorkspaceDocs: pgvector query failed");
        async_graphql::Error::new(format!("embedding query error: {e}"))
      })?;

    tracing::info!(workspace_id = %workspace_uuid, results = rows.len(), "matchWorkspaceDocs: query complete");

    let mut allowed = Vec::with_capacity(rows.len());
    for row in rows {
      if ignored.contains(&row.doc_id) || (!scope.is_empty() && !scope.contains(&row.doc_id)) {
        continue;
      }
      if auth::can_read_copilot_doc(state, snapshot.user.id, workspace_uuid, row.doc_id).await? {
        allowed.push(row);
      }
    }
    Ok(
      allowed
        .into_iter()
        .map(|row| CopilotContextMatchedDocType {
          doc_id: row.doc_id.to_string(),
          content: row.content,
          chunk: row.chunk,
          // Cosine distance (0=identical, 2=opposite) — client expects raw distance
          score: row.distance,
        })
        .collect(),
    )
  }
}

pub(super) fn retrieval_unavailable_error() -> async_graphql::Error {
  async_graphql::Error::new("Workspace retrieval is unavailable")
    .extend_with(|_, extensions| extensions.set("code", "COPILOT_RETRIEVAL_UNAVAILABLE"))
}

/// Load context items of a given type, returns Vec<(item_ref, created_at_millis)>.
pub(super) async fn load_context_items_by_type(
  ctx: &Context<'_>,
  context_id: &str,
  item_type: &str,
) -> Result<Vec<(String, i64)>> {
  let expected_type = copilot_item_type_from_key(item_type);
  Ok(
    load_copilot_context_items(ctx, context_id)
      .await?
      .into_iter()
      .filter(|item| item.item_type == expected_type)
      .map(|item| (item.item_ref, item.created_at.timestamp_millis()))
      .collect(),
  )
}

pub(super) async fn create_copilot_context(
  ctx: &Context<'_>,
  workspace_id: String,
  session_id: String,
) -> Result<String> {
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
  let lock_key = format!("copilot:context:{session_id}");
  let acquired = state
    .distributed_lock()
    .acquire(&lock_key, 15)
    .await
    .map_err(|e| async_graphql::Error::new(e.to_string()))?;
  if !acquired {
    return Err(async_graphql::Error::new("Server is busy"));
  }

  let result = async {
    let session_context_name = format!("session-{session_id}");
    let session_uuid =
      uuid::Uuid::parse_str(&session_id).map_err(|_| async_graphql::Error::new("invalid session id"))?;
    let session = state
      .copilot()
      .get_session(session_uuid)
      .await
      .map_err(crate::graphql::utils::map_gql_error)?;
    if session.user_id != snapshot.user.id || session.workspace_id != Some(workspace_uuid) {
      return Err(async_graphql::Error::new("copilot session not found"));
    }
    auth::assert_copilot_session_access(state, snapshot.user.id, &session, "create_copilot_context").await?;
    if let Some(existing) = state
      .copilot()
      .find_context(snapshot.user.id, workspace_uuid, &session_context_name)
      .await
      .map_err(crate::graphql::utils::map_gql_error)?
    {
      return Ok(existing.id.to_string());
    }

    let metadata = json!({ "sessionId": session_id, "name": "session-context" });
    let context = state
      .copilot()
      .create_context(snapshot.user.id, Some(workspace_uuid), session_context_name, metadata)
      .await
      .map_err(crate::graphql::utils::map_gql_error)?;
    Ok(context.id.to_string())
  }
  .await;

  let _ = state.distributed_lock().release(&lock_key).await;
  result
}

pub(super) async fn add_context_category(
  ctx: &Context<'_>,
  options: AddContextCategoryInput,
) -> Result<CopilotContextCategoryType> {
  let created_at = add_copilot_context_item(
    ctx,
    &options.context_id,
    "category",
    &options.category_id,
    json!({
      "type": options.category_type,
      "docs": options.docs.unwrap_or_default(),
    }),
  )
  .await?;
  Ok(CopilotContextCategoryType {
    id: options.category_id,
    created_at,
    category_type: options.category_type,
    docs: vec![],
  })
}

pub(super) async fn add_context_file(
  ctx: &Context<'_>,
  options: AddContextFileInput,
  content: Upload,
) -> Result<CopilotContextFileType> {
  let (state, snapshot) = crate::graphql::utils::require_session(ctx).await?;
  let context_id =
    uuid::Uuid::parse_str(&options.context_id).map_err(|_| async_graphql::Error::new("invalid context id"))?;
  let ingestion = state
    .context_ingestion()
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;
  ingestion
    .authorize(context_id, Some(snapshot.user.id), true)
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;
  let upload = content
    .value(ctx)
    .map_err(|_| async_graphql::Error::new("invalid context upload"))?;
  let item = ingestion
    .upload(
      snapshot.user.id,
      context_id,
      upload.filename,
      upload.content_type,
      upload.content,
    )
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;
  Ok(project_copilot_context_file(&item))
}

pub(super) async fn submit_audio_transcription(
  ctx: &Context<'_>,
  workspace_id: String,
  blob_id: String,
  blob: Option<Upload>,
  blobs: Option<Vec<Upload>>,
) -> Result<TranscriptionResultType> {
  let state = ctx
    .data::<Arc<crate::state::ApiState>>()
    .map_err(|_| async_graphql::Error::new("ApiState missing"))?;
  let snapshot = ensure_authenticated_snapshot(ctx, state).await?;
  let workspace_uuid =
    uuid::Uuid::parse_str(&workspace_id).map_err(|_| async_graphql::Error::new("invalid workspace id"))?;
  if blob.is_some() && blobs.is_some() {
    return Err(async_graphql::Error::new("use one audio upload input"));
  }
  if blobs.as_ref().is_some_and(Vec::is_empty) {
    return Err(async_graphql::Error::new("audio upload list is empty"));
  }
  let mut uploads = Vec::new();
  for upload in blob.into_iter().chain(blobs.into_iter().flatten()) {
    let upload = upload
      .value(ctx)
      .map_err(|_| async_graphql::Error::new("invalid audio upload"))?;
    uploads.push(myoxus_application::transcription::pipeline::TranscriptionUpload {
      filename: upload.filename,
      file: upload.content,
    });
  }
  let service = state
    .transcription_service()
    .await
    .map_err(|error| async_graphql::Error::new(error.to_string()))?;
  let job = state
    .transcription_pipeline()
    .map_err(crate::graphql::utils::map_gql_error)?
    .submit(
      snapshot.user.id,
      workspace_uuid,
      &blob_id,
      uploads,
      service,
      state.transcription_job_policy(),
    )
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;
  fetch_transcription_job_for_owner(state, job.id, snapshot.user.id, Some(workspace_uuid)).await
}

pub(super) async fn retry_audio_transcription(
  ctx: &Context<'_>,
  workspace_id: String,
  job_id: String,
) -> Result<TranscriptionResultType> {
  let state = ctx
    .data::<Arc<crate::state::ApiState>>()
    .map_err(|_| async_graphql::Error::new("ApiState missing"))?;
  let snapshot = ensure_authenticated_snapshot(ctx, state).await?;
  let workspace_uuid =
    uuid::Uuid::parse_str(&workspace_id).map_err(|_| async_graphql::Error::new("invalid workspace id"))?;
  let job_uuid = uuid::Uuid::parse_str(&job_id).map_err(|_| async_graphql::Error::new("invalid job id"))?;
  let service = state
    .transcription_service()
    .await
    .map_err(|error| async_graphql::Error::new(error.to_string()))?;
  state
    .transcription_pipeline()
    .map_err(crate::graphql::utils::map_gql_error)?
    .retry(
      snapshot.user.id,
      workspace_uuid,
      job_uuid,
      service,
      state.transcription_job_policy(),
    )
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;
  fetch_transcription_job_for_owner(state, job_uuid, snapshot.user.id, Some(workspace_uuid)).await
}

pub(super) async fn fork_copilot_session(ctx: &Context<'_>, options: ForkChatSessionInput) -> Result<String> {
  let state = ctx
    .data::<Arc<crate::state::ApiState>>()
    .map_err(|_| async_graphql::Error::new("ApiState missing"))?;
  let snapshot = ensure_authenticated_snapshot(ctx, state).await?;
  let source_session =
    uuid::Uuid::parse_str(&options.session_id).map_err(|_| async_graphql::Error::new("invalid session id"))?;
  let source = state
    .copilot()
    .get_session(source_session)
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;
  auth::assert_copilot_session_access(state, snapshot.user.id, &source, "fork_copilot_session").await?;
  let workspace_id = source
    .workspace_id
    .ok_or_else(|| crate::graphql::utils::map_gql_error(myoxus_application::auth::AuthError::ActionForbidden))?;
  let requested_workspace =
    uuid::Uuid::parse_str(&options.workspace_id).map_err(|_| async_graphql::Error::new("invalid workspace id"))?;
  if requested_workspace != workspace_id {
    return Err(crate::graphql::utils::map_gql_error(
      myoxus_application::auth::AuthError::ActionForbidden,
    ));
  }
  let doc_id = crate::graphql::utils::resolve_doc_id(state, workspace_id, &options.doc_id).await?;
  auth::assert_copilot_doc_access(state, snapshot.user.id, workspace_id, doc_id).await?;
  let latest_message_id = options
    .latest_message_id
    .as_deref()
    .filter(|id| !id.trim().is_empty())
    .map(uuid::Uuid::parse_str)
    .transpose()
    .map_err(|_| async_graphql::Error::new("invalid latest message id"))?;
  let can_read_attachments = state
    .permission_service()
    .can(
      &myoxus_application::permission::WorkspaceResource {
        user_id: snapshot.user.id,
        workspace_id,
      },
      myoxus_domain::permission::WorkspaceAction::BlobsRead,
    )
    .await;
  let created = state
    .copilot()
    .fork_session(myoxus_application::copilot::ForkCopilotSession {
      user_id: snapshot.user.id,
      workspace_id,
      source_session_id: source_session,
      doc_id,
      latest_message_id,
      can_read_attachments,
    })
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;
  Ok(created.id.to_string())
}
