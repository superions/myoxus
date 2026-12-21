// SPDX-License-Identifier: AGPL-3.0-or-later
//! Error types, row mappers, and enum parsers for [`SqlxGitSyncStore`].

use sqlx::Row;
use tracing::error;
use uuid::Uuid;

use myoxus_application::git_sync::{GitTokenRotationProviderKind, GitTokenRotationState, GitTokenRotationStoreError};
use myoxus_domain::git_sync::{
  AuthMethod, ConflictResolution, ConflictType, ErrorClass, GitSyncBinding, GitSyncConflict, GitSyncFileBaseline,
  GitSyncFileBinding, GitSyncFileConflict, GitSyncFileDiagnostic, GitSyncPartialItem, GitSyncPartialSession,
  GitSyncProfile, GitSyncRun, GitSyncRunSource, GitSyncSourceFormat, OfficeSyncMode, PartialItemKind,
  PartialItemStatus, PartialSessionStatus, RunStatus, StandaloneFileMode, SyncDirection, TriggerMode,
};
use myoxus_domain::scheduling::CronMisfirePolicy;

use super::super::ssh_host_keys::GitSyncSshHostKey;
use super::SqlxGitSyncStore;

// Profile timing projections retain their existing public names, not a second
// native cursor or a compatibility view over the removed columns.
pub(super) const PROFILE_SELECT: &str = "SELECT p.id,p.workspace_id,p.owner_id,p.repo_url,p.branch,p.root_path,p.manifest_path,p.scope_revision,p.force_full_projection,p.sync_direction,p.trigger_mode,p.polling_interval_secs,p.cron_expression,p.cron_timezone,p.cron_misfire_policy,cron.next_due_at AS cron_next_scheduled_at,cron.pending_due_at AS cron_pending_misfire_scheduled_for,p.auth_method,p.credential_id,p.enabled,p.max_mirror_storage_mb,p.office_sync_mode,p.standalone_file_mode,p.created_at,p.updated_at FROM git_sync_profiles p LEFT JOIN scheduling_schedules cron ON cron.id=p.id AND cron.target_json->>'kind'='git_cron'";

pub(super) const RUN_COLUMNS: &str = "id, profile_id, direction, trigger_source, scheduled_for, status, started_at, \
  finished_at, commit_before, commit_after, observed_remote_oid, reconciliation_required, reconciliation_reason, \
  docs_created, docs_updated, docs_deleted, conflicts_found, files_pulled, files_pushed, files_deleted, files_denied, \
  files_warned, folders_synced, file_diagnostics_json, error_message, error_class, job_id";

pub(super) const RUN_COLUMNS_R: &str = "r.id, r.profile_id, r.direction, r.trigger_source, r.scheduled_for, r.status, \
  r.started_at, r.finished_at, r.commit_before, r.commit_after, r.observed_remote_oid, r.reconciliation_required, \
  r.reconciliation_reason, r.docs_created, r.docs_updated, r.docs_deleted, r.conflicts_found, r.files_pulled, \
  r.files_pushed, r.files_deleted, r.files_denied, r.files_warned, r.folders_synced, r.file_diagnostics_json, \
  r.error_message, r.error_class, r.job_id";

// ─── Error Handling ──────────────────────────────────────────────────────────

/// Errors from Git Sync persistence operations.
#[derive(Debug, thiserror::Error)]
pub enum GitSyncStoreError {
  #[error("database error: {0}")]
  Database(#[from] sqlx::Error),

  #[error("not found")]
  NotFound,

  #[error("invalid enum value: {field} = {value}")]
  InvalidEnum { field: String, value: String },

  #[error(
    "unfinished run conflicts with requested admission: existing direction={existing_direction}, \
     trigger={existing_trigger}; requested direction={requested_direction}, trigger={requested_trigger}"
  )]
  UnfinishedRunConflict {
    existing_direction: SyncDirection,
    existing_trigger: GitSyncRunSource,
    requested_direction: SyncDirection,
    requested_trigger: GitSyncRunSource,
  },

  #[error("SSH host key conflict: {0}")]
  SshHostKeyConflict(String),

  #[error("invalid Git-Sync persistence plan: {0}")]
  Validation(String),

  #[error("Git-Sync post-push commit outcome is unknown for run {run_id}: {message}")]
  CommitOutcomeUnknown {
    run_id: Uuid,
    message: String,
    document_conflicts_created: usize,
    file_conflicts_created: usize,
  },
}

