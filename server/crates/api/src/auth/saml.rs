// SPDX-License-Identifier: AGPL-3.0-or-later
//! Thin Axum HTTP transport adapter for SP-initiated SAML 2.0 authentication.
//!
//! All SAML XML-DSig verification, replay defense, metadata parsing/generation,
//! and account lifecycle logic lives in [`myoxus_application::auth::saml::SamlService`].
//! This module handles only HTTP extraction, cookie issuance, shared OU sync
//! dispatch, redacted audit logging, and safe browser redirects.

use axum::{
  Form,
  extract::{Query, State},
  http::{HeaderMap, HeaderValue, StatusCode, header},
  response::{IntoResponse, Redirect, Response},
};
use chrono::Utc;
use serde::Deserialize;

use myoxus_application::auth::{SamlError, SessionContext};
use myoxus_application::metrics::MetricsCategory;
use myoxus_application::organization::validate_idp_login_claims;
use myoxus_domain::audit::{AuditActor, AuditCategory, AuditEvent, AuditTarget};
use myoxus_domain::entities::OrganizationUnitMemberSource;

use super::base::{add_session_cookies, header_to_string, map_auth_error, x_forwarded_for};
use super::oauth::validate_oauth_redirect_target;
use super::oidc::{idp_group_mapping_from_saml_config, map_idp_sync_error, reconcile_idp_group_memberships};
use super::sso::is_valid_server_resume_path;
use crate::{error::ApiError, state::ApiState};

