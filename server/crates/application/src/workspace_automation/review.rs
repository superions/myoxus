// SPDX-License-Identifier: AGPL-3.0-or-later
//! Native document-review commands. Runtime continuation never grants review
//! authority or interprets document revisions, assignments, or decision reasons.
use super::*;
use myoxus_domain::{assistant_package::*, database::*, permission::*, workspace_automation::*};
use std::collections::BTreeMap;

pub fn document_review_digest(plan: &PreparedDocumentReview) -> WorkspaceAutomationResult<String> {
  Ok(hex::encode(Sha256::digest(
    serde_json::to_vec(plan).map_err(|_| runtime::unavailable())?,
  )))
}

/// Derive the authoritative user-facing lifecycle state of a document review run
/// from persisted decisions, terminal artifacts/status, and live checks for
/// in-flight runs. Persisted terminal facts take precedence over live probes so
/// stopped, failed, or previously expired runs stay immutable and match SQL
/// classification in `list_document_reviews`.
pub(crate) fn derive_review_lifecycle_state(
  run: &WorkspaceAutomationRun,
  decision: Option<&DocumentReviewDecision>,
  artifacts: &DocumentReviewRunArtifacts,
  reason_code: Option<&str>,
  deadline_at: chrono::DateTime<Utc>,
) -> DocumentReviewLifecycleState {
  if let Some(decision) = decision {
    return match decision {
      DocumentReviewDecision::Approve { .. } => DocumentReviewLifecycleState::Approved,
      DocumentReviewDecision::RequestChanges { .. } => DocumentReviewLifecycleState::ChangesRequested,
    };
  }
  if artifacts.invalid_reason.is_some() {
    return DocumentReviewLifecycleState::Invalidated;
  }
  if artifacts.expired_at.is_some() {
    return DocumentReviewLifecycleState::Expired;
  }
  match run.status {
    WorkspaceAutomationRunStatus::Skipped => DocumentReviewLifecycleState::Stopped,
    WorkspaceAutomationRunStatus::Failed | WorkspaceAutomationRunStatus::DeadLetter => {
      DocumentReviewLifecycleState::Failed
    }
    WorkspaceAutomationRunStatus::Queued | WorkspaceAutomationRunStatus::Running => {
      if matches!(
        reason_code,
        Some(
          "DOCUMENT_REVIEW_SOURCE_CHANGED"
            | "DOCUMENT_REVIEW_TASK_REASSIGNED"
            | "DOCUMENT_REVIEW_TASK_COMPLETED_OUTSIDE_DECISION"
            | "DOCUMENT_REVIEW_SOURCE_UNAVAILABLE"
            | "DOCUMENT_REVIEW_TASK_UNAVAILABLE"
        )
      ) {
        DocumentReviewLifecycleState::Invalidated
      } else if reason_code == Some("DOCUMENT_REVIEW_EXPIRED") || deadline_at <= Utc::now() {
        DocumentReviewLifecycleState::Expired
      } else {
        DocumentReviewLifecycleState::Pending
      }
    }
    WorkspaceAutomationRunStatus::Succeeded => DocumentReviewLifecycleState::Pending,
  }
}
fn invalid() -> WorkspaceAutomationServiceError {
  WorkspaceAutomationServiceError::new(ERR_AUTOMATION_ACTION_INVALID, "Document review input unavailable")
}

/// Optional read-only collaborators used by `document_review_preflight`.
#[derive(Clone)]
pub struct DocumentReviewPreflightCollaborators {
  pub metadata_policy: crate::document_metadata_policy::DocumentMetadataPolicyService,
  pub metadata_reader: Arc<dyn crate::document_metadata::DocumentMetadataProjectionReader>,
  pub comments: Option<crate::comment::CommentService>,
}

/// Stage-2 collaborators for document review lifecycle automations:
/// review-start snapshot capture, schema-aware status transitions, pinned
/// approval version creation, and closed-loop recurring review renewal.
#[derive(Clone)]
pub struct DocumentReviewAutomationCollaborators {
  pub metadata_policy: crate::document_metadata_policy::DocumentMetadataPolicyService,
  pub status_transition: crate::document_metadata_policy::DocumentStatusTransitionService,
  pub version_create: crate::document_version::DocumentVersionCreateService,
  pub version_repo: Arc<dyn myoxus_domain::repositories::DocumentVersionRepository>,
  pub review_planning_repo: Arc<dyn crate::document_metadata::review::DocumentReviewPlanningRepository>,
}

/// Schedule-derived options threaded into `prepare_metadata_document_review`.
#[derive(Debug, Clone, Copy, Default)]
pub struct ScheduledDocumentReviewOptions {
  pub destination_database_id: Option<Uuid>,
  pub auto_transition_status: bool,
  pub auto_version_on_approval: bool,
  pub create_handover_task: bool,
}

