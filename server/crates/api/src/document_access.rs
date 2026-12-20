// SPDX-FileCopyrightText: 2026 Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Shared document authorization at the API boundary.
//!
//! Transport handlers may keep their native error adapters, but they must use
//! these operations before touching document payloads or side effects. The
//! resolver is the only place where a client-visible key becomes the internal
//! document id used by the permission service.

use axum::http::{HeaderMap, StatusCode, header};
use chrono::Utc;
use myoxus_application::{
  api_key::hash_secret_token,
  auth::{AuthError, AuthResult},
  doc::DocSpaceKind,
  mcp_oauth::{MCP_OAUTH_ACCESS_TOKEN_PREFIX, McpOAuthInstanceOrigin},
  permission::WorkspaceAccess,
};
use myoxus_domain::{
  document_key::DocumentKey,
  entities::{Doc, DocRole},
  permission::{DocAction, WorkspaceAction},
};
use uuid::Uuid;

use crate::state::ApiState;

/// Authenticate a REST export/download request using either an explicit MCP
/// Bearer credential (`myoxus_*` manual key or `myoxus_oauth_*` instance-local
/// OAuth token with exact `required_scope`) or a browser session cookie.
///
/// An explicit `Authorization` header NEVER falls back to a session cookie,
/// even if the bearer token is malformed, expired, revoked, or lacks the
/// required scope. Legacy `admin` scope wildcards are never honored.
#[tracing::instrument(skip(state, headers), fields(required_scope = required_scope))]
pub(crate) async fn authenticate_session_or_mcp_bearer(
  state: &ApiState,
  headers: &HeaderMap,
  required_scope: &str,
) -> Result<Uuid, StatusCode> {
  if headers.contains_key(header::AUTHORIZATION) {
    let token = myoxus_mcp::auth::extract_bearer(headers).ok_or(StatusCode::UNAUTHORIZED)?;
    if token.starts_with(MCP_OAUTH_ACCESS_TOKEN_PREFIX) {
      let (mcp_enabled, oauth_enabled, origin) = {
        let overrides = state.config_overrides.read().await;
        let mcp_enabled = overrides
          .overrides
          .get("mcp.enabled")
          .and_then(serde_json::Value::as_bool)
          .unwrap_or(state.config_file_baseline.mcp.enabled);
        let oauth_enabled = mcp_enabled
          && overrides
            .overrides
            .get("mcp.oauth.enabled")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(state.config_file_baseline.mcp.oauth.enabled);
        let origin = overrides
          .overrides
          .get("server.origin")
          .and_then(serde_json::Value::as_str)
          .map(str::to_string)
          .unwrap_or_else(|| state.config.server.origin.clone());
        (mcp_enabled, oauth_enabled, origin)
      };
      if !mcp_enabled || !oauth_enabled {
        return Err(StatusCode::UNAUTHORIZED);
      }
      let expected_resource = McpOAuthInstanceOrigin::from_effective_origin(&origin)
        .map_err(|_| StatusCode::UNAUTHORIZED)?
        .resource()
        .to_string();
      let oauth_store = state.mcp_oauth_store().ok_or(StatusCode::UNAUTHORIZED)?;
      let token_hash = hash_secret_token(&token);
      let active = oauth_store
        .find_active_grant_by_access_key_hash(&token_hash, &expected_resource, Utc::now())
        .await
        .map_err(|_| StatusCode::UNAUTHORIZED)?
        .ok_or(StatusCode::UNAUTHORIZED)?;
      if !active.api_key.scopes.iter().any(|scope| scope == required_scope) {
        return Err(StatusCode::FORBIDDEN);
      }
      state.api_key_service().touch_last_used_async(active.api_key.id);
      return Ok(active.api_key.user_id);
    }
    if !token.starts_with("myoxus_") {
      return Err(StatusCode::UNAUTHORIZED);
    }
    let key = state
      .api_key_service()
      .authenticate(&token)
      .await
      .map_err(|_| StatusCode::UNAUTHORIZED)?;
    if !key.scopes.iter().any(|scope| scope == required_scope) {
      return Err(StatusCode::FORBIDDEN);
    }
    return Ok(key.user_id);
  }

  let cookies = crate::graphql::utils::parse_cookies(headers);
  let session_id = crate::graphql::utils::parse_uuid_cookie(&cookies, crate::graphql::utils::SESSION_COOKIE_NAME)
    .ok_or(StatusCode::UNAUTHORIZED)?;
  let snapshot = state
    .auth()
    .get_session_snapshot(session_id)
    .await
    .map_err(|_| StatusCode::UNAUTHORIZED)?
    .ok_or(StatusCode::UNAUTHORIZED)?;
  Ok(snapshot.user.id)
}

