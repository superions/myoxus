// SPDX-License-Identifier: AGPL-3.0-or-later
//! PostgreSQL redirect persistence and resource reference resolution.

use std::collections::BTreeSet;

use async_trait::async_trait;
use sqlx::{PgPool, Postgres, Row, Transaction};
use uuid::Uuid;

use myoxus_application::auth::{AuthError, AuthResult};
use myoxus_application::organizer::OrganizerService;
use myoxus_application::workspace_content_operation::WorkspaceContentRedirectRepository;
use myoxus_domain::workspace_content_operation::{
  WorkspaceContentErrorCode, WorkspaceContentResourceKind, WorkspaceContentResourceRef,
};

use super::operation_control::{PgWorkspaceContentOperationRepository, make_resource};

#[derive(Clone)]
pub struct PgWorkspaceContentRedirectRepository {
  pool: PgPool,
  doc: myoxus_application::doc::DocService,
  organizer: OrganizerService<myoxus_application::doc::DocService>,
}

impl PgWorkspaceContentRedirectRepository {
  pub fn new(pool: PgPool, doc: myoxus_application::doc::DocService) -> Self {
    Self {
      pool,
      doc: doc.clone(),
      organizer: OrganizerService::new(doc),
    }
  }
}

#[async_trait]
impl WorkspaceContentRedirectRepository for PgWorkspaceContentRedirectRepository {
  async fn resolve_redirect(
    &self,
    source: &WorkspaceContentResourceRef,
  ) -> AuthResult<Option<WorkspaceContentResourceRef>> {
    sqlx::query(
      "SELECT target_workspace_id, target_kind, target_id
         FROM workspace_content_operation_redirects
        WHERE source_workspace_id = $1 AND source_kind = $2 AND source_id = $3",
    )
    .bind(source.workspace_id())
    .bind(source.kind().as_str())
    .bind(source.resource_id())
    .fetch_optional(&self.pool)
    .await
    .map_err(PgWorkspaceContentOperationRepository::storage)?
    .map(|row| {
      make_resource(
        row.get("target_workspace_id"),
        row.get("target_kind"),
        row.get("target_id"),
      )
    })
    .transpose()
  }

  async fn canonical_reference(
    &self,
    resource: &WorkspaceContentResourceRef,
  ) -> AuthResult<Option<WorkspaceContentResourceRef>> {
    let mut tx = self
      .pool
      .begin()
      .await
      .map_err(PgWorkspaceContentOperationRepository::storage)?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
      .execute(&mut *tx)
      .await
      .map_err(PgWorkspaceContentOperationRepository::storage)?;
    let target = resolve_resource_reference_in_tx(&mut tx, resource).await?;
    tx.commit()
      .await
      .map_err(PgWorkspaceContentOperationRepository::storage)?;
    Ok(target)
  }

  async fn resource_exists(&self, resource: &WorkspaceContentResourceRef) -> AuthResult<bool> {
    match resource.kind() {
      WorkspaceContentResourceKind::Document => sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM docs
          WHERE workspace_id = $1 AND external_id = $2 AND deleted_at IS NULL)",
      )
      .bind(resource.workspace_id())
      .bind(resource.resource_id())
      .fetch_one(&self.pool)
      .await
      .map_err(PgWorkspaceContentOperationRepository::storage),
      WorkspaceContentResourceKind::Database => {
        let id = Uuid::parse_str(resource.resource_id())
          .map_err(|_| AuthError::NotFound(WorkspaceContentErrorCode::MappingPlanInvalid.as_str().to_string()))?;
        sqlx::query_scalar(
          "SELECT EXISTS(SELECT 1 FROM workspace_databases
            WHERE workspace_id = $1 AND id = $2 AND deleted_at IS NULL)",
        )
        .bind(resource.workspace_id())
        .bind(id)
        .fetch_one(&self.pool)
        .await
        .map_err(PgWorkspaceContentOperationRepository::storage)
      }
      WorkspaceContentResourceKind::Tag => {
        let id = Uuid::parse_str(resource.resource_id())
          .map_err(|_| AuthError::NotFound(WorkspaceContentErrorCode::MappingPlanInvalid.as_str().to_string()))?;
        sqlx::query_scalar(
          "SELECT EXISTS(SELECT 1 FROM workspace_tags
            WHERE workspace_id = $1 AND id = $2 AND archived_at IS NULL)",
        )
        .bind(resource.workspace_id())
        .bind(id)
        .fetch_one(&self.pool)
        .await
        .map_err(PgWorkspaceContentOperationRepository::storage)
      }
      WorkspaceContentResourceKind::Blob => {
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM blobs WHERE workspace_id = $1 AND key = $2)")
          .bind(resource.workspace_id())
          .bind(resource.resource_id())
          .fetch_one(&self.pool)
          .await
          .map_err(PgWorkspaceContentOperationRepository::storage)
      }
      WorkspaceContentResourceKind::Collection => {
        let root = self
          .doc
          .load_full_doc_consistent(resource.workspace_id(), resource.workspace_id())
          .await?;
        let catalog = yjs::extract_workspace_collections(&root)
          .map_err(|_| AuthError::Storage(WorkspaceContentErrorCode::CollectionDecode.as_str().into()))?;
        Ok(
          catalog
            .iter()
            .any(|value| value.get("id").and_then(serde_json::Value::as_str) == Some(resource.resource_id())),
        )
      }
      WorkspaceContentResourceKind::Folder => {
        let snapshot = self
          .organizer
          .snapshot(resource.workspace_id())
          .await
          .map_err(myoxus_application::workspace_content_operation::organizer_failure)?;
        Ok(snapshot.folder(resource.resource_id()).is_some())
      }
    }
  }
}

