// SPDX-License-Identifier: AGPL-3.0-or-later
//! Concrete `McpPhase6DatabaseServices` implementation backed by `ApiState`.
//!
//! Bridges `myoxus-mcp` Phase 6 database tools (`MCP-FC-20`) to the
//! authoritative application services and live WebSocket sync broadcast without
//! exposing SQLx or API state internals to the MCP crate.

use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{NaiveDate, NaiveDateTime, Weekday};
use myoxus_application::database::editing::rules::rich_text_value_from_document;
use myoxus_application::database::{
  DatabaseLimits, DatabaseServiceError, DatabaseServices, ERR_BULK_CONFLICT, ERR_CELL_CONFLICT, ERR_DATABASE_CONFLICT,
  ERR_FIELD_CONFLICT, ERR_FORBIDDEN, ERR_NOT_FOUND, ERR_REMINDER_NOT_FOUND, ERR_ROW_CONFLICT,
  ERR_ROW_TEMPLATE_FORBIDDEN, ERR_ROW_TEMPLATE_NOT_FOUND, ERR_STORAGE, ERR_VIEW_CONFLICT,
};
use myoxus_application::mcp::phase6_database::{
  AssistantExecuteInput, AssistantKindDto, McpPhase6DatabaseError, McpPhase6DatabaseResult, McpPhase6DatabaseServices,
  RecurrenceOccurrenceDto, RecurrenceRuleDto, RecurrenceRuleInputDto, RecurrenceValueDto, RecurrenceValueInputDto,
  TaskRecurrenceConfigureInput, TaskRecurrenceControlAction, TaskRecurrenceControlInput, TaskRecurrenceMemberDto,
  TaskRecurrenceRecipeDto, TaskRecurrenceRecipeInputDto, TaskRecurrenceViewDto,
};
use myoxus_application::recurrence::TaskRecurrenceService;
use myoxus_application::workspace::assistant_packages::{AssistantPackageService, context_documents_digest};
use myoxus_application::workspace::{
  ContextDocumentStarterInput, ContextDocumentStarterOutcome, ProjectStarterError, ProjectStarterStatus,
};
use myoxus_application::workspace_automation::{
  ERR_AUTOMATION_ACTION_INVALID, ERR_AUTOMATION_FORBIDDEN, ERR_AUTOMATION_IDEMPOTENCY_CONFLICT,
  ERR_AUTOMATION_NOT_FOUND, ERR_AUTOMATION_RUN_NOT_RETRYABLE, ERR_AUTOMATION_TRIGGER_INVALID,
  WorkspaceAutomationService, WorkspaceAutomationServiceError,
};
use myoxus_domain::assistant_package::{
  AssistantPackageIdentity, AssistantPreparedContextDocuments, AssistantValue, ContextDocumentTarget,
};
use myoxus_domain::database::{DatabaseBulkCellIntent, DatabaseRowRecord};
use myoxus_domain::recurrence::{
  ConfigureTaskRecurrence, TaskRecurrenceChange, TaskRecurrenceControl, TaskRecurrenceMember, TaskRecurrenceRead,
  TaskRecurrenceRecipe, TaskRecurrenceSkip,
};
use myoxus_domain::scheduling::{
  AdmissionZone, MonthDay, Occurrence, RecurrenceRule, RecurrenceSelector, RelativeInterval, RelativeUnit,
  ScheduleLifecycle, ScheduleRule, ScheduleValue,
};
use myoxus_domain::workspace_automation::{
  DocumentReviewDecision, DocumentReviewDecisionInput, DocumentReviewStartInput, DocumentReviewView,
  PreparedDocumentReview, PreparedTaskHandover, PreparedTaskMaintenance, PreparedTaskPreparation,
  TaskCorrectionConfirmationInput, TaskCorrectionOutcome, TaskHandoverStartInput, TaskHandoverView,
  TaskMaintenanceStartInput, TaskMaintenanceView, TaskPreparationConfigurationInput, WorkspaceAutomation,
  WorkspaceAutomationActionConfig, WorkspaceAutomationRun,
};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::state::ApiState;

pub(crate) fn build_phase6_database_services(state: &ApiState) -> Arc<dyn McpPhase6DatabaseServices> {
  Arc::new(ApiMcpPhase6DatabaseServices { state: state.clone() })
}

struct ApiMcpPhase6DatabaseServices {
  state: ApiState,
}

impl ApiMcpPhase6DatabaseServices {
  fn database_services(&self) -> McpPhase6DatabaseResult<Arc<DatabaseServices>> {
    self
      .state
      .database_services()
      .ok_or_else(|| McpPhase6DatabaseError::Unavailable("Database services are not enabled".to_string()))
  }

  fn recurrence_service(&self) -> McpPhase6DatabaseResult<Arc<TaskRecurrenceService>> {
    self
      .state
      .task_recurrence_service()
      .ok_or_else(|| McpPhase6DatabaseError::Unavailable("Task recurrence service is not enabled".to_string()))
  }

  fn automation_service(&self) -> McpPhase6DatabaseResult<Arc<WorkspaceAutomationService>> {
    self
      .state
      .workspace_automation_service()
      .ok_or_else(|| McpPhase6DatabaseError::Unavailable("Workspace automation service is not enabled".to_string()))
  }

  fn assistant_packages(&self) -> McpPhase6DatabaseResult<Arc<AssistantPackageService>> {
    self
      .state
      .assistant_packages()
      .ok_or_else(|| McpPhase6DatabaseError::Unavailable("Assistant packages are not enabled".to_string()))
  }
}

#[async_trait]
impl McpPhase6DatabaseServices for ApiMcpPhase6DatabaseServices {
  #[tracing::instrument(skip_all)]
  async fn create_row_content_document(
    &self,
    actor_id: Uuid,
    database_id: Uuid,
    row_id: Uuid,
    expected_edit_revision: i64,
  ) -> McpPhase6DatabaseResult<DatabaseRowRecord> {
    let services = self.database_services()?;
    let database = services
      .definition
      .get_database(actor_id, database_id)
      .await
      .map_err(map_db_error)?;
    let (record, sync_updates) = services
      .editing
      .create_row_content_document_with_sync_updates(actor_id, database_id, row_id, expected_edit_revision)
      .await
      .map_err(map_db_error)?;
    let content_document_id = record
      .row
      .content_document_id
      .ok_or_else(|| McpPhase6DatabaseError::Internal("created Row content document missing document id".into()))?;
    crate::websocket::broadcast_server_workspace_doc_update(
      &self.state,
      database.database.workspace_id,
      content_document_id,
      &sync_updates.document,
      actor_id,
    )
    .await;
    crate::websocket::broadcast_server_workspace_doc_update(
      &self.state,
      database.database.workspace_id,
      database.database.workspace_id,
      &sync_updates.workspace_root,
      actor_id,
    )
    .await;
    Ok(record)
  }

  #[tracing::instrument(skip_all)]
  async fn task_recurrence_list(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    series_id: Option<Uuid>,
    row_id: Option<Uuid>,
    after: Option<Uuid>,
    first: u32,
  ) -> McpPhase6DatabaseResult<Vec<TaskRecurrenceViewDto>> {
    if series_id.is_some() && row_id.is_some() {
      return Err(McpPhase6DatabaseError::InvalidInput(
        "Provide at most one of series_id or row_id".into(),
      ));
    }
    let service = self.recurrence_service()?;
    let views = if let Some(series_id) = series_id {
      service
        .read(actor_id, workspace_id, series_id)
        .await
        .map_err(map_db_error)?
        .into_iter()
        .collect()
    } else if let Some(row_id) = row_id {
      service
        .for_row(actor_id, workspace_id, row_id)
        .await
        .map_err(map_db_error)?
        .into_iter()
        .collect()
    } else {
      let first = first.clamp(1, 50);
      service
        .list(actor_id, workspace_id, after, first)
        .await
        .map_err(map_db_error)?
    };
    views.into_iter().map(project_recurrence_view).collect()
  }

