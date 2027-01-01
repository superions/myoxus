// SPDX-License-Identifier: AGPL-3.0-or-later
//! Admin GraphQL surface for sparse Mail and Standard HTML template slot
//! overrides (`template_slot_overrides`, `UT10-04`).
//!
//! Every query and mutation enforces mandatory admin authorization directly
//! inside this module (never relying solely on parent `AdminRoot` wrappers) and
//! records durable `AuditCategory::Template` audit events for mutations without
//! dumping raw template bodies or secrets into audit metadata.

use std::io::Read;
use std::sync::Arc;

use async_graphql::{Context, Enum, ID, Result, SimpleObject, Upload};
use chrono::{DateTime, Utc};
use sha2::{Digest, Sha256};
use tracing::{info, instrument};

use myoxus_application::ports::MailPort;
use myoxus_domain::audit::{AuditCategory, AuditEvent, AuditTarget};
use myoxus_domain::template_slot_override::{TemplateSlotDiagnostic, TemplateSlotScope, TemplateSlotStatus};
use myoxus_infrastructure::mail::{MailTemplateRenderer, SmtpMailAdapter};
use myoxus_infrastructure::template_slot_override::{
  HtmlSlotPreviewResult, MAX_SLOT_IMPORT_ZIP_BYTES, MailSlotPreviewResult, OverlayHtmlCatalog, OverlayMailCatalog,
  TemplateSlotContentBundle, slot_group_and_locale,
};

use crate::graphql::admin::resolve_audit_actor;
use crate::graphql::ensure_admin_snapshot_fn;
use crate::state::ApiState;

// ─── GraphQL Types ───────────────────────────────────────────────────────────

/// Editable sparse-override template scope (`mail` or standard `html` pages).
#[derive(Enum, Copy, Clone, Eq, PartialEq, Debug)]
#[graphql(name = "TemplateSlotScope")]
pub enum TemplateSlotScopeGql {
  Mail,
  Html,
}

impl From<TemplateSlotScopeGql> for TemplateSlotScope {
  fn from(value: TemplateSlotScopeGql) -> Self {
    match value {
      TemplateSlotScopeGql::Mail => Self::Mail,
      TemplateSlotScopeGql::Html => Self::Html,
    }
  }
}

impl From<TemplateSlotScope> for TemplateSlotScopeGql {
  fn from(value: TemplateSlotScope) -> Self {
    match value {
      TemplateSlotScope::Mail => Self::Mail,
      TemplateSlotScope::Html => Self::Html,
    }
  }
}

/// Live overlay status of an individual editable template slot.
#[derive(Enum, Copy, Clone, Eq, PartialEq, Debug)]
#[graphql(name = "TemplateSlotStatus")]
pub enum TemplateSlotStatusGql {
  System,
  Overridden,
  Incompatible,
}

impl From<TemplateSlotStatus> for TemplateSlotStatusGql {
  fn from(value: TemplateSlotStatus) -> Self {
    match value {
      TemplateSlotStatus::System => Self::System,
      TemplateSlotStatus::Overridden => Self::Overridden,
      TemplateSlotStatus::Incompatible => Self::Incompatible,
    }
  }
}

/// Per-slot inventory diagnostic projected to `Admin → Vorlagen → {E-Mail, HTML}`.
#[derive(SimpleObject, Clone, Debug)]
#[graphql(name = "TemplateSlotDiagnostic")]
pub struct TemplateSlotDiagnosticType {
  pub scope: TemplateSlotScopeGql,
  pub slot_path: String,
  /// Logical group for UI filtering (`layout`, `copy`, `template`, `page`, `stylesheet`, `i18n`, `social_card`).
  pub group: String,
  /// Optional ISO-639-1 locale code (`en`, `de`, `fr`, `es`, `it`) for language-scoped slots.
  pub locale: Option<String>,
  pub status: TemplateSlotStatusGql,
  pub system_sha256: String,
  pub override_sha256: Option<String>,
  pub incompatibility_reason: Option<String>,
  pub updated_by: Option<ID>,
  pub updated_at: Option<DateTime<Utc>>,
}

