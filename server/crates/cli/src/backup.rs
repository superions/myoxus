// SPDX-License-Identifier: AGPL-3.0-or-later
//! `backup` subcommand — complete, SHA-256-verified full checkpoints (`create`,
//! `verify`, and `restore`).
//!
//! A schema v2 checkpoint directory is published atomically via sibling temp
//! staging + rename with owner-only permissions (`0700` dirs / `0600` files on
//! Unix) and contains:
//! - `manifest.json`            — schema v2 metadata, migration head, per-namespace
//!                                counts/bytes, and exact SHA-256 checksums for
//!                                every file in the checkpoint
//! - `dump.sql`                 — plain-text `pg_dump --clean --if-exists` output
//! - `storage/<object-key>`     — complete `BlobStoragePort` object tree
//!                                (excluding ephemeral `startup-probe/`)
//! - `branding/style_static/…`  — local filesystem `branding.style_dir` assets
//! - `templates/…`              — local operator `templates.root_dir` files
//!
//! Checkpoints are point-in-time consistent under maintenance/write quiesce.
//! `backup verify` runs completely offline (before PostgreSQL connection) and
//! fails closed on any missing, corrupted, symlinked, or unlisted extra file.
//! `backup restore` always verifies the checkpoint before mutating any target.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use anyhow::{Context, bail, ensure};
use chrono::Utc;
use clap::{Args, Subcommand};
use myoxus_application::ports::blob::StorageObjectNamespace;
use myoxus_application::ports::{BlobListRequest, BlobPathWriteRequest, BlobStoragePort};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tracing::{info, instrument, warn};
use uuid::Uuid;

use crate::output::print_json;
use crate::services::{BackupRuntime, Services};

/// Current canonical backup manifest schema version.
pub const MANIFEST_SCHEMA_VERSION: u32 = 2;

/// Minimum supported baseline migration version (`1000_myoxus_schema_baseline.sql`).
const BASELINE_MIGRATION_VERSION: i64 = 1000;

/// Streaming buffer size for SHA-256 hashing and local file copies (256 KiB).
const STREAM_BUFFER_BYTES: usize = 256 * 1024;

/// Maximum objects fetched per `list_prefix` page while capturing/checking storage.
const STORAGE_LIST_PAGE_SIZE: usize = 500;

const MANIFEST_FILENAME: &str = "manifest.json";
const DUMP_FILENAME: &str = "dump.sql";
const STORAGE_SUBDIR: &str = "storage";
const BRANDING_STYLE_STATIC_SUBDIR: &str = "branding/style_static";
const TEMPLATES_SUBDIR: &str = "templates";

// ---------------------------------------------------------------------------
// Subcommand definitions
// ---------------------------------------------------------------------------

/// Subcommands for `backup`.
#[derive(Subcommand)]
pub enum BackupCommand {
  /// Create a complete, SHA-256-verified DB + object-storage + local-asset checkpoint.
  Create(BackupCreateArgs),
  /// Verify and restore a complete checkpoint into PostgreSQL, object storage, and local asset dirs.
  Restore(BackupRestoreArgs),
  /// Verify checkpoint integrity offline (SHA-256 checksums, schema v2, no extra/missing files).
  Verify(BackupVerifyArgs),
}

/// Arguments for `backup create`.
#[derive(Args, Debug)]
pub struct BackupCreateArgs {
  /// Output checkpoint directory path (must not exist or must be empty).
  #[arg(long, short = 'o', default_value = "./myoxus-backup")]
  pub output: PathBuf,
}

/// Arguments for `backup restore`.
#[derive(Args, Debug)]
pub struct BackupRestoreArgs {
  /// Path to the checkpoint directory.
  pub path: PathBuf,

  /// Proceed even if target database/storage/directories are non-empty or versions differ.
  #[arg(long)]
  pub force: bool,
}

/// Arguments for `backup verify`.
#[derive(Args, Debug)]
pub struct BackupVerifyArgs {
  /// Path to the checkpoint directory.
  pub path: PathBuf,

  /// Allow legacy schema v1 (database-only, unchecksummed) checkpoints during migration.
  #[arg(long)]
  pub legacy_db_only: bool,
}

// ---------------------------------------------------------------------------
// Manifest types
// ---------------------------------------------------------------------------

/// Schema v2 backup manifest written to `manifest.json` inside the checkpoint.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupManifest {
  /// Manifest schema version (must be `2`).
  pub schema_version: u32,
  /// RFC-3339 UTC timestamp when the checkpoint was created.
  pub timestamp: String,
  /// Myoxus server/CLI version (`CARGO_PKG_VERSION`).
  pub myoxus_version: String,
  /// Highest applied `_sqlx_migrations` version at backup time.
  pub schema_head_migration: Option<i64>,
  /// PostgreSQL server version string (`SELECT version()`).
  pub db_version: String,
  /// Active non-deleted workspace count at backup time.
  pub workspace_count: i64,
  /// Completed blob row count at backup time.
  pub blob_count: i64,
  /// Completed blob metadata size sum in bytes at backup time.
  pub total_bytes: i64,
  /// Checksummed PostgreSQL SQL dump (`dump.sql`).
  pub dump: ManifestFileEntry,
  /// Deterministic per-namespace object counts and byte sums captured in `storage/`.
  pub storage_namespaces: BTreeMap<String, NamespaceBackupStats>,
  /// Every object streamed from `BlobStoragePort` (excluding `startup-probe/`).
  pub storage_objects: Vec<StorageObjectEntry>,
  /// Every local file captured from `branding.style_dir` under `branding/style_static/`.
  pub branding_style_static_files: Vec<LocalFileEntry>,
  /// Every local file captured from `templates.root_dir` under `templates/`.
  pub template_files: Vec<LocalFileEntry>,
}

/// Checksummed checkpoint file entry (used for `dump.sql`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ManifestFileEntry {
  /// Relative path inside the checkpoint directory.
  pub path: String,
  /// Exact byte length of the file.
  pub size_bytes: u64,
  /// Lowercase hex SHA-256 digest.
  pub sha256: String,
}

/// Aggregate object count and byte total for one storage namespace.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NamespaceBackupStats {
  pub object_count: u64,
  pub total_bytes: u64,
}

/// Checksummed object-storage entry captured inside `storage/<key>`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StorageObjectEntry {
  /// Exact relative object key inside `BlobStoragePort`.
  pub key: String,
  /// Relative path inside the checkpoint directory (`storage/<key>`).
  pub path: String,
  /// Canonical `StorageObjectNamespace` snake_case identifier.
  pub namespace: String,
  /// Exact byte length of the captured object.
  pub size_bytes: u64,
  /// Lowercase hex SHA-256 digest.
  pub sha256: String,
  /// Stored MIME content type when reported by the backend.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub content_type: Option<String>,
}

/// Checksummed local filesystem asset entry (`branding/style_static` or `templates`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LocalFileEntry {
  /// Relative path inside the source/target local directory.
  pub relative_path: String,
  /// Relative path inside the checkpoint directory.
  pub path: String,
  /// Exact byte length of the captured file.
  pub size_bytes: u64,
  /// Lowercase hex SHA-256 digest.
  pub sha256: String,
  /// Original Unix permission bits (`mode & 0o777`) restored on target writes.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub unix_mode: Option<u32>,
}

/// Legacy schema v1 manifest shape (database-only, pre-V1P2-05).
#[derive(Debug, Deserialize)]
struct LegacyManifestV1 {
  timestamp: String,
  #[allow(dead_code)]
  db_version: String,
  workspace_count: i64,
  blob_count: i64,
  total_bytes: i64,
  myoxus_version: String,
}

#[derive(Debug, Serialize)]
struct BackupSummaryOutput {
  status: &'static str,
  schema_version: u32,
  checkpoint_dir: String,
  timestamp: String,
  myoxus_version: String,
  schema_head_migration: Option<i64>,
  workspace_count: i64,
  blob_count: i64,
  total_bytes: i64,
  dump_size_bytes: u64,
  dump_sha256: String,
  storage_object_count: usize,
  storage_total_bytes: u64,
  storage_namespaces: BTreeMap<String, NamespaceBackupStats>,
  branding_file_count: usize,
  template_file_count: usize,
}

