// SPDX-License-Identifier: AGPL-3.0-or-later
//! MCP blob listing, upload, read, delete, and MIME-policy enforcement handlers.

use base64::Engine;
use bytes::Bytes;
use chrono::Utc;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tracing::warn;
use uuid::Uuid;

use myoxus_application::mcp::McpMimePolicyFallback;
use myoxus_application::mime_policy::{MimePolicyDecision, detect_mime, evaluate_policy};
use myoxus_application::ports::blob::{BlobMetadata, BlobStatus};
use myoxus_application::ports::blob_service::BlobService;
use myoxus_domain::permission::WorkspaceAction;

use crate::auth::McpAuthContext;

use super::shared::{
  assert_workspace_permission, begin_optional_mcp_idempotency_with_payload, check_workspace_membership,
  finish_or_abort_mcp_write, mcp_json_response, optional_mcp_write, parse_optional_i64, parse_uuid, required_string,
};
use super::{DOCUMENT_ASSET_PREFIX, MCP_BLOB_READ_MAX_BYTES, McpToolState, McpUploadPolicy};

pub(super) async fn blob_list(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  if !auth.has_scope("read:docs") {
    return Err((-32003, "Scope 'read:docs' required".to_string()));
  }

  let workspace_id = parse_uuid(params, "workspace_id")?;
  let limit = parse_optional_i64(params, "limit")?.unwrap_or(50).clamp(1, 200);
  let offset = parse_optional_i64(params, "offset")?.unwrap_or(0).max(0);
  let include_deleted = params.get("include_deleted").and_then(Value::as_bool).unwrap_or(false);

  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::BlobsList).await?;
  let blob_service = blob_service(state)?;
  let blobs = blob_service
    .list_workspace_blobs(workspace_id, limit, offset, include_deleted)
    .await
    .map_err(|e| (-32002, format!("Failed to list blobs: {e}")))?;
  let items = blobs.iter().map(blob_metadata_json).collect::<Vec<_>>();

  Ok(json!({
    "content": [{"type": "text", "text": serde_json::to_string_pretty(&json!({
      "workspaceId": workspace_id.to_string(),
      "limit": limit,
      "offset": offset,
      "includeDeleted": include_deleted,
      "blobs": items,
    })).unwrap_or_default()}]
  }))
}

pub(super) async fn blob_get_metadata(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  if !auth.has_scope("read:docs") {
    return Err((-32003, "Scope 'read:docs' required".to_string()));
  }

  let workspace_id = parse_uuid(params, "workspace_id")?;
  let key = required_string(params, "key")?;
  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::BlobsRead).await?;
  let blob = load_blob_metadata(state, workspace_id, &key).await?;

  Ok(json!({
    "content": [{"type": "text", "text": serde_json::to_string_pretty(&json!({
      "workspaceId": workspace_id.to_string(),
      "blob": blob_metadata_json(&blob),
    })).unwrap_or_default()}]
  }))
}

pub(super) async fn blob_read(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  if !auth.has_scope("read:docs") {
    return Err((-32003, "Scope 'read:docs' required".to_string()));
  }

  let workspace_id = parse_uuid(params, "workspace_id")?;
  let key = required_string(params, "key")?;
  let max_bytes = parse_optional_i64(params, "max_bytes")?
    .unwrap_or(1024 * 1024)
    .clamp(1, MCP_BLOB_READ_MAX_BYTES as i64) as u64;
  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::BlobsRead).await?;
  let blob = load_blob_metadata(state, workspace_id, &key).await?;
  if blob.status != BlobStatus::Completed {
    return Err((-32004, "Blob upload is not completed".to_string()));
  }
  if blob.size > max_bytes {
    return Err((
      -32602,
      format!("Blob is {} bytes, exceeding max_bytes {max_bytes}", blob.size),
    ));
  }

  let response = blob_service(state)?
    .get_blob(workspace_id, &key)
    .await
    .map_err(|e| (-32002, format!("Failed to read blob: {e}")))?;
  if response.content_length > max_bytes || response.data.len() as u64 > max_bytes {
    return Err((
      -32602,
      format!("Blob read exceeded max_bytes {max_bytes} after storage retrieval"),
    ));
  }
  let data_base64 = base64::engine::general_purpose::STANDARD.encode(&response.data);

  Ok(json!({
    "content": [{"type": "text", "text": serde_json::to_string_pretty(&json!({
      "workspaceId": workspace_id.to_string(),
      "blob": blob_metadata_json(&blob),
      "encoding": "base64",
      "dataBase64": data_base64,
    })).unwrap_or_default()}]
  }))
}

