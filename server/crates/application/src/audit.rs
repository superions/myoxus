// SPDX-License-Identifier: AGPL-3.0-or-later
//! Non-blocking admin audit recorder facade.
//!
//! [`AuditRecorder`] wraps the [`AuditLogStore`] persistence port and provides
//! a fire-and-forget interface: recording failures are logged at `warn` level
//! but **never** propagated to callers.  An audit write must never block or
//! abort a successful admin mutation.
//!
//! ## Usage
//!
//! ```rust,ignore
//! let actor = AuditActor::user(admin_id, "admin@example.com");
//! state.audit_recorder
//!     .record(AuditEvent::mutation(
//!         "organization.unit.update", AuditCategory::Organization,
//!         Some(AuditTarget::entity("organization_unit", unit_id, "Engineering")),
//!         actor,
//!         Some(serde_json::json!({"maxMembers": 3})),
//!         Some(serde_json::json!({"maxMembers": 5})),
//!     ))
//!     .await;
//! ```

use std::sync::Arc;

use chrono::{DateTime, Utc};
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use tracing::{instrument, trace, warn};
use uuid::Uuid;

// Re-export domain types so callers only need to import `myoxus_application::audit`.
pub use myoxus_domain::audit::{
  AuditActor, AuditActorKind, AuditCategory, AuditCursor, AuditEntry, AuditError, AuditEvent, AuditFilter,
  AuditLogStore, AuditTarget,
};

/// Fire-and-forget facade for the admin audit log.
///
/// Wraps an [`Arc<dyn AuditLogStore>`] and provides two recording helpers:
/// - [`AuditRecorder::record`] — low-level, takes a fully constructed [`AuditEvent`].
/// - Typed shortcut constructors via [`AuditEvent`] from the domain crate.
///
/// All errors from the underlying store are consumed: only a `warn!` log is
/// emitted, and the caller receives no error signal.
#[derive(Clone)]
pub struct AuditRecorder {
  store: Arc<dyn AuditLogStore>,
}

impl AuditRecorder {
  pub fn new(store: Arc<dyn AuditLogStore>) -> Self {
    Self { store }
  }

  /// Record an audit event.
  ///
  /// Errors from the store are logged at `warn` and silently swallowed —
  /// an audit failure must never abort a successful admin mutation.
  #[instrument(skip(self), level = "trace")]
  pub async fn record(&self, event: AuditEvent) {
    trace!(
      event_key = %event.event_key,
      category = %event.category,
      "AuditRecorder::record"
    );
    if let Err(err) = self.store.record(event).await {
      warn!(error = %err, "audit record failed — event dropped");
    }
  }

  /// List audit entries (delegates to store — may propagate errors).
  pub async fn list(&self, filter: AuditFilter, skip: i64, take: i64) -> Result<Vec<AuditEntry>, AuditError> {
    self.store.list(filter, skip, take).await
  }

  /// List audit entries strictly after `after` in ascending `(created_at, id)` order.
  pub async fn list_cursor(
    &self,
    filter: AuditFilter,
    after: Option<AuditCursor>,
    limit: i64,
  ) -> Result<Vec<AuditEntry>, AuditError> {
    self.store.list_cursor(filter, after, limit).await
  }

  /// Count matching audit entries.
  pub async fn count(&self, filter: AuditFilter) -> Result<i64, AuditError> {
    self.store.count(filter).await
  }

  /// Read an existing entry without the best-effort error handling used for writes.
  pub async fn get_by_id(&self, id: Uuid) -> Result<Option<AuditEntry>, AuditError> {
    self.store.get_by_id(id).await
  }
}

/// Filter for the unified document-domain audit projection. Group keys are
/// stable application values; GraphQL enum mapping remains transport-owned.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DocumentAuditFilter {
  pub groups: Option<Vec<String>>,
  pub actor_user_id: Option<Uuid>,
  pub target_type: Option<String>,
  pub target_id: Option<String>,
  pub workspace_id: Option<Uuid>,
  pub doc_id: Option<Uuid>,
  pub event_key_prefix: Option<String>,
  pub from: Option<DateTime<Utc>>,
  pub to: Option<DateTime<Utc>>,
}

/// Transport-neutral row from the document governance, initial-sync and PDF
/// render audit sources.
#[derive(Debug, Clone, PartialEq)]
pub struct DocumentAuditEntry {
  pub id: String,
  pub source: String,
  pub group_key: String,
  pub event_key: String,
  pub source_category: String,
  pub target_type: Option<String>,
  pub target_id: Option<String>,
  pub target_label: Option<String>,
  pub old_value: Option<serde_json::Value>,
  pub new_value: Option<serde_json::Value>,
  pub actor_user_id: Option<Uuid>,
  pub actor_label: Option<String>,
  pub actor_kind: Option<String>,
  pub credential_type: Option<String>,
  pub credential_id: Option<String>,
  pub metadata: Option<serde_json::Value>,
  pub created_at: DateTime<Utc>,
  pub target_unit_id: Option<Uuid>,
  pub workspace_id: Option<String>,
  pub doc_id: Option<String>,
}

