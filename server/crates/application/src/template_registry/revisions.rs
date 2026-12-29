// SPDX-License-Identifier: AGPL-3.0-or-later
//! Catalog transitions, revision publication, content attestation, and revision capture helpers.

use chrono::Utc;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tracing::{Level, error, info, instrument, warn};
use uuid::Uuid;

use myoxus_domain::ids::{DocId, UserId, WorkspaceId};

use crate::auth::{AuthError, AuthResult};
use crate::doc::DocSpaceKind;
use crate::ports::BlobStoragePort;

use super::audit::{
  TEMPLATE_REGISTRY_ERROR_CATALOG_VERSION, TEMPLATE_REVISION_PUBLISH_FAILED_EVENT, TEMPLATE_REVISION_PUBLISHED_EVENT,
  TemplateAuditContext, audit_payload,
};
use super::store::{CapturedRegistryDocumentRevision, PortableDatabaseRowTemplate, PublishedRegistryDocumentMetadata};
use super::{TemplateRegistryService, bundle, content};
use myoxus_domain::template_registry::*;

/// Compute SHA-256 hex digest of the given bytes.
pub(super) fn compute_content_hash(data: &[u8]) -> String {
  let mut hasher = Sha256::new();
  hasher.update(data);
  hex::encode(hasher.finalize())
}

/// Live source drift retains the existing field-free hash and immutable bundle
/// hashes stay byte-based. Native fields need stable JSON-format comparison;
/// this read-only input is never a replacement update or persisted snapshot.
pub(super) fn compute_live_content_hash(data: &[u8]) -> AuthResult<String> {
  let fingerprint = yjs::document_field::content::fingerprint_input(data)
    .map_err(|_| AuthError::Storage("template native fingerprint unavailable".into()))?;
  Ok(compute_content_hash(fingerprint.as_deref().unwrap_or(data)))
}

/// Reuse one immutable identity check for single imports and package preflight.
/// Historical raw-content blob locators keep their deployed identity semantics.
pub(super) fn ensure_same_revision_content(
  revision: &TemplateRevision,
  parsed: &bundle::ParsedBundle,
  canonical_checksum: &str,
) -> AuthResult<()> {
  let canonical_identity_changed = revision.bundle_blob_id.as_deref().is_some_and(|id| {
    id.starts_with("template-registry/bundles/")
      && id
        != format!(
          "template-registry/bundles/{}/{}/{}.zip",
          parsed.manifest.template_id, parsed.manifest.version, canonical_checksum
        )
  });
  if canonical_identity_changed
    || revision.checksum.as_deref() != Some(parsed.content_checksum.as_str())
    || revision.manifest.as_ref()
      != Some(
        &serde_json::to_value(&parsed.manifest)
          .map_err(|_| AuthError::InvalidInput("invalid template manifest".into()))?,
      )
  {
    return Err(AuthError::InvalidInput(format!(
      "template '{}' version '{}' already exists with different content",
      parsed.manifest.template_id, parsed.manifest.version
    )));
  }
  Ok(())
}

/// Compare the stored immutable payload, independently of ZIP encoder output.
/// The locator still authenticates the original archive; compression changes
/// must never replace that locator or admit changed locales or previews.
pub(super) fn ensure_same_stored_revision_content(
  revision: &TemplateRevision,
  incoming: &bundle::ParsedBundle,
  stored: &bundle::ParsedBundle,
  stored_archive_checksum: &str,
) -> AuthResult<()> {
  ensure_same_revision_content(revision, stored, stored_archive_checksum)?;
  let incoming_manifest = serde_json::to_value(&incoming.manifest)
    .map_err(|_| AuthError::InvalidInput("invalid template manifest".into()))?;
  if incoming.content_bytes != stored.content_bytes
    || incoming.localized_contents != stored.localized_contents
    || incoming.preview_bytes != stored.preview_bytes
    || incoming.layout_previews != stored.layout_previews
    || incoming.master_potx_bytes != stored.master_potx_bytes
    || incoming.diagram_sources != stored.diagram_sources
    || incoming.diagram_previews != stored.diagram_previews
    || Some(&incoming_manifest) != revision.manifest.as_ref()
  {
    return Err(AuthError::InvalidInput(format!(
      "template '{}' version '{}' already exists with different content",
      incoming.manifest.template_id, incoming.manifest.version
    )));
  }
  Ok(())
}

