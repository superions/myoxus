// SPDX-License-Identifier: AGPL-3.0-or-later
//! Concrete [`McpPhase6OpsServices`] and [`McpTranscriptionServices`] adapters
//! backed by [`ApiState`].
//!
//! Bridges the authoritative Rust server owners:
//! - XWS (`WorkspaceContentControlService`)
//! - Git Sync (`SqlxGitSyncStore`, `EffectiveGitSyncPolicy`, `git_sync_engine::dispatch`,
//!   `git_sync_engine::conflicts`)
//! - User Inbox Notifications (`NotificationService` Phases 1–2 only; locked
//!   Phase 3 contributor notifications `DNOT-06`–`DNOT-07` remain excluded),
//!   workspace recent activity, redacted document audit projection
//!   (`DocumentAuditProjectionStore`), and read-only user preferences
//! - Workspace & document branding + PDF export settings
//!   (`myoxus_infrastructure::branding`, `PdfWorkspaceBrandAssetRepository`,
//!   `PdfWorkspaceTemplateAssignmentRepository`)
//! - Audio transcription (`TranscriptionRuntime`, `TranscriptionPipeline`,
//!   `TranscriptionResultsService`) behind a separate optional
//!   [`McpTranscriptionServices`] capability so STT tools remain hidden from
//!   `tools/list` whenever STT is unconfigured or disabled.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::Utc;
use myoxus_application::audit::{AuditActor, DocumentAuditEntry, DocumentAuditFilter};
use myoxus_application::auth::AuthError;
use myoxus_application::mcp::phase6_ops::{
  BrandAssetSummaryOutput, DocAuditActorOutput, DocAuditEntryOutput, DocAuditListInput, DocAuditListOutput,
  DocAuditTargetOutput, DocumentBrandColorPaletteOutput, DocumentBrandingOutput, DocumentBrandingUpdateInput,
  GitSyncBindingsListOutput, GitSyncConflictAuthzTarget, GitSyncConflictKindInput, GitSyncConflictResolutionInput,
  GitSyncConflictResolveInput, GitSyncConflictResolveOutput, GitSyncConflictsListOutput, GitSyncDirectionInput,
  GitSyncDocBindingOutput, GitSyncDocConflictOutput, GitSyncFileBindingOutput, GitSyncFileConflictOutput,
  GitSyncFileDiagnosticOutput, GitSyncMirrorStorageOutput, GitSyncProfileSummaryOutput, GitSyncRunOutput,
  GitSyncRunsListOutput, GitSyncStatusOutput, GitSyncTriggerOutput, MAX_GIT_SYNC_CONFLICT_CONTENT_BYTES,
  MAX_GIT_SYNC_MANUAL_MERGE_BYTES, McpPhase6OpsError, McpPhase6OpsResult, McpPhase6OpsServices,
  McpTranscriptionServices, NotificationEdgeOutput, NotificationItemOutput, NotificationListInput,
  NotificationListOutput, NotificationMarkAllReadOutput, NotificationMarkReadOutput, NotificationPageInfoOutput,
  OrganizationIdentitySummaryOutput, PdfExportSettingsOutput, PdfExportSettingsUpdateInput, RecentActivityMemberOutput,
  ThemeCatalogEntryOutput, ThemeFontFamilySummaryOutput, ThemeSummaryOutput, ThemeTypographyStyleSummaryOutput,
  TranscriptionJobOutput, TranscriptionSegmentOutput, UserEditorPreferencesOutput, UserNotificationPreferencesOutput,
  UserPreferencesOutput, WorkspaceBrandingOutput, WorkspaceRecentActivityItemOutput, WorkspaceRecentActivityOutput,
  WorkspaceThemeCatalogOutput, XwsConfirmationInput, XwsConfirmationOutput, XwsConflictOutput, XwsExecuteInput,
  XwsGitSyncChoice, XwsGitSyncSummaryOutput, XwsKindCountOutput, XwsMembershipImpactOutput, XwsOperationKind,
  XwsOperationOutput, XwsPreflightInput, XwsPreflightOutput, XwsResourceKind, XwsResourceOutput, XwsUndoInput,
  XwsUndoOutput,
};
use myoxus_application::notification::{NotificationEdge, NotificationListRequest};
use myoxus_application::permission::{AccessController, DocResource, WorkspaceResource};
use myoxus_application::workspace_content_operation::control::{WorkspaceContentPreflightResult, reserved_target_id};
use myoxus_application::workspace_content_operation::preflight::WorkspaceContentConflictKind;
use myoxus_application::workspace_content_operation::{
  WorkspaceContentGitSyncChoice, WorkspaceContentGitSyncSummary, WorkspaceContentOperationRequest,
  WorkspaceContentOperationSelection, WorkspaceContentOperationStatusProjection,
};
use myoxus_domain::entities::{CopilotJobState, DocKind, PdfWorkspaceBrandAsset, WorkspaceRole};
use myoxus_domain::git_sync::{
  ConflictResolution, GitSyncBinding, GitSyncConflict, GitSyncFileBinding, GitSyncFileConflict, GitSyncFileDiagnostic,
  GitSyncFileDiagnosticKind, GitSyncProfile, GitSyncRun, GitSyncRunSource, GitSyncSourceFormat, OfficeSyncMode,
  PartialSessionStatus, StandaloneFileMode, SyncDirection, allowed_file_conflict_resolutions,
  allowed_resolutions_for_conflict,
};
use myoxus_domain::permission::{DocAction, WorkspaceAction};
use myoxus_domain::repositories::{PdfExportSettingsPatch, RepositoryError};
use myoxus_domain::scheduling::CronMisfirePolicy;
use myoxus_domain::transcription::{AudioJobResult, TranscriptionResultQuery};
use myoxus_domain::workspace_content_operation::{
  TargetMembershipConfirmation, WorkspaceContentBlocker, WorkspaceContentConfirmation, WorkspaceContentErrorCode,
  WorkspaceContentOperationKind, WorkspaceContentOperationRecord, WorkspaceContentResourceKind,
  WorkspaceContentResourceRef,
};
use serde_json::{Value, json};
use tracing::{instrument, warn};
use uuid::Uuid;

use crate::state::ApiState;

// ─── Concrete Adapters & Builders ────────────────────────────────────────────

/// `ApiState`-backed implementation of [`McpPhase6OpsServices`].
#[derive(Clone)]
pub(crate) struct ApiMcpPhase6OpsServices {
  state: ApiState,
}

impl ApiMcpPhase6OpsServices {
  pub(crate) fn new(state: ApiState) -> Self {
    Self { state }
  }
}

/// Construct the authoritative [`McpPhase6OpsServices`] adapter for `McpToolState`.
pub(crate) fn build_phase6_ops_services(state: &ApiState) -> Arc<dyn McpPhase6OpsServices> {
  Arc::new(ApiMcpPhase6OpsServices::new(state.clone()))
}

/// `ApiState`-backed implementation of [`McpTranscriptionServices`].
#[derive(Clone)]
pub(crate) struct ApiMcpTranscriptionServices {
  state: ApiState,
}

impl ApiMcpTranscriptionServices {
  pub(crate) fn new(state: ApiState) -> Self {
    Self { state }
  }
}

/// Construct the optional [`McpTranscriptionServices`] adapter for `McpToolState`.
///
/// Returns `None` whenever speech-to-text is disabled or unconfigured so both
/// `transcription_submit` and `transcription_status_get` remain hidden from
/// `tools/list` and fail closed on direct invocation.
pub(crate) fn build_transcription_services(state: &ApiState) -> Option<Arc<dyn McpTranscriptionServices>> {
  let effective = state
    .config_overrides
    .try_read()
    .ok()
    .map(|overrides| {
      crate::config_reload::EffectiveConfig::new(Arc::clone(&state.config_file_baseline), Arc::new(overrides.clone()))
        .transcription()
    })
    .unwrap_or_else(|| state.config.transcription.clone());
  if !(effective.enabled && effective.configured()) {
    return None;
  }
  Some(Arc::new(ApiMcpTranscriptionServices::new(state.clone())))
}

// ─── Error & Label Helpers ───────────────────────────────────────────────────

fn map_auth_err(err: AuthError) -> McpPhase6OpsError {
  match err {
    AuthError::ActionForbidden | AuthError::AuthenticationRequired | AuthError::SignUpForbidden => {
      McpPhase6OpsError::Forbidden("Permission denied".to_string())
    }
    AuthError::NotFound(what) => McpPhase6OpsError::NotFound(format!("{what} not found")),
    AuthError::InvalidInput(msg) => McpPhase6OpsError::InvalidInput(msg),
    AuthError::WorkspaceOverviewRevisionConflict { .. } | AuthError::WorkspaceNameConflict { .. } => {
      McpPhase6OpsError::Conflict(err.to_string())
    }
    AuthError::DocSyncPayloadTooLarge { .. } | AuthError::UpdateTooLarge { .. } => {
      McpPhase6OpsError::TooLarge("Payload exceeds supported limit".to_string())
    }
    AuthError::Storage(msg) => McpPhase6OpsError::Unavailable(msg),
    other => McpPhase6OpsError::Internal(other.to_string()),
  }
}

fn map_xws_err(err: AuthError) -> McpPhase6OpsError {
  match &err {
    AuthError::InvalidInput(code) => {
      if let Some(parsed) = WorkspaceContentErrorCode::parse(code) {
        let msg = match parsed.safe_message() {
          Some(safe) => format!("{}: {safe}", parsed.as_str()),
          None => parsed.as_str().to_string(),
        };
        return McpPhase6OpsError::InvalidInput(msg);
      }
      if code == "XWS_PREFLIGHT_STALE" {
        return McpPhase6OpsError::Conflict(
          "XWS_PREFLIGHT_STALE: preflight revision is stale; run workspace_content_op_preflight again".to_string(),
        );
      }
      McpPhase6OpsError::InvalidInput(code.clone())
    }
    AuthError::NotFound(code) => {
      if let Some(parsed) = WorkspaceContentErrorCode::parse(code) {
        return McpPhase6OpsError::NotFound(parsed.as_str().to_string());
      }
      McpPhase6OpsError::NotFound(format!("{code} not found"))
    }
    AuthError::ActionForbidden | AuthError::AuthenticationRequired | AuthError::SignUpForbidden => {
      McpPhase6OpsError::Forbidden("Permission denied for workspace content operation".to_string())
    }
    AuthError::Storage(code) => {
      let parsed = WorkspaceContentErrorCode::parse(code).unwrap_or(WorkspaceContentErrorCode::StorageUnavailable);
      McpPhase6OpsError::Unavailable(parsed.as_str().to_string())
    }
    _ => map_auth_err(err),
  }
}

fn map_repo_err(err: RepositoryError) -> McpPhase6OpsError {
  match err {
    RepositoryError::NotFound(what) => McpPhase6OpsError::NotFound(format!("{what} not found")),
    RepositoryError::Conflict(msg) => McpPhase6OpsError::Conflict(msg.to_string()),
    RepositoryError::Validation(msg) => McpPhase6OpsError::InvalidInput(msg),
    RepositoryError::Storage(msg) => McpPhase6OpsError::Internal(msg),
  }
}

fn doc_kind_label(kind: DocKind) -> &'static str {
  match kind {
    DocKind::Content => "content",
    DocKind::Template => "template",
    DocKind::System => "system",
    DocKind::DatabaseRow => "database_row",
    DocKind::Overview => "overview",
    DocKind::Guide => "guide",
    DocKind::Internal => "internal",
  }
}

fn workspace_role_label(role: WorkspaceRole) -> &'static str {
  match role {
    WorkspaceRole::Owner => "Owner",
    WorkspaceRole::Admin => "Admin",
    WorkspaceRole::Manager => "Manager",
    WorkspaceRole::Collaborator => "Collaborator",
    WorkspaceRole::Commenter => "Commenter",
    WorkspaceRole::Reader => "Reader",
    WorkspaceRole::External => "External",
  }
}

fn parse_target_member_role(raw: &str) -> McpPhase6OpsResult<WorkspaceRole> {
  match raw.trim().to_ascii_lowercase().as_str() {
    "admin" => Ok(WorkspaceRole::Admin),
    "manager" => Ok(WorkspaceRole::Manager),
    "collaborator" => Ok(WorkspaceRole::Collaborator),
    "commenter" => Ok(WorkspaceRole::Commenter),
    "reader" => Ok(WorkspaceRole::Reader),
    other => Err(McpPhase6OpsError::InvalidInput(format!(
      "Invalid membership confirmation role '{other}'; expected Admin, Manager, Collaborator, Commenter, or Reader"
    ))),
  }
}

fn xws_blocker_label(blocker: WorkspaceContentBlocker) -> &'static str {
  match blocker {
    WorkspaceContentBlocker::PermissionDenied => "permission_denied",
    WorkspaceContentBlocker::BrokenReference => "broken_reference",
    WorkspaceContentBlocker::TargetPolicy => "target_policy",
    WorkspaceContentBlocker::MembershipPermission => "membership_permission",
    WorkspaceContentBlocker::PublicShareConflict => "public_share_conflict",
    WorkspaceContentBlocker::WorkspaceNameConflict => "workspace_name_conflict",
    WorkspaceContentBlocker::OwnershipUnsupported => "ownership_unsupported",
    WorkspaceContentBlocker::ExternalDeployment => "external_deployment",
    WorkspaceContentBlocker::GitSyncScopeAmbiguous => "git_sync_scope_ambiguous",
    WorkspaceContentBlocker::GitSyncOwnershipUnproven => "git_sync_ownership_unproven",
    WorkspaceContentBlocker::GitSyncConflicts => "git_sync_conflicts",
    WorkspaceContentBlocker::GitSyncManagementDenied => "git_sync_management_denied",
    WorkspaceContentBlocker::GitSyncBusy => "git_sync_busy",
    WorkspaceContentBlocker::GitSyncHandoffUnavailable => "git_sync_handoff_unavailable",
  }
}

fn xws_conflict_kind_label(kind: WorkspaceContentConflictKind) -> &'static str {
  match kind {
    WorkspaceContentConflictKind::Key => "key",
    WorkspaceContentConflictKind::Schema => "schema",
    WorkspaceContentConflictKind::PublicSharing => "public_sharing",
  }
}

fn xws_git_choice_label(choice: WorkspaceContentGitSyncChoice) -> &'static str {
  match choice {
    WorkspaceContentGitSyncChoice::Move => "move",
    WorkspaceContentGitSyncChoice::Disconnect => "disconnect",
  }
}

