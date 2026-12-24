// SPDX-License-Identifier: AGPL-3.0-or-later
//! Consolidated GDPR Art. 15 export and Art. 17 erasure CLI commands.
//!
//! `privacy export-user` delegates multi-table read-only collection to
//! `myoxus_infrastructure::privacy_export` and writes a `0700`/`0600` archive
//! with `manifest.json` and SHA-256 checksums.
//! `privacy erase-user` delegates transactional erasure to the canonical
//! `AdminUserService::delete_with_options` owner and removes any captured
//! `avatars/<key>` object post-commit via `BlobStoragePort`.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use chrono::{DateTime, Utc};
use clap::{Args, Subcommand};
use myoxus_application::audit::AuditActor;
use myoxus_application::auth::UserDeletionOptions;
use myoxus_infrastructure::privacy_export::{collect_user_privacy_export, resolve_privacy_subject_id};
use serde::Serialize;
use sha2::{Digest, Sha256};
use tabled::Tabled;
use uuid::Uuid;

use crate::output::{print_json, print_table};
use crate::services::Services;

#[derive(Subcommand)]
pub enum PrivacyCommand {
  /// Export all non-secret personal data for one user (GDPR Art. 15) into a
  /// `0700`/`0600` directory archive with SHA-256 checksums in `manifest.json`.
  ExportUser(ExportUserArgs),
  /// Permanently erase one user account (GDPR Art. 17) through
  /// `AdminUserService`, enforcing shared-workspace ownership pre-flight,
  /// optional atomic display-name anonymization, and avatar object deletion.
  EraseUser(EraseUserArgs),
}

#[derive(Args)]
pub struct ExportUserArgs {
  /// Target user UUID or email address.
  pub id_or_email: String,
  /// Destination directory (created with mode `0700`; must be empty or absent).
  #[arg(long, value_name = "DIR")]
  pub output: PathBuf,
}

#[derive(Args)]
pub struct EraseUserArgs {
  /// Target user UUID or email address.
  pub id_or_email: String,
  /// Required confirmation flag for irreversible account erasure.
  #[arg(long)]
  pub confirm: bool,
  /// Atomically replace the retained historical display name during terminal
  /// deletion (satisfies `users_preserve_deleted_identity`).
  #[arg(long, value_name = "LABEL")]
  pub anonymize_name: Option<String>,
  /// Allow automatic reassignment of shared workspaces owned by this user to
  /// the ownerless `system` principal instead of refusing erasure.
  #[arg(long)]
  pub transfer_shared_to_system: bool,
}

#[derive(Debug, Clone, Serialize)]
struct ManifestFileEntry {
  path: String,
  sha256: String,
  bytes: usize,
}

#[derive(Debug, Clone, Serialize)]
struct PrivacyExportManifest {
  schema_version: u32,
  exported_at: DateTime<Utc>,
  subject_user_id: Uuid,
  files: Vec<ManifestFileEntry>,
}

#[derive(Debug, Clone, Serialize)]
struct ExportSummary {
  subject_user_id: Uuid,
  output_dir: String,
  file_count: usize,
  manifest_path: String,
}

#[derive(Debug, Clone, Serialize)]
struct EraseSummary {
  user_id: Uuid,
  retained_name: Option<String>,
  revoked_sessions: usize,
  deleted_api_keys: usize,
  transferred_shared_workspaces: usize,
  avatar_deleted: bool,
}

#[derive(Tabled)]
struct SummaryRow {
  field: String,
  value: String,
}

#[cfg(unix)]
fn create_restricted_dir(dir: &Path) -> anyhow::Result<()> {
  use std::os::unix::fs::{DirBuilderExt, PermissionsExt};

  if dir.exists() {
    let mut entries = fs::read_dir(dir).with_context(|| format!("read output directory {}", dir.display()))?;
    if entries.next().is_some() {
      bail!(
        "output directory {} is not empty; choose an empty or new directory",
        dir.display()
      );
    }
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
      .with_context(|| format!("set 0700 permissions on {}", dir.display()))?;
  } else {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true).mode(0o700);
    builder
      .create(dir)
      .with_context(|| format!("create output directory {}", dir.display()))?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
      .with_context(|| format!("set 0700 permissions on {}", dir.display()))?;
  }
  Ok(())
}

#[cfg(not(unix))]
fn create_restricted_dir(dir: &Path) -> anyhow::Result<()> {
  if dir.exists() {
    if fs::read_dir(dir)?.next().is_some() {
      bail!("output directory {} is not empty", dir.display());
    }
  } else {
    fs::create_dir_all(dir)?;
  }
  Ok(())
}

fn write_restricted_json<T: Serialize>(dir: &Path, filename: &str, value: &T) -> anyhow::Result<ManifestFileEntry> {
  let bytes = serde_json::to_vec_pretty(value).context("serialize privacy export section")?;
  let mut data = bytes;
  data.push(b'\n');
  let full_path = dir.join(filename);

  let mut opts = OpenOptions::new();
  opts.write(true).create_new(true);
  #[cfg(unix)]
  {
    use std::os::unix::fs::OpenOptionsExt;
    opts.mode(0o600);
  }
  let mut file = opts
    .open(&full_path)
    .with_context(|| format!("create export file {}", full_path.display()))?;
  file
    .write_all(&data)
    .with_context(|| format!("write export file {}", full_path.display()))?;
  file.sync_all()?;

  #[cfg(unix)]
  {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&full_path, fs::Permissions::from_mode(0o600))
      .with_context(|| format!("set 0600 permissions on {}", full_path.display()))?;
  }

  let sha256 = hex::encode(Sha256::digest(&data));
  Ok(ManifestFileEntry {
    path: filename.to_string(),
    sha256,
    bytes: data.len(),
  })
}