  #[tracing::instrument(skip_all)]
  async fn task_recurrence_configure(
    &self,
    actor_id: Uuid,
    input: TaskRecurrenceConfigureInput,
  ) -> McpPhase6DatabaseResult<TaskRecurrenceViewDto> {
    let service = self.recurrence_service()?;
    let (rule, zone) = parse_recurrence_rule(input.rule)?;
    let recipe = parse_recurrence_recipe(input.recipe)?;
    let activation = service
      .configure(ConfigureTaskRecurrence {
        workspace_id: input.workspace_id,
        actor_id,
        database_id: input.database_id,
        row_id: input.row_id,
        expected_row_revision: input.expected_row_revision,
        expected_due_revision: input.expected_due_revision,
        rule,
        zone,
        recipe,
      })
      .await
      .map_err(map_db_error)?;
    let view = service
      .read(actor_id, input.workspace_id, activation.series.id)
      .await
      .map_err(map_db_error)?
      .ok_or_else(|| McpPhase6DatabaseError::NotFound("Configured Task recurrence series not found".into()))?;
    project_recurrence_view(view)
  }

  #[tracing::instrument(skip_all)]
  async fn task_recurrence_control(
    &self,
    actor_id: Uuid,
    input: TaskRecurrenceControlInput,
  ) -> McpPhase6DatabaseResult<TaskRecurrenceViewDto> {
    let service = self.recurrence_service()?;
    let view = match input.action {
      TaskRecurrenceControlAction::Pause => service
        .control(TaskRecurrenceControl {
          workspace_id: input.workspace_id,
          series_id: input.series_id,
          actor_id,
          expected_revision: input.expected_revision,
          change: TaskRecurrenceChange::Pause,
        })
        .await
        .map_err(map_db_error)?,
      TaskRecurrenceControlAction::Resume => service
        .control(TaskRecurrenceControl {
          workspace_id: input.workspace_id,
          series_id: input.series_id,
          actor_id,
          expected_revision: input.expected_revision,
          change: TaskRecurrenceChange::Resume,
        })
        .await
        .map_err(map_db_error)?,
      TaskRecurrenceControlAction::End => service
        .control(TaskRecurrenceControl {
          workspace_id: input.workspace_id,
          series_id: input.series_id,
          actor_id,
          expected_revision: input.expected_revision,
          change: TaskRecurrenceChange::End,
        })
        .await
        .map_err(map_db_error)?,
      TaskRecurrenceControlAction::Skip {
        member_id,
        expected_row_revision,
        expected_status_revision,
      } => service
        .skip(TaskRecurrenceSkip {
          workspace_id: input.workspace_id,
          series_id: input.series_id,
          member_id,
          actor_id,
          expected_revision: input.expected_revision,
          expected_row_revision,
          expected_status_revision,
        })
        .await
        .map_err(map_db_error)?,
    };
    project_recurrence_view(view)
  }

  #[tracing::instrument(skip_all)]
  async fn prepare_task_container_assistant(
    &self,
    actor_id: Uuid,
    kind: AssistantKindDto,
    workspace_id: Uuid,
    target: ContextDocumentTarget,
    identity: AssistantPackageIdentity,
    answers: BTreeMap<String, AssistantValue>,
    locale: String,
    client_version: u32,
    previous_review_run_id: Option<Uuid>,
  ) -> McpPhase6DatabaseResult<Value> {
    match kind {
      AssistantKindDto::ProjectCreation => Err(McpPhase6DatabaseError::InvalidInput(
        "project_creation preparation uses the direct project assistant path".into(),
      )),
      AssistantKindDto::ContextDocuments => {
        let packages = self.assistant_packages()?;
        let prepared = packages
          .prepare_context_documents(
            actor_id,
            workspace_id,
            target,
            &identity,
            answers,
            &locale,
            client_version,
            self.state.auth(),
          )
          .await
          .map_err(map_db_error)?;
        Ok(json!({
          "assistantKind": "context_documents",
          "plan": project_prepared_context_documents(&prepared.plan, Some(&prepared.context)),
          "planDigest": prepared.plan_digest,
        }))
      }
      AssistantKindDto::DocumentReview => {
        let automation = self.automation_service()?;
        let plan = automation
          .prepare_document_review(
            actor_id,
            workspace_id,
            target,
            &identity,
            answers,
            &locale,
            client_version,
            previous_review_run_id,
          )
          .await
          .map_err(map_automation_error)?;
        let digest = myoxus_application::workspace_automation::review::document_review_digest(&plan)
          .map_err(map_automation_error)?;
        Ok(json!({
          "assistantKind": "document_review",
          "plan": project_prepared_document_review(&plan),
          "planDigest": digest,
        }))
      }
      AssistantKindDto::TaskHandover => {
        let automation = self.automation_service()?;
        let plan = automation
          .prepare_task_handover(
            actor_id,
            workspace_id,
            target,
            &identity,
            answers,
            &locale,
            client_version,
          )
          .await
          .map_err(map_automation_error)?;
        let digest = myoxus_application::workspace_automation::handover::task_handover_digest(&plan)
          .map_err(map_automation_error)?;
        Ok(json!({
          "assistantKind": "task_handover",
          "plan": project_prepared_task_handover(&plan),
          "planDigest": digest,
        }))
      }
      AssistantKindDto::TaskMaintenance => {
        let automation = self.automation_service()?;
        let plan = automation
          .prepare_task_maintenance(
            actor_id,
            workspace_id,
            target,
            &identity,
            answers,
            &locale,
            client_version,
          )
          .await
          .map_err(map_automation_error)?;
        let digest = myoxus_application::workspace_automation::maintenance::task_maintenance_digest(&plan)
          .map_err(map_automation_error)?;
        Ok(json!({
          "assistantKind": "task_maintenance",
          "plan": project_prepared_task_maintenance(&plan),
          "planDigest": digest,
        }))
      }
      AssistantKindDto::TaskPreparation => {
        let automation = self.automation_service()?;
        let plan = automation
          .prepare_task_preparation(
            actor_id,
            workspace_id,
            target,
            &identity,
            answers,
            &locale,
            client_version,
          )
          .await
          .map_err(map_automation_error)?;
        let digest = myoxus_application::workspace_automation::task_preparation::task_preparation_digest(&plan)
          .map_err(map_automation_error)?;
        Ok(json!({
          "assistantKind": "task_preparation",
          "plan": project_prepared_task_preparation(&plan),
          "planDigest": digest,
        }))
      }
    }
  }

