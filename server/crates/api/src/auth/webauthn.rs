// SPDX-License-Identifier: AGPL-3.0-or-later
//! Thin Axum HTTP transport adapter for Passkeys / WebAuthn (FIDO2).
//!
//! All WebAuthn ceremony cryptography, CBOR/COSE verification, RP-ID /
//! `server.origin` binding, single-use Redis challenges, and sign-count
//! rollback detection live inside `myoxus_application::auth::webauthn`.

use axum::{
  Json,
  extract::State,
  http::{HeaderMap, header::USER_AGENT},
  response::{IntoResponse, Response},
};
use myoxus_application::auth::{
  SessionContext, WebAuthnAuthenticationBeginResponse, WebAuthnAuthenticationFinishInput, WebAuthnCredentialSummary,
  WebAuthnError, WebAuthnRegistrationBeginResponse, WebAuthnRegistrationFinishInput,
};
use myoxus_application::metrics::MetricsCategory;
use serde::Deserialize;
use tracing::instrument;
use uuid::Uuid;

use crate::{
  auth::base::{
    SESSION_COOKIE_NAME, create_session_user_response, finalize_authenticated_user_session, header_to_string,
    map_auth_error, map_mfa_error, parse_cookies, parse_uuid_cookie, x_forwarded_for,
  },
  error::ApiError,
  state::ApiState,
};

/// Request body for `POST /api/auth/webauthn/register/finish`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegisterFinishRequest {
  pub challenge_id: String,
  #[serde(rename = "clientDataJSON", alias = "clientDataJson")]
  pub client_data_json: String,
  pub attestation_object: String,
  #[serde(default)]
  pub label: Option<String>,
  #[serde(default)]
  pub transports: Vec<String>,
}

/// Request body for `POST /api/auth/webauthn/authenticate/begin`.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthenticateBeginRequest {
  #[serde(default)]
  pub email: Option<String>,
  #[serde(default)]
  pub mfa_challenge_token: Option<String>,
}

/// Request body for `POST /api/auth/webauthn/authenticate/finish`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthenticateFinishRequest {
  pub challenge_id: String,
  pub credential_id: String,
  #[serde(rename = "clientDataJSON", alias = "clientDataJson")]
  pub client_data_json: String,
  pub authenticator_data: String,
  pub signature: String,
  #[serde(default)]
  pub user_handle: Option<String>,
}

async fn effective_server_origin(state: &ApiState) -> String {
  state
    .effective_config()
    .await
    .value("server.origin")
    .and_then(|v| v.as_str().map(str::to_owned))
    .filter(|s| !s.trim().is_empty())
    .unwrap_or_else(|| state.config.server.origin.clone())
}

async fn require_active_session(
  state: &ApiState,
  headers: &HeaderMap,
) -> Result<myoxus_application::auth::SessionSnapshot, ApiError> {
  let cookies = parse_cookies(headers);
  let session_id = parse_uuid_cookie(&cookies, SESSION_COOKIE_NAME).ok_or_else(|| ApiError::Unauthorized {
    name: "AUTHENTICATION_REQUIRED".into(),
    message: "Authentication required".into(),
  })?;
  let snapshot = state
    .auth()
    .get_session_snapshot(session_id)
    .await
    .map_err(map_auth_error)?
    .ok_or_else(|| ApiError::Unauthorized {
      name: "AUTHENTICATION_REQUIRED".into(),
      message: "Authentication required".into(),
    })?;
  if snapshot.user.disabled {
    return Err(ApiError::Forbidden {
      name: "USER_DISABLED".into(),
      message: "Account is disabled".into(),
    });
  }
  Ok(snapshot)
}

