// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Authenticated HTTP transport for native collaborative Text documents (`WordDocument`).
//!
//! Exposes:
//! - `POST /api/workspaces/{workspace_id}/docs/import/word-doc`
//! - `POST /api/workspaces/{workspace_id}/docs/import/word-doc/from-blob`
//! - `GET  /api/workspaces/{workspace_id}/docs/{guid}/export/word-doc`
//! - `GET  /api/workspaces/{workspace_id}/docs/{guid}/export/word-pdf`
//! - `GET  /api/workspaces/{workspace_id}/docs/{guid}/word-preview/meta`
//! - `GET  /api/workspaces/{workspace_id}/docs/{guid}/word-preview/pages/{pageIndex}`
//! - Pre-wired Wave 2 sub-module handlers in [`media`] and [`fields`].
//!
//! Every response enforces `Cache-Control: private, no-store`, bounded
//! semaphores + timeouts, fail-closed ACLs, and zero raw password/document
//! logging (`#[instrument(skip_all)]`).

pub mod fields;
pub mod media;

use std::sync::Arc;
use std::time::Duration;

use axum::{
  Json,
  extract::{
    Multipart, Path, Query, State,
    multipart::MultipartRejection,
    rejection::{JsonRejection, QueryRejection},
  },
  http::{HeaderMap, HeaderName, StatusCode, header},
  response::{IntoResponse, Response},
};
use myoxus_application::{
  auth::AuthError,
  doc::DocSpaceKind,
  document_metadata::{
    DocumentMetadataProjectionMode, DocumentMetadataServiceError, DocumentMetadataValidationService,
  },
  document_metadata_policy::DocumentMetadataAction,
  mime_policy::MimePolicyConfig,
  permission::{AccessController, DocResource, WorkspaceResource},
  word_doc::{
    DEFAULT_PREVIEW_DPI, MAX_PREVIEW_DPI, MIN_PREVIEW_DPI, UploadWordDocRequest, WordDocImportDiagnostics,
    WordDocImportError, WordDocLayoutError, WordDocMaterializeError, WordDocPackageSelection, WordDocPdfOptions,
    WordDocPreviewCacheKey, WordDocPreviewMeta, WordDocPreviewOptions, WordDocRenderedPagePng, WordDocServiceError,
    export_pdf_bytes, inspect_layout_metrics, register_approved_server_fonts, render_page_png, sha256_hex,
  },
};
use myoxus_domain::{
  audit::{AuditActor, AuditCategory, AuditEvent, AuditTarget},
  permission::{DocAction, WorkspaceAction},
  word_doc::{WORD_DOC_MAX_PACKAGE_BYTES, WordDocMarkupViewMode, WordDocPackageFlavor, WordDocProtectedFlags},
};
use myoxus_infrastructure::mime_policy_config::{MimePolicyFallback, resolve_mime_policy_config};
use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;
use uuid::Uuid;

use crate::{
  document_access::{authorize_workspace_document, require_workspace_read_user_or_mcp_bearer, status_from_auth_error},
  handlers::docx::{
    compute_word_doc_font_catalog_epoch, load_approved_word_doc_font_blobs, office_content_disposition,
  },
  handlers::rpc::parse_document_key_or_pseudo_not_found,
  state::ApiState,
  word_doc_mcp::publish_word_doc_lifecycle_commit,
};

/// Maximum HTTP body size for `/docs/import/word-doc` (`100 MiB + 1 KiB` multipart overhead).
pub const WORD_DOC_UPLOAD_BODY_LIMIT: usize = 104_858_624;
const MAX_PASSWORD_BYTES: usize = 1024;
const MAX_FIELD_TEXT_BYTES: usize = 256;
const MULTIPART_READ_TIMEOUT: Duration = Duration::from_secs(60);
const IMPORT_TIMEOUT: Duration = Duration::from_secs(120);
const EXPORT_TIMEOUT: Duration = Duration::from_secs(120);
const PREVIEW_TIMEOUT: Duration = Duration::from_secs(60);

/// Bounded per-server concurrency permits owned by [`ApiState`].
#[derive(Clone)]
pub struct WordDocSemaphores {
  pub upload: Arc<Semaphore>,
  pub import: Arc<Semaphore>,
  pub preview: Arc<Semaphore>,
  pub export: Arc<Semaphore>,
  /// Dedicated anonymous public semaphores preventing public traffic from
  /// starving authenticated workspace editors (`WD-04f`).
  pub public_preview: Arc<Semaphore>,
  pub public_export: Arc<Semaphore>,
}

impl Default for WordDocSemaphores {
  fn default() -> Self {
    Self {
      upload: Arc::new(Semaphore::new(4)),
      import: Arc::new(Semaphore::new(2)),
      preview: Arc::new(Semaphore::new(4)),
      export: Arc::new(Semaphore::new(2)),
      public_preview: Arc::new(Semaphore::new(2)),
      public_export: Arc::new(Semaphore::new(1)),
    }
  }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WordDocErrorBody<'a> {
  code: &'static str,
  message: &'a str,
  #[serde(skip_serializing_if = "Option::is_none")]
  missing_required_metadata_fields: Option<Vec<String>>,
}

pub(super) fn word_doc_error(status: StatusCode, code: &'static str, message: &str) -> Response {
  (
    status,
    [(header::CACHE_CONTROL, "private, no-store")],
    Json(WordDocErrorBody {
      code,
      message,
      missing_required_metadata_fields: None,
    }),
  )
    .into_response()
}

fn word_doc_metadata_blocked_error(missing_fields: Vec<String>) -> Response {
  (
    StatusCode::UNPROCESSABLE_ENTITY,
    [(header::CACHE_CONTROL, "private, no-store")],
    Json(WordDocErrorBody {
      code: "document_metadata_incomplete",
      message: "Required document metadata must be completed before exporting to PDF.",
      missing_required_metadata_fields: Some(missing_fields),
    }),
  )
    .into_response()
}

pub(super) struct AuthorizedWordDocRoute {
  pub actor_id: Uuid,
  pub workspace_id: Uuid,
  pub doc_id: Uuid,
}

