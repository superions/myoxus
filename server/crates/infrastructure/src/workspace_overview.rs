// SPDX-License-Identifier: AGPL-3.0-or-later
//! SQLx persistence, shared CRDT projection helpers, cascading folder deletion,
//! and idempotent overview reconciliation for `workspace_overview_documents`.
//!
//! ## Canonical Lock Ordering
//!
//! All mutating overview and cascading folder-delete transactions follow one
//! deterministic lock order to avoid deadlocks with concurrent WebSocket sync,
//! page lifecycle writes, and XWS Move/Extract operations:
//!
//! 1. `workspaces` row locked `FOR NO KEY UPDATE` (never blocks PostgreSQL
//!    `FOR KEY SHARE` foreign-key checks from concurrent `INSERT INTO docs`).
//! 2. Document-level advisory lock set (`organizer`, `root`, `leaf` IDs)
//!    acquired via [`SqlxDocStore::lock_page_lifecycle_document_set`] (sorted
//!    `BTreeSet<Uuid>` matching `push_update` and `hard_delete_doc_scoped`).
//! 3. Relational `docs` / `workspace_overview_documents` row locks in
//!    `organizer` -> `root` -> sorted `leaf` order.
//!
//! ## Single Shared Projection Helper
//!
//! Read-only `rootOverviewDocId` (on `rootYDoc.meta`) and `overviewDocId` (on
//! live `type = 'folder'` rows in `db$<ws>$folders`) are projected exclusively
//! through [`reconcile_root_overview_projection_in_tx`] and
//! [`reconcile_organizer_overview_projection_in_tx`], driven solely from
//! `workspace_overview_documents`.

use std::collections::{BTreeMap, HashMap, HashSet};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use myoxus_application::auth::{AuthError, AuthResult};
use myoxus_application::doc::PageLifecycleDelta;
use myoxus_application::organizer::{
  OrganizerError, compute_folder_subtree_delete_update, list_live_folder_ids, reconcile_organizer_overview_projections,
};
use myoxus_application::workspace_overview::{
  FolderDeleteCascadeResult, OverviewDeleteResult, OverviewMutationResult, OverviewPurgeReport,
  OverviewReconcileReport, WorkspaceOverviewStore,
};
use myoxus_domain::entities::DocKind;
use myoxus_domain::workspace_overview::{WorkspaceOverviewBinding, WorkspaceOverviewSettings};
use sqlx::{PgPool, Postgres, Row, Transaction};
use tracing::{debug, instrument, warn};
use uuid::Uuid;

use crate::doc::SqlxDocStore;

#[derive(Clone)]
pub struct SqlxWorkspaceOverviewStore {
  pool: PgPool,
}

impl SqlxWorkspaceOverviewStore {
  pub fn new(pool: PgPool) -> Self {
    Self { pool }
  }

  fn map_db_err(err: sqlx::Error) -> AuthError {
    if let sqlx::Error::Database(db_err) = &err
      && db_err.code().as_deref() == Some("23505")
    {
      return AuthError::InvalidInput("overview document already exists for this scope".into());
    }
    AuthError::Storage(format!("workspace overview database error: {err}"))
  }

  fn map_binding_row(row: sqlx::postgres::PgRow) -> WorkspaceOverviewBinding {
    WorkspaceOverviewBinding {
      workspace_id: row.get("workspace_id"),
      folder_id: row.get("folder_id"),
      doc_id: row.get("doc_id"),
      doc_external_id: row.get("external_id"),
      folder_deleted_at: row.get("folder_deleted_at"),
      created_at: row.get("created_at"),
      updated_at: row.get("updated_at"),
    }
  }
}

/// Look up the authoritative live workspace-root overview external ID from
/// `workspace_overview_documents` (`folder_id IS NULL AND folder_deleted_at IS NULL`).
pub(crate) async fn query_live_root_overview_external_id_in_tx(
  tx: &mut Transaction<'_, Postgres>,
  workspace_id: Uuid,
) -> AuthResult<Option<String>> {
  sqlx::query_scalar(
    "SELECT d.external_id
     FROM workspace_overview_documents wod
     JOIN docs d ON d.id = wod.doc_id AND d.workspace_id = wod.workspace_id
     WHERE wod.workspace_id = $1
       AND wod.folder_id IS NULL
       AND wod.folder_deleted_at IS NULL
       AND d.doc_kind = 'overview'
       AND d.deleted_at IS NULL
     LIMIT 1",
  )
  .bind(workspace_id)
  .fetch_optional(&mut **tx)
  .await
  .map_err(SqlxWorkspaceOverviewStore::map_db_err)
}

/// Shared read-only projection helper for `rootYDoc.meta.rootOverviewDocId`,
/// driven solely from `workspace_overview_documents`.
///
/// Caller must hold the workspace root document advisory lock inside `tx`.
/// Returns `Ok(None)` when the workspace root is already converged.
pub(crate) async fn reconcile_root_overview_projection_in_tx(
  tx: &mut Transaction<'_, Postgres>,
  workspace_id: Uuid,
  preloaded_root_state: Option<Vec<u8>>,
) -> AuthResult<Option<PageLifecycleDelta>> {
  let root_state = match preloaded_root_state {
    Some(state) => state,
    None => SqlxDocStore::load_full_doc_in_tx(tx, workspace_id, workspace_id).await?,
  };
  if root_state.is_empty() {
    return Ok(None);
  }
  let expected = query_live_root_overview_external_id_in_tx(tx, workspace_id).await?;
  let delta = yjs::reconcile_root_overview_doc_id(&root_state, expected.as_deref())
    .map_err(|error| AuthError::Storage(format!("root overview projection failed: {error}")))?;
  if delta.is_empty() {
    return Ok(None);
  }
  let persisted = SqlxDocStore::append_lifecycle_delta(tx, workspace_id, workspace_id, delta).await?;
  Ok(Some(persisted))
}

