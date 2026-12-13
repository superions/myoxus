// SPDX-License-Identifier: AGPL-3.0-or-later
//! Authoritative lifecycle and reconciliation services for `doc_kind = 'overview'`
//! workspace and folder overview documents.
//!
//! Overview documents are owned exclusively 1:1 by a scope in
//! `workspace_overview_documents` (`folder_id IS NULL` for workspace root,
//! `folder_id IS NOT NULL` for a live Organizer folder). Mutations follow the
//! canonical lock order (`workspaces FOR NO KEY UPDATE` -> `organizer` -> `root`
//! -> leaf) and enforce aligned scope permissions (`WorkspaceAction::SettingsUpdate`
//! for workspace root; `WorkspaceAction::OrganizeUpdate` for folder overviews
//! and cascading folder deletion).

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use myoxus_domain::entities::DocKind;
use myoxus_domain::permission::{DocAction, WorkspaceAction};
use myoxus_domain::workspace_content_operation::{WorkspaceContentResourceKind, WorkspaceContentResourceRef};
use myoxus_domain::workspace_overview::WorkspaceOverviewBinding;
use tracing::instrument;
use uuid::Uuid;

use crate::auth::{AuthError, AuthResult};
use crate::doc::DocService;
use crate::organizer::{OrganizerError, OrganizerService, resolve_organizer_folder_id};
use crate::permission::{AccessController, PermissionService, WorkspaceResource};
use crate::public::PublicRepository;

use super::OverviewDocument;

/// Committed overview create or publication mutation result.
#[derive(Debug, Clone)]
pub struct OverviewMutationResult {
  pub binding: WorkspaceOverviewBinding,
  pub title: String,
  pub updated_at: DateTime<Utc>,
  pub public_mode: Option<String>,
  pub overview_revision: i64,
}

impl OverviewMutationResult {
  pub fn into_overview_document(self, can_edit: bool) -> AuthResult<(OverviewDocument, i64)> {
    let reference = WorkspaceContentResourceRef::new(
      self.binding.workspace_id,
      WorkspaceContentResourceKind::Document,
      &self.binding.doc_external_id,
    )
    .map_err(|_| AuthError::Storage("overview document has an invalid external identity".into()))?;
    Ok((
      OverviewDocument {
        reference,
        doc_id: self.binding.doc_id,
        title: self.title,
        updated_at: self.updated_at,
        public_mode: self.public_mode,
        is_page: true,
        can_edit,
        register: None,
      },
      self.overview_revision,
    ))
  }
}

/// Committed immediate hard-delete result for an overview document.
#[derive(Debug, Clone)]
pub struct OverviewDeleteResult {
  pub deleted_doc_id: Uuid,
  pub deleted_doc_external_id: String,
  pub overview_revision: i64,
}

/// Committed cascading folder-delete result returned by
/// [`OrganizerService::delete_folder_with_cascade`].
#[derive(Debug, Clone)]
pub struct FolderDeleteCascadeResult {
  /// All Organizer row IDs tombstoned in the single Yjs transaction (folders + links).
  pub deleted_ids: Vec<String>,
  /// Live `type = 'folder'` IDs tombstoned in the deleted subtree.
  pub deleted_folder_ids: Vec<String>,
  /// Bound `doc_kind = 'overview'` document IDs soft-deleted (`folder_deleted_at` + `docs.deleted_at`).
  pub soft_deleted_overview_doc_ids: Vec<Uuid>,
  /// Updated workspace `overview_revision`.
  pub overview_revision: i64,
}

/// Summary of one idempotent workspace overview reconciliation pass.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OverviewReconcileReport {
  pub soft_deleted_count: usize,
  pub restored_count: usize,
  pub cleaned_folder_settings_count: usize,
  pub organizer_projected: bool,
  pub root_projected: bool,
}

/// Summary of one expired soft-deleted overview purge pass.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OverviewPurgeReport {
  pub purged_count: usize,
  pub workspaces_touched: usize,
}

