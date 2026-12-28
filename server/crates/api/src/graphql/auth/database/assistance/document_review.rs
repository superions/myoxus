// SPDX-License-Identifier: AGPL-3.0-or-later
//! Document-review commands project native authority and receipt state. Clients
//! cannot supply workflow signals, granted access or replacement result IDs.
use super::*;
use myoxus_domain::workspace_automation as automation;

#[derive(InputObject)]
pub struct PrepareDocumentReviewInput {
  pub target: ContextDocumentTargetInput,
  pub identity: AssistantPackageIdentityInput,
  pub answers: Json<JsonValue>,
  pub locale: String,
  pub client_version: i32,
  pub previous_review_run_id: Option<ID>,
}

#[derive(InputObject)]
pub struct StartDocumentReviewInput {
  pub workspace_id: ID,
  pub target: ContextDocumentTargetInput,
  pub request_id: ID,
  pub identity: AssistantPackageIdentityInput,
  pub answers: Json<JsonValue>,
  pub locale: String,
  pub client_version: i32,
  pub plan_digest: String,
  pub previous_review_run_id: Option<ID>,
}

#[derive(Debug, Enum, Copy, Clone, Eq, PartialEq)]
#[graphql(name = "DocumentReviewDecisionKind", rename_items = "PascalCase")]
pub enum DocumentReviewDecisionKindType {
  Approve,
  RequestChanges,
}

#[derive(Debug, Enum, Copy, Clone, Eq, PartialEq)]
#[graphql(name = "DocumentReviewLifecycleState", rename_items = "PascalCase")]
pub enum DocumentReviewLifecycleStateType {
  Pending,
  Approved,
  ChangesRequested,
  Expired,
  Invalidated,
  Stopped,
  Failed,
}

impl From<automation::DocumentReviewLifecycleState> for DocumentReviewLifecycleStateType {
  fn from(value: automation::DocumentReviewLifecycleState) -> Self {
    match value {
      automation::DocumentReviewLifecycleState::Pending => Self::Pending,
      automation::DocumentReviewLifecycleState::Approved => Self::Approved,
      automation::DocumentReviewLifecycleState::ChangesRequested => Self::ChangesRequested,
      automation::DocumentReviewLifecycleState::Expired => Self::Expired,
      automation::DocumentReviewLifecycleState::Invalidated => Self::Invalidated,
      automation::DocumentReviewLifecycleState::Stopped => Self::Stopped,
      automation::DocumentReviewLifecycleState::Failed => Self::Failed,
    }
  }
}

impl From<DocumentReviewLifecycleStateType> for automation::DocumentReviewLifecycleState {
  fn from(value: DocumentReviewLifecycleStateType) -> Self {
    match value {
      DocumentReviewLifecycleStateType::Pending => Self::Pending,
      DocumentReviewLifecycleStateType::Approved => Self::Approved,
      DocumentReviewLifecycleStateType::ChangesRequested => Self::ChangesRequested,
      DocumentReviewLifecycleStateType::Expired => Self::Expired,
      DocumentReviewLifecycleStateType::Invalidated => Self::Invalidated,
      DocumentReviewLifecycleStateType::Stopped => Self::Stopped,
      DocumentReviewLifecycleStateType::Failed => Self::Failed,
    }
  }
}

#[derive(Debug, Enum, Copy, Clone, Eq, PartialEq)]
#[graphql(name = "DocumentReviewListRole", rename_items = "PascalCase")]
pub enum DocumentReviewListRoleType {
  AssignedToMe,
  RequestedByMe,
  All,
}

impl From<DocumentReviewListRoleType> for automation::DocumentReviewListRole {
  fn from(value: DocumentReviewListRoleType) -> Self {
    match value {
      DocumentReviewListRoleType::AssignedToMe => Self::AssignedToMe,
      DocumentReviewListRoleType::RequestedByMe => Self::RequestedByMe,
      DocumentReviewListRoleType::All => Self::All,
    }
  }
}

