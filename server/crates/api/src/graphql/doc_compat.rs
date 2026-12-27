// SPDX-License-Identifier: AGPL-3.0-or-later
//! Document compatibility types, role/public-mode helpers, and Yjs update helpers.

use std::sync::Arc;

use async_graphql::{Context, ErrorExtensions, ID, MaybeUndefined, Result};
use chrono::{DateTime, Utc};
use serde_json::json;

use myoxus_application::permission::AccessController;

use super::admin_dashboard::ensure_authenticated_snapshot;
use super::document_version;

#[derive(async_graphql::Enum, Copy, Clone, Eq, PartialEq)]
#[graphql(name = "DocRole", rename_items = "PascalCase")]
pub enum DocRoleType {
  Commenter,
  Editor,
  External,
  Manager,
  None,
  Owner,
  Reader,
}

#[derive(async_graphql::Enum, Copy, Clone, Eq, PartialEq)]
#[graphql(name = "PublicDocMode", rename_items = "PascalCase")]
pub enum PublicDocModeType {
  Edgeless,
  Page,
}

#[derive(async_graphql::SimpleObject, Clone)]
#[graphql(name = "DocType")]
pub struct DocCompatType {
  pub id: String,
  pub workspace_id: String,
  pub public: bool,
  pub mode: PublicDocModeType,
  pub default_role: DocRoleType,
  pub created_at: Option<DateTime<Utc>>,
  pub updated_at: Option<DateTime<Utc>>,
}

#[derive(async_graphql::InputObject, Clone)]
pub struct GrantDocUserRolesInput {
  pub workspace_id: String,
  pub external_doc_id: MaybeUndefined<String>,
  /// Deprecated: use `externalDocId`. This alias carries the same workspace-local external key.
  pub doc_id: MaybeUndefined<String>,
  pub user_ids: Vec<String>,
  pub role: DocRoleType,
}

#[derive(async_graphql::InputObject, Clone)]
pub struct RevokeDocUserRoleInput {
  pub workspace_id: String,
  pub external_doc_id: MaybeUndefined<String>,
  /// Deprecated: use `externalDocId`. This alias carries the same workspace-local external key.
  pub doc_id: MaybeUndefined<String>,
  pub user_ids: Vec<String>,
}

#[derive(async_graphql::InputObject, Clone)]
pub struct UpdateDocUserRoleInput {
  pub workspace_id: String,
  pub external_doc_id: MaybeUndefined<String>,
  /// Deprecated: use `externalDocId`. This alias carries the same workspace-local external key.
  pub doc_id: MaybeUndefined<String>,
  pub user_id: String,
  pub role: DocRoleType,
}

#[derive(async_graphql::InputObject, Clone)]
pub struct UpdateDocDefaultRoleInput {
  pub workspace_id: String,
  pub external_doc_id: MaybeUndefined<String>,
  /// Deprecated: use `externalDocId`. This alias carries the same workspace-local external key.
  pub doc_id: MaybeUndefined<String>,
  pub role: DocRoleType,
}

pub(super) fn doc_role_from_input(role: DocRoleType) -> myoxus_domain::entities::DocRole {
  match role {
    DocRoleType::None => myoxus_domain::entities::DocRole::None,
    DocRoleType::External => myoxus_domain::entities::DocRole::External,
    DocRoleType::Reader => myoxus_domain::entities::DocRole::Reader,
    DocRoleType::Commenter => myoxus_domain::entities::DocRole::Commenter,
    DocRoleType::Editor => myoxus_domain::entities::DocRole::Editor,
    DocRoleType::Manager => myoxus_domain::entities::DocRole::Manager,
    DocRoleType::Owner => myoxus_domain::entities::DocRole::Owner,
  }
}

pub(super) fn public_mode_from_db(value: Option<String>) -> PublicDocModeType {
  match value
    .unwrap_or_else(|| "Page".to_string())
    .to_ascii_lowercase()
    .as_str()
  {
    "edgeless" => PublicDocModeType::Edgeless,
    _ => PublicDocModeType::Page,
  }
}