#[async_trait::async_trait]
pub trait DocumentAuditProjectionStore: Send + Sync {
  async fn list_document_audit(
    &self,
    filter: &DocumentAuditFilter,
    skip: i64,
    take: i64,
  ) -> Result<Vec<DocumentAuditEntry>, AuditError>;
  async fn count_document_audit(&self, filter: &DocumentAuditFilter) -> Result<i64, AuditError>;
}

#[derive(Debug, Default)]
pub struct UnavailableDocumentAuditProjectionStore;

#[async_trait::async_trait]
impl DocumentAuditProjectionStore for UnavailableDocumentAuditProjectionStore {
  async fn list_document_audit(
    &self,
    _filter: &DocumentAuditFilter,
    _skip: i64,
    _take: i64,
  ) -> Result<Vec<DocumentAuditEntry>, AuditError> {
    Err(AuditError::Storage(
      "document audit projection store is not configured".to_string(),
    ))
  }

  async fn count_document_audit(&self, _filter: &DocumentAuditFilter) -> Result<i64, AuditError> {
    Err(AuditError::Storage(
      "document audit projection store is not configured".to_string(),
    ))
  }
}

// ─── No-op stub for test environments ────────────────────────────────────────

/// A no-op `AuditLogStore` used in test builds where no DB is available.
#[derive(Debug)]
pub struct NoopAuditLogStore;

#[async_trait::async_trait]
impl AuditLogStore for NoopAuditLogStore {
  async fn record(&self, _event: AuditEvent) -> Result<(), AuditError> {
    Ok(())
  }
  async fn list(&self, _filter: AuditFilter, _skip: i64, _take: i64) -> Result<Vec<AuditEntry>, AuditError> {
    Ok(vec![])
  }
  async fn list_cursor(
    &self,
    _filter: AuditFilter,
    _after: Option<AuditCursor>,
    _limit: i64,
  ) -> Result<Vec<AuditEntry>, AuditError> {
    Ok(vec![])
  }
  async fn count(&self, _filter: AuditFilter) -> Result<i64, AuditError> {
    Ok(0)
  }
  async fn get_by_id(&self, _id: Uuid) -> Result<Option<AuditEntry>, AuditError> {
    Ok(None)
  }
}

impl AuditRecorder {
  /// Construct a no-op recorder (no persistence — for tests / builds without DB).
  pub fn noop() -> Self {
    Self::new(Arc::new(NoopAuditLogStore))
  }
}

// ─── Redaction, NDJSON export & SIEM delivery contracts ──────────────────────

/// Sentinel written in place of sensitive leaf values during audit export and
/// SIEM webhook delivery.
pub const AUDIT_REDACTED_VALUE: &str = "***REDACTED***";

/// Non-secret structural keys whose names contain tokens like `credential` or
/// `token` but carry only safe metadata/identifiers.
fn is_safe_structural_key(normalized_key: &str) -> bool {
  matches!(
    normalized_key,
    "credentialtype"
      | "credentialid"
      | "tokenprefix"
      | "tokencount"
      | "tokentype"
      | "hassecret"
      | "secretconfigured"
      | "haspassword"
      | "passwordchanged"
      | "keycount"
      | "keyprefix"
      | "keyid"
      | "authmethod"
      | "authmode"
  )
}

fn is_sensitive_audit_key(key: &str) -> bool {
  let normalized: String = key
    .chars()
    .filter(|c| c.is_ascii_alphanumeric())
    .map(|c| c.to_ascii_lowercase())
    .collect();
  if normalized.is_empty() || is_safe_structural_key(&normalized) {
    return false;
  }
  const SENSITIVE_SUBSTRINGS: &[&str] = &[
    "password",
    "passwd",
    "secret",
    "privatekey",
    "apikey",
    "accesstoken",
    "refreshtoken",
    "idtoken",
    "bearertoken",
    "sessiontoken",
    "plaintexttoken",
    "authtoken",
    "authorization",
    "cookie",
    "passphrase",
    "recoverycode",
    "totp",
    "credential",
    "clientsecret",
    "signingkey",
    "webhooksecret",
    "tokenhash",
    "passwordhash",
    "token",
  ];
  SENSITIVE_SUBSTRINGS.iter().any(|needle| normalized.contains(needle))
}

