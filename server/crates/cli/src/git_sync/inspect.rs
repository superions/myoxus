// SPDX-License-Identifier: AGPL-3.0-or-later
//! Read-only Git-Sync inspection, status/conflict reporting, and manual trigger commands.

use std::time::Duration;

use anyhow::Context;
use myoxus_domain::git_sync::{GitSyncRun, RunStatus};
use myoxus_infrastructure::git_sync::{GitSyncStoreError, SqlxGitSyncStore};
use serde::Serialize;
use sqlx::PgPool;
use tabled::Tabled;
use uuid::Uuid;

use crate::output::{print_json, print_output, print_table};
use crate::services::Services;

use super::args::{ConflictsArgs, ProfilesArgs, StatusArgs, TriggerArgs};
use super::parse_direction;

// ---------------------------------------------------------------------------
// Row types
// ---------------------------------------------------------------------------

/// Row shown by `git-sync profiles`.
#[derive(Tabled, Serialize)]
pub struct ProfileRow {
  /// Profile UUID.
  pub id: String,
  /// Workspace UUID.
  pub workspace_id: String,
  /// Remote repository URL.
  pub remote_url: String,
  /// Branch name.
  pub branch: String,
  /// Whether the profile is enabled.
  pub enabled: String,
  /// Trigger mode (Webhook / Polling / Cron / Manual).
  pub trigger_mode: String,
  /// Profile creation time.
  pub created_at: String,
  /// Last sync run status (or "-" if none).
  pub last_run_status: String,
}

/// Row shown by `git-sync status`.
#[derive(Serialize)]
pub struct RunRow {
  /// Run UUID.
  pub id: String,
  /// Sync direction.
  pub direction: String,
  /// Persisted source that admitted this run.
  pub trigger_source: String,
  pub scheduled_for: Option<String>,
  /// Run status.
  pub status: String,
  /// Run start time.
  pub started_at: String,
  /// Run finish time, or null if the run is not terminal.
  pub finished_at: Option<String>,
  /// Number of docs created.
  pub docs_created: i64,
  /// Number of docs updated.
  pub docs_updated: i64,
  /// Number of docs deleted.
  pub docs_deleted: i64,
  /// Number of conflicts found.
  pub conflicts_found: i64,
  /// Open document conflicts visible through the final server status surface.
  pub open_doc_conflicts: i64,
  /// Open file conflicts visible through the final server status surface.
  pub open_file_conflicts: i64,
  /// Active document bindings for this profile.
  pub total_doc_bindings: i64,
  /// Active file bindings for this profile.
  pub total_file_bindings: i64,
  /// Latest partial-sync session ID, or "-" when no partial session exists.
  pub partial_session_id: String,
  /// Latest partial-sync session status, or "-" when no partial session exists.
  pub partial_status: String,
  /// Whether the latest partial session still has pending work.
  pub partial_has_more: bool,
  /// Total items in the latest partial session.
  pub partial_total_items: i64,
  /// Finished items in the latest partial session.
  pub partial_processed_items: i64,
  /// Failed items in the latest partial session.
  pub partial_failed_items: i64,
  /// Scrubbed error message if the run failed.
  pub error: Option<String>,
  pub error_class: Option<String>,
  pub commit_before: Option<String>,
  pub commit_after: Option<String>,
  pub observed_remote_oid: Option<String>,
  pub reconciliation_required: bool,
  pub reconciliation_reason: Option<String>,
  pub job_id: Option<String>,
}