impl From<TemplateSlotDiagnostic> for TemplateSlotDiagnosticType {
  fn from(diag: TemplateSlotDiagnostic) -> Self {
    let (group, locale) = slot_group_and_locale(diag.scope, &diag.slot_path);
    Self {
      scope: diag.scope.into(),
      slot_path: diag.slot_path,
      group: group.to_owned(),
      locale,
      status: diag.status.into(),
      system_sha256: diag.system_sha256,
      override_sha256: diag.override_sha256,
      incompatibility_reason: diag.incompatibility_reason,
      updated_by: diag.updated_by.map(|id| ID(id.to_string())),
      updated_at: diag.updated_at,
    }
  }
}

/// System, effective, and raw override UTF-8 contents for side-by-side editing.
#[derive(SimpleObject, Clone, Debug)]
#[graphql(name = "TemplateSlotContent")]
pub struct TemplateSlotContentType {
  pub scope: TemplateSlotScopeGql,
  pub slot_path: String,
  pub system_content: String,
  pub effective_content: String,
  pub override_content: Option<String>,
  pub status: TemplateSlotStatusGql,
  pub incompatibility_reason: Option<String>,
  pub updated_by: Option<ID>,
  pub updated_at: Option<DateTime<Utc>>,
}

impl From<TemplateSlotContentBundle> for TemplateSlotContentType {
  fn from(bundle: TemplateSlotContentBundle) -> Self {
    Self {
      scope: bundle.diagnostic.scope.into(),
      slot_path: bundle.diagnostic.slot_path,
      system_content: bundle.system_content,
      effective_content: bundle.effective_content,
      override_content: bundle.override_content,
      status: bundle.diagnostic.status.into(),
      incompatibility_reason: bundle.diagnostic.incompatibility_reason,
      updated_by: bundle.diagnostic.updated_by.map(|id| ID(id.to_string())),
      updated_at: bundle.diagnostic.updated_at,
    }
  }
}

/// Outcome of a transactional sparse ZIP import (`importTemplateSlotOverridesZip`).
#[derive(SimpleObject, Clone, Debug)]
#[graphql(name = "TemplateSlotZipImportResult")]
pub struct TemplateSlotZipImportResultType {
  pub imported_count: i32,
  pub skipped_unchanged_count: i32,
  pub deleted_count: i32,
  pub active_override_count: i32,
  pub diagnostics: Vec<TemplateSlotDiagnosticType>,
}

/// Deterministic live preview output for a Mail template slot.
#[derive(SimpleObject, Clone, Debug)]
#[graphql(name = "MailTemplateSlotPreview")]
pub struct MailTemplateSlotPreviewType {
  pub valid: bool,
  pub error: Option<String>,
  pub subject: Option<String>,
  pub html: Option<String>,
  pub text: Option<String>,
}

impl From<MailSlotPreviewResult> for MailTemplateSlotPreviewType {
  fn from(value: MailSlotPreviewResult) -> Self {
    Self {
      valid: value.valid,
      error: value.error,
      subject: value.subject,
      html: value.html,
      text: value.text,
    }
  }
}

/// Deterministic live preview output for a standard HTML template slot.
#[derive(SimpleObject, Clone, Debug)]
#[graphql(name = "HtmlTemplateSlotPreview")]
pub struct HtmlTemplateSlotPreviewType {
  pub valid: bool,
  pub error: Option<String>,
  pub html: Option<String>,
  pub content_type: Option<String>,
}

impl From<HtmlSlotPreviewResult> for HtmlTemplateSlotPreviewType {
  fn from(value: HtmlSlotPreviewResult) -> Self {
    Self {
      valid: value.valid,
      error: value.error,
      html: value.html,
      content_type: value.content_type,
    }
  }
}

