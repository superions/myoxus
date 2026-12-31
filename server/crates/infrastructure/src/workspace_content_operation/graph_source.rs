// SPDX-License-Identifier: AGPL-3.0-or-later
//! PostgreSQL graph-closure, reference, and target-inventory queries for content operations.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::Arc;

use async_trait::async_trait;
use chrono::Utc;
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Row};
use tracing::instrument;
use uuid::Uuid;

use myoxus_application::auth::{AuthError, AuthResult};
use myoxus_application::git_sync::{export as git_export, overview as git_overview, projection as git_projection};
use myoxus_application::organizer::{OrganizerService, OrganizerSnapshot, OrganizerSnapshotNode};
use myoxus_application::workspace_content_operation::authorization::WorkspaceContentOwnerPrincipal;
use myoxus_application::workspace_content_operation::control::{
  WorkspaceContentGraphSourcePort, WorkspaceContentPreparedGraph,
};
use myoxus_application::workspace_content_operation::preflight::{
  WorkspaceContentGraphBuilder, WorkspaceContentGraphInput, WorkspaceContentGraphReference,
  WorkspaceContentGraphResource, WorkspaceContentPreflightGraph, WorkspaceContentReferencePurpose,
  WorkspaceContentSelection, WorkspaceContentTargetDefinition,
};
use myoxus_application::workspace_content_operation::{
  WorkspaceContentGitSyncCapturePort, WorkspaceContentGitSyncChoice, WorkspaceContentGitSyncDelegation,
  WorkspaceContentGitSyncDocument, WorkspaceContentGitSyncFile, WorkspaceContentGitSyncPlan,
  WorkspaceContentOperationRequest, WorkspaceContentOperationSelection, WorkspaceContentRedirectRepository,
};
use myoxus_domain::entities::OwnerPrincipalType;
use myoxus_domain::ids::UserId;
use myoxus_domain::workspace_content_operation::{
  WorkspaceContentBlocker, WorkspaceContentErrorCode, WorkspaceContentIdMapping, WorkspaceContentOperationKind,
  WorkspaceContentResourceKind, WorkspaceContentResourceRef,
};

use crate::git_sync::SqlxGitSyncStore;

use super::git_undo;
use super::operation_control::{PgWorkspaceContentOperationRepository, make_resource, workspace_overview_state};
use super::redirect::PgWorkspaceContentRedirectRepository;

/// PostgreSQL/Yjs-backed topology source for API admission.
#[derive(Clone)]
pub struct PgWorkspaceContentGraphSource {
  pool: PgPool,
  doc: myoxus_application::doc::DocService,
  organizer: OrganizerService<myoxus_application::doc::DocService>,
  git_capture: Option<Arc<dyn WorkspaceContentGitSyncCapturePort>>,
}

impl PgWorkspaceContentGraphSource {
  pub fn new(pool: PgPool, doc: myoxus_application::doc::DocService) -> Self {
    Self {
      pool,
      doc: doc.clone(),
      organizer: OrganizerService::new(doc),
      git_capture: None,
    }
  }

  pub fn with_git_capture(mut self, capture: Arc<dyn WorkspaceContentGitSyncCapturePort>) -> Self {
    self.git_capture = Some(capture);
    self
  }
}