/// Human-readable status projection. JSON uses [`RunRow`] directly so absent
/// operational evidence remains `null` instead of becoming an ambiguous dash.
#[derive(Tabled)]
struct RunTableRow {
  id: String,
  direction: String,
  trigger_source: String,
  scheduled_for: String,
  status: String,
  started_at: String,
  finished_at: String,
  #[tabled(rename = "materialized_created")]
  docs_created: i64,
  #[tabled(rename = "materialized_updated")]
  docs_updated: i64,
  #[tabled(rename = "materialized_deleted")]
  docs_deleted: i64,
  conflicts_found: i64,
  open_doc_conflicts: i64,
  open_file_conflicts: i64,
  total_doc_bindings: i64,
  total_file_bindings: i64,
  partial_session_id: String,
  partial_status: String,
  partial_has_more: bool,
  partial_total_items: i64,
  partial_processed_items: i64,
  partial_failed_items: i64,
  error: String,
  error_class: String,
  commit_before: String,
  commit_after: String,
  observed_remote_oid: String,
  reconciliation_required: bool,
  reconciliation_reason: String,
  job_id: String,
}

/// Row shown by `git-sync conflicts`.
#[derive(Tabled, Serialize)]
pub struct ConflictRow {
  /// Conflict object kind: document or file.
  pub object_kind: String,
  /// Conflict UUID.
  pub id: String,
  /// Repository path of the conflicting file.
  pub repo_path: String,
  /// Document ID, or "-" for file conflicts.
  pub doc_id: String,
  /// File binding ID when the conflict is tied to a blob binding.
  pub binding_id: String,
  /// Blob key when the conflict is tied to a Myoxus blob.
  pub blob_key: String,
  /// Run ID for file conflicts; document conflicts historically do not store it.
  pub run_id: String,
  /// Conflict type (Content / Delete / Binary etc.).
  pub conflict_type: String,
  /// Resolution status.
  pub resolution: String,
  /// When the conflict was created.
  pub created_at: String,
  /// When the conflict was resolved (empty if open).
  pub resolved_at: String,
}

/// Row shown after `git-sync trigger`.
#[derive(Tabled, Serialize)]
pub struct TriggerRow {
  /// Newly created run UUID.
  pub run_id: String,
  /// Profile UUID.
  pub profile_id: String,
  /// Sync direction.
  pub direction: String,
  /// Status of the queued run.
  pub status: String,
  /// Persisted Redis queue job identifier.
  pub job_id: String,
  /// Human-readable note about next steps.
  pub note: String,
}

#[derive(Tabled, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenRotationRow {
  pub profile_id: String,
  pub provider: String,
  pub enabled: bool,
  pub state: String,
  pub renew_before_days: u16,
  pub requested_lifetime_days: u16,
  pub current_credential_expires_at: String,
  pub latest_attempt_id: String,
  pub last_attempt_at: String,
  pub last_success_at: String,
  pub diagnosis: String,
}

#[derive(Tabled, Serialize)]
pub struct LifecycleProfileRow {
  pub id: String,
  pub workspace_id: String,
  pub repo_url: String,
  pub branch: String,
  pub root_path: String,
  pub direction: String,
  pub trigger: String,
  pub enabled: bool,
  pub office_sync_mode: String,
  pub standalone_file_mode: String,
  pub cron_expression: String,
  pub cron_timezone: String,
  pub cron_misfire_policy: String,
  pub next_scheduled_at: String,
  pub pending_misfire_scheduled_for: String,
}

#[derive(Tabled, Serialize)]
pub struct ScheduleOccurrenceRow {
  pub scheduled_at_utc: String,
  pub local_date_time: String,
  pub utc_offset_seconds: i32,
}

#[derive(Tabled, Serialize)]
pub struct ScheduleStatusRow {
  pub profile_id: String,
  pub cron_expression: String,
  pub cron_timezone: String,
  pub misfire_policy: String,
  pub next_scheduled_at: String,
  pub pending_misfire_scheduled_for: String,
  pub preview_utc: String,
}

#[derive(Tabled, Serialize)]
pub struct ConnectionRow {
  pub class: String,
  pub repository: String,
  pub branch: String,
  pub remote_oid: String,
}

#[derive(Tabled, Serialize)]
pub struct DeleteImpactRow {
  pub profile_id: String,
  pub applied: bool,
  pub runs: i64,
  pub document_bindings: i64,
  pub file_bindings: i64,
  pub open_conflicts: i64,
  pub credentials: i64,
}

