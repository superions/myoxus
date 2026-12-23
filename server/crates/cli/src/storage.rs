// SPDX-License-Identifier: AGPL-3.0-or-later
//! `storage` subcommand — blob storage statistics, orphan inventory, and Mark-and-Sweep GC.

use clap::{Args, Subcommand};
use myoxus_application::audit::AuditActor;
use myoxus_application::blob_gc::{BlobGcMode, BlobGcPolicy, BlobGcReport, BlobGcService};
use myoxus_domain::audit::AuditActorKind;
use serde::Serialize;
use sqlx::PgPool;
use tabled::Tabled;
use uuid::Uuid;

use crate::output::print_output;
use crate::services::Services;

/// Subcommands for `storage`.
#[derive(Subcommand)]
pub enum StorageCommand {
  /// Show total blob storage used per workspace (or for one workspace).
  Stats(StorageStatsArgs),
  /// Show the top N workspaces by total blob storage.
  Top(StorageTopArgs),
  /// Scan object storage against authoritative DB references and report verified orphans by namespace.
  Orphans(StorageOrphansArgs),
  /// Run fail-closed Mark-and-Sweep blob garbage collection (`--dry-run` or `--confirm`).
  Gc(StorageGcArgs),
}

/// Arguments for `storage stats`.
#[derive(Args)]
pub struct StorageStatsArgs {
  /// Optional UUID of a specific workspace.
  #[arg(long)]
  pub workspace: Option<String>,
}

/// Arguments for `storage top`.
#[derive(Args)]
pub struct StorageTopArgs {
  /// Number of workspaces to show.
  #[arg(long, default_value = "10")]
  pub n: i64,
}

/// Arguments for `storage orphans`.
#[derive(Args, Default)]
pub struct StorageOrphansArgs {
  /// Optional grace-period override in hours (defaults to `storage.gc.grace_period_hours`, 24h).
  #[arg(long)]
  pub grace_period_hours: Option<u64>,
}

/// Arguments for `storage gc`.
#[derive(Args)]
pub struct StorageGcArgs {
  /// Preview verified orphans without deleting storage bytes or database rows.
  #[arg(long)]
  pub dry_run: bool,
  /// Confirm destructive reclamation (deletes storage bytes before DB metadata).
  #[arg(long)]
  pub confirm: bool,
  /// Optional grace-period override in hours (defaults to `storage.gc.grace_period_hours`, 24h).
  #[arg(long)]
  pub grace_period_hours: Option<u64>,
  /// Optional per-run batch cap override (defaults to `storage.gc.batch_size`, 500).
  #[arg(long)]
  pub batch_size: Option<usize>,
}

// ---------------------------------------------------------------------------
// Row types
// ---------------------------------------------------------------------------

/// Per-workspace storage summary.
#[derive(Tabled, Serialize)]
pub struct WorkspaceStorageRow {
  /// Workspace UUID.
  pub workspace_id: String,
  /// Workspace name.
  pub workspace_name: String,
  /// Number of completed blobs.
  pub blob_count: i64,
  /// Total storage in bytes.
  pub total_size_bytes: i64,
  /// Human-readable total size in MiB.
  pub total_size_mib: String,
}

/// Per-namespace orphan / GC summary row for tabular output.
#[derive(Tabled, Serialize)]
pub struct NamespaceGcRow {
  pub namespace: String,
  pub scanned_objects: u64,
  pub orphan_objects: u64,
  pub orphan_mib: String,
  pub reclaimed_objects: u64,
  pub reclaimed_mib: String,
  pub skipped_grace: u64,
  pub skipped_fenced: u64,
  pub delete_errors: u64,
}

// ---------------------------------------------------------------------------
// Dispatch
// ---------------------------------------------------------------------------

/// Dispatch a `storage` subcommand.
pub async fn run(
  cmd: StorageCommand,
  pool: &PgPool,
  json: bool,
  additional_ca: Option<&myoxus_infrastructure::tls::ValidatedCaBundle>,
) -> anyhow::Result<()> {
  match cmd {
    StorageCommand::Stats(args) => stats(args, pool, json).await,
    StorageCommand::Top(args) => top(args, pool, json).await,
    StorageCommand::Orphans(args) => orphans(args, pool, json, additional_ca).await,
    StorageCommand::Gc(args) => gc(args, pool, json, additional_ca).await,
  }
}

// ---------------------------------------------------------------------------
// Implementations
// ---------------------------------------------------------------------------

