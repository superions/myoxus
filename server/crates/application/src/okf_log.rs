// SPDX-License-Identifier: AGPL-3.0-or-later
//! Application projection of document version history into OKF v0.3 `log.md`.
//!
//! Feeds `myoxus_okf::log::render_log_md` from canonical `document_version`
//! rows with an optional `Created`/`Updated` fallback for unversioned
//! documents. Actor names are resolved exclusively from `users.name` (sanitized
//! single-line display names) and **never** fall back to email addresses.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};
use myoxus_domain::entities::{DocumentVersion, DocumentVersionEvent, DocumentVersionKind};
use myoxus_domain::repositories::DocumentVersionRepository;
use myoxus_okf::{OkfLogEntry, render_log_md, sanitize_log_segment};
use uuid::Uuid;

use crate::auth::AuthStore;

/// Default maximum number of entries included in one exported `log.md`.
pub const DEFAULT_MAX_OKF_LOG_ENTRIES: usize = 500;

/// Metadata for one exported document participating in OKF `log.md`.
#[derive(Debug, Clone)]
pub struct OkfLogDocumentInput {
  pub doc_id: Uuid,
  pub title: String,
  pub rel_path: String,
  pub created_at: DateTime<Utc>,
  pub updated_at: DateTime<Utc>,
  pub created_by: Option<Uuid>,
  pub updated_by: Option<Uuid>,
}

/// Configuration for projecting document history into OKF `log.md`.
#[derive(Debug, Clone, Copy)]
pub struct OkfLogOptions {
  /// Emit `Created` / `Updated` fallback entries for documents without named
  /// `document_version` rows.
  pub include_unversioned_fallback: bool,
  /// Maximum number of entries emitted in `log.md` (newest first).
  pub max_entries: usize,
}

impl Default for OkfLogOptions {
  fn default() -> Self {
    Self {
      include_unversioned_fallback: true,
      max_entries: DEFAULT_MAX_OKF_LOG_ENTRIES,
    }
  }
}

/// Sanitize one `users.name` display value for single-line `log.md` emission.
///
/// Empty/blank strings return `None`. Callers must supply `users.name` only —
/// never `users.email`.
pub fn sanitize_actor_display_name(name: Option<&str>) -> Option<String> {
  let clean = sanitize_log_segment(name?);
  (!clean.is_empty()).then_some(clean)
}

/// Load sanitized `users.name` display names for a set of user IDs.
///
/// Users without a non-empty `name` are omitted; `email` is never exposed.
pub async fn load_actor_display_names(auth: &dyn AuthStore, user_ids: &[Uuid]) -> HashMap<Uuid, String> {
  if user_ids.is_empty() {
    return HashMap::new();
  }
  let mut unique = Vec::with_capacity(user_ids.len());
  let mut seen = HashSet::new();
  for &id in user_ids {
    if seen.insert(id) {
      unique.push(id);
    }
  }
  let Ok(users) = auth.get_users_by_ids(&unique).await else {
    return HashMap::new();
  };
  users
    .into_iter()
    .filter_map(|(id, user)| sanitize_actor_display_name(user.name.as_deref()).map(|name| (id, name)))
    .collect()
}

/// Build deterministic `OkfLogEntry` items from preloaded documents, their
/// named `document_version` rows, and sanitized `users.name` display names.
pub fn build_okf_log_entries(
  documents: &[OkfLogDocumentInput],
  versions_by_doc: &HashMap<Uuid, Vec<DocumentVersion>>,
  actor_names: &HashMap<Uuid, String>,
  options: OkfLogOptions,
) -> Vec<OkfLogEntry> {
  let mut entries = Vec::new();

  for doc in documents {
    let versions = versions_by_doc.get(&doc.doc_id).map(Vec::as_slice).unwrap_or(&[]);
    if !versions.is_empty() {
      for version in versions {
        let actor = actor_names
          .get(&version.created_by)
          .and_then(|name| sanitize_actor_display_name(Some(name)));
        entries.push(OkfLogEntry {
          date: version.created_at.date_naive(),
          timestamp: Some(version.created_at),
          kind: version_log_kind(version).to_string(),
          title: doc.title.clone(),
          rel_path: doc.rel_path.clone(),
          summary: version_log_summary(version),
          actor,
        });
      }
    } else if options.include_unversioned_fallback {
      let created_actor = doc
        .created_by
        .and_then(|id| actor_names.get(&id))
        .and_then(|name| sanitize_actor_display_name(Some(name)));
      entries.push(OkfLogEntry {
        date: doc.created_at.date_naive(),
        timestamp: Some(doc.created_at),
        kind: "Created".to_string(),
        title: doc.title.clone(),
        rel_path: doc.rel_path.clone(),
        summary: None,
        actor: created_actor,
      });
      if doc.updated_at.timestamp() > doc.created_at.timestamp() {
        let updated_actor = doc
          .updated_by
          .or(doc.created_by)
          .and_then(|id| actor_names.get(&id))
          .and_then(|name| sanitize_actor_display_name(Some(name)));
        entries.push(OkfLogEntry {
          date: doc.updated_at.date_naive(),
          timestamp: Some(doc.updated_at),
          kind: "Updated".to_string(),
          title: doc.title.clone(),
          rel_path: doc.rel_path.clone(),
          summary: None,
          actor: updated_actor,
        });
      }
    }
  }

  // Deterministic newest-first ordering before bounding total count.
  entries.sort_by(|a, b| {
    b.date
      .cmp(&a.date)
      .then_with(|| b.timestamp.cmp(&a.timestamp))
      .then_with(|| a.rel_path.cmp(&b.rel_path))
      .then_with(|| a.kind.cmp(&b.kind))
      .then_with(|| a.title.cmp(&b.title))
      .then_with(|| a.summary.cmp(&b.summary))
  });
  if options.max_entries > 0 && entries.len() > options.max_entries {
    entries.truncate(options.max_entries);
  }
  entries
}

