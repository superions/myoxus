// SPDX-License-Identifier: AGPL-3.0-or-later
//! Concrete [`ApiState`]-backed implementation of [`McpPhase4Services`],
//! reusing the authoritative server search, metadata taxonomy, custom properties,
//! review planning, and OKF v0.3 services without duplicating business logic.

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::sync::Arc;

use async_trait::async_trait;
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use bytes::Bytes;
use chrono::{DateTime, Duration, Utc};
use myoxus_application::auth::{AuthError, AuthResult};
use myoxus_application::doc::custom_properties::read_imported_okf_declarations;
use myoxus_application::doc::{
  DocSpaceKind, apply_custom_properties_to_meta, extract_aliases_from_meta, extract_custom_properties_from_meta,
  validate_and_normalize_custom_properties,
};
use myoxus_application::document_graph::{collect_mention_terms, find_unlinked_mention_in_text};
use myoxus_application::document_metadata::review::ReviewPlanningView;
use myoxus_application::document_metadata::{DocumentMetadataProjectionMode, DocumentMetadataServiceError};
use myoxus_application::document_metadata_policy::{DocumentMetadataPolicyService, responsible_identity_labels};
use myoxus_application::markdown::AuthorizedMarkdownDocument;
use myoxus_application::mcp::phase4::{
  MCP_INLINE_BASE64_MAX_BYTES, McpAdvancedSearchHit, McpAdvancedSearchRequest, McpAdvancedSearchResult,
  McpCatalogDocumentType, McpCatalogFieldDefinition, McpCatalogStatusSchema, McpCatalogValueDefinition,
  McpCatalogWorkspaceDocumentSettings, McpCustomPropertiesResult, McpCustomPropertiesUpdateRequest,
  McpMetadataCatalogResult, McpMetadataCatalogStatusTransition, McpMetadataCatalogStatusValue, McpMetadataIndexEntry,
  McpMetadataIndexQueryRequest, McpMetadataIndexQueryResult, McpOkfBundleExportRequest, McpOkfBundleExportResult,
  McpOkfBundleImportRequest, McpOkfBundleImportResult, McpOkfBundleValidateRequest, McpOkfBundleValidateResult,
  McpOkfConceptInventory, McpOkfConceptInventoryEntry, McpOkfImportDiagnostic, McpOkfLogEntry, McpOkfLogReadRequest,
  McpOkfLogReadResult, McpOkfVerificationRecordRequest, McpOkfVerificationRecordResult, McpPhase4Error,
  McpPhase4Result, McpPhase4Services, McpRagContextMatchRequest, McpRagContextMatchResult, McpRagDocMatch,
  McpRagEmbeddingStatus, McpRagFileMatch, McpSearchSortBy, McpSortDirection, McpUnlinkedMentionItem,
  McpUnlinkedMentionsResult, append_okf_verification_to_meta, latest_valid_okf_verification,
  merge_okf_declarations_into_meta, parse_okf_stale_after_date, render_okf_log_markdown, sign_phase4_cursor,
  validate_okf_declarations_patch, verify_phase4_cursor,
};
use myoxus_application::okf_log::{
  OkfLogDocumentInput, OkfLogOptions, build_okf_log_entries, load_actor_display_names,
};
use myoxus_application::organizer::{OrganizerService, OrganizerSnapshotNode};
use myoxus_application::permission::{AccessController, DocResource, WorkspaceResource};
use myoxus_application::ports::blob::BlobStatus;
use myoxus_application::search::{build_search_highlight_snippet, parse_structured_search_query};
use myoxus_application::worker::WorkQueuePort;
use myoxus_application::workspace_export::{ExportScope, OkfBundleExportRequest, WorkspaceExportError};
use myoxus_application::workspace_import::{
  CreateWorkspaceImportUploadOptions, MAX_EXISTING_WORKSPACE_IMPORT_BYTES, OkfPlanningContext,
  WORKSPACE_IMPORT_PART_BYTES, WorkspaceImportPolicyProvider, WorkspaceImportPreview, WorkspaceImportPreviewService,
  WorkspaceImportRepository, WorkspaceImportService, WorkspaceImportWorkerEnvelope,
};
use myoxus_domain::document_graph::{DocumentGraphDirection, DocumentGraphPage};
use myoxus_domain::document_key::DocumentKey;
use myoxus_domain::entities::{Doc as DomainDoc, DocKind, DocumentMetadataPatch, DocumentOkfStatus, SearchDocument};
use myoxus_domain::permission::{DocAction, WorkspaceAction};
use myoxus_domain::repositories::{PageRequest, RepositoryError, SearchPageRequest, SearchSortBy, SortDirection};
use myoxus_domain::workspace_import::{
  WorkspaceImportOperation, WorkspaceImportRecord, WorkspaceImportStatus, WorkspaceImportTargetMode,
};
use myoxus_workspace_import::{WorkspaceImportDiagnosticSeverity, WorkspaceImportFormat};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::Row;
use tracing::{instrument, warn};
use uuid::Uuid;

use crate::state::ApiState;
use crate::workspace_import::ApiWorkspaceImportPolicyProvider;

const SEARCH_CURSOR_DOMAIN: &[u8] = b"myoxus.mcp.phase4.search.v1";
const METADATA_INDEX_CURSOR_DOMAIN: &[u8] = b"myoxus.mcp.phase4.metadata-index.v1";
const MAX_CONCEPT_INVENTORY_ITEMS_PER_BUCKET: usize = 200;
const VALUE_DEFINITION_FIELD_KEYS: &[&str] = &["classification", "retentionPolicy", "audience", "language"];

/// Concrete [`McpPhase4Services`] backed by [`ApiState`].
#[derive(Clone)]
pub(crate) struct ApiMcpPhase4Services {
  state: ApiState,
}

impl ApiMcpPhase4Services {
  pub(crate) fn new(state: ApiState) -> Self {
    Self { state }
  }

  fn signing_key(&self) -> &[u8] {
    self.state.config.crypto.private_key.as_bytes()
  }

  fn policy_repo(&self) -> McpPhase4Result<Arc<dyn myoxus_domain::repositories::DocumentMetadataPolicyRepository>> {
    self
      .state
      .document_metadata_policy_repo()
      .ok_or_else(|| McpPhase4Error::Unavailable("Document metadata policy repository is not configured".to_string()))
  }

  fn policy_service(&self) -> McpPhase4Result<DocumentMetadataPolicyService> {
    if let Some(service) = self.state.document_metadata_policy_service() {
      return Ok(service);
    }
    Ok(DocumentMetadataPolicyService::new(self.policy_repo()?))
  }

  fn metadata_service(&self) -> McpPhase4Result<myoxus_application::document_metadata::DocumentMetadataService> {
    self
      .state
      .document_metadata_service()
      .ok_or_else(|| McpPhase4Error::Unavailable("Document metadata service is not configured".to_string()))
  }

  async fn assert_workspace_read(&self, user_id: Uuid, workspace_id: Uuid) -> McpPhase4Result<()> {
    self
      .state
      .permission_service()
      .assert(&WorkspaceResource { user_id, workspace_id }, WorkspaceAction::Read)
      .await
      .map_err(|_| McpPhase4Error::Forbidden("Permission denied: workspace read access required".to_string()))
  }

  async fn assert_doc_action(
    &self,
    user_id: Uuid,
    workspace_id: Uuid,
    doc_id: Uuid,
    action: DocAction,
  ) -> McpPhase4Result<()> {
    self
      .state
      .permission_service()
      .assert(
        &DocResource {
          user_id,
          workspace_id,
          doc_id,
        },
        action,
      )
      .await
      .map_err(|_| McpPhase4Error::Forbidden(format!("Permission denied: document action {action:?} required")))
  }

  /// Enforce actor-aware server-side document metadata field policy
  /// (`LRN-20260525-METADATA-POLICY-MUST-BE-ACTOR-AWARE-SERVER-SIDE`) before allowing
  /// OKF declaration writes to touch governed metadata mirrors (`type`, `stale_after`).
  async fn assert_actor_metadata_field_gate(
    &self,
    pool: &sqlx::PgPool,
    doc_id: Uuid,
    workspace_id: Uuid,
    actor_id: Uuid,
    field_key: &str,
  ) -> McpPhase4Result<()> {
    let gate: Option<(bool, Option<String>, String, bool)> = sqlx::query_as(
      r#"
      WITH actor_context AS (
        SELECT
          COALESCE(u.is_admin, false) AS is_global_admin,
          CASE
            WHEN w.owner_user_id = $3 THEN 'Owner'
            ELSE wm.role
          END AS workspace_role,
          CASE WHEN wm.role = 'Reader' AND wm.direct_role = 'Reader' THEN 'Reader'
               ELSE dup.role END AS doc_role,
          d.responsible_user_id
        FROM docs d
        JOIN workspaces w ON w.id = d.workspace_id
        JOIN users u ON u.id = $3
        LEFT JOIN workspace_effective_roles wm
          ON wm.workspace_id = d.workspace_id
         AND wm.user_id = $3
        LEFT JOIN doc_user_permissions dup
          ON dup.doc_id = d.id
         AND dup.user_id = $3
        WHERE d.id = $1
          AND d.workspace_id = $2
          AND d.deleted_at IS NULL
          AND w.lifecycle_state = 'active'
          AND w.deleted_at IS NULL
      )
      SELECT COALESCE(p.enabled, true) AS enabled,
             f.document_edit_role,
             f.mutation_route,
             COALESCE(CASE
               WHEN COALESCE(p.enabled, true) = false THEN false
               WHEN f.mutation_route NOT IN ('document_metadata', 'template_state', 'presentation_setting', 'integration_subsystem', 'journal_calendar') THEN false
               WHEN f.document_edit_role IS NULL OR f.document_edit_role = 'system_only' THEN false
               WHEN f.document_edit_role = 'organization_admin' THEN ac.is_global_admin
               WHEN f.document_edit_role = 'workspace_admin'
                 THEN ac.is_global_admin OR ac.workspace_role IN ('Owner', 'Admin')
               WHEN f.document_edit_role = 'document_manager'
                 THEN ac.is_global_admin
                   OR ac.workspace_role IN ('Owner', 'Admin', 'Manager')
                   OR ac.doc_role IN ('Owner', 'Manager')
               WHEN f.document_edit_role = 'document_editor'
                 THEN ac.is_global_admin
                   OR ac.workspace_role IN ('Owner', 'Admin', 'Manager', 'Collaborator')
                   OR ac.doc_role IN ('Owner', 'Manager', 'Editor')
               WHEN f.document_edit_role = 'responsible_user'
                 THEN ac.is_global_admin
                   OR ac.workspace_role IN ('Owner', 'Admin', 'Manager')
                   OR ac.doc_role IN ('Owner', 'Manager')
                   OR ac.responsible_user_id = $3
               ELSE false
             END, false) AS allowed
      FROM document_metadata_field_definition f
      CROSS JOIN actor_context ac
      LEFT JOIN organization_document_metadata_policy p
        ON p.organization_id = document_metadata_effective_organization_id($2)
       AND p.field_key = f.key
      WHERE f.key = $4
      "#,
    )
    .bind(doc_id)
    .bind(workspace_id)
    .bind(actor_id)
    .bind(field_key)
    .fetch_optional(pool)
    .await
    .map_err(|err| McpPhase4Error::Internal(format!("field policy check failed: {err}")))?;

    match gate {
      Some((true, _, _, true)) => Ok(()),
      Some((false, _, _, _)) => Err(McpPhase4Error::Forbidden(format!(
        "document metadata field disabled by organization policy: {field_key}"
      ))),
      Some((true, role, route, false)) => {
        let role = role.unwrap_or_else(|| "none".to_string());
        Err(McpPhase4Error::Forbidden(format!(
          "document metadata field locked for actor: {field_key} ({role}/{route})"
        )))
      }
      None => Err(McpPhase4Error::Forbidden(format!(
        "document metadata field policy unavailable for actor: {field_key}"
      ))),
    }
  }

  /// Build an in-process [`WorkspaceImportService`] backed by a no-op queue so
  /// synchronous MCP OKF bundle applies never race with asynchronous Redis workers.
  fn build_inline_workspace_import_service(&self) -> McpPhase4Result<Arc<WorkspaceImportService>> {
    if let (Some(pool), Some(feature_sources), Some(db_services)) = (
      self.state.metrics_pool(),
      self.state.services.feature_sources.as_ref(),
      self.state.database_services(),
    ) {
      let starter_catalog = Arc::new(feature_sources.resolved.databases.clone());
      let default_ws_quota_mb = self.state.config.storage.default_workspace_quota_mb;
      let repo: Arc<dyn WorkspaceImportRepository> = Arc::new(
        myoxus_infrastructure::workspace_import::PgWorkspaceImportRepository::new(pool.clone())
          .with_quota_config(default_ws_quota_mb),
      );
      let workspace_store: Arc<dyn myoxus_application::workspace::WorkspaceStore> = Arc::new(
        myoxus_infrastructure::workspace::SqlxWorkspaceStore::new(pool, starter_catalog),
      );
      let policy_provider: Arc<dyn WorkspaceImportPolicyProvider> = Arc::new(ApiWorkspaceImportPolicyProvider::new(
        self.state.config.clone(),
        self.state.config_overrides.clone(),
      ));
      let mut service = WorkspaceImportService::new(
        repo,
        self.state.storage().clone(),
        self.state.blob_service(),
        workspace_store,
        self.state.doc().clone(),
        db_services.import_export.clone(),
        Arc::new(NoopWorkQueue),
        policy_provider,
      )
      .with_permissions(self.state.permission_service())
      .with_quota_invalidator(Arc::new(myoxus_infrastructure::quota_cache::QuotaCache::new(
        self.state.redis_port(),
        &self.state.config.redis.namespace,
      )));
      if let Some(tags) = self.state.workspace_tag_service() {
        service = service.with_tags(tags);
      }
      service.set_metrics_service(self.state.metrics_arc());
      return Ok(Arc::new(service));
    }

    self
      .state
      .workspace_import_service()
      .ok_or_else(|| McpPhase4Error::Unavailable("Workspace import service is not configured".to_string()))
  }