#[derive(Debug, Serialize)]
struct LegacyVerifyOutput {
  status: &'static str,
  schema_version: u32,
  legacy_db_only: bool,
  timestamp: String,
  myoxus_version: String,
  workspace_count: i64,
  blob_count: i64,
  total_bytes: i64,
  dump_size_bytes: u64,
}

// ---------------------------------------------------------------------------
// Dispatch
// ---------------------------------------------------------------------------

/// Offline entry point for `myoxus-cli backup verify`.
///
/// Dispatched in `main.rs` before PostgreSQL or runtime server configuration
/// loading so operators can validate checkpoints during disaster recovery even
/// when no database is reachable.
#[instrument(skip_all, fields(backup_dir = %args.path.display(), legacy_db_only = args.legacy_db_only))]
pub fn verify_offline(args: &BackupVerifyArgs, json: bool) -> anyhow::Result<()> {
  let backup_dir = &args.path;
  info!("backup.verify.start");

  let manifest_path = backup_dir.join(MANIFEST_FILENAME);
  ensure_regular_non_symlink(&manifest_path, MANIFEST_FILENAME)?;

  let raw_json =
    fs::read_to_string(&manifest_path).with_context(|| format!("cannot read {}", manifest_path.display()))?;
  let raw_value: serde_json::Value =
    serde_json::from_str(&raw_json).with_context(|| format!("cannot parse {}", manifest_path.display()))?;

  match raw_value.get("schema_version").and_then(serde_json::Value::as_u64) {
    None | Some(1) => {
      if !args.legacy_db_only {
        bail!(
          "backup manifest in {} uses legacy schema v1 (database-only, no SHA-256 checksums or object storage). \
           Create a fresh schema v2 checkpoint with `myoxus-cli backup create`, or pass `--legacy-db-only` \
           for legacy database-only size inspection.",
          backup_dir.display()
        );
      }
      return verify_legacy_v1(backup_dir, raw_value, json);
    }
    Some(version) if version != u64::from(MANIFEST_SCHEMA_VERSION) => {
      bail!(
        "unsupported backup manifest schema_version {version} in {} (expected {MANIFEST_SCHEMA_VERSION})",
        backup_dir.display()
      );
    }
    Some(_) => {}
  }

  let manifest = verify_v2_checkpoint(backup_dir)?;
  let storage_total_bytes: u64 = manifest.storage_objects.iter().map(|entry| entry.size_bytes).sum();

  let output = BackupSummaryOutput {
    status: "ok",
    schema_version: manifest.schema_version,
    checkpoint_dir: backup_dir.display().to_string(),
    timestamp: manifest.timestamp.clone(),
    myoxus_version: manifest.myoxus_version.clone(),
    schema_head_migration: manifest.schema_head_migration,
    workspace_count: manifest.workspace_count,
    blob_count: manifest.blob_count,
    total_bytes: manifest.total_bytes,
    dump_size_bytes: manifest.dump.size_bytes,
    dump_sha256: manifest.dump.sha256.clone(),
    storage_object_count: manifest.storage_objects.len(),
    storage_total_bytes,
    storage_namespaces: manifest.storage_namespaces.clone(),
    branding_file_count: manifest.branding_style_static_files.len(),
    template_file_count: manifest.template_files.len(),
  };

  if json {
    print_json(&output);
  } else {
    println!("Backup integrity: OK (schema v{})", manifest.schema_version);
    println!("  Directory      : {}", backup_dir.display());
    println!("  Backup time    : {}", manifest.timestamp);
    println!("  Myoxus version : {}", manifest.myoxus_version);
    println!(
      "  Schema head    : {}",
      manifest
        .schema_head_migration
        .map_or_else(|| "none".to_string(), |v| v.to_string())
    );
    println!("  Workspaces     : {}", manifest.workspace_count);
    println!(
      "  Blobs (DB)     : {} ({} bytes)",
      manifest.blob_count, manifest.total_bytes
    );
    println!(
      "  dump.sql       : {} bytes (sha256:{})",
      manifest.dump.size_bytes, manifest.dump.sha256
    );
    println!(
      "  Storage objects: {} ({} bytes across {} namespace(s))",
      manifest.storage_objects.len(),
      storage_total_bytes,
      manifest.storage_namespaces.len()
    );
    println!("  Branding files : {}", manifest.branding_style_static_files.len());
    println!("  Template files : {}", manifest.template_files.len());
  }

  info!(
    storage_objects = manifest.storage_objects.len(),
    branding_files = manifest.branding_style_static_files.len(),
    template_files = manifest.template_files.len(),
    "backup.verify.ok"
  );
  Ok(())
}

/// Dispatch database-connected `backup` subcommands (`create`, `restore`).
pub async fn run(
  cmd: BackupCommand,
  pool: &PgPool,
  database_url: &str,
  json: bool,
  additional_ca: Option<&myoxus_infrastructure::tls::ValidatedCaBundle>,
) -> anyhow::Result<()> {
  match cmd {
    BackupCommand::Verify(args) => verify_offline(&args, json),
    BackupCommand::Create(args) => {
      let connection = myoxus_infrastructure::tls::postgres::child_connection(database_url, additional_ca)
        .map_err(anyhow::Error::msg)?;
      let runtime = Services::backup_runtime(pool, additional_ca).await?;
      create(args, pool, &connection, &runtime, json).await
    }
    BackupCommand::Restore(args) => {
      let connection = myoxus_infrastructure::tls::postgres::child_connection(database_url, additional_ca)
        .map_err(anyhow::Error::msg)?;
      let runtime = Services::backup_runtime(pool, additional_ca).await?;
      restore(args, pool, &connection, &runtime, json).await
    }
  }
}

// ---------------------------------------------------------------------------
// Create
// ---------------------------------------------------------------------------

/// Guard that deletes a temporary staging directory if `backup create` fails
/// before atomic rename into the final checkpoint path.
struct StagingDirGuard {
  path: PathBuf,
  armed: bool,
}

impl StagingDirGuard {
  fn create(parent: &Path) -> anyhow::Result<Self> {
    fs::create_dir_all(parent)
      .with_context(|| format!("could not create checkpoint parent directory: {}", parent.display()))?;
    let staging = parent.join(format!(".myoxus-backup-staging-{}", Uuid::new_v4()));
    fs::create_dir(&staging).with_context(|| format!("could not create staging directory: {}", staging.display()))?;
    set_dir_mode_0700(&staging)?;
    Ok(Self {
      path: staging,
      armed: true,
    })
  }

  fn path(&self) -> &Path {
    &self.path
  }

  fn publish_to(mut self, destination: &Path) -> anyhow::Result<()> {
    // If the operator passed an existing empty directory, removing it right
    // before atomic rename ensures portable behavior while still guaranteeing
    // a fully staged directory is moved into place atomically.
    if destination.exists() {
      fs::remove_dir(destination).with_context(|| {
        format!(
          "could not replace empty destination directory {} before publishing checkpoint",
          destination.display()
        )
      })?;
    }
    fs::rename(&self.path, destination).with_context(|| {
      format!(
        "could not atomically publish staging directory {} to {}",
        self.path.display(),
        destination.display()
      )
    })?;
    self.armed = false;
    Ok(())
  }
}

impl Drop for StagingDirGuard {
  fn drop(&mut self) {
    if self.armed
      && let Err(error) = fs::remove_dir_all(&self.path)
    {
      warn!(path = %self.path.display(), error = %error, "failed removing aborted backup staging directory");
    }
  }
}

