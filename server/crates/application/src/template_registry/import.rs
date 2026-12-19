// SPDX-License-Identifier: AGPL-3.0-or-later
//! Bundle import, validation, shipped-bundle staging, and revision export operations.

use std::time::Instant;

use bytes::Bytes;
use sha2::{Digest, Sha256};
use tracing::{Level, debug, error, info, instrument, warn};

use myoxus_domain::ids::UserId;

use crate::auth::{AuthError, AuthResult};
use crate::ports::BlobWriteRequest;

use super::audit::{
  RevisionFormatMetadata, TEMPLATE_EXPORT_COMPLETED_EVENT, TEMPLATE_IMPORT_COMPLETED_EVENT,
  TEMPLATE_IMPORT_FAILED_EVENT, TEMPLATE_IMPORT_FORMAT_NORMALIZED_EVENT, TEMPLATE_IMPORT_FORMAT_REJECTED_EVENT,
  TEMPLATE_IMPORT_STARTED_EVENT, TEMPLATE_IMPORT_VALIDATED_EVENT, TEMPLATE_REGISTRY_ERROR_CATALOG_VERSION,
  TEMPLATE_REGISTRY_NORMALIZER_VERSION, TemplateAuditContext, TemplateImportJobTracker, TemplateRegistryMetricGuard,
  TemplateRegistryOperation, audit_error_code, audit_payload, derive_release_notes,
  normalization_warnings_from_validation_warnings, template_operation_error_summary_from_auth_error,
  template_operation_error_summary_from_validation_error,
};
use super::store::{
  ImportTemplateBundleRequest, ImportTemplateBundleWithMetadataRequest, ShippedTemplateSelection,
  ShippedTemplateSelectionReport, TemplateImportOutcome,
};
use super::{TemplateRegistryService, bundle, content};
use myoxus_domain::template_registry::*;

impl TemplateRegistryService {
  /// Import a template bundle, creating a catalog entry (if new) and a draft revision.
  ///
  /// The bundle is stored as a blob and a validation report is generated.
  /// The caller must supply the pre-parsed manifest and checksum.
  #[instrument(skip_all, fields(slug = request.slug, version = request.version, created_by = ?request.created_by))]
  pub async fn import_template_bundle(
    &self,
    request: ImportTemplateBundleRequest<'_>,
  ) -> AuthResult<(TemplateCatalogEntry, TemplateRevision)> {
    info!(
      slug = request.slug,
      version = request.version,
      created_by = ?request.created_by,
      "template.import_bundle.start"
    );
    let revision_format_metadata = RevisionFormatMetadata::from_import(
      bundle::BundleFormat::TemplateBundle,
      0,
      TEMPLATE_REGISTRY_ERROR_CATALOG_VERSION,
      Vec::new(),
    );
    let result = self
      .import_template_bundle_with_metadata(ImportTemplateBundleWithMetadataRequest {
        bundle: request,
        revision_format_metadata,
      })
      .await;

    match &result {
      Ok((entry, revision)) => {
        info!(
          template_id = %entry.id,
          revision_id = %revision.id,
          version = %revision.version,
          created_by = ?revision.created_by,
          "template.import_bundle.success"
        );
      }
      Err(err) => {
        error!(
          error = %err,
          "template.import_bundle.failed"
        );
      }
    }

    result
  }

  #[instrument(skip_all)]
  pub(super) async fn import_template_bundle_with_metadata(
    &self,
    request: ImportTemplateBundleWithMetadataRequest<'_>,
  ) -> AuthResult<(TemplateCatalogEntry, TemplateRevision)> {
    let revision_format_metadata = request.revision_format_metadata;
    let ImportTemplateBundleRequest {
      slug,
      title,
      description,
      category,
      tags,
      version,
      bundle_blob_id,
      preview_blob_id,
      checksum,
      manifest,
      created_by,
    } = request.bundle;
    // Find or create catalog entry
    let entry = match self.store.get_catalog_entry_by_slug(slug).await? {
      Some(existing) => {
        debug!(template_id = %existing.id, "using existing catalog entry");
        existing
      }
      None => {
        let entry = TemplateCatalogEntry {
          id: uuid::Uuid::new_v4(),
          slug: slug.to_string(),
          title: title.to_string(),
          description: description.map(|s| s.to_string()),
          category: category.map(|s| s.to_string()),
          tags,
          status: TemplateStatus::Active,
          source: TemplateSource::Bundle,
          builder_version: None,
          min_client_version: 0,
          created_at: chrono::Utc::now(),
          updated_at: chrono::Utc::now(),
          archived_at: None,
        };
        if let Err(err) = self.store.create_catalog_entry(&entry).await {
          if let Some(concurrent) = self.store.get_catalog_entry_by_slug(slug).await?
            && concurrent.source == TemplateSource::Bundle
          {
            debug!(template_id = %concurrent.id, "using concurrently created catalog entry");
            concurrent
          } else {
            let audit = TemplateAuditContext::from_import_metadata(&revision_format_metadata)
              .with_actor_user_id(created_by)
              .with_error_code(audit_error_code(&err));
            self
              .record_audit_event(
                Level::WARN,
                TemplateRegistryAuditAction::Failed,
                TEMPLATE_IMPORT_FAILED_EVENT,
                &audit,
                "template import failed while creating catalog entry",
                Some(audit_payload(
                  "failed",
                  "failed to create catalog entry",
                  Some(serde_json::json!({ "slug": slug, "version": version })),
                  Some(&err),
                )),
              )
              .await;
            return Err(err);
          }
        } else {
          info!(template_id = %entry.id, slug = slug, "template catalog entry created");
          entry
        }
      }
    };

    let audit = TemplateAuditContext::from_import_metadata(&revision_format_metadata)
      .with_actor_user_id(created_by)
      .with_template_id(entry.id);
    self
      .record_audit_event(
        Level::INFO,
        TemplateRegistryAuditAction::Imported,
        TEMPLATE_IMPORT_STARTED_EVENT,
        &audit,
        "template import started",
        Some(audit_payload(
          "started",
          "template import started",
          Some(serde_json::json!({ "slug": slug, "version": version })),
          None,
        )),
      )
      .await;

    // Create draft revision
    let release_notes = derive_release_notes(&manifest, description);
    let revision = TemplateRevision {
      id: uuid::Uuid::new_v4(),
      template_id: entry.id,
      version: version.to_string(),
      state: RevisionState::Draft,
      bundle_blob_id: Some(bundle_blob_id.to_string()),
      preview_blob_id: preview_blob_id.map(str::to_string),
      checksum: Some(checksum.to_string()),
      manifest: Some(manifest),
      release_notes,
      created_by,
      created_at: chrono::Utc::now(),
      published_at: None,
      source_format: revision_format_metadata.source_format.clone(),
      normalizer_version: revision_format_metadata.normalizer_version.clone(),
      detected_format: revision_format_metadata.detected_format.clone(),
      ignored_entries_count: revision_format_metadata.ignored_entries_count,
      error_catalog_version: revision_format_metadata.error_catalog_version.clone(),
      normalization_warnings: revision_format_metadata.normalization_warnings.clone(),
    };
    let revision = if let Err(err) = self.store.create_revision(&revision).await {
      if let Some(concurrent) = self
        .store
        .list_revisions(entry.id, 0, 1_000)
        .await?
        .into_iter()
        .find(|candidate| {
          candidate.version == version
            && candidate.checksum.as_deref() == Some(checksum)
            && candidate.manifest == revision.manifest
            && candidate.bundle_blob_id == revision.bundle_blob_id
        })
      {
        debug!(revision_id = %concurrent.id, "using concurrently created identical revision");
        concurrent
      } else {
        let audit = TemplateAuditContext::from_import_metadata(&revision_format_metadata)
          .with_actor_user_id(created_by)
          .with_template_id(entry.id)
          .with_error_code(audit_error_code(&err));
        self
          .record_audit_event(
            Level::WARN,
            TemplateRegistryAuditAction::Failed,
            TEMPLATE_IMPORT_FAILED_EVENT,
            &audit,
            "template import failed while creating revision",
            Some(audit_payload(
              "failed",
              "failed to create revision",
              Some(serde_json::json!({
                "slug": slug,
                "version": version,
                "template_id": entry.id,
              })),
              Some(&err),
            )),
          )
          .await;
        return Err(err);
      }
    } else {
      revision
    };

    Ok((entry, revision))
  }