/// Paginated application-level projection for document review discovery queries.
#[derive(Debug, Clone)]
pub struct DocumentReviewConnection {
  pub active_review: Option<DocumentReviewView>,
  pub items: Vec<DocumentReviewView>,
  pub total_count: i64,
  pub has_more: bool,
}
impl WorkspaceAutomationService {
  /// A source-deadline cycle owns stable native identities even if preferences,
  /// metadata or a losing retry proposal changes before its receipt is returned.
  pub fn accepted_scheduled_document_review(
    &self,
    plan: PreparedDocumentReview,
    schedule: Uuid,
    generation: i64,
  ) -> WorkspaceAutomationResult<AcceptedAutomationRun> {
    let source_deadline = plan.source_metadata_deadline.ok_or_else(invalid)?;
    if schedule != myoxus_domain::scheduling::document_review_schedule_id(plan.source_document_id) || generation < 1 {
      return Err(invalid());
    }
    let occurrence = myoxus_domain::scheduling::document_review_occurrence_id(plan.source_document_id, source_deadline);
    let fingerprint = hex::encode(Sha256::digest(
      serde_json::to_vec(&(
        "metadata-document-review",
        plan.actor_id,
        plan.workspace_id,
        plan.source_document_id,
        source_deadline,
        &plan.package,
      ))
      .map_err(|_| invalid())?,
    ));
    let definition = compile_review_definition(&plan, self.review_policy()?)?;
    let wait_id = review_wait(&definition)?.0.to_owned();
    Ok(AcceptedAutomationRun {
      run_id: Uuid::new_v5(&occurrence, b"run"),
      workspace_id: plan.workspace_id,
      actor_id: Some(plan.actor_id),
      automation_id: None,
      trigger: None,
      workspace_setup: None,
      confirmed_request: None,
      document_review: Some(AcceptedDocumentReview {
        request_id: occurrence,
        scheduling_generation: Some(generation),
        fingerprint,
        plan,
        review_task_id: Uuid::new_v5(&occurrence, b"review-task"),
        follow_up_task_id: Uuid::new_v5(&occurrence, b"follow-up-task"),
        wait_id,
      }),
      task_handover: None,
      task_maintenance: None,
      personal_rule: None,
      recurring_task: None,
      calendar_protocol: None,
      definition,
    })
  }
  /// Standing metadata consent needs both metadata editing and the same
  /// workspace CreateDoc authority used by native Task capture.
  pub async fn assert_metadata_review_authority(
    &self,
    actor: Uuid,
    workspace: Uuid,
    document: Uuid,
  ) -> WorkspaceAutomationResult<()> {
    self
      .permission
      .assert(
        &WorkspaceResource {
          user_id: actor,
          workspace_id: workspace,
        },
        WorkspaceAction::CreateDoc,
      )
      .await
      .map_err(|_| runtime::unavailable())?;
    if !self
      .permission
      .get_effective_doc_role(actor, workspace, document)
      .await
      .map_err(|_| runtime::unavailable())?
      .can(DocAction::Update)
    {
      return Err(runtime::unavailable());
    }
    Ok(())
  }
  /// Metadata planning reuses the manual source/authority checks, without
  /// allocating a Run or weakening manual confirmation's future deadline.
  #[instrument(skip_all)]
  #[allow(clippy::too_many_arguments)]
  pub async fn prepare_metadata_document_review(
    &self,
    actor: Uuid,
    workspace: Uuid,
    document: Uuid,
    reviewer: Uuid,
    deadline: chrono::DateTime<chrono::Utc>,
    zone: &str,
    locale: &str,
    package: &AssistantPackageIdentity,
    options: ScheduledDocumentReviewOptions,
  ) -> Result<PreparedDocumentReview, &'static str> {
    self
      .assert_metadata_review_authority(actor, workspace, document)
      .await
      .map_err(|_| "reviewActorUnavailable")?;
    self
      .permission
      .assert(
        &WorkspaceResource {
          user_id: reviewer,
          workspace_id: workspace,
        },
        WorkspaceAction::CreateDoc,
      )
      .await
      .map_err(|_| "reviewerDecisionUnavailable")?;
    if !self
      .permission
      .get_effective_doc_role(reviewer, workspace, document)
      .await
      .map_err(|_| "reviewerUnavailable")?
      .can(DocAction::Read)
    {
      return Err("reviewerSourceForbidden");
    }
    let native = self
      .context_actions()
      .map_err(|_| "formalReviewUnavailable")?
      .ok_or("formalReviewUnavailable")?;
    let target = if let Some(database_id) = options.destination_database_id {
      let candidate = ContextDocumentTarget {
        database_id,
        task_id: None,
      };
      native
        .packages
        .context_document_context(actor, workspace, &candidate)
        .await
        .map_err(|_| "reviewDestinationUnavailable")?;
      candidate
    } else {
      native
        .packages
        .metadata_review_target(actor, workspace)
        .await
        .map_err(|_| "reviewDestinationUnavailable")?
    };
    let inputs = native
      .packages
      .retained_inputs(package, AssistantPackageContext::TaskContainerAssistance)
      .ok_or("formalReviewSourceUnavailable")?;
    let source = self
      .doc_service
      .get_doc_metadata(document)
      .await
      .map_err(|_| "reviewSourceUnavailable")?
      .ok_or("reviewSourceUnavailable")?;
    let mut answers = BTreeMap::new();
    for input in inputs {
      let value = match input.target {
        AssistantInputTarget::SourceDocument => AssistantValue::Document(document),
        AssistantInputTarget::Reviewer => AssistantValue::Members(vec![reviewer]),
        AssistantInputTarget::Destination => AssistantValue::DatabaseDestination(target.database_id),
        AssistantInputTarget::Title => AssistantValue::Text(source.title.clone()),
        AssistantInputTarget::Deadline => AssistantValue::DateTime(DatabaseDateTimeValue {
          start: deadline,
          end: None,
          all_day: false,
          time_zone: zone.into(),
        }),
        AssistantInputTarget::AutoTransitionStatus => AssistantValue::Boolean(options.auto_transition_status),
        AssistantInputTarget::AutoVersionOnApproval => AssistantValue::Boolean(options.auto_version_on_approval),
        AssistantInputTarget::CreateHandoverTask => AssistantValue::Boolean(options.create_handover_task),
        _ => continue,
      };
      answers.insert(input.id.clone(), value);
    }
    self
      .prepare_document_review_inner(actor, workspace, target, package, answers, locale, 1, None, true)
      .await
      .map_err(|_| "reviewPrerequisitesUnavailable")
  }
  /// Read-only pre-flight diagnostics for requesting a formal document review.
  /// Never creates a task, run, or metadata write, and enforces live ACL checks.
  #[instrument(skip_all, fields(%actor, %workspace, %doc_id, reviewer = ?reviewer_id))]
  pub async fn document_review_preflight(
    &self,
    actor: UserId,
    workspace: WorkspaceId,
    doc_id: myoxus_domain::ids::DocId,
    reviewer_id: Option<UserId>,
  ) -> WorkspaceAutomationResult<DocumentReviewPreflight> {
    let workspace_role = self
      .permission
      .get_effective_workspace_role(actor, workspace)
      .await
      .map_err(|_| runtime::unavailable())?;
    if !workspace_role.is_some_and(|role| role.can(WorkspaceAction::Read)) {
      return Err(WorkspaceAutomationServiceError::new(
        ERR_AUTOMATION_FORBIDDEN,
        "Document review preflight unavailable",
      ));
    }
    if reviewer_id.is_some_and(|reviewer| reviewer != actor)
      && !workspace_role.is_some_and(|role| role.can(WorkspaceAction::UsersRead))
    {
      return Err(WorkspaceAutomationServiceError::new(
        ERR_AUTOMATION_FORBIDDEN,
        "Document review preflight unavailable",
      ));
    }
    let actor_doc_role = self
      .permission
      .get_effective_doc_role(actor, workspace, doc_id)
      .await
      .map_err(|_| runtime::unavailable())?;
    if !actor_doc_role.can(DocAction::Read) {
      return Err(WorkspaceAutomationServiceError::new(
        ERR_AUTOMATION_FORBIDDEN,
        "Document review preflight unavailable",
      ));
    }
    let document = self
      .doc_service
      .get_doc_metadata(doc_id)
      .await
      .map_err(|_| runtime::unavailable())?
      .filter(|doc| {
        doc.workspace_id == Some(workspace) && doc.deleted_at.is_none() && !doc.blocked && !doc.is_workspace_root
      })
      .ok_or_else(|| {
        WorkspaceAutomationServiceError::new(ERR_REVIEW_SOURCE_UNAVAILABLE, "Document review source unavailable")
      })?;
    let active_review_run_id = self
      .repo
      .list_document_reviews_for_document(workspace, doc_id, PageRequest { limit: 1, offset: 0 })
      .await?
      .active_review
      .map(|run| run.id);

    let (
      missing_required_metadata_count,
      active_status_schema_key,
      supports_auto_status_transition,
      suggested_reviewer_id,
      suggested_deadline_at,
    ) = if let Some(collab) = &self.review_preflight {
      let policy = collab
        .metadata_policy
        .load_policy(doc_id, workspace)
        .await
        .map_err(|_| runtime::unavailable())?;
      let projection = collab
        .metadata_reader
        .projection(doc_id, workspace)
        .await
        .map_err(|_| runtime::unavailable())?;
      let validation = crate::document_metadata::DocumentMetadataValidationService::new().validate(
        &policy.definitions,
        &projection,
        crate::document_metadata_policy::DocumentMetadataAction::TransitionStatus,
      );
      let schema_key = policy.active_status_schema.as_ref().map(|schema| schema.key.clone());
      let supports_auto = matches!(schema_key.as_deref(), Some("review" | "controlled"));
      let now = Utc::now();
      let suggested_reviewer = projection
        .fields
        .iter()
        .find(|field| field.key == "responsible")
        .and_then(|field| field.user_id)
        .filter(|uid| *uid != actor);
      let review_due = projection
        .fields
        .iter()
        .find(|field| field.key == "reviewDueAt")
        .and_then(|field| field.timestamp_value);
      let valid_until = projection
        .fields
        .iter()
        .find(|field| field.key == "validUntil")
        .and_then(|field| field.timestamp_value);
      let suggested_deadline = review_due.into_iter().chain(valid_until).filter(|ts| *ts > now).min();
      (
        validation.missing_required_metadata_fields.len() as i64,
        schema_key,
        supports_auto,
        suggested_reviewer,
        suggested_deadline,
      )
    } else {
      (0, None, false, None, None)
    };

    let unresolved_comment_count = match self
      .review_preflight
      .as_ref()
      .and_then(|collab| collab.comments.as_ref())
    {
      Some(comments) => comments
        .count_unresolved_threads_for_doc(doc_id)
        .await
        .map_err(|_| runtime::unavailable())?,
      None => 0,
    };

    let (reviewer_can_read, reviewer_can_decide) = if let Some(reviewer) = reviewer_id {
      let reviewer_role = self
        .permission
        .get_effective_workspace_role(reviewer, workspace)
        .await
        .map_err(|_| runtime::unavailable())?;
      let is_active_member = reviewer_role.is_some();
      let can_decide = reviewer_role.is_some_and(|role| role.can(WorkspaceAction::CreateDoc));
      let can_read = is_active_member
        && self
          .permission
          .get_effective_doc_role(reviewer, workspace, doc_id)
          .await
          .map_err(|_| runtime::unavailable())?
          .can(DocAction::Read);
      (Some(can_read), Some(can_decide))
    } else {
      (None, None)
    };

    let can_create_named_version = actor_doc_role.can(DocAction::Update);

    Ok(DocumentReviewPreflight {
      document_title: document.title,
      reviewer_can_read,
      reviewer_can_decide,
      missing_required_metadata_count,
      unresolved_comment_count,
      active_review_run_id,
      active_status_schema_key,
      supports_auto_status_transition,
      can_create_named_version,
      suggested_reviewer_id,
      suggested_deadline_at,
    })
  }
  #[instrument(skip_all)]
  #[allow(clippy::too_many_arguments)]
  pub async fn prepare_document_review(
    &self,
    actor: UserId,
    workspace: WorkspaceId,
    target: ContextDocumentTarget,
    identity: &AssistantPackageIdentity,
    answers: BTreeMap<String, AssistantValue>,
    locale: &str,
    client_version: u32,
    previous_review_run_id: Option<WorkspaceAutomationRunId>,
  ) -> WorkspaceAutomationResult<PreparedDocumentReview> {
    self
      .prepare_document_review_inner(
        actor,
        workspace,
        target,
        identity,
        answers,
        locale,
        client_version,
        previous_review_run_id,
        false,
      )
      .await
  }

  #[allow(clippy::too_many_arguments)]
  async fn prepare_document_review_inner(
    &self,
    actor: UserId,
    workspace: WorkspaceId,
    target: ContextDocumentTarget,
    identity: &AssistantPackageIdentity,
    answers: BTreeMap<String, AssistantValue>,
    locale: &str,
    client_version: u32,
    previous_review_run_id: Option<WorkspaceAutomationRunId>,
    allow_retained: bool,
  ) -> WorkspaceAutomationResult<PreparedDocumentReview> {
    let native = self.context_actions()?.ok_or_else(runtime::unavailable)?;
    let mut plan = native
      .packages
      .prepare_document_review_with_retention(
        actor,
        workspace,
        target,
        identity,
        answers,
        locale,
        client_version,
        &self.doc_service,
        &self.permission,
        allow_retained,
      )
      .await
      .map_err(review_database_error)?;
    if let Some(prev_run_id) = previous_review_run_id {
      let prev_run = self.repo.get_run(prev_run_id).await?.ok_or_else(invalid)?;
      if !matches!(prev_run.origin, WorkspaceAutomationRunOrigin::DocumentReview { .. }) {
        return Err(invalid());
      }
      let prev_review = prev_run
        .accepted
        .as_ref()
        .and_then(|accepted| accepted.document_review.as_ref())
        .ok_or_else(invalid)?;
      if prev_run.workspace_id != workspace || prev_review.plan.source_document_id != plan.source_document_id {
        return Err(invalid());
      }
      plan.previous_review_run_id = Some(prev_run_id);
    }
    plan.execution_available &= self.limits.enabled && self.runtime.is_some();
    compile_review_definition(&plan, self.review_policy()?)?;
    Ok(plan)
  }
  fn review_policy(&self) -> WorkspaceAutomationResult<AutomationExecutionPolicy> {
    Ok(AutomationExecutionPolicy {
      max_actions_per_run: u32::try_from(self.limits.max_actions_per_run).map_err(|_| invalid())?,
      max_retry_attempts: u32::try_from(self.limits.max_retry_attempts.max(1)).map_err(|_| invalid())?,
      webhook_timeout_seconds: self.limits.webhook_timeout_seconds,
    })
  }
  #[instrument(skip_all)]
  pub async fn start_document_review(
    &self,
    actor: UserId,
    workspace: WorkspaceId,
    target: ContextDocumentTarget,
    input: DocumentReviewStartInput,
  ) -> WorkspaceAutomationResult<DocumentReviewView> {
    // Preserve the exact 7-tuple fingerprint when `previous_review_run_id` is
    // absent so idempotent retries of already-persisted 1.0.0 runs match.
    let fingerprint = if let Some(prev_id) = input.previous_review_run_id {
      hex::encode(Sha256::digest(
        serde_json::to_vec(&(
          actor,
          workspace,
          &target,
          &input.package,
          &input.answers,
          &input.locale,
          input.client_version,
          prev_id,
        ))
        .map_err(|_| invalid())?,
      ))
    } else {
      hex::encode(Sha256::digest(
        serde_json::to_vec(&(
          actor,
          workspace,
          &target,
          &input.package,
          &input.answers,
          &input.locale,
          input.client_version,
        ))
        .map_err(|_| invalid())?,
      ))
    };
    // Receipt first: a retired package, lost reply, or deleted result cannot
    // reinterpret an accepted request or allocate another Task.
    let mut run = if let Some(run) = self
      .repo
      .get_document_review_request(actor, workspace, input.request_id)
      .await?
    {
      let accepted = run
        .accepted
        .as_ref()
        .and_then(|run| run.document_review.as_ref())
        .ok_or_else(runtime::unavailable)?;
      if accepted.fingerprint != fingerprint {
        return Err(WorkspaceAutomationServiceError::new(
          ERR_AUTOMATION_IDEMPOTENCY_CONFLICT,
          "Review request input changed",
        ));
      }
      run
    } else {
      let plan = self
        .prepare_document_review(
          actor,
          workspace,
          target,
          &input.package,
          input.answers,
          &input.locale,
          input.client_version,
          input.previous_review_run_id,
        )
        .await?;
      if !plan.execution_available || document_review_digest(&plan)? != input.plan_digest {
        return Err(invalid());
      }
      let definition = compile_review_definition(&plan, self.review_policy()?)?;
      let wait_id = review_wait(&definition)?.0.to_string();
      let accepted = AcceptedAutomationRun {
        recurring_task: None,
        calendar_protocol: None,
        workspace_setup: None,
        run_id: Uuid::new_v4(),
        automation_id: None,
        workspace_id: workspace,
        actor_id: Some(actor),
        trigger: None,
        confirmed_request: None,
        document_review: Some(AcceptedDocumentReview {
          scheduling_generation: None,
          request_id: input.request_id,
          fingerprint,
          plan,
          review_task_id: Uuid::new_v4(),
          follow_up_task_id: Uuid::new_v4(),
          wait_id,
        }),
        task_handover: None,
        task_maintenance: None,
        personal_rule: None,
        definition,
      };
      self
        .runtime
        .as_ref()
        .ok_or_else(runtime::unavailable)?
        .accept_document_review(accepted)
        .await?
    };
    if matches!(
      run.status,
      WorkspaceAutomationRunStatus::Queued | WorkspaceAutomationRunStatus::Running
    ) {
      // Capture the unnamed review-start snapshot immediately after acceptance
      // while the run is active so the review diff baseline has minimal race
      // window; transient failures defer to the fenced initial workflow effect.
      if let Err(error) = self.ensure_review_start_snapshot(run.id).await {
        warn!(run_id = %run.id, %error, "immediate review-start snapshot capture deferred to initial workflow effect");
      } else if let Some(refreshed) = self.repo.get_run(run.id).await? {
        run = refreshed;
      }
      let accepted = run.accepted.clone().ok_or_else(runtime::unavailable)?;
      let runtime = self.runtime.as_ref().ok_or_else(runtime::unavailable)?;
      runtime.register_definition(accepted.definition.clone()).await?;
      runtime.ensure_started(accepted).await?;
    }
    self.review_view(actor, run).await
  }

  /// Idempotently capture and persist the unnamed review-start history snapshot
  /// for an active, uninvalidated `document_review` run whose source revision
  /// still matches the accepted plan.
  #[instrument(skip_all, fields(%run_id))]
  pub async fn ensure_review_start_snapshot(&self, run_id: Uuid) -> WorkspaceAutomationResult<Option<i64>> {
    let Some(automations) = self.review_automations.as_ref() else {
      return Ok(None);
    };
    let Some(run) = self.repo.get_run(run_id).await? else {
      return Ok(None);
    };
    if !matches!(
      run.status,
      WorkspaceAutomationRunStatus::Queued | WorkspaceAutomationRunStatus::Running
    ) {
      return Ok(None);
    }
    let artifacts = run.review_artifacts.as_ref();
    if artifacts.is_some_and(|a| a.invalid_reason.is_some() || a.expired_at.is_some()) {
      return Ok(None);
    }
    let Some(review) = run.accepted.as_ref().and_then(|a| a.document_review.as_ref()) else {
      return Ok(None);
    };
    let existing = artifacts.and_then(|a| a.review_snapshot_history_id);
    capture_review_start_snapshot(
      &self.repo,
      &self.doc_service,
      automations,
      run.id,
      run.workspace_id,
      review.plan.source_document_id,
      &review.plan.source_external_id,
      &review.plan.source_revision,
      review.plan.actor_id,
      existing,
    )
    .await
  }
  #[instrument(skip_all)]
  pub async fn get_document_review(
    &self,
    actor: UserId,
    run: Uuid,
  ) -> WorkspaceAutomationResult<Option<DocumentReviewView>> {
    match self.repo.get_run(run).await? {
      Some(run)
        if run
          .accepted
          .as_ref()
          .is_some_and(|accepted| accepted.document_review.is_some()) =>
      {
        Ok(Some(self.review_view(actor, run).await?))
      }
      _ => Ok(None),
    }
  }
  #[instrument(skip_all)]
  pub async fn get_document_review_request(
    &self,
    actor: UserId,
    workspace: WorkspaceId,
    request: Uuid,
  ) -> WorkspaceAutomationResult<Option<DocumentReviewView>> {
    match self.repo.get_document_review_request(actor, workspace, request).await? {
      Some(run) => Ok(Some(self.review_view(actor, run).await?)),
      None => Ok(None),
    }
  }
  #[instrument(skip_all)]
  pub async fn get_document_review_for_task(
    &self,
    actor: UserId,
    workspace: WorkspaceId,
    database: DatabaseId,
    row: Uuid,
  ) -> WorkspaceAutomationResult<Option<DocumentReviewView>> {
    match self.repo.get_document_review_for_task(workspace, database, row).await? {
      Some(run) => Ok(Some(self.review_view(actor, run).await?)),
      None => Ok(None),
    }
  }
  /// Paginated document-scoped review history plus current active review.
  /// Enforces live workspace read and document `DocAction::Read` authorization.
  #[instrument(skip_all, fields(%actor, %workspace, %doc_id))]
  pub async fn list_document_reviews_for_document(
    &self,
    actor: UserId,
    workspace: WorkspaceId,
    doc_id: myoxus_domain::ids::DocId,
    page: PageRequest,
  ) -> WorkspaceAutomationResult<DocumentReviewConnection> {
    let role = self
      .permission
      .get_effective_workspace_role(actor, workspace)
      .await
      .map_err(|_| runtime::unavailable())?;
    if !role.is_some_and(|role| role.can(WorkspaceAction::Read)) {
      return Err(WorkspaceAutomationServiceError::new(
        ERR_AUTOMATION_FORBIDDEN,
        "Document reviews unavailable",
      ));
    }
    if !self
      .permission
      .get_effective_doc_role(actor, workspace, doc_id)
      .await
      .map_err(|_| runtime::unavailable())?
      .can(DocAction::Read)
    {
      return Err(WorkspaceAutomationServiceError::new(
        ERR_AUTOMATION_FORBIDDEN,
        "Document reviews unavailable",
      ));
    }
    let exists = self
      .doc_service
      .get_doc_metadata(doc_id)
      .await
      .map_err(|_| runtime::unavailable())?
      .is_some_and(|doc| doc.workspace_id == Some(workspace));
    if !exists {
      return Err(WorkspaceAutomationServiceError::new(
        ERR_REVIEW_SOURCE_UNAVAILABLE,
        "Document review source unavailable",
      ));
    }
    let raw = self
      .repo
      .list_document_reviews_for_document(workspace, doc_id, page)
      .await?;
    let active_review = match raw.active_review {
      Some(run) => Some(self.review_view_with_access(actor, run, true).await?),
      None => None,
    };
    let mut items = Vec::with_capacity(raw.items.len());
    for run in raw.items {
      items.push(self.review_view_with_access(actor, run, true).await?);
    }
    Ok(DocumentReviewConnection {
      active_review,
      items,
      total_count: raw.total_count,
      has_more: raw.has_more,
    })
  }
  /// Workspace-scoped review discovery filtered by role perspective, lifecycle state,
  /// and optional title search. `AssignedToMe`/`RequestedByMe` are scoped strictly
  /// to `actor`; `All` requires `WorkspaceRole::Manager` or higher.
  #[instrument(skip_all, fields(%actor, %workspace))]
  pub async fn list_document_reviews(
    &self,
    actor: UserId,
    workspace: WorkspaceId,
    mut filter: DocumentReviewListFilter,
    page: PageRequest,
  ) -> WorkspaceAutomationResult<DocumentReviewConnection> {
    let role = self
      .permission
      .get_effective_workspace_role(actor, workspace)
      .await
      .map_err(|_| runtime::unavailable())?;
    if !role.is_some_and(|role| role.can(WorkspaceAction::Read)) {
      return Err(WorkspaceAutomationServiceError::new(
        ERR_AUTOMATION_FORBIDDEN,
        "Document reviews unavailable",
      ));
    }
    let effective_role = filter.role.unwrap_or(DocumentReviewListRole::AssignedToMe);
    if effective_role == DocumentReviewListRole::All
      && !role.is_some_and(|role| role >= myoxus_domain::entities::WorkspaceRole::Manager)
    {
      return Err(WorkspaceAutomationServiceError::new(
        ERR_AUTOMATION_FORBIDDEN,
        "Workspace manager role required to view all reviews",
      ));
    }
    if let Some(search) = filter.search.as_deref()
      && search.chars().count() > 256
    {
      return Err(WorkspaceAutomationServiceError::new(
        ERR_AUTOMATION_ACTION_INVALID,
        "Document review search exceeds maximum length of 256 characters",
      ));
    }
    filter.role = Some(effective_role);
    filter.title_search_scope = match role {
      Some(myoxus_domain::entities::WorkspaceRole::Owner | myoxus_domain::entities::WorkspaceRole::Admin) => {
        myoxus_domain::workspace_automation::DocumentReviewTitleSearchScope::WorkspaceAll
      }
      Some(myoxus_domain::entities::WorkspaceRole::External) | None => {
        myoxus_domain::workspace_automation::DocumentReviewTitleSearchScope::ExplicitGrantOnly
      }
      Some(_) => myoxus_domain::workspace_automation::DocumentReviewTitleSearchScope::WorkspaceUnlessDenied,
    };
    let raw = self.repo.list_document_reviews(workspace, actor, &filter, page).await?;
    let mut items = Vec::with_capacity(raw.items.len());
    for run in raw.items {
      items.push(self.review_view_with_access(actor, run, false).await?);
    }
    Ok(DocumentReviewConnection {
      active_review: None,
      items,
      total_count: raw.total_count,
      has_more: raw.has_more,
    })
  }
  #[instrument(skip_all)]
  pub async fn decide_document_review(
    &self,
    actor: UserId,
    mut input: DocumentReviewDecisionInput,
  ) -> WorkspaceAutomationResult<DocumentReviewView> {
    input.decision = input
      .decision
      .normalize()
      .map_err(|message| WorkspaceAutomationServiceError::new(ERR_AUTOMATION_ACTION_INVALID, message))?;
    let run = self.repo.get_run(input.run_id).await?.ok_or_else(invalid)?;
    let view = self.review_view(actor, run).await?;
    if let Some(receipt) = self.repo.document_review_decision(view.run.id).await? {
      if receipt.actor_id == actor
        && receipt.request_id == input.request_id
        && receipt.wait_id == input.wait_id
        && receipt.source_revision == input.expected_document_revision
        && receipt.expected_task_edit_revision == input.expected_task_edit_revision
        && receipt.expected_status_edit_revision == input.expected_status_edit_revision
        && serde_json::to_value(&receipt.decision).map_err(|_| invalid())?
          == serde_json::to_value(&input.decision).map_err(|_| invalid())?
      {
        return Ok(view);
      }
      return Err(WorkspaceAutomationServiceError::new(
        ERR_AUTOMATION_IDEMPOTENCY_CONFLICT,
        "Review decision input changed",
      ));
    }
    if !view.can_approve
      || view.wait_id != input.wait_id
      || input.expected_document_revision != view.accepted.source_revision
    {
      return Err(invalid());
    }
    self
      .editing
      .decide_document_review(
        actor,
        input,
        view.accepted.destination_database_id,
        view.review_task_id,
        view.accepted.create_handover_task,
      )
      .await
      .map_err(review_database_error)?;
    self
      .get_document_review(actor, view.run.id)
      .await?
      .ok_or_else(runtime::unavailable)
  }
  #[instrument(skip_all)]
  pub async fn deliver_workflow_signal(&self, signal: WorkflowSignalEnvelope) -> WorkspaceAutomationResult<()> {
    self.repo.validate_workflow_signal(&signal).await?;
    self
      .runtime
      .as_ref()
      .ok_or_else(runtime::unavailable)?
      .signal(signal)
      .await?;
    Ok(())
  }
  pub(crate) async fn authorize_document_review_retry(
    &self,
    actor: UserId,
    run: &WorkspaceAutomationRun,
  ) -> WorkspaceAutomationResult<()> {
    let view = self.review_view(actor, run.clone()).await?;
    if !view.can_retry {
      return Err(WorkspaceAutomationServiceError::new(
        ERR_AUTOMATION_RUN_NOT_RETRYABLE,
        "Review requires a fresh explicit request",
      ));
    }
    Ok(())
  }
  async fn review_view(
    &self,
    actor: UserId,
    run: WorkspaceAutomationRun,
  ) -> WorkspaceAutomationResult<DocumentReviewView> {
    self.review_view_with_access(actor, run, false).await
  }
  async fn review_view_with_access(
    &self,
    actor: UserId,
    run: WorkspaceAutomationRun,
    allow_doc_reader: bool,
  ) -> WorkspaceAutomationResult<DocumentReviewView> {
    let accepted = run
      .accepted
      .as_ref()
      .and_then(|run| run.document_review.as_ref())
      .ok_or_else(runtime::unavailable)?;
    let plan = &accepted.plan;
    let role = self
      .permission
      .get_effective_workspace_role(actor, run.workspace_id)
      .await
      .map_err(|_| runtime::unavailable())?;
    if !role.is_some_and(|role| role.can(WorkspaceAction::Read)) {
      return Err(WorkspaceAutomationServiceError::new(
        ERR_AUTOMATION_FORBIDDEN,
        "Review unavailable",
      ));
    }
    let reviewer = actor == plan.reviewer_id;
    let manager = role.is_some_and(|role| role >= myoxus_domain::entities::WorkspaceRole::Manager);
    if !allow_doc_reader && actor != plan.actor_id && !reviewer && !manager {
      return Err(WorkspaceAutomationServiceError::new(
        ERR_AUTOMATION_FORBIDDEN,
        "Review unavailable",
      ));
    }
    let native = self.context_actions()?.ok_or_else(runtime::unavailable)?;
    let record = self
      .database_schema_repo
      .get_database(plan.destination_database_id)
      .await?;
    let task = self.database_row_repo.get_row(accepted.review_task_id).await?;
    let followup = self.database_row_repo.get_row(accepted.follow_up_task_id).await?;
    let ready = record.as_ref().is_some_and(|record| {
      record.database.workspace_id == run.workspace_id
        && record.database.deleted_at.is_none()
        && record
          .managed_schema
          .as_ref()
          .is_some_and(|managed| managed.readiness == DatabaseManagedSchemaReadiness::Ready)
    });
    let task = task.filter(|task| {
      ready
        && task.row.database_id == plan.destination_database_id
        && task.row.row_kind == DatabaseRowKind::Task
        && task.row.deleted_at.is_none()
    });
    let status_field = record.as_ref().and_then(|record| {
      record
        .field_roles
        .iter()
        .find(|role| role.role_key == "task.status")
        .map(|role| role.field_id)
    });
    let assignees = record.as_ref().and_then(|record| {
      record
        .field_roles
        .iter()
        .find(|role| role.role_key == "task.assignees")
        .map(|role| role.field_id)
    });
    let incomplete = task.as_ref().is_some_and(|task| {
      let status = task.cells.iter().find(|cell| Some(cell.field_id) == status_field);
      let config = record
        .as_ref()
        .and_then(|record| record.fields.iter().find(|field| Some(field.id) == status_field));
      match (status.map(|cell| &cell.value), config.map(|field| &field.config)) {
        (Some(DatabaseCellValueData::Status(id)), Some(DatabaseFieldConfig::Status(config))) => {
          config.options.iter().any(|option| {
            option.id == *id
              && !matches!(
                option.group,
                DatabaseStatusGroup::Complete | DatabaseStatusGroup::Archived
              )
          })
        }
        (None, Some(DatabaseFieldConfig::Status(_))) => true,
        _ => false,
      }
    });
    let assigned = task
      .as_ref()
      .and_then(|task| task.cells.iter().find(|cell| Some(cell.field_id) == assignees))
      .is_some_and(|cell| matches!(&cell.value,DatabaseCellValueData::Users(ids) if ids==&vec![plan.reviewer_id]));
    let doc = self
      .doc_service
      .get_doc_metadata(plan.source_document_id)
      .await
      .map_err(|_| runtime::unavailable())?;
    let document_title = doc.as_ref().map(|d| d.title.clone());
    let source_available = doc.is_some_and(|doc| {
      doc.workspace_id == Some(run.workspace_id)
        && doc.deleted_at.is_none()
        && !doc.blocked
        && doc.external_id == plan.source_external_id
    }) && self
      .permission
      .get_effective_doc_role(actor, run.workspace_id, plan.source_document_id)
      .await
      .map_err(|_| runtime::unavailable())?
      .can(DocAction::Read);
    let current_source_revision = if source_available {
      Some(
        crate::doc::canonical_yjs_revision(
          &self
            .doc_service
            .load_full_doc_consistent(run.workspace_id, plan.source_document_id)
            .await
            .map_err(|_| runtime::unavailable())?,
        )
        .map_err(|_| runtime::unavailable())?,
      )
    } else {
      None
    };
    let task_acknowledged = self
      .repo
      .get_effect(run.id, "action:0", "apply")
      .await?
      .is_some_and(|effect| effect.result_json.is_some());
    let decision = self.repo.document_review_decision(run.id).await?;
    let can_decide = reviewer
      && assigned
      && incomplete
      && source_available
      && current_source_revision.as_deref() == Some(plan.source_revision.as_str())
      && role.is_some_and(|role| role.can(WorkspaceAction::CreateDoc))
      && plan.deadline_at > Utc::now()
      && decision.is_none()
      && run.error_code.as_deref() != Some(ERR_AUTOMATION_RUN_NOT_RETRYABLE)
      && matches!(
        run.status,
        WorkspaceAutomationRunStatus::Queued | WorkspaceAutomationRunStatus::Running
      );
    let source_changed_since_start =
      source_available && current_source_revision.as_deref() != Some(plan.source_revision.as_str());
    let artifacts = run.review_artifacts.clone().unwrap_or_default();
    let reason_code = if !source_available {
      Some("DOCUMENT_REVIEW_SOURCE_UNAVAILABLE".into())
    } else if !ready || (task_acknowledged && task.is_none()) {
      Some("DOCUMENT_REVIEW_TASK_UNAVAILABLE".into())
    } else if task_acknowledged && decision.is_none() && !assigned {
      Some("DOCUMENT_REVIEW_TASK_REASSIGNED".into())
    } else if task_acknowledged && decision.is_none() && !incomplete {
      Some("DOCUMENT_REVIEW_TASK_COMPLETED_OUTSIDE_DECISION".into())
    } else if decision.is_none() && plan.deadline_at <= Utc::now() {
      Some("DOCUMENT_REVIEW_EXPIRED".into())
    } else if source_changed_since_start {
      Some("DOCUMENT_REVIEW_SOURCE_CHANGED".into())
    } else {
      artifacts.invalid_reason.clone().or_else(|| run.error_code.clone())
    };
    let review_state = derive_review_lifecycle_state(
      &run,
      decision.as_ref().map(|receipt| &receipt.decision),
      &artifacts,
      reason_code.as_deref(),
      plan.deadline_at,
    );
    Ok(DocumentReviewView {
      wait_id: accepted.wait_id.clone(),
      expected_task_edit_revision: task.as_ref().map(|task| task.row.edit_revision),
      expected_status_edit_revision: task.as_ref().map(|task| {
        task
          .cell_revisions
          .iter()
          .find(|cell| Some(cell.field_id) == status_field)
          .map_or(0, |cell| cell.edit_revision)
      }),
      source_available,
      current_source_revision: current_source_revision.clone(),
      can_retry: self.limits.enabled
        && workflows::confirmed_run_retryable(&run)
        && source_available
        && current_source_revision.as_deref() == Some(plan.source_revision.as_str())
        && (decision.is_some() || ((!task_acknowledged || (assigned && incomplete)) && plan.deadline_at > Utc::now()))
        && (actor == plan.actor_id || manager),
      accepted_descriptor: native.packages.document_review_descriptor(&plan.package),
      accepted: plan.clone(),
      review_task_id: accepted.review_task_id,
      follow_up_task_id: accepted.follow_up_task_id,
      review_task_available: task.is_some(),
      follow_up_task_available: followup.is_some_and(|task| {
        ready
          && task.row.database_id == plan.destination_database_id
          && task.row.row_kind == DatabaseRowKind::Task
          && task.row.deleted_at.is_none()
      }),
      decision: decision.as_ref().map(|receipt| receipt.decision.clone()),
      can_approve: can_decide,
      can_request_changes: can_decide,
      can_stop: (actor == plan.actor_id || manager)
        && matches!(
          run.status,
          WorkspaceAutomationRunStatus::Queued | WorkspaceAutomationRunStatus::Running
        ),
      reason_code,
      document_title: document_title.filter(|_| source_available),
      review_state,
      review_snapshot_history_id: artifacts.review_snapshot_history_id,
      approved_version_id: artifacts.approved_version_id,
      approved_version_history_id: artifacts.approved_version_history_id,
      approved_version_label: artifacts.approved_version_label,
      automation_outcomes: artifacts.automation_outcomes,
      source_changed_since_start,
      decided_at: decision.as_ref().map(|receipt| receipt.accepted_at),
      run,
    })
  }
}
fn review_database_error(error: crate::database::DatabaseServiceError) -> WorkspaceAutomationServiceError {
  if error.is_retryable_storage_failure() {
    runtime::unavailable()
  } else {
    match error.code {
      ERR_REVIEW_REVIEWER_NO_DOC_ACCESS
      | ERR_REVIEW_REVIEWER_CANNOT_DECIDE
      | ERR_REVIEW_DEADLINE_NOT_FUTURE
      | ERR_REVIEW_SOURCE_UNAVAILABLE
      | ERR_REVIEW_TITLE_REQUIRED => WorkspaceAutomationServiceError::new(error.code, error.message),
      code if code == crate::database::ERR_FORBIDDEN => {
        WorkspaceAutomationServiceError::new(ERR_AUTOMATION_FORBIDDEN, error.message)
      }
      _ => {
        WorkspaceAutomationServiceError::new(ERR_AUTOMATION_RUN_NOT_RETRYABLE, "Review native admission unavailable")
      }
    }
  }
}

