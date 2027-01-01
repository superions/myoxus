// SPDX-License-Identifier: AGPL-3.0-or-later
//! Axum 0.8 `oxide-auth` authorization-server edge for instance-local MCP OAuth.
//!
//! Binds `oxide-auth-async`'s [`AuthorizationFlow`], [`AccessTokenFlow`] and
//! [`RefreshFlow`] over [`OAuthRequest`]/[`OAuthResponse`] with:
//! - Mandatory `S256` PKCE (`plain` disabled).
//! - Explicit RFC 8707 `resource` enforcement against canonical `<origin>/mcp`.
//! - Implicit, resource-owner password, and client-credentials grants disabled.
//! - Async [`OwnerSolicitor`] adapter delegating consent checks to an
//!   application port so no Tokio thread blocks on sync SQL.

use async_trait::async_trait;
use axum::body::Body;
use axum::extract::{Form, FromRequest, Query, State};
use axum::http::{HeaderMap, HeaderValue, Request, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use chrono::{Duration, Utc};
use myoxus_application::api_key::{
  check_scopes_admin_requirement, generate_key_material, hash_secret_token, is_global_admin_mcp_scope,
  scopes_require_global_admin,
};
use myoxus_application::mcp_oauth::{
  AuthRequestIssueContext, CimdClientResolver, MCP_OAUTH_AUTH_REQUEST_TTL_SECONDS, McpOAuthAuthorizer,
  McpOAuthAuthorizerPort, McpOAuthError, McpOAuthInstanceOrigin, McpOAuthIssuer, McpOAuthIssuerPort, McpOAuthRegistrar,
  McpOAuthStoreAdapter, NewAuthorizationRequest, OAuthConsentDecision, build_mcp_oauth_addons_with_context,
  eligible_optional_scope_groups, plan_oauth_authorization_scopes, resolve_oauth_consent_grant,
  validate_redirect_uri_against_cimd,
};
use oxide_auth::endpoint::{
  OAuthError, OwnerConsent, PreGrant, QueryParameter, Scopes, Solicitation, Template, WebResponse,
};
use oxide_auth::frontends::simple::extensions::AddonList;
use oxide_auth_async::endpoint::{
  Endpoint, Extension, OwnerSolicitor, access_token::AccessTokenFlow, authorization::AuthorizationFlow,
  refresh::RefreshFlow,
};
use oxide_auth_async::primitives::{Authorizer, Issuer, Registrar};
use oxide_auth_axum::{OAuthRequest, OAuthResponse, WebError};
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::Arc;
use thiserror::Error;
use uuid::Uuid;

use crate::auth::base::{
  PasswordSignInOutcome, add_session_cookies, append_cookie, complete_magic_link_sign_in, complete_mfa_sign_in,
  complete_password_sign_in, honeypot_triggered, parse_cookies, request_magic_link_sign_in,
  resolve_active_cookie_session,
};
use crate::auth::sso::{SsoProviderDescriptor, list_enabled_sso_providers, start_sso_sign_in};
use crate::state::ApiState;

const MCP_OAUTH_CSRF_COOKIE_NAME: &str = "myoxus_mcp_oauth_csrf";
const MCP_OAUTH_CONN_CSRF_COOKIE_NAME: &str = "myoxus_mcp_oauth_conn_csrf";
const MCP_OAUTH_CSRF_PREFIX: &str = "myoxus_csrf_";
const MCP_OAUTH_CONN_CSRF_TTL_SECONDS: i64 = 3600;
const MCP_OAUTH_HTML_CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self'; connect-src 'self'; form-action 'self' https: http://127.0.0.1:* http://localhost:*; frame-ancestors 'none'; base-uri 'none'";

fn detect_request_locale(headers: &HeaderMap) -> &'static str {
  let Some(raw) = headers.get(header::ACCEPT_LANGUAGE).and_then(|v| v.to_str().ok()) else {
    return "en";
  };
  for part in raw.split(',') {
    let lang = part.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    if lang.starts_with("de") {
      return "de";
    }
    if lang.starts_with("fr") {
      return "fr";
    }
    if lang.starts_with("es") {
      return "es";
    }
    if lang.starts_with("en") {
      return "en";
    }
  }
  "en"
}

async fn resolve_brand_logo_url(state: &ApiState) -> Option<String> {
  let pool = state.metrics_pool()?;
  let branding = myoxus_infrastructure::branding::load_app_server_branding(&pool)
    .await
    .ok()?;
  let url = branding.logo.and_then(|asset| asset.public_url)?;
  // Admit only same-origin relative paths so `img-src 'self' data:` holds and
  // untrusted external origins can never enter the OAuth page.
  if url.starts_with('/') && !url.starts_with("//") {
    Some(url)
  } else {
    None
  }
}

async fn render_mcp_oauth_html(
  state: &ApiState,
  status: StatusCode,
  mut context: myoxus_public_render::McpOAuthPageContext<'_>,
) -> Response {
  let Ok(renderer) = state.html_renderer() else {
    return with_no_store(
      (
        StatusCode::SERVICE_UNAVAILABLE,
        "MCP OAuth HTML template catalog is unavailable",
      )
        .into_response(),
    );
  };
  let resolved_logo = if context.brand_logo_url.is_none() {
    resolve_brand_logo_url(state).await
  } else {
    None
  };
  if let Some(ref url) = resolved_logo {
    context.brand_logo_url = Some(url.as_str());
  }
  match myoxus_public_render::render_mcp_oauth_page(&renderer, &context) {
    Ok(html) => {
      let mut resp = (status, html).into_response();
      let h = resp.headers_mut();
      h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
      );
      h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(MCP_OAUTH_HTML_CSP),
      );
      h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
      h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
      h.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
      with_no_store(resp)
    }
    Err(err) => {
      tracing::error!(error = %err, "failed to render mcp_oauth.html.tera");
      with_no_store(StatusCode::INTERNAL_SERVER_ERROR.into_response())
    }
  }
}

fn build_scope_views(
  state: &ApiState,
  locale: &str,
  scopes: &[String],
) -> Vec<myoxus_public_render::McpOAuthScopeView> {
  let renderer = state.html_renderer().ok();
  scopes
    .iter()
    .map(|code| myoxus_public_render::McpOAuthScopeView {
      code: code.clone(),
      description: renderer
        .as_deref()
        .map(|r| myoxus_public_render::localize_mcp_oauth_scope(r, locale, code))
        .unwrap_or_else(|| code.clone()),
      input_id: myoxus_public_render::mcp_oauth_scope_input_id(code),
      elevated: is_global_admin_mcp_scope(code),
    })
    .collect()
}

fn build_optional_scope_group_views(
  state: &ApiState,
  locale: &str,
  is_active_global_admin: bool,
) -> Vec<myoxus_public_render::McpOAuthOptionalScopeGroupView> {
  let renderer = state.html_renderer().ok();
  eligible_optional_scope_groups(is_active_global_admin)
    .into_iter()
    .map(|group| {
      let id = group.id.as_str().to_string();
      let title = renderer
        .as_deref()
        .map(|r| myoxus_public_render::localize_mcp_oauth_scope_group_title(r, locale, &id))
        .unwrap_or_else(|| id.clone());
      let scopes = group
        .scopes
        .iter()
        .map(|&code| myoxus_public_render::McpOAuthScopeView {
          code: code.to_string(),
          description: renderer
            .as_deref()
            .map(|r| myoxus_public_render::localize_mcp_oauth_scope(r, locale, code))
            .unwrap_or_else(|| code.to_string()),
          input_id: myoxus_public_render::mcp_oauth_scope_input_id(code),
          elevated: is_global_admin_mcp_scope(code),
        })
        .collect();
      myoxus_public_render::McpOAuthOptionalScopeGroupView {
        id,
        title,
        admin_only: group.admin_only,
        scopes,
      }
    })
    .collect()
}

/// Authoritative live global-administrator check (`is_admin && !disabled`) read
/// directly from the auth store rather than cached session snapshots.
async fn resolve_is_active_global_admin(state: &ApiState, user_id: myoxus_domain::ids::UserId) -> bool {
  match state.auth().get_user_by_id(user_id).await {
    Ok(Some(user)) => user.is_admin && !user.disabled,
    _ => false,
  }
}

fn build_sso_provider_views(providers: &[SsoProviderDescriptor]) -> Vec<myoxus_public_render::McpOAuthSsoProviderView> {
  providers
    .iter()
    .map(|provider| myoxus_public_render::McpOAuthSsoProviderView {
      id: provider.id.clone(),
      label: provider.label.clone(),
    })
    .collect()
}

/// `GET /api/auth/mcp/oauth/assets/mcp-oauth.js` — serves the minimal
/// same-origin transport script from the immutable `HtmlRenderer` catalog so
/// `mcp_oauth.html.tera` enforces strict `script-src 'self'` with zero inline
/// scripts and zero Web/Core frontend bundle dependencies.
pub async fn mcp_oauth_js_asset_handler(State(state): State<ApiState>) -> Response {
  let Ok(renderer) = state.html_renderer() else {
    return StatusCode::NOT_FOUND.into_response();
  };
  let mut resp = (StatusCode::OK, renderer.mcp_oauth_js().to_string()).into_response();
  let h = resp.headers_mut();
  h.insert(
    header::CONTENT_TYPE,
    HeaderValue::from_static("text/javascript; charset=utf-8"),
  );
  h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
  h.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, max-age=300"));
  resp
}

/// Edge-level error returned when executing an `oxide-auth` flow.
#[derive(Debug, Error)]
pub enum McpOAuthFlowError {
  #[error("OAuth protocol error: {0:?}")]
  Protocol(OAuthError),
  #[error("OAuth HTTP adapter error: {0:?}")]
  Web(WebError),
}

/// Application-facing consent port invoked by [`McpOAuthOwnerSolicitor`] during
/// `AuthorizationFlow`.
#[async_trait]
pub trait McpOAuthConsentPort: Send + Sync {
  async fn evaluate_consent(
    &self,
    request: &OAuthRequest,
    pre_grant: &PreGrant,
    state: Option<&str>,
  ) -> OwnerConsent<OAuthResponse>;
}

/// Async `oxide_auth_async::endpoint::OwnerSolicitor` adapter delegating consent
/// decisions to [`McpOAuthConsentPort`].
pub struct McpOAuthOwnerSolicitor {
  port: Arc<dyn McpOAuthConsentPort>,
}

impl McpOAuthOwnerSolicitor {
  pub fn new(port: Arc<dyn McpOAuthConsentPort>) -> Self {
    Self { port }
  }
}

#[async_trait]
impl OwnerSolicitor<OAuthRequest> for McpOAuthOwnerSolicitor {
  async fn check_consent(
    &mut self,
    req: &mut OAuthRequest,
    solicitation: Solicitation<'_>,
  ) -> OwnerConsent<OAuthResponse> {
    self
      .port
      .evaluate_consent(req, solicitation.pre_grant(), solicitation.state())
      .await
  }
}

/// `oxide_auth_async::endpoint::Endpoint` implementation wiring Myoxus's async
/// CIMD registrar, transactional authorizer/issuer, consent solicitor, and
/// mandatory `S256` PKCE + RFC 8707 `resource` addons.
pub struct McpOAuthEndpoint {
  registrar: McpOAuthRegistrar,
  authorizer: McpOAuthAuthorizer,
  issuer: McpOAuthIssuer,
  solicitor: Option<McpOAuthOwnerSolicitor>,
  addons: AddonList,
}

impl McpOAuthEndpoint {
  pub fn new(
    resolver: Arc<dyn CimdClientResolver>,
    authorizer: Arc<dyn McpOAuthAuthorizerPort>,
    issuer: Arc<dyn McpOAuthIssuerPort>,
    solicitor: Option<Arc<dyn McpOAuthConsentPort>>,
    origin: &McpOAuthInstanceOrigin,
  ) -> Self {
    Self::new_with_auth_context(resolver, authorizer, issuer, solicitor, origin, None)
  }

