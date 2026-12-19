// SPDX-License-Identifier: AGPL-3.0-or-later
//! Template Registry application service and its persistence port.
//!
//! [`TemplateRegistryStore`] is the storage port that must be implemented by
//! the infrastructure layer. [`TemplateRegistryService`] orchestrates all
//! template lifecycle operations (import, validation, publishing, assignment,
//! reconciliation, drift scanning).
//!
//! Sub-modules:
//! - [`bundle`] — ZIP bundle parsing, manifest validation, export

pub mod bundle;
pub(crate) mod content;
mod released_builtin;
pub use released_builtin::ReleasedBuiltinInstance;
pub mod source_export;
pub mod suggestions;

mod assignments;
mod audit;
mod import;
mod policies;
mod reconcile;
mod revisions;
mod store;

#[cfg(test)]
mod tests;

pub use audit::{
  TEMPLATE_ASSIGNMENT_CREATED_EVENT, TEMPLATE_ASSIGNMENT_REJECTED_EVENT, TEMPLATE_ASSIGNMENT_REMOVED_EVENT,
  TEMPLATE_ASSIGNMENT_RETIRED_EVENT, TEMPLATE_AUDIT_ERROR_CODE_NONE, TEMPLATE_AUDIT_UNKNOWN_VALUE,
  TEMPLATE_DEFAULT_REPLACED_EVENT, TEMPLATE_DRIFT_SCAN_FAILED_EVENT, TEMPLATE_DRIFT_SCAN_STARTED_EVENT,
  TEMPLATE_EXPORT_COMPLETED_EVENT, TEMPLATE_IMPORT_COMPLETED_EVENT, TEMPLATE_IMPORT_FAILED_EVENT,
  TEMPLATE_IMPORT_FORMAT_NORMALIZED_EVENT, TEMPLATE_IMPORT_FORMAT_REJECTED_EVENT, TEMPLATE_IMPORT_STARTED_EVENT,
  TEMPLATE_IMPORT_VALIDATED_EVENT, TEMPLATE_INSTANCE_DETACHED_EVENT, TEMPLATE_INSTANCE_RETIRED_EVENT,
  TEMPLATE_RECONCILE_COMPLETED_EVENT, TEMPLATE_RECONCILE_FAILED_EVENT, TEMPLATE_RECONCILE_STARTED_EVENT,
  TEMPLATE_RECONCILE_WORKSPACE_JOB, TEMPLATE_REGISTRY_ERROR_CATALOG_VERSION, TEMPLATE_REGISTRY_NORMALIZER_VERSION,
  TEMPLATE_REGISTRY_QUEUE, TEMPLATE_REVISION_PUBLISH_FAILED_EVENT, TEMPLATE_REVISION_PUBLISHED_EVENT,
};
pub use content::{PreparedAsset, PreparedDocument};
pub fn prepare_presentation_layouts_payload(
  content: &[u8],
  limits: TemplateRegistryZipLimits,
) -> AuthResult<PreparedDocument> {
  content::prepare_document(content, limits)
}
pub use revisions::{
  attest_shipped_revision, shipped_default_provisioning_mode, template_revision_source_digest,
  validate_accepted_document_source,
};
pub(crate) use revisions::{revision_is_diagram, revision_is_guide, revision_is_presentation};
pub use store::{
  CatalogEntryWithKind, ImportTemplateBundleRequest, PortableDatabaseRowTemplate, RetiringTemplateSource,
  ShippedTemplateSelection, ShippedTemplateSelectionReport, TemplateBuilderNotificationPort,
  TemplateDefaultReplacementRequest, TemplateDefaultReplacementResult, TemplateImportLockGuard, TemplateImportOutcome,
  TemplatePageDefaultReplacement, TemplateRegistryAuditEventFilter, TemplateRegistryStore, TemplateRegistryZipLimits,
  apply_catalog_transition, is_building_block_category,
};

use std::sync::{Arc, OnceLock};

use crate::auth::{AuthError, AuthResult};
use crate::doc::DocService;
use crate::ports::BlobStoragePort;
use crate::telemetry::TelemetryService;
use crate::worker::WorkQueuePort;

