// SPDX-License-Identifier: AGPL-3.0-or-later
//! Document action execution: inbound document preparation, two-pass Git
//! working-tree writes/deletes, effective manifest assembly, and derived
//! overview publication.
//!
//! Format-specific encoding/decoding is delegated uniformly to
//! [`crate::git_sync_engine::codecs`].

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use tracing::{debug, instrument, warn};
use uuid::Uuid;

use myoxus_application::doc::DocService;
use myoxus_application::git_sync::backend::GitRepositoryPort;
use myoxus_application::git_sync::doc_reconcile_plan::{BaselinePathSeed, MyoxusDocState, SyncAction};
use myoxus_application::git_sync::export;
use myoxus_application::git_sync::file_reconcile::FileReconcileAction;
use myoxus_application::git_sync::finalization::PreparedDocumentUpsert;
use myoxus_application::git_sync::import;
use myoxus_application::git_sync::reconcile::ReconcileAction;
use myoxus_application::markdown::{AdmittedMarkdownAttachment, AuthorizedMarkdownDocument};
use myoxus_domain::git_sync::{GitSyncBinding, GitSyncProfile, GitSyncSourceFormat};
use myoxus_infrastructure::doc::SqlxDocStore;
use myoxus_infrastructure::git_sync::SqlxGitSyncStore;

use crate::git_sync_engine::authz::DocumentAuthorizationGate;
use crate::git_sync_engine::codecs;
use crate::git_sync_engine::error::ActionOutcome;
use crate::git_sync_engine::loader;

/// Result of executing a batch of actions.
#[derive(Debug, Default)]
pub struct ActionBatchResult {
  pub successes: i32,
  pub failures: i32,
  pub git_changed: bool,
  pub failed_doc_ids: Vec<Uuid>,
  pub written_paths: HashMap<Uuid, String>,
  /// Exact observed Git-side hash (`M_G`) for each written outbound document
  /// (Markdown body hash for `.md`, raw file SHA-256 for Office/BinaryDocument).
  pub written_git_hashes: HashMap<Uuid, String>,
  /// Updated `source_blob_key` per `doc_id` for outbound `binary_document`
  /// actions when the user replaced the bound attachment blob in Myoxus.
  pub updated_source_blob_keys: HashMap<Uuid, String>,
  /// Optional `(blob_key, extracted_search_text)` backfilled when an outbound
  /// `binary_document` replaced its bound blob with a newly uploaded asset.
  pub outbound_extracted_search_text: Vec<(String, String)>,
}

/// Pending workspace blob asset materialized by an inbound document codec
/// (embedded Office media or `binary_document` payload) awaiting Stage 3
/// durable blob promotion via [`super::blob_saga`].
#[derive(Debug, Clone)]
pub struct PreparedDocumentAsset {
  pub repo_path: String,
  pub asset: myoxus_application::markdown::PreparedMarkdownAssetWrite,
  pub extracted_search_text: Option<String>,
}

#[derive(Debug, Default)]
pub struct PreparedMyoxusDocumentActions {
  pub actions: Vec<SyncAction>,
  pub upserts: Vec<PreparedDocumentUpsert>,
  pub deletes: Vec<Uuid>,
  /// Canonical persisted-body baseline (`M_L`) and independently observed Git
  /// body hash (`M_G`).
  pub imported_hashes: HashMap<Uuid, (String, String)>,
  /// Updated `source_blob_key` per `doc_id` (populated by `binary_document`).
  pub source_blob_keys: HashMap<Uuid, String>,
  /// Pending embedded Office media and `binary_document` blobs to promote in Stage 3.
  pub document_assets: Vec<PreparedDocumentAsset>,
  /// Document presentation mode updates (`(doc_id, primary_mode)`, e.g.
  /// `"edgeless"` for `.pptx`).
  pub primary_mode_updates: Vec<(Uuid, String)>,
  /// Inbound document IDs quarantined per-file without aborting sibling documents.
  pub quarantined_doc_ids: Vec<Uuid>,
  /// Per-file scrubbed diagnostics emitted during inbound document preparation.
  pub diagnostics: Vec<myoxus_domain::git_sync::GitSyncFileDiagnostic>,
}

