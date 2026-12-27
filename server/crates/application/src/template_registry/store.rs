// SPDX-License-Identifier: AGPL-3.0-or-later
//! Persistence port [`TemplateRegistryStore`] and shared request/response contracts.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;

use myoxus_domain::ids::{DocId, UserId, WorkspaceId};

use crate::auth::{AuthError, AuthResult};

use super::audit::RevisionFormatMetadata;
use super::released_builtin::ReleasedBuiltinInstance;
use super::{bundle, suggestions};
use myoxus_domain::template_registry::*;

/// Only the explicit category denotes a section source; absent/unknown values stay ordinary templates.
pub fn is_building_block_category(category: Option<&str>) -> bool {
  category == Some("building-blocks")
}

/// Apply catalog lifecycle semantics to a locked entry. Archive deactivates
/// workspace policies in the same Store transaction; disable leaves them
/// intact, and enable never restores previously disabled policies.
/// `allow_already_active` preserves the trusted CLI's successful enable retry.
pub fn apply_catalog_transition(
  entry: &mut TemplateCatalogEntry,
  status: TemplateStatus,
  allow_already_active: bool,
  now: DateTime<Utc>,
) -> AuthResult<()> {
  if entry.status == status && !(status == TemplateStatus::Active && allow_already_active) {
    let state = match status {
      TemplateStatus::Active => "active",
      TemplateStatus::Disabled => "disabled",
      TemplateStatus::Archived => "archived",
    };
    return Err(AuthError::InvalidInput(format!("template is already {state}")));
  }
  entry.status = status;
  entry.updated_at = now;
  match status {
    TemplateStatus::Archived => entry.archived_at = Some(now),
    TemplateStatus::Active => entry.archived_at = None,
    TemplateStatus::Disabled => {}
  }
  Ok(())
}

/// Filter parameters for template registry audit event listing.
#[derive(Debug, Clone, Default)]
pub struct TemplateRegistryAuditEventFilter {
  pub action: Option<TemplateRegistryAuditAction>,
  pub event_type: Option<String>,
  pub actor_user_id: Option<UserId>,
  pub template_id: Option<TemplateCatalogEntryId>,
  pub revision_id: Option<TemplateRevisionId>,
  pub workspace_id: Option<WorkspaceId>,
  pub policy_id: Option<WorkspaceTemplatePolicyId>,
  pub instance_id: Option<WorkspaceTemplateInstanceId>,
  pub import_job_id: Option<TemplateImportJobId>,
  pub source_format: Option<String>,
  pub detected_format: Option<String>,
  pub normalizer_version: Option<String>,
  pub ignored_entries_count: Option<u32>,
  pub error_catalog_version: Option<String>,
  pub error_code: Option<String>,
  pub created_after: Option<DateTime<Utc>>,
  pub created_before: Option<DateTime<Utc>>,
}

/// Server-owned source selected for deliberate central retirement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetiringTemplateSource {
  pub instance_id: WorkspaceTemplateInstanceId,
  pub source: TemplateSource,
  pub workspace_doc_id: Option<DocId>,
  pub workspace_doc_key: Option<String>,
}

// ─── Store Port ──────────────────────────────────────────────────────────────

/// Native release intent after every immutable bundle has passed import and validation.
/// History never becomes current; only explicitly release-owned defaults follow
/// authored changes. Unknown and operator-edited native policies stay untouched.
#[derive(Debug, Clone)]
pub struct ShippedTemplateSelection {
  pub template_id: TemplateCatalogEntryId,
  pub current_revision_id: Option<TemplateRevisionId>,
  pub history_revision_ids: Vec<TemplateRevisionId>,
  pub new_workspace_default: bool,
}

#[derive(Debug, Clone, Default)]
pub struct ShippedTemplateSelectionReport {
  pub current: Vec<TemplateCatalogEntryId>,
  pub operator_current_preserved: Vec<TemplateCatalogEntryId>,
  pub history_revisions: usize,
}

