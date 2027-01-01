// SPDX-License-Identifier: AGPL-3.0-or-later
//! `myoxus-cli templates overrides` subcommands (`list`, `export`, `import`,
//! `reset`) for sparse Mail and Standard HTML template slot overrides (`UT10-04`).
//!
//! Shares the exact validation, sparse-skip, transactional batch commit, and
//! deterministic ZIP export helpers from `myoxus_infrastructure::template_slot_override`.

use std::path::PathBuf;

use anyhow::{Context, bail};
use clap::{Args, Subcommand, ValueEnum};
use serde::Serialize;
use sha2::{Digest, Sha256};
use tabled::Tabled;

use myoxus_domain::audit::{AuditActor, AuditCategory, AuditEvent, AuditTarget};
use myoxus_domain::template_slot_override::{TemplateSlotDiagnostic, TemplateSlotScope, TemplateSlotStatus};
use myoxus_infrastructure::template_slot_override::{
  MAX_SLOT_IMPORT_ZIP_BYTES, TemplateSlotExportVariant, slot_group_and_locale,
};

use crate::output::{print_json, print_output};
use crate::services::Services;

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CliSlotScope {
  Mail,
  Html,
}

impl From<CliSlotScope> for TemplateSlotScope {
  fn from(value: CliSlotScope) -> Self {
    match value {
      CliSlotScope::Mail => Self::Mail,
      CliSlotScope::Html => Self::Html,
    }
  }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CliExportVariant {
  System,
  Effective,
}

impl From<CliExportVariant> for TemplateSlotExportVariant {
  fn from(value: CliExportVariant) -> Self {
    match value {
      CliExportVariant::System => Self::System,
      CliExportVariant::Effective => Self::Effective,
    }
  }
}

/// Subcommands under `myoxus-cli templates overrides`.
#[derive(Subcommand, Debug)]
pub enum OverridesCommand {
  /// List every editable slot and its live status (`system`, `overridden`, `incompatible`).
  List(OverridesListArgs),
  /// Export all editable slots as a deterministic `.zip` archive (`system` or `effective`).
  Export(OverridesExportArgs),
  /// Import a sparse `.zip` archive of slot overrides in one transaction (skipping unchanged defaults).
  Import(OverridesImportArgs),
  /// Reset one slot override (or `--all` for the scope) back to the system release default.
  Reset(OverridesResetArgs),
}

#[derive(Args, Debug)]
pub struct OverridesListArgs {
  /// Template override scope (`mail` or `html`).
  #[arg(long, value_enum)]
  pub scope: CliSlotScope,
}

#[derive(Args, Debug)]
pub struct OverridesExportArgs {
  /// Template override scope (`mail` or `html`).
  #[arg(long, value_enum)]
  pub scope: CliSlotScope,
  /// Export variant: `system` (pure release defaults) or `effective` (system + active overrides).
  #[arg(long, value_enum, default_value_t = CliExportVariant::Effective)]
  pub variant: CliExportVariant,
  /// Output `.zip` file path (defaults to `myoxus-<scope>-templates-<variant>.zip` in cwd).
  #[arg(long, short = 'o')]
  pub output: Option<PathBuf>,
}

#[derive(Args, Debug)]
pub struct OverridesImportArgs {
  /// Template override scope (`mail` or `html`).
  #[arg(long, value_enum)]
  pub scope: CliSlotScope,
  /// Path to the sparse `.zip` archive containing editable slot files.
  pub archive_path: PathBuf,
}

#[derive(Args, Debug)]
pub struct OverridesResetArgs {
  /// Template override scope (`mail` or `html`).
  #[arg(long, value_enum)]
  pub scope: CliSlotScope,
  /// Specific canonical slot path to reset (e.g. `de/verify-email.html` or `assets/public.css`).
  #[arg(conflicts_with = "all")]
  pub slot_path: Option<String>,
  /// Reset every override in the selected scope back to system defaults.
  #[arg(long)]
  pub all: bool,
}

#[derive(Tabled, Serialize)]
struct SlotRow {
  slot_path: String,
  group: String,
  locale: String,
  status: String,
  system_sha256: String,
  override_sha256: String,
  incompatibility_reason: String,
}

fn to_row(d: TemplateSlotDiagnostic) -> SlotRow {
  let (group, locale) = slot_group_and_locale(d.scope, &d.slot_path);
  let status = match d.status {
    TemplateSlotStatus::System => "system",
    TemplateSlotStatus::Overridden => "overridden",
    TemplateSlotStatus::Incompatible => "incompatible",
  };
  SlotRow {
    slot_path: d.slot_path,
    group: group.to_owned(),
    locale: locale.unwrap_or_else(|| "-".to_owned()),
    status: status.to_owned(),
    system_sha256: d.system_sha256.chars().take(12).collect(),
    override_sha256: d
      .override_sha256
      .map(|s| s.chars().take(12).collect())
      .unwrap_or_else(|| "-".to_owned()),
    incompatibility_reason: d.incompatibility_reason.unwrap_or_default(),
  }
}

fn cli_audit_target(scope: TemplateSlotScope, slot_path: Option<&str>) -> AuditTarget {
  let target_id = match slot_path {
    Some(slot) => format!("{}:{slot}", scope.as_str()),
    None => scope.as_str().to_owned(),
  };
  AuditTarget {
    target_type: "template_slot_override".to_owned(),
    target_id: target_id.clone(),
    target_label: Some(target_id),
  }
}

pub async fn run(cmd: OverridesCommand, svc: &Services, json: bool) -> anyhow::Result<()> {
  match cmd {
    OverridesCommand::List(args) => {
      let scope: TemplateSlotScope = args.scope.into();
      let diagnostics = match scope {
        TemplateSlotScope::Mail => svc.mail_overlay_catalog().await?.diagnostics(),
        TemplateSlotScope::Html => svc.html_overlay_catalog().await?.diagnostics(),
      };
      if json {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct JsonSlot {
          scope: &'static str,
          slot_path: String,
          group: &'static str,
          locale: Option<String>,
          status: &'static str,
          system_sha256: String,
          override_sha256: Option<String>,
          incompatibility_reason: Option<String>,
          updated_by: Option<uuid::Uuid>,
          updated_at: Option<chrono::DateTime<chrono::Utc>>,
        }
        let payload: Vec<JsonSlot> = diagnostics
          .into_iter()
          .map(|d| {
            let (group, locale) = slot_group_and_locale(d.scope, &d.slot_path);
            let status = match d.status {
              TemplateSlotStatus::System => "system",
              TemplateSlotStatus::Overridden => "overridden",
              TemplateSlotStatus::Incompatible => "incompatible",
            };
            JsonSlot {
              scope: d.scope.as_str(),
              slot_path: d.slot_path,
              group,
              locale,
              status,
              system_sha256: d.system_sha256,
              override_sha256: d.override_sha256,
              incompatibility_reason: d.incompatibility_reason,
              updated_by: d.updated_by,
              updated_at: d.updated_at,
            }
          })
          .collect();
        print_json(&payload);
      } else {
        let rows: Vec<SlotRow> = diagnostics.into_iter().map(to_row).collect();
        print_output(&rows, false);
      }
      Ok(())
    }

    OverridesCommand::Export(args) => {
      let scope: TemplateSlotScope = args.scope.into();
      let variant: TemplateSlotExportVariant = args.variant.into();
      let exported = match scope {
        TemplateSlotScope::Mail => svc
          .mail_overlay_catalog()
          .await?
          .export_zip(variant)
          .map_err(anyhow::Error::msg)?,
        TemplateSlotScope::Html => svc
          .html_overlay_catalog()
          .await?
          .export_zip(variant)
          .map_err(anyhow::Error::msg)?,
      };
      let out_path = args.output.unwrap_or_else(|| PathBuf::from(&exported.filename));
      if let Some(parent) = out_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).with_context(|| format!("create parent directory {}", parent.display()))?;
      }
      std::fs::write(&out_path, &exported.bytes)
        .with_context(|| format!("write exported slot ZIP to {}", out_path.display()))?;

      if json {
        print_json(&serde_json::json!({
          "scope": scope.as_str(),
          "variant": variant.as_str(),
          "output": out_path.display().to_string(),
          "fileCount": exported.file_count,
          "bytes": exported.bytes.len(),
          "sha256": exported.sha256,
        }));
      } else {
        println!(
          "Exported {} {} template slots ({}) to {} ({} bytes, sha256={})",
          exported.file_count,
          scope.as_str(),
          variant.as_str(),
          out_path.display(),
          exported.bytes.len(),
          exported.sha256
        );
      }
      Ok(())
    }

