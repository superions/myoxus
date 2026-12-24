// SPDX-License-Identifier: AGPL-3.0-or-later
//! Thin Axum HTTP transport adapter for SCIM 2.0 (RFC 7643/7644) endpoints
//! under `/scim/v2`.
//!
//! All authentication, resource mapping, filtering, user offboarding, and
//! organization-unit reconciliation live in [`myoxus_application::scim::ScimProvisioningService`].

use std::sync::Arc;

use axum::{
  body::Bytes,
  extract::{Path, Query, State},
  http::{HeaderMap, HeaderValue, StatusCode, header},
  response::{IntoResponse, Response},
};
use serde::de::DeserializeOwned;
use serde_json::Value;
use tracing::instrument;
use uuid::Uuid;

use myoxus_application::scim::{
  ScimError, ScimGroupUpsertRequest, ScimListQuery, ScimPatchRequest, ScimProvisioningService, ScimUserUpsertRequest,
};
use myoxus_domain::audit::AuditActor;

use crate::state::ApiState;

const SCIM_CONTENT_TYPE: &str = "application/scim+json; charset=utf-8";

fn scim_json_response(status: StatusCode, body: Value) -> Response {
  let bytes = serde_json::to_vec(&body).unwrap_or_else(|_| b"{}".to_vec());
  let mut resp = (status, bytes).into_response();
  resp
    .headers_mut()
    .insert(header::CONTENT_TYPE, HeaderValue::from_static(SCIM_CONTENT_TYPE));
  resp
}