/// Catalog entry paired with its authoritative template kind resolved from the active/latest revision manifest.
#[derive(Debug, Clone)]
pub struct CatalogEntryWithKind {
  pub entry: TemplateCatalogEntry,
  pub kind: Option<String>,
}

/// Advisory lock guard serializing concurrent template bundle imports for the
/// same `(slug, version)` so failed attempts never delete blobs belonging to an
/// in-flight concurrent import.
#[async_trait]
pub trait TemplateImportLockGuard: Send + Sync {
  async fn release(self: Box<Self>) -> AuthResult<()>;
}

struct NoopTemplateImportLockGuard;

#[async_trait]
impl TemplateImportLockGuard for NoopTemplateImportLockGuard {
  async fn release(self: Box<Self>) -> AuthResult<()> {
    Ok(())
  }
}

/// Persistence port for the Template Registry.
///
/// Covers CRUD operations for catalog entries, revisions, workspace policies,
/// workspace instances, and job records.  The infrastructure layer must provide
/// a concrete implementation (e.g. backed by SQLx/PostgreSQL).
#[async_trait]
pub trait TemplateRegistryStore: Send + Sync {
  /// Resolve/rank/deduplicate metadata in sets; return at most query.limit rows.
  /// Cursor validation occurs against the same ranked set, without body reads.
  async fn contextual_template_page(
    &self,
    _query: &suggestions::ContextualTemplateQuery,
  ) -> AuthResult<suggestions::ContextualTemplatePage> {
    Err(AuthError::Storage(
      "contextual template projection is unavailable".into(),
    ))
  }
  async fn contextual_guide_deliveries(
    &self,
    _workspace: WorkspaceId,
  ) -> AuthResult<Vec<suggestions::ContextualGuideDelivery>> {
    Err(AuthError::Storage("guide delivery projection is unavailable".into()))
  }
  async fn contextual_page_default_replacements(
    &self,
    _workspace: WorkspaceId,
  ) -> AuthResult<Vec<TemplatePageDefaultReplacement>> {
    Err(AuthError::Storage(
      "default replacement projection is unavailable".into(),
    ))
  }
  /// One scoped SQL inventory page, already filtered and keyset-paged. Implementors
  /// must not fetch document bodies or perform per-entry repository round-trips.
  async fn library_sources(
    &self,
    _query: &suggestions::TemplateLibraryQuery,
  ) -> AuthResult<Vec<suggestions::TemplateLibrarySource>> {
    Err(AuthError::Storage("Library inventory projection is unavailable".into()))
  }
  // ── Catalog Entries ──────────────────────────────────────────────────

  /// Insert a new template catalog entry.
  async fn create_catalog_entry(&self, entry: &TemplateCatalogEntry) -> AuthResult<()>;

  /// Fetch a catalog entry by ID, or `None` if not found.
  async fn get_catalog_entry(&self, id: TemplateCatalogEntryId) -> AuthResult<Option<TemplateCatalogEntry>>;

  /// Fetch a catalog entry by slug, or `None` if not found.
  async fn get_catalog_entry_by_slug(&self, slug: &str) -> AuthResult<Option<TemplateCatalogEntry>>;

  /// List all catalog entries, optionally filtered by status.
  async fn list_catalog_entries(
    &self,
    status_filter: Option<TemplateStatus>,
    skip: i64,
    take: i64,
  ) -> AuthResult<Vec<TemplateCatalogEntry>>;

  /// Count catalog entries, optionally filtered by status.
  async fn count_catalog_entries(&self, status_filter: Option<TemplateStatus>) -> AuthResult<i64>;