/// Typed input for preparing Myoxus-side inbound document actions with resolved
/// Organizer placements and effective repository link paths.
pub struct PrepareMyoxusDocumentsInput<'a> {
  pub actions: &'a [SyncAction],
  pub git_files: &'a [(String, String)],
  pub non_markdown_docs: &'a [loader::LoadedGitDocument],
  pub blob_storage: Option<&'a dyn myoxus_application::ports::BlobStoragePort>,
  pub profile: &'a GitSyncProfile,
  pub server_origin: &'a str,
  pub authorized_documents: &'a [AuthorizedMarkdownDocument],
  pub external_ids_by_doc: &'a HashMap<Uuid, String>,
  pub bindings: &'a [GitSyncBinding],
  pub planned_paths: &'a HashMap<Uuid, String>,
  pub effective_export_paths: &'a HashMap<Uuid, String>,
  pub asset_keys_by_path: &'a HashMap<String, String>,
  pub admitted_assets_by_path: &'a HashMap<String, AdmittedMarkdownAttachment>,
  pub resolved_placements: &'a HashMap<Uuid, myoxus_application::git_sync::hierarchy::ResolvedInboundPlacement>,
}

/// Validate and materialize every Myoxus-side document mutation using resolved
/// Organizer placements and effective repository link paths.
pub async fn prepare_myoxus_document_actions_with_placements(
  pool: &sqlx::PgPool,
  input: PrepareMyoxusDocumentsInput<'_>,
) -> Result<PreparedMyoxusDocumentActions, String> {
  codecs::prepare_inbound_documents(pool, input).await
}

/// Resolve the exact repository path to write for an outbound `CreateInGit` or
/// `PushToGit` action.
///
/// For `CreateInGit` on an existing binding where Myoxus did not move the
/// document (e.g. re-creating a Git-deleted file after resolving
/// `ModifyVsDelete` with `MyoxusWins` or `ManualMerge`), prefer the existing
/// `binding.repo_path` so original mixed-case filenames are restored verbatim.
pub fn target_write_repo_path<'a>(
  action: &'a SyncAction,
  doc: &'a MyoxusDocState,
  binding_map: &HashMap<Uuid, &'a GitSyncBinding>,
) -> Option<&'a str> {
  if matches!(action.action, ReconcileAction::PushToGit) && !action.myoxus_moved {
    action
      .repo_path
      .as_deref()
      .or_else(|| binding_map.get(&action.binding_id).map(|b| b.repo_path.as_str()))
      .or(doc.planned_repo_path.as_deref())
  } else if matches!(action.action, ReconcileAction::CreateInGit)
    && !action.myoxus_moved
    && let Some(binding) = binding_map.get(&action.binding_id)
  {
    Some(binding.repo_path.as_str())
  } else {
    doc.planned_repo_path.as_deref().or(action.repo_path.as_deref())
  }
}