#[instrument(skip_all, fields(output = %args.output.display()))]
async fn create(
  args: BackupCreateArgs,
  pool: &PgPool,
  connection: &myoxus_infrastructure::tls::postgres::ChildConnection,
  runtime: &BackupRuntime,
  json: bool,
) -> anyhow::Result<()> {
  let out_dir = resolve_checkpoint_path(&args.output)?;
  ensure_valid_output_destination(&out_dir)?;

  let parent = out_dir
    .parent()
    .filter(|p| !p.as_os_str().is_empty())
    .ok_or_else(|| anyhow::anyhow!("backup output path must have a parent directory: {}", out_dir.display()))?;
  let staging = StagingDirGuard::create(parent)?;

  info!("backup.create.start");

  // 1. Collect authoritative database metadata before dumping.
  let workspace_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM workspaces WHERE deleted_at IS NULL")
    .fetch_one(pool)
    .await
    .context("could not count workspaces")?;

  let blob_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM blobs WHERE status = 'completed'")
    .fetch_one(pool)
    .await
    .context("could not count blobs")?;

  let total_bytes: i64 =
    sqlx::query_scalar("SELECT COALESCE(SUM(size), 0)::BIGINT FROM blobs WHERE status = 'completed'")
      .fetch_one(pool)
      .await
      .context("could not sum blob sizes")?;

  let db_version: String = sqlx::query_scalar("SELECT version()")
    .fetch_one(pool)
    .await
    .context("could not retrieve db version")?;

  let schema_head_migration = read_schema_head_migration(pool).await?;

  // 2. Dump PostgreSQL via process-owned PGSERVICEFILE (never argv/env URLs).
  let dump_path = staging.path().join(DUMP_FILENAME);
  info!(path = %dump_path.display(), "running pg_dump");

  let status = postgres_command("pg_dump", connection)
    .arg("--clean")
    .arg("--if-exists")
    .arg("--file")
    .arg(&dump_path)
    .status()
    .context("could not execute pg_dump — is it installed and on PATH?")?;

  if !status.success() {
    bail!("pg_dump exited with non-zero status: {status}");
  }
  set_file_mode_0600(&dump_path)?;
  let (dump_size, dump_sha256) = sha256_file(&dump_path)?;
  ensure!(dump_size > 0, "pg_dump produced an empty dump.sql");

  // 3. Stream every object from BlobStoragePort (excluding ephemeral startup-probe/).
  let (storage_objects, storage_namespaces) = capture_storage_objects(
    staging.path(),
    runtime.storage.as_ref(),
    &runtime.copilot_storage_prefix,
  )
  .await?;

  // 4. Capture local branding/style_static and external templates directories when present.
  let branding_style_static_files = match &runtime.branding_style_dir {
    Some(dir) if dir.is_dir() => capture_local_directory(staging.path(), dir, BRANDING_STYLE_STATIC_SUBDIR)?,
    _ => Vec::new(),
  };

  let template_files = match &runtime.templates_root_dir {
    Some(dir) if dir.is_dir() => capture_local_directory(staging.path(), dir, TEMPLATES_SUBDIR)?,
    _ => Vec::new(),
  };

  // 5. Write schema v2 manifest.json with owner-only permissions.
  let manifest = BackupManifest {
    schema_version: MANIFEST_SCHEMA_VERSION,
    timestamp: Utc::now().to_rfc3339(),
    myoxus_version: env!("CARGO_PKG_VERSION").to_string(),
    schema_head_migration,
    db_version,
    workspace_count,
    blob_count,
    total_bytes,
    dump: ManifestFileEntry {
      path: DUMP_FILENAME.to_string(),
      size_bytes: dump_size,
      sha256: dump_sha256,
    },
    storage_namespaces,
    storage_objects,
    branding_style_static_files,
    template_files,
  };

  let manifest_path = staging.path().join(MANIFEST_FILENAME);
  let manifest_json = serde_json::to_string_pretty(&manifest).context("could not serialize manifest")?;
  fs::write(&manifest_path, manifest_json).with_context(|| format!("could not write {}", manifest_path.display()))?;
  set_file_mode_0600(&manifest_path)?;

  // 6. Atomically publish staged directory into its final location.
  staging.publish_to(&out_dir)?;

  let storage_total_bytes: u64 = manifest.storage_objects.iter().map(|entry| entry.size_bytes).sum();
  let output = BackupSummaryOutput {
    status: "ok",
    schema_version: manifest.schema_version,
    checkpoint_dir: out_dir.display().to_string(),
    timestamp: manifest.timestamp.clone(),
    myoxus_version: manifest.myoxus_version.clone(),
    schema_head_migration: manifest.schema_head_migration,
    workspace_count: manifest.workspace_count,
    blob_count: manifest.blob_count,
    total_bytes: manifest.total_bytes,
    dump_size_bytes: manifest.dump.size_bytes,
    dump_sha256: manifest.dump.sha256.clone(),
    storage_object_count: manifest.storage_objects.len(),
    storage_total_bytes,
    storage_namespaces: manifest.storage_namespaces.clone(),
    branding_file_count: manifest.branding_style_static_files.len(),
    template_file_count: manifest.template_files.len(),
  };

  if json {
    print_json(&output);
  } else {
    println!("Backup created successfully (schema v{}).", manifest.schema_version);
    println!("  Directory      : {}", out_dir.display());
    println!("  Timestamp      : {}", manifest.timestamp);
    println!("  Myoxus version : {}", manifest.myoxus_version);
    println!(
      "  Schema head    : {}",
      manifest
        .schema_head_migration
        .map_or_else(|| "none".to_string(), |v| v.to_string())
    );
    println!("  Workspaces     : {}", manifest.workspace_count);
    println!(
      "  Blobs (DB)     : {} ({} bytes)",
      manifest.blob_count, manifest.total_bytes
    );
    println!(
      "  dump.sql       : {} bytes (sha256:{})",
      manifest.dump.size_bytes, manifest.dump.sha256
    );
    println!(
      "  Storage objects: {} ({} bytes across {} namespace(s))",
      manifest.storage_objects.len(),
      storage_total_bytes,
      manifest.storage_namespaces.len()
    );
    println!("  Branding files : {}", manifest.branding_style_static_files.len());
    println!("  Template files : {}", manifest.template_files.len());
  }

  info!(
    workspace_count = manifest.workspace_count,
    blob_count = manifest.blob_count,
    storage_objects = manifest.storage_objects.len(),
    branding_files = manifest.branding_style_static_files.len(),
    template_files = manifest.template_files.len(),
    "backup.create.done"
  );

  Ok(())
}

// ---------------------------------------------------------------------------
// Restore
// ---------------------------------------------------------------------------

