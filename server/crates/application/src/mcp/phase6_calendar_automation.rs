// SPDX-License-Identifier: AGPL-3.0-or-later
//! Application port, DTO contracts, and credential redaction helpers for
//! Phase 6 MCP Calendar & Workspace Automation completeness (`MCP-FC-21`).
//!
//! `myoxus-mcp` consumes [`McpPhase6CalendarAutomationServices`] exclusively as
//! an application port, keeping `myoxus-mcp` completely free of SQLx and
//! infrastructure dependencies (such as iCalendar parsing/serialization and
//! direct automation repository lookups).

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use myoxus_domain::database::DatabaseCellValueData;
use myoxus_domain::entities::{CalendarAccount, CalendarSubscription};
use myoxus_domain::workspace_automation::{
  WorkspaceAutomation, WorkspaceAutomationActionConfig, WorkspaceAutomationActionDefinition,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

/// Maximum raw iCalendar payload accepted by `calendar_ics_import` (5 MiB),
/// matching `importWorkspaceCalendarIcs` in GraphQL.
pub const MAX_CALENDAR_ICS_IMPORT_BYTES: usize = 5 * 1024 * 1024;

/// Maximum number of VEVENTs admitted in a single `calendar_ics_import` call.
pub const MAX_CALENDAR_ICS_IMPORT_EVENTS: usize = 500;

/// Canonical placeholder substituted for redacted secrets and credentials.
pub const REDACTED_MARKER: &str = "[REDACTED]";

/// Typed application error returned by [`McpPhase6CalendarAutomationServices`].
#[derive(Debug, Error)]
pub enum McpPhase6CalAutoError {
  #[error("{0}")]
  InvalidInput(String),
  #[error("{0}")]
  Forbidden(String),
  #[error("{0}")]
  NotFound(String),
  #[error("{0}")]
  Conflict(String),
  #[error("{0}")]
  TooLarge(String),
  #[error("{0}")]
  Unavailable(String),
  #[error("{0}")]
  Internal(String),
}

pub type McpPhase6CalAutoResult<T> = Result<T, McpPhase6CalAutoError>;

// ─── Calendar DTOs ───────────────────────────────────────────────────────────

/// Metadata-only projection of one linked calendar subscription.
///
/// Deliberately excludes provider `sync_token`, `webhook_channel`, and
/// `webhook_channel_json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarAccountSubscriptionMetadata {
  pub id: Uuid,
  pub external_calendar_id: String,
  pub enabled: bool,
  pub last_sync_at: DateTime<Utc>,
}

/// Metadata-only projection of a caller's linked calendar account.
///
/// Deliberately excludes `access_token_ciphertext`, `refresh_token_ciphertext`,
/// raw provider `config` JSON, passwords, auth headers, and raw `lastError`
/// diagnostic strings that could contain provider URLs or credentials.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarAccountMetadata {
  pub id: Uuid,
  pub provider: String,
  pub provider_account_id: String,
  pub display_name: Option<String>,
  pub email: Option<String>,
  pub status: String,
  pub enabled: bool,
  pub has_error: bool,
  pub refresh_interval_minutes: i32,
  pub expires_at: Option<DateTime<Utc>>,
  pub last_sync_at: Option<DateTime<Utc>>,
  pub calendars_count: usize,
  pub created_at: DateTime<Utc>,
  pub updated_at: DateTime<Utc>,
  pub calendars: Vec<CalendarAccountSubscriptionMetadata>,
}

/// Output of `calendar_ics_export`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarIcsExportOutput {
  pub workspace_id: Uuid,
  pub from: DateTime<Utc>,
  pub to: DateTime<Utc>,
  pub event_count: usize,
  pub byte_size: usize,
  pub ics: String,
}

/// Output of `calendar_ics_import`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarIcsImportOutput {
  pub workspace_id: Uuid,
  pub imported_count: usize,
  pub skipped_count: usize,
  pub imported_event_ids: Vec<Uuid>,
  pub errors: Vec<String>,
}

// ─── Workspace Automation DTOs ───────────────────────────────────────────────

/// Trigger configuration projection for `automation_get`, `automation_create`,
/// and `automation_disable`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceAutomationTriggerView {
  pub trigger_type: String,
  pub database_id: Uuid,
  pub field_id: Option<Uuid>,
  pub select_option_id: Option<String>,
}

/// Typed cell assignment inside a `CreateRow` automation action.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceAutomationCellView {
  pub field_id: Uuid,
  pub value: DatabaseCellValueData,
}