/// Read-only equivalent of immutable release staging. Ownership recovery may
/// attest a historical publication only against an admitted native identity,
/// complete manifest and canonical content, never an absent author alone.
pub fn attest_shipped_revision(revision: &TemplateRevision, parsed: &bundle::ParsedBundle) -> AuthResult<()> {
  let canonical =
    bundle::create_export_bundle_from_parsed(parsed).map_err(|error| AuthError::InvalidInput(error.to_string()))?;
  if revision.created_by.is_some() || revision.version != parsed.manifest.version {
    return Err(AuthError::InvalidInput(
      "publication is not the admitted system revision".into(),
    ));
  }
  ensure_same_revision_content(revision, parsed, &compute_content_hash(&canonical))
}

/// Fingerprint immutable native source identity, not its publication lifecycle.
pub fn template_revision_source_digest(revision: &TemplateRevision) -> String {
  compute_content_hash(
    &serde_json::to_vec(&(
      &revision.version,
      &revision.bundle_blob_id,
      &revision.checksum,
      &revision.manifest,
    ))
    .expect("typed immutable native revision"),
  )
}

/// One native admission check serves read preparation and the locked SQL write
/// boundary. Native delivery and accepted receipts may select retained component
/// revisions; standalone publication is not the authority for those consumers.
pub fn validate_accepted_document_source(
  entry: &TemplateCatalogEntry,
  revision: &TemplateRevision,
  source: &myoxus_domain::assistant_package::AssistantDocumentComponentSource,
  revision_digest: &str,
  client_version: u32,
) -> AuthResult<()> {
  if entry.slug != source.template_id
    || revision.version != source.version
    || entry.status != TemplateStatus::Active
    || entry.source != TemplateSource::Bundle
    || client_version < entry.min_client_version
    || revision.bundle_blob_id.is_none()
    || revision.checksum.is_none()
    || !matches!(revision.state, RevisionState::Published | RevisionState::Deprecated)
    || revision_is_guide(revision)
    || revision_is_presentation(revision)
    || revision_is_diagram(revision)
    || template_revision_source_digest(revision) != revision_digest
  {
    return Err(AuthError::InvalidInput("accepted document source unavailable".into()));
  }
  Ok(())
}

pub(crate) fn revision_is_guide(revision: &TemplateRevision) -> bool {
  revision
    .manifest
    .as_ref()
    .and_then(|manifest| manifest.get("purpose"))
    .and_then(Value::as_str)
    == Some("guide")
}

pub(crate) fn revision_is_presentation(revision: &TemplateRevision) -> bool {
  revision
    .manifest
    .as_ref()
    .and_then(|manifest| manifest.get("kind"))
    .and_then(Value::as_str)
    .is_some_and(|kind| kind.eq_ignore_ascii_case("presentation"))
}

pub(crate) fn revision_is_diagram(revision: &TemplateRevision) -> bool {
  revision
    .manifest
    .as_ref()
    .and_then(|manifest| manifest.get("kind"))
    .and_then(Value::as_str)
    .is_some_and(|kind| kind.eq_ignore_ascii_case("diagram"))
}

/// Catalog-only bundles (presentations and diagrams) are served directly from their
/// immutable revision and never materialize hidden workspace documents.
pub(crate) fn revision_is_catalog_only(revision: &TemplateRevision) -> bool {
  revision_is_presentation(revision) || revision_is_diagram(revision)
}

/// Release defaults manage reusable sources, not independent reader copies.
/// Explicit pins/manual policies are selected separately and must not use this
/// default-mode choice to override an operator decision.
pub fn shipped_default_provisioning_mode(revision: &TemplateRevision) -> ProvisioningMode {
  if revision_is_guide(revision) {
    ProvisioningMode::SeedOnce
  } else {
    ProvisioningMode::ManagedUntilLocalEdit
  }
}

impl TemplateRegistryService {
  /// Shared catalog lifecycle owner. Transports authorize/capture their actor
  /// before calling; successful committed transitions emit one existing audit.
  #[instrument(skip_all, fields(template_id = %id, status = ?status, source))]
  pub async fn transition_catalog(
    &self,
    id: TemplateCatalogEntryId,
    status: TemplateStatus,
    allow_already_active: bool,
    actor: crate::audit::AuditActor,
    audit: &crate::audit::AuditRecorder,
    source: &str,
  ) -> AuthResult<TemplateCatalogEntry> {
    let entry = self
      .store
      .commit_catalog_transition(id, status, allow_already_active)
      .await?;
    use crate::audit::{AuditCategory, AuditEvent, AuditTarget};
    let event = match status {
      TemplateStatus::Archived => "template.archive",
      TemplateStatus::Disabled => "template.disable",
      TemplateStatus::Active => "template.enable",
    };
    audit
      .record(
        AuditEvent::mutation(
          event,
          AuditCategory::Template,
          Some(AuditTarget::entity("template", id, entry.title.clone())),
          actor,
          None,
          Some(json!({ "templateId": id.to_string() })),
        )
        .with_metadata(json!({ "source": source })),
      )
      .await;
    Ok(entry)
  }

