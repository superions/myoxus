// SPDX-License-Identifier: AGPL-3.0-or-later

use myoxus_application::ports::{MailTemplate, PortError, PortResult};
use scraper::{Html, Selector};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
  collections::{BTreeMap, HashMap},
  fs,
};
use tera::{Context, Tera};

pub const MAIL_LANGUAGES: [&str; 5] = ["en", "de", "fr", "es", "it"];

/// Exact runtime inline mail assets shipped inside `myoxus.features.mail-templates`.
/// `assets/inter-OFL.txt` stays in Git as license provenance only.
pub const MAIL_INLINE_ASSETS: &[(&str, &str, &str)] = &[
  ("assets/product-mark.png", "myoxus-mark", "image/png"),
  ("assets/inter-regular-latin.woff2", "myoxus-inter-latin", "font/woff2"),
  (
    "assets/inter-regular-latin-ext.woff2",
    "myoxus-inter-latin-ext",
    "font/woff2",
  ),
];

/// Closed file inventory required for a complete Mail template catalog (relative to `mail/`).
pub fn required_mail_catalog_files() -> Vec<String> {
  let mut files =
    Vec::with_capacity(1 + MAIL_LANGUAGES.len() * (1 + MailTemplate::ALL.len()) + MAIL_INLINE_ASSETS.len());
  files.push("_layout.html".to_string());
  for language in MAIL_LANGUAGES {
    files.push(format!("{language}/_copy.json"));
    for template in MailTemplate::ALL {
      files.push(format!("{language}/{}.html", template.name()));
    }
  }
  for &(path, _, _) in MAIL_INLINE_ASSETS {
    files.push(path.to_string());
  }
  files
}

#[derive(Clone)]
pub struct InlineMailAsset {
  pub id: &'static str,
  pub content_type: &'static str,
  pub bytes: Vec<u8>,
}

#[derive(Clone)]
pub struct MailTemplateRenderer {
  tera: Tera,
  copy: HashMap<String, Value>,
  pub assets: Vec<InlineMailAsset>,
}

/// Closed localized role labels required inside every `<lang>/_copy.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MailRoleLabels {
  #[serde(rename = "Owner")]
  owner: String,
  #[serde(rename = "Admin")]
  admin: String,
  #[serde(rename = "Collaborator")]
  collaborator: String,
  #[serde(rename = "Reader")]
  reader: String,
  #[serde(rename = "Editor")]
  editor: String,
  #[serde(rename = "Commenter")]
  commenter: String,
  #[serde(rename = "Manager")]
  manager: String,
}

/// Closed schema for `<lang>/_copy.json` so unknown keys, non-string leaves,
/// or malformed/empty `roles` entries fail closed during validation and reload.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct MailCopySchema {
  greeting: String,
  fallback_label: String,
  footer: String,
  code: String,
  roles: MailRoleLabels,
  actor_fallback: String,
  event_fallback: String,
  document_fallback: String,
  workspace_fallback: String,
  row_fallback: String,
  key_fallback: String,
  no_expiration: String,
}

impl MailCopySchema {
  fn validate(&self, language: &str) -> PortResult<()> {
    for (key, value) in [
      ("greeting", self.greeting.as_str()),
      ("fallbackLabel", self.fallback_label.as_str()),
      ("footer", self.footer.as_str()),
      ("code", self.code.as_str()),
      ("actorFallback", self.actor_fallback.as_str()),
      ("eventFallback", self.event_fallback.as_str()),
      ("documentFallback", self.document_fallback.as_str()),
      ("workspaceFallback", self.workspace_fallback.as_str()),
      ("rowFallback", self.row_fallback.as_str()),
      ("keyFallback", self.key_fallback.as_str()),
      ("noExpiration", self.no_expiration.as_str()),
      ("roles.Owner", self.roles.owner.as_str()),
      ("roles.Admin", self.roles.admin.as_str()),
      ("roles.Collaborator", self.roles.collaborator.as_str()),
      ("roles.Reader", self.roles.reader.as_str()),
      ("roles.Editor", self.roles.editor.as_str()),
      ("roles.Commenter", self.roles.commenter.as_str()),
      ("roles.Manager", self.roles.manager.as_str()),
    ] {
      if value.trim().is_empty() {
        return Err(PortError::InvalidInput(format!(
          "Missing mail copy field: {language}/{key}"
        )));
      }
    }
    Ok(())
  }
}