pub type GitSyncResult<T> = Result<T, GitSyncStoreError>;

/// Insertion counts describe this committed observation, not every open decision
/// seen by planning. They also survive an unknown COMMIT acknowledgement.
#[derive(Debug)]
pub struct GitSyncPostPushCommit {
  pub run: GitSyncRun,
  pub document_conflicts_created: usize,
  pub file_conflicts_created: usize,
}

#[derive(Debug, Clone)]
pub struct PendingGitSyncDispatch {
  pub run: GitSyncRun,
}

/// Persisted `document_blob_usage` coverage for a set of workspace documents.
#[derive(Debug, Clone, Default)]
pub struct WorkspaceMarkdownBlobUsage {
  /// Unqualified blob keys (stripping any `<workspace_id>/` prefix) referenced
  /// by clean (`dirty = false`) `document_blob_usage` rows.
  pub referenced_blob_keys: std::collections::HashSet<String>,
  /// Document IDs whose `document_blob_usage` row is missing or `dirty = true`,
  /// requiring a bounded live snapshot read to collect authoritative asset refs.
  pub unindexed_doc_ids: Vec<Uuid>,
}

#[derive(Debug, Clone)]
pub struct GitSyncCronAdmission {
  pub profile_id: Uuid,
  pub run: Option<GitSyncRun>,
  pub skipped_occurrences: usize,
  pub pending_misfire_scheduled_for: Option<chrono::DateTime<chrono::Utc>>,
  pub policy_denial: Option<String>,
}

/// Persistence projection used to materialize the current document set for a
/// Git-Sync run. Payload loading remains owned by `DocService`.
#[derive(Debug, Clone)]
pub struct GitSyncDocumentProjection {
  pub id: Uuid,
  pub title: String,
  pub external_id: Option<String>,
  pub effective_updated_at: chrono::DateTime<chrono::Utc>,
}