pub(super) async fn blob_upload(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  if !auth.has_scope("write:docs") {
    return Err((-32003, "Scope 'write:docs' required".to_string()));
  }

  let workspace_id = parse_uuid(params, "workspace_id")?;
  let key = required_string(params, "key")?;
  let mime = required_string(params, "mime")?;
  let data_base64 = required_string(params, "dataBase64")?;
  let upload_policy = upload_policy(state)?;
  let max_encoded_len = max_standard_base64_len(upload_policy.max_upload_bytes);
  if data_base64.len() as u64 > max_encoded_len {
    return Err((
      -32602,
      format!(
        "Blob upload base64 payload exceeds configured max upload size {}",
        upload_policy.max_upload_bytes
      ),
    ));
  }
  let bytes = base64::engine::general_purpose::STANDARD
    .decode(data_base64.as_bytes())
    .map_err(|_| (-32602, "dataBase64 must be valid standard base64".to_string()))?;
  if bytes.is_empty() {
    return Err((-32602, "dataBase64 must not decode to an empty blob".to_string()));
  }
  if bytes.len() as u64 > upload_policy.max_upload_bytes {
    return Err((
      -32602,
      format!(
        "Blob upload is {} bytes, exceeding configured max upload size {}",
        bytes.len(),
        upload_policy.max_upload_bytes
      ),
    ));
  }

  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::BlobsWrite).await?;
  let checksum = sha256_hex(&bytes);
  let semantic_payload = json!({
    "workspaceId": workspace_id,
    "key": key,
    "mime": mime,
    "contentSha256": checksum,
  });
  let guard =
    match begin_optional_mcp_idempotency_with_payload("blob_upload", params, Some(&semantic_payload), auth, state)
      .await?
    {
      Ok(guard) => guard,
      Err(response) => return Ok(response),
    };
  let result = async {
    enforce_mcp_mime_policy(state, &bytes, &key, &mime).await?;
    let blob = blob_service(state)?
      .upload_single_part_blob(
        workspace_id,
        &key,
        Bytes::from(bytes),
        &mime,
        Some(mime.clone()),
        Some(&checksum),
      )
      .await
      .map_err(|e| (-32002, format!("Failed to upload blob: {e}")))?;

    Ok(json!({
      "content": [{"type": "text", "text": serde_json::to_string_pretty(&json!({
        "workspaceId": workspace_id.to_string(),
        "blob": blob_metadata_json(&blob),
      })).unwrap_or_default()}]
    }))
  }
  .await;
  finish_or_abort_mcp_write(guard, state, auth, result).await
}