pub(super) fn publish_doc_not_found_error(workspace_id: uuid::Uuid, doc_id: &str) -> async_graphql::Error {
  async_graphql::Error::new("Document not found.").extend_with(|_, e| {
    e.set("code", "NOT FOUND");
    e.set("type", "DOC_NOT_FOUND");
    e.set("name", "DOC_NOT_FOUND");
    if let Ok(value) = async_graphql::Value::from_json(json!({
      "docId": doc_id,
      "spaceId": workspace_id.to_string(),
    })) {
      e.set("data", value);
    }
  })
}

pub(super) async fn update_public_doc_mode(
  ctx: &Context<'_>,
  workspace_id: String,
  doc_id: String,
  mode: PublicDocModeType,
  publish: bool,
) -> Result<DocCompatType> {
  let state = ctx
    .data::<Arc<crate::state::ApiState>>()
    .map_err(|_| async_graphql::Error::new("ApiState missing"))?;
  let snapshot = ensure_authenticated_snapshot(ctx, state).await?;
  let workspace_uuid =
    uuid::Uuid::parse_str(&workspace_id).map_err(|_| async_graphql::Error::new("invalid workspace id"))?;
  let doc_uuid = crate::graphql::utils::resolve_doc_id(state, workspace_uuid, &doc_id).await?;
  let publication_mode = publish.then_some(match mode {
    PublicDocModeType::Page => myoxus_application::public::PublicDocumentMode::Page,
    PublicDocModeType::Edgeless => myoxus_application::public::PublicDocumentMode::Edgeless,
  });
  let row = state
    .document_publication_service()
    .set_mode(snapshot.user.id, workspace_uuid, doc_uuid, publication_mode)
    .await
    .map_err(|error| match error {
      myoxus_application::public::DocumentPublicationError::Authorization(error) => {
        crate::graphql::utils::map_gql_error(error)
      }
      myoxus_application::public::DocumentPublicationError::DeliveryUnavailable => {
        async_graphql::Error::new("Public publishing is unavailable for this server.")
      }
      myoxus_application::public::DocumentPublicationError::WorkspaceUnavailable => {
        async_graphql::Error::new("Make the workspace public with sharing enabled before publishing documents.")
      }
      myoxus_application::public::DocumentPublicationError::NotFound => {
        publish_doc_not_found_error(workspace_uuid, &doc_id)
      }
      error => async_graphql::Error::new(error.to_string()),
    })?;
  state.metrics().record(
    myoxus_application::metrics::MetricsCategory::Doc,
    "doc_share_changed",
    &[("published", if publish { "true" } else { "false" })],
  );
  let default_role = match row.default_role {
    myoxus_domain::entities::DocDefaultRole::Editor => DocRoleType::Editor,
    myoxus_domain::entities::DocDefaultRole::Viewer => DocRoleType::Reader,
  };
  Ok(DocCompatType {
    id: row.external_id,
    workspace_id: row.workspace_id.unwrap_or(workspace_uuid).to_string(),
    public: row.public_mode.is_some(),
    mode: public_mode_from_db(row.public_mode),
    default_role,
    created_at: Some(row.created_at),
    updated_at: Some(row.updated_at),
  })
}

pub(super) async fn update_doc_roles(
  ctx: &Context<'_>,
  workspace_id: String,
  doc_id: String,
  user_ids: Vec<String>,
  role: Option<DocRoleType>,
  revoke: bool,
) -> Result<bool> {
  let state = ctx
    .data::<Arc<crate::state::ApiState>>()
    .map_err(|_| async_graphql::Error::new("ApiState missing"))?;
  let snapshot = ensure_authenticated_snapshot(ctx, state).await?;
  let workspace_uuid =
    uuid::Uuid::parse_str(&workspace_id).map_err(|_| async_graphql::Error::new("invalid workspace id"))?;
  let doc_uuid = crate::graphql::utils::resolve_doc_id(state, workspace_uuid, &doc_id).await?;
  state
    .permission_service()
    .assert(
      &myoxus_application::permission::DocResource {
        user_id: snapshot.user.id,
        workspace_id: workspace_uuid,
        doc_id: doc_uuid,
      },
      myoxus_domain::permission::DocAction::UsersManage,
    )
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;
  // Parse all user IDs upfront so we fail fast on invalid input.
  let uids: Vec<uuid::Uuid> = user_ids
    .iter()
    .map(|id| uuid::Uuid::parse_str(id).map_err(|_| async_graphql::Error::new("invalid user id")))
    .collect::<Result<Vec<_>>>()?;
  if revoke {
    state
      .doc()
      .bulk_revoke_doc_permission(doc_uuid, &uids)
      .await
      .map_err(crate::graphql::utils::map_gql_error)?;
  } else {
    let target_role = doc_role_from_input(role.ok_or_else(|| async_graphql::Error::new("role is required"))?);
    state
      .doc()
      .bulk_grant_doc_permission(doc_uuid, &uids, target_role, snapshot.user.id)
      .await
      .map_err(crate::graphql::utils::map_gql_error)?;
  }
  Ok(true)
}