#[instrument(skip_all, fields(backup_dir = %args.path.display(), force = args.force))]
async fn restore(
  args: BackupRestoreArgs,
  pool: &PgPool,
  connection: &myoxus_infrastructure::tls::postgres::ChildConnection,
  runtime: &BackupRuntime,
  json: bool,
) -> anyhow::Result<()> {
  let backup_dir = &args.path;

  // 1. Always verify full SHA-256 checkpoint integrity BEFORE mutating any target.
  let manifest = verify_v2_checkpoint(backup_dir).with_context(|| {
    format!(
      "checkpoint verification failed for {} — restore aborted before mutation",
      backup_dir.display()
    )
  })?;

  info!(
    timestamp = %manifest.timestamp,
    myoxus_version = %manifest.myoxus_version,
    schema_head_migration = ?manifest.schema_head_migration,
    "backup.restore.start"
  );

  // 2. Enforce version and schema migration compatibility before touching targets.
  validate_restore_compatibility(&manifest, args.force)?;

  // 3. Refuse non-empty targets unless `--force` is explicitly provided.
  if !args.force {
    ensure_target_database_empty(pool).await?;
    ensure_target_storage_empty(runtime.storage.as_ref(), &runtime.copilot_storage_prefix).await?;
    if !manifest.branding_style_static_files.is_empty()
      && let Some(dir) = &runtime.branding_style_dir
    {
      ensure_local_dir_empty(dir, "branding.style_dir")?;
    }
    if !manifest.template_files.is_empty()
      && let Some(dir) = &runtime.templates_root_dir
    {
      ensure_local_dir_empty(dir, "templates.root_dir")?;
    }
  }

  // 4. Restore PostgreSQL in a single fail-closed transaction.
  let dump_path = backup_dir.join(&manifest.dump.path);
  info!(dump = %dump_path.display(), "running psql for restore");

  // `psql` otherwise exits successfully after SQL errors, leaving a partial
  // restore whose schema and migration ledger can disagree.
  let status = postgres_command("psql", connection)
    .arg("--no-psqlrc")
    .arg("--single-transaction")
    .arg("--set=ON_ERROR_STOP=1")
    .arg("--file")
    .arg(&dump_path)
    .status()
    .context("could not execute psql — is it installed and on PATH?")?;

  if !status.success() {
    bail!("psql exited with non-zero status: {status}");
  }

  // 5. Stream every captured object back to BlobStoragePort preserving exact keys.
  for entry in &manifest.storage_objects {
    let source_path = backup_dir.join(&entry.path);
    runtime
      .storage
      .write_blob_from_path(BlobPathWriteRequest {
        key: entry.key.clone(),
        content_type: entry.content_type.clone(),
        path: source_path,
        expected_size: entry.size_bytes,
      })
      .await
      .with_context(|| format!("failed to restore storage object '{}'", entry.key))?;
  }

  // 6. Restore local branding/style_static and templates directories preserving paths/modes.
  if !manifest.branding_style_static_files.is_empty() {
    let target_dir = runtime.branding_style_dir.as_deref().ok_or_else(|| {
      anyhow::anyhow!(
        "checkpoint contains {} local branding file(s) but branding.style_dir is empty",
        manifest.branding_style_static_files.len()
      )
    })?;
    restore_local_directory(backup_dir, target_dir, &manifest.branding_style_static_files)?;
  }

  if !manifest.template_files.is_empty() {
    let target_dir = runtime.templates_root_dir.as_deref().ok_or_else(|| {
      anyhow::anyhow!(
        "checkpoint contains {} local template file(s) but templates.root_dir is empty",
        manifest.template_files.len()
      )
    })?;
    restore_local_directory(backup_dir, target_dir, &manifest.template_files)?;
  }

  let storage_total_bytes: u64 = manifest.storage_objects.iter().map(|entry| entry.size_bytes).sum();
  let output = BackupSummaryOutput {
    status: "ok",
    schema_version: manifest.schema_version,
    checkpoint_dir: backup_dir.display().to_string(),
    timestamp: manifest.timestamp.clone(),
    myoxus_version: manifest.myoxus_version.clone(),
    schema_head_migration: manifest.schema_head_migration,
    workspace_count: manifest.workspace_count,
    blob_count: manifest.blob_count,
    total_bytes: manifest.total_bytes,
    dump_size_bytes: manifest.dump.size_bytes,
    dump_sha256: manifest.dump.sha256.clone(),
    storage_object_count: manifest.storage_objects.len(),
    storage_total_bytes,
    storage_namespaces: manifest.storage_namespaces.clone(),
    branding_file_count: manifest.branding_style_static_files.len(),
    template_file_count: manifest.template_files.len(),
  };

  if json {
    print_json(&output);
  } else {
    println!("Restore completed successfully.");
    println!("  Source         : {}", backup_dir.display());
    println!("  Timestamp      : {}", manifest.timestamp);
    println!(
      "  Storage objects: {} ({} bytes)",
      manifest.storage_objects.len(),
      storage_total_bytes
    );
    println!("  Branding files : {}", manifest.branding_style_static_files.len());
    println!("  Template files : {}", manifest.template_files.len());
  }

  info!(
    storage_objects = manifest.storage_objects.len(),
    branding_files = manifest.branding_style_static_files.len(),
    template_files = manifest.template_files.len(),
    "backup.restore.done"
  );

  Ok(())
}

// ---------------------------------------------------------------------------
// Verification & compatibility helpers
// ---------------------------------------------------------------------------

/// Verify a schema v2 checkpoint directory end-to-end (fail-closed).
///
/// Checks:
/// 1. `manifest.json` exists, is not a symlink, and parses as `schema_version == 2`.
/// 2. Every manifest relative path/key is safe, unique, and properly prefixed.
/// 3. `dump.sql` is non-empty, regular (not symlink), and matches exact size + SHA-256.
/// 4. Every listed storage, branding, and template file exists, is regular, and matches exact size + SHA-256.
/// 5. `storage_namespaces` aggregates match the exact sum of `storage_objects`.
/// 6. No symlink and no unlisted extra file exists anywhere in the checkpoint directory.
pub(crate) fn verify_v2_checkpoint(backup_dir: &Path) -> anyhow::Result<BackupManifest> {
  ensure!(
    backup_dir.is_dir(),
    "backup directory does not exist or is not a directory: {}",
    backup_dir.display()
  );

  let manifest_path = backup_dir.join(MANIFEST_FILENAME);
  ensure_regular_non_symlink(&manifest_path, MANIFEST_FILENAME)?;

  let manifest_json =
    fs::read_to_string(&manifest_path).with_context(|| format!("cannot read {}", manifest_path.display()))?;
  let raw_value: serde_json::Value =
    serde_json::from_str(&manifest_json).with_context(|| format!("cannot parse {}", manifest_path.display()))?;

  match raw_value.get("schema_version").and_then(serde_json::Value::as_u64) {
    None | Some(1) => {
      bail!(
        "backup manifest in {} uses legacy schema v1 (database-only, no SHA-256 checksums); \
         create a full schema v2 checkpoint before restoring",
        backup_dir.display()
      );
    }
    Some(version) if version != u64::from(MANIFEST_SCHEMA_VERSION) => {
      bail!("unsupported backup manifest schema_version {version} (expected {MANIFEST_SCHEMA_VERSION})");
    }
    Some(_) => {}
  }

  let manifest: BackupManifest = serde_json::from_value(raw_value)
    .with_context(|| format!("invalid schema v2 manifest in {}", manifest_path.display()))?;

  ensure!(
    manifest.schema_version == MANIFEST_SCHEMA_VERSION,
    "manifest schema_version must be {MANIFEST_SCHEMA_VERSION}, got {}",
    manifest.schema_version
  );

  let mut expected_paths = BTreeSet::new();
  expected_paths.insert(MANIFEST_FILENAME.to_string());

  // 1. Verify dump.sql.
  ensure!(
    manifest.dump.path == DUMP_FILENAME,
    "manifest dump.path must be '{DUMP_FILENAME}', got '{}'",
    manifest.dump.path
  );
  ensure!(manifest.dump.size_bytes > 0, "manifest dump.size_bytes must be > 0");
  verify_listed_file(
    backup_dir,
    &manifest.dump.path,
    manifest.dump.size_bytes,
    &manifest.dump.sha256,
  )?;
  expected_paths.insert(manifest.dump.path.clone());

  // 2. Verify storage objects and aggregate namespace counts/bytes.
  let mut seen_keys = BTreeSet::new();
  let mut computed_namespaces: BTreeMap<String, NamespaceBackupStats> = BTreeMap::new();
  for entry in &manifest.storage_objects {
    validate_relative_path(&entry.key, "storage object key")?;
    validate_relative_path(&entry.path, "storage object checkpoint path")?;
    let expected_rel = format!("{STORAGE_SUBDIR}/{}", entry.key);
    ensure!(
      entry.path == expected_rel,
      "storage object '{}' path mismatch: expected '{}', got '{}'",
      entry.key,
      expected_rel,
      entry.path
    );
    ensure!(
      seen_keys.insert(entry.key.clone()),
      "duplicate storage object key in manifest: '{}'",
      entry.key
    );
    ensure!(
      expected_paths.insert(entry.path.clone()),
      "duplicate checkpoint path in manifest: '{}'",
      entry.path
    );
    verify_listed_file(backup_dir, &entry.path, entry.size_bytes, &entry.sha256)?;
    let stats = computed_namespaces
      .entry(entry.namespace.clone())
      .or_insert(NamespaceBackupStats {
        object_count: 0,
        total_bytes: 0,
      });
    stats.object_count += 1;
    stats.total_bytes = stats
      .total_bytes
      .checked_add(entry.size_bytes)
      .ok_or_else(|| anyhow::anyhow!("byte total overflow in namespace '{}'", entry.namespace))?;
  }

  ensure!(
    computed_namespaces == manifest.storage_namespaces,
    "manifest storage_namespaces summary does not match storage_objects entries"
  );

  // 3. Verify local branding/style_static files.
  let mut seen_branding = BTreeSet::new();
  for entry in &manifest.branding_style_static_files {
    validate_relative_path(&entry.relative_path, "branding relative path")?;
    validate_relative_path(&entry.path, "branding checkpoint path")?;
    let expected_rel = format!("{BRANDING_STYLE_STATIC_SUBDIR}/{}", entry.relative_path);
    ensure!(
      entry.path == expected_rel,
      "branding file '{}' path mismatch: expected '{}', got '{}'",
      entry.relative_path,
      expected_rel,
      entry.path
    );
    ensure!(
      seen_branding.insert(entry.relative_path.clone()),
      "duplicate branding file in manifest: '{}'",
      entry.relative_path
    );
    ensure!(
      expected_paths.insert(entry.path.clone()),
      "duplicate checkpoint path in manifest: '{}'",
      entry.path
    );
    verify_listed_file(backup_dir, &entry.path, entry.size_bytes, &entry.sha256)?;
  }

  // 4. Verify local template files.
  let mut seen_templates = BTreeSet::new();
  for entry in &manifest.template_files {
    validate_relative_path(&entry.relative_path, "template relative path")?;
    validate_relative_path(&entry.path, "template checkpoint path")?;
    let expected_rel = format!("{TEMPLATES_SUBDIR}/{}", entry.relative_path);
    ensure!(
      entry.path == expected_rel,
      "template file '{}' path mismatch: expected '{}', got '{}'",
      entry.relative_path,
      expected_rel,
      entry.path
    );
    ensure!(
      seen_templates.insert(entry.relative_path.clone()),
      "duplicate template file in manifest: '{}'",
      entry.relative_path
    );
    ensure!(
      expected_paths.insert(entry.path.clone()),
      "duplicate checkpoint path in manifest: '{}'",
      entry.path
    );
    verify_listed_file(backup_dir, &entry.path, entry.size_bytes, &entry.sha256)?;
  }

  // 5. Fail closed on any unlisted extra file or symlink anywhere inside the checkpoint.
  let actual_files = collect_checkpoint_files(backup_dir)?;
  for rel in &actual_files {
    if !expected_paths.contains(rel) {
      bail!("unexpected unlisted file in checkpoint directory: '{rel}'");
    }
  }

  Ok(manifest)
}