/// Shared read-only projection helper for Organizer `db$<ws>$folders`
/// `overviewDocId` properties (and local `doc_kind = 'overview'` link stripping),
/// driven solely from `workspace_overview_documents`.
///
/// Caller must hold the Organizer document advisory lock inside `tx`.
/// Returns `Ok(None)` when the Organizer document is already converged.
pub(crate) async fn reconcile_organizer_overview_projection_in_tx(
  tx: &mut Transaction<'_, Postgres>,
  workspace_id: Uuid,
  organizer_doc_id: Uuid,
  preloaded_organizer_state: Option<Vec<u8>>,
) -> AuthResult<Option<PageLifecycleDelta>> {
  let organizer_state = match preloaded_organizer_state {
    Some(state) => state,
    None => SqlxDocStore::load_full_doc_in_tx(tx, workspace_id, organizer_doc_id).await?,
  };
  if organizer_state.is_empty() {
    return Ok(None);
  }

  let live_bindings = sqlx::query(
    "SELECT wod.folder_id, d.id, d.external_id
     FROM workspace_overview_documents wod
     JOIN docs d ON d.id = wod.doc_id AND d.workspace_id = wod.workspace_id
     WHERE wod.workspace_id = $1
       AND wod.folder_deleted_at IS NULL
       AND d.doc_kind = 'overview'
       AND d.deleted_at IS NULL",
  )
  .bind(workspace_id)
  .fetch_all(&mut **tx)
  .await
  .map_err(SqlxWorkspaceOverviewStore::map_db_err)?;

  let mut folder_overviews: HashMap<String, String> = HashMap::new();
  let mut overview_doc_keys: HashSet<String> = HashSet::new();
  for row in live_bindings {
    let folder_id: Option<String> = row.get("folder_id");
    let doc_id: Uuid = row.get("id");
    let external_id: String = row.get("external_id");
    overview_doc_keys.insert(doc_id.to_string());
    overview_doc_keys.insert(external_id.clone());
    if let Some(folder_id) = folder_id {
      folder_overviews.insert(folder_id, external_id);
    }
  }

  // Also strip any stray local Organizer `type = 'doc'` links pointing at
  // soft-deleted or unbound `doc_kind = 'overview'` docs in this workspace.
  let all_overview_keys = sqlx::query(
    "SELECT id, external_id
     FROM docs
     WHERE workspace_id = $1
       AND doc_kind = 'overview'",
  )
  .bind(workspace_id)
  .fetch_all(&mut **tx)
  .await
  .map_err(SqlxWorkspaceOverviewStore::map_db_err)?;
  for row in all_overview_keys {
    let doc_id: Uuid = row.get("id");
    let external_id: String = row.get("external_id");
    overview_doc_keys.insert(doc_id.to_string());
    overview_doc_keys.insert(external_id);
  }

  let reconciled =
    reconcile_organizer_overview_projections(&organizer_state, workspace_id, &overview_doc_keys, &folder_overviews)
      .map_err(|error| AuthError::Storage(format!("organizer overview projection failed: {error}")))?;
  if reconciled.update.is_empty() {
    return Ok(None);
  }
  let persisted = SqlxDocStore::append_lifecycle_delta(tx, workspace_id, organizer_doc_id, reconciled.update).await?;
  Ok(Some(persisted))
}

async fn find_organizer_doc_id_in_tx(
  tx: &mut Transaction<'_, Postgres>,
  workspace_id: Uuid,
) -> AuthResult<Option<Uuid>> {
  sqlx::query_scalar(
    "SELECT id
     FROM docs
     WHERE workspace_id = $1
       AND external_id = $2
       AND deleted_at IS NULL",
  )
  .bind(workspace_id)
  .bind(format!("db${workspace_id}$folders"))
  .fetch_optional(&mut **tx)
  .await
  .map_err(SqlxWorkspaceOverviewStore::map_db_err)
}

async fn lock_active_workspace_in_tx(
  tx: &mut Transaction<'_, Postgres>,
  workspace_id: Uuid,
) -> AuthResult<(WorkspaceOverviewSettings, i64)> {
  let row = sqlx::query(
    "SELECT overview_settings, overview_revision
     FROM workspaces
     WHERE id = $1
       AND lifecycle_state = 'active'
       AND deleted_at IS NULL
     FOR NO KEY UPDATE",
  )
  .bind(workspace_id)
  .fetch_optional(&mut **tx)
  .await
  .map_err(SqlxWorkspaceOverviewStore::map_db_err)?
  .ok_or_else(|| AuthError::NotFound("workspace".into()))?;
  let raw_settings: serde_json::Value = row.get("overview_settings");
  let settings: WorkspaceOverviewSettings = serde_json::from_value(raw_settings)
    .map_err(|error| AuthError::Storage(format!("invalid workspace overview_settings JSON: {error}")))?;
  let revision: i64 = row.get("overview_revision");
  Ok((settings, revision))
}

#[async_trait]
impl WorkspaceOverviewStore for SqlxWorkspaceOverviewStore {
  async fn list_live_overviews(&self, workspace_id: Uuid) -> AuthResult<Vec<WorkspaceOverviewBinding>> {
    let rows = sqlx::query(
      "SELECT wod.workspace_id, wod.folder_id, wod.doc_id, d.external_id,
              wod.folder_deleted_at, wod.created_at, wod.updated_at
       FROM workspace_overview_documents wod
       JOIN docs d ON d.id = wod.doc_id AND d.workspace_id = wod.workspace_id
       WHERE wod.workspace_id = $1
         AND wod.folder_deleted_at IS NULL
         AND d.doc_kind = 'overview'
         AND d.deleted_at IS NULL
       ORDER BY wod.folder_id NULLS FIRST, wod.doc_id ASC",
    )
    .bind(workspace_id)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(rows.into_iter().map(Self::map_binding_row).collect())
  }