fn map_xws_resource(resource: &WorkspaceContentResourceRef) -> XwsResourceOutput {
  XwsResourceOutput {
    workspace_id: resource.workspace_id(),
    kind: resource.kind().as_str().to_string(),
    id: resource.resource_id().to_string(),
  }
}

fn map_xws_git_summary(summary: &WorkspaceContentGitSyncSummary) -> XwsGitSyncSummaryOutput {
  XwsGitSyncSummaryOutput {
    is_undo: summary.is_undo,
    choice: xws_git_choice_label(summary.choice).to_string(),
    repository: redact_embedded_url_credentials(&summary.repository),
    branch: summary.branch.clone(),
    source_profile_id: summary.source_profile_id,
    new_root: summary.new_root.clone(),
    own_manifest: summary.own_manifest.clone(),
    intended_enabled: summary.intended_enabled,
  }
}

fn map_xws_record(record: WorkspaceContentOperationRecord, origin_operation_id: Option<Uuid>) -> XwsOperationOutput {
  XwsOperationOutput {
    id: record.id,
    kind: record.kind.as_str().to_string(),
    source_workspace_id: record.source_workspace_id,
    target_workspace_id: record.target_workspace_id,
    status: record.status.as_str().to_string(),
    revision: record.preview_revision,
    error_code: record.error.as_ref().map(|e| e.code.as_str().to_string()),
    error_phase: record.error.as_ref().and_then(|e| e.phase.clone()),
    error_message: record.error.as_ref().map(|e| e.message().to_string()),
    origin_operation_id,
    git_sync_pending: false,
    git_sync_error_code: None,
    git_sync_retry_exhausted: false,
    git_sync: None,
  }
}

fn map_xws_projection(projection: WorkspaceContentOperationStatusProjection) -> XwsOperationOutput {
  let mut out = map_xws_record(projection.record, projection.origin_operation_id);
  if let Some(git) = projection.git_sync {
    out.git_sync_pending = git.pending;
    out.git_sync_error_code = git.error_code.map(|c| c.as_str().to_string());
    out.git_sync_retry_exhausted = git.retry_exhausted;
    out.git_sync = Some(map_xws_git_summary(&git.summary));
  }
  out
}

fn map_xws_preflight(
  result: WorkspaceContentPreflightResult,
  origin_operation_id: Option<Uuid>,
) -> McpPhase6OpsResult<XwsPreflightOutput> {
  let preflight = result.preflight;
  let mut membership_impacts = Vec::with_capacity(preflight.membership_impacts.len());
  for impact in &preflight.membership_impacts {
    let required_capability = match impact.required_action {
      WorkspaceAction::UsersManage => "UsersManage",
      WorkspaceAction::AdministratorsManage => "AdministratorsManage",
      _ => {
        return Err(McpPhase6OpsError::InvalidInput(
          "workspace content membership capability is invalid".to_string(),
        ));
      }
    };
    membership_impacts.push(XwsMembershipImpactOutput {
      user_id: impact.impact.user_id,
      current_role: impact.impact.current_role.map(|r| workspace_role_label(r).to_string()),
      required_role: workspace_role_label(impact.impact.required_role).to_string(),
      required_capability: required_capability.to_string(),
    });
  }

  let permission_denied = preflight.blockers.contains(&WorkspaceContentBlocker::PermissionDenied);
  let git_sync_denied = preflight
    .blockers
    .contains(&WorkspaceContentBlocker::GitSyncManagementDenied);

  let git_sync = if permission_denied || git_sync_denied {
    None
  } else {
    preflight
      .git_sync_plan
      .as_ref()
      .map(|plan| map_xws_git_summary(&WorkspaceContentGitSyncSummary::from(plan)))
  };
  let missing_resources = if permission_denied {
    // Do not expose graph-derived identities from content the actor cannot read.
    Vec::new()
  } else {
    preflight.graph.missing_resources.iter().map(map_xws_resource).collect()
  };

  let required_confirmations = preflight
    .required_confirmations
    .iter()
    .map(|conf| match conf {
      WorkspaceContentConfirmation::AddTargetMember { membership } => XwsConfirmationOutput {
        kind: "add_target_member".to_string(),
        user_id: Some(membership.user_id()),
        role: Some(workspace_role_label(membership.role()).to_string()),
        resource: None,
      },
      WorkspaceContentConfirmation::CopyDocumentAcl { resource } => XwsConfirmationOutput {
        kind: "copy_document_acl".to_string(),
        user_id: None,
        role: None,
        resource: Some(map_xws_resource(resource)),
      },
      WorkspaceContentConfirmation::DisablePublicShare { resource } => XwsConfirmationOutput {
        kind: "disable_public_share".to_string(),
        user_id: None,
        role: None,
        resource: Some(map_xws_resource(resource)),
      },
    })
    .collect();

  let conflicts = preflight
    .graph
    .conflicts
    .iter()
    .map(|c| XwsConflictOutput {
      kind: xws_conflict_kind_label(c.kind).to_string(),
      resource: map_xws_resource(&c.resource),
      suggested_name: c.suggested_name.clone(),
    })
    .collect();

  let resource_counts = preflight
    .graph
    .kind_counts
    .iter()
    .map(|kc| XwsKindCountOutput {
      kind: kc.kind.as_str().to_string(),
      count: kc.count,
    })
    .collect();

  let resource_count = preflight.graph.resources.len();
  let membership_impact_count = membership_impacts.len();

  Ok(XwsPreflightOutput {
    operation: map_xws_record(result.operation, origin_operation_id),
    revision: preflight.revision,
    blockers: preflight
      .blockers
      .iter()
      .copied()
      .map(|b| xws_blocker_label(b).to_string())
      .collect(),
    git_sync,
    missing_resources,
    required_confirmations,
    membership_impacts,
    conflicts,
    resource_counts,
    resource_count,
    membership_impact_count,
  })
}

fn to_domain_xws_resource_kind(kind: XwsResourceKind) -> WorkspaceContentResourceKind {
  match kind {
    XwsResourceKind::Document => WorkspaceContentResourceKind::Document,
    XwsResourceKind::Database => WorkspaceContentResourceKind::Database,
    XwsResourceKind::Folder => WorkspaceContentResourceKind::Folder,
    XwsResourceKind::Tag => WorkspaceContentResourceKind::Tag,
    XwsResourceKind::Blob => WorkspaceContentResourceKind::Blob,
  }
}

fn to_domain_xws_confirmations(
  inputs: Vec<XwsConfirmationInput>,
) -> McpPhase6OpsResult<Vec<WorkspaceContentConfirmation>> {
  let mut out = Vec::with_capacity(inputs.len());
  for input in inputs {
    match input {
      XwsConfirmationInput::AddTargetMember { user_id, role } => {
        let role = parse_target_member_role(&role)?;
        let membership = TargetMembershipConfirmation::new(user_id, role)
          .map_err(|_| McpPhase6OpsError::InvalidInput("membership confirmation is invalid".to_string()))?;
        out.push(WorkspaceContentConfirmation::AddTargetMember { membership });
      }
      XwsConfirmationInput::CopyDocumentAcl {
        workspace_id,
        resource_kind,
        id,
      } => {
        let resource = WorkspaceContentResourceRef::new(workspace_id, to_domain_xws_resource_kind(resource_kind), id)
          .map_err(|_| McpPhase6OpsError::InvalidInput("confirmation resource is invalid".to_string()))?;
        out.push(WorkspaceContentConfirmation::CopyDocumentAcl { resource });
      }
    }
  }
  Ok(out)
}

// ─── Credential & Audit Redaction Helpers ────────────────────────────────────

/// Strip embedded `userinfo@` credentials from any URL (`https://user:pat@host/...`,
/// `ssh://user:pass@host/...`) so repository URLs or error diagnostics can never
/// leak secrets into MCP responses.
fn redact_embedded_url_credentials(input: &str) -> String {
  let mut out = String::with_capacity(input.len());
  let mut rest = input;
  while let Some(idx) = rest.find("://") {
    let (before, after_scheme) = rest.split_at(idx + 3);
    out.push_str(before);
    let token_end = after_scheme
      .find(|ch: char| ch.is_whitespace() || matches!(ch, '"' | '\'' | ')' | '>' | ']'))
      .unwrap_or(after_scheme.len());
    let (token, tail) = after_scheme.split_at(token_end);
    let authority_end = token.find(['/', '?', '#']).unwrap_or(token.len());
    let (authority, path_part) = token.split_at(authority_end);
    if let Some((_, host_part)) = authority.rsplit_once('@') {
      out.push_str("[REDACTED]@");
      out.push_str(host_part);
      out.push_str(path_part);
    } else {
      out.push_str(token);
    }
    rest = tail;
  }
  out.push_str(rest);
  out
}

fn truncate_utf8_bytes(input: &str, max_bytes: usize) -> (String, bool) {
  if input.len() <= max_bytes {
    return (input.to_string(), false);
  }
  let mut boundary = max_bytes;
  while boundary > 0 && !input.is_char_boundary(boundary) {
    boundary -= 1;
  }
  (input[..boundary].to_string(), true)
}

fn cron_misfire_label(policy: CronMisfirePolicy) -> &'static str {
  match policy {
    CronMisfirePolicy::Skip => "Skip",
    CronMisfirePolicy::RunOnce => "RunOnce",
  }
}

fn office_sync_mode_label(mode: OfficeSyncMode) -> &'static str {
  match mode {
    OfficeSyncMode::ConvertDocumentsOnly => "ConvertDocumentsOnly",
    OfficeSyncMode::ConvertAll => "ConvertAll",
    OfficeSyncMode::AttachmentPage => "AttachmentPage",
  }
}

fn standalone_file_mode_label(mode: StandaloneFileMode) -> &'static str {
  match mode {
    StandaloneFileMode::AttachmentPages => "AttachmentPages",
    StandaloneFileMode::DocumentsOnly => "DocumentsOnly",
    StandaloneFileMode::RawFiles => "RawFiles",
  }
}

fn source_format_label(format: GitSyncSourceFormat) -> &'static str {
  match format {
    GitSyncSourceFormat::Markdown => "Markdown",
    GitSyncSourceFormat::Docx => "Docx",
    GitSyncSourceFormat::Odt => "Odt",
    GitSyncSourceFormat::Pptx => "Pptx",
    GitSyncSourceFormat::BinaryDocument => "BinaryDocument",
  }
}

fn file_diagnostic_kind_label(kind: GitSyncFileDiagnosticKind) -> &'static str {
  match kind {
    GitSyncFileDiagnosticKind::MimeDenied => "MimeDenied",
    GitSyncFileDiagnosticKind::MimeWarned => "MimeWarned",
    GitSyncFileDiagnosticKind::PasswordProtected => "PasswordProtected",
    GitSyncFileDiagnosticKind::ConversionFailed => "ConversionFailed",
    GitSyncFileDiagnosticKind::SizeLimitExceeded => "SizeLimitExceeded",
    GitSyncFileDiagnosticKind::AmbiguousFolder => "AmbiguousFolder",
  }
}

fn conflict_resolution_label(r: ConflictResolution) -> Option<&'static str> {
  match r {
    ConflictResolution::Open => None,
    ConflictResolution::MyoxusWins => Some("MyoxusWins"),
    ConflictResolution::GitWins => Some("GitWins"),
    ConflictResolution::ManualMerge => Some("ManualMerge"),
    ConflictResolution::Dismissed => Some("Dismissed"),
  }
}

fn map_conflict_resolution_input(r: GitSyncConflictResolutionInput) -> ConflictResolution {
  match r {
    GitSyncConflictResolutionInput::MyoxusWins => ConflictResolution::MyoxusWins,
    GitSyncConflictResolutionInput::GitWins => ConflictResolution::GitWins,
    GitSyncConflictResolutionInput::ManualMerge => ConflictResolution::ManualMerge,
    GitSyncConflictResolutionInput::Dismissed => ConflictResolution::Dismissed,
  }
}

fn map_conflict_resolution_err(err: crate::git_sync_engine::conflicts::ConflictResolutionError) -> McpPhase6OpsError {
  use crate::git_sync_engine::conflicts::ConflictResolutionError;
  match err {
    ConflictResolutionError::AlreadyResolved(_) => McpPhase6OpsError::Conflict(err.to_string()),
    ConflictResolutionError::Busy(_) => McpPhase6OpsError::Conflict(redact_embedded_url_credentials(&err.to_string())),
    ConflictResolutionError::InvalidResolution(_) => McpPhase6OpsError::InvalidInput(err.to_string()),
    ConflictResolutionError::Validation(details) => {
      let lower = details.to_ascii_lowercase();
      if lower.starts_with("storage failure:") || lower.contains("error returned from database") {
        warn!(
          error = %redact_embedded_url_credentials(&details),
          "Git Sync conflict resolution storage/DB error surfaced through validation boundary via MCP"
        );
        McpPhase6OpsError::Internal("Storage operation failed while resolving conflict".to_string())
      } else {
        McpPhase6OpsError::InvalidInput(redact_embedded_url_credentials(&details))
      }
    }
    ConflictResolutionError::NotFound(_) => McpPhase6OpsError::NotFound(err.to_string()),
    ConflictResolutionError::Git(details) => {
      warn!(
        error = %redact_embedded_url_credentials(&details),
        "Git Sync conflict resolution Git operation failed via MCP"
      );
      McpPhase6OpsError::Unavailable("Git operation failed while resolving conflict".to_string())
    }
    ConflictResolutionError::Storage(details) => {
      warn!(
        error = %redact_embedded_url_credentials(&details),
        "Git Sync conflict resolution storage operation failed via MCP"
      );
      McpPhase6OpsError::Internal("Storage operation failed while resolving conflict".to_string())
    }
  }
}

fn map_git_sync_file_diagnostic(d: GitSyncFileDiagnostic) -> GitSyncFileDiagnosticOutput {
  GitSyncFileDiagnosticOutput {
    repo_path: d.repo_path,
    kind: file_diagnostic_kind_label(d.kind).to_string(),
    detected_mime: d.detected_mime,
    message: redact_embedded_url_credentials(&d.message),
  }
}