fn verify_legacy_v1(backup_dir: &Path, raw_value: serde_json::Value, json: bool) -> anyhow::Result<()> {
  let legacy: LegacyManifestV1 = serde_json::from_value(raw_value)
    .with_context(|| format!("invalid legacy v1 manifest in {}", backup_dir.display()))?;
  let dump_path = backup_dir.join(DUMP_FILENAME);
  ensure_regular_non_symlink(&dump_path, DUMP_FILENAME)?;
  let dump_size = fs::metadata(&dump_path)
    .with_context(|| format!("cannot stat {}", dump_path.display()))?
    .len();
  ensure!(dump_size > 0, "dump.sql is empty — backup may be corrupt");

  let output = LegacyVerifyOutput {
    status: "ok",
    schema_version: 1,
    legacy_db_only: true,
    timestamp: legacy.timestamp.clone(),
    myoxus_version: legacy.myoxus_version.clone(),
    workspace_count: legacy.workspace_count,
    blob_count: legacy.blob_count,
    total_bytes: legacy.total_bytes,
    dump_size_bytes: dump_size,
  };

  if json {
    print_json(&output);
  } else {
    println!("Legacy v1 database-only backup check: OK (no SHA-256 or object-storage verification)");
    println!("  Backup time    : {}", legacy.timestamp);
    println!("  Myoxus version : {}", legacy.myoxus_version);
    println!("  Workspaces     : {}", legacy.workspace_count);
    println!("  Blobs          : {}", legacy.blob_count);
    println!("  dump.sql size  : {dump_size} bytes");
  }
  Ok(())
}

fn validate_restore_compatibility(manifest: &BackupManifest, force: bool) -> anyhow::Result<()> {
  let current_version = env!("CARGO_PKG_VERSION");
  let binary_head = myoxus_infrastructure::migrations::head_version();

  match (manifest.schema_head_migration, binary_head) {
    (Some(backup_head), _) if backup_head < BASELINE_MIGRATION_VERSION => {
      bail!(
        "backup schema_head_migration ({backup_head}) predates canonical baseline {BASELINE_MIGRATION_VERSION}; \
         restore it with its matching legacy server release"
      );
    }
    (Some(backup_head), Some(max_supported)) if backup_head > max_supported => {
      bail!(
        "backup schema_head_migration ({backup_head}) is newer than this binary's supported head ({max_supported}); \
         upgrade myoxus-cli before restoring"
      );
    }
    (Some(backup_head), Some(max_supported)) if backup_head != max_supported && !force => {
      bail!(
        "schema migration mismatch (backup head: {backup_head}, binary head: {max_supported}). \
         Pass --force after verifying forward-migration compatibility."
      );
    }
    (None, _) if !force => {
      bail!(
        "backup manifest has no recorded schema_head_migration; pass --force only if restoring a deliberately unmigrated dump"
      );
    }
    _ => {}
  }

  if manifest.myoxus_version != current_version {
    warn!(
      backup_version = %manifest.myoxus_version,
      current_version = %current_version,
      "version mismatch between backup and current binary"
    );
    if !force {
      bail!(
        "version mismatch (backup: {}, current: {}). Pass --force to proceed.",
        manifest.myoxus_version,
        current_version
      );
    }
  }

  Ok(())
}

async fn ensure_target_database_empty(pool: &PgPool) -> anyhow::Result<()> {
  let table_count: i64 = sqlx::query_scalar("SELECT COUNT(*)::BIGINT FROM pg_tables WHERE schemaname = 'public'")
    .fetch_one(pool)
    .await
    .context("could not inspect target database schema")?;
  if table_count > 0 {
    bail!(
      "target database is not empty ({table_count} table(s) already exist in schema 'public') — \
       provision an empty target database or pass --force to overwrite existing data"
    );
  }
  Ok(())
}

async fn ensure_target_storage_empty(
  storage: &dyn BlobStoragePort,
  copilot_storage_prefix: &str,
) -> anyhow::Result<()> {
  let mut cursor = None;
  loop {
    let page = storage
      .list_prefix(BlobListRequest {
        prefix: String::new(),
        cursor: cursor.clone(),
        limit: 64,
      })
      .await
      .context("could not inspect target object storage")?;
    if let Some(existing) = page.objects.iter().find(|obj| {
      StorageObjectNamespace::classify(&obj.key, copilot_storage_prefix) != StorageObjectNamespace::StartupProbe
    }) {
      bail!(
        "target object storage is not empty (found '{}') — provision an empty bucket/prefix or pass --force to overwrite",
        existing.key
      );
    }
    cursor = page.next_cursor;
    if cursor.is_none() {
      break;
    }
  }
  Ok(())
}

fn ensure_local_dir_empty(dir: &Path, label: &str) -> anyhow::Result<()> {
  if !dir.exists() {
    return Ok(());
  }
  ensure!(
    dir.is_dir(),
    "configured {label} exists and is not a directory: {}",
    dir.display()
  );
  if directory_has_any_file(dir)? {
    bail!(
      "target {label} ({}) already contains files — use an empty directory or pass --force to overwrite",
      dir.display()
    );
  }
  Ok(())
}

