// SPDX-License-Identifier: AGPL-3.0-or-later
//! Markdown document codec for Git Sync (`source_format = 'markdown'`).
//!
//! Owns inbound Markdown->Yjs batch preparation (with relative document links,
//! image rewriting, `myoxus:attachment` link materialization, and canonical
//! persisted-body baseline projection), outbound frontmatter+Markdown
//! serialization, and Markdown conflict resolution payloads.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use tracing::warn;
use uuid::Uuid;

use myoxus_application::doc::{DocService, InitialDocumentProvenance, InitialDocumentProvenanceMode};
use myoxus_application::git_sync::backend::GitRepositoryPort;
use myoxus_application::git_sync::doc_reconcile_plan::{MyoxusDocState, SyncAction};
use myoxus_application::git_sync::export::{self, ExportFrontmatter};
use myoxus_application::git_sync::finalization::PreparedDocumentUpsert;
use myoxus_application::git_sync::import;
use myoxus_application::git_sync::reconcile::ReconcileAction;
use myoxus_application::markdown::{
  AdmittedMarkdownAttachment, AuthorizedMarkdownBatchDocument, MarkdownBatchReferenceInventory,
  MarkdownProjectionPolicy, content_hash, markdown_image_sources, prepare_markdown_batch_import_with_attachments,
  prepare_markdown_import, project_document_in_batch_with_assets, resolve_markdown_attachment_link,
  rewrite_markdown_image_sources, yjs_to_markdown,
};
use myoxus_domain::git_sync::{GitSyncConflict, GitSyncProfile, GitSyncSourceFormat};
use myoxus_infrastructure::doc::SqlxDocStore;
use myoxus_infrastructure::git_sync::SqlxGitSyncStore;

use super::{GitSyncDocumentCodec, ResolvedConflictPayload};
use crate::git_sync_engine::conflicts::ConflictResolutionError;
use crate::git_sync_engine::executor::{PrepareMyoxusDocumentsInput, PreparedMyoxusDocumentActions};
use crate::git_sync_engine::loader;

pub struct MarkdownDocumentCodec;

pub static MARKDOWN_CODEC: MarkdownDocumentCodec = MarkdownDocumentCodec;

impl GitSyncDocumentCodec for MarkdownDocumentCodec {
  fn source_format(&self) -> GitSyncSourceFormat {
    GitSyncSourceFormat::Markdown
  }
}

/// Compose YAML frontmatter + Markdown body bytes for an outbound Markdown write.
pub fn encode_outbound_markdown(
  action: &SyncAction,
  doc: &MyoxusDocState,
  profile: &GitSyncProfile,
) -> Result<Vec<u8>, String> {
  let Some(markdown) = &doc.markdown else {
    return Err(format!(
      "doc {} reached outbound execution without a loaded body",
      action.doc_id
    ));
  };
  let frontmatter = ExportFrontmatter {
    sync_id: action.sync_id,
    doc_id: doc.doc_id,
    workspace_id: profile.workspace_id,
    title: doc.title.clone(),
  };
  Ok(export::compose_markdown_file(&frontmatter, markdown.as_str()).into_bytes())
}

