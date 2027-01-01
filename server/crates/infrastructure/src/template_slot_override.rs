// SPDX-License-Identifier: AGPL-3.0-or-later
//! PostgreSQL repository, fail-safe live overlay catalogs, and Redis Pub/Sub
//! hot-reload bus for Mail and Standard HTML sparse template slot overrides
//! (`template_slot_overrides`, `UT10-03`).
//!
//! ## Fail-safe upgrade guarantee
//!
//! Stock release bytes live immutably in memory (`CapturedMailCatalog` /
//! `CapturedHtmlCatalog`). Database rows in `template_slot_overrides` hold
//! only operator-edited slots (`0` rows by default). On startup and on every
//! hot-reload:
//!
//! 1. Disallowed or byte-invalid rows (empty, oversized, NUL, invalid UTF-8,
//!    malformed JSON merge) are rejected immediately without aborting.
//! 2. All remaining overrides are first compiled and smoke-validated together
//!    so clean reloads perform a single compilation and co-dependent edits
//!    (e.g. `_layout.html` + `<lang>/<template>.html`) succeed cleanly.
//! 3. If the combined pass fails — e.g. after a Myoxus release upgrade breaks
//!    one stored override — deterministic greedy per-slot fallback isolates the
//!    incompatible override(s), falls back to the release bundle bytes for
//!    those slots while retaining DB rows untouched for Admin inspection/reset,
//!    records [`TemplateSlotStatus::Incompatible`] with the concrete reason,
//!    logs `tracing::warn!`, and emits a deduplicated durable
//!    `template_slot_override.incompatible` audit event.
//! 4. Locked HTML security/runtime assets (`mcp_oauth.html.tera`,
//!    `assets/mcp-oauth.js`, `assets/public.js`, `i18n/mcp_oauth/*.json`) and
//!    binary Mail inline assets can never be overridden even if inserted
//!    directly into SQL.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::Duration;

use async_trait::async_trait;
use redis::AsyncCommands;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Row};
use tokio::sync::{Mutex as AsyncMutex, oneshot, watch};
use tokio::task::JoinHandle;
use tracing::{debug, error, info, instrument, trace, warn};
use uuid::Uuid;

use myoxus_application::feature_bundle::{CapturedHtmlCatalog, CapturedMailCatalog};
use myoxus_application::template_slot_override::{
  allowed_html_override_slots, allowed_mail_override_slots, is_allowed_override_slot, merge_sparse_json_object,
  validate_slot_override_bytes,
};
use myoxus_domain::audit::{AuditActor, AuditCategory, AuditEvent, AuditLogStore, AuditTarget};
use myoxus_domain::repositories::{RepoResult, RepositoryError};
use myoxus_domain::template_slot_override::{
  TemplateSlotDiagnostic, TemplateSlotOverride, TemplateSlotOverrideRepository, TemplateSlotOverrideUpsert,
  TemplateSlotScope, TemplateSlotStatus,
};
use myoxus_public_render::{HtmlRenderer, HtmlRendererProvider};

use crate::audit::PgAuditLogStore;
use crate::mail::{MailTemplateProvider, MailTemplateRenderer};
use crate::redis::RedisAdapter;
pub use crate::template_slot_override_ops::{
  ExportedTemplateSlotsZip, HtmlSlotPreviewResult, MAX_SLOT_IMPORT_ZIP_BYTES, MailSlotPreviewResult,
  TemplateSlotContentBundle, TemplateSlotExportVariant, TemplateSlotZipImportSummary, build_template_slots_export_zip,
  is_equivalent_to_system_default, parse_template_slots_import_zip, render_html_sample_for_slot, slot_group_and_locale,
};
use crate::template_slot_override_ops::{active_override_bytes_map, inline_mail_preview_assets};

/// Redis Pub/Sub channel for cross-instance sparse template override hot-reload.
pub const TEMPLATE_SLOT_OVERRIDE_INVALIDATE_CHANNEL: &str = "myoxus:template_slot_override:invalidate";

const THROTTLE_INTERVAL_SECS: u64 = 60;
const MAX_BACKOFF_SECS: u64 = 30;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TemplateSlotOverrideInvalidationMessage {
  scope: TemplateSlotScope,
  source: String,
}

fn sha256_hex(bytes: &[u8]) -> String {
  hex::encode(Sha256::digest(bytes))
}

fn validate_upsert_entry(
  expected_scope: Option<TemplateSlotScope>,
  entry: &TemplateSlotOverrideUpsert,
) -> RepoResult<()> {
  if let Some(scope) = expected_scope
    && entry.scope != scope
  {
    return Err(RepositoryError::Validation(format!(
      "template slot `{}` scope `{}` does not match batch scope `{scope}`",
      entry.slot_path, entry.scope
    )));
  }
  validate_slot_override_bytes(entry.scope, &entry.slot_path, &entry.content_bytes)
    .map_err(RepositoryError::Validation)?;
  let expected_sha = sha256_hex(&entry.content_bytes);
  if entry.sha256 != expected_sha {
    return Err(RepositoryError::Validation(format!(
      "template slot `{}` sha256 mismatch: expected `{expected_sha}`",
      entry.slot_path
    )));
  }
  Ok(())
}

/// Produce effective bytes for a single overridden slot: sparse `.json` slots
/// are recursively merged onto the release base bytes so `effective_files()`
/// always contains complete, self-contained JSON, whereas non-JSON slots use
/// the override bytes directly.
fn materialize_slot_bytes(
  base_files: &BTreeMap<String, Vec<u8>>,
  slot_path: &str,
  override_bytes: &[u8],
) -> Result<Vec<u8>, String> {
  if slot_path.ends_with(".json") {
    let base_bytes = base_files
      .get(slot_path)
      .ok_or_else(|| format!("missing base release JSON for `{slot_path}`"))?;
    merge_sparse_json_object(base_bytes, override_bytes, slot_path)
  } else {
    Ok(override_bytes.to_vec())
  }
}

// ─── PostgreSQL Repository ───────────────────────────────────────────────────

/// PostgreSQL implementation of [`TemplateSlotOverrideRepository`].
#[derive(Debug, Clone)]
pub struct PgTemplateSlotOverrideRepository {
  pool: PgPool,
}

impl PgTemplateSlotOverrideRepository {
  pub fn new(pool: PgPool) -> Self {
    Self { pool }
  }

  fn map_row(row: sqlx::postgres::PgRow) -> Result<TemplateSlotOverride, RepositoryError> {
    let scope_raw: String = row.get("scope");
    let scope = scope_raw
      .parse::<TemplateSlotScope>()
      .map_err(RepositoryError::Storage)?;
    Ok(TemplateSlotOverride {
      scope,
      slot_path: row.get("slot_path"),
      content_bytes: row.get("content_bytes"),
      sha256: row.get("sha256"),
      updated_by: row.get("updated_by"),
      updated_at: row.get("updated_at"),
    })
  }
}

#[async_trait]
impl TemplateSlotOverrideRepository for PgTemplateSlotOverrideRepository {
  #[instrument(skip(self), err)]
  async fn list_by_scope(&self, scope: TemplateSlotScope) -> RepoResult<Vec<TemplateSlotOverride>> {
    let rows = sqlx::query(
      r#"
      SELECT scope, slot_path, content_bytes, sha256, updated_by, updated_at
        FROM template_slot_overrides
       WHERE scope = $1
       ORDER BY slot_path
      "#,
    )
    .bind(scope.as_str())
    .fetch_all(&self.pool)
    .await
    .map_err(|e| RepositoryError::Storage(e.to_string()))?;

    rows.into_iter().map(Self::map_row).collect()
  }

  #[instrument(skip(self), err)]
  async fn get(&self, scope: TemplateSlotScope, slot_path: &str) -> RepoResult<Option<TemplateSlotOverride>> {
    let row = sqlx::query(
      r#"
      SELECT scope, slot_path, content_bytes, sha256, updated_by, updated_at
        FROM template_slot_overrides
       WHERE scope = $1 AND slot_path = $2
      "#,
    )
    .bind(scope.as_str())
    .bind(slot_path)
    .fetch_optional(&self.pool)
    .await
    .map_err(|e| RepositoryError::Storage(e.to_string()))?;

    row.map(Self::map_row).transpose()
  }

  #[instrument(skip(self, entry), fields(scope = %entry.scope, slot_path = %entry.slot_path), err)]
  async fn upsert(&self, entry: &TemplateSlotOverrideUpsert) -> RepoResult<TemplateSlotOverride> {
    validate_upsert_entry(None, entry)?;
    let row = sqlx::query(
      r#"
      INSERT INTO template_slot_overrides (scope, slot_path, content_bytes, sha256, updated_by, updated_at)
      VALUES ($1, $2, $3, $4, $5, now())
      ON CONFLICT (scope, slot_path)
      DO UPDATE SET
        content_bytes = EXCLUDED.content_bytes,
        sha256 = EXCLUDED.sha256,
        updated_by = EXCLUDED.updated_by,
        updated_at = now()
      RETURNING scope, slot_path, content_bytes, sha256, updated_by, updated_at
      "#,
    )
    .bind(entry.scope.as_str())
    .bind(&entry.slot_path)
    .bind(&entry.content_bytes)
    .bind(&entry.sha256)
    .bind(entry.updated_by)
    .fetch_one(&self.pool)
    .await
    .map_err(|e| RepositoryError::Storage(e.to_string()))?;

    Self::map_row(row)
  }