// ---------------------------------------------------------------------------
// Storage & local directory capture/restore helpers
// ---------------------------------------------------------------------------

async fn read_schema_head_migration(pool: &PgPool) -> anyhow::Result<Option<i64>> {
  let has_ledger: bool = sqlx::query_scalar("SELECT to_regclass('public._sqlx_migrations') IS NOT NULL")
    .fetch_one(pool)
    .await
    .context("could not check _sqlx_migrations ledger")?;
  if !has_ledger {
    return Ok(None);
  }
  let head: Option<i64> = sqlx::query_scalar("SELECT MAX(version)::BIGINT FROM _sqlx_migrations WHERE success = true")
    .fetch_one(pool)
    .await
    .context("could not query highest applied migration")?;
  Ok(head)
}

async fn capture_storage_objects(
  staging_root: &Path,
  storage: &dyn BlobStoragePort,
  copilot_storage_prefix: &str,
) -> anyhow::Result<(Vec<StorageObjectEntry>, BTreeMap<String, NamespaceBackupStats>)> {
  let mut entries = Vec::new();
  let mut namespaces: BTreeMap<String, NamespaceBackupStats> = BTreeMap::new();
  let mut cursor = None;

  loop {
    let page = storage
      .list_prefix(BlobListRequest {
        prefix: String::new(),
        cursor: cursor.clone(),
        limit: STORAGE_LIST_PAGE_SIZE,
      })
      .await
      .context("failed to list object storage for backup")?;

    for obj in page.objects {
      let namespace = StorageObjectNamespace::classify(&obj.key, copilot_storage_prefix);
      if namespace == StorageObjectNamespace::StartupProbe {
        continue;
      }
      validate_relative_path(&obj.key, "storage object key")?;
      let rel_checkpoint_path = format!("{STORAGE_SUBDIR}/{}", obj.key);
      let dest_path = staging_root.join(&rel_checkpoint_path);
      create_private_parent_dirs(staging_root, &dest_path)?;

      let meta = storage
        .read_blob_to_path(&obj.key, &dest_path)
        .await
        .with_context(|| format!("failed to stream storage object '{}' into checkpoint", obj.key))?;
      set_file_mode_0600(&dest_path)?;

      let (size_bytes, sha256) = sha256_file(&dest_path)?;
      let namespace_name = namespace_label(namespace);
      let stats = namespaces
        .entry(namespace_name.clone())
        .or_insert(NamespaceBackupStats {
          object_count: 0,
          total_bytes: 0,
        });
      stats.object_count += 1;
      stats.total_bytes = stats
        .total_bytes
        .checked_add(size_bytes)
        .ok_or_else(|| anyhow::anyhow!("byte count overflow for namespace '{namespace_name}'"))?;

      entries.push(StorageObjectEntry {
        key: obj.key,
        path: rel_checkpoint_path,
        namespace: namespace_name,
        size_bytes,
        sha256,
        content_type: meta.content_type.or(obj.content_type),
      });
    }

    cursor = page.next_cursor;
    if cursor.is_none() {
      break;
    }
  }

  Ok((entries, namespaces))
}

fn capture_local_directory(
  staging_root: &Path,
  source_root: &Path,
  checkpoint_subdir: &str,
) -> anyhow::Result<Vec<LocalFileEntry>> {
  let rel_paths = collect_regular_files_relative(source_root)?;
  let mut entries = Vec::with_capacity(rel_paths.len());

  for rel in rel_paths {
    validate_relative_path(&rel, checkpoint_subdir)?;
    let src_path = source_root.join(&rel);
    let checkpoint_rel = format!("{checkpoint_subdir}/{rel}");
    let dest_path = staging_root.join(&checkpoint_rel);
    create_private_parent_dirs(staging_root, &dest_path)?;

    let unix_mode = read_unix_mode(&src_path)?;
    let (size_bytes, sha256) = copy_file_and_sha256(&src_path, &dest_path)?;
    set_file_mode_0600(&dest_path)?;

    entries.push(LocalFileEntry {
      relative_path: rel,
      path: checkpoint_rel,
      size_bytes,
      sha256,
      unix_mode,
    });
  }

  Ok(entries)
}

fn restore_local_directory(backup_dir: &Path, target_root: &Path, entries: &[LocalFileEntry]) -> anyhow::Result<()> {
  fs::create_dir_all(target_root)
    .with_context(|| format!("could not create restore directory: {}", target_root.display()))?;
  for entry in entries {
    validate_relative_path(&entry.relative_path, "restore target path")?;
    let src_path = backup_dir.join(&entry.path);
    let dst_path = target_root.join(&entry.relative_path);
    if let Some(parent) = dst_path.parent() {
      fs::create_dir_all(parent)
        .with_context(|| format!("could not create restore parent directory: {}", parent.display()))?;
    }
    let tmp_path = dst_path.with_file_name(format!(
      ".myoxus-restore-{}-{}",
      Uuid::new_v4(),
      dst_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string())
    ));
    let mut reader =
      File::open(&src_path).with_context(|| format!("could not open checkpoint file {}", src_path.display()))?;
    let mut writer =
      File::create(&tmp_path).with_context(|| format!("could not stage restore file {}", tmp_path.display()))?;
    io::copy(&mut reader, &mut writer)
      .with_context(|| format!("failed writing restored file {}", dst_path.display()))?;
    writer
      .sync_all()
      .with_context(|| format!("failed syncing restored file {}", dst_path.display()))?;
    drop(writer);
    if let Some(mode) = entry.unix_mode {
      set_file_mode(&tmp_path, mode)?;
    }
    fs::rename(&tmp_path, &dst_path)
      .with_context(|| format!("failed publishing restored file {}", dst_path.display()))?;
  }
  Ok(())
}

// ---------------------------------------------------------------------------
// Low-level filesystem, hashing & path safety helpers
// ---------------------------------------------------------------------------

fn namespace_label(namespace: StorageObjectNamespace) -> String {
  serde_json::to_value(namespace)
    .ok()
    .and_then(|v| v.as_str().map(ToOwned::to_owned))
    .unwrap_or_else(|| "unknown".to_string())
}

fn resolve_checkpoint_path(path: &Path) -> anyhow::Result<PathBuf> {
  if path.is_absolute() {
    Ok(path.to_path_buf())
  } else {
    Ok(std::env::current_dir()?.join(path))
  }
}

fn ensure_valid_output_destination(out_dir: &Path) -> anyhow::Result<()> {
  if !out_dir.exists() {
    return Ok(());
  }
  ensure!(
    out_dir.is_dir(),
    "backup output path already exists and is not a directory: {}",
    out_dir.display()
  );
  if fs::read_dir(out_dir)
    .with_context(|| format!("cannot read output directory: {}", out_dir.display()))?
    .next()
    .is_some()
  {
    bail!(
      "backup output directory already exists and is not empty: {}",
      out_dir.display()
    );
  }
  Ok(())
}

fn validate_relative_path(path: &str, label: &str) -> anyhow::Result<()> {
  ensure!(!path.is_empty(), "{label} must not be empty");
  ensure!(
    !path.starts_with('/') && !path.contains('\\') && !path.contains('\0'),
    "{label} contains forbidden characters or leading slash: '{path}'"
  );
  ensure!(
    !path.split('/').any(str::is_empty),
    "{label} contains empty path segment: '{path}'"
  );
  for component in Path::new(path).components() {
    match component {
      Component::Normal(_) => {}
      _ => bail!("{label} contains non-normal path component: '{path}'"),
    }
  }
  Ok(())
}

fn ensure_regular_non_symlink(path: &Path, rel: &str) -> anyhow::Result<()> {
  let meta = fs::symlink_metadata(path).with_context(|| format!("missing checkpoint file '{rel}'"))?;
  ensure!(
    !meta.file_type().is_symlink(),
    "checkpoint path '{rel}' must not be a symlink"
  );
  ensure!(
    meta.file_type().is_file(),
    "checkpoint path '{rel}' is not a regular file"
  );
  Ok(())
}