    OverridesCommand::Import(args) => {
      let scope: TemplateSlotScope = args.scope.into();
      let meta = std::fs::metadata(&args.archive_path)
        .with_context(|| format!("stat archive {}", args.archive_path.display()))?;
      if !meta.is_file() {
        bail!("archive {} is not a regular file", args.archive_path.display());
      }
      if meta.len() > MAX_SLOT_IMPORT_ZIP_BYTES as u64 {
        bail!(
          "archive {} exceeds {} byte limit",
          args.archive_path.display(),
          MAX_SLOT_IMPORT_ZIP_BYTES
        );
      }
      let zip_bytes =
        std::fs::read(&args.archive_path).with_context(|| format!("read archive {}", args.archive_path.display()))?;
      let archive_sha256 = hex::encode(Sha256::digest(&zip_bytes));

      let summary = match scope {
        TemplateSlotScope::Mail => svc
          .mail_overlay_catalog()
          .await?
          .import_overrides_zip(&svc.pool, &zip_bytes, None)
          .await
          .map_err(anyhow::Error::msg)?,
        TemplateSlotScope::Html => svc
          .html_overlay_catalog()
          .await?
          .import_overrides_zip(&svc.pool, &zip_bytes, None)
          .await
          .map_err(anyhow::Error::msg)?,
      };

      svc
        .audit
        .record(AuditEvent::mutation(
          "template_slot_override.import_zip",
          AuditCategory::Template,
          Some(cli_audit_target(scope, None)),
          AuditActor::system(),
          None,
          Some(serde_json::json!({
            "source": "cli",
            "scope": scope.as_str(),
            "archiveSha256": archive_sha256,
            "importedCount": summary.imported_count,
            "skippedUnchangedCount": summary.skipped_unchanged_count,
            "deletedCount": summary.deleted_count,
            "activeOverrideCount": summary.active_override_count,
            "importedSlots": summary.imported_slots,
            "deletedSlots": summary.deleted_slots,
          })),
        ))
        .await;

      if json {
        print_json(&serde_json::json!({
          "scope": scope.as_str(),
          "importedCount": summary.imported_count,
          "skippedUnchangedCount": summary.skipped_unchanged_count,
          "deletedCount": summary.deleted_count,
          "activeOverrideCount": summary.active_override_count,
          "importedSlots": summary.imported_slots,
          "deletedSlots": summary.deleted_slots,
        }));
      } else {
        println!(
          "Imported {} {} overrides (skipped {} unchanged defaults, deleted {} reverted overrides; {} active overrides)",
          summary.imported_count,
          scope.as_str(),
          summary.skipped_unchanged_count,
          summary.deleted_count,
          summary.active_override_count
        );
      }
      Ok(())
    }