/// Execute all git-side actions (write/delete files in the working tree) in
/// two passes so outbound swaps, chained renames, case-only renames, and
/// delete+recreate sequences never clobber a newly written file.
#[instrument(skip_all)]
pub async fn execute_git_actions(
  git_repo: &dyn GitRepositoryPort,
  encode_ctx: &codecs::OutboundEncodeContext<'_>,
  actions: &[SyncAction],
  myoxus_docs: &[MyoxusDocState],
  profile: &GitSyncProfile,
  bindings: &[GitSyncBinding],
) -> ActionBatchResult {
  let mut result = ActionBatchResult::default();
  let doc_map: HashMap<Uuid, &MyoxusDocState> = myoxus_docs.iter().map(|d| (d.doc_id, d)).collect();
  let binding_map: HashMap<Uuid, &GitSyncBinding> = bindings.iter().map(|b| (b.id, b)).collect();
  let mut failed_move_delete_ids = HashSet::new();

  // Pass 1: Retire deleted paths and vacate old paths of outbound-moved docs.
  for action in actions {
    match &action.action {
      ReconcileAction::DeleteInGit => match execute_delete_from_git(git_repo, action, &binding_map).await {
        ActionOutcome::Success => {
          result.successes += 1;
          result.git_changed = true;
        }
        ActionOutcome::PartialFailure(msg) => {
          warn!(action_doc = %action.doc_id, error = %msg, "git action partial failure");
          result.failures += 1;
          result.failed_doc_ids.push(action.doc_id);
        }
        ActionOutcome::Skipped => {}
      },
      ReconcileAction::PushToGit if action.myoxus_moved => {
        let Some(doc) = doc_map.get(&action.doc_id) else {
          continue;
        };
        let source_format = codecs::source_format_for_action(action, &binding_map);
        if source_format.is_markdown() && doc.markdown.is_none() {
          continue;
        }
        let Some(target_path) = target_write_repo_path(action, doc, &binding_map) else {
          continue;
        };
        let Some(binding) = binding_map.get(&action.binding_id) else {
          continue;
        };
        if binding.repo_path == target_path {
          continue;
        }
        match git_repo.delete_file(&binding.repo_path).await {
          Ok(()) => {
            debug!(
              doc_id = %action.doc_id,
              old_path = %binding.repo_path,
              new_path = %target_path,
              "vacated old path before outbound move write"
            );
            result.git_changed = true;
          }
          Err(myoxus_application::git_sync::backend::GitError::NotFound(_)) => {
            debug!(
              doc_id = %action.doc_id,
              old_path = %binding.repo_path,
              "old path already absent before outbound move write"
            );
          }
          Err(error) => {
            let msg = format!(
              "move {} to {}: failed to delete old path: {error}",
              binding.repo_path, target_path
            );
            warn!(action_doc = %action.doc_id, error = %msg, "git action partial failure");
            result.failures += 1;
            result.failed_doc_ids.push(action.doc_id);
            failed_move_delete_ids.insert(action.doc_id);
          }
        }
      }
      _ => {}
    }
  }

  // Pass 2: Write all created and updated target paths via the unified codec registry.
  for action in actions {
    if !matches!(
      &action.action,
      ReconcileAction::CreateInGit | ReconcileAction::PushToGit
    ) {
      continue;
    }
    if failed_move_delete_ids.contains(&action.doc_id) {
      continue;
    }

    match execute_write_to_git(git_repo, encode_ctx, action, &doc_map, &binding_map, profile).await {
      Ok(written) => {
        result.written_paths.insert(action.doc_id, written.repo_path);
        result.written_git_hashes.insert(action.doc_id, written.git_source_hash);
        if let Some(blob_key) = written.source_blob_key_update {
          result.updated_source_blob_keys.insert(action.doc_id, blob_key);
        }
        if let Some(search_text) = written.extracted_search_text {
          result.outbound_extracted_search_text.push(search_text);
        }
        result.successes += 1;
        result.git_changed = true;
      }
      Err(msg) => {
        warn!(action_doc = %action.doc_id, error = %msg, "git action partial failure");
        result.failures += 1;
        result.failed_doc_ids.push(action.doc_id);
      }
    }
  }

  result
}

struct WrittenOutboundDoc {
  repo_path: String,
  git_source_hash: String,
  source_blob_key_update: Option<String>,
  extracted_search_text: Option<(String, String)>,
}

async fn execute_write_to_git(
  git_repo: &dyn GitRepositoryPort,
  encode_ctx: &codecs::OutboundEncodeContext<'_>,
  action: &SyncAction,
  doc_map: &HashMap<Uuid, &MyoxusDocState>,
  binding_map: &HashMap<Uuid, &GitSyncBinding>,
  profile: &GitSyncProfile,
) -> Result<WrittenOutboundDoc, String> {
  let doc = doc_map
    .get(&action.doc_id)
    .ok_or_else(|| format!("doc {} not found in myoxus state", action.doc_id))?;
  let repo_path = target_write_repo_path(action, doc, binding_map)
    .ok_or_else(|| format!("doc {} has no preflighted repository path", action.doc_id))?;
  let source_format = codecs::source_format_for_action(action, binding_map);
  let existing_binding = binding_map.get(&action.binding_id).copied();
  let encoded =
    codecs::encode_outbound_document_bytes(encode_ctx, source_format, action, doc, profile, existing_binding).await?;

  git_repo
    .write_file(repo_path, &encoded.bytes)
    .await
    .map_err(|e| format!("write_file({repo_path}): {e}"))?;
  debug!(doc_id = %action.doc_id, %repo_path, format = source_format.as_str(), "wrote document to git");
  Ok(WrittenOutboundDoc {
    repo_path: repo_path.to_string(),
    git_source_hash: encoded.git_source_hash,
    source_blob_key_update: encoded.source_blob_key_update,
    extracted_search_text: encoded.extracted_search_text,
  })
}