  /// Resolve a client-visible workspace document key to the server-internal
  /// document id used by the permission service.
  ///
  /// Template instances deliberately persist the external document key so
  /// GraphQL consumers can open the document without knowing the database
  /// identity. Permission checks, however, operate on `docs.id`. Keeping the
  /// conversion here avoids making suggestion code guess which identity a
  /// template instance currently exposes.
  pub async fn resolve_workspace_doc_key(&self, workspace_id: WorkspaceId, document_key: &str) -> Option<DocId> {
    let Some(doc_service) = &self.doc_service else {
      return None;
    };

    match doc_service
      .store()
      .resolve_external_doc_id(workspace_id, DocSpaceKind::Workspace, document_key)
      .await
    {
      Ok(Some(doc_id)) => Some(doc_id),
      Ok(None) => {
        let Ok(internal_id) = document_key.parse::<DocId>() else {
          return None;
        };
        match doc_service.get_metadata(internal_id).await {
          Ok(Some(doc)) if doc.workspace_id == Some(workspace_id) => Some(internal_id),
          Ok(_) => None,
          Err(error) => {
            warn!(%workspace_id, error = %error, "failed to resolve internal workspace template document id");
            None
          }
        }
      }
      Err(error) => {
        warn!(%workspace_id, error = %error, "failed to resolve workspace template document key");
        None
      }
    }
  }

  /// Publish a validated revision, making it available for workspace provisioning.
  ///
  /// Previously published revisions for the same template are deprecated.
  #[instrument(skip(self))]
  pub async fn publish_revision(&self, revision_id: TemplateRevisionId) -> AuthResult<TemplateRevision> {
    info!(revision_id = %revision_id, "template.publish.start");
    let result = self.publish_revision_with_actor(revision_id, None).await;
    match &result {
      Ok(revision) => {
        info!(
          revision_id = %revision.id,
          template_id = %revision.template_id,
          "template.publish.success"
        );
      }
      Err(err) => {
        error!(revision_id = %revision_id, error = %err, "template.publish.failed");
      }
    }
    result
  }

  #[instrument(skip(self))]
  pub async fn publish_revision_with_actor(
    &self,
    revision_id: TemplateRevisionId,
    actor_user_id: Option<UserId>,
  ) -> AuthResult<TemplateRevision> {
    info!(revision_id = %revision_id, actor_user_id = ?actor_user_id, "template.publish.start");
    let mut revision = match self.store.get_revision(revision_id).await {
      Ok(Some(revision)) => revision,
      Ok(None) => {
        let audit = TemplateAuditContext::unknown()
          .with_actor_user_id(actor_user_id)
          .with_revision_id(revision_id)
          .with_error_code("NOT_FOUND");
        let err = AuthError::NotFound(format!("revision {} not found", revision_id));
        warn!(revision_id = %revision_id, actor_user_id = ?actor_user_id, error = %err, "template.publish.failed");
        self
          .record_audit_event(
            Level::WARN,
            TemplateRegistryAuditAction::Failed,
            TEMPLATE_REVISION_PUBLISH_FAILED_EVENT,
            &audit,
            "template revision publish target not found",
            Some(audit_payload(
              "failed",
              "template revision publish target not found",
              Some(serde_json::json!({ "revision_id": revision_id })),
              Some(&err),
            )),
          )
          .await;
        return Err(err);
      }
      Err(err) => {
        error!(revision_id = %revision_id, actor_user_id = ?actor_user_id, error = %err, "template.publish.failed");
        return Err(err);
      }
    };

    if let Err(err) = revision.publish() {
      let audit =
        TemplateAuditContext::from_revision_with_error(&revision, "INVALID_INPUT").with_actor_user_id(actor_user_id);
      warn!(
        revision_id = %revision_id,
        template_id = %revision.template_id,
        actor_user_id = ?actor_user_id,
        error = %err,
        "template.publish.failed"
      );
      self
        .record_audit_event(
          Level::WARN,
          TemplateRegistryAuditAction::Failed,
          TEMPLATE_REVISION_PUBLISH_FAILED_EVENT,
          &audit,
          "template revision publish failed",
          Some(audit_payload(
            "failed",
            "template revision publish failed",
            Some(serde_json::json!({ "revision_id": revision_id, "template_id": revision.template_id })),
            Some(&AuthError::InvalidInput(err.to_string())),
          )),
        )
        .await;
      return Err(AuthError::InvalidInput(err.to_string()));
    }

    // Recheck the native transition after locking; a concurrent publication
    // cannot leave two current revisions or deprecate an operator's winner.
    revision = self.store.commit_revision_publication(revision_id).await?;
    let audit = TemplateAuditContext::from_revision(&revision).with_actor_user_id(actor_user_id);
    self
      .record_audit_event(
        Level::INFO,
        TemplateRegistryAuditAction::Published,
        TEMPLATE_REVISION_PUBLISHED_EVENT,
        &audit,
        "template revision published",
        Some(audit_payload(
          "published",
          "template revision published",
          Some(serde_json::json!({
            "template_id": revision.template_id,
            "revision_id": revision.id,
            "version": revision.version,
          })),
          None,
        )),
      )
      .await;
    info!(
      revision_id = %revision.id,
      template_id = %revision.template_id,
      actor_user_id = ?actor_user_id,
      "template.publish.success"
    );
    Ok(revision)
  }

