// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Thin MCP adapters for native text documents.
//!
//! All Yjs CRDT logic, protection enforcement, package storage, and audited PDF
//! rendering live in `myoxus-application::text_doc` and `myoxus-api`.

use std::sync::Arc;

use base64::Engine;
use myoxus_application::{
  auth::AuthError,
  doc::{DocUpdatePersistenceOutcome, canonical_yjs_revision},
  permission::DocResource,
  text_doc::{
    BlankTextDocOptions, TextDocMaterializeError, TextDocPackageSelection, TextDocPdfExportError, TextDocService,
    TextDocServiceError,
    edit::{
      MAX_TEXT_DOC_CREATE_PARAGRAPHS, MAX_TEXT_DOC_EDIT_OPS, MAX_TEXT_DOC_EDIT_TEXT_BYTES, TextDocEditError,
      TextDocEditOp, build_text_doc_edit_delta, read_text_doc_blocks,
    },
  },
};
use myoxus_domain::{
  entities::{DocEditorKind, DocKind},
  permission::{DocAction, WorkspaceAction},
  text_doc::{TextDocMarkupViewMode, TextDocPackageFlavor, TextDocProtectedFlags},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::auth::McpAuthContext;
use crate::idempotency::Guard as McpIdempotencyGuard;

use super::McpToolState;
use super::shared::{
  ResolvedExternalDocument, assert_doc_permission, assert_workspace_permission, begin_mcp_idempotency_with_payload,
  check_workspace_membership, finish_or_abort_mcp_write, mcp_json_response, parse_optional_i64, parse_optional_string,
  require_mcp_scope, required_string, resolve_doc_in_workspace, resolve_external_document_for_mcp,
  with_internal_document_identity,
};

type HandlerError = (i32, String);

const MAX_INLINE_EXPORT_BYTES: usize = 2 * 1024 * 1024;

fn text_doc_service(state: &McpToolState) -> Result<&Arc<TextDocService>, HandlerError> {
  state.text_doc_service.as_ref().ok_or_else(|| {
    (
      -32002,
      "Text document service is not configured on this server".to_string(),
    )
  })
}

fn validate_allowed_keys(params: &Value, allowed: &[&str]) -> Result<(), HandlerError> {
  let Some(object) = params.as_object() else {
    return Err((-32602, "Tool arguments must be a JSON object".to_string()));
  };
  for key in object.keys() {
    if !allowed.contains(&key.as_str()) {
      return Err((-32602, format!("Unknown parameter: {key}")));
    }
  }
  Ok(())
}

fn parse_required_idempotency_key(params: &Value) -> Result<String, HandlerError> {
  let key = required_string(params, "idempotency_key")?;
  if key.chars().count() > 160 {
    return Err((-32602, "idempotency_key exceeds 160 characters".to_string()));
  }
  Ok(key)
}

fn parse_optional_nonempty_string(params: &Value, key: &str, min_chars: usize) -> Result<Option<String>, HandlerError> {
  match params.get(key) {
    None | Some(Value::Null) => Ok(None),
    Some(Value::String(raw)) => {
      if raw.chars().count() < min_chars {
        return Err((-32602, format!("{key} must be at least {min_chars} character(s)")));
      }
      Ok(Some(raw.clone()))
    }
    Some(_) => Err((-32602, format!("{key} must be a string or null"))),
  }
}

fn parse_optional_bool(params: &Value, key: &str, default: bool) -> Result<bool, HandlerError> {
  match params.get(key) {
    None | Some(Value::Null) => Ok(default),
    Some(Value::Bool(flag)) => Ok(*flag),
    Some(_) => Err((-32602, format!("{key} must be a boolean"))),
  }
}

fn map_text_doc_auth_error(error: AuthError) -> HandlerError {
  match error {
    AuthError::ActionForbidden
    | AuthError::AuthenticationRequired
    | AuthError::InvalidToken
    | AuthError::ExpiredToken => (-32003, error.to_string()),
    AuthError::NotFound(msg) => (-32004, msg),
    AuthError::InvalidInput(code) if code.starts_with("MIX_DOCUMENT_MUTATION_CONFLICT") => (-32009, code),
    AuthError::InvalidInput(code) if code == "TEXT_DOC_PROTECTED_READ_ONLY" => (
      -32003,
      "TEXT_DOC_PROTECTED_READ_ONLY: document protection blocks body edits".to_string(),
    ),
    AuthError::InvalidInput(code) => (-32602, code),
    other => (-32002, format!("Text document operation failed: {other}")),
  }
}

fn map_text_doc_service_error(error: TextDocServiceError) -> HandlerError {
  match error {
    TextDocServiceError::Auth(auth_err) => map_text_doc_auth_error(auth_err),
    TextDocServiceError::Materialize(TextDocMaterializeError::ExceedsMaxBytes) => {
      (-32009, "RESULT_TOO_LARGE: text document exceeds size limit".to_string())
    }
    TextDocServiceError::Materialize(err) => (-32602, format!("Text document materialization failed: {err}")),
    TextDocServiceError::Import(err) => (-32602, format!("Text document import error: {err}")),
  }
}

fn map_edit_error(error: TextDocEditError) -> HandlerError {
  match error {
    TextDocEditError::NotFound(msg) => (-32004, msg),
    TextDocEditError::InvalidInput(msg) => (-32602, msg),
    TextDocEditError::Guard(err) => (-32602, format!("Text document structural guard rejected edit: {err}")),
  }
}

fn protected_flags_json(flags: &TextDocProtectedFlags) -> Value {
  json!({
    "signed": flags.signed,
    "writeProtected": flags.write_protected,
    "editRestriction": flags.edit_restriction.map(|p| p.ooxml()),
    "protectFormatting": flags.protect_formatting,
    "hasPasswordHash": flags.has_password_hash,
    "blocksEditing": flags.blocks_body_mutate() || flags.requires_tracked_changes(),
  })
}

fn package_mime_type(flavor: TextDocPackageFlavor) -> &'static str {
  match flavor {
    TextDocPackageFlavor::Docx => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    TextDocPackageFlavor::Docm => "application/vnd.ms-word.document.macroEnabled.12",
    TextDocPackageFlavor::Dotx => "application/vnd.openxmlformats-officedocument.wordprocessingml.template",
    TextDocPackageFlavor::Dotm => "application/vnd.ms-word.template.macroEnabled.12",
  }
}