  /// Gather live-workspace context for OKF bundle dry-run preview without creating a DB record.
  async fn load_okf_preview_context(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    target_folder_id: Option<&str>,
    placement_mode: myoxus_domain::workspace_import::WorkspaceImportPlacementMode,
  ) -> McpPhase4Result<OkfPlanningContext> {
    if let Some(folder_id) = target_folder_id {
      let organizer = OrganizerService::new(self.state.doc().clone());
      let snapshot = organizer
        .snapshot(workspace_id)
        .await
        .map_err(|err| McpPhase4Error::InvalidInput(format!("target folder cannot be verified: {err}")))?;
      if snapshot.folder(folder_id).is_none() {
        return Err(McpPhase4Error::NotFound(format!(
          "target folder '{folder_id}' not found"
        )));
      }
    }

    let live_docs = self
      .state
      .doc()
      .list_content_docs_in_workspace(workspace_id, 10_000)
      .await
      .unwrap_or_default()
      .into_iter()
      .filter(|doc| {
        !doc.is_workspace_root && !doc.blocked && doc.deleted_at.is_none() && doc.doc_kind == DocKind::Content
      })
      .collect::<Vec<_>>();
    let all_ids: Vec<Uuid> = live_docs.iter().map(|doc| doc.id).collect();
    let readable = self
      .state
      .permission_service()
      .readable_doc_ids(actor_id, workspace_id, &all_ids)
      .await
      .unwrap_or_default();
    let existing_authorized_docs = live_docs
      .into_iter()
      .filter(|doc| readable.contains(&doc.id))
      .map(|doc| AuthorizedMarkdownDocument {
        external_id: doc.external_id,
        title: doc.title,
      })
      .collect();

    let target_slot_has_existing_overview = if placement_mode
      == myoxus_domain::workspace_import::WorkspaceImportPlacementMode::Direct
      && let Some(pool) = self.state.metrics_pool()
    {
      let repo = myoxus_infrastructure::workspace_import::PgWorkspaceImportRepository::new(pool);
      repo
        .has_live_overview_for_slot(workspace_id, target_folder_id)
        .await
        .unwrap_or(false)
    } else {
      false
    };

    Ok(OkfPlanningContext {
      existing_authorized_docs,
      target_slot_has_existing_overview,
    })
  }

  /// Collect authorized live content documents in workspace or folder subtree for
  /// OKF concept inventory and `okf_log_read`.
  async fn collect_scoped_content_docs(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    scope: &ExportScope,
  ) -> McpPhase4Result<(Vec<DomainDoc>, HashMap<Uuid, String>)> {
    let mut allowed_targets: Option<HashSet<String>> = None;
    let mut folder_paths_by_target: HashMap<String, String> = HashMap::new();
    match OrganizerService::new(self.state.doc().clone())
      .snapshot_tolerant(workspace_id)
      .await
    {
      Ok(tolerant) => {
        if let ExportScope::Folder { folder_id } = scope {
          let Some(folder_node) = tolerant.snapshot.folder(folder_id) else {
            return Err(McpPhase4Error::NotFound(format!("folder '{folder_id}' not found")));
          };
          let mut targets = HashSet::new();
          let mut ancestors = Vec::new();
          collect_subtree_targets_and_rel_dirs(folder_node, &mut ancestors, &mut targets, &mut folder_paths_by_target);
          allowed_targets = Some(targets);
        } else {
          let mut unused = HashSet::new();
          let mut ancestors = Vec::new();
          for root in &tolerant.snapshot.roots {
            collect_subtree_targets_and_rel_dirs(root, &mut ancestors, &mut unused, &mut folder_paths_by_target);
          }
        }
      }
      Err(_) => {
        if let ExportScope::Folder { folder_id } = scope {
          return Err(McpPhase4Error::NotFound(format!("folder '{folder_id}' not found")));
        }
      }
    }

    let docs = self
      .state
      .doc()
      .list_content_docs_in_workspace(workspace_id, 10_000)
      .await
      .map_err(map_auth_err)?;
    let live: Vec<DomainDoc> = docs
      .into_iter()
      .filter(|doc| {
        doc.workspace_id == Some(workspace_id)
          && !doc.is_workspace_root
          && !doc.blocked
          && doc.deleted_at.is_none()
          && doc.doc_kind == DocKind::Content
          && allowed_targets
            .as_ref()
            .is_none_or(|targets| targets.contains(&doc.external_id) || targets.contains(&doc.id.to_string()))
      })
      .collect();
    if live.is_empty() {
      return Ok((Vec::new(), HashMap::new()));
    }
    let ids: Vec<Uuid> = live.iter().map(|doc| doc.id).collect();
    let readable = self
      .state
      .permission_service()
      .readable_doc_ids(actor_id, workspace_id, &ids)
      .await
      .map_err(map_auth_err)?;
    let authorized: Vec<DomainDoc> = live.into_iter().filter(|doc| readable.contains(&doc.id)).collect();
    let mut rel_paths = HashMap::with_capacity(authorized.len());
    for doc in &authorized {
      let dir = folder_paths_by_target
        .get(&doc.external_id)
        .or_else(|| folder_paths_by_target.get(&doc.id.to_string()));
      let slug = slug_segment(&doc.title, &doc.external_id);
      let rel = match dir {
        Some(prefix) if !prefix.is_empty() => format!("{prefix}/{slug}.md"),
        _ => format!("{slug}.md"),
      };
      rel_paths.insert(doc.id, rel);
    }
    Ok((authorized, rel_paths))
  }
}

/// No-op [`WorkQueuePort`] used solely when running [`WorkspaceImportService`]
/// synchronously inside an MCP tool handler so no external Redis worker races.
struct NoopWorkQueue;

#[async_trait]
impl WorkQueuePort for NoopWorkQueue {
  async fn add_job(
    &self,
    _queue: &str,
    _job_name: &str,
    _data: Value,
    _max_attempts: Option<u32>,
    _delay_ms: Option<i64>,
  ) -> AuthResult<String> {
    Ok(format!("mcp-inline-{}", Uuid::new_v4()))
  }
}

