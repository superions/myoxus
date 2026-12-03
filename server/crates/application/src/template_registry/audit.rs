// SPDX-License-Identifier: AGPL-3.0-or-later
//! Audit event constants, structured audit/telemetry context, and import job tracking.

use std::sync::Arc;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tracing::{Level, debug, error, info, trace, warn};

use myoxus_domain::ids::{UserId, WorkspaceId};

use crate::auth::{AuthError, AuthResult};
use crate::telemetry::TelemetryService;

use super::store::TemplateRegistryStore;
use super::{TemplateRegistryService, bundle};
use myoxus_domain::template_registry::*;

pub const TEMPLATE_REGISTRY_ERROR_CATALOG_VERSION: &str = "2026-03-31.v1";
pub const TEMPLATE_REGISTRY_NORMALIZER_VERSION: &str = "2026-03-31.v1";
pub const TEMPLATE_AUDIT_ERROR_CODE_NONE: &str = "NONE";
pub const TEMPLATE_AUDIT_UNKNOWN_VALUE: &str = "unknown";
pub const TEMPLATE_ASSIGNMENT_CREATED_EVENT: &str = "template.assignment.created";
pub const TEMPLATE_ASSIGNMENT_REMOVED_EVENT: &str = "template.assignment.removed";
pub const TEMPLATE_ASSIGNMENT_RETIRED_EVENT: &str = "template.assignment.retired";
pub const TEMPLATE_ASSIGNMENT_REJECTED_EVENT: &str = "template.assignment.rejected";
pub const TEMPLATE_DRIFT_SCAN_STARTED_EVENT: &str = "template.drift.scan.started";
pub const TEMPLATE_DRIFT_SCAN_FAILED_EVENT: &str = "template.drift.scan.failed";
pub const TEMPLATE_EXPORT_COMPLETED_EVENT: &str = "template.export.completed";
pub const TEMPLATE_IMPORT_COMPLETED_EVENT: &str = "template.import.completed";
pub const TEMPLATE_IMPORT_FORMAT_NORMALIZED_EVENT: &str = "template.import.format.normalized";
pub const TEMPLATE_IMPORT_FORMAT_REJECTED_EVENT: &str = "template.import.format.rejected";
pub const TEMPLATE_IMPORT_FAILED_EVENT: &str = "template.import.failed";
pub const TEMPLATE_IMPORT_STARTED_EVENT: &str = "template.import.started";
pub const TEMPLATE_IMPORT_VALIDATED_EVENT: &str = "template.import.validated";
pub const TEMPLATE_INSTANCE_DETACHED_EVENT: &str = "template.instance.detached";
pub const TEMPLATE_INSTANCE_RETIRED_EVENT: &str = "template.instance.retired";
pub const TEMPLATE_RECONCILE_FAILED_EVENT: &str = "template.reconcile.failed";
pub const TEMPLATE_RECONCILE_COMPLETED_EVENT: &str = "template.reconcile.completed";
pub const TEMPLATE_RECONCILE_STARTED_EVENT: &str = "template.reconcile.started";
pub const TEMPLATE_REVISION_PUBLISHED_EVENT: &str = "template.revision.published";
pub const TEMPLATE_DEFAULT_REPLACED_EVENT: &str = "template.default.replaced";
pub const TEMPLATE_REVISION_PUBLISH_FAILED_EVENT: &str = "template.revision.publish.failed";
pub const TEMPLATE_REGISTRY_QUEUE: &str = "template-registry";
pub const TEMPLATE_RECONCILE_WORKSPACE_JOB: &str = "template-registry.reconcileWorkspace";

#[derive(Debug, Clone)]
pub(super) struct TemplateAuditContext {
  pub(super) actor_user_id: Option<UserId>,
  pub(super) job_id: Option<TemplateImportJobId>,
  pub(super) template_id: Option<TemplateCatalogEntryId>,
  pub(super) revision_id: Option<TemplateRevisionId>,
  pub(super) workspace_id: Option<WorkspaceId>,
  pub(super) policy_id: Option<WorkspaceTemplatePolicyId>,
  pub(super) instance_id: Option<WorkspaceTemplateInstanceId>,
  pub(super) source_format: String,
  pub(super) detected_format: String,
  pub(super) normalizer_version: String,
  pub(super) ignored_entries_count: u32,
  pub(super) error_catalog_version: String,
  pub(super) error_code: String,
}

