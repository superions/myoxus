// SPDX-License-Identifier: AGPL-3.0-or-later
//! GraphQL types and resolvers for per-document Custom Properties & Aliases,
//! ACL-safe Unlinked Mentions, and Structured Search Operator execution.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use async_graphql::{Context, Enum, ID, InputObject, Result, SimpleObject};
use chrono::{DateTime, Utc};
use tracing::{instrument, warn};
use uuid::Uuid;

use myoxus_application::auth::AuthError;
use myoxus_application::doc::{
  DocumentCustomProperty, DocumentCustomPropertyValueType, extract_aliases_from_meta,
  extract_custom_properties_from_meta,
};
use myoxus_application::document_graph::{collect_mention_terms, find_unlinked_mention_in_text};
use myoxus_application::organizer::{OrganizerService, OrganizerSnapshotNode};
use myoxus_application::permission::{AccessController, DocResource, WorkspaceResource};
use myoxus_application::search::{build_search_highlight_snippet, parse_structured_search_query};
use myoxus_domain::document_graph::{DocumentGraphDirection, DocumentGraphPage};
use myoxus_domain::document_key::DocumentKey;
use myoxus_domain::entities::Doc as DomainDoc;
use myoxus_domain::permission::{DocAction, WorkspaceAction};

use super::QueryRoot;
use super::types::{
  DatabaseDocumentReferenceObjectType, SearchDocObjectType, SearchDocsInputType, SearchSortByType, SortDirectionType,
};
use crate::graphql::utils::{map_gql_error, require_session, resolve_doc_id};
use crate::state::ApiState;

#[derive(Debug, Enum, Copy, Clone, Eq, PartialEq)]
#[graphql(name = "DocumentCustomPropertyValueType", rename_items = "PascalCase")]
pub enum DocumentCustomPropertyValueTypeEnum {
  Text,
  Number,
  Checkbox,
  Date,
  List,
}

impl From<DocumentCustomPropertyValueTypeEnum> for DocumentCustomPropertyValueType {
  fn from(value: DocumentCustomPropertyValueTypeEnum) -> Self {
    match value {
      DocumentCustomPropertyValueTypeEnum::Text => Self::Text,
      DocumentCustomPropertyValueTypeEnum::Number => Self::Number,
      DocumentCustomPropertyValueTypeEnum::Checkbox => Self::Checkbox,
      DocumentCustomPropertyValueTypeEnum::Date => Self::Date,
      DocumentCustomPropertyValueTypeEnum::List => Self::List,
    }
  }
}

impl From<DocumentCustomPropertyValueType> for DocumentCustomPropertyValueTypeEnum {
  fn from(value: DocumentCustomPropertyValueType) -> Self {
    match value {
      DocumentCustomPropertyValueType::Text => Self::Text,
      DocumentCustomPropertyValueType::Number => Self::Number,
      DocumentCustomPropertyValueType::Checkbox => Self::Checkbox,
      DocumentCustomPropertyValueType::Date => Self::Date,
      DocumentCustomPropertyValueType::List => Self::List,
    }
  }
}

#[derive(Debug, Clone, SimpleObject)]
#[graphql(name = "DocumentCustomProperty")]
pub struct DocumentCustomPropertyType {
  pub key: String,
  pub value_type: DocumentCustomPropertyValueTypeEnum,
  pub text_value: Option<String>,
  pub number_value: Option<f64>,
  pub bool_value: Option<bool>,
  pub date_value: Option<String>,
  pub list_values: Vec<String>,
}

impl From<DocumentCustomProperty> for DocumentCustomPropertyType {
  fn from(value: DocumentCustomProperty) -> Self {
    Self {
      key: value.key,
      value_type: value.value_type.into(),
      text_value: value.text_value,
      number_value: value.number_value,
      bool_value: value.bool_value,
      date_value: value.date_value,
      list_values: value.list_values,
    }
  }
}

#[derive(Debug, Clone, InputObject)]
#[graphql(name = "DocumentCustomPropertyInput")]
pub struct DocumentCustomPropertyInput {
  pub key: String,
  pub value_type: DocumentCustomPropertyValueTypeEnum,
  pub text_value: Option<String>,
  pub number_value: Option<f64>,
  pub bool_value: Option<bool>,
  pub date_value: Option<String>,
  #[graphql(default)]
  pub list_values: Vec<String>,
}

