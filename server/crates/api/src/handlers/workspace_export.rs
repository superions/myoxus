// SPDX-License-Identifier: AGPL-3.0-or-later
//! Authenticated workspace interchange downloads (Obsidian Vault and OKF v0.3
//! bundles).

use std::sync::{Arc, OnceLock};

use axum::{
  Json,
  body::Body,
  extract::{Path, State},
  http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header},
  response::{IntoResponse, Response},
};
use bytes::Bytes;
use myoxus_application::workspace_export::{ExportScope, OkfBundleExportRequest, WorkspaceExportError};
use serde::Deserialize;
use tokio::io::AsyncReadExt;
use tokio::sync::Semaphore;
use uuid::Uuid;

use crate::state::ApiState;

/// Hard cap on JSON request payloads for OKF bundle export & preview routes.
pub const OKF_BUNDLE_REQUEST_LIMIT_BYTES: usize = 64 * 1024;

/// Bounded concurrency permits protecting CPU/disk during OKF bundle exports.
static OKF_EXPORT_PERMITS: OnceLock<Arc<Semaphore>> = OnceLock::new();
static OKF_PREVIEW_PERMITS: OnceLock<Arc<Semaphore>> = OnceLock::new();

const OKF_EXPORT_CONCURRENCY: usize = 4;
const OKF_PREVIEW_CONCURRENCY: usize = 8;

fn default_true() -> bool {
  true
}

/// JSON request payload for `POST /api/workspaces/{id}/export/okf-bundle` and
/// `/preview`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OkfBundleExportHttpRequest {
  #[serde(default)]
  pub folder_id: Option<String>,
  #[serde(default)]
  pub include_log: bool,
  #[serde(default = "default_true")]
  pub include_lifecycle_fallback: bool,
  #[serde(default)]
  pub license: Option<String>,
  #[serde(default)]
  pub description: Option<String>,
}

impl Default for OkfBundleExportHttpRequest {
  fn default() -> Self {
    Self {
      folder_id: None,
      include_log: false,
      include_lifecycle_fallback: true,
      license: None,
      description: None,
    }
  }
}

impl OkfBundleExportHttpRequest {
  fn into_service_request(self) -> Result<OkfBundleExportRequest, StatusCode> {
    let scope = match self.folder_id {
      Some(folder_id) => {
        let trimmed = folder_id.trim();
        if trimmed.is_empty() || trimmed.len() > 256 {
          return Err(StatusCode::BAD_REQUEST);
        }
        ExportScope::Folder {
          folder_id: trimmed.to_string(),
        }
      }
      None => ExportScope::Workspace,
    };
    Ok(OkfBundleExportRequest {
      scope,
      include_log: self.include_log,
      include_lifecycle_fallback: self.include_lifecycle_fallback,
      license: self.license,
      description: self.description,
    })
  }
}

