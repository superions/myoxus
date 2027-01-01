// SPDX-License-Identifier: AGPL-3.0-or-later
//! Zero-bloat system-metadata reconciliation and fail-safe engine verification
//! for bundled PDF export templates.
//!
//! On every server startup we ensure that `pdf_templates` carries one
//! lightweight metadata row for each of the seven bundled system slugs so
//! existing foreign keys (`pdf_workspace_template_assignments`,
//! `pdf_export_settings`, `branding_profiles`) remain intact:
//!
//! | Slug                     | Purpose                                                    |
//! |--------------------------|------------------------------------------------------------|
//! | `default`                | Neutral baseline used when no other template is selected   |
//! | `report`                 | Branded report with cover page, TOC, brand-and-page footer |
//! | `letter`                 | DIN-5008 Form B correspondence template (German default)   |
//! | `myoxus-doc`             | Long-form documentation based on pinned ilm                |
//! | `presentation-clean`     | Simple-based presentation template                         |
//! | `presentation-focus`     | Metropolis-based presentation template                     |
//! | `presentation-navigator` | Dewdrop-based presentation template                        |
//!
//! Bundle `.typ`/i18n/vendored bytes are served directly from the in-memory
//! [`CapturedPdfCatalog`]. Reconciliation writes **zero** `pdf_template_files`
//! rows and **zero** blobs, and deletes any obsolete legacy `pdf_template_files`
//! rows belonging to system rows (`created_by IS NULL`) so upgraded deployments
//! reclaim old system PDF blobs through normal blob GC.
//!
//! ## Fail-safe engine verification
//!
//! System templates fail closed if missing or incompatible with the embedded
//! Typst renderer (`TYPST_ENGINE_VERSION`). Administrator-uploaded custom
//! templates (`created_by IS NOT NULL` or custom UUIDs) are **fail-safe**:
//! engine mismatches log a warning + durable audit event and surface as
//! incompatible in Admin UI without aborting server startup.

use std::sync::Arc;

use sqlx::{PgPool, Row};
use tracing::{debug, info, instrument, warn};
use uuid::Uuid;

use myoxus_application::feature_bundle::{CapturedPdfBundle, CapturedPdfCatalog};
use myoxus_domain::audit::{AuditActor, AuditCategory, AuditEvent, AuditLogStore, AuditTarget};
use myoxus_domain::entities::PdfTemplate;
use myoxus_domain::pdf_template_manifest::check_manifest_json_engine_compatibility;
use myoxus_domain::repositories::{PdfTemplateRepository, RepositoryError};
use myoxus_pdf_export::template_v2::TYPST_ENGINE_VERSION;

use crate::audit::PgAuditLogStore;
use crate::pdf_export::registry::is_system_pdf_template_row;

/// Stable UUIDv5 namespace for system-seeded PDF templates.
///
/// Namespacing the IDs makes the seed deterministic across cold starts: the
/// `default` template always receives the same UUID even if its row has
/// never been inserted before. Useful for tests and for cross-instance
/// invariants (e.g. workspace assignment defaults).
const SYSTEM_TEMPLATE_NS: Uuid = uuid::uuid!("c8e1d720-9a6c-4f10-bfa3-2f9a4c1e5b00");

/// Stable slugs of every system-seeded template, in deterministic order.
pub const SYSTEM_TEMPLATE_SLUGS: &[&str] = &[
  "default",
  "report",
  "letter",
  "myoxus-doc",
  "presentation-clean",
  "presentation-focus",
  "presentation-navigator",
];

/// Compute the stable UUID a system template will be inserted with.
pub fn system_template_id(slug: &str) -> Uuid {
  Uuid::new_v5(&SYSTEM_TEMPLATE_NS, slug.as_bytes())
}

/// One administrator-owned PDF template that targets an incompatible Typst
/// engine line and is running in fail-safe mode until migrated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IncompatibleAdminPdfTemplate {
  pub id: Uuid,
  pub slug: String,
  pub reason: String,
}

/// Outcome of [`verify_active_pdf_template_engines`].
///
/// System templates always fail closed via `Err`; incompatible Admin-uploaded
/// templates are reported here without blocking server startup.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PdfTemplateEngineVerificationReport {
  pub incompatible_admin_templates: Vec<IncompatibleAdminPdfTemplate>,
}