fn safe_filename_stem(title: &str) -> String {
  let cleaned: String = title
    .chars()
    .map(|c| {
      if c.is_control() || matches!(c, '/' | '\\' | '"' | ':' | '*' | '?' | '<' | '>' | '|') {
        '_'
      } else {
        c
      }
    })
    .collect();
  let trimmed = cleaned.trim();
  if trimmed.is_empty() {
    "document".to_string()
  } else {
    trimmed.to_string()
  }
}

fn mark_replay_flag(mut response: Value) -> Value {
  if let Some(text) = response
    .get("content")
    .and_then(Value::as_array)
    .and_then(|arr| arr.first())
    .and_then(|item| item.get("text"))
    .and_then(Value::as_str)
    && let Ok(mut payload) = serde_json::from_str::<Value>(text)
    && let Some(obj) = payload.as_object_mut()
  {
    obj.insert("replayed".to_string(), Value::Bool(true));
    if let Ok(updated) = serde_json::to_string_pretty(&payload)
      && let Some(content) = response.get_mut("content").and_then(Value::as_array_mut)
      && let Some(first) = content.first_mut().and_then(Value::as_object_mut)
    {
      first.insert("text".to_string(), Value::String(updated));
    }
  }
  response
}

async fn resolve_text_doc(
  state: &McpToolState,
  user_id: Uuid,
  workspace_id: Uuid,
  external_id: &str,
  action: DocAction,
) -> Result<(ResolvedExternalDocument, myoxus_domain::entities::Doc, DocResource), HandlerError> {
  check_workspace_membership(&state.workspace_service, user_id, workspace_id).await?;
  let resolved = resolve_external_document_for_mcp(&state.doc_service, workspace_id, external_id).await?;
  assert_doc_permission(state, user_id, workspace_id, resolved.internal_id, action).await?;
  let meta = resolve_doc_in_workspace(&state.doc_service, workspace_id, resolved.internal_id).await?;
  if meta.editor_kind != DocEditorKind::TextDocument {
    return Err((
      -32602,
      "MIX_TEXT_DOC_NOT_A_TEXT_DOCUMENT: target document is not a text document".to_string(),
    ));
  }
  let resource = DocResource {
    user_id,
    workspace_id,
    doc_id: resolved.internal_id,
  };
  Ok((resolved, meta, resource))
}