pub(super) async fn document_asset_upload_prepare(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  if !auth.has_scope("write:docs") {
    return Err((-32003, "Scope 'write:docs' required".to_string()));
  }
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let filename = required_string(params, "filename")?;
  if filename.chars().count() > 255 || filename.chars().any(char::is_control) {
    return Err((
      -32602,
      "filename must contain at most 255 non-control characters".to_string(),
    ));
  }
  let mime = required_string(params, "mime")?;
  let mime = mime
    .parse::<mime::Mime>()
    .map_err(|_| (-32602, "mime must be a valid MIME type".to_string()))?
    .to_string();
  let byte_size = params
    .get("byte_size")
    .and_then(Value::as_u64)
    .filter(|size| *size > 0)
    .ok_or_else(|| (-32602, "byte_size must be a positive integer".to_string()))?;
  let sha256 = required_string(params, "sha256")?.to_ascii_lowercase();
  if sha256.len() != 64 || !sha256.bytes().all(|byte| byte.is_ascii_hexdigit()) {
    return Err((-32602, "sha256 must be exactly 64 hexadecimal characters".to_string()));
  }
  let upload_policy = upload_policy(state)?;
  if byte_size > upload_policy.max_upload_bytes {
    return Err((
      -32602,
      format!(
        "Asset is {byte_size} bytes, exceeding configured max upload size {}",
        upload_policy.max_upload_bytes
      ),
    ));
  }

  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::BlobsWrite).await?;
  enforce_mcp_mime_policy(state, &[], &filename, &mime).await?;
  let asset_ref = format!("{DOCUMENT_ASSET_PREFIX}{sha256}");
  let service = blob_service(state)?;
  let existing = service
    .get_blob_metadata(workspace_id, &asset_ref)
    .await
    .map_err(|_| (-32002, "Failed to load asset upload metadata".to_string()))?;
  let metadata = match existing {
    Some(existing) => {
      if existing.size != byte_size || existing.mime != mime || existing.checksum.as_deref() != Some(sha256.as_str()) {
        return Err((
          -32009,
          "MIX_MCP_DOCUMENT_ASSET_CONFLICT: asset metadata does not match the content hash".to_string(),
        ));
      }
      existing
    }
    None => service
      .initialize_upload_with_metadata(workspace_id, &asset_ref, byte_size, &mime, Some(&sha256))
      .await
      .map_err(|_| (-32002, "Failed to initialize asset upload metadata".to_string()))?,
  };
  let already_uploaded = metadata.status == BlobStatus::Completed;
  let upload_url = if already_uploaded {
    None
  } else {
    Some(
      service
        .create_signed_upload_url(
          "/api/storage/upload",
          workspace_id,
          &asset_ref,
          upload_policy.signed_url_ttl_seconds,
        )
        .map_err(|_| (-32002, "Failed to create signed asset upload URL".to_string()))?,
    )
  };
  Ok(mcp_json_response(json!({
    "workspaceId": workspace_id,
    "assetRef": asset_ref,
    "uploadUrl": upload_url,
    "alreadyUploaded": already_uploaded,
  })))
}

pub(super) async fn require_completed_image_asset(
  state: &McpToolState,
  workspace_id: Uuid,
  asset_ref: &str,
) -> Result<BlobMetadata, (i32, String)> {
  let hash = asset_ref
    .strip_prefix(DOCUMENT_ASSET_PREFIX)
    .filter(|hash| {
      hash.len() == 64
        && hash
          .bytes()
          .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    })
    .ok_or_else(|| {
      (
        -32602,
        "asset_ref must be a server-issued document asset reference".to_string(),
      )
    })?;
  let metadata = blob_service(state)?
    .get_blob_metadata(workspace_id, asset_ref)
    .await
    .map_err(|_| (-32002, "Failed to load document asset metadata".to_string()))?
    .ok_or_else(|| (-32004, "MIX_MCP_DOCUMENT_ASSET_NOT_FOUND".to_string()))?;
  if metadata.status != BlobStatus::Completed {
    return Err((-32009, "MIX_MCP_DOCUMENT_ASSET_PENDING".to_string()));
  }
  if !metadata.mime.starts_with("image/") {
    return Err((-32602, "MIX_MCP_DOCUMENT_ASSET_NOT_IMAGE".to_string()));
  }
  if !metadata
    .checksum
    .as_deref()
    .is_some_and(|checksum| checksum.eq_ignore_ascii_case(hash))
  {
    return Err((-32009, "MIX_MCP_DOCUMENT_ASSET_HASH_MISMATCH".to_string()));
  }
  Ok(metadata)
}

pub(super) async fn blob_delete(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  if !auth.has_scope("write:docs") {
    return Err((-32003, "Scope 'write:docs' required".to_string()));
  }

  let workspace_id = parse_uuid(params, "workspace_id")?;
  let key = required_string(params, "key")?;
  let permanently = params.get("permanently").and_then(Value::as_bool).unwrap_or(false);
  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::BlobsWrite).await?;

  optional_mcp_write("blob_delete", params, auth, state, async {
    let deleted = if permanently {
      blob_service(state)?
        .hard_delete_blob(workspace_id, &key)
        .await
        .map_err(|e| (-32002, format!("Failed to hard-delete blob: {e}")))?
    } else {
      blob_service(state)?
        .soft_delete_blob(workspace_id, &key, Utc::now())
        .await
        .map_err(|e| (-32002, format!("Failed to soft-delete blob: {e}")))?
    };

    Ok(json!({
      "content": [{"type": "text", "text": serde_json::to_string_pretty(&json!({
        "workspaceId": workspace_id.to_string(),
        "deleted": deleted,
        "permanently": permanently,
      })).unwrap_or_default()}]
    }))
  })
  .await
}