  pub fn new_with_auth_context(
    resolver: Arc<dyn CimdClientResolver>,
    authorizer: Arc<dyn McpOAuthAuthorizerPort>,
    issuer: Arc<dyn McpOAuthIssuerPort>,
    solicitor: Option<Arc<dyn McpOAuthConsentPort>>,
    origin: &McpOAuthInstanceOrigin,
    auth_context: Option<&AuthRequestIssueContext>,
  ) -> Self {
    Self {
      registrar: McpOAuthRegistrar::new(resolver),
      authorizer: McpOAuthAuthorizer::new(authorizer),
      issuer: McpOAuthIssuer::new(issuer),
      solicitor: solicitor.map(McpOAuthOwnerSolicitor::new),
      addons: build_mcp_oauth_addons_with_context(origin.resource(), auth_context),
    }
  }
}

/// Consent solicitor port bound to an already-verified authenticated user's
/// explicit Allow decision on `POST /api/auth/mcp/oauth/consent`.
struct ApprovedOwnerConsentPort {
  owner_id: String,
}

#[async_trait]
impl McpOAuthConsentPort for ApprovedOwnerConsentPort {
  async fn evaluate_consent(
    &self,
    _request: &OAuthRequest,
    _pre_grant: &PreGrant,
    _state: Option<&str>,
  ) -> OwnerConsent<OAuthResponse> {
    OwnerConsent::Authorized(self.owner_id.clone())
  }
}

impl Endpoint<OAuthRequest> for McpOAuthEndpoint {
  type Error = McpOAuthFlowError;

  fn registrar(&self) -> Option<&(dyn Registrar + Sync)> {
    Some(&self.registrar)
  }

  fn authorizer_mut(&mut self) -> Option<&mut (dyn Authorizer + Send)> {
    Some(&mut self.authorizer)
  }

  fn issuer_mut(&mut self) -> Option<&mut (dyn Issuer + Send)> {
    Some(&mut self.issuer)
  }

  fn owner_solicitor(&mut self) -> Option<&mut (dyn OwnerSolicitor<OAuthRequest> + Send)> {
    self
      .solicitor
      .as_mut()
      .map(|s| s as &mut (dyn OwnerSolicitor<OAuthRequest> + Send))
  }

  fn scopes(&mut self) -> Option<&mut dyn Scopes<OAuthRequest>> {
    None
  }

  fn response(&mut self, _request: &mut OAuthRequest, _kind: Template) -> Result<OAuthResponse, Self::Error> {
    Ok(OAuthResponse::default())
  }

  fn error(&mut self, err: OAuthError) -> Self::Error {
    McpOAuthFlowError::Protocol(err)
  }

  fn web_error(&mut self, err: WebError) -> Self::Error {
    McpOAuthFlowError::Web(err)
  }

  fn extension(&mut self) -> Option<&mut (dyn Extension + Send)> {
    Some(&mut self.addons)
  }
}

/// Executes the `authorization_code` authorization flow over [`McpOAuthEndpoint`].
///
/// Explicitly enforces:
/// - `response_type=code` only (implicit `token` grant is rejected).
/// - Required `S256` PKCE (`plain` rejected by `Pkce::required()`).
/// - Canonical RFC 8707 `resource` (`<origin>/mcp`) when provided.
pub async fn execute_authorization_flow(
  endpoint: McpOAuthEndpoint,
  origin: &McpOAuthInstanceOrigin,
  request: OAuthRequest,
) -> Result<OAuthResponse, McpOAuthFlowError> {
  if let Some(query) = request.query() {
    if query
      .unique_value("response_type")
      .as_deref()
      .is_some_and(|rt| rt != "code")
    {
      return Ok(json_oauth_error(
        "unsupported_response_type",
        "Only authorization code flow (response_type=code) is supported",
      ));
    }
    if let Some(resource) = query.unique_value("resource")
      && origin.validate_resource(&resource).is_err()
    {
      return Ok(json_oauth_error(
        "invalid_target",
        "Requested resource does not match this instance's canonical MCP endpoint",
      ));
    }
  }

  let mut flow = AuthorizationFlow::prepare(endpoint)?;
  flow.execute(request).await
}

/// Executes the token endpoint over [`McpOAuthEndpoint`], admitting ONLY
/// `authorization_code` (via [`AccessTokenFlow`]) and `refresh_token` (via
/// [`RefreshFlow`]).
///
/// Explicitly disables `password`, `client_credentials`, and unknown grant types,
/// and validates RFC 8707 `resource` at the HTTP edge for both flows.
pub async fn execute_token_flow(
  endpoint: McpOAuthEndpoint,
  origin: &McpOAuthInstanceOrigin,
  request: OAuthRequest,
) -> Result<OAuthResponse, McpOAuthFlowError> {
  let Some(body) = request.body() else {
    return Ok(json_oauth_error(
      "invalid_request",
      "Token request must be application/x-www-form-urlencoded",
    ));
  };

  if let Some(resource) = body.unique_value("resource")
    && origin.validate_resource(&resource).is_err()
  {
    return Ok(json_oauth_error(
      "invalid_target",
      "Requested resource does not match this instance's canonical MCP endpoint",
    ));
  }

  match body.unique_value("grant_type").as_deref() {
    Some("authorization_code") => {
      let mut flow = AccessTokenFlow::prepare(endpoint)?;
      // Public CIMD clients pass `client_id` in the form body without client secrets.
      flow.allow_credentials_in_body(false);
      flow.execute(request).await
    }
    Some("refresh_token") => {
      let mut flow = RefreshFlow::prepare(endpoint)?;
      flow.execute(request).await
    }
    Some(_) => Ok(json_oauth_error(
      "unsupported_grant_type",
      "Only authorization_code and refresh_token grants are supported",
    )),
    None => Ok(json_oauth_error("invalid_request", "Missing grant_type parameter")),
  }
}

fn json_oauth_error(code: &str, description: &str) -> OAuthResponse {
  let mut resp = OAuthResponse::default();
  let _ = resp.client_error();
  let payload = serde_json::json!({
    "error": code,
    "error_description": description,
  });
  let _ = resp.body_json(&payload.to_string());
  resp
}

impl IntoResponse for McpOAuthFlowError {
  fn into_response(self) -> axum::response::Response {
    let response = match self {
      McpOAuthFlowError::Protocol(OAuthError::DenySilently) => (
        StatusCode::BAD_REQUEST,
        axum::Json(serde_json::json!({
          "error": "invalid_request",
          "error_description": "Invalid OAuth client or redirect_uri",
        })),
      )
        .into_response(),
      McpOAuthFlowError::Protocol(OAuthError::BadRequest) | McpOAuthFlowError::Web(_) => (
        StatusCode::BAD_REQUEST,
        axum::Json(serde_json::json!({
          "error": "invalid_request",
          "error_description": "Malformed OAuth request",
        })),
      )
        .into_response(),
      McpOAuthFlowError::Protocol(OAuthError::PrimitiveError) => (
        StatusCode::INTERNAL_SERVER_ERROR,
        axum::Json(serde_json::json!({
          "error": "server_error",
          "error_description": "OAuth authorization server error",
        })),
      )
        .into_response(),
    };
    with_no_store(response)
  }
}

fn with_no_store(mut response: Response) -> Response {
  response
    .headers_mut()
    .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
  response
    .headers_mut()
    .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
  response
}

async fn resolve_enabled_oauth_origin(state: &ApiState) -> Result<McpOAuthInstanceOrigin, Response> {
  let effective = state.effective_config().await;
  if !effective.mcp_oauth_effectively_enabled() {
    return Err(with_no_store(StatusCode::NOT_FOUND.into_response()));
  }
  effective.mcp_oauth_instance_origin().map_err(|_| {
    with_no_store(
      (
        StatusCode::SERVICE_UNAVAILABLE,
        axum::Json(serde_json::json!({
          "error": "server_error",
          "error_description": "Instance server.origin is not eligible for MCP OAuth (HTTPS required)",
        })),
      )
        .into_response(),
    )
  })
}

/// `GET /.well-known/oauth-protected-resource/mcp` and
/// `GET /.well-known/oauth-protected-resource` (RFC 9728).
///
/// Always derives canonical `<origin>/mcp` resource and `<origin>` issuer from
/// effective `server.origin`, never from request `Host` or forwarded headers.
/// Omits optional `scopes_supported` so automatic CIMD clients default to readonly.
pub async fn protected_resource_metadata_handler(State(state): State<ApiState>) -> Response {
  let origin = match resolve_enabled_oauth_origin(&state).await {
    Ok(origin) => origin,
    Err(resp) => return resp,
  };
  let body = serde_json::json!({
    "resource": origin.resource(),
    "authorization_servers": [origin.issuer()],
    "bearer_methods_supported": ["header"],
  });
  with_no_store((StatusCode::OK, axum::Json(body)).into_response())
}

/// `GET /.well-known/oauth-authorization-server` (RFC 8414).
///
/// Advertises instance-bound issuer, `S256` PKCE, `authorization_code` +
/// `refresh_token`, public `"none"` auth method, RFC 9207 `iss`, and
/// `"client_id_metadata_document_supported": true` (no DCR endpoint, no
/// `scopes_supported`).
pub async fn authorization_server_metadata_handler(State(state): State<ApiState>) -> Response {
  let origin = match resolve_enabled_oauth_origin(&state).await {
    Ok(origin) => origin,
    Err(resp) => return resp,
  };
  let issuer = origin.issuer();
  let body = serde_json::json!({
    "issuer": issuer,
    "authorization_endpoint": format!("{issuer}/api/auth/mcp/oauth/authorize"),
    "token_endpoint": format!("{issuer}/api/auth/mcp/oauth/token"),
    "revocation_endpoint": format!("{issuer}/api/auth/mcp/oauth/revoke"),
    "response_types_supported": ["code"],
    "grant_types_supported": ["authorization_code", "refresh_token"],
    "code_challenge_methods_supported": ["S256"],
    "token_endpoint_auth_methods_supported": ["none"],
    "revocation_endpoint_auth_methods_supported": ["none"],
    "authorization_response_iss_parameter_supported": true,
    "client_id_metadata_document_supported": true,
  });
  with_no_store((StatusCode::OK, axum::Json(body)).into_response())
}

/// `POST /api/auth/mcp/oauth/token` — form-encoded OAuth token exchange and
/// in-place refresh rotation endpoint.
pub async fn token_handler(State(state): State<ApiState>, request: OAuthRequest) -> Response {
  let origin = match resolve_enabled_oauth_origin(&state).await {
    Ok(origin) => origin,
    Err(resp) => return resp,
  };
  let Some(store) = state.mcp_oauth_store() else {
    return with_no_store(
      (
        StatusCode::SERVICE_UNAVAILABLE,
        axum::Json(serde_json::json!({
          "error": "temporarily_unavailable",
          "error_description": "MCP OAuth store is unavailable",
        })),
      )
        .into_response(),
    );
  };

  let attempted_code = request
    .body()
    .filter(|body| body.unique_value("grant_type").as_deref() == Some("authorization_code"))
    .and_then(|body| body.unique_value("code"))
    .map(|code| code.into_owned());

  let adapter = Arc::new(McpOAuthStoreAdapter::new(store.clone()));
  let endpoint = McpOAuthEndpoint::new(state.mcp_oauth_cimd_resolver(), adapter.clone(), adapter, None, &origin);

  match execute_token_flow(endpoint, &origin, request).await {
    Ok(oauth_resp) => {
      let response = oauth_resp.into_response();
      // Burn an intercepted/failed authorization code on invalid PKCE/redirect/resource
      // exchange so single-use codes cannot be brute-forced or replayed.
      if !response.status().is_success()
        && let Some(raw_code) = attempted_code
      {
        let _ = store.burn_authorization_code(&hash_secret_token(&raw_code)).await;
      }
      with_no_store(response)
    }
    Err(err) => {
      if let Some(raw_code) = attempted_code {
        let _ = store.burn_authorization_code(&hash_secret_token(&raw_code)).await;
      }
      err.into_response()
    }
  }
}

#[derive(Debug, Deserialize)]
pub struct RevokeForm {
  pub token: Option<String>,
  #[serde(default)]
  pub client_id: Option<String>,
}