#[derive(Tabled, Serialize)]
pub struct ReconcileRow {
  pub profile_id: String,
  pub remote_oid: String,
  pub applied: bool,
  pub changes_required: bool,
  pub manifest_documents: usize,
  pub binding_updates: usize,
  pub baseline_upserts: usize,
  pub baseline_deletes: usize,
  pub file_baseline_commit_clears: usize,
  pub version_link_commit_clears: usize,
  pub completed_reconciliation_runs: usize,
  pub binding_adoptions: usize,
  pub unresolved_remote_documents: usize,
}

pub(super) async fn profiles(args: ProfilesArgs, pool: &PgPool, json: bool) -> anyhow::Result<()> {
  let rows = sqlx::query(
    r#"
      SELECT
        p.id::text,
        p.workspace_id::text,
        p.repo_url,
        p.branch,
        p.enabled::text,
        p.trigger_mode,
        p.created_at::text,
        COALESCE(r.status, '-') AS last_run_status
      FROM git_sync_profiles p
      LEFT JOIN LATERAL (
        SELECT status FROM git_sync_runs
        WHERE profile_id = p.id
        ORDER BY started_at DESC
        LIMIT 1
      ) r ON true
      WHERE ($1::uuid IS NULL OR p.workspace_id = $1::uuid)
      ORDER BY p.created_at DESC
    "#,
  )
  .bind(args.workspace.as_deref())
  .fetch_all(pool)
  .await?;

  if rows.is_empty() {
    if json {
      print_json(&Vec::<ProfileRow>::new());
    } else {
      println!("No git-sync profiles found.");
    }
    return Ok(());
  }

  let profiles: Vec<ProfileRow> = rows
    .iter()
    .map(|row| {
      use sqlx::Row;
      ProfileRow {
        id: row.get("id"),
        workspace_id: row.get("workspace_id"),
        remote_url: row.get("repo_url"),
        branch: row.get("branch"),
        enabled: row.get("enabled"),
        trigger_mode: row.get("trigger_mode"),
        created_at: row.get("created_at"),
        last_run_status: row.get("last_run_status"),
      }
    })
    .collect();

  print_output(&profiles, json);
  Ok(())
}

