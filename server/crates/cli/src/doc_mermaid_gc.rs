// SPDX-License-Identifier: AGPL-3.0-or-later
//! Trusted local CLI for scanning and pruning orphaned Mermaid GFX elements
//! stored on `myoxus:surface` blocks.
//!
//! Default mode is a read-only dry-run. Passing `--apply` appends one minimal
//! revision-checked Yjs delete update per affected document through
//! [`myoxus_application::doc::DocService::push_revision_checked_update`],
//! preserving concurrent-edit safety and cache invalidation.

use anyhow::{Context, bail};
use clap::Args;
use myoxus_application::auth::AuthError;
use myoxus_application::doc::{DocRevisionCheckedUpdateOutcome, canonical_yjs_revision};
use serde::Serialize;
use sqlx::FromRow;
use tabled::Tabled;
use tracing::{info, instrument, warn};
use uuid::Uuid;

use crate::output::print_output;
use crate::services::Services;

const MAX_SCAN_DOCS: u32 = 1_000;

#[derive(Args, Debug)]
pub struct MermaidGcArgs {
  /// Restrict scanning to one workspace UUID.
  #[arg(long)]
  pub workspace_id: Option<String>,
  /// Inspect only one internal document UUID.
  #[arg(long)]
  pub doc_id: Option<String>,
  /// Inspect one workspace-local external document key (requires --workspace-id).
  #[arg(long)]
  pub external_doc_id: Option<String>,
  /// Continue strictly after this internal document UUID during batch scans.
  #[arg(long)]
  pub after: Option<String>,
  /// Maximum number of documents to inspect in one run (1..=1000).
  #[arg(long, default_value_t = 100)]
  pub limit: u32,
  /// Only emit rows that have orphaned Mermaid elements, stale revisions, or errors.
  #[arg(long, default_value_t = false)]
  pub only_orphans: bool,
  /// Persist revision-checked delete updates. Omit for the default dry-run.
  #[arg(long, default_value_t = false)]
  pub apply: bool,
}

#[derive(Debug, FromRow)]
struct CandidateDoc {
  id: Uuid,
  workspace_id: Uuid,
  external_id: String,
}

#[derive(Debug, Serialize, Tabled)]
pub struct MermaidGcRow {
  pub workspace_id: String,
  pub doc_id: String,
  pub external_id: String,
  pub orphans: usize,
  pub outcome: String,
  pub detail: String,
}

#[instrument(
  skip(services),
  fields(apply = args.apply, limit = args.limit, only_orphans = args.only_orphans)
)]
pub async fn run(args: MermaidGcArgs, services: &Services, json: bool) -> anyhow::Result<()> {
  if args.limit == 0 || args.limit > MAX_SCAN_DOCS {
    bail!("--limit must be between 1 and {MAX_SCAN_DOCS}");
  }

  let workspace_id = parse_optional_uuid(args.workspace_id.as_deref(), "workspace-id")?;
  let doc_id = parse_optional_uuid(args.doc_id.as_deref(), "doc-id")?;
  let after = parse_optional_uuid(args.after.as_deref(), "after")?;
  let external_doc_id = args
    .external_doc_id
    .as_deref()
    .map(validate_external_doc_id)
    .transpose()?;

  if external_doc_id.is_some() && workspace_id.is_none() {
    bail!("--external-doc-id requires --workspace-id");
  }
  if doc_id.is_some() && external_doc_id.is_some() {
    bail!("pass either --doc-id or --external-doc-id, not both");
  }

  let candidates = sqlx::query_as::<_, CandidateDoc>(
    r#"
    SELECT id, workspace_id, external_id
    FROM docs
    WHERE workspace_id IS NOT NULL
      AND is_workspace_root = FALSE
      AND deleted_at IS NULL
      AND ($1::uuid IS NULL OR workspace_id = $1)
      AND ($2::uuid IS NULL OR id = $2)
      AND ($3::text IS NULL OR external_id = $3)
      AND ($4::uuid IS NULL OR id > $4)
    ORDER BY id
    LIMIT $5
    "#,
  )
  .bind(workspace_id)
  .bind(doc_id)
  .bind(external_doc_id.as_deref())
  .bind(after)
  .bind(i64::from(args.limit))
  .fetch_all(&services.pool)
  .await
  .context("scan candidate documents for Mermaid orphan GC")?;

  if candidates.is_empty() && (doc_id.is_some() || external_doc_id.is_some()) {
    bail!("matching active workspace document not found");
  }

  let mut rows = Vec::with_capacity(candidates.len());
  for candidate in &candidates {
    let row = inspect_or_prune_doc(candidate, services, args.apply).await;
    let should_emit = !args.only_orphans || row.orphans > 0 || row.outcome != "clean";
    if should_emit {
      rows.push(row);
    }
  }

  info!(
    scanned = candidates.len(),
    emitted = rows.len(),
    apply = args.apply,
    "CLI Mermaid orphan GC completed"
  );
  print_output(&rows, json);
  if !json && let Some(next_after) = next_scan_cursor(&candidates, args.limit) {
    println!("next cursor (--after): {next_after}");
  }
  Ok(())
}