  /// Validate stored bundle content. Already validated/published content retains
  /// its lifecycle state; an archived revision cannot be reactivated here.
  #[instrument(skip(self))]
  pub async fn validate_template_bundle(&self, revision_id: TemplateRevisionId) -> AuthResult<TemplateRevision> {
    self.validate_template_bundle_with_content(revision_id, None).await
  }

  #[instrument(skip(self, supplied_content))]
  pub(super) async fn validate_template_bundle_with_content(
    &self,
    revision_id: TemplateRevisionId,
    supplied_content: Option<&[u8]>,
  ) -> AuthResult<TemplateRevision> {
    info!(revision_id = %revision_id, "template.validate.start");
    let mut revision = match self.store.get_revision(revision_id).await {
      Ok(Some(revision)) => revision,
      Ok(None) => {
        let err = AuthError::InvalidInput("Revision not found".to_string());
        error!(revision_id = %revision_id, error = %err, "template.validate.failed");
        return Err(err);
      }
      Err(err) => {
        error!(revision_id = %revision_id, error = %err, "template.validate.failed");
        return Err(err);
      }
    };

    let manifest = revision
      .manifest
      .as_ref()
      .ok_or_else(|| AuthError::InvalidInput("revision has no stored manifest".to_string()))
      .and_then(|manifest| {
        serde_json::from_value::<bundle::Manifest>(manifest.clone())
          .map_err(|error| AuthError::InvalidInput(format!("stored template manifest is invalid: {error}")))
      })?;
    let manifest_errors = bundle::validate_manifest(&manifest)
      .into_iter()
      .filter(|error| error.severity == bundle::ValidationSeverity::Error)
      .collect::<Vec<_>>();
    if let Some(error) = manifest_errors.first() {
      return Err(AuthError::InvalidInput(error.message.clone()));
    }
    let owned_content;
    let is_diagram = manifest.kind.as_deref() == Some("diagram");
    let content_bytes = if let Some(content) = supplied_content {
      content
    } else {
      let blob_storage = self
        .blob_storage
        .as_deref()
        .ok_or_else(|| AuthError::Storage("template bundle storage is unavailable for validation".to_string()))?;
      let bundle_bytes = self.load_revision_bundle_bytes(&revision, blob_storage).await?;
      let parsed = bundle::parse_bundle_with_limits(&bundle_bytes, self.bundle_zip_limits())?;
      if !is_diagram {
        for bytes in parsed.localized_contents.values() {
          content::document_update(bytes, self.zip_limits)?;
        }
      }
      owned_content = parsed.content_bytes;
      owned_content.as_slice()
    };
    let mut hasher = Sha256::new();
    hasher.update(content_bytes);
    let checksum = hex::encode(hasher.finalize());
    if revision.checksum.as_deref() != Some(checksum.as_str()) {
      return Err(AuthError::InvalidInput(
        "stored template content checksum does not match the revision".to_string(),
      ));
    }
    bundle::validate_content_checksum(&manifest, &checksum).map_err(|error| AuthError::InvalidInput(error.message))?;
    if !is_diagram {
      content::document_update(content_bytes, self.zip_limits)?;
    }

    // Concurrent startup imports reuse the same immutable revision. Validation
    // is idempotent, but must never roll publication back to Validated.
    if matches!(
      revision.state,
      RevisionState::Validated | RevisionState::Published | RevisionState::Deprecated
    ) {
      return Ok(revision);
    }

    if let Err(err) = revision.mark_validated() {
      warn!(revision_id = %revision_id, error = %err, "template.validate.failed");
      let audit = TemplateAuditContext::from_revision_with_error(&revision, "INVALID_INPUT");
      self
        .record_audit_event(
          Level::WARN,
          TemplateRegistryAuditAction::Failed,
          TEMPLATE_IMPORT_FAILED_EVENT,
          &audit,
          "template validation failed",
          Some(audit_payload(
            "failed",
            "template revision validation failed",
            Some(serde_json::json!({ "revision_id": revision_id })),
            Some(&AuthError::InvalidInput(err.to_string())),
          )),
        )
        .await;
      return Err(AuthError::InvalidInput(err.to_string()));
    }

    if let Err(err) = self.store.update_revision(&revision).await {
      if let Some(current) = self.store.get_revision(revision_id).await?
        && matches!(
          current.state,
          RevisionState::Validated | RevisionState::Published | RevisionState::Deprecated
        )
        && current.checksum == revision.checksum
        && current.manifest == revision.manifest
        && current.bundle_blob_id == revision.bundle_blob_id
      {
        return Ok(current);
      }
      error!(revision_id = %revision_id, error = %err, "template.validate.failed");
      return Err(err);
    }
    let audit = TemplateAuditContext::from_revision(&revision);
    self
      .record_audit_event(
        Level::INFO,
        TemplateRegistryAuditAction::Validated,
        TEMPLATE_IMPORT_VALIDATED_EVENT,
        &audit,
        "template revision validated",
        Some(audit_payload(
          "validated",
          "template revision validated",
          Some(serde_json::json!({ "revision_id": revision_id, "template_id": revision.template_id })),
          None,
        )),
      )
      .await;
    info!(
      revision_id = %revision_id,
      template_id = %revision.template_id,
      "template.validate.success"
    );
    Ok(revision)
  }

