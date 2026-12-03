// SPDX-License-Identifier: AGPL-3.0-or-later
//! Workspace blob upload, attachment, deletion, and garbage-collection GraphQL mutation handlers.

use async_graphql::{Context, Result, Upload};
use bytes::Bytes;
use chrono::Utc;
use tracing::{info, instrument, warn};
use uuid::Uuid;

use myoxus_application::auth::AuthError;
use myoxus_application::permission::{AccessController, DocResource, WorkspaceResource};
use myoxus_application::ports::BlobWriteRequest;
use myoxus_application::ports::blob::{BlobKey, BlobStatus};
use myoxus_domain::permission::{DocAction, WorkspaceAction};

use crate::graphql::utils::{map_gql_error, require_session};

use super::super::{BlobUploadInitType, BlobUploadMethodType, BlobUploadPartInputType, BlobUploadedPartType};
use super::helpers::enforce_mime_policy_gql;

#[instrument(skip_all)]
pub(super) async fn set_blob(ctx: &Context<'_>, workspace_id: String, blob: Upload) -> Result<String> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_uuid = Uuid::parse_str(&workspace_id)
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid workspace id".to_string())))?;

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

  let upload = blob
    .value(ctx)
    .map_err(|e| map_gql_error(AuthError::InvalidInput(e.to_string())))?;
  let file_name = upload.filename.clone();
  let normalized_key =
    BlobKey::parse(&file_name).map_err(|e| map_gql_error(AuthError::InvalidInput(format!("invalid blob key: {e}"))))?;
  let content_type = upload
    .content_type
    .clone()
    .unwrap_or_else(|| "application/octet-stream".to_string());

  use std::io::Read;
  let mut buffer = Vec::new();
  let mut reader = upload.content;
  reader
    .read_to_end(&mut buffer)
    .map_err(|e| map_gql_error(AuthError::Storage(format!("failed to read uploaded blob: {e}"))))?;
  if buffer.len() as u64 > state.config.storage.max_upload_bytes() {
    return Err(map_gql_error(AuthError::InvalidInput(
      "blob exceeds configured max upload size".to_string(),
    )));
  }

  // MIME policy enforcement — check before storing.
  enforce_mime_policy_gql(&state, &buffer, &file_name, &content_type).await?;

  state
    .blob()
    .initialize_upload(
      workspace_uuid,
      normalized_key.as_str(),
      buffer.len() as u64,
      &content_type,
    )
    .await
    .map_err(map_gql_error)?;

  let storage_key = format!("{workspace_uuid}/{}", normalized_key.as_str());
  state
    .storage()
    .write_blob(BlobWriteRequest {
      key: storage_key,
      content_type: Some(content_type),
      body: Bytes::from(buffer),
    })
    .await
    .map_err(|e| map_gql_error(AuthError::Storage(e.to_string())))?;

  state
    .blob()
    .complete_upload(workspace_uuid, normalized_key.as_str())
    .await
    .map_err(map_gql_error)?;
  info!(
      user_id = %snapshot.user.id,
      workspace_id = %workspace_uuid,
      key = %normalized_key.as_str(),
      "uploaded blob via graphql single-part path"
  );
  Ok(normalized_key.as_str().to_string())
}

