// SPDX-License-Identifier: AGPL-3.0-or-later
//! Read-only operator access to the existing audit store.

use std::io::{self, BufWriter, Write};

use chrono::{DateTime, Utc};
use clap::{Args, Subcommand, ValueEnum};
use myoxus_application::audit::AuditExportRecord;
use myoxus_domain::audit::{AuditActorKind, AuditCategory, AuditCursor, AuditEntry, AuditFilter, AuditLogStore};
use myoxus_infrastructure::audit::PgAuditLogStore;
use serde::Serialize;
use sqlx::PgPool;
use tabled::Tabled;
use uuid::Uuid;

use crate::output::{print_json, print_table};

const EXPORT_PAGE_SIZE: i64 = 500;

#[derive(Subcommand)]
pub enum AuditCommand {
  /// List matching events, newest first (inclusive time bounds).
  List(AuditListArgs),
  /// Read one event by its UUID; missing events exit unsuccessfully.
  Get { id: Uuid },
  /// Stream matching events in ascending order using cursor pagination without
  /// the 500-row `list` cap; sensitive JSON leaves are recursively redacted.
  Export(AuditExportArgs),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum AuditExportFormat {
  Ndjson,
}

#[derive(Args)]
pub struct AuditFilterArgs {
  /// Inclusive lower timestamp bound (RFC 3339).
  #[arg(long)]
  from: Option<DateTime<Utc>>,
  /// Inclusive upper timestamp bound (RFC 3339).
  #[arg(long)]
  to: Option<DateTime<Utc>>,
  #[arg(long, value_parser = clap::builder::NonEmptyStringValueParser::new())]
  event_key_prefix: Option<String>,
  #[arg(long)]
  actor_user_id: Option<Uuid>,
  /// Actor origin: user, system or api_key.
  #[arg(long, value_parser = parse_actor_kind)]
  actor_kind: Option<AuditActorKind>,
  #[arg(long, value_parser = clap::builder::NonEmptyStringValueParser::new())]
  credential_type: Option<String>,
  #[arg(long, value_parser = clap::builder::NonEmptyStringValueParser::new())]
  credential_id: Option<String>,
  #[arg(long, value_parser = clap::builder::NonEmptyStringValueParser::new())]
  target_type: Option<String>,
  #[arg(long, requires = "target_type", value_parser = clap::builder::NonEmptyStringValueParser::new())]
  target_id: Option<String>,
  /// Stored audit category, e.g. auth, organization or database.
  #[arg(long, value_parser = parse_category)]
  category: Option<AuditCategory>,
  #[arg(long)]
  target_unit_id: Option<Uuid>,
}

impl AuditFilterArgs {
  fn validate_bounds(&self) -> Result<(), clap::Error> {
    if matches!((self.from, self.to), (Some(from), Some(to)) if from > to) {
      return Err(clap::Error::raw(
        clap::error::ErrorKind::ValueValidation,
        "--from must be earlier than or equal to --to",
      ));
    }
    Ok(())
  }

