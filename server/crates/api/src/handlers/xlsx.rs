// SPDX-License-Identifier: AGPL-3.0-or-later

//! Authenticated XLSX transport. The application owns selection, replay and package validation.
use std::time::Duration;

use axum::{
  Json,
  body::Bytes,
  extract::{
    Multipart, Path, State,
    multipart::{MultipartError, MultipartRejection},
    rejection::JsonRejection,
  },
  http::{HeaderMap, StatusCode as Status, header},
  response::{IntoResponse, Response},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use myoxus_application::{
  auth::AuthError,
  doc::{DocSpaceKind, PageLifecycleResult},
  permission::{AccessController, DocResource, WorkspaceResource},
  ports::blob::BlobKey,
  xlsx::{
    ImportSource, MAX_XLSX_BYTES, WorkbookError, WorkbookImport, WorkbookImportError, WorkbookSelection,
    WorkbookService, XLSX_MIME,
  },
};
use myoxus_domain::permission::{DocAction, WorkspaceAction};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::Semaphore;
use uuid::Uuid;

use crate::{
  document_access::{authorize_workspace_document, status_from_auth_error},
  state::ApiState,
};

// Bound the whole period during which a request can hold a materialized upload or download.
static INPUTS: Semaphore = Semaphore::const_new(4);
static DOWNLOADS: Semaphore = Semaphore::const_new(4);

/// Keep the memory reservation through response streaming and slow clients.
struct Download {
  data: Bytes,
  _permit: tokio::sync::SemaphorePermit<'static>,
}

impl AsRef<[u8]> for Download {
  fn as_ref(&self) -> &[u8] {
    &self.data
  }
}

pub(crate) struct Failure(Status, &'static str, &'static str);
type Reply = Result<Response, Failure>;
const INVALID: Failure = Failure(Status::BAD_REQUEST, "invalid_request", "Check the workbook request.");
const BUSY: Failure = Failure(
  Status::TOO_MANY_REQUESTS,
  "workbook_busy",
  "Workbook processing is busy. Try again shortly.",
);
const LARGE: Failure = Failure(
  Status::PAYLOAD_TOO_LARGE,
  "xlsx_too_large",
  "The workbook exceeds the processing limits.",
);

impl IntoResponse for Failure {
  fn into_response(self) -> Response {
    (
      self.0,
      [(header::CACHE_CONTROL, "no-store")],
      Json(json!({"code":self.1,"message":self.2})),
    )
      .into_response()
  }
}

impl From<AuthError> for Failure {
  fn from(error: AuthError) -> Self {
    match error {
      AuthError::InvalidInput(ref code) if code == "MIX_WORKBOOK_HEAD_CHANGED" => Self(
        Status::CONFLICT,
        "head_changed",
        "The workbook changed. Reload it before downloading.",
      ),
      AuthError::InvalidInput(ref code) if code == "MIX_WORKBOOK_OPERATION_CONFLICT" => Self(
        Status::CONFLICT,
        "operation_conflict",
        "This operation ID belongs to another request.",
      ),
      AuthError::StorageQuotaExceeded { .. } => Self(
        Status::INSUFFICIENT_STORAGE,
        "quota_exceeded",
        "The workspace does not have enough storage.",
      ),
      AuthError::NotFound(_) => Self(
        Status::NOT_FOUND,
        "not_found",
        "The requested document, revision or attachment is unavailable.",
      ),
      AuthError::InvalidInput(msg) if msg == "MIX_WORKBOOK_DESTINATION_UNAVAILABLE" => Self(
        Status::BAD_REQUEST,
        "invalid_folder",
        "The target folder is no longer available.",
      ),
      AuthError::InvalidInput(_) => INVALID,
      other => access_error(status_from_auth_error(other)),
    }
  }
}

fn access_error(status: Status) -> Failure {
  if status.is_server_error() {
    Failure(status, "workbook_failed", "The workbook request failed.")
  } else {
    Failure(status, "access_denied", "Access to this resource is denied.")
  }
}

impl From<WorkbookImportError> for Failure {
  fn from(error: WorkbookImportError) -> Self {
    use WorkbookError::*;
    match error {
      WorkbookImportError::Access(e) => e.into(),
      WorkbookImportError::Package(e) => match e {
        LimitExceeded => LARGE,
        Busy => BUSY,
        TimedOut => Self(
          Status::GATEWAY_TIMEOUT,
          "workbook_timeout",
          "Workbook processing timed out.",
        ),
        InvalidOutput | WorkerFailed => Self(
          Status::INTERNAL_SERVER_ERROR,
          "workbook_failed",
          "Workbook processing failed.",
        ),
        Macros => Self(
          Status::UNPROCESSABLE_ENTITY,
          "macros_unsupported",
          "Select an XLSX workbook without macros.",
        ),
        EncryptedOrBinary => Self(
          Status::UNPROCESSABLE_ENTITY,
          "encrypted_or_binary",
          "Select an unencrypted XLSX workbook.",
        ),
        SignedReadOnly => Self(
          Status::UNPROCESSABLE_ENTITY,
          "signed_read_only",
          "Signed workbooks are read-only.",
        ),
        InvalidPackage | WrongFormat => Self(
          Status::UNPROCESSABLE_ENTITY,
          "invalid_format",
          "Select a valid XLSX workbook.",
        ),
      },
    }
  }
}

async fn workspace(state: &ApiState, headers: &HeaderMap, id: &str) -> Result<WorkspaceResource, Failure> {
  let workspace_id = Uuid::parse_str(id).map_err(|_| INVALID)?;
  let user_id = crate::require_workspace_read_user(state, headers, workspace_id)
    .await
    .map_err(access_error)?;
  Ok(WorkspaceResource { user_id, workspace_id })
}

fn upload_error(status: Status) -> Failure {
  if status == Status::PAYLOAD_TOO_LARGE {
    LARGE
  } else {
    Failure(status, "invalid_upload", "Select one XLSX workbook.")
  }
}
impl From<MultipartError> for Failure {
  fn from(error: MultipartError) -> Self {
    upload_error(error.status())
  }
}

async fn read_upload(mut form: Multipart) -> Result<WorkbookImport, Failure> {
  let (mut file, mut operation_id, mut folder_id) = (None, None, None);
  while let Some(mut field) = form.next_field().await? {
    let name = field.name().ok_or(INVALID)?.to_owned();
    let limit = match name.as_str() {
      "file" if file.is_none() => MAX_XLSX_BYTES,
      "operationId" if operation_id.is_none() => 64,
      "folderId" if folder_id.is_none() => 256,
      _ => return Err(INVALID),
    };
    let mut data = Vec::new();
    while let Some(chunk) = field.chunk().await? {
      if chunk.len() > limit - data.len() {
        return Err(LARGE);
      }
      data.extend_from_slice(&chunk);
    }
    match name.as_str() {
      "file" => {
        file = Some((
          field.file_name().ok_or(INVALID)?.to_owned(),
          ImportSource::Upload {
            data: data.into(),
            mime: field.content_type().map(str::to_owned),
          },
        ))
      }
      "operationId" => operation_id = Some(Uuid::try_parse_ascii(&data).map_err(|_| INVALID)?),
      _ => folder_id = Some(String::from_utf8(data).map_err(|_| INVALID)?),
    }
  }
  let (filename, source) = file.ok_or(INVALID)?;
  Ok(WorkbookImport {
    operation_id: operation_id.ok_or(INVALID)?,
    folder_id,
    filename,
    source,
  })
}

#[tracing::instrument(skip_all)]
pub(crate) async fn upload(
  State(state): State<ApiState>,
  Path(id): Path<String>,
  headers: HeaderMap,
  form: Result<Multipart, MultipartRejection>,
) -> Reply {
  let scope = workspace(&state, &headers, &id).await?;
  state
    .permission_service()
    .assert(&scope, WorkspaceAction::CreateDoc)
    .await?;
  let _permit = INPUTS.try_acquire().map_err(|_| BUSY)?;
  let form = form.map_err(|e| upload_error(e.status()))?;
  let request = tokio::time::timeout(Duration::from_secs(60), read_upload(form))
    .await
    .map_err(|_| Failure(Status::REQUEST_TIMEOUT, "upload_timeout", "The upload timed out."))??;
  create(&state, &scope, request).await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Attachment {
  blob_key: String,
  filename: String,
  operation_id: Option<Uuid>,
  folder_id: Option<String>,
}

fn invalid_attachment(error: JsonRejection) -> Failure {
  if error.status() == Status::PAYLOAD_TOO_LARGE {
    LARGE
  } else {
    INVALID
  }
}

fn blob_key(value: &str) -> Result<BlobKey, Failure> {
  BlobKey::parse(value).map_err(|_| {
    Failure(
      Status::BAD_REQUEST,
      "invalid_blob_key",
      "The attachment key is invalid.",
    )
  })
}

#[tracing::instrument(skip_all)]
pub(crate) async fn from_blob(
  State(state): State<ApiState>,
  Path(id): Path<String>,
  headers: HeaderMap,
  body: Result<Json<Attachment>, JsonRejection>,
) -> Reply {
  let scope = workspace(&state, &headers, &id).await?;
  let Json(input) = body.map_err(invalid_attachment)?;
  let _permit = INPUTS.try_acquire().map_err(|_| BUSY)?;
  create(
    &state,
    &scope,
    WorkbookImport {
      operation_id: input.operation_id.ok_or(INVALID)?,
      folder_id: input.folder_id,
      filename: input.filename,
      source: ImportSource::Attachment(blob_key(&input.blob_key)?),
    },
  )
  .await
}

async fn create(state: &ApiState, scope: &WorkspaceResource, request: WorkbookImport) -> Reply {
  let (status, doc) = create_document(state, scope, request).await?;
  Ok(
    (
      status,
      [(header::CACHE_CONTROL, "no-store")],
      Json(json!({"id":doc.external_id,"title":doc.title})),
    )
      .into_response(),
  )
}

/// Both creation transports publish the committed leaf, root and placement
/// in that order. Replayed receipts never publish an old update again.
pub(crate) async fn create_document(
  state: &ApiState,
  scope: &WorkspaceResource,
  request: WorkbookImport,
) -> Result<(Status, myoxus_domain::entities::Doc), WorkbookImportError> {
  let permission = state.permission_service();
  let service = WorkbookService {
    documents: state.doc(),
    permission: &permission,
  };
  let result = service.import(scope, state.blob(), request).await?;
  let (status, doc) = match result {
    PageLifecycleResult::Replay(doc) => (Status::OK, doc),
    PageLifecycleResult::Committed(commit) => {
      // The ordered durable outbox retries any failed immediate publication.
      let ws = scope.workspace_id;
      let leaf = commit
        .leaf
        .ok_or_else(|| myoxus_application::auth::AuthError::Storage("missing workbook signal".into()))?;
      for (key, update) in [
        (commit.document.external_id.clone(), leaf.delta),
        (ws.to_string(), commit.workspace_root.delta),
      ]
      .into_iter()
      .chain(
        commit
          .organizer
          .map(|change| (format!("db${ws}$folders"), change.delta)),
      ) {
        if crate::websocket::publish_persisted_workspace_doc_update(state, ws, &key, &update, scope.user_id)
          .await
          .is_err()
        {
          tracing::warn!(workspace_id=%ws,"Workbook committed with delayed live publication");
          break;
        }
      }
      (Status::CREATED, commit.document)
    }
  };
  Ok((status, doc))
}

#[tracing::instrument(skip_all)]
pub(crate) async fn preview(
  State(state): State<ApiState>,
  Path(id): Path<String>,
  headers: HeaderMap,
  body: Result<Json<Attachment>, JsonRejection>,
) -> Reply {
  let scope = workspace(&state, &headers, &id).await?;
  let Json(input) = body.map_err(invalid_attachment)?;
  if input.operation_id.is_some() || input.folder_id.is_some() {
    return Err(INVALID);
  }
  let _permit = INPUTS.try_acquire().map_err(|_| BUSY)?;
  let permission = state.permission_service();
  let service = WorkbookService {
    documents: state.doc(),
    permission: &permission,
  };
  let view = service
    .preview_attachment(&scope, state.blob(), &blob_key(&input.blob_key)?, &input.filename)
    .await?;
  let sheets = view
    .sheets
    .into_iter()
    .map(|sheet| {
      let cells = sheet
        .cells
        .into_iter()
        .map(|c| {
          json!({
            "row":c.row,"column":c.column,"text":c.text,"thumbnailWebp":c.thumbnail_webp.map(|b|STANDARD.encode(b))
          })
        })
        .collect::<Vec<_>>();
      json!({"name":sheet.name,"cells":cells})
    })
    .collect::<Vec<_>>();
  Ok(
    (
      [(header::CACHE_CONTROL, "no-store")],
      Json(json!({"sheets":sheets,"truncated":view.truncated,"limitations":view.limitations})),
    )
      .into_response(),
  )
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Export {
  #[serde(default)]
  selection: Selection,
  history_id: Option<String>,
  expected_head: Option<Uuid>,
}
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
enum Selection {
  #[default]
  Current,
  Original,
  History,
}

const MAX_EXPORT_REQUEST_BYTES: usize = 4096;

#[tracing::instrument(skip_all)]
pub(crate) async fn export(
  State(state): State<ApiState>,
  Path((id, guid)): Path<(String, String)>,
  headers: HeaderMap,
  body: Bytes,
) -> Reply {
  let workspace_id = Uuid::parse_str(&id).map_err(|_| INVALID)?;
  let user_id =
    crate::document_access::require_workspace_read_user_or_mcp_bearer(&state, &headers, workspace_id, "read:docs")
      .await
      .map_err(access_error)?;
  let scope = WorkspaceResource { user_id, workspace_id };
  if body.len() > MAX_EXPORT_REQUEST_BYTES {
    return Err(INVALID);
  }
  let input: Export = if body.is_empty() {
    Export::default()
  } else {
    Json::<Export>::from_bytes(&body)
      .map(|Json(req)| req)
      .map_err(|_| INVALID)?
  };
  let selection = match (input.selection, input.history_id) {
    (Selection::Current, None) => WorkbookSelection::Current,
    (Selection::Original, None) => WorkbookSelection::Original,
    (Selection::History, Some(h)) => WorkbookSelection::History(h.parse().ok().filter(|n| *n > 0).ok_or(INVALID)?),
    _ => return Err(INVALID),
  };
  let key = super::rpc::parse_document_key_or_pseudo_not_found(&guid)
    .map_err(|status| Failure(status, "invalid_document", "The document identifier is invalid."))?;
  let authorized = authorize_workspace_document(
    &state,
    scope.user_id,
    scope.workspace_id,
    DocSpaceKind::Workspace,
    &key,
    DocAction::Read,
  )
  .await?;
  let _permit = DOWNLOADS.try_acquire().map_err(|_| BUSY)?;
  let permission = state.permission_service();
  let service = WorkbookService {
    documents: state.doc(),
    permission: &permission,
  };
  let doc = DocResource {
    workspace_id: scope.workspace_id,
    user_id: scope.user_id,
    doc_id: authorized.doc_id,
  };
  let revision = service.read(&doc, selection, input.expected_head).await?;
  Ok(
    (
      [
        (header::CONTENT_TYPE, XLSX_MIME.to_owned()),
        (
          header::CONTENT_DISPOSITION,
          super::docx::office_content_disposition(&revision.title, "xlsx"),
        ),
        (header::CACHE_CONTROL, "no-store".to_owned()),
        (
          header::HeaderName::from_static("x-myoxus-workbook-revision"),
          revision.revision_id.to_string(),
        ),
        (
          header::HeaderName::from_static("x-myoxus-workbook-head"),
          revision.head_id.to_string(),
        ),
      ],
      Bytes::from_owner(Download {
        data: revision.package,
        _permit,
      }),
    )
      .into_response(),
  )
}
