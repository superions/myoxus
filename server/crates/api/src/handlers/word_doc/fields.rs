// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Authenticated HTTP route for server-side dynamic Field / TOC refresh (`WD-09b-1`).
//!
//! Computes exact `wordcraft-layout` page numbers for headings (`Heading 1–9` /
//! `outlineLvl`) and named `PAGEREF` bookmark targets matching Print Preview and
//! PDF export, enforcing `DocAction::Read` before and after layout work.

use axum::{
  Json,
  extract::{Path, Query, State, rejection::QueryRejection},
  http::{HeaderMap, StatusCode, header},
  response::{IntoResponse, Response},
};
use myoxus_application::{
  permission::{AccessController, DocResource},
  word_doc::{
    WordDocPackageSelection,
    fields::{WordDocFieldRefreshError, refresh_word_doc_fields_with_options},
    register_approved_server_fonts,
  },
};
use myoxus_domain::permission::DocAction;

use super::{
  PREVIEW_TIMEOUT, WordRenderQuery, authorize_word_doc_route, map_word_doc_service_error, parse_markup_mode,
  word_doc_error,
};
use crate::document_access::status_from_auth_error;
use crate::handlers::docx::load_approved_word_doc_font_blobs;
use crate::state::ApiState;

fn map_field_refresh_error(err: WordDocFieldRefreshError) -> Response {
  tracing::warn!(error = %err, "word document field refresh failed");
  word_doc_error(
    StatusCode::UNPROCESSABLE_ENTITY,
    "field_refresh_failed",
    "The Word document fields could not be refreshed within server limits.",
  )
}

/// `POST /api/workspaces/{workspace_id}/docs/{guid}/word-fields/refresh`
///
/// Compute refreshed TOC and `PAGEREF` field values from `wordcraft-layout`.
#[tracing::instrument(skip_all)]
pub async fn word_doc_fields_refresh_handler(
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
        "Invalid Word field refresh query parameters.",
      );
    }
  };
  let markup_mode = match parse_markup_mode(query.markup_mode.as_deref()) {
    Ok(mode) => mode,
    Err(resp) => return resp,
  };
  let Ok(permit) = state.word_doc_semaphores().preview.clone().try_acquire_owned() else {
    return word_doc_error(
      StatusCode::TOO_MANY_REQUESTS,
      "preview_busy",
      "Word document layout engine is busy. Try again shortly.",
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
  let show_comments = query.show_comments;

  let task = tokio::spawn(async move {
    let _permit = permit;
    let (fonts, _all_fonts_ok) = load_approved_word_doc_font_blobs(&state_clone).await;
    let (_record, doc) = state_clone
      .word_doc_service()
      .load_word_model(&source, WordDocPackageSelection::Current, None)
      .await
      .map_err(map_word_doc_service_error)?;
    let refreshed = tokio::task::spawn_blocking(move || {
      let _ = register_approved_server_fonts(&fonts);
      refresh_word_doc_fields_with_options(&doc, markup_mode, show_comments)
    })
    .await
    .map_err(|_| {
      word_doc_error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "field_refresh_worker_failed",
        "Word field refresh worker failed.",
      )
    })?
    .map_err(map_field_refresh_error)?;
    if let Err(cause) = state_clone
      .permission_service()
      .assert(&source_check, DocAction::Read)
      .await
    {
      return Err(word_doc_error(
        status_from_auth_error(cause),
        "access_denied",
        "Access to this document is denied.",
      ));
    }
    Ok(refreshed)
  });

  match tokio::time::timeout(PREVIEW_TIMEOUT, task).await {
    Ok(Ok(Ok(result))) => (
      StatusCode::OK,
      [
        (header::CACHE_CONTROL, "private, no-store"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
      ],
      Json(result),
    )
      .into_response(),
    Ok(Ok(Err(resp))) => resp,
    Ok(Err(_)) => word_doc_error(
      StatusCode::INTERNAL_SERVER_ERROR,
      "field_refresh_worker_failed",
      "Word field refresh worker failed.",
    ),
    Err(_) => word_doc_error(
      StatusCode::GATEWAY_TIMEOUT,
      "field_refresh_timeout",
      "Word field refresh timed out.",
    ),
  }
}