/// Idempotently assign the active bundled `default` template to every active
/// workspace that does not have it yet.
#[instrument(skip(pool), err)]
pub async fn ensure_default_pdf_template_assignments(pool: &PgPool) -> Result<u64, RepositoryError> {
  let result = sqlx::query(
    r#"
    INSERT INTO pdf_workspace_template_assignments (
      workspace_id,
      template_id,
      is_default,
      assigned_by,
      assigned_at
    )
    SELECT
      workspace.id,
      template.id,
      NOT EXISTS (
        SELECT 1
          FROM pdf_workspace_template_assignments existing_default
         WHERE existing_default.workspace_id = workspace.id
           AND existing_default.is_default = TRUE
      ),
      actor.user_id,
      now()
      FROM workspaces workspace
      JOIN pdf_templates template
        ON template.slug = 'default'
       AND template.deleted_at IS NULL
      CROSS JOIN LATERAL (
        SELECT COALESCE(
          workspace.created_by_user_id,
          workspace.owner_user_id,
          (
            SELECT membership.user_id
              FROM workspace_memberships membership
             WHERE membership.workspace_id = workspace.id
               AND membership.status = 'Accepted'
             ORDER BY
               CASE membership.role
                 WHEN 'Owner' THEN 0
                 WHEN 'Admin' THEN 1
                 ELSE 2
               END,
               membership.joined_at,
               membership.user_id
             LIMIT 1
          )
        ) AS user_id
      ) actor
      WHERE workspace.lifecycle_state = 'active'
        AND workspace.deleted_at IS NULL
       AND actor.user_id IS NOT NULL
       AND NOT EXISTS (
         SELECT 1
           FROM pdf_workspace_template_assignments existing
          WHERE existing.workspace_id = workspace.id
            AND existing.template_id = template.id
       )
    ON CONFLICT (workspace_id, template_id) DO NOTHING
    "#,
  )
  .execute(pool)
  .await
  .map_err(|error| RepositoryError::Storage(error.to_string()))?;

  let inserted = result.rows_affected();
  info!(inserted, "default PDF template workspace assignment repair complete");
  Ok(inserted)
}

fn validate_system_catalog(system_catalog: &CapturedPdfCatalog) -> Result<Vec<&CapturedPdfBundle>, RepositoryError> {
  let mut ordered = Vec::with_capacity(SYSTEM_TEMPLATE_SLUGS.len());
  for &slug in SYSTEM_TEMPLATE_SLUGS {
    let bundle = system_catalog.get(slug).ok_or_else(|| {
      RepositoryError::Storage(format!("system PDF template catalog is missing required slug `{slug}`"))
    })?;
    if bundle.slug != slug || bundle.manifest.id != slug {
      return Err(RepositoryError::Storage(format!(
        "system PDF template `{slug}` has mismatched manifest identity `{}`",
        bundle.manifest.id
      )));
    }
    bundle
      .manifest
      .validate_package_metadata()
      .and_then(|_| bundle.manifest.validate_locale())
      .and_then(|_| bundle.manifest.validate_engine_compatibility(TYPST_ENGINE_VERSION))
      .map_err(|err| RepositoryError::Storage(format!("system PDF template `{slug}` invalid: {err}")))?;
    ordered.push(bundle);
  }
  Ok(ordered)
}

/// Idempotently reconcile the 7 lightweight `pdf_templates` metadata rows
/// against `system_catalog` and purge any obsolete legacy `pdf_template_files`
/// rows belonging to system rows (`created_by IS NULL`).
///
/// Writes **zero** `pdf_template_files` rows and **zero** blobs. Admin-owned
/// overrides (`created_by IS NOT NULL` or custom UUID) and newer system
/// versions are preserved untouched.
///
/// Returns the number of system templates whose metadata row was inserted or
/// updated (or had legacy `pdf_template_files` purged).
#[instrument(skip(repo, pool, system_catalog), err)]
pub async fn reconcile_system_pdf_templates(
  repo: Arc<dyn PdfTemplateRepository>,
  pool: &PgPool,
  system_catalog: &CapturedPdfCatalog,
) -> Result<usize, RepositoryError> {
  let bundles = validate_system_catalog(system_catalog)?;
  let mut changed = 0usize;

  for bundle in bundles {
    if reconcile_one_system_template(repo.as_ref(), pool, bundle).await? {
      changed += 1;
    } else {
      debug!(slug = %bundle.slug, "system pdf template metadata already current");
    }
  }

  // Clean up any leftover legacy `pdf_template_files` rows tied to soft-deleted
  // or historical system rows so `created_by IS NULL` owns zero DB file rows.
  let purged = sqlx::query(
    r#"
    DELETE FROM pdf_template_files f
     USING pdf_templates t
     WHERE f.template_id = t.id
       AND t.created_by IS NULL
    "#,
  )
  .execute(pool)
  .await
  .map_err(|e| RepositoryError::Storage(e.to_string()))?
  .rows_affected();
  if purged > 0 {
    info!(purged, "purged legacy system pdf_template_files rows");
  }

  info!(
    changed,
    total = SYSTEM_TEMPLATE_SLUGS.len(),
    "system pdf template metadata reconciliation complete"
  );
  Ok(changed)
}

