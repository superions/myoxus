// SPDX-License-Identifier: AGPL-3.0-or-later
//! Authoritative document read/mutation authorization gate for Git Sync runs.
//!
//! Current ACL evaluation is always decoupled from frozen body capture and
//! repeated immediately before publication. All SQL liveness/existence lookups
//! live on [`SqlxGitSyncStore`] so `crates/api/src/git_sync_engine/` contains
//! zero raw SQL.

use std::collections::HashSet;
use std::sync::Arc;

use myoxus_application::git_sync::finalization::PreparedDocumentUpsert;
use myoxus_application::permission::PermissionService;
use myoxus_domain::git_sync::GitSyncProfile;
use myoxus_domain::permission::{DocAction, WorkspaceAction};
use myoxus_infrastructure::auth::SqlxAuthStore;
use myoxus_infrastructure::git_sync::SqlxGitSyncStore;
use uuid::Uuid;

use super::error::SyncError;

/// Shared document authorization boundary for Git Sync projection, overview,
/// and inbound mutation stages.
pub(super) struct DocumentAuthorizationGate<'a> {
  store: &'a SqlxGitSyncStore,
  permissions: PermissionService,
}

impl<'a> DocumentAuthorizationGate<'a> {
  /// Build an authorization gate backed by the store's pool using ordinary
  /// effective-role authority (including organization projections). The
  /// runner's separate accepted-membership admission still applies.
  pub(super) fn new(store: &'a SqlxGitSyncStore) -> Self {
    let permissions = PermissionService::new(Arc::new(SqlxAuthStore::from_pool(store.pool())));
    Self { store, permissions }
  }

  /// Borrow the underlying [`PermissionService`] for overview/projection reads.
  pub(super) fn permissions(&self) -> &PermissionService {
    &self.permissions
  }

  /// Verify that every document in `ids` is currently live (not deleted, not
  /// blocked, not workspace root) and readable by `actor`.
  pub(super) async fn authorize_projection_documents(
    &self,
    workspace_id: Uuid,
    actor: Uuid,
    ids: &HashSet<Uuid>,
  ) -> Result<(), SyncError> {
    if ids.is_empty() {
      return Ok(());
    }
    let id_vec = ids.iter().copied().collect::<Vec<_>>();
    let live = self
      .store
      .list_live_workspace_doc_ids(workspace_id, &id_vec)
      .await
      .map_err(|error| SyncError::database(error.to_string(), "document_authorization"))?;
    let readable = self
      .permissions
      .readable_doc_ids(actor, workspace_id, &id_vec)
      .await
      .map_err(|error| SyncError::permanent(error.to_string(), workspace_id, "document_authorization"))?;
    if readable != *ids || live != *ids {
      return Err(SyncError::permanent(
        "missing or inaccessible Markdown export document",
        workspace_id,
        "document_authorization",
      ));
    }
    Ok(())
  }

  /// Verify that `profile.owner_id` holds `WorkspaceAction::CreateDoc` for
  /// planned creates, `DocAction::Update` for updates (including any planned
  /// create colliding with an existing workspace row), and `DocAction::Trash`
  /// for deletes.
  pub(super) async fn authorize_document_mutations(
    &self,
    profile: &GitSyncProfile,
    upserts: &[PreparedDocumentUpsert],
    deletes: &[Uuid],
  ) -> Result<(), SyncError> {
    if upserts.is_empty() && deletes.is_empty() {
      return Ok(());
    }
    let needs_create = upserts.iter().any(|document| document.expected_create);
    let workspace_role = self
      .permissions
      .get_effective_workspace_role(profile.owner_id, profile.workspace_id)
      .await
      .map_err(|error| SyncError::permanent(error.to_string(), profile.id, "document_authorization"))?;
    if needs_create && workspace_role.is_none_or(|role| !role.can(WorkspaceAction::CreateDoc)) {
      return Err(SyncError::permanent(
        "document creation is no longer authorized",
        profile.id,
        "document_authorization",
      ));
    }
    let mut update_ids = upserts
      .iter()
      .filter(|document| !document.expected_create)
      .map(|document| document.doc_id)
      .collect::<HashSet<_>>();
    // R2: If any `expected_create` doc_id already exists in `docs`, treat it as
    // an update so `DocAction::Update` is required rather than only `CreateDoc`.
    let create_ids = upserts
      .iter()
      .filter(|document| document.expected_create)
      .map(|document| document.doc_id)
      .collect::<Vec<_>>();
    if !create_ids.is_empty() {
      let existing_create_ids = self
        .store
        .list_existing_workspace_doc_ids(profile.workspace_id, &create_ids)
        .await
        .map_err(|error| SyncError::permanent(error.to_string(), profile.id, "document_authorization"))?;
      update_ids.extend(existing_create_ids);
    }
    let ids = update_ids
      .iter()
      .copied()
      .chain(deletes.iter().copied())
      .collect::<Vec<_>>();
    let roles = self
      .permissions
      .effective_doc_roles(profile.owner_id, profile.workspace_id, &ids)
      .await
      .map_err(|error| SyncError::permanent(error.to_string(), profile.id, "document_authorization"))?;
    if update_ids
      .iter()
      .any(|id| roles.get(id).is_none_or(|role| !role.can(DocAction::Update)))
      || deletes
        .iter()
        .any(|id| roles.get(id).is_none_or(|role| !role.can(DocAction::Trash)))
    {
      return Err(SyncError::permanent(
        "document mutation is no longer authorized",
        profile.id,
        "document_authorization",
      ));
    }
    Ok(())
  }
}