fn parse_edit_ops(params: &Value) -> Result<Vec<TextDocEditOp>, HandlerError> {
  let Some(items) = params.get("operations").and_then(Value::as_array) else {
    return Err((-32602, "operations must be a non-empty array".to_string()));
  };
  if items.is_empty() || items.len() > MAX_TEXT_DOC_EDIT_OPS {
    return Err((
      -32602,
      format!("operations must contain between 1 and {MAX_TEXT_DOC_EDIT_OPS} items"),
    ));
  }
  let mut ops = Vec::with_capacity(items.len());
  for item in items {
    let action = item
      .get("action")
      .and_then(Value::as_str)
      .ok_or_else(|| (-32602, "operation.action must be a string".to_string()))?;
    let op = match action {
      "insert_paragraph" => {
        validate_allowed_keys(item, &["action", "text", "after_block_id"])?;
        let text = item
          .get("text")
          .and_then(Value::as_str)
          .ok_or_else(|| (-32602, "insert_paragraph.text must be a string".to_string()))?
          .to_string();
        let after_block_id = parse_optional_string(item, "after_block_id")?;
        TextDocEditOp::InsertParagraph { text, after_block_id }
      }
      "append_text" => {
        validate_allowed_keys(item, &["action", "block_id", "text"])?;
        let block_id = required_string(item, "block_id")?;
        let text = item
          .get("text")
          .and_then(Value::as_str)
          .ok_or_else(|| (-32602, "append_text.text must be a string".to_string()))?
          .to_string();
        TextDocEditOp::AppendText { block_id, text }
      }
      "replace_paragraph_text" => {
        validate_allowed_keys(item, &["action", "block_id", "text"])?;
        let block_id = required_string(item, "block_id")?;
        let text = item
          .get("text")
          .and_then(Value::as_str)
          .ok_or_else(|| (-32602, "replace_paragraph_text.text must be a string".to_string()))?
          .to_string();
        TextDocEditOp::ReplaceParagraphText { block_id, text }
      }
      "delete_paragraph" => {
        validate_allowed_keys(item, &["action", "block_id"])?;
        let block_id = required_string(item, "block_id")?;
        TextDocEditOp::DeleteParagraph { block_id }
      }
      "set_heading_level" => {
        validate_allowed_keys(item, &["action", "block_id", "level"])?;
        let block_id = required_string(item, "block_id")?;
        let level = match item.get("level") {
          None | Some(Value::Null) => None,
          Some(v) => {
            let n = v
              .as_u64()
              .filter(|n| (1..=6).contains(n))
              .ok_or_else(|| (-32602, "set_heading_level.level must be 1..=6 or null".to_string()))?;
            Some(n as u8)
          }
        };
        TextDocEditOp::SetHeadingLevel { block_id, level }
      }
      other => return Err((-32602, format!("Unknown text_doc_edit action: {other}"))),
    };
    ops.push(op);
  }
  Ok(ops)
}

// ─── 1. text_doc_create ───────────────────────────────────────────────────────

