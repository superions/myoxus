// SPDX-License-Identifier: AGPL-3.0-or-later
//! Application ports and DTO contracts for Phase 6 operational MCP capabilities:
//! - `MCP-FC-22`: Cross-Workspace Content Operations (XWS: preflight, execute,
//!   status, undo) and Git Sync operational reads, trigger, and conflict
//!   resolution (`git_sync_status`, `git_sync_runs_list`,
//!   `git_sync_bindings_list`, `git_sync_conflicts_list`, `git_sync_trigger`,
//!   `git_sync_conflict_resolve`).
//! - `MCP-FC-23`: User Inbox notifications (Phases 1–2 only; locked Phase 3
//!   contributor notifications `DNOT-06`–`DNOT-07` remain excluded), workspace
//!   recent activity, redacted document audit feed, read-only user preferences,
//!   workspace/document branding & PDF export settings, and audio transcription
//!   (behind a dedicated [`McpTranscriptionServices`] capability port so STT
//!   tools stay hidden from discovery whenever STT is unconfigured).
//!
//! `myoxus-mcp` consumes [`McpPhase6OpsServices`] and
//! [`McpTranscriptionServices`] exclusively as application ports, keeping zero
//! SQLx or infrastructure dependencies in the MCP crate.

use std::collections::BTreeMap;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;
use uuid::Uuid;

/// Maximum UTF-8 bytes returned per side (`myoxusContent` / `gitContent`)
/// when `git_sync_conflicts_list` is invoked with `include_content = true`.
pub const MAX_GIT_SYNC_CONFLICT_CONTENT_BYTES: usize = 64 * 1024;

/// Maximum UTF-8 bytes accepted for `merged_content` in
/// `git_sync_conflict_resolve` (`ManualMerge`), aligned with the 1 MiB
/// Markdown ceiling of other MCP document write tools under the 2 MiB HTTP
/// transport body cap.
pub const MAX_GIT_SYNC_MANUAL_MERGE_BYTES: usize = 1024 * 1024;

/// Maximum number of explicit source resources accepted in a single XWS
/// preflight request (aligned with `MAX_OPERATION_SELECTION_RESOURCES`).
pub const MAX_XWS_SELECTION_RESOURCES: usize = 256;

/// Typed application error returned by [`McpPhase6OpsServices`] and
/// [`McpTranscriptionServices`].
#[derive(Debug, Error)]
pub enum McpPhase6OpsError {
  #[error("{0}")]
  InvalidInput(String),
  #[error("{0}")]
  Forbidden(String),
  #[error("{0}")]
  NotFound(String),
  #[error("{0}")]
  Conflict(String),
  #[error("{0}")]
  TooLarge(String),
  #[error("{0}")]
  Unavailable(String),
  #[error("{0}")]
  Internal(String),
}

pub type McpPhase6OpsResult<T> = Result<T, McpPhase6OpsError>;

// ─── XWS: Cross-Workspace Content Operations (MCP-FC-22) ─────────────────────

/// Operation family supported by `workspace_content_op_preflight`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum XwsOperationKind {
  Copy,
  Move,
  Link,
  #[serde(alias = "extract")]
  ExtractFolder,
}

impl XwsOperationKind {
  pub const fn as_str(self) -> &'static str {
    match self {
      Self::Copy => "copy",
      Self::Move => "move",
      Self::Link => "link",
      Self::ExtractFolder => "extract_folder",
    }
  }
}

/// Supported resource kinds selectable in XWS requests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum XwsResourceKind {
  Document,
  Database,
  Folder,
  Tag,
  Blob,
}

impl XwsResourceKind {
  pub const fn as_str(self) -> &'static str {
    match self {
      Self::Document => "document",
      Self::Database => "database",
      Self::Folder => "folder",
      Self::Tag => "tag",
      Self::Blob => "blob",
    }
  }
}

/// Git-Sync handling choice for Git-enabled `extract_folder` operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum XwsGitSyncChoice {
  Move,
  Disconnect,
}

/// One resource selector inside `workspace_content_op_preflight`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct XwsResourceInput {
  pub kind: XwsResourceKind,
  pub id: String,
}

/// Request payload for `workspace_content_op_preflight`.
#[derive(Debug, Clone)]
pub struct XwsPreflightInput {
  pub idempotency_id: Uuid,
  pub kind: XwsOperationKind,
  pub source_workspace_id: Uuid,
  pub target_workspace_id: Option<Uuid>,
  pub resources: Option<Vec<XwsResourceInput>>,
  pub folder_id: Option<String>,
  pub copy_document_acl: bool,
  pub extract_workspace_name: Option<String>,
  pub git_sync_choice: Option<XwsGitSyncChoice>,
  pub link_entry_id: Option<String>,
  pub link_parent_id: Option<String>,
  pub link_index: Option<String>,
}