#[instrument(skip_all)]
pub(super) async fn upload_comment_attachment(
  ctx: &Context<'_>,
  workspace_id: String,
  doc_id: String,
  attachment: Upload,
) -> Result<String> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_uuid = Uuid::parse_str(&workspace_id)
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid workspace id".to_string())))?;
  let doc_uuid = crate::graphql::utils::resolve_doc_id(&state, workspace_uuid, &doc_id).await?;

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
  pc.assert(
    &DocResource {
      user_id: snapshot.user.id,
      workspace_id: workspace_uuid,
      doc_id: doc_uuid,
    },
    DocAction::CommentsCreate,
  )
  .await
  .map_err(map_gql_error)?;

  let doc_meta = state.doc().get_metadata(doc_uuid).await.map_err(map_gql_error)?;
  let Some(doc_meta) = doc_meta else {
    return Err(map_gql_error(AuthError::InvalidInput("document not found".to_string())));
  };
  if doc_meta.workspace_id != Some(workspace_uuid) {
    return Err(map_gql_error(AuthError::ActionForbidden));
  }

  let upload = attachment
    .value(ctx)
    .map_err(|e| map_gql_error(AuthError::InvalidInput(e.to_string())))?;
  let file_name = upload.filename.clone();
  let safe_name = file_name.replace(['/', '\\'], "_");
  let key = format!("comment-attachments/{}/{}-{}", doc_uuid, Uuid::new_v4(), safe_name);
  let normalized_key =
    BlobKey::parse(&key).map_err(|e| map_gql_error(AuthError::InvalidInput(format!("invalid attachment key: {e}"))))?;
  let content_type = upload
    .content_type
    .clone()
    .unwrap_or_else(|| "application/octet-stream".to_string());

  use std::io::Read;
  let mut buffer = Vec::new();
  let mut reader = upload.content;
  reader
    .read_to_end(&mut buffer)
    .map_err(|e| map_gql_error(AuthError::Storage(format!("failed to read attachment: {e}"))))?;
  if buffer.len() as u64 > state.config.storage.max_upload_bytes() {
    return Err(map_gql_error(AuthError::InvalidInput(
      "attachment exceeds configured max upload size".to_string(),
    )));
  }
  let attachment_size = buffer.len() as u64;

  // MIME policy enforcement — check before storing.
  enforce_mime_policy_gql(&state, &buffer, &file_name, &content_type).await?;

  state
    .blob()
    .initialize_upload(workspace_uuid, normalized_key.as_str(), attachment_size, &content_type)
    .await
    .map_err(map_gql_error)?;
  state
    .storage()
    .write_blob(BlobWriteRequest {
      key: format!("{workspace_uuid}/{}", normalized_key.as_str()),
      content_type: Some(content_type.clone()),
      body: Bytes::from(buffer),
    })
    .await
    .map_err(|e| map_gql_error(AuthError::Storage(e.to_string())))?;
  state
    .blob()
    .complete_upload(workspace_uuid, normalized_key.as_str())
    .await
    .map_err(map_gql_error)?;
  state
    .blob()
    .bind_comment_attachment(
      workspace_uuid,
      doc_uuid,
      normalized_key.as_str(),
      &content_type,
      attachment_size,
      snapshot.user.id,
    )
    .await
    .map_err(map_gql_error)?;

  info!(
      user_id = %snapshot.user.id,
      workspace_id = %workspace_uuid,
      doc_id = %doc_uuid,
      key = %normalized_key.as_str(),
      "uploaded and bound comment attachment"
  );
  Ok(normalized_key.as_str().to_string())
}

