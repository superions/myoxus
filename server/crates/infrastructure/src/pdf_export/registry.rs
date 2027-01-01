// SPDX-License-Identifier: AGPL-3.0-or-later
//! PostgreSQL + in-memory system catalog + blob-store backed implementation of
//! [`myoxus_pdf_export::template_v2::PdfTemplateRegistry`].
//!
//! Loading a template materialises:
//! - For **system-owned rows** (`created_by IS NULL` and `id == system_template_id(&slug)`):
//!   the typed [`PdfTemplateManifest`] and all bundle files directly from the
//!   in-memory [`CapturedPdfCatalog`] (zero `pdf_template_files` queries and
//!   zero [`PdfBlobStore`] reads).
//! - For **custom Admin uploads** (`created_by IS NOT NULL` or custom UUIDs):
//!   the persisted `pdf_templates` row, its `pdf_template_files` rows, and every
//!   referenced file from [`PdfBlobStore`].

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use sqlx::PgPool;
use tracing::{debug, instrument, warn};
use uuid::Uuid;

use myoxus_application::feature_bundle::CapturedPdfCatalog;
use myoxus_domain::entities::PdfTemplate;
use myoxus_domain::pdf_template_manifest::{PdfTemplateManifest, check_manifest_json_engine_compatibility};
use myoxus_domain::repositories::{PdfTemplateRepository, RepositoryError};
use myoxus_pdf_export::template_v2::{LoadedTemplate, PdfTemplateRegistry, RegistryError, TYPST_ENGINE_VERSION};

use crate::pdf_export::PdfBlobStore;
use crate::pdf_export::template_bootstrap::system_template_id;
use crate::pdf_export::templates_repo::list_files_for_template;

/// Returns `true` when `tpl` is one of the server-owned system PDF template
/// metadata rows (`created_by IS NULL` and deterministic system UUID).
pub fn is_system_pdf_template_row(tpl: &PdfTemplate) -> bool {
  tpl.created_by.is_none() && tpl.id == system_template_id(&tpl.slug)
}

/// DB + in-memory system-catalog registry: serves system PDF bundles directly
/// from RAM and custom Admin uploads from PostgreSQL + [`PdfBlobStore`].
#[derive(Clone)]
pub struct PgPdfTemplateRegistry {
  pool: PgPool,
  repo: Arc<dyn PdfTemplateRepository>,
  blob_store: Arc<PdfBlobStore>,
  system_catalog: Option<Arc<CapturedPdfCatalog>>,
}

impl PgPdfTemplateRegistry {
  pub fn new(pool: PgPool, repo: Arc<dyn PdfTemplateRepository>, blob_store: Arc<PdfBlobStore>) -> Self {
    Self {
      pool,
      repo,
      blob_store,
      system_catalog: None,
    }
  }

  /// Attach the immutable release-pinned system PDF template catalog so system
  /// templates are served directly from memory with zero DB/blob file I/O.
  pub fn with_system_catalog(mut self, system_catalog: Arc<CapturedPdfCatalog>) -> Self {
    self.system_catalog = Some(system_catalog);
    self
  }

  /// Attach an optional in-memory system PDF catalog.
  pub fn with_optional_system_catalog(mut self, system_catalog: Option<Arc<CapturedPdfCatalog>>) -> Self {
    self.system_catalog = system_catalog;
    self
  }

  fn map_repo_err(err: RepositoryError, template_id: Uuid) -> RegistryError {
    match err {
      RepositoryError::NotFound(_) => RegistryError::NotFound(template_id),
      RepositoryError::Storage(msg) => RegistryError::Storage(msg),
      RepositoryError::Conflict(msg) => RegistryError::Storage(format!("conflict: {msg}")),
      other => RegistryError::Storage(other.to_string()),
    }
  }
}

