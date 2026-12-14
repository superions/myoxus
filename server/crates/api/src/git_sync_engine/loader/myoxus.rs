// SPDX-License-Identifier: AGPL-3.0-or-later
//! Myoxus-side state loading: DB document inventory, Organizer snapshots,
//! incremental dependency selection, Markdown batch projection, and referenced
//! workspace-asset admission.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use futures_util::stream::{self, StreamExt};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tracing::{debug, info, instrument, trace, warn};
use uuid::Uuid;

use myoxus_application::git_sync::doc_reconcile_plan::MyoxusDocState;
use myoxus_application::git_sync::export::GitSyncWriterScope;
use myoxus_application::git_sync::projection;
use myoxus_application::markdown::{
  AuthorizedMarkdownBatchDocument, AuthorizedMarkdownDocument, MarkdownBatchReferenceInventory,
  MarkdownProjectionPolicy, portable_markdown_block_id, project_document_in_batch_with_assets,
};
use myoxus_application::mime_policy::{self, MimePolicyConfig, MimePolicyDecision};
use myoxus_application::{
  doc::DocService,
  organizer::{OrganizerService, OrganizerSnapshot},
};
use myoxus_domain::document_graph::{DocumentGraphDirection, DocumentGraphLinkKind, DocumentGraphStaleState};
use myoxus_domain::git_sync::RepoPath;
use myoxus_domain::repositories::{DocumentGraphRepository, PageRequest};
use myoxus_infrastructure::doc::SqlxDocStore;
use myoxus_infrastructure::document_graph::PgDocumentGraphRepository;
use myoxus_infrastructure::git_sync::SqlxGitSyncStore;

use super::git_tree::MAX_FILE_SIZE_BYTES;
use crate::git_sync_engine::error::SyncError;

/// Result of loading Myoxus docs.
pub struct LoadResult {
  pub docs: Vec<MyoxusDocState>,
  /// Complete set of `docs.id` rows in this workspace across all `doc_kind`,
  /// `deleted_at`, and `blocked` states for R2 conflict/quarantine checks.
  pub all_workspace_doc_ids: HashSet<Uuid>,
  /// Active workspace/folder overview introduction document IDs
  /// (`DocumentInventoryScope::OverviewIntro`, including any with
  /// `external_id = NULL`) so legacy file-binding promotion checks also
  /// protect assets referenced from rendered `README.md` overviews.
  pub overview_doc_ids: Vec<Uuid>,
  /// Workspace documents visible to the profile owner, without body payloads.
  pub reference_documents: Vec<AuthorizedMarkdownDocument>,
  /// Internal-to-external key map for preserving identity on bound updates.
  pub reference_external_ids: HashMap<Uuid, String>,
  /// Effective metadata/snapshot/tail timestamp from the one operation inventory.
  pub effective_updated_at: HashMap<Uuid, DateTime<Utc>>,
  /// The exact operation snapshot used by document placements and overviews.
  /// Keep it across partial action selection; it is not a second tree read.
  pub organizer_snapshot: OrganizerSnapshot,
  /// Raw Yjs payload backing `organizer_snapshot`, reused to project post-plan
  /// Organizer snapshots for manifest and overview generation without a second read.
  pub organizer_payload: Vec<u8>,
  pub organizer_folders: Vec<myoxus_application::git_sync::export::GitSyncManifestFolder>,
  /// Docs that were soft-deleted since last sync (need DeleteInGit actions).
  pub deleted_doc_ids: Vec<Uuid>,
  /// Number of docs where yjs->markdown conversion failed.
  pub conversion_failures: i32,
  /// Doc IDs that failed conversion.
  pub failed_doc_ids: Vec<Uuid>,
  /// Total active docs in workspace.
  pub total_docs_in_workspace: i64,
  /// Highest effective document/snapshot update timestamp in the loaded
  /// workspace view.
  pub workspace_watermark: Option<DateTime<Utc>>,
}

/// Load the complete current document state for a workspace.
#[instrument(skip_all, fields(%workspace_id))]
pub async fn load_myoxus_docs(pool: &PgPool, workspace_id: Uuid) -> Result<LoadResult, SyncError> {
  load_myoxus_docs_since(pool, workspace_id, None, 10).await
}