pub fn review_wait(definition: &AcceptedAutomationDefinition) -> WorkspaceAutomationResult<(&str, &str)> {
  let source = &definition.workflow.as_ref().ok_or_else(invalid)?.source.source;
  let mut waits = super::workflows::native_workflow_nodes(source)
    .into_iter()
    .filter_map(|node| match &node.action {
      AssistantWorkflowAction::AwaitSignal { wait_id, .. } => Some((wait_id.as_str(), node.id.as_str())),
      _ => None,
    });
  let wait = waits.next().ok_or_else(invalid)?;
  if waits.next().is_some() {
    return Err(invalid());
  }
  Ok(wait)
}
pub fn compile_review_definition(
  plan: &PreparedDocumentReview,
  policy: AutomationExecutionPolicy,
) -> WorkspaceAutomationResult<AcceptedAutomationDefinition> {
  let source = &plan.workflow;
  if source.binding_version != 1
    || source.source.format_version != 1
    || source.identity.id != source.source.id
    || source.identity.version != source.source.version
    || hex::encode(Sha256::digest(&source.source_bytes)) != source.identity.digest
  {
    return Err(invalid());
  }
  let nodes = super::workflows::native_workflow_nodes(&source.source);
  if nodes.len() > 64 || nodes.is_empty() {
    return Err(invalid());
  }
  let mut ids = std::collections::BTreeSet::new();
  let mut tasks = std::collections::BTreeSet::new();
  let mut waits = 0;
  let mut branches = 0;
  for node in &nodes {
    if node.id.is_empty() || !ids.insert(&node.id) {
      return Err(invalid());
    }
    match &node.action {
      AssistantWorkflowAction::CreateTaskFromDocument { component } => {
        if !tasks.insert(component)
          || !plan.components.iter().any(|native| {
            native.id == *component && matches!(&native.action, AssistantNativeAction::CreateTaskFromDocument { .. })
          })
        {
          return Err(invalid());
        }
      }
      AssistantWorkflowAction::AwaitSignal { wait_id, deadline } => {
        waits += 1;
        if wait_id.is_empty()
          || !matches!(deadline,AssistantValueBinding::Input{input} if matches!(plan.answers.get(input),Some(AssistantValue::DateTime(value)) if value.start==plan.deadline_at && value.end.is_none() && !value.all_day))
        {
          return Err(invalid());
        }
      }
      AssistantWorkflowAction::Branch { outcome, cases } => {
        branches += 1;
        if cases.len() != 2
          || !cases.contains_key("approve")
          || !cases.contains_key("requestChanges")
          || !matches!(outcome,AssistantValueBinding::Result{component,value:AssistantResultValue::Outcome} if nodes.iter().any(|wait|wait.id==*component && matches!(&wait.action,AssistantWorkflowAction::AwaitSignal{..})))
        {
          return Err(invalid());
        }
      }
      _ => return Err(invalid()),
    }
  }
  if waits != 1
    || branches != 1
    || tasks.len() != 3
    || super::workflows::maximum_workflow_effects(&source.source.nodes) > policy.max_actions_per_run as usize
    || source.source.capability_versions.len() != 3
    || [
      AssistantWorkflowCapability::CreateTaskFromDocument,
      AssistantWorkflowCapability::AwaitSignal,
      AssistantWorkflowCapability::Branch,
    ]
    .iter()
    .any(|capability| source.source.capability_versions.get(capability) != Some(&1))
  {
    return Err(invalid());
  }
  // This consumer admits one review Task, its wait and the two exclusive
  // follow-up choices. Generic workflow validation remains business-neutral.
  let top = &source.source.nodes;
  if top.len() != 3
    || !matches!(&top[0].action, AssistantWorkflowAction::CreateTaskFromDocument { .. })
    || !matches!(&top[1].action, AssistantWorkflowAction::AwaitSignal { .. })
    || !matches!(&top[2].action,AssistantWorkflowAction::Branch{cases,..} if cases.values().all(|nodes|nodes.len()==1 && matches!(&nodes[0].action,AssistantWorkflowAction::CreateTaskFromDocument{..})))
  {
    return Err(invalid());
  }
  let primary = plan
    .components
    .iter()
    .filter_map(|component| match &component.action {
      AssistantNativeAction::RequestDocumentReview { inputs } => Some(inputs),
      _ => None,
    })
    .collect::<Vec<_>>();
  if primary.len() != 1 {
    return Err(invalid());
  }
  let source_binding = primary[0]
    .get(&AssistantInputTarget::SourceDocument)
    .ok_or_else(invalid)?;
  let reviewer_binding = primary[0].get(&AssistantInputTarget::Reviewer).ok_or_else(invalid)?;
  let deadline_binding = primary[0].get(&AssistantInputTarget::Deadline).ok_or_else(invalid)?;
  let same = |left: &AssistantValueBinding, right: &AssistantValueBinding| {
    serde_json::to_value(left).ok() == serde_json::to_value(right).ok()
  };
  for node in &nodes {
    let AssistantWorkflowAction::CreateTaskFromDocument { component } = &node.action else {
      continue;
    };
    let native = plan
      .components
      .iter()
      .find(|native| native.id == *component)
      .ok_or_else(invalid)?;
    let AssistantNativeAction::CreateTaskFromDocument { inputs } = &native.action else {
      return Err(invalid());
    };
    if !inputs
      .get(&AssistantInputTarget::SourceDocument)
      .is_some_and(|binding| same(binding, source_binding))
    {
      return Err(invalid());
    }
    let branch = if node.id == top[0].id {
      None
    } else {
      match &top[2].action {
        AssistantWorkflowAction::Branch { cases, .. } => cases
          .iter()
          .find(|(_, nodes)| nodes[0].id == node.id)
          .map(|(key, _)| key.as_str()),
        _ => None,
      }
    };
    match branch {
      None
        if inputs
          .get(&AssistantInputTarget::Assignees)
          .is_some_and(|binding| same(binding, reviewer_binding))
          && inputs
            .get(&AssistantInputTarget::Due)
            .is_some_and(|binding| same(binding, deadline_binding)) => {}
      Some("approve")
        if matches!(
          inputs.get(&AssistantInputTarget::Assignees),
          Some(AssistantValueBinding::Context {
            value: AssistantContextValue::Requester
          })
        ) => {}
      Some("requestChanges")
        if matches!(
          inputs.get(&AssistantInputTarget::Assignees),
          Some(AssistantValueBinding::Context {
            value: AssistantContextValue::Requester
          })
        ) && matches!(inputs.get(&AssistantInputTarget::Description),Some(AssistantValueBinding::Result{component,value:AssistantResultValue::Reason}) if component==&top[1].id) =>
        {}
      _ => return Err(invalid()),
    }
  }
  let mut definition = AcceptedAutomationDefinition {
    format_version: 1,
    runtime_schema_version: 1,
    policy,
    hash: String::new(),
    capability_versions: [
      ("createTaskFromDocument".into(), 1),
      ("awaitSignal".into(), 1),
      ("branch".into(), 1),
    ]
    .into(),
    actions: Vec::new(),
    workflow: Some(AcceptedNativeWorkflow {
      source: source.clone(),
      components: plan.components.clone(),
      stages: Vec::new(),
      wait_counts: Default::default(),
    }),
  };
  definition.hash = runtime::definition_hash(&definition)?;
  Ok(definition)
}

