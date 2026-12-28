// SPDX-License-Identifier: AGPL-3.0-or-later
//! Application port for MCP Phase 6 Database, Task Recurrence, Row Content Doc
//! sync broadcast, and multi-assistant operations (`MCP-FC-20`).
//!
//! Keeps `myoxus-mcp` decoupled from infrastructure, websocket fan-out, and API
//! composition while reusing the authoritative Rust application services.

use std::collections::BTreeMap;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use myoxus_domain::assistant_package::{AssistantPackageIdentity, AssistantValue, ContextDocumentTarget};
use myoxus_domain::database::{DatabaseRichTextValue, DatabaseRowRecord};
use myoxus_domain::workspace_automation::{DocumentReviewDecision, DocumentReviewListFilter, TaskCorrectionOutcome};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Error)]
pub enum McpPhase6DatabaseError {
  #[error("{0}")]
  InvalidInput(String),
  #[error("{0}")]
  Forbidden(String),
  #[error("{0}")]
  NotFound(String),
  #[error("{0}")]
  Conflict(String),
  #[error("{0}")]
  Unavailable(String),
  #[error("{0}")]
  Internal(String),
}

pub type McpPhase6DatabaseResult<T> = Result<T, McpPhase6DatabaseError>;

/// All 6 native Database / Task Container assistant families.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssistantKindDto {
  ProjectCreation,
  DocumentReview,
  TaskHandover,
  TaskMaintenance,
  TaskPreparation,
  ContextDocuments,
}

impl AssistantKindDto {
  pub fn as_str(self) -> &'static str {
    match self {
      Self::ProjectCreation => "project_creation",
      Self::DocumentReview => "document_review",
      Self::TaskHandover => "task_handover",
      Self::TaskMaintenance => "task_maintenance",
      Self::TaskPreparation => "task_preparation",
      Self::ContextDocuments => "context_documents",
    }
  }

  pub fn parse(raw: &str) -> Option<Self> {
    match raw {
      "project_creation" => Some(Self::ProjectCreation),
      "document_review" => Some(Self::DocumentReview),
      "task_handover" => Some(Self::TaskHandover),
      "task_maintenance" => Some(Self::TaskMaintenance),
      "task_preparation" => Some(Self::TaskPreparation),
      "context_documents" => Some(Self::ContextDocuments),
      _ => None,
    }
  }
}

/// Civil date or local wall-clock datetime value for Task recurrence schedules.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecurrenceValueDto {
  pub date: Option<String>,
  pub local_date_time: Option<String>,
}

/// One scheduled recurrence occurrence.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecurrenceOccurrenceDto {
  pub nominal: RecurrenceValueDto,
  pub due_at: DateTime<Utc>,
}

/// Canonical read projection of a Task recurrence rule.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecurrenceRuleDto {
  pub mode: String,
  pub zone: String,
  pub interval: i64,
  pub frequency: Option<String>,
  pub start: Option<RecurrenceValueDto>,
  pub end: Option<RecurrenceValueDto>,
  pub weekdays: Vec<String>,
  pub day: Option<i64>,
  pub last_day: bool,
  pub month: Option<i64>,
  pub relative_unit: Option<String>,
  pub date_only: bool,
}

/// Canonical read projection of a Task recurrence creation recipe.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskRecurrenceRecipeDto {
  pub database_id: Uuid,
  pub title: String,
  pub description: Option<DatabaseRichTextValue>,
  pub assignees: Vec<Uuid>,
  pub priority: Option<String>,
}

/// One materialized or skipped member row in a Task recurrence series.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskRecurrenceMemberDto {
  pub id: Uuid,
  pub occurrence_id: Option<Uuid>,
  pub row_id: Uuid,
  pub captured_database_id: Uuid,
  pub slot: Option<RecurrenceOccurrenceDto>,
  pub advanced_at: Option<DateTime<Utc>>,
  pub advance_kind: Option<String>,
  pub successor_occurrence_id: Option<Uuid>,
}

/// Canonical read projection of a Task recurrence series.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskRecurrenceViewDto {
  pub id: Uuid,
  pub workspace_id: Uuid,
  pub actor_id: Option<Uuid>,
  pub current_member_id: Option<Uuid>,
  pub revision: i64,
  pub generation: i64,
  pub lifecycle: String,
  pub rule: RecurrenceRuleDto,
  pub recipe: TaskRecurrenceRecipeDto,
  pub paused_at: Option<DateTime<Utc>>,
  pub blocked_reason: Option<String>,
  pub next: Option<RecurrenceOccurrenceDto>,
  pub pending: Option<RecurrenceOccurrenceDto>,
  pub preserved_next: Option<TaskRecurrenceMemberDto>,
  pub effective_after: Option<TaskRecurrenceMemberDto>,
  pub members: Vec<TaskRecurrenceMemberDto>,
}