/// Explicit confirmation item submitted to `workspace_content_op_execute` or
/// `workspace_content_op_undo(execute = true)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum XwsConfirmationInput {
  AddTargetMember {
    user_id: Uuid,
    role: String,
  },
  CopyDocumentAcl {
    workspace_id: Uuid,
    resource_kind: XwsResourceKind,
    id: String,
  },
}

/// Request payload for `workspace_content_op_execute`.
#[derive(Debug, Clone)]
pub struct XwsExecuteInput {
  pub operation_id: Uuid,
  pub revision: String,
  pub confirmations: Vec<XwsConfirmationInput>,
}

/// Request payload for `workspace_content_op_undo`.
#[derive(Debug, Clone)]
pub struct XwsUndoInput {
  pub origin_operation_id: Uuid,
  pub undo_idempotency_id: Uuid,
  pub execute: bool,
  pub confirmations: Vec<XwsConfirmationInput>,
}

/// Qualified resource identity returned by XWS projections.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct XwsResourceOutput {
  pub workspace_id: Uuid,
  pub kind: String,
  pub id: String,
}

/// Required confirmation entry projected by XWS preflight.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct XwsConfirmationOutput {
  pub kind: String,
  pub user_id: Option<Uuid>,
  pub role: Option<String>,
  pub resource: Option<XwsResourceOutput>,
}

/// Target workspace membership impact projected by XWS preflight.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct XwsMembershipImpactOutput {
  pub user_id: Uuid,
  pub current_role: Option<String>,
  pub required_role: String,
  pub required_capability: String,
}

/// Planned resource conflict projected by XWS preflight.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct XwsConflictOutput {
  pub kind: String,
  pub resource: XwsResourceOutput,
  pub suggested_name: Option<String>,
}

/// Resource count per kind projected by XWS preflight.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct XwsKindCountOutput {
  pub kind: String,
  pub count: usize,
}

/// Content-free Git Sync handoff summary projected for Git-enabled Extracts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct XwsGitSyncSummaryOutput {
  pub is_undo: bool,
  pub choice: String,
  pub repository: String,
  pub branch: String,
  pub source_profile_id: Uuid,
  pub new_root: String,
  pub own_manifest: String,
  pub intended_enabled: bool,
}

/// Actor-scoped, redacted XWS operation status projection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct XwsOperationOutput {
  pub id: Uuid,
  pub kind: String,
  pub source_workspace_id: Uuid,
  pub target_workspace_id: Option<Uuid>,
  pub status: String,
  pub revision: Option<String>,
  pub error_code: Option<String>,
  pub error_phase: Option<String>,
  pub error_message: Option<String>,
  pub origin_operation_id: Option<Uuid>,
  pub git_sync_pending: bool,
  pub git_sync_error_code: Option<String>,
  pub git_sync_retry_exhausted: bool,
  pub git_sync: Option<XwsGitSyncSummaryOutput>,
}

/// Output of `workspace_content_op_preflight`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct XwsPreflightOutput {
  pub operation: XwsOperationOutput,
  pub revision: String,
  pub blockers: Vec<String>,
  pub git_sync: Option<XwsGitSyncSummaryOutput>,
  pub missing_resources: Vec<XwsResourceOutput>,
  pub required_confirmations: Vec<XwsConfirmationOutput>,
  pub membership_impacts: Vec<XwsMembershipImpactOutput>,
  pub conflicts: Vec<XwsConflictOutput>,
  pub resource_counts: Vec<XwsKindCountOutput>,
  pub resource_count: usize,
  pub membership_impact_count: usize,
}

/// Output of `workspace_content_op_undo`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct XwsUndoOutput {
  pub executed: bool,
  pub operation: XwsOperationOutput,
  pub preflight: XwsPreflightOutput,
}

// ─── Git Sync Reads, Manual Trigger & Conflict Resolution (MCP-FC-22) ────────

/// Optional manual trigger direction selector for `git_sync_trigger`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GitSyncDirectionInput {
  #[serde(alias = "bidirectional")]
  Bidirectional,
  #[serde(alias = "myoxus_to_git")]
  MyoxusToGit,
  #[serde(alias = "git_to_myoxus")]
  GitToMyoxus,
}