fn map_git_sync_run(r: GitSyncRun) -> GitSyncRunOutput {
  GitSyncRunOutput {
    id: r.id,
    direction: r.direction.to_string(),
    trigger_source: r.trigger_source.to_string(),
    scheduled_for: r.scheduled_for,
    status: r.status.to_string(),
    started_at: r.started_at,
    finished_at: r.finished_at,
    job_id: r.job_id,
    commit_before: r.commit_before,
    commit_after: r.commit_after,
    observed_remote_oid: r.observed_remote_oid,
    reconciliation_required: r.reconciliation_required,
    reconciliation_reason: r.reconciliation_reason.map(|s| redact_embedded_url_credentials(&s)),
    docs_created: r.docs_created,
    docs_updated: r.docs_updated,
    docs_deleted: r.docs_deleted,
    conflicts_found: r.conflicts_found,
    files_pulled: r.files_pulled,
    files_pushed: r.files_pushed,
    files_deleted: r.files_deleted,
    files_denied: r.files_denied,
    files_warned: r.files_warned,
    folders_synced: r.folders_synced,
    file_diagnostics: r
      .file_diagnostics
      .into_iter()
      .map(map_git_sync_file_diagnostic)
      .collect(),
    error_message: r.error_message.map(|s| redact_embedded_url_credentials(&s)),
    error_class: r.error_class.map(|c| c.to_string()),
  }
}

fn map_git_sync_profile(
  p: GitSyncProfile,
  credential_inherited: bool,
  credential_expires_at: Option<chrono::DateTime<Utc>>,
  policy: &crate::git_sync_engine::policy::EffectiveGitSyncPolicy,
) -> GitSyncProfileSummaryOutput {
  let effective_office = office_sync_mode_label(policy.effective_office_sync_mode(&p)).to_string();
  let effective_standalone = standalone_file_mode_label(policy.effective_standalone_file_mode(&p)).to_string();
  GitSyncProfileSummaryOutput {
    id: p.id,
    workspace_id: p.workspace_id,
    repo_url: redact_embedded_url_credentials(&p.repo_url),
    branch: p.branch,
    root_path: p.root_path,
    manifest_path: p.manifest_path,
    sync_direction: p.sync_direction.to_string(),
    trigger_mode: p.trigger_mode.to_string(),
    polling_interval_secs: p.polling_interval_secs,
    cron_expression: p.cron_expression,
    cron_timezone: p.cron_timezone,
    cron_misfire_policy: p.cron_misfire_policy.map(|m| cron_misfire_label(m).to_string()),
    cron_next_scheduled_at: p.cron_next_scheduled_at,
    cron_pending_misfire_scheduled_for: p.cron_pending_misfire_scheduled_for,
    auth_method: p.auth_method.to_string(),
    enabled: p.enabled,
    max_mirror_storage_mb: p.max_mirror_storage_mb,
    office_sync_mode: p.office_sync_mode.map(|m| office_sync_mode_label(m).to_string()),
    standalone_file_mode: p
      .standalone_file_mode
      .map(|m| standalone_file_mode_label(m).to_string()),
    effective_office_sync_mode: effective_office,
    effective_standalone_file_mode: effective_standalone,
    credential_configured: p.credential_id.is_some(),
    credential_inherited,
    credential_expires_at,
    created_at: p.created_at,
    updated_at: p.updated_at,
  }
}

fn map_git_sync_file_binding(b: GitSyncFileBinding) -> GitSyncFileBindingOutput {
  GitSyncFileBindingOutput {
    id: b.id,
    blob_key: b.blob_key,
    repo_path: b.repo_path,
    content_hash: b.content_hash,
    mime_type: b.mime_type,
    file_size: b.file_size,
    tombstoned: b.tombstoned,
    created_at: b.created_at,
    updated_at: b.updated_at,
  }
}

fn map_git_sync_file_conflict(c: GitSyncFileConflict) -> GitSyncFileConflictOutput {
  let allowed_resolutions = if c.resolution.is_resolved() {
    Vec::new()
  } else {
    allowed_file_conflict_resolutions()
      .into_iter()
      .filter_map(conflict_resolution_label)
      .map(str::to_string)
      .collect()
  };
  GitSyncFileConflictOutput {
    id: c.id,
    run_id: c.run_id,
    binding_id: c.binding_id,
    blob_key: c.blob_key,
    repo_path: c.repo_path,
    conflict_type: c.conflict_type.to_string(),
    resolution: c.resolution.to_string(),
    git_hash: c.git_hash,
    myoxus_hash: c.myoxus_hash,
    baseline_hash: c.baseline_hash,
    allowed_resolutions,
    created_at: c.created_at,
    resolved_at: c.resolved_at,
  }
}

/// Sensitive audit JSON keys scrubbed recursively from `oldValue`, `newValue`,
/// and `metadata` in `doc_audit_list`.
fn is_sensitive_audit_key(key: &str) -> bool {
  let lower = key.to_ascii_lowercase();
  matches!(
    lower.as_str(),
    "password"
      | "token"
      | "secret"
      | "apikey"
      | "api_key"
      | "api_key_id"
      | "apikeyid"
      | "credential"
      | "credential_id"
      | "credentialid"
      | "credential_type"
      | "credentialtype"
      | "authorization"
      | "cookie"
      | "private_key"
      | "privatekey"
      | "ssh_private_key"
      | "sshprivatekey"
      | "passphrase"
      | "webhook_secret"
      | "webhooksecret"
      | "email"
      | "ip"
      | "ip_address"
      | "ipaddress"
      | "user_agent"
      | "useragent"
      | "client_instance_id"
      | "clientinstanceid"
      | "docid"
      | "doc_id"
  ) || lower.contains("password")
    || lower.contains("secret")
    || lower.contains("private_key")
    || lower.contains("privatekey")
    || lower.contains("token")
}

fn redact_audit_json(value: Value) -> Value {
  match value {
    Value::Object(map) => {
      let mut out = serde_json::Map::with_capacity(map.len());
      for (k, v) in map {
        if is_sensitive_audit_key(&k) {
          continue;
        }
        out.insert(k, redact_audit_json(v));
      }
      Value::Object(out)
    }
    Value::Array(items) => Value::Array(items.into_iter().map(redact_audit_json).collect()),
    Value::String(s) => Value::String(redact_embedded_url_credentials(&s)),
    other => other,
  }
}

fn redact_audit_actor_label(raw: Option<String>, resolved_name: Option<&str>) -> Option<String> {
  if let Some(name) = resolved_name.map(str::trim).filter(|n| !n.is_empty()) {
    return Some(name.to_string());
  }
  // Never leak raw email addresses from `actor_label`.
  raw.and_then(|label| {
    let trimmed = label.trim();
    if trimmed.is_empty() || trimmed.contains('@') {
      None
    } else {
      Some(trimmed.to_string())
    }
  })
}

// ─── Notification Body Hydration (Exact GraphQL Parity) ──────────────────────

fn notification_database_read_error(
  error: myoxus_application::database::DatabaseServiceError,
) -> McpPhase6OpsResult<()> {
  if error.is_retryable_storage_failure() || error.code == myoxus_application::database::ERR_STORAGE {
    return Err(McpPhase6OpsError::Unavailable(
      "database notification projection unavailable".to_string(),
    ));
  }
  Ok(())
}

/// Live-ACL notification body hydration matching `graphql/auth/user.rs::notification_bodies`
/// so revoked/trashed/unavailable documents or database rows never expose
/// historical display data.
async fn hydrate_notification_bodies(
  state: &ApiState,
  user_id: Uuid,
  edges: &[NotificationEdge],
) -> McpPhase6OpsResult<HashMap<Uuid, Value>> {
  let parse_id = |body: &Value, field: &str| body[field].as_str().and_then(|value| value.parse::<Uuid>().ok());
  let project = |kind: &str, body: &Value| {
    kind == "document_changed"
      || kind.starts_with("document_review.")
      || (matches!(kind, "mention" | "comment_mention" | "comment_reply" | "comment") && body.get("doc").is_none())
  };

  let ids: HashSet<Uuid> = edges
    .iter()
    .filter(|edge| project(&edge.node.notification_type, &edge.node.payload))
    .filter_map(|edge| parse_id(&edge.node.payload, "docId"))
    .collect();
  let metadata = if ids.is_empty() {
    HashMap::new()
  } else {
    state
      .doc()
      .get_metadata_batch(&ids.into_iter().collect::<Vec<_>>())
      .await
      .map_err(map_auth_err)?
  };

  let mut review_workspaces: HashSet<Uuid> = HashSet::new();
  for edge in edges
    .iter()
    .filter(|edge| edge.node.notification_type.starts_with("document_review."))
  {
    if let Some(workspace) = parse_id(&edge.node.payload, "workspaceId") {
      review_workspaces.insert(workspace);
    }
  }
  let mut active_review_workspaces: HashSet<Uuid> = HashSet::new();
  for workspace in review_workspaces {
    let active_ws = state
      .workspace()
      .get_workspace(workspace)
      .await
      .map_err(map_auth_err)?
      .is_some_and(|space| space.deleted_at.is_none());
    if !active_ws {
      continue;
    }
    let active_member = state
      .workspace()
      .effective_member(workspace, user_id)
      .await
      .map_err(map_auth_err)?
      .is_some_and(|member| member.status == myoxus_domain::entities::MembershipStatus::Accepted);
    if active_member {
      active_review_workspaces.insert(workspace);
    }
  }
  let mut scopes: HashMap<Uuid, HashSet<Uuid>> = HashMap::new();
  for edge in edges
    .iter()
    .filter(|edge| project(&edge.node.notification_type, &edge.node.payload))
  {
    if let (Some(workspace), Some(doc)) = (
      parse_id(&edge.node.payload, "workspaceId"),
      parse_id(&edge.node.payload, "docId"),
    ) {
      if edge.node.notification_type.starts_with("document_review.") && !active_review_workspaces.contains(&workspace) {
        continue;
      }
      scopes.entry(workspace).or_default().insert(doc);
    }
  }

  let mut readable = HashMap::new();
  for (workspace, doc_ids) in scopes {
    let docs = doc_ids
      .into_iter()
      .filter_map(|id| metadata.get(&id).cloned())
      .collect();
    for doc in crate::document_access::filter_readable_workspace_documents(state, user_id, workspace, docs)
      .await
      .map_err(map_auth_err)?
    {
      readable.insert((workspace, doc.id), doc);
    }
  }

  let target = |body: &Value| {
    let workspace = parse_id(body, "workspaceId")?;
    let doc = parse_id(body, "docId")?;
    readable.get(&(workspace, doc))
  };
  let actor_field = |kind: &str| {
    if kind == "document_changed" {
      "latestActorId"
    } else if kind.starts_with("document_review.") {
      "actorUserId"
    } else {
      "authorId"
    }
  };
  let actor_ids: HashSet<Uuid> = edges
    .iter()
    .filter(|edge| project(&edge.node.notification_type, &edge.node.payload) && target(&edge.node.payload).is_some())
    .filter_map(|edge| parse_id(&edge.node.payload, actor_field(&edge.node.notification_type)))
    .collect();
  let actors = if actor_ids.is_empty() {
    HashMap::new()
  } else {
    state
      .auth()
      .get_users_by_ids(&actor_ids.into_iter().collect::<Vec<_>>())
      .await
      .map_err(map_auth_err)?
  };

  let mut bodies = HashMap::with_capacity(edges.len());
  let mut assignment_targets = HashMap::new();
  let mut reminder_rows = HashMap::new();

  if let Some(services) = state.database_services() {
    let db_scopes: HashSet<_> = edges
      .iter()
      .filter(|edge| edge.node.notification_type == "database_row_reminder")
      .filter_map(|edge| {
        let body = &edge.node.payload;
        parse_id(body, "fieldId")?;
        Some((
          parse_id(body, "workspaceId")?,
          parse_id(body, "databaseId")?,
          parse_id(body, "rowId")?,
        ))
      })
      .collect();
    for (workspace, database, row) in db_scopes {
      let record = match services.definition.get_database(user_id, database).await {
        Ok(record) if record.database.workspace_id == workspace => Some(record),
        Ok(_) => None,
        Err(error) => {
          notification_database_read_error(error)?;
          None
        }
      };
      let current = if record.is_some() {
        match services.views.get_row_for_read(user_id, database, row, false).await {
          Ok(row) => row,
          Err(error) => {
            notification_database_read_error(error)?;
            None
          }
        }
      } else {
        None
      };
      let row_target = match services
        .views
        .notification_row_target(user_id, workspace, database, row)
        .await
      {
        Ok(target) => target,
        Err(error) => {
          notification_database_read_error(error)?;
          None
        }
      };
      assignment_targets.insert((workspace, database, row), row_target);
      reminder_rows.insert((workspace, database, row), record.zip(current));
    }
  }

  for edge in edges {
    let kind = edge.node.notification_type.as_str();
    let stored = &edge.node.payload;
    if matches!(
      kind,
      "database.row.assigned" | "database_row_assigned" | "database.task.changed" | "database_row_reminder"
    ) {
      let workspace = parse_id(stored, "workspaceId");
      let database = parse_id(stored, "databaseId");
      let row = parse_id(stored, "rowId");
      let mut body = json!({
        "workspaceId": workspace,
        "databaseId": database,
        "rowId": row,
        "state": "Unavailable",
        "targetKind": Value::Null,
        "rowTitle": Value::Null,
      });
      let reminder = kind == "database_row_reminder";
      let field_id = parse_id(stored, "fieldId");
      if reminder {
        body["fieldId"] = json!(field_id);
        body["fieldName"] = Value::Null;
        body["scheduledFor"] = Value::Null;
        body["allDay"] = Value::Null;
        body["timeZone"] = Value::Null;
      }
      if let (Some(workspace), Some(database), Some(row), Some(services)) =
        (workspace, database, row, state.database_services())
      {
        let key = (workspace, database, row);
        if let std::collections::hash_map::Entry::Vacant(e) = assignment_targets.entry(key) {
          let row_target = match services
            .views
            .notification_row_target(user_id, workspace, database, row)
            .await
          {
            Ok(target) => target,
            Err(error) => {
              notification_database_read_error(error)?;
              None
            }
          };
          e.insert(row_target);
        }
        if let Some((database, row)) = assignment_targets.get(&key).and_then(Option::as_ref) {
          if kind == "database.task.changed"
            && !(database.profile_kind == myoxus_domain::database::DatabaseProfileKind::Project
              && row.row_kind == myoxus_domain::database::DatabaseRowKind::Task)
          {
            // Keep Unavailable for malformed non-task change events.
          } else if database.deleted_at.is_some() || row.deleted_at.is_some() {
            body["state"] = json!("Trashed");
          } else if reminder {
            use myoxus_domain::database::{DatabaseCellValueData, DatabaseFieldConfig, DatabaseFieldType};
            if let Some((record, current)) = reminder_rows.get(&key).and_then(Option::as_ref)
              && let Some(field_id) = field_id
              && let Some(field) = record.fields.iter().find(|field| {
                field.id == field_id
                  && field.field_type == DatabaseFieldType::DateTime
                  && matches!(&field.config, DatabaseFieldConfig::DateTime(_))
              })
              && let Some(DatabaseCellValueData::DateTime(date)) = current
                .cells
                .iter()
                .find(|cell| cell.field_id == field_id)
                .map(|cell| &cell.value)
            {
              body["state"] = json!("Available");
              body["rowTitle"] = json!(row.title);
              body["fieldName"] = json!(field.name);
              body["scheduledFor"] = json!(date.start);
              body["allDay"] = json!(date.all_day);
              body["timeZone"] = json!(date.time_zone);
              body["targetKind"] = json!(if database.profile_kind
                == myoxus_domain::database::DatabaseProfileKind::Project
                && row.row_kind == myoxus_domain::database::DatabaseRowKind::Task
              {
                "Task"
              } else {
                "DatabaseRow"
              });
            }
          } else {
            body["state"] = json!("Available");
            body["rowTitle"] = json!(row.title);
            body["targetKind"] = json!(
              if database.profile_kind == myoxus_domain::database::DatabaseProfileKind::Project
                && row.row_kind == myoxus_domain::database::DatabaseRowKind::Task
              {
                "Task"
              } else {
                "DatabaseRow"
              }
            );
          }
        }
      }
      bodies.insert(edge.node.id, body);
      continue;
    }

    if !project(kind, stored) {
      continue;
    }
    let doc = target(stored);
    let mut body = if kind == "document_changed" {
      if doc.is_some() {
        json!({
          "workspaceId": stored["workspaceId"],
          "firstChangedAt": stored["firstChangedAt"],
          "lastChangedAt": stored["lastChangedAt"],
          "otherActorCount": stored["actorCount"].as_u64().unwrap_or(1).saturating_sub(1),
        })
      } else {
        json!({})
      }
    } else if kind.starts_with("document_review.") {
      let workspace_active =
        parse_id(stored, "workspaceId").is_some_and(|workspace| active_review_workspaces.contains(&workspace));
      if !workspace_active {
        bodies.insert(edge.node.id, json!({}));
        continue;
      }
      json!({
        "workspaceId": stored["workspaceId"],
        "runId": stored["runId"],
        "deadlineAt": stored["deadlineAt"],
        "reminderSlot": stored["reminderSlot"],
        "reasonCode": stored["reasonCode"],
        "reviewEventKind": stored["reviewEventKind"],
        "note": if doc.is_some() { stored["note"].clone() } else { Value::Null },
      })
    } else {
      stored.clone()
    };
    body["doc"] = doc
      .map(|doc| {
        json!({
          "id": doc.external_id,
          "title": doc.title,
          "mode": if doc.meta["mode"].as_str() == Some("edgeless") { "edgeless" } else { "page" },
        })
      })
      .unwrap_or(Value::Null);
    body["createdByUser"] = doc
      .and_then(|_| parse_id(stored, actor_field(kind)))
      .and_then(|id| actors.get(&id))
      .filter(|user| !user.disabled)
      .map(|user| json!({ "name": user.name, "avatarUrl": user.avatar_url }))
      .unwrap_or(Value::Null);
    bodies.insert(edge.node.id, body);
  }

  Ok(bodies)
}