impl From<DocumentCustomPropertyInput> for DocumentCustomProperty {
  fn from(value: DocumentCustomPropertyInput) -> Self {
    Self {
      key: value.key,
      value_type: value.value_type.into(),
      text_value: value.text_value,
      number_value: value.number_value,
      bool_value: value.bool_value,
      date_value: value.date_value,
      list_values: value.list_values,
    }
  }
}

#[derive(Debug, Clone, SimpleObject)]
#[graphql(name = "DocumentCustomProperties")]
pub struct DocumentCustomPropertiesType {
  pub doc_id: ID,
  pub external_id: String,
  pub aliases: Vec<String>,
  pub properties: Vec<DocumentCustomPropertyType>,
  pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, InputObject)]
#[graphql(name = "UpdateDocumentCustomPropertiesInput")]
pub struct UpdateDocumentCustomPropertiesInput {
  pub workspace_id: ID,
  pub doc_id: ID,
  #[graphql(default)]
  pub aliases: Vec<String>,
  #[graphql(default)]
  pub properties: Vec<DocumentCustomPropertyInput>,
}

#[derive(Debug, Clone, SimpleObject)]
#[graphql(name = "WorkspaceDocumentAliases")]
pub struct WorkspaceDocumentAliasesType {
  pub doc_id: ID,
  pub external_id: String,
  pub title: String,
  pub aliases: Vec<String>,
}

#[derive(Debug, Clone, SimpleObject)]
#[graphql(name = "DocumentUnlinkedMention")]
pub struct DocumentUnlinkedMentionType {
  pub source_doc_id: ID,
  pub source_external_id: String,
  pub source_title: String,
  pub matched_term: String,
  pub snippet: String,
  pub match_count: i32,
  pub updated_at: DateTime<Utc>,
}

#[instrument(skip_all, fields(%workspace_id))]
pub(crate) async fn read_document_custom_properties(
  ctx: &Context<'_>,
  workspace_id: Uuid,
  doc_id: String,
) -> Result<DocumentCustomPropertiesType> {
  let (state, snapshot) = require_session(ctx).await?;
  let pc = state.permission_service();
  pc.assert(
    &WorkspaceResource {
      user_id: snapshot.user.id,
      workspace_id,
    },
    WorkspaceAction::Read,
  )
  .await
  .map_err(map_gql_error)?;

  let doc_uuid = resolve_doc_id(&state, workspace_id, &doc_id).await?;
  pc.assert(
    &DocResource {
      user_id: snapshot.user.id,
      workspace_id,
      doc_id: doc_uuid,
    },
    DocAction::Read,
  )
  .await
  .map_err(map_gql_error)?;

  let doc = state
    .doc()
    .get_metadata(doc_uuid)
    .await
    .map_err(map_gql_error)?
    .filter(|doc| doc.workspace_id == Some(workspace_id) && doc.deleted_at.is_none() && !doc.blocked)
    .ok_or_else(|| map_gql_error(AuthError::NotFound("document".to_string())))?;

  let (aliases, properties) = extract_custom_properties_from_meta(&doc.meta);
  Ok(DocumentCustomPropertiesType {
    doc_id: ID::from(doc.id.to_string()),
    external_id: doc.external_id,
    aliases,
    properties: properties.into_iter().map(Into::into).collect(),
    updated_at: doc.updated_at,
  })
}

#[instrument(skip_all, fields(%workspace_id))]
pub(crate) async fn read_workspace_document_aliases(
  ctx: &Context<'_>,
  workspace_id: Uuid,
) -> Result<Vec<WorkspaceDocumentAliasesType>> {
  let (state, snapshot) = require_session(ctx).await?;
  let pc = state.permission_service();
  pc.assert(
    &WorkspaceResource {
      user_id: snapshot.user.id,
      workspace_id,
    },
    WorkspaceAction::Read,
  )
  .await
  .map_err(map_gql_error)?;

  let entries = state
    .doc()
    .list_workspace_doc_aliases(workspace_id)
    .await
    .map_err(map_gql_error)?;
  if entries.is_empty() {
    return Ok(Vec::new());
  }
  let ids: Vec<Uuid> = entries.iter().map(|entry| entry.doc_id).collect();
  let readable = pc
    .readable_doc_ids(snapshot.user.id, workspace_id, &ids)
    .await
    .map_err(map_gql_error)?;

  Ok(
    entries
      .into_iter()
      .filter(|entry| readable.contains(&entry.doc_id))
      .map(|entry| WorkspaceDocumentAliasesType {
        doc_id: ID::from(entry.doc_id.to_string()),
        external_id: entry.external_id,
        title: entry.title,
        aliases: entry.aliases,
      })
      .collect(),
  )
}