#[instrument(skip_all, fields(%workspace_id))]
pub async fn load_myoxus_docs_since(
  pool: &PgPool,
  workspace_id: Uuid,
  since: Option<DateTime<Utc>>,
  _parallel_threshold: usize,
) -> Result<LoadResult, SyncError> {
  let git_sync_store = SqlxGitSyncStore::new(pool.clone());
  let meta_rows = git_sync_store
    .list_document_projections(workspace_id)
    .await
    .map_err(|error| SyncError::permanent(error.to_string(), workspace_id, "load_document_inventory"))?;
  let overview_rows = git_sync_store
    .list_overview_intro_projections(workspace_id)
    .await
    .map_err(|error| SyncError::permanent(error.to_string(), workspace_id, "load_document_inventory"))?;
  let all_workspace_doc_ids = git_sync_store
    .list_all_workspace_doc_ids(workspace_id)
    .await
    .map_err(|error| SyncError::permanent(error.to_string(), workspace_id, "load_document_inventory"))?;

  let overview_doc_ids: Vec<Uuid> = overview_rows.iter().map(|row| row.id).collect();
  let total_docs = meta_rows.len() as i64;
  let workspace_watermark = meta_rows.iter().map(|row| row.effective_updated_at).max();

  let document_ids_by_external_key = meta_rows
    .iter()
    .filter_map(|row| {
      row
        .external_id
        .as_ref()
        .filter(|external_id| !external_id.starts_with("db$") && !external_id.starts_with("userdata$"))
        .map(|external_id| (external_id.clone(), row.id))
    })
    .collect();
  let reference_documents = meta_rows
    .iter()
    .chain(overview_rows.iter())
    .filter_map(|row| {
      let external_id = row.external_id.as_ref()?;
      (!external_id.starts_with("db$") && !external_id.starts_with("userdata$")).then(|| AuthorizedMarkdownDocument {
        external_id: external_id.clone(),
        title: row.title.clone(),
      })
    })
    .collect();
  let reference_external_ids = meta_rows
    .iter()
    .chain(overview_rows.iter())
    .filter_map(|row| {
      let external_id = row.external_id.as_ref()?;
      (!external_id.starts_with("db$") && !external_id.starts_with("userdata$")).then(|| (row.id, external_id.clone()))
    })
    .collect();
  let effective_updated_at = meta_rows
    .iter()
    .filter(|row| {
      row
        .external_id
        .as_ref()
        .is_none_or(|external_id| !external_id.starts_with("db$") && !external_id.starts_with("userdata$"))
    })
    .map(|row| (row.id, row.effective_updated_at))
    .collect();

  let deleted_doc_ids: Vec<Uuid> = if let Some(cutoff) = since {
    git_sync_store
      .list_deleted_document_ids_since(workspace_id, cutoff)
      .await
      .map_err(|error| SyncError::permanent(error.to_string(), workspace_id, "load_deleted_documents"))?
  } else {
    vec![]
  };

  debug!(
    total = total_docs,
    deleted_since_last_sync = deleted_doc_ids.len(),
    %workspace_id,
    "phase 1: loaded doc metadata"
  );

  let docs_needing_payload: Vec<(Uuid, String)> = meta_rows
    .iter()
    .filter(|row| {
      if let Some(ref orig) = row.external_id
        && (orig.starts_with("db$") || orig.starts_with("userdata$"))
      {
        trace!(doc_id = orig, "skipping system doc");
        return false;
      }
      true
    })
    .map(|row| (row.id, row.title.clone()))
    .collect();

  let skipped = total_docs - docs_needing_payload.len() as i64;

  let mut docs = docs_needing_payload
    .iter()
    .map(|(doc_id, title)| MyoxusDocState {
      doc_id: *doc_id,
      title: title.clone(),
      markdown: None,
      content_hash: None,
      folder_path: vec![],
      organizer_folder_ids: vec![],
      organizer_entry_id: None,
      planned_repo_path: None,
    })
    .collect::<Vec<_>>();
  let conversion_failures = 0;
  let failed_doc_ids = Vec::new();

  let doc_service = DocService::new(Arc::new(SqlxDocStore::new(pool.clone())));
  let (organizer, organizer_payload) = OrganizerService::new(doc_service)
    .snapshot_with_payload(workspace_id)
    .await
    .map_err(|error| {
      debug!(
        %workspace_id,
        phase = "organizer_snapshot",
        error_kind = error.diagnostic_kind(),
        entry_ids = ?error.affected_entry_ids(),
        diagnostic = %error.diagnostic_summary(workspace_id),
        "git_sync.organizer_snapshot_failed"
      );
      SyncError::permanent(error.to_string(), workspace_id, "organizer_snapshot")
    })?;
  let organizer_projection = projection::project_organizer(&organizer, &document_ids_by_external_key);
  for doc in &mut docs {
    if let Some(placement) = organizer_projection.documents.get(&doc.doc_id) {
      doc.folder_path.clone_from(&placement.folder_names);
      doc.organizer_folder_ids.clone_from(&placement.folder_ids);
      doc.organizer_entry_id.clone_from(&placement.organizer_entry_id);
    }
  }

  info!(
    total = total_docs,
    loaded_with_payload = docs_needing_payload.len(),
    skipped_system_documents = skipped,
    deleted_since_last_sync = deleted_doc_ids.len(),
    conversion_failures,
    "doc loading complete"
  );

  Ok(LoadResult {
    docs,
    all_workspace_doc_ids,
    overview_doc_ids,
    reference_documents,
    reference_external_ids,
    effective_updated_at,
    organizer_snapshot: organizer,
    organizer_payload,
    organizer_folders: organizer_projection.folders,
    deleted_doc_ids,
    conversion_failures,
    failed_doc_ids,
    total_docs_in_workspace: total_docs,
    workspace_watermark,
  })
}

#[derive(Debug, Clone)]
pub struct ProjectionSelection {
  pub doc_ids: HashSet<Uuid>,
  pub used_fresh_document_graph: bool,
}