#[derive(Debug, Enum, Copy, Clone, Eq, PartialEq)]
#[graphql(name = "DocumentReviewStatusTransitionOutcome", rename_items = "PascalCase")]
pub enum DocumentReviewStatusTransitionOutcomeType {
  Transitioned,
  AlreadyInTarget,
  SchemaNotApplicable,
  EdgeUnavailable,
  ValidationBlocked,
}

impl From<automation::DocumentReviewStatusTransitionOutcome> for DocumentReviewStatusTransitionOutcomeType {
  fn from(value: automation::DocumentReviewStatusTransitionOutcome) -> Self {
    match value {
      automation::DocumentReviewStatusTransitionOutcome::Transitioned => Self::Transitioned,
      automation::DocumentReviewStatusTransitionOutcome::AlreadyInTarget => Self::AlreadyInTarget,
      automation::DocumentReviewStatusTransitionOutcome::SchemaNotApplicable => Self::SchemaNotApplicable,
      automation::DocumentReviewStatusTransitionOutcome::EdgeUnavailable => Self::EdgeUnavailable,
      automation::DocumentReviewStatusTransitionOutcome::ValidationBlocked => Self::ValidationBlocked,
    }
  }
}

#[derive(SimpleObject)]
#[graphql(name = "DocumentReviewAutomationOutcomes")]
pub struct DocumentReviewAutomationOutcomesType {
  pub start_status_outcome: Option<DocumentReviewStatusTransitionOutcomeType>,
  pub start_status_key: Option<String>,
  pub decision_status_outcome: Option<DocumentReviewStatusTransitionOutcomeType>,
  pub decision_status_key: Option<String>,
  pub handover_task_skipped: bool,
  pub renewed_review_due_at: Option<DateTime<Utc>>,
  pub renewed_valid_until: Option<DateTime<Utc>>,
  pub valid_until_precedes_next_review: bool,
  pub approval_version_outcome: Option<String>,
}

impl From<automation::DocumentReviewAutomationOutcomes> for DocumentReviewAutomationOutcomesType {
  fn from(value: automation::DocumentReviewAutomationOutcomes) -> Self {
    Self {
      start_status_outcome: value.start_status_outcome.map(Into::into),
      start_status_key: value.start_status_key,
      decision_status_outcome: value.decision_status_outcome.map(Into::into),
      decision_status_key: value.decision_status_key,
      handover_task_skipped: value.handover_task_skipped,
      renewed_review_due_at: value.renewed_review_due_at,
      renewed_valid_until: value.renewed_valid_until,
      valid_until_precedes_next_review: value.valid_until_precedes_next_review,
      approval_version_outcome: value.approval_version_outcome,
    }
  }
}

#[derive(SimpleObject)]
#[graphql(name = "DocumentReviewPreflight")]
pub struct DocumentReviewPreflightObjectType {
  pub document_title: String,
  pub reviewer_can_read: Option<bool>,
  pub reviewer_can_decide: Option<bool>,
  pub missing_required_metadata_count: i64,
  pub unresolved_comment_count: i64,
  pub active_review_run_id: Option<ID>,
  pub active_status_schema_key: Option<String>,
  pub supports_auto_status_transition: bool,
  pub can_create_named_version: bool,
  pub suggested_reviewer_id: Option<ID>,
  pub suggested_deadline_at: Option<DateTime<Utc>>,
}

#[derive(InputObject, Default)]
pub struct DocumentReviewListFilterInput {
  pub role: Option<DocumentReviewListRoleType>,
  pub states: Option<Vec<DocumentReviewLifecycleStateType>>,
  pub search: Option<String>,
}

#[derive(SimpleObject)]
#[graphql(name = "DocumentReviewConnection")]
pub struct DocumentReviewConnectionObjectType {
  pub active_review: Option<DocumentReviewObjectType>,
  pub items: Vec<DocumentReviewObjectType>,
  pub total_count: i64,
  pub has_more: bool,
}

