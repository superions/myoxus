// SPDX-License-Identifier: AGPL-3.0-or-later
//! Default template policies, builtin bridge seeding, and workspace override operations.

use chrono::Utc;
use serde_json::json;
use tracing::{Level, debug, info, instrument, trace, warn};

use myoxus_domain::ids::{UserId, WorkspaceId};

use crate::auth::{AuthError, AuthResult};

use super::TemplateRegistryService;
use super::audit::{TEMPLATE_DEFAULT_REPLACED_EVENT, TemplateAuditContext};
use super::revisions::{revision_is_guide, shipped_default_provisioning_mode};
use super::store::{
  TemplateDefaultReplacementRequest, TemplateDefaultReplacementResult, TemplatePageDefaultReplacement,
  TemplateRegistryAuditEventFilter,
};
use myoxus_domain::template_registry::*;

impl TemplateRegistryService {
  // ─── Builtin Bridge (P125-TPL §3–§7) ────────────────────────────────────

  /// Install a server-shipped bundle as a new-workspace default without
  /// replacing an operator's existing policy or opt-out.
  #[instrument(skip(self), fields(slug))]
  pub async fn ensure_shipped_default_policy(&self, slug: &str) -> AuthResult<bool> {
    let entry = self
      .store
      .get_catalog_entry_by_slug(slug)
      .await?
      .ok_or_else(|| AuthError::NotFound(format!("shipped template not found: {slug}")))?;
    if entry.source != TemplateSource::Bundle {
      return Err(AuthError::InvalidInput(format!(
        "shipped default must reference a bundle template: {slug}"
      )));
    }
    // An operator-disabled/archived identity remains a valid registered release;
    // startup must neither activate its default nor fail the whole deployment.
    if entry.status != TemplateStatus::Active {
      return Ok(false);
    }
    let revision = self
      .store
      .get_latest_published_revision(entry.id)
      .await?
      .ok_or_else(|| AuthError::InvalidInput(format!("shipped default has no published revision: {slug}")))?;
    let now = Utc::now();
    self
      .store
      .insert_default_policy_if_absent(&TemplateDefaultPolicy {
        template_id: entry.id,
        apply_to_new_workspaces: true,
        selection_mode: SelectionMode::Published,
        provisioning_mode: shipped_default_provisioning_mode(&revision),
        created_at: now,
        updated_at: now,
      })
      .await
  }

  /// Change the new-workspace flag for an existing catalog/default-policy
  /// pair without creating a policy or changing its selection semantics.
  pub async fn set_new_workspace_default_for_slug(&self, slug: &str, apply: bool) -> AuthResult<bool> {
    let Some(entry) = self.store.get_catalog_entry_by_slug(slug).await? else {
      return Ok(false);
    };
    if !self
      .store
      .list_default_policies()
      .await?
      .into_iter()
      .any(|policy| policy.template_id == entry.id)
    {
      return Ok(false);
    }
    self.store.set_default_policy_apply_flag(entry.id, apply).await?;
    Ok(true)
  }

  /// Inspect or apply a bounded, resumable replacement of eligible central
  /// assignments. Replacement materialization must be ready before the old
  /// source enters the existing retirement lifecycle.
  #[instrument(skip(self), fields(source_slug = request.source_slug, replacement_slug = request.replacement_slug, apply = request.apply))]
  pub async fn replace_default_assignments(
    &self,
    request: TemplateDefaultReplacementRequest<'_>,
  ) -> AuthResult<Vec<TemplateDefaultReplacementResult>> {
    self.replace_default_assignments_inner(request, None).await
  }