pub(super) async fn create(params: &Value, auth: &McpAuthContext, state: &McpToolState) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "write:docs")?;
  validate_allowed_keys(
    params,
    &[
      "workspace_id",
      "title",
      "idempotency_key",
      "folder_id",
      "locale",
      "paragraphs",
    ],
  )?;
  let workspace_id = super::shared::parse_uuid(params, "workspace_id")?;
  let title = required_string(params, "title")?;
  if title.chars().count() > 255 {
    return Err((-32602, "title exceeds 255 characters".to_string()));
  }
  let _ = parse_required_idempotency_key(params)?;
  let folder_id = parse_optional_nonempty_string(params, "folder_id", 1)?;
  let locale = parse_optional_nonempty_string(params, "locale", 2)?;
  let paragraphs: Vec<String> = match params.get("paragraphs") {
    None | Some(Value::Null) => Vec::new(),
    Some(Value::Array(arr)) => {
      if arr.len() > MAX_TEXT_DOC_CREATE_PARAGRAPHS {
        return Err((
          -32602,
          format!("paragraphs exceeds maximum of {MAX_TEXT_DOC_CREATE_PARAGRAPHS}"),
        ));
      }
      let mut out = Vec::with_capacity(arr.len());
      let mut total_bytes = 0usize;
      for item in arr {
        let Some(text) = item.as_str() else {
          return Err((-32602, "paragraphs entries must be strings".to_string()));
        };
        if text.chars().count() > 262_144 {
          return Err((-32602, "paragraph exceeds maximum of 262144 characters".to_string()));
        }
        total_bytes = total_bytes.saturating_add(text.len());
        if total_bytes > MAX_TEXT_DOC_EDIT_TEXT_BYTES {
          return Err((
            -32602,
            format!("paragraphs total text exceeds {MAX_TEXT_DOC_EDIT_TEXT_BYTES} bytes"),
          ));
        }
        out.push(text.to_string());
      }
      out
    }
    Some(_) => return Err((-32602, "paragraphs must be an array of strings".to_string())),
  };

  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::CreateDoc).await?;
  if folder_id.is_some() {
    assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::OrganizeUpdate).await?;
  }
  let service = text_doc_service(state)?;

  let semantic = json!({
    "workspace_id": workspace_id.to_string(),
    "title": title,
    "folder_id": folder_id,
    "locale": locale,
    "paragraphs": paragraphs,
  });
  let guard = match begin_mcp_idempotency_with_payload("text_doc_create", params, Some(&semantic), auth, state).await? {
    Ok(guard) => guard,
    Err(replay) => return Ok(mark_replay_flag(replay)),
  };

  let created = match service
    .create_blank_with_paragraphs(
      workspace_id,
      auth.user_id,
      BlankTextDocOptions {
        title: title.clone(),
        doc_kind: Some(DocKind::Content),
        folder_id,
        locale,
        body_font: None,
        heading_font: None,
      },
      &paragraphs,
    )
    .await
  {
    Ok(c) => c,
    Err(err) => {
      if let McpIdempotencyGuard::Pending { row_id, .. } = guard {
        let _ = state.idempotency.abort(row_id).await;
      }
      return Err(map_text_doc_auth_error(err));
    }
  };

  let doc_id = created.commit.document.id;
  let external_id = created.commit.document.external_id.clone();

  let latest = state
    .doc_service
    .load
    .load_full_doc(workspace_id, doc_id)
    .await
    .map_err(map_text_doc_auth_error)?;
  let revision = canonical_yjs_revision(&latest).map_err(|err| {
    (
      -32002,
      format!("Failed to compute canonical text document revision: {err}"),
    )
  })?;

  if let Some(publisher) = &state.text_doc_publisher {
    publisher
      .publish_lifecycle_commit(workspace_id, auth.user_id, &created.commit)
      .await;
    publisher.wake_workspace_doc(workspace_id, doc_id).await;
  }

  let response = with_internal_document_identity(
    mcp_json_response(json!({
      "workspaceId": workspace_id.to_string(),
      "externalId": external_id,
      "title": created.commit.document.title,
      "editorKind": DocEditorKind::TextDocument.as_str(),
      "revision": revision,
      "packageId": created.package_id.to_string(),
      "packageFlavor": created.package_flavor.extension(),
    })),
    doc_id,
  );
  finish_or_abort_mcp_write(guard, state, auth, Ok(response)).await
}

// ─── 2. text_doc_get ──────────────────────────────────────────────────────────

