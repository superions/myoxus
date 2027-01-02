// SPDX-License-Identifier: AGPL-3.0-or-later
//! Admin GraphQL audit-log resolver root (`AdminAuditRoot`).

use std::sync::Arc;

use crate::state::ApiState;
use async_graphql::{Context, Object, Result};
use tracing::instrument;

// Merged into `AdminRoot` via `MergedObject`.
#[derive(Default)]
pub(super) struct AdminAuditRoot;

#[Object]
impl AdminAuditRoot {
  /// Unified admin audit log — lists events across all admin mutation categories.
  ///
  /// Supports filtering by `category`, `actorUserId`, `targetType`, `targetId`,
  /// `eventKeyPrefix`, and time range (`from` / `to`).  Results are ordered
  /// newest-first.
  #[graphql(name = "adminAuditLog")]
  async fn admin_audit_log(
    &self,
    ctx: &Context<'_>,
    filter: Option<crate::graphql::audit_types::AuditLogFilterInput>,
    #[graphql(default = 50)] limit: i32,
    #[graphql(default = 0)] offset: i32,
  ) -> Result<Vec<crate::graphql::audit_types::AdminAuditLogEntryType>> {
    super::logging::admin_audit_log(ctx, filter, limit, offset).await
  }

  /// Count matching admin audit log entries (for pagination).
  #[graphql(name = "adminAuditLogCount")]
  #[instrument(skip(self, ctx))]
  async fn admin_audit_log_count(
    &self,
    ctx: &Context<'_>,
    filter: Option<crate::graphql::audit_types::AuditLogFilterInput>,
  ) -> Result<i64> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    super::helpers::ensure_admin(ctx).await?;

    let domain_filter = filter.as_ref().map(|f| f.to_domain()).transpose()?.unwrap_or_default();
    state
      .audit_recorder()
      .count(domain_filter)
      .await
      .map_err(|e| async_graphql::Error::new(e.to_string()))
  }

  /// Document-domain audit projection for the Admin Documents module.
  ///
  /// This is intentionally narrower than `adminAuditLog`: "all groups" means
  /// all document-related evidence, never the complete global audit stream.
  #[graphql(name = "adminDocumentAuditLog")]
  #[instrument(skip(self, ctx, filter))]
  async fn admin_document_audit_log(
    &self,
    ctx: &Context<'_>,
    filter: Option<crate::graphql::document_audit::AdminDocumentAuditFilterInput>,
    #[graphql(default = 50)] limit: i32,
    #[graphql(default = 0)] offset: i32,
  ) -> Result<Vec<crate::graphql::document_audit::AdminDocumentAuditEntryType>> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    super::helpers::ensure_admin(ctx).await?;
    crate::graphql::document_audit::list_document_audit(
      state,
      filter.unwrap_or_default(),
      offset.max(0) as i64,
      limit.clamp(1, 500) as i64,
    )
    .await
  }

  /// Count document-domain audit evidence for the Admin Documents module.
  #[graphql(name = "adminDocumentAuditLogCount")]
  #[instrument(skip(self, ctx, filter))]
  async fn admin_document_audit_log_count(
    &self,
    ctx: &Context<'_>,
    filter: Option<crate::graphql::document_audit::AdminDocumentAuditFilterInput>,
  ) -> Result<i64> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    super::helpers::ensure_admin(ctx).await?;
    crate::graphql::document_audit::count_document_audit(state, filter.unwrap_or_default()).await
  }
}