/// `POST /api/auth/mcp/oauth/revoke` — RFC 7009 form-encoded token revocation.
///
/// Remains available for owner revocation even when `mcp.oauth.enabled` is
/// disabled so existing grants can always be revoked without restart. Only
/// revokes OAuth-backed grants (never manual API keys).
pub async fn revoke_handler(State(state): State<ApiState>, Form(form): Form<RevokeForm>) -> Response {
  let Some(store) = state.mcp_oauth_store() else {
    return with_no_store(StatusCode::SERVICE_UNAVAILABLE.into_response());
  };
  let Some(token) = form.token.as_deref().map(str::trim).filter(|t| !t.is_empty()) else {
    return with_no_store(
      (
        StatusCode::BAD_REQUEST,
        axum::Json(serde_json::json!({
          "error": "invalid_request",
          "error_description": "Missing token parameter",
        })),
      )
        .into_response(),
    );
  };
  let expected_client_id = form.client_id.as_deref().map(str::trim).filter(|c| !c.is_empty());
  if let Err(err) = store
    .revoke_by_token_hash(&hash_secret_token(token), expected_client_id)
    .await
  {
    tracing::warn!(error = %err, "failed to revoke MCP OAuth token");
    return with_no_store(StatusCode::INTERNAL_SERVER_ERROR.into_response());
  }
  with_no_store(StatusCode::OK.into_response())
}

fn set_mcp_oauth_csrf_cookie(headers: &mut HeaderMap, origin: &McpOAuthInstanceOrigin, csrf_token: &str) {
  let secure_flag = if origin.issuer().starts_with("https://") {
    "; Secure"
  } else {
    ""
  };
  append_cookie(
    headers,
    MCP_OAUTH_CSRF_COOKIE_NAME,
    csrf_token,
    &format!(
      "Path=/api/auth/mcp/oauth; HttpOnly; SameSite=Lax; Max-Age={MCP_OAUTH_AUTH_REQUEST_TTL_SECONDS}{secure_flag}"
    ),
  );
}

fn clear_mcp_oauth_csrf_cookie(headers: &mut HeaderMap, origin: &McpOAuthInstanceOrigin) {
  let secure_flag = if origin.issuer().starts_with("https://") {
    "; Secure"
  } else {
    ""
  };
  append_cookie(
    headers,
    MCP_OAUTH_CSRF_COOKIE_NAME,
    "",
    &format!("Path=/api/auth/mcp/oauth; HttpOnly; SameSite=Lax; Max-Age=0{secure_flag}"),
  );
}

fn verify_mcp_oauth_csrf(headers: &HeaderMap, form_csrf: &str, expected_hash: &str) -> bool {
  let cookies = parse_cookies(headers);
  let Some(cookie_csrf) = cookies.get(MCP_OAUTH_CSRF_COOKIE_NAME) else {
    return false;
  };
  if form_csrf.is_empty() || cookie_csrf != form_csrf {
    return false;
  }
  hash_secret_token(form_csrf) == expected_hash
}

fn append_redirect_query(base: &str, params: &[(&str, &str)]) -> String {
  let mut url = match reqwest::Url::parse(base) {
    Ok(u) => u,
    Err(_) => return base.to_string(),
  };
  {
    let mut pairs = url.query_pairs_mut();
    for (k, v) in params {
      pairs.append_pair(k, v);
    }
  }
  url.to_string()
}

fn build_verified_error_redirect(
  redirect_uri: &str,
  origin: &McpOAuthInstanceOrigin,
  state: Option<&str>,
  error: &str,
  description: &str,
) -> Response {
  let mut params = vec![
    ("error", error),
    ("error_description", description),
    ("iss", origin.issuer()),
  ];
  if let Some(st) = state {
    params.push(("state", st));
  }
  let target = append_redirect_query(redirect_uri, &params);
  with_no_store(Redirect::to(&target).into_response())
}

fn prefers_json(headers: &HeaderMap) -> bool {
  headers
    .get(header::ACCEPT)
    .and_then(|v| v.to_str().ok())
    .is_some_and(|accept| accept.contains("application/json") && !accept.contains("text/html"))
}

fn parse_bool_form_flag(raw: Option<&str>) -> bool {
  matches!(
    raw.map(str::trim).map(str::to_ascii_lowercase).as_deref(),
    Some("1" | "true" | "on" | "yes")
  )
}

#[derive(Debug, Deserialize, Default)]
pub struct AuthorizeQuery {
  #[serde(default)]
  pub request_id: Option<String>,
  #[serde(default)]
  pub client_id: Option<String>,
  #[serde(default)]
  pub redirect_uri: Option<String>,
  #[serde(default)]
  pub response_type: Option<String>,
  #[serde(default)]
  pub code_challenge: Option<String>,
  #[serde(default)]
  pub code_challenge_method: Option<String>,
  #[serde(default)]
  pub scope: Option<String>,
  #[serde(default)]
  pub state: Option<String>,
  #[serde(default)]
  pub resource: Option<String>,
  #[serde(default)]
  pub auth_error: Option<String>,
}

/// `GET /api/auth/mcp/oauth/authorize` — validates a fresh OAuth authorization
/// request (persisting intent + per-flow CSRF cookie) or resumes an existing
/// `request_id` after password, magic-link/OTP, or upstream SSO/OIDC sign-in.
///
/// Rejects invalid `client_id` / `redirect_uri` locally without redirecting.
/// Fails closed if the active session cookie switched to a different account
/// or session than the one bound to `request_id`.
async fn render_authorize_or_json(
  state: &ApiState,
  headers: &HeaderMap,
  status: StatusCode,
  page_state: myoxus_public_render::McpOAuthPageState,
  origin: &McpOAuthInstanceOrigin,
  json_body: serde_json::Value,
  context: myoxus_public_render::McpOAuthPageContext<'_>,
) -> Response {
  if prefers_json(headers) {
    return with_no_store((status, axum::Json(json_body)).into_response());
  }
  let _ = origin;
  let _ = page_state;
  render_mcp_oauth_html(state, status, context).await
}

async fn render_error_state(
  state: &ApiState,
  headers: &HeaderMap,
  status: StatusCode,
  page_state: myoxus_public_render::McpOAuthPageState,
  origin: Option<&McpOAuthInstanceOrigin>,
  error_code: &str,
  description: &str,
) -> Response {
  if prefers_json(headers) {
    return with_no_store(
      (
        status,
        axum::Json(serde_json::json!({
          "error": error_code,
          "error_description": description,
        })),
      )
        .into_response(),
    );
  }
  let locale = detect_request_locale(headers);
  render_mcp_oauth_html(
    state,
    status,
    myoxus_public_render::McpOAuthPageContext {
      state: page_state,
      locale,
      brand_logo_url: None,
      instance_origin: origin.map(McpOAuthInstanceOrigin::issuer),
      request_id: None,
      csrf_token: None,
      login_target: None,
      account_email: None,
      account_name: None,
      client_name: None,
      client_origin: None,
      requested_scopes: Vec::new(),
      optional_scope_groups: Vec::new(),
      has_elevated_requested_scopes: false,
      can_offer_optional_write: false,
      can_issue_refresh_token: false,
      captcha_enabled: state.captcha().is_enabled(),
      sso_providers: Vec::new(),
      grants: Vec::new(),
      error_message: Some(description),
      status_notice: None,
    },
  )
  .await
}