#[instrument(skip_all)]
pub(crate) async fn update_document_custom_properties(
  ctx: &Context<'_>,
  input: UpdateDocumentCustomPropertiesInput,
) -> Result<DocumentCustomPropertiesType> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_id = Uuid::parse_str(input.workspace_id.as_str())
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid workspace id".to_string())))?;
  let pc = state.permission_service();
  pc.assert(
    &WorkspaceResource {
      user_id: snapshot.user.id,
      workspace_id,
    },
    WorkspaceAction::Read,
  )
  .await
  .map_err(map_gql_error)?;

  let doc_uuid = resolve_doc_id(&state, workspace_id, input.doc_id.as_str()).await?;
  pc.assert(
    &DocResource {
      user_id: snapshot.user.id,
      workspace_id,
      doc_id: doc_uuid,
    },
    DocAction::Update,
  )
  .await
  .map_err(map_gql_error)?;

  let domain_props: Vec<DocumentCustomProperty> = input.properties.into_iter().map(Into::into).collect();
  let updated = state
    .doc()
    .update_doc_custom_properties(workspace_id, doc_uuid, &input.aliases, &domain_props)
    .await
    .map_err(map_gql_error)?;

  Ok(DocumentCustomPropertiesType {
    doc_id: ID::from(updated.doc_id.to_string()),
    external_id: updated.external_id,
    aliases: updated.aliases,
    properties: updated.properties.into_iter().map(Into::into).collect(),
    updated_at: updated.updated_at,
  })
}