fn canonical_notification_type_label(raw: &str) -> &'static str {
  match raw {
    "general" => "general",
    "mention" => "mention",
    "comment" => "comment",
    "comment_reply" => "comment_reply",
    "invitation" | "invite" | "workspace_invitation" => "invitation",
    "invitation_accepted" => "invitation_accepted",
    "invitation_blocked" => "invitation_blocked",
    "member_approval" => "member_approval",
    "member_approved" => "member_approved",
    "member_approval_declined" => "member_approval_declined",
    "member_removed" => "member_removed",
    "role_changed" => "role_changed",
    "comment_mention" => "comment_mention",
    "calendar_reminder" => "calendar_reminder",
    "calendar_protocol_ready" => "calendar_protocol_ready",
    "database_row_reminder" => "database_row_reminder",
    "database.row.assigned" | "database_row_assigned" => "database_row_assigned",
    "database.task.changed" => "database_task_changed",
    "doc_shared" => "doc_shared",
    "workspace_content_moved" => "workspace_content_moved",
    "document_changed" => "document_changed",
    "document_review.requested" => "document_review_requested",
    "document_review.reminder" => "document_review_reminder",
    "document_review.approved" => "document_review_approved",
    "document_review.changes_requested" => "document_review_changes_requested",
    "document_review.attention_required" => "document_review_attention_required",
    _ => "general",
  }
}

// ─── Branding & PDF Settings Helpers ─────────────────────────────────────────

fn map_brand_asset(asset: myoxus_infrastructure::branding::BrandAssetProjection) -> BrandAssetSummaryOutput {
  BrandAssetSummaryOutput {
    id: asset.id,
    slot: asset.slot,
    variant: asset.variant,
    quality_class: asset.quality_class,
    public_url: asset.public_url,
    mime: asset.mime,
    width_px: asset.width_px,
    height_px: asset.height_px,
  }
}

fn build_document_branding_output(
  workspace_id: Uuid,
  asset: Option<PdfWorkspaceBrandAsset>,
  palettes: Vec<myoxus_domain::repositories::PdfDocumentColorPalette>,
) -> DocumentBrandingOutput {
  let available_palettes = palettes
    .into_iter()
    .map(|p| DocumentBrandColorPaletteOutput {
      theme_slug: p.theme_slug,
      theme_name: p.theme_name,
      palette_key: p.palette_key,
      name: p.name,
      primary_color: p.primary_color,
      accent_color: p.accent_color,
      rule_color: p.rule_color,
      text_color: p.text_color,
      background_color: p.background_color,
      is_default: p.is_default,
    })
    .collect();
  match asset {
    Some(row) => DocumentBrandingOutput {
      workspace_id: row.workspace_id,
      logo_large_blob: row.logo_large_blob,
      logo_small_blob: row.logo_small_blob,
      footer_text: row.footer_text,
      color_policy: row.color_policy,
      color_palette_key: row.color_palette_key,
      brand_color_primary: row.brand_color_primary,
      brand_color_accent: row.brand_color_accent,
      brand_color_rule: row.brand_color_rule,
      brand_color_text: row.brand_color_text,
      brand_color_background: row.brand_color_background,
      available_palettes,
    },
    None => DocumentBrandingOutput {
      workspace_id,
      logo_large_blob: None,
      logo_small_blob: None,
      footer_text: None,
      color_policy: "theme_palette".to_string(),
      color_palette_key: Some("balanced".to_string()),
      brand_color_primary: None,
      brand_color_accent: None,
      brand_color_rule: None,
      brand_color_text: None,
      brand_color_background: None,
      available_palettes,
    },
  }
}

fn build_pdf_export_settings_output(
  state: &ApiState,
  workspace_id: Uuid,
  asset: Option<PdfWorkspaceBrandAsset>,
) -> PdfExportSettingsOutput {
  let (
    default_template_id,
    default_locale,
    default_paper_size,
    default_color_profile,
    default_image_quality,
    ligatures,
  ) = match asset {
    Some(row) => (
      row.default_template_id,
      row.default_locale,
      row.default_paper_size,
      row.default_color_profile,
      row.default_image_quality,
      row.ligatures_enabled,
    ),
    None => (None, None, None, None, None, true),
  };
  let fallback = |value: Option<String>, default: &str| {
    value
      .filter(|v| !v.trim().is_empty())
      .or_else(|| Some(default.to_string()))
  };
  let main_locale = if state.config.i18n.default_locale.trim().is_empty() {
    "en"
  } else {
    state.config.i18n.default_locale.as_str()
  };
  PdfExportSettingsOutput {
    workspace_id,
    default_template_id,
    default_locale: fallback(default_locale, main_locale),
    default_paper_size: fallback(default_paper_size, &state.config.pdf_export.default_paper_size),
    default_color_profile: fallback(default_color_profile, &state.config.pdf_export.default_color_profile),
    default_image_quality: fallback(default_image_quality, &state.config.pdf_export.default_image_quality),
    ligatures_enabled: ligatures,
  }
}

// ─── McpPhase6OpsServices Implementation ─────────────────────────────────────

#[async_trait]
impl McpPhase6OpsServices for ApiMcpPhase6OpsServices {
  // ── XWS ──────────────────────────────────────────────────────────────────

  #[instrument(skip_all)]
  async fn xws_preflight(&self, actor_id: Uuid, input: XwsPreflightInput) -> McpPhase6OpsResult<XwsPreflightOutput> {
    let service = self.state.workspace_content_control_service().ok_or_else(|| {
      McpPhase6OpsError::Unavailable("Workspace content operations are not configured on this server".to_string())
    })?;

    let kind = match input.kind {
      XwsOperationKind::Copy => WorkspaceContentOperationKind::Copy,
      XwsOperationKind::Move => WorkspaceContentOperationKind::Move,
      XwsOperationKind::Link => WorkspaceContentOperationKind::Link,
      XwsOperationKind::ExtractFolder => WorkspaceContentOperationKind::ExtractFolder,
    };
    let target_workspace_id = match (kind, input.target_workspace_id) {
      (WorkspaceContentOperationKind::ExtractFolder, None) => reserved_target_id(actor_id, input.idempotency_id),
      (WorkspaceContentOperationKind::ExtractFolder, Some(_)) => {
        return Err(McpPhase6OpsError::InvalidInput(
          "Extract target identity is server-owned".to_string(),
        ));
      }
      (_, Some(target)) => target,
      (_, None) => {
        return Err(McpPhase6OpsError::InvalidInput(
          "target_workspace_id is required".to_string(),
        ));
      }
    };
    let selection = match (input.resources, input.folder_id) {
      (Some(resources), None) => WorkspaceContentOperationSelection::Resources {
        resources: resources
          .into_iter()
          .map(|r| {
            WorkspaceContentResourceRef::new(input.source_workspace_id, to_domain_xws_resource_kind(r.kind), r.id)
              .map_err(|_| McpPhase6OpsError::InvalidInput("invalid workspace content resource".to_string()))
          })
          .collect::<McpPhase6OpsResult<Vec<_>>>()?,
      },
      (None, Some(folder_id)) => WorkspaceContentOperationSelection::FolderSubtree { folder_id },
      _ => {
        return Err(McpPhase6OpsError::InvalidInput(
          "exactly one workspace content selection is required".to_string(),
        ));
      }
    };

    let request = WorkspaceContentOperationRequest {
      kind,
      source_workspace_id: input.source_workspace_id,
      target_workspace_id,
      selection,
      copy_document_acl: input.copy_document_acl,
      extract_workspace_name: input.extract_workspace_name,
      git_sync_choice: input.git_sync_choice.map(|c| match c {
        XwsGitSyncChoice::Move => WorkspaceContentGitSyncChoice::Move,
        XwsGitSyncChoice::Disconnect => WorkspaceContentGitSyncChoice::Disconnect,
      }),
      link_entry_id: input.link_entry_id,
      link_parent_id: input.link_parent_id,
      link_index: input.link_index,
    };

    let result = service
      .preflight(actor_id, input.idempotency_id, request)
      .await
      .map_err(map_xws_err)?;
    map_xws_preflight(result, None)
  }

  #[instrument(skip_all)]
  async fn xws_execute(&self, actor_id: Uuid, input: XwsExecuteInput) -> McpPhase6OpsResult<XwsOperationOutput> {
    let service = self.state.workspace_content_control_service().ok_or_else(|| {
      McpPhase6OpsError::Unavailable("Workspace content operations are not configured on this server".to_string())
    })?;
    let confirmations = to_domain_xws_confirmations(input.confirmations)?;
    service
      .execute(input.operation_id, actor_id, input.revision, confirmations)
      .await
      .map_err(map_xws_err)?;
    let projection = service
      .status(input.operation_id, actor_id)
      .await
      .map_err(map_xws_err)?;
    Ok(map_xws_projection(projection))
  }

  #[instrument(skip_all)]
  async fn xws_status(&self, actor_id: Uuid, operation_id: Uuid) -> McpPhase6OpsResult<XwsOperationOutput> {
    let service = self.state.workspace_content_control_service().ok_or_else(|| {
      McpPhase6OpsError::Unavailable("Workspace content operations are not configured on this server".to_string())
    })?;
    let projection = service.status(operation_id, actor_id).await.map_err(map_xws_err)?;
    Ok(map_xws_projection(projection))
  }

  #[instrument(skip_all)]
  async fn xws_undo(&self, actor_id: Uuid, input: XwsUndoInput) -> McpPhase6OpsResult<XwsUndoOutput> {
    let service = self.state.workspace_content_control_service().ok_or_else(|| {
      McpPhase6OpsError::Unavailable("Workspace content operations are not configured on this server".to_string())
    })?;
    let preflight_result = service
      .undo_preflight(actor_id, input.origin_operation_id, input.undo_idempotency_id)
      .await
      .map_err(map_xws_err)?;
    let preflight = map_xws_preflight(preflight_result, Some(input.origin_operation_id))?;

    if !input.execute {
      return Ok(XwsUndoOutput {
        executed: false,
        operation: preflight.operation.clone(),
        preflight,
      });
    }

    if !preflight.blockers.is_empty() {
      return Err(McpPhase6OpsError::Forbidden(format!(
        "Undo operation is blocked: {}",
        preflight.blockers.join(", ")
      )));
    }

    let confirmations = to_domain_xws_confirmations(input.confirmations)?;
    let undo_operation_id = preflight.operation.id;
    let revision = preflight.revision.clone();
    service
      .execute(undo_operation_id, actor_id, revision, confirmations)
      .await
      .map_err(map_xws_err)?;
    let projection = service.status(undo_operation_id, actor_id).await.map_err(map_xws_err)?;
    Ok(XwsUndoOutput {
      executed: true,
      operation: map_xws_projection(projection),
      preflight,
    })
  }

  // ── Git Sync ─────────────────────────────────────────────────────────────