/// Input specification for a Task recurrence rule.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RecurrenceRuleInputDto {
  /// `"fixed"` or `"after_completion"`.
  pub mode: String,
  pub zone: String,
  pub interval: i32,
  /// Required for `"fixed"`: `"daily"`, `"weekly"`, `"monthly"`, `"yearly"`.
  pub frequency: Option<String>,
  /// Required for `"fixed"`: `{ "date": "YYYY-MM-DD" }` or `{ "local_date_time": "YYYY-MM-DDTHH:MM:SS" }`.
  pub start: Option<RecurrenceValueInputDto>,
  pub end: Option<RecurrenceValueInputDto>,
  /// Optional for `"weekly"`: `["monday", ..., "sunday"]`.
  #[serde(default)]
  pub weekdays: Vec<String>,
  /// Required for `"monthly"` (when `last_day != true`) and `"yearly"`.
  pub day: Option<i32>,
  /// For `"monthly"`, target the last day of the month.
  #[serde(default)]
  pub last_day: bool,
  /// Required for `"yearly"` (1..=12).
  pub month: Option<i32>,
  /// Required for `"after_completion"`: `"days"`, `"weeks"`, `"months"`.
  pub relative_unit: Option<String>,
}

/// Civil date or local datetime input value (no UTC offset).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RecurrenceValueInputDto {
  pub date: Option<String>,
  pub local_date_time: Option<String>,
}

/// Input recipe for creating future recurring Task rows.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct TaskRecurrenceRecipeInputDto {
  pub database_id: Uuid,
  pub title: String,
  /// Canonical ProseMirror rich-text document JSON (optional).
  pub description_document: Option<Value>,
  /// Convenience plain-text description converted to a canonical ProseMirror document when `description_document` is absent.
  pub description_plain_text: Option<String>,
  #[serde(default)]
  pub assignees: Vec<Uuid>,
  pub priority: Option<String>,
}

/// Input for adopting an existing Task Row into a new recurrence series.
#[derive(Debug, Clone)]
pub struct TaskRecurrenceConfigureInput {
  pub workspace_id: Uuid,
  pub database_id: Uuid,
  pub row_id: Uuid,
  pub expected_row_revision: i64,
  pub expected_due_revision: i64,
  pub rule: RecurrenceRuleInputDto,
  pub recipe: TaskRecurrenceRecipeInputDto,
}

/// Control action for an existing Task recurrence series.
#[derive(Debug, Clone)]
pub enum TaskRecurrenceControlAction {
  Pause,
  Resume,
  End,
  Skip {
    member_id: Uuid,
    expected_row_revision: i64,
    expected_status_revision: i64,
  },
}

/// Input for controlling an existing Task recurrence series.
#[derive(Debug, Clone)]
pub struct TaskRecurrenceControlInput {
  pub workspace_id: Uuid,
  pub series_id: Uuid,
  pub expected_revision: i64,
  pub action: TaskRecurrenceControlAction,
}