/// Strictly redacted action configuration projection.
///
/// - `CreateLinkedDocument` omits personal `source` configuration (matching
///   GraphQL shared-rule projection).
/// - `NotifyWebhook` NEVER returns the raw signing secret (`secret_ref`) or
///   embedded URL credentials/secret query parameters; it reports
///   `hasSecret: bool` and `secretRef: Some("[REDACTED]") | None`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum WorkspaceAutomationActionConfigView {
  CreateRow {
    database_id: Uuid,
    title_template: Option<String>,
    cells: Vec<WorkspaceAutomationCellView>,
  },
  UpdateCell {
    row_id: Uuid,
    field_id: Uuid,
    value: DatabaseCellValueData,
  },
  CreateLinkedDocument {
    title_template: String,
    relation_field_id: Option<Uuid>,
  },
  NotifyWebhook {
    url: String,
    has_secret: bool,
    secret_ref: Option<String>,
  },
}

/// One ordered action inside [`WorkspaceAutomationDetailOutput`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceAutomationActionView {
  pub position: i32,
  pub action_type: String,
  pub config: WorkspaceAutomationActionConfigView,
}

/// Full redacted automation projection returned by `automation_get`,
/// `automation_create`, and `automation_disable`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceAutomationDetailOutput {
  pub id: Uuid,
  pub workspace_id: Uuid,
  pub name: String,
  pub description: Option<String>,
  pub status: String,
  pub trigger: WorkspaceAutomationTriggerView,
  pub actions: Vec<WorkspaceAutomationActionView>,
  pub created_by: Option<Uuid>,
  pub updated_by: Option<Uuid>,
  pub created_at: DateTime<Utc>,
  pub updated_at: DateTime<Utc>,
}

// ─── Safe Projection & Redaction Helpers ─────────────────────────────────────

/// Project a domain [`CalendarAccount`] and its [`CalendarSubscription`]s into
/// strict metadata-only form without leaking tokens, credentials, sync cursors,
/// webhook channel IDs, or raw provider configuration blobs.
pub fn project_calendar_account_metadata(
  account: CalendarAccount,
  subscriptions: Vec<CalendarSubscription>,
) -> CalendarAccountMetadata {
  let provider = if account.provider.eq_ignore_ascii_case("google") {
    "google".to_string()
  } else {
    "caldav".to_string()
  };

  let refresh_interval_minutes = account
    .config
    .get("refreshIntervalMinutes")
    .and_then(|v| v.as_i64())
    .unwrap_or(15)
    .clamp(1, 24 * 60) as i32;

  let raw_status = account
    .config
    .get("status")
    .and_then(|v| v.as_str())
    .map(str::trim)
    .filter(|s| {
      !s.is_empty() && s.len() <= 64 && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
    })
    .unwrap_or("connected");
  let status = raw_status.to_string();

  let enabled = account
    .config
    .get("enabled")
    .and_then(|v| v.as_bool())
    .unwrap_or_else(|| !status.eq_ignore_ascii_case("disabled") && !status.eq_ignore_ascii_case("revoked"));

  let display_name = account
    .config
    .get("displayName")
    .and_then(|v| v.as_str())
    .map(|s| s.trim().chars().take(256).collect::<String>())
    .filter(|s| !s.is_empty());

  let email = account
    .config
    .get("email")
    .and_then(|v| v.as_str())
    .map(|s| s.trim().chars().take(256).collect::<String>())
    .filter(|s| !s.is_empty());

  let has_error = account
    .config
    .get("lastError")
    .and_then(|v| v.as_str())
    .is_some_and(|s| !s.trim().is_empty());

  let last_sync_at = subscriptions.iter().map(|s| s.updated_at).max();

  let calendars: Vec<CalendarAccountSubscriptionMetadata> = subscriptions
    .into_iter()
    .map(|sub| CalendarAccountSubscriptionMetadata {
      id: sub.id,
      external_calendar_id: sub.remote_calendar_id,
      enabled: true,
      last_sync_at: sub.updated_at,
    })
    .collect();

  CalendarAccountMetadata {
    id: account.id,
    provider,
    provider_account_id: account.remote_account_id,
    display_name,
    email,
    status,
    enabled,
    has_error,
    refresh_interval_minutes,
    expires_at: account.expires_at,
    last_sync_at,
    calendars_count: calendars.len(),
    created_at: account.created_at,
    updated_at: account.updated_at,
    calendars,
  }
}