#[instrument(skip_all)]
pub(super) async fn create_blob_upload(
  ctx: &Context<'_>,
  workspace_id: String,
  key: String,
  size: i32,
  mime: String,
) -> Result<BlobUploadInitType> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_uuid = Uuid::parse_str(&workspace_id)
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid workspace id".to_string())))?;
  let normalized_key =
    BlobKey::parse(&key).map_err(|e| map_gql_error(AuthError::InvalidInput(format!("invalid blob key: {e}"))))?;
  let normalized_mime = if mime.trim().is_empty() {
    "application/octet-stream".to_string()
  } else {
    mime.trim().to_string()
  };

  if size < 0 {
    return Err(map_gql_error(AuthError::InvalidInput(
      "blob size must be >= 0".to_string(),
    )));
  }
  let size_u64 = size as u64;
  if size_u64 > state.config.storage.max_upload_bytes() {
    return Err(map_gql_error(AuthError::InvalidInput(
      "blob exceeds configured max upload size".to_string(),
    )));
  }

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

  if let Some(existing) = state
    .blob()
    .get_blob_metadata(workspace_uuid, normalized_key.as_str())
    .await
    .map_err(map_gql_error)?
  {
    if existing.size != size_u64 {
      return Err(map_gql_error(AuthError::InvalidInput("Blob size mismatch".to_string())));
    }
    if existing.mime != normalized_mime {
      return Err(map_gql_error(AuthError::InvalidInput("Blob mime mismatch".to_string())));
    }
    if existing.status == BlobStatus::Completed {
      info!(
          user_id = %snapshot.user.id,
          workspace_id = %workspace_uuid,
          key = %normalized_key.as_str(),
          "blob already uploaded"
      );
      return Ok(BlobUploadInitType {
        method: BlobUploadMethodType::Graphql,
        blob_key: normalized_key.as_str().to_string(),
        already_uploaded: Some(true),
        upload_url: None,
        headers: None,
        expires_at: None,
        upload_id: None,
        part_size: None,
        uploaded_parts: None,
      });
    }
  }

  if size_u64 >= state.config.storage.multipart_threshold_bytes() {
    let part_size_bytes = state.config.storage.multipart_part_size_bytes.max(1);
    let part_size_i32 = part_size_bytes.min(i32::MAX as u64) as i32;
    let total_parts = size_u64.div_ceil(part_size_bytes);
    if total_parts > state.config.storage.multipart_max_parts as u64 {
      return Err(map_gql_error(AuthError::InvalidInput(
        "multipart upload exceeds configured maximum number of parts".to_string(),
      )));
    }
    let (upload_id, uploaded_parts) = state
      .blob()
      .prepare_multipart_upload(workspace_uuid, normalized_key.as_str(), size_u64, &normalized_mime)
      .await
      .map_err(map_gql_error)?;
    let uploaded_parts = uploaded_parts
      .into_iter()
      .map(|part| BlobUploadedPartType {
        part_number: part.part_number,
        etag: part.etag,
      })
      .collect::<Vec<_>>();
    info!(
        user_id = %snapshot.user.id,
        workspace_id = %workspace_uuid,
        key = %normalized_key.as_str(),
        upload_id,
        part_size = part_size_i32,
        "created multipart blob upload session"
    );
    return Ok(BlobUploadInitType {
      method: BlobUploadMethodType::Multipart,
      blob_key: normalized_key.as_str().to_string(),
      already_uploaded: Some(false),
      upload_url: None,
      headers: None,
      expires_at: Some(Utc::now() + chrono::Duration::seconds(state.config.storage.signed_url_ttl_seconds as i64)),
      upload_id: Some(upload_id),
      part_size: Some(part_size_i32),
      uploaded_parts: Some(uploaded_parts),
    });
  }

  state
    .blob()
    .initialize_upload(workspace_uuid, normalized_key.as_str(), size_u64, &normalized_mime)
    .await
    .map_err(map_gql_error)?;
  info!(
      user_id = %snapshot.user.id,
      workspace_id = %workspace_uuid,
      key = %normalized_key.as_str(),
      size = size_u64,
      mime = %normalized_mime,
      "created blob upload session"
  );
  Ok(BlobUploadInitType {
    method: BlobUploadMethodType::Graphql,
    blob_key: normalized_key.as_str().to_string(),
    already_uploaded: Some(false),
    upload_url: None,
    headers: None,
    expires_at: None,
    upload_id: None,
    part_size: None,
    uploaded_parts: Some(Vec::new()),
  })
}