pub async fn authorize_handler(
  State(state): State<ApiState>,
  headers: HeaderMap,
  Query(query): Query<AuthorizeQuery>,
) -> Response {
  let origin = match resolve_enabled_oauth_origin(&state).await {
    Ok(origin) => origin,
    Err(resp) => return resp,
  };
  let Some(store) = state.mcp_oauth_store() else {
    return render_error_state(
      &state,
      &headers,
      StatusCode::SERVICE_UNAVAILABLE,
      myoxus_public_render::McpOAuthPageState::SubmissionError,
      Some(&origin),
      "temporarily_unavailable",
      "MCP OAuth store is unavailable",
    )
    .await;
  };

  let locale = detect_request_locale(&headers);
  let captcha_enabled = state.captcha().is_enabled();
  let active_session = resolve_active_cookie_session(&state, &headers)
    .await
    .unwrap_or_default();
  let sso_descriptors = list_enabled_sso_providers(&state).await;
  let sso_providers: Vec<String> = sso_descriptors.iter().map(|provider| provider.id.clone()).collect();
  let sso_views = build_sso_provider_views(&sso_descriptors);

  // Resume flow: `GET /api/auth/mcp/oauth/authorize?request_id=<uuid>`
  if let Some(raw_req_id) = query.request_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
    let Ok(request_id) = Uuid::parse_str(raw_req_id) else {
      return render_error_state(
        &state,
        &headers,
        StatusCode::BAD_REQUEST,
        myoxus_public_render::McpOAuthPageState::InvalidRequest,
        Some(&origin),
        "invalid_request",
        "Invalid authorization request identifier",
      )
      .await;
    };
    let record = match store.find_authorization_request(request_id).await {
      Ok(Some(rec)) if rec.consumed_at.is_none() && rec.code_issued_at.is_none() && rec.expires_at > Utc::now() => rec,
      _ => {
        return render_error_state(
          &state,
          &headers,
          StatusCode::BAD_REQUEST,
          myoxus_public_render::McpOAuthPageState::Expired,
          Some(&origin),
          "invalid_request",
          "Authorization request is invalid or has expired",
        )
        .await;
      }
    };

    let cookies = parse_cookies(&headers);
    let Some(csrf_token) = cookies
      .get(MCP_OAUTH_CSRF_COOKIE_NAME)
      .filter(|token| hash_secret_token(token) == record.csrf_token_hash)
      .cloned()
    else {
      return render_error_state(
        &state,
        &headers,
        StatusCode::BAD_REQUEST,
        myoxus_public_render::McpOAuthPageState::InvalidRequest,
        Some(&origin),
        "invalid_request",
        "Missing or mismatched authorization flow cookie; restart authorization from the client",
      )
      .await;
    };

    let req_id_str = record.id.to_string();
    return match active_session {
      None => {
        render_authorize_or_json(
          &state,
          &headers,
          StatusCode::OK,
          myoxus_public_render::McpOAuthPageState::Login,
          &origin,
          serde_json::json!({
            "state": "login",
            "request_id": record.id,
            "csrf_token": csrf_token,
            "instance_origin": origin.issuer(),
            "client_name": record.client_name,
            "client_origin": record.client_origin,
            "sso_providers": sso_providers,
            "auth_error": query.auth_error,
          }),
          myoxus_public_render::McpOAuthPageContext {
            state: myoxus_public_render::McpOAuthPageState::Login,
            locale,
            brand_logo_url: None,
            instance_origin: Some(origin.issuer()),
            request_id: Some(&req_id_str),
            csrf_token: Some(&csrf_token),
            login_target: Some("authorize"),
            account_email: None,
            account_name: None,
            client_name: Some(&record.client_name),
            client_origin: Some(&record.client_origin),
            requested_scopes: Vec::new(),
            optional_scope_groups: Vec::new(),
            has_elevated_requested_scopes: false,
            can_offer_optional_write: false,
            can_issue_refresh_token: record.refresh_allowed,
            captcha_enabled,
            sso_providers: sso_views,
            grants: Vec::new(),
            error_message: query.auth_error.as_deref(),
            status_notice: None,
          },
        )
        .await
      }
      Some(active) => {
        let bound_record = if record.user_id.is_none() {
          match store
            .bind_authorization_request_session(record.id, active.user.id, active.session.id)
            .await
          {
            Ok(updated) => updated,
            Err(_) => {
              return render_error_state(
                &state,
                &headers,
                StatusCode::CONFLICT,
                myoxus_public_render::McpOAuthPageState::AccountChanged,
                Some(&origin),
                "account_changed",
                "Signed-in account changed; start a fresh authorization request",
              )
              .await;
            }
          }
        } else if record.user_id != Some(active.user.id)
          || (record.session_id.is_some() && record.session_id != Some(active.session.id))
        {
          return render_error_state(
            &state,
            &headers,
            StatusCode::CONFLICT,
            myoxus_public_render::McpOAuthPageState::AccountChanged,
            Some(&origin),
            "account_changed",
            "Signed-in account or session changed; start a fresh authorization request",
          )
          .await;
        } else {
          record
        };

        let is_active_global_admin = resolve_is_active_global_admin(&state, active.user.id).await;
        if !bound_record.scope_omitted
          && let Err(err) = check_scopes_admin_requirement(&bound_record.requested_scopes, is_active_global_admin)
        {
          let _ = store.cancel_authorization_request(bound_record.id).await;
          let mut resp = build_verified_error_redirect(
            &bound_record.redirect_uri,
            &origin,
            bound_record.state.as_deref(),
            "access_denied",
            &err.to_string(),
          );
          clear_mcp_oauth_csrf_cookie(resp.headers_mut(), &origin);
          return resp;
        }

        let bound_req_id = bound_record.id.to_string();
        let scope_views = build_scope_views(&state, locale, &bound_record.requested_scopes);
        let optional_scope_groups = if bound_record.scope_omitted {
          build_optional_scope_group_views(&state, locale, is_active_global_admin)
        } else {
          Vec::new()
        };
        let has_elevated_requested_scopes =
          !bound_record.scope_omitted && scopes_require_global_admin(&bound_record.requested_scopes);
        let optional_scope_groups_json = serde_json::to_value(&optional_scope_groups).unwrap_or_default();
        render_authorize_or_json(
          &state,
          &headers,
          StatusCode::OK,
          myoxus_public_render::McpOAuthPageState::Consent,
          &origin,
          serde_json::json!({
            "state": "consent",
            "request_id": bound_record.id,
            "csrf_token": csrf_token,
            "instance_origin": origin.issuer(),
            "account_email": active.user.email,
            "account_name": active.user.name,
            "client_name": bound_record.client_name,
            "client_origin": bound_record.client_origin,
            "scope_omitted": bound_record.scope_omitted,
            "requested_scopes": bound_record.requested_scopes,
            "can_offer_optional_write": bound_record.scope_omitted,
            "can_offer_optional_scopes": bound_record.scope_omitted,
            "optional_scope_groups": optional_scope_groups_json,
            "is_active_global_admin": is_active_global_admin,
            "has_elevated_requested_scopes": has_elevated_requested_scopes,
            "can_issue_refresh_token": bound_record.refresh_allowed,
            "grant_expiry_days": 30,
          }),
          myoxus_public_render::McpOAuthPageContext {
            state: myoxus_public_render::McpOAuthPageState::Consent,
            locale,
            brand_logo_url: None,
            instance_origin: Some(origin.issuer()),
            request_id: Some(&bound_req_id),
            csrf_token: Some(&csrf_token),
            login_target: None,
            account_email: Some(&active.user.email),
            account_name: active.user.name.as_deref(),
            client_name: Some(&bound_record.client_name),
            client_origin: Some(&bound_record.client_origin),
            requested_scopes: scope_views,
            optional_scope_groups,
            has_elevated_requested_scopes,
            can_offer_optional_write: bound_record.scope_omitted,
            can_issue_refresh_token: bound_record.refresh_allowed,
            captcha_enabled,
            sso_providers: Vec::new(),
            grants: Vec::new(),
            error_message: None,
            status_notice: None,
          },
        )
        .await
      }
    };
  }

  // Fresh authorization request: verify `client_id` and `redirect_uri` FIRST so
  // invalid redirects are ALWAYS rejected locally (never redirected).
  let Some(client_id) = query.client_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
    return render_error_state(
      &state,
      &headers,
      StatusCode::BAD_REQUEST,
      myoxus_public_render::McpOAuthPageState::InvalidRequest,
      Some(&origin),
      "invalid_request",
      "Missing client_id parameter",
    )
    .await;
  };
  let Some(redirect_uri) = query.redirect_uri.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
    return render_error_state(
      &state,
      &headers,
      StatusCode::BAD_REQUEST,
      myoxus_public_render::McpOAuthPageState::InvalidRequest,
      Some(&origin),
      "invalid_request",
      "Missing redirect_uri parameter",
    )
    .await;
  };
  let client = match state.mcp_oauth_cimd_resolver().resolve_client(client_id).await {
    Ok(client) => client,
    Err(_) => {
      return render_error_state(
        &state,
        &headers,
        StatusCode::BAD_REQUEST,
        myoxus_public_render::McpOAuthPageState::InvalidRequest,
        Some(&origin),
        "invalid_client",
        "Client metadata document could not be verified",
      )
      .await;
    }
  };
  if validate_redirect_uri_against_cimd(redirect_uri, &client.redirect_uris).is_err() {
    return render_error_state(
      &state,
      &headers,
      StatusCode::BAD_REQUEST,
      myoxus_public_render::McpOAuthPageState::InvalidRequest,
      Some(&origin),
      "invalid_request",
      "redirect_uri does not match verified client metadata",
    )
    .await;
  }

  // From here `redirect_uri` is verified against the client's CIMD; protocol
  // errors return to the verified callback with exact `state` and RFC 9207 `iss`.
  if query.response_type.as_deref() != Some("code") {
    return build_verified_error_redirect(
      redirect_uri,
      &origin,
      query.state.as_deref(),
      "unsupported_response_type",
      "Only authorization code flow (response_type=code) is supported",
    );
  }
  if let Some(resource) = query.resource.as_deref()
    && origin.validate_resource(resource).is_err()
  {
    return build_verified_error_redirect(
      redirect_uri,
      &origin,
      query.state.as_deref(),
      "invalid_target",
      "Requested resource does not match this instance's canonical MCP endpoint",
    );
  }
  let Some(code_challenge) = query
    .code_challenge
    .as_deref()
    .filter(|c| c.len() >= 43 && c.len() <= 128)
  else {
    return build_verified_error_redirect(
      redirect_uri,
      &origin,
      query.state.as_deref(),
      "invalid_request",
      "PKCE S256 code_challenge is required",
    );
  };
  if query.code_challenge_method.as_deref() != Some("S256") {
    return build_verified_error_redirect(
      redirect_uri,
      &origin,
      query.state.as_deref(),
      "invalid_request",
      "PKCE code_challenge_method must be S256",
    );
  }
  let scope_plan = match plan_oauth_authorization_scopes(query.scope.as_deref(), &client) {
    Ok(plan) => plan,
    Err(_) => {
      return build_verified_error_redirect(
        redirect_uri,
        &origin,
        query.state.as_deref(),
        "invalid_scope",
        "Requested scope is not admitted by MCP OAuth",
      );
    }
  };

  let fresh_is_active_global_admin = if let Some(ref active) = active_session {
    resolve_is_active_global_admin(&state, active.user.id).await
  } else {
    false
  };
  if active_session.is_some()
    && !scope_plan.scope_omitted
    && let Err(err) = check_scopes_admin_requirement(&scope_plan.requested_scopes, fresh_is_active_global_admin)
  {
    return build_verified_error_redirect(
      redirect_uri,
      &origin,
      query.state.as_deref(),
      "access_denied",
      &err.to_string(),
    );
  }

  let csrf_material = generate_key_material(MCP_OAUTH_CSRF_PREFIX);
  let now = Utc::now();
  let record = match store
    .create_authorization_request(NewAuthorizationRequest {
      csrf_token_hash: csrf_material.key_hash,
      client_id: client.client_id.clone(),
      client_name: client.client_name.clone(),
      client_origin: client.client_origin.clone(),
      redirect_uri: redirect_uri.to_string(),
      resource: origin.resource().to_string(),
      state: query.state.clone(),
      code_challenge: code_challenge.to_string(),
      scope_omitted: scope_plan.scope_omitted,
      requested_scopes: scope_plan.requested_scopes.clone(),
      refresh_allowed: scope_plan.can_issue_refresh_token,
      user_id: active_session.as_ref().map(|a| a.user.id),
      session_id: active_session.as_ref().map(|a| a.session.id),
      expires_at: now + Duration::seconds(MCP_OAUTH_AUTH_REQUEST_TTL_SECONDS),
    })
    .await
  {
    Ok(rec) => rec,
    Err(_) => {
      return render_error_state(
        &state,
        &headers,
        StatusCode::INTERNAL_SERVER_ERROR,
        myoxus_public_render::McpOAuthPageState::SubmissionError,
        Some(&origin),
        "server_error",
        "Could not create authorization request",
      )
      .await;
    }
  };

  let req_id_str = record.id.to_string();
  let mut resp = match active_session {
    None => {
      render_authorize_or_json(
        &state,
        &headers,
        StatusCode::OK,
        myoxus_public_render::McpOAuthPageState::Login,
        &origin,
        serde_json::json!({
          "state": "login",
          "request_id": record.id,
          "csrf_token": csrf_material.plaintext,
          "instance_origin": origin.issuer(),
          "client_name": record.client_name,
          "client_origin": record.client_origin,
          "sso_providers": sso_providers,
        }),
        myoxus_public_render::McpOAuthPageContext {
          state: myoxus_public_render::McpOAuthPageState::Login,
          locale,
          brand_logo_url: None,
          instance_origin: Some(origin.issuer()),
          request_id: Some(&req_id_str),
          csrf_token: Some(&csrf_material.plaintext),
          login_target: Some("authorize"),
          account_email: None,
          account_name: None,
          client_name: Some(&record.client_name),
          client_origin: Some(&record.client_origin),
          requested_scopes: Vec::new(),
          optional_scope_groups: Vec::new(),
          has_elevated_requested_scopes: false,
          can_offer_optional_write: false,
          can_issue_refresh_token: record.refresh_allowed,
          captcha_enabled,
          sso_providers: sso_views,
          grants: Vec::new(),
          error_message: None,
          status_notice: None,
        },
      )
      .await
    }
    Some(active) => {
      let scope_views = build_scope_views(&state, locale, &record.requested_scopes);
      let optional_scope_groups = if record.scope_omitted {
        build_optional_scope_group_views(&state, locale, fresh_is_active_global_admin)
      } else {
        Vec::new()
      };
      let has_elevated_requested_scopes =
        !record.scope_omitted && scopes_require_global_admin(&record.requested_scopes);
      let optional_scope_groups_json = serde_json::to_value(&optional_scope_groups).unwrap_or_default();
      render_authorize_or_json(
        &state,
        &headers,
        StatusCode::OK,
        myoxus_public_render::McpOAuthPageState::Consent,
        &origin,
        serde_json::json!({
          "state": "consent",
          "request_id": record.id,
          "csrf_token": csrf_material.plaintext,
          "instance_origin": origin.issuer(),
          "account_email": active.user.email,
          "account_name": active.user.name,
          "client_name": record.client_name,
          "client_origin": record.client_origin,
          "scope_omitted": record.scope_omitted,
          "requested_scopes": record.requested_scopes,
          "can_offer_optional_write": record.scope_omitted,
          "can_offer_optional_scopes": record.scope_omitted,
          "optional_scope_groups": optional_scope_groups_json,
          "is_active_global_admin": fresh_is_active_global_admin,
          "has_elevated_requested_scopes": has_elevated_requested_scopes,
          "can_issue_refresh_token": record.refresh_allowed,
          "grant_expiry_days": 30,
        }),
        myoxus_public_render::McpOAuthPageContext {
          state: myoxus_public_render::McpOAuthPageState::Consent,
          locale,
          brand_logo_url: None,
          instance_origin: Some(origin.issuer()),
          request_id: Some(&req_id_str),
          csrf_token: Some(&csrf_material.plaintext),
          login_target: None,
          account_email: Some(&active.user.email),
          account_name: active.user.name.as_deref(),
          client_name: Some(&record.client_name),
          client_origin: Some(&record.client_origin),
          requested_scopes: scope_views,
          optional_scope_groups,
          has_elevated_requested_scopes,
          can_offer_optional_write: record.scope_omitted,
          can_issue_refresh_token: record.refresh_allowed,
          captcha_enabled,
          sso_providers: Vec::new(),
          grants: Vec::new(),
          error_message: None,
          status_notice: None,
        },
      )
      .await
    }
  };

  set_mcp_oauth_csrf_cookie(resp.headers_mut(), &origin, &csrf_material.plaintext);
  with_no_store(resp)
}