/// Persistence port for `workspace_overview_documents` and atomic overview/folder
/// lifecycle transactions.
#[async_trait]
pub trait WorkspaceOverviewStore: Send + Sync {
  async fn list_live_overviews(&self, workspace_id: Uuid) -> AuthResult<Vec<WorkspaceOverviewBinding>>;

  async fn get_live_overview(
    &self,
    workspace_id: Uuid,
    folder_id: Option<&str>,
  ) -> AuthResult<Option<WorkspaceOverviewBinding>>;

  async fn create_overview_document_atomic(
    &self,
    workspace_id: Uuid,
    folder_id: Option<&str>,
    actor_id: Uuid,
    initial_title: &str,
    initial_leaf_update: Vec<u8>,
  ) -> AuthResult<OverviewMutationResult>;

  async fn delete_overview_document_atomic(
    &self,
    workspace_id: Uuid,
    folder_id: Option<&str>,
    actor_id: Uuid,
  ) -> AuthResult<OverviewDeleteResult>;

  async fn set_overview_publication_atomic(
    &self,
    workspace_id: Uuid,
    folder_id: Option<&str>,
    actor_id: Uuid,
    published: bool,
  ) -> AuthResult<OverviewMutationResult>;

  async fn delete_folder_with_cascade_atomic(
    &self,
    workspace_id: Uuid,
    folder_id: &str,
    actor_id: Uuid,
  ) -> Result<FolderDeleteCascadeResult, OrganizerError>;

  async fn reconcile_workspace_overviews(&self, workspace_id: Uuid) -> AuthResult<OverviewReconcileReport>;

  async fn purge_expired_deleted_overviews(
    &self,
    retention_days: i64,
    batch_limit: i64,
  ) -> AuthResult<OverviewPurgeReport>;
}

/// Authorized application owner for creating, deleting, publishing, and reading
/// exclusive `doc_kind = 'overview'` documents and cascading folder deletion.
#[derive(Clone)]
pub struct WorkspaceOverviewLifecycleService {
  permission: Arc<PermissionService>,
  documents: DocService,
  store: Arc<dyn WorkspaceOverviewStore>,
  public_repository: Option<Arc<dyn PublicRepository>>,
  public_delivery_enabled: bool,
}

impl WorkspaceOverviewLifecycleService {
  pub fn new(
    permission: Arc<PermissionService>,
    documents: DocService,
    store: Arc<dyn WorkspaceOverviewStore>,
    public_repository: Option<Arc<dyn PublicRepository>>,
    public_delivery_enabled: bool,
  ) -> Self {
    Self {
      permission,
      documents,
      store,
      public_repository,
      public_delivery_enabled,
    }
  }

  /// Resolve Extract's structural root placeholder to the canonical workspace
  /// root scope (`None`) so root permissions and uniqueness always apply.
  async fn canonicalize_scope(
    &self,
    workspace_id: Uuid,
    folder_id: Option<&str>,
    require_folder_exists: bool,
  ) -> AuthResult<(Option<String>, Option<String>)> {
    let Some(raw_id) = folder_id else {
      return Ok((None, None));
    };
    let trimmed = raw_id.trim();
    if trimmed.is_empty() {
      return Err(AuthError::InvalidInput("folderId must not be empty".into()));
    }
    let tolerant = OrganizerService::new(self.documents.clone())
      .snapshot_tolerant(workspace_id)
      .await
      .map_err(|error| AuthError::Storage(format!("workspace Organizer could not be loaded: {error}")))?;
    match resolve_organizer_folder_id(&tolerant.snapshot, trimmed) {
      Some(folder) if folder.path.is_empty() => Ok((None, None)),
      Some(folder) => {
        let name = folder.path.last().cloned();
        Ok((Some(folder.folder_id), name))
      }
      None if !require_folder_exists => Ok((Some(trimmed.to_string()), None)),
      None => Err(AuthError::NotFound("overview folder".into())),
    }
  }