fn verify_listed_file(backup_dir: &Path, rel: &str, expected_size: u64, expected_sha256: &str) -> anyhow::Result<()> {
  let full_path = backup_dir.join(rel);
  ensure_regular_non_symlink(&full_path, rel)?;
  let (actual_size, actual_sha256) = sha256_file(&full_path)?;
  ensure!(
    actual_size == expected_size,
    "size mismatch for '{rel}': manifest expects {expected_size} bytes, found {actual_size} bytes"
  );
  ensure!(
    actual_sha256.eq_ignore_ascii_case(expected_sha256),
    "SHA-256 checksum mismatch for '{rel}': manifest expects {expected_sha256}, computed {actual_sha256}"
  );
  Ok(())
}

fn sha256_file(path: &Path) -> anyhow::Result<(u64, String)> {
  let mut file = File::open(path).with_context(|| format!("cannot open {}", path.display()))?;
  let mut hasher = Sha256::new();
  let mut buf = vec![0u8; STREAM_BUFFER_BYTES];
  let mut total: u64 = 0;
  loop {
    let read = file
      .read(&mut buf)
      .with_context(|| format!("failed reading {}", path.display()))?;
    if read == 0 {
      break;
    }
    hasher.update(&buf[..read]);
    total += read as u64;
  }
  Ok((total, hex::encode(hasher.finalize())))
}

fn copy_file_and_sha256(src: &Path, dst: &Path) -> anyhow::Result<(u64, String)> {
  let mut reader = File::open(src).with_context(|| format!("cannot open {}", src.display()))?;
  let mut writer = File::create(dst).with_context(|| format!("cannot create {}", dst.display()))?;
  let mut hasher = Sha256::new();
  let mut buf = vec![0u8; STREAM_BUFFER_BYTES];
  let mut total: u64 = 0;
  loop {
    let read = reader
      .read(&mut buf)
      .with_context(|| format!("failed reading {}", src.display()))?;
    if read == 0 {
      break;
    }
    writer
      .write_all(&buf[..read])
      .with_context(|| format!("failed writing {}", dst.display()))?;
    hasher.update(&buf[..read]);
    total += read as u64;
  }
  writer
    .flush()
    .with_context(|| format!("failed flushing {}", dst.display()))?;
  Ok((total, hex::encode(hasher.finalize())))
}

fn collect_regular_files_relative(root: &Path) -> anyhow::Result<Vec<String>> {
  let mut out = Vec::new();
  walk_dir_no_symlinks(root, root, &mut out)?;
  out.sort();
  Ok(out)
}

fn collect_checkpoint_files(backup_dir: &Path) -> anyhow::Result<Vec<String>> {
  collect_regular_files_relative(backup_dir)
}

fn walk_dir_no_symlinks(root: &Path, current: &Path, out: &mut Vec<String>) -> anyhow::Result<()> {
  let mut entries = fs::read_dir(current)
    .with_context(|| format!("cannot read directory {}", current.display()))?
    .collect::<Result<Vec<_>, _>>()
    .with_context(|| format!("failed listing directory {}", current.display()))?;
  entries.sort_by_key(|entry| entry.file_name());

  for entry in entries {
    let path = entry.path();
    let meta = fs::symlink_metadata(&path).with_context(|| format!("cannot inspect {}", path.display()))?;
    let file_type = meta.file_type();
    if file_type.is_symlink() {
      bail!("refusing symlink inside backup directory tree: {}", path.display());
    }
    if file_type.is_dir() {
      walk_dir_no_symlinks(root, &path, out)?;
    } else if file_type.is_file() {
      let rel = path
        .strip_prefix(root)
        .with_context(|| format!("path {} escaped root {}", path.display(), root.display()))?;
      let rel_str = rel
        .components()
        .map(|component| {
          component
            .as_os_str()
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("non-UTF-8 path in {}", path.display()))
        })
        .collect::<anyhow::Result<Vec<_>>>()?
        .join("/");
      out.push(rel_str);
    } else {
      bail!("refusing non-regular filesystem entry: {}", path.display());
    }
  }
  Ok(())
}

fn directory_has_any_file(root: &Path) -> anyhow::Result<bool> {
  for entry in fs::read_dir(root).with_context(|| format!("cannot read {}", root.display()))? {
    let entry = entry?;
    let path = entry.path();
    let meta = fs::symlink_metadata(&path)?;
    if meta.file_type().is_dir() {
      if directory_has_any_file(&path)? {
        return Ok(true);
      }
    } else {
      return Ok(true);
    }
  }
  Ok(false)
}

fn create_private_parent_dirs(staging_root: &Path, file_path: &Path) -> anyhow::Result<()> {
  let Some(parent) = file_path.parent() else {
    return Ok(());
  };
  let rel = parent
    .strip_prefix(staging_root)
    .with_context(|| format!("staged file {} escaped staging root", file_path.display()))?;
  let mut cursor = staging_root.to_path_buf();
  for component in rel.components() {
    cursor.push(component);
    if !cursor.exists() {
      fs::create_dir(&cursor).with_context(|| format!("could not create directory {}", cursor.display()))?;
      set_dir_mode_0700(&cursor)?;
    }
  }
  Ok(())
}

#[cfg(unix)]
fn set_dir_mode_0700(path: &Path) -> anyhow::Result<()> {
  use std::os::unix::fs::PermissionsExt;
  fs::set_permissions(path, fs::Permissions::from_mode(0o700))
    .with_context(|| format!("could not set 0700 permissions on {}", path.display()))
}

#[cfg(not(unix))]
fn set_dir_mode_0700(_path: &Path) -> anyhow::Result<()> {
  Ok(())
}

#[cfg(unix)]
fn set_file_mode_0600(path: &Path) -> anyhow::Result<()> {
  set_file_mode(path, 0o600)
}

#[cfg(not(unix))]
fn set_file_mode_0600(_path: &Path) -> anyhow::Result<()> {
  Ok(())
}

#[cfg(unix)]
fn set_file_mode(path: &Path, mode: u32) -> anyhow::Result<()> {
  use std::os::unix::fs::PermissionsExt;
  fs::set_permissions(path, fs::Permissions::from_mode(mode & 0o777))
    .with_context(|| format!("could not set permissions {:o} on {}", mode & 0o777, path.display()))
}

#[cfg(not(unix))]
fn set_file_mode(_path: &Path, _mode: u32) -> anyhow::Result<()> {
  Ok(())
}

#[cfg(unix)]
fn read_unix_mode(path: &Path) -> anyhow::Result<Option<u32>> {
  use std::os::unix::fs::PermissionsExt;
  let mode = fs::metadata(path)
    .with_context(|| format!("cannot stat {}", path.display()))?
    .permissions()
    .mode();
  Ok(Some(mode & 0o777))
}

#[cfg(not(unix))]
fn read_unix_mode(_path: &Path) -> anyhow::Result<Option<u32>> {
  Ok(None)
}

/// The caller owns the private service/CA files until the subprocess exits.
fn postgres_command(program: &str, connection: &myoxus_infrastructure::tls::postgres::ChildConnection) -> Command {
  let mut command = Command::new(program);
  connection.configure(&mut command);
  command
}

#[cfg(test)]
mod tests {
  use super::*;