pub struct RenderedMail {
  pub subject: String,
  pub html: String,
  pub text: String,
}

/// Tera reports include failures as formatted messages containing source lines.
/// Only expose the reference and the catalog name, never the source excerpt.
fn missing_include(report: &str) -> Option<(&str, &str)> {
  let mut lines = report.lines();
  let target = lines
    .next()?
    .strip_prefix("error: Unknown template `")?
    .strip_suffix('`')?;
  let (file, _) = lines.next()?.trim_start().strip_prefix("--> ")?.split_once(':')?;
  let safe_name =
    |s: &str| !s.is_empty() && s.len() <= 256 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-/".contains(&b));
  (safe_name(file) && safe_name(target)).then_some((file, target))
}

fn catalog_error(error: tera::Error) -> PortError {
  let detail = match error.kind() {
    tera::ErrorKind::SyntaxError(report) => format!("Mail file {}: invalid Tera syntax", report.filename()),
    tera::ErrorKind::Msg(report) if let Some((file, target)) = missing_include(report) => {
      format!("Mail file {file}: missing required include {target}")
    }
    _ => "Mail catalog has missing files or invalid Tera syntax".into(),
  };
  PortError::InvalidInput(detail)
}

impl MailTemplateRenderer {
  /// Load and validate a complete catalog strictly from an in-memory file map
  /// keyed by `mail/`-relative paths (`_layout.html`, `<lang>/_copy.json`,
  /// `<lang>/<template>.html`, and [`MAIL_INLINE_ASSETS`]).
  pub fn from_files(files: &BTreeMap<String, Vec<u8>>) -> PortResult<Self> {
    Self::from_files_with_defaults(files, None)
  }

  /// Load and validate a catalog where `<lang>/_copy.json` may carry sparse
  /// overrides merged against `defaults` (the shipped release catalog bytes) so
  /// newly introduced release keys are inherited automatically across upgrades.
  pub fn from_files_with_defaults(
    files: &BTreeMap<String, Vec<u8>>,
    defaults: Option<&BTreeMap<String, Vec<u8>>>,
  ) -> PortResult<Self> {
    let layout_bytes = files
      .get("_layout.html")
      .ok_or_else(|| PortError::InvalidInput("Missing mail layout: _layout.html".into()))?;
    let layout_str = std::str::from_utf8(layout_bytes)
      .map_err(|_| PortError::InvalidInput("Mail layout _layout.html is not valid UTF-8".into()))?;
    let mut raw_templates: Vec<(String, &str)> = vec![("_layout.html".to_string(), layout_str)];
    let mut copy = HashMap::new();
    for language in MAIL_LANGUAGES {
      let copy_path = format!("{language}/_copy.json");
      let copy_bytes = files
        .get(&copy_path)
        .ok_or_else(|| PortError::InvalidInput(format!("Missing mail copy: {copy_path}")))?;
      let effective_copy_bytes = if let Some(base_copy) = defaults.and_then(|d| d.get(&copy_path)) {
        myoxus_application::template_slot_override::merge_sparse_json_object(base_copy, copy_bytes, &copy_path)
          .map_err(PortError::InvalidInput)?
      } else {
        copy_bytes.clone()
      };
      let copy_str = std::str::from_utf8(&effective_copy_bytes)
        .map_err(|_| PortError::InvalidInput(format!("Invalid mail copy UTF-8: {copy_path}")))?;
      let schema: MailCopySchema = serde_json::from_str(copy_str)
        .map_err(|err| PortError::InvalidInput(format!("Invalid mail copy {copy_path}: {err}")))?;
      schema.validate(language)?;
      let localized_copy = serde_json::to_value(&schema)
        .map_err(|err| PortError::InvalidInput(format!("Serialize mail copy {copy_path}: {err}")))?;
      copy.insert(language.into(), localized_copy);
      for template in MailTemplate::ALL {
        let name = format!("{language}/{}.html", template.name());
        let tpl_bytes = files
          .get(&name)
          .ok_or_else(|| PortError::InvalidInput(format!("Missing mail template: {name}")))?;
        let tpl_str = std::str::from_utf8(tpl_bytes)
          .map_err(|_| PortError::InvalidInput(format!("Mail template is not valid UTF-8: {name}")))?;
        raw_templates.push((name, tpl_str));
      }
    }
    let mut tera = Tera::default();
    tera.add_raw_templates(raw_templates).map_err(catalog_error)?;
    let mut assets = Vec::with_capacity(MAIL_INLINE_ASSETS.len());
    for &(path, id, content_type) in MAIL_INLINE_ASSETS {
      let bytes = files
        .get(path)
        .filter(|b| !b.is_empty())
        .ok_or_else(|| PortError::InvalidInput(format!("Missing mail asset: {path}")))?;
      assets.push(InlineMailAsset {
        id,
        content_type,
        bytes: bytes.clone(),
      });
    }
    Ok(Self { tera, copy, assets })
  }