impl TemplateAuditContext {
  pub(super) fn unknown() -> Self {
    Self {
      actor_user_id: None,
      job_id: None,
      template_id: None,
      revision_id: None,
      workspace_id: None,
      policy_id: None,
      instance_id: None,
      source_format: TEMPLATE_AUDIT_UNKNOWN_VALUE.to_string(),
      detected_format: TEMPLATE_AUDIT_UNKNOWN_VALUE.to_string(),
      normalizer_version: TEMPLATE_AUDIT_UNKNOWN_VALUE.to_string(),
      ignored_entries_count: 0,
      error_catalog_version: TEMPLATE_REGISTRY_ERROR_CATALOG_VERSION.to_string(),
      error_code: TEMPLATE_AUDIT_ERROR_CODE_NONE.to_string(),
    }
  }

  pub(super) fn from_revision(revision: &TemplateRevision) -> Self {
    Self {
      template_id: Some(revision.template_id),
      revision_id: Some(revision.id),
      source_format: revision.source_format.clone(),
      detected_format: revision.detected_format.clone(),
      normalizer_version: revision.normalizer_version.clone(),
      ignored_entries_count: revision.ignored_entries_count,
      error_catalog_version: revision.error_catalog_version.clone(),
      ..Self::unknown()
    }
  }

  pub(super) fn from_revision_with_error(revision: &TemplateRevision, error_code: impl Into<String>) -> Self {
    Self {
      error_code: error_code.into(),
      ..Self::from_revision(revision)
    }
  }

  pub(super) fn from_import_metadata(metadata: &RevisionFormatMetadata) -> Self {
    Self {
      source_format: metadata.source_format.clone(),
      detected_format: metadata.detected_format.clone(),
      normalizer_version: metadata.normalizer_version.clone(),
      ignored_entries_count: metadata.ignored_entries_count,
      error_catalog_version: metadata.error_catalog_version.clone(),
      ..Self::unknown()
    }
  }

  pub(super) fn with_actor_user_id(mut self, actor_user_id: Option<UserId>) -> Self {
    self.actor_user_id = actor_user_id;
    self
  }

  pub(super) fn with_job_id(mut self, job_id: TemplateImportJobId) -> Self {
    self.job_id = Some(job_id);
    self
  }

  pub(super) fn with_template_id(mut self, template_id: TemplateCatalogEntryId) -> Self {
    self.template_id = Some(template_id);
    self
  }

  pub(super) fn with_revision_id(mut self, revision_id: TemplateRevisionId) -> Self {
    self.revision_id = Some(revision_id);
    self
  }

  pub(super) fn with_workspace_id(mut self, workspace_id: WorkspaceId) -> Self {
    self.workspace_id = Some(workspace_id);
    self
  }

  pub(super) fn with_policy_id(mut self, policy_id: WorkspaceTemplatePolicyId) -> Self {
    self.policy_id = Some(policy_id);
    self
  }

  pub(super) fn with_instance_id(mut self, instance_id: WorkspaceTemplateInstanceId) -> Self {
    self.instance_id = Some(instance_id);
    self
  }

  pub(super) fn with_error_code(mut self, error_code: impl Into<String>) -> Self {
    self.error_code = error_code.into();
    self
  }

  pub(super) fn with_import_metadata(
    mut self,
    source_format: impl Into<String>,
    detected_format: impl Into<String>,
    normalizer_version: impl Into<String>,
    ignored_entries_count: usize,
    error_catalog_version: impl Into<String>,
  ) -> Self {
    self.source_format = source_format.into();
    self.detected_format = detected_format.into();
    self.normalizer_version = normalizer_version.into();
    self.ignored_entries_count = ignored_entries_count.min(u32::MAX as usize) as u32;
    self.error_catalog_version = error_catalog_version.into();
    self
  }