  /// List catalog entries along with their authoritative revision manifest `kind`,
  /// optionally filtered by `status_filter` and `kind_filter` (`"presentation"`, `"diagram"`, `"document"`, or a manifest kind).
  async fn list_catalog_entries_with_kind(
    &self,
    status_filter: Option<TemplateStatus>,
    kind_filter: Option<&str>,
    skip: i64,
    take: i64,
  ) -> AuthResult<Vec<CatalogEntryWithKind>> {
    let entries = self.list_catalog_entries(status_filter, skip, take).await?;
    let filter_norm = kind_filter.map(|s| s.trim().to_ascii_lowercase());
    Ok(
      entries
        .into_iter()
        .filter(|_| {
          !matches!(
            filter_norm.as_deref(),
            Some("presentation" | "presentations" | "diagram" | "diagrams")
          )
        })
        .map(|entry| CatalogEntryWithKind { entry, kind: None })
        .collect(),
    )
  }

  /// Count catalog entries optionally filtered by `status_filter` and authoritative revision `kind_filter`.
  async fn count_catalog_entries_with_kind(
    &self,
    status_filter: Option<TemplateStatus>,
    kind_filter: Option<&str>,
  ) -> AuthResult<i64> {
    let filter_norm = kind_filter.map(|s| s.trim().to_ascii_lowercase());
    if matches!(
      filter_norm.as_deref(),
      Some("presentation" | "presentations" | "diagram" | "diagrams")
    ) {
      return Ok(0);
    }
    self.count_catalog_entries(status_filter).await
  }

  /// Update a catalog entry (full replace).
  async fn update_catalog_entry(&self, entry: &TemplateCatalogEntry) -> AuthResult<()>;

  /// Atomically update only `category`, `tags`, and `updated_at` on a builtin
  /// catalog entry without clobbering concurrent `status`, `archived_at`, or
  /// `builder_version` transitions.
  async fn update_builtin_catalog_metadata(
    &self,
    id: TemplateCatalogEntryId,
    category: Option<&str>,
    tags: Option<&[String]>,
    updated_at: DateTime<Utc>,
  ) -> AuthResult<TemplateCatalogEntry>;

  /// Acquire a lock serializing concurrent bundle imports for `(slug, version)`.
  async fn acquire_import_lock(&self, _slug: &str, _version: &str) -> AuthResult<Box<dyn TemplateImportLockGuard>> {
    Ok(Box::new(NoopTemplateImportLockGuard))
  }

  /// Return `true` when any committed revision across the entire registry
  /// references `bundle_blob_id` (no pagination cap).
  async fn is_bundle_blob_referenced(&self, bundle_blob_id: &str) -> AuthResult<bool>;

  /// Raw attribution supports native retirement without inventing revision IDs.
  async fn list_released_builtin_instances(
    &self,
    _id: TemplateCatalogEntryId,
  ) -> AuthResult<Vec<ReleasedBuiltinInstance>> {
    Err(AuthError::Storage("released builtin discovery is unavailable".into()))
  }

  /// Exact attribution for native retirement; never enumerate other Workspaces
  /// merely to attest one bound source.
  async fn source_attribution(
    &self,
    workspace: WorkspaceId,
    template: TemplateCatalogEntryId,
  ) -> AuthResult<Option<ReleasedBuiltinInstance>> {
    Ok(
      self
        .list_released_builtin_instances(template)
        .await?
        .into_iter()
        .find(|row| row.workspace_id == workspace),
    )
  }

  /// Relinquish only this central source binding, retaining its document as a
  /// custom template. Never changes body, root registration or policy choices.
  async fn preserve_source_as_custom(
    &self,
    _workspace: WorkspaceId,
    _template: TemplateCatalogEntryId,
  ) -> AuthResult<()> {
    Err(AuthError::Storage("source preservation is unavailable".into()))
  }

  /// Automatic replacement rechecks eligibility while locking the policy.
  async fn begin_eligible_source_retirement(
    &self,
    _policy: &WorkspaceTemplatePolicy,
  ) -> AuthResult<Option<RetiringTemplateSource>> {
    Err(AuthError::Storage("eligible source retirement is unavailable".into()))
  }

  /// Lock the current catalog row and commit the requested lifecycle state
  /// with its policy effects atomically. Apply the shared transition rules
  /// after locking; unrelated catalog/revision/binding/default fields survive.
  async fn commit_catalog_transition(
    &self,
    id: TemplateCatalogEntryId,
    status: TemplateStatus,
    allow_already_active: bool,
  ) -> AuthResult<TemplateCatalogEntry>;