pub(super) async fn get(params: &Value, auth: &McpAuthContext, state: &McpToolState) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "read:docs")?;
  validate_allowed_keys(params, &["workspace_id", "external_id"])?;
  let workspace_id = super::shared::parse_uuid(params, "workspace_id")?;
  let external_id = required_string(params, "external_id")?;

  let (resolved, _meta, doc_res) =
    resolve_text_doc(state, auth.user_id, workspace_id, &external_id, DocAction::Read).await?;
  let service = text_doc_service(state)?;
  let record = service
    .read_record(&doc_res, TextDocPackageSelection::Current)
    .await
    .map_err(map_text_doc_auth_error)?;
  let snapshot = state
    .doc_service
    .load
    .load_full_doc(workspace_id, doc_res.doc_id)
    .await
    .map_err(map_text_doc_auth_error)?;
  let revision = canonical_yjs_revision(&snapshot).map_err(|err| {
    (
      -32002,
      format!("Failed to compute canonical text document revision: {err}"),
    )
  })?;
  let view = read_text_doc_blocks(&snapshot).map_err(map_edit_error)?;

  Ok(mcp_json_response(json!({
    "workspaceId": workspace_id.to_string(),
    "externalId": resolved.external_id,
    "title": record.title,
    "editorKind": DocEditorKind::TextDocument.as_str(),
    "revision": revision,
    "edited": record.edited,
    "sourceFormat": record.selected_package.source_format,
    "packageFlavor": record.selected_package.package_flavor.extension(),
    "packageBytes": record.selected_package.package_bytes,
    "protectedFlags": protected_flags_json(&record.protected_flags),
    "blocksCount": view.total_blocks,
    "storyCount": view.story_count,
    "wordCount": view.word_count,
  })))
}

// ─── 3. text_doc_read ─────────────────────────────────────────────────────────