  #[instrument(skip(self, entries, deletes), fields(scope = %scope, upserts = entries.len(), deletes = deletes.len()), err)]
  async fn apply_batch(
    &self,
    scope: TemplateSlotScope,
    entries: &[TemplateSlotOverrideUpsert],
    deletes: &[String],
  ) -> RepoResult<()> {
    for entry in entries {
      validate_upsert_entry(Some(scope), entry)?;
    }
    for slot_path in deletes {
      if !is_allowed_override_slot(scope, slot_path) {
        return Err(RepositoryError::Validation(format!(
          "template slot `{slot_path}` is not an editable {scope} override slot"
        )));
      }
    }

    let mut tx = self
      .pool
      .begin()
      .await
      .map_err(|e| RepositoryError::Storage(e.to_string()))?;

    for slot_path in deletes {
      sqlx::query("DELETE FROM template_slot_overrides WHERE scope = $1 AND slot_path = $2")
        .bind(scope.as_str())
        .bind(slot_path)
        .execute(&mut *tx)
        .await
        .map_err(|e| RepositoryError::Storage(e.to_string()))?;
    }

    for entry in entries {
      sqlx::query(
        r#"
        INSERT INTO template_slot_overrides (scope, slot_path, content_bytes, sha256, updated_by, updated_at)
        VALUES ($1, $2, $3, $4, $5, now())
        ON CONFLICT (scope, slot_path)
        DO UPDATE SET
          content_bytes = EXCLUDED.content_bytes,
          sha256 = EXCLUDED.sha256,
          updated_by = EXCLUDED.updated_by,
          updated_at = now()
        "#,
      )
      .bind(scope.as_str())
      .bind(&entry.slot_path)
      .bind(&entry.content_bytes)
      .bind(&entry.sha256)
      .bind(entry.updated_by)
      .execute(&mut *tx)
      .await
      .map_err(|e| RepositoryError::Storage(e.to_string()))?;
    }

    tx.commit().await.map_err(|e| RepositoryError::Storage(e.to_string()))?;
    Ok(())
  }

  #[instrument(skip(self), err)]
  async fn delete(&self, scope: TemplateSlotScope, slot_path: &str) -> RepoResult<bool> {
    let result = sqlx::query("DELETE FROM template_slot_overrides WHERE scope = $1 AND slot_path = $2")
      .bind(scope.as_str())
      .bind(slot_path)
      .execute(&self.pool)
      .await
      .map_err(|e| RepositoryError::Storage(e.to_string()))?;
    Ok(result.rows_affected() > 0)
  }

  #[instrument(skip(self), err)]
  async fn delete_all(&self, scope: TemplateSlotScope) -> RepoResult<u64> {
    let result = sqlx::query("DELETE FROM template_slot_overrides WHERE scope = $1")
      .bind(scope.as_str())
      .execute(&self.pool)
      .await
      .map_err(|e| RepositoryError::Storage(e.to_string()))?;
    Ok(result.rows_affected())
  }
}

// ─── Shared Redis Invalidation & Snapshot Helpers ────────────────────────────

async fn publish_scope_invalidation(
  redis: Option<&Arc<RedisAdapter>>,
  instance_id: Uuid,
  scope: TemplateSlotScope,
  last_warn_timestamp: &AtomicU64,
) {
  let Some(redis) = redis else {
    trace!(%scope, "no redis adapter configured; skipping cross-instance template slot invalidation");
    return;
  };
  let message = TemplateSlotOverrideInvalidationMessage {
    scope,
    source: instance_id.to_string(),
  };
  let serialized = match serde_json::to_string(&message) {
    Ok(s) => s,
    Err(e) => {
      error!(error = %e, %scope, "failed to serialize template slot invalidation message");
      return;
    }
  };
  let result: Result<usize, String> = redis
    .run_command(|mut conn| {
      let serialized = serialized.clone();
      async move {
        conn
          .publish::<_, _, usize>(TEMPLATE_SLOT_OVERRIDE_INVALIDATE_CHANNEL, serialized)
          .await
      }
    })
    .await
    .map_err(|e| format!("redis PUBLISH: {e}"));

  match result {
    Ok(receivers) => {
      debug!(%scope, receivers, "template slot override invalidation published");
    }
    Err(e) => {
      let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
      let last = last_warn_timestamp.load(Ordering::Relaxed);
      if now.saturating_sub(last) >= THROTTLE_INTERVAL_SECS {
        last_warn_timestamp.store(now, Ordering::Relaxed);
        warn!(%scope, error = %e, "failed to publish template slot override invalidation (throttled, max 1/min)");
      }
    }
  }
}

async fn record_incompatible_override_audit(
  pool: &PgPool,
  scope: TemplateSlotScope,
  slot_path: &str,
  override_sha256: &str,
  reason: &str,
) {
  let audit_store = PgAuditLogStore::new(pool.clone());
  let target_id = format!("{}:{slot_path}", scope.as_str());
  let event = AuditEvent::mutation(
    "template_slot_override.incompatible",
    AuditCategory::Template,
    Some(AuditTarget {
      target_type: "template_slot_override".to_owned(),
      target_id: target_id.clone(),
      target_label: Some(target_id),
    }),
    AuditActor::system(),
    None,
    Some(serde_json::json!({
      "scope": scope.as_str(),
      "slotPath": slot_path,
      "overrideSha256": override_sha256,
      "reason": reason,
    })),
  );
  if let Err(err) = audit_store.record(event).await {
    warn!(
      %scope,
      slot_path,
      error = %err,
      "failed to record fail-safe audit event for incompatible template slot override"
    );
  }
}

struct IncompatibleReport {
  slot_path: String,
  override_sha256: String,
  reason: String,
}

/// Filter incompatible reports to entries that are new or changed since the
/// previous reload snapshot, preventing audit-log storms during unrelated
/// hot-reloads while preserving startup and state-change auditability.
fn filter_new_incompatible_reports(
  last_audited: &RwLock<BTreeMap<String, (String, String)>>,
  reports: Vec<IncompatibleReport>,
) -> Vec<IncompatibleReport> {
  let mut guard = last_audited.write().unwrap_or_else(|p| p.into_inner());
  let mut next_state = BTreeMap::new();
  let mut newly_incompatible = Vec::new();
  for item in reports {
    let key = (item.override_sha256.clone(), item.reason.clone());
    let unchanged = guard.get(&item.slot_path) == Some(&key);
    next_state.insert(item.slot_path.clone(), key);
    if !unchanged {
      newly_incompatible.push(item);
    }
  }
  *guard = next_state;
  newly_incompatible
}

struct OverlaySnapshot<R> {
  effective: Arc<R>,
  effective_files: BTreeMap<String, Vec<u8>>,
  diagnostics: BTreeMap<String, TemplateSlotDiagnostic>,
}

struct PreparedOverride<'a> {
  row: &'a TemplateSlotOverride,
  actual_sha256: String,
  effective_bytes: Vec<u8>,
}

fn default_diagnostics(
  scope: TemplateSlotScope,
  allowed_slots: &[String],
  base_hashes: &BTreeMap<String, String>,
) -> BTreeMap<String, TemplateSlotDiagnostic> {
  allowed_slots
    .iter()
    .map(|slot| {
      (
        slot.clone(),
        TemplateSlotDiagnostic {
          scope,
          slot_path: slot.clone(),
          status: TemplateSlotStatus::System,
          system_sha256: base_hashes.get(slot).cloned().unwrap_or_default(),
          override_sha256: None,
          incompatibility_reason: None,
          updated_by: None,
          updated_at: None,
        },
      )
    })
    .collect()
}

fn mark_incompatible(
  diagnostics: &mut BTreeMap<String, TemplateSlotDiagnostic>,
  incompatible: &mut Vec<IncompatibleReport>,
  row: &TemplateSlotOverride,
  actual_sha256: String,
  reason: String,
) {
  if let Some(diag) = diagnostics.get_mut(&row.slot_path) {
    diag.status = TemplateSlotStatus::Incompatible;
    diag.override_sha256 = Some(actual_sha256.clone());
    diag.incompatibility_reason = Some(reason.clone());
    diag.updated_by = row.updated_by;
    diag.updated_at = Some(row.updated_at);
  }
  incompatible.push(IncompatibleReport {
    slot_path: row.slot_path.clone(),
    override_sha256: actual_sha256,
    reason,
  });
}

fn mark_overridden(
  diagnostics: &mut BTreeMap<String, TemplateSlotDiagnostic>,
  row: &TemplateSlotOverride,
  actual_sha256: String,
) {
  if let Some(diag) = diagnostics.get_mut(&row.slot_path) {
    diag.status = TemplateSlotStatus::Overridden;
    diag.override_sha256 = Some(actual_sha256);
    diag.incompatibility_reason = None;
    diag.updated_by = row.updated_by;
    diag.updated_at = Some(row.updated_at);
  }
}

fn compose_html_snapshot(
  base: &CapturedHtmlCatalog,
  base_hashes: &BTreeMap<String, String>,
  overrides: &[TemplateSlotOverride],
) -> (OverlaySnapshot<HtmlRenderer>, Vec<IncompatibleReport>) {
  let allowed = allowed_html_override_slots();
  let mut diagnostics = default_diagnostics(TemplateSlotScope::Html, &allowed, base_hashes);
  let mut incompatible = Vec::new();
  let mut prepared: Vec<PreparedOverride<'_>> = Vec::new();

  for ov in overrides {
    let actual_sha = sha256_hex(&ov.content_bytes);
    if !is_allowed_override_slot(TemplateSlotScope::Html, &ov.slot_path) {
      let reason = format!("HTML slot `{}` is system-locked and cannot be overridden", ov.slot_path);
      warn!(slot_path = %ov.slot_path, reason = %reason, "ignoring disallowed HTML template slot override");
      mark_incompatible(&mut diagnostics, &mut incompatible, ov, actual_sha, reason);
      continue;
    }
    let materialized = validate_slot_override_bytes(TemplateSlotScope::Html, &ov.slot_path, &ov.content_bytes)
      .and_then(|_| materialize_slot_bytes(&base.files, &ov.slot_path, &ov.content_bytes));
    match materialized {
      Ok(effective_bytes) => prepared.push(PreparedOverride {
        row: ov,
        actual_sha256: actual_sha,
        effective_bytes,
      }),
      Err(reason) => {
        warn!(
          slot_path = %ov.slot_path,
          reason = %reason,
          "HTML template slot override failed byte/JSON validation; falling back to system default"
        );
        mark_incompatible(&mut diagnostics, &mut incompatible, ov, actual_sha, reason);
      }
    }
  }

  // Happy path first: compile all byte-valid overrides together once so clean
  // reloads pay one compilation and co-dependent edits work seamlessly.
  let mut final_files = base.files.clone();
  for cand in &prepared {
    final_files.insert(cand.row.slot_path.clone(), cand.effective_bytes.clone());
  }
  let final_renderer = match HtmlRenderer::from_files_with_defaults(&final_files, &base.files) {
    Ok(renderer) => {
      for cand in &prepared {
        mark_overridden(&mut diagnostics, cand.row, cand.actual_sha256.clone());
      }
      renderer
    }
    Err(_) => {
      // Fail-safe deterministic greedy isolation when combined composition fails.
      final_files = base.files.clone();
      let mut current_renderer =
        HtmlRenderer::from_files(base.files.clone()).expect("immutable base HTML catalog already validated");
      for cand in &prepared {
        let mut probe = final_files.clone();
        probe.insert(cand.row.slot_path.clone(), cand.effective_bytes.clone());
        match HtmlRenderer::from_files_with_defaults(&probe, &base.files) {
          Ok(next) => {
            final_files = probe;
            current_renderer = next;
            mark_overridden(&mut diagnostics, cand.row, cand.actual_sha256.clone());
          }
          Err(reason) => {
            warn!(
              slot_path = %cand.row.slot_path,
              reason = %reason,
              "HTML template slot override is incompatible with current release; falling back to system default"
            );
            mark_incompatible(
              &mut diagnostics,
              &mut incompatible,
              cand.row,
              cand.actual_sha256.clone(),
              reason,
            );
          }
        }
      }
      current_renderer
    }
  };

  (
    OverlaySnapshot {
      effective: Arc::new(final_renderer),
      effective_files: final_files,
      diagnostics,
    },
    incompatible,
  )
}