#[tracing::instrument(skip_all, fields(%workspace_id))]
pub async fn obsidian_vault_export_handler(
  State(state): State<ApiState>,
  Path(workspace_id): Path<Uuid>,
  headers: HeaderMap,
) -> Result<impl IntoResponse, StatusCode> {
  let actor_id =
    crate::document_access::require_workspace_read_user_or_mcp_bearer(&state, &headers, workspace_id, "read:docs")
      .await?;
  let service = state
    .workspace_export_service()
    .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
  let artifact = service.export(actor_id, workspace_id).await.map_err(map_export_error)?;
  let filename = sanitize_download_filename(&artifact.filename);
  Ok((
    StatusCode::OK,
    [
      (header::CONTENT_TYPE, "application/zip".to_string()),
      (header::CACHE_CONTROL, "no-store".to_string()),
      (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
      (
        header::CONTENT_DISPOSITION,
        format!("attachment; filename=\"{filename}\""),
      ),
    ],
    artifact.bytes,
  ))
}

/// Preview an OKF v0.3 bundle export (zero blob downloads, runs full OKF v0.3
/// conformance validation).
#[tracing::instrument(skip_all, fields(%workspace_id))]
pub async fn okf_bundle_preview_handler(
  State(state): State<ApiState>,
  Path(workspace_id): Path<Uuid>,
  headers: HeaderMap,
  Json(payload): Json<OkfBundleExportHttpRequest>,
) -> Result<impl IntoResponse, StatusCode> {
  verify_same_origin_post(&state, &headers).await?;
  let actor_id =
    crate::document_access::require_workspace_read_user_or_mcp_bearer(&state, &headers, workspace_id, "read:docs")
      .await?;
  let service = state
    .okf_bundle_export_service()
    .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
  let request = payload.into_service_request()?;

  let permits = OKF_PREVIEW_PERMITS.get_or_init(|| Arc::new(Semaphore::new(OKF_PREVIEW_CONCURRENCY)));
  let _permit = permits
    .clone()
    .try_acquire_owned()
    .map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;

  let preview = service
    .preview(actor_id, workspace_id, request)
    .await
    .map_err(map_export_error)?;

  Ok((
    StatusCode::OK,
    [(header::CACHE_CONTROL, "no-store".to_string())],
    Json(preview),
  ))
}

/// Stream a pure OKF v0.3 `.okf.zip` bundle export from a temporary file with
/// validation summary response headers (`x-myoxus-okf-*`).
#[tracing::instrument(skip_all, fields(%workspace_id))]
pub async fn okf_bundle_export_handler(
  State(state): State<ApiState>,
  Path(workspace_id): Path<Uuid>,
  headers: HeaderMap,
  Json(payload): Json<OkfBundleExportHttpRequest>,
) -> Result<Response, StatusCode> {
  verify_same_origin_post(&state, &headers).await?;
  let actor_id =
    crate::document_access::require_workspace_read_user_or_mcp_bearer(&state, &headers, workspace_id, "read:docs")
      .await?;
  let service = state
    .okf_bundle_export_service()
    .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
  let request = payload.into_service_request()?;

  let permits = OKF_EXPORT_PERMITS.get_or_init(|| Arc::new(Semaphore::new(OKF_EXPORT_CONCURRENCY)));
  let permit = permits
    .clone()
    .try_acquire_owned()
    .map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;

  let artifact = service
    .export(actor_id, workspace_id, request)
    .await
    .map_err(map_export_error)?;

  let summary = &artifact.summary;
  let mut response = stream_zip(artifact.archive, &artifact.filename, permit)?;
  let headers_mut = response.headers_mut();
  for (name, value) in [
    ("x-myoxus-okf-documents", summary.document_count.to_string()),
    ("x-myoxus-okf-overviews", summary.overview_count.to_string()),
    ("x-myoxus-okf-assets", summary.asset_count.to_string()),
    ("x-myoxus-okf-errors", summary.validation.error_count.to_string()),
    ("x-myoxus-okf-warnings", summary.validation.warning_count.to_string()),
    ("x-myoxus-okf-info", summary.validation.info_count.to_string()),
  ] {
    if let Ok(val) = HeaderValue::from_str(&value) {
      headers_mut.insert(HeaderName::from_static(name), val);
    }
  }

  Ok(response)
}

fn stream_zip(
  archive: myoxus_application::workspace_export::archive::FinishedZipTempFile,
  name: &str,
  permit: tokio::sync::OwnedSemaphorePermit,
) -> Result<Response, StatusCode> {
  let filename = sanitize_download_filename(name);
  let size_bytes = archive.size_bytes;
  let (std_file, temp_path) = archive.file.into_parts();
  let mut async_file = tokio::fs::File::from_std(std_file);

  // Hold both `_temp_path` and `_permit` for the full lifetime of the HTTP
  // response stream so temporary disk files and concurrency slots are always
  // reclaimed when streaming completes or if the client disconnects early.
  let stream = async_stream::stream! {
    let _temp_guard = temp_path;
    let _permit_guard = permit;
    let mut buf = vec![0_u8; 64 * 1024];
    loop {
      match async_file.read(&mut buf).await {
        Ok(0) => break,
        Ok(read) => yield Ok::<Bytes, std::io::Error>(Bytes::copy_from_slice(&buf[..read])),
        Err(err) => {
          yield Err(err);
          break;
        }
      }
    }
  };

  Response::builder()
    .status(StatusCode::OK)
    .header(header::CONTENT_TYPE, "application/zip")
    .header(header::CONTENT_LENGTH, size_bytes.to_string())
    .header(header::CACHE_CONTROL, "no-store")
    .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
    .header(
      header::CONTENT_DISPOSITION,
      format!("attachment; filename=\"{filename}\""),
    )
    .body(Body::from_stream(stream))
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

mod selection;
pub use selection::export_selection;

/// Fail-closed CSRF guard for cookie-authenticated POST download/preview
/// endpoints: reject cross-site `Sec-Fetch-Site` requests and untrusted
/// `Origin` headers before any workspace or storage work starts.
pub(crate) async fn verify_same_origin_post(state: &ApiState, headers: &HeaderMap) -> Result<(), StatusCode> {
  let mut fetch_site_same_origin = false;
  if let Some(fetch_site) = headers.get("sec-fetch-site") {
    let value = fetch_site.to_str().map_err(|_| StatusCode::FORBIDDEN)?;
    match value.trim().to_ascii_lowercase().as_str() {
      "same-origin" => fetch_site_same_origin = true,
      "same-site" | "none" => {}
      _ => return Err(StatusCode::FORBIDDEN),
    }
  }

  if let Some(origin) = headers.get(header::ORIGIN) {
    let origin_str = origin.to_str().map_err(|_| StatusCode::FORBIDDEN)?.trim();
    let effective_origin = state.effective_config().await.server_origin();
    let allowed = is_allowed_request_origin(
      origin_str,
      &effective_origin,
      &state.config.server.origin,
      &state.config.cors.allowed_origins,
      &state.config.cors.app_origins,
    ) || (fetch_site_same_origin && is_same_host_origin(origin_str, headers));
    if !allowed {
      return Err(StatusCode::FORBIDDEN);
    }
  }

  Ok(())
}

/// Accepts a browser `Origin` that matches the incoming request `Host` (and
/// `X-Forwarded-Proto` when behind a reverse proxy) — used solely when the
/// browser also asserted the forbidden `Sec-Fetch-Site: same-origin` header
/// (e.g. local/split-horizon `http://localhost:3010` access when
/// `server.origin` points to a LAN or public address).
fn is_same_host_origin(origin: &str, headers: &HeaderMap) -> bool {
  let Ok(origin_uri) = origin.parse::<axum::http::Uri>() else {
    return false;
  };
  let Some(origin_scheme) = origin_uri.scheme_str() else {
    return false;
  };
  let default_port = match origin_scheme.to_ascii_lowercase().as_str() {
    "http" => 80u16,
    "https" => 443u16,
    _ => return false,
  };
  let Some(origin_host) = origin_uri.host() else {
    return false;
  };
  if let Some(proto_header) = headers.get("x-forwarded-proto").and_then(|v| v.to_str().ok()) {
    let proto = proto_header.split(',').next().unwrap_or("").trim();
    if !proto.is_empty() && !origin_scheme.eq_ignore_ascii_case(proto) {
      return false;
    }
  }
  let Some(host_str) = headers.get(header::HOST).and_then(|v| v.to_str().ok()).map(str::trim) else {
    return false;
  };
  let Ok(host_authority) = host_str.parse::<axum::http::uri::Authority>() else {
    return false;
  };
  if !origin_host.eq_ignore_ascii_case(host_authority.host()) {
    return false;
  }
  if let Some(host_port) = host_authority.port_u16() {
    let origin_port = origin_uri.port_u16().unwrap_or(default_port);
    if origin_port != host_port {
      return false;
    }
  }
  true
}

fn is_allowed_request_origin(
  origin: &str,
  effective_server_origin: &str,
  static_server_origin: &str,
  allowed_origins: &[String],
  app_origins: &[String],
) -> bool {
  let normalized = origin.trim_end_matches('/');
  if normalized == effective_server_origin.trim_end_matches('/')
    || normalized == static_server_origin.trim_end_matches('/')
  {
    return true;
  }
  if allowed_origins
    .iter()
    .any(|allowed| normalized == allowed.trim_end_matches('/'))
  {
    return true;
  }
  app_origins
    .iter()
    .any(|app_origin| origin == app_origin || origin.starts_with(app_origin.as_str()))
}

fn sanitize_download_filename(raw: &str) -> String {
  raw
    .chars()
    .map(|character| {
      if character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_') {
        character
      } else {
        '_'
      }
    })
    .collect()
}

fn map_export_error(error: WorkspaceExportError) -> StatusCode {
  match error {
    WorkspaceExportError::Authorization(myoxus_application::auth::AuthError::AuthenticationRequired) => {
      StatusCode::UNAUTHORIZED
    }
    WorkspaceExportError::Authorization(myoxus_application::auth::AuthError::ActionForbidden) => StatusCode::FORBIDDEN,
    WorkspaceExportError::WorkspaceNotFound | WorkspaceExportError::FolderNotFound(_) => StatusCode::NOT_FOUND,
    WorkspaceExportError::InventoryLimit | WorkspaceExportError::OutputLimit => StatusCode::PAYLOAD_TOO_LARGE,
    WorkspaceExportError::MissingContent(_) => StatusCode::CONFLICT,
    WorkspaceExportError::Authorization(_)
    | WorkspaceExportError::Path(_)
    | WorkspaceExportError::Projection
    | WorkspaceExportError::Archive => StatusCode::INTERNAL_SERVER_ERROR,
  }
}

#[cfg(test)]
mod tests {
  use myoxus_application::auth::AuthError;

  use super::*;

  #[test]
  fn maps_export_failures_without_turning_partial_archives_into_successes() {
    assert_eq!(
      map_export_error(WorkspaceExportError::Authorization(AuthError::AuthenticationRequired)),
      StatusCode::UNAUTHORIZED
    );
    assert_eq!(
      map_export_error(WorkspaceExportError::Authorization(AuthError::ActionForbidden)),
      StatusCode::FORBIDDEN
    );
    assert_eq!(
      map_export_error(WorkspaceExportError::FolderNotFound("missing".into())),
      StatusCode::NOT_FOUND
    );
    assert_eq!(
      map_export_error(WorkspaceExportError::MissingContent("document".into())),
      StatusCode::CONFLICT
    );
    assert_eq!(
      map_export_error(WorkspaceExportError::InventoryLimit),
      StatusCode::PAYLOAD_TOO_LARGE
    );
  }

  #[test]
  fn origin_check_allows_configured_origins_and_rejects_cross_site_origins() {
    assert!(is_allowed_request_origin(
      "https://myoxus.example",
      "https://myoxus.example",
      "http://localhost:3001",
      &[],
      &["file://".to_string()],
    ));
    assert!(is_allowed_request_origin(
      "file://",
      "https://myoxus.example",
      "http://localhost:3001",
      &[],
      &["file://".to_string()],
    ));
    assert!(!is_allowed_request_origin(
      "https://evil.example",
      "https://myoxus.example",
      "http://localhost:3001",
      &[],
      &["file://".to_string()],
    ));
  }

  #[test]
  fn same_host_origin_matches_proxied_and_direct_hosts_only() {
    let mut proxied = HeaderMap::new();
    proxied.insert(header::HOST, HeaderValue::from_static("localhost"));
    proxied.insert("x-forwarded-proto", HeaderValue::from_static("http"));
    assert!(is_same_host_origin("http://localhost:3010", &proxied));
    assert!(!is_same_host_origin("https://localhost:3010", &proxied));
    assert!(!is_same_host_origin("http://evil.example", &proxied));

    let mut direct = HeaderMap::new();
    direct.insert(header::HOST, HeaderValue::from_static("localhost:3010"));
    assert!(is_same_host_origin("http://localhost:3010", &direct));
    assert!(!is_same_host_origin("http://localhost:9999", &direct));
  }
}