  /// Build deterministic sample [`TemplateMail`] data for `slot_path` addressed
  /// to `recipient` (for `_layout.html` or `<lang>/_copy.json`, selects a
  /// representative `verify-email` template in the requested or slot language).
  /// Shared by fail-safe smoke validation, Admin live previews, and test-mail
  /// delivery (`sendMailTemplateSlotTest`).
  pub fn sample_mail_for_slot(
    recipient: &str,
    slot_path: &str,
    locale_override: Option<&str>,
  ) -> PortResult<(&'static str, myoxus_application::ports::TemplateMail)> {
    let (slot_lang, template) = if slot_path == "_layout.html" {
      (Self::language(locale_override, "en"), MailTemplate::VerifyEmail)
    } else if let Some((lang, rest)) = slot_path.split_once('/') {
      let Some(&canonical_lang) = MAIL_LANGUAGES.iter().find(|&&l| l == lang) else {
        return Err(PortError::InvalidInput(format!(
          "Unknown mail template slot language: {slot_path}"
        )));
      };
      if rest == "_copy.json" {
        (canonical_lang, MailTemplate::VerifyEmail)
      } else {
        let stem = rest
          .strip_suffix(".html")
          .ok_or_else(|| PortError::InvalidInput(format!("Unknown mail template slot: {slot_path}")))?;
        let tpl = MailTemplate::ALL
          .iter()
          .copied()
          .find(|t| t.name() == stem)
          .ok_or_else(|| PortError::InvalidInput(format!("Unknown mail template slot: {slot_path}")))?;
        (canonical_lang, tpl)
      }
    } else {
      return Err(PortError::InvalidInput(format!(
        "Unknown mail template slot: {slot_path}"
      )));
    };
    let mut mail = myoxus_application::ports::TemplateMail::new(
      recipient,
      template,
      myoxus_application::ports::MailPresentation::default(),
      serde_json::json!({
        "actor": "Alex Rivera",
        "email": recipient,
        "workspace_name": "Product Engineering",
        "document_title": "Q4 Architecture Review",
        "row_title": "Release Checklist",
        "field_name": "Due Date",
        "role": "Admin",
        "summary": "Scheduled review and deployment readiness check.",
        "event_title": "Weekly Engineering Sync",
        "starts_at": "2026-10-12T09:00:00Z",
        "ends_at": "2026-10-12T10:00:00Z",
        "previous_starts_at": "2026-10-11T09:00:00Z",
        "scheduled_label": "2026-10-12T08:30:00Z",
        "location": "Conference Room B",
        "key_name": "mcp:production",
        "key_scopes": ["read:workspaces", "read:docs"],
        "created_at": "2026-10-12T08:00:00Z",
        "expires_at": "2026-11-12T08:00:00Z",
        "url": "https://myoxus.example/workspace/sample",
        "otp": "482910"
      }),
    );
    mail.presentation.locale = slot_lang.to_owned();
    Ok((slot_lang, mail))
  }

