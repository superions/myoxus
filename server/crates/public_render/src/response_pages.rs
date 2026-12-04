// SPDX-License-Identifier: AGPL-3.0-or-later
use serde::Serialize;
use tera::Context;

use crate::HtmlRenderer;

/// Metadata only: authorization and indexability remain the handler's decision.
#[derive(Serialize)]
pub struct WorkspacePageContext<'a> {
  pub title: Option<&'a str>,
  pub summary: Option<&'a str>,
  pub avatar: Option<&'a str>,
  pub indexable: bool,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RsvpPageState {
  Success,
  InvalidLink,
  InvalidStatus,
  Unavailable,
  UpdateFailure,
}

/// Credential-free display values. Token validation and participant writes must
/// finish in the handler; neither tokens nor storage errors belong in this view.
#[derive(Serialize)]
pub struct RsvpPageContext<'a> {
  pub state: RsvpPageState,
  pub status: Option<&'a str>,
  pub event_title: Option<&'a str>,
  pub failure: Option<&'a str>,
}

pub fn render_workspace_page(renderer: &HtmlRenderer, context: &WorkspacePageContext<'_>) -> Result<String, String> {
  let context = Context::from_serialize(context).map_err(|err| err.to_string())?;
  renderer.render("workspace_page.html.tera", &context)
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum McpOAuthPageState {
  Login,
  Consent,
  AccountChanged,
  InvalidRequest,
  Expired,
  Denied,
  SubmissionError,
  Connections,
}

#[derive(Debug, Clone, Serialize)]
pub struct McpOAuthScopeView {
  pub code: String,
  pub description: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct McpOAuthSsoProviderView {
  pub id: String,
  pub label: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct McpOAuthGrantView {
  pub id: String,
  pub client_name: String,
  pub client_origin: Option<String>,
  pub scopes_display: String,
  pub expires_display: String,
}

/// Credential-free display context for server-rendered MCP OAuth login, consent,
/// error, and connected-clients pages (`mcp_oauth.html.tera`).
#[derive(Serialize)]
pub struct McpOAuthPageContext<'a> {
  pub state: McpOAuthPageState,
  pub locale: &'a str,
  pub brand_logo_url: Option<&'a str>,
  pub instance_origin: Option<&'a str>,
  pub request_id: Option<&'a str>,
  pub csrf_token: Option<&'a str>,
  pub login_target: Option<&'a str>,
  pub account_email: Option<&'a str>,
  pub account_name: Option<&'a str>,
  pub client_name: Option<&'a str>,
  pub client_origin: Option<&'a str>,
  pub requested_scopes: Vec<McpOAuthScopeView>,
  pub can_offer_optional_write: bool,
  pub can_issue_refresh_token: bool,
  pub captcha_enabled: bool,
  pub sso_providers: Vec<McpOAuthSsoProviderView>,
  pub grants: Vec<McpOAuthGrantView>,
  pub error_message: Option<&'a str>,
  pub status_notice: Option<&'a str>,
}

/// Maps a canonical MCP OAuth scope token to its localized plain-language label.
pub fn localize_mcp_oauth_scope(renderer: &HtmlRenderer, locale: &str, scope: &str) -> String {
  let labels = renderer.mcp_oauth_labels(locale);
  match scope {
    "read:workspaces" => labels.scope_read_workspaces.clone(),
    "read:docs" => labels.scope_read_docs.clone(),
    "write:docs" => labels.scope_write_docs.clone(),
    "offline_access" => labels.scope_offline_access.clone(),
    other => other.to_string(),
  }
}

pub fn render_mcp_oauth_page(renderer: &HtmlRenderer, context: &McpOAuthPageContext<'_>) -> Result<String, String> {
  let mut tera_ctx = Context::from_serialize(context).map_err(|err| err.to_string())?;
  let lang = renderer.normalized_language(context.locale);
  let labels = renderer.mcp_oauth_labels(lang);
  tera_ctx.insert("lang", lang);
  tera_ctx.insert("labels", labels);
  renderer.render("mcp_oauth.html.tera", &tera_ctx)
}

pub fn render_rsvp_page(renderer: &HtmlRenderer, context: &RsvpPageContext<'_>) -> Result<String, String> {
  let mut context = Context::from_serialize(context).map_err(|err| err.to_string())?;
  // Only the catalog stylesheet is trusted markup; all display values autoescape.
  context.insert("public_css", renderer.public_css());
  renderer.render("rsvp_page.html.tera", &context)
}

pub(crate) fn validate_catalog(renderer: &HtmlRenderer) -> Result<(), String> {
  for indexable in [false, true] {
    for populated in [false, true] {
      render_workspace_page(
        renderer,
        &WorkspacePageContext {
          title: populated.then_some("<Workspace & title>"),
          summary: populated.then_some("<Summary & description>"),
          avatar: populated.then_some("/avatar?a=1&b=2"),
          indexable,
        },
      )?;
    }
  }
  for state in [
    RsvpPageState::Success,
    RsvpPageState::InvalidLink,
    RsvpPageState::InvalidStatus,
    RsvpPageState::Unavailable,
    RsvpPageState::UpdateFailure,
  ] {
    for status in [
      None,
      Some("accepted"),
      Some("declined"),
      Some("tentative"),
      Some("needs_action"),
    ] {
      for populated in [false, true] {
        render_rsvp_page(
          renderer,
          &RsvpPageContext {
            state,
            status,
            event_title: populated.then_some("<Event & title>"),
            failure: populated.then_some("<Failure & detail>"),
          },
        )?;
      }
    }
  }
  for locale in ["en", "de", "fr", "es"] {
    for state in [
      McpOAuthPageState::Login,
      McpOAuthPageState::Consent,
      McpOAuthPageState::AccountChanged,
      McpOAuthPageState::InvalidRequest,
      McpOAuthPageState::Expired,
      McpOAuthPageState::Denied,
      McpOAuthPageState::SubmissionError,
      McpOAuthPageState::Connections,
    ] {
      for can_offer_optional_write in [false, true] {
        let brand_logo_url = can_offer_optional_write.then_some("/style/logo.png?v=deadbeef");
        let html = render_mcp_oauth_page(
          renderer,
          &McpOAuthPageContext {
            state,
            locale,
            brand_logo_url,
            instance_origin: Some("https://docs.example.test"),
            request_id: Some("00000000-0000-0000-0000-000000000000"),
            csrf_token: Some("csrf-probe"),
            login_target: Some("authorize"),
            account_email: Some("user+<x>@example.test"),
            account_name: Some("<User & Name>"),
            client_name: Some("<Client & App>"),
            client_origin: Some("https://client.example.test"),
            requested_scopes: vec![McpOAuthScopeView {
              code: "read:docs".into(),
              description: localize_mcp_oauth_scope(renderer, locale, "read:docs"),
            }],
            can_offer_optional_write,
            can_issue_refresh_token: true,
            captcha_enabled: true,
            sso_providers: vec![McpOAuthSsoProviderView {
              id: "oidc".into(),
              label: "<SSO & Provider>".into(),
            }],
            grants: vec![McpOAuthGrantView {
              id: "00000000-0000-0000-0000-000000000001".into(),
              client_name: "<Connected & Client>".into(),
              client_origin: Some("https://client.example.test".into()),
              scopes_display: "read:workspaces, read:docs".into(),
              expires_display: "2026-12-30".into(),
            }],
            error_message: Some("<Error & Detail>"),
            status_notice: Some("<Notice & Status>"),
          },
        )?;
        if html.contains("<script>")
          || html.contains("<script ") && !html.contains("/api/auth/mcp/oauth/assets/mcp-oauth.js")
        {
          return Err("mcp_oauth.html.tera must not contain inline scripts".into());
        }
        if html.contains("<Client & App>") || html.contains("<Error & Detail>") {
          return Err("mcp_oauth.html.tera failed to escape untrusted display values".into());
        }
      }
    }
  }
  Ok(())
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn response_pages_escape_display_values_and_keep_noindex_policy() {
    let renderer = crate::catalog::test_renderer();
    for indexable in [false, true] {
      let html = render_workspace_page(
        renderer,
        &WorkspacePageContext {
          title: Some("<script>&title"),
          summary: Some("\"&summary"),
          avatar: Some("/avatar?a=1&b=2"),
          indexable,
        },
      )
      .unwrap();
      assert!(html.contains("&lt;script&gt;&amp;title"));
      assert!(!html.contains("&amp;lt;"));
      assert_eq!(html.contains("content=\"noindex\""), !indexable);
      assert!(html.contains("avatar?a=1&amp;b=2"));
    }
    for state in [
      RsvpPageState::Success,
      RsvpPageState::InvalidLink,
      RsvpPageState::InvalidStatus,
      RsvpPageState::Unavailable,
      RsvpPageState::UpdateFailure,
    ] {
      let html = render_rsvp_page(
        renderer,
        &RsvpPageContext {
          state,
          status: Some("<status>"),
          event_title: Some("<event>"),
          failure: Some("<failure>"),
        },
      )
      .unwrap();
      assert!(html.starts_with("<!doctype html>"));
      assert!(html.contains("noindex,nofollow"));
      assert!(html.contains("/api/branding/theme.css"));
      assert!(!html.contains("<status>") && !html.contains("<event>") && !html.contains("<failure>"));
      assert!(!html.contains("&amp;lt;"));
    }
  }

  #[test]
  fn mcp_oauth_page_renders_configured_logo_or_bilch_and_wordmark_fallback() {
    let renderer = crate::catalog::test_renderer();
    let base_context = |brand_logo_url| McpOAuthPageContext {
      state: McpOAuthPageState::Login,
      locale: "de",
      brand_logo_url,
      instance_origin: Some("https://docs.example.test"),
      request_id: Some("00000000-0000-0000-0000-000000000000"),
      csrf_token: Some("csrf-probe"),
      login_target: Some("authorize"),
      account_email: None,
      account_name: None,
      client_name: Some("Codex"),
      client_origin: Some("https://chatgpt.com"),
      requested_scopes: Vec::new(),
      can_offer_optional_write: false,
      can_issue_refresh_token: true,
      captcha_enabled: false,
      sso_providers: Vec::new(),
      grants: Vec::new(),
      error_message: None,
      status_notice: None,
    };

    let fallback_html = render_mcp_oauth_page(renderer, &base_context(None)).unwrap();
    assert!(!fallback_html.contains("data-brand-logo"));
    assert!(fallback_html.contains("class=\"mx-oauth-brand-fallback\" data-brand-fallback>"));
    assert!(fallback_html.contains("class=\"mx-oauth-brand-mascot\""));
    assert!(fallback_html.contains("class=\"mx-oauth-brand-wordmark\""));

    let custom_html = render_mcp_oauth_page(
      renderer,
      &base_context(Some("/style/logo.png?v=0123456789abcdef")),
    )
    .unwrap();
    assert!(custom_html.contains(
      "class=\"mx-oauth-brand-logo\" src=\"/style/logo.png?v=0123456789abcdef\" alt=\"Myoxus\" data-brand-logo"
    ));
    assert!(custom_html.contains("class=\"mx-oauth-brand-fallback\" data-brand-fallback hidden>"));
  }
}
