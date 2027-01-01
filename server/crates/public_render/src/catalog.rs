// SPDX-License-Identifier: AGPL-3.0-or-later
use std::collections::BTreeMap;

use chrono::{DateTime, Datelike, Timelike, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tera::{Context, Tera};

/// Standard public/workspace/private/RSVP/social-card design slots eligible for
/// Admin sparse overrides. Security, OAuth, and JS runtime assets are excluded.
pub const HTML_STANDARD_EDITABLE_SLOTS: &[&str] = &[
  "public_page.html.tera",
  "workspace_page.html.tera",
  "private_page.html.tera",
  "rsvp_page.html.tera",
  "social_card.svg.tera",
  "assets/public.css",
  "i18n/en.json",
  "i18n/de.json",
  "i18n/fr.json",
  "i18n/es.json",
];

/// Security-critical OAuth templates, client-side JavaScript runtimes, and OAuth
/// localization files. Strictly release-managed and never overridable.
pub const HTML_SYSTEM_LOCKED_FILES: &[&str] = &[
  "mcp_oauth.html.tera",
  "assets/mcp-oauth.js",
  "assets/public.js",
  "i18n/mcp_oauth/en.json",
  "i18n/mcp_oauth/de.json",
  "i18n/mcp_oauth/fr.json",
  "i18n/mcp_oauth/es.json",
];

/// Complete closed HTML catalog file inventory (standard editable + system locked).
pub const HTML_CATALOG_FILES: &[&str] = &[
  "public_page.html.tera",
  "private_page.html.tera",
  "social_card.svg.tera",
  "workspace_page.html.tera",
  "rsvp_page.html.tera",
  "mcp_oauth.html.tera",
  "assets/public.css",
  "assets/public.js",
  "assets/mcp-oauth.js",
  "i18n/en.json",
  "i18n/de.json",
  "i18n/fr.json",
  "i18n/es.json",
  "i18n/mcp_oauth/en.json",
  "i18n/mcp_oauth/de.json",
  "i18n/mcp_oauth/fr.json",
  "i18n/mcp_oauth/es.json",
];

/// Immutable, process-local capture. Host paths and runtime configuration belong
/// to the Infrastructure provider, never to rendering or document projections.
#[derive(Clone)]
pub struct HtmlRenderer {
  templates: Tera,
  locales: BTreeMap<String, LocalizedLabels>,
  mcp_oauth_locales: BTreeMap<String, McpOAuthLabels>,
  pub(crate) css: String,
  pub(crate) js: String,
  pub(crate) mcp_oauth_js: String,
  content_hash: String,
}

/// Live provider returning an owned `Arc<HtmlRenderer>` snapshot so overlay
/// providers can hot-reload sparse overrides atomically without holding locks
/// across rendering calls.
pub trait HtmlRendererProvider: Send + Sync {
  fn renderer(&self) -> Result<std::sync::Arc<HtmlRenderer>, String>;
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpOAuthLabels {
  pub page_title: String,
  pub instance_label: String,
  pub account_label: String,
  pub client_label: String,
  pub client_origin_label: String,
  pub login_heading: String,
  pub login_subtitle: String,
  pub email_label: String,
  pub password_label: String,
  pub sign_in_button: String,
  pub signing_in: String,
  pub magic_link_toggle: String,
  pub magic_link_send: String,
  pub magic_link_sent: String,
  pub magic_link_code_label: String,
  pub magic_link_verify: String,
  pub mfa_code_label: String,
  pub mfa_verify_button: String,
  pub mfa_enrollment_required: String,
  pub sso_heading: String,
  pub consent_heading: String,
  pub consent_subtitle: String,
  pub permissions_heading: String,
  pub baseline_permissions_heading: String,
  pub optional_permissions_heading: String,
  pub optional_permissions_hint: String,
  pub group_documents_write_title: String,
  pub group_workspaces_git_sync_title: String,
  pub group_databases_title: String,
  pub group_calendar_title: String,
  pub group_automations_title: String,
  pub group_graph_templates_title: String,
  pub group_admin_title: String,
  pub admin_badge_label: String,
  pub admin_warning_body: String,
  pub explicit_admin_warning_heading: String,
  pub scope_read_workspaces: String,
  pub scope_write_workspaces: String,
  pub scope_read_docs: String,
  pub scope_write_docs: String,
  pub scope_read_databases: String,
  pub scope_write_databases: String,
  pub scope_read_document_graph: String,
  pub scope_read_templates: String,
  pub scope_read_automations: String,
  pub scope_write_automations: String,
  pub scope_read_calendar: String,
  pub scope_write_calendar: String,
  pub scope_read_users: String,
  pub scope_write_users: String,
  pub scope_read_organization: String,
  pub scope_write_organization: String,
  pub scope_offline_access: String,
  pub optional_write_label: String,
  pub optional_write_hint: String,
  pub expiry_notice_refresh: String,
  pub expiry_notice_access_only: String,
  pub allow_button: String,
  pub cancel_button: String,
  pub submitting: String,
  pub account_changed_heading: String,
  pub account_changed_body: String,
  pub invalid_heading: String,
  pub invalid_body: String,
  pub expired_heading: String,
  pub expired_body: String,
  pub denied_heading: String,
  pub denied_body: String,
  pub submission_error_heading: String,
  pub submission_error_body: String,
  pub recovery_restart_client: String,
  pub manage_connections_link: String,
  pub connections_heading: String,
  pub connections_subtitle: String,
  pub connections_empty: String,
  pub connections_scopes_label: String,
  pub connections_expires_label: String,
  pub connections_revoked_notice: String,
  pub disconnect_button: String,
  pub captcha_solving: String,
  pub captcha_failed: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LocalizedLabels {
  pub public_document: String,
  pub public_workspace: String,
  pub published_documents: String,
  pub introduction: String,
  pub folders: String,
  pub no_documents: String,
  pub register_columns: BTreeMap<String, String>,
  pub register_changed: String,
  pub register_unversioned: String,
  register_timestamp: String,
  pub search_placeholder: String,
  pub breadcrumb: String,
  pub adjacent_pages: String,
  pub previous: String,
  pub next: String,
  pub contents: String,
  pub footer: String,
  pub copy: String,
  pub copied: String,
  pub failed: String,
  pub plain_text: String,
  pub social_footer: String,
  pub social_untitled: String,
  count_one: String,
  count_other: String,
  updated: String,
  months: [String; 12],
}

impl HtmlRenderer {
  /// Build an [`HtmlRenderer`] from a complete closed file map with zero
  /// compile-time fallback. Every required label key must be present.
  pub fn from_files(files: BTreeMap<String, Vec<u8>>) -> Result<Self, String> {
    Self::from_files_inner(&files, None)
  }

  /// Build an [`HtmlRenderer`] where standard-page `i18n/{lang}.json` entries
  /// may be sparse overrides merged against `defaults["i18n/{lang}.json"]` from
  /// the release catalog. System-locked `i18n/mcp_oauth/{lang}.json` files are
  /// always parsed strictly without sparse fallback.
  pub fn from_files_with_defaults(
    files: &BTreeMap<String, Vec<u8>>,
    defaults: &BTreeMap<String, Vec<u8>>,
  ) -> Result<Self, String> {
    Self::from_files_inner(files, Some(defaults))
  }

  fn from_files_inner(
    files: &BTreeMap<String, Vec<u8>>,
    defaults: Option<&BTreeMap<String, Vec<u8>>>,
  ) -> Result<Self, String> {
    let mut digest = Sha256::new();
    let mut templates = Tera::default();
    templates.autoescape_on(vec![".html.tera", ".svg.tera"]);
    // Tera 2 removed the built-in json_encode filter; keep it registered so
    // bundled and operator-overridden HTML templates preserve their contract.
    templates.register_filter(
      "json_encode",
      |value: &tera::Value, kwargs: tera::Kwargs, _: &tera::State| -> tera::TeraResult<String> {
        let pretty = kwargs.get::<bool>("pretty")?.unwrap_or(false);
        let encoded = if pretty {
          serde_json::to_string_pretty(value)
        } else {
          serde_json::to_string(value)
        };
        encoded.map_err(|err| tera::Error::message(format!("json_encode failed: {err}")))
      },
    );
    let mut locales = BTreeMap::new();
    let mut mcp_oauth_locales = BTreeMap::new();
    let mut decoded = BTreeMap::new();
    for &name in HTML_CATALOG_FILES {
      let bytes = files
        .get(name)
        .ok_or_else(|| format!("missing HTML catalog file: {name}"))?;
      digest.update((name.len() as u64).to_be_bytes());
      digest.update(name.as_bytes());
      digest.update((bytes.len() as u64).to_be_bytes());
      digest.update(bytes);
      let text = std::str::from_utf8(bytes).map_err(|_| format!("HTML catalog file is not UTF-8: {name}"))?;
      if name.ends_with(".tera") {
        templates
          .add_raw_template(name, text)
          .map_err(|err| format!("HTML catalog template {name}: {err}"))?;
      } else if let Some(locale) = name
        .strip_prefix("i18n/mcp_oauth/")
        .and_then(|n| n.strip_suffix(".json"))
      {
        let oauth_labels: McpOAuthLabels =
          serde_json::from_str(text).map_err(|err| format!("HTML catalog mcp_oauth locale {locale}: {err}"))?;
        oauth_labels.validate(locale)?;
        mcp_oauth_locales.insert(locale.to_string(), oauth_labels);
      } else if let Some(locale) = name.strip_prefix("i18n/").and_then(|n| n.strip_suffix(".json")) {
        let default_text = match defaults {
          Some(base) => {
            let raw = base
              .get(name)
              .ok_or_else(|| format!("missing default HTML catalog file: {name}"))?;
            Some(std::str::from_utf8(raw).map_err(|_| format!("default HTML catalog file is not UTF-8: {name}"))?)
          }
          None => None,
        };
        let labels = read_locale(locale, text, default_text, &mut digest)?;
        labels.validate(locale)?;
        locales.insert(locale.to_string(), labels);
      }
      decoded.insert(name, text.to_string());
    }
    let renderer = Self {
      templates,
      locales,
      mcp_oauth_locales,
      css: decoded.remove("assets/public.css").unwrap(),
      js: decoded.remove("assets/public.js").unwrap(),
      mcp_oauth_js: decoded.remove("assets/mcp-oauth.js").unwrap(),
      content_hash: hex::encode(digest.finalize()),
    };
    crate::html::validate_catalog(&renderer)?;
    crate::social_card::validate_catalog(&renderer)?;
    crate::response_pages::validate_catalog(&renderer)?;
    Ok(renderer)
  }

  pub fn content_hash(&self) -> &str {
    &self.content_hash
  }
  pub fn renderer_version(&self, code_version: &str) -> String {
    format!("{code_version}:{}", self.content_hash)
  }
  pub fn public_css(&self) -> &str {
    &self.css
  }
  pub fn public_js(&self) -> &str {
    &self.js
  }
  pub fn mcp_oauth_js(&self) -> &str {
    &self.mcp_oauth_js
  }

  /// Localized confirmation notice shown after revoking a connected MCP OAuth client.
  pub fn mcp_oauth_connections_revoked_notice(&self, locale: &str) -> &str {
    &self.mcp_oauth_labels(locale).connections_revoked_notice
  }
  pub fn mcp_oauth_labels(&self, locale: &str) -> &McpOAuthLabels {
    self
      .mcp_oauth_locales
      .get(language(locale))
      .unwrap_or(&self.mcp_oauth_locales["en"])
  }
  pub fn normalized_language(&self, locale: &str) -> &'static str {
    match language(locale) {
      "de" => "de",
      "fr" => "fr",
      "es" => "es",
      _ => "en",
    }
  }
  pub(crate) fn render(&self, name: &str, context: &Context) -> Result<String, String> {
    self
      .templates
      .render(name, context)
      .map_err(|err| format!("HTML catalog render {name}: {err}"))
  }
  pub(crate) fn labels(&self, locale: &str) -> &LocalizedLabels {
    self.locales.get(language(locale)).unwrap_or(&self.locales["en"])
  }
  pub(crate) fn count(&self, count: usize, locale: &str) -> String {
    let labels = self.labels(locale);
    let singular = count == 1 || (language(locale) == "fr" && count == 0);
    let pattern = if singular {
      &labels.count_one
    } else {
      &labels.count_other
    };
    pattern.replace("{count}", &count.to_string())
  }
  /// Shared reading text for native report cells and the public register.
  pub fn register_column_label(&self, key: &str, locale: &str) -> Result<String, String> {
    self
      .labels(locale)
      .register_columns
      .get(key)
      .cloned()
      .ok_or_else(|| "unsupported register column".into())
  }

  pub fn register_value_text(&self, value: Option<&crate::WorkspaceRegisterValue>, locale: &str) -> String {
    let labels = self.labels(locale);
    match value {
      Some(crate::WorkspaceRegisterValue::Text(value)) => value.clone(),
      Some(crate::WorkspaceRegisterValue::Labels(values)) if !values.is_empty() => values.join(", "),
      Some(crate::WorkspaceRegisterValue::Timestamp(value)) => self.timestamp(*value, locale),
      Some(crate::WorkspaceRegisterValue::Version { label, dirty }) => match (label, dirty) {
        (Some(label), true) => format!("{label} ({})", labels.register_changed),
        (Some(label), false) => label.clone(),
        (None, true) => labels.register_unversioned.clone(),
        (None, false) => "–".into(),
      },
      _ => "–".into(),
    }
  }

  pub(crate) fn timestamp(&self, value: DateTime<Utc>, locale: &str) -> String {
    let labels = self.labels(locale);
    labels
      .register_timestamp
      .replace("{month}", &labels.months[value.month0() as usize])
      .replace("{day}", &value.day().to_string())
      .replace("{year}", &value.year().to_string())
      .replace("{hour}", &format!("{:02}", value.hour()))
      .replace("{minute}", &format!("{:02}", value.minute()))
  }
}

/// Merge sparse operator standard-page locale JSON against the release catalog's
/// own default JSON bytes (no compile-time `include_str!` fallback).
fn read_locale(
  locale: &str,
  text: &str,
  default_text: Option<&str>,
  digest: &mut Sha256,
) -> Result<LocalizedLabels, String> {
  if !matches!(locale, "en" | "de" | "fr" | "es") {
    return Err(format!("unsupported HTML catalog locale: {locale}"));
  }
  let parse = |value: &str| {
    serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(value)
      .map_err(|err| format!("HTML catalog locale {locale}: {err}"))
  };
  let mut projected = parse(text)?;
  if let Some(default_raw) = default_text {
    let defaults = parse(default_raw)?;
    for (key, default_val) in &defaults {
      if !projected.contains_key(key) {
        // Effective inherited default changes must also change the renderer hash.
        let encoded = serde_json::to_vec(default_val).map_err(|err| err.to_string())?;
        digest.update((key.len() as u64).to_be_bytes());
        digest.update(key.as_bytes());
        digest.update((encoded.len() as u64).to_be_bytes());
        digest.update(&encoded);
        projected.insert(key.clone(), default_val.clone());
      } else if let (Some(defaults_map), Some(authored_map)) = (
        default_val.as_object(),
        projected.get_mut(key).and_then(|v| v.as_object_mut()),
      ) {
        for (nested_key, nested_val) in defaults_map {
          if !authored_map.contains_key(nested_key) {
            let encoded = serde_json::to_vec(nested_val).map_err(|err| err.to_string())?;
            digest.update((key.len() as u64).to_be_bytes());
            digest.update(key.as_bytes());
            digest.update((nested_key.len() as u64).to_be_bytes());
            digest.update(nested_key.as_bytes());
            digest.update((encoded.len() as u64).to_be_bytes());
            digest.update(&encoded);
            authored_map.insert(nested_key.clone(), nested_val.clone());
          }
        }
      }
    }
  }
  serde_json::from_value(serde_json::Value::Object(projected))
    .map_err(|err| format!("HTML catalog locale {locale}: {err}"))
}

fn language(locale: &str) -> &str {
  locale.split(['-', '_']).next().unwrap_or("en")
}

impl McpOAuthLabels {
  fn validate(&self, locale: &str) -> Result<(), String> {
    let value = serde_json::to_value(self).map_err(|err| err.to_string())?;
    let empty = value
      .as_object()
      .is_none_or(|map| map.values().any(|v| v.as_str().is_none_or(|s| s.trim().is_empty())));
    if empty {
      return Err(format!("HTML catalog mcp_oauth locale {locale}: empty required label"));
    }
    Ok(())
  }
}

impl LocalizedLabels {
  fn validate(&self, locale: &str) -> Result<(), String> {
    let value = serde_json::to_value(self).map_err(|err| err.to_string())?;
    if value
      .as_object()
      .unwrap()
      .values()
      .any(|value| value.as_str().is_some_and(|text| text.trim().is_empty()))
      || self.months.iter().any(|month| month.trim().is_empty())
      || self.register_columns.values().any(|label| label.trim().is_empty())
    {
      return Err(format!("HTML catalog locale {locale}: empty required label"));
    }
    for (pattern, required) in [
      (&self.count_one, &["{count}"][..]),
      (&self.count_other, &["{count}"][..]),
      (&self.updated, &["{month}", "{day}", "{year}"][..]),
      (
        &self.register_timestamp,
        &["{month}", "{day}", "{year}", "{hour}", "{minute}"][..],
      ),
    ] {
      let mut remainder = pattern.clone();
      for placeholder in required {
        if pattern.matches(placeholder).count() != 1 {
          return Err(format!("HTML catalog locale {locale}: invalid placeholders"));
        }
        remainder = remainder.replace(placeholder, "");
      }
      if remainder.contains(['{', '}']) {
        return Err(format!("HTML catalog locale {locale}: unknown placeholder"));
      }
    }
    Ok(())
  }
}

impl HtmlRendererProvider for HtmlRenderer {
  fn renderer(&self) -> Result<std::sync::Arc<HtmlRenderer>, String> {
    Ok(std::sync::Arc::new(self.clone()))
  }
}

#[cfg(test)]
pub(crate) fn test_renderer() -> &'static HtmlRenderer {
  static CAPTURED: std::sync::OnceLock<HtmlRenderer> = std::sync::OnceLock::new();
  CAPTURED.get_or_init(|| {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates/html");
    let files = HTML_CATALOG_FILES
      .iter()
      .map(|name| (name.to_string(), std::fs::read(root.join(name)).unwrap()))
      .collect();
    HtmlRenderer::from_files(files).unwrap()
  })
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::{
    Document, HtmlRenderOptions, PrivateHtmlRenderOptions, PublicDocIr, PublicSiteShellOptions, render_document_html,
    render_private_document_html,
  };

  #[test]
  fn external_shell_escapes_user_fields_once_and_keeps_trusted_markup() {
    let renderer = test_renderer();
    let ir = PublicDocIr {
      native_fields: Vec::new(),
      document: Document {
        workspace_id: uuid::Uuid::nil(),
        doc_id: uuid::Uuid::nil(),
        title: "<Title & \"owner\">".into(),
        public_mode: "Page".into(),
        metadata_badges: vec![],
        blocks: vec![],
        assets: vec![],
      },
      diagnostics: vec![],
      native_children: Default::default(),
      native_tables: Default::default(),
      mutation_partial: false,
      native_citations: Default::default(),
      native_text: Default::default(),
    };
    let options = HtmlRenderOptions {
      canonical_url: "https://example.test/?a=1&b=2".into(),
      theme_css_url: "/theme.css?a=1&b=2".into(),
      favicon_url: "/favicon.ico".into(),
      noindex: true,
      locale: "de-DE".into(),
      snapshot_relative_links: false,
      site_shell: PublicSiteShellOptions::default(),
    };
    let public = render_document_html(renderer, &ir, &options).unwrap().html;
    let private = render_private_document_html(
      renderer,
      &ir,
      &PrivateHtmlRenderOptions {
        theme_css_url: options.theme_css_url.clone(),
        ..Default::default()
      },
    )
    .unwrap()
    .html;
    for html in [public, private] {
      assert!(html.contains("<title>&lt;Title &amp; &quot;owner&quot;&gt;</title>"));
      assert!(!html.contains("&amp;lt;"));
      assert!(html.contains("noindex,nofollow"));
      assert!(html.contains("<article data-myoxus-role="));
      assert!(html.contains("/theme.css?a=1&amp;b=2"));
      assert!(html.contains(renderer.public_css()));
    }
    assert_eq!(renderer.count(0, "fr-FR"), "0 document");
    assert_eq!(renderer.count(2, "de-DE"), "2 Dokumente");
    assert_eq!(renderer.count(1, "unknown"), "1 document");
    let workspace = uuid::Uuid::new_v4();
    let source = uuid::Uuid::new_v4();
    let document_path = crate::public_document_path(source, "café guide & notes?#");
    let folder_path = crate::public_folder_path(workspace, "folder & one");
    let introduction = crate::document_from_yjs(
      workspace,
      uuid::Uuid::new_v4(),
      "Introduction",
      "Page",
      &yjs::markdown_to_yjs(
        "Introduction",
        "## Native heading\n\nA **public** introduction.\n\n- First entry\n- Second entry",
      )
      .unwrap(),
    )
    .unwrap();
    let index = crate::WorkspaceIndex {
      document_count: 1,
      register_columns: vec!["title".into(), "updatedAt".into()],
      workspace_id: workspace,
      title: "<Title & \"owner\">".into(),
      introduction: Some(introduction),
      folders: vec![crate::WorkspaceIndexFolder {
        title: "<Folder & one>".into(),
        href: folder_path.clone(),
      }],
      items: vec![crate::WorkspaceIndexItem {
        register: std::collections::BTreeMap::from([(
          "updatedAt".into(),
          crate::WorkspaceRegisterValue::Timestamp(chrono::DateTime::from_timestamp(0, 0).unwrap()),
        )]),
        href: Some(document_path.clone()),
        doc_id: uuid::Uuid::new_v4(),
        route_key: "café guide & notes?#".into(),
        title: "<Guide & notes>".into(),
        public_mode: "Page".into(),
      }],
      ..Default::default()
    };
    let workspace_html = crate::render_workspace_index_html(renderer, &index, &options)
      .unwrap()
      .html;
    assert!(workspace_html.contains("<h1>&lt;Title &amp; &quot;owner&quot;&gt;</h1>"));
    assert!(workspace_html.contains("&lt;Folder &amp; one&gt;"));
    assert!(workspace_html.contains("Native heading") && workspace_html.contains("<strong>public</strong>"));
    assert!(workspace_html.contains("data-myoxus-role=\"public-list\""));
    assert!(workspace_html.contains(&document_path) && workspace_html.contains(&folder_path));
    assert!(document_path.ends_with("caf%C3%A9%20guide%20%26%20notes%3F%23"));
    assert!(folder_path.ends_with("?folder=folder+%26+one"));
    assert!(
      workspace_html.find("public-workspace-introduction").unwrap()
        < workspace_html.find("public-folder-link").unwrap()
    );
    assert!(workspace_html.find("public-folder-link").unwrap() < workspace_html.find("public-index-link").unwrap());
    assert!(!workspace_html.contains("&amp;lt;") && !workspace_html.contains("<aside class=\"mx-public-aside\""));
  }
  #[test]
  fn sparse_standard_locale_overrides_merge_against_release_defaults_and_reject_mcp_oauth_leakage() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates/html");
    let defaults: BTreeMap<String, Vec<u8>> = HTML_CATALOG_FILES
      .iter()
      .map(|name| (name.to_string(), std::fs::read(root.join(name)).unwrap()))
      .collect();
    let mut files = defaults.clone();
    for locale in ["en", "de", "fr", "es"] {
      let name = format!("i18n/{locale}.json");
      let mut labels: serde_json::Value = serde_json::from_slice(&files[&name]).unwrap();
      let object = labels.as_object_mut().unwrap();
      object.remove("introduction");
      object.remove("folders");
      object.insert(
        "public_workspace".into(),
        serde_json::Value::String(format!("Custom {locale}")),
      );
      if locale == "en" {
        object.insert("folders".into(), serde_json::Value::String("Custom chapters".into()));
      }
      files.insert(name, serde_json::to_vec(&labels).unwrap());
    }
    // Strict `from_files` rejects incomplete release catalogs without defaults.
    assert!(HtmlRenderer::from_files(files.clone()).is_err());

    // Sparse override merge against release defaults inherits missing keys cleanly.
    let renderer = HtmlRenderer::from_files_with_defaults(&files, &defaults).unwrap();
    for (locale, introduction, folders) in [
      ("en", "Introduction", "Custom chapters"),
      ("de", "Einleitung", "Ordner"),
      ("fr", "Introduction", "Dossiers"),
      ("es", "Introducción", "Carpetas"),
    ] {
      let labels = renderer.labels(locale);
      assert_eq!(labels.public_workspace, format!("Custom {locale}"));
      assert_eq!(labels.introduction, introduction);
      assert_eq!(labels.folders, folders);
      assert!(!renderer.mcp_oauth_labels(locale).page_title.is_empty());
    }

    // Standard-page i18n JSON must reject unknown `mcp_oauth` keys fail-closed.
    let mut poisoned = defaults.clone();
    let mut en_obj: serde_json::Map<String, serde_json::Value> =
      serde_json::from_slice(&poisoned["i18n/en.json"]).unwrap();
    en_obj.insert("mcp_oauth".into(), serde_json::json!({ "page_title": "Injected" }));
    poisoned.insert("i18n/en.json".into(), serde_json::to_vec(&en_obj).unwrap());
    assert!(HtmlRenderer::from_files_with_defaults(&poisoned, &defaults).is_err());
  }

  #[test]
  fn editable_and_locked_html_slots_partition_catalog_files_disjointly() {
    use std::collections::BTreeSet;
    let editable: BTreeSet<&str> = HTML_STANDARD_EDITABLE_SLOTS.iter().copied().collect();
    let locked: BTreeSet<&str> = HTML_SYSTEM_LOCKED_FILES.iter().copied().collect();
    let all: BTreeSet<&str> = HTML_CATALOG_FILES.iter().copied().collect();

    assert_eq!(editable.len(), HTML_STANDARD_EDITABLE_SLOTS.len());
    assert_eq!(locked.len(), HTML_SYSTEM_LOCKED_FILES.len());
    assert!(editable.is_disjoint(&locked));
    let union: BTreeSet<&str> = editable.union(&locked).copied().collect();
    assert_eq!(union, all);
    for forbidden in [
      "mcp_oauth.html.tera",
      "assets/mcp-oauth.js",
      "assets/public.js",
      "i18n/mcp_oauth/en.json",
      "i18n/mcp_oauth/de.json",
      "i18n/mcp_oauth/fr.json",
      "i18n/mcp_oauth/es.json",
    ] {
      assert!(!editable.contains(forbidden), "{forbidden} must never be editable");
      assert!(locked.contains(forbidden), "{forbidden} must be system-locked");
    }
  }
}