///
/// Orchestrates template lifecycle operations through the [`TemplateRegistryStore`]
/// port.  All operations are logged with structured tracing fields.
///
/// Materialization (Phase 5) and drift detection (Phase 6) require access to
/// [`DocService`] and [`BlobStoragePort`].  These are optional — when absent,
/// reconcile fails without writing instances. Drift scans preserve instances
/// when live document evidence is unavailable; recorded hashes alone cannot
/// prove that shared content is unchanged. ZIP import safety limits are carried
/// on the service for later bundle processing.
#[derive(Clone)]
pub struct TemplateRegistryService {
  store: Arc<dyn TemplateRegistryStore>,
  builder_notifications: Option<Arc<dyn TemplateBuilderNotificationPort>>,
  /// Doc service for creating/reading workspace documents during materialization.
  doc_service: Option<DocService>,
  /// Blob storage port for reading template bundle content.
  blob_storage: Option<Arc<dyn BlobStoragePort>>,
  asset_service: Option<Arc<crate::ports::blob_service::BlobService>>,
  /// Optional shared telemetry sink wired to the API metrics endpoint.
  telemetry: Option<Arc<TelemetryService>>,
  /// Shared late-bound queue because API startup constructs Redis after the
  /// registry and workspace services. Every service clone observes the same
  /// production queue once startup wiring completes.
  reconcile_queue: Arc<OnceLock<Arc<dyn WorkQueuePort>>>,
  /// ZIP archive safety limits used for template bundle import.
  zip_limits: TemplateRegistryZipLimits,
}

impl TemplateRegistryService {
  /// Create a new `TemplateRegistryService` without materialization support.
  ///
  /// Reconcile without materialization dependencies fails before writing instances.
  /// Use `with_materialization` to enable full materialization.
  pub fn new(store: Arc<dyn TemplateRegistryStore>) -> Self {
    Self {
      store,
      builder_notifications: None,
      doc_service: None,
      blob_storage: None,
      asset_service: None,
      telemetry: None,
      reconcile_queue: Arc::new(OnceLock::new()),
      zip_limits: TemplateRegistryZipLimits::default(),
    }
  }

  pub fn with_builder_notifications(mut self, port: Arc<dyn TemplateBuilderNotificationPort>) -> Self {
    self.builder_notifications = Some(port);
    self
  }

  /// Attach the existing durable worker queue used by Registry reconciliation.
  pub fn set_reconcile_queue(&self, queue: Arc<dyn WorkQueuePort>) -> AuthResult<()> {
    self
      .reconcile_queue
      .set(queue)
      .map_err(|_| AuthError::Storage("template reconcile queue is already configured".to_string()))
  }

  /// Builder form used by focused tests and non-API composition roots.
  pub fn with_reconcile_queue(self, queue: Arc<dyn WorkQueuePort>) -> AuthResult<Self> {
    self.set_reconcile_queue(queue)?;
    Ok(self)
  }

  /// Attach materialization dependencies (doc service + blob storage).
  ///
  /// When both are present, reconcile will create actual workspace documents
  /// from template bundle content, and drift scans will compute live content
  /// hashes from the doc store.
  pub fn with_materialization(mut self, doc_service: DocService, blob_storage: Arc<dyn BlobStoragePort>) -> Self {
    self.doc_service = Some(doc_service);
    self.blob_storage = Some(blob_storage);
    self
  }

  /// Use normal workspace blob metadata and storage for bundled document media.
  pub fn with_asset_materialization(mut self, assets: Arc<crate::ports::blob_service::BlobService>) -> Self {
    self.asset_service = Some(assets);
    self
  }

  /// Attach blob storage without enabling document materialization.
  pub fn with_blob_storage(mut self, blob_storage: Arc<dyn BlobStoragePort>) -> Self {
    self.blob_storage = Some(blob_storage);
    self
  }

  /// Attach the shared telemetry sink used by the existing API metrics endpoint.
  pub fn with_telemetry(mut self, telemetry: Arc<TelemetryService>) -> Self {
    self.telemetry = Some(telemetry);
    self
  }

  /// Attach ZIP archive safety limits for bundle import.
  pub fn with_zip_limits(mut self, zip_limits: TemplateRegistryZipLimits) -> Self {
    self.zip_limits = zip_limits;
    self
  }

  /// Return the ZIP archive safety limits currently configured on the service.
  pub fn zip_limits(&self) -> TemplateRegistryZipLimits {
    self.zip_limits
  }

  /// Return the bundle-layer ZIP archive safety limits currently configured on the service.
  pub fn bundle_zip_limits(&self) -> bundle::TemplateBundleZipLimits {
    bundle::TemplateBundleZipLimits {
      max_entries: self.zip_limits.max_entries as usize,
      max_single_file_size: self.zip_limits.max_entry_uncompressed_size_mb * 1024 * 1024,
      max_total_uncompressed_size: self.zip_limits.max_total_uncompressed_size_mb * 1024 * 1024,
      max_compression_ratio: self.zip_limits.max_compression_ratio,
      max_path_length: self.zip_limits.max_path_length as usize,
    }
  }

  /// Get the template registry store reference (for GraphQL resolvers that
  /// need direct read access).
  pub fn store(&self) -> &dyn TemplateRegistryStore {
    self.store.as_ref()
  }
}