  /// Import a template from a raw ZIP bundle.
  ///
  /// This is the high-level entry point that:
  /// 1. Parses the bundle (ZIP extraction)
  /// 2. Validates the manifest
  /// 3. Checks content checksum (if declared)
  /// 4. Creates or reuses the catalog entry
  /// 5. Creates a draft revision
  /// 6. Validates and transitions to `Validated` state
  ///
  /// Returns the catalog entry, the validated revision, and any validation warnings.
  #[instrument(skip(self, data))]
  pub async fn import_from_bundle(
    &self,
    data: &[u8],
    created_by: UserId,
  ) -> AuthResult<(TemplateCatalogEntry, TemplateRevision, Vec<bundle::ValidationError>)> {
    info!(created_by = %created_by, "template.import.start");
    let result = self
      .import_from_bundle_with_filename_detailed_as(data, "import", Some(created_by))
      .await;
    match &result {
      Ok(result) => {
        info!(
          created_by = ?created_by,
          template_id = %result.entry.id,
          revision_id = %result.revision.id,
          "template.import.success"
        );
      }
      Err(err) => {
        error!(created_by = %created_by, error = %err, "template.import.failed");
      }
    }
    let result = result?;
    Ok((result.entry, result.revision, result.warnings))
  }

  /// Import a template from a raw ZIP bundle, using an optional filename hint.
  #[instrument(skip(self, data))]
  pub async fn import_from_bundle_with_filename(
    &self,
    data: &[u8],
    filename: &str,
    created_by: UserId,
  ) -> AuthResult<(TemplateCatalogEntry, TemplateRevision, Vec<bundle::ValidationError>)> {
    info!(filename = filename, created_by = %created_by, "template.import.start");
    let result = self
      .import_from_bundle_with_filename_detailed_as(data, filename, Some(created_by))
      .await;
    match &result {
      Ok(result) => {
        info!(
          filename = filename,
          created_by = ?created_by,
          template_id = %result.entry.id,
          revision_id = %result.revision.id,
          "template.import.success"
        );
      }
      Err(err) => {
        error!(filename = filename, created_by = %created_by, error = %err, "template.import.failed");
      }
    }
    let result = result?;
    Ok((result.entry, result.revision, result.warnings))
  }

  /// Import a template from a raw ZIP bundle and return extended import metadata.
  #[instrument(skip(self, data))]
  pub async fn import_from_bundle_with_filename_detailed(
    &self,
    data: &[u8],
    filename: &str,
    created_by: UserId,
  ) -> AuthResult<TemplateImportOutcome> {
    self
      .import_from_bundle_with_filename_detailed_as(data, filename, Some(created_by))
      .await
  }

  /// Normalize a raw `.potx`/`.pptx` file into a canonical presentation template bundle and
  /// import it through the standard template validation and persistence pipeline with zero
  /// server recompilation.
  #[instrument(skip(self, data, approved_fonts, overrides), fields(filename, created_by = ?created_by))]
  pub async fn import_potx_template(
    &self,
    data: &[u8],
    filename: &str,
    approved_fonts: &[Vec<u8>],
    overrides: &crate::pptx::PotxTemplateOverrides,
    created_by: Option<UserId>,
  ) -> AuthResult<TemplateImportOutcome> {
    let data_owned = data.to_vec();
    let filename_owned = filename.to_string();
    let fonts_owned = approved_fonts.to_vec();
    let overrides_owned = overrides.clone();
    let zip_limits = self.bundle_zip_limits();
    let normalized = tokio::task::spawn_blocking(move || {
      crate::pptx::normalize_potx_to_presentation_bundle_with_limits(
        &data_owned,
        &filename_owned,
        &fonts_owned,
        &overrides_owned,
        crate::pptx::template_bundle::MAX_POTX_UPLOAD_BYTES,
        zip_limits,
      )
    })
    .await
    .map_err(|err| AuthError::Storage(format!("POTX normalization worker failed: {err}")))??;
    let bundle_name = format!(
      "{}-{}.zip",
      normalized.manifest.template_id, normalized.manifest.version
    );
    self
      .import_from_bundle_owned(&normalized.bundle_bytes, &bundle_name, created_by, false)
      .await
  }

  /// Register a server-supplied release bundle through the normal import and
  /// validation pipeline without fabricating an administrative caller.
  pub async fn import_shipped_bundle(&self, data: &[u8], filename: &str) -> AuthResult<TemplateImportOutcome> {
    self
      .import_from_bundle_with_filename_detailed_as(data, filename, None)
      .await
  }

  /// Stage immutable release content without selecting current, adopting instances,
  /// or rewriting policies. The batch selection owns subsequent publication.
  pub async fn stage_shipped_catalog_bundle(
    &self,
    data: &[u8],
    filename: &str,
  ) -> AuthResult<(TemplateCatalogEntry, TemplateRevision)> {
    let outcome = self.import_from_bundle_owned(data, filename, None, true).await?;
    if outcome.revision.created_by.is_some() {
      return Err(AuthError::InvalidInput(
        "release revision belongs to an operator".into(),
      ));
    }
    let revision = if outcome.revision.state == RevisionState::Draft {
      match self.validate_template_bundle(outcome.revision.id).await {
        Ok(revision) => revision,
        Err(error) => match self.store.get_revision(outcome.revision.id).await? {
          Some(revision)
            if matches!(
              revision.state,
              RevisionState::Validated | RevisionState::Published | RevisionState::Deprecated
            ) =>
          {
            revision
          }
          _ => return Err(error),
        },
      }
    } else {
      outcome.revision
    };
    if !matches!(
      revision.state,
      RevisionState::Validated | RevisionState::Published | RevisionState::Deprecated
    ) {
      return Err(AuthError::InvalidInput("release revision is not validated".into()));
    }
    Ok((outcome.entry, revision))
  }

  /// Select a complete admitted release; omitted release-owned identities are
  /// withdrawals. This commits native metadata only, not Workspace bodies.
  pub async fn commit_shipped_catalog_selection(
    &self,
    selection: &[ShippedTemplateSelection],
  ) -> AuthResult<ShippedTemplateSelectionReport> {
    self.store.commit_shipped_catalog_selection(selection).await
  }

  /// Import, validate and publish one server-supplied release asset. Repeated
  /// startup reuses an identical slug/version/checksum and never changes an
  /// operator-owned revision or catalog status.
  pub async fn register_shipped_bundle(
    &self,
    data: &[u8],
    filename: &str,
  ) -> AuthResult<(TemplateCatalogEntry, TemplateRevision)> {
    let outcome = self.import_from_bundle_owned(data, filename, None, true).await?;
    let revision = match outcome.revision.state {
      RevisionState::Published | RevisionState::Deprecated => outcome.revision,
      RevisionState::Draft | RevisionState::Validated if outcome.revision.created_by.is_none() => {
        let validated = if outcome.revision.state == RevisionState::Draft {
          self.validate_template_bundle(outcome.revision.id).await?
        } else {
          outcome.revision
        };
        match self.publish_revision(validated.id).await {
          Ok(published) => published,
          Err(error) => {
            // Another server process may have completed the same bounded
            // startup registration after this process read the draft.
            match self.store.get_revision(validated.id).await? {
              Some(current) if matches!(current.state, RevisionState::Published | RevisionState::Deprecated) => current,
              _ => return Err(error),
            }
          }
        }
      }
      state => {
        return Err(AuthError::InvalidInput(format!(
          "shipped template {} {} conflicts with operator-owned revision in state {state}",
          outcome.entry.slug, outcome.revision.version
        )));
      }
    };
    let entry = self
      .store
      .get_catalog_entry(outcome.entry.id)
      .await?
      .ok_or_else(|| AuthError::NotFound("shipped template".into()))?;
    Ok((entry, revision))
  }