/// Shared fail-closed workspace/document authorization helper for all
/// `/api/workspaces/{workspace_id}/docs/{guid}/...` WordDocument routes.
#[tracing::instrument(skip_all)]
pub(super) async fn authorize_word_doc_route(
  state: &ApiState,
  workspace: &str,
  guid: &str,
  headers: &HeaderMap,
  action: DocAction,
) -> Result<AuthorizedWordDocRoute, Response> {
  let Ok(workspace_id) = Uuid::parse_str(workspace) else {
    return Err(word_doc_error(
      StatusCode::BAD_REQUEST,
      "invalid_workspace",
      "The workspace identifier is invalid.",
    ));
  };
  let scope = match action {
    DocAction::Read => "read:docs",
    _ => "write:docs",
  };
  let actor_id = match require_workspace_read_user_or_mcp_bearer(state, headers, workspace_id, scope).await {
    Ok(actor) => actor,
    Err(status) => {
      return Err(word_doc_error(
        status,
        "access_denied",
        "Access to this workspace is denied.",
      ));
    }
  };
  let key = match parse_document_key_or_pseudo_not_found(guid) {
    Ok(key) => key,
    Err(status) => {
      return Err(word_doc_error(
        status,
        "invalid_document",
        "The document identifier is invalid.",
      ));
    }
  };
  let authorized =
    match authorize_workspace_document(state, actor_id, workspace_id, DocSpaceKind::Workspace, &key, action).await {
      Ok(auth) => auth,
      Err(cause) => {
        return Err(word_doc_error(
          status_from_auth_error(cause),
          "access_denied",
          "Access to this document is denied.",
        ));
      }
    };
  Ok(AuthorizedWordDocRoute {
    actor_id,
    workspace_id,
    doc_id: authorized.doc_id,
  })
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

pub(crate) fn map_word_doc_service_error(err: WordDocServiceError) -> Response {
  match err {
    WordDocServiceError::Import(import_err) => match import_err {
      WordDocImportError::TooLarge => word_doc_error(
        StatusCode::PAYLOAD_TOO_LARGE,
        "word_doc_too_large",
        "The Office document exceeds the 100 MiB size limit.",
      ),
      WordDocImportError::Empty => word_doc_error(
        StatusCode::UNPROCESSABLE_ENTITY,
        "empty_word_doc",
        "The uploaded Office document is empty.",
      ),
      WordDocImportError::MacroNotAllowed(_) | WordDocImportError::MimePolicyDenied(_) => word_doc_error(
        StatusCode::UNPROCESSABLE_ENTITY,
        "mime_policy_blocked",
        "This document is blocked by the server MIME or macro security policy.",
      ),
      WordDocImportError::PasswordRequired => word_doc_error(
        StatusCode::UNPROCESSABLE_ENTITY,
        "password_required",
        "This document is encrypted and requires a password.",
      ),
      WordDocImportError::InvalidPassword => word_doc_error(
        StatusCode::UNPROCESSABLE_ENTITY,
        "invalid_password",
        "The supplied password is incorrect.",
      ),
      WordDocImportError::Invalid | WordDocImportError::Conversion(_) | WordDocImportError::Seed(_) => word_doc_error(
        StatusCode::UNPROCESSABLE_ENTITY,
        "unreadable_word_doc",
        "This file could not be read as a valid Word document.",
      ),
    },
    WordDocServiceError::Materialize(mat_err) => match mat_err {
      WordDocMaterializeError::MailMerge(_) => word_doc_error(
        StatusCode::CONFLICT,
        "mail_merge_consent_required",
        "This document contains mail-merge links. Pass discardMailMerge=true to confirm exporting without external mail-merge connections.",
      ),
      WordDocMaterializeError::ExceedsMaxBytes => word_doc_error(
        StatusCode::PAYLOAD_TOO_LARGE,
        "word_doc_too_large",
        "The Word document exceeds the maximum allowed size.",
      ),
      WordDocMaterializeError::InvalidYjs(_)
      | WordDocMaterializeError::Guard(_)
      | WordDocMaterializeError::PackageRead(_)
      | WordDocMaterializeError::DocxWrite(_)
      | WordDocMaterializeError::BoundsExceeded(_)
      | WordDocMaterializeError::InvalidStructure(_)
      | WordDocMaterializeError::CommentsOverlay(_)
      | WordDocMaterializeError::Json(_) => word_doc_error(
        StatusCode::UNPROCESSABLE_ENTITY,
        "materialize_failed",
        "The Word document could not be materialized.",
      ),
    },
    WordDocServiceError::Auth(auth_err) => map_auth_error(auth_err),
  }
}

fn map_auth_error(auth_err: AuthError) -> Response {
  match auth_err {
    AuthError::StorageQuotaExceeded { .. } => word_doc_error(
      StatusCode::INSUFFICIENT_STORAGE,
      "quota_exceeded",
      "The workspace storage quota has been exceeded.",
    ),
    AuthError::InvalidInput(code) if code == "MIX_WORKBOOK_DESTINATION_UNAVAILABLE" => word_doc_error(
      StatusCode::BAD_REQUEST,
      "invalid_folder",
      "The target folder is no longer available.",
    ),
    AuthError::InvalidInput(code) => word_doc_error(StatusCode::BAD_REQUEST, "invalid_request", &code),
    other => word_doc_error(
      status_from_auth_error(other),
      "request_failed",
      "The Word document operation failed.",
    ),
  }
}

fn map_layout_error(err: WordDocLayoutError) -> Response {
  match err {
    WordDocLayoutError::PageOutOfBounds { .. } => word_doc_error(
      StatusCode::NOT_FOUND,
      "page_out_of_bounds",
      "The requested page index is out of range.",
    ),
    WordDocLayoutError::DpiOutOfRange { .. } => word_doc_error(
      StatusCode::BAD_REQUEST,
      "invalid_dpi",
      "Requested preview DPI is outside the allowed bounds.",
    ),
    WordDocLayoutError::ConversionFailed(_)
    | WordDocLayoutError::PageCapExceeded { .. }
    | WordDocLayoutError::WorkBudgetExceeded { .. }
    | WordDocLayoutError::TimeBudgetExceeded { .. }
    | WordDocLayoutError::PageSizeOutOfBounds { .. }
    | WordDocLayoutError::GeometryCapExceeded(_)
    | WordDocLayoutError::PixelBudgetExceeded { .. }
    | WordDocLayoutError::RenderFailed(_)
    | WordDocLayoutError::PdfExportFailed(_) => word_doc_error(
      StatusCode::UNPROCESSABLE_ENTITY,
      "layout_failed",
      "The Word document could not be laid out or rendered within server limits.",
    ),
  }
}

/// Deserialized password wrapper that wipes its buffer on drop.
struct SecretPassword(zeroize::Zeroizing<String>);

impl<'de> serde::Deserialize<'de> for SecretPassword {
  fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
  where
    D: serde::Deserializer<'de>,
  {
    String::deserialize(deserializer).map(|value| Self(zeroize::Zeroizing::new(value)))
  }
}

enum MultipartReadError {
  TooLarge,
  Read,
}

fn map_multipart_err(err: axum::extract::multipart::MultipartError) -> MultipartReadError {
  if err.status() == StatusCode::PAYLOAD_TOO_LARGE {
    MultipartReadError::TooLarge
  } else {
    MultipartReadError::Read
  }
}

async fn read_capped_multipart_bytes(
  mut field: axum::extract::multipart::Field<'_>,
  max_bytes: usize,
) -> Result<Vec<u8>, MultipartReadError> {
  let mut out = Vec::new();
  while let Some(chunk) = field.chunk().await.map_err(map_multipart_err)? {
    if out.len().saturating_add(chunk.len()) > max_bytes {
      return Err(MultipartReadError::TooLarge);
    }
    out.extend_from_slice(&chunk);
  }
  Ok(out)
}

async fn read_capped_multipart_text(
  field: axum::extract::multipart::Field<'_>,
  max_bytes: usize,
) -> Result<String, MultipartReadError> {
  let bytes = read_capped_multipart_bytes(field, max_bytes).await?;
  String::from_utf8(bytes).map_err(|_| MultipartReadError::Read)
}

async fn read_capped_multipart_password(
  mut field: axum::extract::multipart::Field<'_>,
  max_bytes: usize,
) -> Result<zeroize::Zeroizing<String>, MultipartReadError> {
  let mut buf = zeroize::Zeroizing::new(Vec::new());
  while let Some(chunk) = field.chunk().await.map_err(map_multipart_err)? {
    if buf.len().saturating_add(chunk.len()) > max_bytes {
      return Err(MultipartReadError::TooLarge);
    }
    buf.extend_from_slice(&chunk);
  }
  let raw = std::mem::take(&mut *buf);
  match String::from_utf8(raw) {
    Ok(text) => Ok(zeroize::Zeroizing::new(text)),
    Err(err) => {
      let mut invalid = err.into_bytes();
      zeroize::Zeroize::zeroize(&mut invalid);
      Err(MultipartReadError::Read)
    }
  }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WordDocImportResponse {
  id: String,
  title: String,
  package_flavor: &'static str,
  protected_flags: WordDocProtectedFlags,
  diagnostics: WordDocImportDiagnostics,
}

fn created_word_doc_response(created: myoxus_application::word_doc::CreatedWordDoc) -> Response {
  let body = WordDocImportResponse {
    id: created.commit.document.external_id,
    title: created.commit.document.title,
    package_flavor: created.package_flavor.as_str(),
    protected_flags: created.protected_flags,
    diagnostics: created.diagnostics,
  };
  (
    StatusCode::CREATED,
    [(header::CACHE_CONTROL, "private, no-store")],
    Json(body),
  )
    .into_response()
}

/// `POST /api/workspaces/{workspace_id}/docs/import/word-doc`
///
/// Multipart upload creating a native `WordDocument` (`<= 100 MiB`), enforcing
/// `WorkspaceAction::CreateDoc`, live `MimePolicyConfig` pre- and post-decryption,
/// and dedicated bounded upload + import semaphores.
#[tracing::instrument(skip_all)]
pub async fn import_word_doc_handler(
  State(state): State<ApiState>,
  Path(workspace): Path<String>,
  headers: HeaderMap,
  multipart: Result<Multipart, MultipartRejection>,
) -> Response {
  let Ok(workspace_id) = Uuid::parse_str(&workspace) else {
    return word_doc_error(
      StatusCode::BAD_REQUEST,
      "invalid_workspace",
      "The workspace identifier is invalid.",
    );
  };
  let actor_id = match crate::require_workspace_read_user(&state, &headers, workspace_id).await {
    Ok(actor) => actor,
    Err(status) => {
      return word_doc_error(status, "access_denied", "Access to this workspace is denied.");
    }
  };
  let mut multipart = match multipart {
    Ok(multipart) => multipart,
    Err(rejection) => {
      return word_doc_error(
        rejection.status(),
        "invalid_upload",
        "Select one Office document (.docx, .docm, .dotx, .dotm, .doc, .odt, .fodt, or .rtf).",
      );
    }
  };
  if let Err(cause) = state
    .permission_service()
    .assert(
      &WorkspaceResource {
        user_id: actor_id,
        workspace_id,
      },
      WorkspaceAction::CreateDoc,
    )
    .await
  {
    return word_doc_error(
      status_from_auth_error(cause),
      "create_denied",
      "You cannot create documents in this workspace.",
    );
  }

  let Ok(upload_permit) = state.word_doc_semaphores().upload.clone().try_acquire_owned() else {
    return word_doc_error(
      StatusCode::TOO_MANY_REQUESTS,
      "import_busy",
      "Word document import is busy. Try again shortly.",
    );
  };

  let parsed_form = tokio::time::timeout(MULTIPART_READ_TIMEOUT, async {
    let mut file: Option<(String, String, Vec<u8>)> = None;
    let mut password: Option<zeroize::Zeroizing<String>> = None;
    let mut folder_id: Option<String> = None;
    let mut title_override: Option<String> = None;
    let mut instantiate_template: Option<bool> = None;
    loop {
      let field = match multipart.next_field().await {
        Ok(field) => field,
        Err(err) if err.status() == StatusCode::PAYLOAD_TOO_LARGE => {
          return Err(word_doc_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "word_doc_too_large",
            "The Office document exceeds the 100 MiB size limit.",
          ));
        }
        Err(_) => {
          return Err(word_doc_error(
            StatusCode::BAD_REQUEST,
            "invalid_upload",
            "The uploaded document could not be read.",
          ));
        }
      };
      let Some(field) = field else {
        break;
      };
      match field.name() {
        Some("file") if file.is_none() => {
          let filename = field.file_name().unwrap_or("").to_string();
          let content_type = field.content_type().unwrap_or("").to_string();
          match read_capped_multipart_bytes(field, WORD_DOC_MAX_PACKAGE_BYTES as usize).await {
            Ok(bytes) => file = Some((filename, content_type, bytes)),
            Err(MultipartReadError::TooLarge) => {
              return Err(word_doc_error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "word_doc_too_large",
                "The Office document exceeds the 100 MiB size limit.",
              ));
            }
            Err(MultipartReadError::Read) => {
              return Err(word_doc_error(
                StatusCode::BAD_REQUEST,
                "invalid_upload",
                "The uploaded document could not be read.",
              ));
            }
          }
        }
        Some("password") if password.is_none() => {
          match read_capped_multipart_password(field, MAX_PASSWORD_BYTES).await {
            Ok(pw) => password = Some(pw),
            Err(MultipartReadError::TooLarge) => {
              return Err(word_doc_error(
                StatusCode::BAD_REQUEST,
                "invalid_password",
                "The supplied password is too long.",
              ));
            }
            Err(MultipartReadError::Read) => {
              return Err(word_doc_error(
                StatusCode::BAD_REQUEST,
                "invalid_upload",
                "The supplied password could not be read.",
              ));
            }
          }
        }
        Some("folderId") | Some("folder_id") if folder_id.is_none() => {
          match read_capped_multipart_text(field, MAX_FIELD_TEXT_BYTES).await {
            Ok(value) => {
              let trimmed = value.trim();
              if !trimmed.is_empty() {
                folder_id = Some(trimmed.to_string());
              }
            }
            Err(_) => {
              return Err(word_doc_error(
                StatusCode::BAD_REQUEST,
                "invalid_upload",
                "The folder identifier is invalid.",
              ));
            }
          }
        }
        Some("title") if title_override.is_none() => {
          match read_capped_multipart_text(field, MAX_FIELD_TEXT_BYTES).await {
            Ok(value) => {
              let trimmed = value.trim();
              if !trimmed.is_empty() {
                title_override = Some(trimmed.to_string());
              }
            }
            Err(_) => {
              return Err(word_doc_error(
                StatusCode::BAD_REQUEST,
                "invalid_upload",
                "The title override is invalid.",
              ));
            }
          }
        }
        Some("instantiateTemplate") | Some("instantiate_template") if instantiate_template.is_none() => {
          match read_capped_multipart_text(field, 16).await {
            Ok(value) => match value.trim().to_ascii_lowercase().as_str() {
              "true" | "1" => instantiate_template = Some(true),
              "false" | "0" | "" => instantiate_template = Some(false),
              _ => {
                return Err(word_doc_error(
                  StatusCode::BAD_REQUEST,
                  "invalid_upload",
                  "The instantiateTemplate flag must be a boolean.",
                ));
              }
            },
            Err(_) => {
              return Err(word_doc_error(
                StatusCode::BAD_REQUEST,
                "invalid_upload",
                "The instantiateTemplate flag is invalid.",
              ));
            }
          }
        }
        _ => {}
      }
    }
    Ok((
      file,
      password,
      folder_id,
      title_override,
      instantiate_template.unwrap_or(false),
    ))
  })
  .await;
  drop(upload_permit);

  let (file, password, folder_id, title_override, instantiate_template) = match parsed_form {
    Ok(Ok(parts)) => parts,
    Ok(Err(resp)) => return resp,
    Err(_) => {
      return word_doc_error(
        StatusCode::REQUEST_TIMEOUT,
        "upload_timeout",
        "Uploading the Word document timed out.",
      );
    }
  };
  let Some((filename, declared_mime, bytes)) = file else {
    return word_doc_error(
      StatusCode::BAD_REQUEST,
      "missing_file",
      "An Office document file field is required.",
    );
  };

  let Ok(import_permit) = state.word_doc_semaphores().import.clone().try_acquire_owned() else {
    return word_doc_error(
      StatusCode::TOO_MANY_REQUESTS,
      "import_busy",
      "Word document import is busy. Try again shortly.",
    );
  };
  let mime_policy = effective_mime_policy(&state).await;
  let service = state.word_doc_service();
  // Retain semaphore ownership inside a spawned task so an HTTP timeout cannot
  // release the permit while CPU-bound import work is still running.
  let task = tokio::spawn(async move {
    let _permit = import_permit;
    let request = UploadWordDocRequest {
      filename,
      declared_mime,
      bytes,
      title: title_override,
      folder_id,
      password,
      doc_kind: None,
    };
    if instantiate_template {
      service
        .instantiate_dotx_bytes(workspace_id, actor_id, request, &mime_policy)
        .await
    } else {
      service.upload(workspace_id, actor_id, request, &mime_policy).await
    }
  });

  match tokio::time::timeout(IMPORT_TIMEOUT, task).await {
    Ok(Ok(Ok(created))) => {
      publish_word_doc_lifecycle_commit(&state, workspace_id, actor_id, &created.commit).await;
      created_word_doc_response(created)
    }
    Ok(Ok(Err(err))) => map_word_doc_service_error(err),
    Ok(Err(_)) => word_doc_error(
      StatusCode::INTERNAL_SERVER_ERROR,
      "import_failed",
      "Word document import worker failed.",
    ),
    Err(_) => word_doc_error(
      StatusCode::GATEWAY_TIMEOUT,
      "import_timeout",
      "Importing the Word document timed out.",
    ),
  }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WordDocFromBlobRequest {
  blob_key: String,
  filename: String,
  #[serde(default)]
  declared_mime: Option<String>,
  #[serde(default)]
  password: Option<SecretPassword>,
  #[serde(default)]
  folder_id: Option<String>,
  #[serde(default)]
  title: Option<String>,
  #[serde(default)]
  source_doc_id: Option<String>,
}

/// `POST /api/workspaces/{workspace_id}/docs/import/word-doc/from-blob`
///
/// Promotes an existing workspace attachment blob into a standalone native
/// `WordDocument` stored under `StorageObjectNamespace::WordDocPackages`.
#[tracing::instrument(skip_all)]
pub async fn import_word_doc_from_blob_handler(
  State(state): State<ApiState>,
  Path(workspace): Path<String>,
  headers: HeaderMap,
  payload: Result<Json<WordDocFromBlobRequest>, JsonRejection>,
) -> Response {
  let Ok(workspace_id) = Uuid::parse_str(&workspace) else {
    return word_doc_error(
      StatusCode::BAD_REQUEST,
      "invalid_workspace",
      "The workspace identifier is invalid.",
    );
  };
  let actor_id = match crate::require_workspace_read_user(&state, &headers, workspace_id).await {
    Ok(actor) => actor,
    Err(status) => {
      return word_doc_error(status, "access_denied", "Access to this workspace is denied.");
    }
  };
  let Json(req) = match payload {
    Ok(json) => json,
    Err(rejection) => {
      let status = rejection.status();
      let code = if status == StatusCode::PAYLOAD_TOO_LARGE {
        "payload_too_large"
      } else {
        "invalid_request"
      };
      return word_doc_error(status, code, "Invalid promotion payload.");
    }
  };
  if req.password.as_ref().is_some_and(|pw| pw.0.len() > MAX_PASSWORD_BYTES) {
    return word_doc_error(
      StatusCode::BAD_REQUEST,
      "invalid_password",
      "The supplied password is too long.",
    );
  }
  let ws_resource = WorkspaceResource {
    user_id: actor_id,
    workspace_id,
  };
  if let Err(cause) = state
    .permission_service()
    .assert(&ws_resource, WorkspaceAction::CreateDoc)
    .await
  {
    return word_doc_error(
      status_from_auth_error(cause),
      "create_denied",
      "You cannot create documents in this workspace.",
    );
  }
  if let Err(cause) = state
    .permission_service()
    .assert(&ws_resource, WorkspaceAction::BlobsRead)
    .await
  {
    return word_doc_error(
      status_from_auth_error(cause),
      "access_denied",
      "You cannot read workspace attachments.",
    );
  }
  let folder_id = req.folder_id.and_then(|f| {
    let trimmed = f.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
  });
  let title_override = req.title.and_then(|t| {
    let trimmed = t.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
  });
  let source_doc_id = match req.source_doc_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
    None => None,
    Some(raw) => {
      let key = match parse_document_key_or_pseudo_not_found(raw) {
        Ok(k) => k,
        Err(status) => {
          return word_doc_error(status, "invalid_document", "The source document identifier is invalid.");
        }
      };
      match authorize_workspace_document(
        &state,
        actor_id,
        workspace_id,
        DocSpaceKind::Workspace,
        &key,
        DocAction::Read,
      )
      .await
      {
        Ok(auth) => Some(auth.doc_id),
        Err(cause) => {
          return word_doc_error(
            status_from_auth_error(cause),
            "access_denied",
            "Access to the source document is denied.",
          );
        }
      }
    }
  };
  let Ok(import_permit) = state.word_doc_semaphores().import.clone().try_acquire_owned() else {
    return word_doc_error(
      StatusCode::TOO_MANY_REQUESTS,
      "import_busy",
      "Word document import is busy. Try again shortly.",
    );
  };

  let mime_policy = effective_mime_policy(&state).await;
  let service = state.word_doc_service();
  let declared_mime = req.declared_mime.unwrap_or_default();
  let password = req.password.map(|p| p.0);
  let blob_key = req.blob_key;
  let filename = req.filename;

  let task = tokio::spawn(async move {
    let _permit = import_permit;
    service
      .promote_blob(
        workspace_id,
        actor_id,
        &blob_key,
        &filename,
        &declared_mime,
        title_override,
        folder_id,
        password,
        source_doc_id,
        &mime_policy,
      )
      .await
  });

  match tokio::time::timeout(IMPORT_TIMEOUT, task).await {
    Ok(Ok(Ok(created))) => {
      publish_word_doc_lifecycle_commit(&state, workspace_id, actor_id, &created.commit).await;
      created_word_doc_response(created)
    }
    Ok(Ok(Err(err))) => map_word_doc_service_error(err),
    Ok(Err(_)) => word_doc_error(
      StatusCode::INTERNAL_SERVER_ERROR,
      "import_failed",
      "Word document promotion worker failed.",
    ),
    Err(_) => word_doc_error(
      StatusCode::GATEWAY_TIMEOUT,
      "import_timeout",
      "Promoting the attachment into a Word document timed out.",
    ),
  }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportWordDocQuery {
  #[serde(default)]
  selection: Option<String>,
  #[serde(default)]
  history_id: Option<i64>,
  #[serde(default)]
  discard_mail_merge: bool,
}

fn parse_package_selection(
  selection: Option<&str>,
  history_id: Option<i64>,
) -> Result<WordDocPackageSelection, Response> {
  match selection.map(str::trim).filter(|s| !s.is_empty()) {
    None | Some("current") => Ok(WordDocPackageSelection::Current),
    Some("original") => Ok(WordDocPackageSelection::Original),
    Some("history") => match history_id {
      Some(id) if id > 0 => Ok(WordDocPackageSelection::History(id)),
      _ => Err(word_doc_error(
        StatusCode::BAD_REQUEST,
        "invalid_history_id",
        "selection=history requires a positive historyId.",
      )),
    },
    _ => Err(word_doc_error(
      StatusCode::BAD_REQUEST,
      "invalid_selection",
      "selection must be one of original, current, or history.",
    )),
  }
}

fn flavor_mime_and_ext(flavor: WordDocPackageFlavor) -> (&'static str, &'static str) {
  match flavor {
    WordDocPackageFlavor::Docx => (
      "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
      "docx",
    ),
    WordDocPackageFlavor::Docm => ("application/vnd.ms-word.document.macroEnabled.12", "docm"),
    WordDocPackageFlavor::Dotx => (
      "application/vnd.openxmlformats-officedocument.wordprocessingml.template",
      "dotx",
    ),
    WordDocPackageFlavor::Dotm => ("application/vnd.ms-word.template.macroEnabled.12", "dotm"),
  }
}

/// `GET /api/workspaces/{workspace_id}/docs/{guid}/export/word-doc`
#[tracing::instrument(skip_all)]
pub async fn export_word_doc_handler(
  State(state): State<ApiState>,
  Path((workspace, guid)): Path<(String, String)>,
  query: Result<Query<ExportWordDocQuery>, QueryRejection>,
  headers: HeaderMap,
) -> Response {
  let auth = match authorize_word_doc_route(&state, &workspace, &guid, &headers, DocAction::Read).await {
    Ok(auth) => auth,
    Err(resp) => return resp,
  };
  let Query(query) = match query {
    Ok(q) => q,
    Err(_) => {
      return word_doc_error(
        StatusCode::BAD_REQUEST,
        "invalid_query",
        "Invalid Word export query parameters.",
      );
    }
  };
  let selection = match parse_package_selection(query.selection.as_deref(), query.history_id) {
    Ok(sel) => sel,
    Err(resp) => return resp,
  };
  let Ok(export_permit) = state.word_doc_semaphores().export.clone().try_acquire_owned() else {
    return word_doc_error(
      StatusCode::TOO_MANY_REQUESTS,
      "export_busy",
      "Word document export is busy. Try again shortly.",
    );
  };
  let source = DocResource {
    user_id: auth.actor_id,
    workspace_id: auth.workspace_id,
    doc_id: auth.doc_id,
  };
  let service = state.word_doc_service();
  let discard_mail_merge = query.discard_mail_merge;
  let task = tokio::spawn(async move {
    let _permit = export_permit;
    service
      .export_package_bytes(&source, selection, discard_mail_merge, None)
      .await
  });

  let (record, bytes) = match tokio::time::timeout(EXPORT_TIMEOUT, task).await {
    Ok(Ok(Ok(out))) => out,
    Ok(Ok(Err(err))) => return map_word_doc_service_error(err),
    Ok(Err(_)) => {
      return word_doc_error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "export_failed",
        "Word export worker failed.",
      );
    }
    Err(_) => {
      return word_doc_error(
        StatusCode::GATEWAY_TIMEOUT,
        "export_timeout",
        "Exporting the Word document timed out.",
      );
    }
  };
  // Post-export read re-verification before releasing bytes.
  let post_source = DocResource {
    user_id: auth.actor_id,
    workspace_id: auth.workspace_id,
    doc_id: auth.doc_id,
  };
  if let Err(cause) = state.permission_service().assert(&post_source, DocAction::Read).await {
    return word_doc_error(
      status_from_auth_error(cause),
      "access_denied",
      "Access to this document is denied.",
    );
  }
  let (content_type, ext) = flavor_mime_and_ext(record.selected_package.package_flavor);
  (
    [
      (header::CONTENT_TYPE, content_type.to_string()),
      (
        header::CONTENT_DISPOSITION,
        office_content_disposition(&record.title, ext),
      ),
      (header::CACHE_CONTROL, "private, no-store".to_string()),
      (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
      (
        HeaderName::from_static("x-myoxus-word-doc-flavor"),
        record.selected_package.package_flavor.as_str().to_string(),
      ),
      (
        HeaderName::from_static("x-myoxus-word-doc-edited"),
        if record.edited { "true" } else { "false" }.to_string(),
      ),
    ],
    bytes,
  )
    .into_response()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WordRenderQuery {
  #[serde(default)]
  markup_mode: Option<String>,
  #[serde(default)]
  show_comments: bool,
  #[serde(default)]
  dpi: Option<f32>,
}

fn parse_markup_mode(raw: Option<&str>) -> Result<WordDocMarkupViewMode, Response> {
  match raw.map(str::trim).filter(|s| !s.is_empty()) {
    None => Ok(WordDocMarkupViewMode::AllMarkup),
    Some(value) => match value.to_ascii_lowercase().as_str() {
      "all" | "all_markup" | "allmarkup" | "all-markup" => Ok(WordDocMarkupViewMode::AllMarkup),
      "simple" | "simple_markup" | "simplemarkup" | "simple-markup" => Ok(WordDocMarkupViewMode::SimpleMarkup),
      "no_markup" | "nomarkup" | "no-markup" => Ok(WordDocMarkupViewMode::NoMarkup),
      "original" => Ok(WordDocMarkupViewMode::Original),
      _ => Err(word_doc_error(
        StatusCode::BAD_REQUEST,
        "invalid_markup_mode",
        "markupMode must be one of all_markup, simple_markup, no_markup, or original.",
      )),
    },
  }
}

/// `GET /api/workspaces/{workspace_id}/docs/{guid}/export/word-pdf`
///
/// Audited native WordCraft PDF export enforcing:
/// 1. `DocAction::Read` (pre- and post-render),
/// 2. `DocumentMetadataValidationService::validate(..., ExportPdf)` fail-closed,
/// 3. Central approved server font registration (zero OS font scan, zero `.odttf` execution),
/// 4. Durable document `AuditRecorder` event (never minting synthetic `pdf_export_jobs` rows).
/// Audited native WordCraft PDF rendering shared by the single-document PDF
/// endpoint and multi-document selection ZIP exports (`WD-04c`).
#[tracing::instrument(skip_all, fields(workspace_id = %workspace_id, doc_id = %doc_id))]
pub(crate) async fn render_word_pdf_authorized(
  state: &ApiState,
  actor_id: Uuid,
  workspace_id: Uuid,
  doc_id: Uuid,
  markup_mode: WordDocMarkupViewMode,
  show_comments: bool,
) -> Result<(Vec<u8>, String), Response> {
  // Verify the document is an existing WordDocument before metadata validation.
  let source = DocResource {
    user_id: actor_id,
    workspace_id,
    doc_id,
  };
  let service = state.word_doc_service();
  if let Err(err) = service.read_record(&source, WordDocPackageSelection::Current).await {
    return Err(map_auth_error(err));
  }

  // Enforce DocumentMetadataValidationService::validate(..., ExportPdf) fail-closed.
  let (Some(policy_repo), Some(metadata_service)) =
    (state.document_metadata_policy_repo(), state.document_metadata_service())
  else {
    return Err(word_doc_error(
      StatusCode::SERVICE_UNAVAILABLE,
      "metadata_validation_unavailable",
      "Document metadata validation is not configured on this server.",
    ));
  };
  let definitions = match policy_repo.list_metadata_field_definitions().await {
    Ok(defs) => defs,
    Err(_) => {
      return Err(word_doc_error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "metadata_validation_failed",
        "Document metadata policy could not be loaded.",
      ));
    }
  };
  let projection = match metadata_service
    .get_projection(doc_id, workspace_id, DocumentMetadataProjectionMode::MyoxusNative)
    .await
  {
    Ok(proj) => proj,
    Err(DocumentMetadataServiceError::NotFound) => {
      return Err(word_doc_error(
        StatusCode::NOT_FOUND,
        "not_found",
        "The document is not available in this workspace.",
      ));
    }
    Err(_) => {
      return Err(word_doc_error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "metadata_validation_failed",
        "Document metadata projection could not be loaded.",
      ));
    }
  };
  let validation =
    DocumentMetadataValidationService::new().validate(&definitions, &projection, DocumentMetadataAction::ExportPdf);
  if !validation.valid() {
    return Err(word_doc_metadata_blocked_error(
      validation.missing_required_metadata_fields,
    ));
  }

  let Ok(export_permit) = state.word_doc_semaphores().export.clone().try_acquire_owned() else {
    return Err(word_doc_error(
      StatusCode::TOO_MANY_REQUESTS,
      "export_busy",
      "Word PDF export is busy. Try again shortly.",
    ));
  };

  let state_clone = state.clone();
  let source_for_task = DocResource {
    user_id: actor_id,
    workspace_id,
    doc_id,
  };

  let task = tokio::spawn(async move {
    let _permit = export_permit;
    let (approved_fonts, _all_fonts_ok) = load_approved_word_doc_font_blobs(&state_clone).await;
    let (record, doc) = service
      .load_word_model(&source_for_task, WordDocPackageSelection::Current, None)
      .await
      .map_err(map_word_doc_service_error)?;
    let title = record.title.clone();
    let pdf_opts = WordDocPdfOptions {
      markup_mode,
      show_comments,
      title: Some(title.clone()),
      author: None,
      tagged: true,
    };
    let pdf_bytes = tokio::task::spawn_blocking(move || {
      let _ = register_approved_server_fonts(&approved_fonts);
      export_pdf_bytes(&doc, &pdf_opts)
    })
    .await
    .map_err(|_| {
      word_doc_error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "export_failed",
        "PDF rendering worker failed.",
      )
    })?
    .map_err(map_layout_error)?;

    // Re-verify document read ACL immediately before releasing bytes.
    if let Err(cause) = state_clone
      .permission_service()
      .assert(&source_for_task, DocAction::Read)
      .await
    {
      return Err(word_doc_error(
        status_from_auth_error(cause),
        "access_denied",
        "Access to this document is denied.",
      ));
    }
    Ok((pdf_bytes, title))
  });

  let (pdf_bytes, title) = match tokio::time::timeout(EXPORT_TIMEOUT, task).await {
    Ok(Ok(Ok(out))) => out,
    Ok(Ok(Err(resp))) => return Err(resp),
    Ok(Err(_)) => {
      return Err(word_doc_error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "export_failed",
        "Word PDF export worker failed.",
      ));
    }
    Err(_) => {
      return Err(word_doc_error(
        StatusCode::GATEWAY_TIMEOUT,
        "export_timeout",
        "Exporting the Word document to PDF timed out.",
      ));
    }
  };

  // Durable document audit event (strictly without minting `pdf_export_jobs`).
  state
    .audit_recorder()
    .record(AuditEvent::mutation(
      "word_doc.pdf_exported",
      AuditCategory::Document,
      Some(AuditTarget::entity("document", doc_id, Some(title.clone()))),
      AuditActor::user(actor_id, None),
      None,
      Some(serde_json::json!({
        "workspaceId": workspace_id,
        "markupMode": markup_mode.as_str(),
        "showComments": show_comments,
        "bytes": pdf_bytes.len(),
      })),
    ))
    .await;

  Ok((pdf_bytes, title))
}