#[derive(Debug, Deserialize)]
pub struct SamlLoginQuery {
  /// Optional post-login local redirect URI (e.g. `/workspace/...` or `/adminfrontend`).
  pub redirect_uri: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct SamlAcsForm {
  #[serde(rename = "SAMLResponse")]
  pub saml_response: String,
  #[serde(rename = "RelayState")]
  pub relay_state: Option<String>,
}

/// `GET /api/auth/saml/metadata` — serve SP Metadata XML (`application/samlmetadata+xml`).
///
/// Always served for the configured server origin (even while `auth.saml.enabled`
/// is still `false`) so administrators can upload SP metadata into their IdP
/// before enabling live SAML login.
pub async fn saml_metadata(State(state): State<ApiState>) -> Result<Response, ApiError> {
  let saml_service = state
    .saml_service()
    .ok_or_else(|| ApiError::Internal("SAML service is not configured".into()))?;
  let saml_config = state
    .effective_config()
    .await
    .saml()
    .map_err(|_| ApiError::Internal("SAML configuration is invalid".into()))?;
  let xml = saml_service
    .build_sp_metadata_xml(&saml_config, &state.config.server.origin)
    .map_err(map_saml_error)?;

  let mut resp = (StatusCode::OK, xml).into_response();
  resp.headers_mut().insert(
    header::CONTENT_TYPE,
    HeaderValue::from_static("application/samlmetadata+xml; charset=utf-8"),
  );
  resp
    .headers_mut()
    .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
  Ok(resp)
}

/// `GET /api/auth/saml/login` — start SP-initiated SAML 2.0 Web Browser SSO.
pub async fn saml_login(
  State(state): State<ApiState>,
  Query(query): Query<SamlLoginQuery>,
) -> Result<Response, ApiError> {
  let redirect_uri = match query.redirect_uri.as_deref().map(str::trim) {
    Some(target) if !target.is_empty() => {
      validate_oauth_redirect_target(target)?;
      Some(target.to_string())
    }
    _ => None,
  };

  let saml_service = state
    .saml_service()
    .ok_or_else(|| ApiError::Internal("SAML service is not configured".into()))?;
  let saml_config = state
    .effective_config()
    .await
    .saml()
    .map_err(|_| ApiError::BadRequest {
      name: "SAML_NOT_CONFIGURED".into(),
      message: "SAML authentication is not enabled or not completely configured".into(),
      data: None,
    })?;

  let initiation = saml_service
    .initiate_login(&saml_config, &state.config.server.origin, redirect_uri, None)
    .await
    .map_err(map_saml_error)?;

  let mut resp = Redirect::temporary(&initiation.redirect_url).into_response();
  resp
    .headers_mut()
    .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
  Ok(resp)
}

/// Initiate SP-initiated SAML 2.0 sign-in tagged with a validated server-local
/// resume path (called only through `api/src/auth/sso.rs`).
pub(crate) async fn start_saml_for_server_resume(
  state: &ApiState,
  server_resume_path: String,
) -> Result<String, ApiError> {
  if !is_valid_server_resume_path(&server_resume_path) {
    return Err(ApiError::BadRequest {
      name: "INVALID_REDIRECT_URI".into(),
      message: "Invalid server resume target".into(),
      data: None,
    });
  }

  let saml_service = state
    .saml_service()
    .ok_or_else(|| ApiError::Internal("SAML service is not configured".into()))?;
  let saml_config = state
    .effective_config()
    .await
    .saml()
    .map_err(|_| ApiError::BadRequest {
      name: "SAML_NOT_CONFIGURED".into(),
      message: "SAML authentication is not enabled or not completely configured".into(),
      data: None,
    })?;

  let initiation = saml_service
    .initiate_login(
      &saml_config,
      &state.config.server.origin,
      None,
      Some(server_resume_path),
    )
    .await
    .map_err(map_saml_error)?;

  Ok(initiation.redirect_url)
}

/// `POST /api/auth/saml/acs` — Assertion Consumer Service (HTTP-POST binding).
pub async fn saml_acs(
  State(state): State<ApiState>,
  headers: HeaderMap,
  Form(form): Form<SamlAcsForm>,
) -> Result<Response, ApiError> {
  let saml_service = state
    .saml_service()
    .ok_or_else(|| ApiError::Internal("SAML service is not configured".into()))?;
  let saml_config = state
    .effective_config()
    .await
    .saml()
    .map_err(|_| ApiError::BadRequest {
      name: "SAML_NOT_CONFIGURED".into(),
      message: "SAML authentication is not enabled or not completely configured".into(),
      data: None,
    })?;

  let verified = match saml_service
    .verify_and_consume_acs(
      &saml_config,
      &state.config.server.origin,
      &form.saml_response,
      form.relay_state.as_deref(),
      Utc::now(),
    )
    .await
  {
    Ok(verified) => verified,
    Err(error) => {
      tracing::warn!(
        provider = "saml",
        outcome = saml_error_code(&error),
        "SAML ACS verification rejected"
      );
      return Err(map_saml_error(error));
    }
  };

  let resume_path = verified
    .pending_request
    .server_resume_path
    .as_deref()
    .filter(|path| is_valid_server_resume_path(path))
    .map(ToOwned::to_owned);

  let result = complete_saml_session(&state, &headers, &saml_config, &verified.assertion).await;
  match result {
    Ok(completed) => {
      let target = if let Some(resume) = resume_path {
        resume
      } else if let Some(redirect) = verified
        .pending_request
        .redirect_uri
        .as_deref()
        .filter(|path| validate_oauth_redirect_target(path).is_ok() && *path != "CLOSE_POPUP")
      {
        redirect.to_string()
      } else {
        "/".to_string()
      };

      let mut resp = Redirect::to(&target).into_response();
      add_session_cookies(
        resp.headers_mut(),
        &state,
        completed.session.user_id,
        &completed.session,
      );
      resp
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
      Ok(resp)
    }
    Err(api_err) => {
      if let Some(resume) = resume_path {
        let sep = if resume.contains('?') { '&' } else { '?' };
        let target = format!("{resume}{sep}auth_error=sso_failed");
        let mut resp = Redirect::to(&target).into_response();
        resp
          .headers_mut()
          .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        return Ok(resp);
      }
      Err(api_err)
    }
  }
}

async fn complete_saml_session(
  state: &ApiState,
  headers: &HeaderMap,
  saml_config: &myoxus_contracts::saml_config::SamlConfig,
  assertion: &myoxus_application::auth::VerifiedSamlAssertion,
) -> Result<super::base::CompletedAuthSession, ApiError> {
  // Validate group claim policy fail-closed BEFORE provisioning any local account.
  let normalized_mapping = if saml_config.group_mapping.enabled {
    let mapping = idp_group_mapping_from_saml_config(&saml_config.group_mapping)?;
    validate_idp_login_claims(assertion.groups.as_deref(), &mapping).map_err(|err| map_idp_sync_error("SAML", err))?;
    Some(mapping)
  } else {
    None
  };

  let saml_service = state
    .saml_service()
    .ok_or_else(|| ApiError::Internal("SAML service is not configured".into()))?;
  let global_signup_allowed = crate::auth::base::is_signup_allowed(state).await;
  let email_domain_error = crate::auth::base::validate_email_domain_for_signup(state, &assertion.email)
    .await
    .err();

  let resolution = saml_service
    .resolve_or_provision_user(saml_config, assertion, global_signup_allowed, email_domain_error)
    .await
    .map_err(map_saml_error)?;

  let user = resolution.user;

  if let Some(mapping) = normalized_mapping {
    reconcile_idp_group_memberships(
      state,
      OrganizationUnitMemberSource::Saml,
      "saml",
      &assertion.name_id,
      user.id,
      assertion.groups.as_deref(),
      &mapping,
    )
    .await?;
  }

  if let Err(_err) = state
    .workspace()
    .ensure_personal_workspace(user.id, user.name.as_deref())
    .await
  {
    tracing::error!(
      user_id = %user.id,
      "failed to ensure personal workspace after SAML sign-in"
    );
  }

  let session_ctx = SessionContext {
    user_agent: header_to_string(headers, header::USER_AGENT),
    ip_address: x_forwarded_for(headers),
  };
  let session = state
    .auth()
    .create_user_session(user.id, session_ctx)
    .await
    .map_err(map_auth_error)?;

  state.metrics().record(
    MetricsCategory::Auth,
    if resolution.newly_created {
      "user_signup"
    } else {
      "user_signin"
    },
    &[("method", "saml"), ("provider", "saml")],
  );

  // Record redacted auth audit event (never storing raw XML, NameID, or groups).
  state
    .audit_recorder()
    .record(AuditEvent::mutation(
      if resolution.newly_created {
        "auth.saml.signup"
      } else {
        "auth.saml.signin"
      },
      AuditCategory::Auth,
      Some(AuditTarget::entity("user", user.id, None)),
      AuditActor::user(user.id, None),
      None,
      Some(serde_json::json!({
        "provider": "saml",
        "newlyCreated": resolution.newly_created,
        "newlyLinked": resolution.newly_linked,
        "groupCount": assertion.groups.as_ref().map_or(0, Vec::len),
      })),
    ))
    .await;

  tracing::info!(
    user_id = %user.id,
    provider = "saml",
    newly_created = resolution.newly_created,
    newly_linked = resolution.newly_linked,
    "SAML sign-in completed"
  );

  Ok(super::base::CompletedAuthSession { session, user })
}

fn saml_error_code(error: &SamlError) -> &'static str {
  match error {
    SamlError::NotConfigured => "SAML_NOT_CONFIGURED",
    SamlError::InvalidConfiguration(_) => "SAML_CONFIG_INVALID",
    SamlError::UnsafeXml(_) => "SAML_UNSAFE_XML",
    SamlError::InvalidXml(_) => "SAML_INVALID_XML",
    SamlError::InvalidSignature(_) => "SAML_INVALID_SIGNATURE",
    SamlError::InvalidAssertion(_) => "SAML_INVALID_ASSERTION",
    SamlError::UnsolicitedResponse => "SAML_UNSOLICITED_RESPONSE",
    SamlError::RelayStateMismatch => "SAML_RELAY_STATE_MISMATCH",
    SamlError::AssertionReplayed => "SAML_ASSERTION_REPLAYED",
    SamlError::UserDisabled => "USER_DISABLED",
    SamlError::UserDeleted => "USER_DELETED",
    SamlError::UnverifiedExistingAccount => "EMAIL_VERIFICATION_REQUIRED",
    SamlError::SignupDisabled => "SIGNUP_DISABLED",
    SamlError::EmailDomainDisallowed(_) => "EMAIL_DOMAIN_INVALID",
    SamlError::StateStore(_) => "SAML_STATE_UNAVAILABLE",
    SamlError::AuthStorage(_) => "AUTH_STORAGE_ERROR",
  }
}

