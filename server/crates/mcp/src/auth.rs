// SPDX-License-Identifier: AGPL-3.0-or-later
//! MCP API key authentication middleware.
//!
//! Extracts `Authorization: Bearer myoxus_<key>` from request headers,
//! SHA-256 hashes it, looks up the key in the database, and injects
//! [`McpAuthContext`] into the request extensions.

use axum::{
  extract::Request,
  http::{HeaderMap, HeaderValue, StatusCode, header},
  middleware::Next,
  response::{IntoResponse, Response},
};
use chrono::Utc;
use std::sync::Arc;

use myoxus_application::api_key::hash_secret_token;
use myoxus_application::auth::AuthError;
use myoxus_application::mcp_oauth::MCP_OAUTH_ACCESS_TOKEN_PREFIX;
use serde::Serialize;
use tracing::{debug, instrument, warn};
use uuid::Uuid;

use crate::router::McpState;

/// Authentication context injected into request extensions after successful
/// API key validation.
#[derive(Debug, Clone)]
pub struct McpAuthContext {
  /// The resolved user ID that owns this API key.
  pub user_id: Uuid,
  /// Scopes granted by this key (e.g. `["read:workspaces", "read:docs"]`).
  pub scopes: Vec<String>,
  /// The API key ID (for rate limiting and audit logging).
  pub key_id: Uuid,
}

impl McpAuthContext {
  /// Returns `true` if the context has the exact scope.
  ///
  /// MCP API keys are delegated user credentials. The historical `admin`
  /// wildcard is intentionally not honored here; tool authorization must stay
  /// explicit and then pass the normal workspace/document ACL checks.
  pub fn has_scope(&self, scope: &str) -> bool {
    self.scopes.iter().any(|s| s == scope)
  }
}

/// JSON error body matching MCP JSON-RPC 2.0 error format.
#[derive(Debug, Serialize)]
struct McpErrorResponse {
  jsonrpc: &'static str,
  error: McpError,
  id: Option<serde_json::Value>,
}

#[derive(Debug, Serialize)]
struct McpError {
  code: i32,
  message: String,
}

fn auth_error_response(code: i32, message: &str, www_authenticate: Option<&str>) -> Response {
  let body = serde_json::to_string(&McpErrorResponse {
    jsonrpc: "2.0",
    error: McpError {
      code,
      message: message.to_string(),
    },
    id: None,
  })
  .unwrap_or_default();

  let mut resp = (StatusCode::UNAUTHORIZED, [("content-type", "application/json")], body).into_response();
  if let Some(challenge) = www_authenticate
    && let Ok(val) = HeaderValue::from_str(challenge)
  {
    resp.headers_mut().insert(header::WWW_AUTHENTICATE, val);
  }
  resp
}

async fn oauth_www_authenticate(state: &McpState) -> Option<String> {
  if !state.availability.oauth_enabled().await {
    return None;
  }
  state
    .availability
    .resource_metadata_url()
    .await
    .map(|url| format!("Bearer resource_metadata=\"{url}\""))
}

/// Extract the raw Bearer token from `Authorization` header.
pub fn extract_bearer(headers: &HeaderMap) -> Option<String> {
  let value = headers.get("authorization")?.to_str().ok()?;
  let token = value.strip_prefix("Bearer ")?;
  if token.is_empty() {
    return None;
  }
  Some(token.to_string())
}