  /// Import a template from a raw ZIP bundle with an optional creator actor (used by CLI imports).
  pub async fn import_from_bundle_with_filename_detailed_as(
    &self,
    data: &[u8],
    filename: &str,
    created_by: Option<UserId>,
  ) -> AuthResult<TemplateImportOutcome> {
    self.import_from_bundle_owned(data, filename, created_by, false).await
  }

  // Only committed startup delivery may stage a real revision under a seeded
  // builtin owner. Source ownership changes later in one guarded transaction.
  async fn import_from_bundle_owned(
    &self,
    data: &[u8],
    filename: &str,
    created_by: Option<UserId>,
    system_release: bool,
  ) -> AuthResult<TemplateImportOutcome> {
    info!(filename = filename, created_by = ?created_by, "template.import.start");
    let mut metric_guard = TemplateRegistryMetricGuard::new(self.telemetry.clone(), TEMPLATE_IMPORT_FAILED_EVENT);
    let mut import_job = match TemplateImportJobTracker::start(self.store.as_ref(), created_by).await {
      Ok(job) => job,
      Err(err) => {
        error!(filename = filename, created_by = ?created_by, error = %err, "template.import.failed");
        return Err(err);
      }
    };
    let import_job_id = import_job.id();
    let mut job_report = import_job.report_snapshot();

    info!(job_id = %import_job_id, filename = filename, "template.import.job.created");

    let import_start_audit = TemplateAuditContext::unknown()
      .with_actor_user_id(created_by)
      .with_job_id(import_job_id);
    self
      .record_audit_event(
        Level::INFO,
        TemplateRegistryAuditAction::Imported,
        TEMPLATE_IMPORT_STARTED_EVENT,
        &import_start_audit,
        "template import started",
        Some(audit_payload(
          "started",
          "template import started",
          Some(serde_json::json!({ "filename": filename })),
          None,
        )),
      )
      .await;

    let detect_started = Instant::now();
    let parsed = match bundle::parse_bundle_with_filename_and_limits(data, filename, self.bundle_zip_limits()) {
      Ok(parsed) => {
        job_report.push_stage("detect", parsed.parse_timings.detect);
        job_report.push_stage("unpack", parsed.parse_timings.unpack);
        job_report.push_stage("normalize", parsed.parse_timings.normalize);
        job_report.detected_format = Some(parsed.format.as_str().to_string());
        job_report.normalized = Some(!matches!(
          parsed.format,
          bundle::BundleFormat::TemplateBundle
            | bundle::BundleFormat::PresentationTemplateBundle
            | bundle::BundleFormat::DiagramTemplateBundle
        ));
        job_report.ignored_entries_count = Some(parsed.ignored_entries.len());
        parsed
      }
      Err(e) => {
        job_report.push_stage("detect", detect_started.elapsed());
        import_job.set_report(job_report.clone());
        let error_summary =
          template_operation_error_summary_from_auth_error(TemplateRegistryOperation::Import, "detect", &e);
        let error_code = error_summary.code.clone();
        import_job.fail("detect", error_summary, Vec::new()).await;
        metric_guard.mark_rejected();
        let audit = import_start_audit.clone().with_error_code(error_code.clone());
        self
          .record_audit_event(
            Level::WARN,
            TemplateRegistryAuditAction::Failed,
            TEMPLATE_IMPORT_FORMAT_REJECTED_EVENT,
            &audit,
            "template import rejected during bundle detection",
            Some(audit_payload(
              "rejected",
              "template import rejected during bundle detection",
              Some(serde_json::json!({
                "filename": filename,
                "stage": "detect",
                "error_code": error_code,
              })),
              Some(&e),
            )),
          )
          .await;
        self
          .record_audit_event(
            Level::WARN,
            TemplateRegistryAuditAction::Failed,
            TEMPLATE_IMPORT_FAILED_EVENT,
            &audit,
            "template import failed during bundle detection",
            Some(audit_payload(
              "failed",
              "template import failed during bundle detection",
              Some(serde_json::json!({ "filename": filename })),
              Some(&e),
            )),
          )
          .await;
        error!(
          job_id = %import_job_id,
          filename = filename,
          created_by = ?created_by,
          error = %e,
          error_code = %error_code,
          "template.import.failed"
        );
        return Err(e);
      }
    };

    let detected_format = parsed.format;
    let ignored_entries_count = parsed.ignored_entries.len();
    let normalized = !matches!(
      detected_format,
      bundle::BundleFormat::TemplateBundle
        | bundle::BundleFormat::PresentationTemplateBundle
        | bundle::BundleFormat::DiagramTemplateBundle
    );
    if normalized {
      metric_guard.mark_normalized();
    }
    let manifest_json =
      serde_json::to_value(&parsed.manifest).unwrap_or_else(|_| serde_json::Value::Object(Default::default()));
    job_report.detected_format = Some(detected_format.as_str().to_string());
    job_report.normalized = Some(normalized);
    job_report.ignored_entries_count = Some(ignored_entries_count);
    let import_audit = TemplateAuditContext::unknown()
      .with_actor_user_id(created_by)
      .with_job_id(import_job_id)
      .with_import_metadata(
        detected_format.as_str(),
        detected_format.as_str(),
        if normalized {
          TEMPLATE_REGISTRY_NORMALIZER_VERSION
        } else {
          "none"
        },
        ignored_entries_count,
        TEMPLATE_REGISTRY_ERROR_CATALOG_VERSION,
      );

    info!(
      filename = filename,
      job_id = %import_job_id,
      format = detected_format.as_str(),
      ignored_entry_count = ignored_entries_count,
      "template.import.bundle_detected"
    );
    if !parsed.ignored_entries.is_empty() {
      debug!(
        filename = filename,
        job_id = %import_job_id,
        format = detected_format.as_str(),
        ignored_entries = ?parsed.ignored_entries,
        "template.import.ignored_entries"
      );
    }

    let validate_started = Instant::now();
    let validation_errors = content::validation_findings(&parsed, self.zip_limits);
    let fatal_validation_errors: Vec<_> = validation_errors
      .iter()
      .filter(|e| e.severity == bundle::ValidationSeverity::Error)
      .cloned()
      .collect();
    let warnings: Vec<bundle::ValidationError> = validation_errors
      .iter()
      .filter(|e| e.severity == bundle::ValidationSeverity::Warning)
      .cloned()
      .collect();
    job_report.push_stage("validate", validate_started.elapsed());
    if !fatal_validation_errors.is_empty() {
      warn!(
        job_id = %import_job_id,
        error_count = fatal_validation_errors.len(),
        reason = "manifest validation errors",
        "{}",
        TEMPLATE_IMPORT_FAILED_EVENT
      );

      let error_summary = template_operation_error_summary_from_validation_error(
        TemplateRegistryOperation::Import,
        "validate",
        &fatal_validation_errors[0],
      );
      let error_code = error_summary.code.clone();
      import_job.set_report(job_report.clone());
      import_job
        .fail("validate", error_summary, fatal_validation_errors.clone())
        .await;

      metric_guard.mark_rejected();
      let audit = import_audit.clone().with_error_code(error_code.clone());
      self
        .record_audit_event(
          Level::WARN,
          TemplateRegistryAuditAction::Failed,
          TEMPLATE_IMPORT_FORMAT_REJECTED_EVENT,
          &audit,
          "template import rejected during validation",
          Some(audit_payload(
            "rejected",
            "template import rejected during validation",
            Some(serde_json::json!({
              "job_id": import_job_id,
              "template_id": parsed.manifest.template_id,
              "validation_error_count": fatal_validation_errors.len(),
              "stage": "validate",
              "error_code": error_code,
            })),
            Some(&AuthError::InvalidInput(fatal_validation_errors[0].message.clone())),
          )),
        )
        .await;
      let audit = import_audit.clone().with_error_code(error_code.clone());
      self
        .record_audit_event(
          Level::WARN,
          TemplateRegistryAuditAction::Failed,
          TEMPLATE_IMPORT_FAILED_EVENT,
          &audit,
          "template import failed during validation",
          Some(audit_payload(
            "failed",
            "template import failed during validation",
            Some(serde_json::json!({
              "job_id": import_job_id,
              "template_id": parsed.manifest.template_id,
              "validation_error_count": fatal_validation_errors.len(),
            })),
            Some(&AuthError::InvalidInput(fatal_validation_errors[0].message.clone())),
          )),
        )
        .await;
      error!(
        job_id = %import_job_id,
        filename = filename,
        created_by = ?created_by,
        error = %AuthError::InvalidInput(fatal_validation_errors[0].message.clone()),
        error_code = %error_code,
        "template.import.failed"
      );
      return Err(AuthError::InvalidInput(format!(
        "manifest validation failed with {} error(s): {}",
        fatal_validation_errors.len(),
        fatal_validation_errors
          .iter()
          .map(|e| e.message.as_str())
          .collect::<Vec<_>>()
          .join("; ")
      )));
    }

    if let Err(e) = bundle::validate_content_checksum(&parsed.manifest, &parsed.content_checksum) {
      warn!(
        job_id = %import_job_id,
        error = %e.message,
        reason = "checksum mismatch",
        "{}",
        TEMPLATE_IMPORT_FAILED_EVENT
      );
      let error_summary =
        template_operation_error_summary_from_validation_error(TemplateRegistryOperation::Import, "validate", &e);
      let error_code = error_summary.code.clone();
      metric_guard.mark_rejected();
      let audit = import_audit.clone().with_error_code(error_code.clone());
      self
        .record_audit_event(
          Level::WARN,
          TemplateRegistryAuditAction::Failed,
          TEMPLATE_IMPORT_FORMAT_REJECTED_EVENT,
          &audit,
          "template import rejected during checksum validation",
          Some(audit_payload(
            "rejected",
            "template import rejected during checksum validation",
            Some(serde_json::json!({
              "job_id": import_job_id,
              "template_id": parsed.manifest.template_id,
              "stage": "validate",
              "error_code": error_code,
            })),
            Some(&AuthError::InvalidInput(e.message.clone())),
          )),
        )
        .await;
      let audit = import_audit.clone().with_error_code(error_code.clone());
      self
        .record_audit_event(
          Level::WARN,
          TemplateRegistryAuditAction::Failed,
          TEMPLATE_IMPORT_FAILED_EVENT,
          &audit,
          "template import failed during checksum validation",
          Some(audit_payload(
            "failed",
            "template import failed during checksum validation",
            Some(serde_json::json!({
              "job_id": import_job_id,
              "template_id": parsed.manifest.template_id,
            })),
            Some(&AuthError::InvalidInput(e.message.clone())),
          )),
        )
        .await;
      error!(
        job_id = %import_job_id,
        filename = filename,
        created_by = ?created_by,
        error = %AuthError::InvalidInput(e.message.clone()),
        error_code = %error_code,
        "template.import.failed"
      );
      import_job.set_report(job_report.clone());
      import_job
        .fail(
          "validate",
          template_operation_error_summary_from_validation_error(TemplateRegistryOperation::Import, "validate", &e),
          validation_errors
            .iter()
            .filter(|entry| entry.severity == bundle::ValidationSeverity::Error)
            .cloned()
            .collect(),
        )
        .await;
      return Err(AuthError::InvalidInput(e.message));
    }

    // S-06: Reject bundle import if the slug is already owned by a builtin entry.
    // Builtin slugs are managed server-side; overwriting them via bundle upload would
    // break the reconcile protocol (expected_hash, builder_version invariants).
    let existing_for_builtin_check = match self.store.get_catalog_entry_by_slug(&parsed.manifest.template_id).await {
      Ok(entry) => entry,
      Err(err) => {
        error!(
          job_id = %import_job_id,
          filename = filename,
          slug = %parsed.manifest.template_id,
          error = %err,
          "template.import.failed"
        );
        import_job.set_report(job_report.clone());
        import_job
          .fail(
            "validate",
            template_operation_error_summary_from_auth_error(TemplateRegistryOperation::Import, "validate", &err),
            Vec::new(),
          )
          .await;
        return Err(err);
      }
    };
    if let Some(existing) = existing_for_builtin_check
      && existing.source == TemplateSource::Builtin
      && !(system_release && created_by.is_none())
    {
      let conflict_msg = format!(
        "slug '{}' is already registered as a builtin template and cannot be overwritten via bundle import",
        parsed.manifest.template_id
      );
      warn!(
        slug = %parsed.manifest.template_id,
        job_id = %import_job_id,
        filename = filename,
        "template.import.rejected — slug is owned by a builtin entry"
      );
      let err = AuthError::InvalidInput(conflict_msg.clone());
      import_job
        .fail(
          "validate",
          template_operation_error_summary_from_auth_error(TemplateRegistryOperation::Import, "validate", &err),
          Vec::new(),
        )
        .await;
      return Err(err);
    }

    let canonical_bundle_bytes = match bundle::create_export_bundle_from_parsed(&parsed) {
      Ok(bytes) => bytes,
      Err(e) => {
        let err = AuthError::InvalidInput(format!("failed to normalize template bundle to myoxus_bundle: {e}"));
        let error_summary =
          template_operation_error_summary_from_auth_error(TemplateRegistryOperation::Import, "persist", &err);
        let audit = import_audit.clone().with_error_code(error_summary.code.clone());
        import_job.set_report(job_report.clone());
        import_job
          .fail(
            "persist",
            template_operation_error_summary_from_auth_error(TemplateRegistryOperation::Import, "persist", &err),
            Vec::new(),
          )
          .await;
        self
          .record_audit_event(
            Level::WARN,
            TemplateRegistryAuditAction::Failed,
            TEMPLATE_IMPORT_FAILED_EVENT,
            &audit,
            "template import failed while normalizing bundle",
            Some(audit_payload(
              "failed",
              "template import failed while normalizing bundle",
              Some(serde_json::json!({
                "job_id": import_job_id,
                "template_id": parsed.manifest.template_id,
              })),
              Some(&err),
            )),
          )
          .await;
        error!(
          job_id = %import_job_id,
          filename = filename,
          created_by = ?created_by,
          error = %e,
          error_code = %error_summary.code,
          "template.import.failed"
        );
        return Err(err);
      }
    };
    let mut canonical_bundle_hasher = Sha256::new();
    canonical_bundle_hasher.update(&canonical_bundle_bytes);
    let canonical_bundle_checksum = hex::encode(canonical_bundle_hasher.finalize());

    // Serialize concurrent imports of the same `(slug, version)` so a failing
    // attempt can never delete deterministic blobs uploaded by an in-flight
    // sibling import before that sibling commits its revision.
    let import_lock = match self
      .store
      .acquire_import_lock(&parsed.manifest.template_id, &parsed.manifest.version)
      .await
    {
      Ok(lock) => lock,
      Err(err) => {
        error!(
          job_id = %import_job_id,
          filename = filename,
          slug = %parsed.manifest.template_id,
          version = %parsed.manifest.version,
          error = %err,
          "template.import.failed"
        );
        import_job.set_report(job_report.clone());
        import_job
          .fail(
            "persist",
            template_operation_error_summary_from_auth_error(TemplateRegistryOperation::Import, "persist", &err),
            Vec::new(),
          )
          .await;
        return Err(err);
      }
    };

    let existing_match: AuthResult<Option<(TemplateCatalogEntry, TemplateRevision)>> = async {
      let Some(existing_entry) = self
        .store
        .get_catalog_entry_by_slug(&parsed.manifest.template_id)
        .await?
      else {
        return Ok(None);
      };
      let matching_revision = self
        .store
        .list_revisions(existing_entry.id, 0, 1_000)
        .await?
        .into_iter()
        .find(|revision| revision.version == parsed.manifest.version);
      Ok(matching_revision.map(|revision| (existing_entry, revision)))
    }
    .await;

    let existing_match = match existing_match {
      Ok(found) => found,
      Err(err) => {
        let _ = import_lock.release().await;
        error!(
          job_id = %import_job_id,
          filename = filename,
          slug = %parsed.manifest.template_id,
          version = %parsed.manifest.version,
          error = %err,
          "template.import.failed"
        );
        import_job.set_report(job_report.clone());
        import_job
          .fail(
            "persist",
            template_operation_error_summary_from_auth_error(TemplateRegistryOperation::Import, "persist", &err),
            Vec::new(),
          )
          .await;
        return Err(err);
      }
    };

    if let Some((existing_entry, mut existing_revision)) = existing_match {
      if let Err(err) = self
        .ensure_revision_content(&existing_revision, &parsed, &canonical_bundle_checksum)
        .await
      {
        let _ = import_lock.release().await;
        import_job
          .fail(
            "validate",
            template_operation_error_summary_from_auth_error(TemplateRegistryOperation::Import, "validate", &err),
            Vec::new(),
          )
          .await;
        return Err(err);
      }

      // Recover revisions left in `Draft` by a previously interrupted or
      // transiently failed validation step while still holding the import lock.
      if existing_revision.state == RevisionState::Draft {
        match self
          .validate_template_bundle_with_content(existing_revision.id, Some(&parsed.content_bytes))
          .await
        {
          Ok(validated_revision) => {
            existing_revision = validated_revision;
          }
          Err(err) => {
            let _ = import_lock.release().await;
            import_job
              .fail(
                "validate",
                template_operation_error_summary_from_auth_error(TemplateRegistryOperation::Import, "validate", &err),
                Vec::new(),
              )
              .await;
            return Err(err);
          }
        }
      }

      let _ = import_lock.release().await;
      import_job.set_report(job_report.clone());
      import_job.complete(existing_revision.id, warnings.clone(), None).await;
      metric_guard.mark_success(TEMPLATE_IMPORT_COMPLETED_EVENT);
      info!(
        template_id = %existing_entry.id,
        revision_id = %existing_revision.id,
        filename,
        "template.import.reused_identical_revision"
      );
      return Ok(TemplateImportOutcome {
        entry: existing_entry,
        revision: existing_revision,
        warnings,
        detected_format,
        normalized,
        ignored_entries_count,
        error_catalog_version: TEMPLATE_REGISTRY_ERROR_CATALOG_VERSION,
      });
    }

    let persist_started = Instant::now();
    let revision_format_metadata = RevisionFormatMetadata::from_import(
      detected_format,
      ignored_entries_count,
      TEMPLATE_REGISTRY_ERROR_CATALOG_VERSION,
      normalization_warnings_from_validation_warnings(&warnings),
    );
    let mut stored_bundle_blob_id = canonical_bundle_checksum.clone();
    let mut stored_preview_blob_id: Option<String> = None;
    let mut uploaded_blob_keys: Vec<String> = Vec::new();

    let persist_result: AuthResult<(TemplateCatalogEntry, TemplateRevision)> = async {
      if let Some(blob_storage) = &self.blob_storage {
        let bundle_blob_key = format!(
          "template-registry/bundles/{}/{}/{}.zip",
          parsed.manifest.template_id, parsed.manifest.version, canonical_bundle_checksum
        );
        blob_storage
          .write_blob(BlobWriteRequest {
            key: bundle_blob_key.clone(),
            content_type: Some("application/zip".to_string()),
            body: Bytes::copy_from_slice(&canonical_bundle_bytes),
          })
          .await
          .map_err(|e| AuthError::Storage(format!("failed to store template bundle '{}': {}", bundle_blob_key, e)))?;
        uploaded_blob_keys.push(bundle_blob_key.clone());
        stored_bundle_blob_id = bundle_blob_key;

        if let Some(preview_bytes) = parsed.preview_bytes.as_deref() {
          let is_presentation_webp = parsed.format == bundle::TemplateInputFormat::PresentationTemplateBundle
            || bundle::is_valid_webp(preview_bytes);
          let (preview_blob_key, preview_content_type) = if is_presentation_webp {
            (
              format!(
                "template-registry/previews/{}/{}/{}/cover.webp",
                parsed.manifest.template_id, parsed.manifest.version, canonical_bundle_checksum
              ),
              "image/webp",
            )
          } else {
            (
              format!(
                "template-registry/previews/{}/{}/{}.svg",
                parsed.manifest.template_id, parsed.manifest.version, canonical_bundle_checksum
              ),
              "image/svg+xml",
            )
          };
          blob_storage
            .write_blob(BlobWriteRequest {
              key: preview_blob_key.clone(),
              content_type: Some(preview_content_type.to_string()),
              body: Bytes::copy_from_slice(preview_bytes),
            })
            .await
            .map_err(|e| {
              AuthError::Storage(format!(
                "failed to store template preview '{}': {}",
                preview_blob_key, e
              ))
            })?;
          uploaded_blob_keys.push(preview_blob_key.clone());
          stored_preview_blob_id = Some(preview_blob_key);

          // Persist every validated presentation layout WebP under the deterministic revision prefix.
          for (layout_id, layout_webp) in &parsed.layout_previews {
            let layout_blob_key = format!(
              "template-registry/previews/{}/{}/{}/layouts/{}.webp",
              parsed.manifest.template_id, parsed.manifest.version, canonical_bundle_checksum, layout_id
            );
            blob_storage
              .write_blob(BlobWriteRequest {
                key: layout_blob_key.clone(),
                content_type: Some("image/webp".to_string()),
                body: Bytes::copy_from_slice(layout_webp),
              })
              .await
              .map_err(|e| {
                AuthError::Storage(format!(
                  "failed to store presentation layout preview '{}': {}",
                  layout_blob_key, e
                ))
              })?;
            uploaded_blob_keys.push(layout_blob_key);
          }
        }
      } else {
        debug!(
          template_id = %parsed.manifest.template_id,
          version = %parsed.manifest.version,
          job_id = %import_job_id,
          canonical_bundle_checksum = %canonical_bundle_checksum,
          "template.import.storage_unavailable — keeping checksum placeholder as bundle_blob_id"
        );
      }

      let (entry, mut revision) = self
        .import_template_bundle_with_metadata(ImportTemplateBundleWithMetadataRequest {
          bundle: ImportTemplateBundleRequest {
            slug: &parsed.manifest.template_id,
            title: &parsed.manifest.title,
            description: parsed.manifest.description.as_deref(),
            category: parsed.manifest.category.as_deref(),
            tags: parsed.manifest.tags.clone(),
            version: &parsed.manifest.version,
            bundle_blob_id: &stored_bundle_blob_id,
            preview_blob_id: stored_preview_blob_id.as_deref(),
            checksum: &parsed.content_checksum,
            manifest: manifest_json,
            created_by,
          },
          revision_format_metadata: revision_format_metadata.clone(),
        })
        .await?;

      revision = match self
        .validate_template_bundle_with_content(revision.id, Some(&parsed.content_bytes))
        .await
      {
        Ok(revision) => revision,
        Err(err) => {
          let error_summary =
            template_operation_error_summary_from_auth_error(TemplateRegistryOperation::Import, "persist", &err);
          error!(
            job_id = %import_job_id,
            filename = filename,
            template_id = %entry.id,
            revision_id = %revision.id,
            created_by = ?created_by,
            error = %err,
            error_code = %error_summary.code,
            "template.import.failed"
          );
          return Err(err);
        }
      };
      Ok((entry, revision))
    }
    .await;

    let (entry, revision) = match persist_result {
      Ok(result) => {
        let _ = import_lock.release().await;
        job_report.push_stage("persist", persist_started.elapsed());
        result
      }
      Err(e) => {
        // Best-effort cleanup of blobs uploaded during this failed attempt while
        // still holding the `(slug, version)` import lock, unless any committed
        // revision across the registry already references `stored_bundle_blob_id`.
        if !uploaded_blob_keys.is_empty()
          && let Some(blob_storage) = &self.blob_storage
        {
          let referenced_by_existing_revision = self
            .store
            .is_bundle_blob_referenced(&stored_bundle_blob_id)
            .await
            .unwrap_or(true);
          if !referenced_by_existing_revision {
            for key in &uploaded_blob_keys {
              if let Err(del_err) = blob_storage.delete_blob(key).await {
                warn!(
                  job_id = %import_job_id,
                  blob_key = %key,
                  error = %del_err,
                  "template.import.orphan_blob_cleanup_failed"
                );
              }
            }
          }
        }
        let _ = import_lock.release().await;
        job_report.push_stage("persist", persist_started.elapsed());
        let error_summary =
          template_operation_error_summary_from_auth_error(TemplateRegistryOperation::Import, "persist", &e);
        let error_code = error_summary.code.clone();
        import_job.set_report(job_report.clone());
        import_job.fail("persist", error_summary, Vec::new()).await;
        error!(
          job_id = %import_job_id,
          filename = filename,
          created_by = ?created_by,
          error = %e,
          error_code = %error_code,
          "template.import.failed"
        );
        return Err(e);
      }
    };

    import_job.set_report(job_report.clone());
    import_job
      .complete(
        revision.id,
        warnings.clone(),
        self.blob_storage.as_ref().map(|_| stored_bundle_blob_id.clone()),
      )
      .await;

    if normalized {
      let normalized_audit = TemplateAuditContext::from_import_metadata(&revision_format_metadata)
        .with_actor_user_id(created_by)
        .with_job_id(import_job_id)
        .with_template_id(entry.id)
        .with_revision_id(revision.id);
      self
        .record_audit_event(
          Level::INFO,
          TemplateRegistryAuditAction::Imported,
          TEMPLATE_IMPORT_FORMAT_NORMALIZED_EVENT,
          &normalized_audit,
          "template import normalized input format",
          Some(audit_payload(
            "normalized",
            "template import normalized input format",
            Some(serde_json::json!({
              "job_id": import_job_id,
              "template_id": entry.id,
              "revision_id": revision.id,
              "normalized": true,
              "source_format": detected_format.as_str(),
              "detected_format": bundle::BundleFormat::TemplateBundle.as_str(),
              "normalizer_version": TEMPLATE_REGISTRY_NORMALIZER_VERSION,
            })),
            None,
          )),
        )
        .await;
    }

    let completed_audit = import_audit
      .clone()
      .with_template_id(entry.id)
      .with_revision_id(revision.id);
    self
      .record_audit_event(
        Level::INFO,
        TemplateRegistryAuditAction::Imported,
        TEMPLATE_IMPORT_COMPLETED_EVENT,
        &completed_audit,
        "template import completed",
        Some(audit_payload(
          "completed",
          "template import completed",
          Some(serde_json::json!({
            "job_id": import_job_id,
            "template_id": entry.id,
            "revision_id": revision.id,
            "version": revision.version,
            "warning_count": warnings.len(),
            "normalized": normalized,
          })),
          None,
        )),
      )
      .await;
    metric_guard.mark_success(TEMPLATE_IMPORT_COMPLETED_EVENT);

    info!(
      job_id = %import_job_id,
      filename = filename,
      template_id = %entry.id,
      revision_id = %revision.id,
      normalized = normalized,
      "template.import.success"
    );
    Ok(TemplateImportOutcome {
      entry,
      revision,
      warnings,
      detected_format,
      normalized,
      ignored_entries_count,
      error_catalog_version: TEMPLATE_REGISTRY_ERROR_CATALOG_VERSION,
    })
  }

