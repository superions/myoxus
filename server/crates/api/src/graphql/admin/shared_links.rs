// SPDX-License-Identifier: AGPL-3.0-or-later
//! Admin shared-link inventory GraphQL resolvers.

use std::sync::Arc;

use async_graphql::{Context, Result};
use chrono::Utc;

use super::helpers::ensure_admin;

pub(super) async fn admin_all_shared_links(
  ctx: &Context<'_>,
  pagination: crate::graphql::auth::PaginationInputType,
  filter: Option<crate::graphql::AdminAllSharedLinksFilterInput>,
) -> Result<crate::graphql::PaginatedAdminAllSharedLinkType> {
  let state = ctx
    .data::<Arc<crate::state::ApiState>>()
    .map_err(|_| "ApiState missing")?;
  ensure_admin(ctx).await?;

  let now = Utc::now();
  let first = pagination.first.unwrap_or(20).clamp(0, 100) as i64;
  let skip = pagination.offset.unwrap_or(0).max(0) as i64;
  let window_days = filter.as_ref().and_then(|f| f.analytics_window_days).unwrap_or(28) as i64;
  let workspace_filter = filter.as_ref().and_then(|f| f.workspace_id.clone());
  let keyword_filter = filter.as_ref().and_then(|f| f.keyword.clone());

  use crate::graphql::{AdminAllSharedLinkEdgeType, AdminAllSharedLinkType, TimeBucket, TimeWindowType};

  let analytics_window = TimeWindowType {
    from: now - chrono::Duration::days(window_days),
    to: now,
    timezone: "UTC".to_string(),
    bucket: TimeBucket::Day,
    requested_size: window_days as i32,
    effective_size: window_days as i32,
  };

  let ws_uuid: Option<uuid::Uuid> = workspace_filter.as_deref().and_then(|s| s.parse::<uuid::Uuid>().ok());
  let shared_link_filter = myoxus_application::admin::AdminSharedLinkFilter {
    workspace_id: ws_uuid,
    keyword: keyword_filter,
    limit: first,
    offset: skip,
  };
  let total_count = state.admin().count_shared_links(&shared_link_filter).await.unwrap_or(0);
  let rows = state
    .admin()
    .list_shared_links(shared_link_filter)
    .await
    .unwrap_or_default();

  let origin = &state.config.server.origin;
  let edges: Vec<AdminAllSharedLinkEdgeType> = rows
    .iter()
    .enumerate()
    .map(|(i, row)| {
      let doc_id = row.doc_id.clone();
      let workspace_id = row.workspace_id.to_string();
      let share_url = format!("{}/public/{}/{}", origin.trim_end_matches('/'), workspace_id, doc_id);
      let cursor = base64::Engine::encode(
        &base64::engine::general_purpose::STANDARD,
        format!("shared_link:{}", skip + i as i64),
      );
      AdminAllSharedLinkEdgeType {
        cursor,
        node: AdminAllSharedLinkType {
          workspace_id,
          doc_id,
          title: (!row.title.is_empty()).then_some(row.title.clone()),
          published_at: row.published_at,
          doc_updated_at: row.doc_updated_at,
          workspace_owner_id: row.workspace_owner_id.map(|id| id.to_string()),
          last_updater_id: row.last_updater_id.map(|id| id.to_string()),
          share_url,
          views: Some(row.total_views),
          unique_views: Some(row.unique_views),
          guest_views: Some(row.guest_views),
          last_accessed_at: row.last_viewed_at.or(row.doc_updated_at),
        },
      }
    })
    .collect();

  let has_next_page = (skip + first) < total_count;
  Ok(crate::graphql::PaginatedAdminAllSharedLinkType {
    total_count: total_count as i32,
    analytics_window,
    page_info: crate::graphql::auth::PageInfoType {
      start_cursor: edges.first().map(|e| e.cursor.clone()),
      end_cursor: edges.last().map(|e| e.cursor.clone()),
      has_next_page,
      has_previous_page: skip > 0,
    },
    edges,
  })
}
