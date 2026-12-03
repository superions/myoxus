// SPDX-License-Identifier: AGPL-3.0-or-later
//! Workspace template assignment, removal, and retirement operations.

use serde_json::json;
use tracing::{Level, debug, error, info, instrument, warn};

use myoxus_domain::ids::{DocId, UserId, WorkspaceId};

use crate::auth::{AuthError, AuthResult};
use crate::doc::{PermanentDeleteMode, PermanentDeleteRequest};

use super::TemplateRegistryService;
use super::audit::{
  TEMPLATE_ASSIGNMENT_CREATED_EVENT, TEMPLATE_ASSIGNMENT_REJECTED_EVENT, TEMPLATE_ASSIGNMENT_REMOVED_EVENT,
  TEMPLATE_ASSIGNMENT_RETIRED_EVENT, TEMPLATE_DEFAULT_REPLACED_EVENT, TemplateAuditContext, audit_error_code,
  audit_payload,
};
use super::revisions::revision_is_guide;
use super::store::TemplateRegistryAuditEventFilter;
use myoxus_domain::template_registry::*;

impl TemplateRegistryService {
  /// Assign a template to a workspace by creating a policy.
  ///
  /// Validates that the template is assignable (active, not archived/disabled).
  #[instrument(skip(self))]
  pub async fn assign_template_to_workspace(
    &self,
    workspace_id: WorkspaceId,
    template_id: TemplateCatalogEntryId,
    selection_mode: SelectionMode,
    selected_revision_id: Option<TemplateRevisionId>,
    provisioning_mode: ProvisioningMode,
  ) -> AuthResult<WorkspaceTemplatePolicy> {
    info!(
      workspace_id = %workspace_id,
      template_id = %template_id,
      selection_mode = %selection_mode,
      "template.assign.start"
    );
    let result = self
      .assign_template_to_workspace_with_actor(
        workspace_id,
        template_id,
        selection_mode,
        selected_revision_id,
        provisioning_mode,
        None,
      )
      .await;
    match &result {
      Ok(policy) => {
        info!(
          policy_id = %policy.id,
          workspace_id = %policy.workspace_id,
          template_id = %policy.template_id,
          "template.assign.success"
        );
      }
      Err(err) => {
        error!(
          workspace_id = %workspace_id,
          template_id = %template_id,
          error = %err,
          "template.assign.failed"
        );
      }
    }
    result
  }