  /// Resolve the catalog entry for feature integrations that only bind to a
  /// Template Registry catalog entry and must not duplicate registry storage.
  pub async fn get_catalog_entry_for_binding(
    &self,
    template_id: TemplateCatalogEntryId,
  ) -> AuthResult<Option<TemplateCatalogEntry>> {
    self.store.get_catalog_entry(template_id).await
  }

  /// Return the workspace-local materialization state for a catalog entry.
  ///
  /// Database row templates use this to surface detached/reconcile-required
  /// states without constructing a second template lifecycle model.
  pub async fn find_workspace_instance_for_binding(
    &self,
    workspace_id: WorkspaceId,
    template_id: TemplateCatalogEntryId,
  ) -> AuthResult<Option<WorkspaceTemplateInstance>> {
    self.store.find_instance(workspace_id, template_id).await
  }

  pub async fn is_managed_source(&self, workspace_id: WorkspaceId, doc_id: DocId) -> AuthResult<bool> {
    self.store.is_managed_source(workspace_id, doc_id).await
  }

  /// Resolve the current published revision for integrations whose use case is
  /// blocked until the Template Registry has a published target.
  pub async fn latest_published_revision_for_binding(
    &self,
    template_id: TemplateCatalogEntryId,
  ) -> AuthResult<Option<TemplateRevision>> {
    self.store.get_latest_published_revision(template_id).await
  }