#[tracing::instrument(skip_all)]
pub async fn run(command: PrivacyCommand, svc: &Services, json: bool) -> anyhow::Result<()> {
  match command {
    PrivacyCommand::ExportUser(args) => {
      let user_id = resolve_privacy_subject_id(&svc.pool, &args.id_or_email)
        .await
        .map_err(|err| anyhow::anyhow!("{err}"))?;
      let export = collect_user_privacy_export(&svc.pool, user_id)
        .await
        .map_err(|err| anyhow::anyhow!("{err}"))?;

      create_restricted_dir(&args.output)?;
      let files = vec![
        write_restricted_json(&args.output, "profile.json", &export.profile)?,
        write_restricted_json(&args.output, "preferences.json", &export.preferences)?,
        write_restricted_json(&args.output, "sessions.json", &export.sessions)?,
        write_restricted_json(&args.output, "connected_accounts.json", &export.connected_accounts)?,
        write_restricted_json(&args.output, "mfa_passkeys.json", &export.mfa_and_passkeys)?,
        write_restricted_json(&args.output, "memberships.json", &export.memberships)?,
        write_restricted_json(&args.output, "notifications.json", &export.notifications)?,
        write_restricted_json(&args.output, "authored_content.json", &export.authored_content)?,
        write_restricted_json(&args.output, "copilot_sessions.json", &export.copilot_sessions)?,
        write_restricted_json(&args.output, "calendar_accounts.json", &export.calendar_accounts)?,
        write_restricted_json(&args.output, "telemetry.json", &export.telemetry_events)?,
        write_restricted_json(&args.output, "audit_references.json", &export.audit_references)?,
      ];
      let manifest = PrivacyExportManifest {
        schema_version: 1,
        exported_at: Utc::now(),
        subject_user_id: user_id,
        files: files.clone(),
      };
      let _manifest_entry = write_restricted_json(&args.output, "manifest.json", &manifest)?;

      let summary = ExportSummary {
        subject_user_id: user_id,
        output_dir: args.output.display().to_string(),
        file_count: files.len(),
        manifest_path: args.output.join("manifest.json").display().to_string(),
      };
      if json {
        print_json(&summary);
      } else {
        print_table(&[
          SummaryRow {
            field: "subject_user_id".into(),
            value: summary.subject_user_id.to_string(),
          },
          SummaryRow {
            field: "output_dir".into(),
            value: summary.output_dir,
          },
          SummaryRow {
            field: "files".into(),
            value: summary.file_count.to_string(),
          },
          SummaryRow {
            field: "manifest".into(),
            value: summary.manifest_path,
          },
        ]);
      }
    }
    PrivacyCommand::EraseUser(args) => {
      if !args.confirm {
        bail!("account erasure is irreversible; pass --confirm to proceed");
      }
      let user_id = resolve_privacy_subject_id(&svc.pool, &args.id_or_email)
        .await
        .map_err(|err| anyhow::anyhow!("{err}"))?;

      let options = UserDeletionOptions {
        anonymize_name: args.anonymize_name.clone(),
        allow_shared_workspace_transfer_to_system: args.transfer_shared_to_system,
      };
      let commit = svc
        .admin_users
        .delete_with_options(user_id, options, AuditActor::system(), "cli")
        .await
        .map_err(|err| anyhow::anyhow!("{err}"))?;

      // Post-commit storage cleanup for captured avatar key (never logged or audited).
      let mut avatar_deleted = false;
      if let Some(ref avatar_key) = commit.avatar_key {
        let storage = svc.blob_storage()?;
        storage
          .delete_avatar(avatar_key)
          .await
          .map_err(|_| anyhow::anyhow!("account deleted in database, but failed to delete stored avatar object"))?;
        avatar_deleted = true;
      }

      let summary = EraseSummary {
        user_id: commit.user.id,
        retained_name: commit.user.name,
        revoked_sessions: commit.revoked_session_ids.len(),
        deleted_api_keys: commit.deleted_api_key_ids.len(),
        transferred_shared_workspaces: commit.transferred_shared_workspace_ids.len(),
        avatar_deleted,
      };
      if json {
        print_json(&summary);
      } else {
        print_table(&[
          SummaryRow {
            field: "user_id".into(),
            value: summary.user_id.to_string(),
          },
          SummaryRow {
            field: "retained_name".into(),
            value: summary.retained_name.unwrap_or_default(),
          },
          SummaryRow {
            field: "revoked_sessions".into(),
            value: summary.revoked_sessions.to_string(),
          },
          SummaryRow {
            field: "deleted_api_keys".into(),
            value: summary.deleted_api_keys.to_string(),
          },
          SummaryRow {
            field: "transferred_shared_workspaces".into(),
            value: summary.transferred_shared_workspaces.to_string(),
          },
          SummaryRow {
            field: "avatar_deleted".into(),
            value: summary.avatar_deleted.to_string(),
          },
        ]);
      }
    }
  }
  Ok(())
}