  #[instrument(skip(self))]
  pub async fn assign_template_to_workspace_with_actor(
    &self,
    workspace_id: WorkspaceId,
    template_id: TemplateCatalogEntryId,
    selection_mode: SelectionMode,
    selected_revision_id: Option<TemplateRevisionId>,
    provisioning_mode: ProvisioningMode,
    actor_user_id: Option<UserId>,
  ) -> AuthResult<WorkspaceTemplatePolicy> {
    info!(
      workspace_id = %workspace_id,
      template_id = %template_id,
      selection_mode = %selection_mode,
      actor_user_id = ?actor_user_id,
      "template.assign.start"
    );
    let entry = match self.store.get_catalog_entry(template_id).await {
      Ok(Some(entry)) => entry,
      Ok(None) => {
        let audit = TemplateAuditContext::unknown()
          .with_actor_user_id(actor_user_id)
          .with_template_id(template_id)
          .with_workspace_id(workspace_id)
          .with_error_code("NOT_FOUND");
        let err = AuthError::NotFound(format!("template {} not found", template_id));
        error!(
          workspace_id = %workspace_id,
          template_id = %template_id,
          actor_user_id = ?actor_user_id,
          error = %err,
          "template.assign.failed"
        );
        self
          .record_audit_event(
            Level::WARN,
            TemplateRegistryAuditAction::Failed,
            TEMPLATE_ASSIGNMENT_REJECTED_EVENT,
            &audit,
            "template assignment target not found",
            Some(audit_payload(
              "failed",
              "template assignment target not found",
              Some(serde_json::json!({
                "template_id": template_id,
                "workspace_id": workspace_id,
              })),
              Some(&err),
            )),
          )
          .await;
        return Err(err);
      }
      Err(err) => {
        error!(
          workspace_id = %workspace_id,
          template_id = %template_id,
          actor_user_id = ?actor_user_id,
          error = %err,
          "template.assign.failed"
        );
        return Err(err);
      }
    };
    let base_audit = TemplateAuditContext::unknown()
      .with_actor_user_id(actor_user_id)
      .with_template_id(template_id)
      .with_workspace_id(workspace_id);

    if let Err(err) = entry.can_assign() {
      let audit = base_audit.clone().with_error_code("INVALID_INPUT");
      self
        .record_audit_event(
          Level::WARN,
          TemplateRegistryAuditAction::Failed,
          TEMPLATE_ASSIGNMENT_REJECTED_EVENT,
          &audit,
          "template assignment rejected",
          Some(audit_payload(
            "failed",
            "template assignment rejected",
            Some(serde_json::json!({
              "template_id": template_id,
              "workspace_id": workspace_id,
              "reason": err.to_string(),
            })),
            Some(&AuthError::InvalidInput(err.to_string())),
          )),
        )
        .await;
      return Err(AuthError::InvalidInput(err.to_string()));
    }

    let resolved_revision = match selection_mode {
      SelectionMode::Published => match self.store.get_latest_published_revision(template_id).await {
        Ok(revision) => revision,
        Err(err) => {
          warn!(
            template_id = %template_id,
            workspace_id = %workspace_id,
            error = %err,
            "template assignment audit could not resolve latest published revision"
          );
          None
        }
      },
      SelectionMode::PinnedRevision => match selected_revision_id {
        Some(revision_id) => match self.store.get_revision(revision_id).await {
          Ok(revision) => revision,
          Err(err) => {
            warn!(
              revision_id = %revision_id,
              template_id = %template_id,
              workspace_id = %workspace_id,
              error = %err,
              "template assignment audit could not resolve pinned revision"
            );
            None
          }
        },
        None => None,
      },
    };
    if selection_mode == SelectionMode::PinnedRevision {
      let revision = resolved_revision
        .as_ref()
        .ok_or_else(|| AuthError::InvalidInput("a pinned assignment requires an existing revision".to_string()))?;
      if revision.template_id != template_id {
        return Err(AuthError::InvalidInput(
          "the pinned revision does not belong to the selected template".to_string(),
        ));
      }
      if !matches!(revision.state, RevisionState::Published | RevisionState::Deprecated) {
        return Err(AuthError::InvalidInput("the pinned revision is not usable".to_string()));
      }
    }

    let policy = WorkspaceTemplatePolicy {
      id: uuid::Uuid::new_v4(),
      workspace_id,
      template_id,
      selection_mode,
      selected_revision_id,
      provisioning_mode: if resolved_revision.as_ref().is_some_and(revision_is_guide) {
        ProvisioningMode::SeedOnce
      } else {
        provisioning_mode
      },
      is_enabled: true,
      created_at: chrono::Utc::now(),
      updated_at: chrono::Utc::now(),
    };
    if let Err(err) = self
      .store
      .create_policy_for_explicit_assignment(&policy, resolved_revision.as_ref().map(|revision| revision.id))
      .await
    {
      error!(
        workspace_id = %workspace_id,
        template_id = %template_id,
        policy_id = %policy.id,
        actor_user_id = ?actor_user_id,
        error = %err,
        "template.assign.failed"
      );
      return Err(err);
    }

    let audit = resolved_revision
      .as_ref()
      .map(TemplateAuditContext::from_revision)
      .unwrap_or_else(TemplateAuditContext::unknown)
      .with_actor_user_id(actor_user_id)
      .with_template_id(template_id)
      .with_workspace_id(workspace_id)
      .with_policy_id(policy.id);
    self
      .record_audit_event(
        Level::INFO,
        TemplateRegistryAuditAction::Assigned,
        TEMPLATE_ASSIGNMENT_CREATED_EVENT,
        &audit,
        "template assigned to workspace",
        Some(audit_payload(
          "created",
          "template assigned to workspace",
          Some(serde_json::json!({
            "template_id": template_id,
            "workspace_id": workspace_id,
            "policy_id": policy.id,
            "selection_mode": selection_mode.to_string(),
            "selected_revision_id": selected_revision_id,
            "provisioning_mode": provisioning_mode.to_string(),
          })),
          None,
        )),
      )
      .await;
    info!(
      workspace_id = %workspace_id,
      template_id = %template_id,
      policy_id = %policy.id,
      actor_user_id = ?actor_user_id,
      "template.assign.success"
    );
    Ok(policy)
  }