  async fn assert_scope_write_permission(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    folder_id: Option<&str>,
  ) -> AuthResult<()> {
    let required = if folder_id.is_some() {
      WorkspaceAction::OrganizeUpdate
    } else {
      WorkspaceAction::SettingsUpdate
    };
    self
      .permission
      .assert(
        &WorkspaceResource {
          user_id: actor_id,
          workspace_id,
        },
        required,
      )
      .await
  }

  /// Read the live overview document metadata for the workspace root or a folder.
  #[instrument(skip_all, fields(%actor_id, %workspace_id, folder_id = ?folder_id))]
  pub async fn get_overview(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    folder_id: Option<&str>,
  ) -> AuthResult<Option<OverviewDocument>> {
    let access = self.permission.resolve_workspace_access(actor_id, workspace_id).await?;
    if !access.can(WorkspaceAction::Read) {
      return Err(AuthError::ActionForbidden);
    }
    let (canonical_folder_id, _) = self.canonicalize_scope(workspace_id, folder_id, true).await?;
    let Some(binding) = self
      .store
      .get_live_overview(workspace_id, canonical_folder_id.as_deref())
      .await?
    else {
      return Ok(None);
    };
    let Some(doc) = self.documents.get_metadata(binding.doc_id).await?.filter(|doc| {
      doc.workspace_id == Some(workspace_id)
        && doc.doc_kind == DocKind::Overview
        && !doc.blocked
        && doc.deleted_at.is_none()
    }) else {
      return Ok(None);
    };
    let doc_role = self.permission.doc_role_with_access(actor_id, doc.id, access).await?;
    if !doc_role.can(DocAction::Read) {
      return Ok(None);
    }
    let scope_can_write = if canonical_folder_id.is_some() {
      access.can(WorkspaceAction::OrganizeUpdate)
    } else {
      access.can(WorkspaceAction::SettingsUpdate)
    };
    let reference =
      WorkspaceContentResourceRef::new(workspace_id, WorkspaceContentResourceKind::Document, &doc.external_id)
        .map_err(|_| AuthError::Storage("overview document has an invalid external identity".into()))?;
    Ok(Some(OverviewDocument {
      reference,
      doc_id: doc.id,
      title: doc.title,
      updated_at: doc.updated_at,
      public_mode: doc.public_mode,
      is_page: true,
      can_edit: scope_can_write && doc_role.can(DocAction::Update),
      register: None,
    }))
  }

  /// Create an exclusive `doc_kind = 'overview'` document for the workspace root
  /// (`folder_id = None`) or a live Organizer folder (`folder_id = Some(id)`).
  #[instrument(skip_all, fields(%actor_id, %workspace_id, folder_id = ?folder_id))]
  pub async fn create_overview_document(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    folder_id: Option<&str>,
  ) -> AuthResult<(OverviewDocument, i64)> {
    let (canonical_folder_id, folder_name) = self.canonicalize_scope(workspace_id, folder_id, true).await?;
    self
      .assert_scope_write_permission(actor_id, workspace_id, canonical_folder_id.as_deref())
      .await?;

    let initial_title = folder_name
      .as_deref()
      .map(str::trim)
      .filter(|name| !name.is_empty())
      .unwrap_or("Overview")
      .to_string();
    let initial_leaf_update = crate::markdown::empty_page_to_yjs(&initial_title);

    let created = self
      .store
      .create_overview_document_atomic(
        workspace_id,
        canonical_folder_id.as_deref(),
        actor_id,
        &initial_title,
        initial_leaf_update,
      )
      .await?;
    created.into_overview_document(true)
  }

  /// Remove the scope binding and immediately hard-delete the bound
  /// `doc_kind = 'overview'` document and its `meta.pages` entry.
  #[instrument(skip_all, fields(%actor_id, %workspace_id, folder_id = ?folder_id))]
  pub async fn delete_overview_document(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    folder_id: Option<&str>,
  ) -> AuthResult<OverviewDeleteResult> {
    let (canonical_folder_id, _) = self.canonicalize_scope(workspace_id, folder_id, false).await?;
    self
      .assert_scope_write_permission(actor_id, workspace_id, canonical_folder_id.as_deref())
      .await?;

    self
      .store
      .delete_overview_document_atomic(workspace_id, canonical_folder_id.as_deref(), actor_id)
      .await
  }