pub(crate) fn map_webauthn_error(err: WebAuthnError) -> ApiError {
  match err {
    WebAuthnError::ChallengeExpired => ApiError::Unauthorized {
      name: "WEBAUTHN_CHALLENGE_EXPIRED".into(),
      message: err.to_string(),
    },
    WebAuthnError::OriginMismatch(msg) => ApiError::Forbidden {
      name: "WEBAUTHN_ORIGIN_MISMATCH".into(),
      message: msg,
    },
    WebAuthnError::InvalidPayload(msg) => ApiError::BadRequest {
      name: "WEBAUTHN_INVALID_PAYLOAD".into(),
      message: msg,
      data: None,
    },
    WebAuthnError::InvalidSignature => ApiError::Unauthorized {
      name: "WEBAUTHN_INVALID_SIGNATURE".into(),
      message: err.to_string(),
    },
    WebAuthnError::UserVerificationRequired => ApiError::Forbidden {
      name: "WEBAUTHN_USER_VERIFICATION_REQUIRED".into(),
      message: err.to_string(),
    },
    WebAuthnError::SignCountRollback => ApiError::Forbidden {
      name: "WEBAUTHN_SIGN_COUNT_ANOMALY".into(),
      message: err.to_string(),
    },
    WebAuthnError::CredentialAlreadyExists => ApiError::Conflict {
      name: "WEBAUTHN_CREDENTIAL_EXISTS".into(),
      message: err.to_string(),
    },
    WebAuthnError::CredentialNotFound => ApiError::Unauthorized {
      name: "WEBAUTHN_CREDENTIAL_NOT_FOUND".into(),
      message: err.to_string(),
    },
    WebAuthnError::CredentialLimitReached => ApiError::BadRequest {
      name: "WEBAUTHN_CREDENTIAL_LIMIT_REACHED".into(),
      message: err.to_string(),
      data: None,
    },
    WebAuthnError::InvalidLabel(msg) => ApiError::BadRequest {
      name: "WEBAUTHN_INVALID_LABEL".into(),
      message: msg,
      data: None,
    },
    WebAuthnError::Storage(msg) => ApiError::Internal(msg),
  }
}

/// `POST /api/auth/webauthn/register/begin` — create registration options for
/// the currently authenticated user.
#[instrument(skip(state, headers))]
pub async fn register_begin(
  State(state): State<ApiState>,
  headers: HeaderMap,
) -> Result<Json<WebAuthnRegistrationBeginResponse>, ApiError> {
  let snapshot = require_active_session(&state, &headers).await?;
  let webauthn = state
    .webauthn_service()
    .ok_or_else(|| ApiError::Internal("WebAuthn service is not configured".into()))?;
  let origin = effective_server_origin(&state).await;
  let rp_name = state.effective_config().await.mfa_policy().issuer;
  let options = webauthn
    .begin_registration(
      snapshot.user.id,
      &snapshot.user.email,
      snapshot.user.name.as_deref(),
      &origin,
      &rp_name,
    )
    .await
    .map_err(map_webauthn_error)?;
  Ok(Json(options))
}

/// `POST /api/auth/webauthn/register/finish` — verify attestation and persist
/// the newly registered passkey credential.
#[instrument(skip(state, headers, req))]
pub async fn register_finish(
  State(state): State<ApiState>,
  headers: HeaderMap,
  Json(req): Json<RegisterFinishRequest>,
) -> Result<Json<WebAuthnCredentialSummary>, ApiError> {
  let snapshot = require_active_session(&state, &headers).await?;
  let webauthn = state
    .webauthn_service()
    .ok_or_else(|| ApiError::Internal("WebAuthn service is not configured".into()))?;
  let origin = effective_server_origin(&state).await;
  let created = webauthn
    .finish_registration(
      snapshot.user.id,
      &origin,
      WebAuthnRegistrationFinishInput {
        challenge_id: req.challenge_id,
        client_data_json_b64: req.client_data_json,
        attestation_object_b64: req.attestation_object,
        label: req.label,
        transports: req.transports,
      },
    )
    .await
    .map_err(map_webauthn_error)?;

  record_webauthn_audit(
    &state,
    "auth.webauthn.registered",
    snapshot.user.id,
    serde_json::json!({
      "credentialId": created.id,
      "label": created.label,
    }),
  )
  .await;

  Ok(Json(created))
}

/// `POST /api/auth/webauthn/authenticate/begin` — create assertion options for
/// passwordless sign-in or MFA second-factor verification.
#[instrument(skip(state, req))]
pub async fn authenticate_begin(
  State(state): State<ApiState>,
  req: Option<Json<AuthenticateBeginRequest>>,
) -> Result<Json<WebAuthnAuthenticationBeginResponse>, ApiError> {
  let req = req.map(|Json(v)| v).unwrap_or_default();
  let webauthn = state
    .webauthn_service()
    .ok_or_else(|| ApiError::Internal("WebAuthn service is not configured".into()))?;
  let origin = effective_server_origin(&state).await;

  let (expected_user_id, mfa_token) = if let Some(token) = req
    .mfa_challenge_token
    .as_deref()
    .map(str::trim)
    .filter(|s| !s.is_empty())
  {
    let mfa = state
      .mfa_service()
      .ok_or_else(|| ApiError::Internal("MFA service is not configured".into()))?;
    let pending = mfa.peek_pending_challenge(token).await.map_err(map_mfa_error)?;
    (Some(pending.user_id), Some(token.to_string()))
  } else if let Some(email) = req.email.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
    let found_id = state
      .auth()
      .store
      .get_user_by_email(email)
      .await
      .map_err(map_auth_error)?
      .filter(|u| !u.disabled)
      .map(|u| u.id);
    (found_id, None)
  } else {
    (None, None)
  };

  let options = webauthn
    .begin_authentication(&origin, expected_user_id, mfa_token)
    .await
    .map_err(map_webauthn_error)?;

  Ok(Json(options))
}