  #[tracing::instrument(skip_all)]
  async fn execute_task_container_assistant(
    &self,
    actor_id: Uuid,
    input: AssistantExecuteInput,
  ) -> McpPhase6DatabaseResult<Value> {
    match input {
      AssistantExecuteInput::StartContextDocuments {
        workspace_id,
        target,
        request_id,
        package,
        answers,
        locale,
        client_version,
        plan_digest,
        admission_confirmation,
      } => {
        let packages = self.assistant_packages()?;
        let outcome = self
          .state
          .workspace()
          .create_context_documents(
            actor_id,
            workspace_id,
            target,
            ContextDocumentStarterInput {
              request_id,
              package,
              answers,
              locale,
              client_version,
              plan_digest,
              admission_confirmation,
            },
            &packages,
            self.state.auth(),
          )
          .await
          .map_err(map_starter_error)?;
        Ok(json!({
          "assistantKind": "context_documents",
          "action": "start",
          "result": project_context_documents_outcome(outcome),
        }))
      }
      AssistantExecuteInput::StartDocumentReview {
        workspace_id,
        target,
        request_id,
        package,
        answers,
        locale,
        client_version,
        plan_digest,
        previous_review_run_id,
      } => {
        let automation = self.automation_service()?;
        let view = automation
          .start_document_review(
            actor_id,
            workspace_id,
            target,
            DocumentReviewStartInput {
              request_id,
              package,
              answers,
              locale,
              client_version,
              plan_digest,
              previous_review_run_id,
            },
          )
          .await
          .map_err(map_automation_error)?;
        Ok(json!({
          "assistantKind": "document_review",
          "action": "start",
          "result": project_document_review_view(view)?,
        }))
      }
      AssistantExecuteInput::DecideDocumentReview {
        workspace_id,
        run_id,
        wait_id,
        request_id,
        expected_document_revision,
        expected_task_edit_revision,
        expected_status_edit_revision,
        decision,
      } => {
        let automation = self.automation_service()?;
        let existing = automation
          .get_document_review(actor_id, run_id)
          .await
          .map_err(map_automation_error)?;
        if existing.as_ref().is_none_or(|v| v.run.workspace_id != workspace_id) {
          return Err(McpPhase6DatabaseError::NotFound("Document review run not found".into()));
        }
        let view = automation
          .decide_document_review(
            actor_id,
            DocumentReviewDecisionInput {
              run_id,
              wait_id,
              request_id,
              expected_document_revision,
              expected_task_edit_revision,
              expected_status_edit_revision,
              decision,
            },
          )
          .await
          .map_err(map_automation_error)?;
        Ok(json!({
          "assistantKind": "document_review",
          "action": "decide",
          "result": project_document_review_view(view)?,
        }))
      }
      AssistantExecuteInput::StartTaskHandover {
        workspace_id,
        target,
        request_id,
        package,
        answers,
        locale,
        client_version,
        plan_digest,
      } => {
        let automation = self.automation_service()?;
        let view = automation
          .start_task_handover(
            actor_id,
            workspace_id,
            target,
            TaskHandoverStartInput {
              request_id,
              package,
              answers,
              locale,
              client_version,
              plan_digest,
            },
          )
          .await
          .map_err(map_automation_error)?;
        Ok(json!({
          "assistantKind": "task_handover",
          "action": "start",
          "result": project_task_handover_view(view)?,
        }))
      }
      AssistantExecuteInput::StartTaskMaintenance {
        workspace_id,
        target,
        request_id,
        package,
        answers,
        locale,
        client_version,
        plan_digest,
      } => {
        let automation = self.automation_service()?;
        let view = automation
          .start_task_maintenance(
            actor_id,
            workspace_id,
            target,
            TaskMaintenanceStartInput {
              request_id,
              package,
              answers,
              locale,
              client_version,
              plan_digest,
            },
          )
          .await
          .map_err(map_automation_error)?;
        Ok(json!({
          "assistantKind": "task_maintenance",
          "action": "start",
          "result": project_task_maintenance_view(view)?,
        }))
      }
      AssistantExecuteInput::ConfirmTaskCorrections {
        workspace_id,
        run_id,
        request_id,
        wait_id,
        proposal_digest,
        outcome,
      } => {
        let automation = self.automation_service()?;
        let existing = automation
          .get_task_maintenance(actor_id, run_id)
          .await
          .map_err(map_automation_error)?;
        if existing.as_ref().is_none_or(|v| v.run.workspace_id != workspace_id) {
          return Err(McpPhase6DatabaseError::NotFound(
            "Task maintenance run not found".into(),
          ));
        }
        let db = self.database_services()?;
        db.editing
          .confirm_task_corrections(
            actor_id,
            TaskCorrectionConfirmationInput {
              run_id,
              request_id,
              wait_id,
              proposal_digest,
              outcome,
            },
          )
          .await
          .map_err(map_db_error)?;
        let view = automation
          .get_task_maintenance(actor_id, run_id)
          .await
          .map_err(map_automation_error)?
          .ok_or_else(|| McpPhase6DatabaseError::NotFound("Task maintenance run unavailable".into()))?;
        Ok(json!({
          "assistantKind": "task_maintenance",
          "action": "confirm_corrections",
          "result": project_task_maintenance_view(view)?,
        }))
      }
      AssistantExecuteInput::ConfigureTaskPreparation {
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
      } => {
        let automation = self.automation_service()?;
        let rule = automation
          .configure_task_preparation(
            actor_id,
            workspace_id,
            target,
            TaskPreparationConfigurationInput {
              rule_id,
              expected_execution_revision,
              package,
              answers,
              locale,
              client_version,
              plan_digest,
              enabled,
            },
          )
          .await
          .map_err(map_automation_error)?;
        Ok(json!({
          "assistantKind": "task_preparation",
          "action": "configure",
          "result": project_task_preparation_configuration(rule)?,
        }))
      }
    }
  }

  #[tracing::instrument(skip_all)]
  async fn status_task_container_assistant(
    &self,
    actor_id: Uuid,
    kind: AssistantKindDto,
    workspace_id: Uuid,
    request_id: Option<Uuid>,
    run_id: Option<Uuid>,
    database_id: Option<Uuid>,
  ) -> McpPhase6DatabaseResult<Option<Value>> {
    match kind {
      AssistantKindDto::ProjectCreation => Err(McpPhase6DatabaseError::InvalidInput(
        "project_creation status uses the direct project assistant path".into(),
      )),
      AssistantKindDto::ContextDocuments => {
        let request_id = request_id
          .ok_or_else(|| McpPhase6DatabaseError::InvalidInput("context_documents status requires request_id".into()))?;
        let packages = self.assistant_packages()?;
        let outcome = self
          .state
          .workspace()
          .get_context_documents(actor_id, workspace_id, request_id, &packages, self.state.auth())
          .await
          .map_err(map_starter_error)?;
        Ok(outcome.map(project_context_documents_outcome))
      }
      AssistantKindDto::DocumentReview => {
        let automation = self.automation_service()?;
        let view = if let Some(run_id) = run_id {
          automation
            .get_document_review(actor_id, run_id)
            .await
            .map_err(map_automation_error)?
            .filter(|view| view.run.workspace_id == workspace_id)
        } else if let Some(request_id) = request_id {
          automation
            .get_document_review_request(actor_id, workspace_id, request_id)
            .await
            .map_err(map_automation_error)?
        } else {
          return Err(McpPhase6DatabaseError::InvalidInput(
            "document_review status requires request_id or run_id".into(),
          ));
        };
        view.map(project_document_review_view).transpose()
      }
      AssistantKindDto::TaskHandover => {
        let automation = self.automation_service()?;
        let view = if let Some(run_id) = run_id {
          automation
            .get_task_handover(actor_id, run_id)
            .await
            .map_err(map_automation_error)?
            .filter(|view| view.run.workspace_id == workspace_id)
        } else if let Some(request_id) = request_id {
          automation
            .get_task_handover_request(actor_id, workspace_id, request_id)
            .await
            .map_err(map_automation_error)?
        } else {
          return Err(McpPhase6DatabaseError::InvalidInput(
            "task_handover status requires request_id or run_id".into(),
          ));
        };
        view.map(project_task_handover_view).transpose()
      }
      AssistantKindDto::TaskMaintenance => {
        let automation = self.automation_service()?;
        let view = if let Some(run_id) = run_id {
          automation
            .get_task_maintenance(actor_id, run_id)
            .await
            .map_err(map_automation_error)?
            .filter(|view| view.run.workspace_id == workspace_id)
        } else if let Some(request_id) = request_id {
          automation
            .get_task_maintenance_request(actor_id, workspace_id, request_id)
            .await
            .map_err(map_automation_error)?
        } else {
          return Err(McpPhase6DatabaseError::InvalidInput(
            "task_maintenance status requires request_id or run_id".into(),
          ));
        };
        view.map(project_task_maintenance_view).transpose()
      }
      AssistantKindDto::TaskPreparation => {
        let automation = self.automation_service()?;
        if let Some(run_id) = run_id {
          let view = automation
            .get_task_preparation_run(actor_id, run_id)
            .await
            .map_err(map_automation_error)?
            .filter(|view| view.run.workspace_id == workspace_id);
          Ok(view.map(project_task_preparation_run_view))
        } else if let Some(database_id) = database_id {
          let rule = automation
            .get_task_preparation(actor_id, workspace_id, database_id)
            .await
            .map_err(map_automation_error)?;
          rule.map(project_task_preparation_configuration).transpose()
        } else {
          Err(McpPhase6DatabaseError::InvalidInput(
            "task_preparation status requires database_id or run_id".into(),
          ))
        }
      }
    }
  }

