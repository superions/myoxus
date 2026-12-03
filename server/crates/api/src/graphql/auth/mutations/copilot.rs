// SPDX-License-Identifier: AGPL-3.0-or-later
//! Copilot session, message, export, and blob-adoption GraphQL mutation handlers.

use std::sync::Arc;

use async_graphql::{Context, ID, Result};
use bytes::Bytes;
use chrono::Utc;
use tracing::{info, instrument};
use uuid::Uuid;

use myoxus_application::auth::AuthError;
use myoxus_application::permission::{AccessController, WorkspaceResource};
use myoxus_application::ports::BlobWriteRequest;
use myoxus_application::ports::blob::BlobKey;
use myoxus_domain::entities::CopilotAttachmentRef;
use myoxus_domain::permission::WorkspaceAction;

use crate::graphql::utils::{map_gql_error, require_session, resolve_doc_id};
use crate::state::ApiState;

use super::super::{
  CopilotHistoriesType, CreateChatMessageInput, CreateChatSessionInput, DeleteSessionInput, UpdateChatSessionInput,
  assert_copilot_doc_access, assert_copilot_session_access, assert_copilot_workspace_access, map_copilot_history,
};

#[instrument(skip_all)]
pub(super) async fn create_copilot_session(ctx: &Context<'_>, options: CreateChatSessionInput) -> Result<String> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_id = Uuid::parse_str(&options.workspace_id)
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid workspace id".to_string())))?;
  assert_copilot_workspace_access(&state, snapshot.user.id, workspace_id, "create_copilot_session").await?;
  let doc_id = match options.doc_id.as_deref() {
    Some(key) => Some(resolve_doc_id(&state, workspace_id, key).await?),
    None => None,
  };
  if let Some(doc_id) = doc_id {
    assert_copilot_doc_access(&state, snapshot.user.id, workspace_id, doc_id).await?;
  }
  let session = state
    .copilot()
    .create_session(
      snapshot.user.id,
      Some(workspace_id),
      doc_id,
      None,
      None,
      serde_json::json!({
          "promptName": options.prompt_name,
          "reuseLatestChat": options.reuse_latest_chat.unwrap_or(true),
      }),
    )
    .await
    .map_err(map_gql_error)?;
  if let Some(pinned) = options.pinned {
    state
      .copilot()
      .update_session(session.id, None, Some(pinned), None, None, None)
      .await
      .map_err(map_gql_error)?;
  }
  Ok(session.id.to_string())
}

#[instrument(skip_all)]
pub(super) async fn create_copilot_session_with_history(
  ctx: &Context<'_>,
  options: CreateChatSessionInput,
) -> Result<CopilotHistoriesType> {
  let created_id = create_copilot_session(ctx, options).await?;
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "Internal error")?;
  let session_uuid =
    Uuid::parse_str(&created_id).map_err(|_| map_gql_error(AuthError::Storage("invalid session id".to_string())))?;
  let session = state.copilot().get_session(session_uuid).await.map_err(map_gql_error)?;
  let workspace_id = session
    .workspace_id
    .ok_or_else(|| map_gql_error(AuthError::Storage("workspace id missing on session".to_string())))?;
  let doc_keys = match session.doc_id {
    Some(id) => state
      .doc()
      .resolve_external_doc_ids(workspace_id, &[id])
      .await
      .map_err(map_gql_error)?,
    None => std::collections::HashMap::new(),
  };
  map_copilot_history(session, workspace_id, Vec::new(), &doc_keys)
}

#[instrument(skip_all)]
pub(super) async fn update_copilot_session(ctx: &Context<'_>, options: UpdateChatSessionInput) -> Result<String> {
  let (state, snapshot) = require_session(ctx).await?;
  let session_id = Uuid::parse_str(&options.session_id)
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid session id".to_string())))?;
  let existing = state.copilot().get_session(session_id).await.map_err(map_gql_error)?;
  assert_copilot_session_access(&state, snapshot.user.id, &existing, "update_copilot_session").await?;
  let metadata_patch = options
    .prompt_name
    .map(|value| serde_json::json!({"promptName": value}));
  let doc_id_patch = if let Some(key) = options.doc_id.as_deref() {
    let workspace_id = existing
      .workspace_id
      .ok_or_else(|| map_gql_error(AuthError::ActionForbidden))?;
    Some(Some(resolve_doc_id(&state, workspace_id, key).await?))
  } else {
    None
  };
  if let Some(Some(doc_id)) = doc_id_patch {
    let workspace_id = existing
      .workspace_id
      .ok_or_else(|| map_gql_error(AuthError::ActionForbidden))?;
    assert_copilot_doc_access(&state, snapshot.user.id, workspace_id, doc_id).await?;
  }
  state
    .copilot()
    .update_session(
      session_id,
      options.title,
      options.pinned,
      doc_id_patch,
      None,
      metadata_patch,
    )
    .await
    .map_err(map_gql_error)?;
  Ok(session_id.to_string())
}