/// Typed input for incremental projection document selection with structural
/// move detection across both Myoxus and Git sides.
pub struct ProjectionSelectionInput<'a> {
  pub workspace_id: Uuid,
  pub docs: &'a [MyoxusDocState],
  pub effective_updated_at: &'a HashMap<Uuid, DateTime<Utc>>,
  pub since: Option<DateTime<Utc>>,
  pub baseline_doc_ids: &'a HashSet<Uuid>,
  pub baseline_paths: &'a HashMap<Uuid, String>,
  pub moved_doc_ids: &'a HashSet<Uuid>,
  pub git_moved_doc_ids: &'a HashSet<Uuid>,
  pub pending_partial_doc_ids: Option<&'a HashSet<Uuid>>,
}

/// Select body payloads after path planning while retaining baseline hashes for
/// unrelated documents.
#[expect(
  clippy::too_many_arguments,
  reason = "preserved compatibility wrapper delegating to typed ProjectionSelectionInput"
)]
pub async fn select_projection_doc_ids(
  pool: &PgPool,
  workspace_id: Uuid,
  docs: &[MyoxusDocState],
  effective_updated_at: &HashMap<Uuid, DateTime<Utc>>,
  since: Option<DateTime<Utc>>,
  baseline_doc_ids: &HashSet<Uuid>,
  existing_paths: &HashMap<Uuid, String>,
  pending_partial_doc_ids: Option<&HashSet<Uuid>>,
) -> Result<ProjectionSelection, SyncError> {
  let empty_moves = HashSet::new();
  select_projection_doc_ids_with_moves(
    pool,
    ProjectionSelectionInput {
      workspace_id,
      docs,
      effective_updated_at,
      since,
      baseline_doc_ids,
      baseline_paths: existing_paths,
      moved_doc_ids: &empty_moves,
      git_moved_doc_ids: &empty_moves,
      pending_partial_doc_ids,
    },
  )
  .await
}

/// Select body payloads with explicit structural move awareness (both Myoxus
/// Organizer moves and Git-side moves) so incoming referrers re-project
/// cross-folder relative links in the same run.
pub async fn select_projection_doc_ids_with_moves(
  pool: &PgPool,
  input: ProjectionSelectionInput<'_>,
) -> Result<ProjectionSelection, SyncError> {
  let ProjectionSelectionInput {
    workspace_id,
    docs,
    effective_updated_at,
    since,
    baseline_doc_ids,
    baseline_paths,
    moved_doc_ids,
    git_moved_doc_ids,
    pending_partial_doc_ids,
  } = input;
  let all_ids = docs.iter().map(|doc| doc.doc_id).collect::<HashSet<_>>();
  let Some(since) = since else {
    return Ok(ProjectionSelection {
      doc_ids: all_ids,
      used_fresh_document_graph: false,
    });
  };
  let mut selected = docs
    .iter()
    .filter(|doc| {
      (!baseline_doc_ids.contains(&doc.doc_id)
        && pending_partial_doc_ids.is_none_or(|pending| pending.contains(&doc.doc_id)))
        || pending_partial_doc_ids.is_some_and(|pending| pending.contains(&doc.doc_id))
        || moved_doc_ids.contains(&doc.doc_id)
        || effective_updated_at
          .get(&doc.doc_id)
          .is_none_or(|updated_at| *updated_at > since)
        || baseline_paths
          .get(&doc.doc_id)
          .zip(doc.planned_repo_path.as_ref())
          .is_some_and(|(existing, planned)| existing != planned)
    })
    .map(|doc| doc.doc_id)
    .collect::<HashSet<_>>();
  let mut changed_targets: HashSet<Uuid> = selected.clone();
  changed_targets.extend(git_moved_doc_ids.iter().copied());
  if changed_targets.is_empty() || selected.len() == all_ids.len() {
    return Ok(ProjectionSelection {
      doc_ids: selected,
      used_fresh_document_graph: false,
    });
  }

  let graph = PgDocumentGraphRepository::new(pool.clone());
  let all_doc_ids: Vec<Uuid> = docs.iter().map(|doc| doc.doc_id).collect();
  let index_states = graph
    .list_index_states(workspace_id, &all_doc_ids)
    .await
    .map_err(|error| SyncError::permanent(error.to_string(), workspace_id, "document_graph_freshness"))?;
  for doc in docs {
    let Some(expected_updated_at) = effective_updated_at.get(&doc.doc_id) else {
      return Ok(ProjectionSelection {
        doc_ids: all_ids,
        used_fresh_document_graph: false,
      });
    };
    let state = index_states.get(&doc.doc_id);
    if state.is_none_or(|state| {
      state.stale_state != DocumentGraphStaleState::Current
        || state
          .source_updated_at
          .is_none_or(|indexed| indexed < *expected_updated_at)
    }) {
      debug!(doc_id = %doc.doc_id, "document graph is not fresh; projecting the complete inventory");
      return Ok(ProjectionSelection {
        doc_ids: all_ids,
        used_fresh_document_graph: false,
      });
    }
  }

  const MAX_INCOMING_OCCURRENCES_PER_TARGET: i64 = 10_000;
  let changed_targets = changed_targets.into_iter().collect::<Vec<_>>();
  for target_id in changed_targets {
    let incoming = graph
      .list_doc_occurrences(
        workspace_id,
        target_id,
        DocumentGraphDirection::Incoming,
        PageRequest {
          limit: MAX_INCOMING_OCCURRENCES_PER_TARGET + 1,
          offset: 0,
        },
      )
      .await
      .map_err(|error| SyncError::permanent(error.to_string(), target_id, "document_graph_dependencies"))?;
    if incoming.len() as i64 > MAX_INCOMING_OCCURRENCES_PER_TARGET {
      return Ok(ProjectionSelection {
        doc_ids: all_ids,
        used_fresh_document_graph: false,
      });
    }
    if incoming.iter().any(|occurrence| {
      all_ids.contains(&occurrence.source_doc_id)
        && occurrence.link_kind == DocumentGraphLinkKind::InlineReference
        && portable_markdown_block_id(occurrence.params_json.get("params")).is_some()
    }) {
      return Ok(ProjectionSelection {
        doc_ids: all_ids,
        used_fresh_document_graph: true,
      });
    }
    selected.extend(incoming.into_iter().filter_map(|occurrence| {
      pending_partial_doc_ids
        .is_none_or(|pending| pending.contains(&occurrence.source_doc_id))
        .then_some(occurrence.source_doc_id)
    }));
  }
  selected.retain(|doc_id| all_ids.contains(doc_id));
  Ok(ProjectionSelection {
    doc_ids: selected,
    used_fresh_document_graph: true,
  })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProjectionMetrics {
  pub payload_reads: usize,
  pub worker_concurrency: usize,
  pub reference_inventory_builds: usize,
}

/// Typed input for capturing native document snapshots and reference targets.
pub struct CaptureProjectionInput<'a> {
  pub workspace_id: Uuid,
  pub server_origin: &'a str,
  pub docs: &'a [MyoxusDocState],
  pub authorized_documents: &'a [AuthorizedMarkdownDocument],
  pub external_ids: &'a HashMap<Uuid, String>,
  pub projection_doc_ids: &'a HashSet<Uuid>,
  /// Document IDs bound to non-Markdown codecs (`Docx`, `Odt`, `Pptx`,
  /// `BinaryDocument`). These may still enter `prepare_export_snapshots` as
  /// reference targets when they carry an `external_id`, but must never be
  /// added to the returned Markdown projection `selected` set or retained in
  /// `capture.snapshots` (which feeds Markdown `admit_referenced_assets`).
  pub non_markdown_doc_ids: &'a HashSet<Uuid>,
  /// Unchanged Markdown documents that moved on Git only (`git_moved &&
  /// !myoxus_moved`). Kept out of `selected` during `needs_native_targets`
  /// expansion unless `prepare_export_snapshots` actually injected a new
  /// portable export anchor (`^myoxus-...`) into their snapshot.
  pub unchanged_git_only_moved_doc_ids: &'a HashSet<Uuid>,
  pub effective_paths: &'a HashMap<Uuid, String>,
}

