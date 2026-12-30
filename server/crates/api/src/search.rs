//! Full-text search request helpers and authorization-gated search execution.
//!
//! Defines [`SearchQuery`] (with normalised limit/offset clamping) and
//! [`search_visible_docs`], which enforces workspace permission through the
//! existing repository/embedding ports and [`AccessController`].
//! Results are filtered to documents the calling user has permission to read.

use std::sync::Arc;

use chrono::Utc;
use tracing::{debug, info, instrument, warn};
use uuid::Uuid;

use myoxus_application::auth::{AuthError, AuthResult};
use myoxus_domain::entities::SearchDocument;
use myoxus_domain::permission::{DocAction, WorkspaceAction};
use myoxus_domain::repositories::{PageRequest, SearchPageRequest, SearchSortBy, SortDirection};

use crate::state::ApiState;

/// Validated search request parameters.
#[derive(Debug, Clone)]
pub struct SearchQuery {
  /// Workspace to search within.
  pub workspace_id: Uuid,
  /// Raw user-supplied query string.
  pub query: String,
  /// Optional IETF language tag for locale-aware FTS ranking.
  pub language: Option<String>,
  /// Maximum number of results to return (clamped to 1-100).
  pub limit: i64,
  /// Number of results to skip (non-negative).
  pub offset: i64,
  /// Column to sort by.
  pub sort_by: SearchSortBy,
  /// Sort direction.
  pub sort_direction: SortDirection,
  /// When `true`, use hybrid search (FTS + vector RRF) instead of pure FTS.
  /// Falls back to pure FTS if the embedding provider is not configured.
  pub use_semantic_search: bool,
}

impl SearchQuery {
  /// Return the limit clamped to `[1, 100]`.
  pub fn normalized_limit(&self) -> i64 {
    self.limit.clamp(1, 100)
  }

  /// Return the offset clamped to `[0, inf)`.
  pub fn normalized_offset(&self) -> i64 {
    self.offset.max(0)
  }
}

/// Execute a full-text search and return only documents the user can read.
///
/// Asserts workspace read permission first, then fetches results in windows
/// from the search repository, checking per-document ACL for each hit.
/// Fails closed when no search repository is configured.
///
/// When `use_semantic_search` is `true`, attempts hybrid search (FTS + vector
/// RRF) via `hybrid_search()`.  Falls back to pure FTS if the embedding
/// provider is not configured or returns an error (P71-B).
#[instrument(skip(state, params), fields(user_id = %user_id, workspace_id = %params.workspace_id, limit = params.limit, offset = params.offset))]
pub async fn search_visible_docs(
  state: Arc<ApiState>,
  user_id: Uuid,
  params: SearchQuery,
) -> AuthResult<Vec<SearchDocument>> {
  let pc = state.permission_service();
  let workspace_access = pc.resolve_workspace_access(user_id, params.workspace_id).await?;
  if !workspace_access.can(WorkspaceAction::Read) {
    return Err(AuthError::ActionForbidden);
  }

  let repo = state.search_repository().ok_or_else(|| {
    warn!(
      workspace_id = %params.workspace_id,
      user_id = %user_id,
      "search repository is not configured; rejecting search request"
    );
    AuthError::Storage("search repository is not configured".to_string())
  })?;

  let copilot_cfg = state.effective_copilot_config().await;
  let cfg = &copilot_cfg.embedding;
  let hybrid = if params.use_semantic_search
    && cfg.endpoint.as_deref().is_some_and(|v| !v.trim().is_empty())
    && let Some(pool) = state.metrics_pool()
  {
    match state.embed_copilot_query(&params.query).await {
      Ok(vector) => Some((pool, vector)),
      Err(error) => {
        warn!(workspace_id = %params.workspace_id, %error, "query embedding unavailable, using full-text search");
        None
      }
    }
  } else {
    None
  };

  // ACL-aware pagination: fetch in windows from DB and keep only docs readable for this user.
  let mut collected = Vec::new();
  let requested_limit = params.normalized_limit();
  let mut remaining_skip = params.normalized_offset();
  let mut db_offset = 0_i64;
  let db_window = (requested_limit * 2).clamp(20, 200);

  while (collected.len() as i64) < requested_limit {
    let page = if let Some((pool, vector)) = &hybrid {
      let rows = myoxus_infrastructure::search::hybrid_search(
        pool,
        params.workspace_id,
        &params.query,
        vector,
        &cfg.model,
        db_window as i32,
        db_offset,
      )
      .await
      .map_err(|error| AuthError::Storage(error.to_string()))?;
      rows
        .into_iter()
        .map(|row| SearchDocument {
          workspace_id: params.workspace_id,
          doc_id: row.doc_id,
          title: row.title.unwrap_or_default(),
          plain_text: row.chunk_text.unwrap_or_default(),
          workspace_tags: Vec::new(),
          search_vector: None,
          updated_at: Utc::now(),
        })
        .collect()
    } else {
      repo
        .search_docs(SearchPageRequest {
          query: params.query.clone(),
          language: params.language.clone(),
          sort_by: params.sort_by.clone(),
          sort_direction: params.sort_direction.clone(),
          workspace_id: params.workspace_id,
          page: PageRequest {
            limit: db_window,
            offset: db_offset,
          },
        })
        .await
        .map_err(|e| AuthError::Storage(e.to_string()))?
    };

    if page.is_empty() {
      break;
    }

    let page_size = page.len() as i64;
    db_offset += page_size;

    let candidate_ids: Vec<Uuid> = page.iter().map(|doc| doc.doc_id).collect();
    let roles = pc
      .effective_doc_roles_with_access(user_id, workspace_access, &candidate_ids)
      .await?;
    for doc in page {
      if roles.get(&doc.doc_id).is_some_and(|role| role.can(DocAction::Read)) {
        if remaining_skip > 0 {
          remaining_skip -= 1;
          continue;
        }
        collected.push(doc);
        if (collected.len() as i64) >= requested_limit {
          break;
        }
      }
    }
    if page_size < db_window {
      break;
    }
  }

  debug!(returned = collected.len(), "search completed with acl filtering");
  info!(
      workspace_id = %params.workspace_id,
      user_id = %user_id,
      returned = collected.len(),
      "search visibility filtering completed"
  );
  Ok(collected)
}