/// Axum middleware that validates `Authorization: Bearer myoxus_<key>` (manual)
/// and `Authorization: Bearer myoxus_oauth_<key>` (instance-local OAuth) headers.
///
/// Injects [`McpAuthContext`] on success; returns 401 JSON-RPC error (with RFC
/// 9728/6750 `WWW-Authenticate: Bearer resource_metadata="..."` when OAuth is
/// effectively enabled) on failure.
#[instrument(skip(state, req, next))]
pub async fn mcp_auth_middleware(
  axum::extract::State(state): axum::extract::State<Arc<McpState>>,
  mut req: Request,
  next: Next,
) -> Response {
  // Feature-disabled MCP should look absent before token validation, matching
  // the product contract for all `/mcp` methods and avoiding auth oracle noise.
  if !state.enabled().await {
    state.record_transport_request("disabled", "unknown");
    return axum::response::Response::builder()
      .status(StatusCode::NOT_FOUND)
      .body(axum::body::Body::empty())
      .expect("static: valid response builder with no custom headers");
  }

  let token = match extract_bearer(req.headers()) {
    Some(t) => t,
    None => {
      state.record_auth_denied("missing_token");
      state.record_transport_request("auth_denied", "unknown");
      warn!("MCP request missing Authorization header");
      let challenge = oauth_www_authenticate(&state).await;
      return auth_error_response(-32001, "Missing or invalid Authorization header", challenge.as_deref());
    }
  };

  if token.starts_with(MCP_OAUTH_ACCESS_TOKEN_PREFIX) {
    // OAuth bearer tokens NEVER fall back to manual API-key auth and require
    // live `mcp.oauth.enabled`, canonical `<origin>/mcp` resource match, active
    // grant/user state, and unexpired access key.
    if !state.availability.oauth_enabled().await {
      state.record_auth_denied("oauth_disabled");
      state.record_transport_request("auth_denied", "unknown");
      warn!("MCP OAuth bearer token rejected because MCP OAuth is disabled");
      return auth_error_response(-32001, "Invalid or expired API key", None);
    }
    let challenge = oauth_www_authenticate(&state).await;
    let Some(expected_resource) = state.availability.oauth_resource().await else {
      state.record_auth_denied("invalid_resource");
      state.record_transport_request("auth_denied", "unknown");
      warn!("MCP OAuth bearer token rejected because canonical resource is unavailable");
      return auth_error_response(-32001, "Invalid or expired API key", challenge.as_deref());
    };
    let Some(oauth_store) = state.oauth_store.as_ref() else {
      state.record_auth_denied("oauth_unavailable");
      state.record_transport_request("auth_denied", "unknown");
      warn!("MCP OAuth bearer token rejected because OAuth store is unavailable");
      return auth_error_response(-32001, "Invalid or expired API key", challenge.as_deref());
    };
    let token_hash = hash_secret_token(&token);
    return match oauth_store
      .find_active_grant_by_access_key_hash(&token_hash, &expected_resource, Utc::now())
      .await
    {
      Ok(Some(active)) => {
        state.key_service.touch_last_used_async(active.api_key.id);
        debug!(
          key_id = %active.api_key.id,
          grant_id = %active.grant.id,
          user_id = %active.api_key.user_id,
          "MCP OAuth request authenticated"
        );
        req.extensions_mut().insert(McpAuthContext {
          user_id: active.api_key.user_id,
          scopes: active.api_key.scopes,
          key_id: active.api_key.id,
        });
        next.run(req).await
      }
      Ok(None) => {
        state.record_auth_denied("invalid_token");
        state.record_transport_request("auth_denied", "unknown");
        warn!("MCP OAuth bearer token invalid, expired, revoked, or wrong resource");
        auth_error_response(-32001, "Invalid or expired API key", challenge.as_deref())
      }
      Err(err) => {
        state.record_auth_denied("other");
        state.record_transport_request("auth_denied", "unknown");
        warn!(error = %err, "MCP OAuth bearer token lookup failed");
        auth_error_response(-32001, "Invalid or expired API key", challenge.as_deref())
      }
    };
  }

  if !token.starts_with("myoxus_") {
    state.record_auth_denied("invalid_token");
    state.record_transport_request("auth_denied", "unknown");
    warn!("MCP request has non-myoxus Bearer token prefix");
    let challenge = oauth_www_authenticate(&state).await;
    return auth_error_response(-32001, "Invalid API key format", challenge.as_deref());
  }

  match state.key_service.authenticate(&token).await {
    Ok(key) => {
      debug!(key_id = %key.id, user_id = %key.user_id, "MCP request authenticated");
      req.extensions_mut().insert(McpAuthContext {
        user_id: key.user_id,
        scopes: key.scopes,
        key_id: key.id,
      });
      next.run(req).await
    }
    Err(e) => {
      state.record_auth_denied(auth_denied_reason(&e));
      state.record_transport_request("auth_denied", "unknown");
      warn!(error = %e, "MCP API key authentication failed");
      let challenge = oauth_www_authenticate(&state).await;
      auth_error_response(-32001, "Invalid or expired API key", challenge.as_deref())
    }
  }
}

fn auth_denied_reason(error: &AuthError) -> &'static str {
  match error {
    AuthError::ExpiredToken => "expired",
    AuthError::InvalidToken | AuthError::TokenNotFound => "invalid_token",
    _ => "other",
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn admin_scope_is_not_a_mcp_wildcard() {
    let ctx = McpAuthContext {
      user_id: Uuid::new_v4(),
      scopes: vec!["admin".to_string()],
      key_id: Uuid::new_v4(),
    };

    assert!(ctx.has_scope("admin"));
    assert!(
      !ctx.has_scope("write:docs"),
      "MCP API keys must grant delegated capabilities explicitly"
    );
  }
}