#[derive(InputObject)]
pub struct DecideDocumentReviewInput {
  pub run_id: ID,
  pub wait_id: String,
  pub request_id: ID,
  pub expected_document_revision: String,
  pub expected_task_edit_revision: i64,
  pub expected_status_edit_revision: i64,
  pub decision: DocumentReviewDecisionKindType,
  pub reason: Option<String>,
  pub note: Option<String>,
}

#[derive(InputObject)]
pub struct DocumentReviewRunInput {
  pub run_id: ID,
}

#[derive(SimpleObject)]
#[graphql(name = "PreparedDocumentReview")]
pub struct PreparedDocumentReviewObjectType {
  pub target: ContextDocumentTargetObjectType,
  pub package: AssistantPackageIdentityObjectType,
  pub answers: Vec<AssistantNamedValueObjectType>,
  pub locale: String,
  pub client_version: i32,
  pub source_document_id: ID,
  pub source_external_id: String,
  pub source_revision: String,
  pub reviewer_id: ID,
  pub destination_database_id: ID,
  pub title: String,
  pub deadline_at: DateTime<Utc>,
  pub deadline_time_zone: String,
  pub source_metadata_deadline: Option<chrono::DateTime<chrono::Utc>>,
  pub note: Option<String>,
  pub create_handover_task: bool,
  pub auto_transition_status: bool,
  pub auto_version_on_approval: bool,
  pub previous_review_run_id: Option<ID>,
  pub execution_available: bool,
  pub plan_digest: String,
}

#[derive(SimpleObject)]
#[graphql(name = "DocumentReview")]
pub struct DocumentReviewObjectType {
  pub run: crate::graphql::auth::workspace_automation::WorkspaceAutomationRunObjectType,
  pub accepted_plan: PreparedDocumentReviewObjectType,
  pub accepted_descriptor: Option<AssistantPackageObjectType>,
  pub wait_id: String,
  pub expected_task_edit_revision: Option<i64>,
  pub expected_status_edit_revision: Option<i64>,
  pub source_available: bool,
  pub current_source_revision: Option<String>,
  pub review_task_id: ID,
  pub follow_up_task_id: ID,
  pub review_task_available: bool,
  pub follow_up_task_available: bool,
  pub decision: Option<DocumentReviewDecisionKindType>,
  pub reason: Option<String>,
  pub can_approve: bool,
  pub can_request_changes: bool,
  pub can_retry: bool,
  pub can_stop: bool,
  pub reason_code: Option<String>,
  pub document_title: Option<String>,
  pub requester_id: ID,
  pub reviewer_id: ID,
  pub note: Option<String>,
  pub approval_note: Option<String>,
  pub review_state: DocumentReviewLifecycleStateType,
  pub review_snapshot_id: Option<String>,
  pub approved_version_id: Option<ID>,
  pub approved_version_history_id: Option<String>,
  pub approved_version_label: Option<String>,
  pub auto_transition_status: bool,
  pub auto_version_on_approval: bool,
  pub create_handover_task: bool,
  pub automation_outcomes: Option<DocumentReviewAutomationOutcomesType>,
  pub source_changed_since_start: bool,
  pub previous_review_run_id: Option<ID>,
  pub created_at: DateTime<Utc>,
  pub decided_at: Option<DateTime<Utc>>,
}

fn map_prepared_document_review(
  value: automation::PreparedDocumentReview,
  plan_digest: String,
) -> Result<PreparedDocumentReviewObjectType> {
  Ok(PreparedDocumentReviewObjectType {
    target: value.target.into(),
    package: value.package.into(),
    answers: value
      .answers
      .into_iter()
      .map(|(input, value)| AssistantNamedValueObjectType {
        input,
        value: value.into(),
      })
      .collect(),
    locale: value.locale,
    client_version: i32::try_from(value.client_version)
      .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid clientVersion".into())))?,
    source_document_id: ID(value.source_document_id.to_string()),
    source_external_id: value.source_external_id,
    source_revision: value.source_revision,
    reviewer_id: ID(value.reviewer_id.to_string()),
    destination_database_id: ID(value.destination_database_id.to_string()),
    title: value.title,
    deadline_at: value.deadline_at,
    deadline_time_zone: value.deadline_time_zone,
    source_metadata_deadline: value.source_metadata_deadline,
    note: value.note,
    create_handover_task: value.create_handover_task,
    auto_transition_status: value.auto_transition_status,
    auto_version_on_approval: value.auto_version_on_approval,
    previous_review_run_id: value.previous_review_run_id.map(|id| ID(id.to_string())),
    execution_available: value.execution_available,
    plan_digest,
  })
}