#[derive(Debug, Deserialize)]
pub struct McpOAuthLoginForm {
  #[serde(default)]
  pub request_id: Option<String>,
  #[serde(default)]
  pub csrf_token: Option<String>,
  /// `"authorize"` (default) or `"connections"`.
  #[serde(default)]
  pub target: Option<String>,
  /// `"password"`, `"mfa_verify"`, `"magic_link_request"`, `"magic_link_verify"`, or `"sso"`.
  pub method: String,
  #[serde(default)]
  pub email: Option<String>,
  #[serde(default)]
  pub password: Option<String>,
  #[serde(default)]
  pub token: Option<String>,
  #[serde(default)]
  pub challenge_token: Option<String>,
  #[serde(default)]
  pub code: Option<String>,
  #[serde(default)]
  pub provider: Option<String>,
  #[serde(default)]
  pub captcha_token: Option<String>,
  #[serde(flatten)]
  pub extra: HashMap<String, String>,
}

/// `POST /api/auth/mcp/oauth/login` — server-side sign-in handler reusing
/// Myoxus's existing password, magic-link/OTP, captcha, and upstream SSO/OIDC
/// owners, setting ordinary session cookies and resuming `/api/auth/mcp/oauth`
/// directly without touching the Web SPA bundle.
pub async fn login_handler(
  State(state): State<ApiState>,
  mut headers: HeaderMap,
  Form(form): Form<McpOAuthLoginForm>,
) -> Response {
  let is_connections_target = form.target.as_deref() == Some("connections");
  if !is_connections_target && let Err(resp) = resolve_enabled_oauth_origin(&state).await {
    return resp;
  }

  // Forward form-provided captcha token to the shared captcha header verifier.
  if !headers.contains_key(crate::auth::base::CAPTCHA_TOKEN_HEADER)
    && let Some(token) = form.captcha_token.as_deref().map(str::trim).filter(|s| !s.is_empty())
    && let Ok(val) = HeaderValue::from_str(token)
  {
    headers.insert(crate::auth::base::CAPTCHA_TOKEN_HEADER, val);
  }

  let extra_json: HashMap<String, serde_json::Value> = form
    .extra
    .iter()
    .map(|(k, v)| (k.clone(), serde_json::Value::String(v.clone())))
    .collect();
  if honeypot_triggered(&state, &extra_json) {
    return render_error_state(
      &state,
      &headers,
      StatusCode::BAD_REQUEST,
      myoxus_public_render::McpOAuthPageState::InvalidRequest,
      None,
      "invalid_request",
      "Invalid form submission",
    )
    .await;
  }

  let request_uuid = if !is_connections_target {
    let Some(store) = state.mcp_oauth_store() else {
      return render_error_state(
        &state,
        &headers,
        StatusCode::SERVICE_UNAVAILABLE,
        myoxus_public_render::McpOAuthPageState::SubmissionError,
        None,
        "temporarily_unavailable",
        "MCP OAuth store is unavailable",
      )
      .await;
    };
    let Some(req_id) = form.request_id.as_deref().and_then(|s| Uuid::parse_str(s.trim()).ok()) else {
      return render_error_state(
        &state,
        &headers,
        StatusCode::BAD_REQUEST,
        myoxus_public_render::McpOAuthPageState::InvalidRequest,
        None,
        "invalid_request",
        "Missing or invalid request_id",
      )
      .await;
    };
    let Ok(Some(record)) = store.find_authorization_request(req_id).await else {
      return render_error_state(
        &state,
        &headers,
        StatusCode::BAD_REQUEST,
        myoxus_public_render::McpOAuthPageState::Expired,
        None,
        "invalid_request",
        "Authorization request not found",
      )
      .await;
    };
    if record.consumed_at.is_some() || record.code_issued_at.is_some() || record.expires_at <= Utc::now() {
      return render_error_state(
        &state,
        &headers,
        StatusCode::BAD_REQUEST,
        myoxus_public_render::McpOAuthPageState::Expired,
        None,
        "invalid_request",
        "Authorization request expired",
      )
      .await;
    }
    let csrf = form.csrf_token.as_deref().unwrap_or("");
    if !verify_mcp_oauth_csrf(&headers, csrf, &record.csrf_token_hash) {
      return render_error_state(
        &state,
        &headers,
        StatusCode::FORBIDDEN,
        myoxus_public_render::McpOAuthPageState::InvalidRequest,
        None,
        "invalid_request",
        "Invalid CSRF token",
      )
      .await;
    }
    Some(req_id)
  } else {
    let csrf = form.csrf_token.as_deref().unwrap_or("");
    if !verify_connections_csrf(&headers, csrf) {
      return render_error_state(
        &state,
        &headers,
        StatusCode::FORBIDDEN,
        myoxus_public_render::McpOAuthPageState::InvalidRequest,
        None,
        "invalid_request",
        "Invalid CSRF token",
      )
      .await;
    }
    None
  };

  let resume_path = match request_uuid {
    Some(id) => format!("/api/auth/mcp/oauth/authorize?request_id={id}"),
    None => "/api/auth/mcp/oauth/connections".to_string(),
  };

  let want_json = prefers_json(&headers);

  match form.method.as_str() {
    "password" => {
      let email = form.email.as_deref().map(str::trim).unwrap_or("");
      let Some(password) = form.password.as_deref().filter(|password| !password.is_empty()) else {
        return with_no_store(
          crate::auth::base::map_auth_error(myoxus_application::auth::AuthError::WrongSignInCredentials)
            .into_response(),
        );
      };
      match complete_password_sign_in(&state, &headers, email, password).await {
        Ok(PasswordSignInOutcome::Authenticated(completed)) => {
          if let (Some(req_id), Some(store)) = (request_uuid, state.mcp_oauth_store())
            && store
              .bind_authorization_request_session(req_id, completed.user.id, completed.session.id)
              .await
              .is_err()
          {
            return render_error_state(
              &state,
              &headers,
              StatusCode::CONFLICT,
              myoxus_public_render::McpOAuthPageState::AccountChanged,
              None,
              "account_changed",
              "Authorization request is already bound to another session",
            )
            .await;
          }
          let mut resp = if want_json {
            (
              StatusCode::OK,
              axum::Json(serde_json::json!({ "redirectTo": resume_path })),
            )
              .into_response()
          } else {
            Redirect::to(&resume_path).into_response()
          };
          add_session_cookies(
            resp.headers_mut(),
            &state,
            completed.session.user_id,
            &completed.session,
          );
          with_no_store(resp)
        }
        Ok(PasswordSignInOutcome::MfaRequired(challenge)) => with_no_store(
          (
            StatusCode::OK,
            axum::Json(serde_json::json!({
              "status": "mfa_required",
              "mfaRequired": true,
              "challengeToken": challenge.challenge_token,
              "methods": challenge.methods,
              "enrollmentRequired": challenge.enrollment_required,
            })),
          )
            .into_response(),
        ),
        Err(api_err) => with_no_store(api_err.into_response()),
      }
    }
    "mfa_verify" => {
      let challenge_token = form.challenge_token.as_deref().map(str::trim).unwrap_or("");
      let code = form
        .code
        .as_deref()
        .or(form.token.as_deref())
        .map(str::trim)
        .unwrap_or("");
      match complete_mfa_sign_in(&state, &headers, challenge_token, code).await {
        Ok(completed) => {
          if let (Some(req_id), Some(store)) = (request_uuid, state.mcp_oauth_store())
            && store
              .bind_authorization_request_session(req_id, completed.user.id, completed.session.id)
              .await
              .is_err()
          {
            return render_error_state(
              &state,
              &headers,
              StatusCode::CONFLICT,
              myoxus_public_render::McpOAuthPageState::AccountChanged,
              None,
              "account_changed",
              "Authorization request is already bound to another session",
            )
            .await;
          }
          let mut resp = if want_json {
            (
              StatusCode::OK,
              axum::Json(serde_json::json!({ "redirectTo": resume_path })),
            )
              .into_response()
          } else {
            Redirect::to(&resume_path).into_response()
          };
          add_session_cookies(
            resp.headers_mut(),
            &state,
            completed.session.user_id,
            &completed.session,
          );
          with_no_store(resp)
        }
        Err(api_err) => with_no_store(api_err.into_response()),
      }
    }
    "magic_link_request" => {
      let email = form.email.as_deref().map(str::trim).unwrap_or("");
      match request_magic_link_sign_in(&state, &headers, email, &resume_path, None).await {
        Ok(()) => with_no_store(
          (
            StatusCode::OK,
            axum::Json(serde_json::json!({
              "status": "magic_link_sent",
              "email": email,
              "resumePath": resume_path,
            })),
          )
            .into_response(),
        ),
        Err(api_err) => with_no_store(api_err.into_response()),
      }
    }
    "magic_link_verify" => {
      let email = form.email.as_deref().map(str::trim).unwrap_or("");
      let token = form.token.as_deref().map(str::trim).unwrap_or("");
      match complete_magic_link_sign_in(&state, &headers, email, token, None).await {
        Ok(completed) => {
          if let (Some(req_id), Some(store)) = (request_uuid, state.mcp_oauth_store())
            && store
              .bind_authorization_request_session(req_id, completed.user.id, completed.session.id)
              .await
              .is_err()
          {
            return render_error_state(
              &state,
              &headers,
              StatusCode::CONFLICT,
              myoxus_public_render::McpOAuthPageState::AccountChanged,
              None,
              "account_changed",
              "Authorization request is already bound to another session",
            )
            .await;
          }
          let mut resp = if want_json {
            (
              StatusCode::OK,
              axum::Json(serde_json::json!({ "redirectTo": resume_path })),
            )
              .into_response()
          } else {
            Redirect::to(&resume_path).into_response()
          };
          add_session_cookies(
            resp.headers_mut(),
            &state,
            completed.session.user_id,
            &completed.session,
          );
          with_no_store(resp)
        }
        Err(api_err) => with_no_store(api_err.into_response()),
      }
    }
    "sso" => {
      let provider = form.provider.as_deref().map(str::trim).unwrap_or("");
      match start_sso_sign_in(&state, provider, resume_path).await {
        Ok(auth_url) => {
          let resp = if want_json {
            (
              StatusCode::OK,
              axum::Json(serde_json::json!({ "redirectTo": auth_url })),
            )
              .into_response()
          } else {
            Redirect::to(&auth_url).into_response()
          };
          with_no_store(resp)
        }
        Err(api_err) => with_no_store(api_err.into_response()),
      }
    }
    _ => with_no_store(json_oauth_error("invalid_request", "Unsupported login method").into_response()),
  }
}

#[derive(Debug, Default)]
pub struct McpOAuthConsentForm {
  pub request_id: String,
  pub csrf_token: String,
  /// `"allow"` or `"deny"`.
  pub decision: String,
  pub allow_write_docs: Option<String>,
  pub allow_continued_access: Option<String>,
  /// Multi-value optional scope checkboxes (`allow_scopes=<scope>`).
  pub allow_scopes: Vec<String>,
}

impl McpOAuthConsentForm {
  fn from_pairs(pairs: Vec<(String, String)>) -> Self {
    let mut form = Self::default();
    for (key, value) in pairs {
      match key.as_str() {
        "request_id" if form.request_id.is_empty() => form.request_id = value,
        "csrf_token" if form.csrf_token.is_empty() => form.csrf_token = value,
        "decision" if form.decision.is_empty() => form.decision = value,
        "allow_write_docs" => form.allow_write_docs = Some(value),
        "allow_continued_access" => form.allow_continued_access = Some(value),
        "allow_scopes" | "allow_scopes[]" | "allow_scope" => form.allow_scopes.push(value),
        _ => {}
      }
    }
    form
  }
}