fn compose_mail_snapshot(
  base: &CapturedMailCatalog,
  base_hashes: &BTreeMap<String, String>,
  overrides: &[TemplateSlotOverride],
) -> (OverlaySnapshot<MailTemplateRenderer>, Vec<IncompatibleReport>) {
  let allowed = allowed_mail_override_slots();
  let mut diagnostics = default_diagnostics(TemplateSlotScope::Mail, &allowed, base_hashes);
  let mut incompatible = Vec::new();
  let mut prepared: Vec<PreparedOverride<'_>> = Vec::new();

  for ov in overrides {
    let actual_sha = sha256_hex(&ov.content_bytes);
    if !is_allowed_override_slot(TemplateSlotScope::Mail, &ov.slot_path) {
      let reason = format!("Mail slot `{}` is system-locked and cannot be overridden", ov.slot_path);
      warn!(slot_path = %ov.slot_path, reason = %reason, "ignoring disallowed Mail template slot override");
      mark_incompatible(&mut diagnostics, &mut incompatible, ov, actual_sha, reason);
      continue;
    }
    let materialized = validate_slot_override_bytes(TemplateSlotScope::Mail, &ov.slot_path, &ov.content_bytes)
      .and_then(|_| materialize_slot_bytes(&base.files, &ov.slot_path, &ov.content_bytes));
    match materialized {
      Ok(effective_bytes) => prepared.push(PreparedOverride {
        row: ov,
        actual_sha256: actual_sha,
        effective_bytes,
      }),
      Err(reason) => {
        warn!(
          slot_path = %ov.slot_path,
          reason = %reason,
          "Mail template slot override failed byte/JSON validation; falling back to system default"
        );
        mark_incompatible(&mut diagnostics, &mut incompatible, ov, actual_sha, reason);
      }
    }
  }

  let mut final_files = base.files.clone();
  for cand in &prepared {
    final_files.insert(cand.row.slot_path.clone(), cand.effective_bytes.clone());
  }
  let combined = MailTemplateRenderer::from_files_with_defaults(&final_files, Some(&base.files))
    .map_err(|e| e.to_string())
    .and_then(|renderer| {
      for cand in &prepared {
        renderer
          .smoke_validate_slot(&cand.row.slot_path)
          .map_err(|e| e.to_string())?;
      }
      Ok(renderer)
    });

  let final_renderer = match combined {
    Ok(renderer) => {
      for cand in &prepared {
        mark_overridden(&mut diagnostics, cand.row, cand.actual_sha256.clone());
      }
      renderer
    }
    Err(_) => {
      final_files = base.files.clone();
      let mut current_renderer =
        MailTemplateRenderer::from_files(&base.files).expect("immutable base Mail catalog already validated");
      let mut accepted_slots: Vec<&str> = Vec::new();
      for cand in &prepared {
        let mut probe = final_files.clone();
        probe.insert(cand.row.slot_path.clone(), cand.effective_bytes.clone());
        let next = MailTemplateRenderer::from_files_with_defaults(&probe, Some(&base.files))
          .map_err(|e| e.to_string())
          .and_then(|renderer| {
            for slot in accepted_slots
              .iter()
              .copied()
              .chain(std::iter::once(cand.row.slot_path.as_str()))
            {
              renderer.smoke_validate_slot(slot).map_err(|e| e.to_string())?;
            }
            Ok(renderer)
          });
        match next {
          Ok(renderer) => {
            final_files = probe;
            current_renderer = renderer;
            accepted_slots.push(&cand.row.slot_path);
            mark_overridden(&mut diagnostics, cand.row, cand.actual_sha256.clone());
          }
          Err(reason) => {
            warn!(
              slot_path = %cand.row.slot_path,
              reason = %reason,
              "Mail template slot override is incompatible with current release; falling back to system default"
            );
            mark_incompatible(
              &mut diagnostics,
              &mut incompatible,
              cand.row,
              cand.actual_sha256.clone(),
              reason,
            );
          }
        }
      }
      current_renderer
    }
  };

  (
    OverlaySnapshot {
      effective: Arc::new(final_renderer),
      effective_files: final_files,
      diagnostics,
    },
    incompatible,
  )
}

// ─── OverlayHtmlCatalog ──────────────────────────────────────────────────────

/// Live fail-safe hot-reloading HTML template catalog combining the immutable
/// shipped [`CapturedHtmlCatalog`] with sparse DB overrides for
/// [`myoxus_public_render::HTML_STANDARD_EDITABLE_SLOTS`].
pub struct OverlayHtmlCatalog {
  base: Arc<CapturedHtmlCatalog>,
  base_hashes: Arc<BTreeMap<String, String>>,
  snapshot: RwLock<OverlaySnapshot<HtmlRenderer>>,
  reload_lock: AsyncMutex<()>,
  last_audited_incompatible: RwLock<BTreeMap<String, (String, String)>>,
  redis: OnceLock<Arc<RedisAdapter>>,
  instance_id: Uuid,
  last_warn_timestamp: Arc<AtomicU64>,
}

impl OverlayHtmlCatalog {
  /// Build a new overlay catalog initialized from the immutable release base
  /// (0 active overrides, all editable slots in `System` status).
  pub fn new(base: Arc<CapturedHtmlCatalog>, instance_id: Uuid) -> Result<Self, String> {
    let base_renderer = Arc::new(HtmlRenderer::from_files(base.files.clone())?);
    let base_hashes: BTreeMap<String, String> = base.files.iter().map(|(k, v)| (k.clone(), sha256_hex(v))).collect();
    let allowed = allowed_html_override_slots();
    let diagnostics = default_diagnostics(TemplateSlotScope::Html, &allowed, &base_hashes);
    Ok(Self {
      snapshot: RwLock::new(OverlaySnapshot {
        effective: base_renderer,
        effective_files: base.files.clone(),
        diagnostics,
      }),
      reload_lock: AsyncMutex::new(()),
      last_audited_incompatible: RwLock::new(BTreeMap::new()),
      base,
      base_hashes: Arc::new(base_hashes),
      redis: OnceLock::new(),
      instance_id,
      last_warn_timestamp: Arc::new(AtomicU64::new(0)),
    })
  }

  /// Attach the Redis adapter once runtime Redis readiness completes.
  pub fn attach_redis(&self, redis: Arc<RedisAdapter>) {
    let _ = self.redis.set(redis);
  }

  pub fn base_files(&self) -> &BTreeMap<String, Vec<u8>> {
    &self.base.files
  }

  pub fn effective_files(&self) -> BTreeMap<String, Vec<u8>> {
    self
      .snapshot
      .read()
      .unwrap_or_else(|p| p.into_inner())
      .effective_files
      .clone()
  }

  pub fn diagnostics(&self) -> Vec<TemplateSlotDiagnostic> {
    let guard = self.snapshot.read().unwrap_or_else(|p| p.into_inner());
    allowed_html_override_slots()
      .into_iter()
      .filter_map(|slot| guard.diagnostics.get(&slot).cloned())
      .collect()
  }

  /// Strictly compile and validate a candidate map of sparse overrides (used
  /// by Admin save/import/preview to reject invalid edits upfront).
  pub fn validate_candidate_overrides(
    &self,
    candidate_overrides: &BTreeMap<String, Vec<u8>>,
  ) -> Result<HtmlRenderer, String> {
    let mut files = self.base.files.clone();
    for (slot_path, bytes) in candidate_overrides {
      validate_slot_override_bytes(TemplateSlotScope::Html, slot_path, bytes)?;
      let materialized = materialize_slot_bytes(&self.base.files, slot_path, bytes)?;
      files.insert(slot_path.clone(), materialized);
    }
    HtmlRenderer::from_files_with_defaults(&files, &self.base.files)
  }

  #[cfg(test)]
  fn apply_overrides_sync(&self, overrides: &[TemplateSlotOverride]) -> Vec<IncompatibleReport> {
    let (next_snapshot, incompatible) = compose_html_snapshot(&self.base, &self.base_hashes, overrides);
    *self.snapshot.write().unwrap_or_else(|p| p.into_inner()) = next_snapshot;
    incompatible
  }

  /// Reload sparse HTML overrides from PostgreSQL, apply fail-safe composition
  /// off the async executor, atomically swap the live snapshot, and emit
  /// durable audit events for any newly incompatible overrides.
  #[instrument(skip(self, pool), err)]
  pub async fn reload_from_db(&self, pool: &PgPool) -> RepoResult<()> {
    let _reload_guard = self.reload_lock.lock().await;
    self.reload_from_db_locked(pool).await
  }

  async fn reload_from_db_locked(&self, pool: &PgPool) -> RepoResult<()> {
    let repo = PgTemplateSlotOverrideRepository::new(pool.clone());
    let overrides = repo.list_by_scope(TemplateSlotScope::Html).await?;
    let base = Arc::clone(&self.base);
    let base_hashes = Arc::clone(&self.base_hashes);
    let (next_snapshot, incompatible_raw) =
      tokio::task::spawn_blocking(move || compose_html_snapshot(&base, &base_hashes, &overrides))
        .await
        .map_err(|e| RepositoryError::Storage(format!("HTML overlay composition task failed: {e}")))?;

    *self.snapshot.write().unwrap_or_else(|p| p.into_inner()) = next_snapshot;
    let incompatible = filter_new_incompatible_reports(&self.last_audited_incompatible, incompatible_raw);
    for item in incompatible {
      record_incompatible_override_audit(
        pool,
        TemplateSlotScope::Html,
        &item.slot_path,
        &item.override_sha256,
        &item.reason,
      )
      .await;
    }
    Ok(())
  }