  pub(super) async fn replace_default_assignments_inner(
    &self,
    request: TemplateDefaultReplacementRequest<'_>,
    only_policy: Option<WorkspaceTemplatePolicyId>,
  ) -> AuthResult<Vec<TemplateDefaultReplacementResult>> {
    if request.limit == 0 || request.limit > 500 {
      return Err(AuthError::InvalidInput(
        "replacement limit must be between 1 and 500".to_string(),
      ));
    }
    if request.source_slug == request.replacement_slug {
      return Err(AuthError::InvalidInput(
        "source and replacement template slugs must differ".to_string(),
      ));
    }
    let source = self
      .store
      .get_catalog_entry_by_slug(request.source_slug)
      .await?
      .ok_or_else(|| AuthError::NotFound(format!("source template not found: {}", request.source_slug)))?;
    let replacement = self
      .store
      .get_catalog_entry_by_slug(request.replacement_slug)
      .await?
      .ok_or_else(|| AuthError::NotFound(format!("replacement template not found: {}", request.replacement_slug)))?;
    if replacement.source != TemplateSource::Bundle || replacement.status != TemplateStatus::Active {
      return Err(AuthError::InvalidInput(
        "replacement template must be an active bundle".to_string(),
      ));
    }
    if self
      .store
      .get_latest_published_revision(replacement.id)
      .await?
      .is_none()
    {
      return Err(AuthError::InvalidInput(
        "replacement template has no published revision".to_string(),
      ));
    }

    let policies = if let Some(id) = only_policy {
      self
        .store
        .get_policy(id)
        .await?
        .filter(|policy| policy.template_id == source.id)
        .into_iter()
        .collect()
    } else {
      self.store.list_policies_for_template(source.id).await?
    };
    let start = match request.after_policy_id {
      Some(after) => policies
        .iter()
        .position(|policy| policy.id == after)
        .map(|index| index + 1)
        .ok_or_else(|| AuthError::InvalidInput("after-policy-id is not a source assignment".to_string()))?,
      None => 0,
    };
    let mut results = Vec::new();
    for source_policy in policies.into_iter().skip(start).take(request.limit) {
      let mut result = TemplateDefaultReplacementResult {
        policy_id: source_policy.id,
        workspace_id: source_policy.workspace_id,
        outcome: "preserved".to_string(),
        detail: String::new(),
        retired_source_doc_id: None,
        replacement_source_doc_id: None,
      };
      if !source_policy.is_enabled {
        result.detail = "source assignment is explicitly disabled".to_string();
        results.push(result);
        continue;
      }
      if source_policy.selection_mode != SelectionMode::Published
        || source_policy.provisioning_mode != ProvisioningMode::ManagedUntilLocalEdit
      {
        result.detail = "source assignment has an explicit pin or provisioning choice".to_string();
        results.push(result);
        continue;
      }
      let source_instance = self
        .store
        .list_instances_for_workspace(source_policy.workspace_id)
        .await?
        .into_iter()
        .find(|instance| instance.template_id == source.id);
      if source_instance
        .as_ref()
        .is_some_and(|instance| instance.state == InstanceState::Detached)
      {
        result.detail = "source instance is detached".to_string();
        results.push(result);
        continue;
      }
      let source_revision = if let Some(instance) = source_instance
        .as_ref()
        .filter(|instance| instance.workspace_doc_id.is_some())
      {
        let revision = self.unchanged_source_revision(instance).await?;
        if revision.is_none() {
          if request.apply {
            self
              .store
              .preserve_source_as_custom(source_policy.workspace_id, source.id)
              .await?;
          }
          result.detail = "source has live edits; retained as a custom template".into();
          results.push(result);
          continue;
        }
        revision
      } else {
        None
      };
      result.retired_source_doc_id = source_instance.as_ref().and_then(|instance| {
        instance
          .workspace_doc_key
          .clone()
          .or_else(|| instance.workspace_doc_id.map(|id| id.to_string()))
      });

      let replacement_policy = self
        .store
        .list_policies_for_workspace(source_policy.workspace_id)
        .await?
        .into_iter()
        .find(|policy| policy.template_id == replacement.id);
      if replacement_policy.as_ref().is_some_and(|policy| {
        !policy.is_enabled
          || policy.selection_mode != SelectionMode::Published
          || policy.provisioning_mode != ProvisioningMode::ManagedUntilLocalEdit
      }) {
        result.detail = "replacement assignment has an explicit disable, pin or provisioning choice".to_string();
        results.push(result);
        continue;
      }

      if !request.apply {
        result.outcome = "would-replace".to_string();
        result.detail = "eligible central assignment".to_string();
        results.push(result);
        continue;
      }

      if replacement_policy.is_none() {
        self
          .assign_template_to_workspace(
            source_policy.workspace_id,
            replacement.id,
            SelectionMode::Published,
            None,
            ProvisioningMode::ManagedUntilLocalEdit,
          )
          .await?;
      }
      // This explicit mapping must materialize its replacement before driving
      // release withdrawals; otherwise the old body could disappear too early.
      self
        .reconcile_workspace_templates_inner(source_policy.workspace_id, None)
        .await?;
      let replacement_instance = self
        .store
        .find_instance(source_policy.workspace_id, replacement.id)
        .await?
        .filter(|instance| instance.state == InstanceState::Ok)
        .ok_or_else(|| AuthError::Storage("replacement source did not become ready".to_string()))?;
      result.replacement_source_doc_id = replacement_instance
        .workspace_doc_key
        .clone()
        .or_else(|| replacement_instance.workspace_doc_id.map(|id| id.to_string()));
      if let (Some(retired_doc_id), Some(replacement_doc_id)) = (
        result.retired_source_doc_id.as_ref(),
        result.replacement_source_doc_id.as_ref(),
      ) {
        let already_recorded = self
          .store
          .list_audit_events(
            Some(TemplateRegistryAuditEventFilter {
              event_type: Some(TEMPLATE_DEFAULT_REPLACED_EVENT.to_string()),
              policy_id: Some(source_policy.id),
              ..TemplateRegistryAuditEventFilter::default()
            }),
            0,
            1,
          )
          .await?
          .into_iter()
          .next()
          .is_some();
        if !already_recorded {
          self
            .persist_audit_event(
              Level::INFO,
              TemplateRegistryAuditAction::Updated,
              TEMPLATE_DEFAULT_REPLACED_EVENT,
              &TemplateAuditContext::unknown()
                .with_workspace_id(source_policy.workspace_id)
                .with_template_id(replacement.id)
                .with_policy_id(source_policy.id)
                .with_instance_id(replacement_instance.id),
              "template default source replacement confirmed",
              Some(json!({
                "retired_source_doc_id": retired_doc_id,
                "replacement_source_doc_id": replacement_doc_id,
                "source_template_id": source.id,
                "replacement_template_id": replacement.id,
              })),
            )
            .await?;
        }
      }
      self
        .retire_template_assignment_inner(source_policy.id, None, source_revision, true)
        .await?;
      result.outcome = "replaced".to_string();
      result.detail = "replacement delivered before central source retirement".to_string();
      results.push(result);
    }
    Ok(results)
  }