/// `POST /api/auth/mcp/oauth/consent` — binds explicit user consent (Allow or
/// Cancel, plus optional capability opt-ins when `scope` was omitted) to the
/// persisted authorization request and authenticated person/session.
///
/// Rechecks active account, fresh active-global-administrator status, CSRF
/// cookie + DB hash, person/session binding (failing closed on account/cookie
/// switch), and CIMD/redirect validity before executing `oxide-auth`'s
/// `AuthorizationFlow` or returning `access_denied` / `invalid_scope`.
pub async fn consent_handler(
  State(state): State<ApiState>,
  headers: HeaderMap,
  Form(pairs): Form<Vec<(String, String)>>,
) -> Response {
  let form = McpOAuthConsentForm::from_pairs(pairs);
  let origin = match resolve_enabled_oauth_origin(&state).await {
    Ok(origin) => origin,
    Err(resp) => return resp,
  };
  let Some(store) = state.mcp_oauth_store() else {
    return render_error_state(
      &state,
      &headers,
      StatusCode::SERVICE_UNAVAILABLE,
      myoxus_public_render::McpOAuthPageState::SubmissionError,
      Some(&origin),
      "temporarily_unavailable",
      "MCP OAuth store is unavailable",
    )
    .await;
  };

  let active = match resolve_active_cookie_session(&state, &headers).await {
    Ok(Some(active)) => active,
    _ => {
      return render_error_state(
        &state,
        &headers,
        StatusCode::UNAUTHORIZED,
        myoxus_public_render::McpOAuthPageState::InvalidRequest,
        Some(&origin),
        "login_required",
        "Sign in before submitting authorization consent",
      )
      .await;
    }
  };

  let Ok(request_id) = Uuid::parse_str(form.request_id.trim()) else {
    return render_error_state(
      &state,
      &headers,
      StatusCode::BAD_REQUEST,
      myoxus_public_render::McpOAuthPageState::InvalidRequest,
      Some(&origin),
      "invalid_request",
      "Invalid request_id",
    )
    .await;
  };

  let record = match store.find_authorization_request(request_id).await {
    Ok(Some(rec)) if rec.consumed_at.is_none() && rec.code_issued_at.is_none() && rec.expires_at > Utc::now() => rec,
    _ => {
      return render_error_state(
        &state,
        &headers,
        StatusCode::BAD_REQUEST,
        myoxus_public_render::McpOAuthPageState::Expired,
        Some(&origin),
        "invalid_request",
        "Authorization request is invalid or has expired",
      )
      .await;
    }
  };

  if !verify_mcp_oauth_csrf(&headers, form.csrf_token.trim(), &record.csrf_token_hash) {
    return render_error_state(
      &state,
      &headers,
      StatusCode::FORBIDDEN,
      myoxus_public_render::McpOAuthPageState::InvalidRequest,
      Some(&origin),
      "invalid_request",
      "Invalid CSRF token",
    )
    .await;
  }

  // Account/cookie switch between `GET /authorize` and `POST /consent` must
  // fail closed and require fresh consent.
  if record.user_id != Some(active.user.id) || record.session_id != Some(active.session.id) {
    return render_error_state(
      &state,
      &headers,
      StatusCode::CONFLICT,
      myoxus_public_render::McpOAuthPageState::AccountChanged,
      Some(&origin),
      "account_changed",
      "Authenticated account or session changed before consent submission",
    )
    .await;
  }

  // Re-verify CIMD and redirect URI at decision time.
  let client = match state.mcp_oauth_cimd_resolver().resolve_client(&record.client_id).await {
    Ok(client) => client,
    Err(_) => {
      return render_error_state(
        &state,
        &headers,
        StatusCode::BAD_REQUEST,
        myoxus_public_render::McpOAuthPageState::InvalidRequest,
        Some(&origin),
        "invalid_client",
        "Client metadata document could not be re-verified",
      )
      .await;
    }
  };
  if validate_redirect_uri_against_cimd(&record.redirect_uri, &client.redirect_uris).is_err() {
    return render_error_state(
      &state,
      &headers,
      StatusCode::BAD_REQUEST,
      myoxus_public_render::McpOAuthPageState::InvalidRequest,
      Some(&origin),
      "invalid_request",
      "redirect_uri is no longer authorized by client metadata",
    )
    .await;
  }

  if form.decision.trim().eq_ignore_ascii_case("deny") {
    let _ = store.cancel_authorization_request(record.id).await;
    let mut resp = build_verified_error_redirect(
      &record.redirect_uri,
      &origin,
      record.state.as_deref(),
      "access_denied",
      "The user denied the authorization request",
    );
    clear_mcp_oauth_csrf_cookie(resp.headers_mut(), &origin);
    return resp;
  }

  if !form.decision.trim().eq_ignore_ascii_case("allow") {
    return render_error_state(
      &state,
      &headers,
      StatusCode::BAD_REQUEST,
      myoxus_public_render::McpOAuthPageState::InvalidRequest,
      Some(&origin),
      "invalid_request",
      "Consent decision must be allow or deny",
    )
    .await;
  }

  let allow_write_docs = parse_bool_form_flag(form.allow_write_docs.as_deref());
  let allow_continued_access = form
    .allow_continued_access
    .as_deref()
    .map(|raw| parse_bool_form_flag(Some(raw)))
    .unwrap_or(true);
  let is_active_global_admin = resolve_is_active_global_admin(&state, active.user.id).await;

  let admitted = match resolve_oauth_consent_grant(
    record.scope_omitted,
    &record.requested_scopes,
    client.supports_refresh_token(),
    is_active_global_admin,
    OAuthConsentDecision {
      allow_write_docs,
      optional_scopes: form.allow_scopes,
      allow_continued_access,
    },
  ) {
    Ok(admitted) => admitted,
    Err(err) => {
      let _ = store.cancel_authorization_request(record.id).await;
      let error_code = match err {
        McpOAuthError::AccessDenied(_) => "access_denied",
        _ => "invalid_scope",
      };
      let mut resp = build_verified_error_redirect(
        &record.redirect_uri,
        &origin,
        record.state.as_deref(),
        error_code,
        &err.to_string(),
      );
      clear_mcp_oauth_csrf_cookie(resp.headers_mut(), &origin);
      return resp;
    }
  };

  let auth_context = AuthRequestIssueContext {
    request_id: Some(record.id),
    session_id: Some(active.session.id),
    client_name: client.client_name.clone(),
    client_origin: client.client_origin.clone(),
    requested_scopes: record.requested_scopes.clone(),
    refresh_allowed: admitted.issue_refresh_token,
  };

  let adapter = Arc::new(McpOAuthStoreAdapter::new(store));
  let solicitor = Arc::new(ApprovedOwnerConsentPort {
    owner_id: active.user.id.to_string(),
  });
  let endpoint = McpOAuthEndpoint::new_with_auth_context(
    state.mcp_oauth_cimd_resolver(),
    adapter.clone(),
    adapter,
    Some(solicitor),
    &origin,
    Some(&auth_context),
  );

  // Build the canonical `oxide-auth` authorization request from the persisted,
  // server-validated request record so `AuthorizationFlow` owns code issuance
  // and callback redirect formatting.
  let mut query_parts = vec![
    "response_type=code".to_string(),
    format!("client_id={}", urlencoding::encode(&record.client_id)),
    format!("redirect_uri={}", urlencoding::encode(&record.redirect_uri)),
    format!("code_challenge={}", urlencoding::encode(&record.code_challenge)),
    "code_challenge_method=S256".to_string(),
    format!("resource={}", urlencoding::encode(&record.resource)),
    format!("scope={}", urlencoding::encode(&admitted.granted_scopes.join(" "))),
  ];
  if let Some(st) = record.state.as_deref() {
    query_parts.push(format!("state={}", urlencoding::encode(st)));
  }
  let uri = format!("/api/auth/mcp/oauth/authorize?{}", query_parts.join("&"));
  let http_req = match Request::builder().method("GET").uri(uri).body(Body::empty()) {
    Ok(req) => req,
    Err(_) => return with_no_store(StatusCode::INTERNAL_SERVER_ERROR.into_response()),
  };
  let oauth_req = match OAuthRequest::from_request(http_req, &()).await {
    Ok(req) => req,
    Err(_) => return with_no_store(StatusCode::INTERNAL_SERVER_ERROR.into_response()),
  };

  match execute_authorization_flow(endpoint, &origin, oauth_req).await {
    Ok(oauth_resp) => {
      let mut resp = oauth_resp.into_response();
      // Append RFC 9207 `iss` to the verified callback `Location` header.
      if resp.status().is_redirection()
        && let Some(location) = resp
          .headers()
          .get(header::LOCATION)
          .and_then(|v| v.to_str().ok())
          .map(str::to_string)
      {
        let with_iss = append_redirect_query(&location, &[("iss", origin.issuer())]);
        if let Ok(val) = HeaderValue::from_str(&with_iss) {
          resp.headers_mut().insert(header::LOCATION, val);
        }
      }
      clear_mcp_oauth_csrf_cookie(resp.headers_mut(), &origin);
      with_no_store(resp)
    }
    Err(err) => err.into_response(),
  }
}

fn set_connections_csrf_cookie(headers: &mut HeaderMap, instance_origin: &str, csrf_token: &str) {
  let secure_flag = if instance_origin.starts_with("https://") {
    "; Secure"
  } else {
    ""
  };
  append_cookie(
    headers,
    MCP_OAUTH_CONN_CSRF_COOKIE_NAME,
    csrf_token,
    &format!(
      "Path=/api/auth/mcp/oauth; HttpOnly; SameSite=Lax; Max-Age={MCP_OAUTH_CONN_CSRF_TTL_SECONDS}{secure_flag}"
    ),
  );
}

fn get_or_create_connections_csrf(headers: &HeaderMap) -> String {
  let cookies = parse_cookies(headers);
  if let Some(existing) = cookies
    .get(MCP_OAUTH_CONN_CSRF_COOKIE_NAME)
    .filter(|token| token.len() >= 16)
  {
    return existing.clone();
  }
  generate_key_material(MCP_OAUTH_CSRF_PREFIX).plaintext
}

fn verify_connections_csrf(headers: &HeaderMap, form_csrf: &str) -> bool {
  if form_csrf.len() < 16 {
    return false;
  }
  let cookies = parse_cookies(headers);
  let Some(cookie_csrf) = cookies.get(MCP_OAUTH_CONN_CSRF_COOKIE_NAME) else {
    return false;
  };
  hash_secret_token(cookie_csrf) == hash_secret_token(form_csrf)
}

