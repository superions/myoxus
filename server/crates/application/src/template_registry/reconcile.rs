// SPDX-License-Identifier: AGPL-3.0-or-later
//! Workspace template reconciliation, materialization, asset publishing, and drift scanning.

use chrono::Utc;
use serde_json::json;
use tracing::{Level, debug, error, info, instrument, trace, warn};

use myoxus_domain::ids::WorkspaceId;

use crate::auth::{AuthError, AuthResult};
use crate::doc::{DocRevisionCheckedUpdateOutcome, DocService, canonical_yjs_revision};
use crate::ports::BlobStoragePort;

use super::audit::{
  TEMPLATE_DRIFT_SCAN_FAILED_EVENT, TEMPLATE_DRIFT_SCAN_STARTED_EVENT, TEMPLATE_INSTANCE_DETACHED_EVENT,
  TEMPLATE_INSTANCE_RETIRED_EVENT, TEMPLATE_RECONCILE_COMPLETED_EVENT, TEMPLATE_RECONCILE_FAILED_EVENT,
  TEMPLATE_RECONCILE_STARTED_EVENT, TEMPLATE_RECONCILE_WORKSPACE_JOB, TEMPLATE_REGISTRY_QUEUE, TemplateAuditContext,
  TemplateRegistryMetricGuard, TemplateRegistryOperation, audit_error_code, audit_payload,
  is_workspace_instance_unique_violation, template_operation_error_summary_from_auth_error,
};
use super::revisions::{compute_live_content_hash, revision_is_catalog_only, revision_is_guide};
use super::{TemplateRegistryService, bundle, content};
use myoxus_domain::template_registry::*;

impl TemplateRegistryService {
  /// Reconcile template instances for a workspace.
  ///
  /// For each active policy:
  /// - If no instance exists, materialize a new one (Phase 5).
  /// - If instance exists and is unmodified, update to the target revision.
  /// - If instance has local changes, detach it.
  /// - If policy was removed, retire the instance.
  ///
  /// **Materialization (Phase 5)**: When `doc_service` and `blob_storage` are
  /// available, new instances are fully materialized — bundle content is read
  /// from blob storage, a workspace document is created, and the content hash
  /// is recorded. Missing materialization dependencies fail before any write.
  #[instrument(skip(self))]
  pub async fn reconcile_workspace_templates(
    &self,
    workspace_id: WorkspaceId,
  ) -> AuthResult<Vec<WorkspaceTemplateInstance>> {
    // This is the existing mutating Registry operation, not a source read.
    // Release publication schedules it independently of Library activity.
    for template_id in self.store.pending_release_default_ids(workspace_id).await? {
      self
        .assign_template_to_workspace(
          workspace_id,
          template_id,
          SelectionMode::Published,
          None,
          ProvisioningMode::ManagedUntilLocalEdit,
        )
        .await?;
    }
    for policy_id in self.store.withdrawn_release_policy_ids(workspace_id).await? {
      self.retire_unchanged_template_assignment(policy_id).await?;
    }
    self.reconcile_workspace_templates_inner(workspace_id, None).await
  }

  /// Apply one explicitly selected revision to a manual-update assignment.
  ///
  /// The regular reconcile path continues to report availability only. This
  /// entry point validates Admin intent and then uses the same document lock,
  /// revision check, and instance persistence path as managed updates.
  #[instrument(skip(self), fields(%workspace_id, %template_id, %revision_id))]
  pub async fn apply_manual_update(
    &self,
    workspace_id: WorkspaceId,
    template_id: TemplateCatalogEntryId,
    revision_id: TemplateRevisionId,
  ) -> AuthResult<WorkspaceTemplateInstance> {
    let policy = self
      .store
      .list_policies_for_workspace(workspace_id)
      .await?
      .into_iter()
      .find(|policy| policy.template_id == template_id)
      .ok_or_else(|| AuthError::NotFound("template assignment not found".to_string()))?;
    if !policy.is_enabled {
      return Err(AuthError::InvalidInput(
        "manual update requires an enabled assignment".to_string(),
      ));
    }
    let entry = self
      .store
      .get_catalog_entry(template_id)
      .await?
      .ok_or_else(|| AuthError::NotFound("template not found".to_string()))?;
    entry
      .can_assign()
      .map_err(|error| AuthError::InvalidInput(error.to_string()))?;
    let revision = self
      .store
      .get_revision(revision_id)
      .await?
      .ok_or_else(|| AuthError::NotFound("template revision not found".to_string()))?;
    if revision.template_id != template_id
      || !matches!(revision.state, RevisionState::Published | RevisionState::Deprecated)
    {
      return Err(AuthError::InvalidInput(
        "the selected revision is not usable for this template".to_string(),
      ));
    }
    if revision_is_catalog_only(&revision) {
      return Err(AuthError::InvalidInput(
        "presentation and diagram templates are catalog-only and cannot be manually materialized".to_string(),
      ));
    }
    if !revision_is_guide(&revision) && policy.provisioning_mode != ProvisioningMode::ManualUpdate {
      return Err(AuthError::InvalidInput(
        "manual update requires a manual-update assignment".into(),
      ));
    }

    let mut instance = self
      .reconcile_workspace_templates_inner(workspace_id, Some((template_id, revision.id)))
      .await?
      .into_iter()
      .find(|instance| instance.template_id == template_id)
      .ok_or_else(|| AuthError::NotFound("template instance not found".to_string()))?;
    if instance.revision_id != revision_id || instance.state != InstanceState::Ok {
      if instance.state == InstanceState::Error && instance.revision_id != revision_id {
        instance.state = InstanceState::UpdateAvailable;
        self.store.update_instance(&instance).await?;
      }
      return Err(AuthError::Storage(
        instance
          .last_error_message
          .clone()
          .unwrap_or_else(|| "manual template update could not be applied".to_string()),
      ));
    }
    Ok(instance)
  }