  /// Toggle overview-only publication for a live workspace or folder overview.
  ///
  /// Published overviews render exclusively inside `/public/{ws}` and
  /// `/public/{ws}?folder={folder_id}`; direct `/public/{ws}/{overview_id}`
  /// routes always return `404`.
  #[instrument(skip_all, fields(%actor_id, %workspace_id, folder_id = ?folder_id, published))]
  pub async fn set_overview_publication(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    folder_id: Option<&str>,
    published: bool,
  ) -> AuthResult<(OverviewDocument, i64)> {
    let (canonical_folder_id, _) = self.canonicalize_scope(workspace_id, folder_id, true).await?;
    self
      .assert_scope_write_permission(actor_id, workspace_id, canonical_folder_id.as_deref())
      .await?;

    if published {
      if !self.public_delivery_enabled {
        return Err(AuthError::InvalidInput(
          "public publishing is unavailable for this server".into(),
        ));
      }
      let public_repo = self
        .public_repository
        .as_ref()
        .ok_or_else(|| AuthError::Storage("public publishing repository is unavailable".into()))?;
      if public_repo
        .decide_workspace(workspace_id)
        .await
        .map_err(|error| AuthError::Storage(error.to_string()))?
        .allowed()
        .is_none()
      {
        return Err(AuthError::InvalidInput(
          "workspace must be public with sharing enabled before publishing an overview".into(),
        ));
      }
    }

    let updated = self
      .store
      .set_overview_publication_atomic(workspace_id, canonical_folder_id.as_deref(), actor_id, published)
      .await?;
    updated.into_overview_document(true)
  }

  /// Delete an Organizer folder subtree and atomically cascade soft-deletion of
  /// bound subtree overviews and orphaned `overview_settings.folders.<id>` entries.
  #[instrument(skip_all, fields(%actor_id, %workspace_id, %folder_id))]
  pub async fn delete_folder(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    folder_id: &str,
  ) -> AuthResult<FolderDeleteCascadeResult> {
    self
      .permission
      .assert(
        &WorkspaceResource {
          user_id: actor_id,
          workspace_id,
        },
        WorkspaceAction::OrganizeUpdate,
      )
      .await?;

    OrganizerService::new(self.documents.clone())
      .delete_folder_with_cascade(workspace_id, folder_id, actor_id, self.store.as_ref())
      .await
      .map_err(|error| match error {
        OrganizerError::FolderNotFound(id) => AuthError::NotFound(format!("organizer folder `{id}`")),
        OrganizerError::InvalidTarget => AuthError::InvalidInput(error.to_string()),
        OrganizerError::StaleRevision { .. } => AuthError::InvalidInput(error.to_string()),
        other => AuthError::Storage(other.to_string()),
      })
  }
}

/// Idempotent background reconciler for offline/CRDT folder deletions,
/// CRDT/Undo folder resurrections, and retention-expired overview purges.
#[derive(Clone)]
pub struct OverviewReconcilerService {
  store: Arc<dyn WorkspaceOverviewStore>,
}

impl OverviewReconcilerService {
  pub fn new(store: Arc<dyn WorkspaceOverviewStore>) -> Self {
    Self { store }
  }

  #[instrument(skip_all, fields(%workspace_id))]
  pub async fn reconcile_workspace(&self, workspace_id: Uuid) -> AuthResult<OverviewReconcileReport> {
    self.store.reconcile_workspace_overviews(workspace_id).await
  }

  #[instrument(skip_all, fields(retention_days, batch_limit))]
  pub async fn purge_expired_deleted_overviews(
    &self,
    retention_days: i64,
    batch_limit: i64,
  ) -> AuthResult<OverviewPurgeReport> {
    let clamped_days = retention_days.max(1);
    let clamped_limit = batch_limit.clamp(1, 1000);
    self
      .store
      .purge_expired_deleted_overviews(clamped_days, clamped_limit)
      .await
  }
}