/// Validate and materialize every Markdown Myoxus-side document mutation before
/// Git can move, capturing both the canonical persisted-body baseline (`M_L`)
/// and independently observed Git body hash (`M_G`).
pub async fn prepare_inbound_markdown_documents(
  pool: &sqlx::PgPool,
  input: PrepareMyoxusDocumentsInput<'_>,
) -> Result<PreparedMyoxusDocumentActions, String> {
  let PrepareMyoxusDocumentsInput {
    actions,
    git_files,
    non_markdown_docs: _,
    blob_storage: _,
    profile,
    server_origin,
    authorized_documents,
    external_ids_by_doc,
    bindings,
    planned_paths,
    effective_export_paths,
    asset_keys_by_path,
    admitted_assets_by_path,
    resolved_placements,
  } = input;
  let mut prepared = PreparedMyoxusDocumentActions {
    actions: actions.to_vec(),
    ..PreparedMyoxusDocumentActions::default()
  };
  for action in &mut prepared.actions {
    if matches!(
      action.action,
      ReconcileAction::CreateInMyoxus | ReconcileAction::PullToMyoxus | ReconcileAction::PullAndMoveInMyoxus
    ) && action.doc_id.is_nil()
    {
      action.doc_id = Uuid::new_v4();
    }
  }
  let parsed_files = if prepared.actions.iter().any(|action| {
    action.source_format.is_markdown()
      && matches!(
        action.action,
        ReconcileAction::CreateInMyoxus | ReconcileAction::PullToMyoxus | ReconcileAction::PullAndMoveInMyoxus
      )
  }) {
    git_files
      .iter()
      .map(|(path, content)| {
        import::parse_imported_file(path, content).map_err(|error| format!("parse imported Markdown {path}: {error}"))
      })
      .collect::<Result<Vec<_>, _>>()?
  } else {
    Vec::new()
  };
  let mut imports = Vec::new();
  for (index, action) in prepared.actions.iter().enumerate() {
    match action.action {
      ReconcileAction::CreateInMyoxus | ReconcileAction::PullToMyoxus | ReconcileAction::PullAndMoveInMyoxus
        if action.source_format.is_markdown() =>
      {
        let (file_index, _) = parsed_files
          .iter()
          .enumerate()
          .find(|(_, imported)| imported.sync_id == Some(action.sync_id))
          .or_else(|| {
            action.repo_path.as_ref().and_then(|target| {
              parsed_files
                .iter()
                .enumerate()
                .find(|(_, imported)| &imported.repo_path == target)
            })
          })
          .ok_or_else(|| {
            format!(
              "no matching Git file for sync_id {} (repo_path: {:?})",
              action.sync_id, action.repo_path
            )
          })?;
        imports.push((index, file_index));
      }
      ReconcileAction::DeleteInMyoxus => prepared.deletes.push(action.doc_id),
      _ => {}
    }
  }
  if imports.is_empty() {
    return Ok(prepared);
  }
  let deleted = prepared.deletes.iter().copied().collect::<HashSet<_>>();
  let git_deleted = prepared
    .actions
    .iter()
    .filter(|action| matches!(action.action, ReconcileAction::DeleteInGit))
    .map(|action| action.doc_id)
    .collect::<HashSet<_>>();
  let replaced = imports
    .iter()
    .map(|(index, _)| prepared.actions[*index].doc_id)
    .collect::<HashSet<_>>();
  // Existing file identities come from authorized bindings, never frontmatter
  // doc_id values. Unchanged targets keep their current native trees; only
  // documents actually replaced in this batch receive a reserved namespace.
  let metadata_by_external = authorized_documents
    .iter()
    .map(|document| (document.external_id.as_str(), document))
    .collect::<HashMap<_, _>>();
  let mut batch = planned_paths
    .iter()
    .filter_map(|(doc_id, path)| {
      if deleted.contains(doc_id) {
        return None;
      }
      let external_id = external_ids_by_doc.get(doc_id)?;
      let document = metadata_by_external.get(external_id.as_str())?;
      Some((
        external_id.clone(),
        AuthorizedMarkdownBatchDocument {
          external_id: external_id.clone(),
          title: document.title.clone(),
          path: path.clone(),
        },
      ))
    })
    .collect::<HashMap<_, _>>();
  let bound_documents = bindings
    .iter()
    .filter_map(|binding| {
      if deleted.contains(&binding.doc_id) || git_deleted.contains(&binding.doc_id) {
        return None;
      }
      let external_id = external_ids_by_doc.get(&binding.doc_id)?;
      let metadata = metadata_by_external.get(external_id.as_str())?;
      let path = parsed_files
        .iter()
        .find(|imported| imported.sync_id == Some(binding.sync_id))
        .map(|imported| imported.repo_path.clone())
        .or_else(|| {
          git_files
            .iter()
            .any(|(path, _)| path == &binding.repo_path)
            .then(|| binding.repo_path.clone())
        })?;
      Some((
        external_id.clone(),
        AuthorizedMarkdownBatchDocument {
          external_id: external_id.clone(),
          title: metadata.title.clone(),
          path,
        },
      ))
    })
    .collect::<HashMap<_, _>>();
  batch.extend(bound_documents);
  let mut internal_ids_by_external = external_ids_by_doc
    .iter()
    .map(|(id, external)| (external.clone(), *id))
    .collect::<HashMap<_, _>>();
  for (index, file_index) in &imports {
    let imported = &parsed_files[*file_index];
    let document = AuthorizedMarkdownBatchDocument {
      external_id: external_ids_by_doc
        .get(&prepared.actions[*index].doc_id)
        .cloned()
        .unwrap_or_else(|| prepared.actions[*index].doc_id.to_string()),
      title: imported.title.clone(),
      path: imported.repo_path.clone(),
    };
    internal_ids_by_external.insert(document.external_id.clone(), prepared.actions[*index].doc_id);
    batch.insert(document.external_id.clone(), document);
  }
  let deleted_external_ids = deleted
    .iter()
    .filter_map(|id| external_ids_by_doc.get(id))
    .collect::<HashSet<_>>();
  let document_base_url = format!(
    "{}/workspace/{}",
    server_origin.trim_end_matches('/'),
    profile.workspace_id
  );
  let authorized = authorized_documents
    .iter()
    .filter(|document| !deleted_external_ids.contains(&document.external_id))
    .cloned()
    .collect::<Vec<_>>();
  let batch = batch.into_values().collect::<Vec<_>>();
  let input_paths = batch
    .iter()
    .map(|document| (document.external_id.clone(), document.path.clone()))
    .collect::<HashMap<_, _>>();
  let export_batch = batch
    .iter()
    .cloned()
    .map(|mut document| {
      if let Some(path) = internal_ids_by_external
        .get(&document.external_id)
        .and_then(|id| effective_export_paths.get(id).or_else(|| planned_paths.get(id)))
      {
        document.path = path.clone();
      }
      document
    })
    .collect::<Vec<_>>();
  let export_paths = export_batch
    .iter()
    .map(|document| (internal_ids_by_external[&document.external_id], document.path.clone()))
    .collect::<HashMap<_, _>>();
  let export_inventory =
    MarkdownBatchReferenceInventory::new_with_authorized(&document_base_url, authorized.iter().cloned(), export_batch)
      .map_err(|error| format!("Markdown baseline path batch: {error}"))?;
  let inventory = MarkdownBatchReferenceInventory::new_with_authorized(&document_base_url, authorized, batch)
    .map_err(|error| format!("Markdown reference batch: {error}"))?;
  let current_ids = external_ids_by_doc
    .keys()
    .filter(|id| !deleted.contains(id) && !replaced.contains(id))
    .copied()
    .collect::<HashSet<_>>();
  let service = DocService::new(Arc::new(SqlxDocStore::new(pool.clone())));
  let current = loader::load_projection_snapshots(&service, profile.workspace_id, &current_ids)
    .await
    .map_err(|error| format!("Markdown target snapshots: {error}"))?;
  let current = current
    .into_iter()
    .map(|(id, binary)| (external_ids_by_doc[&id].clone(), binary))
    .collect::<Vec<_>>();
  let workspace_id = profile.workspace_id;
  let actor_user_id = profile.owner_id;
  let profile_id = profile.id;
  let external_ids_by_doc = external_ids_by_doc.clone();
  let asset_keys_by_path = asset_keys_by_path.clone();
  let admitted_assets_by_path = admitted_assets_by_path.clone();
  let placement_folders_by_doc: HashMap<Uuid, Vec<String>> = resolved_placements
    .iter()
    .map(|(doc_id, placement)| (*doc_id, placement.folder_ids.clone()))
    .collect();
  tokio::task::spawn_blocking(move || {
    let mut snapshots = current.into_iter().collect::<HashMap<_, _>>();
    let inventory = inventory
      .with_target_snapshots(snapshots.iter().map(|(id, binary)| (id.as_str(), binary.as_slice())))
      .and_then(|inventory| {
        inventory.with_exported_target_sources(snapshots.keys().filter_map(|id| {
          let path = input_paths.get(id)?;
          let observed = parsed_files.iter().find(|imported| &imported.repo_path == path)?;
          Some((id.as_str(), observed.markdown.as_str()))
        }))
      })
      .and_then(|inventory| {
        inventory.with_import_sources(imports.iter().map(|(_, file_index)| {
          let imported = &parsed_files[*file_index];
          (imported.repo_path.as_str(), imported.markdown.as_str())
        }))
      })
      .map_err(|error| format!("Markdown target batch: {error}"))?;
    let mut baseline_inputs = Vec::with_capacity(imports.len());
    for (index, file_index) in imports {
      let imported = &parsed_files[file_index];
      let action = &prepared.actions[index];
      let references = inventory
        .for_source(&imported.repo_path)
        .map_err(|error| format!("Markdown references for {}: {error}", imported.repo_path))?;
      let replacements = markdown_image_sources(&imported.markdown)
        .into_iter()
        .filter_map(|source| {
          let path = references.resolve_import_asset_path(&source)?;
          let key = asset_keys_by_path.get(&path)?;
          Some((source, key.clone()))
        })
        .collect();
      let markdown = rewrite_markdown_image_sources(&imported.markdown, &replacements)
        .map_err(|error| format!("Markdown image preparation: {error}"))?;
      let payload = prepare_markdown_batch_import_with_attachments(
        &imported.title,
        &markdown,
        &references,
        &|dest_url, link_title| {
          resolve_markdown_attachment_link(&references, &admitted_assets_by_path, dest_url, link_title)
        },
      )
      .map_err(|error| format!("Markdown to Yjs for {}: {error}", imported.repo_path))?;
      if !payload.diagnostics.is_empty() {
        warn!(
          path = %imported.repo_path,
          diagnostics = payload.diagnostics.len(),
          "Git Markdown import retained unresolved document references"
        );
      }
      let external_id = external_ids_by_doc
        .get(&action.doc_id)
        .cloned()
        .unwrap_or_else(|| action.doc_id.to_string());
      snapshots.insert(external_id.clone(), payload.yjs_binary.clone());
      baseline_inputs.push((action.doc_id, external_id, file_index));
      prepared.upserts.push(PreparedDocumentUpsert {
        observed_at: chrono::DateTime::from_timestamp_micros(chrono::Utc::now().timestamp_micros())
          .expect("current server timestamp"),
        doc_id: action.doc_id,
        workspace_id,
        expected_create: matches!(action.action, ReconcileAction::CreateInMyoxus),
        title: imported.title.clone(),
        actor_user_id,
        payload: payload.yjs_binary,
        organizer_folder_ids: placement_folders_by_doc
          .get(&action.doc_id)
          .cloned()
          .unwrap_or_default(),
        provenance: InitialDocumentProvenance {
          idempotency_key: Some(format!(
            "git-sync-import:{}:{}:{}",
            profile_id, action.sync_id, action.doc_id
          )),
          client_family: Some("git-sync".to_string()),
          client_version: None,
          client_instance_id: Some(profile_id.to_string()),
          provenance_mode: InitialDocumentProvenanceMode::ExplicitImport,
          client_created_at: None,
          client_updated_at: None,
          client_created_by: None,
          client_updated_by: None,
          historical_user_mapping_id: None,
          source_property_doc_revision: action.repo_path.clone(),
        },
      });
    }
    let exported = export_inventory
      .prepare_export_snapshots(snapshots)
      .map_err(|error| format!("prepare persisted import baselines: {error}"))?;
    for (doc_id, external_id, file_index) in baseline_inputs {
      let imported = &parsed_files[file_index];
      let references = exported
        .references
        .for_source(&export_paths[&doc_id])
        .map_err(|error| format!("import baseline references: {error}"))?;
      let projected = project_document_in_batch_with_assets(
        &exported.snapshots[&external_id],
        &imported.title,
        MarkdownProjectionPolicy::default(),
        &references,
        &|key| {
          asset_keys_by_path
            .iter()
            .filter(|(_, asset)| asset.as_str() == key)
            .map(|(path, _)| path)
            .min()
            .and_then(|path| references.resolve_export_asset_path(path))
            .or_else(|| Some(key.to_string()))
        },
        &|key| {
          asset_keys_by_path
            .iter()
            .filter(|(_, asset)| asset.as_str() == key)
            .map(|(path, _)| path)
            .min()
            .and_then(|path| references.resolve_export_asset_path(path))
        },
      )
      .map_err(|error| format!("project persisted import baseline: {error}"))?;
      prepared
        .imported_hashes
        .insert(doc_id, (projected.content_hash, imported.content_hash.clone()));
    }
    Ok(prepared)
  })
  .await
  .map_err(|error| format!("Markdown import worker: {error}"))?
}