  /// Remove a workspace template assignment by deleting its policy.
  #[instrument(skip(self))]
  pub async fn remove_template_assignment(&self, policy_id: WorkspaceTemplatePolicyId) -> AuthResult<()> {
    info!(policy_id = %policy_id, "template.assignment.remove.start");
    let result = self.remove_template_assignment_with_actor(policy_id, None).await;
    match &result {
      Ok(()) => info!(policy_id = %policy_id, "template.assignment.remove.success"),
      Err(err) => error!(policy_id = %policy_id, error = %err, "template.assignment.remove.failed"),
    }
    result
  }

  #[instrument(skip(self))]
  pub async fn remove_template_assignment_with_actor(
    &self,
    policy_id: WorkspaceTemplatePolicyId,
    actor_user_id: Option<UserId>,
  ) -> AuthResult<()> {
    info!(policy_id = %policy_id, actor_user_id = ?actor_user_id, "template.assignment.remove.start");
    let policy = match self.store.get_policy(policy_id).await {
      Ok(Some(policy)) => policy,
      Ok(None) => {
        let audit = TemplateAuditContext::unknown()
          .with_actor_user_id(actor_user_id)
          .with_policy_id(policy_id)
          .with_error_code("NOT_FOUND");
        let err = AuthError::NotFound(format!("policy {} not found", policy_id));
        error!(policy_id = %policy_id, actor_user_id = ?actor_user_id, error = %err, "template.assignment.remove.failed");
        self
          .record_audit_event(
            Level::WARN,
            TemplateRegistryAuditAction::Failed,
            TEMPLATE_ASSIGNMENT_REMOVED_EVENT,
            &audit,
            "template assignment removal target not found",
            Some(audit_payload(
              "failed",
              "template assignment removal target not found",
              Some(serde_json::json!({ "policy_id": policy_id })),
              Some(&err),
            )),
          )
          .await;
        return Err(err);
      }
      Err(err) => {
        error!(policy_id = %policy_id, actor_user_id = ?actor_user_id, error = %err, "template.assignment.remove.failed");
        return Err(err);
      }
    };
    let revision = match policy.selection_mode {
      SelectionMode::Published => match self.store.get_latest_published_revision(policy.template_id).await {
        Ok(revision) => revision,
        Err(err) => {
          warn!(
            policy_id = %policy.id,
            template_id = %policy.template_id,
            workspace_id = %policy.workspace_id,
            error = %err,
            "template assignment removal audit could not resolve latest published revision"
          );
          None
        }
      },
      SelectionMode::PinnedRevision => match policy.selected_revision_id {
        Some(revision_id) => match self.store.get_revision(revision_id).await {
          Ok(revision) => revision,
          Err(err) => {
            warn!(
              policy_id = %policy.id,
              revision_id = %revision_id,
              template_id = %policy.template_id,
              workspace_id = %policy.workspace_id,
              error = %err,
              "template assignment removal audit could not resolve pinned revision"
            );
            None
          }
        },
        None => None,
      },
    };
    let audit = revision
      .as_ref()
      .map(TemplateAuditContext::from_revision)
      .unwrap_or_else(TemplateAuditContext::unknown)
      .with_actor_user_id(actor_user_id)
      .with_template_id(policy.template_id)
      .with_workspace_id(policy.workspace_id)
      .with_policy_id(policy.id);

    if let Err(err) = self.store.delete_policy(policy_id).await {
      let audit = audit.clone().with_error_code(audit_error_code(&err));
      error!(
        policy_id = %policy_id,
        workspace_id = %policy.workspace_id,
        template_id = %policy.template_id,
        actor_user_id = ?actor_user_id,
        error = %err,
        "template.assignment.remove.failed"
      );
      self
        .record_audit_event(
          Level::WARN,
          TemplateRegistryAuditAction::Failed,
          TEMPLATE_ASSIGNMENT_REMOVED_EVENT,
          &audit,
          "template assignment removal failed",
          Some(audit_payload(
            "failed",
            "template assignment removal failed",
            Some(serde_json::json!({
              "policy_id": policy_id,
              "workspace_id": policy.workspace_id,
              "template_id": policy.template_id,
            })),
            Some(&err),
          )),
        )
        .await;
      return Err(err);
    }

    self
      .record_audit_event(
        Level::INFO,
        TemplateRegistryAuditAction::Deleted,
        TEMPLATE_ASSIGNMENT_REMOVED_EVENT,
        &audit,
        "template assignment removed",
        Some(audit_payload(
          "removed",
          "template assignment removed",
          Some(serde_json::json!({
            "policy_id": policy_id,
            "workspace_id": policy.workspace_id,
            "template_id": policy.template_id,
            "revision_id": audit.revision_id,
          })),
          None,
        )),
      )
      .await;
    info!(
      policy_id = %policy_id,
      workspace_id = %policy.workspace_id,
      template_id = %policy.template_id,
      actor_user_id = ?actor_user_id,
      "template.assignment.remove.success"
    );
    Ok(())
  }

