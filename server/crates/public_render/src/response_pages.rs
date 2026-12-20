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
  pub input_id: String,
  pub elevated: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct McpOAuthOptionalScopeGroupView {
  pub id: String,
  pub title: String,
  pub admin_only: bool,
  pub scopes: Vec<McpOAuthScopeView>,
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
  pub optional_scope_groups: Vec<McpOAuthOptionalScopeGroupView>,
  pub has_elevated_requested_scopes: bool,
  pub can_offer_optional_write: bool,
  pub can_issue_refresh_token: bool,
  pub captcha_enabled: bool,
  pub sso_providers: Vec<McpOAuthSsoProviderView>,
  pub grants: Vec<McpOAuthGrantView>,
  pub error_message: Option<&'a str>,
  pub status_notice: Option<&'a str>,
}

/// Converts a canonical MCP scope code (e.g. `read:document_graph`) into a
/// stable HTML element ID suffix (`read-document-graph`).
pub fn mcp_oauth_scope_input_id(scope: &str) -> String {
  scope
    .chars()
    .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' })
    .collect()
}

/// Maps a canonical MCP OAuth scope token to its localized plain-language label.
pub fn localize_mcp_oauth_scope(renderer: &HtmlRenderer, locale: &str, scope: &str) -> String {
  let labels = renderer.mcp_oauth_labels(locale);
  match scope {
    "read:workspaces" => labels.scope_read_workspaces.clone(),
    "write:workspaces" => labels.scope_write_workspaces.clone(),
    "read:docs" => labels.scope_read_docs.clone(),
    "write:docs" => labels.scope_write_docs.clone(),
    "read:databases" => labels.scope_read_databases.clone(),
    "write:databases" => labels.scope_write_databases.clone(),
    "read:document_graph" => labels.scope_read_document_graph.clone(),
    "read:templates" => labels.scope_read_templates.clone(),
    "read:automations" => labels.scope_read_automations.clone(),
    "write:automations" => labels.scope_write_automations.clone(),
    "read:calendar" => labels.scope_read_calendar.clone(),
    "write:calendar" => labels.scope_write_calendar.clone(),
    "read:users" => labels.scope_read_users.clone(),
    "write:users" => labels.scope_write_users.clone(),
    "read:organization" => labels.scope_read_organization.clone(),
    "write:organization" => labels.scope_write_organization.clone(),
    "offline_access" => labels.scope_offline_access.clone(),
    other => other.to_string(),
  }
}