/// Resolve only a real native Task-effect node and its source-authored branch.
/// Both callbacks and transaction fences consume this same closed projection.
pub fn review_effect_component(
  definition: &AcceptedAutomationDefinition,
  node_key: &str,
) -> WorkspaceAutomationResult<(String, Option<String>)> {
  let workflow = definition.workflow.as_ref().ok_or_else(invalid)?;
  let index = node_key
    .strip_prefix("action:")
    .and_then(|id| id.parse::<usize>().ok())
    .filter(|id| node_key == format!("action:{id}"))
    .ok_or_else(invalid)?;
  let node = super::workflows::native_workflow_nodes(&workflow.source.source)
    .get(index)
    .copied()
    .ok_or_else(invalid)?;
  let AssistantWorkflowAction::CreateTaskFromDocument { component } = &node.action else {
    return Err(invalid());
  };
  fn branch(nodes: &[AssistantWorkflowNode], id: &str, current: Option<&str>) -> Option<String> {
    for node in nodes {
      if node.id == id {
        return current.map(str::to_owned);
      }
      if let AssistantWorkflowAction::Branch { cases, .. } = &node.action {
        for (key, nodes) in cases {
          if let Some(value) = branch(nodes, id, Some(key)) {
            return Some(value);
          }
        }
      }
    }
    None
  }
  Ok((component.clone(), branch(&workflow.source.source.nodes, &node.id, None)))
}