/// Materialize Git Markdown bytes during `GitWins` conflict resolution.
pub async fn prepare_conflict_git_wins(
  store: &SqlxGitSyncStore,
  profile: &GitSyncProfile,
  conflict: &GitSyncConflict,
  target_git_path: &str,
  git_repo: Option<&dyn GitRepositoryPort>,
) -> Result<ResolvedConflictPayload, ConflictResolutionError> {
  let git_markdown = match conflict.git_content.as_deref() {
    Some(content) => content.to_string(),
    None => {
      let repo = git_repo
        .ok_or_else(|| ConflictResolutionError::Validation("git content is required for GitWins resolution".into()))?;
      let bytes = repo
        .read_file_bounded(target_git_path, crate::git_sync_engine::loader::MAX_FILE_SIZE_BYTES)
        .await
        .map_err(|e| ConflictResolutionError::Git(format!("failed to read Git file {target_git_path}: {e}")))?;
      String::from_utf8(bytes).map_err(|_| {
        ConflictResolutionError::Validation("git file is not valid UTF-8 Markdown for GitWins resolution".into())
      })?
    }
  };
  let chosen = normalize_markdown_for_snapshot(target_git_path, &git_markdown)?;
  let (yjs_binary, normalized_hash) =
    convert_markdown_to_snapshot(store, profile, target_git_path, &chosen.title, &chosen.body).await?;
  Ok(ResolvedConflictPayload {
    title: chosen.title,
    yjs_binary,
    baseline_content_hash: normalized_hash,
    git_source_hash: chosen.hash_for_baseline,
    primary_mode: None,
    source_blob_key: None,
    blobs: Vec::new(),
  })
}