  /// Create the canonical Template Registry records for one portable Database
  /// Row-template body. The materialized workspace document is the sole body
  /// source used when the Row template is later applied.
  #[instrument(skip(self, update), fields(%workspace_id, %workspace_doc_id, %actor))]
  pub async fn create_portable_database_row_template(
    &self,
    workspace_id: WorkspaceId,
    workspace_doc_id: DocId,
    title: &str,
    update: Vec<u8>,
    actor: UserId,
  ) -> AuthResult<PortableDatabaseRowTemplate> {
    let doc_service = self
      .doc_service
      .clone()
      .ok_or_else(|| AuthError::Storage("template document materialization is not configured".to_string()))?;
    let template_id = uuid::Uuid::new_v4();
    let revision_id = uuid::Uuid::new_v4();
    let now = Utc::now();
    let checksum = hex::encode(Sha256::digest(&update));
    let entry = TemplateCatalogEntry {
      id: template_id,
      slug: format!("database-row-import-{template_id}"),
      title: title.to_string(),
      description: Some("Portable Database Row template content".to_string()),
      category: Some("database-row-content".to_string()),
      tags: vec!["database".to_string(), "row-template".to_string()],
      status: TemplateStatus::Active,
      source: TemplateSource::Bundle,
      builder_version: None,
      min_client_version: 0,
      created_at: now,
      updated_at: now,
      archived_at: None,
    };
    self.store.create_catalog_entry(&entry).await?;
    let revision = TemplateRevision {
      id: revision_id,
      template_id,
      version: "1.0.0".to_string(),
      state: RevisionState::Published,
      bundle_blob_id: None,
      preview_blob_id: None,
      checksum: Some(checksum.clone()),
      manifest: Some(json!({ "format": "myoxus-database-row-content" })),
      release_notes: None,
      created_by: Some(actor),
      created_at: now,
      published_at: Some(now),
      source_format: "myoxus-database-snapshot".to_string(),
      normalizer_version: "none".to_string(),
      detected_format: "myoxus-database-row-content".to_string(),
      ignored_entries_count: 0,
      error_catalog_version: TEMPLATE_REGISTRY_ERROR_CATALOG_VERSION.to_string(),
      normalization_warnings: Vec::new(),
    };
    if let Err(error) = self.store.create_revision(&revision).await {
      let _ = self.store.delete_catalog_entry(template_id).await;
      return Err(error);
    }
    // Materialize the row-template body atomically via `PageLifecycleService`
    // so `docs.doc_kind = 'template'`, `document_template_state`, leaf content,
    // and workspace root `meta.pages` registration commit together.
    if let Err(error) = doc_service
      .create_page_from_snapshot_with_id_at(
        workspace_id,
        workspace_doc_id,
        actor,
        Some(title.to_string()),
        update,
        Some(super::bundle::TemplatePurpose::Template),
        now,
      )
      .await
    {
      let _ = self.store.delete_catalog_entry(template_id).await;
      return Err(error);
    }
    let instance = WorkspaceTemplateInstance {
      id: uuid::Uuid::new_v4(),
      workspace_id,
      template_id,
      revision_id,
      workspace_doc_id: Some(workspace_doc_id),
      workspace_doc_key: Some(workspace_doc_id.to_string()),
      state: InstanceState::Ok,
      last_applied_hash: Some(checksum.clone()),
      current_hash: Some(checksum),
      last_synced_at: Some(now),
      detached_at: None,
      retired_at: None,
      last_error_code: None,
      last_error_message: None,
      expected_hash: None,
      locale_hash: None,
    };
    if let Err(error) = self.store.create_instance(&instance).await {
      let _ = doc_service.delete_doc(workspace_id, workspace_doc_id).await;
      let _ = self.store.delete_catalog_entry(template_id).await;
      return Err(error);
    }
    Ok(PortableDatabaseRowTemplate {
      template_id,
      workspace_doc_id,
    })
  }

  #[instrument(skip(self, materialized), fields(%workspace_id, template_id = %materialized.template_id, workspace_doc_id = %materialized.workspace_doc_id))]
  pub async fn compensate_portable_database_row_template(
    &self,
    workspace_id: WorkspaceId,
    materialized: &PortableDatabaseRowTemplate,
  ) {
    if let Some(doc_service) = &self.doc_service
      && let Err(error) = doc_service
        .delete_doc(workspace_id, materialized.workspace_doc_id)
        .await
    {
      error!(
        workspace_id = %workspace_id,
        template_id = %materialized.template_id,
        workspace_doc_id = %materialized.workspace_doc_id,
        error = %error,
        "failed to compensate portable Database Row-template document"
      );
    }
    if let Err(error) = self.store.delete_catalog_entry(materialized.template_id).await {
      error!(
        workspace_id = %workspace_id,
        template_id = %materialized.template_id,
        error = %error,
        "failed to compensate portable Database Row template"
      );
    }
  }

