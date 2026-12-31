// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Authenticated HTTP route for server-side dynamic Field / TOC refresh
//! (pre-wired `501 Not Implemented` stub in `WD-04b`; full implementation
//! owned by `WD-09b-1`).

use axum::{
  extract::{Path, State},
  http::{HeaderMap, StatusCode},
  response::Response,
};
use myoxus_domain::permission::DocAction;

use super::{authorize_word_doc_route, word_doc_error};
use crate::state::ApiState;

/// Compute refreshed TOC and `PAGEREF` field values from `wordcraft-layout`
/// (stub until `WD-09b-1`).
#[tracing::instrument(skip_all)]
pub async fn word_doc_fields_refresh_handler(
  State(state): State<ApiState>,
  Path((workspace, guid)): Path<(String, String)>,
  headers: HeaderMap,
) -> Response {
  if let Err(resp) = authorize_word_doc_route(&state, &workspace, &guid, &headers, DocAction::Read).await {
    return resp;
  }
  word_doc_error(
    StatusCode::NOT_IMPLEMENTED,
    "not_implemented",
    "Word document field refresh is not implemented yet.",
  )
}
