// SPDX-FileCopyrightText: 2027 Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Authenticated REST transport for `.eml` / `.msg` e-mail import, blob-to-page
//! conversion, and bounded read-only preview.
//!
//! All business logic, authorization, MIME policy, quota rollback, and Yjs
//! materialization live in [`myoxus_application::email::EmailImportService`].
//! Handlers enforce same-origin CSRF checks, upload/preview concurrency limits,
//! strict `Cache-Control: no-store`, and credential/PII-free tracing
//! (`#[instrument(skip_all)]`).

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use axum::{
  Json,
  extract::{Multipart, Path, State, multipart::MultipartRejection, rejection::JsonRejection},
  http::{HeaderMap, StatusCode, header},
  response::{IntoResponse, Response},
};
use myoxus_application::doc::DocSpaceKind;
use myoxus_application::docx::ConversionWarning;
use myoxus_application::email::{
  EmailFromBlobRequest, EmailImportError, EmailImportMode, EmailImportRequest, EmailImportService, EmailPreviewRequest,
  EmailSkippedAttachment, MAX_EMAIL_UPLOAD_BYTES,
};
use myoxus_application::mime_policy::MimePolicyConfig;
use myoxus_application::permission::{AccessController, WorkspaceResource};
use myoxus_domain::permission::{DocAction, WorkspaceAction};
use myoxus_infrastructure::mime_policy_config::{MimePolicyFallback, resolve_mime_policy_config};
use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;
use uuid::Uuid;

use crate::document_access::{authorize_workspace_document, status_from_auth_error};
use crate::handlers::rpc::parse_document_key_or_pseudo_not_found;
use crate::state::ApiState;

const MULTIPART_READ_TIMEOUT: Duration = Duration::from_secs(60);
const IMPORT_TIMEOUT: Duration = Duration::from_secs(60);
const PREVIEW_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_FOLDER_ID_BYTES: usize = 256;
const MAX_MODE_BYTES: usize = 32;