pub(super) async fn status(args: StatusArgs, pool: &PgPool, json: bool) -> anyhow::Result<()> {
  // Validate UUID
  let profile_id: uuid::Uuid = args
    .profile_id
    .parse()
    .map_err(|_| anyhow::anyhow!("Invalid profile UUID: {}", args.profile_id))?;

  let rows = sqlx::query(
    r#"
      WITH counters AS (
        SELECT
          (SELECT COUNT(*) FROM git_sync_conflicts WHERE profile_id = $1 AND resolution = 'Open') AS open_doc_conflicts,
          (SELECT COUNT(*) FROM git_sync_file_conflicts WHERE profile_id = $1 AND resolution = 'Open') AS open_file_conflicts,
          COUNT(doc_id) AS total_doc_bindings, COUNT(blob_key) AS total_file_bindings
        FROM git_sync_bindings WHERE profile_id = $1 AND NOT tombstone
      ),
      latest_partial AS (
        SELECT
          id::text AS partial_session_id,
          status AS partial_status,
          (status = 'Open') AS partial_has_more,
          total_items::bigint AS partial_total_items,
          processed_items::bigint AS partial_processed_items,
          failed_items::bigint AS partial_failed_items
        FROM git_sync_partial_sessions
        WHERE profile_id = $1
        ORDER BY created_at DESC
        LIMIT 1
      )
      SELECT
        r.id::text,
        r.direction,
        r.trigger_source,
        r.scheduled_for::text AS scheduled_for,
        r.status,
        r.started_at::text AS started_at,
        r.finished_at::text AS finished_at,
        COALESCE(r.docs_created, 0)::bigint AS docs_created,
        COALESCE(r.docs_updated, 0)::bigint AS docs_updated,
        COALESCE(r.docs_deleted, 0)::bigint AS docs_deleted,
        COALESCE(r.conflicts_found, 0)::bigint AS conflicts_found,
        counters.open_doc_conflicts::bigint AS open_doc_conflicts,
        counters.open_file_conflicts::bigint AS open_file_conflicts,
        counters.total_doc_bindings::bigint AS total_doc_bindings,
        counters.total_file_bindings::bigint AS total_file_bindings,
        COALESCE(latest_partial.partial_session_id, '') AS partial_session_id,
        COALESCE(latest_partial.partial_status, '') AS partial_status,
        COALESCE(latest_partial.partial_has_more, false) AS partial_has_more,
        COALESCE(latest_partial.partial_total_items, 0)::bigint AS partial_total_items,
        COALESCE(latest_partial.partial_processed_items, 0)::bigint AS partial_processed_items,
        COALESCE(latest_partial.partial_failed_items, 0)::bigint AS partial_failed_items,
        r.error_message
        ,r.error_class
        ,r.commit_before
        ,r.commit_after
        ,r.observed_remote_oid
        ,r.reconciliation_required
        ,r.reconciliation_reason
        ,r.job_id
      FROM git_sync_runs
      r CROSS JOIN counters
      LEFT JOIN latest_partial ON true
      WHERE r.profile_id = $1
      ORDER BY r.started_at DESC
      LIMIT $2
    "#,
  )
  .bind(profile_id)
  .bind(args.limit)
  .fetch_all(pool)
  .await?;

  if rows.is_empty() {
    if json {
      print_json(&Vec::<RunRow>::new());
    } else {
      println!("No sync runs found for profile {}.", args.profile_id);
    }
    return Ok(());
  }

  let run_rows: Vec<RunRow> = rows
    .iter()
    .map(|row| {
      use sqlx::Row;
      RunRow {
        id: row.get("id"),
        direction: row.get("direction"),
        trigger_source: row.get("trigger_source"),
        scheduled_for: row.get("scheduled_for"),
        status: row.get("status"),
        started_at: row.get("started_at"),
        finished_at: row.get("finished_at"),
        docs_created: row.get("docs_created"),
        docs_updated: row.get("docs_updated"),
        docs_deleted: row.get("docs_deleted"),
        conflicts_found: row.get("conflicts_found"),
        open_doc_conflicts: row.get("open_doc_conflicts"),
        open_file_conflicts: row.get("open_file_conflicts"),
        total_doc_bindings: row.get("total_doc_bindings"),
        total_file_bindings: row.get("total_file_bindings"),
        partial_session_id: dash_if_empty(row.get("partial_session_id")),
        partial_status: dash_if_empty(row.get("partial_status")),
        partial_has_more: row.get("partial_has_more"),
        partial_total_items: row.get("partial_total_items"),
        partial_processed_items: row.get("partial_processed_items"),
        partial_failed_items: row.get("partial_failed_items"),
        error: row.get("error_message"),
        error_class: row.get("error_class"),
        commit_before: row.get("commit_before"),
        commit_after: row.get("commit_after"),
        observed_remote_oid: row.get("observed_remote_oid"),
        reconciliation_required: row.get("reconciliation_required"),
        reconciliation_reason: row.get("reconciliation_reason"),
        job_id: row.get("job_id"),
      }
    })
    .collect();

  if json {
    print_json(&run_rows);
  } else {
    let table_rows = run_rows
      .into_iter()
      .map(|row| RunTableRow {
        id: row.id,
        direction: row.direction,
        trigger_source: row.trigger_source,
        scheduled_for: row.scheduled_for.unwrap_or_else(|| "-".to_string()),
        status: row.status,
        started_at: row.started_at,
        finished_at: row.finished_at.unwrap_or_else(|| "-".to_string()),
        docs_created: row.docs_created,
        docs_updated: row.docs_updated,
        docs_deleted: row.docs_deleted,
        conflicts_found: row.conflicts_found,
        open_doc_conflicts: row.open_doc_conflicts,
        open_file_conflicts: row.open_file_conflicts,
        total_doc_bindings: row.total_doc_bindings,
        total_file_bindings: row.total_file_bindings,
        partial_session_id: row.partial_session_id,
        partial_status: row.partial_status,
        partial_has_more: row.partial_has_more,
        partial_total_items: row.partial_total_items,
        partial_processed_items: row.partial_processed_items,
        partial_failed_items: row.partial_failed_items,
        error: row.error.unwrap_or_else(|| "-".to_string()),
        error_class: row.error_class.unwrap_or_else(|| "-".to_string()),
        commit_before: row.commit_before.unwrap_or_else(|| "-".to_string()),
        commit_after: row.commit_after.unwrap_or_else(|| "-".to_string()),
        observed_remote_oid: row.observed_remote_oid.unwrap_or_else(|| "-".to_string()),
        reconciliation_required: row.reconciliation_required,
        reconciliation_reason: row.reconciliation_reason.unwrap_or_else(|| "-".to_string()),
        job_id: row.job_id.unwrap_or_else(|| "-".to_string()),
      })
      .collect::<Vec<_>>();
    print_table(&table_rows);
  }
  Ok(())
}