/// `POST /api/auth/webauthn/authenticate/finish` — verify passkey assertion and
/// issue a standard authenticated Myoxus session.
#[instrument(skip(state, headers, req))]
pub async fn authenticate_finish(
  State(state): State<ApiState>,
  headers: HeaderMap,
  Json(req): Json<AuthenticateFinishRequest>,
) -> Result<Response, ApiError> {
  let webauthn = state
    .webauthn_service()
    .ok_or_else(|| ApiError::Internal("WebAuthn service is not configured".into()))?;
  let origin = effective_server_origin(&state).await;

  let verified = match webauthn
    .finish_authentication(
      &origin,
      WebAuthnAuthenticationFinishInput {
        challenge_id: req.challenge_id,
        credential_id_b64: req.credential_id,
        client_data_json_b64: req.client_data_json,
        authenticator_data_b64: req.authenticator_data,
        signature_b64: req.signature,
        user_handle_b64: req.user_handle,
      },
    )
    .await
  {
    Ok(v) => v,
    Err(WebAuthnError::SignCountRollback) => {
      state
        .metrics()
        .record(MetricsCategory::Auth, "user_signin_failed", &[("method", "webauthn")]);
      {
        use myoxus_domain::audit::{AuditActor, AuditCategory, AuditEvent};
        let event = AuditEvent::mutation(
          "auth.webauthn.sign_count_anomaly",
          AuditCategory::Auth,
          None,
          AuditActor::system(),
          None,
          None,
        );
        state.audit_recorder().record(event).await;
      }
      return Err(map_webauthn_error(WebAuthnError::SignCountRollback));
    }
    Err(err) => {
      state
        .metrics()
        .record(MetricsCategory::Auth, "user_signin_failed", &[("method", "webauthn")]);
      return Err(map_webauthn_error(err));
    }
  };

  let (previous_session_id, context, metric_method) = if let Some(ref mfa_token) = verified.mfa_challenge_token {
    let mfa = state
      .mfa_service()
      .ok_or_else(|| ApiError::Internal("MFA service is not configured".into()))?;
    let consumed = mfa
      .consume_pending_challenge_for_verified_factor(mfa_token, verified.user_id, "webauthn")
      .await
      .map_err(map_mfa_error)?;
    let ctx = SessionContext {
      user_agent: header_to_string(&headers, USER_AGENT).or(consumed.challenge.context.user_agent),
      ip_address: x_forwarded_for(&headers).or(consumed.challenge.context.ip_address),
    };
    (consumed.challenge.previous_session_id, ctx, "webauthn_mfa")
  } else {
    let cookies = parse_cookies(&headers);
    let prev = parse_uuid_cookie(&cookies, SESSION_COOKIE_NAME);
    let ctx = SessionContext {
      user_agent: header_to_string(&headers, USER_AGENT),
      ip_address: x_forwarded_for(&headers),
    };
    (prev, ctx, "webauthn")
  };

  let Some(user) = state
    .auth()
    .get_user_by_id(verified.user_id)
    .await
    .map_err(map_auth_error)?
  else {
    return Err(ApiError::Unauthorized {
      name: "WEBAUTHN_CREDENTIAL_NOT_FOUND".into(),
      message: "Account is no longer active".into(),
    });
  };
  if user.disabled {
    return Err(ApiError::Forbidden {
      name: "USER_DISABLED".into(),
      message: "Account is disabled".into(),
    });
  }

  let completed =
    finalize_authenticated_user_session(&state, user, context, previous_session_id, metric_method).await?;

  record_webauthn_audit(
    &state,
    "auth.webauthn.authenticated",
    completed.user.id,
    serde_json::json!({
      "credentialId": verified.credential_record_id,
      "mode": metric_method,
      "userVerified": verified.user_verified,
    }),
  )
  .await;

  Ok(create_session_user_response(&state, completed.user, completed.session).into_response())
}

async fn record_webauthn_audit(state: &ApiState, event_key: &str, user_id: Uuid, metadata: serde_json::Value) {
  use myoxus_domain::audit::{AuditActor, AuditCategory, AuditEvent, AuditTarget};
  let event = AuditEvent::mutation(
    event_key,
    AuditCategory::Auth,
    Some(AuditTarget::entity("user", user_id, None)),
    AuditActor::user(user_id, None),
    None,
    None,
  )
  .with_metadata(metadata);
  state.audit_recorder().record(event).await;
}