/// Reconstruct the Git ownership side of an Extract from persisted profile,
/// Organizer and binding facts. An absent profile is not a Git choice; an
/// ambiguous profile or path is a blocker, never an implicit Disconnect.
async fn extract_git_scope_plan(
  pool: &PgPool,
  actor_id: UserId,
  request: &WorkspaceContentOperationRequest,
  organizer: &OrganizerSnapshot,
  graph: &WorkspaceContentPreflightGraph,
  capture: Option<&dyn WorkspaceContentGitSyncCapturePort>,
) -> AuthResult<(Option<WorkspaceContentGitSyncPlan>, Vec<WorkspaceContentBlocker>)> {
  let profile_ids: Vec<Uuid> =
    sqlx::query_scalar("SELECT id FROM git_sync_profiles WHERE workspace_id = $1 ORDER BY id")
      .bind(request.source_workspace_id)
      .fetch_all(pool)
      .await
      .map_err(PgWorkspaceContentOperationRepository::storage)?;
  let Some(&profile_id) = profile_ids.first() else {
    return if request.git_sync_choice.is_some() {
      Err(AuthError::InvalidInput(
        WorkspaceContentErrorCode::RequestInvalid.as_str().into(),
      ))
    } else {
      Ok((None, Vec::new()))
    };
  };
  if profile_ids.len() != 1 {
    return Ok((None, vec![WorkspaceContentBlocker::GitSyncScopeAmbiguous]));
  }
  let store = SqlxGitSyncStore::new(pool.clone());
  let profile = store
    .get_profile(profile_id)
    .await
    .map_err(|_| AuthError::Storage(WorkspaceContentErrorCode::InventoryInvalid.as_str().into()))?;
  let choice = request.git_sync_choice.unwrap_or(WorkspaceContentGitSyncChoice::Move);
  let scope = store
    .writer_scope(&profile)
    .await
    .map_err(|_| AuthError::Storage(WorkspaceContentErrorCode::InventoryInvalid.as_str().into()))?;
  let mut blockers = Vec::new();
  let busy:bool=sqlx::query_scalar("SELECT
    EXISTS(SELECT 1 FROM git_sync_runs WHERE profile_id=$1 AND (status IN ('Pending','Running') OR reconciliation_required))
    OR EXISTS(SELECT 1 FROM git_sync_partial_sessions WHERE profile_id=$1 AND status='Open')
    OR EXISTS(SELECT 1 FROM git_sync_bootstrap_attempts WHERE profile_id=$1 AND phase IN ('Prepared','RemoteApplied'))
    OR EXISTS(SELECT 1 FROM git_sync_profiles p JOIN git_sync_credentials c ON c.id=p.credential_id JOIN git_token_rotation r ON r.profile_id=c.profile_id WHERE p.id=$1 AND r.state='Rotating')
    OR EXISTS(SELECT 1 FROM workspace_content_extract_targets WHERE git_sync_pending AND git_sync_plan->>'sourceProfileId'=$1::text)")
    .bind(profile_id).fetch_one(pool).await.map_err(PgWorkspaceContentOperationRepository::storage)?;
  if busy {
    blockers.push(WorkspaceContentBlocker::GitSyncBusy);
  }
  if store.assert_profile_scope_unambiguous(&profile).await.is_err() {
    blockers.push(WorkspaceContentBlocker::GitSyncScopeAmbiguous);
  }
  let doc_rows = sqlx::query("SELECT id, external_id FROM docs WHERE workspace_id = $1 AND external_id IS NOT NULL")
    .bind(request.source_workspace_id)
    .fetch_all(pool)
    .await
    .map_err(PgWorkspaceContentOperationRepository::storage)?;
  let ids_by_external = doc_rows
    .into_iter()
    .map(|row| (row.get::<String, _>("external_id"), row.get::<Uuid, _>("id")))
    .collect();
  let projection = git_projection::project_organizer(organizer, &ids_by_external);
  let folder_id = match &request.selection {
    WorkspaceContentOperationSelection::FolderSubtree { folder_id } => folder_id,
    _ => {
      return Err(AuthError::InvalidInput(
        WorkspaceContentErrorCode::RequestInvalid.as_str().into(),
      ));
    }
  };
  if !projection
    .folders
    .iter()
    .any(|folder| folder.organizer_id == *folder_id)
  {
    return Ok((None, vec![WorkspaceContentBlocker::GitSyncOwnershipUnproven]));
  }
  let document_bindings = store
    .get_bindings_by_profile(profile_id)
    .await
    .map_err(|_| AuthError::Storage(WorkspaceContentErrorCode::InventoryInvalid.as_str().into()))?;
  let file_bindings = store
    .get_file_bindings_by_profile(profile_id)
    .await
    .map_err(|_| AuthError::Storage(WorkspaceContentErrorCode::InventoryInvalid.as_str().into()))?;
  let document_paths = document_bindings
    .iter()
    .filter(|binding| !binding.tombstone)
    .map(|binding| (binding.doc_id, binding.repo_path.clone()))
    .collect();
  let file_owners = file_bindings
    .iter()
    .filter(|binding| !binding.tombstoned)
    .map(|binding| (binding.repo_path.clone(), format!("file:{}", binding.id)))
    .collect();
  let mut capture_paths = document_bindings
    .iter()
    .filter(|binding| !binding.tombstone)
    .map(|binding| binding.repo_path.clone())
    .chain(
      file_bindings
        .iter()
        .filter(|binding| !binding.tombstoned)
        .map(|binding| binding.repo_path.clone()),
    )
    .collect::<Vec<_>>();
  let captured = if let Some(capture) = capture {
    capture.capture(actor_id, &profile, folder_id, &capture_paths).await?
  } else {
    None
  };
  let observed = captured.as_ref().map_or_else(
    || {
      document_bindings
        .iter()
        .map(|binding| binding.repo_path.clone())
        .chain(file_bindings.iter().map(|binding| binding.repo_path.clone()))
        .collect()
    },
    |capture| capture.observed_paths.clone(),
  );
  let planned = git_overview::plan_git_overview_paths(
    profile.workspace_id,
    &profile.root_path,
    &projection,
    &document_paths,
    &file_owners,
    &observed,
    captured.as_ref().map(|capture| &capture.manifest),
  );
  let Ok(planned) = planned else {
    return Ok((None, vec![WorkspaceContentBlocker::GitSyncScopeAmbiguous]));
  };
  let Some(overview) = planned.folders.get(folder_id) else {
    return Ok((None, vec![WorkspaceContentBlocker::GitSyncOwnershipUnproven]));
  };
  let Some((target_root, _)) = overview.as_str().rsplit_once('/') else {
    return Ok((None, vec![WorkspaceContentBlocker::GitSyncOwnershipUnproven]));
  };
  let target_root = target_root.to_string();
  let prefix = format!("{target_root}/");
  let source_root = profile.root_path.trim_end_matches('/');
  if target_root.is_empty() || (!source_root.is_empty() && !target_root.starts_with(&format!("{source_root}/"))) {
    blockers.push(WorkspaceContentBlocker::GitSyncScopeAmbiguous);
  }
  if scope.excludes(&target_root).unwrap_or(true)
    || projection
      .folders
      .iter()
      .filter(|folder| {
        planned
          .folders
          .get(&folder.organizer_id)
          .and_then(|path| path.as_str().rsplit_once('/').map(|(dir, _)| dir == target_root))
          .unwrap_or(false)
      })
      .count()
      != 1
  {
    blockers.push(WorkspaceContentBlocker::GitSyncScopeAmbiguous);
  }
  let selected_doc_ids = graph
    .resources
    .iter()
    .filter(|resource| resource.resource.kind() == WorkspaceContentResourceKind::Document)
    .filter_map(|resource| resource.permission_resource_id)
    .collect::<BTreeSet<_>>();
  let baselines = store
    .get_baselines_by_profile(profile_id)
    .await
    .map_err(|_| AuthError::Storage(WorkspaceContentErrorCode::InventoryInvalid.as_str().into()))?;
  let baseline_by_binding = baselines
    .into_iter()
    .map(|baseline| (baseline.binding_id, baseline.content_hash))
    .collect::<HashMap<_, _>>();
  let mut documents = Vec::new();
  for binding in document_bindings.iter().filter(|binding| !binding.tombstone) {
    let in_subtree = binding.repo_path.starts_with(&prefix);
    if in_subtree && scope.excludes(&binding.repo_path).unwrap_or(true) {
      blockers.push(WorkspaceContentBlocker::GitSyncScopeAmbiguous);
    }
    if selected_doc_ids.contains(&binding.doc_id) != in_subtree {
      blockers.push(WorkspaceContentBlocker::GitSyncScopeAmbiguous);
    }
    if in_subtree {
      documents.push(WorkspaceContentGitSyncDocument {
        binding_id: binding.id,
        doc_id: binding.doc_id,
        sync_id: binding.sync_id,
        repo_path: binding.repo_path.clone(),
        content_hash: binding.content_hash.clone(),
        baseline_hash: baseline_by_binding.get(&binding.id).cloned(),
        baseline_repo_path: binding.baseline_repo_path.clone(),
        baseline_myoxus_path: binding.baseline_myoxus_path.clone(),
        source_format: binding.source_format,
      });
    }
  }
  let mut files = Vec::new();
  let mut shared_files = Vec::new();
  for binding in file_bindings
    .iter()
    .filter(|binding| !binding.tombstoned && !binding.repo_path.starts_with(&prefix))
  {
    let Some(mapping) = graph.mappings.iter().map(|entry| &entry.mapping).find(|mapping| {
      mapping.source.kind() == WorkspaceContentResourceKind::Blob && mapping.source.resource_id() == binding.blob_key
    }) else {
      continue;
    };
    let target_repo_path = git_export::asset_repo_path(&target_root, mapping.target.resource_id(), &binding.mime_type)
      .map_err(|_| AuthError::InvalidInput(WorkspaceContentErrorCode::InventoryInvalid.as_str().into()))?
      .as_str()
      .to_owned();
    if observed.contains(&target_repo_path) {
      blockers.push(WorkspaceContentBlocker::GitSyncScopeAmbiguous);
    }
    shared_files.push(
      myoxus_application::workspace_content_operation::WorkspaceContentGitSyncSharedFile {
        source: WorkspaceContentGitSyncFile {
          binding_id: binding.id,
          blob_key: binding.blob_key.clone(),
          repo_path: binding.repo_path.clone(),
          content_hash: binding.content_hash.clone(),
        },
        target_blob_key: mapping.target.resource_id().into(),
        target_repo_path,
        mime_type: binding.mime_type.clone(),
        file_size: binding.file_size,
      },
    );
  }
  for binding in file_bindings
    .iter()
    .filter(|binding| !binding.tombstoned && binding.repo_path.starts_with(&prefix))
  {
    if scope.excludes(&binding.repo_path).unwrap_or(true) {
      blockers.push(WorkspaceContentBlocker::GitSyncScopeAmbiguous);
    }
    files.push(WorkspaceContentGitSyncFile {
      binding_id: binding.id,
      blob_key: binding.blob_key.clone(),
      repo_path: binding.repo_path.clone(),
      content_hash: binding.content_hash.clone(),
    });
  }
  let target_manifest = git_export::extracted_manifest_path(&target_root)
    .map_err(|_| AuthError::InvalidInput(WorkspaceContentErrorCode::InventoryInvalid.as_str().into()))?;
  capture_paths.push(overview.as_str().to_string());
  if let Some(captured) = &captured {
    // The branch's complete physical inventory must have an owner, not just
    // the paths already recorded in SQL. An unbound authored sibling would
    // otherwise silently be transferred by a directory-level handoff.
    let unowned_path = captured
      .observed_paths
      .iter()
      .filter(|path| path.starts_with(&prefix))
      .filter(|path| !scope.excludes(path).unwrap_or(true))
      .any(|path| {
        !documents.iter().any(|binding| binding.repo_path == *path)
          && !files.iter().any(|binding| binding.repo_path == *path)
          && !captured.manifest.folders.iter().any(|folder| {
            folder.overview.as_ref().is_some_and(|output| {
              output.repo_path == *path && captured.path_hashes.get(path) == Some(&output.content_hash)
            })
          })
      });
    if captured
      .manifest
      .validate_overviews(profile.workspace_id, document_paths.values().map(String::as_str))
      .is_err()
      || captured
        .manifest
        .folders
        .iter()
        .find(|folder| folder.organizer_id == *folder_id)
        .and_then(|folder| folder.overview.as_ref())
        .is_none_or(|output| {
          output.repo_path != overview.as_str()
            || captured.path_hashes.get(&output.repo_path) != Some(&output.content_hash)
        })
      || captured
        .manifest
        .documents
        .iter()
        .filter(|document| document.repo_path.starts_with(&prefix))
        .any(|document| {
          let Some(binding) = documents
            .iter()
            .find(|binding| binding.doc_id == document.doc_id && binding.repo_path == document.repo_path)
          else {
            return true;
          };
          if binding.source_format.is_markdown() {
            captured.document_body_hashes.get(&document.repo_path) != Some(&document.content_hash)
          } else {
            captured.path_hashes.get(&document.repo_path) != Some(&document.content_hash)
          }
        })
      || documents.iter().any(|binding| {
        !captured
          .manifest
          .documents
          .iter()
          .any(|document| document.doc_id == binding.doc_id && document.repo_path == binding.repo_path)
      })
      || capture_paths
        .iter()
        .filter(|path| path.starts_with(&prefix))
        .any(|path| !captured.path_hashes.contains_key(path))
      || captured.observed_paths.contains(&target_manifest)
      || shared_files
        .iter()
        .any(|file| captured.path_hashes.get(&file.source.repo_path) != Some(&file.source.content_hash))
      || unowned_path
    {
      blockers.push(WorkspaceContentBlocker::GitSyncOwnershipUnproven);
    }
  } else {
    // A binding and its baseline identify known files but cannot exclude an
    // unbound sibling in the same physical subtree. Until a complete persisted
    // inventory is available, an offline branch cannot prove exclusivity.
    blockers.push(WorkspaceContentBlocker::GitSyncOwnershipUnproven);
  }
  let unresolved: bool = sqlx::query_scalar(
    "SELECT EXISTS(SELECT 1 FROM git_sync_conflicts WHERE profile_id = $1 AND resolution = 'Open' AND left(repo_path, length($2)) = $2)
      OR EXISTS(SELECT 1 FROM git_sync_file_conflicts WHERE profile_id = $1 AND resolution = 'Open' AND left(repo_path, length($2)) = $2)",
  ).bind(profile_id).bind(&prefix)
    .fetch_one(pool).await.map_err(PgWorkspaceContentOperationRepository::storage)?;
  if unresolved && choice == WorkspaceContentGitSyncChoice::Move {
    blockers.push(WorkspaceContentBlocker::GitSyncConflicts);
  }
  blockers.sort();
  blockers.dedup();
  Ok((
    Some(WorkspaceContentGitSyncPlan {
      undo: None,
      target_configuration: Some(
        myoxus_application::workspace_content_operation::extract_git_profile_configuration(&profile),
      ),
      choice,
      source_profile_id: profile.id,
      source_profile_owner_id: profile.owner_id,
      source_profile_updated_at: profile.updated_at,
      source_scope_revision: profile.scope_revision,
      direction: profile.sync_direction,
      trigger: profile.trigger_mode,
      intended_enabled: profile.enabled,
      repository: profile.repo_url,
      branch: profile.branch,
      source_root: profile.root_path,
      source_manifest: profile.manifest_path,
      target_root,
      target_manifest,
      remote_oid: captured.as_ref().map(|capture| capture.head_oid.clone()),
      manifest_inventory: captured
        .as_ref()
        .map(|capture| serde_json::to_value(&capture.manifest))
        .transpose()
        .map_err(|_| AuthError::InvalidInput(WorkspaceContentErrorCode::EncodingFailed.as_str().into()))?,
      observed_hashes: captured.map(|capture| capture.path_hashes).unwrap_or_default(),
      documents,
      files,
      shared_files,
      delegated_descendants: scope
        .exclusions()
        .iter()
        .filter(|fence| fence.repo_path.as_str().starts_with(&prefix))
        .map(|fence| WorkspaceContentGitSyncDelegation {
          repo_path: fence.repo_path.as_str().to_owned(),
          is_directory: fence.is_directory,
          destination_profile_id: fence.destination_profile_id,
          originating_operation_id: fence.originating_operation_id,
          scope_revision: fence.scope_revision,
        })
        .collect(),
    }),
    blockers,
  ))
}

const MAX_GRAPH_INVENTORY_RESOURCES: usize = 4_096;

#[async_trait]
impl WorkspaceContentGraphSourcePort for PgWorkspaceContentGraphSource {
  #[instrument(skip(self, request, mapping_overrides), fields(%operation_id, %actor_id, kind = ?request.kind, source_workspace_id = %request.source_workspace_id, target_workspace_id = %request.target_workspace_id, ?origin_operation_id))]
  async fn prepare_with_origin(
    &self,
    actor_id: UserId,
    operation_id: Uuid,
    request: &WorkspaceContentOperationRequest,
    mapping_overrides: Vec<WorkspaceContentIdMapping>,
    origin_operation_id: Option<Uuid>,
  ) -> AuthResult<WorkspaceContentPreparedGraph> {
    let mut prepared = self.prepare(actor_id, operation_id, request, mapping_overrides).await?;
    if let Some(origin) = origin_operation_id {
      prepared.authorization_options.git_sync_plan = git_undo::prepare(
        &self.pool,
        self.git_capture.as_deref(),
        actor_id,
        origin,
        request,
        &prepared.input,
      )
      .await?;
    }
    if request.kind == WorkspaceContentOperationKind::Move && prepared.authorization_options.git_sync_plan.is_none() {
      // Ordinary Workspace Move does not execute a Git-Sync scope handoff.
      // Block at preflight whenever any moved source document still owns an
      // active Git-Sync binding so ownership cannot drift from profile_id.
      let doc_ids = prepared
        .input
        .resources
        .iter()
        .filter(|resource| {
          resource.resource.kind() == WorkspaceContentResourceKind::Document
            && resource.resource.workspace_id() == request.source_workspace_id
        })
        .filter_map(|resource| resource.permission_resource_id)
        .collect::<Vec<_>>();
      if !doc_ids.is_empty() {
        let active_bindings = sqlx::query(
          "SELECT id, profile_id, doc_id
           FROM git_sync_document_bindings
           WHERE doc_id = ANY($1)
             AND NOT tombstone
           ORDER BY id ASC",
        )
        .bind(&doc_ids)
        .fetch_all(&self.pool)
        .await
        .map_err(PgWorkspaceContentOperationRepository::storage)?;
        if !active_bindings.is_empty() {
          let binding_ids = active_bindings
            .iter()
            .map(|row| row.get::<Uuid, _>("id"))
            .collect::<Vec<_>>();
          let profile_ids = active_bindings
            .iter()
            .map(|row| row.get::<Uuid, _>("profile_id"))
            .collect::<std::collections::BTreeSet<_>>();
          let bound_doc_ids = active_bindings
            .iter()
            .map(|row| row.get::<Uuid, _>("doc_id"))
            .collect::<std::collections::BTreeSet<_>>();
          tracing::warn!(
            %operation_id,
            %actor_id,
            source_workspace_id = %request.source_workspace_id,
            target_workspace_id = %request.target_workspace_id,
            ?profile_ids,
            ?binding_ids,
            doc_ids = ?bound_doc_ids,
            "workspace_content.move_preflight_blocked_active_git_sync_bindings"
          );
          if !prepared
            .authorization_options
            .git_sync_blockers
            .contains(&WorkspaceContentBlocker::GitSyncHandoffUnavailable)
          {
            prepared
              .authorization_options
              .git_sync_blockers
              .push(WorkspaceContentBlocker::GitSyncHandoffUnavailable);
          }
        }
      }
    }
    Ok(prepared)
  }
  #[instrument(skip(self, request, mapping_overrides), fields(source_workspace_id = %request.source_workspace_id, target_workspace_id = %request.target_workspace_id))]
  async fn prepare(
    &self,
    actor_id: UserId,
    operation_id: Uuid,
    request: &WorkspaceContentOperationRequest,
    mapping_overrides: Vec<WorkspaceContentIdMapping>,
  ) -> AuthResult<WorkspaceContentPreparedGraph> {
    if matches!(&request.selection, WorkspaceContentOperationSelection::Resources { resources }
      if resources.iter().any(|resource| resource.kind() == WorkspaceContentResourceKind::Collection))
    {
      return Err(AuthError::InvalidInput(
        WorkspaceContentErrorCode::SelectedResourceUnsupported.as_str().into(),
      ));
    }
    myoxus_application::workspace_content_operation::reject_collection_mappings(&mapping_overrides)?;
    let boundaries = sqlx::query(
      "SELECT id, owner_principal_type::text AS owner_principal_type,
              owner_principal_id, overview_settings, overview_revision
         FROM workspaces
        WHERE id = ANY($1) AND lifecycle_state = 'active' AND deleted_at IS NULL",
    )
    .bind([request.source_workspace_id, request.target_workspace_id])
    .fetch_all(&self.pool)
    .await
    .map_err(PgWorkspaceContentOperationRepository::storage)?;
    let extract = request.kind == WorkspaceContentOperationKind::ExtractFolder;
    let expected = if extract { 1 } else { 2 };
    if boundaries.len() != expected
      || !boundaries
        .iter()
        .any(|row| row.get::<Uuid, _>("id") == request.source_workspace_id)
      || (!extract
        && !boundaries
          .iter()
          .any(|row| row.get::<Uuid, _>("id") == request.target_workspace_id))
    {
      return Err(AuthError::NotFound(
        WorkspaceContentErrorCode::SourceWorkspaceMissing.as_str().to_string(),
      ));
    }
    let source_row = boundaries
      .iter()
      .find(|row| row.get::<Uuid, _>("id") == request.source_workspace_id)
      .expect("source boundary checked");
    if request.kind == WorkspaceContentOperationKind::Link {
      let WorkspaceContentOperationSelection::Resources { resources } = &request.selection else {
        return Err(AuthError::InvalidInput(
          WorkspaceContentErrorCode::RequestInvalid.as_str().into(),
        ));
      };
      let [selected] = resources.as_slice() else {
        return Err(AuthError::InvalidInput(
          WorkspaceContentErrorCode::RequestInvalid.as_str().into(),
        ));
      };
      let missing = match selected.kind() {
        WorkspaceContentResourceKind::Document => WorkspaceContentErrorCode::SourceDocumentMissing,
        WorkspaceContentResourceKind::Database => WorkspaceContentErrorCode::SourceDatabaseMissing,
        WorkspaceContentResourceKind::Tag => WorkspaceContentErrorCode::SourceTagMissing,
        WorkspaceContentResourceKind::Folder => WorkspaceContentErrorCode::SourceRootMissing,
        _ => {
          return Err(AuthError::InvalidInput(
            WorkspaceContentErrorCode::SelectedResourceUnsupported.as_str().into(),
          ));
        }
      };
      if selected.workspace_id() != request.source_workspace_id {
        return Err(AuthError::InvalidInput(
          WorkspaceContentErrorCode::MappingPlanInvalid.as_str().into(),
        ));
      }
      // Link owns only placement. Never expand a Database's rows or read document payloads/catalogs.
      let source_organizer = if selected.kind() == WorkspaceContentResourceKind::Folder {
        Some(
          self
            .organizer
            .snapshot(request.source_workspace_id)
            .await
            .map_err(myoxus_application::workspace_content_operation::organizer_failure)?,
        )
      } else {
        None
      };
      let mut resource = load_graph_resource(&self.pool, selected, source_organizer.as_ref())
        .await?
        .ok_or_else(|| AuthError::NotFound(missing.as_str().into()))?;
      if selected.kind() == WorkspaceContentResourceKind::Folder {
        // Link admits this folder identity, independent of edits to its descendants.
        resource.revision = hex::encode(Sha256::digest(selected.resource_id().as_bytes()));
        resource.display_name = None;
      }
      let organizer = self
        .organizer
        .snapshot(request.target_workspace_id)
        .await
        .map_err(myoxus_application::workspace_content_operation::organizer_failure)?;
      return Ok(WorkspaceContentPreparedGraph {
        input: WorkspaceContentGraphInput {
          operation_id,
          kind: request.kind,
          source_workspace_id: request.source_workspace_id,
          target_workspace_id: request.target_workspace_id,
          selection: WorkspaceContentSelection::Resources(resources.clone()),
          resources: vec![resource],
          references: Vec::new(),
          target_definitions: Vec::new(),
          target_resource_ids: Vec::new(),
          mapping_overrides,
        },
        authorization_options: Default::default(),
        target_organizer_revision: Some(organizer.content_revision()),
      });
    }

    let selection_uses_organizer = match &request.selection {
      WorkspaceContentOperationSelection::FolderSubtree { .. } => true,
      WorkspaceContentOperationSelection::Resources { resources } => resources
        .iter()
        .any(|resource| matches!(resource.kind(), WorkspaceContentResourceKind::Folder)),
    };
    let source_organizer = if selection_uses_organizer {
      {
        Some(
          self
            .organizer
            .snapshot(request.source_workspace_id)
            .await
            .map_err(myoxus_application::workspace_content_operation::organizer_failure)?,
        )
      }
    } else {
      None
    };
    let selection = match (&request.selection, source_organizer.as_ref()) {
      (WorkspaceContentOperationSelection::Resources { resources }, _) => {
        WorkspaceContentSelection::Resources(resources.clone())
      }
      (WorkspaceContentOperationSelection::FolderSubtree { folder_id }, Some(snapshot)) => {
        WorkspaceContentSelection::FolderSubtree {
          organizer: snapshot.clone(),
          folder_id: folder_id.clone(),
        }
      }
      _ => {
        return Err(AuthError::InvalidInput(
          WorkspaceContentErrorCode::RequestInvalid.as_str().to_string(),
        ));
      }
    };
    let mut selected = match &request.selection {
      WorkspaceContentOperationSelection::Resources { resources } => resources.clone(),
      WorkspaceContentOperationSelection::FolderSubtree { .. } => {
        let mut resources = Vec::new();
        collect_organizer_resources(
          source_organizer.as_ref().expect("folder selection has organizer"),
          request.source_workspace_id,
          &mut resources,
        )?;
        resources
      }
    };
    selected.sort();
    selected.dedup();
    if selected.len() > MAX_GRAPH_INVENTORY_RESOURCES {
      return Err(AuthError::InvalidInput(
        WorkspaceContentErrorCode::InventoryLimit.as_str().to_string(),
      ));
    }
    let organizer_references = source_organizer
      .as_ref()
      .map(|snapshot| organizer_graph_references(snapshot, request.source_workspace_id))
      .transpose()?
      .unwrap_or_default();
    let (resources, references) = load_graph_closure(
      &self.pool,
      &self.doc,
      request.source_workspace_id,
      selected,
      match &request.selection {
        WorkspaceContentOperationSelection::Resources { resources } => resources.iter().cloned().collect(),
        WorkspaceContentOperationSelection::FolderSubtree { .. } => BTreeSet::new(),
      },
      source_organizer.as_ref(),
      organizer_references,
      true,
      request.kind != WorkspaceContentOperationKind::Copy,
    )
    .await?;
    if let WorkspaceContentOperationSelection::Resources { resources: roots } = &request.selection {
      for root in roots {
        if !resources.iter().any(|resource| &resource.resource == root) {
          let cause = match root.kind() {
            WorkspaceContentResourceKind::Document => WorkspaceContentErrorCode::SourceDocumentMissing,
            WorkspaceContentResourceKind::Database => WorkspaceContentErrorCode::SourceDatabaseMissing,
            WorkspaceContentResourceKind::Tag => WorkspaceContentErrorCode::SourceTagMissing,
            WorkspaceContentResourceKind::Blob => WorkspaceContentErrorCode::SourceBlobMissing,
            WorkspaceContentResourceKind::Folder => WorkspaceContentErrorCode::SourceRootMissing,
            WorkspaceContentResourceKind::Collection => WorkspaceContentErrorCode::SelectedResourceUnsupported,
          };
          return Err(AuthError::NotFound(cause.as_str().into()));
        }
      }
    }
    if request.kind == WorkspaceContentOperationKind::Copy {
      let selected_databases = resources
        .iter()
        .filter(|resource| resource.resource.kind() == WorkspaceContentResourceKind::Database)
        .map(|resource| resource.resource.resource_id().to_string())
        .collect::<BTreeSet<_>>();
      let configs = sqlx::query_scalar::<_, serde_json::Value>(
        "SELECT config_json FROM workspace_database_fields WHERE database_id::text=ANY($1) AND field_type='relation'",
      )
      .bind(selected_databases.iter().cloned().collect::<Vec<_>>())
      .fetch_all(&self.pool)
      .await
      .map_err(PgWorkspaceContentOperationRepository::storage)?;
      for config in configs {
        let config: myoxus_domain::database::DatabaseRelationFieldConfig = serde_json::from_value(config)
          .map_err(|_| AuthError::InvalidInput(WorkspaceContentErrorCode::DatabaseSnapshotInvalid.as_str().into()))?;
        if !selected_databases.contains(&config.target_database_id.to_string()) {
          return Err(AuthError::InvalidInput(
            WorkspaceContentErrorCode::RelationTargetOutsideSelection
              .as_str()
              .into(),
          ));
        }
      }
    }
    let graph_resource_refs = resources
      .iter()
      .map(|resource| resource.resource.clone())
      .collect::<Vec<_>>();
    let target_uses_organizer = graph_resource_refs
      .iter()
      .any(|resource| matches!(resource.kind(), WorkspaceContentResourceKind::Folder));
    let target_organizer = if !extract && target_uses_organizer {
      Some(
        self
          .organizer
          .snapshot(request.target_workspace_id)
          .await
          .map_err(myoxus_application::workspace_content_operation::organizer_failure)?,
      )
    } else {
      None
    };
    let (target_definitions, target_resource_ids) = if extract {
      (Vec::new(), Vec::new())
    } else {
      load_target_inventory(
        &self.pool,
        request.target_workspace_id,
        &graph_resource_refs,
        target_organizer.as_ref(),
        true,
      )
      .await?
    };
    let overview = if target_uses_organizer {
      Some(
        myoxus_application::workspace_content_operation::overview::WorkspaceContentOverviewSnapshot {
          source: workspace_overview_state(source_row, request.source_workspace_id)?,
          target: boundaries
            .iter()
            .find(|row| row.get::<Uuid, _>("id") == request.target_workspace_id)
            .map(|row| workspace_overview_state(row, request.target_workspace_id))
            .transpose()?,
          extracted_folder_id: match &request.selection {
            WorkspaceContentOperationSelection::FolderSubtree { folder_id } => Some(folder_id.clone()),
            _ => None,
          },
        },
      )
    } else {
      None
    };
    let target_organizer_revision = None;
    let principal_type = OwnerPrincipalType::parse(&source_row.get::<String, _>("owner_principal_type"))
      .ok_or_else(|| AuthError::Storage(WorkspaceContentErrorCode::InventoryInvalid.as_str().to_string()))?;
    let principal_id = source_row
      .get::<Option<Uuid>, _>("owner_principal_id")
      .unwrap_or(request.source_workspace_id);
    let input = WorkspaceContentGraphInput {
      operation_id,
      kind: request.kind,
      source_workspace_id: request.source_workspace_id,
      target_workspace_id: request.target_workspace_id,
      selection,
      resources,
      references,
      target_definitions,
      target_resource_ids,
      mapping_overrides,
    };
    let selected_graph = if extract {
      Some(
        WorkspaceContentGraphBuilder
          .build(input.clone())
          .map_err(|_| AuthError::InvalidInput(WorkspaceContentErrorCode::InventoryInvalid.as_str().into()))?,
      )
    } else {
      None
    };
    let (git_sync_plan, git_sync_blockers) = if extract {
      extract_git_scope_plan(
        &self.pool,
        actor_id,
        request,
        source_organizer
          .as_ref()
          .expect("Extract requires a folder Organizer capture"),
        selected_graph.as_ref().expect("Extract selection is derived"),
        self.git_capture.as_deref(),
      )
      .await?
    } else {
      (None, Vec::new())
    };
    Ok(WorkspaceContentPreparedGraph {
      input,
      authorization_options:
        myoxus_application::workspace_content_operation::authorization::WorkspaceContentAuthorizationOptions {
          overview,
          copy_document_acl: request.copy_document_acl,
          extract_target_principal: extract.then_some(WorkspaceContentOwnerPrincipal {
            principal_type,
            principal_id,
          }),
          git_sync_plan,
          git_sync_blockers,
        },
      target_organizer_revision,
    })
  }
}

/// Load the selected inventory and its transferable ownership closure. The
/// broad relation snapshot is bounded once; only owned edges expand the queue.
#[allow(clippy::too_many_arguments)]
async fn load_graph_closure(
  pool: &PgPool,
  doc: &myoxus_application::doc::DocService,
  workspace_id: Uuid,
  selected: Vec<WorkspaceContentResourceRef>,
  directly_selected: BTreeSet<WorkspaceContentResourceRef>,
  organizer: Option<&OrganizerSnapshot>,
  organizer_references: Vec<WorkspaceContentGraphReference>,
  portable_tags: bool,
  retained_history: bool,
) -> AuthResult<(Vec<WorkspaceContentGraphResource>, Vec<WorkspaceContentGraphReference>)> {
  let organizer_reference_count = organizer_references.len();
  let mut references = organizer_references;
  let workspace_root_folder_id = organizer.and_then(|snapshot| {
    snapshot
      .roots
      .iter()
      .find(|node| node.row.is_workspace_root())
      .map(|node| node.row.id.as_str())
  });
  references
    .extend(load_relational_graph_references(pool, workspace_id, portable_tags, workspace_root_folder_id).await?);
  let mut resources = BTreeMap::new();
  let mut queue = VecDeque::from(selected);
  while let Some(resource) = queue.pop_front() {
    if resources.contains_key(&resource) {
      continue;
    }
    if resources.len() >= MAX_GRAPH_INVENTORY_RESOURCES {
      return Err(AuthError::InvalidInput(
        WorkspaceContentErrorCode::InventoryLimit.as_str().to_string(),
      ));
    }
    let malformed_contained = !directly_selected.contains(&resource)
      && matches!(
        resource.kind(),
        WorkspaceContentResourceKind::Database | WorkspaceContentResourceKind::Tag
      )
      && Uuid::parse_str(resource.resource_id()).is_err();
    let snapshot = if malformed_contained {
      None
    } else {
      load_graph_resource(pool, &resource, organizer).await?
    };
    let Some(snapshot) = snapshot else {
      if portable_tags
        && resource.kind() == WorkspaceContentResourceKind::Tag
        && (directly_selected.contains(&resource)
          || references[organizer_reference_count..].iter().any(|reference| {
            reference.target == resource && reference.purpose == WorkspaceContentReferencePurpose::OwnedDependency
          }))
      {
        return Err(AuthError::NotFound(
          WorkspaceContentErrorCode::SourceTagMissing.as_str().into(),
        ));
      }
      // Organizer rows describe intended ownership, but the authoritative
      // resource stores decide whether their targets still exist. Keep
      // relational inconsistencies fail-closed; only Organizer-owned edges
      // can be reconciled from an authoritative absence here.
      let canonical = if !malformed_contained
        && matches!(
          resource.kind(),
          WorkspaceContentResourceKind::Document
            | WorkspaceContentResourceKind::Database
            | WorkspaceContentResourceKind::Tag
        ) {
        PgWorkspaceContentRedirectRepository::new(pool.clone(), doc.clone())
          .canonical_reference(&resource)
          .await?
      } else {
        None
      };
      for reference in references[..organizer_reference_count]
        .iter_mut()
        .filter(|reference| reference.target == resource)
      {
        reference.target_exists = canonical.is_some();
        if let Some(target) = &canonical {
          if target.workspace_id() == workspace_id {
            // Undo may return the same identity under a new local route.
            // Its contained placement still owns that live local document.
            reference.target = target.clone();
            queue.push_back(target.clone());
          } else {
            // A foreign moved target is lateral, never adopted as ownership.
            reference.purpose = WorkspaceContentReferencePurpose::Reference;
          }
        }
      }
      continue;
    };
    if resource.kind() == WorkspaceContentResourceKind::Document {
      references.extend(load_document_value_references(pool, doc, &snapshot, retained_history).await?);
    }
    if portable_tags && resource.kind() == WorkspaceContentResourceKind::Database {
      references.extend(load_database_tag_references(pool, &resource).await?);
    }
    resources.insert(resource.clone(), snapshot);
    for reference in references.iter().filter(|reference| {
      reference.source == resource
        && reference.purpose == WorkspaceContentReferencePurpose::OwnedDependency
        && reference.target_exists
    }) {
      queue.push_back(reference.target.clone());
    }
  }
  references.sort();
  references.dedup();
  Ok((resources.into_values().collect(), references))
}

/// Read Tags through their actual field kinds, including template values and
/// both saved filter forms. Collection rules never enter this inventory.
async fn load_database_tag_references(
  pool: &PgPool,
  resource: &WorkspaceContentResourceRef,
) -> AuthResult<Vec<WorkspaceContentGraphReference>> {
  use myoxus_domain::database::{DatabaseCellValueData, DatabaseFieldType, DatabaseViewConfig};
  let database_id = Uuid::parse_str(resource.resource_id())
    .map_err(|_| AuthError::InvalidInput(WorkspaceContentErrorCode::DatabaseIdentityInvalid.as_str().into()))?;
  let rows = sqlx::query(
    "SELECT cell.value_json AS value, field.field_type FROM workspace_database_cell_values cell
       JOIN workspace_database_fields field ON field.id = cell.field_id AND field.field_type IN ('tags', 'files')
       JOIN workspace_database_rows row_data ON row_data.id = cell.row_id AND row_data.deleted_at IS NULL
      WHERE cell.database_id = $1 AND cell.value_json IS NOT NULL
     UNION ALL
     SELECT template.initial_cell_values_json -> field.id::text, field.field_type
       FROM workspace_database_row_templates template
       JOIN workspace_database_fields field ON field.database_id = template.database_id AND field.field_type IN ('tags', 'files')
      WHERE template.database_id = $1 AND template.initial_cell_values_json ? field.id::text
      LIMIT 4097",
  )
  .bind(database_id)
  .fetch_all(pool)
  .await
  .map_err(PgWorkspaceContentOperationRepository::storage)?;
  if rows.len() > MAX_GRAPH_INVENTORY_RESOURCES {
    return Err(AuthError::InvalidInput(
      WorkspaceContentErrorCode::InventoryLimit.as_str().into(),
    ));
  }
  let mut ids = BTreeSet::new();
  let mut asset_ids = BTreeSet::new();
  for row in rows {
    let value: serde_json::Value = row.get("value");
    if value.is_null() {
      continue;
    }
    let field_type = match row.get::<String, _>("field_type").as_str() {
      "tags" => DatabaseFieldType::Tags,
      "files" => DatabaseFieldType::Files,
      _ => unreachable!("typed SQL inventory"),
    };
    let value = crate::workspace_database::PgDatabaseRepository::map_cell_value_from_json(field_type, value)
      .map_err(|_| AuthError::InvalidInput(WorkspaceContentErrorCode::DatabaseSnapshotInvalid.as_str().into()))?;
    match value {
      DatabaseCellValueData::Tags(tags) => ids.extend(tags),
      DatabaseCellValueData::Files(files) => asset_ids.extend(files.files.into_iter().map(|file| file.blob_key)),
      _ => {
        return Err(AuthError::InvalidInput(
          WorkspaceContentErrorCode::DatabaseSnapshotInvalid.as_str().into(),
        ));
      }
    }
  }
  let tag_fields = sqlx::query_scalar::<_, Uuid>(
    "SELECT id FROM workspace_database_fields WHERE database_id = $1 AND field_type = 'tags' LIMIT 4097",
  )
  .bind(database_id)
  .fetch_all(pool)
  .await
  .map_err(PgWorkspaceContentOperationRepository::storage)?
  .into_iter()
  .collect::<std::collections::HashSet<_>>();
  let views = sqlx::query_scalar::<_, serde_json::Value>(
    "SELECT config_json FROM workspace_database_views WHERE database_id = $1 LIMIT 4097",
  )
  .bind(database_id)
  .fetch_all(pool)
  .await
  .map_err(PgWorkspaceContentOperationRepository::storage)?;
  if tag_fields.len() > MAX_GRAPH_INVENTORY_RESOURCES || views.len() > MAX_GRAPH_INVENTORY_RESOURCES {
    return Err(AuthError::InvalidInput(
      WorkspaceContentErrorCode::InventoryLimit.as_str().into(),
    ));
  }
  for view in views {
    let view: DatabaseViewConfig = serde_json::from_value(view)
      .map_err(|_| AuthError::InvalidInput(WorkspaceContentErrorCode::DatabaseSnapshotInvalid.as_str().into()))?;
    ids.extend(
      myoxus_domain::database::workspace_content_view_tag_ids(&view, &tag_fields)
        .map_err(|_| AuthError::InvalidInput(WorkspaceContentErrorCode::SourceTagInvalid.as_str().into()))?,
    );
  }
  if ids.len() > MAX_GRAPH_INVENTORY_RESOURCES {
    return Err(AuthError::InvalidInput(
      WorkspaceContentErrorCode::InventoryLimit.as_str().into(),
    ));
  }
  let mut references = ids
    .into_iter()
    .map(|id| {
      Ok(WorkspaceContentGraphReference {
        relation: "workspace_database_cell_values".into(),
        source: resource.clone(),
        target: WorkspaceContentResourceRef::new(
          resource.workspace_id(),
          WorkspaceContentResourceKind::Tag,
          id.to_string(),
        )
        .map_err(|_| AuthError::InvalidInput(WorkspaceContentErrorCode::SourceTagInvalid.as_str().into()))?,
        purpose: WorkspaceContentReferencePurpose::OwnedDependency,
        target_exists: true,
      })
    })
    .collect::<AuthResult<Vec<_>>>()?;
  for key in asset_ids {
    let exists: bool =
      sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM blobs WHERE workspace_id=$1 AND key=$2 AND deleted_at IS NULL)")
        .bind(resource.workspace_id())
        .bind(&key)
        .fetch_one(pool)
        .await
        .map_err(PgWorkspaceContentOperationRepository::storage)?;
    if !exists {
      return Err(AuthError::NotFound(
        WorkspaceContentErrorCode::SourceBlobMissing.as_str().into(),
      ));
    }
    references.push(WorkspaceContentGraphReference {
      relation: "blobs".into(),
      source: resource.clone(),
      target: WorkspaceContentResourceRef::new(resource.workspace_id(), WorkspaceContentResourceKind::Blob, key)
        .map_err(|_| AuthError::InvalidInput(WorkspaceContentErrorCode::InventoryInvalid.as_str().into()))?,
      purpose: WorkspaceContentReferencePurpose::OwnedDependency,
      target_exists: true,
    });
  }
  Ok(references)
}