  #[instrument(skip_all)]
  async fn git_sync_status(&self, _actor_id: Uuid, workspace_id: Uuid) -> McpPhase6OpsResult<GitSyncStatusOutput> {
    let policy = self.state.effective_git_sync_policy().await.map_err(|error| {
      warn!(%workspace_id, %error, "failed to resolve effective Git Sync policy for MCP status");
      McpPhase6OpsError::Unavailable("Failed to resolve Git Sync policy".to_string())
    })?;
    let Some(pool) = self.state.metrics_pool() else {
      return Err(McpPhase6OpsError::Unavailable(
        "Database pool is not configured".to_string(),
      ));
    };
    let store = myoxus_infrastructure::git_sync::SqlxGitSyncStore::new(pool);
    let profile = store
      .get_configured_profile_by_workspace(workspace_id)
      .await
      .map_err(|error| {
        warn!(%workspace_id, %error, "failed to load Git Sync profile for MCP status");
        McpPhase6OpsError::Internal("Failed to load Git Sync status".to_string())
      })?;

    let default_limit_bytes = policy.max_mirror_storage_mb.saturating_mul(1024 * 1024);
    let Some(profile) = profile else {
      return Ok(GitSyncStatusOutput {
        workspace_id,
        policy_enabled: policy.enabled,
        configured: false,
        profile: None,
        last_run: None,
        open_conflicts: 0,
        total_bindings: 0,
        open_doc_conflicts: 0,
        open_file_conflicts: 0,
        total_doc_bindings: 0,
        total_file_bindings: 0,
        partial_session_id: None,
        partial_status: None,
        partial_has_more: false,
        partial_total_items: 0,
        partial_processed_items: 0,
        partial_failed_items: 0,
        storage_usage: GitSyncMirrorStorageOutput {
          mirror_bytes: 0,
          limit_bytes: default_limit_bytes,
          usage_percent: 0.0,
        },
      });
    };

    let profile_id = profile.id;
    let last_run = store
      .get_runs_by_profile(profile_id, 1)
      .await
      .map_err(|error| {
        warn!(%workspace_id, %profile_id, %error, "failed to load latest Git Sync run");
        McpPhase6OpsError::Internal("Failed to load Git Sync status".to_string())
      })?
      .into_iter()
      .next()
      .map(map_git_sync_run);

    let open_doc_conflicts = store
      .get_conflicts_by_profile(profile_id, false)
      .await
      .map_err(|error| {
        warn!(%workspace_id, %profile_id, %error, "failed to count Git Sync doc conflicts");
        McpPhase6OpsError::Internal("Failed to load Git Sync status".to_string())
      })?
      .len() as i32;
    let open_file_conflicts = store
      .get_file_conflicts_by_profile(profile_id, false)
      .await
      .map_err(|error| {
        warn!(%workspace_id, %profile_id, %error, "failed to count Git Sync file conflicts");
        McpPhase6OpsError::Internal("Failed to load Git Sync status".to_string())
      })?
      .len() as i32;
    let total_doc_bindings = store
      .get_bindings_by_profile(profile_id)
      .await
      .map_err(|error| {
        warn!(%workspace_id, %profile_id, %error, "failed to count Git Sync doc bindings");
        McpPhase6OpsError::Internal("Failed to load Git Sync status".to_string())
      })?
      .len() as i32;
    let total_file_bindings = store
      .get_file_bindings_by_profile(profile_id)
      .await
      .map_err(|error| {
        warn!(%workspace_id, %profile_id, %error, "failed to count Git Sync file bindings");
        McpPhase6OpsError::Internal("Failed to load Git Sync status".to_string())
      })?
      .len() as i32;

    let partial_session = store.get_latest_partial_session(profile_id).await.map_err(|error| {
      warn!(%workspace_id, %profile_id, %error, "failed to load Git Sync partial session");
      McpPhase6OpsError::Internal("Failed to load Git Sync status".to_string())
    })?;
    let (
      partial_session_id,
      partial_status,
      partial_has_more,
      partial_total_items,
      partial_processed_items,
      partial_failed_items,
    ) = if let Some(session) = partial_session {
      (
        Some(session.id.to_string()),
        Some(session.status.to_string()),
        session.status == PartialSessionStatus::Open,
        session.total_items,
        session.processed_items,
        session.failed_items,
      )
    } else {
      (None, None, false, 0, 0, 0)
    };

    // Only inspect credential metadata (expiry & inheritance) — NEVER decrypt
    // or fetch encrypted credential bytes.
    let (credential_inherited, credential_expires_at) = if let Some(cred_id) = profile.credential_id {
      match store.get_credential(cred_id).await {
        Ok(cred) => (cred.profile_id != profile_id, cred.expires_at),
        Err(_) => (false, None),
      }
    } else {
      (false, None)
    };

    // Workspace-scoped mirror directory usage only (never exposes host paths
    // or other workspaces' mirror statistics).
    let mirror_dir = PathBuf::from(&self.state.config.git_sync.repo_base_dir).join(profile_id.to_string());
    let mirror_bytes = myoxus_infrastructure::disk::dir_size_bytes(&mirror_dir).await;
    let limit_mb = profile
      .max_mirror_storage_mb
      .and_then(|v| u64::try_from(v).ok())
      .unwrap_or(policy.max_mirror_storage_mb);
    let limit_bytes = limit_mb.saturating_mul(1024 * 1024);
    let usage_percent = if limit_bytes == 0 {
      0.0
    } else {
      (mirror_bytes as f64 / limit_bytes as f64) * 100.0
    };

    Ok(GitSyncStatusOutput {
      workspace_id,
      policy_enabled: policy.enabled,
      configured: true,
      profile: Some(map_git_sync_profile(
        profile,
        credential_inherited,
        credential_expires_at,
        &policy,
      )),
      last_run,
      open_conflicts: open_doc_conflicts.saturating_add(open_file_conflicts),
      total_bindings: total_doc_bindings.saturating_add(total_file_bindings),
      open_doc_conflicts,
      open_file_conflicts,
      total_doc_bindings,
      total_file_bindings,
      partial_session_id,
      partial_status,
      partial_has_more,
      partial_total_items,
      partial_processed_items,
      partial_failed_items,
      storage_usage: GitSyncMirrorStorageOutput {
        mirror_bytes,
        limit_bytes,
        usage_percent,
      },
    })
  }

  #[instrument(skip_all)]
  async fn git_sync_runs_list(
    &self,
    _actor_id: Uuid,
    workspace_id: Uuid,
    limit: i64,
  ) -> McpPhase6OpsResult<GitSyncRunsListOutput> {
    let Some(pool) = self.state.metrics_pool() else {
      return Err(McpPhase6OpsError::Unavailable(
        "Database pool is not configured".to_string(),
      ));
    };
    let store = myoxus_infrastructure::git_sync::SqlxGitSyncStore::new(pool);
    let Some(profile) = store
      .get_configured_profile_by_workspace(workspace_id)
      .await
      .map_err(|error| {
        warn!(%workspace_id, %error, "failed to load Git Sync profile for runs list");
        McpPhase6OpsError::Internal("Failed to load Git Sync runs".to_string())
      })?
    else {
      return Ok(GitSyncRunsListOutput {
        workspace_id,
        profile_id: None,
        runs: Vec::new(),
      });
    };

    let runs = store
      .get_runs_by_profile(profile.id, limit.clamp(1, 100))
      .await
      .map_err(|error| {
        warn!(%workspace_id, profile_id = %profile.id, %error, "failed to list Git Sync runs");
        McpPhase6OpsError::Internal("Failed to load Git Sync runs".to_string())
      })?
      .into_iter()
      .map(map_git_sync_run)
      .collect();

    Ok(GitSyncRunsListOutput {
      workspace_id,
      profile_id: Some(profile.id),
      runs,
    })
  }

  #[instrument(skip_all)]
  async fn git_sync_bindings_list(
    &self,
    _actor_id: Uuid,
    workspace_id: Uuid,
    include_tombstoned_files: bool,
    limit: usize,
    offset: usize,
  ) -> McpPhase6OpsResult<GitSyncBindingsListOutput> {
    let Some(pool) = self.state.metrics_pool() else {
      return Err(McpPhase6OpsError::Unavailable(
        "Database pool is not configured".to_string(),
      ));
    };
    let store = myoxus_infrastructure::git_sync::SqlxGitSyncStore::new(pool);
    let Some(profile) = store
      .get_configured_profile_by_workspace(workspace_id)
      .await
      .map_err(|error| {
        warn!(%workspace_id, %error, "failed to load Git Sync profile for bindings list");
        McpPhase6OpsError::Internal("Failed to load Git Sync bindings".to_string())
      })?
    else {
      return Ok(GitSyncBindingsListOutput {
        workspace_id,
        profile_id: None,
        total_document_bindings: 0,
        total_file_bindings: 0,
        document_bindings: Vec::new(),
        file_bindings: Vec::new(),
      });
    };

    let doc_bindings: Vec<GitSyncBinding> = store.get_bindings_by_profile(profile.id).await.map_err(|error| {
      warn!(%workspace_id, profile_id = %profile.id, %error, "failed to list Git Sync document bindings");
      McpPhase6OpsError::Internal("Failed to load Git Sync bindings".to_string())
    })?;
    let file_bindings: Vec<GitSyncFileBinding> = store
      .get_file_bindings_by_profile_for_view(profile.id, include_tombstoned_files)
      .await
      .map_err(|error| {
        warn!(%workspace_id, profile_id = %profile.id, %error, "failed to list Git Sync file bindings");
        McpPhase6OpsError::Internal("Failed to load Git Sync bindings".to_string())
      })?;

    let total_document_bindings = doc_bindings.len();
    let total_file_bindings = file_bindings.len();
    let paged_docs: Vec<GitSyncBinding> = doc_bindings.into_iter().skip(offset).take(limit).collect();
    let doc_ids: Vec<Uuid> = paged_docs.iter().map(|b| b.doc_id).collect();
    let docs_meta = if doc_ids.is_empty() {
      HashMap::new()
    } else {
      self
        .state
        .doc()
        .get_metadata_batch(&doc_ids)
        .await
        .map_err(map_auth_err)?
    };

    let document_bindings = paged_docs
      .into_iter()
      .map(|b| {
        let external_id = docs_meta
          .get(&b.doc_id)
          .filter(|d| d.workspace_id == Some(workspace_id))
          .map(|d| d.external_id.clone());
        GitSyncDocBindingOutput {
          id: b.id,
          external_id,
          sync_id: b.sync_id,
          repo_path: b.repo_path,
          source_format: source_format_label(b.source_format).to_string(),
          baseline_repo_path: b.baseline_repo_path,
          tombstone: b.tombstone,
          updated_at: b.updated_at,
        }
      })
      .collect();

    let file_bindings = file_bindings
      .into_iter()
      .skip(offset)
      .take(limit)
      .map(map_git_sync_file_binding)
      .collect();

    Ok(GitSyncBindingsListOutput {
      workspace_id,
      profile_id: Some(profile.id),
      total_document_bindings,
      total_file_bindings,
      document_bindings,
      file_bindings,
    })
  }

  #[instrument(skip_all)]
  async fn git_sync_conflicts_list(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    include_resolved: bool,
    include_content: bool,
  ) -> McpPhase6OpsResult<GitSyncConflictsListOutput> {
    let Some(pool) = self.state.metrics_pool() else {
      return Err(McpPhase6OpsError::Unavailable(
        "Database pool is not configured".to_string(),
      ));
    };
    let store = myoxus_infrastructure::git_sync::SqlxGitSyncStore::new(pool);
    let Some(profile) = store
      .get_configured_profile_by_workspace(workspace_id)
      .await
      .map_err(|error| {
        warn!(%workspace_id, %error, "failed to load Git Sync profile for conflicts list");
        McpPhase6OpsError::Internal("Failed to load Git Sync conflicts".to_string())
      })?
    else {
      return Ok(GitSyncConflictsListOutput {
        workspace_id,
        profile_id: None,
        document_conflicts: Vec::new(),
        file_conflicts: Vec::new(),
      });
    };

    let doc_conflicts: Vec<GitSyncConflict> = store
      .get_conflicts_by_profile(profile.id, include_resolved)
      .await
      .map_err(|error| {
        warn!(%workspace_id, profile_id = %profile.id, %error, "failed to list Git Sync document conflicts");
        McpPhase6OpsError::Internal("Failed to load Git Sync conflicts".to_string())
      })?;

    // Note: `get_file_conflicts_by_profile(id, false)` returns ONLY Open rows,
    // while `(id, true)` returns ONLY non-Open rows. When `include_resolved` is
    // true, combine both so callers see open + resolved file conflicts.
    let mut file_conflicts = store
      .get_file_conflicts_by_profile(profile.id, false)
      .await
      .map_err(|error| {
        warn!(%workspace_id, profile_id = %profile.id, %error, "failed to list open Git Sync file conflicts");
        McpPhase6OpsError::Internal("Failed to load Git Sync conflicts".to_string())
      })?;
    if include_resolved {
      let mut resolved = store
        .get_file_conflicts_by_profile(profile.id, true)
        .await
        .map_err(|error| {
          warn!(%workspace_id, profile_id = %profile.id, %error, "failed to list resolved Git Sync file conflicts");
          McpPhase6OpsError::Internal("Failed to load Git Sync conflicts".to_string())
        })?;
      file_conflicts.append(&mut resolved);
      file_conflicts.sort_by_key(|a| std::cmp::Reverse(a.created_at));
    }

    let doc_ids: Vec<Uuid> = doc_conflicts
      .iter()
      .map(|c| c.doc_id)
      .collect::<HashSet<_>>()
      .into_iter()
      .collect();
    let docs_meta = if doc_ids.is_empty() {
      HashMap::new()
    } else {
      self
        .state
        .doc()
        .get_metadata_batch(&doc_ids)
        .await
        .map_err(map_auth_err)?
    };

    let mut document_conflicts = Vec::with_capacity(doc_conflicts.len());
    for c in doc_conflicts {
      let external_id = docs_meta
        .get(&c.doc_id)
        .filter(|d| d.workspace_id == Some(workspace_id))
        .map(|d| d.external_id.clone());

      // Only expose conflict document content when explicitly requested AND
      // the caller holds live `DocAction::Read` on that specific document.
      let can_read_doc = if include_content {
        self
          .state
          .permission_service()
          .can(
            &DocResource {
              user_id: actor_id,
              workspace_id,
              doc_id: c.doc_id,
            },
            DocAction::Read,
          )
          .await
      } else {
        false
      };

      let (myoxus_content, myoxus_trunc) = if can_read_doc {
        match c.myoxus_content {
          Some(raw) => {
            let scrubbed = redact_embedded_url_credentials(&raw);
            let (bounded, trunc) = truncate_utf8_bytes(&scrubbed, MAX_GIT_SYNC_CONFLICT_CONTENT_BYTES);
            (Some(bounded), trunc)
          }
          None => (None, false),
        }
      } else {
        (None, false)
      };

      let (git_content, git_trunc) = if can_read_doc {
        match c.git_content {
          Some(raw) => {
            let scrubbed = redact_embedded_url_credentials(&raw);
            let (bounded, trunc) = truncate_utf8_bytes(&scrubbed, MAX_GIT_SYNC_CONFLICT_CONTENT_BYTES);
            (Some(bounded), trunc)
          }
          None => (None, false),
        }
      } else {
        (None, false)
      };

      let allowed_resolutions = if c.resolution.is_resolved() {
        Vec::new()
      } else {
        allowed_resolutions_for_conflict(c.source_format, c.conflict_type)
          .into_iter()
          .filter_map(conflict_resolution_label)
          .map(str::to_string)
          .collect()
      };

      document_conflicts.push(GitSyncDocConflictOutput {
        id: c.id,
        binding_id: c.binding_id,
        external_id,
        repo_path: c.repo_path,
        conflict_type: c.conflict_type.to_string(),
        resolution: c.resolution.to_string(),
        source_format: source_format_label(c.source_format).to_string(),
        myoxus_repo_path: c.myoxus_repo_path,
        git_repo_path: c.git_repo_path,
        baseline_repo_path: c.baseline_repo_path,
        myoxus_content,
        git_content,
        content_truncated: myoxus_trunc || git_trunc,
        allowed_resolutions,
        created_at: c.created_at,
        resolved_at: c.resolved_at,
      });
    }

    Ok(GitSyncConflictsListOutput {
      workspace_id,
      profile_id: Some(profile.id),
      document_conflicts,
      file_conflicts: file_conflicts.into_iter().map(map_git_sync_file_conflict).collect(),
    })
  }