/// Authenticate via browser session cookie or scoped MCP Bearer token and
/// verify live `WorkspaceAction::Read` access in one pass.
pub(crate) async fn require_workspace_read_access_or_mcp_bearer(
  state: &ApiState,
  headers: &HeaderMap,
  workspace_uuid: Uuid,
  required_scope: &str,
) -> Result<(Uuid, WorkspaceAccess), StatusCode> {
  let user_id = authenticate_session_or_mcp_bearer(state, headers, required_scope).await?;
  let access = state
    .permission_service()
    .resolve_workspace_access(user_id, workspace_uuid)
    .await
    .map_err(|_| StatusCode::FORBIDDEN)?;
  if !access.can(WorkspaceAction::Read) {
    return Err(StatusCode::FORBIDDEN);
  }
  Ok((user_id, access))
}

/// Authenticate via browser session cookie or scoped MCP Bearer token and
/// return the verified workspace-readable user ID.
pub(crate) async fn require_workspace_read_user_or_mcp_bearer(
  state: &ApiState,
  headers: &HeaderMap,
  workspace_uuid: Uuid,
  required_scope: &str,
) -> Result<Uuid, StatusCode> {
  let (user_id, _) =
    require_workspace_read_access_or_mcp_bearer(state, headers, workspace_uuid, required_scope).await?;
  Ok(user_id)
}

/// The identity a transport may safely pass to a payload or mutation service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AuthorizedDocument {
  /// The authorized space, retained to prevent cross-workspace hand-off.
  pub(crate) workspace_id: Uuid,
  /// The client-visible key used by the request.
  pub(crate) external_key: DocumentKey,
  /// The server-authoritative document surrogate.
  pub(crate) doc_id: Uuid,
}

/// Resolve and authorize one document before any document-derived data access.
///
/// `DocSpaceKind::Workspace` applies the document ACL even to the workspace
/// root. `DocSpaceKind::Userspace` deliberately has no workspace-role path:
/// only the owner represented by `space_id` may proceed.
#[tracing::instrument(skip(state, external_key), fields(user_id = %user_id, space_id = %space_id, action = ?action, space_kind = ?space_kind))]
pub(crate) async fn authorize_workspace_document(
  state: &ApiState,
  user_id: Uuid,
  space_id: Uuid,
  space_kind: DocSpaceKind,
  external_key: &DocumentKey,
  action: DocAction,
) -> AuthResult<AuthorizedDocument> {
  let access = match space_kind {
    DocSpaceKind::Workspace => {
      state
        .permission_service()
        .resolve_workspace_access(user_id, space_id)
        .await?
    }
    DocSpaceKind::Userspace => WorkspaceAccess::default(),
  };
  authorize_document_with_access(state, user_id, space_id, space_kind, external_key, action, access).await
}

/// Authorize an already-loaded workspace document record without re-resolving
/// its external key or re-reading `docs`, returning the effective [`DocRole`]
/// so callers such as `WorkspaceDocType::permissions` can reuse it.
pub(crate) async fn authorize_workspace_document_meta_with_access(
  state: &ApiState,
  user_id: Uuid,
  workspace_id: Uuid,
  metadata: &Doc,
  action: DocAction,
  access: WorkspaceAccess,
) -> AuthResult<DocRole> {
  if metadata.workspace_id != Some(workspace_id) {
    return Err(AuthError::NotFound("document not found".to_string()));
  }
  if metadata.blocked {
    return Err(AuthError::ActionForbidden);
  }
  // Trash is a lifecycle state, not a data-disclosure permission. A
  // caller with Delete/Restore may still address a soft-deleted document
  // so permanent deletion and restoration remain possible; every read or
  // ordinary mutation remains denied while the document is in trash.
  if metadata.deleted_at.is_some() && !matches!(action, DocAction::Delete | DocAction::Restore) {
    return Err(AuthError::ActionForbidden);
  }
  // Reusable template sources are authorized strictly by internal workspace
  // template-catalog membership; explicit per-document External grants must not
  // expose template sources. Using already-loaded `metadata.doc_kind` avoids
  // hitting `document_template_state` on ordinary document reads.
  let template_read = if action == DocAction::Read && metadata.doc_kind == myoxus_domain::entities::DocKind::Template {
    match state.document_template_service() {
      Some(templates) => {
        templates
          .authorize_source_read_if_template(access.effective_role, workspace_id, metadata.id)
          .await?
      }
      None => false,
    }
  } else {
    false
  };
  let role = state
    .permission_service()
    .doc_role_with_access(user_id, metadata.id, access)
    .await?;
  if !template_read && !role.can(action) {
    return Err(AuthError::ActionForbidden);
  }
  Ok(role)
}