/// Materialize manually merged Markdown during `ManualMerge` conflict resolution.
pub async fn prepare_conflict_manual_merge(
  store: &SqlxGitSyncStore,
  profile: &GitSyncProfile,
  target_git_path: &str,
  merged_content: &str,
) -> Result<ResolvedConflictPayload, ConflictResolutionError> {
  let chosen = normalize_markdown_for_snapshot(target_git_path, merged_content)?;
  let (yjs_binary, normalized_hash) =
    convert_markdown_to_snapshot(store, profile, target_git_path, &chosen.title, &chosen.body).await?;
  Ok(ResolvedConflictPayload {
    title: chosen.title,
    yjs_binary,
    baseline_content_hash: normalized_hash,
    git_source_hash: chosen.hash_for_baseline,
    primary_mode: None,
    source_blob_key: None,
    blobs: Vec::new(),
  })
}

struct SnapshotMarkdown {
  title: String,
  body: String,
  hash_for_baseline: String,
}

fn normalize_markdown_for_snapshot(
  repo_path: &str,
  content: &str,
) -> Result<SnapshotMarkdown, ConflictResolutionError> {
  let (_, body) = export::split_markdown_file(content);
  let title = import::parse_imported_file(repo_path, content)
    .ok()
    .map(|parsed| parsed.title)
    .filter(|title| !title.trim().is_empty())
    .or_else(|| select_markdown_heading(&body))
    .unwrap_or_else(|| "Git Sync Conflict Resolution".to_string());
  Ok(SnapshotMarkdown {
    hash_for_baseline: content_hash(&body),
    title,
    body,
  })
}

