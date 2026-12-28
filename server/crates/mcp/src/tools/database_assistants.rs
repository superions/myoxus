// SPDX-License-Identifier: AGPL-3.0-or-later
//! Bounded assistant package reads and execution adapters across all 6 native
//! Database / Task Container assistants:
//! - `project_creation` (confirmed via `database_create`)
//! - `context_documents`
//! - `document_review`
//! - `task_handover`
//! - `task_maintenance` (including explicit correction confirmation)
//! - `task_preparation`

use std::collections::BTreeMap;
use std::str::FromStr;

use myoxus_application::mcp::phase6_database::{
  AssistantExecuteInput, AssistantKindDto, McpPhase6DatabaseError, McpPhase6DatabaseServices,
};
use myoxus_domain::assistant_package::{
  AssistantNativeAction, AssistantPackageContext, AssistantPackageDescriptor, AssistantPackageIdentity,
  AssistantPreparedProject, AssistantValue, ContextDocumentTarget,
};
use myoxus_domain::permission::{DocAction, WorkspaceAction};
use myoxus_domain::workspace_automation::{
  DocumentReviewDecision, DocumentReviewLifecycleState, DocumentReviewListFilter, DocumentReviewListRole,
  TaskCorrectionOutcome,
};

use super::*;

pub(super) fn service(
  state: &McpToolState,
) -> Result<&myoxus_application::workspace::assistant_packages::AssistantPackageService, (i32, String)> {
  state
    .assistant_packages
    .as_deref()
    .ok_or_else(|| (-32002, "assistant packages unavailable".into()))
}

pub(super) fn phase6_service(state: &McpToolState) -> Result<Arc<dyn McpPhase6DatabaseServices>, (i32, String)> {
  state.phase6_database_services.clone().ok_or_else(|| {
    (
      -32002,
      "Phase 6 database assistant services are not configured on this server".to_string(),
    )
  })
}