fn organizer_graph_references(
  snapshot: &OrganizerSnapshot,
  workspace_id: Uuid,
) -> AuthResult<Vec<WorkspaceContentGraphReference>> {
  fn row_resource(node: &OrganizerSnapshotNode, workspace_id: Uuid) -> AuthResult<Option<WorkspaceContentResourceRef>> {
    if node.row.is_folder() {
      return WorkspaceContentResourceRef::new(workspace_id, WorkspaceContentResourceKind::Folder, node.row.id.clone())
        .map(Some)
        .map_err(|_| AuthError::InvalidInput(WorkspaceContentErrorCode::MappingPlanInvalid.as_str().to_string()));
    }
    if node.row.effective_target_workspace_id(workspace_id) != workspace_id {
      return Ok(None);
    }
    let kind = match node
      .row
      .link_type()
      .map_err(|_| AuthError::InvalidInput(WorkspaceContentErrorCode::MappingPlanInvalid.as_str().to_string()))?
    {
      myoxus_application::organizer::OrganizerLinkType::Doc => WorkspaceContentResourceKind::Document,
      myoxus_application::organizer::OrganizerLinkType::Database => WorkspaceContentResourceKind::Database,
      myoxus_application::organizer::OrganizerLinkType::Collection => return Ok(None),
      myoxus_application::organizer::OrganizerLinkType::Tag => WorkspaceContentResourceKind::Tag,
      myoxus_application::organizer::OrganizerLinkType::FolderLink
      | myoxus_application::organizer::OrganizerLinkType::Workspace => return Ok(None),
    };
    Ok(WorkspaceContentResourceRef::new(workspace_id, kind, node.row.data.clone()).ok())
  }

  fn collect(
    node: &OrganizerSnapshotNode,
    workspace_id: Uuid,
    references: &mut Vec<WorkspaceContentGraphReference>,
  ) -> AuthResult<()> {
    let source = row_resource(node, workspace_id)?;
    for child in &node.children {
      if let (Some(source), Some(target)) = (source.as_ref(), row_resource(child, workspace_id)?) {
        references.push(WorkspaceContentGraphReference {
          relation: "doc_updates".to_string(),
          source: source.clone(),
          target,
          purpose: WorkspaceContentReferencePurpose::OwnedDependency,
          target_exists: true,
        });
      }
      collect(child, workspace_id, references)?;
    }
    Ok(())
  }

  let mut references = Vec::new();
  for root in &snapshot.roots {
    collect(root, workspace_id, &mut references)?;
  }
  Ok(references)
}