/// Scrubbed per-file diagnostic recorded on a Git Sync run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitSyncFileDiagnosticOutput {
  pub repo_path: String,
  pub kind: String,
  pub detected_mime: Option<String>,
  pub message: String,
}

/// Credential-free Git Sync profile summary.
///
/// Secrets, tokens, passwords, SSH private keys, passphrases, webhook secrets,
/// encrypted credential bytes, and internal credential pointers are NEVER
/// included in this projection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitSyncProfileSummaryOutput {
  pub id: Uuid,
  pub workspace_id: Uuid,
  pub repo_url: String,
  pub branch: String,
  pub root_path: String,
  pub manifest_path: String,
  pub sync_direction: String,
  pub trigger_mode: String,
  pub polling_interval_secs: Option<i64>,
  pub cron_expression: Option<String>,
  pub cron_timezone: Option<String>,
  pub cron_misfire_policy: Option<String>,
  pub cron_next_scheduled_at: Option<DateTime<Utc>>,
  pub cron_pending_misfire_scheduled_for: Option<DateTime<Utc>>,
  pub auth_method: String,
  pub enabled: bool,
  pub max_mirror_storage_mb: Option<i64>,
  pub office_sync_mode: Option<String>,
  pub standalone_file_mode: Option<String>,
  pub effective_office_sync_mode: String,
  pub effective_standalone_file_mode: String,
  pub credential_configured: bool,
  pub credential_inherited: bool,
  pub credential_expires_at: Option<DateTime<Utc>>,
  pub created_at: DateTime<Utc>,
  pub updated_at: DateTime<Utc>,
}

/// Concrete Git Sync run execution record (credential-scrubbed).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitSyncRunOutput {
  pub id: Uuid,
  pub direction: String,
  pub trigger_source: String,
  pub scheduled_for: Option<DateTime<Utc>>,
  pub status: String,
  pub started_at: DateTime<Utc>,
  pub finished_at: Option<DateTime<Utc>>,
  pub job_id: Option<String>,
  pub commit_before: Option<String>,
  pub commit_after: Option<String>,
  pub observed_remote_oid: Option<String>,
  pub reconciliation_required: bool,
  pub reconciliation_reason: Option<String>,
  pub docs_created: i32,
  pub docs_updated: i32,
  pub docs_deleted: i32,
  pub conflicts_found: i32,
  pub files_pulled: i32,
  pub files_pushed: i32,
  pub files_deleted: i32,
  pub files_denied: i32,
  pub files_warned: i32,
  pub folders_synced: i32,
  pub file_diagnostics: Vec<GitSyncFileDiagnosticOutput>,
  pub error_message: Option<String>,
  pub error_class: Option<String>,
}

/// Workspace-scoped Git mirror storage usage (never exposes host disk paths or
/// other workspaces' repository counts).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitSyncMirrorStorageOutput {
  pub mirror_bytes: u64,
  pub limit_bytes: u64,
  pub usage_percent: f64,
}

/// Output of `git_sync_status`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitSyncStatusOutput {
  pub workspace_id: Uuid,
  pub policy_enabled: bool,
  pub configured: bool,
  pub profile: Option<GitSyncProfileSummaryOutput>,
  pub last_run: Option<GitSyncRunOutput>,
  pub open_conflicts: i32,
  pub total_bindings: i32,
  pub open_doc_conflicts: i32,
  pub open_file_conflicts: i32,
  pub total_doc_bindings: i32,
  pub total_file_bindings: i32,
  pub partial_session_id: Option<String>,
  pub partial_status: Option<String>,
  pub partial_has_more: bool,
  pub partial_total_items: i32,
  pub partial_processed_items: i32,
  pub partial_failed_items: i32,
  pub storage_usage: GitSyncMirrorStorageOutput,
}

/// Output of `git_sync_runs_list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitSyncRunsListOutput {
  pub workspace_id: Uuid,
  pub profile_id: Option<Uuid>,
  pub runs: Vec<GitSyncRunOutput>,
}

/// Document-to-Git-file binding summary. Uses workspace `externalId` rather
/// than internal document UUIDs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitSyncDocBindingOutput {
  pub id: Uuid,
  pub external_id: Option<String>,
  pub sync_id: Uuid,
  pub repo_path: String,
  pub source_format: String,
  pub baseline_repo_path: Option<String>,
  pub tombstone: bool,
  pub updated_at: DateTime<Utc>,
}