  #[instrument(skip(self, manual_update), fields(%workspace_id))]
  pub(super) async fn reconcile_workspace_templates_inner(
    &self,
    workspace_id: WorkspaceId,
    manual_update: Option<(TemplateCatalogEntryId, TemplateRevisionId)>,
  ) -> AuthResult<Vec<WorkspaceTemplateInstance>> {
    // Empty suppresses default-policy seeding, not its existing explicit
    // assignments. This path reconciles native policy rows only; it never adds
    // defaults or turns an Empty Workspace into a starter kit.
    let mut metric_guard = TemplateRegistryMetricGuard::new(self.telemetry.clone(), TEMPLATE_RECONCILE_FAILED_EVENT);
    if self.doc_service.is_none() || self.blob_storage.is_none() {
      return Err(AuthError::Storage(
        "template materialization dependencies are unavailable".into(),
      ));
    }
    info!(workspace_id = %workspace_id, "template.reconcile.start");
    let policies = match self.store.list_policies_for_workspace(workspace_id).await {
      Ok(policies) => policies,
      Err(err) => {
        let error_summary =
          template_operation_error_summary_from_auth_error(TemplateRegistryOperation::Reconcile, "load_policies", &err);
        error!(
          workspace_id = %workspace_id,
          error = %err,
          error_code = %error_summary.code,
          "template.reconcile.failed"
        );
        return Err(err);
      }
    };
    let existing_instances = match self.store.list_instances_for_workspace(workspace_id).await {
      Ok(instances) => instances,
      Err(err) => {
        let error_summary = template_operation_error_summary_from_auth_error(
          TemplateRegistryOperation::Reconcile,
          "load_instances",
          &err,
        );
        error!(
          workspace_id = %workspace_id,
          error = %err,
          error_code = %error_summary.code,
          "template.reconcile.failed"
        );
        return Err(err);
      }
    };
    let reconcile_audit = TemplateAuditContext::unknown().with_workspace_id(workspace_id);
    self
      .record_audit_event(
        Level::INFO,
        TemplateRegistryAuditAction::Reconciled,
        TEMPLATE_RECONCILE_STARTED_EVENT,
        &reconcile_audit,
        "template reconcile started",
        Some(audit_payload(
          "started",
          "template reconcile started",
          Some(serde_json::json!({
            "workspace_id": workspace_id,
            "policy_count": policies.len(),
            "instance_count": existing_instances.len(),
          })),
          None,
        )),
      )
      .await;
    let mut results = Vec::new();
    let mut active_template_ids = std::collections::HashSet::new();
    let mut deleted_catalog_only_instance_ids = std::collections::HashSet::new();

    if manual_update.is_none() {
      // Self-heal any stale catalog-only (presentation/diagram) instance stubs up front
      // before policy/archive/orphan guards so upgraded workspaces prune them in one pass.
      for inst in &existing_instances {
        if inst.workspace_doc_id.is_some() {
          continue;
        }
        if self
          .store
          .get_revision(inst.revision_id)
          .await?
          .as_ref()
          .is_some_and(revision_is_catalog_only)
        {
          self.store.delete_instance(inst.id).await?;
          deleted_catalog_only_instance_ids.insert(inst.id);
          info!(
            workspace_id = %workspace_id,
            template_id = %inst.template_id,
            revision_id = %inst.revision_id,
            instance_id = %inst.id,
            state = %inst.state,
            "template.reconcile.cleaned_catalog_only_instance"
          );
        }
      }
    }

    for policy in &policies {
      active_template_ids.insert(policy.template_id);
      if manual_update
        .as_ref()
        .is_some_and(|(template_id, _)| policy.template_id != *template_id)
      {
        continue;
      }
      if !policy.is_enabled {
        continue;
      }

      let catalog_entry = match self.store.get_catalog_entry(policy.template_id).await {
        Ok(entry) => entry,
        Err(err) => {
          error!(
            workspace_id = %workspace_id,
            template_id = %policy.template_id,
            policy_id = %policy.id,
            error = %err,
            "template.reconcile.failed"
          );
          return Err(err);
        }
      };
      if matches!(
        catalog_entry.as_ref().map(|entry| entry.status),
        Some(TemplateStatus::Archived)
      ) {
        warn!(
          workspace_id = %workspace_id,
          template_id = %policy.template_id,
          policy_id = %policy.id,
          "template.reconcile.skip_archived_catalog_entry"
        );
        continue;
      }
      if matches!(
        catalog_entry.as_ref().map(|entry| entry.source),
        Some(TemplateSource::Builtin)
      ) {
        trace!(
          workspace_id = %workspace_id,
          template_id = %policy.template_id,
          policy_id = %policy.id,
          "template.reconcile.skip_builtin_bridge_policy"
        );
        continue;
      }

      // Resolve target revision
      let target_revision = if let Some((_, revision_id)) = manual_update
        .as_ref()
        .filter(|(template_id, _)| *template_id == policy.template_id)
      {
        self.store.get_revision(*revision_id).await?
      } else {
        match policy.selection_mode {
          SelectionMode::Published => match self.store.get_latest_published_revision(policy.template_id).await {
            Ok(revision) => revision,
            Err(err) => {
              let error_summary = template_operation_error_summary_from_auth_error(
                TemplateRegistryOperation::Reconcile,
                "resolve_target_revision",
                &err,
              );
              error!(
                workspace_id = %workspace_id,
                policy_id = %policy.id,
                template_id = %policy.template_id,
                error = %err,
                error_code = %error_summary.code,
                "template.reconcile.failed"
              );
              return Err(err);
            }
          },
          SelectionMode::PinnedRevision => {
            if let Some(rev_id) = policy.selected_revision_id {
              match self.store.get_revision(rev_id).await {
                Ok(revision) => revision,
                Err(err) => {
                  let error_summary = template_operation_error_summary_from_auth_error(
                    TemplateRegistryOperation::Reconcile,
                    "resolve_target_revision",
                    &err,
                  );
                  error!(
                    workspace_id = %workspace_id,
                    policy_id = %policy.id,
                    template_id = %policy.template_id,
                    revision_id = %rev_id,
                    error = %err,
                    error_code = %error_summary.code,
                    "template.reconcile.failed"
                  );
                  return Err(err);
                }
              }
            } else {
              warn!(
                  policy_id = %policy.id,
                  "pinned revision policy has no selected_revision_id"
              );
              None
            }
          }
        }
      };

      let Some(target_revision) = target_revision else {
        warn!(
            policy_id = %policy.id,
            template_id = %policy.template_id,
            "no target revision found for policy"
        );
        continue;
      };
      let target_is_usable = target_revision.template_id == policy.template_id
        && if manual_update.is_some() {
          matches!(
            target_revision.state,
            RevisionState::Published | RevisionState::Deprecated
          )
        } else {
          match policy.selection_mode {
            SelectionMode::Published => target_revision.state == RevisionState::Published,
            SelectionMode::PinnedRevision => {
              matches!(
                target_revision.state,
                RevisionState::Published | RevisionState::Deprecated
              )
            }
          }
        };
      if !target_is_usable {
        return Err(AuthError::InvalidInput(
          "the selected template revision is no longer usable".to_string(),
        ));
      }
      if revision_is_catalog_only(&target_revision) {
        // Presentation and diagram template bundles are consumed directly from their
        // immutable revision rather than materializing a hidden workspace document during reconcile.
        if manual_update.is_none() {
          for inst in &existing_instances {
            if inst.template_id != policy.template_id
              || inst.workspace_doc_id.is_some()
              || deleted_catalog_only_instance_ids.contains(&inst.id)
            {
              continue;
            }
            self.store.delete_instance(inst.id).await?;
            deleted_catalog_only_instance_ids.insert(inst.id);
            info!(
              workspace_id = %workspace_id,
              template_id = %inst.template_id,
              revision_id = %inst.revision_id,
              instance_id = %inst.id,
              state = %inst.state,
              "template.reconcile.cleaned_catalog_only_instance"
            );
          }
        }
        trace!(
          workspace_id = %workspace_id,
          template_id = %policy.template_id,
          revision_id = %target_revision.id,
          "template.reconcile.skip_catalog_only_template_policy"
        );
        continue;
      }
      if revision_is_guide(&target_revision) && policy.provisioning_mode != ProvisioningMode::SeedOnce {
        let mut seed_policy = policy.clone();
        seed_policy.provisioning_mode = ProvisioningMode::SeedOnce;
        seed_policy.updated_at = Utc::now();
        self.store.update_policy(&seed_policy).await?;
      }

      // Find existing instance
      let existing = existing_instances
        .iter()
        .find(|i| i.template_id == policy.template_id && !deleted_catalog_only_instance_ids.contains(&i.id));

      match existing {
        None => {
          // Phase 5: Materialize a new template instance
          let mut instance = WorkspaceTemplateInstance {
            id: uuid::Uuid::new_v4(),
            workspace_id,
            template_id: policy.template_id,
            revision_id: target_revision.id,
            workspace_doc_id: None,
            workspace_doc_key: None,
            state: InstanceState::Ok,
            last_applied_hash: None,
            current_hash: None,
            last_synced_at: Some(chrono::Utc::now()),
            detached_at: None,
            retired_at: None,
            last_error_code: None,
            last_error_message: None,
            expected_hash: None,
            locale_hash: None,
          };

          // Attempt materialization if deps are available
          if let (Some(doc_svc), Some(blob_storage)) = (&self.doc_service, &self.blob_storage) {
            match self
              .materialize_instance(
                &mut instance,
                &target_revision,
                catalog_entry.as_ref(),
                workspace_id,
                doc_svc,
                blob_storage.as_ref(),
              )
              .await
            {
              Ok(()) => {
                debug!(
                    instance_id = %instance.id,
                    doc_id = ?instance.workspace_doc_id,
                    "template.instance.materialized"
                );
              }
              Err(e) => {
                error!(
                    instance_id = %instance.id,
                    error = %e,
                    "template.instance.materialization_failed"
                );
                instance.state = InstanceState::Error;
                instance.last_error_code = Some("MATERIALIZATION_FAILED".to_string());
                instance.last_error_message = Some(e.to_string());
              }
            }
          } else {
            trace!(
                instance_id = %instance.id,
                "materialization deps absent — creating placeholder instance"
            );
          }

          if let Err(err) = self.store.create_instance(&instance).await {
            if is_workspace_instance_unique_violation(&err) {
              self
                .cleanup_materialized_doc_after_instance_create_failure(
                  workspace_id,
                  &instance,
                  "concurrent instance create",
                )
                .await?;
              debug!(
                workspace_id = %workspace_id,
                template_id = %policy.template_id,
                "concurrent reconcile create detected; reloading instance"
              );
              let existing_instances = match self.store.list_instances_for_workspace(workspace_id).await {
                Ok(instances) => instances,
                Err(err) => {
                  error!(
                    workspace_id = %workspace_id,
                    template_id = %policy.template_id,
                    policy_id = %policy.id,
                    error = %err,
                    "template.reconcile.failed"
                  );
                  return Err(err);
                }
              };
              if let Some(existing_instance) = existing_instances
                .into_iter()
                .find(|candidate| candidate.template_id == policy.template_id)
              {
                results.push(existing_instance);
                continue;
              }
            }
            if let Err(cleanup_err) = self
              .cleanup_materialized_doc_after_instance_create_failure(workspace_id, &instance, "instance create failed")
              .await
            {
              error!(
                workspace_id = %workspace_id,
                template_id = %policy.template_id,
                policy_id = %policy.id,
                original_error = %err,
                cleanup_error = %cleanup_err,
                "template.reconcile.cleanup_failed"
              );
            }
            let audit = TemplateAuditContext::from_revision(&target_revision)
              .with_workspace_id(workspace_id)
              .with_template_id(policy.template_id)
              .with_policy_id(policy.id)
              .with_error_code(audit_error_code(&err));
            error!(
              workspace_id = %workspace_id,
              template_id = %policy.template_id,
              policy_id = %policy.id,
              error = %err,
              "template.reconcile.failed"
            );
            self
              .record_audit_event(
                Level::WARN,
                TemplateRegistryAuditAction::Failed,
                TEMPLATE_RECONCILE_FAILED_EVENT,
                &audit,
                "template reconcile failed while creating instance",
                Some(audit_payload(
                  "failed",
                  "template reconcile failed while creating instance",
                  Some(serde_json::json!({
                    "workspace_id": workspace_id,
                    "template_id": policy.template_id,
                    "policy_id": policy.id,
                  })),
                  Some(&err),
                )),
              )
              .await;
            return Err(err);
          }
          debug!(
              instance_id = %instance.id,
              template_id = %policy.template_id,
              state = %instance.state,
              "new template instance created"
          );
          results.push(instance);
        }
        Some(inst) => {
          let mut updated = inst.clone();
          let is_guide = revision_is_guide(&target_revision)
            || self
              .store
              .get_revision(inst.revision_id)
              .await?
              .as_ref()
              .is_some_and(revision_is_guide);
          if is_guide && manual_update.is_some() {
            if !revision_is_guide(&target_revision) {
              return Err(AuthError::InvalidInput(
                "a guide reinstall requires a guide revision".into(),
              ));
            }
            // Explicit installation creates a fresh ordinary copy. The old
            // reader-owned document remains intact, even when edited/deleted.
            updated.workspace_doc_id = None;
            updated.workspace_doc_key = None;
            updated.locale_hash = None;
            let doc_service = self.doc_service.as_ref().expect("checked before reconciliation");
            let storage = self.blob_storage.as_ref().expect("checked before reconciliation");
            self
              .materialize_instance(
                &mut updated,
                &target_revision,
                catalog_entry.as_ref(),
                workspace_id,
                doc_service,
                storage.as_ref(),
              )
              .await?;
            updated.revision_id = target_revision.id;
            updated.state = InstanceState::Ok;
            updated.retired_at = None;
            updated.detached_at = None;
            updated.last_error_code = None;
            updated.last_error_message = None;
            updated.last_synced_at = Some(Utc::now());
            if let Err(error) = self.store.update_instance(&updated).await {
              self
                .cleanup_materialized_doc_after_instance_create_failure(
                  workspace_id,
                  &updated,
                  "guide reinstall attachment failed",
                )
                .await?;
              return Err(error);
            }
            results.push(updated);
            continue;
          }
          if inst.state == InstanceState::Detached || inst.state == InstanceState::Retired {
            // Don't touch detached or retired instances
            results.push(updated);
            continue;
          }
          // A binding row is not readiness. Older jobs may have omitted the
          // document and historical clients could trash a source before the
          // server-side protection existed. Reuse the binding and materialize
          // one replacement only when the authoritative document row is absent.
          let source_available = match inst.workspace_doc_id {
            Some(doc_id) => self
              .doc_service
              .as_ref()
              .expect("checked before reconciliation")
              .store()
              .get_doc_metadata(doc_id)
              .await?
              .is_some_and(|doc| doc.workspace_id == Some(workspace_id)),
            None => false,
          };
          if is_guide && (source_available || inst.workspace_doc_key.is_some() || inst.last_applied_hash.is_some()) {
            // A delivered guide is reader-owned: automatic reconcile neither
            // refreshes edits nor resurrects a deliberately removed copy.
            if !source_available {
              updated.retire();
              updated.workspace_doc_id = None;
              self.store.update_instance(&updated).await?;
            }
            results.push(updated);
            continue;
          }
          if !source_available {
            let doc_service = self.doc_service.as_ref().expect("checked before reconciliation");
            let storage = self.blob_storage.as_ref().expect("checked before reconciliation");
            match self
              .materialize_instance(
                &mut updated,
                &target_revision,
                catalog_entry.as_ref(),
                workspace_id,
                doc_service,
                storage.as_ref(),
              )
              .await
            {
              Ok(()) => {
                updated.revision_id = target_revision.id;
                updated.state = InstanceState::Ok;
                updated.last_error_code = None;
                updated.last_error_message = None;
              }
              Err(error) => {
                updated.state = InstanceState::Error;
                updated.last_error_code = Some("MATERIALIZATION_FAILED".into());
                updated.last_error_message = Some(error.to_string());
              }
            }
            if let Err(error) = self.store.update_instance(&updated).await {
              self
                .cleanup_materialized_doc_after_instance_create_failure(
                  workspace_id,
                  &updated,
                  "placeholder attachment failed",
                )
                .await?;
              return Err(error);
            }
            results.push(updated);
            continue;
          }
          if inst.revision_id != target_revision.id {
            if policy.provisioning_mode == ProvisioningMode::SeedOnce {
              results.push(updated);
              continue;
            }
            if policy.provisioning_mode == ProvisioningMode::ManualUpdate && manual_update.is_none() {
              updated.state = InstanceState::UpdateAvailable;
              self.store.update_instance(&updated).await?;
              results.push(updated);
              continue;
            }
            // A recorded hash is not sufficient to prove that the live source
            // is unchanged. Preserve the source whenever the live check is
            // unavailable and require an explicit follow-up.
            let has_live_drift = match self
              .check_live_drift(inst, self.doc_service.as_ref().expect("checked before reconciliation"))
              .await
            {
              Ok(has_drift) => has_drift,
              Err(check_error) => {
                warn!(
                  workspace_id = %workspace_id,
                  template_id = %policy.template_id,
                  instance_id = %inst.id,
                  error = %check_error,
                  "template update preserved because live drift check was unavailable"
                );
                if updated.state == InstanceState::Ok {
                  let _ = updated.mark_update_available();
                }
                updated.last_error_code = Some("UPDATE_FAILED".to_string());
                updated.last_error_message = Some(check_error.to_string());
                self.store.update_instance(&updated).await?;
                results.push(updated);
                continue;
              }
            };
            if has_live_drift {
              let _ = updated.detach();
              if let Err(err) = self.store.update_instance(&updated).await {
                error!(
                  workspace_id = %workspace_id,
                  template_id = %policy.template_id,
                  policy_id = %policy.id,
                  instance_id = %updated.id,
                  error = %err,
                  "template.reconcile.failed"
                );
                let audit = TemplateAuditContext::from_revision(&target_revision)
                  .with_workspace_id(workspace_id)
                  .with_template_id(policy.template_id)
                  .with_policy_id(policy.id)
                  .with_instance_id(updated.id)
                  .with_error_code(audit_error_code(&err));
                self
                  .record_audit_event(
                    Level::WARN,
                    TemplateRegistryAuditAction::Failed,
                    TEMPLATE_RECONCILE_FAILED_EVENT,
                    &audit,
                    "template reconcile failed while detaching instance",
                    Some(audit_payload(
                      "failed",
                      "template reconcile failed while detaching instance",
                      Some(serde_json::json!({
                        "workspace_id": workspace_id,
                        "template_id": policy.template_id,
                        "policy_id": policy.id,
                        "instance_id": inst.id,
                        "revision_id": target_revision.id,
                      })),
                      Some(&err),
                    )),
                  )
                  .await;
                return Err(err);
              }
              let audit = TemplateAuditContext::from_revision(&target_revision)
                .with_workspace_id(workspace_id)
                .with_template_id(policy.template_id)
                .with_policy_id(policy.id)
                .with_instance_id(updated.id);
              self
                .record_audit_event(
                  Level::INFO,
                  TemplateRegistryAuditAction::Detached,
                  TEMPLATE_INSTANCE_DETACHED_EVENT,
                  &audit,
                  "template instance detached due to local changes",
                  Some(audit_payload(
                    "detached",
                    "template instance detached due to local changes",
                    Some(serde_json::json!({
                      "workspace_id": workspace_id,
                      "template_id": policy.template_id,
                      "policy_id": policy.id,
                      "instance_id": inst.id,
                      "revision_id": target_revision.id,
                    })),
                    None,
                  )),
                )
                .await;
            } else {
              if updated.state == InstanceState::Ok {
                let _ = updated.mark_update_available();
              }
              // Phase 5: Update doc content if materialization deps available
              if let (Some(doc_svc), Some(blob_storage)) = (&self.doc_service, &self.blob_storage) {
                match self
                  .update_instance_content(
                    &mut updated,
                    &target_revision,
                    workspace_id,
                    doc_svc,
                    blob_storage.as_ref(),
                  )
                  .await
                {
                  Ok(true) => {
                    debug!(
                        instance_id = %inst.id,
                        new_revision = %target_revision.id,
                        "template.instance.updated"
                    );
                  }
                  Ok(false) => {
                    let _ = updated.detach();
                    debug!(
                      instance_id = %inst.id,
                      revision_id = %inst.revision_id,
                      "template update preserved a concurrently edited source"
                    );
                  }
                  Err(e) => {
                    error!(
                        instance_id = %inst.id,
                        error = %e,
                        "template.instance.update_failed"
                    );
                    updated.state = InstanceState::Error;
                    updated.last_error_code = Some("UPDATE_FAILED".to_string());
                    updated.last_error_message = Some(e.to_string());
                  }
                }
              } else {
                if updated.state == InstanceState::Ok {
                  let _ = updated.mark_update_available();
                }
                updated.last_error_code = Some("UPDATE_FAILED".to_string());
                updated.last_error_message = Some("live document update dependencies are unavailable".to_string());
              }
              if let Err(err) = self.store.update_instance(&updated).await {
                error!(
                  workspace_id = %workspace_id,
                  template_id = %policy.template_id,
                  policy_id = %policy.id,
                  instance_id = %updated.id,
                  error = %err,
                  "template.reconcile.failed"
                );
                let audit = TemplateAuditContext::from_revision(&target_revision)
                  .with_workspace_id(workspace_id)
                  .with_template_id(policy.template_id)
                  .with_policy_id(policy.id)
                  .with_instance_id(updated.id)
                  .with_error_code(audit_error_code(&err));
                self
                  .record_audit_event(
                    Level::WARN,
                    TemplateRegistryAuditAction::Failed,
                    TEMPLATE_RECONCILE_FAILED_EVENT,
                    &audit,
                    "template reconcile failed while updating instance",
                    Some(audit_payload(
                      "failed",
                      "template reconcile failed while updating instance",
                      Some(serde_json::json!({
                        "workspace_id": workspace_id,
                        "template_id": policy.template_id,
                        "policy_id": policy.id,
                        "instance_id": updated.id,
                        "revision_id": target_revision.id,
                      })),
                      Some(&err),
                    )),
                  )
                  .await;
                return Err(err);
              }
            }
          }
          results.push(updated);
        }
      }
    }

    // Retire orphaned instances whose policies no longer exist.
    for inst in &existing_instances {
      if deleted_catalog_only_instance_ids.contains(&inst.id)
        || active_template_ids.contains(&inst.template_id)
        || inst.state == InstanceState::Retired
      {
        continue;
      }

      let mut retired = inst.clone();
      retired.retire();
      if self
        .store
        .get_revision(inst.revision_id)
        .await?
        .as_ref()
        .is_some_and(revision_is_guide)
      {
        retired.workspace_doc_id = None;
      }
      if let Err(err) = self.store.update_instance(&retired).await {
        error!(
          workspace_id = %workspace_id,
          template_id = %inst.template_id,
          instance_id = %retired.id,
          error = %err,
          "template.reconcile.failed"
        );
        let maybe_revision = match self.store.get_revision(inst.revision_id).await {
          Ok(revision) => revision,
          Err(load_err) => {
            warn!(
              workspace_id = %workspace_id,
              template_id = %inst.template_id,
              instance_id = %inst.id,
              error = %load_err,
              "template reconcile could not load revision for orphaned retire failure audit"
            );
            None
          }
        };
        let audit = maybe_revision
          .as_ref()
          .map(TemplateAuditContext::from_revision)
          .unwrap_or_else(TemplateAuditContext::unknown)
          .with_workspace_id(workspace_id)
          .with_template_id(inst.template_id)
          .with_instance_id(inst.id)
          .with_error_code(audit_error_code(&err));
        self
          .record_audit_event(
            Level::WARN,
            TemplateRegistryAuditAction::Failed,
            TEMPLATE_RECONCILE_FAILED_EVENT,
            &audit,
            "template reconcile failed while retiring orphaned instance",
            Some(audit_payload(
              "failed",
              "template reconcile failed while retiring orphaned instance",
              Some(serde_json::json!({
                "workspace_id": workspace_id,
                "template_id": inst.template_id,
                "instance_id": inst.id,
              })),
              Some(&err),
            )),
          )
          .await;
        return Err(err);
      }

      let maybe_revision = match self.store.get_revision(inst.revision_id).await {
        Ok(revision) => revision,
        Err(load_err) => {
          warn!(
            workspace_id = %workspace_id,
            template_id = %inst.template_id,
            instance_id = %inst.id,
            error = %load_err,
            "template reconcile could not load revision for orphaned retire audit"
          );
          None
        }
      };
      let audit = maybe_revision
        .as_ref()
        .map(TemplateAuditContext::from_revision)
        .unwrap_or_else(TemplateAuditContext::unknown)
        .with_workspace_id(workspace_id)
        .with_template_id(inst.template_id)
        .with_instance_id(inst.id);
      self
        .record_audit_event(
          Level::INFO,
          TemplateRegistryAuditAction::Updated,
          TEMPLATE_INSTANCE_RETIRED_EVENT,
          &audit,
          "template instance retired after assignment removal",
          Some(audit_payload(
            "retired",
            "template instance retired after assignment removal",
            Some(serde_json::json!({
              "workspace_id": workspace_id,
              "template_id": inst.template_id,
              "instance_id": inst.id,
            })),
            None,
          )),
        )
        .await;
      results.push(retired);
    }

    let complete_audit = TemplateAuditContext::unknown().with_workspace_id(workspace_id);
    self
      .record_audit_event(
        Level::INFO,
        TemplateRegistryAuditAction::Reconciled,
        TEMPLATE_RECONCILE_COMPLETED_EVENT,
        &complete_audit,
        "template reconcile completed",
        Some(audit_payload(
          "completed",
          "template reconcile completed",
          Some(serde_json::json!({
            "workspace_id": workspace_id,
            "instance_count": results.len(),
          })),
          None,
        )),
      )
      .await;
    metric_guard.mark_success(TEMPLATE_RECONCILE_COMPLETED_EVENT);
    info!(
      workspace_id = %workspace_id,
      instance_count = results.len(),
      "template.reconcile.success"
    );
    Ok(results)
  }