  /// Inspect an admitted native component without reading its body or assigning
  /// a Workspace source. The caller resolves it from the server-owned delivery,
  /// which may retain a component without any standalone Library export.
  pub(crate) async fn delivered_document_source_metadata(
    &self,
    slug: &str,
    version: &str,
    locale: &str,
    client_version: u32,
  ) -> AuthResult<PublishedRegistryDocumentMetadata> {
    let entry = self
      .store
      .get_catalog_entry_by_slug(slug)
      .await?
      .ok_or_else(|| AuthError::NotFound("document template source".into()))?;
    if entry.status != TemplateStatus::Active
      || entry.source != TemplateSource::Bundle
      || client_version == 0
      || client_version < entry.min_client_version
    {
      return Err(AuthError::InvalidInput(
        "document template source is unavailable".into(),
      ));
    }
    let revision = self
      .store
      .list_revisions(entry.id, 0, 1_000)
      .await?
      .into_iter()
      .find(|revision| revision.version == version)
      .ok_or_else(|| AuthError::NotFound("document template revision".into()))?;
    if !matches!(revision.state, RevisionState::Published | RevisionState::Deprecated)
      || revision.bundle_blob_id.is_none()
      || revision.checksum.is_none()
      || revision_is_guide(&revision)
    {
      return Err(AuthError::InvalidInput(
        "document template component is not an eligible delivered page".into(),
      ));
    }
    let manifest: bundle::Manifest = serde_json::from_value(
      revision
        .manifest
        .clone()
        .ok_or_else(|| AuthError::InvalidInput("document source manifest unavailable".into()))?,
    )
    .map_err(|_| AuthError::InvalidInput("invalid document source manifest".into()))?;
    if manifest.template_id != slug || manifest.version != version {
      return Err(AuthError::InvalidInput("document source identity mismatch".into()));
    }
    let selected = manifest.select_locale(locale);
    let title = manifest
      .localized_contents
      .get(&selected)
      .map(|content| content.title.clone())
      .unwrap_or(manifest.title);
    Ok(PublishedRegistryDocumentMetadata {
      revision_id: revision.id,
      revision_digest: template_revision_source_digest(&revision),
      locale: selected,
      title,
    })
  }

  /// Capture an exact admitted component, including retained history without a
  /// standalone export. The caller owns delivery, actor and destination admission.
  pub(crate) async fn capture_delivered_document_revision(
    &self,
    slug: &str,
    version: &str,
    delivered: &[u8],
    locale: &str,
    client_version: u32,
  ) -> AuthResult<CapturedRegistryDocumentRevision> {
    let entry = self
      .store
      .get_catalog_entry_by_slug(slug)
      .await?
      .ok_or_else(|| AuthError::NotFound("document template source".into()))?;
    if entry.status != TemplateStatus::Active
      || entry.source != TemplateSource::Bundle
      || client_version < entry.min_client_version
    {
      return Err(AuthError::InvalidInput(
        "document template source is unavailable".into(),
      ));
    }
    let revision = self
      .store
      .list_revisions(entry.id, 0, 1_000)
      .await?
      .into_iter()
      .find(|revision| revision.version == version)
      .ok_or_else(|| AuthError::NotFound("document template revision".into()))?;
    if !matches!(revision.state, RevisionState::Published | RevisionState::Deprecated) || revision_is_guide(&revision) {
      return Err(AuthError::InvalidInput(
        "document template component is not an eligible delivered page".into(),
      ));
    }
    self
      .validate_delivered_document_revision(&revision, slug, version, delivered)
      .await?;
    self.capture_revision_content(&revision, locale, None).await
  }

  pub(super) async fn validate_delivered_document_revision(
    &self,
    revision: &TemplateRevision,
    slug: &str,
    version: &str,
    delivered: &[u8],
  ) -> AuthResult<()> {
    let parsed = bundle::parse_bundle_with_limits(delivered, self.bundle_zip_limits())?;
    if parsed.manifest.template_id != slug || parsed.manifest.version != version {
      return Err(AuthError::InvalidInput("document delivery identity mismatch".into()));
    }
    let canonical = bundle::create_export_bundle_from_parsed(&parsed)?;
    self
      .ensure_revision_content(revision, &parsed, &compute_content_hash(&canonical))
      .await?;
    Ok(())
  }

  /// Only a server-loaded accepted receipt may resume this exact revision.
  /// Retirement of a release version is not a switch to the new current source.
  pub(crate) async fn capture_accepted_document_revision(
    &self,
    source: &myoxus_domain::assistant_package::AssistantDocumentComponentSource,
    revision_id: Uuid,
    revision_digest: &str,
    content_digest: &str,
    locale: &str,
    client_version: u32,
  ) -> AuthResult<CapturedRegistryDocumentRevision> {
    let revision = self
      .accepted_document_revision(source, revision_id, revision_digest, client_version)
      .await?;
    let captured = self
      .capture_revision_content(&revision, locale, Some(content_digest))
      .await?;
    if captured.locale != locale {
      return Err(AuthError::InvalidInput("accepted source locale changed".into()));
    }
    Ok(captured)
  }