/// Blob-to-Git-file binding summary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitSyncFileBindingOutput {
  pub id: Uuid,
  pub blob_key: String,
  pub repo_path: String,
  pub content_hash: String,
  pub mime_type: String,
  pub file_size: i64,
  pub tombstoned: bool,
  pub created_at: DateTime<Utc>,
  pub updated_at: DateTime<Utc>,
}

/// Output of `git_sync_bindings_list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitSyncBindingsListOutput {
  pub workspace_id: Uuid,
  pub profile_id: Option<Uuid>,
  pub total_document_bindings: usize,
  pub total_file_bindings: usize,
  pub document_bindings: Vec<GitSyncDocBindingOutput>,
  pub file_bindings: Vec<GitSyncFileBindingOutput>,
}

/// Document conflict summary. Conflict bodies are omitted unless requested via
/// `include_content = true` AND the caller holds live `DocAction::Read`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitSyncDocConflictOutput {
  pub id: Uuid,
  pub binding_id: Option<Uuid>,
  pub external_id: Option<String>,
  pub repo_path: String,
  pub conflict_type: String,
  pub resolution: String,
  pub source_format: String,
  pub myoxus_repo_path: Option<String>,
  pub git_repo_path: Option<String>,
  pub baseline_repo_path: Option<String>,
  pub myoxus_content: Option<String>,
  pub git_content: Option<String>,
  pub content_truncated: bool,
  pub allowed_resolutions: Vec<String>,
  pub created_at: DateTime<Utc>,
  pub resolved_at: Option<DateTime<Utc>>,
}

/// File conflict summary (hash-based; no mergeable text body).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitSyncFileConflictOutput {
  pub id: Uuid,
  pub run_id: Uuid,
  pub binding_id: Option<Uuid>,
  pub blob_key: Option<String>,
  pub repo_path: String,
  pub conflict_type: String,
  pub resolution: String,
  pub git_hash: Option<String>,
  pub myoxus_hash: Option<String>,
  pub baseline_hash: Option<String>,
  pub allowed_resolutions: Vec<String>,
  pub created_at: DateTime<Utc>,
  pub resolved_at: Option<DateTime<Utc>>,
}

/// Output of `git_sync_conflicts_list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitSyncConflictsListOutput {
  pub workspace_id: Uuid,
  pub profile_id: Option<Uuid>,
  pub document_conflicts: Vec<GitSyncDocConflictOutput>,
  pub file_conflicts: Vec<GitSyncFileConflictOutput>,
}

/// Output of `git_sync_trigger`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitSyncTriggerOutput {
  pub workspace_id: Uuid,
  pub profile_id: Uuid,
  pub inserted: bool,
  pub dispatched: bool,
  pub run: GitSyncRunOutput,
}

/// Target conflict kind selector for `git_sync_conflict_resolve`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GitSyncConflictKindInput {
  Document,
  File,
}

impl GitSyncConflictKindInput {
  pub const fn as_str(self) -> &'static str {
    match self {
      Self::Document => "document",
      Self::File => "file",
    }
  }
}

/// Conflict resolution strategy for `git_sync_conflict_resolve`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GitSyncConflictResolutionInput {
  #[serde(alias = "myoxus_wins")]
  MyoxusWins,
  #[serde(alias = "git_wins")]
  GitWins,
  #[serde(alias = "manual_merge")]
  ManualMerge,
  #[serde(alias = "dismissed")]
  Dismissed,
}

impl GitSyncConflictResolutionInput {
  pub const fn as_str(self) -> &'static str {
    match self {
      Self::MyoxusWins => "MyoxusWins",
      Self::GitWins => "GitWins",
      Self::ManualMerge => "ManualMerge",
      Self::Dismissed => "Dismissed",
    }
  }
}

/// Workspace-verified authorization target returned before idempotency
/// admission, replay, or mutation in `git_sync_conflict_resolve`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitSyncConflictAuthzTarget {
  pub conflict_id: Uuid,
  pub workspace_id: Uuid,
  pub profile_id: Uuid,
  pub doc_id: Option<Uuid>,
  pub conflict_type: String,
}

/// Request payload for `git_sync_conflict_resolve`.
#[derive(Debug, Clone)]
pub struct GitSyncConflictResolveInput {
  pub workspace_id: Uuid,
  pub conflict_id: Uuid,
  pub conflict_kind: GitSyncConflictKindInput,
  pub resolution: GitSyncConflictResolutionInput,
  pub merged_content: Option<String>,
}