async fn load_relational_graph_references(
  pool: &PgPool,
  workspace_id: Uuid,
  portable_tags: bool,
  workspace_root_folder_id: Option<&str>,
) -> AuthResult<Vec<WorkspaceContentGraphReference>> {
  // Task sources retain internal Doc UUIDs; only a matching canonical source
  // association may project an editor key. Other reference kinds keep their contract.
  let rows = sqlx::query(
    "SELECT 'workspace_database_rows' AS relation, 'database' AS source_kind,
            database.id::text AS source_id, 'document' AS target_kind,
            document.external_id AS target_id, true AS target_exists, (document.doc_kind = 'database_row') AS owned, database.workspace_id AS target_workspace_id
       FROM workspace_database_rows row_data
       JOIN workspace_databases database ON database.id = row_data.database_id
       JOIN docs document ON document.id = row_data.doc_id
      WHERE database.workspace_id = $1 AND database.deleted_at IS NULL
        AND document.deleted_at IS NULL
     UNION ALL
     SELECT 'workspace_database_rows', 'database', database.id::text, 'document',
            document.external_id, true, true, database.workspace_id
       FROM workspace_database_row_templates template
       JOIN workspace_databases database ON database.id=template.database_id
       LEFT JOIN workspace_template_instances instance ON instance.workspace_id=database.workspace_id
         AND instance.template_id=template.template_id
       JOIN docs document ON document.id=COALESCE(template.content_document_id, instance.workspace_doc_id)
      WHERE database.workspace_id=$1 AND database.deleted_at IS NULL AND document.deleted_at IS NULL
     UNION ALL
     SELECT 'workspace_overview_documents', 'folder', COALESCE(wod.folder_id, $3), 'document',
            document.external_id, true, true, wod.workspace_id
       FROM workspace_overview_documents wod
       JOIN docs document ON document.id = wod.doc_id AND document.workspace_id = wod.workspace_id
      WHERE wod.workspace_id = $1
        AND wod.folder_deleted_at IS NULL
        AND document.doc_kind = 'overview'
        AND document.deleted_at IS NULL
        AND (wod.folder_id IS NOT NULL OR $3::text IS NOT NULL)
     UNION ALL
     SELECT 'workspace_tag_document_assignments', 'document', document.external_id,
            'tag', assignment.tag_id::text, true, true, assignment.workspace_id
       FROM workspace_tag_document_assignments assignment
       JOIN docs document ON document.id = assignment.doc_id
       JOIN workspace_tags tag ON tag.workspace_id = assignment.workspace_id
                              AND tag.id = assignment.tag_id
      WHERE assignment.workspace_id = $1 AND document.deleted_at IS NULL
        AND ($2 OR tag.archived_at IS NULL)
     UNION ALL
     SELECT 'database_document_references', 'database', reference.database_id::text,
            'document', CASE WHEN reference.reference_kind = 'task_source'
              THEN COALESCE(target_document.external_id, reference.raw_target_doc_id)
              ELSE reference.raw_target_doc_id END,
            target_document.id IS NOT NULL, false, reference.target_workspace_id
       FROM database_document_references reference
       JOIN workspace_databases database ON database.id = reference.database_id
       LEFT JOIN docs target_document ON target_document.workspace_id = reference.target_workspace_id
         AND target_document.deleted_at IS NULL
         AND (
           (reference.reference_kind <> 'task_source' AND target_document.external_id = reference.raw_target_doc_id)
           OR (reference.reference_kind = 'task_source' AND target_document.blocked = false
             AND target_document.id = reference.resolved_target_doc_id
             AND EXISTS (
               SELECT 1 FROM database_row_source_links source_link
               JOIN workspace_database_rows source_row ON source_row.id = source_link.row_id
                 AND source_row.database_id = database.id
               WHERE source_link.row_id = reference.row_id
                 AND source_link.source_workspace_id = database.workspace_id
                 AND source_link.source_workspace_id = reference.target_workspace_id
                 AND source_link.source_document_id = target_document.id
                 AND source_link.source_external_id = target_document.external_id
             ))
         )
      WHERE reference.workspace_id = $1 AND database.deleted_at IS NULL
        AND (reference.reference_kind <> 'task_source' OR (
          database.workspace_id = $1 AND EXISTS (
            SELECT 1 FROM workspace_database_rows current_row
            WHERE current_row.id = reference.row_id AND current_row.database_id = database.id
          )
        ))
        AND reference.target_workspace_id IS NOT NULL
      LIMIT 4097",
  )
  .bind(workspace_id)
  .bind(portable_tags)
  .bind(workspace_root_folder_id)
  .fetch_all(pool)
  .await
  .map_err(PgWorkspaceContentOperationRepository::storage)?;
  if rows.len() > MAX_GRAPH_INVENTORY_RESOURCES {
    return Err(AuthError::InvalidInput(
      WorkspaceContentErrorCode::InventoryLimit.as_str().to_string(),
    ));
  }
  rows
    .into_iter()
    .map(|row| {
      Ok(WorkspaceContentGraphReference {
        relation: row.get("relation"),
        source: make_resource(workspace_id, row.get("source_kind"), row.get("source_id"))?,
        target: make_resource(
          row.get("target_workspace_id"),
          row.get("target_kind"),
          row.get("target_id"),
        )?,
        purpose: if row.get::<bool, _>("owned") {
          WorkspaceContentReferencePurpose::OwnedDependency
        } else {
          WorkspaceContentReferencePurpose::Reference
        },
        target_exists: row.get("target_exists"),
      })
    })
    .collect()
}