#[async_trait]
impl McpPhase4Services for ApiMcpPhase4Services {
  #[instrument(skip_all, fields(user_id = %req.user_id, workspace_id = %req.workspace_id, semantic = req.use_semantic_search))]
  async fn advanced_search(&self, req: McpAdvancedSearchRequest) -> McpPhase4Result<McpAdvancedSearchResult> {
    self.assert_workspace_read(req.user_id, req.workspace_id).await?;
    let search_repo = self
      .state
      .search_repository()
      .ok_or_else(|| McpPhase4Error::Unavailable("Search is not configured on this server".to_string()))?;

    let parsed = parse_structured_search_query(&req.query);
    let fingerprint = serde_json::to_vec(&json!({
      "query": req.query,
      "language": req.language,
      "use_semantic_search": req.use_semantic_search,
      "tags": req.tags,
      "folder_id": req.folder_id,
      "status_ids": req.status_ids,
      "document_type_ids": req.document_type_ids,
      "doc_kinds": req.doc_kinds.iter().map(|k| k.as_str()).collect::<Vec<_>>(),
      "editor_kind": req.editor_kind.map(|k| k.as_str()),
      "primary_mode": req.primary_mode,
      "sort_by": req.sort_by,
      "sort_direction": req.sort_direction,
    }))
    .map_err(|_| McpPhase4Error::Internal("search cursor fingerprint failed".to_string()))?;
    let offset = match req.cursor.as_deref() {
      Some(cursor) => verify_phase4_cursor(
        SEARCH_CURSOR_DOMAIN,
        req.user_id,
        req.workspace_id,
        &fingerprint,
        cursor,
        self.signing_key(),
      )?,
      None => 0,
    };

    let mut semantic_applied = false;
    let mut semantic_fallback_reason: Option<String> = None;
    let mut candidates: Vec<SearchDocument> = Vec::new();
    let mut seen_ids: HashSet<Uuid> = HashSet::new();

    // 1. Candidate generation: hybrid semantic+FTS, pure FTS (+ alias hits), or metadata-only scan.
    if parsed.has_free_text() {
      if req.use_semantic_search {
        let copilot_cfg = self.state.effective_copilot_config().await;
        let cfg = &copilot_cfg.embedding;
        if !cfg.endpoint.as_deref().is_some_and(|v| !v.trim().is_empty()) {
          semantic_fallback_reason = Some("embedding_provider_not_configured".to_string());
        } else if let Some(pool) = self.state.metrics_pool() {
          match self.state.embed_copilot_query(&parsed.free_text).await {
            Ok(vector) => {
              match myoxus_infrastructure::search::hybrid_search(
                &pool,
                req.workspace_id,
                &parsed.free_text,
                &vector,
                &cfg.model,
                400,
                0,
              )
              .await
              {
                Ok(rows) => {
                  semantic_applied = true;
                  let row_ids: Vec<Uuid> = rows.iter().map(|r| r.doc_id).collect();
                  let indexed_map: HashMap<Uuid, SearchDocument> = search_repo
                    .list_search_docs_by_ids(req.workspace_id, &row_ids)
                    .await
                    .unwrap_or_default()
                    .into_iter()
                    .map(|sd| (sd.doc_id, sd))
                    .collect();
                  for row in rows {
                    if !seen_ids.insert(row.doc_id) {
                      continue;
                    }
                    if let Some(mut indexed) = indexed_map.get(&row.doc_id).cloned() {
                      if indexed.plain_text.trim().is_empty()
                        && let Some(chunk) = row.chunk_text
                      {
                        indexed.plain_text = chunk;
                      }
                      candidates.push(indexed);
                    } else {
                      candidates.push(SearchDocument {
                        workspace_id: req.workspace_id,
                        doc_id: row.doc_id,
                        title: row.title.unwrap_or_default(),
                        plain_text: row.chunk_text.unwrap_or_default(),
                        workspace_tags: Vec::new(),
                        search_vector: None,
                        updated_at: Utc::now(),
                      });
                    }
                  }
                }
                Err(err) => {
                  warn!(workspace_id = %req.workspace_id, error = %err, "hybrid search failed; falling back to FTS");
                  semantic_fallback_reason = Some("hybrid_query_failed".to_string());
                }
              }
            }
            Err(err) => {
              warn!(workspace_id = %req.workspace_id, error = %err, "query embedding unavailable; falling back to FTS");
              semantic_fallback_reason = Some("embedding_query_failed".to_string());
            }
          }
        } else {
          semantic_fallback_reason = Some("embedding_database_unavailable".to_string());
        }
      }

      if !semantic_applied {
        let sort_by = match req.sort_by {
          McpSearchSortBy::Relevance => SearchSortBy::Relevance,
          McpSearchSortBy::UpdatedAt => SearchSortBy::UpdatedAt,
        };
        let sort_direction = match req.sort_direction {
          McpSortDirection::Desc => SortDirection::Desc,
          McpSortDirection::Asc => SortDirection::Asc,
        };
        let fts_hits = search_repo
          .search_docs(SearchPageRequest {
            query: parsed.free_text.clone(),
            language: req.language.clone(),
            workspace_id: req.workspace_id,
            sort_by,
            sort_direction,
            page: PageRequest { limit: 400, offset: 0 },
          })
          .await
          .map_err(|err| McpPhase4Error::Internal(format!("search failed: {err}")))?;
        for doc in fts_hits {
          if seen_ids.insert(doc.doc_id) {
            candidates.push(doc);
          }
        }
      }

      // Supplement with alias-matching documents so alias keywords match cleanly.
      let lowered_query = parsed.free_text.trim().to_lowercase();
      if !lowered_query.is_empty()
        && let Ok(alias_entries) = self.state.doc().list_workspace_doc_aliases(req.workspace_id).await
      {
        let extra_ids: Vec<Uuid> = alias_entries
          .into_iter()
          .filter(|entry| {
            !seen_ids.contains(&entry.doc_id)
              && entry
                .aliases
                .iter()
                .any(|alias| alias.to_lowercase().contains(&lowered_query))
          })
          .map(|entry| entry.doc_id)
          .take(100)
          .collect();
        if !extra_ids.is_empty() {
          let search_map: HashMap<Uuid, SearchDocument> = search_repo
            .list_search_docs_by_ids(req.workspace_id, &extra_ids)
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|sd| (sd.doc_id, sd))
            .collect();
          if let Ok(meta_map) = self.state.doc().get_metadata_batch(&extra_ids).await {
            for doc_id in extra_ids {
              if !seen_ids.insert(doc_id) {
                continue;
              }
              if let Some(sd) = search_map.get(&doc_id).cloned() {
                candidates.push(sd);
              } else if let Some(meta) = meta_map.get(&doc_id) {
                candidates.push(SearchDocument {
                  workspace_id: req.workspace_id,
                  doc_id,
                  title: meta.title.clone(),
                  plain_text: String::new(),
                  workspace_tags: Vec::new(),
                  search_vector: None,
                  updated_at: meta.updated_at,
                });
              }
            }
          }
        }
      }
    } else {
      // Operator/filter-only query (no free text): scan live workspace documents
      // across the requested doc_kinds (or SearchableContent by default: content,
      // database_row, guide) so filter-only MCP queries match free-text scope.
      if req.use_semantic_search {
        semantic_fallback_reason = Some("no_free_text_query".to_string());
      }
      let target_kinds: Vec<DocKind> = if !req.doc_kinds.is_empty() {
        let mut kinds = Vec::with_capacity(req.doc_kinds.len());
        for kind in &req.doc_kinds {
          if *kind != DocKind::System && *kind != DocKind::Internal && !kinds.contains(kind) {
            kinds.push(*kind);
          }
        }
        kinds
      } else {
        vec![DocKind::Content, DocKind::DatabaseRow, DocKind::Guide]
      };
      let mut all_docs: Vec<DomainDoc> = Vec::new();
      let mut fetched_ids: HashSet<Uuid> = HashSet::new();
      for kind in target_kinds {
        let filter = myoxus_domain::entities::DocListFilter {
          doc_kind: Some(kind),
          ..Default::default()
        };
        let batch = self
          .state
          .doc()
          .list_workspace_docs_filtered(req.workspace_id, &filter, 1000, 0)
          .await
          .map_err(map_auth_err)?;
        for doc in batch {
          if fetched_ids.insert(doc.id) {
            all_docs.push(doc);
          }
        }
      }
      all_docs.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then_with(|| b.id.cmp(&a.id)));
      let doc_ids: Vec<Uuid> = all_docs
        .iter()
        .filter(|d| !d.is_workspace_root && !d.blocked && d.deleted_at.is_none() && d.doc_kind != DocKind::System)
        .map(|d| d.id)
        .collect();
      let search_map: HashMap<Uuid, SearchDocument> = search_repo
        .list_search_docs_by_ids(req.workspace_id, &doc_ids)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|sd| (sd.doc_id, sd))
        .collect();
      for meta in all_docs {
        if meta.is_workspace_root || meta.blocked || meta.deleted_at.is_some() || meta.doc_kind == DocKind::System {
          continue;
        }
        if !seen_ids.insert(meta.id) {
          continue;
        }
        if let Some(sd) = search_map.get(&meta.id).cloned() {
          candidates.push(sd);
        } else {
          candidates.push(SearchDocument {
            workspace_id: req.workspace_id,
            doc_id: meta.id,
            title: meta.title,
            plain_text: String::new(),
            workspace_tags: Vec::new(),
            search_vector: None,
            updated_at: meta.updated_at,
          });
        }
      }
    }

    if candidates.is_empty() {
      return Ok(McpAdvancedSearchResult {
        hits: Vec::new(),
        next_cursor: None,
        exhausted: true,
        search_mode: if semantic_applied { "hybrid" } else { "full_text" },
        semantic_applied,
        semantic_fallback_reason,
      });
    }

    // 2. Authoritative live ACL + live document metadata check.
    let candidate_ids: Vec<Uuid> = candidates.iter().map(|doc| doc.doc_id).collect();
    let readable = self
      .state
      .permission_service()
      .readable_doc_ids(req.user_id, req.workspace_id, &candidate_ids)
      .await
      .map_err(map_auth_err)?;
    let meta_map = self
      .state
      .doc()
      .get_metadata_batch(&candidate_ids)
      .await
      .map_err(map_auth_err)?;

    let mut authorized: Vec<(SearchDocument, DomainDoc)> = Vec::with_capacity(candidates.len());
    for sd in candidates {
      if !readable.contains(&sd.doc_id) {
        continue;
      }
      let Some(meta) = meta_map.get(&sd.doc_id).filter(|m| {
        m.workspace_id == Some(req.workspace_id)
          && m.deleted_at.is_none()
          && !m.blocked
          && !m.is_workspace_root
          && m.doc_kind != DocKind::System
      }) else {
        continue;
      };
      // Respect explicit doc_kinds filter, otherwise default to SearchableContent (content, database_row, guide).
      if !req.doc_kinds.is_empty() {
        if !req.doc_kinds.contains(&meta.doc_kind) {
          continue;
        }
      } else if !meta
        .doc_kind
        .matches_inventory_scope(myoxus_domain::entities::DocumentInventoryScope::SearchableContent)
      {
        continue;
      }
      if let Some(editor_kind) = req.editor_kind
        && meta.editor_kind != editor_kind
      {
        continue;
      }
      if let Some(primary_mode) = req.primary_mode.as_deref()
        && meta.primary_mode.as_deref() != Some(primary_mode)
      {
        continue;
      }
      authorized.push((sd, meta.clone()));
    }

    // 3. Lazy-load tags, folders, and metadata index only when requested by filters or operators.
    let need_tags = !req.tags.is_empty() || !parsed.tags.is_empty();
    let (tag_ids_by_doc, tag_names_by_doc): (HashMap<Uuid, HashSet<Uuid>>, HashMap<Uuid, Vec<String>>) = if need_tags
      && !authorized.is_empty()
      && let Some(tag_service) = self.state.workspace_tag_service()
    {
      let all_tags = tag_service
        .list_tags(req.user_id, req.workspace_id, true)
        .await
        .unwrap_or_default();
      let name_by_id: HashMap<Uuid, String> = all_tags
        .into_iter()
        .map(|tag| (tag.id, tag.name.to_lowercase()))
        .collect();
      let keys: Vec<DocumentKey> = authorized
        .iter()
        .filter_map(|(_, doc)| DocumentKey::parse(doc.external_id.clone()).ok())
        .collect();
      let assignments = tag_service
        .assignments_for_readable_index(req.workspace_id, &keys)
        .await
        .unwrap_or_default();
      let mut ids_map = HashMap::new();
      let mut names_map = HashMap::new();
      for entry in assignments {
        let mut id_set = HashSet::new();
        let mut names = Vec::new();
        for tid in entry.tag_ids {
          id_set.insert(tid);
          if let Some(name) = name_by_id.get(&tid) {
            names.push(name.clone());
          }
        }
        ids_map.insert(entry.doc_id, id_set);
        names_map.insert(entry.doc_id, names);
      }
      (ids_map, names_map)
    } else {
      (HashMap::new(), HashMap::new())
    };

    let need_folders = req.folder_id.is_some() || !parsed.folders.is_empty();
    let (folder_id_targets, doc_folder_paths): (Option<HashSet<String>>, HashMap<String, Vec<String>>) = if need_folders
    {
      let mut paths_map = HashMap::new();
      let mut subtree_targets = None;
      match OrganizerService::new(self.state.doc().clone())
        .snapshot_tolerant(req.workspace_id)
        .await
      {
        Ok(tolerant) => {
          let mut ancestors = Vec::new();
          collect_folder_paths(&tolerant.snapshot.roots, &mut ancestors, &mut paths_map);
          if let Some(fid) = req.folder_id.as_deref() {
            let mut targets = HashSet::new();
            if let Some(folder_node) = tolerant.snapshot.folder(fid) {
              collect_folder_subtree_doc_targets(folder_node, &mut targets);
            }
            subtree_targets = Some(targets);
          }
        }
        Err(err) => {
          warn!(workspace_id = %req.workspace_id, error = %err, "advanced_search folder load failed");
          if req.folder_id.is_some() {
            subtree_targets = Some(HashSet::new());
          }
        }
      }
      (subtree_targets, paths_map)
    } else {
      (None, HashMap::new())
    };

    let need_metadata_index = !req.status_ids.is_empty()
      || !req.document_type_ids.is_empty()
      || !parsed.statuses.is_empty()
      || !parsed.doc_types.is_empty();
    let (meta_index_by_doc, meta_labels_by_doc, status_keys_by_id, doc_type_keys_by_id): (
      HashMap<Uuid, myoxus_domain::entities::DocumentMetadataIndexRow>,
      HashMap<Uuid, (Option<String>, Option<String>)>,
      HashMap<Uuid, String>,
      HashMap<Uuid, String>,
    ) = if need_metadata_index && !authorized.is_empty() {
      if let Ok(policy_service) = self.policy_service()
        && let Ok(rows) = policy_service.list_metadata_index(req.workspace_id).await
      {
        let labels = if !parsed.statuses.is_empty() || !parsed.doc_types.is_empty() {
          policy_service
            .metadata_index_labels(&rows)
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|(doc_id, lbl)| {
              (
                doc_id,
                (
                  lbl.status_label.map(|s| s.to_lowercase()),
                  lbl.document_type_label.map(|s| s.to_lowercase()),
                ),
              )
            })
            .collect()
        } else {
          HashMap::new()
        };
        let mut status_keys = HashMap::new();
        let mut type_keys = HashMap::new();
        if (!parsed.statuses.is_empty() || !parsed.doc_types.is_empty())
          && let Ok(repo) = self.policy_repo()
        {
          if !parsed.statuses.is_empty()
            && let Ok(schemas) = repo.list_status_schemas().await
          {
            for schema in schemas {
              if let Ok(values) = repo.list_status_values(&schema.key).await {
                for value in values {
                  status_keys.insert(value.id, value.key.to_lowercase());
                }
              }
            }
          }
          if !parsed.doc_types.is_empty()
            && let Ok(types) = repo.list_document_types().await
          {
            for doc_type in types {
              type_keys.insert(doc_type.id, doc_type.key.to_lowercase());
            }
          }
        }
        let index_map = rows.into_iter().map(|row| (row.doc_id, row)).collect();
        (index_map, labels, status_keys, type_keys)
      } else {
        (HashMap::new(), HashMap::new(), HashMap::new(), HashMap::new())
      }
    } else {
      (HashMap::new(), HashMap::new(), HashMap::new(), HashMap::new())
    };

    // 4. Filter candidates.
    let mut filtered: Vec<(SearchDocument, DomainDoc)> = authorized
      .into_iter()
      .filter(|(_, meta)| {
        // Explicit `tags` filter (accepts UUID or tag label, AND semantics).
        if !req.tags.is_empty() {
          let doc_tag_ids = tag_ids_by_doc.get(&meta.id);
          let doc_tag_names = tag_names_by_doc.get(&meta.id);
          let ok = req.tags.iter().all(|wanted| {
            if let Ok(tid) = Uuid::parse_str(wanted.trim()) {
              doc_tag_ids.is_some_and(|set| set.contains(&tid))
            } else {
              let w = wanted.trim().trim_start_matches('#').to_lowercase();
              doc_tag_names.is_some_and(|tags| {
                tags
                  .iter()
                  .any(|t| t == &w || t.starts_with(&format!("{w}/")) || t.contains(&w))
              })
            }
          });
          if !ok {
            return false;
          }
        }
        // Operator `tag:` filter.
        if !parsed.tags.is_empty() {
          let doc_tags = tag_names_by_doc.get(&meta.id);
          let ok = parsed.tags.iter().all(|wanted| {
            let w = wanted.to_lowercase();
            doc_tags.is_some_and(|tags| {
              tags
                .iter()
                .any(|t| t == &w || t.starts_with(&format!("{w}/")) || t.contains(&w))
            })
          });
          if !ok {
            return false;
          }
        }
        // Explicit `folder_id` filter.
        if let Some(targets) = folder_id_targets.as_ref() {
          let id_str = meta.id.to_string();
          if !targets.contains(&meta.external_id) && !targets.contains(&id_str) {
            return false;
          }
        }
        // Operator `folder:` filter.
        if !parsed.folders.is_empty() {
          let id_key = meta.id.to_string();
          let folders = doc_folder_paths
            .get(meta.external_id.as_str())
            .or_else(|| doc_folder_paths.get(&id_key));
          let ok = parsed.folders.iter().all(|wanted| {
            let w = wanted.to_lowercase();
            folders.is_some_and(|paths| paths.iter().any(|p| p.to_lowercase().contains(&w)))
          });
          if !ok {
            return false;
          }
        }
        // Explicit `status_ids` filter.
        if !req.status_ids.is_empty() {
          let matches = meta_index_by_doc
            .get(&meta.id)
            .and_then(|row| row.status_id)
            .is_some_and(|sid| req.status_ids.contains(&sid));
          if !matches {
            return false;
          }
        }
        // Explicit `document_type_ids` filter.
        if !req.document_type_ids.is_empty() {
          let matches = meta_index_by_doc
            .get(&meta.id)
            .and_then(|row| row.document_type_id)
            .is_some_and(|dtid| req.document_type_ids.contains(&dtid));
          if !matches {
            return false;
          }
        }

        let (doc_aliases, doc_custom_props) =
          if !parsed.aliases.is_empty() || !parsed.statuses.is_empty() || !parsed.doc_types.is_empty() {
            extract_custom_properties_from_meta(&meta.meta)
          } else {
            (Vec::new(), Vec::new())
          };
        let okf_decl = if !parsed.statuses.is_empty() || !parsed.doc_types.is_empty() {
          Some(read_imported_okf_declarations(&meta.meta))
        } else {
          None
        };

        if !parsed.aliases.is_empty() {
          let ok = parsed.aliases.iter().all(|wanted| {
            let w = wanted.to_lowercase();
            doc_aliases.iter().any(|alias| alias.to_lowercase().contains(&w))
          });
          if !ok {
            return false;
          }
        }
        if !parsed.statuses.is_empty() {
          let gov_status = meta_labels_by_doc.get(&meta.id).and_then(|(s, _)| s.as_deref());
          let gov_status_key = meta_index_by_doc
            .get(&meta.id)
            .and_then(|row| row.status_id)
            .and_then(|sid| status_keys_by_id.get(&sid))
            .map(String::as_str);
          let custom_status = doc_custom_props
            .iter()
            .find(|p| p.key.eq_ignore_ascii_case("status"))
            .and_then(|p| p.text_value.as_deref())
            .map(str::to_lowercase);
          let okf_status = okf_decl
            .as_ref()
            .and_then(|m| m.get("status"))
            .and_then(Value::as_str)
            .map(str::to_lowercase);
          let ok = parsed.statuses.iter().all(|wanted| {
            let w = wanted.to_lowercase();
            gov_status.is_some_and(|s| s.contains(&w))
              || gov_status_key.is_some_and(|s| s.contains(&w))
              || custom_status.as_deref().is_some_and(|s| s.contains(&w))
              || okf_status.as_deref().is_some_and(|s| s.contains(&w))
          });
          if !ok {
            return false;
          }
        }
        if !parsed.doc_types.is_empty() {
          let gov_type = meta_labels_by_doc.get(&meta.id).and_then(|(_, t)| t.as_deref());
          let gov_type_key = meta_index_by_doc
            .get(&meta.id)
            .and_then(|row| row.document_type_id)
            .and_then(|dtid| doc_type_keys_by_id.get(&dtid))
            .map(String::as_str);
          let custom_type = doc_custom_props
            .iter()
            .find(|p| p.key.eq_ignore_ascii_case("type"))
            .and_then(|p| p.text_value.as_deref())
            .map(str::to_lowercase);
          let okf_type = okf_decl
            .as_ref()
            .and_then(|m| m.get("type"))
            .and_then(Value::as_str)
            .map(str::to_lowercase);
          let ok = parsed.doc_types.iter().all(|wanted| {
            let w = wanted.to_lowercase();
            gov_type.is_some_and(|t| t.contains(&w))
              || gov_type_key.is_some_and(|t| t.contains(&w))
              || custom_type.as_deref().is_some_and(|t| t.contains(&w))
              || okf_type.as_deref().is_some_and(|t| t.contains(&w))
          });
          if !ok {
            return false;
          }
        }
        true
      })
      .collect();

    // 5. Sort cleanly.
    match (req.sort_by, req.sort_direction) {
      (McpSearchSortBy::UpdatedAt, McpSortDirection::Desc) => {
        filtered.sort_by(|a, b| b.1.updated_at.cmp(&a.1.updated_at).then_with(|| a.1.id.cmp(&b.1.id)));
      }
      (McpSearchSortBy::UpdatedAt, McpSortDirection::Asc) => {
        filtered.sort_by(|a, b| a.1.updated_at.cmp(&b.1.updated_at).then_with(|| a.1.id.cmp(&b.1.id)));
      }
      (McpSearchSortBy::Relevance, McpSortDirection::Asc) => {
        if parsed.has_free_text() {
          filtered.reverse();
        } else {
          filtered.sort_by(|a, b| a.1.updated_at.cmp(&b.1.updated_at).then_with(|| a.1.id.cmp(&b.1.id)));
        }
      }
      (McpSearchSortBy::Relevance, McpSortDirection::Desc) => {
        if !parsed.has_free_text() {
          filtered.sort_by(|a, b| b.1.updated_at.cmp(&a.1.updated_at).then_with(|| a.1.id.cmp(&b.1.id)));
        }
      }
    }

    let total = filtered.len();
    let page_slice = filtered.into_iter().skip(offset).take(req.limit).collect::<Vec<_>>();
    let consumed_end = offset + page_slice.len();
    let exhausted = consumed_end >= total;
    let next_cursor = (!exhausted).then(|| {
      sign_phase4_cursor(
        SEARCH_CURSOR_DOMAIN,
        req.user_id,
        req.workspace_id,
        &fingerprint,
        consumed_end,
        self.signing_key(),
      )
    });

    let hits = page_slice
      .into_iter()
      .map(|(mut sd, meta)| {
        if sd.title.trim().is_empty() {
          sd.title = meta.title.clone();
        }
        let snippet = build_search_highlight_snippet(&sd.plain_text, &parsed.free_text, &parsed.aliases, 220);
        McpAdvancedSearchHit {
          doc: sd,
          external_id: meta.external_id,
          snippet,
        }
      })
      .collect();

    Ok(McpAdvancedSearchResult {
      hits,
      next_cursor,
      exhausted,
      search_mode: if semantic_applied { "hybrid" } else { "full_text" },
      semantic_applied,
      semantic_fallback_reason,
    })
  }

  #[instrument(skip_all, fields(user_id = %req.user_id, workspace_id = %req.workspace_id))]
  async fn query_metadata_index(
    &self,
    req: McpMetadataIndexQueryRequest,
  ) -> McpPhase4Result<McpMetadataIndexQueryResult> {
    let access = self
      .state
      .permission_service()
      .resolve_workspace_access(req.user_id, req.workspace_id)
      .await
      .map_err(map_auth_err)?;
    if !access.can(WorkspaceAction::Read) {
      return Err(McpPhase4Error::Forbidden(
        "Permission denied: workspace read access required".to_string(),
      ));
    }

    let fingerprint = serde_json::to_vec(&json!({
      "doc_kinds": req.doc_kinds.iter().map(|k| k.as_str()).collect::<Vec<_>>(),
      "editor_kind": req.editor_kind.map(|k| k.as_str()),
      "is_workbook": req.is_workbook,
      "is_template": req.is_template,
      "primary_mode": req.primary_mode,
      "document_type_ids": req.document_type_ids,
      "status_ids": req.status_ids,
      "classification_ids": req.classification_ids,
      "tag_ids": req.tag_ids,
      "review_due_before": req.review_due_before,
      "review_due_after": req.review_due_after,
      "valid_until_before": req.valid_until_before,
      "valid_until_after": req.valid_until_after,
    }))
    .map_err(|_| McpPhase4Error::Internal("metadata index cursor fingerprint failed".to_string()))?;
    let offset = match req.cursor.as_deref() {
      Some(cursor) => verify_phase4_cursor(
        METADATA_INDEX_CURSOR_DOMAIN,
        req.user_id,
        req.workspace_id,
        &fingerprint,
        cursor,
        self.signing_key(),
      )?,
      None => 0,
    };

    let policy_service = self.policy_service()?;
    let mut rows = policy_service
      .list_metadata_index(req.workspace_id)
      .await
      .map_err(|err| McpPhase4Error::Internal(format!("document metadata index load failed: {err}")))?;

    let active_doc_ids = self
      .state
      .doc()
      .list_active_workspace_doc_ids(req.workspace_id)
      .await
      .map_err(map_auth_err)?;
    let roles = self
      .state
      .permission_service()
      .effective_doc_roles_with_access(req.user_id, access, &active_doc_ids)
      .await
      .map_err(map_auth_err)?;
    let readable_roles: HashMap<Uuid, _> = roles
      .into_iter()
      .filter(|(_, role)| role.can(DocAction::Read))
      .collect();
    rows.retain(|row| readable_roles.contains_key(&row.doc_id));

    // Resolve canonical tags outside metadata cache (mirrors GraphQL `documentMetadataIndex`).
    let mut tag_assignments: HashMap<String, Vec<Uuid>> = if let Some(tag_service) = self.state.workspace_tag_service()
    {
      let keys: Vec<DocumentKey> = rows
        .iter()
        .filter_map(|row| DocumentKey::parse(row.external_id.clone()).ok())
        .collect();
      if keys.is_empty() {
        HashMap::new()
      } else {
        tag_service
          .assignments_for_readable_index(req.workspace_id, &keys)
          .await
          .unwrap_or_default()
          .into_iter()
          .map(|entry| (entry.external_id, entry.tag_ids))
          .collect()
      }
    } else {
      HashMap::new()
    };

    // Apply structured filters.
    rows.retain(|row| {
      if !req.doc_kinds.is_empty() && !req.doc_kinds.contains(&row.doc_kind) {
        return false;
      }
      if let Some(editor_kind) = req.editor_kind
        && row.editor_kind != editor_kind
      {
        return false;
      }
      if let Some(is_workbook) = req.is_workbook
        && (row.editor_kind == myoxus_domain::entities::DocEditorKind::Workbook) != is_workbook
      {
        return false;
      }
      if let Some(is_template) = req.is_template
        && row.is_template != is_template
      {
        return false;
      }
      if let Some(mode) = req.primary_mode.as_deref()
        && row.primary_mode.as_deref() != Some(mode)
      {
        return false;
      }
      if !req.document_type_ids.is_empty()
        && !row
          .document_type_id
          .is_some_and(|id| req.document_type_ids.contains(&id))
      {
        return false;
      }
      if !req.status_ids.is_empty() && !row.status_id.is_some_and(|id| req.status_ids.contains(&id)) {
        return false;
      }
      if !req.classification_ids.is_empty()
        && !row
          .classification_id
          .is_some_and(|id| req.classification_ids.contains(&id))
      {
        return false;
      }
      if !req.tag_ids.is_empty() {
        let doc_tags = tag_assignments.get(&row.external_id);
        let has_all = req
          .tag_ids
          .iter()
          .all(|wanted| doc_tags.is_some_and(|assigned| assigned.contains(wanted)));
        if !has_all {
          return false;
        }
      }
      if let Some(before) = req.review_due_before
        && !row.review_due_at.is_some_and(|ts| ts <= before)
      {
        return false;
      }
      if let Some(after) = req.review_due_after
        && !row.review_due_at.is_some_and(|ts| ts >= after)
      {
        return false;
      }
      if let Some(before) = req.valid_until_before
        && !row.valid_until.is_some_and(|ts| ts <= before)
      {
        return false;
      }
      if let Some(after) = req.valid_until_after
        && !row.valid_until.is_some_and(|ts| ts >= after)
      {
        return false;
      }
      true
    });

    // Deterministic order by external_id for stable cursor pagination.
    rows.sort_by(|a, b| a.external_id.cmp(&b.external_id).then_with(|| a.doc_id.cmp(&b.doc_id)));

    let total_matched = rows.len();
    let page_rows: Vec<_> = rows.into_iter().skip(offset).take(req.limit).collect();
    let consumed_end = offset + page_rows.len();
    let exhausted = consumed_end >= total_matched;
    let next_cursor = (!exhausted).then(|| {
      sign_phase4_cursor(
        METADATA_INDEX_CURSOR_DOMAIN,
        req.user_id,
        req.workspace_id,
        &fingerprint,
        consumed_end,
        self.signing_key(),
      )
    });

    // Hydrate titles, labels, and responsible display names for only the returned page.
    let page_ids: Vec<Uuid> = page_rows.iter().map(|row| row.doc_id).collect();
    let titles: HashMap<Uuid, String> = self
      .state
      .doc()
      .get_metadata_batch(&page_ids)
      .await
      .unwrap_or_default()
      .into_iter()
      .map(|(id, doc)| (id, doc.title))
      .collect();
    let labels = policy_service
      .metadata_index_labels(&page_rows)
      .await
      .unwrap_or_default();
    let responsible_names = responsible_identity_labels(self.state.auth().store.as_ref(), &page_rows)
      .await
      .unwrap_or_default();

    let items = page_rows
      .into_iter()
      .map(|row| {
        let can_publish = readable_roles
          .get(&row.doc_id)
          .is_some_and(|role| role.can(DocAction::Publish));
        let lbl = labels.get(&row.doc_id);
        let tag_ids = tag_assignments.remove(&row.external_id).unwrap_or_default();
        let responsible_name = row
          .responsible_user_id
          .and_then(|id| responsible_names.get(&id))
          .cloned();
        McpMetadataIndexEntry {
          external_id: row.external_id,
          title: titles.get(&row.doc_id).cloned().unwrap_or_default(),
          doc_kind: row.doc_kind.as_str().to_string(),
          editor_kind: Some(row.editor_kind.as_str().to_string()),
          is_workbook: row.editor_kind == myoxus_domain::entities::DocEditorKind::Workbook,
          is_template: row.is_template,
          primary_mode: row.primary_mode,
          document_type_id: row.document_type_id,
          document_type_label: lbl.and_then(|l| l.document_type_label.clone()),
          status_id: row.status_id,
          status_label: lbl.and_then(|l| l.status_label.clone()),
          classification_id: row.classification_id,
          classification_label: lbl.and_then(|l| l.classification_label.clone()),
          responsible_user_id: row.responsible_user_id,
          responsible_name,
          review_due_at: row.review_due_at,
          valid_until: row.valid_until,
          journal_date: row.journal_date,
          current_version_id: row.current_version_id,
          version_label: lbl.and_then(|l| l.version_label.clone()),
          dirty_since_current_version: row.dirty_since_current_version,
          tag_ids,
          can_publish,
        }
      })
      .collect();

    Ok(McpMetadataIndexQueryResult {
      workspace_id: req.workspace_id,
      items,
      total_matched,
      next_cursor,
      exhausted,
    })
  }

  #[instrument(skip_all, fields(user_id = %req.user_id, workspace_id = %req.workspace_id))]
  async fn rag_context_match(&self, req: McpRagContextMatchRequest) -> McpPhase4Result<McpRagContextMatchResult> {
    self.assert_workspace_read(req.user_id, req.workspace_id).await?;
    let copilot_cfg = self.state.effective_copilot_config().await;
    let cfg = &copilot_cfg.embedding;
    let configured = cfg.endpoint.as_deref().is_some_and(|v| !v.trim().is_empty());

    let Some(embedding_repo) = self.state.copilot_embedding_repo() else {
      return Ok(McpRagContextMatchResult {
        workspace_id: req.workspace_id,
        embedding_status: McpRagEmbeddingStatus {
          configured,
          model: cfg.model.clone(),
          dimensions: cfg.dimensions,
          total_docs: 0,
          embedded_docs: 0,
          processing: false,
          failed: false,
          available: false,
          unavailable_reason: Some("embedding_repository_not_configured".to_string()),
        },
        docs: Vec::new(),
        files: Vec::new(),
      });
    };

    let index = embedding_repo
      .workspace_index_status(req.workspace_id, &cfg.model, cfg.dimensions)
      .await
      .map_err(|err| McpPhase4Error::Internal(format!("embedding index status failed: {err}")))?;

    // Validate explicit doc scope up front with strict live ACL checks.
    let mut scoped_doc_ids = Vec::with_capacity(req.doc_external_ids.len());
    for ext_id in &req.doc_external_ids {
      let key = DocumentKey::parse(ext_id.clone()).map_err(McpPhase4Error::InvalidInput)?;
      let doc_id = self
        .state
        .doc()
        .resolve_document_key(req.workspace_id, DocSpaceKind::Workspace, &key)
        .await
        .map_err(map_auth_err)?
        .ok_or_else(|| McpPhase4Error::NotFound(format!("document '{ext_id}' not found")))?;
      self
        .assert_doc_action(req.user_id, req.workspace_id, doc_id, DocAction::Read)
        .await?;
      scoped_doc_ids.push(doc_id);
    }

    if req.include_files {
      self
        .state
        .permission_service()
        .assert(
          &WorkspaceResource {
            user_id: req.user_id,
            workspace_id: req.workspace_id,
          },
          WorkspaceAction::BlobsRead,
        )
        .await
        .map_err(|_| McpPhase4Error::Forbidden("Permission denied: workspace BlobsRead required".to_string()))?;
    }

    if !configured {
      return Ok(McpRagContextMatchResult {
        workspace_id: req.workspace_id,
        embedding_status: McpRagEmbeddingStatus {
          configured: false,
          model: cfg.model.clone(),
          dimensions: cfg.dimensions,
          total_docs: index.total,
          embedded_docs: index.embedded,
          processing: index.processing,
          failed: index.failed,
          available: false,
          unavailable_reason: Some("embedding_provider_not_configured".to_string()),
        },
        docs: Vec::new(),
        files: Vec::new(),
      });
    }

    let want_docs = req.include_docs && index.embedded > 0;
    let want_files = req.include_files && !req.file_ids.is_empty();
    if !want_docs && !want_files {
      return Ok(McpRagContextMatchResult {
        workspace_id: req.workspace_id,
        embedding_status: McpRagEmbeddingStatus {
          configured: true,
          model: cfg.model.clone(),
          dimensions: cfg.dimensions,
          total_docs: index.total,
          embedded_docs: index.embedded,
          processing: index.processing,
          failed: index.failed,
          available: false,
          unavailable_reason: Some(if index.embedded == 0 {
            "no_indexed_embeddings".to_string()
          } else {
            "no_eligible_sources_selected".to_string()
          }),
        },
        docs: Vec::new(),
        files: Vec::new(),
      });
    }

    let query_vector = match self.state.embed_copilot_query(&req.query).await {
      Ok(vec) => vec,
      Err(err) => {
        warn!(workspace_id = %req.workspace_id, error = %err, "rag_context_match query embedding failed");
        return Ok(McpRagContextMatchResult {
          workspace_id: req.workspace_id,
          embedding_status: McpRagEmbeddingStatus {
            configured: true,
            model: cfg.model.clone(),
            dimensions: cfg.dimensions,
            total_docs: index.total,
            embedded_docs: index.embedded,
            processing: index.processing,
            failed: index.failed,
            available: false,
            unavailable_reason: Some("embedding_query_failed".to_string()),
          },
          docs: Vec::new(),
          files: Vec::new(),
        });
      }
    };

    let mut matched_docs = Vec::new();
    if want_docs {
      let ignored: HashSet<Uuid> = self
        .state
        .copilot()
        .get_workspace_state(req.workspace_id)
        .await
        .ok()
        .flatten()
        .map(|ws| ws.ignored_doc_ids.into_iter().collect())
        .unwrap_or_default();
      let scoped_set: HashSet<Uuid> = scoped_doc_ids.iter().copied().collect();
      // Over-fetch slightly so ACL filtering does not prematurely starve the requested limit.
      let fetch_limit = (req.limit.saturating_mul(2)).clamp(req.limit, 100);
      let rows = embedding_repo
        .similarity_search_workspace_docs(
          req.workspace_id,
          &query_vector,
          fetch_limit,
          req.threshold,
          &cfg.model,
          &scoped_doc_ids,
        )
        .await
        .map_err(|err| McpPhase4Error::Internal(format!("embedding doc query failed: {err}")))?;

      let candidate_ids: Vec<Uuid> = rows.iter().map(|r| r.doc_id).collect();
      let readable = self
        .state
        .permission_service()
        .readable_doc_ids(req.user_id, req.workspace_id, &candidate_ids)
        .await
        .map_err(map_auth_err)?;
      let meta_map = self
        .state
        .doc()
        .get_metadata_batch(&candidate_ids)
        .await
        .map_err(map_auth_err)?;

      for row in rows {
        if matched_docs.len() >= req.limit as usize {
          break;
        }
        if ignored.contains(&row.doc_id)
          || (!scoped_set.is_empty() && !scoped_set.contains(&row.doc_id))
          || !readable.contains(&row.doc_id)
        {
          continue;
        }
        let Some(meta) = meta_map.get(&row.doc_id).filter(|m| {
          m.workspace_id == Some(req.workspace_id)
            && m.deleted_at.is_none()
            && !m.blocked
            && !m.is_workspace_root
            && m.doc_kind != DocKind::System
        }) else {
          continue;
        };
        matched_docs.push(McpRagDocMatch {
          external_id: meta.external_id.clone(),
          title: meta.title.clone(),
          chunk: row.chunk,
          content: row.content,
          score: row.distance,
        });
      }
    }

    let mut matched_files = Vec::new();
    if want_files {
      let has_files = embedding_repo
        .has_indexed_file_sources(req.workspace_id, &cfg.model, cfg.dimensions, &req.file_ids)
        .await
        .unwrap_or(false);
      if has_files {
        let rows = embedding_repo
          .similarity_search_workspace_files(
            req.workspace_id,
            &query_vector,
            req.limit,
            req.threshold,
            &cfg.model,
            &req.file_ids,
          )
          .await
          .map_err(|err| McpPhase4Error::Internal(format!("embedding file query failed: {err}")))?;
        for row in rows {
          matched_files.push(McpRagFileMatch {
            file_id: row.file_id,
            blob_id: row.blob_id,
            name: row.name,
            mime_type: row.mime_type,
            chunk: row.chunk,
            content: row.content,
            score: row.distance,
          });
        }
      }
    }

    Ok(McpRagContextMatchResult {
      workspace_id: req.workspace_id,
      embedding_status: McpRagEmbeddingStatus {
        configured: true,
        model: cfg.model.clone(),
        dimensions: cfg.dimensions,
        total_docs: index.total,
        embedded_docs: index.embedded,
        processing: index.processing,
        failed: index.failed,
        available: true,
        unavailable_reason: None,
      },
      docs: matched_docs,
      files: matched_files,
    })
  }

  #[instrument(skip_all, fields(%user_id, %workspace_id, %target_doc_id, limit))]
  async fn unlinked_mentions(
    &self,
    user_id: Uuid,
    workspace_id: Uuid,
    target_doc_id: Uuid,
    limit: usize,
  ) -> McpPhase4Result<McpUnlinkedMentionsResult> {
    self.assert_workspace_read(user_id, workspace_id).await?;
    self
      .assert_doc_action(user_id, workspace_id, target_doc_id, DocAction::Read)
      .await?;

    let target_doc = self
      .state
      .doc()
      .get_metadata(target_doc_id)
      .await
      .map_err(map_auth_err)?
      .filter(|doc| {
        doc.workspace_id == Some(workspace_id)
          && doc.deleted_at.is_none()
          && !doc.blocked
          && !doc.is_workspace_root
          && doc.doc_kind != DocKind::System
      })
      .ok_or_else(|| McpPhase4Error::NotFound("document not found".to_string()))?;

    let aliases = extract_aliases_from_meta(&target_doc.meta);
    let terms = collect_mention_terms(&target_doc.title, &aliases);
    if terms.is_empty() {
      return Ok(McpUnlinkedMentionsResult {
        workspace_id,
        target_external_id: target_doc.external_id,
        terms_searched: Vec::new(),
        mentions: Vec::new(),
      });
    }

    let Some(search_repo) = self.state.search_repository() else {
      return Err(McpPhase4Error::Unavailable(
        "Search repository is not configured on this server".to_string(),
      ));
    };

    let mut already_linked = HashSet::<Uuid>::from([target_doc_id]);
    if let Some(graph_service) = self.state.document_graph_service()
      && let Ok(links) = graph_service
        .read_document_links(
          user_id,
          workspace_id,
          target_doc_id,
          DocumentGraphDirection::Incoming,
          DocumentGraphPage { first: 250, offset: 0 },
          false,
        )
        .await
    {
      for edge in links.edges {
        already_linked.insert(edge.source_doc_id);
      }
    }

    let candidates = search_repo
      .search_plain_text_any_terms(workspace_id, target_doc_id, &terms, 120)
      .await
      .map_err(|err| McpPhase4Error::Internal(format!("unlinked mention search failed: {err}")))?;

    let unlinked_candidates: Vec<_> = candidates
      .into_iter()
      .filter(|doc| !already_linked.contains(&doc.doc_id))
      .collect();
    if unlinked_candidates.is_empty() {
      return Ok(McpUnlinkedMentionsResult {
        workspace_id,
        target_external_id: target_doc.external_id,
        terms_searched: terms,
        mentions: Vec::new(),
      });
    }

    let candidate_ids: Vec<Uuid> = unlinked_candidates.iter().map(|doc| doc.doc_id).collect();
    let readable = self
      .state
      .permission_service()
      .readable_doc_ids(user_id, workspace_id, &candidate_ids)
      .await
      .map_err(map_auth_err)?;
    let metadata = self
      .state
      .doc()
      .get_metadata_batch(&candidate_ids)
      .await
      .map_err(map_auth_err)?;

    let mut hits: Vec<(usize, DateTime<Utc>, McpUnlinkedMentionItem)> = Vec::new();
    for candidate in unlinked_candidates {
      if !readable.contains(&candidate.doc_id) {
        continue;
      }
      let Some(meta) = metadata.get(&candidate.doc_id).filter(|meta| {
        meta.workspace_id == Some(workspace_id)
          && meta.deleted_at.is_none()
          && !meta.blocked
          && !meta.is_workspace_root
          && meta.doc_kind != DocKind::System
      }) else {
        continue;
      };
      let Some((matched_term, snippet, match_count)) = find_unlinked_mention_in_text(&candidate.plain_text, &terms)
      else {
        continue;
      };
      let source_title = if candidate.title.trim().is_empty() {
        meta.title.clone()
      } else {
        candidate.title
      };
      hits.push((
        match_count,
        meta.updated_at,
        McpUnlinkedMentionItem {
          source_external_id: meta.external_id.clone(),
          source_title,
          matched_term,
          snippet,
          match_count: match_count.min(i32::MAX as usize) as i32,
          updated_at: meta.updated_at,
        },
      ));
    }

    hits.sort_by(|a, b| {
      b.0
        .cmp(&a.0)
        .then_with(|| b.1.cmp(&a.1))
        .then_with(|| a.2.source_external_id.cmp(&b.2.source_external_id))
    });
    let mentions = hits.into_iter().take(limit.clamp(1, 50)).map(|(_, _, m)| m).collect();

    Ok(McpUnlinkedMentionsResult {
      workspace_id,
      target_external_id: target_doc.external_id,
      terms_searched: terms,
      mentions,
    })
  }

  #[instrument(skip_all, fields(%user_id, %workspace_id))]
  async fn metadata_catalog(&self, user_id: Uuid, workspace_id: Uuid) -> McpPhase4Result<McpMetadataCatalogResult> {
    self.assert_workspace_read(user_id, workspace_id).await?;
    let repo = self.policy_repo()?;

    let document_types = repo
      .list_document_types()
      .await
      .map_err(map_repo_err)?
      .into_iter()
      .map(McpCatalogDocumentType::from)
      .collect();
    let raw_schemas = repo.list_status_schemas().await.map_err(map_repo_err)?;
    let mut status_values = Vec::new();
    let mut status_transitions = Vec::new();
    for schema in &raw_schemas {
      let values = repo.list_status_values(&schema.key).await.map_err(map_repo_err)?;
      let mut schema_statuses: HashMap<Uuid, McpMetadataCatalogStatusValue> = HashMap::with_capacity(values.len());
      for value in values {
        let projected = McpMetadataCatalogStatusValue::from_domain(schema.key.clone(), value);
        schema_statuses.insert(projected.id, projected.clone());
        status_values.push(projected);
      }
      let transitions = repo.list_status_transitions(&schema.key).await.map_err(map_repo_err)?;
      for transition in transitions {
        if let (Some(from_status), Some(to_status)) = (
          schema_statuses.get(&transition.from_status_id),
          schema_statuses.get(&transition.to_status_id),
        ) {
          status_transitions.push(McpMetadataCatalogStatusTransition::from_domain(
            from_status,
            to_status,
            transition,
          ));
        }
      }
    }
    let status_schemas = raw_schemas.into_iter().map(McpCatalogStatusSchema::from).collect();
    let field_definitions = repo
      .list_metadata_field_definitions()
      .await
      .map_err(map_repo_err)?
      .into_iter()
      .map(McpCatalogFieldDefinition::from)
      .collect();

    let mut value_definitions = Vec::new();
    for field_key in VALUE_DEFINITION_FIELD_KEYS {
      let values = repo
        .list_metadata_value_definitions(field_key)
        .await
        .map_err(map_repo_err)?;
      value_definitions.extend(values.into_iter().map(McpCatalogValueDefinition::from));
    }

    let workspace_document_settings = repo
      .get_workspace_settings(workspace_id)
      .await
      .map_err(map_repo_err)?
      .map(McpCatalogWorkspaceDocumentSettings::from);

    Ok(McpMetadataCatalogResult {
      workspace_id,
      document_types,
      status_schemas,
      status_values,
      status_transitions,
      field_definitions,
      value_definitions,
      workspace_document_settings,
    })
  }

  #[instrument(skip_all, fields(%user_id, %workspace_id, %doc_id))]
  async fn custom_properties_get(
    &self,
    user_id: Uuid,
    workspace_id: Uuid,
    doc_id: Uuid,
  ) -> McpPhase4Result<McpCustomPropertiesResult> {
    self.assert_workspace_read(user_id, workspace_id).await?;
    self
      .assert_doc_action(user_id, workspace_id, doc_id, DocAction::Read)
      .await?;

    let doc = self
      .state
      .doc()
      .get_metadata(doc_id)
      .await
      .map_err(map_auth_err)?
      .filter(|doc| {
        doc.workspace_id == Some(workspace_id)
          && doc.deleted_at.is_none()
          && !doc.blocked
          && !doc.is_workspace_root
          && doc.doc_kind != DocKind::System
      })
      .ok_or_else(|| McpPhase4Error::NotFound("document not found".to_string()))?;

    let (aliases, properties) = extract_custom_properties_from_meta(&doc.meta);
    let okf_declarations = read_imported_okf_declarations(&doc.meta);

    Ok(McpCustomPropertiesResult {
      external_id: doc.external_id,
      aliases,
      properties,
      okf_declarations,
      updated_at: doc.updated_at,
    })
  }

  #[instrument(skip_all, fields(user_id = %req.user_id, workspace_id = %req.workspace_id, doc_id = %req.doc_id))]
  async fn custom_properties_update(
    &self,
    req: McpCustomPropertiesUpdateRequest,
  ) -> McpPhase4Result<McpCustomPropertiesResult> {
    self.assert_workspace_read(req.user_id, req.workspace_id).await?;
    self
      .assert_doc_action(req.user_id, req.workspace_id, req.doc_id, DocAction::PropertiesUpdate)
      .await?;

    if req.aliases.is_none() && req.properties.is_none() && req.okf_declarations.is_none() {
      return Err(McpPhase4Error::InvalidInput(
        "at least one of aliases, properties, or okf_declarations must be provided".to_string(),
      ));
    }

    if let Some(okf_patch) = req.okf_declarations.as_ref() {
      validate_okf_declarations_patch(okf_patch)?;
    }

    let pool = self
      .state
      .metrics_pool()
      .ok_or_else(|| McpPhase4Error::Unavailable("Database persistence is unavailable".to_string()))?;

    // Actor-aware field policy gates (`LRN-20260525-METADATA-POLICY-MUST-BE-ACTOR-AWARE-SERVER-SIDE`)
    // when OKF declarations touch governed metadata mirrors.
    if let Some(okf_patch) = req.okf_declarations.as_ref() {
      if okf_patch.contains_key("type") || req.replace_okf_declarations {
        self
          .assert_actor_metadata_field_gate(&pool, req.doc_id, req.workspace_id, req.user_id, "documentType")
          .await?;
      }
      if okf_patch.contains_key("stale_after") || req.replace_okf_declarations {
        self
          .assert_actor_metadata_field_gate(&pool, req.doc_id, req.workspace_id, req.user_id, "reviewDueAt")
          .await?;
      }
    }

    let mut tx = pool
      .begin()
      .await
      .map_err(|err| McpPhase4Error::Internal(format!("transaction begin failed: {err}")))?;
    let row = sqlx::query(
      r#"
      SELECT COALESCE(external_id, id::text) AS external_id,
             meta,
             doc_kind,
             status_source
      FROM docs
      WHERE workspace_id = $1
        AND id = $2
        AND deleted_at IS NULL
        AND NOT blocked
        AND NOT is_workspace_root
      FOR UPDATE
      "#,
    )
    .bind(req.workspace_id)
    .bind(req.doc_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|err| McpPhase4Error::Internal(format!("load document failed: {err}")))?
    .ok_or_else(|| McpPhase4Error::NotFound("document not found".to_string()))?;

    let doc_kind = DocKind::from_storage(row.get::<String, _>("doc_kind").as_str());
    if doc_kind == DocKind::System {
      return Err(McpPhase4Error::NotFound("document not found".to_string()));
    }
    if !doc_kind.allows_business_metadata_patch() {
      return Err(McpPhase4Error::Forbidden(format!(
        "document kind '{}' does not allow custom property or metadata edits",
        doc_kind.as_str()
      )));
    }

    let status_source: Option<String> = row.get("status_source");
    if let Some(okf_patch) = req.okf_declarations.as_ref()
      && okf_patch.contains_key("status")
      && status_source.as_deref() == Some("document")
    {
      return Err(McpPhase4Error::Forbidden(
        "document has an explicit native governance status; use doc_metadata_transition instead of editing okf.status"
          .to_string(),
      ));
    }

    let external_id: String = row.get("external_id");
    let existing_meta: Value = row.get("meta");
    let (existing_aliases, existing_props) = extract_custom_properties_from_meta(&existing_meta);

    let next_aliases_raw = req.aliases.unwrap_or(existing_aliases);
    let next_props_raw = req.properties.unwrap_or(existing_props);
    let (normalized_aliases, normalized_props) =
      validate_and_normalize_custom_properties(&next_aliases_raw, &next_props_raw).map_err(map_auth_err)?;

    let mut updated_meta = apply_custom_properties_to_meta(&existing_meta, &normalized_aliases, &normalized_props);
    if let Some(okf_patch) = req.okf_declarations.as_ref() {
      updated_meta = merge_okf_declarations_into_meta(&updated_meta, okf_patch, req.replace_okf_declarations)?;
    }

    let updated_at: DateTime<Utc> = sqlx::query_scalar(
      r#"
      UPDATE docs
      SET meta = $3, updated_at = now()
      WHERE workspace_id = $1 AND id = $2
      RETURNING updated_at
      "#,
    )
    .bind(req.workspace_id)
    .bind(req.doc_id)
    .bind(&updated_meta)
    .fetch_one(&mut *tx)
    .await
    .map_err(|err| McpPhase4Error::Internal(format!("persist custom properties failed: {err}")))?;

    tx.commit()
      .await
      .map_err(|err| McpPhase4Error::Internal(format!("commit custom properties failed: {err}")))?;

    let okf_declarations = read_imported_okf_declarations(&updated_meta);
    Ok(McpCustomPropertiesResult {
      external_id,
      aliases: normalized_aliases,
      properties: normalized_props,
      okf_declarations,
      updated_at,
    })
  }

  #[instrument(skip_all, fields(%user_id, %workspace_id, %doc_id))]
  async fn review_planning_get(
    &self,
    user_id: Uuid,
    workspace_id: Uuid,
    doc_id: Uuid,
  ) -> McpPhase4Result<ReviewPlanningView> {
    self.assert_workspace_read(user_id, workspace_id).await?;
    self
      .assert_doc_action(user_id, workspace_id, doc_id, DocAction::Read)
      .await?;
    let service = self.metadata_service()?;
    service
      .review_planning(doc_id, workspace_id)
      .await
      .map_err(map_metadata_service_err)
  }

  #[instrument(skip_all, fields(%user_id, %workspace_id, %doc_id, enabled, expected_metadata_revision))]
  async fn review_planning_configure(
    &self,
    user_id: Uuid,
    workspace_id: Uuid,
    doc_id: Uuid,
    enabled: bool,
    expected_metadata_revision: i64,
    options: myoxus_application::document_metadata::review::ReviewPlanningConfigInput,
  ) -> McpPhase4Result<ReviewPlanningView> {
    self.assert_workspace_read(user_id, workspace_id).await?;
    self
      .assert_doc_action(user_id, workspace_id, doc_id, DocAction::PropertiesUpdate)
      .await?;
    if expected_metadata_revision < 0 {
      return Err(McpPhase4Error::InvalidInput(
        "expected_metadata_revision must be >= 0".to_string(),
      ));
    }
    let service = self.metadata_service()?;
    service
      .configure_review_planning_with_options(
        doc_id,
        workspace_id,
        user_id,
        expected_metadata_revision,
        enabled,
        options,
      )
      .await
      .map_err(map_metadata_service_err)
  }

  #[instrument(skip_all, fields(user_id = %req.user_id, workspace_id = %req.workspace_id))]
  async fn okf_bundle_validate(&self, req: McpOkfBundleValidateRequest) -> McpPhase4Result<McpOkfBundleValidateResult> {
    self.assert_workspace_read(req.user_id, req.workspace_id).await?;
    let okf_service = self
      .state
      .okf_bundle_export_service()
      .ok_or_else(|| McpPhase4Error::Unavailable("OKF bundle export service is not configured".to_string()))?;

    let preview = okf_service
      .preview(
        req.user_id,
        req.workspace_id,
        OkfBundleExportRequest {
          scope: req.scope.clone(),
          include_log: req.include_log,
          include_lifecycle_fallback: req.include_lifecycle_fallback,
          license: None,
          description: None,
        },
      )
      .await
      .map_err(map_workspace_export_err)?;

    // Build stale/deprecated/unverified concept inventory over the authorized scope.
    let (scoped_docs, _) = self
      .collect_scoped_content_docs(req.user_id, req.workspace_id, &req.scope)
      .await?;
    let metadata_service = self.state.document_metadata_service();

    let mut stale = Vec::new();
    let mut deprecated = Vec::new();
    let mut unverified = Vec::new();
    let mut stale_count = 0usize;
    let mut deprecated_count = 0usize;
    let mut unverified_count = 0usize;
    let mut truncated = false;

    for doc in &scoped_docs {
      let okf_decl = read_imported_okf_declarations(&doc.meta);
      let imported_status = okf_decl
        .get("status")
        .and_then(Value::as_str)
        .filter(|s| matches!(*s, "draft" | "stable" | "deprecated"));
      let mut status = imported_status.unwrap_or("stable").to_string();
      let mut stale_after_date = okf_decl
        .get("stale_after")
        .and_then(Value::as_str)
        .and_then(parse_okf_stale_after_date);
      let mut stale_after_raw = okf_decl.get("stale_after").and_then(Value::as_str).map(str::to_owned);

      if let Some(meta_svc) = metadata_service.as_ref()
        && let Ok(projection) = meta_svc
          .get_projection(doc.id, req.workspace_id, DocumentMetadataProjectionMode::MyoxusNative)
          .await
      {
        let status_field = projection.fields.iter().find(|f| f.key == "status");
        let explicit_status =
          status_field.is_some_and(|f| f.source == myoxus_domain::entities::DocumentMetadataSource::Document);
        let mapping = status_field
          .and_then(|f| f.text_value.as_deref())
          .and_then(|v| serde_json::from_value::<DocumentOkfStatus>(Value::String(v.to_string())).ok())
          .map(DocumentOkfStatus::as_str);
        let resolved_status = if explicit_status {
          mapping.or(imported_status)
        } else {
          imported_status.or(mapping)
        }
        .unwrap_or("stable");
        status = resolved_status.to_string();
        let native_deadline = projection
          .fields
          .iter()
          .filter(|field| matches!(field.key.as_str(), "reviewDueAt" | "validUntil"))
          .filter_map(|field| field.timestamp_value)
          .min();
        if let Some(ts) = native_deadline {
          stale_after_date = Some(ts.date_naive());
          stale_after_raw = Some(ts.to_rfc3339());
        }
      }

      let last_verified_at = latest_valid_okf_verification(&okf_decl);
      let entry = McpOkfConceptInventoryEntry {
        external_id: doc.external_id.clone(),
        title: doc.title.clone(),
        status: status.clone(),
        stale_after: stale_after_raw,
        last_verified_at: last_verified_at.clone(),
      };

      if stale_after_date.is_some_and(|due| due < req.reference_date) {
        stale_count += 1;
        if stale.len() < MAX_CONCEPT_INVENTORY_ITEMS_PER_BUCKET {
          stale.push(entry.clone());
        } else {
          truncated = true;
        }
      }
      if status == "deprecated" {
        deprecated_count += 1;
        if deprecated.len() < MAX_CONCEPT_INVENTORY_ITEMS_PER_BUCKET {
          deprecated.push(entry.clone());
        } else {
          truncated = true;
        }
      }
      if last_verified_at.is_none() {
        unverified_count += 1;
        if unverified.len() < MAX_CONCEPT_INVENTORY_ITEMS_PER_BUCKET {
          unverified.push(entry);
        } else {
          truncated = true;
        }
      }
    }

    let valid = preview.validation.error_count == 0;
    let clean = valid && preview.validation.warning_count == 0;
    let conformance_status = if clean {
      "clean"
    } else if valid {
      "valid_with_warnings"
    } else {
      "invalid"
    }
    .to_string();

    Ok(McpOkfBundleValidateResult {
      workspace_id: preview.workspace_id,
      scope: preview.scope,
      scope_title: preview.scope_title,
      filename: preview.filename,
      conformance_status,
      valid,
      clean,
      document_count: preview.document_count,
      overview_count: preview.overview_count,
      folder_count: preview.folder_count,
      asset_count: preview.asset_count,
      external_link_count: preview.external_link_count,
      estimated_uncompressed_bytes: preview.estimated_uncompressed_bytes,
      validation: preview.validation,
      concept_inventory: McpOkfConceptInventory {
        reference_date: req.reference_date.format("%Y-%m-%d").to_string(),
        total_concepts: scoped_docs.len(),
        stale_count,
        deprecated_count,
        unverified_count,
        truncated,
        stale,
        deprecated,
        unverified,
      },
    })
  }

  #[instrument(skip_all, fields(user_id = %req.user_id, workspace_id = %req.workspace_id, inline = req.inline_base64))]
  async fn okf_bundle_export(&self, req: McpOkfBundleExportRequest) -> McpPhase4Result<McpOkfBundleExportResult> {
    self.assert_workspace_read(req.user_id, req.workspace_id).await?;
    let okf_service = self
      .state
      .okf_bundle_export_service()
      .ok_or_else(|| McpPhase4Error::Unavailable("OKF bundle export service is not configured".to_string()))?;

    let folder_id_for_body = match &req.scope {
      ExportScope::Workspace => None,
      ExportScope::Folder { folder_id } => Some(folder_id.clone()),
    };

    let artifact = okf_service
      .export(
        req.user_id,
        req.workspace_id,
        OkfBundleExportRequest {
          scope: req.scope.clone(),
          include_log: req.include_log,
          include_lifecycle_fallback: req.include_lifecycle_fallback,
          license: req.license.clone(),
          description: req.description.clone(),
        },
      )
      .await
      .map_err(map_workspace_export_err)?;

    let size_bytes = artifact.archive.size_bytes;
    let inline_cap = req.max_inline_bytes.min(MCP_INLINE_BASE64_MAX_BYTES) as u64;
    let capture_inline_bytes = req.inline_base64 && size_bytes <= inline_cap;

    // Stream temp file in chunks to compute SHA-256 without unbounded allocation;
    // only buffer bytes when inline_base64 is requested and within the 2 MiB ceiling.
    let (sha256, inline_bytes) = tokio::task::spawn_blocking(move || -> Result<(String, Option<Vec<u8>>), String> {
      use std::io::{Read, Seek, SeekFrom};
      let mut file = artifact.archive.file;
      file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
      let mut hasher = Sha256::new();
      let mut buffered = capture_inline_bytes.then(|| Vec::with_capacity(size_bytes as usize));
      let mut chunk = [0_u8; 64 * 1024];
      loop {
        let read = file.read(&mut chunk).map_err(|e| e.to_string())?;
        if read == 0 {
          break;
        }
        hasher.update(&chunk[..read]);
        if let Some(buf) = buffered.as_mut() {
          buf.extend_from_slice(&chunk[..read]);
        }
      }
      Ok((hex::encode(hasher.finalize()), buffered))
    })
    .await
    .map_err(|err| McpPhase4Error::Internal(format!("archive digest task failed: {err}")))?
    .map_err(|err| McpPhase4Error::Internal(format!("archive digest read failed: {err}")))?;

    let data_base64 = inline_bytes.map(|bytes| BASE64.encode(bytes));
    let inline_base64_omitted = req.inline_base64 && data_base64.is_none();

    let mut download_request_body = serde_json::Map::new();
    if let Some(folder_id) = folder_id_for_body {
      download_request_body.insert("folderId".to_string(), json!(folder_id));
    }
    download_request_body.insert("includeLog".to_string(), json!(req.include_log));
    download_request_body.insert(
      "includeLifecycleFallback".to_string(),
      json!(req.include_lifecycle_fallback),
    );
    if let Some(license) = req.license {
      download_request_body.insert("license".to_string(), json!(license));
    }
    if let Some(description) = req.description {
      download_request_body.insert("description".to_string(), json!(description));
    }

    Ok(McpOkfBundleExportResult {
      workspace_id: artifact.summary.workspace_id,
      scope: artifact.summary.scope,
      filename: artifact.filename,
      mime_type: "application/zip".to_string(),
      size_bytes,
      sha256,
      document_count: artifact.summary.document_count,
      overview_count: artifact.summary.overview_count,
      folder_count: artifact.summary.folder_count,
      asset_count: artifact.summary.asset_count,
      include_log: artifact.summary.include_log,
      validation: artifact.summary.validation,
      download_path: format!("/api/workspaces/{}/export/okf-bundle", req.workspace_id),
      download_method: "POST".to_string(),
      download_request_body: Value::Object(download_request_body),
      data_base64,
      inline_base64_omitted,
    })
  }

  #[instrument(skip_all, fields(user_id = %req.user_id, workspace_id = %req.workspace_id, dry_run = req.dry_run))]
  async fn okf_bundle_import(&self, req: McpOkfBundleImportRequest) -> McpPhase4Result<McpOkfBundleImportResult> {
    let permissions = self.state.permission_service();
    let ws_resource = WorkspaceResource {
      user_id: req.user_id,
      workspace_id: req.workspace_id,
    };
    permissions
      .assert(&ws_resource, WorkspaceAction::CreateDoc)
      .await
      .map_err(|_| McpPhase4Error::Forbidden("Permission denied: workspace CreateDoc required".to_string()))?;
    permissions
      .assert(&ws_resource, WorkspaceAction::BlobsRead)
      .await
      .map_err(|_| McpPhase4Error::Forbidden("Permission denied: workspace BlobsRead required".to_string()))?;
    if req.placement_mode == myoxus_domain::workspace_import::WorkspaceImportPlacementMode::NewSubfolder
      || req.target_folder_id.is_some()
    {
      permissions
        .assert(&ws_resource, WorkspaceAction::OrganizeUpdate)
        .await
        .map_err(|_| McpPhase4Error::Forbidden("Permission denied: workspace OrganizeUpdate required".to_string()))?;
    }

    let policy = ApiWorkspaceImportPolicyProvider::new(self.state.config.clone(), self.state.config_overrides.clone())
      .current_policy()
      .await;
    let max_archive_bytes = policy.limits.max_upload_bytes.min(MAX_EXISTING_WORKSPACE_IMPORT_BYTES);

    let blob_service = self.state.blob_service();
    let blob_meta = blob_service
      .get_blob_metadata(req.workspace_id, &req.blob_key)
      .await
      .map_err(map_auth_err)?
      .ok_or_else(|| McpPhase4Error::NotFound(format!("blob '{}' not found in workspace", req.blob_key)))?;
    if blob_meta.status != BlobStatus::Completed || blob_meta.size == 0 {
      return Err(McpPhase4Error::InvalidInput(
        "OKF archive blob upload is not completed or is empty".to_string(),
      ));
    }
    if blob_meta.size > max_archive_bytes {
      return Err(McpPhase4Error::TooLarge(format!(
        "OKF archive blob is {} bytes, exceeding maximum import size of {max_archive_bytes} bytes",
        blob_meta.size
      )));
    }
    let blob_read = blob_service
      .get_blob(req.workspace_id, &req.blob_key)
      .await
      .map_err(map_auth_err)?;
    let archive_bytes = blob_read.data;
    if archive_bytes.is_empty() || archive_bytes.len() as u64 > max_archive_bytes {
      return Err(McpPhase4Error::TooLarge(
        "OKF archive blob exceeds maximum import size".to_string(),
      ));
    }

    if req.dry_run {
      let context = self
        .load_okf_preview_context(
          req.user_id,
          req.workspace_id,
          req.target_folder_id.as_deref(),
          req.placement_mode,
        )
        .await?;
      let source_hash = hex::encode(Sha256::digest(&archive_bytes));
      let now = Utc::now();
      let synthetic_record = WorkspaceImportRecord {
        id: Uuid::new_v4(),
        actor_id: req.user_id,
        status: WorkspaceImportStatus::Staged,
        selected_format: "okf_bundle".to_string(),
        target_mode: WorkspaceImportTargetMode::ExistingWorkspace,
        target_folder_id: req.target_folder_id.clone(),
        placement_mode: req.placement_mode,
        staging_object_key: String::new(),
        source_hash,
        source_size_bytes: archive_bytes.len() as i64,
        config_fingerprint: policy.fingerprint(),
        preview: None,
        target_workspace_id: Some(req.workspace_id),
        queued_operation: None,
        progress_stage: None,
        progress_current: 0,
        progress_total: 0,
        cancel_requested: false,
        error_code: None,
        error_message: None,
        created_at: now,
        updated_at: now,
        expires_at: now + Duration::hours(1),
      };
      let limits = policy.limits;
      let actor_id = req.user_id;
      let preview = tokio::task::spawn_blocking(move || {
        let mut temp = tempfile::NamedTempFile::new()
          .map_err(|err| McpPhase4Error::Internal(format!("failed to create temporary archive file: {err}")))?;
        temp
          .write_all(&archive_bytes)
          .and_then(|_| temp.flush())
          .map_err(|err| McpPhase4Error::Internal(format!("failed to write temporary archive file: {err}")))?;
        WorkspaceImportPreviewService::new(limits)
          .preview_staged_with_context(actor_id, &synthetic_record, temp.path(), &context)
          .map_err(|diag| McpPhase4Error::InvalidInput(format!("{}: {}", diag.code.as_str(), diag.message)))
      })
      .await
      .map_err(|err| McpPhase4Error::Internal(format!("OKF preview task failed: {err}")))??;

      return project_okf_import_result(
        req.workspace_id,
        true,
        false,
        None,
        req.target_folder_id,
        req.placement_mode,
        &preview,
      );
    }

    // Applied Mode (a) existing-workspace OKF v0.3 import via the authoritative WorkspaceImportService.
    let import_service = self.build_inline_workspace_import_service()?;
    let upload = import_service
      .create_upload_with_options(
        req.user_id,
        CreateWorkspaceImportUploadOptions {
          selected_format: Some(WorkspaceImportFormat::OkfBundle),
          target_mode: WorkspaceImportTargetMode::ExistingWorkspace,
          target_workspace_id: Some(req.workspace_id),
          target_folder_id: req.target_folder_id.clone(),
          placement_mode: req.placement_mode,
        },
      )
      .await
      .map_err(map_auth_err)?;

    let total_size = archive_bytes.len() as i64;
    let total_hash = hex::encode(Sha256::digest(&archive_bytes));
    for (idx, chunk) in archive_bytes.chunks(WORKSPACE_IMPORT_PART_BYTES).enumerate() {
      let part_number = (idx + 1) as i32;
      let part_hash = hex::encode(Sha256::digest(chunk));
      import_service
        .upload_part(
          req.user_id,
          upload.import_id,
          part_number,
          &part_hash,
          Bytes::copy_from_slice(chunk),
        )
        .await
        .map_err(map_auth_err)?;
    }
    import_service
      .complete_upload(req.user_id, upload.import_id, total_size, &total_hash)
      .await
      .map_err(map_auth_err)?;

    import_service
      .queue_preview(req.user_id, upload.import_id)
      .await
      .map_err(map_auth_err)?;
    let previewed = import_service
      .run_worker_operation(WorkspaceImportWorkerEnvelope {
        import_id: upload.import_id,
        actor_id: req.user_id,
        operation: WorkspaceImportOperation::Preview,
      })
      .await
      .map_err(map_auth_err)?;

    if previewed.status != WorkspaceImportStatus::Previewed {
      let msg = previewed
        .error_message
        .unwrap_or_else(|| "OKF bundle import preview failed".to_string());
      return Err(McpPhase4Error::InvalidInput(msg));
    }

    let stored_preview_val = previewed
      .preview
      .clone()
      .ok_or_else(|| McpPhase4Error::Internal("OKF import preview missing durable payload".to_string()))?;
    let preview: WorkspaceImportPreview = serde_json::from_value(stored_preview_val)
      .map_err(|err| McpPhase4Error::Internal(format!("OKF import preview decode failed: {err}")))?;

    if !preview.apply_allowed {
      let _ = import_service.cancel(req.user_id, upload.import_id).await;
      return project_okf_import_result(
        req.workspace_id,
        false,
        false,
        Some(upload.import_id),
        req.target_folder_id,
        req.placement_mode,
        &preview,
      );
    }

    import_service
      .queue_apply(req.user_id, upload.import_id)
      .await
      .map_err(map_auth_err)?;
    let applied = import_service
      .run_worker_operation(WorkspaceImportWorkerEnvelope {
        import_id: upload.import_id,
        actor_id: req.user_id,
        operation: WorkspaceImportOperation::Apply,
      })
      .await
      .map_err(map_auth_err)?;

    if applied.status != WorkspaceImportStatus::Succeeded {
      let msg = applied
        .error_message
        .unwrap_or_else(|| "OKF bundle import apply failed".to_string());
      return Err(McpPhase4Error::Conflict(msg));
    }

    project_okf_import_result(
      req.workspace_id,
      false,
      true,
      Some(upload.import_id),
      req.target_folder_id,
      req.placement_mode,
      &preview,
    )
  }

  #[instrument(skip_all, fields(user_id = %req.user_id, workspace_id = %req.workspace_id, limit = req.limit))]
  async fn okf_log_read(&self, req: McpOkfLogReadRequest) -> McpPhase4Result<McpOkfLogReadResult> {
    self.assert_workspace_read(req.user_id, req.workspace_id).await?;
    let (docs, rel_paths) = self
      .collect_scoped_content_docs(req.user_id, req.workspace_id, &req.scope)
      .await?;

    let mut log_inputs = Vec::with_capacity(docs.len());
    let mut external_id_by_rel_path: HashMap<String, String> = HashMap::with_capacity(docs.len());
    let mut versions_by_doc = HashMap::new();
    let mut actor_ids = Vec::new();
    let version_repo = self.state.document_version_repo();

    for doc in &docs {
      let rel_path = rel_paths
        .get(&doc.id)
        .cloned()
        .unwrap_or_else(|| format!("{}.md", slug_segment(&doc.title, &doc.external_id)));
      external_id_by_rel_path.insert(rel_path.clone(), doc.external_id.clone());
      log_inputs.push(OkfLogDocumentInput {
        doc_id: doc.id,
        title: doc.title.clone(),
        rel_path,
        created_at: doc.created_at,
        updated_at: doc.updated_at,
        created_by: doc.created_by,
        updated_by: doc.updated_by,
      });

      if let Some(repo) = version_repo.as_ref()
        && let Ok(versions) = repo.list_for_doc(doc.id).await
        && !versions.is_empty()
      {
        for version in &versions {
          actor_ids.push(version.created_by);
        }
        versions_by_doc.insert(doc.id, versions);
        continue;
      }
      if req.include_lifecycle_fallback {
        if let Some(id) = doc.created_by {
          actor_ids.push(id);
        }
        if let Some(id) = doc.updated_by {
          actor_ids.push(id);
        }
      }
    }

    let actor_names = load_actor_display_names(self.state.auth().store.as_ref(), &actor_ids).await;
    let options = OkfLogOptions {
      include_unversioned_fallback: req.include_lifecycle_fallback,
      max_entries: req.limit.clamp(1, 500),
    };
    let okf_entries = build_okf_log_entries(&log_inputs, &versions_by_doc, &actor_names, options);
    let markdown = render_okf_log_markdown(&okf_entries);

    let entries = okf_entries
      .into_iter()
      .map(|entry| {
        let external_id = external_id_by_rel_path
          .get(&entry.rel_path)
          .cloned()
          .unwrap_or_default();
        McpOkfLogEntry {
          date: entry.date.format("%Y-%m-%d").to_string(),
          timestamp: entry.timestamp,
          kind: entry.kind,
          title: entry.title,
          external_id,
          rel_path: entry.rel_path,
          summary: entry.summary,
          actor: entry.actor,
        }
      })
      .collect::<Vec<_>>();

    Ok(McpOkfLogReadResult {
      workspace_id: req.workspace_id,
      scope: req.scope,
      entry_count: entries.len(),
      markdown,
      entries,
    })
  }

  #[instrument(skip_all, fields(user_id = %req.user_id, workspace_id = %req.workspace_id, doc_id = %req.doc_id))]
  async fn okf_verification_record(
    &self,
    req: McpOkfVerificationRecordRequest,
  ) -> McpPhase4Result<McpOkfVerificationRecordResult> {
    self.assert_workspace_read(req.user_id, req.workspace_id).await?;
    self
      .assert_doc_action(req.user_id, req.workspace_id, req.doc_id, DocAction::PropertiesUpdate)
      .await?;

    let pool = self
      .state
      .metrics_pool()
      .ok_or_else(|| McpPhase4Error::Unavailable("Database persistence is unavailable".to_string()))?;

    // Check doc eligibility before touching review metadata or `docs.meta.okf`.
    let preflight = self
      .state
      .doc()
      .get_metadata(req.doc_id)
      .await
      .map_err(map_auth_err)?
      .filter(|doc| {
        doc.workspace_id == Some(req.workspace_id)
          && doc.deleted_at.is_none()
          && !doc.blocked
          && !doc.is_workspace_root
          && doc.doc_kind != DocKind::System
      })
      .ok_or_else(|| McpPhase4Error::NotFound("document not found".to_string()))?;
    if !preflight.doc_kind.allows_business_metadata_patch() {
      return Err(McpPhase4Error::Forbidden(format!(
        "document kind '{}' does not allow OKF verification records",
        preflight.doc_kind.as_str()
      )));
    }

    // If `next_review_at` is provided, apply through canonical `DocumentMetadataService::set_metadata`
    // FIRST so actor-aware field policy (`reviewDueAt`) fails cleanly before mutating `docs.meta.okf`.
    if let Some(next_review_at) = req.next_review_at {
      let metadata_service = self.metadata_service()?;
      metadata_service
        .set_metadata(
          req.doc_id,
          req.user_id,
          DocumentMetadataPatch {
            review_due_at: Some(Some(next_review_at)),
            ..Default::default()
          },
        )
        .await
        .map_err(map_metadata_service_err)?;
    }

    let mut tx = pool
      .begin()
      .await
      .map_err(|err| McpPhase4Error::Internal(format!("transaction begin failed: {err}")))?;
    let row = sqlx::query(
      r#"
      SELECT COALESCE(external_id, id::text) AS external_id, meta, doc_kind
      FROM docs
      WHERE workspace_id = $1
        AND id = $2
        AND deleted_at IS NULL
        AND NOT blocked
        AND NOT is_workspace_root
      FOR UPDATE
      "#,
    )
    .bind(req.workspace_id)
    .bind(req.doc_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|err| McpPhase4Error::Internal(format!("load document failed: {err}")))?
    .ok_or_else(|| McpPhase4Error::NotFound("document not found".to_string()))?;

    let doc_kind = DocKind::from_storage(row.get::<String, _>("doc_kind").as_str());
    if doc_kind == DocKind::System {
      return Err(McpPhase4Error::NotFound("document not found".to_string()));
    }
    if !doc_kind.allows_business_metadata_patch() {
      return Err(McpPhase4Error::Forbidden(format!(
        "document kind '{}' does not allow OKF verification records",
        doc_kind.as_str()
      )));
    }

    let external_id: String = row.get("external_id");
    let existing_meta: Value = row.get("meta");
    let (updated_meta, verified_count) = append_okf_verification_to_meta(&existing_meta, &req.attestation)?;

    let updated_at: DateTime<Utc> = sqlx::query_scalar(
      r#"
      UPDATE docs
      SET meta = $3, updated_at = now()
      WHERE workspace_id = $1 AND id = $2
      RETURNING updated_at
      "#,
    )
    .bind(req.workspace_id)
    .bind(req.doc_id)
    .bind(&updated_meta)
    .fetch_one(&mut *tx)
    .await
    .map_err(|err| McpPhase4Error::Internal(format!("persist OKF verification failed: {err}")))?;

    tx.commit()
      .await
      .map_err(|err| McpPhase4Error::Internal(format!("commit OKF verification failed: {err}")))?;

    Ok(McpOkfVerificationRecordResult {
      external_id,
      recorded: req.attestation,
      verified_count,
      next_review_at: req.next_review_at,
      updated_at,
    })
  }
}