async fn reconcile_one_system_template(
  repo: &dyn PdfTemplateRepository,
  pool: &PgPool,
  bundle: &CapturedPdfBundle,
) -> Result<bool, RepositoryError> {
  let slug = bundle.slug.as_str();
  let template_id = system_template_id(slug);
  let name = bundle.manifest.name.clone();
  let version = bundle.manifest.version.clone();
  let schema_version = bundle.manifest.schema_version.clone();
  let manifest = serde_json::to_value(&bundle.manifest)
    .map_err(|error| RepositoryError::Storage(format!("failed to canonicalize {slug} manifest: {error}")))?;

  if let Some(existing) = repo.get_by_slug(slug).await? {
    if existing.id != template_id || existing.created_by.is_some() {
      warn!(
        slug,
        template_id = %existing.id,
        "reserved system template slug is owned by a non-system row; preserving it"
      );
      return Ok(false);
    }

    if system_version(&existing.version)
      .zip(system_version(&version))
      .is_some_and(|(stored, bundled)| stored > bundled)
    {
      warn!(
        slug,
        stored_version = %existing.version,
        bundled_version = %version,
        "newer system template already stored; refusing startup downgrade"
      );
      return Ok(false);
    }

    let legacy_files: i64 = sqlx::query_scalar("SELECT count(*) FROM pdf_template_files WHERE template_id = $1")
      .bind(template_id)
      .fetch_one(pool)
      .await
      .map_err(|e| RepositoryError::Storage(e.to_string()))?;

    let metadata_matches = existing.name == name
      && existing.version == version
      && existing.schema_version == schema_version
      && existing.manifest == manifest;
    if metadata_matches && legacy_files == 0 {
      return Ok(false);
    }

    let mut tx = pool
      .begin()
      .await
      .map_err(|e| RepositoryError::Storage(e.to_string()))?;
    let locked = sqlx::query(
      r#"
      SELECT id, slug, name, version, schema_version, manifest, created_by, deleted_at
        FROM pdf_templates
       WHERE id = $1
         FOR UPDATE
      "#,
    )
    .bind(template_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| RepositoryError::Storage(e.to_string()))?;

    let Some(locked_row) = locked else {
      tx.rollback().await.ok();
      return Ok(false);
    };
    let locked_created_by: Option<Uuid> = locked_row.get("created_by");
    let locked_deleted_at: Option<chrono::DateTime<chrono::Utc>> = locked_row.get("deleted_at");
    let locked_name: String = locked_row.get("name");
    let locked_version: String = locked_row.get("version");
    let locked_schema_version: String = locked_row.get("schema_version");
    let locked_manifest: serde_json::Value = locked_row.get("manifest");
    if locked_created_by.is_some()
      || locked_deleted_at.is_some()
      || system_version(&locked_version)
        .zip(system_version(&version))
        .is_some_and(|(stored, bundled)| stored > bundled)
    {
      tx.rollback().await.ok();
      return Ok(false);
    }

    let locked_metadata_matches = locked_name == name
      && locked_version == version
      && locked_schema_version == schema_version
      && locked_manifest == manifest;

    let deleted_files = sqlx::query("DELETE FROM pdf_template_files WHERE template_id = $1")
      .bind(template_id)
      .execute(&mut *tx)
      .await
      .map_err(|e| RepositoryError::Storage(e.to_string()))?
      .rows_affected();

    let updated = if !locked_metadata_matches {
      sqlx::query(
        r#"
        UPDATE pdf_templates
           SET name = $1,
               version = $2,
               schema_version = $3,
               manifest = $4
         WHERE id = $5 AND created_by IS NULL AND deleted_at IS NULL
        "#,
      )
      .bind(&name)
      .bind(&version)
      .bind(&schema_version)
      .bind(&manifest)
      .bind(template_id)
      .execute(&mut *tx)
      .await
      .map_err(|e| RepositoryError::Storage(e.to_string()))?
      .rows_affected()
        > 0
    } else {
      false
    };

    tx.commit().await.map_err(|e| RepositoryError::Storage(e.to_string()))?;
    if updated || deleted_files > 0 {
      info!(
        slug,
        template_id = %template_id,
        version = %version,
        purged_legacy_files = deleted_files,
        "system pdf template metadata reconciled"
      );
      return Ok(true);
    }
    return Ok(false);
  }

  let row = PdfTemplate {
    id: template_id,
    slug: slug.to_owned(),
    name: name.clone(),
    version: version.clone(),
    schema_version: schema_version.clone(),
    manifest: manifest.clone(),
    created_by: None,
    created_at: chrono::Utc::now(),
    deleted_at: None,
  };

  match repo.create(&row, &[], None).await {
    Ok(()) => {
      info!(
        slug,
        template_id = %template_id,
        version = %version,
        "system pdf template metadata seeded (zero DB/blob files)"
      );
      Ok(true)
    }
    Err(RepositoryError::Conflict(_)) => {
      // Accept concurrent winner when it is identical, Admin-owned, or newer.
      let Some(winner) = repo.get_by_slug(slug).await? else {
        return Err(RepositoryError::Conflict("PDF seed winner is unavailable"));
      };
      if winner.id != template_id
        || winner.created_by.is_some()
        || system_version(&winner.version)
          .zip(system_version(&version))
          .is_some_and(|(stored, incoming)| stored > incoming)
        || (winner.name == name
          && winner.version == version
          && winner.schema_version == schema_version
          && winner.manifest == manifest)
      {
        Ok(false)
      } else {
        Err(RepositoryError::Conflict(
          "PDF system template metadata changed concurrently during startup",
        ))
      }
    }
    Err(err) => Err(err),
  }
}