  /// Export all editable HTML standard-page slots (`system` or `effective`) as
  /// a deterministic `.zip` archive (never includes locked OAuth/JS files).
  pub fn export_zip(&self, variant: TemplateSlotExportVariant) -> Result<ExportedTemplateSlotsZip, String> {
    let files = match variant {
      TemplateSlotExportVariant::System => self.base.files.clone(),
      TemplateSlotExportVariant::Effective => self.effective_files(),
    };
    build_template_slots_export_zip(TemplateSlotScope::Html, variant, &files)
  }

  /// Load system, effective, and raw override UTF-8 contents for one editable HTML slot.
  pub async fn slot_content(&self, pool: &PgPool, slot_path: &str) -> Result<TemplateSlotContentBundle, String> {
    if !is_allowed_override_slot(TemplateSlotScope::Html, slot_path) {
      return Err(format!(
        "HTML slot `{slot_path}` is system-locked or not an editable standard-page slot"
      ));
    }
    let repo = PgTemplateSlotOverrideRepository::new(pool.clone());
    let db_row = repo
      .get(TemplateSlotScope::Html, slot_path)
      .await
      .map_err(|e| e.to_string())?;
    let system_bytes = self
      .base
      .files
      .get(slot_path)
      .ok_or_else(|| format!("missing base HTML slot `{slot_path}`"))?;
    let system_content = String::from_utf8(system_bytes.clone())
      .map_err(|_| format!("base HTML slot `{slot_path}` is not valid UTF-8"))?;
    let (effective_content, diagnostic) = {
      let guard = self.snapshot.read().unwrap_or_else(|p| p.into_inner());
      let eff_bytes = guard
        .effective_files
        .get(slot_path)
        .ok_or_else(|| format!("missing effective HTML slot `{slot_path}`"))?;
      let eff_text = String::from_utf8(eff_bytes.clone())
        .map_err(|_| format!("effective HTML slot `{slot_path}` is not valid UTF-8"))?;
      let diag = guard
        .diagnostics
        .get(slot_path)
        .cloned()
        .ok_or_else(|| format!("missing diagnostic for HTML slot `{slot_path}`"))?;
      (eff_text, diag)
    };
    let override_content = match db_row {
      Some(row) => Some(String::from_utf8_lossy(&row.content_bytes).into_owned()),
      None => None,
    };
    Ok(TemplateSlotContentBundle {
      diagnostic,
      system_content,
      effective_content,
      override_content,
    })
  }

  /// Strictly validate and persist a single HTML sparse override (auto-deleting
  /// if equivalent to system default), hot-reload, and publish Redis invalidation.
  /// Returns `(updated_diagnostic, reset_to_system_default)`.
  pub async fn upsert_override(
    &self,
    pool: &PgPool,
    slot_path: &str,
    content: &str,
    updated_by: Option<Uuid>,
  ) -> Result<(TemplateSlotDiagnostic, bool), String> {
    let bytes = content.as_bytes();
    validate_slot_override_bytes(TemplateSlotScope::Html, slot_path, bytes)?;

    let (diagnostic, reset_to_default) = {
      let _guard = self.reload_lock.lock().await;
      let repo = PgTemplateSlotOverrideRepository::new(pool.clone());
      let existing_rows = repo
        .list_by_scope(TemplateSlotScope::Html)
        .await
        .map_err(|e| e.to_string())?;
      let mut candidate_map = active_override_bytes_map(&self.diagnostics(), &existing_rows);
      let equivalent = is_equivalent_to_system_default(&self.base.files, slot_path, bytes);
      if equivalent {
        candidate_map.remove(slot_path);
      } else {
        candidate_map.insert(slot_path.to_owned(), bytes.to_vec());
      }

      let base = Arc::clone(&self.base);
      let candidate_for_check = candidate_map.clone();
      tokio::task::spawn_blocking(move || {
        let mut files = base.files.clone();
        for (slot, data) in &candidate_for_check {
          validate_slot_override_bytes(TemplateSlotScope::Html, slot, data)?;
          let materialized = materialize_slot_bytes(&base.files, slot, data)?;
          files.insert(slot.clone(), materialized);
        }
        HtmlRenderer::from_files_with_defaults(&files, &base.files).map(|_| ())
      })
      .await
      .map_err(|e| format!("HTML validation task failed: {e}"))??;

      if equivalent {
        repo
          .delete(TemplateSlotScope::Html, slot_path)
          .await
          .map_err(|e| e.to_string())?;
      } else {
        repo
          .upsert(&TemplateSlotOverrideUpsert {
            scope: TemplateSlotScope::Html,
            slot_path: slot_path.to_owned(),
            content_bytes: bytes.to_vec(),
            sha256: sha256_hex(bytes),
            updated_by,
          })
          .await
          .map_err(|e| e.to_string())?;
      }
      self.reload_from_db_locked(pool).await.map_err(|e| e.to_string())?;
      let diag = self
        .diagnostics()
        .into_iter()
        .find(|d| d.slot_path == slot_path)
        .ok_or_else(|| format!("missing diagnostic for `{slot_path}`"))?;
      (diag, equivalent)
    };

    self.publish_invalidation().await;
    Ok((diagnostic, reset_to_default))
  }

  /// Transactionally import a sparse `.zip` of HTML standard-page slot overrides,
  /// skipping files equivalent to system defaults (and deleting pre-existing
  /// overrides reverted back to defaults), rejecting locked/unknown/invalid files
  /// fail-closed before commit.
  pub async fn import_overrides_zip(
    &self,
    pool: &PgPool,
    zip_bytes: &[u8],
    updated_by: Option<Uuid>,
  ) -> Result<TemplateSlotZipImportSummary, String> {
    let zip_owned = zip_bytes.to_vec();
    let parsed =
      tokio::task::spawn_blocking(move || parse_template_slots_import_zip(TemplateSlotScope::Html, &zip_owned))
        .await
        .map_err(|e| format!("HTML ZIP parse task failed: {e}"))??;

    let summary = {
      let _guard = self.reload_lock.lock().await;
      let repo = PgTemplateSlotOverrideRepository::new(pool.clone());
      let existing_rows = repo
        .list_by_scope(TemplateSlotScope::Html)
        .await
        .map_err(|e| e.to_string())?;
      let existing_keys: std::collections::BTreeSet<String> =
        existing_rows.iter().map(|r| r.slot_path.clone()).collect();
      let mut candidate_map = active_override_bytes_map(&self.diagnostics(), &existing_rows);

      let mut upserts = Vec::new();
      let mut deletes = Vec::new();
      let mut skipped_unchanged_count = 0usize;

      for (slot_path, bytes) in parsed {
        if is_equivalent_to_system_default(&self.base.files, &slot_path, &bytes) {
          candidate_map.remove(&slot_path);
          if existing_keys.contains(&slot_path) {
            deletes.push(slot_path);
          } else {
            skipped_unchanged_count += 1;
          }
        } else {
          candidate_map.insert(slot_path.clone(), bytes.clone());
          upserts.push(TemplateSlotOverrideUpsert {
            scope: TemplateSlotScope::Html,
            slot_path,
            sha256: sha256_hex(&bytes),
            content_bytes: bytes,
            updated_by,
          });
        }
      }

      let base = Arc::clone(&self.base);
      let candidate_for_check = candidate_map;
      tokio::task::spawn_blocking(move || {
        let mut files = base.files.clone();
        for (slot, data) in &candidate_for_check {
          validate_slot_override_bytes(TemplateSlotScope::Html, slot, data)?;
          let materialized = materialize_slot_bytes(&base.files, slot, data)?;
          files.insert(slot.clone(), materialized);
        }
        HtmlRenderer::from_files_with_defaults(&files, &base.files).map(|_| ())
      })
      .await
      .map_err(|e| format!("HTML ZIP validation task failed: {e}"))??;

      if !upserts.is_empty() || !deletes.is_empty() {
        repo
          .apply_batch(TemplateSlotScope::Html, &upserts, &deletes)
          .await
          .map_err(|e| e.to_string())?;
      }
      self.reload_from_db_locked(pool).await.map_err(|e| e.to_string())?;
      let active_override_count = self
        .diagnostics()
        .iter()
        .filter(|d| d.status == TemplateSlotStatus::Overridden)
        .count();
      TemplateSlotZipImportSummary {
        imported_count: upserts.len(),
        skipped_unchanged_count,
        deleted_count: deletes.len(),
        active_override_count,
        imported_slots: upserts.into_iter().map(|u| u.slot_path).collect(),
        deleted_slots: deletes,
      }
    };

    if summary.imported_count > 0 || summary.deleted_count > 0 {
      self.publish_invalidation().await;
    }
    Ok(summary)
  }

  /// Delete one HTML sparse override, hot-reload, and publish Redis invalidation.
  pub async fn reset_override(&self, pool: &PgPool, slot_path: &str) -> Result<(TemplateSlotDiagnostic, bool), String> {
    if !is_allowed_override_slot(TemplateSlotScope::Html, slot_path) {
      return Err(format!(
        "HTML slot `{slot_path}` is system-locked or not an editable standard-page slot"
      ));
    }
    let (diag, removed) = {
      let _guard = self.reload_lock.lock().await;
      let repo = PgTemplateSlotOverrideRepository::new(pool.clone());
      let removed = repo
        .delete(TemplateSlotScope::Html, slot_path)
        .await
        .map_err(|e| e.to_string())?;
      self.reload_from_db_locked(pool).await.map_err(|e| e.to_string())?;
      let diag = self
        .diagnostics()
        .into_iter()
        .find(|d| d.slot_path == slot_path)
        .ok_or_else(|| format!("missing diagnostic for `{slot_path}`"))?;
      (diag, removed)
    };
    if removed {
      self.publish_invalidation().await;
    }
    Ok((diag, removed))
  }