/// Constructs the concrete [`McpPhase4Services`] backed by [`ApiState`] for `McpToolState`.
pub(crate) fn build_phase4_services(state: &ApiState) -> Arc<dyn McpPhase4Services> {
  Arc::new(ApiMcpPhase4Services::new(state.clone()))
}

// ─── Internal Helpers ────────────────────────────────────────────────────────

fn project_okf_import_result(
  workspace_id: Uuid,
  dry_run: bool,
  applied: bool,
  import_id: Option<Uuid>,
  target_folder_id: Option<String>,
  placement_mode: myoxus_domain::workspace_import::WorkspaceImportPlacementMode,
  preview: &WorkspaceImportPreview,
) -> McpPhase4Result<McpOkfBundleImportResult> {
  let okf_plan = preview
    .target_plan
    .okf
    .as_ref()
    .ok_or_else(|| McpPhase4Error::InvalidInput("uploaded archive is not a valid OKF v0.3 bundle".to_string()))?;

  let diagnostics = preview
    .diagnostics
    .iter()
    .take(100)
    .map(|diag| McpOkfImportDiagnostic {
      code: diag.code.as_str().to_string(),
      severity: match diag.severity {
        WorkspaceImportDiagnosticSeverity::Blocking => "blocking".to_string(),
        WorkspaceImportDiagnosticSeverity::Informational => "informational".to_string(),
      },
      message: diag.message.clone(),
      source_path: diag.context.as_ref().and_then(|ctx| ctx.source_path.clone()),
    })
    .collect();

  let imported_document_external_ids = if applied {
    okf_plan
      .documents
      .iter()
      .map(|doc| doc.target_document_id.to_string())
      .collect()
  } else {
    Vec::new()
  };

  Ok(McpOkfBundleImportResult {
    workspace_id,
    dry_run,
    applied,
    apply_allowed: preview.apply_allowed,
    import_id,
    bundle_title: okf_plan.bundle_title.clone(),
    target_folder_id,
    placement_mode: placement_mode.as_str().to_string(),
    concept_count: okf_plan.concept_count,
    overview_count: okf_plan.overview_count,
    folder_count: okf_plan.folders.len(),
    asset_count: okf_plan.assets.len(),
    skipped_log_count: okf_plan.skipped_log_count,
    target_overview_preserved_existing: okf_plan.target_overview_preserved_existing,
    validation: okf_plan.validation.clone(),
    diagnostics,
    imported_document_external_ids,
  })
}