/// Result of capturing Markdown projection snapshots and native reference targets.
pub struct CaptureProjectionResult {
  pub capture: myoxus_application::markdown::PreparedMarkdownBatchExport,
  pub selected: HashSet<Uuid>,
  /// Document IDs whose export snapshot bytes were mutated by
  /// `prepare_export_snapshots` (e.g. injected `^myoxus-...` block anchors)
  /// and therefore must NOT have their projected hash overwritten back to the
  /// old baseline.
  pub anchor_mutated_doc_ids: HashSet<Uuid>,
}

/// Capture native bodies and reference targets once before file/path publication.
pub async fn capture_myoxus_docs_in_path_plan(
  pool: &PgPool,
  workspace_id: Uuid,
  server_origin: &str,
  docs: &[MyoxusDocState],
  authorized_documents: &[AuthorizedMarkdownDocument],
  external_ids: &HashMap<Uuid, String>,
  projection_doc_ids: &HashSet<Uuid>,
) -> Result<(myoxus_application::markdown::PreparedMarkdownBatchExport, HashSet<Uuid>), SyncError> {
  let empty_effective = HashMap::new();
  let empty_non_markdown = HashSet::new();
  let empty_git_moved = HashSet::new();
  let result = capture_myoxus_docs_with_effective_paths(
    pool,
    CaptureProjectionInput {
      workspace_id,
      server_origin,
      docs,
      authorized_documents,
      external_ids,
      projection_doc_ids,
      non_markdown_doc_ids: &empty_non_markdown,
      unchanged_git_only_moved_doc_ids: &empty_git_moved,
      effective_paths: &empty_effective,
    },
  )
  .await?;
  Ok((result.capture, result.selected))
}