  /// Delete one catalog entry and its cascade-owned revisions/instances.
  /// Used only to compensate a newly imported portable Database Row template
  /// before any Database binding has committed.
  async fn delete_catalog_entry(&self, _id: TemplateCatalogEntryId) -> AuthResult<()> {
    Err(AuthError::Storage(
      "template catalog deletion is not implemented by this store".to_string(),
    ))
  }

  // ── Audit Events ────────────────────────────────────────────────────

  /// Insert a new template registry audit event.
  async fn create_audit_event(&self, event: &TemplateRegistryAuditEvent) -> AuthResult<()>;

  /// List audit events ordered by created_at descending, with optional filters.
  async fn list_audit_events(
    &self,
    filter: Option<TemplateRegistryAuditEventFilter>,
    skip: i64,
    take: i64,
  ) -> AuthResult<Vec<TemplateRegistryAuditEvent>>;

  // ── Revisions ────────────────────────────────────────────────────────

  /// Insert a new template revision.
  async fn create_revision(&self, revision: &TemplateRevision) -> AuthResult<()>;

  /// Fetch a revision by ID, or `None` if not found.
  async fn get_revision(&self, id: TemplateRevisionId) -> AuthResult<Option<TemplateRevision>>;

  /// List revisions for a given template, ordered by creation date descending.
  async fn list_revisions(
    &self,
    template_id: TemplateCatalogEntryId,
    skip: i64,
    take: i64,
  ) -> AuthResult<Vec<TemplateRevision>>;

  /// Find the latest published revision for a template.
  async fn get_latest_published_revision(
    &self,
    template_id: TemplateCatalogEntryId,
  ) -> AuthResult<Option<TemplateRevision>>;

  /// Update a revision (full replace). Validation writes require the stored
  /// state to remain Draft, so stale validation cannot undo publication.
  async fn update_revision(&self, revision: &TemplateRevision) -> AuthResult<()>;

  /// Publish under the same catalog-root lock used by release selection.
  async fn commit_revision_publication(&self, _revision_id: TemplateRevisionId) -> AuthResult<TemplateRevision> {
    Err(AuthError::Storage("atomic revision publication is unavailable".into()))
  }

  /// Commit the complete release selection, preserving operator state. Omitted
  /// release-owned identities lose standalone publication, not their revisions.
  async fn commit_shipped_catalog_selection(
    &self,
    _selection: &[ShippedTemplateSelection],
  ) -> AuthResult<ShippedTemplateSelectionReport> {
    Err(AuthError::Storage(
      "atomic shipped catalog selection is unavailable".into(),
    ))
  }

  // ── Workspace Policies ───────────────────────────────────────────────

  /// Insert a new workspace template policy.
  async fn create_policy(&self, policy: &WorkspaceTemplatePolicy) -> AuthResult<()>;

  /// Atomically create an explicit assignment and reactivate a historical
  /// retired binding when present. An active/non-retired binding remains a
  /// conflict; passive reconciliation never calls this operation.
  async fn create_policy_for_explicit_assignment(
    &self,
    policy: &WorkspaceTemplatePolicy,
    _revision_id: Option<TemplateRevisionId>,
  ) -> AuthResult<()> {
    self.create_policy(policy).await
  }

  /// Fetch a policy by ID.
  async fn get_policy(&self, id: WorkspaceTemplatePolicyId) -> AuthResult<Option<WorkspaceTemplatePolicy>>;

  /// List policies for a workspace.
  async fn list_policies_for_workspace(&self, workspace_id: WorkspaceId) -> AuthResult<Vec<WorkspaceTemplatePolicy>>;

  /// List policies for a template (across all workspaces).
  async fn list_policies_for_template(
    &self,
    template_id: TemplateCatalogEntryId,
  ) -> AuthResult<Vec<WorkspaceTemplatePolicy>>;