// ─── Helpers ─────────────────────────────────────────────────────────────────

fn require_pool(state: &ApiState) -> Result<sqlx::PgPool> {
  state
    .metrics_pool()
    .ok_or_else(|| async_graphql::Error::new("database pool is not configured on this server"))
}

fn require_mail_overlay(state: &ApiState) -> Result<Arc<OverlayMailCatalog>> {
  state
    .mail_overlay_catalog()
    .ok_or_else(|| async_graphql::Error::new("mail template overlay catalog is not configured on this server"))
}

fn require_html_overlay(state: &ApiState) -> Result<Arc<OverlayHtmlCatalog>> {
  state
    .html_overlay_catalog()
    .ok_or_else(|| async_graphql::Error::new("HTML template overlay catalog is not configured on this server"))
}

fn audit_target(scope: TemplateSlotScope, slot_path: Option<&str>) -> AuditTarget {
  let target_id = match slot_path {
    Some(slot) => format!("{}:{slot}", scope.as_str()),
    None => scope.as_str().to_owned(),
  };
  AuditTarget {
    target_type: "template_slot_override".to_owned(),
    target_id: target_id.clone(),
    target_label: Some(target_id),
  }
}

// ─── Resolvers ───────────────────────────────────────────────────────────────

pub struct TemplateSlotOverridesRoot;