pub(super) async fn read(params: &Value, auth: &McpAuthContext, state: &McpToolState) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "read:docs")?;
  validate_allowed_keys(params, &["workspace_id", "external_id", "format", "offset", "limit"])?;
  let workspace_id = super::shared::parse_uuid(params, "workspace_id")?;
  let external_id = required_string(params, "external_id")?;
  let format = parse_optional_string(params, "format")?.unwrap_or_else(|| "blocks".to_string());
  if !matches!(format.as_str(), "blocks" | "markdown" | "plain_text") {
    return Err((
      -32602,
      "format must be 'blocks', 'markdown', or 'plain_text'".to_string(),
    ));
  }
  let offset = match params.get("offset") {
    None | Some(Value::Null) => 0usize,
    Some(v) => v
      .as_u64()
      .map(|n| n as usize)
      .ok_or_else(|| (-32602, "offset must be a non-negative integer".to_string()))?,
  };
  let limit = match params.get("limit") {
    None | Some(Value::Null) => 50usize,
    Some(v) => v
      .as_u64()
      .filter(|n| (1..=200).contains(n))
      .map(|n| n as usize)
      .ok_or_else(|| (-32602, "limit must be an integer between 1 and 200".to_string()))?,
  };

  let (resolved, meta, doc_res) =
    resolve_text_doc(state, auth.user_id, workspace_id, &external_id, DocAction::Read).await?;
  let snapshot = state
    .doc_service
    .load
    .load_full_doc(workspace_id, doc_res.doc_id)
    .await
    .map_err(map_text_doc_auth_error)?;
  let revision = canonical_yjs_revision(&snapshot).map_err(|err| {
    (
      -32002,
      format!("Failed to compute canonical text document revision: {err}"),
    )
  })?;

  let payload = if format == "blocks" {
    let view = read_text_doc_blocks(&snapshot).map_err(map_edit_error)?;
    let page: Vec<_> = view.blocks.into_iter().skip(offset).take(limit).collect();
    let end = offset.saturating_add(page.len());
    let truncated = end < view.total_blocks;
    let next_offset = truncated.then_some(end);
    json!({
      "workspaceId": workspace_id.to_string(),
      "externalId": resolved.external_id,
      "title": meta.title,
      "revision": revision,
      "format": "blocks",
      "blocks": page,
      "headings": view.headings,
      "totalBlocks": view.total_blocks,
      "nextOffset": next_offset,
      "truncated": truncated,
      "partial": view.partial,
      "wordCount": view.word_count,
    })
  } else {
    let view = read_text_doc_blocks(&snapshot).map_err(map_edit_error)?;
    let raw = if format == "markdown" {
      let mut lines = Vec::new();
      for block in &view.blocks {
        if block.story_id != "body" {
          continue;
        }
        let text = block.text.trim();
        if text.is_empty() {
          continue;
        }
        if let Some(level) = block.heading_level {
          lines.push(format!("{} {}", "#".repeat(level.clamp(1, 6) as usize), text));
        } else {
          lines.push(text.to_string());
        }
      }
      lines.join("\n\n")
    } else {
      view
        .blocks
        .iter()
        .map(|b| b.text.as_str())
        .filter(|t| !t.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n")
    };
    // Reserve headroom for JSON wrapper/escaping so bounded text truncates cleanly instead of failing with -32009.
    let max_text_bytes = state
      .document_export_max_bytes
      .saturating_sub(4096)
      .min(state.document_export_max_bytes / 2)
      .max(256);
    let (text, truncated) = if raw.len() > max_text_bytes {
      let mut cut = max_text_bytes;
      while cut > 0 && !raw.is_char_boundary(cut) {
        cut -= 1;
      }
      (raw[..cut].to_string(), true)
    } else {
      (raw, false)
    };
    json!({
      "workspaceId": workspace_id.to_string(),
      "externalId": resolved.external_id,
      "title": meta.title,
      "revision": revision,
      "format": format,
      "text": text,
      "headings": view.headings,
      "totalBlocks": view.total_blocks,
      "nextOffset": Value::Null,
      "truncated": truncated,
      "partial": view.partial,
      "wordCount": view.word_count,
    })
  };
  if serde_json::to_vec(&payload).map_or(true, |bytes| bytes.len() > state.document_export_max_bytes) {
    return Err((
      -32009,
      "RESULT_TOO_LARGE: text document read output exceeds configured limit; use a smaller limit".to_string(),
    ));
  }
  Ok(mcp_json_response(payload))
}

// ─── 4. text_doc_edit ─────────────────────────────────────────────────────────