  pub(super) async fn accepted_document_revision(
    &self,
    source: &myoxus_domain::assistant_package::AssistantDocumentComponentSource,
    revision_id: Uuid,
    revision_digest: &str,
    client_version: u32,
  ) -> AuthResult<TemplateRevision> {
    let revision = self
      .store
      .get_revision(revision_id)
      .await?
      .ok_or_else(|| AuthError::NotFound("accepted document source".into()))?;
    let entry = self
      .store
      .get_catalog_entry(revision.template_id)
      .await?
      .ok_or_else(|| AuthError::NotFound("accepted document template".into()))?;
    validate_accepted_document_source(&entry, &revision, source, revision_digest, client_version)?;
    Ok(revision)
  }

  pub(crate) async fn capture_workspace_document_revision(
    &self,
    document: &myoxus_domain::assistant_package::AssistantPreparedDocumentMetadata,
    delivered: &[u8],
    client_version: u32,
  ) -> AuthResult<CapturedRegistryDocumentRevision> {
    let revision = self
      .accepted_document_revision(
        &document.source,
        document.source_revision_id,
        &document.source_revision_digest,
        client_version,
      )
      .await?;
    self
      .validate_delivered_document_revision(
        &revision,
        &document.source.template_id,
        &document.source.version,
        delivered,
      )
      .await?;
    let captured = self.capture_revision_content(&revision, &document.locale, None).await?;
    if captured.locale != document.locale {
      return Err(AuthError::InvalidInput("accepted source locale changed".into()));
    }
    Ok(captured)
  }

  /// Capture a workspace-eligible Registry document template revision by ID
  /// for direct or scheduled meeting protocol instantiation (MSA10-05).
  pub(crate) async fn capture_workspace_protocol_revision(
    &self,
    workspace_id: WorkspaceId,
    revision_id: TemplateRevisionId,
    locale: &str,
    allow_deprecated: bool,
  ) -> AuthResult<CapturedRegistryDocumentRevision> {
    let revision = self
      .store
      .get_revision(revision_id)
      .await?
      .ok_or_else(|| AuthError::NotFound("document template revision".into()))?;
    let entry = self
      .store
      .get_catalog_entry(revision.template_id)
      .await?
      .ok_or_else(|| AuthError::NotFound("document template source".into()))?;
    if entry.status != TemplateStatus::Active
      || entry.source != TemplateSource::Bundle
      || revision_is_guide(&revision)
      || revision_is_presentation(&revision)
      || revision_is_diagram(&revision)
    {
      return Err(AuthError::InvalidInput(
        "document template revision is not an eligible document template".into(),
      ));
    }
    let policies = self.store.list_policies_for_workspace(workspace_id).await?;
    let Some(policy) = policies.into_iter().find(|p| p.template_id == entry.id && p.is_enabled) else {
      return Err(AuthError::NotFound("document template revision".into()));
    };
    if policy.selection_mode == SelectionMode::PinnedRevision && policy.selected_revision_id != Some(revision_id) {
      return Err(AuthError::NotFound("document template revision".into()));
    }
    let effective_revision = if revision.state == RevisionState::Published {
      revision
    } else if revision.state == RevisionState::Deprecated {
      if allow_deprecated
        || (policy.selection_mode == SelectionMode::PinnedRevision && policy.selected_revision_id == Some(revision_id))
      {
        revision
      } else if policy.selection_mode == SelectionMode::Published {
        // Materialized workspace instances can briefly retain the previously
        // published revision until background reconciliation finishes; transparently
        // resolve the currently published revision for this enabled catalog entry.
        self
          .store
          .get_latest_published_revision(entry.id)
          .await?
          .ok_or_else(|| {
            AuthError::InvalidInput("document template revision is not published for this workspace".into())
          })?
      } else {
        return Err(AuthError::InvalidInput(
          "document template revision is not published for this workspace".into(),
        ));
      }
    } else {
      return Err(AuthError::InvalidInput(
        "document template revision is not published for this workspace".into(),
      ));
    };
    if revision_is_guide(&effective_revision)
      || revision_is_presentation(&effective_revision)
      || revision_is_diagram(&effective_revision)
    {
      return Err(AuthError::InvalidInput(
        "document template revision is not an eligible document template".into(),
      ));
    }
    self.capture_revision_content(&effective_revision, locale, None).await
  }