pub(super) async fn conflicts(args: ConflictsArgs, pool: &PgPool, json: bool) -> anyhow::Result<()> {
  let profile_id: uuid::Uuid = args
    .profile_id
    .parse()
    .map_err(|_| anyhow::anyhow!("Invalid profile UUID: {}", args.profile_id))?;

  let rows = sqlx::query(
    r#"
      SELECT *
      FROM (
        SELECT
          'document'::text AS object_kind,
          id::text,
          repo_path,
          doc_id::text AS doc_id,
          COALESCE(binding_id::text, '') AS binding_id,
          ''::text AS blob_key,
          ''::text AS run_id,
          conflict_type,
          resolution,
          created_at::text AS created_at,
          COALESCE(resolved_at::text, '') AS resolved_at
        FROM git_sync_conflicts
        WHERE profile_id = $1 AND ($2::bool OR resolution = 'Open')
        UNION ALL
        SELECT
          'file'::text AS object_kind,
          id::text,
          repo_path,
          ''::text AS doc_id,
          COALESCE(binding_id::text, '') AS binding_id,
          COALESCE(blob_key, '') AS blob_key,
          run_id::text AS run_id,
          conflict_type,
          resolution,
          created_at::text AS created_at,
          COALESCE(resolved_at::text, '') AS resolved_at
        FROM git_sync_file_conflicts
        WHERE profile_id = $1 AND ($2::bool OR resolution = 'Open')
      ) conflicts
      ORDER BY created_at DESC
    "#,
  )
  .bind(profile_id)
  .bind(args.all)
  .fetch_all(pool)
  .await?;

  if rows.is_empty() {
    if json {
      print_json(&Vec::<ConflictRow>::new());
    } else {
      println!("No conflicts found for profile {}.", args.profile_id);
    }
    return Ok(());
  }

  let conflict_rows: Vec<ConflictRow> = rows
    .iter()
    .map(|row| {
      use sqlx::Row;
      ConflictRow {
        object_kind: row.get("object_kind"),
        id: row.get("id"),
        repo_path: row.get("repo_path"),
        doc_id: dash_if_empty(row.get("doc_id")),
        binding_id: dash_if_empty(row.get("binding_id")),
        blob_key: dash_if_empty(row.get("blob_key")),
        run_id: dash_if_empty(row.get("run_id")),
        conflict_type: row.get("conflict_type"),
        resolution: row.get("resolution"),
        created_at: row.get("created_at"),
        resolved_at: row.get("resolved_at"),
      }
    })
    .collect();

  print_output(&conflict_rows, json);
  Ok(())
}