fn map_document_review(value: automation::DocumentReviewView) -> Result<DocumentReviewObjectType> {
  let plan_digest = myoxus_application::workspace_automation::review::document_review_digest(&value.accepted)
    .map_err(crate::graphql::auth::workspace_automation::map_workspace_automation_error)?;
  let (decision, reason, approval_note) = match value.decision {
    None => (None, None, None),
    Some(automation::DocumentReviewDecision::Approve { note }) => {
      (Some(DocumentReviewDecisionKindType::Approve), note.clone(), note)
    }
    Some(automation::DocumentReviewDecision::RequestChanges { reason }) => {
      (Some(DocumentReviewDecisionKindType::RequestChanges), Some(reason), None)
    }
  };
  let requester_id = ID(value.accepted.actor_id.to_string());
  let reviewer_id = ID(value.accepted.reviewer_id.to_string());
  let note = value.accepted.note.clone();
  let auto_transition_status = value.accepted.auto_transition_status;
  let auto_version_on_approval = value.accepted.auto_version_on_approval;
  let create_handover_task = value.accepted.create_handover_task;
  let previous_review_run_id = value.accepted.previous_review_run_id.map(|id| ID(id.to_string()));
  let created_at = value.run.queued_at;
  Ok(DocumentReviewObjectType {
    run: crate::graphql::auth::workspace_automation::map_run(value.run),
    accepted_plan: map_prepared_document_review(value.accepted, plan_digest)?,
    accepted_descriptor: value.accepted_descriptor.map(Into::into),
    wait_id: value.wait_id,
    expected_task_edit_revision: value.expected_task_edit_revision,
    expected_status_edit_revision: value.expected_status_edit_revision,
    source_available: value.source_available,
    current_source_revision: value.current_source_revision,
    review_task_id: ID(value.review_task_id.to_string()),
    follow_up_task_id: ID(value.follow_up_task_id.to_string()),
    review_task_available: value.review_task_available,
    follow_up_task_available: value.follow_up_task_available,
    decision,
    reason,
    can_approve: value.can_approve,
    can_request_changes: value.can_request_changes,
    can_retry: value.can_retry,
    can_stop: value.can_stop,
    reason_code: value.reason_code,
    document_title: value.document_title,
    requester_id,
    reviewer_id,
    note,
    approval_note,
    review_state: value.review_state.into(),
    review_snapshot_id: value.review_snapshot_history_id.map(|id| id.to_string()),
    approved_version_id: value.approved_version_id.map(|id| ID(id.to_string())),
    approved_version_history_id: value.approved_version_history_id.map(|id| id.to_string()),
    approved_version_label: value.approved_version_label,
    auto_transition_status,
    auto_version_on_approval,
    create_handover_task,
    automation_outcomes: value.automation_outcomes.map(Into::into),
    source_changed_since_start: value.source_changed_since_start,
    previous_review_run_id,
    created_at,
    decided_at: value.decided_at,
  })
}

fn review_client_version(value: i32) -> Result<u32> {
  u32::try_from(value)
    .ok()
    .filter(|value| *value > 0)
    .ok_or_else(|| map_gql_error(AuthError::InvalidInput("invalid clientVersion".into())))
}