  async fn get_live_overview(
    &self,
    workspace_id: Uuid,
    folder_id: Option<&str>,
  ) -> AuthResult<Option<WorkspaceOverviewBinding>> {
    let row = sqlx::query(
      "SELECT wod.workspace_id, wod.folder_id, wod.doc_id, d.external_id,
              wod.folder_deleted_at, wod.created_at, wod.updated_at
       FROM workspace_overview_documents wod
       JOIN docs d ON d.id = wod.doc_id AND d.workspace_id = wod.workspace_id
       WHERE wod.workspace_id = $1
         AND wod.folder_id IS NOT DISTINCT FROM $2
         AND wod.folder_deleted_at IS NULL
         AND d.doc_kind = 'overview'
         AND d.deleted_at IS NULL
       LIMIT 1",
    )
    .bind(workspace_id)
    .bind(folder_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(row.map(Self::map_binding_row))
  }

  #[instrument(skip_all, fields(%workspace_id, folder_id = ?folder_id, %actor_id))]
  async fn create_overview_document_atomic(
    &self,
    workspace_id: Uuid,
    folder_id: Option<&str>,
    actor_id: Uuid,
    initial_title: &str,
    initial_leaf_update: Vec<u8>,
  ) -> AuthResult<OverviewMutationResult> {
    let new_doc_id = Uuid::new_v4();
    let committed_at = Utc::now();

    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;

    // Canonical lock order step 1: workspaces FOR NO KEY UPDATE.
    let (_settings, current_revision) = lock_active_workspace_in_tx(&mut tx, workspace_id).await?;
    let organizer_id = find_organizer_doc_id_in_tx(&mut tx, workspace_id).await?;

    // Canonical lock order step 2: document advisory lock set.
    let mut lock_set = vec![workspace_id, new_doc_id];
    if let Some(org_id) = organizer_id {
      lock_set.push(org_id);
    }
    SqlxDocStore::lock_page_lifecycle_document_set(&mut tx, workspace_id, &lock_set).await?;

    // Verify target folder still exists in locked Organizer if folder-scoped.
    if let Some(target_folder_id) = folder_id {
      let org_id = organizer_id.ok_or_else(|| AuthError::NotFound("overview folder".into()))?;
      let organizer_bytes = SqlxDocStore::load_full_doc_in_tx(&mut tx, workspace_id, org_id).await?;
      let live_folders = list_live_folder_ids(&organizer_bytes)
        .map_err(|error| AuthError::Storage(format!("organizer decode failed: {error}")))?;
      if !live_folders.contains(target_folder_id) {
        return Err(AuthError::NotFound("overview folder".into()));
      }
    }

    // Reject duplicate live overview for this scope before creating the page.
    let already_exists: bool = sqlx::query_scalar(
      "SELECT EXISTS(
         SELECT 1
         FROM workspace_overview_documents
         WHERE workspace_id = $1
           AND folder_id IS NOT DISTINCT FROM $2
           AND folder_deleted_at IS NULL
       )",
    )
    .bind(workspace_id)
    .bind(folder_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    if already_exists {
      return Err(AuthError::InvalidInput(
        "overview document already exists for this scope".into(),
      ));
    }

    let root_exists: bool = sqlx::query_scalar(
      "SELECT EXISTS(
         SELECT 1 FROM docs
         WHERE id = $1 AND workspace_id = $1 AND is_workspace_root AND deleted_at IS NULL
       )",
    )
    .bind(workspace_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    if !root_exists {
      return Err(AuthError::NotFound("workspace root document".into()));
    }
    let root_state = SqlxDocStore::load_full_doc_in_tx(&mut tx, workspace_id, workspace_id).await?;

    // Create the `doc_kind = 'overview'` page via the exact PageLifecycle path:
    // registered in `meta.pages` with `systemDocKind: "overview"`, never placed in Organizer.
    let doc_row = sqlx::query(
      "INSERT INTO docs (
         id, external_id, workspace_id, title, is_workspace_root, doc_kind,
         created_by, updated_by, language_id, created_at, updated_at
       )
       VALUES ($1, $1::text, $2, $3, false, 'overview', $4, $4, NULL, $5, $5)
       RETURNING id, external_id, title, updated_at, public_mode",
    )
    .bind(new_doc_id)
    .bind(workspace_id)
    .bind(initial_title)
    .bind(actor_id)
    .bind(committed_at)
    .fetch_one(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    let external_id: String = doc_row.get("external_id");
    let title: String = doc_row.get("title");
    let updated_at: DateTime<Utc> = doc_row.get("updated_at");
    let public_mode: Option<String> = doc_row.get("public_mode");

    let leaf_delta =
      SqlxDocStore::append_initial_lifecycle_delta(&mut tx, workspace_id, new_doc_id, initial_leaf_update).await?;
    let root_reg_delta = SqlxDocStore::register_created_page_in_tx(
      &mut tx,
      workspace_id,
      new_doc_id,
      &external_id,
      &title,
      DocKind::Overview,
      committed_at,
      &root_state,
    )
    .await?;

    let binding_row = sqlx::query(
      "INSERT INTO workspace_overview_documents (workspace_id, folder_id, doc_id, doc_kind, created_at, updated_at)
       VALUES ($1, $2, $3, 'overview', $4, $4)
       RETURNING workspace_id, folder_id, doc_id, folder_deleted_at, created_at, updated_at",
    )
    .bind(workspace_id)
    .bind(folder_id)
    .bind(new_doc_id)
    .bind(committed_at)
    .fetch_one(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;

    let mut broadcast_updates = vec![leaf_delta, root_reg_delta];
    if folder_id.is_none() {
      if let Some(root_overview_delta) = reconcile_root_overview_projection_in_tx(&mut tx, workspace_id, None).await? {
        broadcast_updates.push(root_overview_delta);
      }
    } else if let Some(org_id) = organizer_id
      && let Some(org_delta) =
        reconcile_organizer_overview_projection_in_tx(&mut tx, workspace_id, org_id, None).await?
    {
      broadcast_updates.push(org_delta);
    }

    let next_revision = current_revision
      .checked_add(1)
      .ok_or_else(|| AuthError::InvalidInput("overview revision exhausted".into()))?;
    sqlx::query(
      "UPDATE workspaces
       SET overview_revision = $2, updated_at = $3
       WHERE id = $1 AND overview_revision = $4",
    )
    .bind(workspace_id)
    .bind(next_revision)
    .bind(committed_at)
    .bind(current_revision)
    .execute(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;

    SqlxDocStore::append_workspace_doc_broadcast_outbox(
      &mut tx,
      new_doc_id,
      workspace_id,
      Some(actor_id),
      "overview_document_create",
      &broadcast_updates,
    )
    .await?;

    tx.commit().await.map_err(Self::map_db_err)?;
    debug!(%workspace_id, doc_id = %new_doc_id, folder_id = ?folder_id, next_revision, "created exclusive overview document");

    Ok(OverviewMutationResult {
      binding: WorkspaceOverviewBinding {
        workspace_id: binding_row.get("workspace_id"),
        folder_id: binding_row.get("folder_id"),
        doc_id: binding_row.get("doc_id"),
        doc_external_id: external_id,
        folder_deleted_at: binding_row.get("folder_deleted_at"),
        created_at: binding_row.get("created_at"),
        updated_at: binding_row.get("updated_at"),
      },
      title,
      updated_at,
      public_mode,
      overview_revision: next_revision,
    })
  }

  #[instrument(skip_all, fields(%workspace_id, folder_id = ?folder_id, %actor_id))]
  async fn delete_overview_document_atomic(
    &self,
    workspace_id: Uuid,
    folder_id: Option<&str>,
    actor_id: Uuid,
  ) -> AuthResult<OverviewDeleteResult> {
    let committed_at = Utc::now();
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;

    // Canonical lock order step 1: workspaces FOR NO KEY UPDATE.
    let (_settings, current_revision) = lock_active_workspace_in_tx(&mut tx, workspace_id).await?;
    let organizer_id = find_organizer_doc_id_in_tx(&mut tx, workspace_id).await?;

    let target = sqlx::query(
      "SELECT wod.doc_id, d.external_id
       FROM workspace_overview_documents wod
       JOIN docs d ON d.id = wod.doc_id AND d.workspace_id = wod.workspace_id
       WHERE wod.workspace_id = $1
         AND wod.folder_id IS NOT DISTINCT FROM $2
         AND wod.folder_deleted_at IS NULL
       LIMIT 1",
    )
    .bind(workspace_id)
    .bind(folder_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_db_err)?
    .ok_or_else(|| AuthError::NotFound("overview document".into()))?;
    let doc_id: Uuid = target.get("doc_id");
    let external_id: String = target.get("external_id");

    // Canonical lock order step 2: document advisory lock set.
    let mut lock_set = vec![workspace_id, doc_id];
    if let Some(org_id) = organizer_id {
      lock_set.push(org_id);
    }
    SqlxDocStore::lock_page_lifecycle_document_set(&mut tx, workspace_id, &lock_set).await?;

    // Re-verify binding under lock and delete it before deleting the doc row.
    let deleted_binding = sqlx::query(
      "DELETE FROM workspace_overview_documents
       WHERE workspace_id = $1
         AND doc_id = $2
         AND folder_id IS NOT DISTINCT FROM $3
         AND folder_deleted_at IS NULL",
    )
    .bind(workspace_id)
    .bind(doc_id)
    .bind(folder_id)
    .execute(&mut *tx)
    .await
    .map_err(Self::map_db_err)?
    .rows_affected();
    if deleted_binding == 0 {
      return Err(AuthError::NotFound("overview document".into()));
    }

    sqlx::query(
      "INSERT INTO page_registration_evidence (workspace_id, external_id, doc_id, state)
       VALUES ($1, $2, $3, 'deleted')
       ON CONFLICT (workspace_id, external_id) DO UPDATE SET state = 'deleted'",
    )
    .bind(workspace_id)
    .bind(&external_id)
    .bind(doc_id)
    .execute(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;

    let mut broadcast_updates = Vec::new();
    let root_state = SqlxDocStore::load_full_doc_in_tx(&mut tx, workspace_id, workspace_id).await?;
    let removal =
      yjs::remove_pages_from_root_doc(&root_state, std::slice::from_ref(&external_id)).map_err(AuthError::Storage)?;
    if removal.removed_entries > 0 && !removal.update.is_empty() {
      let delta = SqlxDocStore::append_lifecycle_delta(&mut tx, workspace_id, workspace_id, removal.update).await?;
      broadcast_updates.push(delta);
    }

    // Immediate hard delete of the exclusive `overview` document.
    sqlx::query("DELETE FROM docs WHERE id = $1 AND workspace_id = $2 AND doc_kind = 'overview'")
      .bind(doc_id)
      .bind(workspace_id)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;

    if folder_id.is_none() {
      if let Some(root_delta) = reconcile_root_overview_projection_in_tx(&mut tx, workspace_id, None).await? {
        broadcast_updates.push(root_delta);
      }
    }
    if let Some(org_id) = organizer_id
      && let Some(org_delta) =
        reconcile_organizer_overview_projection_in_tx(&mut tx, workspace_id, org_id, None).await?
    {
      broadcast_updates.push(org_delta);
    }

    let next_revision = current_revision
      .checked_add(1)
      .ok_or_else(|| AuthError::InvalidInput("overview revision exhausted".into()))?;
    sqlx::query(
      "UPDATE workspaces
       SET overview_revision = $2, updated_at = $3
       WHERE id = $1 AND overview_revision = $4",
    )
    .bind(workspace_id)
    .bind(next_revision)
    .bind(committed_at)
    .bind(current_revision)
    .execute(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;

    if !broadcast_updates.is_empty() {
      SqlxDocStore::append_workspace_doc_broadcast_outbox(
        &mut tx,
        doc_id,
        workspace_id,
        Some(actor_id),
        "overview_document_delete",
        &broadcast_updates,
      )
      .await?;
    }

    tx.commit().await.map_err(Self::map_db_err)?;
    debug!(%workspace_id, %doc_id, folder_id = ?folder_id, next_revision, "hard-deleted exclusive overview document");

    Ok(OverviewDeleteResult {
      deleted_doc_id: doc_id,
      deleted_doc_external_id: external_id,
      overview_revision: next_revision,
    })
  }

  #[instrument(skip_all, fields(%workspace_id, folder_id = ?folder_id, %actor_id, published))]
  async fn set_overview_publication_atomic(
    &self,
    workspace_id: Uuid,
    folder_id: Option<&str>,
    actor_id: Uuid,
    published: bool,
  ) -> AuthResult<OverviewMutationResult> {
    let committed_at = Utc::now();
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;

    let (_settings, current_revision) = lock_active_workspace_in_tx(&mut tx, workspace_id).await?;
    let binding_row = sqlx::query(
      "SELECT wod.workspace_id, wod.folder_id, wod.doc_id, wod.folder_deleted_at,
              wod.created_at, wod.updated_at
       FROM workspace_overview_documents wod
       WHERE wod.workspace_id = $1
         AND wod.folder_id IS NOT DISTINCT FROM $2
         AND wod.folder_deleted_at IS NULL
       FOR UPDATE",
    )
    .bind(workspace_id)
    .bind(folder_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_db_err)?
    .ok_or_else(|| AuthError::NotFound("overview document".into()))?;
    let doc_id: Uuid = binding_row.get("doc_id");

    let public_mode = published.then_some("Page");
    let doc_row = sqlx::query(
      "UPDATE docs
       SET public_mode = $3, updated_at = $4, updated_by = $5
       WHERE id = $1
         AND workspace_id = $2
         AND doc_kind = 'overview'
         AND deleted_at IS NULL
         AND NOT blocked
       RETURNING external_id, title, updated_at, public_mode",
    )
    .bind(doc_id)
    .bind(workspace_id)
    .bind(public_mode)
    .bind(committed_at)
    .bind(actor_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_db_err)?
    .ok_or_else(|| AuthError::NotFound("overview document".into()))?;

    sqlx::query("DELETE FROM public_asset_manifest WHERE workspace_id = $1 AND doc_id = $2")
      .bind(workspace_id)
      .bind(doc_id)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;

    let next_revision = current_revision
      .checked_add(1)
      .ok_or_else(|| AuthError::InvalidInput("overview revision exhausted".into()))?;
    sqlx::query(
      "UPDATE workspaces
       SET overview_revision = $2, updated_at = $3
       WHERE id = $1 AND overview_revision = $4",
    )
    .bind(workspace_id)
    .bind(next_revision)
    .bind(committed_at)
    .bind(current_revision)
    .execute(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;

    tx.commit().await.map_err(Self::map_db_err)?;

    Ok(OverviewMutationResult {
      binding: WorkspaceOverviewBinding {
        workspace_id: binding_row.get("workspace_id"),
        folder_id: binding_row.get("folder_id"),
        doc_id,
        doc_external_id: doc_row.get("external_id"),
        folder_deleted_at: binding_row.get("folder_deleted_at"),
        created_at: binding_row.get("created_at"),
        updated_at: binding_row.get("updated_at"),
      },
      title: doc_row.get("title"),
      updated_at: doc_row.get("updated_at"),
      public_mode: doc_row.get("public_mode"),
      overview_revision: next_revision,
    })
  }

  #[instrument(skip_all, fields(%workspace_id, %folder_id, %actor_id))]
  async fn delete_folder_with_cascade_atomic(
    &self,
    workspace_id: Uuid,
    folder_id: &str,
    actor_id: Uuid,
  ) -> Result<FolderDeleteCascadeResult, OrganizerError> {
    let committed_at = Utc::now();
    let mut tx = self.pool.begin().await.map_err(|_| OrganizerError::Storage)?;

    // Canonical lock order step 1: workspaces FOR NO KEY UPDATE.
    let (mut settings, current_revision) = lock_active_workspace_in_tx(&mut tx, workspace_id)
      .await
      .map_err(|_| OrganizerError::Storage)?;

    let Some(organizer_id) = find_organizer_doc_id_in_tx(&mut tx, workspace_id)
      .await
      .map_err(|_| OrganizerError::Storage)?
    else {
      return Err(OrganizerError::FolderNotFound(folder_id.to_string()));
    };

    // Pre-read live overview doc IDs bound to folders in this workspace so we
    // can acquire the entire advisory lock set up front in sorted UUID order.
    let candidate_overview_doc_ids: Vec<Uuid> = sqlx::query_scalar(
      "SELECT doc_id
       FROM workspace_overview_documents
       WHERE workspace_id = $1
         AND folder_id IS NOT NULL
         AND folder_deleted_at IS NULL
       ORDER BY doc_id ASC",
    )
    .bind(workspace_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|_| OrganizerError::Storage)?;

    // Canonical lock order step 2: sorted document advisory lock set.
    let mut lock_set = Vec::with_capacity(2 + candidate_overview_doc_ids.len());
    lock_set.push(workspace_id);
    lock_set.push(organizer_id);
    lock_set.extend(&candidate_overview_doc_ids);
    SqlxDocStore::lock_page_lifecycle_document_set(&mut tx, workspace_id, &lock_set)
      .await
      .map_err(|_| OrganizerError::Storage)?;

    // Load locked Organizer and compute one single-transaction subtree tombstone delta.
    let organizer_bytes = SqlxDocStore::load_full_doc_in_tx(&mut tx, workspace_id, organizer_id)
      .await
      .map_err(|_| OrganizerError::Storage)?;
    let plan = compute_folder_subtree_delete_update(&organizer_bytes, workspace_id, folder_id)?;

    let organizer_delta = SqlxDocStore::append_lifecycle_delta(&mut tx, workspace_id, organizer_id, plan.update)
      .await
      .map_err(|_| OrganizerError::Storage)?;

    // Cascade soft-deletion onto bound subtree overviews (`folder_deleted_at` + `docs.deleted_at`
    // + `rootYDoc` `meta.pages[].trash = true`).
    let mut root_trash_deltas: Vec<myoxus_application::doc::PageLifecycleDelta> = Vec::new();
    let soft_deleted_overview_doc_ids: Vec<Uuid> = if plan.deleted_folder_ids.is_empty() {
      Vec::new()
    } else {
      let bound_doc_ids: Vec<Uuid> = sqlx::query_scalar(
        "UPDATE workspace_overview_documents
         SET folder_deleted_at = $3, updated_at = $3
         WHERE workspace_id = $1
           AND folder_id = ANY($2)
           AND folder_deleted_at IS NULL
         RETURNING doc_id",
      )
      .bind(workspace_id)
      .bind(&plan.deleted_folder_ids)
      .bind(committed_at)
      .fetch_all(&mut *tx)
      .await
      .map_err(|_| OrganizerError::Storage)?;

      if !bound_doc_ids.is_empty() {
        let external_ids: Vec<String> = sqlx::query_scalar(
          "UPDATE docs
           SET deleted_at = COALESCE(deleted_at, $3), updated_at = $3, updated_by = $4
           WHERE workspace_id = $1
             AND id = ANY($2)
             AND doc_kind = 'overview'
           RETURNING external_id",
        )
        .bind(workspace_id)
        .bind(&bound_doc_ids)
        .bind(committed_at)
        .bind(actor_id)
        .fetch_all(&mut *tx)
        .await
        .map_err(|_| OrganizerError::Storage)?;

        sqlx::query("DELETE FROM public_asset_manifest WHERE workspace_id = $1 AND doc_id = ANY($2)")
          .bind(workspace_id)
          .bind(&bound_doc_ids)
          .execute(&mut *tx)
          .await
          .map_err(|_| OrganizerError::Storage)?;

        if let Some(delta) = sync_overview_root_trash_in_tx(&mut tx, workspace_id, &external_ids, true, committed_at)
          .await
          .map_err(|_| OrganizerError::Storage)?
        {
          root_trash_deltas.push(delta);
        }
      }
      bound_doc_ids
    };

    // Clean orphaned `overview_settings.folders.<id>` presentation entries.
    let mut settings_changed = false;
    for deleted_folder_id in &plan.deleted_folder_ids {
      if settings.folders.remove(deleted_folder_id).is_some() {
        settings_changed = true;
      }
    }

    let next_revision = if settings_changed || !soft_deleted_overview_doc_ids.is_empty() {
      let next = current_revision.checked_add(1).ok_or(OrganizerError::Storage)?;
      let encoded_settings = serde_json::to_value(&settings).map_err(|_| OrganizerError::Storage)?;
      sqlx::query(
        "UPDATE workspaces
         SET overview_settings = $2, overview_revision = $3, updated_at = $4
         WHERE id = $1 AND overview_revision = $5",
      )
      .bind(workspace_id)
      .bind(encoded_settings)
      .bind(next)
      .bind(committed_at)
      .bind(current_revision)
      .execute(&mut *tx)
      .await
      .map_err(|_| OrganizerError::Storage)?;
      next
    } else {
      current_revision
    };

    let mut broadcast_deltas = vec![organizer_delta];
    broadcast_deltas.extend(root_trash_deltas);
    SqlxDocStore::append_workspace_doc_broadcast_outbox(
      &mut tx,
      organizer_id,
      workspace_id,
      Some(actor_id),
      "folder_delete_cascade",
      &broadcast_deltas,
    )
    .await
    .map_err(|_| OrganizerError::Storage)?;

    tx.commit().await.map_err(|_| OrganizerError::Storage)?;
    debug!(
      %workspace_id,
      %folder_id,
      deleted_rows = plan.deleted_ids.len(),
      deleted_folders = plan.deleted_folder_ids.len(),
      soft_deleted_overviews = soft_deleted_overview_doc_ids.len(),
      next_revision,
      "deleted organizer folder subtree with overview cascade"
    );

    Ok(FolderDeleteCascadeResult {
      deleted_ids: plan.deleted_ids,
      deleted_folder_ids: plan.deleted_folder_ids,
      soft_deleted_overview_doc_ids,
      overview_revision: next_revision,
    })
  }

  #[instrument(skip_all, fields(%workspace_id))]
  async fn reconcile_workspace_overviews(&self, workspace_id: Uuid) -> AuthResult<OverviewReconcileReport> {
    let committed_at = Utc::now();
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;

    let workspace_row = sqlx::query(
      "SELECT overview_settings, overview_revision
       FROM workspaces
       WHERE id = $1
         AND lifecycle_state = 'active'
         AND deleted_at IS NULL
       FOR NO KEY UPDATE",
    )
    .bind(workspace_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    let Some(workspace_row) = workspace_row else {
      tx.rollback().await.map_err(Self::map_db_err)?;
      return Ok(OverviewReconcileReport::default());
    };
    let mut settings: WorkspaceOverviewSettings =
      serde_json::from_value(workspace_row.get::<serde_json::Value, _>("overview_settings"))
        .map_err(|error| AuthError::Storage(format!("invalid workspace overview_settings JSON: {error}")))?;
    let current_revision: i64 = workspace_row.get("overview_revision");

    let Some(organizer_id) = find_organizer_doc_id_in_tx(&mut tx, workspace_id).await? else {
      tx.rollback().await.map_err(Self::map_db_err)?;
      return Ok(OverviewReconcileReport::default());
    };

    let candidate_doc_ids: Vec<Uuid> = sqlx::query_scalar(
      "SELECT doc_id
       FROM workspace_overview_documents
       WHERE workspace_id = $1
         AND folder_id IS NOT NULL
       ORDER BY doc_id ASC",
    )
    .bind(workspace_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;

    let mut lock_set = Vec::with_capacity(2 + candidate_doc_ids.len());
    lock_set.push(workspace_id);
    lock_set.push(organizer_id);
    lock_set.extend(&candidate_doc_ids);
    SqlxDocStore::lock_page_lifecycle_document_set(&mut tx, workspace_id, &lock_set).await?;

    let organizer_bytes = SqlxDocStore::load_full_doc_in_tx(&mut tx, workspace_id, organizer_id).await?;
    let live_folder_ids = list_live_folder_ids(&organizer_bytes)
      .map_err(|error| AuthError::Storage(format!("organizer decode failed during overview reconcile: {error}")))?;

    let bindings = sqlx::query(
      "SELECT doc_id, folder_id, folder_deleted_at
       FROM workspace_overview_documents
       WHERE workspace_id = $1
         AND folder_id IS NOT NULL
       ORDER BY folder_deleted_at NULLS FIRST, updated_at DESC, doc_id ASC
       FOR UPDATE",
    )
    .bind(workspace_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;

    let mut report = OverviewReconcileReport::default();
    let mut live_bound_folders: HashSet<String> = HashSet::new();
    let mut to_soft_delete: Vec<(Uuid, String)> = Vec::new();
    let mut to_restore: Vec<(Uuid, String)> = Vec::new();

    for row in bindings {
      let doc_id: Uuid = row.get("doc_id");
      let Some(folder_id) = row.get::<Option<String>, _>("folder_id") else {
        continue;
      };
      let folder_deleted_at: Option<DateTime<Utc>> = row.get("folder_deleted_at");
      let folder_is_live = live_folder_ids.contains(&folder_id);

      match (folder_deleted_at.is_some(), folder_is_live) {
        (false, true) => {
          live_bound_folders.insert(folder_id);
        }
        (false, false) => {
          to_soft_delete.push((doc_id, folder_id));
        }
        (true, true) => {
          // Only restore if no other live binding already occupies this folder_id.
          if live_bound_folders.insert(folder_id.clone()) {
            to_restore.push((doc_id, folder_id));
          } else {
            warn!(
              %workspace_id,
              %doc_id,
              %folder_id,
              "overview reconciler skipped restore because folder already has another live overview"
            );
          }
        }
        (true, false) => {}
      }
    }

    let mut broadcast_updates = Vec::new();
    if !to_soft_delete.is_empty() {
      let doc_ids: Vec<Uuid> = to_soft_delete.iter().map(|(id, _)| *id).collect();
      sqlx::query(
        "UPDATE workspace_overview_documents
         SET folder_deleted_at = $3, updated_at = $3
         WHERE workspace_id = $1
           AND doc_id = ANY($2)
           AND folder_deleted_at IS NULL",
      )
      .bind(workspace_id)
      .bind(&doc_ids)
      .bind(committed_at)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;

      let external_ids: Vec<String> = sqlx::query_scalar(
        "UPDATE docs
         SET deleted_at = COALESCE(deleted_at, $3), updated_at = $3
         WHERE workspace_id = $1
           AND id = ANY($2)
           AND doc_kind = 'overview'
         RETURNING external_id",
      )
      .bind(workspace_id)
      .bind(&doc_ids)
      .bind(committed_at)
      .fetch_all(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;

      sqlx::query("DELETE FROM public_asset_manifest WHERE workspace_id = $1 AND doc_id = ANY($2)")
        .bind(workspace_id)
        .bind(&doc_ids)
        .execute(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;

      if let Some(delta) =
        sync_overview_root_trash_in_tx(&mut tx, workspace_id, &external_ids, true, committed_at).await?
      {
        broadcast_updates.push(delta);
      }

      report.soft_deleted_count = doc_ids.len();
    }

    if !to_restore.is_empty() {
      let doc_ids: Vec<Uuid> = to_restore.iter().map(|(id, _)| *id).collect();
      sqlx::query(
        "UPDATE workspace_overview_documents
         SET folder_deleted_at = NULL, updated_at = $3
         WHERE workspace_id = $1
           AND doc_id = ANY($2)
           AND folder_deleted_at IS NOT NULL",
      )
      .bind(workspace_id)
      .bind(&doc_ids)
      .bind(committed_at)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;

      let external_ids: Vec<String> = sqlx::query_scalar(
        "UPDATE docs
         SET deleted_at = NULL, updated_at = $3
         WHERE workspace_id = $1
           AND id = ANY($2)
           AND doc_kind = 'overview'
         RETURNING external_id",
      )
      .bind(workspace_id)
      .bind(&doc_ids)
      .bind(committed_at)
      .fetch_all(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;

      if let Some(delta) =
        sync_overview_root_trash_in_tx(&mut tx, workspace_id, &external_ids, false, committed_at).await?
      {
        broadcast_updates.push(delta);
      }

      report.restored_count = doc_ids.len();
    }

    // Clean orphaned `overview_settings.folders.<id>` entries for vanished folders.
    let orphaned_settings_folders: Vec<String> = settings
      .folders
      .keys()
      .filter(|folder_id| !live_folder_ids.contains(*folder_id))
      .cloned()
      .collect();
    for folder_id in &orphaned_settings_folders {
      settings.folders.remove(folder_id);
    }
    report.cleaned_folder_settings_count = orphaned_settings_folders.len();

    if let Some(org_delta) =
      reconcile_organizer_overview_projection_in_tx(&mut tx, workspace_id, organizer_id, Some(organizer_bytes)).await?
    {
      report.organizer_projected = true;
      broadcast_updates.push(org_delta);
    }
    if let Some(root_delta) = reconcile_root_overview_projection_in_tx(&mut tx, workspace_id, None).await? {
      report.root_projected = true;
      broadcast_updates.push(root_delta);
    }

    let workspace_changed =
      report.soft_deleted_count > 0 || report.restored_count > 0 || report.cleaned_folder_settings_count > 0;
    if workspace_changed {
      let next_revision = current_revision
        .checked_add(1)
        .ok_or_else(|| AuthError::InvalidInput("overview revision exhausted".into()))?;
      let encoded_settings = serde_json::to_value(&settings)
        .map_err(|error| AuthError::Storage(format!("failed to encode overview_settings: {error}")))?;
      sqlx::query(
        "UPDATE workspaces
         SET overview_settings = $2, overview_revision = $3, updated_at = $4
         WHERE id = $1 AND overview_revision = $5",
      )
      .bind(workspace_id)
      .bind(encoded_settings)
      .bind(next_revision)
      .bind(committed_at)
      .bind(current_revision)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
    }

    if !broadcast_updates.is_empty() {
      SqlxDocStore::append_workspace_doc_broadcast_outbox(
        &mut tx,
        organizer_id,
        workspace_id,
        None,
        "overview_reconciler",
        &broadcast_updates,
      )
      .await?;
    }

    if workspace_changed || !broadcast_updates.is_empty() {
      tx.commit().await.map_err(Self::map_db_err)?;
      debug!(
        %workspace_id,
        soft_deleted = report.soft_deleted_count,
        restored = report.restored_count,
        cleaned_settings = report.cleaned_folder_settings_count,
        organizer_projected = report.organizer_projected,
        root_projected = report.root_projected,
        "reconciled workspace overviews"
      );
    } else {
      tx.rollback().await.map_err(Self::map_db_err)?;
    }

    Ok(report)
  }

  #[instrument(skip_all, fields(retention_days, batch_limit))]
  async fn purge_expired_deleted_overviews(
    &self,
    retention_days: i64,
    batch_limit: i64,
  ) -> AuthResult<OverviewPurgeReport> {
    let rows = sqlx::query(
      "SELECT wod.workspace_id, wod.doc_id
       FROM workspace_overview_documents wod
       JOIN workspaces w ON w.id = wod.workspace_id
       WHERE wod.folder_deleted_at IS NOT NULL
         AND wod.folder_deleted_at < now() - make_interval(days => $1::int)
         AND w.deleted_at IS NULL
         AND w.lifecycle_state = 'active'
       ORDER BY wod.workspace_id ASC, wod.doc_id ASC
       LIMIT $2",
    )
    .bind(i32::try_from(retention_days.clamp(1, 3650)).unwrap_or(30))
    .bind(batch_limit.clamp(1, 1000))
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    if rows.is_empty() {
      return Ok(OverviewPurgeReport::default());
    }

    let mut by_workspace: BTreeMap<Uuid, Vec<Uuid>> = BTreeMap::new();
    for row in rows {
      by_workspace
        .entry(row.get("workspace_id"))
        .or_default()
        .push(row.get("doc_id"));
    }

    let mut report = OverviewPurgeReport::default();
    for (workspace_id, doc_ids) in by_workspace {
      let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
      let workspace_exists: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM workspaces
         WHERE id = $1 AND lifecycle_state = 'active' AND deleted_at IS NULL
         FOR NO KEY UPDATE",
      )
      .bind(workspace_id)
      .fetch_optional(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
      if workspace_exists.is_none() {
        tx.rollback().await.map_err(Self::map_db_err)?;
        continue;
      }

      let organizer_id = find_organizer_doc_id_in_tx(&mut tx, workspace_id).await?;
      let mut lock_set = Vec::with_capacity(2 + doc_ids.len());
      lock_set.push(workspace_id);
      if let Some(org_id) = organizer_id {
        lock_set.push(org_id);
      }
      lock_set.extend(&doc_ids);
      SqlxDocStore::lock_page_lifecycle_document_set(&mut tx, workspace_id, &lock_set).await?;

      let live_folder_ids = if let Some(org_id) = organizer_id {
        let organizer_bytes = SqlxDocStore::load_full_doc_in_tx(&mut tx, workspace_id, org_id).await?;
        list_live_folder_ids(&organizer_bytes)
          .map_err(|error| AuthError::Storage(format!("organizer decode failed during overview purge: {error}")))?
      } else {
        HashSet::new()
      };

      let confirmed_rows = sqlx::query(
        "SELECT wod.doc_id, wod.folder_id, d.external_id,
                EXISTS(
                  SELECT 1
                  FROM workspace_overview_documents live
                  WHERE live.workspace_id = wod.workspace_id
                    AND live.folder_id IS NOT DISTINCT FROM wod.folder_id
                    AND live.folder_deleted_at IS NULL
                ) AS has_live_replacement
         FROM workspace_overview_documents wod
         JOIN docs d ON d.id = wod.doc_id AND d.workspace_id = wod.workspace_id
         WHERE wod.workspace_id = $1
           AND wod.doc_id = ANY($2)
           AND wod.folder_deleted_at IS NOT NULL
           AND wod.folder_deleted_at < now() - make_interval(days => $3::int)
           AND d.doc_kind = 'overview'
         FOR UPDATE OF wod, d",
      )
      .bind(workspace_id)
      .bind(&doc_ids)
      .bind(i32::try_from(retention_days.clamp(1, 3650)).unwrap_or(30))
      .fetch_all(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;

      let mut purge_ids = Vec::new();
      let mut purge_external_ids = Vec::new();
      for row in confirmed_rows {
        let folder_id: Option<String> = row.get("folder_id");
        let has_live_replacement: bool = row.get("has_live_replacement");
        if !has_live_replacement && folder_id.as_ref().is_some_and(|id| live_folder_ids.contains(id)) {
          // Folder resurrected concurrently without a replacement overview; leave for reconciler to restore.
          continue;
        }
        purge_ids.push(row.get::<Uuid, _>("doc_id"));
        purge_external_ids.push(row.get::<String, _>("external_id"));
      }

      if purge_ids.is_empty() {
        tx.rollback().await.map_err(Self::map_db_err)?;
        continue;
      }

      sqlx::query(
        "DELETE FROM workspace_overview_documents
         WHERE workspace_id = $1 AND doc_id = ANY($2)",
      )
      .bind(workspace_id)
      .bind(&purge_ids)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;

      for (doc_id, external_id) in purge_ids.iter().zip(purge_external_ids.iter()) {
        sqlx::query(
          "INSERT INTO page_registration_evidence (workspace_id, external_id, doc_id, state)
           VALUES ($1, $2, $3, 'deleted')
           ON CONFLICT (workspace_id, external_id) DO UPDATE SET state = 'deleted'",
        )
        .bind(workspace_id)
        .bind(external_id)
        .bind(doc_id)
        .execute(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
      }

      let mut broadcast_updates = Vec::new();
      let root_state = SqlxDocStore::load_full_doc_in_tx(&mut tx, workspace_id, workspace_id).await?;
      let removal = yjs::remove_pages_from_root_doc(&root_state, &purge_external_ids).map_err(AuthError::Storage)?;
      if removal.removed_entries > 0 && !removal.update.is_empty() {
        let delta = SqlxDocStore::append_lifecycle_delta(&mut tx, workspace_id, workspace_id, removal.update).await?;
        broadcast_updates.push(delta);
      }

      sqlx::query("DELETE FROM docs WHERE workspace_id = $1 AND id = ANY($2) AND doc_kind = 'overview'")
        .bind(workspace_id)
        .bind(&purge_ids)
        .execute(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;

      if !broadcast_updates.is_empty() {
        SqlxDocStore::append_workspace_doc_broadcast_outbox(
          &mut tx,
          workspace_id,
          workspace_id,
          None,
          "overview_retention_purge",
          &broadcast_updates,
        )
        .await?;
      }

      tx.commit().await.map_err(Self::map_db_err)?;
      report.purged_count += purge_ids.len();
      report.workspaces_touched += 1;
    }

    Ok(report)
  }
}

/// Synchronize `rootYDoc` `meta.pages[].trash` for overview documents whose
/// `docs.deleted_at` was toggled by folder-delete cascade or overview
/// reconciliation, keeping `PageLifecycleRepairService` drift-free.
async fn sync_overview_root_trash_in_tx(
  tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
  workspace_id: Uuid,
  external_ids: &[String],
  is_trashed: bool,
  committed_at: DateTime<Utc>,
) -> AuthResult<Option<myoxus_application::doc::PageLifecycleDelta>> {
  if external_ids.is_empty() {
    return Ok(None);
  }
  let mut root_state = SqlxDocStore::load_full_doc_in_tx(tx, workspace_id, workspace_id).await?;
  if root_state.is_empty() {
    return Ok(None);
  }
  let mut updates = Vec::new();
  let timestamp_ms = committed_at.timestamp_millis();
  for external_id in external_ids {
    let mutation = yjs::update_root_page_metadata(&root_state, external_id, None, Some(is_trashed), None, timestamp_ms)
      .map_err(AuthError::Storage)?;
    if !mutation.update.is_empty() {
      root_state = yjs::merge_updates(vec![root_state, mutation.update.clone()]).map_err(AuthError::Storage)?;
      updates.push(mutation.update);
    }
  }
  if updates.is_empty() {
    return Ok(None);
  }
  let merged = if updates.len() == 1 {
    updates.pop().unwrap_or_default()
  } else {
    yjs::merge_updates(updates).map_err(AuthError::Storage)?
  };
  let delta = SqlxDocStore::append_lifecycle_delta(tx, workspace_id, workspace_id, merged).await?;
  Ok(Some(delta))
}