fn map_saml_error(error: SamlError) -> ApiError {
  match error {
    SamlError::NotConfigured => ApiError::BadRequest {
      name: "SAML_NOT_CONFIGURED".into(),
      message: "SAML authentication is not enabled or not completely configured".into(),
      data: None,
    },
    SamlError::InvalidConfiguration(message) => ApiError::BadRequest {
      name: "SAML_CONFIG_INVALID".into(),
      message,
      data: None,
    },
    SamlError::UnsafeXml(_)
    | SamlError::InvalidXml(_)
    | SamlError::InvalidSignature(_)
    | SamlError::InvalidAssertion(_)
    | SamlError::UnsolicitedResponse
    | SamlError::RelayStateMismatch
    | SamlError::AssertionReplayed => ApiError::Unauthorized {
      name: saml_error_code(&error).into(),
      message: error.to_string(),
    },
    SamlError::UserDisabled => ApiError::Forbidden {
      name: "USER_DISABLED".into(),
      message: "User account is disabled".into(),
    },
    SamlError::UserDeleted => ApiError::Forbidden {
      name: "AUTHENTICATION_REQUIRED".into(),
      message: "Linked user account is no longer operational".into(),
    },
    SamlError::UnverifiedExistingAccount => ApiError::Forbidden {
      name: "EMAIL_VERIFICATION_REQUIRED".into(),
      message: "Existing account email must be verified before linking SAML".into(),
    },
    SamlError::SignupDisabled => ApiError::Forbidden {
      name: "SIGNUP_DISABLED".into(),
      message: "New user sign-up via SAML is disabled".into(),
    },
    SamlError::EmailDomainDisallowed(reason) => ApiError::Forbidden {
      name: "EMAIL_DOMAIN_INVALID".into(),
      message: reason,
    },
    SamlError::StateStore(_) | SamlError::AuthStorage(_) => {
      ApiError::Internal("SAML authentication service temporarily unavailable".into())
    }
  }
}