/// Render deterministic OKF v0.3 `log.md` (strictly without frontmatter) from
/// preloaded documents, versions, and sanitized `users.name` display names.
pub fn render_okf_log_md(
  documents: &[OkfLogDocumentInput],
  versions_by_doc: &HashMap<Uuid, Vec<DocumentVersion>>,
  actor_names: &HashMap<Uuid, String>,
  options: OkfLogOptions,
) -> String {
  let entries = build_okf_log_entries(documents, versions_by_doc, actor_names, options);
  render_log_md(&entries)
}

/// Load `document_version` rows and sanitized `users.name` display names for
/// the given exported documents and render a deterministic OKF v0.3 `log.md`.
///
/// Missing version repositories or user lookups degrade gracefully to
/// unversioned fallback / omitted actor names without failing export.
#[tracing::instrument(skip_all, fields(document_count = documents.len()))]
pub async fn collect_and_render_okf_log_md(
  documents: &[OkfLogDocumentInput],
  version_repo: Option<&dyn DocumentVersionRepository>,
  auth_store: Option<&dyn AuthStore>,
  options: OkfLogOptions,
) -> String {
  let mut versions_by_doc: HashMap<Uuid, Vec<DocumentVersion>> = HashMap::new();
  let mut actor_ids: Vec<Uuid> = Vec::new();

  for doc in documents {
    if let Some(repo) = version_repo
      && let Ok(versions) = repo.list_for_doc(doc.doc_id).await
      && !versions.is_empty()
    {
      for version in &versions {
        actor_ids.push(version.created_by);
      }
      versions_by_doc.insert(doc.doc_id, versions);
      continue;
    }
    if options.include_unversioned_fallback {
      if let Some(id) = doc.created_by {
        actor_ids.push(id);
      }
      if let Some(id) = doc.updated_by {
        actor_ids.push(id);
      }
    }
  }

  let actor_names = match auth_store {
    Some(auth) => load_actor_display_names(auth, &actor_ids).await,
    None => HashMap::new(),
  };

  render_okf_log_md(documents, &versions_by_doc, &actor_names, options)
}

fn version_log_kind(version: &DocumentVersion) -> &'static str {
  match version.kind {
    DocumentVersionKind::Published => "Published",
    DocumentVersionKind::Restored => "Restored",
    DocumentVersionKind::Milestone => "Milestone",
    DocumentVersionKind::Exported => "Exported",
    DocumentVersionKind::Checkpoint => match version.event {
      DocumentVersionEvent::Publish => "Published",
      DocumentVersionEvent::Restore => "Restored",
      _ => "Version",
    },
  }
}