/// Capture native bodies and reference targets using effective Git repository
/// paths.
pub async fn capture_myoxus_docs_with_effective_paths(
  pool: &PgPool,
  input: CaptureProjectionInput<'_>,
) -> Result<CaptureProjectionResult, SyncError> {
  let CaptureProjectionInput {
    workspace_id,
    server_origin,
    docs,
    authorized_documents,
    external_ids,
    projection_doc_ids,
    non_markdown_doc_ids,
    unchanged_git_only_moved_doc_ids,
    effective_paths,
  } = input;
  let use_effective_only = !effective_paths.is_empty();
  let batch = docs
    .iter()
    .filter_map(|doc| {
      let path = if use_effective_only {
        effective_paths.get(&doc.doc_id).cloned()?
      } else {
        doc.planned_repo_path.clone()?
      };
      Some(AuthorizedMarkdownBatchDocument {
        external_id: external_ids.get(&doc.doc_id)?.clone(),
        title: doc.title.clone(),
        path,
      })
    })
    .collect::<Vec<_>>();
  let reference_inventory = MarkdownBatchReferenceInventory::new_with_authorized(
    &format!("{}/workspace/{workspace_id}", server_origin.trim_end_matches('/')),
    authorized_documents.iter().cloned(),
    batch,
  )
  .map_err(|error| SyncError::permanent(error.to_string(), workspace_id, "document_reference_plan"))?;
  let doc_service = DocService::new(Arc::new(SqlxDocStore::new(pool.clone())));
  let mut payloads = load_projection_snapshots(&doc_service, workspace_id, projection_doc_ids).await?;
  let inspection_inventory = reference_inventory.clone();
  let (captured, needs_native_targets) = tokio::task::spawn_blocking(move || {
    let needed = payloads.values().try_fold(false, |needed, payload| {
      inspection_inventory
        .requires_native_export_targets(payload)
        .map(|current| needed || current)
    })?;
    Ok::<_, myoxus_application::markdown::ConversionError>((payloads, needed))
  })
  .await
  .map_err(|error| SyncError::permanent(error.to_string(), workspace_id, "document_reference_worker"))?
  .map_err(|error| SyncError::permanent(error.to_string(), workspace_id, "document_reference_plan"))?;
  payloads = captured;
  // Keep `selected` strictly restricted to Markdown-eligible documents so
  // non-Markdown bindings (`Docx`, `Odt`, `Pptx`, `BinaryDocument`) never get
  // projected through the Markdown codec or have their canonical `M_L` hash
  // overwritten when another Markdown document carries a native block reference.
  let mut selected: HashSet<Uuid> = projection_doc_ids
    .iter()
    .copied()
    .filter(|id| !non_markdown_doc_ids.contains(id))
    .collect();
  let mut anchor_mutated_doc_ids = HashSet::new();
  let (reference_inventory, snapshots) = if needs_native_targets {
    let remaining = external_ids
      .keys()
      .filter(|id| !payloads.contains_key(id))
      .copied()
      .collect::<HashSet<_>>();
    payloads.extend(load_projection_snapshots(&doc_service, workspace_id, &remaining).await?);
    let payload_doc_ids: HashSet<Uuid> = payloads.keys().copied().collect();
    // Partition payloads so only authorized documents with a non-null
    // `external_id` enter `prepare_export_snapshots` (which rejects unknown
    // target keys), while documents with `external_id = NULL` stay available
    // under `doc_id.to_string()` for Markdown projection without aborting sync.
    let mut target_snapshots = HashMap::with_capacity(payloads.len());
    let mut unkeyed_snapshots = HashMap::new();
    for (id, payload) in payloads {
      if let Some(external_id) = external_ids.get(&id) {
        target_snapshots.insert(external_id.clone(), payload);
      } else {
        unkeyed_snapshots.insert(id.to_string(), payload);
      }
    }
    let (mut prepared, mutated_external_ids) = tokio::task::spawn_blocking(move || {
      let before_hashes: HashMap<String, [u8; 32]> = target_snapshots
        .iter()
        .map(|(key, bytes)| (key.clone(), Sha256::digest(bytes).into()))
        .collect();
      let prepared = reference_inventory.prepare_export_snapshots(target_snapshots)?;
      let mutated: HashSet<String> = prepared
        .snapshots
        .iter()
        .filter(|(key, after)| {
          let after_hash: [u8; 32] = Sha256::digest(after).into();
          before_hashes.get(*key).is_some_and(|before| *before != after_hash)
        })
        .map(|(key, _)| key.clone())
        .collect();
      Ok::<_, myoxus_application::markdown::ConversionError>((prepared, mutated))
    })
    .await
    .map_err(|error| SyncError::permanent(error.to_string(), workspace_id, "document_reference_worker"))?
    .map_err(|error| SyncError::permanent(error.to_string(), workspace_id, "document_reference_plan"))?;
    for doc in docs {
      if !non_markdown_doc_ids.contains(&doc.doc_id)
        && external_ids
          .get(&doc.doc_id)
          .is_some_and(|ext| mutated_external_ids.contains(ext))
      {
        anchor_mutated_doc_ids.insert(doc.doc_id);
      }
    }
    selected.extend(
      docs
        .iter()
        .filter(|doc| {
          !non_markdown_doc_ids.contains(&doc.doc_id)
            && payload_doc_ids.contains(&doc.doc_id)
            && (!unchanged_git_only_moved_doc_ids.contains(&doc.doc_id) || anchor_mutated_doc_ids.contains(&doc.doc_id))
        })
        .map(|doc| doc.doc_id),
    );
    for (key, payload) in unkeyed_snapshots {
      prepared.snapshots.entry(key).or_insert(payload);
    }
    // Retain ONLY snapshots belonging to selected Markdown documents so
    // non-Markdown bindings (`BinaryDocument`, `Docx`, `Odt`, `Pptx`) and
    // overview introductions never leak into Markdown `admit_referenced_assets`
    // (while `prepared.references` retains all extracted `native_targets`).
    let retained_keys: HashSet<String> = selected
      .iter()
      .map(|doc_id| external_ids.get(doc_id).cloned().unwrap_or_else(|| doc_id.to_string()))
      .collect();
    prepared.snapshots.retain(|key, _| retained_keys.contains(key));
    (prepared.references, prepared.snapshots)
  } else {
    (
      reference_inventory,
      payloads
        .into_iter()
        .filter(|(id, _)| selected.contains(id))
        .map(|(id, payload)| {
          (
            external_ids.get(&id).cloned().unwrap_or_else(|| id.to_string()),
            payload,
          )
        })
        .collect(),
    )
  };
  Ok(CaptureProjectionResult {
    capture: myoxus_application::markdown::PreparedMarkdownBatchExport {
      references: reference_inventory,
      snapshots,
    },
    selected,
    anchor_mutated_doc_ids,
  })
}

