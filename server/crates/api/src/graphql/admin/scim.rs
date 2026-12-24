// SPDX-License-Identifier: AGPL-3.0-or-later
//! Thin Admin GraphQL resolvers for SCIM 2.0 bearer token lifecycle.
//!
//! All resolvers are mounted exclusively under [`super::AdminRoot`] and enforce
//! [`ensure_admin`]. Plaintext bearer secrets are returned strictly once on
//! creation/rotation and never persisted or re-read.

use std::sync::Arc;

use async_graphql::{Context, ID, Result, SimpleObject};
use chrono::{DateTime, Utc};
use myoxus_application::scim::{ScimTokenCreated, ScimTokenRecord};
use tracing::instrument;
use uuid::Uuid;

use crate::state::ApiState;

use super::helpers::{ensure_admin, resolve_audit_actor};

/// Redacted SCIM 2.0 bearer token metadata exposed in Admin Security.
#[derive(SimpleObject, Debug, Clone)]
pub struct AdminScimToken {
  pub id: ID,
  pub label: String,
  #[graphql(name = "tokenPrefix")]
  pub token_prefix: String,
  #[graphql(name = "createdBy")]
  pub created_by: Option<ID>,
  #[graphql(name = "createdAt")]
  pub created_at: DateTime<Utc>,
  #[graphql(name = "lastUsedAt")]
  pub last_used_at: Option<DateTime<Utc>>,
  #[graphql(name = "revokedAt")]
  pub revoked_at: Option<DateTime<Utc>>,
  pub active: bool,
}

impl From<ScimTokenRecord> for AdminScimToken {
  fn from(record: ScimTokenRecord) -> Self {
    let active = record.is_active();
    Self {
      id: ID(record.id.to_string()),
      label: record.label,
      token_prefix: record.token_prefix,
      created_by: record.created_by.map(|id| ID(id.to_string())),
      created_at: record.created_at,
      last_used_at: record.last_used_at,
      revoked_at: record.revoked_at,
      active,
    }
  }
}

/// One-time creation/rotation response containing the plaintext SCIM bearer token.
#[derive(SimpleObject, Debug, Clone)]
pub struct AdminScimTokenSecret {
  pub token: AdminScimToken,
  #[graphql(name = "plaintextToken")]
  pub plaintext_token: String,
}

impl From<ScimTokenCreated> for AdminScimTokenSecret {
  fn from(created: ScimTokenCreated) -> Self {
    Self {
      token: AdminScimToken::from(created.token),
      plaintext_token: created.plaintext_token,
    }
  }
}

#[instrument(skip_all)]
pub(super) async fn list_scim_tokens(ctx: &Context<'_>) -> Result<Vec<AdminScimToken>> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  ensure_admin(ctx).await?;
  let service = state
    .scim_service()
    .ok_or_else(|| async_graphql::Error::new("SCIM provisioning service is unavailable"))?;
  let tokens = service
    .list_tokens()
    .await
    .map_err(|err| async_graphql::Error::new(err.to_string()))?;
  Ok(tokens.into_iter().map(AdminScimToken::from).collect())
}

#[instrument(skip_all)]
pub(super) async fn create_scim_token(ctx: &Context<'_>, label: String) -> Result<AdminScimTokenSecret> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  ensure_admin(ctx).await?;
  let actor = resolve_audit_actor(ctx).await;
  let created_by = actor.user_id;
  let service = state
    .scim_service()
    .ok_or_else(|| async_graphql::Error::new("SCIM provisioning service is unavailable"))?;
  let created = service
    .create_token(&label, created_by, actor)
    .await
    .map_err(|err| async_graphql::Error::new(err.to_string()))?;
  Ok(AdminScimTokenSecret::from(created))
}

#[instrument(skip_all)]
pub(super) async fn rotate_scim_token(ctx: &Context<'_>, id: ID) -> Result<AdminScimTokenSecret> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  ensure_admin(ctx).await?;
  let actor = resolve_audit_actor(ctx).await;
  let created_by = actor.user_id;
  let token_id = Uuid::parse_str(id.as_str()).map_err(|_| async_graphql::Error::new("invalid SCIM token ID"))?;
  let service = state
    .scim_service()
    .ok_or_else(|| async_graphql::Error::new("SCIM provisioning service is unavailable"))?;
  let rotated = service
    .rotate_token(token_id, created_by, actor)
    .await
    .map_err(|err| async_graphql::Error::new(err.to_string()))?;
  Ok(AdminScimTokenSecret::from(rotated))
}

#[instrument(skip_all)]
pub(super) async fn revoke_scim_token(ctx: &Context<'_>, id: ID) -> Result<AdminScimToken> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  ensure_admin(ctx).await?;
  let actor = resolve_audit_actor(ctx).await;
  let token_id = Uuid::parse_str(id.as_str()).map_err(|_| async_graphql::Error::new("invalid SCIM token ID"))?;
  let service = state
    .scim_service()
    .ok_or_else(|| async_graphql::Error::new("SCIM provisioning service is unavailable"))?;
  let revoked = service
    .revoke_token(token_id, actor)
    .await
    .map_err(|err| async_graphql::Error::new(err.to_string()))?;
  Ok(AdminScimToken::from(revoked))
}