fn version_log_summary(version: &DocumentVersion) -> Option<String> {
  let label = sanitize_log_segment(&version.label);
  let desc = version
    .description
    .as_deref()
    .map(sanitize_log_segment)
    .filter(|s| !s.is_empty());
  match (label.is_empty(), desc) {
    (false, Some(description)) => Some(format!("{label}: {description}")),
    (false, None) => Some(label),
    (true, Some(description)) => Some(description),
    (true, None) => None,
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use chrono::TimeZone;
  use serde_json::json;

  fn version_fixture(
    doc_id: Uuid,
    created_by: Uuid,
    created_at: DateTime<Utc>,
    label: &str,
    description: Option<&str>,
    kind: DocumentVersionKind,
  ) -> DocumentVersion {
    DocumentVersion {
      id: Uuid::new_v4(),
      doc_id,
      workspace_id: Uuid::new_v4(),
      doc_history_id: 1,
      version_no: Some(1),
      label: label.to_string(),
      description: description.map(str::to_string),
      event: DocumentVersionEvent::Manual,
      kind,
      created_by,
      created_at,
      updated_by: None,
      updated_at: None,
      is_pinned: false,
      is_protected: false,
      policy_id: None,
      policy_snapshot: json!({}),
      content_hash: None,
      metadata: json!({}),
    }
  }

  #[test]
  fn renders_deterministic_log_from_versions_and_unversioned_fallback_without_emails() {
    let doc_v = Uuid::new_v4();
    let doc_u = Uuid::new_v4();
    let alice = Uuid::new_v4();
    let bob = Uuid::new_v4();

    let docs = vec![
      OkfLogDocumentInput {
        doc_id: doc_v,
        title: "Architecture\n## 2099-01-01 Injected".into(),
        rel_path: "architecture.md".into(),
        created_at: Utc.with_ymd_and_hms(2026, 5, 1, 8, 0, 0).unwrap(),
        updated_at: Utc.with_ymd_and_hms(2026, 5, 10, 12, 0, 0).unwrap(),
        created_by: Some(alice),
        updated_by: Some(alice),
      },
      OkfLogDocumentInput {
        doc_id: doc_u,
        title: "Runbook".into(),
        rel_path: "ops/runbook.md".into(),
        created_at: Utc.with_ymd_and_hms(2026, 5, 2, 9, 0, 0).unwrap(),
        updated_at: Utc.with_ymd_and_hms(2026, 5, 15, 14, 30, 0).unwrap(),
        created_by: Some(bob),
        updated_by: Some(alice),
      },
    ];

    let mut versions_by_doc = HashMap::new();
    versions_by_doc.insert(
      doc_v,
      vec![
        version_fixture(
          doc_v,
          alice,
          Utc.with_ymd_and_hms(2026, 5, 10, 12, 0, 0).unwrap(),
          "v1.0",
          Some("Initial\n---release"),
          DocumentVersionKind::Published,
        ),
        version_fixture(
          doc_v,
          alice,
          Utc.with_ymd_and_hms(2026, 5, 5, 10, 0, 0).unwrap(),
          "v0.9",
          None,
          DocumentVersionKind::Checkpoint,
        ),
      ],
    );

    let mut actor_names = HashMap::new();
    actor_names.insert(alice, "Alice\nExample".to_string());
    // Bob deliberately has no display name; email must never be synthesized.

    let first = render_okf_log_md(&docs, &versions_by_doc, &actor_names, OkfLogOptions::default());
    let second = render_okf_log_md(&docs, &versions_by_doc, &actor_names, OkfLogOptions::default());
    assert_eq!(first, second, "okf_log rendering must be deterministic");
    assert!(!first.starts_with("---"), "log.md must not emit YAML frontmatter");
    assert!(first.contains("## 2026-05-15"));
    assert!(first.contains("## 2026-05-10"));
    assert!(first.contains("## 2026-05-05"));
    assert!(first.contains("## 2026-05-02"));
    assert!(
      first.find("## 2026-05-15").unwrap() < first.find("## 2026-05-10").unwrap(),
      "newest date must appear first"
    );
    assert!(first.contains("**Published**"));
    assert!(first.contains("**Updated** [Runbook](ops/runbook.md) (Alice Example)"));
    assert!(first.contains("**Created** [Runbook](ops/runbook.md)\n"));
    assert!(
      !first.contains("\n## 2099-01-01"),
      "title injection must be neutralized"
    );
    assert!(!first.contains('@'), "actor names must never contain email addresses");

    // Verify rendered log passes myoxus-okf bundle validation with zero E005/E006/W118 findings.
    let report = myoxus_okf::validate_bundle(&myoxus_okf::OkfBundleInput {
      markdown_files: vec![
        myoxus_okf::OkfBundleFile {
          path: "index.md".into(),
          content: "---\nokf_version: \"0.3\"\ntitle: Root\n---\n\n- [Architecture](architecture.md)\n- [Runbook](ops/runbook.md)\n"
            .into(),
        },
        myoxus_okf::OkfBundleFile {
          path: "architecture.md".into(),
          content: "---\ntype: Architecture\ntitle: Architecture\ndescription: Core\nstatus: stable\n---\n\nBody.\n"
            .into(),
        },
        myoxus_okf::OkfBundleFile {
          path: "ops/runbook.md".into(),
          content: "---\ntype: Runbook\ntitle: Runbook\ndescription: Ops\nstatus: stable\n---\n\nBody.\n".into(),
        },
        myoxus_okf::OkfBundleFile {
          path: "log.md".into(),
          content: first,
        },
      ],
      asset_paths: vec![],
    });
    assert!(
      report.is_clean(),
      "okf_log output must validate cleanly: {:?}",
      report.findings
    );
  }
}