  /// Remove a document that was created while materializing a template instance
  /// but could not be attached to the registry. Reconcile creates documents
  /// before it can persist the instance row; this rollback keeps failed or
  /// concurrent runs from leaking visible empty template documents.
  async fn cleanup_materialized_doc_after_instance_create_failure(
    &self,
    workspace_id: WorkspaceId,
    instance: &WorkspaceTemplateInstance,
    reason: &'static str,
  ) -> AuthResult<()> {
    let Some(doc_id) = instance.workspace_doc_id else {
      return Ok(());
    };
    let Some(doc_service) = &self.doc_service else {
      warn!(
        workspace_id = %workspace_id,
        instance_id = %instance.id,
        doc_id = %doc_id,
        reason,
        "template.reconcile.cleanup_skipped_no_doc_service"
      );
      return Ok(());
    };

    doc_service.delete_doc(workspace_id, doc_id).await?;
    warn!(
      workspace_id = %workspace_id,
      instance_id = %instance.id,
      doc_id = %doc_id,
      reason,
      "template.reconcile.cleaned_materialized_doc"
    );
    Ok(())
  }

  /// Materialize a new template instance by reading bundle content from blob
  /// storage and creating a workspace document.
  ///
  /// On success, populates `instance.workspace_doc_id`, `last_applied_hash`,
  /// and `current_hash`.
  pub(super) async fn materialize_instance(
    &self,
    instance: &mut WorkspaceTemplateInstance,
    revision: &TemplateRevision,
    catalog_entry: Option<&TemplateCatalogEntry>,
    workspace_id: WorkspaceId,
    doc_service: &DocService,
    blob_storage: &dyn BlobStoragePort,
  ) -> AuthResult<()> {
    if revision_is_catalog_only(revision) {
      return Err(AuthError::InvalidInput(
        "presentation and diagram templates are catalog-only and cannot be materialized into workspace documents"
          .to_string(),
      ));
    }
    let content = self
      .load_revision_content_bytes(revision, blob_storage, instance)
      .await?;
    let source_locale = instance
      .locale_hash
      .clone()
      .ok_or_else(|| AuthError::Storage("template source language was not resolved".into()))?;
    let source_title = yjs::extract_structural_document_title(&content).map_err(AuthError::InvalidInput)?;
    let title = source_title
      .filter(|title| !title.trim().is_empty())
      .or_else(|| catalog_entry.map(|entry| entry.title.clone()));
    let created_by = self.store.resolve_workspace_materialization_actor(workspace_id).await?;
    // Commit the complete leaf and root discovery together through the normal
    // page lifecycle. A ZIP is never a Yjs update and an empty starter page must
    // not be merged with the template's independently authored page root.
    let (doc, sync) = doc_service
      .create_page_from_snapshot_with_purpose(
        workspace_id,
        created_by,
        title,
        content,
        Some(if revision_is_guide(revision) {
          bundle::TemplatePurpose::Guide
        } else {
          bundle::TemplatePurpose::Template
        }),
      )
      .await?;
    let content_hash = compute_live_content_hash(&sync.document)?;

    if let Err(error) = self
      .store
      .attribute_materialized_document(
        doc.id,
        created_by,
        &source_locale,
        if revision_is_guide(revision) {
          bundle::TemplatePurpose::Guide
        } else {
          bundle::TemplatePurpose::Template
        },
      )
      .await
    {
      if let Err(cleanup_error) = doc_service.delete_doc(workspace_id, doc.id).await {
        error!(
          instance_id = %instance.id,
          doc_id = %doc.id,
          error = %cleanup_error,
          "template materialization attribution cleanup failed"
        );
      }
      return Err(error);
    }

    // Update instance with materialization results
    instance.workspace_doc_id = Some(doc.id);
    instance.workspace_doc_key = Some(doc.external_id);
    instance.last_applied_hash = Some(content_hash.clone());
    instance.current_hash = Some(content_hash);

    // Server-created reader guides do not emit a browser write, so the normal
    // WebSocket indexing trigger never runs. Index their committed native leaf
    // through the existing worker queue without editing reader-owned content.
    if revision_is_guide(revision)
      && let Some(queue) = self.reconcile_queue.get()
      && let Err(error) = queue
        .add_job(
          "indexer",
          "indexer.indexDoc",
          json!({ "workspaceId": workspace_id, "docId": doc.id, "kind": "deferred" }),
          Some(3),
          None,
        )
        .await
    {
      warn!(%workspace_id, doc_id = %doc.id, error = %error, "guide search indexing enqueue failed");
    }

    info!(
        instance_id = %instance.id,
        doc_id = %doc.id,
        created_by = %created_by,
        "template instance materialized with doc"
    );

    Ok(())
  }