impl TemplateSlotOverridesRoot {
  #[instrument(skip(self, ctx))]
  pub async fn template_slot_overrides(
    &self,
    ctx: &Context<'_>,
    scope: TemplateSlotScopeGql,
  ) -> Result<Vec<TemplateSlotDiagnosticType>> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    let _snapshot = ensure_admin_snapshot_fn(ctx, state).await?;
    let diagnostics = match scope {
      TemplateSlotScopeGql::Mail => require_mail_overlay(state)?.diagnostics(),
      TemplateSlotScopeGql::Html => require_html_overlay(state)?.diagnostics(),
    };
    Ok(diagnostics.into_iter().map(Into::into).collect())
  }

  #[instrument(skip(self, ctx))]
  pub async fn template_slot_content(
    &self,
    ctx: &Context<'_>,
    scope: TemplateSlotScopeGql,
    slot_path: String,
  ) -> Result<TemplateSlotContentType> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    let _snapshot = ensure_admin_snapshot_fn(ctx, state).await?;
    let pool = require_pool(state)?;
    let bundle = match scope {
      TemplateSlotScopeGql::Mail => require_mail_overlay(state)?
        .slot_content(&pool, &slot_path)
        .await
        .map_err(async_graphql::Error::new)?,
      TemplateSlotScopeGql::Html => require_html_overlay(state)?
        .slot_content(&pool, &slot_path)
        .await
        .map_err(async_graphql::Error::new)?,
    };
    Ok(bundle.into())
  }

  #[instrument(skip(self, ctx, content))]
  pub async fn upsert_template_slot_override(
    &self,
    ctx: &Context<'_>,
    scope: TemplateSlotScopeGql,
    slot_path: String,
    content: String,
  ) -> Result<TemplateSlotDiagnosticType> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    let snapshot = ensure_admin_snapshot_fn(ctx, state).await?;
    let pool = require_pool(state)?;
    let domain_scope: TemplateSlotScope = scope.into();
    let content_sha256 = hex::encode(Sha256::digest(content.as_bytes()));
    let content_bytes = content.len();

    let (diagnostic, reset_to_default) = match scope {
      TemplateSlotScopeGql::Mail => require_mail_overlay(state)?
        .upsert_override(&pool, &slot_path, &content, Some(snapshot.user.id))
        .await
        .map_err(async_graphql::Error::new)?,
      TemplateSlotScopeGql::Html => require_html_overlay(state)?
        .upsert_override(&pool, &slot_path, &content, Some(snapshot.user.id))
        .await
        .map_err(async_graphql::Error::new)?,
    };

    let actor = resolve_audit_actor(ctx).await;
    let event_key = if reset_to_default {
      "template_slot_override.reset"
    } else {
      "template_slot_override.upsert"
    };
    state
      .audit_recorder()
      .record(AuditEvent::mutation(
        event_key,
        AuditCategory::Template,
        Some(audit_target(domain_scope, Some(&slot_path))),
        actor,
        None,
        Some(serde_json::json!({
          "scope": domain_scope.as_str(),
          "slotPath": slot_path,
          "sha256": content_sha256,
          "byteLength": content_bytes,
          "resetToSystemDefault": reset_to_default,
        })),
      ))
      .await;

    info!(
      scope = %domain_scope,
      slot_path = %slot_path,
      admin_id = %snapshot.user.id,
      reset_to_default,
      "template slot override updated"
    );
    Ok(diagnostic.into())
  }

  #[instrument(skip(self, ctx, file))]
  pub async fn import_template_slot_overrides_zip(
    &self,
    ctx: &Context<'_>,
    scope: TemplateSlotScopeGql,
    file: Upload,
  ) -> Result<TemplateSlotZipImportResultType> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    let snapshot = ensure_admin_snapshot_fn(ctx, state).await?;
    let pool = require_pool(state)?;
    let domain_scope: TemplateSlotScope = scope.into();

    let upload_value = file
      .value(ctx)
      .map_err(|err| async_graphql::Error::new(format!("invalid ZIP upload: {err}")))?;
    let content_file = upload_value.content;
    let zip_bytes = tokio::task::spawn_blocking(move || {
      let mut buf = Vec::new();
      content_file
        .take(MAX_SLOT_IMPORT_ZIP_BYTES as u64 + 1)
        .read_to_end(&mut buf)?;
      Ok::<Vec<u8>, std::io::Error>(buf)
    })
    .await
    .map_err(|err| async_graphql::Error::new(format!("ZIP upload read task failed: {err}")))?
    .map_err(|err| async_graphql::Error::new(format!("failed to read uploaded ZIP: {err}")))?;
    if zip_bytes.len() > MAX_SLOT_IMPORT_ZIP_BYTES {
      return Err(async_graphql::Error::new(format!(
        "slot override ZIP archive exceeds {MAX_SLOT_IMPORT_ZIP_BYTES} byte limit"
      )));
    }
    let archive_sha256 = hex::encode(Sha256::digest(&zip_bytes));

    let (summary, diagnostics) = match scope {
      TemplateSlotScopeGql::Mail => {
        let overlay = require_mail_overlay(state)?;
        let summary = overlay
          .import_overrides_zip(&pool, &zip_bytes, Some(snapshot.user.id))
          .await
          .map_err(async_graphql::Error::new)?;
        (summary, overlay.diagnostics())
      }
      TemplateSlotScopeGql::Html => {
        let overlay = require_html_overlay(state)?;
        let summary = overlay
          .import_overrides_zip(&pool, &zip_bytes, Some(snapshot.user.id))
          .await
          .map_err(async_graphql::Error::new)?;
        (summary, overlay.diagnostics())
      }
    };

    let actor = resolve_audit_actor(ctx).await;
    state
      .audit_recorder()
      .record(AuditEvent::mutation(
        "template_slot_override.import_zip",
        AuditCategory::Template,
        Some(audit_target(domain_scope, None)),
        actor,
        None,
        Some(serde_json::json!({
          "scope": domain_scope.as_str(),
          "archiveSha256": archive_sha256,
          "importedCount": summary.imported_count,
          "skippedUnchangedCount": summary.skipped_unchanged_count,
          "deletedCount": summary.deleted_count,
          "activeOverrideCount": summary.active_override_count,
          "importedSlots": summary.imported_slots,
          "deletedSlots": summary.deleted_slots,
        })),
      ))
      .await;

    info!(
      scope = %domain_scope,
      admin_id = %snapshot.user.id,
      imported = summary.imported_count,
      skipped = summary.skipped_unchanged_count,
      deleted = summary.deleted_count,
      "template slot overrides ZIP imported"
    );

    Ok(TemplateSlotZipImportResultType {
      imported_count: i32::try_from(summary.imported_count).unwrap_or(i32::MAX),
      skipped_unchanged_count: i32::try_from(summary.skipped_unchanged_count).unwrap_or(i32::MAX),
      deleted_count: i32::try_from(summary.deleted_count).unwrap_or(i32::MAX),
      active_override_count: i32::try_from(summary.active_override_count).unwrap_or(i32::MAX),
      diagnostics: diagnostics.into_iter().map(Into::into).collect(),
    })
  }

  #[instrument(skip(self, ctx))]
  pub async fn reset_template_slot_override(
    &self,
    ctx: &Context<'_>,
    scope: TemplateSlotScopeGql,
    slot_path: String,
  ) -> Result<TemplateSlotDiagnosticType> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    let snapshot = ensure_admin_snapshot_fn(ctx, state).await?;
    let pool = require_pool(state)?;
    let domain_scope: TemplateSlotScope = scope.into();

    let (diagnostic, removed) = match scope {
      TemplateSlotScopeGql::Mail => require_mail_overlay(state)?
        .reset_override(&pool, &slot_path)
        .await
        .map_err(async_graphql::Error::new)?,
      TemplateSlotScopeGql::Html => require_html_overlay(state)?
        .reset_override(&pool, &slot_path)
        .await
        .map_err(async_graphql::Error::new)?,
    };

    let actor = resolve_audit_actor(ctx).await;
    state
      .audit_recorder()
      .record(AuditEvent::mutation(
        "template_slot_override.reset",
        AuditCategory::Template,
        Some(audit_target(domain_scope, Some(&slot_path))),
        actor,
        None,
        Some(serde_json::json!({
          "scope": domain_scope.as_str(),
          "slotPath": slot_path,
          "removed": removed,
        })),
      ))
      .await;

    info!(
      scope = %domain_scope,
      slot_path = %slot_path,
      admin_id = %snapshot.user.id,
      removed,
      "template slot override reset"
    );
    Ok(diagnostic.into())
  }

  #[instrument(skip(self, ctx))]
  pub async fn reset_all_template_slot_overrides(&self, ctx: &Context<'_>, scope: TemplateSlotScopeGql) -> Result<i32> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    let snapshot = ensure_admin_snapshot_fn(ctx, state).await?;
    let pool = require_pool(state)?;
    let domain_scope: TemplateSlotScope = scope.into();

    let deleted = match scope {
      TemplateSlotScopeGql::Mail => require_mail_overlay(state)?
        .reset_all_overrides(&pool)
        .await
        .map_err(async_graphql::Error::new)?,
      TemplateSlotScopeGql::Html => require_html_overlay(state)?
        .reset_all_overrides(&pool)
        .await
        .map_err(async_graphql::Error::new)?,
    };

    let actor = resolve_audit_actor(ctx).await;
    state
      .audit_recorder()
      .record(AuditEvent::mutation(
        "template_slot_override.reset_all",
        AuditCategory::Template,
        Some(audit_target(domain_scope, None)),
        actor,
        None,
        Some(serde_json::json!({
          "scope": domain_scope.as_str(),
          "deletedCount": deleted,
        })),
      ))
      .await;

    info!(
      scope = %domain_scope,
      admin_id = %snapshot.user.id,
      deleted,
      "all template slot overrides reset"
    );
    Ok(i32::try_from(deleted).unwrap_or(i32::MAX))
  }

  #[instrument(skip(self, ctx, draft_content))]
  pub async fn preview_mail_template_slot(
    &self,
    ctx: &Context<'_>,
    slot_path: String,
    draft_content: Option<String>,
    locale: Option<String>,
  ) -> Result<MailTemplateSlotPreviewType> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    let _snapshot = ensure_admin_snapshot_fn(ctx, state).await?;
    let pool = require_pool(state)?;
    let overlay = require_mail_overlay(state)?;
    let preview = overlay
      .preview_slot(&pool, &slot_path, draft_content.as_deref(), locale.as_deref())
      .await;
    Ok(preview.into())
  }

  #[instrument(skip(self, ctx, draft_content))]
  pub async fn send_mail_template_slot_test(
    &self,
    ctx: &Context<'_>,
    slot_path: String,
    draft_content: Option<String>,
    locale: Option<String>,
  ) -> Result<bool> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    let snapshot = ensure_admin_snapshot_fn(ctx, state).await?;
    let pool = require_pool(state)?;
    let overlay = require_mail_overlay(state)?;

    let smtp_configured = state
      .config
      .mail
      .smtp_host
      .as_deref()
      .is_some_and(|host| !host.trim().is_empty());
    if !smtp_configured {
      return Err(async_graphql::Error::new(
        "SMTP is not configured on this server; configure mail.smtp_host to send test emails",
      ));
    }

    let renderer = overlay
      .build_candidate_renderer_for_slot(&pool, &slot_path, draft_content.as_deref())
      .await
      .map_err(async_graphql::Error::new)?;

    let effective_locale = match locale.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
      Some(l) => l.to_owned(),
      None => {
        let preferences = state
          .auth()
          .store
          .get_user_preferences(snapshot.user.id)
          .await
          .map_err(crate::graphql::utils::map_gql_error)?;
        preferences
          .values
          .resolve(&myoxus_application::auth::UserPreferenceDefaults {
            locale: state.config.i18n.default_locale.clone(),
            ..Default::default()
          })
          .locale
      }
    };

    let (slot_lang, sample_mail) =
      MailTemplateRenderer::sample_mail_for_slot(&snapshot.user.email, &slot_path, Some(&effective_locale))
        .map_err(|e| async_graphql::Error::new(e.to_string()))?;

    let effective = state.effective_config().await;
    let sender = SmtpMailAdapter::with_renderer(
      state.config.mail.clone().into_adapter_config(),
      state.config.additional_ca.clone(),
      renderer,
    )
    .with_rendering_config(effective.server_origin(), slot_lang.to_owned());

    sender
      .send_template(sample_mail)
      .await
      .map_err(|err| async_graphql::Error::new(err.to_string()))?;

    let actor = resolve_audit_actor(ctx).await;
    state
      .audit_recorder()
      .record(AuditEvent::mutation(
        "template_slot_override.send_test_mail",
        AuditCategory::Template,
        Some(audit_target(TemplateSlotScope::Mail, Some(&slot_path))),
        actor,
        None,
        Some(serde_json::json!({
          "scope": "mail",
          "slotPath": slot_path,
          "locale": slot_lang,
          "usedDraft": draft_content.is_some(),
        })),
      ))
      .await;

    info!(
      slot_path = %slot_path,
      locale = %slot_lang,
      admin_id = %snapshot.user.id,
      "sent mail template slot test email"
    );
    Ok(true)
  }

  #[instrument(skip(self, ctx, draft_content))]
  pub async fn preview_html_template_slot(
    &self,
    ctx: &Context<'_>,
    slot_path: String,
    draft_content: Option<String>,
    locale: Option<String>,
  ) -> Result<HtmlTemplateSlotPreviewType> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    let _snapshot = ensure_admin_snapshot_fn(ctx, state).await?;
    let pool = require_pool(state)?;
    let overlay = require_html_overlay(state)?;
    let preview = overlay
      .preview_slot(&pool, &slot_path, draft_content.as_deref(), locale.as_deref())
      .await;
    Ok(preview.into())
  }
}