pub(super) async fn edit(params: &Value, auth: &McpAuthContext, state: &McpToolState) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "write:docs")?;
  validate_allowed_keys(
    params,
    &[
      "workspace_id",
      "external_id",
      "expected_revision",
      "idempotency_key",
      "operations",
    ],
  )?;
  let workspace_id = super::shared::parse_uuid(params, "workspace_id")?;
  let external_id = required_string(params, "external_id")?;
  let expected_revision = required_string(params, "expected_revision")?;
  if expected_revision.len() > 256 {
    return Err((-32602, "expected_revision exceeds 256 characters".to_string()));
  }
  let _idempotency_key = parse_required_idempotency_key(params)?;
  let ops = parse_edit_ops(params)?;

  let (resolved, _meta, doc_res) =
    resolve_text_doc(state, auth.user_id, workspace_id, &external_id, DocAction::Update).await?;

  let semantic = json!({
    "workspace_id": workspace_id.to_string(),
    "external_id": resolved.external_id,
    "expected_revision": expected_revision,
    "operations": params.get("operations"),
  });
  let guard = match begin_mcp_idempotency_with_payload("text_doc_edit", params, Some(&semantic), auth, state).await? {
    Ok(guard) => guard,
    Err(replay) => return Ok(mark_replay_flag(replay)),
  };

  let edit_res: Result<(String, Vec<String>, bool), HandlerError> = async {
    let current = state
      .doc_service
      .load
      .load_full_doc(workspace_id, doc_res.doc_id)
      .await
      .map_err(map_text_doc_auth_error)?;
    let current_rev = canonical_yjs_revision(&current).map_err(|err| {
      (
        -32002,
        format!("Failed to compute canonical text document revision: {err}"),
      )
    })?;
    if current_rev != expected_revision {
      return Err((
        -32009,
        format!(
          "MIX_DOCUMENT_MUTATION_CONFLICT: expected revision {expected_revision}, current revision {current_rev}"
        ),
      ));
    }

    let (delta, affected_block_ids) = build_text_doc_edit_delta(&current, &ops).map_err(map_edit_error)?;
    let write_res = state
      .doc_service
      .push_text_doc_body_update(
        workspace_id,
        auth.user_id,
        doc_res.doc_id,
        Some(expected_revision),
        delta,
      )
      .await
      .map_err(map_text_doc_auth_error)?;
    let noop = matches!(write_res.outcome, DocUpdatePersistenceOutcome::CrdtNoop);
    let updated = state
      .doc_service
      .load
      .load_full_doc(workspace_id, doc_res.doc_id)
      .await
      .map_err(map_text_doc_auth_error)?;
    let new_rev = canonical_yjs_revision(&updated).map_err(|err| {
      (
        -32002,
        format!("Failed to compute canonical text document revision: {err}"),
      )
    })?;
    Ok((new_rev, affected_block_ids, noop))
  }
  .await;

  let (new_rev, affected_block_ids, noop) = match edit_res {
    Ok(ok) => ok,
    Err(err) => {
      if let McpIdempotencyGuard::Pending { row_id, .. } = guard {
        let _ = state.idempotency.abort(row_id).await;
      }
      return Err(err);
    }
  };

  if !noop && let Some(publisher) = &state.text_doc_publisher {
    publisher.wake_workspace_doc(workspace_id, doc_res.doc_id).await;
  }

  let response = with_internal_document_identity(
    mcp_json_response(json!({
      "workspaceId": workspace_id.to_string(),
      "externalId": resolved.external_id,
      "revision": new_rev,
      "appliedCount": affected_block_ids.len(),
      "affectedBlockIds": affected_block_ids,
      "noop": noop,
    })),
    doc_res.doc_id,
  );
  finish_or_abort_mcp_write(guard, state, auth, Ok(response)).await
}

// ─── 5. text_doc_export ───────────────────────────────────────────────────────