/// Typed write command for non-`project_creation` assistant actions.
#[derive(Debug, Clone)]
pub enum AssistantExecuteInput {
  StartContextDocuments {
    workspace_id: Uuid,
    target: ContextDocumentTarget,
    request_id: Uuid,
    package: AssistantPackageIdentity,
    answers: BTreeMap<String, AssistantValue>,
    locale: String,
    client_version: u32,
    plan_digest: String,
    admission_confirmation: Option<String>,
  },
  StartDocumentReview {
    workspace_id: Uuid,
    target: ContextDocumentTarget,
    request_id: Uuid,
    package: AssistantPackageIdentity,
    answers: BTreeMap<String, AssistantValue>,
    locale: String,
    client_version: u32,
    plan_digest: String,
    previous_review_run_id: Option<Uuid>,
  },
  DecideDocumentReview {
    workspace_id: Uuid,
    run_id: Uuid,
    wait_id: String,
    request_id: Uuid,
    expected_document_revision: String,
    expected_task_edit_revision: i64,
    expected_status_edit_revision: i64,
    decision: DocumentReviewDecision,
  },
  StartTaskHandover {
    workspace_id: Uuid,
    target: ContextDocumentTarget,
    request_id: Uuid,
    package: AssistantPackageIdentity,
    answers: BTreeMap<String, AssistantValue>,
    locale: String,
    client_version: u32,
    plan_digest: String,
  },
  StartTaskMaintenance {
    workspace_id: Uuid,
    target: ContextDocumentTarget,
    request_id: Uuid,
    package: AssistantPackageIdentity,
    answers: BTreeMap<String, AssistantValue>,
    locale: String,
    client_version: u32,
    plan_digest: String,
  },
  ConfirmTaskCorrections {
    workspace_id: Uuid,
    run_id: Uuid,
    request_id: Uuid,
    wait_id: String,
    proposal_digest: String,
    outcome: TaskCorrectionOutcome,
  },
  ConfigureTaskPreparation {
    workspace_id: Uuid,
    target: ContextDocumentTarget,
    rule_id: Option<Uuid>,
    expected_execution_revision: Option<i64>,
    package: AssistantPackageIdentity,
    answers: BTreeMap<String, AssistantValue>,
    locale: String,
    client_version: u32,
    plan_digest: String,
    enabled: bool,
  },
}

/// Port implemented by `myoxus-api` and injected into `McpToolState`.
#[async_trait]
pub trait McpPhase6DatabaseServices: Send + Sync {
  /// Create an owned `DocKind::DatabaseRow` content document and broadcast the
  /// resulting leaf + workspace-root Yjs sync updates to connected clients.
  async fn create_row_content_document(
    &self,
    actor_id: Uuid,
    database_id: Uuid,
    row_id: Uuid,
    expected_edit_revision: i64,
  ) -> McpPhase6DatabaseResult<DatabaseRowRecord>;

  /// List Task recurrence series in a workspace (or fetch one by `series_id` or `row_id`).
  async fn task_recurrence_list(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    series_id: Option<Uuid>,
    row_id: Option<Uuid>,
    after: Option<Uuid>,
    first: u32,
  ) -> McpPhase6DatabaseResult<Vec<TaskRecurrenceViewDto>>;

  /// Adopt an existing Task Row into a new native Task recurrence series.
  async fn task_recurrence_configure(
    &self,
    actor_id: Uuid,
    input: TaskRecurrenceConfigureInput,
  ) -> McpPhase6DatabaseResult<TaskRecurrenceViewDto>;

  /// Pause, resume, end, or skip a member on an existing Task recurrence series.
  async fn task_recurrence_control(
    &self,
    actor_id: Uuid,
    input: TaskRecurrenceControlInput,
  ) -> McpPhase6DatabaseResult<TaskRecurrenceViewDto>;

  /// Prepare a non-`project_creation` assistant plan without writing state.
  #[allow(clippy::too_many_arguments)]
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
  ) -> McpPhase6DatabaseResult<Value>;

  /// Execute a write action for a non-`project_creation` assistant (`start`, `decide`, `confirm_corrections`, `configure`).
  async fn execute_task_container_assistant(
    &self,
    actor_id: Uuid,
    input: AssistantExecuteInput,
  ) -> McpPhase6DatabaseResult<Value>;

  /// Read status for a non-`project_creation` assistant request, run, or database configuration.
  async fn status_task_container_assistant(
    &self,
    actor_id: Uuid,
    kind: AssistantKindDto,
    workspace_id: Uuid,
    request_id: Option<Uuid>,
    run_id: Option<Uuid>,
    database_id: Option<Uuid>,
  ) -> McpPhase6DatabaseResult<Option<Value>>;

  /// Stop an active non-`project_creation` assistant request or run.
  async fn stop_task_container_assistant(
    &self,
    actor_id: Uuid,
    kind: AssistantKindDto,
    workspace_id: Uuid,
    request_id: Option<Uuid>,
    run_id: Option<Uuid>,
  ) -> McpPhase6DatabaseResult<Option<Value>>;

  /// List document reviews for a workspace (role/state/search filtered) or for a single document.
  async fn document_review_list(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    doc_id: Option<Uuid>,
    filter: DocumentReviewListFilter,
    limit: i64,
    offset: i64,
  ) -> McpPhase6DatabaseResult<Value>;

  /// Read-only pre-flight diagnostics for requesting a document review.
  async fn document_review_preflight(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    doc_id: Uuid,
    reviewer_id: Option<Uuid>,
  ) -> McpPhase6DatabaseResult<Value>;
}