#[instrument(skip_all)]
pub(super) async fn complete_blob_upload(
  ctx: &Context<'_>,
  workspace_id: String,
  key: String,
  upload_id: Option<String>,
  parts: Option<Vec<BlobUploadPartInputType>>,
) -> Result<String> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_uuid = Uuid::parse_str(&workspace_id)
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid workspace id".to_string())))?;
  let normalized_key =
    BlobKey::parse(&key).map_err(|e| map_gql_error(AuthError::InvalidInput(format!("invalid blob key: {e}"))))?;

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

  let metadata = state
    .blob()
    .get_blob_metadata(workspace_uuid, normalized_key.as_str())
    .await
    .map_err(map_gql_error)?
    .ok_or_else(|| map_gql_error(AuthError::InvalidInput("blob upload session not found".to_string())))?;
  if metadata.status == BlobStatus::Completed {
    return Ok(normalized_key.as_str().to_string());
  }
  let active_upload_id = metadata.upload_id.ok_or_else(|| {
    map_gql_error(AuthError::InvalidInput(
      "multipart upload is not initialized".to_string(),
    ))
  })?;
  if let Some(ref provided_upload_id) = upload_id
    && provided_upload_id != &active_upload_id
  {
    return Err(map_gql_error(AuthError::InvalidInput("upload id mismatch".to_string())));
  }

  let mut persisted_parts = state
    .blob()
    .list_multipart_parts(workspace_uuid, normalized_key.as_str(), &active_upload_id)
    .await
    .map_err(map_gql_error)?;
  persisted_parts.sort_by_key(|p| p.part_number);
  let selected_parts = if let Some(provided_parts) = parts {
    if provided_parts.is_empty() {
      return Err(map_gql_error(AuthError::InvalidInput(
        "multipart upload parts must not be empty".to_string(),
      )));
    }
    let mut normalized = provided_parts
      .into_iter()
      .map(|p| (p.part_number, p.etag))
      .collect::<Vec<_>>();
    normalized.sort_by_key(|(part_number, _)| *part_number);
    for (index, (part_number, _)) in normalized.iter().enumerate() {
      let expected = (index as i32) + 1;
      if *part_number != expected {
        return Err(map_gql_error(AuthError::InvalidInput(
          "multipart parts must be contiguous and sorted".to_string(),
        )));
      }
    }
    for (part_number, etag) in &normalized {
      let Some(found) = persisted_parts.iter().find(|p| p.part_number == *part_number) else {
        return Err(map_gql_error(AuthError::InvalidInput(format!(
          "missing uploaded part {}",
          part_number
        ))));
      };
      if found.etag != *etag {
        return Err(map_gql_error(AuthError::InvalidInput(format!(
          "etag mismatch for part {}",
          part_number
        ))));
      }
    }
    normalized
  } else {
    if persisted_parts.is_empty() {
      return Err(map_gql_error(AuthError::InvalidInput(
        "no uploaded parts found".to_string(),
      )));
    }
    for (index, part) in persisted_parts.iter().enumerate() {
      let expected = (index as i32) + 1;
      if part.part_number != expected {
        return Err(map_gql_error(AuthError::InvalidInput(
          "multipart parts must be contiguous and sorted".to_string(),
        )));
      }
    }
    persisted_parts
      .into_iter()
      .map(|p| (p.part_number, p.etag))
      .collect::<Vec<_>>()
  };

  let mut merged = Vec::new();
  for (part_number, _) in &selected_parts {
    let part_storage_key = format!("{workspace_uuid}/multipart/{}/{:05}", active_upload_id, part_number);
    let part = state
      .storage()
      .read_blob(&part_storage_key)
      .await
      .map_err(|e| map_gql_error(AuthError::Storage(e.to_string())))?;
    merged.extend_from_slice(&part.data);
  }

  // MIME policy enforcement on the assembled blob — check before final write.
  enforce_mime_policy_gql(&state, &merged, normalized_key.as_str(), &metadata.mime).await?;

  let final_storage_key = format!("{workspace_uuid}/{}", normalized_key.as_str());
  state
    .storage()
    .write_blob(BlobWriteRequest {
      key: final_storage_key,
      content_type: Some(metadata.mime.clone()),
      body: Bytes::from(merged),
    })
    .await
    .map_err(|e| map_gql_error(AuthError::Storage(e.to_string())))?;
  state
    .blob()
    .complete_upload(workspace_uuid, normalized_key.as_str())
    .await
    .map_err(map_gql_error)?;
  state
    .blob()
    .clear_multipart_parts(workspace_uuid, normalized_key.as_str(), &active_upload_id)
    .await
    .map_err(map_gql_error)?;
  for (part_number, _) in &selected_parts {
    let part_storage_key = format!("{workspace_uuid}/multipart/{}/{:05}", active_upload_id, part_number);
    if let Err(e) = state.storage().delete_blob(&part_storage_key).await {
      warn!(workspace_id = %workspace_uuid, blob_key = %part_storage_key, error = %e, "blob part cleanup failed — orphan may remain");
    }
  }
  info!(
      user_id = %snapshot.user.id,
      workspace_id = %workspace_uuid,
      key = %normalized_key.as_str(),
      upload_id = %active_upload_id,
      parts = selected_parts.len(),
      "completed multipart blob upload"
  );
  Ok(normalized_key.as_str().to_string())
}