#[derive(Debug, Deserialize, Default)]
pub struct ConnectionsQuery {
  #[serde(default)]
  pub disconnected: Option<String>,
  #[serde(default)]
  pub auth_error: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ConnectionsDisconnectForm {
  pub csrf_token: String,
  pub grant_id: String,
}

/// `GET /api/auth/mcp/oauth/connections` — owner-authenticated server-rendered
/// page listing active MCP OAuth grants (including grants whose short-lived
/// access token has expired while the 30-day refresh family remains active)
/// with CSRF-protected Disconnect actions.
///
/// Remains available even when `mcp.oauth.enabled = false` so users can always
/// inspect and revoke existing connections without depending on the Web bundle.
pub async fn connections_get_handler(
  State(state): State<ApiState>,
  headers: HeaderMap,
  Query(query): Query<ConnectionsQuery>,
) -> Response {
  let Some(store) = state.mcp_oauth_store() else {
    return render_error_state(
      &state,
      &headers,
      StatusCode::SERVICE_UNAVAILABLE,
      myoxus_public_render::McpOAuthPageState::SubmissionError,
      None,
      "temporarily_unavailable",
      "MCP OAuth store is unavailable",
    )
    .await;
  };

  let effective = state.effective_config().await;
  let instance_origin = effective
    .string("server.origin")
    .unwrap_or_else(|| state.config.server.origin.clone());
  let locale = detect_request_locale(&headers);
  let captcha_enabled = state.captcha().is_enabled();
  let csrf_token = get_or_create_connections_csrf(&headers);

  let active_session = resolve_active_cookie_session(&state, &headers)
    .await
    .unwrap_or_default();

  let mut resp = match active_session {
    None => {
      let sso_descriptors = list_enabled_sso_providers(&state).await;
      let sso_providers: Vec<String> = sso_descriptors.iter().map(|provider| provider.id.clone()).collect();
      let sso_views = build_sso_provider_views(&sso_descriptors);
      if prefers_json(&headers) {
        with_no_store(
          (
            StatusCode::OK,
            axum::Json(serde_json::json!({
              "state": "login",
              "target": "connections",
              "csrf_token": csrf_token,
              "instance_origin": instance_origin,
              "sso_providers": sso_providers,
              "auth_error": query.auth_error,
            })),
          )
            .into_response(),
        )
      } else {
        render_mcp_oauth_html(
          &state,
          StatusCode::OK,
          myoxus_public_render::McpOAuthPageContext {
            state: myoxus_public_render::McpOAuthPageState::Login,
            locale,
            brand_logo_url: None,
            instance_origin: Some(&instance_origin),
            request_id: None,
            csrf_token: Some(&csrf_token),
            login_target: Some("connections"),
            account_email: None,
            account_name: None,
            client_name: None,
            client_origin: None,
            requested_scopes: Vec::new(),
            optional_scope_groups: Vec::new(),
            has_elevated_requested_scopes: false,
            can_offer_optional_write: false,
            can_issue_refresh_token: false,
            captcha_enabled,
            sso_providers: sso_views,
            grants: Vec::new(),
            error_message: query.auth_error.as_deref(),
            status_notice: None,
          },
        )
        .await
      }
    }
    Some(active) => {
      let grants = match store.list_active_grants_for_user(active.user.id, Utc::now()).await {
        Ok(list) => list,
        Err(err) => {
          tracing::warn!(error = %err, "failed to list MCP OAuth grants for user");
          return render_error_state(
            &state,
            &headers,
            StatusCode::INTERNAL_SERVER_ERROR,
            myoxus_public_render::McpOAuthPageState::SubmissionError,
            None,
            "server_error",
            "Could not load connected MCP clients",
          )
          .await;
        }
      };

      let grant_views: Vec<myoxus_public_render::McpOAuthGrantView> = grants
        .iter()
        .map(|g| {
          let effective_expiry = if g.refresh_allowed {
            g.family_expires_at
          } else {
            g.access_expires_at.unwrap_or(g.family_expires_at)
          };
          myoxus_public_render::McpOAuthGrantView {
            id: g.id.to_string(),
            client_name: g.client_name.clone(),
            client_origin: Some(g.client_origin.clone()),
            scopes_display: g.granted_scopes.join(", "),
            expires_display: effective_expiry.format("%Y-%m-%d %H:%M UTC").to_string(),
          }
        })
        .collect();

      let disconnected_notice = if query.disconnected.as_deref() == Some("1") {
        state
          .html_renderer()
          .ok()
          .map(|r| r.mcp_oauth_connections_revoked_notice(locale).to_string())
      } else {
        None
      };

      if prefers_json(&headers) {
        with_no_store(
          (
            StatusCode::OK,
            axum::Json(serde_json::json!({
              "state": "connections",
              "csrf_token": csrf_token,
              "instance_origin": instance_origin,
              "account_email": active.user.email,
              "account_name": active.user.name,
              "grants": grants.iter().map(|g| serde_json::json!({
                "id": g.id,
                "api_key_id": g.api_key_id,
                "client_name": g.client_name,
                "client_origin": g.client_origin,
                "granted_scopes": g.granted_scopes,
                "refresh_allowed": g.refresh_allowed,
                "access_expires_at": g.access_expires_at,
                "family_expires_at": g.family_expires_at,
                "created_at": g.created_at,
              })).collect::<Vec<_>>(),
            })),
          )
            .into_response(),
        )
      } else {
        render_mcp_oauth_html(
          &state,
          StatusCode::OK,
          myoxus_public_render::McpOAuthPageContext {
            state: myoxus_public_render::McpOAuthPageState::Connections,
            locale,
            brand_logo_url: None,
            instance_origin: Some(&instance_origin),
            request_id: None,
            csrf_token: Some(&csrf_token),
            login_target: None,
            account_email: Some(&active.user.email),
            account_name: active.user.name.as_deref(),
            client_name: None,
            client_origin: None,
            requested_scopes: Vec::new(),
            optional_scope_groups: Vec::new(),
            has_elevated_requested_scopes: false,
            can_offer_optional_write: false,
            can_issue_refresh_token: false,
            captcha_enabled,
            sso_providers: Vec::new(),
            grants: grant_views,
            error_message: None,
            status_notice: disconnected_notice.as_deref(),
          },
        )
        .await
      }
    }
  };

  set_connections_csrf_cookie(resp.headers_mut(), &instance_origin, &csrf_token);
  with_no_store(resp)
}

/// `POST /api/auth/mcp/oauth/connections` — CSRF-protected owner revocation
/// deleting the bound `api_keys` row (cascading the grant and all refresh
/// tokens) strictly for the signed-in owner.
pub async fn connections_post_handler(
  State(state): State<ApiState>,
  headers: HeaderMap,
  Form(form): Form<ConnectionsDisconnectForm>,
) -> Response {
  let Some(store) = state.mcp_oauth_store() else {
    return render_error_state(
      &state,
      &headers,
      StatusCode::SERVICE_UNAVAILABLE,
      myoxus_public_render::McpOAuthPageState::SubmissionError,
      None,
      "temporarily_unavailable",
      "MCP OAuth store is unavailable",
    )
    .await;
  };

  let active = match resolve_active_cookie_session(&state, &headers).await {
    Ok(Some(active)) => active,
    _ => {
      return render_error_state(
        &state,
        &headers,
        StatusCode::UNAUTHORIZED,
        myoxus_public_render::McpOAuthPageState::InvalidRequest,
        None,
        "login_required",
        "Sign in before disconnecting a client",
      )
      .await;
    }
  };

  if !verify_connections_csrf(&headers, form.csrf_token.trim()) {
    return render_error_state(
      &state,
      &headers,
      StatusCode::FORBIDDEN,
      myoxus_public_render::McpOAuthPageState::InvalidRequest,
      None,
      "invalid_request",
      "Invalid CSRF token",
    )
    .await;
  }

  let Ok(grant_id) = Uuid::parse_str(form.grant_id.trim()) else {
    return render_error_state(
      &state,
      &headers,
      StatusCode::BAD_REQUEST,
      myoxus_public_render::McpOAuthPageState::InvalidRequest,
      None,
      "invalid_request",
      "Invalid grant identifier",
    )
    .await;
  };

  let revoked = match store.revoke_grant_for_user(grant_id, active.user.id).await {
    Ok(revoked) => revoked,
    Err(err) => {
      tracing::warn!(error = %err, grant_id = %grant_id, "failed to revoke MCP OAuth grant");
      return render_error_state(
        &state,
        &headers,
        StatusCode::INTERNAL_SERVER_ERROR,
        myoxus_public_render::McpOAuthPageState::SubmissionError,
        None,
        "server_error",
        "Could not disconnect MCP client",
      )
      .await;
    }
  };

  if prefers_json(&headers) {
    return with_no_store(
      (
        StatusCode::OK,
        axum::Json(serde_json::json!({
          "revoked": revoked,
          "grant_id": grant_id,
        })),
      )
        .into_response(),
    );
  }

  with_no_store(Redirect::to("/api/auth/mcp/oauth/connections?disconnected=1").into_response())
}

#[cfg(test)]
mod tests {
  use super::*;
  use axum::body::Body;
  use axum::extract::FromRequest;
  use axum::http::{Request, header};
  use base64::Engine;
  use base64::engine::general_purpose::URL_SAFE_NO_PAD;
  use chrono::{Duration, Utc};
  use myoxus_application::mcp_oauth::{McpOAuthError, VerifiedCimdClient};
  use oxide_auth::primitives::grant::Grant;
  use oxide_auth::primitives::issuer::{IssuedToken, RefreshedToken, TokenType};
  use sha2::{Digest, Sha256};
  use std::collections::HashMap;
  use tokio::sync::Mutex;

  struct TestCimdResolver {
    client: VerifiedCimdClient,
  }

  #[async_trait]
  impl CimdClientResolver for TestCimdResolver {
    async fn resolve_client(&self, client_id: &str) -> Result<VerifiedCimdClient, McpOAuthError> {
      if client_id == self.client.client_id {
        Ok(self.client.clone())
      } else {
        Err(McpOAuthError::InvalidClient("unknown test client".into()))
      }
    }
  }

  #[derive(Default)]
  struct TestStore {
    codes: Mutex<HashMap<String, Grant>>,
    refreshes: Mutex<HashMap<String, Grant>>,
  }

  #[async_trait]
  impl McpOAuthAuthorizerPort for TestStore {
    async fn issue_code(&self, grant: Grant) -> Result<String, McpOAuthError> {
      let code = "test_auth_code_123".to_string();
      self.codes.lock().await.insert(code.clone(), grant);
      Ok(code)
    }

    async fn consume_code(&self, code: &str) -> Result<Option<Grant>, McpOAuthError> {
      Ok(self.codes.lock().await.remove(code))
    }
  }

  #[async_trait]
  impl McpOAuthIssuerPort for TestStore {
    async fn issue_token(&self, grant: Grant) -> Result<IssuedToken, McpOAuthError> {
      let refresh = "test_refresh_1".to_string();
      self.refreshes.lock().await.insert(refresh.clone(), grant);
      Ok(IssuedToken {
        token: "myoxus_oauth_access_1".to_string(),
        refresh: Some(refresh),
        until: Utc::now() + Duration::hours(1),
        token_type: TokenType::Bearer,
      })
    }

    async fn refresh_token(&self, refresh_token: &str, grant: Grant) -> Result<RefreshedToken, McpOAuthError> {
      self.refreshes.lock().await.remove(refresh_token);
      let next_refresh = "test_refresh_2".to_string();
      self.refreshes.lock().await.insert(next_refresh.clone(), grant);
      Ok(RefreshedToken {
        token: "myoxus_oauth_access_2".to_string(),
        refresh: Some(next_refresh),
        until: Utc::now() + Duration::hours(1),
        token_type: TokenType::Bearer,
      })
    }

    async fn recover_refresh_grant(&self, refresh_token: &str) -> Result<Option<Grant>, McpOAuthError> {
      Ok(self.refreshes.lock().await.get(refresh_token).cloned())
    }
  }

  struct AllowOwner(&'static str);

  #[async_trait]
  impl McpOAuthConsentPort for AllowOwner {
    async fn evaluate_consent(
      &self,
      _request: &OAuthRequest,
      _pre_grant: &PreGrant,
      _state: Option<&str>,
    ) -> OwnerConsent<OAuthResponse> {
      OwnerConsent::Authorized(self.0.to_string())
    }
  }

  fn test_fixture() -> (McpOAuthInstanceOrigin, Arc<TestCimdResolver>, Arc<TestStore>) {
    let origin = McpOAuthInstanceOrigin::from_effective_origin("https://docs.example.com").unwrap();
    let resolver = Arc::new(TestCimdResolver {
      client: VerifiedCimdClient {
        client_id: "https://antigravity.google/oauth/client-metadata.json".into(),
        client_name: "Google Antigravity".into(),
        client_origin: "https://antigravity.google".into(),
        redirect_uris: vec!["https://antigravity.google/oauth-callback".into()],
        grant_types: vec!["authorization_code".into(), "refresh_token".into()],
        token_endpoint_auth_method: "none".into(),
      },
    });
    let store = Arc::new(TestStore::default());
    (origin, resolver, store)
  }

  async fn build_get(uri: &str) -> OAuthRequest {
    let req = Request::builder().method("GET").uri(uri).body(Body::empty()).unwrap();
    OAuthRequest::from_request(req, &()).await.unwrap()
  }

  async fn build_form_post(body: &str) -> OAuthRequest {
    let req = Request::builder()
      .method("POST")
      .uri("/api/auth/mcp/oauth/token")
      .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
      .body(Body::from(body.to_string()))
      .unwrap();
    OAuthRequest::from_request(req, &()).await.unwrap()
  }

  async fn response_body(resp: axum::response::Response) -> (StatusCode, String) {
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 64).await.unwrap();
    (status, String::from_utf8(bytes.to_vec()).unwrap())
  }

  #[tokio::test]
  async fn full_s256_pkce_code_exchange_and_refresh_flow_succeeds() {
    let (origin, resolver, store) = test_fixture();
    let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));

    let authorize_uri = format!(
      "/api/auth/mcp/oauth/authorize?response_type=code&client_id={}&redirect_uri={}&resource={}&code_challenge={}&code_challenge_method=S256&state=xyz",
      urlencoding::encode("https://antigravity.google/oauth/client-metadata.json"),
      urlencoding::encode("https://antigravity.google/oauth-callback"),
      urlencoding::encode("https://docs.example.com/mcp"),
      urlencoding::encode(&challenge),
    );
    let ep = McpOAuthEndpoint::new(
      resolver.clone(),
      store.clone(),
      store.clone(),
      Some(Arc::new(AllowOwner("user-1"))),
      &origin,
    );
    let resp = execute_authorization_flow(ep, &origin, build_get(&authorize_uri).await)
      .await
      .unwrap()
      .into_response();
    assert_eq!(resp.status(), StatusCode::FOUND);
    let location = resp.headers().get(header::LOCATION).unwrap().to_str().unwrap();
    assert!(location.contains("code=test_auth_code_123"), "location={location}");
    assert!(location.contains("state=xyz"), "location={location}");