pub(super) fn required_external_doc_id(
  external_doc_id: MaybeUndefined<String>,
  legacy_doc_id: MaybeUndefined<String>,
) -> Result<String> {
  match (external_doc_id, legacy_doc_id) {
    (MaybeUndefined::Value(external_doc_id), MaybeUndefined::Undefined) => Ok(external_doc_id),
    (MaybeUndefined::Undefined, MaybeUndefined::Value(legacy_doc_id)) => Ok(legacy_doc_id),
    (MaybeUndefined::Undefined | MaybeUndefined::Null, MaybeUndefined::Undefined)
    | (MaybeUndefined::Undefined, MaybeUndefined::Null) => Err(async_graphql::Error::new(
      "exactly one of externalDocId or docId is required",
    )),
    _ => Err(async_graphql::Error::new(
      "externalDocId and docId cannot be supplied together",
    )),
  }
}

pub(super) async fn apply_doc_updates_impl(
  ctx: &Context<'_>,
  workspace_id: String,
  doc_id: String,
  op: String,
  updates: String,
) -> Result<String> {
  let state = ctx
    .data::<Arc<crate::state::ApiState>>()
    .map_err(|_| async_graphql::Error::new("ApiState missing"))?;
  let snapshot = ensure_authenticated_snapshot(ctx, state).await?;
  let workspace_uuid =
    uuid::Uuid::parse_str(&workspace_id).map_err(|_| async_graphql::Error::new("invalid workspace id"))?;
  let doc_uuid = crate::graphql::utils::resolve_doc_id(state, workspace_uuid, &doc_id).await?;
  state
    .permission_service()
    .assert(
      &myoxus_application::permission::DocResource {
        user_id: snapshot.user.id,
        workspace_id: workspace_uuid,
        doc_id: doc_uuid,
      },
      myoxus_domain::permission::DocAction::Update,
    )
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;
  if state
    .doc()
    .get_metadata(doc_uuid)
    .await
    .map_err(crate::graphql::utils::map_gql_error)?
    .is_none()
  {
    return Err(async_graphql::Error::new("document not found"));
  }
  let trimmed = updates.trim();
  if trimmed.is_empty() {
    return Ok(String::new());
  }
  if op.eq_ignore_ascii_case("replace") {
    return Ok(trimmed.to_string());
  }
  Ok(format!("{trimmed}\n"))
}

pub(super) async fn grant_doc_user_roles(ctx: &Context<'_>, input: GrantDocUserRolesInput) -> Result<bool> {
  let external_doc_id = required_external_doc_id(input.external_doc_id, input.doc_id)?;
  update_doc_roles(
    ctx,
    input.workspace_id,
    external_doc_id,
    input.user_ids,
    Some(input.role),
    false,
  )
  .await
}

pub(super) async fn revoke_doc_user_roles(ctx: &Context<'_>, input: RevokeDocUserRoleInput) -> Result<bool> {
  let external_doc_id = required_external_doc_id(input.external_doc_id, input.doc_id)?;
  update_doc_roles(ctx, input.workspace_id, external_doc_id, input.user_ids, None, true).await
}

pub(super) async fn update_doc_user_role(ctx: &Context<'_>, input: UpdateDocUserRoleInput) -> Result<bool> {
  let external_doc_id = required_external_doc_id(input.external_doc_id, input.doc_id)?;
  update_doc_roles(
    ctx,
    input.workspace_id,
    external_doc_id,
    vec![input.user_id],
    Some(input.role),
    false,
  )
  .await
}

