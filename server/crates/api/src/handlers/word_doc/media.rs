// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Authenticated HTTP routes for `WordDocument` media streaming and preserved
//! Graphic/OLE/Group PNG previews (pre-wired `501 Not Implemented` stubs in
//! `WD-04b`; full implementation owned by `WD-08b-1`).

use axum::{
  extract::{Path, State},
  http::{HeaderMap, StatusCode},
  response::Response,
};
use myoxus_domain::permission::DocAction;

use super::{authorize_word_doc_route, word_doc_error};
use crate::state::ApiState;

/// Stream an original-package media entry or sanitized SVG (stub until `WD-08b-1`).
#[tracing::instrument(skip_all)]
pub async fn word_doc_media_handler(
  State(state): State<ApiState>,
  Path((workspace, guid, _media_key)): Path<(String, String, String)>,
  headers: HeaderMap,
) -> Response {
  if let Err(resp) = authorize_word_doc_route(&state, &workspace, &guid, &headers, DocAction::Read).await {
    return resp;
  }
  word_doc_error(
    StatusCode::NOT_IMPLEMENTED,
    "not_implemented",
    "Word document media delivery is not implemented yet.",
  )
}

/// Render a PNG preview for a preserved `Graphic`/`Image.ole`/`Group` (stub until `WD-08b-1`).
#[tracing::instrument(skip_all)]
pub async fn word_doc_graphic_preview_handler(
  State(state): State<ApiState>,
  Path((workspace, guid, _graphic_id)): Path<(String, String, String)>,
  headers: HeaderMap,
) -> Response {
  if let Err(resp) = authorize_word_doc_route(&state, &workspace, &guid, &headers, DocAction::Read).await {
    return resp;
  }
  word_doc_error(
    StatusCode::NOT_IMPLEMENTED,
    "not_implemented",
    "Word document preserved graphic preview is not implemented yet.",
  )
}