/// Sensitive query-parameter name markers redacted from webhook URLs.
const SENSITIVE_QUERY_KEYS: &[&str] = &[
  "secret",
  "token",
  "key",
  "auth",
  "password",
  "passwd",
  "pwd",
  "credential",
  "cred",
  "sig",
  "signature",
  "bearer",
  "jwt",
  "session",
  "cookie",
];

fn is_sensitive_param_name(name: &str) -> bool {
  let lower = name.to_ascii_lowercase();
  SENSITIVE_QUERY_KEYS.iter().any(|marker| lower.contains(marker))
}

fn is_sensitive_param_value(value: &str) -> bool {
  let trimmed = value.trim_start();
  let lower = trimmed.to_ascii_lowercase();
  lower.starts_with("bearer ") || lower.starts_with("basic ")
}

/// Strip embedded userinfo credentials and redact sensitive query parameters
/// from a webhook URL so credential-bearing URLs are never disclosed by MCP.
pub fn sanitize_webhook_url(raw: &str) -> String {
  if let Ok(mut parsed) = url::Url::parse(raw) {
    let had_userinfo = !parsed.username().is_empty() || parsed.password().is_some();
    if had_userinfo {
      let _ = parsed.set_username("");
      let _ = parsed.set_password(None);
    }

    let pairs: Vec<(String, String)> = parsed
      .query_pairs()
      .map(|(k, v)| (k.into_owned(), v.into_owned()))
      .collect();
    if !pairs.is_empty() {
      let mut sanitized = Vec::with_capacity(pairs.len());
      let mut changed = false;
      for (k, v) in pairs {
        if is_sensitive_param_name(&k) || is_sensitive_param_value(&v) {
          sanitized.push((k, REDACTED_MARKER.to_string()));
          changed = true;
        } else {
          sanitized.push((k, v));
        }
      }
      if changed {
        let query = sanitized
          .into_iter()
          .map(|(k, v)| {
            if v == REDACTED_MARKER {
              format!("{}={}", urlencoding::encode(&k), REDACTED_MARKER)
            } else {
              format!("{}={}", urlencoding::encode(&k), urlencoding::encode(&v))
            }
          })
          .collect::<Vec<_>>()
          .join("&");
        parsed.set_query(Some(&query));
      }
    }
    return parsed.into();
  }

  // Fallback for malformed persisted URLs: strip anything before `@` in the
  // authority and replace any query string.
  let without_query = raw.split('?').next().unwrap_or(raw);
  let base = if let Some((scheme, rest)) = without_query.split_once("://") {
    if let Some((authority, path)) = rest.split_once('/') {
      let clean_authority = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
      format!("{scheme}://{clean_authority}/{path}")
    } else {
      let clean_authority = rest.rsplit_once('@').map_or(rest, |(_, host)| host);
      format!("{scheme}://{clean_authority}")
    }
  } else {
    without_query.to_string()
  };
  if raw.contains('?') {
    format!("{base}?{REDACTED_MARKER}")
  } else {
    base
  }
}

/// Project a domain [`WorkspaceAutomation`] into its strictly redacted MCP
/// detail view.
///
/// Guarantees:
/// - `personal_config` is never exposed.
/// - `CreateLinkedDocument.source` is never exposed.
/// - `NotifyWebhook.secret_ref` is NEVER returned in clear; replaced with
///   `hasSecret: true` + `secretRef: Some("[REDACTED]")` (or `hasSecret: false`
///   + `secretRef: None`).
/// - `NotifyWebhook.url` has embedded userinfo credentials and sensitive query
///   parameters scrubbed via [`sanitize_webhook_url`].
pub fn redact_automation_detail(automation: WorkspaceAutomation) -> WorkspaceAutomationDetailOutput {
  WorkspaceAutomationDetailOutput {
    id: automation.id,
    workspace_id: automation.workspace_id,
    name: automation.name,
    description: automation.description,
    status: automation.status.as_str().to_string(),
    trigger: WorkspaceAutomationTriggerView {
      trigger_type: automation.trigger.trigger_type.as_str().to_string(),
      database_id: automation.trigger.database_id,
      field_id: automation.trigger.field_id,
      select_option_id: automation.trigger.select_option_id,
    },
    actions: automation.actions.into_iter().map(redact_action_definition).collect(),
    created_by: automation.created_by,
    updated_by: automation.updated_by,
    created_at: automation.created_at,
    updated_at: automation.updated_at,
  }
}