  /// Retire a workspace template assignment and its active instance, if any.
  #[instrument(skip(self))]
  pub async fn retire_template_assignment(&self, policy_id: WorkspaceTemplatePolicyId) -> AuthResult<()> {
    info!(policy_id = %policy_id, "template.assignment.retire.start");
    let result = self.retire_template_assignment_with_actor(policy_id, None).await;
    match &result {
      Ok(()) => info!(policy_id = %policy_id, "template.assignment.retire.success"),
      Err(err) => error!(policy_id = %policy_id, error = %err, "template.assignment.retire.failed"),
    }
    result
  }

  /// Retire an automatically selected source without reclaiming explicit policy
  /// choices or deleting edited reader content. Callers own the release scope;
  /// this boundary owns native content attestation and the final deletion fence.
  #[instrument(skip_all, fields(policy_id = %policy_id))]
  pub async fn retire_unchanged_template_assignment(&self, policy_id: WorkspaceTemplatePolicyId) -> AuthResult<()> {
    let Some(policy) = self.store.get_policy(policy_id).await? else {
      return Ok(());
    };
    if !policy.is_enabled
      || policy.selection_mode != SelectionMode::Published
      || policy.provisioning_mode == ProvisioningMode::ManualUpdate
    {
      return Ok(());
    }
    let instance = self
      .store
      .find_instance(policy.workspace_id, policy.template_id)
      .await?;
    let guide = if let Some(instance) = &instance {
      self
        .store
        .get_revision(instance.revision_id)
        .await?
        .as_ref()
        .is_some_and(revision_is_guide)
    } else {
      policy.provisioning_mode == ProvisioningMode::SeedOnce
        && self
          .store
          .list_revisions(policy.template_id, 0, 200)
          .await?
          .iter()
          .any(revision_is_guide)
    };
    if guide {
      // Native retirement already removes only delivery ownership for guides.
      return self.retire_template_assignment(policy_id).await;
    }
    if policy.provisioning_mode != ProvisioningMode::ManagedUntilLocalEdit {
      return Ok(());
    }
    if let Some(instance) = &instance
      && instance.workspace_doc_id.is_none()
      && instance.workspace_doc_key.is_some()
      && self
        .store
        .source_attribution(policy.workspace_id, policy.template_id)
        .await?
        .is_some_and(|source| source.resolved_doc_id.is_some())
    {
      return Err(AuthError::InvalidInput(
        "source binding requires explicit release recovery".into(),
      ));
    }
    let source_revision = if let Some(instance) = instance
      .as_ref()
      .filter(|instance| instance.state != InstanceState::Detached)
    {
      self.unchanged_source_revision(instance).await?
    } else {
      None
    };
    if source_revision.is_none() {
      self
        .store
        .preserve_source_as_custom(policy.workspace_id, policy.template_id)
        .await?;
    }
    self
      .retire_template_assignment_inner(policy_id, None, source_revision, true)
      .await
  }

  #[instrument(skip(self))]
  pub async fn retire_template_assignment_with_actor(
    &self,
    policy_id: WorkspaceTemplatePolicyId,
    actor_user_id: Option<UserId>,
  ) -> AuthResult<()> {
    self
      .retire_template_assignment_inner(policy_id, actor_user_id, None, false)
      .await
  }