/// Verify engine compatibility of active PDF templates at startup.
///
/// - **System templates** (`created_by IS NULL` with deterministic system UUID)
///   and presence of all 7 required slugs remain **fail-closed** (`Err`).
/// - **Administrator-uploaded templates** (`created_by IS NOT NULL` or custom
///   UUIDs) are **fail-safe**: an incompatible Typst engine logs a warning and
///   durable audit event and is returned in the verification report without
///   blocking server startup.
#[instrument(skip(pool), err)]
pub async fn verify_active_pdf_template_engines(
  pool: &PgPool,
) -> Result<PdfTemplateEngineVerificationReport, RepositoryError> {
  let rows = sqlx::query(
    r#"
    SELECT id, slug, name, version, schema_version, manifest, created_by, created_at, deleted_at
      FROM pdf_templates
     WHERE deleted_at IS NULL
     ORDER BY slug, id
    "#,
  )
  .fetch_all(pool)
  .await
  .map_err(|error| RepositoryError::Storage(error.to_string()))?;

  let mut active_required_slugs = std::collections::HashSet::new();
  let mut incompatible_admin_templates = Vec::new();
  let audit_store = PgAuditLogStore::new(pool.clone());

  for row in rows {
    let tpl = PdfTemplate {
      id: row.get("id"),
      slug: row.get("slug"),
      name: row.get("name"),
      version: row.get("version"),
      schema_version: row.get("schema_version"),
      manifest: row.get("manifest"),
      created_by: row.get("created_by"),
      created_at: row.get("created_at"),
      deleted_at: row.get("deleted_at"),
    };
    if SYSTEM_TEMPLATE_SLUGS.contains(&tpl.slug.as_str()) {
      active_required_slugs.insert(tpl.slug.clone());
    }
    if let Err(reason) = check_manifest_json_engine_compatibility(&tpl.manifest, TYPST_ENGINE_VERSION) {
      if is_system_pdf_template_row(&tpl) {
        return Err(RepositoryError::Storage(format!(
          "active system PDF template {} ({}): {reason}",
          tpl.slug, tpl.id
        )));
      }
      warn!(
        template_id = %tpl.id,
        slug = %tpl.slug,
        reason = %reason,
        embedded_typst = TYPST_ENGINE_VERSION,
        "administrator PDF template targets incompatible Typst engine; continuing startup in fail-safe mode"
      );
      let event = AuditEvent::mutation(
        "pdf_template.engine_incompatible",
        AuditCategory::PdfExportConfig,
        Some(AuditTarget::entity("pdf_template", tpl.id, Some(tpl.slug.clone()))),
        AuditActor::system(),
        None,
        Some(serde_json::json!({
          "templateId": tpl.id.to_string(),
          "slug": tpl.slug,
          "reason": reason,
          "embeddedTypstVersion": TYPST_ENGINE_VERSION,
        })),
      );
      if let Err(audit_err) = audit_store.record(event).await {
        warn!(
          template_id = %tpl.id,
          slug = %tpl.slug,
          error = %audit_err,
          "failed to record fail-safe audit event for incompatible admin PDF template"
        );
      }
      incompatible_admin_templates.push(IncompatibleAdminPdfTemplate {
        id: tpl.id,
        slug: tpl.slug,
        reason,
      });
    }
  }

  for slug in SYSTEM_TEMPLATE_SLUGS {
    if !active_required_slugs.contains(*slug) {
      return Err(RepositoryError::Storage(format!(
        "required system PDF template {slug} is missing or inactive"
      )));
    }
  }

  Ok(PdfTemplateEngineVerificationReport {
    incompatible_admin_templates,
  })
}

fn system_version(version: &str) -> Option<(u64, u64, u64)> {
  let mut parts = version.split('.').map(str::parse::<u64>);
  let parsed = (parts.next()?.ok()?, parts.next()?.ok()?, parts.next()?.ok()?);
  parts.next().is_none().then_some(parsed)
}