  pub(super) fn emit(&self, level: Level, event_type: &'static str, message: &str) {
    let log = |level| match level {
      Level::ERROR => error!(
        audit_event = event_type,
        message = %message,
        actor_user_id = ?self.actor_user_id,
        job_id = ?self.job_id,
        template_id = ?self.template_id,
        revision_id = ?self.revision_id,
        workspace_id = ?self.workspace_id,
        policy_id = ?self.policy_id,
        instance_id = ?self.instance_id,
        source_format = %self.source_format,
        detected_format = %self.detected_format,
        normalizer_version = %self.normalizer_version,
        ignored_entries_count = self.ignored_entries_count,
        error_catalog_version = %self.error_catalog_version,
        error_code = %self.error_code,
      ),
      Level::WARN => warn!(
        audit_event = event_type,
        message = %message,
        actor_user_id = ?self.actor_user_id,
        job_id = ?self.job_id,
        template_id = ?self.template_id,
        revision_id = ?self.revision_id,
        workspace_id = ?self.workspace_id,
        policy_id = ?self.policy_id,
        instance_id = ?self.instance_id,
        source_format = %self.source_format,
        detected_format = %self.detected_format,
        normalizer_version = %self.normalizer_version,
        ignored_entries_count = self.ignored_entries_count,
        error_catalog_version = %self.error_catalog_version,
        error_code = %self.error_code,
      ),
      Level::INFO => info!(
        audit_event = event_type,
        message = %message,
        actor_user_id = ?self.actor_user_id,
        job_id = ?self.job_id,
        template_id = ?self.template_id,
        revision_id = ?self.revision_id,
        workspace_id = ?self.workspace_id,
        policy_id = ?self.policy_id,
        instance_id = ?self.instance_id,
        source_format = %self.source_format,
        detected_format = %self.detected_format,
        normalizer_version = %self.normalizer_version,
        ignored_entries_count = self.ignored_entries_count,
        error_catalog_version = %self.error_catalog_version,
        error_code = %self.error_code,
      ),
      Level::DEBUG => debug!(
        audit_event = event_type,
        message = %message,
        actor_user_id = ?self.actor_user_id,
        job_id = ?self.job_id,
        template_id = ?self.template_id,
        revision_id = ?self.revision_id,
        workspace_id = ?self.workspace_id,
        policy_id = ?self.policy_id,
        instance_id = ?self.instance_id,
        source_format = %self.source_format,
        detected_format = %self.detected_format,
        normalizer_version = %self.normalizer_version,
        ignored_entries_count = self.ignored_entries_count,
        error_catalog_version = %self.error_catalog_version,
        error_code = %self.error_code,
      ),
      Level::TRACE => trace!(
        audit_event = event_type,
        message = %message,
        actor_user_id = ?self.actor_user_id,
        job_id = ?self.job_id,
        template_id = ?self.template_id,
        revision_id = ?self.revision_id,
        workspace_id = ?self.workspace_id,
        policy_id = ?self.policy_id,
        instance_id = ?self.instance_id,
        source_format = %self.source_format,
        detected_format = %self.detected_format,
        normalizer_version = %self.normalizer_version,
        ignored_entries_count = self.ignored_entries_count,
        error_catalog_version = %self.error_catalog_version,
        error_code = %self.error_code,
      ),
    };

    log(level);
  }
}