#[tracing::instrument(skip_all)]
pub async fn export_word_pdf_handler(
  State(state): State<ApiState>,
  Path((workspace, guid)): Path<(String, String)>,
  query: Result<Query<WordRenderQuery>, QueryRejection>,
  headers: HeaderMap,
) -> Response {
  let auth = match authorize_word_doc_route(&state, &workspace, &guid, &headers, DocAction::Read).await {
    Ok(auth) => auth,
    Err(resp) => return resp,
  };
  let Query(query) = match query {
    Ok(q) => q,
    Err(_) => {
      return word_doc_error(
        StatusCode::BAD_REQUEST,
        "invalid_query",
        "Invalid Word PDF query parameters.",
      );
    }
  };
  let markup_mode = match parse_markup_mode(query.markup_mode.as_deref()) {
    Ok(mode) => mode,
    Err(resp) => return resp,
  };
  let (pdf_bytes, title) = match render_word_pdf_authorized(
    &state,
    auth.actor_id,
    auth.workspace_id,
    auth.doc_id,
    markup_mode,
    query.show_comments,
  )
  .await
  {
    Ok(out) => out,
    Err(resp) => return resp,
  };

  (
    [
      (header::CONTENT_TYPE, "application/pdf".to_string()),
      (header::CONTENT_DISPOSITION, office_content_disposition(&title, "pdf")),
      (header::CACHE_CONTROL, "private, no-store".to_string()),
      (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
    ],
    pdf_bytes,
  )
    .into_response()
}

struct PreviewSnapshot {
  key: WordDocPreviewCacheKey,
  record: myoxus_application::word_doc::WordDocStoredRecord,
  yjs_bytes: Vec<u8>,
}

/// Capture ONE consistent `(record, yjs_bytes)` snapshot and derive the strict
/// preview cache key using DB-only font catalog metadata (zero font-binary I/O
/// on cache hits and zero TOCTOU drift between key derivation and render).
async fn capture_preview_snapshot(
  state: &ApiState,
  source: &DocResource,
  markup_mode: WordDocMarkupViewMode,
  show_comments: bool,
) -> Result<PreviewSnapshot, Response> {
  let service = state.word_doc_service();
  let record = service
    .read_record(source, WordDocPackageSelection::Current)
    .await
    .map_err(map_auth_error)?;
  let yjs_bytes = state
    .doc()
    .load
    .load_full_doc(source.workspace_id, source.doc_id)
    .await
    .map_err(|cause| {
      word_doc_error(
        status_from_auth_error(cause),
        "load_failed",
        "The document state could not be loaded.",
      )
    })?;
  let content_revision_sha256 = sha256_hex(&yjs_bytes);
  let head_package_sha256_if_unedited = if record.edited {
    None
  } else {
    Some(hex::encode(record.selected_package.package_sha256))
  };
  let font_catalog_epoch = compute_word_doc_font_catalog_epoch(state).await;
  // Comments overlay revision key (WD-10b will populate live Postgres revision when shown).
  let comments_revision_if_shown = show_comments.then(|| "0".to_string());
  let key = WordDocPreviewCacheKey::for_meta(
    source.workspace_id,
    source.doc_id,
    &record.title,
    content_revision_sha256,
    head_package_sha256_if_unedited,
    markup_mode,
    show_comments,
    comments_revision_if_shown,
    font_catalog_epoch,
  );
  Ok(PreviewSnapshot { key, record, yjs_bytes })
}

/// `GET /api/workspaces/{workspace_id}/docs/{guid}/word-preview/meta`
#[tracing::instrument(skip_all)]
pub async fn word_preview_meta_handler(
  State(state): State<ApiState>,
  Path((workspace, guid)): Path<(String, String)>,
  query: Result<Query<WordRenderQuery>, QueryRejection>,
  headers: HeaderMap,
) -> Response {
  let auth = match authorize_word_doc_route(&state, &workspace, &guid, &headers, DocAction::Read).await {
    Ok(auth) => auth,
    Err(resp) => return resp,
  };
  let Query(query) = match query {
    Ok(q) => q,
    Err(_) => {
      return word_doc_error(
        StatusCode::BAD_REQUEST,
        "invalid_query",
        "Invalid Word preview query parameters.",
      );
    }
  };
  let markup_mode = match parse_markup_mode(query.markup_mode.as_deref()) {
    Ok(mode) => mode,
    Err(resp) => return resp,
  };
  let source = DocResource {
    user_id: auth.actor_id,
    workspace_id: auth.workspace_id,
    doc_id: auth.doc_id,
  };
  let snapshot = match capture_preview_snapshot(&state, &source, markup_mode, query.show_comments).await {
    Ok(v) => v,
    Err(resp) => return resp,
  };

  let cache = state.word_doc_preview_cache();
  if let Some(hit) = cache.get_meta(&snapshot.key) {
    if let Err(cause) = state.permission_service().assert(&source, DocAction::Read).await {
      return word_doc_error(
        status_from_auth_error(cause),
        "access_denied",
        "Access to this document is denied.",
      );
    }
    return (
      StatusCode::OK,
      [(header::CACHE_CONTROL, "private, no-store")],
      Json((*hit).clone()),
    )
      .into_response();
  }

  let Ok(preview_permit) = state.word_doc_semaphores().preview.clone().try_acquire_owned() else {
    return word_doc_error(
      StatusCode::TOO_MANY_REQUESTS,
      "preview_busy",
      "Word preview rendering is busy. Try again shortly.",
    );
  };
  let state_for_task = state.clone();
  let service = state.word_doc_service();
  let source_for_task = DocResource {
    user_id: auth.actor_id,
    workspace_id: auth.workspace_id,
    doc_id: auth.doc_id,
  };
  let key_for_cache = snapshot.key.clone();
  let key_for_task = snapshot.key;
  let record = snapshot.record;
  let yjs_bytes = snapshot.yjs_bytes;
  let show_comments = query.show_comments;

  let task = tokio::spawn(async move {
    let _permit = preview_permit;
    let (approved_fonts, all_fonts_ok) = load_approved_word_doc_font_blobs(&state_for_task).await;
    let load_raw = !record.edited;
    let title = record.title.clone();
    let doc = service
      .load_word_model_from_snapshot(&source_for_task, &record, load_raw, yjs_bytes, None)
      .await
      .map_err(map_word_doc_service_error)?;
    let metrics = tokio::task::spawn_blocking(move || {
      let _ = register_approved_server_fonts(&approved_fonts);
      inspect_layout_metrics(&doc, markup_mode, show_comments)
    })
    .await
    .map_err(|_| {
      word_doc_error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "preview_failed",
        "Preview layout worker failed.",
      )
    })?
    .map_err(map_layout_error)?;
    Ok((
      Arc::new(WordDocPreviewMeta::from_layout(title, metrics, &key_for_task)),
      all_fonts_ok,
    ))
  });

  let (meta, all_fonts_ok) = match tokio::time::timeout(PREVIEW_TIMEOUT, task).await {
    Ok(Ok(Ok(out))) => out,
    Ok(Ok(Err(resp))) => return resp,
    Ok(Err(_)) => {
      return word_doc_error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "preview_failed",
        "Preview layout worker failed.",
      );
    }
    Err(_) => {
      return word_doc_error(
        StatusCode::GATEWAY_TIMEOUT,
        "preview_timeout",
        "Generating Word preview metadata timed out.",
      );
    }
  };
  if all_fonts_ok {
    cache.insert_meta(key_for_cache, meta.clone());
  }
  if let Err(cause) = state.permission_service().assert(&source, DocAction::Read).await {
    return word_doc_error(
      status_from_auth_error(cause),
      "access_denied",
      "Access to this document is denied.",
    );
  }
  (
    StatusCode::OK,
    [(header::CACHE_CONTROL, "private, no-store")],
    Json((*meta).clone()),
  )
    .into_response()
}