  /// Update a policy (full replace).
  async fn update_policy(&self, policy: &WorkspaceTemplatePolicy) -> AuthResult<()>;

  /// Delete a policy by ID.
  async fn delete_policy(&self, id: WorkspaceTemplatePolicyId) -> AuthResult<()>;

  // ── Workspace Instances ──────────────────────────────────────────────

  /// Insert a new workspace template instance.
  async fn create_instance(&self, instance: &WorkspaceTemplateInstance) -> AuthResult<()>;

  /// Fetch an instance by ID.
  async fn get_instance(&self, id: WorkspaceTemplateInstanceId) -> AuthResult<Option<WorkspaceTemplateInstance>>;

  /// List instances for a workspace.
  async fn list_instances_for_workspace(&self, workspace_id: WorkspaceId)
  -> AuthResult<Vec<WorkspaceTemplateInstance>>;

  /// List instances for a template (across all workspaces).
  async fn list_instances_for_template(
    &self,
    template_id: TemplateCatalogEntryId,
  ) -> AuthResult<Vec<WorkspaceTemplateInstance>>;

  /// Find the instance for a specific workspace + template combination.
  async fn find_instance(
    &self,
    workspace_id: WorkspaceId,
    template_id: TemplateCatalogEntryId,
  ) -> AuthResult<Option<WorkspaceTemplateInstance>>;

  /// Read-only projection used by document permission surfaces. Destructive
  /// writes still recheck this invariant inside their own transaction.
  async fn is_managed_source(&self, _workspace_id: WorkspaceId, _doc_id: DocId) -> AuthResult<bool> {
    Ok(false)
  }

  /// Update an instance (full replace).
  async fn update_instance(&self, instance: &WorkspaceTemplateInstance) -> AuthResult<()>;

  /// Delete a workspace template instance row by ID.
  /// Foreign keys on `document_template_state` and `template_registry_audit_events`
  /// are `ON DELETE SET NULL`, preserving audit history while pruning stale stubs.
  async fn delete_instance(&self, id: WorkspaceTemplateInstanceId) -> AuthResult<()>;

  /// Mark the current builtin or bundle source as centrally retired and return
  /// its document identity for the existing document lifecycle owner.
  async fn begin_central_source_retirement(
    &self,
    _workspace_id: WorkspaceId,
    _template_id: TemplateCatalogEntryId,
  ) -> AuthResult<Option<RetiringTemplateSource>> {
    Err(AuthError::Storage(
      "central template source retirement is not implemented by this store".to_string(),
    ))
  }

  /// Clear a retired delivery binding. Reusable sources must have been removed
  /// by the document lifecycle; ordinary guide copies remain reader-owned.
  async fn complete_central_source_retirement(
    &self,
    _workspace_id: WorkspaceId,
    _template_id: TemplateCatalogEntryId,
  ) -> AuthResult<()> {
    Err(AuthError::Storage(
      "central template source retirement completion is not implemented by this store".to_string(),
    ))
  }

  // ── Import Jobs ──────────────────────────────────────────────────────

  /// Insert a new import job record.
  async fn create_import_job(&self, job: &TemplateImportJob) -> AuthResult<()>;

  /// Fetch an import job by ID.
  async fn get_import_job(&self, id: TemplateImportJobId) -> AuthResult<Option<TemplateImportJob>>;

  /// Update an import job (full replace).
  async fn update_import_job(&self, job: &TemplateImportJob) -> AuthResult<()>;

  /// List import jobs ordered by started_at descending, with pagination.
  async fn list_import_jobs(&self, skip: i64, take: i64) -> AuthResult<Vec<TemplateImportJob>>;

  // ── Reconcile Jobs ───────────────────────────────────────────────────

  /// Insert a new reconcile job record.
  async fn create_reconcile_job(&self, job: &TemplateReconcileJob) -> AuthResult<()>;

  /// Fetch a reconcile job by ID.
  async fn get_reconcile_job(&self, id: TemplateReconcileJobId) -> AuthResult<Option<TemplateReconcileJob>>;