pub(super) async fn export(params: &Value, auth: &McpAuthContext, state: &McpToolState) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "read:docs")?;
  validate_allowed_keys(
    params,
    &[
      "workspace_id",
      "external_id",
      "format",
      "selection",
      "history_id",
      "markup_mode",
      "show_comments",
      "inline_base64",
    ],
  )?;
  let workspace_id = super::shared::parse_uuid(params, "workspace_id")?;
  let external_id = required_string(params, "external_id")?;
  let format = required_string(params, "format")?;
  if !matches!(format.as_str(), "docx" | "pdf") {
    return Err((-32602, "format must be 'docx' or 'pdf'".to_string()));
  }
  let inline_base64 = parse_optional_bool(params, "inline_base64", false)?;

  let (resolved, _meta, doc_res) =
    resolve_text_doc(state, auth.user_id, workspace_id, &external_id, DocAction::Read).await?;

  let encoded_id = percent_encoding::utf8_percent_encode(&resolved.external_id, percent_encoding::NON_ALPHANUMERIC);
  let (bytes, filename, mime_type, download_path) = if format == "docx" {
    if params.get("markup_mode").is_some_and(|v| !v.is_null())
      || params.get("show_comments").is_some_and(|v| !v.is_null())
    {
      return Err((
        -32602,
        "markup_mode and show_comments are only valid when format is 'pdf'".to_string(),
      ));
    }
    let selection_name = parse_optional_string(params, "selection")?.unwrap_or_else(|| "current".to_string());
    let history_id = parse_optional_i64(params, "history_id")?;
    let (selection, query) = match (selection_name.as_str(), history_id) {
      ("current", None) => (TextDocPackageSelection::Current, String::new()),
      ("original", None) => (TextDocPackageSelection::Original, "?selection=original".to_string()),
      ("history", Some(h)) if h > 0 => (
        TextDocPackageSelection::History(h),
        format!("?selection=history&historyId={h}"),
      ),
      _ => {
        return Err((
          -32602,
          "selection must be 'current', 'original', or 'history' (with positive history_id)".to_string(),
        ));
      }
    };
    let service = text_doc_service(state)?;
    let (record, bytes) = service
      .export_package_bytes(&doc_res, selection, false, None)
      .await
      .map_err(map_text_doc_service_error)?;
    let flavor = record.selected_package.package_flavor;
    let ext = flavor.extension();
    let filename = format!("{}.{ext}", safe_filename_stem(&record.title));
    let mime = package_mime_type(flavor).to_string();
    let path = format!("/api/workspaces/{workspace_id}/docs/{encoded_id}/export/text-doc{query}");
    (bytes, filename, mime, path)
  } else {
    if params.get("selection").is_some_and(|v| !v.is_null()) || params.get("history_id").is_some_and(|v| !v.is_null()) {
      return Err((
        -32602,
        "selection and history_id are only valid when format is 'docx'".to_string(),
      ));
    }
    // Match HTTP GET /export/text-pdf default (`AllMarkup`) so downloadUrl serves identical bytes.
    let markup_mode = match parse_optional_string(params, "markup_mode")?.as_deref() {
      None | Some("all_markup") => TextDocMarkupViewMode::AllMarkup,
      Some("no_markup") => TextDocMarkupViewMode::NoMarkup,
      Some("original") => TextDocMarkupViewMode::Original,
      Some(_) => {
        return Err((
          -32602,
          "markup_mode must be 'all_markup', 'no_markup', or 'original'".to_string(),
        ));
      }
    };
    let show_comments = parse_optional_bool(params, "show_comments", false)?;
    let publisher = state.text_doc_publisher.as_ref().ok_or_else(|| {
      (
        -32002,
        "Text document PDF export adapter is not configured on this server".to_string(),
      )
    })?;
    let (bytes, title) = publisher
      .export_audited_pdf(workspace_id, auth.user_id, doc_res.doc_id, markup_mode, show_comments)
      .await
      .map_err(|err| match err {
        TextDocPdfExportError::Forbidden => (-32003, "Permission denied".to_string()),
        TextDocPdfExportError::NotFound => (-32004, "Document not found".to_string()),
        TextDocPdfExportError::TooLarge => (
          -32009,
          "RESULT_TOO_LARGE: text document PDF exceeds size limit".to_string(),
        ),
        TextDocPdfExportError::InvalidOrBlocked(msg) => (-32602, msg),
        TextDocPdfExportError::Unavailable(msg) | TextDocPdfExportError::Internal(msg) => (-32002, msg),
      })?;
    let filename = format!("{}.pdf", safe_filename_stem(&title));
    let path = format!(
      "/api/workspaces/{workspace_id}/docs/{encoded_id}/export/text-pdf?markupMode={}&showComments={show_comments}",
      markup_mode.as_str()
    );
    (bytes, filename, "application/pdf".to_string(), path)
  };

  let size_bytes = bytes.len();
  let sha256 = hex::encode(Sha256::digest(&bytes));
  let download_url = format!("{}{download_path}", state.server_origin.trim_end_matches('/'));
  let mut payload = json!({
    "workspaceId": workspace_id.to_string(),
    "externalId": resolved.external_id,
    "format": format,
    "filename": filename,
    "mimeType": mime_type,
    "sizeBytes": size_bytes,
    "sha256": sha256,
    "downloadPath": download_path,
    "downloadUrl": download_url,
  });
  if inline_base64 {
    let max_inline = MAX_INLINE_EXPORT_BYTES.min(state.document_export_max_bytes);
    if size_bytes > max_inline {
      return Err((
        -32009,
        format!(
          "RESULT_TOO_LARGE: export is {size_bytes} bytes, exceeding inline_base64 limit ({max_inline} bytes); download via downloadPath using Bearer authentication"
        ),
      ));
    }
    payload["inlineBase64"] = json!(base64::engine::general_purpose::STANDARD.encode(&bytes));
  }
  Ok(mcp_json_response(payload))
}
