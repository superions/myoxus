// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Authenticated HTTP routes for `TextDocument` media streaming and preserved
//! Graphic/OLE/Group PNG previews (`WD-08b-1`).
//!
//! Security headers:
//! - Always sets `Cache-Control: private, no-store` and `X-Content-Type-Options: nosniff`.
//! - Serves sanitized `image/svg+xml` payloads strictly with `Content-Security-Policy: sandbox`.
//! - Enforces `DocAction::Read` before and after loading/rendering and bounds concurrency
//!   with `state.text_doc_semaphores().preview` and `PREVIEW_TIMEOUT`.

use axum::{
  extract::{Path, State},
  http::{HeaderMap, StatusCode, header},
  response::{IntoResponse, Response},
};
use myoxus_application::{
  permission::{AccessController, DocResource},
  text_doc::{
    TextDocPackageSelection,
    media::{
      TextDocMediaError, TextDocMediaPayload, render_preserved_graphic_preview, resolve_package_media,
      validate_graphic_id, validate_media_key,
    },
    register_approved_server_fonts,
  },
};
use myoxus_domain::permission::DocAction;

use super::{PREVIEW_TIMEOUT, authorize_text_doc_route, map_auth_error, map_text_doc_service_error, text_doc_error};
use crate::handlers::docx::load_approved_text_doc_font_blobs;
use crate::state::ApiState;

fn media_response(payload: TextDocMediaPayload) -> Response {
  let mut headers = HeaderMap::new();
  if let Ok(ct) = payload.content_type.parse() {
    headers.insert(header::CONTENT_TYPE, ct);
  }
  headers.insert(
    header::CACHE_CONTROL,
    "private, no-store".parse().expect("static header"),
  );
  headers.insert(
    header::X_CONTENT_TYPE_OPTIONS,
    "nosniff".parse().expect("static header"),
  );
  if payload.is_svg {
    headers.insert(
      header::CONTENT_SECURITY_POLICY,
      "sandbox".parse().expect("static header"),
    );
  }
  (StatusCode::OK, headers, payload.bytes).into_response()
}

fn map_media_error(err: TextDocMediaError) -> Response {
  match err {
    TextDocMediaError::NotFound => text_doc_error(StatusCode::NOT_FOUND, "media_not_found", "Media item not found."),
    TextDocMediaError::Invalid(msg) => text_doc_error(StatusCode::BAD_REQUEST, "invalid_media", &msg),
    TextDocMediaError::Render(_) => text_doc_error(
      StatusCode::INTERNAL_SERVER_ERROR,
      "media_render_failed",
      "Failed to render preserved graphic preview.",
    ),
  }
}

/// `GET /api/workspaces/{workspace_id}/docs/{guid}/text-media/{*media_key}`
///
/// Stream an active-package media entry or sanitized SVG (never raw untrusted SVG).
#[tracing::instrument(skip_all)]
pub async fn text_doc_media_handler(
  State(state): State<ApiState>,
  Path((workspace, guid, media_key)): Path<(String, String, String)>,
  headers: HeaderMap,
) -> Response {
  let auth = match authorize_text_doc_route(&state, &workspace, &guid, &headers, DocAction::Read).await {
    Ok(auth) => auth,
    Err(resp) => return resp,
  };
  let key = media_key.trim_start_matches('/').to_string();
  if let Err(err) = validate_media_key(&key) {
    return map_media_error(err);
  }
  let Ok(permit) = state.text_doc_semaphores().preview.clone().try_acquire_owned() else {
    return text_doc_error(
      StatusCode::TOO_MANY_REQUESTS,
      "preview_busy",
      "Text document media renderer is busy. Try again shortly.",
    );
  };
  let state_clone = state.clone();
  let source = DocResource {
    user_id: auth.actor_id,
    workspace_id: auth.workspace_id,
    doc_id: auth.doc_id,
  };
  let source_check = DocResource {
    user_id: auth.actor_id,
    workspace_id: auth.workspace_id,
    doc_id: auth.doc_id,
  };
  let task = tokio::spawn(async move {
    let _permit = permit;
    let service = state_clone.text_doc_service();
    let record = service
      .read_record(&source, TextDocPackageSelection::Current)
      .await
      .map_err(map_auth_error)?;
    let pkg_bytes = service
      .read_verified_package_bytes(&record.selected_package)
      .await
      .map_err(map_auth_error)?;
    let resolved = tokio::task::spawn_blocking(move || resolve_package_media(&pkg_bytes, &key))
      .await
      .map_err(|_| {
        text_doc_error(
          StatusCode::INTERNAL_SERVER_ERROR,
          "media_worker_failed",
          "Media resolution worker failed.",
        )
      })?
      .map_err(map_media_error)?;
    if let Err(err) = state_clone
      .permission_service()
      .assert(&source_check, DocAction::Read)
      .await
    {
      return Err(map_auth_error(err));
    }
    Ok(resolved)
  });

  match tokio::time::timeout(PREVIEW_TIMEOUT, task).await {
    Ok(Ok(Ok(payload))) => media_response(payload),
    Ok(Ok(Err(resp))) => resp,
    Ok(Err(_)) => text_doc_error(
      StatusCode::INTERNAL_SERVER_ERROR,
      "media_worker_failed",
      "Media resolution worker failed.",
    ),
    Err(_) => text_doc_error(
      StatusCode::GATEWAY_TIMEOUT,
      "media_timeout",
      "Text document media resolution timed out.",
    ),
  }
}