async fn inspect_or_prune_doc(candidate: &CandidateDoc, services: &Services, apply: bool) -> MermaidGcRow {
  let current = match services
    .doc
    .load_full_doc_consistent(candidate.workspace_id, candidate.id)
    .await
  {
    Ok(bytes) => bytes,
    Err(AuthError::NotFound(_)) => {
      return row(candidate, 0, "clean", "no persisted Yjs state");
    }
    Err(err) => {
      warn!(
        workspace_id = %candidate.workspace_id,
        doc_id = %candidate.id,
        error = %err,
        "failed to load document for Mermaid orphan GC"
      );
      return row(candidate, 0, "error", format!("load failed: {err}"));
    }
  };

  let pruned = match yjs::prune_orphaned_mermaid_surface_elements(&current) {
    Ok(result) => result,
    Err(err) => {
      warn!(
        workspace_id = %candidate.workspace_id,
        doc_id = %candidate.id,
        error = %err,
        "invalid Yjs payload during Mermaid orphan GC"
      );
      return row(candidate, 0, "error", format!("decode failed: {err}"));
    }
  };

  let orphan_count = pruned.orphan_element_ids.len();
  let Some(delta) = pruned.delta else {
    return row(candidate, 0, "clean", "no orphaned Mermaid elements");
  };

  if !apply {
    return row(
      candidate,
      orphan_count,
      "would-prune",
      format!("dry-run: {} orphaned surface element(s)", orphan_count),
    );
  }

  let expected_revision = match canonical_yjs_revision(&current) {
    Ok(revision) => revision,
    Err(err) => {
      return row(candidate, orphan_count, "error", format!("revision hash failed: {err}"));
    }
  };

  match services
    .doc
    .push_revision_checked_update(candidate.workspace_id, candidate.id, &expected_revision, delta)
    .await
  {
    Ok(DocRevisionCheckedUpdateOutcome::Appended { sequence }) => {
      info!(
        workspace_id = %candidate.workspace_id,
        doc_id = %candidate.id,
        orphans = orphan_count,
        sequence,
        "pruned orphaned Mermaid surface elements"
      );
      row(
        candidate,
        orphan_count,
        "pruned",
        format!("appended cleanup update at sequence {sequence}"),
      )
    }
    Ok(DocRevisionCheckedUpdateOutcome::Stale { .. }) => row(
      candidate,
      orphan_count,
      "stale",
      "document changed concurrently; rerun to retry",
    ),
    Err(err) => {
      warn!(
        workspace_id = %candidate.workspace_id,
        doc_id = %candidate.id,
        error = %err,
        "failed to append Mermaid orphan cleanup update"
      );
      row(candidate, orphan_count, "error", format!("persist failed: {err}"))
    }
  }
}

fn row(candidate: &CandidateDoc, orphans: usize, outcome: &str, detail: impl Into<String>) -> MermaidGcRow {
  MermaidGcRow {
    workspace_id: candidate.workspace_id.to_string(),
    doc_id: candidate.id.to_string(),
    external_id: candidate.external_id.clone(),
    orphans,
    outcome: outcome.to_string(),
    detail: detail.into(),
  }
}

fn next_scan_cursor(candidates: &[CandidateDoc], limit: u32) -> Option<Uuid> {
  if candidates.len() >= usize::try_from(limit).unwrap_or(usize::MAX) {
    candidates.last().map(|doc| doc.id)
  } else {
    None
  }
}

fn validate_external_doc_id(value: &str) -> anyhow::Result<String> {
  let trimmed = value.trim();
  if trimmed.is_empty() {
    bail!("--external-doc-id must not be empty");
  }
  myoxus_domain::document_key::DocumentKey::parse(trimmed.to_string())
    .map(myoxus_domain::document_key::DocumentKey::into_string)
    .map_err(anyhow::Error::msg)
}

fn parse_optional_uuid(value: Option<&str>, flag: &str) -> anyhow::Result<Option<Uuid>> {
  value
    .map(|raw| {
      let trimmed = raw.trim();
      if trimmed.is_empty() {
        bail!("--{flag} must not be empty");
      }
      Uuid::parse_str(trimmed).with_context(|| format!("invalid --{flag} UUID: {trimmed}"))
    })
    .transpose()
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn parse_optional_uuid_rejects_empty_and_invalid_values() {
    assert!(parse_optional_uuid(None, "workspace-id").unwrap().is_none());
    assert!(parse_optional_uuid(Some("   "), "workspace-id").is_err());
    assert!(parse_optional_uuid(Some("not-a-uuid"), "doc-id").is_err());
    let sample = Uuid::new_v4();
    assert_eq!(
      parse_optional_uuid(Some(&sample.to_string()), "doc-id").unwrap(),
      Some(sample)
    );
  }

  #[test]
  fn validate_external_doc_id_and_pagination_cursor_contract() {
    assert!(validate_external_doc_id("   ").is_err());
    assert_eq!(
      validate_external_doc_id("xI9oCq_jr8CTAjeoM5ChA").unwrap(),
      "xI9oCq_jr8CTAjeoM5ChA"
    );

    let first = Uuid::new_v4();
    let second = Uuid::new_v4();
    let docs = vec![
      CandidateDoc {
        id: first,
        workspace_id: Uuid::new_v4(),
        external_id: "a".to_string(),
      },
      CandidateDoc {
        id: second,
        workspace_id: Uuid::new_v4(),
        external_id: "b".to_string(),
      },
    ];
    assert_eq!(next_scan_cursor(&docs, 2), Some(second));
    assert_eq!(next_scan_cursor(&docs, 3), None);
  }
}