async fn execute_delete_from_git(
  git_repo: &dyn GitRepositoryPort,
  action: &SyncAction,
  binding_map: &HashMap<Uuid, &GitSyncBinding>,
) -> ActionOutcome {
  let Some(binding) = binding_map.get(&action.binding_id) else {
    return ActionOutcome::PartialFailure(format!(
      "binding {} not found in loaded bindings — cannot determine file path for deletion",
      action.binding_id
    ));
  };

  match git_repo.delete_file(&binding.repo_path).await {
    Ok(()) => {
      debug!(binding_id = %action.binding_id, repo_path = %binding.repo_path, "deleted file from git");
      ActionOutcome::Success
    }
    Err(myoxus_application::git_sync::backend::GitError::NotFound(_)) => {
      debug!(
        binding_id = %action.binding_id,
        repo_path = %binding.repo_path,
        "git file already absent before deletion — proceeding to tombstone binding"
      );
      ActionOutcome::Skipped
    }
    Err(e) => ActionOutcome::PartialFailure(format!("delete_file({}): {e}", binding.repo_path)),
  }
}

/// Typed input for building the post-run effective manifest document inventory.
pub struct EffectiveManifestInput<'a> {
  pub workspace_id: Uuid,
  pub docs: &'a [MyoxusDocState],
  pub actions: &'a [SyncAction],
  pub baseline_path_seeds: &'a [BaselinePathSeed],
  pub bindings: &'a [GitSyncBinding],
  pub git_files: &'a [(String, String)],
  pub non_markdown_docs: &'a [loader::LoadedGitDocument],
  pub quarantined_doc_ids: &'a HashSet<Uuid>,
  pub prepared: &'a PreparedMyoxusDocumentActions,
  pub resolved_placements: &'a HashMap<Uuid, myoxus_application::git_sync::hierarchy::ResolvedInboundPlacement>,
  pub previous: Option<&'a export::GitSyncManifest>,
}