  /// Update a reconcile job (full replace).
  async fn update_reconcile_job(&self, job: &TemplateReconcileJob) -> AuthResult<()>;

  /// List reconcile jobs ordered by started_at descending, with pagination.
  async fn list_reconcile_jobs(&self, skip: i64, take: i64) -> AuthResult<Vec<TemplateReconcileJob>>;

  /// List durable workspace deliveries that still need queue completion.
  async fn list_recoverable_workspace_reconcile_jobs(&self, take: i64) -> AuthResult<Vec<TemplateReconcileJob>> {
    Ok(
      self
        .list_reconcile_jobs(0, take)
        .await?
        .into_iter()
        .filter(|job| {
          job.scope == ReconcileScope::Workspace
            && matches!(job.state, JobState::Pending | JobState::Running)
            && job.workspace_id.is_some()
        })
        .collect(),
    )
  }

  // ── Bulk Discovery ──────────────────────────────────────────────────

  /// List distinct workspace IDs that have at least one enabled policy.
  ///
  /// Used by the reconcileAll cron job to discover which workspaces need
  /// reconciliation.
  async fn list_distinct_policy_workspace_ids(&self) -> AuthResult<Vec<WorkspaceId>>;

  /// Stable bounded enumeration for explicit operator-run release recovery.
  /// Include Empty Workspaces: their explicit assignments still need processing.
  async fn release_workspace_ids(&self, _after: Option<WorkspaceId>, _limit: usize) -> AuthResult<Vec<WorkspaceId>> {
    Err(AuthError::Storage(
      "bounded release Workspace discovery is unavailable".into(),
    ))
  }

  /// Bounded native release delta, excluding Workspaces already represented by
  /// a pending/running Registry job. No document bodies are read here.
  async fn release_workspaces_needing_reconcile(
    &self,
    _after: Option<WorkspaceId>,
    _limit: usize,
  ) -> AuthResult<Vec<WorkspaceId>> {
    Err(AuthError::Storage("release delta discovery is unavailable".into()))
  }

  /// Missing release-owned defaults only; existing assignments and historical
  /// opt-outs are never converted into implicit assignments.
  async fn pending_release_default_ids(&self, _workspace: WorkspaceId) -> AuthResult<Vec<TemplateCatalogEntryId>> {
    Err(AuthError::Storage("release default discovery is unavailable".into()))
  }

  /// Eligible assignments of withdrawn release publications. The ordinary
  /// retirement service still rechecks policy, content and attribution fences.
  async fn withdrawn_release_policy_ids(&self, _workspace: WorkspaceId) -> AuthResult<Vec<WorkspaceTemplatePolicyId>> {
    Err(AuthError::Storage("release withdrawal discovery is unavailable".into()))
  }

  /// List distinct workspace IDs that have at least one template instance.
  ///
  /// Used by the driftScan cron job to discover which workspaces need
  /// drift scanning.
  async fn list_distinct_instance_workspace_ids(&self) -> AuthResult<Vec<WorkspaceId>>;

  // ── Builtin Bridge (P125-TPL §3) ────────────────────────────────────

  /// List all template default policies (used for workspace seeding and admin UI).
  /// See myoxus-template-registry-builtin-bridge.md §3.3.
  async fn list_default_policies(&self) -> AuthResult<Vec<TemplateDefaultPolicy>>;

  /// Insert or update a template default policy.
  async fn upsert_default_policy(&self, policy: &TemplateDefaultPolicy) -> AuthResult<()>;

  /// Insert a shipped default only when no operator-owned policy exists.
  /// Existing rows, including administrative opt-outs, remain authoritative.
  /// New persisted rows carry positive release-default ownership.
  async fn insert_default_policy_if_absent(&self, policy: &TemplateDefaultPolicy) -> AuthResult<bool> {
    let exists = self
      .list_default_policies()
      .await?
      .into_iter()
      .any(|existing| existing.template_id == policy.template_id);
    if exists {
      return Ok(false);
    }
    self.upsert_default_policy(policy).await?;
    Ok(true)
  }