  pub(super) async fn capture_revision_content(
    &self,
    revision: &TemplateRevision,
    locale: &str,
    expected_content_digest: Option<&str>,
  ) -> AuthResult<CapturedRegistryDocumentRevision> {
    let storage = self
      .blob_storage
      .as_deref()
      .ok_or_else(|| AuthError::Storage("document template storage unavailable".into()))?;
    let bytes = self.load_revision_bundle_bytes(revision, storage).await?;
    let parsed = bundle::parse_bundle_with_limits(&bytes, self.bundle_zip_limits())?;
    ensure_same_revision_content(revision, &parsed, &compute_content_hash(&bytes))?;
    let selected = parsed.select_locale(locale);
    let raw_locale_content = parsed.content_for_locale(&selected);
    let snapshot = content::document_update(raw_locale_content, self.zip_limits)?;
    // Hash the immutable stored locale payload rather than the freshly encoded
    // Yjs update: raw Yjs payloads hash identically, while portable-snapshot
    // archives avoid false mismatches from fresh Yjs Doc client IDs and map
    // attribute iteration order on subsequent retries/reads.
    let content_digest = compute_content_hash(raw_locale_content);
    if expected_content_digest.is_some_and(|expected| expected != content_digest) {
      return Err(AuthError::InvalidInput(
        "accepted document source content changed".into(),
      ));
    }
    Ok(CapturedRegistryDocumentRevision {
      revision_id: revision.id,
      revision_digest: template_revision_source_digest(revision),
      content_digest,
      locale: selected,
      snapshot,
    })
  }

  pub(super) async fn ensure_revision_content(
    &self,
    revision: &TemplateRevision,
    incoming: &bundle::ParsedBundle,
    canonical_checksum: &str,
  ) -> AuthResult<()> {
    if let Err(error) = ensure_same_revision_content(revision, incoming, canonical_checksum) {
      let Some(storage) = self.blob_storage.as_deref() else {
        return Err(error);
      };
      let bytes = self.load_revision_bundle_bytes(revision, storage).await?;
      let stored = bundle::parse_bundle_with_limits(&bytes, self.bundle_zip_limits())?;
      ensure_same_stored_revision_content(revision, incoming, &stored, &compute_content_hash(&bytes))?;
    }
    Ok(())
  }

  pub(super) async fn load_revision_bundle_bytes(
    &self,
    revision: &TemplateRevision,
    blob_storage: &dyn BlobStoragePort,
  ) -> AuthResult<Vec<u8>> {
    let blob_id = revision
      .bundle_blob_id
      .as_deref()
      .ok_or_else(|| AuthError::InvalidInput("revision has no bundle_blob_id".to_string()))?;

    let blob_response = blob_storage
      .read_blob(blob_id)
      .await
      .map_err(|e| AuthError::Storage(format!("failed to read template bundle blob '{}': {}", blob_id, e)))?;

    Ok(blob_response.data.to_vec())
  }

  pub(super) async fn load_revision_content_bytes(
    &self,
    revision: &TemplateRevision,
    blob_storage: &dyn BlobStoragePort,
    instance: &mut WorkspaceTemplateInstance,
  ) -> AuthResult<Vec<u8>> {
    let bundle_bytes = self.load_revision_bundle_bytes(revision, blob_storage).await?;
    match bundle::parse_bundle_with_limits(&bundle_bytes, self.bundle_zip_limits()) {
      Ok(parsed) => {
        let requested = match &instance.locale_hash {
          Some(locale) => locale.clone(),
          None => {
            self
              .store
              .resolve_bundle_source_language(instance.workspace_doc_id)
              .await?
          }
        };
        let selected = parsed.select_locale(&requested);
        // Never let a revision update or UI-language change rewrite a source's
        // recorded language. Older sources acquire their existing document key.
        if instance.locale_hash.is_none() {
          instance.locale_hash = Some(if instance.workspace_doc_id.is_some() {
            requested
          } else {
            selected.clone()
          });
        }
        let prepared = content::prepare_document(parsed.content_for_locale(&selected), self.zip_limits)?;
        self
          .materialize_document_assets(instance.workspace_id, &prepared.assets)
          .await?;
        Ok(prepared.update)
      }
      Err(e) => {
        // Backward compatibility: older revisions may store raw content bytes
        // instead of a full template bundle in `bundle_blob_id`.
        warn!(
          revision_id = %revision.id,
          error = %e,
          "template bundle parse failed, falling back to raw blob content"
        );
        if instance.locale_hash.is_none() {
          instance.locale_hash = Some(
            self
              .store
              .resolve_bundle_source_language(instance.workspace_doc_id)
              .await?,
          );
        }
        content::document_update(&bundle_bytes, self.zip_limits)
      }
    }
  }
}