static UPLOAD_PERMITS: OnceLock<Arc<Semaphore>> = OnceLock::new();
static IMPORT_PERMITS: OnceLock<Arc<Semaphore>> = OnceLock::new();
static PREVIEW_PERMITS: OnceLock<Arc<Semaphore>> = OnceLock::new();

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EmailFromBlobBody {
  pub blob_key: String,
  pub filename: String,
  #[serde(default)]
  pub folder_id: Option<String>,
  #[serde(default)]
  pub mode: Option<String>,
  #[serde(default)]
  pub doc_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EmailPreviewBody {
  pub blob_key: String,
  pub filename: String,
  #[serde(default)]
  pub doc_id: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EmailErrorBody {
  code: &'static str,
  message: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EmailImportResponse {
  id: String,
  title: String,
  warnings: Vec<ConversionWarning>,
  attachments_imported: usize,
  attachments_skipped: usize,
  skipped_attachments: Vec<EmailSkippedAttachment>,
  remote_images_blocked: bool,
  remote_images_blocked_count: usize,
}

fn email_error(status: StatusCode, code: &'static str, message: &'static str) -> Response {
  (
    status,
    [(header::CACHE_CONTROL, "no-store")],
    Json(EmailErrorBody { code, message }),
  )
    .into_response()
}

fn is_supported_email_filename(filename: &str) -> bool {
  let trimmed = filename.trim();
  let leaf = trimmed.rsplit(['/', '\\']).next().unwrap_or("");
  let lower = leaf.to_ascii_lowercase();
  if let Some(stem) = lower.strip_suffix(".eml") {
    return !stem.trim().is_empty();
  }
  if let Some(stem) = lower.strip_suffix(".msg") {
    return !stem.trim().is_empty();
  }
  false
}

async fn effective_mime_policy(state: &ApiState) -> MimePolicyConfig {
  let effective = state.effective_config().await;
  let fallback = MimePolicyFallback {
    allowlist: &effective.base.git_sync.mime_allowlist_admin,
    blocklist: &effective.base.git_sync.mime_blocklist_admin,
    validation_mode: &effective.base.git_sync.mime_validation_mode,
  };
  resolve_mime_policy_config(&effective.overrides.overrides, &fallback)
}

fn map_email_error(err: EmailImportError, is_preview: bool) -> Response {
  match err {
    EmailImportError::TooLarge => email_error(
      StatusCode::PAYLOAD_TOO_LARGE,
      "email_too_large",
      "The e-mail file exceeds the 50 MiB size limit.",
    ),
    EmailImportError::Empty => email_error(
      StatusCode::UNPROCESSABLE_ENTITY,
      "empty_email",
      "The e-mail file is empty.",
    ),
    EmailImportError::InvalidFormat => email_error(
      StatusCode::UNPROCESSABLE_ENTITY,
      "invalid_format",
      "Select a valid .eml or .msg e-mail file.",
    ),
    EmailImportError::ParseFailed(_) => email_error(
      StatusCode::UNPROCESSABLE_ENTITY,
      "unreadable_email",
      "The e-mail file could not be parsed.",
    ),
    EmailImportError::MimePolicyDenied(_) => email_error(
      StatusCode::UNPROCESSABLE_ENTITY,
      "mime_policy_blocked",
      "This e-mail file is blocked by the workspace MIME security policy.",
    ),
    EmailImportError::InvalidFolder => email_error(
      StatusCode::BAD_REQUEST,
      "invalid_folder",
      "The target folder is no longer available.",
    ),
    EmailImportError::InvalidBlobKey => email_error(
      StatusCode::BAD_REQUEST,
      "invalid_blob_key",
      "The attachment blob key is invalid.",
    ),
    EmailImportError::BlobNotFound => email_error(
      StatusCode::NOT_FOUND,
      "blob_not_found",
      "The requested attachment blob was not found.",
    ),
    EmailImportError::Auth(myoxus_application::auth::AuthError::ActionForbidden) => email_error(
      StatusCode::FORBIDDEN,
      "access_denied",
      "You do not have permission to perform this e-mail action in this workspace.",
    ),
    EmailImportError::Auth(myoxus_application::auth::AuthError::StorageQuotaExceeded { .. }) => email_error(
      StatusCode::INSUFFICIENT_STORAGE,
      "quota_exceeded",
      "Workspace storage quota exceeded.",
    ),
    EmailImportError::Auth(other) => email_error(
      status_from_auth_error(other),
      if is_preview { "preview_failed" } else { "import_failed" },
      if is_preview {
        "The e-mail preview could not be generated."
      } else {
        "The e-mail operation could not be completed."
      },
    ),
  }
}

fn map_json_rejection(rejection: JsonRejection, is_preview: bool) -> Response {
  if rejection.status() == StatusCode::PAYLOAD_TOO_LARGE {
    email_error(
      StatusCode::PAYLOAD_TOO_LARGE,
      "payload_too_large",
      "The request body exceeds the maximum allowed size.",
    )
  } else {
    email_error(
      rejection.status(),
      "invalid_request",
      if is_preview {
        "The e-mail preview request body is invalid."
      } else {
        "The e-mail conversion request body is invalid."
      },
    )
  }
}

fn map_multipart_error(status: StatusCode) -> Response {
  if status == StatusCode::PAYLOAD_TOO_LARGE {
    email_error(
      StatusCode::PAYLOAD_TOO_LARGE,
      "email_too_large",
      "The e-mail file exceeds the 50 MiB size limit.",
    )
  } else {
    email_error(status, "invalid_upload", "The uploaded e-mail could not be read.")
  }
}

fn parse_optional_folder_id(raw: Option<String>) -> Result<Option<String>, Response> {
  let Some(raw) = raw else {
    return Ok(None);
  };
  if raw.len() > MAX_FOLDER_ID_BYTES {
    return Err(email_error(
      StatusCode::BAD_REQUEST,
      "invalid_folder",
      "The target folder identifier is invalid.",
    ));
  }
  let trimmed = raw.trim();
  if trimmed.is_empty() {
    Ok(None)
  } else {
    Ok(Some(trimmed.to_string()))
  }
}

fn parse_optional_mode(raw: Option<String>) -> Result<EmailImportMode, Response> {
  match raw {
    None => Ok(EmailImportMode::Page),
    Some(value) if value.trim().is_empty() => Ok(EmailImportMode::Page),
    Some(value) => EmailImportMode::parse(&value).ok_or_else(|| {
      email_error(
        StatusCode::BAD_REQUEST,
        "invalid_mode",
        "Mode must be 'page' or 'attachment_page'.",
      )
    }),
  }
}

/// Resolve and authorize an optional client `DocumentKey` (`docId`, supporting
/// both UUIDs and non-UUID external keys) against `workspace_id`, blocking
/// trashed, blocked, missing, or cross-workspace documents fail-closed.
async fn authorize_optional_source_doc(
  state: &ApiState,
  actor: Uuid,
  workspace: Uuid,
  raw_doc_id: Option<&str>,
) -> Result<Option<Uuid>, Response> {
  let Some(raw) = raw_doc_id.map(str::trim).filter(|s| !s.is_empty()) else {
    return Ok(None);
  };
  let key = parse_document_key_or_pseudo_not_found(raw)
    .map_err(|status| email_error(status, "invalid_doc_id", "The source document identifier is invalid."))?;
  let authorized =
    authorize_workspace_document(state, actor, workspace, DocSpaceKind::Workspace, &key, DocAction::Read)
      .await
      .map_err(|cause| {
        email_error(
          status_from_auth_error(cause),
          "access_denied",
          "Access to the source document is denied.",
        )
      })?;
  Ok(Some(authorized.doc_id))
}

async fn assert_workspace_actions(
  state: &ApiState,
  actor: Uuid,
  workspace: Uuid,
  actions: &[WorkspaceAction],
  denied_message: &'static str,
) -> Result<(), Response> {
  let scope = WorkspaceResource {
    user_id: actor,
    workspace_id: workspace,
  };
  for &action in actions {
    if let Err(cause) = state.permission_service().assert(&scope, action).await {
      return Err(email_error(
        status_from_auth_error(cause),
        "access_denied",
        denied_message,
      ));
    }
  }
  Ok(())
}

async fn publish_live_sync_updates(
  state: &ApiState,
  workspace: Uuid,
  actor: Uuid,
  doc_external_id: &str,
  sync_updates: &myoxus_application::doc::CreatedPageSyncUpdates,
) {
  // Publish persisted leaf before workspace root, then organizer placement so
  // subscribed clients observe document bytes before workspace/folder membership.
  for (key, delta) in [
    (doc_external_id.to_string(), sync_updates.document.as_slice()),
    (workspace.to_string(), sync_updates.workspace_root.as_slice()),
  ]
  .into_iter()
  .chain(
    sync_updates
      .organizer
      .as_deref()
      .map(|delta| (format!("db${workspace}$folders"), delta)),
  ) {
    if crate::websocket::publish_persisted_workspace_doc_update(state, workspace, &key, delta, actor)
      .await
      .is_err()
    {
      tracing::warn!(%workspace, "e-mail document committed with delayed live publication");
      break;
    }
  }
}

fn build_import_response(imported: myoxus_application::email::ImportedEmail) -> Response {
  (
    StatusCode::CREATED,
    [(header::CACHE_CONTROL, "no-store")],
    Json(EmailImportResponse {
      id: imported.doc.external_id,
      title: imported.doc.title,
      warnings: imported.warnings,
      attachments_imported: imported.attachments_imported,
      attachments_skipped: imported.attachments_skipped,
      skipped_attachments: imported.skipped_attachments,
      remote_images_blocked: imported.remote_images_blocked,
      remote_images_blocked_count: imported.remote_images_blocked_count,
    }),
  )
    .into_response()
}

/// Upload and import an `.eml` or `.msg` e-mail as a workspace document.
///
/// `POST /api/workspaces/{workspace_id}/docs/import/email`
#[tracing::instrument(skip_all)]
pub async fn import_email_handler(
  State(state): State<ApiState>,
  Path(workspace): Path<String>,
  headers: HeaderMap,
  multipart: Result<Multipart, MultipartRejection>,
) -> Response {
  if let Err(status) = super::workspace_export::verify_same_origin_post(&state, &headers).await {
    return email_error(status, "csrf_rejected", "Cross-origin e-mail upload is not allowed.");
  }
  let Ok(workspace) = Uuid::parse_str(&workspace) else {
    return email_error(
      StatusCode::BAD_REQUEST,
      "invalid_workspace",
      "The workspace identifier is invalid.",
    );
  };
  let actor = match crate::require_workspace_read_user(&state, &headers, workspace).await {
    Ok(actor) => actor,
    Err(status) => return email_error(status, "access_denied", "Access to this workspace is denied."),
  };

  if let Err(resp) = assert_workspace_actions(
    &state,
    actor,
    workspace,
    &[WorkspaceAction::CreateDoc, WorkspaceAction::BlobsWrite],
    "You cannot import e-mails into this workspace.",
  )
  .await
  {
    return resp;
  }

  let mut multipart = match multipart {
    Ok(mp) => mp,
    Err(rejection) => return map_multipart_error(rejection.status()),
  };

  let upload_permits = UPLOAD_PERMITS.get_or_init(|| Arc::new(Semaphore::new(8)));
  let Ok(upload_permit) = upload_permits.clone().try_acquire_owned() else {
    return email_error(
      StatusCode::TOO_MANY_REQUESTS,
      "import_busy",
      "E-mail upload is busy. Try again shortly.",
    );
  };

  let read_result = tokio::time::timeout(MULTIPART_READ_TIMEOUT, async {
    let mut file: Option<(String, Option<String>, Vec<u8>)> = None;
    let mut folder_id: Option<String> = None;
    let mut saw_folder_id = false;
    let mut mode: Option<String> = None;
    let mut saw_mode = false;

    loop {
      let field = match multipart.next_field().await {
        Ok(field) => field,
        Err(err) => return Err(map_multipart_error(err.status())),
      };
      let Some(mut field) = field else {
        break;
      };
      match field.name() {
        Some("file") if file.is_none() => {
          let filename = field.file_name().unwrap_or("").to_string();
          let declared_mime = field.content_type().map(str::to_owned);
          if !is_supported_email_filename(&filename) {
            return Err(email_error(
              StatusCode::UNPROCESSABLE_ENTITY,
              "invalid_format",
              "Select a valid .eml or .msg e-mail file.",
            ));
          }
          let mut bytes = Vec::new();
          loop {
            match field.chunk().await {
              Ok(Some(chunk)) => {
                if bytes.len().saturating_add(chunk.len()) > MAX_EMAIL_UPLOAD_BYTES {
                  return Err(email_error(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "email_too_large",
                    "The e-mail file exceeds the 50 MiB size limit.",
                  ));
                }
                bytes.extend_from_slice(&chunk);
              }
              Ok(None) => break,
              Err(err) => return Err(map_multipart_error(err.status())),
            }
          }
          file = Some((filename, declared_mime, bytes));
        }
        Some("folderId") | Some("folder_id") => {
          if saw_folder_id {
            return Err(email_error(
              StatusCode::BAD_REQUEST,
              "invalid_upload",
              "Duplicate target folder identifier.",
            ));
          }
          saw_folder_id = true;
          let raw = read_bounded_utf8_field(&mut field, MAX_FOLDER_ID_BYTES, "invalid_folder").await?;
          folder_id = Some(raw);
        }
        Some("mode") => {
          if saw_mode {
            return Err(email_error(
              StatusCode::BAD_REQUEST,
              "invalid_upload",
              "Duplicate import mode.",
            ));
          }
          saw_mode = true;
          let raw = read_bounded_utf8_field(&mut field, MAX_MODE_BYTES, "invalid_mode").await?;
          mode = Some(raw);
        }
        _ => {
          return Err(email_error(
            StatusCode::BAD_REQUEST,
            "invalid_upload",
            "Select exactly one .eml or .msg e-mail file.",
          ));
        }
      }
    }

    let (filename, declared_mime, bytes) = file.ok_or_else(|| {
      email_error(
        StatusCode::BAD_REQUEST,
        "invalid_upload",
        "Select an .eml or .msg e-mail file to import.",
      )
    })?;
    let folder_id = parse_optional_folder_id(folder_id)?;
    let mode = parse_optional_mode(mode)?;
    Ok((filename, declared_mime, bytes, folder_id, mode))
  })
  .await;
  drop(upload_permit);

  let (filename, declared_mime, bytes, folder_id, mode) = match read_result {
    Ok(Ok(parsed)) => parsed,
    Ok(Err(resp)) => return resp,
    Err(_) => {
      return email_error(
        StatusCode::REQUEST_TIMEOUT,
        "upload_timeout",
        "The e-mail upload timed out before completing.",
      );
    }
  };

  if folder_id.is_some()
    && let Err(resp) = assert_workspace_actions(
      &state,
      actor,
      workspace,
      &[WorkspaceAction::OrganizeUpdate],
      "You cannot place documents into folders in this workspace.",
    )
    .await
  {
    return resp;
  }

  let permits = IMPORT_PERMITS.get_or_init(|| Arc::new(Semaphore::new(4)));
  let Ok(permit) = permits.clone().try_acquire_owned() else {
    return email_error(
      StatusCode::TOO_MANY_REQUESTS,
      "import_busy",
      "E-mail import is busy. Try again shortly.",
    );
  };

  let task = tokio::spawn(async move {
    let _permit = permit;
    let mime_policy = effective_mime_policy(&state).await;
    let permission = state.permission_service();
    let metadata_svc = state.document_metadata_service();
    let policy_svc = state.document_metadata_policy_service();
    let service = EmailImportService {
      docs: state.doc(),
      blobs: state.blob(),
      permission: &permission,
      metadata: metadata_svc.as_ref(),
      metadata_policy: policy_svc.as_ref(),
    };
    let imported = service
      .import_bytes(
        workspace,
        actor,
        EmailImportRequest {
          filename,
          declared_mime,
          bytes,
          folder_id,
          mode,
        },
        &mime_policy,
      )
      .await?;
    publish_live_sync_updates(
      &state,
      workspace,
      actor,
      &imported.doc.external_id,
      &imported.sync_updates,
    )
    .await;
    Ok::<_, EmailImportError>(imported)
  });

  match tokio::time::timeout(IMPORT_TIMEOUT, task).await {
    Ok(Ok(Ok(imported))) => build_import_response(imported),
    Ok(Ok(Err(err))) => map_email_error(err, false),
    Ok(Err(_)) => email_error(
      StatusCode::INTERNAL_SERVER_ERROR,
      "import_failed",
      "The e-mail document could not be created.",
    ),
    Err(_) => email_error(
      StatusCode::GATEWAY_TIMEOUT,
      "import_outcome_unknown",
      "The e-mail import timed out. Check your workspace documents before retrying.",
    ),
  }
}

/// Convert an existing workspace `.eml` or `.msg` attachment blob into a new
/// editable workspace document without duplicating the original blob.
///
/// `POST /api/workspaces/{workspace_id}/docs/import/email/from-blob`
#[tracing::instrument(skip_all)]
pub async fn import_email_from_blob_handler(
  State(state): State<ApiState>,
  Path(workspace): Path<String>,
  headers: HeaderMap,
  body: Result<Json<EmailFromBlobBody>, JsonRejection>,
) -> Response {
  if let Err(status) = super::workspace_export::verify_same_origin_post(&state, &headers).await {
    return email_error(status, "csrf_rejected", "Cross-origin e-mail import is not allowed.");
  }
  let Ok(workspace) = Uuid::parse_str(&workspace) else {
    return email_error(
      StatusCode::BAD_REQUEST,
      "invalid_workspace",
      "The workspace identifier is invalid.",
    );
  };
  let actor = match crate::require_workspace_read_user(&state, &headers, workspace).await {
    Ok(actor) => actor,
    Err(status) => return email_error(status, "access_denied", "Access to this workspace is denied."),
  };
  let Json(req) = match body {
    Ok(json) => json,
    Err(rejection) => return map_json_rejection(rejection, false),
  };
  let filename = req.filename.trim().to_string();
  if !is_supported_email_filename(&filename) {
    return email_error(
      StatusCode::UNPROCESSABLE_ENTITY,
      "invalid_format",
      "Select a valid .eml or .msg e-mail file.",
    );
  }
  let folder_id = match parse_optional_folder_id(req.folder_id) {
    Ok(value) => value,
    Err(resp) => return resp,
  };
  let mode = match parse_optional_mode(req.mode) {
    Ok(value) => value,
    Err(resp) => return resp,
  };

  // Enforce all workspace and optional source-document ACLs BEFORE acquiring
  // an `IMPORT_PERMITS` slot so unauthorized callers cannot exhaust permits.
  let mut required_actions = vec![
    WorkspaceAction::CreateDoc,
    WorkspaceAction::BlobsRead,
    WorkspaceAction::BlobsWrite,
  ];
  if folder_id.is_some() {
    required_actions.push(WorkspaceAction::OrganizeUpdate);
  }
  if let Err(resp) = assert_workspace_actions(
    &state,
    actor,
    workspace,
    &required_actions,
    "You do not have permission to convert e-mail attachments in this workspace.",
  )
  .await
  {
    return resp;
  }
  let source_doc_id = match authorize_optional_source_doc(&state, actor, workspace, req.doc_id.as_deref()).await {
    Ok(value) => value,
    Err(resp) => return resp,
  };

  let permits = IMPORT_PERMITS.get_or_init(|| Arc::new(Semaphore::new(4)));
  let Ok(permit) = permits.clone().try_acquire_owned() else {
    return email_error(
      StatusCode::TOO_MANY_REQUESTS,
      "import_busy",
      "E-mail import is busy. Try again shortly.",
    );
  };

  let blob_key = req.blob_key;
  let task = tokio::spawn(async move {
    let _permit = permit;
    let mime_policy = effective_mime_policy(&state).await;
    let permission = state.permission_service();
    let metadata_svc = state.document_metadata_service();
    let policy_svc = state.document_metadata_policy_service();
    let service = EmailImportService {
      docs: state.doc(),
      blobs: state.blob(),
      permission: &permission,
      metadata: metadata_svc.as_ref(),
      metadata_policy: policy_svc.as_ref(),
    };
    let imported = service
      .import_from_blob(
        workspace,
        actor,
        EmailFromBlobRequest {
          blob_key,
          filename,
          folder_id,
          mode,
          source_doc_id,
        },
        &mime_policy,
      )
      .await?;
    publish_live_sync_updates(
      &state,
      workspace,
      actor,
      &imported.doc.external_id,
      &imported.sync_updates,
    )
    .await;
    Ok::<_, EmailImportError>(imported)
  });

  match tokio::time::timeout(IMPORT_TIMEOUT, task).await {
    Ok(Ok(Ok(imported))) => build_import_response(imported),
    Ok(Ok(Err(err))) => map_email_error(err, false),
    Ok(Err(_)) => email_error(
      StatusCode::INTERNAL_SERVER_ERROR,
      "import_failed",
      "The e-mail document could not be created.",
    ),
    Err(_) => email_error(
      StatusCode::GATEWAY_TIMEOUT,
      "import_outcome_unknown",
      "The e-mail import timed out. Check your workspace documents before retrying.",
    ),
  }
}

/// Bounded, zero-mutation read-only preview for a stored `.eml` or `.msg`
/// workspace attachment blob.
///
/// `POST /api/workspaces/{workspace_id}/docs/email-preview`
#[tracing::instrument(skip_all)]
pub async fn email_preview_handler(
  State(state): State<ApiState>,
  Path(workspace): Path<String>,
  headers: HeaderMap,
  body: Result<Json<EmailPreviewBody>, JsonRejection>,
) -> Response {
  if let Err(status) = super::workspace_export::verify_same_origin_post(&state, &headers).await {
    return email_error(status, "csrf_rejected", "Cross-origin e-mail preview is not allowed.");
  }
  let Ok(workspace) = Uuid::parse_str(&workspace) else {
    return email_error(
      StatusCode::BAD_REQUEST,
      "invalid_workspace",
      "The workspace identifier is invalid.",
    );
  };
  let actor = match crate::require_workspace_read_user(&state, &headers, workspace).await {
    Ok(actor) => actor,
    Err(status) => return email_error(status, "access_denied", "Access to this workspace is denied."),
  };
  let Json(req) = match body {
    Ok(json) => json,
    Err(rejection) => return map_json_rejection(rejection, true),
  };
  let filename = req.filename.trim().to_string();
  if !is_supported_email_filename(&filename) {
    return email_error(
      StatusCode::UNPROCESSABLE_ENTITY,
      "invalid_format",
      "Select a valid .eml or .msg e-mail file.",
    );
  }
  if let Err(resp) = assert_workspace_actions(
    &state,
    actor,
    workspace,
    &[WorkspaceAction::BlobsRead],
    "You do not have permission to read attachments in this workspace.",
  )
  .await
  {
    return resp;
  }
  let source_doc_id = match authorize_optional_source_doc(&state, actor, workspace, req.doc_id.as_deref()).await {
    Ok(value) => value,
    Err(resp) => return resp,
  };

  let permits = PREVIEW_PERMITS.get_or_init(|| Arc::new(Semaphore::new(4)));
  let Ok(permit) = permits.clone().try_acquire_owned() else {
    return email_error(
      StatusCode::TOO_MANY_REQUESTS,
      "preview_busy",
      "E-mail preview is busy. Try again shortly.",
    );
  };

  let blob_key = req.blob_key;
  let task = tokio::spawn(async move {
    let _permit = permit;
    let permission = state.permission_service();
    let service = EmailImportService {
      docs: state.doc(),
      blobs: state.blob(),
      permission: &permission,
      metadata: None,
      metadata_policy: None,
    };
    service
      .preview_from_blob(
        workspace,
        actor,
        EmailPreviewRequest {
          blob_key,
          filename,
          source_doc_id,
        },
      )
      .await
  });

  match tokio::time::timeout(PREVIEW_TIMEOUT, task).await {
    Ok(Ok(Ok(preview))) => (StatusCode::OK, [(header::CACHE_CONTROL, "no-store")], Json(preview)).into_response(),
    Ok(Ok(Err(err))) => map_email_error(err, true),
    Ok(Err(_)) => email_error(
      StatusCode::INTERNAL_SERVER_ERROR,
      "preview_failed",
      "The e-mail preview could not be generated.",
    ),
    Err(_) => email_error(
      StatusCode::GATEWAY_TIMEOUT,
      "preview_timeout",
      "E-mail preview timed out. Try downloading the file instead.",
    ),
  }
}

async fn read_bounded_utf8_field(
  field: &mut axum::extract::multipart::Field<'_>,
  max_bytes: usize,
  error_code: &'static str,
) -> Result<String, Response> {
  let mut data = Vec::new();
  loop {
    match field.chunk().await {
      Ok(Some(chunk)) => {
        if data.len().saturating_add(chunk.len()) > max_bytes {
          return Err(email_error(
            StatusCode::BAD_REQUEST,
            error_code,
            "The uploaded field exceeds its maximum allowed length.",
          ));
        }
        data.extend_from_slice(&chunk);
      }
      Ok(None) => break,
      Err(err) => return Err(map_multipart_error(err.status())),
    }
  }
  String::from_utf8(data).map_err(|_| {
    email_error(
      StatusCode::BAD_REQUEST,
      error_code,
      "The uploaded field contains invalid UTF-8.",
    )
  })
}