  #[tracing::instrument(skip_all)]
  async fn stop_task_container_assistant(
    &self,
    actor_id: Uuid,
    kind: AssistantKindDto,
    workspace_id: Uuid,
    request_id: Option<Uuid>,
    run_id: Option<Uuid>,
  ) -> McpPhase6DatabaseResult<Option<Value>> {
    match kind {
      AssistantKindDto::ProjectCreation => Err(McpPhase6DatabaseError::InvalidInput(
        "project_creation stop uses the direct project assistant path".into(),
      )),
      AssistantKindDto::ContextDocuments => {
        let request_id = request_id
          .ok_or_else(|| McpPhase6DatabaseError::InvalidInput("context_documents stop requires request_id".into()))?;
        let packages = self.assistant_packages()?;
        let outcome = self
          .state
          .workspace()
          .stop_context_documents(actor_id, workspace_id, request_id, &packages, self.state.auth())
          .await
          .map_err(map_starter_error)?;
        Ok(Some(project_context_documents_outcome(outcome)))
      }
      AssistantKindDto::DocumentReview => {
        let automation = self.automation_service()?;
        let resolved_run_id = if let Some(run_id) = run_id {
          let existing = automation
            .get_document_review(actor_id, run_id)
            .await
            .map_err(map_automation_error)?;
          if existing.as_ref().is_none_or(|v| v.run.workspace_id != workspace_id) {
            return Err(McpPhase6DatabaseError::NotFound("Document review run not found".into()));
          }
          run_id
        } else if let Some(request_id) = request_id {
          automation
            .get_document_review_request(actor_id, workspace_id, request_id)
            .await
            .map_err(map_automation_error)?
            .ok_or_else(|| McpPhase6DatabaseError::NotFound("Document review request not found".into()))?
            .run
            .id
        } else {
          return Err(McpPhase6DatabaseError::InvalidInput(
            "document_review stop requires request_id or run_id".into(),
          ));
        };
        automation
          .stop_run(actor_id, resolved_run_id)
          .await
          .map_err(map_automation_error)?;
        let refreshed = automation
          .get_document_review(actor_id, resolved_run_id)
          .await
          .map_err(map_automation_error)?
          .ok_or_else(|| McpPhase6DatabaseError::NotFound("Document review run not found".into()))?;
        Ok(Some(project_document_review_view(refreshed)?))
      }
      AssistantKindDto::TaskHandover => {
        let automation = self.automation_service()?;
        let resolved_run_id = if let Some(run_id) = run_id {
          let existing = automation
            .get_task_handover(actor_id, run_id)
            .await
            .map_err(map_automation_error)?;
          if existing.as_ref().is_none_or(|v| v.run.workspace_id != workspace_id) {
            return Err(McpPhase6DatabaseError::NotFound("Task handover run not found".into()));
          }
          run_id
        } else if let Some(request_id) = request_id {
          automation
            .get_task_handover_request(actor_id, workspace_id, request_id)
            .await
            .map_err(map_automation_error)?
            .ok_or_else(|| McpPhase6DatabaseError::NotFound("Task handover request not found".into()))?
            .run
            .id
        } else {
          return Err(McpPhase6DatabaseError::InvalidInput(
            "task_handover stop requires request_id or run_id".into(),
          ));
        };
        let view = automation
          .stop_task_handover(actor_id, resolved_run_id)
          .await
          .map_err(map_automation_error)?;
        Ok(Some(project_task_handover_view(view)?))
      }
      AssistantKindDto::TaskMaintenance => {
        let automation = self.automation_service()?;
        let resolved_run_id = if let Some(run_id) = run_id {
          let existing = automation
            .get_task_maintenance(actor_id, run_id)
            .await
            .map_err(map_automation_error)?;
          if existing.as_ref().is_none_or(|v| v.run.workspace_id != workspace_id) {
            return Err(McpPhase6DatabaseError::NotFound(
              "Task maintenance run not found".into(),
            ));
          }
          run_id
        } else if let Some(request_id) = request_id {
          automation
            .get_task_maintenance_request(actor_id, workspace_id, request_id)
            .await
            .map_err(map_automation_error)?
            .ok_or_else(|| McpPhase6DatabaseError::NotFound("Task maintenance request not found".into()))?
            .run
            .id
        } else {
          return Err(McpPhase6DatabaseError::InvalidInput(
            "task_maintenance stop requires request_id or run_id".into(),
          ));
        };
        let view = automation
          .stop_task_maintenance(actor_id, resolved_run_id)
          .await
          .map_err(map_automation_error)?;
        Ok(Some(project_task_maintenance_view(view)?))
      }
      AssistantKindDto::TaskPreparation => {
        let automation = self.automation_service()?;
        let run_id =
          run_id.ok_or_else(|| McpPhase6DatabaseError::InvalidInput("task_preparation stop requires run_id".into()))?;
        let existing = automation
          .get_task_preparation_run(actor_id, run_id)
          .await
          .map_err(map_automation_error)?;
        if existing.as_ref().is_none_or(|v| v.run.workspace_id != workspace_id) {
          return Err(McpPhase6DatabaseError::NotFound(
            "Task preparation run not found".into(),
          ));
        }
        let view = automation
          .stop_task_preparation_run(actor_id, run_id)
          .await
          .map_err(map_automation_error)?;
        Ok(Some(project_task_preparation_run_view(view)))
      }
    }
  }

  #[tracing::instrument(skip_all, fields(%actor_id, %workspace_id, doc_id = ?doc_id))]
  async fn document_review_list(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    doc_id: Option<Uuid>,
    filter: myoxus_domain::workspace_automation::DocumentReviewListFilter,
    limit: i64,
    offset: i64,
  ) -> McpPhase6DatabaseResult<Value> {
    let automation = self.automation_service()?;
    let page = myoxus_domain::repositories::PageRequest {
      limit: limit.clamp(1, 100),
      offset: offset.max(0),
    };
    let connection = if let Some(doc_id) = doc_id {
      automation
        .list_document_reviews_for_document(actor_id, workspace_id, doc_id, page)
        .await
        .map_err(map_automation_error)?
    } else {
      automation
        .list_document_reviews(actor_id, workspace_id, filter, page)
        .await
        .map_err(map_automation_error)?
    };
    let active_review = connection.active_review.map(project_document_review_view).transpose()?;
    let items = connection
      .items
      .into_iter()
      .map(project_document_review_view)
      .collect::<McpPhase6DatabaseResult<Vec<_>>>()?;
    Ok(json!({
      "workspaceId": workspace_id,
      "activeReview": active_review,
      "items": items,
      "totalCount": connection.total_count,
      "hasMore": connection.has_more,
    }))
  }