  /// Delete all HTML sparse overrides, hot-reload, and publish Redis invalidation.
  pub async fn reset_all_overrides(&self, pool: &PgPool) -> Result<u64, String> {
    let deleted = {
      let _guard = self.reload_lock.lock().await;
      let repo = PgTemplateSlotOverrideRepository::new(pool.clone());
      let deleted = repo
        .delete_all(TemplateSlotScope::Html)
        .await
        .map_err(|e| e.to_string())?;
      self.reload_from_db_locked(pool).await.map_err(|e| e.to_string())?;
      deleted
    };
    if deleted > 0 {
      self.publish_invalidation().await;
    }
    Ok(deleted)
  }

  /// Compile a non-persistent draft (or effective overlay) for an editable HTML
  /// standard-page slot and render realistic sample HTML/SVG output.
  pub async fn preview_slot(
    &self,
    pool: &PgPool,
    slot_path: &str,
    draft_content: Option<&str>,
    locale: Option<&str>,
  ) -> HtmlSlotPreviewResult {
    if !is_allowed_override_slot(TemplateSlotScope::Html, slot_path) {
      return HtmlSlotPreviewResult {
        valid: false,
        error: Some(format!(
          "HTML slot `{slot_path}` is system-locked or not an editable standard-page slot"
        )),
        html: None,
        content_type: None,
      };
    }

    let renderer = match draft_content {
      Some(draft) => {
        let repo = PgTemplateSlotOverrideRepository::new(pool.clone());
        let existing_rows = match repo.list_by_scope(TemplateSlotScope::Html).await {
          Ok(rows) => rows,
          Err(err) => {
            return HtmlSlotPreviewResult {
              valid: false,
              error: Some(err.to_string()),
              html: None,
              content_type: None,
            };
          }
        };
        let mut candidate_map = active_override_bytes_map(&self.diagnostics(), &existing_rows);
        candidate_map.insert(slot_path.to_owned(), draft.as_bytes().to_vec());
        let base = Arc::clone(&self.base);
        let compiled = tokio::task::spawn_blocking(move || {
          let mut files = base.files.clone();
          for (slot, data) in &candidate_map {
            validate_slot_override_bytes(TemplateSlotScope::Html, slot, data)?;
            let materialized = materialize_slot_bytes(&base.files, slot, data)?;
            files.insert(slot.clone(), materialized);
          }
          HtmlRenderer::from_files_with_defaults(&files, &base.files)
        })
        .await;
        match compiled {
          Ok(Ok(r)) => Arc::new(r),
          Ok(Err(err)) => {
            return HtmlSlotPreviewResult {
              valid: false,
              error: Some(err),
              html: None,
              content_type: None,
            };
          }
          Err(err) => {
            return HtmlSlotPreviewResult {
              valid: false,
              error: Some(format!("HTML preview compilation failed: {err}")),
              html: None,
              content_type: None,
            };
          }
        }
      }
      None => match self.renderer() {
        Ok(r) => r,
        Err(err) => {
          return HtmlSlotPreviewResult {
            valid: false,
            error: Some(err),
            html: None,
            content_type: None,
          };
        }
      },
    };

    let slot_owned = slot_path.to_owned();
    let locale_owned = locale.map(ToOwned::to_owned);
    match tokio::task::spawn_blocking(move || {
      render_html_sample_for_slot(&renderer, &slot_owned, locale_owned.as_deref())
    })
    .await
    {
      Ok(Ok((html, content_type))) => HtmlSlotPreviewResult {
        valid: true,
        error: None,
        html: Some(html),
        content_type: Some(content_type.to_owned()),
      },
      Ok(Err(err)) => HtmlSlotPreviewResult {
        valid: false,
        error: Some(err),
        html: None,
        content_type: None,
      },
      Err(err) => HtmlSlotPreviewResult {
        valid: false,
        error: Some(format!("HTML preview render failed: {err}")),
        html: None,
        content_type: None,
      },
    }
  }

  /// Notify sibling server instances to hot-reload HTML sparse overrides.
  pub async fn publish_invalidation(&self) {
    publish_scope_invalidation(
      self.redis.get(),
      self.instance_id,
      TemplateSlotScope::Html,
      &self.last_warn_timestamp,
    )
    .await;
  }
}

impl HtmlRendererProvider for OverlayHtmlCatalog {
  fn renderer(&self) -> Result<Arc<HtmlRenderer>, String> {
    Ok(Arc::clone(
      &self.snapshot.read().unwrap_or_else(|p| p.into_inner()).effective,
    ))
  }
}

// ─── OverlayMailCatalog ──────────────────────────────────────────────────────

/// Live fail-safe hot-reloading Mail template catalog combining the immutable
/// shipped [`CapturedMailCatalog`] with sparse DB overrides for editable Mail
/// slots (`_layout.html`, `<lang>/_copy.json`, `<lang>/<template>.html`).
pub struct OverlayMailCatalog {
  base: Arc<CapturedMailCatalog>,
  base_hashes: Arc<BTreeMap<String, String>>,
  snapshot: RwLock<OverlaySnapshot<MailTemplateRenderer>>,
  reload_lock: AsyncMutex<()>,
  last_audited_incompatible: RwLock<BTreeMap<String, (String, String)>>,
  redis: OnceLock<Arc<RedisAdapter>>,
  instance_id: Uuid,
  last_warn_timestamp: Arc<AtomicU64>,
}

impl OverlayMailCatalog {
  /// Build a new overlay mail catalog initialized from the immutable release
  /// base (0 active overrides, all editable slots in `System` status).
  pub fn new(base: Arc<CapturedMailCatalog>, instance_id: Uuid) -> Result<Self, String> {
    let base_renderer = Arc::new(MailTemplateRenderer::from_files(&base.files).map_err(|e| e.to_string())?);
    let base_hashes: BTreeMap<String, String> = base.files.iter().map(|(k, v)| (k.clone(), sha256_hex(v))).collect();
    let allowed = allowed_mail_override_slots();
    let diagnostics = default_diagnostics(TemplateSlotScope::Mail, &allowed, &base_hashes);
    Ok(Self {
      snapshot: RwLock::new(OverlaySnapshot {
        effective: base_renderer,
        effective_files: base.files.clone(),
        diagnostics,
      }),
      reload_lock: AsyncMutex::new(()),
      last_audited_incompatible: RwLock::new(BTreeMap::new()),
      base,
      base_hashes: Arc::new(base_hashes),
      redis: OnceLock::new(),
      instance_id,
      last_warn_timestamp: Arc::new(AtomicU64::new(0)),
    })
  }

  /// Attach the Redis adapter once runtime Redis readiness completes.
  pub fn attach_redis(&self, redis: Arc<RedisAdapter>) {
    let _ = self.redis.set(redis);
  }

  pub fn base_files(&self) -> &BTreeMap<String, Vec<u8>> {
    &self.base.files
  }

  pub fn effective_files(&self) -> BTreeMap<String, Vec<u8>> {
    self
      .snapshot
      .read()
      .unwrap_or_else(|p| p.into_inner())
      .effective_files
      .clone()
  }

  pub fn diagnostics(&self) -> Vec<TemplateSlotDiagnostic> {
    let guard = self.snapshot.read().unwrap_or_else(|p| p.into_inner());
    allowed_mail_override_slots()
      .into_iter()
      .filter_map(|slot| guard.diagnostics.get(&slot).cloned())
      .collect()
  }

  /// Strictly compile and smoke-validate a candidate map of sparse Mail
  /// overrides (used by Admin save/import/preview to reject invalid edits upfront).
  pub fn validate_candidate_overrides(
    &self,
    candidate_overrides: &BTreeMap<String, Vec<u8>>,
  ) -> Result<MailTemplateRenderer, String> {
    let mut files = self.base.files.clone();
    for (slot_path, bytes) in candidate_overrides {
      validate_slot_override_bytes(TemplateSlotScope::Mail, slot_path, bytes)?;
      let materialized = materialize_slot_bytes(&self.base.files, slot_path, bytes)?;
      files.insert(slot_path.clone(), materialized);
    }
    let renderer =
      MailTemplateRenderer::from_files_with_defaults(&files, Some(&self.base.files)).map_err(|e| e.to_string())?;
    for slot_path in candidate_overrides.keys() {
      renderer.smoke_validate_slot(slot_path).map_err(|e| e.to_string())?;
    }
    Ok(renderer)
  }

  #[cfg(test)]
  fn apply_overrides_sync(&self, overrides: &[TemplateSlotOverride]) -> Vec<IncompatibleReport> {
    let (next_snapshot, incompatible) = compose_mail_snapshot(&self.base, &self.base_hashes, overrides);
    *self.snapshot.write().unwrap_or_else(|p| p.into_inner()) = next_snapshot;
    incompatible
  }

  /// Reload sparse Mail overrides from PostgreSQL, apply fail-safe composition
  /// off the async executor, atomically swap the live snapshot, and emit
  /// durable audit events for any newly incompatible overrides.
  #[instrument(skip(self, pool), err)]
  pub async fn reload_from_db(&self, pool: &PgPool) -> RepoResult<()> {
    let _reload_guard = self.reload_lock.lock().await;
    self.reload_from_db_locked(pool).await
  }

  async fn reload_from_db_locked(&self, pool: &PgPool) -> RepoResult<()> {
    let repo = PgTemplateSlotOverrideRepository::new(pool.clone());
    let overrides = repo.list_by_scope(TemplateSlotScope::Mail).await?;
    let base = Arc::clone(&self.base);
    let base_hashes = Arc::clone(&self.base_hashes);
    let (next_snapshot, incompatible_raw) =
      tokio::task::spawn_blocking(move || compose_mail_snapshot(&base, &base_hashes, &overrides))
        .await
        .map_err(|e| RepositoryError::Storage(format!("Mail overlay composition task failed: {e}")))?;

    *self.snapshot.write().unwrap_or_else(|p| p.into_inner()) = next_snapshot;
    let incompatible = filter_new_incompatible_reports(&self.last_audited_incompatible, incompatible_raw);
    for item in incompatible {
      record_incompatible_override_audit(
        pool,
        TemplateSlotScope::Mail,
        &item.slot_path,
        &item.override_sha256,
        &item.reason,
      )
      .await;
    }
    Ok(())
  }