pub(super) fn audit_error_code(err: &AuthError) -> &'static str {
  match err {
    AuthError::InvalidEmail => "INVALID_EMAIL",
    AuthError::WrongSignInCredentials => "WRONG_SIGN_IN_CREDENTIALS",
    AuthError::ActionForbidden => "ACTION_FORBIDDEN",
    AuthError::InvalidToken => "INVALID_TOKEN",
    AuthError::ExpiredToken => "EXPIRED_TOKEN",
    AuthError::TokenNotFound => "TOKEN_NOT_FOUND",
    AuthError::OauthStateExpired => "OAUTH_STATE_EXPIRED",
    AuthError::SignUpForbidden => "SIGN_UP_FORBIDDEN",
    AuthError::AuthenticationRequired => "AUTHENTICATION_REQUIRED",
    AuthError::NotFound(_) => "NOT_FOUND",
    AuthError::InvalidInput(_) => "INVALID_INPUT",
    AuthError::WorkspaceNameConflict { .. } => "WORKSPACE_NAME_CONFLICT",
    AuthError::WorkspaceOverviewRevisionConflict { .. } => "WORKSPACE_OVERVIEW_REVISION_CONFLICT",
    AuthError::StorageQuotaExceeded { .. } => "STORAGE_QUOTA_EXCEEDED",
    AuthError::UpdateTooLarge { .. } => "UPDATE_TOO_LARGE",
    AuthError::InvalidYjsUpdate => "INVALID_YJS_UPDATE",
    AuthError::YjsValidationUnavailable => "YJS_VALIDATION_UNAVAILABLE",
    AuthError::InvalidYjsStateVector => "INVALID_YJS_STATE_VECTOR",
    AuthError::DocSyncPayloadTooLarge { .. } => "DOC_SYNC_PAYLOAD_TOO_LARGE",
    AuthError::DocSyncCancelled => "DOC_SYNC_CANCELLED",
    AuthError::YjsDecoderUnavailable => "YJS_DECODER_UNAVAILABLE",
    AuthError::RowAttachment(_) => "ROW_ATTACHMENT_FAILED",
    AuthError::Storage(_) => "STORAGE_ERROR",
  }
}

pub(super) fn audit_payload(status: &str, message: &str, extra: Option<Value>, error: Option<&AuthError>) -> Value {
  let mut payload = serde_json::Map::new();
  payload.insert("status".to_string(), Value::String(status.to_string()));
  payload.insert("message".to_string(), Value::String(message.to_string()));
  if let Some(err) = error {
    payload.insert("error".to_string(), Value::String(err.to_string()));
    payload.insert(
      "error_code".to_string(),
      Value::String(audit_error_code(err).to_string()),
    );
  }
  if let Some(extra) = extra {
    match extra {
      Value::Object(extra_obj) => {
        for (key, value) in extra_obj {
          payload.insert(key, value);
        }
      }
      other => {
        payload.insert("extra".to_string(), other);
      }
    }
  }
  Value::Object(payload)
}

#[derive(Debug, Clone, Serialize)]
pub(super) struct TemplateImportStageSummary {
  name: &'static str,
  duration_ms: u128,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum TemplateRegistryOperation {
  Import,
  Reconcile,
  Export,
}

impl TemplateRegistryOperation {
  pub(super) fn as_str(self) -> &'static str {
    match self {
      Self::Import => "import",
      Self::Reconcile => "reconcile",
      Self::Export => "export",
    }
  }
}

#[derive(Debug, Clone, Serialize)]
pub(super) struct TemplateOperationErrorSummary {
  pub(super) operation: &'static str,
  pub(super) stage: &'static str,
  pub(super) code: String,
  pub(super) message: String,
  pub(super) path: Option<String>,
}

/// Persisted format metadata attached to a created template revision.
///
/// Kept as a typed value in the import flow to avoid leaking ad-hoc string
/// maps across call boundaries.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct RevisionFormatMetadata {
  pub(super) source_format: String,
  pub(super) detected_format: String,
  pub(super) normalizer_version: String,
  pub(super) ignored_entries_count: u32,
  pub(super) error_catalog_version: String,
  pub(super) normalization_warnings: Vec<NormalizationWarning>,
}

impl RevisionFormatMetadata {
  pub(super) fn from_import(
    source_format: bundle::BundleFormat,
    ignored_entries_count: usize,
    error_catalog_version: &'static str,
    normalization_warnings: Vec<NormalizationWarning>,
  ) -> Self {
    let normalized_input = !matches!(source_format, bundle::BundleFormat::TemplateBundle);
    Self {
      source_format: source_format.as_str().to_string(),
      // Revisions are stored in canonical template-bundle shape after import.
      detected_format: bundle::BundleFormat::TemplateBundle.as_str().to_string(),
      normalizer_version: if normalized_input {
        TEMPLATE_REGISTRY_NORMALIZER_VERSION.to_string()
      } else {
        "none".to_string()
      },
      ignored_entries_count: ignored_entries_count.min(u32::MAX as usize) as u32,
      error_catalog_version: error_catalog_version.to_string(),
      normalization_warnings,
    }
  }
}

