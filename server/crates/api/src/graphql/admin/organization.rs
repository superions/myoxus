// SPDX-License-Identifier: AGPL-3.0-or-later
//! Admin OIDC directory, CA bundle, and user organization-membership GraphQL resolvers.

use std::sync::Arc;

use async_graphql::{Context, ID, Result, Upload};
use tracing::{debug, instrument};
use uuid::Uuid;

use crate::state::ApiState;

use super::helpers::{ensure_admin, oidc_directory_error};
use super::types::{
  AdminOidcDirectoryEntry, AdminOidcDirectoryEntryState, AdminOidcGroupDirectory, UserOrganizationMembershipResult,
};

pub(super) async fn oidc_group_directory(ctx: &Context<'_>) -> Result<AdminOidcGroupDirectory> {
  use myoxus_application::organization::oidc_directory::{OidcDirectoryEntryState, OidcDirectoryError};
  use myoxus_contracts::oauth_config::{OAuthProviderConfig, decode_oauth_provider_named};
  let state = ctx.data::<Arc<ApiState>>()?;
  let snapshot = crate::graphql::ensure_admin_snapshot_fn(ctx, state).await?;
  // Match auth::oauth::get_provider: use the live effective provider object,
  // not startup-only config, raw DB rows, or browser-supplied drafts.
  let value = state
    .effective_config()
    .await
    .value("oauth.providers.oidc")
    .filter(|value| !value.is_null())
    .ok_or_else(|| oidc_directory_error(OidcDirectoryError::Unconfigured))?;
  let provider = decode_oauth_provider_named("oidc", value)
    .map_err(|_| oidc_directory_error(OidcDirectoryError::InvalidConfiguration))?;
  let OAuthProviderConfig::Custom(provider) = provider else {
    return Err(oidc_directory_error(OidcDirectoryError::InvalidConfiguration));
  };
  let connection = provider
    .group_directory
    .as_ref()
    .ok_or_else(|| oidc_directory_error(OidcDirectoryError::Unconfigured))?;
  let directory = state
    .oidc_group_directory()
    .ok_or_else(|| oidc_directory_error(OidcDirectoryError::Transport("adapter_unavailable")))?;
  let catalog = directory.retrieve(connection).await.map_err(oidc_directory_error)?;
  tracing::info!(admin_user_id = %snapshot.user.id, group_count = catalog.entries.len(), "admin OIDC group directory retrieved");
  Ok(AdminOidcGroupDirectory {
    entries: catalog
      .entries
      .into_iter()
      .map(|entry| AdminOidcDirectoryEntry {
        id: entry.id,
        display_name: entry.display_name,
        path: entry.path,
        claim_value: entry.claim_value,
        state: match entry.state {
          OidcDirectoryEntryState::Available => AdminOidcDirectoryEntryState::Available,
          OidcDirectoryEntryState::Ambiguous => AdminOidcDirectoryEntryState::Ambiguous,
          OidcDirectoryEntryState::Unavailable => AdminOidcDirectoryEntryState::Unavailable,
        },
      })
      .collect(),
  })
}

pub(super) async fn admin_apply_ca_bundle(
  ctx: &Context<'_>,
  file: Upload,
) -> Result<super::super::admin_config::AdminCaBundleStatus> {
  ensure_admin(ctx).await?;
  use myoxus_infrastructure::tls::bundle_management::{BundleAction, MAX_BUNDLE_BYTES};
  use std::io::Read;
  let upload = file.value(ctx)?;
  let bytes = tokio::task::spawn_blocking(move || {
    let mut bytes = Vec::new();
    upload
      .content
      .take((MAX_BUNDLE_BYTES + 1) as u64)
      .read_to_end(&mut bytes)?;
    Ok::<_, std::io::Error>(bytes)
  })
  .await
  .map_err(|_| "CA_OPERATION_FAILED")?
  .map_err(|_| "CA_UPLOAD_FAILED")?;
  let state = ctx.data::<Arc<ApiState>>()?;
  super::super::admin_config::manage_ca_bundle(ctx, state, BundleAction::Apply(bytes), "config.tls.ca.apply").await
}

#[instrument(skip(ctx))]
pub(super) async fn user_organization_memberships(
  ctx: &Context<'_>,
  user_id: ID,
) -> Result<Vec<UserOrganizationMembershipResult>> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  ensure_admin(ctx).await?;

  let parsed_user_id =
    Uuid::parse_str(user_id.as_str()).map_err(|e| async_graphql::Error::new(format!("invalid userId: {e}")))?;

  let rows = state
    .organization_reads()
    .ok_or_else(|| async_graphql::Error::new("organization reads not configured"))?
    .user_memberships(parsed_user_id)
    .await
    .map_err(|e| async_graphql::Error::new(e.to_string()))?;

  debug!(
    count = rows.len(),
    %parsed_user_id,
    "userOrganizationMemberships: returning hits"
  );

  Ok(
    rows
      .into_iter()
      .map(|r| UserOrganizationMembershipResult {
        unit_id: ID(r.unit.id.to_string()),
        unit_name: r.unit.name,
        unit_slug: r.unit.slug,
        role: r.membership.role.as_str().to_string(),
        source: r.membership.source.as_str().to_string(),
        joined_at: r.membership.created_at,
      })
      .collect(),
  )
}