  /// Return completed source replacements/withdrawals for compare-and-set
  /// migration of synced preferences. Pending intents never change a live source.
  pub async fn page_default_replacements(
    &self,
    workspace_id: WorkspaceId,
  ) -> AuthResult<Vec<TemplatePageDefaultReplacement>> {
    let events = self
      .store
      .list_audit_events(
        Some(TemplateRegistryAuditEventFilter {
          event_type: Some(TEMPLATE_DEFAULT_REPLACED_EVENT.to_string()),
          workspace_id: Some(workspace_id),
          ..TemplateRegistryAuditEventFilter::default()
        }),
        0,
        200,
      )
      .await?;
    let mut seen = std::collections::HashSet::new();
    let mut replacements = Vec::new();
    for event in events {
      let Some(payload) = event.payload_json else {
        continue;
      };
      let Some(retired) = payload.get("retired_source_doc_id").and_then(|value| value.as_str()) else {
        continue;
      };
      if retired.is_empty() || seen.contains(retired) {
        continue;
      }
      let Some(documents) = &self.doc_service else {
        continue;
      };
      // An edited source may have been preserved as custom after a failed
      // retirement. Its old Registry slot alone cannot attest physical deletion.
      let Ok(key) = myoxus_domain::document_key::DocumentKey::parse(retired.to_owned()) else {
        continue;
      };
      if documents
        .resolve_document_key(workspace_id, crate::doc::DocSpaceKind::Workspace, &key)
        .await?
        .is_some()
      {
        continue;
      }
      if let Ok(id) = uuid::Uuid::parse_str(retired)
        && documents
          .get_metadata_including_deleted(id)
          .await?
          .is_some_and(|document| document.workspace_id == Some(workspace_id) && document.userspace_owner_id.is_none())
      {
        continue;
      }
      let replacement = payload
        .get("replacement_source_doc_id")
        .and_then(|value| value.as_str())
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
      seen.insert(retired.to_string());
      replacements.push(TemplatePageDefaultReplacement {
        retired_source_doc_id: retired.to_string(),
        replacement_source_doc_id: replacement,
      });
    }
    Ok(replacements)
  }

  /// Seed a new workspace with workspace_template_policies from active default
  /// policies and immediately schedule materialization through the Registry
  /// queue. Assignment and delivery are both required for success.
  ///
  /// Returns the count of policy rows inserted. Idempotent.
  /// See §3.3 and S-03 in todo/server.md.
  #[instrument(skip(self), fields(%workspace_id))]
  pub async fn seed_default_policies_for_workspace(&self, workspace_id: WorkspaceId) -> AuthResult<usize> {
    if self.store.workspace_initial_content_policy(workspace_id).await?
      == myoxus_domain::entities::WorkspaceInitialContentPolicy::Empty
    {
      return Ok(0);
    }
    let count = self.store.apply_default_policies_to_new_workspace(workspace_id).await?;
    let reconcile_job_id = if count > 0 {
      Some(self.schedule_workspace_reconcile(workspace_id).await?)
    } else {
      None
    };
    info!(
      target: "myoxus::workspace::create",
      %workspace_id,
      slugs_seeded = count,
      ?reconcile_job_id,
      "workspace seeded with default template policies"
    );
    Ok(count)
  }