  /// Update an existing instance's document content to a new revision.
  ///
  /// Reads the new revision's bundle content and publishes the replacement
  /// only if the live document still has the revision and semantic content
  /// observed here. The checked append owns the final conflict boundary.
  pub(super) async fn update_instance_content(
    &self,
    instance: &mut WorkspaceTemplateInstance,
    new_revision: &TemplateRevision,
    workspace_id: WorkspaceId,
    doc_service: &DocService,
    blob_storage: &dyn BlobStoragePort,
  ) -> AuthResult<bool> {
    let content = self
      .load_revision_content_bytes(new_revision, blob_storage, instance)
      .await?;
    let doc_id = instance
      .workspace_doc_id
      .ok_or_else(|| AuthError::InvalidInput("template instance has no document to update".to_string()))?;
    let current = doc_service.load_full_doc(workspace_id, doc_id).await?;
    let expected_hash = instance
      .last_applied_hash
      .as_ref()
      .ok_or_else(|| AuthError::InvalidInput("template instance has no applied content hash".to_string()))?;
    if compute_live_content_hash(&current)? != *expected_hash {
      return Ok(false);
    }
    let expected_revision = canonical_yjs_revision(&current)
      .map_err(|error| AuthError::Storage(format!("template source revision is invalid: {error}")))?;
    let mut update = yjs::restore_document_snapshot(&current, &content)
      .map_err(|error| AuthError::InvalidInput(format!("template revision cannot replace live document: {error}")))?;
    let applied = yjs::merge_updates(vec![current.clone(), update.clone()])
      .map_err(|error| AuthError::Storage(format!("template replacement state is invalid: {error}")))?;
    let normalized = doc_service.prepare_captured_document_fields(applied).await?;
    if let Some(delta) = normalized.delta {
      update = yjs::merge_updates(vec![update, delta])
        .map_err(|_| AuthError::InvalidInput("MIX_DOCUMENT_FIELD_INVALID".into()))?;
    }
    if !yjs::preserves_fixed_text(&current, &normalized.state)
      .map_err(|_| AuthError::InvalidInput("MIX_DOCUMENT_TEXT_PROTECTED".into()))?
    {
      return Err(AuthError::InvalidInput("MIX_DOCUMENT_TEXT_PROTECTED".into()));
    }
    let new_hash = compute_live_content_hash(&normalized.state)?;
    match doc_service
      .push_revision_checked_update(workspace_id, doc_id, &expected_revision, update)
      .await?
    {
      DocRevisionCheckedUpdateOutcome::Appended { .. } => {}
      DocRevisionCheckedUpdateOutcome::Stale { .. } => return Ok(false),
    }

    debug!(
        instance_id = %instance.id,
        doc_id = %doc_id,
        old_hash = ?instance.last_applied_hash,
        new_hash = %new_hash,
        "template doc content updated"
    );

    // Update instance metadata regardless (revision pointer changes)
    instance.revision_id = new_revision.id;
    instance.last_applied_hash = Some(new_hash.clone());
    instance.current_hash = Some(new_hash);
    instance.state = InstanceState::Ok;
    instance.last_synced_at = Some(chrono::Utc::now());
    instance.last_error_code = None;
    instance.last_error_message = None;

    Ok(true)
  }