/// Output of `git_sync_conflict_resolve`.
///
/// Uses workspace `externalId` rather than internal document UUIDs to preserve
/// the Dual-ID MCP isolation boundary (`None` for file conflicts or documents
/// without an assigned external identifier).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitSyncConflictResolveOutput {
  pub resolved: bool,
  pub workspace_id: Uuid,
  pub profile_id: Uuid,
  pub conflict_id: Uuid,
  pub conflict_kind: String,
  pub external_id: Option<String>,
  pub repo_path: String,
  pub conflict_type: String,
  pub resolution: String,
}

// ─── Inbox Notifications, Activity, Doc Audit & Preferences (MCP-FC-23) ──────

/// Request payload for `notification_list` (Phases 1–2 user Inbox only).
#[derive(Debug, Clone, Default)]
pub struct NotificationListInput {
  pub first: Option<i64>,
  pub offset: Option<i64>,
  pub after: Option<String>,
  pub include_read: bool,
  pub notification_types: Option<Vec<String>>,
}

/// Single hydrated Inbox notification item.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationItemOutput {
  pub id: Uuid,
  pub notification_type: String,
  pub level: String,
  pub read: bool,
  pub read_at: Option<DateTime<Utc>>,
  pub created_at: DateTime<Utc>,
  pub updated_at: DateTime<Utc>,
  pub body: Value,
}

/// Cursor edge returned by `notification_list`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationEdgeOutput {
  pub cursor: String,
  pub notification: NotificationItemOutput,
}

/// Relay-style pagination metadata for `notification_list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationPageInfoOutput {
  pub start_cursor: Option<String>,
  pub end_cursor: Option<String>,
  pub has_next_page: bool,
  pub has_previous_page: bool,
}

/// Output of `notification_list`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationListOutput {
  pub user_id: Uuid,
  pub unread_count: i64,
  pub total_count: i64,
  pub edges: Vec<NotificationEdgeOutput>,
  pub page_info: NotificationPageInfoOutput,
}

/// Output of `notification_mark_read`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationMarkReadOutput {
  pub notification_id: Uuid,
  pub marked_read: bool,
  pub unread_count: i64,
}

/// Output of `notification_mark_all_read`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationMarkAllReadOutput {
  pub marked_count: i64,
  pub unread_count: i64,
}

/// Member access entry attached to `workspace_recent_activity_list` when
/// requested and authorized by `WorkspaceAction::UsersRead`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecentActivityMemberOutput {
  pub user_id: Uuid,
  pub name: String,
  pub last_accessed_at: DateTime<Utc>,
}

/// One recently updated document entry in `workspace_recent_activity_list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceRecentActivityItemOutput {
  pub external_id: String,
  pub title: String,
  pub doc_kind: String,
  pub created_at: DateTime<Utc>,
  pub updated_at: DateTime<Utc>,
  pub creator_id: Option<Uuid>,
  pub last_updater_id: Option<Uuid>,
  pub last_accessed_members: Vec<RecentActivityMemberOutput>,
}

/// Output of `workspace_recent_activity_list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceRecentActivityOutput {
  pub workspace_id: Uuid,
  pub total_count: i64,
  pub has_next_page: bool,
  pub has_previous_page: bool,
  pub last_accessed_members_visible: bool,
  pub items: Vec<WorkspaceRecentActivityItemOutput>,
}

/// Filter parameters for `doc_audit_list`.
#[derive(Debug, Clone, Default)]
pub struct DocAuditListInput {
  pub groups: Option<Vec<String>>,
  pub event_key_prefix: Option<String>,
  pub from: Option<DateTime<Utc>>,
  pub to: Option<DateTime<Utc>>,
  pub limit: i64,
  pub offset: i64,
}

/// Redacted actor descriptor on a document audit entry (never leaks emails or
/// API-key credentials).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocAuditActorOutput {
  pub user_id: Option<Uuid>,
  pub kind: String,
  pub display_name: Option<String>,
}

/// Target descriptor on a document audit entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocAuditTargetOutput {
  pub target_type: String,
  pub id: String,
  pub label: Option<String>,
}

/// Redacted document-domain audit entry returned by `doc_audit_list`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocAuditEntryOutput {
  pub id: String,
  pub source: String,
  pub group: String,
  pub event_key: String,
  pub source_category: String,
  pub target: Option<DocAuditTargetOutput>,
  pub actor: Option<DocAuditActorOutput>,
  pub old_value: Option<Value>,
  pub new_value: Option<Value>,
  pub metadata: Option<Value>,
  pub created_at: DateTime<Utc>,
}