/// Durable blob-promotion saga ledger row across the Git/object-storage/SQL
/// boundary.
///
/// Sync-run promotions populate `run_id` and `run_status`; conflict-resolution
/// promotions leave both `None` (`run_id IS NULL`) while holding the GC fence
/// until the atomic conflict commit marks `db_committed = true` or recovery
/// reclaims aged uncommitted rows.
#[derive(Debug, Clone)]
pub struct GitSyncBlobPromotion {
  pub id: Uuid,
  pub run_id: Option<Uuid>,
  pub profile_id: Uuid,
  pub workspace_id: Uuid,
  pub stage_key: String,
  pub final_key: String,
  pub newly_promoted: Option<bool>,
  pub db_committed: bool,
  pub run_status: Option<RunStatus>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GitSyncProfileCleanupState {
  pub exists: bool,
  pub has_unfinished_run: bool,
}

// ─── Enum Parsing ────────────────────────────────────────────────────────────

pub(super) fn parse_sync_direction(s: &str) -> Result<SyncDirection, GitSyncStoreError> {
  match s {
    "Bidirectional" => Ok(SyncDirection::Bidirectional),
    "MyoxusToGit" => Ok(SyncDirection::MyoxusToGit),
    "GitToMyoxus" => Ok(SyncDirection::GitToMyoxus),
    _ => Err(GitSyncStoreError::InvalidEnum {
      field: "sync_direction".into(),
      value: s.into(),
    }),
  }
}

pub(super) fn parse_trigger_mode(s: &str) -> Result<TriggerMode, GitSyncStoreError> {
  match s {
    "Manual" => Ok(TriggerMode::Manual),
    "Polling" => Ok(TriggerMode::Polling),
    "Webhook" => Ok(TriggerMode::Webhook),
    "Cron" => Ok(TriggerMode::Cron),
    "HistoryCapture" => Ok(TriggerMode::HistoryCapture),
    _ => Err(GitSyncStoreError::InvalidEnum {
      field: "trigger_mode".into(),
      value: s.into(),
    }),
  }
}

pub(super) fn parse_run_source(s: &str) -> Result<GitSyncRunSource, GitSyncStoreError> {
  match s {
    "Manual" => Ok(GitSyncRunSource::Manual),
    "Polling" => Ok(GitSyncRunSource::Polling),
    "Webhook" => Ok(GitSyncRunSource::Webhook),
    "Cron" => Ok(GitSyncRunSource::Cron),
    "HistoryCapture" => Ok(GitSyncRunSource::HistoryCapture),
    _ => Err(GitSyncStoreError::InvalidEnum {
      field: "trigger_source".into(),
      value: s.into(),
    }),
  }
}

pub(super) fn parse_cron_misfire_policy(s: &str) -> Result<CronMisfirePolicy, GitSyncStoreError> {
  match s {
    "Skip" => Ok(CronMisfirePolicy::Skip),
    "RunOnce" => Ok(CronMisfirePolicy::RunOnce),
    _ => Err(GitSyncStoreError::InvalidEnum {
      field: "cron_misfire_policy".into(),
      value: s.into(),
    }),
  }
}

pub(super) fn parse_token_rotation_provider(
  value: &str,
) -> Result<GitTokenRotationProviderKind, GitTokenRotationStoreError> {
  match value {
    "GitLab" => Ok(GitTokenRotationProviderKind::GitLab),
    _ => Err(GitTokenRotationStoreError::Storage(
      "invalid persisted token rotation provider".into(),
    )),
  }
}

pub(super) fn parse_token_rotation_state(value: &str) -> Result<GitTokenRotationState, GitTokenRotationStoreError> {
  match value {
    "Configured" => Ok(GitTokenRotationState::Configured),
    "Rotating" => Ok(GitTokenRotationState::Rotating),
    "Completed" => Ok(GitTokenRotationState::Completed),
    "Failed" => Ok(GitTokenRotationState::Failed),
    "ManualIntervention" => Ok(GitTokenRotationState::ManualIntervention),
    _ => Err(GitTokenRotationStoreError::Storage(
      "invalid persisted token rotation state".into(),
    )),
  }
}

pub(super) fn is_https_repository(value: &str) -> bool {
  reqwest::Url::parse(value).is_ok_and(|url| url.scheme() == "https")
}

pub(super) fn parse_auth_method(s: &str) -> Result<AuthMethod, GitSyncStoreError> {
  match s {
    "HttpsToken" => Ok(AuthMethod::HttpsToken),
    "HttpsPassword" => Ok(AuthMethod::HttpsPassword),
    "SshKey" => Ok(AuthMethod::SshKey),
    _ => Err(GitSyncStoreError::InvalidEnum {
      field: "auth_method".into(),
      value: s.into(),
    }),
  }
}

pub(super) fn parse_run_status(s: &str) -> Result<RunStatus, GitSyncStoreError> {
  match s {
    "Pending" => Ok(RunStatus::Pending),
    "Running" => Ok(RunStatus::Running),
    "Completed" => Ok(RunStatus::Completed),
    "Failed" => Ok(RunStatus::Failed),
    "Cancelled" => Ok(RunStatus::Cancelled),
    _ => Err(GitSyncStoreError::InvalidEnum {
      field: "status".into(),
      value: s.into(),
    }),
  }
}

pub(super) fn parse_error_class(s: &str) -> Result<ErrorClass, GitSyncStoreError> {
  match s {
    "GitAuth" => Ok(ErrorClass::GitAuth),
    "GitNetwork" => Ok(ErrorClass::GitNetwork),
    "GitConflict" => Ok(ErrorClass::GitConflict),
    "ImportError" => Ok(ErrorClass::ImportError),
    "ExportError" => Ok(ErrorClass::ExportError),
    "InternalError" => Ok(ErrorClass::InternalError),
    _ => Err(GitSyncStoreError::InvalidEnum {
      field: "error_class".into(),
      value: s.into(),
    }),
  }
}

pub(super) fn parse_conflict_type(s: &str) -> Result<ConflictType, GitSyncStoreError> {
  match s {
    "BothModified" => Ok(ConflictType::BothModified),
    "DeleteVsModify" => Ok(ConflictType::DeleteVsModify),
    "ModifyVsDelete" => Ok(ConflictType::ModifyVsDelete),
    "RenameVsRename" => Ok(ConflictType::RenameVsRename),
    "RenameVsModify" => Ok(ConflictType::RenameVsModify),
    _ => Err(GitSyncStoreError::InvalidEnum {
      field: "conflict_type".into(),
      value: s.into(),
    }),
  }
}

pub(super) fn parse_conflict_resolution(s: &str) -> Result<ConflictResolution, GitSyncStoreError> {
  match s {
    "Open" => Ok(ConflictResolution::Open),
    "MyoxusWins" => Ok(ConflictResolution::MyoxusWins),
    "GitWins" => Ok(ConflictResolution::GitWins),
    "ManualMerge" => Ok(ConflictResolution::ManualMerge),
    "Dismissed" => Ok(ConflictResolution::Dismissed),
    _ => Err(GitSyncStoreError::InvalidEnum {
      field: "resolution".into(),
      value: s.into(),
    }),
  }
}

pub(super) fn parse_office_sync_mode(s: &str) -> Result<OfficeSyncMode, GitSyncStoreError> {
  OfficeSyncMode::from_storage(s).ok_or_else(|| GitSyncStoreError::InvalidEnum {
    field: "office_sync_mode".into(),
    value: s.into(),
  })
}

pub(super) fn parse_standalone_file_mode(s: &str) -> Result<StandaloneFileMode, GitSyncStoreError> {
  StandaloneFileMode::from_storage(s).ok_or_else(|| GitSyncStoreError::InvalidEnum {
    field: "standalone_file_mode".into(),
    value: s.into(),
  })
}

pub(super) fn parse_source_format(s: &str) -> Result<GitSyncSourceFormat, GitSyncStoreError> {
  GitSyncSourceFormat::from_storage(s).ok_or_else(|| GitSyncStoreError::InvalidEnum {
    field: "source_format".into(),
    value: s.into(),
  })
}

pub(super) fn parse_partial_session_status(s: &str) -> Result<PartialSessionStatus, GitSyncStoreError> {
  match s {
    "Open" => Ok(PartialSessionStatus::Open),
    "Completed" => Ok(PartialSessionStatus::Completed),
    "CompletedWithFailures" => Ok(PartialSessionStatus::CompletedWithFailures),
    "Cancelled" => Ok(PartialSessionStatus::Cancelled),
    _ => Err(GitSyncStoreError::InvalidEnum {
      field: "partial_session_status".into(),
      value: s.into(),
    }),
  }
}

pub(super) fn parse_partial_item_kind(s: &str) -> Result<PartialItemKind, GitSyncStoreError> {
  match s {
    "Doc" => Ok(PartialItemKind::Doc),
    "GitMarkdown" => Ok(PartialItemKind::GitMarkdown),
    _ => Err(GitSyncStoreError::InvalidEnum {
      field: "partial_item_kind".into(),
      value: s.into(),
    }),
  }
}

pub(super) fn parse_partial_item_status(s: &str) -> Result<PartialItemStatus, GitSyncStoreError> {
  match s {
    "Pending" => Ok(PartialItemStatus::Pending),
    "Running" => Ok(PartialItemStatus::Running),
    "Completed" => Ok(PartialItemStatus::Completed),
    "Failed" => Ok(PartialItemStatus::Failed),
    "Conflicted" => Ok(PartialItemStatus::Conflicted),
    _ => Err(GitSyncStoreError::InvalidEnum {
      field: "partial_item_status".into(),
      value: s.into(),
    }),
  }
}

impl SqlxGitSyncStore {
  pub(super) fn map_db_err(err: sqlx::Error) -> GitSyncStoreError {
    if crate::auth::is_terminal_account_error(&err) {
      return GitSyncStoreError::NotFound;
    }
    error!(error = %err, "database error in git sync store");
    GitSyncStoreError::Database(err)
  }