/// `GET /api/workspaces/{workspace_id}/docs/{guid}/word-preview/pages/{pageIndex}`
#[tracing::instrument(skip_all)]
pub async fn word_preview_page_handler(
  State(state): State<ApiState>,
  Path((workspace, guid, raw_page_index)): Path<(String, String, String)>,
  query: Result<Query<WordRenderQuery>, QueryRejection>,
  headers: HeaderMap,
) -> Response {
  let auth = match authorize_word_doc_route(&state, &workspace, &guid, &headers, DocAction::Read).await {
    Ok(auth) => auth,
    Err(resp) => return resp,
  };
  let Ok(page_index) = raw_page_index.parse::<usize>() else {
    return word_doc_error(
      StatusCode::BAD_REQUEST,
      "invalid_page_index",
      "pageIndex must be a non-negative integer.",
    );
  };
  let Query(query) = match query {
    Ok(q) => q,
    Err(_) => {
      return word_doc_error(
        StatusCode::BAD_REQUEST,
        "invalid_query",
        "Invalid Word preview query parameters.",
      );
    }
  };
  let markup_mode = match parse_markup_mode(query.markup_mode.as_deref()) {
    Ok(mode) => mode,
    Err(resp) => return resp,
  };
  let dpi = query.dpi.unwrap_or(DEFAULT_PREVIEW_DPI);
  if !dpi.is_finite() || !(MIN_PREVIEW_DPI..=MAX_PREVIEW_DPI).contains(&dpi) {
    return word_doc_error(
      StatusCode::BAD_REQUEST,
      "invalid_dpi",
      "Requested preview DPI is outside the allowed bounds (36..=300).",
    );
  }

  let source = DocResource {
    user_id: auth.actor_id,
    workspace_id: auth.workspace_id,
    doc_id: auth.doc_id,
  };
  let snapshot = match capture_preview_snapshot(&state, &source, markup_mode, query.show_comments).await {
    Ok(v) => v,
    Err(resp) => return resp,
  };
  let page_key = snapshot.key.for_page(page_index, dpi);

  let cache = state.word_doc_preview_cache();
  if let Some(hit) = cache.get_page(&page_key) {
    if let Err(cause) = state.permission_service().assert(&source, DocAction::Read).await {
      return word_doc_error(
        status_from_auth_error(cause),
        "access_denied",
        "Access to this document is denied.",
      );
    }
    return page_png_response(&hit);
  }

  let Ok(preview_permit) = state.word_doc_semaphores().preview.clone().try_acquire_owned() else {
    return word_doc_error(
      StatusCode::TOO_MANY_REQUESTS,
      "preview_busy",
      "Word preview rendering is busy. Try again shortly.",
    );
  };
  let state_for_task = state.clone();
  let service = state.word_doc_service();
  let source_for_task = DocResource {
    user_id: auth.actor_id,
    workspace_id: auth.workspace_id,
    doc_id: auth.doc_id,
  };
  let revision_key = page_key.revision_key();
  let record = snapshot.record;
  let yjs_bytes = snapshot.yjs_bytes;
  let show_comments = query.show_comments;

  let task = tokio::spawn(async move {
    let _permit = preview_permit;
    let (approved_fonts, all_fonts_ok) = load_approved_word_doc_font_blobs(&state_for_task).await;
    let load_raw = !record.edited;
    let doc = service
      .load_word_model_from_snapshot(&source_for_task, &record, load_raw, yjs_bytes, None)
      .await
      .map_err(map_word_doc_service_error)?;
    let preview_opts = WordDocPreviewOptions {
      markup_mode,
      show_comments,
      dpi,
      dark_mode: false,
    };
    let rendered = tokio::task::spawn_blocking(move || {
      let _ = register_approved_server_fonts(&approved_fonts);
      render_page_png(&doc, page_index, &preview_opts)
    })
    .await
    .map_err(|_| {
      word_doc_error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "preview_failed",
        "Preview rendering worker failed.",
      )
    })?
    .map_err(map_layout_error)?;

    Ok((
      Arc::new(WordDocRenderedPagePng {
        png_bytes: Arc::new(rendered.png_bytes),
        width_px: rendered.width_px,
        height_px: rendered.height_px,
        page_index: rendered.page_index,
        revision_key,
      }),
      all_fonts_ok,
    ))
  });

  let (page, all_fonts_ok) = match tokio::time::timeout(PREVIEW_TIMEOUT, task).await {
    Ok(Ok(Ok(out))) => out,
    Ok(Ok(Err(resp))) => return resp,
    Ok(Err(_)) => {
      return word_doc_error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "preview_failed",
        "Preview rendering worker failed.",
      );
    }
    Err(_) => {
      return word_doc_error(
        StatusCode::GATEWAY_TIMEOUT,
        "preview_timeout",
        "Rendering the Word preview page timed out.",
      );
    }
  };
  if all_fonts_ok {
    cache.insert_page(page_key, page.clone());
  }
  if let Err(cause) = state.permission_service().assert(&source, DocAction::Read).await {
    return word_doc_error(
      status_from_auth_error(cause),
      "access_denied",
      "Access to this document is denied.",
    );
  }
  page_png_response(&page)
}

fn page_png_response(page: &WordDocRenderedPagePng) -> Response {
  (
    [
      (header::CONTENT_TYPE, "image/png".to_string()),
      (header::CACHE_CONTROL, "private, no-store".to_string()),
      (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
      (
        HeaderName::from_static("x-myoxus-word-preview-revision"),
        page.revision_key.clone(),
      ),
      (
        HeaderName::from_static("x-myoxus-word-page-index"),
        page.page_index.to_string(),
      ),
    ],
    (*page.png_bytes).clone(),
  )
    .into_response()
}