fn scim_error_response(error: ScimError) -> Response {
  let status = StatusCode::from_u16(error.http_status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
  let mut resp = scim_json_response(status, error.to_scim_json());
  if status == StatusCode::UNAUTHORIZED {
    resp
      .headers_mut()
      .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
  }
  resp
}

fn parse_scim_body<T: DeserializeOwned>(body: &[u8]) -> Result<T, ScimError> {
  serde_json::from_slice(body).map_err(|err| ScimError::InvalidValue(format!("invalid SCIM JSON payload: {err}")))
}

fn parse_uuid_param(raw: &str, resource: &str) -> Result<Uuid, ScimError> {
  Uuid::parse_str(raw.trim()).map_err(|_| ScimError::NotFound(format!("{resource} '{raw}' not found")))
}

fn extract_bearer(headers: &HeaderMap) -> Option<&str> {
  let raw = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
  let mut parts = raw.trim().splitn(2, char::is_whitespace);
  let scheme = parts.next()?;
  let token = parts.next()?.trim();
  if scheme.eq_ignore_ascii_case("bearer") && !token.is_empty() {
    Some(token)
  } else {
    None
  }
}

async fn require_scim_context(
  state: &ApiState,
  headers: &HeaderMap,
) -> Result<(Arc<ScimProvisioningService>, AuditActor, String), ScimError> {
  let effective = state.effective_config().await;
  if !effective.scim_enabled() {
    return Err(ScimError::Disabled);
  }
  let service = state
    .scim_service()
    .ok_or_else(|| ScimError::Internal("SCIM provisioning service is unavailable".to_string()))?;
  let raw_token = extract_bearer(headers).ok_or(ScimError::Unauthorized)?;
  let (_record, actor) = service.authenticate_bearer_token(raw_token).await?;
  let base_url = effective
    .string("server.origin")
    .filter(|s| !s.trim().is_empty())
    .unwrap_or_else(|| state.config.server.origin.clone());
  let base_url = base_url.trim_end_matches('/').to_string();
  Ok((service, actor, base_url))
}

#[instrument(skip_all)]
pub(crate) async fn service_provider_config_handler(State(state): State<ApiState>, headers: HeaderMap) -> Response {
  match require_scim_context(&state, &headers).await {
    Ok((svc, _actor, base_url)) => scim_json_response(StatusCode::OK, svc.service_provider_config(&base_url)),
    Err(err) => scim_error_response(err),
  }
}

#[instrument(skip_all)]
pub(crate) async fn resource_types_handler(State(state): State<ApiState>, headers: HeaderMap) -> Response {
  match require_scim_context(&state, &headers).await {
    Ok((svc, _actor, base_url)) => scim_json_response(StatusCode::OK, svc.resource_types(&base_url)),
    Err(err) => scim_error_response(err),
  }
}

#[instrument(skip_all)]
pub(crate) async fn resource_type_by_id_handler(
  State(state): State<ApiState>,
  headers: HeaderMap,
  Path(id): Path<String>,
) -> Response {
  match require_scim_context(&state, &headers).await {
    Ok((svc, _actor, base_url)) => match svc.resource_type(&base_url, &id) {
      Ok(payload) => scim_json_response(StatusCode::OK, payload),
      Err(err) => scim_error_response(err),
    },
    Err(err) => scim_error_response(err),
  }
}

#[instrument(skip_all)]
pub(crate) async fn schemas_handler(State(state): State<ApiState>, headers: HeaderMap) -> Response {
  match require_scim_context(&state, &headers).await {
    Ok((svc, _actor, base_url)) => scim_json_response(StatusCode::OK, svc.schemas(&base_url)),
    Err(err) => scim_error_response(err),
  }
}

#[instrument(skip_all)]
pub(crate) async fn schema_by_id_handler(
  State(state): State<ApiState>,
  headers: HeaderMap,
  Path(id): Path<String>,
) -> Response {
  match require_scim_context(&state, &headers).await {
    Ok((svc, _actor, base_url)) => match svc.schema(&base_url, &id) {
      Ok(payload) => scim_json_response(StatusCode::OK, payload),
      Err(err) => scim_error_response(err),
    },
    Err(err) => scim_error_response(err),
  }
}

#[instrument(skip_all)]
pub(crate) async fn list_users_handler(
  State(state): State<ApiState>,
  headers: HeaderMap,
  Query(query): Query<ScimListQuery>,
) -> Response {
  match require_scim_context(&state, &headers).await {
    Ok((svc, _actor, base_url)) => match svc.list_users(&base_url, query).await {
      Ok(payload) => scim_json_response(StatusCode::OK, payload),
      Err(err) => scim_error_response(err),
    },
    Err(err) => scim_error_response(err),
  }
}

#[instrument(skip_all)]
pub(crate) async fn create_user_handler(State(state): State<ApiState>, headers: HeaderMap, body: Bytes) -> Response {
  let (svc, actor, base_url) = match require_scim_context(&state, &headers).await {
    Ok(ctx) => ctx,
    Err(err) => return scim_error_response(err),
  };
  let req: ScimUserUpsertRequest = match parse_scim_body(&body) {
    Ok(req) => req,
    Err(err) => return scim_error_response(err),
  };
  match svc.create_user(&base_url, req, actor).await {
    Ok(payload) => scim_json_response(StatusCode::CREATED, payload),
    Err(err) => scim_error_response(err),
  }
}

#[instrument(skip_all)]
pub(crate) async fn get_user_handler(
  State(state): State<ApiState>,
  headers: HeaderMap,
  Path(id): Path<String>,
) -> Response {
  let (svc, _actor, base_url) = match require_scim_context(&state, &headers).await {
    Ok(ctx) => ctx,
    Err(err) => return scim_error_response(err),
  };
  let user_id = match parse_uuid_param(&id, "User") {
    Ok(uid) => uid,
    Err(err) => return scim_error_response(err),
  };
  match svc.get_user(&base_url, user_id).await {
    Ok(payload) => scim_json_response(StatusCode::OK, payload),
    Err(err) => scim_error_response(err),
  }
}

#[instrument(skip_all)]
pub(crate) async fn replace_user_handler(
  State(state): State<ApiState>,
  headers: HeaderMap,
  Path(id): Path<String>,
  body: Bytes,
) -> Response {
  let (svc, actor, base_url) = match require_scim_context(&state, &headers).await {
    Ok(ctx) => ctx,
    Err(err) => return scim_error_response(err),
  };
  let user_id = match parse_uuid_param(&id, "User") {
    Ok(uid) => uid,
    Err(err) => return scim_error_response(err),
  };
  let req: ScimUserUpsertRequest = match parse_scim_body(&body) {
    Ok(req) => req,
    Err(err) => return scim_error_response(err),
  };
  match svc.replace_user(&base_url, user_id, req, actor).await {
    Ok(payload) => scim_json_response(StatusCode::OK, payload),
    Err(err) => scim_error_response(err),
  }
}

#[instrument(skip_all)]
pub(crate) async fn patch_user_handler(
  State(state): State<ApiState>,
  headers: HeaderMap,
  Path(id): Path<String>,
  body: Bytes,
) -> Response {
  let (svc, actor, base_url) = match require_scim_context(&state, &headers).await {
    Ok(ctx) => ctx,
    Err(err) => return scim_error_response(err),
  };
  let user_id = match parse_uuid_param(&id, "User") {
    Ok(uid) => uid,
    Err(err) => return scim_error_response(err),
  };
  let req: ScimPatchRequest = match parse_scim_body(&body) {
    Ok(req) => req,
    Err(err) => return scim_error_response(err),
  };
  match svc.patch_user(&base_url, user_id, req, actor).await {
    Ok(payload) => scim_json_response(StatusCode::OK, payload),
    Err(err) => scim_error_response(err),
  }
}

#[instrument(skip_all)]
pub(crate) async fn delete_user_handler(
  State(state): State<ApiState>,
  headers: HeaderMap,
  Path(id): Path<String>,
) -> Response {
  let (svc, actor, _base_url) = match require_scim_context(&state, &headers).await {
    Ok(ctx) => ctx,
    Err(err) => return scim_error_response(err),
  };
  let user_id = match parse_uuid_param(&id, "User") {
    Ok(uid) => uid,
    Err(err) => return scim_error_response(err),
  };
  match svc.delete_user(user_id, actor).await {
    Ok(()) => StatusCode::NO_CONTENT.into_response(),
    Err(err) => scim_error_response(err),
  }
}

#[instrument(skip_all)]
pub(crate) async fn list_groups_handler(
  State(state): State<ApiState>,
  headers: HeaderMap,
  Query(query): Query<ScimListQuery>,
) -> Response {
  match require_scim_context(&state, &headers).await {
    Ok((svc, _actor, base_url)) => match svc.list_groups(&base_url, query).await {
      Ok(payload) => scim_json_response(StatusCode::OK, payload),
      Err(err) => scim_error_response(err),
    },
    Err(err) => scim_error_response(err),
  }
}

#[instrument(skip_all)]
pub(crate) async fn create_group_handler(State(state): State<ApiState>, headers: HeaderMap, body: Bytes) -> Response {
  let (svc, actor, base_url) = match require_scim_context(&state, &headers).await {
    Ok(ctx) => ctx,
    Err(err) => return scim_error_response(err),
  };
  let req: ScimGroupUpsertRequest = match parse_scim_body(&body) {
    Ok(req) => req,
    Err(err) => return scim_error_response(err),
  };
  match svc.create_group(&base_url, req, actor).await {
    Ok(payload) => scim_json_response(StatusCode::CREATED, payload),
    Err(err) => scim_error_response(err),
  }
}

#[instrument(skip_all)]
pub(crate) async fn get_group_handler(
  State(state): State<ApiState>,
  headers: HeaderMap,
  Path(id): Path<String>,
) -> Response {
  let (svc, _actor, base_url) = match require_scim_context(&state, &headers).await {
    Ok(ctx) => ctx,
    Err(err) => return scim_error_response(err),
  };
  let unit_id = match parse_uuid_param(&id, "Group") {
    Ok(uid) => uid,
    Err(err) => return scim_error_response(err),
  };
  match svc.get_group(&base_url, unit_id).await {
    Ok(payload) => scim_json_response(StatusCode::OK, payload),
    Err(err) => scim_error_response(err),
  }
}

#[instrument(skip_all)]
pub(crate) async fn replace_group_handler(
  State(state): State<ApiState>,
  headers: HeaderMap,
  Path(id): Path<String>,
  body: Bytes,
) -> Response {
  let (svc, actor, base_url) = match require_scim_context(&state, &headers).await {
    Ok(ctx) => ctx,
    Err(err) => return scim_error_response(err),
  };
  let unit_id = match parse_uuid_param(&id, "Group") {
    Ok(uid) => uid,
    Err(err) => return scim_error_response(err),
  };
  let req: ScimGroupUpsertRequest = match parse_scim_body(&body) {
    Ok(req) => req,
    Err(err) => return scim_error_response(err),
  };
  match svc.replace_group(&base_url, unit_id, req, actor).await {
    Ok(payload) => scim_json_response(StatusCode::OK, payload),
    Err(err) => scim_error_response(err),
  }
}

#[instrument(skip_all)]
pub(crate) async fn patch_group_handler(
  State(state): State<ApiState>,
  headers: HeaderMap,
  Path(id): Path<String>,
  body: Bytes,
) -> Response {
  let (svc, actor, base_url) = match require_scim_context(&state, &headers).await {
    Ok(ctx) => ctx,
    Err(err) => return scim_error_response(err),
  };
  let unit_id = match parse_uuid_param(&id, "Group") {
    Ok(uid) => uid,
    Err(err) => return scim_error_response(err),
  };
  let req: ScimPatchRequest = match parse_scim_body(&body) {
    Ok(req) => req,
    Err(err) => return scim_error_response(err),
  };
  match svc.patch_group(&base_url, unit_id, req, actor).await {
    Ok(payload) => scim_json_response(StatusCode::OK, payload),
    Err(err) => scim_error_response(err),
  }
}

#[instrument(skip_all)]
pub(crate) async fn delete_group_handler(
  State(state): State<ApiState>,
  headers: HeaderMap,
  Path(id): Path<String>,
) -> Response {
  let (svc, actor, _base_url) = match require_scim_context(&state, &headers).await {
    Ok(ctx) => ctx,
    Err(err) => return scim_error_response(err),
  };
  let unit_id = match parse_uuid_param(&id, "Group") {
    Ok(uid) => uid,
    Err(err) => return scim_error_response(err),
  };
  match svc.delete_group(unit_id, actor).await {
    Ok(()) => StatusCode::NO_CONTENT.into_response(),
    Err(err) => scim_error_response(err),
  }
}
