// SPDX-License-Identifier: AGPL-3.0-or-later
//! End-to-end binary integration coverage for `myoxus-cli backup create / verify / restore` (V1P2-05).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, ensure};
use myoxus_application::ports::BlobStoragePort;
use myoxus_application::ports::blob::{BlobReferenceInventoryPort, StorageKeyReferenceStatus};
use myoxus_infrastructure::blob::SqlxBlobReferenceInventory;
use myoxus_infrastructure::storage::StorageAdapter;
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::postgres::PgPoolOptions;
use uuid::Uuid;
use yrs::{Doc, GetString, ReadTxn, StateVector, Text, Transact, Update, updates::decoder::Decode};

use crate::support::{self, database_url};

/// Build a PATH containing PG-18-compatible `pg_dump` and `psql` binaries.
///
/// Uses host binaries directly when already installed at major version >= 18;
/// otherwise generates thin test-only wrappers invoking `pgvector/pgvector:pg18`
/// (the exact image already running `myoxus-test-postgres`) while preserving
/// `PGSERVICEFILE` / `PGSERVICE` without exposing credentials.
pub(crate) fn ensure_pg_client_tools_on_path(tools_dir: &Path) -> Result<String> {
  let existing_path = std::env::var("PATH").unwrap_or_default();
  if host_pg_tool_is_at_least_18("pg_dump") && host_pg_tool_is_at_least_18("psql") {
    return Ok(existing_path);
  }

  fs::create_dir_all(tools_dir)?;
  for tool in ["pg_dump", "psql"] {
    let wrapper = tools_dir.join(tool);
    let script = format!(
      r#"#!/usr/bin/env bash
set -euo pipefail
file_arg=""
args=("$@")
for ((i=0; i<${{#args[@]}}; i++)); do
  if [[ "${{args[$i]}}" == "--file" && $((i+1)) -lt ${{#args[@]}} ]]; then
    file_arg="${{args[$((i+1))]}}"
  elif [[ "${{args[$i]}}" == --file=* ]]; then
    file_arg="${{args[$i]#--file=}}"
  fi
done
docker_args=(run --rm --network host -u "$(id -u):$(id -g)")
if [[ -n "${{PGSERVICEFILE:-}}" ]]; then
  docker_args+=(-e PGSERVICEFILE -v "${{PGSERVICEFILE}}:${{PGSERVICEFILE}}:ro")
fi
if [[ -n "${{PGSERVICE:-}}" ]]; then
  docker_args+=(-e PGSERVICE)
fi
if [[ -n "${{PGSSLROOTCERT:-}}" ]]; then
  docker_args+=(-e PGSSLROOTCERT -v "${{PGSSLROOTCERT}}:${{PGSSLROOTCERT}}:ro")
fi
if [[ -n "$file_arg" ]]; then
  file_dir="$(dirname "$file_arg")"
  docker_args+=(-v "${{file_dir}}:${{file_dir}}")
fi
exec docker "${{docker_args[@]}}" pgvector/pgvector:pg18 {tool} "$@"
"#
    );
    fs::write(&wrapper, script)?;
    #[cfg(unix)]
    {
      use std::os::unix::fs::PermissionsExt;
      fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755))?;
    }
  }

  Ok(format!("{}:{existing_path}", tools_dir.display()))
}

fn host_pg_tool_is_at_least_18(tool: &str) -> bool {
  let Ok(out) = Command::new(tool).arg("--version").output() else {
    return false;
  };
  if !out.status.success() {
    return false;
  }
  let stdout = String::from_utf8_lossy(&out.stdout);
  stdout
    .split_whitespace()
    .find_map(|tok| match tok.split('.').next()?.parse::<u32>() {
      Ok(major) => Some(major),
      Err(_) => None,
    })
    .is_some_and(|major| major >= 18)
}

pub(crate) fn replace_db_name(url: &str, db_name: &str) -> Result<String> {
  let mut parsed = reqwest::Url::parse(url).context("parse TEST_DATABASE_URL")?;
  parsed.set_path(&format!("/{db_name}"));
  Ok(parsed.to_string())
}

pub(crate) async fn create_isolated_database(admin_pool: &sqlx::PgPool, db_name: &str) -> Result<()> {
  ensure!(
    !db_name.is_empty() && db_name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'),
    "invalid test database identifier: {db_name}"
  );
  sqlx::query(sqlx::AssertSqlSafe(format!(r#"CREATE DATABASE "{db_name}""#)))
    .execute(admin_pool)
    .await
    .with_context(|| format!("create isolated test DB {db_name}"))?;
  Ok(())
}

pub(crate) async fn drop_isolated_database(admin_pool: &sqlx::PgPool, db_name: &str) -> Result<()> {
  ensure!(
    !db_name.is_empty() && db_name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'),
    "invalid test database identifier: {db_name}"
  );
  sqlx::query(sqlx::AssertSqlSafe(format!(
    r#"DROP DATABASE IF EXISTS "{db_name}" WITH (FORCE)"#
  )))
  .execute(admin_pool)
  .await
  .with_context(|| format!("drop isolated test DB {db_name}"))?;
  Ok(())
}

fn write_url_file(dir: &Path, name: &str, url: &str) -> Result<PathBuf> {
  let path = dir.join(name);
  fs::write(&path, format!("{url}\n"))?;
  #[cfg(unix)]
  {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
  }
  Ok(path)
}

#[tokio::test]
async fn backup_create_verify_offline_tamper_and_restore_roundtrip() -> Result<()> {
  let base_url = database_url();
  let admin_pool = PgPoolOptions::new()
    .max_connections(2)
    .connect(&base_url)
    .await
    .context("connect isolated admin test DB")?;

  let tag = Uuid::new_v4().simple().to_string();
  let src_db = format!("myoxus_bkp_src_{}", &tag[..12]);
  let dst_db = format!("myoxus_bkp_dst_{}", &tag[..12]);
  create_isolated_database(&admin_pool, &src_db).await?;
  create_isolated_database(&admin_pool, &dst_db).await?;

  let outcome = run_backup_roundtrip_case(&base_url, &src_db, &dst_db).await;

  let drop_src = drop_isolated_database(&admin_pool, &src_db).await;
  let drop_dst = drop_isolated_database(&admin_pool, &dst_db).await;
  outcome?;
  drop_src?;
  drop_dst?;
  Ok(())
}

async fn run_backup_roundtrip_case(base_url: &str, src_db: &str, dst_db: &str) -> Result<()> {
  let src_url = replace_db_name(base_url, src_db)?;
  let dst_url = replace_db_name(base_url, dst_db)?;
  let work = tempfile::tempdir().context("backup test workdir")?;
  let pg_path = ensure_pg_client_tools_on_path(&work.path().join("pg-bin"))?;

  let src_url_file = write_url_file(work.path(), "src-db.url", &src_url)?;
  let dst_url_file = write_url_file(work.path(), "dst-db.url", &dst_url)?;

  // 1. Seed isolated source DB with migrations + user + workspace + completed blob row.
  let src_pool = PgPoolOptions::new().max_connections(2).connect(&src_url).await?;
  myoxus_infrastructure::migrations::run(&src_pool).await?;

  let user_id = Uuid::new_v4();
  let ws_id = Uuid::new_v4();
  let blob_key = format!("asset-{}.bin", Uuid::new_v4().simple());
  let blob_payload = b"verified-workspace-attachment-payload-v1p2-05";

  sqlx::query(
    "INSERT INTO users (id, email, name, status, email_verified_at)
     VALUES ($1, $2, 'Backup Owner', 'active', now())",
  )
  .bind(user_id)
  .bind(format!("backup-owner-{}@example.test", Uuid::new_v4().simple()))
  .execute(&src_pool)
  .await?;

  sqlx::query("INSERT INTO workspaces (id, name) VALUES ($1, 'Backup Checkpoint Workspace')")
    .bind(ws_id)
    .execute(&src_pool)
    .await?;

  sqlx::query(
    "INSERT INTO workspace_memberships (workspace_id, user_id, role, status)
     VALUES ($1, $2, 'Owner', 'Accepted')",
  )
  .bind(ws_id)
  .bind(user_id)
  .execute(&src_pool)
  .await?;

  sqlx::query(
    "INSERT INTO blobs (workspace_id, key, size, mime, status)
     VALUES ($1, $2, $3, 'application/octet-stream', 'completed')",
  )
  .bind(ws_id)
  .bind(&blob_key)
  .bind(blob_payload.len() as i64)
  .execute(&src_pool)
  .await?;

  src_pool.close().await;

  // 2. Seed source object storage (multiple namespaces + ephemeral startup-probe),
  //    local branding/style_static, and local templates dirs.
  let src_storage = work.path().join("src-storage");
  let src_branding = work.path().join("src-branding");
  let src_templates = work.path().join("src-templates");
  fs::create_dir_all(src_storage.join(ws_id.to_string()))?;
  fs::create_dir_all(src_storage.join("avatars"))?;
  fs::create_dir_all(src_storage.join(format!("copilot-output/{ws_id}/{user_id}")))?;
  fs::create_dir_all(src_storage.join("pdf-fonts"))?;
  fs::create_dir_all(src_storage.join("pdf-brand"))?;
  fs::create_dir_all(src_storage.join("startup-probe"))?;
  fs::create_dir_all(&src_branding)?;
  fs::create_dir_all(src_templates.join("operator"))?;

  let ws_obj_rel = format!("{ws_id}/{blob_key}");
  let avatar_rel = format!("avatars/{user_id}.png");
  let copilot_rel = format!("copilot-output/{ws_id}/{user_id}/summary.txt");
  let font_rel = "pdf-fonts/custom-sans.ttf";
  let pdf_brand_rel = "pdf-brand/header-mark.png";

  fs::write(src_storage.join(&ws_obj_rel), blob_payload)?;
  fs::write(src_storage.join(&avatar_rel), b"png-avatar-bytes")?;
  fs::write(src_storage.join(&copilot_rel), b"copilot-output-bytes")?;
  fs::write(src_storage.join(font_rel), b"ttf-font-bytes")?;
  fs::write(src_storage.join(pdf_brand_rel), b"pdf-brand-png-bytes")?;
  fs::write(src_storage.join("startup-probe/probe.txt"), b"ephemeral")?;

  let branding_logo = src_branding.join("logo.svg");
  fs::write(&branding_logo, b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>")?;
  let tpl_file = src_templates.join("operator/custom.yaml");
  fs::write(&tpl_file, b"title: Operator Custom Template\n")?;
  #[cfg(unix)]
  {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&branding_logo, fs::Permissions::from_mode(0o644))?;
    fs::set_permissions(&tpl_file, fs::Permissions::from_mode(0o640))?;
  }

  // 3. Create full v2 checkpoint via `myoxus-cli backup create`.
  let checkpoint_dir = work.path().join("checkpoint-v2");
  let create_out = support::cli_command()
    .env("PATH", &pg_path)
    .env("RUN_MODE", "development")
    .env_remove("DATABASE_URL")
    .env_remove("MYOXUS__DATABASE__URL")
    .env("MYOXUS__STORAGE__BACKEND", "local")
    .env("MYOXUS__STORAGE__ROOT", &src_storage)
    .env("MYOXUS__BRANDING__STYLE_DIR", &src_branding)
    .env("MYOXUS__TEMPLATES__ROOT_DIR", &src_templates)
    .env("RUST_LOG", "warn")
    .arg("--database-url-file")
    .arg(&src_url_file)
    .arg("--json")
    .args(["backup", "create", "--output"])
    .arg(&checkpoint_dir)
    .output()
    .context("run backup create")?;

  ensure!(
    create_out.status.success(),
    "backup create failed:\nstdout: {}\nstderr: {}",
    String::from_utf8_lossy(&create_out.stdout),
    String::from_utf8_lossy(&create_out.stderr)
  );
  let create_stdout = String::from_utf8_lossy(&create_out.stdout);
  let create_stderr = String::from_utf8_lossy(&create_out.stderr);
  ensure!(!create_stdout.contains("myoxus_test:myoxus_test"));
  ensure!(!create_stderr.contains("myoxus_test:myoxus_test"));

  let create_json: Value = serde_json::from_slice(&create_out.stdout).context("parse backup create JSON")?;
  ensure!(create_json["schema_version"] == 2, "got {create_json}");
  ensure!(create_json["storage_object_count"] == 5, "got {create_json}");
  ensure!(create_json["branding_file_count"] == 1, "got {create_json}");
  ensure!(create_json["template_file_count"] == 1, "got {create_json}");
  ensure!(
    !checkpoint_dir.join("storage/startup-probe/probe.txt").exists(),
    "startup-probe/ must be excluded from backups"
  );

  #[cfg(unix)]
  {
    use std::os::unix::fs::PermissionsExt;
    let dir_mode = fs::metadata(&checkpoint_dir)?.permissions().mode() & 0o777;
    let manifest_mode = fs::metadata(checkpoint_dir.join("manifest.json"))?.permissions().mode() & 0o777;
    let dump_mode = fs::metadata(checkpoint_dir.join("dump.sql"))?.permissions().mode() & 0o777;
    ensure!(dir_mode == 0o700, "expected 0700 checkpoint dir, got {:o}", dir_mode);
    ensure!(
      manifest_mode == 0o600,
      "expected 0600 manifest, got {:o}",
      manifest_mode
    );
    ensure!(dump_mode == 0o600, "expected 0600 dump.sql, got {:o}", dump_mode);
  }

  // 4. Verify offline WITHOUT PostgreSQL connectivity (dead DB URL env).
  let verify_out = support::cli_command()
    .env("RUN_MODE", "production")
    .env("DATABASE_URL", "postgres://invalid:invalid@127.0.0.1:1/unreachable")
    .env(
      "MYOXUS__DATABASE__URL",
      "postgres://invalid:invalid@127.0.0.1:1/unreachable",
    )
    .env("RUST_LOG", "warn")
    .arg("--json")
    .args(["backup", "verify"])
    .arg(&checkpoint_dir)
    .output()
    .context("run offline backup verify")?;
  ensure!(
    verify_out.status.success(),
    "offline backup verify failed: {}",
    String::from_utf8_lossy(&verify_out.stderr)
  );
  let verify_json: Value = serde_json::from_slice(&verify_out.stdout).context("parse verify JSON")?;
  ensure!(verify_json["status"] == "ok");
  ensure!(verify_json["schema_version"] == 2);
  ensure!(verify_json["storage_object_count"] == 5);

  // 5. Prepare isolated empty restore targets.
  let dst_storage = work.path().join("dst-storage");
  let dst_branding = work.path().join("dst-branding");
  let dst_templates = work.path().join("dst-templates");
  fs::create_dir_all(&dst_storage)?;
  fs::create_dir_all(&dst_branding)?;
  fs::create_dir_all(&dst_templates)?;

  let run_restore = |extra_args: &[&str]| -> Result<std::process::Output> {
    let mut cmd = support::cli_command();
    cmd
      .env("PATH", &pg_path)
      .env("RUN_MODE", "development")
      .env_remove("DATABASE_URL")
      .env_remove("MYOXUS__DATABASE__URL")
      .env("MYOXUS__STORAGE__BACKEND", "local")
      .env("MYOXUS__STORAGE__ROOT", &dst_storage)
      .env("MYOXUS__BRANDING__STYLE_DIR", &dst_branding)
      .env("MYOXUS__TEMPLATES__ROOT_DIR", &dst_templates)
      .env("RUST_LOG", "warn")
      .arg("--database-url-file")
      .arg(&dst_url_file)
      .arg("--json")
      .args(["backup", "restore"])
      .arg(&checkpoint_dir)
      .args(extra_args);
    cmd.output().context("run backup restore")
  };

  // 6. Tamper detection: flip 1 byte in dump.sql -> verify & restore fail before mutating target.
  let dump_path = checkpoint_dir.join("dump.sql");
  let mut dump_bytes = fs::read(&dump_path)?;
  dump_bytes[0] ^= 0x01;
  fs::write(&dump_path, &dump_bytes)?;
  ensure!(
    !run_restore(&[])?.status.success(),
    "tampered dump.sql must fail restore"
  );
  dump_bytes[0] ^= 0x01;
  fs::write(&dump_path, &dump_bytes)?;

  // Flip 1 byte in a stored object -> restore must fail before mutating target DB.
  let staged_obj = checkpoint_dir.join("storage").join(&avatar_rel);
  let mut obj_bytes = fs::read(&staged_obj)?;
  obj_bytes[0] ^= 0xFF;
  fs::write(&staged_obj, &obj_bytes)?;
  ensure!(!run_restore(&[])?.status.success(), "tampered object must fail restore");
  obj_bytes[0] ^= 0xFF;
  fs::write(&staged_obj, &obj_bytes)?;

  // Unlisted extra file -> verify & restore must fail closed.
  let extra_file = checkpoint_dir.join("storage/extra-unlisted.bin");
  fs::write(&extra_file, b"unlisted")?;
  ensure!(
    !run_restore(&[])?.status.success(),
    "unlisted extra file must fail restore"
  );
  fs::remove_file(&extra_file)?;

  // Confirm target DB is still 100% untouched (0 tables) after all rejected restore attempts.
  let dst_check_pool = PgPoolOptions::new().max_connections(1).connect(&dst_url).await?;
  let tables_before: i64 = sqlx::query_scalar("SELECT COUNT(*)::BIGINT FROM pg_tables WHERE schemaname = 'public'")
    .fetch_one(&dst_check_pool)
    .await?;
  ensure!(
    tables_before == 0,
    "failed tamper restores must not mutate target DB (found {tables_before} tables)"
  );
  dst_check_pool.close().await;

  // 7. Non-empty target storage must be refused without --force.
  let pre_existing = dst_storage.join("avatars/preexisting.png");
  fs::create_dir_all(pre_existing.parent().unwrap())?;
  fs::write(&pre_existing, b"existing")?;
  let non_empty_storage = run_restore(&[])?;
  ensure!(
    !non_empty_storage.status.success(),
    "restore into non-empty storage without --force must fail"
  );
  fs::remove_file(&pre_existing)?;

  // 8. Execute full clean restore into empty targets.
  let restore_out = run_restore(&[])?;
  ensure!(
    restore_out.status.success(),
    "backup restore failed:\nstdout: {}\nstderr: {}",
    String::from_utf8_lossy(&restore_out.stdout),
    String::from_utf8_lossy(&restore_out.stderr)
  );

  // 9. Assert full database, object-storage, branding, and template parity.
  let dst_pool = PgPoolOptions::new().max_connections(2).connect(&dst_url).await?;
  let restored_ws_name: String = sqlx::query_scalar("SELECT name FROM workspaces WHERE id = $1")
    .bind(ws_id)
    .fetch_one(&dst_pool)
    .await?;
  ensure!(restored_ws_name == "Backup Checkpoint Workspace");

  let restored_blob_size: i64 = sqlx::query_scalar("SELECT size FROM blobs WHERE workspace_id = $1 AND key = $2")
    .bind(ws_id)
    .bind(&blob_key)
    .fetch_one(&dst_pool)
    .await?;
  ensure!(restored_blob_size == blob_payload.len() as i64);
  dst_pool.close().await;

  ensure!(fs::read(dst_storage.join(&ws_obj_rel))? == blob_payload);
  ensure!(fs::read(dst_storage.join(&avatar_rel))? == b"png-avatar-bytes");
  ensure!(fs::read(dst_storage.join(&copilot_rel))? == b"copilot-output-bytes");
  ensure!(fs::read(dst_storage.join(font_rel))? == b"ttf-font-bytes");
  ensure!(fs::read(dst_storage.join(pdf_brand_rel))? == b"pdf-brand-png-bytes");
  ensure!(!dst_storage.join("startup-probe/probe.txt").exists());
  ensure!(fs::read(dst_branding.join("logo.svg"))? == b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>");
  ensure!(fs::read(dst_templates.join("operator/custom.yaml"))? == b"title: Operator Custom Template\n");

  #[cfg(unix)]
  {
    use std::os::unix::fs::PermissionsExt;
    let restored_logo_mode = fs::metadata(dst_branding.join("logo.svg"))?.permissions().mode() & 0o777;
    let restored_tpl_mode = fs::metadata(dst_templates.join("operator/custom.yaml"))?
      .permissions()
      .mode()
      & 0o777;
    ensure!(
      restored_logo_mode == 0o644,
      "expected 0644, got {:o}",
      restored_logo_mode
    );
    ensure!(restored_tpl_mode == 0o640, "expected 0640, got {:o}", restored_tpl_mode);
  }

  // 10. Non-empty target DB must be refused without --force.
  let repeat_no_force = run_restore(&[])?;
  ensure!(
    !repeat_no_force.status.success(),
    "restore into populated DB without --force must fail"
  );

  Ok(())
}

fn sha256_hex(bytes: &[u8]) -> String {
  hex::encode(Sha256::digest(bytes))
}

fn decode_yjs_body(payload: &[u8]) -> Result<String> {
  let doc = Doc::new();
  let update = Update::decode_v1(payload).context("decode Yjs v1 update")?;
  {
    let mut txn = doc.transact_mut();
    txn.apply_update(update).context("apply Yjs update")?;
  }
  let text = doc.get_or_insert_text("body");
  let txn = doc.transact();
  Ok(text.get_string(&txn))
}

/// Automated CI Backup → Destroy → Restore functional drill (V1P2-06).
///
/// Seeds a workspace with every critical artifact family (Yjs document +
/// history, attachment blob, Copilot output file, uploaded PDF font, branding
/// assets across both `style_static` and `pdf_blob`, and a Database row),
/// creates and verifies a schema v2 checkpoint, destroys the isolated database
/// and storage/branding/templates roots, restores from the checkpoint, boots
/// migrations and infrastructure stores against the restored target, and proves
/// 100% readback and authoritative reference-inventory parity.
#[tokio::test]
async fn backup_destroy_restore_functional_drill() -> Result<()> {
  let base_url = database_url();
  let admin_pool = PgPoolOptions::new()
    .max_connections(2)
    .connect(&base_url)
    .await
    .context("connect isolated admin test DB")?;

  let tag = Uuid::new_v4().simple().to_string();
  let drill_db = format!("myoxus_drill_{}", &tag[..12]);
  create_isolated_database(&admin_pool, &drill_db).await?;

  let outcome = run_destroy_restore_drill(&admin_pool, &base_url, &drill_db).await;
  let drop_res = drop_isolated_database(&admin_pool, &drill_db).await;
  outcome?;
  drop_res?;
  Ok(())
}

async fn run_destroy_restore_drill(admin_pool: &sqlx::PgPool, base_url: &str, drill_db: &str) -> Result<()> {
  let drill_url = replace_db_name(base_url, drill_db)?;
  let work = tempfile::tempdir().context("drill workdir")?;
  let pg_path = ensure_pg_client_tools_on_path(&work.path().join("pg-bin"))?;
  let db_url_file = write_url_file(work.path(), "drill-db.url", &drill_url)?;

  let storage_root = work.path().join("storage");
  let branding_dir = work.path().join("branding");
  let templates_dir = work.path().join("templates");
  fs::create_dir_all(&storage_root)?;
  fs::create_dir_all(&branding_dir)?;
  fs::create_dir_all(&templates_dir)?;

  // -------------------------------------------------------------------------
  // Phase 1: Seed complete multi-artifact workspace on the isolated source DB.
  // -------------------------------------------------------------------------
  let pool = PgPoolOptions::new().max_connections(2).connect(&drill_url).await?;
  myoxus_infrastructure::migrations::run(&pool).await?;

  let user_id = Uuid::new_v4();
  let ws_id = Uuid::new_v4();
  let doc_id = Uuid::new_v4();
  let doc_external_id = format!("drill-doc-{}", Uuid::new_v4().simple());
  let blob_key = format!("drill-attachment-{}.bin", Uuid::new_v4().simple());
  let blob_bytes = b"drill-attachment-binary-payload-0123456789";

  // 1a. User + Workspace + Membership.
  sqlx::query(
    "INSERT INTO users (id, email, name, status, email_verified_at)
     VALUES ($1, $2, 'Drill Owner', 'active', now())",
  )
  .bind(user_id)
  .bind(format!("drill-owner-{}@example.test", Uuid::new_v4().simple()))
  .execute(&pool)
  .await?;

  sqlx::query("INSERT INTO workspaces (id, name) VALUES ($1, 'Restore Drill Workspace')")
    .bind(ws_id)
    .execute(&pool)
    .await?;

  sqlx::query(
    "INSERT INTO workspace_memberships (workspace_id, user_id, role, status)
     VALUES ($1, $2, 'Owner', 'Accepted')",
  )
  .bind(ws_id)
  .bind(user_id)
  .execute(&pool)
  .await?;

  // 1b. Yjs document + history snapshot (v1 history + v2 current state).
  let ydoc = Doc::new();
  let ytext = ydoc.get_or_insert_text("body");
  let history_v1_bytes = {
    let mut txn = ydoc.transact_mut();
    ytext.insert(&mut txn, 0, "Drill Yjs Body v1");
    txn.encode_state_as_update_v1(&StateVector::default())
  };
  let current_v2_bytes = {
    let mut txn = ydoc.transact_mut();
    ytext.insert(&mut txn, 17, " + v2");
    txn.encode_state_as_update_v1(&StateVector::default())
  };

  sqlx::query(
    "INSERT INTO docs (id, workspace_id, external_id, title, created_by, updated_by)
     VALUES ($1, $2, $3, 'Drill Yjs Document', $4, $4)",
  )
  .bind(doc_id)
  .bind(ws_id)
  .bind(&doc_external_id)
  .bind(user_id)
  .execute(&pool)
  .await?;

  sqlx::query(
    "INSERT INTO doc_snapshots (doc_id, workspace_id, payload, last_sequence)
     VALUES ($1, $2, $3, 2)",
  )
  .bind(doc_id)
  .bind(ws_id)
  .bind(&current_v2_bytes)
  .execute(&pool)
  .await?;

  sqlx::query(
    "INSERT INTO doc_updates (doc_id, workspace_id, payload, sequence)
     VALUES ($1, $2, $3, 1), ($1, $2, $4, 2)",
  )
  .bind(doc_id)
  .bind(ws_id)
  .bind(&history_v1_bytes)
  .bind(&current_v2_bytes)
  .execute(&pool)
  .await?;

  sqlx::query(
    "INSERT INTO doc_histories (doc_id, workspace_id, snapshot, origin, actor_id)
     VALUES ($1, $2, $3, 'manual', $4)",
  )
  .bind(doc_id)
  .bind(ws_id)
  .bind(&history_v1_bytes)
  .bind(user_id)
  .execute(&pool)
  .await?;

  // 1c. Attachment blob (DB row + doc reference + object storage bytes).
  sqlx::query(
    "INSERT INTO blobs (workspace_id, key, size, mime, status)
     VALUES ($1, $2, $3, 'application/octet-stream', 'completed')",
  )
  .bind(ws_id)
  .bind(&blob_key)
  .bind(blob_bytes.len() as i64)
  .execute(&pool)
  .await?;

  let ws_blob_obj_key = format!("{ws_id}/{blob_key}");

  sqlx::query(
    "INSERT INTO document_blob_usage (workspace_id, doc_id, keys, dirty)
     VALUES ($1, $2, ARRAY[$3], false)
     ON CONFLICT (workspace_id, doc_id) DO UPDATE SET keys = EXCLUDED.keys, dirty = false",
  )
  .bind(ws_id)
  .bind(doc_id)
  .bind(&ws_blob_obj_key)
  .execute(&pool)
  .await?;

  // 1d. Copilot generated file (`copilot-output/...` + copilot_sessions/messages).
  let copilot_session_id = Uuid::new_v4();
  let copilot_message_id = Uuid::new_v4();
  let copilot_file_id = format!("report-{}.txt", Uuid::new_v4().simple());
  let copilot_obj_key = format!("copilot-output/{ws_id}/{user_id}/{copilot_file_id}");
  let copilot_bytes = b"copilot-generated-restore-drill-report";

  sqlx::query(
    "INSERT INTO copilot_sessions (id, user_id, workspace_id, title, model)
     VALUES ($1, $2, $3, 'Drill Copilot Session', 'test-model')",
  )
  .bind(copilot_session_id)
  .bind(user_id)
  .bind(ws_id)
  .execute(&pool)
  .await?;

  let copilot_content = serde_json::json!({
    "text": "Generated attachment",
    "__attachmentRefs": [{ "blobKey": copilot_obj_key, "name": copilot_file_id }]
  });
  sqlx::query(
    "INSERT INTO copilot_messages (id, session_id, role, content)
     VALUES ($1, $2, 'assistant', $3)",
  )
  .bind(copilot_message_id)
  .bind(copilot_session_id)
  .bind(&copilot_content)
  .execute(&pool)
  .await?;

  // 1e. Uploaded PDF font (`pdf_fonts` + `pdf-fonts/...` object bytes).
  let font_id = Uuid::new_v4();
  let font_obj_key = format!("pdf-fonts/drill-sans-{}.ttf", Uuid::new_v4().simple());
  let font_bytes = b"\x00\x01\x00\x00drill-ttf-font-bytes";
  sqlx::query(
    "INSERT INTO pdf_fonts (id, family_name, style, weight, blob_key, sha256, license, license_status, uploaded_by)
     VALUES ($1, 'DrillSans', 'normal', 400, $2, $3, 'OFL-1.1', 'approved', $4)",
  )
  .bind(font_id)
  .bind(&font_obj_key)
  .bind(sha256_hex(font_bytes))
  .bind(user_id)
  .execute(&pool)
  .await?;

  // 1f. Branding assets (`style_static` local file + `pdf_blob` object bytes).
  let style_brand_id = Uuid::new_v4();
  let style_brand_filename = "drill-logo.svg";
  let style_brand_bytes = b"<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 16 16\"/>";
  sqlx::query(
    "INSERT INTO brand_assets
       (id, scope, workspace_id, slot, variant, quality_class, storage_kind, storage_key, public_path, mime, sha256, byte_size, created_by)
     VALUES
       ($1, 'global', NULL, 'logo', 'large', 'web', 'style_static', $2, '/style/drill-logo.svg', 'image/svg+xml', $3, $4, $5)",
  )
  .bind(style_brand_id)
  .bind(style_brand_filename)
  .bind(sha256_hex(style_brand_bytes))
  .bind(style_brand_bytes.len() as i64)
  .bind(user_id)
  .execute(&pool)
  .await?;

  let pdf_brand_id = Uuid::new_v4();
  let pdf_brand_obj_key = format!("pdf-brand/{ws_id}/drill-print-mark.png");
  let pdf_brand_bytes = b"\x89PNG\r\n\x1a\ndrill-print-brand-mark";
  sqlx::query(
    "INSERT INTO brand_assets
       (id, scope, workspace_id, slot, variant, quality_class, storage_kind, storage_key, public_path, mime, sha256, byte_size, created_by)
     VALUES
       ($1, 'workspace', $2, 'logo', 'default', 'print', 'pdf_blob', $3, NULL, 'image/png', $4, $5, $6)",
  )
  .bind(pdf_brand_id)
  .bind(ws_id)
  .bind(&pdf_brand_obj_key)
  .bind(sha256_hex(pdf_brand_bytes))
  .bind(pdf_brand_bytes.len() as i64)
  .bind(user_id)
  .execute(&pool)
  .await?;

  // 1g. Server-backed Database + fields + row + cell values.
  let db_id = Uuid::new_v4();
  let title_field_id = Uuid::new_v4();
  let notes_field_id = Uuid::new_v4();
  let row_id = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO workspace_databases (id, workspace_id, title, description, created_by, updated_by)
     VALUES ($1, $2, 'Drill Tracker DB', 'Restore parity board', $3, $3)",
  )
  .bind(db_id)
  .bind(ws_id)
  .bind(user_id)
  .execute(&pool)
  .await?;

  sqlx::query(
    "INSERT INTO workspace_database_fields (id, database_id, name, field_type, config_json, position, required)
     VALUES
       ($1, $3, 'Title', 'title', '{\"kind\":\"title\"}'::jsonb, 0, true),
       ($2, $3, 'Notes', 'text', '{\"kind\":\"text\",\"multiline\":true}'::jsonb, 1, false)",
  )
  .bind(title_field_id)
  .bind(notes_field_id)
  .bind(db_id)
  .execute(&pool)
  .await?;

  sqlx::query(
    "INSERT INTO workspace_database_rows (id, database_id, title, position, created_by, updated_by)
     VALUES ($1, $2, 'Verify DR Recovery', 0, $3, $3)",
  )
  .bind(row_id)
  .bind(db_id)
  .bind(user_id)
  .execute(&pool)
  .await?;

  sqlx::query(
    "INSERT INTO workspace_database_cell_values (row_id, field_id, database_id, value_json, updated_by)
     VALUES ($1, $2, $3, '\"Full restore drill parity confirmed\"'::jsonb, $4)",
  )
  .bind(row_id)
  .bind(notes_field_id)
  .bind(db_id)
  .bind(user_id)
  .execute(&pool)
  .await?;

  pool.close().await;

  // Write object-storage files + local style_static + local template fixture.
  for (rel, data) in [
    (ws_blob_obj_key.as_str(), blob_bytes.as_slice()),
    (copilot_obj_key.as_str(), copilot_bytes.as_slice()),
    (font_obj_key.as_str(), font_bytes.as_slice()),
    (pdf_brand_obj_key.as_str(), pdf_brand_bytes.as_slice()),
  ] {
    let path = storage_root.join(rel);
    fs::create_dir_all(path.parent().context("storage parent")?)?;
    fs::write(&path, data)?;
  }
  fs::write(branding_dir.join(style_brand_filename), style_brand_bytes)?;
  fs::create_dir_all(templates_dir.join("drill"))?;
  fs::write(templates_dir.join("drill/notice.md"), b"# Drill Template\n")?;

  // -------------------------------------------------------------------------
  // Phase 2: Create & offline-verify schema v2 checkpoint.
  // -------------------------------------------------------------------------
  let checkpoint_dir = work.path().join("drill-checkpoint");
  let create_out = support::cli_command()
    .env("PATH", &pg_path)
    .env("RUN_MODE", "development")
    .env_remove("DATABASE_URL")
    .env_remove("MYOXUS__DATABASE__URL")
    .env("MYOXUS__STORAGE__BACKEND", "local")
    .env("MYOXUS__STORAGE__ROOT", &storage_root)
    .env("MYOXUS__BRANDING__STYLE_DIR", &branding_dir)
    .env("MYOXUS__TEMPLATES__ROOT_DIR", &templates_dir)
    .env("RUST_LOG", "warn")
    .arg("--database-url-file")
    .arg(&db_url_file)
    .arg("--json")
    .args(["backup", "create", "--output"])
    .arg(&checkpoint_dir)
    .output()
    .context("drill backup create")?;
  ensure!(
    create_out.status.success(),
    "drill backup create failed:\nstdout: {}\nstderr: {}",
    String::from_utf8_lossy(&create_out.stdout),
    String::from_utf8_lossy(&create_out.stderr)
  );

  let verify_out = support::cli_command()
    .env("RUN_MODE", "production")
    .env("DATABASE_URL", "postgres://invalid:invalid@127.0.0.1:1/offline")
    .env(
      "MYOXUS__DATABASE__URL",
      "postgres://invalid:invalid@127.0.0.1:1/offline",
    )
    .env("RUST_LOG", "warn")
    .arg("--json")
    .args(["backup", "verify"])
    .arg(&checkpoint_dir)
    .output()
    .context("drill offline backup verify")?;
  ensure!(
    verify_out.status.success(),
    "drill backup verify failed: {}",
    String::from_utf8_lossy(&verify_out.stderr)
  );

  // -------------------------------------------------------------------------
  // Phase 3: DESTROY database, storage root, branding dir, and templates dir.
  // -------------------------------------------------------------------------
  drop_isolated_database(admin_pool, drill_db).await?;
  create_isolated_database(admin_pool, drill_db).await?;
  fs::remove_dir_all(&storage_root)?;
  fs::remove_dir_all(&branding_dir)?;
  fs::remove_dir_all(&templates_dir)?;
  fs::create_dir_all(&storage_root)?;
  fs::create_dir_all(&branding_dir)?;
  fs::create_dir_all(&templates_dir)?;

  // -------------------------------------------------------------------------
  // Phase 4: Restore from checkpoint into the freshly destroyed empty target.
  // -------------------------------------------------------------------------
  let restore_out = support::cli_command()
    .env("PATH", &pg_path)
    .env("RUN_MODE", "development")
    .env_remove("DATABASE_URL")
    .env_remove("MYOXUS__DATABASE__URL")
    .env("MYOXUS__STORAGE__BACKEND", "local")
    .env("MYOXUS__STORAGE__ROOT", &storage_root)
    .env("MYOXUS__BRANDING__STYLE_DIR", &branding_dir)
    .env("MYOXUS__TEMPLATES__ROOT_DIR", &templates_dir)
    .env("RUST_LOG", "warn")
    .arg("--database-url-file")
    .arg(&db_url_file)
    .arg("--json")
    .args(["backup", "restore"])
    .arg(&checkpoint_dir)
    .output()
    .context("drill backup restore")?;
  ensure!(
    restore_out.status.success(),
    "drill backup restore failed:\nstdout: {}\nstderr: {}",
    String::from_utf8_lossy(&restore_out.stdout),
    String::from_utf8_lossy(&restore_out.stderr)
  );

  // -------------------------------------------------------------------------
  // Phase 5: Boot migrations + storage + reference inventory & assert parity.
  // -------------------------------------------------------------------------
  let restored_pool = PgPoolOptions::new().max_connections(2).connect(&drill_url).await?;
  myoxus_infrastructure::migrations::run(&restored_pool)
    .await
    .context("migrations::run must succeed cleanly on restored target")?;

  let storage = StorageAdapter::new_fs(storage_root.to_str().context("utf8 restored storage root")?)
    .context("boot StorageAdapter against restored storage root")?;

  // 5a. Yjs document + history readback parity.
  let (restored_title, restored_snapshot): (String, Vec<u8>) = sqlx::query_as(
    "SELECT d.title, s.payload
     FROM docs d
     JOIN doc_snapshots s ON s.doc_id = d.id
     WHERE d.id = $1 AND d.workspace_id = $2",
  )
  .bind(doc_id)
  .bind(ws_id)
  .fetch_one(&restored_pool)
  .await?;
  ensure!(restored_title == "Drill Yjs Document");
  ensure!(decode_yjs_body(&restored_snapshot)? == "Drill Yjs Body v1 + v2");

  let restored_history: Vec<u8> = sqlx::query_scalar(
    "SELECT snapshot FROM doc_histories WHERE doc_id = $1 AND workspace_id = $2 ORDER BY id DESC LIMIT 1",
  )
  .bind(doc_id)
  .bind(ws_id)
  .fetch_one(&restored_pool)
  .await?;
  ensure!(decode_yjs_body(&restored_history)? == "Drill Yjs Body v1");

  // 5b. Attachment blob parity.
  let restored_blob = storage
    .read_blob(&ws_blob_obj_key)
    .await
    .context("read restored blob")?;
  ensure!(restored_blob.data.as_ref() == blob_bytes);

  // 5c. Copilot generated file parity.
  let restored_copilot = storage
    .read_blob(&copilot_obj_key)
    .await
    .context("read restored copilot output")?;
  ensure!(restored_copilot.data.as_ref() == copilot_bytes);
  let restored_msg_content: Value = sqlx::query_scalar("SELECT content FROM copilot_messages WHERE id = $1")
    .bind(copilot_message_id)
    .fetch_one(&restored_pool)
    .await?;
  ensure!(restored_msg_content["__attachmentRefs"][0]["blobKey"] == copilot_obj_key);

  // 5d. Uploaded PDF font parity.
  let restored_font = storage
    .read_blob(&font_obj_key)
    .await
    .context("read restored pdf font")?;
  ensure!(restored_font.data.as_ref() == font_bytes);
  let restored_font_family: String =
    sqlx::query_scalar("SELECT family_name FROM pdf_fonts WHERE id = $1 AND blob_key = $2")
      .bind(font_id)
      .bind(&font_obj_key)
      .fetch_one(&restored_pool)
      .await?;
  ensure!(restored_font_family == "DrillSans");

  // 5e. Branding assets parity (both style_static local file and pdf_blob object).
  ensure!(fs::read(branding_dir.join(style_brand_filename))? == style_brand_bytes);
  let restored_pdf_brand = storage
    .read_blob(&pdf_brand_obj_key)
    .await
    .context("read restored pdf brand asset")?;
  ensure!(restored_pdf_brand.data.as_ref() == pdf_brand_bytes);
  let restored_brand_count: i64 = sqlx::query_scalar("SELECT COUNT(*)::BIGINT FROM brand_assets WHERE id IN ($1, $2)")
    .bind(style_brand_id)
    .bind(pdf_brand_id)
    .fetch_one(&restored_pool)
    .await?;
  ensure!(restored_brand_count == 2);

  // 5f. Server-backed Database row & cell parity.
  let (restored_row_title, restored_cell_val): (String, Value) = sqlx::query_as(
    "SELECT r.title, c.value_json
     FROM workspace_database_rows r
     JOIN workspace_database_cell_values c ON c.row_id = r.id
     WHERE r.id = $1 AND r.database_id = $2 AND c.field_id = $3",
  )
  .bind(row_id)
  .bind(db_id)
  .bind(notes_field_id)
  .fetch_one(&restored_pool)
  .await?;
  ensure!(restored_row_title == "Verify DR Recovery");
  ensure!(restored_cell_val == Value::String("Full restore drill parity confirmed".to_string()));

  // 5g. Local operator template parity.
  ensure!(fs::read(templates_dir.join("drill/notice.md"))? == b"# Drill Template\n");

  // 5h. Authoritative Blob Reference Inventory confirms all 4 restored objects are live/referenced.
  let inventory = SqlxBlobReferenceInventory::new(restored_pool.clone());
  let snapshot = inventory
    .collect_global_references("copilot/")
    .await
    .context("collect global blob references on restored target")?;
  ensure!(
    snapshot.workspace_usage_fence_ready,
    "restored workspace document_blob_usage fence must be ready"
  );
  for live_key in [&ws_blob_obj_key, &copilot_obj_key, &font_obj_key, &pdf_brand_obj_key] {
    let (_, status) = snapshot.classify_key(live_key, "copilot/");
    ensure!(
      status == StorageKeyReferenceStatus::Referenced,
      "restored object '{live_key}' should be classified Referenced, got {status:?}"
    );
  }

  restored_pool.close().await;
  Ok(())
}