  // ── Row Mappers ──────────────────────────────────────────────────────

  pub(super) fn map_profile_row(row: sqlx::postgres::PgRow) -> GitSyncResult<GitSyncProfile> {
    Ok(GitSyncProfile {
      id: row.get("id"),
      workspace_id: row.get("workspace_id"),
      owner_id: row.get("owner_id"),
      repo_url: row.get("repo_url"),
      branch: row.get("branch"),
      root_path: row.get("root_path"),
      manifest_path: row.get("manifest_path"),
      scope_revision: row.get("scope_revision"),
      force_full_projection: row.get("force_full_projection"),
      sync_direction: parse_sync_direction(&row.get::<String, _>("sync_direction"))?,
      trigger_mode: parse_trigger_mode(&row.get::<String, _>("trigger_mode"))?,
      polling_interval_secs: row.get("polling_interval_secs"),
      cron_expression: row.get("cron_expression"),
      cron_timezone: row.get("cron_timezone"),
      cron_misfire_policy: row
        .get::<Option<String>, _>("cron_misfire_policy")
        .as_deref()
        .map(parse_cron_misfire_policy)
        .transpose()?,
      cron_next_scheduled_at: row.get("cron_next_scheduled_at"),
      cron_pending_misfire_scheduled_for: row.get("cron_pending_misfire_scheduled_for"),
      auth_method: parse_auth_method(&row.get::<String, _>("auth_method"))?,
      credential_id: row.get("credential_id"),
      enabled: row.get("enabled"),
      max_mirror_storage_mb: row.get("max_mirror_storage_mb"),
      office_sync_mode: row
        .get::<Option<String>, _>("office_sync_mode")
        .as_deref()
        .map(parse_office_sync_mode)
        .transpose()?,
      standalone_file_mode: row
        .get::<Option<String>, _>("standalone_file_mode")
        .as_deref()
        .map(parse_standalone_file_mode)
        .transpose()?,
      created_at: row.get("created_at"),
      updated_at: row.get("updated_at"),
    })
  }