fn collect_folder_paths(
  nodes: &[OrganizerSnapshotNode],
  ancestors: &mut Vec<String>,
  doc_folders: &mut HashMap<String, Vec<String>>,
) {
  for node in nodes {
    if node.row.is_folder() {
      let name = node.row.data.trim().to_string();
      let pushed = !name.is_empty() && !node.row.is_workspace_root();
      if pushed {
        ancestors.push(name);
      }
      collect_folder_paths(&node.children, ancestors, doc_folders);
      if pushed {
        ancestors.pop();
      }
    } else if !ancestors.is_empty() {
      let target = node.row.data.trim();
      if !target.is_empty() {
        let entry = doc_folders.entry(target.to_string()).or_default();
        for seg in ancestors.iter() {
          entry.push(seg.clone());
        }
        entry.push(ancestors.join("/"));
      }
    }
  }
}

fn collect_folder_subtree_doc_targets(node: &OrganizerSnapshotNode, targets: &mut HashSet<String>) {
  for child in &node.children {
    if child.row.is_folder() {
      collect_folder_subtree_doc_targets(child, targets);
    } else {
      let target = child.row.data.trim();
      if !target.is_empty() {
        targets.insert(target.to_string());
      }
    }
  }
}

fn collect_subtree_targets_and_rel_dirs(
  node: &OrganizerSnapshotNode,
  ancestors: &mut Vec<String>,
  targets: &mut HashSet<String>,
  doc_dirs: &mut HashMap<String, String>,
) {
  for child in &node.children {
    if child.row.is_folder() {
      let seg = slug_segment(&child.row.data, &child.row.id);
      let pushed = !child.row.is_workspace_root() && !seg.is_empty();
      if pushed {
        ancestors.push(seg);
      }
      collect_subtree_targets_and_rel_dirs(child, ancestors, targets, doc_dirs);
      if pushed {
        ancestors.pop();
      }
    } else {
      let target = child.row.data.trim();
      if !target.is_empty() {
        targets.insert(target.to_string());
        if !ancestors.is_empty() {
          doc_dirs
            .entry(target.to_string())
            .or_insert_with(|| ancestors.join("/"));
        }
      }
    }
  }
}