pub(super) fn map_phase6_error(err: McpPhase6DatabaseError) -> (i32, String) {
  match err {
    McpPhase6DatabaseError::InvalidInput(msg) => (-32602, msg),
    McpPhase6DatabaseError::Forbidden(msg) => (-32003, msg),
    McpPhase6DatabaseError::NotFound(msg) => (-32004, msg),
    McpPhase6DatabaseError::Conflict(msg) => (-32010, msg),
    McpPhase6DatabaseError::Unavailable(msg) => (-32002, msg),
    McpPhase6DatabaseError::Internal(msg) => (-32002, msg),
  }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Confirmation {
  pub request_id: Uuid,
  pub admission_confirmation: Option<String>,
  pub identity: AssistantPackageIdentity,
  pub answers: BTreeMap<String, AssistantValue>,
  pub plan_digest: String,
  pub locale: Option<String>,
  pub client_version: Option<u32>,
}

pub(super) struct PreparedConfirmation {
  pub plan: AssistantPreparedProject,
  pub input: myoxus_application::workspace::ProjectStarterInput,
}

pub(super) fn starter_error(error: myoxus_application::workspace::ProjectStarterError) -> (i32, String) {
  use myoxus_application::workspace::ProjectStarterError;
  match error {
    ProjectStarterError::Database(error) => mcp_database_error(error),
    ProjectStarterError::Auth(_) => (-32004, "Project setup is not authorized or unavailable".into()),
    ProjectStarterError::Conflict => (
      -32010,
      "MIX_ASSISTANT_REQUEST_CONFLICT: Project setup input changed".into(),
    ),
    ProjectStarterError::Gone { .. } => (
      -32010,
      "MIX_ASSISTANT_RESULT_GONE: accepted Project result was deleted".into(),
    ),
  }
}

async fn reviewed_locale(state: &McpToolState, actor: Uuid, requested: Option<&str>) -> Result<String, (i32, String)> {
  if let Some(locale) = requested {
    return Ok(locale.to_string());
  }
  if let Some(users) = &state.users {
    let preferences = users
      .auth
      .get_user_preferences(actor)
      .await
      .map_err(|_| (-32002, "account locale unavailable".into()))?;
    if let Some(locale) = preferences.values.locale {
      return Ok(locale);
    }
  }
  Ok(service(state)?.default_locale().to_string())
}

fn descriptor_kind(descriptor: &AssistantPackageDescriptor) -> Option<AssistantKindDto> {
  if descriptor.contexts.contains(&AssistantPackageContext::ProjectCreation) {
    return Some(AssistantKindDto::ProjectCreation);
  }
  if descriptor
    .contexts
    .contains(&AssistantPackageContext::TaskContainerAssistance)
  {
    if descriptor
      .components
      .iter()
      .any(|c| matches!(c.action, AssistantNativeAction::TaskMaintenance { .. }))
    {
      return Some(AssistantKindDto::TaskMaintenance);
    }
    if descriptor
      .components
      .iter()
      .any(|c| matches!(c.action, AssistantNativeAction::ConfigureTaskPreparation { .. }))
    {
      return Some(AssistantKindDto::TaskPreparation);
    }
    if descriptor
      .components
      .iter()
      .any(|c| matches!(c.action, AssistantNativeAction::TaskHandover { .. }))
    {
      return Some(AssistantKindDto::TaskHandover);
    }
    if descriptor
      .components
      .iter()
      .any(|c| matches!(c.action, AssistantNativeAction::RequestDocumentReview { .. }))
    {
      return Some(AssistantKindDto::DocumentReview);
    }
    if descriptor
      .components
      .iter()
      .any(|c| matches!(c.action, AssistantNativeAction::CreateDocument { .. }))
    {
      return Some(AssistantKindDto::ContextDocuments);
    }
  }
  None
}

fn parse_assistant_kind(params: &Value, default_project: bool) -> Result<AssistantKindDto, (i32, String)> {
  match params.get("assistant_kind") {
    None | Some(Value::Null) if default_project => Ok(AssistantKindDto::ProjectCreation),
    None | Some(Value::Null) => Err((-32602, "Missing required parameter: assistant_kind".into())),
    Some(Value::String(raw)) => AssistantKindDto::parse(raw).ok_or_else(|| {
      (
        -32602,
        "assistant_kind must be one of project_creation, document_review, task_handover, task_maintenance, task_preparation, context_documents".into(),
      )
    }),
    Some(_) => Err((-32602, "assistant_kind must be a string".into())),
  }
}

fn parse_context_target(params: &Value) -> Result<ContextDocumentTarget, (i32, String)> {
  let target = params
    .get("target")
    .and_then(Value::as_object)
    .ok_or_else(|| (-32602, "target must be an object containing database_id".into()))?;
  if target.keys().any(|k| !matches!(k.as_str(), "database_id" | "task_id")) {
    return Err((-32602, "target supports only database_id and optional task_id".into()));
  }
  let target_val = Value::Object(target.clone());
  let database_id = parse_uuid(&target_val, "database_id")?;
  let task_id = parse_optional_uuid(&target_val, "task_id")?;
  Ok(ContextDocumentTarget { database_id, task_id })
}

fn parse_client_version(params: &Value) -> Result<Option<u32>, (i32, String)> {
  match params.get("client_version") {
    None | Some(Value::Null) => Ok(None),
    Some(value) => value
      .as_u64()
      .and_then(|value| u32::try_from(value).ok())
      .filter(|value| *value > 0)
      .map(Some)
      .ok_or_else(|| {
        (
          -32602,
          "client_version must be a positive native document consumer version".into(),
        )
      }),
  }
}

pub(super) async fn canonical_confirmation(
  state: &McpToolState,
  actor: Uuid,
  workspace: Uuid,
  value: Value,
) -> Result<PreparedConfirmation, (i32, String)> {
  if value.to_string().len() > myoxus_domain::assistant_package::ASSISTANT_INPUT_MAX_BYTES {
    return Err((-32602, "assistant confirmation exceeds byte limit".into()));
  }
  let value: Confirmation =
    serde_json::from_value(value).map_err(|_| (-32602, "invalid typed assistant confirmation".into()))?;
  // A confirmed replay cannot consult a subsequently changed account default.
  let locale = value
    .locale
    .ok_or_else(|| (-32602, "confirmation requires its prepared locale".into()))?;
  let input = myoxus_application::workspace::ProjectStarterInput {
    request_id: value.request_id,
    package: value.identity,
    answers: value.answers,
    locale,
    client_version: value.client_version,
    plan_digest: value.plan_digest,
    admission_confirmation: value.admission_confirmation,
  };
  // Accepted native state precedes current offering admission. Transport replay
  // cannot substitute for this durable actor/request/result ownership check.
  if let Some(existing) = state
    .workspace_service
    .get_project_starter_for_input(actor, workspace, &input, service(state)?)
    .await
    .map_err(starter_error)?
  {
    if existing.accepted.fingerprint != input.fingerprint(workspace) {
      return Err(starter_error(
        myoxus_application::workspace::ProjectStarterError::Conflict,
      ));
    }
    return Ok(PreparedConfirmation {
      plan: existing.current_review.unwrap_or(existing.accepted.plan),
      input,
    });
  }
  let plan = service(state)?
    .prepare_project(
      actor,
      workspace,
      &input.package,
      input.answers.clone(),
      &input.locale,
      input.client_version,
    )
    .await
    .map_err(mcp_database_error)?;
  if myoxus_application::workspace::assistant_packages::plan_digest(&plan) != input.plan_digest {
    return Err((-32602, "reviewed assistant plan changed; prepare again".into()));
  }
  Ok(PreparedConfirmation { plan, input })
}

#[tracing::instrument(skip_all)]
pub(super) async fn list(params: &Value, auth: &McpAuthContext, state: &McpToolState) -> Result<Value, (i32, String)> {
  require_mcp_database_scope(auth, false)?;
  super::database::schema_arguments(params, &["workspace_id", "assistant_kind"], state)?;
  let workspace = parse_uuid(params, "workspace_id")?;
  database_services(state)?
    .views
    .assert_workspace_read(auth.user_id, workspace)
    .await
    .map_err(mcp_database_error)?;

  let filter_all = params.get("assistant_kind").and_then(Value::as_str) == Some("all");
  let filter_kind = if filter_all {
    None
  } else {
    Some(parse_assistant_kind(params, true)?)
  };

  let svc = service(state)?;
  let mut descriptors = Vec::new();
  if filter_all || filter_kind == Some(AssistantKindDto::ProjectCreation) {
    descriptors.extend(svc.list(AssistantPackageContext::ProjectCreation));
  }
  if filter_all || filter_kind.is_some_and(|k| k != AssistantKindDto::ProjectCreation) {
    descriptors.extend(svc.list(AssistantPackageContext::TaskContainerAssistance));
  }

  let packages = descriptors
    .into_iter()
    .filter_map(|p| {
      let kind = descriptor_kind(&p)?;
      if filter_kind.is_some_and(|expected| expected != kind) {
        return None;
      }
      Some(json!({
        "assistantKind": kind.as_str(),
        "identity": p.identity,
        "name": p.name,
        "description": p.description,
        "inputs": p.inputs,
      }))
    })
    .collect::<Vec<_>>();
  super::database::bounded_schema_response(json!({"packages": packages}), state, false)
}

#[tracing::instrument(skip_all)]
pub(super) async fn prepare(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  require_mcp_database_scope(auth, false)?;
  super::database::schema_arguments(
    params,
    &[
      "workspace_id",
      "assistant_kind",
      "target",
      "identity",
      "answers",
      "locale",
      "client_version",
      "previous_review_run_id",
    ],
    state,
  )?;
  if params.to_string().len() > myoxus_domain::assistant_package::ASSISTANT_INPUT_MAX_BYTES {
    return Err((-32602, "assistant input exceeds byte limit".into()));
  }
  let workspace = parse_uuid(params, "workspace_id")?;
  let kind = parse_assistant_kind(params, true)?;
  let identity: AssistantPackageIdentity =
    serde_json::from_value(params.get("identity").cloned().unwrap_or(Value::Null))
      .map_err(|_| (-32602, "invalid assistant identity".into()))?;
  let answers: BTreeMap<String, AssistantValue> =
    serde_json::from_value(params.get("answers").cloned().unwrap_or(Value::Null))
      .map_err(|_| (-32602, "invalid typed assistant answers".into()))?;
  let locale = match params.get("locale") {
    None | Some(Value::Null) => None,
    Some(Value::String(locale)) => Some(locale.as_str()),
    Some(_) => return Err((-32602, "locale must be text".into())),
  };
  let locale = reviewed_locale(state, auth.user_id, locale).await?;
  let client_version = parse_client_version(params)?;
  let previous_review_run_id = parse_optional_uuid(params, "previous_review_run_id")?;
  if previous_review_run_id.is_some() && kind != AssistantKindDto::DocumentReview {
    return Err((
      -32602,
      "previous_review_run_id is only supported for assistant_kind 'document_review'".into(),
    ));
  }

  if kind == AssistantKindDto::ProjectCreation {
    if params.get("target").is_some_and(|v| !v.is_null()) {
      return Err((-32602, "project_creation prepare does not accept target".into()));
    }
    let plan = service(state)?
      .prepare_project(auth.user_id, workspace, &identity, answers, &locale, client_version)
      .await
      .map_err(mcp_database_error)?;
    let digest = myoxus_application::workspace::assistant_packages::plan_digest(&plan);
    return super::database::bounded_schema_response(
      json!({"assistantKind": "project_creation", "plan": plan, "planDigest": digest}),
      state,
      false,
    );
  }

  let target = parse_context_target(params)?;
  let client_version = client_version.unwrap_or(1);
  let prepared = phase6_service(state)?
    .prepare_task_container_assistant(
      auth.user_id,
      kind,
      workspace,
      target,
      identity,
      answers,
      locale,
      client_version,
      previous_review_run_id,
    )
    .await
    .map_err(map_phase6_error)?;
  super::database::bounded_schema_response(prepared, state, false)
}

/// Recovery reads the actor's existing native request; it never prepares a new
/// offering or lets API-key transport replay allocate replacement results.
#[tracing::instrument(skip_all)]
pub(super) async fn request_status(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
  stop: bool,
) -> Result<Value, (i32, String)> {
  require_mcp_database_scope(auth, stop)?;
  if stop {
    super::database::schema_arguments(
      params,
      &["workspace_id", "assistant_kind", "request_id", "run_id"],
      state,
    )?;
  } else {
    super::database::schema_arguments(
      params,
      &["workspace_id", "assistant_kind", "request_id", "run_id", "database_id"],
      state,
    )?;
  }
  let workspace = parse_uuid(params, "workspace_id")?;
  let kind = parse_assistant_kind(params, true)?;
  let request_id = parse_optional_uuid(params, "request_id")?;
  let run_id = parse_optional_uuid(params, "run_id")?;
  let database_id = parse_optional_uuid(params, "database_id")?;

  if kind == AssistantKindDto::ProjectCreation {
    let request = request_id.ok_or_else(|| (-32602, "Missing required parameter: request_id".into()))?;
    let result = if stop {
      Some(
        state
          .workspace_service
          .stop_project_starter(auth.user_id, workspace, request, service(state)?)
          .await
          .map_err(starter_error)?,
      )
    } else {
      state
        .workspace_service
        .get_project_starter(auth.user_id, workspace, request, service(state)?)
        .await
        .map_err(starter_error)?
    };
    let setup = result.map(|outcome| {
      use myoxus_application::workspace::ProjectStarterStatus;
      let status = match outcome.status {
        ProjectStarterStatus::Ready => "ready",
        ProjectStarterStatus::Pending => "pending",
        ProjectStarterStatus::StopRequested => "stopRequested",
        ProjectStarterStatus::Stopped => "stopped",
        ProjectStarterStatus::ReReviewRequired => "reReviewRequired",
        ProjectStarterStatus::Unavailable => "unavailable",
      };
      let documents = outcome
        .documents
        .into_iter()
        .map(|document| {
          json!({
            "componentId": document.component_id,
            "reservedDocumentId": document.reserved_document_id,
            "externalId": document.external_id,
            "created": document.created,
            "placed": document.placed,
          })
        })
        .collect::<Vec<_>>();
      json!({
        "requestId": outcome.accepted.request_id,
        "status": status,
        "documents": documents,
        "folderId": outcome.accepted.ids.folder_id,
        "placementComplete": outcome.accepted.progress.placement_complete,
        "reservedDatabaseId": outcome.accepted.ids.database_id,
        "acceptedPlan": outcome.accepted.plan,
        "currentReview": outcome.current_review,
        "database": outcome.database,
        "reasonCode": outcome.reason_code,
      })
    });
    return super::database::bounded_schema_response(json!({"setup": setup}), state, stop);
  }

  let setup = if stop {
    phase6_service(state)?
      .stop_task_container_assistant(auth.user_id, kind, workspace, request_id, run_id)
      .await
      .map_err(map_phase6_error)?
  } else {
    phase6_service(state)?
      .status_task_container_assistant(auth.user_id, kind, workspace, request_id, run_id, database_id)
      .await
      .map_err(map_phase6_error)?
  };
  super::database::bounded_schema_response(json!({"setup": setup}), state, stop)
}

/// Executes a non-`project_creation` assistant write action (`start`, `decide`,
/// `confirm_corrections`, `configure`) with required idempotency and live ACL checks.
#[tracing::instrument(skip_all)]
pub(super) async fn execute(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  require_mcp_database_scope(auth, true)?;
  crate::idempotency::validate_required_key(params)?;
  super::database::schema_arguments(
    params,
    &[
      "workspace_id",
      "assistant_kind",
      "action",
      "target",
      "request_id",
      "run_id",
      "wait_id",
      "identity",
      "answers",
      "locale",
      "client_version",
      "plan_digest",
      "admission_confirmation",
      "proposal_digest",
      "outcome",
      "decision",
      "reason",
      "note",
      "previous_review_run_id",
      "expected_document_revision",
      "expected_task_edit_revision",
      "expected_status_edit_revision",
      "rule_id",
      "expected_execution_revision",
      "enabled",
      "idempotency_key",
    ],
    state,
  )?;
  if params.to_string().len() > myoxus_domain::assistant_package::ASSISTANT_INPUT_MAX_BYTES {
    return Err((-32602, "assistant execute input exceeds byte limit".into()));
  }
  let workspace_id = parse_uuid(params, "workspace_id")?;
  let kind = parse_assistant_kind(params, false)?;
  if kind == AssistantKindDto::ProjectCreation {
    return Err((
      -32602,
      "Confirm project_creation plans via database_create with assistant_confirmation".into(),
    ));
  }
  let action = required_string(params, "action")?;

  // Live workspace write authorization precedes both execution and replay.
  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::CreateDoc).await?;

  let input = parse_execute_input(params, kind, &action, workspace_id)?;
  let mut semantic = params.clone();
  if let Some(obj) = semantic.as_object_mut() {
    obj.remove("idempotency_key");
  }

  let guard =
    match begin_mcp_idempotency_with_payload("database_assistant_execute", params, Some(&semantic), auth, state).await?
    {
      Ok(guard) => guard,
      Err(replay) => return Ok(replay),
    };

  let result = phase6_service(state)?
    .execute_task_container_assistant(auth.user_id, input)
    .await
    .map_err(map_phase6_error)
    .and_then(|value| super::database::bounded_schema_response(value, state, true));
  finish_or_abort_mcp_write(guard, state, auth, result).await
}