/// Build the post-run output manifest document inventory.
pub fn effective_manifest_documents(
  input: EffectiveManifestInput<'_>,
) -> Result<(Vec<export::GitSyncManifestDocument>, HashMap<Uuid, String>), String> {
  let EffectiveManifestInput {
    workspace_id,
    docs,
    actions,
    baseline_path_seeds,
    bindings,
    git_files,
    non_markdown_docs,
    quarantined_doc_ids,
    prepared,
    resolved_placements,
    previous,
  } = input;
  let observed = git_files
    .iter()
    .map(|(path, content)| (path.as_str(), content.as_str()))
    .collect::<HashMap<_, _>>();
  let observed_binary: HashMap<&str, &loader::LoadedGitDocument> = non_markdown_docs
    .iter()
    .map(|doc| (doc.repo_path.as_str(), doc))
    .collect();
  let current = docs.iter().map(|doc| (doc.doc_id, doc)).collect::<HashMap<_, _>>();
  let binding_map: HashMap<Uuid, &GitSyncBinding> = bindings.iter().map(|b| (b.id, b)).collect();
  let placement = |id: Uuid, path: String, title: String, hash: String, source_format: GitSyncSourceFormat| {
    let resolved = resolved_placements.get(&id);
    let doc = current.get(&id);
    let old = previous.and_then(|manifest| manifest.documents.iter().find(|doc| doc.doc_id == id));
    export::GitSyncManifestDocument {
      doc_id: id,
      repo_path: path,
      title,
      content_hash: hash,
      source_format: (!source_format.is_markdown()).then_some(source_format),
      organizer_entry_id: resolved
        .map(|value| value.organizer_entry_id.clone())
        .or_else(|| doc.map(|doc| doc.organizer_entry_id.clone()))
        .unwrap_or_else(|| old.and_then(|doc| doc.organizer_entry_id.clone())),
      organizer_folder_ids: resolved
        .map(|value| value.folder_ids.clone())
        .or_else(|| doc.map(|doc| doc.organizer_folder_ids.clone()))
        .or_else(|| old.map(|doc| doc.organizer_folder_ids.clone()))
        .unwrap_or_default(),
    }
  };
  let mut entries = BTreeMap::new();
  let mut bodies = HashMap::new();
  for binding in bindings.iter().filter(|binding| !binding.tombstone) {
    if let Some(content) = observed.get(binding.repo_path.as_str()) {
      let (yaml, body) = export::split_markdown_file(content);
      if let Some(header) = yaml.as_deref().and_then(export::ExportFrontmatter::from_yaml) {
        if header.workspace_id != workspace_id || header.doc_id != binding.doc_id || header.sync_id != binding.sync_id {
          continue;
        }
      } else if yaml.is_some() {
        continue;
      }
      let parsed = import::parse_imported_file(&binding.repo_path, content)?;
      entries.insert(
        binding.doc_id,
        placement(
          binding.doc_id,
          binding.repo_path.clone(),
          parsed.title,
          myoxus_application::markdown::content_hash(&body),
          binding.source_format,
        ),
      );
      bodies.insert(binding.doc_id, body);
    } else if let Some(binary) = observed_binary.get(binding.repo_path.as_str()) {
      let title = current
        .get(&binding.doc_id)
        .map(|doc| doc.title.clone())
        .or_else(|| {
          previous
            .and_then(|manifest| manifest.documents.iter().find(|doc| doc.doc_id == binding.doc_id))
            .map(|doc| doc.title.clone())
        })
        .unwrap_or_else(|| binding.repo_path.clone());
      entries.insert(
        binding.doc_id,
        placement(
          binding.doc_id,
          binding.repo_path.clone(),
          title,
          binary.content_hash.clone(),
          binding.source_format,
        ),
      );
    } else if quarantined_doc_ids.contains(&binding.doc_id) {
      // Preserve active scan-quarantined bindings in the manifest so a
      // temporary MIME/size/preflight violation never triggers a spurious
      // commit stripping the still-bound document from `.myoxus/git-sync-manifest.json`.
      if let Some(prev_doc) =
        previous.and_then(|manifest| manifest.documents.iter().find(|doc| doc.doc_id == binding.doc_id))
      {
        entries.insert(binding.doc_id, prev_doc.clone());
      } else if let Some(hash) = binding.content_hash.clone() {
        let title = current
          .get(&binding.doc_id)
          .map(|doc| doc.title.clone())
          .unwrap_or_else(|| binding.repo_path.clone());
        entries.insert(
          binding.doc_id,
          placement(
            binding.doc_id,
            binding.repo_path.clone(),
            title,
            hash,
            binding.source_format,
          ),
        );
      }
    }
  }
  for seed in baseline_path_seeds {
    let Some(binding) = binding_map.get(&seed.binding_id) else {
      continue;
    };
    if let Some(content) = observed.get(seed.repo_path.as_str()) {
      let (_, body) = export::split_markdown_file(content);
      let title = current
        .get(&binding.doc_id)
        .map(|doc| doc.title.clone())
        .unwrap_or_else(|| {
          import::parse_imported_file(&seed.repo_path, content)
            .map(|parsed| parsed.title)
            .unwrap_or_default()
        });
      entries.insert(
        binding.doc_id,
        placement(
          binding.doc_id,
          seed.repo_path.clone(),
          title,
          myoxus_application::markdown::content_hash(&body),
          binding.source_format,
        ),
      );
      bodies.insert(binding.doc_id, body);
    } else if let Some(binary) = observed_binary.get(seed.repo_path.as_str()) {
      let title = current
        .get(&binding.doc_id)
        .map(|doc| doc.title.clone())
        .unwrap_or_else(|| seed.repo_path.clone());
      entries.insert(
        binding.doc_id,
        placement(
          binding.doc_id,
          seed.repo_path.clone(),
          title,
          binary.content_hash.clone(),
          binding.source_format,
        ),
      );
    }
  }
  for action in actions {
    match action.action {
      ReconcileAction::DeleteInGit | ReconcileAction::DeleteInMyoxus => {
        entries.remove(&action.doc_id);
        bodies.remove(&action.doc_id);
      }
      ReconcileAction::CreateInGit | ReconcileAction::PushToGit => {
        let doc = current
          .get(&action.doc_id)
          .ok_or("selected outbound document is missing")?;
        let path = target_write_repo_path(action, doc, &binding_map)
          .map(str::to_string)
          .ok_or("selected outbound path is missing")?;
        let source_format = codecs::source_format_for_action(action, &binding_map);
        if source_format.is_markdown() {
          let body = doc.markdown.clone().ok_or("selected outbound body is missing")?;
          entries.insert(
            action.doc_id,
            placement(
              action.doc_id,
              path,
              doc.title.clone(),
              myoxus_application::markdown::content_hash(&body),
              source_format,
            ),
          );
          bodies.insert(action.doc_id, body);
        } else {
          let hash = doc
            .content_hash
            .clone()
            .or_else(|| binding_map.get(&action.binding_id).and_then(|b| b.content_hash.clone()))
            .ok_or("selected outbound non-Markdown hash is missing")?;
          entries.insert(
            action.doc_id,
            placement(action.doc_id, path, doc.title.clone(), hash, source_format),
          );
        }
      }
      ReconcileAction::MoveInMyoxus => {
        let path = action
          .repo_path
          .clone()
          .ok_or("inbound moved document path is missing")?;
        let source_format = codecs::source_format_for_action(action, &binding_map);
        if let Some(raw) = observed.get(path.as_str()) {
          let (_, body) = export::split_markdown_file(raw);
          let title = current
            .get(&action.doc_id)
            .map(|doc| doc.title.clone())
            .unwrap_or_else(|| {
              import::parse_imported_file(&path, raw)
                .map(|parsed| parsed.title)
                .unwrap_or_default()
            });
          entries.insert(
            action.doc_id,
            placement(
              action.doc_id,
              path,
              title,
              myoxus_application::markdown::content_hash(&body),
              source_format,
            ),
          );
          bodies.insert(action.doc_id, body);
        } else if let Some(binary) = observed_binary.get(path.as_str()) {
          let title = current
            .get(&action.doc_id)
            .map(|doc| doc.title.clone())
            .unwrap_or_else(|| path.clone());
          entries.insert(
            action.doc_id,
            placement(
              action.doc_id,
              path,
              title,
              binary.content_hash.clone(),
              binary.source_format,
            ),
          );
        } else {
          return Err("inbound moved file is missing from git worktree".into());
        }
      }
      _ => {}
    }
  }
  for document in &prepared.upserts {
    let action = actions
      .iter()
      .find(|action| action.doc_id == document.doc_id)
      .ok_or("prepared inbound action is missing")?;
    let path = action
      .repo_path
      .clone()
      .ok_or("prepared inbound source path is missing")?;
    if let Some(raw) = observed.get(path.as_str()) {
      let (_, body) = export::split_markdown_file(raw);
      entries.insert(
        document.doc_id,
        placement(
          document.doc_id,
          path,
          document.title.clone(),
          myoxus_application::markdown::content_hash(&body),
          GitSyncSourceFormat::Markdown,
        ),
      );
      bodies.insert(document.doc_id, body);
    } else if let Some(binary) = observed_binary.get(path.as_str()) {
      entries.insert(
        document.doc_id,
        placement(
          document.doc_id,
          path,
          document.title.clone(),
          binary.content_hash.clone(),
          binary.source_format,
        ),
      );
    } else {
      return Err("prepared inbound file is missing".into());
    }
  }
  Ok((entries.into_values().collect(), bodies))
}