impl PgPdfTemplateRegistry {
  /// Materialise a [`PdfTemplate`] row into a [`LoadedTemplate`].
  /// Shared between [`load`] (by id) and [`load_by_slug`] so both
  /// paths produce byte-identical results.
  ///
  /// [`load`]: PdfTemplateRegistry::load
  /// [`load_by_slug`]: PdfTemplateRegistry::load_by_slug
  async fn materialise(&self, tpl: PdfTemplate) -> Result<LoadedTemplate, RegistryError> {
    let template_id = tpl.id;
    if is_system_pdf_template_row(&tpl) {
      let bundle = self
        .system_catalog
        .as_ref()
        .and_then(|catalog| catalog.get(&tpl.slug))
        .ok_or_else(|| {
          RegistryError::Storage(format!(
            "system PDF template catalog does not contain slug `{}`",
            tpl.slug
          ))
        })?;
      bundle
        .manifest
        .validate_engine_compatibility(TYPST_ENGINE_VERSION)
        .map_err(|reason| RegistryError::InvalidManifest {
          id: template_id,
          reason: reason.to_owned(),
        })?;
      let files: HashMap<String, Vec<u8>> = bundle
        .files
        .iter()
        .map(|(path, bytes)| (path.clone(), bytes.clone()))
        .collect();
      debug!(
        template_id = %template_id,
        slug = %tpl.slug,
        files = files.len(),
        "loaded system pdf template from in-memory catalog"
      );
      return Ok(LoadedTemplate {
        id: tpl.id,
        slug: tpl.slug,
        version: bundle.manifest.version.clone(),
        manifest: bundle.manifest.clone(),
        files,
      });
    }

    check_manifest_json_engine_compatibility(&tpl.manifest, TYPST_ENGINE_VERSION).map_err(|reason| {
      RegistryError::InvalidManifest {
        id: template_id,
        reason,
      }
    })?;
    let manifest: PdfTemplateManifest =
      serde_json::from_value(tpl.manifest.clone()).map_err(|e| RegistryError::InvalidManifest {
        id: template_id,
        reason: e.to_string(),
      })?;
    manifest
      .validate_engine_compatibility(TYPST_ENGINE_VERSION)
      .map_err(|reason| RegistryError::InvalidManifest {
        id: template_id,
        reason: reason.to_owned(),
      })?;
    let file_rows = list_files_for_template(&self.pool, template_id)
      .await
      .map_err(|e| Self::map_repo_err(e, template_id))?;
    let mut files: HashMap<String, Vec<u8>> = HashMap::with_capacity(file_rows.len());
    for row in file_rows {
      let bytes = self
        .blob_store
        .get_template_file(&row.blob_key)
        .await
        .map_err(|e| match e {
          RepositoryError::NotFound(_) => {
            warn!(template_id = %template_id, path = %row.file_path, blob_key = %row.blob_key,
              "template file missing from blob store");
            RegistryError::MissingFile {
              id: template_id,
              path: row.file_path.clone(),
            }
          }
          other => RegistryError::Storage(other.to_string()),
        })?;
      files.insert(row.file_path, bytes);
    }
    debug!(template_id = %template_id, slug = %tpl.slug, files = files.len(),
      "loaded custom pdf template from database and blob store");
    Ok(LoadedTemplate {
      id: tpl.id,
      slug: tpl.slug,
      version: tpl.version,
      manifest,
      files,
    })
  }
}

#[async_trait]
impl PdfTemplateRegistry for PgPdfTemplateRegistry {
  #[instrument(skip(self), err)]
  async fn load(&self, template_id: Uuid) -> Result<LoadedTemplate, RegistryError> {
    let tpl = self
      .repo
      .get_by_id(template_id)
      .await
      .map_err(|e| Self::map_repo_err(e, template_id))?
      .ok_or(RegistryError::NotFound(template_id))?;
    if tpl.deleted_at.is_some() {
      return Err(RegistryError::NotFound(template_id));
    }
    self.materialise(tpl).await
  }

  #[instrument(skip(self), err)]
  async fn load_by_slug(&self, slug: &str) -> Result<LoadedTemplate, RegistryError> {
    let tpl = self
      .repo
      .get_by_slug(slug)
      .await
      .map_err(|e| Self::map_repo_err(e, Uuid::nil()))?
      .ok_or_else(|| RegistryError::SlugNotFound(slug.to_owned()))?;
    if tpl.deleted_at.is_some() {
      return Err(RegistryError::SlugNotFound(slug.to_owned()));
    }
    self.materialise(tpl).await
  }
}