  /// Scan for drift in template instances for a workspace (Phase 6).
  ///
  /// For each instance in `Ok` state that has a `workspace_doc_id`:
  /// 1. Loads the current doc content via `DocService`
  /// 2. Computes SHA-256 hash of the Yjs snapshot bytes
  /// 3. Compares with `last_applied_hash`
  /// 4. If different, transitions the instance to `Detached` and records `detached_at`
  ///
  /// When `doc_service` is unavailable, the scan preserves the source because
  /// pre-recorded hashes are insufficient evidence for a lifecycle transition.
  #[instrument(skip(self))]
  pub async fn scan_drift(&self, workspace_id: WorkspaceId) -> AuthResult<Vec<WorkspaceTemplateInstance>> {
    info!(workspace_id = %workspace_id, "template.drift.scan.start");
    let audit = TemplateAuditContext::unknown().with_workspace_id(workspace_id);
    self
      .record_audit_event(
        Level::INFO,
        TemplateRegistryAuditAction::Scanned,
        TEMPLATE_DRIFT_SCAN_STARTED_EVENT,
        &audit,
        "template drift scan started",
        Some(audit_payload(
          "started",
          "template drift scan started",
          Some(serde_json::json!({ "workspace_id": workspace_id })),
          None,
        )),
      )
      .await;

    let instances = match self.store.list_instances_for_workspace(workspace_id).await {
      Ok(instances) => instances,
      Err(err) => {
        error!(workspace_id = %workspace_id, error = %err, "template.drift.scan.failed");
        return Err(err);
      }
    };
    let mut drifted = Vec::new();

    for inst in &instances {
      if inst.state != InstanceState::Ok {
        continue;
      }
      if self
        .store
        .get_revision(inst.revision_id)
        .await?
        .as_ref()
        .is_some_and(|rev| revision_is_guide(rev) || revision_is_catalog_only(rev))
      {
        continue;
      }

      let has_drift = if let Some(doc_svc) = &self.doc_service {
        // Phase 6: Compute live content hash from doc store
        match self.check_live_drift(inst, doc_svc).await {
          Ok(has_drift) => has_drift,
          Err(error) => {
            warn!(
              workspace_id = %workspace_id,
              instance_id = %inst.id,
              error = %error,
              "template drift scan preserved source because live state was unavailable"
            );
            false
          }
        }
      } else {
        warn!(
          workspace_id = %workspace_id,
          instance_id = %inst.id,
          "template drift scan preserved source because live document access was unavailable"
        );
        false
      };

      if has_drift {
        let mut updated = inst.clone();
        let _ = updated.detach();
        if let Err(err) = self.store.update_instance(&updated).await {
          error!(
            workspace_id = %workspace_id,
            template_id = %inst.template_id,
            instance_id = %inst.id,
            error = %err,
            "template.drift.scan.failed"
          );
          let maybe_revision = match self.store.get_revision(inst.revision_id).await {
            Ok(revision) => revision,
            Err(load_err) => {
              warn!(
                workspace_id = %workspace_id,
                template_id = %inst.template_id,
                instance_id = %inst.id,
                error = %load_err,
                "template drift audit could not load revision for failure event"
              );
              None
            }
          };
          let audit = maybe_revision
            .as_ref()
            .map(TemplateAuditContext::from_revision)
            .unwrap_or_else(TemplateAuditContext::unknown)
            .with_workspace_id(workspace_id)
            .with_template_id(inst.template_id)
            .with_instance_id(inst.id)
            .with_error_code(audit_error_code(&err));
          self
            .record_audit_event(
              Level::WARN,
              TemplateRegistryAuditAction::Failed,
              TEMPLATE_DRIFT_SCAN_FAILED_EVENT,
              &audit,
              "template drift scan failed while updating detached instance",
              Some(audit_payload(
                "failed",
                "template drift scan failed while updating detached instance",
                Some(serde_json::json!({
                  "workspace_id": workspace_id,
                  "template_id": inst.template_id,
                  "instance_id": inst.id,
                })),
                Some(&err),
              )),
            )
            .await;
          return Err(err);
        }
        let maybe_revision = match self.store.get_revision(inst.revision_id).await {
          Ok(revision) => revision,
          Err(load_err) => {
            warn!(
              workspace_id = %workspace_id,
              template_id = %inst.template_id,
              instance_id = %inst.id,
              error = %load_err,
              "template drift audit could not load revision for detach event"
            );
            None
          }
        };
        let audit = maybe_revision
          .as_ref()
          .map(TemplateAuditContext::from_revision)
          .unwrap_or_else(TemplateAuditContext::unknown)
          .with_workspace_id(workspace_id)
          .with_template_id(inst.template_id)
          .with_instance_id(inst.id);
        self
          .record_audit_event(
            Level::INFO,
            TemplateRegistryAuditAction::Detached,
            TEMPLATE_INSTANCE_DETACHED_EVENT,
            &audit,
            "template instance detached due to drift",
            Some(audit_payload(
              "detached",
              "template instance detached due to drift",
              Some(serde_json::json!({
                "workspace_id": workspace_id,
                "template_id": inst.template_id,
                "instance_id": inst.id,
              })),
              None,
            )),
          )
          .await;
        drifted.push(updated);
      }
    }

    info!(
      workspace_id = %workspace_id,
      drifted_count = drifted.len(),
      "template.drift.scan.success"
    );
    Ok(drifted)
  }