pub(super) fn blob_service(state: &McpToolState) -> Result<&BlobService, (i32, String)> {
  state
    .blob_service
    .as_deref()
    .ok_or_else(|| (-32002, "Blob service is not enabled on this MCP server".to_string()))
}

pub(super) fn upload_policy(state: &McpToolState) -> Result<&McpUploadPolicy, (i32, String)> {
  state.upload_policy.as_ref().ok_or_else(|| {
    (
      -32002,
      "Blob upload policy is not enabled on this MCP server".to_string(),
    )
  })
}

pub(super) async fn enforce_mcp_mime_policy(
  state: &McpToolState,
  bytes: &[u8],
  file_name: &str,
  declared_mime: &str,
) -> Result<(), (i32, String)> {
  let upload_policy = upload_policy(state)?;
  let fallback = McpMimePolicyFallback {
    allowlist: upload_policy.mime_allowlist.clone(),
    blocklist: upload_policy.mime_blocklist.clone(),
    validation_mode: upload_policy.mime_validation_mode.clone(),
  };
  let config = upload_policy
    .mime_policy_reader
    .resolve(&fallback)
    .await
    .map_err(|error| (-32603, format!("MIME policy configuration is unavailable: {error}")))?;
  let detection = detect_mime(bytes, file_name, declared_mime);
  match evaluate_policy(&detection, &config) {
    MimePolicyDecision::Allow | MimePolicyDecision::Warn { .. } => Ok(()),
    MimePolicyDecision::Deny { reason } => {
      let extension = redacted_blob_key_extension(file_name);
      warn!(
        blob_key_sha256 = %sha256_hex(file_name.as_bytes()),
        blob_key_extension = extension.as_deref().unwrap_or(""),
        effective_mime = %detection.effective_mime,
        confidence = %detection.confidence,
        reason = %reason,
        "MCP blob upload denied by MIME policy"
      );
      Err((
        -32602,
        format!(
          "Upload denied by MIME policy: {} (detected MIME: {}, confidence: {})",
          reason, detection.effective_mime, detection.confidence
        ),
      ))
    }
  }
}

pub(super) fn max_standard_base64_len(max_decoded_bytes: u64) -> u64 {
  let full_chunks = max_decoded_bytes / 3;
  let remainder = max_decoded_bytes % 3;
  full_chunks
    .saturating_mul(4)
    .saturating_add(if remainder == 0 { 0 } else { 4 })
}

pub(super) fn redacted_blob_key_extension(key: &str) -> Option<String> {
  let file_name = key.rsplit('/').next().unwrap_or(key);
  let extension = file_name.rsplit_once('.')?.1;
  let normalized = extension
    .chars()
    .take(16)
    .filter(|ch| ch.is_ascii_alphanumeric())
    .collect::<String>()
    .to_ascii_lowercase();
  (!normalized.is_empty()).then_some(normalized)
}

pub(super) async fn load_blob_metadata(
  state: &McpToolState,
  workspace_id: Uuid,
  key: &str,
) -> Result<BlobMetadata, (i32, String)> {
  blob_service(state)?
    .get_blob_metadata(workspace_id, key)
    .await
    .map_err(|e| (-32002, format!("Failed to load blob metadata: {e}")))?
    .ok_or_else(|| (-32004, "Blob not found".to_string()))
}

pub(super) fn blob_metadata_json(blob: &BlobMetadata) -> Value {
  json!({
    "id": blob.blob_id.to_string(),
    "workspaceId": blob.workspace_id.to_string(),
    "key": blob.key,
    "size": blob.size,
    "mime": blob.mime,
    "checksum": blob.checksum,
    "status": match blob.status {
      BlobStatus::Pending => "pending",
      BlobStatus::Uploading => "uploading",
      BlobStatus::Completed => "completed",
      BlobStatus::Failed => "failed",
    },
    "createdAt": blob.created_at.to_rfc3339(),
    "updatedAt": blob.updated_at.to_rfc3339(),
    "deletedAt": blob.deleted_at.map(|value| value.to_rfc3339()),
  })
}

pub(super) fn sha256_hex(bytes: &[u8]) -> String {
  let mut hasher = Sha256::new();
  hasher.update(bytes);
  hex::encode(hasher.finalize())
}