  /// Build deterministic sample mail data and render the template corresponding
  /// to `slot_path` (for `_layout.html` or `<lang>/_copy.json`, renders a
  /// representative `verify-email` template in the requested or slot language).
  /// Shared by fail-safe smoke validation and Admin live previews.
  pub fn render_sample_for_slot(&self, slot_path: &str, locale_override: Option<&str>) -> PortResult<RenderedMail> {
    let (slot_lang, mail) = Self::sample_mail_for_slot("preview@myoxus.example", slot_path, locale_override)?;
    super::render::render_mail(self, &mail, "https://myoxus.example", slot_lang)
  }

  /// Smoke-validate rendering for an edited mail slot so runtime Tera variable,
  /// filter, or block errors are caught before activation.
  pub fn smoke_validate_slot(&self, slot_path: &str) -> PortResult<()> {
    if slot_path == "_layout.html" {
      for tpl in MailTemplate::ALL {
        self.render_sample_for_slot(&format!("en/{}.html", tpl.name()), Some("en"))?;
      }
      for lang in MAIL_LANGUAGES {
        self.render_sample_for_slot(&format!("{lang}/verify-email.html"), Some(lang))?;
      }
      return Ok(());
    }
    if let Some((lang, "_copy.json")) = slot_path.split_once('/') {
      for tpl in MailTemplate::ALL {
        self.render_sample_for_slot(&format!("{lang}/{}.html", tpl.name()), Some(lang))?;
      }
      return Ok(());
    }
    self.render_sample_for_slot(slot_path, None)?;
    Ok(())
  }