/// Recursively scrub sensitive leaves from any JSON payload before SIEM
/// emission or NDJSON export (`LRN-20260504-AR-AUDIT-DIFF-DEPENDENCY-GATE`).
pub fn scrub_audit_value(value: &serde_json::Value) -> serde_json::Value {
  match value {
    serde_json::Value::Object(map) => {
      let mut out = serde_json::Map::with_capacity(map.len());
      for (key, child) in map {
        if is_sensitive_audit_key(key) {
          out.insert(key.clone(), serde_json::Value::String(AUDIT_REDACTED_VALUE.to_string()));
        } else {
          out.insert(key.clone(), scrub_audit_value(child));
        }
      }
      serde_json::Value::Object(out)
    }
    serde_json::Value::Array(items) => serde_json::Value::Array(items.iter().map(scrub_audit_value).collect()),
    other => other.clone(),
  }
}

/// Redacted, canonical serialization contract shared by `myoxus-cli audit export`
/// and SIEM NDJSON webhook delivery.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AuditExportRecord {
  pub id: Uuid,
  pub created_at: DateTime<Utc>,
  pub event_key: String,
  pub category: String,
  pub actor_user_id: Option<Uuid>,
  pub actor_label: Option<String>,
  pub actor_kind: AuditActorKind,
  pub credential_type: Option<String>,
  pub credential_id: Option<String>,
  pub target_type: Option<String>,
  pub target_id: Option<String>,
  pub target_label: Option<String>,
  pub target_unit_id: Option<Uuid>,
  pub old_value: Option<serde_json::Value>,
  pub new_value: Option<serde_json::Value>,
  pub metadata: Option<serde_json::Value>,
}

impl From<&AuditEntry> for AuditExportRecord {
  fn from(entry: &AuditEntry) -> Self {
    Self {
      id: entry.id,
      created_at: entry.created_at,
      event_key: entry.event_key.clone(),
      category: entry.category.as_str().to_string(),
      actor_user_id: entry.actor_user_id,
      actor_label: entry.actor_label.clone(),
      actor_kind: entry.actor_kind,
      credential_type: entry.credential_type.clone(),
      credential_id: entry.credential_id.clone(),
      target_type: entry.target_type.clone(),
      target_id: entry.target_id.clone(),
      target_label: entry.target_label.clone(),
      target_unit_id: entry.target_unit_id,
      old_value: entry.old_value.as_ref().map(scrub_audit_value),
      new_value: entry.new_value.as_ref().map(scrub_audit_value),
      metadata: entry.metadata.as_ref().map(scrub_audit_value),
    }
  }
}

/// Live runtime configuration for the optional SIEM NDJSON webhook sink.
#[derive(Clone, PartialEq, Eq)]
pub struct AuditSiemConfig {
  pub enabled: bool,
  pub endpoint: String,
  pub secret: String,
  pub timeout_seconds: u64,
}

impl std::fmt::Debug for AuditSiemConfig {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("AuditSiemConfig")
      .field("enabled", &self.enabled)
      .field("endpoint", &self.endpoint)
      .field(
        "secret",
        &if self.secret.is_empty() {
          ""
        } else {
          AUDIT_REDACTED_VALUE
        },
      )
      .field("timeout_seconds", &self.timeout_seconds)
      .finish()
  }
}

/// Wire-ready, signed NDJSON batch prepared by application logic for the
/// infrastructure HTTP adapter.
#[derive(Clone)]
pub struct AuditSiemDeliveryRequest {
  pub url: String,
  pub body: Vec<u8>,
  pub delivery_id: String,
  pub timestamp: i64,
  pub signature_sha256: Option<String>,
  pub timeout_seconds: u64,
}

impl AuditSiemDeliveryRequest {
  /// Encode redacted `records` as NDJSON (`\n`-delimited) and compute the
  /// optional `X-Myoxus-Signature-256: sha256=<hex>` HMAC over
  /// `"{timestamp}.{body}"`.
  pub fn from_records(
    url: String,
    delivery_id: String,
    records: &[AuditExportRecord],
    secret: Option<&str>,
    timeout_seconds: u64,
  ) -> Result<Self, AuditSiemDeliveryError> {
    let mut body = Vec::new();
    for record in records {
      serde_json::to_writer(&mut body, record)
        .map_err(|_| AuditSiemDeliveryError::permanent(None, "SIEM NDJSON serialization failed"))?;
      body.push(b'\n');
    }
    let timestamp = Utc::now().timestamp();
    let signature_sha256 = secret
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .map(|secret_val| -> Result<String, AuditSiemDeliveryError> {
        let mut mac = Hmac::<Sha256>::new_from_slice(secret_val.as_bytes())
          .map_err(|_| AuditSiemDeliveryError::permanent(None, "SIEM HMAC signing failed"))?;
        mac.update(timestamp.to_string().as_bytes());
        mac.update(b".");
        mac.update(&body);
        Ok(format!("sha256={}", hex::encode(mac.finalize().into_bytes())))
      })
      .transpose()?;
    Ok(Self {
      url,
      body,
      delivery_id,
      timestamp,
      signature_sha256,
      timeout_seconds: timeout_seconds.max(1),
    })
  }
}