#[instrument(skip_all)]
pub(super) async fn cleanup_copilot_session(ctx: &Context<'_>, options: DeleteSessionInput) -> Result<Vec<String>> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_id = Uuid::parse_str(&options.workspace_id)
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid workspace id".to_string())))?;
  assert_copilot_workspace_access(&state, snapshot.user.id, workspace_id, "cleanup_copilot_session").await?;

  let mut deleted = Vec::new();
  for session_id in options.session_ids {
    let session_uuid = Uuid::parse_str(&session_id)
      .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid session id".to_string())))?;
    let session = state.copilot().get_session(session_uuid).await.map_err(map_gql_error)?;
    if session.user_id != snapshot.user.id || session.workspace_id != Some(workspace_id) {
      continue;
    }
    assert_copilot_session_access(&state, snapshot.user.id, &session, "cleanup_copilot_session").await?;
    state
      .copilot()
      .delete_session(session_uuid)
      .await
      .map_err(map_gql_error)?;
    deleted.push(session_uuid.to_string());
  }
  Ok(deleted)
}

#[instrument(skip_all)]
pub(super) async fn export_copilot_message(
  ctx: &Context<'_>,
  message_id: ID,
  format: super::super::CopilotExportFormat,
) -> Result<super::super::CopilotGeneratedFileType> {
  let (state, snapshot) = require_session(ctx).await?;
  let id = Uuid::parse_str(message_id.as_str())
    .map_err(|_| map_gql_error(AuthError::InvalidInput("Invalid message ID".into())))?;
  let message = state.copilot().get_message(id).await.map_err(map_gql_error)?;
  let session = state
    .copilot()
    .get_session(message.session_id)
    .await
    .map_err(map_gql_error)?;
  assert_copilot_session_access(&state, snapshot.user.id, &session, "export_copilot_message").await?;
  let locale = state
    .auth()
    .get_user_preferences(snapshot.user.id)
    .await
    .map_err(map_gql_error)?
    .values
    .locale
    .unwrap_or_else(|| state.config.i18n.default_locale.clone());
  let format = match format {
    super::super::CopilotExportFormat::Pdf => myoxus_domain::entities::CopilotFileFormat::Pdf,
    super::super::CopilotExportFormat::Html => myoxus_domain::entities::CopilotFileFormat::Html,
  };
  let file = crate::handlers::copilot::file_service(state, snapshot.user.id)
    .export(id, format, locale)
    .await
    .map_err(map_gql_error)?;
  crate::handlers::copilot::file_descriptor(&file)
    .ok_or_else(|| async_graphql::Error::new("Export file metadata unavailable"))
}

pub(super) async fn create_copilot_message(ctx: &Context<'_>, options: CreateChatMessageInput) -> Result<String> {
  let (state, snapshot) = require_session(ctx).await?;
  let session_id = Uuid::parse_str(&options.session_id)
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid session id".to_string())))?;
  let session = state.copilot().get_session(session_id).await.map_err(map_gql_error)?;
  assert_copilot_session_access(&state, snapshot.user.id, &session, "create_copilot_message").await?;
  let attachment_refs = options
    .attachments
    .unwrap_or_default()
    .into_iter()
    .map(|key| CopilotAttachmentRef {
      id: Uuid::new_v4(),
      message_id: Uuid::nil(),
      blob_key: key,
      file_name: None,
      mime_type: None,
      size_bytes: None,
      metadata: serde_json::json!({}),
      created_at: Utc::now(),
    })
    .collect::<Vec<_>>();
  let message = state
    .copilot()
    .submit_user_message(
      snapshot.user.id,
      session_id,
      serde_json::json!({ "text": options.content.unwrap_or_default() }),
      options.params,
      attachment_refs,
      options.request_id,
    )
    .await
    .map_err(map_gql_error)?;
  Ok(message.id.to_string())
}