  pub(crate) async fn profile_in(conn: &mut sqlx::PgConnection, id: Uuid) -> GitSyncResult<GitSyncProfile> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!("{PROFILE_SELECT} WHERE p.id=$1")))
      .bind(id)
      .fetch_optional(conn)
      .await
      .map_err(Self::map_db_err)?
      .ok_or(GitSyncStoreError::NotFound)?;
    Self::map_profile_row(row)
  }

  pub(super) async fn locked_profile_in(conn: &mut sqlx::PgConnection, id: Uuid) -> GitSyncResult<GitSyncProfile> {
    sqlx::query_scalar::<_, Uuid>("SELECT id FROM git_sync_profiles WHERE id=$1 FOR UPDATE")
      .bind(id)
      .fetch_optional(&mut *conn)
      .await
      .map_err(Self::map_db_err)?
      .ok_or(GitSyncStoreError::NotFound)?;
    // A second statement reads the cursor after waiting for the profile lock.
    // An earlier joined snapshot could precede a concurrent admitted Git slot.
    Self::profile_in(conn, id).await
  }

  pub(crate) async fn write_schedules_in(
    conn: &mut sqlx::PgConnection,
    previous: Option<&GitSyncProfile>,
    updated: &GitSyncProfile,
  ) -> GitSyncResult<()> {
    crate::scheduling::git_cron::replace_in(conn, previous, updated)
      .await
      .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;
    crate::scheduling::git_polling::replace_in(conn, previous, updated)
      .await
      .map_err(|error| GitSyncStoreError::Validation(error.to_string()))
  }

  pub(super) fn map_binding_row(row: sqlx::postgres::PgRow) -> GitSyncResult<GitSyncBinding> {
    let source_format: String = row.get("source_format");
    Ok(GitSyncBinding {
      id: row.get("id"),
      profile_id: row.get("profile_id"),
      workspace_id: row.get("workspace_id"),
      doc_id: row.get("doc_id"),
      sync_id: row.get("sync_id"),
      repo_path: row.get("repo_path"),
      last_commit_oid: row.get("last_commit_oid"),
      content_hash: row.get("content_hash"),
      structure_hash: row.get("structure_hash"),
      baseline_repo_path: row.get("baseline_repo_path"),
      baseline_myoxus_path: row.get("baseline_myoxus_path"),
      source_format: parse_source_format(&source_format)?,
      source_blob_key: row.get("source_blob_key"),
      tombstone: row.get("tombstone"),
      created_at: row.get("created_at"),
      updated_at: row.get("updated_at"),
    })
  }

  pub(super) fn map_run_row(row: sqlx::postgres::PgRow) -> GitSyncResult<GitSyncRun> {
    let error_class_str: Option<String> = row.get("error_class");
    let error_class = error_class_str.as_deref().map(parse_error_class).transpose()?;
    let diagnostics_json: serde_json::Value = row.get("file_diagnostics_json");
    let file_diagnostics: Vec<GitSyncFileDiagnostic> = serde_json::from_value(diagnostics_json)
      .map_err(|error| GitSyncStoreError::Validation(format!("invalid file_diagnostics_json: {error}")))?;

    Ok(GitSyncRun {
      id: row.get("id"),
      profile_id: row.get("profile_id"),
      direction: parse_sync_direction(&row.get::<String, _>("direction"))?,
      trigger_source: parse_run_source(&row.get::<String, _>("trigger_source"))?,
      scheduled_for: row.get("scheduled_for"),
      status: parse_run_status(&row.get::<String, _>("status"))?,
      started_at: row.get("started_at"),
      finished_at: row.get("finished_at"),
      commit_before: row.get("commit_before"),
      commit_after: row.get("commit_after"),
      observed_remote_oid: row.get("observed_remote_oid"),
      reconciliation_required: row.get("reconciliation_required"),
      reconciliation_reason: row.get("reconciliation_reason"),
      docs_created: row.get("docs_created"),
      docs_updated: row.get("docs_updated"),
      docs_deleted: row.get("docs_deleted"),
      conflicts_found: row.get("conflicts_found"),
      files_pulled: row.get("files_pulled"),
      files_pushed: row.get("files_pushed"),
      files_deleted: row.get("files_deleted"),
      files_denied: row.get("files_denied"),
      files_warned: row.get("files_warned"),
      folders_synced: row.get("folders_synced"),
      file_diagnostics,
      error_message: row.get("error_message"),
      error_class,
      job_id: row.get("job_id"),
    })
  }

  pub(super) fn map_conflict_row(row: sqlx::postgres::PgRow) -> GitSyncResult<GitSyncConflict> {
    let source_format_str: Option<String> = row.try_get("source_format").map_err(Self::map_db_err)?;
    let source_format = match source_format_str.as_deref() {
      Some(value) => parse_source_format(value)?,
      None => GitSyncSourceFormat::Markdown,
    };
    Ok(GitSyncConflict {
      id: row.get("id"),
      profile_id: row.get("profile_id"),
      binding_id: row.get("binding_id"),
      doc_id: row.get("doc_id"),
      repo_path: row.get("repo_path"),
      conflict_type: parse_conflict_type(&row.get::<String, _>("conflict_type"))?,
      resolution: parse_conflict_resolution(&row.get::<String, _>("resolution"))?,
      base_content: row.get("base_content"),
      myoxus_content: row.get("myoxus_content"),
      git_content: row.get("git_content"),
      myoxus_repo_path: row.get("myoxus_repo_path"),
      git_repo_path: row.get("git_repo_path"),
      baseline_repo_path: row.get("baseline_repo_path"),
      myoxus_hash: row.get("myoxus_hash"),
      git_hash: row.get("git_hash"),
      source_format,
      created_at: row.get("created_at"),
      resolved_at: row.get("resolved_at"),
      resolved_by: row.get("resolved_by"),
    })
  }

  pub(super) fn map_ssh_host_key_row(row: sqlx::postgres::PgRow) -> GitSyncSshHostKey {
    GitSyncSshHostKey {
      host: row.get("host"),
      port: row.get("port"),
      key_type: row.get("key_type"),
      fingerprint_sha256: row.get("fingerprint_sha256"),
      first_seen_at: row.get("first_seen_at"),
      last_seen_at: row.get("last_seen_at"),
      source: row.get("source"),
      created_by: row.get("created_by"),
      enabled: row.get("enabled"),
    }
  }

  pub(super) fn map_file_binding_row(row: sqlx::postgres::PgRow) -> GitSyncResult<GitSyncFileBinding> {
    Ok(GitSyncFileBinding {
      id: row.get("id"),
      profile_id: row.get("profile_id"),
      workspace_id: row.get("workspace_id"),
      blob_key: row.get("blob_key"),
      repo_path: row.get("repo_path"),
      content_hash: row.get("content_hash"),
      mime_type: row.get("mime_type"),
      file_size: row.get("file_size"),
      tombstoned: row.get("tombstoned"),
      created_at: row.get("created_at"),
      updated_at: row.get("updated_at"),
    })
  }

  pub(super) fn map_file_conflict_row(row: sqlx::postgres::PgRow) -> GitSyncResult<GitSyncFileConflict> {
    Ok(GitSyncFileConflict {
      id: row.get("id"),
      profile_id: row.get("profile_id"),
      run_id: row.get("run_id"),
      binding_id: row.get("binding_id"),
      blob_key: row.get("blob_key"),
      repo_path: row.get("repo_path"),
      conflict_type: parse_conflict_type(&row.get::<String, _>("conflict_type"))?,
      resolution: parse_conflict_resolution(&row.get::<String, _>("resolution"))?,
      git_hash: row.get("git_hash"),
      myoxus_hash: row.get("myoxus_hash"),
      baseline_hash: row.get("baseline_hash"),
      created_at: row.get("created_at"),
      resolved_at: row.get("resolved_at"),
      resolved_by: row.get("resolved_by"),
    })
  }

  pub(super) fn map_file_baseline_row(row: sqlx::postgres::PgRow) -> GitSyncResult<GitSyncFileBaseline> {
    Ok(GitSyncFileBaseline {
      id: row.get("id"),
      profile_id: row.get("profile_id"),
      blob_key: row.get("blob_key"),
      repo_path: row.get("repo_path"),
      content_hash: row.get("content_hash"),
      commit_oid: row.get("commit_oid"),
      synced_at: row.get("synced_at"),
    })
  }

  pub(super) fn map_partial_session_row(row: sqlx::postgres::PgRow) -> GitSyncResult<GitSyncPartialSession> {
    Ok(GitSyncPartialSession {
      id: row.get("id"),
      profile_id: row.get("profile_id"),
      direction: parse_sync_direction(&row.get::<String, _>("direction"))?,
      source_workspace_watermark: row.get("source_workspace_watermark"),
      source_git_commit_oid: row.get("source_git_commit_oid"),
      status: parse_partial_session_status(&row.get::<String, _>("status"))?,
      total_items: row.get("total_items"),
      processed_items: row.get("processed_items"),
      failed_items: row.get("failed_items"),
      created_run_id: row.get("created_run_id"),
      last_run_id: row.get("last_run_id"),
      created_at: row.get("created_at"),
      updated_at: row.get("updated_at"),
      completed_at: row.get("completed_at"),
    })
  }

  pub(super) fn map_partial_item_row(row: sqlx::postgres::PgRow) -> GitSyncResult<GitSyncPartialItem> {
    let error_class_str: Option<String> = row.get("error_class");
    Ok(GitSyncPartialItem {
      id: row.get("id"),
      session_id: row.get("session_id"),
      profile_id: row.get("profile_id"),
      item_kind: parse_partial_item_kind(&row.get::<String, _>("item_kind"))?,
      item_key: row.get("item_key"),
      doc_id: row.get("doc_id"),
      repo_path: row.get("repo_path"),
      sort_key: row.get("sort_key"),
      status: parse_partial_item_status(&row.get::<String, _>("status"))?,
      attempts: row.get("attempts"),
      last_run_id: row.get("last_run_id"),
      error_class: error_class_str.as_deref().map(parse_error_class).transpose()?,
      error_message: row.get("error_message"),
      created_at: row.get("created_at"),
      updated_at: row.get("updated_at"),
    })
  }
}