    OverridesCommand::Reset(args) => {
      let scope: TemplateSlotScope = args.scope.into();
      if args.all {
        let deleted = match scope {
          TemplateSlotScope::Mail => svc
            .mail_overlay_catalog()
            .await?
            .reset_all_overrides(&svc.pool)
            .await
            .map_err(anyhow::Error::msg)?,
          TemplateSlotScope::Html => svc
            .html_overlay_catalog()
            .await?
            .reset_all_overrides(&svc.pool)
            .await
            .map_err(anyhow::Error::msg)?,
        };
        svc
          .audit
          .record(AuditEvent::mutation(
            "template_slot_override.reset_all",
            AuditCategory::Template,
            Some(cli_audit_target(scope, None)),
            AuditActor::system(),
            None,
            Some(serde_json::json!({
              "source": "cli",
              "scope": scope.as_str(),
              "deletedCount": deleted,
            })),
          ))
          .await;
        if json {
          print_json(&serde_json::json!({
            "scope": scope.as_str(),
            "all": true,
            "deletedCount": deleted,
          }));
        } else {
          println!(
            "Reset {deleted} {} template slot override(s) to system defaults.",
            scope.as_str()
          );
        }
        return Ok(());
      }

      let Some(slot_path) = args.slot_path else {
        bail!("provide a <slot-path> or pass --all to reset every override in the scope");
      };

      let (_diag, removed) = match scope {
        TemplateSlotScope::Mail => svc
          .mail_overlay_catalog()
          .await?
          .reset_override(&svc.pool, &slot_path)
          .await
          .map_err(anyhow::Error::msg)?,
        TemplateSlotScope::Html => svc
          .html_overlay_catalog()
          .await?
          .reset_override(&svc.pool, &slot_path)
          .await
          .map_err(anyhow::Error::msg)?,
      };
      svc
        .audit
        .record(AuditEvent::mutation(
          "template_slot_override.reset",
          AuditCategory::Template,
          Some(cli_audit_target(scope, Some(&slot_path))),
          AuditActor::system(),
          None,
          Some(serde_json::json!({
            "source": "cli",
            "scope": scope.as_str(),
            "slotPath": slot_path,
            "removed": removed,
          })),
        ))
        .await;
      if json {
        print_json(&serde_json::json!({
          "scope": scope.as_str(),
          "slotPath": slot_path,
          "removed": removed,
        }));
      } else if removed {
        println!("Reset {} slot `{slot_path}` to system default.", scope.as_str());
      } else {
        println!("Slot `{slot_path}` ({}) was already at system default.", scope.as_str());
      }
      Ok(())
    }
  }
}