  /// Load and validate the complete catalog once from disk.
  pub fn new(directory: &str) -> PortResult<Self> {
    fn missing_mail_error(relative: &str) -> PortError {
      let message = if relative == "_layout.html" {
        format!("Missing mail layout: {relative}")
      } else if relative.ends_with("/_copy.json") {
        format!("Missing mail copy: {relative}")
      } else if relative.starts_with("assets/") {
        format!("Missing mail asset: {relative}")
      } else {
        format!("Missing mail template: {relative}")
      };
      PortError::InvalidInput(message)
    }

    let root = fs::canonicalize(directory)
      .map_err(|error| PortError::InvalidInput(format!("Mail root {directory}: {error}")))?;
    // All captured dependencies, including operator file links, must stay inside
    // this catalog. Resolve before reading so an external mount cannot leak bytes.
    let resolve = |relative: &str| -> PortResult<std::path::PathBuf> {
      let path = root.join(relative);
      let resolved = match fs::canonicalize(&path) {
        Ok(resolved) => resolved,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
          return match fs::symlink_metadata(&path) {
            Err(meta_err) if meta_err.kind() == std::io::ErrorKind::NotFound => Err(missing_mail_error(relative)),
            _ => Err(PortError::InvalidInput(format!(
              "Mail file {}: {error}",
              path.display()
            ))),
          };
        }
        Err(error) => {
          return Err(PortError::InvalidInput(format!(
            "Mail file {}: {error}",
            path.display()
          )));
        }
      };
      if !resolved.starts_with(&root) {
        return Err(PortError::InvalidInput(format!(
          "Mail file escapes mail root: {}",
          path.display()
        )));
      }
      if !resolved.is_file() {
        return Err(missing_mail_error(relative));
      }
      Ok(resolved)
    };
    let mut files = BTreeMap::new();
    for relative in required_mail_catalog_files() {
      let resolved = resolve(&relative)?;
      let bytes = fs::read(&resolved).map_err(|_| missing_mail_error(&relative))?;
      files.insert(relative, bytes);
    }
    Self::from_files(&files)
  }

  pub fn language(locale: Option<&str>, default_locale: &str) -> &'static str {
    fn supported(value: &str) -> Option<&'static str> {
      let base = value.trim().split(['-', '_']).next().unwrap_or_default();
      MAIL_LANGUAGES
        .into_iter()
        .find(|language| base.eq_ignore_ascii_case(language))
    }
    locale
      .and_then(supported)
      .or_else(|| supported(default_locale))
      .unwrap_or("en")
  }

  /// The HTML title is the subject's authoring source; the text alternative is
  /// projected from visible semantic elements of the same rendered document.
  pub fn render(&self, template: MailTemplate, language: &str, data: &Value) -> PortResult<RenderedMail> {
    let name = format!("{language}/{}.html", template.name());
    if !data.is_object() {
      return Err(PortError::InvalidInput("Mail context must be an object".into()));
    }
    let mut context =
      Context::from_serialize(data).map_err(|_| PortError::InvalidInput("Mail context must be an object".into()))?;
    context.insert("locale", language);
    context.insert(
      "copy",
      self
        .copy
        .get(language)
        .ok_or_else(|| PortError::InvalidInput("Unsupported mail language".into()))?,
    );
    // Document review templates intentionally handle empty `actor` / `document_title`
    // via explicit `{% if %}` / `{% else %}` branches (e.g. system-triggered expiry
    // or redacted deleted-document notices) instead of synthetic fallback strings.
    let preserve_optional_review_fields = matches!(
      template,
      MailTemplate::DocumentReviewRequested
        | MailTemplate::DocumentReviewReminder
        | MailTemplate::DocumentReviewApproved
        | MailTemplate::DocumentReviewChangesRequested
        | MailTemplate::DocumentReviewAttentionRequired
    );
    if !preserve_optional_review_fields && data["actor"].as_str().is_none_or(|value| value.trim().is_empty()) {
      context.insert("actor", &self.copy[language]["actorFallback"]);
    }
    for (field, copy_key) in [
      ("event_title", "eventFallback"),
      ("document_title", "documentFallback"),
      ("workspace_name", "workspaceFallback"),
      ("row_title", "rowFallback"),
      ("key_name", "keyFallback"),
    ] {
      if preserve_optional_review_fields && field == "document_title" {
        continue;
      }
      if data[field].as_str().is_none_or(|value| value.trim().is_empty()) {
        context.insert(field, &self.copy[language][copy_key]);
      }
    }
    let html = self
      .tera
      .render(&name, &context)
      .map_err(|_| PortError::InvalidInput(format!("Mail template could not be rendered: {name}")))?;
    let document = Html::parse_document(&html);
    let subject = document
      .select(&Selector::parse("title").expect("constant title selector"))
      .next()
      .map(|element| {
        element
          .text()
          .collect::<String>()
          .split_whitespace()
          .collect::<Vec<_>>()
          .join(" ")
      })
      .filter(|subject| !subject.is_empty() && !subject.chars().any(char::is_control))
      .ok_or_else(|| PortError::InvalidInput(format!("Mail template needs a single-line title: {name}")))?;
    let text = document
      .select(
        &Selector::parse("h1, p, [data-mail-details], [data-mail-action], [data-mail-link]")
          .expect("constant mail text selector"),
      )
      .filter(|element| {
        !element
          .ancestors()
          .filter_map(scraper::ElementRef::wrap)
          .any(|parent| parent.value().attr("data-mail-details").is_some())
      })
      .map(|element| {
        element
          .text()
          .collect::<Vec<_>>()
          .join(" ")
          .split_whitespace()
          .collect::<Vec<_>>()
          .join(" ")
      })
      .filter(|text| !text.is_empty())
      .collect::<Vec<_>>()
      .join("\n\n");
    Ok(RenderedMail { subject, html, text })
  }

  pub fn role_name(&self, language: &str, role: &str) -> String {
    self
      .copy
      .get(language)
      .and_then(|copy| copy["roles"][role].as_str())
      .unwrap_or(role)
      .to_string()
  }
}