  /// Export all editable Mail slots (`system` or `effective`) as a
  /// deterministic `.zip` archive (excludes binary inline assets).
  pub fn export_zip(&self, variant: TemplateSlotExportVariant) -> Result<ExportedTemplateSlotsZip, String> {
    let files = match variant {
      TemplateSlotExportVariant::System => self.base.files.clone(),
      TemplateSlotExportVariant::Effective => self.effective_files(),
    };
    build_template_slots_export_zip(TemplateSlotScope::Mail, variant, &files)
  }

  /// Load system, effective, and raw override UTF-8 contents for one editable Mail slot.
  pub async fn slot_content(&self, pool: &PgPool, slot_path: &str) -> Result<TemplateSlotContentBundle, String> {
    if !is_allowed_override_slot(TemplateSlotScope::Mail, slot_path) {
      return Err(format!("Mail slot `{slot_path}` is not an editable mail template slot"));
    }
    let repo = PgTemplateSlotOverrideRepository::new(pool.clone());
    let db_row = repo
      .get(TemplateSlotScope::Mail, slot_path)
      .await
      .map_err(|e| e.to_string())?;
    let system_bytes = self
      .base
      .files
      .get(slot_path)
      .ok_or_else(|| format!("missing base Mail slot `{slot_path}`"))?;
    let system_content = String::from_utf8(system_bytes.clone())
      .map_err(|_| format!("base Mail slot `{slot_path}` is not valid UTF-8"))?;
    let (effective_content, diagnostic) = {
      let guard = self.snapshot.read().unwrap_or_else(|p| p.into_inner());
      let eff_bytes = guard
        .effective_files
        .get(slot_path)
        .ok_or_else(|| format!("missing effective Mail slot `{slot_path}`"))?;
      let eff_text = String::from_utf8(eff_bytes.clone())
        .map_err(|_| format!("effective Mail slot `{slot_path}` is not valid UTF-8"))?;
      let diag = guard
        .diagnostics
        .get(slot_path)
        .cloned()
        .ok_or_else(|| format!("missing diagnostic for Mail slot `{slot_path}`"))?;
      (eff_text, diag)
    };
    let override_content = match db_row {
      Some(row) => Some(String::from_utf8_lossy(&row.content_bytes).into_owned()),
      None => None,
    };
    Ok(TemplateSlotContentBundle {
      diagnostic,
      system_content,
      effective_content,
      override_content,
    })
  }

  /// Strictly validate and persist a single Mail sparse override (auto-deleting
  /// if equivalent to system default), hot-reload, and publish Redis invalidation.
  pub async fn upsert_override(
    &self,
    pool: &PgPool,
    slot_path: &str,
    content: &str,
    updated_by: Option<Uuid>,
  ) -> Result<(TemplateSlotDiagnostic, bool), String> {
    let bytes = content.as_bytes();
    validate_slot_override_bytes(TemplateSlotScope::Mail, slot_path, bytes)?;

    let (diagnostic, reset_to_default) = {
      let _guard = self.reload_lock.lock().await;
      let repo = PgTemplateSlotOverrideRepository::new(pool.clone());
      let existing_rows = repo
        .list_by_scope(TemplateSlotScope::Mail)
        .await
        .map_err(|e| e.to_string())?;
      let mut candidate_map = active_override_bytes_map(&self.diagnostics(), &existing_rows);
      let equivalent = is_equivalent_to_system_default(&self.base.files, slot_path, bytes);
      if equivalent {
        candidate_map.remove(slot_path);
      } else {
        candidate_map.insert(slot_path.to_owned(), bytes.to_vec());
      }

      let base = Arc::clone(&self.base);
      let candidate_for_check = candidate_map;
      tokio::task::spawn_blocking(move || {
        let mut files = base.files.clone();
        for (slot, data) in &candidate_for_check {
          validate_slot_override_bytes(TemplateSlotScope::Mail, slot, data)?;
          let materialized = materialize_slot_bytes(&base.files, slot, data)?;
          files.insert(slot.clone(), materialized);
        }
        let renderer =
          MailTemplateRenderer::from_files_with_defaults(&files, Some(&base.files)).map_err(|e| e.to_string())?;
        for slot in candidate_for_check.keys() {
          renderer.smoke_validate_slot(slot).map_err(|e| e.to_string())?;
        }
        Ok::<(), String>(())
      })
      .await
      .map_err(|e| format!("Mail validation task failed: {e}"))??;

      if equivalent {
        repo
          .delete(TemplateSlotScope::Mail, slot_path)
          .await
          .map_err(|e| e.to_string())?;
      } else {
        repo
          .upsert(&TemplateSlotOverrideUpsert {
            scope: TemplateSlotScope::Mail,
            slot_path: slot_path.to_owned(),
            content_bytes: bytes.to_vec(),
            sha256: sha256_hex(bytes),
            updated_by,
          })
          .await
          .map_err(|e| e.to_string())?;
      }
      self.reload_from_db_locked(pool).await.map_err(|e| e.to_string())?;
      let diag = self
        .diagnostics()
        .into_iter()
        .find(|d| d.slot_path == slot_path)
        .ok_or_else(|| format!("missing diagnostic for `{slot_path}`"))?;
      (diag, equivalent)
    };

    self.publish_invalidation().await;
    Ok((diagnostic, reset_to_default))
  }

  /// Transactionally import a sparse `.zip` of Mail slot overrides, skipping
  /// files equivalent to system defaults (and deleting pre-existing overrides
  /// reverted back to defaults), rejecting unknown/locked/invalid files
  /// fail-closed before commit.
  pub async fn import_overrides_zip(
    &self,
    pool: &PgPool,
    zip_bytes: &[u8],
    updated_by: Option<Uuid>,
  ) -> Result<TemplateSlotZipImportSummary, String> {
    let zip_owned = zip_bytes.to_vec();
    let parsed =
      tokio::task::spawn_blocking(move || parse_template_slots_import_zip(TemplateSlotScope::Mail, &zip_owned))
        .await
        .map_err(|e| format!("Mail ZIP parse task failed: {e}"))??;

    let summary = {
      let _guard = self.reload_lock.lock().await;
      let repo = PgTemplateSlotOverrideRepository::new(pool.clone());
      let existing_rows = repo
        .list_by_scope(TemplateSlotScope::Mail)
        .await
        .map_err(|e| e.to_string())?;
      let existing_keys: std::collections::BTreeSet<String> =
        existing_rows.iter().map(|r| r.slot_path.clone()).collect();
      let mut candidate_map = active_override_bytes_map(&self.diagnostics(), &existing_rows);

      let mut upserts = Vec::new();
      let mut deletes = Vec::new();
      let mut skipped_unchanged_count = 0usize;

      for (slot_path, bytes) in parsed {
        if is_equivalent_to_system_default(&self.base.files, &slot_path, &bytes) {
          candidate_map.remove(&slot_path);
          if existing_keys.contains(&slot_path) {
            deletes.push(slot_path);
          } else {
            skipped_unchanged_count += 1;
          }
        } else {
          candidate_map.insert(slot_path.clone(), bytes.clone());
          upserts.push(TemplateSlotOverrideUpsert {
            scope: TemplateSlotScope::Mail,
            slot_path,
            sha256: sha256_hex(&bytes),
            content_bytes: bytes,
            updated_by,
          });
        }
      }

      let base = Arc::clone(&self.base);
      let candidate_for_check = candidate_map;
      tokio::task::spawn_blocking(move || {
        let mut files = base.files.clone();
        for (slot, data) in &candidate_for_check {
          validate_slot_override_bytes(TemplateSlotScope::Mail, slot, data)?;
          let materialized = materialize_slot_bytes(&base.files, slot, data)?;
          files.insert(slot.clone(), materialized);
        }
        let renderer =
          MailTemplateRenderer::from_files_with_defaults(&files, Some(&base.files)).map_err(|e| e.to_string())?;
        for slot in candidate_for_check.keys() {
          renderer.smoke_validate_slot(slot).map_err(|e| e.to_string())?;
        }
        Ok::<(), String>(())
      })
      .await
      .map_err(|e| format!("Mail ZIP validation task failed: {e}"))??;

      if !upserts.is_empty() || !deletes.is_empty() {
        repo
          .apply_batch(TemplateSlotScope::Mail, &upserts, &deletes)
          .await
          .map_err(|e| e.to_string())?;
      }
      self.reload_from_db_locked(pool).await.map_err(|e| e.to_string())?;
      let active_override_count = self
        .diagnostics()
        .iter()
        .filter(|d| d.status == TemplateSlotStatus::Overridden)
        .count();
      TemplateSlotZipImportSummary {
        imported_count: upserts.len(),
        skipped_unchanged_count,
        deleted_count: deletes.len(),
        active_override_count,
        imported_slots: upserts.into_iter().map(|u| u.slot_path).collect(),
        deleted_slots: deletes,
      }
    };

    if summary.imported_count > 0 || summary.deleted_count > 0 {
      self.publish_invalidation().await;
    }
    Ok(summary)
  }

  /// Delete one Mail sparse override, hot-reload, and publish Redis invalidation.
  pub async fn reset_override(&self, pool: &PgPool, slot_path: &str) -> Result<(TemplateSlotDiagnostic, bool), String> {
    if !is_allowed_override_slot(TemplateSlotScope::Mail, slot_path) {
      return Err(format!("Mail slot `{slot_path}` is not an editable mail template slot"));
    }
    let (diag, removed) = {
      let _guard = self.reload_lock.lock().await;
      let repo = PgTemplateSlotOverrideRepository::new(pool.clone());
      let removed = repo
        .delete(TemplateSlotScope::Mail, slot_path)
        .await
        .map_err(|e| e.to_string())?;
      self.reload_from_db_locked(pool).await.map_err(|e| e.to_string())?;
      let diag = self
        .diagnostics()
        .into_iter()
        .find(|d| d.slot_path == slot_path)
        .ok_or_else(|| format!("missing diagnostic for `{slot_path}`"))?;
      (diag, removed)
    };
    if removed {
      self.publish_invalidation().await;
    }
    Ok((diag, removed))
  }

  /// Delete all Mail sparse overrides, hot-reload, and publish Redis invalidation.
  pub async fn reset_all_overrides(&self, pool: &PgPool) -> Result<u64, String> {
    let deleted = {
      let _guard = self.reload_lock.lock().await;
      let repo = PgTemplateSlotOverrideRepository::new(pool.clone());
      let deleted = repo
        .delete_all(TemplateSlotScope::Mail)
        .await
        .map_err(|e| e.to_string())?;
      self.reload_from_db_locked(pool).await.map_err(|e| e.to_string())?;
      deleted
    };
    if deleted > 0 {
      self.publish_invalidation().await;
    }
    Ok(deleted)
  }