async fn stats(args: StorageStatsArgs, pool: &PgPool, json: bool) -> anyhow::Result<()> {
  let rows: Vec<(Uuid, String, Option<i64>, Option<i64>)> = if let Some(ref ws) = args.workspace {
    let id = ws
      .parse::<Uuid>()
      .map_err(|_| anyhow::anyhow!("Invalid workspace UUID: {ws}"))?;

    sqlx::query_as(
      r#"SELECT w.id AS workspace_id, w.name AS workspace_name,
                      COUNT(b.key)::BIGINT AS blob_count,
                      COALESCE(SUM(b.size), 0)::BIGINT AS total_size_bytes
               FROM workspaces w
               LEFT JOIN blobs b ON b.workspace_id = w.id AND b.status = 'completed'
               WHERE w.id = $1 AND w.deleted_at IS NULL
               GROUP BY w.id, w.name"#,
    )
    .bind(id)
    .fetch_all(pool)
    .await?
  } else {
    sqlx::query_as(
      r#"SELECT w.id AS workspace_id, w.name AS workspace_name,
                      COUNT(b.key)::BIGINT AS blob_count,
                      COALESCE(SUM(b.size), 0)::BIGINT AS total_size_bytes
               FROM workspaces w
               LEFT JOIN blobs b ON b.workspace_id = w.id AND b.status = 'completed'
               WHERE w.deleted_at IS NULL
               GROUP BY w.id, w.name
               ORDER BY total_size_bytes DESC"#,
    )
    .fetch_all(pool)
    .await?
  };

  let display: Vec<WorkspaceStorageRow> = rows
    .into_iter()
    .map(|(workspace_id, workspace_name, blob_count, total_size_bytes)| {
      let bytes = total_size_bytes.unwrap_or(0);
      WorkspaceStorageRow {
        workspace_id: workspace_id.to_string(),
        workspace_name,
        blob_count: blob_count.unwrap_or(0),
        total_size_bytes: bytes,
        total_size_mib: format!("{:.2} MiB", bytes as f64 / (1024.0 * 1024.0)),
      }
    })
    .collect();

  print_output(&display, json);
  Ok(())
}

async fn top(args: StorageTopArgs, pool: &PgPool, json: bool) -> anyhow::Result<()> {
  let rows: Vec<(Uuid, String, Option<i64>, Option<i64>)> = sqlx::query_as(
    r#"SELECT w.id AS workspace_id, w.name AS workspace_name,
                  COUNT(b.key)::BIGINT AS blob_count,
                  COALESCE(SUM(b.size), 0)::BIGINT AS total_size_bytes
           FROM workspaces w
           LEFT JOIN blobs b ON b.workspace_id = w.id AND b.status = 'completed'
           WHERE w.deleted_at IS NULL
           GROUP BY w.id, w.name
           ORDER BY total_size_bytes DESC
           LIMIT $1"#,
  )
  .bind(args.n)
  .fetch_all(pool)
  .await?;

  let display: Vec<WorkspaceStorageRow> = rows
    .into_iter()
    .map(|(workspace_id, workspace_name, blob_count, total_size_bytes)| {
      let bytes = total_size_bytes.unwrap_or(0);
      WorkspaceStorageRow {
        workspace_id: workspace_id.to_string(),
        workspace_name,
        blob_count: blob_count.unwrap_or(0),
        total_size_bytes: bytes,
        total_size_mib: format!("{:.2} MiB", bytes as f64 / (1024.0 * 1024.0)),
      }
    })
    .collect();

  print_output(&display, json);
  Ok(())
}

fn resolve_gc_mode(args: &StorageGcArgs) -> anyhow::Result<BlobGcMode> {
  match (args.dry_run, args.confirm) {
    (true, true) => anyhow::bail!("cannot combine --dry-run and --confirm; choose one mode"),
    (false, false) => anyhow::bail!(
      "destructive storage garbage collection requires --confirm (or pass --dry-run to preview without deleting)"
    ),
    (true, false) => Ok(BlobGcMode::DryRun),
    (false, true) => Ok(BlobGcMode::Execute),
  }
}

fn cli_audit_actor() -> AuditActor {
  AuditActor {
    kind: AuditActorKind::System,
    user_id: None,
    label: Some("myoxus-cli".to_string()),
    credential_type: None,
    credential_id: None,
  }
}