#[derive(Debug, Clone)]
pub struct AuditSiemDeliveryResponse {
  pub status: u16,
}

#[derive(Debug, Clone)]
pub struct AuditSiemDeliveryError {
  pub status: Option<u16>,
  pub retryable: bool,
  pub message: String,
}

impl AuditSiemDeliveryError {
  pub fn retryable(status: Option<u16>, message: impl Into<String>) -> Self {
    Self {
      status,
      retryable: true,
      message: message.into(),
    }
  }

  pub fn permanent(status: Option<u16>, message: impl Into<String>) -> Self {
    Self {
      status,
      retryable: false,
      message: message.into(),
    }
  }
}

impl std::fmt::Display for AuditSiemDeliveryError {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    match self.status {
      Some(status) => write!(f, "SIEM webhook returned HTTP {status}: {}", self.message),
      None => write!(f, "SIEM webhook delivery failed: {}", self.message),
    }
  }
}

impl std::error::Error for AuditSiemDeliveryError {}

/// Outbound HTTP delivery port for SIEM audit batches, mirroring
/// `WorkspaceAutomationWebhookPort` so `myoxus-worker` never owns domain HTTP clients.
#[async_trait::async_trait]
pub trait AuditSiemSinkPort: Send + Sync {
  async fn deliver(
    &self,
    request: AuditSiemDeliveryRequest,
  ) -> Result<AuditSiemDeliveryResponse, AuditSiemDeliveryError>;
}

#[cfg(test)]
mod tests {
  use super::*;
  use serde_json::json;

  #[test]
  fn scrub_audit_value_redacts_nested_secrets_and_preserves_safe_metadata() {
    let input = json!({
      "credential_type": "scim_token",
      "credential_id": "tok-123",
      "token_prefix": "scim_abc",
      "secret": "top-secret",
      "nested": {
        "apiKey": "sk-live-123",
        "webhook_secret": "whsec_999",
        "sp_private_key": "-----BEGIN PRIVATE KEY-----",
        "safe_label": "Okta",
        "items": [
          { "password": "pw", "name": "alice" }
        ]
      }
    });
    let scrubbed = scrub_audit_value(&input);
    assert_eq!(scrubbed["credential_type"], "scim_token");
    assert_eq!(scrubbed["credential_id"], "tok-123");
    assert_eq!(scrubbed["token_prefix"], "scim_abc");
    assert_eq!(scrubbed["secret"], AUDIT_REDACTED_VALUE);
    assert_eq!(scrubbed["nested"]["apiKey"], AUDIT_REDACTED_VALUE);
    assert_eq!(scrubbed["nested"]["webhook_secret"], AUDIT_REDACTED_VALUE);
    assert_eq!(scrubbed["nested"]["sp_private_key"], AUDIT_REDACTED_VALUE);
    assert_eq!(scrubbed["nested"]["safe_label"], "Okta");
    assert_eq!(scrubbed["nested"]["items"][0]["password"], AUDIT_REDACTED_VALUE);
    assert_eq!(scrubbed["nested"]["items"][0]["name"], "alice");
  }

  #[test]
  fn siem_delivery_request_produces_verifiable_hmac_sha256_ndjson() {
    let record = AuditExportRecord {
      id: Uuid::nil(),
      created_at: Utc::now(),
      event_key: "auth.sign_in".to_string(),
      category: "auth".to_string(),
      actor_user_id: None,
      actor_label: Some("alice@example.com".to_string()),
      actor_kind: AuditActorKind::User,
      credential_type: None,
      credential_id: None,
      target_type: Some("user".to_string()),
      target_id: Some("u-1".to_string()),
      target_label: None,
      target_unit_id: None,
      old_value: None,
      new_value: Some(json!({"ok": true})),
      metadata: None,
    };
    let req = AuditSiemDeliveryRequest::from_records(
      "https://siem.example.com/ingest".to_string(),
      "delivery-1".to_string(),
      &[record],
      Some("siem-shared-secret"),
      10,
    )
    .expect("build signed request");
    assert!(req.body.ends_with(b"\n"));
    let sig = req.signature_sha256.expect("signature present");
    assert!(sig.starts_with("sha256="));

    let mut mac = Hmac::<Sha256>::new_from_slice(b"siem-shared-secret").expect("hmac");
    mac.update(req.timestamp.to_string().as_bytes());
    mac.update(b".");
    mac.update(&req.body);
    assert_eq!(sig, format!("sha256={}", hex::encode(mac.finalize().into_bytes())));
  }
}