  /// Return the per-slug reconcile manifest for a workspace (§5+§6 algorithm).
  ///
  /// Computes `expected_hash` server-side, joins existing instance state, and
  /// returns a structured list for the `workspaceTemplateReconcileSlugs` GQL query.
  #[instrument(skip(self), fields(%workspace_id, locale))]
  pub async fn query_builtin_reconcile_slugs(
    &self,
    workspace_id: WorkspaceId,
    locale: &str,
  ) -> AuthResult<Vec<BuiltinReconcileEntry>> {
    if self.store.workspace_initial_content_policy(workspace_id).await?
      == myoxus_domain::entities::WorkspaceInitialContentPolicy::Empty
    {
      return Ok(Vec::new());
    }
    let entries = self.store.list_builtin_reconcile_entries(workspace_id, locale).await?;
    debug!(
      target: "myoxus::template_registry::reconcile",
      %workspace_id,
      locale,
      slug_count = entries.len(),
      "builtin reconcile manifest computed"
    );
    Ok(entries)
  }

  /// Record that the client successfully completed a missing builtin source.
  ///
  /// Called by `reportTemplateBuilderApplied` GQL mutation.
  #[instrument(skip(self), fields(%workspace_id, slug))]
  pub async fn report_builder_applied(
    &self,
    workspace_id: WorkspaceId,
    slug: &str,
    applied_hash: &str,
    locale: &str,
    doc_id: Option<&str>,
  ) -> AuthResult<()> {
    let entry = self
      .store
      .list_builtin_reconcile_entries(workspace_id, locale)
      .await?
      .into_iter()
      .find(|entry| entry.slug == slug)
      .ok_or_else(|| {
        AuthError::InvalidInput(format!(
          "no active builtin template policy for workspace {workspace_id} and slug {slug}"
        ))
      })?;
    if entry.expected_hash != applied_hash {
      return Err(AuthError::InvalidInput(format!(
        "stale builtin template completion for slug {slug}"
      )));
    }
    self
      .store
      .upsert_builtin_instance_applied(workspace_id, slug, applied_hash, locale, doc_id)
      .await?;
    trace!(
      target: "myoxus::template_registry::reconcile",
      %workspace_id,
      slug,
      applied_hash,
      locale,
      "builder applied reported"
    );
    Ok(())
  }

  /// Compatibility endpoint for deployed clients. Retirement remains a
  /// server-owned lifecycle decision, so the client request is rejected.
  #[instrument(skip(self), fields(%workspace_id, slug))]
  pub async fn report_builder_trashed(&self, workspace_id: WorkspaceId, slug: &str) -> AuthResult<()> {
    Err(AuthError::InvalidInput(format!(
      "client-reported retirement is unsupported for server-owned builtin source {slug} in workspace {workspace_id}"
    )))
  }

  /// Bump `builder_version` for a builtin slug by 1.
  ///
  /// Returns the committed version and targeted workspaces, not guaranteed
  /// deliveries. Notification failures never undo or retry the increment.
  /// See §3.1 + §5 + S-05.
  #[instrument(skip(self))]
  pub async fn bump_builder_version(&self, slug: &str) -> AuthResult<(u32, Vec<WorkspaceId>)> {
    let new_version = self.store.bump_builder_version(slug).await?;
    let affected = self.store.list_workspaces_with_builtin_slug(slug).await?;
    if let Some(port) = &self.builder_notifications {
      for workspace_id in &affected {
        if port.notify(*workspace_id, slug, new_version).await.is_err() {
          warn!(%workspace_id, slug, new_version, "committed builder notification failed");
        }
      }
    }
    info!(
      target: "myoxus::template_registry::admin",
      slug,
      new_version,
      affected_workspaces = affected.len(),
      "builder_version bumped"
    );
    Ok((new_version, affected))
  }

  /// List all default policies (used by admin UI).
  #[instrument(skip(self))]
  pub async fn list_default_policies(&self) -> AuthResult<Vec<TemplateDefaultPolicy>> {
    self.store.list_default_policies().await
  }