fn print_gc_report(report: &BlobGcReport, json: bool) -> anyhow::Result<()> {
  if json {
    println!("{}", serde_json::to_string_pretty(report)?);
    return Ok(());
  }

  if !report.workspace_usage_fence_ready {
    eprintln!("WARNING: document_blob_usage contains dirty rows; workspace blob candidates were fenced fail-closed.");
  }

  let rows: Vec<NamespaceGcRow> = report
    .namespaces
    .iter()
    .map(|ns| NamespaceGcRow {
      namespace: ns.namespace.as_str().to_string(),
      scanned_objects: ns.scanned_objects,
      orphan_objects: ns.orphan_objects,
      orphan_mib: format!("{:.2} MiB", ns.orphan_bytes as f64 / (1024.0 * 1024.0)),
      reclaimed_objects: ns.reclaimed_objects,
      reclaimed_mib: format!("{:.2} MiB", ns.reclaimed_bytes as f64 / (1024.0 * 1024.0)),
      skipped_grace: ns.skipped_grace_period,
      skipped_fenced: ns.skipped_fenced,
      delete_errors: ns.delete_errors,
    })
    .collect();

  print_output(&rows, false);
  println!(
    "Mode: {} | Scanned: {} ({:.2} MiB) | Verified orphans: {} ({:.2} MiB) | Reclaimed: {} objects ({:.2} MiB), {} DB rows | Skipped grace: {} | Fenced: {} | Delete errors: {}{}",
    report.mode.as_str(),
    report.scanned_objects,
    report.scanned_bytes as f64 / (1024.0 * 1024.0),
    report.orphan_objects,
    report.orphan_bytes as f64 / (1024.0 * 1024.0),
    report.reclaimed_objects,
    report.reclaimed_bytes as f64 / (1024.0 * 1024.0),
    report.reclaimed_db_rows,
    report.skipped_grace_period,
    report.skipped_fenced,
    report.delete_errors,
    if report.batch_limit_reached {
      " | Batch limit reached (re-run to continue)"
    } else {
      ""
    }
  );
  Ok(())
}

async fn run_orphans_with(
  service: &BlobGcService,
  mut policy: BlobGcPolicy,
  args: StorageOrphansArgs,
  json: bool,
) -> anyhow::Result<()> {
  if let Some(hours) = args.grace_period_hours {
    policy.grace_period_hours = hours;
  }
  let report = service
    .scan_orphans(&policy)
    .await
    .map_err(|err| anyhow::anyhow!("storage orphan scan failed: {err}"))?;
  print_gc_report(&report, json)
}

async fn run_gc_with(
  service: &BlobGcService,
  mut policy: BlobGcPolicy,
  args: StorageGcArgs,
  json: bool,
) -> anyhow::Result<()> {
  let mode = resolve_gc_mode(&args)?;
  if let Some(hours) = args.grace_period_hours {
    policy.grace_period_hours = hours;
  }
  if let Some(batch_size) = args.batch_size {
    policy.batch_size = batch_size;
  }
  let report = service
    .run(mode, &policy, cli_audit_actor())
    .await
    .map_err(|err| anyhow::anyhow!("storage garbage collection failed: {err}"))?;
  print_gc_report(&report, json)
}

async fn orphans(
  args: StorageOrphansArgs,
  pool: &PgPool,
  json: bool,
  additional_ca: Option<&myoxus_infrastructure::tls::ValidatedCaBundle>,
) -> anyhow::Result<()> {
  let (service, policy) = Services::blob_gc_runtime(pool, additional_ca).await?;
  run_orphans_with(&service, policy, args, json).await
}

async fn gc(
  args: StorageGcArgs,
  pool: &PgPool,
  json: bool,
  additional_ca: Option<&myoxus_infrastructure::tls::ValidatedCaBundle>,
) -> anyhow::Result<()> {
  // Validate CLI safety flags fail-closed before touching storage or DB.
  let _ = resolve_gc_mode(&args)?;
  let (service, policy) = Services::blob_gc_runtime(pool, additional_ca).await?;
  run_gc_with(&service, policy, args, json).await
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn gc_flag_gate_requires_explicit_dry_run_or_confirm() {
    let neither = StorageGcArgs {
      dry_run: false,
      confirm: false,
      grace_period_hours: None,
      batch_size: None,
    };
    let err = resolve_gc_mode(&neither).expect_err("neither flag must fail closed");
    assert!(err.to_string().contains("--confirm"));

    let both = StorageGcArgs {
      dry_run: true,
      confirm: true,
      grace_period_hours: None,
      batch_size: None,
    };
    let err = resolve_gc_mode(&both).expect_err("conflicting flags must fail closed");
    assert!(err.to_string().contains("cannot combine"));

    let dry = StorageGcArgs {
      dry_run: true,
      confirm: false,
      grace_period_hours: None,
      batch_size: None,
    };
    assert_eq!(resolve_gc_mode(&dry).expect("dry-run"), BlobGcMode::DryRun);

    let confirm = StorageGcArgs {
      dry_run: false,
      confirm: true,
      grace_period_hours: None,
      batch_size: None,
    };
    assert_eq!(resolve_gc_mode(&confirm).expect("confirm"), BlobGcMode::Execute);
  }
}