pub(super) async fn update_doc_default_role(ctx: &Context<'_>, input: UpdateDocDefaultRoleInput) -> Result<bool> {
  let external_doc_id = required_external_doc_id(input.external_doc_id, input.doc_id)?;
  let state = ctx
    .data::<Arc<crate::state::ApiState>>()
    .map_err(|_| async_graphql::Error::new("ApiState missing"))?;
  let snapshot = ensure_authenticated_snapshot(ctx, state).await?;
  let workspace_uuid =
    uuid::Uuid::parse_str(&input.workspace_id).map_err(|_| async_graphql::Error::new("invalid workspace id"))?;
  state
    .permission_service()
    .assert(
      &myoxus_application::permission::WorkspaceResource {
        user_id: snapshot.user.id,
        workspace_id: workspace_uuid,
      },
      myoxus_domain::permission::WorkspaceAction::Read,
    )
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;
  let doc_uuid = crate::graphql::utils::resolve_doc_id(state, workspace_uuid, &external_doc_id).await?;
  state
    .permission_service()
    .assert(
      &myoxus_application::permission::DocResource {
        user_id: snapshot.user.id,
        workspace_id: workspace_uuid,
        doc_id: doc_uuid,
      },
      myoxus_domain::permission::DocAction::UsersManage,
    )
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;
  state
    .doc()
    .update_default_role(
      workspace_uuid,
      doc_uuid,
      match input.role {
        DocRoleType::Editor | DocRoleType::Manager | DocRoleType::Owner => {
          myoxus_domain::entities::DocDefaultRole::Editor
        }
        _ => myoxus_domain::entities::DocDefaultRole::Viewer,
      },
      snapshot.user.id,
    )
    .await
    .map_err(crate::graphql::utils::map_gql_error)?
    .ok_or_else(|| async_graphql::Error::new("document not found"))?;
  Ok(true)
}

pub(super) async fn recover_doc(
  ctx: &Context<'_>,
  workspace_id: String,
  guid: String,
  timestamp: Option<DateTime<Utc>>,
  snapshot_id: Option<ID>,
  expected_revision: Option<String>,
) -> Result<DateTime<Utc>> {
  let state = ctx
    .data::<Arc<crate::state::ApiState>>()
    .map_err(|_| async_graphql::Error::new("ApiState missing"))?;
  let snapshot = ensure_authenticated_snapshot(ctx, state).await?;
  let workspace_uuid =
    uuid::Uuid::parse_str(&workspace_id).map_err(|_| async_graphql::Error::new("invalid workspace id"))?;
  let doc_uuid = crate::graphql::utils::resolve_doc_id(state, workspace_uuid, &guid).await?;
  state
    .permission_service()
    .assert(
      &myoxus_application::permission::DocResource {
        user_id: snapshot.user.id,
        workspace_id: workspace_uuid,
        doc_id: doc_uuid,
      },
      myoxus_domain::permission::DocAction::Restore,
    )
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;
  let history = match (snapshot_id, timestamp) {
    (Some(id), None) => {
      let id = id
        .as_str()
        .parse::<i64>()
        .ok()
        .filter(|id| *id > 0)
        .ok_or_else(|| async_graphql::Error::new("invalid snapshot id"))?;
      state.doc().history_entry(id).await
    }
    (None, Some(timestamp)) => {
      state
        .doc()
        .history_at_or_before(workspace_uuid, doc_uuid, timestamp)
        .await
    }
    _ => return Err(async_graphql::Error::new("provide either snapshotId or timestamp")),
  };
  let Some(history) = history.map_err(crate::graphql::utils::map_gql_error)? else {
    return Err(async_graphql::Error::new("history not found"));
  };
  if history.doc_id != doc_uuid || history.workspace_id != workspace_uuid {
    return Err(async_graphql::Error::new("history not found"));
  }
  state
    .doc()
    .history
    .restore(myoxus_application::doc::history::HistoryRestoreRequest {
      workspace_id: workspace_uuid,
      doc_id: doc_uuid,
      history_id: history.id,
      expected_sequence: document_version::parse_history_revision(expected_revision)?,
      actor: crate::graphql::admin::resolve_audit_actor(ctx).await,
      named: None,
    })
    .await
    .map_err(|error| async_graphql::Error::new(error.to_string()))?;
  Ok(Utc::now())
}