pub(super) fn normalization_warnings_from_validation_warnings(
  warnings: &[bundle::ValidationError],
) -> Vec<NormalizationWarning> {
  warnings
    .iter()
    .map(|warning| NormalizationWarning {
      code: warning.code.clone(),
      message: warning.message.clone(),
      field: warning.field.clone(),
      path: warning.path.clone(),
    })
    .collect()
}

#[derive(Debug, Clone, Serialize)]
pub(super) struct TemplateImportJobSummary {
  pub(super) error_catalog_version: &'static str,
  status: &'static str,
  started_at: DateTime<Utc>,
  finished_at: Option<DateTime<Utc>>,
  pub(super) detected_format: Option<String>,
  pub(super) normalized: Option<bool>,
  pub(super) ignored_entries_count: Option<usize>,
  result_revision_id: Option<TemplateRevisionId>,
  stages: Vec<TemplateImportStageSummary>,
  pub(super) warnings: Vec<bundle::ValidationError>,
  validation_errors: Vec<bundle::ValidationError>,
  error: Option<TemplateOperationErrorSummary>,
  failed_stage: Option<&'static str>,
  #[serde(skip_serializing_if = "Option::is_none")]
  package: Option<Value>,
}

impl TemplateImportJobSummary {
  pub(super) fn new(started_at: DateTime<Utc>) -> Self {
    Self {
      error_catalog_version: TEMPLATE_REGISTRY_ERROR_CATALOG_VERSION,
      status: "pending",
      started_at,
      finished_at: None,
      detected_format: None,
      normalized: None,
      ignored_entries_count: None,
      result_revision_id: None,
      stages: Vec::new(),
      warnings: Vec::new(),
      validation_errors: Vec::new(),
      error: None,
      failed_stage: None,
      package: None,
    }
  }

  pub(super) fn push_stage(&mut self, name: &'static str, duration: std::time::Duration) {
    self.stages.push(TemplateImportStageSummary {
      name,
      duration_ms: duration.as_millis(),
    });
  }

  pub(super) fn complete(
    mut self,
    finished_at: DateTime<Utc>,
    result_revision_id: TemplateRevisionId,
    warnings: Vec<bundle::ValidationError>,
  ) -> Self {
    self.status = "completed";
    self.finished_at = Some(finished_at);
    self.result_revision_id = Some(result_revision_id);
    self.warnings = warnings;
    self
  }

  pub(super) fn fail(
    mut self,
    finished_at: DateTime<Utc>,
    failed_stage: &'static str,
    error: TemplateOperationErrorSummary,
    validation_errors: Vec<bundle::ValidationError>,
  ) -> Self {
    self.status = "failed";
    self.finished_at = Some(finished_at);
    self.failed_stage = Some(failed_stage);
    self.error = Some(error);
    self.validation_errors = validation_errors;
    self
  }

  pub(super) fn into_value(self) -> Value {
    serde_json::to_value(self).unwrap_or_else(|_| Value::Object(Default::default()))
  }
}

pub(super) fn template_operation_error_summary_from_message(
  operation: TemplateRegistryOperation,
  stage: &'static str,
  message: &str,
) -> TemplateOperationErrorSummary {
  let parsed_path = extract_json_pointer_from_error_message(message);

  if let Some((code, rest)) = message.split_once(": ")
    && !code.is_empty()
    && code
      .chars()
      .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
  {
    return TemplateOperationErrorSummary {
      operation: operation.as_str(),
      stage,
      code: code.to_string(),
      message: rest.to_string(),
      path: parsed_path,
    };
  }

  TemplateOperationErrorSummary {
    operation: operation.as_str(),
    stage,
    code: "IMPORT_FAILED".to_string(),
    message: message.to_string(),
    path: parsed_path,
  }
}

pub(super) fn extract_json_pointer_from_error_message(message: &str) -> Option<String> {
  // Shared import diagnostics use both "at /path" and prose ending in
  // "/path"; keep the structured report independent of that wording.
  message.split_whitespace().rev().find_map(|part| {
    let path = part.trim_end_matches(&[')', '.', ',', ';', ':'][..]);
    path.starts_with('/').then(|| path.to_string())
  })
}