fn slug_segment(raw: &str, fallback: &str) -> String {
  let mut out = String::new();
  let mut last_dash = false;
  for ch in raw.trim().chars() {
    if ch.is_ascii_alphanumeric() {
      out.push(ch.to_ascii_lowercase());
      last_dash = false;
    } else if !last_dash && !out.is_empty() {
      out.push('-');
      last_dash = true;
    }
  }
  let trimmed = out.trim_matches('-');
  if trimmed.is_empty() {
    fallback
      .chars()
      .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
      .take(48)
      .collect()
  } else {
    trimmed.to_string()
  }
}

fn map_auth_err(err: AuthError) -> McpPhase4Error {
  match err {
    AuthError::ActionForbidden | AuthError::AuthenticationRequired => McpPhase4Error::Forbidden(err.to_string()),
    AuthError::NotFound(what) => McpPhase4Error::NotFound(format!("{what} not found")),
    AuthError::InvalidInput(msg) => McpPhase4Error::InvalidInput(msg),
    other => McpPhase4Error::Internal(other.to_string()),
  }
}

fn map_repo_err(err: RepositoryError) -> McpPhase4Error {
  match err {
    RepositoryError::NotFound(what) => McpPhase4Error::NotFound(what.to_string()),
    RepositoryError::Conflict(msg) => McpPhase4Error::Conflict(msg.to_string()),
    RepositoryError::Validation(msg) => {
      if msg.contains("locked for actor")
        || msg.contains("disabled by organization policy")
        || msg.contains("start authority unavailable")
      {
        McpPhase4Error::Forbidden(msg)
      } else if msg.contains("planning unavailable") || msg.contains("source unavailable") {
        McpPhase4Error::Unavailable(msg)
      } else {
        McpPhase4Error::InvalidInput(msg)
      }
    }
    RepositoryError::Storage(msg) => McpPhase4Error::Internal(msg),
  }
}