// ─── Tests ───────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn parse_all_sync_directions() {
    assert_eq!(
      parse_sync_direction("Bidirectional").unwrap(),
      SyncDirection::Bidirectional
    );
    assert_eq!(parse_sync_direction("MyoxusToGit").unwrap(), SyncDirection::MyoxusToGit);
    assert_eq!(parse_sync_direction("GitToMyoxus").unwrap(), SyncDirection::GitToMyoxus);
    assert!(parse_sync_direction("Invalid").is_err());
  }

  #[test]
  fn parse_all_trigger_modes() {
    assert_eq!(parse_trigger_mode("Manual").unwrap(), TriggerMode::Manual);
    assert_eq!(parse_trigger_mode("Polling").unwrap(), TriggerMode::Polling);
    assert_eq!(parse_trigger_mode("Webhook").unwrap(), TriggerMode::Webhook);
    assert!(parse_trigger_mode("Invalid").is_err());
  }

  #[test]
  fn parse_all_auth_methods() {
    assert_eq!(parse_auth_method("HttpsToken").unwrap(), AuthMethod::HttpsToken);
    assert_eq!(parse_auth_method("HttpsPassword").unwrap(), AuthMethod::HttpsPassword);
    assert_eq!(parse_auth_method("SshKey").unwrap(), AuthMethod::SshKey);
    assert!(parse_auth_method("Invalid").is_err());
  }

  #[test]
  fn parse_all_run_statuses() {
    assert_eq!(parse_run_status("Pending").unwrap(), RunStatus::Pending);
    assert_eq!(parse_run_status("Running").unwrap(), RunStatus::Running);
    assert_eq!(parse_run_status("Completed").unwrap(), RunStatus::Completed);
    assert_eq!(parse_run_status("Failed").unwrap(), RunStatus::Failed);
    assert_eq!(parse_run_status("Cancelled").unwrap(), RunStatus::Cancelled);
    assert!(parse_run_status("Invalid").is_err());
  }

  #[test]
  fn parse_partial_session_statuses() {
    assert_eq!(
      parse_partial_session_status("Open").unwrap(),
      PartialSessionStatus::Open
    );
    assert_eq!(
      parse_partial_session_status("Completed").unwrap(),
      PartialSessionStatus::Completed
    );
    assert_eq!(
      parse_partial_session_status("CompletedWithFailures").unwrap(),
      PartialSessionStatus::CompletedWithFailures
    );
    assert_eq!(
      parse_partial_session_status("Cancelled").unwrap(),
      PartialSessionStatus::Cancelled
    );
    assert!(parse_partial_session_status("Done").is_err());
  }

  #[test]
  fn parse_partial_item_enums() {
    assert_eq!(parse_partial_item_kind("Doc").unwrap(), PartialItemKind::Doc);
    assert_eq!(
      parse_partial_item_kind("GitMarkdown").unwrap(),
      PartialItemKind::GitMarkdown
    );
    assert!(parse_partial_item_kind("File").is_err());

    assert_eq!(
      parse_partial_item_status("Pending").unwrap(),
      PartialItemStatus::Pending
    );
    assert_eq!(
      parse_partial_item_status("Running").unwrap(),
      PartialItemStatus::Running
    );
    assert_eq!(
      parse_partial_item_status("Completed").unwrap(),
      PartialItemStatus::Completed
    );
    assert_eq!(parse_partial_item_status("Failed").unwrap(), PartialItemStatus::Failed);
    assert_eq!(
      parse_partial_item_status("Conflicted").unwrap(),
      PartialItemStatus::Conflicted
    );
    assert!(parse_partial_item_status("Skipped").is_err());
  }

  #[test]
  fn parse_all_error_classes() {
    assert_eq!(parse_error_class("GitAuth").unwrap(), ErrorClass::GitAuth);
    assert_eq!(parse_error_class("GitNetwork").unwrap(), ErrorClass::GitNetwork);
    assert_eq!(parse_error_class("GitConflict").unwrap(), ErrorClass::GitConflict);
    assert_eq!(parse_error_class("ImportError").unwrap(), ErrorClass::ImportError);
    assert_eq!(parse_error_class("ExportError").unwrap(), ErrorClass::ExportError);
    assert_eq!(parse_error_class("InternalError").unwrap(), ErrorClass::InternalError);
    assert!(parse_error_class("Invalid").is_err());
  }

  #[test]
  fn parse_all_conflict_types() {
    assert_eq!(parse_conflict_type("BothModified").unwrap(), ConflictType::BothModified);
    assert_eq!(
      parse_conflict_type("DeleteVsModify").unwrap(),
      ConflictType::DeleteVsModify
    );
    assert_eq!(
      parse_conflict_type("ModifyVsDelete").unwrap(),
      ConflictType::ModifyVsDelete
    );
    assert_eq!(
      parse_conflict_type("RenameVsRename").unwrap(),
      ConflictType::RenameVsRename
    );
    assert_eq!(
      parse_conflict_type("RenameVsModify").unwrap(),
      ConflictType::RenameVsModify
    );
    assert!(parse_conflict_type("Invalid").is_err());
  }

  #[test]
  fn parse_all_conflict_resolutions() {
    assert_eq!(parse_conflict_resolution("Open").unwrap(), ConflictResolution::Open);
    assert_eq!(
      parse_conflict_resolution("MyoxusWins").unwrap(),
      ConflictResolution::MyoxusWins
    );
    assert_eq!(
      parse_conflict_resolution("GitWins").unwrap(),
      ConflictResolution::GitWins
    );
    assert_eq!(
      parse_conflict_resolution("ManualMerge").unwrap(),
      ConflictResolution::ManualMerge
    );
    assert_eq!(
      parse_conflict_resolution("Dismissed").unwrap(),
      ConflictResolution::Dismissed
    );
    assert!(parse_conflict_resolution("Invalid").is_err());
  }

  #[test]
  fn store_error_display() {
    let err = GitSyncStoreError::NotFound;
    assert_eq!(err.to_string(), "not found");

    let err = GitSyncStoreError::InvalidEnum {
      field: "status".into(),
      value: "Bad".into(),
    };
    assert_eq!(err.to_string(), "invalid enum value: status = Bad");
  }
}
