// SPDX-License-Identifier: AGPL-3.0-or-later

use myoxus_application::ports::{MailTemplate, PortError, PortResult};
use scraper::{Html, Selector};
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
  directory: String,
  tera: Tera,
  copy: HashMap<String, Value>,
  pub assets: Vec<InlineMailAsset>,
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
  /// Resolved catalog path captured together with the immutable template bytes.
  pub fn directory(&self) -> &str {
    &self.directory
  }
  /// Load and validate the complete catalog strictly from an in-memory file map
  /// keyed by `mail/`-relative paths (`_layout.html`, `<lang>/_copy.json`,
  /// `<lang>/<template>.html`, and [`MAIL_INLINE_ASSETS`]).
  pub fn from_files(files: &BTreeMap<String, Vec<u8>>) -> PortResult<Self> {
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
      let copy_str = std::str::from_utf8(copy_bytes)
        .map_err(|_| PortError::InvalidInput(format!("Invalid mail copy UTF-8: {copy_path}")))?;
      let mut localized_copy: Value = serde_json::from_str(copy_str)
        .map_err(|_| PortError::InvalidInput(format!("Invalid mail copy: {copy_path}")))?;
      for key in [
        "greeting",
        "fallbackLabel",
        "footer",
        "code",
        "actorFallback",
        "eventFallback",
        "documentFallback",
        "workspaceFallback",
        "rowFallback",
      ] {
        if localized_copy[key].as_str().is_none_or(|value| value.trim().is_empty()) {
          return Err(PortError::InvalidInput(format!(
            "Missing mail copy field: {language}/{key}"
          )));
        }
      }
      // Deployed template volumes preserve operator-editable _copy.json across
      // upgrades. Fill newly introduced optional keys with localized defaults so
      // existing installations upgrade without failing startup.
      if let Some(object) = localized_copy.as_object_mut() {
        let (default_key_fallback, default_no_expiration) = match language {
          "de" => ("MCP-API-Key", "Kein Ablaufdatum"),
          "fr" => ("Clé API MCP", "Aucune expiration"),
          "es" => ("Clave API de MCP", "Sin caducidad"),
          "it" => ("Chiave API MCP", "Nessuna scadenza"),
          _ => ("MCP API key", "No expiration"),
        };
        for (key, fallback) in [
          ("keyFallback", default_key_fallback),
          ("noExpiration", default_no_expiration),
        ] {
          if object
            .get(key)
            .and_then(Value::as_str)
            .is_none_or(|value| value.trim().is_empty())
          {
            object.insert(key.into(), Value::String(fallback.into()));
          }
        }
      }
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
    Ok(Self {
      directory: String::new(),
      tera,
      copy,
      assets,
    })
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
    let mut renderer = Self::from_files(&files)?;
    renderer.directory = directory.into();
    Ok(renderer)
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
