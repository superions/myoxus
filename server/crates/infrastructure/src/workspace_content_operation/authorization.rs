// SPDX-License-Identifier: AGPL-3.0-or-later
//! PostgreSQL authorization-state and workspace-revision loading for content operations.

use async_trait::async_trait;
use sqlx::{PgPool, Postgres, Row, Transaction};
use tracing::instrument;
use uuid::Uuid;

use myoxus_application::auth::{AuthError, AuthResult};
use myoxus_application::workspace_content_operation::authorization::{
  WorkspaceContentAuthorizationSource, WorkspaceContentAuthorizationState, WorkspaceContentMemberRevision,
  WorkspaceContentOwnerPrincipal, WorkspaceContentWorkspaceRevision,
};
use myoxus_application::workspace_content_operation::preflight::WorkspaceContentPreflightGraph;
use myoxus_domain::entities::OwnerPrincipalType;
use myoxus_domain::workspace_content_operation::{
  WorkspaceContentErrorCode, WorkspaceContentOperationKind, WorkspaceContentResourceKind,
};

use super::operation_control::{PgWorkspaceContentOperationRepository, hash_values, workspace_role};

#[derive(Clone)]
pub struct PgWorkspaceContentAuthorizationSource {
  pool: PgPool,
}

impl PgWorkspaceContentAuthorizationSource {
  pub fn new(pool: PgPool) -> Self {
    Self { pool }
  }
}

#[async_trait]
impl WorkspaceContentAuthorizationSource for PgWorkspaceContentAuthorizationSource {
  #[instrument(skip(self, graph), fields(source_workspace_id = %graph.source_workspace_id))]
  async fn load_authorization_state(
    &self,
    graph: &WorkspaceContentPreflightGraph,
    include_copy_acl: bool,
  ) -> AuthResult<WorkspaceContentAuthorizationState> {
    let mut tx = self
      .pool
      .begin()
      .await
      .map_err(PgWorkspaceContentOperationRepository::storage)?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
      .execute(&mut *tx)
      .await
      .map_err(PgWorkspaceContentOperationRepository::storage)?;
    let source = load_workspace_authorization_revision(&mut tx, graph.source_workspace_id).await?;
    if graph.kind == WorkspaceContentOperationKind::ExtractFolder {
      tx.commit()
        .await
        .map_err(PgWorkspaceContentOperationRepository::storage)?;
      return Ok(WorkspaceContentAuthorizationState {
        source,
        target: None,
        document_acl_revision: graph.revision.clone(),
        permission_revision: graph.revision.clone(),
      });
    }
    let target = Some(load_workspace_authorization_revision(&mut tx, graph.target_workspace_id).await?);
    let mut document_ids = graph
      .resources
      .iter()
      .filter(|resource| resource.resource.kind() == WorkspaceContentResourceKind::Document)
      .map(|resource| {
        resource
          .permission_resource_id
          .ok_or_else(|| AuthError::InvalidInput(WorkspaceContentErrorCode::MappingPlanInvalid.as_str().to_string()))
      })
      .collect::<AuthResult<Vec<_>>>()?;
    document_ids.sort();
    document_ids.dedup();
    let acl_rows = if include_copy_acl {
      sqlx::query(
        "SELECT doc_id, user_id, role
           FROM doc_user_permissions
          WHERE doc_id = ANY($1)
          ORDER BY doc_id, user_id, role",
      )
      .bind(&document_ids)
      .fetch_all(&mut *tx)
      .await
      .map_err(PgWorkspaceContentOperationRepository::storage)?
      .into_iter()
      .map(|row| {
        serde_json::json!({
          "docId": row.get::<Uuid, _>("doc_id"),
          "userId": row.get::<Uuid, _>("user_id"),
          "role": row.get::<String, _>("role"),
        })
      })
      .collect::<Vec<_>>()
    } else {
      Vec::new()
    };
    let policy_scope: serde_json::Value = sqlx::query_scalar(
      "SELECT jsonb_build_object(
         'workspaceLinks', COALESCE((
           SELECT jsonb_agg(to_jsonb(link) ORDER BY link.unit_id, link.workspace_id, link.relationship)
             FROM organization_unit_workspace link
            WHERE link.workspace_id = ANY($1)
         ), '[]'::jsonb),
         'units', COALESCE((
           SELECT jsonb_agg(to_jsonb(unit_row) ORDER BY unit_row.id)
             FROM organization_unit unit_row
            WHERE unit_row.id IN (
              SELECT link.unit_id FROM organization_unit_workspace link
               WHERE link.workspace_id = ANY($1)
            )
         ), '[]'::jsonb)
       )",
    )
    .bind([graph.source_workspace_id, graph.target_workspace_id])
    .fetch_one(&mut *tx)
    .await
    .map_err(PgWorkspaceContentOperationRepository::storage)?;
    let document_acl_revision = hash_values(&acl_rows)?;
    let permission_revision = hash_values(&[
      serde_json::to_value(&source)
        .map_err(|_| AuthError::Storage(WorkspaceContentErrorCode::EncodingFailed.as_str().to_string()))?,
      serde_json::to_value(&target)
        .map_err(|_| AuthError::Storage(WorkspaceContentErrorCode::EncodingFailed.as_str().to_string()))?,
      policy_scope,
      serde_json::Value::String(document_acl_revision.clone()),
    ])?;
    tx.commit()
      .await
      .map_err(PgWorkspaceContentOperationRepository::storage)?;
    Ok(WorkspaceContentAuthorizationState {
      source,
      target,
      document_acl_revision,
      permission_revision,
    })
  }
}