  /// Read-only validation for a pinned manual Library association. Persisted
  /// instance state alone cannot attest content that was edited since reconcile.
  pub(super) async fn pinned_library_content_unchanged(
    &self,
    instance: &WorkspaceTemplateInstance,
  ) -> AuthResult<bool> {
    let Some(doc_id) = instance.workspace_doc_id else {
      return Ok(false);
    };
    let Some(applied_hash) = instance.last_applied_hash.as_ref() else {
      return Ok(false);
    };
    let documents = self
      .doc_service
      .as_ref()
      .ok_or_else(|| AuthError::Storage("template document service unavailable".into()))?;
    let before = documents
      .store()
      .preview_source_identity(instance.workspace_id, doc_id)
      .await?;
    if before.as_ref().is_none_or(|identity| identity.deleted) {
      return Ok(false);
    }
    let content = match documents.load_full_doc_consistent(instance.workspace_id, doc_id).await {
      Ok(content) => content,
      Err(AuthError::NotFound(_)) => return Ok(false),
      Err(error) => return Err(error),
    };
    let after = documents
      .store()
      .preview_source_identity(instance.workspace_id, doc_id)
      .await?;
    Ok(before == after && compute_live_content_hash(&content)? == *applied_hash)
  }

  /// Check whether a template instance has drifted by loading the current
  /// doc content and comparing its SHA-256 hash with `last_applied_hash`.
  ///
  async fn check_live_drift(&self, instance: &WorkspaceTemplateInstance, doc_service: &DocService) -> AuthResult<bool> {
    let doc_id = instance
      .workspace_doc_id
      .ok_or_else(|| AuthError::InvalidInput("template instance has no document identity".to_string()))?;
    let applied_hash = instance
      .last_applied_hash
      .as_ref()
      .ok_or_else(|| AuthError::InvalidInput("template instance has no applied content hash".to_string()))?;

    // Load the current doc snapshot (P102-UNIFY-03: pass workspace_id for scoped DB access)
    match doc_service.load_full_doc(instance.workspace_id, doc_id).await {
      Ok(doc_bytes) => {
        let current_hash = compute_live_content_hash(&doc_bytes)?;
        let drifted = &current_hash != applied_hash;
        if drifted {
          debug!(
              instance_id = %instance.id,
              doc_id = %doc_id,
              applied_hash = %applied_hash,
              current_hash = %current_hash,
              "drift detected — content hash mismatch"
          );
        } else {
          trace!(
              instance_id = %instance.id,
              doc_id = %doc_id,
              "no drift — hashes match"
          );
        }
        Ok(drifted)
      }
      Err(error) => Err(AuthError::Storage(format!(
        "failed to load template source for drift check: {error}"
      ))),
    }
  }