    // Exchange code with matching S256 verifier and canonical resource
    let token_body = format!(
      "grant_type=authorization_code&code=test_auth_code_123&client_id={}&redirect_uri={}&code_verifier={}&resource={}",
      urlencoding::encode("https://antigravity.google/oauth/client-metadata.json"),
      urlencoding::encode("https://antigravity.google/oauth-callback"),
      urlencoding::encode(verifier),
      urlencoding::encode("https://docs.example.com/mcp"),
    );
    let ep2 = McpOAuthEndpoint::new(resolver.clone(), store.clone(), store.clone(), None, &origin);
    let (status, json_body) = response_body(
      execute_token_flow(ep2, &origin, build_form_post(&token_body).await)
        .await
        .unwrap()
        .into_response(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body={json_body}");
    assert!(json_body.contains("myoxus_oauth_access_1"));
    assert!(json_body.contains("test_refresh_1"));

    // Refresh via public client (no Basic auth header)
    let refresh_body = format!(
      "grant_type=refresh_token&refresh_token=test_refresh_1&resource={}",
      urlencoding::encode("https://docs.example.com/mcp"),
    );
    let ep3 = McpOAuthEndpoint::new(resolver, store.clone(), store, None, &origin);
    let (status, refresh_json) = response_body(
      execute_token_flow(ep3, &origin, build_form_post(&refresh_body).await)
        .await
        .unwrap()
        .into_response(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body={refresh_json}");
    assert!(refresh_json.contains("myoxus_oauth_access_2"));
    assert!(refresh_json.contains("test_refresh_2"));
  }

  #[tokio::test]
  async fn rejects_plain_pkce_implicit_password_client_credentials_and_wrong_resource() {
    let (origin, resolver, store) = test_fixture();

    // 1. Plain PKCE rejected (redirects error=invalid_request)
    let plain_uri = format!(
      "/api/auth/mcp/oauth/authorize?response_type=code&client_id={}&redirect_uri={}&resource={}&code_challenge=abc&code_challenge_method=plain",
      urlencoding::encode("https://antigravity.google/oauth/client-metadata.json"),
      urlencoding::encode("https://antigravity.google/oauth-callback"),
      urlencoding::encode("https://docs.example.com/mcp"),
    );
    let ep = McpOAuthEndpoint::new(
      resolver.clone(),
      store.clone(),
      store.clone(),
      Some(Arc::new(AllowOwner("user-1"))),
      &origin,
    );
    let resp = execute_authorization_flow(ep, &origin, build_get(&plain_uri).await)
      .await
      .unwrap()
      .into_response();
    assert_eq!(resp.status(), StatusCode::FOUND);
    let loc = resp.headers().get(header::LOCATION).unwrap().to_str().unwrap();
    assert!(
      loc.contains("error=invalid_request"),
      "expected PKCE plain rejection, got {loc}"
    );

    // 2. Implicit response_type=token rejected
    let implicit_uri = format!(
      "/api/auth/mcp/oauth/authorize?response_type=token&client_id={}&redirect_uri={}",
      urlencoding::encode("https://antigravity.google/oauth/client-metadata.json"),
      urlencoding::encode("https://antigravity.google/oauth-callback"),
    );
    let ep_imp = McpOAuthEndpoint::new(resolver.clone(), store.clone(), store.clone(), None, &origin);
    let (status, body) = response_body(
      execute_authorization_flow(ep_imp, &origin, build_get(&implicit_uri).await)
        .await
        .unwrap()
        .into_response(),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.contains("unsupported_response_type"));

    // 3. Password & client_credentials grants rejected
    for grant_type in ["password", "client_credentials"] {
      let ep_tok = McpOAuthEndpoint::new(resolver.clone(), store.clone(), store.clone(), None, &origin);
      let (status, body) = response_body(
        execute_token_flow(
          ep_tok,
          &origin,
          build_form_post(&format!("grant_type={grant_type}")).await,
        )
        .await
        .unwrap()
        .into_response(),
      )
      .await;
      assert_eq!(status, StatusCode::BAD_REQUEST);
      assert!(
        body.contains("unsupported_grant_type"),
        "grant_type={grant_type} body={body}"
      );
    }

    // 4. Wrong RFC 8707 resource rejected
    let ep_res = McpOAuthEndpoint::new(resolver, store.clone(), store, None, &origin);
    let (status, body) = response_body(
      execute_token_flow(
        ep_res,
        &origin,
        build_form_post("grant_type=refresh_token&refresh_token=foo&resource=https://evil.example.com/mcp").await,
      )
      .await
      .unwrap()
      .into_response(),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.contains("invalid_target"), "body={body}");
  }

  #[tokio::test]
  async fn discovery_endpoints_bind_canonical_origin_gate_live_policy_and_throttle_strict() {
    use crate::config::AppConfig;
    use crate::config_reload::ConfigOverrides;
    use crate::handlers::middleware::{ThrottleRoutePolicy, throttle_route_policy, throttle_scope};
    use axum::routing::get;
    use tower::ServiceExt;

    for path in [
      "/api/auth/mcp/oauth/authorize",
      "/api/auth/mcp/oauth/login",
      "/api/auth/mcp/oauth/consent",
      "/api/auth/mcp/oauth/token",
      "/api/auth/mcp/oauth/revoke",
      "/api/auth/mcp/oauth/connections",
    ] {
      assert_eq!(
        throttle_route_policy(path),
        ThrottleRoutePolicy::ProtectedStrict,
        "{path}"
      );
      assert_eq!(throttle_scope(path), "mcp-oauth", "{path}");
    }
    assert_ne!(
      throttle_route_policy("/api/auth/mcp/oauth/assets/mcp-oauth.js"),
      ThrottleRoutePolicy::ProtectedStrict
    );

    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config/default.yaml");
    let raw = std::fs::read_to_string(path).expect("read bundled config");
    let mut cfg: AppConfig =
      myoxus_contracts::config_document::decode_typed_yaml_document(&raw).expect("parse bundled config");
    cfg.server.origin = "https://docs.example.com/".into();
    cfg.mcp.enabled = true;
    cfg.mcp.oauth.enabled = false;

    let state = ApiState::new(cfg.clone());
    let app = axum::Router::new()
      .route(
        "/.well-known/oauth-protected-resource/mcp",
        get(protected_resource_metadata_handler),
      )
      .route(
        "/.well-known/oauth-protected-resource",
        get(protected_resource_metadata_handler),
      )
      .route(
        "/.well-known/oauth-authorization-server",
        get(authorization_server_metadata_handler),
      )
      .with_state(state.clone());

    // Disabled by default -> 404 with no-store
    let disabled_resp = app
      .clone()
      .oneshot(
        Request::builder()
          .uri("/.well-known/oauth-protected-resource/mcp")
          .body(Body::empty())
          .unwrap(),
      )
      .await
      .unwrap();
    assert_eq!(disabled_resp.status(), StatusCode::NOT_FOUND);
    assert_eq!(disabled_resp.headers().get(header::CACHE_CONTROL).unwrap(), "no-store");

    // Enable mcp.oauth.enabled live without restart
    *state.config_overrides.write().await = ConfigOverrides::new(HashMap::from([(
      "mcp.oauth.enabled".to_string(),
      serde_json::json!(true),
    )]));

    // Forged Host/X-Forwarded-Host must never influence issuer or resource
    let prm_mcp = app
      .clone()
      .oneshot(
        Request::builder()
          .uri("/.well-known/oauth-protected-resource/mcp")
          .header("host", "evil.attacker.invalid")
          .header("x-forwarded-host", "evil.attacker.invalid")
          .header("x-forwarded-proto", "http")
          .body(Body::empty())
          .unwrap(),
      )
      .await
      .unwrap();
    assert_eq!(prm_mcp.status(), StatusCode::OK);
    assert_eq!(prm_mcp.headers().get(header::CACHE_CONTROL).unwrap(), "no-store");
    let (_, prm_mcp_body) = response_body(prm_mcp).await;

    let prm_root = app
      .clone()
      .oneshot(
        Request::builder()
          .uri("/.well-known/oauth-protected-resource")
          .body(Body::empty())
          .unwrap(),
      )
      .await
      .unwrap();
    assert_eq!(prm_root.status(), StatusCode::OK);
    let (_, prm_root_body) = response_body(prm_root).await;
    assert_eq!(prm_mcp_body, prm_root_body);

    let prm_json: serde_json::Value = serde_json::from_str(&prm_mcp_body).unwrap();
    assert_eq!(prm_json["resource"], "https://docs.example.com/mcp");
    assert_eq!(
      prm_json["authorization_servers"],
      serde_json::json!(["https://docs.example.com"])
    );
    assert_eq!(prm_json["bearer_methods_supported"], serde_json::json!(["header"]));
    assert!(prm_json.get("scopes_supported").is_none());

    let as_meta = app
      .clone()
      .oneshot(
        Request::builder()
          .uri("/.well-known/oauth-authorization-server")
          .header("host", "evil.attacker.invalid")
          .body(Body::empty())
          .unwrap(),
      )
      .await
      .unwrap();
    assert_eq!(as_meta.status(), StatusCode::OK);
    assert_eq!(as_meta.headers().get(header::CACHE_CONTROL).unwrap(), "no-store");
    let (_, as_body) = response_body(as_meta).await;
    let as_json: serde_json::Value = serde_json::from_str(&as_body).unwrap();
    assert_eq!(as_json["issuer"], "https://docs.example.com");
    assert_eq!(as_json["client_id_metadata_document_supported"], true);
    assert_eq!(as_json["code_challenge_methods_supported"], serde_json::json!(["S256"]));
    assert_eq!(
      as_json["grant_types_supported"],
      serde_json::json!(["authorization_code", "refresh_token"])
    );
    assert_eq!(
      as_json["token_endpoint_auth_methods_supported"],
      serde_json::json!(["none"])
    );
    assert!(as_json.get("scopes_supported").is_none());
    assert!(as_json.get("registration_endpoint").is_none());

    // Disabling global mcp.enabled overrides mcp.oauth.enabled=true immediately
    *state.config_overrides.write().await = ConfigOverrides::new(HashMap::from([
      ("mcp.enabled".to_string(), serde_json::json!(false)),
      ("mcp.oauth.enabled".to_string(), serde_json::json!(true)),
    ]));
    let mcp_off = app
      .oneshot(
        Request::builder()
          .uri("/.well-known/oauth-authorization-server")
          .body(Body::empty())
          .unwrap(),
      )
      .await
      .unwrap();
    assert_eq!(mcp_off.status(), StatusCode::NOT_FOUND);
    assert!(MCP_OAUTH_HTML_CSP.contains("script-src 'self'"));
    assert!(MCP_OAUTH_HTML_CSP.contains("frame-ancestors 'none'"));
    assert!(!MCP_OAUTH_HTML_CSP.contains("[::1]"));
  }

  #[tokio::test]
  async fn consent_form_parses_repeated_allow_scopes_and_legacy_allow_write_docs() {
    let body = "request_id=00000000-0000-0000-0000-000000000001&csrf_token=csrf-tok&allow_scopes=write%3Adocs&allow_scopes=write%3Aworkspaces&allow_scopes=read%3Adatabases&allow_write_docs=1&decision=allow&decision=allow";
    let req = Request::builder()
      .method("POST")
      .uri("/api/auth/mcp/oauth/consent")
      .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
      .body(Body::from(body))
      .unwrap();
    let Form(pairs) = Form::<Vec<(String, String)>>::from_request(req, &()).await.unwrap();
    let parsed = McpOAuthConsentForm::from_pairs(pairs);
    assert_eq!(parsed.request_id, "00000000-0000-0000-0000-000000000001");
    assert_eq!(parsed.csrf_token, "csrf-tok");
    assert_eq!(parsed.decision, "allow");
    assert_eq!(parsed.allow_write_docs.as_deref(), Some("1"));
    assert_eq!(
      parsed.allow_scopes,
      vec!["write:docs", "write:workspaces", "read:databases"]
    );
  }
}