pub(super) fn derive_release_notes(manifest: &Value, fallback_description: Option<&str>) -> Option<String> {
  let from_manifest = manifest
    .as_object()
    .and_then(|obj| {
      obj
        .get("release_notes")
        .or_else(|| obj.get("releaseNotes"))
        .and_then(Value::as_str)
    })
    .map(str::trim)
    .filter(|text| !text.is_empty())
    .map(ToString::to_string);

  if from_manifest.is_some() {
    return from_manifest;
  }

  fallback_description
    .map(str::trim)
    .filter(|text| !text.is_empty())
    .map(ToString::to_string)
}

pub(super) fn is_workspace_instance_unique_violation(err: &AuthError) -> bool {
  match err {
    AuthError::Storage(message) => {
      message.contains("workspace_template_instances_workspace_id_template_id_key")
        || message.contains("duplicate key value violates unique constraint")
    }
    _ => false,
  }
}

pub(super) fn template_operation_error_summary_from_auth_error(
  operation: TemplateRegistryOperation,
  stage: &'static str,
  err: &AuthError,
) -> TemplateOperationErrorSummary {
  match err {
    AuthError::InvalidInput(message) => template_operation_error_summary_from_message(operation, stage, message),
    AuthError::Storage(message) => TemplateOperationErrorSummary {
      operation: operation.as_str(),
      stage,
      code: "STORAGE_ERROR".to_string(),
      message: message.clone(),
      path: None,
    },
    _ => TemplateOperationErrorSummary {
      operation: operation.as_str(),
      stage,
      code: "IMPORT_FAILED".to_string(),
      message: err.to_string(),
      path: None,
    },
  }
}

pub(super) fn template_operation_error_summary_from_validation_error(
  operation: TemplateRegistryOperation,
  stage: &'static str,
  error: &bundle::ValidationError,
) -> TemplateOperationErrorSummary {
  TemplateOperationErrorSummary {
    operation: operation.as_str(),
    stage,
    code: error.code.clone(),
    message: error.message.clone(),
    path: error.path.clone(),
  }
}

pub(super) struct TemplateRegistryMetricGuard {
  telemetry: Option<Arc<TelemetryService>>,
  failure_event: &'static str,
  normalized: bool,
  rejected: bool,
  finished: bool,
}

impl TemplateRegistryMetricGuard {
  pub(super) fn new(telemetry: Option<Arc<TelemetryService>>, failure_event: &'static str) -> Self {
    Self {
      telemetry,
      failure_event,
      normalized: false,
      rejected: false,
      finished: false,
    }
  }

  pub(super) fn record(&self, event_name: &'static str) {
    if let Some(telemetry) = &self.telemetry {
      telemetry.record_events(&[json!({ "eventName": event_name })]);
    }
  }

  pub(super) fn mark_normalized(&mut self) {
    if !self.normalized {
      self.normalized = true;
      self.record(TEMPLATE_IMPORT_FORMAT_NORMALIZED_EVENT);
    }
  }

  pub(super) fn mark_rejected(&mut self) {
    if !self.rejected {
      self.rejected = true;
      self.record(TEMPLATE_IMPORT_FORMAT_REJECTED_EVENT);
    }
  }

  pub(super) fn mark_success(&mut self, event_name: &'static str) {
    self.finished = true;
    self.record(event_name);
  }
}

impl Drop for TemplateRegistryMetricGuard {
  fn drop(&mut self) {
    if self.finished {
      return;
    }

    self.record(self.failure_event);
  }
}

pub(super) struct TemplateImportJobTracker<'a> {
  store: &'a dyn TemplateRegistryStore,
  job: TemplateImportJob,
  report: TemplateImportJobSummary,
}