/// Output of `doc_audit_list`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocAuditListOutput {
  pub workspace_id: Uuid,
  pub external_id: String,
  pub total_count: i64,
  pub entries: Vec<DocAuditEntryOutput>,
}

/// Read-only Phases 1–2 notification preference toggles for the API-key owner.
/// Phase 3 contributor notification settings (`DNOT-06`–`DNOT-07`) are
/// deliberately excluded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserNotificationPreferencesOutput {
  pub receive_invitation_email: bool,
  pub receive_mention_email: bool,
  pub receive_comment_email: bool,
  pub notify_created_documents: bool,
}

/// Read-only editor display preferences for the API-key owner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserEditorPreferencesOutput {
  pub font_family: String,
  pub font_size: u8,
  pub new_document_mode: String,
  pub full_width_layout: bool,
  pub open_document_mode: String,
  pub edgeless_default_theme: String,
}

/// Output of `user_preferences_get`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserPreferencesOutput {
  pub user_id: Uuid,
  pub locale: String,
  pub default_document_language: String,
  pub timezone: String,
  pub date_format: String,
  pub time_format: String,
  pub color_mode: String,
  pub journal_first_day_of_week: String,
  pub journal_show_calendar_weeks: bool,
  pub notifications: UserNotificationPreferencesOutput,
  pub editor: UserEditorPreferencesOutput,
  pub updated_at: Option<DateTime<Utc>>,
}

// ─── Branding & PDF Export Settings (MCP-FC-23) ──────────────────────────────

/// Public brand asset metadata exposed on `workspace_branding_get`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrandAssetSummaryOutput {
  pub id: Uuid,
  pub slot: String,
  pub variant: String,
  pub quality_class: String,
  pub public_url: Option<String>,
  pub mime: String,
  pub width_px: Option<i32>,
  pub height_px: Option<i32>,
}

/// Typography style entry in the effective workspace theme projection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThemeTypographyStyleSummaryOutput {
  pub style_key: String,
  pub font_family_slug: String,
  pub font_family: String,
  pub css_family: String,
  pub font_weight: i32,
  pub font_style: String,
  pub size_px: Option<f64>,
  pub line_height: Option<f64>,
  pub pdf_role: Option<String>,
}

/// Effective theme definition returned by `workspace_branding_get`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThemeSummaryOutput {
  pub slug: String,
  pub name: String,
  pub category: Option<String>,
  pub preview_group: Option<String>,
  pub preview_order: i32,
  pub origin: String,
  pub locked: bool,
  pub is_default: bool,
  pub color_schema_slug: String,
  pub typography_slug: String,
  pub colors: BTreeMap<String, BTreeMap<String, String>>,
  pub typography_styles: Vec<ThemeTypographyStyleSummaryOutput>,
}

/// Public organization identity summary exposed on `workspace_branding_get`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrganizationIdentitySummaryOutput {
  pub display_name: Option<String>,
  pub legal_name: Option<String>,
  pub short_name: Option<String>,
  pub jurisdiction: Option<String>,
  pub website_url: Option<String>,
  pub address_lines: Vec<String>,
}

/// Output of `workspace_branding_get`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceBrandingOutput {
  pub workspace_id: Uuid,
  pub scope: String,
  pub inherits_global: bool,
  pub theme_mode: String,
  pub theme: ThemeSummaryOutput,
  pub logo: Option<BrandAssetSummaryOutput>,
  pub product_mark: Option<BrandAssetSummaryOutput>,
  pub organization: OrganizationIdentitySummaryOutput,
}

/// One theme entry in `workspace_theme_catalog_list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThemeCatalogEntryOutput {
  pub slug: String,
  pub name: String,
  pub category: Option<String>,
  pub preview_group: Option<String>,
  pub preview_order: i32,
  pub origin: String,
  pub locked: bool,
  pub is_default: bool,
  pub color_schema_slug: String,
  pub typography_slug: String,
}

/// Font family entry in `workspace_theme_catalog_list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThemeFontFamilySummaryOutput {
  pub slug: String,
  pub display_name: String,
  pub css_family: String,
  pub generic_class: String,
  pub source: String,
  pub license_spdx: String,
  pub license_status: String,
  pub is_selectable: bool,
}

/// Output of `workspace_theme_catalog_list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceThemeCatalogOutput {
  pub workspace_id: Uuid,
  pub active_theme_slug: String,
  pub active_theme_mode: String,
  pub inherits_global: bool,
  pub catalog_hash: String,
  pub themes: Vec<ThemeCatalogEntryOutput>,
  pub font_families: Vec<ThemeFontFamilySummaryOutput>,
}

