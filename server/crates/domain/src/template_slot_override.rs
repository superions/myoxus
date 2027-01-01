// SPDX-License-Identifier: AGPL-3.0-or-later
//! Pure domain types and repository port for sparse Mail and Standard HTML
//! template slot overrides (`template_slot_overrides`, `UT10-03`).
//!
//! Stock system templates are never seeded into PostgreSQL; rows exist only
//! for individual editable slots explicitly customized by an administrator.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::repositories::RepoResult;

/// Upper bound for a single UTF-8 template slot override (1 MiB).
pub const MAX_TEMPLATE_SLOT_OVERRIDE_BYTES: usize = 1024 * 1024;

/// Template family owning a sparse slot override.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TemplateSlotScope {
  Mail,
  Html,
}

impl TemplateSlotScope {
  pub fn as_str(self) -> &'static str {
    match self {
      Self::Mail => "mail",
      Self::Html => "html",
    }
  }
}

impl std::fmt::Display for TemplateSlotScope {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.write_str(self.as_str())
  }
}

impl std::str::FromStr for TemplateSlotScope {
  type Err = String;

  fn from_str(s: &str) -> Result<Self, Self::Err> {
    match s.trim().to_ascii_lowercase().as_str() {
      "mail" => Ok(Self::Mail),
      "html" => Ok(Self::Html),
      other => Err(format!("unsupported template slot scope: `{other}`")),
    }
  }
}

/// Effective runtime state of an editable template slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TemplateSlotStatus {
  /// Served directly from the shipped first-party Feature Bundle (0 DB rows).
  System,
  /// Valid sparse DB override is active over the release default.
  Overridden,
  /// A stored DB override failed validation/compilation (e.g. after a release
  /// upgrade); the release default is served automatically in fail-safe mode
  /// while the DB row stays inspectable/resettable in Admin UI.
  Incompatible,
}

impl TemplateSlotStatus {
  pub fn as_str(self) -> &'static str {
    match self {
      Self::System => "system",
      Self::Overridden => "overridden",
      Self::Incompatible => "incompatible",
    }
  }
}

impl std::fmt::Display for TemplateSlotStatus {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.write_str(self.as_str())
  }
}

/// Persisted sparse override row in `template_slot_overrides`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateSlotOverride {
  pub scope: TemplateSlotScope,
  pub slot_path: String,
  pub content_bytes: Vec<u8>,
  pub sha256: String,
  pub updated_by: Option<Uuid>,
  pub updated_at: DateTime<Utc>,
}

/// Write payload for upserting one sparse slot override.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateSlotOverrideUpsert {
  pub scope: TemplateSlotScope,
  pub slot_path: String,
  pub content_bytes: Vec<u8>,
  pub sha256: String,
  pub updated_by: Option<Uuid>,
}

/// Effective status projection of one editable template slot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TemplateSlotDiagnostic {
  pub scope: TemplateSlotScope,
  pub slot_path: String,
  pub status: TemplateSlotStatus,
  pub system_sha256: String,
  pub override_sha256: Option<String>,
  pub incompatibility_reason: Option<String>,
  pub updated_by: Option<Uuid>,
  pub updated_at: Option<DateTime<Utc>>,
}

/// Validate canonical relative slot path syntax (no leading slash, backslashes,
/// NUL, traversal segments, or control/non-ASCII characters).
pub fn is_canonical_slot_path(path: &str) -> bool {
  !path.is_empty()
    && path.len() <= 256
    && !path.starts_with('/')
    && !path.ends_with('/')
    && !path.contains('\\')
    && path.split('/').all(|seg| !seg.is_empty() && seg != "." && seg != "..")
    && path
      .bytes()
      .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'_' | b'-'))
}

/// Persistence contract for `template_slot_overrides`.
#[async_trait]
pub trait TemplateSlotOverrideRepository: Send + Sync {
  /// List all persisted sparse override rows for `scope`, ordered by `slot_path`.
  async fn list_by_scope(&self, scope: TemplateSlotScope) -> RepoResult<Vec<TemplateSlotOverride>>;

  /// Fetch a single sparse override row by `(scope, slot_path)`.
  async fn get(&self, scope: TemplateSlotScope, slot_path: &str) -> RepoResult<Option<TemplateSlotOverride>>;

  /// Insert or replace a single sparse override row.
  async fn upsert(&self, entry: &TemplateSlotOverrideUpsert) -> RepoResult<TemplateSlotOverride>;

  /// Atomically upsert `entries` and delete `deletes` within one transaction
  /// for `scope` (used by sparse ZIP import so byte-identical files clear
  /// obsolete overrides and invalid imports roll back completely).
  async fn apply_batch(
    &self,
    scope: TemplateSlotScope,
    entries: &[TemplateSlotOverrideUpsert],
    deletes: &[String],
  ) -> RepoResult<()>;

  /// Delete a single sparse override row. Returns `true` if a row was removed.
  async fn delete(&self, scope: TemplateSlotScope, slot_path: &str) -> RepoResult<bool>;

  /// Delete every sparse override row for `scope`. Returns removed row count.
  async fn delete_all(&self, scope: TemplateSlotScope) -> RepoResult<u64>;
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn scope_and_canonical_slot_path_validate_cleanly() {
    assert_eq!("mail".parse::<TemplateSlotScope>().unwrap(), TemplateSlotScope::Mail);
    assert_eq!("HTML".parse::<TemplateSlotScope>().unwrap(), TemplateSlotScope::Html);
    assert!("pdf".parse::<TemplateSlotScope>().is_err());

    assert!(is_canonical_slot_path("_layout.html"));
    assert!(is_canonical_slot_path("de/verify-email.html"));
    assert!(is_canonical_slot_path("assets/public.css"));
    assert!(is_canonical_slot_path("i18n/de.json"));

    for bad in [
      "",
      "/etc/passwd",
      "../escape.html",
      "de/../en/welcome.html",
      "de//welcome.html",
      "de\\welcome.html",
      "assets/public.css\0",
      "de/hello world.html",
    ] {
      assert!(!is_canonical_slot_path(bad), "must reject `{bad}`");
    }
  }
}