  /// Update a default policy (admin UI / CLI).
  #[instrument(skip(self, policy), fields(template_id = %policy.template_id))]
  pub async fn set_default_policy(&self, mut policy: TemplateDefaultPolicy) -> AuthResult<()> {
    if policy.selection_mode == SelectionMode::PinnedRevision {
      return Err(AuthError::InvalidInput(
        "default policies must use published selection mode".to_string(),
      ));
    }
    let revision = self.store.get_latest_published_revision(policy.template_id).await?;
    if revision.as_ref().is_some_and(revision_is_guide) {
      policy.provisioning_mode = ProvisioningMode::SeedOnce;
    }
    self.store.upsert_default_policy(&policy).await
  }

  /// Update the `apply_to_new_workspaces` flag on a default policy.
  #[instrument(skip(self))]
  pub async fn set_default_policy_apply_flag(
    &self,
    template_id: TemplateCatalogEntryId,
    apply: bool,
  ) -> AuthResult<()> {
    self.store.set_default_policy_apply_flag(template_id, apply).await
  }

  /// Update metadata for a builtin template (category, tags only — content is immutable).
  ///
  /// Enforces §6.4: builtin content (title, description, builder_version) cannot be
  /// changed via the admin API; only `category` and `tags` are writable.
  /// Returns `Err` if the caller attempts to mutate a forbidden field.
  #[instrument(skip(self))]
  pub async fn update_builtin_metadata(
    &self,
    template_id: TemplateCatalogEntryId,
    category: Option<String>,
    tags: Option<Vec<String>>,
    actor: Option<UserId>,
  ) -> AuthResult<TemplateCatalogEntry> {
    let entry = self
      .store
      .update_builtin_catalog_metadata(template_id, category.as_deref(), tags.as_deref(), Utc::now())
      .await?;

    // Audit: metadata changed
    let audit_ctx = TemplateAuditContext {
      actor_user_id: actor,
      template_id: Some(entry.id),
      ..TemplateAuditContext::unknown()
    };
    self
      .record_audit_event(
        Level::INFO,
        TemplateRegistryAuditAction::Updated,
        "template.metadata_changed",
        &audit_ctx,
        "builtin template metadata updated",
        None,
      )
      .await;

    info!(
      target: "myoxus::template_registry::admin",
      template_id = %entry.id,
      slug = %entry.slug,
      "builtin template metadata updated"
    );
    Ok(entry)
  }

  /// Set per-workspace template override (enable/disable, provisioning_mode).
  ///
  /// Called by `setWorkspaceTemplateOverride` GQL mutation (S-07).
  #[instrument(skip(self), fields(%workspace_id, %template_id))]
  pub async fn set_workspace_template_override(
    &self,
    workspace_id: WorkspaceId,
    template_id: TemplateCatalogEntryId,
    is_enabled: bool,
    provisioning_mode: Option<ProvisioningMode>,
    actor: Option<UserId>,
  ) -> AuthResult<()> {
    let policies = self.store.list_policies_for_workspace(workspace_id).await?;
    let mut policy = policies
      .into_iter()
      .find(|p| p.template_id == template_id)
      .ok_or_else(|| {
        AuthError::InvalidInput(format!(
          "no policy for template {template_id} in workspace {workspace_id}"
        ))
      })?;

    if !policy.is_enabled && is_enabled {
      let entry = self
        .store
        .get_catalog_entry(template_id)
        .await?
        .ok_or_else(|| AuthError::NotFound(format!("template {template_id} not found")))?;
      if let Err(err) = entry.can_assign() {
        return Err(AuthError::InvalidInput(err.to_string()));
      }
    }

    policy.is_enabled = is_enabled;
    if let Some(mode) = provisioning_mode {
      let revision = match policy.selected_revision_id {
        Some(id) if policy.selection_mode == SelectionMode::PinnedRevision => self.store.get_revision(id).await?,
        _ => self.store.get_latest_published_revision(template_id).await?,
      };
      policy.provisioning_mode = if revision.as_ref().is_some_and(revision_is_guide) {
        ProvisioningMode::SeedOnce
      } else {
        mode
      };
    }
    policy.updated_at = Utc::now();

    self.store.update_policy(&policy).await?;

    // Audit
    let audit_ctx = TemplateAuditContext {
      actor_user_id: actor,
      template_id: Some(template_id),
      workspace_id: Some(workspace_id),
      policy_id: Some(policy.id),
      ..TemplateAuditContext::unknown()
    };
    self
      .record_audit_event(
        Level::INFO,
        TemplateRegistryAuditAction::Updated,
        "template.workspace_override_applied",
        &audit_ctx,
        "workspace template override applied",
        None,
      )
      .await;

    info!(
      target: "myoxus::template_registry::admin",
      %workspace_id,
      %template_id,
      is_enabled,
      "workspace template override applied"
    );
    Ok(())
  }
}