impl<'a> TemplateImportJobTracker<'a> {
  pub(super) async fn start(store: &'a dyn TemplateRegistryStore, created_by: Option<UserId>) -> AuthResult<Self> {
    let started_at = Utc::now();
    let mut job = TemplateImportJob {
      id: uuid::Uuid::new_v4(),
      uploaded_blob_id: None,
      result_revision_id: None,
      state: JobState::Pending,
      validation_report: Some(TemplateImportJobSummary::new(started_at).into_value()),
      created_by,
      started_at: Some(started_at),
      finished_at: None,
    };
    store.create_import_job(&job).await?;

    let mut report = TemplateImportJobSummary::new(started_at);
    report.status = "running";
    job.state = JobState::Running;
    job.validation_report = Some(report.clone().into_value());
    if let Err(err) = store.update_import_job(&job).await {
      warn!(job_id = %job.id, error = %err, "template.import.job_update_failed");
    }

    Ok(Self { store, job, report })
  }

  pub(super) fn id(&self) -> TemplateImportJobId {
    self.job.id
  }

  pub(super) fn report_snapshot(&self) -> TemplateImportJobSummary {
    self.report.clone()
  }

  pub(super) fn set_report(&mut self, report: TemplateImportJobSummary) {
    self.report = report;
  }

  pub(super) async fn fail(
    &mut self,
    stage: &'static str,
    error: TemplateOperationErrorSummary,
    validation_errors: Vec<bundle::ValidationError>,
  ) {
    let finished_at = Utc::now();
    self.report = self.report.clone().fail(finished_at, stage, error, validation_errors);
    self.job.state = JobState::Failed;
    self.job.finished_at = Some(finished_at);
    self.job.validation_report = Some(self.report.clone().into_value());
    if let Err(update_err) = self.store.update_import_job(&self.job).await {
      warn!(
        job_id = %self.job.id,
        error = %update_err,
        "template.import.job_finalize_failed"
      );
    }
  }

  pub(super) async fn complete(
    &mut self,
    result_revision_id: TemplateRevisionId,
    warnings: Vec<bundle::ValidationError>,
    uploaded_blob_id: Option<String>,
  ) {
    let finished_at = Utc::now();
    self.report = self.report.clone().complete(finished_at, result_revision_id, warnings);
    self.job.state = JobState::Completed;
    self.job.result_revision_id = Some(result_revision_id);
    self.job.uploaded_blob_id = uploaded_blob_id;
    self.job.finished_at = Some(finished_at);
    self.job.validation_report = Some(self.report.clone().into_value());
    if let Err(update_err) = self.store.update_import_job(&self.job).await {
      warn!(
        job_id = %self.job.id,
        error = %update_err,
        "template.import.job_finalize_failed"
      );
    }
  }
}

impl TemplateRegistryService {
  pub(super) async fn record_audit_event(
    &self,
    level: Level,
    action: TemplateRegistryAuditAction,
    event_type: &'static str,
    context: &TemplateAuditContext,
    message: &str,
    payload_json: Option<Value>,
  ) {
    if let Err(err) = self
      .persist_audit_event(level, action, event_type, context, message, payload_json)
      .await
    {
      warn!(
        audit_event = event_type,
        error = %err,
        "failed to persist template registry audit event"
      );
    }
  }

  pub(super) async fn persist_audit_event(
    &self,
    level: Level,
    action: TemplateRegistryAuditAction,
    event_type: &'static str,
    context: &TemplateAuditContext,
    message: &str,
    payload_json: Option<Value>,
  ) -> AuthResult<()> {
    context.emit(level, event_type, message);

    let event = TemplateRegistryAuditEvent {
      id: uuid::Uuid::new_v4(),
      action,
      event_type: event_type.to_string(),
      actor_user_id: context.actor_user_id,
      template_id: context.template_id,
      revision_id: context.revision_id,
      workspace_id: context.workspace_id,
      policy_id: context.policy_id,
      instance_id: context.instance_id,
      import_job_id: context.job_id,
      source_format: Some(context.source_format.clone()),
      detected_format: Some(context.detected_format.clone()),
      normalizer_version: Some(context.normalizer_version.clone()),
      ignored_entries_count: Some(context.ignored_entries_count),
      error_catalog_version: Some(context.error_catalog_version.clone()),
      error_code: Some(context.error_code.clone()),
      payload_json,
      created_at: Utc::now(),
    };

    self.store.create_audit_event(&event).await
  }
}