  fn into_filter(self) -> AuditFilter {
    AuditFilter {
      from: self.from,
      to: self.to,
      // The store uses SQL LIKE. A CLI prefix is literal, including the
      // underscores found in existing event names; it is not a wildcard query.
      event_key_prefix: self
        .event_key_prefix
        .map(|value| value.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")),
      actor_user_id: self.actor_user_id,
      actor_kind: self.actor_kind,
      credential_type: self.credential_type,
      credential_id: self.credential_id,
      target_type: self.target_type,
      target_id: self.target_id,
      category: self.category,
      target_unit_id: self.target_unit_id,
    }
  }
}

#[derive(Args)]
pub struct AuditListArgs {
  #[command(flatten)]
  filter: AuditFilterArgs,
  /// Maximum number of events (1–500).
  #[arg(long, default_value = "100", value_parser = clap::value_parser!(u16).range(1..=500))]
  limit: u16,
}

#[derive(Args)]
pub struct AuditExportArgs {
  /// Output serialization format.
  #[arg(long, value_enum, default_value_t = AuditExportFormat::Ndjson)]
  format: AuditExportFormat,
  #[command(flatten)]
  filter: AuditFilterArgs,
}

impl AuditCommand {
  /// Cross-argument validation runs before loading configuration or connecting.
  pub fn validate(&self) -> Result<(), clap::Error> {
    match self {
      Self::List(args) => args.filter.validate_bounds(),
      Self::Export(args) => args.filter.validate_bounds(),
      Self::Get { .. } => Ok(()),
    }
  }
}

fn parse_actor_kind(value: &str) -> Result<AuditActorKind, String> {
  value
    .parse()
    .map_err(|_| "expected user, system or api_key".to_string())
}

fn parse_category(value: &str) -> Result<AuditCategory, String> {
  value
    .parse()
    .map_err(|_| "expected a stored audit category".to_string())
}

// The trusted local CLI returns the complete persisted audit record, including
// historical payloads and labels. Keep diagnostics in tracing payload-free.
#[derive(Serialize)]
struct EntryOutput {
  id: Uuid,
  created_at: DateTime<Utc>,
  event_key: String,
  category: String,
  actor_user_id: Option<Uuid>,
  actor_label: Option<String>,
  actor_kind: AuditActorKind,
  credential_type: Option<String>,
  credential_id: Option<String>,
  target_type: Option<String>,
  target_id: Option<String>,
  target_label: Option<String>,
  target_unit_id: Option<Uuid>,
  old_value: Option<serde_json::Value>,
  new_value: Option<serde_json::Value>,
  metadata: Option<serde_json::Value>,
}

impl From<AuditEntry> for EntryOutput {
  fn from(entry: AuditEntry) -> Self {
    // Exhaustive destructuring makes a new stored field a compiler error here
    // until the complete CLI output has been extended too.
    let AuditEntry {
      id,
      created_at,
      event_key,
      category,
      actor_user_id,
      actor_label,
      actor_kind,
      credential_type,
      credential_id,
      target_type,
      target_id,
      target_label,
      target_unit_id,
      old_value,
      new_value,
      metadata,
    } = entry;
    Self {
      id,
      created_at,
      event_key,
      category: category.to_string(),
      actor_user_id,
      actor_label,
      actor_kind,
      credential_type,
      credential_id,
      target_type,
      target_id,
      target_label,
      target_unit_id,
      old_value,
      new_value,
      metadata,
    }
  }
}

#[derive(Tabled)]
struct DetailRow {
  field: String,
  value: String,
}

#[tracing::instrument(skip_all)]
pub async fn run(command: AuditCommand, pool: &PgPool, json: bool) -> anyhow::Result<()> {
  let store = PgAuditLogStore::new(pool.clone());
  match command {
    AuditCommand::List(args) => {
      let filter = args.filter.into_filter();
      let entries: Vec<EntryOutput> = store
        .list(filter, 0, i64::from(args.limit))
        .await
        .map_err(|_| anyhow::anyhow!("could not read audit log"))?
        .into_iter()
        .map(EntryOutput::from)
        .collect();
      if json {
        print_json(&entries);
      } else {
        if entries.is_empty() {
          print_table::<DetailRow>(&[]);
        }
        for entry in &entries {
          print_entry(entry)?;
        }
      }
    }
    AuditCommand::Export(args) => {
      let AuditExportFormat::Ndjson = args.format;
      let filter = args.filter.into_filter();
      let stdout = io::stdout();
      let mut writer = BufWriter::new(stdout.lock());
      let mut cursor: Option<AuditCursor> = None;
      loop {
        let page = store
          .list_cursor(filter.clone(), cursor, EXPORT_PAGE_SIZE)
          .await
          .map_err(|_| anyhow::anyhow!("could not export audit log"))?;
        if page.is_empty() {
          break;
        }
        for entry in &page {
          let record = AuditExportRecord::from(entry);
          serde_json::to_writer(&mut writer, &record)?;
          writer.write_all(b"\n")?;
        }
        writer.flush()?;
        let last = page.last().expect("non-empty page");
        cursor = Some(AuditCursor {
          created_at: last.created_at,
          id: last.id,
        });
        if (page.len() as i64) < EXPORT_PAGE_SIZE {
          break;
        }
      }
      writer.flush()?;
    }
    AuditCommand::Get { id } => {
      let entry = store
        .get_by_id(id)
        .await
        .map_err(|_| anyhow::anyhow!("could not read audit log"))?
        .ok_or_else(|| anyhow::anyhow!("audit entry not found: {id}"))?;
      let entry = EntryOutput::from(entry);
      if json {
        print_json(&entry);
      } else {
        print_entry(&entry)?;
      }
    }
  }
  Ok(())
}

fn print_entry(entry: &EntryOutput) -> anyhow::Result<()> {
  let value = serde_json::to_value(entry)?;
  let fields = value.as_object().expect("audit entry serializes as an object");
  let rows = fields
    .iter()
    .map(|(field, value)| {
      let value = match value {
        serde_json::Value::String(text) => text.clone(),
        value => serde_json::to_string_pretty(value)?,
      };
      Ok(DetailRow {
        field: field.clone(),
        value,
      })
    })
    .collect::<anyhow::Result<Vec<_>>>()?;
  print_table(&rows);
  Ok(())
}
