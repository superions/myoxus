// SPDX-License-Identifier: AGPL-3.0-or-later
//! Thin protocol-agnostic external SSO facade.
//!
//! Server-rendered sign-in screens (such as instance-local MCP OAuth sign-in)
//! consume this facade so they never import OAuth- or SAML-specific modules or
//! hardcode upstream provider names or labels.

use crate::error::ApiError;
use crate::state::ApiState;

/// Protocol-agnostic external SSO option rendered on interactive sign-in pages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SsoProviderDescriptor {
  /// Stable provider identifier submitted back to [`start_sso_sign_in`].
  pub id: String,
  /// Human-readable button label.
  pub label: String,
}

/// Validates a server-generated post-authentication resume path (strictly under
/// `/api/auth/mcp/oauth/` without protocol-relative prefixes or newlines).
pub(crate) fn is_valid_server_resume_path(path: &str) -> bool {
  path.starts_with("/api/auth/mcp/oauth/") && !path.starts_with("//") && !path.contains('\r') && !path.contains('\n')
}

/// Lists all currently usable external SSO providers across OAuth/OIDC and SAML 2.0.
pub(crate) async fn list_enabled_sso_providers(state: &ApiState) -> Vec<SsoProviderDescriptor> {
  let mut providers = Vec::new();
  for id in crate::auth::oauth::list_enabled_oauth_providers(state).await {
    let label = match id.as_str() {
      "oidc" => "OpenID Connect (SSO)".to_string(),
      "google" => "Google".to_string(),
      "github" => "GitHub".to_string(),
      "apple" => "Apple".to_string(),
      other => other.to_string(),
    };
    providers.push(SsoProviderDescriptor { id, label });
  }

  if let Ok(saml_config) = state.effective_config().await.saml()
    && saml_config.is_usable()
  {
    let label = if saml_config.display_name.trim().is_empty() {
      "SAML SSO".to_string()
    } else {
      saml_config.display_name.trim().to_string()
    };
    providers.push(SsoProviderDescriptor {
      id: "saml".to_string(),
      label,
    });
  }

  providers
}

/// Initiates an upstream external SSO login that resumes a validated
/// server-local path immediately after setting session cookies.
pub(crate) async fn start_sso_sign_in(
  state: &ApiState,
  provider_id: &str,
  server_resume_path: String,
) -> Result<String, ApiError> {
  if !is_valid_server_resume_path(&server_resume_path) {
    return Err(ApiError::BadRequest {
      name: "INVALID_REDIRECT_URI".into(),
      message: "Invalid server resume target".into(),
      data: None,
    });
  }

  if provider_id.trim().eq_ignore_ascii_case("saml") {
    return crate::auth::saml::start_saml_for_server_resume(state, server_resume_path).await;
  }

  crate::auth::oauth::start_upstream_oauth_for_server_resume(state, provider_id, server_resume_path).await
}