pub(super) async fn trigger(args: TriggerArgs, services: &Services, json: bool) -> anyhow::Result<()> {
  let profile_id: Uuid = args
    .profile_id
    .parse()
    .map_err(|_| anyhow::anyhow!("Invalid profile UUID: {}", args.profile_id))?;

  let store = SqlxGitSyncStore::new(services.pool.clone());
  let profile = store.get_profile(profile_id).await.map_err(|err| match err {
    GitSyncStoreError::NotFound => anyhow::anyhow!("No git-sync profile found with ID: {}", args.profile_id),
    other => anyhow::anyhow!("failed to load git-sync profile: {other}"),
  })?;
  if !profile.enabled {
    anyhow::bail!("Git Sync profile is disabled");
  }

  let direction = args
    .direction
    .as_deref()
    .map(parse_direction)
    .transpose()?
    .unwrap_or(profile.sync_direction);
  if direction != profile.sync_direction {
    anyhow::bail!("manual trigger direction must equal the configured profile direction");
  }
  let runtime = services.git_sync_runtime().await?;
  runtime
    .lifecycle_policy
    .validate_profile(&profile)
    .map_err(|error| anyhow::anyhow!(error.to_string()))?;

  let (run, inserted) = store
    .create_pending_run_if_absent(profile_id, direction, myoxus_domain::git_sync::GitSyncRunSource::Manual)
    .await
    .context("create or select pending git-sync run")?;
  let wait_started = tokio::time::Instant::now();
  let timeout = Duration::from_secs(args.timeout);
  let run = await_dispatch_ack(&store, run.id, timeout).await?;
  let run = if args.wait {
    await_terminal_run(&store, run.id, timeout.saturating_sub(wait_started.elapsed())).await?
  } else {
    run
  };

  let result = vec![TriggerRow {
    run_id: run.id.to_string(),
    profile_id: profile_id.to_string(),
    direction: run.direction.to_string(),
    status: run.status.to_string(),
    job_id: run.job_id.clone().expect("dispatch acknowledgement requires job_id"),
    note: trigger_note(&run, inserted),
  }];

  if json {
    print_json(&result);
  } else {
    print_table(&result);
  }
  Ok(())
}

async fn await_dispatch_ack(store: &SqlxGitSyncStore, run_id: Uuid, timeout: Duration) -> anyhow::Result<GitSyncRun> {
  let deadline = tokio::time::Instant::now() + timeout;
  loop {
    let run = store
      .get_run(run_id)
      .await
      .context("reload Git-Sync run while waiting for dispatcher")?;
    if run.job_id.is_some() {
      return Ok(run);
    }
    if run.status != RunStatus::Pending {
      anyhow::bail!(
        "Git-Sync run {} reached {} without a persisted queue job id",
        run.id,
        run.status
      );
    }
    if tokio::time::Instant::now() >= deadline {
      anyhow::bail!("Git Sync dispatcher did not acknowledge run {run_id}; the Pending intent remains recoverable");
    }
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
  }
}

async fn await_terminal_run(store: &SqlxGitSyncStore, run_id: Uuid, timeout: Duration) -> anyhow::Result<GitSyncRun> {
  let deadline = tokio::time::Instant::now() + timeout;
  loop {
    let run = store
      .get_run(run_id)
      .await
      .context("reload Git-Sync run while waiting for completion")?;
    if matches!(
      run.status,
      RunStatus::Completed | RunStatus::Failed | RunStatus::Cancelled
    ) {
      return Ok(run);
    }
    if tokio::time::Instant::now() >= deadline {
      anyhow::bail!(
        "Git-Sync run {run_id} did not reach a terminal state within {} seconds",
        timeout.as_secs()
      );
    }
    tokio::time::sleep(Duration::from_millis(250)).await;
  }
}

fn dash_if_empty(value: String) -> String {
  if value.is_empty() { "-".to_string() } else { value }
}

fn trigger_note(run: &GitSyncRun, inserted: bool) -> String {
  match (inserted, run.status) {
    (true, RunStatus::Pending) => "Pending run created and acknowledged by the server dispatcher.".to_string(),
    (false, RunStatus::Pending | RunStatus::Running) => {
      "Existing unfinished run reused; no duplicate Pending run was created.".to_string()
    }
    _ => "Run selected.".to_string(),
  }
}