  #[tracing::instrument(skip_all, fields(%actor_id, %workspace_id, %doc_id, reviewer_id = ?reviewer_id))]
  async fn document_review_preflight(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    doc_id: Uuid,
    reviewer_id: Option<Uuid>,
  ) -> McpPhase6DatabaseResult<Value> {
    let automation = self.automation_service()?;
    let preflight = automation
      .document_review_preflight(actor_id, workspace_id, doc_id, reviewer_id)
      .await
      .map_err(map_automation_error)?;
    Ok(json!({
      "workspaceId": workspace_id,
      "documentTitle": preflight.document_title,
      "reviewerCanRead": preflight.reviewer_can_read,
      "reviewerCanDecide": preflight.reviewer_can_decide,
      "missingRequiredMetadataCount": preflight.missing_required_metadata_count,
      "unresolvedCommentCount": preflight.unresolved_comment_count,
      "activeReviewRunId": preflight.active_review_run_id,
      "activeStatusSchemaKey": preflight.active_status_schema_key,
      "supportsAutoStatusTransition": preflight.supports_auto_status_transition,
      "canCreateNamedVersion": preflight.can_create_named_version,
      "suggestedReviewerId": preflight.suggested_reviewer_id,
      "suggestedDeadlineAt": preflight.suggested_deadline_at,
    }))
  }
}

// ─── Error Mapping ───────────────────────────────────────────────────────────

fn map_db_error(error: DatabaseServiceError) -> McpPhase6DatabaseError {
  let msg = format!("{}: {}", error.code, error.message);
  match error.code {
    ERR_NOT_FOUND | ERR_ROW_TEMPLATE_NOT_FOUND | ERR_REMINDER_NOT_FOUND => McpPhase6DatabaseError::NotFound(msg),
    ERR_FORBIDDEN | ERR_ROW_TEMPLATE_FORBIDDEN => McpPhase6DatabaseError::Forbidden(msg),
    ERR_DATABASE_CONFLICT
    | ERR_ROW_CONFLICT
    | ERR_FIELD_CONFLICT
    | ERR_VIEW_CONFLICT
    | ERR_CELL_CONFLICT
    | ERR_BULK_CONFLICT => McpPhase6DatabaseError::Conflict(msg),
    ERR_STORAGE => McpPhase6DatabaseError::Unavailable(msg),
    _ => McpPhase6DatabaseError::InvalidInput(msg),
  }
}

fn map_automation_error(error: WorkspaceAutomationServiceError) -> McpPhase6DatabaseError {
  let msg = format!("{}: {}", error.code, error.message);
  match error.code {
    ERR_AUTOMATION_NOT_FOUND => McpPhase6DatabaseError::NotFound(msg),
    ERR_AUTOMATION_FORBIDDEN => McpPhase6DatabaseError::Forbidden(msg),
    ERR_AUTOMATION_IDEMPOTENCY_CONFLICT | ERR_AUTOMATION_RUN_NOT_RETRYABLE => McpPhase6DatabaseError::Conflict(msg),
    ERR_AUTOMATION_TRIGGER_INVALID
    | ERR_AUTOMATION_ACTION_INVALID
    | myoxus_application::workspace_automation::ERR_REVIEW_REVIEWER_NO_DOC_ACCESS
    | myoxus_application::workspace_automation::ERR_REVIEW_REVIEWER_CANNOT_DECIDE
    | myoxus_application::workspace_automation::ERR_REVIEW_DEADLINE_NOT_FUTURE
    | myoxus_application::workspace_automation::ERR_REVIEW_SOURCE_UNAVAILABLE
    | myoxus_application::workspace_automation::ERR_REVIEW_TITLE_REQUIRED => McpPhase6DatabaseError::InvalidInput(msg),
    _ => McpPhase6DatabaseError::Unavailable(msg),
  }
}

fn map_starter_error(error: ProjectStarterError) -> McpPhase6DatabaseError {
  match error {
    ProjectStarterError::Database(err) => map_db_error(err),
    ProjectStarterError::Auth(_) => {
      McpPhase6DatabaseError::NotFound("Assistant setup is not authorized or unavailable".into())
    }
    ProjectStarterError::Conflict => {
      McpPhase6DatabaseError::Conflict("MIX_ASSISTANT_REQUEST_CONFLICT: Assistant setup input changed".into())
    }
    ProjectStarterError::Gone { .. } => {
      McpPhase6DatabaseError::Conflict("MIX_ASSISTANT_RESULT_GONE: Accepted assistant result was deleted".into())
    }
  }
}

// ─── Recurrence Parsing & Projections ────────────────────────────────────────

fn parse_positive_u32(value: i32, field: &str) -> McpPhase6DatabaseResult<NonZeroU32> {
  u32::try_from(value)
    .ok()
    .and_then(NonZeroU32::new)
    .ok_or_else(|| McpPhase6DatabaseError::InvalidInput(format!("{field} must be a positive integer")))
}

fn parse_schedule_value(value: RecurrenceValueInputDto) -> McpPhase6DatabaseResult<ScheduleValue> {
  match (value.date, value.local_date_time) {
    (Some(date), None) => date
      .parse::<NaiveDate>()
      .map(ScheduleValue::Date)
      .map_err(|_| McpPhase6DatabaseError::InvalidInput("Invalid civil date (expected YYYY-MM-DD)".into())),
    (None, Some(dt)) => dt
      .parse::<NaiveDateTime>()
      .map(ScheduleValue::LocalDateTime)
      .map_err(|_| {
        McpPhase6DatabaseError::InvalidInput(
          "Invalid local_date_time (expected YYYY-MM-DDTHH:MM:SS without UTC offset)".into(),
        )
      }),
    _ => Err(McpPhase6DatabaseError::InvalidInput(
      "Provide exactly one of date or local_date_time".into(),
    )),
  }
}

fn parse_weekday(raw: &str) -> McpPhase6DatabaseResult<Weekday> {
  match raw.to_ascii_lowercase().as_str() {
    "monday" | "mon" => Ok(Weekday::Mon),
    "tuesday" | "tue" => Ok(Weekday::Tue),
    "wednesday" | "wed" => Ok(Weekday::Wed),
    "thursday" | "thu" => Ok(Weekday::Thu),
    "friday" | "fri" => Ok(Weekday::Fri),
    "saturday" | "sat" => Ok(Weekday::Sat),
    "sunday" | "sun" => Ok(Weekday::Sun),
    _ => Err(McpPhase6DatabaseError::InvalidInput(format!("Invalid weekday: {raw}"))),
  }
}

fn weekday_str(day: Weekday) -> &'static str {
  match day {
    Weekday::Mon => "monday",
    Weekday::Tue => "tuesday",
    Weekday::Wed => "wednesday",
    Weekday::Thu => "thursday",
    Weekday::Fri => "friday",
    Weekday::Sat => "saturday",
    Weekday::Sun => "sunday",
  }
}