fn redact_action_definition(action: WorkspaceAutomationActionDefinition) -> WorkspaceAutomationActionView {
  let action_type = action.config.action_type().as_str().to_string();
  let config = match action.config {
    WorkspaceAutomationActionConfig::CreateRow {
      database_id,
      title_template,
      cells,
    } => WorkspaceAutomationActionConfigView::CreateRow {
      database_id,
      title_template,
      cells: cells
        .into_iter()
        .map(|cell| WorkspaceAutomationCellView {
          field_id: cell.field_id,
          value: cell.value,
        })
        .collect(),
    },
    WorkspaceAutomationActionConfig::UpdateCell {
      row_id,
      field_id,
      value,
    } => WorkspaceAutomationActionConfigView::UpdateCell {
      row_id,
      field_id,
      value,
    },
    WorkspaceAutomationActionConfig::CreateLinkedDocument {
      title_template,
      relation_field_id,
      source: _,
    } => WorkspaceAutomationActionConfigView::CreateLinkedDocument {
      title_template,
      relation_field_id,
    },
    WorkspaceAutomationActionConfig::NotifyWebhook { url, secret_ref } => {
      let has_secret = secret_ref.as_deref().is_some_and(|s| !s.trim().is_empty());
      WorkspaceAutomationActionConfigView::NotifyWebhook {
        url: sanitize_webhook_url(&url),
        has_secret,
        secret_ref: has_secret.then(|| REDACTED_MARKER.to_string()),
      }
    }
  };
  WorkspaceAutomationActionView {
    position: action.position,
    action_type,
    config,
  }
}

// ─── Application Service Port ────────────────────────────────────────────────

/// Authoritative server capability port backing Phase 6 Calendar & Workspace
/// Automation MCP capabilities that rely on infrastructure adapters or
/// repository lookups (`calendar_ics_export`, `calendar_ics_import`,
/// `calendar_accounts_list`, `automation_get`, and pre-replay manager ACL
/// verification for `automation_disable`).
#[async_trait]
pub trait McpPhase6CalendarAutomationServices: Send + Sync {
  /// Export workspace calendar event sources within `[from, to)` as RFC 5545
  /// VCALENDAR text after verifying `WorkspaceAction::SettingsRead`.
  async fn calendar_ics_export(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
  ) -> McpPhase6CalAutoResult<CalendarIcsExportOutput>;

  /// Parse an RFC 5545 VCALENDAR body and import VEVENTs as workspace-native
  /// calendar events after verifying `WorkspaceAction::SettingsUpdate`.
  async fn calendar_ics_import(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    ics_body: &str,
  ) -> McpPhase6CalAutoResult<CalendarIcsImportOutput>;

  /// List strictly metadata-only summaries of the authenticated caller's own
  /// linked external calendar accounts (never exposing tokens or secrets).
  async fn calendar_accounts_list(&self, actor_id: Uuid) -> McpPhase6CalAutoResult<Vec<CalendarAccountMetadata>>;

  /// Fetch one Workspace Automation by ID after verifying `WorkspaceAction::Read`
  /// on its owning workspace (and optional `workspace_id` match), with webhook
  /// signing secrets, URL credentials, and personal source inputs strictly
  /// redacted.
  async fn automation_get(
    &self,
    actor_id: Uuid,
    workspace_id: Option<Uuid>,
    automation_id: Uuid,
  ) -> McpPhase6CalAutoResult<WorkspaceAutomationDetailOutput>;

  /// Re-verify live Workspace Manager ACL on an automation's owning workspace
  /// (and reject personal automations) before idempotency admission or replay.
  /// Returns the automation's authoritative workspace UUID.
  async fn automation_authorize_manage(
    &self,
    actor_id: Uuid,
    workspace_id: Option<Uuid>,
    automation_id: Uuid,
  ) -> McpPhase6CalAutoResult<Uuid>;
}

#[cfg(test)]
mod tests {
  use super::*;
  use myoxus_domain::entities::WebhookChannelInfo;
  use myoxus_domain::workspace_automation::{
    WorkspaceAutomationStatus, WorkspaceAutomationTrigger, WorkspaceAutomationTriggerType,
  };
  use serde_json::json;

