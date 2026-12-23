// SPDX-License-Identifier: AGPL-3.0-or-later
//! Binary-level integration coverage for `myoxus-cli storage orphans` and `storage gc`.

use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, ensure};
use serde_json::Value;
use sqlx::postgres::PgPoolOptions;
use uuid::Uuid;

use crate::support::{self, database_url};

fn write_object_with_age(root: &std::path::Path, key: &str, bytes: &[u8], age_hours: u64) -> Result<()> {
  let full = root.join(key);
  let parent = full.parent().context("object parent dir")?;
  std::fs::create_dir_all(parent)?;
  std::fs::write(&full, bytes)?;
  let ts = SystemTime::now() - Duration::from_secs(age_hours * 3600);
  let file = std::fs::OpenOptions::new().write(true).open(&full)?;
  file.set_times(std::fs::FileTimes::new().set_modified(ts))?;
  Ok(())
}

#[tokio::test]
async fn storage_orphans_and_gc_enforce_flags_grace_period_and_reclaim_orphans() -> Result<()> {
  let pool = PgPoolOptions::new()
    .max_connections(2)
    .connect(&database_url())
    .await
    .context("connect isolated CLI test database")?;
  myoxus_infrastructure::migrations::run(&pool)
    .await
    .context("apply CLI test migrations")?;

  let storage_root = tempfile::tempdir().context("isolated CLI storage root")?;
  let ws_id = Uuid::new_v4();
  let user_id = Uuid::new_v4();
  let tag = Uuid::new_v4().simple().to_string();

  let old_orphan = format!("copilot-output/{ws_id}/{user_id}/cli-old-{tag}.png");
  let fresh_orphan = format!("copilot-output/{ws_id}/{user_id}/cli-fresh-{tag}.png");
  write_object_with_age(storage_root.path(), &old_orphan, b"old-copilot-bytes", 48)?;
  write_object_with_age(storage_root.path(), &fresh_orphan, b"fresh-copilot", 1)?;

  let run_cli = |args: &[&str]| -> Result<std::process::Output> {
    support::cli_command()
      .env("RUN_MODE", "development")
      .env("MYOXUS__DATABASE__URL", database_url())
      .env("MYOXUS__STORAGE__BACKEND", "local")
      .env(
        "MYOXUS__STORAGE__ROOT",
        storage_root.path().to_str().context("utf8 storage path")?,
      )
      .env("RUST_LOG", "warn")
      .args(args)
      .output()
      .context("spawn myoxus-cli")
  };

  // 1. Fail-closed flag gates on `storage gc`.
  let no_flags = run_cli(&["storage", "gc"])?;
  ensure!(!no_flags.status.success(), "storage gc without flags must fail closed");
  let both_flags = run_cli(&["storage", "gc", "--dry-run", "--confirm"])?;
  ensure!(
    !both_flags.status.success(),
    "storage gc with both --dry-run and --confirm must fail closed"
  );

  // 2. `storage orphans` reports exact orphan vs grace-skipped counts without deleting.
  let orphans_out = run_cli(&["--json", "storage", "orphans"])?;
  ensure!(
    orphans_out.status.success(),
    "storage orphans failed: {}",
    String::from_utf8_lossy(&orphans_out.stderr)
  );
  let orphans_json: Value = serde_json::from_slice(&orphans_out.stdout).context("parse storage orphans JSON")?;
  ensure!(orphans_json["mode"] == "dry_run");
  ensure!(orphans_json["orphanObjects"] == 1, "got {orphans_json}");
  ensure!(orphans_json["skippedGracePeriod"] == 1, "got {orphans_json}");
  ensure!(orphans_json["reclaimedObjects"] == 0, "got {orphans_json}");
  ensure!(storage_root.path().join(&old_orphan).exists());
  ensure!(storage_root.path().join(&fresh_orphan).exists());

  // 3. `storage gc --dry-run` previews without deleting.
  let dry_out = run_cli(&["--json", "storage", "gc", "--dry-run"])?;
  ensure!(
    dry_out.status.success(),
    "storage gc --dry-run failed: {}",
    String::from_utf8_lossy(&dry_out.stderr)
  );
  let dry_json: Value = serde_json::from_slice(&dry_out.stdout).context("parse storage gc --dry-run JSON")?;
  ensure!(dry_json["mode"] == "dry_run");
  ensure!(dry_json["orphanObjects"] == 1);
  ensure!(dry_json["reclaimedObjects"] == 0);
  ensure!(storage_root.path().join(&old_orphan).exists());

  // 4. `storage gc --confirm` reclaims old orphan while preserving fresh grace-period object.
  let exec_out = run_cli(&["--json", "storage", "gc", "--confirm"])?;
  ensure!(
    exec_out.status.success(),
    "storage gc --confirm failed: {}",
    String::from_utf8_lossy(&exec_out.stderr)
  );
  let exec_json: Value = serde_json::from_slice(&exec_out.stdout).context("parse storage gc --confirm JSON")?;
  ensure!(exec_json["mode"] == "execute");
  ensure!(exec_json["reclaimedObjects"] == 1, "got {exec_json}");
  ensure!(exec_json["deleteErrors"] == 0, "got {exec_json}");
  ensure!(
    !storage_root.path().join(&old_orphan).exists(),
    "past-grace orphan must be deleted by storage gc --confirm"
  );
  ensure!(
    storage_root.path().join(&fresh_orphan).exists(),
    "within-grace object must survive storage gc --confirm"
  );

  // 5. Audit entry recorded under `category = 'workspace'`.
  let audit_exists: bool = sqlx::query_scalar(
    "SELECT EXISTS(
       SELECT 1 FROM admin_audit_log
       WHERE category = 'workspace'
         AND event_key = 'storage.blob_gc.run'
         AND actor_label = 'myoxus-cli'
     )",
  )
  .fetch_one(&pool)
  .await?;
  ensure!(
    audit_exists,
    "CLI storage gc --confirm must emit a workspace audit log entry"
  );

  Ok(())
}