/// Typed input for projecting frozen Myoxus snapshots to Markdown using
/// effective repository paths, with optional baseline-coordinate projection for
/// `git_moved && !myoxus_moved` documents.
pub struct ProjectDocsInput<'a> {
  pub external_ids: &'a HashMap<Uuid, String>,
  pub captured: myoxus_application::markdown::PreparedMarkdownBatchExport,
  pub selected: &'a HashSet<Uuid>,
  pub parallel_threshold: usize,
  pub asset_paths: &'a HashMap<String, String>,
  pub effective_paths: &'a HashMap<Uuid, String>,
  pub baseline_paths: Option<&'a HashMap<Uuid, String>>,
  pub git_only_moved_doc_ids: &'a HashSet<Uuid>,
}

/// Serialize the same frozen capture after native asset paths have been admitted.
pub async fn project_myoxus_docs_in_path_plan(
  docs: &mut [MyoxusDocState],
  external_ids: &HashMap<Uuid, String>,
  captured: myoxus_application::markdown::PreparedMarkdownBatchExport,
  selected: &HashSet<Uuid>,
  parallel_threshold: usize,
  asset_paths: &HashMap<String, String>,
) -> Result<
  (
    i32,
    Vec<Uuid>,
    ProjectionMetrics,
    myoxus_application::markdown::PreparedMarkdownBatchExport,
  ),
  SyncError,
> {
  let empty_effective = HashMap::new();
  let empty_git_moved = HashSet::new();
  project_myoxus_docs_with_effective_paths(
    docs,
    ProjectDocsInput {
      external_ids,
      captured,
      selected,
      parallel_threshold,
      asset_paths,
      effective_paths: &empty_effective,
      baseline_paths: None,
      git_only_moved_doc_ids: &empty_git_moved,
    },
  )
  .await
}

/// Serialize the frozen capture using effective repository paths, switching
/// `git_only_moved_doc_ids` to a baseline-coordinate reference inventory so
/// change detection against `baseline.content_hash` never manufactures false
/// `RenameVsModify` diffs.
pub async fn project_myoxus_docs_with_effective_paths(
  docs: &mut [MyoxusDocState],
  input: ProjectDocsInput<'_>,
) -> Result<
  (
    i32,
    Vec<Uuid>,
    ProjectionMetrics,
    myoxus_application::markdown::PreparedMarkdownBatchExport,
  ),
  SyncError,