fn parse_execute_input(
  params: &Value,
  kind: AssistantKindDto,
  action: &str,
  workspace_id: Uuid,
) -> Result<AssistantExecuteInput, (i32, String)> {
  match (kind, action) {
    (AssistantKindDto::ContextDocuments, "start") => {
      let target = parse_context_target(params)?;
      let request_id = parse_uuid(params, "request_id")?;
      let package: AssistantPackageIdentity =
        serde_json::from_value(params.get("identity").cloned().unwrap_or(Value::Null))
          .map_err(|_| (-32602, "invalid assistant identity".into()))?;
      let answers: BTreeMap<String, AssistantValue> =
        serde_json::from_value(params.get("answers").cloned().unwrap_or(Value::Null))
          .map_err(|_| (-32602, "invalid typed assistant answers".into()))?;
      let locale = required_string(params, "locale")?;
      let client_version = parse_client_version(params)?.unwrap_or(1);
      let plan_digest = required_string(params, "plan_digest")?;
      let admission_confirmation = parse_optional_string(params, "admission_confirmation")?;
      Ok(AssistantExecuteInput::StartContextDocuments {
        workspace_id,
        target,
        request_id,
        package,
        answers,
        locale,
        client_version,
        plan_digest,
        admission_confirmation,
      })
    }
    (AssistantKindDto::DocumentReview, "start") => {
      let target = parse_context_target(params)?;
      let request_id = parse_uuid(params, "request_id")?;
      let package: AssistantPackageIdentity =
        serde_json::from_value(params.get("identity").cloned().unwrap_or(Value::Null))
          .map_err(|_| (-32602, "invalid assistant identity".into()))?;
      let answers: BTreeMap<String, AssistantValue> =
        serde_json::from_value(params.get("answers").cloned().unwrap_or(Value::Null))
          .map_err(|_| (-32602, "invalid typed assistant answers".into()))?;
      let locale = required_string(params, "locale")?;
      let client_version = parse_client_version(params)?.unwrap_or(1);
      let plan_digest = required_string(params, "plan_digest")?;
      let previous_review_run_id = parse_optional_uuid(params, "previous_review_run_id")?;
      Ok(AssistantExecuteInput::StartDocumentReview {
        workspace_id,
        target,
        request_id,
        package,
        answers,
        locale,
        client_version,
        plan_digest,
        previous_review_run_id,
      })
    }
    (AssistantKindDto::DocumentReview, "decide") => {
      let run_id = parse_uuid(params, "run_id")?;
      let wait_id = required_string(params, "wait_id")?;
      let request_id = parse_uuid(params, "request_id")?;
      let expected_document_revision = required_string(params, "expected_document_revision")?;
      let expected_task_edit_revision = params
        .get("expected_task_edit_revision")
        .and_then(Value::as_i64)
        .filter(|v| *v >= 0)
        .ok_or_else(|| {
          (
            -32602,
            "expected_task_edit_revision must be a non-negative integer".into(),
          )
        })?;
      let expected_status_edit_revision = params
        .get("expected_status_edit_revision")
        .and_then(Value::as_i64)
        .filter(|v| *v >= 0)
        .ok_or_else(|| {
          (
            -32602,
            "expected_status_edit_revision must be a non-negative integer".into(),
          )
        })?;
      let decision_raw = required_string(params, "decision")?;
      let reason = parse_optional_string(params, "reason")?;
      let note = parse_optional_string(params, "note")?;
      let decision = match decision_raw.as_str() {
        "approve" => {
          if let (Some(r), Some(n)) = (&reason, &note)
            && r.trim() != n.trim()
          {
            return Err((
              -32602,
              "approve accepts either note or reason (not conflicting values)".into(),
            ));
          }
          DocumentReviewDecision::Approve { note: note.or(reason) }
        }
        "request_changes" => {
          if note.is_some() {
            return Err((-32602, "request_changes requires reason, not note".into()));
          }
          let Some(reason) = reason else {
            return Err((-32602, "request_changes requires a non-empty reason".into()));
          };
          DocumentReviewDecision::RequestChanges { reason }
        }
        _ => {
          return Err((
            -32602,
            "decision must be approve (optional note/reason) or request_changes (with reason)".into(),
          ));
        }
      };
      Ok(AssistantExecuteInput::DecideDocumentReview {
        workspace_id,
        run_id,
        wait_id,
        request_id,
        expected_document_revision,
        expected_task_edit_revision,
        expected_status_edit_revision,
        decision,
      })
    }
    (AssistantKindDto::TaskHandover, "start") => {
      let target = parse_context_target(params)?;
      let request_id = parse_uuid(params, "request_id")?;
      let package: AssistantPackageIdentity =
        serde_json::from_value(params.get("identity").cloned().unwrap_or(Value::Null))
          .map_err(|_| (-32602, "invalid assistant identity".into()))?;
      let answers: BTreeMap<String, AssistantValue> =
        serde_json::from_value(params.get("answers").cloned().unwrap_or(Value::Null))
          .map_err(|_| (-32602, "invalid typed assistant answers".into()))?;
      let locale = required_string(params, "locale")?;
      let client_version = parse_client_version(params)?.unwrap_or(1);
      let plan_digest = required_string(params, "plan_digest")?;
      Ok(AssistantExecuteInput::StartTaskHandover {
        workspace_id,
        target,
        request_id,
        package,
        answers,
        locale,
        client_version,
        plan_digest,
      })
    }
    (AssistantKindDto::TaskMaintenance, "start") => {
      let target = parse_context_target(params)?;
      let request_id = parse_uuid(params, "request_id")?;
      let package: AssistantPackageIdentity =
        serde_json::from_value(params.get("identity").cloned().unwrap_or(Value::Null))
          .map_err(|_| (-32602, "invalid assistant identity".into()))?;
      let answers: BTreeMap<String, AssistantValue> =
        serde_json::from_value(params.get("answers").cloned().unwrap_or(Value::Null))
          .map_err(|_| (-32602, "invalid typed assistant answers".into()))?;
      let locale = required_string(params, "locale")?;
      let client_version = parse_client_version(params)?.unwrap_or(1);
      let plan_digest = required_string(params, "plan_digest")?;
      Ok(AssistantExecuteInput::StartTaskMaintenance {
        workspace_id,
        target,
        request_id,
        package,
        answers,
        locale,
        client_version,
        plan_digest,
      })
    }
    (AssistantKindDto::TaskMaintenance, "confirm_corrections") => {
      let run_id = parse_uuid(params, "run_id")?;
      let request_id = parse_uuid(params, "request_id")?;
      let wait_id = required_string(params, "wait_id")?;
      let proposal_digest = required_string(params, "proposal_digest")?;
      let outcome = match required_string(params, "outcome")?.as_str() {
        "apply" => TaskCorrectionOutcome::Apply,
        "decline" => TaskCorrectionOutcome::Decline,
        _ => return Err((-32602, "outcome must be apply or decline".into())),
      };
      Ok(AssistantExecuteInput::ConfirmTaskCorrections {
        workspace_id,
        run_id,
        request_id,
        wait_id,
        proposal_digest,
        outcome,
      })
    }
    (AssistantKindDto::TaskPreparation, "configure") => {
      let target = parse_context_target(params)?;
      let rule_id = parse_optional_uuid(params, "rule_id")?;
      let expected_execution_revision = parse_optional_i64(params, "expected_execution_revision")?;
      let package: AssistantPackageIdentity =
        serde_json::from_value(params.get("identity").cloned().unwrap_or(Value::Null))
          .map_err(|_| (-32602, "invalid assistant identity".into()))?;
      let answers: BTreeMap<String, AssistantValue> =
        serde_json::from_value(params.get("answers").cloned().unwrap_or(Value::Null))
          .map_err(|_| (-32602, "invalid typed assistant answers".into()))?;
      let locale = required_string(params, "locale")?;
      let client_version = parse_client_version(params)?.unwrap_or(1);
      let plan_digest = required_string(params, "plan_digest")?;
      let enabled = params
        .get("enabled")
        .and_then(Value::as_bool)
        .ok_or_else(|| (-32602, "enabled must be a boolean".into()))?;
      Ok(AssistantExecuteInput::ConfigureTaskPreparation {
        workspace_id,
        target,
        rule_id,
        expected_execution_revision,
        package,
        answers,
        locale,
        client_version,
        plan_digest,
        enabled,
      })
    }
    _ => Err((
      -32602,
      format!("Unsupported action '{action}' for assistant_kind '{}'", kind.as_str()),
    )),
  }
}