  /// Compile a non-persistent candidate [`MailTemplateRenderer`] applying an
  /// optional draft edit on top of the current active overrides.
  pub async fn build_candidate_renderer_for_slot(
    &self,
    pool: &PgPool,
    slot_path: &str,
    draft_content: Option<&str>,
  ) -> Result<Arc<MailTemplateRenderer>, String> {
    if !is_allowed_override_slot(TemplateSlotScope::Mail, slot_path) {
      return Err(format!("Mail slot `{slot_path}` is not an editable mail template slot"));
    }
    let Some(draft) = draft_content else {
      return Ok(self.renderer());
    };
    let repo = PgTemplateSlotOverrideRepository::new(pool.clone());
    let existing_rows = repo
      .list_by_scope(TemplateSlotScope::Mail)
      .await
      .map_err(|e| e.to_string())?;
    let mut candidate_map = active_override_bytes_map(&self.diagnostics(), &existing_rows);
    candidate_map.insert(slot_path.to_owned(), draft.as_bytes().to_vec());
    let base = Arc::clone(&self.base);
    let renderer = tokio::task::spawn_blocking(move || {
      let mut files = base.files.clone();
      for (slot, data) in &candidate_map {
        validate_slot_override_bytes(TemplateSlotScope::Mail, slot, data)?;
        let materialized = materialize_slot_bytes(&base.files, slot, data)?;
        files.insert(slot.clone(), materialized);
      }
      let renderer =
        MailTemplateRenderer::from_files_with_defaults(&files, Some(&base.files)).map_err(|e| e.to_string())?;
      for slot in candidate_map.keys() {
        renderer.smoke_validate_slot(slot).map_err(|e| e.to_string())?;
      }
      Ok::<MailTemplateRenderer, String>(renderer)
    })
    .await
    .map_err(|e| format!("Mail preview compilation failed: {e}"))??;
    Ok(Arc::new(renderer))
  }

  /// Compile a non-persistent draft (or effective overlay) for an editable Mail
  /// slot and render deterministic sample output (`subject`, `html`, `text`).
  /// Inlines `cid:` assets as `data:` URIs in the preview HTML so sandboxed
  /// `<iframe sandbox="" srcDoc={...} />` views render cleanly without console
  /// errors.
  pub async fn preview_slot(
    &self,
    pool: &PgPool,
    slot_path: &str,
    draft_content: Option<&str>,
    locale: Option<&str>,
  ) -> MailSlotPreviewResult {
    let renderer = match self
      .build_candidate_renderer_for_slot(pool, slot_path, draft_content)
      .await
    {
      Ok(r) => r,
      Err(err) => {
        return MailSlotPreviewResult {
          valid: false,
          error: Some(err),
          subject: None,
          html: None,
          text: None,
        };
      }
    };
    let slot_owned = slot_path.to_owned();
    let locale_owned = locale.map(ToOwned::to_owned);
    match tokio::task::spawn_blocking(move || {
      let rendered = renderer.render_sample_for_slot(&slot_owned, locale_owned.as_deref())?;
      let html = inline_mail_preview_assets(rendered.html, &renderer.assets);
      Ok::<(String, String, String), myoxus_application::ports::PortError>((rendered.subject, html, rendered.text))
    })
    .await
    {
      Ok(Ok((subject, html, text))) => MailSlotPreviewResult {
        valid: true,
        error: None,
        subject: Some(subject),
        html: Some(html),
        text: Some(text),
      },
      Ok(Err(err)) => MailSlotPreviewResult {
        valid: false,
        error: Some(err.to_string()),
        subject: None,
        html: None,
        text: None,
      },
      Err(err) => MailSlotPreviewResult {
        valid: false,
        error: Some(format!("Mail preview render failed: {err}")),
        subject: None,
        html: None,
        text: None,
      },
    }
  }

  /// Notify sibling server instances to hot-reload Mail sparse overrides.
  pub async fn publish_invalidation(&self) {
    publish_scope_invalidation(
      self.redis.get(),
      self.instance_id,
      TemplateSlotScope::Mail,
      &self.last_warn_timestamp,
    )
    .await;
  }
}

impl MailTemplateProvider for OverlayMailCatalog {
  fn renderer(&self) -> Arc<MailTemplateRenderer> {
    Arc::clone(&self.snapshot.read().unwrap_or_else(|p| p.into_inner()).effective)
  }
}

// ─── Redis Pub/Sub Hot-Reload Subscriber ─────────────────────────────────────

/// Spawn a background Redis Pub/Sub subscriber on
/// [`TEMPLATE_SLOT_OVERRIDE_INVALIDATE_CHANNEL`] that hot-reloads the affected
/// overlay catalog from PostgreSQL whenever another instance saves or resets a
/// sparse override.
///
/// After any connection or subscription failure, sets `needs_reconnect_reload`
/// and reloads both scopes **after** `SUBSCRIBE` succeeds so no invalidations
/// are missed during the reconnect window and PostgreSQL is never hammered
/// while Redis is unavailable. Exits cleanly when `shutdown_rx` signals `true`.
pub fn start_template_slot_override_subscriber(
  pool: PgPool,
  html_catalog: Arc<OverlayHtmlCatalog>,
  mail_catalog: Arc<OverlayMailCatalog>,
  redis: Arc<RedisAdapter>,
  instance_id: Uuid,
  mut shutdown_rx: watch::Receiver<bool>,
) -> (JoinHandle<()>, oneshot::Receiver<()>) {
  let local_instance = instance_id.to_string();
  let (ready_tx, ready_rx) = oneshot::channel::<()>();
  let mut ready_tx = Some(ready_tx);

  let handle = tokio::spawn(async move {
    info!(
      channel = TEMPLATE_SLOT_OVERRIDE_INVALIDATE_CHANNEL,
      instance_id = %instance_id,
      "starting template slot override invalidation subscriber"
    );

    let mut backoff_secs: u64 = 1;
    let mut needs_reconnect_reload = false;

    loop {
      if *shutdown_rx.borrow() {
        info!("template slot override invalidation subscriber shutting down");
        return;
      }

      match redis.open_pubsub().await {
        Ok(mut pubsub) => {
          if let Err(e) = pubsub.subscribe(TEMPLATE_SLOT_OVERRIDE_INVALIDATE_CHANNEL).await {
            error!(
              error = %e,
              backoff_secs,
              "failed to subscribe to template slot override invalidation channel — retrying"
            );
            needs_reconnect_reload = true;
          } else {
            info!(
              channel = TEMPLATE_SLOT_OVERRIDE_INVALIDATE_CHANNEL,
              "subscribed to template slot override invalidation channel"
            );
            if std::mem::take(&mut needs_reconnect_reload) {
              info!("reloading HTML and Mail template slot overrides after Redis resubscribe");
              if let Err(e) = html_catalog.reload_from_db(&pool).await {
                warn!(error = %e, "failed to reload HTML template slot overrides after resubscribe");
              }
              if let Err(e) = mail_catalog.reload_from_db(&pool).await {
                warn!(error = %e, "failed to reload Mail template slot overrides after resubscribe");
              }
            }
            if let Some(tx) = ready_tx.take() {
              let _ = tx.send(());
            }
            backoff_secs = 1;

            let mut stream = pubsub.on_message();
            loop {
              use futures_util::StreamExt;
              let msg = tokio::select! {
                res = shutdown_rx.changed() => {
                  if res.is_err() || *shutdown_rx.borrow() {
                    info!("template slot override invalidation subscriber shutting down");
                    return;
                  }
                  continue;
                }
                next = stream.next() => next,
              };
              match msg {
                Some(msg) => {
                  let payload: String = match msg.get_payload() {
                    Ok(p) => p,
                    Err(e) => {
                      warn!(error = %e, "invalid template slot override invalidation payload");
                      continue;
                    }
                  };
                  let message: TemplateSlotOverrideInvalidationMessage = match serde_json::from_str(&payload) {
                    Ok(m) => m,
                    Err(e) => {
                      warn!(error = %e, "malformed template slot override invalidation JSON");
                      continue;
                    }
                  };
                  if message.source == local_instance {
                    trace!("skipping self-originated template slot override invalidation");
                    continue;
                  }
                  info!(
                    scope = %message.scope,
                    source = %message.source,
                    "received cross-instance template slot override invalidation"
                  );
                  match message.scope {
                    TemplateSlotScope::Html => {
                      if let Err(e) = html_catalog.reload_from_db(&pool).await {
                        warn!(error = %e, "failed to reload HTML template slot overrides after invalidation");
                      }
                    }
                    TemplateSlotScope::Mail => {
                      if let Err(e) = mail_catalog.reload_from_db(&pool).await {
                        warn!(error = %e, "failed to reload Mail template slot overrides after invalidation");
                      }
                    }
                  }
                }
                None => {
                  warn!("template slot override invalidation stream ended — reconnecting with backoff");
                  needs_reconnect_reload = true;
                  break;
                }
              }
            }
          }
        }
        Err(e) => {
          error!(
            error = %e,
            backoff_secs,
            "redis pubsub connection failed for template slot overrides — retrying"
          );
          needs_reconnect_reload = true;
        }
      }

      tokio::select! {
        res = shutdown_rx.changed() => {
          if res.is_err() || *shutdown_rx.borrow() {
            info!("template slot override invalidation subscriber shutting down during reconnect backoff");
            return;
          }
        }
        _ = tokio::time::sleep(Duration::from_secs(backoff_secs)) => {}
      }
      backoff_secs = (backoff_secs * 2).min(MAX_BACKOFF_SECS);
    }
  });

  (handle, ready_rx)
}

#[cfg(test)]
mod tests {
  use super::*;
  use chrono::Utc;
  use std::path::Path;