pub(crate) async fn prepare_document_review(
  ctx: &Context<'_>,
  workspace_id: WorkspaceId,
  input: PrepareDocumentReviewInput,
) -> Result<PreparedDocumentReviewObjectType> {
  let (state, session) = require_session(ctx).await?;
  let previous_review_run_id = input
    .previous_review_run_id
    .as_ref()
    .map(|id| parse_uuid_id(id, "previousReviewRunId"))
    .transpose()?;
  let plan = crate::graphql::auth::workspace_automation::service(&state)?
    .prepare_document_review(
      session.user.id,
      workspace_id,
      input.target.try_into()?,
      &input.identity.into(),
      package_answers(input.answers.0)?,
      &input.locale,
      review_client_version(input.client_version)?,
      previous_review_run_id,
    )
    .await
    .map_err(crate::graphql::auth::workspace_automation::map_workspace_automation_error)?;
  let digest = myoxus_application::workspace_automation::review::document_review_digest(&plan)
    .map_err(crate::graphql::auth::workspace_automation::map_workspace_automation_error)?;
  map_prepared_document_review(plan, digest)
}

pub(crate) async fn start_document_review(
  ctx: &Context<'_>,
  input: StartDocumentReviewInput,
) -> Result<DocumentReviewObjectType> {
  let (state, session) = require_session(ctx).await?;
  let previous_review_run_id = input
    .previous_review_run_id
    .as_ref()
    .map(|id| parse_uuid_id(id, "previousReviewRunId"))
    .transpose()?;
  let view = crate::graphql::auth::workspace_automation::service(&state)?
    .start_document_review(
      session.user.id,
      parse_uuid_id(&input.workspace_id, "workspaceId")?,
      input.target.try_into()?,
      automation::DocumentReviewStartInput {
        request_id: parse_uuid_id(&input.request_id, "requestId")?,
        package: input.identity.into(),
        answers: package_answers(input.answers.0)?,
        locale: input.locale,
        client_version: review_client_version(input.client_version)?,
        plan_digest: input.plan_digest,
        previous_review_run_id,
      },
    )
    .await
    .map_err(crate::graphql::auth::workspace_automation::map_workspace_automation_error)?;
  map_document_review(view)
}

pub(crate) async fn document_review(
  ctx: &Context<'_>,
  workspace_id: WorkspaceId,
  run_id: ID,
) -> Result<Option<DocumentReviewObjectType>> {
  let (state, session) = require_session(ctx).await?;
  let view = crate::graphql::auth::workspace_automation::service(&state)?
    .get_document_review(session.user.id, parse_uuid_id(&run_id, "runId")?)
    .await
    .map_err(crate::graphql::auth::workspace_automation::map_workspace_automation_error)?;
  match view {
    Some(view) if view.run.workspace_id == workspace_id => map_document_review(view).map(Some),
    _ => Ok(None),
  }
}

pub(crate) async fn document_review_request(
  ctx: &Context<'_>,
  workspace_id: WorkspaceId,
  request_id: ID,
) -> Result<Option<DocumentReviewObjectType>> {
  let (state, session) = require_session(ctx).await?;
  crate::graphql::auth::workspace_automation::service(&state)?
    .get_document_review_request(session.user.id, workspace_id, parse_uuid_id(&request_id, "requestId")?)
    .await
    .map_err(crate::graphql::auth::workspace_automation::map_workspace_automation_error)?
    .map(map_document_review)
    .transpose()
}

pub(crate) async fn document_review_for_task(
  ctx: &Context<'_>,
  workspace_id: WorkspaceId,
  database_id: ID,
  row_id: ID,
) -> Result<Option<DocumentReviewObjectType>> {
  let (state, session) = require_session(ctx).await?;
  crate::graphql::auth::workspace_automation::service(&state)?
    .get_document_review_for_task(
      session.user.id,
      workspace_id,
      parse_uuid_id(&database_id, "databaseId")?,
      parse_uuid_id(&row_id, "rowId")?,
    )
    .await
    .map_err(crate::graphql::auth::workspace_automation::map_workspace_automation_error)?
    .map(map_document_review)
    .transpose()
}