fn localized_follow_up_title(locale: &str, branch: &str, doc_title: &str) -> String {
  let clean_title = doc_title.trim();
  match (branch, locale) {
    ("requestChanges", "de") => format!("Dokument überarbeiten: {clean_title}"),
    ("requestChanges", "fr") => format!("Réviser le document : {clean_title}"),
    ("requestChanges", "es") => format!("Revisar el documento: {clean_title}"),
    ("requestChanges", _) => format!("Revise document: {clean_title}"),
    ("approve", "de") => format!("Nach Freigabe fortfahren: {clean_title}"),
    ("approve", "fr") => format!("Poursuivre après approbation : {clean_title}"),
    ("approve", "es") => format!("Continuar tras aprobación: {clean_title}"),
    ("approve", _) => format!("Continue after approval: {clean_title}"),
    _ => clean_title.to_owned(),
  }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReviewTransitionPhase {
  Start,
  Approve,
  RequestChanges,
}

async fn live_review_source_matches_plan(
  doc_service: &DocService,
  workspace_id: WorkspaceId,
  doc_id: myoxus_domain::ids::DocId,
  expected_external_id: &str,
  expected_source_revision: &str,
) -> WorkspaceAutomationResult<bool> {
  let meta = doc_service
    .get_doc_metadata(doc_id)
    .await
    .map_err(|_| runtime::unavailable())?;
  let available = meta.is_some_and(|doc| {
    doc.workspace_id == Some(workspace_id)
      && doc.deleted_at.is_none()
      && !doc.blocked
      && !doc.is_workspace_root
      && doc.external_id == expected_external_id
  });
  if !available {
    return Ok(false);
  }
  let payload = match doc_service.load_full_doc_consistent(workspace_id, doc_id).await {
    Ok(payload) => payload,
    Err(crate::auth::AuthError::NotFound(_)) => return Ok(false),
    Err(_) => return Err(runtime::unavailable()),
  };
  let live_revision = crate::doc::canonical_yjs_revision(&payload).map_err(|_| runtime::unavailable())?;
  Ok(live_revision == expected_source_revision)
}

#[allow(clippy::too_many_arguments)]
async fn capture_review_start_snapshot(
  repo: &Arc<dyn WorkspaceAutomationRepository>,
  doc_service: &DocService,
  automations: &DocumentReviewAutomationCollaborators,
  run_id: Uuid,
  workspace_id: WorkspaceId,
  doc_id: myoxus_domain::ids::DocId,
  expected_external_id: &str,
  expected_source_revision: &str,
  actor_id: UserId,
  existing_snapshot_id: Option<i64>,
) -> WorkspaceAutomationResult<Option<i64>> {
  if existing_snapshot_id.is_some() {
    return Ok(existing_snapshot_id);
  }
  // Never capture post-edit, trashed, blocked, or retargeted document content
  // as the review-start baseline; terminal source unavailability falls through
  // to `create_task_from_source_with_effect` so the run fails cleanly as Stale.
  if !live_review_source_matches_plan(
    doc_service,
    workspace_id,
    doc_id,
    expected_external_id,
    expected_source_revision,
  )
  .await?
  {
    return Ok(None);
  }
  let request_key = Uuid::new_v5(&run_id, b"review-start-snapshot");
  let saved = automations
    .version_create
    .save_current(crate::document_version::DocumentHistorySaveRequest {
      doc_id,
      workspace_id,
      actor_id,
      request_key,
      name: None,
      description: None,
    })
    .await
    .map_err(|err| {
      WorkspaceAutomationServiceError::new(
        ERR_AUTOMATION_RUN_FAILED,
        format!("review-start snapshot capture failed: {err}"),
      )
    })?;
  repo
    .record_document_review_artifacts(
      run_id,
      &DocumentReviewArtifactsPatch {
        review_snapshot_history_id: Some(saved.history_id),
        ..Default::default()
      },
    )
    .await?;
  Ok(Some(saved.history_id))
}

async fn actor_can_mutate_document_metadata(
  permission: &PermissionService,
  actor_id: UserId,
  workspace_id: WorkspaceId,
  doc_id: myoxus_domain::ids::DocId,
) -> WorkspaceAutomationResult<bool> {
  let ws_role = permission
    .get_effective_workspace_role(actor_id, workspace_id)
    .await
    .map_err(|_| runtime::unavailable())?;
  if ws_role.is_none() {
    return Ok(false);
  }
  let doc_role = permission
    .get_effective_doc_role(actor_id, workspace_id, doc_id)
    .await
    .map_err(|_| runtime::unavailable())?;
  Ok(doc_role.can(DocAction::Update) && doc_role.can(DocAction::PropertiesUpdate))
}

async fn resolve_actor_transition_roles(
  permission: &PermissionService,
  actor_id: UserId,
  workspace_id: WorkspaceId,
  doc_id: myoxus_domain::ids::DocId,
) -> WorkspaceAutomationResult<Vec<String>> {
  let mut roles = Vec::new();
  if let Some(ws_role) = permission
    .get_effective_workspace_role(actor_id, workspace_id)
    .await
    .map_err(|_| runtime::unavailable())?
  {
    let canonical = format!("{ws_role:?}");
    let lower = canonical.to_ascii_lowercase();
    roles.push(canonical);
    if !roles.contains(&lower) {
      roles.push(lower);
    }
  }
  let doc_role = permission
    .get_effective_doc_role(actor_id, workspace_id, doc_id)
    .await
    .map_err(|_| runtime::unavailable())?;
  if doc_role != myoxus_domain::entities::DocRole::None {
    let canonical = format!("{doc_role:?}");
    let lower = canonical.to_ascii_lowercase();
    if !roles.contains(&canonical) {
      roles.push(canonical);
    }
    if !roles.contains(&lower) {
      roles.push(lower);
    }
  }
  Ok(roles)
}

#[allow(clippy::too_many_arguments)]
async fn attempt_review_status_transition(
  automations: &DocumentReviewAutomationCollaborators,
  permission: &PermissionService,
  workspace_id: WorkspaceId,
  doc_id: myoxus_domain::ids::DocId,
  actor_id: UserId,
  phase: ReviewTransitionPhase,
  request_version: bool,
  version_idempotency: Option<(Uuid, Vec<u8>)>,
) -> WorkspaceAutomationResult<(
  DocumentReviewStatusTransitionOutcome,
  Option<String>,
  Option<myoxus_domain::entities::DocumentVersion>,
)> {
  let policy = automations
    .metadata_policy
    .load_policy(doc_id, workspace_id)
    .await
    .map_err(|err| {
      WorkspaceAutomationServiceError::new(
        ERR_AUTOMATION_RUN_FAILED,
        format!("document review status policy lookup failed: {err}"),
      )
    })?;
  let Some(schema) = policy.active_status_schema.as_ref() else {
    return Ok((DocumentReviewStatusTransitionOutcome::SchemaNotApplicable, None, None));
  };
  let target_keys: &[&str] = match (schema.key.as_str(), phase) {
    ("review", ReviewTransitionPhase::Start) => &["in_review"],
    ("review", ReviewTransitionPhase::Approve) => &["approved"],
    ("review", ReviewTransitionPhase::RequestChanges) => &["in_revision"],
    ("controlled", ReviewTransitionPhase::Start) => &["technical_review", "approval_pending"],
    ("controlled", ReviewTransitionPhase::Approve) => &["released"],
    ("controlled", ReviewTransitionPhase::RequestChanges) => &["under_revision"],
    _ => {
      return Ok((DocumentReviewStatusTransitionOutcome::SchemaNotApplicable, None, None));
    }
  };
  let Some(current_status_id) = automations
    .metadata_policy
    .persisted_status_id(doc_id)
    .await
    .map_err(|err| {
      WorkspaceAutomationServiceError::new(
        ERR_AUTOMATION_RUN_FAILED,
        format!("document review persisted status lookup failed: {err}"),
      )
    })?
  else {
    return Ok((DocumentReviewStatusTransitionOutcome::EdgeUnavailable, None, None));
  };
  if let Some(current_status) = policy.status_values.iter().find(|v| v.id == current_status_id)
    && target_keys.contains(&current_status.key.as_str())
  {
    return Ok((
      DocumentReviewStatusTransitionOutcome::AlreadyInTarget,
      Some(current_status.key.clone()),
      None,
    ));
  }
  let transitions = automations
    .metadata_policy
    .list_status_transitions(&schema.key)
    .await
    .map_err(|err| {
      WorkspaceAutomationServiceError::new(
        ERR_AUTOMATION_RUN_FAILED,
        format!("document review status transitions lookup failed: {err}"),
      )
    })?;
  let selected_target = target_keys.iter().find_map(|key| {
    let target = policy.status_values.iter().find(|v| v.key == *key)?;
    transitions
      .iter()
      .any(|edge| edge.from_status_id == current_status_id && edge.to_status_id == target.id)
      .then_some(target)
  });
  let Some(target) = selected_target else {
    return Ok((DocumentReviewStatusTransitionOutcome::EdgeUnavailable, None, None));
  };
  // Enforce live document metadata/update authority before mutating status or
  // creating transition versions (matching GraphQL/MCP transition ACL).
  if !actor_can_mutate_document_metadata(permission, actor_id, workspace_id, doc_id).await? {
    return Ok((
      DocumentReviewStatusTransitionOutcome::ValidationBlocked,
      Some(target.key.clone()),
      None,
    ));
  }
  let actor_roles = resolve_actor_transition_roles(permission, actor_id, workspace_id, doc_id).await?;
  let version_event =
    matches!(phase, ReviewTransitionPhase::Approve).then_some(myoxus_domain::entities::DocumentVersionEvent::Publish);
  match automations
    .status_transition
    .transition_with_outcome_idempotent(
      crate::document_metadata_policy::DocumentStatusTransitionRequest {
        doc_id,
        workspace_id,
        from_status_id: current_status_id,
        to_status_id: target.id,
        actor_id: Some(actor_id),
        actor_roles,
        create_version: request_version,
        audit_actor: Some(AuditActor::user(actor_id, None)),
      },
      version_idempotency,
      version_event,
    )
    .await
  {
    Ok(outcome) if outcome.validation.valid() => Ok((
      DocumentReviewStatusTransitionOutcome::Transitioned,
      Some(target.key.clone()),
      outcome.created_version,
    )),
    Ok(_) => Ok((
      DocumentReviewStatusTransitionOutcome::ValidationBlocked,
      Some(target.key.clone()),
      None,
    )),
    Err(crate::document_metadata_policy::DocumentMetadataPolicyServiceError::TransitionBlocked) => Ok((
      DocumentReviewStatusTransitionOutcome::EdgeUnavailable,
      Some(target.key.clone()),
      None,
    )),
    Err(err) => Err(WorkspaceAutomationServiceError::new(
      ERR_AUTOMATION_RUN_FAILED,
      format!("document review status transition failed: {err}"),
    )),
  }
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn execute_review_task(
  repo: &Arc<dyn WorkspaceAutomationRepository>,
  editing: &crate::database::DatabaseEditingService,
  schema: &Arc<dyn DatabaseDefinitionRepository>,
  doc_service: &DocService,
  permission: &PermissionService,
  audit: &AuditRecorder,
  review_automations: Option<&DocumentReviewAutomationCollaborators>,
  invocation: runtime::AutomationEffectInvocation,
  run: &WorkspaceAutomationRun,
) -> WorkspaceAutomationResult<runtime::AutomationEffectResult> {
  let accepted = run.accepted.as_ref().ok_or_else(runtime::unavailable)?;
  let review = accepted.document_review.as_ref().ok_or_else(runtime::unavailable)?;
  let (component, branch) = review_effect_component(&accepted.definition, &invocation.node_key)?;
  let decision = repo.document_review_decision(run.id).await?;
  if let Some(branch) = branch.as_deref() {
    let receipt = decision.as_ref().ok_or_else(invalid)?;
    let outcome = match receipt.decision {
      DocumentReviewDecision::Approve { .. } => "approve",
      DocumentReviewDecision::RequestChanges { .. } => "requestChanges",
    };
    let signal = invocation.signal.as_ref().ok_or_else(invalid)?;
    if branch != outcome
      || signal.event_id != receipt.event_id
      || signal.key.run_id != run.id
      || signal.key.wait_id != review.wait_id
    {
      return Err(invalid());
    }
  }
  let skip_handover = branch.as_deref() == Some("approve") && !review.plan.create_handover_task;
  if let Some(effect) = repo
    .get_effect(run.id, &invocation.node_key, &invocation.effect_key)
    .await?
  {
    if effect.input_fingerprint != invocation.input_fingerprint {
      return Err(invalid());
    }
    if let Some(result) = effect.result_json {
      if skip_handover && result.get("skipped").and_then(serde_json::Value::as_bool) == Some(true) {
        return Ok(runtime::AutomationEffectResult {
          action_id: effect.action_id,
          result,
        });
      }
      let row = editing
        .task_capture_receipt(review.plan.actor_id, run.workspace_id, effect.action_id)
        .await
        .map_err(review_database_error)?
        .ok_or_else(invalid)?;
      if row.record.is_none() || row.target_trashed {
        return Err(invalid());
      }
      return Ok(runtime::AutomationEffectResult {
        action_id: effect.action_id,
        result,
      });
    }
  }

  // Validate destination readiness and acquire the fenced effect reservation
  // BEFORE executing any Stage-2 document mutations so stale workers, stopped/
  // expired/invalidated runs, or deleted destinations can never mutate status
  // or capture versions.
  let definition = if skip_handover {
    None
  } else {
    Some(
      schema
        .get_database(review.plan.destination_database_id)
        .await?
        .filter(|record| {
          record.database.workspace_id == run.workspace_id
            && record.database.deleted_at.is_none()
            && record
              .managed_schema
              .as_ref()
              .is_some_and(|managed| managed.readiness == DatabaseManagedSchemaReadiness::Ready)
        })
        .ok_or_else(invalid)?,
    )
  };
  let effect = repo
    .reserve_effect(
      run.id,
      &invocation.node_key,
      &invocation.effect_key,
      &invocation.input_fingerprint,
      invocation.claim,
      None,
    )
    .await?;

  // Stage-2 review automations execute idempotently after `reserve_effect`
  // fencing and before committing the Glirulus effect receipt so transient
  // failures retry safely without duplicating versions, transitions, or tasks.
  let mut artifacts = run.review_artifacts.clone().unwrap_or_default();
  let mut outcomes = artifacts.automation_outcomes.clone().unwrap_or_default();
  match branch.as_deref() {
    None => {
      if let Some(automations) = review_automations {
        // Verify live source availability and revision still match the accepted
        // plan before capturing a start snapshot or moving the document to
        // `in_review`. Unavailable/trashed/blocked/edited sources skip Stage-2
        // mutations and let `create_task_from_source_with_effect` fail cleanly as Stale.
        if live_review_source_matches_plan(
          doc_service,
          run.workspace_id,
          review.plan.source_document_id,
          &review.plan.source_external_id,
          &review.plan.source_revision,
        )
        .await?
        {
          let captured = capture_review_start_snapshot(
            repo,
            doc_service,
            automations,
            run.id,
            run.workspace_id,
            review.plan.source_document_id,
            &review.plan.source_external_id,
            &review.plan.source_revision,
            review.plan.actor_id,
            artifacts.review_snapshot_history_id,
          )
          .await?;
          artifacts.review_snapshot_history_id = captured;
          if review.plan.auto_transition_status && outcomes.start_status_outcome.is_none() {
            let (outcome, target_key, _) = attempt_review_status_transition(
              automations,
              permission,
              run.workspace_id,
              review.plan.source_document_id,
              review.plan.actor_id,
              ReviewTransitionPhase::Start,
              false,
              None,
            )
            .await?;
            outcomes.start_status_outcome = Some(outcome);
            outcomes.start_status_key = target_key;
            repo
              .record_document_review_artifacts(
                run.id,
                &DocumentReviewArtifactsPatch {
                  automation_outcomes: Some(outcomes.clone()),
                  ..Default::default()
                },
              )
              .await?;
          }
        }
      }
    }
    Some("approve") => {
      if let Some(automations) = review_automations {
        let approval_ver_key = Uuid::new_v5(&run.id, b"review-approved-version");
        let approval_ver_fp =
          Sha256::digest(format!("document_review:{}:approved_version", run.id).as_bytes()).to_vec();
        let reviewer_can_mutate = actor_can_mutate_document_metadata(
          permission,
          review.plan.reviewer_id,
          run.workspace_id,
          review.plan.source_document_id,
        )
        .await?;

        if review.plan.auto_transition_status && outcomes.decision_status_outcome.is_none() {
          let (mut outcome, target_key, mut created_version) = attempt_review_status_transition(
            automations,
            permission,
            run.workspace_id,
            review.plan.source_document_id,
            review.plan.reviewer_id,
            ReviewTransitionPhase::Approve,
            review.plan.auto_version_on_approval && artifacts.approved_version_id.is_none(),
            Some((approval_ver_key, approval_ver_fp.clone())),
          )
          .await?;
          // Recover a transition-created version if a prior attempt committed
          // the transition & version before crashing prior to recording artifacts.
          if outcome == DocumentReviewStatusTransitionOutcome::AlreadyInTarget
            && created_version.is_none()
            && artifacts.approved_version_id.is_none()
            && let Some(recovered) = automations
              .version_create
              .find_idempotent(
                review.plan.reviewer_id,
                run.workspace_id,
                review.plan.source_document_id,
                approval_ver_key,
              )
              .await
              .map_err(|err| {
                WorkspaceAutomationServiceError::new(
                  ERR_AUTOMATION_RUN_FAILED,
                  format!("document review approval version lookup failed: {err}"),
                )
              })?
          {
            outcome = DocumentReviewStatusTransitionOutcome::Transitioned;
            created_version = Some(recovered);
          }
          outcomes.decision_status_outcome = Some(outcome);
          outcomes.decision_status_key = target_key;
          let mut patch = DocumentReviewArtifactsPatch {
            automation_outcomes: Some(outcomes.clone()),
            ..Default::default()
          };
          if let Some(version) = created_version {
            if review.plan.auto_version_on_approval && reviewer_can_mutate {
              automations.version_repo.pin(version.id).await?;
              outcomes.approval_version_outcome = Some("created_and_pinned".to_string());
            } else {
              outcomes.approval_version_outcome = Some("created_by_transition".to_string());
            }
            artifacts.approved_version_id = Some(version.id);
            artifacts.approved_version_history_id = Some(version.doc_history_id);
            artifacts.approved_version_label = Some(version.label.clone());
            patch.approved_version_id = Some(version.id);
            patch.approved_version_history_id = Some(version.doc_history_id);
            patch.approved_version_label = Some(version.label);
            patch.automation_outcomes = Some(outcomes.clone());
          }
          repo.record_document_review_artifacts(run.id, &patch).await?;
        }

        if review.plan.auto_version_on_approval {
          if let Some(existing_id) = artifacts.approved_version_id {
            // Idempotent pin guarantee on retry after a partial crash.
            if reviewer_can_mutate {
              automations.version_repo.pin(existing_id).await?;
              if outcomes.approval_version_outcome.as_deref() != Some("created_and_pinned") {
                outcomes.approval_version_outcome = Some("created_and_pinned".to_string());
                repo
                  .record_document_review_artifacts(
                    run.id,
                    &DocumentReviewArtifactsPatch {
                      automation_outcomes: Some(outcomes.clone()),
                      ..Default::default()
                    },
                  )
                  .await?;
              }
            }
          } else if !reviewer_can_mutate {
            if outcomes.approval_version_outcome.is_none() {
              outcomes.approval_version_outcome = Some("permission_blocked".to_string());
              repo
                .record_document_review_artifacts(
                  run.id,
                  &DocumentReviewArtifactsPatch {
                    automation_outcomes: Some(outcomes.clone()),
                    ..Default::default()
                  },
                )
                .await?;
            }
          } else {
            let approval_desc = match decision.as_ref().map(|r| &r.decision) {
              Some(DocumentReviewDecision::Approve { note: Some(note) }) if !note.trim().is_empty() => {
                Some(format!("Approved in document review: {}", note.trim()))
              }
              _ => Some("Approved in document review".to_string()),
            };
            let version = automations
              .version_create
              .create_idempotent(
                crate::document_version::DocumentVersionCreateRequest {
                  doc_id: review.plan.source_document_id,
                  workspace_id: run.workspace_id,
                  actor_id: review.plan.reviewer_id,
                  requested_label: None,
                  description: approval_desc,
                  event: myoxus_domain::entities::DocumentVersionEvent::Publish,
                  kind: myoxus_domain::entities::DocumentVersionKind::Published,
                },
                approval_ver_key,
                approval_ver_fp,
              )
              .await
              .map_err(|err| {
                WorkspaceAutomationServiceError::new(
                  ERR_AUTOMATION_RUN_FAILED,
                  format!("document review approval version capture failed: {err}"),
                )
              })?;
            automations.version_repo.pin(version.id).await?;
            outcomes.approval_version_outcome = Some("created_and_pinned".to_string());
            artifacts.approved_version_id = Some(version.id);
            artifacts.approved_version_history_id = Some(version.doc_history_id);
            artifacts.approved_version_label = Some(version.label.clone());
            repo
              .record_document_review_artifacts(
                run.id,
                &DocumentReviewArtifactsPatch {
                  approved_version_id: Some(version.id),
                  approved_version_history_id: Some(version.doc_history_id),
                  approved_version_label: Some(version.label),
                  automation_outcomes: Some(outcomes.clone()),
                  ..Default::default()
                },
              )
              .await?;
          }
        }

        // Closed-loop auto-renewal on Approval: if the document has an active
        // recurring review schedule (`renewal_interval = Some(_)`), advance
        // `docs.review_due_at` (and optionally `docs.valid_until`), rearm the
        // schedule immediately, and emit `document_metadata.review_cycle_renewed`.
        if outcomes.renewed_review_due_at.is_none()
          && let Some(receipt) = decision.as_ref()
        {
          let planning_state = match automations
            .review_planning_repo
            .read_review_planning(review.plan.source_document_id, run.workspace_id)
            .await
          {
            Ok(state) => Some(state),
            Err(RepositoryError::NotFound(_)) => None,
            Err(error) => return Err(error.into()),
          };
          if let Some(schedule) = planning_state.as_ref().and_then(|state| state.schedule.as_ref())
            && schedule.lifecycle == myoxus_domain::scheduling::ScheduleLifecycle::Active
            && let myoxus_domain::scheduling::ScheduleTarget::DocumentReview {
              enabled: true,
              confirmed_by,
              renewal_interval: Some(_),
              ..
            } = schedule.target
          {
            let renewal_actor = if reviewer_can_mutate {
              Some(review.plan.reviewer_id)
            } else if actor_can_mutate_document_metadata(
              permission,
              confirmed_by,
              run.workspace_id,
              review.plan.source_document_id,
            )
            .await?
            {
              Some(confirmed_by)
            } else {
              None
            };
            if let Some(renewal_actor) = renewal_actor
              && let Some(renewal) = automations
                .review_planning_repo
                .renew_review_cycle(
                  review.plan.source_document_id,
                  run.workspace_id,
                  renewal_actor,
                  review.plan.reviewer_id,
                  receipt.accepted_at,
                  review.plan.source_metadata_deadline,
                )
                .await?
            {
              if renewal.applied {
                audit
                  .record(AuditEvent::mutation(
                    "document_metadata.review_cycle_renewed",
                    AuditCategory::DocumentVersion,
                    Some(AuditTarget::entity("document", review.plan.source_document_id, None)),
                    AuditActor::user(renewal_actor, None),
                    None,
                    Some(serde_json::json!({
                      "workspaceId": run.workspace_id.to_string(),
                      "reviewRunId": run.id.to_string(),
                      "approvedBy": review.plan.reviewer_id.to_string(),
                      "renewedReviewDueAt": renewal.renewed_review_due_at.to_rfc3339(),
                      "renewedValidUntil": renewal.renewed_valid_until.map(|value| value.to_rfc3339()),
                      "validUntilPrecedesNextReview": renewal.valid_until_precedes_next_review,
                    })),
                  ))
                  .await;
              }
              outcomes.renewed_review_due_at = Some(renewal.renewed_review_due_at);
              outcomes.renewed_valid_until = renewal.renewed_valid_until;
              outcomes.valid_until_precedes_next_review = renewal.valid_until_precedes_next_review;
              repo
                .record_document_review_artifacts(
                  run.id,
                  &DocumentReviewArtifactsPatch {
                    automation_outcomes: Some(outcomes.clone()),
                    ..Default::default()
                  },
                )
                .await?;
            }
          }
        }
      }
      if skip_handover && !outcomes.handover_task_skipped {
        outcomes.handover_task_skipped = true;
        repo
          .record_document_review_artifacts(
            run.id,
            &DocumentReviewArtifactsPatch {
              automation_outcomes: Some(outcomes.clone()),
              ..Default::default()
            },
          )
          .await?;
      }
    }
    Some("requestChanges") => {
      if let Some(automations) = review_automations
        && review.plan.auto_transition_status
        && outcomes.decision_status_outcome.is_none()
      {
        let (outcome, target_key, _) = attempt_review_status_transition(
          automations,
          permission,
          run.workspace_id,
          review.plan.source_document_id,
          review.plan.reviewer_id,
          ReviewTransitionPhase::RequestChanges,
          false,
          None,
        )
        .await?;
        outcomes.decision_status_outcome = Some(outcome);
        outcomes.decision_status_key = target_key;
        repo
          .record_document_review_artifacts(
            run.id,
            &DocumentReviewArtifactsPatch {
              automation_outcomes: Some(outcomes.clone()),
              ..Default::default()
            },
          )
          .await?;
      }
    }
    Some(_) => {}
  }

  if skip_handover {
    let result = repo
      .acknowledge_skipped_review_handover(AutomationEffectFence {
        run_id: run.id,
        action_id: effect.action_id,
        claim: invocation.claim,
      })
      .await?;
    return Ok(runtime::AutomationEffectResult {
      action_id: effect.action_id,
      result,
    });
  }
  let definition = definition.ok_or_else(invalid)?;
  let component = review
    .plan
    .components
    .iter()
    .find(|native| native.id == component)
    .ok_or_else(invalid)?;
  let AssistantNativeAction::CreateTaskFromDocument { inputs } = &component.action else {
    return Err(invalid());
  };
  let bound = |binding: &AssistantValueBinding| -> WorkspaceAutomationResult<AssistantValue> {
    match binding {
      AssistantValueBinding::Input { input } => review.plan.answers.get(input).cloned().ok_or_else(invalid),
      AssistantValueBinding::Context {
        value: AssistantContextValue::Requester,
      } => Ok(AssistantValue::Members(vec![review.plan.actor_id])),
      AssistantValueBinding::LocalizedText { value } => Ok(AssistantValue::Text(
        match review.plan.locale.as_str() {
          "de" => &value.de,
          "fr" => &value.fr,
          "es" => &value.es,
          _ => &value.en,
        }
        .clone(),
      )),
      AssistantValueBinding::Result {
        value: AssistantResultValue::Reason,
        ..
      } => match decision.as_ref().map(|receipt| &receipt.decision) {
        Some(DocumentReviewDecision::RequestChanges { reason }) => Ok(AssistantValue::Text(reason.clone())),
        _ => Err(invalid()),
      },
      _ => Err(invalid()),
    }
  };
  let mut title = None;
  let mut cells = Vec::new();
  let mut has_description_cell = false;
  for (target, binding) in inputs {
    let value = bound(binding)?;
    match (target, value) {
      (AssistantInputTarget::SourceDocument, AssistantValue::Document(id)) if id == review.plan.source_document_id => {}
      (AssistantInputTarget::Destination, AssistantValue::DatabaseDestination(id))
        if id == review.plan.destination_database_id => {}
      (AssistantInputTarget::Title, AssistantValue::Text(value)) => title = Some(value),
      (AssistantInputTarget::Assignees, AssistantValue::Members(ids)) => {
        let field = definition
          .field_roles
          .iter()
          .find(|role| role.role_key == "task.assignees")
          .ok_or_else(invalid)?
          .field_id;
        cells.push((field, DatabaseCellValueData::Users(ids)));
      }
      (AssistantInputTarget::Due, AssistantValue::DateTime(value)) => {
        let field = definition
          .field_roles
          .iter()
          .find(|role| role.role_key == "task.dueDate")
          .ok_or_else(invalid)?
          .field_id;
        cells.push((field, DatabaseCellValueData::DateTime(value)));
      }
      (AssistantInputTarget::Description, AssistantValue::Text(value)) => {
        let role = definition
          .field_roles
          .iter()
          .find(|role| role.role_key == "task.description")
          .ok_or_else(invalid)?;
        let field = definition
          .fields
          .iter()
          .find(|field| field.id == role.field_id)
          .ok_or_else(invalid)?;
        let value = crate::database::editing::task_description_value(field, value).map_err(review_database_error)?;
        cells.push((field.id, value));
        has_description_cell = true;
      }
      _ => return Err(invalid()),
    }
  }
  // Embed the document title into generated follow-up tasks so reviewers and
  // requesters can identify the target document directly from task lists.
  if let Some(branch_key) = branch.as_deref() {
    let doc_title = doc_service
      .get_doc_metadata(review.plan.source_document_id)
      .await
      .ok()
      .flatten()
      .map(|doc| doc.title)
      .filter(|t| !t.trim().is_empty())
      .unwrap_or_else(|| review.plan.title.clone());
    if !doc_title.trim().is_empty() {
      title = Some(localized_follow_up_title(&review.plan.locale, branch_key, &doc_title));
    }
  }
  // Populate structured context into task.description when available:
  // - Initial review task carries the requester's optional reviewer note.
  // - Post-approval handover task carries the reviewer's optional approval note.
  if !has_description_cell {
    let extra_description = match branch.as_deref() {
      None => review.plan.note.as_deref(),
      Some("approve") => match decision.as_ref().map(|receipt| &receipt.decision) {
        Some(DocumentReviewDecision::Approve { note }) => note.as_deref(),
        _ => None,
      },
      _ => None,
    };
    if let Some(text) = extra_description.filter(|t| !t.trim().is_empty())
      && let Some(role) = definition
        .field_roles
        .iter()
        .find(|role| role.role_key == "task.description")
      && let Some(field) = definition.fields.iter().find(|field| field.id == role.field_id)
      && let Ok(value) = crate::database::editing::task_description_value(field, text.to_owned())
      && crate::database::editing::rules::validate_cell_value(
        field,
        &value,
        &crate::database::DatabaseLimits::default(),
      )
      .is_ok()
    {
      cells.push((field.id, value));
    }
  }
  editing
    .create_task_from_source_with_effect(
      review.plan.actor_id,
      crate::database::DatabaseTaskCaptureInput {
        workspace_id: run.workspace_id,
        database_id: review.plan.destination_database_id,
        request_id: effect.action_id,
        source_document_id: review.plan.source_document_id,
        source_external_id: review.plan.source_external_id.clone(),
        block_id: None,
        selection_anchor: None,
        title: title.ok_or_else(invalid)?,
        cells,
      },
      effect.reserved_id,
      AutomationEffectFence {
        run_id: run.id,
        action_id: effect.action_id,
        claim: invocation.claim,
      },
    )
    .await
    .map_err(review_database_error)?;
  let receipt = repo
    .get_effect(run.id, &invocation.node_key, &invocation.effect_key)
    .await?
    .ok_or_else(runtime::unavailable)?;
  Ok(runtime::AutomationEffectResult {
    action_id: receipt.action_id,
    result: receipt.result_json.ok_or_else(runtime::unavailable)?,
  })
}

#[cfg(test)]
mod tests {
  use super::*;
  use chrono::Duration;
  use myoxus_domain::feature_bundle::FeatureBundlePin;

  fn load_review_plan(package_yaml: &str, workflow_yaml: &str) -> PreparedDocumentReview {
    let source: AssistantPackageSource = yaml_serde::from_str(package_yaml).expect("parse package yaml");
    let workflow_source: AssistantWorkflowSource = yaml_serde::from_str(workflow_yaml).expect("parse workflow yaml");
    let workflow_bytes = workflow_yaml.as_bytes().to_vec();
    let workflow_digest = hex::encode(Sha256::digest(&workflow_bytes));
    let deadline = Utc::now() + Duration::days(3);
    let doc_id = Uuid::new_v4();
    let reviewer_id = Uuid::new_v4();
    let dest_id = Uuid::new_v4();
    let mut answers = BTreeMap::new();
    answers.insert("document".into(), AssistantValue::Document(doc_id));
    answers.insert("reviewer".into(), AssistantValue::Members(vec![reviewer_id]));
    answers.insert("destination".into(), AssistantValue::DatabaseDestination(dest_id));
    answers.insert("title".into(), AssistantValue::Text("Review Policy".into()));
    answers.insert(
      "deadline".into(),
      AssistantValue::DateTime(DatabaseDateTimeValue {
        start: deadline,
        end: None,
        all_day: false,
        time_zone: "UTC".into(),
      }),
    );
    PreparedDocumentReview {
      actor_id: Uuid::new_v4(),
      workspace_id: Uuid::new_v4(),
      package: AssistantPackageIdentity {
        id: source.id.clone(),
        version: source.version.clone(),
        digest: hex::encode(Sha256::digest(package_yaml.as_bytes())),
      },
      answers,
      locale: "de".into(),
      client_version: 1,
      target: ContextDocumentTarget {
        database_id: dest_id,
        task_id: None,
      },
      source_document_id: doc_id,
      source_external_id: "doc-ext".into(),
      source_revision: "rev-1".into(),
      reviewer_id,
      destination_database_id: dest_id,
      title: "Review Policy".into(),
      deadline_at: deadline,
      deadline_time_zone: "UTC".into(),
      source_metadata_deadline: None,
      note: None,
      create_handover_task: source.version == "1.0.0",
      auto_transition_status: source.version != "1.0.0",
      auto_version_on_approval: source.version != "1.0.0",
      previous_review_run_id: None,
      workflow: AssistantResolvedWorkflow {
        identity: AssistantWorkflowIdentity {
          id: workflow_source.id.clone(),
          version: workflow_source.version.clone(),
          digest: workflow_digest,
        },
        binding_version: 1,
        source: workflow_source,
        source_bytes: workflow_bytes,
        bundle: FeatureBundlePin {
          id: "myoxus.features.base".into(),
          version: "1.0.52".into(),
          sha256: "a".repeat(64),
        },
      },
      components: source.components,
      execution_available: true,
    }
  }

  #[test]
  fn compile_review_definition_admits_both_1_0_0_and_1_1_0_assets() {
    let policy = AutomationExecutionPolicy {
      max_actions_per_run: 25,
      max_retry_attempts: 5,
      webhook_timeout_seconds: 10,
    };
    let v10 = load_review_plan(
      include_str!("../../../../templates/assistants/myoxus.assistant.document-review/1.0.0.yaml"),
      include_str!("../../../../templates/workflows/myoxus.workflow.document_review/1.0.0.yaml"),
    );
    let v11 = load_review_plan(
      include_str!("../../../../templates/assistants/myoxus.assistant.document-review/1.1.0.yaml"),
      include_str!("../../../../templates/workflows/myoxus.workflow.document_review/1.1.0.yaml"),
    );
    let def10 = compile_review_definition(&v10, policy.clone()).expect("1.0.0 workflow compiles");
    let def11 = compile_review_definition(&v11, policy).expect("1.1.0 workflow compiles");
    assert_eq!(review_wait(&def10).unwrap().0, "review-decision");
    assert_eq!(review_wait(&def11).unwrap().0, "review-decision");
    assert_eq!(
      review_effect_component(&def11, "action:0").unwrap(),
      ("review-task".into(), None)
    );
    assert_eq!(
      review_effect_component(&def11, "action:3").unwrap(),
      ("handover".into(), Some("approve".into()))
    );
    assert_eq!(
      review_effect_component(&def11, "action:4").unwrap(),
      ("revision".into(), Some("requestChanges".into()))
    );
  }

  #[test]
  fn localized_follow_up_title_embeds_document_title_across_supported_locales() {
    assert_eq!(
      localized_follow_up_title("en", "requestChanges", "Security Guide"),
      "Revise document: Security Guide"
    );
    assert_eq!(
      localized_follow_up_title("de", "requestChanges", "Sicherheitsleitfaden"),
      "Dokument überarbeiten: Sicherheitsleitfaden"
    );
    assert_eq!(
      localized_follow_up_title("fr", "approve", "Guide"),
      "Poursuivre après approbation : Guide"
    );
    assert_eq!(
      localized_follow_up_title("es", "approve", "Guía"),
      "Continuar tras aprobación: Guía"
    );
  }
}