  /// Export a published revision as a ZIP bundle.
  ///
  /// Reconstructs the bundle from the stored manifest, content blob, and
  /// optional preview blob.  Only published or deprecated revisions can be
  /// exported (they have complete data).
  #[instrument(skip(self, content_bytes, preview_bytes, localized_contents))]
  pub async fn export_revision(
    &self,
    revision_id: TemplateRevisionId,
    content_bytes: &[u8],
    preview_bytes: Option<&[u8]>,
    localized_contents: &std::collections::BTreeMap<String, Vec<u8>>,
  ) -> AuthResult<Vec<u8>> {
    info!(revision_id = %revision_id, "template.export.start");
    let revision = match self.store.get_revision(revision_id).await {
      Ok(Some(revision)) => revision,
      Ok(None) => {
        let err = AuthError::InvalidInput("Revision not found".to_string());
        let error_summary =
          template_operation_error_summary_from_auth_error(TemplateRegistryOperation::Export, "load_revision", &err);
        error!(
          revision_id = %revision_id,
          error = %err,
          error_code = %error_summary.code,
          "template.export.failed"
        );
        return Err(err);
      }
      Err(err) => {
        let error_summary =
          template_operation_error_summary_from_auth_error(TemplateRegistryOperation::Export, "load_revision", &err);
        error!(
          revision_id = %revision_id,
          error = %err,
          error_code = %error_summary.code,
          "template.export.failed"
        );
        return Err(err);
      }
    };

    // Only published or deprecated revisions have complete data for export
    if revision.state != RevisionState::Published && revision.state != RevisionState::Deprecated {
      let err = AuthError::InvalidInput(format!(
        "cannot export revision in state '{}' — only Published or Deprecated revisions can be exported",
        revision.state
      ));
      let error_summary = template_operation_error_summary_from_auth_error(
        TemplateRegistryOperation::Export,
        "validate_revision_state",
        &err,
      );
      error!(
        revision_id = %revision_id,
        template_id = %revision.template_id,
        error = %err,
        error_code = %error_summary.code,
        "template.export.failed"
      );
      return Err(err);
    }

    // Reconstruct manifest from stored JSON
    let manifest: bundle::Manifest = match &revision.manifest {
      Some(json) => match serde_json::from_value(json.clone()) {
        Ok(manifest) => manifest,
        Err(e) => {
          let err = AuthError::InvalidInput(format!("failed to deserialize stored manifest: {e}"));
          let error_summary = template_operation_error_summary_from_auth_error(
            TemplateRegistryOperation::Export,
            "deserialize_manifest",
            &err,
          );
          error!(
            revision_id = %revision_id,
            template_id = %revision.template_id,
            error = %err,
            error_code = %error_summary.code,
            "template.export.failed"
          );
          return Err(err);
        }
      },
      None => {
        let err = AuthError::InvalidInput("revision has no stored manifest".to_string());
        let error_summary = template_operation_error_summary_from_auth_error(
          TemplateRegistryOperation::Export,
          "deserialize_manifest",
          &err,
        );
        error!(
          revision_id = %revision_id,
          template_id = %revision.template_id,
          error = %err,
          error_code = %error_summary.code,
          "template.export.failed"
        );
        return Err(err);
      }
    };

    let export_bytes = match bundle::create_export_bundle(&manifest, content_bytes, preview_bytes, localized_contents) {
      Ok(bytes) => bytes,
      Err(err) => {
        let error_summary =
          template_operation_error_summary_from_auth_error(TemplateRegistryOperation::Export, "build_bundle", &err);
        error!(
          revision_id = %revision_id,
          template_id = %revision.template_id,
          error = %err,
          error_code = %error_summary.code,
          "template.export.failed"
        );
        return Err(err);
      }
    };

    let audit = TemplateAuditContext::from_revision(&revision);
    self
      .record_audit_event(
        Level::INFO,
        TemplateRegistryAuditAction::Exported,
        TEMPLATE_EXPORT_COMPLETED_EVENT,
        &audit,
        "template revision exported",
        Some(audit_payload(
          "completed",
          "template revision exported",
          Some(serde_json::json!({
            "revision_id": revision_id,
            "template_id": revision.template_id,
            "version": revision.version,
            "export_size": export_bytes.len(),
          })),
          None,
        )),
      )
      .await;
    info!(
      revision_id = %revision_id,
      template_id = %revision.template_id,
      export_size = export_bytes.len(),
      "template.export.success"
    );

    Ok(export_bytes)
  }