  /// Publish bytes before their page becomes discoverable. Hash-addressed keys
  /// permit retries and multiple translated guides to reuse one workspace blob.
  #[instrument(skip_all, fields(%workspace_id, asset_count = assets.len()))]
  pub(super) async fn materialize_document_assets(
    &self,
    workspace_id: WorkspaceId,
    assets: &[content::PreparedAsset],
  ) -> AuthResult<()> {
    if assets.is_empty() {
      return Ok(());
    }
    let service = self
      .asset_service
      .as_ref()
      .ok_or_else(|| AuthError::Storage("template asset materialization is unavailable".into()))?;
    for asset in assets {
      if let Some(existing) = service.get_blob_metadata(workspace_id, &asset.key).await? {
        if existing.deleted_at.is_none() && existing.status == crate::ports::blob::BlobStatus::Completed {
          let stored = service
            .get_blob_bounded(workspace_id, &asset.key, asset.bytes.len() as u64)
            .await?;
          if stored.data.as_ref() != asset.bytes.as_slice() {
            return Err(AuthError::Storage("template workspace asset checksum mismatch".into()));
          }
          continue;
        }
      }
      service
        .upload_single_part_blob(
          workspace_id,
          &asset.key,
          asset.bytes.clone().into(),
          &asset.mime,
          Some(asset.mime.clone()),
          Some(&asset.sha256),
        )
        .await?;
    }
    Ok(())
  }