> {
  let ProjectDocsInput {
    external_ids,
    captured,
    selected,
    parallel_threshold,
    asset_paths,
    effective_paths,
    baseline_paths,
    git_only_moved_doc_ids,
  } = input;
  let myoxus_application::markdown::PreparedMarkdownBatchExport {
    references: reference_inventory,
    snapshots,
  } = captured;
  let payload_reads = snapshots.len();
  let need_baseline_inventory = baseline_paths.is_some()
    && docs
      .iter()
      .any(|doc| selected.contains(&doc.doc_id) && git_only_moved_doc_ids.contains(&doc.doc_id));
  let baseline_reference_inventory = if need_baseline_inventory && let Some(baseline_map) = baseline_paths {
    let entries = docs
      .iter()
      .filter_map(|doc| {
        let path = baseline_map.get(&doc.doc_id)?.clone();
        let ext = external_ids.get(&doc.doc_id)?.clone();
        Some((ext, path))
      })
      .collect::<Vec<_>>();
    Some(
      reference_inventory
        .with_remapped_paths(entries)
        .map_err(|error| SyncError::permanent(error.to_string(), Uuid::nil(), "document_reference_plan"))?,
    )
  } else {
    None
  };
  let reference_inventory_builds = if baseline_reference_inventory.is_some() { 2 } else { 1 };

  let inputs = docs
    .iter()
    .filter(|doc| selected.contains(&doc.doc_id))
    .map(|doc| {
      let external_id = external_ids
        .get(&doc.doc_id)
        .cloned()
        .unwrap_or_else(|| doc.doc_id.to_string());
      let use_baseline = baseline_reference_inventory.is_some() && git_only_moved_doc_ids.contains(&doc.doc_id);
      let path = if use_baseline {
        baseline_paths.and_then(|map| map.get(&doc.doc_id)).cloned()
      } else {
        None
      }
      .or_else(|| effective_paths.get(&doc.doc_id).cloned())
      .or_else(|| doc.planned_repo_path.clone());
      (doc.doc_id, doc.title.clone(), path, external_id, use_baseline)
    })
    .collect::<Vec<_>>();
  let parallel = inputs.len() > parallel_threshold;
  let concurrency = if parallel { inputs.len().min(8) } else { 1 };
  let snapshots = Arc::new(snapshots);
  let asset_paths = Arc::new(asset_paths.clone());
  let results = stream::iter(inputs)
    .map(|(doc_id, title, path, external_id, use_baseline)| {
      let snapshots = snapshots.clone();
      let asset_paths = asset_paths.clone();
      let doc_inventory = if use_baseline {
        baseline_reference_inventory
          .as_ref()
          .cloned()
          .unwrap_or_else(|| reference_inventory.clone())
      } else {
        reference_inventory.clone()
      };
      async move {
        let result = async {
          let path =
            path.ok_or_else(|| SyncError::permanent("missing planned repository path", doc_id, "path_plan"))?;
          tokio::task::spawn_blocking(move || {
            let references = doc_inventory
              .for_source(&path)
              .map_err(|error| SyncError::permanent(error.to_string(), doc_id, "document_reference_plan"))?;
            let snapshot = snapshots.get(&external_id).ok_or_else(|| {
              SyncError::permanent(
                "missing captured snapshot for projected document",
                doc_id,
                "document_projection",
              )
            })?;
            project_document_in_batch_with_assets(
              snapshot,
              &title,
              MarkdownProjectionPolicy::default(),
              &references,
              &|key| {
                asset_paths
                  .get(key)
                  .and_then(|path| references.resolve_export_asset_path(path))
                  .or_else(|| Some(key.to_string()))
              },
              &|key| {
                asset_paths
                  .get(key)
                  .and_then(|path| references.resolve_export_asset_path(path))
              },
            )
            .map(|projected| (doc_id, projected.markdown, projected.content_hash))
            .map_err(|error| SyncError::permanent(error.to_string(), doc_id, "document_projection"))
          })
          .await
          .map_err(|error| SyncError::permanent(error.to_string(), doc_id, "document_projection_worker"))?
        }
        .await;
        (doc_id, result)
      }
    })
    .buffered(concurrency)
    .collect::<Vec<_>>()
    .await;
  let mut projected = HashMap::with_capacity(results.len());
  let mut failures = Vec::new();
  for (doc_id, result) in results {
    match result {
      Ok((_projected_doc_id, markdown, content_hash)) => {
        projected.insert(doc_id, (markdown, content_hash));
      }
      Err(error) => {
        warn!(%doc_id, error = %error, "yjs->markdown conversion failed");
        failures.push(doc_id);
      }
    }
  }
  for doc in docs {
    if let Some((markdown, content_hash)) = projected.remove(&doc.doc_id) {
      doc.markdown = Some(markdown);
      doc.content_hash = Some(content_hash);
    }
  }
  Ok((
    failures.len() as i32,
    failures,
    ProjectionMetrics {
      payload_reads,
      worker_concurrency: concurrency,
      reference_inventory_builds,
    },
    myoxus_application::markdown::PreparedMarkdownBatchExport {
      references: reference_inventory,
      snapshots: Arc::unwrap_or_clone(snapshots),
    },
  ))
}