pub(crate) async fn document_review_preflight(
  ctx: &Context<'_>,
  workspace_id: WorkspaceId,
  doc_id: ID,
  reviewer_id: Option<ID>,
) -> Result<DocumentReviewPreflightObjectType> {
  let (state, session) = require_session(ctx).await?;
  let resolved_doc_id = crate::graphql::utils::resolve_doc_id(&state, workspace_id, doc_id.as_str()).await?;
  let reviewer_uuid = reviewer_id
    .as_ref()
    .map(|id| parse_uuid_id(id, "reviewerId"))
    .transpose()?;
  let preflight = crate::graphql::auth::workspace_automation::service(&state)?
    .document_review_preflight(session.user.id, workspace_id, resolved_doc_id, reviewer_uuid)
    .await
    .map_err(crate::graphql::auth::workspace_automation::map_workspace_automation_error)?;
  Ok(DocumentReviewPreflightObjectType {
    document_title: preflight.document_title,
    reviewer_can_read: preflight.reviewer_can_read,
    reviewer_can_decide: preflight.reviewer_can_decide,
    missing_required_metadata_count: preflight.missing_required_metadata_count,
    unresolved_comment_count: preflight.unresolved_comment_count,
    active_review_run_id: preflight.active_review_run_id.map(|id| ID(id.to_string())),
    active_status_schema_key: preflight.active_status_schema_key,
    supports_auto_status_transition: preflight.supports_auto_status_transition,
    can_create_named_version: preflight.can_create_named_version,
    suggested_reviewer_id: preflight.suggested_reviewer_id.map(|id| ID(id.to_string())),
    suggested_deadline_at: preflight.suggested_deadline_at,
  })
}

pub(crate) async fn document_reviews_for_document(
  ctx: &Context<'_>,
  workspace_id: WorkspaceId,
  doc_id: ID,
  limit: Option<i32>,
  offset: Option<i32>,
) -> Result<DocumentReviewConnectionObjectType> {
  let (state, session) = require_session(ctx).await?;
  let resolved_doc_id = crate::graphql::utils::resolve_doc_id(&state, workspace_id, doc_id.as_str()).await?;
  let page = myoxus_domain::repositories::PageRequest {
    limit: i64::from(limit.unwrap_or(20)).clamp(1, 100),
    offset: i64::from(offset.unwrap_or(0)).max(0),
  };
  let connection = crate::graphql::auth::workspace_automation::service(&state)?
    .list_document_reviews_for_document(session.user.id, workspace_id, resolved_doc_id, page)
    .await
    .map_err(crate::graphql::auth::workspace_automation::map_workspace_automation_error)?;
  Ok(DocumentReviewConnectionObjectType {
    active_review: connection.active_review.map(map_document_review).transpose()?,
    items: connection
      .items
      .into_iter()
      .map(map_document_review)
      .collect::<Result<Vec<_>>>()?,
    total_count: connection.total_count,
    has_more: connection.has_more,
  })
}

pub(crate) async fn document_reviews(
  ctx: &Context<'_>,
  workspace_id: WorkspaceId,
  filter: Option<DocumentReviewListFilterInput>,
  limit: Option<i32>,
  offset: Option<i32>,
) -> Result<DocumentReviewConnectionObjectType> {
  let (state, session) = require_session(ctx).await?;
  let filter = filter.unwrap_or_default();
  let domain_filter = automation::DocumentReviewListFilter {
    role: filter.role.map(Into::into),
    states: filter.states.unwrap_or_default().into_iter().map(Into::into).collect(),
    search: filter.search,
    ..Default::default()
  };
  let page = myoxus_domain::repositories::PageRequest {
    limit: i64::from(limit.unwrap_or(25)).clamp(1, 100),
    offset: i64::from(offset.unwrap_or(0)).max(0),
  };
  let connection = crate::graphql::auth::workspace_automation::service(&state)?
    .list_document_reviews(session.user.id, workspace_id, domain_filter, page)
    .await
    .map_err(crate::graphql::auth::workspace_automation::map_workspace_automation_error)?;
  Ok(DocumentReviewConnectionObjectType {
    active_review: None,
    items: connection
      .items
      .into_iter()
      .map(map_document_review)
      .collect::<Result<Vec<_>>>()?,
    total_count: connection.total_count,
    has_more: connection.has_more,
  })
}