/// Maps a canonical optional consent group identifier to its localized title.
pub fn localize_mcp_oauth_scope_group_title(renderer: &HtmlRenderer, locale: &str, group_id: &str) -> String {
  let labels = renderer.mcp_oauth_labels(locale);
  match group_id {
    "documents_write" => labels.group_documents_write_title.clone(),
    "workspaces_git_sync" => labels.group_workspaces_git_sync_title.clone(),
    "databases" => labels.group_databases_title.clone(),
    "calendar" => labels.group_calendar_title.clone(),
    "automations" => labels.group_automations_title.clone(),
    "knowledge_graph_templates" => labels.group_graph_templates_title.clone(),
    "users_organization_admin" => labels.group_admin_title.clone(),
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
    for scope in [
      "read:workspaces",
      "write:workspaces",
      "read:docs",
      "write:docs",
      "read:databases",
      "write:databases",
      "read:document_graph",
      "read:templates",
      "read:automations",
      "write:automations",
      "read:calendar",
      "write:calendar",
      "read:users",
      "write:users",
      "read:organization",
      "write:organization",
      "offline_access",
    ] {
      let localized = localize_mcp_oauth_scope(renderer, locale, scope);
      if localized == scope || localized.trim().is_empty() {
        return Err(format!("missing localized MCP OAuth scope label for {locale}/{scope}"));
      }
    }
    for group_id in [
      "documents_write",
      "workspaces_git_sync",
      "databases",
      "calendar",
      "automations",
      "knowledge_graph_templates",
      "users_organization_admin",
    ] {
      let title = localize_mcp_oauth_scope_group_title(renderer, locale, group_id);
      if title == group_id || title.trim().is_empty() {
        return Err(format!(
          "missing localized MCP OAuth scope group title for {locale}/{group_id}"
        ));
      }
    }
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
        let optional_scope_groups = if can_offer_optional_write {
          vec![
            McpOAuthOptionalScopeGroupView {
              id: "documents_write".into(),
              title: localize_mcp_oauth_scope_group_title(renderer, locale, "documents_write"),
              admin_only: false,
              scopes: vec![McpOAuthScopeView {
                code: "write:docs".into(),
                description: localize_mcp_oauth_scope(renderer, locale, "write:docs"),
                input_id: mcp_oauth_scope_input_id("write:docs"),
                elevated: false,
              }],
            },
            McpOAuthOptionalScopeGroupView {
              id: "users_organization_admin".into(),
              title: localize_mcp_oauth_scope_group_title(renderer, locale, "users_organization_admin"),
              admin_only: true,
              scopes: vec![McpOAuthScopeView {
                code: "read:users".into(),
                description: localize_mcp_oauth_scope(renderer, locale, "read:users"),
                input_id: mcp_oauth_scope_input_id("read:users"),
                elevated: true,
              }],
            },
          ]
        } else {
          Vec::new()
        };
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
              input_id: mcp_oauth_scope_input_id("read:docs"),
              elevated: false,
            }],
            optional_scope_groups,
            has_elevated_requested_scopes: !can_offer_optional_write,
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
      optional_scope_groups: Vec::new(),
      has_elevated_requested_scopes: false,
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

    let custom_html =
      render_mcp_oauth_page(renderer, &base_context(Some("/style/logo.png?v=0123456789abcdef"))).unwrap();
    assert!(custom_html.contains(
      "class=\"mx-oauth-brand-logo\" src=\"/style/logo.png?v=0123456789abcdef\" alt=\"Myoxus\" data-brand-logo"
    ));
    assert!(custom_html.contains("class=\"mx-oauth-brand-fallback\" data-brand-fallback hidden>"));
  }

  #[test]
  fn mcp_oauth_consent_renders_grouped_unchecked_scopes_and_gates_admin_warning() {
    let renderer = crate::catalog::test_renderer();
    let make_scope = |code: &str, elevated: bool| McpOAuthScopeView {
      code: code.into(),
      description: localize_mcp_oauth_scope(renderer, "en", code),
      input_id: mcp_oauth_scope_input_id(code),
      elevated,
    };
    let standard_groups = vec![
      McpOAuthOptionalScopeGroupView {
        id: "documents_write".into(),
        title: localize_mcp_oauth_scope_group_title(renderer, "en", "documents_write"),
        admin_only: false,
        scopes: vec![make_scope("write:docs", false)],
      },
      McpOAuthOptionalScopeGroupView {
        id: "workspaces_git_sync".into(),
        title: localize_mcp_oauth_scope_group_title(renderer, "en", "workspaces_git_sync"),
        admin_only: false,
        scopes: vec![make_scope("write:workspaces", false)],
      },
    ];
    let admin_group = McpOAuthOptionalScopeGroupView {
      id: "users_organization_admin".into(),
      title: localize_mcp_oauth_scope_group_title(renderer, "en", "users_organization_admin"),
      admin_only: true,
      scopes: vec![
        make_scope("read:users", true),
        make_scope("write:users", true),
        make_scope("read:organization", true),
        make_scope("write:organization", true),
      ],
    };

    // Non-admin omitted-scope consent: renders standard groups unchecked, NEVER admin group.
    let non_admin_html = render_mcp_oauth_page(
      renderer,
      &McpOAuthPageContext {
        state: McpOAuthPageState::Consent,
        locale: "en",
        brand_logo_url: None,
        instance_origin: Some("https://docs.example.test"),
        request_id: Some("00000000-0000-0000-0000-000000000000"),
        csrf_token: Some("csrf-probe"),
        login_target: None,
        account_email: Some("member@example.test"),
        account_name: Some("Member"),
        client_name: Some("Antigravity"),
        client_origin: Some("https://antigravity.google"),
        requested_scopes: vec![make_scope("read:workspaces", false), make_scope("read:docs", false)],
        optional_scope_groups: standard_groups.clone(),
        has_elevated_requested_scopes: false,
        can_offer_optional_write: true,
        can_issue_refresh_token: true,
        captcha_enabled: false,
        sso_providers: Vec::new(),
        grants: Vec::new(),
        error_message: None,
        status_notice: None,
      },
    )
    .unwrap();
    assert!(non_admin_html.contains("name=\"allow_scopes\" value=\"write:docs\""));
    assert!(non_admin_html.contains("name=\"allow_scopes\" value=\"write:workspaces\""));
    assert!(!non_admin_html.contains("data-mcp-oauth-admin-group"));
    assert!(!non_admin_html.contains("read:users"));
    assert!(!non_admin_html.contains(" checked"));

    // Active global admin omitted-scope consent: renders elevated warning admin group unchecked.
    let mut all_groups = standard_groups;
    all_groups.push(admin_group);
    let admin_html = render_mcp_oauth_page(
      renderer,
      &McpOAuthPageContext {
        state: McpOAuthPageState::Consent,
        locale: "en",
        brand_logo_url: None,
        instance_origin: Some("https://docs.example.test"),
        request_id: Some("00000000-0000-0000-0000-000000000000"),
        csrf_token: Some("csrf-probe"),
        login_target: None,
        account_email: Some("admin@example.test"),
        account_name: Some("Admin"),
        client_name: Some("Antigravity"),
        client_origin: Some("https://antigravity.google"),
        requested_scopes: vec![make_scope("read:workspaces", false), make_scope("read:docs", false)],
        optional_scope_groups: all_groups,
        has_elevated_requested_scopes: false,
        can_offer_optional_write: true,
        can_issue_refresh_token: true,
        captcha_enabled: false,
        sso_providers: Vec::new(),
        grants: Vec::new(),
        error_message: None,
        status_notice: None,
      },
    )
    .unwrap();
    assert!(admin_html.contains("data-mcp-oauth-admin-group"));
    assert!(admin_html.contains("name=\"allow_scopes\" value=\"read:users\""));
    assert!(admin_html.contains("name=\"allow_scopes\" value=\"write:organization\""));
    assert!(!admin_html.contains(" checked"));

    // Explicit scope request: NEVER renders optional checkboxes; shows elevated banner when admin scope requested.
    let explicit_admin_html = render_mcp_oauth_page(
      renderer,
      &McpOAuthPageContext {
        state: McpOAuthPageState::Consent,
        locale: "en",
        brand_logo_url: None,
        instance_origin: Some("https://docs.example.test"),
        request_id: Some("00000000-0000-0000-0000-000000000000"),
        csrf_token: Some("csrf-probe"),
        login_target: None,
        account_email: Some("admin@example.test"),
        account_name: Some("Admin"),
        client_name: Some("Antigravity"),
        client_origin: Some("https://antigravity.google"),
        requested_scopes: vec![make_scope("read:workspaces", false), make_scope("read:users", true)],
        optional_scope_groups: Vec::new(),
        has_elevated_requested_scopes: true,
        can_offer_optional_write: false,
        can_issue_refresh_token: false,
        captcha_enabled: false,
        sso_providers: Vec::new(),
        grants: Vec::new(),
        error_message: None,
        status_notice: None,
      },
    )
    .unwrap();
    assert!(!explicit_admin_html.contains("name=\"allow_scopes\""));
    assert!(explicit_admin_html.contains("data-mcp-oauth-elevated-warning"));
  }
}