  /// Export a published/deprecated revision while preserving full canonical presentation
  /// bundle entries (`layouts.template.zip`, `master.potx`, `previews/cover.webp`, and
  /// `previews/<layout-id>.webp`) alongside standard document bundles.
  #[instrument(skip(self, parsed, preview_override))]
  pub async fn export_revision_bundle(
    &self,
    revision_id: TemplateRevisionId,
    parsed: &bundle::ParsedBundle,
    preview_override: Option<&[u8]>,
  ) -> AuthResult<Vec<u8>> {
    let is_presentation = parsed.format == bundle::TemplateInputFormat::PresentationTemplateBundle
      || parsed.manifest.kind.as_deref() == Some("presentation");
    let is_diagram = parsed.format == bundle::TemplateInputFormat::DiagramTemplateBundle
      || parsed.manifest.kind.as_deref() == Some("diagram");
    if !is_presentation && !is_diagram {
      return self
        .export_revision(
          revision_id,
          &parsed.content_bytes,
          preview_override.or(parsed.preview_bytes.as_deref()),
          &parsed.localized_contents,
        )
        .await;
    }

    info!(revision_id = %revision_id, "template.export.start");
    let revision = self
      .store
      .get_revision(revision_id)
      .await?
      .ok_or_else(|| AuthError::InvalidInput("Revision not found".to_string()))?;

    if revision.state != RevisionState::Published && revision.state != RevisionState::Deprecated {
      return Err(AuthError::InvalidInput(format!(
        "cannot export revision in state '{}' — only Published or Deprecated revisions can be exported",
        revision.state
      )));
    }

    let manifest: bundle::Manifest = match &revision.manifest {
      Some(json) => serde_json::from_value(json.clone())
        .map_err(|e| AuthError::InvalidInput(format!("failed to deserialize stored manifest: {e}")))?,
      None => return Err(AuthError::InvalidInput("revision has no stored manifest".to_string())),
    };

    let export_bytes = if is_diagram {
      let diagram_sources = parsed.diagram_sources.clone();
      let diagram_previews = parsed.diagram_previews.clone();
      let cover_preview = preview_override
        .or(parsed.preview_bytes.as_deref())
        .map(ToOwned::to_owned);
      tokio::task::spawn_blocking(move || {
        bundle::create_diagram_export_bundle(&manifest, &diagram_sources, &diagram_previews, cover_preview.as_deref())
      })
      .await
      .map_err(|err| AuthError::Storage(format!("diagram bundle export worker failed: {err}")))??
    } else {
      let cover_bytes = preview_override
        .or(parsed.preview_bytes.as_deref())
        .ok_or_else(|| AuthError::InvalidInput("presentation revision is missing cover preview".to_string()))?;
      bundle::create_presentation_export_bundle(
        &manifest,
        &parsed.content_bytes,
        cover_bytes,
        &parsed.layout_previews,
        parsed.master_potx_bytes.as_deref(),
      )?
    };

    let audit = TemplateAuditContext::from_revision(&revision);
    self
      .record_audit_event(
        Level::INFO,
        TemplateRegistryAuditAction::Exported,
        TEMPLATE_EXPORT_COMPLETED_EVENT,
        &audit,
        "template revision exported",
        Some(audit_payload(
          "completed",
          "template revision exported",
          Some(serde_json::json!({
            "revision_id": revision_id,
            "template_id": revision.template_id,
            "version": revision.version,
            "export_size": export_bytes.len(),
          })),
          None,
        )),
      )
      .await;
    info!(
      revision_id = %revision_id,
      template_id = %revision.template_id,
      export_size = export_bytes.len(),
      "template.export.success"
    );

    Ok(export_bytes)
  }
}