async fn load_document_value_references(
  pool: &PgPool,
  doc: &myoxus_application::doc::DocService,
  resource: &WorkspaceContentGraphResource,
  retained_history: bool,
) -> AuthResult<Vec<WorkspaceContentGraphReference>> {
  let doc_id = resource
    .permission_resource_id
    .ok_or_else(|| AuthError::Storage(WorkspaceContentErrorCode::MappingPlanInvalid.as_str().to_string()))?;
  let update = doc
    .load_full_doc_consistent(resource.resource.workspace_id(), doc_id)
    .await?;
  let documents = yjs::extract_document_references_from_yjs(&update)
    .map_err(|_| AuthError::InvalidInput(WorkspaceContentErrorCode::InventoryInvalid.as_str().into()))?;
  let assets = yjs::extract_portable_asset_references(&update)
    .map_err(|_| AuthError::InvalidInput(WorkspaceContentErrorCode::InventoryInvalid.as_str().into()))?;
  let mut targets = BTreeSet::new();
  for (kind, id, scope) in documents
    .occurrences
    .into_iter()
    .map(|item| {
      (
        WorkspaceContentResourceKind::Document,
        item.raw_target_doc_id,
        item.target_workspace_id,
      )
    })
    .chain(
      assets
        .into_iter()
        .map(|item| (WorkspaceContentResourceKind::Blob, item.source_key, item.workspace_id)),
    )
  {
    let scope = match scope.as_deref().map(Uuid::parse_str).transpose() {
      Ok(scope) => scope.unwrap_or(resource.resource.workspace_id()),
      Err(_) if kind == WorkspaceContentResourceKind::Document => continue,
      Err(_) => {
        return Err(AuthError::InvalidInput(
          WorkspaceContentErrorCode::InventoryInvalid.as_str().into(),
        ));
      }
    };
    match WorkspaceContentResourceRef::new(scope, kind, id) {
      Ok(target) => {
        targets.insert(target);
      }
      Err(_) if kind == WorkspaceContentResourceKind::Document => {}
      Err(_) => {
        return Err(AuthError::InvalidInput(
          WorkspaceContentErrorCode::InventoryInvalid.as_str().into(),
        ));
      }
    }
  }
  let mut tx = pool
    .begin()
    .await
    .map_err(PgWorkspaceContentOperationRepository::storage)?;
  sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
    .execute(&mut *tx)
    .await
    .map_err(PgWorkspaceContentOperationRepository::storage)?;
  if retained_history {
    let history = crate::doc::reference_lineage::capture_in_tx(&mut tx, doc_id, &resource.resource, &[]).await?;
    targets.extend(crate::doc::reference_lineage::assets_from_lineage(&history));
  }
  if retained_history {
    let comment_keys = sqlx::query_scalar::<_, String>(
      "SELECT storage_key FROM comment_attachments WHERE workspace_id=$1 AND doc_id=$2",
    )
    .bind(resource.resource.workspace_id())
    .bind(doc_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(PgWorkspaceContentOperationRepository::storage)?;
    for key in comment_keys {
      // BlobStore persists a relative BlobKey here; it adds the workspace
      // prefix at object I/O. A slash inside that opaque key is not provenance.
      targets.insert(
        WorkspaceContentResourceRef::new(
          resource.resource.workspace_id(),
          WorkspaceContentResourceKind::Blob,
          key,
        )
        .map_err(|_| AuthError::InvalidInput(WorkspaceContentErrorCode::InventoryInvalid.as_str().into()))?,
      );
    }
  }
  tx.commit()
    .await
    .map_err(PgWorkspaceContentOperationRepository::storage)?;
  if targets.len() > MAX_GRAPH_INVENTORY_RESOURCES {
    return Err(AuthError::InvalidInput(
      WorkspaceContentErrorCode::InventoryLimit.as_str().into(),
    ));
  }
  let mut references = Vec::new();
  for target in targets {
    let (relation, query, purpose) = if target.kind() == WorkspaceContentResourceKind::Blob {
      (
        "blobs",
        "SELECT EXISTS(SELECT 1 FROM blobs WHERE workspace_id=$1 AND key=$2 AND deleted_at IS NULL)",
        WorkspaceContentReferencePurpose::OwnedDependency,
      )
    } else {
      (
        "document_graph_occurrences",
        "SELECT EXISTS(SELECT 1 FROM docs WHERE workspace_id=$1 AND external_id=$2 AND deleted_at IS NULL)",
        WorkspaceContentReferencePurpose::Reference,
      )
    };
    let exists: bool = if target.kind() == WorkspaceContentResourceKind::Document {
      PgWorkspaceContentRedirectRepository::new(pool.clone(), doc.clone())
        .canonical_reference(&target)
        .await?
        .is_some()
    } else {
      sqlx::query_scalar(query)
        .bind(target.workspace_id())
        .bind(target.resource_id())
        .fetch_one(pool)
        .await
        .map_err(PgWorkspaceContentOperationRepository::storage)?
    };
    if !exists && target.kind() == WorkspaceContentResourceKind::Blob {
      return Err(AuthError::NotFound(
        WorkspaceContentErrorCode::SourceBlobMissing.as_str().into(),
      ));
    }
    references.push(WorkspaceContentGraphReference {
      relation: relation.into(),
      source: resource.resource.clone(),
      target,
      purpose,
      target_exists: exists,
    });
  }
  Ok(references)
}

fn collect_organizer_resources(
  snapshot: &OrganizerSnapshot,
  workspace_id: Uuid,
  resources: &mut Vec<WorkspaceContentResourceRef>,
) -> AuthResult<()> {
  fn collect(
    node: &OrganizerSnapshotNode,
    workspace_id: Uuid,
    resources: &mut Vec<WorkspaceContentResourceRef>,
  ) -> AuthResult<()> {
    if node.row.is_folder() {
      resources.push(
        WorkspaceContentResourceRef::new(workspace_id, WorkspaceContentResourceKind::Folder, node.row.id.clone())
          .map_err(|_| AuthError::InvalidInput(WorkspaceContentErrorCode::MappingPlanInvalid.as_str().to_string()))?,
      );
    } else if node.row.effective_target_workspace_id(workspace_id) == workspace_id {
      let kind = match node
        .row
        .link_type()
        .map_err(|_| AuthError::InvalidInput(WorkspaceContentErrorCode::MappingPlanInvalid.as_str().to_string()))?
      {
        myoxus_application::organizer::OrganizerLinkType::Doc => WorkspaceContentResourceKind::Document,
        myoxus_application::organizer::OrganizerLinkType::Database => WorkspaceContentResourceKind::Database,
        myoxus_application::organizer::OrganizerLinkType::Collection => return Ok(()),
        myoxus_application::organizer::OrganizerLinkType::Tag => WorkspaceContentResourceKind::Tag,
        myoxus_application::organizer::OrganizerLinkType::FolderLink
        | myoxus_application::organizer::OrganizerLinkType::Workspace => return Ok(()),
      };
      if let Ok(resource) = WorkspaceContentResourceRef::new(workspace_id, kind, node.row.data.clone()) {
        resources.push(resource);
      }
    }
    for child in &node.children {
      collect(child, workspace_id, resources)?;
    }
    Ok(())
  }
  for root in &snapshot.roots {
    collect(root, workspace_id, resources)?;
  }
  Ok(())
}

async fn load_graph_resource(
  pool: &PgPool,
  resource: &WorkspaceContentResourceRef,
  organizer: Option<&OrganizerSnapshot>,
) -> AuthResult<Option<WorkspaceContentGraphResource>> {
  let mut tag_archived = false;
  let mut database_system_role = None;
  let (permission_resource_id, revision, display_name, schema_revision, relations, publicly_shared) =
    match resource.kind() {
      WorkspaceContentResourceKind::Document => {
        let row = sqlx::query(
          "SELECT id, title, public_mode, updated_at,
                  EXISTS(SELECT 1 FROM document_workbooks w WHERE w.doc_id=docs.id) AS workbook,
                  EXISTS(SELECT 1 FROM document_word_docs wd WHERE wd.doc_id=docs.id) AS word_doc,
                  GREATEST(
                    COALESCE((SELECT last_sequence FROM doc_snapshots WHERE doc_id = docs.id), 0),
                    COALESCE((SELECT max(sequence) FROM doc_updates WHERE doc_id = docs.id), 0)
                  ) AS sequence
             FROM docs
            WHERE workspace_id = $1 AND external_id = $2 AND deleted_at IS NULL",
        )
        .bind(resource.workspace_id())
        .bind(resource.resource_id())
        .fetch_optional(pool)
        .await
        .map_err(PgWorkspaceContentOperationRepository::storage)?;
        let Some(row) = row else {
          return Ok(None);
        };
        // A Yjs-only copy or move would strand the private package. Reject
        // direct and transitive selections while building the preflight graph.
        if row.get::<bool, _>("workbook") || row.get::<bool, _>("word_doc") {
          return Err(AuthError::InvalidInput(
            WorkspaceContentErrorCode::SelectedResourceUnsupported.as_str().into(),
          ));
        }
        (
          Some(row.get("id")),
          format!(
            "{}:{}",
            row.get::<chrono::DateTime<Utc>, _>("updated_at").timestamp_micros(),
            row.get::<i64, _>("sequence")
          ),
          Some(row.get("title")),
          None,
          vec!["docs", "doc_updates", "doc_snapshots", "doc_user_permissions"],
          row.get::<Option<String>, _>("public_mode").is_some(),
        )
      }
      WorkspaceContentResourceKind::Database => {
        let id = Uuid::parse_str(resource.resource_id()).map_err(|_| {
          AuthError::InvalidInput(WorkspaceContentErrorCode::DatabaseIdentityInvalid.as_str().to_string())
        })?;
        let row = sqlx::query(
          "SELECT title, updated_at,system_role FROM workspace_databases
            WHERE workspace_id = $1 AND id = $2 AND deleted_at IS NULL",
        )
        .bind(resource.workspace_id())
        .bind(id)
        .fetch_optional(pool)
        .await
        .map_err(PgWorkspaceContentOperationRepository::storage)?;
        let Some(row) = row else {
          return Ok(None);
        };
        database_system_role = match row.get::<Option<String>, _>("system_role").as_deref() {
          Some("workspace_tasks") => Some(myoxus_domain::database::DatabaseSystemRole::WorkspaceTasks),
          None => None,
          Some(_) => return Err(AuthError::Storage("unknown database system role".into())),
        };
        (
          None,
          row
            .get::<chrono::DateTime<Utc>, _>("updated_at")
            .timestamp_micros()
            .to_string(),
          Some(row.get("title")),
          Some(id.to_string()),
          vec![
            "workspace_databases",
            "workspace_database_fields",
            "workspace_database_rows",
            "workspace_database_cell_values",
            "workspace_database_views",
          ],
          false,
        )
      }
      WorkspaceContentResourceKind::Tag => {
        let id = Uuid::parse_str(resource.resource_id())
          .map_err(|_| AuthError::InvalidInput(WorkspaceContentErrorCode::SourceTagInvalid.as_str().to_string()))?;
        let row = sqlx::query(
          "SELECT name, updated_at, archived_at FROM workspace_tags
            WHERE workspace_id = $1 AND id = $2",
        )
        .bind(resource.workspace_id())
        .bind(id)
        .fetch_optional(pool)
        .await
        .map_err(PgWorkspaceContentOperationRepository::storage)?;
        let Some(row) = row else {
          return Ok(None);
        };
        tag_archived = row.get::<Option<chrono::DateTime<Utc>>, _>("archived_at").is_some();
        (
          None,
          row
            .get::<chrono::DateTime<Utc>, _>("updated_at")
            .timestamp_micros()
            .to_string(),
          Some(row.get("name")),
          None,
          vec!["workspace_tags", "workspace_tag_document_assignments"],
          false,
        )
      }
      WorkspaceContentResourceKind::Blob => {
        let row = sqlx::query(
          "SELECT key, checksum, size AS size_bytes, created_at FROM blobs
            WHERE workspace_id = $1 AND key = $2",
        )
        .bind(resource.workspace_id())
        .bind(resource.resource_id())
        .fetch_optional(pool)
        .await
        .map_err(PgWorkspaceContentOperationRepository::storage)?;
        let Some(row) = row else {
          return Ok(None);
        };
        (
          None,
          format!(
            "{}:{}:{}",
            row.get::<Option<String>, _>("checksum").unwrap_or_default(),
            row.get::<i64, _>("size_bytes"),
            row.get::<chrono::DateTime<Utc>, _>("created_at").timestamp_micros()
          ),
          None,
          None,
          vec!["blobs"],
          false,
        )
      }
      WorkspaceContentResourceKind::Folder => {
        let Some(snapshot) = organizer else {
          return Ok(None);
        };
        let Some(node) = snapshot.folder(resource.resource_id()) else {
          return Ok(None);
        };
        (
          None,
          snapshot.revision.clone(),
          Some(node.row.data.clone()),
          None,
          vec!["docs", "doc_updates"],
          false,
        )
      }
      WorkspaceContentResourceKind::Collection => {
        return Err(AuthError::InvalidInput(
          WorkspaceContentErrorCode::SelectedResourceUnsupported.as_str().into(),
        ));
      }
    };
  Ok(Some(WorkspaceContentGraphResource {
    database_system_role,
    resource: resource.clone(),
    permission_resource_id,
    revision,
    display_name,
    schema_revision,
    persistence_relations: relations.into_iter().map(str::to_string).collect(),
    publicly_shared,
    tag_archived,
  }))
}

async fn load_target_inventory(
  pool: &PgPool,
  workspace_id: Uuid,
  selected: &[WorkspaceContentResourceRef],
  organizer: Option<&OrganizerSnapshot>,
  portable_tags: bool,
) -> AuthResult<(Vec<WorkspaceContentTargetDefinition>, Vec<WorkspaceContentResourceRef>)> {
  let kinds = selected.iter().map(|resource| resource.kind()).collect::<BTreeSet<_>>();
  let mut definitions = Vec::new();
  let mut ids = Vec::new();
  if kinds.contains(&WorkspaceContentResourceKind::Document) {
    for row in sqlx::query("SELECT external_id FROM docs WHERE workspace_id = $1 AND deleted_at IS NULL LIMIT 4097")
      .bind(workspace_id)
      .fetch_all(pool)
      .await
      .map_err(PgWorkspaceContentOperationRepository::storage)?
    {
      let resource = WorkspaceContentResourceRef::new(
        workspace_id,
        WorkspaceContentResourceKind::Document,
        row.get::<String, _>("external_id"),
      )
      .map_err(|_| AuthError::Storage(WorkspaceContentErrorCode::MappingPlanInvalid.as_str().to_string()))?;
      // Document titles may legitimately be empty and are not reusable
      // workspace definitions. Only their identities participate in target
      // collision detection.
      ids.push(resource);
    }
  }
  if kinds.contains(&WorkspaceContentResourceKind::Database) {
    for row in sqlx::query(
      "SELECT id, title, updated_at FROM workspace_databases WHERE workspace_id = $1 AND deleted_at IS NULL AND system_role IS NULL LIMIT 4097",
    )
    .bind(workspace_id)
    .fetch_all(pool)
    .await
    .map_err(PgWorkspaceContentOperationRepository::storage)?
    {
      let id = row.get::<Uuid, _>("id");
      let resource =
        WorkspaceContentResourceRef::new(workspace_id, WorkspaceContentResourceKind::Database, id.to_string())
          .map_err(|_| AuthError::Storage(WorkspaceContentErrorCode::DatabaseIdentityInvalid.as_str().to_string()))?;
      ids.push(resource.clone());
      definitions.push(WorkspaceContentTargetDefinition {
        resource,
        display_name: row.get("title"),
        tag_archived: false,
        schema_revision: Some(
          row
            .get::<chrono::DateTime<Utc>, _>("updated_at")
            .timestamp_micros()
            .to_string(),
        ),
      });
    }
  }
  if kinds.contains(&WorkspaceContentResourceKind::Tag) {
    for row in
      sqlx::query("SELECT id, name, archived_at FROM workspace_tags WHERE workspace_id = $1 AND ($2 OR archived_at IS NULL) LIMIT 4097")
        .bind(workspace_id)
        .bind(portable_tags)
        .fetch_all(pool)
        .await
        .map_err(PgWorkspaceContentOperationRepository::storage)?
    {
      let resource = WorkspaceContentResourceRef::new(
        workspace_id,
        WorkspaceContentResourceKind::Tag,
        row.get::<Uuid, _>("id").to_string(),
      )
      .map_err(|_| AuthError::Storage(WorkspaceContentErrorCode::SourceTagInvalid.as_str().to_string()))?;
      ids.push(resource.clone());
      definitions.push(WorkspaceContentTargetDefinition {
        resource,
        display_name: row.get("name"),
        schema_revision: None,
        tag_archived: row.get::<Option<chrono::DateTime<Utc>>, _>("archived_at").is_some(),
      });
    }
    if portable_tags {
      for retired in sqlx::query_scalar::<_, String>(
        "SELECT external_id FROM workspace_tag_identities WHERE workspace_id = $1 AND retired_at IS NOT NULL",
      )
      .bind(workspace_id)
      .fetch_all(pool)
      .await
      .map_err(PgWorkspaceContentOperationRepository::storage)?
      {
        if let Ok(id) = Uuid::parse_str(&retired) {
          ids.push(
            WorkspaceContentResourceRef::new(workspace_id, WorkspaceContentResourceKind::Tag, id.to_string())
              .map_err(|_| AuthError::InvalidInput(WorkspaceContentErrorCode::SourceTagInvalid.as_str().into()))?,
          );
        }
      }
    }
  }
  if kinds.contains(&WorkspaceContentResourceKind::Folder) {
    let snapshot =
      organizer.ok_or_else(|| AuthError::Storage(WorkspaceContentErrorCode::OrganizerDecode.as_str().to_string()))?;
    collect_target_organizer_ids(&snapshot.roots, workspace_id, &mut ids)?;
  }
  if definitions.len() > MAX_GRAPH_INVENTORY_RESOURCES {
    return Err(AuthError::InvalidInput(
      WorkspaceContentErrorCode::InventoryLimit.as_str().to_string(),
    ));
  }
  ids.sort();
  ids.dedup();
  Ok((definitions, ids))
}

fn collect_target_organizer_ids(
  nodes: &[OrganizerSnapshotNode],
  workspace_id: Uuid,
  ids: &mut Vec<WorkspaceContentResourceRef>,
) -> AuthResult<()> {
  for node in nodes {
    if node.row.is_folder() {
      ids.push(
        WorkspaceContentResourceRef::new(workspace_id, WorkspaceContentResourceKind::Folder, node.row.id.clone())
          .map_err(|_| AuthError::Storage(WorkspaceContentErrorCode::MappingPlanInvalid.as_str().to_string()))?,
      );
    }
    collect_target_organizer_ids(&node.children, workspace_id, ids)?;
  }
  Ok(())
}