  pub(super) async fn retire_template_assignment_inner(
    &self,
    policy_id: WorkspaceTemplatePolicyId,
    actor_user_id: Option<UserId>,
    source_revision: Option<(DocId, i64)>,
    automatic: bool,
  ) -> AuthResult<()> {
    info!(policy_id = %policy_id, actor_user_id = ?actor_user_id, "template.assignment.retire.start");
    let policy = match self.store.get_policy(policy_id).await {
      Ok(Some(policy)) => policy,
      Ok(None) => {
        let audit = TemplateAuditContext::unknown()
          .with_actor_user_id(actor_user_id)
          .with_policy_id(policy_id)
          .with_error_code("NOT_FOUND");
        let err = AuthError::NotFound(format!("policy {} not found", policy_id));
        error!(policy_id = %policy_id, actor_user_id = ?actor_user_id, error = %err, "template.assignment.retire.failed");
        self
          .record_audit_event(
            Level::WARN,
            TemplateRegistryAuditAction::Failed,
            TEMPLATE_ASSIGNMENT_RETIRED_EVENT,
            &audit,
            "template assignment retirement target not found",
            Some(audit_payload(
              "failed",
              "template assignment retirement target not found",
              Some(serde_json::json!({ "policy_id": policy_id })),
              Some(&err),
            )),
          )
          .await;
        return Err(err);
      }
      Err(err) => {
        error!(policy_id = %policy_id, actor_user_id = ?actor_user_id, error = %err, "template.assignment.retire.failed");
        return Err(err);
      }
    };
    let revision = match policy.selection_mode {
      SelectionMode::Published => match self.store.get_latest_published_revision(policy.template_id).await {
        Ok(revision) => revision,
        Err(err) => {
          warn!(
            policy_id = %policy.id,
            template_id = %policy.template_id,
            workspace_id = %policy.workspace_id,
            error = %err,
            "template assignment retirement audit could not resolve latest published revision"
          );
          None
        }
      },
      SelectionMode::PinnedRevision => match policy.selected_revision_id {
        Some(revision_id) => match self.store.get_revision(revision_id).await {
          Ok(revision) => revision,
          Err(err) => {
            warn!(
              policy_id = %policy.id,
              revision_id = %revision_id,
              template_id = %policy.template_id,
              workspace_id = %policy.workspace_id,
              error = %err,
              "template assignment retirement audit could not resolve pinned revision"
            );
            None
          }
        },
        None => None,
      },
    };
    let audit = revision
      .as_ref()
      .map(TemplateAuditContext::from_revision)
      .unwrap_or_else(TemplateAuditContext::unknown)
      .with_actor_user_id(actor_user_id)
      .with_template_id(policy.template_id)
      .with_workspace_id(policy.workspace_id)
      .with_policy_id(policy.id);

    let reader_owned_guide = match self
      .store
      .find_instance(policy.workspace_id, policy.template_id)
      .await?
    {
      Some(instance) => self
        .store
        .get_revision(instance.revision_id)
        .await?
        .as_ref()
        .is_some_and(revision_is_guide),
      None => false,
    };
    let retiring = if automatic {
      if !policy.is_enabled
        || policy.selection_mode != SelectionMode::Published
        || policy.provisioning_mode != ProvisioningMode::ManagedUntilLocalEdit
      {
        return Err(AuthError::InvalidInput("source replacement eligibility changed".into()));
      }
      self.store.begin_eligible_source_retirement(&policy).await?
    } else {
      self
        .store
        .begin_central_source_retirement(policy.workspace_id, policy.template_id)
        .await?
    };
    let retired_instance_id = retiring.as_ref().map(|source| source.instance_id);
    if let Some((instance_id, retired_key)) = retiring.as_ref().filter(|_| !reader_owned_guide).and_then(|source| {
      source
        .workspace_doc_key
        .clone()
        .or_else(|| source.workspace_doc_id.map(|id| id.to_string()))
        .map(|key| (source.instance_id, key))
    }) {
      let recorded = self
        .store
        .list_audit_events(
          Some(TemplateRegistryAuditEventFilter {
            event_type: Some(TEMPLATE_DEFAULT_REPLACED_EVENT.into()),
            policy_id: Some(policy_id),
            ..TemplateRegistryAuditEventFilter::default()
          }),
          0,
          1,
        )
        .await?;
      if recorded.is_empty() {
        // Keep the old key durable before deletion/clearing its binding. Readers
        // expose this effect only after the physical source is actually absent.
        self.persist_audit_event(Level::INFO,TemplateRegistryAuditAction::Updated,TEMPLATE_DEFAULT_REPLACED_EVENT,
          &audit.clone().with_instance_id(instance_id),
          "template default source withdrawal pending",Some(json!({
            "retired_source_doc_id":retired_key,"replacement_source_doc_id":null,"source_template_id":policy.template_id,
          }))).await?;
      }
    }
    if let Some(source) = retiring {
      debug!(
        workspace_id = %policy.workspace_id,
        template_id = %policy.template_id,
        instance_id = %source.instance_id,
        source = %source.source,
        "template central source retirement started"
      );
      if let Some(source_doc_id) = source.workspace_doc_id.filter(|_| !reader_owned_guide) {
        if automatic && source_revision.is_none() {
          // An edited source was relinquished before this transaction. A newly
          // linked body is not covered by that missing-source observation.
          return Err(AuthError::InvalidInput(
            "automatic retirement source changed; retry recovery".into(),
          ));
        }
        let Some(doc_service) = &self.doc_service else {
          return Err(AuthError::Storage(
            "template retirement document lifecycle is unavailable".to_string(),
          ));
        };
        let source_key = source.workspace_doc_key.unwrap_or_else(|| source_doc_id.to_string());
        let request = PermanentDeleteRequest {
          workspace_id: policy.workspace_id,
          actor_user_id,
          mode: PermanentDeleteMode::SelectedDocs,
          doc_ids: vec![source_key],
        };
        let deleted = match source_revision {
          Some((expected_doc, revision)) => {
            doc_service
              .permanently_delete_source_at_revision(request, expected_doc, revision)
              .await?
          }
          None => doc_service.permanently_delete_documents(request).await?,
        };
        if !deleted.is_success() || deleted.deleted + deleted.already_deleted + deleted.not_found != 1 {
          return Err(AuthError::Storage(
            "template source permanent deletion did not complete".to_string(),
          ));
        }
      }
      self
        .store
        .complete_central_source_retirement(policy.workspace_id, policy.template_id)
        .await?;
    }

    let audit = if let Some(instance_id) = retired_instance_id {
      audit.clone().with_instance_id(instance_id)
    } else {
      audit.clone()
    };
    let retirement_recorded = self
      .store
      .list_audit_events(
        Some(TemplateRegistryAuditEventFilter {
          action: Some(TemplateRegistryAuditAction::Deleted),
          event_type: Some(TEMPLATE_ASSIGNMENT_RETIRED_EVENT.to_string()),
          policy_id: Some(policy_id),
          ..TemplateRegistryAuditEventFilter::default()
        }),
        0,
        1,
      )
      .await?
      .into_iter()
      .next()
      .is_some();
    if !retirement_recorded {
      self
        .persist_audit_event(
          Level::INFO,
          TemplateRegistryAuditAction::Deleted,
          TEMPLATE_ASSIGNMENT_RETIRED_EVENT,
          &audit,
          "template assignment retired",
          Some(audit_payload(
            "retired",
            "template assignment retired",
            Some(serde_json::json!({
              "policy_id": policy_id,
              "workspace_id": policy.workspace_id,
              "template_id": policy.template_id,
              "revision_id": audit.revision_id,
              "instance_id": retired_instance_id,
            })),
            None,
          )),
        )
        .await?;
    }

    if let Err(err) = self.store.delete_policy(policy_id).await {
      let failed_audit = audit.clone().with_error_code(audit_error_code(&err));
      self
        .record_audit_event(
          Level::WARN,
          TemplateRegistryAuditAction::Failed,
          TEMPLATE_ASSIGNMENT_RETIRED_EVENT,
          &failed_audit,
          "template assignment retirement cleanup remains pending",
          Some(audit_payload(
            "failed",
            "template assignment retirement cleanup remains pending",
            Some(serde_json::json!({
              "policy_id": policy_id,
              "workspace_id": policy.workspace_id,
              "template_id": policy.template_id,
            })),
            Some(&err),
          )),
        )
        .await;
      return Err(err);
    }
    info!(
      policy_id = %policy_id,
      workspace_id = %policy.workspace_id,
      template_id = %policy.template_id,
      instance_id = ?retired_instance_id,
      actor_user_id = ?actor_user_id,
      "template.assignment.retire.success"
    );
    Ok(())
  }
}