pub(crate) async fn decide_document_review(
  ctx: &Context<'_>,
  input: DecideDocumentReviewInput,
) -> Result<DocumentReviewObjectType> {
  let (state, session) = require_session(ctx).await?;
  let reason = input
    .reason
    .map(|value| value.trim().to_string())
    .filter(|value| !value.is_empty());
  let note = input
    .note
    .map(|value| value.trim().to_string())
    .filter(|value| !value.is_empty());
  let decision = match (input.decision, reason, note) {
    (DocumentReviewDecisionKindType::Approve, Some(reason), Some(note)) if reason != note => {
      return Err(map_gql_error(AuthError::InvalidInput(
        "conflicting approval note and reason".into(),
      )));
    }
    (DocumentReviewDecisionKindType::Approve, reason, note) => {
      automation::DocumentReviewDecision::Approve { note: note.or(reason) }
    }
    (DocumentReviewDecisionKindType::RequestChanges, Some(reason), None) => {
      automation::DocumentReviewDecision::RequestChanges { reason }
    }
    _ => {
      return Err(map_gql_error(AuthError::InvalidInput(
        "decision reason does not match its kind".into(),
      )));
    }
  };
  let view = crate::graphql::auth::workspace_automation::service(&state)?
    .decide_document_review(
      session.user.id,
      automation::DocumentReviewDecisionInput {
        run_id: parse_uuid_id(&input.run_id, "runId")?,
        wait_id: input.wait_id,
        request_id: parse_uuid_id(&input.request_id, "requestId")?,
        expected_document_revision: input.expected_document_revision,
        expected_task_edit_revision: input.expected_task_edit_revision,
        expected_status_edit_revision: input.expected_status_edit_revision,
        decision,
      },
    )
    .await
    .map_err(crate::graphql::auth::workspace_automation::map_workspace_automation_error)?;
  map_document_review(view)
}

pub(crate) async fn stop_document_review(
  ctx: &Context<'_>,
  input: DocumentReviewRunInput,
) -> Result<DocumentReviewObjectType> {
  let (state, session) = require_session(ctx).await?;
  let service = crate::graphql::auth::workspace_automation::service(&state)?;
  let run_id = parse_uuid_id(&input.run_id, "runId")?;
  // Verify the product origin before invoking the shared native run control.
  service
    .get_document_review(session.user.id, run_id)
    .await
    .map_err(crate::graphql::auth::workspace_automation::map_workspace_automation_error)?
    .ok_or_else(|| Error::new("Document review unavailable"))?;
  service
    .stop_run(session.user.id, run_id)
    .await
    .map_err(crate::graphql::auth::workspace_automation::map_workspace_automation_error)?;
  service
    .get_document_review(session.user.id, run_id)
    .await
    .map_err(crate::graphql::auth::workspace_automation::map_workspace_automation_error)?
    .ok_or_else(|| Error::new("Document review unavailable"))
    .and_then(map_document_review)
}

pub(crate) async fn retry_document_review(
  ctx: &Context<'_>,
  input: DocumentReviewRunInput,
) -> Result<DocumentReviewObjectType> {
  let (state, session) = require_session(ctx).await?;
  let service = crate::graphql::auth::workspace_automation::service(&state)?;
  let run_id = parse_uuid_id(&input.run_id, "runId")?;
  service
    .get_document_review(session.user.id, run_id)
    .await
    .map_err(crate::graphql::auth::workspace_automation::map_workspace_automation_error)?
    .ok_or_else(|| Error::new("Document review unavailable"))?;
  service
    .retry_run(session.user.id, run_id)
    .await
    .map_err(crate::graphql::auth::workspace_automation::map_workspace_automation_error)?;
  service
    .get_document_review(session.user.id, run_id)
    .await
    .map_err(crate::graphql::auth::workspace_automation::map_workspace_automation_error)?
    .ok_or_else(|| Error::new("Document review unavailable"))
    .and_then(map_document_review)
}