pub(super) async fn load_workspace_authorization_revision(
  tx: &mut Transaction<'_, Postgres>,
  workspace_id: Uuid,
) -> AuthResult<WorkspaceContentWorkspaceRevision> {
  let row = sqlx::query(
    "SELECT owner_principal_type::text AS owner_principal_type,
            owner_principal_id, to_jsonb(workspaces) AS policy
       FROM workspaces
      WHERE id = $1 AND lifecycle_state = 'active' AND deleted_at IS NULL",
  )
  .bind(workspace_id)
  .fetch_optional(&mut **tx)
  .await
  .map_err(PgWorkspaceContentOperationRepository::storage)?
  .ok_or_else(|| {
    AuthError::NotFound(
      WorkspaceContentErrorCode::PublicationWorkspaceMissing
        .as_str()
        .to_string(),
    )
  })?;
  let principal_type = match row.get::<String, _>("owner_principal_type").as_str() {
    "user" => OwnerPrincipalType::User,
    "ou" => OwnerPrincipalType::Ou,
    "system" => OwnerPrincipalType::System,
    _ => {
      return Err(AuthError::Storage(
        WorkspaceContentErrorCode::InventoryInvalid.as_str().to_string(),
      ));
    }
  };
  let principal_id = row.get::<Option<Uuid>, _>("owner_principal_id").unwrap_or(workspace_id);
  let accepted_members = sqlx::query(
    "SELECT user_id, role FROM workspace_memberships
      WHERE workspace_id = $1 AND status = 'Accepted'
      ORDER BY user_id",
  )
  .bind(workspace_id)
  .fetch_all(&mut **tx)
  .await
  .map_err(PgWorkspaceContentOperationRepository::storage)?
  .into_iter()
  .map(|member| {
    Ok(WorkspaceContentMemberRevision {
      user_id: member.get("user_id"),
      role: workspace_role(&member.get::<String, _>("role"))?,
    })
  })
  .collect::<AuthResult<Vec<_>>>()?;
  Ok(WorkspaceContentWorkspaceRevision {
    workspace_id,
    owner_principal: WorkspaceContentOwnerPrincipal {
      principal_type,
      principal_id,
    },
    policy_revision: hash_values(&[row.get("policy")])?,
    accepted_members,
  })
}