#[instrument(skip_all)]
pub(super) async fn abort_blob_upload(
  ctx: &Context<'_>,
  workspace_id: String,
  key: String,
  upload_id: String,
) -> Result<bool> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_uuid = Uuid::parse_str(&workspace_id)
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid workspace id".to_string())))?;
  let normalized_key =
    BlobKey::parse(&key).map_err(|e| map_gql_error(AuthError::InvalidInput(format!("invalid blob key: {e}"))))?;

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

  let metadata = state
    .blob()
    .get_blob_metadata(workspace_uuid, normalized_key.as_str())
    .await
    .map_err(map_gql_error)?
    .ok_or_else(|| map_gql_error(AuthError::InvalidInput("blob upload session not found".to_string())))?;
  if metadata.upload_id.as_deref() != Some(upload_id.as_str()) {
    return Err(map_gql_error(AuthError::InvalidInput("upload id mismatch".to_string())));
  }

  let parts = state
    .blob()
    .list_multipart_parts(workspace_uuid, normalized_key.as_str(), &upload_id)
    .await
    .map_err(map_gql_error)?;
  for part in &parts {
    let part_storage_key = format!("{workspace_uuid}/multipart/{}/{:05}", upload_id, part.part_number);
    if let Err(e) = state.storage().delete_blob(&part_storage_key).await {
      warn!(workspace_id = %workspace_uuid, blob_key = %part_storage_key, error = %e, "blob part cleanup on abort failed — orphan may remain");
    }
  }
  state
    .blob()
    .clear_multipart_parts(workspace_uuid, normalized_key.as_str(), &upload_id)
    .await
    .map_err(map_gql_error)?;
  state
    .blob()
    .set_upload_status(workspace_uuid, normalized_key.as_str(), BlobStatus::Failed)
    .await
    .map_err(map_gql_error)?;
  info!(
      user_id = %snapshot.user.id,
      workspace_id = %workspace_uuid,
      key = %normalized_key.as_str(),
      upload_id = %upload_id,
      "aborted multipart blob upload"
  );
  Ok(true)
}

#[instrument(skip_all)]
pub(super) async fn delete_blob(
  ctx: &Context<'_>,
  workspace_id: String,
  hash: Option<String>,
  key: Option<String>,
  permanently: Option<bool>,
  only_if_unused: Option<bool>,
) -> Result<bool> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_uuid = Uuid::parse_str(&workspace_id)
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid workspace id".to_string())))?;
  let blob_key = key.or(hash).unwrap_or_default();
  if blob_key.trim().is_empty() {
    return Ok(false);
  }

  state
    .permission_service()
    .assert(
      &WorkspaceResource {
        user_id: snapshot.user.id,
        workspace_id: workspace_uuid,
      },
      WorkspaceAction::BlobsWrite,
    )
    .await
    .map_err(map_gql_error)?;

  if only_if_unused == Some(true) && permanently != Some(true) {
    return Err(map_gql_error(AuthError::InvalidInput(
      "unused guard requires permanent removal".into(),
    )));
  }
  if permanently.unwrap_or(false) {
    let _ = state
      .blob()
      .delete_content(workspace_uuid, &blob_key, only_if_unused.unwrap_or(false))
      .await
      .map_err(map_gql_error)?;
  } else {
    let _ = state
      .blob()
      .soft_delete_blob(workspace_uuid, &blob_key, Utc::now())
      .await
      .map_err(map_gql_error)?;
  }
  Ok(true)
}

#[instrument(skip_all)]
pub(super) async fn release_deleted_blobs(ctx: &Context<'_>, workspace_id: String) -> Result<bool> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_uuid = Uuid::parse_str(&workspace_id)
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid workspace id".to_string())))?;
  state
    .permission_service()
    .assert(
      &WorkspaceResource {
        user_id: snapshot.user.id,
        workspace_id: workspace_uuid,
      },
      WorkspaceAction::BlobsWrite,
    )
    .await
    .map_err(map_gql_error)?;
  let _ = state
    .blob()
    .release_deleted_blobs_in_workspace(workspace_uuid, Utc::now(), 5000)
    .await
    .map_err(map_gql_error)?;
  Ok(true)
}