/// The sync guard also needs workspace capabilities. Reuse its access snapshot
/// for this document operation, including template and explicit grants.
pub(crate) async fn authorize_document_with_access(
  state: &ApiState,
  user_id: Uuid,
  space_id: Uuid,
  space_kind: DocSpaceKind,
  external_key: &DocumentKey,
  action: DocAction,
  access: WorkspaceAccess,
) -> AuthResult<AuthorizedDocument> {
  let doc_id = state
    .doc()
    .resolve_document_key(space_id, space_kind.clone(), external_key)
    .await?
    .ok_or_else(|| AuthError::NotFound("document not found".to_string()))?;
  let metadata = state
    .doc()
    .get_metadata_including_deleted(doc_id)
    .await?
    .ok_or_else(|| AuthError::NotFound("document not found".to_string()))?;

  match space_kind {
    DocSpaceKind::Workspace => {
      authorize_workspace_document_meta_with_access(state, user_id, space_id, &metadata, action, access).await?;
    }
    DocSpaceKind::Userspace => {
      if metadata.userspace_owner_id != Some(space_id) || user_id != space_id {
        return Err(AuthError::ActionForbidden);
      }
      if metadata.blocked || metadata.deleted_at.is_some() {
        return Err(AuthError::ActionForbidden);
      }
    }
  }

  Ok(AuthorizedDocument {
    workspace_id: space_id,
    external_key: external_key.clone(),
    doc_id,
  })
}

/// Filter already loaded workspace metadata without performing per-document
/// role queries. This function intentionally never loads document payloads.
#[tracing::instrument(skip(state, documents), fields(user_id = %user_id, workspace_id = %workspace_id, candidates = documents.len()))]
pub(crate) async fn filter_readable_workspace_documents(
  state: &ApiState,
  user_id: Uuid,
  workspace_id: Uuid,
  documents: Vec<Doc>,
) -> AuthResult<Vec<Doc>> {
  Ok(
    readable_workspace_documents_with_roles(state, user_id, workspace_id, documents)
      .await?
      .into_iter()
      .map(|(doc, _role)| doc)
      .collect(),
  )
}

/// Filter workspace metadata and retain each effective role for an
/// action-specific list projection, still without per-document role queries.
#[tracing::instrument(skip(state, documents), fields(user_id = %user_id, workspace_id = %workspace_id, candidates = documents.len()))]
pub(crate) async fn readable_workspace_documents_with_roles(
  state: &ApiState,
  user_id: Uuid,
  workspace_id: Uuid,
  documents: Vec<Doc>,
) -> AuthResult<Vec<(Doc, DocRole)>> {
  let candidate_ids: Vec<Uuid> = documents
    .iter()
    .filter(|doc| doc.workspace_id == Some(workspace_id) && !doc.blocked && doc.deleted_at.is_none())
    .map(|doc| doc.id)
    .collect();
  let roles = state
    .permission_service()
    .effective_doc_roles(user_id, workspace_id, &candidate_ids)
    .await?;
  Ok(
    documents
      .into_iter()
      .filter_map(|doc| {
        let role = roles.get(&doc.id).copied()?;
        (doc.workspace_id == Some(workspace_id)
          && !doc.blocked
          && doc.deleted_at.is_none()
          && role.can(DocAction::Read))
        .then_some((doc, role))
      })
      .collect(),
  )
}

/// Map shared authorization outcomes to the status contract of REST/RPC and
/// attachment handlers without exposing document metadata on denial.
pub(crate) fn status_from_auth_error(error: AuthError) -> StatusCode {
  match error {
    AuthError::NotFound(_) => StatusCode::NOT_FOUND,
    AuthError::ActionForbidden => StatusCode::FORBIDDEN,
    AuthError::AuthenticationRequired | AuthError::InvalidToken | AuthError::ExpiredToken => StatusCode::UNAUTHORIZED,
    AuthError::InvalidInput(_) => StatusCode::BAD_REQUEST,
    _ => StatusCode::INTERNAL_SERVER_ERROR,
  }
}