  fn build_sample_v2_checkpoint(root: &Path) -> BackupManifest {
    let dump_bytes = b"-- sample pg_dump\nSELECT 1;\n";
    let obj_bytes = b"sample-blob-payload";
    let brand_bytes = b"<svg>logo</svg>";
    let tpl_bytes = b"name: custom\n";

    fs::create_dir_all(root.join("storage/avatars")).unwrap();
    fs::create_dir_all(root.join("branding/style_static")).unwrap();
    fs::create_dir_all(root.join("templates/custom")).unwrap();

    fs::write(root.join("dump.sql"), dump_bytes).unwrap();
    fs::write(root.join("storage/avatars/user-1.png"), obj_bytes).unwrap();
    fs::write(root.join("branding/style_static/logo.svg"), brand_bytes).unwrap();
    fs::write(root.join("templates/custom/doc.yaml"), tpl_bytes).unwrap();

    let (dump_size, dump_sha) = sha256_file(&root.join("dump.sql")).unwrap();
    let (obj_size, obj_sha) = sha256_file(&root.join("storage/avatars/user-1.png")).unwrap();
    let (brand_size, brand_sha) = sha256_file(&root.join("branding/style_static/logo.svg")).unwrap();
    let (tpl_size, tpl_sha) = sha256_file(&root.join("templates/custom/doc.yaml")).unwrap();

    let mut storage_namespaces = BTreeMap::new();
    storage_namespaces.insert(
      "avatars".to_string(),
      NamespaceBackupStats {
        object_count: 1,
        total_bytes: obj_size,
      },
    );

    let manifest = BackupManifest {
      schema_version: MANIFEST_SCHEMA_VERSION,
      timestamp: Utc::now().to_rfc3339(),
      myoxus_version: env!("CARGO_PKG_VERSION").to_string(),
      schema_head_migration: myoxus_infrastructure::migrations::head_version(),
      db_version: "PostgreSQL 18.7".to_string(),
      workspace_count: 1,
      blob_count: 1,
      total_bytes: obj_size as i64,
      dump: ManifestFileEntry {
        path: "dump.sql".to_string(),
        size_bytes: dump_size,
        sha256: dump_sha,
      },
      storage_namespaces,
      storage_objects: vec![StorageObjectEntry {
        key: "avatars/user-1.png".to_string(),
        path: "storage/avatars/user-1.png".to_string(),
        namespace: "avatars".to_string(),
        size_bytes: obj_size,
        sha256: obj_sha,
        content_type: Some("image/png".to_string()),
      }],
      branding_style_static_files: vec![LocalFileEntry {
        relative_path: "logo.svg".to_string(),
        path: "branding/style_static/logo.svg".to_string(),
        size_bytes: brand_size,
        sha256: brand_sha,
        unix_mode: Some(0o644),
      }],
      template_files: vec![LocalFileEntry {
        relative_path: "custom/doc.yaml".to_string(),
        path: "templates/custom/doc.yaml".to_string(),
        size_bytes: tpl_size,
        sha256: tpl_sha,
        unix_mode: Some(0o644),
      }],
    };
    fs::write(
      root.join(MANIFEST_FILENAME),
      serde_json::to_string_pretty(&manifest).unwrap(),
    )
    .unwrap();
    manifest
  }

  #[test]
  fn postgres_commands_keep_database_credentials_out_of_arguments_and_environment() {
    let before = std::env::var_os("PGSERVICEFILE");
    let url = "postgres://operator:do-not-expose@db.internal:5432/myoxus?sslmode=require";
    let connection = myoxus_infrastructure::tls::postgres::child_connection(url, None).expect("connection");
    for program in ["pg_dump", "psql"] {
      let command = postgres_command(program, &connection);
      assert_eq!(
        command.get_args().collect::<Vec<_>>(),
        [std::ffi::OsStr::new("--no-password")]
      );
      for (_, value) in command.get_envs() {
        assert!(
          !value
            .expect("environment value")
            .to_string_lossy()
            .contains("do-not-expose")
        );
      }
      let path = command
        .get_envs()
        .find(|(key, _)| *key == "PGSERVICEFILE")
        .and_then(|(_, value)| value)
        .expect("service path");
      assert!(std::path::Path::new(path).exists());
    }
    assert_eq!(std::env::var_os("PGSERVICEFILE"), before);
  }

  #[test]
  fn verify_v2_accepts_intact_checkpoint_and_fails_closed_on_any_tampering() {
    let tmp = tempfile::tempdir().unwrap();
    build_sample_v2_checkpoint(tmp.path());
    verify_v2_checkpoint(tmp.path()).expect("intact v2 checkpoint must pass");

    // 1. Flip one byte in dump.sql -> must fail closed.
    let mut dump = fs::read(tmp.path().join("dump.sql")).unwrap();
    dump[0] ^= 0x01;
    fs::write(tmp.path().join("dump.sql"), &dump).unwrap();
    assert!(verify_v2_checkpoint(tmp.path()).is_err());
    dump[0] ^= 0x01;
    fs::write(tmp.path().join("dump.sql"), &dump).unwrap();

    // 2. Flip one byte in a stored object -> must fail closed.
    let obj_path = tmp.path().join("storage/avatars/user-1.png");
    let mut obj = fs::read(&obj_path).unwrap();
    obj[0] ^= 0xFF;
    fs::write(&obj_path, &obj).unwrap();
    assert!(verify_v2_checkpoint(tmp.path()).is_err());
    obj[0] ^= 0xFF;
    fs::write(&obj_path, &obj).unwrap();

    // 3. Add an unlisted extra file -> must fail closed.
    let extra = tmp.path().join("storage/unlisted.bin");
    fs::write(&extra, b"sneaky").unwrap();
    let err = verify_v2_checkpoint(tmp.path()).unwrap_err();
    assert!(err.to_string().contains("unlisted"), "unexpected error: {err}");
    fs::remove_file(&extra).unwrap();

    // 4. Tamper with manifest.json namespace summary -> must fail closed.
    let manifest_path = tmp.path().join(MANIFEST_FILENAME);
    let orig_manifest = fs::read_to_string(&manifest_path).unwrap();
    let mut val: serde_json::Value = serde_json::from_str(&orig_manifest).unwrap();
    val["storage_namespaces"]["avatars"]["object_count"] = serde_json::json!(99);
    fs::write(&manifest_path, serde_json::to_string_pretty(&val).unwrap()).unwrap();
    assert!(verify_v2_checkpoint(tmp.path()).is_err());
    fs::write(&manifest_path, orig_manifest).unwrap();

    verify_v2_checkpoint(tmp.path()).expect("restored intact checkpoint must pass again");
  }

  #[test]
  fn verify_offline_rejects_v1_manifest_without_legacy_flag() {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(tmp.path().join("dump.sql"), b"-- legacy dump\n").unwrap();
    fs::write(
      tmp.path().join(MANIFEST_FILENAME),
      r#"{"timestamp":"2026-01-01T00:00:00Z","db_version":"PostgreSQL 16","workspace_count":1,"blob_count":0,"total_bytes":0,"myoxus_version":"0.42.0"}"#,
    )
    .unwrap();

    let strict = verify_offline(
      &BackupVerifyArgs {
        path: tmp.path().to_path_buf(),
        legacy_db_only: false,
      },
      true,
    );
    let err = strict.unwrap_err();
    assert!(err.to_string().contains("legacy schema v1"), "unexpected error: {err}");

    verify_offline(
      &BackupVerifyArgs {
        path: tmp.path().to_path_buf(),
        legacy_db_only: true,
      },
      true,
    )
    .expect("legacy v1 should pass with --legacy-db-only");
  }

  #[test]
  fn restore_compatibility_fails_closed_on_version_or_schema_mismatch() {
    let tmp = tempfile::tempdir().unwrap();
    let mut manifest = build_sample_v2_checkpoint(tmp.path());
    validate_restore_compatibility(&manifest, false).expect("matching version/schema must pass");

    manifest.myoxus_version = "0.0.1".to_string();
    assert!(validate_restore_compatibility(&manifest, false).is_err());
    assert!(validate_restore_compatibility(&manifest, true).is_ok());
    manifest.myoxus_version = env!("CARGO_PKG_VERSION").to_string();

    manifest.schema_head_migration = Some(999_999);
    assert!(validate_restore_compatibility(&manifest, false).is_err());
    assert!(validate_restore_compatibility(&manifest, true).is_err());

    manifest.schema_head_migration = Some(500);
    assert!(validate_restore_compatibility(&manifest, true).is_err());
  }
}