  /// Persist and enqueue one immediate workspace materialization request.
  /// The durable Registry row remains pending when Redis is unavailable, so
  /// the regular recovery scan can enqueue it later.
  #[instrument(skip(self), fields(%workspace_id))]
  pub async fn schedule_workspace_reconcile(&self, workspace_id: WorkspaceId) -> AuthResult<TemplateReconcileJobId> {
    let now = Utc::now();
    let mut job = TemplateReconcileJob {
      id: uuid::Uuid::new_v4(),
      scope: ReconcileScope::Workspace,
      workspace_id: Some(workspace_id),
      template_id: None,
      state: JobState::Pending,
      summary: Some(json!({ "delivery": "pending" })),
      started_at: Some(now),
      finished_at: None,
    };
    self.store.create_reconcile_job(&job).await?;

    let Some(queue) = self.reconcile_queue.get() else {
      job.summary = Some(json!({ "delivery": "pending", "error": "queue_unavailable" }));
      self.store.update_reconcile_job(&job).await?;
      warn!(%workspace_id, reconcile_job_id = %job.id, "template delivery persisted for queue recovery");
      return Ok(job.id);
    };
    if let Err(error) = queue
      .add_job(
        TEMPLATE_REGISTRY_QUEUE,
        TEMPLATE_RECONCILE_WORKSPACE_JOB,
        json!({ "workspaceId": workspace_id, "reconcileJobId": job.id }),
        Some(5),
        None,
      )
      .await
    {
      job.summary = Some(json!({ "delivery": "pending", "error": "enqueue_failed" }));
      self.store.update_reconcile_job(&job).await?;
      warn!(%workspace_id, reconcile_job_id = %job.id, error = %error, "template delivery enqueue deferred to recovery");
      return Ok(job.id);
    }

    job.summary = Some(json!({ "delivery": "queued" }));
    self.store.update_reconcile_job(&job).await?;
    Ok(job.id)
  }
}
