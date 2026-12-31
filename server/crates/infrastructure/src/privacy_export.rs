// SPDX-License-Identifier: AGPL-3.0-or-later
//! Focused read-only GDPR Art. 15 personal-data export collector.
//!
//! Consolidates one user's non-secret records across PostgreSQL tables while
//! strictly excluding password hashes, TOTP secrets, recovery-code hashes,
//! OAuth/calendar tokens, CSRF tokens, WebAuthn COSE public keys, and raw
//! avatar storage keys. Keeping multi-table SQL here avoids placing raw SQL in
//! `myoxus-cli` without inventing an over-abstracted service/trait hierarchy
//! for a CLI-only query.

use chrono::{DateTime, Utc};
use myoxus_application::audit::{AuditExportRecord, scrub_audit_value};
use myoxus_domain::audit::{AuditCursor, AuditFilter, AuditLogStore};
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::audit::PgAuditLogStore;

/// Error returned while assembling a user's GDPR Art. 15 export snapshot.
#[derive(Debug, thiserror::Error)]
pub enum PrivacyExportError {
  #[error("user not found")]
  NotFound,
  #[error("privacy export storage error: {0}")]
  Storage(String),
}

fn map_db(err: sqlx::Error) -> PrivacyExportError {
  PrivacyExportError::Storage(err.to_string())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrivacyProfileRecord {
  pub id: Uuid,
  pub email: String,
  pub name: Option<String>,
  pub status: String,
  pub is_admin: bool,
  pub email_verified_at: Option<DateTime<Utc>>,
  pub created_at: DateTime<Utc>,
  pub updated_at: DateTime<Utc>,
  pub has_password: bool,
  pub has_avatar: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrivacyPreferencesRecord {
  pub updated_at: DateTime<Utc>,
  pub values: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrivacySessionRecord {
  pub id: Uuid,
  pub user_agent: Option<String>,
  pub ip_address: Option<String>,
  pub created_at: DateTime<Utc>,
  pub expires_at: DateTime<Utc>,
  pub revoked_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrivacyConnectedAccountRecord {
  pub id: Uuid,
  pub provider: String,
  pub provider_account_id: String,
  pub provider_email: Option<String>,
  pub created_at: DateTime<Utc>,
  pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrivacyTotpMetadata {
  pub enabled: bool,
  pub enrolled_at: DateTime<Utc>,
  pub confirmed_at: Option<DateTime<Utc>>,
  pub last_used_at: Option<DateTime<Utc>>,
  pub updated_at: DateTime<Utc>,
  pub recovery_codes_remaining: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrivacyPasskeyMetadata {
  pub id: Uuid,
  pub label: String,
  pub sign_count: i64,
  pub transports: Vec<String>,
  pub created_at: DateTime<Utc>,
  pub last_used_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrivacyMfaAndPasskeys {
  pub totp: Option<PrivacyTotpMetadata>,
  pub passkeys: Vec<PrivacyPasskeyMetadata>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrivacyWorkspaceMembershipRecord {
  pub workspace_id: Uuid,
  pub workspace_name: Option<String>,
  pub role: String,
  pub status: String,
  pub is_owner: bool,
  pub joined_at: Option<DateTime<Utc>>,
  pub created_at: DateTime<Utc>,
  pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrivacyOrganizationUnitMembershipRecord {
  pub unit_id: Uuid,
  pub unit_name: String,
  pub unit_slug: String,
  pub role: String,
  pub source: String,
  pub created_at: DateTime<Utc>,
  pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrivacyMemberships {
  pub workspaces: Vec<PrivacyWorkspaceMembershipRecord>,
  pub organization_units: Vec<PrivacyOrganizationUnitMembershipRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrivacyNotificationRecord {
  pub id: Uuid,
  pub notification_type: String,
  pub notification_level: String,
  pub read_at: Option<DateTime<Utc>>,
  pub created_at: DateTime<Utc>,
  pub payload: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrivacyDocumentInventoryRecord {
  pub id: Uuid,
  pub workspace_id: Uuid,
  pub title: Option<String>,
  pub doc_kind: String,
  pub public_mode: Option<String>,
  pub created_by_subject: bool,
  pub updated_by_subject: bool,
  pub created_at: DateTime<Utc>,
  pub updated_at: DateTime<Utc>,
  pub deleted_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrivacyCommentInventoryRecord {
  pub id: Uuid,
  pub workspace_id: Uuid,
  pub doc_id: Uuid,
  pub resolved: bool,
  pub created_at: DateTime<Utc>,
  pub updated_at: DateTime<Utc>,
  pub deleted_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrivacyAuthoredContentInventory {
  pub documents: Vec<PrivacyDocumentInventoryRecord>,
  pub comments: Vec<PrivacyCommentInventoryRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrivacyCopilotSessionRecord {
  pub id: Uuid,
  pub workspace_id: Option<Uuid>,
  pub doc_id: Option<Uuid>,
  pub title: Option<String>,
  pub model: Option<String>,
  pub pinned: bool,
  pub created_at: DateTime<Utc>,
  pub updated_at: DateTime<Utc>,
  pub archived_at: Option<DateTime<Utc>>,
  pub deleted_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrivacyCalendarAccountRecord {
  pub id: Uuid,
  pub provider: String,
  pub remote_account_id: Option<String>,
  pub expires_at: Option<DateTime<Utc>>,
  pub created_at: DateTime<Utc>,
  pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrivacyTelemetryEventRecord {
  pub id: Uuid,
  pub event_id: String,
  pub event_name: String,
  pub category: String,
  pub client_id: Option<String>,
  pub session_id: Option<String>,
  pub schema_version: i16,
  pub params: serde_json::Value,
  pub user_properties: serde_json::Value,
  pub context: serde_json::Value,
  pub client_timestamp: DateTime<Utc>,
  pub received_at: DateTime<Utc>,
}

/// Complete, non-secret GDPR Art. 15 personal-data export for one user.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrivacyUserExport {
  pub profile: PrivacyProfileRecord,
  pub preferences: Option<PrivacyPreferencesRecord>,
  pub sessions: Vec<PrivacySessionRecord>,
  pub connected_accounts: Vec<PrivacyConnectedAccountRecord>,
  pub mfa_and_passkeys: PrivacyMfaAndPasskeys,
  pub memberships: PrivacyMemberships,
  pub notifications: Vec<PrivacyNotificationRecord>,
  pub authored_content: PrivacyAuthoredContentInventory,
  pub copilot_sessions: Vec<PrivacyCopilotSessionRecord>,
  pub calendar_accounts: Vec<PrivacyCalendarAccountRecord>,
  pub telemetry_events: Vec<PrivacyTelemetryEventRecord>,
  pub audit_references: Vec<AuditExportRecord>,
}

/// Resolve a user UUID by either canonical UUID or case-insensitive email
/// (including soft-deleted rows only if matched by UUID).
pub async fn resolve_privacy_subject_id(pool: &PgPool, id_or_email: &str) -> Result<Uuid, PrivacyExportError> {
  let trimmed = id_or_email.trim();
  if let Ok(uuid) = Uuid::parse_str(trimmed) {
    let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM users WHERE id = $1)")
      .bind(uuid)
      .fetch_one(pool)
      .await
      .map_err(map_db)?;
    return if exists {
      Ok(uuid)
    } else {
      Err(PrivacyExportError::NotFound)
    };
  }
  sqlx::query_scalar::<_, Uuid>("SELECT id FROM users WHERE lower(email) = lower($1) LIMIT 1")
    .bind(trimmed)
    .fetch_optional(pool)
    .await
    .map_err(map_db)?
    .ok_or(PrivacyExportError::NotFound)
}

/// Collect a complete non-secret GDPR Art. 15 export for `user_id`.
#[tracing::instrument(skip(pool), fields(user_id = %user_id))]
pub async fn collect_user_privacy_export(
  pool: &PgPool,
  user_id: Uuid,
) -> Result<PrivacyUserExport, PrivacyExportError> {
  // 1. Profile (strictly excluding password_hash & avatar_key).
  let profile_row = sqlx::query(
    r#"
    SELECT id, email, name, status, is_admin, email_verified_at, created_at, updated_at,
           (password_hash IS NOT NULL) AS has_password,
           (avatar_key IS NOT NULL AND avatar_key <> '') AS has_avatar
      FROM users
     WHERE id = $1
    "#,
  )
  .bind(user_id)
  .fetch_optional(pool)
  .await
  .map_err(map_db)?
  .ok_or(PrivacyExportError::NotFound)?;

  let profile = PrivacyProfileRecord {
    id: profile_row.try_get("id").map_err(map_db)?,
    email: profile_row.try_get("email").map_err(map_db)?,
    name: profile_row.try_get("name").map_err(map_db)?,
    status: profile_row.try_get("status").map_err(map_db)?,
    is_admin: profile_row.try_get("is_admin").map_err(map_db)?,
    email_verified_at: profile_row.try_get("email_verified_at").map_err(map_db)?,
    created_at: profile_row.try_get("created_at").map_err(map_db)?,
    updated_at: profile_row.try_get("updated_at").map_err(map_db)?,
    has_password: profile_row.try_get("has_password").map_err(map_db)?,
    has_avatar: profile_row.try_get("has_avatar").map_err(map_db)?,
  };

  // 2. Preferences.
  let preferences = sqlx::query("SELECT updated_at, values FROM user_preferences WHERE user_id = $1")
    .bind(user_id)
    .fetch_optional(pool)
    .await
    .map_err(map_db)?
    .map(|row| -> Result<PrivacyPreferencesRecord, PrivacyExportError> {
      let values: serde_json::Value = row.try_get("values").map_err(map_db)?;
      Ok(PrivacyPreferencesRecord {
        updated_at: row.try_get("updated_at").map_err(map_db)?,
        values: scrub_audit_value(&values),
      })
    })
    .transpose()?;

  // 3. Sessions (excluding csrf_token).
  let session_rows = sqlx::query(
    r#"
    SELECT id, user_agent, host(ip_address) AS ip_address, created_at, expires_at, revoked_at
      FROM sessions
     WHERE user_id = $1
     ORDER BY created_at ASC, id ASC
    "#,
  )
  .bind(user_id)
  .fetch_all(pool)
  .await
  .map_err(map_db)?;
  let sessions = session_rows
    .into_iter()
    .map(|row| -> Result<PrivacySessionRecord, PrivacyExportError> {
      Ok(PrivacySessionRecord {
        id: row.try_get("id").map_err(map_db)?,
        user_agent: row.try_get("user_agent").map_err(map_db)?,
        ip_address: row.try_get("ip_address").map_err(map_db)?,
        created_at: row.try_get("created_at").map_err(map_db)?,
        expires_at: row.try_get("expires_at").map_err(map_db)?,
        revoked_at: row.try_get("revoked_at").map_err(map_db)?,
      })
    })
    .collect::<Result<Vec<_>, _>>()?;

  // 4. Connected external accounts (excluding access_token & refresh_token).
  let connected_rows = sqlx::query(
    r#"
    SELECT id, provider, provider_account_id, provider_email, created_at, updated_at
      FROM connected_accounts
     WHERE user_id = $1
     ORDER BY created_at ASC, id ASC
    "#,
  )
  .bind(user_id)
  .fetch_all(pool)
  .await
  .map_err(map_db)?;
  let connected_accounts = connected_rows
    .into_iter()
    .map(|row| -> Result<PrivacyConnectedAccountRecord, PrivacyExportError> {
      Ok(PrivacyConnectedAccountRecord {
        id: row.try_get("id").map_err(map_db)?,
        provider: row.try_get("provider").map_err(map_db)?,
        provider_account_id: row.try_get("provider_account_id").map_err(map_db)?,
        provider_email: row.try_get("provider_email").map_err(map_db)?,
        created_at: row.try_get("created_at").map_err(map_db)?,
        updated_at: row.try_get("updated_at").map_err(map_db)?,
      })
    })
    .collect::<Result<Vec<_>, _>>()?;

  // 5. MFA & Passkeys non-secret metadata (excluding encrypted_secret, code_hash, public_key_cose, credential_id).
  let recovery_remaining: i64 =
    sqlx::query_scalar("SELECT count(*) FROM user_mfa_recovery_codes WHERE user_id = $1 AND used_at IS NULL")
      .bind(user_id)
      .fetch_one(pool)
      .await
      .map_err(map_db)?;
  let totp = sqlx::query(
    r#"
    SELECT enabled, enrolled_at, confirmed_at, last_used_at, updated_at
      FROM user_mfa_totp
     WHERE user_id = $1
    "#,
  )
  .bind(user_id)
  .fetch_optional(pool)
  .await
  .map_err(map_db)?
  .map(|row| -> Result<PrivacyTotpMetadata, PrivacyExportError> {
    Ok(PrivacyTotpMetadata {
      enabled: row.try_get("enabled").map_err(map_db)?,
      enrolled_at: row.try_get("enrolled_at").map_err(map_db)?,
      confirmed_at: row.try_get("confirmed_at").map_err(map_db)?,
      last_used_at: row.try_get("last_used_at").map_err(map_db)?,
      updated_at: row.try_get("updated_at").map_err(map_db)?,
      recovery_codes_remaining: recovery_remaining,
    })
  })
  .transpose()?;

  let passkey_rows = sqlx::query(
    r#"
    SELECT id, label, sign_count, transports, created_at, last_used_at
      FROM user_webauthn_credentials
     WHERE user_id = $1
     ORDER BY created_at ASC, id ASC
    "#,
  )
  .bind(user_id)
  .fetch_all(pool)
  .await
  .map_err(map_db)?;
  let passkeys = passkey_rows
    .into_iter()
    .map(|row| -> Result<PrivacyPasskeyMetadata, PrivacyExportError> {
      Ok(PrivacyPasskeyMetadata {
        id: row.try_get("id").map_err(map_db)?,
        label: row.try_get("label").map_err(map_db)?,
        sign_count: row.try_get("sign_count").map_err(map_db)?,
        transports: row
          .try_get::<Option<Vec<String>>, _>("transports")
          .map_err(map_db)?
          .unwrap_or_default(),
        created_at: row.try_get("created_at").map_err(map_db)?,
        last_used_at: row.try_get("last_used_at").map_err(map_db)?,
      })
    })
    .collect::<Result<Vec<_>, _>>()?;

  // 6. Workspace & Organization Unit memberships.
  let ws_rows = sqlx::query(
    r#"
    SELECT m.workspace_id,
           w.name AS workspace_name,
           m.role::text AS role,
           m.status::text AS status,
           (w.owner_user_id = $1) AS is_owner,
           m.joined_at,
           m.created_at,
           m.updated_at
      FROM workspace_memberships m
      JOIN workspaces w ON w.id = m.workspace_id
     WHERE m.user_id = $1
     ORDER BY m.created_at ASC, m.workspace_id ASC
    "#,
  )
  .bind(user_id)
  .fetch_all(pool)
  .await
  .map_err(map_db)?;
  let workspaces = ws_rows
    .into_iter()
    .map(|row| -> Result<PrivacyWorkspaceMembershipRecord, PrivacyExportError> {
      Ok(PrivacyWorkspaceMembershipRecord {
        workspace_id: row.try_get("workspace_id").map_err(map_db)?,
        workspace_name: row.try_get("workspace_name").map_err(map_db)?,
        role: row.try_get("role").map_err(map_db)?,
        status: row.try_get("status").map_err(map_db)?,
        is_owner: row.try_get("is_owner").map_err(map_db)?,
        joined_at: row.try_get("joined_at").map_err(map_db)?,
        created_at: row.try_get("created_at").map_err(map_db)?,
        updated_at: row.try_get("updated_at").map_err(map_db)?,
      })
    })
    .collect::<Result<Vec<_>, _>>()?;

  let ou_rows = sqlx::query(
    r#"
    SELECT m.unit_id,
           u.name AS unit_name,
           u.slug AS unit_slug,
           m.role::text AS role,
           m.source::text AS source,
           m.created_at,
           m.updated_at
      FROM organization_unit_member m
      JOIN organization_unit u ON u.id = m.unit_id
     WHERE m.user_id = $1
     ORDER BY m.created_at ASC, m.unit_id ASC
    "#,
  )
  .bind(user_id)
  .fetch_all(pool)
  .await
  .map_err(map_db)?;
  let organization_units = ou_rows
    .into_iter()
    .map(
      |row| -> Result<PrivacyOrganizationUnitMembershipRecord, PrivacyExportError> {
        Ok(PrivacyOrganizationUnitMembershipRecord {
          unit_id: row.try_get("unit_id").map_err(map_db)?,
          unit_name: row.try_get("unit_name").map_err(map_db)?,
          unit_slug: row.try_get("unit_slug").map_err(map_db)?,
          role: row.try_get("role").map_err(map_db)?,
          source: row.try_get("source").map_err(map_db)?,
          created_at: row.try_get("created_at").map_err(map_db)?,
          updated_at: row.try_get("updated_at").map_err(map_db)?,
        })
      },
    )
    .collect::<Result<Vec<_>, _>>()?;

  // 7. Notifications (payload scrubbed).
  let notif_rows = sqlx::query(
    r#"
    SELECT id, notification_type, notification_level, read_at, created_at, payload
      FROM notifications
     WHERE user_id = $1
     ORDER BY created_at ASC, id ASC
    "#,
  )
  .bind(user_id)
  .fetch_all(pool)
  .await
  .map_err(map_db)?;
  let notifications = notif_rows
    .into_iter()
    .map(|row| -> Result<PrivacyNotificationRecord, PrivacyExportError> {
      let payload: serde_json::Value = row.try_get("payload").map_err(map_db)?;
      Ok(PrivacyNotificationRecord {
        id: row.try_get("id").map_err(map_db)?,
        notification_type: row.try_get("notification_type").map_err(map_db)?,
        notification_level: row.try_get("notification_level").map_err(map_db)?,
        read_at: row.try_get("read_at").map_err(map_db)?,
        created_at: row.try_get("created_at").map_err(map_db)?,
        payload: scrub_audit_value(&payload),
      })
    })
    .collect::<Result<Vec<_>, _>>()?;

  // 8. Authored documents & comments inventory.
  let doc_rows = sqlx::query(
    r#"
    SELECT id, workspace_id, title, doc_kind::text AS doc_kind, public_mode::text AS public_mode,
           (created_by = $1) AS created_by_subject,
           (updated_by = $1) AS updated_by_subject,
           created_at, updated_at, deleted_at
      FROM docs
     WHERE created_by = $1 OR updated_by = $1
     ORDER BY created_at ASC, id ASC
    "#,
  )
  .bind(user_id)
  .fetch_all(pool)
  .await
  .map_err(map_db)?;
  let documents = doc_rows
    .into_iter()
    .map(|row| -> Result<PrivacyDocumentInventoryRecord, PrivacyExportError> {
      Ok(PrivacyDocumentInventoryRecord {
        id: row.try_get("id").map_err(map_db)?,
        workspace_id: row.try_get("workspace_id").map_err(map_db)?,
        title: row.try_get("title").map_err(map_db)?,
        doc_kind: row.try_get("doc_kind").map_err(map_db)?,
        public_mode: row.try_get("public_mode").map_err(map_db)?,
        created_by_subject: row.try_get("created_by_subject").map_err(map_db)?,
        updated_by_subject: row.try_get("updated_by_subject").map_err(map_db)?,
        created_at: row.try_get("created_at").map_err(map_db)?,
        updated_at: row.try_get("updated_at").map_err(map_db)?,
        deleted_at: row.try_get("deleted_at").map_err(map_db)?,
      })
    })
    .collect::<Result<Vec<_>, _>>()?;

  let comment_rows = sqlx::query(
    r#"
    SELECT id, workspace_id, doc_id, resolved, created_at, updated_at, deleted_at
      FROM comments
     -- External imported Word comments store author_id = NULL and are intentionally excluded.
     WHERE author_id = $1
     ORDER BY created_at ASC, id ASC
    "#,
  )
  .bind(user_id)
  .fetch_all(pool)
  .await
  .map_err(map_db)?;
  let comments = comment_rows
    .into_iter()
    .map(|row| -> Result<PrivacyCommentInventoryRecord, PrivacyExportError> {
      Ok(PrivacyCommentInventoryRecord {
        id: row.try_get("id").map_err(map_db)?,
        workspace_id: row.try_get("workspace_id").map_err(map_db)?,
        doc_id: row.try_get("doc_id").map_err(map_db)?,
        resolved: row.try_get("resolved").map_err(map_db)?,
        created_at: row.try_get("created_at").map_err(map_db)?,
        updated_at: row.try_get("updated_at").map_err(map_db)?,
        deleted_at: row.try_get("deleted_at").map_err(map_db)?,
      })
    })
    .collect::<Result<Vec<_>, _>>()?;

  // 9. Copilot sessions inventory.
  let copilot_rows = sqlx::query(
    r#"
    SELECT id, workspace_id, doc_id, title, model, pinned, created_at, updated_at, archived_at, deleted_at
      FROM copilot_sessions
     WHERE user_id = $1
     ORDER BY created_at ASC, id ASC
    "#,
  )
  .bind(user_id)
  .fetch_all(pool)
  .await
  .map_err(map_db)?;
  let copilot_sessions = copilot_rows
    .into_iter()
    .map(|row| -> Result<PrivacyCopilotSessionRecord, PrivacyExportError> {
      Ok(PrivacyCopilotSessionRecord {
        id: row.try_get("id").map_err(map_db)?,
        workspace_id: row.try_get("workspace_id").map_err(map_db)?,
        doc_id: row.try_get("doc_id").map_err(map_db)?,
        title: row.try_get("title").map_err(map_db)?,
        model: row.try_get("model").map_err(map_db)?,
        pinned: row.try_get("pinned").map_err(map_db)?,
        created_at: row.try_get("created_at").map_err(map_db)?,
        updated_at: row.try_get("updated_at").map_err(map_db)?,
        archived_at: row.try_get("archived_at").map_err(map_db)?,
        deleted_at: row.try_get("deleted_at").map_err(map_db)?,
      })
    })
    .collect::<Result<Vec<_>, _>>()?;

  // 10. Calendar accounts metadata (strictly excluding token ciphertexts and config).
  let calendar_rows = sqlx::query(
    r#"
    SELECT id, provider, remote_account_id, expires_at, created_at, updated_at
      FROM calendar_accounts
     WHERE user_id = $1
     ORDER BY created_at ASC, id ASC
    "#,
  )
  .bind(user_id)
  .fetch_all(pool)
  .await
  .map_err(map_db)?;
  let calendar_accounts = calendar_rows
    .into_iter()
    .map(|row| -> Result<PrivacyCalendarAccountRecord, PrivacyExportError> {
      Ok(PrivacyCalendarAccountRecord {
        id: row.try_get("id").map_err(map_db)?,
        provider: row.try_get("provider").map_err(map_db)?,
        remote_account_id: row.try_get("remote_account_id").map_err(map_db)?,
        expires_at: row.try_get("expires_at").map_err(map_db)?,
        created_at: row.try_get("created_at").map_err(map_db)?,
        updated_at: row.try_get("updated_at").map_err(map_db)?,
      })
    })
    .collect::<Result<Vec<_>, _>>()?;

  // 11. Raw telemetry events linked to this user (scrubbed).
  let telemetry_rows = sqlx::query(
    r#"
    SELECT id, event_id, event_name, category, client_id, session_id, schema_version,
           params, user_properties, context, client_timestamp, received_at
      FROM telemetry_events
     WHERE user_id = $1
     ORDER BY received_at ASC, id ASC
    "#,
  )
  .bind(user_id)
  .fetch_all(pool)
  .await
  .map_err(map_db)?;
  let telemetry_events = telemetry_rows
    .into_iter()
    .map(|row| -> Result<PrivacyTelemetryEventRecord, PrivacyExportError> {
      let params: serde_json::Value = row.try_get("params").map_err(map_db)?;
      let user_properties: serde_json::Value = row.try_get("user_properties").map_err(map_db)?;
      let context: serde_json::Value = row.try_get("context").map_err(map_db)?;
      Ok(PrivacyTelemetryEventRecord {
        id: row.try_get("id").map_err(map_db)?,
        event_id: row.try_get("event_id").map_err(map_db)?,
        event_name: row.try_get("event_name").map_err(map_db)?,
        category: row.try_get("category").map_err(map_db)?,
        client_id: row.try_get("client_id").map_err(map_db)?,
        session_id: row.try_get("session_id").map_err(map_db)?,
        schema_version: row.try_get("schema_version").map_err(map_db)?,
        params: scrub_audit_value(&params),
        user_properties: scrub_audit_value(&user_properties),
        context: scrub_audit_value(&context),
        client_timestamp: row.try_get("client_timestamp").map_err(map_db)?,
        received_at: row.try_get("received_at").map_err(map_db)?,
      })
    })
    .collect::<Result<Vec<_>, _>>()?;

  // 12. Scoped audit references (as actor OR as target_type='user'), redacted via AuditExportRecord.
  let audit_store = PgAuditLogStore::new(pool.clone());
  let mut audit_map = std::collections::BTreeMap::<(DateTime<Utc>, Uuid), AuditExportRecord>::new();
  for filter in [
    AuditFilter {
      actor_user_id: Some(user_id),
      ..Default::default()
    },
    AuditFilter {
      target_type: Some("user".to_string()),
      target_id: Some(user_id.to_string()),
      ..Default::default()
    },
  ] {
    let mut cursor: Option<AuditCursor> = None;
    loop {
      let page = audit_store
        .list_cursor(filter.clone(), cursor, 500)
        .await
        .map_err(|err| PrivacyExportError::Storage(err.to_string()))?;
      if page.is_empty() {
        break;
      }
      for entry in &page {
        audit_map.insert((entry.created_at, entry.id), AuditExportRecord::from(entry));
      }
      let last = page.last().expect("non-empty page");
      cursor = Some(AuditCursor {
        created_at: last.created_at,
        id: last.id,
      });
      if page.len() < 500 {
        break;
      }
    }
  }
  let audit_references = audit_map.into_values().collect();

  Ok(PrivacyUserExport {
    profile,
    preferences,
    sessions,
    connected_accounts,
    mfa_and_passkeys: PrivacyMfaAndPasskeys { totp, passkeys },
    memberships: PrivacyMemberships {
      workspaces,
      organization_units,
    },
    notifications,
    authored_content: PrivacyAuthoredContentInventory { documents, comments },
    copilot_sessions,
    calendar_accounts,
    telemetry_events,
    audit_references,
  })
}