/// Count search results visible to the user after ACL filtering.
///
/// Mirrors [`search_visible_docs`] but returns a total count rather than a
/// page of results.
#[instrument(skip(state), fields(user_id = %user_id, workspace_id = %params.workspace_id))]
pub async fn count_visible_docs(state: Arc<ApiState>, user_id: Uuid, params: SearchQuery) -> AuthResult<i64> {
  let pc = state.permission_service();
  let workspace_access = pc.resolve_workspace_access(user_id, params.workspace_id).await?;
  if !workspace_access.can(WorkspaceAction::Read) {
    return Err(AuthError::ActionForbidden);
  }

  let repo = state.search_repository().ok_or_else(|| {
    warn!(
      workspace_id = %params.workspace_id,
      user_id = %user_id,
      "search repository is not configured; rejecting aggregate request"
    );
    AuthError::Storage("search repository is not configured".to_string())
  })?;

  let mut count = 0_i64;
  let mut db_offset = 0_i64;
  let db_window = 200_i64;

  loop {
    let page = repo
      .search_docs(SearchPageRequest {
        query: params.query.clone(),
        language: params.language.clone(),
        sort_by: params.sort_by.clone(),
        sort_direction: params.sort_direction.clone(),
        workspace_id: params.workspace_id,
        page: PageRequest {
          limit: db_window,
          offset: db_offset,
        },
      })
      .await
      .map_err(|e| AuthError::Storage(e.to_string()))?;
    if page.is_empty() {
      break;
    }
    let page_size = page.len() as i64;
    db_offset += page_size;
    let candidate_ids: Vec<Uuid> = page.iter().map(|doc| doc.doc_id).collect();
    let roles = pc
      .effective_doc_roles_with_access(user_id, workspace_access, &candidate_ids)
      .await?;
    for doc in page {
      if roles.get(&doc.doc_id).is_some_and(|role| role.can(DocAction::Read)) {
        count += 1;
      }
    }
    if page_size < db_window {
      break;
    }
  }

  info!(
      workspace_id = %params.workspace_id,
      user_id = %user_id,
      total = count,
      "counted visible search docs"
  );
  Ok(count)
}