  #[instrument(skip_all)]
  async fn git_sync_trigger(
    &self,
    _actor_id: Uuid,
    workspace_id: Uuid,
    direction: Option<GitSyncDirectionInput>,
  ) -> McpPhase6OpsResult<GitSyncTriggerOutput> {
    let Some(pool) = self.state.metrics_pool() else {
      return Err(McpPhase6OpsError::Unavailable(
        "Database pool is not configured".to_string(),
      ));
    };
    let store = myoxus_infrastructure::git_sync::SqlxGitSyncStore::new(pool);
    let policy = self.state.effective_git_sync_policy().await.map_err(|error| {
      warn!(%workspace_id, %error, "failed to resolve Git Sync policy for MCP trigger");
      McpPhase6OpsError::Unavailable("Failed to resolve Git Sync policy".to_string())
    })?;
    if !policy.enabled {
      return Err(McpPhase6OpsError::Forbidden(
        "Git Sync is disabled by administrator policy".to_string(),
      ));
    }
    let profile = store
      .get_profile_by_workspace(workspace_id)
      .await
      .map_err(|error| {
        warn!(%workspace_id, %error, "failed to load Git Sync profile for MCP trigger");
        McpPhase6OpsError::Internal("Git Sync profile lookup failed".to_string())
      })?
      .ok_or_else(|| McpPhase6OpsError::NotFound("No Git Sync profile configured for this workspace".to_string()))?;
    if !profile.enabled {
      return Err(McpPhase6OpsError::InvalidInput(
        "Git Sync profile is disabled".to_string(),
      ));
    }

    let run_direction = match direction {
      Some(GitSyncDirectionInput::Bidirectional) => SyncDirection::Bidirectional,
      Some(GitSyncDirectionInput::MyoxusToGit) => SyncDirection::MyoxusToGit,
      Some(GitSyncDirectionInput::GitToMyoxus) => SyncDirection::GitToMyoxus,
      None => profile.sync_direction,
    };
    if run_direction != profile.sync_direction {
      return Err(McpPhase6OpsError::InvalidInput(
        "Manual trigger direction must equal the configured profile direction".to_string(),
      ));
    }
    if !policy.is_sync_direction_allowed(run_direction) {
      return Err(McpPhase6OpsError::Forbidden(
        "Sync direction is not allowed by administrator policy".to_string(),
      ));
    }

    let (created, inserted) = store
      .create_pending_run_if_absent(profile.id, run_direction, GitSyncRunSource::Manual)
      .await
      .map_err(|error| {
        warn!(profile_id = %profile.id, %error, "failed to schedule Git Sync pending run via MCP");
        McpPhase6OpsError::Internal("Failed to schedule Git Sync run".to_string())
      })?;

    let queue = self.state.redis_queue().ok_or_else(|| {
      McpPhase6OpsError::Unavailable("Git Sync dispatcher is unavailable; Pending run remains recoverable".to_string())
    })?;
    let dispatched_run = crate::git_sync_engine::dispatch::dispatch_run(
      &queue,
      &store,
      crate::git_sync_engine::dispatch::pending_dispatch(created),
    )
    .await
    .map_err(|error| {
      warn!(profile_id = %profile.id, %error, "Git Sync MCP manual dispatch failed");
      McpPhase6OpsError::Unavailable("Git Sync dispatcher failed; Pending run remains recoverable".to_string())
    })?;

    Ok(GitSyncTriggerOutput {
      workspace_id,
      profile_id: profile.id,
      inserted,
      dispatched: dispatched_run.job_id.is_some(),
      run: map_git_sync_run(dispatched_run),
    })
  }

  #[instrument(skip_all)]
  async fn git_sync_conflict_authz_target(
    &self,
    workspace_id: Uuid,
    conflict_id: Uuid,
    conflict_kind: GitSyncConflictKindInput,
  ) -> McpPhase6OpsResult<GitSyncConflictAuthzTarget> {
    use myoxus_infrastructure::git_sync::{GitSyncStoreError, SqlxGitSyncStore};

    let Some(pool) = self.state.metrics_pool() else {
      return Err(McpPhase6OpsError::Unavailable(
        "Database pool is not configured".to_string(),
      ));
    };
    let store = SqlxGitSyncStore::new(pool);

    match conflict_kind {
      GitSyncConflictKindInput::Document => {
        let conflict = store.get_conflict(conflict_id).await.map_err(|error| {
          if matches!(error, GitSyncStoreError::NotFound) {
            McpPhase6OpsError::NotFound("Git Sync conflict not found".to_string())
          } else {
            warn!(%workspace_id, %conflict_id, %error, "failed to load Git Sync document conflict for MCP authz");
            McpPhase6OpsError::Internal("Failed to load Git Sync conflict".to_string())
          }
        })?;
        let profile = store.get_profile(conflict.profile_id).await.map_err(|error| {
          if matches!(error, GitSyncStoreError::NotFound) {
            McpPhase6OpsError::NotFound("Git Sync conflict not found".to_string())
          } else {
            warn!(%workspace_id, profile_id = %conflict.profile_id, %error, "failed to load Git Sync profile for MCP conflict authz");
            McpPhase6OpsError::Internal("Failed to load Git Sync conflict".to_string())
          }
        })?;
        if profile.workspace_id != workspace_id {
          return Err(McpPhase6OpsError::NotFound("Git Sync conflict not found".to_string()));
        }
        Ok(GitSyncConflictAuthzTarget {
          conflict_id: conflict.id,
          workspace_id: profile.workspace_id,
          profile_id: profile.id,
          doc_id: Some(conflict.doc_id),
          conflict_type: conflict.conflict_type.to_string(),
        })
      }
      GitSyncConflictKindInput::File => {
        let conflict = store.get_file_conflict(conflict_id).await.map_err(|error| {
          if matches!(error, GitSyncStoreError::NotFound) {
            McpPhase6OpsError::NotFound("Git Sync conflict not found".to_string())
          } else {
            warn!(%workspace_id, %conflict_id, %error, "failed to load Git Sync file conflict for MCP authz");
            McpPhase6OpsError::Internal("Failed to load Git Sync conflict".to_string())
          }
        })?;
        let profile = store.get_profile(conflict.profile_id).await.map_err(|error| {
          if matches!(error, GitSyncStoreError::NotFound) {
            McpPhase6OpsError::NotFound("Git Sync conflict not found".to_string())
          } else {
            warn!(%workspace_id, profile_id = %conflict.profile_id, %error, "failed to load Git Sync profile for MCP file conflict authz");
            McpPhase6OpsError::Internal("Failed to load Git Sync conflict".to_string())
          }
        })?;
        if profile.workspace_id != workspace_id {
          return Err(McpPhase6OpsError::NotFound("Git Sync conflict not found".to_string()));
        }
        Ok(GitSyncConflictAuthzTarget {
          conflict_id: conflict.id,
          workspace_id: profile.workspace_id,
          profile_id: profile.id,
          doc_id: None,
          conflict_type: conflict.conflict_type.to_string(),
        })
      }
    }
  }

  #[instrument(skip_all)]
  async fn git_sync_conflict_resolve(
    &self,
    actor_id: Uuid,
    input: GitSyncConflictResolveInput,
  ) -> McpPhase6OpsResult<GitSyncConflictResolveOutput> {
    use myoxus_infrastructure::git_sync::{GitSyncStoreError, SqlxGitSyncStore};

    match input.conflict_kind {
      GitSyncConflictKindInput::File => {
        if input.resolution == GitSyncConflictResolutionInput::ManualMerge {
          return Err(McpPhase6OpsError::InvalidInput(
            "ManualMerge is not supported for file conflicts".to_string(),
          ));
        }
        if input.merged_content.is_some() {
          return Err(McpPhase6OpsError::InvalidInput(
            "merged_content is only supported for ManualMerge document conflict resolution".to_string(),
          ));
        }
      }
      GitSyncConflictKindInput::Document => {
        if input.resolution == GitSyncConflictResolutionInput::ManualMerge {
          let Some(merged) = input.merged_content.as_deref() else {
            return Err(McpPhase6OpsError::InvalidInput(
              "merged_content is required when resolution is ManualMerge".to_string(),
            ));
          };
          if merged.trim().is_empty() {
            return Err(McpPhase6OpsError::InvalidInput(
              "merged_content must not be empty or whitespace-only".to_string(),
            ));
          }
          if merged.len() > MAX_GIT_SYNC_MANUAL_MERGE_BYTES {
            return Err(McpPhase6OpsError::InvalidInput(format!(
              "merged_content exceeds maximum size of {MAX_GIT_SYNC_MANUAL_MERGE_BYTES} bytes"
            )));
          }
        } else if input.merged_content.is_some() {
          return Err(McpPhase6OpsError::InvalidInput(
            "merged_content is only accepted when resolution is ManualMerge".to_string(),
          ));
        }
      }
    }

    let Some(pool) = self.state.metrics_pool() else {
      return Err(McpPhase6OpsError::Unavailable(
        "Database pool is not configured".to_string(),
      ));
    };
    let store = SqlxGitSyncStore::new(pool);
    let resolution = map_conflict_resolution_input(input.resolution);

    match input.conflict_kind {
      GitSyncConflictKindInput::Document => {
        let conflict = store.get_conflict(input.conflict_id).await.map_err(|error| {
          if matches!(error, GitSyncStoreError::NotFound) {
            McpPhase6OpsError::NotFound("Git Sync conflict not found".to_string())
          } else {
            warn!(workspace_id = %input.workspace_id, conflict_id = %input.conflict_id, %error, "failed to load Git Sync document conflict for MCP resolve");
            McpPhase6OpsError::Internal("Failed to load Git Sync conflict".to_string())
          }
        })?;
        let profile = store.get_profile(conflict.profile_id).await.map_err(|error| {
          if matches!(error, GitSyncStoreError::NotFound) {
            McpPhase6OpsError::NotFound("Git Sync conflict not found".to_string())
          } else {
            warn!(workspace_id = %input.workspace_id, profile_id = %conflict.profile_id, %error, "failed to load Git Sync profile for MCP resolve");
            McpPhase6OpsError::Internal("Failed to load Git Sync conflict".to_string())
          }
        })?;
        if profile.workspace_id != input.workspace_id {
          return Err(McpPhase6OpsError::NotFound("Git Sync conflict not found".to_string()));
        }

        let policy = self.state.effective_git_sync_policy().await.map_err(|error| {
          warn!(workspace_id = %input.workspace_id, conflict_id = %conflict.id, %error, "failed to resolve effective Git Sync policy for MCP conflict resolution");
          McpPhase6OpsError::Unavailable("Failed to resolve Git Sync policy".to_string())
        })?;
        let resolution_ctx = crate::git_sync_engine::conflicts::ConflictResolutionContext {
          store: &store,
          profile: &profile,
          resolved_by: actor_id,
          blob_storage: Some(self.state.storage().as_ref()),
          config: Some(&self.state.config),
          policy: Some(&policy),
          locks: Some(self.state.git_sync_locks()),
          lock_redis: Some(self.state.lock_redis()),
        };
        Box::pin(crate::git_sync_engine::conflicts::resolve_document_conflict(
          &resolution_ctx,
          &conflict,
          resolution,
          input.merged_content,
        ))
        .await
        .map_err(map_conflict_resolution_err)?;

        myoxus_infrastructure::quota_cache::QuotaCache::with_all_ttls(
          self.state.redis_port(),
          &self.state.config.redis.namespace,
          self.state.config.redis.cache_ttl_quota_seconds,
          self.state.config.redis.cache_ttl_usage_seconds,
          self.state.config.redis.cache_ttl_git_status_seconds,
        )
        .invalidate_git_status(profile.workspace_id)
        .await;

        let external_id = store
          .get_document_external_id_any_state(profile.workspace_id, conflict.doc_id)
          .await
          .ok()
          .flatten();

        tracing::info!(
          conflict_id = %conflict.id,
          workspace_id = %profile.workspace_id,
          resolution = %resolution,
          "document conflict resolved via MCP"
        );
        Ok(GitSyncConflictResolveOutput {
          resolved: true,
          workspace_id: profile.workspace_id,
          profile_id: profile.id,
          conflict_id: conflict.id,
          conflict_kind: GitSyncConflictKindInput::Document.as_str().to_string(),
          external_id,
          repo_path: conflict.repo_path,
          conflict_type: conflict.conflict_type.to_string(),
          resolution: resolution.to_string(),
        })
      }
      GitSyncConflictKindInput::File => {
        let conflict = store.get_file_conflict(input.conflict_id).await.map_err(|error| {
          if matches!(error, GitSyncStoreError::NotFound) {
            McpPhase6OpsError::NotFound("Git Sync conflict not found".to_string())
          } else {
            warn!(workspace_id = %input.workspace_id, conflict_id = %input.conflict_id, %error, "failed to load Git Sync file conflict for MCP resolve");
            McpPhase6OpsError::Internal("Failed to load Git Sync conflict".to_string())
          }
        })?;
        let profile = store.get_profile(conflict.profile_id).await.map_err(|error| {
          if matches!(error, GitSyncStoreError::NotFound) {
            McpPhase6OpsError::NotFound("Git Sync conflict not found".to_string())
          } else {
            warn!(workspace_id = %input.workspace_id, profile_id = %conflict.profile_id, %error, "failed to load Git Sync profile for MCP file resolve");
            McpPhase6OpsError::Internal("Failed to load Git Sync conflict".to_string())
          }
        })?;
        if profile.workspace_id != input.workspace_id {
          return Err(McpPhase6OpsError::NotFound("Git Sync conflict not found".to_string()));
        }

        let policy = self.state.effective_git_sync_policy().await.map_err(|error| {
          warn!(workspace_id = %input.workspace_id, conflict_id = %conflict.id, %error, "failed to resolve effective Git Sync policy for MCP file conflict resolution");
          McpPhase6OpsError::Unavailable("Failed to resolve Git Sync policy".to_string())
        })?;
        let resolution_ctx = crate::git_sync_engine::conflicts::ConflictResolutionContext {
          store: &store,
          profile: &profile,
          resolved_by: actor_id,
          blob_storage: Some(self.state.storage().as_ref()),
          config: Some(&self.state.config),
          policy: Some(&policy),
          locks: Some(self.state.git_sync_locks()),
          lock_redis: Some(self.state.lock_redis()),
        };
        Box::pin(crate::git_sync_engine::conflicts::resolve_file_conflict(
          &resolution_ctx,
          &conflict,
          resolution,
        ))
        .await
        .map_err(map_conflict_resolution_err)?;

        myoxus_infrastructure::quota_cache::QuotaCache::with_all_ttls(
          self.state.redis_port(),
          &self.state.config.redis.namespace,
          self.state.config.redis.cache_ttl_quota_seconds,
          self.state.config.redis.cache_ttl_usage_seconds,
          self.state.config.redis.cache_ttl_git_status_seconds,
        )
        .invalidate_git_status(profile.workspace_id)
        .await;

        tracing::info!(
          conflict_id = %conflict.id,
          workspace_id = %profile.workspace_id,
          resolution = %resolution,
          "file conflict resolved via MCP"
        );
        Ok(GitSyncConflictResolveOutput {
          resolved: true,
          workspace_id: profile.workspace_id,
          profile_id: profile.id,
          conflict_id: conflict.id,
          conflict_kind: GitSyncConflictKindInput::File.as_str().to_string(),
          external_id: None,
          repo_path: conflict.repo_path,
          conflict_type: conflict.conflict_type.to_string(),
          resolution: resolution.to_string(),
        })
      }
    }
  }