#[instrument(skip_all, fields(%workspace_id))]
pub(crate) async fn read_document_unlinked_mentions(
  ctx: &Context<'_>,
  workspace_id: Uuid,
  doc_id: String,
  limit: Option<i32>,
) -> Result<Vec<DocumentUnlinkedMentionType>> {
  let (state, snapshot) = require_session(ctx).await?;
  let pc = state.permission_service();
  pc.assert(
    &WorkspaceResource {
      user_id: snapshot.user.id,
      workspace_id,
    },
    WorkspaceAction::Read,
  )
  .await
  .map_err(map_gql_error)?;

  let target_doc_id = resolve_doc_id(&state, workspace_id, &doc_id).await?;
  pc.assert(
    &DocResource {
      user_id: snapshot.user.id,
      workspace_id,
      doc_id: target_doc_id,
    },
    DocAction::Read,
  )
  .await
  .map_err(map_gql_error)?;

  let Some(target_doc) = state
    .doc()
    .get_metadata(target_doc_id)
    .await
    .map_err(map_gql_error)?
    .filter(|doc| doc.workspace_id == Some(workspace_id) && doc.deleted_at.is_none() && !doc.blocked)
  else {
    return Ok(Vec::new());
  };

  let aliases = extract_aliases_from_meta(&target_doc.meta);
  let terms = collect_mention_terms(&target_doc.title, &aliases);
  if terms.is_empty() {
    return Ok(Vec::new());
  }

  let Some(search_repo) = state.search_repository() else {
    return Ok(Vec::new());
  };

  // Collect source documents that already explicitly link to the target so they
  // stay in Backlinks and never duplicate inside Unlinked Mentions.
  let mut already_linked = HashSet::<Uuid>::from([target_doc_id]);
  if let Some(graph_service) = state.document_graph_service()
    && let Ok(links) = graph_service
      .read_document_links(
        snapshot.user.id,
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

  let requested_limit = limit.unwrap_or(25).clamp(1, 50) as usize;
  let candidates = search_repo
    .search_plain_text_any_terms(workspace_id, target_doc_id, &terms, 120)
    .await
    .map_err(|err| map_gql_error(AuthError::Storage(err.to_string())))?;

  let unlinked_candidates: Vec<_> = candidates
    .into_iter()
    .filter(|doc| !already_linked.contains(&doc.doc_id))
    .collect();
  if unlinked_candidates.is_empty() {
    return Ok(Vec::new());
  }

  let candidate_ids: Vec<Uuid> = unlinked_candidates.iter().map(|doc| doc.doc_id).collect();
  let readable = pc
    .readable_doc_ids(snapshot.user.id, workspace_id, &candidate_ids)
    .await
    .map_err(map_gql_error)?;
  let metadata = state
    .doc()
    .get_metadata_batch(&candidate_ids)
    .await
    .map_err(map_gql_error)?;

  let mut hits = Vec::<(usize, DateTime<Utc>, DocumentUnlinkedMentionType)>::new();
  for candidate in unlinked_candidates {
    if !readable.contains(&candidate.doc_id) {
      continue;
    }
    let Some(meta) = metadata
      .get(&candidate.doc_id)
      .filter(|meta| meta.workspace_id == Some(workspace_id) && meta.deleted_at.is_none() && !meta.blocked)
    else {
      continue;
    };
    let Some((matched_term, snippet, match_count)) = find_unlinked_mention_in_text(&candidate.plain_text, &terms)
    else {
      continue;
    };
    let source_external_id = meta.external_id.clone();
    let source_title = if candidate.title.trim().is_empty() {
      meta.title.clone()
    } else {
      candidate.title
    };
    hits.push((
      match_count,
      meta.updated_at,
      DocumentUnlinkedMentionType {
        source_doc_id: ID::from(candidate.doc_id.to_string()),
        source_external_id,
        source_title,
        matched_term,
        snippet,
        match_count: match_count.min(i32::MAX as usize) as i32,
        updated_at: meta.updated_at,
      },
    ));
  }

  hits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
  Ok(
    hits
      .into_iter()
      .take(requested_limit)
      .map(|(_, _, item)| item)
      .collect(),
  )
}

fn collect_folder_paths(
  nodes: &[OrganizerSnapshotNode],
  ancestors: &mut Vec<String>,
  doc_folders: &mut HashMap<String, Vec<String>>,
) {
  for node in nodes {
    if node.row.is_folder() {
      let name = node.row.data.trim().to_string();
      let pushed = !name.is_empty();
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

async fn load_database_contexts_for_docs(
  state: &Arc<ApiState>,
  workspace_id: Uuid,
  doc_ids: &[Uuid],
) -> Result<HashMap<Uuid, Vec<DatabaseDocumentReferenceObjectType>>> {
  let mut database_contexts = HashMap::<Uuid, Vec<DatabaseDocumentReferenceObjectType>>::new();
  if !doc_ids.is_empty()
    && let Some(database_service) = state.database_services()
  {
    let references = database_service
      .projection
      .list_document_references_for_targets(
        workspace_id,
        doc_ids,
        myoxus_domain::repositories::PageRequest { limit: 500, offset: 0 },
      )
      .await
      .map_err(|error| async_graphql::Error::new(format!("database reference lookup failed: {error}")))?;
    for reference in references {
      if let Some(target_doc_id) = reference.resolved_target_doc_id {
        database_contexts
          .entry(target_doc_id)
          .or_default()
          .push(reference.into());
      }
    }
  }
  Ok(database_contexts)
}

/// Workspace `searchDocs` implementation supporting Obsidian-style structured
/// operators (`tag:`, `folder:`, `status:`, `type:`, `alias:`) and returning
/// bounded keyword-centered context snippets instead of raw full-document text.
#[instrument(skip_all, fields(%workspace_id))]
pub(crate) async fn search_docs_with_operators(
  ctx: &Context<'_>,
  workspace_id: Uuid,
  input: SearchDocsInputType,
  use_semantic: bool,
) -> Result<Vec<SearchDocObjectType>> {
  let requested_limit = input.limit.unwrap_or(20).clamp(1, 100);
  let requested_offset = input.offset.unwrap_or(0).max(0);
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  let parsed = parse_structured_search_query(&input.keyword);

  // Fast path: ordinary keyword search with no structured operators.
  if !parsed.has_operators() {
    let mut scan_offset = requested_offset;
    let mut hydrated: Vec<(super::types::SearchDocType, DomainDoc)> = Vec::with_capacity(requested_limit as usize);
    let mut seen_doc_ids = HashSet::<Uuid>::new();
    let mut dropped_stale_candidates = 0_usize;
    let mut passes = 0_u8;

    while (hydrated.len() as i32) < requested_limit && passes < 3 {
      passes += 1;
      let needed = (requested_limit - hydrated.len() as i32).clamp(1, 100);
      let docs = QueryRoot
        .search(
          ctx,
          workspace_id.to_string(),
          input.keyword.clone(),
          None,
          Some(scan_offset),
          Some(needed),
          Some(SearchSortByType::Relevance),
          Some(SortDirectionType::Desc),
          Some(use_semantic),
        )
        .await?;
      if docs.is_empty() {
        break;
      }
      let fetched_count = docs.len() as i32;
      scan_offset = scan_offset.saturating_add(fetched_count);

      let doc_ids = docs.iter().map(|doc| doc.doc_id).collect::<Vec<_>>();
      let metadata = state.doc().get_metadata_batch(&doc_ids).await.map_err(map_gql_error)?;

      for doc in docs {
        if !seen_doc_ids.insert(doc.doc_id) {
          continue;
        }
        let Some(meta) = metadata
          .get(&doc.doc_id)
          .filter(|meta| {
            meta.workspace_id == Some(workspace_id)
              && meta.deleted_at.is_none()
              && !meta.blocked
              && !meta.is_workspace_root
          })
          .cloned()
        else {
          dropped_stale_candidates += 1;
          warn!(
            workspace_id = %workspace_id,
            doc_id = %doc.doc_id,
            "dropped stale search candidate without live document metadata"
          );
          continue;
        };
        hydrated.push((doc, meta));
        if (hydrated.len() as i32) >= requested_limit {
          break;
        }
      }

      if fetched_count < needed {
        break;
      }
    }

    // Supplement ordinary searches on page 1 with alias-matching documents so
    // searching by alias works transparently even without `alias:`.
    if requested_offset == 0
      && (hydrated.len() as i32) < requested_limit
      && !parsed.free_text.trim().is_empty()
      && let Ok((_, snapshot)) = require_session(ctx).await
    {
      let lowered_query = parsed.free_text.trim().to_lowercase();
      if let Ok(alias_entries) = state.doc().list_workspace_doc_aliases(workspace_id).await {
        let matching_ids: Vec<Uuid> = alias_entries
          .into_iter()
          .filter(|entry| {
            !seen_doc_ids.contains(&entry.doc_id)
              && entry
                .aliases
                .iter()
                .any(|alias| alias.to_lowercase().contains(&lowered_query))
          })
          .map(|entry| entry.doc_id)
          .take((requested_limit as usize).saturating_sub(hydrated.len()))
          .collect();
        if !matching_ids.is_empty()
          && let Ok(readable) = state
            .permission_service()
            .readable_doc_ids(snapshot.user.id, workspace_id, &matching_ids)
            .await
        {
          let allowed_ids: Vec<Uuid> = matching_ids.into_iter().filter(|id| readable.contains(id)).collect();
          if !allowed_ids.is_empty()
            && let Ok(meta_map) = state.doc().get_metadata_batch(&allowed_ids).await
          {
            let search_map: HashMap<Uuid, String> = if let Some(repo) = state.search_repository() {
              repo
                .list_search_docs_by_ids(workspace_id, &allowed_ids)
                .await
                .unwrap_or_default()
                .into_iter()
                .map(|sd| (sd.doc_id, sd.plain_text))
                .collect()
            } else {
              HashMap::new()
            };
            for doc_id in allowed_ids {
              if let Some(meta) = meta_map.get(&doc_id).cloned() {
                let plain_text = search_map.get(&doc_id).cloned().unwrap_or_default();
                let doc_stub = super::types::SearchDocType {
                  workspace_id,
                  doc_id,
                  title: meta.title.clone(),
                  plain_text,
                  updated_at: meta.updated_at,
                };
                seen_doc_ids.insert(doc_id);
                hydrated.push((doc_stub, meta));
              }
            }
          }
        }
      }
    }

    if dropped_stale_candidates > 0 {
      warn!(
        workspace_id = %workspace_id,
        dropped_stale_candidates,
        passes,
        returned = hydrated.len(),
        "search_docs skipped stale candidates and preserved valid hits"
      );
      state.metrics().record(
        myoxus_application::metrics::MetricsCategory::Doc,
        "search_dropped_stale_candidates",
        &[("surface", "graphql_search_docs")],
      );
    }

    let doc_ids = hydrated.iter().map(|(doc, _)| doc.doc_id).collect::<Vec<_>>();
    let mut database_contexts = load_database_contexts_for_docs(state, workspace_id, &doc_ids).await?;

    return Ok(
      hydrated
        .into_iter()
        .map(|(doc, meta)| {
          let doc_id = doc.doc_id;
          let highlight = build_search_highlight_snippet(&doc.plain_text, &input.keyword, &[], 240);
          SearchDocObjectType {
            doc_id,
            external_id: meta.external_id,
            doc_kind: meta.doc_kind.into(),
            title: doc.title,
            block_id: doc_id.to_string(),
            highlight,
            created_at: meta.created_at,
            updated_at: meta.updated_at,
            created_by_user: None,
            updated_by_user: None,
            database_contexts: database_contexts.remove(&doc_id).unwrap_or_default(),
          }
        })
        .collect(),
    );
  }

  // Structured operator search (`tag:`, `folder:`, `status:`, `type:`, `alias:`).
  let (state, snapshot) = require_session(ctx).await?;
  let pc = state.permission_service();
  pc.assert(
    &WorkspaceResource {
      user_id: snapshot.user.id,
      workspace_id,
    },
    WorkspaceAction::Read,
  )
  .await
  .map_err(map_gql_error)?;

  let mut cached_metadata_index: Option<Vec<myoxus_domain::entities::DocumentMetadataIndexRow>> = None;
  let mut candidate_docs: Vec<(DomainDoc, String)> = Vec::new();
  if parsed.has_free_text() {
    let fts_hits = QueryRoot
      .search(
        ctx,
        workspace_id.to_string(),
        parsed.free_text.clone(),
        None,
        Some(0),
        Some(100),
        Some(SearchSortByType::Relevance),
        Some(SortDirectionType::Desc),
        Some(use_semantic),
      )
      .await?;
    let ids: Vec<Uuid> = fts_hits.iter().map(|d| d.doc_id).collect();
    let meta_map = state.doc().get_metadata_batch(&ids).await.map_err(map_gql_error)?;
    for hit in fts_hits {
      if let Some(meta) = meta_map.get(&hit.doc_id).filter(|m| {
        m.workspace_id == Some(workspace_id) && m.deleted_at.is_none() && !m.blocked && !m.is_workspace_root
      }) {
        candidate_docs.push((meta.clone(), hit.plain_text));
      }
    }
  } else {
    let template_doc_ids: HashSet<Uuid> = if let Some(policy_service) = state.document_metadata_policy_service() {
      let rows = policy_service
        .list_metadata_index(workspace_id)
        .await
        .map_err(|err| async_graphql::Error::new(err.to_string()))?;
      let ids = rows
        .iter()
        .filter(|row| row.is_template)
        .map(|row| row.doc_id)
        .collect();
      cached_metadata_index = Some(rows);
      ids
    } else {
      HashSet::new()
    };
    let mut all_docs = state
      .doc()
      .list_workspace_docs(workspace_id, 250, 0)
      .await
      .map_err(map_gql_error)?;
    let guide_filter = myoxus_domain::entities::DocListFilter {
      doc_kind: Some(myoxus_domain::entities::DocKind::Guide),
      ..Default::default()
    };
    let guide_docs = state
      .doc()
      .list_workspace_docs_filtered(workspace_id, &guide_filter, 250, 0)
      .await
      .map_err(map_gql_error)?;
    all_docs.extend(guide_docs);
    all_docs.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then_with(|| b.id.cmp(&a.id)));
    let live_docs: Vec<DomainDoc> = all_docs
      .into_iter()
      .filter(|doc| {
        doc.workspace_id == Some(workspace_id)
          && doc.deleted_at.is_none()
          && !doc.blocked
          && !doc.is_workspace_root
          && !doc.external_id.starts_with("db$")
          && !doc.external_id.starts_with("userdata$")
          && !template_doc_ids.contains(&doc.id)
      })
      .collect();
    let ids: Vec<Uuid> = live_docs.iter().map(|d| d.id).collect();
    let readable = pc
      .readable_doc_ids(snapshot.user.id, workspace_id, &ids)
      .await
      .map_err(map_gql_error)?;
    let allowed: Vec<DomainDoc> = live_docs.into_iter().filter(|d| readable.contains(&d.id)).collect();
    let allowed_ids: Vec<Uuid> = allowed.iter().map(|d| d.id).collect();
    let search_map: HashMap<Uuid, String> = if let Some(repo) = state.search_repository() {
      repo
        .list_search_docs_by_ids(workspace_id, &allowed_ids)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|sd| (sd.doc_id, sd.plain_text))
        .collect()
    } else {
      HashMap::new()
    };
    for doc in allowed {
      let plain = search_map.get(&doc.id).cloned().unwrap_or_default();
      candidate_docs.push((doc, plain));
    }
  }

  if candidate_docs.is_empty() {
    return Ok(Vec::new());
  }

  // Lazy-load tag assignments when `tag:` is present.
  let tag_names_by_doc: HashMap<Uuid, Vec<String>> = if !parsed.tags.is_empty()
    && let Some(tag_service) = state.workspace_tag_service()
  {
    let all_tags = tag_service
      .list_tags(snapshot.user.id, workspace_id, true)
      .await
      .unwrap_or_default();
    let name_by_id: HashMap<Uuid, String> = all_tags
      .into_iter()
      .map(|tag| (tag.id, tag.name.to_lowercase()))
      .collect();
    let keys: Vec<DocumentKey> = candidate_docs
      .iter()
      .filter_map(|(doc, _)| DocumentKey::parse(doc.external_id.clone()).ok())
      .collect();
    let assignments = tag_service
      .document_assignments(snapshot.user.id, workspace_id, &keys)
      .await
      .unwrap_or_default();
    assignments
      .into_iter()
      .map(|entry| {
        let names = entry
          .tag_ids
          .into_iter()
          .filter_map(|id| name_by_id.get(&id).cloned())
          .collect();
        (entry.doc_id, names)
      })
      .collect()
  } else {
    HashMap::new()
  };

  // Lazy-load Organizer folder paths when `folder:` is present. Use the tolerant
  // snapshot so localized Organizer inconsistencies (e.g. a duplicate link in
  // one folder) do not silently blank out `folder:` search for healthy folders.
  let doc_folder_paths: HashMap<String, Vec<String>> = if !parsed.folders.is_empty() {
    let mut map = HashMap::new();
    match OrganizerService::new(state.doc().clone())
      .snapshot_tolerant(workspace_id)
      .await
    {
      Ok(tolerant) => {
        let mut ancestors = Vec::new();
        collect_folder_paths(&tolerant.snapshot.roots, &mut ancestors, &mut map);
      }
      Err(error) => {
        tracing::warn!(
          %workspace_id,
          error_kind = error.diagnostic_kind(),
          entry_ids = ?error.affected_entry_ids(),
          diagnostic = %error.diagnostic_summary(workspace_id),
          "search.folder_filter.organizer_load_failed"
        );
      }
    }
    map
  } else {
    HashMap::new()
  };

  // Lazy-load governance metadata labels when `status:` or `type:` is present.
  let metadata_labels: HashMap<Uuid, (Option<String>, Option<String>)> = if (!parsed.statuses.is_empty()
    || !parsed.doc_types.is_empty())
    && let Some(policy_service) = state.document_metadata_policy_service()
  {
    let rows = match cached_metadata_index {
      Some(rows) => Ok(rows),
      None => policy_service.list_metadata_index(workspace_id).await,
    };
    if let Ok(rows) = rows
      && let Ok(labels) = policy_service.metadata_index_labels(&rows).await
    {
      labels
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
    }
  } else {
    HashMap::new()
  };

  let filtered: Vec<(DomainDoc, String)> = candidate_docs
    .into_iter()
    .filter(|(doc, _)| {
      // `tag:` filter (hierarchical prefix or exact match, AND semantics).
      if !parsed.tags.is_empty() {
        let doc_tags = tag_names_by_doc.get(&doc.id);
        let matches_all_tags = parsed.tags.iter().all(|wanted| {
          let w = wanted.to_lowercase();
          doc_tags.is_some_and(|tags| {
            tags
              .iter()
              .any(|t| t == &w || t.starts_with(&format!("{w}/")) || t.contains(&w))
          })
        });
        if !matches_all_tags {
          return false;
        }
      }

      // `folder:` filter (matches folder name or nested path case-insensitively).
      if !parsed.folders.is_empty() {
        let ext_key = doc.external_id.as_str();
        let id_key = doc.id.to_string();
        let folders = doc_folder_paths.get(ext_key).or_else(|| doc_folder_paths.get(&id_key));
        let matches_folders = parsed.folders.iter().all(|wanted| {
          let w = wanted.to_lowercase();
          folders.is_some_and(|paths| paths.iter().any(|p| p.to_lowercase().contains(&w)))
        });
        if !matches_folders {
          return false;
        }
      }

      let (doc_aliases, doc_custom_props) =
        if !parsed.aliases.is_empty() || !parsed.statuses.is_empty() || !parsed.doc_types.is_empty() {
          extract_custom_properties_from_meta(&doc.meta)
        } else {
          (Vec::new(), Vec::new())
        };

      // `alias:` filter
      if !parsed.aliases.is_empty() {
        let matches_aliases = parsed.aliases.iter().all(|wanted| {
          let w = wanted.to_lowercase();
          doc_aliases.iter().any(|alias| alias.to_lowercase().contains(&w))
        });
        if !matches_aliases {
          return false;
        }
      }

      // `status:` filter (checks governance status label AND custom property `status`)
      if !parsed.statuses.is_empty() {
        let gov_status = metadata_labels.get(&doc.id).and_then(|(s, _)| s.as_deref());
        let custom_status = doc_custom_props
          .iter()
          .find(|p| p.key.eq_ignore_ascii_case("status"))
          .and_then(|p| p.text_value.as_deref())
          .map(str::to_lowercase);
        let matches_status = parsed.statuses.iter().all(|wanted| {
          let w = wanted.to_lowercase();
          gov_status.is_some_and(|s| s.contains(&w)) || custom_status.as_deref().is_some_and(|s| s.contains(&w))
        });
        if !matches_status {
          return false;
        }
      }

      // `type:` filter (checks governance document type label AND custom property `type`)
      if !parsed.doc_types.is_empty() {
        let gov_type = metadata_labels.get(&doc.id).and_then(|(_, t)| t.as_deref());
        let custom_type = doc_custom_props
          .iter()
          .find(|p| p.key.eq_ignore_ascii_case("type"))
          .and_then(|p| p.text_value.as_deref())
          .map(str::to_lowercase);
        let matches_type = parsed.doc_types.iter().all(|wanted| {
          let w = wanted.to_lowercase();
          gov_type.is_some_and(|t| t.contains(&w)) || custom_type.as_deref().is_some_and(|t| t.contains(&w))
        });
        if !matches_type {
          return false;
        }
      }

      true
    })
    .skip(requested_offset as usize)
    .take(requested_limit as usize)
    .collect();

  let doc_ids: Vec<Uuid> = filtered.iter().map(|(doc, _)| doc.id).collect();
  let mut database_contexts = load_database_contexts_for_docs(&state, workspace_id, &doc_ids).await?;

  Ok(
    filtered
      .into_iter()
      .map(|(meta, plain_text)| {
        let doc_id = meta.id;
        let highlight = build_search_highlight_snippet(&plain_text, &parsed.free_text, &parsed.aliases, 240);
        SearchDocObjectType {
          doc_id,
          external_id: meta.external_id,
          doc_kind: meta.doc_kind.into(),
          title: meta.title,
          block_id: doc_id.to_string(),
          highlight,
          created_at: meta.created_at,
          updated_at: meta.updated_at,
          created_by_user: None,
          updated_by_user: None,
          database_contexts: database_contexts.remove(&doc_id).unwrap_or_default(),
        }
      })
      .collect(),
  )
}