  #[test]
  fn calendar_account_metadata_strips_all_secrets_and_provider_cursors() {
    let now = Utc::now();
    let account_id = Uuid::new_v4();
    let account = CalendarAccount {
      id: account_id,
      user_id: Uuid::new_v4(),
      provider: "caldav".to_string(),
      remote_account_id: "alice@example.test".to_string(),
      access_token_ciphertext: Some("ENC_ACCESS_SECRET_999".to_string()),
      refresh_token_ciphertext: Some("ENC_REFRESH_SECRET_888".to_string()),
      expires_at: Some(now),
      config: json!({
        "displayName": "Work CalDAV",
        "email": "alice@example.test",
        "status": "connected",
        "password": "SUPER_SECRET_PASSWORD",
        "authorization": "Basic dXNlcjpwYXNz",
        "lastError": "401 from https://alice:SUPER_SECRET_PASSWORD@dav.example.test",
        "refreshIntervalMinutes": 30
      }),
      share_free_busy: false,
      created_at: now,
      updated_at: now,
    };
    let sub = CalendarSubscription {
      id: Uuid::new_v4(),
      account_id,
      remote_calendar_id: "primary".to_string(),
      webhook_channel: Some("secret-channel-id".to_string()),
      webhook_channel_json: Some(WebhookChannelInfo {
        channel_id: "secret-chan".to_string(),
        resource_id: "secret-res".to_string(),
        expiry: now,
      }),
      sync_token: Some("opaque-sync-token-123".to_string()),
      updated_at: now,
    };

    let meta = project_calendar_account_metadata(account, vec![sub]);
    let serialized = serde_json::to_string(&meta).expect("serialize account metadata");
    for forbidden in [
      "ENC_ACCESS_SECRET_999",
      "ENC_REFRESH_SECRET_888",
      "SUPER_SECRET_PASSWORD",
      "dXNlcjpwYXNz",
      "secret-channel-id",
      "secret-chan",
      "secret-res",
      "opaque-sync-token-123",
    ] {
      assert!(!serialized.contains(forbidden), "leaked secret marker: {forbidden}");
    }
    assert_eq!(meta.provider, "caldav");
    assert_eq!(meta.display_name.as_deref(), Some("Work CalDAV"));
    assert_eq!(meta.status, "connected");
    assert!(meta.enabled);
    assert!(meta.has_error);
    assert_eq!(meta.calendars_count, 1);
  }

  #[test]
  fn automation_redaction_strips_webhook_signing_secrets_and_url_credentials() {
    let now = Utc::now();
    let automation = WorkspaceAutomation {
      id: Uuid::new_v4(),
      workspace_id: Uuid::new_v4(),
      name: "Notify ops".to_string(),
      description: Some("Redaction test".to_string()),
      status: WorkspaceAutomationStatus::Enabled,
      trigger: WorkspaceAutomationTrigger {
        trigger_type: WorkspaceAutomationTriggerType::RowCreated,
        database_id: Uuid::new_v4(),
        field_id: None,
        select_option_id: None,
      },
      actions: vec![WorkspaceAutomationActionDefinition {
        position: 0,
        config: WorkspaceAutomationActionConfig::NotifyWebhook {
          url: "https://svc:topsecretpass@hooks.example.test/v1?api_key=sk_live_999&mode=fast&token=tok_abc"
            .to_string(),
          secret_ref: Some("whsec_super_secret_signing_key".to_string()),
        },
      }],
      personal_config: None,
      execution_revision: 1,
      created_by: Some(Uuid::new_v4()),
      updated_by: Some(Uuid::new_v4()),
      created_at: now,
      updated_at: now,
    };

    let detail = redact_automation_detail(automation);
    let serialized = serde_json::to_string(&detail).expect("serialize redacted automation");
    for forbidden in [
      "whsec_super_secret_signing_key",
      "topsecretpass",
      "sk_live_999",
      "tok_abc",
    ] {
      assert!(!serialized.contains(forbidden), "leaked secret: {forbidden}");
    }
    match &detail.actions[0].config {
      WorkspaceAutomationActionConfigView::NotifyWebhook {
        url,
        has_secret,
        secret_ref,
      } => {
        assert!(*has_secret);
        assert_eq!(secret_ref.as_deref(), Some(REDACTED_MARKER));
        assert!(url.contains("hooks.example.test/v1"));
        assert!(url.contains("mode=fast"));
        assert!(url.contains("api_key=[REDACTED]"));
        assert!(url.contains("token=[REDACTED]"));
      }
      other => panic!("unexpected action config: {other:?}"),
    }
  }
}