  fn load_base_html() -> Arc<CapturedHtmlCatalog> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates");
    let bundle = crate::feature_bundles::capture_feature_source(&root, "features/html-templates/manifest.yaml")
      .expect("capture base HTML bundle");
    Arc::new(bundle.html_catalogs["html.catalog"].clone())
  }

  fn load_base_mail() -> Arc<CapturedMailCatalog> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates");
    let bundle = crate::feature_bundles::capture_feature_source(&root, "features/mail-templates/manifest.yaml")
      .expect("capture base Mail bundle");
    Arc::new(bundle.mail_catalogs["mail.catalog"].clone())
  }

  fn make_override(scope: TemplateSlotScope, slot_path: &str, bytes: &[u8]) -> TemplateSlotOverride {
    TemplateSlotOverride {
      scope,
      slot_path: slot_path.to_owned(),
      content_bytes: bytes.to_vec(),
      sha256: sha256_hex(bytes),
      updated_by: None,
      updated_at: Utc::now(),
    }
  }

  #[test]
  fn html_overlay_applies_valid_sparse_overrides_falls_back_on_broken_tera_and_blocks_locked_slots() {
    let base = load_base_html();
    let overlay = OverlayHtmlCatalog::new(base.clone(), Uuid::new_v4()).expect("init html overlay");
    let stock_renderer = overlay.renderer().expect("stock html renderer");
    let stock_hash = stock_renderer.content_hash().to_owned();
    let stock_oauth_js = stock_renderer.mcp_oauth_js().to_owned();
    assert!(
      overlay
        .diagnostics()
        .iter()
        .all(|d| d.status == TemplateSlotStatus::System)
    );

    // 1. Valid CSS + sparse locale override updates renderer, content_hash, and renderer_version.
    let mut custom_css = base.files["assets/public.css"].clone();
    custom_css.extend_from_slice(b"\n/* custom-ut10-brand */\n");
    let sparse_de = br#"{"contents":"Inhaltsverzeichnis Custom"}"#;
    let broken_tera = b"{% if unclosed_branch %}broken";
    let locked_attempt = b"alert('pwned');";

    let incompatible = overlay.apply_overrides_sync(&[
      make_override(TemplateSlotScope::Html, "assets/public.css", &custom_css),
      make_override(TemplateSlotScope::Html, "i18n/de.json", sparse_de),
      make_override(TemplateSlotScope::Html, "rsvp_page.html.tera", broken_tera),
      make_override(TemplateSlotScope::Html, "assets/mcp-oauth.js", locked_attempt),
      make_override(TemplateSlotScope::Html, "mcp_oauth.html.tera", b"tampered"),
      make_override(TemplateSlotScope::Html, "assets/public.js", locked_attempt),
      make_override(TemplateSlotScope::Html, "i18n/mcp_oauth/en.json", b"{}"),
    ]);

    // 1 broken standard slot + 4 disallowed locked slots rejected fail-safe without aborting.
    assert_eq!(incompatible.len(), 5);
    let updated = overlay.renderer().expect("updated html renderer");
    assert_ne!(updated.content_hash(), stock_hash);
    assert_ne!(updated.renderer_version("1"), stock_renderer.renderer_version("1"));
    assert!(updated.public_css().contains("custom-ut10-brand"));
    // Locked OAuth JS stays 100% untouched.
    assert_eq!(updated.mcp_oauth_js(), stock_oauth_js);

    // effective_files() materializes complete merged JSON so exporting `?variant=effective`
    // yields a self-contained catalog that compiles cleanly via `from_files`.
    let effective_files = overlay.effective_files();
    assert!(HtmlRenderer::from_files(effective_files.clone()).is_ok());
    let merged_de: serde_json::Value = serde_json::from_slice(&effective_files["i18n/de.json"]).unwrap();
    assert_eq!(merged_de["contents"], "Inhaltsverzeichnis Custom");
    assert!(merged_de["footer"].is_string());

    let diags = overlay.diagnostics();
    assert_eq!(
      diags
        .iter()
        .find(|d| d.slot_path == "assets/public.css")
        .unwrap()
        .status,
      TemplateSlotStatus::Overridden
    );
    assert_eq!(
      diags.iter().find(|d| d.slot_path == "i18n/de.json").unwrap().status,
      TemplateSlotStatus::Overridden
    );
    let rsvp_diag = diags.iter().find(|d| d.slot_path == "rsvp_page.html.tera").unwrap();
    assert_eq!(rsvp_diag.status, TemplateSlotStatus::Incompatible);
    assert!(rsvp_diag.incompatibility_reason.is_some());

    // Strict validation rejects locked slots, broken Tera, and `@import` CSS upfront.
    let mut bad = BTreeMap::new();
    bad.insert("mcp_oauth.html.tera".into(), b"bad".to_vec());
    assert!(overlay.validate_candidate_overrides(&bad).is_err());

    let mut bad_css = BTreeMap::new();
    bad_css.insert(
      "assets/public.css".into(),
      b"@import url('https://evil.invalid/x.css');".to_vec(),
    );
    assert!(overlay.validate_candidate_overrides(&bad_css).is_err());
  }

  #[test]
  fn mail_overlay_applies_valid_overrides_merges_sparse_copy_and_falls_back_on_broken_tera() {
    let base = load_base_mail();
    let overlay = OverlayMailCatalog::new(base.clone(), Uuid::new_v4()).expect("init mail overlay");
    let stock_rendered = overlay
      .renderer()
      .render_sample_for_slot("de/verify-email.html", Some("de"))
      .expect("stock mail sample");
    assert!(!stock_rendered.html.contains("UT10-CUSTOM-BANNER"));

    let orig_verify = String::from_utf8(base.files["de/verify-email.html"].clone()).unwrap();
    let custom_verify = orig_verify.replacen(
      "{% endblock introduction %}",
      " UT10-CUSTOM-BANNER{% endblock introduction %}",
      1,
    );
    assert_ne!(custom_verify, orig_verify);
    let sparse_de_copy = br#"{"footer":"Custom UT10 Footer","roles":{"Admin":"Systemadmin"}}"#;
    let broken_welcome =
      b"{% extends \"_layout.html\" %}{% block body %}{{ missing_filter | unknown_ut10_filter }}{% endblock %}";

    let incompatible = overlay.apply_overrides_sync(&[
      make_override(
        TemplateSlotScope::Mail,
        "de/verify-email.html",
        custom_verify.as_bytes(),
      ),
      make_override(TemplateSlotScope::Mail, "de/_copy.json", sparse_de_copy),
      make_override(TemplateSlotScope::Mail, "en/welcome.html", broken_welcome),
      make_override(TemplateSlotScope::Mail, "assets/product-mark.png", b"not-allowed"),
    ]);

    assert_eq!(incompatible.len(), 2);
    let updated_renderer = overlay.renderer();
    let verify_rendered = updated_renderer
      .render_sample_for_slot("de/verify-email.html", Some("de"))
      .expect("overridden verify-email renders");
    assert!(verify_rendered.html.contains("UT10-CUSTOM-BANNER"));
    assert!(verify_rendered.html.contains("Custom UT10 Footer"));
    // Role-bearing templates exercise copy.roles cleanly with "role": "Admin".
    let role_rendered = updated_renderer
      .render_sample_for_slot("de/role-changed.html", Some("de"))
      .expect("role-changed mail renders");
    assert!(role_rendered.html.contains("Systemadmin"));
    // effective_files() stores complete merged JSON compilable directly via `from_files`.
    let effective_files = overlay.effective_files();
    assert!(MailTemplateRenderer::from_files(&effective_files).is_ok());
    let merged_copy: serde_json::Value = serde_json::from_slice(&effective_files["de/_copy.json"]).unwrap();
    assert_eq!(merged_copy["footer"], "Custom UT10 Footer");
    assert_eq!(merged_copy["roles"]["Admin"], "Systemadmin");
    assert!(merged_copy["keyFallback"].is_string());

    // Broken en/welcome.html fell back cleanly to release default.
    let welcome_rendered = updated_renderer
      .render_sample_for_slot("en/welcome.html", Some("en"))
      .expect("broken welcome falls back cleanly to system default");
    assert!(!welcome_rendered.subject.is_empty());

    let diags = overlay.diagnostics();
    assert_eq!(
      diags
        .iter()
        .find(|d| d.slot_path == "de/verify-email.html")
        .unwrap()
        .status,
      TemplateSlotStatus::Overridden
    );
    assert_eq!(
      diags.iter().find(|d| d.slot_path == "de/_copy.json").unwrap().status,
      TemplateSlotStatus::Overridden
    );
    let welcome_diag = diags.iter().find(|d| d.slot_path == "en/welcome.html").unwrap();
    assert_eq!(welcome_diag.status, TemplateSlotStatus::Incompatible);
    assert!(welcome_diag.incompatibility_reason.is_some());

    // Malformed `_copy.json` overrides fail closed upfront.
    for bad_json in [
      br#"{"roles":"bad"}"#.as_slice(),
      br#"{"roles":{"Admin":42}}"#.as_slice(),
      br#"{"roles":{"Admin":""}}"#.as_slice(),
      br#"{"extra":[1,2,3]}"#.as_slice(),
    ] {
      let mut bad = BTreeMap::new();
      bad.insert("de/_copy.json".into(), bad_json.to_vec());
      assert!(
        overlay.validate_candidate_overrides(&bad).is_err(),
        "malformed _copy.json `{}` must fail closed",
        String::from_utf8_lossy(bad_json)
      );
    }

    // Co-dependent overrides (`_layout.html` adding a new block + child using `super()`)
    // succeed together via happy-path combined compilation.
    let custom_layout = String::from_utf8(base.files["_layout.html"].clone()).unwrap().replacen(
      "{{ copy.footer }}",
      "{% block ut10_custom_footer %}{{ copy.footer }}{% endblock ut10_custom_footer %}",
      1,
    );
    let custom_child = format!(
      "{}\n{{% block ut10_custom_footer %}}{{{{ super() }}}} — CO-DEP-OK{{% endblock ut10_custom_footer %}}",
      String::from_utf8(base.files["de/verify-email.html"].clone()).unwrap()
    );
    let codep_incompatible = overlay.apply_overrides_sync(&[
      make_override(TemplateSlotScope::Mail, "_layout.html", custom_layout.as_bytes()),
      make_override(TemplateSlotScope::Mail, "de/verify-email.html", custom_child.as_bytes()),
    ]);
    assert!(codep_incompatible.is_empty());
    assert!(
      overlay
        .renderer()
        .render_sample_for_slot("de/verify-email.html", Some("de"))
        .expect("co-dependent layout+child render")
        .html
        .contains("CO-DEP-OK")
    );
  }
}