  // ── Inbox Notifications, Activity, Doc Audit & User Preferences ──────────

  #[instrument(skip_all)]
  async fn notification_list(
    &self,
    actor_id: Uuid,
    input: NotificationListInput,
  ) -> McpPhase6OpsResult<NotificationListOutput> {
    let connection = self
      .state
      .notification()
      .list_notifications(
        actor_id,
        NotificationListRequest {
          first: input.first,
          offset: input.offset,
          after: input.after,
          include_read: Some(input.include_read),
          notification_types: input.notification_types,
        },
      )
      .await
      .map_err(map_auth_err)?;

    let unread_count = self
      .state
      .notification()
      .unread_count(actor_id)
      .await
      .map_err(map_auth_err)?;

    let bodies = hydrate_notification_bodies(&self.state, actor_id, &connection.edges).await?;
    let mut edges = Vec::with_capacity(connection.edges.len());
    for edge in connection.edges {
      let raw_body = bodies.get(&edge.node.id).cloned().unwrap_or(edge.node.payload);
      let body = match raw_body {
        Value::Object(_) => raw_body,
        _ => json!({}),
      };
      edges.push(NotificationEdgeOutput {
        cursor: edge.cursor,
        notification: NotificationItemOutput {
          id: edge.node.id,
          notification_type: canonical_notification_type_label(&edge.node.notification_type).to_string(),
          level: edge.node.notification_level,
          read: edge.node.read_at.is_some(),
          read_at: edge.node.read_at,
          created_at: edge.node.created_at,
          updated_at: edge.node.updated_at,
          body,
        },
      });
    }

    Ok(NotificationListOutput {
      user_id: actor_id,
      unread_count,
      total_count: connection.total_count,
      edges,
      page_info: NotificationPageInfoOutput {
        start_cursor: connection.page_info.start_cursor,
        end_cursor: connection.page_info.end_cursor,
        has_next_page: connection.page_info.has_next_page,
        has_previous_page: connection.page_info.has_previous_page,
      },
    })
  }

  #[instrument(skip_all)]
  async fn notification_mark_read(
    &self,
    actor_id: Uuid,
    notification_id: Uuid,
  ) -> McpPhase6OpsResult<NotificationMarkReadOutput> {
    let changed = self
      .state
      .notification()
      .mark_notification_read(actor_id, notification_id)
      .await
      .map_err(map_auth_err)?;
    if changed {
      crate::websocket::publish_user_notification(
        self.state.redis_ws_adapter().map(AsRef::as_ref),
        actor_id,
        "notification_read",
        json!({
          "notificationId": notification_id,
          "read": true
        }),
      )
      .await;
    }
    let unread_count = self
      .state
      .notification()
      .unread_count(actor_id)
      .await
      .map_err(map_auth_err)?;
    Ok(NotificationMarkReadOutput {
      notification_id,
      marked_read: changed,
      unread_count,
    })
  }

  #[instrument(skip_all)]
  async fn notification_mark_all_read(&self, actor_id: Uuid) -> McpPhase6OpsResult<NotificationMarkAllReadOutput> {
    let affected = self
      .state
      .notification()
      .mark_all_notifications_read(actor_id)
      .await
      .map_err(map_auth_err)?;
    if affected > 0 {
      crate::websocket::publish_user_notification(
        self.state.redis_ws_adapter().map(AsRef::as_ref),
        actor_id,
        "notification_read_all",
        json!({ "affected": affected }),
      )
      .await;
    }
    let unread_count = self
      .state
      .notification()
      .unread_count(actor_id)
      .await
      .map_err(map_auth_err)?;
    Ok(NotificationMarkAllReadOutput {
      marked_count: affected,
      unread_count,
    })
  }

  #[instrument(skip_all)]
  async fn workspace_recent_activity_list(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    limit: i64,
    offset: i64,
    include_last_accessed_members: bool,
    member_limit_per_doc: i64,
  ) -> McpPhase6OpsResult<WorkspaceRecentActivityOutput> {
    let docs = self
      .state
      .doc()
      .list_workspace_docs(workspace_id, i64::MAX, 0)
      .await
      .map_err(map_auth_err)?;
    let mut readable =
      crate::document_access::filter_readable_workspace_documents(&self.state, actor_id, workspace_id, docs)
        .await
        .map_err(map_auth_err)?;
    readable.retain(|doc| !doc.is_workspace_root);
    readable.sort_by_key(|doc| std::cmp::Reverse(doc.updated_at));

    let total_count = readable.len() as i64;
    let has_next_page = (offset + limit) < total_count;
    let has_previous_page = offset > 0;

    let can_read_users = include_last_accessed_members
      && self
        .state
        .permission_service()
        .can(
          &WorkspaceResource {
            user_id: actor_id,
            workspace_id,
          },
          WorkspaceAction::UsersRead,
        )
        .await;

    let mut items = Vec::new();
    for doc in readable.into_iter().skip(offset as usize).take(limit as usize) {
      let last_accessed_members = if can_read_users {
        let rows = self
          .state
          .doc()
          .list_member_last_access(workspace_id, &doc.external_id, None, member_limit_per_doc, 0)
          .await
          .map_err(map_auth_err)?;
        rows
          .into_iter()
          .map(|row| RecentActivityMemberOutput {
            user_id: row.user_id,
            name: row.name,
            last_accessed_at: row.last_accessed_at,
          })
          .collect()
      } else {
        Vec::new()
      };
      items.push(WorkspaceRecentActivityItemOutput {
        external_id: doc.external_id,
        title: doc.title,
        doc_kind: doc_kind_label(doc.doc_kind).to_string(),
        created_at: doc.created_at,
        updated_at: doc.updated_at,
        creator_id: doc.created_by,
        last_updater_id: doc.updated_by,
        last_accessed_members,
      });
    }

    Ok(WorkspaceRecentActivityOutput {
      workspace_id,
      total_count,
      has_next_page,
      has_previous_page,
      last_accessed_members_visible: can_read_users,
      items,
    })
  }

  #[instrument(skip_all)]
  async fn doc_audit_list(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    doc_id: Uuid,
    external_id: &str,
    input: DocAuditListInput,
  ) -> McpPhase6OpsResult<DocAuditListOutput> {
    // Strictly bind workspace_id and doc_id onto the document-domain audit
    // projection so global admin/operational audit streams can never appear.
    let filter = DocumentAuditFilter {
      groups: input.groups,
      actor_user_id: None,
      target_type: None,
      target_id: None,
      workspace_id: Some(workspace_id),
      doc_id: Some(doc_id),
      event_key_prefix: input.event_key_prefix,
      from: input.from,
      to: input.to,
    };
    let store = self.state.document_audit_projection();
    let total_count = store
      .count_document_audit(&filter)
      .await
      .map_err(|err| McpPhase6OpsError::Unavailable(err.to_string()))?;
    let rows = store
      .list_document_audit(&filter, input.offset.max(0), input.limit.clamp(1, 200))
      .await
      .map_err(|err| McpPhase6OpsError::Unavailable(err.to_string()))?;

    let can_read_users = self
      .state
      .permission_service()
      .can(
        &WorkspaceResource {
          user_id: actor_id,
          workspace_id,
        },
        WorkspaceAction::UsersRead,
      )
      .await;

    let actor_ids: Vec<Uuid> = if can_read_users {
      rows
        .iter()
        .filter_map(|r| r.actor_user_id)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect()
    } else {
      Vec::new()
    };
    let user_names: HashMap<Uuid, String> = if actor_ids.is_empty() {
      HashMap::new()
    } else {
      self
        .state
        .auth()
        .get_users_by_ids(&actor_ids)
        .await
        .map_err(map_auth_err)?
        .into_iter()
        .filter_map(|(id, u)| {
          let trimmed = u.name.as_deref()?.trim();
          (!trimmed.is_empty()).then(|| (id, trimmed.to_string()))
        })
        .collect()
    };

    let doc_id_str = doc_id.to_string();
    let entries = rows
      .into_iter()
      .map(|entry: DocumentAuditEntry| {
        let target = match (entry.target_type, entry.target_id) {
          (Some(target_type), Some(raw_id)) => {
            // Never leak internal surrogate doc UUID as target.id when it
            // matches this document — project canonical `external_id` instead.
            let id = if raw_id == doc_id_str {
              external_id.to_string()
            } else {
              raw_id
            };
            Some(DocAuditTargetOutput {
              target_type,
              id,
              label: entry.target_label,
            })
          }
          _ => None,
        };
        let actor = if entry.actor_user_id.is_some() || entry.actor_label.is_some() || entry.actor_kind.is_some() {
          let resolved_name = entry
            .actor_user_id
            .and_then(|uid| user_names.get(&uid))
            .map(String::as_str);
          Some(DocAuditActorOutput {
            user_id: entry.actor_user_id,
            kind: entry.actor_kind.unwrap_or_else(|| {
              if entry.actor_user_id.is_some() {
                "user".to_string()
              } else {
                "system".to_string()
              }
            }),
            display_name: redact_audit_actor_label(entry.actor_label, resolved_name),
          })
        } else {
          None
        };
        DocAuditEntryOutput {
          id: entry.id,
          source: entry.source,
          group: entry.group_key,
          event_key: entry.event_key,
          source_category: entry.source_category,
          target,
          actor,
          old_value: entry.old_value.map(redact_audit_json),
          new_value: entry.new_value.map(redact_audit_json),
          metadata: entry.metadata.map(redact_audit_json),
          created_at: entry.created_at,
        }
      })
      .collect();

    Ok(DocAuditListOutput {
      workspace_id,
      external_id: external_id.to_string(),
      total_count,
      entries,
    })
  }

  #[instrument(skip_all)]
  async fn user_preferences_get(&self, actor_id: Uuid) -> McpPhase6OpsResult<UserPreferencesOutput> {
    let record = self
      .state
      .auth()
      .get_user_preferences(actor_id)
      .await
      .map_err(map_auth_err)?;
    let defaults = self.state.user_preference_defaults().await;
    let effective = record.values.resolve(&defaults);
    Ok(UserPreferencesOutput {
      user_id: actor_id,
      locale: effective.locale,
      default_document_language: effective.default_document_language,
      timezone: effective.timezone,
      date_format: effective.date_format,
      time_format: effective.time_format,
      color_mode: effective.color_mode,
      journal_first_day_of_week: effective.journal_first_day_of_week,
      journal_show_calendar_weeks: effective.journal_show_calendar_weeks,
      notifications: UserNotificationPreferencesOutput {
        receive_invitation_email: effective.receive_invitation_email,
        receive_mention_email: effective.receive_mention_email,
        receive_comment_email: effective.receive_comment_email,
        notify_created_documents: effective.notify_created_documents,
      },
      editor: UserEditorPreferencesOutput {
        font_family: effective.editor_font_family,
        font_size: effective.editor_font_size,
        new_document_mode: effective.new_document_mode,
        full_width_layout: effective.full_width_layout,
        open_document_mode: effective.open_document_mode,
        edgeless_default_theme: effective.edgeless_default_theme,
      },
      updated_at: record.updated_at,
    })
  }

  // ── Branding & PDF Export Settings ───────────────────────────────────────