fn parse_recurrence_rule(input: RecurrenceRuleInputDto) -> McpPhase6DatabaseResult<(ScheduleRule, AdmissionZone)> {
  let zone = AdmissionZone::try_from(input.zone)
    .map_err(|_| McpPhase6DatabaseError::InvalidInput("Invalid IANA timezone for recurrence rule".into()))?;
  let interval = parse_positive_u32(input.interval, "interval")?;
  let rule = match input.mode.as_str() {
    "after_completion" => {
      let unit_raw = input.relative_unit.as_deref().ok_or_else(|| {
        McpPhase6DatabaseError::InvalidInput("after_completion recurrence requires relative_unit".into())
      })?;
      let unit = match unit_raw {
        "days" => RelativeUnit::Days,
        "weeks" => RelativeUnit::Weeks,
        "months" => RelativeUnit::Months,
        _ => {
          return Err(McpPhase6DatabaseError::InvalidInput(
            "relative_unit must be days, weeks, or months".into(),
          ));
        }
      };
      ScheduleRule::AfterCompletion {
        interval: RelativeInterval { amount: interval, unit },
        date_only: false,
      }
    }
    "fixed" => {
      let freq = input
        .frequency
        .as_deref()
        .ok_or_else(|| McpPhase6DatabaseError::InvalidInput("fixed recurrence requires frequency".into()))?;
      let start = input
        .start
        .ok_or_else(|| McpPhase6DatabaseError::InvalidInput("fixed recurrence requires start".into()))?;
      let start = parse_schedule_value(start)?;
      let end = input.end.map(parse_schedule_value).transpose()?;
      let selector = match freq {
        "daily" if input.weekdays.is_empty() && input.day.is_none() && !input.last_day && input.month.is_none() => {
          RecurrenceSelector::Daily
        }
        "weekly" if input.day.is_none() && !input.last_day && input.month.is_none() => RecurrenceSelector::Weekly {
          weekdays: input
            .weekdays
            .iter()
            .map(|d| parse_weekday(d))
            .collect::<McpPhase6DatabaseResult<Vec<_>>>()?,
        },
        "monthly" if input.weekdays.is_empty() && input.month.is_none() && (input.last_day != input.day.is_some()) => {
          RecurrenceSelector::Monthly {
            day: if input.last_day {
              MonthDay::Last
            } else {
              MonthDay::Day(
                parse_positive_u32(
                  input.day.ok_or_else(|| {
                    McpPhase6DatabaseError::InvalidInput("monthly recurrence requires day or last_day".into())
                  })?,
                  "day",
                )?
                .get(),
              )
            },
          }
        }
        "yearly" if input.weekdays.is_empty() && !input.last_day => RecurrenceSelector::Yearly {
          month: parse_positive_u32(
            input
              .month
              .ok_or_else(|| McpPhase6DatabaseError::InvalidInput("yearly recurrence requires month".into()))?,
            "month",
          )?
          .get(),
          day: parse_positive_u32(
            input
              .day
              .ok_or_else(|| McpPhase6DatabaseError::InvalidInput("yearly recurrence requires day".into()))?,
            "day",
          )?
          .get(),
        },
        _ => {
          return Err(McpPhase6DatabaseError::InvalidInput(
            "Invalid fixed recurrence frequency or incompatible selector options".into(),
          ));
        }
      };
      ScheduleRule::Fixed {
        rule: RecurrenceRule {
          selector,
          interval,
          start,
          end,
          zone,
        },
      }
    }
    _ => {
      return Err(McpPhase6DatabaseError::InvalidInput(
        "rule.mode must be fixed or after_completion".into(),
      ));
    }
  };
  rule
    .validate(zone)
    .map_err(|_| McpPhase6DatabaseError::InvalidInput("Invalid recurrence schedule rule".into()))?;
  Ok((rule, zone))
}

fn parse_recurrence_recipe(input: TaskRecurrenceRecipeInputDto) -> McpPhase6DatabaseResult<TaskRecurrenceRecipe> {
  let limits = DatabaseLimits::default();
  let description = match (input.description_document, input.description_plain_text) {
    (Some(doc), _) => Some(rich_text_value_from_document(doc, &limits).map_err(map_db_error)?),
    (None, Some(text)) => {
      let doc = if text.is_empty() {
        json!({ "type": "doc", "content": [] })
      } else {
        json!({
          "type": "doc",
          "content": [{
            "type": "paragraph",
            "content": [{ "type": "text", "text": text }]
          }]
        })
      };
      Some(rich_text_value_from_document(doc, &limits).map_err(map_db_error)?)
    }
    (None, None) => None,
  };
  Ok(TaskRecurrenceRecipe {
    database_id: input.database_id,
    title: input.title,
    description,
    assignees: input.assignees,
    priority: input.priority,
  })
}

fn project_schedule_value(value: ScheduleValue) -> RecurrenceValueDto {
  match value {
    ScheduleValue::Date(date) => RecurrenceValueDto {
      date: Some(date.to_string()),
      local_date_time: None,
    },
    ScheduleValue::LocalDateTime(dt) => RecurrenceValueDto {
      date: None,
      local_date_time: Some(dt.format("%Y-%m-%dT%H:%M:%S%.f").to_string()),
    },
  }
}

fn project_occurrence(value: Occurrence) -> RecurrenceOccurrenceDto {
  RecurrenceOccurrenceDto {
    nominal: project_schedule_value(value.nominal),
    due_at: value.due_at,
  }
}

fn project_rule(rule: ScheduleRule, zone: AdmissionZone) -> RecurrenceRuleDto {
  let mut dto = RecurrenceRuleDto {
    mode: "fixed".into(),
    zone: zone.into(),
    interval: 1,
    frequency: None,
    start: None,
    end: None,
    weekdays: Vec::new(),
    day: None,
    last_day: false,
    month: None,
    relative_unit: None,
    date_only: false,
  };
  match rule {
    ScheduleRule::AfterCompletion { interval, date_only } => {
      dto.mode = "after_completion".into();
      dto.interval = i64::from(interval.amount.get());
      dto.relative_unit = Some(
        match interval.unit {
          RelativeUnit::Days => "days",
          RelativeUnit::Weeks => "weeks",
          RelativeUnit::Months => "months",
        }
        .into(),
      );
      dto.date_only = date_only;
    }
    ScheduleRule::Fixed { rule } => {
      dto.interval = i64::from(rule.interval.get());
      dto.date_only = matches!(rule.start, ScheduleValue::Date(_));
      dto.start = Some(project_schedule_value(rule.start));
      dto.end = rule.end.map(project_schedule_value);
      dto.frequency = Some(
        match rule.selector {
          RecurrenceSelector::Daily => "daily",
          RecurrenceSelector::Weekly { weekdays } => {
            dto.weekdays = weekdays.into_iter().map(|d| weekday_str(d).into()).collect();
            "weekly"
          }
          RecurrenceSelector::Monthly { day } => {
            match day {
              MonthDay::Day(day) => dto.day = Some(i64::from(day)),
              MonthDay::Last => dto.last_day = true,
            }
            "monthly"
          }
          RecurrenceSelector::Yearly { month, day } => {
            dto.month = Some(i64::from(month));
            dto.day = Some(i64::from(day));
            "yearly"
          }
        }
        .into(),
      );
    }
  }
  dto
}

fn project_member(member: TaskRecurrenceMember) -> TaskRecurrenceMemberDto {
  TaskRecurrenceMemberDto {
    id: member.id,
    occurrence_id: member.occurrence_id,
    row_id: member.row_id,
    captured_database_id: member.database_id,
    slot: member.slot.map(project_occurrence),
    advanced_at: member.advanced_at,
    advance_kind: member.advance_kind,
    successor_occurrence_id: member.successor_occurrence_id,
  }
}