/// Document-safe color palette derived by the server for the workspace's theme.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentBrandColorPaletteOutput {
  pub theme_slug: String,
  pub theme_name: String,
  pub palette_key: String,
  pub name: String,
  pub primary_color: String,
  pub accent_color: String,
  pub rule_color: String,
  pub text_color: String,
  pub background_color: String,
  pub is_default: bool,
}

/// Output of `document_branding_get` and `document_branding_update`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentBrandingOutput {
  pub workspace_id: Uuid,
  pub logo_large_blob: Option<String>,
  pub logo_small_blob: Option<String>,
  pub footer_text: Option<String>,
  pub color_policy: String,
  pub color_palette_key: Option<String>,
  pub brand_color_primary: Option<String>,
  pub brand_color_accent: Option<String>,
  pub brand_color_rule: Option<String>,
  pub brand_color_text: Option<String>,
  pub brand_color_background: Option<String>,
  pub available_palettes: Vec<DocumentBrandColorPaletteOutput>,
}

/// Input for `document_branding_update`.
#[derive(Debug, Clone, Default)]
pub struct DocumentBrandingUpdateInput {
  /// `None` = unchanged, `Some(None)` = clear footer text, `Some(Some(val))` = update.
  pub footer_text: Option<Option<String>>,
  /// `"theme_palette"` or `"plain"` (mutually exclusive with custom colors).
  pub color_policy: Option<String>,
  pub palette_key: Option<String>,
  pub primary_color: Option<String>,
  pub accent_color: Option<String>,
  pub clear_colors: bool,
}

/// Output of `pdf_export_settings_get` and `pdf_export_settings_update`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfExportSettingsOutput {
  pub workspace_id: Uuid,
  pub default_template_id: Option<Uuid>,
  pub default_locale: Option<String>,
  pub default_paper_size: Option<String>,
  pub default_color_profile: Option<String>,
  pub default_image_quality: Option<String>,
  pub ligatures_enabled: bool,
}

/// Input for `pdf_export_settings_update`.
#[derive(Debug, Clone, Default)]
pub struct PdfExportSettingsUpdateInput {
  pub default_template_id: Option<Uuid>,
  pub paper_size: Option<String>,
  pub locale: Option<String>,
  pub color_profile: Option<String>,
  pub image_quality: Option<String>,
  pub ligatures_enabled: Option<bool>,
}

// ─── Audio Transcription (MCP-FC-23, Separate ToolService::Transcription) ────

/// One timed transcript segment returned by `transcription_status_get`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptionSegmentOutput {
  pub text: String,
  pub start_seconds: Option<f64>,
  pub end_seconds: Option<f64>,
  pub speaker: Option<String>,
}

/// Output of `transcription_submit` and `transcription_status_get`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptionJobOutput {
  pub job_id: Uuid,
  pub workspace_id: Uuid,
  pub blob_key: Option<String>,
  pub status: String,
  pub error_message: Option<String>,
  pub model: Option<String>,
  pub language: Option<String>,
  pub duration_seconds: Option<f64>,
  pub text: Option<String>,
  pub segments: Vec<TranscriptionSegmentOutput>,
  pub title: Option<String>,
  pub summary: Option<String>,
  pub actions: Option<String>,
  pub target_external_id: Option<String>,
  pub created_at: DateTime<Utc>,
  pub updated_at: DateTime<Utc>,
}

// ─── Application Service Ports ───────────────────────────────────────────────

/// Authoritative server capability port backing Phase 6 operational MCP tools
/// (XWS, Git Sync reads/trigger/conflict resolution, Inbox notifications,
/// workspace activity, document audit, user preferences, and
/// workspace/document branding & PDF export settings).
#[async_trait]
pub trait McpPhase6OpsServices: Send + Sync {
  // ── XWS ──────────────────────────────────────────────────────────────────
  async fn xws_preflight(&self, actor_id: Uuid, input: XwsPreflightInput) -> McpPhase6OpsResult<XwsPreflightOutput>;

  async fn xws_execute(&self, actor_id: Uuid, input: XwsExecuteInput) -> McpPhase6OpsResult<XwsOperationOutput>;

  async fn xws_status(&self, actor_id: Uuid, operation_id: Uuid) -> McpPhase6OpsResult<XwsOperationOutput>;