/// Transaction-local form of the existing qualified redirect resolver. A live
/// route outranks a redirect; no UUID-shaped global identity lookup is allowed.
pub(crate) async fn resolve_document_reference_in_tx(
  tx: &mut Transaction<'_, Postgres>,
  source: &WorkspaceContentResourceRef,
) -> AuthResult<Option<WorkspaceContentResourceRef>> {
  if source.kind() != WorkspaceContentResourceKind::Document {
    return Err(AuthError::InvalidInput(
      WorkspaceContentErrorCode::MappingPlanInvalid.as_str().into(),
    ));
  }
  resolve_resource_reference_in_tx(tx, source).await
}

/// Content-free canonical proof for contained Organizer/native references.
/// It preserves live-route precedence and rejects unknown redirect chains.
pub(super) async fn resolve_resource_reference_in_tx(
  tx: &mut Transaction<'_, Postgres>,
  source: &WorkspaceContentResourceRef,
) -> AuthResult<Option<WorkspaceContentResourceRef>> {
  let mut current = source.clone();
  let mut seen = BTreeSet::new();
  for _ in 0..myoxus_application::workspace_content_operation::redirect::MAX_REDIRECT_CHAIN_LENGTH {
    if !seen.insert(current.clone()) {
      break;
    }
    let live: bool = match current.kind() {
      WorkspaceContentResourceKind::Document => {
        if myoxus_domain::document_key::DocumentKey::parse(current.resource_id()).is_err() {
          return Ok(None);
        }
        sqlx::query_scalar(
          "SELECT EXISTS(SELECT 1 FROM docs WHERE workspace_id=$1 AND external_id=$2 AND deleted_at IS NULL)",
        )
        .bind(current.workspace_id())
        .bind(current.resource_id())
        .fetch_one(&mut **tx)
        .await
        .map_err(PgWorkspaceContentOperationRepository::storage)?
      }
      WorkspaceContentResourceKind::Database | WorkspaceContentResourceKind::Tag => {
        let Ok(id) = Uuid::parse_str(current.resource_id()) else {
          return Ok(None);
        };
        // Archived Tags are valid historical classifications, not broken links.
        let query = if current.kind() == WorkspaceContentResourceKind::Database {
          "SELECT EXISTS(SELECT 1 FROM workspace_databases WHERE workspace_id=$1 AND id=$2 AND deleted_at IS NULL)"
        } else {
          "SELECT EXISTS(SELECT 1 FROM workspace_tags WHERE workspace_id=$1 AND id=$2)"
        };
        sqlx::query_scalar(query)
          .bind(current.workspace_id())
          .bind(id)
          .fetch_one(&mut **tx)
          .await
          .map_err(PgWorkspaceContentOperationRepository::storage)?
      }
      WorkspaceContentResourceKind::Collection => {
        let workspace_exists: bool =
          sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM workspaces WHERE id=$1 AND deleted_at IS NULL)")
            .bind(current.workspace_id())
            .fetch_one(&mut **tx)
            .await
            .map_err(PgWorkspaceContentOperationRepository::storage)?;
        if !workspace_exists {
          return Ok(None);
        }
        let (root, _) =
          crate::doc::SqlxDocStore::load_reference_snapshot_in_tx(tx, current.workspace_id(), current.workspace_id())
            .await?;
        yjs::extract_workspace_collections(&root)
          .map_err(|_| AuthError::InvalidInput(WorkspaceContentErrorCode::CollectionDecode.as_str().into()))?
          .iter()
          .any(|value| value.get("id").and_then(serde_json::Value::as_str) == Some(current.resource_id()))
      }
      _ => {
        return Err(AuthError::InvalidInput(
          WorkspaceContentErrorCode::MappingPlanInvalid.as_str().into(),
        ));
      }
    };
    if live {
      return Ok(Some(current));
    }
    let redirect = sqlx::query("SELECT target_workspace_id,target_kind,target_id FROM workspace_content_operation_redirects WHERE source_workspace_id=$1 AND source_kind=$3 AND source_id=$2")
      .bind(current.workspace_id()).bind(current.resource_id()).bind(current.kind().as_str()).fetch_optional(&mut **tx).await
      .map_err(PgWorkspaceContentOperationRepository::storage)?;
    let Some(redirect) = redirect else {
      return Ok(None);
    };
    current = make_resource(
      redirect.get("target_workspace_id"),
      redirect.get("target_kind"),
      redirect.get("target_id"),
    )?;
    if current.kind() != source.kind() {
      break;
    }
  }
  // A cycle/unsupported chain is unknown existence, not proof of absence.
  Err(AuthError::Storage(
    WorkspaceContentErrorCode::InventoryInvalid.as_str().into(),
  ))
}