  /// Flip the `apply_to_new_workspaces` flag on a default policy without replacing
  /// selection_mode / provisioning_mode.
  async fn set_default_policy_apply_flag(&self, template_id: TemplateCatalogEntryId, apply: bool) -> AuthResult<()>;

  /// Permanent native metadata, not a template policy or package default.
  async fn workspace_initial_content_policy(
    &self,
    workspace_id: WorkspaceId,
  ) -> AuthResult<myoxus_domain::entities::WorkspaceInitialContentPolicy>;

  /// Seed a new workspace by inserting one `workspace_template_policies` row per
  /// active default policy.  Single-SQL, idempotent (ON CONFLICT DO NOTHING).
  /// Returns the number of policy rows inserted.
  async fn apply_default_policies_to_new_workspace(&self, workspace_id: WorkspaceId) -> AuthResult<usize>;

  /// Atomically increment `builder_version` on a builtin catalog entry and return
  /// the new version.  Fails if the slug is not found or not `source=builtin`.
  async fn bump_builder_version(&self, slug: &str) -> AuthResult<u32>;

  /// List workspace IDs that have an active enabled policy for a given builtin slug.
  /// Used to fan out `template:reconcile-needed` push after a builder_version bump.
  async fn list_workspaces_with_builtin_slug(&self, slug: &str) -> AuthResult<Vec<WorkspaceId>>;

  /// Return the per-slug reconcile manifest for a workspace (§5+§6).
  ///
  /// Computes `expected_hash` server-side from `(slug, builder_version, locale)`,
  /// joins with the current instance state, and returns everything the client
  /// needs to run the reconcile algorithm.
  async fn list_builtin_reconcile_entries(
    &self,
    workspace_id: WorkspaceId,
    locale: &str,
  ) -> AuthResult<Vec<BuiltinReconcileEntry>>;

  /// Upsert a builtin instance after successful client-side build.
  /// Called by the `reportTemplateBuilderApplied` mutation.
  async fn upsert_builtin_instance_applied(
    &self,
    workspace_id: WorkspaceId,
    slug: &str,
    applied_hash: &str,
    locale: &str,
    doc_id: Option<&str>,
  ) -> AuthResult<()>;

  /// Attribute a newly materialized bundle document through the canonical
  /// metadata owner before the registry may expose its instance as ready.
  /// Guides keep ordinary attribution; both purposes record the chosen language.
  async fn attribute_materialized_document(
    &self,
    doc_id: DocId,
    actor_id: UserId,
    locale: &str,
    purpose: bundle::TemplatePurpose,
  ) -> AuthResult<()>;

  /// Existing source language comes from document metadata; fresh sources use
  /// the server's canonical document-default-language projection.
  async fn resolve_bundle_source_language(&self, _doc_id: Option<DocId>) -> AuthResult<String> {
    Err(AuthError::Storage(
      "bundle source language lookup is unavailable".into(),
    ))
  }

  /// Resolve the existing user actor recorded by the workspace lifecycle for
  /// server-driven document materialization.
  async fn resolve_workspace_materialization_actor(&self, _workspace_id: WorkspaceId) -> AuthResult<UserId> {
    Err(AuthError::Storage(
      "workspace materialization actor lookup is unavailable".to_string(),
    ))
  }

  /// Mark a builtin instance as retired through a server-owned lifecycle path.
  /// Client-reported trash is rejected by the application service.
  async fn retire_builtin_instance(&self, workspace_id: WorkspaceId, slug: &str) -> AuthResult<()>;
}

/// ZIP safety limits used while importing template bundles.
///
/// These values are supplied at startup from server configuration and kept on
/// the service so the bundle layer can apply them later without threading
/// additional config through every call site.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TemplateRegistryZipLimits {
  /// Maximum number of ZIP entries allowed in a template bundle.
  pub max_entries: u64,
  /// Maximum combined uncompressed size of all ZIP entries, in MB.
  pub max_total_uncompressed_size_mb: u64,
  /// Maximum uncompressed size of any single ZIP entry, in MB.
  pub max_entry_uncompressed_size_mb: u64,
  /// Maximum allowed per-entry compression ratio.
  pub max_compression_ratio: f64,
  /// Maximum allowed ZIP path length.
  pub max_path_length: u64,
}