  async fn xws_undo(&self, actor_id: Uuid, input: XwsUndoInput) -> McpPhase6OpsResult<XwsUndoOutput>;

  // ── Git Sync ─────────────────────────────────────────────────────────────
  async fn git_sync_status(&self, actor_id: Uuid, workspace_id: Uuid) -> McpPhase6OpsResult<GitSyncStatusOutput>;

  async fn git_sync_runs_list(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    limit: i64,
  ) -> McpPhase6OpsResult<GitSyncRunsListOutput>;

  async fn git_sync_bindings_list(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    include_tombstoned_files: bool,
    limit: usize,
    offset: usize,
  ) -> McpPhase6OpsResult<GitSyncBindingsListOutput>;

  async fn git_sync_conflicts_list(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    include_resolved: bool,
    include_content: bool,
  ) -> McpPhase6OpsResult<GitSyncConflictsListOutput>;

  async fn git_sync_trigger(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    direction: Option<GitSyncDirectionInput>,
  ) -> McpPhase6OpsResult<GitSyncTriggerOutput>;

  async fn git_sync_conflict_authz_target(
    &self,
    workspace_id: Uuid,
    conflict_id: Uuid,
    conflict_kind: GitSyncConflictKindInput,
  ) -> McpPhase6OpsResult<GitSyncConflictAuthzTarget>;

  async fn git_sync_conflict_resolve(
    &self,
    actor_id: Uuid,
    input: GitSyncConflictResolveInput,
  ) -> McpPhase6OpsResult<GitSyncConflictResolveOutput>;

  // ── Inbox Notifications, Activity, Doc Audit & User Preferences ──────────
  async fn notification_list(
    &self,
    actor_id: Uuid,
    input: NotificationListInput,
  ) -> McpPhase6OpsResult<NotificationListOutput>;

  async fn notification_mark_read(
    &self,
    actor_id: Uuid,
    notification_id: Uuid,
  ) -> McpPhase6OpsResult<NotificationMarkReadOutput>;

  async fn notification_mark_all_read(&self, actor_id: Uuid) -> McpPhase6OpsResult<NotificationMarkAllReadOutput>;

  async fn workspace_recent_activity_list(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    limit: i64,
    offset: i64,
    include_last_accessed_members: bool,
    member_limit_per_doc: i64,
  ) -> McpPhase6OpsResult<WorkspaceRecentActivityOutput>;

  async fn doc_audit_list(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    doc_id: Uuid,
    external_id: &str,
    input: DocAuditListInput,
  ) -> McpPhase6OpsResult<DocAuditListOutput>;

  async fn user_preferences_get(&self, actor_id: Uuid) -> McpPhase6OpsResult<UserPreferencesOutput>;

  // ── Branding & PDF Export Settings ───────────────────────────────────────
  async fn workspace_branding_get(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
  ) -> McpPhase6OpsResult<WorkspaceBrandingOutput>;

  async fn workspace_theme_catalog_list(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
  ) -> McpPhase6OpsResult<WorkspaceThemeCatalogOutput>;

  async fn document_branding_get(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
  ) -> McpPhase6OpsResult<DocumentBrandingOutput>;

  async fn document_branding_update(
    &self,
    actor_id: Uuid,
    api_key_id: Uuid,
    workspace_id: Uuid,
    input: DocumentBrandingUpdateInput,
  ) -> McpPhase6OpsResult<DocumentBrandingOutput>;

  async fn pdf_export_settings_get(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
  ) -> McpPhase6OpsResult<PdfExportSettingsOutput>;

  async fn pdf_export_settings_update(
    &self,
    actor_id: Uuid,
    api_key_id: Uuid,
    workspace_id: Uuid,
    input: PdfExportSettingsUpdateInput,
  ) -> McpPhase6OpsResult<PdfExportSettingsOutput>;
}

/// Dedicated optional server capability port backing MCP audio transcription
/// tools (`transcription_submit`, `transcription_status_get`).
///
/// Kept strictly separate from [`McpPhase6OpsServices`] so the MCP registry
/// gates both tools behind `ToolService::Transcription` and hides them from
/// `tools/list` whenever speech-to-text is unconfigured or disabled.
#[async_trait]
pub trait McpTranscriptionServices: Send + Sync {
  async fn transcription_submit(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    blob_key: &str,
  ) -> McpPhase6OpsResult<TranscriptionJobOutput>;

  async fn transcription_status_get(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    job_id: Option<Uuid>,
    blob_key: Option<&str>,
  ) -> McpPhase6OpsResult<TranscriptionJobOutput>;
}