fn select_markdown_heading(markdown: &str) -> Option<String> {
  markdown.lines().find_map(|line| {
    let trimmed = line.trim();
    trimmed
      .strip_prefix("# ")
      .map(str::trim)
      .filter(|title| !title.is_empty())
      .map(ToOwned::to_owned)
  })
}

async fn convert_markdown_to_snapshot(
  store: &SqlxGitSyncStore,
  profile: &GitSyncProfile,
  source_repo_path: &str,
  title: &str,
  markdown: &str,
) -> Result<(Vec<u8>, String), ConflictResolutionError> {
  let file_bindings = store
    .get_file_bindings_by_profile(profile.id)
    .await
    .map_err(|e| ConflictResolutionError::Storage(format!("failed to load file bindings for conflict import: {e}")))?;
  let admitted_assets_by_path: HashMap<String, AdmittedMarkdownAttachment> = file_bindings
    .into_iter()
    .filter(|binding| !binding.tombstoned)
    .map(|binding| {
      (
        binding.repo_path,
        AdmittedMarkdownAttachment {
          blob_key: binding.blob_key,
          mime_type: binding.mime_type,
          file_size: binding.file_size,
        },
      )
    })
    .collect();
  let workspace_id = profile.workspace_id;
  let source_path = source_repo_path.to_string();
  let conversion_title = title.to_string();
  let markdown = markdown.to_string();
  tokio::task::spawn_blocking(move || {
    if admitted_assets_by_path.is_empty() {
      let prepared = prepare_markdown_import(&conversion_title, &markdown)
        .map_err(|error| format!("failed to convert markdown to Yjs snapshot: {error}"))?;
      let normalized = yjs_to_markdown(&prepared.yjs_binary)
        .map_err(|error| format!("failed to project resolved Yjs snapshot: {error}"))?
        .ok_or_else(|| "resolved Yjs snapshot has no page".to_string())?;
      return Ok::<_, String>((prepared.yjs_binary, content_hash(&normalized.markdown)));
    }
    // Use `references` strictly for relative asset path resolution (never for
    // document-link resolution, which would otherwise manufacture synthetic
    // self-references or spurious fragment diagnostics).
    let inventory = MarkdownBatchReferenceInventory::new_myoxus_uri(
      workspace_id,
      Vec::new(),
      vec![AuthorizedMarkdownBatchDocument {
        external_id: "asset-path-anchor".to_string(),
        title: conversion_title.clone(),
        path: source_path.clone(),
      }],
    )
    .map_err(|error| format!("failed to build conflict asset reference inventory: {error}"))?;
    let references = inventory
      .for_source(&source_path)
      .map_err(|error| format!("failed to resolve conflict Markdown source path: {error}"))?;
    let image_replacements: HashMap<String, String> = markdown_image_sources(&markdown)
      .into_iter()
      .filter_map(|source| {
        let path = references.resolve_import_asset_path(&source)?;
        let asset = admitted_assets_by_path.get(&path)?;
        Some((source, asset.blob_key.clone()))
      })
      .collect();
    let rewritten = rewrite_markdown_image_sources(&markdown, &image_replacements)
      .map_err(|error| format!("failed to rewrite conflict Markdown image sources: {error}"))?;
    let prepared = yjs::markdown_to_yjs_with_link_and_attachment_resolver(
      &conversion_title,
      &rewritten,
      &|target| match target {
        yjs::MarkdownLinkTarget::Url(_) => yjs::MarkdownLinkResolution::Ordinary,
        yjs::MarkdownLinkTarget::Wiki(t) if t.contains('#') => yjs::MarkdownLinkResolution::Unsupported,
        yjs::MarkdownLinkTarget::Wiki(_) => yjs::MarkdownLinkResolution::Unresolved,
      },
      &|dest_url, link_title| {
        resolve_markdown_attachment_link(&references, &admitted_assets_by_path, dest_url, link_title)
      },
    )
    .map_err(|error| format!("failed to convert markdown to Yjs snapshot: {error}"))?;
    let asset_paths: HashMap<String, String> =
      admitted_assets_by_path
        .iter()
        .fold(HashMap::new(), |mut map, (path, asset)| {
          map
            .entry(asset.blob_key.clone())
            .and_modify(|existing| {
              if path < existing {
                *existing = path.clone();
              }
            })
            .or_insert_with(|| path.clone());
          map
        });
    let projected = yjs::extract_text_from_yjs_with_options(
      &prepared.yjs_binary,
      &|_| true,
      &|_| None,
      &|key| {
        asset_paths
          .get(key)
          .and_then(|path| references.resolve_export_asset_path(path))
          .or_else(|| Some(key.to_string()))
      },
      Some(&|key| {
        asset_paths
          .get(key)
          .and_then(|path| references.resolve_export_asset_path(path))
      }),
      yjs::MarkdownFootnotePolicy::Standard,
    )
    .map_err(|error| format!("failed to project resolved Yjs snapshot: {error}"))?;
    Ok::<_, String>((prepared.yjs_binary, content_hash(&projected.markdown)))
  })
  .await
  .map_err(|error| ConflictResolutionError::Storage(format!("resolved Markdown conversion task failed: {error}")))?
  .map_err(ConflictResolutionError::Validation)
}