/// Lists formal document reviews in a workspace or for a single document by `external_id`.
#[tracing::instrument(skip_all)]
pub(super) async fn document_review_list(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  require_mcp_database_scope(auth, false)?;
  super::database::schema_arguments(
    params,
    &[
      "workspace_id",
      "external_id",
      "role",
      "states",
      "search",
      "limit",
      "offset",
    ],
    state,
  )?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;

  let external_id = match params.get("external_id") {
    None | Some(Value::Null) => None,
    Some(Value::String(raw)) => {
      let trimmed = raw.trim();
      if trimmed.is_empty() || trimmed.chars().count() > 256 {
        return Err((
          -32602,
          "external_id must be a non-empty string up to 256 characters".into(),
        ));
      }
      Some(trimmed.to_string())
    }
    Some(_) => return Err((-32602, "external_id must be a string or null".into())),
  };

  let doc_id = if let Some(external_id) = external_id {
    require_mcp_scope(auth, "read:docs")?;
    if params.get("role").is_some_and(|v| !v.is_null())
      || params.get("states").is_some_and(|v| !v.is_null())
      || params.get("search").is_some_and(|v| !v.is_null())
    {
      return Err((
        -32602,
        "external_id cannot be combined with role, states, or search filters".into(),
      ));
    }
    let resolved = resolve_external_document_for_mcp(&state.doc_service, workspace_id, &external_id).await?;
    resolve_doc_in_workspace(&state.doc_service, workspace_id, resolved.internal_id).await?;
    assert_doc_permission(state, auth.user_id, workspace_id, resolved.internal_id, DocAction::Read).await?;
    Some(resolved.internal_id)
  } else {
    None
  };

  let role = match parse_optional_string(params, "role")? {
    None => None,
    Some(raw) => Some(match raw.as_str() {
      "assigned_to_me" => DocumentReviewListRole::AssignedToMe,
      "requested_by_me" => DocumentReviewListRole::RequestedByMe,
      "all" => DocumentReviewListRole::All,
      _ => {
        return Err((
          -32602,
          "role must be one of assigned_to_me, requested_by_me, all".into(),
        ));
      }
    }),
  };

  let states = match params.get("states") {
    None | Some(Value::Null) => Vec::new(),
    Some(Value::Array(items)) => {
      if items.len() > 16 {
        return Err((-32602, "states must contain at most 16 items".into()));
      }
      let mut parsed = Vec::with_capacity(items.len());
      for item in items {
        let raw = item
          .as_str()
          .ok_or_else(|| (-32602, "states items must be strings".into()))?;
        let state_val = DocumentReviewLifecycleState::from_str(raw)
          .map_err(|_| (-32602, format!("invalid review lifecycle state: {raw}")))?;
        parsed.push(state_val);
      }
      parsed
    }
    Some(_) => return Err((-32602, "states must be an array of review lifecycle states".into())),
  };

  let search = match params.get("search") {
    None | Some(Value::Null) => None,
    Some(Value::String(raw)) => {
      if raw.chars().count() > 256 {
        return Err((-32602, "search must be at most 256 characters".into()));
      }
      let trimmed = raw.trim();
      (!trimmed.is_empty()).then(|| trimmed.to_string())
    }
    Some(_) => return Err((-32602, "search must be a string or null".into())),
  };
  let limit = match parse_optional_i64(params, "limit")? {
    None => 25,
    Some(v) if (1..=100).contains(&v) => v,
    Some(_) => return Err((-32602, "limit must be between 1 and 100".into())),
  };
  let offset = match parse_optional_i64(params, "offset")? {
    None => 0,
    Some(v) if (0..=100_000).contains(&v) => v,
    Some(_) => return Err((-32602, "offset must be between 0 and 100000".into())),
  };

  let value = phase6_service(state)?
    .document_review_list(
      auth.user_id,
      workspace_id,
      doc_id,
      DocumentReviewListFilter {
        role,
        states,
        search,
        ..Default::default()
      },
      limit,
      offset,
    )
    .await
    .map_err(map_phase6_error)?;
  super::database::bounded_schema_response(value, state, false)
}

/// Runs read-only pre-flight checks for requesting a formal document review.
#[tracing::instrument(skip_all)]
pub(super) async fn document_review_preflight(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  require_mcp_scope(auth, "read:docs")?;
  super::database::schema_arguments(params, &["workspace_id", "external_id", "reviewer_id"], state)?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;

  let external_id = required_string(params, "external_id")?;
  if external_id.chars().count() > 256 {
    return Err((-32602, "external_id must be at most 256 characters".into()));
  }
  let resolved = resolve_external_document_for_mcp(&state.doc_service, workspace_id, &external_id).await?;
  resolve_doc_in_workspace(&state.doc_service, workspace_id, resolved.internal_id).await?;
  assert_doc_permission(state, auth.user_id, workspace_id, resolved.internal_id, DocAction::Read).await?;
  let reviewer_id = parse_optional_uuid(params, "reviewer_id")?;

  let value = phase6_service(state)?
    .document_review_preflight(auth.user_id, workspace_id, resolved.internal_id, reviewer_id)
    .await
    .map_err(map_phase6_error)?;
  super::database::bounded_schema_response(value, state, false)
}