fn project_recurrence_view(view: TaskRecurrenceRead) -> McpPhase6DatabaseResult<TaskRecurrenceViewDto> {
  let rule = view
    .schedule
    .rule
    .ok_or_else(|| McpPhase6DatabaseError::Internal("Task recurrence missing schedule rule".into()))?;
  let lifecycle = match view.schedule.lifecycle {
    ScheduleLifecycle::Active => "active",
    ScheduleLifecycle::Paused => "paused",
    ScheduleLifecycle::Ended => "ended",
  };
  Ok(TaskRecurrenceViewDto {
    id: view.series.id,
    workspace_id: view.series.workspace_id,
    actor_id: view.schedule.actor_id,
    current_member_id: view.series.current_member_id,
    revision: view.schedule.revision,
    generation: view.schedule.generation,
    lifecycle: lifecycle.into(),
    rule: project_rule(rule, view.schedule.zone),
    recipe: TaskRecurrenceRecipeDto {
      database_id: view.series.recipe.database_id,
      title: view.series.recipe.title,
      description: view.series.recipe.description,
      assignees: view.series.recipe.assignees,
      priority: view.series.recipe.priority,
    },
    paused_at: view.paused_at,
    blocked_reason: view.schedule.blocked_reason,
    next: view.schedule.next.map(project_occurrence),
    pending: view.pending.map(project_occurrence),
    preserved_next: view.preserved_next.map(project_member),
    effective_after: view.effective_after.map(project_member),
    members: view.members.into_iter().map(project_member).collect(),
  })
}

// ─── Multi-Assistant Projections ─────────────────────────────────────────────

fn project_run(run: &WorkspaceAutomationRun) -> Value {
  json!({
    "id": run.id,
    "workspaceId": run.workspace_id,
    "automationId": run.automation_id,
    "status": run.status.as_str(),
    "attemptCount": run.attempt_count,
    "errorCode": run.error_code,
    "errorMessage": run.error_message,
    "deadLetter": run.dead_letter,
    "queuedAt": run.queued_at,
    "startedAt": run.started_at,
    "finishedAt": run.finished_at,
  })
}

fn project_starter_status(status: ProjectStarterStatus) -> &'static str {
  match status {
    ProjectStarterStatus::Ready => "ready",
    ProjectStarterStatus::Pending => "pending",
    ProjectStarterStatus::StopRequested => "stopRequested",
    ProjectStarterStatus::Stopped => "stopped",
    ProjectStarterStatus::ReReviewRequired => "reReviewRequired",
    ProjectStarterStatus::Unavailable => "unavailable",
  }
}

fn project_prepared_context_documents(
  plan: &AssistantPreparedContextDocuments,
  context: Option<&myoxus_application::workspace::assistant_packages::ContextDocumentContext>,
) -> Value {
  let mut obj = json!({
    "actorId": plan.actor_id,
    "workspaceId": plan.workspace_id,
    "target": plan.target,
    "package": plan.package,
    "answers": plan.answers,
    "locale": plan.locale,
    "clientVersion": plan.client_version,
    "documents": plan.documents,
    "folder": plan.folder,
    "executionAvailable": plan.execution_available,
  });
  if let Some(ctx) = context {
    obj["context"] = json!({
      "containerTitle": ctx.container_title,
      "taskTitle": ctx.task_title,
    });
  }
  obj
}

fn project_context_documents_outcome(outcome: ContextDocumentStarterOutcome) -> Value {
  let accepted_digest = context_documents_digest(&outcome.accepted.plan);
  let current_review = outcome.current_review.map(|review| {
    let digest = context_documents_digest(&review);
    json!({
      "plan": project_prepared_context_documents(&review, None),
      "planDigest": digest,
    })
  });
  let documents = outcome
    .documents
    .into_iter()
    .map(|doc| {
      json!({
        "componentId": doc.component_id,
        "reservedDocumentId": doc.reserved_document_id,
        "externalId": doc.external_id,
        "created": doc.created,
        "placed": doc.placed,
      })
    })
    .collect::<Vec<_>>();
  json!({
    "assistantKind": "context_documents",
    "requestId": outcome.accepted.request_id,
    "status": project_starter_status(outcome.status),
    "run": outcome.run.as_ref().map(project_run),
    "canRetry": outcome.can_retry,
    "canStop": outcome.can_stop,
    "folderId": outcome.accepted.ids.folder_id,
    "placementComplete": outcome.accepted.progress.placement_complete,
    "documents": documents,
    "acceptedPlan": project_prepared_context_documents(&outcome.accepted.plan, None),
    "acceptedPlanDigest": accepted_digest,
    "currentReview": current_review,
    "reasonCode": outcome.reason_code,
  })
}

fn project_prepared_document_review(plan: &PreparedDocumentReview) -> Value {
  json!({
    "actorId": plan.actor_id,
    "workspaceId": plan.workspace_id,
    "target": plan.target,
    "package": plan.package,
    "answers": plan.answers,
    "locale": plan.locale,
    "clientVersion": plan.client_version,
    "sourceDocumentId": plan.source_document_id,
    "sourceExternalId": plan.source_external_id,
    "sourceRevision": plan.source_revision,
    "reviewerId": plan.reviewer_id,
    "destinationDatabaseId": plan.destination_database_id,
    "title": plan.title,
    "deadlineAt": plan.deadline_at,
    "deadlineTimeZone": plan.deadline_time_zone,
    "sourceMetadataDeadline": plan.source_metadata_deadline,
    "note": plan.note,
    "createHandoverTask": plan.create_handover_task,
    "autoTransitionStatus": plan.auto_transition_status,
    "autoVersionOnApproval": plan.auto_version_on_approval,
    "previousReviewRunId": plan.previous_review_run_id,
    "executionAvailable": plan.execution_available,
  })
}

fn project_document_review_view(view: DocumentReviewView) -> McpPhase6DatabaseResult<Value> {
  let plan_digest = myoxus_application::workspace_automation::review::document_review_digest(&view.accepted)
    .map_err(map_automation_error)?;
  let (decision, decision_reason, approval_note) = match view.decision {
    None => (None, None, None),
    Some(DocumentReviewDecision::Approve { note }) => (Some("approve"), note.clone(), note),
    Some(DocumentReviewDecision::RequestChanges { reason }) => (Some("request_changes"), Some(reason), None),
  };
  let automation_outcomes = view.automation_outcomes.as_ref().map(|outcomes| {
    json!({
      "startStatusOutcome": outcomes.start_status_outcome,
      "startStatusKey": outcomes.start_status_key,
      "decisionStatusOutcome": outcomes.decision_status_outcome,
      "decisionStatusKey": outcomes.decision_status_key,
      "handoverTaskSkipped": outcomes.handover_task_skipped,
      "renewedReviewDueAt": outcomes.renewed_review_due_at,
      "renewedValidUntil": outcomes.renewed_valid_until,
      "validUntilPrecedesNextReview": outcomes.valid_until_precedes_next_review,
      "approvalVersionOutcome": outcomes.approval_version_outcome,
    })
  });
  Ok(json!({
    "assistantKind": "document_review",
    "run": project_run(&view.run),
    "acceptedPlan": project_prepared_document_review(&view.accepted),
    "acceptedPlanDigest": plan_digest,
    "waitId": view.wait_id,
    "expectedTaskEditRevision": view.expected_task_edit_revision,
    "expectedStatusEditRevision": view.expected_status_edit_revision,
    "sourceAvailable": view.source_available,
    "currentSourceRevision": view.current_source_revision,
    "reviewTaskId": view.review_task_id,
    "followUpTaskId": view.follow_up_task_id,
    "reviewTaskAvailable": view.review_task_available,
    "followUpTaskAvailable": view.follow_up_task_available,
    "decision": decision,
    "decisionReason": decision_reason,
    "canApprove": view.can_approve,
    "canRequestChanges": view.can_request_changes,
    "canRetry": view.can_retry,
    "canStop": view.can_stop,
    "reasonCode": view.reason_code,
    "documentTitle": view.document_title,
    "requesterId": view.accepted.actor_id,
    "reviewerId": view.accepted.reviewer_id,
    "note": view.accepted.note,
    "approvalNote": approval_note,
    "reviewState": view.review_state.as_str(),
    "reviewSnapshotId": view.review_snapshot_history_id.map(|id| id.to_string()),
    "approvedVersionId": view.approved_version_id,
    "approvedVersionHistoryId": view.approved_version_history_id.map(|id| id.to_string()),
    "approvedVersionLabel": view.approved_version_label,
    "autoTransitionStatus": view.accepted.auto_transition_status,
    "autoVersionOnApproval": view.accepted.auto_version_on_approval,
    "createHandoverTask": view.accepted.create_handover_task,
    "automationOutcomes": automation_outcomes,
    "sourceChangedSinceStart": view.source_changed_since_start,
    "previousReviewRunId": view.accepted.previous_review_run_id,
    "createdAt": view.run.queued_at,
    "decidedAt": view.decided_at,
  }))
}