impl Default for TemplateRegistryZipLimits {
  fn default() -> Self {
    Self {
      max_entries: 512,
      max_total_uncompressed_size_mb: 200,
      max_entry_uncompressed_size_mb: 50,
      max_compression_ratio: 200.0,
      max_path_length: 512,
    }
  }
}

/// Bounded replacement of one centrally managed default-template assignment.
#[derive(Debug, Clone)]
pub struct TemplateDefaultReplacementRequest<'a> {
  pub source_slug: &'a str,
  pub replacement_slug: &'a str,
  pub after_policy_id: Option<WorkspaceTemplatePolicyId>,
  pub limit: usize,
  pub apply: bool,
}

/// Stable per-workspace result emitted by the replacement repair owner.
#[derive(Debug, Clone, Serialize)]
pub struct TemplateDefaultReplacementResult {
  pub policy_id: WorkspaceTemplatePolicyId,
  pub workspace_id: WorkspaceId,
  pub outcome: String,
  pub detail: String,
  pub retired_source_doc_id: Option<String>,
  pub replacement_source_doc_id: Option<String>,
}

/// Exact document identity replacement consumed by synced page-default state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplatePageDefaultReplacement {
  pub retired_source_doc_id: String,
  /// None withdraws a stale preference without selecting an unrelated source.
  pub replacement_source_doc_id: Option<String>,
}

/// Post-commit acceleration only; clients can always read the current version.
#[async_trait]
pub trait TemplateBuilderNotificationPort: Send + Sync {
  async fn notify(&self, workspace_id: WorkspaceId, slug: &str, builder_version: u32) -> AuthResult<()>;
}

/// Registry and document identities created for one portable Row-template
/// body. Database import keeps this handle only until its SQL binding commits,
/// so every earlier failure can compensate both resources.
#[derive(Debug, Clone)]
pub struct PortableDatabaseRowTemplate {
  pub template_id: TemplateCatalogEntryId,
  pub workspace_doc_id: DocId,
}

#[derive(Debug, Clone)]
pub(crate) struct PublishedRegistryDocumentMetadata {
  pub revision_id: Uuid,
  pub revision_digest: String,
  pub locale: String,
  pub title: String,
}

/// In-memory content from an immutable native revision, never a receipt body.
pub(crate) struct CapturedRegistryDocumentRevision {
  pub revision_id: TemplateRevisionId,
  pub content_digest: String,
  pub revision_digest: String,
  pub locale: String,
  pub snapshot: Vec<u8>,
}

pub struct ImportTemplateBundleRequest<'a> {
  pub slug: &'a str,
  pub title: &'a str,
  pub description: Option<&'a str>,
  pub category: Option<&'a str>,
  pub tags: Vec<String>,
  pub version: &'a str,
  pub bundle_blob_id: &'a str,
  pub preview_blob_id: Option<&'a str>,
  pub checksum: &'a str,
  pub manifest: Value,
  /// Administrative imports retain their caller; server-supplied release
  /// assets intentionally have no user actor.
  pub created_by: Option<UserId>,
}

pub(super) struct ImportTemplateBundleWithMetadataRequest<'a> {
  pub(super) bundle: ImportTemplateBundleRequest<'a>,
  pub(super) revision_format_metadata: RevisionFormatMetadata,
}

#[derive(Debug)]
pub struct TemplateImportOutcome {
  pub entry: TemplateCatalogEntry,
  pub revision: TemplateRevision,
  pub warnings: Vec<bundle::ValidationError>,
  pub detected_format: bundle::BundleFormat,
  pub normalized: bool,
  pub ignored_entries_count: usize,
  pub error_catalog_version: &'static str,
}
