// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;
use myoxus_application::ports::MailTemplate;
use serde_json::json;

fn shipped_mail_catalog() -> myoxus_application::feature_bundle::CapturedMailCatalog {
  let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates");
  let bundle = crate::feature_bundles::capture_feature_source(&root, "features/mail-templates/manifest.yaml")
    .expect("capture shipped mail-templates bundle");
  bundle.mail_catalogs["mail.catalog"].clone()
}

fn sender() -> SmtpMailAdapter {
  SmtpMailAdapter::with_renderer(
    MailConfig {
      smtp_host: "127.0.0.1".into(),
      smtp_port: 1025,
      smtp_name: None,
      smtp_user: None,
      smtp_pass: None,
      smtp_transport: SmtpTransportMode::Plain,
      smtp_verify_certificate: true,
      fallback_smtp: None,
      fallback_domains: vec![],
      from_email: "Myoxus <noreply@example.test>".into(),
    },
    None,
    shipped_test_mail_renderer(),
  )
}

#[tokio::test]
async fn complete_catalog_renders_escaped_html_text_and_mime_in_five_languages() {
  let sender = sender();
  for language in MAIL_LANGUAGES {
    for template in MailTemplate::ALL {
      let mut mail = TemplateMail::new(
        "reader@example.test",
        template,
        myoxus_application::ports::MailPresentation::default(),
        json!({
          "actor":"Alice <script>alert(1)</script>","workspace_name":"Research & Development",
          "document_title":"Design <script>alert(2)</script>","row_title":"Release <Beta>",
          "field_name":"Owner","role":"Admin","summary":"Maintenance <script>alert(3)</script>",
          "event_title":"Review <script>alert(4)</script>","starts_at":"2026-10-12T09:00:00Z",
          "ends_at":"2026-10-12T10:00:00Z","previous_starts_at":"2026-10-11T09:00:00Z",
          "scheduled_label":"2026-10-12T08:30:00Z","key_name":"mcp:prod <script>alert(5)</script>",
          "key_scopes":["read:workspaces","write:docs","<script>alert(6)</script>"],
          "created_at":"2026-10-12T08:00:00Z","expires_at":"2026-11-12T08:00:00Z",
          "url":"https://myoxus.example.test/action?a=1&b=2","otp":"123456"
        }),
      );
      mail.presentation.locale = format!("{language}-TEST");
      let rendered = sender.render_mail(&mail).await.expect("every catalog entry renders");
      assert!(!rendered.subject.is_empty(), "{language}/{}", template.name());
      assert!(!rendered.text.is_empty());
      assert!(rendered.html.contains(&format!("lang=\"{language}\"")));
      assert!(rendered.html.contains("Inter"));
      assert!(!rendered.html.contains("<script>"), "untrusted input escaped");
      assert!(!rendered.text.contains("<html"), "plain alternative is readable");
      assert!(rendered.text.contains("https://myoxus.example.test/action?a=1&b=2"));
      let mime = String::from_utf8(sender.message(&mail).await.expect("MIME").formatted()).expect("UTF8 MIME");
      for part in [
        "multipart/related",
        "multipart/alternative",
        "text/plain",
        "text/html",
        "Content-ID: <myoxus-mark>",
      ] {
        assert!(mime.contains(part), "{language}/{} missing {part}", template.name());
      }
    }
  }
}

#[tokio::test]
async fn upgraded_catalog_tolerates_sparse_copy_json_without_mcp_key_fields() {
  let base = shipped_mail_catalog();
  let mut overridden_files = base.files.clone();
  for language in MAIL_LANGUAGES {
    let key = format!("{language}/_copy.json");
    let mut copy: serde_json::Value = serde_json::from_slice(&base.files[&key]).expect("parse base copy");
    let obj = copy.as_object_mut().expect("copy object");
    obj.remove("keyFallback");
    obj.remove("noExpiration");
    overridden_files.insert(key, serde_json::to_vec(&copy).unwrap());
  }

  // Strict from_files without release defaults rejects missing required keys.
  assert!(MailTemplateRenderer::from_files(&overridden_files).is_err());

  // Sparse merge against the release base catalog inherits new release keys automatically.
  let renderer = Arc::new(
    MailTemplateRenderer::from_files_with_defaults(&overridden_files, Some(&base.files)).expect("sparse merge"),
  );
  let adapter = SmtpMailAdapter::with_renderer(
    MailConfig {
      smtp_host: "127.0.0.1".into(),
      smtp_port: 1025,
      smtp_name: None,
      smtp_user: None,
      smtp_pass: None,
      smtp_transport: SmtpTransportMode::Plain,
      smtp_verify_certificate: true,
      fallback_smtp: None,
      fallback_domains: vec![],
      from_email: "Myoxus <noreply@example.test>".into(),
    },
    None,
    renderer,
  );
  let mut mail = TemplateMail::new(
    "owner@example.test",
    MailTemplate::McpApiKeyCreated,
    myoxus_application::ports::MailPresentation::default(),
    json!({ "key_name": "", "key_scopes": ["read:docs"], "created_at": "2026-11-27T14:15:00Z", "expires_at": "" }),
  );
  mail.presentation.locale = "de-DE".into();
  let rendered = adapter
    .render_mail(&mail)
    .await
    .expect("sparse copy renders with release defaults");
  assert!(rendered.subject.contains("MCP-API-Key"));
  assert!(rendered.text.contains("Kein Ablaufdatum"));
}