  #[instrument(skip_all)]
  async fn workspace_branding_get(
    &self,
    _actor_id: Uuid,
    workspace_id: Uuid,
  ) -> McpPhase6OpsResult<WorkspaceBrandingOutput> {
    let Some(pool) = self.state.metrics_pool() else {
      return Err(McpPhase6OpsError::Unavailable(
        "Theme database pool is not configured".to_string(),
      ));
    };
    let profile = myoxus_infrastructure::branding::load_effective_theme_profile(&pool, Some(workspace_id))
      .await
      .map_err(map_repo_err)?;
    let app_branding = myoxus_infrastructure::branding::load_app_server_branding(&pool)
      .await
      .map_err(map_repo_err)?;
    let org = myoxus_infrastructure::branding::load_organization_identity(&pool)
      .await
      .map_err(map_repo_err)?;

    let address_lines = org
      .address_lines
      .as_array()
      .map(|items| items.iter().filter_map(Value::as_str).map(ToOwned::to_owned).collect())
      .unwrap_or_default();

    Ok(WorkspaceBrandingOutput {
      workspace_id,
      inherits_global: profile.scope != "workspace",
      scope: profile.scope,
      theme_mode: profile.theme_mode,
      theme: ThemeSummaryOutput {
        slug: profile.theme.slug,
        name: profile.theme.name,
        category: profile.theme.category,
        preview_group: profile.theme.preview_group,
        preview_order: profile.theme.preview_order,
        origin: profile.theme.origin,
        locked: profile.theme.locked,
        is_default: profile.theme.is_default,
        color_schema_slug: profile.theme.color_schema_slug,
        typography_slug: profile.theme.typography_slug,
        colors: profile.theme.colors,
        typography_styles: profile
          .theme
          .typography_styles
          .into_iter()
          .map(|s| ThemeTypographyStyleSummaryOutput {
            style_key: s.style_key,
            font_family_slug: s.font_family_slug,
            font_family: s.font_family,
            css_family: s.css_family,
            font_weight: s.font_weight,
            font_style: s.font_style,
            size_px: s.size_px,
            line_height: s.line_height,
            pdf_role: s.pdf_role,
          })
          .collect(),
      },
      logo: app_branding.logo.map(map_brand_asset),
      product_mark: app_branding.product_mark.map(map_brand_asset),
      organization: OrganizationIdentitySummaryOutput {
        display_name: org.display_name,
        legal_name: org.legal_name,
        short_name: org.short_name,
        jurisdiction: org.jurisdiction,
        website_url: org.website_url,
        address_lines,
      },
    })
  }

  #[instrument(skip_all)]
  async fn workspace_theme_catalog_list(
    &self,
    _actor_id: Uuid,
    workspace_id: Uuid,
  ) -> McpPhase6OpsResult<WorkspaceThemeCatalogOutput> {
    let Some(pool) = self.state.metrics_pool() else {
      return Err(McpPhase6OpsError::Unavailable(
        "Theme database pool is not configured".to_string(),
      ));
    };
    let active = myoxus_infrastructure::branding::load_effective_theme_profile(&pool, Some(workspace_id))
      .await
      .map_err(map_repo_err)?;
    let themes = myoxus_infrastructure::branding::list_themes(&pool)
      .await
      .map_err(map_repo_err)?;
    let font_families = myoxus_infrastructure::branding::list_font_families(&pool, false)
      .await
      .map_err(map_repo_err)?;
    let catalog_hash = myoxus_infrastructure::branding::bundled_theme_catalog_hash().map_err(map_repo_err)?;

    Ok(WorkspaceThemeCatalogOutput {
      workspace_id,
      active_theme_slug: active.theme.slug,
      active_theme_mode: active.theme_mode,
      inherits_global: active.scope != "workspace",
      catalog_hash,
      themes: themes
        .into_iter()
        .map(|t| ThemeCatalogEntryOutput {
          slug: t.slug,
          name: t.name,
          category: t.category,
          preview_group: t.preview_group,
          preview_order: t.preview_order,
          origin: t.origin,
          locked: t.locked,
          is_default: t.is_default,
          color_schema_slug: t.color_schema_slug,
          typography_slug: t.typography_slug,
        })
        .collect(),
      font_families: font_families
        .into_iter()
        .map(|f| ThemeFontFamilySummaryOutput {
          slug: f.slug,
          display_name: f.display_name,
          css_family: f.css_family,
          generic_class: f.generic_class,
          source: f.source,
          license_spdx: f.license_spdx,
          license_status: f.license_status,
          is_selectable: f.is_selectable,
        })
        .collect(),
    })
  }

  #[instrument(skip_all)]
  async fn document_branding_get(
    &self,
    _actor_id: Uuid,
    workspace_id: Uuid,
  ) -> McpPhase6OpsResult<DocumentBrandingOutput> {
    let brand_repo = self.state.pdf_brand_repo().ok_or_else(|| {
      McpPhase6OpsError::Unavailable("Document branding repository is not configured on this server".to_string())
    })?;
    let asset = brand_repo.get(workspace_id).await.map_err(map_repo_err)?;
    let palettes = brand_repo
      .list_document_color_palettes(workspace_id)
      .await
      .map_err(map_repo_err)?;
    Ok(build_document_branding_output(workspace_id, asset, palettes))
  }

  #[instrument(skip_all)]
  async fn document_branding_update(
    &self,
    actor_id: Uuid,
    api_key_id: Uuid,
    workspace_id: Uuid,
    input: DocumentBrandingUpdateInput,
  ) -> McpPhase6OpsResult<DocumentBrandingOutput> {
    let brand_repo = self.state.pdf_brand_repo().ok_or_else(|| {
      McpPhase6OpsError::Unavailable("Document branding repository is not configured on this server".to_string())
    })?;
    let audit_actor = AuditActor::api_key(actor_id, api_key_id);
    let now = Utc::now();

    // Validate palette availability before applying any mutation so partial
    // writes cannot occur when color_policy + footer_text are supplied together.
    if let (Some(policy), Some(palette_key)) = (input.color_policy.as_deref(), input.palette_key.as_deref()) {
      match policy {
        "plain" if palette_key != "plain" => {
          return Err(McpPhase6OpsError::InvalidInput(
            "plain document branding must use palette_key 'plain'".to_string(),
          ));
        }
        "theme_palette" if palette_key == "plain" => {
          return Err(McpPhase6OpsError::InvalidInput(
            "plain is its own document branding color policy, not a theme palette".to_string(),
          ));
        }
        "plain" | "theme_palette" => {}
        other => {
          return Err(McpPhase6OpsError::InvalidInput(format!(
            "Unsupported color_policy '{other}'"
          )));
        }
      }
      let exists = brand_repo
        .document_color_palette_exists(workspace_id, palette_key)
        .await
        .map_err(map_repo_err)?;
      if !exists {
        return Err(McpPhase6OpsError::InvalidInput(format!(
          "Document branding palette '{palette_key}' is not available for the workspace's effective theme"
        )));
      }
    }

    if let Some(footer_text) = input.footer_text {
      brand_repo
        .set_document_branding_text(workspace_id, footer_text, actor_id, now, Some(audit_actor.clone()))
        .await
        .map_err(map_repo_err)?;
    }

    if let (Some(policy), Some(palette_key)) = (input.color_policy.as_deref(), input.palette_key.as_deref()) {
      brand_repo
        .set_document_branding_color_policy(
          workspace_id,
          policy,
          palette_key,
          actor_id,
          now,
          Some(audit_actor.clone()),
        )
        .await
        .map_err(map_repo_err)?;
    } else if input.clear_colors {
      brand_repo
        .set_document_branding_colors(workspace_id, None, None, actor_id, now, Some(audit_actor))
        .await
        .map_err(map_repo_err)?;
    } else if let (Some(primary), Some(accent)) = (input.primary_color, input.accent_color) {
      brand_repo
        .set_document_branding_colors(
          workspace_id,
          Some(primary),
          Some(accent),
          actor_id,
          now,
          Some(audit_actor),
        )
        .await
        .map_err(map_repo_err)?;
    }

    let asset = brand_repo.get(workspace_id).await.map_err(map_repo_err)?;
    let palettes = brand_repo
      .list_document_color_palettes(workspace_id)
      .await
      .map_err(map_repo_err)?;
    Ok(build_document_branding_output(workspace_id, asset, palettes))
  }

  #[instrument(skip_all)]
  async fn pdf_export_settings_get(
    &self,
    _actor_id: Uuid,
    workspace_id: Uuid,
  ) -> McpPhase6OpsResult<PdfExportSettingsOutput> {
    let brand_repo = self.state.pdf_brand_repo().ok_or_else(|| {
      McpPhase6OpsError::Unavailable("PDF export settings repository is not configured on this server".to_string())
    })?;
    let asset = brand_repo.get(workspace_id).await.map_err(map_repo_err)?;
    Ok(build_pdf_export_settings_output(&self.state, workspace_id, asset))
  }

  #[instrument(skip_all)]
  async fn pdf_export_settings_update(
    &self,
    actor_id: Uuid,
    api_key_id: Uuid,
    workspace_id: Uuid,
    input: PdfExportSettingsUpdateInput,
  ) -> McpPhase6OpsResult<PdfExportSettingsOutput> {
    let brand_repo = self.state.pdf_brand_repo().ok_or_else(|| {
      McpPhase6OpsError::Unavailable("PDF export settings repository is not configured on this server".to_string())
    })?;
    let audit_actor = AuditActor::api_key(actor_id, api_key_id);
    let now = Utc::now();

    if let Some(template_id) = input.default_template_id {
      let assignment_repo = self.state.pdf_assignment_repo().ok_or_else(|| {
        McpPhase6OpsError::Unavailable(
          "PDF template assignment repository is not configured on this server".to_string(),
        )
      })?;
      assignment_repo
        .set_default(workspace_id, template_id, actor_id, Some(audit_actor.clone()))
        .await
        .map_err(|err| match err {
          RepositoryError::NotFound(_) => McpPhase6OpsError::InvalidInput(
            "PDF template is not assigned to this workspace — assign it before setting as default".to_string(),
          ),
          other => map_repo_err(other),
        })?;
    }

    let has_settings_patch = input.paper_size.is_some()
      || input.locale.is_some()
      || input.color_profile.is_some()
      || input.image_quality.is_some()
      || input.ligatures_enabled.is_some();

    if has_settings_patch {
      let patch = PdfExportSettingsPatch {
        workspace_id,
        default_template_id: None,
        default_paper_size: input.paper_size.map(Some),
        default_locale: input.locale.map(Some),
        default_color_profile: input.color_profile.map(Some),
        default_image_quality: input.image_quality.map(Some),
        ligatures_enabled: input.ligatures_enabled,
        updated_at: now,
        updated_by: actor_id,
      };
      brand_repo
        .upsert_pdf_export_settings(&patch, Some(audit_actor))
        .await
        .map_err(map_repo_err)?;
    }

    let asset = brand_repo.get(workspace_id).await.map_err(map_repo_err)?;
    Ok(build_pdf_export_settings_output(&self.state, workspace_id, asset))
  }
}

// ─── McpTranscriptionServices Implementation ─────────────────────────────────

fn map_transcription_job(workspace_id: Uuid, result: AudioJobResult) -> TranscriptionJobOutput {
  let status = match result.job.state {
    CopilotJobState::Pending => "pending",
    CopilotJobState::Claimed | CopilotJobState::Running => "running",
    CopilotJobState::Finished => "finished",
    CopilotJobState::Failed => "failed",
  };
  let blob_key = result.job.payload["blobId"].as_str().map(str::to_string);
  let target_external_id = result
    .job
    .payload
    .get("targetExternalId")
    .or_else(|| result.job.payload.get("docExternalId"))
    .and_then(Value::as_str)
    .map(str::to_string);

  let (model, language, duration_seconds, text, segments, title, summary, actions) = match result.transcript {
    Some(stored) => {
      let segments = stored
        .response
        .segments
        .into_iter()
        .map(|s| TranscriptionSegmentOutput {
          text: s.text,
          start_seconds: s.start_seconds,
          end_seconds: s.end_seconds,
          speaker: s.speaker,
        })
        .collect();
      (
        Some(stored.model),
        stored.response.language,
        stored.response.duration_seconds,
        Some(stored.response.text),
        segments,
        stored.title,
        stored.summary,
        stored.actions,
      )
    }
    None => (None, None, None, None, Vec::new(), None, None, None),
  };

  TranscriptionJobOutput {
    job_id: result.job.id,
    workspace_id: result.job.workspace_id.unwrap_or(workspace_id),
    blob_key,
    status: status.to_string(),
    error_message: result.job.error_message,
    model,
    language,
    duration_seconds,
    text,
    segments,
    title,
    summary,
    actions,
    target_external_id,
    created_at: result.job.created_at,
    updated_at: result.job.updated_at,
  }
}

#[async_trait]
impl McpTranscriptionServices for ApiMcpTranscriptionServices {
  #[instrument(skip_all)]
  async fn transcription_submit(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    blob_key: &str,
  ) -> McpPhase6OpsResult<TranscriptionJobOutput> {
    // Re-check live STT config on every call so disabling STT at runtime fails closed.
    let (config, service_result) = self.state.transcription_snapshot().await;
    if !(config.enabled && config.configured()) {
      return Err(McpPhase6OpsError::Unavailable(
        "Audio transcription is not enabled or configured".to_string(),
      ));
    }
    let service = service_result.map_err(|err| McpPhase6OpsError::Unavailable(err.to_string()))?;
    let pipeline = self.state.transcription_pipeline().map_err(map_auth_err)?;
    let job = pipeline
      .submit(
        actor_id,
        workspace_id,
        blob_key,
        Vec::new(),
        service,
        self.state.transcription_job_policy(),
      )
      .await
      .map_err(map_auth_err)?;

    let results = self
      .state
      .transcription_results()
      .query(
        TranscriptionResultQuery {
          user_id: actor_id,
          workspace_id: Some(workspace_id),
          job_id: Some(job.id),
          blob_id: None,
        },
        &self.state.permission_service(),
      )
      .await
      .map_err(map_auth_err)?;

    let result = results
      .into_iter()
      .next()
      .ok_or_else(|| McpPhase6OpsError::NotFound("Transcription job not found".to_string()))?;
    Ok(map_transcription_job(workspace_id, result))
  }

  #[instrument(skip_all)]
  async fn transcription_status_get(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    job_id: Option<Uuid>,
    blob_key: Option<&str>,
  ) -> McpPhase6OpsResult<TranscriptionJobOutput> {
    let (config, _) = self.state.transcription_snapshot().await;
    if !(config.enabled && config.configured()) {
      return Err(McpPhase6OpsError::Unavailable(
        "Audio transcription is not enabled or configured".to_string(),
      ));
    }
    let results = self
      .state
      .transcription_results()
      .query(
        TranscriptionResultQuery {
          user_id: actor_id,
          workspace_id: Some(workspace_id),
          job_id,
          blob_id: blob_key.map(ToOwned::to_owned),
        },
        &self.state.permission_service(),
      )
      .await
      .map_err(map_auth_err)?;

    let result = results
      .into_iter()
      .next()
      .ok_or_else(|| McpPhase6OpsError::NotFound("Transcription job not found".to_string()))?;
    Ok(map_transcription_job(workspace_id, result))
  }
}