pub struct PreparedOverviewPublication {
  pub manifest: export::GitSyncManifest,
  pub writes: BTreeMap<String, Vec<u8>>,
  pub deletes: Vec<String>,
}

pub struct OverviewPublicationInput<'a> {
  pub pool: &'a sqlx::PgPool,
  pub profile: &'a GitSyncProfile,
  pub origin: &'a str,
  pub service: &'a myoxus_application::workspace_overview::WorkspaceOverviewService,
  pub snapshot: &'a myoxus_application::organizer::OrganizerSnapshot,
  pub manifest: export::GitSyncManifest,
  pub bodies: HashMap<Uuid, String>,
  pub prepared: &'a PreparedMyoxusDocumentActions,
  pub actions: &'a [SyncAction],
  pub bindings: &'a [GitSyncBinding],
  pub file_actions: &'a [FileReconcileAction],
  pub file_bindings: &'a [myoxus_domain::git_sync::GitSyncFileBinding],
  pub observed: BTreeSet<String>,
  pub previous: Option<&'a export::GitSyncManifest>,
  pub asset_paths: &'a HashMap<String, String>,
  pub capture: myoxus_application::markdown::PreparedMarkdownBatchExport,
  pub scope: &'a export::GitSyncWriterScope,
}

/// Prepare derived README overview publications without touching the mirror.
pub async fn prepare_overview_publication(
  input: OverviewPublicationInput<'_>,
) -> Result<PreparedOverviewPublication, String> {
  let OverviewPublicationInput {
    pool,
    profile,
    origin,
    service,
    snapshot,
    mut manifest,
    bodies,
    prepared,
    actions,
    bindings,
    file_actions,
    file_bindings,
    mut observed,
    previous,
    asset_paths,
    capture,
    scope,
  } = input;
  use myoxus_application::{
    git_sync::{overview::plan_git_overview_paths, projection::OrganizerProjection},
    markdown::{AuthorizedMarkdownBatchDocument, MarkdownBatchReferenceInventory},
  };
  let emitted = manifest.documents.iter().map(|doc| doc.doc_id).collect::<HashSet<_>>();
  let authz_store = SqlxGitSyncStore::new(pool.clone());
  let authz = DocumentAuthorizationGate::new(&authz_store);
  let (source, overview) = service
    .read_git_source(
      profile.owner_id,
      authz.permissions(),
      snapshot,
      &emitted,
      &prepared.upserts,
      &prepared.deletes,
    )
    .await
    .map_err(|error| error.to_string())?;
  for action in actions {
    if matches!(action.action, ReconcileAction::DeleteInGit)
      || (matches!(action.action, ReconcileAction::PushToGit) && action.myoxus_moved)
    {
      if let Some(binding) = bindings.iter().find(|binding| binding.id == action.binding_id) {
        observed.remove(&binding.repo_path);
      }
    }
  }
  let mut file_owners = file_bindings
    .iter()
    .filter(|binding| !binding.tombstoned)
    .map(|binding| (binding.repo_path.clone(), binding.id.to_string()))
    .collect::<BTreeMap<_, _>>();
  for action in file_actions {
    match action {
      FileReconcileAction::DeleteFromGit { repo_path, .. } => {
        observed.remove(repo_path);
        file_owners.remove(repo_path);
      }
      FileReconcileAction::DeleteFromMyoxus { repo_path, .. } => {
        file_owners.remove(repo_path);
      }
      FileReconcileAction::PushToGit {
        repo_path, blob_key, ..
      } => {
        observed.insert(repo_path.clone());
        file_owners.insert(repo_path.clone(), blob_key.clone());
      }
      FileReconcileAction::PullToMyoxus { repo_path, .. } => {
        file_owners.insert(repo_path.clone(), "prepared inbound file".into());
      }
      _ => {}
    }
  }
  let final_documents = manifest
    .documents
    .iter()
    .map(|doc| (doc.doc_id, doc.repo_path.clone()))
    .collect::<HashMap<_, _>>();
  observed.extend(final_documents.values().cloned());
  let paths = plan_git_overview_paths(
    profile.workspace_id,
    &profile.root_path,
    &OrganizerProjection {
      revision: snapshot.revision.clone(),
      folders: manifest.folders.clone(),
      documents: Default::default(),
    },
    &final_documents,
    &file_owners,
    &observed,
    previous,
  )
  .map_err(|error| error.to_string())?;
  let external = source
    .documents
    .iter()
    .chain(source.overviews.values())
    .map(|doc| (doc.doc_id, doc.reference.resource_id().to_string()))
    .collect::<HashMap<_, _>>();
  let authorized = source
    .documents
    .iter()
    .chain(source.overviews.values())
    .map(|doc| AuthorizedMarkdownDocument {
      external_id: doc.reference.resource_id().into(),
      title: doc.title.clone(),
    });
  let batch = manifest.documents.iter().filter_map(|doc| {
    Some(AuthorizedMarkdownBatchDocument {
      external_id: external.get(&doc.doc_id)?.clone(),
      title: doc.title.clone(),
      path: doc.repo_path.clone(),
    })
  });
  let inventory = MarkdownBatchReferenceInventory::new_with_authorized(
    &format!("{}/workspace/{}", origin.trim_end_matches('/'), profile.workspace_id),
    authorized,
    batch,
  )
  .map_err(|error| error.to_string())?;
  let pages = std::iter::once(&overview.root)
    .chain(&overview.folders)
    .collect::<Vec<_>>();
  let intro_ids = pages
    .iter()
    .filter_map(|page| page.introduction.as_ref().map(|doc| doc.doc_id))
    .collect::<HashSet<_>>();
  let mut snapshots = capture.snapshots;
  for document in &prepared.upserts {
    if let Some(key) = external.get(&document.doc_id) {
      snapshots.insert(key.clone(), document.payload.clone());
    }
  }
  let missing = intro_ids
    .iter()
    .filter(|id| external.get(id).is_some_and(|key| !snapshots.contains_key(key)))
    .copied()
    .collect::<HashSet<_>>();
  let doc_service = DocService::new(Arc::new(SqlxDocStore::new(pool.clone())));
  for (id, body) in loader::load_projection_snapshots(&doc_service, profile.workspace_id, &missing)
    .await
    .map_err(|error| error.to_string())?
  {
    snapshots.insert(external.get(&id).ok_or("missing introduction identity")?.clone(), body);
  }
  drop(pages);
  let intro_keys = intro_ids
    .iter()
    .filter_map(|id| external.get(id).cloned())
    .collect::<HashSet<_>>();
  let (mut inventory, mut snapshots, exact_targets) = tokio::task::spawn_blocking(move || {
    let exact = intro_keys
      .iter()
      .filter_map(|key| snapshots.get(key))
      .try_fold(false, |needed, body| {
        inventory
          .requires_native_export_targets(body)
          .map(|current| needed || current)
      })
      .map_err(|error| error.to_string())?;
    Ok::<_, String>((inventory, snapshots, exact))
  })
  .await
  .map_err(|error| error.to_string())??;
  if exact_targets {
    let missing = emitted
      .iter()
      .filter(|id| external.get(id).is_some_and(|key| !snapshots.contains_key(key)))
      .copied()
      .collect::<HashSet<_>>();
    for (id, body) in loader::load_projection_snapshots(&doc_service, profile.workspace_id, &missing)
      .await
      .map_err(|error| error.to_string())?
    {
      if let Some(key) = external.get(&id) {
        snapshots.insert(key.clone(), body);
      }
    }
  }
  let asset_paths = asset_paths.clone();
  let scope = scope.clone();
  tokio::task::spawn_blocking(move || {
    if exact_targets {
      let allowed = external.values().map(String::as_str).collect::<HashSet<_>>();
      inventory = inventory
        .with_target_snapshots(
          snapshots
            .iter()
            .filter(|(key, _)| allowed.contains(key.as_str()))
            .map(|(key, body)| (key.as_str(), body.as_slice())),
        )
        .and_then(|inventory| {
          inventory.with_materialized_target_sources(
            bodies
              .iter()
              .filter_map(|(id, body)| Some((external.get(id)?.as_str(), body.as_str()))),
          )
        })
        .map_err(|error| error.to_string())?;
    }
    let writes = myoxus_application::git_sync::overview::render_git_overview_batch(
      &source.workspace.name,
      &overview,
      &paths,
      &inventory,
      &snapshots,
      &|key| asset_paths.get(key).filter(|path| observed.contains(*path)).cloned(),
      &mut manifest,
    )?;
    for path in writes
      .keys()
      .map(String::as_str)
      .chain(paths.retired.iter().map(|path| path.as_str()))
    {
      if scope.excludes(path).map_err(|error| error.to_string())? {
        return Err("generated Git-Sync output enters a delegated repository scope".to_string());
      }
    }
    manifest.validate_overviews(manifest.workspace_id, file_owners.keys().map(String::as_str))?;
    Ok(PreparedOverviewPublication {
      manifest,
      writes,
      deletes: paths
        .retired
        .into_iter()
        .map(|path| path.as_str().to_string())
        .collect(),
    })
  })
  .await
  .map_err(|error| error.to_string())?
}