/// `GET /api/workspaces/{workspace_id}/docs/{guid}/text-graphics/{graphic_id}/preview`
///
/// Render a PNG preview (or sanitized SVG / safe raster for OLE images) for a
/// preserved `Graphic`, `Image.ole`, or `Group` / Drawing Canvas.
#[tracing::instrument(skip_all)]
pub async fn text_doc_graphic_preview_handler(
  State(state): State<ApiState>,
  Path((workspace, guid, graphic_id)): Path<(String, String, String)>,
  headers: HeaderMap,
) -> Response {
  let auth = match authorize_text_doc_route(&state, &workspace, &guid, &headers, DocAction::Read).await {
    Ok(auth) => auth,
    Err(resp) => return resp,
  };
  if let Err(err) = validate_graphic_id(&graphic_id) {
    return map_media_error(err);
  }
  let Ok(permit) = state.text_doc_semaphores().preview.clone().try_acquire_owned() else {
    return text_doc_error(
      StatusCode::TOO_MANY_REQUESTS,
      "preview_busy",
      "Text document graphic preview renderer is busy. Try again shortly.",
    );
  };
  let state_clone = state.clone();
  let source = DocResource {
    user_id: auth.actor_id,
    workspace_id: auth.workspace_id,
    doc_id: auth.doc_id,
  };
  let source_check = DocResource {
    user_id: auth.actor_id,
    workspace_id: auth.workspace_id,
    doc_id: auth.doc_id,
  };
  let task = tokio::spawn(async move {
    let _permit = permit;
    let (fonts, _all_fonts_ok) = load_approved_text_doc_font_blobs(&state_clone).await;
    let (_record, doc) = state_clone
      .text_doc_service()
      .load_word_model(&source, TextDocPackageSelection::Current, None)
      .await
      .map_err(map_text_doc_service_error)?;
    let rendered = tokio::task::spawn_blocking(move || {
      let _ = register_approved_server_fonts(&fonts);
      render_preserved_graphic_preview(&doc, &graphic_id)
    })
    .await
    .map_err(|_| {
      text_doc_error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "preview_worker_failed",
        "Graphic preview worker failed.",
      )
    })?
    .map_err(map_media_error)?;
    if let Err(err) = state_clone
      .permission_service()
      .assert(&source_check, DocAction::Read)
      .await
    {
      return Err(map_auth_error(err));
    }
    Ok(rendered)
  });

  match tokio::time::timeout(PREVIEW_TIMEOUT, task).await {
    Ok(Ok(Ok(payload))) => media_response(payload),
    Ok(Ok(Err(resp))) => resp,
    Ok(Err(_)) => text_doc_error(
      StatusCode::INTERNAL_SERVER_ERROR,
      "preview_worker_failed",
      "Graphic preview worker failed.",
    ),
    Err(_) => text_doc_error(
      StatusCode::GATEWAY_TIMEOUT,
      "preview_timeout",
      "Preserved graphic preview timed out.",
    ),
  }
}