/// Admit only referenced, completed workspace media into the native file plan,
/// reusing the single-pass `observed_worktree_paths` inventory instead of
/// re-walking the repository tree.
#[expect(
  clippy::too_many_arguments,
  reason = "asset admission binds DB, blob storage, profile, capture, worktree, observed paths, doc paths, bindings, MIME policy, and scope"
)]
pub async fn admit_referenced_assets(
  pool: &PgPool,
  storage: &dyn myoxus_application::ports::BlobStoragePort,
  profile: &myoxus_domain::git_sync::GitSyncProfile,
  capture: &myoxus_application::markdown::PreparedMarkdownBatchExport,
  repo_dir: &Path,
  observed_worktree_paths: &std::collections::BTreeSet<String>,
  document_paths: &HashMap<Uuid, String>,
  bindings: &mut Vec<myoxus_domain::git_sync::GitSyncFileBinding>,
  mime_config: &MimePolicyConfig,
  scope: &GitSyncWriterScope,
) -> Result<(), String> {
  use myoxus_application::ports::blob::{BlobKey, BlobStatus, BlobStore};
  let mut keys = std::collections::BTreeSet::new();
  let mut attachment_names = HashMap::<String, String>::new();
  for payload in capture.snapshots.values() {
    keys.extend(
      yjs::extract_portable_asset_references(payload)
        .map_err(|error| error.to_string())?
        .into_iter()
        .map(|asset| asset.source_key),
    );
    for (source_key, name) in yjs::extract_portable_attachment_names(payload).map_err(|error| error.to_string())? {
      attachment_names
        .entry(source_key)
        .and_modify(|existing| {
          if name < *existing {
            *existing = name.clone();
          }
        })
        .or_insert(name);
    }
  }
  let limits = myoxus_workspace_import::WorkspaceImportLimits::default();
  if keys.len() > limits.max_assets {
    return Err("Markdown asset count limit exceeded".into());
  }
  let store = myoxus_infrastructure::blob::SqlxBlobStore::new(pool.clone());
  let mut total = 0u64;
  let mut occupied_folded: HashSet<String> = document_paths
    .values()
    .chain(bindings.iter().map(|binding| &binding.repo_path))
    .chain(observed_worktree_paths.iter())
    .map(|other| other.to_lowercase())
    .collect();
  for key in keys {
    if bindings.iter().any(|binding| binding.blob_key == key) {
      continue;
    }
    let parsed = match BlobKey::parse(&key) {
      Ok(parsed) => parsed,
      Err(_) => continue,
    };
    let Some(metadata) = store
      .get_blob_metadata(profile.workspace_id, &parsed)
      .await
      .map_err(|error| error.to_string())?
    else {
      continue;
    };
    if metadata.status != BlobStatus::Completed || metadata.deleted_at.is_some() {
      return Err("referenced Markdown asset is unavailable".into());
    }
    total = total.checked_add(metadata.size).ok_or("Markdown asset size overflow")?;
    if total > limits.max_asset_bytes || metadata.size > limits.max_entry_bytes || metadata.size > MAX_FILE_SIZE_BYTES {
      return Err("Markdown asset byte limit exceeded".into());
    }
    let path = myoxus_application::git_sync::export::attachment_asset_repo_path(
      &profile.root_path,
      &key,
      &metadata.mime,
      attachment_names.get(&key).map(String::as_str),
      &occupied_folded,
    )
    .map_err(|error| error.to_string())?;
    RepoPath::new(path.clone())?;
    if scope.excludes(&path).map_err(|error| error.to_string())? {
      return Err("Markdown asset destination enters a delegated repository scope".into());
    }
    let folded = path.to_lowercase();
    if occupied_folded.iter().any(|other| {
      *other == folded || other.starts_with(&format!("{folded}/")) || folded.starts_with(&format!("{other}/"))
    }) {
      return Err("Markdown asset destination is occupied".into());
    }
    let mut cursor = repo_dir.to_path_buf();
    for segment in path.split('/') {
      cursor.push(segment);
      match tokio::fs::symlink_metadata(&cursor).await {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
          return Err("Markdown asset destination is occupied".into());
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.to_string()),
      }
    }
    let bytes = storage
      .read_blob(&parsed.storage_key(profile.workspace_id))
      .await
      .map_err(|error| error.to_string())?
      .data;
    let hash = hex::encode(Sha256::digest(&bytes));
    if bytes.len() as u64 != metadata.size || metadata.checksum.as_ref().is_some_and(|expected| expected != &hash) {
      return Err("Markdown asset bytes changed".into());
    }
    let detection = mime_policy::detect_mime(&bytes, &path, &metadata.mime);
    match mime_policy::evaluate_policy(&detection, mime_config) {
      MimePolicyDecision::Deny { .. } => return Err("referenced Markdown asset denied by MIME policy".into()),
      MimePolicyDecision::Warn { .. } => warn!("referenced Markdown asset has a MIME policy warning"),
      MimePolicyDecision::Allow => {}
    }
    occupied_folded.insert(folded);
    let now = Utc::now();
    bindings.push(myoxus_domain::git_sync::GitSyncFileBinding {
      id: Uuid::new_v4(),
      profile_id: profile.id,
      workspace_id: profile.workspace_id,
      blob_key: key,
      repo_path: path,
      content_hash: hash,
      mime_type: detection.effective_mime,
      file_size: bytes.len() as i64,
      tombstoned: false,
      created_at: now,
      updated_at: now,
    });
  }
  Ok(())
}

/// Capture each snapshot-plus-tail body once, through the normal document service.
pub async fn load_projection_snapshots(
  service: &DocService,
  workspace_id: Uuid,
  ids: &HashSet<Uuid>,
) -> Result<HashMap<Uuid, Vec<u8>>, SyncError> {
  stream::iter(ids.iter().copied())
    .map(|id| {
      let service = service.clone();
      async move {
        service
          .load
          .load_full_doc_with_revision_bounded(
            workspace_id,
            id,
            myoxus_application::doc::ExternalUpdateIngressPolicy::default().max_update_bytes,
          )
          .await
          .map(|state| (id, state.payload))
          .map_err(|error| SyncError::permanent(error.to_string(), id, "load_full_doc"))
      }
    })
    .buffered(8)
    .collect::<Vec<_>>()
    .await
    .into_iter()
    .collect()
}