fn map_metadata_service_err(err: DocumentMetadataServiceError) -> McpPhase4Error {
  match err {
    DocumentMetadataServiceError::NotFound => McpPhase4Error::NotFound("document not found".to_string()),
    DocumentMetadataServiceError::ProjectionNotAllowed => {
      McpPhase4Error::Forbidden("document metadata projection not allowed".to_string())
    }
    DocumentMetadataServiceError::Repository(repo_err) => map_repo_err(repo_err),
  }
}

fn map_workspace_export_err(err: WorkspaceExportError) -> McpPhase4Error {
  match err {
    WorkspaceExportError::Authorization(auth_err) => map_auth_err(auth_err),
    WorkspaceExportError::WorkspaceNotFound => McpPhase4Error::NotFound("workspace not found".to_string()),
    WorkspaceExportError::FolderNotFound(fid) => McpPhase4Error::NotFound(format!("folder '{fid}' not found")),
    WorkspaceExportError::InventoryLimit => {
      McpPhase4Error::TooLarge("workspace export inventory limit exceeded".to_string())
    }
    WorkspaceExportError::OutputLimit => {
      McpPhase4Error::TooLarge("workspace export output size limit exceeded".to_string())
    }
    WorkspaceExportError::MissingContent(what) => McpPhase4Error::Conflict(format!("missing content: {what}")),
    WorkspaceExportError::Path(msg) => McpPhase4Error::InvalidInput(msg.to_string()),
    WorkspaceExportError::Projection | WorkspaceExportError::Archive => McpPhase4Error::Internal(err.to_string()),
  }
}