fn project_prepared_task_handover(plan: &PreparedTaskHandover) -> Value {
  json!({
    "actorId": plan.actor_id,
    "workspaceId": plan.workspace_id,
    "target": plan.target,
    "package": plan.package,
    "answers": plan.answers,
    "locale": plan.locale,
    "clientVersion": plan.client_version,
    "sourceDocumentId": plan.source_document_id,
    "sourceExternalId": plan.source_external_id,
    "prerequisites": plan.prerequisites,
    "responsibleId": plan.responsible_id,
    "destinationDatabaseId": plan.destination_database_id,
    "title": plan.title,
    "deadlineAt": plan.deadline_at,
    "deadlineTimeZone": plan.deadline_time_zone,
    "executionAvailable": plan.execution_available,
  })
}

fn project_task_handover_view(view: TaskHandoverView) -> McpPhase6DatabaseResult<Value> {
  let plan_digest = myoxus_application::workspace_automation::handover::task_handover_digest(&view.accepted)
    .map_err(map_automation_error)?;
  let prerequisites = view
    .prerequisites
    .into_iter()
    .map(|item| {
      json!({
        "reference": item.reference,
        "available": item.available,
        "title": item.title,
        "complete": item.complete,
      })
    })
    .collect::<Vec<_>>();
  Ok(json!({
    "assistantKind": "task_handover",
    "run": project_run(&view.run),
    "acceptedPlan": project_prepared_task_handover(&view.accepted),
    "acceptedPlanDigest": plan_digest,
    "resultTaskId": view.result_task_id,
    "resultTask": view.result_task,
    "resultAvailable": view.result_available,
    "sourceAvailable": view.source_available,
    "prerequisites": prerequisites,
    "canRetry": view.can_retry,
    "canStop": view.can_stop,
    "reasonCode": view.reason_code,
  }))
}

fn project_prepared_task_maintenance(plan: &PreparedTaskMaintenance) -> Value {
  let patches = plan
    .proposal
    .patches
    .iter()
    .map(|patch| {
      let (value, clear) = match &patch.intent {
        DatabaseBulkCellIntent::Set(val) => (serde_json::to_value(val).ok(), false),
        DatabaseBulkCellIntent::Clear => (None, true),
      };
      json!({
        "rowId": patch.row_id,
        "fieldId": patch.field_id,
        "oldValue": patch.old_value,
        "value": value,
        "clear": clear,
        "expectedEditRevision": patch.expected_edit_revision,
      })
    })
    .collect::<Vec<_>>();
  json!({
    "actorId": plan.actor_id,
    "workspaceId": plan.workspace_id,
    "target": plan.target,
    "package": plan.package,
    "answers": plan.answers,
    "locale": plan.locale,
    "clientVersion": plan.client_version,
    "proposal": {
      "actorId": plan.proposal.actor_id,
      "workspaceId": plan.proposal.workspace_id,
      "databaseId": plan.proposal.database_id,
      "digest": plan.proposal.digest,
      "tasks": plan.proposal.tasks,
      "findings": plan.proposal.findings,
      "patches": patches,
      "rowPreconditions": plan.proposal.row_preconditions,
    },
    "executionAvailable": plan.execution_available,
  })
}

fn project_task_maintenance_view(view: TaskMaintenanceView) -> McpPhase6DatabaseResult<Value> {
  let plan_digest = myoxus_application::workspace_automation::maintenance::task_maintenance_digest(&view.accepted)
    .map_err(map_automation_error)?;
  let confirmation = view.confirmation.map(|c| {
    json!({
      "requestId": c.request_id,
      "waitId": c.wait_id,
      "proposalDigest": c.proposal_digest,
      "outcome": match c.outcome {
        TaskCorrectionOutcome::Apply => "apply",
        TaskCorrectionOutcome::Decline => "decline",
      },
      "acceptedAt": c.accepted_at,
    })
  });
  Ok(json!({
    "assistantKind": "task_maintenance",
    "requestId": view.request_id,
    "run": project_run(&view.run),
    "acceptedPlan": project_prepared_task_maintenance(&view.accepted),
    "acceptedPlanDigest": plan_digest,
    "confirmation": confirmation,
    "waitId": view.wait_id,
    "canConfirm": view.can_confirm,
    "canApply": view.can_apply,
    "canDecline": view.can_decline,
    "canRetry": view.can_retry,
    "canStop": view.can_stop,
    "reasonCode": view.reason_code,
  }))
}

fn project_prepared_task_preparation(plan: &PreparedTaskPreparation) -> Value {
  json!({
    "actorId": plan.actor_id,
    "workspaceId": plan.workspace_id,
    "target": plan.target,
    "package": plan.package,
    "answers": plan.answers,
    "locale": plan.locale,
    "clientVersion": plan.client_version,
    "source": plan.source,
    "executionAvailable": plan.execution_available,
  })
}

fn project_task_preparation_configuration(rule: WorkspaceAutomation) -> McpPhase6DatabaseResult<Value> {
  let personal = rule
    .personal_config
    .ok_or_else(|| McpPhase6DatabaseError::Internal("Task preparation configuration missing personal_config".into()))?;
  let source = rule.actions.into_iter().find_map(|action| match action.config {
    WorkspaceAutomationActionConfig::CreateLinkedDocument { source, .. } => source,
    _ => None,
  });
  Ok(json!({
    "assistantKind": "task_preparation",
    "id": rule.id,
    "actorId": personal.actor_id,
    "workspaceId": rule.workspace_id,
    "databaseId": personal.database_id,
    "executionRevision": rule.execution_revision,
    "planDigest": personal.plan_digest,
    "status": rule.status.as_str(),
    "package": personal.package,
    "answers": personal.answers,
    "locale": personal.locale,
    "clientVersion": personal.client_version,
    "source": source,
  }))
}

fn project_task_preparation_run_view(
  view: myoxus_application::workspace_automation::task_preparation::TaskPreparationRunView,
) -> Value {
  json!({
    "assistantKind": "task_preparation",
    "run": project_run(&view.run),
    "target": view.target,
    "documentId": view.document_id,
    "documentExternalId": view.document_external_id,
    "canRetry": view.can_retry,
    "canStop": view.can_stop,
  })
}