#[instrument(skip_all)]
pub(super) async fn adopt_copilot_blob(
  ctx: &Context<'_>,
  workspace_id: String,
  copilot_blob_key: String,
) -> Result<String> {
  let (state, snapshot) = require_session(ctx).await?;

  let workspace_uuid = Uuid::parse_str(&workspace_id)
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid workspace id".to_string())))?;

  // Permission: caller must be a workspace member with blob-write access.
  let pc = state.permission_service();
  pc.assert(
    &WorkspaceResource {
      user_id: snapshot.user.id,
      workspace_id: workspace_uuid,
    },
    WorkspaceAction::BlobsWrite,
  )
  .await
  .map_err(map_gql_error)?;

  // Validate the copilot key format: must be "{user_id}/{workspace_id}/{filename}".
  // Split into exactly 3 segments.
  let parts: Vec<&str> = copilot_blob_key.splitn(3, '/').collect();
  if parts.len() != 3 || parts[2].is_empty() {
    return Err(map_gql_error(AuthError::InvalidInput(
      "copilot_blob_key must be '{user_id}/{workspace_id}/{filename}'".to_string(),
    )));
  }
  let key_user_id = Uuid::parse_str(parts[0]).map_err(|_| {
    map_gql_error(AuthError::InvalidInput(
      "copilot_blob_key user segment is not a valid UUID".to_string(),
    ))
  })?;
  let key_workspace_id = Uuid::parse_str(parts[1]).map_err(|_| {
    map_gql_error(AuthError::InvalidInput(
      "copilot_blob_key workspace segment is not a valid UUID".to_string(),
    ))
  })?;
  let filename = parts[2];

  // Ownership: the user_id in the key must match the authenticated caller.
  if key_user_id != snapshot.user.id {
    return Err(map_gql_error(AuthError::ActionForbidden));
  }
  // Sanity: the workspace in the key must match the mutation parameter.
  if key_workspace_id != workspace_uuid {
    return Err(map_gql_error(AuthError::InvalidInput(
      "copilot_blob_key workspace does not match workspace_id".to_string(),
    )));
  }

  // Read blob bytes from copilot storage area.
  let blob_data = state
    .storage()
    .read_blob(&copilot_blob_key)
    .await
    .map_err(|e| map_gql_error(AuthError::Storage(format!("copilot blob not found: {e}"))))?;

  let content_type = blob_data
    .content_type
    .clone()
    .unwrap_or_else(|| "application/octet-stream".to_string());
  let body_bytes: Bytes = blob_data.data;
  let size = body_bytes.len() as u64;

  // Derive a stable, workspace-scoped key from the original filename.
  // We generate a fresh UUID so the new key is unique even if the copilot
  // blob is adopted multiple times (e.g. by different workspace members).
  let ext = std::path::Path::new(filename)
    .extension()
    .and_then(|e| e.to_str())
    .unwrap_or("");
  let new_key_str = if ext.is_empty() {
    Uuid::new_v4().to_string()
  } else {
    format!("{}.{ext}", Uuid::new_v4())
  };
  let new_key = BlobKey::parse(&new_key_str)
    .map_err(|e| map_gql_error(AuthError::InvalidInput(format!("derived blob key invalid: {e}"))))?;

  // Write to workspace storage, create metadata, mark completed.
  state
    .blob()
    .initialize_upload(workspace_uuid, new_key.as_str(), size, &content_type)
    .await
    .map_err(map_gql_error)?;

  let storage_key = format!("{workspace_uuid}/{}", new_key.as_str());
  state
    .storage()
    .write_blob(BlobWriteRequest {
      key: storage_key,
      content_type: Some(content_type),
      body: body_bytes,
    })
    .await
    .map_err(|e| map_gql_error(AuthError::Storage(e.to_string())))?;

  state
    .blob()
    .complete_upload(workspace_uuid, new_key.as_str())
    .await
    .map_err(map_gql_error)?;

  info!(
      user_id = %snapshot.user.id,
      workspace_id = %workspace_uuid,
      copilot_key = %copilot_blob_key,
      new_key = %new_key.as_str(),
      size_bytes = size,
      "adopted copilot blob into workspace blob store"
  );

  Ok(new_key.as_str().to_string())
}
